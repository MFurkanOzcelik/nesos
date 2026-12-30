//! Small helpers that reproduce JavaScript semantics the reference relies on (whitespace set,
//! `Math.round`, `Number.prototype.toPrecision`, `String(number)`, ...). Private to the crate.

/// JS `\s` / `String.prototype.trim` whitespace set (differs from Rust's `char::is_whitespace`:
/// U+FEFF is included, U+0085 is not).
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// JS `String.prototype.trim`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JS `Math.round`: ties go toward +infinity (Rust's `round` goes away from zero).
pub(crate) fn js_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// JS `**`: unlike `powf`, `1 ** NaN` and `(+-1) ** Infinity` are NaN.
pub(crate) fn js_pow(b: f64, e: f64) -> f64 {
    if e.is_nan() || (e.is_infinite() && b.abs() == 1.0) {
        return f64::NAN;
    }
    b.powf(e)
}

/// app.js `clamp = (v, a, b) => Math.min(b, Math.max(a, v))` (not `f64::clamp`: no panic, same NaN rules).
pub(crate) fn clamp(v: f64, a: f64, b: f64) -> f64 {
    b.min(a.max(v))
}

fn digits_to_string(d: &[u8]) -> String {
    d.iter().map(|x| (b'0' + x) as char).collect()
}

/// Increment a decimal digit vector in place; returns true when a new leading digit was needed.
fn increment(d: &mut Vec<u8>) -> bool {
    let mut k = d.len();
    loop {
        if k == 0 {
            d.insert(0, 1);
            return true;
        }
        k -= 1;
        if d[k] == 9 {
            d[k] = 0;
        } else {
            d[k] += 1;
            return false;
        }
    }
}

/// The first `n` significant decimal digits of a positive finite `x`, rounded half-up on the exact
/// binary value (what `toPrecision`/`toExponential` do; Rust's formatter rounds half-even), plus
/// the decimal exponent of the first digit.
pub(crate) fn sig_digits(x: f64, n: usize) -> (String, i32) {
    // Extra digits make the truncation exact enough: only a >=5 test on digit n+1 is needed.
    let s = format!("{:.*e}", n + 40, x);
    let (mant, exp) = s.split_once('e').expect("exp format");
    let mut exp: i32 = exp.parse().expect("exp int");
    let digits: Vec<u8> = mant.bytes().filter(|b| *b != b'.').map(|b| b - b'0').collect();
    let mut d: Vec<u8> = digits[..n].to_vec();
    if digits[n] >= 5 && increment(&mut d) {
        d.pop();
        exp += 1;
    }
    (digits_to_string(&d), exp)
}

/// `+v.toPrecision(12)` (reference: nfmt and the clipboard text of the calculator).
pub(crate) fn to_precision12(v: f64) -> f64 {
    if v == 0.0 {
        return 0.0; // toPrecision of -0 has no sign, so +"0.000..." is +0
    }
    if !v.is_finite() {
        return v;
    }
    let (d, e) = sig_digits(v.abs(), 12);
    let r: f64 = format!("{d}e{}", e - 11).parse().expect("float");
    if v < 0.0 { -r } else { r }
}

/// `v.toExponential(6)` for finite non-zero `v`.
pub(crate) fn to_exponential6(v: f64) -> String {
    let (d, e) = sig_digits(v.abs(), 7);
    format!(
        "{}{}.{}e{}{}",
        if v < 0.0 { "-" } else { "" },
        &d[..1],
        &d[1..],
        if e < 0 { "-" } else { "+" },
        e.abs()
    )
}

/// Fixed-point rounding to `frac` decimals, half away from zero, of a non-negative number. Like
/// ICU (Intl.NumberFormat) it rounds the *shortest round-trip decimal* of the double, not its exact
/// binary value: 1234567.891 stays 1234567.891 instead of ...8910000001. Returns (integer digits,
/// fraction digits padded to `frac`).
pub(crate) fn fixed_half_up(x: f64, frac: usize) -> (String, String) {
    let (int, mut fr) = if x == 0.0 {
        ("0".to_string(), String::new())
    } else {
        let s = format!("{:e}", x);
        let (mant, exp) = s.split_once('e').expect("exp format");
        let e: i32 = exp.parse().expect("exp int");
        let digits: String = mant.chars().filter(|c| *c != '.').collect();
        if e >= 0 {
            let il = e as usize + 1;
            let mut d = digits.clone();
            while d.len() < il {
                d.push('0');
            }
            (d[..il].to_string(), d[il..].to_string())
        } else {
            ("0".to_string(), format!("{}{}", "0".repeat((-e - 1) as usize), digits))
        }
    };
    let mut int_len = int.len();
    let round_up = fr.as_bytes().get(frac).is_some_and(|b| *b >= b'5');
    fr.truncate(frac);
    while fr.len() < frac {
        fr.push('0');
    }
    let mut digits: Vec<u8> = int.bytes().chain(fr.bytes()).map(|b| b - b'0').collect();
    if round_up && increment(&mut digits) {
        int_len += 1;
    }
    let (a, b) = digits.split_at(int_len);
    (digits_to_string(a), digits_to_string(b))
}

