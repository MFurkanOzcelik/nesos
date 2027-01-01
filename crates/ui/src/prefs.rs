//! The settings page (app.js vSettings): shows `settings` and changes it.
//!
//! Every change goes through `Ctx::update_settings`, so it is applied at once (theme, position,
//! closed look, ...) and written by the saver after its 300 ms debounce, merged with whatever else
//! changed meanwhile. Rows whose feature is not ported yet still store their value (see
//! docs/ARCHITECTURE.md, "Ayarlar").

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::settings::Settings;
use adacik_core::closed;
use adacik_core::look::{self, BORDERS, GLASS, SIZES, SPEEDS, STYLES};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, FALLBACK_ACCENT, Island, Lang, Prefs, parse_hex, with_ctx};
use adacik_core::{lang, say};

/// Panel height of the page: the page maximum, which the longest section fills.
pub(crate) const PAGE_H: f64 = crate::PAGE_MAX_H;

/// app.js: moving the island (Sol/Orta/Sağ) leaves the cursor behind; the panel stays open this
/// long so the cursor can follow (`ui.keepUntil = Date.now() + 2500`), and is closed 2.6 s later
/// if it did not.
const KEEP_OPEN: Duration = Duration::from_millis(2500);
const KEEP_CHECK: Duration = Duration::from_millis(2600);

const THEMES: [&str; 3] = ["auto", "dark", "light"];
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

/// `Prefs.accent` for the stored accent. Anything that is neither the wallpaper nor a colour is
/// "Windows", as in vSettings.
fn accent_index(s: &Settings) -> i32 {
    match s.accent_mode.as_str() {
        "wallpaper" => 1,
        "custom" => {
            let own = parse_hex(&s.accent);
            look::ACCENTS.iter().position(|c| Some(*c) == own).map_or(-1, |i| i as i32 + 2)
        }
        _ => 0,
    }
}

fn hex(rgb: u32) -> String {
    format!("#{rgb:06x}")
}

