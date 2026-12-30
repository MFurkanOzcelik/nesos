//! Size-exact cover copies for the mini pill, the media tile and the media page.
//!
//! Slint's software renderer samples images nearest-neighbour and ignores `border-radius` when it
//! clips an image, so the square cover drawn at 22-108 px showed hard steps and square corners.
//! Here each place gets its own copy, made once per track (and per scale factor): resampled to the
//! exact physical size it is drawn at, so the renderer copies it 1:1, with the rounded corners
//! baked into the alpha channel with anti-aliased edges.

use crate::glow::Pixels;

/// Logical sizes and corner radii of the `Art` places in the Slint tree (keep in step with
/// `component Art` users in lib.rs).
pub const PILL: (f32, f32) = (24.0, 12.0);
/// The media tile's cover fills the whole tile (its size comes from the Slint side, it depends on
/// the grid) with the tile's corner radius.
pub const TILE_RADIUS: f32 = 12.0;
/// The page cover is 108 px while playing and 100 px while paused (Electron scales it to .93;
/// 100/108 keeps both sizes whole pixels at 100/125/150 % so neither is resampled again).
pub const PAGE_PLAY: (f32, f32) = (108.0, 12.0);
pub const PAGE_PAUSE: (f32, f32) = (100.0, 12.0 * 100.0 / 108.0);
/// The media page cover melts into the blurred cover behind it: its alpha fades out over this
/// share of its side from every edge (the colours carry on in the glow, which is the same cover
/// blurred). 0 gives the plain rounded copy with a hairline and shadow (Slint side: `page-melt`).
pub const PAGE_MELT: f32 = 0.18;

/// Physical pixel side of a `logical` place at `scale`.
pub fn side(logical: f32, scale: f32) -> u32 {
    (logical * scale).round().max(1.0) as u32
}

/// The `n` x `n` straight-alpha RGBA cover resampled to `side` x `side` with a separable tent
/// filter (as wide as one output pixel when shrinking, i.e. an area average with soft edges;
/// bilinear when enlarging), then its corners rounded with radius `radius` px (anti-aliased).
pub fn rounded(rgba: &[u8], n: u32, side: u32, radius: f32) -> Option<Pixels> {
    melted(rgba, n, side, radius, 0.0)
}

/// Like `rounded`, with the alpha fading out smoothly over `feather` px inside the rounded edge
/// (no fade when `feather` is under a pixel).
pub fn melted(rgba: &[u8], n: u32, side: u32, radius: f32, feather: f32) -> Option<Pixels> {
    let px = filled(rgba, n, side, side)?;
    Some(finish(&px, side, side, radius, feather, |_| 1.0))
}

/// The media tile's cover: the square cover cropped to the tile's aspect (centred, like CSS
/// `object-fit: cover`), resampled to `w` x `h`, its corners rounded with `radius`, and shaded
/// toward black from `fade_from` (share of the height, 0 = top) down to `text_from`, where the
/// text starts. Below `text_from` the shade is strong enough that white text keeps at least
/// 4.5:1 against the brightest part of the cover there (see `shade_for`), and never lighter
/// than `MIN_SHADE`, so the bottom always reads as a calm band.
pub fn tile_cover(rgba: &[u8], n: u32, w: u32, h: u32, radius: f32, fade_from: f32, text_from: f32) -> Option<Pixels> {
    let px = filled(rgba, n, w, h)?;
    let band = (text_from.clamp(0.0, 1.0) * h as f32) as usize;
    let k = shade_for(&px[(band.min(h as usize - 1)) * w as usize..]);
    let (a, b) = (fade_from.clamp(0.0, 1.0), text_from.clamp(0.0, 1.0));
    Some(finish(&px, w, h, radius, 0.0, |y| {
        let v = (y + 0.5) / h as f32;
        let t = if b <= a { if v >= b { 1.0 } else { 0.0 } } else { smooth((v - a) / (b - a)) };
        1.0 - t * (1.0 - k)
    }))
}

