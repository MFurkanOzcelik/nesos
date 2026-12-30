//! The settings page (app.js vSettings): shows `settings` and changes it.
//!
//! Every change goes through `Ctx::update_settings`, so it is applied at once (theme, position,
//! closed look, ...) and written by the saver after its 300 ms debounce, merged with whatever else
//! changed meanwhile. Rows whose feature is not ported yet still store their value (see
//! docs/ARCHITECTURE.md, "Ayarlar").

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::settings::Settings;
use adacik_core::smooth::{Accent, SIZES, size_name};
use slint::{ComponentHandle, SharedString};

use crate::{Ctx, FALLBACK_ACCENT, Island, Lang, Prefs, parse_hex, with_ctx};
use adacik_core::{lang, say};

/// Panel height of the page. app.js measures its content (646: two columns of 488, the 78 button
/// row); the compact layout caps it at the page maximum: the two columns scroll, the button row
/// stays at the bottom.
pub(crate) const PAGE_H: f64 = crate::PAGE_MAX_H;

/// app.js: moving the island (Sol/Orta/Sağ) leaves the cursor behind; the panel stays open this
/// long so the cursor can follow (`ui.keepUntil = Date.now() + 2500`), and is closed 2.6 s later
/// if it did not.
const KEEP_OPEN: Duration = Duration::from_millis(2500);
const KEEP_CHECK: Duration = Duration::from_millis(2600);

const THEMES: [&str; 3] = ["auto", "dark", "light"];
const ACCENTS: [&str; 3] = ["windows", "wallpaper", "custom"];
const SHAPES: [&str; 2] = ["notch", "capsule"];
const POSITIONS: [&str; 3] = ["left", "center", "right"];

/// Takes the language setting over, for every text made from now on.
pub fn set_language(s: &Settings) {
    lang::choose(&s.language, adacik_win::windows_turkish);
    lang::set_money(adacik_win::region_currency());
}

/// Index of a stored value among a segment's options; -1 lights none (vSettings `seg()`).
fn index(opts: &[&str], v: &str) -> i32 {
    opts.iter().position(|o| *o == v).map_or(-1, |i| i as i32)
}

/// The switch behind a `data-sw` key of vSettings.
fn flag<'a>(s: &'a mut Settings, key: &str) -> Option<&'a mut bool> {
    Some(match key {
        "hoverOpen" => &mut s.hover_open,
        "alwaysShow" => &mut s.always_show,
        "privacy" => &mut s.privacy,
        "progress" => &mut s.progress,
        "btInfo" => &mut s.bt_info,
        "copyNote" => &mut s.copy_note,
        "smartCopy" => &mut s.smart_copy,
        "shotIsland" => &mut s.shot_island,
        "weather" => &mut s.weather,
        "onTop" => &mut s.on_top,
        "mini" => &mut s.mini,
        "lyrics" => &mut s.lyrics,
        "bass" => &mut s.bass,
        "login" => &mut s.login,
        "hideFullscreen" => &mut s.hide_fullscreen,
        "notifs" => &mut s.notifs,
        "dndWin" => &mut s.dnd_win,
        "osd" => &mut s.osd,
        "mediaPin" => &mut s.media_pin,
        "autoUpdate" => &mut s.auto_update,
        "timerPill" => &mut s.timer_pill,
        "quickNoteKey" => &mut s.quick_note_key,
        "commandKey" => &mut s.command_key,
        "smoothLook" => &mut s.smooth_look,
        "smoothDnd" => &mut s.smooth_dnd,
        "smoothOsd" => &mut s.smooth_osd,
        "smoothNotifs" => &mut s.smooth_notifs,
        "smoothShots" => &mut s.smooth_shots,
        _ => return None,
    })
}

