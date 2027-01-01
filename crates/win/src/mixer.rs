//! Per-program volume (Core Audio sessions of the default output device), for the "Ses" page.
//!
//! One `adacik-mixer` thread per visit of the page; it ends when the page drops the [`Mixer`].
//! Nothing polls: new, ended and changed sessions raise events on Core Audio's threads, which only
//! post a message here. Multithreaded apartment: session events are not delivered otherwise.
//!
//! `ADACIK_TEST_MIXER=1` replaces the sessions with a made-up list, so the page can be tried
//! without touching the volume of the user's programs.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use adacik_core::event::{Event, EventSender, Pixels};
use adacik_core::mixer::{self, SYSTEM, Voice};
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateExpired, DEVICE_STATE, EDataFlow, ERole,
    IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{BOOL, GUID, HSTRING, Interface, PCWSTR, Ref, implement};
use adacik_core::say;

/// Marks the changes made here, so their own echo is not taken for news.
const OURS: GUID = GUID::from_u128(0x7c1f6b0e_52a4_4d0c_9a55_adac1c000001);

enum Msg {
    /// A volume or mute switch changed.
    Levels,
    /// A session came or went, or the output device is another one.
    Sessions,
    Set(String, u8),
    Mute(String, bool),
    End,
}

/// The page's handle; dropping it ends the thread.
pub struct Mixer(Sender<Msg>);

impl Mixer {
    /// The list comes at once and after every change. `None` when the thread cannot start.
    pub fn start(tx: EventSender) -> Option<Mixer> {
        let (mtx, mrx) = mpsc::channel();
        let own = mtx.clone();
        let run = move || {
            if std::env::var_os("ADACIK_TEST_MIXER").is_some() {
                return scripted(&tx, &mrx);
            }
            // SAFETY: COM for this thread, released after everything made on it.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            watch(&tx, &mrx, own);
            // SAFETY: balances the call above.
            unsafe { CoUninitialize() };
        };
        std::thread::Builder::new().name("adacik-mixer".into()).stack_size(256 * 1024).spawn(run).ok()?;
        Some(Mixer(mtx))
    }

    /// Sets every session of a program (percent) and lets it be heard.
    pub fn set(&self, key: &str, level: u8) {
        // Err only when the thread is gone; nothing to set then.
        let _ = self.0.send(Msg::Set(key.into(), level.min(100)));
    }

    pub fn mute(&self, key: &str, on: bool) {
        let _ = self.0.send(Msg::Mute(key.into(), on));
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        // The event sinks hold senders too, so the channel alone would not end the thread.
        let _ = self.0.send(Msg::End);
    }
}

#[implement(IAudioSessionEvents)]
struct SessionSink(Sender<Msg>);

impl IAudioSessionEvents_Impl for SessionSink_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, by: *const GUID) -> windows::core::Result<()> {
        // SAFETY: null or a GUID valid during the call.
        if unsafe { by.as_ref() } != Some(&OURS) {
            let _ = self.0.send(Msg::Levels);
        }
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, s: AudioSessionState) -> windows::core::Result<()> {
        if s == AudioSessionStateExpired {
            let _ = self.0.send(Msg::Sessions);
        }
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        let _ = self.0.send(Msg::Sessions);
        Ok(())
    }
}

#[implement(IAudioSessionNotification)]
struct NewSink(Sender<Msg>);

impl IAudioSessionNotification_Impl for NewSink_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        let _ = self.0.send(Msg::Sessions);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceSink(Sender<Msg>);

impl IMMNotificationClient_Impl for DeviceSink_Impl {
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
        if flow == eRender && role == eMultimedia {
            let _ = self.0.send(Msg::Sessions);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Session {
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    events: IAudioSessionEvents,
    key: String,
    name: String,
}

/// The sessions of one output device; dropping it takes the event sinks off again.
struct Device {
    manager: IAudioSessionManager2,
    created: IAudioSessionNotification,
    sessions: Vec<Session>,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: COM calls on the thread that registered them, never from inside an event.
        unsafe {
            for s in &self.sessions {
                let _ = s.control.UnregisterAudioSessionNotification(&s.events);
            }
            let _ = self.manager.UnregisterSessionNotification(&self.created);
        }
    }
}

impl Device {
    fn open(devices: &IMMDeviceEnumerator, mtx: &Sender<Msg>) -> windows::core::Result<Device> {
        // SAFETY: COM calls on an MTA thread; the interfaces are released by their wrappers.
        unsafe {
            let dev = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let manager: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
            // Registered before listing, so nothing falls between; Windows sends "created" only
            // once the list has been asked for.
            let created: IAudioSessionNotification = NewSink(mtx.clone()).into();
            manager.RegisterSessionNotification(&created)?;
            let mut d = Device { manager, created, sessions: Vec::new() };
            let list = d.manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                // One that ends right now is left out.
                if let Ok(Some(s)) = list.GetSession(i).and_then(|c| session(&c, mtx)) {
                    d.sessions.push(s);
                }
            }
            Ok(d)
        }
    }

