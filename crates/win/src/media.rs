//! Now playing (Windows' global media session, GSMTC) and the master volume (Core Audio).
//!
//! One worker thread in the multithreaded apartment. It sleeps on a channel; WinRT and Core
//! Audio raise their events on their own pool threads, and the handlers only post a message
//! here, so every call into the session happens on this thread, in order. Nothing polls:
//! - session: `CurrentSessionChanged`, then the session's `MediaPropertiesChanged`,
//!   `PlaybackInfoChanged` and `TimelinePropertiesChanged` (the Electron helper asked for all of it
//!   ~3x/s). The position is sent only when it jumps (seek, pause, new track); the UI moves it on
//!   by itself while playing, like app.js `mpos()` did between the helper's reports;
//! - volume: `IAudioEndpointVolumeCallback` sends straight to the UI; the default output device
//!   is followed with `IMMNotificationClient`.
//!
//! With several players the others are listened to as well, but only for playing and stopping
//! (`core::players` decides which one is shown).
//!
//! The only timed wake-ups are three cover re-checks after a track change (see `COVER_RECHECKS`).
//!
//! `ADACIK_TEST_COVER=1` replaces the session with a scripted player (two tracks with drawn
//! covers, play/pause/next/prev answered) to try the cover's look without touching the user's
//! real player. `ADACIK_TEST_COVER=two` makes it two players.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use adacik_core::event::{Cover, Event, EventSender, MediaCommand, MediaInfo, Pixels};
use adacik_core::players::Players;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
    BitmapTransform, ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::IRandomAccessStream;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, PCWSTR, implement};

/// Side of the square cover handed to the UI. The UI resamples it once per track to the exact
/// pixel size of each place it is drawn (ui::art); the largest, the media page's 108 px, is
/// enlarged 1.05x at 125 % and 1.27x at 150 % scaling, while a cover costs 64 KB instead of the
/// player's full-size image.
const COVER_PX: u32 = 128;

/// Windows often serves the previous song's cover for a moment after the title changes, and some
/// players set the artwork later without raising another change event. The Electron helper
/// re-read the cover every ~2 s for 20 s; here it is re-read three times after a track change.
///
/// The first one comes before the UI gives up on the last cover (ui COVER_WAIT, 1.5 s): two songs
/// of one album have the same cover, which must be confirmed by then or it would leave and come
/// back. Should it be the last song's after all, a later re-check replaces it.
const COVER_RECHECKS: [Duration; 3] = [Duration::from_millis(1100), Duration::from_secs(5), Duration::from_secs(12)];
/// A cover equal to the previous track's is not accepted this soon after the change.
const STALE_COVER: Duration = Duration::from_secs(1);

enum Msg {
    SessionChanged,
    /// A player that is not shown started or stopped.
    Other,
    Properties,
    Playback,
    Timeline,
    DefaultDevice,
    Cmd(MediaCommand),
}

/// Sends commands (play, pause, skip) to the media worker.
#[derive(Clone)]
pub struct MediaControl(Sender<Msg>);

impl MediaControl {
    pub fn send(&self, c: MediaCommand) {
        // Err only when the worker is gone (it failed to start); nothing to control then.
        let _ = self.0.send(Msg::Cmd(c));
    }
}

/// Starts the worker. Media and volume are sent at start and on every change.
pub fn spawn_media_watch(tx: EventSender) -> std::io::Result<MediaControl> {
    let (mtx, mrx) = mpsc::channel();
    let ctl = MediaControl(mtx.clone());
    std::thread::Builder::new().name("adacik-media".into()).spawn(move || {
        if std::env::var_os("ADACIK_TEST_COVER").is_some() {
            scripted(tx, mrx);
            return;
        }
        // SAFETY: first call on this thread; joins the multithreaded apartment for its lifetime.
        if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
            return;
        }
        let audio = Audio::start(tx.clone(), mtx.clone());
        let mut w = Worker::new(tx, mtx);
        w.run(mrx, audio);
    })?;
    Ok(ctl)
}

