//! System state the closed island shows or reacts to: battery, Windows' Do Not Disturb, a
//! full-screen foreground window, whether the screen can be seen at all, and time jumps.
//!
//! Everything is event driven; nothing here polls:
//! - battery: `RegisterPowerSettingNotification` (AC/DC source, battery percentage) and the
//!   `PBT_APMPOWERSTATUSCHANGE` broadcast, each answered with one `GetSystemPowerStatus`;
//! - screen visible: the console display state (same API) and session lock/unlock
//!   (`WTSRegisterSessionNotification`);
//! - time: `WM_TIMECHANGE` and resume from sleep;
//! - screen brightness: the same power-setting notification for
//!   `GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS` (helper.cs asked WMI about once a second); sent as
//!   is, the first value right after registering, and the UI opens its OSD only on a change;
//! - Do Not Disturb: a WNF subscription (the shell publishes the active quiet-hours profile as a
//!   WNF state; the Electron helper polled the same state about once a second);
//! - full screen: WinEvent hooks, see [`check_fullscreen`].
//!
//! All of it runs on one thread with a hidden window (not a message-only one: those do not get
//! broadcasts such as `WM_TIMECHANGE` and `PBT_APMPOWERSTATUSCHANGE`). The thread sleeps in
//! `GetMessageW` and only wakes for these messages; results go to the UI as [`Event`]s, sent
//! only when they change.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use adacik_core::event::{Event, EventSender, Power};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::SystemServices::{
    GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_CONSOLE_DISPLAY_STATE,
    GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetWindowLongPtrW,
    GetMessageW, GetWindowRect, GetWindowThreadProcessId, MSG, OBJID_WINDOW, PBT_APMPOWERSTATUSCHANGE,
    PBT_APMRESUMEAUTOMATIC, PBT_POWERSETTINGCHANGE, RegisterClassW, WINEVENT_OUTOFCONTEXT,
    WM_DISPLAYCHANGE, WM_POWERBROADCAST, WM_TIMECHANGE, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZE, WS_POPUP, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};

/// Local wall-clock time, enough for an "HH:MM" clock and for timing its next tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
    pub day: u8,
    /// 1..=12
    pub month: u8,
    /// 0..=6 from Sunday
    pub weekday: u8,
}

pub fn local_time() -> LocalTime {
    // SAFETY: GetLocalTime fills the SYSTEMTIME we pass and cannot fail.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    LocalTime {
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
        millis: t.wMilliseconds,
        day: t.wDay as u8,
        month: t.wMonth as u8,
        weekday: t.wDayOfWeek as u8,
    }
}

/// Local date and time of a Unix time in milliseconds (JS `new Date(ms)` in local time), with the
/// time-zone rules that applied at that moment.
pub fn local_stamp(ms: i64) -> adacik_core::notif::LocalStamp {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // FILETIME: 100 ns ticks since 1601-01-01.
    let ticks = (ms.max(0) as u64 + 11_644_473_600_000) * 10_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    // SAFETY: plain conversions between structs we own.
    let t = unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut loc: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut loc) == 0
        {
            GetLocalTime(&mut loc);
        }
        loc
    };
    adacik_core::notif::LocalStamp {
        year: t.wYear as i32,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        weekday: t.wDayOfWeek as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
    }
}

/// Current battery state (`GetSystemPowerStatus`). Like Chromium's `navigator.getBattery()` on
/// Windows, "charging" means the charger is connected (an unknown line status counts as
/// connected), and an unknown percentage reads as full.
pub fn power_status() -> Power {
    let mut st: SYSTEM_POWER_STATUS = SYSTEM_POWER_STATUS {
        ACLineStatus: 255,
        BatteryFlag: 255,
        BatteryLifePercent: 255,
        SystemStatusFlag: 0,
        BatteryLifeTime: 0,
        BatteryFullLifeTime: 0,
    };
    // SAFETY: fills the struct we pass.
    if unsafe { GetSystemPowerStatus(&mut st) } == 0 {
        return Power::default();
    }
    // BatteryFlag 128 = no system battery, 255 = unknown status.
    let present = st.BatteryFlag != 255 && st.BatteryFlag & 128 == 0;
    Power {
        present,
        percent: if st.BatteryLifePercent > 100 { 100 } else { st.BatteryLifePercent },
        charging: st.ACLineStatus != 0,
    }
}

// WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED: 0 off, 1 priority only, 2 alarms only (helper.cs
// `Dnd()`).
const WNF_QUIET_HOURS: u64 = 0x0D83_063E_A3BF_1C75;

