//! iCalendar (.ics) parsing and event expansion. Line-by-line translation of the pure parts of
//! `klonisland/calsync.js` (plus the small pure helpers around it in `app.js`). No network, no
//! clock reads, no time-zone database access: "now" and the local UTC offset are parameters.
//!
//! # `calCache` shape in `state.json`
//!
//! `main.js` keeps `store.calCache = await calsync.syncAll(cfg, RES)`, i.e. (all times are epoch
//! milliseconds, key order as written by the reference):
//!
//! ```json
//! { "events": [ { "id": "uid@1700000000000", "title": "...", "start": 1700000000000,
//!                 "end": 1700003600000, "allDay": false, "loc": "", "src": "f1abc",
//!                 "cal": "Optional, Windows calendar events only" } ],
//!   "status": { "windows": { "ok": true, "count": 12 },
//!               "f1abc":   { "ok": false, "error": "HTTP 404" } },
//!   "last": 1700000000000 }
//! ```
//!
//! [`CalCache`] / [`CalEvent`] / [`FeedStatus`] mirror that one-to-one (`all_day` is `allDay`; `cal`
//! is omitted when `None`; `count` only when `ok`, `error` only when not). They are defined in
//! `adacik_core::calendar`, which also does the JSON mapping.
//!
//! # Deviations forced by the Rust port (none change results for normal feeds)
//!
//! * "Local" time (floating times, all-day dates, recurrence wall-clock arithmetic) is a fixed
//!   UTC offset in minutes (`off_min`, east positive) instead of the JS engine's local zone, so a
//!   local DST change between occurrences is not modelled.
//! * Named TZIDs are resolved by a built-in table (see [`zone_for`]) instead of `Intl`. A zone that
//!   is valid for `Intl` but missing from the table falls back to local time like an unknown zone.

use std::collections::HashSet;

use crate::js::{js_number, trim};
use adacik_core::say;

/// calsync.js `DAY`.
pub const DAY: i64 = 86_400_000;
const MIN: i64 = 60_000;

/// calsync.js `syncAll`: events older than this many days before "now" are dropped.
pub const WINDOW_PAST_DAYS: i64 = 31;
/// calsync.js `syncAll`: events later than this many days after "now" are dropped.
pub const WINDOW_FUTURE_DAYS: i64 = 120;

// ---------------------------------------------------------------------------------------------
// Output types (calCache)
// ---------------------------------------------------------------------------------------------

// The calCache types live in `adacik_core::calendar` (they travel in an `Event` from the sync
// thread to the UI); re-exported here so this module's API is unchanged.
pub use adacik_core::calendar::{CalCache, CalEvent, FeedStatus};

/// A parsed VEVENT (the object `parseIcs` builds; `title`/`loc`/`uid` are `undefined` when absent).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawEvent {
    pub title: Option<String>,
    pub loc: Option<String>,
    /// The address of its video call, wherever the event keeps it.
    pub call: Option<String>,
    pub uid: Option<String>,
    pub start: Option<IcsDate>,
    pub end: Option<IcsDate>,
    /// `DURATION` in ms (`icsDur`; 0 behaves like "absent" exactly as the JS truthiness test does).
    pub dur: Option<i64>,
    pub rrule: Option<String>,
    pub ex: Vec<i64>,
    pub status: Option<String>,
    pub rec_id: Option<i64>,
}

/// calsync.js `icsDate` result `{ t, allDay }`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IcsDate {
    pub t: i64,
    pub all_day: bool,
}

// ---------------------------------------------------------------------------------------------
// Calendar arithmetic (replaces JS `Date`)
// ---------------------------------------------------------------------------------------------

/// Days since 1970-01-01 for a proleptic Gregorian date (month 1..=12). Hinnant's algorithm.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: (year, month 1..=12, day).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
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

/// Weekday of a day number, 0 = Sunday (JS `getDay`). 1970-01-01 was a Thursday.
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

/// JS `new Date(y, mo, d, h, mi, s)` / `Date.UTC(...)` with a fixed zone offset: `mo` is 0-based and
/// every field may overflow (JS normalises them), `off_min` is minutes east of UTC.
fn make_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, off_min: i32) -> i64 {
    let y = y + mo.div_euclid(12);
    let mo = mo.rem_euclid(12);
    let days = days_from_civil(y, mo + 1, 1) + d - 1;
    ((days * 86_400) + h * 3600 + mi * 60 + s) * 1000 - off_min as i64 * MIN
}

/// Broken-down local time (JS `getFullYear/getMonth/getDate/getDay/getHours/...`).
#[derive(Debug, Clone, Copy)]
struct Fields {
    y: i64,
    mo: i64, // 0-based
    d: i64,
    dow: i64,
    h: i64,
    mi: i64,
    s: i64,
}

fn fields(t: i64, off_min: i32) -> Fields {
    let shifted = t + off_min as i64 * MIN;
    let days = shifted.div_euclid(DAY);
    let rem = shifted.rem_euclid(DAY) / 1000;
    let (y, m, d) = civil_from_days(days);
    Fields { y, mo: m - 1, d, dow: weekday(days), h: rem / 3600, mi: rem / 60 % 60, s: rem % 60 }
}

// ---------------------------------------------------------------------------------------------
// Time zones (replaces `zoneOk` + `Intl.DateTimeFormat` offset lookups)
// ---------------------------------------------------------------------------------------------

/// DST rule families the built-in table needs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rule {
    None,
    /// Last Sunday of March 01:00 UTC .. last Sunday of October 01:00 UTC.
    Eu,
    /// Second Sunday of March 02:00 local .. first Sunday of November 02:00 local DST.
    Us,
    /// Southern hemisphere (Sydney): first Sunday of October 02:00 .. first Sunday of April 03:00 DST.
    Au,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Zone {
    std_min: i32,
    rule: Rule,
}

/// Day-of-month of the last Sunday of month `m` (1..=12).
fn last_sunday(y: i64, m: i64) -> i64 {
    let next = if m == 12 { days_from_civil(y + 1, 1, 1) } else { days_from_civil(y, m + 1, 1) };
    let last = next - 1;
    civil_from_days(last).2 - weekday(last)
}

/// Day-of-month of the `n`-th (1-based) Sunday of month `m`.
fn nth_sunday(y: i64, m: i64, n: i64) -> i64 {
    let dow1 = weekday(days_from_civil(y, m, 1));
    1 + (7 - dow1) % 7 + 7 * (n - 1)
}