// ---------- volume ----------

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback(EventSender);

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        // SAFETY: Core Audio passes a valid notification for the duration of the call.
        if let Some(d) = unsafe { data.as_ref() } {
            self.0.send(Event::Volume { level: d.fMasterVolume, muted: d.bMuted.as_bool() });
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceCallback(Sender<Msg>);

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> windows::core::Result<()> {
        // Core Audio must not be called back from inside its own notification: hand it over.
        if flow == eRender && role == eMultimedia {
            let _ = self.0.send(Msg::DefaultDevice);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(
        &self,
        _: &PCWSTR,
        _: &windows::Win32::Foundation::PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Audio {
    tx: EventSender,
    enumerator: IMMDeviceEnumerator,
    // Kept alive while registered.
    _devices: IMMNotificationClient,
    callback: IAudioEndpointVolumeCallback,
    endpoint: Option<IAudioEndpointVolume>,
}

impl Audio {
    fn start(tx: EventSender, mtx: Sender<Msg>) -> Option<Audio> {
        // SAFETY: COM calls on an MTA thread; interfaces are released by their wrappers.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let devices: IMMNotificationClient = DeviceCallback(mtx).into();
            let _ = enumerator.RegisterEndpointNotificationCallback(&devices);
            let callback: IAudioEndpointVolumeCallback = VolumeCallback(tx.clone()).into();
            let mut a = Audio { tx, enumerator, _devices: devices, callback, endpoint: None };
            a.attach();
            Some(a)
        }
    }

    /// Sets the master volume (thousandths). Also un-mutes, like Windows' own slider: app.js
    /// showed the slider un-muted while dragging but left the device muted. The change comes back
    /// through the volume callback.
    fn set_volume(&self, v: u16) {
        let Some(ep) = &self.endpoint else { return };
        // Test aid: the island behaves as if it changed the volume, the device stays as it is.
        if std::env::var_os("ADACIK_TEST_VOLUME").is_some() {
            return;
        }
        // SAFETY: COM call on the MTA thread that owns the interface.
        unsafe {
            let _ = ep.SetMasterVolumeLevelScalar(v.min(1000) as f32 / 1000.0, std::ptr::null());
            if ep.GetMute().is_ok_and(|m| m.as_bool()) {
                let _ = ep.SetMute(false, std::ptr::null());
            }
        }
    }

    fn set_mute(&self, m: bool) {
        let Some(ep) = &self.endpoint else { return };
        // SAFETY: as above.
        unsafe {
            let _ = ep.SetMute(m, std::ptr::null());
        }
    }

    /// (Re)attaches to the default output device: the one the volume keys change (the helper
    /// asked for eRender / eMultimedia too).
    fn attach(&mut self) {
        // SAFETY: as above.
        unsafe {
            if let Some(old) = self.endpoint.take() {
                let _ = old.UnregisterControlChangeNotify(&self.callback);
            }
            let Ok(dev) = self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) else { return };
            let Ok(ep) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else { return };
            if let (Ok(level), Ok(muted)) = (ep.GetMasterVolumeLevelScalar(), ep.GetMute()) {
                self.tx.send(Event::Volume { level, muted: muted.as_bool() });
            }
            let _ = ep.RegisterControlChangeNotify(&self.callback);
            self.endpoint = Some(ep);
        }
    }
}

// ---------- media session ----------

struct Subscribed {
    session: Session,
    props: i64,
    playback: i64,
    timeline: i64,
}

/// A position report sent to the UI, kept to tell a real jump from plain playback.
#[derive(Clone, Copy)]
struct SentTimeline {
    pos: f64,
    dur: f64,
    playing: bool,
    at: Instant,
}

/// A reported position this far (seconds) from where playback would have carried the last one
/// counts as a jump and is sent; smaller differences are the player's own rounding.
const TIMELINE_SLACK: f64 = 0.75;
/// WinRT DateTime ticks (100 ns since 1601) at the Unix epoch.
const EPOCH_TICKS: i64 = 116_444_736_000_000_000;

struct Worker {
    tx: EventSender,
    mtx: Sender<Msg>,
    manager: Option<Manager>,
    current: Option<Subscribed>,
    /// The other players and their `PlaybackInfoChanged` registrations.
    others: Vec<(Session, i64)>,
    players: Players,
    sent_apps: (Vec<String>, usize),
    began: Instant,
    /// What the UI last got (sent again only on change).
    sent: Option<MediaInfo>,
    track: String,
    track_start: Instant,
    cover_hash: u64,
    prev_cover_hash: u64,
    rechecks: Vec<Instant>,
    timeline: Option<SentTimeline>,
}

impl Worker {
    fn new(tx: EventSender, mtx: Sender<Msg>) -> Worker {
        Worker {
            tx,
            mtx,
            manager: None,
            current: None,
            others: Vec::new(),
            players: Players::default(),
            sent_apps: Default::default(),
            began: Instant::now(),
            sent: None,
            track: String::new(),
            track_start: Instant::now(),
            cover_hash: 0,
            prev_cover_hash: 0,
            rechecks: Vec::new(),
            timeline: None,
        }
    }

    fn run(&mut self, rx: Receiver<Msg>, mut audio: Option<Audio>) {
        if let Ok(m) = Manager::RequestAsync().and_then(|op| op.join()) {
            let mtx = self.mtx.clone();
            let _ = m.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                let _ = mtx.send(Msg::SessionChanged);
                Ok(())
            }));
            let mtx = self.mtx.clone();
            let _ = m.SessionsChanged(&TypedEventHandler::new(move |_, _| {
                let _ = mtx.send(Msg::SessionChanged);
                Ok(())
            }));
            self.manager = Some(m);
        }
        self.session_changed();
        // Nothing playing at start is news too: the UI starts out with "no media" anyway.
        loop {
            let msg = match self.rechecks.first() {
                None => rx.recv().ok(),
                Some(&at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => {
                        self.rechecks.remove(0);
                        self.read_cover(false);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => None,
                },
            };
            let Some(msg) = msg else { return };
            match msg {
                Msg::SessionChanged => self.session_changed(),
                Msg::Other => {
                    let all = self.sessions();
                    if self.target(&all).map(|s| app_id(&s)) != self.current.as_ref().map(|c| app_id(&c.session)) {
                        self.session_changed();
                    }
                }
                Msg::Cmd(MediaCommand::App(i)) => {
                    // What the others do now is no start after the choice.
                    self.sessions();
                    self.players.choose(i);
                    self.session_changed();
                }
                Msg::Properties => self.properties(),
                Msg::Playback => {
                    self.publish();
                    self.send_timeline(false);
                }
                Msg::Timeline => self.send_timeline(false),
                Msg::DefaultDevice => {
                    if let Some(a) = audio.as_mut() {
                        a.attach();
                    }
                }
                Msg::Cmd(MediaCommand::Volume(v)) => {
                    if let Some(a) = audio.as_ref() {
                        a.set_volume(v);
                    }
                }
                Msg::Cmd(MediaCommand::Mute(m)) => {
                    if let Some(a) = audio.as_ref() {
                        a.set_mute(m);
                    }
                }
                Msg::Cmd(c) => self.command(c),
            }
        }
    }

    /// The players there are, one session each, told to `players` too.
    fn sessions(&mut self) -> Vec<Session> {
        let mut all: Vec<(String, bool, Session)> = Vec::new();
        for s in self.manager.as_ref().and_then(|m| m.GetSessions().ok()).into_iter().flatten() {
            let status = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus());
            let (id, playing) = (app_id(&s), status == Ok(Status::Playing));
            if id.is_empty() || status == Ok(Status::Closed) {
                continue;
            }
            // Of several sessions of one program, the one that plays.
            match all.iter_mut().find(|a| a.0 == id) {
                Some(a) if playing && !a.1 => *a = (id, playing, s),
                Some(_) => {}
                None => all.push((id, playing, s)),
            }
        }
        let now: Vec<(String, bool)> = all.iter().map(|a| (a.0.clone(), a.1)).collect();
        self.players.update(&now, self.began.elapsed().as_millis() as i64);
        all.into_iter().map(|a| a.2).collect()
    }

    /// The session to show: the user's choice, else the one Windows names.
    fn target(&self, all: &[Session]) -> Option<Session> {
        match self.players.chosen() {
            Some(id) => all.iter().find(|s| app_id(s) == id).cloned(),
            None => self.manager.as_ref().and_then(|m| m.GetCurrentSession().ok()),
        }
    }

    /// Listens to the players that are not shown, and tells the UI which there are.
    fn follow_others(&mut self, all: Vec<Session>, shown: &str) {
        for (s, token) in self.others.drain(..) {
            let _ = s.RemovePlaybackInfoChanged(token);
        }
        for s in all.into_iter().filter(|s| app_id(s) != shown) {
            let mtx = self.mtx.clone();
            let handler = TypedEventHandler::new(move |_, _| {
                let _ = mtx.send(Msg::Other);
                Ok(())
            });
            if let Ok(token) = s.PlaybackInfoChanged(&handler) {
                self.others.push((s, token));
            }
        }
        let ids: Vec<String> = self.players.ids().map(str::to_string).collect();
        let apps = match ids.iter().position(|id| id == shown) {
            Some(sel) if ids.len() > 1 => (ids, sel),
            _ => Default::default(),
        };
        if apps != self.sent_apps {
            self.sent_apps = apps.clone();
            self.tx.send(Event::MediaApps { ids: apps.0, sel: apps.1 });
        }
    }

    fn session_changed(&mut self) {
        let all = self.sessions();
        let session = self.target(&all);
        let app = session.as_ref().map(app_id).unwrap_or_default();
        if self.current.as_ref().is_some_and(|c| app_id(&c.session) != app) {
            // Another player's cover is no late one of the last song.
            self.cover_hash = 0;
        }
        self.follow_others(all, &app);
        if let Some(old) = self.current.take() {
            let _ = old.session.RemoveMediaPropertiesChanged(old.props);
            let _ = old.session.RemovePlaybackInfoChanged(old.playback);
            let _ = old.session.RemoveTimelinePropertiesChanged(old.timeline);
        }
        if let Some(session) = session {
            let (a, b, c) = (self.mtx.clone(), self.mtx.clone(), self.mtx.clone());
            let props = session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = a.send(Msg::Properties);
                    Ok(())
                }))
                .unwrap_or(0);
            let playback = session
                .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = b.send(Msg::Playback);
                    Ok(())
                }))
                .unwrap_or(0);
            let timeline = session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = c.send(Msg::Timeline);
                    Ok(())
                }))
                .unwrap_or(0);
            self.current = Some(Subscribed { session, props, playback, timeline });
        }
        self.properties();
    }

    fn info(&self) -> Option<MediaInfo> {
        let s = &self.current.as_ref()?.session;
        let p = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()).ok()?;
        let playing = s
            .GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .is_ok_and(|st| st == Status::Playing);
        Some(MediaInfo {
            title: p.Title().map(|h| h.to_string_lossy()).unwrap_or_default(),
            artist: p.Artist().map(|h| h.to_string_lossy()).unwrap_or_default(),
            playing,
            app: app_id(s),
        })
    }

    /// Sends the session to the UI if it changed; returns whether the track changed.
    fn publish(&mut self) -> bool {
        let info = self.info();
        let key = info.as_ref().map(|i| format!("{}|{}", i.title, i.artist)).unwrap_or_default();
        let new_track = key != self.track;
        if new_track {
            self.track = key;
            self.track_start = Instant::now();
            self.prev_cover_hash = self.cover_hash;
            self.cover_hash = 0;
            let now = Instant::now();
            self.rechecks = if info.is_some() { COVER_RECHECKS.iter().map(|d| now + *d).collect() } else { Vec::new() };
        }
        if info != self.sent {
            self.sent = info.clone();
            self.tx.send(Event::Media(info));
        }
        new_track
    }

    fn properties(&mut self) {
        let new_track = self.publish();
        self.send_timeline(new_track);
        self.read_cover(new_track);
    }

    /// Position (helper.cs: `Position`, plus the time since `LastUpdatedTime` while playing) and
    /// length (`EndTime - StartTime`), sent when it differs from what playback alone explains.
    fn send_timeline(&mut self, force: bool) {
        let Some(cur) = &self.current else {
            self.timeline = None;
            return;
        };
        let s = &cur.session;
        let Ok(tl) = s.GetTimelineProperties() else { return };
        let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|st| st == Status::Playing);
        let secs = |t: windows::core::Result<windows::Foundation::TimeSpan>| t.map_or(0.0, |t| t.duration as f64 / 1e7);
        let dur = (secs(tl.EndTime()) - secs(tl.StartTime())).max(0.0);
        let mut pos = secs(tl.Position());
        if playing && let Ok(u) = tl.LastUpdatedTime() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            let updated = (u.universal_time - EPOCH_TICKS) as f64 / 1e7;
            // A player that never stamps its updates reports 1601: no extrapolation then.
            if updated > 0.0 && now > updated {
                pos += now - updated;
            }
        }
        if dur > 0.0 {
            pos = pos.clamp(0.0, dur);
        }
        let now = Instant::now();
        let jump = match self.timeline {
            None => true,
            Some(t) => {
                let expect = t.pos + if t.playing { now.duration_since(t.at).as_secs_f64() } else { 0.0 };
                (pos - expect).abs() > TIMELINE_SLACK || (dur - t.dur).abs() > 0.5 || playing != t.playing
            }
        };
        if force || jump {
            self.timeline = Some(SentTimeline { pos, dur, playing, at: now });
            self.tx.send(Event::MediaTimeline { pos, dur });
        }
    }

    /// Reads, crops and scales the cover; sends it when it differs from what the UI has.
    fn read_cover(&mut self, new_track: bool) {
        let px = self.current.as_ref().and_then(|c| cover_pixels(&c.session));
        match px {
            Some(rgba) => {
                let h = fnv(&rgba);
                if accept_cover(h, self.cover_hash, self.prev_cover_hash, self.track_start.elapsed()) {
                    self.cover_hash = h;
                    self.tx.send(Event::MediaCover(Some(Cover { size: COVER_PX, rgba })));
                    return;
                }
            }
            None => {}
        }
        if new_track && self.cover_hash == 0 {
            self.tx.send(Event::MediaCover(None));
        }
    }

    fn command(&mut self, c: MediaCommand) {
        let Some(cur) = &self.current else { return };
        let s = &cur.session;
        let op = match c {
            MediaCommand::Play => s.TryPlayAsync(),
            MediaCommand::Pause => s.TryPauseAsync(),
            MediaCommand::Next => s.TrySkipNextAsync(),
            MediaCommand::Prev => s.TrySkipPreviousAsync(),
            // TimeSpan ticks are 100 ns
            MediaCommand::Seek(ms) => s.TryChangePlaybackPositionAsync(ms.max(0) * 10_000),
            // handled in `run`
            MediaCommand::Volume(_) | MediaCommand::Mute(_) | MediaCommand::App(_) => return,
        };
        // The resulting state change arrives as PlaybackInfoChanged / MediaPropertiesChanged.
        let done = op.and_then(|op| op.join());
        // A player that cannot be moved reports nothing: the bar goes back to where the song is.
        if matches!(c, MediaCommand::Seek(_)) && !matches!(done, Ok(true)) {
            self.send_timeline(true);
        }
    }
}

