//! Text from an image with Windows' own OCR engine (`Windows.Media.Ocr`), in process.
//!
//! Electron ran `ocr.ps1` in a PowerShell process for every read (~1-2 s of start-up); this is
//! the same WinRT call made directly: `OcrEngine.TryCreateFromUserProfileLanguages()` picks the
//! first language of the user's profile that has an OCR pack installed (Turkish when its pack is
//! there, otherwise the next profile language, e.g. English), and no engine at all means no
//! text, as in the reference. Lines are joined with "\n" and the result trimmed (`ocr.ps1` +
//! main.js `runOcr`).
//!
//! Not in the reference: images larger than the engine accepts (`MaxImageDimension`, ~2600 px;
//! the script failed on those and returned nothing) are scaled down to fit first.

use std::cell::Cell;

use adacik_core::event::Pixels;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

thread_local! {
    static WINRT: Cell<bool> = const { Cell::new(false) };
}

/// WinRT on the calling (short-lived) thread, once.
pub(crate) fn winrt() {
    WINRT.with(|w| {
        if !w.replace(true) {
            // SAFETY: before the first WinRT call on this thread; "already initialised" is fine.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        }
    });
}

/// The text in `px` (straight RGBA); `None` when no OCR engine is available or it failed,
/// `Some("")` when it read nothing. Blocks for the recognition; call it off the UI thread with
/// WinRT initialised ([`winrt`]).
pub(crate) fn recognize(px: &Pixels) -> Option<String> {
    if px.w == 0 || px.h == 0 {
        return Some(String::new());
    }
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok()?;
    let max = OcrEngine::MaxImageDimension().ok().filter(|m| *m > 0).unwrap_or(2600);
    let (w, h, scaled);
    let rgba: &[u8] = if px.w.max(px.h) > max {
        let k = max as f64 / px.w.max(px.h) as f64;
        w = ((px.w as f64 * k).round() as u32).max(1);
        h = ((px.h as f64 * k).round() as u32).max(1);
        scaled = adacik_core::clips::downscale(&px.rgba, px.w, px.h, w, h);
        &scaled
    } else {
        (w, h) = (px.w, px.h);
        &px.rgba
    };
    // BGRA (opaque, so premultiplied is the same).
    let mut bgra = Vec::with_capacity(rgba.len());
    for p in rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let wr = DataWriter::new().ok()?;
    wr.WriteBytes(&bgra).ok()?;
    drop(bgra);
    let buf = wr.DetachBuffer().ok()?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w as i32, h as i32).ok()?;
    let result = engine.RecognizeAsync(&bmp).and_then(|op| op.join()).ok()?;
    let lines = result.Lines().ok()?;
    let mut out = Vec::new();
    for l in lines {
        if let Ok(t) = l.Text() {
            out.push(t.to_string_lossy());
        }
    }
    Some(out.join("\n").trim().to_string())
}

/// main.js `ocr:file`: the text of an image file, read on a short-lived thread; `done` runs on
/// it with `None` when the file could not be read or no engine is there. False when the thread
/// could not start.
pub fn read_file_text(path: String, done: impl FnOnce(Option<String>) + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("adacik-ocr".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            winrt();
            let text = std::fs::read(&path)
                .ok()
                .and_then(|b| crate::img::decode_bytes(&b, crate::img::Scale::Full))
                .and_then(|(rgba, w, h)| recognize(&Pixels { w, h, rgba }));
            done(text)
        })
        .is_ok()
}
