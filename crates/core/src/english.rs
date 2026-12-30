//! Days, times and lengths of time typed in English ("tomorrow 3 pm", "in half an hour", "Jan
//! 15"), said again with the words the readers know (`when`, `remind`, the command bar). Those stay
//! the only place that decides what a line means, and Turkish keeps working in both languages.

use crate::lang;

const WEEKDAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
/// "sat" and "sun" are words of their own: only after "on", "next" or "this".
const SHORT: [(&str, usize); 10] = [
    ("mon", 0), ("tue", 1), ("tues", 1), ("wed", 2), ("thu", 3), ("thur", 3), ("thurs", 3), ("fri", 4), ("sat", 5), ("sun", 6),
];
const MONTHS: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december",
];
/// The same in the reader's words.
const DAYS_TR: [&str; 7] = ["pazartesi", "sali", "carsamba", "persembe", "cuma", "cumartesi", "pazar"];
const MONTHS_TR: [&str; 12] = [
    "ocak", "subat", "mart", "nisan", "mayis", "haziran", "temmuz", "agustos", "eylul", "ekim", "kasim", "aralik",
];
const NUMBERS: [&str; 12] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
const TENS: [(&str, u32); 6] = [("fifteen", 15), ("twenty", 20), ("thirty", 30), ("forty", 40), ("fifty", 50), ("sixty", 60)];

/// How many words were read, and what they say.
type Said = (usize, Vec<String>);

/// The words and what each of them says, one to one. A phrase stands in its first word, followed by
/// empty ones: [`join`] what is left of them. `fold` makes a word comparable.
pub fn read(words: &[&str], fold: impl Fn(&str) -> String) -> (Vec<String>, Vec<String>) {
    let k: Vec<String> = words.iter().map(|w| fold(w)).collect();
    let k: Vec<&str> = k.iter().map(String::as_str).collect();
    let (mut out, mut keys) = (Vec::with_capacity(k.len()), Vec::<String>::with_capacity(k.len()));
    let (mut i, mut after_day) = (0, false);
    while i < k.len() {
        let w = &k[i..];
        let morning = keys.last().is_some_and(|k| k == "sabah");
        let said_day = day(w);
        let part = part(w[0]).filter(|_| after_day);
        let (n, said) = said_day
            .clone()
            .or_else(|| part.map(|p| (1, vec![p.into()])))
            .or_else(|| length(w))
            .or_else(|| time(w, morning))
            .unwrap_or_else(|| (1, vec![w[0].into()]));
        after_day = said_day.is_some();
        out.push(words[i..i + n].join(" "));
        out.resize(out.len() + said.len() - 1, String::new());
        keys.extend(said);
        i += n;
    }
    (out, keys)
}

/// What is left of [`read`]'s words as a text.
pub fn join<S: AsRef<str>>(words: &[S]) -> String {
    words.iter().map(AsRef::as_ref).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn at<'a>(w: &[&'a str], i: usize) -> &'a str {
    w.get(i).copied().unwrap_or("")
}

fn said(n: usize, keys: &[&str]) -> Option<Said> {
    Some((n, keys.iter().map(|k| k.to_string()).collect()))
}

/// A part of the day, for after a day ("tomorrow evening").
fn part(w: &str) -> Option<&'static str> {
    Some(match w {
        "morning" => "sabah",
        "afternoon" => "ikindi",
        "evening" | "night" => "aksam",
        _ => return None,
    })
}

fn weekday(w: &str, sure: bool) -> Option<&'static str> {
    let i = WEEKDAYS.iter().position(|d| *d == w).or_else(|| {
        let w = w.trim_end_matches('.');
        SHORT.iter().find(|s| s.0 == w && (sure || s.1 < 5)).map(|s| s.1)
    })?;
    Some(DAYS_TR[i])
}

fn month(w: &str) -> Option<&'static str> {
    let w = w.trim_end_matches('.');
    let i = MONTHS.iter().position(|m| *m == w || w.len() == 3 && m.starts_with(w) || w == "sept" && *m == "september")?;
    Some(MONTHS_TR[i])
}

