//! Colour helpers. The reference has no hex/rgb/hsl converter: `vColor` (app.js ~1393) only lists
//! picked swatches, `addColor` (~1392) keeps the history and `lum` (~96) decides the text colour
//! on the accent. Those three are translated here.

use crate::js::is_js_space;

/// Most colours `S.colors` keeps.
pub const COLORS_MAX: usize = 12;

/// JS `parseInt(s, 16)` as a number (NaN when no digits). Accepts leading whitespace, a sign and a
/// `0x` prefix like the reference's `parseInt(hex.slice(1), 16)`.
fn parse_int_hex(s: &str) -> f64 {
    let t = s.trim_start_matches(is_js_space);
    let (neg, t) = match t.chars().next() {
        Some('-') => (true, &t[1..]),
        Some('+') => (false, &t[1..]),
        _ => (false, t),
    };
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let mut v = 0.0f64;
    let mut any = false;
    for c in t.chars() {
        match c.to_digit(16) {
            Some(d) => {
                v = v * 16.0 + d as f64;
                any = true;
            }
            None => break,
        }
    }
    if !any {
        return f64::NAN;
    }
    if neg { -v } else { v }
}

/// JS `ToInt32` (what `>>` and `&` apply to their operands); NaN and infinities become 0.
fn to_int32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    (v.trunc().rem_euclid(4294967296.0) as u64 as u32) as i32
}

/// app.js `lum(hex)`: relative luminance (WCAG weights) of `#rrggbb`. The first character is
/// skipped without checking it; unparsable input counts as black, like in JS.
pub fn lum(hex: &str) -> f64 {
    let mut chars = hex.chars();
    chars.next();
    let n = to_int32(parse_int_hex(chars.as_str()));
    let lin = |v: i32| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(n >> 16 & 255), lin(n >> 8 & 255), lin(n & 255));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// applyTheme: `lum(acc) > .35 ? '#16120a' : '#ffffff'` (text colour on the accent).
pub fn on_accent(accent: &str) -> &'static str {
    if lum(accent) > 0.35 { "#16120a" } else { "#ffffff" }
}

/// app.js `addColor(h)`: newest first, no duplicates, at most 12. The caller lower-cases the
/// picked colour (`r.color.toLowerCase()`).
pub fn add_color(colors: &mut Vec<String>, hex: &str) {
    colors.retain(|c| c != hex);
    colors.insert(0, hex.to_string());
    colors.truncate(COLORS_MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_extremes() {
        assert_eq!(lum("#000000"), 0.0);
        assert!((lum("#ffffff") - 1.0).abs() < 1e-12);
        assert!((lum("#ff0000") - 0.2126).abs() < 1e-12);
        assert!((lum("#00ff00") - 0.7152).abs() < 1e-12);
        assert!((lum("#0000ff") - 0.0722).abs() < 1e-12);
    }

    #[test]
    fn luminance_quirks_of_parse_int() {
        assert_eq!(lum("#zz"), 0.0); // NaN -> 0 -> black
        assert_eq!(lum(""), 0.0);
        assert!((lum("#12") - lum("#000012")).abs() < 1e-15); // short input is just a small number
        assert!((lum("#f08a24x") - lum("#f08a24")).abs() < 1e-15); // parseInt stops at the first bad digit
        assert!((lum("#0xff") - lum("#0000ff")).abs() < 1e-15); // parseInt radix 16 accepts 0x
    }

    #[test]
    fn accent_text_colour() {
        assert_eq!(on_accent("#f08a24"), "#16120a"); // default orange accent is bright
        assert_eq!(on_accent("#a11cbf"), "#ffffff");
        assert_eq!(on_accent("#ffffff"), "#16120a");
    }

    #[test]
    fn colour_history() {
        let mut c = Vec::new();
        for i in 0..15 {
            add_color(&mut c, &format!("#00000{:x}", i));
        }
        assert_eq!(c.len(), COLORS_MAX);
        assert_eq!(c[0], "#00000e");
        add_color(&mut c, "#000005");
        assert_eq!(c[0], "#000005");
        assert_eq!(c.iter().filter(|x| *x == "#000005").count(), 1);
        assert_eq!(c.len(), COLORS_MAX);
    }
}
