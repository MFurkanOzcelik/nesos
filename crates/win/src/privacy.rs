//! Which apps use the camera / microphone right now (helper.cs `Activity.InUse`, `WatchPrivacy`).
//!
//! Windows records per app when it started and stopped using each device under
//! `HKCU\...\CapabilityAccessManager\ConsentStore\{webcam,microphone}`; "started, not stopped"
//! (`LastUsedTimeStop == 0`) means in use now, which is what the taskbar's privacy icon reads.
//! The thread sleeps in `WaitForMultipleObjects` on `RegNotifyChangeKeyValue` events for both
//! keys (whole subtree, names and values) and a stop event; nothing polls. helper.cs also re-read
//! every 30 s "as a safety net"; the notifications have not been seen to miss a change, so that
//! wake-up is left out.
//!
//! `ADACIK_PRIV_ROOT` moves the root to `HKCU\<value>` (with `webcam` / `microphone` under it),
//! so the watcher can be tried with made-up entries without a real camera app.

use std::collections::HashMap;
use std::time::Duration;

use adacik_core::event::{Event, EventSender};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME,
    REG_QWORD, RegCloseKey, RegEnumKeyExW, RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject};

const ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
/// A start writes two values (start, then stop = 0): read once after both (helper.cs 150 ms).
const SETTLE: Duration = Duration::from_millis(150);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn open(parent: HKEY, sub: &str, access: u32) -> Option<HKEY> {
    let w = wide(sub);
    let mut k: HKEY = 0;
    // SAFETY: NUL-terminated name, out-pointer to a live local.
    (unsafe { RegOpenKeyExW(parent, w.as_ptr(), 0, access, &mut k) } == 0).then_some(k)
}

fn subkeys(k: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = [0u16; 512];
    for i in 0.. {
        let mut n = buf.len() as u32;
        // SAFETY: buffer and its length in characters; the rest is optional and null.
        let st = unsafe {
            RegEnumKeyExW(k, i, buf.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if st != 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..n as usize]));
    }
    out
}

fn qword(k: HKEY, name: &str) -> Option<u64> {
    let w = wide(name);
    let (mut ty, mut v, mut len) = (0u32, 0u64, 8u32);
    // SAFETY: 8-byte buffer for a REG_QWORD; the type is checked before the value is used.
    let st = unsafe { RegQueryValueExW(k, w.as_ptr(), std::ptr::null(), &mut ty, &mut v as *mut u64 as *mut u8, &mut len) };
    (st == 0 && ty == REG_QWORD && len == 8).then_some(v)
}

/// helper.cs `Active`: started (non-zero start) and not stopped (stop present and zero).
fn active(k: HKEY) -> bool {
    matches!((qword(k, "LastUsedTimeStart"), qword(k, "LastUsedTimeStop")), (Some(st), Some(0)) if st != 0)
}

fn root_path() -> String {
    std::env::var("ADACIK_PRIV_ROOT").unwrap_or_else(|_| ROOT.to_string())
}

/// helper.cs `InUse(cap)`: display names of the apps using `cap` now, without repeats.
fn in_use(cap_key: HKEY, names: &mut HashMap<String, String>) -> Vec<String> {
    let mut res: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !res.contains(&n) {
            res.push(n);
        }
    };
    for sub in subkeys(cap_key) {
        if sub == "NonPackaged" {
            let Some(np) = open(cap_key, &sub, KEY_READ) else { continue };
            for s2 in subkeys(np) {
                if let Some(k) = open(np, &s2, KEY_READ) {
                    if active(k) {
                        add(app_name(&s2, false, names));
                    }
                    // SAFETY: a key we opened.
                    unsafe { RegCloseKey(k) };
                }
            }
            // SAFETY: a key we opened.
            unsafe { RegCloseKey(np) };
        } else if let Some(k) = open(cap_key, &sub, KEY_READ) {
            if active(k) {
                add(app_name(&sub, true, names));
            }
            // SAFETY: a key we opened.
            unsafe { RegCloseKey(k) };
        }
    }
    res
}

/// helper.cs `AppName`: a packaged app's display name, a desktop program's file description (or
/// file name), else the middle of the package family name; cached per key.
fn app_name(key: &str, packaged: bool, cache: &mut HashMap<String, String>) -> String {
    if let Some(n) = cache.get(key) {
        return n.clone();
    }
    let mut n = if packaged { package_name(key) } else { file_description(&key.replace('#', "\\")) };
    if n.trim().is_empty() {
        n = family_fallback(key);
    }
    let n = n.trim().to_string();
    cache.insert(key.to_string(), n.clone());
    n
}

/// `^[^.]*\.([^_]+)_` of the key, or the key itself.
fn family_fallback(key: &str) -> String {
    if let Some((_, rest)) = key.split_once('.')
        && let Some((mid, _)) = rest.split_once('_')
        && !mid.is_empty()
    {
        return mid.to_string();
    }
    key.to_string()
}