/// "15", "15th"
fn day_of_month(w: &str) -> Option<u32> {
    let n = ["st", "nd", "rd", "th"].iter().find_map(|e| w.strip_suffix(e)).unwrap_or(w);
    digits(n).filter(|n| (1..=31).contains(n))
}

/// One or two digits and nothing else.
fn digits(w: &str) -> Option<u32> {
    ((1..=2).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.parse().ok()).flatten()
}

fn day(w: &[&str]) -> Option<Said> {
    if at(w, 0) == "for" {
        return day(&w[1..]).map(|(n, k)| (n + 1, k));
    }
    let the = (at(w, 0) == "the") as usize;
    if (at(w, the), at(w, the + 1), at(w, the + 2)) == ("day", "after", "tomorrow") {
        return said(the + 3, &["yarindan", "sonra"]);
    }
    match (at(w, 0), at(w, 1)) {
        ("today", _) => return said(1, &["bugun"]),
        ("tomorrow" | "tomorow" | "tommorow" | "tommorrow" | "tmrw" | "tmr", _) => return said(1, &["yarin"]),
        ("tonight", _) => return said(1, &["bugun", "aksam"]),
        ("this", "morning") => return said(2, &["bugun", "sabah"]),
        ("this", "afternoon") => return said(2, &["bugun", "ikindi"]),
        ("this", "evening") => return said(2, &["bugun", "aksam"]),
        ("next", "week") => {
            let on = (at(w, 2) == "on") as usize;
            return match weekday(at(w, 2 + on), true) {
                Some(d) => said(3 + on, &["gelecek", "hafta", d]),
                None => said(2, &["haftaya"]),
            };
        }
        _ => {}
    }
    let on = (at(w, 0) == "on") as usize;
    let which = match at(w, on) {
        "next" => Some("gelecek"),
        "this" => Some("bu"),
        _ => None,
    };
    let i = on + which.is_some() as usize;
    if let Some(d) = weekday(at(w, i), i > 0) {
        if which.is_none() && (at(w, i + 1), at(w, i + 2)) == ("next", "week") {
            return said(i + 3, &["gelecek", "hafta", d]);
        }
        return match which {
            Some(s) => said(i + 1, &[s, d]),
            None => said(i + 1, &[d]),
        };
    }
    date(w.get(on..)?).map(|(n, k)| (n + on, k))
}

/// "January 15", "15 Jan 2027", "the 15th of January", "1/15" (the month first where people write
/// it that way), "2027-01-15".
fn date(w: &[&str]) -> Option<Said> {
    let the = (at(w, 0) == "the") as usize;
    let of = (at(w, the + 1) == "of") as usize;
    let (n, d, m) = match (month(at(w, 0)), day_of_month(at(w, 1))) {
        (Some(m), Some(d)) => (2, d, m),
        _ => match (day_of_month(at(w, the)), month(at(w, the + 1 + of))) {
            (Some(d), Some(m)) => (the + of + 2, d, m),
            _ => return numeric(at(w, 0)),
        },
    };
    let year = at(w, n);
    if year.len() == 4 && year.starts_with("20") && year.bytes().all(|b| b.is_ascii_digit()) {
        return said(n + 1, &[&d.to_string(), m, year]);
    }
    said(n, &[&d.to_string(), m])
}

fn numeric(w: &str) -> Option<Said> {
    let iso: Vec<&str> = w.split('-').collect();
    let named = |d: u32, m: u32, y: &[&str]| {
        let mut k = vec![d.to_string(), MONTHS_TR.get(m.checked_sub(1)? as usize)?.to_string()];
        k.extend(y.iter().map(|y| y.to_string()));
        Some((1, k))
    };
    if let [y, m, d] = iso[..]
        && y.len() == 4
        && y.starts_with("20")
    {
        return named(digits(d)?, digits(m)?, &[y]);
    }
    let p: Vec<&str> = w.split('/').collect();
    let (a, b) = (digits(p[0])?, digits(p.get(1)?)?);
    let (d, m) = if b > 12 || a <= 12 && lang::home_money() == "USD" { (b, a) } else { (a, b) };
    match p[2..] {
        [] => named(d, m, &[]),
        [y] if y.len() == 4 => named(d, m, &[y]),
        _ => None,
    }
}

