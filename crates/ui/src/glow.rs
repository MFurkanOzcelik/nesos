//! The frosted cover behind the media page (style.css `#glow`). The media tile shows the cover
//! itself (crate::art::tile_cover) instead of Electron's blurred `.t-media .mbg`.
//!
//! CSS blurs the full-size cover by 60px on the GPU. Slint's software renderer
//! has no blur filter and scales images with nearest-neighbour sampling, so a small image blown up
//! to panel size shows as blocks. Instead the 96 px cover is blurred here once per track (and per
//! panel size), with the same Gaussian radius relative to the cover as the CSS one, then sampled
//! bilinearly into an image a third of the panel's size: neighbouring pixels of a blur this wide
//! differ by well under one colour level, so the 3x3 blocks of the upscale are invisible, and a
//! little noise before rounding keeps dark gradients from banding. Nothing is recomputed per frame.

/// `#glow { inset: -35% }`: the blurred cover spans 1.7x the panel.
const PAGE_SPAN: f32 = 1.7;
/// `filter: blur(60px) saturate(1.7) brightness(.85)`.
const PAGE_BLUR: f32 = 60.0;
const PAGE_SAT: f32 = 1.7;
const PAGE_BRIGHT: f32 = 0.85;
/// `#shell.glow #glow { opacity: .78 }` (the later rule wins over .62).
const PAGE_OPACITY: f32 = 0.78;
/// Logical px per glow pixel. 3 keeps a 760x364 page at ~120 KB; adjacent pixels of a 60px blur
/// differ by a fraction of a colour level, so the nearest-neighbour upscale shows no steps.
const PAGE_STEP: f32 = 3.0;

/// A straight-alpha RGBA8 image.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Blurred cover for the media page panel (`pw` x `ph` logical px): only the part of the 1.7x
/// cover that falls inside the panel, saturated, darkened and at the CSS opacity (baked in, so
/// the renderer draws it as one plain image).
///
/// With `base` (the panel's top and bottom colour, its vertical gradient) the glow is also
/// composited over the panel and comes out opaque. A new track's glow fades in over the old one:
/// two half-transparent layers stacked that way are not a crossfade (the old one still shows
/// through at the end, and the page was more tinted while both were up than with either), two
/// opaque ones are an exact blend.
pub fn page(rgba: &[u8], size: u32, pw: f32, ph: f32, base: Option<[[f32; 3]; 2]>) -> Option<Pixels> {
    let n = size as usize;
    if n == 0 || rgba.len() < n * n * 4 || pw < 1.0 || ph < 1.0 {
        return None;
    }
    // background-size: cover on a 1.7W x 1.7H box: the square cover's side is the longer one.
    let side = PAGE_SPAN * pw.max(ph);
    let k = n as f32 / side; // cover px per panel px
    let mut grid = premultiplied(rgba);
    blur(&mut grid, n, PAGE_BLUR * k);
    grade(&mut grid, PAGE_SAT, PAGE_BRIGHT);
    let (ow, oh) = ((pw / PAGE_STEP).ceil() as usize, (ph / PAGE_STEP).ceil() as usize);
    let mut out = Vec::with_capacity(ow * oh * 4);
    for j in 0..oh {
        for i in 0..ow {
            // centre of this output pixel on the panel, then on the cover (centred on the panel)
            let px = (i as f32 + 0.5) * pw / ow as f32;
            let py = (j as f32 + 0.5) * ph / oh as f32;
            let u = (px - pw / 2.0) * k + n as f32 / 2.0 - 0.5;
            let v = (py - ph / 2.0) * k + n as f32 / 2.0 - 0.5;
            let p = sample(&grid, n, u, v);
            match base {
                None => push_pixel(&mut out, p, PAGE_OPACITY, i, j),
                Some([top, bottom]) => {
                    let t = py / ph;
                    let mut c = [0.0; 4];
                    for (ch, out_c) in c.iter_mut().take(3).enumerate() {
                        let under = top[ch] + (bottom[ch] - top[ch]) * t;
                        // premultiplied glow at the CSS opacity, over the panel colour
                        *out_c = p[ch] * PAGE_OPACITY + under * (1.0 - p[3] * PAGE_OPACITY);
                    }
                    c[3] = 1.0;
                    push_pixel(&mut out, c, 1.0, i, j);
                }
            }
        }
    }
    Some(Pixels { w: ow as u32, h: oh as u32, rgba: out })
}

