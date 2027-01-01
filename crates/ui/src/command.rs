//! The command bar (Ctrl+Alt+K; not in Electron, the user chose look "B"): one field that opens
//! programs, works out sums and prices, sets the timer, reminders and calendar entries and takes
//! notes, with what Enter would do listed under it.
//!
//! What a line means is `adacik_tools::command`'s; this module has the list on screen and does
//! what is chosen. The programs' list, their icons and the rate table are only there while the bar
//! is.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adacik_core::event::{EventSender, Pixels};
use adacik_core::rates;
use adacik_core::start::App;
use adacik_tools::command::{self, Act, Hit, Known, Media};
use adacik_tools::fx::Rates;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::remind::clock;
use crate::shot::{ActTarget, Tint, icon};
use crate::{Cmd, CmdRow, Ctx, Island};
use adacik_core::{say, sayf};

pub(crate) const VIEW: &str = "cmd";
/// The field with the panel's edges, a row with the gap under it, and how many rows are in sight.
const BAR_H: f64 = 18.0 + 34.0;
const BAR_W: f64 = 440.0;
const ROW_H: f64 = 46.0;
const BAR_ROWS: usize = 6;
/// A program's icon, logical px.
const ICON: f32 = 24.0;

pub(crate) struct CmdState {
    tx: EventSender,
    line: String,
    /// `None`: not read yet.
    apps: Option<Vec<App>>,
    hits: Vec<Hit>,
    sel: usize,
    /// Enter came before the programs did: it is done once they are here.
    run_later: bool,
    table: Option<Rates>,
    /// The table is an old one, for want of a connection.
    stale: bool,
    /// The rates did not come; not asked for again while the bar is open.
    no_rates: bool,
    icons: HashMap<String, slint::Image>,
    asked: HashSet<String>,
}

impl CmdState {
    pub(crate) fn new(tx: EventSender) -> CmdState {
        CmdState {
            tx,
            line: String::new(),
            apps: None,
            hits: Vec::new(),
            sel: 0,
            run_later: false,
            table: None,
            stale: false,
            no_rates: false,
            icons: HashMap::new(),
            asked: HashSet::new(),
        }
    }
}

/// The row's picture (`CmdRow.kind`).
fn kind(a: &Act) -> i32 {
    match a {
        Act::Open(_) => 0,
        Act::Copy(_) | Act::Wait => 1,
        Act::Timer { .. } => 2,
        Act::Remind { .. } => 3,
        Act::Event(_) => 4,
        Act::Note(_) => 5,
        Act::Media(_) => 6,
        Act::Web(_) => 7,
    }
}

impl Ctx {
    /// Ctrl+Alt+K: the bar, or away with it; Ctrl+Alt+H the same for a reminder only (`remind`).
    /// The other one's shortcut turns the bar into it.
    pub(crate) fn cmd_bar(self: &Rc<Self>, remind: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Cmd>();
        let turns = g.get_remind() != remind;
        g.set_remind(remind);
        if turns && self.cmd_shown().is_some() {
            ui.set_bar_early(SharedString::new());
            ui.set_bar_seq(ui.get_bar_seq().wrapping_add(1));
        } else {
            self.bar(VIEW, if remind { say!("Hatırlat", "Remind me") } else { say!("Komut", "Command") });
        }
    }

    pub(crate) fn cmd_enter(&self) {
        adacik_win::start_apps(self.cmd.borrow().tx.clone());
        if self.fx_fresh() {
            self.cmd_table(false);
        }
    }

    pub(crate) fn cmd_leave(&self, ui: &Island) {
        {
            let mut st = self.cmd.borrow_mut();
            *st = CmdState::new(st.tx.clone());
        }
        ui.global::<Cmd>().set_rows(ModelRc::default());
    }

    fn cmd_shown(&self) -> Option<Island> {
        let ui = self.ui.upgrade()?;
        (self.open.get() && ui.get_mounted() && ui.get_view() == VIEW).then_some(ui)
    }

    /// The panel's size for what is listed.
    pub(crate) fn cmd_size(&self) -> (f64, f64) {
        let rows = self.cmd.borrow().hits.len().min(BAR_ROWS);
        (BAR_W, BAR_H + if rows > 0 { 8.0 + rows as f64 * ROW_H } else { 0.0 })
    }