/// The display name Windows keeps for an installed package (what `PackageManager` returns):
/// `DisplayName` of the main package in the per-user AppModel repository, resolved through
/// `SHLoadIndirectString` when it is a resource reference. Without WinRT's deployment API, which
/// would load its whole client into the process.
fn package_name(family: &str) -> String {
    let Some((pname, publisher)) = family.rsplit_once('_') else { return String::new() };
    const REPO: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let Some(repo) = open(HKEY_CURRENT_USER, REPO, KEY_READ) else { return String::new() };
    // A main package's full name is Name_Version_Arch__PublisherId (no resource id); resource
    // packages ("..._neutral_split.scale-100_...") carry no name of their own.
    let prefix = format!("{pname}_");
    let suffix = format!("__{publisher}");
    let full = subkeys(repo).into_iter().find(|s| s.starts_with(&prefix) && s.ends_with(&suffix));
    let mut out = String::new();
    if let Some(full) = full
        && let Some(k) = open(repo, &full, KEY_READ)
    {
        let raw = string_value(k, "DisplayName");
        // SAFETY: a key we opened.
        unsafe { RegCloseKey(k) };
        out = resolve_resource(&raw, &full, pname);
    }
    // SAFETY: a key we opened.
    unsafe { RegCloseKey(repo) };
    out
}

fn string_value(k: HKEY, name: &str) -> String {
    let w = wide(name);
    let mut buf = [0u16; 512];
    let (mut ty, mut len) = (0u32, (buf.len() * 2) as u32);
    // SAFETY: buffer and its size in bytes.
    let st = unsafe { RegQueryValueExW(k, w.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len) };
    if st != 0 {
        return String::new();
    }
    let n = (len as usize / 2).min(buf.len());
    String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string()
}

/// "ms-resource:AppName" and friends point into the package's resources.
fn resolve_resource(raw: &str, full: &str, pname: &str) -> String {
    let Some(res) = raw.strip_prefix("ms-resource:") else { return raw.to_string() };
    let uri = if res.starts_with("//") {
        format!("ms-resource:{res}")
    } else if res.starts_with('/') {
        format!("ms-resource://{pname}{res}")
    } else if res.contains('/') {
        format!("ms-resource://{pname}/{res}")
    } else {
        format!("ms-resource://{pname}/Resources/{res}")
    };
    load_indirect(&format!("@{{{full}?{uri}}}")).unwrap_or_default()
}

fn load_indirect(s: &str) -> Option<String> {
    use windows_sys::Win32::UI::Shell::SHLoadIndirectString;
    let w = wide(s);
    let mut out = [0u16; 256];
    // SAFETY: NUL-terminated input, output buffer with its length in characters.
    let hr = unsafe { SHLoadIndirectString(w.as_ptr(), out.as_mut_ptr(), out.len() as u32, std::ptr::null_mut()) };
    if hr < 0 {
        return None;
    }
    let n = out.iter().position(|c| *c == 0).unwrap_or(out.len());
    Some(String::from_utf16_lossy(&out[..n]))
}

/// `FileVersionInfo.FileDescription`, else the file name without extension.
pub(crate) fn file_description(path: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let stem = || {
        std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    };
    let w = wide(path);
    // SAFETY: NUL-terminated path; the version block is read into our own buffer and queried
    // only within it.
    unsafe {
        let size = GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return stem();
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(w.as_ptr(), 0, size, block.as_mut_ptr() as *mut _) == 0 {
            return stem();
        }
        // The first language / code page pair, then the default English one.
        let mut pairs: Vec<(u16, u16)> = Vec::new();
        let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let tr = wide(r"\VarFileInfo\Translation");
        if VerQueryValueW(block.as_ptr() as *const _, tr.as_ptr(), &mut p, &mut len) != 0 && len >= 4 && !p.is_null() {
            let t = std::slice::from_raw_parts(p as *const u16, (len / 2) as usize);
            pairs.push((t[0], t[1]));
        }
        pairs.push((0x0409, 0x04b0));
        pairs.push((0x0409, 0x04e4));
        for (lang, cp) in pairs {
            let q = wide(&format!(r"\StringFileInfo\{lang:04x}{cp:04x}\FileDescription"));
            let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            if VerQueryValueW(block.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) != 0 && len > 1 && !p.is_null() {
                let s = std::slice::from_raw_parts(p as *const u16, len as usize);
                let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
                let d = String::from_utf16_lossy(&s[..n]);
                if !d.trim().is_empty() {
                    return d;
                }
            }
        }
        stem()
    }
}

/// A Win32 event closed when the last owner lets go of it.
pub(crate) struct OwnedEvent(pub(crate) HANDLE);

