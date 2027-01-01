//! Clipboard history page and tile (app.js `tClip`, `vClip`, `drawClips`; main.js `addClip`,
//! `clips:*`).
//!
//! The list itself is small (texts and image names); pictures stay on disk. Thumbnails are
//! decoded only while the page is open, for the entries it shows, and dropped when it closes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adacik_core::clips::{self, Clip, Content, Copied, Kind};
use adacik_core::smart;
use adacik_core::event::{Patch, Pixels};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::smooth::Shows;
use crate::{ClipLine, ClipRow, Clips, Ctx, Island, now_ms, with_ctx};
use adacik_core::{say, sayf};

/// Characters of a text handed to the page / tile: they show two lines / one line of it, and a
/// copied log can be a megabyte.
const SHOWN_CHARS: usize = 400;
/// ... and to the view beside the list, which scrolls.
const VIEW_CHARS: usize = 20_000;

pub(crate) struct ClipsState {
    pub(crate) list: Vec<Clip>,
    pub(crate) ctl: Option<adacik_win::ClipControl>,
    /// The `clips` folder (image files); `None` when nothing is saved.
    dir: Option<PathBuf>,
    query: String,
    /// The filter's choice (`clips::ALL`, a `clips::Kind`, `clips::PINNED`).
    only: i32,
    /// The chosen entry's id; what the large view shows, and its picture by hash.
    sel: String,
    picture: Option<(String, slint::Image)>,
    /// Decoded thumbnails by image hash, only while the page is open.
    thumbs: HashMap<String, slint::Image>,
    /// Hashes already asked for while the page is open.
    asked: std::collections::HashSet<String>,
    /// Ids of the chips on the page, in order.
    shown: Vec<String>,
    salt: u64,
}

impl ClipsState {
    pub(crate) fn new(list: Vec<Clip>, ctl: Option<adacik_win::ClipControl>, dir: Option<PathBuf>) -> ClipsState {
        ClipsState {
            list,
            ctl,
            dir,
            query: String::new(),
            only: clips::ALL,
            sel: String::new(),
            picture: None,
            thumbs: HashMap::new(),
            asked: Default::default(),
            shown: Vec::new(),
            salt: now_ms() as u64 ^ 0x9e37_79b9_7f4a_7c15,
        }
    }

    /// main.js `newId`: the time in base 36 and four random base-36 digits.
    fn new_id(&mut self) -> String {
        new_id(now_ms(), &mut self.salt)
    }
}

fn base36(mut n: u64) -> String {
    const D: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut v = Vec::new();
    loop {
        v.push(D[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    v.reverse();
    String::from_utf8(v).unwrap_or_default()
}

/// Ids only have to differ from each other; xorshift on a per-run seed is plenty for that.
pub(crate) fn new_id(now: i64, salt: &mut u64) -> String {
    let mut x = *salt | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *salt = x;
    let mut r = base36(x % 36u64.pow(4));
    while r.len() < 4 {
        r.insert(0, '0');
    }
    base36(now.max(0) as u64) + &r
}

fn prefix(t: &str) -> &str {
    cut(t, SHOWN_CHARS)
}

fn cut(t: &str, chars: usize) -> &str {
    match t.char_indices().nth(chars) {
        Some((i, _)) => &t[..i],
        None => t,
    }
}

fn pixels_image(p: &Pixels) -> slint::Image {
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h);
    slint::Image::from_rgba8(px)
}

/// What kind of thing an entry is, in words.
fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Text => say!("Metin", "Text"),
        Kind::Link => say!("Bağlantı", "Link"),
        Kind::Image => say!("Görsel", "Picture"),
        Kind::Color => say!("Renk", "Colour"),
        Kind::Code => say!("Kod", "Code"),
    }
}

/// A link without what every link begins with.
fn bare(t: &str) -> &str {
    let t = t.strip_prefix("https://").or(t.strip_prefix("http://")).unwrap_or(t);
    t.strip_prefix("www.").unwrap_or(t).trim_end_matches('/')
}

