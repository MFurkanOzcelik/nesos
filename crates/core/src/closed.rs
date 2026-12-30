//! What the closed island shows and how big it is.
//!
//! A straight port of `app.js` `closedMode()` / `collapsedSize()` plus the closed-shell corner
//! rules of `style.css` (the later "near-black glass" block wins over the first one, and the
//! capsule rules win over both by specificity). Pure: the UI feeds in what the workers reported
//! and draws the result; timeouts such as "the volume indicator shows for 1.6 s" stay with the
//! caller, which simply flips the matching field back.

use crate::settings::Settings;

/// Most important first (the order `closedMode()` checks them in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Volume / brightness indicator.
    Osd,
    /// A screenshot that was just taken.
    Shot,
    /// A notification.
    Notif,
    /// Something to do with what was just copied (core::smart).
    Offer,
    /// Activity: a short banner, or downloads / copies in progress.
    Act,
    /// A reminder waits for an answer.
    Remind,
    /// Now playing.
    Mini,
    /// Clock + battery (+ Do Not Disturb, headset, camera/mic dot).
    Info,
    /// Nothing to show: the thin strip (or nothing at all when "always show" is off).
    Idle,
}

/// Everything besides the settings that decides the closed look. Defaults: nothing going on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Closed {
    /// The volume/brightness indicator is up (`OSD.until > now`).
    pub osd: bool,
    /// Width of the screenshot thumbnail while a shot is shown (`shotTw()`).
    pub shot_thumb_w: Option<f32>,
    /// Width of the notification being shown; `Some(0.0)` means "not measured yet" (320).
    pub notif_w: Option<f32>,
    /// Width of the activity banner while one is up (`ACT.bw` while `ACT.until > now`).
    pub banner_w: Option<f32>,
    /// Width the offer for a copied text asks for, while one is up.
    pub offer_w: Option<f32>,
    /// Downloads or copies are running (`ACT.prog.length`).
    pub transfers: bool,
    /// A reminder is due (it stays until it is answered; silent under Do Not Disturb).
    pub remind: bool,
    /// A media session is playing (`M.has && M.playing`).
    pub media_playing: bool,
    pub battery_present: bool,
    /// Bluetooth headphones are connected.
    pub headset: bool,
    /// Some app uses the camera or the microphone.
    pub cam_mic: bool,
    /// Windows' Do Not Disturb as the shell publishes it: 0 off, 1 priority only, 2 alarms only,
    /// -1 unknown. Only an "on" that survived the 3 s filter belongs here.
    pub windows_dnd: i32,
    /// The Smooth shell next to us runs with its own Do Not Disturb on.
    pub smooth_dnd: bool,
}

/// The camera/mic dot is shown (`privOn`).
pub fn priv_on(c: &Closed, s: &Settings) -> bool {
    s.privacy && c.cam_mic
}

/// The headset is shown in the info pill (`btShown`).
pub fn bt_shown(c: &Closed, s: &Settings) -> bool {
    s.bt_info && c.headset
}

/// Do Not Disturb is on: the app's own switch, or Windows' (or the Smooth shell's) while following
/// them is on (`dndOn`).
pub fn dnd_on(c: &Closed, s: &Settings) -> bool {
    s.dnd || !dnd_by(c, s).is_empty()
}

/// Whose Do Not Disturb is being followed right now; "" when it is our own switch, or off.
pub fn dnd_by(c: &Closed, s: &Settings) -> &'static str {
    if s.dnd {
        ""
    } else if s.dnd_win && c.windows_dnd > 0 {
        "Windows"
    } else if s.smooth_dnd && c.smooth_dnd {
        "Smooth"
    } else {
        ""
    }
}

