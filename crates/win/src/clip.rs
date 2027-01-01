//! Clipboard history source: reads the clipboard when Windows says it changed.
//!
//! A message-only window registered with `AddClipboardFormatListener` gets `WM_CLIPBOARDUPDATE`
//! for every change, so the thread sleeps in `GetMessageW` until something is copied (Electron
//! asked the helper for the sequence number and also polled the text every 1.5 s). The same
//! thread answers the UI's requests (copy an image back, thumbnails for the page), posted to it
//! as `WM_APP` after a channel send, so all WinRT imaging work happens here and not on the UI
//! thread.
//!
//! Kept from the reference:
//! - The writer's process is looked up right when the change arrives: the Snipping Tool gives up
//!   the clipboard's ownership within a few hundred ms (and writes the image once more without
//!   an owner), so asking later would miss it. Its image counts as a screenshot for 3 s.
//! - Text wins over an image; a blank text is ignored (no fallback to the image).
//! - Texts over [`adacik_core::clips::TEXT_MAX`] are dropped (checked in `clips::add`).
//!
//! Not in the reference: content a password manager marks as private
//! (`ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore`, or
//! `CanIncludeInClipboardHistory` = 0, the formats Windows' own clipboard history honours) is
//! never read.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use adacik_core::clips::{self, Copied};
use adacik_core::event::{Event, EventSender, Pixels};
use adacik_core::notif;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, MSG,
    PostMessageW, RegisterClassW, WM_APP, WNDCLASSW,
};

const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const WM_REQUEST: u32 = WM_APP + 1;
const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;

/// main.js `shotUntil`: an image within this long of the Snipping Tool writing is a screenshot.
const SHOT_WINDOW: Duration = Duration::from_secs(3);
/// Another program may hold the clipboard open for a moment right after it changed it (it is
/// still writing formats). A few short retries instead of giving up on that copy; only right
/// after a change, never as a loop.
const OPEN_TRIES: u32 = 5;
const OPEN_RETRY: Duration = Duration::from_millis(30);
/// Pictures larger than this many pixels stay out (a 64 MP RGBA copy is 256 MB on its own).
const MAX_PIXELS: u64 = 64_000_000;

type Done = Box<dyn FnOnce(bool) + Send>;

enum Req {
    /// Put `<dir>/<hash>.png` on the clipboard (PNG and DIB), then call back with the outcome.
    CopyImage { hash: String, done: Done },
    /// Put a picture the island drew on the clipboard, then call back with the outcome.
    CopyPicture { rgba: Vec<u8>, w: u32, h: u32, done: Done },
    /// Thumbnails for the page: stored ones from the state file, the image file otherwise.
    Thumbs(Vec<String>),
    /// One picture at the size the page shows it large.
    Picture(String),
    /// A copied screenshot goes to the island: find its file, answered with [`Event::Shot`].
    Shot(String),
}

/// Sends requests to the clipboard thread.
#[derive(Clone)]
pub struct ClipControl {
    tx: Sender<Req>,
    hwnd: HWND,
}

impl ClipControl {
    /// Queues a request and wakes the thread; gives the request back when the thread is gone.
    fn post(&self, r: Req) -> Result<(), Req> {
        self.tx.send(r).map_err(|e| e.0)?;
        // SAFETY: posting to the thread's own window, which lives as long as the process. A
        // failed post (queue full) leaves the request for the next wake-up.
        unsafe { PostMessageW(self.hwnd, WM_REQUEST, 0, 0) };
        Ok(())
    }

    /// `clips:copy` for an image: `done(false)` when it could not be put on the clipboard.
    /// `done` runs on the clipboard thread.
    pub fn copy_image(&self, hash: &str, done: impl FnOnce(bool) + Send + 'static) {
        if let Err(Req::CopyImage { done, .. }) = self.post(Req::CopyImage { hash: hash.to_string(), done: Box::new(done) }) {
            done(false);
        }
    }

