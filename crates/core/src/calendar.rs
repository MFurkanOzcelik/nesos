//! Calendar data as the Electron app keeps it in the state file:
//!
//! * `calCache`: the last sync (`calsync.js syncAll` result), see [`CalCache`];
//! * `calsync`: the sources and the reminder lead (`app.js calCfg()`), see [`CalSync`];
//! * `events`: the island's own events by local day (`S.events`), see [`LocalEvents`].
//!
//! The types live here (not in `adacik-tools`, which computes them) because the sync result
//! travels from a worker thread to the UI inside an [`crate::event::Event`].

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use crate::say;

/// One synced event (calsync.js `expandIcs` / `readWindows` result objects). Times are epoch ms.
#[derive(Debug, Clone, PartialEq)]
pub struct CalEvent {
    pub id: String,
    pub title: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    pub loc: String,
    /// `"windows"` or a feed id.
    pub src: String,
    /// Windows calendar name (`x.cal`); only set for `src == "windows"` events.
    pub cal: Option<String>,
}

/// calsync.js `status[id]`: `{ ok: true, count }` or `{ ok: false, error }`.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedStatus {
    pub ok: bool,
    pub count: usize,
    pub error: String,
}

/// calsync.js `syncAll` result, stored as `calCache`:
/// `{ events: [...], status: { windows: {...}, <feed id>: {...} }, last: ms }`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CalCache {
    pub events: Vec<CalEvent>,
    /// Insertion-ordered: `"windows"` first (when enabled), then feeds in config order.
    pub status: Vec<(String, FeedStatus)>,
    pub last: i64,
}

fn num(o: &Map<String, Value>, k: &str) -> i64 {
    o.get(k).and_then(Value::as_f64).map_or(0, |v| v as i64)
}