fn swatch(t: &str) -> slint::Color {
    smart::color(t.trim()).map_or(slint::Color::default(), |(c, _)| slint::Color::from_argb_encoded(0xff00_0000 | c))
}

impl Ctx {
    /// tClip: the newest one (wide tile) or three (big tile).
    pub(crate) fn clips_tile(&self, ui: &Island) {
        let st = self.clips.borrow();
        let lines: Vec<ClipLine> = st
            .list
            .iter()
            .take(3)
            .map(|c| match &c.content {
                Content::Image { w, h, .. } => {
                    ClipLine { text: sayf!("Görsel · {w}×{h}", "Picture · {w}×{h}").into(), image: true, pinned: c.pinned }
                }
                Content::Text(t) => ClipLine { text: clips::one_line(prefix(t)).into(), image: false, pinned: c.pinned },
            })
            .collect();
        ui.global::<Clips>().set_lines(ModelRc::new(VecModel::from(lines)));
    }

    /// `sendClips()`: written (with the stored thumbnails carried over) and shown.
    fn clips_changed(&self, gone: Vec<String>) {
        let value = {
            let mut st = self.clips.borrow_mut();
            let v = clips::to_value(&st.list);
            // A new thumbnail rides along with this save only; the saver keeps it from then on.
            st.list.iter_mut().for_each(|c| c.thumb = None);
            if let Some(dir) = &st.dir {
                for h in &gone {
                    // Err: already gone, or in use by another program; harmless either way.
                    let _ = std::fs::remove_file(dir.join(format!("{h}.png")));
                }
            }
            for h in &gone {
                st.thumbs.remove(h);
            }
            v
        };
        if self.clips.borrow().dir.is_some() {
            self.save(Patch::SetCarry { key: "clips".into(), value, by: "hash", carry: "thumb" });
        }
        let Some(ui) = self.ui.upgrade() else { return };
        self.clips_tile(&ui);
        if self.open.get() && ui.get_mounted() && ui.get_view() == "clipboard" {
            self.clips_draw(&ui);
        }
    }

    /// The watcher read a copy (main.js `checkClipboard` -> `addClip`). A Snipping Tool
    /// screenshot goes to the screenshot island instead of the "copied" note (with
    /// "Ekran görüntüsü kısayolları" on); anything else gets the note when the list changed, unless
    /// it came out of Smooth's own list (`by_smooth`): that was a paste, not a copy.
    pub(crate) fn on_clip(&self, c: Copied, by_smooth: bool) {
        let mut shot_hash = None;
        let mut offered = String::new();
        let (gone, note) = {
            let mut st = self.clips.borrow_mut();
            let id = st.new_id();
            let (content, thumb, note) = match c {
                Copied::Text(t) => {
                    let len = clips::js_len(&t);
                    offered.clone_from(&t);
                    (Content::Text(t), None, Some((None, len)))
                }
                Copied::Image { hash, w, h, thumb, shot } => {
                    let note = if shot && (self.settings.borrow().shot_island || self.smooth_shows(Shows::Shots)) {
                        shot_hash = Some(hash.clone());
                        None
                    } else {
                        Some((Some((w, h)), 0))
                    };
                    (Content::Image { hash, w, h }, Some(thumb), note)
                }
            };
            (clips::add(&mut st.list, content, thumb, now_ms(), || id), note)
        };
        if let Some(gone) = gone {
            self.clips_changed(gone);
            if let Some((image, len)) = note.filter(|_| !by_smooth)
                && !(image.is_none() && self.smart_copy(&offered))
            {
                self.copy_note(image, len);
            }
        }
        if let Some(h) = shot_hash
            && let Some(ctl) = &self.clips.borrow().ctl
        {
            ctl.shot(&h);
        }
    }

    /// The folder of the state file (the `clips` folder's parent).
    pub(crate) fn state_dir(&self) -> Option<PathBuf> {
        self.clips.borrow().dir.as_ref().and_then(|d| d.parent()).map(PathBuf::from)
    }

