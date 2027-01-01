//! The command bar (Ctrl+Alt+K; not in Electron, the user chose look "B"): what one typed line of
//! Turkish can mean, best guess first.
//!
//! In English the days, times and lengths of time come from `core::english`, in the words used
//! here; the English words of a request stand next to the Turkish ones.
//!
//! Patterns only, no AI (the user's choice), so it answers at once and nothing leaves the PC. A
//! wrong guess costs little: every row says what Enter would do, and the last one keeps the text
//! as a note.

use std::collections::HashMap;

use adacik_core::remind::{self, Clock};
use adacik_core::{english, lang, say, sayf};
use adacik_core::start::{self, App, Used, fold};
use adacik_core::calendar::{civil_from_days, days_from_civil};
use adacik_core::when::{self, Entry};

use crate::calc;
use crate::fx::{FxOutcome, Rates, fx_eval, fx_money};
use crate::timer::at_time;

/// Programs offered at most.
const APPS: usize = 5;
/// Longer lines are only taken as a note.
const MAX_WORDS: usize = 24;
const DAY_SECS: i64 = 86_400;

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// A program's id.
    Open(String),
    Copy(String),
    /// Nothing yet: the exchange rates are on their way.
    Wait,
    Timer { secs: i64, name: String },
    Remind { at: i64, name: String },
    Event(Entry),
    Note(String),
    Media(Media),
    /// An address for the browser.
    Web(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Play,
    Pause,
    Next,
    Prev,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub act: Act,
    pub title: String,
    pub sub: String,
}

/// What the line can refer to.
pub struct Known<'a> {
    pub apps: &'a [App],
    pub used: &'a HashMap<String, Used>,
    pub rates: Option<&'a Rates>,
    /// `rates` is an old table: there was no connection for a new one.
    pub stale: bool,
    /// A countdown is under way; another one would take its place.
    pub counting: bool,
    /// Whether the player plays; `None` without one.
    pub playing: Option<bool>,
}

pub fn read(line: &str, c: Clock, k: &Known) -> Vec<Hit> {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let text = words.join(" ");
    let note = |t: &str| Hit { act: Act::Note(cap(t)), title: cap(t), sub: say!("Not olarak yaz", "Save as a note").into() };
    if words.len() > MAX_WORDS {
        return vec![note(&text)];
    }
    // The usual shorthands; a note keeps them as typed.
    for w in &mut words {
        match key(w).as_str() {
            "yrn" => *w = "yarın",
            "htrlat" | "hatrlat" | "hatirlt" => *w = "hatırlat",
            _ => {}
        }
    }
    let (words, keys): (Vec<String>, Vec<String>) = if lang::english() {
        english::read(&words, key)
    } else {
        (words.iter().map(|w| w.to_string()).collect(), words.iter().map(|w| key(w)).collect())
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let noted = note_said(&words, &keys);
    if let Some(v) = value(&words, &keys, k).filter(|_| noted.is_none()) {
        // "50 dolar" may have been meant as words; "250*1,2" not.
        let worded = text.contains(char::is_alphabetic);
        return std::iter::once(v).chain(worded.then(|| note(&text))).collect();
    }
    if let Some(h) = site(&text, &keys).filter(|_| noted.is_none()) {
        return vec![h, note(&text)];
    }
    if let Some(h) = days(&keys, c).filter(|_| noted.is_none()) {
        return vec![h, note(&text)];
    }
    let (mut out, opened) = programs(&words, &keys, k);
    if let Some(t) = noted {
        out.push(note(&t));
        return out;
    }
    out.extend(media(&keys, k));
    out.extend(plan(&words, &keys, c, k));
    // What was understood is not for the web.
    let plain = out.is_empty();
    if !opened && text.chars().count() > 1 {
        out.push(note(&text));
        if plain {
            out.push(search("https://www.google.com/search?q=", &text, say!("Web’de ara", "Search the web")));
        }
    }
    out
}

/// First letter as a capital one; an address stays as it is.
fn cap(s: &str) -> String {
    // (what a phrase of several words left behind)
    let s = &english::join(&s.split(' ').collect::<Vec<_>>());
    let first = s.split(' ').next().unwrap_or(s);
    if first.contains("://") || first.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) {
        return s.into();
    }
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| lang::upper(&f.to_string()) + c.as_str())
}

/// A word as it is compared: folded, without the marks around it.
fn key(w: &str) -> String {
    fold(w).replace('’', "'").trim_matches([',', ';', '?', '!', ':', '"']).to_string()
}

fn is(w: Option<&String>, any: &[&str]) -> bool {
    w.is_some_and(|w| any.contains(&w.as_str()))
}

// ---------- the web ----------

/// Nothing is sent while typing: the browser gets the address once the row is chosen.
fn search(base: &str, what: &str, sub: &str) -> Hit {
    let mut url = String::from(base);
    for b in what.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => url.push(b as char),
            _ => url += &format!("%{b:02X}"),
        }
    }
    Hit { act: Act::Web(url), title: what.into(), sub: sub.into() }
}

/// An address ("github.com/slint-ui"), or words after the name of a site ("yt lofi").
fn site(text: &str, keys: &[String]) -> Option<Hit> {
    const ENDS: &[&str] = &[
        "com", "net", "org", "io", "dev", "app", "tr", "edu", "gov", "co", "uk", "de", "fr", "ai", "me", "tv", "gg", "xyz", "info", "eu",
    ];
    if !text.contains(' ') {
        let bare = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
        let host = bare.unwrap_or(text).split(['/', '?', '#', ':']).next()?;
        let parts: Vec<&str> = host.split('.').collect();
        let named = parts.len() > 1
            && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'))
            && (bare.is_some() || ENDS.contains(&parts[parts.len() - 1].to_lowercase().as_str()));
        return named.then(|| Hit {
            act: Act::Web(if bare.is_some() { text.into() } else { format!("https://{text}") }),
            title: text.into(),
            sub: say!("Siteyi aç", "Open the site").into(),
        });
    }
    let (first, rest) = text.split_once(' ')?;
    let _ = first;
    Some(match keys[0].as_str() {
        "yt" | "youtube" => search("https://www.youtube.com/results?search_query=", rest, say!("YouTube’da ara", "Search YouTube")),
        "gh" | "github" => search("https://github.com/search?q=", rest, say!("GitHub’da ara", "Search GitHub")),
        "google" | "web" => search("https://www.google.com/search?q=", rest, say!("Google’da ara", "Search Google")),
        "harita" | "maps" => search("https://www.google.com/maps/search/", rest, say!("Haritada ara", "Search the map")),
        _ => return None,
    })
}

// ---------- days ----------

