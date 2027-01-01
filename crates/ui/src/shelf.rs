//! File shelf page (app.js `vShelf`, `addShelfFiles`, the document's `dragenter` / `drop`).
//!
//! Dropping files: `adacik_win::watch_drops` reports the drags, crate::remind decides where they
//! go. The window region decides where a drop lands, which is the island itself ("the window
//! catches the drop"). Files dropped on this page are added at once; anywhere else the reminder
//! card asks first.
//!
//! Dragging a file out uses the shell's own data object for it (`adacik_win::drag_out`).
//!
//! "Telefona gönder" shares the selected file by QR code (`adacik_phone::Share`). Sharing
//! keeps running when the panel closes (you'll be looking at your phone) until stopped, another
//! file is shared, or 10 minutes pass (one single-shot timer, nothing polls).
//!
//! The page is a list with an info panel for the selected file. What Windows says about the
//! files (type, size, dates, icons) is read by `adacik_win::ShelfLook` on its own thread, only
//! while the page is shown; everything it brought is dropped when the page goes.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::{Patch, Pixels};
use adacik_core::shelf::{self, FileFacts, Item};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{Ctx, Island, Shelf, ShelfInfo, ShelfRow, with_ctx};
use adacik_core::say;

/// main.js: `setTimeout(stopShare, 10 * 60 * 1000)`.
const SHARE_FOR: Duration = Duration::from_secs(10 * 60);

/// Logical sizes the images are made for (drawn 1:1, see `img::shell_image_fit`): the list's
/// icon, the info panel's picture box and its icon. Kept in step with `ShelfPage`.
const ROW_ICON: f32 = 26.0;
const PREVIEW_W: f32 = 196.0;
const PREVIEW_H: f32 = 60.0;
const PREVIEW_ICON: f32 = 48.0;
/// Previews kept while the page is open, so arrowing back and forth does not blank the panel
/// each time. At most ~70 KB each.
const PREVIEWS_KEPT: usize = 8;
/// About how many characters of the folder fit the info panel's "Konum" value.
const FOLDER_CHARS: usize = 20;

pub(crate) struct ShelfState {
    pub(crate) list: Vec<Item>,
    /// Something is being dragged over the window.
    drag_in: bool,
    /// The selected row (the info panel's file).
    sel: usize,
    // Only while the page is shown (see `shelf_leave`):
    look: Option<adacik_win::ShelfLook>,
    /// Paths asked from `look` this visit (answered or not).
    asked: HashSet<String>,
    /// Answers by path, their icons taken out into `icons`.
    facts: HashMap<String, FileFacts>,
    icons: HashMap<String, slint::Image>,
    /// Info panel images by path (`None`: asked, or the shell had none), at most `PREVIEWS_KEPT`.
    previews: HashMap<String, Option<slint::Image>>,
    rows: Option<Rc<VecModel<ShelfRow>>>,
}

impl ShelfState {
    pub(crate) fn new(list: Vec<Item>) -> ShelfState {
        ShelfState {
            list,
            drag_in: false,
            sel: 0,
            look: None,
            asked: HashSet::new(),
            facts: HashMap::new(),
            icons: HashMap::new(),
            previews: HashMap::new(),
            rows: None,
        }
    }

    fn row(&self, it: &Item) -> ShelfRow {
        let f = self.facts.get(&it.path);
        let icon = self.icons.get(&it.path);
        ShelfRow {
            name: it.name.as_str().into(),
            path: it.path.as_str().into(),
            sub: shelf::row_line(f).into(),
            missing: f.is_some_and(|f| !f.exists),
            has_icon: icon.is_some(),
            icon: icon.cloned().unwrap_or_default(),
        }
    }

    /// Total size of the files; `None` until every file has answered.
    fn total(&self) -> Option<u64> {
        let mut t = 0;
        for it in &self.list {
            t += self.facts.get(&it.path)?.size;
        }
        Some(t)
    }

    fn path_at(&self, i: i32) -> Option<String> {
        usize::try_from(i).ok().and_then(|i| self.list.get(i)).map(|x| x.path.clone())
    }
}

fn image_of(p: &Pixels) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h))
}

