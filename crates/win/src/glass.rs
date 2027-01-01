//! Live glass behind the island: what lies under it, blurred, tinted, with a shadow.
//!
//! Slint's software renderer paints into a GDI surface, and a composition tree attached to that
//! same window is drawn over the surface, not under it. So the glass is a second window right below
//! the island: no pixels of its own (WS_EX_NOREDIRECTIONBITMAP), never focusable, never in the way
//! of the cursor. Windows' compositor does the blur (`HostBackdropBrush` is blurred already), so
//! this process needs no graphics device and no buffers for it.
//!
//! The window follows the island by itself (`follow`, called from the island's window procedure);
//! the UI only says where in the window its panes are (`shape`) and which colours it has (`look`).
//!
//! The island's pixels and the glass reach the screen on two different ways. The UI knows a step of
//! the animation before it draws it, so a glass moved right then was on screen a frame before or
//! after its content, now this way and now that: glass and shadow hopped under it. So a new shape
//! waits until the frame it belongs to has been drawn (`painted`).
//! Everything runs on the UI thread, which owns both windows.

use std::cell::RefCell;

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionColorGradientStop, CompositionEffectSourceParameter,
    CompositionLinearGradientBrush, CompositionMappingMode, CompositionRadialGradientBrush,
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, RectangleClip, SpriteVisual,
};
use windows::Win32::Foundation::{E_INVALIDARG, HWND};
use windows::Win32::Graphics::Direct2D::CLSID_D2D1Saturation;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows_core::{GUID, HSTRING, Interface, PCWSTR, Result, h, implement};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, HWND_NOTOPMOST,
    HWND_TOPMOST, IsWindowVisible, LWA_ALPHA, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::window::Hwnd;

/// How far the shadow reaches (logical pixels), its last visible trace, and how much of that it
/// lies lower than the shell. The Smooth shell's numbers, like `shade`: side by side the two are one
/// system.
const REACH: f32 = 34.0;
const FADED: f32 = 0.88;
const DROP: f32 = 0.18;
/// Where `shade` is sampled for the gradients; between two of them it is as good as straight.
const STEPS: [f32; 14] =
    [-0.12, -0.05, 0.0, 0.03, 0.065, 0.10, 0.14, 0.18, 0.22, 0.30, 0.39, 0.50, 0.65, FADED];

/// Darkness of the shadow at `u` reaches from its edge (inside is negative): a wide soft fall-off
/// and a tight one that makes the island touch what is under it.
fn shade(u: f32) -> f32 {
    let soft = (1.0 - (u + 0.12).clamp(0.0, 1.0)).powi(3) * 0.62;
    let tight = (1.0 - (u / 0.22).clamp(0.0, 1.0)).powi(2) * 0.30;
    soft + tight
}

/// Further than any window reaches.
const ALL: f32 = 1e5;

/// Room around the island's window for the shadow (physical pixels; the window holds no pixels, so
/// it costs nothing).
fn margin(scale: f32) -> i32 {
    (REACH * scale * (FADED + DROP)).ceil() as i32 + 1
}

/// Where the shell is, in physical pixels of the island's window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlassShape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Corner radii. The closed notch is square at the screen edge.
    pub top_r: f32,
    pub bottom_r: f32,
    pub opacity: f32,
    /// Physical pixels per logical one.
    pub scale: f32,
}

/// Colours of the glass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassLook {
    /// Only the wallpaper behind it, not the windows.
    pub wallpaper: bool,
    /// Tint at the top and the bottom, `0xRRGGBB`.
    pub top: u32,
    pub bottom: u32,
    /// How much of the tint covers the blur, 0..=1.
    pub strength: f32,
    pub dark: bool,
    /// How dark the shadow is, 0..=1 of the usual; none at 0.
    pub shadow: f32,
    /// The line on the edge: `0xRRGGBB`, and how much of it at the top and the bottom, 0..=1.
    pub rim: (u32, f32, f32),
}

/// The shadow, made of gradients: straight ones along the sides, round ones in the corners. A
/// blurred one (DropShadow) comes from a picture of the whole window that Windows makes anew for
/// every step, has a bell curve for a fall-off, and cannot follow the shape this exactly.
struct Shadow {
    /// Left, right, top, bottom.
    sides: [(SpriteVisual, CompositionLinearGradientBrush); 4],
    /// Top left, top right, bottom left, bottom right.
    corners: [(SpriteVisual, CompositionRadialGradientBrush, Vec<CompositionColorGradientStop>); 4],
    /// Every stop with its place in `STEPS`.
    stops: Vec<(CompositionColorGradientStop, usize)>,
}