/// "1 mayısa kaç gün var", "bugün + 90", "3 hafta sonra", "45 gün önce": the line is about a day
/// and nothing else.
fn days(keys: &[String], c: Clock) -> Option<Hit> {
    let today = c.split(c.now).0;
    let line = keys.iter().filter(|k| !k.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
    let line = if line.starts_with("bugun") || line.starts_with("yarin") { line.replace('+', " + ").replace('-', " - ") } else { line };
    let k: Vec<&str> = line.split_whitespace().collect();
    let named = |day: i64| {
        let (y, m, d) = civil_from_days(day);
        (format!("{d} {} {y}", lang::month(m as usize)), lang::weekday((day + 4).rem_euclid(7) as usize))
    };
    // How many days until then.
    let until = (1..k.len().saturating_sub(1))
        .find(|i| k[*i] == "kac" && k[*i + 1] == "gun")
        .filter(|i| k[*i + 2..].iter().all(|w| matches!(*w, "kaldi" | "var" | "kala" | "sonra")))
        .map(|i| k[..i - (i > 1 && k[i - 1] == "kadar") as usize].join(" "));
    let asked = ["how many days until", "how many days till", "how many days to", "days until", "days till", "days to"];
    let until = until.or_else(|| asked.iter().find_map(|a| line.strip_prefix(a)).map(|r| r.trim().to_string()).filter(|r| !r.is_empty()));
    if let Some(what) = until {
        let day = when::day(&what, today).filter(|d| *d >= today)?;
        let n = day - today;
        let (date, wd) = named(day);
        let title = if n == 1 { sayf!("{n} gün", "{n} day") } else { sayf!("{n} gün", "{n} days") };
        return Some(Hit { act: Act::Copy(n.to_string()), title, sub: sayf!("{date} {wd} · Kopyala", "{wd}, {date} · Copy") });
    }
    // So long after or before a day.
    let (from, rest, based) = (1..k.len().min(4))
        .rev()
        .find_map(|n| {
            matches!(k[n], "+" | "-" | "arti" | "eksi").then(|| when::day(&k[..n].join(" "), today)).flatten().map(|d| (d, &k[n..], true))
        })
        .unwrap_or((today, &k[..], false));
    let (sign, rest) = match (rest.first()?, rest.last()?) {
        (&"+" | &"arti", _) if based => (1, &rest[1..]),
        (&"-" | &"eksi", _) if based => (-1, &rest[1..]),
        (_, &"sonra") => (1, &rest[..rest.len() - 1]),
        (_, &"once" | &"ago") => (-1, &rest[..rest.len() - 1]),
        _ => return None,
    };
    let owned: Vec<String> = rest.iter().map(|w| w.to_string()).collect();
    let (used, v) = number(&owned).or_else(|| Some((1, owned.first()?.parse::<u32>().ok()? as f64)))?;
    let n = (v.fract() == 0.0 && v <= 40_000.0).then_some(v as i64)? * sign;
    let day = match owned[used..].iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] if based => from + n,
        ["gun" | "day" | "days"] => from + n,
        ["hafta" | "week" | "weeks"] => from + 7 * n,
        ["ay" | "month" | "months"] => months(from, n),
        ["yil" | "sene" | "year" | "years"] => months(from, 12 * n),
        _ => return None,
    };
    let (date, wd) = named(day);
    Some(Hit { act: Act::Copy(date.clone()), title: sayf!("{date} {wd}", "{wd}, {date}"), sub: say!("Kopyala", "Copy").into() })
}

/// `n` months on; the last day of a month that is too short.
fn months(day: i64, n: i64) -> i64 {
    let (y, m, d) = civil_from_days(day);
    let at = y * 12 + m - 1 + n;
    let first = |at: i64| days_from_civil(at.div_euclid(12), at.rem_euclid(12) + 1, 1);
    (first(at) + d - 1).min(first(at + 1) - 1)
}

// ---------- programs ----------

/// "spo", "spotify aç", "hesap makinesini aç"; `true`: it was said to be opened.
fn programs(words: &[&str], keys: &[String], k: &Known) -> (Vec<Hit>, bool) {
    const OPEN: &[&str] = &["ac", "acsana", "baslat", "calistir"];
    let said = keys.len() > 1 && is(keys.last(), OPEN);
    let first = lang::english() && keys.len() > 1 && is(keys.first(), &["open", "launch", "run", "start"]);
    let mut q = english::join(&words[first as usize..words.len() - (said && !first) as usize]);
    let said = said || first;
    let mut found = start::best(k.apps, k.used, &q, APPS);
    if said && found.is_empty() {
        // "Spotify'ı", "makinesini"
        if let Some(at) = q.rfind(['\'', '’']) {
            q.truncate(at);
            found = start::best(k.apps, k.used, &q, APPS);
        }
        for _ in 0..3 {
            if !found.is_empty() || q.chars().count() < 4 {
                break;
            }
            q.pop();
            found = start::best(k.apps, k.used, &q, APPS);
        }
    }
    if found.is_empty() {
        found = k.apps.iter().enumerate().filter(|(_, a)| nearly(&q, &a.name)).map(|(i, _)| i).take(APPS).collect();
    }
    let opened = said && !found.is_empty();
    let hit = |i: usize| {
        let a = &k.apps[i];
        Hit { act: Act::Open(a.id.clone()), title: a.name.clone(), sub: say!("Uygulama", "App").into() }
    };
    (found.into_iter().map(hit).collect(), opened)
}