/// A rounded rectangle of `w` by `h` in dashes, as path commands. The gaps are spread so that
/// every straight side begins and ends with half a dash and the corners stay whole.
fn dashes(w: f32, h: f32, r: f32) -> String {
    use std::fmt::Write as _;
    const DASH: f32 = 6.0;
    const GAP: f32 = 5.0;
    let mut s = String::new();
    let mut side = |x: f32, y: f32, dx: f32, dy: f32, len: f32| {
        let n = ((len / (DASH + GAP)).round()).max(1.0);
        let step = len / n;
        for i in 0..n as usize {
            let from = i as f32 * step + GAP / 2.0;
            let to = from + step - GAP;
            // Err: never, a String takes everything.
            let _ = write!(s, "M{:.1} {:.1}L{:.1} {:.1}", x + dx * from, y + dy * from, x + dx * to, y + dy * to);
        }
    };
    side(r, 0.0, 1.0, 0.0, w - 2.0 * r);
    side(w, r, 0.0, 1.0, h - 2.0 * r);
    side(w - r, h, -1.0, 0.0, w - 2.0 * r);
    side(0.0, h - r, 0.0, -1.0, h - 2.0 * r);
    let _ = write!(s, "M0 {r}A{r} {r} 0 0 1 {r} 0M{} 0A{r} {r} 0 0 1 {w} {r}M{w} {}A{r} {r} 0 0 1 {} {h}M{r} {h}A{r} {r} 0 0 1 0 {}", w - r, h - r, w - r, h - r);
    s
}

impl Ctx {
    fn shelf_save(&self) {
        let v = shelf::to_value(&self.shelf.borrow().list);
        self.save(Patch::Set { key: "shelf".into(), value: v });
    }

    fn shelf_shown(&self, ui: &Island) -> bool {
        self.open.get() && ui.get_mounted() && ui.get_view() == "shelf"
    }

    /// The list as it is now (page entered, files added or removed): rows from what is known,
    /// and the files not read yet asked from the reader thread.
    pub(crate) fn shelf_paint(&self, ui: &Island) {
        let scale = ui.window().scale_factor();
        let rows = {
            let mut st = self.shelf.borrow_mut();
            if st.look.is_none() {
                st.look = adacik_win::ShelfLook::start(self.share_tx.clone());
            }
            let ask: Vec<String> =
                st.list.iter().filter(|x| !st.asked.contains(&x.path)).map(|x| x.path.clone()).collect();
            if !ask.is_empty() {
                st.asked.extend(ask.iter().cloned());
                if let Some(l) = &st.look {
                    l.files(ask, crate::art::side(ROW_ICON, scale));
                }
            }
            st.sel = st.sel.min(st.list.len().saturating_sub(1));
            let rows = Rc::new(VecModel::from(st.list.iter().map(|it| st.row(it)).collect::<Vec<_>>()));
            st.rows = Some(rows.clone());
            rows
        };
        ui.global::<Shelf>().set_items(ModelRc::from(rows));
        self.shelf_summary(ui);
        self.shelf_detail(ui);
    }

    fn shelf_summary(&self, ui: &Island) {
        let st = self.shelf.borrow();
        ui.global::<Shelf>().set_summary(shelf::summary(st.list.len(), st.total()).into());
    }

