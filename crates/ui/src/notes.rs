//! Notes page and tile (app.js `vNotes`, `tNotes`).
//!
//! The notes live in memory as the `notes` key of the state file and are written through the
//! saver on every edit (its 300 ms debounce turns a burst of typing into one write), as app.js
//! `save('notes')` did.
//!
//! The page has two views (C5): a grid of note cards and a full-width editor for one note. The
//! page always opens on the grid; a card, "Yeni not" or [`Ctx::notes_add`] opens the editor.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::event::Patch;
use adacik_core::notes::{self, Note};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, NoteItem, Notes, now_ms, with_ctx};
use adacik_core::say;

/// A note with text is deleted only by a second press within this long (one stray click must not
/// lose it); the button's armed look goes 50 ms after it.
const ARM: Duration = Duration::from_millis(3000);
const ARM_LOOK: Duration = Duration::from_millis(3050);

pub(crate) struct NotesState {
    pub(crate) list: Vec<Note>,
    sel: usize,
    armed: Option<Instant>,
    /// The editor (not the grid) is showing, or will show when the page opens: `notes_add` may
    /// run before the page is entered (the quick note shortcut opens the panel on it).
    editing: bool,
    /// The page's card model while it is open; `None` = the page is not shown.
    items: Option<Rc<VecModel<NoteItem>>>,
}

impl NotesState {
    pub(crate) fn new(list: Vec<Note>) -> NotesState {
        NotesState { list, sel: 0, armed: None, editing: false, items: None }
    }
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

    /// vNotes `draw()`: the cards, and the selected note in the editor.
    fn notes_draw(&self, ui: &Island) {
        let mut st = self.notes.borrow_mut();
        if st.list.is_empty() {
            st.list.push(Note::new(now_ms()));
        }
        st.sel = st.sel.min(st.list.len() - 1);
        let rows: Vec<NoteItem> = st
            .list
            .iter()
            .map(|n| NoteItem { title: n.title().into(), body: n.preview().into(), blank: n.is_blank() })
            .collect();
        let m = Rc::new(VecModel::from(rows));
        st.items = Some(m.clone());
        let g = ui.global::<Notes>();
        g.set_items(ModelRc::from(m));
        g.set_sel(st.sel as i32);
        g.set_text(st.list[st.sel].text.as_str().into());
        g.set_load(g.get_load().wrapping_add(1));
        g.set_editing(st.editing);
    }

    /// The caret goes into the editor, after the note's last character (the page puts it there
    /// once the editor is shown; see `NotesPage`).
    fn notes_caret(&self, ui: &Island) {
        let st = self.notes.borrow();
        let len = st.list.get(st.sel).map_or(0, |n| n.text.len());
        let g = ui.global::<Notes>();
        g.set_caret_at(i32::try_from(len).unwrap_or(i32::MAX));
        g.set_caret(true);
    }

    pub(crate) fn notes_enter(&self, ui: &Island) {
        self.notes_draw(ui);
        if self.notes.borrow().editing {
            self.notes_caret(ui);
        }
    }

    /// Runs on every page change and on unmount; only a real leave (another page, or the panel's
    /// content gone) drops the cards and sends the next visit back to the grid. A change *to* the
    /// notes page keeps `editing`, which `notes_add` may have set just before.
    pub(crate) fn notes_leave(&self, ui: &Island) {
        if ui.get_mounted() && ui.get_view() == "notes" {
            return;
        }
        {
            let mut st = self.notes.borrow_mut();
            st.items = None;
            st.editing = false;
        }
        let g = ui.global::<Notes>();
        g.set_items(ModelRc::default());
        g.set_text(SharedString::new());
        g.set_editing(false);
        g.set_caret(false);
        self.notes_disarm(ui);
    }

    /// A card: its note in the editor, with the caret at the end.
    fn notes_select(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.notes.borrow_mut();
            let Ok(i) = usize::try_from(i) else { return };
            if i >= st.list.len() {
                return;
            }
            st.sel = i;
            st.editing = true;
        }
        self.notes_draw(&ui);
        self.notes_caret(&ui);
    }

    /// Back arrow / Esc in the editor: the grid again, its cards redrawn from the edited text.
    /// An empty note stays, as it did in the Electron list (only "Notu sil" removes notes).
    fn notes_back(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.notes.borrow_mut().editing = false;
        self.notes_disarm(&ui);
        self.notes_draw(&ui);
    }

    /// `ta.oninput`: the text and the tile follow every keystroke. The cards are hidden behind
    /// the editor, so they are redrawn once on the way back (`notes_back`), not per key.
    fn notes_edited(&self, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.notes.borrow_mut();
            let sel = st.sel;
            let Some(n) = st.list.get_mut(sel) else { return };
            n.text = text.to_string();
        }
        if self.notes.borrow().sel == 0 {
            self.notes_tile(&ui);
        }
        self.notes_save();
    }

    /// "Yeni not" (header button, the grid's "+" card, and the quick note shortcut
    /// in crate::keys): an empty note on top, opened in the editor with the caret in it.
    ///
    /// Safe with the panel closed or on another page: the note is made and saved at once, and
    /// the editor opens when the notes page is next entered (the caller switches the view to
    /// "notes" and opens the panel, before or after this call).
    pub(crate) fn notes_add(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let shown = {
            let mut st = self.notes.borrow_mut();
            st.list.insert(0, Note::new(now_ms()));
            st.sel = 0;
            st.editing = true;
            st.items.is_some()
        };
        self.notes_save();
        self.notes_tile(&ui);
        if shown {
            self.notes_draw(&ui);
            self.notes_caret(&ui);
        }
    }

    /// A note written elsewhere (crate::command).
    pub(crate) fn notes_put(&self, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.notes.borrow_mut().list.insert(0, Note { text: text.into(), ..Note::new(now_ms()) });
        self.notes_save();
        self.notes_tile(&ui);
    }

    /// "Notu sil": a note with text needs a second press within 3 s.
    fn notes_remove(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let now = Instant::now();
        let ask = {
            let st = self.notes.borrow();
            let has_text = st.list.get(st.sel).is_some_and(|n| !n.text.trim().is_empty());
            has_text && st.armed.is_none_or(|t| now > t)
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
            if st.list.is_empty() {
                st.list.push(Note::new(now_ms()));
            }
            st.sel = 0;
            // the note is gone: back to the grid (the button is only in the editor)
            st.editing = false;
        }
        self.notes_save();
        self.notes_draw(&ui);
        self.notes_tile(&ui);
    }

    fn notes_disarm(&self, ui: &Island) {
        self.note_arm_timer.stop();
        self.notes.borrow_mut().armed = None;
        ui.global::<Notes>().set_arm(false);
    }
}

/// Connects the `Notes` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Notes>();
    let c = ctx.clone();
    g.on_select(move |i| c.notes_select(i));
    let c = ctx.clone();
    g.on_edited(move |t: SharedString| c.notes_edited(&t));
    let c = ctx.clone();
    g.on_add(move || c.notes_add());
    let c = ctx.clone();
    g.on_remove(move || c.notes_remove());
    let c = ctx.clone();
    g.on_back(move || c.notes_back());
    ctx.notes_tile(ui);
}