/// Windows turns DND on by itself for a moment around full-screen things (the screenshot overlay,
/// a game starting). Only an "on" that lasts [`WINDOWS_DND_SETTLE_MS`] counts, so those blips do
/// not make the island flicker; going off (or between on levels) applies at once. Returns true when
/// a report of `new` must wait out the delay while `current` is the applied value.
pub fn windows_dnd_waits(new: i32, current: i32) -> bool {
    new > 0 && current <= 0
}

/// See [`windows_dnd_waits`] (app.js `dnd:win` handler).
pub const WINDOWS_DND_SETTLE_MS: u64 = 3000;

/// How long the volume indicator stays up after the last change (app.js `showOsd`: 1.6 s).
pub const OSD_MS: u64 = 1600;

/// A volume report differs enough from the previous one to show the indicator (app.js: a change
/// we did not make ourselves, more than 0.4 % or a mute flip).
pub fn volume_changed(prev: (f32, bool), new: (f32, bool)) -> bool {
    (prev.0 - new.0).abs() > 0.004 || prev.1 != new.1
}

/// Volume icon: 0 muted (or at zero), 1 low (< 50 %), 2 loud.
pub fn volume_icon(level: f32, muted: bool) -> u8 {
    let pct = volume_pct(level);
    if muted || pct == 0 {
        0
    } else if pct < 50 {
        1
    } else {
        2
    }
}

