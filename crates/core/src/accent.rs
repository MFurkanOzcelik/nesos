//! Accent colour picked from the desktop wallpaper (main.js `accentFromImage`).
//!
//! The dominant vivid hue: a 36-bin hue histogram weighted by saturation, ignoring near-greys,
//! very dark and very light pixels; each bin is merged with its neighbours so a hue split across
//! two bins still wins. The winner is pushed to a usable accent (saturation >= 0.58, lightness
//! 0.48-0.62). `None` for a basically black-and-white / grey image, where the caller falls back
//! to the Windows accent as the reference does.

/// Accent as `0xRRGGBB` from straight RGBA pixels (the reference samples a 96 px wide copy).
pub fn from_rgba(rgba: &[u8]) -> Option<u32> {
    #[derive(Clone, Copy, Default)]
    struct Bin {
        w: f64,
        r: f64,
        g: f64,
        b: f64,
    }
    let mut bins = [Bin::default(); 36];
    let mut px = 0usize;
    for p in rgba.chunks_exact(4) {
        let (r, g, b) = (p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
        px += 1;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        let (l, dd) = ((mx + mn) / 2.0, mx - mn);
        if dd < 0.06 {
            continue;
        }
        let sat = dd / (1.0 - (2.0 * l - 1.0).abs());
        if sat < 0.22 || !(0.12..=0.9).contains(&l) {
            continue;
        }
        let h = hue(r, g, b, mx, dd);
        let wgt = sat * (1.0 - (l - 0.5).abs() * 1.2);
        let k = &mut bins[((h / 10.0) as usize).min(35)];
        k.w += wgt;
        k.r += r * wgt;
        k.g += g * wgt;
        k.b += b * wgt;
    }
    let mut best = None;
    let mut bw = 0.0;
    for i in 0..36 {
        let s3 = [bins[(i + 35) % 36], bins[i], bins[(i + 1) % 36]];
        let w: f64 = s3.iter().map(|x| x.w).sum();
        if w > bw {
            bw = w;
            best = Some(s3);
        }
    }
    let best = best?;
    if bw < px as f64 * 0.03 {
        return None;
    }
    let wt: f64 = best.iter().map(|x| x.w).sum();
    let r = best.iter().map(|x| x.r).sum::<f64>() / wt;
    let g = best.iter().map(|x| x.g).sum::<f64>() / wt;
    let b = best.iter().map(|x| x.b).sum::<f64>() / wt;
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let (l, dd) = ((mx + mn) / 2.0, mx - mn);
    let den = 1.0 - (2.0 * l - 1.0).abs();
    let sat = dd / if den == 0.0 { 1.0 } else { den };
    let h = hue(r, g, b, mx, dd);
    let sat = sat.clamp(0.58, 1.0);
    let l = l.clamp(0.48, 0.62);
    Some(from_hsl(h, sat, l))
}

fn from_hsl(h: f64, s: f64, l: f64) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (rr, gg, bb) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    to(rr) << 16 | to(gg) << 8 | to(bb)
}

/// Panel colours (top, bottom) for an accent: near-black or near-white with a touch of its hue,
/// so the island sits with the accent instead of being neutral next to it. A grey accent gives
/// neutral ones.
pub fn panel_tint(accent: u32, dark: bool) -> (u32, u32) {
    let [r, g, b] = channels(accent);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let (h, k) = if mx - mn > 0.02 { (hue(r, g, b, mx, mx - mn), 1.0) } else { (0.0, 0.0) };
    if dark {
        // Smooth's own: over the same window both programs' glass has to come out the same.
        (from_hsl(h, 0.16 * k, 0.075), from_hsl(h, 0.20 * k, 0.055))
    } else {
        (from_hsl(h, 0.18 * k, 0.945), from_hsl(h, 0.18 * k, 0.915))
    }
}

/// The accent as drawn on that theme: on the light one it is darkened until text in it reads
/// (4.5:1 on white).
pub fn for_theme(accent: u32, dark: bool) -> u32 {
    let mut c = channels(accent);
    while !dark && contrast(luminance(c), 1.0) < 4.5 {
        c = c.map(|v| v * 0.94);
    }
    c.iter().fold(0, |a, v| a << 8 | (v * 255.0).round() as u32)
}

/// The accent for small text and icons. The light panel is a glass: over a black window it is only
/// #c7c9cc, and a selected key adds a quarter of the accent to it. Text has 4.5:1 there too.
pub fn ink(accent: u32, dark: bool) -> u32 {
    if dark {
        return accent;
    }
    let mut c = channels(for_theme(accent, false));
    let (panel, tint) = (channels(LIGHT_GLASS), c);
    let key = luminance(std::array::from_fn(|i| panel[i] * 0.74 + tint[i] * 0.26));
    while contrast(luminance(c), key) < 4.5 {
        c = c.map(|v| v * 0.96);
    }
    c.iter().fold(0, |a, v| a << 8 | (v * 255.0).round() as u32)
}

/// A colour of its own (not the accent) for small drawings straight on the panel, such as the sound
/// bars in the cover's colour: a deep blue disappears on the dark panel, a yellow on the light one.
pub fn legible(rgb: u32, dark: bool) -> u32 {
    if !dark {
        return for_theme(rgb, false);
    }
    let mut c = channels(rgb);
    // against the dark panel at its lightest (panel_tint)
    while contrast(luminance(c), 0.009) < 4.5 {
        c = c.map(|v| v + (1.0 - v) * 0.08);
    }
    c.iter().fold(0, |a, v| a << 8 | (v * 255.0).round() as u32)
}