fn app_id(s: &Session) -> String {
    s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default()
}

/// Reads the names and icons of players at `px` physical pixels on a short-lived thread and
/// answers with [`Event::MediaIcons`].
pub fn media_icons(tx: EventSender, ids: Vec<String>, px: u32) {
    let run = move || {
        // SAFETY: COM for the shell on this thread, released before it ends (see `mixer_icons`).
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        let read = |id: String| {
            let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
            // A program without a Start menu entry of that id: "Spotify.exe" is its name then.
            let name = crate::shell::display_name(&path)
                .unwrap_or_else(|| id.strip_suffix(".exe").unwrap_or(&id).to_string());
            let icon = crate::img::shell_image_fit(&path, px, px, true)
                .map(|(rgba, w, h)| adacik_core::shelf::fit(Pixels { w, h, rgba }, px, px));
            (id, name, icon)
        };
        tx.send(Event::MediaIcons(ids.into_iter().map(read).collect()));
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    };
    // Err only when the thread cannot start; the page keeps its placeholders then.
    let _ = std::thread::Builder::new().name("adacik-icons".into()).stack_size(512 * 1024).spawn(run);
}

/// Whether a cover just read is news: not the one shown (`cur`), and not the previous track's
/// right after the change.
fn accept_cover(h: u64, cur: u64, prev: u64, since_change: Duration) -> bool {
    h != cur && (h != prev || since_change >= STALE_COVER)
}

