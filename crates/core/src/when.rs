//! Reads the day and the time out of a calendar entry typed as plain Turkish: "yarın 15:00 dişçi",
//! "cuma akşam 8'de maç", "dişçi 15 ocak 9:30".
//!
//! Typed in English the same words are read, said again by [`crate::english`].
//!
//! Only words at the two ends of the text count, so a title that merely mentions a day keeps it
//! ("rapor cuma gelecekse sor"). Whatever is not understood stays in the title: the entry then
//! lands on the selected day, as it did before.

use crate::calendar::{civil_from_days, days_from_civil};
use crate::clips::lower_tr;
use crate::{english, lang, sayf};

pub const ALL_DAY: &str = "Tüm gün";
const WEEKDAYS: [&str; 7] = ["pazartesi", "sali", "carsamba", "persembe", "cuma", "cumartesi", "pazar"];
const MONTHS: [&str; 12] = [
    "ocak", "subat", "mart", "nisan", "mayis", "haziran", "temmuz", "agustos", "eylul", "ekim", "kasim", "aralik",
];
const NUMBERS: [&str; 10] = ["bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz", "on"];
/// No phrase below is longer ("gelecek hafta cuma günü", "öğleden sonra 3 buçuk").
const LONGEST: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Local day number.
    pub day: i64,
    /// "HH:MM" or "Tüm gün", as the state file keeps it.
    pub t: String,
    pub text: String,
}

/// `None`: nothing is left to call the entry. `today` and `sel` (the selected day, used when the
/// text names none) are local day numbers, `now` the minutes since local midnight.
pub fn parse(v: &str, today: i64, sel: i64, now: i64) -> Option<Entry> {
    let r = read(&v.split_whitespace().collect::<Vec<_>>(), today, now);
    if r.text.is_empty() {
        return None;
    }
    Some(Entry {
        day: r.day.unwrap_or(sel),
        t: time_text(r.time),
        text: match r.until {
            Some((h, m)) => sayf!("{} (bitiş {h:02}:{m:02})", "{} (until {h:02}:{m:02})", r.text),
            None => r.text,
        },
    })
}

/// The day a text names and nothing else, whatever its ending: "1 mayıs", "cumaya", "yılbaşına".
pub fn day(v: &str, today: i64) -> Option<i64> {
    let words: Vec<&str> = v.split_whitespace().collect();
    let (_, keys) = said(&words);
    let mut keys: Vec<String> = keys.into_iter().filter(|k| !k.is_empty()).collect();
    let last = keys.last_mut()?;
    let new_year = |k: &[String]| {
        let k: Vec<&str> = k.iter().map(String::as_str).collect();
        matches!(k[..], ["yilbasi"] | ["yilbasina"] | ["yeni", "yil"] | ["yeni", "yila"] | ["new", "year"] | ["new", "years"])
            .then(|| days_from_civil(civil_from_days(today).0 + 1, 1, 1))
    };
    for end in ["", "ya", "ye", "a", "e"] {
        if let Some(s) = last.strip_suffix(end) {
            let s = s.trim_end_matches('\'');
            // "ocağa", "aralığa"
            let s = s.strip_suffix('g').map_or_else(|| s.to_string(), |s| format!("{s}k"));
            if WEEKDAYS.contains(&s.as_str()) || MONTHS.contains(&s.as_str()) || s == "yarin" || s.bytes().all(|b| b.is_ascii_digit()) {
                *last = s;
                break;
            }
        }
    }
    if last == "gunu" {
        keys.pop();
    }
    new_year(&keys).or_else(|| date(&keys, today, true).filter(|(n, _)| *n == keys.len()).map(|d| d.1))
}

fn time_text(t: Option<(i64, i64)>) -> String {
    t.map_or_else(|| ALL_DAY.into(), |(h, m)| format!("{h:02}:{m:02}"))
}

