//! QR codes. Translation of app.js "QR code" (~1724-1790): `QR_COLORS`, `QR_BG`, `qrOpts`, `rr`,
//! `QR_ALIGN`, `circ`, `qrSvg`. Encoding uses `qrcodegen` instead of the reference's vendored
//! qrcode.js; the SVG text is built exactly like the reference so the UI can render it with
//! `Image::load_from_svg_data`; [`sized`] prepares it for the picture that is copied or saved.

use qrcodegen::{QrCode, QrCodeEcc, QrSegment, Version};

/// Colour swatches of the page: (value, Turkish name). "grad" is the sunset gradient.
pub const QR_COLORS: [(&str, &str); 6] = [
    ("#111111", "Siyah"),
    ("#e8710a", "Turuncu"),
    ("#a11cbf", "Mor"),
    ("#1e88e5", "Mavi"),
    ("#0f9d58", "Yeşil"),
    ("grad", "Gün batımı"),
];

/// app.js `QR_BG[name]`: fill colour of a background choice ("none" = transparent). Unknown names
/// are not in the table (the reference then falls back to white inside `qrSvg`).
pub fn qr_bg(name: &str) -> Option<&'static str> {
    Some(match name {
        "white" => "#ffffff",
        "cream" => "#f6efdf",
        "night" => "#14161a",
        "clear" => "none",
        _ => return None,
    })
}

/// app.js `qrOpts()`: the five persisted choices (`S.settings.qr`). Free strings on purpose: the
/// settings file may hold anything and the reference treats unknown values as defaults inside
/// `qrSvg`. Valid `style`: dots, liquid, lines, rounded, square (anything else draws like liquid);
/// `corners`: round, circle, leaf, square; `bg`: white, cream, night, clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrOpts {
    pub style: String,
    pub corners: String,
    pub color: String,
    pub bg: String,
    pub label: String,
}

impl Default for QrOpts {
    /// `{ style: 'liquid', corners: 'round', color: '#a11cbf', bg: 'white', label: '' }`.
    fn default() -> Self {
        QrOpts { style: "liquid".into(), corners: "round".into(), color: "#a11cbf".into(), bg: "white".into(), label: String::new() }
    }
}

impl QrOpts {
    /// The `{...defaults, ...saved}` merge, one key at a time. Returns false for an unknown key.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let slot = match key {
            "style" => &mut self.style,
            "corners" => &mut self.corners,
            "color" => &mut self.color,
            "bg" => &mut self.bg,
            "label" => &mut self.label,
            _ => return false,
        };
        *slot = value.to_string();
        true
    }
}

/// What the page asks for, one list for all kinds: the link; the network's name and password; the
/// contact's name, phone and mail; the text.
pub const FIELDS: usize = 7;
/// The field "Yapıştır" fills for a kind (only a link and a text have it).
pub fn main_field(kind: i32) -> usize {
    if kind == 3 { 6 } else { 0 }
}

/// The text the code holds for `kind` (0 link, 1 Wi-Fi, 2 contact, 3 text); empty while there is
/// not enough to make one of. Phones know these forms and offer to open, join or save.
pub fn payload(kind: i32, f: &[String; FIELDS]) -> String {
    match kind {
        0 => link(f[0].trim()),
        1 => wifi(&f[1], &f[2]),
        2 => contact(f[3].trim(), f[4].trim(), f[5].trim()),
        _ => f[6].trim().to_string(),
    }
}

/// A camera takes "ornek.com" for a text; with its scheme it is a link.
fn link(t: &str) -> String {
    let bare = t.contains('.') && !t.contains(char::is_whitespace) && !t.contains("://") && !t.contains('@');
    let named = ["mailto:", "tel:", "sms:", "geo:"].iter().any(|s| t.to_lowercase().starts_with(s));
    if bare && !named { format!("https://{t}") } else { t.to_string() }
}

