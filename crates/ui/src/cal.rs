//! The calendar (app.js vCal / vCalSrc, the reminder loop; main.js `syncCalendars`).
//!
//! Synced events come from the Windows calendar (read-only, `adacik_win::read_appointments`)
//! and iCalendar links (`adacik_net::ics::fetch`), merged by `adacik_tools::ics::sync_all` on a
//! short-lived `adacik-net` thread and kept as `calCache`. The island's own entries stay in
//! `events`. Nothing here polls:
//!
//! * sync: 6 s after start, then 15 min after each finished sync (main.js `setInterval(15 min)`),
//!   skipped while the screen is off or locked and caught up when it comes back (nobody can see
//!   a reminder or the page then, and the feeds are not worth waking the network for);
//! * reminders: one single-shot timer for the moment the next one becomes due (app.js looked
//!   every 20 s), re-armed after every change of events, sources, lead time or clock.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use adacik_core::calendar::{
    self as cal, CalCache, CalEvent, CalSync, FEED_COLORS, Feed, LocalEvent, LocalEvents, REMIND_CHOICES, civil_from_days,
    day_key, days_from_civil, key_days,
};
use adacik_core::event::{Event, Patch};
use adacik_core::notif::{Notif, Toast};
use adacik_core::when;
use adacik_tools::ics;
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Cal, CalCell, CalFeed, CalRow, Ctx, Island, now_ms, parse_hex, rgb, with_ctx};
use adacik_core::{lang, say, sayf};

const DAY_MS: i64 = 86_400_000;
/// main.js `setTimeout(syncCalendars, 6000)` / `setInterval(syncCalendars, 15 * 60 * 1000)`.
const FIRST_SYNC: Duration = Duration::from_secs(6);
const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
/// The Windows calendar is read from local midnight 31 days back, 151 days long (calendar.ps1
/// `-PastDays 31`, 120 days ahead plus the past).
const WIN_PAST_DAYS: i64 = 31;
const WIN_DAYS: i64 = 151;
/// Month change: the new dates come in from this far to the side (app.js `D = 28`).
const SLIDE_PX: f32 = 28.0;

/// Local UTC offset (minutes, east positive) in effect at `ms`.
pub(crate) fn off_min(ms: i64) -> i64 {
    let t = adacik_win::local_stamp(ms);
    let local = days_from_civil(t.year as i64, t.month as i64, t.day as i64) * 1440 + t.hour as i64 * 60 + t.minute as i64;
    local - ms.div_euclid(60_000)
}

/// Local day number (days since 1970-01-01) of `ms`.
pub(crate) fn local_day(ms: i64) -> i64 {
    let t = adacik_win::local_stamp(ms);
    days_from_civil(t.year as i64, t.month as i64, t.day as i64)
}

/// Local midnight (ms) of day `d`.
fn midnight(d: i64) -> i64 {
    let guess = d * DAY_MS;
    (d * 1440 - off_min(guess)) * 60_000
}

/// `hm(t)`: local HH:MM.
fn hm(ms: i64) -> String {
    let t = adacik_win::local_stamp(ms);
    format!("{:02}:{:02}", t.hour, t.minute)
}

/// 0 = Sunday (JS `getDay()`); 1970-01-01 was a Thursday.
fn weekday(d: i64) -> usize {
    (d + 4).rem_euclid(7) as usize
}

/// app.js `isoWeek(d)`.
pub(crate) fn iso_week(d: i64) -> i64 {
    let n = match weekday(d) {
        0 => 7,
        w => w as i64,
    };
    let thu = d + 4 - n;
    let (y, _, _) = civil_from_days(thu);
    (thu - days_from_civil(y, 1, 1)) / 7 + 1
}

/// tr-TR `{ weekday: 'short', day: 'numeric', month: 'short' }`, e.g. "6 Ara Cmt".
fn short_date(d: i64) -> String {
    let (_, m, day) = civil_from_days(d);
    format!("{day} {} {}", lang::month_short(m as usize), lang::weekday_short(weekday(d)))
}