/// Copied text that names a day to come, for an offer nobody asked for: stricter than [`parse`].
/// `text` may be empty ("5 Ocak 14:00" alone). A sentence counts too when it has a full date and a
/// time; it then is the entry's name.
pub fn mention(v: &str, today: i64, now: i64) -> Option<Entry> {
    /// More is an article, not an appointment.
    const WORDS: usize = 40;
    /// Characters of a sentence that fit an entry.
    const NAME: usize = 80;
    let words: Vec<&str> = v.split_whitespace().take(WORDS + 1).collect();
    if words.len() > WORDS {
        return None;
    }
    let (mut words, mut keys) = said(&words);
    // "Salı, 5 Ocak" / "5 Ocak Salı günü": the date says it all.
    let mut i = 0;
    while i < keys.len() {
        let n = 1 + keys.get(i + 1).is_some_and(|w| w == "gunu") as usize;
        let before = (2..=3).any(|k| i >= k && full_date(&keys[i - k..i], today).is_some_and(|(x, _)| x == k))
            || i >= 1 && full_date(&keys[i - 1..i], today).is_some();
        if WEEKDAYS.contains(&keys[i].as_str()) && (before || full_date(&keys[i + n..], today).is_some()) {
            keys.drain(i..i + n);
            words.drain(i..i + n);
        } else {
            i += 1;
        }
    }
    let full = (0..keys.len()).find_map(|i| full_date(&keys[i..], today).map(|(n, d)| (i + n, d)));
    let r = read_said(&words, &keys, today, now);
    let entry = |day, time, text| (day >= today).then(|| Entry { day, t: time_text(time), text });
    match (r.day, full) {
        // Both at the ends: what is left is the name.
        (Some(day), Some((_, d))) if day == d && (r.time.is_some() || words.len() <= 8) => entry(day, r.time, r.text),
        // "yarın 15:00 dişçi". Without a time it is just a sentence with "yarın" in it.
        (Some(day), None) if r.time.is_some() && words.len() <= 12 => entry(day, r.time, r.text),
        (_, Some((after, d))) => {
            let t = clock(&keys[after..], false, true)
                .or_else(|| (0..keys.len()).find_map(|i| clock(&keys[i..], false, false)))?
                .1;
            let mut name = english::join(&words);
            if name.chars().count() > NAME {
                name = name.chars().take(NAME - 1).collect::<String>().trim_end().to_string() + "…";
            }
            entry(d, Some(t), name)
        }
        _ => None,
    }
}

/// A date with its month as a word or with its year: nothing else looks like that.
fn full_date(w: &[String], today: i64) -> Option<(usize, i64)> {
    let first = w.first()?;
    if !first.starts_with(|c: char| c.is_ascii_digit()) || w.get(1).is_some_and(|x| x == "gun" || x == "hafta") {
        return None;
    }
    let (n, d) = date(w, today, false)?;
    (n > 1 || first.split(['.', '/']).count() == 3).then_some((n, d))
}

/// What the two ends of a text say, and the rest.
struct Read {
    day: Option<i64>,
    time: Option<(i64, i64)>,
    until: Option<(i64, i64)>,
    text: String,
}

/// The words, and each of them the way it is compared below.
fn said(words: &[&str]) -> (Vec<String>, Vec<String>) {
    if lang::english() {
        return english::read(words, fold);
    }
    (words.iter().map(|w| w.to_string()).collect(), words.iter().map(|w| fold(w)).collect())
}

fn read(words: &[&str], today: i64, now: i64) -> Read {
    let (words, keys) = said(words);
    read_said(&words, &keys, today, now)
}

