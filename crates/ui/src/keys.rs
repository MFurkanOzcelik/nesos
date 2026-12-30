//! Global shortcuts and the pinned-open panel (main.js `globalShortcut`, app.js `setPinned`).
//!
//! Ctrl+Alt+N pins / unpins the panel, Ctrl+Alt+M (`settings.quickNoteKey`) opens the notes page
//! on a new note; Ctrl+Alt+S and Ctrl+Alt+K are bars to type in (crate::song, crate::command).
//! The decisions are in `adacik_core::hotkey`; the Win32 side is
//! `adacik_win::register_hotkey` (WM_HOTKEY through the island window's subclass, no polling).

use std::rc::Rc;
use std::time::Duration;

use adacik_core::hotkey::{self, Hotkey};
use slint::{ComponentHandle, SharedString};

use crate::{Ctx, Island, Keyb, with_ctx};
use adacik_core::say;

/// The quick note's "add" waits this long when the notes page was not on screen yet: the page
/// (and its editor) only exists once Slint has laid out the new view, and a focus request made
/// before that is lost. A one-shot after the first frames of the opening panel, nothing repeats.
const NOTE_FOCUS_DELAY: Duration = Duration::from_millis(60);

impl Ctx {
    /// Registers the shortcuts the settings want and releases the others. Called once the window
    /// exists and whenever the quick note switch or the Spotify connection changes. A combination another app already owns
    /// is logged and left out (tried again on the next sync); the island works without it.
    pub(crate) fn hotkeys_sync(&self) {
        let hwnd = self.hwnd.get();
        if hwnd == 0 {
            return;
        }
        let mut have = self.hotkeys.get();
        for h in Hotkey::ALL {
            let want = h.wanted(&self.settings.borrow(), self.song_linked());
            let on = have & h.bit() != 0;
            if want && !on {
                match adacik_win::register_hotkey(hwnd, h.id(), h.key()) {
                    Ok(()) => have |= h.bit(),
                    Err(e) => eprintln!("adacik: shortcut {} not available (error {e})", h.label()),
                }
            } else if !want && on {
                adacik_win::unregister_hotkey(hwnd, h.id());
                have &= !h.bit();
            }
        }
        self.hotkeys.set(have);
    }

    /// Releases every registered shortcut (the app is quitting).
    pub(crate) fn hotkeys_off(&self) {
        let hwnd = self.hwnd.get();
        for h in Hotkey::ALL {
            if hwnd != 0 && self.hotkeys.get() & h.bit() != 0 {
                adacik_win::unregister_hotkey(hwnd, h.id());
            }
        }
        self.hotkeys.set(0);
    }

    /// WM_HOTKEY, on the UI loop.
    pub(crate) fn on_hotkey(self: &Rc<Self>, id: i32) {
        match Hotkey::from_id(id) {
            Some(Hotkey::Pin) => self.set_pinned(!self.pinned.get(), false),
            // Ignored if it fires after the switch went off (a press already queued).
            Some(Hotkey::QuickNote) if self.settings.borrow().quick_note_key => self.quick_note(),
            Some(Hotkey::Song) if self.song_linked() => self.song_bar(),
            Some(Hotkey::Command) if self.settings.borrow().command_key => self.cmd_bar(),
            _ => {}
        }
    }