/// The cover as COVER_PX x COVER_PX RGBA, centre-cropped to a square like the Electron canvas
/// (`drawImage` of the middle square). Decoded and scaled by Windows' own imaging codecs, so the
/// full-size image never lives in our heap.
fn cover_pixels(s: &Session) -> Option<Vec<u8>> {
    let props = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()).ok()?;
    let stream = props.Thumbnail().ok()?.OpenReadAsync().and_then(|op| op.join()).ok()?;
    let stream: IRandomAccessStream = windows::core::Interface::cast(&stream).ok()?;
    let dec = BitmapDecoder::CreateAsync(&stream).and_then(|op| op.join()).ok()?;
    let (w, h) = (dec.PixelWidth().ok()?, dec.PixelHeight().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    // The middle square, as seen in the scaled picture.
    let k = COVER_PX as f64 / w.min(h) as f64;
    let (sw, sh) = (w as f64 * k, h as f64 * k);
    let n = COVER_PX as f64;
    let (x, y) = ((sw - n) / 2.0, (sh - n) / 2.0);
    let px = scaled(&dec, (sw, sh), (x, y))?;
    let Some((dx, dy, side)) = without_strips(&px) else { return Some(px) };
    let k = n / side as f64;
    Some(scaled(&dec, (sw * k, sh * k), ((x + dx as f64) * k, (y + dy as f64) * k)).unwrap_or(px))
}

