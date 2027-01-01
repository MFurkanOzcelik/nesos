//! `%APPDATA%\klon-notch\state.json` reader/writer, compatible with the Electron 1.3.0 file.
//!
//! Only the `settings` object is typed. Every other top-level key (notes, clips, caches, phone
//! pairing, ...) and every unknown key inside `settings` is kept verbatim in `extra`, so a file
//! written by 1.3.0 survives a load/save round trip without losing anything.

use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use crate::look;

/// Failure to read or write the state file. Corrupt JSON is an error (never silently replaced)
/// so the caller decides whether to back it up or start over.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "state file I/O error: {e}"),
            Error::Parse(e) => write!(f, "state file is not valid JSON: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Parse(e) => Some(e),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Parse(e)
    }
}

/// The `settings` object. Defaults mirror `app.js` (`S.settings` initial value plus the
/// `!== false` / `!!` conventions used where a key is absent from that initial value), except for
/// the look: that is Nesos' own (dark, small).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub hover_open: bool,
    /// "auto" | "dark" | "light" (kept as a string so unknown values survive).
    pub theme: String,
    /// "windows" | "wallpaper" | "custom".
    pub accent_mode: String,
    pub accent: String,
    /// "left" | "center" | "right".
    pub position: String,
    pub on_top: bool,
    pub always_show: bool,
    /// "notch" | "capsule".
    pub shape: String,
    /// How far a capsule floats below the screen's edge (logical pixels, `closed::DISTANCE_MAX`).
    pub distance: u8,
    /// The closed island's clock: 12 hours instead of 24, with seconds, and with the date beside it
    /// ("off" | "short" | "full", `closed::DATES`).
    pub clock12: bool,
    pub clock_seconds: bool,
    pub clock_date: String,
    /// The number in its battery ring: "always" | "low" | "never" (`closed::BATTERY_NUMBERS`).
    pub battery_number: String,
    /// The closed island's edge fills as the song goes on (`closed::outline`).
    pub song_line: bool,
    /// A short line at the screen's edge marks where the hidden island is.
    pub hidden_line: bool,
    /// What the bubble beside the resting island shows: the date, the weather, the user's own words.
    pub rest_date: bool,
    pub rest_weather: bool,
    pub rest_text: String,
    /// Turning the wheel over the closed island changes the volume.
    pub wheel_volume: bool,
    /// The clipboard page shows the chosen entry beside the list.
    pub clip_preview: bool,
    /// Apps (by the name in the history) whose notifications only go into the history.
    pub notif_mute: Vec<String>,
    /// "small" | "normal" | "large" | "larger" (`look::SIZES`): how large the island is drawn (new
    /// in the Rust version, like the next two).
    pub island_size: String,
    /// "live" | "wallpaper" | "solid" (`look::GLASS`): what shows through the panel.
    pub glass: String,
    /// How much of it, in percent (`look::glass_tint`).
    pub transparency: u8,
    /// How dark the shadows and how round the island's own corners are, in percent of the usual.
    pub shadows: u8,
    pub corners: u8,
    /// "off" | "normal" | "clear" (`look::BORDERS`): the thin line around the glass.
    pub border: String,
    /// Family name of an installed font; empty = the system's.
    pub font: String,
    /// "springy" | "calm" (`look::STYLES`) and "relaxed" | "normal" | "snappy" (`look::SPEEDS`).
    pub motion_style: String,
    pub motion_speed: String,
    /// A song title too long for the closed island slides instead of ending in "…".
    pub marquee: bool,
    /// The sound bars and the bass glow take the album cover's colour (off: the accent).
    pub album_colour: bool,
    /// "system" | "tr" | "en" (`lang::LANGS`): the interface language (new in the Rust version).
    pub language: String,
    /// Tile order; `null` means "use the default order".
    pub order: Option<Vec<String>>,
    pub awake: bool,
    pub privacy: bool,
    pub progress: bool,
    pub bt_info: bool,
    pub copy_note: bool,
    /// Offer the one useful thing to do with a copied date, price, link, colour or foreign text.
    pub smart_copy: bool,
    pub shot_island: bool,
    pub weather: bool,
    pub mini: bool,
    pub lyrics: bool,
    /// Bass pulse around the closed media pill (new in the Rust version; off by default).
    pub bass: bool,
    /// Ctrl+Alt+M opens a new note (new in the Rust version; on by default). Electron 1.3.0 has
    /// no such key and keeps whatever it finds, so the file stays readable both ways.
    pub quick_note_key: bool,
    /// Ctrl+Alt+K opens the command bar (new in the Rust version; on by default).
    pub command_key: bool,
    /// The other shortcuts that were switched off (`hotkey::Hotkey`; new in the Rust version).
    pub keys_off: Vec<String>,
    /// Read from a file of 1.4.0 or older whose island followed the Smooth shell's look: that look
    /// is to be taken over once (`smooth::adopt`). Never written.
    #[serde(skip)]
    pub followed_smooth: bool,
    /// Go quiet while the Smooth shell's own Do Not Disturb is on; the next three: what to show
    /// although a running Smooth shows it too (all new in the Rust version).
    pub smooth_dnd: bool,
    pub smooth_osd: bool,
    pub smooth_notifs: bool,
    pub smooth_shots: bool,
    pub login: bool,
    pub hide_fullscreen: bool,
    pub notifs: bool,
    pub dnd: bool,
    pub dnd_win: bool,
    pub osd: bool,
    pub media_pin: bool,
    pub auto_update: bool,
    pub timer_pill: bool,
    /// Calculator angle mode (true = radians).
    pub rad: bool,
    /// Tile ids per page; absent until the user edits the layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<Vec<Vec<String>>>,
    pub hidden: Vec<String>,
    /// Tile id -> span such as "2x1".
    pub sizes: BTreeMap<String, String>,
    // The shapes below belong to other modules (timer, QR, translate, weather); stored opaquely
    // here so this crate does not have to know them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timer: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tr: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather_loc: Option<Value>,
    /// Unknown keys, preserved as-is.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hover_open: true,
            theme: "dark".into(),
            accent_mode: "windows".into(),
            accent: "#f08a24".into(),
            position: "center".into(),
            on_top: true,
            always_show: true,
            shape: "notch".into(),
            distance: 6,
            clock12: false,
            clock_seconds: false,
            clock_date: "off".into(),
            battery_number: "always".into(),
            song_line: true,
            hidden_line: true,
            rest_date: false,
            rest_weather: false,
            rest_text: String::new(),
            wheel_volume: true,
            clip_preview: true,
            notif_mute: Vec::new(),
            island_size: "small".into(),
            glass: "live".into(),
            transparency: look::TRANSPARENCY,
            shadows: 100,
            corners: 100,
            border: "normal".into(),
            font: String::new(),
            motion_style: "springy".into(),
            motion_speed: "normal".into(),
            marquee: true,
            album_colour: true,
            language: "system".into(),
            order: None,
            awake: false,
            privacy: true,
            progress: true,
            bt_info: true,
            copy_note: true,
            smart_copy: true,
            shot_island: true,
            weather: true,
            mini: true,
            lyrics: false,
            bass: false,
            quick_note_key: true,
            command_key: true,
            keys_off: Vec::new(),
            followed_smooth: false,
            smooth_dnd: true,
            smooth_osd: false,
            smooth_notifs: false,
            smooth_shots: false,
            login: false,
            hide_fullscreen: true,
            notifs: true,
            dnd: false,
            dnd_win: true,
            osd: true,
            media_pin: true,
            auto_update: true,
            timer_pill: true,
            rad: false,
            pages: None,
            hidden: Vec::new(),
            sizes: BTreeMap::new(),
            timer: None,
            qr: None,
            tr: None,
            weather_loc: None,
            extra: Map::new(),
        }
    }
}

