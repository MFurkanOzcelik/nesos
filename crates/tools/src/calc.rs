//! Calculator: natural-language input, units, history. Translation of app.js "calculator" block
//! (`UNITS`, `convert`, `calcEval`, `nfmt` and the evaluation parts of `vCalc`, lines ~1588-1665).

use crate::js::{marks, 
    group_tr, fixed_half_up, is_js_space, js_pow, js_round, num_to_string, parse_float_prefix, to_exponential6,
    to_precision12, trim,
};
use adacik_core::{lang, say};

/// Result of an evaluation: the value plus a display unit when the input was a conversion.
#[derive(Debug, Clone, PartialEq)]
pub struct CalcResult {
    pub v: f64,
    pub unit: Option<String>,
}

/// Every `throw new Error(..)` of the reference, plus the one case where JS would crash with a
/// TypeError (converting a sub-expression that evaluated to `null`) and a depth guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalcError {
    /// 'char': character the tokenizer does not know.
    Char,
    /// 'units': unknown unit or units of different kinds.
    Units,
    /// 'fact': factorial of a negative or fractional number.
    Fact,
    /// 'end': expression ended early.
    End,
    /// 'tok': unexpected token / unknown identifier.
    Token,
    /// 'trail': tokens left over after the expression.
    Trailing,
    /// JS TypeError on `v.v` when the unit operand evaluated to nothing.
    NoValue,
    /// Added: nesting limit. JS overflows its stack (RangeError, caught by callers); Rust would abort.
    Depth,
}

/// One calculator history entry (`S.calcHist[i]`: `{ e, r, v }`). At most [`HIST_MAX`] are kept.
#[derive(Debug, Clone, PartialEq)]
pub struct CalcHistEntry {
    /// Expression as typed (trimmed).
    pub e: String,
    /// Formatted result shown in the list.
    pub r: String,
    /// Raw value (reloaded into the input as `String(v)` when the row is clicked).
    pub v: f64,
}

pub const HIST_MAX: usize = 30;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Len,
    Mass,
    Vol,
    Time,
    Data,
    Spd,
    Temp,
}

/// The short name of a unit written out in Turkish or English; anything else stays as it is.
fn short(name: &str) -> &str {
    match name {
        "metre" | "metres" | "meter" | "meters" => "m",
        "kilometre" | "kilometres" | "kilometer" | "kilometers" => "km",
        "santim" | "santimetre" | "centimetre" | "centimetres" | "centimeter" | "centimeters" => "cm",
        "milimetre" | "millimetre" | "millimetres" | "millimeter" | "millimeters" => "mm",
        "mil" | "mile" | "miles" => "mi",
        "yard" | "yards" => "yd",
        "foot" | "feet" => "ft",
        "inç" | "inch" | "inches" => "in",
        "kilo" | "kilos" | "kilogram" | "kilograms" => "kg",
        "gram" | "grams" | "gr" => "g",
        "pound" | "pounds" => "lb",
        "ounce" | "ounces" => "oz",
        "ton" | "tonne" | "tonnes" => "t",
        "litre" | "litres" | "liter" | "liters" | "lt" => "l",
        "gallon" | "gallons" => "gal",
        "cups" => "cup",
        "saniye" | "sn" | "second" | "seconds" => "s",
        "dakika" | "dk" | "minute" | "minutes" | "mins" => "min",
        "saat" | "sa" | "hour" | "hours" | "hrs" => "h",
        "gün" => "day",
        "hafta" | "weeks" => "week",
        "celsius" => "c",
        "fahrenheit" => "f",
        "kelvin" => "k",
        n => n,
    }
}

/// app.js `UNITS`: short name -> (kind, factor to the base unit). Temperature has no factor.
fn unit_info(name: &str) -> Option<(Kind, f64)> {
    use Kind::*;
    Some(match name {
        "m" => (Len, 1.0),
        "km" => (Len, 1000.0),
        "cm" => (Len, 0.01),
        "mm" => (Len, 0.001),
        "mi" => (Len, 1609.344),
        "yd" => (Len, 0.9144),
        "ft" => (Len, 0.3048),
        "in" => (Len, 0.0254),
        "kg" => (Mass, 1.0),
        "g" => (Mass, 0.001),
        "mg" => (Mass, 1e-6),
        "lb" | "lbs" => (Mass, 0.45359237),
        "oz" => (Mass, 0.028349523125),
        "t" => (Mass, 1000.0),
        "l" => (Vol, 1.0),
        "ml" => (Vol, 0.001),
        "gal" => (Vol, 3.785411784),
        "cup" => (Vol, 0.2365882365),
        "s" | "sec" => (Time, 1.0),
        "min" => (Time, 60.0),
        "h" | "hr" => (Time, 3600.0),
        "day" | "days" => (Time, 86400.0),
        "week" => (Time, 604800.0),
        "b" => (Data, 1.0),
        "kb" => (Data, 1024.0),
        "mb" => (Data, 1048576.0),
        "gb" => (Data, 1073741824.0),
        "tb" => (Data, 1099511627776.0),
        "kmh" => (Spd, 1.0 / 3.6),
        "mph" => (Spd, 0.44704),
        "ms" => (Spd, 1.0),
        "c" | "f" | "k" => (Temp, 0.0),
        _ => return None,
    })
}