/// Brightest white text may sit on: relative luminance 0.12 gives 1.05 / 0.17 = 6.2:1 for the
/// title and keeps the artist line (white at .82 opacity) above 4.5:1.
const TEXT_LUMA: f32 = 0.12;
/// The shade at the bottom is at least this deep (sRGB multiplier) even on a dark cover.
const MIN_SHADE: f32 = 0.7;

/// sRGB multiplier that brings the bright end (99th percentile, so a few specks do not darken
/// everything) of `px`'s luminance down to `TEXT_LUMA`.
fn shade_for(px: &[[f32; 4]]) -> f32 {
    let mut l: Vec<f32> = px
        .iter()
        .filter(|p| p[3] > 1e-3)
        .map(|p| {
            let c = |v: f32| lin((v / p[3]) / 255.0);
            0.2126 * c(p[0]) + 0.7152 * c(p[1]) + 0.0722 * c(p[2])
        })
        .collect();
    if l.is_empty() {
        return MIN_SHADE;
    }
    let i = ((l.len() - 1) as f32 * 0.99) as usize;
    let (_, top, _) = l.select_nth_unstable_by(i, f32::total_cmp);
    let top = *top;
    // scaling sRGB values by k scales linear light by about k^2.2
    let k = if top <= TEXT_LUMA { 1.0 } else { (TEXT_LUMA / top).powf(1.0 / 2.2) };
    k.min(MIN_SHADE)
}

/// sRGB -> linear light (0..1).
fn lin(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The cover cropped to `w`:`h` (centred) and resampled to `w` x `h`, premultiplied.
fn filled(rgba: &[u8], n: u32, w: u32, h: u32) -> Option<Vec<[f32; 4]>> {
    let (n, w, h) = (n as usize, w as usize, h as usize);
    if n == 0 || w == 0 || h == 0 || rgba.len() < n * n * 4 {
        return None;
    }
    // premultiplied, so transparent source pixels do not bleed dark fringes into their neighbours
    let src: Vec<[f32; 4]> = rgba[..n * n * 4]
        .chunks_exact(4)
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
        })
        .collect();
    // the source span each axis reads: the whole side for the longer output side, less for the
    // shorter one
    let aspect = w as f32 / h as f32;
    let (sw, sh) = if aspect >= 1.0 { (n as f32, n as f32 / aspect) } else { (n as f32 * aspect, n as f32) };
    let tx = weights(n, (n as f32 - sw) / 2.0, sw, w);
    let ty = weights(n, (n as f32 - sh) / 2.0, sh, h);
    // horizontal: n rows of w, then vertical: h rows of w
    let mut tmp = vec![[0f32; 4]; n * w];
    for y in 0..n {
        let row = &src[y * n..(y + 1) * n];
        for (x, (first, wt)) in tx.iter().enumerate() {
            tmp[y * w + x] = mix(wt.iter().enumerate().map(|(k, v)| (row[first + k], *v)));
        }
    }
    let mut out = Vec::with_capacity(w * h);
    for (first, wt) in &ty {
        for x in 0..w {
            out.push(mix(wt.iter().enumerate().map(|(k, v)| (tmp[(first + k) * w + x], *v))));
        }
    }
    Some(out)
}

/// Straight-alpha RGBA from premultiplied `px`: corners rounded (and feathered), colour scaled by
/// `shade(y)` per row.
fn finish(px: &[[f32; 4]], w: u32, h: u32, radius: f32, feather: f32, shade: impl Fn(f32) -> f32) -> Pixels {
    let (wu, hu) = (w as usize, h as usize);
    let r = radius.clamp(0.0, wu.min(hu) as f32 / 2.0);
    let mut out = Vec::with_capacity(wu * hu * 4);
    for y in 0..hu {
        let k = shade(y as f32);
        for x in 0..wu {
            let p = px[y * wu + x];
            let a = p[3] * edge(x, y, wu, hu, r, feather);
            if a <= 1e-4 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            // un-premultiply with the source alpha only: the corner mask scales alpha, not colour
            let q = |v: f32| (v * k / p[3]).round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[q(p[0]), q(p[1]), q(p[2]), (a * 255.0).round().clamp(0.0, 255.0) as u8]);
        }
    }
    Pixels { w, h, rgba: out }
}