impl Ctx {
    /// Fills the `Prefs` global from the settings.
    pub(crate) fn prefs_paint(&self, ui: &Island) {
        let s = self.settings.borrow();
        let g = ui.global::<Prefs>();
        // While the look comes from Smooth, its three segments show what that is.
        let look = crate::smooth::look(&s);
        g.set_theme(index(&THEMES, look.as_ref().map_or(s.theme.as_str(), |l| l.theme)));
        g.set_island_size(index(&SIZES, look.as_ref().map_or(s.island_size.as_str(), |l| size_name(l.size))));
        // vSettings lights "Windows" for anything that is neither "custom" nor "wallpaper".
        g.set_accent_mode(match (look.map(|l| l.accent), s.accent_mode.as_str()) {
            (Some(Accent::Wallpaper), _) | (None, "wallpaper") => 1,
            (Some(Accent::Custom(_)), _) | (None, "custom") => 2,
            _ => 0,
        });
        g.set_smooth_here(crate::smooth::installed());
        g.set_smooth_look(s.smooth_look);
        g.set_smooth_dnd(s.smooth_dnd);
        g.set_smooth_osd(s.smooth_osd);
        g.set_smooth_notifs(s.smooth_notifs);
        g.set_smooth_shots(s.smooth_shots);
        g.set_shape(index(&SHAPES, &s.shape));
        g.set_position(index(&POSITIONS, &s.position));
        g.set_language(index(&lang::LANGS, &s.language));
        g.set_hover_open(s.hover_open);
        g.set_always_show(s.always_show);
        g.set_privacy(s.privacy);
        g.set_progress(s.progress);
        g.set_bt_info(s.bt_info);
        g.set_copy_note(s.copy_note);
        g.set_smart_copy(s.smart_copy);
        g.set_shot_island(s.shot_island);
        g.set_weather(s.weather);
        g.set_on_top(s.on_top);
        g.set_mini(s.mini);
        g.set_lyrics(s.lyrics);
        g.set_bass(s.bass);
        g.set_login(s.login);
        g.set_hide_fullscreen(s.hide_fullscreen);
        g.set_notifs(s.notifs);
        g.set_dnd_win(s.dnd_win);
        g.set_osd(s.osd);
        g.set_media_pin(s.media_pin);
        g.set_auto_update(s.auto_update);
        g.set_timer_pill(s.timer_pill);
        g.set_quick_note_key(s.quick_note_key);
        g.set_command_key(s.command_key);
    }