/// app.js `convert(v, a, b)`.
pub fn convert(v: f64, a: &str, b: &str) -> Result<f64, CalcError> {
    let (a, b) = (short(a), short(b));
    let (ka, fa) = unit_info(a).ok_or(CalcError::Units)?;
    let (kb, fb) = unit_info(b).ok_or(CalcError::Units)?;
    if ka != kb {
        return Err(CalcError::Units);
    }
    if ka != Kind::Temp {
        return Ok(v * fa / fb);
    }
    let k = match a {
        "c" => v + 273.15,
        "f" => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    };
    Ok(match b {
        "c" => k - 273.15,
        "f" => (k - 273.15) * 9.0 / 5.0 + 32.0,
        _ => k,
    })
}

fn is_line_term(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The unit regex `^(.+?)\s*(°?[a-z]+)\s+(?:to|in|->|=)\s+(°?[a-z]+)$` hand-matched with the same
/// lazy-prefix order, plus "kaç" ("5 mil kaç km") and Turkish letters in the units. Returns (operand, from unit with optional °, to unit with optional °).
fn match_unit_expr(s: &[char]) -> Option<(String, String, String)> {
    fn skip_ws(s: &[char], mut p: usize) -> usize {
        while p < s.len() && is_js_space(s[p]) {
            p += 1;
        }
        p
    }
    fn unit(s: &[char], mut p: usize) -> Option<(usize, usize)> {
        let start = p;
        if s.get(p) == Some(&'°') {
            p += 1;
        }
        let letters = p;
        while p < s.len() && (s[p].is_ascii_lowercase() || "çğıöşü".contains(s[p])) {
            p += 1;
        }
        (p > letters).then_some((start, p))
    }
    for i in 1..=s.len() {
        if is_line_term(s[i - 1]) {
            return None; // `.` cannot cross a line terminator, so longer prefixes are impossible too
        }
        let p = skip_ws(s, i);
        let Some((u1s, u1e)) = unit(s, p) else { continue };
        let p = skip_ws(s, u1e);
        if p == u1e {
            continue; // \s+ needs at least one space
        }
        let rest: String = s[p..].iter().take(3).collect();
        let op_len = if rest == "kaç" {
            3
        } else if rest.starts_with("to") || rest.starts_with("in") || rest.starts_with("->") {
            2
        } else if rest.starts_with('=') {
            1
        } else {
            continue;
        };
        let q = p + op_len;
        let p = skip_ws(s, q);
        if p == q {
            continue;
        }
        let Some((u2s, u2e)) = unit(s, p) else { continue };
        if u2e != s.len() {
            continue;
        }
        return Some((s[..i].iter().collect(), s[u1s..u1e].iter().collect(), s[u2s..u2e].iter().collect()));
    }
    None
}

/// `s.replace(/([\d.]+)\s*%\s*of\s*/g, '($1/100)*')`.
fn replace_percent_of(s: &[char]) -> String {
    let is_num = |c: char| c.is_ascii_digit() || c == '.';
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if is_num(s[i]) {
            let mut j = i;
            while j < s.len() && is_num(s[j]) {
                j += 1;
            }
            let mut p = j;
            while p < s.len() && is_js_space(s[p]) {
                p += 1;
            }
            if s.get(p) == Some(&'%') {
                p += 1;
                while p < s.len() && is_js_space(s[p]) {
                    p += 1;
                }
                if s.get(p) == Some(&'o') && s.get(p + 1) == Some(&'f') {
                    p += 2;
                    while p < s.len() && is_js_space(s[p]) {
                        p += 1;
                    }
                    let num: String = s[i..j].iter().collect();
                    out.push_str(&format!("({num}/100)*"));
                    i = p;
                    continue;
                }
            }
            // No match at `i`; a match starting later inside the run would fail the same way.
            out.extend(&s[i..j]);
            i = j;
            continue;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

/// `s.replace(/([\d.]+)\s*['’]?\s*(?:n?[ıiuü]n)\s*%\s*([\d.]+)\s*['’]?\s*(?:s?[ıiuü])?/g, '($1*$2/100)')`
/// (Turkish "80'in %12'si").
fn replace_turkish_percent(s: &[char]) -> String {
    let is_num = |c: char| c.is_ascii_digit() || c == '.';
    let is_vowel = |c: char| matches!(c, 'ı' | 'i' | 'u' | 'ü');
    let ws = |mut p: usize| {
        while p < s.len() && is_js_space(s[p]) {
            p += 1;
        }
        p
    };
    let quote = |p: usize| if matches!(s.get(p), Some('\'') | Some('’')) { p + 1 } else { p };
    let try_at = |i: usize| -> Option<(usize, String, String)> {
        let mut j = i;
        while j < s.len() && is_num(s[j]) {
            j += 1;
        }
        if j == i {
            return None;
        }
        let a: String = s[i..j].iter().collect();
        let mut p = quote(ws(j));
        p = ws(p);
        if s.get(p) == Some(&'n') {
            p += 1;
        }
        if !s.get(p).copied().is_some_and(is_vowel) {
            return None;
        }
        p += 1;
        if s.get(p) != Some(&'n') {
            return None;
        }
        p = ws(p + 1);
        if s.get(p) != Some(&'%') {
            return None;
        }
        p = ws(p + 1);
        let q = p;
        while p < s.len() && is_num(s[p]) {
            p += 1;
        }
        if p == q {
            return None;
        }
        let b: String = s[q..p].iter().collect();
        p = ws(quote(ws(p)));
        // optional suffix `s?[ıiuü]` (greedy; absent when it does not fit)
        if s.get(p) == Some(&'s') && s.get(p + 1).copied().is_some_and(is_vowel) {
            p += 2;
        } else if s.get(p).copied().is_some_and(is_vowel) {
            p += 1;
        }
        Some((p, a, b))
    };
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if is_num(s[i]) {
            if let Some((end, a, b)) = try_at(i) {
                out.push_str(&format!("({a}*{b}/100)"));
                i = end;
                continue;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Id(String),
    Op(char),
}

fn tokenize(s: &[char]) -> Result<Vec<Tok>, CalcError> {
    let mut tk = Vec::new();
    let mut i = 0;
    let is_num = |c: char| c.is_ascii_digit() || c == '.';
    while i < s.len() {
        let c = s[i];
        if is_js_space(c) {
            i += 1;
            continue;
        }
        if is_num(c) {
            let mut j = i;
            while j < s.len() && is_num(s[j]) {
                j += 1;
            }
            // "1.2.3": the reference silently read 1.2.
            if s[i..j].iter().filter(|c| **c == '.').count() > 1 {
                return Err(CalcError::Char);
            }
            if s.get(j) == Some(&'e') && s.get(j + 1).is_some_and(|c| c.is_ascii_digit() || *c == '+' || *c == '-') {
                j += 1;
                if matches!(s.get(j), Some('+') | Some('-')) {
                    j += 1;
                }
                while s.get(j).is_some_and(|c| c.is_ascii_digit()) {
                    j += 1;
                }
            }
            let text: String = s[i..j].iter().collect();
            tk.push(Tok::Num(parse_float_prefix(&text)));
            i = j;
            continue;
        }
        if c.is_ascii_lowercase() || c == 'π' || c == '√' {
            let mut j = i;
            if c == 'π' || c == '√' {
                j += 1;
            } else {
                while j < s.len() && s[j].is_ascii_lowercase() {
                    j += 1;
                }
            }
            // "3x4", "3 x 4"
            tk.push(if s[i..j] == ['x'] { Tok::Op('*') } else { Tok::Id(s[i..j].iter().collect()) });
            i = j;
            continue;
        }
        if "+-*/^()%!".contains(c) {
            tk.push(Tok::Op(c));
            i += 1;
            continue;
        }
        return Err(CalcError::Char);
    }
    Ok(tk)
}

/// Nesting limit (see [`CalcError::Depth`]).
const MAX_DEPTH: u32 = 200;

struct Parser {
    tk: Vec<Tok>,
    p: usize,
    deg: bool,
    ans: f64,
    depth: u32,
    /// The term read last is a bare percentage ("10%", "%10").
    pct: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tk.get(self.p)
    }
    fn eat(&mut self, c: char) -> bool {
        if self.tk.get(self.p) == Some(&Tok::Op(c)) {
            self.p += 1;
            true
        } else {
            false
        }
    }
    fn enter(&mut self) -> Result<(), CalcError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { Err(CalcError::Depth) } else { Ok(()) }
    }
    fn rad(&self, x: f64) -> f64 {
        if self.deg { x * std::f64::consts::PI / 180.0 } else { x }
    }
    fn unrad(&self, x: f64) -> f64 {
        if self.deg { x * 180.0 / std::f64::consts::PI } else { x }
    }
    /// app.js `FN` table; `None` when the identifier is not a function.
    fn func(&self, name: &str, x: f64) -> Option<f64> {
        Some(match name {
            "sin" => self.rad(x).sin(),
            "cos" => self.rad(x).cos(),
            // No tangent there; the reference showed the rounding error, 1.63e+16.
            "tan" if self.deg && (x % 180.0).abs() == 90.0 => f64::NAN,
            "tan" => self.rad(x).tan(),
            "asin" => self.unrad(x.asin()),
            "acos" => self.unrad(x.acos()),
            "atan" => self.unrad(x.atan()),
            "ln" => x.ln(),
            "log" => x.log10(),
            "sqrt" | "√" => x.sqrt(),
            "abs" => x.abs(),
            "round" => js_round(x),
            "floor" => x.floor(),
            "ceil" => x.ceil(),
            _ => return None,
        })
    }
    /// app.js `startsPrimary`: implicit multiplication ("2pi", "3(4)").
    fn starts_primary(&self) -> bool {
        matches!(self.peek(), Some(Tok::Num(_)) | Some(Tok::Id(_)) | Some(Tok::Op('(')))
    }
    fn expr(&mut self) -> Result<f64, CalcError> {
        let mut v = self.term()?;
        // "200+10%" is a tenth of the 200 more; "10%+5%" just adds up.
        let mut pct = self.pct;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                self.pct = false;
                return Ok(v);
            };
            let t = self.term()?;
            v += sign * if self.pct && !pct { v * t } else { t };
            pct &= self.pct;
        }
    }
    fn term(&mut self) -> Result<f64, CalcError> {
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
                self.pct = false;
            } else if self.eat('/') {
                v /= self.unary()?;
                self.pct = false;
            } else if self.starts_primary() {
                v *= self.unary()?;
                self.pct = false;
            } else {
                return Ok(v);
            }
        }
    }
    fn unary(&mut self) -> Result<f64, CalcError> {
        self.enter()?;
        let r = if self.eat('-') {
            self.unary().map(|v| -v)
        } else if self.eat('+') {
            self.unary()
        } else if self.eat('%') {
            // "%20" as it is written in Turkish
            self.power().map(|v| {
                self.pct = true;
                v / 100.0
            })
        } else {
            self.power()
        };
        self.depth -= 1;
        r
    }
    fn power(&mut self) -> Result<f64, CalcError> {
        let b = self.postfix()?;
        if self.eat('^') {
            let e = self.unary()?;
            self.pct = false;
            return Ok(js_pow(b, e));
        }
        Ok(b)
    }
    fn postfix(&mut self) -> Result<f64, CalcError> {
        let mut v = self.primary()?;
        self.pct = false;
        loop {
            if self.eat('%') {
                v /= 100.0;
                self.pct = true;
            } else if self.eat('!') {
                v = fact(v)?;
                self.pct = false;
            } else {
                return Ok(v);
            }
        }
    }
    fn primary(&mut self) -> Result<f64, CalcError> {
        let t = self.tk.get(self.p).cloned();
        self.p += 1;
        let Some(t) = t else { return Err(CalcError::End) };
        match t {
            Tok::Num(v) => Ok(v),
            Tok::Op('(') => {
                self.enter()?;
                let v = self.expr();
                self.depth -= 1;
                let v = v?;
                self.eat(')');
                Ok(v)
            }
            Tok::Id(name) => {
                if self.func(&name, 0.0).is_some() {
                    let x = if self.eat('(') {
                        self.enter()?;
                        let v = self.expr();
                        self.depth -= 1;
                        let v = v?;
                        self.eat(')');
                        v
                    } else {
                        self.enter()?;
                        let v = self.power();
                        self.depth -= 1;
                        v?
                    };
                    return Ok(self.func(&name, x).expect("checked above"));
                }
                match name.as_str() {
                    "pi" | "π" => Ok(std::f64::consts::PI),
                    "e" => Ok(std::f64::consts::E),
                    // reference: ans || 0 (NaN and 0 both fall back to 0)
                    "ans" => Ok(if self.ans.is_nan() { 0.0 } else { self.ans }),
                    _ => Err(CalcError::Token),
                }
            }
            _ => Err(CalcError::Token),
        }
    }
}

