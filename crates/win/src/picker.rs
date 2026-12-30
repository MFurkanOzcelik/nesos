//! Colour picker from the screen (app.js `doPick` + capture.js "pick" mode).
//!
//! Electron froze the screen into an image, showed it in a full-screen window with a magnifier
//! and read the clicked pixel. Same here with plain GDI: one `BitBlt` of the monitor under the
//! cursor into a DIB, a topmost popup that paints that frozen copy, and an 11 x 11 pixel loupe
//! (14x zoom) that follows the cursor. Event driven: the picker thread sleeps in `GetMessageW` and
//! repaints only the two loupe rectangles a mouse move or arrow key touches. Everything (the
//! monitor-sized DIB is the big part: 8 MB at 1920 x 1080) is freed when the picker closes.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BeginPaint, BitBlt, CAPTUREBLT, CLEARTYPE_QUALITY,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateRoundRectRgn, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, GdiFlush, GetDC, GetMonitorInfoW,
    GetTextExtentPoint32W, HBITMAP, HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectClipRgn, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW,
    SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, WA_INACTIVE,
    WM_ACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use adacik_core::say;

/// Loupe: 11 x 11 source pixels shown 14x, plus the 32 px strip with the colour code (CSS px).
const N: i32 = 11;
const ZOOM: f64 = 14.0;
const STRIP: f64 = 32.0;
/// Distance between the cursor and the loupe (capture.js: 22).
const OFFSET: f64 = 22.0;

/// Starts the picker on its own thread. `done` gets `Some(0xRRGGBB)` for a picked pixel and
/// `None` when the user cancelled (Esc, right click, another window came to the front); it runs on
/// the picker thread. Returns false when the thread could not start (then `done` never runs).
pub fn pick_color(done: impl FnOnce(Option<u32>) + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("adacik-pick".into())
        .stack_size(256 * 1024)
        // SAFETY: `run` only touches windows and GDI objects it creates on this thread.
        .spawn(move || done(unsafe { run() }))
        .is_ok()
}

struct Picker {
    w: i32,
    h: i32,
    scale: f64,
    /// The frozen screen (with the hint drawn into it), selected into `mem`.
    mem: HDC,
    bits: *mut u8,
    /// Loupe image, redrawn on every move.
    lmem: HDC,
    lbits: *mut u8,
    lw: i32,
    lh: i32,
    cell: i32,
    font: HFONT,
    bold: HFONT,
    px: i32,
    py: i32,
    active: bool,
    done: bool,
    result: Option<u32>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A top-down 32 bpp DIB; returns the bitmap and its pixel pointer.
pub(crate) unsafe fn dib(hdc: HDC, w: i32, h: i32) -> (HBITMAP, *mut u8) {
    let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { std::mem::zeroed() }
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, 0, 0) };
    (bmp, bits as *mut u8)
}

pub(crate) unsafe fn font(px: f64, weight: u32) -> HFONT {
    let face: Vec<u16> = "Segoe UI Variable Text\0".encode_utf16().collect();
    unsafe {
        CreateFontW(-(px.round() as i32), 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr())
    }
}

fn class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| {
        let name: Vec<u16> = "AdacikColorPicker\0".encode_utf16().collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            // SAFETY: module handle of this executable; IDC_CROSS is a system cursor.
            hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
            hCursor: unsafe { LoadCursorW(0, IDC_CROSS) },
            lpszClassName: name.as_ptr(),
            // SAFETY: plain C struct, the remaining fields are valid zeroed.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: the class name lives in the static for the rest of the process.
        unsafe { RegisterClassExW(&wc) };
        name
    })
}

