// Stage 0 spike: Slint + software renderer on the winit backend.
// Scope (docs/ARCHITECTURE.md "Aşama 0"): top-centre transparent topmost tool window, closed pill
// with clock + battery, 300 ms ease-out hover expansion into one panel, Turkish text entry, and
// click-through outside the island.
#![windows_subsystem = "windows"]

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::ComponentHandle;

slint::slint! {
    #[edition = "1.19"]
    import { LineEdit, Button, Palette } from "std-widgets.slint";

    export component Island inherits Window {
        no-frame: true;
        always-on-top: true;
        background: transparent;
        title: "Adacık";
        width: 420px;
        height: 208px;
        default-font-family: "Segoe UI Variable Text";
        default-font-size: 13px;

        in property <string> clock: "--:--";
        in property <string> battery: "";
        in property <bool> open: false;
        property <string> shown;

        init => { Palette.color-scheme = ColorScheme.dark; }

        island := Rectangle {
            y: 8px;
            width: root.open ? 420px : 200px;
            height: root.open ? 200px : 34px;
            x: (root.width - self.width) / 2;
            border-radius: root.open ? 24px : 17px;
            background: #0c0c0e;
            clip: true;
            animate width, height, border-radius { duration: 300ms; easing: ease-out; }

            // Closed content. Stays in the tree (it is tiny) and fades out while the panel grows.
            HorizontalLayout {
                x: 0; y: 0;
                width: island.width;
                height: 34px;
                padding-left: 16px;
                padding-right: 16px;
                opacity: root.open ? 0 : 1;
                animate opacity { duration: 150ms; easing: ease-out; }
                Text { text: root.clock; color: #f2f2f2; font-weight: 600; vertical-alignment: center; }
                Rectangle { }
                Text { text: root.battery; color: #a8e6a1; vertical-alignment: center; }
            }

            // Panel content is only instantiated while open: nothing of it lives in memory when closed.
            if root.open: Rectangle {
                // Fixed-size content centred in the growing island so it does not slide sideways.
                x: (island.width - self.width) / 2;
                y: 0;
                width: 420px;
                height: 200px;
                VerticalLayout {
                    padding: 18px;
                    spacing: 12px;
                    HorizontalLayout {
                        Text { text: root.clock; color: #f2f2f2; font-size: 20px; font-weight: 600; vertical-alignment: center; }
                        Rectangle { }
                        Text { text: root.battery; color: #a8e6a1; font-size: 14px; vertical-alignment: center; }
                    }
                    input := LineEdit {
                        placeholder-text: "Bir şey yazın: ğ ş İ ı ç ö ü";
                        accepted => { root.shown = self.text; }
                    }
                    HorizontalLayout {
                        spacing: 12px;
                        Button {
                            text: "Göster";
                            clicked => { root.shown = input.text; }
                        }
                        Text {
                            text: root.shown == "" ? "Yazdığınız metin burada görünür." : root.shown;
                            color: root.shown == "" ? #8a8a8f : #f2f2f2;
                            font-size: 15px;
                            vertical-alignment: center;
                            overflow: elide;
                        }
                    }
                }
            }
        }
    }
}

// Logical layout, mirrors the .slint geometry above.
const WIN_W: f64 = 420.0;
const ISLAND_TOP: f64 = 8.0;
const PILL_W: f64 = 200.0;
const PILL_H: f64 = 34.0;
const PANEL_H: f64 = 200.0;
// Animation is 300 ms; give the last frame a little slack before shrinking the hit region.
const COLLAPSE_SETTLE: Duration = Duration::from_millis(330);

fn main() -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(|attrs| {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_window_level(winit::window::WindowLevel::AlwaysOnTop)
                // Removes the taskbar button via ITaskbarList; WS_EX_TOOLWINDOW (set later) hides Alt+Tab.
                .with_skip_taskbar(true)
                .with_position(win::top_center_position(WIN_W))
        })
        .select()?;

    let ui = Island::new()?;
    let open = Rc::new(Cell::new(false));

    refresh_status(&ui);
    schedule_minute_tick(ui.as_weak());

    // Hover is driven by the native enter/leave messages of the window. Because the window region
    // is clipped to the island (see win::set_region), "cursor inside the window" == "cursor on the
    // island", so no polling or global mouse hook is needed.
    {
        let weak = ui.as_weak();
        let open = open.clone();
        ui.window().on_winit_window_event(move |window, event| {
            use winit::event::WindowEvent;
            match event {
                WindowEvent::CursorEntered { .. } if !open.get() => {
                    open.set(true);
                    // Grow the hit region first so the expanding panel can receive the cursor.
                    window.with_winit_window(|w| win::set_region(w, true));
                    if let Some(ui) = weak.upgrade() {
                        ui.set_open(true);
                    }
                }
                WindowEvent::CursorLeft { .. } if open.get() => {
                    open.set(false);
                    if let Some(ui) = weak.upgrade() {
                        ui.set_open(false);
                    }
                    // Keep the large region until the shrink animation has finished, otherwise the
                    // last frames would be clipped. One-shot: no timer exists while idle.
                    let weak = weak.clone();
                    let open = open.clone();
                    slint::Timer::single_shot(COLLAPSE_SETTLE, move || {
                        if open.get() {
                            return; // re-opened during the animation
                        }
                        if let Some(ui) = weak.upgrade() {
                            ui.window().with_winit_window(|w| win::set_region(w, false));
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    // Native styling that winit does not expose has to wait until the HWND exists.
    {
        let weak = ui.as_weak();
        slint::spawn_local(async move {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(w) = ui.window().winit_window().await {
                win::make_tool_window(&w);
                win::set_region(&w, false);
            }
        })
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    }

    ui.run()
}

fn refresh_status(ui: &Island) {
    let (h, m) = win::local_hour_minute();
    ui.set_clock(format!("{h:02}:{m:02}").into());
    ui.set_battery(match win::battery_percent() {
        Some(p) => format!("%{p}").into(),
        None => "".into(),
    });
}

/// Wakes once per minute, exactly at the minute boundary, so the clock is never stale and the UI
/// thread sleeps in between. Battery is refreshed on the same tick: a 1-minute poll is accurate
/// enough for a percentage and avoids a WM_POWERBROADCAST hook in this spike.
fn schedule_minute_tick(weak: slint::Weak<Island>) {
    let ms_to_next = win::ms_until_next_minute();
    slint::Timer::single_shot(Duration::from_millis(ms_to_next), move || {
        if let Some(ui) = weak.upgrade() {
            refresh_status(&ui);
            schedule_minute_tick(weak);
        }
    });
}

#[cfg(windows)]
mod win {
    use super::{ISLAND_TOP, PANEL_H, PILL_H, PILL_W, WIN_W, winit};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME};
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetSystemMetrics, GetWindowLongPtrW, SM_CXSCREEN,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
        SetWindowPos, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    fn hwnd(w: &winit::window::Window) -> Option<HWND> {
        match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
            _ => None,
        }
    }

    /// Physical position for a window of `logical_w` centred at the top of the primary monitor.
    /// winit makes the process per-monitor DPI aware before any window is created, so the system
    /// DPI is valid inside the attributes hook.
    pub fn top_center_position(logical_w: f64) -> winit::dpi::PhysicalPosition<i32> {
        // SAFETY: plain metric queries without pointers.
        let (screen_w, dpi) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetDpiForSystem()) };
        let w = (logical_w * dpi as f64 / 96.0).round() as i32;
        winit::dpi::PhysicalPosition::new((screen_w - w) / 2, 0)
    }

    /// Hides the window from Alt+Tab as well (skip_taskbar only removes the taskbar button), and
    /// turns it into a plain popup. winit keeps WS_CAPTION/WS_SYSMENU on undecorated windows and
    /// hides them via WM_NCCALCSIZE, but once a window region is set DWM stops drawing the frame
    /// and Windows paints a classic title bar on activation (seen on the first click). Without the
    /// caption bits there is nothing to paint.
    pub fn make_tool_window(w: &winit::window::Window) {
        let Some(h) = hwnd(w) else { return };
        // SAFETY: valid HWND owned by this thread.
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let ex = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex);
            let st = GetWindowLongPtrW(h, GWL_STYLE);
            let frame = (WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX)
                as isize;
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

    /// Click-through: the window region is clipped to the island's bounding box, so Windows
    /// hit-tests every pixel outside it to the window underneath. A plain rectangle (not a rounded
    /// region) keeps the anti-aliased corners drawn with per-pixel alpha; the four corner slivers
    /// still catch clicks, which is negligible.
    pub fn set_region(w: &winit::window::Window, open: bool) {
        let Some(h) = hwnd(w) else { return };
        let s = w.scale_factor();
        let (rw, rh) = if open { (WIN_W, PANEL_H) } else { (PILL_W, PILL_H) };
        let left = ((WIN_W - rw) / 2.0 * s).round() as i32;
        let top = (ISLAND_TOP * s).round() as i32;
        let right = left + (rw * s).round() as i32;
        let bottom = top + (rh * s).round() as i32;
        // bRedraw = FALSE: a redraw would invalidate the window, but Slint's partial renderer has no
        // dirty items and presents nothing, leaving the erased (white) redirection bitmap visible.
        // Without it the already presented pixels inside the new region stay as they are.
        // SAFETY: SetWindowRgn takes ownership of the region on success; on failure we leak one
        // small GDI object, which is acceptable for a spike.
        unsafe {
            let rgn = CreateRectRgn(left, top, right, bottom);
            SetWindowRgn(h, rgn, 0);
        }
    }

    pub fn local_hour_minute() -> (u16, u16) {
        let t = now();
        (t.wHour, t.wMinute)
    }

    pub fn ms_until_next_minute() -> u64 {
        let t = now();
        let elapsed = t.wSecond as u64 * 1000 + t.wMilliseconds as u64;
        // +20 ms so the tick lands safely after the boundary, not just before it.
        60_000 - elapsed + 20
    }

    fn now() -> SYSTEMTIME {
        // SAFETY: GetLocalTime fills the struct we pass.
        unsafe {
            let mut t: SYSTEMTIME = core::mem::zeroed();
            GetLocalTime(&mut t);
            t
        }
    }

    pub fn battery_percent() -> Option<u8> {
        // SAFETY: GetSystemPowerStatus fills the struct we pass.
        unsafe {
            let mut s: SYSTEM_POWER_STATUS = core::mem::zeroed();
            if GetSystemPowerStatus(&mut s) == 0 || s.BatteryLifePercent == 255 {
                return None;
            }
            Some(s.BatteryLifePercent)
        }
    }
}
