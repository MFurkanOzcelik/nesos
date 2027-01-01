//! Global keyboard shortcuts and the "pinned open" panel (app.js `setPinned`, main.js
//! `globalShortcut`).
//!
//! The registration itself is Win32 (`adacik_win::register_hotkey`); this module only says which
//! shortcuts exist, which of them the settings want, and what pinning does to the panel, so that
//! the decisions can be tested without a window.

use crate::settings::Settings;
use crate::say;

/// A system-wide shortcut of the island, always Ctrl+Alt+<key>.
///
/// Ctrl+Alt is AltGr on a Turkish keyboard, so a letter that writes something with AltGr there
/// (Q `@`, E `€`, T `₺`, A `æ`, S `ß`) is not to be taken; the user chose S knowing that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    /// Pin the panel open / unpin it (Electron's only global shortcut).
    Pin,
    /// Open the notes page on a new note (N was taken by the pin, so the user picked M).
    QuickNote,
    /// Search for a song (once Spotify is connected).
    Song,
    /// The command bar.
    Command,
    /// The clipboard history.
    Clipboard,
    /// Read the text in a part of the screen.
    CaptureText,
    /// Pick a colour from the screen.
    PickColor,
    /// Do not disturb, on or off.
    Dnd,
    /// The command bar for one thing: a new reminder.
    Reminder,
    /// The translation page.
    Translate,
    /// The timer page.
    Timer,
    /// The file shelf.
    Shelf,
}

impl Hotkey {
    /// In the order of the settings page.
    pub const ALL: [Hotkey; 12] = [
        Hotkey::Command,
        Hotkey::Clipboard,
        Hotkey::CaptureText,
        Hotkey::PickColor,
        Hotkey::Reminder,
        Hotkey::QuickNote,
        Hotkey::Translate,
        Hotkey::Timer,
        Hotkey::Shelf,
        Hotkey::Song,
        Hotkey::Dnd,
        Hotkey::Pin,
    ];

    /// The id given to RegisterHotKey and reported back by WM_HOTKEY. Must stay within
    /// 0x0000..=0xBFFF (the range Windows reserves for applications).
    pub fn id(self) -> i32 {
        self as i32 + 1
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
            Hotkey::Clipboard => b'V',
            Hotkey::CaptureText => b'O',
            Hotkey::PickColor => b'R',
            Hotkey::Dnd => b'D',
            Hotkey::Reminder => b'H',
            Hotkey::Translate => b'C',
            Hotkey::Timer => b'Z',
            Hotkey::Shelf => b'F',
        }
    }

    /// "Ctrl+Alt+N", for logs and tooltips.
    pub fn label(self) -> String {
        format!("Ctrl+Alt+{}", self.key() as char)
    }

    /// What it does, for the settings page.
    pub fn title(self) -> &'static str {
        match self {
            Hotkey::Pin => say!("Paneli açık tut", "Keep the panel open"),
            Hotkey::QuickNote => say!("Yeni not", "New note"),
            Hotkey::Song => say!("Şarkı ara", "Find a song"),
            Hotkey::Command => say!("Komut çubuğu", "Command bar"),
            Hotkey::Clipboard => say!("Pano geçmişi", "Clipboard"),
            Hotkey::CaptureText => say!("Ekrandan metin al", "Text from screen"),
            Hotkey::PickColor => say!("Ekrandan renk seç", "Pick a colour"),
            Hotkey::Dnd => say!("Rahatsız etme", "Do not disturb"),
            Hotkey::Reminder => say!("Yeni hatırlatma", "New reminder"),
            Hotkey::Translate => say!("Çeviri", "Translation"),
            Hotkey::Timer => say!("Zamanlayıcı", "Timer"),
            Hotkey::Shelf => say!("Dosya rafı", "File shelf"),
        }
    }

    /// Its name in `settings.keysOff`. The two that had a switch of their own before that list
    /// keep it (`quickNoteKey`, `commandKey`).
    fn name(self) -> &'static str {
        match self {
            Hotkey::Pin => "pin",
            Hotkey::QuickNote => "note",
            Hotkey::Song => "song",
            Hotkey::Command => "command",
            Hotkey::Clipboard => "clipboard",
            Hotkey::CaptureText => "ocr",
            Hotkey::PickColor => "pick",
            Hotkey::Dnd => "dnd",
            Hotkey::Reminder => "remind",
            Hotkey::Translate => "translate",
            Hotkey::Timer => "timer",
            Hotkey::Shelf => "shelf",
        }
    }

    /// Bit of this shortcut in a "registered" mask.
    pub fn bit(self) -> u16 {
        1 << (self.id() - 1)
    }

    /// Its switch in the settings.
    pub fn on(self, s: &Settings) -> bool {
        match self {
            Hotkey::Command => s.command_key,
            Hotkey::QuickNote => s.quick_note_key,
            _ => !s.keys_off.iter().any(|k| k == self.name()),
        }
    }

    pub fn set_on(self, s: &mut Settings, on: bool) {
        match self {
            Hotkey::Command => s.command_key = on,
            Hotkey::QuickNote => s.quick_note_key = on,
            _ => {
                s.keys_off.retain(|k| k != self.name());
                if !on {
                    s.keys_off.push(self.name().into());
                }
            }
        }
    }

    /// Whether it is to be registered: its switch is on, and for the song search Spotify is
    /// connected (`spotify`).
    pub fn wanted(self, s: &Settings, spotify: bool) -> bool {
        self.on(s) && (self != Hotkey::Song || spotify)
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
        // One bit each, one letter each, and none that writes something with AltGr (but S).
        let bits = Hotkey::ALL.iter().fold(0, |a, h| a | h.bit());
        assert_eq!(bits.count_ones() as usize, Hotkey::ALL.len());
        let mut keys: Vec<u8> = Hotkey::ALL.iter().map(|h| h.key()).collect();
        assert!(keys.iter().all(|k| !b"QETAI".contains(k)));
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), Hotkey::ALL.len());
    }

    #[test]
    fn keys_are_the_chosen_letters() {
        assert_eq!(Hotkey::Pin.label(), "Ctrl+Alt+N");
        assert_eq!(Hotkey::QuickNote.label(), "Ctrl+Alt+M");
        assert_eq!(Hotkey::Command.label(), "Ctrl+Alt+K");
    }

    #[test]
    fn every_shortcut_follows_its_switch() {
        let mut s = Settings::default();
        assert!(!Hotkey::Song.wanted(&s, false) && Hotkey::Song.wanted(&s, true));
        for h in Hotkey::ALL {
            assert!(h.on(&s), "{h:?} is on by default");
            h.set_on(&mut s, false);
            h.set_on(&mut s, false);
            assert!(!h.wanted(&s, true), "{h:?}");
            // The others stay.
            assert_eq!(Hotkey::ALL.iter().filter(|o| o.on(&s)).count(), Hotkey::ALL.len() - 1);
            h.set_on(&mut s, true);
            assert!(h.wanted(&s, true) && s.keys_off.is_empty());
        }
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