/// app.js `fact`: 171! is already Infinity; the cap keeps huge inputs from looping for minutes.
/// Quirk kept: NaN passes the checks and yields 1.
fn fact(n: f64) -> Result<f64, CalcError> {
    let frac = n % 1.0;
    if n < 0.0 || (frac != 0.0 && !frac.is_nan()) {
        return Err(CalcError::Fact);
    }
    if n > 170.0 {
        return Ok(f64::INFINITY);
    }
    let mut r = 1.0;
    let mut k = 2.0;
    while k <= n {
        r *= k;
        k += 1.0;
    }
    Ok(r)
}

/// Drops the thousands separators `sep` accepts: "1.250,50" -> "1250,50", "1 000" -> "1000". A
/// group is one to three digits (not starting with 0) followed by whole blocks of three, so
/// "0.125", "2.5" and "1234.567" stay as they are, and so does "2 50" (two factors).
fn ungroup(s: &str, sep: fn(char) -> bool) -> String {
    let c: Vec<char> = s.chars().collect();
    let dig = |i: usize| c.get(i).is_some_and(|x| x.is_ascii_digit());
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        if !dig(i) {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while dig(j) {
            j += 1;
        }
        out.extend(&c[i..j]);
        // Behind a decimal point it is a fraction, not the start of a number.
        let starts = i == 0 || !matches!(c[i - 1], '.' | ',');
        if starts && j - i <= 3 && c[i] != '0' {
            let mut k = j;
            while c.get(k).copied().is_some_and(sep) && dig(k + 1) && dig(k + 2) && dig(k + 3) && !dig(k + 4) {
                k += 4;
            }
            // "1.234.5" is no grouped number: left for the tokenizer to refuse.
            if !(c.get(k) == Some(&'.') && sep('.') && dig(k + 1)) {
                out.extend(c[j..k].iter().filter(|x| x.is_ascii_digit()));
                j = k;
            }
        }
        i = j;
    }
    out
}

