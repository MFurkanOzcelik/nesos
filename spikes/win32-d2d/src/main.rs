//! Stage 0 spike: island window with plain Win32 + Direct2D (software) + DirectWrite.
//!
//! Design notes (why, not what):
//! - The window is a per-pixel-alpha layered window updated with `UpdateLayeredWindow` and it is only
//!   ever as large as the island itself. Clicks outside the island never reach us because the window is
//!   not there; the alpha-0 corners of the rounded shape are skipped by the system hit test, so they
//!   fall through to the window below as well. No `WM_NCHITTEST` tricks, no full-width transparent strip.
//! - Direct2D renders into a GDI DIB through a DC render target forced to SOFTWARE. A hardware target
//!   would pull in D3D11 + the GPU user-mode driver (tens of MB) for a 420x200 surface. Set
//!   `ADACIK_D2D_HW=1` to compare.
//! - Event driven: idle means blocked in `GetMessageW`. The clock wakes once per minute (one-shot timer
//!   re-armed to the next minute boundary), battery changes arrive as power-setting notifications, and
//!   frames are produced only while an animation is running (paced by `DwmFlush`, i.e. vsync).

#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::time::Instant;

use windows::core::{w, Result, BOOL, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

// Logical (96 dpi) geometry.
const CLOSED: (f32, f32) = (200.0, 34.0);
const OPEN: (f32, f32) = (420.0, 200.0);
const TOP_GAP: f32 = 8.0;
const OPEN_RADIUS: f32 = 22.0;
const ANIM_MS: f32 = 300.0;
const PAD: f32 = 18.0;
// Panel layout, in the coordinates of the fully open panel.
const BOX: D2D_RECT_F = D2D_RECT_F { left: PAD, top: 64.0, right: OPEN.0 - PAD - 96.0 - 8.0, bottom: 100.0 };
const BTN: D2D_RECT_F = D2D_RECT_F { left: OPEN.0 - PAD - 96.0, top: 64.0, right: OPEN.0 - PAD, bottom: 100.0 };
const BOX_PAD_X: f32 = 10.0;

const TIMER_CLOCK: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3; // lives in Win32_UI_Controls; not worth a feature for one constant

// Colours (straight alpha). Accent matches the Electron version's --accent.
const BG: (f32, f32, f32) = (0.04, 0.04, 0.045);
const ACCENT: (f32, f32, f32) = (0.941, 0.541, 0.141);
const ON_ACCENT: (f32, f32, f32) = (0.106, 0.071, 0.024);
const RED: (f32, f32, f32) = (1.0, 0.271, 0.227);
const GREEN: (f32, f32, f32) = (0.188, 0.82, 0.345);

fn rgba(c: (f32, f32, f32), a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a }
}
fn white(a: f32) -> D2D1_COLOR_F {
    rgba((1.0, 1.0, 1.0), a)
}
fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}
fn offset(r: D2D_RECT_F, dx: f32, dy: f32) -> D2D_RECT_F {
    rect(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
}
fn contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
/// Close to the Electron version's cubic-bezier(.22, 1, .36, 1): fast start, long soft landing.
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}

