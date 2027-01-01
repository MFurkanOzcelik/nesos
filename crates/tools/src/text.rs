//! Text tools of the "Metin" page (app.js `vText`, ~2220). Electron had eight transforms of the last
//! copied text; the page is a field to write in now and its tools are these ten, in three groups.

use crate::js::{is_js_space, trim};
use std::cmp::Ordering;
use std::collections::HashSet;
use adacik_core::{lang, sayf};

/// The page's buttons, in its order: letters, clearing up, lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTool {
    Upper,
    Lower,
    Title,
    Sentence,
    Spaces,
    NoBlanks,
    Dedupe,
    Sort,
    OneLine,
    Number,
}

impl TextTool {
    pub const ALL: [TextTool; 10] = [
        TextTool::Upper,
        TextTool::Lower,
        TextTool::Title,
        TextTool::Sentence,
        TextTool::Spaces,
        TextTool::NoBlanks,
        TextTool::Dedupe,
        TextTool::Sort,
        TextTool::OneLine,
        TextTool::Number,
    ];

    pub fn apply(self, s: &str) -> String {
        match self {
            TextTool::Upper => upper_tr(s),
            TextTool::Lower => lower_tr(s),
            TextTool::Title => title_tr(s),
            TextTool::Sentence => sentences(s),
            TextTool::Spaces => fix_spaces(s),
            TextTool::NoBlanks => filled(s).collect::<Vec<_>>().join("\n"),
            TextTool::Dedupe => dedupe_lines(s),
            TextTool::Sort => sort_lines(s),
            TextTool::OneLine => s.split(is_js_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "),
            TextTool::Number => number(s),
        }
    }
}

fn filled(s: &str) -> impl Iterator<Item = &str> {
    s.split('\n').filter(|l| !trim(l).is_empty())
}

/// Small letters, and a capital where a sentence or a line begins.
fn sentences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut begin, mut ended) = (true, false);
    for c in lower_tr(s).chars() {
        if begin && c.is_alphanumeric() {
            out.push_str(&upper_tr(&c.to_string()));
            begin = false;
        } else {
            out.push(c);
        }
        // "3.5" and "site.com" are no ends: a space has to follow.
        begin |= c == '\n' || ended && is_js_space(c);
        ended = matches!(c, '.' | '!' | '?' | '…') || ended && matches!(c, '"' | '\'' | '”' | '’' | ')');
    }
    out
}