    /// A segment button (`[data-seg]` click).
    fn prefs_choose(self: &Rc<Self>, key: &str, i: i32) {
        let pick = |opts: &[&'static str]| usize::try_from(i).ok().and_then(|i| opts.get(i).copied());
        // Picking one of them here is a choice against Smooth's: stop following it, keeping what it
        // looked like so that only the picked one changes.
        let look = crate::smooth::look(&self.settings.borrow());
        if let Some(look) = look.filter(|_| matches!(key, "theme" | "accentMode" | "islandSize")) {
            self.update_settings(|s| {
                s.smooth_look = false;
                s.theme = look.theme.into();
                s.island_size = size_name(look.size).into();
                match look.accent {
                    Accent::Wallpaper => s.accent_mode = "wallpaper".into(),
                    Accent::Windows => s.accent_mode = "windows".into(),
                    Accent::Custom(c) => {
                        s.accent_mode = "custom".into();
                        s.accent = format!("#{c:06x}");
                    }
                }
            });
            self.toast(say!("Görünüm artık Smooth’u izlemiyor", "The look no longer follows Smooth"));
        }
        match key {
            "theme" => {
                let Some(v) = pick(&THEMES) else { return };
                self.update_settings(|s| s.theme = v.into());
            }
            "shape" => {
                let Some(v) = pick(&SHAPES) else { return };
                self.update_settings(|s| s.shape = v.into());
            }
            "islandSize" => {
                let Some(v) = pick(&SIZES) else { return };
                if self.settings.borrow().island_size != v {
                    // A smaller panel may leave the cursor outside, as moving it does.
                    self.keep_open();
                }
                self.update_settings(|s| s.island_size = v.into());
            }
            "position" => {
                let Some(v) = pick(&POSITIONS) else { return };
                if self.settings.borrow().position != v {
                    self.keep_open();
                }
                self.update_settings(|s| s.position = v.into());
            }
            "language" => {
                let Some(v) = pick(&lang::LANGS) else { return };
                self.update_settings(|s| s.language = v.into());
                self.language_changed();
            }
            "accentMode" => {
                let Some(v) = pick(&ACCENTS) else { return };
                self.update_settings(|s| s.accent_mode = v.into());
                if v == "custom" {
                    self.prefs_pick_accent();
                } else if v == "wallpaper" {
                    crate::wall_picked(self);
                }
            }
            _ => return,
        }
        if let Some(ui) = self.ui.upgrade() {
            self.prefs_paint(&ui);
        }
    }

    /// The markup follows by itself; what Rust has written is written again. Pages are filled when
    /// they open, so only the home tiles and what is on show now need it.
    fn language_changed(&self) {
        set_language(&self.settings.borrow());
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Lang>().set_en(lang::english());
        ui.set_view_title(say!("Ayarlar", "Settings").into());
        if ui.get_mounted() {
            self.load_grid(&ui);
        }
        self.paint_today(&ui);
        self.notes_tile(&ui);
        self.clips_tile(&ui);
        self.notif_tile();
        self.paint_wx();
        self.tm_paint();
        self.paint_live();
        self.update_paint(&ui);
    }

    /// A switch (`[data-sw]` click): flip, save, then what main.js / app.js do for that key.
    fn prefs_toggle(self: &Rc<Self>, key: &str) {
        let Some(v) = flag(&mut self.settings.borrow_mut(), key).map(|f| !*f) else { return };
        match key {
            // The media page's own switch logic: fetches (or drops) the lyrics, saves.
            "lyrics" => self.lyr_set(v, false),
            _ => self.update_settings(|s| {
                if let Some(f) = flag(s, key) {
                    *f = v;
                }
            }),
        }
        let Some(ui) = self.ui.upgrade() else { return };
        match key {
            // main.js `app.setLoginItemSettings({ openAtLogin })`, errors ignored there too.
            "login" => {
                if let Err(e) = adacik_win::set_login_item(v) {
                    eprintln!("adacik: start with Windows not changed ({e})");
                }
            }
            "hideFullscreen" => self.apply_fullscreen(),
            // main.js store:set -> updater.schedule(settings.autoUpdate !== false).
            "autoUpdate" => self.update_schedule(v),
            // Ctrl+Alt+M is registered only while its switch is on (crate::keys).
            "quickNoteKey" | "commandKey" => self.hotkeys_sync(),
            // The home grid's weather card / pinned media column: rebuilt for the way back.
            "weather" | "mediaPin" if ui.get_mounted() => self.load_grid(&ui),
            _ => {}
        }
        self.prefs_paint(&ui);
    }

    /// "Düzeni sıfırla": default tile order, pages, sizes, nothing hidden.
    fn prefs_reset_layout(&self) {
        self.update_settings(|s| {
            s.order = None;
            s.pages = None;
            s.hidden.clear();
            s.sizes.clear();
        });
        if let Some(ui) = self.ui.upgrade()
            && ui.get_mounted()
        {
            self.load_grid(&ui);
        }
        self.toast(say!("Düzen sıfırlandı", "Layout reset"));
    }

    /// "Özel": the Windows colour dialog, starting from the stored custom colour (`#acc.click()`).
    fn prefs_pick_accent(&self) {
        if self.choosing.get() {
            return;
        }
        let initial = parse_hex(&self.settings.borrow().accent).unwrap_or(FALLBACK_ACCENT);
        self.choosing.set(true);
        let started = adacik_win::choose_color(self.hwnd.get(), initial, |r| {
            // Err only when the event loop is gone; nothing to colour then.
            let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.prefs_accent_chosen(r)));
        });
        if !started {
            self.choosing.set(false);
        }
    }

    /// `#acc.oninput`: the picked colour becomes the custom accent (lower-case "#rrggbb", as the
    /// colour input reports it).
    fn prefs_accent_chosen(self: &Rc<Self>, r: Option<u32>) {
        self.choosing.set(false);
        if let Some(rgb) = r {
            self.update_settings(|s| {
                s.accent = format!("#{rgb:06x}");
                s.accent_mode = "custom".into();
            });
            if let Some(ui) = self.ui.upgrade() {
                self.prefs_paint(&ui);
            }
        }
        // The cursor is probably where the dialog was: give it time to come back.
        self.keep_open();
    }

    /// The panel stays open for KEEP_OPEN even if the cursor is elsewhere, then closes unless the
    /// cursor came back (or a field / dialog holds it).
    pub(crate) fn keep_open(self: &Rc<Self>) {
        self.keep_until.set(Some(Instant::now() + KEEP_OPEN));
        slint::Timer::single_shot(KEEP_CHECK, || {
            with_ctx(|ctx| {
                if ctx.held_open() {
                    return; // a later keep_open (or the dialog) has its own check
                }
                if ctx.open.get() && !ctx.hovering.get() && !ctx.typing.get() && !ctx.picking.get() {
                    Ctx::bump(&ctx.hover_gen);
                    ctx.close_panel();
                }
            });
        });
    }

    /// Leaving the island does not close the panel right now (pinned, colour dialog,
    /// `ui.keepUntil`).
    pub(crate) fn held_open(&self) -> bool {
        self.pinned.get()
            || self.rem_pending()
            || self.choosing.get() || self.keep_until.get().is_some_and(|t| Instant::now() < t)
    }
}

