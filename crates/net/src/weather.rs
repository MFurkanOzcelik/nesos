//! weather.js on the network side: Open-Meteo forecast and city search, and the rough place from
//! the connection's address (ipwho.is, then get.geojs.io). Same URLs, same fields, same order and
//! fallbacks as the reference; nothing else is sent. The answers are parsed into the shapes the
//! state file stores (`adacik_core::weather`).

use std::time::Duration;

use adacik_core::weather::{Cur, Day, Hour, Loc, Place, WeatherData};
use serde_json::Value;

use crate::http::{self, Error};
use adacik_core::say;

/// weather.js `getJson(url, ms = 8000)`.
const TIMEOUT: Duration = Duration::from_secs(8);
/// weather.js sends this User-Agent on all of its requests.
pub(crate) const USER_AGENT: &str = "Nesos/1.3 (weather)";
/// The connection's place is renamed to a search result within this many degrees.
const NEAR_DEG: f64 = 0.6;

/// What the UI asks for: the picked place (`settings.weatherLoc`), else the automatic place
/// still valid in the cache, else a fresh one is looked up.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherJob {
    pub picked: Option<Loc>,
    pub auto: Option<Loc>,
}

/// JS truthiness for the `a || b || 'Konum'` chains: a non-empty string.
fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

/// `+x`: a number, or a numeric string (geojs sends coordinates as strings).
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// ipwho.is: used when `success !== false && latitude != null`.
fn parse_ipwho(j: &Value) -> Option<Loc> {
    if j.get("success") == Some(&Value::Bool(false)) {
        return None;
    }
    let lat = j.get("latitude").and_then(Value::as_f64)?;
    let lon = j.get("longitude").and_then(Value::as_f64)?;
    let name = text(j.get("city")).or_else(|| text(j.get("region"))).unwrap_or_else(|| say!("Konum", "My location").into());
    Some(Loc { name, lat, lon, auto: true })
}

/// get.geojs.io: the fallback.
fn parse_geojs(j: &Value) -> Option<Loc> {
    let lat = number(j.get("latitude")).filter(|v| v.is_finite())?;
    let lon = number(j.get("longitude")).filter(|v| v.is_finite())?;
    let name = text(j.get("city")).or_else(|| text(j.get("region"))).unwrap_or_else(|| say!("Konum", "My location").into());
    Some(Loc { name, lat, lon, auto: true })
}

/// Places the city search offers at most.
const PLACES: usize = 6;

/// Open-Meteo geocoding `results` -> places (`sub` = "admin1, country"). It knows airports,
/// mountains and parks as well: only towns and districts are offered (GeoNames codes PPL…, ADM…).
fn parse_places(j: &Value) -> Vec<Place> {
    let Some(list) = j.get("results").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter(|r| {
            let code = r.get("feature_code").and_then(Value::as_str);
            code.is_none_or(|c| c.starts_with("PPL") || c.starts_with("ADM"))
        })
        .filter_map(|r| {
            let name = r.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let country = text(r.get("country")).map(|c| c.replace("Türkiye Cumhuriyeti", "Türkiye"));
            let sub: Vec<String> = text(r.get("admin1")).filter(|a| *a != name).into_iter().chain(country).collect();
            Some(Place {
                name,
                sub: sub.join(", "),
                lat: r.get("latitude")?.as_f64()?,
                lon: r.get("longitude")?.as_f64()?,
            })
        })
        .take(PLACES)
        .collect()
}

/// The search result next to the connection's place (the address services spell names in ASCII,
/// "Aksehir"; the search has the Turkish spelling).
fn nearest_name(l: &Loc, places: &[Place]) -> Option<String> {
    places
        .iter()
        .find(|r| (r.lat - l.lat).abs() < NEAR_DEG && (r.lon - l.lon).abs() < NEAR_DEG)
        .map(|r| r.name.clone())
}

/// The forecast query (weather.js `get`, plus the hours). Seven days, so that yesterday's answer
/// still has the six that are shown.
fn forecast_url(l: &Loc) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&timezone=auto&forecast_days=7\
         &current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max\
         &hourly=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m,precipitation_probability",
        l.lat, l.lon
    )
}

