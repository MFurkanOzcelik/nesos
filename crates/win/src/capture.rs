//! Region capture: the screenshot and text-capture tiles (main.js `shot` + capture.js "shot" /
//! "ocr" modes).
//!
//! Electron froze the screen into an image, showed it full screen under a 42 % shade and let the
//! user drag a rectangle (a plain click takes the whole screen, Esc / right click cancels).
//! Same here with plain GDI, like the colour picker: one `BitBlt` of the monitor under the cursor,
//! a topmost popup showing that frozen copy, and a thread asleep in `GetMessageW` that repaints
//! only the rectangles a drag touches. Two monitor-sized DIBs (the frozen screen and its shaded
//! copy, 8 MB each at 1920 x 1080) live only while the overlay is up.
//!
//! What happens with the picked region also runs on this thread, after the overlay is hidden:
//! a screenshot is encoded (PNG), saved and put on the clipboard (owned by the overlay window,
//! destroyed afterwards: the data stays); text capture runs Windows OCR on it.

use std::sync::OnceLock;

use adacik_core::event::Pixels;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject,
    ETO_OPAQUE, EndPaint, ExcludeClipRect, ExtTextOutW, FillRect, GdiFlush, GetDC, GetMonitorInfoW,
    GetTextExtentPoint32W, HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectClipRgn, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT, TextOutW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOW,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, WA_INACTIVE, WM_ACTIVATE,
    WM_CONTEXTMENU, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::picker::{blend, dib, font, in_round_rect};
use adacik_core::say;

/// What the overlay is for: only the hint differs (capture.js).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Shot,
    Ocr,
}

/// A drag shorter than this (CSS px) is still a click (capture.js: `Math.hypot(...) < 4`), and a
/// region needs at least this size to count (`rect.w >= 4 && rect.h >= 4`).
const MIN_DRAG: f64 = 4.0;
/// `#shade` / the selection's box-shadow: rgba(0, 0, 0, .42).
const SHADE: f64 = 0.42;

/// Outcome of a screenshot (`shot` without a mode).
pub enum ShotOut {
    Cancelled,
    Failed(String),
    /// Saved to `path` (`Pictures\Nesos`) and put on the clipboard.
    Saved { path: String },
}

/// Outcome of text capture (`shot` with `mode: 'ocr'`): the text read, possibly empty.
pub enum TextOut {
    Cancelled,
    Failed(String),
    Text(String),
}

/// Lets the user pick a region and saves it as a screenshot: copied to the clipboard (PNG +
/// DIB) and written as `Pictures\Nesos\Screenshot <UTC stamp>.png`. `done` runs on the capture
/// thread. False when the thread could not start (then `done` never runs).
pub fn shoot(done: impl FnOnce(ShotOut) + Send + 'static) -> bool {
    spawn(move || {
        // SAFETY: `select` only touches windows and GDI objects it creates on this thread.
        let out = match unsafe { select(Mode::Shot) } {
            Picked::Cancelled => ShotOut::Cancelled,
            Picked::Failed => ShotOut::Failed(say!("Ekran yakalanamadı", "The screen could not be captured").into()),
            Picked::Region { px, hwnd } => {
                let r = save_shot(&px, hwnd);
                // SAFETY: our own (hidden) overlay window, destroyed on its own thread.
                unsafe { DestroyWindow(hwnd) };
                r
            }
        };
        done(out)
    })
}

/// Lets the user pick a region and reads its text with Windows OCR. `done` runs on the capture
/// thread. False when the thread could not start.
pub fn read_text(done: impl FnOnce(TextOut) + Send + 'static) -> bool {
    spawn(move || {
        // SAFETY: as in `shoot`.
        let out = match unsafe { select(Mode::Ocr) } {
            Picked::Cancelled => TextOut::Cancelled,
            Picked::Failed => TextOut::Failed(say!("Ekran yakalanamadı", "The screen could not be captured").into()),
            Picked::Region { px, hwnd } => {
                // SAFETY: our own (hidden) overlay window.
                unsafe { DestroyWindow(hwnd) };
                crate::ocr::winrt();
                TextOut::Text(crate::ocr::recognize(&px).unwrap_or_default())
            }
        };
        done(out)
    })
}

fn spawn(f: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("adacik-capture".into())
        // Room for WinRT (PNG encoder, OCR); pixel buffers live on the heap.
        .stack_size(512 * 1024)
        .spawn(f)
        .is_ok()
}