/// Every word of `q` begins a word of `name` but for one wrong letter ("hesap makinası"). Short
/// single words are left alone: too many of them are a letter away from something.
fn nearly(q: &str, name: &str) -> bool {
    let words = |s: &str| fold(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let (q, name) = (words(q), words(name));
    let long = q.len() > 1 || q.first().is_some_and(|w| w.len() > 5);
    let begins = |w: &str, n: &str| n.starts_with(w) || w.len() > 4 && one_off(w, n);
    long && q.iter().all(|w| w == "krom" && name.iter().any(|n| n == "chrome") || name.iter().any(|n| begins(w, n)))
        || q == ["krom"] && name.iter().any(|n| n == "chrome")
}

/// `n` begins with `w` when one letter of either is changed, left out or added.
fn one_off(w: &str, n: &str) -> bool {
    let (w, n): (Vec<char>, Vec<char>) = (w.chars().collect(), n.chars().collect());
    let same = w.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let rest = |a: usize, b: usize| n.get(b..).is_some_and(|n| n.starts_with(w.get(a..).unwrap_or(&[])));
    same > 0 && same < w.len() && (rest(same + 1, same + 1) || rest(same + 1, same) || rest(same, same + 1))
}

// ---------- the player ----------

/// "müziği durdur", "sıradaki şarkıya geç". Only a line that says nothing else, and only what the
/// player can do now.
fn media(keys: &[String], k: &Known) -> Option<Hit> {
    let playing = k.playing?;
    let is_song = |w: &str| ["sark", "muzi", "parca"].iter().any(|s| w.starts_with(s)) || lang::english() && ["song", "songs", "music", "track"].contains(&w);
    if !keys.iter().any(|w| is_song(w)) {
        return None;
    }
    let mut what = None;
    for w in keys.iter().filter(|w| !is_song(w)) {
        let m = match w.as_str() {
            "durdur" | "duraklat" | "kapat" | "dursun" | "pause" | "stop" => Media::Pause,
            "devam" | "baslat" | "oynat" | "cal" | "ac" | "play" | "resume" | "continue" | "start" => Media::Play,
            "sonraki" | "siradaki" | "atla" | "gec" | "degistir" | "next" | "skip" => Media::Next,
            "onceki" | "previous" | "last" => Media::Prev,
            "et" | "bir" | "don" | "the" | "this" | "to" | "a" | "go" | "back" | "some" | "my" | "please" => continue,
            _ => return None,
        };
        // "önceki şarkıya geç"
        if what != Some(Media::Prev) {
            what = Some(m);
        }
    }
    let title = match what? {
        Media::Pause if playing => say!("Müziği duraklat", "Pause the music"),
        Media::Play if !playing => say!("Çalmaya devam et", "Continue playing"),
        Media::Next => say!("Sıradaki parça", "Next track"),
        Media::Prev => say!("Önceki parça", "Previous track"),
        _ => return None,
    };
    Some(Hit { act: Act::Media(what?), title: title.into(), sub: say!("Medya", "Media").into() })
}

// ---------- notes ----------

/// "not süt al", "not al: süt", "süt al diye not al".
fn note_said(words: &[&str], keys: &[String]) -> Option<String> {
    let n = keys.len();
    if lang::english() {
        // "note buy milk", "take a note: buy milk", "write down buy milk"
        const ASK: &[&[&str]] = &[&["take", "a", "note"], &["make", "a", "note"], &["add", "a", "note"], &["write", "down"], &["note", "down"], &["note"]];
        if let Some(a) = ASK.iter().find(|a| n > a.len() && a.iter().zip(keys).all(|(a, k)| a == k)) {
            let link = a.len() > 1 && is(keys.get(a.len()), &["to", "that", "about", "of"]) && n > a.len() + 1;
            return Some(english::join(&words[a.len() + link as usize..]));
        }
    }
    if n > 2 && keys[n - 2] == "not" && is(keys.last(), &["al", "et", "ekle", "yaz"]) {
        let end = n - 2 - (n > 3 && keys[n - 3] == "diye") as usize;
        return Some(words[..end].join(" "));
    }
    if keys[0] != "not" || n < 2 {
        return None;
    }
    // "not al süt", but "not al" alone may be about buying
    let from = 1 + (n > 2 && ["al", "et", "ekle", "yaz"].contains(&keys[1].as_str())) as usize;
    Some(words[from..].join(" "))
}

// ---------- sums and money ----------

/// A line as one would say it ("iki bin liraya kaç dolar"), put the way [`fx_eval`] reads it.
pub fn plain(line: &str) -> String {
    let words: Vec<&str> = line.split_whitespace().collect();
    let keys: Vec<String> = words.iter().map(|w| key(w)).collect();
    asked(&words.join(" ")).unwrap_or_else(|| spoken(&words, &keys))
}

/// The sum, the conversion or the amount in another currency that the line asks for.
fn value(words: &[&str], keys: &[String], k: &Known) -> Option<Hit> {
    let typed = english::join(words);
    let said = asked(&typed).unwrap_or_else(|| spoken(words, keys));
    if !said.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    match fx_eval(&said, k.rates) {
        Some(FxOutcome::Pending) => {
            return Some(Hit { act: Act::Wait, title: say!("Kurlar alınıyor…", "Getting the rates…").into(), sub: typed });
        }
        Some(FxOutcome::Money { text, raw, from, to, rate }) if raw.is_finite() && from != to => {
            let number = format!("{raw:.2}").trim_end_matches('0').trim_end_matches('.').replace('.', &lang::point().to_string());
            let old = if k.stale { say!(" (çevrimdışı)", " (offline)") } else { "" };
            let sub = sayf!("1 {from} = {}{old} · Kopyala", "1 {from} = {}{old} · Copy", fx_money(rate, &to));
            return Some(Hit { act: Act::Copy(number), title: text, sub });
        }
        _ => {}
    }
    [typed, said].iter().find_map(|s| {
        let r = calc::calc_eval(s, true, 0.0).ok().flatten().filter(|r| r.v.is_finite())?;
        if r.unit.is_none() && !is_sum(s) {
            return None;
        }
        let done = calc::commit(&mut Vec::new(), s, true, 0.0).ok().flatten()?;
        Some(Hit { act: Act::Copy(done.clipboard), title: done.text, sub: say!("Kopyala", "Copy").into() })
    })
}

/// Something to work out, not merely a number (or a date written with dashes).
fn is_sum(s: &str) -> bool {
    let dated = |c| s.split(c).count() == 3 && s.split(c).all(|p| p.bytes().all(|b| b.is_ascii_digit()) && p.len() > 1);
    if dated('-') || dated('/') {
        return false;
    }
    let c: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    let between = |i: usize| {
        i > 0
            && (c[i - 1].is_ascii_digit() || c[i - 1] == ')')
            && c.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == '(')
    };
    c.iter().any(|c| "+*/×÷^%!√²³".contains(*c))
        || c.iter().enumerate().any(|(i, x)| matches!(x, '-' | '−' | 'x') && between(i))
}

/// An English question as a sum: "what is 20 percent of 250" as "20 % of 250", "3 times 4" as
/// "3 * 4". `None` in Turkish and when nothing in the line had to be said another way.
fn asked(typed: &str) -> Option<String> {
    if !lang::english() {
        return None;
    }
    let line = typed.to_lowercase();
    let mut s = line.trim_end_matches(['?', ' ', '=']);
    for lead in ["what is", "what's", "what’s", "how much is", "calculate", "convert"] {
        s = s.strip_prefix(lead).unwrap_or(s).trim_start();
    }
    let mut s = format!(" {s} ");
    for (a, b) in [
        (" percent ", " % "), (" plus ", " + "), (" minus ", " - "), (" multiplied by ", " * "), (" times ", " * "), (" divided by ", " / "),
    ] {
        s = s.replace(a, b);
    }
    Some(s.trim().to_string()).filter(|s| *s != line)
}

/// The line as the calculator and the currency reader take it: numbers in figures, "artı" as "+",
/// "250'nin yüzde 18'i" as "250 * %18", "2000 lirayla kaç dolar alırım" as "2000 lira kaç dolar".
fn spoken(words: &[&str], keys: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut percent = false;
    let mut i = 0;
    while i < keys.len() {
        let w = keys[i].as_str();
        let mut push = |s: String, percent: &mut bool| {
            if std::mem::take(percent) {
                let times = out.last().is_some_and(|l| l.ends_with(|c: char| c.is_ascii_digit()));
                out.push(format!("{}%{s}", if times { "*" } else { "" }));
            } else {
                out.push(s);
            }
        };
        if let Some((n, v)) = number(&keys[i..]) {
            push(figures(v), &mut percent);
            i += n;
            continue;
        }
        match w {
            "yuzde" => percent = true,
            "arti" => push("+".into(), &mut percent),
            "eksi" => push("-".into(), &mut percent),
            "carpi" => push("*".into(), &mut percent),
            "bolu" => push("/".into(), &mut percent),
            // "250 nin"
            "in" | "nin" | "un" | "nun" if i > 0 && keys.get(i + 1).is_some_and(|n| n == "yuzde" || n.starts_with('%')) => {}
            _ => match with_ending(w) {
                Some(n) => push(n.into(), &mut percent),
                None => push(currency(w).map_or_else(|| words[i].to_string(), str::to_string), &mut percent),
            },
        }
        i += 1;
    }
    // What only makes it a question.
    while out.len() > 1
        && ["alirim", "alinir", "eder", "ediyor", "yapar", "yapiyor", "tutar", "olur", "kac", "kactir", "nedir", "ne", "kadar"]
            .contains(&fold(&out[out.len() - 1]).trim_matches('?'))
    {
        out.pop();
    }
    out.join(" ")
}

/// "250'nin", "18i": the number.
fn with_ending(w: &str) -> Option<&str> {
    let end = w.rfind(|c: char| c.is_ascii_digit())? + 1;
    let (n, rest) = w.split_at(end);
    let figure = n.trim_start_matches('%').bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','));
    let ending = ["i", "u", "si", "su", "in", "un", "nin", "nun"].contains(&rest.trim_start_matches('\''));
    (figure && ending).then_some(n)
}

/// A currency's name whatever its ending: "lirayla", "dolarlık", "euroyu".
fn currency(w: &str) -> Option<&'static str> {
    const NAMES: &[&str] =
        &["dolar", "euro", "avro", "lira", "tl", "sterlin", "yen", "ruble", "frank", "yuan", "riyal", "dirhem", "manat", "won"];
    const ENDS: &[&str] =
        &["", "la", "le", "yla", "yle", "i", "u", "yi", "yu", "a", "e", "ya", "ye", "nin", "nun", "in", "lik", "luk", "dir"];
    // "yeni" is new, not a yen.
    if w == "yeni" {
        return None;
    }
    NAMES.iter().find(|n| w.strip_prefix(**n).is_some_and(|r| ENDS.contains(&r.trim_start_matches('\'')))).copied()
}