/// Moves `key` out of `map` into `slot` when it has the right type. A wrong-typed value is
/// dropped and the default stays: the Electron app tolerated such values, and a single bad
/// field must not make the whole file unreadable.
fn take<T: DeserializeOwned>(map: &mut Map<String, Value>, key: &str, slot: &mut T) {
    if let Some(v) = map.remove(key) {
        if let Ok(x) = serde_json::from_value(v) {
            *slot = x;
        }
    }
}

impl Settings {
    /// Builds settings from a raw JSON object: known keys are typed (falling back to defaults),
    /// everything else lands in `extra`.
    pub fn from_map(mut m: Map<String, Value>) -> Self {
        let mut s = Settings::default();
        take(&mut m, "hoverOpen", &mut s.hover_open);
        take(&mut m, "theme", &mut s.theme);
        take(&mut m, "accentMode", &mut s.accent_mode);
        take(&mut m, "accent", &mut s.accent);
        take(&mut m, "position", &mut s.position);
        take(&mut m, "onTop", &mut s.on_top);
        take(&mut m, "alwaysShow", &mut s.always_show);
        take(&mut m, "shape", &mut s.shape);
        take(&mut m, "distance", &mut s.distance);
        take(&mut m, "clock12", &mut s.clock12);
        take(&mut m, "clockSeconds", &mut s.clock_seconds);
        take(&mut m, "clockDate", &mut s.clock_date);
        take(&mut m, "batteryNumber", &mut s.battery_number);
        take(&mut m, "songLine", &mut s.song_line);
        take(&mut m, "hiddenLine", &mut s.hidden_line);
        take(&mut m, "restDate", &mut s.rest_date);
        take(&mut m, "restWeather", &mut s.rest_weather);
        take(&mut m, "restText", &mut s.rest_text);
        take(&mut m, "wheelVolume", &mut s.wheel_volume);
        take(&mut m, "clipPreview", &mut s.clip_preview);
        take(&mut m, "notifMute", &mut s.notif_mute);
        take(&mut m, "islandSize", &mut s.island_size);
        take(&mut m, "glass", &mut s.glass);
        take(&mut m, "transparency", &mut s.transparency);
        take(&mut m, "shadows", &mut s.shadows);
        take(&mut m, "corners", &mut s.corners);
        take(&mut m, "border", &mut s.border);
        take(&mut m, "font", &mut s.font);
        take(&mut m, "motionStyle", &mut s.motion_style);
        take(&mut m, "motionSpeed", &mut s.motion_speed);
        take(&mut m, "marquee", &mut s.marquee);
        take(&mut m, "albumColour", &mut s.album_colour);
        s.older_look(m.remove("motion"));
        take(&mut m, "language", &mut s.language);
        take(&mut m, "order", &mut s.order);
        take(&mut m, "awake", &mut s.awake);
        take(&mut m, "privacy", &mut s.privacy);
        take(&mut m, "progress", &mut s.progress);
        take(&mut m, "btInfo", &mut s.bt_info);
        take(&mut m, "copyNote", &mut s.copy_note);
        take(&mut m, "smartCopy", &mut s.smart_copy);
        take(&mut m, "shotIsland", &mut s.shot_island);
        take(&mut m, "weather", &mut s.weather);
        take(&mut m, "mini", &mut s.mini);
        take(&mut m, "lyrics", &mut s.lyrics);
        take(&mut m, "bass", &mut s.bass);
        take(&mut m, "quickNoteKey", &mut s.quick_note_key);
        take(&mut m, "commandKey", &mut s.command_key);
        take(&mut m, "keysOff", &mut s.keys_off);
        take(&mut m, "smoothLook", &mut s.followed_smooth);
        take(&mut m, "smoothDnd", &mut s.smooth_dnd);
        take(&mut m, "smoothOsd", &mut s.smooth_osd);
        take(&mut m, "smoothNotifs", &mut s.smooth_notifs);
        take(&mut m, "smoothShots", &mut s.smooth_shots);
        take(&mut m, "login", &mut s.login);
        take(&mut m, "hideFullscreen", &mut s.hide_fullscreen);
        take(&mut m, "notifs", &mut s.notifs);
        take(&mut m, "dnd", &mut s.dnd);
        take(&mut m, "dndWin", &mut s.dnd_win);
        take(&mut m, "osd", &mut s.osd);
        take(&mut m, "mediaPin", &mut s.media_pin);
        take(&mut m, "autoUpdate", &mut s.auto_update);
        take(&mut m, "timerPill", &mut s.timer_pill);
        take(&mut m, "rad", &mut s.rad);
        take(&mut m, "pages", &mut s.pages);
        take(&mut m, "hidden", &mut s.hidden);
        take(&mut m, "sizes", &mut s.sizes);
        take(&mut m, "timer", &mut s.timer);
        take(&mut m, "qr", &mut s.qr);
        take(&mut m, "tr", &mut s.tr);
        take(&mut m, "weatherLoc", &mut s.weather_loc);
        s.extra = m;
        s
    }