    /// `clip:png`: puts straight RGBA pixels on the clipboard. `done` runs on the clipboard thread.
    pub fn copy_picture(&self, rgba: Vec<u8>, w: u32, h: u32, done: impl FnOnce(bool) + Send + 'static) {
        if let Err(Req::CopyPicture { done, .. }) = self.post(Req::CopyPicture { rgba, w, h, done: Box::new(done) }) {
            done(false);
        }
    }

    /// main.js `onScreenshot` for the copied picture `hash` (one the watcher reported with
    /// `shot`): answered with [`Event::Shot`] once its file is known.
    pub fn shot(&self, hash: &str) {
        // Err only when the thread is gone; the island then shows nothing.
        let _ = self.post(Req::Shot(hash.to_string()));
    }

    /// Thumbnails for these image hashes, answered with [`Event::ClipThumbs`].
    pub fn thumbs(&self, hashes: Vec<String>) {
        // Err only when the thread is gone; the page then shows no thumbnails.
        let _ = self.post(Req::Thumbs(hashes));
    }

    /// The picture `hash` for the page's large view, answered with [`Event::ClipPicture`].
    pub fn picture(&self, hash: &str) {
        // Err only when the thread is gone; the thumbnail stays then.
        let _ = self.post(Req::Picture(hash.to_string()));
    }
}

struct Watch {
    tx: EventSender,
    rx: Receiver<Req>,
    dir: PathBuf,
    state: Option<PathBuf>,
    hwnd: HWND,
    last_seq: u32,
    shot_until: Option<Instant>,
    last_shot: String,
    winrt: bool,
    png: u32,
    private: [u32; 2],
    can_history: u32,
    /// `ADACIK_TEST_SNIP`: every copied picture counts as a Snipping Tool screenshot (trial runs
    /// of the screenshot island without writing into the user's Screenshots folder).
    test_snip: bool,
}

