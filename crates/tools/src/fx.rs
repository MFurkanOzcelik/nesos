//! Currency converter parsing and maths. Translation of app.js "currency converter" (~1925-1955):
//! `FX_ALIAS`, `fxCode`, `trNum`, `fxMoney`, `fxEval`. Rates are passed in (USD-based table from
//! ExchangeRate-API, `FX.rates`); nothing here touches the network.

use crate::calc::{calc_eval_plain, format_result, nfmt};
use crate::js::{fixed_half_up, group_tr, is_js_space, marks, trim};
use std::collections::HashMap;
use adacik_core::rates::GOLD;
use adacik_core::{lang, say, sayf};

/// `FX.rates`: currency code -> rate against the table's base currency.
pub type Rates = HashMap<String, f64>;

/// app.js `FX_ALIAS` lookup (key already trimmed and lower-cased).
fn alias(t: &str) -> Option<&'static str> {
    Some(match t {
        "dolar" | "dollar" | "dollars" | "buck" | "bucks" | "$" | "usd" => "USD",
        "euro" | "euros" | "avro" | "eur" | "€" => "EUR",
        "tl" | "lira" | "liras" | "try" | "₺" => "TRY",
        "sterlin" | "pound" | "pounds" | "gbp" | "£" => "GBP",
        "yen" | "jpy" | "¥" => "JPY",
        "ruble" | "rubles" | "rub" => "RUB",
        "frank" | "franc" | "francs" | "chf" => "CHF",
        "yuan" | "cny" => "CNY",
        "rupiah" | "idr" => "IDR",
        "riyal" | "riyals" | "sar" => "SAR",
        "dirhem" | "dirham" | "dirhams" | "aed" => "AED",
        "manat" | "azn" => "AZN",
        "lari" | "gel" => "GEL",
        "won" | "krw" => "KRW",
        "altın" | "altin" | "gold" => GOLD,
        "rupi" | "rupee" | "rupees" | "inr" => "INR",
        _ => return None,
    })
}

/// app.js `fxCode(t)`: alias, or an upper-cased code present in `rates` (non-zero rate).
pub fn fx_code(t: &str, rates: Option<&Rates>) -> Option<String> {
    let t = trim(t).to_lowercase();
    if let Some(a) = alias(&t) {
        return Some(a.to_string());
    }
    let u = t.to_uppercase();
    let r = rates?.get(&u).copied()?;
    (r != 0.0 && !r.is_nan()).then_some(u)
}