/// Encodes, saves and copies the region (main.js `writeImageToClipboard` + `Screenshot ...png`).
fn save_shot(px: &Pixels, owner: HWND) -> ShotOut {
    crate::ocr::winrt();
    let Some(png) = crate::img::encode_png(&px.rgba, px.w, px.h) else {
        return ShotOut::Failed(say!("PNG oluşturulamadı", "The PNG could not be made").into());
    };
    let dib = crate::clip::rgba_to_dib(&px.rgba, px.w, px.h);
    crate::clip::put_image(owner, &png, &dib);
    drop(dib);
    match crate::files::save_file_named(&adacik_core::shot::region_name(&crate::files::utc_stamp()), &png) {
        Some(p) => ShotOut::Saved { path: p.to_string_lossy().into_owned() },
        None => ShotOut::Failed(say!("Dosya yazılamadı", "The file could not be written").into()),
    }
}

enum Picked {
    Cancelled,
    Failed,
    /// The region (straight RGBA) and the overlay window, hidden but not destroyed yet (it owns
    /// the clipboard while the screenshot is put there).
    Region { px: Pixels, hwnd: HWND },
}

struct Overlay {
    w: i32,
    h: i32,
    scale: f64,
    /// The frozen screen and its shaded copy (hint drawn in), each selected into its DC.
    bright: HDC,
    bright_bits: *mut u8,
    dark: HDC,
    dark_bits: *mut u8,
    /// What the shaded copy held under the hint, put back once a drag starts (`.dragging #hint`).
    hint_rect: RECT,
    hint_bg: Vec<u8>,
    font: HFONT,
    bold: HFONT,
    small: HFONT,
    start: Option<(i32, i32)>,
    /// Physical pixels, normalised (left <= right).
    sel: Option<RECT>,
    dragging: bool,
    active: bool,
    done: bool,
    /// `None` cancelled; `Some(None)` the whole screen; `Some(Some(r))` that region.
    result: Option<Option<RECT>>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| {
        let name: Vec<u16> = "AdacikCapture\0".encode_utf16().collect();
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

unsafe fn select(mode: Mode) -> Picked {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return Picked::Failed;
        }
        let r = mi.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);

        // Freeze the screen first (the island hid itself before asking for the overlay).
        let screen = GetDC(0);
        let bright = CreateCompatibleDC(screen);
        let dark = CreateCompatibleDC(screen);
        let (bbmp, bbits) = dib(screen, w, h);
        let (dbmp, dbits) = dib(screen, w, h);
        let free = |screen: HDC| {
            DeleteObject(bbmp as HGDIOBJ);
            DeleteObject(dbmp as HGDIOBJ);
            DeleteDC(bright);
            DeleteDC(dark);
            ReleaseDC(0, screen);
        };
        if bbmp == 0 || dbmp == 0 || bbits.is_null() || dbits.is_null() {
            free(screen);
            return Picked::Failed;
        }
        let bold_old = SelectObject(bright, bbmp as HGDIOBJ);
        let dold = SelectObject(dark, dbmp as HGDIOBJ);
        BitBlt(bright, 0, 0, w, h, screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
        GdiFlush();
        let n = (w * h * 4) as usize;
        {
            let src = std::slice::from_raw_parts(bbits, n);
            let dst = std::slice::from_raw_parts_mut(dbits, n);
            let k = ((1.0 - SHADE) * 256.0).round() as u32;
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                d[0] = ((s[0] as u32 * k) >> 8) as u8;
                d[1] = ((s[1] as u32 * k) >> 8) as u8;
                d[2] = ((s[2] as u32 * k) >> 8) as u8;
                d[3] = 255;
            }
        }