/// One space between words, none at the ends of a line or before a comma, a dot and the like.
fn fix_spaces(s: &str) -> String {
    let line = |l: &str| {
        let mut out = String::with_capacity(l.len());
        for w in l.split(is_js_space).filter(|w| !w.is_empty()) {
            if !out.is_empty() && !matches!(w, "," | "." | ";" | ":" | "!" | "?") {
                out.push(' ');
            }
            out.push_str(w);
        }
        out
    };
    s.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// "1. " before every line that says something.
fn number(s: &str) -> String {
    let mut n = 0;
    s.split('\n')
        .map(|l| {
            if trim(l).is_empty() {
                return l.to_string();
            }
            n += 1;
            format!("{n}. {l}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `s.toLocaleUpperCase('tr-TR')`: i -> İ, everything else as default Unicode upper-casing
/// (ı -> I, ß -> SS). Rust's `to_uppercase` alone would turn i into I.
pub fn upper_tr(s: &str) -> String {
    if lang::english() {
        return s.to_uppercase();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == 'i' {
            out.push('İ');
        } else {
            out.extend(c.to_uppercase());
        }
    }
    out
}

/// (Plain rules in English, both ways.) `s.toLocaleLowerCase('tr-TR')`: I -> ı, İ -> i, and "I + combining dot above" -> i (CLDR tr
/// special casing). The rest goes through `str::to_lowercase`, which also handles final sigma.
pub fn lower_tr(s: &str) -> String {
    if lang::english() {
        return s.to_lowercase();
    }
    let mut pre = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            'I' if it.peek() == Some(&'\u{307}') => {
                it.next();
                pre.push('i');
            }
            'I' => pre.push('ı'),
            'İ' => pre.push('i'),
            _ => pre.push(c),
        }
    }
    pre.to_lowercase()
}

/// General category L approximation: alphabetic and not numeric (excludes letter-numbers such as
/// Roman numerals; combining alphabetic marks are still counted).
fn is_letter(c: char) -> bool {
    c.is_alphabetic() && !c.is_numeric()
}

/// `s.toLocaleLowerCase('tr-TR').replace(/(^|\s)\p{L}/gu, c => c.toLocaleUpperCase('tr-TR'))`.
pub fn title_tr(s: &str) -> String {
    let lower: Vec<char> = lower_tr(s).chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < lower.len() {
        if i == 0 && is_letter(lower[0]) {
            out.push_str(&upper_tr(&lower[0].to_string()));
            i = 1;
        } else if is_js_space(lower[i]) && lower.get(i + 1).copied().is_some_and(is_letter) {
            out.push(lower[i]);
            out.push_str(&upper_tr(&lower[i + 1].to_string()));
            i += 2;
        } else {
            out.push(lower[i]);
            i += 1;
        }
    }
    out
}

/// `[...new Set(s.split('\n'))].join('\n')` (first occurrence wins).
pub fn dedupe_lines(s: &str) -> String {
    let mut seen = HashSet::new();
    s.split('\n').filter(|l| seen.insert(*l)).collect::<Vec<_>>().join("\n")
}

/// "14 kelime · 88 karakter · 4 satır"; characters are UTF-16 units, like JS `length`.
pub fn count(s: &str) -> String {
    let chars = s.encode_utf16().count();
    let words = s.split(is_js_space).filter(|w| !w.is_empty()).count();
    let lines = if s.is_empty() { 0 } else { s.split('\n').count() };
    sayf!("{words} kelime · {chars} karakter · {lines} satır", "Words: {words} · characters: {chars} · lines: {lines}")
}

/// `s.split('\n').sort((a, b) => a.localeCompare(b, 'tr')).join('\n')` (stable sort).
pub fn sort_lines(s: &str) -> String {
    let mut lines: Vec<&str> = s.split('\n').collect();
    lines.sort_by(|a, b| locale_compare_tr(a, b));
    lines.join("\n")
}

/// Order of ASCII punctuation in the CLDR root collation (all before digits, which are before letters).
const PUNCT_ORDER: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
/// Turkish alphabet order (CLDR tr tailoring on top of root: c<ç, g<ğ, h<ı<i, o<ö, s<ş, u<ü).
const ALPHABET: &str = "abcçdefgğhıijklmnoöprsştuüvwxyz";

/// (primary, secondary, tertiary) weights of one character.
fn weights(c: char) -> (u32, u32, u32) {
    if is_js_space(c) {
        return (1, 0, 0);
    }
    if let Some(i) = PUNCT_ORDER.find(c) {
        return (10 + i as u32, 0, 0);
    }
    if c.is_ascii_digit() {
        return (100 + c as u32 - '0' as u32, 0, 0);
    }
    // Case is only a tertiary difference; tr keeps I/ı and İ/i as case pairs.
    let (base, upper) = match c {
        'I' => ('ı', true),
        'İ' => ('i', true),
        _ => {
            let mut l = c.to_lowercase();
            let lc = l.next().unwrap_or(c);
            (if l.next().is_some() { c } else { lc }, c != lc && c.is_uppercase())
        }
    };
    // Accented Latin letters share the primary weight of their base letter (secondary difference).
    let (base, accent) = match base {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => ('a', base as u32),
        'è' | 'é' | 'ê' | 'ë' => ('e', base as u32),
        'ì' | 'í' | 'î' | 'ï' => ('i', base as u32),
        'ò' | 'ó' | 'ô' | 'õ' => ('o', base as u32),
        'ù' | 'ú' | 'û' => ('u', base as u32),
        'ý' | 'ÿ' => ('y', base as u32),
        'ñ' => ('n', base as u32),
        _ => (base, 0),
    };
    let tertiary = upper as u32;
    match ALPHABET.chars().position(|a| a == base) {
        Some(p) => (200 + p as u32, accent, tertiary),
        None if base == 'q' => (200 + 16, accent, tertiary), // placed between p and r like in root
        None => (1000 + c as u32, 0, tertiary),
    }
}

/// Approximation of ICU `localeCompare(b, 'tr')` for typical text: primary weights over the whole
/// string first, then accents, then case (lower before upper).
pub fn locale_compare_tr(a: &str, b: &str) -> Ordering {
    let wa: Vec<_> = a.chars().map(weights).collect();
    let wb: Vec<_> = b.chars().map(weights).collect();
    let by = |f: fn(&(u32, u32, u32)) -> u32| wa.iter().map(f).cmp(wb.iter().map(f));
    by(|w| w.0).then_with(|| by(|w| w.1)).then_with(|| by(|w| w.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_case_mapping() {
        assert_eq!(upper_tr("istanbul ışık"), "İSTANBUL IŞIK");
        assert_eq!(lower_tr("IŞIK İSTANBUL"), "ışık istanbul");
        assert_eq!(upper_tr("straße"), "STRASSE");
        assert_eq!(lower_tr("I\u{307}"), "i"); // I + dot above
        assert_eq!(lower_tr("ΟΔΟΣ"), "οδος"); // final sigma
        assert_eq!(TextTool::Upper.apply(""), "");
    }

    #[test]
    fn title_case() {
        assert_eq!(title_tr("İSTANBUL ışık  hızı"), "İstanbul Işık  Hızı");
        assert_eq!(title_tr("  merhaba dünya"), "  Merhaba Dünya");
        assert_eq!(title_tr("ağaç\nçiçek"), "Ağaç\nÇiçek");
        assert_eq!(title_tr("3d yazıcı"), "3d Yazıcı");
        assert_eq!(title_tr(""), "");
    }

    #[test]
    fn line_tools() {
        assert_eq!(dedupe_lines("a\nb\na\nc\nb"), "a\nb\nc");
        assert_eq!(TextTool::NoBlanks.apply("a\n\n  \nb\n"), "a\nb");
        assert_eq!(TextTool::OneLine.apply(" a\n\nb  c\n"), "a b c");
        assert_eq!(TextTool::Number.apply("süt\n\nekmek"), "1. süt\n\n2. ekmek");
        assert_eq!(count("merhaba dünya\nikinci"), "3 kelime · 20 karakter · 2 satır");
        assert_eq!(count(""), "0 kelime · 0 karakter · 0 satır");
        assert_eq!(count("😀"), "1 kelime · 2 karakter · 1 satır"); // UTF-16 length
    }

    #[test]
    fn sentences_and_spaces() {
        assert_eq!(TextTool::Sentence.apply("MERHABA DÜNYA. istanbul 3.5 km! \"ıhlamur?\" evet\nson"), "Merhaba dünya. İstanbul 3.5 km! \"Ihlamur?\" Evet\nSon");
        assert_eq!(TextTool::Spaces.apply("  merhaba dünya ,  bu \t metin .\n\n son "), "merhaba dünya, bu metin.\n\nson");
        assert_eq!(TextTool::Sentence.apply(""), "");
    }

    #[test]
    fn turkish_sort() {
        assert_eq!(sort_lines("z\nç\nc\nd\nı\ni\nh\nş\ns\nö\no\nü\nu\nğ\ng"), "c\nç\nd\ng\nğ\nh\nı\ni\no\nö\ns\nş\nu\nü\nz");
        assert_eq!(sort_lines("b\nA\na\nB"), "a\nA\nb\nB");
        assert_eq!(sort_lines("10\n9\na\n_x\n b"), " b\n_x\n10\n9\na");
        assert_eq!(sort_lines("elma\nEla\nel"), "el\nEla\nelma");
    }
}