/// GDI memory DC + top-down 32bpp DIB that Direct2D draws into and `UpdateLayeredWindow` reads from.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut s = Surface { dc, bmp: HBITMAP::default(), old: HGDIOBJ::default(), w: 0, h: 0 };
            s.resize(w, h)?;
            Ok(s)
        }
    }

    fn resize(&mut self, w: i32, h: i32) -> Result<()> {
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(self.dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let prev = SelectObject(self.dc, bmp.into());
            if self.bmp.is_invalid() {
                self.old = prev;
            } else {
                let _ = DeleteObject(self.bmp.into());
            }
            self.bmp = bmp;
            self.w = w;
            self.h = h;
        }
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Text formats only the open panel needs; created on first expand, dropped after collapse.
struct PanelRes {
    big: IDWriteTextFormat,
    input: IDWriteTextFormat,
    button: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    small: IDWriteTextFormat,
}

struct Anim {
    from: f32,
    to: f32,
    start: Instant,
}

struct App {
    hwnd: HWND,
    scale: f32,
    monitor: RECT,
    hw: bool,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    family: HSTRING,
    fmt_clock: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    panel: Option<PanelRes>,
    surf: Surface,
    /// 0 = closed pill, 1 = open panel (already eased).
    open: f32,
    anim: Option<Anim>,
    hover: bool,
    tracking: bool,
    focused: bool,
    btn_hover: bool,
    btn_down: bool,
    text: Vec<u16>,
    caret: usize,
    label: Vec<u16>,
    clock: [u16; 5],
    battery: Option<(u8, bool)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn pick_family(dw: &IDWriteFactory) -> HSTRING {
    unsafe {
        let mut coll = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(coll) = coll {
                for name in ["Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI"] {
                    let h = HSTRING::from(name);
                    let (mut idx, mut exists) = (0u32, BOOL(0));
                    if coll.FindFamilyName(&h, &mut idx, &mut exists).is_ok() && exists.as_bool() {
                        return h;
                    }
                }
            }
        }
        HSTRING::from("Segoe UI")
    }
}

fn text_format(
    dw: &IDWriteFactory,
    family: &HSTRING,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("tr-TR"))?;
        f.SetTextAlignment(align)?;
        // Centre inside the layout box using the font's full line height (ascent + descent), so
        // descenders of g/ğ/ş/ç always have room as long as the box is at least one line tall.
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    }
}

fn create_rt(d2d: &ID2D1Factory, hw: bool) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
    unsafe {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: if hw { D2D1_RENDER_TARGET_TYPE_DEFAULT } else { D2D1_RENDER_TARGET_TYPE_SOFTWARE },
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 0.0,
            dpiY: 0.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = d2d.CreateDCRenderTarget(&props)?;
        // ClearType needs an opaque background; on a layered window it would fringe.
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = rt.CreateSolidColorBrush(&white(1.0), None)?;
        Ok((rt, brush))
    }
}

fn primary_monitor() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