/// app.js `calcEval(src, deg, ans)`, plus Turkish thousands separators: results are written as
/// "1.250,5", so that has to read back as the same number (the reference took "1.250" for 1,25).
/// `Ok(None)` is the reference's `null` (empty input).
/// `deg` = trig functions work in degrees; `ans` = value of the `ans` constant.
pub fn calc_eval(src: &str, deg: bool, ans: f64) -> Result<Option<CalcResult>, CalcError> {
    calc_eval_plain(&ungroup(&marks(src), |c| c == '.'), deg, ans)
}

/// [`calc_eval`] for text whose dots are decimal points already.
pub(crate) fn calc_eval_plain(src: &str, deg: bool, ans: f64) -> Result<Option<CalcResult>, CalcError> {
    let lowered = ungroup(trim(src), is_js_space).to_lowercase().replace(',', ".").replace('×', "*").replace('÷', "/").replace('−', "-");
    let mut lowered = lowered.replace('²', "^2").replace('³', "^3");
    for (a, b) in [("km/saat", "kmh"), ("km/sa", "kmh"), ("km/h", "kmh"), ("m/sn", "ms"), ("m/s", "ms")] {
        lowered = lowered.replace(a, b);
    }
    if lowered.is_empty() {
        return Ok(None);
    }
    let chars: Vec<char> = lowered.chars().collect();
    if let Some((operand, a, b)) = match_unit_expr(&chars) {
        let v = calc_eval_plain(&operand, deg, ans)?.ok_or(CalcError::NoValue)?;
        let a = a.replacen('°', "", 1);
        let b_plain = b.replacen('°', "", 1);
        let unit = match b_plain.as_str() {
            "c" | "f" => format!("°{}", b_plain.to_uppercase()),
            "kmh" => "km/h".into(),
            "ms" => "m/s".into(),
            _ => b,
        };
        return Ok(Some(CalcResult { v: convert(v.v, &a, &b_plain)?, unit: Some(unit) }));
    }
    let s = replace_percent_of(&chars);
    let s = replace_turkish_percent(&s.chars().collect::<Vec<_>>());
    let tk = tokenize(&s.chars().collect::<Vec<_>>())?;
    let mut ps = Parser { tk, p: 0, deg, ans, depth: 0, pct: false };
    let v = ps.expr()?;
    if ps.p < ps.tk.len() {
        return Err(CalcError::Trailing);
    }
    Ok(Some(CalcResult { v, unit: None }))
}