unsafe fn run() -> Option<u32> {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let r = mi.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);

        // Freeze the screen first (the island hid itself before asking for the picker).
        let screen = GetDC(0);
        let mem = CreateCompatibleDC(screen);
        let (bmp, bits) = dib(screen, w, h);
        if bmp == 0 || bits.is_null() {
            DeleteDC(mem);
            ReleaseDC(0, screen);
            return None;
        }
        let old = SelectObject(mem, bmp as HGDIOBJ);
        BitBlt(mem, 0, 0, w, h, screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
        GdiFlush();

        let class = class_name();
        let title = wide(say!("Renk seçici\0", "Colour picker\0"));
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            r.left,
            r.top,
            w,
            h,
            0,
            0,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        );
        if hwnd == 0 {
            SelectObject(mem, old);
            DeleteObject(bmp as HGDIOBJ);
            DeleteDC(mem);
            ReleaseDC(0, screen);
            return None;
        }
        let scale = GetDpiForWindow(hwnd).max(96) as f64 / 96.0;
        let cell = (ZOOM * scale).round() as i32;
        let lw = cell * N;
        let lh = lw + (STRIP * scale).round() as i32;
        let lmem = CreateCompatibleDC(screen);
        let (lbmp, lbits) = dib(screen, lw, lh);
        let lold = SelectObject(lmem, lbmp as HGDIOBJ);
        ReleaseDC(0, screen);

        let mut p = Box::new(Picker {
            w,
            h,
            scale,
            mem,
            bits,
            lmem,
            lbits,
            lw,
            lh,
            cell,
            font: font(13.0 * scale, 500),
            bold: font(13.0 * scale, 600),
            px: (pt.x - r.left).clamp(0, w - 1),
            py: (pt.y - r.top).clamp(0, h - 1),
            active: false,
            done: false,
            result: None,
        });
        p.draw_hint();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *p as *mut Picker as isize);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let result = p.result;
        SelectObject(lmem, lold);
        DeleteObject(lbmp as HGDIOBJ);
        DeleteDC(lmem);
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        DeleteObject(p.font as HGDIOBJ);
        DeleteObject(p.bold as HGDIOBJ);
        result
    }
}

/// Blends `rgb` with `alpha` over a BGRA pixel.
pub(crate) fn blend(px: &mut [u8], rgb: u32, alpha: f64) {
    let c = [(rgb & 0xff) as f64, ((rgb >> 8) & 0xff) as f64, ((rgb >> 16) & 0xff) as f64];
    for k in 0..3 {
        px[k] = (px[k] as f64 * (1.0 - alpha) + c[k] * alpha).round() as u8;
    }
}

/// Is (x, y) inside a rectangle of size w x h with corner radius r (coordinates relative to it)?
pub(crate) fn in_round_rect(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    let cx = if x < r { r } else if x >= w - r { w - r - 1 } else { x };
    let cy = if y < r { r } else if y >= h - r { h - r - 1 } else { y };
    let (dx, dy) = ((x - cx) as f64, (y - cy) as f64);
    dx * dx + dy * dy <= (r as f64 + 0.5) * (r as f64 + 0.5)
}

impl Picker {
    fn s(&self, v: f64) -> i32 {
        (v * self.scale).round() as i32
    }

