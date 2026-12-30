//! Clipboard history page and tile (app.js `tClip`, `vClip`, `drawClips`; main.js `addClip`,
//! `clips:*`).
//!
//! The list itself is small (texts and image names); pictures stay on disk. Thumbnails are
//! decoded only while the page is open, for the entries it shows, and dropped when it closes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adacik_core::clips::{self, Clip, Content, Copied};
use adacik_core::event::{Patch, Pixels};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::smooth::Shows;
use crate::{ClipChip, ClipLine, Clips, Ctx, Island, now_ms, with_ctx};
use adacik_core::{say, sayf};

/// Characters of a text handed to the page / tile: they show two lines / one line of it, and a
/// copied log can be a megabyte.
const SHOWN_CHARS: usize = 400;

pub(crate) struct ClipsState {
    pub(crate) list: Vec<Clip>,
    pub(crate) ctl: Option<adacik_win::ClipControl>,
    /// The `clips` folder (image files); `None` when nothing is saved.
    dir: Option<PathBuf>,
    query: String,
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

/// Panel height of the clipboard page (drawClips `fit()`): header, the search bar, 1 to 3 rows of
/// 84 px chips with 8 px between them; capped at the page maximum (the list scrolls past it).
pub(crate) fn page_h(rows: usize) -> f64 {
    let rows = rows.clamp(1, 3) as f64;
    (crate::PAGE_TOP + 40.0 + rows * 84.0 + (rows - 1.0) * 8.0).min(crate::PAGE_MAX_H)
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
    match t.char_indices().nth(SHOWN_CHARS) {
        Some((i, _)) => &t[..i],
        None => t,
    }
}

fn pixels_image(p: &Pixels) -> slint::Image {
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h);
    slint::Image::from_rgba8(px)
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

    /// drawClips: the chips for the query and the page's height for them.
    fn clips_draw(&self, ui: &Island) {
        let now = now_ms();
        let (chips, ask) = {
            let mut st = self.clips.borrow_mut();
            let idx = clips::page_list(&st.list, &st.query);
            let mut ask = Vec::new();
            let mut chips = Vec::with_capacity(idx.len());
            let mut shown = Vec::with_capacity(idx.len());
            for i in idx {
                let c = &st.list[i];
                let ago = clips::ago(c.at, now);
                let chip = match &c.content {
                    Content::Text(t) => ClipChip {
                        id: c.id.as_str().into(),
                        text: clips::one_line(prefix(t)).into(),
                        image: false,
                        thumb: slint::Image::default(),
                        has_thumb: false,
                        meta: format!("{} karakter · {ago}", clips::js_len(t)).into(),
                        pinned: c.pinned,
                    },
                    Content::Image { hash, w, h } => {
                        let thumb = st.thumbs.get(hash).cloned();
                        if thumb.is_none() && !st.asked.contains(hash) {
                            ask.push(hash.clone());
                        }
                        ClipChip {
                            id: c.id.as_str().into(),
                            text: SharedString::new(),
                            image: true,
                            has_thumb: thumb.is_some(),
                            thumb: thumb.unwrap_or_default(),
                            meta: sayf!("Görsel · {w}×{h} · {ago}", "Picture · {w}×{h} · {ago}").into(),
                            pinned: c.pinned,
                        }
                    }
                };
                shown.push(c.id.clone());
                chips.push(chip);
            }
            st.asked.extend(ask.iter().cloned());
            st.shown = shown;
            (chips, ask)
        };
        let h = page_h(chips.len().div_ceil(4));
        ui.global::<Clips>().set_chips(ModelRc::new(VecModel::from(chips)));
        if !ask.is_empty()
            && let Some(ctl) = &self.clips.borrow().ctl
        {
            ctl.thumbs(ask);
        }
        if self.clip_page_h.replace(h) != h {
            self.apply_view_size(ui);
        }
    }

    pub(crate) fn clips_page_h(&self) -> f64 {
        self.clip_page_h.get()
    }

    pub(crate) fn clips_enter(&self, ui: &Island) {
        ui.global::<Clips>().set_query(self.clips.borrow().query.as_str().into());
        self.clips_draw(ui);
    }

    /// Thumbnails and chips go with the page.
    pub(crate) fn clips_leave(&self, ui: &Island) {
        {
            let mut st = self.clips.borrow_mut();
            st.thumbs = HashMap::new();
            st.asked.clear();
            st.shown = Vec::new();
        }
        ui.global::<Clips>().set_chips(ModelRc::default());
    }

    fn clips_search(&self, q: &str) {
        self.clips.borrow_mut().query = q.to_string();
        if let Some(ui) = self.ui.upgrade() {
            // The empty-state text ("Eşleşen öğe yok" vs "Henüz bir şey kopyalanmadı") reads it.
            ui.global::<Clips>().set_query(q.trim().into());
            self.clips_draw(&ui);
        }
    }

    /// `clips:copy`: back onto the clipboard, then "Kopyalandı" / "Kopyalanamadı".
    fn clips_copy(&self, id: &str) {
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
            self.toast(if ok { say!("Kopyalandı", "Copied") } else { say!("Kopyalanamadı", "Could not copy") });
            return;
        }
        let Some(hash) = hash else { return };
        let st = self.clips.borrow();
        match &st.ctl {
            Some(ctl) => ctl.copy_image(&hash, |ok| {
                // Err only when the event loop is gone; nobody to tell then.
                let _ = slint::invoke_from_event_loop(move || {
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
        let r = clips::remove(&mut self.clips.borrow_mut().list, id);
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
    }
}
