//! Native window styling, click-through region and system appearance (accent, motion).

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWL_EXSTYLE, GWL_STYLE, GWLP_WNDPROC, GetSystemMetrics, GetWindowLongPtrW,
    SM_CXSCREEN, SPI_GETCLIENTAREAANIMATION, SPI_SETDESKWALLPAPER, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, WINDOWPOS, SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, SystemParametersInfoW,
    WM_DWMCOLORIZATIONCOLORCHANGED, WM_HOTKEY, WM_NCACTIVATE, WM_PAINT, WM_SETTINGCHANGE, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WNDPROC, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

/// Raw window handle as Win32 sees it.
pub type Hwnd = isize;

/// Where the island sits on the top edge (`settings.position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Center,
    Right,
}

/// Windows' scale (1.0 = 100 %) for as long as our window does not exist to ask it. winit makes the
/// process per-monitor DPI aware before any window is created, so the system DPI is valid by then.
pub fn system_scale() -> f64 {
    // SAFETY: plain query without pointers.
    unsafe { GetDpiForSystem() as f64 / 96.0 }
}

/// Physical top-left position for a window `w` pixels wide on the top edge of the primary
/// monitor: centred, or flush with the left/right screen edge (Electron moved the whole window
/// there and kept a 12 px gap inside it, which the UI does too).
pub fn top_position(edge: Edge, w: i32) -> (i32, i32) {
    // SAFETY: plain metric query without pointers.
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let x = match edge {
        Edge::Left => 0,
        Edge::Center => (screen_w - w) / 2,
        Edge::Right => screen_w - w,
    };
    (x, 0)
}

/// Windows app mode (Settings > Personalization > Colors), the value Chromium's
/// `prefers-color-scheme` follows. Light when the value is missing, like Windows itself.
pub fn apps_use_light_theme() -> bool {
    personalize("AppsUseLightTheme") != Some(0)
}

/// "Transparency effects" (same settings page); Windows itself counts a missing value as on.
pub fn transparency_enabled() -> bool {
    personalize("EnableTransparency") != Some(0)
}

fn personalize(value: &str) -> Option<u32> {
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let name = wide(value);
    let mut v: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: NUL-terminated UTF-16 strings; the out-pointer is a live u32 and `len` its size.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut v as *mut u32 as _,
            &mut len,
        )
    };
    (rc == 0).then_some(v)
}

