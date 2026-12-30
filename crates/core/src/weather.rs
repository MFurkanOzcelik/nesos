//! The weather card's data and its cache in the state file (`weather` key), as weather.js keeps
//! them. The network side lives in `adacik-net`; this module only holds the shapes and the
//! freshness rules, so the UI can decide without a round trip whether a fetch is needed.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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

/// A fetched forecast (`weather.data`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherData {
    pub loc: Loc,
    pub cur: Cur,
    pub days: Vec<Day>,
    pub at: i64,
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
    /// or any automatic one when nothing is picked) and younger than [`TTL_MS`].
    pub fn fresh(&self, picked: Option<&Loc>, now: i64) -> bool {
        let Some(d) = &self.data else { return false };
        let same = match picked {
            None => d.loc.auto,
            Some(l) => d.loc.lat == l.lat && d.loc.lon == l.lon,
        };
        same && now - self.at < TTL_MS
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
        }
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