/// Bytes of the base-36 form of `n` (app.js `Date.now().toString(36)`).
fn base36(mut n: u64) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

pub(crate) struct CalState {
    cache: CalCache,
    cfg: CalSync,
    local: LocalEvents,
    /// `calM` (year, month 1..=12) and `calSel` (local day number): kept for the session.
    month: (i64, i64),
    sel: i64,
    /// A sync is on its way; `again` asks for one more when it ends (a source changed meanwhile).
    syncing: bool,
    again: bool,
    /// A sync came due while nobody could see the island; it runs when the screen comes back.
    missed: bool,
    /// The feed just added: its result is announced when the sync that includes it ends.
    added: Option<String>,
    reminded: HashSet<String>,
    sync_timer: slint::Timer,
    remind_timer: slint::Timer,
    slide_timer: slint::Timer,
    /// Drops the leaving month's copy once it has slid out.
    ghost_timer: slint::Timer,
}

impl CalState {
    pub(crate) fn new(cache: CalCache, cfg: CalSync, local: LocalEvents) -> CalState {
        let today = local_day(now_ms());
        let (y, m, _) = civil_from_days(today);
        CalState {
            cache,
            cfg,
            local,
            month: (y, m),
            sel: today,
            syncing: false,
            again: false,
            missed: false,
            added: None,
            reminded: HashSet::new(),
            sync_timer: slint::Timer::default(),
            remind_timer: slint::Timer::default(),
            slide_timer: slint::Timer::default(),
            ghost_timer: slint::Timer::default(),
        }
    }

    /// `srcColor(src)` as a colour; `None` = the accent.
    fn src_color(&self, src: &str) -> Option<Color> {
        self.cfg.src_color(src).and_then(|c| parse_hex(&c)).map(rgb)
    }

    pub(crate) fn feeds_len(&self) -> usize {
        self.cfg.feeds.len()
    }
}

impl Ctx {
    fn cal_view(&self) -> Option<(Island, String)> {
        let ui = self.ui.upgrade()?;
        if !self.open.get() || !ui.get_mounted() {
            return None;
        }
        let v = ui.get_view().to_string();
        Some((ui, v))
    }

    /// Arms the first sync (6 s after start).
    pub(crate) fn cal_start(&self) {
        self.cal.borrow().sync_timer.start(slint::TimerMode::SingleShot, FIRST_SYNC, || {
            with_ctx(|ctx| ctx.cal_sync_due());
        });
        self.cal_remind();
    }

    /// The periodic sync came due.
    fn cal_sync_due(&self) {
        if !self.screen_active.get() {
            self.cal.borrow_mut().missed = true;
            return;
        }
        self.cal_sync();
    }

    /// Screen on and unlocked again: a sync missed meanwhile runs now; reminders are re-checked.
    pub(crate) fn cal_screen(&self, active: bool) {
        if active && std::mem::take(&mut self.cal.borrow_mut().missed) {
            self.cal_sync();
        }
        if active {
            self.cal_remind();
        }
    }

    /// `syncCalendars()`: one at a time; a request during a sync runs right after it.
    pub(crate) fn cal_sync(&self) {
        let (windows, feeds) = {
            let mut c = self.cal.borrow_mut();
            c.sync_timer.stop();
            c.missed = false;
            if c.syncing {
                c.again = true;
                return;
            }
            c.syncing = true;
            (c.cfg.windows, c.cfg.feeds.iter().map(|f| (f.id.clone(), f.url.clone())).collect::<Vec<_>>())
        };
        self.cal_paint_bar();
        self.net.calendar(move || Event::Calendar(Box::new(sync_job(windows, &feeds))));
    }