fn text(o: &Map<String, Value>, k: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

impl CalCache {
    /// Reads `calCache` from the state file's top-level keys (empty when missing or malformed:
    /// main.js starts from `{ events: [], status: {}, last: 0 }`). Events without a numeric start
    /// are skipped.
    pub fn from_state(extra: &Map<String, Value>) -> CalCache {
        let Some(o) = extra.get("calCache").and_then(Value::as_object) else { return CalCache::default() };
        let events = o
            .get("events")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let e = e.as_object()?;
                        let start = e.get("start")?.as_f64()? as i64;
                        Some(CalEvent {
                            id: text(e, "id"),
                            title: text(e, "title"),
                            start,
                            end: e.get("end").and_then(Value::as_f64).map_or(start, |v| v as i64),
                            all_day: e.get("allDay").and_then(Value::as_bool).unwrap_or(false),
                            loc: text(e, "loc"),
                            src: text(e, "src"),
                            cal: e.get("cal").and_then(Value::as_str).map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let status = o
            .get("status")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| {
                        let v = v.as_object()?;
                        let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        Some((k.clone(), FeedStatus { ok, count: num(v, "count").max(0) as usize, error: text(v, "error") }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        CalCache { events, status, last: num(o, "last") }
    }

    /// The stored shape, keys in the order the reference writes them.
    pub fn to_value(&self) -> Value {
        let events = self
            .events
            .iter()
            .map(|e| {
                let mut m = Map::new();
                m.insert("id".into(), e.id.clone().into());
                m.insert("title".into(), e.title.clone().into());
                m.insert("start".into(), e.start.into());
                m.insert("end".into(), e.end.into());
                m.insert("allDay".into(), e.all_day.into());
                m.insert("loc".into(), e.loc.clone().into());
                m.insert("src".into(), e.src.clone().into());
                if let Some(c) = &e.cal {
                    m.insert("cal".into(), c.clone().into());
                }
                Value::Object(m)
            })
            .collect();
        let mut status = Map::new();
        for (k, s) in &self.status {
            let mut m = Map::new();
            m.insert("ok".into(), s.ok.into());
            if s.ok {
                m.insert("count".into(), s.count.into());
            } else {
                m.insert("error".into(), s.error.clone().into());
            }
            status.insert(k.clone(), Value::Object(m));
        }
        let mut m = Map::new();
        m.insert("events".into(), Value::Array(events));
        m.insert("status".into(), Value::Object(status));
        m.insert("last".into(), self.last.into());
        Value::Object(m)
    }

    pub fn status_of(&self, id: &str) -> Option<&FeedStatus> {
        self.status.iter().find(|(k, _)| k == id).map(|(_, s)| s)
    }
}

/// A linked iCalendar feed (`{ id, name, url, color }`).
#[derive(Debug, Clone, PartialEq)]
pub struct Feed {
    pub id: String,
    pub name: String,
    pub url: String,
    pub color: String,
}

/// app.js FEED_COLORS: a new feed takes the next one.
pub const FEED_COLORS: [&str; 6] = ["#4f8cff", "#2fc7a8", "#f2a53a", "#e8597a", "#9b6bf2", "#56b3c9"];
/// app.js srcColor('windows').
pub const WINDOWS_COLOR: &str = "#7aa7ff";
/// The reminder choices of the sources page (minutes; 0 = off).
pub const REMIND_CHOICES: [i64; 5] = [0, 5, 10, 15, 30];

/// `calCfg()`: `{ windows: true, feeds: [], remind: 10, ...S.calsync }`. Unknown keys survive.
#[derive(Debug, Clone, PartialEq)]
pub struct CalSync {
    /// `cfg.windows !== false`.
    pub windows: bool,
    pub feeds: Vec<Feed>,
    /// Minutes before a timed event; 0 = off.
    pub remind: i64,
    pub extra: Map<String, Value>,
}

impl Default for CalSync {
    fn default() -> Self {
        CalSync { windows: true, feeds: Vec::new(), remind: 10, extra: Map::new() }
    }
}

impl CalSync {
    pub fn from_state(extra: &Map<String, Value>) -> CalSync {
        let mut c = CalSync::default();
        let Some(o) = extra.get("calsync").and_then(Value::as_object) else { return c };
        let mut o = o.clone();
        if let Some(v) = o.remove("windows") {
            c.windows = v != Value::Bool(false);
        }
        if let Some(Value::Array(a)) = o.remove("feeds") {
            c.feeds = a
                .iter()
                .filter_map(|f| {
                    let f = f.as_object()?;
                    Some(Feed { id: text(f, "id"), name: text(f, "name"), url: text(f, "url"), color: text(f, "color") })
                })
                .filter(|f| !f.id.is_empty() && !f.url.is_empty())
                .collect();
        }
        if let Some(v) = o.remove("remind") {
            // `!m` turns reminders off for 0 / null / anything falsy.
            c.remind = v.as_f64().map_or(0, |m| m as i64);
        }
        c.extra = o;
        c
    }

    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("windows".into(), self.windows.into());
        let feeds = self
            .feeds
            .iter()
            .map(|f| {
                let mut o = Map::new();
                o.insert("id".into(), f.id.clone().into());
                o.insert("name".into(), f.name.clone().into());
                o.insert("url".into(), f.url.clone().into());
                o.insert("color".into(), f.color.clone().into());
                Value::Object(o)
            })
            .collect();
        m.insert("feeds".into(), Value::Array(feeds));
        m.insert("remind".into(), self.remind.into());
        for (k, v) in &self.extra {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }

    /// app.js srcName.
    pub fn src_name(&self, src: &str) -> String {
        if src == "windows" {
            return say!("Windows Takvimi", "Windows Calendar").into();
        }
        self.feeds.iter().find(|f| f.id == src).map_or_else(|| say!("Takvim", "Calendar").into(), |f| f.name.clone())
    }

    /// app.js srcColor; `None` = the accent (`var(--accent)`).
    pub fn src_color(&self, src: &str) -> Option<String> {
        if src == "windows" {
            return Some(WINDOWS_COLOR.into());
        }
        self.feeds.iter().find(|f| f.id == src).map(|f| f.color.clone()).filter(|c| !c.is_empty())
    }
}

/// One of the island's own events: `{ id: Date.now(), t: 'HH:MM' | 'Tüm gün', text }`.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalEvent {
    pub id: i64,
    pub t: String,
    pub text: String,
}

/// `S.events`: local day key (`YYYY-MM-DD`) -> events added that day.
pub type LocalEvents = BTreeMap<String, Vec<LocalEvent>>;

pub fn local_events_from_state(extra: &Map<String, Value>) -> LocalEvents {
    let mut out = LocalEvents::new();
    let Some(o) = extra.get("events").and_then(Value::as_object) else { return out };
    for (k, list) in o {
        let Some(a) = list.as_array() else { continue };
        let v: Vec<LocalEvent> = a
            .iter()
            .filter_map(|e| {
                let e = e.as_object()?;
                Some(LocalEvent { id: num(e, "id"), t: text(e, "t"), text: text(e, "text") })
            })
            .collect();
        if !v.is_empty() {
            out.insert(k.clone(), v);
        }
    }
    out
}

pub fn local_events_to_value(ev: &LocalEvents) -> Value {
    let mut m = Map::new();
    for (k, list) in ev {
        let a = list
            .iter()
            .map(|e| {
                let mut o = Map::new();
                o.insert("id".into(), e.id.into());
                o.insert("t".into(), e.t.clone().into());
                o.insert("text".into(), e.text.clone().into());
                Value::Object(o)
            })
            .collect();
        m.insert(k.clone(), Value::Array(a));
    }
    Value::Object(m)
}

/// `/^\d\d:\d\d$/` -> minutes after midnight.
pub fn hhmm(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() != 5 || b[2] != b':' || ![0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()) {
        return None;
    }
    let d = |i: usize| (b[i] - b'0') as i64;
    Some((d(0) * 10 + d(1)) * 60 + d(3) * 10 + d(4))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: (year, month 1..=12, day).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYY-MM-DD` of a day number (app.js `key(d)`).
pub fn day_key(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Day number of a `YYYY-MM-DD` key.
pub fn key_days(k: &str) -> Option<i64> {
    let mut it = k.split('-').map(|p| p.parse::<i64>().ok());
    let (Some(Some(y)), Some(Some(m)), Some(Some(d))) = (it.next(), it.next(), it.next()) else { return None };
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m, d))
}

/// Video calls an event can be joined at, by the host of their address. Only these open from a
/// button: an invitation comes from whoever sent it.
const CALLS: &[(&str, &str)] = &[
    ("meet.google.com", "Google Meet"),
    ("zoom.us", "Zoom"),
    ("teams.microsoft.com", "Teams"),
    ("teams.live.com", "Teams"),
    ("webex.com", "Webex"),
    ("whereby.com", "Whereby"),
    ("meet.jit.si", "Jitsi"),
];

/// The first video call address in a text and the service it belongs to.
pub fn call(text: &str) -> Option<(&str, &'static str)> {
    text.match_indices("https://").find_map(|(i, scheme)| {
        let end = text[i..].find(|c: char| c.is_whitespace() || "\"'<>\\)]".contains(c)).map_or(text.len(), |n| i + n);
        let link = text[i..end].trim_end_matches(['.', ',', ';']);
        // A port or a user name before the host leaves it unknown.
        let host = link.get(scheme.len()..)?.split(['/', '?', '#']).next()?.to_ascii_lowercase();
        let of = |h: &str| host == h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.'));
        CALLS.iter().find(|c| of(c.0)).map(|c| (link, c.1))
    })
}

/// The place of an event with the call address found elsewhere in it: kept in the place, where
/// 1.3.0 reads over it.
pub fn with_call(loc: &str, text: &str) -> String {
    match call(text) {
        Some((link, _)) if call(loc).is_none() => format!("{loc} {link}").trim().to_string(),
        _ => loc.to_string(),
    }
}

/// The place as it is shown: a call by its service's name instead of its address.
pub fn place(loc: &str) -> String {
    let Some((link, service)) = call(loc) else { return loc.to_string() };
    let rest = loc.replacen(link, " ", 1);
    let rest = rest.trim_matches(|c: char| c.is_whitespace() || ",;:-".contains(c));
    if rest.is_empty() { service.into() } else { format!("{rest} · {service}") }
}

/// Something to remind about: a timed synced event, or a timed local one.
#[derive(Debug, Clone, PartialEq)]
pub struct Reminder {
    /// app.js `it.id + '@' + it.start`, the "already reminded" key.
    pub key: String,
    pub start: i64,
    pub title: String,
    pub loc: String,
    /// Source name for the notification ("Windows Takvimi", a feed name, "Nesos").
    pub src: String,
}

/// Every upcoming timed item (start after `now`), synced and local. `off_min` is the local UTC
/// offset in minutes (east positive) used to place local `HH:MM` entries.
pub fn upcoming(cache: &CalCache, local: &LocalEvents, cfg: &CalSync, now: i64, off_min: i64) -> Vec<Reminder> {
    let mut out = Vec::new();
    for e in &cache.events {
        if !e.all_day && e.start > now {
            out.push(Reminder {
                key: format!("{}@{}", e.id, e.start),
                start: e.start,
                title: e.title.clone(),
                loc: e.loc.clone(),
                src: cfg.src_name(&e.src),
            });
        }
    }
    for (k, list) in local {
        let Some(day) = key_days(k) else { continue };
        for e in list {
            let Some(min) = hhmm(&e.t) else { continue };
            let t = (day * 1440 + min - off_min) * 60_000;
            if t > now {
                out.push(Reminder {
                    key: format!("local{}@{t}", e.id),
                    start: t,
                    title: e.text.clone(),
                    loc: String::new(),
                    src: "Nesos".into(),
                });
            }
        }
    }
    out
}

/// app.js reminder loop, event-driven: the items whose reminder is due now (start within
/// `remind` minutes) and the moment the next one becomes due. Electron looked every 20 s; here a
/// single one-shot timer waits for exactly that moment.
pub fn reminders_due(items: &[Reminder], remind_min: i64, now: i64) -> (Vec<&Reminder>, Option<i64>) {
    if remind_min <= 0 {
        return (Vec::new(), None);
    }
    let lead = remind_min * 60_000;
    let due = items.iter().filter(|r| r.start > now && r.start <= now + lead).collect();
    let next = items.iter().filter(|r| r.start > now + lead).map(|r| r.start - lead).min();
    (due, next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn calls_and_places() {
        let meet = "https://meet.google.com/abc-defg-hij";
        assert_eq!(call(&format!("Katıl: {meet}.\nGündem")), Some((meet, "Google Meet")));
        assert_eq!(call("<a href=\"https://us02web.zoom.us/j/1?pwd=x\">Zoom</a>"), Some(("https://us02web.zoom.us/j/1?pwd=x", "Zoom")));
        for no in ["", "Oda 3", "http://zoom.us/j/1", "https://notzoom.us/j/1", "https://zoom.us.example.com/", "https://zoom.us:x@example.com/", "https://example.com/?https"] {
            assert_eq!(call(no), None, "{no}");
        }
        assert_eq!(with_call("Oda 3", &format!("bkz {meet}")), format!("Oda 3 {meet}"));
        assert_eq!(with_call("", meet), meet);
        assert_eq!(with_call(meet, "https://zoom.us/j/1"), meet);
        assert_eq!(place(&format!("Oda 3, {meet}")), "Oda 3 · Google Meet");
        assert_eq!((place(meet).as_str(), place("Oda 3").as_str()), ("Google Meet", "Oda 3"));
    }

    #[test]
    fn cache_round_trip() {
        let extra = json!({"calCache": {
            "events": [
                {"id": "u@1", "title": "A", "start": 1000, "end": 2000, "allDay": false, "loc": "", "src": "f1"},
                {"id": "win@5@B", "title": "B", "start": 5, "end": 5, "allDay": true, "loc": "Oda", "src": "windows", "cal": "İş"}
            ],
            "status": {"windows": {"ok": true, "count": 1}, "f1": {"ok": false, "error": "HTTP 404"}},
            "last": 99}});
        let c = CalCache::from_state(extra.as_object().unwrap());
        assert_eq!(c.events.len(), 2);
        assert_eq!(c.events[1].cal.as_deref(), Some("İş"));
        assert_eq!(c.status_of("f1").unwrap().error, "HTTP 404");
        assert_eq!(c.to_value(), extra["calCache"]);
        assert_eq!(CalCache::from_state(&Map::new()), CalCache::default());
    }

    #[test]
    fn calsync_defaults_and_unknown_keys() {
        let c = CalSync::from_state(&Map::new());
        assert!(c.windows);
        assert_eq!(c.remind, 10);
        let extra = json!({"calsync": {"windows": false, "feeds": [{"id": "f1", "name": "İş", "url": "https://x/a.ics", "color": "#4f8cff"}], "remind": 0, "x": 1}});
        let c = CalSync::from_state(extra.as_object().unwrap());
        assert!(!c.windows);
        assert_eq!(c.remind, 0);
        assert_eq!(c.src_name("f1"), "İş");
        assert_eq!(c.src_name("nope"), "Takvim");
        assert_eq!(c.src_color("windows").as_deref(), Some(WINDOWS_COLOR));
        assert_eq!(c.to_value(), extra["calsync"]);
    }

    #[test]
    fn local_input_parsing() {
        assert_eq!(hhmm("09:05"), Some(545));
        assert_eq!(hhmm("Tüm gün"), None);
    }

    #[test]
    fn local_events_round_trip() {
        let extra = json!({"events": {"2024-01-15": [{"id": 1705312345678i64, "t": "14:30", "text": "Dişçi"}]}});
        let e = local_events_from_state(extra.as_object().unwrap());
        assert_eq!(e["2024-01-15"][0].text, "Dişçi");
        assert_eq!(local_events_to_value(&e), extra["events"]);
    }

    #[test]
    fn days_and_keys() {
        assert_eq!(day_key(days_from_civil(2024, 2, 29)), "2024-02-29");
        assert_eq!(key_days("2024-01-01"), Some(days_from_civil(2024, 1, 1)));
        assert_eq!(key_days("x"), None);
    }

    #[test]
    fn reminders_fire_once_lead_before() {
        let day = days_from_civil(2024, 1, 15);
        let mut local = LocalEvents::new();
        local.insert("2024-01-15".into(), vec![LocalEvent { id: 7, t: "10:00".into(), text: "Toplantı".into() }]);
        let cfg = CalSync::default();
        // Istanbul (UTC+3): 10:00 local is 07:00 UTC.
        let start = (day * 1440 + 7 * 60) * 60_000;
        let items = upcoming(&CalCache::default(), &local, &cfg, start - 3_600_000, 180);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].start, start);
        assert_eq!(items[0].src, "Nesos");
        let (due, next) = reminders_due(&items, 10, start - 3_600_000);
        assert!(due.is_empty());
        assert_eq!(next, Some(start - 600_000));
        let (due, next) = reminders_due(&items, 10, start - 600_000);
        assert_eq!(due.len(), 1);
        assert_eq!(next, None);
        assert_eq!(reminders_due(&items, 0, start - 600_000).0.len(), 0);
    }
}