fn parse_forecast(j: &Value, l: &Loc, now: i64) -> Option<WeatherData> {
    let c = j.get("current")?;
    let d = j.get("daily")?;
    let f = |o: &Value, k: &str| o.get(k).and_then(Value::as_f64);
    let cur = Cur {
        t: f(c, "temperature_2m"),
        feels: f(c, "apparent_temperature"),
        hum: f(c, "relative_humidity_2m"),
        code: c.get("weather_code").and_then(Value::as_i64),
        day: c.get("is_day").and_then(Value::as_f64).is_some_and(|v| v != 0.0),
        wind: f(c, "wind_speed_10m"),
    };
    let col = |k: &str| d.get(k).and_then(Value::as_array);
    let at = |k: &str, i: usize| col(k).and_then(|a| a.get(i)).and_then(Value::as_f64);
    let days: Vec<Day> = col("time")?
        .iter()
        .enumerate()
        .map(|(i, t)| Day {
            date: t.as_str().unwrap_or_default().to_string(),
            code: col("weather_code").and_then(|a| a.get(i)).and_then(Value::as_i64),
            max: at("temperature_2m_max", i),
            min: at("temperature_2m_min", i),
            rain: at("precipitation_probability_max", i),
        })
        .collect();
    let offset = j.get("utc_offset_seconds").and_then(Value::as_i64).unwrap_or(0);
    let hours = j.get("hourly").and_then(|h| parse_hours(h, &days)).unwrap_or_default();
    Some(WeatherData { loc: l.clone(), cur, days, at: now, offset: Some(offset), hours })
}

/// The hours, if they are what the days promise: 24 of each, from the first midnight on.
fn parse_hours(h: &Value, days: &[Day]) -> Option<Vec<Hour>> {
    let times = h.get("time")?.as_array()?;
    let from = format!("{}T00:00", days.first()?.date);
    if times.len() != days.len() * 24 || times[0].as_str() != Some(&from) {
        return None;
    }
    let col = |k: &str| h.get(k).and_then(Value::as_array);
    let cols = [
        col("temperature_2m"),
        col("apparent_temperature"),
        col("relative_humidity_2m"),
        col("weather_code"),
        col("is_day"),
        col("wind_speed_10m"),
        col("precipitation_probability"),
    ];
    Some((0..times.len()).map(|i| cols.map(|c| c?.get(i)?.as_f64()).into()).collect())
}

/// weather.js `search(q)`: up to 6 places for a name of 2+ characters; `None` when the search
/// failed (the page then says so instead of "not found").
pub fn search_with(client: &http::Client, q: &str) -> Option<Vec<Place>> {
    let q = q.trim();
    if q.chars().count() < 2 {
        return Some(Vec::new());
    }
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?count={}&language={}&format=json&name={}",
        // some are left out
        PLACES * 2,
        say!("tr", "en"),
        http::encode_component(q)
    );
    match client.get_json(&url, TIMEOUT) {
        Ok(j) => Some(parse_places(&j)),
        Err(e) => {
            log("city search", &e);
            None
        }
    }
}

/// weather.js `ipLocation()`: ipwho.is first, get.geojs.io if that fails.
fn ip_location(client: &http::Client) -> Result<Loc, Error> {
    let first = client
        .get_json("https://ipwho.is/?fields=success,city,region,latitude,longitude", TIMEOUT)
        .ok()
        .and_then(|j| parse_ipwho(&j));
    if let Some(l) = first {
        return Ok(l);
    }
    let j = client.get_json("https://get.geojs.io/v1/ip/geo.json", TIMEOUT)?;
    parse_geojs(&j).ok_or(Error::Json)
}

/// The whole of weather.js `get()` after the cache check: place, then forecast. Returns the
/// forecast (None on failure) and a newly found automatic place with the time it was found.
pub fn fetch(job: &WeatherJob, now: impl Fn() -> i64) -> (Option<WeatherData>, Option<(Loc, i64)>) {
    let client = match http::Client::new(USER_AGENT) {
        Ok(c) => c,
        Err(e) => {
            log("weather", &e);
            return (None, None);
        }
    };
    let mut found = None;
    let loc = match (&job.picked, &job.auto) {
        (Some(p), _) => p.clone(),
        (None, Some(a)) => a.clone(),
        (None, None) => match ip_location(&client) {
            Ok(mut l) => {
                if let Some(name) = search_with(&client, &l.name).and_then(|list| nearest_name(&l, &list)) {
                    l.name = name;
                }
                found = Some((l.clone(), now()));
                l
            }
            Err(e) => {
                log("location", &e);
                return (None, None);
            }
        },
    };
    let data = match client.get_json(&forecast_url(&loc), TIMEOUT) {
        Ok(j) => parse_forecast(&j, &loc, now()),
        Err(e) => {
            log("forecast", &e);
            None
        }
    };
    (data, found)
}

