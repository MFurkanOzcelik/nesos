//! main.js `lyrics:get` (lrclib.net). The exact-match endpoint misses many songs (artist written
//! "A ve B" vs "A, B", "(feat. X)" in the title, slightly different durations), so on a miss
//! lrclib's search is asked with up to three queries and the closest match is picked with the
//! reference's scoring.
//!
//! Only the title, the artist and the duration go out (the settings line says so). Nothing is
//! cached here: the UI keeps the lyrics of the current song only.

use std::collections::HashMap;
use std::time::Duration;

use adacik_core::event::Lyrics;
use serde_json::Value;

use crate::http::{self, encode_component};

/// main.js `lrclib()`: 9 s per request, its own User-Agent (lrclib asks clients to identify).
const TIMEOUT: Duration = Duration::from_secs(9);
const USER_AGENT: &str = "Nesos/1.1 (desktop lyrics)";

// ---------- text helpers (normTxt, cleanTitle, splitArtists, parseLrc) ----------

/// A letter with its accent removed, for the Latin letters NFKD splits into base + mark (what
/// `normalize('NFKD').replace(/[̀-ͯ]/g, '')` does). Letters without a decomposition
/// (ø, æ, ß, ı, ł) stay as they are, like in the reference.
fn strip_accent(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' => 'h',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// main.js `normTxt`: Turkish lower case, accents off, `ı` -> `i`, every run of non-letters /
/// non-digits -> one space, trimmed.
pub fn norm_txt(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars() {
        // toLocaleLowerCase('tr-TR'): I -> ı, İ -> i
        let lower: Vec<char> = match c {
            'I' => vec!['ı'],
            'İ' => vec!['i'],
            c => c.to_lowercase().collect(),
        };
        for l in lower {
            if ('\u{300}'..='\u{36f}').contains(&l) {
                continue;
            }
            let l = match strip_accent(l) {
                'ı' => 'i',
                l => l,
            };
            if l.is_alphanumeric() {
                if gap && !out.is_empty() {
                    out.push(' ');
                }
                gap = false;
                out.push(l);
            } else {
                gap = true;
            }
        }
    }
    out
}

const TAG_WORDS: [&str; 12] =
    ["feat", "ft.", "with", "remaster", "official", "video", "audio", "lyric", "live", "version", "edit", "prod"];

/// main.js `cleanTitle`: drops "(feat. X)" / "[Official Video]" style groups, a trailing
/// " - Remastered 2011" / " - Single" / " - Radio Edit", and a bare " feat. X" tail.
pub fn clean_title(t: &str) -> String {
    let s = drop_tag_groups(t);
    let s = drop_dash_suffix(&s);
    let s = drop_feat_tail(&s);
    s.trim().to_string()
}

/// `/\s*[\(\[][^\)\]]*(feat|ft\.|with|...)[^\)\]]*[\)\]]/gi`
fn drop_tag_groups(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut i = 0; // copied up to here
    let mut j = 0;
    while j < b.len() {
        if b[j] == b'(' || b[j] == b'[' {
            if let Some(off) = b[j + 1..].iter().position(|&c| c == b')' || c == b']') {
                let close = j + 1 + off;
                let inner = t[j + 1..close].to_lowercase();
                if TAG_WORDS.iter().any(|w| inner.contains(w)) {
                    // the whitespace right before the group goes too
                    let mut start = j;
                    while start > i && t[..start].ends_with(char::is_whitespace) {
                        start -= t[..start].chars().next_back().map_or(1, char::len_utf8);
                    }
                    out.push_str(&t[i..start]);
                    i = close + 1;
                    j = close + 1;
                    continue;
                }
            }
        }
        j += 1;
    }
    out.push_str(&t[i..]);
    out
}

/// `/\s+-\s+(.*remaster.*|official.*|.*version|single|radio edit)$/i` (leftmost match). How much
/// whitespace `\s+` takes after the dash does not change any of the five tests, so the rest is
/// looked at with its leading whitespace trimmed.
fn drop_dash_suffix(s: &str) -> String {
    for (k, _) in s.match_indices('-') {
        let (before, after) = (&s[..k], &s[k + 1..]);
        if !before.ends_with(char::is_whitespace) || !after.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = after.trim_start().to_lowercase();
        if rest.contains("remaster")
            || rest.starts_with("official")
            || rest.ends_with("version")
            || rest == "single"
            || rest == "radio edit"
        {
            return before.trim_end().to_string();
        }
    }
    s.to_string()
}

/// `/\s+(feat|ft)\.?\s.+$/i` (leftmost match). The keywords are ASCII, so comparing characters
/// ASCII-case-insensitively is exactly what `/i` does here.
fn drop_feat_tail(s: &str) -> String {
    let c: Vec<(usize, char)> = s.char_indices().collect();
    let at = |i: usize, w: &str| w.chars().enumerate().all(|(n, x)| c.get(i + n).is_some_and(|y| y.1.eq_ignore_ascii_case(&x)));
    let mut i = 0;
    while i < c.len() {
        if !c[i].1.is_whitespace() {
            i += 1;
            continue;
        }
        // a run of whitespace: the match, if any, starts at its first character
        let mut k = i;
        while k < c.len() && c[k].1.is_whitespace() {
            k += 1;
        }
        let word = if at(k, "feat") { 4 } else if at(k, "ft") { 2 } else { 0 };
        if word > 0 {
            let mut m = k + word;
            if c.get(m).is_some_and(|x| x.1 == '.') {
                m += 1;
            }
            // `\s.+$`: one whitespace, then at least one more character
            if c.get(m).is_some_and(|x| x.1.is_whitespace()) && m + 1 < c.len() {
                return s[..c[i].0].to_string();
            }
        }
        i = k;
    }
    s.to_string()
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// main.js `splitArtists`: on `, & + / ;` and the words "ve", "and", "x", "with" and the prefixes
/// "feat", "ft" (JS `\b` is ASCII-only, so it is here too).
pub fn split_artists(a: &str) -> Vec<String> {
    let b = a.as_bytes();
    let lower = a.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let boundary_before = |i: usize| i == 0 || !is_word(b[i - 1]);
    let boundary_after = |i: usize| i >= b.len() || !is_word(b[i]);
    let word_at = |i: usize, w: &str| lb[i..].starts_with(w.as_bytes());
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let len = if b",&+/;".contains(&b[i]) {
            1
        } else if boundary_before(i) {
            let whole = |w: &str| (word_at(i, w) && boundary_after(i + w.len())).then_some(w.len());
            let prefix = |w: &str| {
                word_at(i, w).then(|| w.len() + usize::from(lb.get(i + w.len()) == Some(&b'.')))
            };
            whole("ve").or_else(|| whole("and")).or_else(|| whole("x")).or_else(|| prefix("feat")).or_else(|| prefix("ft")).or_else(|| whole("with")).unwrap_or(0)
        } else {
            0
        };
        if len > 0 {
            parts.push(&a[start..i]);
            i += len;
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&a[start..]);
    parts.into_iter().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// main.js `parseLrc`: every `[m:ss.xx]` tag of a line gives that line at that time; lines
/// without words are dropped; sorted by time (stable, like Array.sort).
pub fn parse_lrc(text: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for l in text.split('\n') {
        let mut tags = Vec::new();
        let mut words = String::new();
        let mut rest = l;
        while let Some(o) = rest.find('[') {
            words.push_str(&rest[..o]);
            let after = &rest[o + 1..];
            let Some(c) = after.find(']') else {
                words.push_str(&rest[o..]);
                rest = "";
                break;
            };
            if let Some(t) = lrc_time(&after[..c]) {
                tags.push(t);
            }
            rest = &after[c + 1..];
        }
        words.push_str(rest);
        let words = words.trim();
        if words.is_empty() {
            continue;
        }
        for t in tags {
            out.push((t, words.to_string()));
        }
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// `(\d+):(\d+(?:\.\d+)?)` -> seconds.
fn lrc_time(tag: &str) -> Option<f64> {
    let (m, s) = tag.split_once(':')?;
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit());
    if !digits(m) {
        return None;
    }
    let ok = match s.split_once('.') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(s),
    };
    if !ok {
        return None;
    }
    Some(m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?)
}

// ---------- matching ----------

fn str_of<'a>(x: &'a Value, k: &str) -> &'a str {
    x.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The reference's score for one search hit; `None` when the title does not match at all.
fn score(x: &Value, nt: &str, na: &[String], dur: f64) -> Option<i32> {
    if x.get("instrumental").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let xt = norm_txt(&clean_title(str_of(x, "trackName")));
    let xa = norm_txt(str_of(x, "artistName"));
    let mut sc = if xt == nt {
        50
    } else if xt.contains(nt) || nt.contains(xt.as_str()) {
        25
    } else {
        return None; // title must match
    };
    let hits = na.iter().filter(|a| !a.is_empty() && xa.contains(a.as_str())).count() as i32;
    if hits == 0 {
        sc -= 40;
    }
    sc += hits * 15;
    let xd = x.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
    if dur > 0.0 && xd != 0.0 {
        let dd = (xd - dur).abs();
        sc += if dd <= 2.0 {
            20
        } else if dd <= 6.0 {
            10
        } else if dd <= 15.0 {
            0
        } else {
            -30
        };
    }
    sc += if !str_of(x, "syncedLyrics").is_empty() {
        30
    } else if !str_of(x, "plainLyrics").is_empty() {
        5
    } else {
        -100
    };
    Some(sc)
}

/// The best hit, only when its score is positive (`best && bs > 0`). Ties keep the first seen.
fn pick<'a>(hits: &'a [Value], title: &str, artist: &str, dur: f64) -> Option<&'a Value> {
    let nt = norm_txt(&clean_title(title));
    let na: Vec<String> = split_artists(artist).iter().map(|a| norm_txt(a)).collect();
    let mut best = None;
    let mut bs = i32::MIN;
    for x in hits {
        if let Some(sc) = score(x, &nt, &na, dur)
            && sc > bs
        {
            bs = sc;
            best = Some(x);
        }
    }
    best.filter(|_| bs > 0)
}