thread_local! {
    static WATCH: std::cell::RefCell<Option<Watch>> = const { std::cell::RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Starts the clipboard thread. `dir` is the `clips` folder next to the state file (image
/// files), `state` the state file (stored thumbnails). Lives as long as the process.
pub fn spawn_clip_watch(tx: EventSender, dir: PathBuf, state: Option<PathBuf>) -> std::io::Result<ClipControl> {
    let (rtx, rrx) = mpsc::channel();
    let (htx, hrx) = mpsc::channel();
    std::thread::Builder::new()
        .name("adacik-clip".into())
        // Room for WinRT calls; pixel buffers live on the heap.
        .stack_size(512 * 1024)
        .spawn(move || run(tx, rrx, dir, state, htx))?;
    let hwnd = hrx.recv().map_err(|_| std::io::Error::other("clipboard thread ended"))?;
    if hwnd == 0 {
        return Err(std::io::Error::other("clipboard listener not registered"));
    }
    Ok(ClipControl { tx: rtx, hwnd })
}

fn run(tx: EventSender, rx: Receiver<Req>, dir: PathBuf, state: Option<PathBuf>, hwnd_tx: Sender<HWND>) {
    let class = wide("AdacikClipWatch");
    // SAFETY: standard window class / message-only window creation on this thread; the strings
    // outlive the calls and the class stays registered for the process lifetime.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(proc_);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let h = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, 0, hinst, std::ptr::null());
        if h != 0 && AddClipboardFormatListener(h) == 0 { 0 } else { h }
    };
    // Err only when spawn_clip_watch stopped waiting, which it does not.
    let _ = hwnd_tx.send(hwnd);
    if hwnd == 0 {
        return;
    }
    // SAFETY: registering format names (returns existing ids for known names).
    let fmt = |n: &str| unsafe { RegisterClipboardFormatW(wide(n).as_ptr()) };
    WATCH.with(|w| {
        *w.borrow_mut() = Some(Watch {
            tx,
            rx,
            dir,
            state,
            hwnd,
            // SAFETY: plain query. What is on the clipboard at start is not news.
            last_seq: unsafe { GetClipboardSequenceNumber() },
            shot_until: None,
            last_shot: String::new(),
            winrt: false,
            png: fmt("PNG"),
            private: [fmt("ExcludeClipboardContentFromMonitorProcessing"), fmt("Clipboard Viewer Ignore")],
            can_history: fmt("CanIncludeInClipboardHistory"),
            test_snip: std::env::var_os("ADACIK_TEST_SNIP").is_some(),
        })
    });
    // SAFETY: standard message loop for this thread's window.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_CLIPBOARDUPDATE => {
            WATCH.with(|w| {
                if let Some(w) = w.borrow_mut().as_mut() {
                    w.changed();
                }
            });
            return 0;
        }
        WM_REQUEST => {
            WATCH.with(|w| {
                if let Some(w) = w.borrow_mut().as_mut() {
                    while let Ok(r) = w.rx.try_recv() {
                        w.request(r);
                    }
                }
            });
            return 0;
        }
        _ => {}
    }
    // SAFETY: default handling for a window we own.
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// What was read while the clipboard was open (copied out, so it is closed again quickly).
enum Raw {
    Text(String),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

/// The clipboard, opened for this window; closed when dropped.
struct Open;

impl Open {
    fn new(hwnd: HWND) -> Option<Open> {
        for i in 0..OPEN_TRIES {
            // SAFETY: plain call; balanced by CloseClipboard in Drop.
            if unsafe { OpenClipboard(hwnd) } != 0 {
                return Some(Open);
            }
            if i + 1 < OPEN_TRIES {
                std::thread::sleep(OPEN_RETRY);
            }
        }
        None
    }

    fn bytes(&self, fmt: u32) -> Option<Vec<u8>> {
        self.first_bytes(fmt, usize::MAX)
    }

    /// At most the first `max` bytes: a big picture's header, without copying the picture.
    fn first_bytes(&self, fmt: u32, max: usize) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open; the block is only read within its size and unlocked.
        unsafe {
            let h = GetClipboardData(fmt);
            if h == 0 {
                return None;
            }
            let p = GlobalLock(h as _) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p, GlobalSize(h as _).min(max)).to_vec();
            GlobalUnlock(h as _);
            Some(v)
        }
    }

    fn text(&self) -> Option<String> {
        let b = self.bytes(CF_UNICODETEXT)?;
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let len = u.iter().position(|&c| c == 0).unwrap_or(u.len());
        Some(String::from_utf16_lossy(&u[..len]))
    }

    /// Hands `data` to the clipboard as `fmt`.
    fn put(&self, fmt: u32, data: &[u8]) -> bool {
        // SAFETY: the clipboard is open and emptied by us; the block goes to the clipboard on
        // success and is freed by us otherwise; the copy stays within its size.
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            if mem.is_null() {
                return false;
            }
            let p = GlobalLock(mem) as *mut u8;
            if p.is_null() {
                GlobalFree(mem);
                return false;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(mem);
            if SetClipboardData(fmt, mem as _) == 0 {
                GlobalFree(mem);
                return false;
            }
            true
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: we opened it.
        unsafe { CloseClipboard() };
    }
}

/// File name (without extension) of the program that owns the clipboard now, "" if none.
fn owner_name() -> String {
    // SAFETY: plain queries.
    unsafe {
        let h = GetClipboardOwner();
        if h == 0 {
            return String::new();
        }
        let mut pid = 0u32;
        if GetWindowThreadProcessId(h, &mut pid) == 0 || pid == 0 {
            return String::new();
        }
        let Some(path) = process_path(pid) else { return String::new() };
        let file = path.rsplit('\\').next().unwrap_or("");
        file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
    }
}

/// Full path of a running program; `None` when Windows does not tell.
pub fn process_path(pid: u32) -> Option<String> {
    // SAFETY: plain queries into our own buffer; the process handle is closed here.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p == 0 {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut n) != 0;
        CloseHandle(p);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// main.js: `/^(SnippingTool|ScreenClippingHost|ScreenSketch)$/i`.
fn is_snipping(name: &str) -> bool {
    ["snippingtool", "screenclippinghost", "screensketch"].contains(&name.to_ascii_lowercase().as_str())
}

/// The Smooth shell: picking an entry of its clipboard list puts it on the clipboard and pastes it.
fn is_smooth(name: &str) -> bool {
    name.eq_ignore_ascii_case("smooth")
}

/// How many pixels a CF_DIB block has, from its header.
fn dib_pixels(dib: &[u8]) -> Option<u64> {
    let side = |o: usize| dib.get(o..o + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]).unsigned_abs() as u64);
    Some(side(4)? * side(8)?)
}