    /// The first files with these keys had one setting for glass and transparency ("off" | "low" |
    /// "normal" | "high") and one for the two of motion ("calm" | "normal" | "fast").
    fn older_look(&mut self, motion: Option<Value>) {
        let tint = match self.glass.as_str() {
            "low" => Some(0.82),
            "normal" => Some(0.70),
            "high" => Some(0.62),
            _ => None,
        };
        if let Some(t) = tint {
            self.glass = "live".into();
            self.transparency = look::transparency(t);
        } else if self.glass == "off" {
            self.glass = "solid".into();
        }
        let (style, speed) = match motion.as_ref().and_then(Value::as_str) {
            Some("calm") => ("calm", "relaxed"),
            Some("fast") => ("springy", "snappy"),
            _ => return,
        };
        self.motion_style = style.into();
        self.motion_speed = speed.into();
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A non-object `settings` is treated like a missing one.
        Ok(match Value::deserialize(d)? {
            Value::Object(m) => Settings::from_map(m),
            _ => Settings::default(),
        })
    }
}

/// The whole file: typed `settings` plus every other top-level key untouched.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct State {
    pub settings: Settings,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl<'de> Deserialize<'de> for State {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut m = Map::<String, Value>::deserialize(d)?;
        let settings = match m.remove("settings") {
            Some(Value::Object(s)) => Settings::from_map(s),
            _ => Settings::default(),
        };
        Ok(State { settings, extra: m })
    }
}

