//! The weather card's data and its cache in the state file (`weather` key), as weather.js keeps
//! them. The network side lives in `adacik-net`; this module only holds the shapes and the
//! freshness rules, so the UI can decide without a round trip whether a fetch is needed.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::calendar::key_days;

/// weather.js `TTL`: a forecast is reused for 20 minutes.
pub const TTL_MS: i64 = 20 * 60 * 1000;
/// weather.js `LOC_TTL`: the place found from the connection's address is reused for a day.
pub const LOC_TTL_MS: i64 = 24 * 3600 * 1000;
/// `w.err` after a failed fetch (shown when there is nothing cached).
pub fn err_text() -> &'static str {
    crate::say!("Hava durumu alınamadı", "The weather could not be loaded")
}

/// A place: the one the user picked, or the one found from the connection (`auto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loc {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub auto: bool,
}

impl Loc {
    /// `settings.weatherLoc` (a city search result: `{name, sub, lat, lon}`), used only when it
    /// has coordinates (`s.weatherLoc.lat != null`).
    pub fn from_setting(v: Option<&Value>) -> Option<Loc> {
        let o = v?.as_object()?;
        let lat = o.get("lat")?.as_f64()?;
        let lon = o.get("lon").and_then(Value::as_f64).unwrap_or(f64::NAN);
        let name = o.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        Some(Loc { name, lat, lon, auto: false })
    }
}

/// A city search result (weather.js `search`). Stored whole as `settings.weatherLoc` when picked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    pub sub: String,
    pub lat: f64,
    pub lon: f64,
}

impl Place {
    /// The value `settings.weatherLoc` gets (`S.settings.weatherLoc = list[i]`).
    pub fn to_setting(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Conditions now (`data.cur`). Open-Meteo may leave a value out; JS then shows "–".
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cur {
    pub t: Option<f64>,
    pub feels: Option<f64>,
    pub hum: Option<f64>,
    pub code: Option<i64>,
    pub day: bool,
    pub wind: Option<f64>,
}

/// One day of the forecast (`data.days[i]`); `date` is the local "YYYY-MM-DD".
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    pub date: String,
    pub code: Option<i64>,
    pub max: Option<f64>,
    pub min: Option<f64>,
    pub rain: Option<f64>,
}

/// One hour of the forecast, stored as a plain list of numbers (a week of them with their names
/// would be several times as long in the state file).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(from = "[Option<f64>; 7]", into = "[Option<f64>; 7]")]
pub struct Hour {
    pub t: Option<f64>,
    pub feels: Option<f64>,
    pub hum: Option<f64>,
    pub code: Option<i64>,
    pub day: bool,
    pub wind: Option<f64>,
    /// Chance of rain or snow in percent.
    pub rain: Option<f64>,
}

impl From<[Option<f64>; 7]> for Hour {
    fn from([t, feels, hum, code, day, wind, rain]: [Option<f64>; 7]) -> Hour {
        Hour { t, feels, hum, code: code.map(|c| c as i64), day: day.is_some_and(|d| d != 0.0), wind, rain }
    }
}

impl From<Hour> for [Option<f64>; 7] {
    fn from(h: Hour) -> Self {
        [h.t, h.feels, h.hum, h.code.map(|c| c as f64), Some(f64::from(u8::from(h.day))), h.wind, h.rain]
    }
}

/// From this chance on the percentage is written down.
pub const RAIN_SHOWN: f64 = 20.0;
/// From this chance on the sky itself is rain (or snow), whatever the hour's code says.
const RAIN_LIKELY: f64 = 50.0;

/// Codes with something falling: drizzle, rain, snow, showers, storms.
pub fn wet(code: i64) -> bool {
    code >= 51
}

fn snow(code: i64) -> bool {
    (71..=77).contains(&code) || code == 85 || code == 86
}

impl Hour {
    /// The sky to show. The code and the chance come from different models and can disagree (a
    /// drizzle code with a chance of 3 %, a cloud with 80 %): below [`RAIN_SHOWN`] it is only
    /// cloudy, from [`RAIN_LIKELY`] on it rains, so an icon never contradicts the number at it.
    fn sky(&self) -> Option<i64> {
        let code = self.code?;
        Some(match self.rain {
            Some(r) if wet(code) && r < RAIN_SHOWN => 3,
            Some(r) if !wet(code) && r >= RAIN_LIKELY => if self.t.is_some_and(|t| t <= 0.0) { 71 } else { 61 },
            _ => code,
        })
    }
}

/// Some hours in one line: a chosen range, or a whole day.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Outlook {
    pub sky: Option<i64>,
    pub day: bool,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// The highest chance; `None` also while it rains although the forecast had no chance of it.
    pub rain: Option<f64>,
    pub wind: Option<f64>,
}