// ntdll exports that are not in the SDK; signatures as published by the WNF research
// (phnt / "Playing with the Windows Notification Facility"). WNF_STATE_NAME is an 8-byte struct,
// passed in a register by value.
type NtQueryWnfStateData = unsafe extern "system" fn(
    state_name: *const u64,
    type_id: *const c_void,
    explicit_scope: *const c_void,
    change_stamp: *mut u32,
    buffer: *mut c_void,
    buffer_size: *mut u32,
) -> i32;
pub(crate) type WnfCallback = unsafe extern "system" fn(
    state_name: u64,
    change_stamp: u32,
    type_id: *const c_void,
    context: *mut c_void,
    buffer: *const c_void,
    length: u32,
) -> i32;
pub(crate) type RtlSubscribeWnfStateChangeNotification = unsafe extern "system" fn(
    subscription: *mut *mut c_void,
    state_name: u64,
    change_stamp: u32,
    callback: WnfCallback,
    context: *mut c_void,
    type_id: *const c_void,
    serialization_group: u32,
    flags: u32,
) -> i32;

pub(crate) fn ntdll_proc(name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    let module: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: ntdll is mapped into every process; `name` is NUL-terminated.
    unsafe {
        let h = GetModuleHandleW(module.as_ptr());
        if h == 0 {
            return None;
        }
        GetProcAddress(h, name.as_ptr())
    }
}

/// Windows' Do Not Disturb level, or -1 when it cannot be read.
fn query_dnd() -> i32 {
    let Some(f) = ntdll_proc(b"NtQueryWnfStateData\0") else { return -1 };
    // SAFETY: the export has the signature above (checked against the C# helper's P/Invoke).
    let query: NtQueryWnfStateData = unsafe { std::mem::transmute(f) };
    let name = WNF_QUIET_HOURS;
    let (mut stamp, mut v, mut size) = (0u32, 0i32, 4u32);
    // SAFETY: all pointers are live locals; `size` is the buffer's size in bytes.
    let st = unsafe {
        query(&name, std::ptr::null(), std::ptr::null(), &mut stamp, &mut v as *mut i32 as _, &mut size)
    };
    if st == 0 && size >= 4 { v } else { -1 }
}

unsafe extern "system" fn on_wnf(
    _name: u64,
    _stamp: u32,
    _type_id: *const c_void,
    context: *mut c_void,
    buffer: *const c_void,
    length: u32,
) -> i32 {
    // Runs on an ntdll worker thread. The context is the EventSender leaked in `subscribe_dnd`.
    // SAFETY: the sender lives for the rest of the process; the buffer holds `length` bytes.
    let tx = unsafe { &*(context as *const EventSender) };
    let v = if length >= 4 && !buffer.is_null() {
        unsafe { std::ptr::read_unaligned(buffer as *const i32) }
    } else {
        -1
    };
    tx.send(Event::WindowsDnd(v));
    0
}

/// Subscribes to Do Not Disturb changes. The callback fires once right away with the current
/// value (change stamp 0 = "anything newer than nothing"), so no separate first read is needed.
fn subscribe_dnd(tx: &EventSender) -> bool {
    let Some(f) = ntdll_proc(b"RtlSubscribeWnfStateChangeNotification\0") else { return false };
    // SAFETY: signature as above.
    let subscribe: RtlSubscribeWnfStateChangeNotification = unsafe { std::mem::transmute(f) };
    // Leaked on purpose: the subscription stays for the life of the process and its callback may
    // run at any time on another thread.
    let ctx = Box::into_raw(Box::new(tx.clone())) as *mut c_void;
    let mut sub: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid out-pointer, callback and context that outlive the subscription.
    let st = unsafe {
        subscribe(&mut sub, WNF_QUIET_HOURS, 0, on_wnf, ctx, std::ptr::null(), 0, 0)
    };
    if st != 0 {
        // SAFETY: not handed to ntdll after all, so it is ours to free.
        drop(unsafe { Box::from_raw(ctx as *mut EventSender) });
        return false;
    }
    true
}

struct Watch {
    tx: EventSender,
    own_pid: u32,
    power: Cell<Power>,
    display_on: Cell<bool>,
    unlocked: Cell<bool>,
    active: Cell<bool>,
    fullscreen: Cell<bool>,
    /// Location hook for the current foreground process (see `check_fullscreen`).
    loc_hook: Cell<HWINEVENTHOOK>,
    loc_pid: Cell<u32>,
    /// No WNF subscription: Do Not Disturb is re-read when the foreground window changes instead.
    dnd_fallback: Cell<i32>,
    wnf: bool,
}