    /// `#hint`: "Renk seçmek için tıkla · İnce ayar için ok tuşları · İptal için Esc" on a dark
    /// pill at the top. Drawn once into the frozen screen, so moving the loupe never repaints it.
    unsafe fn draw_hint(&mut self) {
        let parts: [(&str, bool); 6] = [
            (say!("Renk seçmek için ", "Pick a colour: "), false),
            (say!("tıkla", "click"), true),
            (say!(" · İnce ayar için ", " · Fine steps: "), false),
            (say!("ok tuşları", "arrow keys"), true),
            (say!(" · İptal için ", " · Cancel: "), false),
            ("Esc", true),
        ];
        unsafe {
            let mut widths = Vec::with_capacity(parts.len());
            let mut total = 0;
            let mut line_h = 0;
            for (t, b) in parts {
                SelectObject(self.mem, if b { self.bold } else { self.font } as HGDIOBJ);
                let wt = wide(t);
                let mut sz = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(self.mem, wt.as_ptr(), wt.len() as i32, &mut sz);
                widths.push(sz.cx);
                total += sz.cx;
                line_h = line_h.max(sz.cy);
            }
            let (pw, ph) = (total + self.s(32.0), line_h + self.s(16.0));
            let (x0, y0) = ((self.w - pw) / 2, self.s(18.0));
            let radius = ph / 2;
            let pixels = std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize);
            for y in 0..ph {
                for x in 0..pw {
                    let (sx, sy) = (x0 + x, y0 + y);
                    if sx < 0 || sy < 0 || sx >= self.w || sy >= self.h || !in_round_rect(x, y, pw, ph, radius) {
                        continue;
                    }
                    let o = ((sy * self.w + sx) * 4) as usize;
                    blend(&mut pixels[o..o + 4], 0x202024, 0.9);
                }
            }
            SetBkMode(self.mem, TRANSPARENT as i32);
            let mut x = x0 + self.s(16.0);
            let y = y0 + (ph - line_h) / 2;
            for ((t, b), wdt) in parts.iter().zip(widths) {
                SelectObject(self.mem, if *b { self.bold } else { self.font } as HGDIOBJ);
                // rgba(255,255,255,.9) over the pill, #fff for the bold parts
                SetTextColor(self.mem, if *b { 0xffffff } else { 0xe8e8e8 });
                let wt = wide(t);
                TextOutW(self.mem, x, y, wt.as_ptr(), wt.len() as i32);
                x += wdt;
            }
            GdiFlush();
        }
    }

    fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let o = ((y * self.w + x) * 4) as usize;
        // SAFETY: in bounds of the w x h DIB.
        let p = unsafe { std::slice::from_raw_parts(self.bits.add(o), 3) };
        Some(((p[2] as u32) << 16) | ((p[1] as u32) << 8) | p[0] as u32)
    }

    /// Top-left of the loupe: beside the cursor, flipped to the other side near an edge.
    fn loupe_rect(&self) -> RECT {
        let off = self.s(OFFSET);
        let x = if self.px + off + self.lw > self.w { self.px - off - self.lw } else { self.px + off };
        let y = if self.py + off + self.lh > self.h { self.py - off - self.lh } else { self.py + off };
        RECT { left: x, top: y, right: x + self.lw, bottom: y + self.lh }
    }

    /// The colour under the loupe's centre (the original's `color`, upper-case hex later).
    fn color(&self) -> u32 {
        self.pixel(self.px, self.py).unwrap_or(0)
    }

    /// Redraws the loupe image: the zoomed pixels, a faint grid, the centre cell outlined, and
    /// the colour code under it.
    unsafe fn paint_loupe(&self) {
        let (lw, lh, cell) = (self.lw, self.lh, self.cell);
        let px = unsafe { std::slice::from_raw_parts_mut(self.lbits, (lw * lh * 4) as usize) };
        let set = |px: &mut [u8], x: i32, y: i32, rgb: u32| {
            let o = ((y * lw + x) * 4) as usize;
            px[o] = rgb as u8;
            px[o + 1] = (rgb >> 8) as u8;
            px[o + 2] = (rgb >> 16) as u8;
            px[o + 3] = 255;
        };
        for j in 0..N {
            for i in 0..N {
                let c = self.pixel(self.px - N / 2 + i, self.py - N / 2 + j).unwrap_or(0);
                for y in j * cell..(j + 1) * cell {
                    for x in i * cell..(i + 1) * cell {
                        set(px, x, y, c);
                    }
                }
            }
        }
        // grid: rgba(255,255,255,.12), 1px
        for k in 1..N {
            let g = k * cell;
            for t in 0..lw {
                let o = ((t * lw + g) * 4) as usize;
                blend(&mut px[o..o + 4], 0xffffff, 0.12);
                let o = ((g * lw + t) * 4) as usize;
                blend(&mut px[o..o + 4], 0xffffff, 0.12);
            }
        }
        // centre cell: dark 1px ring outside, white 2px ring inside
        let c0 = (N / 2) * cell;
        let ring = |px: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32, wdt: i32, rgb: u32, a: f64| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let edge = x < x0 + wdt || x >= x1 - wdt || y < y0 + wdt || y >= y1 - wdt;
                    if edge && x >= 0 && y >= 0 && x < lw && y < lw {
                        let o = ((y * lw + x) * 4) as usize;
                        blend(&mut px[o..o + 4], rgb, a);
                    }
                }
            }
        };
        let one = self.s(1.0).max(1);
        ring(px, c0 - one, c0 - one, c0 + cell + one, c0 + cell + one, one, 0x000000, 0.6);
        ring(px, c0 + one, c0 + one, c0 + cell - one, c0 + cell - one, self.s(2.0).max(1), 0xffffff, 1.0);
        // strip: #111 with a swatch and the code
        for y in lw..lh {
            for x in 0..lw {
                set(px, x, y, 0x111111);
            }
        }
        let color = self.color();
        let (sw, sx) = (self.s(16.0), self.s(10.0));
        let sy = lw + (lh - lw - sw) / 2;
        let rr = self.s(5.0);
        for y in 0..sw {
            for x in 0..sw {
                if !in_round_rect(x, y, sw, sw, rr) {
                    continue;
                }
                set(px, sx + x, sy + y, color);
                // inset 1px rgba(255,255,255,.3)
                if !in_round_rect(x - one, y - one, sw - 2 * one, sw - 2 * one, (rr - one).max(0)) {
                    let o = (((sy + y) * lw + sx + x) * 4) as usize;
                    blend(&mut px[o..o + 4], 0xffffff, 0.3);
                }
            }
        }
        unsafe {
            GdiFlush();
            SelectObject(self.lmem, self.bold as HGDIOBJ);
            SetBkMode(self.lmem, TRANSPARENT as i32);
            SetTextColor(self.lmem, 0xffffff);
            let hex = wide(&hex_upper(color));
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(self.lmem, hex.as_ptr(), hex.len() as i32, &mut sz);
            TextOutW(self.lmem, sx + sw + self.s(8.0), lw + (lh - lw - sz.cy) / 2, hex.as_ptr(), hex.len() as i32);
        }
    }

    unsafe fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let rc = ps.rcPaint;
            BitBlt(hdc, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, self.mem, rc.left, rc.top, SRCCOPY);
            self.paint_loupe();
            let l = self.loupe_rect();
            let r = self.s(16.0) * 2;
            let rgn = CreateRoundRectRgn(l.left, l.top, l.right + 1, l.bottom + 1, r, r);
            SelectClipRgn(hdc, rgn);
            BitBlt(hdc, l.left, l.top, self.lw, self.lh, self.lmem, 0, 0, SRCCOPY);
            SelectClipRgn(hdc, 0);
            DeleteObject(rgn as HGDIOBJ);
            EndPaint(hwnd, &ps);
        }
    }

    unsafe fn move_to(&mut self, hwnd: HWND, x: i32, y: i32) {
        let before = self.loupe_rect();
        self.px = x.clamp(0, self.w - 1);
        self.py = y.clamp(0, self.h - 1);
        let after = self.loupe_rect();
        unsafe {
            InvalidateRect(hwnd, &before, 0);
            InvalidateRect(hwnd, &after, 0);
        }
    }

    unsafe fn finish(&mut self, hwnd: HWND, pick: bool) {
        // DestroyWindow deactivates the window on its way out, and WM_ACTIVATE would then
        // "cancel" the pick that is already being made.
        if self.done {
            return;
        }
        self.done = true;
        self.result = pick.then(|| self.color());
        unsafe { DestroyWindow(hwnd) };
    }
}

