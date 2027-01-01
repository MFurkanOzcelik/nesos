//! Notes page and tile (app.js `vNotes`, `tNotes`).
//!
//! The notes live in memory as the `notes` key of the state file and are written through the
//! saver on every edit (its 300 ms debounce turns a burst of typing into one write), as app.js
//! `save('notes')` did.
//!
//! The page shows the list, with a search, and the open note beside it: a title and blocks of
//! text or lines to tick off (`adacik_core::notes::Block`). Typing changes only the block's text
//! here; the fields are made anew only when the blocks themselves change.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::event::Patch;
use adacik_core::notes::{self, Block, Note, Spot};
use adacik_core::{lang, notif, say};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, NoteBlock, NoteItem, Notes, now_ms, with_ctx};

/// A note with text is deleted only by a second press within this long (one stray click must not
/// lose it); the button's armed look goes 50 ms after it.
const ARM: Duration = Duration::from_millis(3000);
const ARM_LOOK: Duration = Duration::from_millis(3050);

pub(crate) struct NotesState {
    pub(crate) list: Vec<Note>,
    /// The open note.
    sel: usize,
    title: String,
    blocks: Vec<Block>,
    query: String,
    /// The notes the list shows, as places in `list`.
    shown: Vec<usize>,
    armed: Option<Instant>,
    /// A new note was made: the caret goes into its title once the page shows it (`notes_add` may
    /// run before the page is entered, the quick note shortcut opens the panel on it).
    fresh: bool,
    /// The page's list while it is open; `None` = the page is not shown.
    items: Option<Rc<VecModel<NoteItem>>>,
    /// See `NoteBlock.gen`.
    made: i32,
}

impl NotesState {
    pub(crate) fn new(list: Vec<Note>) -> NotesState {
        NotesState {
            list,
            sel: 0,
            title: String::new(),
            blocks: Vec::new(),
            query: String::new(),
            shown: Vec::new(),
            armed: None,
            fresh: false,
            items: None,
            made: 0,
        }
    }
}

/// "Bugün", "Dün", "28 Ara"; empty when the day is not known.
fn day(at: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    let (d, today) = (adacik_win::local_stamp(at), adacik_win::local_stamp(now_ms()));
    let yesterday = adacik_win::local_stamp(now_ms() - 86_400_000);
    let same = |a: notif::LocalStamp, b: notif::LocalStamp| (a.year, a.month, a.day) == (b.year, b.month, b.day);
    if same(d, today) || same(d, yesterday) { notif::day_label(d, today) } else { format!("{} {}", d.day, lang::month_short(d.month.into())) }
}

fn item(n: &Note) -> NoteItem {
    NoteItem {
        title: n.title().into(),
        sub: n.preview().into(),
        day: day(n.when()).into(),
        pinned: n.pinned,
        blank: n.is_blank(),
    }
}

