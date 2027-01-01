//! "Akıllı kopya": what a copied text is, when there is one obvious thing to do with it.
//!
//! Nobody asked for these offers, so a wrong one is worse than none: the text has to be the thing
//! itself (a link, a price, a colour), not merely contain it. Everything is decided here on the
//! PC; nothing is looked up or sent.

use crate::when::{self, Entry};

/// How long the offer stays, and what is left of that when the cursor goes away again.
pub const SHOWN_MS: u64 = 5000;
pub const LEFT_MS: u64 = 2000;
/// The translation page takes no more.
const MAX_TEXT: usize = 800;

#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    /// `text` may be empty: only a day (and a time) was copied.
    Date(Entry),
    Link(String),
    /// Amount and ISO code, never lira.
    Money(f64, String),
    /// The colour, and how else it is written.
    Color(u32, String),
    /// Text in another language ("en").
    Foreign(&'static str),
}

/// `today` / `now`: as in [`when::parse`]. `code`: the ISO code of "$", "dolar", "usd".
pub fn read(text: &str, today: i64, now: i64, code: impl Fn(&str) -> Option<String>) -> Option<Offer> {
    let t = text.trim();
    // Bytes first: a copied book must not be walked through.
    if t.is_empty() || t.len() > MAX_TEXT * 4 || t.chars().count() > MAX_TEXT {
        return None;
    }
    if crate::remind::is_link(t) && !t.contains(char::is_whitespace) {
        return Some(Offer::Link(t.into()));
    }
    if let Some((c, other)) = color(t) {
        return Some(Offer::Color(c, other));
    }
    if let Some((v, c)) = money(t, code) {
        return Some(Offer::Money(v, c));
    }
    if let Some(e) = when::mention(t, today, now) {
        return Some(Offer::Date(e));
    }
    language(t).map(Offer::Foreign)
}

/// "#3d7be0" and "rgb(61, 123, 224)", each with the other way to write it.
pub fn color(t: &str) -> Option<(u32, String)> {
    if let Some(h) = t.strip_prefix('#') {
        let v = u32::from_str_radix(h, 16).ok().filter(|_| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let v = match h.len() {
            6 => v,
            // "#123" is far more often the number of an issue.
            3 if h.bytes().any(|b| b.is_ascii_alphabetic()) => {
                let d = |s: u32| (v >> s & 15) * 17;
                d(8) << 16 | d(4) << 8 | d(0)
            }
            _ => return None,
        };
        return Some((v, format!("rgb({}, {}, {})", v >> 16, v >> 8 & 255, v & 255)));
    }
    let inner = t.to_ascii_lowercase();
    let inner = inner.strip_prefix("rgb(")?.strip_suffix(')')?;
    let mut n = inner.split(',').map(|p| p.trim().parse::<u8>());
    let (Some(Ok(r)), Some(Ok(g)), Some(Ok(b)), None) = (n.next(), n.next(), n.next(), n.next()) else { return None };
    let v = (r as u32) << 16 | (g as u32) << 8 | b as u32;
    Some((v, format!("#{v:06x}")))
}

/// "$49", "1.299,90 €", "49 USD": an amount with its currency and nothing else.
fn money(t: &str, code: impl Fn(&str) -> Option<String>) -> Option<(f64, String)> {
    if t.chars().count() > 24 {
        return None;
    }
    let from = t.find(|c: char| c.is_ascii_digit())?;
    let to = t.rfind(|c: char| c.is_ascii_digit())? + 1;
    let (cur, rest) = match (t[..from].trim(), t[to..].trim()) {
        (a, "") => (a, &t[from..to]),
        ("", b) => (b, &t[from..to]),
        _ => return None,
    };
    let v = amount(rest)?;
    let c = code(cur).filter(|c| c != "TRY")?;
    (v > 0.0).then_some((v, c))
}

/// Both "1.299,90" and "1,299.90". One lone separator before three digits groups thousands.
fn amount(s: &str) -> Option<f64> {
    if !s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b',') {
        return None;
    }
    let last = s.rfind(['.', ',']);
    let point = last.filter(|&i| {
        let c = &s[i..i + 1];
        let other = if c == "." { "," } else { "." };
        s.matches(c).count() == 1 && (s.contains(other) || s.len() - i - 1 != 3 || s.starts_with('0'))
    });
    let (whole, part) = point.map_or((s, "0"), |i| (&s[..i], &s[i + 1..]));
    let mut groups = whole.split(['.', ',']);
    let first = groups.next()?;
    if whole.contains(['.', ',']) && (first.len() > 3 || !groups.all(|g| g.len() == 3)) {
        return None;
    }
    format!("{}.{part}", whole.replace(['.', ','], "")).parse().ok()
}

const EN: &[&str] = &[
    "the", "and", "is", "are", "was", "were", "you", "your", "that", "this", "with", "have", "has", "not", "from", "they",
    "will", "would", "can", "of", "to", "in", "it", "for", "be", "we", "what", "how", "when", "there", "been", "which",
];
const DE: &[&str] = &[
    "der", "die", "das", "und", "ist", "nicht", "ein", "eine", "ich", "sie", "mit", "auf", "für", "von", "zu", "dem", "den",
    "wir", "sind", "auch", "wie", "wird", "haben", "aber", "bei",
];
const FR: &[&str] = &[
    "le", "la", "les", "des", "est", "et", "une", "pas", "vous", "nous", "je", "que", "qui", "pour", "dans", "avec", "sur",
    "sont", "plus", "mais", "cette", "du", "il", "elle",
];
const ES: &[&str] = &[
    "el", "los", "las", "es", "una", "que", "por", "para", "con", "no", "del", "está", "son", "pero", "como", "más", "muy",
    "su", "al", "este", "esta", "hay", "y",
];
const TR: &[&str] = &[
    "ve", "bir", "bu", "için", "ile", "de", "da", "ne", "çok", "var", "yok", "gibi", "ama", "olarak", "daha", "mi", "o",
    "ben", "sen", "değil", "olan", "kadar", "sonra", "her",
];