        let class = class_name();
        let title = wide(if mode == Mode::Ocr { say!("Metin yakala\0", "Capture text\0") } else { say!("Ekran görüntüsü\0", "Screenshot\0") });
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
            SelectObject(bright, bold_old);
            SelectObject(dark, dold);
            free(screen);
            return Picked::Failed;
        }
        ReleaseDC(0, screen);
        let scale = GetDpiForWindow(hwnd).max(96) as f64 / 96.0;
        let mut o = Box::new(Overlay {
            w,
            h,
            scale,
            bright,
            bright_bits: bbits,
            dark,
            dark_bits: dbits,
            hint_rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            hint_bg: Vec::new(),
            font: font(13.0 * scale, 500),
            bold: font(13.0 * scale, 600),
            small: font(11.5 * scale, 500),
            start: None,
            sel: None,
            dragging: false,
            active: false,
            done: false,
            result: None,
        });
        o.draw_hint(mode);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *o as *mut Overlay as isize);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);

        let out = match o.result {
            None => None,
            Some(sel) => {
                let rc = sel.unwrap_or(RECT { left: 0, top: 0, right: w, bottom: h });
                Some(o.crop(rc))
            }
        };
        SelectObject(bright, bold_old);
        SelectObject(dark, dold);
        DeleteObject(bbmp as HGDIOBJ);
        DeleteObject(dbmp as HGDIOBJ);
        DeleteDC(bright);
        DeleteDC(dark);
        DeleteObject(o.font as HGDIOBJ);
        DeleteObject(o.bold as HGDIOBJ);
        DeleteObject(o.small as HGDIOBJ);
        match out {
            Some(px) => Picked::Region { px, hwnd },
            None => {
                DestroyWindow(hwnd);
                Picked::Cancelled
            }
        }
    }
}

impl Overlay {
    fn s(&self, v: f64) -> i32 {
        (v * self.scale).round() as i32
    }

    /// `#hint` at the top: drawn into the shaded copy, with what it covered kept aside so it can
    /// go away when a drag starts.
    unsafe fn draw_hint(&mut self, mode: Mode) {
        let first = if mode == Mode::Ocr { say!("Metni okumak için alanı ", "To read text, ") } else { say!("Seçmek için ", "To select, ") };
        let parts: [(&str, bool); 6] = [
            (first, false),
            (say!("sürükle", "drag"), true),
            (say!(" · Tüm ekran için ", " · Full screen: "), false),
            (say!("tıkla", "click"), true),
            (say!(" · İptal için ", " · Cancel: "), false),
            ("Esc", true),
        ];
        unsafe {
            let mut widths = Vec::with_capacity(parts.len());
            let mut total = 0;
            let mut line_h = 0;
            for (t, b) in parts {
                SelectObject(self.dark, if b { self.bold } else { self.font } as HGDIOBJ);
                let wt = wide(t);
                let mut sz = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(self.dark, wt.as_ptr(), wt.len() as i32, &mut sz);
                widths.push(sz.cx);
                total += sz.cx;
                line_h = line_h.max(sz.cy);
            }
            let (pw, ph) = (total + self.s(32.0), line_h + self.s(16.0));
            let (x0, y0) = (((self.w - pw) / 2).max(0), self.s(18.0));
            let (pw, ph) = (pw.min(self.w - x0), ph.min(self.h - y0));
            self.hint_rect = RECT { left: x0, top: y0, right: x0 + pw, bottom: y0 + ph };
            let pixels = std::slice::from_raw_parts_mut(self.dark_bits, (self.w * self.h * 4) as usize);
            self.hint_bg = Vec::with_capacity((pw * ph * 4) as usize);
            for y in y0..y0 + ph {
                let o = ((y * self.w + x0) * 4) as usize;
                self.hint_bg.extend_from_slice(&pixels[o..o + (pw * 4) as usize]);
            }
            let radius = ph / 2;
            for y in 0..ph {
                for x in 0..pw {
                    if in_round_rect(x, y, pw, ph, radius) {
                        let o = (((y0 + y) * self.w + x0 + x) * 4) as usize;
                        // rgba(32, 32, 36, .9)
                        blend(&mut pixels[o..o + 4], 0x202024, 0.9);
                    }
                }
            }
            SetBkMode(self.dark, TRANSPARENT as i32);
            let mut x = x0 + self.s(16.0);
            let y = y0 + (ph - line_h) / 2;
            for ((t, b), wdt) in parts.iter().zip(widths) {
                SelectObject(self.dark, if *b { self.bold } else { self.font } as HGDIOBJ);
                SetTextColor(self.dark, if *b { 0xffffff } else { 0xe8e8e8 });
                let wt = wide(t);
                TextOutW(self.dark, x, y, wt.as_ptr(), wt.len() as i32);
                x += wdt;
            }
            GdiFlush();
        }
    }

