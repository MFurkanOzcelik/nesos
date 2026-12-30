//! The weather card on the home grid and the weather page (app.js paintWxCard / vWeather,
//! weather.js `get` / `search`).
//!
//! Fetching: only while the panel shows the card or the page. Opening either asks for the
//! forecast, which the cache answers for 20 minutes (same place); after that one `adacik-net`
//! thread fetches it. While the home grid stays open the card asks again every 10 minutes (the
//! reference's `every(upd, 10 * 60e3)`), so a panel left open does not go stale; that timer runs
//! only while the grid is open and the screen is on and unlocked, never while closed, locked or
//! asleep. Offline, a request simply fails and the cached forecast stays on screen.
//!
//! The icons are small SVGs built here (app.js wxIcon) and rasterised by Slint at their display
//! size; they live only while the panel is open.

use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::{Command, Patch};
use adacik_core::weather::{self as wx, Cache, Loc, Place, WeatherData};
use adacik_net::WeatherJob;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, Theme, Wx, WxDay, WxPlace, now_ms, with_ctx};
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
}

impl WxState {
    pub(crate) fn new(cache: Cache) -> WxState {
        WxState { cache, shown: Shown::Loading, busy: false, again: false, after: None, q: String::new(), places: Vec::new() }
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

/// A number as JS prints it (`'%' + d.rain`).
fn js_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `new Date(date + 'T12:00').toLocaleDateString('tr-TR', { weekday: 'short' })`.
fn weekday_short(date: &str) -> String {
    let mut it = date.split('-').map(|p| p.parse::<i64>().ok());
    let (Some(Some(y)), Some(Some(m)), Some(Some(d))) = (it.next(), it.next(), it.next()) else {
        return String::new();
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return String::new();
    }
    lang::weekday_short((days_from_civil(y, m, d) + 4).rem_euclid(7) as usize).into()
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

/// The six day rows of vWeather: name, icon, rain chance (from 20 %), low / high and the bar's
/// insets on the week's range.
fn day_rows(d: &WeatherData, dark: bool) -> Vec<WxDay> {
    let lo = d.days.iter().filter_map(|x| x.min).fold(f64::INFINITY, f64::min);
    let hi = d.days.iter().filter_map(|x| x.max).fold(f64::NEG_INFINITY, f64::max);
    let span = (hi - lo).max(1.0);
    d.days
        .iter()
        .enumerate()
        .map(|(i, x)| WxDay {
            name: if i == 0 { say!("Bugün", "Today").into() } else { weekday_short(&x.date).into() },
            icon: icon(x.code, true, dark),
            rain: match x.rain {
                Some(r) if r >= 20.0 => lang::percent(js_num(r)).into(),
                _ => SharedString::new(),
            },
            lo: deg(x.min).into(),
            hi: deg(x.max).into(),
            a: x.min.map_or(0.0, |m| ((m - lo) / span) as f32),
            b: x.max.map_or(0.0, |m| ((hi - m) / span) as f32),
        })
        .collect()
}

impl Ctx {
    fn wx_save_settings(&self) {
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
                if self.screen_active.get() {
                    self.wx_timer.start(slint::TimerMode::Repeated, REFRESH, || with_ctx(|c| c.wx_get(false)));
                }
            }
            "weather" => {
                self.paint_wx();
                self.wx_get(false);
            }
            "fx" => self.fx_enter(),
            _ => {}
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
        }
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Wx>();
            g.set_days(ModelRc::default());
            g.set_places(ModelRc::default());
            g.set_res(0);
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

    /// Hands the forecast (or the loading / error state) to the card and the page.
    pub(crate) fn paint_wx(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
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
        let w = self.wx.borrow();
        let data = match (w.shown, &w.cache.data) {
            (Shown::Data, Some(d)) => d,
            (shown, _) => {
                g.set_state(if shown == Shown::Loading { 0 } else { 1 });
                g.set_msg(if w.cache.err.is_empty() { wx::err_text() } else { w.cache.err.as_str() }.into());
                g.set_icon(icon(Some(2), true, dark));
                g.set_days(ModelRc::default());
                return;
            }
        };
        let today = data.days.first();
        g.set_state(2);
        g.set_icon(icon(data.cur.code, data.cur.day, dark));
        g.set_temp(deg(data.cur.t).into());
        g.set_cond(wx_text(data.cur.code).into());
        g.set_place(data.loc.name.as_str().into());
        g.set_hilo(format!("↑{}  ↓{}", deg(today.and_then(|d| d.max)), deg(today.and_then(|d| d.min))).into());
        let round = |v: Option<f64>| v.filter(|v| v.is_finite()).map_or("–".to_string(), |v| round_js(v).to_string());
        g.set_feels(sayf!("Hissedilen {}", "Feels like {}", deg(data.cur.feels)).into());
        g.set_hum(sayf!("Nem %{}", "Humidity {}%", round(data.cur.hum)).into());
        g.set_wind(sayf!("Rüzgâr {} km/sa", "Wind {} km/h", round(data.cur.wind)).into());
        g.set_hint(sayf!("{}{} · şehir ara", "{}{} · search a city", data.loc.name, if data.loc.auto { say!(" (otomatik)", " (automatic)") } else { "" }).into());
        if page {
            g.set_days(ModelRc::new(VecModel::from(day_rows(data, dark))));
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn day_bars_span_the_week() {
        let d = WeatherData {
            loc: Loc { name: "A".into(), lat: 0.0, lon: 0.0, auto: true },
            cur: Default::default(),
            days: vec![
                Day { date: "2026-12-02".into(), code: Some(3), max: Some(10.0), min: Some(0.0), rain: Some(20.0) },
                Day { date: "2026-12-03".into(), code: Some(61), max: Some(20.0), min: Some(5.0), rain: Some(19.0) },
            ],
            at: 0,
        };
        let rows = day_rows(&d, true);
        assert_eq!(rows[0].name.as_str(), "Bugün");
        assert_eq!(rows[1].name.as_str(), "Per");
        assert_eq!(rows[0].rain.as_str(), "%20");
        assert_eq!(rows[1].rain.as_str(), "");
        assert_eq!((rows[0].a, rows[0].b), (0.0, 0.5));
        assert_eq!((rows[1].a, rows[1].b), (0.25, 0.0));
    }
}