    pub(crate) fn on_calendar(&self, cache: CalCache) {
        let (rerun, added) = {
            let mut c = self.cal.borrow_mut();
            c.cache = cache;
            c.syncing = false;
            let rerun = std::mem::take(&mut c.again);
            // the result of a just-added feed is told once the sync that included it is back
            let added = if rerun { None } else { c.added.take() };
            (rerun, added)
        };
        let v = self.cal.borrow().cache.to_value();
        self.save(Patch::Set { key: "calCache".into(), value: v });
        if let Some(id) = added {
            let msg = match self.cal.borrow().cache.status_of(&id) {
                Some(s) if s.ok => sayf!("{} etkinlik eklendi", "{} events added", s.count),
                Some(s) => sayf!("Takvim alınamadı: {}", "The calendar could not be read: {}", s.error),
                None => say!("Takvim alınamadı: bilinmeyen hata", "The calendar could not be read: unknown error").into(),
            };
            self.toast(&msg);
        }
        if rerun {
            self.cal_sync();
        } else {
            self.cal.borrow().sync_timer.start(slint::TimerMode::SingleShot, SYNC_EVERY, || {
                with_ctx(|ctx| ctx.cal_sync_due());
            });
        }
        self.cal_repaint();
        self.cal_remind();
    }

    /// Repaints whichever calendar page is open.
    fn cal_repaint(&self) {
        let Some((ui, v)) = self.cal_view() else { return };
        match v.as_str() {
            "calendar" => self.cal_draw(&ui),
            "calsrc" => self.cal_paint_src(&ui),
            _ => {}
        }
    }

    pub(crate) fn cal_enter(&self, ui: &Island, view: &str) {
        match view {
            "calendar" => {
                let g = ui.global::<Cal>();
                g.set_snap(false);
                g.set_shift(0.0);
                self.cal_draw(ui);
            }
            "calsrc" => self.cal_paint_src(ui),
            _ => {}
        }
    }

    /// Leaving the calendar pages drops their models.
    pub(crate) fn cal_leave(&self, ui: &Island) {
        let g = ui.global::<Cal>();
        g.set_cells(ModelRc::default());
        g.set_weeks(ModelRc::default());
        g.set_old_cells(ModelRc::default());
        g.set_old_weeks(ModelRc::default());
        g.set_rows(ModelRc::default());
        g.set_up(ModelRc::default());
        g.set_feeds(ModelRc::default());
        self.cal.borrow().slide_timer.stop();
        self.cal.borrow().ghost_timer.stop();
    }

    fn cal_paint_bar(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Cal>();
        let c = self.cal.borrow();
        g.set_syncing(c.syncing);
        g.set_sync_text(if c.syncing {
            say!("Eşitleniyor…", "Syncing…").into()
        } else if c.cache.last > 0 {
            sayf!("{} eşitlendi", "Synced at {}", hm(c.cache.last)).into()
        } else {
            SharedString::new()
        });
    }