/// The line of light on the glass's edge. A rounded geometry has one radius for all corners, so the
/// upper and the lower part are two outlines, each cut off where the other takes over.
struct Rim {
    parts: [RimPart; 2],
}

struct RimPart {
    line: CompositionRoundedRectangleGeometry,
    cut: RectangleClip,
    /// At the shell's top and bottom, wherever in the outline those are.
    stops: [CompositionColorGradientStop; 2],
}

/// The pieces of glass: the island's shell, then Claude's and the timer's bubble with their panels, and the
/// bubble of the resting island.
pub const PANES: usize = 6;

struct Glass {
    hwnd: isize,
    island: Hwnd,
    margin: i32,
    /// All shadows lie under all panes, or one would darken its neighbour's edge.
    shades: ContainerVisual,
    panes: ContainerVisual,
    /// Those that can be seen.
    parts: [Option<Pane>; PANES],
    compositor: Compositor,
    look: Option<GlassLook>,
    /// The shapes of the frame that is about to be drawn.
    next: [Option<GlassShape>; PANES],
    // The tree lives as long as its target, and the compositor as long as its queue.
    _target: DesktopWindowTarget,
    _queue: DispatcherQueueController,
}

struct Pane {
    shade: ContainerVisual,
    root: ContainerVisual,
    /// Outline of the glass, and the same one for `solid`.
    clips: [RectangleClip; 2],
    tint: SpriteVisual,
    stops: [CompositionColorGradientStop; 2],
    /// Under the blur: seen only where Windows gives no backdrop (energy saver).
    solid: CompositionColorBrush,
    backdrop: SpriteVisual,
    shadow: Shadow,
    rim: Rim,
    // `dark` and `wallpaper` of the look its backdrop was made for.
    behind: Option<(bool, bool)>,
}