fn read_said(words: &[String], keys: &[String], today: i64, now: i64) -> Read {
    let (mut lo, mut hi) = (0, keys.len());
    let (mut day, mut time, mut until) = (None, None, None);
    let later = |min: i64| (today + (now + min) / 1440, ((now + min) % 1440 / 60, (now + min) % 60));
    loop {
        let w = &keys[lo..hi];
        if day.is_none()
            && time.is_none()
            && let Some((n, min)) = from_now(w)
        {
            let (d, t) = later(min);
            (day, time) = (Some(d), Some(t));
            lo += n;
        } else if day.is_none()
            && let Some((n, d)) = date(w, today, true)
        {
            day = Some(d);
            // "Cuma namazı" is on a Friday, but it is also what the entry is called.
            if w.get(n).is_some_and(|next| names_it(&w[..n], next)) {
                break;
            }
            lo += n;
        } else if time.is_none()
            && let Some((n, t, end)) = range(w, true)
        {
            (time, until) = (Some(t), Some(end));
            lo += n;
        } else if time.is_none()
            && let Some((n, t)) = clock(w, true, day.is_some())
        {
            time = Some(t);
            lo += n;
        } else {
            break;
        }
    }
    'end: loop {
        for n in (1..=LONGEST.min(hi - lo)).rev() {
            let w = &keys[hi - n..hi];
            if day.is_none()
                && time.is_none()
                && let Some((k, min)) = from_now(w)
                && k == n
            {
                let (d, t) = later(min);
                (day, time) = (Some(d), Some(t));
            } else if day.is_none()
                && let Some((k, d)) = date(w, today, false)
                && k == n
            {
                day = Some(d);
            } else if time.is_none()
                && let Some((k, t, end)) = range(w, false)
                && k == n
            {
                (time, until) = (Some(t), Some(end));
            } else if time.is_none()
                && let Some((k, t)) = clock(w, false, false)
                && k == n
            {
                time = Some(t);
            } else if day.is_none()
                && time.is_none()
                && n > 1
                && let Some((k, d)) = date(w, today, false)
                && k == n - 1
                && let Some((1, t)) = clock(&w[k..], true, true)
            {
                // "toplantı yarın 14.30": right after a day it is no price
                (day, time) = (Some(d), Some(t));
            } else {
                continue;
            }
            hi -= n;
            continue 'end;
        }
        break;
    }
    // "yarın 15:00 - dişçi"
    let dash = |w: &str| w.chars().all(|c| matches!(c, '-' | '–' | '—' | ':' | ','));
    while lo < hi && dash(&words[lo]) {
        lo += 1;
    }
    while lo < hi && dash(&words[hi - 1]) {
        hi -= 1;
    }
    Read { day, time, until, text: english::join(&words[lo..hi]) }
}

/// Lower case without Turkish letters (they are often typed without) and without the comma or the
/// kind of apostrophe.
fn fold(w: &str) -> String {
    lower_tr(w)
        .trim_end_matches([',', ';'])
        .chars()
        .map(|c| match c {
            'ı' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ç' => 'c',
            'ö' => 'o',
            'ü' => 'u',
            '’' => '\'',
            c => c,
        })
        .collect()
}

/// A day right before a noun that belongs to it: "cuma namazı", "19 mayıs töreni", "pazartesi
/// toplantısı". Not after "yarın" or "cuma günü", which only say when.
fn names_it(day: &[String], next: &str) -> bool {
    let named = day.last().is_some_and(|w| WEEKDAYS.contains(&w.as_str()) || MONTHS.contains(&w.as_str()));
    let of_it = next.len() > 4 && (next.ends_with("si") || next.ends_with("su"))
        || ["namazi", "alisverisi", "toreni", "bayrami", "senligi", "yuruyusu", "maci"].contains(&next);
    named && of_it
}

fn number(w: &str, max: i64) -> Option<i64> {
    let n = match NUMBERS.iter().position(|x| *x == w) {
        Some(i) => i as i64 + 1,
        None => digits(w)?,
    };
    (1..=max).contains(&n).then_some(n)
}

/// One to four digits and nothing else.
fn digits(w: &str) -> Option<i64> {
    ((1..=4).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.parse().ok()).flatten()
}

fn valid(y: i64, m: i64, d: i64) -> Option<i64> {
    let n = days_from_civil(y, m, d);
    ((1..=12).contains(&m) && civil_from_days(n) == (y, m, d)).then_some(n)
}

/// "10 dakika sonra", "yarım saat sonra": how many words say it, and the minutes.
fn from_now(w: &[String]) -> Option<(usize, i64)> {
    let at = |i: usize| w.get(i).map_or("", String::as_str);
    if at(2) != "sonra" {
        return None;
    }
    let min = match (at(0), at(1)) {
        ("yarim", "saat") => 30,
        (n, "dakika" | "dk" | "dakka") => number(n, 1440)?,
        (n, "saat") => 60 * number(n, 72)?,
        _ => return None,
    };
    Some((3, min))
}