impl Outlook {
    pub fn wet(&self) -> bool {
        self.sky.is_some_and(wet)
    }

    pub fn snow(&self) -> bool {
        self.sky.is_some_and(snow)
    }
}

/// The value most hours have; the worse (higher) one when two are as frequent.
fn most(codes: impl Iterator<Item = i64>) -> Option<i64> {
    let mut seen: Vec<(i64, usize)> = Vec::new();
    for c in codes {
        match seen.iter_mut().find(|s| s.0 == c) {
            Some(s) => s.1 += 1,
            None => seen.push((c, 1)),
        }
    }
    seen.into_iter().max_by_key(|&(c, n)| (n, c)).map(|s| s.0)
}

/// Sums hours up. The daily code of the service is the worst moment of the day (one foggy hour
/// at night makes a sunny day "fog"); this is the sky most hours have. Rain counts when it is
/// likely at some hour, or falls in three of them (half of them in a short range); a storm always.
/// `whole_day`: the sky is that of the daylight hours, if there are any.
pub fn outlook(hours: &[Hour], whole_day: bool) -> Outlook {
    let num = |f: fn(&Hour) -> Option<f64>| hours.iter().filter_map(f);
    let rain = num(|h| h.rain).reduce(f64::max);
    let skies = || hours.iter().filter_map(Hour::sky);
    let falling = skies().filter(|&c| wet(c)).count();
    let wet_now = falling > 0 && (falling >= hours.len().div_ceil(2).min(3) || rain.is_some_and(|r| r >= RAIN_LIKELY));
    let light = whole_day && hours.iter().any(|h| h.day);
    let sky = if let Some(storm) = skies().filter(|&c| c >= 95).max() {
        Some(storm)
    } else if wet_now {
        most(skies().filter(|&c| wet(c)))
    } else {
        // "mostly clear" and "partly cloudy" are one icon, and count as one sky
        most(hours.iter().filter(|h| !light || h.day).filter_map(Hour::sky).map(|c| match c {
            1 => 2,
            c if wet(c) => 3,
            c => c,
        }))
    };
    let days = hours.iter().filter(|h| h.day).count();
    Outlook {
        sky,
        day: light || days * 2 >= hours.len(),
        lo: num(|h| h.t).reduce(f64::min),
        hi: num(|h| h.t).reduce(f64::max),
        rain,
        wind: num(|h| h.wind).reduce(f64::max),
    }
}

/// How long the measured conditions stand for "now"; afterwards (no connection) the forecast's
/// own hour does.
pub const NOW_MS: i64 = 60 * 60 * 1000;
pub const HOURS_SHOWN: usize = 24;

/// A fetched forecast (`weather.data`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherData {
    pub loc: Loc,
    pub cur: Cur,
    pub days: Vec<Day>,
    pub at: i64,
    /// Seconds the place's clock is ahead of UTC; missing in forecasts of older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// 24 for each of `days`, from the first one's midnight on (the service keeps one offset for
    /// the whole answer, so there are no days of 23 or 25 hours).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hours: Vec<Hour>,
}