/// Hides the window from Alt+Tab too (skip-taskbar only removes the taskbar button) and turns it
/// into a plain popup. winit keeps WS_CAPTION/WS_SYSMENU on undecorated windows and hides them via
/// WM_NCCALCSIZE, but once a window region is set DWM stops drawing the frame and Windows paints a
/// classic title bar on activation (seen on the first click). Without the caption bits there is
/// nothing to paint.
pub fn make_tool_window(hwnd: Hwnd) {
    let h = hwnd as HWND;
    // SAFETY: style queries/updates on a window owned by the calling thread.
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let ex = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex);
        let st = GetWindowLongPtrW(h, GWL_STYLE);
        let frame =
            (WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as isize;
        SetWindowLongPtrW(h, GWL_STYLE, (st & !frame) | WS_POPUP as isize);
        SetWindowPos(
            h,
            0, // hWndInsertAfter, ignored with SWP_NOZORDER
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Click-through: the window region is clipped to rectangles (left, top, right, bottom in physical
/// pixels, window coordinates; empty ones are left out), so Windows hit-tests every pixel outside
/// them to the window underneath. Plain rectangles (not rounded regions) keep anti-aliased corners
/// drawn with per-pixel alpha.
pub fn set_window_region(hwnd: Hwnd, rects: &[(i32, i32, i32, i32)]) {
    // SAFETY: SetWindowRgn takes ownership of the region on success; on failure it is ours to free,
    // as the parts are once they are in it.
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if rgn == 0 {
            return;
        }
        for &(left, top, right, bottom) in rects.iter().filter(|r| r.2 > r.0 && r.3 > r.1) {
            let part = CreateRectRgn(left, top, right, bottom);
            if part != 0 {
                CombineRgn(rgn, rgn, part, RGN_OR);
                DeleteObject(part);
            }
        }
        // bRedraw = FALSE: a redraw would invalidate the window, but Slint's partial renderer has
        // no dirty items and presents nothing, leaving the erased (white) redirection bitmap
        // visible. Without it the already presented pixels inside the new region stay as they are.
        if SetWindowRgn(hwnd as HWND, rgn, 0) == 0 {
            DeleteObject(rgn);
        }
    }
}

/// Hides or shows the window without activating it (Electron `win.hide()` / `showInactive()`).
/// Done natively rather than through Slint: hiding Slint's last window ends its event loop.
pub fn set_shown(hwnd: Hwnd, shown: bool) {
    // SAFETY: plain call on a window owned by the calling thread.
    unsafe { ShowWindow(hwnd as HWND, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
}

/// Puts `text` on the clipboard as Unicode text (Electron `clipboard.writeText`). `owner` is our
/// window, which the clipboard names as the writer. Returns false when the clipboard is busy.
pub fn set_clipboard_text(owner: Hwnd, text: &str) -> bool {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::Foundation::GlobalFree;
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: standard clipboard protocol; the memory block is handed to the clipboard on
    // success (and freed by us otherwise); the copy stays within the block's size.
    unsafe {
        if OpenClipboard(owner as HWND) == 0 {
            return false;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        let mut ok = false;
        if !mem.is_null() {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(mem);
                ok = SetClipboardData(CF_UNICODETEXT, mem as _) != 0;
            }
            if !ok {
                GlobalFree(mem);
            }
        }
        CloseClipboard();
        ok
    }
}

/// The clipboard's Unicode text (Electron `clipboard.readText`), `None` when it holds none or is
/// busy.
pub fn clipboard_text(owner: Hwnd) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: standard clipboard protocol; the block is only read within its reported size and
    // unlocked before the clipboard is closed.
    unsafe {
        if OpenClipboard(owner as HWND) == 0 {
            return None;
        }
        let mut out = None;
        let h = GetClipboardData(CF_UNICODETEXT);
        if h != 0 {
            let p = GlobalLock(h as _) as *const u16;
            if !p.is_null() {
                let max = GlobalSize(h as _) / 2;
                let s = std::slice::from_raw_parts(p, max);
                let len = s.iter().position(|&c| c == 0).unwrap_or(max);
                out = Some(String::from_utf16_lossy(&s[..len]));
                GlobalUnlock(h as _);
            }
        }
        CloseClipboard();
        out
    }
}

/// Moves and resizes the window in one step (physical pixels), so a centred island does not
/// jump sideways for a frame between a separate move and resize.
///
/// The size stays until the next call: winit turns the logical sizes Slint asks for into pixels at
/// Windows' scale and knows nothing of the island's own (Smooth's size), so its requests would
/// make the window too large or too small. `settings_proc` holds them to this one.
pub fn place_window(hwnd: Hwnd, x: i32, y: i32, w: i32, h: i32) {
    SIZE.set((w, h));
    // SAFETY: plain call on a window owned by the calling thread.
    unsafe { SetWindowPos(hwnd as HWND, 0, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
}

/// Electron `win.blur()` (setOpen(false) sends `focus:false`): when the island holds the keyboard
/// focus, hand it to the next visible window below it, so typing goes back to the app the user
/// came from instead of into the closed island.
///
/// "Visible" alone is not enough: right below a topmost window sit cloaked UWP frames (Settings,
/// suspended Store apps), minimized windows parked at -32000 and invisible helper windows of
/// other apps, all with WS_VISIBLE. Handing the focus to one of those made Windows pick some
/// other window (often not the one the user came from), so only a window a user could have been
/// typing into counts.
pub fn release_focus(hwnd: Hwnd) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GW_HWNDNEXT, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindowVisible, SetForegroundWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    // SAFETY: window queries; SetForegroundWindow on a window that exists. The out-pointer of
    // DwmGetWindowAttribute is a live u32 of the size we pass.
    unsafe {
        if GetForegroundWindow() != hwnd as HWND {
            return;
        }
        let mut next = GetWindow(hwnd as HWND, GW_HWNDNEXT);
        while next != 0 {
            let ex = GetWindowLongPtrW(next, GWL_EXSTYLE) as u32;
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(next, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as _, 4);
            let mut r: windows_sys::Win32::Foundation::RECT = core::mem::zeroed();
            let sized = GetWindowRect(next, &mut r) != 0 && r.right > r.left && r.bottom > r.top;
            if IsWindowVisible(next) != 0
                && IsIconic(next) == 0
                && cloaked == 0
                && ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0
                && sized
            {
                SetForegroundWindow(next);
                return;
            }
            next = GetWindow(next, GW_HWNDNEXT);
        }
    }
}

/// Brings the island to the foreground so it gets the keyboard (a global shortcut that opens a
/// text field). Windows allows this right after our window received the hotkey, which counts as
/// the last input; otherwise it only flashes, and the typing simply stays where it was.
pub fn take_focus(hwnd: Hwnd) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    // SAFETY: plain call on a window that exists.
    unsafe {
        SetForegroundWindow(hwnd as HWND);
    }
}

/// Brings the window that process `pid` runs in to the front: its own, or that of the nearest
/// program that started it (a terminal, an app). Works right after a click on the island, which
/// has the keyboard then.
pub fn show_program(pid: u32) -> bool {
    to_front(program_window(pid))
}

/// Brings `hwnd` to the front, out of the taskbar when it is there. False for none.
pub(crate) fn to_front(hwnd: Hwnd) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
    // SAFETY: plain calls; a window that has gone meanwhile makes them fail.
    unsafe {
        if hwnd != 0 && IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        hwnd != 0 && SetForegroundWindow(hwnd) != 0
    }
}

fn program_window(pid: u32) -> HWND {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible,
        WS_EX_TOOLWINDOW,
    };
    // (process, its first real window from the top)
    unsafe extern "system" fn look(hwnd: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the live pair below; the rest are queries on a window that exists.
        unsafe {
            let want = &mut *(l as *mut (u32, HWND));
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let real = pid == want.0
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER) == 0
                && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0;
            if real {
                want.1 = hwnd;
            }
            BOOL::from(!real)
        }
    }
    // SAFETY: the snapshot is closed once; `e` has its size set; `want` outlives the enumeration.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut parents = std::collections::HashMap::new();
        let mut e: PROCESSENTRY32W = core::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            parents.insert(e.th32ProcessID, e.th32ParentProcessID);
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
        let mut at = pid;
        // Numbers are used again, so the line of parents can run in a circle.
        for _ in 0..12 {
            let mut want = (at, 0);
            EnumWindows(Some(look), &mut want as *mut (u32, HWND) as LPARAM);
            if want.1 != 0 {
                return want.1;
            }
            match parents.get(&at) {
                Some(p) if *p != 0 => at = *p,
                _ => break,
            }
        }
        0
    }
}