/// The cover's main colour for the bass pulse around the mini pill: the most common clearly
/// coloured hue (pixels weighted by saturation x brightness, 24 hue bins, neighbours counted
/// half), averaged, then lifted to a bright, saturated tone so it reads as light on the dark
/// island. None for a grey / black-and-white cover (the accent is used then).
pub fn tint(rgba: &[u8]) -> Option<[u8; 3]> {
    const BINS: usize = 24;
    let mut acc = [[0f32; 4]; BINS]; // weight, r, g, b
    let mut count = 0usize;
    for p in rgba.chunks_exact(4).step_by(3) {
        if p[3] < 128 {
            continue;
        }
        count += 1;
        let (h, s, v) = hsv(p[0], p[1], p[2]);
        if s < 0.25 || v < 0.2 {
            continue;
        }
        let wt = s * v;
        let b = ((h / 360.0 * BINS as f32) as usize).min(BINS - 1);
        acc[b][0] += wt;
        acc[b][1] += wt * p[0] as f32;
        acc[b][2] += wt * p[1] as f32;
        acc[b][3] += wt * p[2] as f32;
    }
    let total: f32 = acc.iter().map(|a| a[0]).sum();
    // under ~4 % of the cover clearly coloured: call it grey
    if count == 0 || total < count as f32 * 0.04 {
        return None;
    }
    let score = |i: usize| acc[i][0] + 0.5 * (acc[(i + BINS - 1) % BINS][0] + acc[(i + 1) % BINS][0]);
    let best = (0..BINS).max_by(|a, b| score(*a).total_cmp(&score(*b)))?;
    let mut c = [0f32; 4];
    for i in [(best + BINS - 1) % BINS, best, (best + 1) % BINS] {
        for k in 0..4 {
            c[k] += acc[i][k];
        }
    }
    let (h, s, v) = hsv((c[1] / c[0]) as u8, (c[2] / c[0]) as u8, (c[3] / c[0]) as u8);
    Some(rgb(h, s.max(0.55), v.max(0.9)))
}

fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let q = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [q(r), q(g), q(b)]
}

/// For each of the `m` output pixels: the first source pixel it reads and the normalised weights,
/// reading `len` source pixels from `start` (fractional; the rest of the `n` is cropped away).
fn weights(n: usize, start: f32, len: f32, m: usize) -> Vec<(usize, Vec<f32>)> {
    let k = len / m as f32; // source px per output px
    let support = k.max(1.0); // tent half-width in source px
    (0..m)
        .map(|i| {
            let c = start + (i as f32 + 0.5) * k - 0.5; // output pixel centre on the source grid
            let lo = ((c - support).floor() as isize + 1).clamp(0, n as isize - 1) as usize;
            let hi = ((c + support).ceil() as isize - 1).min(n as isize - 1).max(lo as isize) as usize;
            let mut w: Vec<f32> = (lo..=hi).map(|j| (1.0 - (j as f32 - c).abs() / support).max(0.0)).collect();
            let sum: f32 = w.iter().sum();
            if sum > 0.0 {
                w.iter_mut().for_each(|v| *v /= sum);
            } else {
                // centre clamped past the edge: take the nearest pixel
                w.iter_mut().for_each(|v| *v = 0.0);
                w[0] = 1.0;
            }
            (lo, w)
        })
        .collect()
}

fn mix(it: impl Iterator<Item = ([f32; 4], f32)>) -> [f32; 4] {
    let mut acc = [0f32; 4];
    for (p, w) in it {
        for c in 0..4 {
            acc[c] += p[c] * w;
        }
    }
    acc
}

