//! Messages between the UI thread and the worker threads.
//!
//! Workers -> UI: [`Event`] through an [`EventSender`]. The UI thread sleeps in its window message
//! loop, so a plain channel is not enough: every send also wakes it, but only when no wake is
//! already in flight, so a burst of events costs one wake-up. The wake itself is supplied by the UI
//! crate (this crate does not know the UI stack); until it is installed, events simply queue.
//!
//! UI -> workers: [`Command`] through a plain `std::sync::mpsc::Sender`, since workers block on
//! their receivers anyway.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};

use crate::settings::Settings;

/// Worker -> UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The state file could not be written; the message is for the log.
    SaveFailed(String),
    /// The settings file exists but could not be read: this session runs on defaults and saves
    /// nothing.
    StateUnreadable,
    /// Battery state; sent at start and whenever it changes.
    Power(Power),
    /// Windows' Do Not Disturb as the shell publishes it (0 off, 1 priority only, 2 alarms only,
    /// -1 unknown), unfiltered: the UI applies the 3 s filter for short "on" blips.
    WindowsDnd(i32),
    /// The foreground window covers its whole monitor (game, video, presentation).
    Fullscreen(bool),
    /// The user can see the screen: display on and session unlocked. Clocks pause while false.
    ScreenActive(bool),
    /// Wall-clock time jumped (clock or time zone changed, or the PC woke from sleep): anything
    /// that shows the time should redraw and re-arm its timer.
    TimeChanged,
    /// The current media session (Windows' "now playing"); `None` when nothing is there.
    Media(Option<MediaInfo>),
    /// The players to switch between, by AppUserModelId, and the one shown. Empty with fewer than two.
    MediaApps { ids: Vec<String>, sel: usize },
    /// Their names and icons, drawn 1:1 (asked for with `media_icons`).
    MediaIcons(Vec<(String, String, Option<Pixels>)>),
    /// Whether the player asked for with `show_player` was found and brought to the front.
    PlayerShown(bool),
    /// Cover art of the current track, already cropped square and scaled down; `None` clears it.
    MediaCover(Option<Cover>),
    /// Master volume of the default output device (0..=1) and its mute switch. Sent at start, on
    /// every change, and when the default device changes.
    Volume { level: f32, muted: bool },
    /// A toast that was not in the Action Center at the last read. `logo` is the toast's own app
    /// logo (normalised, see [`crate::notif::norm_icon`]).
    Toast { toast: Toast, logo: Option<Icon> },
    /// The app icon (from Windows' Apps folder) asked for with [`NotifRequest::AppIcon`];
    /// `None` when Windows has none.
    AppIcon { aid: String, icon: Option<Icon> },
    /// Icons read back from the state file ([`NotifRequest::StoredIcons`]): `(key, icon)` with
    /// the key as [`icon_key`] builds it. Keys that could not be read are left out.
    StoredIcons(Vec<(String, Icon)>),
    /// A weather fetch finished (`adacik-net`). `data` is `None` when it failed. `auto` is an
    /// automatic place found on the way (with when), to remember even if the forecast failed.
    Weather { data: Option<WeatherData>, auto: Option<(Loc, i64)> },
    /// City search results for `q`; `None` when the search itself failed.
    WeatherSearch { q: String, places: Option<Vec<Place>> },
    /// Exchange rates fetched; `None` when they could not be.
    Rates(Option<FxCache>),
    /// Position of the current track (seconds, as of the moment it was sent) and its length
    /// (0 when the player does not say). Sent with every session / playback / timeline change;
    /// the UI moves it on by itself while playing (helper.cs did the same extrapolation).
    MediaTimeline { pos: f64, dur: f64 },
    /// A translation finished (`seq` is the request's number); `Err` holds the text to show.
    Translated { seq: u32, result: Result<Translation, String> },
    /// Lyrics looked up for `key` (`title|artist`); empty `lines` when none were found.
    Lyrics { key: String, lyrics: Lyrics },
    /// A calendar sync finished (Windows calendar + ICS feeds), the new `calCache`.
    Calendar(Box<CalCache>),
    /// The clipboard changed and held text or an image (the clipboard watcher). `by_smooth`: the
    /// Smooth shell wrote it (something picked from its own list), nobody copied anything.
    Clip { copied: crate::clips::Copied, by_smooth: bool },
    /// Clipboard history thumbnails by image hash (asked for when the page opens).
    ClipThumbs(Vec<(String, Pixels)>),
    /// The picture the clipboard page shows large, by image hash.
    ClipPicture(String, Pixels),
    /// Quick launch icons by icon source (path, `shell:AppsFolder\..` or web link), asked for
    /// when the page opens, drawn 1:1 (made at the tiles' physical size). Sources without an icon
    /// are left out. `names`: Start menu display names by source (`shell:AppsFolder` entries).
    /// `favicons`: newly fetched site icons to cache, by [`crate::launch::origin`], as base64 PNG
    /// (empty: the site answered but has no usable icon, so it is not asked again). Local icons
    /// come first; when favicons had to be fetched a second event follows; `done` marks the last.
    LaunchIcons { icons: Vec<(String, Pixels)>, names: Vec<(String, String)>, favicons: Vec<(String, String)>, done: bool },
    /// The Start menu's programs, tidied (asked for when the Start page opens).
    StartApps(Vec<crate::start::App>),
    /// Their icons by id, tile-sized (`true`) or row-sized, drawn 1:1; programs without one are
    /// left out. They come a few at a time; `done` marks the last event of a request.
    StartIcons { icons: Vec<(String, bool, Pixels)>, done: bool },
    /// Song search: sign-in, results, covers, played and queued ([`crate::spotify`]).
    Spotify(Box<crate::spotify::News>),
    /// What Claude Code is doing ([`crate::claude`]).
    Claude(Box<crate::claude::News>),
    /// Every program with an open audio session (while the "Ses" page is open).
    Mixer(Vec<crate::mixer::App>),
    /// Their icons by key, drawn 1:1.
    MixerIcons(Vec<(String, Pixels)>),
    /// What Windows says about one shelf file (asked for while the shelf page is open).
    ShelfFile(Box<crate::shelf::FileFacts>),
    /// The info panel's big icon or picture thumbnail for `path`; `None` when the shell has none.
    ShelfPreview { path: String, image: Option<Pixels> },
    /// A Snipping Tool screenshot (Win+Shift+S, PrtScn) reached the clipboard and has a file:
    /// the Snipping Tool's auto-saved one, or our own copy (main.js `shot:new`).
    Shot(ShotInfo),
    /// Apps using the camera and the microphone right now (display names), sent at start and
    /// whenever the list changes.
    Privacy { cam: Vec<String>, mic: Vec<String> },
    /// Downloads and copies in progress (empty when none), sent when anything about them changes.
    Transfers(Vec<crate::activity::Transfer>),
    /// A download or copy finished.
    TransferDone(crate::activity::TransferDone),
    /// A Bluetooth headset connected, went away or reported its battery.
    Headset(crate::activity::HeadsetReport),
    /// Brightness of the built-in display in percent: the current value at start, then every
    /// change (laptops; never sent where the display has no brightness control).
    Brightness(u8),
    /// News of the phone link server (`phone:state`, `phone:incoming`).
    Phone(crate::phone::PhoneEvent),
    /// The updater's state changed (updater.js `emit('update', state)`). `installer` is the
    /// verified download once the state is `Ready`.
    Update { state: crate::update::UpdateState, installer: Option<std::path::PathBuf> },
}