/// Whether the island is the window that has the keyboard.
pub fn has_focus(hwnd: Hwnd) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: no arguments; the result is only compared.
    unsafe { GetForegroundWindow() == hwnd as HWND }
}

/// Windows accent colour as `0xRRGGBB`. Same source as Electron's `systemPreferences
/// .getAccentColor()` (DwmGetColorizationColor, alpha dropped), so 1.3.0 users see the same colour.
pub fn accent_color() -> Option<u32> {
    let mut argb = 0u32;
    let mut opaque: BOOL = 0;
    // SAFETY: both out-pointers point to live locals.
    let hr = unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) };
    (hr >= 0).then_some(argb & 0x00FF_FFFF)
}

/// "Animation effects" (Settings > Accessibility > Visual effects); the Windows counterpart of
/// `prefers-reduced-motion`. Animations stay on when the setting cannot be read.
pub fn animations_enabled() -> bool {
    let mut on: BOOL = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the pointer we pass.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut BOOL as _, 0)
    };
    ok == 0 || on != 0
}

thread_local! {
    // The window procedure we replaced, and the closure to run on appearance changes. Thread
    // local because a window procedure only ever runs on the thread that owns the window.
    static PREV_PROC: Cell<WNDPROC> = const { Cell::new(None) };
    static ON_CHANGE: RefCell<Option<Box<dyn Fn(bool)>>> = const { RefCell::new(None) };
    // The size `place_window` gave the island; (0, 0) before the first call.
    static SIZE: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
}