/// "in 20 minutes", "10 min", "1h30m", "half an hour", "2 hours from now", "for 10 minutes".
fn length(w: &[&str]) -> Option<Said> {
    let lead = matches!(w[0], "in" | "for" | "within") as usize;
    let (mut n, mut keys, mut loose) = (lead, Vec::new(), false);
    loop {
        let and = (n > lead && at(w, n) == "and") as usize;
        let Some((k, said, a)) = amount(&w[(n + and).min(w.len())..]) else { break };
        n += and + k;
        keys.extend(said);
        loose |= a;
    }
    if n == lead {
        return None;
    }
    let long = keys.iter().any(|k| k == "gun" || k == "hafta");
    if at(w, n) == "later" || (at(w, n), at(w, n + 1)) == ("from", "now") {
        n += if at(w, n) == "later" { 1 } else { 2 };
        keys.push("sonra".into());
    } else if at(w, n) == "before" {
        n += 1;
        keys.push("once".into());
    } else if lead == 1 && w[0] != "for" {
        keys.push("sonra".into());
    } else if long || loose && lead == 0 {
        // "a minute of silence", "3 days in Rome"
        return None;
    } else if lead == 1 {
        keys.push("boyunca".into());
    }
    Some((n, keys))
}

/// One number with its unit; `true`: it is only "a" or "an".
fn amount(w: &[&str]) -> Option<(usize, Vec<String>, bool)> {
    let a = matches!(at(w, 0), "a" | "an") as usize;
    let done = |n: usize, k: &[&str], loose| Some((n, k.iter().map(|k| k.to_string()).collect(), loose));
    let unit = |s: &str| {
        Some(match s {
            "hour" | "hours" | "hr" | "hrs" => "saat",
            "minute" | "minutes" | "min" | "mins" => "dakika",
            "second" | "seconds" | "sec" | "secs" => "saniye",
            "day" | "days" => "gun",
            "week" | "weeks" => "hafta",
            _ => return None,
        })
    };
    if at(w, a) == "half" {
        let an = matches!(at(w, a + 1), "a" | "an") as usize;
        return (unit(at(w, a + an + 1)) == Some("saat")).then(|| done(a + an + 2, &["yarim", "saat"], false)).flatten();
    }
    if (at(w, a), at(w, a + 1), at(w, a + 2), at(w, a + 3)) == ("quarter", "of", "an", "hour") {
        return done(a + 4, &["15", "dakika"], false);
    }
    // "10min", "1h30m", "10-minute"
    let first = at(w, 0);
    if let Some(end) = first.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ','))).filter(|e| *e > 0) {
        let (mut keys, mut rest) = (Vec::new(), first);
        while !rest.is_empty() {
            let n = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',')))?;
            let u = rest[n..].find(|c: char| c.is_ascii_digit()).map_or(rest.len(), |u| n + u);
            let name = match rest[n..u].trim_start_matches('-') {
                "h" => "saat",
                "m" => "dakika",
                "s" => "saniye",
                u => unit(u)?,
            };
            keys.extend([rest[..n].to_string(), name.to_string()]);
            rest = &rest[u..];
        }
        return Some((1, keys, false)).filter(|_| end > 0);
    }
    let (n, num) = if a == 1 {
        (1, "1".to_string())
    } else {
        number(w)?
    };
    if at(w, n) == "and" && at(w, n + 1) == "a" && at(w, n + 2) == "half" {
        return done(n + 4, &[&num, "bucuk", unit(at(w, n + 3))?], false);
    }
    let u = unit(at(w, n))?;
    if at(w, n + 1) == "and" && at(w, n + 2) == "a" && at(w, n + 3) == "half" {
        return done(n + 4, &[&num, "bucuk", u], false);
    }
    done(n + 1, &[&num, u], a == 1)
}