    /// The info panel for the selected file; its preview is asked for when not at hand.
    fn shelf_detail(&self, ui: &Island) {
        let g = ui.global::<Shelf>();
        let mut st = self.shelf.borrow_mut();
        g.set_sel(st.sel as i32);
        let Some(it) = st.list.get(st.sel).cloned() else {
            g.set_info(ShelfInfo::default());
            g.set_preview(slint::Image::default());
            g.set_has_preview(false);
            return;
        };
        let f = st.facts.get(&it.path);
        let today = adacik_win::local_stamp(crate::now_ms());
        let at = |ms: i64| shelf::when(adacik_win::local_stamp(ms), today);
        let folder = shelf::folder_of(&it.path);
        let missing = f.is_some_and(|f| !f.exists);
        g.set_info(ShelfInfo {
            name: it.name.as_str().into(),
            missing,
            kind: f.map(|f| if f.exists { f.kind.as_str() } else { say!("Dosya bulunamadı", "File not found") }).unwrap_or("").into(),
            size: f.filter(|f| f.exists && !f.dir).map(|f| shelf::fmt_size(f.size)).unwrap_or_default().into(),
            modified: f.and_then(|f| f.modified).map(at).unwrap_or_default().into(),
            added: it.added.map(at).unwrap_or_default().into(),
            dims: f.and_then(|f| f.dims).map(|(w, h)| format!("{w} × {h}")).unwrap_or_default().into(),
            folder: shelf::short_folder(folder, FOLDER_CHARS).into(),
            folder_full: folder.into(),
        });
        match st.previews.get(&it.path) {
            Some(img) => {
                if let Some(i) = img {
                    // Its own pixel size in logical px, so the renderer does not rescale it.
                    let (sz, s) = (i.size(), ui.window().scale_factor());
                    g.set_preview_w(sz.width as f32 / s);
                    g.set_preview_h(sz.height as f32 / s);
                }
                g.set_has_preview(img.is_some());
                g.set_preview(img.clone().unwrap_or_default());
            }
            None => {
                // Blank (not the previous file's picture) until it comes, usually within a frame
                // or two.
                g.set_has_preview(false);
                g.set_preview(slint::Image::default());
                if !missing && let Some(l) = &st.look {
                    let s = ui.window().scale_factor();
                    let side = |v| crate::art::side(v, s);
                    l.preview(it.path.clone(), side(PREVIEW_W), side(PREVIEW_H), side(PREVIEW_ICON));
                }
                if st.previews.len() >= PREVIEWS_KEPT {
                    st.previews.clear();
                }
                // Asked once per visit: a file without an image is not asked again.
                st.previews.insert(it.path, None);
            }
        }
    }

