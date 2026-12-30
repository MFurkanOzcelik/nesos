//! Saving next to the screenshots: `Pictures\Nesos` (main.js `saveDir` / `save:file` / `openDir`).

use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

/// `Pictures\Nesos`, created when missing (`app.getPath('pictures')` follows a redirected
/// Pictures folder, so the known-folder API rather than `%USERPROFILE%\Pictures`).
pub fn save_dir() -> Option<PathBuf> {
    let dir = pictures()?.join("Nesos");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The Pictures folder. `ADACIK_PICTURES` replaces it (trial runs and tests must not write into
/// the user's own Pictures).
pub(crate) fn pictures() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ADACIK_PICTURES") {
        return Some(PathBuf::from(p));
    }
    // SAFETY: the returned string is owned by us and freed with CoTaskMemFree after copying.
    let base = unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s?
    };
    Some(PathBuf::from(base))
}

/// Writes `data` as `<base> <UTC stamp>.<ext>` there (`save:file`); returns the path.
pub fn save_file(base: &str, ext: &str, data: &[u8]) -> Option<PathBuf> {
    let f = save_dir()?.join(format!("{base} {}.{ext}", stamp(now_secs())));
    std::fs::write(&f, data).ok()?;
    Some(f)
}

/// [`save_file`] for straight RGBA pixels, as a PNG. Encoding needs WinRT, which the UI thread
/// must not start, so it runs on a short thread of its own; `done` runs there too.
pub fn save_png(base: &'static str, rgba: Vec<u8>, w: u32, h: u32, done: impl FnOnce(bool) + Send + 'static) {
    let work = move || {
        crate::ocr::winrt();
        let ok = crate::img::encode_png(&rgba, w, h).and_then(|png| save_file(base, "png", &png)).is_some();
        done(ok);
    };
    // Err only when Windows is out of threads; the page then stays without its message.
    let _ = std::thread::Builder::new().name("adacik-save-png".into()).stack_size(512 * 1024).spawn(work);
}

/// Writes `data` as `name` there; returns the path.
pub(crate) fn save_file_named(name: &str, data: &[u8]) -> Option<PathBuf> {
    let f = save_dir()?.join(name);
    std::fs::write(&f, data).ok()?;
    Some(f)
}

/// The UTC stamp of now, as [`save_file`] names files.
pub(crate) fn utc_stamp() -> String {
    stamp(now_secs())
}

/// Opens the folder in Explorer (`openDir`).
pub fn open_save_dir() {
    if let Some(d) = save_dir() {
        // Err only when explorer.exe cannot start; nothing to report then.
        let _ = std::process::Command::new("explorer.exe").arg(d).spawn();
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `new Date().toISOString().replace(/[:T]/g, '-').slice(0, 19)`: "2026-12-02-10-11-12" (UTC).
fn stamp(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}-{:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn iso_stamp() {
        assert_eq!(super::stamp(0), "1970-01-01-00-00-00");
        // 2026-12-02T10:11:12Z
        assert_eq!(super::stamp(1_796_206_272), "2026-12-02-10-11-12");
        assert_eq!(super::stamp(951_782_400), "2000-02-29-00-00-00");
    }
}