impl App {
    fn new(hwnd: HWND) -> Result<App> {
        unsafe {
            let hw = std::env::var_os("ADACIK_D2D_HW").is_some_and(|v| v == "1");
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let family = pick_family(&dw);
            let fmt_clock = text_format(&dw, &family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let fmt_small = text_format(&dw, &family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            let (rt, brush) = create_rt(&d2d, hw)?;
            let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
            let surf = Surface::new((CLOSED.0 * scale).ceil() as i32, (CLOSED.1 * scale).ceil() as i32)?;
            let mut app = App {
                hwnd,
                scale,
                monitor: primary_monitor(),
                hw,
                d2d,
                dw,
                rt,
                brush,
                family,
                fmt_clock,
                fmt_small,
                panel: None,
                surf,
                open: 0.0,
                anim: None,
                hover: false,
                tracking: false,
                focused: false,
                btn_hover: false,
                btn_down: false,
                text: Vec::new(),
                caret: 0,
                label: Vec::new(),
                clock: [0; 5],
                battery: None,
            };
            app.rt.SetDpi(scale * 96.0, scale * 96.0);
            app.refresh_clock();
            app.refresh_battery();
            app.arm_clock_timer();
            // Battery: notified on every percent change and on AC/DC switches; no polling.
            let h = HANDLE(hwnd.0);
            let _ = RegisterPowerSettingNotification(h, &GUID_BATTERY_PERCENTAGE_REMAINING, DEVICE_NOTIFY_WINDOW_HANDLE);
            let _ = RegisterPowerSettingNotification(h, &GUID_ACDC_POWER_SOURCE, DEVICE_NOTIFY_WINDOW_HANDLE);
            Ok(app)
        }
    }

    // ---- data ----

    fn refresh_clock(&mut self) -> bool {
        let t = unsafe { GetLocalTime() };
        let d = |n: u16| b'0' as u16 + n;
        let c = [d(t.wHour / 10), d(t.wHour % 10), ':' as u16, d(t.wMinute / 10), d(t.wMinute % 10)];
        let changed = c != self.clock;
        self.clock = c;
        changed
    }

    /// One-shot timer to the next minute boundary (+30 ms so we land after the tick, not before it).
    fn arm_clock_timer(&self) {
        let t = unsafe { GetLocalTime() };
        let ms = 60_000 - (t.wSecond as u32 * 1000 + t.wMilliseconds as u32) + 30;
        unsafe { SetTimer(Some(self.hwnd), TIMER_CLOCK, ms, None) };
    }

    fn refresh_battery(&mut self) -> bool {
        let mut s = SYSTEM_POWER_STATUS::default();
        let b = if unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.BatteryLifePercent <= 100 && s.BatteryFlag & 128 == 0 {
            Some((s.BatteryLifePercent, s.ACLineStatus == 1))
        } else {
            None
        };
        let changed = b != self.battery;
        self.battery = b;
        changed
    }

    // ---- geometry ----

    fn logical_size(&self) -> (f32, f32) {
        (lerp(CLOSED.0, OPEN.0, self.open), lerp(CLOSED.1, OPEN.1, self.open))
    }

    fn pixel_size(&self) -> (i32, i32) {
        let (w, h) = self.logical_size();
        ((w * self.scale).round() as i32, (h * self.scale).round() as i32)
    }

    /// Offset that maps open-panel layout coordinates to the current (possibly animating) window.
    fn panel_origin(&self) -> (f32, f32) {
        let (pw, _) = self.pixel_size();
        ((pw as f32 / self.scale - OPEN.0) / 2.0, 0.0)
    }

    fn interactive(&self) -> bool {
        self.open > 0.95
    }

    fn mouse_logical(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xffff) as i16 as f32 / self.scale;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32 / self.scale;
        let (ox, oy) = self.panel_origin();
        (x - ox, y - oy)
    }

    // ---- animation ----

    fn animate_to(&mut self, target: f32) {
        if (self.open - target).abs() < f32::EPSILON && self.anim.is_none() {
            return;
        }
        if target > 0.0 {
            self.ensure_panel();
        }
        self.anim = Some(Anim { from: self.open, to: target, start: Instant::now() });
    }

    /// Advances the running animation; returns true while more frames are needed.
    fn tick(&mut self) -> bool {
        let Some(a) = &self.anim else { return false };
        let t = (a.start.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).min(1.0);
        self.open = lerp(a.from, a.to, ease_out(t));
        let done = t >= 1.0;
        if done {
            self.open = a.to;
            self.anim = None;
            if self.open == 0.0 {
                self.release_panel();
            }
        }
        self.render();
        !done
    }

    fn ensure_panel(&mut self) {
        if self.panel.is_none() {
            let f = |w, s, a| text_format(&self.dw, &self.family, w, s, a);
            let res = (|| {
                Ok::<_, windows::core::Error>(PanelRes {
                    big: f(DWRITE_FONT_WEIGHT_SEMI_BOLD, 22.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                    input: f(DWRITE_FONT_WEIGHT_NORMAL, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                    button: f(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.5, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                    caption: f(DWRITE_FONT_WEIGHT_NORMAL, 15.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                    small: f(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                })
            })();
            self.panel = res.ok();
        }
        // Grow the DIB once to the open size so frames never reallocate mid-animation.
        let (w, h) = ((OPEN.0 * self.scale).ceil() as i32, (OPEN.1 * self.scale).ceil() as i32);
        if self.surf.w < w || self.surf.h < h {
            let _ = self.surf.resize(w, h);
        }
    }

    /// Panel closed: give back the open-size DIB and the panel-only text formats.
    fn release_panel(&mut self) {
        self.panel = None;
        let (w, h) = self.pixel_size();
        if self.surf.w != w || self.surf.h != h {
            let _ = self.surf.resize(w, h);
        }
    }

    // ---- input ----

    fn on_mouse_move(&mut self, lp: LPARAM) {
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        if !self.hover {
            self.hover = true;
            self.animate_to(1.0);
        }
        let (x, y) = self.mouse_logical(lp);
        // The system decides whether a click may take the foreground *before* it asks us
        // (WM_MOUSEACTIVATE), based on WS_EX_NOACTIVATE. So the style is lifted only while the
        // pointer is over the text box: that click activates like any normal click, every other
        // click on the island stays non-activating.
        self.set_noactivate(!(self.interactive() && contains(BOX, x, y)));
        let over = self.interactive() && contains(BTN, x, y);
        if over != self.btn_hover {
            self.btn_hover = over;
            self.render();
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking = false;
        // A leave can be reported while the window is being resized under a stationary cursor;
        // trust the actual cursor position rather than the notification alone.
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() && unsafe { WindowFromPoint(pt) } == self.hwnd {
            return;
        }
        self.hover = false;
        self.btn_hover = false;
        self.set_noactivate(true);
        if !self.focused {
            self.animate_to(0.0);
        } else {
            self.render();
        }
    }

    fn on_lbutton_down(&mut self, lp: LPARAM) {
        if !self.interactive() {
            return;
        }
        let (x, y) = self.mouse_logical(lp);
        if contains(BOX, x, y) {
            self.focus();
            self.caret = self.caret_from_x(x - BOX.left - BOX_PAD_X + self.scroll_x());
            self.render();
        } else if contains(BTN, x, y) {
            self.btn_down = true;
            unsafe { SetCapture(self.hwnd) };
            self.render();
        }
    }

    fn on_lbutton_up(&mut self, lp: LPARAM) {
        if !self.btn_down {
            return;
        }
        self.btn_down = false;
        let _ = unsafe { ReleaseCapture() };
        let (x, y) = self.mouse_logical(lp);
        if contains(BTN, x, y) {
            self.submit();
        }
        self.render();
    }

    /// The window is WS_EX_NOACTIVATE so hovering/clicking the island never steals focus from the
    /// user's app. Normally the text box gets focus from the click itself (see on_mouse_move and
    /// WM_MOUSEACTIVATE); this is the fallback if that click did not make us the foreground window.
    fn focus(&mut self) {
        if unsafe { GetForegroundWindow() } == self.hwnd {
            self.focused = true;
            return;
        }
        unsafe {
            self.set_noactivate(false);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            self.set_noactivate(true);
            self.focused = GetForegroundWindow() == self.hwnd;
        }
    }

    fn set_noactivate(&self, on: bool) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let flag = WS_EX_NOACTIVATE.0 as isize;
            let new = if on { ex | flag } else { ex & !flag };
            if new != ex {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, new);
            }
        }
    }

    fn cursor_in_box(&self) -> bool {
        if !self.interactive() {
            return false;
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let (ox, oy) = self.panel_origin();
        contains(BOX, pt.x as f32 / self.scale - ox, pt.y as f32 / self.scale - oy)
    }

    fn blur(&mut self) {
        if !self.focused {
            return;
        }
        self.focused = false;
        if !self.hover {
            self.animate_to(0.0);
        } else {
            self.render();
        }
    }

    fn submit(&mut self) {
        self.label = self.text.clone();
    }

    fn on_char(&mut self, ch: u16) {
        if !self.focused {
            return;
        }
        match ch {
            0x08 => {
                if self.caret > 0 {
                    let mut start = self.caret - 1;
                    if start > 0 && is_low_surrogate(self.text[start]) && is_high_surrogate(self.text[start - 1]) {
                        start -= 1;
                    }
                    self.text.drain(start..self.caret);
                    self.caret = start;
                }
            }
            0x0D => self.submit(),
            0x1B => return self.blur(),
            c if c < 0x20 || c == 0x7F => return,
            c => {
                self.text.insert(self.caret, c);
                self.caret += 1;
            }
        }
        self.render();
    }

    fn on_key_down(&mut self, vk: u16) -> bool {
        if !self.focused {
            return false;
        }
        let n = self.text.len();
        match VIRTUAL_KEY(vk) {
            VK_LEFT if self.caret > 0 => {
                self.caret -= 1;
                if self.caret > 0 && is_low_surrogate(self.text[self.caret]) {
                    self.caret -= 1;
                }
            }
            VK_RIGHT if self.caret < n => {
                self.caret += 1;
                if self.caret < n && is_low_surrogate(self.text[self.caret]) {
                    self.caret += 1;
                }
            }
            VK_HOME => self.caret = 0,
            VK_END => self.caret = n,
            VK_DELETE if self.caret < n => {
                let mut end = self.caret + 1;
                if end < n && is_low_surrogate(self.text[end]) {
                    end += 1;
                }
                self.text.drain(self.caret..end);
            }
            _ => return false,
        }
        self.render();
        true
    }

    // ---- text box helpers ----

    fn input_layout(&self) -> Option<IDWriteTextLayout> {
        let p = self.panel.as_ref()?;
        unsafe { self.dw.CreateTextLayout(&self.text, &p.input, 10_000.0, BOX.bottom - BOX.top).ok() }
    }

    fn caret_x(&self) -> f32 {
        let Some(l) = self.input_layout() else { return 0.0 };
        let (mut x, mut y) = (0.0, 0.0);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe { l.HitTestTextPosition(self.caret as u32, false, &mut x, &mut y, &mut m) }.map(|_| x).unwrap_or(0.0)
    }

    /// Horizontal scroll that keeps the caret inside the box when the text is wider than it.
    fn scroll_x(&self) -> f32 {
        let inner = BOX.right - BOX.left - 2.0 * BOX_PAD_X;
        (self.caret_x() - inner).max(0.0)
    }

    fn caret_from_x(&self, x: f32) -> usize {
        let Some(l) = self.input_layout() else { return self.text.len() };
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { l.HitTestPoint(x, 1.0, &mut trailing, &mut inside, &mut m) }.is_err() {
            return self.text.len();
        }
        let pos = m.textPosition as usize + if trailing.as_bool() { m.length as usize } else { 0 };
        pos.min(self.text.len())
    }

    // ---- drawing ----

    fn fill_round(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush);
        }
    }

    fn text(&self, s: &[u16], f: &IDWriteTextFormat, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.DrawText(s, f, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Small battery glyph + "%NN" right-aligned against `right`, vertically centred on `cy`.
    fn draw_battery(&self, right: f32, cy: f32, a: f32) {
        let Some((pct, charging)) = self.battery else { return };
        let col = if charging {
            GREEN
        } else if pct <= 20 {
            RED
        } else {
            (1.0, 1.0, 1.0)
        };
        let s: Vec<u16> = format!("%{pct}").encode_utf16().collect();
        let text_r = rect(right - 40.0, cy - 10.0, right, cy + 10.0);
        self.text(&s, &self.fmt_small, text_r, rgba(col, a));
        // Body 20x10, nub 2x4, fill proportional to charge.
        let bx = right - 40.0 - 6.0 - 22.0;
        let body = rect(bx, cy - 5.0, bx + 20.0, cy + 5.0);
        unsafe {
            self.brush.SetColor(&white(0.45 * a));
            let rr = D2D1_ROUNDED_RECT { rect: body, radiusX: 2.5, radiusY: 2.5 };
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);
        }
        self.fill_round(rect(body.right + 0.5, cy - 2.0, body.right + 2.0, cy + 2.0), 0.75, white(0.45 * a));
        let w = (16.0 * pct as f32 / 100.0).max(1.5);
        self.fill_round(rect(body.left + 2.0, body.top + 2.0, body.left + 2.0 + w, body.bottom - 2.0), 1.0, rgba(col, a));
    }

    fn draw_closed(&self, w: f32, h: f32, a: f32) {
        let cy = h / 2.0;
        self.text(&self.clock, &self.fmt_clock, rect(16.0, 0.0, w / 2.0, h), white(a));
        self.draw_battery(w - 14.0, cy, a);
    }

    fn draw_panel(&self, p: &PanelRes, a: f32) {
        let (ox, oy) = self.panel_origin();
        let o = |r: D2D_RECT_F| offset(r, ox, oy);

        // Header: large clock + battery.
        self.text(&self.clock, &p.big, o(rect(PAD, 12.0, 200.0, 48.0)), white(a));
        self.draw_battery(ox + OPEN.0 - PAD, oy + 30.0, a);

        // Text box.
        let bx = o(BOX);
        self.fill_round(bx, 9.0, white(0.08 * a));
        unsafe {
            let c = if self.focused { rgba(ACCENT, a) } else { white(0.16 * a) };
            self.brush.SetColor(&c);
            let rr = D2D1_ROUNDED_RECT { rect: rect(bx.left + 0.5, bx.top + 0.5, bx.right - 0.5, bx.bottom - 0.5), radiusX: 9.0, radiusY: 9.0 };
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);
        }
        let inner = rect(bx.left + BOX_PAD_X, bx.top, bx.right - BOX_PAD_X, bx.bottom);
        unsafe { self.rt.PushAxisAlignedClip(&inner, D2D1_ANTIALIAS_MODE_ALIASED) };
        if self.text.is_empty() && !self.focused {
            let hint: Vec<u16> = "Bir şey yazın…".encode_utf16().collect();
            self.text(&hint, &p.input, inner, white(0.38 * a));
        } else if let Some(layout) = self.input_layout() {
            let sx = self.scroll_x();
            unsafe {
                self.brush.SetColor(&white(a));
                self.rt.DrawTextLayout(Vector2 { X: inner.left - sx, Y: inner.top }, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            if self.focused {
                // Steady caret: blinking would need a periodic timer, i.e. wake-ups while idle.
                let cx = (inner.left + self.caret_x() - sx).round();
                self.fill_round(rect(cx, inner.top + 9.0, cx + 1.5, inner.bottom - 9.0), 0.0, rgba(ACCENT, a));
            }
        }
        unsafe { self.rt.PopAxisAlignedClip() };

        // Button.
        let br = o(BTN);
        let k = if self.btn_down { 0.82 } else if self.btn_hover { 1.08 } else { 1.0 };
        let c = (f32::min(ACCENT.0 * k, 1.0), f32::min(ACCENT.1 * k, 1.0), f32::min(ACCENT.2 * k, 1.0));
        self.fill_round(br, 9.0, rgba(c, a));
        let lbl: Vec<u16> = "Göster".encode_utf16().collect();
        self.text(&lbl, &p.button, br, rgba(ON_ACCENT, a));

        // Label output.
        let out = o(rect(PAD, 116.0, OPEN.0 - PAD, 182.0));
        self.fill_round(out, 12.0, white(0.05 * a));
        let cap: Vec<u16> = "Etiket".encode_utf16().collect();
        self.text(&cap, &p.small, rect(out.left + 14.0, out.top + 6.0, out.right - 14.0, out.top + 26.0), white(0.55 * a));
        if self.label.is_empty() {
            let s: Vec<u16> = "Henüz yok — kutuya yazıp Göster'e basın".encode_utf16().collect();
            self.text(&s, &p.caption, rect(out.left + 14.0, out.top + 26.0, out.right - 14.0, out.bottom - 6.0), white(0.38 * a));
        } else {
            self.text(&self.label, &p.caption, rect(out.left + 14.0, out.top + 26.0, out.right - 14.0, out.bottom - 6.0), white(a));
        }
    }

    fn render(&mut self) {
        let (pw, ph) = self.pixel_size();
        if pw > self.surf.w || ph > self.surf.h {
            let _ = self.surf.resize(pw, ph);
        }
        let (w, h) = (pw as f32 / self.scale, ph as f32 / self.scale);
        unsafe {
            let sub = RECT { left: 0, top: 0, right: pw, bottom: ph };
            if self.rt.BindDC(self.surf.dc, &sub).is_err() {
                return;
            }
            self.rt.BeginDraw();
            self.rt.Clear(Some(&D2D1_COLOR_F::default()));
            let radius = lerp(CLOSED.1 / 2.0, OPEN_RADIUS, self.open).min(h / 2.0);
            self.fill_round(rect(0.0, 0.0, w, h), radius, rgba(BG, 1.0));

            self.rt.PushAxisAlignedClip(&rect(0.0, 0.0, w, h), D2D1_ANTIALIAS_MODE_ALIASED);
            let closed_a = (1.0 - self.open * 2.5).clamp(0.0, 1.0);
            if closed_a > 0.0 {
                self.draw_closed(w, h, closed_a);
            }
            let panel_a = ((self.open - 0.55) / 0.45).clamp(0.0, 1.0);
            if panel_a > 0.0 {
                if let Some(p) = &self.panel {
                    self.draw_panel(p, panel_a);
                }
            }
            self.rt.PopAxisAlignedClip();

            if let Err(e) = self.rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    if let Ok((rt, brush)) = create_rt(&self.d2d, self.hw) {
                        self.rt = rt;
                        self.brush = brush;
                        self.rt.SetDpi(self.scale * 96.0, self.scale * 96.0);
                    }
                }
                return;
            }

            let m = self.monitor;
            let dst = POINT { x: m.left + (m.right - m.left - pw) / 2, y: m.top + (TOP_GAP * self.scale).round() as i32 };
            let size = SIZE { cx: pw, cy: ph };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&dst), Some(&size), Some(self.surf.dc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    fn on_dpi_or_display_change(&mut self) {
        self.scale = unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0;
        self.monitor = primary_monitor();
        unsafe { self.rt.SetDpi(self.scale * 96.0, self.scale * 96.0) };
        let (pw, ph) = self.pixel_size();
        let _ = self.surf.resize(pw.max(1), ph.max(1));
        if self.panel.is_some() {
            self.ensure_panel();
        }
        self.render();
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_TIMER if wp.0 == TIMER_CLOCK => {
                let c = self.refresh_clock();
                let b = self.refresh_battery();
                self.arm_clock_timer();
                if (c || b) && self.anim.is_none() {
                    self.render();
                }
            }
            WM_POWERBROADCAST => {
                if (wp.0 as u32 == PBT_POWERSETTINGCHANGE || wp.0 as u32 == PBT_APMPOWERSTATUSCHANGE) && self.refresh_battery() && self.anim.is_none() {
                    self.render();
                }
                return Some(LRESULT(1));
            }
            WM_MOUSEMOVE => self.on_mouse_move(lp),
            WM_MOUSELEAVE => self.on_mouse_leave(),
            WM_LBUTTONDOWN => self.on_lbutton_down(lp),
            WM_LBUTTONUP => self.on_lbutton_up(lp),
            // Spike-only exit: Shift (MK_SHIFT = 4) + right click on the island.
            WM_RBUTTONUP if wp.0 & 0x0004 != 0 => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            // Clicks on the island never activate it, except a click into the text box (whose
            // WS_EX_NOACTIVATE was already lifted in on_mouse_move).
            WM_MOUSEACTIVATE => {
                if self.cursor_in_box() {
                    return Some(LRESULT(MA_ACTIVATE as isize));
                }
                return Some(LRESULT(MA_NOACTIVATE as isize));
            }
            WM_SETCURSOR => {
                if self.cursor_in_box() {
                    unsafe { SetCursor(LoadCursorW(None, IDC_IBEAM).ok()) };
                    return Some(LRESULT(1));
                }
                return None;
            }
            WM_CHAR => self.on_char(wp.0 as u16),
            WM_KEYDOWN => {
                if !self.on_key_down(wp.0 as u16) {
                    return None;
                }
            }
            WM_ACTIVATE => {
                if wp.0 & 0xffff == WA_INACTIVE as usize {
                    self.blur();
                } else {
                    if !self.focused {
                        self.focused = true;
                        self.render();
                    }
                }
                return None; // DefWindowProc sets keyboard focus to us
            }
            WM_KILLFOCUS => self.blur(),
            WM_DPICHANGED | WM_DISPLAYCHANGE => self.on_dpi_or_display_change(),
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn is_high_surrogate(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}
fn is_low_surrogate(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // try_borrow_mut: some calls made while handling a message (SetForegroundWindow, SetCapture) send
    // messages back synchronously; those re-entrant ones go to DefWindowProc instead of panicking.
    let r = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().and_then(|app| app.handle(msg, wp, lp))));
    match r {
        Some(res) => res,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.borrow_mut().as_mut().map(f))
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("AdacikSpikeD2D");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Adacık"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )?;
        let app = App::new(hwnd)?;
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| a.render());
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        loop {
            let animating = with_app(|a| a.anim.is_some()).unwrap_or(false);
            if animating {
                // Drain input, draw one frame, then wait for the next DWM composition (vsync). This
                // loop only runs for the ~300 ms of an animation; afterwards we block in GetMessageW.
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                with_app(|a| a.tick());
                if DwmFlush().is_err() {
                    // No composition (e.g. display off): don't spin, fall back to the system tick.
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
            } else {
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}