/// WINDOWPOS flag of a window being minimized or restored (winuser.h leaves it unnamed).
const SWP_STATECHANGED: u32 = 0x8000;

/// Calls `on_change` whenever the accent colour or a system setting (e.g. animation effects)
/// changes; its argument is true when the desktop wallpaper changed (SPI_SETDESKWALLPAPER). Event driven: the window procedure of `hwnd` is subclassed to see the broadcast
/// WM_SETTINGCHANGE / WM_DWMCOLORIZATIONCOLORCHANGED messages, which winit consumes itself and
/// which never pass through the message queue (they are sent, not posted), so an event-loop
/// message hook cannot see them. Must be called on the window's thread, once.
///
/// `on_change` runs inside the window procedure; it should only schedule work (post to the UI
/// loop), not re-enter UI code that may already be on the stack.
///
/// The same subclass also keeps activation changes from painting over the island (see
/// `WM_NCACTIVATE` in `settings_proc`).
pub fn watch_system_settings(hwnd: Hwnd, on_change: impl Fn(bool) + 'static) {
    ON_CHANGE.with(|c| *c.borrow_mut() = Some(Box::new(on_change)));
    // SAFETY: replaces the window procedure of a window owned by this thread; the previous one is
    // kept and every message is forwarded to it. The subclass lives as long as the window (the
    // island is never destroyed before the process exits), so it is never removed.
    unsafe {
        let prev = SetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC, settings_proc as *const () as isize);
        PREV_PROC.with(|p| p.set(core::mem::transmute::<isize, WNDPROC>(prev)));
    }
}

unsafe extern "system" fn settings_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_SETTINGCHANGE || msg == WM_DWMCOLORIZATIONCOLORCHANGED {
        ON_CHANGE.with(|c| {
            if let Some(f) = c.borrow().as_ref() {
                f(msg == WM_SETTINGCHANGE && w == SPI_SETDESKWALLPAPER as usize);
            }
        });
    }
    if msg == WM_WINDOWPOSCHANGING {
        let prev = PREV_PROC.with(|p| p.get());
        // SAFETY: forwards the unchanged message; `l` then still points at the caller's WINDOWPOS,
        // which this message allows to be changed.
        unsafe {
            let r = CallWindowProcW(prev, h, msg, w, l);
            let p = &mut *(l as *mut WINDOWPOS);
            let (cx, cy) = SIZE.get();
            // Being minimized or restored has its own sizes.
            if cx > 0 && p.flags & (SWP_NOSIZE | SWP_STATECHANGED) == 0 {
                (p.cx, p.cy) = (cx, cy);
            }
            return r;
        }
    }
    if msg == WM_WINDOWPOSCHANGED {
        // Moved, resized, shown, hidden or put elsewhere in the z-order: the glass goes along.
        crate::glass::follow();
    }
    if msg == WM_PAINT {
        // winit draws the frame in here.
        crate::glass::before_paint();
        let prev = PREV_PROC.with(|p| p.get());
        // SAFETY: forwards the unchanged message.
        let r = unsafe { CallWindowProcW(prev, h, msg, w, l) };
        crate::glass::painted();
        return r;
    }
    if msg == WM_HOTKEY {
        // A shortcut registered against this window (crate::hotkey); posted, so this runs from
        // the event loop's dispatch, never nested inside another of our handlers.
        crate::hotkey::pressed(w as i32);
        return 0;
    }
    let prev = PREV_PROC.with(|p| p.get());
    if msg == WM_NCACTIVATE {
        // Activation changes (a click on the panel activates the window; Win+D, or any other app
        // coming to the front, deactivates it) make DefWindowProc repaint the non-client area.
        // With a window region and no frame that paint covers the region with white, and since
        // no WM_PAINT follows, the island stays white until something redraws it. lParam = -1
        // tells DefWindowProc to update the activation state without that repaint.
        // SAFETY: as below; only lParam differs, which WM_NCACTIVATE documents.
        return unsafe { CallWindowProcW(prev, h, msg, w, -1) };
    }
    // SAFETY: forwards to the original procedure of this window with unchanged arguments.
    unsafe { CallWindowProcW(prev, h, msg, w, l) }
}