fn int(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

fn place(i: i32) -> usize {
    usize::try_from(i).unwrap_or(0)
}

impl Ctx {
    /// The tile's line, from the first note.
    pub(crate) fn notes_tile(&self, ui: &Island) {
        let line = notes::tile_line(&self.notes.borrow().list).to_string();
        ui.global::<Notes>().set_tile_line(line.into());
    }

    fn notes_save(&self) {
        let v = notes::to_value(&self.notes.borrow().list);
        self.save(Patch::Set { key: "notes".into(), value: v });
    }

    /// The list on the left, for the search.
    fn notes_rows(&self, ui: &Island) {
        let mut st = self.notes.borrow_mut();
        st.shown = notes::find(&st.list, &st.query);
        let rows: Vec<NoteItem> = st.shown.iter().map(|&i| item(&st.list[i])).collect();
        let m = Rc::new(VecModel::from(rows));
        st.items = Some(m.clone());
        let at = st.shown.iter().position(|&i| i == st.sel);
        let g = ui.global::<Notes>();
        g.set_items(ModelRc::from(m));
        g.set_sel(at.map_or(-1, int));
        g.set_any(!st.list.is_empty());
        g.set_has(st.sel < st.list.len());
        g.set_pinned(st.list.get(st.sel).is_some_and(|n| n.pinned));
    }

    /// The open note's fields, made anew from its blocks.
    fn notes_blocks(&self, ui: &Island) {
        let mut st = self.notes.borrow_mut();
        st.made = st.made.wrapping_add(1);
        let made = st.made;
        let rows: Vec<NoteBlock> = st
            .blocks
            .iter()
            .map(|b| NoteBlock { todo: b.todo, done: b.done, text: b.text.as_str().into(), r#gen: made })
            .collect();
        ui.global::<Notes>().set_blocks(ModelRc::new(VecModel::from(rows)));
    }

    /// The open note from its text.
    fn notes_open(&self, ui: &Island) {
        {
            let mut st = self.notes.borrow_mut();
            st.sel = st.sel.min(st.list.len().saturating_sub(1));
            let (title, blocks) = st.list.get(st.sel).map(|n| notes::open(&n.text)).unwrap_or_default();
            (st.title, st.blocks) = (title, blocks);
            let g = ui.global::<Notes>();
            g.set_title(st.title.as_str().into());
            g.set_load(g.get_load().wrapping_add(1));
            g.set_at_row(-1);
        }
        self.notes_blocks(ui);
    }

    /// The caret goes into a field (-1: the title) once it is there; see `NoteLine`.
    fn notes_caret(&self, ui: &Island, row: i32, at: usize) {
        let g = ui.global::<Notes>();
        g.set_caret_row(row);
        g.set_caret_at(int(at));
        g.set_caret(true);
    }

    /// Notes with nothing in them go: an opened and abandoned "Yeni not" must not stay behind as
    /// one more "Adsız" entry. `keep` stays whatever is in it; returns its new place.
    fn notes_sweep(&self, ui: &Island, keep: Option<usize>) -> Option<usize> {
        let (changed, kept) = {
            let mut st = self.notes.borrow_mut();
            let n = st.list.len();
            let kept = keep.map(|k| st.list[..k.min(n)].iter().filter(|n| !n.is_blank()).count());
            let mut i = 0;
            st.list.retain(|n| {
                i += 1;
                keep == Some(i - 1) || !n.is_blank()
            });
            (st.list.len() != n, kept)
        };
        if changed {
            self.notes_save();
            self.notes_tile(ui);
        }
        kept
    }

    pub(crate) fn notes_enter(&self, ui: &Island) {
        let fresh = std::mem::take(&mut self.notes.borrow_mut().fresh);
        if !fresh {
            self.notes_sweep(ui, None);
            self.notes.borrow_mut().sel = 0;
        }
        self.notes.borrow_mut().query.clear();
        ui.global::<Notes>().set_query(SharedString::new());
        self.notes_open(ui);
        self.notes_rows(ui);
        if fresh {
            self.notes_caret(ui, -1, 0);
        }
    }

    /// Runs on every page change and on unmount; only a real leave (another page, or the panel's
    /// content gone) drops what the page shows. A change *to* the notes page keeps `fresh`, which
    /// `notes_add` may have set just before.
    pub(crate) fn notes_leave(&self, ui: &Island) {
        if ui.get_mounted() && ui.get_view() == "notes" || self.notes.borrow().items.is_none() {
            return;
        }
        {
            let mut st = self.notes.borrow_mut();
            (st.items, st.shown, st.blocks, st.title) = Default::default();
            st.fresh = false;
        }
        let g = ui.global::<Notes>();
        g.set_items(ModelRc::default());
        g.set_blocks(ModelRc::default());
        g.set_title(SharedString::new());
        g.set_has(false);
        g.set_sel(-1);
        g.set_caret(false);
        g.set_typing(false);
        self.notes_disarm(ui);
        self.notes_sweep(ui, None);
    }

    /// An entry of the list.
    fn notes_select(&self, row: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(i) = self.notes.borrow().shown.get(place(row)).copied() else { return };
        if i == self.notes.borrow().sel {
            return;
        }
        self.notes_disarm(&ui);
        let i = self.notes_sweep(&ui, Some(i)).unwrap_or(0);
        self.notes.borrow_mut().sel = i;
        self.notes_open(&ui);
        self.notes_rows(&ui);
    }

    fn notes_search(&self, q: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.notes.borrow_mut().query = q.to_string();
        self.notes_rows(&ui);
    }

    /// The open note was changed: its text, its place on top and its entry follow.
    fn notes_store(&self, ui: &Island) {
        let moved = {
            let mut st = self.notes.borrow_mut();
            let text = notes::close(&st.title, &st.blocks);
            let (sel, searching) = (st.sel, !st.query.trim().is_empty());
            let Some(n) = st.list.get_mut(sel) else { return };
            if n.text == text {
                return;
            }
            n.text = text;
            n.at = now_ms();
            // While a search is on the list stays as it is.
            let to = if searching { sel } else { notes::lift(&mut st.list, sel) };
            st.sel = to;
            to != sel
        };
        if moved {
            self.notes_rows(ui);
        } else {
            let st = self.notes.borrow();
            if let (Some(m), Some(row)) = (&st.items, st.shown.iter().position(|&i| i == st.sel)) {
                let new = item(&st.list[st.sel]);
                if m.row_data(row).as_ref() != Some(&new) {
                    m.set_row_data(row, new);
                }
            }
        }
        self.notes_tile(ui);
        self.notes_save();
    }

    /// Something that may rearrange the blocks: where it says the caret goes, the fields are made
    /// anew.
    fn notes_edit(&self, f: impl FnOnce(&mut NotesState) -> Option<(i32, usize)>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let to = f(&mut self.notes.borrow_mut());
        if let Some((row, at)) = to {
            self.notes_blocks(&ui);
            self.notes_caret(&ui, row, at);
        }
        self.notes_store(&ui);
    }

    /// The title, as it is typed. A text pasted with several lines goes on in the note.
    fn notes_title(&self, t: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        if t.contains('\n') {
            let whole = {
                let st = self.notes.borrow();
                let body = notes::close("", &st.blocks);
                format!("{}{body}", t.replace('\r', ""))
            };
            let mut st = self.notes.borrow_mut();
            (st.title, st.blocks) = notes::open(&whole);
            let g = ui.global::<Notes>();
            g.set_title(st.title.as_str().into());
            g.set_load(g.get_load().wrapping_add(1));
            drop(st);
            self.notes_blocks(&ui);
            self.notes_caret(&ui, 0, 0);
        } else {
            self.notes.borrow_mut().title = t.to_string();
        }
        self.notes_store(&ui);
    }

    /// Enter in the title: what is after the caret becomes the note's first line.
    fn notes_title_enter(&self, at: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let rest = {
            let mut st = self.notes.borrow_mut();
            let at = place(at).min(st.title.len());
            if st.title.is_char_boundary(at) { st.title.split_off(at) } else { String::new() }
        };
        if !rest.is_empty() {
            let g = ui.global::<Notes>();
            g.set_title(self.notes.borrow().title.as_str().into());
            g.set_load(g.get_load().wrapping_add(1));
        }
        self.notes_edit(|st| {
            match st.blocks.first_mut() {
                Some(b) if !b.todo && b.text.is_empty() => b.text = rest,
                Some(b) if !b.todo => b.text = format!("{rest}\n{}", b.text),
                _ => st.blocks.insert(0, Block { text: rest, ..Block::default() }),
            }
            Some((0, 0))
        });
    }

    fn notes_back(&self, row: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let len = self.notes.borrow().title.len();
        self.notes_edit(|st| {
            let NotesState { blocks, title, .. } = st;
            Some(notes::back(blocks, place(row), title).map_or((-1, len), spot))
        });
        let st = self.notes.borrow();
        if st.title.len() != len {
            let g = ui.global::<Notes>();
            g.set_title(st.title.as_str().into());
            g.set_load(g.get_load().wrapping_add(1));
        }
    }

    /// Up and down leave a field for the one before or after it.
    fn notes_step(&self, row: i32, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let to = row + by;
        let at = {
            let st = self.notes.borrow();
            if by > 0 { 0 } else { st.blocks.get(place(to)).filter(|_| to >= 0).map_or(st.title.len(), |b| b.text.len()) }
        };
        self.notes_caret(&ui, to.max(-1), at);
    }

    /// The box of a line to tick off.
    fn notes_tick(&self, row: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let new = {
            let mut st = self.notes.borrow_mut();
            let made = st.made;
            let Some(b) = st.blocks.get_mut(place(row)) else { return };
            b.done = !b.done;
            NoteBlock { todo: true, done: b.done, text: b.text.as_str().into(), r#gen: made }
        };
        ui.global::<Notes>().get_blocks().set_row_data(place(row), new);
        self.notes_store(&ui);
    }

    /// "Yapılacak satırı": the line the caret is in, or a new one at the end.
    fn notes_toggle(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Notes>();
        let (row, pos) = (g.get_at_row(), place(g.get_at_pos()));
        self.notes_edit(|st| {
            let at = if row >= 0 && place(row) < st.blocks.len() {
                (place(row), pos)
            } else {
                match st.blocks.as_slice() {
                    [b] if !b.todo && b.text.is_empty() => {}
                    _ => st.blocks.push(Block::default()),
                }
                (st.blocks.len() - 1, 0)
            };
            Some(spot(notes::toggle(&mut st.blocks, at)))
        });
    }

    /// "Yeni not" (the header's button, the empty page's, and the quick note shortcut in
    /// crate::keys): an empty note on top with the caret in its title.
    ///
    /// Safe with the panel closed or on another page: the note is made at once, and the page
    /// opens on it when it is next entered (the caller switches the view to "notes" and opens the
    /// panel, before or after this call).
    pub(crate) fn notes_add(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.notes_sweep(&ui, None);
        let shown = {
            let mut st = self.notes.borrow_mut();
            st.list.insert(0, Note::new(now_ms()));
            st.sel = notes::lift(&mut st.list, 0);
            st.query.clear();
            st.fresh = st.items.is_none();
            st.items.is_some()
        };
        self.notes_tile(&ui);
        if shown {
            ui.global::<Notes>().set_query(SharedString::new());
            self.notes_disarm(&ui);
            self.notes_open(&ui);
            self.notes_rows(&ui);
            self.notes_caret(&ui, -1, 0);
        }
    }

    /// A note written elsewhere (crate::command).
    pub(crate) fn notes_put(&self, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.notes.borrow_mut();
            st.list.insert(0, Note { text: text.into(), ..Note::new(now_ms()) });
            notes::lift(&mut st.list, 0);
        }
        self.notes_save();
        self.notes_tile(&ui);
    }

    fn notes_pin(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.notes.borrow_mut();
            let sel = st.sel;
            let Some(n) = st.list.get_mut(sel) else { return };
            n.pinned = !n.pinned;
            st.sel = notes::lift(&mut st.list, sel);
        }
        self.notes_rows(&ui);
        self.notes_tile(&ui);
        self.notes_save();
    }

    fn notes_copy(&self) {
        let text = {
            let st = self.notes.borrow();
            st.list.get(st.sel).filter(|n| !n.is_blank()).map(Note::plain)
        };
        let Some(text) = text else { return };
        let hwnd = self.hwnd.get();
        let ok = hwnd != 0 && adacik_win::set_clipboard_text(hwnd, &text);
        self.toast(if ok { say!("Kopyalandı", "Copied") } else { say!("Kopyalanamadı", "Could not copy") });
    }

    /// "Notu sil": a note with text needs a second press within 3 s.
    fn notes_remove(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let now = Instant::now();
        let ask = {
            let st = self.notes.borrow();
            st.list.get(st.sel).is_some_and(|n| !n.is_blank()) && st.armed.is_none_or(|t| now > t)
        };
        if ask {
            self.notes.borrow_mut().armed = Some(now + ARM);
            ui.global::<Notes>().set_arm(true);
            self.toast(say!("Notu silmek için tekrar bas", "Press again to delete the note"));
            self.note_arm_timer.start(slint::TimerMode::SingleShot, ARM_LOOK, || {
                with_ctx(|ctx| {
                    if let Some(ui) = ctx.ui.upgrade() {
                        ctx.notes_disarm(&ui);
                    }
                });
            });
            return;
        }
        self.notes_disarm(&ui);
        {
            let mut st = self.notes.borrow_mut();
            let sel = st.sel;
            if sel < st.list.len() {
                st.list.remove(sel);
            }
        }
        // The one that takes its place opens.
        self.notes_open(&ui);
        self.notes_rows(&ui);
        self.notes_save();
        self.notes_tile(&ui);
    }

    fn notes_disarm(&self, ui: &Island) {
        self.note_arm_timer.stop();
        self.notes.borrow_mut().armed = None;
        ui.global::<Notes>().set_arm(false);
    }
}

fn spot(s: Spot) -> (i32, usize) {
    (int(s.0), s.1)
}

/// Connects the `Notes` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Notes>();
    macro_rules! on {
        ($on:ident, |$c:ident $(, $a:ident: $t:ty)*| $do:expr) => {{
            let $c = ctx.clone();
            g.$on(move |$($a: $t),*| $do);
        }};
    }
    on!(on_search, |c, q: SharedString| c.notes_search(&q));
    on!(on_select, |c, i: i32| c.notes_select(i));
    on!(on_add, |c| c.notes_add());
    on!(on_remove, |c| c.notes_remove());
    on!(on_pin, |c| c.notes_pin());
    on!(on_copy, |c| c.notes_copy());
    on!(on_title_typed, |c, t: SharedString| c.notes_title(&t));
    on!(on_title_enter, |c, at: i32| c.notes_title_enter(at));
    on!(on_typed, |c, i: i32, t: SharedString, at: i32| {
        c.notes_edit(|st| notes::typed(&mut st.blocks, place(i), &t, place(at)).map(spot));
    });
    on!(on_enter, |c, i: i32, at: i32| c.notes_edit(|st| Some(spot(notes::enter(&mut st.blocks, (place(i), place(at)))))));
    on!(on_back, |c, i: i32| c.notes_back(i));
    on!(on_step, |c, i: i32, by: i32| c.notes_step(i, by));
    on!(on_tick, |c, i: i32| c.notes_tick(i));
    on!(on_toggle, |c| c.notes_toggle());
    on!(on_tail, |c| c.notes_edit(|st| Some(spot(notes::tail(&mut st.blocks)))));
    ctx.notes_tile(ui);
}