/// Width of the panel background strip; the markup repeats it across the panel.
pub const STRIP_W: u32 = 64;
/// Rows of the strip. The markup's `vertical-tiling: round` stretches it to the panel's height
/// (any height up to 1.5x this), so one image serves every page and the size animation.
pub const STRIP_H: u32 = 512;

/// The panel's vertical gradient (`top` to `bottom`, straight RGBA) as a dithered strip.
/// Slint dithers gradients only into 16-bit targets; on our 8-bit buffer the dark panel's
/// 11 colour levels came out as flat bands ~34 px tall. Here each pixel gets the interleaved
/// noise before rounding, so the steps become an even grain. ~128 KB, made once per theme.
pub fn panel_strip(top: [u8; 4], bottom: [u8; 4]) -> Pixels {
    let (w, h) = (STRIP_W as usize, STRIP_H as usize);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let t = (y as f32 + 0.5) / h as f32;
        let at = |c: usize| top[c] as f32 + (bottom[c] as f32 - top[c] as f32) * t;
        for x in 0..w {
            let d = noise(x, y);
            for c in 0..3 {
                rgba.push((at(c) + d).round().clamp(0.0, 255.0) as u8);
            }
            rgba.push(at(3).round().clamp(0.0, 255.0) as u8);
        }
    }
    Pixels { w: STRIP_W, h: STRIP_H, rgba }
}

/// app.js `palette()`: the brighter the cover, the darker the shade over the glow, so bright
/// covers do not wash the page out (`--glow-dim`, .12 ..= .7).
pub fn dim(rgba: &[u8]) -> f32 {
    let (mut r, mut g, mut b, mut c) = (0u64, 0u64, 0u64, 0u64);
    for p in rgba.chunks_exact(4) {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        c += 1;
    }
    if c == 0 {
        return 0.15;
    }
    let (r, g, b) = (r as f32 / c as f32, g as f32 / c as f32, b as f32 / c as f32);
    let l = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    ((l - 0.2) * 1.2).clamp(0.12, 0.7)
}

/// Premultiplied float RGBA, so transparent cover pixels do not bleed black into the blur.
fn premultiplied(rgba: &[u8]) -> Vec<[f32; 4]> {
    rgba.chunks_exact(4)
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
        })
        .collect()
}

/// Separable Gaussian blur of an `n` x `n` image, edges clamped (CSS blurs past the panel's edge
/// anyway: the glow box reaches 35% beyond it).
fn blur(img: &mut [[f32; 4]], n: usize, sigma: f32) {
    if sigma < 0.3 {
        return;
    }
    let r = (sigma * 3.0).ceil() as isize;
    let mut kernel: Vec<f32> = (-r..=r).map(|x| (-(x * x) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let mut tmp = vec![[0f32; 4]; n * n];
    let last = n as isize - 1;
    // horizontal into tmp, vertical back into img
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for (ki, w) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - r).clamp(0, last) as usize;
                let p = img[y * n + sx];
                for c in 0..4 {
                    acc[c] += p[c] * w;
                }
            }
            tmp[y * n + x] = acc;
        }
    }
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for (ki, w) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - r).clamp(0, last) as usize;
                let p = tmp[sy * n + x];
                for c in 0..4 {
                    acc[c] += p[c] * w;
                }
            }
            img[y * n + x] = acc;
        }
    }
}