    /// vCal `draw()`.
    fn cal_draw(&self, ui: &Island) {
        self.cal_paint_bar();
        let g = ui.global::<Cal>();
        let c = self.cal.borrow();
        let accent = Color::default();
        let (y, m) = c.month;
        let first = days_from_civil(y, m, 1);
        let start = first - ((weekday(first) + 6) % 7) as i64;
        let today = local_day(now_ms());
        // days of this 6-week grid with synced events (multi-day events mark every day they cover)
        let g0 = midnight(start);
        let g1 = g0 + 42 * DAY_MS;
        let mut synced = HashSet::new();
        for e in &c.cache.events {
            if e.end < g0 || e.start > g1 {
                continue;
            }
            let mut d = local_day(e.start.max(g0));
            let stop = e.end.max(e.start + 1);
            for _ in 0..42 {
                let t = midnight(d);
                if t >= stop || t > g1 {
                    break;
                }
                synced.insert(d);
                d += 1;
            }
        }
        let mut weeks = Vec::with_capacity(6);
        let mut cells = Vec::with_capacity(42);
        for r in 0..6 {
            weeks.push(SharedString::from(iso_week(start + r * 7).to_string()));
            for col in 0..7 {
                let d = start + r * 7 + col;
                let (_, dm, dd) = civil_from_days(d);
                let k = day_key(d);
                let ev = c.local.get(&k).is_some_and(|l| !l.is_empty()) || synced.contains(&d);
                cells.push(CalCell {
                    day: dd.to_string().into(),
                    we: col > 4,
                    oth: dm != m,
                    today: d == today,
                    sel: d == c.sel,
                    ev,
                    key: k.into(),
                });
            }
        }
        g.set_month(lang::month(m as usize).into());
        g.set_year(y.to_string().into());
        g.set_weeks(ModelRc::new(VecModel::from(weeks)));
        g.set_cells(ModelRc::new(VecModel::from(cells)));
        // .side
        let (_, sm, sd) = civil_from_days(c.sel);
        g.set_wd(lang::upper(lang::weekday(weekday(c.sel))).into());
        g.set_big(format!("{sd} {}", lang::month(sm as usize)).into());
        g.set_sub(sayf!("{}{}. hafta", "{}Week {}", if c.sel == today { say!("Bugün · ", "Today · ") } else { "" }, iso_week(c.sel)).into());
        let sk = day_key(c.sel);
        let day0 = midnight(c.sel);
        let mut evs: Vec<(String, CalRow)> = Vec::new();
        for e in c.local.get(&sk).into_iter().flatten() {
            let sort = if e.t == when::ALL_DAY { String::new() } else { e.t.clone() };
            evs.push((
                sort,
                CalRow {
                    time: if e.t == when::ALL_DAY { say!("Tüm gün", "All day") } else { &e.t }.into(),
                    title: e.text.as_str().into(),
                    loc: SharedString::new(),
                    join: SharedString::new(),
                    color: accent,
                    accent: true,
                    from: "Nesos".into(),
                    local: true,
                    id: e.id.to_string().into(),
                },
            ));
        }
        for e in ics::events_on_day(&c.cache.events, day0) {
            let color = c.src_color(&e.src);
            evs.push((
                if e.all_day { String::new() } else { hm(e.start) },
                CalRow {
                    time: if e.all_day { say!("Tüm gün", "All day").into() } else { format!("{}–{}", hm(e.start), hm(e.end)).into() },
                    title: e.title.as_str().into(),
                    loc: cal::place(&e.loc).into(),
                    join: cal::call(&e.loc).filter(|_| e.end > now_ms()).map_or("", |c| c.0).into(),
                    color: color.unwrap_or(accent),
                    accent: color.is_none(),
                    from: c.cfg.src_name(&e.src).into(),
                    local: false,
                    id: SharedString::new(),
                },
            ));
        }
        evs.sort_by(|a, b| a.0.cmp(&b.0));
        g.set_rows(ModelRc::new(VecModel::from(evs.into_iter().map(|x| x.1).collect::<Vec<_>>())));
        // Yaklaşanlar: local entries of later days, then the next 8 synced events after this day
        let day_end = day0 + DAY_MS;
        let mut up: Vec<(i64, i64, String, Option<Color>)> = Vec::new();
        for (k, list) in c.local.range::<String, _>((std::ops::Bound::Excluded(&sk), std::ops::Bound::Unbounded)) {
            let Some(d) = key_days(k) else { continue };
            for e in list {
                let t = midnight(d) + cal::hhmm(&e.t).unwrap_or(0) * 60_000;
                up.push((t, d, format!("{} {}", e.t, e.text), None));
            }
        }
        for e in c.cache.events.iter().filter(|e| e.start >= day_end).take(8) {
            let label = if e.all_day { e.title.clone() } else { format!("{} {}", hm(e.start), e.title) };
            up.push((e.start, local_day(e.start), label, c.src_color(&e.src)));
        }
        up.sort_by_key(|u| u.0);
        let up: Vec<CalRow> = up
            .into_iter()
            .take(4)
            .map(|(_, d, label, color)| CalRow {
                time: short_date(d).into(),
                title: label.into(),
                loc: SharedString::new(),
                join: SharedString::new(),
                color: color.unwrap_or(accent),
                accent: color.is_none(),
                from: SharedString::new(),
                local: false,
                id: SharedString::new(),
            })
            .collect();
        g.set_up(ModelRc::new(VecModel::from(up)));
    }