/// main.js turns the chosen hit into `{ lines, synced }`.
fn to_lyrics(x: &Value) -> Lyrics {
    let synced = str_of(x, "syncedLyrics");
    if !synced.is_empty() {
        return Lyrics { lines: parse_lrc(synced), synced: true };
    }
    let plain = str_of(x, "plainLyrics");
    Lyrics {
        lines: plain.split('\n').map(str::trim).filter(|s| !s.is_empty()).map(|s| (-1.0, s.to_string())).collect(),
        synced: false,
    }
}

/// `lrclib(path, params)`: empty / missing params are left out; any failure is `None`.
fn lrclib(c: &http::Client, path: &str, params: &[(&str, &str)]) -> Option<Value> {
    let q: Vec<String> = params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", encode_component(v)))
        .collect();
    let url = format!("https://lrclib.net/api/{path}{}{}", if q.is_empty() { "" } else { "?" }, q.join("&"));
    match c.get_json(&url, TIMEOUT) {
        Ok(v) => Some(v),
        // 404 is lrclib's "no such track"; everything else is worth a log line (no URL: it
        // carries what is playing)
        Err(http::Error::Status(404)) => None,
        Err(e) => {
            crate::weather::log("lyrics", &e);
            None
        }
    }
}

/// Blocking lookup (main.js `findLyrics` + `lyrics:get`). Empty lines when nothing matched or
/// the network failed.
pub fn find(title: &str, artist: &str, dur: f64) -> Lyrics {
    let Ok(c) = http::Client::new(USER_AGENT) else { return Lyrics::default() };
    let ct = clean_title(title);
    let arts = split_artists(artist);
    let main = arts.first().map_or(artist, String::as_str);
    let d = if dur > 0.0 { format!("{}", (dur + 0.5).floor() as i64) } else { String::new() };
    if let Some(x) = lrclib(&c, "get", &[("track_name", title), ("artist_name", artist), ("duration", &d)])
        && (!str_of(&x, "syncedLyrics").is_empty() || !str_of(&x, "plainLyrics").is_empty())
    {
        return to_lyrics(&x);
    }
    // id -> hit, in first-seen order (a Map in the reference)
    let mut order: Vec<i64> = Vec::new();
    let mut seen: HashMap<i64, Value> = HashMap::new();
    let all = arts.join(" ");
    let q = format!("{ct} {all}");
    let queries: [Vec<(&str, &str)>; 3] =
        [vec![("track_name", &ct), ("artist_name", main)], vec![("q", &q)], vec![("track_name", &ct)]];
    let nct = norm_txt(&ct);
    for params in &queries {
        if let Some(Value::Array(list)) = lrclib(&c, "search", params) {
            for x in list {
                let id = x.get("id").and_then(Value::as_i64).unwrap_or(0);
                if seen.insert(id, x).is_none() {
                    order.push(id);
                }
            }
        }
        if seen.values().any(|x| !str_of(x, "syncedLyrics").is_empty() && norm_txt(&clean_title(str_of(x, "trackName"))) == nct) {
            break;
        }
    }
    let hits: Vec<Value> = order.into_iter().filter_map(|id| seen.remove(&id)).collect();
    pick(&hits, title, artist, dur).map(to_lyrics).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalises_like_the_reference() {
        assert_eq!(norm_txt("Işıklı  ŞEHİR!"), "isikli sehir");
        assert_eq!(norm_txt("  Çılgın—Gece (2024) "), "cilgin gece 2024");
        assert_eq!(norm_txt("Beyoncé & Jay-Z"), "beyonce jay z");
        assert_eq!(norm_txt("ğüöç"), "guoc");
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Song (feat. Someone)"), "Song");
        assert_eq!(clean_title("Song [Official Video]"), "Song");
        assert_eq!(clean_title("Song (Acoustic)"), "Song (Acoustic)");
        assert_eq!(clean_title("Song - Remastered 2011"), "Song");
        assert_eq!(clean_title("Song - Single"), "Song");
        assert_eq!(clean_title("Song - Radio Edit"), "Song");
        assert_eq!(clean_title("Song - Live at Wembley"), "Song - Live at Wembley");
        assert_eq!(clean_title("Song feat. Other"), "Song");
        assert_eq!(clean_title("Song ft Other"), "Song");
        assert_eq!(clean_title("Feather"), "Feather");
        assert_eq!(clean_title("Gel (Prod. X) - Official Audio"), "Gel");
    }

    #[test]
    fn splits_artists() {
        assert_eq!(split_artists("Sezen Aksu ve Kenan Doğulu"), ["Sezen Aksu", "Kenan Doğulu"]);
        assert_eq!(split_artists("A, B & C"), ["A", "B", "C"]);
        assert_eq!(split_artists("Duman x Ezhel"), ["Duman", "Ezhel"]);
        assert_eq!(split_artists("Alex feat. Bob"), ["Alex", "Bob"]);
        assert_eq!(split_artists("Xavier"), ["Xavier"]);
        assert_eq!(split_artists("Vedat"), ["Vedat"]);
        // JS `\bfeat` has no word end, so it splits "featuring" too
        assert_eq!(split_artists("A featuring B"), ["A", "uring B"]);
        assert_eq!(split_artists(""), Vec::<String>::new());
    }

    #[test]
    fn parses_lrc() {
        let l = parse_lrc("[ar:x]\n[00:12.50]İkinci\r\n[00:01.00][00:20]Bir\n[00:05.00]\n");
        assert_eq!(l, vec![(1.0, "Bir".to_string()), (12.5, "İkinci".to_string()), (20.0, "Bir".to_string())]);
    }

    #[test]
    fn picks_the_closest_hit() {
        let hits = vec![
            json!({"id": 1, "trackName": "Song", "artistName": "Somebody Else", "duration": 200.0, "plainLyrics": "a"}),
            json!({"id": 2, "trackName": "Song (Remastered)", "artistName": "Alex", "duration": 181.0, "syncedLyrics": "[00:01.00]x"}),
            json!({"id": 3, "trackName": "Other", "artistName": "Alex", "duration": 180.0, "syncedLyrics": "[00:01.00]y"}),
            json!({"id": 4, "trackName": "Song", "artistName": "Alex", "instrumental": true}),
        ];
        assert_eq!(pick(&hits, "Song", "Alex feat. Bob", 180.0).unwrap()["id"], 2);
        // nothing with a positive score
        let bad = vec![json!({"id": 9, "trackName": "Song", "artistName": "X", "duration": 400.0})];
        assert!(pick(&bad, "Song", "Alex", 180.0).is_none());
    }

    #[test]
    fn plain_lyrics_get_minus_one() {
        let l = to_lyrics(&json!({"plainLyrics": " a \n\n b"}));
        assert!(!l.synced);
        assert_eq!(l.lines, vec![(-1.0, "a".to_string()), (-1.0, "b".to_string())]);
    }
}