fn figures(v: f64) -> String {
    format!("{v}").replace('.', ",")
}

/// A number at the front in words ("yirmi beş", "bir buçuk", "yarım") or in figures with one
/// ("5 bin", "2 buçuk"): how many words it takes, and the number. Figures alone are left as typed.
fn number(w: &[String]) -> Option<(usize, f64)> {
    let unit = |w: &str| {
        ["bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz"].iter().position(|x| *x == w).map(|i| i + 1)
    };
    // ("friday on call": an English word, not ten)
    let ten = |w: &str| {
        if w == "on" && lang::english() {
            return None;
        }
        ["on", "yirmi", "otuz", "kirk", "elli", "altmis", "yetmis", "seksen", "doksan"].iter().position(|x| *x == w).map(|i| 10 * (i + 1))
    };
    let first = w.first()?.as_str();
    if first == "yarim" {
        return Some((1, 0.5));
    }
    let (mut total, mut cur, mut n) = (0.0, 0.0, 0);
    let figure = first.bytes().all(|b| b.is_ascii_digit()).then(|| first.parse::<f64>().ok()).flatten();
    if let Some(v) = figure {
        (cur, n) = (v, 1);
    }
    while let Some(x) = w.get(n).map(String::as_str) {
        let low = cur % 100.0;
        if let Some(t) = ten(x).filter(|_| low == 0.0 && figure.is_none()) {
            cur += t as f64;
        } else if let Some(u) = unit(x).filter(|_| cur % 10.0 == 0.0 && figure.is_none()) {
            cur += u as f64;
        } else if x == "yuz" && cur < 10.0 {
            cur = cur.max(1.0) * 100.0;
        } else if x == "bin" && cur < 1000.0 && total == 0.0 {
            (total, cur) = (cur.max(1.0) * 1000.0, 0.0);
        } else if x == "milyon" && n > 0 && total == 0.0 {
            (total, cur) = (cur * 1e6, 0.0);
        } else if x == "bucuk" && n > 0 {
            n += 1;
            return Some((n, total + cur + 0.5));
        } else {
            break;
        }
        n += 1;
    }
    (n > figure.is_some() as usize).then_some((n, total + cur))
}

// ---------- timer, reminder, calendar ----------

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Timer,
    Remind,
    Event,
}

const DAYS: &[&str] = &[
    "bugun", "yarin", "gunu", "gun", "haftaya", "pazartesi", "sali", "carsamba", "persembe", "cuma", "cumartesi", "pazar",
];
const PARTS: &[&str] = &["sabah", "ogle", "oglen", "aksam", "aksamustu", "gece", "ikindi"];

/// What the line asks for by name.
fn wanted(keys: &[String]) -> Option<Want> {
    let any = |starts: &[&str]| keys.iter().any(|k| starts.iter().any(|s| k.starts_with(s)));
    if lang::english() {
        let one = |of: &[&str]| keys.iter().any(|k| of.contains(&k.as_str()));
        if one(&["remind", "reminder", "alarm", "wake"]) || forget(keys, 0).is_some() {
            return Some(Want::Remind);
        } else if one(&["calendar", "event", "appointment", "meeting"]) || keys[0] == "schedule" {
            return Some(Want::Event);
        } else if one(&["timer", "countdown"]) {
            return Some(Want::Timer);
        }
    }
    if any(&["hatirlat", "unutma", "unutturma", "animsat", "uyandir"]) || keys.iter().any(|k| k == "uyar") {
        Some(Want::Remind)
    } else if any(&["takvim", "randevu", "toplanti"]) {
        Some(Want::Event)
    } else if any(&["sayac", "zamanlayici"]) {
        Some(Want::Timer)
    } else {
        None
    }
}

/// `keys` without the words at its ends that only say what to do with the rest. `timed`: a length
/// of time was named, so "tut" and "kur" are such words too.
fn bare(keys: &[String], timed: bool) -> std::ops::Range<usize> {
    if lang::english()
        && let Some(r) = bare_en(keys, timed)
    {
        return r;
    }
    const ASK: &[&str] = &["hatirlat", "unutma", "unutturma", "animsat", "takvim", "sayac", "zamanlayici"];
    let asks = |w: &str| ASK.iter().any(|a| w.starts_with(a)) || w == "alarm" || w == "uyar";
    let said = keys.iter().any(|w| asks(w));
    let weak = |w: &str| match w {
        "kur" | "tut" | "baslat" | "say" => said || timed,
        "yaz" | "ekle" | "koy" | "ayarla" | "diye" | "icin" | "bana" | "beni" => said,
        "lutfen" => true,
        _ => false,
    };
    let (mut lo, mut hi) = (0, keys.len());
    loop {
        if hi >= lo + 2 && keys[hi - 2] == "haber" && keys[hi - 1].starts_with("ver") {
            hi -= 2;
        } else if hi > lo && (asks(&keys[hi - 1]) || weak(&keys[hi - 1]) || timed && ["icin", "diye", "bana", "beni"].contains(&keys[hi - 1].as_str())) {
            hi -= 1;
        } else {
            break;
        }
    }
    while lo < hi && (asks(&keys[lo]) || ["bana", "beni", "lutfen"].contains(&keys[lo].as_str()) || timed && keys[lo] == "icin") {
        lo += 1;
    }
    lo..hi
}

/// "don't forget", from `at` on: where it ends.
fn forget(keys: &[String], at: usize) -> Option<usize> {
    (is(keys.get(at), &["don't", "dont"]) && is(keys.get(at + 1), &["forget"])).then_some(at + 2)
}

/// [`bare`] for English, where the request comes first: "remind me to …", "set a timer for …",
/// "add … to my calendar". `None`: nothing English was asked.
fn bare_en(keys: &[String], timed: bool) -> Option<std::ops::Range<usize>> {
    const ASK: &[&str] = &["remind", "reminder", "timer", "countdown", "alarm", "calendar", "event"];
    const ARTICLE: &[&str] = &["a", "an", "the", "my", "new", ""];
    let skip = |mut i: usize, of: &[&str]| {
        while is(keys.get(i), of) {
            i += 1;
        }
        i
    };
    let (mut lo, mut hi) = (skip(0, &["please", ""]), keys.len());
    let mut asked = false;
    let verb = is(keys.get(lo), &["set", "start", "add", "put", "create", "make", "schedule"]);
    if verb {
        let next = skip(lo + 1, ARTICLE);
        // "make tea" is what to do, "set a timer" and "add … to my calendar" are not
        if next == hi || is(keys.get(next), ASK) || keys.iter().any(|k| k == "calendar") || keys[lo] == "schedule" {
            (lo, asked) = (lo + 1, true);
        }
    }
    let start = skip(lo, ARTICLE);
    if let Some(n) = forget(keys, start) {
        (lo, asked) = (n, true);
    } else if is(keys.get(start), ASK) {
        (lo, asked) = (skip(start + 1, &["me", ""]), true);
    } else if start == hi {
        lo = hi;
    }
    if asked || timed {
        let link = skip(lo, &[""]);
        if is(keys.get(link), &["to", "that", "about", "for", "of", "called", "and"]) {
            lo = skip(link + 1, if keys[link] == "to" { &[""] } else { &["", "a", "an", "the"] });
        }
    }
    while hi > lo {
        let last = keys[hi - 1].as_str();
        let me = last == "me" && hi > lo + 1 && keys[hi - 2] == "remind";
        if last == "please" || last.is_empty() {
            hi -= 1;
        } else if me || ASK.contains(&last) && last != "event" {
            hi -= 1 + me as usize;
            asked = true;
            while hi > lo && is(keys.get(hi - 1), &["to", "on", "in", "a", "an", "the", "my", "and", "with", ""]) {
                hi -= 1;
            }
        } else if timed && ["for", "in", "and"].contains(&last) {
            hi -= 1;
        } else {
            break;
        }
    }
    (asked || timed && (lo, hi) != (0, keys.len())).then_some(lo..hi)
}