    pub(crate) fn on_shelf_file(&self, mut f: FileFacts) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !self.shelf_shown(&ui) {
            return;
        }
        let selected = {
            let mut st = self.shelf.borrow_mut();
            if let Some(p) = f.icon.take() {
                st.icons.insert(f.path.clone(), image_of(&p));
            }
            let path = f.path.clone();
            st.facts.insert(path.clone(), f);
            if let (Some(rows), Some(i)) = (st.rows.clone(), st.list.iter().position(|x| x.path == path))
                && i < rows.row_count()
            {
                rows.set_row_data(i, st.row(&st.list[i]));
            }
            st.list.get(st.sel).is_some_and(|x| x.path == path)
        };
        self.shelf_summary(&ui);
        if selected {
            self.shelf_detail(&ui);
        }
    }

    pub(crate) fn on_shelf_preview(&self, path: String, image: Option<Pixels>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !self.shelf_shown(&ui) {
            return;
        }
        let selected = {
            let mut st = self.shelf.borrow_mut();
            let selected = st.list.get(st.sel).is_some_and(|x| x.path == path);
            // Kept only while it is still wanted (it may have been cleared out meanwhile).
            if selected || st.previews.contains_key(&path) {
                st.previews.insert(path, image.as_ref().map(image_of));
            }
            selected
        };
        if selected {
            self.shelf_detail(&ui);
        }
    }

    /// The page went: the reader thread ends and every image and fact read is dropped.
    pub(crate) fn shelf_leave(&self, ui: &Island) {
        {
            let mut st = self.shelf.borrow_mut();
            st.look = None;
            st.asked = HashSet::new();
            st.facts = HashMap::new();
            st.icons = HashMap::new();
            st.previews = HashMap::new();
            st.rows = None;
            st.sel = 0;
        }
        let g = ui.global::<Shelf>();
        g.set_items(ModelRc::default());
        g.set_info(ShelfInfo::default());
        g.set_preview(slint::Image::default());
        g.set_has_preview(false);
        g.set_summary(Default::default());
    }

    /// The screenshot actions: the file goes first (newest 30 kept). The selected file stays
    /// selected when it is still there.
    pub(crate) fn shelf_add_front(&self, path: &str) {
        {
            let mut st = self.shelf.borrow_mut();
            let old = st.path_at(st.sel as i32);
            shelf::add_front(&mut st.list, path, crate::now_ms());
            if let Some(i) = old.and_then(|p| st.list.iter().position(|x| x.path == p)) {
                st.sel = i;
            }
        }
        self.shelf_save();
        if let Some(ui) = self.ui.upgrade()
            && self.shelf_shown(&ui)
        {
            self.shelf_paint(&ui);
        }
    }

    fn shelf_select(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.shelf.borrow_mut();
            let Some(i) = usize::try_from(i).ok().filter(|&i| i < st.list.len()) else { return };
            if st.sel == i {
                return;
            }
            st.sel = i;
        }
        self.shelf_detail(&ui);
    }

    fn shelf_open(&self, i: i32) {
        let (path, missing) = {
            let st = self.shelf.borrow();
            let Some(p) = st.path_at(i) else { return };
            let missing = st.facts.get(&p).is_some_and(|f| !f.exists);
            (p, missing)
        };
        // Windows' own "cannot find" box would open over everything otherwise.
        if missing {
            self.toast(say!("Dosya bulunamadı", "File not found"));
        } else {
            adacik_win::launch(&path);
        }
    }

    /// "Konumu aç": Explorer with the file selected in its folder.
    fn shelf_reveal(&self, i: i32) {
        if let Some(p) = self.shelf.borrow().path_at(i) {
            adacik_win::reveal(&p);
        }
    }

    fn shelf_remove(&self, i: i32) {
        {
            let mut st = self.shelf.borrow_mut();
            let Some(i) = usize::try_from(i).ok().filter(|&i| i < st.list.len()) else { return };
            let gone = st.list.remove(i);
            // The row below moves up into the selected place; removing a row above the
            // selection keeps the same file selected.
            if i < st.sel {
                st.sel -= 1;
            }
            st.sel = st.sel.min(st.list.len().saturating_sub(1));
            st.asked.remove(&gone.path);
            st.facts.remove(&gone.path);
            st.icons.remove(&gone.path);
            st.previews.remove(&gone.path);
        }
        self.shelf_save();
        if let Some(ui) = self.ui.upgrade()
            && self.shelf_shown(&ui)
        {
            self.shelf_paint(&ui);
        }
    }

    /// `ondragstart` -> `startDrag`. Runs from a zero-delay timer rather than inside the pointer
    /// event that asked for it: the OLE drag loop is modal and Slint is still dispatching that
    /// event otherwise.
    fn shelf_drag(&self, i: i32) {
        let Some(path) = self.shelf.borrow().path_at(i) else { return };
        slint::Timer::single_shot(Duration::ZERO, move || {
            with_ctx(|ctx| {
                let hwnd = ctx.hwnd.get();
                if hwnd == 0 {
                    return;
                }
                adacik_win::drag_out(hwnd, &path);
                // The drag loop swallowed the button release; without one the card would still
                // think it is pressed.
                if let Some(ui) = ctx.ui.upgrade() {
                    ui.window().dispatch_event(slint::platform::WindowEvent::PointerReleased {
                        position: slint::LogicalPosition::new(-1.0, -1.0),
                        button: slint::platform::PointerEventButton::Left,
                    });
                }
            });
        });
    }

    /// A drag came over the window. False when one already was.
    pub(crate) fn drag_begin(&self) -> bool {
        !std::mem::replace(&mut self.shelf.borrow_mut().drag_in, true)
    }

    pub(crate) fn dragged_over(&self) -> bool {
        self.shelf.borrow().drag_in
    }

    /// The drag is over (dropped or gone). False when it never counted.
    pub(crate) fn drag_end(&self) -> bool {
        std::mem::replace(&mut self.shelf.borrow_mut().drag_in, false)
    }

    /// "Dosya seç": the panel stays open behind the dialog.
    fn shelf_browse(&self) {
        if self.choosing.replace(true) {
            return;
        }
        let started = adacik_win::browse_files(self.hwnd.get(), move |paths| {
            // Err only when the event loop is gone.
            let _ = slint::invoke_from_event_loop(move || {
                crate::with_ctx(|ctx| {
                    ctx.choosing.set(false);
                    if !paths.is_empty() {
                        ctx.shelf_add(&paths);
                    }
                    ctx.keep_open();
                })
            });
        });
        if !started {
            self.choosing.set(false);
        }
    }

    /// Adds dropped files (`addShelfFiles`), shown or not.
    pub(crate) fn shelf_add(&self, paths: &[String]) {
        let n = {
            let mut st = self.shelf.borrow_mut();
            let n = shelf::add_files(&mut st.list, paths.iter().map(String::as_str), crate::now_ms());
            // The first file just dropped gets selected, so what was added shows at once.
            if n > 0 {
                st.sel = st.list.len() - n;
            }
            n
        };
        if n > 0 {
            self.shelf_save();
            if let Some(ui) = self.ui.upgrade()
                && self.shelf_shown(&ui)
            {
                self.shelf_paint(&ui);
            }
        }
        if let Some(t) = shelf::added_toast(n) {
            self.toast(&t);
        }
    }
}