    pub(crate) fn on_clip_thumbs(&self, list: Vec<(String, Pixels)>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !(self.open.get() && ui.get_mounted() && ui.get_view() == "clipboard") {
            return;
        }
        {
            let mut st = self.clips.borrow_mut();
            for (h, p) in &list {
                st.thumbs.insert(h.clone(), pixels_image(p));
            }
        }
        self.clips_draw(&ui);
    }

    /// The list for the search and the filter.
    fn clips_draw(&self, ui: &Island) {
        let now = now_ms();
        let (rows, ask) = {
            let mut st = self.clips.borrow_mut();
            let idx = clips::page_list(&st.list, &st.query, st.only);
            let mut ask = Vec::new();
            let mut rows = Vec::with_capacity(idx.len());
            let mut shown = Vec::with_capacity(idx.len());
            for i in idx {
                let c = &st.list[i];
                let kind = c.kind();
                let mut row = ClipRow {
                    id: c.id.as_str().into(),
                    kind: kind as i32,
                    sub: kind_name(kind).into(),
                    time: clips::ago(c.at, now).into(),
                    pinned: c.pinned,
                    ..ClipRow::default()
                };
                match &c.content {
                    Content::Text(t) => {
                        let line = clips::one_line(prefix(t.trim_start()));
                        row.title = if kind == Kind::Link { bare(&line) } else { line.as_str() }.into();
                        row.color = swatch(&line);
                    }
                    Content::Image { hash, w, h } => {
                        let thumb = st.thumbs.get(hash).cloned();
                        if thumb.is_none() && !st.asked.contains(hash) {
                            ask.push(hash.clone());
                        }
                        row.title = kind_name(kind).into();
                        row.sub = format!("{w} × {h}").into();
                        row.has_thumb = thumb.is_some();
                        row.thumb = thumb.unwrap_or_default();
                    }
                }
                shown.push(c.id.clone());
                rows.push(row);
            }
            st.asked.extend(ask.iter().cloned());
            if !shown.contains(&st.sel) {
                st.sel = shown.first().cloned().unwrap_or_default();
            }
            st.shown = shown;
            (rows, ask)
        };
        let g = ui.global::<Clips>();
        g.set_rows(ModelRc::new(VecModel::from(rows)));
        g.set_any(!self.clips.borrow().list.is_empty());
        g.set_drawn(g.get_drawn().wrapping_add(1));
        if !ask.is_empty()
            && let Some(ctl) = &self.clips.borrow().ctl
        {
            ctl.thumbs(ask);
        }
        self.clips_view(ui);
    }

    /// The chosen entry: its row, and the large view beside the list while that is on.
    fn clips_view(&self, ui: &Island) {
        let g = ui.global::<Clips>();
        let on = self.settings.borrow().clip_preview;
        g.set_preview(on);
        let mut st = self.clips.borrow_mut();
        let at = st.shown.iter().position(|id| *id == st.sel);
        g.set_sel(at.map_or(-1, |i| i32::try_from(i).unwrap_or(-1)));
        let Some(c) = st.list.iter().find(|c| c.id == st.sel).filter(|_| on) else {
            st.picture = None;
            g.set_text(SharedString::new());
            g.set_picture(slint::Image::default());
            return;
        };
        let (kind, ago) = (c.kind(), clips::ago(c.at, now_ms()));
        g.set_kind(kind as i32);
        g.set_pinned(c.pinned);
        match &c.content {
            Content::Text(t) => {
                let n = clips::js_len(t);
                let long = cut(t, VIEW_CHARS);
                g.set_text(if long.len() < t.len() { format!("{long}…").into() } else { t.as_str().into() });
                g.set_color(swatch(t));
                g.set_meta(match smart::color(t.trim()).filter(|_| kind == Kind::Color) {
                    Some((_, other)) => format!("{other} · {ago}"),
                    None => sayf!("{n} karakter · {ago}", "{n} characters · {ago}"),
                }.into());
                g.set_picture(slint::Image::default());
                st.picture = None;
            }
            Content::Image { hash, w, h } => {
                g.set_text(SharedString::new());
                g.set_meta(format!("{w} × {h} · {ago}").into());
                let hash = hash.clone();
                // The thumbnail until the real one is there.
                let (img, have) = match &st.picture {
                    Some((k, img)) if *k == hash => (img.clone(), true),
                    _ => (st.thumbs.get(&hash).cloned().unwrap_or_default(), false),
                };
                g.set_picture(img);
                if !have {
                    st.picture = None;
                    if let Some(ctl) = &st.ctl {
                        ctl.picture(&hash);
                    }
                }
            }
        }
    }