/// Coverage (0..1) of pixel (`x`, `y`) by a `w` x `h` px rectangle with corner radius `r`, from
/// the signed distance of the pixel's centre to the rounded edge: one pixel of anti-aliasing, or
/// a smoothstep over `feather` px inside the edge.
fn edge(x: usize, y: usize, w: usize, h: usize, r: f32, feather: f32) -> f32 {
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let qx = (x as f32 + 0.5 - hw).abs() - (hw - r);
    let qy = (y as f32 + 0.5 - hh).abs() - (hh - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let d = outside + qx.max(qy).min(0.0) - r; // < 0 inside
    if feather < 1.0 {
        return (0.5 - d).clamp(0.0, 1.0);
    }
    let t = ((0.5 - d) / feather).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(n: u32, c: [u8; 4]) -> Vec<u8> {
        c.iter().copied().cycle().take((n * n * 4) as usize).collect()
    }

    fn px(p: &Pixels, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.w + x) * 4) as usize;
        [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]]
    }

    #[test]
    fn corners_are_clear_and_centre_opaque() {
        let p = rounded(&flat(128, [200, 100, 50, 255]), 128, 22, 6.0).unwrap();
        assert_eq!((p.w, p.h, p.rgba.len()), (22, 22, 22 * 22 * 4));
        for (x, y) in [(0, 0), (21, 0), (0, 21), (21, 21)] {
            assert_eq!(px(&p, x, y)[3], 0, "corner {x},{y}");
        }
        assert_eq!(px(&p, 11, 11), [200, 100, 50, 255]);
        // straight edges are fully opaque away from the arcs
        assert_eq!(px(&p, 11, 0)[3], 255);
        assert_eq!(px(&p, 0, 11)[3], 255);
    }

    #[test]
    fn arc_is_anti_aliased() {
        // somewhere along the arc there are partly covered pixels, and the colour stays put
        let p = rounded(&flat(96, [10, 20, 30, 255]), 96, 40, 8.0).unwrap();
        let partial: Vec<[u8; 4]> =
            (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).map(|(x, y)| px(&p, x, y)).filter(|c| c[3] > 0 && c[3] < 255).collect();
        assert!(!partial.is_empty());
        assert!(partial.iter().all(|c| c[..3] == [10, 20, 30]));
    }

    #[test]
    fn shrinking_averages_instead_of_skipping() {
        // 1 px black/white stripes: nearest-neighbour would keep pure stripes, an area average
        // gives grey
        let n = 128u32;
        let mut img = Vec::new();
        for _y in 0..n {
            for x in 0..n {
                let v = if x % 2 == 0 { 0 } else { 255 };
                img.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let p = rounded(&img, n, 32, 0.0).unwrap();
        for x in 2..30 {
            let v = px(&p, x, 16)[0] as i32;
            assert!((v - 128).abs() <= 2, "x {x}: {v}");
        }
    }

    #[test]
    fn enlarging_is_smooth() {
        // left half black, right half white, 96 -> 135 (108 px at 125 %): no jump wider than a
        // bilinear ramp step
        let n = 96u32;
        let mut img = Vec::new();
        for _y in 0..n {
            for x in 0..n {
                let v = if x < n / 2 { 0 } else { 255 };
                img.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let p = rounded(&img, n, 135, 0.0).unwrap();
        let steps: Vec<i32> = (1..135).map(|x| px(&p, x, 60)[0] as i32 - px(&p, x - 1, 60)[0] as i32).collect();
        assert!(steps.iter().all(|s| *s >= 0 && *s < 255), "{steps:?}");
    }

    #[test]
    fn melt_fades_from_the_edge_inwards() {
        let p = melted(&flat(128, [90, 60, 30, 255]), 128, 108, 12.0, 0.18 * 108.0).unwrap();
        let row: Vec<u8> = (0..54).map(|x| px(&p, x, 54)[3]).collect();
        assert!(row[0] <= 2, "{row:?}");
        assert!(row.windows(2).all(|w| w[0] <= w[1]), "{row:?}");
        assert_eq!(row[25], 255);
        assert_eq!(px(&p, 0, 0)[3], 0);
        assert_eq!(px(&p, 54, 54), [90, 60, 30, 255]);
    }

    #[test]
    fn sides_follow_the_scale() {
        assert_eq!(side(PAGE_PLAY.0, 1.25), 135);
        assert_eq!(side(PAGE_PAUSE.0, 1.25), 125);
        assert_eq!(side(PILL.0, 1.5), 36);
    }

    fn luma(c: [u8; 4]) -> f32 {
        let l = |v: u8| lin(v as f32 / 255.0);
        0.2126 * l(c[0]) + 0.7152 * l(c[1]) + 0.0722 * l(c[2])
    }

    #[test]
    fn tile_cover_fills_and_crops_to_the_tile() {
        // left half red, right half blue: a tall tile keeps the middle, so both halves show and
        // meet in the centre column
        let n = 128u32;
        let mut img = Vec::new();
        for _y in 0..n {
            for x in 0..n {
                img.extend_from_slice(&if x < n / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
            }
        }
        let p = tile_cover(&img, n, 138, 162, 12.0, 0.9, 0.95).unwrap();
        assert_eq!((p.w, p.h), (138, 162));
        assert_eq!(px(&p, 0, 0)[3], 0);
        assert_eq!(px(&p, 137, 161)[3], 0);
        assert_eq!(px(&p, 20, 40), [255, 0, 0, 255]);
        assert_eq!(px(&p, 117, 40), [0, 0, 255, 255]);
    }

    #[test]
    fn text_band_keeps_white_text_readable() {
        // a white cover is the worst case: the band behind the text must come down to TEXT_LUMA
        let p = tile_cover(&flat(128, [255, 255, 255, 255]), 128, 138, 162, 12.0, 0.2, 0.45).unwrap();
        let bottom = px(&p, 69, 150);
        let l = luma(bottom);
        assert!(l <= TEXT_LUMA + 0.005, "{bottom:?} {l}");
        assert!(1.05 / (l + 0.05) >= 4.5);
        // the top stays the cover itself, the shade grows downwards
        assert_eq!(px(&p, 69, 10), [255, 255, 255, 255]);
        let col: Vec<u8> = (0..162).map(|y| px(&p, 69, y)[0]).collect();
        assert!(col.windows(2).all(|w| w[1] <= w[0]), "{col:?}");
    }

    #[test]
    fn dark_covers_still_get_a_calm_band() {
        let p = tile_cover(&flat(128, [40, 40, 40, 255]), 128, 138, 50, 12.0, 0.0, 0.0).unwrap();
        let c = px(&p, 69, 25)[0] as f32;
        assert!((c - 40.0 * MIN_SHADE).abs() <= 1.0, "{c}");
    }

    #[test]
    fn tint_finds_the_main_colour() {
        // mostly teal with a red corner: teal wins, lifted to a bright tone
        let n = 64usize;
        let mut img = Vec::new();
        for y in 0..n {
            for x in 0..n {
                img.extend_from_slice(&if x < 16 && y < 16 { [220, 30, 30, 255] } else { [20, 120, 110, 255] });
            }
        }
        let [r, g, b] = tint(&img).unwrap();
        assert!(g > r && b > r, "{r} {g} {b}");
        assert!(g.max(b) >= 225, "{r} {g} {b}");
        // grey covers have no colour of their own
        assert!(tint(&flat(64, [128, 128, 128, 255])).is_none());
        assert!(tint(&[]).is_none());
    }

    #[test]
    fn bad_input_is_rejected() {
        assert!(rounded(&[0; 10], 96, 22, 6.0).is_none());
        assert!(rounded(&flat(4, [0; 4]), 4, 0, 1.0).is_none());
        assert!(tile_cover(&flat(4, [0; 4]), 4, 10, 0, 1.0, 0.0, 0.5).is_none());
    }
}
