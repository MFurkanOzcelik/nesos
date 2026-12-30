//! Reminders: a link or a file that comes back on the island at a chosen time (not in Electron).
//!
//! Pure: the list as the state file keeps it, the times offered and typed, and how they read.
//! Times are UTC milliseconds; a [`Clock`] turns them into local days and minutes.

use serde_json::{Map, Value, json};

use crate::calendar::{civil_from_days, hhmm};
use crate::clips::lower_tr;
use crate::when;
use crate::{english, lang, say};

/// The state file's key.
pub const KEY: &str = "reminders";
const MIN_MS: i64 = 60_000;
const DAY_MIN: i64 = 1440;
/// The time of a day named without one ("cuma"), and of "Yarın".
pub const MORNING: i64 = 9 * 60;
const EVENING: i64 = 20 * 60;
/// "Hafta sonu".
const WEEKEND: i64 = 11 * 60;
/// Longer names and notes are cut (a page title can be anything).
const NAME_MAX: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    /// An http(s) address or a full file path; empty for one that only says something.
    pub target: String,
    pub name: String,
    pub note: String,
    pub at: i64,
}

pub fn is_link(target: &str) -> bool {
    let t = target.get(..8).unwrap_or(target).to_ascii_lowercase();
    t.starts_with("http://") || t.starts_with("https://")
}

/// Something a reminder can open: a link, or a full path (`C:\…`, `\\server\…`).
pub fn is_target(s: &str) -> bool {
    let b = s.as_bytes();
    let path = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    !s.contains(['\n', '\r', '\0']) && (is_link(s) && s.len() > 8 || path || s.starts_with(r"\\") && s.len() > 4)
}

/// What was pasted as a target: quotes ("Yol olarak kopyala") and spaces around it go, and a bare
/// "www.…" gets its scheme.
pub fn target_of(text: &str) -> Option<String> {
    let t = text.trim().trim_matches('"').trim();
    let t = if t.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) { format!("https://{t}") } else { t.into() };
    is_target(&t).then_some(t)
}

/// A link's site without "www.", a file's folder.
pub fn place(target: &str) -> String {
    if !is_link(target) {
        return crate::shelf::folder_of(target).to_string();
    }
    let rest = target.split_once("://").map_or(target, |x| x.1);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // No user name in the address: "https://banka.com@evil.example" is not banka.com.
    let host = host.rsplit('@').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// The name shown: what the drag called it, else the site and path, or the file's name.
pub fn name_of(target: &str, title: &str) -> String {
    let t = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = if !t.is_empty() && !is_link(&t) {
        t
    } else if is_link(target) {
        let rest = target.split_once("://").map_or("", |x| x.1);
        let path = rest.split(['?', '#']).next().unwrap_or("").split_once('/').map_or("", |x| x.1);
        match path.trim_end_matches('/').rsplit('/').next().unwrap_or("") {
            "" => place(target),
            last => format!("{} · {last}", place(target)),
        }
    } else {
        crate::shelf::file_name(target).to_string()
    };
    n.chars().take(NAME_MAX).collect()
}

pub fn from_state(extra: &Map<String, Value>) -> Vec<Item> {
    let Some(Value::Array(a)) = extra.get(KEY) else { return Vec::new() };
    let mut out: Vec<Item> = a
        .iter()
        .filter_map(|v| {
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
            // Opened later without asking, so nothing but a link or a path gets in.
            let target = Some(s("target")).filter(|t| t.is_empty() || is_target(t))?;
            let name = name_of(target, s("name"));
            if name.is_empty() {
                return None;
            }
            Some(Item {
                id: v.get("id")?.as_i64()?,
                target: target.into(),
                name,
                note: s("note").into(),
                at: v.get("at")?.as_i64()?,
            })
        })
        .collect();
    sort(&mut out);
    out
}

pub fn to_value(list: &[Item]) -> Value {
    list.iter()
        .map(|i| json!({ "id": i.id, "target": i.target, "name": i.name, "note": i.note, "at": i.at }))
        .collect()
}

pub fn sort(list: &mut [Item]) {
    list.sort_by_key(|i| (i.at, i.id));
}

/// How many (of a sorted list, from the front) are due, and when the next one is.
pub fn due(list: &[Item], now: i64) -> (usize, Option<i64>) {
    let n = list.iter().take_while(|i| i.at <= now).count();
    (n, list.get(n).map(|i| i.at))
}

/// Now, and the local offset from UTC in minutes.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now: i64,
    pub off: i64,
}