/// main.js `shot:new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShotInfo {
    pub path: String,
    /// The Snipping Tool saved it (else the file is our own temporary copy).
    pub saved: bool,
    /// The island's thumbnail ([`crate::shot::thumb_size`]).
    pub thumb: Pixels,
    pub w: u32,
    pub h: u32,
}

/// A straight-RGBA image of any size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

pub use crate::calendar::CalCache;

/// main.js `translate` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translation {
    pub text: String,
    /// Language the service detected (`''` when it did not say).
    pub detected: String,
    /// "Google Çeviri" or "MyMemory".
    pub via: String,
}

/// main.js `lyrics:get` answer: `(seconds, line)`; plain lyrics have -1 as their time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lyrics {
    pub lines: Vec<(f64, String)>,
    pub synced: bool,
}

pub use crate::rates::FxCache;
pub use crate::weather::{Loc, Place, WeatherData};

pub use crate::notif::Toast;

/// A normalised 64 px icon: straight RGBA for drawing, plus the PNG as base64 the state file
/// stores (empty when it was read from the file, which has it already).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub size: u32,
    pub rgba: Vec<u8>,
    pub png_b64: String,
}

/// Cache / request key of an icon: `a:<aid>` for `appIcons`, `n:<app name>` for `notifIcons`.
pub fn icon_key(app_icon: bool, name: &str) -> String {
    format!("{}{name}", if app_icon { "a:" } else { "n:" })
}

/// UI -> notification worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifRequest {
    /// Fetch an app's icon by its AppUserModelId (answered with [`Event::AppIcon`]).
    AppIcon(String),
    /// Read these icons from the state file (answered with [`Event::StoredIcons`]). Keys as
    /// [`icon_key`] builds them.
    StoredIcons(Vec<String>),
    /// Start the app a notification came from (only apps Windows lists in its Apps folder).
    OpenApp(String),
    /// Show a silent Windows notification of our own (`new Notification(title, { body, silent })`,
    /// e.g. "the timer is up").
    Show { title: String, body: String },
}

/// What is playing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// AppUserModelId of the player.
    pub app: String,
}

/// Square RGBA8 image, `size` x `size` pixels, straight alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// UI -> media worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    Play,
    Pause,
    Next,
    Prev,
    /// Show this one of the last [`Event::MediaApps`].
    App(usize),
    /// Jump to this position (milliseconds), e.g. a click on a lyric line.
    Seek(i64),
    /// Master volume of the default output device, in thousandths (app.js `mcmd('vol')`).
    Volume(u16),
    /// Mute switch of the default output device.
    Mute(bool),
}