impl Zone {
    /// UTC offset in ms at the UTC instant `t` (what `zoned`'s inner `off(t)` computes via `Intl`).
    fn offset_ms(self, t: i64) -> i64 {
        let std = self.std_min as i64 * MIN;
        let y = civil_from_days((t + std).div_euclid(DAY)).0;
        let at_utc = |m: i64, d: i64, secs: i64| (days_from_civil(y, m, d) * 86_400 + secs) * 1000;
        let dst = match self.rule {
            Rule::None => false,
            Rule::Eu => {
                t >= at_utc(3, last_sunday(y, 3), 3600) && t < at_utc(10, last_sunday(y, 10), 3600)
            }
            Rule::Us => {
                let a = at_utc(3, nth_sunday(y, 3, 2), 7200) - std;
                let b = at_utc(11, nth_sunday(y, 11, 1), 7200) - std - 3_600_000;
                t >= a && t < b
            }
            Rule::Au => {
                let end = at_utc(4, nth_sunday(y, 4, 1), 3 * 3600) - std - 3_600_000;
                let start = at_utc(10, nth_sunday(y, 10, 1), 7200) - std;
                t < end || t >= start
            }
        };
        std + if dst { 3_600_000 } else { 0 }
    }
}

/// IANA name (any case, as `Intl` accepts) -> zone. Covers every target of calsync.js `WIN_TZ` plus
/// the common neighbours; current rules only (no historical transitions, e.g. Turkey is fixed +03).
fn iana_zone(name: &str) -> Option<Zone> {
    let z = |std_min, rule| Some(Zone { std_min, rule });
    match name.to_ascii_lowercase().as_str() {
        "utc" | "etc/utc" | "gmt" | "etc/gmt" => z(0, Rule::None),
        "europe/istanbul" | "asia/istanbul" | "europe/moscow" | "europe/minsk" | "asia/riyadh" | "asia/baghdad"
        | "asia/kuwait" | "asia/qatar" => z(180, Rule::None),
        "europe/bucharest" | "europe/chisinau" | "europe/kiev" | "europe/kyiv" | "europe/athens" | "europe/sofia"
        | "europe/helsinki" | "europe/riga" | "europe/tallinn" | "europe/vilnius" => z(120, Rule::Eu),
        "europe/berlin" | "europe/budapest" | "europe/warsaw" | "europe/paris" | "europe/madrid" | "europe/rome"
        | "europe/amsterdam" | "europe/brussels" | "europe/vienna" | "europe/zurich" | "europe/stockholm"
        | "europe/oslo" | "europe/copenhagen" | "europe/prague" | "europe/belgrade" | "europe/zagreb"
        | "europe/luxembourg" => z(60, Rule::Eu),
        "europe/london" | "europe/dublin" | "europe/lisbon" => z(0, Rule::Eu),
        "atlantic/reykjavik" => z(0, Rule::None),
        "asia/dubai" | "asia/muscat" | "asia/baku" | "asia/tbilisi" => z(240, Rule::None),
        "asia/kolkata" | "asia/calcutta" => z(330, Rule::None),
        "asia/shanghai" | "asia/hong_kong" | "asia/singapore" | "asia/taipei" => z(480, Rule::None),
        "asia/tokyo" | "asia/seoul" => z(540, Rule::None),
        "america/new_york" | "america/toronto" | "america/detroit" => z(-300, Rule::Us),
        "america/chicago" => z(-360, Rule::Us),
        "america/denver" => z(-420, Rule::Us),
        "america/los_angeles" | "america/vancouver" => z(-480, Rule::Us),
        "australia/sydney" | "australia/melbourne" => z(600, Rule::Au),
        _ => None,
    }
}

/// calsync.js `WIN_TZ`: Windows zone name -> IANA name.
fn win_tz(name: &str) -> Option<&'static str> {
    Some(match name {
        "Turkey Standard Time" => "Europe/Istanbul",
        "GTB Standard Time" => "Europe/Bucharest",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "Romance Standard Time" => "Europe/Paris",
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "FLE Standard Time" => "Europe/Kiev",
        "Russian Standard Time" => "Europe/Moscow",
        "Arabian Standard Time" => "Asia/Dubai",
        "Arab Standard Time" => "Asia/Riyadh",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "UTC" | "Coordinated Universal Time" => "UTC",
        _ => return None,
    })
}

/// calsync.js `zoneOk(tz) ? tz : WIN_TZ[tz]` -> usable zone, `None` = fall back to local time.
fn zone_for(tz: &str) -> Option<Zone> {
    iana_zone(tz).or_else(|| win_tz(tz).and_then(iana_zone))
}

/// calsync.js `zoned`: wall-clock time (month 1-based) in a named zone -> epoch ms. Same two-pass
/// offset refinement as the reference; unknown zone -> local time.
fn zoned(a: [i64; 6], tz: &str, off_min: i32) -> i64 {
    let Some(zone) = zone_for(tz) else {
        return make_ms(a[0], a[1] - 1, a[2], a[3], a[4], a[5], off_min);
    };
    let guess = make_ms(a[0], a[1] - 1, a[2], a[3], a[4], a[5], 0);
    let t = guess - zone.offset_ms(guess);
    guess - zone.offset_ms(t)
}

// ---------------------------------------------------------------------------------------------
// Property parsing
// ---------------------------------------------------------------------------------------------

/// `n` ASCII digits at `b[at..]` (JS `\d{n}`), as a number.
fn digits(b: &[u8], at: usize, n: usize) -> Option<i64> {
    let s = b.get(at..at + n)?;
    s.iter().all(u8::is_ascii_digit).then(|| s.iter().fold(0i64, |a, d| a * 10 + (d - b'0') as i64))
}

/// Property parameters (`P` in `parseIcs`): upper-cased keys, later duplicates win.
#[derive(Debug, Default)]
struct Params(Vec<(String, String)>);