    pub(crate) fn on_clip_picture(&self, hash: String, p: &Pixels) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.clips.borrow_mut();
            // Another entry was chosen meanwhile, or the page is gone.
            if st.shown.is_empty() || st.list.iter().find(|c| c.id == st.sel).and_then(Clip::hash) != Some(hash.as_str()) {
                return;
            }
            st.picture = Some((hash, pixels_image(p)));
        }
        self.clips_view(&ui);
    }

    pub(crate) fn clips_enter(&self, ui: &Island) {
        {
            let mut st = self.clips.borrow_mut();
            (st.query, st.sel, st.only) = (String::new(), String::new(), clips::ALL);
        }
        let g = ui.global::<Clips>();
        g.set_query(SharedString::new());
        g.set_only(clips::ALL);
        self.clips_draw(ui);
    }

    /// Thumbnails, the large picture and the rows go with the page.
    pub(crate) fn clips_leave(&self, ui: &Island) {
        {
            let mut st = self.clips.borrow_mut();
            st.thumbs = HashMap::new();
            st.asked.clear();
            st.shown = Vec::new();
            st.picture = None;
        }
        let g = ui.global::<Clips>();
        g.set_rows(ModelRc::default());
        g.set_text(SharedString::new());
        g.set_picture(slint::Image::default());
    }

    fn clips_search(&self, q: &str) {
        {
            let mut st = self.clips.borrow_mut();
            st.query = q.to_string();
            // The best match is the chosen one: Enter takes it.
            st.sel.clear();
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Clips>().set_query(q.trim().into());
            self.clips_draw(&ui);
        }
    }

    fn clips_only(&self, only: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.clips.borrow_mut();
            st.only = only;
            st.sel.clear();
        }
        ui.global::<Clips>().set_only(only);
        self.clips_draw(&ui);
    }

    fn clips_choose(&self, id: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.clips.borrow_mut().sel = id.to_string();
        self.clips_view(&ui);
    }

    /// Up and down in the search.
    fn clips_step(&self, by: i32) {
        let id = {
            let st = self.clips.borrow();
            let at = st.shown.iter().position(|id| *id == st.sel).map_or(0, |i| i.saturating_add_signed(by as isize));
            st.shown.get(at.min(st.shown.len().saturating_sub(1))).cloned()
        };
        if let Some(id) = id {
            self.clips_choose(&id);
        }
    }

    fn clips_open(&self, id: &str) {
        let st = self.clips.borrow();
        let Some(c) = st.list.iter().find(|c| c.id == id && c.kind() == Kind::Link) else { return };
        if let Content::Text(t) = &c.content {
            let t = t.trim();
            adacik_win::launch(&if t.contains("://") { t.to_string() } else { format!("https://{t}") });
        }
    }

    fn clips_toggle_view(&self) {
        self.update_settings(|s| s.clip_preview = !s.clip_preview);
        if let Some(ui) = self.ui.upgrade() {
            self.clips_view(&ui);
        }
    }

    /// `clips:copy`: back onto the clipboard, then "Kopyalandı" / "Kopyalanamadı".
    /// Opened with its shortcut from another program: that is where the copied thing is to go.
    fn clips_back(self: &Rc<Self>) {
        if self.by_key() && !self.pinned.get() {
            self.bar_close();
        }
    }

    fn clips_copy(self: &Rc<Self>, id: &str) {
        let (text, hash) = {
            let st = self.clips.borrow();
            let Some(c) = st.list.iter().find(|c| c.id == id) else { return };
            match &c.content {
                Content::Text(t) => (Some(t.clone()), None),
                Content::Image { hash, .. } => (None, Some(hash.clone())),
            }
        };
        if let Some(t) = text {
            let hwnd = self.hwnd.get();
            let ok = hwnd != 0 && adacik_win::set_clipboard_text(hwnd, &t);
            self.clips_back();
            self.toast(if ok { say!("Kopyalandı", "Copied") } else { say!("Kopyalanamadı", "Could not copy") });
            return;
        }
        let Some(hash) = hash else { return };
        let st = self.clips.borrow();
        match &st.ctl {
            Some(ctl) => ctl.copy_image(&hash, |ok| {
                // Err only when the event loop is gone; nobody to tell then.
                let _ = slint::invoke_from_event_loop(move || {
                    with_ctx(|ctx| ctx.clips_back());
                    with_ctx(|ctx| ctx.toast(if ok { say!("Kopyalandı", "Copied") } else { say!("Kopyalanamadı", "Could not copy") }));
                });
            }),
            None => {
                drop(st);
                self.toast(say!("Kopyalanamadı", "Could not copy"));
            }
        }
    }

    fn clips_pin(&self, id: &str) {
        let changed = clips::toggle_pin(&mut self.clips.borrow_mut().list, id);
        if changed {
            self.clips_changed(Vec::new());
        }
    }

    fn clips_remove(&self, id: &str) {
        let r = {
            let mut st = self.clips.borrow_mut();
            // The next one takes the place of the one that goes (the last one's: the one above).
            if let Some(i) = st.shown.iter().position(|s| *s == st.sel).filter(|_| st.sel == id) {
                st.sel = st.shown.get(i + 1).or_else(|| i.checked_sub(1).and_then(|i| st.shown.get(i))).cloned().unwrap_or_default();
            }
            clips::remove(&mut st.list, id)
        };
        if let Some(gone) = r {
            self.clips_changed(gone.into_iter().collect());
        }
    }

    /// `clips:clear` (the page's trash and the settings' "Panoyu temizle"): pinned ones stay.
    pub(crate) fn clips_clear(&self) {
        let gone = clips::clear(&mut self.clips.borrow_mut().list);
        self.clips_changed(gone);
    }
}