impl WeatherData {
    /// The place's clock as hours since 1970. Without an offset the longitude tells the hour well
    /// enough to know the day.
    fn clock(&self, now: i64) -> i64 {
        let offset = self.offset.unwrap_or_else(|| (self.loc.lon / 15.0).round() as i64 * 3600);
        (now / 1000 + offset).div_euclid(3600)
    }

    /// Which of `days` it is there now: not always the first one, the forecast may be of
    /// yesterday. `None` when it has run out.
    pub fn today(&self, now: i64) -> Option<usize> {
        let day = self.clock(now).div_euclid(24);
        self.days.iter().position(|d| key_days(&d.date) == Some(day))
    }

    /// The index in `hours` of the current hour.
    fn hour(&self, now: i64) -> Option<usize> {
        let i = self.today(now)? * 24 + self.clock(now).rem_euclid(24) as usize;
        (i < self.hours.len()).then_some(i)
    }

    /// The conditions are too old to be called "now".
    pub fn stale(&self, now: i64) -> bool {
        now - self.at >= NOW_MS
    }

    /// Conditions now: as measured, or this hour's forecast when that was too long ago.
    pub fn now(&self, now: i64) -> Cur {
        match self.hour(now).filter(|_| self.stale(now)).map(|i| self.hours[i]) {
            Some(h) => Cur { t: h.t, feels: h.feels, hum: h.hum, code: h.sky(), day: h.day, wind: h.wind },
            None => self.cur.clone(),
        }
    }

    /// The hours to draw for a day: all of them, or for today the next [`HOURS_SHOWN`] with the
    /// current conditions as the first, so the curve starts at the big number. The second value
    /// is the first one's hour of the day.
    pub fn hours_of(&self, day: usize, now: i64) -> (Vec<Hour>, usize) {
        let Some(h) = self.hour(now).filter(|_| self.today(now) == Some(day)) else {
            return (self.hours.iter().skip(day * 24).take(24).copied().collect(), 0);
        };
        let mut out: Vec<Hour> = self.hours[h..].iter().take(HOURS_SHOWN).copied().collect();
        out[0] = self.with_now(out[0], now);
        (out, h % 24)
    }

    fn with_now(&self, h: Hour, now: i64) -> Hour {
        let c = self.now(now);
        // it rains although the forecast did not expect it: then its chance says nothing
        let unexpected = c.code.is_some_and(wet) && h.rain.is_some_and(|r| r < RAIN_SHOWN);
        Hour { t: c.t.or(h.t), code: c.code.or(h.code), wind: c.wind.or(h.wind), rain: h.rain.filter(|_| !unexpected), ..h }
    }

    /// A day as its tab shows it. The sky and the rain of today are of what is left of it: rain
    /// that fell this morning is no news. The temperatures are the whole day's.
    pub fn day(&self, day: usize, now: i64) -> Outlook {
        let mut all: Vec<Hour> = self.hours.iter().skip(day * 24).take(24).copied().collect();
        if all.is_empty() {
            let Some(d) = self.days.get(day) else { return Outlook::default() };
            let h = Hour { code: d.code, rain: d.rain, ..Default::default() };
            return Outlook { sky: h.sky(), day: true, lo: d.min, hi: d.max, rain: d.rain, wind: None };
        }
        let left = match self.hour(now).filter(|_| self.today(now) == Some(day)) {
            Some(h) => {
                all[h % 24] = self.with_now(all[h % 24], now);
                h % 24
            }
            None => 0,
        };
        let whole = outlook(&all, true);
        Outlook { lo: whole.lo, hi: whole.hi, ..outlook(&all[left..], true) }
    }
}

/// `store.weather`: the automatic place (and when it was found) and the last forecast.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cache {
    pub auto: Option<Loc>,
    pub auto_at: i64,
    pub data: Option<WeatherData>,
    pub at: i64,
    pub err: String,
}