/// One line for the log: what failed and the error code, never the URL (it carries the place).
pub(crate) fn log(what: &str, e: &Error) {
    eprintln!("adacik: {what} request failed: {e}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ipwho_rules() {
        let l = parse_ipwho(&json!({"success": true, "city": "", "region": "Konya", "latitude": 38.3, "longitude": 31.4})).unwrap();
        assert_eq!((l.name.as_str(), l.lat, l.auto), ("Konya", 38.3, true));
        assert_eq!(parse_ipwho(&json!({"success": false, "latitude": 1.0, "longitude": 2.0})), None);
        assert_eq!(parse_ipwho(&json!({"city": "A"})), None);
        let l = parse_ipwho(&json!({"latitude": 1.0, "longitude": 2.0})).unwrap();
        assert_eq!(l.name, "Konum");
    }

    #[test]
    fn geojs_sends_strings() {
        let l = parse_geojs(&json!({"city": "Aksehir", "latitude": "38.3574", "longitude": "31.4164"})).unwrap();
        assert_eq!((l.name.as_str(), l.lat, l.lon), ("Aksehir", 38.3574, 31.4164));
        assert_eq!(parse_geojs(&json!({"latitude": "x", "longitude": "1"})), None);
    }

    #[test]
    fn places_and_nearest() {
        let j = json!({"results": [
            {"name": "Akşehir", "admin1": "Konya", "country": "Türkiye", "latitude": 38.36, "longitude": 31.42},
            {"name": "Far", "country": "X", "latitude": 10.0, "longitude": 10.0},
            {"name": "İzmir", "admin1": "İzmir", "country": "Türkiye Cumhuriyeti", "feature_code": "PPLA", "latitude": 38.4, "longitude": 27.1},
            {"name": "Airport", "country": "X", "feature_code": "AIRP", "latitude": 10.0, "longitude": 10.0},
            {"name": "NoCoords"}]});
        let p = parse_places(&j);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2].sub, "Türkiye");
        assert_eq!(p[0].sub, "Konya, Türkiye");
        assert_eq!(p[1].sub, "X");
        let l = Loc { name: "Aksehir".into(), lat: 38.3574, lon: 31.4164, auto: true };
        assert_eq!(nearest_name(&l, &p).as_deref(), Some("Akşehir"));
        assert_eq!(nearest_name(&Loc { lat: 0.0, ..l }, &p), None);
        assert!(parse_places(&json!({})).is_empty());
    }

    #[test]
    fn forecast_shape() {
        let j = json!({
            "current": {"temperature_2m": 9.3, "apparent_temperature": 7.1, "relative_humidity_2m": 81,
                "weather_code": 2, "is_day": 0, "wind_speed_10m": 12.4},
            "daily": {"time": ["2026-12-02", "2026-12-03"], "weather_code": [3, 61],
                "temperature_2m_max": [11.2, 10.0], "temperature_2m_min": [6.0, null],
                "precipitation_probability_max": [35, 80]}});
        let l = Loc { name: "İstanbul".into(), lat: 41.0, lon: 29.0, auto: false };
        let d = parse_forecast(&j, &l, 77).unwrap();
        assert_eq!(d.cur.code, Some(2));
        assert!(!d.cur.day);
        assert_eq!(d.days.len(), 2);
        assert_eq!(d.days[1].min, None);
        assert_eq!(d.days[1].rain, Some(80.0));
        assert_eq!(d.at, 77);
        assert!(parse_forecast(&json!({"current": {}}), &l, 0).is_none());
        assert!(d.hours.is_empty());
    }

    #[test]
    fn hours_only_as_whole_days() {
        let time: Vec<String> = (0..24).map(|h| format!("2026-12-02T{h:02}:00")).collect();
        let mut j = json!({
            "utc_offset_seconds": 10800, "current": {},
            "daily": {"time": ["2026-12-02"]},
            "hourly": {"time": time, "temperature_2m": [1.5, null, 3], "weather_code": [3, 61], "is_day": [0, 1]}});
        let l = Loc { name: "İstanbul".into(), lat: 41.0, lon: 29.0, auto: false };
        let d = parse_forecast(&j, &l, 0).unwrap();
        assert_eq!((d.offset, d.hours.len()), (Some(10800), 24));
        assert_eq!((d.hours[0].t, d.hours[1].t, d.hours[1].code, d.hours[1].day), (Some(1.5), None, Some(61), true));
        assert_eq!(d.hours[23], Hour::default());
        j["hourly"]["time"][0] = "2026-12-01T00:00".into();
        assert!(parse_forecast(&j, &l, 0).unwrap().hours.is_empty());
    }

    #[test]
    fn forecast_url_like_the_reference() {
        let u = forecast_url(&Loc { name: String::new(), lat: 41.0, lon: 28.95, auto: true });
        assert!(u.starts_with("https://api.open-meteo.com/v1/forecast?latitude=41&longitude=28.95&timezone=auto&forecast_days=7&current="));
        assert!(u.contains("precipitation_probability_max&hourly=temperature_2m,") && u.ends_with(",precipitation_probability"));
    }
}
