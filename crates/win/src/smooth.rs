//! The Smooth shell next to us: whether it runs, and its settings file (read only).

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{BOOLEAN, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows_sys::Win32::System::Threading::{INFINITE, RegisterWaitForSingleObject, WT_EXECUTEINWAITTHREAD};
use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

/// `ADACIK_TEST_SMOOTH` points tests at another folder.
fn dir() -> Option<PathBuf> {
    std::env::var_os("ADACIK_TEST_SMOOTH")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Smooth")))
}

/// Its settings, `None` when it is not installed (or the file is being replaced right now).
pub fn smooth_config() -> Option<String> {
    std::fs::read_to_string(dir()?.join("config.toml")).ok()
}

/// Its window exists. Asked at the moment something is about to be shown, so nothing has to
/// follow Smooth's coming and going.
pub fn smooth_running() -> bool {
    let class: Vec<u16> = "SmoothShell\0".encode_utf16().collect();
    // SAFETY: NUL-terminated class name that outlives the call.
    unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) != 0 }
}

struct Watch {
    change: HANDLE,
    f: Box<dyn Fn() + Send + Sync>,
}

/// Calls `f` whenever something in Smooth's folder was written. Windows' thread pool does the
/// waiting (no thread of ours, no polling); `f` runs there and should only queue work. Lasts until
/// the process ends. False when Smooth is not installed.
pub fn watch_smooth(f: impl Fn() + Send + Sync + 'static) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let Some(dir) = dir().filter(|d| d.join("config.toml").is_file()) else { return false };
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated path; the handle and the boxed closure are handed to the wait,
    // which never ends, so both are leaked on purpose.
    unsafe {
        // Smooth writes a new file and renames it over the old one: both kinds of change.
        let change = FindFirstChangeNotificationW(
            path.as_ptr(),
            0,
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
        );
        if change == INVALID_HANDLE_VALUE {
            return false;
        }
        let watch = Box::into_raw(Box::new(Watch { change, f: Box::new(f) }));
        let mut wait: HANDLE = 0;
        // In the wait thread: it does not look at the handle again before the callback re-armed it.
        RegisterWaitForSingleObject(&mut wait, change, Some(changed), watch as _, INFINITE, WT_EXECUTEINWAITTHREAD) != 0
    }
}

unsafe extern "system" fn changed(ctx: *mut core::ffi::c_void, _timed_out: BOOLEAN) {
    // SAFETY: the leaked `Watch` this wait was registered with.
    let w = unsafe { &*(ctx as *const Watch) };
    // Re-arm first, so a write while `f` runs is not missed.
    // SAFETY: the live change handle.
    unsafe { FindNextChangeNotification(w.change) };
    (w.f)();
}
