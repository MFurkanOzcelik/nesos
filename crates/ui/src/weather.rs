//! The weather card on the home grid and the weather page (app.js paintWxCard / vWeather,
//! weather.js `get` / `search`).
//!
//! Fetching: only while the panel shows the card or the page. Opening either asks for the
//! forecast, which the cache answers for 20 minutes (same place); after that one `adacik-net`
//! thread fetches it. While the home grid stays open the card asks again every 10 minutes (the
//! reference's `every(upd, 10 * 60e3)`), so a panel left open does not go stale; that timer runs
//! only while the grid is open and the screen is on and unlocked, never while closed, locked or
//! asleep. The page does the same, so its "now" stays now. Offline, a request simply fails and the cached forecast stays on screen.
//!
//! The icons are small SVGs built here (app.js wxIcon) and rasterised by Slint at their display
//! size; they live only while the panel is open.

use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::{Command, Patch};
use adacik_core::calendar::{civil_from_days, key_days};
use adacik_core::weather::{self as wx, Cache, Hour, Loc, Outlook, Place, RAIN_SHOWN, WeatherData, outlook};
use adacik_net::WeatherJob;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, Rest, Theme, Wx, WxDay, WxHour, WxPlace, now_ms, with_ctx};
use adacik_core::{lang, say, sayf};

/// app.js vGrid: `every(upd, 10 * 60e3)` while the grid (and its card) is on screen.
const REFRESH: Duration = Duration::from_secs(10 * 60);
/// vWeather: the city search waits 300 ms after the last keystroke.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Nothing asked yet this session (`WX === null`): "yükleniyor".
    Loading,
    /// The cached forecast (fresh, or stale after a failed refresh).
    Data,
    /// Fetch failed with nothing cached.
    Error,
}

/// Which toast to show once the forecast for a newly chosen place arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Picked,
    Auto,
}

pub(crate) struct WxState {
    cache: Cache,
    shown: Shown,
    /// A fetch is running (weather.js `busy`).
    busy: bool,
    /// The place changed while a fetch was running: fetch again when it ends.
    again: bool,
    after: Option<After>,
    /// The search field as last typed, and the places it found.
    q: String,
    places: Vec<Place>,
    /// The page's chart: which day (0 = today), its hours and the first one's hour of the day.
    day: usize,
    hours: Vec<Hour>,
    first: usize,
}

impl WxState {
    pub(crate) fn new(cache: Cache) -> WxState {
        WxState { cache, shown: Shown::Loading, busy: false, again: false, after: None, q: String::new(), places: Vec::new(), day: 0, hours: Vec::new(), first: 0 }
    }
}

/// app.js WX_TEXT.
fn wx_text(code: Option<i64>) -> &'static str {
    let Some(c) = code else { return "—" };
    match c {
        0 => say!("Açık", "Clear"),
        1 => say!("Az bulutlu", "Mostly clear"),
        2 => say!("Parçalı bulutlu", "Partly cloudy"),
        3 => say!("Kapalı", "Overcast"),
        45 | 48 => say!("Sisli", "Foggy"),
        51..=55 => say!("Çisenti", "Drizzle"),
        56 | 57 => say!("Dondurucu çisenti", "Freezing drizzle"),
        61 => say!("Hafif yağmurlu", "Light rain"),
        63 => say!("Yağmurlu", "Rain"),
        65 => say!("Şiddetli yağmur", "Heavy rain"),
        66 | 67 => say!("Dondurucu yağmur", "Freezing rain"),
        71 => say!("Hafif kar", "Light snow"),
        73 => say!("Karlı", "Snow"),
        75 => say!("Yoğun kar", "Heavy snow"),
        77 => say!("Kar taneleri", "Snow grains"),
        80..=82 => say!("Sağanak yağışlı", "Showers"),
        85 | 86 => say!("Kar sağanağı", "Snow showers"),
        95 => say!("Gök gürültülü", "Thunderstorm"),
        c if c >= 96 => say!("Dolulu fırtına", "Hail storm"),
        _ => "—",
    }
}