    /// The first drag hides the hint (`body.dragging #hint { opacity: 0 }`): what it covered in
    /// the shaded copy goes back.
    unsafe fn drop_hint(&mut self, hwnd: HWND) {
        if self.hint_bg.is_empty() {
            return;
        }
        let r = self.hint_rect;
        let row = ((r.right - r.left) * 4) as usize;
        unsafe {
            GdiFlush();
            let dst = std::slice::from_raw_parts_mut(self.dark_bits, (self.w * self.h * 4) as usize);
            for (j, y) in (r.top..r.bottom).enumerate() {
                let o = ((y * self.w + r.left) * 4) as usize;
                dst[o..o + row].copy_from_slice(&self.hint_bg[j * row..(j + 1) * row]);
            }
            InvalidateRect(hwnd, &r, 0);
        }
        self.hint_bg = Vec::new();
    }

    /// The size label (`#size`): "W × H" in device pixels, above the region's top-left corner.
    fn label(&self) -> Option<(RECT, Vec<u16>)> {
        let s = self.sel?;
        let text = wide(&format!("{} × {}", s.right - s.left, s.bottom - s.top));
        // SAFETY: measuring text on our own DC.
        let mut sz = SIZE { cx: 0, cy: 0 };
        unsafe {
            SelectObject(self.dark, self.small as HGDIOBJ);
            GetTextExtentPoint32W(self.dark, text.as_ptr(), text.len() as i32, &mut sz);
        }
        let (pw, ph) = (sz.cx + self.s(14.0), sz.cy + self.s(6.0));
        let x = s.left.clamp(0, (self.w - pw).max(0));
        let y = (s.top - self.s(26.0)).max(self.s(4.0));
        Some((RECT { left: x, top: y, right: x + pw, bottom: y + ph }, text))
    }

    /// Everything the selection draws (outline and label), for invalidation.
    fn extent(&self) -> Option<RECT> {
        let s = self.sel?;
        let t = self.s(2.0) + 1;
        let mut r = RECT { left: s.left - t, top: s.top - t, right: s.right + t, bottom: s.bottom + t };
        if let Some((l, _)) = self.label() {
            r.left = r.left.min(l.left);
            r.top = r.top.min(l.top);
            r.right = r.right.max(l.right);
            r.bottom = r.bottom.max(l.bottom);
        }
        Some(r)
    }

    /// The outline (`outline: 1.5px solid #fff`, outside the box) as four rectangles.
    fn outline(&self) -> Option<[RECT; 4]> {
        let s = self.sel?;
        let t = ((1.5 * self.scale).round() as i32).max(1);
        Some([
            RECT { left: s.left - t, top: s.top - t, right: s.right + t, bottom: s.top },
            RECT { left: s.left - t, top: s.bottom, right: s.right + t, bottom: s.bottom + t },
            RECT { left: s.left - t, top: s.top, right: s.left, bottom: s.bottom },
            RECT { left: s.right, top: s.top, right: s.right + t, bottom: s.bottom },
        ])
    }

