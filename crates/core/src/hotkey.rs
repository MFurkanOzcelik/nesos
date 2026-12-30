//! Global keyboard shortcuts and the "pinned open" panel (app.js `setPinned`, main.js
//! `globalShortcut`).
//!
//! The registration itself is Win32 (`adacik_win::register_hotkey`); this module only says which
//! shortcuts exist, which of them the settings want, and what pinning does to the panel, so that
//! the decisions can be tested without a window.

use crate::settings::Settings;
use crate::say;

/// A system-wide shortcut of the island, always Ctrl+Alt+<key>.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    /// Ctrl+Alt+N: pin the panel open / unpin it (Electron's only global shortcut).
    Pin,
    /// Ctrl+Alt+M: open the notes page on a new note (new in the Rust version; N was taken by
    /// the pin, so the user picked M).
    QuickNote,
    /// Ctrl+Alt+S: search for a song (once Spotify is connected).
    Song,
    /// Ctrl+Alt+K: the command bar.
    Command,
}

impl Hotkey {
    pub const ALL: [Hotkey; 4] = [Hotkey::Pin, Hotkey::QuickNote, Hotkey::Song, Hotkey::Command];

    /// The id given to RegisterHotKey and reported back by WM_HOTKEY. Must stay within
    /// 0x0000..=0xBFFF (the range Windows reserves for applications).
    pub fn id(self) -> i32 {
        match self {
            Hotkey::Pin => 1,
            Hotkey::QuickNote => 2,
            Hotkey::Song => 3,
            Hotkey::Command => 4,
        }
    }

    pub fn from_id(id: i32) -> Option<Hotkey> {
        Hotkey::ALL.into_iter().find(|h| h.id() == id)
    }

    /// The letter after Ctrl+Alt (also its virtual-key code: VK_A..VK_Z are the ASCII capitals).
    pub fn key(self) -> u8 {
        match self {
            Hotkey::Pin => b'N',
            Hotkey::QuickNote => b'M',
            Hotkey::Song => b'S',
            Hotkey::Command => b'K',
        }
    }

    /// "Ctrl+Alt+N", for logs and tooltips.
    pub fn label(self) -> String {
        format!("Ctrl+Alt+{}", self.key() as char)
    }

    /// Bit of this shortcut in a "registered" mask.
    pub fn bit(self) -> u8 {
        1 << (self.id() - 1)
    }

    /// Whether the settings want the shortcut registered. The pin has no switch (Electron
    /// registered it unconditionally); the quick note has `settings.quickNoteKey`; the song
    /// search comes with the Spotify connection (`spotify`).
    pub fn wanted(self, s: &Settings, spotify: bool) -> bool {
        match self {
            Hotkey::Pin => true,
            Hotkey::Command => s.command_key,
            Hotkey::QuickNote => s.quick_note_key,
            Hotkey::Song => spotify,
        }
    }
}

/// What a pin change does to the panel (app.js `setPinned(v, quiet)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinChange {
    /// Open the panel (pinning always opens it).
    pub open: bool,
    /// Close the panel: unpinned while the cursor is elsewhere, unless the change is quiet
    /// (Esc closes by itself; a capture flow handles the panel on its own).
    pub close: bool,
    /// The short message under the island; none for a quiet change.
    pub toast: Option<&'static str>,
}

/// `setPinned(pinned, quiet)` with the cursor `hovering` the island.
pub fn pin_change(pinned: bool, quiet: bool, hovering: bool) -> PinChange {
    PinChange {
        open: pinned,
        close: !pinned && !hovering && !quiet,
        toast: match (quiet, pinned) {
            (true, _) => None,
            (false, true) => Some(say!("Açık sabitlendi", "Pinned open")),
            (false, false) => Some(say!("Sabitleme kaldırıldı", "Unpinned")),
        },
    }
}

/// Leaving the island closes the open panel unless something holds it (app.js `onHover`):
/// pinned, a text field has the keyboard, the colour picker / a capture is up, or a dialog or a
/// move asked to keep it a moment (`ui.keepUntil`).
pub fn leave_closes(pinned: bool, typing: bool, picking: bool, held: bool) -> bool {
    !pinned && !typing && !picking && !held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_bits_differ() {
        for h in Hotkey::ALL {
            assert_eq!(Hotkey::from_id(h.id()), Some(h));
            assert!((0..=0xBFFF).contains(&h.id()));
        }
        assert_eq!(Hotkey::from_id(0), None);
        assert_eq!(Hotkey::from_id(99), None);
        assert_ne!(Hotkey::Pin.bit(), Hotkey::QuickNote.bit());
    }

    #[test]
    fn keys_are_the_chosen_letters() {
        assert_eq!(Hotkey::Pin.label(), "Ctrl+Alt+N");
        assert_eq!(Hotkey::QuickNote.label(), "Ctrl+Alt+M");
        assert_eq!(Hotkey::Command.label(), "Ctrl+Alt+K");
    }

    #[test]
    fn quick_note_follows_its_switch_pin_is_always_on() {
        let mut s = Settings::default();
        assert!(Hotkey::Pin.wanted(&s, false));
        assert!(Hotkey::QuickNote.wanted(&s, false), "on by default");
        assert!(!Hotkey::Song.wanted(&s, false));
        assert!(Hotkey::Song.wanted(&s, true));
        s.quick_note_key = false;
        assert!(Hotkey::Pin.wanted(&s, true));
        assert!(!Hotkey::QuickNote.wanted(&s, true));
        assert!(Hotkey::Command.wanted(&s, false));
        s.command_key = false;
        assert!(!Hotkey::Command.wanted(&s, false));
    }

    #[test]
    fn pinning_opens_and_says_so() {
        let c = pin_change(true, false, false);
        assert!(c.open && !c.close);
        assert_eq!(c.toast, Some("Açık sabitlendi"));
        // Quietly re-pinned after a capture: opens, no message.
        let c = pin_change(true, true, false);
        assert!(c.open && !c.close && c.toast.is_none());
    }

    #[test]
    fn unpinning_closes_only_away_from_the_cursor_and_not_quietly() {
        let c = pin_change(false, false, false);
        assert!(!c.open && c.close);
        assert_eq!(c.toast, Some("Sabitleme kaldırıldı"));
        let c = pin_change(false, false, true);
        assert!(!c.open && !c.close, "the cursor is on it: stays open");
        assert_eq!(c.toast, Some("Sabitleme kaldırıldı"));
        // Esc / a capture: the caller closes it; no message.
        let c = pin_change(false, true, false);
        assert!(!c.open && !c.close && c.toast.is_none());
    }

    #[test]
    fn pinned_panel_survives_leaving() {
        assert!(leave_closes(false, false, false, false));
        assert!(!leave_closes(true, false, false, false));
        assert!(!leave_closes(false, true, false, false));
        assert!(!leave_closes(false, false, true, false));
        assert!(!leave_closes(false, false, false, true));
    }
}