impl Params {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

/// calsync.js `icsDate(val, P)`. Only `VALUE` and `TZID` are read from `params`. Returns `None`
/// where the reference returns `null`.
///
/// Reference quirk: with `VALUE=DATE` and a value that does not start with 8 digits the JS code
/// dereferences `null` and throws (the whole feed then fails); here that case is simply `None`.
fn ics_date(val: &str, params: &Params, off_min: i32) -> Option<IcsDate> {
    let v = trim(val);
    let b = v.as_bytes();
    let exact_date = b.len() == 8 && digits(b, 0, 8).is_some();
    if exact_date || params.get("VALUE") == Some("DATE") {
        let (y, m, d) = (digits(b, 0, 4)?, digits(b, 4, 2)?, digits(b, 6, 2)?);
        return Some(IcsDate { t: make_ms(y, m - 1, d, 0, 0, 0, off_min), all_day: true });
    }
    // ^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})(Z?)$
    let z = match b.len() {
        15 => false,
        16 if b[15] == b'Z' => true,
        _ => return None,
    };
    if b[8] != b'T' {
        return None;
    }
    let a = [digits(b, 0, 4)?, digits(b, 4, 2)?, digits(b, 6, 2)?, digits(b, 9, 2)?, digits(b, 11, 2)?, digits(b, 13, 2)?];
    if z {
        return Some(IcsDate { t: make_ms(a[0], a[1] - 1, a[2], a[3], a[4], a[5], 0), all_day: false });
    }
    if let Some(tz) = params.get("TZID").filter(|s| !s.is_empty()) {
        return Some(IcsDate { t: zoned(a, tz, off_min), all_day: false });
    }
    Some(IcsDate { t: make_ms(a[0], a[1] - 1, a[2], a[3], a[4], a[5], off_min), all_day: false })
}

/// calsync.js `icsDur`: `^([+-])?P(?:nW)?(?:nD)?(?:T(?:nH)?(?:nM)?(?:nS)?)?$` -> ms, 0 when it does
/// not match.
fn ics_dur(v: &str) -> i64 {
    fn take(s: &mut &str, suffix: char) -> Option<i64> {
        let n = s.chars().take_while(char::is_ascii_digit).count();
        if n == 0 || !s[n..].starts_with(suffix) {
            return None;
        }
        let v = s[..n].parse().unwrap_or(i64::MAX / 1_000_000_000);
        *s = &s[n + 1..];
        Some(v)
    }
    let (sign, rest) = match v.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, v.strip_prefix('+').unwrap_or(v)),
    };
    let Some(mut s) = rest.strip_prefix('P') else { return 0 };
    let w = take(&mut s, 'W');
    let d = take(&mut s, 'D');
    let (mut h, mut m, mut sec) = (None, None, None);
    if let Some(t) = s.strip_prefix('T') {
        s = t;
        h = take(&mut s, 'H');
        m = take(&mut s, 'M');
        sec = take(&mut s, 'S');
    }
    if !s.is_empty() {
        return 0;
    }
    let (w, d, h, m, sec) = (w.unwrap_or(0), d.unwrap_or(0), h.unwrap_or(0), m.unwrap_or(0), sec.unwrap_or(0));
    sign * ((w * 7 + d) * DAY + h * 3_600_000 + m * 60_000 + sec * 1000)
}

/// calsync.js `unesc`: `\n`/`\N` -> space, then `\,` `\;` `\\` unescaped, then trimmed. The two
/// passes run in this order, so `\\n` (escaped backslash + n) loses its `n` pair like in the JS.
fn unesc(s: &str) -> String {
    let mut a = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && matches!(it.peek(), Some('n' | 'N')) {
            it.next();
            a.push(' ');
        } else {
            a.push(c);
        }
    }
    let mut b = String::with_capacity(a.len());
    let mut it = a.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && matches!(it.peek(), Some(',' | ';' | '\\')) {
            b.push(it.next().unwrap());
        } else {
            b.push(c);
        }
    }
    trim(&b).to_string()
}

/// Unfold continuation lines: JS `replace(/\r?\n[ \t]/g, '')`.
fn unfold(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let nl = if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') { i + 1 } else { i };
        if b[nl] == b'\n' && matches!(b.get(nl + 1), Some(b' ' | b'\t')) {
            i = nl + 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    // Only ASCII bytes were removed, so UTF-8 validity is preserved.
    String::from_utf8(out).unwrap_or_default()
}

/// calsync.js `parseIcs`: all VEVENTs that have a valid `DTSTART`. `off_min` = local UTC offset.
///
/// Quirks kept from the reference: line splitting needs a `\r?\n` (a lone `\r` stays in the line);
/// `BEGIN:VEVENT`/`END:VEVENT` are compared exactly (no trimming, case-sensitive); a property line
/// whose value contains `\r`, U+2028 or U+2029 is skipped (JS `.` does not match them); a quoted
/// parameter only loses its *leading* quote (the regex has no `g` flag), so `TZID="Europe/Berlin"`
/// keeps a trailing quote, is not a known zone and falls back to local time; a repeated `SUMMARY`,
/// `DTSTART`, ... replaces the earlier value (an invalid later `DTSTART` clears it).
pub fn parse_ics(text: &str, off_min: i32) -> Vec<RawEvent> {
    let unfolded = unfold(text);
    let parts: Vec<&str> = unfolded.split('\n').collect();
    let mut evs = Vec::new();
    let mut cur: Option<RawEvent> = None;
    for (i, part) in parts.iter().enumerate() {
        let raw = if i + 1 < parts.len() { part.strip_suffix('\r').unwrap_or(part) } else { part };
        if raw == "BEGIN:VEVENT" {
            cur = Some(RawEvent::default());
            continue;
        }
        if raw == "END:VEVENT" {
            if let Some(c) = cur.take() {
                if c.start.is_some() {
                    evs.push(c);
                }
            }
            continue;
        }
        let Some(cur) = cur.as_mut() else { continue };
        // ^([A-Za-z-]+)((?:;[^:]*)?):(.*)$
        let nlen = raw.bytes().take_while(|c| c.is_ascii_alphabetic() || *c == b'-').count();
        if nlen == 0 {
            continue;
        }
        let rest = &raw[nlen..];
        if !(rest.starts_with(';') || rest.starts_with(':')) {
            continue;
        }
        let Some(ci) = rest.find(':') else { continue };
        let (pstr, val) = (&rest[..ci], &rest[ci + 1..]);
        if val.contains(['\r', '\u{2028}', '\u{2029}']) {
            continue;
        }
        let name = raw[..nlen].to_ascii_uppercase();
        let mut params = Params::default();
        for p in pstr.split(';').skip(1) {
            if let Some(eq) = p.find('=').filter(|&e| e > 0) {
                let v = &p[eq + 1..];
                let v = v.strip_prefix('"').or_else(|| v.strip_suffix('"')).unwrap_or(v);
                params.0.push((p[..eq].to_ascii_uppercase(), v.to_string()));
            }
        }
        match name.as_str() {
            "SUMMARY" => cur.title = Some(unesc(val)),
            "LOCATION" => cur.loc = Some(unesc(val)),
            "URL" | "DESCRIPTION" | "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL" if cur.call.is_none() => {
                cur.call = adacik_core::calendar::call(&unesc(val)).map(|c| c.0.to_string());
            }
            "UID" => cur.uid = Some(val.to_string()),
            "DTSTART" => cur.start = ics_date(val, &params, off_min),
            "DTEND" => cur.end = ics_date(val, &params, off_min),
            "DURATION" => cur.dur = Some(ics_dur(val)),
            "RRULE" => cur.rrule = Some(val.to_string()),
            "EXDATE" => {
                for x in val.split(',') {
                    if let Some(d) = ics_date(x, &params, off_min) {
                        cur.ex.push(d.t);
                    }
                }
            }
            "STATUS" => cur.status = Some(val.to_uppercase()),
            "RECURRENCE-ID" => {
                if let Some(d) = ics_date(val, &params, off_min) {
                    cur.rec_id = Some(d.t);
                }
            }
            _ => {}
        }
    }
    evs
}

// ---------------------------------------------------------------------------------------------
// Expansion
// ---------------------------------------------------------------------------------------------

/// calsync.js `eventLength`: DTEND wins, then a non-zero DURATION, else one day for all-day events.
fn event_length(ev: &RawEvent) -> i64 {
    let start = ev.start.expect("parse_ics only returns events with a start");
    if let Some(e) = ev.end {
        return (e.t - start.t).max(0);
    }
    if let Some(d) = ev.dur.filter(|d| *d != 0) {
        return d;
    }
    if start.all_day { DAY } else { 0 }
}

/// JS `new Date(y, mo, d, ...H)` with float (possibly fractional or NaN) day/month arithmetic:
/// components are truncated like `ToIntegerOrInfinity`; NaN/infinite/huge -> invalid date (`None`).
fn at(y: f64, mo: f64, d: f64, h: [i64; 3], off_min: i32) -> Option<i64> {
    if !(y.is_finite() && mo.is_finite() && d.is_finite()) || y.abs() > 1e9 || mo.abs() > 1e11 || d.abs() > 1e11 {
        return None;
    }
    Some(make_ms(y as i64, mo as i64, d as i64, h[0], h[1], h[2], off_min))
}

/// `R.KEY` lookup in the parsed RRULE (later duplicates win, keys upper-cased).
fn rr<'a>(r: &'a [(String, String)], k: &str) -> Option<&'a str> {
    r.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