/// A CF_DIB block as a BMP file, so Windows' BMP codec decodes any of its pixel formats.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |o: usize| dib.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let hdr = u32_at(0)? as usize;
    if hdr < 40 || dib.len() < hdr {
        return None;
    }
    let bits = u16::from_le_bytes([dib[14], dib[15]]) as usize;
    let compression = u32_at(16)?;
    let used = u32_at(32)? as usize;
    let masks = match (compression, hdr) {
        (3, 40) => 12, // BI_BITFIELDS after a plain BITMAPINFOHEADER
        (6, 40) => 16, // BI_ALPHABITFIELDS
        _ => 0,
    };
    let palette = if bits <= 8 { if used > 0 { used } else { 1 << bits } } else { used } * 4;
    let off = 14 + hdr + masks + palette;
    let size = 14 + dib.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(off as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

/// A 32-bit bottom-up CF_DIB of straight RGBA (what apps that only read DIB get).
pub(crate) fn rgba_to_dib(px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + px.len());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(px.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    let row = w as usize * 4;
    for y in (0..h as usize).rev() {
        for p in px[y * row..(y + 1) * row].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    out
}

/// Programs that take the DIB ignore its alpha; a code on a transparent ground would reach them
/// on black.
fn on_white(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
}

impl Watch {
    fn winrt(&mut self) {
        if !self.winrt {
            // SAFETY: once on this thread, before the first WinRT call. Already initialised
            // (S_FALSE / RPC_E_CHANGED_MODE) is fine too: the calls below work either way.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            self.winrt = true;
        }
    }

    fn file(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("{hash}.png"))
    }

    fn changed(&mut self) {
        // SAFETY: plain query.
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq == self.last_seq {
            return;
        }
        self.last_seq = seq;
        let owner = owner_name();
        if self.test_snip || is_snipping(&owner) {
            self.shot_until = Some(Instant::now() + SHOT_WINDOW);
        }
        let by_smooth = is_smooth(&owner);
        let Some(raw) = self.read() else { return };
        match raw {
            Raw::Text(t) => {
                if !t.trim().is_empty() {
                    self.tx.send(Event::Clip { copied: Copied::Text(t), by_smooth });
                }
            }
            Raw::Png(b) => self.image(Some(b), None, by_smooth),
            Raw::Dib(b) => self.image(None, dib_to_bmp(&b), by_smooth),
        }
    }

    fn read(&self) -> Option<Raw> {
        let avail = |f: u32| f != 0 && unsafe { IsClipboardFormatAvailable(f) } != 0;
        // Marked private by the program that copied it: not even opened.
        if self.private.iter().any(|&f| avail(f)) {
            return None;
        }
        let open = Open::new(self.hwnd)?;
        if avail(self.can_history)
            && let Some(b) = open.bytes(self.can_history)
            && b.len() >= 4
            && u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == 0
        {
            return None;
        }
        if avail(CF_UNICODETEXT) {
            return open.text().map(Raw::Text);
        }
        if avail(self.png)
            && let Some(b) = open.bytes(self.png)
        {
            return Some(Raw::Png(b));
        }
        if avail(CF_DIB) {
            if dib_pixels(&open.first_bytes(CF_DIB, 16)?)? > MAX_PIXELS {
                return None;
            }
            return open.bytes(CF_DIB).map(Raw::Dib);
        }
        None
    }

    /// A copied picture: stored as `<hash>.png` (the program's own PNG when it gave one), then
    /// reported with its thumbnail.
    fn image(&mut self, png: Option<Vec<u8>>, bmp: Option<Vec<u8>>, by_smooth: bool) {
        self.winrt();
        let Some((px, w, h)) = png.as_deref().or(bmp.as_deref()).and_then(|b| crate::img::decode_bytes(b, crate::img::Scale::FullUpTo(MAX_PIXELS)))
        else {
            return;
        };
        let hash = clips::image_hash(w, h, &px);
        let f = self.file(&hash);
        if !f.exists() {
            let data = match png {
                Some(b) => Some(b),
                None => crate::img::encode_png(&px, w, h),
            };
            let Some(data) = data else { return };
            if std::fs::create_dir_all(&self.dir).is_err() || std::fs::write(&f, data).is_err() {
                return;
            }
        }
        let (tw, th) = clips::thumb_size(w, h);
        let small = clips::downscale(&px, w, h, tw, th);
        drop(px);
        let thumb = crate::img::encode_png(&small, tw, th)
            .map(|b| format!("data:image/png;base64,{}", notif::base64_encode(&b)))
            .unwrap_or_default();
        let shot = self.shot_until.is_some_and(|t| Instant::now() < t) && hash != self.last_shot;
        if shot {
            self.shot_until = None;
            self.last_shot = hash.clone();
        }
        self.tx.send(Event::Clip { copied: Copied::Image { hash, w, h, thumb, shot }, by_smooth });
    }

    fn request(&mut self, r: Req) {
        match r {
            Req::CopyImage { hash, done } => {
                let ok = self.copy_image(&hash);
                done(ok);
            }
            Req::CopyPicture { mut rgba, w, h, done } => {
                self.winrt();
                let ok = crate::img::encode_png(&rgba, w, h).is_some_and(|png| {
                    on_white(&mut rgba);
                    put_image(self.hwnd, &png, &rgba_to_dib(&rgba, w, h))
                });
                done(ok);
            }
            Req::Shot(hash) => {
                let png = self.file(&hash);
                let shots = self.state.as_deref().and_then(Path::parent).map(|d| d.join("shots"));
                crate::shot::spawn_find(png, shots, self.tx.clone());
            }
            Req::Thumbs(hashes) => {
                self.winrt();
                let out = thumbs(self.state.as_deref(), &hashes, |h| self.file(h));
                self.tx.send(Event::ClipThumbs(out));
            }
            Req::Picture(hash) => {
                /// The view is 300 px wide; this is enough for it on a screen at 200 %.
                const SIDE: u32 = 600;
                self.winrt();
                let Ok(png) = std::fs::read(self.file(&hash)) else { return };
                if let Some((rgba, w, h)) = crate::img::decode_bytes(&png, crate::img::Scale::Max(SIDE)) {
                    self.tx.send(Event::ClipPicture(hash, Pixels { w, h, rgba }));
                }
            }
        }
    }

    /// main.js `clips:copy` for an image: PNG for programs that read it, DIB for the rest.
    fn copy_image(&mut self, hash: &str) -> bool {
        self.winrt();
        let Ok(png) = std::fs::read(self.file(hash)) else { return false };
        let Some((px, w, h)) = crate::img::decode_bytes(&png, crate::img::Scale::Full) else { return false };
        let dib = rgba_to_dib(&px, w, h);
        drop(px);
        let Some(open) = Open::new(self.hwnd) else { return false };
        // SAFETY: the clipboard is open for our window.
        unsafe { EmptyClipboard() };
        let a = open.put(self.png, &png);
        let b = open.put(CF_DIB, &dib);
        a || b
    }
}

/// Puts a picture on the clipboard as PNG and DIB, `owner` naming the writer. False when the
/// clipboard stayed busy or neither format could be set.
pub(crate) fn put_image(owner: HWND, png: &[u8], dib: &[u8]) -> bool {
    // SAFETY: registering a format name (returns the existing id).
    let png_fmt = unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) };
    let Some(open) = Open::new(owner) else { return false };
    // SAFETY: the clipboard is open for `owner`.
    unsafe { EmptyClipboard() };
    let a = png_fmt != 0 && open.put(png_fmt, png);
    let b = open.put(CF_DIB, dib);
    a || b
}