/// "#RRGGBB" (capture.js `toHex`, upper-case).
pub fn hex_upper(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xff_ffff)
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the Picker owned by `run` on this thread for as long as the
    // window lives (or 0 before it is set).
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Picker;
    if p.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, w, l) };
    }
    let p = unsafe { &mut *p };
    let (mx, my) = ((l & 0xffff) as i16 as i32, ((l >> 16) & 0xffff) as i16 as i32);
    unsafe {
        match msg {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                p.paint(hwnd);
                return 0;
            }
            WM_MOUSEMOVE => p.move_to(hwnd, mx, my),
            WM_LBUTTONDOWN => {
                p.move_to(hwnd, mx, my);
                p.finish(hwnd, true);
            }
            WM_RBUTTONDOWN => p.finish(hwnd, false),
            WM_KEYDOWN => {
                let step = if GetKeyState(VK_SHIFT as i32) < 0 { 10 } else { 1 };
                match w as u16 {
                    VK_ESCAPE => p.finish(hwnd, false),
                    VK_RETURN | VK_SPACE => p.finish(hwnd, true),
                    VK_LEFT => p.move_to(hwnd, p.px - step, p.py),
                    VK_RIGHT => p.move_to(hwnd, p.px + step, p.py),
                    VK_UP => p.move_to(hwnd, p.px, p.py - step),
                    VK_DOWN => p.move_to(hwnd, p.px, p.py + step),
                    _ => {}
                }
                return 0;
            }
            // Another window came to the front (Alt+Tab, Win key): give up rather than leave a
            // frozen full-screen copy on top of everything.
            WM_ACTIVATE => {
                if (w & 0xffff) as u32 == WA_INACTIVE {
                    if p.active {
                        p.finish(hwnd, false);
                    }
                } else {
                    p.active = true;
                }
            }
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_corners() {
        assert_eq!(hex_upper(0x0a0b0c), "#0A0B0C");
        assert!(in_round_rect(5, 5, 10, 10, 3));
        assert!(!in_round_rect(0, 0, 10, 10, 3));
        assert!(in_round_rect(0, 5, 10, 10, 3));
    }
}