// SAFETY: an event handle; SetEvent / waits / CloseHandle may be called from any thread.
unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    /// An unnamed event (manual or auto reset), not signalled.
    pub(crate) fn new(manual: bool) -> Option<std::sync::Arc<OwnedEvent>> {
        // SAFETY: plain creation.
        let h = unsafe { CreateEventW(std::ptr::null(), manual as i32, 0, std::ptr::null()) };
        (h != 0).then(|| std::sync::Arc::new(OwnedEvent(h)))
    }

    pub(crate) fn set(&self) {
        // SAFETY: our event, open for as long as self lives.
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        // SAFETY: the last owner closes it.
        unsafe { CloseHandle(self.0) };
    }
}

/// Stops the watcher thread when dropped (the "camera and microphone" switch went off).
pub struct PrivacyWatch {
    stop: std::sync::Arc<OwnedEvent>,
}

impl Drop for PrivacyWatch {
    fn drop(&mut self) {
        self.stop.set();
    }
}

/// Starts the watcher. The current users are sent at once (an empty list included), then every
/// change. `None` when the thread could not be started.
pub fn spawn_privacy_watch(tx: EventSender) -> Option<PrivacyWatch> {
    let stop = OwnedEvent::new(true)?;
    let s = stop.clone();
    std::thread::Builder::new()
        .name("adacik-priv".into())
        .stack_size(256 * 1024)
        // The thread holds its own reference: the event stays open until it has seen it.
        .spawn(move || {
            let s = s;
            run(tx, s.0);
        })
        .ok()?;
    Some(PrivacyWatch { stop })
}

/// One watched key: the device's consent key and the event its change notification signals.
struct Watched {
    key: HKEY,
    ev: HANDLE,
}

impl Watched {
    /// `RegNotifyChangeKeyValue` fires once: armed at start and again after every change.
    fn arm(&self) {
        // SAFETY: our key and event; asynchronous, so it returns at once.
        unsafe { RegNotifyChangeKeyValue(self.key, 1, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, self.ev, 1) };
    }
}

fn run(tx: EventSender, stop: HANDLE) {
    let root = root_path();
    // [camera, microphone]; a missing key (no app ever asked for that device) stays None.
    let watched: Vec<Option<Watched>> = ["webcam", "microphone"]
        .iter()
        .map(|c| {
            let key = open(HKEY_CURRENT_USER, &format!("{root}\\{c}"), KEY_READ | KEY_NOTIFY)?;
            // SAFETY: an unnamed auto-reset event.
            let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            if ev == 0 {
                // SAFETY: a key we opened.
                unsafe { RegCloseKey(key) };
                return None;
            }
            let w = Watched { key, ev };
            w.arm();
            Some(w)
        })
        .collect();
    let mut names = HashMap::new();
    let read = |names: &mut HashMap<String, String>| {
        let mut lists = watched.iter().map(|w| w.as_ref().map(|w| in_use(w.key, names)).unwrap_or_default());
        (lists.next().unwrap_or_default(), lists.next().unwrap_or_default())
    };
    let mut last = read(&mut names);
    tx.send(Event::Privacy { cam: last.0.clone(), mic: last.1.clone() });
    let live: Vec<&Watched> = watched.iter().flatten().collect();
    if live.is_empty() {
        return;
    }
    let mut handles: Vec<HANDLE> = vec![stop];
    handles.extend(live.iter().map(|w| w.ev));
    loop {
        // SAFETY: valid handles: the stop event and our own events.
        let r = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
        let Some(i) = r.checked_sub(WAIT_OBJECT_0 + 1).map(|i| i as usize).filter(|i| *i < live.len()) else {
            // The stop event, or a failed wait.
            break;
        };
        std::thread::sleep(SETTLE);
        // Re-arm the key that woke us and any other that fired during the pause (the wait above
        // consumed only the first one's signal), then read both.
        for (j, w) in live.iter().enumerate() {
            // SAFETY: a zero-timeout check of our own event.
            if j == i || unsafe { WaitForSingleObject(w.ev, 0) } == WAIT_OBJECT_0 {
                w.arm();
            }
        }
        let now = read(&mut names);
        if now != last {
            tx.send(Event::Privacy { cam: now.0.clone(), mic: now.1.clone() });
            last = now;
        }
    }
    for w in watched.into_iter().flatten() {
        // SAFETY: the key and event we opened; closing the key cancels its notification.
        unsafe {
            RegCloseKey(w.key);
            CloseHandle(w.ev);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_names() {
        assert_eq!(family_fallback("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "WindowsCamera");
        assert_eq!(family_fallback("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"), "WhatsAppDesktop");
        assert_eq!(family_fallback("Claude_pzs8sxrjxfjjc"), "Claude_pzs8sxrjxfjjc");
    }
}