/// "10", "1.5", "ten", "twenty five", "a couple of" is left out.
fn number(w: &[&str]) -> Option<(usize, String)> {
    let first = at(w, 0);
    if first.starts_with(|c: char| c.is_ascii_digit()) && first.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',')) {
        return Some((1, first.into()));
    }
    let ones = |s: &str| NUMBERS.iter().position(|n| *n == s).map(|i| i as u32 + 1);
    if let Some(n) = ones(first) {
        return Some((1, n.to_string()));
    }
    let (ten, one) = first.split_once('-').map_or((first, None), |(t, o)| (t, Some(o)));
    let t = TENS.iter().find(|t| t.0 == ten)?.1;
    match one {
        Some(o) => Some((1, (t + ones(o)?).to_string())),
        None => match ones(at(w, 1)).filter(|o| *o < 10 && t > 15) {
            Some(o) => Some((2, (t + o).to_string())),
            None => Some((1, t.to_string())),
        },
    }
}

/// "3 pm", "at 3", "3:30", "noon", "half past 3", "at 7 tomorrow evening", "3-5 pm". `morning`: it
/// was said that it is one.
fn time(w: &[&str], morning: bool) -> Option<Said> {
    let lead = matches!(w[0], "at" | "@" | "by" | "from" | "for" | "around" | "until" | "till") as usize;
    let w_at = matches!(w[0], "at" | "@");
    let r = w.get(lead..).filter(|r| !r.is_empty())?;
    let glued = r[0].strip_prefix('@').filter(|r| !r.is_empty());
    if matches!(r[0], "noon" | "midday") {
        return said(lead + 1, &["12:00"]);
    }
    if let Some(k) = until(r) {
        return Some((lead + k.0, k.1));
    }
    if at(r, 1) == "past" || at(r, 1) == "to" {
        let m = match r[0] {
            "half" if r[1] == "past" => Some(30),
            "quarter" => Some(15),
            _ => None,
        };
        if let Some(m) = m {
            let h = NUMBERS.iter().position(|n| *n == at(r, 2)).map(|i| i as u32 + 1).or_else(|| digits(at(r, 2)))?;
            let (k, pm) = meridiem(at(r, 3)).map_or((3, None), |p| (4, Some(p)));
            let (h, m) = if r[1] == "to" { (if h == 1 { 12 } else { h - 1 }, 60 - m) } else { (h, m) };
            return said(lead + k, &[&text(hour(h, pm, morning)?, m)]);
        }
    }
    let c = clock(glued.unwrap_or(r[0]))?;
    let mut n = 1;
    let mut pm = c.pm;
    if pm.is_none()
        && let Some(p) = meridiem(at(r, n))
    {
        (n, pm) = (n + 1, Some(p));
    }
    let oclock = matches!(at(r, n), "o'clock" | "oclock");
    n += oclock as usize;
    // "8 in the evening", "at 8 tomorrow evening"
    let mut keys = Vec::new();
    if pm.is_none() {
        let of_day = |w: &[&str]| match (at(w, 0), at(w, 1), at(w, 2)) {
            ("in", "the", p) => part(p).map(|p| (3, p)),
            ("at", "night", _) => Some((2, "aksam")),
            _ => None,
        };
        let far = |p: &str| p != "sabah";
        let sure = w_at || c.m.is_some() || oclock || glued.is_some();
        if let Some((k, p)) = of_day(&r[n..]) {
            (n, pm) = (n + k, Some(far(p)));
        } else if sure && at(r, n) == "tonight" {
            (n, pm) = (n + 1, Some(true));
            keys.push("bugun".to_string());
        } else if sure
            && let Some((k, d)) = day(&r[n..])
            && let Some(p) = part(at(r, n + k))
        {
            (n, pm) = (n + k + 1, Some(far(p)));
            keys = d;
        }
    }
    if pm.is_some() || oclock {
        if c.h > 12 && pm.is_some() && c.m.is_none() {
            return None;
        }
        keys.push(text(hour(c.h, pm, morning)?, c.m.unwrap_or(0)));
    } else if let Some(m) = c.m {
        // "3:30" is hardly ever at night; "03:30" says what it says.
        keys.push(text(if c.short { hour(c.h, None, morning)? } else { c.h }, m));
    } else if w_at || glued.is_some() {
        keys.extend(["saat".into(), c.h.to_string()]);
    } else {
        return None;
    }
    Some((lead + n, keys))
}