    /// `slideMonth(dir)`: the new dates are placed `dir * 28` px to the side without animation,
    /// then glide into place (the Slint side animates `shift` once `snap` is cleared), while a
    /// copy of the old month (the same models, nothing rebuilt) slides the other way and fades.
    fn cal_slide(&self, ui: &Island, dir: i64) {
        let g = ui.global::<Cal>();
        let reduce = ui.global::<crate::Theme>().get_reduce_motion();
        if !reduce {
            g.set_old_month(g.get_month());
            g.set_old_year(g.get_year());
            g.set_old_weeks(g.get_weeks());
            g.set_old_cells(g.get_cells());
            g.set_snap(true);
            g.set_shift(dir as f32 * SLIDE_PX);
            g.set_shift_out(dir as f32 * SLIDE_PX);
            // after its 260 ms slide (plus the frame that starts it)
            self.cal.borrow().ghost_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(320), || {
                with_ctx(|ctx| {
                    if let Some(ui) = ctx.ui.upgrade() {
                        let g = ui.global::<Cal>();
                        g.set_old_cells(ModelRc::default());
                        g.set_old_weeks(ModelRc::default());
                    }
                });
            });
        }
        self.cal_draw(ui);
        if reduce {
            return;
        }
        // The next turn of the event loop, after the snapped frame has been laid out.
        self.cal.borrow().slide_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(16), || {
            with_ctx(|ctx| {
                if let Some(ui) = ctx.ui.upgrade() {
                    let g = ui.global::<Cal>();
                    g.set_snap(false);
                    g.set_shift(0.0);
                }
            });
        });
    }

    fn cal_month_step(&self, dir: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut c = self.cal.borrow_mut();
            let (y, m) = c.month;
            let idx = y * 12 + (m - 1) + dir as i64;
            c.month = (idx.div_euclid(12), idx.rem_euclid(12) + 1);
        }
        self.cal_slide(&ui, dir.signum() as i64);
    }

    fn cal_pick(&self, key: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(d) = key_days(key) else { return };
        self.cal_select(&ui, d);
    }

    fn cal_select(&self, ui: &Island, d: i64) {
        let dir = {
            let mut c = self.cal.borrow_mut();
            c.sel = d;
            let (y, m, _) = civil_from_days(d);
            if (y, m) == c.month {
                0
            } else {
                // a day of the next / previous month
                let dir = if (y, m) > c.month { 1 } else { -1 };
                c.month = (y, m);
                dir
            }
        };
        if dir == 0 {
            self.cal_draw(ui);
        } else {
            self.cal_slide(ui, dir);
        }
    }

    fn cal_save_local(&self) {
        let v = cal::local_events_to_value(&self.cal.borrow().local);
        self.save(Patch::Set { key: "events".into(), value: v });
    }

    /// vCal `add()`, with the day in the text too (core::when). True when the field should be
    /// cleared.
    fn cal_add(&self, v: &str) -> bool {
        if v.trim().is_empty() {
            return false;
        }
        let sel = self.cal.borrow().sel;
        let now = adacik_win::local_stamp(now_ms());
        let minutes = now.hour as i64 * 60 + now.minute as i64;
        let Some(e) = when::parse(v, local_day(now_ms()), sel, minutes) else {
            self.toast(say!("Etkinliğin adını da yaz: yarın 15:00 dişçi", "Name the event too: tomorrow 3 pm dentist"));
            return false;
        };
        let day = e.day;
        self.cal_put(e);
        if let Some(ui) = self.ui.upgrade() {
            // Shows where the entry went.
            if day == sel {
                self.cal_draw(&ui);
            } else {
                self.cal_select(&ui, day);
            }
        }
        true
    }

    /// A new entry of our own, saved and with its reminder set.
    pub(crate) fn cal_put(&self, e: when::Entry) {
        let when::Entry { day, t, text } = e;
        self.cal.borrow_mut().local.entry(day_key(day)).or_default().push(LocalEvent { id: now_ms(), t, text });
        self.cal_save_local();
        self.cal_remind();
    }

    /// The panel is about to open on this day (from the closed island), with the time in the field.
    pub(crate) fn cal_open_day(&self, ui: &Island, day: i64, t: &str) {
        {
            let mut c = self.cal.borrow_mut();
            let (y, m, _) = civil_from_days(day);
            (c.sel, c.month) = (day, (y, m));
        }
        ui.global::<Cal>().set_draft(if t.contains(':') { format!("{t} ").into() } else { Default::default() });
        ui.set_view_title(say!("Takvim", "Calendar").into());
        ui.set_view("calendar".into());
    }

    fn cal_remove(&self, id: &str) {
        {
            let mut c = self.cal.borrow_mut();
            let k = day_key(c.sel);
            if let Some(list) = c.local.get_mut(&k) {
                list.retain(|e| e.id.to_string() != id);
                if list.is_empty() {
                    c.local.remove(&k);
                }
            }
        }
        self.cal_save_local();
        if let Some(ui) = self.ui.upgrade() {
            self.cal_draw(&ui);
        }
        self.cal_remind();
    }

    fn cal_save_cfg(&self) {
        let v = self.cal.borrow().cfg.to_value();
        self.save(Patch::Set { key: "calsync".into(), value: v });
    }

    /// vCalSrc.
    fn cal_paint_src(&self, ui: &Island) {
        let g = ui.global::<Cal>();
        let c = self.cal.borrow();
        let stat = |id: &str| match c.cache.status_of(id) {
            None => (say!("Henüz eşitlenmedi", "Not synced yet").to_string(), 0),
            Some(s) if s.ok => (format!("{} etkinlik", s.count), 1),
            Some(s) => (s.error.clone(), 2),
        };
        g.set_win_on(c.cfg.windows);
        let (ws, wk) = stat("windows");
        g.set_win_stat(ws.into());
        g.set_win_kind(wk);
        let feeds: Vec<CalFeed> = c
            .cfg
            .feeds
            .iter()
            .map(|f| {
                let (s, k) = stat(&f.id);
                CalFeed {
                    name: f.name.as_str().into(),
                    url: format!("{}…", short_url(&f.url)).into(),
                    color: parse_hex(&f.color).map(rgb).unwrap_or_default(),
                    stat: s.into(),
                    kind: k,
                }
            })
            .collect();
        g.set_feeds(ModelRc::new(VecModel::from(feeds)));
        g.set_remind(REMIND_CHOICES.iter().position(|v| *v == c.cfg.remind).map_or(-1, |i| i as i32));
    }

    fn cal_win_toggle(&self) {
        {
            let mut c = self.cal.borrow_mut();
            c.cfg.windows = !c.cfg.windows;
        }
        self.cal_save_cfg();
        self.cal_repaint();
        self.cal_sync();
    }

    fn cal_feed_remove(&self, i: i32) {
        {
            let mut c = self.cal.borrow_mut();
            if i < 0 || i as usize >= c.cfg.feeds.len() {
                return;
            }
            c.cfg.feeds.remove(i as usize);
        }
        self.cal_save_cfg();
        self.cal_repaint();
        if let Some(ui) = self.ui.upgrade() {
            self.apply_view_size(&ui);
        }
        self.cal_sync();
    }

    /// vCalSrc `add()`; true when the fields should be cleared (the page is redrawn).
    fn cal_feed_add(&self, name: &str, url: &str) -> bool {
        let url = url.trim();
        if url.is_empty() {
            return false;
        }
        if !ics::is_feed_url(url) {
            self.toast(say!("Bağlantı https:// veya webcal:// ile başlamalı", "The link must start with https:// or webcal://"));
            return false;
        }
        {
            let mut c = self.cal.borrow_mut();
            if c.cfg.feeds.iter().any(|f| f.url == url) {
                drop(c);
                self.toast(say!("Bu takvim zaten bağlı", "This calendar is already connected"));
                return false;
            }
            let id = format!("f{}", base36(now_ms().max(0) as u64));
            let n = c.cfg.feeds.len();
            let name = name.trim();
            c.cfg.feeds.push(Feed {
                id: id.clone(),
                name: if name.is_empty() { sayf!("Takvim {}", "Calendar {}", n + 1) } else { name.to_string() },
                url: url.to_string(),
                color: FEED_COLORS[n % FEED_COLORS.len()].to_string(),
            });
            c.added = Some(id);
        }
        self.cal_save_cfg();
        self.toast(say!("Eşitleniyor…", "Syncing…"));
        self.cal_repaint();
        if let Some(ui) = self.ui.upgrade() {
            self.apply_view_size(&ui);
        }
        self.cal_sync();
        true
    }

    fn cal_remind_set(&self, i: i32) {
        let Some(&v) = REMIND_CHOICES.get(i.max(0) as usize) else { return };
        self.cal.borrow_mut().cfg.remind = v;
        self.cal_save_cfg();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Cal>().set_remind(i);
        }
        self.cal_remind();
    }

    /// The video call a reminder leads to, until its event is over.
    pub(crate) fn cal_call(&self, n: &Notif) -> Option<String> {
        /// A reminder comes at most this long before its event.
        const AHEAD: i64 = DAY_MS;
        if n.to != "calendar" {
            return None;
        }
        let now = now_ms();
        let c = self.cal.borrow();
        let mine = |e: &&CalEvent| e.title == n.title && e.end > now && (n.at - 60_000..n.at + AHEAD).contains(&e.start);
        c.cache.events.iter().filter(mine).find_map(|e| cal::call(&e.loc)).map(|l| l.0.to_string())
    }

    /// The reminder check: whatever is due now is told (once), then one timer waits for the next.
    pub(crate) fn cal_remind(&self) {
        let now = now_ms();
        let off = off_min(now);
        let (due, next) = {
            let c = self.cal.borrow();
            let items = cal::upcoming(&c.cache, &c.local, &c.cfg, now, off);
            let (due, next) = cal::reminders_due(&items, c.cfg.remind, now);
            (due.into_iter().filter(|r| !c.reminded.contains(&r.key)).cloned().collect::<Vec<_>>(), next)
        };
        for it in due {
            self.cal.borrow_mut().reminded.insert(it.key.clone());
            let mins = ((it.start - now) as f64 / 60_000.0).round().max(1.0) as i64;
            if self.open.get() {
                self.toast(&sayf!("{} · {mins} dk sonra", "{} · in {mins} min", it.title));
            } else {
                let loc = if it.loc.is_empty() { String::new() } else { format!(" · {}", cal::place(&it.loc)) };
                let body = sayf!("{} · {mins} dk sonra{loc}", "{} · in {mins} min{loc}", hm(it.start));
                self.notify(
                    Toast { app: sayf!("Takvim · {}", "Calendar · {}", it.src), aid: String::new(), title: it.title, body },
                    None,
                    "calendar",
                );
            }
        }
        let c = self.cal.borrow();
        match next {
            Some(at) => {
                let wait = Duration::from_millis((at - now).max(1000) as u64);
                c.remind_timer.start(slint::TimerMode::SingleShot, wait, || with_ctx(|ctx| ctx.cal_remind()));
            }
            None => c.remind_timer.stop(),
        }
    }
}