/// 12 significant digits hide what binary fractions add ("0.30000000000000004"); a whole number
/// has nothing to hide and keeps all of its digits.
fn tidy(v: f64) -> f64 {
    if v.fract() == 0.0 && v.abs() < 1e15 { v } else { to_precision12(v) }
}

/// A converted value as people read it: four decimals, five significant digits below 1.
fn round_unit(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() || v.abs() < 1e-9 {
        return v;
    }
    let decimals = if v.abs() >= 1.0 { 4 } else { 4 - v.abs().log10().floor() as i32 };
    let k = 10f64.powi(decimals);
    (v * k).round() / k
}

/// app.js `nfmt(v)`: 12 significant digits, tr-TR grouping, up to 10 decimals; exponent form for
/// very large/small values; "Hata" for NaN/Infinity.
pub fn nfmt(v: f64) -> String {
    if !v.is_finite() {
        return say!("Hata", "Error").into();
    }
    let r = tidy(v);
    if r.abs() >= 1e15 || (r != 0.0 && r.abs() < 1e-9) {
        return to_exponential6(r);
    }
    let (i, f) = fixed_half_up(r.abs(), 10);
    let f = f.trim_end_matches('0');
    let mut out = String::new();
    if r < 0.0 {
        out.push('-');
    }
    out.push_str(&group_tr(&i));
    if !f.is_empty() {
        out.push(lang::point());
        out.push_str(f);
    }
    out
}