struct Clock {
    h: u32,
    m: Option<u32>,
    pm: Option<bool>,
    /// The hour is one digit.
    short: bool,
}

fn meridiem(w: &str) -> Option<bool> {
    match w {
        "am" | "a.m." | "a.m" => Some(false),
        "pm" | "p.m." | "p.m" => Some(true),
        _ => None,
    }
}

/// "3", "3pm", "3:30", "3.30pm"
fn clock(w: &str) -> Option<Clock> {
    let end = w.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(w.len());
    let pm = if end < w.len() { Some(meridiem(&w[end..])?) } else { None };
    let (h, m) = match w[..end].split_once(':').or_else(|| w[..end].split_once('.').filter(|_| pm.is_some())) {
        Some((h, m)) => (h, Some(digits(m).filter(|n| m.len() == 2 && *n < 60)?)),
        None => (&w[..end], None),
    };
    let short = h.len() == 1;
    let h = digits(h).filter(|h| *h < 24)?;
    Some(Clock { h, m, pm, short })
}

/// The hour of 24. Without "am" or "pm" the small ones are in the afternoon.
fn hour(h: u32, pm: Option<bool>, morning: bool) -> Option<u32> {
    match pm {
        Some(_) if h > 12 => Some(h),
        Some(_) if h == 0 => None,
        Some(false) => Some(h % 12),
        Some(true) => Some(h % 12 + 12),
        None => Some(if !morning && (1..=6).contains(&h) { h + 12 } else { h }),
    }
}

fn text(h: u32, m: u32) -> String {
    format!("{h:02}:{m:02}")
}