/// The feed's address without its scheme, cut at 48 characters (vCalSrc).
fn short_url(url: &str) -> String {
    let l = url.to_ascii_lowercase();
    let rest = ["https://", "http://", "webcal://"].iter().find(|p| l.starts_with(*p)).map_or(url, |p| &url[p.len()..]);
    rest.chars().take(48).collect()
}

/// calsync.js `syncAll` with its I/O, on the sync thread: the Windows calendar, then every feed
/// at once (like `Promise.all`), each on its own short-lived thread.
fn sync_job(windows: bool, feeds: &[(String, String)]) -> CalCache {
    let now = now_ms();
    let off = off_min(now);
    let win = windows.then(|| {
        let from = (local_day(now) - WIN_PAST_DAYS) * 1440 * 60_000 - off * 60_000;
        match adacik_win::read_appointments(from, WIN_DAYS) {
            Some(list) => Ok(list
                .into_iter()
                .map(|a| ics::windows_event(a.start, &a.title, a.min, a.all_day, &a.loc, Some(&a.cal)))
                .collect()),
            None => Err(say!("Windows Takvimi okunamadı", "Windows Calendar could not be read").to_string()),
        }
    });
    let texts: Vec<Result<String, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = feeds
            .iter()
            .map(|(_, url)| {
                std::thread::Builder::new()
                    .name("adacik-net".into())
                    .stack_size(256 * 1024)
                    .spawn_scoped(s, move || fetch_feed(url))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| match h {
                Ok(h) => h.join().unwrap_or_else(|_| Err(say!("Alınamadı", "Could not be read").into())),
                Err(_) => Err(say!("Alınamadı", "Could not be read").into()),
            })
            .collect()
    });
    let inputs: Vec<ics::FeedInput> = feeds
        .iter()
        .zip(&texts)
        .map(|((id, _), t)| ics::FeedInput { id, text: t.as_deref().map_err(Clone::clone) })
        .collect();
    ics::sync_all(win, &inputs, now, off as i32)
}