/// CSS `saturate(s) brightness(b)` (Filter Effects 1 matrices, clamped after each like the
/// browser does), on the premultiplied blur. Being linear, it gives the same result here as after
/// the bilinear sampling, for a fraction of the work.
fn grade(img: &mut [[f32; 4]], s: f32, b: f32) {
    for p in img.iter_mut() {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        let (r, g, bl) = (p[0] / a, p[1] / a, p[2] / a);
        let sr = (0.213 + 0.787 * s) * r + (0.715 - 0.715 * s) * g + (0.072 - 0.072 * s) * bl;
        let sg = (0.213 - 0.213 * s) * r + (0.715 + 0.285 * s) * g + (0.072 - 0.072 * s) * bl;
        let sb = (0.213 - 0.213 * s) * r + (0.715 - 0.715 * s) * g + (0.072 + 0.928 * s) * bl;
        let f = |v: f32| (v.clamp(0.0, 255.0) * b).clamp(0.0, 255.0) * a;
        *p = [f(sr), f(sg), f(sb), a];
    }
}

/// Bilinear sample at cover pixel coordinates (pixel centres on integers), clamped to the edge.
fn sample(img: &[[f32; 4]], n: usize, u: f32, v: f32) -> [f32; 4] {
    let max = (n - 1) as f32;
    let (u, v) = (u.clamp(0.0, max), v.clamp(0.0, max));
    let (x0, y0) = (u as usize, v as usize);
    let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
    let (tx, ty) = (u - x0 as f32, v - y0 as f32);
    let mut out = [0f32; 4];
    for (c, o) in out.iter_mut().enumerate() {
        let top = img[y0 * n + x0][c] * (1.0 - tx) + img[y0 * n + x1][c] * tx;
        let bot = img[y1 * n + x0][c] * (1.0 - tx) + img[y1 * n + x1][c] * tx;
        *o = top * (1.0 - ty) + bot * ty;
    }
    out
}