/// One BYDAY entry: ordinal (`0` = every) and weekday (0 = Sunday; -1 = unknown code, kept like
/// the reference's `indexOf` -1).
type ByDay = (i64, i64);

/// calsync.js `occurrences(ev, from, to)`: occurrence start times of one VEVENT inside `[from, to]`.
/// Supports DAILY / WEEKLY (BYDAY) / MONTHLY (by date, or BYDAY like `2TU`, `-1FR`) / YEARLY with
/// INTERVAL, COUNT, UNTIL and EXDATE; any other FREQ yields just the first start.
///
/// Reference quirks kept: at most 5000 periods are walked; BYMONTHDAY takes a single number (a
/// list is NaN -> no results); a negative BYMONTHDAY never matches; a month-based rule skips months
/// that overflow (31st in a 30-day month, Feb 29) instead of clamping; an unknown BYDAY code
/// (e.g. `XX`) acts as Saturday in WEEKLY and never matches in MONTHLY; `UNTIL` given as a date
/// means local midnight of that day, so a later occurrence on the UNTIL day is excluded; INTERVAL
/// that is not a number produces nothing; COUNT counts occurrences even if they fall outside
/// `[from, to]` or are excluded by EXDATE.
pub fn occurrences(ev: &RawEvent, from: i64, to: i64, off_min: i32) -> Vec<i64> {
    let s0 = ev.start.expect("parse_ics only returns events with a start").t;
    let len = event_length(ev);
    let ex: HashSet<i64> = ev.ex.iter().copied().collect();
    let mut out = Vec::new();
    let keep = |t: i64, out: &mut Vec<i64>| {
        if !ex.contains(&t) && t + len.max(1) > from && t <= to {
            out.push(t);
        }
    };
    let Some(rrule) = ev.rrule.as_deref() else {
        keep(s0, &mut out);
        return out;
    };
    // Object.fromEntries(rrule.split(';').map(x => [x.slice(0, i).toUpperCase(), x.slice(i + 1)]))
    let r: Vec<(String, String)> = rrule
        .split(';')
        .map(|x| match x.find('=') {
            Some(i) => (x[..i].to_ascii_uppercase(), x[i + 1..].to_string()),
            None => {
                // indexOf == -1: slice(0, -1) drops the last char, slice(0) keeps everything
                let mut k = x.chars();
                k.next_back();
                (k.as_str().to_ascii_uppercase(), x.to_string())
            }
        })
        .collect();
    let nonempty = |k: &str| rr(&r, k).filter(|v| !v.is_empty());
    let iv = nonempty("INTERVAL").map_or(1.0, js_number);
    let iv = if iv.is_nan() { f64::NAN } else { iv.max(1.0) };
    let count = nonempty("COUNT").map_or(f64::INFINITY, js_number);
    let until = nonempty("UNTIL").map_or(f64::INFINITY, |u| {
        ics_date(u, &Params::default(), off_min).map_or(f64::INFINITY, |d| d.t as f64)
    });
    const DOW: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
    // /^([+-]?\d+)?([A-Z]{2})$/ per comma-separated entry; entries that do not match are dropped.
    let byday: Option<Vec<ByDay>> = nonempty("BYDAY").map(|s| {
        s.split(',')
            .filter_map(|x| {
                let b = x.as_bytes();
                if b.len() < 2 || !b[b.len() - 2..].iter().all(u8::is_ascii_uppercase) {
                    return None;
                }
                let (num, code) = x.split_at(x.len() - 2);
                let n = if num.is_empty() {
                    0
                } else {
                    let digits = num.strip_prefix(['+', '-']).unwrap_or(num);
                    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                        return None;
                    }
                    num.parse::<i64>().unwrap_or(if num.starts_with('-') { i64::MIN / 4 } else { i64::MAX / 4 })
                };
                Some((n, DOW.iter().position(|d| *d == code).map_or(-1, |p| p as i64)))
            })
            .collect()
    });
    let sf = fields(s0, off_min);
    let h = [sf.h, sf.mi, sf.s];
    let (sy, sm, sd, sdow) = (sf.y as f64, sf.mo as f64, sf.d as f64, sf.dow);
    let freq = rr(&r, "FREQ");
    let mut n = 0.0f64;
    for i in 0..5000 {
        let i = i as f64;
        let mut c: Vec<i64> = Vec::new();
        match freq {
            Some("DAILY") => c.extend(at(sy, sm, sd + i * iv, h, off_min)),
            Some("WEEKLY") => {
                let mon = sd - ((sdow + 6) % 7) as f64 + i * 7.0 * iv;
                let days: Vec<i64> = byday.as_ref().map_or(vec![sdow], |b| b.iter().map(|x| x.1).collect());
                c = days.iter().filter_map(|d| at(sy, sm, mon + ((d + 6) % 7) as f64, h, off_min)).collect();
                c.sort_unstable();
            }
            Some("MONTHLY") => {
                let mo = sm + i * iv;
                if let Some(byday) = &byday {
                    if mo.is_finite() && mo.abs() < 1e9 {
                        let (yy, mm) = (sf.y, mo as i64);
                        let last = fields(make_ms(yy, mm + 1, 0, 0, 0, 0, 0), 0).d;
                        for b in byday {
                            let days: Vec<i64> =
                                (1..=last).filter(|d| fields(make_ms(yy, mm, *d, 0, 0, 0, 0), 0).dow == b.1).collect();
                            let pick: Vec<i64> = if b.0 > 0 {
                                days.get((b.0 - 1) as usize).copied().into_iter().collect()
                            } else if b.0 < 0 {
                                let idx = days.len() as i64 + b.0;
                                if idx >= 0 { days.get(idx as usize).copied().into_iter().collect() } else { vec![] }
                            } else {
                                days
                            };
                            c.extend(pick.into_iter().filter_map(|d| at(sy, mo, d as f64, h, off_min)));
                        }
                        c.sort_unstable();
                    }
                } else {
                    let d = nonempty("BYMONTHDAY").map_or(sd, js_number);
                    if let Some(t) = at(sy, mo, d, h, off_min) {
                        if fields(t, off_min).mo as f64 == ((mo % 12.0) + 12.0) % 12.0 {
                            c = vec![t];
                        }
                    }
                }
            }
            Some("YEARLY") => {
                if let Some(t) = at(sy + i * iv, sm, sd, h, off_min) {
                    if fields(t, off_min).mo as f64 == sm {
                        c = vec![t];
                    }
                }
            }
            _ => {
                keep(s0, &mut out);
                return out;
            }
        }
        for &t in &c {
            if t < s0 {
                continue;
            }
            if t as f64 > until || n >= count {
                return out;
            }
            n += 1.0;
            keep(t, &mut out);
        }
        if c.first().is_some_and(|&t| t > to) {
            break;
        }
    }
    out
}

