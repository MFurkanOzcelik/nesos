//! Files of the screenshot island and the file shelf (main.js `onScreenshot`, `shot:save`,
//! `cleanShotTmp`, `reveal`, `open`, `drag`).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use adacik_core::event::{Event, EventSender, Pixels, ShotInfo};
use adacik_core::shot;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Screenshots, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn mtime_ms(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

/// Where Windows saves screenshots (the Snipping Tool's auto-save): the Screenshots known folder,
/// else `Pictures\Screenshots`. Under `ADACIK_PICTURES` (trial runs) it is the Screenshots folder
/// in there.
pub(crate) fn screenshots_dir() -> Option<PathBuf> {
    if std::env::var_os("ADACIK_PICTURES").is_none() {
        // SAFETY: the returned string is ours and freed with CoTaskMemFree after copying.
        let known = unsafe {
            SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_DEFAULT, None).ok().and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            })
        };
        if let Some(k) = known {
            return Some(PathBuf::from(k));
        }
    }
    Some(crate::files::pictures()?.join("Screenshots"))
}

/// The newest PNG in the Screenshots folder written at most [`shot::SAVED_WITHIN_MS`] before
/// `at` (or after it).
fn find_saved(at: i64) -> Option<PathBuf> {
    let dir = screenshots_dir()?;
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")))
        .filter_map(|p| mtime_ms(&p).map(|t| (t, p)))
        .filter(|(t, _)| *t > at - shot::SAVED_WITHIN_MS)
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

/// Local date and time with seconds, for our own copy's name.
fn local_name() -> String {
    // SAFETY: GetLocalTime fills the struct and cannot fail.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    shot::tmp_name(t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// main.js `onScreenshot` on a short-lived thread: waits a little for the Snipping Tool's own
/// file (it saves at about the same moment as it copies; a bounded wait of up to
/// [`shot::FIND_TRIES`] x [`shot::FIND_GAP_MS`], never a standing poll), otherwise copies the
/// clipboard picture `png` into `shots` (kept 3 days). Then reports it with its thumbnail.
pub(crate) fn spawn_find(png: PathBuf, shots: Option<PathBuf>, tx: EventSender) {
    // Err only when the thread cannot start; the island then shows nothing.
    let _ = std::thread::Builder::new().name("adacik-shot".into()).stack_size(512 * 1024).spawn(move || {
        let at = now_ms();
        let mut file = None;
        for i in 0..shot::FIND_TRIES {
            file = find_saved(at);
            if file.is_some() {
                break;
            }
            if i + 1 < shot::FIND_TRIES {
                std::thread::sleep(Duration::from_millis(shot::FIND_GAP_MS));
            }
        }
        let saved = file.is_some();
        let file = match file {
            Some(f) => f,
            None => {
                let Some(dir) = shots else { return };
                let f = dir.join(local_name());
                if std::fs::create_dir_all(&dir).is_err() || std::fs::copy(&png, &f).is_err() {
                    return;
                }
                f
            }
        };
        crate::ocr::winrt();
        let Some(bytes) = std::fs::read(&png).ok().or_else(|| std::fs::read(&file).ok()) else { return };
        let Some((rgba, w, h)) = crate::img::decode_bytes(&bytes, crate::img::Scale::Full) else { return };
        drop(bytes);
        let (tw, th) = shot::thumb_size(w, h);
        let small = adacik_core::clips::downscale(&rgba, w, h, tw, th);
        drop(rgba);
        tx.send(Event::Shot(ShotInfo {
            path: file.to_string_lossy().into_owned(),
            saved,
            thumb: Pixels { w: tw, h: th, rgba: small },
            w,
            h,
        }));
    });
}

/// main.js `shot:save` ("Kaydet" when the Snipping Tool did not save it): a copy in the
/// Screenshots folder under a free name. Blocking file copy; small files.
pub fn save_shot_copy(path: &str) -> Option<String> {
    let src = Path::new(path);
    if !src.is_file() {
        return None;
    }
    let dir = screenshots_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let name = src.file_name()?.to_string_lossy().into_owned();
    let name = shot::unique_name(&name, |n| dir.join(n).exists());
    let dest = dir.join(name);
    std::fs::copy(src, &dest).ok()?;
    Some(dest.to_string_lossy().into_owned())
}

/// `cleanShotTmp`: our own copies older than 3 days go (on a short-lived thread).
pub fn clean_shot_tmp(state_dir: PathBuf) {
    // Err only when the thread cannot start; the files are then cleaned next time.
    let _ = std::thread::Builder::new().name("adacik-clean".into()).stack_size(128 * 1024).spawn(move || {
        let old = now_ms() - shot::TMP_KEEP_MS;
        let Ok(rd) = std::fs::read_dir(state_dir.join("shots")) else { return };
        for p in rd.flatten().map(|e| e.path()) {
            if mtime_ms(&p).is_some_and(|t| t < old) {
                // Err: in use or already gone; tried again next start.
                let _ = std::fs::remove_file(p);
            }
        }
    });
}

/// `shell.showItemInFolder`: an Explorer window with the file selected.
pub fn reveal(path: &str) {
    // Err only when explorer.exe cannot start; nothing to report then.
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{path}")).spawn();
}

/// app.js `api.send('drag', path)` -> `startDrag({ file })`: drags a shelf file out of the
/// island into Explorer, a mail, a chat... The shell's own data object for the file (the same
/// one Explorer drags: CF_HDROP and the shell formats) with the shell's drag image and default
/// drop source. Runs the OLE drag loop on the calling thread, which must be the window's (OLE
/// initialised, STA; winit does that for its own drop target) and returns when the drop is done
/// or cancelled. True when something accepted the file.
pub fn drag_out(hwnd: crate::Hwnd, path: &str) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropSource};
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop};
    use windows::core::HSTRING;
    // SAFETY: COM calls on the UI thread (OLE initialised by winit); the interfaces are released
    // when they go out of scope.
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None) else {
            return false;
        };
        let Ok(data) = item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return false };
        // A move would take the file away from where the shelf points: copy and link only.
        let allowed = DROPEFFECT_COPY | DROPEFFECT_LINK;
        // The island must not take its own file back.
        crate::drop::OWN.store(true, std::sync::atomic::Ordering::Relaxed);
        let r = SHDoDragDrop(Some(HWND(hwnd as *mut _)), &data, None::<&IDropSource>, allowed);
        crate::drop::OWN.store(false, std::sync::atomic::Ordering::Relaxed);
        match r {
            Ok(e) => e != DROPEFFECT_NONE,
            Err(_) => false,
        }
    }
}