thread_local! {
    static GLASS: RefCell<Option<Glass>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Glass) -> R) -> Option<R> {
    // try_borrow: moving our window can send messages that lead back here.
    GLASS.with(|g| g.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Makes the glass for the island's window. False (and nothing changes) when Windows cannot do it;
/// the island then keeps its opaque background.
pub fn attach_glass(island: Hwnd) -> bool {
    match Glass::new(island) {
        Ok(g) => {
            GLASS.with(|s| *s.borrow_mut() = Some(g));
            follow();
            true
        }
        Err(e) => {
            eprintln!("glass: {e}");
            false
        }
    }
}

/// Removes the glass and its window.
pub fn drop_glass() {
    if let Some(g) = GLASS.with(|s| s.borrow_mut().take()) {
        // SAFETY: a window this thread made; the composition target goes with `g`.
        unsafe { DestroyWindow(g.hwnd) };
    }
}

/// The outline of pane `i` (below [`PANES`]; 0 is the shell) in the frame the island draws next.
pub fn shape_glass(i: usize, s: GlassShape) {
    with(|g| {
        // SAFETY: plain query. A hidden island is not painted, so nothing would come to take it.
        if unsafe { IsWindowVisible(g.hwnd) } == 0 {
            report("shape", g.shape(i, s));
        } else {
            g.next[i] = Some(s);
        }
    });
}

/// Right before the island draws. While the shell moves, a frame starts right after Windows has
/// composed the last one: its pixels and its glass then have the whole interval to arrive in, and
/// are not split over two. (Waiting after the frame instead held the glass's new shape back, which
/// leaves from this thread's message queue: every other frame was lost, and they were split again.)
pub(crate) fn before_paint() {
    if with(|g| g.next.iter().any(Option::is_some)) == Some(true) {
        // SAFETY: plain call; waits (without spinning) for at most one frame of the screen.
        unsafe { DwmFlush() };
    }
}

/// Right after the island's pixels went out.
pub(crate) fn painted() {
    with(|g| {
        for i in 0..PANES {
            if let Some(s) = g.next[i].take() {
                report("shape", g.shape(i, s));
            }
        }
    });
}

pub fn look_glass(l: GlassLook) {
    with(|g| report("look", g.look(l)));
}

/// Keeps the glass window right below the island: same place, same topmost state, shown together.
pub(crate) fn follow() {
    with(|g| g.place());
}

fn report(what: &str, r: Result<()>) {
    if let Err(e) = r {
        eprintln!("glass {what}: {e}");
    }
}

fn color(rgb: u32, a: f32) -> Color {
    Color { A: (a.clamp(0.0, 1.0) * 255.0).round() as u8, R: (rgb >> 16) as u8, G: (rgb >> 8) as u8, B: rgb as u8 }
}

/// Sets both numbers of a `Vector2` property. Its type lives in a crate we do not name; the
/// current value (never read) is what gives us one.
macro_rules! vec2 {
    ($obj:expr, $get:ident, $set:ident, $x:expr, $y:expr) => {{
        let mut v = $obj.$get()?;
        v.x = $x;
        v.y = $y;
        $obj.$set(v)
    }};
}

impl Shadow {
    fn new(c: &Compositor, into: &ContainerVisual) -> Result<Shadow> {
        let mut all = Vec::new();
        let mut stops = |to: &windows::UI::Composition::CompositionGradientBrush| -> Result<Vec<_>> {
            to.SetMappingMode(CompositionMappingMode::Absolute)?;
            let mut own = Vec::new();
            for (i, u) in STEPS.iter().enumerate() {
                let s = c.CreateColorGradientStop()?;
                s.SetOffset(u + 0.12)?;
                to.ColorStops()?.Append(&s)?;
                all.push((s.clone(), i));
                own.push(s);
            }
            Ok(own)
        };
        let piece = || -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            into.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let mut side = || -> Result<_> {
            let (v, b) = (piece()?, c.CreateLinearGradientBrush()?);
            stops(&b.cast()?)?;
            v.SetBrush(&b)?;
            Ok((v, b))
        };
        let sides = [side()?, side()?, side()?, side()?];
        let mut corner = || -> Result<_> {
            let (v, b) = (piece()?, c.CreateRadialGradientBrush()?);
            let own = stops(&b.cast()?)?;
            v.SetBrush(&b)?;
            Ok((v, b, own))
        };
        let corners = [corner()?, corner()?, corner()?, corner()?];
        Ok(Shadow { sides, corners, stops: all })
    }

    fn colour(&self, strength: f32) -> Result<()> {
        for (s, i) in &self.stops {
            s.SetColor(color(0, shade(STEPS[*i]) * strength))?;
        }
        Ok(())
    }

    /// The pieces lie on whole pixels, or a seam would show between them; only the gradients in them
    /// follow the shell's fractions.
    fn shape(&self, x: f32, s: &GlassShape) -> Result<()> {
        let reach = (REACH * s.scale).round();
        let out = FADED * reach;
        let drop = (reach * DROP).round();
        let top = s.y + drop;
        // The bottom pieces begin where the corners do. Under square ones that would be as far below
        // the glass as the shadow falls, with nothing dark in between.
        let bottom_r = s.bottom_r.max(drop + 2.0);
        let (right, bottom) = (x + s.w, top + s.h);
        let put = |v: &SpriteVisual, l: f32, t: f32, r: f32, b: f32| -> Result<()> {
            let mut at = v.Offset()?;
            (at.x, at.y) = (l, t);
            v.SetOffset(at)?;
            vec2!(v, Size, SetSize, (r - l).max(0.0), (b - t).max(0.0))
        };
        // outer edges, and where the corners end: at the top, at the bottom
        let (ol, ot, or, ob) = ((x - out).floor(), (top - out).floor(), (right + out).ceil(), (bottom + out).ceil());
        let (tl, tr, ty) = ((x + s.top_r).round(), (right - s.top_r).round(), (top + s.top_r).round());
        let (bl, br) = ((x + bottom_r).round(), (right - bottom_r).round());
        let by = (bottom - bottom_r).round().max(ty);

        // Along each side: the piece, then the line across the edge from full to faded. The pieces
        // at the left and right go two pixels under the glass, whose edge is a soft one.
        let across = 0.12 * reach;
        let sides = [
            ([ol, ty, x.ceil() + 2.0, by], (x + across, 0.0), (x - out, 0.0)),
            ([right.floor() - 2.0, ty, or, by], (right - across, 0.0), (right + out, 0.0)),
            ([tl, ot, tr, ty], (0.0, top + across), (0.0, top - out)),
            ([bl, by, br, ob], (0.0, bottom - across), (0.0, bottom + out)),
        ];
        for ((v, b), ([l, t, r, e], from, to)) in self.sides.iter().zip(sides) {
            put(v, l, t, r, e)?;
            let rel = |p: (f32, f32)| (if p.0 == 0.0 { 0.0 } else { p.0 - l }, if p.1 == 0.0 { 0.0 } else { p.1 - t });
            let (from, to) = (rel(from), rel(to));
            vec2!(b, StartPoint, SetStartPoint, from.0, from.1)?;
            vec2!(b, EndPoint, SetEndPoint, to.0, to.1)?;
        }
        let corners = [
            ([ol, ot, tl, ty], (x + s.top_r, top + s.top_r), s.top_r),
            ([tr, ot, or, ty], (right - s.top_r, top + s.top_r), s.top_r),
            ([ol, by, bl, ob], (x + bottom_r, bottom - bottom_r), bottom_r),
            ([br, by, or, ob], (right - bottom_r, bottom - bottom_r), bottom_r),
        ];
        for ((v, b, stops), ([l, t, r, e], mid, radius)) in self.corners.iter().zip(corners) {
            put(v, l, t, r, e)?;
            let far = radius + out;
            vec2!(b, EllipseCenter, SetEllipseCenter, mid.0 - l, mid.1 - t)?;
            vec2!(b, EllipseRadius, SetEllipseRadius, far, far)?;
            for (stop, u) in stops.iter().zip(STEPS) {
                stop.SetOffset(((radius + u * reach) / far).clamp(0.0, 1.0))?;
            }
        }
        Ok(())
    }
}

impl Rim {
    fn new(c: &Compositor, into: &ContainerVisual) -> Result<Rim> {
        let part = || -> Result<_> {
            let brush = c.CreateLinearGradientBrush()?;
            vec2!(brush, StartPoint, SetStartPoint, 0.0, 0.0)?;
            vec2!(brush, EndPoint, SetEndPoint, 0.0, 1.0)?;
            let stops = [c.CreateColorGradientStop()?, c.CreateColorGradientStop()?];
            for s in &stops {
                brush.ColorStops()?.Append(s)?;
            }
            let (v, line, cut) = (c.CreateShapeVisual()?, c.CreateRoundedRectangleGeometry()?, c.CreateRectangleClip()?);
            vec2!(v, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
            let shape = c.CreateSpriteShapeWithGeometry(&line)?;
            shape.SetStrokeThickness(1.0)?;
            shape.SetStrokeBrush(&brush)?;
            v.Shapes()?.Append(&shape)?;
            cut.SetRight(ALL)?;
            cut.SetBottom(ALL)?;
            v.SetClip(&cut)?;
            into.Children()?.InsertAtTop(&v)?;
            Ok(RimPart { line, cut, stops })
        };
        Ok(Rim { parts: [part()?, part()?] })
    }

    fn colour(&self, (rgb, top, bottom): (u32, f32, f32)) -> Result<()> {
        for p in &self.parts {
            p.stops[0].SetColor(color(rgb, top))?;
            p.stops[1].SetColor(color(rgb, bottom))?;
        }
        Ok(())
    }

    fn shape(&self, x: f32, s: &GlassShape) -> Result<()> {
        // Where the shell sits on the screen's edge the line along that edge is left out: it slides
        // out of view over the first pixel.
        let top = s.y - 1.0 + s.y.clamp(0.0, 1.0);
        let bottom = s.y + s.h;
        let cut = if s.top_r + s.bottom_r > 0.0 { s.y + s.h * s.top_r / (s.top_r + s.bottom_r) } else { s.y + s.h / 2.0 };
        // Each outline goes on past the cut until its other corners are out of sight.
        let spans = [
            (top, bottom.max(cut + 2.0 * s.top_r + 2.0), s.top_r),
            (top.min(cut - 2.0 * s.bottom_r - 2.0), bottom, s.bottom_r),
        ];
        for (p, (t, b, r)) in self.parts.iter().zip(spans) {
            vec2!(p.line, Offset, SetOffset, x + 0.5, t + 0.5)?;
            vec2!(p.line, Size, SetSize, (s.w - 1.0).max(0.0), (b - t - 1.0).max(0.0))?;
            let r = (r - 0.5).max(0.0);
            vec2!(p.line, CornerRadius, SetCornerRadius, r, r)?;
            for (stop, y) in p.stops.iter().zip([s.y, bottom]) {
                stop.SetOffset(((y - t) / (b - t).max(1.0)).clamp(0.0, 1.0))?;
            }
        }
        let cut = cut.round();
        self.parts[0].cut.SetBottom(cut)?;
        self.parts[1].cut.SetTop(cut)
    }
}

impl Glass {
    fn new(island: Hwnd) -> Result<Glass> {
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        // SAFETY: plain call; the queue uses this thread's message loop, which winit runs.
        let queue = unsafe { CreateDispatcherQueueController(options)? };
        let c = Compositor::new()?;
        let hwnd = window()?;
        // SAFETY: a window of this thread that lives until `drop_glass`.
        let target = unsafe {
            c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(HWND(hwnd as _), false)?
        };
        let layer = |into: Option<&ContainerVisual>| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            vec2!(v, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
            if let Some(into) = into {
                into.Children()?.InsertAtTop(&v)?;
            }
            Ok(v)
        };
        let root = layer(None)?;
        let (shades, panes) = (layer(Some(&root))?, layer(Some(&root))?);
        target.SetRoot(&root)?;
        Ok(Glass {
            hwnd,
            island,
            margin: margin(1.0),
            shades,
            panes,
            parts: Default::default(),
            compositor: c,
            look: None,
            next: Default::default(),
            _target: target,
            _queue: queue,
        })
    }

    /// A pane that has no shape yet.
    fn pane(&self) -> Result<Pane> {
        let c = &self.compositor;
        let layer = |into: &ContainerVisual| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            vec2!(v, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
            into.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let (shade, root) = (layer(&self.shades)?, layer(&self.panes)?);
        let shadow = Shadow::new(c, &shade)?;
        let solid = c.CreateColorBrush()?;
        let fill = c.CreateSpriteVisual()?;
        vec2!(fill, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
        fill.SetBrush(&solid)?;

        let body = c.CreateContainerVisual()?;
        vec2!(body, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
        let backdrop = c.CreateSpriteVisual()?;
        vec2!(backdrop, RelativeSizeAdjustment, SetRelativeSizeAdjustment, 1.0, 1.0)?;
        let tint = c.CreateSpriteVisual()?;
        let brush = c.CreateLinearGradientBrush()?;
        vec2!(brush, StartPoint, SetStartPoint, 0.0, 0.0)?;
        vec2!(brush, EndPoint, SetEndPoint, 0.0, 1.0)?;
        let stops = [c.CreateColorGradientStop()?, c.CreateColorGradientStop()?];
        stops[1].SetOffset(1.0)?;
        for s in &stops {
            brush.ColorStops()?.Append(s)?;
        }
        tint.SetBrush(&brush)?;
        body.Children()?.InsertAtTop(&backdrop)?;
        body.Children()?.InsertAtTop(&tint)?;

        let clips = [c.CreateRectangleClip()?, c.CreateRectangleClip()?];
        body.SetClip(&clips[0])?;
        fill.SetClip(&clips[1])?;

        root.Children()?.InsertAtTop(&fill)?;
        root.Children()?.InsertAtTop(&body)?;
        let rim = Rim::new(c, &root)?;
        let mut p = Pane { shade, root, clips, tint, stops, solid, backdrop, shadow, rim, behind: None };
        if let Some(l) = self.look {
            p.look(c, l)?;
        }
        Ok(p)
    }

    fn place(&self) {
        let island = self.island;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: queries and placement of two windows of this thread; `r` is a live RECT.
        unsafe {
            if GetWindowRect(island, &mut r) == 0 {
                return;
            }
            if IsWindowVisible(island) == 0 {
                ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
            let topmost = |h: isize| GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            if topmost(island) != topmost(self.hwnd) {
                let z = if topmost(island) { HWND_TOPMOST } else { HWND_NOTOPMOST };
                SetWindowPos(self.hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            let (w, h) = (r.right - r.left + 2 * self.margin, r.bottom - r.top + self.margin);
            SetWindowPos(self.hwnd, island, r.left - self.margin, r.top, w, h, SWP_NOACTIVATE);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    fn shape(&mut self, i: usize, s: GlassShape) -> Result<()> {
        if self.margin != margin(s.scale) {
            self.margin = margin(s.scale);
            self.place();
        }
        if s.opacity <= 0.0 && i > 0 {
            // The bubble is gone for hours at a time: nothing of it is kept.
            if let Some(p) = self.parts[i].take() {
                self.shades.Children()?.Remove(&p.shade)?;
                self.panes.Children()?.Remove(&p.root)?;
            }
            return Ok(());
        }
        if self.parts[i].is_none() {
            self.parts[i] = Some(self.pane()?);
        }
        let margin = self.margin as f32;
        self.parts[i].as_mut().map_or(Ok(()), |p| p.shape(margin, s))
    }

    fn look(&mut self, l: GlassLook) -> Result<()> {
        self.look = Some(l);
        self.parts.iter_mut().flatten().try_for_each(|p| p.look(&self.compositor, l))
    }
}

impl Pane {
    fn shape(&mut self, margin: f32, mut s: GlassShape) -> Result<()> {
        // Two radii on one side never take more than the side has.
        let k = (s.h / (s.top_r + s.bottom_r).max(0.01)).min(1.0);
        (s.top_r, s.bottom_r) = (s.top_r * k, s.bottom_r * k);
        let x = s.x + margin;
        self.shadow.shape(x, &s)?;
        self.rim.shape(x, &s)?;
        for c in &self.clips {
            c.SetLeft(x)?;
            c.SetTop(s.y)?;
            c.SetRight(x + s.w)?;
            c.SetBottom(s.y + s.h)?;
            vec2!(c, TopLeftRadius, SetTopLeftRadius, s.top_r, s.top_r)?;
            vec2!(c, TopRightRadius, SetTopRightRadius, s.top_r, s.top_r)?;
            vec2!(c, BottomLeftRadius, SetBottomLeftRadius, s.bottom_r, s.bottom_r)?;
            vec2!(c, BottomRightRadius, SetBottomRightRadius, s.bottom_r, s.bottom_r)?;
        }
        let mut at = self.tint.Offset()?;
        at.x = x;
        at.y = s.y;
        self.tint.SetOffset(at)?;
        vec2!(self.tint, Size, SetSize, s.w, s.h)?;
        self.shade.SetOpacity(s.opacity)?;
        self.root.SetOpacity(s.opacity)
    }

    fn look(&mut self, c: &Compositor, l: GlassLook) -> Result<()> {
        // The bottom carries a little more tint, so the panel is grounded.
        self.stops[0].SetColor(color(l.top, l.strength))?;
        self.stops[1].SetColor(color(l.bottom, (l.strength + 0.08).min(0.97)))?;
        self.solid.SetColor(color(l.bottom, 1.0))?;
        self.shadow.colour(l.shadow * if l.dark { 1.0 } else { 0.55 })?;
        self.shade.SetIsVisible(l.shadow > 0.0)?;
        self.rim.colour(l.rim)?;
        if self.behind != Some((l.dark, l.wallpaper)) {
            // The blur washes colours out; saturation puts some life back.
            let src = CompositionEffectSourceParameter::Create(h!("behind"))?;
            let fx: IGraphicsEffect =
                Saturation { amount: if l.dark { 1.55 } else { 1.35 }, source: src }.into();
            let brush = c.CreateEffectFactory(&fx)?.CreateBrush()?;
            // Windows keeps a blurred copy of the wallpaper for its own windows (Mica): nothing to
            // load or blur here. Before Windows 11 there is none, the live one then.
            let wall = l.wallpaper.then(|| c.TryCreateBlurredWallpaperBackdropBrush().ok()).flatten();
            let source = wall.map_or_else(|| c.CreateHostBackdropBrush(), Ok)?;
            brush.SetSourceParameter(h!("behind"), &source)?;
            self.backdrop.SetBrush(&brush)?;
            self.behind = Some((l.dark, l.wallpaper));
        }
        Ok(())
    }
}

/// The empty, click-through window the glass is drawn in; hidden until `follow` places it.
fn window() -> Result<isize> {
    const DWMWA_USE_HOSTBACKDROPBRUSH: u32 = 17;
    let class: Vec<u16> = "AdacikGlass\0".encode_utf16().collect();
    // SAFETY: standard class registration and window creation with NUL-terminated names that
    // outlive the calls; registering the same class twice fails harmlessly. The attribute is a
    // BOOL of the size passed.
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = core::mem::zeroed();
        wc.lpfnWndProc = Some(DefWindowProcW);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let ex = WS_EX_NOREDIRECTIONBITMAP
            | WS_EX_TRANSPARENT
            | WS_EX_LAYERED
            | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW;
        let h = CreateWindowExW(ex, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 1, 1, 0, 0, inst, std::ptr::null());
        if h == 0 {
            return Err(windows_core::Error::from_thread());
        }
        SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
        let on = 1i32;
        DwmSetWindowAttribute(h, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const i32 as _, 4);
        Ok(h)
    }
}

/// Direct2D's saturation effect, described for the compositor, which runs it.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Saturation {
    amount: f32,
    source: CompositionEffectSourceParameter,
}

impl IGraphicsEffect_Impl for Saturation_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for Saturation_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Saturation_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1Saturation)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        PropertyValue::CreateSingle(self.amount)?.cast()
    }
    fn GetSource(&self, _: u32) -> Result<IGraphicsEffectSource> {
        self.source.cast()
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