fn colour(rgb: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | rgb)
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
        "clock12" => &mut s.clock12,
        "clockSeconds" => &mut s.clock_seconds,
        "songLine" => &mut s.song_line,
        "hiddenLine" => &mut s.hidden_line,
        "restDate" => &mut s.rest_date,
        "restWeather" => &mut s.rest_weather,
        "wheelVolume" => &mut s.wheel_volume,
        "marquee" => &mut s.marquee,
        "albumColour" => &mut s.album_colour,
        "login" => &mut s.login,
        "hideFullscreen" => &mut s.hide_fullscreen,
        "notifs" => &mut s.notifs,
        "dndWin" => &mut s.dnd_win,
        "osd" => &mut s.osd,
        "mediaPin" => &mut s.media_pin,
        "autoUpdate" => &mut s.auto_update,
        "timerPill" => &mut s.timer_pill,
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
        g.set_theme(index(&THEMES, &s.theme));
        g.set_island_size(index(&SIZES, &s.island_size));
        g.set_glass(index(&GLASS, &s.glass));
        g.set_see_through(adacik_win::transparency_enabled());
        g.set_transparency(s.transparency.into());
        g.set_shadows(s.shadows.into());
        g.set_corners(s.corners.into());
        g.set_border(index(&BORDERS, &s.border));
        g.set_font(s.font.as_str().into());
        g.set_motion_style(index(&STYLES, &s.motion_style));
        g.set_motion_speed(index(&SPEEDS, &s.motion_speed));
        g.set_accent(accent_index(&s));
        g.set_own_accent(colour(parse_hex(&s.accent).unwrap_or(FALLBACK_ACCENT)));
        g.set_smooth_here(crate::smooth::installed());
        g.set_smooth_dnd(s.smooth_dnd);
        g.set_smooth_osd(s.smooth_osd);
        g.set_smooth_notifs(s.smooth_notifs);
        g.set_smooth_shots(s.smooth_shots);
        g.set_distance(s.distance.min(closed::DISTANCE_MAX).into());
        g.set_clock12(s.clock12);
        g.set_clock_seconds(s.clock_seconds);
        g.set_clock_date(index(&closed::DATES, &s.clock_date));
        let t = adacik_win::local_time();
        let date = |kind| closed::date_text(kind, t.day, t.month, t.weekday).into();
        g.set_date_short(date("short"));
        g.set_date_full(date("full"));
        g.set_battery_number(index(&closed::BATTERY_NUMBERS, &s.battery_number));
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
        g.set_song_line(s.song_line);
        g.set_hidden_line(s.hidden_line);
        g.set_rest_date(s.rest_date);
        g.set_wheel_volume(s.wheel_volume);
        g.set_rest_weather(s.rest_weather);
        g.set_rest_text(s.rest_text.as_str().into());
        g.set_marquee(s.marquee);
        g.set_album_colour(s.album_colour);
        g.set_login(s.login);
        g.set_hide_fullscreen(s.hide_fullscreen);
        g.set_notifs(s.notifs);
        g.set_dnd_win(s.dnd_win);
        g.set_osd(s.osd);
        g.set_media_pin(s.media_pin);
        g.set_auto_update(s.auto_update);
        g.set_timer_pill(s.timer_pill);
        drop(s);
        self.hotkeys_paint(ui);
    }

    /// A segment button (`[data-seg]` click).
    fn prefs_choose(self: &Rc<Self>, key: &str, i: i32) {
        let pick = |opts: &[&'static str]| usize::try_from(i).ok().and_then(|i| opts.get(i).copied());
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
            "glass" => {
                let Some(v) = pick(&GLASS) else { return };
                self.update_settings(|s| s.glass = v.into());
            }
            "transparency" => self.update_settings(|s| s.transparency = i.clamp(0, 100) as u8),
            "distance" => self.update_settings(|s| s.distance = i.clamp(0, closed::DISTANCE_MAX.into()) as u8),
            "clockDate" => {
                let Some(v) = pick(&closed::DATES) else { return };
                self.update_settings(|s| s.clock_date = v.into());
            }
            "batteryNumber" => {
                let Some(v) = pick(&closed::BATTERY_NUMBERS) else { return };
                self.update_settings(|s| s.battery_number = v.into());
            }
            "shadows" => self.update_settings(|s| s.shadows = i.clamp(0, 100) as u8),
            "corners" => self.update_settings(|s| s.corners = i.clamp(0, 100) as u8),
            "border" => {
                let Some(v) = pick(&BORDERS) else { return };
                self.update_settings(|s| s.border = v.into());
            }
            "motionStyle" => {
                let Some(v) = pick(&STYLES) else { return };
                self.update_settings(|s| s.motion_style = v.into());
            }
            "motionSpeed" => {
                let Some(v) = pick(&SPEEDS) else { return };
                self.update_settings(|s| s.motion_speed = v.into());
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
            "accent" => match i {
                0 => self.update_settings(|s| s.accent_mode = "windows".into()),
                1 => {
                    self.update_settings(|s| s.accent_mode = "wallpaper".into());
                    crate::wall_picked(self);
                }
                _ => {
                    let Some(&c) = usize::try_from(i - 2).ok().and_then(|i| look::ACCENTS.get(i)) else { return };
                    self.update_settings(|s| {
                        s.accent = hex(c);
                        s.accent_mode = "custom".into();
                    });
                }
            },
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
        self.retick();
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

    /// "Kendi rengin": the Windows colour dialog, starting from the stored colour (`#acc.click()`).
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
                s.accent = hex(rgb);
                s.accent_mode = "custom".into();
            });
            if let Some(ui) = self.ui.upgrade() {
                self.prefs_paint(&ui);
            }
        }
        // The cursor is probably where the dialog was: give it time to come back.
        self.keep_open();
    }

    /// The font list opens (it is only kept while it is on show) or closes. Read on a thread of its
    /// own: the first time Windows opens every font file for it, which took most of a second.
    fn prefs_font_list(&self, open: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Prefs>();
        g.set_font_list_open(open);
        if !open {
            return g.set_fonts(ModelRc::default());
        }
        let read = || {
            let all = adacik_win::font_families();
            // Err only when the event loop is gone; nothing to show then.
            let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.prefs_fonts(all)));
        };
        if let Err(e) = std::thread::Builder::new().name("adacik-fonts".into()).spawn(read) {
            eprintln!("adacik: font list not read ({e})");
        }
    }

    fn prefs_fonts(&self, all: Vec<String>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Prefs>();
        if !g.get_font_list_open() {
            return;
        }
        // "" is Windows' own, the newer cut of Segoe UI.
        let names = all.iter().filter(|f| !f.starts_with("Segoe UI")).map(SharedString::from);
        let all: Vec<SharedString> = std::iter::once(SharedString::new()).chain(names).collect();
        g.set_fonts(ModelRc::new(VecModel::from(all)));
    }

    fn prefs_pick_font(&self, font: &str) {
        self.update_settings(|s| s.font = font.into());
        if let Some(ui) = self.ui.upgrade() {
            self.prefs_paint(&ui);
        }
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
    g.on_rest_words(move |t: SharedString| c.rest_words(&t));
    g.set_accents(ModelRc::new(VecModel::from(look::ACCENTS.map(colour).to_vec())));
    let c = ctx.clone();
    g.on_own_accent_pick(move || c.prefs_pick_accent());
    let c = ctx.clone();
    g.on_font_list(move |open| c.prefs_font_list(open));
    let c = ctx.clone();
    g.on_font_pick(move |f| c.prefs_pick_font(&f));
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
    fn accent_marks_what_is_in_use() {
        let of = |mode: &str, c: &str| {
            accent_index(&Settings { accent_mode: mode.into(), accent: c.into(), ..Settings::default() })
        };
        assert_eq!((of("windows", "#f08a24"), of("wallpaper", "#f08a24"), of("odd", "")), (0, 1, 0));
        assert_eq!((of("custom", "#f08a24"), of("custom", "#FB7185"), of("custom", "#123456")), (2, 9, -1));
    }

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
            "osd", "mediaPin", "autoUpdate", "timerPill", "smoothDnd", "smoothOsd",
            "smoothNotifs", "smoothShots",
        ] {
            let f = flag(&mut s, k).unwrap_or_else(|| panic!("{k}"));
            *f = !*f;
        }
        // Flipped from the defaults (app.js `!== false` / `!!`): the false-by-default ones on.
        assert!(s.lyrics && s.login && s.bass && !s.hover_open && !s.timer_pill);
        assert!(flag(&mut s, "dnd").is_none());
    }
}