impl Ctx {
    /// app.js `startShare(f)`: the previous share (if any) stops first.
    fn share_start(&self, i: i32) {
        let Some(path) = self.shelf.borrow().path_at(i) else { return };
        self.share_end();
        match adacik_phone::Share::start(&path, self.share_tx.clone()) {
            Err(e) => self.toast(&e),
            Ok(sh) => {
                let Some(ui) = self.ui.upgrade() else { return };
                let o = adacik_tools::qr::QrOpts {
                    style: "rounded".into(),
                    corners: "round".into(),
                    color: "#111111".into(),
                    bg: "white".into(),
                    label: String::new(),
                };
                let qr = adacik_tools::qr::qr_svg(&o, &sh.url, None)
                    .ok()
                    .and_then(|s| slint::Image::load_from_svg_data(s.as_bytes()).ok())
                    .unwrap_or_default();
                let g = ui.global::<Shelf>();
                g.set_share_qr(qr);
                g.set_share_name(format!("{} · {}", sh.name, adacik_core::sysmon::fmt_bytes(sh.size)).into());
                g.set_share_hits(0);
                g.set_sharing(true);
                *self.share.borrow_mut() = Some(sh);
                self.share_timer.start(slint::TimerMode::SingleShot, SHARE_FOR, || {
                    with_ctx(|ctx| {
                        ctx.share_end();
                        ctx.toast(say!("Paylaşım süresi doldu", "The share has expired"));
                    })
                });
            }
        }
    }

    /// app.js `stopShare()`: the server stops (dropping it) and the modal goes.
    fn share_end(&self) {
        self.share_timer.stop();
        self.share.borrow_mut().take();
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Shelf>();
            g.set_sharing(false);
            g.set_share_qr(slint::Image::default());
        }
    }

    /// `share:hit`.
    pub(crate) fn share_hit(&self, n: u32) {
        if self.share.borrow().is_none() {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Shelf>().set_share_hits(n as i32);
        }
    }

    fn share_copy(&self) {
        let Some(url) = self.share.borrow().as_ref().map(|s| s.url.clone()) else { return };
        self.own_clip_text(&url);
        self.toast(say!("Bağlantı kopyalandı", "Link copied"));
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Shelf>();
    let c = ctx.clone();
    g.on_select(move |i| c.shelf_select(i));
    let c = ctx.clone();
    g.on_open(move |i| c.shelf_open(i));
    let c = ctx.clone();
    g.on_reveal(move |i| c.shelf_reveal(i));
    let c = ctx.clone();
    g.on_remove(move |i| c.shelf_remove(i));
    let c = ctx.clone();
    g.on_drag(move |i| c.shelf_drag(i));
    let c = ctx.clone();
    g.on_share(move |i| c.share_start(i));
    let c = ctx.clone();
    g.on_share_stop(move || c.share_end());
    let c = ctx.clone();
    g.on_share_copy(move || c.share_copy());
    let c = ctx.clone();
    g.on_browse(move || c.shelf_browse());
    let weak = ui.as_weak();
    g.on_frame(move |w, h| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Shelf>().set_dashes(dashes(w, h, 10.0).into());
        }
    });
}