/// "14:30-15:30", "9.00 – 10.30": how many words say it, start and end. `front` as in [`clock`].
fn range(w: &[String], front: bool) -> Option<(usize, (i64, i64), (i64, i64))> {
    let dash = |c: char| matches!(c, '-' | '–' | '—');
    let time = |s: &str| {
        let (h, m) = s.split_once(|c| c == ':' || (front && c == '.'))?;
        let (h, m) = (digits(h)?, digits(m).filter(|_| m.len() == 2)?);
        (h < 24 && m < 60).then_some((h, m))
    };
    let first = w.first()?;
    if let Some((a, b)) = first.split_once(dash) {
        return Some((1, time(a)?, time(b)?));
    }
    let mid = w.get(1)?;
    if mid.chars().count() == 1 && mid.chars().all(dash) {
        return Some((3, time(first)?, time(w.get(2)?)?));
    }
    None
}

/// The day `w` starts with, and how many words say it. `front`: before the title, where "31.12"
/// is a day; after it, it may as well be a price.
fn date(w: &[String], today: i64, front: bool) -> Option<(usize, i64)> {
    let at = |i: usize| w.get(i).map_or("", String::as_str);
    // 0 = Monday (1970-01-01 was a Thursday)
    let wd_today = (today + 3).rem_euclid(7);
    let weekday = |i: usize| -> Option<(usize, i64)> {
        let wd = WEEKDAYS.iter().position(|x| *x == at(i))? as i64;
        match at(i + 1) {
            // "salı günleri": every Tuesday, which an entry cannot be.
            "gunleri" => None,
            "gunu" => Some((i + 2, wd)),
            _ => Some((i + 1, wd)),
        }
    };
    let next_week = |(n, wd): (usize, i64)| (n, today - wd_today + 7 + wd);
    match at(0) {
        "bugun" => return Some((1, today)),
        "yarindan" if at(1) == "sonra" => return Some((2, today + 2)),
        "yarin" => return Some((1, today + 1)),
        "obur" if at(1) == "gun" => return Some((2, today + 2)),
        "haftaya" if at(1) == "bugun" => return Some((2, today + 7)),
        "haftaya" => return Some(weekday(1).map_or((1, today + 7), next_week)),
        "gelecek" | "onumuzdeki" if at(1) == "hafta" => return weekday(2).map(next_week),
        "bu" => return weekday(1).map(|(n, wd)| (n, today + (wd - wd_today).rem_euclid(7))),
        _ => {}
    }
    // The coming one; today has its own word.
    let skip = matches!(at(0), "gelecek" | "onumuzdeki") as usize;
    if let Some((n, wd)) = weekday(skip) {
        return Some((n, today + (wd - wd_today - 1).rem_euclid(7) + 1));
    }
    if at(2) == "sonra" {
        match at(1) {
            "gun" => return Some((3, today + number(at(0), 365)?)),
            "hafta" => return Some((3, today + 7 * number(at(0), 52)?)),
            _ => {}
        }
    }
    // 15.01.2027
    let mut p = at(0).split(['.', '/']).map(digits);
    if let (Some(Some(d)), Some(Some(m)), Some(Some(y)), None) = (p.next(), p.next(), p.next(), p.next()) {
        return if y > 999 { Some((1, valid(y, m, d)?)) } else { None };
    }
    // Without a year: the next one there is (29 February may be a few years away).
    let y = civil_from_days(today).0;
    let coming = |m: i64, d: i64| (y..y + 9).find_map(|y| valid(y, m, d).filter(|n| *n >= today));
    // 31/12, and 31.12 where it cannot be a time
    let short = match at(0).split_once('\'') {
        Some((d, s)) if locative(s) => d,
        _ => at(0),
    };
    if let Some((d, m)) = short.split_once(['.', '/'])
        && let (Some(d), Some(m)) = (digits(d), digits(m))
        && (short.contains('/') || front && d > 23)
    {
        return Some((1, coming(m, d)?));
    }
    // 15 ocak, 15 ocak 2027, 15 ocakta
    let d = digits(at(0))?;
    let m = MONTHS.iter().position(|m| {
        at(1).strip_prefix(m).is_some_and(|r| r.is_empty() || locative(r.trim_start_matches('\'')))
    })? as i64
        + 1;
    if let Some(y) = digits(at(2)).filter(|y| (2000..2100).contains(y)) {
        return Some((3, valid(y, m, d)?));
    }
    coming(m, d).map(|n| (2, n))
}