/// Dither noise added before rounding, in -1..1 with a triangular distribution (two independent
/// uniform values summed). With a single uniform value (-0.5..0.5) the pixels near the middle of
/// each 8-bit step never moved, so a slow dark gradient still showed flat stripes between grainy
/// ones; the triangular one makes the grain even everywhere (the error no longer depends on the
/// colour). Interleaved gradient noise (Jimenez 2014) plus a hashed white noise.
fn noise(x: usize, y: usize) -> f32 {
    let f = (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
    let ign = (52.982_918 * f).fract();
    // integer hash (lowbias32) of the pixel position
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    let white = (h >> 8) as f32 / (1u32 << 24) as f32;
    ign + white - 1.0
}

/// Un-premultiplies, applies `opacity` and writes one dithered straight-alpha pixel.
fn push_pixel(out: &mut Vec<u8>, p: [f32; 4], opacity: f32, x: usize, y: usize) {
    let a = p[3];
    let d = noise(x, y);
    let q = |v: f32| (v + d).round().clamp(0.0, 255.0) as u8;
    if a <= 1e-4 {
        out.extend_from_slice(&[0, 0, 0, 0]);
        return;
    }
    // alpha is not dithered: an opaque glow must stay exactly opaque
    let alpha = (a * opacity * 255.0).round().clamp(0.0, 255.0) as u8;
    out.extend_from_slice(&[q(p[0] / a), q(p[1] / a), q(p[2] / a), alpha]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(n: u32, c: [u8; 4]) -> Vec<u8> {
        c.iter().copied().cycle().take((n * n * 4) as usize).collect()
    }

    #[test]
    fn page_covers_the_panel_at_a_third() {
        let p = page(&flat(96, [200, 40, 40, 255]), 96, 760.0, 364.0, None).unwrap();
        assert_eq!((p.w, p.h), (254, 122));
        assert_eq!(p.rgba.len(), (p.w * p.h * 4) as usize);
        // opacity .78 baked in, alpha within the dither's single level
        let a = p.rgba[3] as i32;
        assert!((a - 199).abs() <= 1, "alpha {a}");
    }

    #[test]
    fn flat_cover_stays_flat_apart_from_grain() {
        // grey has no saturation to boost; brightness .85 of 120 is 102
        let p = page(&flat(96, [120, 120, 120, 255]), 96, 300.0, 352.0, None).unwrap();
        for px in p.rgba.chunks_exact(4) {
            for &c in &px[..3] {
                assert!((c as i32 - 102).abs() <= 1, "{c}");
            }
        }
    }

    #[test]
    fn blur_has_no_hard_edges() {
        // left half black, right half white: after the blur, neighbours differ by little
        let n = 96u32;
        let mut img = Vec::new();
        for _y in 0..n {
            for x in 0..n {
                let v = if x < n / 2 { 0 } else { 255 };
                img.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let p = page(&img, n, 760.0, 364.0, None).unwrap();
        let row = &p.rgba[(p.h as usize / 2) * p.w as usize * 4..][..p.w as usize * 4];
        let max_step = row
            .chunks_exact(4)
            .zip(row.chunks_exact(4).skip(1))
            .map(|(a, b)| (a[0] as i32 - b[0] as i32).abs())
            .max()
            .unwrap();
        assert!(max_step <= 6, "largest step {max_step}");
    }

    #[test]
    fn over_the_panel_it_is_opaque_and_blended() {
        // 120 grey glow (102 after brightness) at .78 over a black-to-white panel
        let p = page(&flat(96, [120, 120, 120, 255]), 96, 300.0, 300.0, Some([[0.0; 3], [255.0; 3]])).unwrap();
        assert!(p.rgba.chunks_exact(4).all(|px| px[3] == 255));
        let top = p.rgba[0] as f32;
        let bottom = p.rgba[p.rgba.len() - 4] as f32;
        assert!((top - 102.0 * 0.78).abs() <= 2.0, "{top}");
        assert!((bottom - (102.0 * 0.78 + 255.0 * 0.22)).abs() <= 2.0, "{bottom}");
    }

    #[test]
    fn dim_follows_brightness() {
        assert_eq!(dim(&flat(4, [0, 0, 0, 255])), 0.12);
        assert_eq!(dim(&flat(4, [255, 255, 255, 255])), 0.7);
        assert_eq!(dim(&[]), 0.15);
    }

    #[test]
    fn bad_input_is_rejected() {
        assert!(page(&[0; 10], 96, 760.0, 364.0, None).is_none());
    }

    #[test]
    fn panel_strip_dithers_the_steps() {
        let p = panel_strip([0x10, 0x10, 0x12, 0xf7], [0x05, 0x05, 0x06, 0xf7]);
        assert_eq!((p.w, p.h, p.rgba.len()), (STRIP_W, STRIP_H, (STRIP_W * STRIP_H * 4) as usize));
        let row = |y: usize| &p.rgba[y * STRIP_W as usize * 4..][..STRIP_W as usize * 4];
        // ends keep the stop colours (give or take the grain)
        assert!(row(0).chunks(4).all(|c| (15..=17).contains(&c[0]) && c[3] == 0xf7));
        assert!(row(STRIP_H as usize - 1).chunks(4).all(|c| (4..=6).contains(&c[0])));
        // no row is flat: with only +-0.5 of noise the rows near the middle of a level came out
        // as one value, flat stripes between grainy ones
        for y in 0..STRIP_H as usize {
            let v: std::collections::HashSet<u8> = row(y).chunks(4).map(|c| c[0]).collect();
            assert!(v.len() >= 2, "row {y} is flat: {v:?}");
        }
        // a row between two levels mixes them instead of being one flat band
        let mid: std::collections::HashSet<u8> = row(STRIP_H as usize / 2).chunks(4).map(|c| c[0]).collect();
        assert!(mid.len() >= 2, "{mid:?}");
        // and the row average follows the true gradient
        let avg = |y: usize| row(y).chunks(4).map(|c| c[0] as f32).sum::<f32>() / STRIP_W as f32;
        let want = |y: usize| 16.0 - 11.0 * (y as f32 + 0.5) / STRIP_H as f32;
        for y in [40, 130, 256, 400] {
            assert!((avg(y) - want(y)).abs() < 0.2, "row {y}: {} vs {}", avg(y), want(y));
        }
    }
}