/// `WIFI:T:WPA;S:name;P:password;;`. WPA also covers WPA2 and WPA3; without a password the
/// network is an open one.
fn wifi(name: &str, pass: &str) -> String {
    let esc = |s: &str| {
        s.chars().fold(String::new(), |mut o, c| {
            if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                o.push('\\');
            }
            o.push(c);
            o
        })
    };
    match (name.trim(), pass) {
        ("", _) => String::new(),
        (n, "") => format!("WIFI:T:nopass;S:{};;", esc(n)),
        (n, p) => format!("WIFI:T:WPA;S:{};P:{};;", esc(n), esc(p)),
    }
}

/// A vCard 3.0, the version every phone reads. It must have a name: the number stands in for one.
fn contact(name: &str, phone: &str, mail: &str) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,");
    let Some(full) = [name, phone, mail].into_iter().find(|s| !s.is_empty()) else { return String::new() };
    let (given, family) = name.rsplit_once(' ').unwrap_or((full, ""));
    let mut v = format!("BEGIN:VCARD\nVERSION:3.0\nN:{};{};;;\nFN:{}\n", esc(family.trim()), esc(given.trim()), esc(full));
    if !phone.is_empty() {
        v += &format!("TEL;TYPE=CELL:{}\n", esc(phone));
    }
    if !mail.is_empty() {
        v += &format!("EMAIL:{}\n", esc(mail));
    }
    v + "END:VCARD"
}

/// Why a code could not be produced ("Metin bir QR kod için çok uzun" in the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrError {
    TooLong,
}

/// Encoded modules, row-major, `true` = dark. No quiet zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub version: u8,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn dark(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.size + col]
    }
}

/// The encoding half of `qrSvg`: `qrcode(0, o.logo ? 'H' : 'M')` + `addData(text)` + `make()`.
/// Smallest version that fits, error correction fixed (M, or H with a logo), no ECC boosting, and
/// always one byte-mode segment of the UTF-8 text (qrcode.js never switches to numeric/alphanumeric).
pub fn encode(text: &str, with_logo: bool) -> Result<QrMatrix, QrError> {
    let ecl = if with_logo { QrCodeEcc::High } else { QrCodeEcc::Medium };
    let seg = QrSegment::make_bytes(text.as_bytes());
    let qr = QrCode::encode_segments_advanced(&[seg], ecl, Version::MIN, Version::MAX, None, false)
        .map_err(|_| QrError::TooLong)?;
    let size = qr.size() as usize;
    let mut modules = Vec::with_capacity(size * size);
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            modules.push(qr.get_module(x, y));
        }
    }
    Ok(QrMatrix { size, version: qr.version().value(), modules })
}

/// Alignment pattern centres per QR version (ISO/IEC 18004 Annex E), indexed by version number.
const QR_ALIGN: [&[i32]; 41] = [
    &[], &[], &[6, 18], &[6, 22], &[6, 26], &[6, 30], &[6, 34], &[6, 22, 38], &[6, 24, 42], &[6, 26, 46], &[6, 28, 50],
    &[6, 30, 54], &[6, 32, 58], &[6, 34, 62], &[6, 26, 46, 66], &[6, 26, 48, 70], &[6, 26, 50, 74], &[6, 30, 54, 78],
    &[6, 30, 56, 82], &[6, 30, 58, 86], &[6, 34, 62, 90], &[6, 28, 50, 72, 94], &[6, 26, 50, 74, 98],
    &[6, 30, 54, 78, 102], &[6, 28, 54, 80, 106], &[6, 32, 58, 84, 110], &[6, 30, 58, 86, 114], &[6, 34, 62, 90, 118],
    &[6, 26, 50, 74, 98, 122], &[6, 30, 54, 78, 102, 126], &[6, 26, 52, 78, 104, 130], &[6, 30, 56, 82, 108, 134],
    &[6, 34, 60, 86, 112, 138], &[6, 30, 58, 86, 114, 142], &[6, 34, 62, 90, 118, 146], &[6, 30, 54, 78, 102, 126, 150],
    &[6, 24, 50, 76, 102, 128, 154], &[6, 28, 54, 80, 106, 132, 158], &[6, 32, 58, 84, 110, 136, 162],
    &[6, 26, 54, 82, 110, 138, 166], &[6, 30, 58, 86, 114, 142, 170],
];