impl Cache {
    /// Reads `weather` from the state file's top-level keys. Anything malformed is dropped (it
    /// is only a cache: the next fetch rebuilds it).
    pub fn from_state(extra: &Map<String, Value>) -> Cache {
        let Some(Value::Object(w)) = extra.get("weather") else { return Cache::default() };
        let int = |k: &str| w.get(k).and_then(Value::as_f64).map_or(0, |v| v as i64);
        Cache {
            auto: w.get("auto").and_then(|v| serde_json::from_value(v.clone()).ok()),
            auto_at: int("autoAt"),
            data: w.get("data").and_then(|v| serde_json::from_value(v.clone()).ok()),
            at: int("at"),
            err: w.get("err").and_then(Value::as_str).unwrap_or_default().to_string(),
        }
    }

    /// The `weather` value to store, keys in the order weather.js creates them.
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        if let Some(a) = &self.auto {
            m.insert("auto".into(), serde_json::to_value(a).unwrap_or(Value::Null));
            m.insert("autoAt".into(), self.auto_at.into());
        }
        if let Some(d) = &self.data {
            m.insert("data".into(), serde_json::to_value(d).unwrap_or(Value::Null));
            m.insert("at".into(), self.at.into());
            m.insert("err".into(), self.err.clone().into());
        }
        Value::Object(m)
    }

    /// weather.js `get()` short cut: the stored forecast is for the place in use (the picked one,
    /// or any automatic one when nothing is picked) and younger than [`TTL_MS`]. One without hours
    /// is an older version's.
    pub fn fresh(&self, picked: Option<&Loc>, now: i64) -> bool {
        let Some(d) = &self.data else { return false };
        let same = match picked {
            None => d.loc.auto,
            Some(l) => d.loc.lat == l.lat && d.loc.lon == l.lon,
        };
        same && d.offset.is_some() && now - self.at < TTL_MS
    }

    /// The automatic place, while younger than [`LOC_TTL_MS`].
    pub fn auto_valid(&self, now: i64) -> Option<&Loc> {
        self.auto.as_ref().filter(|_| now - self.auto_at < LOC_TTL_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data(auto: bool, lat: f64) -> WeatherData {
        WeatherData {
            loc: Loc { name: "X".into(), lat, lon: 2.0, auto },
            cur: Cur { t: Some(12.5), code: Some(3), day: true, ..Default::default() },
            days: vec![Day { date: "2026-12-02".into(), code: Some(61), max: Some(14.0), min: Some(5.0), rain: None }],
            at: 1000,
            offset: Some(10800),
            hours: vec![Hour { t: Some(5.5), code: Some(61), day: true, ..Default::default() }],
        }
    }

    const HOUR: i64 = 3_600_000;

    fn hour(t: f64, code: i64, rain: f64, day: bool) -> Hour {
        Hour { t: Some(t), code: Some(code), rain: Some(rain), day, wind: Some(t), ..Default::default() }
    }

    /// Two days in Istanbul from 2026-12-31 on, `t` = the hour's index; daylight 08-17.
    fn two_days(sky: impl Fn(usize) -> (i64, f64)) -> (WeatherData, i64) {
        let midnight = key_days("2026-12-31").unwrap() * 24 * HOUR - 3 * HOUR;
        let hours = (0..48).map(|i| hour(i as f64, sky(i).0, sky(i).1, (8..18).contains(&(i % 24)))).collect();
        let day = |d: &str| Day { date: d.into(), ..Default::default() };
        let d = WeatherData { days: vec![day("2026-12-31"), day("2027-01-01")], hours, at: midnight, ..data(true, 41.0) };
        (d, midnight)
    }

    #[test]
    fn a_day_is_what_most_of_it_is() {
        // fog at night, clear by day: the service calls it fog
        let (d, m) = two_days(|i| if i % 24 < 8 { (45, 0.0) } else { (0, 0.0) });
        assert_eq!(d.day(1, m), Outlook { sky: Some(0), day: true, lo: Some(24.0), hi: Some(47.0), rain: Some(0.0), wind: Some(47.0) });
        // a drizzle code without a chance of it is a cloud, one with 25 % for an hour no rainy day
        let (d, m) = two_days(|i| match i { 30..=40 => (61, 5.0), _ => (3, 0.0) });
        assert_eq!(d.day(1, m).sky, Some(3));
        let (d, m) = two_days(|i| if i == 35 { (61, 25.0) } else { (2, 0.0) });
        assert_eq!((d.day(1, m).sky, d.day(1, m).rain), (Some(2), Some(25.0)));
        // likely rain is rain even where the code only says cloudy, and snow in the frost
        let (d, m) = two_days(|i| if i == 35 { (3, 60.0) } else { (3, 0.0) });
        assert_eq!(d.day(1, m).sky, Some(61));
        assert_eq!(hour(-2.0, 3, 80.0, true).sky(), Some(71));
        // one stormy hour is worth knowing
        let (d, m) = two_days(|i| if i == 35 { (95, 30.0) } else { (0, 0.0) });
        assert_eq!(d.day(1, m).sky, Some(95));
    }

    #[test]
    fn an_icon_never_contradicts_its_number() {
        for code in [0, 1, 3, 45, 53, 61, 73, 80, 95] {
            for rain in (0..=100).step_by(5) {
                for n in [1, 2, 4, 24] {
                    let mut hours = vec![hour(5.0, 2, 0.0, true); n];
                    hours[n / 2] = hour(5.0, code, rain as f64, true);
                    let o = outlook(&hours, n == 24);
                    assert!(!o.wet() || o.rain >= Some(RAIN_SHOWN), "{code} {rain} {n}: {o:?}");
                    assert!(o.wet() || o.rain < Some(RAIN_LIKELY), "{code} {rain} {n}: {o:?}");
                }
            }
        }
    }

    #[test]
    fn today_is_the_place_s_own_date() {
        let (d, m) = two_days(|_| (0, 0.0));
        assert_eq!(d.today(m - 1), None);
        assert_eq!(d.today(m), Some(0));
        assert_eq!(d.today(m + 24 * HOUR - 1), Some(0));
        assert_eq!(d.today(m + 24 * HOUR), Some(1));
        assert_eq!(d.today(m + 48 * HOUR), None);
    }

    #[test]
    fn the_curve_starts_now() {
        let (mut d, m) = two_days(|_| (0, 0.0));
        let now = m + 14 * HOUR + HOUR / 2;
        d.at = now;
        let (hours, first) = d.hours_of(0, now);
        assert_eq!((hours.len(), first), (24, 14));
        assert_eq!((hours[0].t, hours[1].t), (d.cur.t, Some(15.0)));
        let (hours, first) = d.hours_of(1, now);
        assert_eq!((hours.len(), first, hours[0].t), (24, 0, Some(24.0)));
        // the measured temperature is part of the day's range
        d.cur.t = Some(99.0);
        assert_eq!(d.day(0, now).hi, Some(99.0));
        // an hour later without a new forecast it is the forecast's hour
        assert_eq!(d.now(now + HOUR).t, Some(15.0));
        assert_eq!(d.hours_of(0, now + HOUR).0[0].t, Some(15.0));
        // near the end there are fewer than 24 left, afterwards none
        assert_eq!(d.hours_of(1, m + 40 * HOUR).0.len(), 8);
        assert!(d.hours_of(2, now).0.is_empty());
    }

    #[test]
    fn rain_that_is_over_is_no_news() {
        let (mut d, m) = two_days(|i| if i < 12 { (63, 90.0) } else { (3, 0.0) });
        d.cur.code = Some(3);
        assert_eq!(d.day(0, m).sky, Some(63));
        let later = m + 15 * HOUR;
        d.at = later;
        assert_eq!((d.day(0, later).sky, d.day(0, later).rain, d.day(0, later).lo), (Some(3), Some(0.0), Some(0.0)));
        // it rains now although the forecast had no chance of it: rain, without a percentage
        d.cur.code = Some(61);
        let now = outlook(&d.hours_of(0, later).0[..1], false);
        assert!(now.wet() && now.rain.is_none());
    }

    #[test]
    fn round_trip_keeps_the_electron_shape() {
        let c = Cache {
            auto: Some(Loc { name: "Akşehir".into(), lat: 38.36, lon: 31.42, auto: true }),
            auto_at: 5,
            data: Some(data(true, 38.36)),
            at: 1000,
            err: String::new(),
        };
        let v = c.to_value();
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["auto", "autoAt", "data", "at", "err"]);
        assert_eq!(v["data"]["days"][0]["rain"], Value::Null);
        assert_eq!(v["data"]["cur"]["code"], json!(3));
        let mut extra = Map::new();
        extra.insert("weather".into(), v);
        assert_eq!(Cache::from_state(&extra), c);
    }

    #[test]
    fn reads_what_electron_wrote() {
        let extra = json!({"weather": {
            "auto": {"name": "İstanbul", "lat": 41.01, "lon": 28.95, "auto": true}, "autoAt": 1764600000000i64,
            "data": {"loc": {"name": "İstanbul", "lat": 41.01, "lon": 28.95, "auto": true},
                "cur": {"t": 9.3, "feels": 7.1, "hum": 81, "code": 2, "day": false, "wind": 12.4},
                "days": [{"date": "2026-12-01", "code": 3, "max": 11.2, "min": 6, "rain": 35}], "at": 1764600000000i64},
            "at": 1764600000000i64, "err": ""}});
        let c = Cache::from_state(extra.as_object().unwrap());
        let d = c.data.unwrap();
        assert_eq!(d.cur.hum, Some(81.0));
        // without hours: asked for again at once, until then the day rows still work
        assert!(d.hours.is_empty() && d.day(0, d.at).sky == Some(3));
        assert!(!Cache { data: Some(d.clone()), at: d.at, ..Default::default() }.fresh(None, d.at));
        assert_eq!(d.days[0].rain, Some(35.0));
        assert_eq!(c.auto.unwrap().name, "İstanbul");
    }

    #[test]
    fn malformed_cache_is_dropped() {
        let extra = json!({"weather": {"data": {"loc": 5}, "at": "x"}});
        let c = Cache::from_state(extra.as_object().unwrap());
        assert_eq!(c.data, None);
        assert_eq!(c.at, 0);
        assert_eq!(Cache::from_state(&Map::new()), Cache::default());
    }

    #[test]
    fn freshness_follows_the_place_in_use() {
        let c = Cache { data: Some(data(true, 1.0)), at: 0, ..Default::default() };
        assert!(c.fresh(None, TTL_MS - 1));
        assert!(!c.fresh(None, TTL_MS));
        // weather.js compares only the coordinates with a picked place.
        let picked = Loc { name: "Y".into(), lat: 1.0, lon: 2.0, auto: false };
        assert!(c.fresh(Some(&picked), 1));
        assert!(!c.fresh(Some(&Loc { lat: 1.5, ..picked.clone() }), 1));
        let c = Cache { data: Some(data(false, 1.0)), at: 0, ..Default::default() };
        assert!(c.fresh(Some(&picked), 1));
        assert!(!c.fresh(None, 1));
    }

    #[test]
    fn picked_place_needs_coordinates() {
        assert_eq!(Loc::from_setting(Some(&json!({"name": "A"}))), None);
        let l = Loc::from_setting(Some(&json!({"name": "A", "sub": "B", "lat": 1.5, "lon": 2}))).unwrap();
        assert_eq!((l.lat, l.lon, l.auto), (1.5, 2.0, false));
        let p = Place { name: "A".into(), sub: "B, C".into(), lat: 1.5, lon: 2.0 };
        assert_eq!(p.to_setting(), json!({"name": "A", "sub": "B, C", "lat": 1.5, "lon": 2.0}));
    }

    #[test]
    fn automatic_place_expires_after_a_day() {
        let c = Cache { auto: Some(Loc { name: "A".into(), lat: 0.0, lon: 0.0, auto: true }), auto_at: 0, ..Default::default() };
        assert!(c.auto_valid(LOC_TTL_MS - 1).is_some());
        assert!(c.auto_valid(LOC_TTL_MS).is_none());
    }
}