    fn voices(&self) -> Vec<Voice> {
        let read = |s: &Session| {
            // SAFETY: as above.
            let (level, muted) = unsafe { (s.volume.GetMasterVolume().ok()?, s.volume.GetMute().ok()?.as_bool()) };
            Some(Voice { key: s.key.clone(), name: s.name.clone(), level, muted })
        };
        self.sessions.iter().filter_map(read).collect()
    }

    fn change(&self, key: &str, level: Option<u8>, muted: bool) {
        for s in self.sessions.iter().filter(|s| s.key == key) {
            // SAFETY: as above. Err: the session has just ended.
            unsafe {
                if let Some(l) = level {
                    let _ = s.volume.SetMasterVolume(l as f32 / 100.0, &OURS);
                }
                let _ = s.volume.SetMute(muted, &OURS);
            }
        }
    }
}

/// `None`: over already.
fn session(c: &IAudioSessionControl, mtx: &Sender<Msg>) -> windows::core::Result<Option<Session>> {
    // SAFETY: COM calls on an MTA thread; the display name is freed as documented.
    unsafe {
        let control: IAudioSessionControl2 = c.cast()?;
        if control.GetState()? == AudioSessionStateExpired {
            return Ok(None);
        }
        let (key, name) = if control.IsSystemSoundsSession() == S_OK {
            (SYSTEM.to_string(), say!("Sistem sesleri", "System sounds").to_string())
        } else {
            let pid = control.GetProcessId()?;
            // The island's own (it listens for the bass wave): nothing to turn down. The test looks
            // for exactly this one.
            if pid == std::process::id() && !cfg!(test) {
                return Ok(None);
            }
            match crate::clip::process_path(pid) {
                Some(p) => {
                    let n = crate::privacy::file_description(&p);
                    (p, n)
                }
                // A protected program: the session's own name, if it has one.
                None => {
                    let p = control.GetDisplayName()?;
                    let n = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    (format!("pid:{pid}"), if n.is_empty() || n.starts_with('@') { say!("Bilinmeyen uygulama", "Unknown app").into() } else { n })
                }
            }
        };
        let events: IAudioSessionEvents = SessionSink(mtx.clone()).into();
        control.RegisterAudioSessionNotification(&events)?;
        Ok(Some(Session { volume: control.cast()?, control, events, key, name }))
    }
}

fn watch(tx: &EventSender, rx: &Receiver<Msg>, mtx: Sender<Msg>) {
    // SAFETY: COM calls on this MTA thread.
    let Ok(devices) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        tx.send(Event::Mixer(Vec::new()));
        return;
    };
    let follow: IMMNotificationClient = DeviceSink(mtx.clone()).into();
    // SAFETY: as above; taken off again below. Err: another device is not followed.
    let followed = unsafe { devices.RegisterEndpointNotificationCallback(&follow) }.is_ok();
    // No output device: an empty list, until one becomes the default.
    let mut dev = Device::open(&devices, &mtx).ok();
    let send = |d: &Option<Device>| tx.send(Event::Mixer(mixer::apps(&d.as_ref().map(Device::voices).unwrap_or_default())));
    send(&dev);
    'run: while let Ok(first) = rx.recv() {
        let (mut levels, mut sessions) = (false, false);
        // Whatever else is queued goes with it: a slider in another mixer sends a lot of these.
        for m in std::iter::once(first).chain(rx.try_iter()) {
            match m {
                Msg::Levels => levels = true,
                Msg::Sessions => sessions = true,
                Msg::Set(k, l) => dev.iter().for_each(|d| d.change(&k, Some(l), false)),
                Msg::Mute(k, on) => dev.iter().for_each(|d| d.change(&k, None, on)),
                Msg::End => break 'run,
            }
        }
        if sessions {
            // The old one goes first: its sinks must be off before the same sessions get new ones.
            drop(dev.take());
            dev = Device::open(&devices, &mtx).ok();
        }
        if sessions || levels {
            send(&dev);
        }
    }
    drop(dev);
    if followed {
        // SAFETY: registered above on this thread.
        let _ = unsafe { devices.UnregisterEndpointNotificationCallback(&follow) };
    }
}