/// calsync.js `expandIcs(text, from, to, src)`: parse, drop `STATUS:CANCELLED`, expand recurrences
/// into `[from, to]` and skip instances that were edited separately (`RECURRENCE-ID`).
///
/// Reference quirks kept: the override match key is `uid|recId` (a missing UID is the text
/// `undefined`); the id is `(uid || title) + '@' + start` (`undefined` when both are missing); an
/// empty title becomes `(Başlıksız)`; output stops once it holds more than 3000 events.
pub fn expand_ics(text: &str, from: i64, to: i64, src: &str, off_min: i32) -> Vec<CalEvent> {
    let key = |uid: &Option<String>| uid.clone().unwrap_or_else(|| "undefined".into());
    let evs: Vec<RawEvent> =
        parse_ics(text, off_min).into_iter().filter(|e| e.status.as_deref() != Some("CANCELLED")).collect();
    let is_override = |e: &RawEvent| e.rec_id.is_some_and(|r| r != 0); // JS truthiness: 0 is falsy
    let moved: HashSet<String> =
        evs.iter().filter(|e| is_override(e)).map(|e| format!("{}|{}", key(&e.uid), e.rec_id.unwrap())).collect();
    let mut out = Vec::new();
    for ev in &evs {
        let len = event_length(ev);
        for t in occurrences(ev, from, to, off_min) {
            if !is_override(ev) && moved.contains(&format!("{}|{}", key(&ev.uid), t)) {
                continue;
            }
            let base = match ev.uid.as_deref().filter(|u| !u.is_empty()) {
                Some(u) => u.to_string(),
                None => ev.title.clone().unwrap_or_else(|| "undefined".into()),
            };
            out.push(CalEvent {
                id: format!("{base}@{t}"),
                title: ev.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| say!("(Başlıksız)", "(No title)").into()),
                start: t,
                end: t + len,
                all_day: ev.start.is_some_and(|s| s.all_day),
                loc: adacik_core::calendar::with_call(ev.loc.as_deref().unwrap_or_default(), ev.call.as_deref().unwrap_or_default()),
                src: src.to_string(),
                cal: None,
            });
            if out.len() > 3000 {
                return out;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Sync helpers (the pure parts of fetchIcs / readWindows / syncAll / app.js syncedOn)
// ---------------------------------------------------------------------------------------------

/// calsync.js `fetchIcs` first line: trim and turn a leading `webcal://` (any case) into `https://`.
pub fn normalize_feed_url(url: &str) -> String {
    let u = trim(url);
    match u.get(..9) {
        Some(p) if p.eq_ignore_ascii_case("webcal://") => format!("https://{}", &u[9..]),
        _ => u.to_string(),
    }
}

/// calsync.js `fetchIcs`: `/^[a-z]:\\|^\\\\/i` — a local drive path or UNC path is read from disk
/// instead of fetched.
pub fn is_local_path(url: &str) -> bool {
    let b = url.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') || url.starts_with("\\\\")
}

/// app.js add-feed check: `/^(https?|webcal):\/\//i`.
pub fn is_feed_url(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("webcal://")
}

/// calsync.js `fetchIcs` body check (HTTP only; local files are not checked): the text must contain
/// `BEGIN:VCALENDAR` (case-insensitive). The error text is shown to the user as is.
pub fn check_ics_body(text: &str) -> Result<(), String> {
    if text.to_ascii_lowercase().contains("begin:vcalendar") {
        Ok(())
    } else {
        Err(say!("Bu bağlantı bir takvim (ICS) dosyası döndürmedi", "This link did not return a calendar (ICS) file").into())
    }
}

/// calsync.js `syncAll` window: `[now - 31 days, now + 120 days]`.
pub fn sync_window(now: i64) -> (i64, i64) {
    (now - WINDOW_PAST_DAYS * DAY, now + WINDOW_FUTURE_DAYS * DAY)
}

/// calsync.js `readWindows` row mapping: `start` already parsed (`Date.parse`), `min` = duration in
/// minutes (`x.min || 0`), empty title -> `(Başlıksız)` (the id keeps the raw title).
pub fn windows_event(start: i64, title: &str, min: i64, all_day: bool, loc: &str, cal: Option<&str>) -> CalEvent {
    let title_out = if title.is_empty() { say!("(Başlıksız)", "(No title)") } else { title };
    CalEvent {
        id: format!("win@{start}@{title}"),
        title: title_out.to_string(),
        start,
        end: start + min * MIN,
        all_day,
        loc: loc.to_string(),
        src: "windows".into(),
        cal: cal.map(str::to_string),
    }
}

/// One feed's downloaded result for [`sync_all`]: the ICS text, or the error message to show.
pub struct FeedInput<'a> {
    pub id: &'a str,
    pub text: Result<&'a str, String>,
}

/// calsync.js `syncAll` after the I/O: `windows` is `None` when the Windows calendar is disabled,
/// else its events or the error text. Windows events are window-filtered (`end >= from && start <=
/// to`), feeds are expanded into the window, everything is stably sorted by start. A feed that
/// failed keeps its status entry and contributes no events.
pub fn sync_all(windows: Option<Result<Vec<CalEvent>, String>>, feeds: &[FeedInput], now: i64, off_min: i32) -> CalCache {
    let (from, to) = sync_window(now);
    let mut status = Vec::new();
    let mut events = Vec::new();
    match windows {
        Some(Ok(w)) => {
            status.push(("windows".to_string(), FeedStatus { ok: true, count: w.len(), error: String::new() }));
            events.extend(w.into_iter().filter(|e| e.end >= from && e.start <= to));
        }
        Some(Err(e)) => status.push(("windows".to_string(), FeedStatus { ok: false, count: 0, error: e })),
        None => {}
    }
    for f in feeds {
        match &f.text {
            Ok(t) => {
                let ev = expand_ics(t, from, to, f.id, off_min);
                status.push((f.id.to_string(), FeedStatus { ok: true, count: ev.len(), error: String::new() }));
                events.extend(ev);
            }
            Err(e) => status.push((f.id.to_string(), FeedStatus { ok: false, count: 0, error: e.clone() })),
        }
    }
    events.sort_by_key(|e| e.start); // Array.prototype.sort is stable, so is sort_by_key
    CalCache { events, status, last: now }
}

/// app.js `syncedOn(k)`: events overlapping the local day that starts at `day_start` (ms). A
/// zero-length event counts only when it starts on or after the day start.
pub fn events_on_day(events: &[CalEvent], day_start: i64) -> Vec<&CalEvent> {
    let d1 = day_start + DAY; // reference adds a flat 864e5, so a DST day is not special-cased
    events.iter().filter(|e| e.start < d1 && (e.end > day_start || (e.end == e.start && e.start >= day_start))).collect()
}

/// Local midnight (ms) of a calendar day (`new Date(y, mo - 1, d)`), for [`events_on_day`].
pub fn local_midnight(y: i64, month: i64, day: i64, off_min: i32) -> i64 {
    make_ms(y, month - 1, day, 0, 0, 0, off_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        make_ms(y, mo - 1, d, h, mi, 0, 0)
    }
    const WIDE: (i64, i64) = (0, 4_102_444_800_000); // 1970 .. 2100

    fn expand(text: &str, off: i32) -> Vec<CalEvent> {
        expand_ics(text, WIDE.0, WIDE.1, "f1", off)
    }

    #[test]
    fn calendar_arithmetic_roundtrip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(weekday(days_from_civil(2024, 1, 1)), 1); // Monday
        assert_eq!(last_sunday(2024, 3), 31);
        assert_eq!(last_sunday(2024, 10), 27);
        assert_eq!(last_sunday(2024, 12), 29);
        assert_eq!(nth_sunday(2024, 3, 2), 10);
        assert_eq!(make_ms(2024, 12, 1, 0, 0, 0, 0), utc(2025, 1, 1, 0, 0)); // month overflow
        assert_eq!(make_ms(2024, 0, 0, 0, 0, 0, 0), utc(2023, 12, 31, 0, 0)); // day 0
    }

    #[test]
    fn folded_lines_are_unfolded() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a1\r\nDTSTART:20240115T100000Z\r\nSUMMARY:Toplan\r\n tı ba\r\n\tşlığı\\, uzun\r\nLOCATION:Oda\\;1\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let ev = expand(ics, 180);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].title, "Toplantı başlığı, uzun");
        assert_eq!(ev[0].loc, "Oda;1");
        assert_eq!(ev[0].id, format!("a1@{}", utc(2024, 1, 15, 10, 0)));
        assert_eq!(ev[0].end, ev[0].start); // no DTEND/DURATION, timed -> zero length
        assert!(!ev[0].all_day);
    }

    #[test]
    fn the_call_of_an_event() {
        let ics = |extra: &str| format!("BEGIN:VEVENT\r\nUID:a1\r\nDTSTART:20240115T100000Z\r\nSUMMARY:x\r\n{extra}END:VEVENT\r\n");
        let loc = |extra: &str| parse_ics(&ics(extra), 0)[0].call.clone().unwrap_or_default();
        assert_eq!(loc("X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n"), "https://meet.google.com/abc-defg-hij");
        assert_eq!(loc("DESCRIPTION:Merhaba\\nhttps://us02web.zoom.us/j/12\r\n 34\\nGündem\r\n"), "https://us02web.zoom.us/j/1234");
        assert_eq!(loc("DESCRIPTION:https://example.com/a\r\n"), "");
    }

    #[test]
    fn all_day_event_default_length_and_local_midnight() {
        let ics = "BEGIN:VEVENT\nUID:d\nDTSTART;VALUE=DATE:20240305\nSUMMARY:Tatil\nEND:VEVENT\n";
        let ev = expand(ics, 180);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].all_day);
        assert_eq!(ev[0].start, utc(2024, 3, 4, 21, 0)); // 00:00 at +03:00
        assert_eq!(ev[0].end - ev[0].start, DAY);
        // plain 8-digit value, explicit DTEND (exclusive end date)
        let ics = "BEGIN:VEVENT\nDTSTART:20240305\nDTEND:20240307\nEND:VEVENT\n";
        let ev = expand(ics, 0);
        assert_eq!(ev[0].end - ev[0].start, 2 * DAY);
        assert_eq!(ev[0].title, "(Başlıksız)");
        assert!(ev[0].id.starts_with("undefined@"));
    }

    #[test]
    fn tzid_iana_windows_and_quoted_quirk() {
        let one = |line: &str, off| {
            let ics = format!("BEGIN:VEVENT\nUID:z\n{line}\nEND:VEVENT\n");
            parse_ics(&ics, off)[0].start.unwrap().t
        };
        // Berlin winter +01:00, summer +02:00
        assert_eq!(one("DTSTART;TZID=Europe/Berlin:20240115T100000", 0), utc(2024, 1, 15, 9, 0));
        assert_eq!(one("DTSTART;TZID=Europe/Berlin:20240715T100000", 0), utc(2024, 7, 15, 8, 0));
        // Outlook's Windows name, New York winter -05:00 / summer -04:00
        assert_eq!(one("DTSTART;TZID=Eastern Standard Time:20240115T100000", 0), utc(2024, 1, 15, 15, 0));
        assert_eq!(one("DTSTART;TZID=Eastern Standard Time:20240715T100000", 0), utc(2024, 7, 15, 14, 0));
        assert_eq!(one("DTSTART;TZID=Turkey Standard Time:20240715T100000", 0), utc(2024, 7, 15, 7, 0));
        // EU switch day: 2024-03-31 03:30 Berlin is already summer time (+02:00)
        assert_eq!(one("DTSTART;TZID=Europe/Berlin:20240331T033000", 0), utc(2024, 3, 31, 1, 30));
        // unknown zone -> local time (+03:00 here)
        assert_eq!(one("DTSTART;TZID=Mars/Olympus:20240115T100000", 180), utc(2024, 1, 15, 7, 0));
        // reference quirk: only the leading quote is stripped, so a quoted TZID is not a zone
        assert_eq!(one("DTSTART;TZID=\"Europe/Berlin\":20240115T100000", 180), utc(2024, 1, 15, 7, 0));
        // floating time = local, trailing Z = UTC
        assert_eq!(one("DTSTART:20240115T100000", 180), utc(2024, 1, 15, 7, 0));
        assert_eq!(one("DTSTART:20240115T100000Z", 180), utc(2024, 1, 15, 10, 0));
    }

    #[test]
    fn weekly_rrule_with_byday_count_and_exdate() {
        let ics = "BEGIN:VEVENT\nUID:w\nDTSTART:20240101T090000Z\nDTEND:20240101T100000Z\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6\nEXDATE:20240103T090000Z\nSUMMARY:Spor\nEND:VEVENT\n";
        let ev = expand(ics, 0);
        let starts: Vec<i64> = ev.iter().map(|e| e.start).collect();
        // COUNT=6 -> Jan 1, 3, 8, 10, 15, 17; Jan 3 is excluded by EXDATE but still counts.
        assert_eq!(
            starts,
            vec![utc(2024, 1, 1, 9, 0), utc(2024, 1, 8, 9, 0), utc(2024, 1, 10, 9, 0), utc(2024, 1, 15, 9, 0), utc(2024, 1, 17, 9, 0)]
        );
        assert!(ev.iter().all(|e| e.end - e.start == 3_600_000));
        // window clips: only occurrences ending after `from` and starting by `to`
        let (from, to) = (utc(2024, 1, 9, 0, 0), utc(2024, 1, 15, 9, 0));
        let ev = expand_ics(ics, from, to, "f1", 0);
        assert_eq!(ev.iter().map(|e| e.start).collect::<Vec<_>>(), vec![utc(2024, 1, 10, 9, 0), utc(2024, 1, 15, 9, 0)]);
    }

    #[test]
    fn monthly_yearly_daily_and_until_interval() {
        let rule = |r: &str, start: &str| {
            let ics = format!("BEGIN:VEVENT\nUID:m\nDTSTART:{start}\nRRULE:{r}\nEND:VEVENT\n");
            expand_ics(&ics, WIDE.0, WIDE.1, "s", 0).iter().map(|e| e.start).collect::<Vec<_>>()
        };
        // last Friday of the month, 3 times
        assert_eq!(
            rule("FREQ=MONTHLY;BYDAY=-1FR;COUNT=3", "20240126T080000Z"),
            vec![utc(2024, 1, 26, 8, 0), utc(2024, 2, 23, 8, 0), utc(2024, 3, 29, 8, 0)]
        );
        // second Tuesday
        assert_eq!(rule("FREQ=MONTHLY;BYDAY=2TU;COUNT=2", "20240109T080000Z")[1], utc(2024, 2, 13, 8, 0));
        // 31st skips short months
        assert_eq!(
            rule("FREQ=MONTHLY;COUNT=3", "20240131T120000Z"),
            vec![utc(2024, 1, 31, 12, 0), utc(2024, 3, 31, 12, 0), utc(2024, 5, 31, 12, 0)]
        );
        // yearly Feb 29 only on leap years
        assert_eq!(
            rule("FREQ=YEARLY;COUNT=2", "20240229T120000Z"),
            vec![utc(2024, 2, 29, 12, 0), utc(2028, 2, 29, 12, 0)]
        );
        // daily every 2 days until (UNTIL as date = midnight, so the Jan 5 09:00 slot is excluded)
        assert_eq!(
            rule("FREQ=DAILY;INTERVAL=2;UNTIL=20240105", "20240101T090000Z"),
            vec![utc(2024, 1, 1, 9, 0), utc(2024, 1, 3, 9, 0)]
        );
        // unknown FREQ -> just the first start
        assert_eq!(rule("FREQ=HOURLY", "20240101T090000Z"), vec![utc(2024, 1, 1, 9, 0)]);
    }

    #[test]
    fn cancelled_and_edited_instances() {
        let ics = "BEGIN:VEVENT\nUID:r\nDTSTART:20240101T090000Z\nRRULE:FREQ=DAILY;COUNT=3\nSUMMARY:Orijinal\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:r\nRECURRENCE-ID:20240102T090000Z\nDTSTART:20240102T110000Z\nSUMMARY:Taşındı\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:x\nDTSTART:20240101T090000Z\nSTATUS:cancelled\nEND:VEVENT\n";
        let ev = expand(ics, 0);
        let got: Vec<(&str, i64)> = ev.iter().map(|e| (e.title.as_str(), e.start)).collect();
        assert_eq!(
            got,
            vec![("Orijinal", utc(2024, 1, 1, 9, 0)), ("Orijinal", utc(2024, 1, 3, 9, 0)), ("Taşındı", utc(2024, 1, 2, 11, 0))]
        );
    }

    #[test]
    fn duration_parsing() {
        assert_eq!(ics_dur("PT1H30M"), 5_400_000);
        assert_eq!(ics_dur("P1DT2H"), DAY + 7_200_000);
        assert_eq!(ics_dur("P2W"), 14 * DAY);
        assert_eq!(ics_dur("-PT15M"), -900_000);
        assert_eq!(ics_dur("PT"), 0);
        assert_eq!(ics_dur("garbage"), 0);
        assert_eq!(ics_dur("P1H"), 0); // H needs the T
        let ics = "BEGIN:VEVENT\nDTSTART:20240101T090000Z\nDURATION:PT45M\nEND:VEVENT\n";
        let ev = expand(ics, 0);
        assert_eq!(ev[0].end - ev[0].start, 45 * 60_000);
    }

    #[test]
    fn malformed_input_is_skipped_not_fatal() {
        assert!(expand("", 0).is_empty());
        assert!(expand("not a calendar at all\n\u{0}\u{1}", 0).is_empty());
        // no END:VEVENT -> event never closed
        assert!(expand("BEGIN:VEVENT\nDTSTART:20240101T090000Z\n", 0).is_empty());
        // invalid / missing DTSTART -> dropped; the valid neighbour survives
        let ics = "BEGIN:VEVENT\nDTSTART:2024-01-01\nSUMMARY:kötü\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:başsız\nEND:VEVENT\n\
BEGIN:VEVENT\nDTSTART:20240101T090000Z\nSUMMARY:iyi\nBROKENLINE\n:novalue\nEND:VEVENT\n";
        let ev = expand(ics, 0);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].title, "iyi");
        // VALUE=DATE with a non-date value: the reference would throw, here the event is dropped
        assert!(expand("BEGIN:VEVENT\nDTSTART;VALUE=DATE:xx\nEND:VEVENT\n", 0).is_empty());
        // junk RRULE values do not hang or panic
        let ics = "BEGIN:VEVENT\nDTSTART:20240101T090000Z\nRRULE:FREQ=WEEKLY;INTERVAL=abc;BYDAY=\u{e9}\u{e9}\nEND:VEVENT\n";
        assert!(expand(ics, 0).is_empty());
        let ics = "BEGIN:VEVENT\nDTSTART:20240101T090000Z\nRRULE:garbage\nEND:VEVENT\n";
        assert_eq!(expand(ics, 0).len(), 1);
    }

    #[test]
    fn url_helpers_and_body_check() {
        assert_eq!(normalize_feed_url("  WebCal://cal.example/x.ics "), "https://cal.example/x.ics");
        assert_eq!(normalize_feed_url("https://a/b"), "https://a/b");
        assert!(is_local_path("C:\\a\\b.ics") && is_local_path("\\\\srv\\x") && !is_local_path("https://x"));
        assert!(is_feed_url("WEBCAL://x") && !is_feed_url("ftp://x"));
        assert!(check_ics_body("xx begin:vcalendar yy").is_ok());
        assert!(check_ics_body("<html>").is_err());
    }

    #[test]
    fn sync_all_merges_sorts_and_reports_status() {
        let now = utc(2024, 6, 1, 0, 0);
        let ics = "BEGIN:VEVENT\nUID:a\nDTSTART:20240620T090000Z\nSUMMARY:B\nEND:VEVENT\nBEGIN:VEVENT\nUID:b\nDTSTART:20240610T090000Z\nSUMMARY:A\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:c\nDTSTART:20230101T090000Z\nSUMMARY:eski\nEND:VEVENT\n";
        let win = vec![
            windows_event(utc(2024, 6, 15, 12, 0), "Win", 30, false, "", Some("Takvim")),
            windows_event(utc(2020, 1, 1, 0, 0), "çok eski", 30, false, "", None),
        ];
        let c = sync_all(
            Some(Ok(win)),
            &[FeedInput { id: "f1", text: Ok(ics) }, FeedInput { id: "f2", text: Err("HTTP 404".into()) }],
            now,
            0,
        );
        let titles: Vec<&str> = c.events.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["A", "Win", "B"]);
        assert_eq!(c.status[0], ("windows".into(), FeedStatus { ok: true, count: 2, error: String::new() }));
        assert_eq!(c.status[1].1.count, 2);
        assert_eq!(c.status[2].1, FeedStatus { ok: false, count: 0, error: "HTTP 404".into() });
        assert_eq!(c.last, now);
        assert_eq!(c.events[1].end - c.events[1].start, 30 * 60_000);
        assert_eq!(c.events[1].cal.as_deref(), Some("Takvim"));
    }

    #[test]
    fn day_grouping() {
        let mk = |s: i64, e: i64| CalEvent {
            id: String::new(),
            title: String::new(),
            start: s,
            end: e,
            all_day: false,
            loc: String::new(),
            src: String::new(),
            cal: None,
        };
        let d0 = local_midnight(2024, 3, 5, 180);
        let evs = vec![mk(d0 - 3_600_000, d0), mk(d0 - 3_600_000, d0 + 1), mk(d0, d0), mk(d0 + DAY, d0 + DAY), mk(d0 + 5, d0 + DAY + 5)];
        // ends exactly at midnight -> no; overlaps by 1 ms -> yes; zero-length at midnight -> yes;
        // starts on the next midnight -> no; starts inside -> yes
        assert_eq!(events_on_day(&evs, d0).len(), 3);
    }
}