/// "3-5pm", "3:30 to 5 pm", "14:00 - 15:30". One of the two has to look like a time.
fn until(w: &[&str]) -> Option<Said> {
    let dash = |c: char| matches!(c, '-' | '–' | '—');
    let (mut n, a, b) = match w[0].split_once(dash) {
        Some((a, b)) => (1, a, b),
        None => {
            let own = meridiem(at(w, 1)).is_some() as usize;
            let mid = at(w, 1 + own);
            if !(matches!(mid, "to" | "until" | "till") || mid.chars().count() == 1 && mid.chars().all(dash)) {
                return None;
            }
            (3 + own, w[0], at(w, 2 + own))
        }
    };
    let (mut a, mut b) = (clock(a)?, clock(b)?);
    if a.pm.is_none() {
        a.pm = meridiem(at(w, 1)).filter(|_| n > 1);
    }
    if b.pm.is_none()
        && let Some(p) = meridiem(at(w, n))
    {
        (n, b.pm) = (n + 1, Some(p));
    }
    if [&a, &b].iter().all(|c| c.pm.is_none() && c.m.is_none()) {
        return None;
    }
    let to = if b.short || b.pm.is_some() { hour(b.h, b.pm, false)? } else { b.h };
    // "9-11 am", "11-1 pm": the start is the nearest one before the end.
    let from = match a.pm {
        Some(_) => hour(a.h, a.pm, false)?,
        None if b.pm.is_some() && a.h <= 12 => {
            let late = a.h % 12 + 12;
            if to > late || to == late && b.m > a.m { late } else { a.h % 12 }
        }
        None if a.short => hour(a.h, None, false)?,
        None => a.h,
    };
    Some((n, vec![format!("{}-{}", text(from, a.m.unwrap_or(0)), text(to, b.m.unwrap_or(0)))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys of a line, and that its words come back whole.
    fn keys(line: &str) -> String {
        let words: Vec<&str> = line.split(' ').collect();
        let (w, k) = lang::in_english(|| read(&words, |w| w.to_lowercase().trim_end_matches(',').into()));
        assert_eq!(join(&w), line);
        assert_eq!(w.len(), k.len());
        k.join(" ")
    }

    #[test]
    fn days() {
        for (line, want) in [
            ("tomorrow dentist", "yarin dentist"),
            ("the day after tomorrow", "yarindan sonra"),
            ("on Friday", "cuma"),
            ("next friday", "gelecek cuma"),
            ("friday next week", "gelecek hafta cuma"),
            ("next week on monday", "gelecek hafta pazartesi"),
            ("next week", "haftaya"),
            ("lunch for tomorrow", "lunch yarin"),
            ("tomorrow evening", "yarin aksam"),
            ("this afternoon", "bugun ikindi"),
            ("evening walk", "evening walk"),
            ("fri 6pm", "cuma 18:00"),
            ("buy sun cream", "buy sun cream"),
            ("on sun", "pazar"),
            ("January 15", "15 ocak"),
            ("Jan 15th, 2027", "15 ocak 2027"),
            ("15 january", "15 ocak"),
            ("on the 1st of may", "1 mayis"),
            ("it may rain", "it may rain"),
            ("1/15", "15 ocak"),
            ("15/1", "15 ocak"),
            ("1/5/2027", "5 ocak 2027"),
            ("2027-01-05", "5 ocak 2027"),
        ] {
            assert_eq!(keys(line), want, "{line}");
        }
    }

    #[test]
    fn times() {
        for (line, want) in [
            ("3pm", "15:00"),
            ("3 PM", "15:00"),
            ("at 3:30 p.m.", "15:30"),
            ("12 am", "00:00"),
            ("12pm", "12:00"),
            ("at 3", "saat 3"),
            ("3 cats", "3 cats"),
            ("at 9 tomorrow morning", "yarin 09:00"),
            ("8 in the evening", "20:00"),
            ("at 8 tonight", "bugun 20:00"),
            ("tonight at 9", "bugun aksam saat 9"),
            ("tomorrow morning 6:30", "yarin sabah 06:30"),
            ("3:30", "15:30"),
            ("03:30", "03:30"),
            ("15:00", "15:00"),
            ("noon", "12:00"),
            ("half past 3", "15:30"),
            ("quarter to 9 am", "08:45"),
            ("at 7 o'clock", "07:00"),
            ("3-5pm", "15:00-17:00"),
            ("11-1 pm", "11:00-13:00"),
            ("9 to 11 am", "09:00-11:00"),
            ("14:00 - 15:30", "14:00-15:30"),
            ("5 to 6 kg", "5 to 6 kg"),
            ("version 3.5", "version 3.5"),
        ] {
            assert_eq!(keys(line), want, "{line}");
        }
    }

    #[test]
    fn lengths() {
        for (line, want) in [
            ("in 20 minutes", "20 dakika sonra"),
            ("20 minutes from now", "20 dakika sonra"),
            ("10 min tea", "10 dakika tea"),
            ("10min", "10 dakika"),
            ("1h30m", "1 saat 30 dakika"),
            ("1 hour and 30 minutes", "1 saat 30 dakika"),
            ("in half an hour", "yarim saat sonra"),
            ("in an hour and a half", "1 bucuk saat sonra"),
            ("in an hour", "1 saat sonra"),
            ("wait a minute", "wait a minute"),
            ("a 10-minute timer", "a 10 dakika timer"),
            ("for twenty five minutes", "25 dakika boyunca"),
            ("10 minutes before lunch", "10 dakika once lunch"),
            ("in 3 days", "3 gun sonra"),
            ("3 days in rome", "3 days in rome"),
        ] {
            assert_eq!(keys(line), want, "{line}");
        }
    }

    /// The readers may be given what this module wrote.
    #[test]
    fn its_own_words_stay() {
        for line in ["yarin aksam 8", "15 ocak 2027", "3 gun sonra", "saat 3", "gelecek hafta cuma", "05:00", "15:00-17:00"] {
            assert_eq!(keys(line), line);
        }
    }
}
