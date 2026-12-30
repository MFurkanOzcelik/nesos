//! Screenshots and text capture (main.js `onScreenshot`, `shot:save`, `shot`; app.js `SHOT`,
//! `shotAct`, `doShot`, `doOcr`, `onClipNew`): the pure parts.

/// The island shows a new screenshot this long (`SHOT_MS`). Hovering it pauses the countdown;
/// leaving without choosing resumes it from where it stopped (Electron restarted it at 3 s; the
/// user asked for a resume), but never with less than `MIN_AFTER_HOVER_MS` left, so the card does
/// not vanish the moment the cursor leaves it.
use crate::{say, sayf};

pub const SHOW_MS: u64 = 6000;
pub const MIN_AFTER_HOVER_MS: u64 = 1000;
/// The Snipping Tool's own "copied" toast right after a screenshot is not shown again (`snipEcho`).
pub const SNIP_ECHO_MS: i64 = 15_000;
/// main.js `onScreenshot`: the Snipping Tool's auto-saved file is looked for this many times,
/// this far apart, and counts when it is at most `SAVED_WITHIN_MS` older than the copy.
pub const FIND_TRIES: u32 = 6;
pub const FIND_GAP_MS: u64 = 300;
pub const SAVED_WITHIN_MS: i64 = 6000;
/// Our own copies (when the Snipping Tool saved none) are deleted after 3 days (`cleanShotTmp`).
pub const TMP_KEEP_MS: i64 = 3 * 86_400_000;
/// The island thumbnail is made this large at most (`k = min(1, 240 / w, 156 / h)`).
pub const THUMB_MAX: (u32, u32) = (240, 156);

/// Size of the island thumbnail for a `w` x `h` screenshot.
pub fn thumb_size(w: u32, h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    let k = (THUMB_MAX.0 as f64 / w as f64).min(THUMB_MAX.1 as f64 / h as f64).min(1.0);
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

/// `shotName`: "Ekran görüntüsü 2026-12-06 101112.png" (local date and time).
pub fn tmp_name(y: u16, mo: u16, d: u16, h: u16, mi: u16, s: u16) -> String {
    sayf!(
        "Ekran görüntüsü {y:04}-{mo:02}-{d:02} {h:02}{mi:02}{s:02}.png",
        "Screenshot {y:04}-{mo:02}-{d:02} {h:02}{mi:02}{s:02}.png"
    )
}

/// `shot:save`: `name.png` when free, else `name (1).png`, `name (2).png`, ...
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|i| format!("{stem} ({i}){ext}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| name.to_string())
}

/// The OCR banner's second line: `t.replace(/\s+/g, ' ').slice(0, 52) + ' · tamamı için tıkla'`.
pub fn ocr_banner_sub(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // A leading/trailing run of whitespace becomes one space in JS; trimmed here it is invisible
    // in the banner either way.
    let head: String = one.chars().take(52).collect();
    sayf!("{head} · tamamı için tıkla", "{head} · click for all of it")
}

/// `onClipNew`: what the closed island says when something was copied (never the content: it
/// may be a password). Image: title and "w × h"; text: title and its length in JS characters.
pub fn copy_note_image(w: u32, h: u32) -> (&'static str, String) {
    (say!("Görsel panoya kopyalandı", "Picture copied"), if w > 0 { format!("{w} × {h}") } else { String::new() })
}

pub fn copy_note_text(js_len: usize) -> (&'static str, String) {
    (say!("Metin panoya kopyalandı", "Text copied"), sayf!("{js_len} karakter", "{js_len} characters"))
}

/// How long a copy note stays (`banner(..., 1800)`).
pub const COPY_NOTE_MS: u64 = 1800;

/// "W × H" of the island's header line (`Panoda · kaydedildi · 1920×1080`).
pub fn head_line(saved: bool, w: u32, h: u32) -> String {
    sayf!("Panoda{} · {w}×{h}", "Copied{} · {w}×{h}", if saved { say!(" · kaydedildi", " · saved") } else { "" })
}

/// main.js `shot` save name: "Screenshot 2026-12-06-10-11-12.png" (UTC, toISOString).
pub fn region_name(utc_stamp: &str) -> String {
    format!("Screenshot {utc_stamp}.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_fits_the_box() {
        assert_eq!(thumb_size(1920, 1080), (240, 135));
        assert_eq!(thumb_size(400, 1000), (62, 156));
        assert_eq!(thumb_size(100, 50), (100, 50));
        assert_eq!(thumb_size(0, 5), (1, 1));
    }

    #[test]
    fn names() {
        assert_eq!(tmp_name(2026, 12, 6, 9, 5, 7), "Ekran görüntüsü 2026-12-06 090507.png");
        assert_eq!(region_name("2026-12-06-10-11-12"), "Screenshot 2026-12-06-10-11-12.png");
        let taken = |n: &str| n == "a.png" || n == "a (1).png";
        assert_eq!(unique_name("a.png", taken), "a (2).png");
        assert_eq!(unique_name("b.png", taken), "b.png");
        assert_eq!(unique_name("noext", |n| n == "noext"), "noext (1)");
    }

    #[test]
    fn banner_lines() {
        let long = "Merhaba\n  dünya\tbu çok uzun bir metin ve elli iki karakteri kesinlikle aşıyor";
        let s = ocr_banner_sub(long);
        assert!(s.starts_with("Merhaba dünya bu"));
        assert!(s.ends_with(" · tamamı için tıkla"));
        assert_eq!(s.chars().count(), 52 + " · tamamı için tıkla".chars().count());
        assert_eq!(copy_note_text(12).1, "12 karakter");
        assert_eq!(copy_note_image(800, 600).1, "800 × 600");
        assert_eq!(head_line(true, 10, 20), "Panoda · kaydedildi · 10×20");
        assert_eq!(head_line(false, 10, 20), "Panoda · 10×20");
    }
}