fn locative(s: &str) -> bool {
    matches!(s, "de" | "da" | "te" | "ta")
}

/// The time `w` starts with, and how many words say it. `front`: before the title, where "9.05"
/// is a time too; after it, it may as well be a price. `after_day`: a day was just named, so
/// "7 de" is a time and not "also 7".
fn clock(w: &[String], front: bool, after_day: bool) -> Option<(usize, (i64, i64))> {
    let at = |i: usize| w.get(i).map_or("", String::as_str);
    let part = match at(0) {
        "sabah" | "ogle" | "oglen" | "aksam" | "aksamustu" | "gece" | "ikindi" => 1,
        "ogleden" if at(1) == "sonra" => 2,
        _ => 0,
    };
    let said = (at(part) == "saat") as usize;
    let i = part + said;
    // 15'te, 15:00'te
    let (num, at_it) = match at(i).split_once('\'') {
        Some((n, s)) if locative(s) => (n, true),
        Some(_) => return None,
        None => (at(i), false),
    };
    let apart = !at_it && digits(num).is_some() && locative(at(i + 1)) && (after_day || part + said > 0);
    let at_it = at_it || apart;
    let (h, m, exact) = match num.split_once(|c| c == ':' || ((front || part + said > 0) && c == '.')) {
        Some((h, m)) if h.len() <= 2 && m.len() == 2 => (digits(h)?, digits(m)?, true),
        Some(_) => return None,
        // A bare number is a time only next to a word that says so.
        None if part + said > 0 || at_it => (digits(num)?, 0, false),
        None => return None,
    };
    if h > 23 || m > 59 {
        return None;
    }
    let mut n = i + 1 + apart as usize;
    let mut m = m;
    if !exact && !at_it && matches!(at(n), "bucuk" | "bucukta") {
        (n, m) = (n + 1, 30);
    }
    let h = match (at(0), h) {
        _ if h > 12 => h,
        // "saat 3" is hardly ever at night; "03:00" says what it says.
        _ if part == 0 => h + if !exact && (1..=6).contains(&h) { 12 } else { 0 },
        ("sabah", 1..=11) | ("gece", 1..=5) | ("ogle" | "oglen", 11 | 12) => h,
        ("ogle" | "oglen", 1..=3) | ("ogleden" | "ikindi", 1..=6) | ("aksam" | "aksamustu", 4..=11) | ("gece", 8..=11) => h + 12,
        // Midnight belongs to two days, "sabah 12" to none.
        _ => return None,
    };
    Some((n, (h, m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sunday, 27 December 2026.
    fn today() -> i64 {
        days_from_civil(2026, 12, 27)
    }

    /// 22:15
    const NOW: i64 = 22 * 60 + 15;

    #[test]
    fn typed_in_english() {
        let read = |s: &str| {
            let e = lang::in_english(|| parse(s, today(), today() + 9, NOW)).unwrap();
            let (_, m, d) = civil_from_days(e.day);
            format!("{d}.{m} | {} | {}", e.t, e.text)
        };
        for (s, want) in [
            ("tomorrow 3 pm dentist", "28.12 | 15:00 | dentist"),
            ("Dentist appointment tomorrow at 3pm", "28.12 | 15:00 | Dentist appointment"),
            ("friday match at 8 in the evening", "1.1 | 20:00 | match"),
            ("lunch with Ann next week on tuesday, 12:30", "29.12 | 12:30 | lunch with Ann"),
            ("Jan 15 invoice", "15.1 | Tüm gün | invoice"),
            ("tomorrow 9-10:30 am standup", "28.12 | 09:00 | standup (until 10:30)"),
            ("in 20 minutes oven", "27.12 | 22:35 | oven"),
            ("tomorrow morning run", "28.12 | Tüm gün | morning run"),
            // a day in the middle is part of the name, as it was typed
            ("ask if the report comes at noon friday or later", "5.1 | Tüm gün | ask if the report comes at noon friday or later"),
            ("yarın 15:00 dişçi", "28.12 | 15:00 | dişçi"),
        ] {
            assert_eq!(read(s), want, "{s}");
        }
        let copied = |s: &str| lang::in_english(|| mention(s, today(), NOW)).map(|e| (civil_from_days(e.day), e.t, e.text));
        assert_eq!(
            copied("Your appointment is on Monday, January 11 at 2:30 PM."),
            Some(((2027, 1, 11), "14:30".into(), "Your appointment is January 11 at 2:30 PM.".into()))
        );
        assert_eq!(copied("See you tomorrow at the usual place then"), None);
    }

    #[test]
    fn copied_text_that_names_a_day() {
        let m = |v: &str| {
            mention(v, today(), NOW).map(|e| {
                let (_, m, d) = civil_from_days(e.day);
                format!("{d}.{m} | {} | {}", e.t, e.text)
            })
        };
        for (v, want) in [
            ("5 Ocak 2027 14:00", "5.1 | 14:00 | "),
            ("5 Ocak Salı, 14:00", "5.1 | 14:00 | "),
            ("Salı, 5 Ocak 2027 saat 14:00", "5.1 | 14:00 | "),
            ("5 Ocak Salı günü saat 14:00'te", "5.1 | 14:00 | "),
            ("05.01.2027", "5.1 | Tüm gün | "),
            ("Dişçi 5 Ocak 9:30", "5.1 | 09:30 | Dişçi"),
            ("yarın 15:00 dişçi", "28.12 | 15:00 | dişçi"),
            ("Son ödeme: 15.01.2027", "15.1 | Tüm gün | Son ödeme:"),
            (
                "Randevunuz 5 Ocak 2027 saat 14:00'te Moda şubesinde.",
                "5.1 | 14:00 | Randevunuz 5 Ocak 2027 saat 14:00'te Moda şubesinde.",
            ),
        ] {
            assert_eq!(m(v).as_deref(), Some(want), "{v}");
        }
        for v in [
            "yarın geliyor musun", "cuma", "25.3 kg elma", "24/7 destek", "3/4", "5 ocak 2020 14:00", "192.168.1.10",
            "saat 15:00", "29 Ekim Cumhuriyet Bayramı bütün yurtta büyük bir coşkuyla kutlandı", "1.2.3", "10 dakika",
        ] {
            assert_eq!(m(v), None, "{v}");
        }
    }

    /// What `v` becomes with the 5th of January selected: "day | time | title".
    fn read(v: &str) -> String {
        parse(v, today(), days_from_civil(2027, 1, 5), NOW).map_or_else(String::new, |e| {
            let (_, m, d) = civil_from_days(e.day);
            format!("{d}.{m} | {} | {}", e.t, e.text)
        })
    }

    #[test]
    fn as_before() {
        assert_eq!(read("14:30 Dişçi"), "5.1 | 14:30 | Dişçi");
        assert_eq!(read("  9.05  Koşu yap "), "5.1 | 09:05 | Koşu yap");
        assert_eq!(read("Doğum günü"), "5.1 | Tüm gün | Doğum günü");
        assert_eq!(read("123:30 x"), "5.1 | Tüm gün | 123:30 x");
    }

    #[test]
    fn relative_days() {
        assert_eq!(read("yarın 15:00 dişçi"), "28.12 | 15:00 | dişçi");
        assert_eq!(read("YARIN Işık'ı ara"), "28.12 | Tüm gün | Işık'ı ara");
        assert_eq!(read("bugun 18:00 mac"), "27.12 | 18:00 | mac");
        assert_eq!(read("öbür gün fatura"), "29.12 | Tüm gün | fatura");
        assert_eq!(read("3 gün sonra kargo"), "30.12 | Tüm gün | kargo");
        assert_eq!(read("iki hafta sonra kontrol"), "10.1 | Tüm gün | kontrol");
        assert_eq!(read("haftaya toplantı"), "3.1 | Tüm gün | toplantı");
        assert_eq!(read("haftaya bugün maç"), "3.1 | Tüm gün | maç");
    }

    #[test]
    fn weekdays() {
        assert_eq!(read("cuma toplantı"), "1.1 | Tüm gün | toplantı");
        assert_eq!(read("Perşembe günü 10:00 sunum"), "31.12 | 10:00 | sunum");
        assert_eq!(read("carsamba kurs"), "30.12 | Tüm gün | kurs");
        // Sunday itself: the next one, unless "bu"
        assert_eq!(read("pazar piknik"), "3.1 | Tüm gün | piknik");
        assert_eq!(read("bu pazar piknik"), "27.12 | Tüm gün | piknik");
        assert_eq!(read("önümüzdeki salı kargo"), "29.12 | Tüm gün | kargo");
        assert_eq!(read("haftaya cuma sınav"), "1.1 | Tüm gün | sınav");
        assert_eq!(read("gelecek hafta pazartesi günü 9:30 sınav"), "28.12 | 09:30 | sınav");
        // from the middle of a week, "haftaya" skips the coming one
        let wed = days_from_civil(2026, 12, 23);
        assert_eq!(parse("haftaya cuma sınav", wed, wed, NOW).unwrap().day, days_from_civil(2027, 1, 1));
        assert_eq!(parse("cuma sınav", wed, wed, NOW).unwrap().day, days_from_civil(2026, 12, 25));
    }

    #[test]
    fn dates() {
        assert_eq!(read("15 ocak dişçi"), "15.1 | Tüm gün | dişçi");
        assert_eq!(read("15 Ocak'ta 9:30 dişçi"), "15.1 | 09:30 | dişçi");
        assert_eq!(read("30 aralık yemek"), "30.12 | Tüm gün | yemek");
        assert_eq!(parse("20 aralık yemek", today(), 0, NOW).unwrap().day, days_from_civil(2027, 12, 20));
        assert_eq!(parse("29 şubat parti", today(), 0, NOW).unwrap().day, days_from_civil(2028, 2, 29));
        assert_eq!(parse("3 mart 2028 vize", today(), 0, NOW).unwrap().day, days_from_civil(2028, 3, 3));
        assert_eq!(parse("03.03.2028 14:00 vize", today(), 0, NOW).unwrap().day, days_from_civil(2028, 3, 3));
        assert_eq!(read("31 şubat x"), "5.1 | Tüm gün | 31 şubat x");
        assert_eq!(read("2 ekmek al"), "5.1 | Tüm gün | 2 ekmek al");
    }

    #[test]
    fn times() {
        assert_eq!(read("saat 15 dişçi"), "5.1 | 15:00 | dişçi");
        assert_eq!(read("saat 3'te dişçi"), "5.1 | 15:00 | dişçi");
        assert_eq!(read("yarın 9’da koşu"), "28.12 | 09:00 | koşu");
        assert_eq!(read("cuma akşam 8 buçukta maç"), "1.1 | 20:30 | maç");
        assert_eq!(read("akşam 8:15 maç"), "5.1 | 20:15 | maç");
        assert_eq!(read("sabah saat 7 koşu"), "5.1 | 07:00 | koşu");
        assert_eq!(read("öğleden sonra 3 kahve"), "5.1 | 15:00 | kahve");
        assert_eq!(read("öğlen 12 yemek"), "5.1 | 12:00 | yemek");
        assert_eq!(read("gece 11 film"), "5.1 | 23:00 | film");
        assert_eq!(read("03:00 uçak"), "5.1 | 03:00 | uçak");
        // not times
        assert_eq!(read("yarın sabah koşu"), "28.12 | Tüm gün | sabah koşu");
        assert_eq!(read("gece 12 film"), "5.1 | Tüm gün | gece 12 film");
        assert_eq!(read("25:00 x"), "5.1 | Tüm gün | 25:00 x");
    }

    #[test]
    fn a_range_starts_at_its_start() {
        assert_eq!(read("15:00-16:00 ders"), "5.1 | 15:00 | ders (bitiş 16:00)");
        assert_eq!(read("yarın 9.00 – 10.30 sunum"), "28.12 | 09:00 | sunum (bitiş 10:30)");
        assert_eq!(read("toplantı yarın 14:30-15:30"), "28.12 | 14:30 | toplantı (bitiş 15:30)");
        assert_eq!(read("film 23:00-01:00"), "5.1 | 23:00 | film (bitiş 01:00)");
        assert_eq!(read("15:00-25:00 ders"), "5.1 | Tüm gün | 15:00-25:00 ders");
        assert_eq!(read("maç 3-2"), "5.1 | Tüm gün | maç 3-2");
    }

    #[test]
    fn short_dates() {
        assert_eq!(read("31.12 yılbaşı"), "31.12 | Tüm gün | yılbaşı");
        assert_eq!(read("31/12 yılbaşı"), "31.12 | Tüm gün | yılbaşı");
        assert_eq!(read("5/1 14:00 fatura"), "5.1 | 14:00 | fatura");
        assert_eq!(read("31.12'de 20:00 yemek"), "31.12 | 20:00 | yemek");
        assert_eq!(read("yılbaşı 31/12"), "31.12 | Tüm gün | yılbaşı");
        // a time where it can be one, a price after the title, no day at all
        assert_eq!(read("12.05 koşu"), "5.1 | 12:05 | koşu");
        assert_eq!(read("Fatura 31.12"), "5.1 | Tüm gün | Fatura 31.12");
        assert_eq!(read("31/31 x"), "5.1 | Tüm gün | 31/31 x");
    }

    #[test]
    fn from_now() {
        assert_eq!(read("10 dakika sonra çay"), "27.12 | 22:25 | çay");
        assert_eq!(read("yarım saat sonra çayı kapat"), "27.12 | 22:45 | çayı kapat");
        assert_eq!(read("fırına bak 45 dk sonra"), "27.12 | 23:00 | fırına bak");
        assert_eq!(read("2 saat sonra ara"), "28.12 | 00:15 | ara"); // past midnight
        assert_eq!(read("yarından sonra kargo"), "29.12 | Tüm gün | kargo");
        assert_eq!(read("yarın 2 saat sonra ara"), "28.12 | Tüm gün | 2 saat sonra ara");
    }

    #[test]
    fn times_next_to_a_day() {
        assert_eq!(read("cumartesi 7 de maç"), "2.1 | 07:00 | maç");
        assert_eq!(read("saat 9 da koşu"), "5.1 | 09:00 | koşu");
        assert_eq!(read("toplantı yarın 14.30"), "28.12 | 14:30 | toplantı");
        assert_eq!(read("toplantı saat 14.30"), "5.1 | 14:30 | toplantı");
        assert_eq!(read("2 de ekmek al"), "5.1 | Tüm gün | 2 de ekmek al");
    }

    #[test]
    fn after_the_title() {
        assert_eq!(read("dişçi yarın 15:00"), "28.12 | 15:00 | dişçi");
        assert_eq!(read("dişçi 15:00 yarın"), "28.12 | 15:00 | dişçi");
        assert_eq!(read("yarın dişçi saat 15'te"), "28.12 | 15:00 | dişçi");
        assert_eq!(read("Rapor teslimi 15 ocak 2027"), "15.1 | Tüm gün | Rapor teslimi");
        assert_eq!(read("yarın, 15:00 - dişçi"), "28.12 | 15:00 | dişçi");
        assert_eq!(read("Fatura 12.50"), "5.1 | Tüm gün | Fatura 12.50");
        assert_eq!(read("rapor cuma gelecekse sor"), "5.1 | Tüm gün | rapor cuma gelecekse sor");
    }

    #[test]
    fn keeps_what_belongs_to_the_title() {
        assert_eq!(read("Cuma namazı"), "1.1 | Tüm gün | Cuma namazı");
        assert_eq!(read("19 Mayıs töreni"), "19.5 | Tüm gün | 19 Mayıs töreni");
        assert_eq!(read("Pazartesi toplantısı 10:00"), "28.12 | 10:00 | Pazartesi toplantısı");
        assert_eq!(read("salı günleri spor"), "5.1 | Tüm gün | salı günleri spor");
        assert_eq!(read("her cuma spor"), "5.1 | Tüm gün | her cuma spor");
        assert_eq!(read("cumaya kadar rapor"), "5.1 | Tüm gün | cumaya kadar rapor");
    }

    #[test]
    fn nothing_to_call_it() {
        for v in ["", "  ", "14:30", "yarın 15:00", "cuma", "yarın -"] {
            assert_eq!(parse(v, today(), today(), NOW), None, "{v}");
        }
    }
}