    /// app.js `setPinned(v, quiet)`: the flag, the header button, the panel, the message.
    pub(crate) fn set_pinned(self: &Rc<Self>, v: bool, quiet: bool) {
        self.pinned.set(v);
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_pinned(v);
        let c = hotkey::pin_change(v, quiet, self.hovering.get());
        if c.open && !self.open.get() {
            // A pending hover close or open must not undo this.
            Ctx::bump(&self.hover_gen);
            self.open_panel();
        } else if c.close && self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.close_panel();
        }
        if let Some(t) = c.toast {
            self.toast(t);
        }
    }

    /// doShot / doOcr: a capture closes the panel; a pinned one is unpinned for the duration
    /// (otherwise it would hold itself open) and pinned back by `pin_restore`.
    pub(crate) fn pin_suspend(self: &Rc<Self>) {
        let was = self.pinned.get();
        self.pin_back.set(was);
        if was {
            self.set_pinned(false, true);
        }
    }

    /// The capture is over: pin back quietly, which reopens the panel (app.js
    /// `if (wasPinned) setPinned(true, true)`).
    pub(crate) fn pin_restore(self: &Rc<Self>) {
        if self.pin_back.replace(false) {
            self.set_pinned(true, true);
        }
    }

    /// A bar to type in, or away with it when it is there already.
    pub(crate) fn bar(self: &Rc<Self>, view: &str, title: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        // A capture is running, or the island is hidden for a full-screen app.
        if self.picking.get() || self.fs_hidden.get() {
            return;
        }
        if self.open.get() && ui.get_view() == view {
            return self.bar_close();
        }
        if self.edit_on.get() {
            self.edit_end(true);
        }
        ui.set_bar_seq(ui.get_bar_seq().wrapping_add(1));
        ui.set_bar_early(SharedString::new());
        ui.set_view_title(title.into());
        ui.set_view(view.into());
        if !self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.open_panel();
        }
        // The shortcut that just arrived is what lets Windows give us the keyboard.
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::take_focus(hwnd);
        }
    }

    pub(crate) fn bar_close(self: &Rc<Self>) {
        if self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.close_panel();
        }
    }

    /// The window got or lost the keyboard: a bar was for typing, so it goes with it. When
    /// Windows refuses us the keyboard it flashes the window, and that arrives here as got and
    /// lost too; only a real one counts.
    pub(crate) fn bar_focus(self: &Rc<Self>, got: bool) {
        let had = self.bar_focused.replace(got && adacik_win::has_focus(self.hwnd.get()));
        let bar = self.ui.upgrade().is_some_and(|ui| matches!(ui.get_view().as_str(), "song" | crate::command::VIEW));
        if had && !got && bar && !self.pinned.get() {
            self.bar_close();
        }
    }

    /// Ctrl+Alt+M: the panel opens on the notes page with a new, empty note and the caret in it.
    /// The note is made by the same function as the page's "Yeni not" (`Notes.add`).
    fn quick_note(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        // A capture is running, or the island is hidden for a full-screen app: nothing to open
        // into, and the keyboard must not go to a window nobody can see.
        if self.picking.get() || self.fs_hidden.get() {
            return;
        }
        // Edit mode has no pages; leave it the way the "Bitti" button does.
        if self.edit_on.get() {
            self.edit_end(true);
        }
        let shown = self.open.get() && ui.get_mounted() && ui.get_view() == "notes";
        if ui.get_view() != "notes" {
            ui.set_view_title(SharedString::from(say!("Notlar", "Notes")));
            ui.set_view(SharedString::from("notes"));
        }
        if !self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.open_panel();
        }
        // The window takes the keyboard (it is not the foreground app when the shortcut comes);
        // the hotkey that just arrived is what lets Windows allow this.
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::take_focus(hwnd);
        }
        if shown {
            self.notes_add();
        } else {
            slint::Timer::single_shot(NOTE_FOCUS_DELAY, || with_ctx(|ctx| ctx.notes_add()));
        }
    }
}

/// A key's text that belongs in a field. Slint names the other keys with control characters and
/// U+F700 on.
fn writes(t: &str) -> bool {
    !t.is_empty() && !t.chars().any(|c| c.is_control() || matches!(c, '\u{F700}'..='\u{F8FF}'))
}

/// The header's pin button.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let c = ctx.clone();
    ui.global::<Keyb>().on_writes(|t| writes(&t));
    ui.on_pin_toggle(move || c.set_pinned(!c.pinned.get(), false));
}

#[cfg(test)]
mod tests {
    use super::writes;

    #[test]
    fn letters_write_other_keys_do_not() {
        assert!(writes("a") && writes("ş") && writes(" ") && writes("5"));
        // nothing, Shift, Return, Escape, Delete, an arrow
        for k in ["", "\u{10}", "\n", "\u{1b}", "\u{7f}", "\u{F700}"] {
            assert!(!writes(k), "{k:?}");
        }
    }
}