/// Reads the programs' icons at `px` physical pixels on a short-lived thread and answers with
/// [`Event::MixerIcons`]; programs without one are left out. Also for the system monitor.
pub fn mixer_icons(tx: EventSender, paths: Vec<String>, px: u32) {
    let run = move || {
        // SAFETY: COM for the shell on this thread, released before it ends. Single-threaded: some
        // icon handlers need it (see crate::shelf).
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        let icon = |p: &String| {
            let (rgba, w, h) = crate::img::shell_image_fit(&HSTRING::from(p.as_str()), px, px, true)?;
            Some((p.clone(), adacik_core::shelf::fit(Pixels { w, h, rgba }, px, px)))
        };
        tx.send(Event::MixerIcons(paths.iter().filter(|p| Path::new(p).is_absolute()).filter_map(icon).collect()));
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    };
    // Err only when the thread cannot start; the page keeps its placeholders then.
    let _ = std::thread::Builder::new().name("adacik-icons".into()).stack_size(512 * 1024).spawn(run);
}

fn scripted(tx: &EventSender, rx: &Receiver<Msg>) {
    let v = |key: &str, name: &str, level: f32, muted: bool| Voice { key: key.into(), name: name.into(), level, muted };
    let mut list = vec![
        v(SYSTEM, say!("Sistem sesleri", "System sounds"), 1.0, false),
        v(r"C:\Windows\explorer.exe", "Müzik", 0.8, false),
        v(r"C:\Windows\regedit.exe", "Tarayıcı", 0.45, false),
        v(r"C:\Windows\System32\Taskmgr.exe", "Sohbet", 0.7, true),
        v(r"C:\yok.exe", "Çok uzun adı olan bir oyun penceresi", 0.0, false),
    ];
    tx.send(Event::Mixer(mixer::apps(&list)));
    while let Ok(m) = rx.recv() {
        match m {
            Msg::Set(k, l) => {
                list.iter_mut().filter(|x| x.key == k).for_each(|x| (x.level, x.muted) = (l as f32 / 100.0, false))
            }
            Msg::Mute(k, on) => list.iter_mut().filter(|x| x.key == k).for_each(|x| x.muted = on),
            Msg::End => return,
            _ => continue,
        }
        tx.send(Event::Mixer(mixer::apps(&list)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adacik_core::mixer::App;
    use std::time::{Duration, Instant};
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioRenderClient,
    };

    /// Real Core Audio, on a silent stream of this test program only: it appears when it starts,
    /// follows the page, tells of changes made elsewhere and goes when it ends.
    /// `cargo test -p adacik-win --lib mixer -- --ignored`
    #[test]
    #[ignore = "needs an audio output device"]
    fn follows_a_real_session() {
        let (tx, rx) = adacik_core::event::channel();
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let own = |l: &[App]| l.iter().find(|a| a.key.eq_ignore_ascii_case(&me)).map(|a| (a.level, a.muted));
        // The newest list for which `ok` holds, within 3 s.
        let wait = |what: &str, ok: &dyn Fn(Option<(u8, bool)>) -> bool| {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                let mut seen = false;
                rx.drain(|e| {
                    if let Event::Mixer(l) = e {
                        seen = ok(own(&l));
                    }
                });
                if seen {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("no list where {what}");
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let m = Mixer::start(tx).unwrap();
            wait("the program is not there yet", &|a| a.is_none());
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let dev = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).unwrap();
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).unwrap();
            let f = client.GetMixFormat().unwrap();
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, f, None).unwrap();
            let out: IAudioRenderClient = client.GetService().unwrap();
            let n = client.GetBufferSize().unwrap();
            out.GetBuffer(n).unwrap();
            out.ReleaseBuffer(n, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap();
            client.Start().unwrap();
            wait("it appeared", &|a| a.is_some());
            // From the page: no echo, but the session has it.
            m.mute(&me, true);
            m.set(&me, 30);
            let v: ISimpleAudioVolume = client.GetService().unwrap();
            let end = Instant::now() + Duration::from_secs(2);
            while (v.GetMasterVolume().unwrap() - 0.3).abs() > 0.001 || v.GetMute().unwrap().as_bool() {
                assert!(Instant::now() < end, "the page's change did not arrive");
                std::thread::sleep(Duration::from_millis(10));
            }
            // From elsewhere: the page is told.
            v.SetMasterVolume(0.8, std::ptr::null()).unwrap();
            v.SetMute(true, std::ptr::null()).unwrap();
            wait("another mixer's change shows", &|a| a == Some((80, true)));
            v.SetMute(false, std::ptr::null()).unwrap();
            v.SetMasterVolume(1.0, std::ptr::null()).unwrap();
            client.Stop().unwrap();
        }
    }
}