/// The picture at `size`, and of that the COVER_PX square at `at` (Windows crops after scaling).
fn scaled(dec: &BitmapDecoder, size: (f64, f64), at: (f64, f64)) -> Option<Vec<u8>> {
    let whole = |v: f64| (v.round() as u32).max(COVER_PX);
    let (sw, sh) = (whole(size.0), whole(size.1));
    let from = |v: f64, max: u32| (v.max(0.0) as u32).min(max - COVER_PX);
    let t = BitmapTransform::new().ok()?;
    t.SetScaledWidth(sw).ok()?;
    t.SetScaledHeight(sh).ok()?;
    t.SetInterpolationMode(BitmapInterpolationMode::Fant).ok()?;
    t.SetBounds(BitmapBounds { X: from(at.0, sw), Y: from(at.1, sh), Width: COVER_PX, Height: COVER_PX }).ok()?;
    let data = dec
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .and_then(|op| op.join())
        .ok()?
        .DetachPixelData()
        .ok()?;
    (data.len() == (COVER_PX * COVER_PX * 4) as usize).then(|| data.to_vec())
}

/// Some video pictures end in a light line along one side, a leftover of how they were cut, which
/// stands out on the rounded cover. The square inside such lines as (x, y, side); `None` when there
/// are none.
fn without_strips(rgba: &[u8]) -> Option<(usize, usize, usize)> {
    const N: usize = COVER_PX as usize;
    /// Wider than this it is part of the picture.
    const MAX: usize = 5;
    let light = |x: usize, y: usize| {
        let p = &rgba[(y * N + x) * 4..];
        (p[0] as i32 * 54 + p[1] as i32 * 183 + p[2] as i32 * 19) >> 8
    };
    // `at(line, i)`: the pixel `i` of the line `line` counted from that side.
    let strip = |at: &dyn Fn(usize, usize) -> i32| {
        (1..=MAX).find(|&n| {
            // Lighter than the picture behind it all along, and the picture goes on from there.
            let edge = (0..N).filter(|&i| at(0, i) - at(n, i) > 28).count();
            let on = (0..N).map(|i| (at(n, i) - at(n + 1, i)).abs()).sum::<i32>() / N as i32;
            edge * 100 >= N * 92 && on < 10
        })
    };
    let l = strip(&|n, i| light(n, i)).unwrap_or(0);
    let r = strip(&|n, i| light(N - 1 - n, i)).unwrap_or(0);
    let t = strip(&|n, i| light(i, n)).unwrap_or(0);
    let b = strip(&|n, i| light(i, N - 1 - n)).unwrap_or(0);
    if l + r + t + b == 0 {
        return None;
    }
    let (w, h) = (N - l - r, N - t - b);
    let side = w.min(h);
    Some((l + (w - side) / 2, t + (h - side) / 2, side))
}