/// Connects the `Clips` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Clips>();
    let c = ctx.clone();
    g.on_search(move |q: SharedString| c.clips_search(&q));
    let c = ctx.clone();
    g.on_copy(move |id: SharedString| c.clips_copy(&id));
    let c = ctx.clone();
    g.on_pin(move |id: SharedString| c.clips_pin(&id));
    let c = ctx.clone();
    g.on_remove(move |id: SharedString| c.clips_remove(&id));
    let c = ctx.clone();
    g.on_choose(move |id: SharedString| c.clips_choose(&id));
    let c = ctx.clone();
    g.on_step(move |by| c.clips_step(by));
    let c = ctx.clone();
    g.on_filter(move |k| c.clips_only(k));
    let c = ctx.clone();
    g.on_open(move |id: SharedString| c.clips_open(&id));
    let c = ctx.clone();
    g.on_toggle_preview(move || c.clips_toggle_view());
    let c = ctx.clone();
    g.on_clear(move || {
        c.clips_clear();
        c.toast(say!("Sabitlenmemiş öğeler temizlendi", "Cleared everything not pinned"));
    });
    ctx.clips_tile(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_look_like_the_reference() {
        let mut s = 12345;
        let a = new_id(1_700_000_000_000, &mut s);
        let b = new_id(1_700_000_000_000, &mut s);
        assert_ne!(a, b);
        assert!(a.starts_with(&base36(1_700_000_000_000)));
        assert_eq!(a.len(), base36(1_700_000_000_000).len() + 4);
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
    }

    #[test]
    fn shown_text_is_capped() {
        let long = "ğ".repeat(1000);
        assert_eq!(prefix(&long).chars().count(), SHOWN_CHARS);
        assert_eq!(prefix("kısa"), "kısa");
        assert_eq!(bare("https://www.ornek.com/a/"), "ornek.com/a");
    }
}