/// JS number-to-string for path coordinates (same arithmetic order as the reference, so output is
/// byte-identical, e.g. "4.1" and not "4.100000000000001").
fn n(v: f64) -> String {
    crate::js::num_to_string(v)
}

/// app.js `rr(x, y, w, h, [tl, tr, br, bl])`: rounded rectangle path with a radius per corner.
fn rr(x: f64, y: f64, w: f64, h: f64, [a, b, c, d]: [f64; 4]) -> String {
    let mut s = format!("M{} {}H{}", n(x + a), n(y), n(x + w - b));
    if b != 0.0 {
        s += &format!("A{} {} 0 0 1 {} {}", n(b), n(b), n(x + w), n(y + b));
    }
    s += &format!("V{}", n(y + h - c));
    if c != 0.0 {
        s += &format!("A{} {} 0 0 1 {} {}", n(c), n(c), n(x + w - c), n(y + h));
    }
    s += &format!("H{}", n(x + d));
    if d != 0.0 {
        s += &format!("A{} {} 0 0 1 {} {}", n(d), n(d), n(x), n(y + h - d));
    }
    s += &format!("V{}", n(y + a));
    if a != 0.0 {
        s += &format!("A{} {} 0 0 1 {} {}", n(a), n(a), n(x + a), n(y));
    }
    s + "Z"
}

/// app.js `circ(cx, cy, r)`: circle path.
fn circ(cx: f64, cy: f64, r: f64) -> String {
    format!(
        "M{} {}a{} {} 0 1 0 {} 0a{} {} 0 1 0 {} 0Z",
        n(cx - r), n(cy), n(r), n(r), n(2.0 * r), n(r), n(r), n(-2.0 * r)
    )
}