/// `%APPDATA%\klon-notch\state.json`, or `None` when `%APPDATA%` is not set.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("klon-notch").join("state.json"))
}

/// The state file this run uses: `ADACIK_STATE` when set (tests and manual trials work on a copy
/// and never touch the real file), otherwise [`default_path`].
pub fn state_path() -> Option<PathBuf> {
    match std::env::var_os("ADACIK_STATE") {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => default_path(),
    }
}

/// Reads the state file. A missing file yields defaults; unreadable or corrupt content is an
/// error so the caller can decide (back up, ask, start over) instead of losing data silently.
pub fn load(path: &Path) -> Result<State, Error> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        Err(e) => return Err(e.into()),
    };
    // Editors on Windows like to add a UTF-8 BOM, which serde_json rejects.
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    // The Electron app treats an empty file as `{}`; do the same so such users keep starting.
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(State::default());
    }
    Ok(serde_json::from_slice(body)?)
}

/// Writes the state file atomically: temp file next to the target, flushed, then renamed over
/// it, so a crash mid-write can never leave a half-written (and thus unreadable) file.
pub fn save(path: &Path, state: &State) -> Result<(), Error> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp"); // same name the Electron app uses
    let tmp = PathBuf::from(tmp);
    let data = serde_json::to_vec(state)?;
    let result = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        io::Write::write_all(&mut f, &data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Unique scratch directory under the system temp dir (never the real %APPDATA%).
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "adacik-core-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("klon-notch").join("state.json")
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn defaults_match_reference() {
        let s = Settings::default();
        assert!(s.hover_open && s.on_top && s.always_show && s.privacy && s.auto_update);
        assert_eq!((s.theme.as_str(), s.island_size.as_str()), ("dark", "small"));
        assert_eq!(s.accent_mode, "windows");
        assert_eq!(s.accent, "#f08a24");
        assert_eq!(s.position, "center");
        assert_eq!(s.shape, "notch");
        assert!(s.order.is_none() && !s.awake && !s.lyrics && !s.login && !s.dnd);
        let st: State = serde_json::from_str("{}").unwrap();
        assert_eq!(st, State::default());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let d = Scratch::new();
        assert_eq!(load(&d.file()).unwrap(), State::default());
    }

    #[test]
    fn missing_and_wrong_typed_fields_fall_back() {
        let st: State = serde_json::from_value(json!({
            "settings": { "theme": "dark", "hoverOpen": "yes", "order": 5, "sizes": [] }
        }))
        .unwrap();
        assert_eq!(st.settings.theme, "dark");
        assert!(st.settings.hover_open); // wrong type -> default
        assert!(st.settings.order.is_none());
        assert!(st.settings.sizes.is_empty());
        assert_eq!(st.settings.accent, "#f08a24"); // missing -> default
        let st: State = serde_json::from_value(json!({ "settings": 3 })).unwrap();
        assert_eq!(st.settings, Settings::default());
    }

    #[test]
    fn unknown_fields_round_trip() {
        let src = json!({
            "settings": {
                "theme": "light", "futureFlag": {"a": [1, 2]}, "weatherLoc": {"name": "X", "lat": 1.5},
                "order": ["timer", "media"], "pages": [["timer"], ["media"]], "hidden": ["fx"],
                "sizes": {"media": "2x1"}, "timer": {"dur": 60}
            },
            "notes": [{"id": 1, "text": "merhaba ğşİ"}],
            "clips": [], "phone": {"key": "abc"}, "appIconsV": 4
        });
        let st: State = serde_json::from_value(src.clone()).unwrap();
        assert_eq!(st.extra.get("phone"), Some(&json!({"key": "abc"})));
        assert_eq!(st.settings.extra.get("futureFlag"), Some(&json!({"a": [1, 2]})));
        let out = serde_json::to_value(&st).unwrap();
        // Every original key/value must survive (defaults may add more keys to settings).
        for (k, v) in src.as_object().unwrap() {
            if k == "settings" {
                for (sk, sv) in v.as_object().unwrap() {
                    assert_eq!(&out["settings"][sk], sv, "settings.{sk}");
                }
            } else {
                assert_eq!(&out[k], v, "{k}");
            }
        }
    }

    #[test]
    fn smooth_keys_read_write_and_default() {
        let st: State = serde_json::from_value(json!({ "settings": { "theme": "dark" } })).unwrap();
        let s = &st.settings;
        assert!(s.smooth_dnd && !s.smooth_osd && !s.smooth_notifs && !s.smooth_shots);
        let keys = json!({ "smoothDnd": false, "smoothOsd": true, "smoothNotifs": true, "smoothShots": true });
        let st: State = serde_json::from_value(json!({ "settings": keys })).unwrap();
        let s = &st.settings;
        assert!(!s.smooth_dnd && s.smooth_osd && s.smooth_notifs && s.smooth_shots);
        let out = serde_json::to_value(&st).unwrap();
        for (k, v) in keys.as_object().unwrap() {
            assert_eq!(&out["settings"][k], v, "{k}");
        }
    }

    #[test]
    fn look_reads_writes_and_has_defaults() {
        let keys = json!({
            "islandSize": "large", "glass": "wallpaper", "transparency": 40, "font": "Bahnschrift",
            "motionStyle": "calm", "motionSpeed": "snappy", "marquee": false, "albumColour": false,
            "shadows": 0, "corners": 55, "border": "clear", "distance": 14, "clock12": true,
            "clockSeconds": true, "clockDate": "full", "batteryNumber": "low",
            "songLine": false, "hiddenLine": false,
            "restDate": true, "restWeather": true, "restText": "Odaklan"
        });
        let st: State = serde_json::from_value(json!({ "settings": keys })).unwrap();
        let s = &st.settings;
        assert_eq!((s.island_size.as_str(), s.glass.as_str(), s.transparency), ("large", "wallpaper", 40));
        assert_eq!((s.motion_style.as_str(), s.motion_speed.as_str()), ("calm", "snappy"));
        assert!(s.font == "Bahnschrift" && !s.marquee && !s.album_colour);
        assert_eq!((s.shadows, s.corners, s.border.as_str()), (0, 55, "clear"));
        assert!(!s.song_line && !s.hidden_line);
        assert!(s.rest_date && s.rest_weather && s.rest_text == "Odaklan");
        assert!(s.distance == 14 && s.clock12 && s.clock_seconds);
        assert_eq!((s.clock_date.as_str(), s.battery_number.as_str()), ("full", "low"));
        let out = serde_json::to_value(&st).unwrap();
        for (k, v) in keys.as_object().unwrap() {
            assert_eq!(&out["settings"][k], v, "{k}");
        }
        let s = Settings::default();
        assert_eq!((s.glass.as_str(), s.transparency), ("live", look::TRANSPARENCY));
        assert_eq!((s.shadows, s.corners, s.border.as_str()), (100, 100, "normal"));
        assert!(s.font.is_empty() && s.marquee && s.album_colour);
    }

    #[test]
    fn the_older_look_keeps_its_looks() {
        let of = |v| serde_json::from_value::<State>(json!({ "settings": v })).unwrap().settings;
        for (glass, now, t) in [("off", "solid", 75), ("low", "live", 39), ("normal", "live", 76), ("high", "live", 100)] {
            let s = of(json!({ "glass": glass }));
            assert_eq!((s.glass.as_str(), s.transparency), (now, t), "{glass}");
        }
        for (motion, style, speed) in
            [("calm", "calm", "relaxed"), ("normal", "springy", "normal"), ("fast", "springy", "snappy")]
        {
            let s = of(json!({ "motion": motion }));
            assert_eq!((s.motion_style.as_str(), s.motion_speed.as_str()), (style, speed), "{motion}");
            // gone from the file, or it would win over the new keys at the next start
            assert!(!s.extra.contains_key("motion"));
        }
    }

    #[test]
    fn following_smooth_is_seen_once_and_never_written() {
        let of = |v| serde_json::from_value::<State>(json!({ "settings": v })).unwrap();
        assert!(!of(json!({})).settings.followed_smooth && !of(json!({ "smoothLook": false })).settings.followed_smooth);
        let st = of(json!({ "smoothLook": true }));
        assert!(st.settings.followed_smooth);
        let out = serde_json::to_value(&st).unwrap();
        assert!(out["settings"].get("smoothLook").is_none() && out["settings"].get("followedSmooth").is_none());
    }

    #[test]
    fn language_reads_writes_and_defaults_to_windows() {
        let st: State = serde_json::from_value(json!({ "settings": { "theme": "dark" } })).unwrap();
        assert_eq!(st.settings.language, "system");
        let st: State = serde_json::from_value(json!({ "settings": { "language": "en" } })).unwrap();
        assert_eq!(st.settings.language, "en");
        assert_eq!(serde_json::to_value(&st).unwrap()["settings"]["language"], "en");
    }

    #[test]
    fn quick_note_key_reads_writes_and_defaults_on() {
        // A 1.3.0 file has no such key: on.
        let st: State = serde_json::from_value(json!({ "settings": { "theme": "dark" } })).unwrap();
        assert!(st.settings.quick_note_key && st.settings.command_key);
        let st: State = serde_json::from_value(json!({ "settings": { "quickNoteKey": false, "commandKey": false, "keysOff": ["timer"] } })).unwrap();
        assert!(!st.settings.quick_note_key && !st.settings.command_key);
        assert!(!st.settings.extra.contains_key("quickNoteKey"));
        let out = serde_json::to_value(&st).unwrap();
        assert_eq!(out["settings"]["quickNoteKey"], json!(false));
        assert_eq!(out["settings"]["commandKey"], json!(false));
        assert_eq!(out["settings"]["keysOff"], json!(["timer"]));
        // Wrong type: default, and the file stays readable.
        let st: State = serde_json::from_value(json!({ "settings": { "quickNoteKey": "yes" } })).unwrap();
        assert!(st.settings.quick_note_key);
    }

    #[test]
    fn corrupt_json_is_an_error() {
        let d = Scratch::new();
        fs::create_dir_all(d.file().parent().unwrap()).unwrap();
        fs::write(d.file(), "{ \"settings\": {").unwrap();
        assert!(matches!(load(&d.file()), Err(Error::Parse(_))));
        fs::write(d.file(), "[1,2]").unwrap();
        assert!(matches!(load(&d.file()), Err(Error::Parse(_))));
        // The corrupt file must be left untouched.
        assert_eq!(fs::read_to_string(d.file()).unwrap(), "[1,2]");
    }

    #[test]
    fn atomic_save_and_reload() {
        let d = Scratch::new();
        let path = d.file(); // parent dir does not exist yet: save must create it
        let mut st = State::default();
        st.settings.theme = "dark".into();
        st.settings.order = Some(vec!["media".into()]);
        st.extra.insert("notes".into(), json!([{"id": 1, "text": "x"}]));
        save(&path, &st).unwrap();
        assert!(!path.with_extension("json.tmp").exists(), "temp file left behind");
        assert_eq!(load(&path).unwrap(), st);
        // Overwrite an existing file.
        st.settings.theme = "light".into();
        save(&path, &st).unwrap();
        assert_eq!(load(&path).unwrap().settings.theme, "light");
    }

    #[test]
    fn bom_is_tolerated() {
        let d = Scratch::new();
        fs::create_dir_all(d.file().parent().unwrap()).unwrap();
        fs::write(d.file(), b"\xEF\xBB\xBF{\"settings\":{\"theme\":\"dark\"}}").unwrap();
        assert_eq!(load(&d.file()).unwrap().settings.theme, "dark");
    }
}