/// Text on top of the accent: near-black or white, whichever reads better.
pub fn on(accent: u32) -> u32 {
    let l = luminance(channels(accent));
    if contrast(l, luminance(channels(ON_DARK))) >= contrast(l, 1.0) { ON_DARK } else { 0xffffff }
}

const ON_DARK: u32 = 0x101014;
/// The light glass over a black window, its darkest.
pub(crate) const LIGHT_GLASS: u32 = 0xc7c9cc;

fn channels(c: u32) -> [f64; 3] {
    [16, 8, 0].map(|s| (c >> s & 0xff) as f64 / 255.0)
}

/// WCAG relative luminance.
fn luminance(c: [f64; 3]) -> f64 {
    let [r, g, b] = c.map(|v| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Hue in degrees [0, 360) as main.js computes it (`dd` > 0).
fn hue(r: f64, g: f64, b: f64, mx: f64, dd: f64) -> f64 {
    // JS `%` keeps the dividend's sign; Rust's `%` on f64 does the same.
    let h = if mx == r {
        ((g - b) / dd) % 6.0
    } else if mx == g {
        (b - r) / dd + 2.0
    } else {
        (r - g) / dd + 4.0
    };
    (h * 60.0 + 360.0) % 360.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(px: &[[u8; 3]], n: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..n {
            for p in px {
                v.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        v
    }

    #[test]
    fn legible_on_both_panels() {
        for rgb in [0x0000e6, 0xe60000, 0xf5d800, 0x30e6c0, 0x000000, 0xffffff] {
            let l = |dark| luminance(channels(legible(rgb, dark)));
            assert!(contrast(l(true), 0.009) >= 4.4, "{rgb:06x} on dark");
            assert!(contrast(l(false), 1.0) >= 4.4, "{rgb:06x} on light");
        }
        // readable already: untouched
        assert_eq!(legible(0x30e6c0, true), 0x30e6c0);
    }

    #[test]
    fn grey_image_has_no_accent() {
        assert_eq!(from_rgba(&img(&[[128, 128, 128], [20, 20, 20], [240, 240, 240]], 50)), None);
        assert_eq!(from_rgba(&[]), None);
    }

    #[test]
    fn dominant_vivid_hue_wins() {
        // Mostly blue sky with a little red: the accent is blue.
        let c = from_rgba(&img(&[[40, 90, 200], [40, 90, 200], [40, 90, 200], [200, 30, 30]], 40)).unwrap();
        let (r, g, b) = (c >> 16, (c >> 8) & 0xff, c & 0xff);
        assert!(b > r && b > g, "{c:06x}");
        assert_eq!(c, 0x295ccc); // main.js output for the same pixels
    }

    #[test]
    fn matches_reference_output() {
        // Pure saturated red stays red at lightness 0.5 (main.js gives #ff0000).
        assert_eq!(from_rgba(&img(&[[255, 0, 0]], 10)), Some(0xff0000));
        // Dull dark green is lifted to the accent range: h 120, s 0.58, l 0.48 -> #33c133 (main.js output).
        assert_eq!(from_rgba(&img(&[[40, 90, 40]], 10)), Some(0x33c133));
    }

    #[test]
    fn accent_reads_on_both_themes() {
        for rgb in [0xff8c00, 0x0078d4, 0xffd400, 0x777777, 0xffffff, 0x000000, 0x7a00ff] {
            for dark in [true, false] {
                let a = for_theme(rgb, dark);
                assert!(dark && a == rgb || contrast(luminance(channels(a)), 1.0) >= 4.45, "{rgb:06x}");
                let l = luminance(channels(a));
                assert!(contrast(l, luminance(channels(on(a)))) >= 4.4, "{rgb:06x} {dark}");
            }
        }
    }

    #[test]
    fn ink_reads_on_the_glass() {
        for rgb in [0xff8c00, 0x0078d4, 0xffd400, 0x777777, 0xffffff, 0x000000, 0x7a00ff] {
            assert_eq!(ink(rgb, true), rgb);
            let l = luminance(channels(ink(rgb, false)));
            assert!(contrast(l, luminance(channels(LIGHT_GLASS))) >= 4.5, "{rgb:06x}");
        }
        // Theme.ok, warn and err of the light theme
        for rgb in [0x11602a, 0x7d4500, 0xa02114] {
            assert!(contrast(luminance(channels(rgb)), luminance(channels(LIGHT_GLASS))) >= 4.5, "{rgb:06x}");
        }
    }

    #[test]
    fn panel_tint_keeps_the_hue_and_stays_quiet() {
        let (top, bottom) = panel_tint(0xff8c00, true);
        let [r, _, b] = channels(top);
        assert!(r > b && r < 0.12, "{top:06x}");
        assert!(luminance(channels(bottom)) < luminance(channels(top)));
        let (grey, _) = panel_tint(0x808080, true);
        assert_eq!(grey >> 16, grey & 0xff);
        assert!(luminance(channels(panel_tint(0xff8c00, false).1)) > 0.75);
    }

    #[test]
    fn small_vivid_share_is_ignored() {
        // 1 vivid pixel in 100 grey ones: under the 3 % weight floor.
        let mut v = img(&[[128, 128, 128]], 100);
        v.extend_from_slice(&[255, 0, 0, 255]);
        assert_eq!(from_rgba(&v), None);
    }
}