/// Battery as the closed island shows it (navigator.getBattery() in Electron).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    pub present: bool,
    /// 0..=100.
    pub percent: u8,
    /// Plugged in (Chromium reports "charging" whenever the charger is connected, even when full).
    pub charging: bool,
}

impl Power {
    /// Low battery warning: at or below 20 % and not on the charger (app.js paintInfo).
    pub fn low(&self) -> bool {
        self.present && self.percent <= 20 && !self.charging
    }
}

/// UI -> worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Settings changed; the saver writes them after a short quiet period.
    SaveSettings(Box<Settings>),
    /// Another top-level key of the state file changed; written with the same debounce.
    Patch(Patch),
    /// Write anything pending now and stop (app exit).
    Shutdown,
}

/// A change to a state-file key the UI does not keep whole in memory. Applied to the file as it
/// is on disk at write time, so whatever else is in there (other icons, notes, ...) survives.
#[derive(Debug, Clone, PartialEq)]
pub enum Patch {
    /// Replace a top-level key (`notifs`, `notifSeen`, ...).
    Set { key: String, value: serde_json::Value },
    /// Like `Set` for a list of objects, but an item without the `carry` field takes it from the
    /// stored (or still pending) item with the same `by` field. The clipboard history keeps its
    /// image thumbnails (`thumb` by `hash`) on disk only this way.
    SetCarry { key: String, value: serde_json::Value, by: &'static str, carry: &'static str },
    /// Insert or replace one entry of a top-level object (`notifIcons`, `appIcons`), creating the
    /// object when it is missing.
    MapInsert { map: String, key: String, value: serde_json::Value },
}

type Waker = Box<dyn Fn() + Send + Sync>;

struct Shared {
    /// True while a wake-up is queued and the UI has not started draining yet.
    wake_pending: AtomicBool,
    waker: OnceLock<Waker>,
}

/// Cloneable sending half, one per worker.
#[derive(Clone)]
pub struct EventSender {
    tx: Sender<Event>,
    shared: Arc<Shared>,
}

/// Receiving half; lives on the UI thread.
pub struct EventReceiver {
    rx: Receiver<Event>,
    shared: Arc<Shared>,
}

/// Creates the worker -> UI channel.
pub fn channel() -> (EventSender, EventReceiver) {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared { wake_pending: AtomicBool::new(false), waker: OnceLock::new() });
    (EventSender { tx, shared: shared.clone() }, EventReceiver { rx, shared })
}

impl EventSender {
    /// Queues `e` and wakes the UI thread unless a wake-up is already on its way. Returns false
    /// when the UI side is gone (app shutting down).
    pub fn send(&self, e: Event) -> bool {
        if self.tx.send(e).is_err() {
            return false;
        }
        if !self.shared.wake_pending.swap(true, Ordering::AcqRel)
            && let Some(wake) = self.shared.waker.get()
        {
            wake();
        }
        true
    }
}

impl EventReceiver {
    /// Installs the function that wakes the UI thread (once). It must only queue a call to
    /// [`EventReceiver::drain`] on the UI thread, never handle events itself.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.shared.waker.set(Box::new(wake));
    }

    /// Hands every queued event to `f`. Call it on the UI thread when woken, and once right after
    /// installing the waker (events sent before that did not wake anyone).
    pub fn drain(&self, mut f: impl FnMut(Event)) {
        // Cleared before reading: an event sent while we drain either gets read below or (if it
        // lands after the last try_recv) sees the flag cleared and queues a fresh wake-up.
        self.shared.wake_pending.store(false, Ordering::Release);
        while let Ok(e) = self.rx.try_recv() {
            f(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn burst_wakes_once_and_drains_all() {
        let (tx, rx) = channel();
        let wakes = Arc::new(AtomicU32::new(0));
        let w = wakes.clone();
        rx.set_waker(move || {
            w.fetch_add(1, Ordering::Relaxed);
        });
        for i in 0..5 {
            assert!(tx.send(Event::SaveFailed(i.to_string())));
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        let mut got = Vec::new();
        rx.drain(|e| got.push(e));
        assert_eq!(got.len(), 5);
        // After a drain the next event wakes again.
        tx.send(Event::SaveFailed("x".into()));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn events_before_waker_are_kept() {
        let (tx, rx) = channel();
        tx.send(Event::SaveFailed("early".into()));
        rx.set_waker(|| {});
        let mut n = 0;
        rx.drain(|_| n += 1);
        assert_eq!(n, 1);
    }

    #[test]
    fn low_battery_only_off_the_charger() {
        let p = |percent, charging| Power { present: true, percent, charging };
        assert!(p(20, false).low());
        assert!(!p(21, false).low());
        assert!(!p(5, true).low());
        assert!(!Power { present: false, ..p(5, false) }.low());
    }

    #[test]
    fn send_fails_after_receiver_dropped() {
        let (tx, rx) = channel();
        drop(rx);
        assert!(!tx.send(Event::SaveFailed("late".into())));
    }
}