/// app.js `esc` (used for the label text).
fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// app.js `qrSvg({ ...opts, text, logo })`. `logo` is an image data URI placed in the centre
/// (switches error correction to H). Output starts with `<svg xmlns=...` and is 4 modules of quiet
/// zone around the code, plus a 6-unit strip below it when there is a label.
pub fn qr_svg(o: &QrOpts, text: &str, logo: Option<&str>) -> Result<String, QrError> {
    let logo = logo.filter(|l| !l.is_empty());
    let q = encode(text, logo.is_some())?;
    let ni = q.size as i32;
    let nf = q.size as f64;
    const Z: f64 = 4.0;
    let w_all = nf + Z * 2.0;
    let label_h = if o.label.is_empty() { 0.0 } else { 6.0 };
    let bg = qr_bg(&o.bg).unwrap_or("#ffffff");
    let mut fg = o.color.as_str();
    if o.bg == "night" && fg == "#111111" {
        fg = "#ffffff";
    }
    let paint = if fg == "grad" { "url(#qg)" } else { fg };
    let dark = |r: i32, c: i32| r >= 0 && c >= 0 && r < ni && c < ni && q.dark(r as usize, c as usize);
    let finder = |r: i32, c: i32| (r < 7 && c < 7) || (r < 7 && c >= ni - 7) || (r >= ni - 7 && c < 7);
    let l_size: i32 = if logo.is_some() { (crate::js::js_round(nf * 0.22) as i32) | 1 } else { 0 };
    let l0 = (nf - l_size as f64) / 2.0;
    let hole = |r: i32, c: i32| {
        l_size != 0 && (r as f64) >= l0 - 1.0 && (r as f64) < l0 + l_size as f64 + 1.0 && (c as f64) >= l0 - 1.0 && (c as f64) < l0 + l_size as f64 + 1.0
    };
    let ver = ((ni - 17) / 4) as usize;
    let ap: &[i32] = QR_ALIGN.get(ver).copied().unwrap_or(&[]);
    let mut aligns: Vec<(i32, i32)> = Vec::new();
    for &ar in ap {
        for &ac in ap {
            if !finder(ar, ac) && !finder(ar - 2, ac - 2) && !finder(ar + 2, ac + 2) && !finder(ar - 2, ac + 2) && !finder(ar + 2, ac - 2) {
                aligns.push((ar, ac));
            }
        }
    }
    let in_align = |r: i32, c: i32| aligns.iter().any(|&(ar, ac)| (r - ar).abs() <= 2 && (c - ac).abs() <= 2);
    // Dark data module that is not part of a finder/alignment pattern or the logo hole.
    let d_at = |r: i32, c: i32| dark(r, c) && !finder(r, c) && !hole(r, c) && !in_align(r, c);

    let mut d = String::new();
    if o.style == "lines" {
        for c in 0..ni {
            let mut r = 0;
            while r < ni {
                if !d_at(r, c) {
                    r += 1;
                    continue;
                }
                let mut e = r;
                while d_at(e + 1, c) {
                    e += 1;
                }
                d += &rr(c as f64 + Z + 0.1, r as f64 + Z + 0.04, 0.8, (e - r) as f64 + 0.92, [0.4; 4]);
                r = e + 1;
            }
        }
    } else {
        for r in 0..ni {
            for c in 0..ni {
                if !d_at(r, c) {
                    continue;
                }
                let (x, y) = (c as f64 + Z, r as f64 + Z);
                match o.style.as_str() {
                    "square" => d += &format!("M{} {}h1v1h-1z", n(x), n(y)),
                    "dots" => d += &circ(x + 0.5, y + 0.5, 0.47),
                    "rounded" => d += &rr(x + 0.03, y + 0.03, 0.94, 0.94, [0.32; 4]),
                    _ => {
                        // liquid: round only the corners that have no dark neighbour on either side
                        let (u, b, l, rt, k) = (d_at(r - 1, c), d_at(r + 1, c), d_at(r, c - 1), d_at(r, c + 1), 0.5);
                        let pick = |on: bool| if on { k } else { 0.0 };
                        d += &rr(x, y, 1.0, 1.0, [pick(!u && !l), pick(!u && !rt), pick(!b && !rt), pick(!b && !l)]);
                    }
                }
            }
        }
    }

    let mut f = String::new();
    for (r0, c0) in [(0, 0), (0, ni - 7), (ni - 7, 0)] {
        let (x, y) = (c0 as f64 + Z, r0 as f64 + Z);
        if o.corners == "circle" {
            f += &(circ(x + 3.5, y + 3.5, 3.5) + &circ(x + 3.5, y + 3.5, 2.5) + &circ(x + 3.5, y + 3.5, 1.5));
        } else {
            let radii = match o.corners.as_str() {
                "round" => [2.2, 1.4, 0.9],
                "leaf" => [3.2, 2.2, 1.4],
                _ => [0.0, 0.0, 0.0],
            };
            let leaf = o.corners == "leaf";
            let k = |v: f64, s: f64| if leaf { [v, s, v, s] } else { [v; 4] };
            f += &(rr(x, y, 7.0, 7.0, k(radii[0], 0.5)) + &rr(x + 1.0, y + 1.0, 5.0, 5.0, k(radii[1], 0.3)) + &rr(x + 2.0, y + 2.0, 3.0, 3.0, k(radii[2], 0.2)));
        }
    }
    for &(ar, ac) in &aligns {
        let (x, y) = (ac as f64 + Z - 2.0, ar as f64 + Z - 2.0);
        let rd = if o.corners == "square" { 0.0 } else if o.corners == "circle" { 2.5 } else { 1.2 };
        if o.corners == "circle" {
            f += &(circ(x + 2.5, y + 2.5, 2.5) + &circ(x + 2.5, y + 2.5, 1.5) + &circ(x + 2.5, y + 2.5, 0.55));
        } else {
            f += &(rr(x, y, 5.0, 5.0, [rd; 4]) + &rr(x + 1.0, y + 1.0, 3.0, 3.0, [rd * 0.6; 4]) + &rr(x + 2.0, y + 2.0, 1.0, 1.0, [0.3; 4]));
        }
    }

    let pad = if bg == "none" { "#ffffff" } else { bg };
    let logo_svg = match logo {
        Some(href) => {
            let ls = l_size as f64;
            format!(
                "<path fill=\"{pad}\" d=\"{}\"/><clipPath id=\"ql\"><path d=\"{}\"/></clipPath><image href=\"{href}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid slice\" clip-path=\"url(#ql)\"/>",
                rr(l0 + Z - 0.5, l0 + Z - 0.5, ls + 1.0, ls + 1.0, [1.0; 4]),
                rr(l0 + Z, l0 + Z, ls, ls, [0.8; 4]),
                n(l0 + Z), n(l0 + Z), n(ls), n(ls)
            )
        }
        None => String::new(),
    };
    let label_svg = if o.label.is_empty() {
        String::new()
    } else {
        format!(
            "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-family=\"Segoe UI, Arial, sans-serif\" font-weight=\"600\" font-size=\"2.6\" fill=\"{}\">{}</text>",
            n(w_all / 2.0), n(nf + Z + 3.6), if fg == "grad" { "#c41e3a" } else { fg }, esc(&o.label)
        )
    };
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" shape-rendering=\"geometricPrecision\">",
        n(w_all), n(w_all + label_h)
    );
    svg += "<defs><linearGradient id=\"qg\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\"><stop offset=\"0\" stop-color=\"#e2620c\"/><stop offset=\"1\" stop-color=\"#c41e3a\"/></linearGradient></defs>";
    if bg != "none" {
        svg += &format!("<rect width=\"{}\" height=\"{}\" rx=\"1.6\" fill=\"{bg}\"/>", n(w_all), n(w_all + label_h));
    }
    svg += &format!("<path fill=\"{paint}\" d=\"{d}\"/><path fill=\"{paint}\" fill-rule=\"evenodd\" d=\"{f}\"/>{logo_svg}{label_svg}</svg>");
    Ok(svg)
}