/// `nfmt(r.v) + (r.unit ? ' ' + r.unit : '')` as used by live preview, commit and fx.
pub fn format_result(r: &CalcResult) -> String {
    match &r.unit {
        Some(u) => format!("{} {}", nfmt(round_unit(r.v)), u),
        None => nfmt(r.v),
    }
}

/// Initial `ans` of vCalc: `S.calcHist[0]?.v || 0`.
pub fn initial_ans(hist: &[CalcHistEntry]) -> f64 {
    match hist.first() {
        Some(h) if !h.v.is_nan() => h.v,
        _ => 0.0,
    }
}

/// vCalc `live`: text for the result label and whether it gets the "ok" style.
/// Empty input shows "0"; an error shows "…" (or "0" while the box is empty).
pub fn live_text(src: &str, deg: bool, ans: f64) -> (String, bool) {
    match calc_eval(src, deg, ans) {
        Ok(Some(r)) => (format_result(&r), true),
        Ok(None) => ("0".into(), false),
        Err(_) => (if trim(src).is_empty() { "0" } else { "…" }.into(), false),
    }
}

/// What Enter does in vCalc (`commit`).
#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    /// Text for the result label (`out`).
    pub text: String,
    /// New value of `ans`.
    pub ans: f64,
    /// Text copied to the clipboard: `String(+r.v.toPrecision(12))` with a decimal comma.
    pub clipboard: String,
}

/// vCalc `commit`: evaluates, pushes the entry to the front of `hist` (capped at 30). `Ok(None)`
/// for empty input (nothing happens); `Err` makes the UI show "Hata".
pub fn commit(hist: &mut Vec<CalcHistEntry>, src: &str, deg: bool, ans: f64) -> Result<Option<Commit>, CalcError> {
    let Some(r) = calc_eval(src, deg, ans)? else { return Ok(None) };
    let out = format_result(&r);
    hist.insert(0, CalcHistEntry { e: trim(src).to_string(), r: out.clone(), v: r.v });
    hist.truncate(HIST_MAX);
    Ok(Some(Commit { text: out, ans: r.v, clipboard: input_text(tidy(r.v)) }))
}

/// A number as this calculator reads it back: a decimal comma, because "1.125" is one thousand
/// one hundred twenty-five here.
fn input_text(v: f64) -> String {
    num_to_string(v).replace('.', &lang::point().to_string())
}