/// Group integer digits with `.` (tr-TR; minimum grouping digits is 1, so "1.000"), or with `,`
/// in English.
pub(crate) fn group_tr(int: &str) -> String {
    let n = int.len();
    let mut out = String::with_capacity(n + n / 3);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(if adacik_core::lang::english() { ',' } else { '.' });
        }
        out.push(c);
    }
    out
}

/// A line typed while the interface is English, with its number marks the Turkish way round
/// ("1,234.5" -> "1.234,5"): the readers below know only those.
pub(crate) fn marks(s: &str) -> std::borrow::Cow<'_, str> {
    if !adacik_core::lang::english() {
        return s.into();
    }
    let c: Vec<char> = s.chars().collect();
    let swap = |(i, x): (usize, &char)| match x {
        '.' | ',' if c.get(i + 1).is_some_and(char::is_ascii_digit) => if *x == '.' { ',' } else { '.' },
        x => *x,
    };
    c.iter().enumerate().map(swap).collect::<String>().into()
}

/// JS `String(number)`.
pub(crate) fn num_to_string(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let s = format!("{:e}", v.abs()); // shortest round-trip digits, e.g. "1.2345e-7"
    let (mant, exp) = s.split_once('e').expect("exp format");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n: i32 = exp.parse::<i32>().expect("exp int") + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let es = format!("{}{}", if e < 0 { "-" } else { "+" }, e.abs());
        if k == 1 { format!("{digits}e{es}") } else { format!("{}.{}e{es}", &digits[..1], &digits[1..]) }
    };
    format!("{sign}{body}")
}

/// JS `parseFloat` for the digit/dot/exponent slices the calculator tokenizer produces: longest
/// valid decimal prefix, NaN when there is none.
pub(crate) fn parse_float_prefix(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i;
    let mut end = i;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        digits += j - i - 1;
        if digits > 0 {
            end = j;
        }
    }
    if digits == 0 {
        return f64::NAN;
    }
    let mut stop = end;
    if stop < b.len() && (b[stop] == b'e' || b[stop] == b'E') {
        let mut j = stop + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let ds = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > ds {
            stop = j;
        }
    }
    let t = &s[..stop];
    let t = t.strip_suffix('.').unwrap_or(t);
    t.parse().unwrap_or(f64::NAN)
}

/// JS `Number(string)` (used by the timer's `h:m:s` parser): whitespace-trimmed, empty is 0,
/// hex/octal/binary prefixes, `Infinity`, decimal with optional exponent; anything else is NaN.
pub(crate) fn js_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> Option<f64> {
        let rest = t.strip_prefix(p)?;
        if rest.is_empty() {
            return Some(f64::NAN);
        }
        let mut v = 0.0f64;
        for c in rest.chars() {
            v = v * r as f64 + c.to_digit(r)? as f64;
        }
        Some(v)
    };
    for (lo, up, r) in [("0x", "0X", 16), ("0o", "0O", 8), ("0b", "0B", 2)] {
        if t.starts_with(lo) || t.starts_with(up) {
            return radix(&t[..2], r).unwrap_or(f64::NAN);
        }
    }
    let (neg, body) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    let v = if body == "Infinity" {
        f64::INFINITY
    } else {
        // StrDecimalLiteral: digits [. digits] [e[+-]digits] with at least one mantissa digit.
        let b = body.as_bytes();
        let mut i = 0;
        let mut nd = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            nd += 1;
        }
        if i < b.len() && b[i] == b'.' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
                nd += 1;
            }
        }
        if nd == 0 {
            return f64::NAN;
        }
        if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
            i += 1;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                i += 1;
            }
            let ds = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i == ds {
                return f64::NAN;
            }
        }
        if i != b.len() {
            return f64::NAN;
        }
        let norm = body.strip_suffix('.').unwrap_or(body);
        match norm.replace(".e", "e").replace(".E", "E").parse::<f64>() {
            Ok(v) => v,
            Err(_) => return f64::NAN,
        }
    };
    if neg { -v } else { v }
}