/// Volume as the indicator writes it (rounded percent).
pub fn volume_pct(level: f32) -> u8 {
    (level.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// The line the closed media pill shows: "title · artist".
pub fn mini_text(title: &str, artist: &str) -> String {
    if artist.is_empty() { title.to_string() } else { format!("{title} · {artist}") }
}

/// `closedMode()`.
pub fn mode(c: &Closed, s: &Settings) -> Mode {
    if c.osd {
        Mode::Osd
    } else if c.shot_thumb_w.is_some() {
        Mode::Shot
    } else if c.notif_w.is_some() {
        Mode::Notif
    } else if c.offer_w.is_some() {
        // It has a button and little time; a banner or a running download only tells.
        Mode::Offer
    } else if c.banner_w.is_some() || (s.progress && c.transfers) {
        Mode::Act
    } else if c.remind && !dnd_on(c, s) {
        // Under the short-lived ones, which give the place back, above everything that lasts.
        Mode::Remind
    } else if s.mini && c.media_playing {
        Mode::Mini
    } else if s.always_show || priv_on(c, s) {
        // The camera/mic dot needs something to sit on.
        Mode::Info
    } else {
        Mode::Idle
    }
}

/// Width of the island's screenshot thumbnail (`shotTw()`): it keeps the shot's shape at 68 px
/// tall (Electron 78), 56..=130 px wide (64..=150); compact layout, ~87 %.
pub fn shot_thumb_w(w: u32, h: u32) -> f32 {
    (68.0 * w as f32 / h.max(1) as f32).clamp(56.0, 130.0).round()
}

/// Width of an activity banner (`banner()`: `min(380, max(240, 96 + 7.2 * (title + sub * .85)))`),
/// compact: 84 px of icon and padding around the text, 210..=330 px. Lengths in characters.
pub fn banner_w(title: &str, sub: &str) -> f32 {
    let t = title.chars().count() as f32;
    let s = sub.chars().count() as f32;
    (84.0 + 7.2 * (t + s * 0.85)).round().clamp(210.0, 330.0)
}

/// The idle strip, and what it grows to under the cursor when hover does not open the panel.
/// The UI's idle hover zones are built around these.
pub const IDLE: (f32, f32) = (122.0, 8.0);
pub const IDLE_NEAR: (f32, f32) = (146.0, 14.0);

/// The due reminder: 44 px of icon and text, 30 px of buttons, 12 px around, 10 px between.
pub const REMIND: (f32, f32) = (312.0, 108.0);

/// `collapsedSize()`: logical width and height of the closed shell. `near` is "the cursor is on
/// the island"; it only makes the island grow (to invite a click) when hover does not open it.
///
/// Compact layout ("D · Akıllı düzen"): every pill is ~87 % of the Electron size (270 x 38 ->
/// 236 x 32 for the media pill). The text keeps its size; padding, gaps and icons shrink.
pub fn size(c: &Closed, s: &Settings, near: bool) -> (f32, f32) {
    let grow = if near && !s.hover_open { 10.0 } else { 0.0 };
    let grow_h = if grow > 0.0 { 4.0 } else { 0.0 };
    match mode(c, s) {
        Mode::Osd => (206.0, 32.0),
        Mode::Shot => (292.0 + c.shot_thumb_w.unwrap_or(0.0), 90.0),
        Mode::Notif => (c.notif_w.filter(|w| *w > 0.0).unwrap_or(280.0), 44.0),
        Mode::Offer => (c.offer_w.unwrap_or(0.0).ceil().clamp(170.0, 340.0), 36.0),
        Mode::Act => match c.banner_w {
            Some(w) => (w, 36.0),
            None => (296.0, 40.0),
        },
        Mode::Remind => REMIND,
        Mode::Mini => (236.0 + grow, 32.0),
        Mode::Info => {
            // The battery is one 24 px ring now (was percent + battery + bolt, 146 px).
            let mut w = if c.battery_present { 116.0 } else { 98.0 };
            if bt_shown(c, s) {
                // the headset ring and its gap
                w += 32.0;
            }
            if priv_on(c, s) {
                w += 14.0;
            }
            if dnd_on(c, s) {
                w += 18.0;
            }
            // 30 tall: room for the 24 px rings without touching the rounded ends (C17).
            (w + grow, 30.0 + grow_h)
        }
        Mode::Idle => {
            if grow > 0.0 {
                IDLE_NEAR
            } else {
                IDLE
            }
        }
    }
}

/// Corner radius of the closed shell. A notch only rounds its bottom corners; a capsule rounds
/// all four, and its "999px" means "fully round" (the drawing clamps it to half the height).
pub fn radius(m: Mode, s: &Settings) -> f32 {
    if is_capsule(s) {
        match m {
            Mode::Notif => 24.0,
            Mode::Shot | Mode::Remind => 28.0,
            _ => 999.0,
        }
    } else {
        match m {
            Mode::Osd | Mode::Mini => 19.0,
            Mode::Info => 16.0,
            Mode::Notif => 20.0,
            Mode::Act | Mode::Offer => 22.0,
            Mode::Shot | Mode::Remind => 26.0,
            Mode::Idle => 10.0,
        }
    }
}

pub fn is_capsule(s: &Settings) -> bool {
    s.shape == "capsule"
}

/// Gap above the closed shell: a capsule floats 6 px below the screen edge, a notch hangs from it.
pub fn top_offset(s: &Settings) -> f32 {
    if is_capsule(s) { 6.0 } else { 0.0 }
}

/// "Always show" off and nothing to show: the strip slides up out of sight (`.tucked`) until the
/// cursor comes near.
pub fn tucked(m: Mode, s: &Settings, near: bool) -> bool {
    m == Mode::Idle && !near && !s.always_show
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> Settings {
        let mut s = Settings::default();
        s.always_show = false;
        s
    }

    #[test]
    fn priority_order() {
        let s = Settings::default();
        let mut c = Closed { battery_present: true, ..Default::default() };
        assert_eq!(mode(&c, &s), Mode::Info);
        c.media_playing = true;
        assert_eq!(mode(&c, &s), Mode::Mini);
        c.transfers = true;
        assert_eq!(mode(&c, &s), Mode::Act);
        c.offer_w = Some(250.4);
        assert_eq!(mode(&c, &s), Mode::Offer);
        assert_eq!(size(&c, &s, false), (251.0, 36.0));
        c.notif_w = Some(0.0);
        assert_eq!(mode(&c, &s), Mode::Notif);
        c.shot_thumb_w = Some(100.0);
        assert_eq!(mode(&c, &s), Mode::Shot);
        c.osd = true;
        assert_eq!(mode(&c, &s), Mode::Osd);
    }

    #[test]
    fn settings_switch_modes_off() {
        let mut s = Settings::default();
        s.progress = false;
        s.mini = false;
        let c = Closed {
            transfers: true,
            media_playing: true,
            ..Default::default()
        };
        assert_eq!(mode(&c, &s), Mode::Info);
        // A banner shows even with progress off (the setting only hides running transfers).
        let c = Closed { banner_w: Some(260.0), ..c };
        assert_eq!(mode(&c, &s), Mode::Act);
    }

    #[test]
    fn info_needs_always_show_or_the_privacy_dot() {
        let mut s = quiet();
        let mut c = Closed::default();
        assert_eq!(mode(&c, &s), Mode::Idle);
        assert!(tucked(Mode::Idle, &s, false));
        assert!(!tucked(Mode::Idle, &s, true));
        c.cam_mic = true;
        assert_eq!(mode(&c, &s), Mode::Info);
        s.privacy = false;
        assert_eq!(mode(&c, &s), Mode::Idle);
        assert!(!tucked(Mode::Idle, &Settings::default(), false));
    }

    #[test]
    fn info_width_adds_up() {
        let mut s = Settings::default();
        let mut c = Closed::default();
        assert_eq!(size(&c, &s, false), (98.0, 30.0));
        c.battery_present = true;
        assert_eq!(size(&c, &s, false), (116.0, 30.0));
        c.headset = true;
        c.cam_mic = true;
        c.windows_dnd = 1;
        assert_eq!(size(&c, &s, false), (116.0 + 32.0 + 14.0 + 18.0, 30.0));
        // Hover opens the panel: no grow. Click to open: grows under the cursor.
        assert_eq!(size(&c, &s, true), (180.0, 30.0));
        s.hover_open = false;
        assert_eq!(size(&c, &s, true), (190.0, 34.0));
        s.bt_info = false;
        s.dnd_win = false;
        assert_eq!(size(&c, &s, false), (116.0 + 14.0, 30.0));
    }

    #[test]
    fn other_sizes() {
        let mut s = Settings::default();
        s.hover_open = false;
        let idle = Closed::default();
        let s_idle = Settings { always_show: false, ..s.clone() };
        assert_eq!(size(&idle, &s_idle, false), IDLE);
        assert_eq!(size(&idle, &s_idle, true), IDLE_NEAR);
        assert_eq!(IDLE, (122.0, 8.0));
        assert_eq!(IDLE_NEAR, (146.0, 14.0));
        let m = Closed { media_playing: true, ..Default::default() };
        assert_eq!(size(&m, &s, false), (236.0, 32.0));
        assert_eq!(size(&m, &s, true), (246.0, 32.0));
        let n = Closed { notif_w: Some(0.0), ..Default::default() };
        assert_eq!(size(&n, &s, false), (280.0, 44.0));
        let n = Closed { notif_w: Some(290.0), ..Default::default() };
        assert_eq!(size(&n, &s, false), (290.0, 44.0));
        let a = Closed { transfers: true, ..Default::default() };
        assert_eq!(size(&a, &s, false), (296.0, 40.0));
        let a = Closed { banner_w: Some(300.0), ..Default::default() };
        assert_eq!(size(&a, &s, false), (300.0, 36.0));
        let sh = Closed { shot_thumb_w: Some(120.0), ..Default::default() };
        assert_eq!(size(&sh, &s, false), (412.0, 90.0));
        let o = Closed { osd: true, ..Default::default() };
        assert_eq!(size(&o, &s, true), (206.0, 32.0));
    }

    #[test]
    fn dnd_sources() {
        let mut s = Settings::default();
        let mut c = Closed { windows_dnd: -1, ..Default::default() };
        assert!(!dnd_on(&c, &s));
        c.windows_dnd = 2;
        assert!(dnd_on(&c, &s));
        s.dnd_win = false;
        assert!(!dnd_on(&c, &s));
        s.dnd = true;
        assert!(dnd_on(&c, &s));
    }

    #[test]
    fn volume_indicator_rules() {
        assert!(!volume_changed((0.5, false), (0.503, false)));
        assert!(volume_changed((0.5, false), (0.51, false)));
        assert!(volume_changed((0.5, false), (0.5, true)));
        assert_eq!(volume_icon(0.004, false), 0);
        assert_eq!(volume_icon(0.8, true), 0);
        assert_eq!(volume_icon(0.49, false), 1);
        assert_eq!(volume_icon(0.5, false), 2);
        assert_eq!(volume_pct(0.666), 67);
        assert_eq!(mini_text("Song", ""), "Song");
        assert_eq!(mini_text("Song", "Band"), "Song · Band");
    }

    #[test]
    fn dnd_names_its_source() {
        let mut s = Settings::default();
        let mut c = Closed { smooth_dnd: true, ..Default::default() };
        assert_eq!((dnd_on(&c, &s), dnd_by(&c, &s)), (true, "Smooth"));
        c.windows_dnd = 1;
        assert_eq!(dnd_by(&c, &s), "Windows");
        s.dnd = true;
        assert_eq!((dnd_on(&c, &s), dnd_by(&c, &s)), (true, ""));
        s.dnd = false;
        // each source has its own switch
        s.dnd_win = false;
        assert_eq!((dnd_on(&c, &s), dnd_by(&c, &s)), (true, "Smooth"));
        s.smooth_dnd = false;
        assert_eq!((dnd_on(&c, &s), dnd_by(&c, &s)), (false, ""));
    }

    #[test]
    fn windows_dnd_filter() {
        assert!(windows_dnd_waits(1, 0));
        assert!(windows_dnd_waits(2, -1));
        assert!(!windows_dnd_waits(0, 1));
        assert!(!windows_dnd_waits(2, 1));
        assert!(!windows_dnd_waits(-1, 0));
    }

    #[test]
    fn a_due_reminder_waits_its_turn() {
        let mut s = quiet();
        let mut c = Closed { remind: true, media_playing: true, ..Default::default() };
        assert_eq!(mode(&c, &s), Mode::Remind);
        assert_eq!(size(&c, &s, true), REMIND);
        c.notif_w = Some(0.0);
        assert_eq!(mode(&c, &s), Mode::Notif);
        c.notif_w = None;
        s.dnd = true;
        assert_ne!(mode(&c, &s), Mode::Remind);
    }

    #[test]
    fn corners_and_offset() {
        let mut s = Settings::default();
        assert_eq!(radius(Mode::Info, &s), 16.0);
        assert_eq!(radius(Mode::Mini, &s), 19.0);
        assert_eq!(radius(Mode::Idle, &s), 10.0);
        assert_eq!(radius(Mode::Shot, &s), 26.0);
        assert_eq!(top_offset(&s), 0.0);
        s.shape = "capsule".into();
        assert_eq!(radius(Mode::Info, &s), 999.0);
        assert_eq!(radius(Mode::Notif, &s), 24.0);
        assert_eq!(radius(Mode::Shot, &s), 28.0);
        assert_eq!(top_offset(&s), 6.0);
    }

    #[test]
    fn shot_and_banner_widths() {
        assert_eq!(shot_thumb_w(1920, 1080), 121.0);
        assert_eq!(shot_thumb_w(4000, 100), 130.0);
        assert_eq!(shot_thumb_w(100, 1000), 56.0);
        assert_eq!(banner_w("", ""), 210.0);
        assert_eq!(banner_w("Rahatsız etme kapandı", "3 bildirim geldi · görmek için tıkla"), 330.0);
        assert_eq!(banner_w("Rafa eklendi", ""), 210.0);
    }
}