/// `ADACIK_TEST_COVER`: a fake player with two tracks whose covers are drawn here (a diagonal
/// gradient with fine rings, so poor scaling and square corners show), answering the transport
/// commands like a real session.
fn scripted(tx: EventSender, rx: Receiver<Msg>) {
    // the first title is long on purpose: the media tile must wrap it, not cut it
    let tracks = [("Uzun bir deneme parçası adı (Canlı kayıt)", "Nesos Topluluğu"), ("İkinci parça", "Kapak testi")];
    let two = std::env::var("ADACIK_TEST_COVER").is_ok_and(|v| v == "two");
    let ids = ["SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "MSEdge"].map(String::from);
    let (mut i, mut playing) = (0usize, true);
    let send = |i: usize, playing: bool, cover: bool| {
        let (title, artist) = tracks[i];
        tx.send(Event::Media(Some(MediaInfo {
            title: title.into(),
            artist: artist.into(),
            playing,
            app: if two { ids[i].clone() } else { "adacik.test".into() },
        })));
        if cover {
            tx.send(Event::MediaCover(Some(Cover { size: COVER_PX, rgba: test_cover(i) })));
        }
    };
    let at = |pos: f64| {
        tx.send(Event::MediaTimeline { pos, dur: 214.0 });
    };
    send(i, playing, true);
    at(0.0);
    if two {
        tx.send(Event::MediaApps { ids: ids.to_vec(), sel: i });
    }
    // Like real players, a new track's cover follows its title a moment later (the UI keeps the
    // last cover meanwhile). `ADACIK_TEST_COVER=cycle` also skips to the next track every 6 s, so
    // the closed pill's track change can be watched without touching the island.
    const COVER_LAG: Duration = Duration::from_millis(400);
    const CYCLE: Duration = Duration::from_secs(6);
    let cycle = std::env::var("ADACIK_TEST_COVER").is_ok_and(|v| v == "cycle");
    let mut cover_due: Option<Instant> = None;
    let mut next_due = cycle.then(|| Instant::now() + CYCLE);
    loop {
        let due = [cover_due, next_due].into_iter().flatten().min();
        let m = match due {
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        let now = Instant::now();
        if cover_due.is_some_and(|d| d <= now) {
            cover_due = None;
            tx.send(Event::MediaCover(Some(Cover { size: COVER_PX, rgba: test_cover(i) })));
        }
        let skip = next_due.is_some_and(|d| d <= now);
        let c = match m {
            Some(Msg::Cmd(c)) => Some(c),
            _ if skip => Some(MediaCommand::Next),
            _ => None,
        };
        match c {
            Some(MediaCommand::Play | MediaCommand::Pause) => {
                playing = matches!(c, Some(MediaCommand::Play));
                send(i, playing, false);
            }
            Some(MediaCommand::Seek(ms)) => {
                println!("test player: seek {ms}");
                at(ms as f64 / 1000.0);
            }
            Some(MediaCommand::Next | MediaCommand::Prev) => {
                i = (i + 1) % tracks.len();
                send(i, playing, false);
                at(0.0);
                cover_due = Some(now + COVER_LAG);
                if cycle {
                    next_due = Some(now + CYCLE);
                }
            }
            Some(MediaCommand::App(k)) if two && k < 2 => {
                i = k;
                tx.send(Event::MediaApps { ids: ids.to_vec(), sel: i });
                send(i, playing, false);
                cover_due = Some(now + COVER_LAG);
            }
            _ => {}
        }
    }
}

fn test_cover(k: usize) -> Vec<u8> {
    let n = COVER_PX as usize;
    let mut v = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 / n as f32, y as f32 / n as f32);
            let d = ((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt();
            let ring = if (d * 40.0) as u32 % 2 == 0 { 1.0 } else { 0.82 };
            let (r, g, b) = if k == 0 {
                (255.0 * (1.0 - fx * 0.6), 90.0 + 120.0 * fy, 60.0 + 160.0 * fx * fy)
            } else {
                (40.0 + 80.0 * fy, 120.0 + 100.0 * fx, 230.0 - 90.0 * fy)
            };
            v.extend_from_slice(&[(r * ring) as u8, (g * ring) as u8, (b * ring) as u8, 255]);
        }
    }
    v
}

/// FNV-1a: tells covers apart without keeping the previous one around.
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_lines_at_the_side_are_found() {
        let n = COVER_PX as usize;
        // A picture with some life in it, and `f` on top.
        let pic = |f: &dyn Fn(usize, usize) -> Option<u8>| {
            let v = |x: usize, y: usize| f(x, y).unwrap_or((40 + (x + 2 * y) % 90) as u8);
            (0..n * n).flat_map(|i| [v(i % n, i / n), v(i % n, i / n), v(i % n, i / n), 255]).collect::<Vec<u8>>()
        };
        assert_eq!(without_strips(&pic(&|_, _| None)), None);
        // two lines on the right, the inner one half mixed with the picture
        let right = pic(&|x, _| match n - x {
            1 => Some(235),
            2 => Some(180),
            _ => None,
        });
        assert_eq!(without_strips(&right), Some((0, 1, n - 2)));
        // a line that covers half the side, a light half of the picture, a slow gradient
        assert_eq!(without_strips(&pic(&|x, y| (x + 1 == n && y < n / 2).then_some(235))), None);
        assert_eq!(without_strips(&pic(&|x, _| (x > n / 2).then_some(235))), None);
        assert_eq!(without_strips(&pic(&|x, _| Some((x * 2) as u8))), None);
    }

    /// The UI drops the last cover 1.5 s after a track change (COVER_WAIT); the next song of the
    /// same album must have confirmed it by then.
    #[test]
    fn same_album_keeps_its_cover() {
        let (album, other) = (7, 9);
        assert!(!accept_cover(album, 0, album, Duration::from_millis(50)));
        let first = COVER_RECHECKS.iter().find(|at| accept_cover(album, 0, album, **at)).unwrap();
        assert!(*first < Duration::from_millis(1400), "{first:?}");
        // a different one is taken at once, and also after the old one was confirmed
        assert!(accept_cover(other, 0, album, Duration::from_millis(50)));
        assert!(accept_cover(other, album, album, Duration::from_secs(5)));
        assert!(!accept_cover(album, album, album, Duration::from_secs(5)));
    }
}