/// The language of a sentence that is clearly not Turkish. Only its commonest words are known, so
/// names, commands and single words are nobody's.
fn language(t: &str) -> Option<&'static str> {
    // Code is written in English words too.
    if t.contains(['{', '}', ';', '=', '<', '>', '\\', '`', '|', '_']) || t.contains("://") || t.contains("()") {
        return None;
    }
    let letters = t.chars().filter(|c| c.is_alphabetic()).count();
    let of = |a: char, b: char| t.chars().filter(|c| (a..=b).contains(c)).count() * 2 > letters;
    if letters >= 6 {
        for (a, b, lang) in [
            ('\u{400}', '\u{4ff}', "ru"),
            ('\u{370}', '\u{3ff}', "el"),
            ('\u{600}', '\u{6ff}', "ar"),
            ('\u{ac00}', '\u{d7af}', "ko"),
            ('\u{3040}', '\u{30ff}', "ja"),
            ('\u{4e00}', '\u{9fff}', "zh"),
        ] {
            if of(a, b) {
                return Some(lang);
            }
        }
    }
    if t.contains(['ı', 'ş', 'ğ', 'İ', 'Ş', 'Ğ']) {
        return None;
    }
    let lower = t.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphabetic() && c != '\'').filter(|w| !w.is_empty()).collect();
    if words.len() < 4 {
        return None;
    }
    let hits = |list: &[&str]| words.iter().filter(|w| list.contains(w)).count();
    let (n, lang) = [(hits(EN), "en"), (hits(DE), "de"), (hits(FR), "fr"), (hits(ES), "es")]
        .into_iter()
        .max_by_key(|x| x.0)?;
    (n >= 2 && n * 6 >= words.len() && n > 2 * hits(TR)).then_some(lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(s: &str) -> Option<String> {
        Some(match s.to_lowercase().as_str() {
            "$" | "usd" | "dolar" => "USD".into(),
            "€" | "eur" => "EUR".into(),
            "₺" | "tl" => "TRY".into(),
            _ => return None,
        })
    }

    fn of(t: &str) -> Option<Offer> {
        // Sunday, 27 December 2026
        read(t, crate::calendar::days_from_civil(2026, 12, 27), 600, code)
    }

    #[test]
    fn prices() {
        for (t, v, c) in [
            ("$49", 49.0, "USD"),
            (" 49.99 dolar\n", 49.99, "USD"),
            ("1.299,90 €", 1299.9, "EUR"),
            ("$1,299.90", 1299.9, "USD"),
            ("1.299 $", 1299.0, "USD"),
            ("$1,250,000", 1_250_000.0, "USD"),
            ("€0.125", 0.125, "EUR"),
        ] {
            assert_eq!(of(t), Some(Offer::Money(v, c.into())), "{t}");
        }
        for t in ["49 TL", "₺49", "$49 iade", "49", "12 elma", "$", "$0", "$10-$20", "$5.00.1,2,3"] {
            assert!(!matches!(of(t), Some(Offer::Money(..))), "{t}: {:?}", of(t));
        }
    }

    #[test]
    fn colors() {
        assert_eq!(of("#3d7be0"), Some(Offer::Color(0x3d7be0, "rgb(61, 123, 224)".into())));
        assert_eq!(of("#FA0"), Some(Offer::Color(0xffaa00, "rgb(255, 170, 0)".into())));
        assert_eq!(of("rgb(61, 123, 224)"), Some(Offer::Color(0x3d7be0, "#3d7be0".into())));
        for t in ["#123", "#etiket", "#3d7be0 mavi", "rgb(300, 0, 0)", "#+12345", "3d7be0"] {
            assert_eq!(of(t), None, "{t}");
        }
    }

    #[test]
    fn links_and_dates() {
        assert_eq!(of("https://github.com/fursonek/smooth"), Some(Offer::Link("https://github.com/fursonek/smooth".into())));
        assert_eq!(of("bak: https://github.com"), None);
        assert!(matches!(of("5 Ocak 2027 14:00"), Some(Offer::Date(e)) if e.t == "14:00" && e.text.is_empty()));
    }

    #[test]
    fn languages() {
        for (t, l) in [
            ("The meeting was moved because they are not ready", "en"),
            ("Das ist nicht so einfach wie wir dachten", "de"),
            ("Vous pouvez venir avec nous dans la maison", "fr"),
            ("No hay nada que hacer por la tarde", "es"),
            ("Привет, как твои дела сегодня", "ru"),
        ] {
            assert_eq!(of(t), Some(Offer::Foreign(l)), "{t}");
        }
        for t in [
            "bugün hava çok güzel ve biz sahile gidiyoruz", "bu da bir deneme ve ne olacak", "Spotify Premium", "git status",
            "for (int i = 0; i < n; i++) { the = and; }", "cargo test --workspace", "hello world", "Adem ile Havva o ev",
            "aB3$kP9!xQ",
        ] {
            assert_eq!(of(t), None, "{t}");
        }
        assert_eq!(of(&"the and is ".repeat(400)), None);
    }
}