    /// Paints without overdraw (no flicker): the shaded copy everywhere but the region, outline
    /// and label; the frozen screen inside the region; then the outline and the label.
    unsafe fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let rc = ps.rcPaint;
            let label = self.label();
            let outline = self.outline();
            if let Some(s) = self.sel {
                ExcludeClipRect(hdc, s.left, s.top, s.right, s.bottom);
            }
            if let Some(o) = &outline {
                for r in o {
                    ExcludeClipRect(hdc, r.left, r.top, r.right, r.bottom);
                }
            }
            if let Some((l, _)) = &label {
                ExcludeClipRect(hdc, l.left, l.top, l.right, l.bottom);
            }
            BitBlt(hdc, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, self.dark, rc.left, rc.top, SRCCOPY);
            SelectClipRgn(hdc, 0);
            if let Some(s) = self.sel {
                BitBlt(hdc, s.left, s.top, s.right - s.left, s.bottom - s.top, self.bright, s.left, s.top, SRCCOPY);
            }
            if let Some(o) = &outline {
                let white = CreateSolidBrush(0xffffff);
                for r in o {
                    FillRect(hdc, r, white);
                }
                DeleteObject(white as HGDIOBJ);
            }
            if let Some((l, text)) = &label {
                // rgba(20, 20, 22, .85) over the shade, flattened
                SelectObject(hdc, self.small as HGDIOBJ);
                SetBkColor(hdc, 0x1a1818);
                SetTextColor(hdc, 0xffffff);
                ExtTextOutW(
                    hdc,
                    l.left + self.s(7.0),
                    l.top + self.s(3.0),
                    ETO_OPAQUE,
                    l,
                    text.as_ptr(),
                    text.len() as u32,
                    std::ptr::null(),
                );
            }
            EndPaint(hwnd, &ps);
        }
    }

    unsafe fn set_sel(&mut self, hwnd: HWND, sel: Option<RECT>) {
        let before = self.extent();
        self.sel = sel;
        let after = self.extent();
        unsafe {
            if let Some(r) = before {
                InvalidateRect(hwnd, &r, 0);
            }
            if let Some(r) = after {
                InvalidateRect(hwnd, &r, 0);
            }
        }
    }

    unsafe fn moved(&mut self, hwnd: HWND, x: i32, y: i32) {
        let Some((sx, sy)) = self.start else { return };
        let (dx, dy) = ((x - sx) as f64, (y - sy) as f64);
        if !self.dragging && dx.hypot(dy) < MIN_DRAG * self.scale {
            return;
        }
        if !self.dragging {
            self.dragging = true;
            unsafe { self.drop_hint(hwnd) };
        }
        let (x, y) = (x.clamp(0, self.w), y.clamp(0, self.h));
        let r = RECT { left: sx.min(x), top: sy.min(y), right: sx.max(x), bottom: sy.max(y) };
        unsafe { self.set_sel(hwnd, Some(r)) };
    }

    /// The chosen region, or the whole screen for a click / a too-small drag.
    fn chosen(&self) -> Option<RECT> {
        let min = (MIN_DRAG * self.scale).round() as i32;
        self.sel.filter(|s| s.right - s.left >= min && s.bottom - s.top >= min)
    }

    unsafe fn finish(&mut self, hwnd: HWND, result: Option<Option<RECT>>) {
        // Hiding deactivates the window, and WM_ACTIVATE would then "cancel" the capture that is
        // already being made.
        if self.done {
            return;
        }
        self.done = true;
        self.result = result;
        unsafe {
            ReleaseCapture();
            ShowWindow(hwnd, SW_HIDE);
            PostQuitMessage(0);
        }
    }

    /// The region of the frozen screen as straight RGBA.
    fn crop(&self, r: RECT) -> Pixels {
        let (l, t) = (r.left.clamp(0, self.w), r.top.clamp(0, self.h));
        let (rr, b) = (r.right.clamp(l, self.w), r.bottom.clamp(t, self.h));
        let (w, h) = ((rr - l) as usize, (b - t) as usize);
        let mut rgba = Vec::with_capacity(w * h * 4);
        // SAFETY: in bounds of the w x h frozen DIB (flushed before the overlay showed).
        let src = unsafe { std::slice::from_raw_parts(self.bright_bits, (self.w * self.h * 4) as usize) };
        for y in t as usize..b as usize {
            let o = (y * self.w as usize + l as usize) * 4;
            for p in src[o..o + w * 4].chunks_exact(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        Pixels { w: w as u32, h: h as u32, rgba }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the Overlay owned by `select` on this thread while its message
    // loop runs (0 before and after).
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Overlay;
    if p.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, w, l) };
    }
    let o = unsafe { &mut *p };
    let (mx, my) = ((l & 0xffff) as i16 as i32, ((l >> 16) & 0xffff) as i16 as i32);
    unsafe {
        match msg {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                o.paint(hwnd);
                return 0;
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                o.start = Some((mx, my));
                o.set_sel(hwnd, None);
                return 0;
            }
            WM_MOUSEMOVE => {
                o.moved(hwnd, mx, my);
                return 0;
            }
            WM_LBUTTONUP => {
                if o.start.is_some() {
                    // a plain click (no drag) captures the whole screen
                    let r = o.chosen();
                    o.finish(hwnd, Some(r));
                }
                return 0;
            }
            WM_RBUTTONDOWN | WM_CONTEXTMENU => {
                o.finish(hwnd, None);
                return 0;
            }
            WM_KEYDOWN => {
                match w as u16 {
                    VK_ESCAPE => o.finish(hwnd, None),
                    VK_RETURN => {
                        let r = o.chosen();
                        o.finish(hwnd, Some(r));
                    }
                    _ => {}
                }
                return 0;
            }
            // Another window came to the front (Alt+Tab, Win key): give up rather than leave a
            // frozen full-screen copy on top of everything.
            WM_ACTIVATE => {
                if (w & 0xffff) as u32 == WA_INACTIVE {
                    if o.active {
                        o.finish(hwnd, None);
                    }
                } else {
                    o.active = true;
                }
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