/// vCalc history row click: `cx.value = String(h.v)`.
pub fn history_input(h: &CalcHistEntry) -> String {
    // A non-finite result is saved as JSON `null` and loads back as NaN here; in the Electron app
    // that row holds `null`, so `String(h.v)` puts "null" in the field.
    if h.v.is_nan() {
        return "null".into();
    }
    input_text(h.v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> String {
        match calc_eval(s, true, 0.0) {
            Ok(Some(r)) => format_result(&r),
            Ok(None) => "null".into(),
            Err(e) => format!("err:{e:?}"),
        }
    }

    #[test]
    fn basics_and_precedence() {
        assert_eq!(ev("1+2*3"), "7");
        assert_eq!(ev("2^3^2"), "512");
        assert_eq!(ev("-2^2"), "-4"); // unary minus wraps the power
        assert_eq!(ev("(1+2)(3+4)"), "21"); // implicit multiplication
        assert_eq!(ev("2pi"), "6,2831853072");
        assert_eq!(ev("5!"), "120");
        assert_eq!(ev("50%"), "0,5");
        assert_eq!(ev("0,1+0,2"), "0,3"); // decimal comma, 12-digit rounding hides 0.30000000000000004
        assert_eq!(ev("8 ÷ 2 × 3 − 1"), "11");
        assert_eq!(ev(""), "null");
        assert_eq!(ev("   "), "null");
    }

    #[test]
    fn trig_modes_and_ans() {
        assert_eq!(ev("sin(30)"), "0,5");
        assert_eq!(ev("cos 60"), "0,5");
        assert_eq!(ev("asin(0.5)"), "30");
        let r = calc_eval("sin(pi/2)", false, 0.0).unwrap().unwrap();
        assert_eq!(nfmt(r.v), "1");
        assert_eq!(calc_eval("ans*2", true, 21.0).unwrap().unwrap().v, 42.0);
        assert_eq!(calc_eval("ans", true, f64::NAN).unwrap().unwrap().v, 0.0);
        assert_eq!(ev("log(1000)+ln(e)"), "4");
        assert_eq!(ev("√16"), "4");
        assert_eq!(ev("sqrt(2)^2"), "2");
    }

    #[test]
    fn percent_forms() {
        assert_eq!(ev("12% of 80"), "9,6");
        assert_eq!(ev("80'in %12'si"), "9,6");
        assert_eq!(ev("80 in %12 si"), "9,6");
        assert_eq!(ev("200’ün %10’u"), "20");
        assert_eq!(ev("1.500.000 * 12%"), "180.000"); // the reference read "1.500.000" as 1.5
    }

    #[test]
    fn thousands_separators() {
        assert_eq!(ev("1.250,50+1"), "1.251,5");
        assert_eq!(ev("1.000+1"), "1.001");
        assert_eq!(ev("1 000 + 1"), "1.001");
        assert_eq!(ev("12 500,5*2"), "25.001");
        assert_eq!(ev("1.234.567,891"), "1.234.567,891"); // its own output reads back the same
        assert_eq!(ev("1.250 km to m"), "1.250.000 m");
        assert_eq!(ev("1,250 km to m"), "1.250 m"); // a decimal comma stays one inside a conversion
        assert_eq!(ev("12% of 1.500"), "180");
        assert_eq!(ev("1.500'ün %10'u"), "150");
        // still decimals
        assert_eq!(ev("0.125*2"), "0,25");
        assert_eq!(ev("1,125*2"), "2,25");
        assert_eq!(ev("2.5+1"), "3,5");
        assert_eq!(ev("3.14159*2"), "6,28318");
        assert_eq!(ev("1234.567+0"), "1.234,567");
        // still two factors
        assert_eq!(ev("2 50"), "100");
        assert_eq!(ev("2 pi"), "6,2831853072");
        // not a number in either style: an error, never a silent guess
        assert_eq!(ev("1.250.50+1"), "err:Char");
        assert_eq!(ev("1,250.50"), "err:Char");
        assert_eq!(ev("1.2.3"), "err:Char");
    }

    #[test]
    fn everyday_spellings() {
        assert_eq!(ev("3x4"), "12");
        assert_eq!(ev("3 x 4"), "12");
        assert_eq!(ev("2x(1+2)"), "6");
        assert_eq!(ev("5²"), "25");
        assert_eq!(ev("2³+1"), "9");
        assert_eq!(ev("%20"), "0,2");
        assert_eq!(ev("200*%20"), "40");
        // no angle has this tangent
        assert_eq!(ev("tan(90)"), "Hata");
        assert_eq!(ev("tan(-270)"), "Hata");
        assert_eq!(ev("tan(45)"), "1");
        // whole numbers are shown in full
        assert_eq!(ev("123456789012345"), "123.456.789.012.345");
        assert_eq!(ev("99999999*9999999"), "999.999.890.000.001");
    }

    /// "200+10%" adds a tenth of the 200, as on every pocket calculator.
    #[test]
    fn percent_added_or_taken_off() {
        assert_eq!(ev("200+10%"), "220");
        assert_eq!(ev("200-%25"), "150");
        assert_eq!(ev("100+50+10%"), "165");
        assert_eq!(ev("1.250,50 + 20%"), "1.500,6");
        // only a bare percentage: here it is a factor of its own
        assert_eq!(ev("200+50*10%"), "205");
        assert_eq!(ev("200+10%*50"), "205");
        assert_eq!(ev("200+(10%)"), "200,1");
        assert_eq!(ev("10%+5%"), "0,15");
        assert_eq!(ev("5+12% of 50"), "11");
    }

    #[test]
    fn english_units() {
        for (line, want) in [
            ("5 miles to km", 8.04672),
            ("10 inches in cm", 25.4),
            ("6 feet to meters", 1.8288),
            ("150 pounds to kg", 68.0388555),
            ("350 fahrenheit to celsius", 176.6667),
            ("0 celsius to fahrenheit", 32.0),
            ("90 minutes to hours", 1.5),
        ] {
            let v = calc_eval(line, false, 0.0).ok().flatten().unwrap_or_else(|| panic!("{line}")).v;
            assert!((v - want).abs() < 1e-3, "{line}: {v}");
        }
    }

    #[test]
    fn turkish_units() {
        assert_eq!(ev("2 saat to min"), "120 min");
        assert_eq!(ev("2 saat kaç dakika"), "120 dakika");
        assert_eq!(ev("90 dk = saat"), "1,5 saat");
        assert_eq!(ev("3 gün kaç saat"), "72 saat");
        assert_eq!(ev("5 mil kaç km"), "8,0467 km");
        assert_eq!(ev("2 kilo kaç gram"), "2.000 gram");
        assert_eq!(ev("10 inç kaç cm"), "25,4 cm");
        assert_eq!(ev("60 km/h to m/s"), "16,6667 m/s");
        assert_eq!(ev("60 mph to km/h"), "96,5606 km/h");
        assert_eq!(ev("10 m/s to km/sa"), "36 km/h");
        // small results keep their digits
        assert_eq!(ev("1 mm to km"), "0,000001 km");
        assert_eq!(ev("5 g to lb"), "0,011023 lb");
    }

    #[test]
    fn results_read_back_the_same() {
        let mut h = Vec::new();
        let c = commit(&mut h, "9/8", true, 0.0).unwrap().unwrap();
        // "1.125" would come back as one thousand one hundred twenty-five
        assert_eq!(c.clipboard, "1,125");
        assert_eq!(history_input(&h[0]), "1,125");
        assert_eq!(calc_eval(&c.clipboard, true, 0.0).unwrap().unwrap().v, 1.125);
    }

    #[test]
    fn units() {
        assert_eq!(ev("5 km to mi"), "3,1069 mi");
        assert_eq!(ev("100 c to f"), "212 °F");
        assert_eq!(ev("32 °f to °c"), "0 °C");
        assert_eq!(ev("1 gb in mb"), "1.024 mb");
        assert_eq!(ev("3 ft = in"), "36 in");
        assert_eq!(ev("5 in in cm"), "12,7 cm");
        assert_eq!(ev("2+3 km to m"), "5.000 m"); // the whole left side is the operand
        assert_eq!(ev("5 km to kg"), "err:Units");
        assert_eq!(ev("5 foo to m"), "err:Units");
        assert_eq!(ev("5 km to"), "err:Token"); // no unit match: implicit multiplication km*to, unknown id
    }

    #[test]
    fn errors() {
        assert_eq!(ev("1+"), "err:End");
        assert_eq!(ev("2 $ 3"), "err:Char");
        assert_eq!(ev("foo"), "err:Token");
        assert_eq!(ev("1)"), "err:Trailing");
        assert_eq!(ev("(-1.5)!"), "err:Fact");
        assert_eq!(ev("1/0"), "Hata");
        assert_eq!(ev("0/0"), "Hata");
        assert_eq!(ev("171!"), "Hata");
        assert_eq!(ev("(((((1"), "1"); // missing close parens are tolerated
        let deep = format!("{}1", "(".repeat(5000));
        assert_eq!(calc_eval(&deep, true, 0.0), Err(CalcError::Depth));
    }

    #[test]
    fn number_formatting() {
        assert_eq!(nfmt(1234567.891), "1.234.567,891");
        assert_eq!(nfmt(-1000.0), "-1.000");
        assert_eq!(nfmt(0.1 + 0.2), "0,3");
        assert_eq!(nfmt(1.0 / 3.0), "0,3333333333");
        assert_eq!(nfmt(1e15), "1.000000e+15");
        assert_eq!(nfmt(123456789012345678.0), "1.234568e+17");
        assert_eq!(nfmt(1e-10), "1.000000e-10"); // toExponential uses a dot, only toLocaleString localises
        assert_eq!(nfmt(0.0), "0");
        assert_eq!(nfmt(-0.0), "0");
        assert_eq!(nfmt(f64::INFINITY), "Hata");
        // exact tie on the 13th digit: JS toPrecision rounds up, Rust's formatter would go half-even
        assert_eq!(nfmt(100000000000.5), "100.000.000.001");
        // tie at the 10th decimal (2^-11): Intl rounds half away from zero
        assert_eq!(nfmt(0.00048828125), "0,0004882813");
    }

    #[test]
    fn history_commit() {
        let mut h = Vec::new();
        let c = commit(&mut h, " 2+2 ", true, 0.0).unwrap().unwrap();
        assert_eq!((c.text.as_str(), c.ans, c.clipboard.as_str()), ("4", 4.0, "4"));
        assert_eq!(h[0], CalcHistEntry { e: "2+2".into(), r: "4".into(), v: 4.0 });
        assert_eq!(commit(&mut h, "", true, 0.0).unwrap(), None);
        assert!(commit(&mut h, "1+", true, 0.0).is_err());
        let c = commit(&mut h, "1/3", true, 4.0).unwrap().unwrap();
        assert_eq!(c.clipboard, "0,333333333333");
        for i in 0..40 {
            commit(&mut h, &format!("{i}+1"), true, 0.0).unwrap();
        }
        assert_eq!(h.len(), HIST_MAX);
        assert_eq!(initial_ans(&h), 40.0);
        assert_eq!(history_input(&h[0]), "40");
        assert_eq!(initial_ans(&[]), 0.0);
    }

    #[test]
    fn live_labels() {
        assert_eq!(live_text("", true, 0.0), ("0".into(), false));
        assert_eq!(live_text("1+", true, 0.0), ("…".into(), false));
        assert_eq!(live_text("2*3", true, 0.0), ("6".into(), true));
        assert_eq!(live_text("5 km to m", true, 0.0), ("5.000 m".into(), true));
    }
}