fn plan(words: &[&str], keys: &[String], c: Clock, k: &Known) -> Vec<Hit> {
    let want = wanted(keys);
    if let Some((r, secs)) = span(keys) {
        let rest = |v: &mut Vec<String>| {
            v.drain(r.clone());
        };
        let mut rk = keys.to_vec();
        rest(&mut rk);
        let mut rw: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        rest(&mut rw);
        // "yarın 15:00 toplantı 2 saat" is about tomorrow, not two hours from now.
        let dated = dated(&rw.iter().map(String::as_str).collect::<Vec<_>>(), &rk, c).is_some();
        if !dated {
            let name = cap(&rw[bare(&rk, true)].join(" "));
            return counted(secs, name, want, c, k);
        }
    }
    // "yarın 9'da toplantıyı haber ver"; after a length of time it is as much a timer's.
    let told = keys.windows(2).any(|w| w[0] == "haber" && w[1].starts_with("ver"));
    let want = if told { Some(Want::Remind) } else { want };
    let b = bare(keys, false);
    let (words, keys) = (&words[b.clone()], &keys[b]);
    if words.is_empty() {
        return Vec::new();
    }
    if let Some((day, time, name)) = dated(words, keys, c) {
        // "yarın hatırlat çöp"
        let left: Vec<&str> = name.split(' ').collect();
        let b = bare(&left.iter().map(|w| key(w)).collect::<Vec<_>>(), false);
        let name = if b.is_empty() { name.clone() } else { left[b].join(" ") };
        return planned(day, time, cap(&name), want, c);
    }
    if want == Some(Want::Remind) {
        // No time was said: the nearest usual ones.
        let name = cap(&words.join(" "));
        return remind::presets(c)[..3].iter().map(|p| reminder(p.1, &name, c)).collect();
    }
    Vec::new()
}

/// The line as a reminder and nothing else (Ctrl+Alt+H): what `read` makes of it once the word is
/// said, and the usual times for words it takes for something else.
pub fn read_reminder(line: &str, c: Clock) -> Vec<Hit> {
    let nothing = Known { apps: &[], used: &HashMap::new(), rates: None, stale: false, counting: false, playing: None };
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let ask = |what: &str| -> Vec<Hit> {
        let said = if lang::english() { format!("remind me to {what}") } else { format!("{what} hatırlat") };
        read(&said, c, &nothing).into_iter().filter(|h| matches!(h.act, Act::Remind { .. })).collect()
    };
    // "10 dk", "yarın 15:00": a time and nothing to say yet. A word put next to it is then all
    // there is to say.
    const WORD: &str = "Xx";
    let probe = if lang::english() { format!("{WORD} {line}") } else { format!("{line} {WORD}") };
    if ask(&probe).iter().any(|h| h.title == WORD) {
        return Vec::new();
    }
    let hits = ask(line);
    if hits.is_empty() {
        let name = cap(line);
        return remind::presets(c)[..3].iter().map(|p| reminder(p.1, &name, c)).collect();
    }
    hits
}

fn reminder(at: i64, name: &str, c: Clock) -> Hit {
    Hit {
        act: Act::Remind { at, name: name.into() },
        title: name.into(),
        sub: sayf!("Hatırlat · {}", "Reminder · {}", remind::when_name(at, c)),
    }
}

/// So long from now.
fn counted(secs: i64, name: String, want: Option<Want>, c: Clock, k: &Known) -> Vec<Hit> {
    let at = c.now + secs * 1000;
    let mut out = Vec::new();
    if (5..=DAY_SECS).contains(&secs) {
        let m = c.split(at).1;
        let what = if k.counting { say!("çalışan süreyi değiştirir", "replaces the running one").to_string() } else { sayf!("{} biter", "ends at {}", at_time((m / 60) as u8, (m % 60) as u8)) };
        let title = if name.is_empty() { length(secs) } else { format!("{name}, {}", length(secs)) };
        out.push(Hit { act: Act::Timer { secs, name: name.clone() }, title, sub: sayf!("Zamanlayıcı · {what}", "Timer · {what}") });
    }
    if !name.is_empty() && secs >= 60 {
        let r = reminder(at, &name, c);
        out.insert(if want == Some(Want::Remind) { 0 } else { out.len() }, r);
    }
    out
}

/// "1 saat 30 dakika"
fn length(secs: i64) -> String {
    let units = say!(["saat", "dakika", "saniye"], ["hour", "minute", "second"]);
    let s = |n| if lang::english() && n > 1 { "s" } else { "" };
    let parts = [secs / 3600, secs % 3600 / 60, secs % 60];
    parts.iter().zip(units).filter(|p| *p.0 > 0).map(|(n, u)| format!("{n} {u}{}", s(*n))).collect::<Vec<_>>().join(" ")
}

/// On a day, at a time.
fn planned(day: i64, time: Option<i64>, name: String, want: Option<Want>, c: Clock) -> Vec<Hit> {
    let at = c.at(day, time.unwrap_or(remind::MORNING));
    let when = match time {
        Some(_) => remind::when_name(at, c),
        None => sayf!("{}, tüm gün", "{}, all day", remind::day_name(at, c)),
    };
    let t = time.map_or_else(|| when::ALL_DAY.to_string(), |m| format!("{:02}:{:02}", m / 60, m % 60));
    let mut out = vec![Hit {
        act: Act::Event(Entry { day, t, text: name.clone() }),
        title: name.clone(),
        sub: sayf!("Takvim · {when}", "Calendar · {when}"),
    }];
    if at > c.now {
        out.insert(if want == Some(Want::Remind) { 0 } else { 1 }, reminder(at, &name, c));
    }
    out
}

/// The first length of time in the line ("10 dakikaya", "1 saat 30 dk", "yarım saat sonra") and
/// its seconds.
fn span(keys: &[String]) -> Option<(std::ops::Range<usize>, i64)> {
    (0..keys.len()).find_map(|from| {
        let (mut i, mut secs, mut last) = (from, 0.0, f64::MAX);
        // The biggest unit first, each once.
        while let Some((n, v, unit)) = amount(&keys[i..]).filter(|a| a.2 < last) {
            (i, secs, last) = (i + n, secs + v * unit, unit);
        }
        if i == from || is(keys.get(i), &["once", "kala"]) {
            return None;
        }
        while is(keys.get(i), &["sonra", "sonraya", "icinde", "boyunca"]) {
            i += 1;
        }
        Some((from..i, secs.round() as i64))
    })
}

/// "10 dk", "10dk", "bir buçuk saatlik", "1,5 saat": words taken, the number, seconds in the unit.
fn amount(w: &[String]) -> Option<(usize, f64, f64)> {
    let first = w.first()?;
    if let Some((n, v)) = number(w) {
        return Some((n + 1, v, unit(w.get(n)?)?));
    }
    let end = first.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ','))).unwrap_or(first.len());
    let v: f64 = first[..end].replace(',', ".").parse().ok()?;
    if end < first.len() { Some((1, v, unit(&first[end..])?)) } else { Some((2, v, unit(w.get(1)?)?)) }
}

