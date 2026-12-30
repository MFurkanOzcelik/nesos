//! Downloads and Explorer copies in progress (helper.cs `WatchDownloads`, `Progress`,
//! `CopyPercent`).
//!
//! - Downloads: browsers write into a temporary file (`.crdownload`, `.part`, ...) in the
//!   Downloads folder and rename it at the end. `ReadDirectoryChangesW` (file names only) says
//!   when one appears, is renamed or deleted; no polling for that.
//! - Copies: Explorer's progress window (class `OperationStatusWindow`) has a taskbar button, so
//!   the shell hook (`RegisterShellHookWindow`) says when one is created, retitled ("45%
//!   complete") or destroyed.
//!
//! Required polling: how far a download has got. Its total is not known from outside the browser,
//! and the file's growing size has no dependable notification (NTFS updates the directory entry
//! lazily, `FILE_NOTIFY_CHANGE_SIZE` would flood or lag), so the sizes are read once a second
//! (helper.cs read them about once a second too) — only while a temporary download file or a copy
//! window exists. The same tick also re-reads the copy window's title in case a retitle was not
//! reported. With nothing in progress the thread sleeps in `MsgWaitForMultipleObjectsEx`.
//!
//! `ADACIK_DOWNLOADS` replaces the Downloads folder (trying it without a real download).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use adacik_core::activity::{self, Transfer, TransferDone};
use adacik_core::event::{Event, EventSender};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
    FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow, DispatchMessageW,
    EnumWindows, GetClassNameW, HSHELL_REDRAW, HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED,
    InternalGetWindowText, IsWindow, IsWindowVisible, KillTimer, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW,
    RegisterShellHookWindow, RegisterWindowMessageW, SetTimer, TranslateMessage, WM_QUIT, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::privacy::OwnedEvent;

/// helper.cs read sizes and the copy title about once a second.
const TICK_MS: u32 = 1000;
const TICK_ID: usize = 1;
const COPY_CLASS: &str = "OperationStatusWindow";
/// Explorer creates its progress window hidden and shows it a moment later; it also keeps an
/// old, hidden one around between copies. A followed window that has not shown up after this
/// many ticks is let go, so the tick does not run on for a window that never appears.
const HIDDEN_TICKS: u8 = 5;
/// A temporary file that was already there is shown once it grows: browsers leave some behind. One
/// that has not grown after this many ticks no longer keeps the tick running.
const FOUND_TICKS: u8 = 10;

struct Dl {
    prev: u64,
    rate: f64,
    at: Instant,
    seen: bool,
    /// Already there when we looked, not seen growing yet; and for how many ticks.
    found: Option<u8>,
}