impl Clock {
    /// Local day number and minutes since its midnight.
    pub fn split(self, ms: i64) -> (i64, i64) {
        let m = ms.div_euclid(MIN_MS) + self.off;
        (m.div_euclid(DAY_MIN), m.rem_euclid(DAY_MIN))
    }

    pub fn at(self, day: i64, min: i64) -> i64 {
        (day * DAY_MIN + min - self.off) * MIN_MS
    }

    pub fn today(self) -> i64 {
        self.split(self.now).0
    }
}

/// The offered times: what the button says, and when that is.
pub fn presets(c: Clock) -> [(&'static str, i64); 4] {
    let (d, m) = c.split(c.now);
    // 0 = Monday (1970-01-01 was a Thursday)
    let wd = (d + 3).rem_euclid(7);
    let sat = d + (5 - wd).rem_euclid(7);
    let sat = if c.at(sat, WEEKEND) <= c.now { sat + 7 } else { sat };
    let evening = if m < EVENING - 15 { (say!("Bu akşam", "This evening"), c.at(d, EVENING)) } else { (say!("Yarın akşam", "Tomorrow evening"), c.at(d + 1, EVENING)) };
    [
        (say!("1 saat sonra", "In 1 hour"), c.now + 60 * MIN_MS),
        evening,
        (say!("Yarın sabah", "Tomorrow morning"), c.at(d + 1, MORNING)),
        // on a Saturday morning or a Sunday it is not this one
        (if wd >= 5 { say!("Cumartesi", "Saturday") } else { say!("Hafta sonu", "Weekend") }, c.at(sat, WEEKEND)),
    ]
}

/// "Ertele": the same three everywhere.
pub fn snooze(c: Clock, i: usize) -> i64 {
    match i {
        0 => c.now + 10 * MIN_MS,
        1 => c.now + 60 * MIN_MS,
        _ => c.at(c.today() + 1, MORNING),
    }
}

/// A time typed as plain Turkish: "cuma 18:30", "20 dk", "yarın akşam", "15 ocak". `None` when
/// some of it is not understood or it is over already.
pub fn typed(text: &str, c: Clock) -> Option<i64> {
    let words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    let mut keys: Vec<String> = words.iter().map(|w| lower_tr(w)).collect();
    if lang::english() {
        keys = english::read(&words.iter().map(String::as_str).collect::<Vec<_>>(), |w| w.to_lowercase().replace('’', "'")).1;
    }
    let last = keys.last()?.clone();
    let (today, now_min) = c.split(c.now);
    if matches!(last.as_str(), "dk" | "dakika" | "dakka" | "saat") {
        keys.push("sonra".into());
    }
    if keys == ["hafta", "sonu"] || keys == ["haftasonu"] || matches!(&keys[..], [.., w] if w == "weekend" && keys.len() <= 3 && keys[0] != "next") {
        return Some(presets(c)[3].1);
    }
    // A part of the day stands for an hour of it.
    if let Some(h) = match last.as_str() {
        "sabah" => Some("9"),
        "öğlen" | "öğle" | "oglen" | "ogle" => Some("12"),
        "akşam" | "aksam" => Some("8"),
        "gece" => Some("11"),
        "ikindi" => Some("3"),
        _ => None,
    } {
        keys.push(h.into());
    }
    // "bu akşam" is today, which is what no day means.
    let this = keys[0] == "bu" && matches!(keys.get(1).map(String::as_str), Some("akşam" | "aksam" | "gece" | "sabah"));
    if this {
        keys.remove(0);
    }
    let said_today = this || keys.iter().any(|k| k == "bugün" || k == "bugun");
    // The calendar's reader wants a title; everything was understood when only ours is left.
    const TITLE: &str = "\u{1}";
    let e = when::parse(&format!("{} {TITLE}", keys.join(" ")), today, today, now_min).filter(|e| e.text == TITLE)?;
    let min = hhmm(&e.t);
    // Nothing but the title was there to read: no day and no time.
    let at = c.at(e.day, min.unwrap_or(MORNING));
    if at > c.now {
        Some(at)
    } else if e.day == today && min.is_some() && !said_today {
        // "8:00" in the afternoon is tomorrow's.
        Some(c.at(today + 1, min?))
    } else {
        None
    }
}

/// "Bugün", "Yarın", "Cumartesi" within the week, else "15 Ocak" (with the year if another).
pub fn day_name(at: i64, c: Clock) -> String {
    let (d, today) = (c.split(at).0, c.today());
    match d - today {
        -1 => say!("Dün", "Yesterday").into(),
        0 => say!("Bugün", "Today").into(),
        1 => say!("Yarın", "Tomorrow").into(),
        2..=6 => lang::weekday((d + 4).rem_euclid(7) as usize).into(),
        _ => {
            let (y, m, day) = civil_from_days(d);
            let month = lang::month(m as usize);
            if y == civil_from_days(today).0 { format!("{day} {month}") } else { format!("{day} {month} {y}") }
        }
    }
}

pub fn time_name(at: i64, c: Clock) -> String {
    let m = c.split(at).1;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// "Yarın 09:00".
pub fn when_name(at: i64, c: Clock) -> String {
    format!("{} {}", day_name(at, c), time_name(at, c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Day(String),
    /// Index into the list; `true`: due, waiting for an answer.
    Item(usize, bool),
}

/// The page's rows: what is due on top, then day by day.
pub fn rows(list: &[Item], c: Clock) -> Vec<Row> {
    let mut out = Vec::new();
    let mut last = String::new();
    for (i, it) in list.iter().enumerate() {
        let late = it.at <= c.now;
        let day = if late { say!("Bekleyen", "Waiting").to_string() } else { day_name(it.at, c) };
        if day != last {
            out.push(Row::Day(day.clone()));
            last = day;
        }
        out.push(Row::Item(i, late));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::days_from_civil;

    /// Monday 28 December 2026, 16:42, UTC+3.
    fn clock() -> Clock {
        at_time(16, 42)
    }
    fn at_time(h: i64, m: i64) -> Clock {
        let c = Clock { now: 0, off: 180 };
        Clock { now: c.at(days_from_civil(2026, 12, 28), h * 60 + m), off: 180 }
    }
    fn item(id: i64, at: i64) -> Item {
        Item { id, target: "https://a.example/x".into(), name: "x".into(), note: String::new(), at }
    }

    #[test]
    fn typed_times() {
        let c = clock();
        let t = |s: &str| typed(s, c).map(|at| when_name(at, c));
        for (s, want) in [
            ("cuma 18:30", "Cuma 18:30"),
            ("20 dk", "Bugün 17:02"),
            ("2 saat sonra", "Bugün 18:42"),
            ("yarım saat", "Bugün 17:12"),
            ("yarın", "Yarın 09:00"),
            ("Yarın akşam", "Yarın 20:00"),
            ("bu akşam", "Bugün 20:00"),
            ("akşam 9", "Bugün 21:00"),
            ("20:30", "Bugün 20:30"),
            ("20.30", "Bugün 20:30"),
            // over for today
            ("08:00", "Yarın 08:00"),
            ("15 ocak 10:00", "15 Ocak 2027 10:00"),
            ("hafta sonu", "Cumartesi 11:00"),
        ] {
            assert_eq!(t(s).as_deref(), Some(want), "{s}");
        }
        for s in ["", "bir ara", "cuma belki", "bugün 08:00", "bu sabah", "28.12.2020", "25:00"] {
            assert_eq!(t(s), None, "{s}");
        }
    }

    #[test]
    fn typed_in_english() {
        let c = clock();
        let t = |s: &str| lang::in_english(|| typed(s, c).map(|at| when_name(at, c)));
        for (s, want) in [
            ("friday 6:30 pm", "Friday 18:30"),
            ("20 min", "Today 17:02"),
            ("in 2 hours", "Today 18:42"),
            ("half an hour", "Today 17:12"),
            ("tomorrow", "Tomorrow 09:00"),
            ("Tomorrow evening", "Tomorrow 20:00"),
            ("tomorrow afternoon", "Tomorrow 15:00"),
            ("tonight", "Today 20:00"),
            ("this evening", "Today 20:00"),
            ("at 9 tomorrow morning", "Tomorrow 09:00"),
            ("8:30pm", "Today 20:30"),
            ("8 am", "Tomorrow 08:00"),
            ("Jan 15 at 10 am", "15 January 2027 10:00"),
            ("this weekend", "Saturday 11:00"),
            // Turkish goes on working
            ("cuma 18:30", "Friday 18:30"),
            ("yarın akşam", "Tomorrow 20:00"),
        ] {
            assert_eq!(t(s).as_deref(), Some(want), "{s}");
        }
        for s in ["", "some day", "friday maybe", "today 8 am", "next weekend"] {
            assert_eq!(t(s), None, "{s}");
        }
    }

    #[test]
    fn offered_times() {
        let names = |c: Clock| presets(c).map(|(n, at)| format!("{n} = {}", when_name(at, c)));
        assert_eq!(
            names(clock()),
            [
                "1 saat sonra = Bugün 17:42",
                "Bu akşam = Bugün 20:00",
                "Yarın sabah = Yarın 09:00",
                "Hafta sonu = Cumartesi 11:00"
            ]
        );
        assert_eq!(names(at_time(21, 0))[1], "Yarın akşam = Yarın 20:00");
        // every one of them is ahead, at any hour of the week
        for h in 0..7 * 24 {
            let c = Clock { now: clock().now + h * 3_600_000, off: 180 };
            assert!(presets(c).iter().all(|p| p.1 > c.now), "{h}");
        }
    }

    #[test]
    fn due_and_next() {
        let l = [item(1, 10), item(2, 20), item(3, 30)];
        assert_eq!(due(&l, 5), (0, Some(10)));
        assert_eq!(due(&l, 20), (2, Some(30)));
        assert_eq!(due(&l, 99), (3, None));
        let c = clock();
        assert_eq!(when_name(snooze(c, 0), c), "Bugün 16:52");
        assert_eq!(when_name(snooze(c, 2), c), "Yarın 09:00");
    }

    #[test]
    fn page_by_day() {
        let c = clock();
        let h = 3_600_000;
        let l = [item(1, c.now - 30 * h), item(2, c.now), item(3, c.now + h), item(4, c.now + 24 * h), item(5, c.now + 25 * h)];
        let day = |s: &str| Row::Day(s.into());
        assert_eq!(
            rows(&l, c),
            [
                day("Bekleyen"), Row::Item(0, true), Row::Item(1, true),
                day("Bugün"), Row::Item(2, false),
                day("Yarın"), Row::Item(3, false), Row::Item(4, false)
            ]
        );
    }

    #[test]
    fn targets_and_names() {
        assert_eq!(target_of(" www.ornek.com/a "), Some("https://www.ornek.com/a".into()));
        assert_eq!(target_of("\"C:\\a b\\c.pdf\""), Some("C:\\a b\\c.pdf".into()));
        for bad in ["javascript:alert(1)", "süt al", "https://", "file:///c:/x", "C:", "https://a.b\nc"] {
            assert_eq!(target_of(bad), None, "{bad}");
        }
        assert_eq!(place("https://www.ornek.com/a?b"), "ornek.com");
        assert_eq!(place("https://banka.com@kotu.example/x"), "kotu.example");
        assert_eq!(name_of("https://ornek.com/yazi/rust?x=1", ""), "ornek.com · rust");
        assert_eq!(name_of("https://ornek.com/", "https://ornek.com/"), "ornek.com");
        assert_eq!(name_of("https://ornek.com/", " Rust \n rehberi "), "Rust rehberi");
        assert_eq!(name_of("C:\\a\\fatura.pdf", ""), "fatura.pdf");
    }

    #[test]
    fn state_round_trip() {
        let mut a = item(1, 20);
        a.note = "öde".into();
        let l = vec![item(2, 10), a];
        let v = json!({ KEY: to_value(&l) });
        assert_eq!(from_state(v.as_object().unwrap()), l);
        let bad = json!({ KEY: [{"id": 1, "target": "calc.exe", "at": 5}, {"id": 2, "target": "https://a.example/"}, {"id": 3, "target": "", "at": 5}, 7] });
        assert_eq!(from_state(bad.as_object().unwrap()), []);
        // From the command bar: only words.
        let words = json!({ KEY: [{"id": 4, "target": "", "name": "Annemi ara", "at": 5}] });
        assert_eq!(from_state(words.as_object().unwrap())[0].name, "Annemi ara");
    }
}