fn unit(w: &str) -> Option<f64> {
    const UNITS: &[(&str, f64)] = &[
        ("saat", 3600.0), ("dakika", 60.0), ("dakka", 60.0), ("saniye", 1.0), ("dak", 60.0), ("dk", 60.0), ("sn", 1.0), ("sa", 3600.0),
    ];
    const ENDS: &[&str] = &["", "ya", "ye", "a", "e", "lik", "ligina", "ligine", "da", "de", "ta", "te"];
    UNITS.iter().find(|(u, _)| w.strip_prefix(u).is_some_and(|r| ENDS.contains(&r.trim_start_matches('\'')))).map(|u| u.1)
}

/// The day (today or tomorrow when only a time is said), the minutes of it, and what remains.
/// The calendar's reader (`core::when`) does the work; it looks at the ends of a line only, so
/// a time in the middle is brought to it.
fn dated(words: &[&str], keys: &[String], c: Clock) -> Option<(i64, Option<i64>, String)> {
    const NONE: i64 = i64::MIN / 4;
    let (today, now) = c.split(c.now);
    let line = clear(words, keys);
    let words: Vec<&str> = line.iter().map(String::as_str).collect();
    let parse = |w: &[&str]| {
        let e = when::parse(&w.join(" "), today, NONE, now)?;
        let time = e.t.split_once(':').and_then(|(h, m)| Some(h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?));
        let day = (e.day != NONE).then_some(e.day);
        (day.is_some() || time.is_some()).then_some((day, time, e.text))
    };
    // As it is, else from some word on, with what stood before put back in front.
    let look = |w: &[&str]| {
        parse(w).or_else(|| {
            (1..w.len()).find_map(|i| {
                let (d, t, text) = parse(&w[i..])?;
                w.join(" ").ends_with(&text).then(|| (d, t, format!("{} {text}", w[..i].join(" "))))
            })
        })
    };
    let (mut day, mut time, mut name) = look(&words)?;
    if day.is_none() || time.is_none() {
        let left: Vec<&str> = name.split(' ').collect();
        if let Some((d, t, rest)) = look(&left).filter(|m| (day.is_none() || m.0.is_none()) && (time.is_none() || m.1.is_none())) {
            let rest = rest.to_string();
            (day, time) = (day.or(d), time.or(t));
            name = rest;
        }
    }
    let day = day.unwrap_or(if time.is_some_and(|t| t <= now) { today + 1 } else { today });
    Some((day, time, name))
}