/// calsync.js `fetchIcs`: a local `.ics` path is read from disk, anything else downloaded and
/// checked for `BEGIN:VCALENDAR`.
fn fetch_feed(url: &str) -> Result<String, String> {
    let url = ics::normalize_feed_url(url);
    if ics::is_local_path(&url) {
        return std::fs::read_to_string(&url).map_err(|_| say!("Alınamadı", "Could not be read").to_string());
    }
    let text = adacik_net::ics::fetch(&url)?;
    ics::check_ics_body(&text)?;
    Ok(text)
}

/// Connects the `Cal` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Cal>();
    let c = ctx.clone();
    g.on_month_step(move |d| c.cal_month_step(d));
    let c = ctx.clone();
    g.on_pick(move |k: SharedString| c.cal_pick(&k));
    let c = ctx.clone();
    g.on_add(move |t: SharedString| c.cal_add(&t));
    let c = ctx.clone();
    g.on_join(|link| {
        // the address comes from the row: open nothing that is not a call
        if let Some((link, _)) = cal::call(&link) {
            adacik_win::launch(link);
        }
    });
    g.on_remove(move |id: SharedString| c.cal_remove(&id));
    let c = ctx.clone();
    g.on_sync(move || {
        // vCalSrc's "Şimdi eşitle" says so; the bar's refresh button shows it in the bar
        if c.ui.upgrade().is_some_and(|ui| ui.get_view() == "calsrc") {
            c.toast(say!("Eşitleniyor…", "Syncing…"));
        }
        c.cal_sync();
    });
    let c = ctx.clone();
    g.on_win_toggle(move || c.cal_win_toggle());
    let c = ctx.clone();
    g.on_feed_remove(move |i| c.cal_feed_remove(i));
    let c = ctx.clone();
    g.on_feed_add(move |n: SharedString, u: SharedString| c.cal_feed_add(&n, &u));
    let c = ctx.clone();
    g.on_remind_set(move |i| c.cal_remind_set(i));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_and_dates() {
        // 2026-12-05 is a Saturday in ISO week 49; 2027-01-01 (Friday) belongs to 2026-W53
        let d = days_from_civil(2026, 12, 5);
        assert_eq!(weekday(d), 6);
        assert_eq!(iso_week(d), 49);
        assert_eq!(iso_week(days_from_civil(2027, 1, 1)), 53);
        assert_eq!(iso_week(days_from_civil(2024, 12, 30)), 1);
        assert_eq!(short_date(d), "5 Ara Cmt");
    }

    #[test]
    fn ids_and_urls() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(1_700_000_000_000), "loyw3v28");
        assert_eq!(short_url("webcal://calendar.example.com/x.ics"), "calendar.example.com/x.ics");
        assert_eq!(short_url(&format!("https://{}", "a".repeat(60))).len(), 48);
    }
}