    fn cmd_table(&self, stale: bool) {
        let table = self.fx_cache(|c| c.rates.iter().cloned().collect());
        let mut st = self.cmd.borrow_mut();
        (st.table, st.stale) = (table, stale);
    }

    fn cmd_edited(&self, line: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.cmd.borrow_mut();
            st.line = line.into();
            (st.sel, st.run_later) = (0, false);
        }
        self.cmd_read(&ui);
    }

    /// The line, the programs or the rates changed.
    fn cmd_read(&self, ui: &Island) {
        let ask = {
            let mut st = self.cmd.borrow_mut();
            let st = &mut *st;
            let start = self.start.borrow();
            let known = Known {
                apps: st.apps.as_deref().unwrap_or(&[]),
                used: start.used(),
                rates: st.table.as_ref(),
                stale: st.stale,
                counting: self.tm_counting(),
                playing: self.media.borrow().as_ref().map(|m| m.playing),
            };
            let mut hits = if ui.global::<Cmd>().get_remind() { command::read_reminder(&st.line, clock()) } else { command::read(&st.line, clock(), &known) };
            let wait = hits.iter_mut().find(|h| h.act == Act::Wait);
            let ask = wait.is_some() && !st.no_rates;
            if let Some(h) = wait.filter(|_| st.no_rates) {
                h.title = rates::err_text().into();
            }
            // The chosen row stays chosen when others come in around it.
            let old = st.hits.get(st.sel).filter(|_| st.sel > 0).map(|h| &h.act);
            st.sel = old.and_then(|a| hits.iter().position(|h| h.act == *a)).unwrap_or(0);
            st.hits = hits;
            ask
        };
        if ask {
            self.fx_fetch();
        }
        self.cmd_paint(ui);
        self.apply_view_size(ui);
    }

    fn cmd_paint(&self, ui: &Island) {
        let mut st = self.cmd.borrow_mut();
        let st = &mut *st;
        let mut ask = Vec::new();
        let rows: Vec<CmdRow> = st
            .hits
            .iter()
            .map(|h| {
                let pic = match &h.act {
                    Act::Open(id) => {
                        let pic = st.icons.get(id).cloned();
                        if pic.is_none() && !st.asked.contains(id) {
                            ask.push((id.clone(), false));
                        }
                        pic
                    }
                    _ => None,
                };
                CmdRow {
                    kind: kind(&h.act),
                    title: h.title.as_str().into(),
                    sub: h.sub.as_str().into(),
                    has_pic: pic.is_some(),
                    pic: pic.unwrap_or_default(),
                }
            })
            .collect();
        let g = ui.global::<Cmd>();
        g.set_rows(ModelRc::new(VecModel::from(rows)));
        g.set_sel(st.sel as i32);
        // One icon worker at a time, shared with the start page; its answer paints again.
        if !ask.is_empty() && self.start.borrow_mut().icons_begin() {
            st.asked.extend(ask.iter().map(|a| a.0.clone()));
            let px = (ICON * ui.window().scale_factor()).round() as u32;
            adacik_win::start_icons(st.tx.clone(), ask, px, px);
        }
    }

    pub(crate) fn cmd_apps(self: &Rc<Self>, apps: Vec<App>) {
        let Some(ui) = self.cmd_shown() else { return };
        self.cmd.borrow_mut().apps = Some(apps);
        self.cmd_read(&ui);
        if std::mem::take(&mut self.cmd.borrow_mut().run_later) {
            self.cmd_run(-1);
        }
    }

    pub(crate) fn cmd_icons(&self, icons: &[(String, bool, Pixels)]) {
        let Some(ui) = self.cmd_shown() else { return };
        for (id, _, p) in icons.iter().filter(|i| !i.1) {
            let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h);
            self.cmd.borrow_mut().icons.insert(id.clone(), slint::Image::from_rgba8(px));
        }
        self.cmd_paint(&ui);
    }

    /// The rates came, or did not (`ok`): then an older table has to do.
    pub(crate) fn cmd_rates(&self, ok: bool) {
        let Some(ui) = self.cmd_shown() else { return };
        self.cmd_table(!ok);
        {
            let mut st = self.cmd.borrow_mut();
            st.no_rates = st.table.is_none();
        }
        self.cmd_read(&ui);
    }

    fn cmd_step(&self, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut st = self.cmd.borrow_mut();
        st.sel = st.sel.saturating_add_signed(by as isize).min(st.hits.len().saturating_sub(1));
        ui.global::<Cmd>().set_sel(st.sel as i32);
    }

    /// Does what row `i` says (-1: the chosen one).
    fn cmd_run(self: &Rc<Self>, i: i32) {
        let Some(ui) = self.cmd_shown() else { return };
        let act = {
            let mut st = self.cmd.borrow_mut();
            // A quick "spotify" and Enter would otherwise become a note.
            if i < 0 && !ui.global::<Cmd>().get_remind() && st.apps.is_none() && !st.line.trim().is_empty() {
                st.run_later = true;
                return;
            }
            let i = usize::try_from(i).unwrap_or(st.sel);
            let Some(h) = st.hits.get(i) else { return };
            h.act.clone()
        };
        let (icon, tint, title, sub, target) = match act {
            Act::Wait => return,
            Act::Open(id) => return self.start_app(&id),
            Act::Web(url) => {
                adacik_win::launch(&url);
                return self.cmd_done(&ui);
            }
            Act::Timer { secs, name } => {
                self.tm_begin(secs, &name);
                self.cmd_done(&ui);
                // The bubble beside the island shows it.
                if !self.settings.borrow().timer_pill {
                    self.toast(say!("Zamanlayıcı başladı", "Timer started"));
                }
                return;
            }
            // The closed island shows what the player does.
            Act::Media(m) => {
                match m {
                    Media::Next | Media::Prev => self.skip(m == Media::Next),
                    Media::Play | Media::Pause => {
                        if self.media.borrow().as_ref().is_some_and(|i| i.playing != (m == Media::Play)) {
                            self.toggle_play();
                        }
                    }
                }
                return self.cmd_done(&ui);
            }
            Act::Copy(v) => {
                self.own_clip_text(&v);
                (icon::CHECK, Tint::Ok, say!("Kopyalandı", "Copied").to_string(), v, ActTarget::None)
            }
            Act::Remind { at, name } => {
                let when = self.rem_add(at, &name);
                if self.open.get() && self.pinned.get() {
                    self.cmd_done(&ui);
                    return self.toast(&sayf!("{when} için hatırlatılacak", "Reminder set: {when}"));
                }
                (icon::BELL, Tint::Accent, when, say!("için hatırlatma kuruldu", "reminder set").into(), ActTarget::Page("remind", say!("Hatırlatmalar", "Reminders")))
            }
            Act::Event(e) => {
                let text = e.text.clone();
                self.cal_put(e);
                (icon::CHECK, Tint::Ok, say!("Takvime eklendi", "Added to the calendar").into(), text, ActTarget::Page("calendar", say!("Takvim", "Calendar")))
            }
            Act::Note(t) => {
                self.notes_put(&t);
                (icon::CHECK, Tint::Ok, say!("Not alındı", "Note saved").into(), t, ActTarget::Page("notes", say!("Notlar", "Notes")))
            }
        };
        self.cmd_done(&ui);
        if self.open.get() {
            self.toast(&format!("{title}: {sub}"));
        } else {
            self.banner(icon, tint, &title, &sub, target, 2400);
        }
    }

    /// The bar goes; a panel pinned open goes back to its first page.
    fn cmd_done(self: &Rc<Self>, ui: &Island) {
        if self.pinned.get() {
            ui.set_view_title(SharedString::new());
            ui.set_view(SharedString::new());
        } else {
            self.bar_close();
        }
    }
}

/// Connects the `Cmd` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Cmd>();
    let c = ctx.clone();
    g.on_edited(move |t: SharedString| c.cmd_edited(&t));
    let c = ctx.clone();
    g.on_step(move |by| c.cmd_step(by));
    let c = ctx.clone();
    g.on_run(move |i| c.cmd_run(i));
    let c = ctx.clone();
    g.on_close(move || c.bar_close());
}