/// The line with its times the way `core::when` reads them: "akşam yedide" as "aksam 7'de", "9da"
/// as "9'da", "yarın akşam" as "yarin aksam 8", "bu akşam" as today's.
fn clear(words: &[&str], keys: &[String]) -> Vec<String> {
    const ENDS: &[&str] = &["de", "da", "te", "ta"];
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < keys.len() {
        let w = keys[i].as_str();
        let before = i.checked_sub(1).and_then(|j| keys.get(j));
        let part = is(before, PARTS) || is(before, &["saat"]) || i > 1 && keys[i - 2] == "ogleden" && keys[i - 1] == "sonra";
        let day = is(before, DAYS);
        if w == "bu" && is(keys.get(i + 1), PARTS) {
            out.push("bugun".into());
            i += 1;
            continue;
        }
        // "yedide", "on birde", "yedi buçukta"
        if part || day {
            let base = |w: &str| ENDS.iter().find_map(|e| w.strip_suffix(e)).map(str::to_string);
            let hour = |w: &[String]| number(w).filter(|(_, v)| (1.0..24.0).contains(v) && v.fract() == 0.0);
            // the last word of the number carries the ending
            let ended = (1..=2).rev().find_map(|n| {
                let mut w = keys.get(i..i + n)?.to_vec();
                let l = base(&w[n - 1])?;
                w[n - 1] = l;
                hour(&w).filter(|h| h.0 == n).map(|h| (n, format!("{}'de", h.1)))
            });
            let half = hour(&keys[i..])
                .filter(|h| is(keys.get(i + h.0), &["bucukta"]) || part)
                .map(|h| (h.0, format!("{}", h.1)));
            if let Some((n, t)) = ended.or(half) {
                if !part {
                    out.push("saat".into());
                }
                out.push(t);
                i += n;
                continue;
            }
        }
        // "9da", "14:30da"
        if let Some(e) = w.rfind(|c: char| c.is_ascii_digit()).map(|e| e + 1)
            && w[..e].bytes().all(|b| b.is_ascii_digit() || matches!(b, b':' | b'.'))
            && ENDS.contains(&&w[e..])
        {
            out.push(format!("{}'{}", &w[..e], &w[e..]));
            i += 1;
            continue;
        }
        out.push(words[i].into());
        // A part of the day stands for an hour of it, unless one follows ("yarın akşam 9'da") or it
        // belongs to what comes next ("yarın akşam yemeği").
        let next = keys.get(i + 1);
        let hour_next = is(next, &["saat"])
            || next.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            || next.is_some_and(|n| number(std::slice::from_ref(n)).is_some() || ENDS.iter().any(|e| n.strip_suffix(e).is_some_and(|b| number(&[b.to_string()]).is_some())));
        if (day || is(before, &["bu"])) && !hour_next && !next.is_some_and(|n| ["yeme", "namaz", "kahvalti"].iter().any(|s| n.starts_with(s))) {
            let h = match w {
                "sabah" => "9",
                "ogle" | "oglen" => "12",
                "aksam" => "8",
                "gece" => "11",
                "ikindi" => "3",
                _ => "",
            };
            if !h.is_empty() {
                out.push(h.into());
            }
        }
        i += 1;
    }
    out.retain(|w| !w.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use adacik_core::calendar::days_from_civil;

    /// Wednesday 2026-12-30, 14:00 in Turkey.
    fn clock() -> Clock {
        let c = Clock { now: 0, off: 180 };
        Clock { now: c.at(days_from_civil(2026, 12, 30), 14 * 60), off: 180 }
    }

    fn read_all(line: &str) -> Vec<Hit> {
        let apps: Vec<App> = ["Google Chrome", "Hesap Makinesi", "Not Defteri", "Spor", "Spotify", "7-Zip File Manager"]
            .iter()
            .map(|n| App { name: n.to_string(), id: n.to_string() })
            .collect();
        let used = HashMap::from([("Spotify".to_string(), Used { n: 3, at: 0 })]);
        let rates: Rates = [("USD", 1.0), ("TRY", 40.0), ("EUR", 0.5)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        read(line, clock(), &Known { apps: &apps, used: &used, rates: Some(&rates), stale: false, counting: false, playing: Some(true) })
    }

    /// The first row, in short.
    fn first(line: &str) -> String {
        let hits = read_all(line);
        let Some(h) = hits.first() else { return String::new() };
        match &h.act {
            Act::Open(a) => format!("open {a}"),
            Act::Copy(_) => format!("= {}", h.title),
            Act::Wait => "wait".into(),
            Act::Timer { secs, name } => format!("timer {secs} {name}"),
            Act::Remind { at, name } => format!("remind {} | {name}", remind::when_name(*at, clock())),
            Act::Event(e) => {
                let at = remind::day_name(clock().at(e.day, 0), clock());
                format!("event {at} {} | {}", e.t, e.text)
            }
            Act::Note(t) => format!("note {t}"),
            Act::Media(m) => format!("media {m:?}"),
            Act::Web(u) => format!("web {u}"),
        }
    }

    /// The English lines, with the rows and the names they get.
    #[test]
    fn asked_in_english() {
        for (line, want) in [
            ("10 min tea", "timer 600 Tea"),
            ("set a timer for 10 minutes", "timer 600 "),
            ("set a 10 minute timer for the pasta", "timer 600 Pasta"),
            ("half an hour", "timer 1800 "),
            ("1h30m study", "timer 5400 Study"),
            ("in 15 minutes join the meeting", "timer 900 Join the meeting"),
            ("remind me to call mom tomorrow at 7 pm", "remind Tomorrow 19:00 | Call mom"),
            ("remind me in 20 minutes to turn off the oven", "remind Today 14:20 | Turn off the oven"),
            ("call mom tonight remind me", "remind Today 20:00 | Call mom"),
            ("tomorrow morning remind me to take out the bin", "remind Tomorrow 09:00 | Take out the bin"),
            ("wake me up at 7 am", "remind Tomorrow 07:00 | Wake me up"),
            ("don't forget to pay the bill on friday", "remind Friday 09:00 | Pay the bill"),
            ("tomorrow 3 pm dentist", "event Tomorrow 15:00 | Dentist"),
            ("dentist tomorrow 3pm", "event Tomorrow 15:00 | Dentist"),
            ("add dentist friday at 3 to my calendar", "event Friday 15:00 | Dentist"),
            ("schedule lunch with Ann for friday 12:30", "event Friday 12:30 | Lunch with Ann"),
            ("meeting tomorrow afternoon", "event Tomorrow 15:00 | Meeting"),
            ("team meeting jan 15 at 10 am", "event 15 January 2027 10:00 | Team meeting"),
            ("open spotify", "open Spotify"),
            ("spo", "open Spotify"),
            ("pause the music", "media Pause"),
            ("next song", "media Next"),
            ("note buy milk", "note Buy milk"),
            ("take a note: call the bank tomorrow", "note Call the bank tomorrow"),
            ("50 dollars to euros", "= €25.00"),
            ("12% of 80", "= 9.6"),
            ("what is 20 percent of 250?", "= 50"),
            ("1,250.5*2", "= 2,501"),
            ("3 times 4", "= 12"),
            ("5 km to mi", "= 3.1069 mi"),
            ("5 miles to km", "= 8.0467 km"),
            ("150 pounds to kg", "= 68.0389 kg"),
            ("ideas for the summer", "note Ideas for the summer"),
            // Turkish goes on working
            ("yarın 15:00 dişçi", "event Tomorrow 15:00 | Dişçi"),
            ("10 dk çay", "timer 600 Çay"),
        ] {
            assert_eq!(lang::in_english(|| first(line)), want, "{line}");
        }
        let hits = lang::in_english(|| read_all("10 min tea"));
        assert_eq!((hits[0].title.as_str(), hits[0].sub.as_str()), ("Tea, 10 minutes", "Timer · ends at 14:10"));
        assert_eq!((hits[1].title.as_str(), hits[1].sub.as_str()), ("Tea", "Reminder · Today 14:10"));
        assert_eq!(hits[2].act, Act::Note("10 min tea".into()));
    }

    #[test]
    fn the_web() {
        for (line, want) in [
            ("yt lofi müzik", "web https://www.youtube.com/results?search_query=lofi%20m%C3%BCzik"),
            ("gh slint", "web https://github.com/search?q=slint"),
            ("github.com/slint-ui/slint", "web https://github.com/slint-ui/slint"),
            ("https://ornek.com.tr", "web https://ornek.com.tr"),
            // not addresses
            ("3.5", "note 3.5"),
            ("rapor.docx", "note Rapor.docx"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        let last = |l: &str| read_all(l).pop().unwrap();
        assert_eq!(last("yaz için fikirler").act, Act::Web("https://www.google.com/search?q=yaz%20i%C3%A7in%20fikirler".into()));
        // an appointment is no search
        assert!(!matches!(last("yarın 15:00 dişçi").act, Act::Web(_)));
    }

    #[test]
    fn days_counted() {
        // the clock stands at Wednesday, 30 December 2026
        for (line, want) in [
            ("bugün + 90", "= 30 Mart 2027 Salı"),
            ("bugün+90 gün", "= 30 Mart 2027 Salı"),
            ("3 hafta sonra", "= 20 Ocak 2027 Çarşamba"),
            ("45 gün önce", "= 15 Kasım 2026 Pazar"),
            ("2 ay sonra", "= 28 Şubat 2027 Pazar"),
            ("yılbaşına kaç gün kaldı", "= 2 gün"),
            ("1 mayısa kaç gün var", "= 122 gün"),
            ("1 Mayıs 2027'ye kaç gün", "= 122 gün"),
            ("23 nisan kaç gün", "= 114 gün"),
            ("cumaya kaç gün", "= 2 gün"),
            ("1 ocağa kadar kaç gün var", "= 2 gün"),
            // still what they were
            ("3 gün sonra kargo", "event Cumartesi Tüm gün | Kargo"),
            ("20 dk sonra", "timer 1200 "),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        for (line, want) in [
            ("today + 90 days", "= Tuesday, 30 March 2027"),
            ("45 days ago", "= Sunday, 15 November 2026"),
            ("days until may 1", "= 122 days"),
            ("how many days until new year", "= 2 days"),
        ] {
            assert_eq!(lang::in_english(|| first(line)), want, "{line}");
        }
    }

    #[test]
    fn timers() {
        for (line, want) in [
            ("10 dk çay", "timer 600 Çay"),
            ("çay 10 dakika", "timer 600 Çay"),
            ("10 dakikaya çay", "timer 600 Çay"),
            ("çayı koydum 10 dakikaya haber ver", "timer 600 Çayı koydum"),
            ("makarna için sekiz dakika tut", "timer 480 Makarna"),
            ("yarım saat sonra fırına bak", "timer 1800 Fırına bak"),
            ("bir buçuk saatlik sayaç başlat", "timer 5400 "),
            ("20 dk", "timer 1200 "),
            ("20dk", "timer 1200 "),
            ("1 saat 30 dk ders", "timer 5400 Ders"),
            ("yirmi beş dakika", "timer 1500 "),
            ("1,5 saat", "timer 5400 "),
            ("90 saniye", "timer 90 "),
            ("15 dk sonra toplantıya gir", "timer 900 Toplantıya gir"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        let hits = read_all("10 dk çay");
        assert_eq!((hits[0].title.as_str(), hits[0].sub.as_str()), ("Çay, 10 dakika", "Zamanlayıcı · 14:10’da biter"));
        assert_eq!((hits[1].title.as_str(), hits[1].sub.as_str()), ("Çay", "Hatırlat · Bugün 14:10"));
        assert_eq!(hits[2].act, Act::Note("10 dk çay".into()));
        assert_eq!(hits.len(), 3);
    }

    #[test]
    fn only_a_reminder() {
        let rows = |l: &str| -> Vec<String> {
            let row = |h: &Hit| match &h.act {
                Act::Remind { at, name } => format!("{} | {name}", remind::when_name(*at, clock())),
                a => panic!("{a:?}"),
            };
            read_reminder(l, clock()).iter().map(row).collect()
        };
        assert_eq!(rows("yarın 15:00 dişçi"), ["Yarın 15:00 | Dişçi"]);
        assert_eq!(rows("10 dk sonra çayı kapat"), ["Bugün 14:10 | Çayı kapat"]);
        assert_eq!(rows("yarın 9da ilaç iç hatırlat"), ["Yarın 09:00 | İlaç iç"]);
        // Without a time the usual ones; a program's name or a sum is only words here.
        assert_eq!(rows("faturayı öde").len(), 3);
        assert_eq!(rows("spotify")[0].split(" | ").nth(1), Some("Spotify"));
        assert_eq!(rows("12*3").len(), 3);
        assert_eq!(lang::in_english(|| rows("tomorrow 3 pm dentist")), ["Tomorrow 15:00 | Dentist"]);
        assert!(lang::in_english(|| rows("tomorrow 3 pm")).is_empty());
        assert!(rows("  ").is_empty() && rows("10 dk").is_empty() && rows("yarın 15:00").is_empty());
    }

    #[test]
    fn reminders() {
        for (line, want) in [
            ("10 dk sonra çayı kapat hatırlat", "remind Bugün 14:10 | Çayı kapat"),
            ("yarın akşam yedide annemi aramayı unutturma", "remind Yarın 19:00 | Annemi aramayı"),
            ("annemi yarın 19:00 ara hatırlat", "remind Yarın 19:00 | Annemi ara"),
            ("cuma günü faturayı yatırmam gerek hatırlat", "remind Cuma 09:00 | Faturayı yatırmam gerek"),
            ("yrn 9da ilac ic htrlat", "remind Yarın 09:00 | İlac ic"),
            ("bana yarın sabah çöpü çıkarmayı hatırlat", "remind Yarın 09:00 | Çöpü çıkarmayı"),
            ("bu akşam ilaç hatırlat", "remind Bugün 20:00 | İlaç"),
            ("saat 18:30 ilaç hatırlat", "remind Bugün 18:30 | İlaç"),
            ("yarın hatırlat çöp", "remind Yarın 09:00 | Çöp"),
            ("saat 7de uyandır", "remind Yarın 07:00 | Uyandır"),
            ("yarın 9da toplantıyı haber ver", "remind Yarın 09:00 | Toplantıyı"),
            ("30 saat sonra kargo", "remind Perşembe 20:00 | Kargo"),
        ] {
            // Tomorrow is a Thursday, and it is called that by nobody.
            assert_eq!(first(line), want.replace("Perşembe", "Yarın"), "{line}");
        }
        // Without a time: three to choose from.
        let hits = read_all("çöpü çıkar hatırlat");
        assert!(hits[..3].iter().all(|h| matches!(&h.act, Act::Remind { name, .. } if name == "Çöpü çıkar")));
    }

    #[test]
    fn calendar() {
        for (line, want) in [
            ("yarın 15:00 dişçi", "event Yarın 15:00 | Dişçi"),
            ("dişçi yarın 15:00", "event Yarın 15:00 | Dişçi"),
            ("yarın dişçi 15:00", "event Yarın 15:00 | Dişçi"),
            ("haftaya salı 14:30 dişçi randevum var", "event Salı 14:30 | Dişçi randevum var"),
            ("15 ocakta saat 10da toplantı takvime yaz", "event 15 Ocak 2027 10:00 | Toplantı"),
            ("öbür gün öğlen kargoyu al", "event Cuma 12:00 | Kargoyu al"),
            ("cuma günü pazar alışverişi", "event Cuma Tüm gün | Pazar alışverişi"),
            ("yarın akşam yemeği hazırla", "event Yarın Tüm gün | Akşam yemeği hazırla"),
            ("yarın yedi buçukta kahvaltı", "event Yarın 07:30 | Kahvaltı"),
            ("yarın on birde spor", "event Yarın 11:00 | Spor"),
            ("yarın rapor yaz", "event Yarın Tüm gün | Rapor yaz"),
            ("yarın 15:00 toplantı 2 saat", "event Yarın 15:00 | Toplantı 2 saat"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        let hits = read_all("yarın 15:00 dişçi");
        assert_eq!((hits[0].sub.as_str(), hits[1].sub.as_str()), ("Takvim · Yarın 15:00", "Hatırlat · Yarın 15:00"));
    }

    #[test]
    fn sums_and_money() {
        for (line, want) in [
            ("250*1,2", "= 300"),
            ("250 nin yüzde 18i kaç", "= 45"),
            ("250'nin yüzde 18'i", "= 45"),
            ("250'nin %18'i kaç", "= 45"),
            ("5 artı 3", "= 8"),
            ("yüz bölü dört kaç eder", "= 25"),
            ("745/3", "= 248,333333333"),
            ("12-5", "= 7"),
            ("5 km kaç mil", "= 3,1069 mil"),
            ("50 dolar kaç lira", "= ₺2.000"),
            ("50 dolar", "= ₺2.000"),
            ("yüz euro ne kadar eder", "= ₺8.000"),
            ("2000 lirayla kaç dolar alırım", "= $50,00"),
            ("5 bin dolar", "= ₺200.000"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        assert_eq!(read_all("50 dolar")[1].act, Act::Note("50 dolar".into()));
        assert_eq!(read_all("250*1,2").len(), 1);
        // A plain number or a date is nothing to work out.
        for line in ["5", "1.250", "2026-12-30", "7-zip"] {
            assert!(!first(line).starts_with('='), "{line}: {}", first(line));
        }
        let none = HashMap::new();
        let old: Rates = [("USD", 1.0), ("TRY", 40.0)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let k = Known { apps: &[], used: &none, rates: Some(&old), stale: true, counting: false, playing: None };
        assert_eq!(read("50 dolar", clock(), &k)[0].sub, "1 USD = ₺40,00 (çevrimdışı) · Kopyala");
        let k = Known { apps: &[], used: &none, rates: None, stale: false, counting: false, playing: None };
        assert_eq!(read("50 dolar", clock(), &k)[0].act, Act::Wait);
    }

    #[test]
    fn programs_and_notes() {
        for (line, want) in [
            ("spo", "open Spotify"),
            ("spor", "open Spor"),
            ("spotify aç", "open Spotify"),
            ("Spotify'ı aç", "open Spotify"),
            ("hesap makinesini açsana", "open Hesap Makinesi"),
            ("chrome", "open Google Chrome"),
            ("not defteri", "open Not Defteri"),
            ("not süt al", "note Süt al"),
            ("not 50 dolar", "note 50 dolar"),
            ("not al: süt, ekmek", "note Süt, ekmek"),
            ("süt ekmek yumurta alınacak diye not al", "note Süt ekmek yumurta alınacak"),
            ("hesap makinası", "open Hesap Makinesi"),
            ("hesapp makinesi", "open Hesap Makinesi"),
            ("krom", "open Google Chrome"),
            ("spora git", "note Spora git"),
            ("ikinci el bisiklet bak", "note İkinci el bisiklet bak"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
        assert!(read_all("").is_empty() && read_all("  ").is_empty());
        // an address keeps its small first letter
        assert_eq!(read_all("https://a.example/x").last().map(|h| h.act.clone()), Some(Act::Note("https://a.example/x".into())));
        // Said to be opened: not a note as well.
        assert_eq!(read_all("spotify aç").len(), 1);
        assert_eq!(read_all("spo").last().map(|h| h.act.clone()), Some(Act::Note("Spo".into())));
    }

    #[test]
    fn the_player() {
        for (line, want) in [
            ("müziği durdur", "media Pause"),
            ("sıradaki şarkıya geç", "media Next"),
            ("önceki şarkıya geç", "media Prev"),
            ("şarkıyı geç", "media Next"),
            // plays already
            ("müziği başlat", "note Müziği başlat"),
            ("müzik öğretmenini ara", "note Müzik öğretmenini ara"),
        ] {
            assert_eq!(first(line), want, "{line}");
        }
    }

    #[test]
    fn odd_lines_do_not_break_it() {
        for line in ["'", "’", "%", "yüzde", "not", "aç", "saat", "bu akşam", "on", "buçuk", "9da", "haber ver", "hatırlat", "10 dk", "ı'", "🙂 10 dk", "1.2.3 dk"] {
            read_all(line);
        }
        read_all(&"yarın 10 dk ".repeat(200));
    }
}