struct State {
    tx: EventSender,
    hwnd: HWND,
    dir: String,
    shell_msg: u32,
    /// Temporary download files by full path (helper.cs `dls`).
    dls: HashMap<String, Dl>,
    /// The copy progress windows being followed (two copies can have one each), whether each has
    /// been seen on screen, and for how many ticks it has stayed hidden before that.
    copies: Vec<(HWND, bool, u8)>,
    ticking: bool,
    /// What was last sent, so unchanged ticks send nothing.
    last: Vec<Transfer>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state(f: impl FnOnce(&mut State)) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            f(st);
        }
    });
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: buffer with its length; a vanished window just yields 0.
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn title_of(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: InternalGetWindowText reads the stored title without sending the window a message
    // (a busy Explorer would block a WM_GETTEXT).
    let n = unsafe { InternalGetWindowText(h, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn file_size(path: &str) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

impl State {
    fn track(&mut self, path: String, found: bool) {
        self.dls.insert(path, Dl { prev: 0, rate: 0.0, at: Instant::now(), seen: false, found: found.then_some(0) });
    }

    /// One reading of everything in progress (helper.cs `Progress()`); sends it when it changed.
    fn sample(&mut self) {
        let now = Instant::now();
        let mut out = Vec::new();
        let mut gone = Vec::new();
        let mut paths: Vec<&String> = self.dls.keys().collect();
        paths.sort();
        let paths: Vec<String> = paths.into_iter().cloned().collect();
        for p in paths {
            let Some(size) = file_size(&p) else {
                gone.push(p);
                continue;
            };
            let d = self.dls.get_mut(&p).expect("listed above");
            if d.seen && size > d.prev {
                d.found = None;
            }
            if d.seen {
                d.rate = activity::next_rate(d.rate, d.prev, size, now.duration_since(d.at).as_secs_f64());
            }
            d.prev = size;
            d.at = now;
            d.seen = true;
            if let Some(n) = &mut d.found {
                *n = n.saturating_add(1);
                continue;
            }
            let file = p.rsplit('\\').next().unwrap_or(&p);
            out.push(Transfer::Download { name: activity::download_name(file), bytes: size, rate: d.rate.round() });
        }
        for p in gone {
            self.dls.remove(&p);
        }
        for (h, shown, hidden) in std::mem::take(&mut self.copies) {
            out.extend(self.copy_reading(h, shown, hidden).map(|pct| Transfer::Copy { pct }));
        }
        if out != self.last {
            self.tx.send(Event::Transfers(out.clone()));
            self.last = out;
        }
        self.sync_timer();
    }

    /// A followed copy window's percentage; it stays followed, or is noticed to have gone away
    /// (copy finished).
    fn copy_reading(&mut self, h: HWND, shown: bool, hidden: u8) -> Option<u8> {
        // SAFETY: plain queries on a handle that may have gone.
        let alive = unsafe { IsWindow(h) } != 0;
        let visible = alive && unsafe { IsWindowVisible(h) } != 0;
        if visible {
            self.copies.push((h, true, 0));
            return Some(activity::copy_pct(&title_of(h)));
        }
        if alive && !shown {
            if hidden < HIDDEN_TICKS {
                self.copies.push((h, false, hidden + 1));
            }
            return None;
        }
        // helper.cs: a copy that was on screen and no longer is has finished.
        if shown {
            self.tx.send(Event::TransferDone(TransferDone::Copy));
        }
        None
    }

    /// The 1 s tick runs only while something is in progress.
    fn sync_timer(&mut self) {
        let want = self.dls.values().any(|d| d.found.is_none_or(|n| n < FOUND_TICKS)) || !self.copies.is_empty();
        if want == self.ticking {
            return;
        }
        self.ticking = want;
        // SAFETY: a timer on our own window.
        unsafe {
            if want {
                SetTimer(self.hwnd, TICK_ID, TICK_MS, None);
            } else {
                KillTimer(self.hwnd, TICK_ID);
            }
        }
    }

    /// `FileSystemWatcher` events: created / renamed / deleted in the Downloads folder.
    fn on_dir_change(&mut self, buf: &[u8]) {
        let mut changed = false;
        let mut old_name: Option<String> = None;
        let mut off = 0usize;
        while off + 12 <= buf.len() {
            let rd = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
            let (next, action, len) = (rd(off) as usize, rd(off + 4), rd(off + 8) as usize);
            let name_end = (off + 12 + len).min(buf.len());
            let units: Vec<u16> = buf[off + 12..name_end].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let name = String::from_utf16_lossy(&units);
            // Only the folder itself (helper.cs IncludeSubdirectories = false).
            if !name.contains('\\') {
                let full = format!("{}\\{name}", self.dir);
                match action {
                    FILE_ACTION_ADDED if activity::is_tmp_download(&name) => {
                        self.track(full, false);
                        changed = true;
                    }
                    FILE_ACTION_REMOVED => {
                        // cancelled
                        changed |= self.dls.remove(&full).is_some();
                    }
                    FILE_ACTION_RENAMED_OLD_NAME => old_name = Some(full),
                    FILE_ACTION_RENAMED_NEW_NAME => {
                        let was = old_name.take().is_some_and(|o| self.dls.remove(&o).is_some());
                        if activity::is_tmp_download(&name) {
                            self.track(full.clone(), false);
                        } else if was {
                            // temporary file -> final name: finished
                            let size = file_size(&full).unwrap_or(0);
                            self.tx.send(Event::TransferDone(TransferDone::Download { name, path: full, size }));
                        }
                        changed = true;
                    }
                    _ => {}
                }
            }
            if next == 0 {
                break;
            }
            off += next;
        }
        if changed {
            self.sample();
        }
    }

    /// The listing overflowed (very many changes at once): start again from what is there.
    fn rescan(&mut self) {
        self.dls.retain(|p, _| std::path::Path::new(p).exists());
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let full = format!("{}\\{name}", self.dir);
                if activity::is_tmp_download(&name) && !self.dls.contains_key(&full) {
                    self.track(full, true);
                }
            }
        }
        self.sample();
    }

    fn on_shell(&mut self, code: u32, h: HWND) {
        match code {
            HSHELL_WINDOWCREATED if !self.copies.iter().any(|c| c.0 == h) && class_of(h) == COPY_CLASS => {
                self.copies.push((h, false, 0));
                self.sample();
            }
            HSHELL_REDRAW | HSHELL_WINDOWDESTROYED if self.copies.iter().any(|c| c.0 == h) => self.sample(),
            _ => {}
        }
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wp == TICK_ID {
        with_state(|s| s.sample());
        return 0;
    }
    let mut handled = false;
    with_state(|s| {
        if s.shell_msg != 0 && msg == s.shell_msg {
            // The low word is the code; HSHELL_RUDEAPPACTIVATED sets a high bit we do not use.
            s.on_shell((wp as u32) & 0x7fff, lp as HWND);
            handled = true;
        }
    });
    if handled {
        return 0;
    }
    // SAFETY: default handling for our own window.
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Stops the watcher thread when dropped (the "progress" switch went off).
pub struct TransferWatch {
    stop: Arc<OwnedEvent>,
}

impl Drop for TransferWatch {
    fn drop(&mut self) {
        self.stop.set();
    }
}

/// Starts the watcher for `downloads` (the Downloads folder; `ADACIK_DOWNLOADS` overrides it).
pub fn spawn_transfer_watch(tx: EventSender) -> Option<TransferWatch> {
    let stop = OwnedEvent::new(true)?;
    let s = stop.clone();
    std::thread::Builder::new()
        .name("adacik-xfer".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let s = s;
            run(tx, s.0);
        })
        .ok()?;
    Some(TransferWatch { stop })
}

fn downloads_dir() -> String {
    std::env::var("ADACIK_DOWNLOADS")
        .unwrap_or_else(|_| crate::shell::resolve("%downloads%"))
        .trim_end_matches('\\')
        .to_string()
}

/// Watches one directory with overlapped `ReadDirectoryChangesW`.
struct DirWatch {
    h: HANDLE,
    ov: Box<OVERLAPPED>,
    buf: Box<[u8; 8192]>,
    ev: HANDLE,
}

impl DirWatch {
    fn open(dir: &str) -> Option<DirWatch> {
        let w = wide(dir);
        // SAFETY: NUL-terminated path; a directory handle for change notifications.
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                0,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: an unnamed manual-reset event for the OVERLAPPED.
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev == 0 {
            // SAFETY: the handle we just opened.
            unsafe { CloseHandle(h) };
            return None;
        }
        // SAFETY: OVERLAPPED is plain data.
        let mut ov: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
        ov.hEvent = ev;
        let mut d = DirWatch { h, ov, buf: Box::new([0u8; 8192]), ev };
        if !d.arm() {
            return None;
        }
        Some(d)
    }

    fn arm(&mut self) -> bool {
        let ev = self.ev;
        // SAFETY: plain data reset; the event stays.
        *self.ov = unsafe { std::mem::zeroed() };
        self.ov.hEvent = ev;
        // SAFETY: the buffer and OVERLAPPED are boxed (stable addresses) and outlive the
        // operation: it is cancelled and waited for in Drop.
        unsafe {
            ReadDirectoryChangesW(
                self.h,
                self.buf.as_mut_ptr() as *mut _,
                self.buf.len() as u32,
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME,
                std::ptr::null_mut(),
                &mut *self.ov,
                None,
            ) != 0
        }
    }

    /// The finished read: `Some(bytes)` (0 = the buffer overflowed), `None` on failure.
    fn take(&mut self) -> Option<usize> {
        let mut n = 0u32;
        // SAFETY: our handle and OVERLAPPED; the operation has completed (its event is set).
        if unsafe { GetOverlappedResult(self.h, &*self.ov, &mut n, 0) } == 0 {
            // SAFETY: plain query.
            let _ = unsafe { GetLastError() };
            return None;
        }
        Some(n as usize)
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        // SAFETY: cancel our own pending read and wait for it to let go of the buffer.
        unsafe {
            CancelIoEx(self.h, &*self.ov);
            let mut n = 0u32;
            GetOverlappedResult(self.h, &*self.ov, &mut n, 1);
            CloseHandle(self.h);
            CloseHandle(self.ev);
        }
    }
}

fn run(tx: EventSender, stop: HANDLE) {
    let class = wide("AdacikTransferWatch");
    // SAFETY: standard window class / window creation on this thread; the class name outlives
    // the calls.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // Never shown; top level, since the shell hook is for top-level windows.
        CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 0, 0, 0, 0, hinst, std::ptr::null())
    };
    if hwnd == 0 {
        return;
    }
    let dir = downloads_dir();
    let mut dw = DirWatch::open(&dir);
    let shell_name = wide("SHELLHOOK");
    // SAFETY: plain registrations for our window.
    let shell_msg = unsafe {
        if RegisterShellHookWindow(hwnd) != 0 { RegisterWindowMessageW(shell_name.as_ptr()) } else { 0 }
    };
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            tx: tx.clone(),
            hwnd,
            dir: dir.clone(),
            shell_msg,
            dls: HashMap::new(),
            copies: Vec::new(),
            ticking: false,
            last: Vec::new(),
        })
    });
    // Before anything found below, which it would wipe.
    tx.send(Event::Transfers(Vec::new()));
    // Downloads already under way and a copy window already open when we start.
    with_state(|s| {
        if dw.is_some() {
            s.rescan();
        }
    });
    // Only one that is on screen: Explorer keeps a hidden one around between copies.
    unsafe extern "system" fn find_copy(h: HWND, out: LPARAM) -> i32 {
        // SAFETY: plain query on a window handed to us by EnumWindows.
        if class_of(h) == COPY_CLASS && unsafe { IsWindowVisible(h) } != 0 {
            // SAFETY: `out` points at the caller's list.
            unsafe { (*(out as *mut Vec<(HWND, bool, u8)>)).push((h, false, 0)) };
        }
        1
    }
    let mut found: Vec<(HWND, bool, u8)> = Vec::new();
    // SAFETY: the callback writes into `found`, which outlives the call.
    unsafe { EnumWindows(Some(find_copy), &raw mut found as LPARAM) };
    if !found.is_empty() {
        with_state(|s| {
            s.copies = found;
            s.sample();
        });
    }

    loop {
        let mut handles = vec![stop];
        if let Some(d) = &dw {
            handles.push(d.ev);
        }
        // SAFETY: valid handles; wakes for them or for any message of this thread.
        let r = unsafe {
            MsgWaitForMultipleObjectsEx(handles.len() as u32, handles.as_ptr(), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if r == WAIT_OBJECT_0 {
            break;
        }
        if r == WAIT_OBJECT_0 + 1 {
            let res = dw.as_mut().and_then(|d| {
                let n = d.take();
                let copy = n.map(|n| d.buf[..n.min(d.buf.len())].to_vec());
                (d.arm(), n, copy).into()
            });
            match res {
                Some((true, Some(0), _)) => with_state(|s| s.rescan()),
                Some((true, Some(_), Some(buf))) => with_state(|s| s.on_dir_change(&buf)),
                Some((true, _, _)) => {}
                // The folder went away (renamed / deleted) or the read failed: downloads are no
                // longer followed; copies still are.
                _ => dw = None,
            }
            continue;
        }
        // Messages: the shell hook, the tick.
        // SAFETY: standard message pump for this thread.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    drop(dw);
    STATE.with(|s| *s.borrow_mut() = None);
    // SAFETY: our window; leaving the hook list before it goes.
    unsafe {
        DeregisterShellHookWindow(hwnd);
        DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adacik_core::event::EventReceiver;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, SetWindowTextW, ShowWindow};

    fn state(dir: &std::path::Path) -> (State, EventReceiver) {
        let (tx, rx) = adacik_core::event::channel();
        let dir = dir.to_string_lossy().into_owned();
        (State { tx, hwnd: 0, dir, shell_msg: 0, dls: HashMap::new(), copies: Vec::new(), ticking: false, last: Vec::new() }, rx)
    }

    /// A stand-in for Explorer's progress window, far off the screen.
    fn copy_window(title: &str) -> HWND {
        let class = wide(COPY_CLASS);
        // SAFETY: standard window class / window creation on this thread.
        unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(DefWindowProcW);
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let t = wide(title);
            let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), t.as_ptr(), WS_POPUP, -9000, -9000, 1, 1, 0, 0, 0, std::ptr::null());
            ShowWindow(h, SW_SHOWNOACTIVATE);
            h
        }
    }

    #[test]
    fn two_copies_at_once() {
        let (mut s, rx) = state(&std::env::temp_dir());
        let (a, b) = (copy_window("%45 tamamlandı"), copy_window("%10 tamamlandı"));
        s.on_shell(HSHELL_WINDOWCREATED, a);
        s.on_shell(HSHELL_WINDOWCREATED, b);
        assert_eq!(s.last, [Transfer::Copy { pct: 45 }, Transfer::Copy { pct: 10 }]);
        // SAFETY: our own windows.
        unsafe { DestroyWindow(a) };
        s.on_shell(HSHELL_WINDOWDESTROYED, a);
        assert_eq!(s.last, [Transfer::Copy { pct: 10 }]);
        // SAFETY: as above.
        unsafe { SetWindowTextW(b, wide("%60 tamamlandı").as_ptr()) };
        s.on_shell(HSHELL_REDRAW, b);
        assert_eq!(s.last, [Transfer::Copy { pct: 60 }]);
        // SAFETY: as above.
        unsafe { DestroyWindow(b) };
        s.on_shell(HSHELL_WINDOWDESTROYED, b);
        assert!(s.last.is_empty() && s.copies.is_empty());
        let mut done = 0;
        rx.drain(|e| done += matches!(e, Event::TransferDone(TransferDone::Copy)) as u32);
        assert_eq!(done, 2);
    }

    #[test]
    fn a_leftover_is_not_a_download_until_it_grows() {
        let dir = std::env::temp_dir().join(format!("adacik-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (live, old) = (dir.join("a.zip.crdownload"), dir.join("eski.crdownload"));
        std::fs::write(&live, [0; 10]).unwrap();
        std::fs::write(&old, [0; 10]).unwrap();
        let (mut s, _rx) = state(&dir);
        s.rescan();
        assert!(s.last.is_empty() && s.ticking);
        std::fs::write(&live, [0; 30]).unwrap();
        s.sample();
        assert!(matches!(&s.last[..], [Transfer::Download { bytes: 30, .. }]), "{:?}", s.last);
        // the download ends; the leftover alone must not keep the thread awake
        std::fs::remove_file(&live).unwrap();
        for _ in 0..FOUND_TICKS {
            s.sample();
        }
        assert!(s.last.is_empty() && !s.ticking);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