/// app.js `trNum`: Turkish number style "1.500.000,25" -> "1500000.25" (a lone comma is a decimal
/// point). Both regex passes are reproduced including their quirks (e.g. "12345.678" -> "12345678").
pub fn tr_num(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let dig = |i: usize| c.get(i).is_some_and(|x| x.is_ascii_digit());
    // Pass 1: /\d{1,3}(?:\.\d{3})+(?:,\d+)?/g  ->  drop the dots, comma becomes the decimal point.
    let mut p1 = String::new();
    let mut i = 0;
    while i < c.len() {
        if dig(i) {
            let mut run = 0;
            while dig(i + run) {
                run += 1;
            }
            let grouped = |j: usize| c.get(j) == Some(&'.') && dig(j + 1) && dig(j + 2) && dig(j + 3);
            if (1..=3).contains(&run) && grouped(i + run) {
                let mut j = i + run;
                let mut out: String = c[i..j].iter().collect();
                while grouped(j) {
                    out.extend(&c[j + 1..j + 4]);
                    j += 4;
                }
                if c.get(j) == Some(&',') && dig(j + 1) {
                    out.push('.');
                    j += 1;
                    while dig(j) {
                        out.push(c[j]);
                        j += 1;
                    }
                }
                p1.push_str(&out);
                i = j;
                continue;
            }
        }
        p1.push(c[i]);
        i += 1;
    }
    // Pass 2: /(\d),(\d)/g -> $1.$2 (matches do not overlap: "1,2,3" -> "1.2,3").
    let c: Vec<char> = p1.chars().collect();
    let mut out = String::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_digit() && c.get(i + 1) == Some(&',') && c.get(i + 2).is_some_and(|x| x.is_ascii_digit()) {
            out.push(c[i]);
            out.push('.');
            out.push(c[i + 2]);
            i += 3;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// `currencyDisplay: 'narrowSymbol'` symbols (CLDR) for the currencies we are likely to see.
/// Currencies without one display their code, like Intl does.
fn narrow_symbol(cur: &str) -> Option<&'static str> {
    Some(match cur {
        "TRY" => "₺",
        "USD" | "AUD" | "CAD" | "HKD" | "MXN" | "NZD" | "SGD" | "TWD" | "ARS" | "CLP" | "COP" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" | "CNY" => "¥",
        "RUB" => "₽",
        "AZN" => "₼",
        "GEL" => "₾",
        "KRW" => "₩",
        "INR" => "₹",
        "IDR" => "Rp",
        "BRL" => "R$",
        "ILS" => "₪",
        "PHP" => "₱",
        "UAH" => "₴",
        "VND" => "₫",
        "KZT" => "₸",
        "NGN" => "₦",
        "PLN" => "zł",
        "THB" => "฿",
        "CZK" => "Kč",
        "HUF" => "Ft",
        "SEK" | "NOK" | "DKK" | "ISK" => "kr",
        "EGP" => "E£",
        "PKR" => "Rs",
        "BDT" => "৳",
        "RON" => "lei",
        _ => return None,
    })
}

/// app.js `fxMoney(v, cur)`: `Intl.NumberFormat('tr-TR', currency, narrowSymbol)` with 0 decimals
/// from 1000 up, otherwise 2 (4 below 1). Format "₺1.234,50"; a letter-ending symbol or code gets a
/// no-break space ("Rp 1.000", "CHF 1,00"). Invalid codes fall back to `nfmt(v) + ' ' + cur`.
pub fn fx_money(v: f64, cur: &str) -> String {
    if cur.len() != 3 || !cur.chars().all(|c| c.is_ascii_alphabetic()) {
        return format!("{} {}", nfmt(v), cur);
    }
    let cur = cur.to_ascii_uppercase();
    if cur == GOLD {
        let (i, f) = fixed_half_up(v.abs(), 2);
        let sign = if v < 0.0 { "-" } else { "" };
        return format!("{sign}{}{}{f} {}", group_tr(&i), lang::point(), say!("gram", "g"));
    }
    let sym = narrow_symbol(&cur).unwrap_or(&cur);
    let sym = if sym.chars().last().is_some_and(|c| c.is_alphabetic()) { format!("{sym}\u{a0}") } else { sym.to_string() };
    let neg = v.is_sign_negative() && !v.is_nan();
    let sign = if neg { "-" } else { "" };
    if v.is_nan() {
        return format!("{sym}NaN");
    }
    if v.is_infinite() {
        return format!("{sign}{sym}∞");
    }
    let big = v.abs() >= 1000.0;
    let (min_fd, max_fd) = if big { (0, 0) } else { (2, if v.abs() < 1.0 { 4 } else { 2 }) };
    let (i, f) = fixed_half_up(v.abs(), max_fd);
    let mut f = f;
    while f.len() > min_fd && f.ends_with('0') {
        f.pop();
    }
    let num = if f.is_empty() { group_tr(&i) } else { format!("{}{}{f}", group_tr(&i), lang::point()) };
    format!("{sign}{sym}{num}")
}

/// A currency's name after an amount ("100 Amerikan doları"); the code where there is no word for it.
pub fn fx_name(cur: &str) -> String {
    match cur {
        "TRY" => say!("Türk lirası", "Turkish lira"),
        "USD" => say!("Amerikan doları", "US dollars"),
        "EUR" => say!("euro", "euros"),
        "GBP" => say!("İngiliz sterlini", "British pounds"),
        "JPY" => say!("Japon yeni", "Japanese yen"),
        "RUB" => say!("Rus rublesi", "Russian rubles"),
        "CHF" => say!("İsviçre frangı", "Swiss francs"),
        "CNY" => say!("Çin yuanı", "Chinese yuan"),
        "SAR" => say!("Suudi riyali", "Saudi riyals"),
        "AED" => say!("BAE dirhemi", "UAE dirhams"),
        "AZN" => say!("Azerbaycan manatı", "Azerbaijani manat"),
        "GEL" => say!("Gürcistan larisi", "Georgian lari"),
        "KRW" => say!("Güney Kore wonu", "South Korean won"),
        "INR" => say!("Hindistan rupisi", "Indian rupees"),
        "IDR" => say!("Endonezya rupisi", "Indonesian rupiah"),
        "CAD" => say!("Kanada doları", "Canadian dollars"),
        "AUD" => say!("Avustralya doları", "Australian dollars"),
        GOLD => say!("gram altın", "grams of gold"),
        c => c,
    }
    .into()
}

/// The question for `amount` of `from` in `to`, as the page's field reads it: "100 dolar kaç tl".
pub fn fx_ask(amount: f64, from: &str, to: &str) -> String {
    let word = |c: &str| match c {
        "TRY" => say!("tl", "try").into(),
        "USD" => say!("dolar", "usd").into(),
        "EUR" => say!("euro", "eur").into(),
        "GBP" => say!("sterlin", "gbp").into(),
        GOLD => say!("gram altın", "gold").to_string(),
        c => c.to_lowercase(),
    };
    // Two places at most: three digits after a point would be read as thousands.
    let n = format!("{amount:.2}");
    let n = n.trim_end_matches('0').trim_end_matches('.').replace('.', &lang::point().to_string());
    sayf!("{n} {} kaç {}", "{n} {} to {}", word(from), word(to))
}

/// Outcome of [`fx_eval`] (the reference returns differently shaped objects).
#[derive(Debug, Clone, PartialEq)]
pub enum FxOutcome {
    /// `{ pending: true }`: a currency was named but rates have not loaded yet.
    Pending,
    /// `{ error }`: unknown target currency (message is Turkish UI text).
    Error(String),
    /// Currency conversion: `{ text, raw, fx: true, from, to, rate }`.
    Money { text: String, raw: f64, from: String, to: String, rate: f64 },
    /// Plain maths or unit conversion: `{ text, raw }`.
    Plain { text: String, raw: f64 },
}

fn is_sym(c: char) -> bool {
    "$€₺£¥".contains(c)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphabetic() || "çğıöşüÇĞİÖŞÜ".contains(c)
}

/// JS regex /i canonicalisation (Unicode toUpperCase, but never from non-ASCII to ASCII).
fn canon(c: char) -> char {
    let mut u = c.to_uppercase();
    match (u.next(), u.next()) {
        (Some(x), None) if !(c as u32 >= 128 && (x as u32) < 128) => x,
        _ => c,
    }
}

fn lit_at(q: &[char], p: usize, lit: &str) -> Option<usize> {
    let mut k = p;
    for l in lit.chars() {
        if q.get(k).is_none_or(|c| canon(*c) != canon(l)) {
            return None;
        }
        k += 1;
    }
    Some(k)
}

/// The tail of fxEval's regex after the lazy amount group, with its backtracking order:
/// `\s*(SYM|WORD{2,})\s*(?:to|in|=|->|→|kaç|ne kadar|karşılığı)?\s*(SYM|WORD{2,})?\s*(?:eder|yapar)?\??$`
/// (case-insensitive). Returns the ranges of group 2 and (optional) group 3.
fn match_tail(q: &[char], p: usize) -> Option<((usize, usize), Option<(usize, usize)>)> {
    let ws_run = |p: usize| q[p.min(q.len())..].iter().take_while(|c| is_js_space(**c)).count();
    let word_run = |p: usize| q[p.min(q.len())..].iter().take_while(|c| is_word_char(**c)).count();
    // Candidates for "(SYM|WORD{2,})" starting at `p`, in regex preference order.
    let group = |p: usize| -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        if q.get(p).is_some_and(|c| is_sym(*c)) {
            v.push((p, p + 1));
        }
        let w = word_run(p);
        for len in (2..=w).rev() {
            v.push((p, p + len));
        }
        v
    };
    // "kac": a Turkish question typed without its marks
    const OPS: [&str; 8] = ["to", "in", "=", "->", "→", "kaç", "kac", "ne kadar"];
    for w1 in (0..=ws_run(p)).rev() {
        for (g2s, g2e) in group(p + w1) {
            for w2 in (0..=ws_run(g2e)).rev() {
                let p2 = g2e + w2;
                let mut after_op: Vec<usize> = OPS.iter().filter_map(|o| lit_at(q, p2, o)).collect();
                if let Some(e) = lit_at(q, p2, "karşılığı") {
                    after_op.push(e);
                }
                after_op.push(p2);
                for p3 in after_op {
                    for w3 in (0..=ws_run(p3)).rev() {
                        let p4 = p3 + w3;
                        let mut g3s: Vec<Option<(usize, usize)>> = group(p4).into_iter().map(Some).collect();
                        g3s.push(None);
                        for g3 in g3s {
                            let e3 = g3.map_or(p4, |g| g.1);
                            for w4 in (0..=ws_run(e3)).rev() {
                                let p5 = e3 + w4;
                                let mut p6s: Vec<usize> = ["eder", "yapar"].iter().filter_map(|o| lit_at(q, p5, o)).collect();
                                p6s.push(p5);
                                for p6 in p6s {
                                    let end_ok = p6 == q.len() || (q.get(p6) == Some(&'?') && p6 + 1 == q.len());
                                    if end_ok {
                                        return Some(((g2s, g2e), g3));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// `q.match(regex)`: (amount text, group 2 text, group 3 text).
fn match_fx(q: &str) -> Option<(String, String, Option<String>)> {
    let c: Vec<char> = q.chars().collect();
    for l in 1..=c.len() {
        if matches!(c[l - 1], '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            return None;
        }
        if let Some(((a, b), g3)) = match_tail(&c, l) {
            let s = |a: usize, b: usize| c[a..b].iter().collect::<String>();
            return Some((s(0, l), s(a, b), g3.map(|(x, y)| s(x, y))));
        }
    }
    None
}

/// What an amount without a target is turned into: the user's own money, and that into dollars
/// (dollars into euros).
fn other_money(from: &str) -> String {
    let home = lang::home_money();
    match from {
        f if f != home => home,
        "USD" => "EUR".into(),
        _ => "USD".into(),
    }
}

/// app.js `fxEval(src)`: "100 usd to try", "50 euro kaç tl", "100usd" (defaults: TRY -> USD,
/// anything else -> TRY), or plain maths/units via the calculator. `None` = nothing to show.
pub fn fx_eval(src: &str, rates: Option<&Rates>) -> Option<FxOutcome> {
    // q = src.trim().replace(/=+\s*$/, '').trim()
    let src = &marks(src);
    // "5 gram altın": the word for gold already means a gram.
    let src = &["gram altın", "gram altin", "gr altın", "gr altin", "gram gold", "grams of gold", "gram of gold", "g gold"]
        .into_iter()
        .fold(src.to_string(), |s, w| s.replace(w, "altın"));
    let t = trim(src);
    let q = trim(t.trim_end_matches(is_js_space).trim_end_matches('=')).to_string();
    if q.is_empty() {
        return None;
    }
    if let Some((amount, g2, g3)) = match_fx(&q) {
        if let Some(from) = fx_code(&g2, rates) {
            let Some(rates) = rates else { return Some(FxOutcome::Pending) };
            let to = match &g3 {
                Some(g) => fx_code(g, Some(rates)),
                None => Some(other_money(&from)),
            };
            let Some(to) = to else {
                return Some(FxOutcome::Error(sayf!("Bilinmeyen para birimi: {}", "Unknown currency: {}", g3.unwrap_or_default())));
            };
            let amt = calc_eval_plain(&tr_num(&amount), true, 0.0).ok().flatten()?;
            // A missing rate yields NaN in JS (undefined arithmetic); keep that.
            let rate = rates.get(&to).copied().unwrap_or(f64::NAN) / rates.get(&from).copied().unwrap_or(f64::NAN);
            let v = amt.v * rates.get(&to).copied().unwrap_or(f64::NAN) / rates.get(&from).copied().unwrap_or(f64::NAN);
            return Some(FxOutcome::Money { text: fx_money(v, &to), raw: v, from, to, rate });
        }
    }
    let r = calc_eval_plain(&tr_num(&q), true, 0.0).ok().flatten()?;
    Some(FxOutcome::Plain { text: format_result(&r), raw: r.v })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates() -> Rates {
        [("USD", 1.0), ("TRY", 40.0), ("EUR", 0.5), ("GBP", 0.8), ("IDR", 16000.0), ("CHF", 0.9)]
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect()
    }

    #[test]
    fn codes() {
        let r = rates();
        assert_eq!(fx_code(" Dolar ", None).as_deref(), Some("USD"));
        assert_eq!(fx_code("€", None).as_deref(), Some("EUR"));
        assert_eq!(fx_code("chf", Some(&r)).as_deref(), Some("CHF"));
        assert_eq!(fx_code("xyz", Some(&r)), None);
        assert_eq!(fx_code("gel", None).as_deref(), Some("GEL")); // alias needs no rates
        assert_eq!(fx_code("idr", None).as_deref(), Some("IDR"));
        assert_eq!(fx_code("", Some(&r)), None);
    }

    #[test]
    fn amounts_with_thousands_separators() {
        let r = rates();
        for (q, want) in [("1.250,50 usd", 50020.0), ("1 000 usd", 40000.0), ("1,125 usd", 45.0), ("1.000 usd", 40000.0)] {
            match fx_eval(q, Some(&r)) {
                Some(FxOutcome::Money { raw, .. }) => assert_eq!(raw, want, "{q}"),
                x => panic!("{q}: {x:?}"),
            }
        }
    }

    #[test]
    fn turkish_numbers() {
        assert_eq!(tr_num("1.500.000,25"), "1500000.25");
        assert_eq!(tr_num("1,5"), "1.5");
        assert_eq!(tr_num("2.5"), "2.5");
        assert_eq!(tr_num("1.234"), "1234"); // looks like a thousands group
        assert_eq!(tr_num("12345.678"), "12345678"); // reference quirk: match starts at the third digit
        assert_eq!(tr_num("1,2,3"), "1.2,3"); // regex matches do not overlap
        assert_eq!(tr_num("1.500.000 × 12%"), "1500000 × 12%");
    }

    #[test]
    fn money_format() {
        assert_eq!(fx_money(1234.5, "TRY"), "₺1.235");
        assert_eq!(fx_money(0.5, "USD"), "$0,50");
        assert_eq!(fx_money(0.012345, "EUR"), "€0,0123");
        assert_eq!(fx_money(0.0001, "EUR"), "€0,0001");
        assert_eq!(fx_money(12.345, "GBP"), "£12,35");
        assert_eq!(fx_money(-5.0, "USD"), "-$5,00");
        assert_eq!(fx_money(2500000.0, "IDR"), "Rp\u{a0}2.500.000");
        assert_eq!(fx_money(1.0, "CHF"), "CHF\u{a0}1,00");
        assert_eq!(fx_money(1.0, "TL"), "1 TL"); // invalid code: Intl throws, reference falls back
    }

    #[test]
    fn eval_conversions() {
        let r = rates();
        let m = |s: &str| fx_eval(s, Some(&r));
        match m("100 usd to try").unwrap() {
            FxOutcome::Money { text, raw, from, to, rate } => {
                assert_eq!((text.as_str(), raw, from.as_str(), to.as_str(), rate), ("₺4.000", 4000.0, "USD", "TRY", 40.0));
            }
            o => panic!("{o:?}"),
        }
        assert!(matches!(m("50 euro kaç tl").unwrap(), FxOutcome::Money { ref to, .. } if to == "TRY"));
        assert!(matches!(m("50 euro kac tl").unwrap(), FxOutcome::Money { ref to, .. } if to == "TRY"));
        assert!(matches!(m("100usd to idr=").unwrap(), FxOutcome::Money { ref to, .. } if to == "IDR"));
        assert!(matches!(m("1.500 tl").unwrap(), FxOutcome::Money { ref from, ref to, .. } if from == "TRY" && to == "USD"));
        assert!(matches!(m("5 dolar").unwrap(), FxOutcome::Money { ref from, .. } if from == "USD"));
        assert!(matches!(m("2 usd Karşılığı try?").unwrap(), FxOutcome::Money { .. }));
        // /i never maps ı to I (non-ASCII to ASCII), so an all-caps Turkish keyword does not match in JS either
        assert_eq!(m("2 usd KARŞILIĞI try"), None);
        assert_eq!(m("100 usd to xyz"), Some(FxOutcome::Error("Bilinmeyen para birimi: xyz".into())));
        assert_eq!(fx_eval("100 usd to try", None), Some(FxOutcome::Pending));
        assert_eq!(m(""), None);
        assert_eq!(m("  =  "), None);
        assert_eq!(m("abc def ghi"), None);
    }

    #[test]
    fn gold_and_the_way_back() {
        let mut r = rates();
        r.insert(GOLD.into(), 0.01);
        let m = |s: &str| match fx_eval(s, Some(&r)) {
            Some(FxOutcome::Money { text, from, to, .. }) => format!("{from} {to} {text}"),
            x => format!("{x:?}"),
        };
        assert_eq!(m("2 gram altın kaç tl"), "GAU TRY ₺8.000");
        assert_eq!(m("1 altın"), "GAU TRY ₺4.000");
        assert_eq!(m("10.000 tl kaç gram altın"), "TRY GAU 2,50 gram");
        assert_eq!(fx_ask(100.0, "USD", "TRY"), "100 dolar kaç tl");
        assert_eq!(fx_ask(12.345, "TRY", GOLD), "12,35 tl kaç gram altın");
        for (a, f, t) in [(1250.5, "TRY", "EUR"), (3.0, GOLD, "USD"), (7.25, "IDR", "GBP")] {
            let back = |en: bool| {
                let go = || match fx_eval(&fx_ask(a, f, t), Some(&r)) {
                    Some(FxOutcome::Money { raw, from, to, rate, .. }) => (from == f && to == t, (raw / rate * 100.0).round() / 100.0),
                    x => panic!("{x:?}"),
                };
                if en { lang::in_english(go) } else { go() }
            };
            assert_eq!(back(false), (true, a));
            assert_eq!(back(true), (true, a));
        }
    }

    #[test]
    fn eval_plain_math_and_units() {
        let r = rates();
        assert_eq!(fx_eval("1.500.000 × 12%", Some(&r)), Some(FxOutcome::Plain { text: "180.000".into(), raw: 180000.0 }));
        assert_eq!(fx_eval("2+2", None), Some(FxOutcome::Plain { text: "4".into(), raw: 4.0 }));
        assert_eq!(
            fx_eval("5 km to m", Some(&r)),
            Some(FxOutcome::Plain { text: "5.000 m".into(), raw: 5000.0 })
        );
        assert_eq!(fx_eval("1+", None), None);
    }
}