/// The size step of `qrPng(svg, px)`: the same SVG with its own size set to `px` wide, so that it
/// is drawn at that size and not at one pixel per module.
pub fn sized(svg: &str, px: u32) -> Option<String> {
    let view = svg.split_once("viewBox=\"0 0 ")?.1.split_once('"')?.0;
    let (w, h) = view.split_once(' ')?;
    let (w, h) = (w.parse::<f64>().ok()?, h.parse::<f64>().ok()?);
    let height = (px as f64 * h / w).round();
    // "none": the height is a whole number, which would otherwise leave a sliver at two edges.
    Some(svg.replacen("<svg ", &format!("<svg width=\"{px}\" height=\"{height}\" preserveAspectRatio=\"none\" "), 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads() {
        let of = |kind: i32, set: &[(usize, &str)]| {
            let mut f: [String; FIELDS] = Default::default();
            set.iter().for_each(|(i, v)| f[*i] = v.to_string());
            payload(kind, &f)
        };
        assert_eq!(of(0, &[(0, " ornek.com/davet ")]), "https://ornek.com/davet");
        assert_eq!(of(0, &[(0, "http://ornek.com")]), "http://ornek.com");
        assert_eq!(of(0, &[(0, "TEL:0212.555")]), "TEL:0212.555");
        assert_eq!(of(0, &[(0, "merhaba. dünya")]), "merhaba. dünya");
        assert_eq!(of(1, &[(1, "Ev"), (2, "gizli 12")]), "WIFI:T:WPA;S:Ev;P:gizli 12;;");
        assert_eq!(of(1, &[(1, "A;B:\"C\""), (2, "a\\,b")]), "WIFI:T:WPA;S:A\\;B\\:\\\"C\\\";P:a\\\\\\,b;;");
        assert_eq!(of(1, &[(1, "Kafe")]), "WIFI:T:nopass;S:Kafe;;");
        assert_eq!(of(1, &[(2, "parola")]), "");
        assert_eq!(
            of(2, &[(3, "Ayşe Nur Yılmaz"), (4, "+90 555"), (5, "a@b.com")]),
            "BEGIN:VCARD\nVERSION:3.0\nN:Yılmaz;Ayşe Nur;;;\nFN:Ayşe Nur Yılmaz\nTEL;TYPE=CELL:+90 555\nEMAIL:a@b.com\nEND:VCARD"
        );
        assert!(of(2, &[(4, "555")]).contains("N:;555;;;\nFN:555\n"));
        assert_eq!(of(2, &[]), "");
        assert_eq!(of(3, &[(6, " selam "), (0, "x")]), "selam");
    }

    #[test]
    fn sized_for_a_picture() {
        let mut o = QrOpts::default();
        let s = sized(&qr_svg(&o, "https://example.com", None).unwrap(), 1024).unwrap();
        assert!(s.starts_with("<svg width=\"1024\" height=\"1024\" "));
        o.label = "x".into();
        let s = sized(&qr_svg(&o, "https://example.com", None).unwrap(), 1024).unwrap();
        assert!(s.starts_with("<svg width=\"1024\" height=\"1210\" ")); // 1024 * 39 / 33
        assert!(sized("<svg>", 1024).is_none());
    }

    #[test]
    fn matrix_size_and_version() {
        let m = encode("https://example.com", false).unwrap();
        // 19 bytes at level M fit version 2 (capacity 26 bytes): 25x25 modules.
        assert_eq!((m.version, m.size, m.modules.len()), (2, 25, 625));
        let h = encode("https://example.com", true).unwrap();
        // level H holds only 14 bytes in version 2, so the logo forces version 3 (29x29).
        assert_eq!((h.version, h.size), (3, 29));
        assert_eq!(encode("a", false).unwrap().size, 21); // version 1
        assert_eq!(encode("", false).unwrap().version, 1);
    }

    #[test]
    fn finder_patterns_present() {
        let m = encode("Adacık çğş 😀", false).unwrap();
        for (r0, c0) in [(0, 0), (0, m.size - 7), (m.size - 7, 0)] {
            assert!(m.dark(r0, c0) && m.dark(r0 + 6, c0 + 6) && m.dark(r0 + 3, c0 + 3));
            assert!(!m.dark(r0 + 1, c0 + 1) && !m.dark(r0 + 5, c0 + 5));
        }
        assert!(m.dark(m.size - 8, 8)); // the fixed dark module
    }

    #[test]
    fn too_long() {
        assert_eq!(encode(&"x".repeat(3000), false).unwrap_err(), QrError::TooLong);
        assert!(qr_svg(&QrOpts::default(), &"x".repeat(3000), None).is_err());
    }

    #[test]
    fn default_svg_shape() {
        let o = QrOpts::default();
        let svg = qr_svg(&o, "https://example.com", None).unwrap();
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 33 33\" shape-rendering=\"geometricPrecision\">"));
        assert!(svg.contains("<rect width=\"33\" height=\"33\" rx=\"1.6\" fill=\"#ffffff\"/>"));
        assert!(svg.contains("<path fill=\"#a11cbf\" d=\"M"));
        assert!(svg.contains("fill-rule=\"evenodd\""));
        assert!(svg.ends_with("</svg>"));
        assert!(!svg.contains("<text"));
        assert!(!svg.contains("<image"));
    }

    #[test]
    fn options_reach_the_svg() {
        let base = QrOpts::default();
        let t = "merhaba";
        let mk = |f: &dyn Fn(&mut QrOpts)| {
            let mut o = base.clone();
            f(&mut o);
            qr_svg(&o, t, None).unwrap()
        };
        let liquid = qr_svg(&base, t, None).unwrap();
        let square = mk(&|o| o.style = "square".into());
        let dots = mk(&|o| o.style = "dots".into());
        let lines = mk(&|o| o.style = "lines".into());
        let rounded = mk(&|o| o.style = "rounded".into());
        assert!(square.contains("h1v1h-1z") && !liquid.contains("h1v1h-1z"));
        assert!(dots.contains("a0.47 0.47 0 1 0 0.94 0"));
        assert!(lines.contains("A0.4 0.4 0 0 1"));
        assert!(rounded.contains("A0.32 0.32 0 0 1"));
        let all = [&liquid, &square, &dots, &lines, &rounded];
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }
        // corners: circle uses circle paths with r=3.5 for the finder rings
        let circle = mk(&|o| o.corners = "circle".into());
        assert!(circle.contains("a3.5 3.5 0 1 0 7 0"));
        let leaf = mk(&|o| o.corners = "leaf".into());
        assert!(leaf.contains("A3.2 3.2 0 0 1"));
        // background and colour
        let night = mk(&|o| o.bg = "night".into());
        assert!(night.contains("fill=\"#14161a\"") && night.contains("<path fill=\"#a11cbf\""));
        let night_black = mk(&|o| {
            o.bg = "night".into();
            o.color = "#111111".into();
        });
        assert!(night_black.contains("<path fill=\"#ffffff\"")); // black on night flips to white
        let clear = mk(&|o| o.bg = "clear".into());
        assert!(!clear.contains("<rect"));
        let grad = mk(&|o| o.color = "grad".into());
        assert!(grad.contains("<path fill=\"url(#qg)\""));
        let unknown_bg = mk(&|o| o.bg = "weird".into());
        assert!(unknown_bg.contains("fill=\"#ffffff\""));
    }

    #[test]
    fn label_and_logo() {
        let mut o = QrOpts::default();
        o.label = "A & <B> \"c\"".into();
        let svg = qr_svg(&o, "x", None).unwrap();
        assert!(svg.contains("viewBox=\"0 0 29 35\""));
        assert!(svg.contains(">A &amp; &lt;B&gt; &quot;c&quot;</text>"));
        assert!(svg.contains("fill=\"#a11cbf\">A &amp;"));
        o.color = "grad".into();
        assert!(qr_svg(&o, "x", None).unwrap().contains("fill=\"#c41e3a\">"));
        let with_logo = qr_svg(&QrOpts::default(), "x", Some("data:image/png;base64,AAAA")).unwrap();
        assert!(with_logo.contains("<clipPath id=\"ql\">"));
        assert!(with_logo.contains("<image href=\"data:image/png;base64,AAAA\""));
        // logo (level H) with 'x' still version 1 (17 bytes at H): size 21 -> logo side 5
        assert!(with_logo.contains("width=\"5\" height=\"5\""));
    }

    #[test]
    fn opts_merge() {
        let mut o = QrOpts::default();
        assert!(o.set("style", "dots"));
        assert!(!o.set("nope", "x"));
        assert_eq!(o.style, "dots");
        assert_eq!(QR_COLORS.len(), 6);
        assert_eq!(qr_bg("clear"), Some("none"));
        assert_eq!(qr_bg("x"), None);
    }

    #[test]
    fn alignment_table_covers_all_versions() {
        assert_eq!(QR_ALIGN.len(), 41);
        assert_eq!(QR_ALIGN[40].len(), 7);
        // version 7 (45x45) must draw alignment patterns: evenodd path longer than a v1 code's
        let long = qr_svg(&QrOpts::default(), &"y".repeat(120), None).unwrap();
        assert!(long.contains("viewBox=\"0 0 53 53\"")); // v7: 45 + 8
    }
}