/// JS `Math.round` (halves go up, -0 prints as 0).
fn round_js(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

/// app.js `deg`: "12°", "–°" without a value.
fn deg(t: Option<f64>) -> String {
    match t {
        Some(v) if v.is_finite() => format!("{}°", round_js(v)),
        _ => "–°".into(),
    }
}

/// `new Date(date + 'T12:00').toLocaleDateString('tr-TR', { weekday: 'short' })`.
fn weekday_short(date: &str) -> String {
    key_days(date).map(|d| lang::weekday_short((d + 4).rem_euclid(7) as usize).into()).unwrap_or_default()
}

/// "Cumartesi, 2 Ocak".
fn long_date(date: &str) -> String {
    let Some(d) = key_days(date) else { return String::new() };
    let (_, m, day) = civil_from_days(d);
    let (week, month) = (lang::weekday((d + 4).rem_euclid(7) as usize), lang::month(m as usize));
    sayf!("{week}, {day} {month}", "{week}, {month} {day}")
}

/// app.js wxIcon as an SVG document (26-unit box). Cloud, moon, fog and snow take the theme's
/// tones (--wx-*): the light ones vanish on the light theme.
fn icon_svg(code: Option<i64>, day: bool, dark: bool) -> String {
    let (cloud_c, moon_c, fog_c, snow_c) =
        if dark { ("#dfe6ef", "#c9d3ff", "#b9c2cc", "#ffffff") } else { ("#7a8594", "#6f7fd0", "#9aa3ae", "#8fb4d9") };
    let sun = |cx: f64, cy: f64, r: f64| {
        let mut rays = String::new();
        for a in [0.0f64, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
            let t = a.to_radians();
            let (r1, r2) = (r + 2.2, r + 4.4);
            rays.push_str(&format!(
                r#"<path d="M{:.1} {:.1}L{:.1} {:.1}"/>"#,
                cx + r1 * t.cos(),
                cy + r1 * t.sin(),
                cx + r2 * t.cos(),
                cy + r2 * t.sin()
            ));
        }
        format!(
            r##"<g stroke="#ffc53d" fill="#ffc53d" fill-opacity="0.133" stroke-width="1.7" stroke-linecap="round"><circle cx="{cx}" cy="{cy}" r="{r}"/>{rays}</g>"##
        )
    };
    let moon = |cx: f64, cy: f64| {
        format!(
            r#"<path d="M{x} {y}a7 7 0 1 0 5.6 10.6A6 6 0 0 1 {x} {y}z" stroke="{moon_c}" fill="{moon_c}" fill-opacity="0.13" stroke-width="1.7" stroke-linejoin="round"/>"#,
            x = cx + 3.0,
            y = cy - 6.5
        )
    };
    let cloud = |dy: f64| {
        format!(
            r#"<path d="M7.5 {y}h10a4 4 0 0 0 .4-8 5.6 5.6 0 0 0-10.8 1.4A3.4 3.4 0 0 0 7.5 {y}z" stroke="{cloud_c}" fill="{cloud_c}" fill-opacity="0.12" stroke-width="1.7" stroke-linejoin="round"/>"#,
            y = 19.0 + dy
        )
    };
    let drops = |col: &str| {
        format!(r#"<g stroke="{col}" stroke-width="1.8" stroke-linecap="round"><path d="M9 21.2l-.8 1.8M13 21.2l-.8 1.8M17 21.2l-.8 1.8"/></g>"#)
    };
    // `undefined` fails every comparison in the reference and ends in the rain branch.
    let c = code.unwrap_or(i64::MIN);
    let g = if c == 0 {
        if day { sun(13.0, 13.0, 4.6) } else { moon(11.0, 13.0) }
    } else if c == 1 || c == 2 {
        (if day { sun(9.0, 8.5, 3.2) } else { moon(7.0, 9.0) }) + &cloud(1.5)
    } else if c == 3 {
        cloud(0.0)
    } else if c == 45 || c == 48 {
        cloud(-2.0)
            + &format!(r#"<g stroke="{fog_c}" stroke-width="1.7" stroke-linecap="round"><path d="M5 20h12M8 23h11"/></g>"#)
    } else if c >= 95 {
        cloud(-2.5)
            + r##"<path d="M12.5 17.5l-2.5 3.6h3l-2 3.6" stroke="#ffc53d" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"##
    } else if (71..=77).contains(&c) || c == 85 || c == 86 {
        cloud(-2.5)
            + &format!(
                r#"<g fill="{snow_c}"><circle cx="9" cy="21" r="1.1"/><circle cx="13" cy="22.5" r="1.1"/><circle cx="17" cy="21" r="1.1"/></g>"#
            )
    } else {
        cloud(-2.5) + &drops(if (51..=57).contains(&c) { "#7cc4ff" } else { "#4aa3ff" })
    };
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 26 26" width="26" height="26" fill="none">{g}</svg>"#)
}

fn icon(code: Option<i64>, day: bool, dark: bool) -> Image {
    Image::load_from_svg_data(icon_svg(code, day, dark).as_bytes()).unwrap_or_default()
}

/// The days shown as tabs.
const DAYS: usize = 6;

/// The tabs, from today on.
fn day_tabs(d: &WeatherData, today: usize, now: i64, dark: bool) -> Vec<WxDay> {
    (today..d.days.len().min(today + DAYS))
        .map(|i| {
            let o = d.day(i, now);
            WxDay {
                name: if i == today { say!("Bugün", "Today").into() } else { weekday_short(&d.days[i].date).into() },
                icon: icon(o.sky, o.day, dark),
                rain: o.rain.filter(|&r| r >= RAIN_SHOWN).map_or(SharedString::new(), |r| lang::percent(round_js(r)).into()),
                lo: deg(o.lo).into(),
                hi: deg(o.hi).into(),
                said: said(&if i == today { say!("Bugün", "Today").into() } else { long_date(&d.days[i].date) }, &o).into(),
            }
        })
        .collect()
}

/// "6°", or "6° / 9°" (a dash would read as a minus) when they differ as written.
fn span_text(lo: Option<f64>, hi: Option<f64>) -> String {
    let (lo, hi) = (deg(lo), deg(hi));
    if lo == hi { lo } else { format!("{lo} / {hi}") }
}

/// "yağmur %45", "kar", "yağış beklenmiyor".
fn rain_text(o: &Outlook) -> String {
    let what = if o.snow() || (!o.wet() && o.hi.is_some_and(|t| t <= 0.0)) { say!("kar", "snow") } else { say!("yağmur", "rain") };
    match o.rain {
        Some(r) if r >= RAIN_SHOWN => format!("{what} {}", lang::percent(round_js(r))),
        _ if o.wet() => what.into(),
        _ => say!("yağış beklenmiyor", "no rain expected").into(),
    }
}

/// A day or a range for a screen reader.
fn said(name: &str, o: &Outlook) -> String {
    format!("{name}: {}, {}, {}", wx_text(o.sky), span_text(o.lo, o.hi), rain_text(o))
}

fn wind_text(v: Option<f64>) -> String {
    let n = v.filter(|v| v.is_finite()).map_or("–".to_string(), |v| round_js(v).to_string());
    sayf!("{n} km/sa", "{n} km/h")
}

// The chart's drawing, in its own units; WxChart in lib.rs has the same numbers.
const CHART_W: f64 = 444.0;
const CHART_H: f64 = 112.0;
/// Room left and right of the first and the last hour.
const CHART_PAD: f64 = 20.0;
/// Between them the curve, below it the bars of the chance of rain.
const CURVE: (f64, f64) = (8.0, 72.0);
const BAR_MAX: f64 = 30.0;
/// A smaller chance has no bar.
const BAR_FROM: f64 = 5.0;
/// Where the curve ends when there are no bars below it.
const CURVE_LOW: f64 = 98.0;
/// A day whose temperatures hardly differ is a flat line, not a mountain.
const SPAN_MIN: f64 = 6.0;

/// One colour per temperature, the same on every day.
fn heat(t: f64, dark: bool) -> String {
    let stops: [(f64, [f64; 3]); 5] = if dark {
        [(-5.0, [122.0, 150.0, 255.0]), (5.0, [92.0, 180.0, 255.0]), (12.0, [120.0, 208.0, 170.0]), (20.0, [255.0, 197.0, 61.0]), (30.0, [255.0, 122.0, 69.0])]
    } else {
        [(-5.0, [62.0, 84.0, 214.0]), (5.0, [20.0, 112.0, 200.0]), (12.0, [18.0, 128.0, 92.0]), (20.0, [172.0, 104.0, 0.0]), (30.0, [200.0, 62.0, 20.0])]
    };
    let at = stops.iter().rposition(|s| t >= s.0).unwrap_or(0).min(stops.len() - 2);
    let ((a, from), (b, to)) = (stops[at], stops[at + 1]);
    let k = ((t - a) / (b - a)).clamp(0.0, 1.0);
    let c: Vec<u8> = (0..3).map(|i| (from[i] + (to[i] - from[i]) * k).round() as u8).collect();
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn chart_x(i: usize, n: usize) -> f64 {
    CHART_PAD + (CHART_W - 2.0 * CHART_PAD) * i as f64 / (n.max(2) - 1) as f64
}

/// The curve's point of every hour that has a temperature: (hour, x, y).
fn chart_points(hours: &[Hour]) -> Vec<(usize, f64, f64)> {
    let o = outlook(hours, false);
    let (Some(lo), Some(hi)) = (o.lo, o.hi) else { return Vec::new() };
    let span = (hi - lo).max(SPAN_MIN);
    let top = (hi + lo + span) / 2.0;
    let low = if o.rain.is_some_and(|r| r >= BAR_FROM) { CURVE.1 } else { CURVE_LOW };
    let y = |t: f64| CURVE.0 + (top - t) / span * (low - CURVE.0);
    hours.iter().enumerate().filter_map(|(i, h)| Some((i, chart_x(i, hours.len()), y(h.t?)))).collect()
}

fn chart_svg(hours: &[Hour], dark: bool) -> String {
    let pts = chart_points(hours);
    let mut bars = String::new();
    for (i, h) in hours.iter().enumerate() {
        let Some(r) = h.rain.filter(|&r| r >= BAR_FROM) else { continue };
        let (x, high) = (chart_x(i, hours.len()), r.min(100.0) / 100.0 * BAR_MAX);
        bars.push_str(&format!(r#"<rect x="{:.1}" y="{:.1}" width="11" height="{high:.1}" rx="{:.1}"/>"#, x - 5.5, CHART_H - high, (high / 2.0).min(3.0)));
    }
    let (mut path, mut stops) = (String::new(), String::new());
    for (k, &(i, x, y)) in pts.iter().enumerate() {
        if k == 0 {
            path.push_str(&format!("M{x:.1} {y:.1}"));
        } else {
            // Catmull-Rom through the points
            let p = |j: usize| (pts[j.min(pts.len() - 1)].1, pts[j.min(pts.len() - 1)].2);
            let (a, b, c, d) = (p(k.saturating_sub(2)), p(k - 1), p(k), p(k + 1));
            path.push_str(&format!(
                "C{:.1} {:.1} {:.1} {:.1} {x:.1} {y:.1}",
                b.0 + (c.0 - a.0) / 6.0,
                b.1 + (c.1 - a.1) / 6.0,
                c.0 - (d.0 - b.0) / 6.0,
                c.1 - (d.1 - b.1) / 6.0
            ));
        }
        let t = hours[i].t.unwrap_or_default();
        stops.push_str(&format!(r#"<stop offset="{:.4}" stop-color="{}"/>"#, x / CHART_W, heat(t, dark)));
    }
    let rain = if dark { "#4aa3ff" } else { "#1f7fd6" };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {CHART_W} {CHART_H}" width="{CHART_W}" height="{CHART_H}" fill="none"><defs><linearGradient id="t" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="{CHART_W}" y2="0">{stops}</linearGradient></defs><g fill="{rain}" fill-opacity="0.6">{bars}</g><path d="{path}" stroke="url(#t)" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    )
}

/// The labels: temperature and time at every third hour, and the line at midnight.
fn chart_labels(hours: &[Hour], first: usize, today: bool) -> Vec<WxHour> {
    chart_points(hours)
        .into_iter()
        .filter(|&(i, ..)| i % 3 == 0 || (first + i) % 24 == 0)
        .map(|(i, x, y)| WxHour {
            i: i as i32,
            temp: if i % 3 == 0 { deg(hours[i].t).into() } else { SharedString::new() },
            time: match i {
                0 if today => say!("Şimdi", "Now").into(),
                _ if i % 3 == 0 => format!("{:02}", (first + i) % 24).into(),
                _ => SharedString::new(),
            },
            x: (x / CHART_W) as f32,
            y: (y / CHART_H) as f32,
            midnight: i > 0 && (first + i) % 24 == 0,
        })
        .collect()
}

/// "18:00 – 21:00", "18:00", "Şimdi – 21:00".
fn range_text(a: usize, b: usize, first: usize, today: bool) -> String {
    let name = |i: usize| if i == 0 && today { say!("Şimdi", "Now").into() } else { format!("{:02}:00", (first + i) % 24) };
    if a == b { name(a) } else { format!("{} – {}", name(a), name(b)) }
}

impl Ctx {
    pub(crate) fn wx_save_settings(&self) {
        let snapshot = Box::new(self.settings.borrow().clone());
        // Err only when the saver is gone, i.e. the app is shutting down.
        let _ = self.commands.send(Command::SaveSettings(snapshot));
    }

    /// A page (or the home grid) came on screen.
    pub(crate) fn enter_net_view(&self, view: &str) {
        match view {
            "" if self.settings.borrow().weather => {
                self.paint_wx();
                self.wx_get(false);
                self.wx_repeat();
            }
            "weather" => {
                self.wx.borrow_mut().day = 0;
                self.paint_wx();
                self.wx_get(false);
                self.wx_repeat();
            }
            "fx" => self.fx_enter(),
            _ => {}
        }
    }

    fn wx_repeat(&self) {
        if self.screen_active.get() {
            self.wx_timer.start(slint::TimerMode::Repeated, REFRESH, || with_ctx(|c| c.wx_get(false)));
        }
    }

    /// The page went away (another page, or the panel closed): timers stop, lists are dropped.
    pub(crate) fn leave_net_view(&self) {
        self.wx_timer.stop();
        self.wx_search_timer.stop();
        {
            let mut w = self.wx.borrow_mut();
            w.q.clear();
            w.places.clear();
            w.hours = Vec::new();
        }
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Wx>();
            g.set_days(ModelRc::default());
            g.set_hours(ModelRc::default());
            g.set_chart(Image::default());
            g.set_places(ModelRc::default());
            g.set_res(0);
            g.set_searching(false);
        }
        self.fx_leave();
    }

    /// The panel content is gone: so is the card's icon.
    pub(crate) fn drop_net_images(&self, ui: &Island) {
        ui.global::<Wx>().set_icon(Image::default());
    }

    /// Screen on / off, session locked / unlocked.
    pub(crate) fn wx_screen(&self, active: bool) {
        if !active {
            self.wx_timer.stop();
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        if self.open.get() && ui.get_mounted() && ui.get_view().is_empty() {
            self.enter_net_view("");
        } else if self.open.get() && ui.get_mounted() && ui.get_view() == "weather" {
            self.wx_get(false);
            self.wx_repeat();
        }
    }

    /// weather.js `get(force)`: the cache if it is fresh for the place in use, else a fetch
    /// (never two at once).
    pub(crate) fn wx_get(&self, force: bool) {
        let picked = Loc::from_setting(self.settings.borrow().weather_loc.as_ref());
        let now = now_ms();
        {
            let mut w = self.wx.borrow_mut();
            if !force && w.cache.fresh(picked.as_ref(), now) {
                w.shown = Shown::Data;
            } else if w.busy {
                w.again |= force;
                return;
            } else {
                w.busy = true;
                let auto = if picked.is_none() { w.cache.auto_valid(now).cloned() } else { None };
                drop(w);
                self.net.weather(WeatherJob { picked, auto });
                return;
            }
        }
        self.paint_wx();
    }

    pub(crate) fn on_weather(&self, data: Option<WeatherData>, auto: Option<(Loc, i64)>) {
        let (again, after, save) = {
            let mut w = self.wx.borrow_mut();
            w.busy = false;
            let mut save = false;
            if let Some((l, at)) = auto {
                w.cache.auto = Some(l);
                w.cache.auto_at = at;
                save = true;
            }
            match data {
                Some(d) => {
                    w.cache.at = d.at;
                    w.cache.data = Some(d);
                    w.cache.err.clear();
                    w.shown = Shown::Data;
                    save = true;
                }
                None => {
                    w.cache.err = wx::err_text().into();
                    w.shown = if w.cache.data.is_some() { Shown::Data } else { Shown::Error };
                }
            }
            let again = std::mem::take(&mut w.again);
            (again, if again { None } else { w.after.take() }, save.then(|| w.cache.to_value()))
        };
        if let Some(value) = save {
            self.save(Patch::Set { key: "weather".into(), value });
        }
        self.paint_wx();
        if again {
            self.wx_get(true);
            return;
        }
        if let Some(a) = after {
            let name = {
                let w = self.wx.borrow();
                match (w.shown, &w.cache.data) {
                    (Shown::Data, Some(d)) => Some(d.loc.name.clone()),
                    _ => None,
                }
            };
            match (a, name) {
                (After::Picked, Some(n)) => self.toast(&sayf!("Konum: {n}", "Location: {n}")),
                // The reference reads WX.loc of an error result and throws: no toast.
                (After::Picked, None) => {}
                (After::Auto, n) => self.toast(&sayf!("Konum otomatik: {}", "Location found: {}", n.as_deref().unwrap_or("—"))),
            }
        }
    }

    /// Weather for the bubble beside the resting island, whose refresh runs only while it is there
    /// (`on`): every [`REFRESH`], like the card's, which asks the network when [`wx::TTL_MS`] is over.
    pub(crate) fn rest_weather(&self, on: bool) {
        // The setting or the theme may have changed.
        if let Some(ui) = self.ui.upgrade() {
            self.paint_rest_wx(&ui);
        }
        if !on {
            self.side.wx_timer.stop();
        } else if !self.side.wx_timer.running() {
            self.side.wx_timer.start(slint::TimerMode::Repeated, REFRESH, || with_ctx(|c| c.wx_get(false)));
            self.wx_get(false);
        }
    }

    /// Temperature and sky now; nothing without a forecast that reaches today.
    fn paint_rest_wx(&self, ui: &Island) {
        let g = ui.global::<Rest>();
        let now = now_ms();
        let w = self.wx.borrow();
        let cur = w.cache.data.as_ref().filter(|d| self.settings.borrow().rest_weather && d.today(now).is_some()).map(|d| d.now(now));
        let Some(cur) = cur.filter(|c| c.t.is_some()) else {
            self.side.sky.set(None);
            g.set_icon(Image::default());
            g.set_temp(SharedString::new());
            g.set_cond(SharedString::new());
            return;
        };
        let sky = (cur.code, cur.day, ui.global::<Theme>().get_dark());
        if self.side.sky.replace(Some(sky)) != Some(sky) {
            g.set_icon(icon(sky.0, sky.1, sky.2));
        }
        g.set_temp(deg(cur.t).into());
        g.set_cond(wx_text(cur.code).into());
    }

    /// Hands the forecast (or the loading / error state) to the bubble, the card and the page.
    pub(crate) fn paint_wx(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.paint_rest_wx(&ui);
        if !ui.get_mounted() {
            return;
        }
        let view = ui.get_view();
        let page = view == "weather";
        if !page && !(view.is_empty() && self.settings.borrow().weather) {
            return;
        }
        let dark = ui.global::<Theme>().get_dark();
        let g = ui.global::<Wx>();
        let now = now_ms();
        let w = self.wx.borrow();
        // A forecast that has run out (days without a connection) is none.
        let data = w.cache.data.as_ref().and_then(|d| Some((d, d.today(now)?)));
        let (data, today) = match (w.shown, data) {
            (Shown::Data, Some(d)) => d,
            (shown, _) => {
                g.set_state(if shown == Shown::Loading { 0 } else { 1 });
                g.set_msg(if w.cache.err.is_empty() { wx::err_text() } else { w.cache.err.as_str() }.into());
                g.set_icon(icon(Some(2), true, dark));
                g.set_days(ModelRc::default());
                return;
            }
        };
        let cur = data.now(now);
        let day = data.day(today, now);
        g.set_state(2);
        g.set_icon(icon(cur.code, cur.day, dark));
        g.set_temp(deg(cur.t).into());
        g.set_cond(wx_text(cur.code).into());
        g.set_place(data.loc.name.as_str().into());
        g.set_hilo(format!("↑{}  ↓{}", deg(day.hi), deg(day.lo)).into());
        if !page {
            return;
        }
        g.set_feels(deg(cur.feels).into());
        g.set_hum(cur.hum.filter(|v| v.is_finite()).map_or("–".into(), |v| lang::percent(round_js(v))).into());
        g.set_wind(wind_text(cur.wind).into());
        let old = (now - data.at) / 3_600_000;
        g.set_old(match old {
            _ if !data.stale(now) => SharedString::new(),
            h if h < 24 => sayf!("{h} saat önceki tahmin", "Forecast from {h} h ago").into(),
            h => sayf!("{} gün önceki tahmin", "Forecast from {} d ago", h / 24).into(),
        });
        g.set_days(ModelRc::new(VecModel::from(day_tabs(data, today, now, dark))));
        drop(w);
        self.wx_chart(false);
    }

    /// The chart of the chosen day. The chosen hours stay when the same hours come again.
    fn wx_chart(&self, other_day: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Wx>();
        let now = now_ms();
        let mut w = self.wx.borrow_mut();
        let Some((hours, first, day)) = w.cache.data.as_ref().and_then(|d| {
            let today = d.today(now)?;
            let day = w.day.min(d.days.len().min(today + DAYS) - today - 1);
            let (hours, first) = d.hours_of(today + day, now);
            Some((hours, first, day))
        }) else {
            return;
        };
        if other_day || (hours.len(), first, day) != (w.hours.len(), w.first, w.day) {
            g.set_from(-1);
            g.set_to(-1);
        }
        let dark = ui.global::<Theme>().get_dark();
        g.set_day(day as i32);
        g.set_count(hours.len() as i32);
        g.set_chart(if hours.is_empty() {
            Image::default()
        } else {
            Image::load_from_svg_data(chart_svg(&hours, dark).as_bytes()).unwrap_or_default()
        });
        g.set_hours(ModelRc::new(VecModel::from(chart_labels(&hours, first, day == 0))));
        (w.hours, w.first, w.day) = (hours, first, day);
        drop(w);
        self.wx_sum();
    }

    /// The line over the chart: the chosen hours, or the whole of it.
    fn wx_sum(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Wx>();
        let w = self.wx.borrow();
        let Some(last) = w.hours.len().checked_sub(1) else { return };
        let (a, b) = (g.get_from(), g.get_to());
        let chosen = a >= 0 && b >= a;
        let (a, b) = if chosen { (a as usize, (b as usize).min(last)) } else { (0, last) };
        let o = outlook(&w.hours[a.min(b)..=b], !chosen);
        let title = if chosen {
            range_text(a, b, w.first, w.day == 0)
        } else if w.day == 0 {
            sayf!("Önümüzdeki {} saat", "Next {} hours", last + 1)
        } else {
            let date = w.cache.data.as_ref().and_then(|d| Some(d.days.get(d.today(now_ms())? + w.day)?.date.as_str()));
            long_date(date.unwrap_or_default())
        };
        g.set_sum_said(sayf!("{}, rüzgâr {}", "{}, wind {}", said(&title, &o), wind_text(o.wind)).into());
        g.set_sum_title(title.into());
        g.set_sum_icon(if chosen { icon(o.sky, o.day, ui.global::<Theme>().get_dark()) } else { Image::default() });
        g.set_sum_temp(span_text(o.lo, o.hi).into());
        g.set_sum_rain(rain_text(&o).into());
        g.set_sum_wet(o.wet() || o.rain.is_some_and(|r| r >= RAIN_SHOWN));
        g.set_sum_wind(sayf!("rüzgâr {}", "wind {}", wind_text(o.wind)).into());
    }

    /// The search field changed: hide the list when it is empty, otherwise search once typing
    /// pauses.
    fn wx_query(&self, q: &str) {
        self.wx.borrow_mut().q = q.to_string();
        if q.trim().is_empty() {
            self.wx_search_timer.stop();
            self.wx_show_places(None, 0);
            return;
        }
        self.wx_search_timer.start(slint::TimerMode::SingleShot, SEARCH_DEBOUNCE, || {
            with_ctx(|c| c.wx_search_run());
        });
    }

    fn wx_search_run(&self) {
        let q = self.wx.borrow().q.clone();
        // weather.js `search`: fewer than 2 characters finds nothing, without asking.
        if q.trim().chars().count() < 2 {
            self.wx_show_places(Some(Vec::new()), 2);
            return;
        }
        self.net.search(q);
    }

    pub(crate) fn on_weather_search(&self, q: String, places: Option<Vec<Place>>) {
        let Some(ui) = self.ui.upgrade() else { return };
        // An answer to an older query, or the page is gone.
        if ui.get_view() != "weather" || self.wx.borrow().q != q {
            return;
        }
        match places {
            None => self.wx_show_places(Some(Vec::new()), 3),
            Some(list) if list.is_empty() => self.wx_show_places(Some(list), 2),
            Some(list) => self.wx_show_places(Some(list), 1),
        }
    }

    fn wx_show_places(&self, list: Option<Vec<Place>>, res: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let list = list.unwrap_or_default();
        let rows: Vec<WxPlace> =
            list.iter().map(|p| WxPlace { name: p.name.as_str().into(), sub: p.sub.as_str().into() }).collect();
        self.wx.borrow_mut().places = list;
        let g = ui.global::<Wx>();
        g.set_places(ModelRc::new(VecModel::from(rows)));
        g.set_res(res);
    }

    /// A search result was chosen: it becomes `settings.weatherLoc`.
    fn wx_pick(&self, i: i32) {
        let place = {
            let mut w = self.wx.borrow_mut();
            let Some(p) = w.places.get(i.max(0) as usize).cloned() else { return };
            w.q.clear();
            w.after = Some(After::Picked);
            p
        };
        self.wx_show_places(None, 0);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Wx>().set_searching(false);
        }
        self.settings.borrow_mut().weather_loc = Some(place.to_setting());
        self.wx_save_settings();
        self.wx_get(true);
    }

    /// "Konumu otomatik bul": forget the picked place.
    fn wx_auto(&self) {
        self.wx.borrow_mut().after = Some(After::Auto);
        self.settings.borrow_mut().weather_loc = None;
        self.wx_save_settings();
        self.wx_get(true);
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Wx>();
    let c = ctx.clone();
    g.on_query(move |q: SharedString| c.wx_query(&q));
    let c = ctx.clone();
    g.on_pick(move |i| c.wx_pick(i));
    let c = ctx.clone();
    g.on_auto(move || c.wx_auto());
    let c = ctx.clone();
    g.on_pick_day(move |i| {
        c.wx.borrow_mut().day = i.max(0) as usize;
        c.wx_chart(true);
    });
    let c = ctx.clone();
    g.on_ranged(move || c.wx_sum());
}

#[cfg(test)]
mod tests {
    use super::*;
    use adacik_core::calendar::days_from_civil;
    use adacik_core::weather::Day;

    #[test]
    fn texts_and_degrees() {
        assert_eq!(wx_text(Some(0)), "Açık");
        assert_eq!(wx_text(Some(53)), "Çisenti");
        assert_eq!(wx_text(Some(81)), "Sağanak yağışlı");
        assert_eq!(wx_text(Some(99)), "Dolulu fırtına");
        assert_eq!(wx_text(Some(4)), "—");
        assert_eq!(wx_text(None), "—");
        assert_eq!(deg(Some(12.5)), "13°");
        assert_eq!(deg(Some(-2.5)), "-2°");
        assert_eq!(deg(Some(-0.4)), "0°");
        assert_eq!(deg(None), "–°");
    }

    #[test]
    fn weekdays_in_turkish() {
        assert_eq!(weekday_short("2026-12-02"), "Çar");
        assert_eq!(weekday_short("2026-12-06"), "Paz");
        assert_eq!(weekday_short("2024-02-29"), "Per");
        assert_eq!(weekday_short("1970-01-01"), "Per");
        assert_eq!(weekday_short("x"), "");
        assert_eq!(long_date("2027-01-02"), "Cumartesi, 2 Ocak");
        lang::in_english(|| assert_eq!(long_date("2027-01-02"), "Saturday, January 2"));
    }

    #[test]
    fn icons_are_valid_svg() {
        for code in [Some(0), Some(2), Some(3), Some(45), Some(55), Some(73), Some(96), None] {
            for (day, dark) in [(true, true), (false, false)] {
                let s = icon_svg(code, day, dark);
                assert!(s.starts_with("<svg") && s.ends_with("</svg>"), "{s}");
            }
        }
        assert!(icon_svg(Some(0), true, true).contains(r#"<circle cx="13" cy="13" r="4.6"/>"#));
        assert!(icon_svg(Some(55), true, true).contains("#7cc4ff"));
        assert!(icon_svg(Some(3), true, false).contains("#7a8594"));
    }

    fn week() -> WeatherData {
        // 2026-12-02, a Wednesday, in UTC: 24 hours of cloud, then rain
        let at = days_from_civil(2026, 12, 2) * 86_400_000;
        let hour = |i: usize| Hour {
            t: Some((i % 24) as f64),
            code: Some(if i < 24 { 3 } else { 61 }),
            rain: Some(if i < 24 { 15.0 } else { 60.0 }),
            wind: Some(9.6),
            day: true,
            ..Default::default()
        };
        let day = |d: &str| Day { date: d.into(), ..Default::default() };
        WeatherData {
            loc: Loc { name: "A".into(), lat: 0.0, lon: 0.0, auto: true },
            cur: Default::default(),
            days: vec![day("2026-12-02"), day("2026-12-03")],
            at,
            offset: Some(0),
            hours: (0..48).map(hour).collect(),
        }
    }

    #[test]
    fn tabs_start_today() {
        let d = week();
        let tabs = day_tabs(&d, 0, d.at, true);
        let row = |t: &WxDay| (t.name.to_string(), t.rain.to_string(), t.lo.to_string(), t.hi.to_string());
        assert_eq!(row(&tabs[0]), ("Bugün".into(), "".into(), "0°".into(), "23°".into()));
        assert_eq!(row(&tabs[1]), ("Per".into(), "%60".into(), "0°".into(), "23°".into()));
        assert_eq!(tabs[1].said, "Perşembe, 3 Aralık: Hafif yağmurlu, 0° / 23°, yağmur %60");
        // the forecast of yesterday: its second day is today
        let tabs = day_tabs(&d, 1, d.at + 86_400_000, true);
        assert_eq!((tabs.len(), tabs[0].name.as_str()), (1, "Bugün"));
    }

    #[test]
    fn a_range_in_words() {
        assert_eq!(range_text(4, 7, 14, true), "18:00 – 21:00");
        assert_eq!(range_text(0, 10, 14, true), "Şimdi – 00:00");
        assert_eq!(range_text(0, 0, 0, false), "00:00");
        assert_eq!(span_text(Some(5.6), Some(6.4)), "6°");
        assert_eq!(span_text(Some(-2.0), Some(3.0)), "-2° / 3°");
        let o = |sky, rain, hi| Outlook { sky: Some(sky), rain, hi: Some(hi), ..Default::default() };
        assert_eq!(rain_text(&o(61, Some(45.0), 5.0)), "yağmur %45");
        assert_eq!(rain_text(&o(73, Some(70.0), 1.0)), "kar %70");
        assert_eq!(rain_text(&o(3, Some(30.0), -3.0)), "kar %30");
        assert_eq!(rain_text(&o(61, None, 5.0)), "yağmur");
        assert_eq!(rain_text(&o(3, Some(15.0), 5.0)), "yağış beklenmiyor");
        lang::in_english(|| assert_eq!(rain_text(&o(61, Some(45.0), 5.0)), "rain 45%"));
    }

    #[test]
    fn the_chart_stays_in_its_box() {
        let mut hours: Vec<Hour> = (0..24).map(|i| Hour { t: Some(if i % 2 == 0 { -9.0 } else { 31.0 }), rain: Some(100.0), ..Default::default() }).collect();
        hours[5].t = None;
        let pts = chart_points(&hours);
        assert_eq!(pts.len(), 23);
        assert!(pts.iter().all(|p| (CURVE.0..=CURVE.1).contains(&p.2) && (CHART_PAD..=CHART_W - CHART_PAD).contains(&p.1)));
        assert!(Image::load_from_svg_data(chart_svg(&hours, true).as_bytes()).is_ok());
        // the same all day: a line in the middle
        let flat = vec![Hour { t: Some(4.0), ..Default::default() }; 24];
        assert!(chart_points(&flat).iter().all(|p| p.2 == (CURVE.0 + CURVE_LOW) / 2.0));
        assert!(chart_points(&[]).is_empty());
        assert_eq!((heat(-40.0, true), heat(60.0, true)), (heat(-5.0, true), heat(30.0, true)));
        // now, every third hour, and midnight between them
        let l = chart_labels(&flat, 22, true);
        assert_eq!(l.iter().map(|h| h.time.to_string()).collect::<Vec<_>>(), ["Şimdi", "", "01", "04", "07", "10", "13", "16", "19"]);
        assert_eq!(l.iter().filter(|h| h.midnight).map(|h| h.i).collect::<Vec<_>>(), [2]);
    }
}