/// Stored thumbnails (decoded), or ones made from the image file when the list has none yet.
fn thumbs(state: Option<&Path>, hashes: &[String], file: impl Fn(&str) -> PathBuf) -> Vec<(String, Pixels)> {
    let stored = state.map(|p| clips::read_thumbs(p, hashes)).unwrap_or_default();
    hashes
        .iter()
        .filter_map(|h| {
            let from_list = stored
                .iter()
                .find(|(k, _)| k == h)
                .and_then(|(_, b64)| notif::base64_decode(b64))
                .and_then(|png| crate::img::decode_bytes(&png, crate::img::Scale::Max(clips::THUMB_W)));
            let (rgba, w, h2) = match from_list {
                Some(x) => x,
                None => {
                    let b = std::fs::read(file(h)).ok()?;
                    crate::img::decode_bytes(&b, crate::img::Scale::Max(clips::THUMB_W))?
                }
            };
            Some((h.clone(), Pixels { w, h: h2, rgba }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snipping_tool_names() {
        assert!(is_snipping("SnippingTool"));
        assert!(is_snipping("screenclippinghost"));
        assert!(!is_snipping("chrome"));
        assert!(is_smooth("Smooth") && !is_smooth("SmoothScroll"));
    }

    #[test]
    fn oversized_pictures_are_not_decoded() {
        let px = vec![200u8; 3 * 2 * 4];
        assert_eq!(dib_pixels(&rgba_to_dib(&px, 3, 2)), Some(6));
        // height is negative in a top-down DIB
        let mut dib = rgba_to_dib(&px, 3, 2);
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        assert_eq!(dib_pixels(&dib), Some(6));
        assert_eq!(dib_pixels(&dib[..8]), None);
        crate::ocr::winrt();
        let png = crate::img::encode_png(&px, 3, 2).unwrap();
        assert!(crate::img::decode_bytes(&png, crate::img::Scale::FullUpTo(5)).is_none());
        assert_eq!(crate::img::decode_bytes(&png, crate::img::Scale::FullUpTo(6)).unwrap().1, 3);
    }

    #[test]
    fn transparent_becomes_white() {
        let mut px = [0, 0, 0, 0, 10, 20, 30, 255, 0, 0, 0, 128];
        on_white(&mut px);
        assert_eq!(px, [255, 255, 255, 255, 10, 20, 30, 255, 127, 127, 127, 255]);
    }

    /// Writes to the clipboard, so it only runs where the process has one of its own (started in
    /// another window station, with `ADACIK_TEST_OWN_CLIPBOARD` set).
    #[test]
    #[ignore = "replaces the clipboard"]
    fn picture_reaches_the_clipboard() {
        assert!(std::env::var_os("ADACIK_TEST_OWN_CLIPBOARD").is_some());
        let (tx, _rx) = adacik_core::event::channel();
        let ctl = spawn_clip_watch(tx, std::env::temp_dir(), None).unwrap();
        let (done, wait) = mpsc::channel();
        ctl.copy_picture(vec![0, 0, 0, 0, 10, 20, 30, 255], 2, 1, move |ok| done.send(ok).unwrap());
        assert!(wait.recv_timeout(Duration::from_secs(10)).unwrap());
        let open = Open::new(0).unwrap();
        let dib = open.bytes(CF_DIB).unwrap();
        assert_eq!(dib[40..48], [255, 255, 255, 255, 30, 20, 10, 255]);
        // SAFETY: registering a format name.
        let png = open.bytes(unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) }).unwrap();
        drop(open);
        crate::ocr::winrt();
        let (px, w, h) = crate::img::decode_bytes(&png, crate::img::Scale::Full).unwrap();
        assert_eq!((px, w, h), (vec![0, 0, 0, 0, 10, 20, 30, 255], 2, 1));
    }

    #[test]
    fn dib_round_trip_header() {
        let px = [1, 2, 3, 255, 4, 5, 6, 128];
        let dib = rgba_to_dib(&px, 2, 1);
        assert_eq!(dib.len(), 40 + 8);
        assert_eq!(&dib[40..], &[3, 2, 1, 255, 6, 5, 4, 128]);
        let bmp = dib_to_bmp(&dib).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes([bmp[10], bmp[11], bmp[12], bmp[13]]), 54);
        assert!(dib_to_bmp(&[1, 2, 3]).is_none());
    }
}