/// Connects the `Prefs` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Prefs>();
    g.set_version(env!("CARGO_PKG_VERSION").into());
    let c = ctx.clone();
    g.on_choose(move |k: SharedString, i| c.prefs_choose(&k, i));
    let c = ctx.clone();
    g.on_toggle(move |k: SharedString| c.prefs_toggle(&k));
    let c = ctx.clone();
    g.on_reset_layout(move || c.prefs_reset_layout());
    // `#sc`: everything but the pinned entries.
    let c = ctx.clone();
    g.on_clear_clips(move || {
        c.clips_clear();
        c.toast(say!("Pano geçmişi temizlendi", "Clipboard history cleared"));
    });
    // main.js `quit`: the event loop ends, main() writes a pending save and exits.
    g.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_index() {
        assert_eq!(index(&THEMES, "dark"), 1);
        assert_eq!(index(&POSITIONS, "right"), 2);
        assert_eq!(index(&SHAPES, "pill"), -1);
    }

    #[test]
    fn every_switch_has_a_field() {
        let mut s = Settings::default();
        for k in [
            "hoverOpen", "alwaysShow", "privacy", "progress", "btInfo", "copyNote", "smartCopy", "shotIsland",
            "weather", "onTop", "mini", "lyrics", "bass", "login", "hideFullscreen", "notifs", "dndWin",
            "osd", "mediaPin", "autoUpdate", "timerPill", "quickNoteKey", "commandKey", "smoothLook", "smoothDnd", "smoothOsd",
            "smoothNotifs", "smoothShots",
        ] {
            let f = flag(&mut s, k).unwrap_or_else(|| panic!("{k}"));
            *f = !*f;
        }
        // Flipped from the defaults (app.js `!== false` / `!!`): the two false-by-default ones on.
        assert!(s.lyrics && s.login && !s.hover_open && !s.timer_pill && !s.bass && !s.quick_note_key && !s.command_key);
        assert!(flag(&mut s, "dnd").is_none());
    }
}