thread_local! {
    // The window procedure and the WinEvent callbacks run on the watcher thread only.
    static WATCH: RefCell<Option<std::rc::Rc<Watch>>> = const { RefCell::new(None) };
}

fn with_watch(f: impl FnOnce(&Watch)) {
    if let Some(w) = WATCH.with(|w| w.borrow().clone()) {
        f(&w);
    }
}

impl Watch {
    fn refresh_power(&self) {
        let p = power_status();
        if p != self.power.replace(p) {
            self.tx.send(Event::Power(p));
        }
    }

    fn update_active(&self) {
        let a = self.display_on.get() && self.unlocked.get();
        if a != self.active.replace(a) {
            self.tx.send(Event::ScreenActive(a));
        }
    }

    fn set_fullscreen(&self, fs: bool) {
        if fs != self.fullscreen.replace(fs) {
            self.tx.send(Event::Fullscreen(fs));
        }
    }

    /// Follows the foreground process's window moves (F11, a video player going full screen)
    /// without a global location hook: those fire for every caret and window move on the desktop.
    fn follow_foreground(&self, fg: HWND) {
        let mut pid = 0u32;
        if fg != 0 {
            // SAFETY: plain query; `pid` is a live local.
            unsafe { GetWindowThreadProcessId(fg, &mut pid) };
        }
        if pid == self.loc_pid.get() {
            return;
        }
        let old = self.loc_hook.replace(0);
        if old != 0 {
            // SAFETY: a hook we installed on this thread.
            unsafe { UnhookWinEvent(old) };
        }
        self.loc_pid.set(pid);
        if pid == 0 || pid == self.own_pid {
            return;
        }
        // SAFETY: out-of-context hook, delivered to this thread's message loop.
        let h = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                0,
                Some(on_win_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        self.loc_hook.set(h);
    }
}

/// True when the foreground window (not the desktop, the taskbar, a shell flyout or our own
/// window) covers its whole monitor (helper.cs `Fullscreen()`).
///
/// One deliberate difference: a maximized window that still has its caption is not full screen.
/// With an auto-hiding taskbar the work area is the whole monitor, and a maximized window (whose
/// frame hangs 8px over every edge) covers it, so the helper's rule hid the island behind every
/// maximized browser or editor. Real full screen drops the caption (Chromium's F11 / video
/// full screen strips WS_CAPTION, games and players use caption-less popups), so it still counts.
///
/// Event driven instead of the helper's ~3x/s poll: `EVENT_SYSTEM_FOREGROUND` covers switching
/// to or away from a full-screen app, a location hook limited to the foreground process covers a
/// window going full screen in place, and `WM_DISPLAYCHANGE` a game changing the resolution.
/// `SHQueryUserNotificationState` was not used: it has no change notification (it would need
/// polling) and does not report a browser video in F11 / full-screen mode.
fn check_fullscreen(w: &Watch) {
    w.set_fullscreen(foreground_fullscreen(w.own_pid));
}

fn foreground_fullscreen(own_pid: u32) -> bool {
    // SAFETY: plain queries on a window handle that may vanish at any time; every call fails
    // harmlessly then, and all out-pointers are live locals.
    unsafe {
        let h = GetForegroundWindow();
        if h == 0 {
            return false;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow"
        ) {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == own_pid {
            return false;
        }
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        if style & WS_MAXIMIZE != 0 && style & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(h, &mut r) == 0 {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    with_watch(|w| {
        if event == EVENT_SYSTEM_FOREGROUND {
            w.follow_foreground(hwnd);
            check_fullscreen(w);
            if !w.wnf {
                let v = query_dnd();
                if v != w.dnd_fallback.replace(v) {
                    w.tx.send(Event::WindowsDnd(v));
                }
            }
        } else if id_object == OBJID_WINDOW && id_child == 0 {
            // A move/resize of one of the foreground process's windows; only the foreground
            // window itself matters.
            // SAFETY: plain query.
            if hwnd == unsafe { GetForegroundWindow() } {
                check_fullscreen(w);
            }
        }
    });
}

// windows-sys GUIDs have no PartialEq.
fn same_guid(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

unsafe extern "system" fn watch_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_POWERBROADCAST => {
            with_watch(|w| match wp as u32 {
                PBT_POWERSETTINGCHANGE => {
                    // SAFETY: for PBT_POWERSETTINGCHANGE lParam points to a POWERBROADCAST_SETTING
                    // followed by DataLength bytes of data.
                    let s = unsafe { &*(lp as *const POWERBROADCAST_SETTING) };
                    if same_guid(&s.PowerSetting, &GUID_CONSOLE_DISPLAY_STATE) && s.DataLength >= 4 {
                        // 0 off, 1 on, 2 dimmed (still visible).
                        let v = unsafe { std::ptr::read_unaligned(s.Data.as_ptr() as *const u32) };
                        w.display_on.set(v != 0);
                        w.update_active();
                    } else if same_guid(&s.PowerSetting, &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS) && s.DataLength >= 4 {
                        // SAFETY: as above, a DWORD percentage.
                        let v = unsafe { std::ptr::read_unaligned(s.Data.as_ptr() as *const u32) };
                        w.tx.send(Event::Brightness(v.min(100) as u8));
                    } else {
                        w.refresh_power();
                    }
                }
                PBT_APMPOWERSTATUSCHANGE => w.refresh_power(),
                PBT_APMRESUMEAUTOMATIC => {
                    // Timers did not run while asleep.
                    w.tx.send(Event::TimeChanged);
                    w.refresh_power();
                    check_fullscreen(w);
                }
                _ => {}
            });
            return 1;
        }
        WM_WTSSESSION_CHANGE => {
            with_watch(|w| match wp as u32 {
                WTS_SESSION_LOCK => {
                    w.unlocked.set(false);
                    w.update_active();
                }
                WTS_SESSION_UNLOCK => {
                    w.unlocked.set(true);
                    w.update_active();
                }
                _ => {}
            });
            return 0;
        }
        WM_TIMECHANGE => {
            with_watch(|w| {
                w.tx.send(Event::TimeChanged);
            });
            return 0;
        }
        WM_DISPLAYCHANGE => with_watch(check_fullscreen),
        _ => {}
    }
    // SAFETY: default handling for a window we own.
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Starts the watcher thread. Every value is sent once at start (so the UI does not need to ask)
/// and again on each change. The thread lives as long as the process.
pub fn spawn_system_watch(tx: EventSender) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("adacik-sys".into())
        .spawn(move || run(tx))?;
    Ok(())
}

fn run(tx: EventSender) {
    let class: Vec<u16> = "AdacikSystemWatch\0".encode_utf16().collect();
    // SAFETY: standard window class / window creation on this thread; the strings outlive the
    // calls and the class name stays valid while the class is registered (process lifetime).
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(watch_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // Never shown; a top-level (not message-only) window so broadcasts reach it.
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            0,
            0,
            hinst,
            std::ptr::null(),
        )
    };
    if hwnd == 0 {
        return;
    }

    // SAFETY: plain query.
    let own_pid = unsafe { GetCurrentProcessId() };
    let wnf = subscribe_dnd(&tx);
    let watch = std::rc::Rc::new(Watch {
        tx: tx.clone(),
        own_pid,
        power: Cell::new(power_status()),
        display_on: Cell::new(true),
        unlocked: Cell::new(true),
        active: Cell::new(true),
        fullscreen: Cell::new(false),
        loc_hook: Cell::new(0),
        loc_pid: Cell::new(0),
        dnd_fallback: Cell::new(if wnf { -1 } else { query_dnd() }),
        wnf,
    });
    tx.send(Event::Power(watch.power.get()));
    if !wnf {
        tx.send(Event::WindowsDnd(watch.dnd_fallback.get()));
    }
    WATCH.with(|w| *w.borrow_mut() = Some(watch.clone()));

    // SAFETY: registrations for a window owned by this thread; they last as long as the window
    // (process lifetime), so the handles are never unregistered.
    unsafe {
        for guid in [
            &GUID_ACDC_POWER_SOURCE,
            &GUID_BATTERY_PERCENTAGE_REMAINING,
            &GUID_CONSOLE_DISPLAY_STATE,
            // Only on displays whose brightness Windows controls (laptop panels); elsewhere it
            // never fires, which is the same as Electron showing no brightness OSD there.
            &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
        ] {
            RegisterPowerSettingNotification(hwnd, guid, DEVICE_NOTIFY_WINDOW_HANDLE);
        }
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            0,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }
    // ADACIK_TEST_BRIGHT=<0-100>: one made-up brightness change 4 s after start, to see the OSD
    // without touching the real setting. Test only; the helper thread ends after it.
    if let Some(v) = std::env::var("ADACIK_TEST_BRIGHT").ok().and_then(|v| v.parse::<u8>().ok()) {
        let t = tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(4));
            t.send(Event::Brightness(v.min(100)));
        });
    }
    // SAFETY: plain query.
    watch.follow_foreground(unsafe { GetForegroundWindow() });
    if foreground_fullscreen(own_pid) {
        watch.set_fullscreen(true);
    }

    // SAFETY: standard message loop for this thread's window and hooks.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}
