//! Bass level of the default output device (WASAPI loopback), for the closed media pill's pulse.
//!
//! Runs only while the UI asks for it (something plays, the mini pill is on screen, the switch is
//! on, animations are on): `BassWatch::set_active(true)` starts one `adacik-bass` thread, `false`
//! stops it and the thread ends. The thread is event driven: the audio engine signals an event
//! for every captured packet (`AUDCLNT_STREAMFLAGS_EVENTCALLBACK`), and the thread blocks in
//! `WaitForMultipleObjects` on that event, a stop event and a "default device changed" event
//! (`IMMNotificationClient`). While the output is silent the engine sends no packets, so the
//! thread sleeps.
//!
//! Only the bass envelope leaves this module (one float, `adacik_core::bass`): samples are read
//! from the engine's buffer, run through the meter and released. Nothing is stored, written to
//! disk or sent anywhere.
//!
//! `ADACIK_TEST_BASS=1` replaces the capture with a made-up 120 bpm beat, to see the pulse
//! without playing anything.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use adacik_core::bass::BassMeter;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE, EDataFlow, ERole, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    WAVEFORMATEX, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{HRESULT, PCWSTR, implement};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

use crate::privacy::OwnedEvent;

/// After a failed start (no output device, device busy in exclusive mode, ...) the thread tries
/// again after this long, unless a new default device shows up first (which wakes it at once).
/// The only timed wait here, and only while the pill wants a pulse and the device refuses.
const RETRY_MS: u32 = 5000;

/// Starts and stops the capture; hands the latest level to the UI.
pub struct BassWatch {
    /// Highest level reported since the UI last looked (f32 bits; for non-negative floats the
    /// bit order is the number order, so `fetch_max` works on them).
    level: Arc<AtomicU32>,
    run: Option<Arc<Run>>,
    /// `ADACIK_TEST_BASS`: when the made-up beat started (None while inactive).
    test: Option<Option<Instant>>,
}

/// What the running thread and its device callback share.
struct Run {
    stop: AtomicBool,
    stop_ev: Arc<OwnedEvent>,
    restart_ev: Arc<OwnedEvent>,
}

impl Default for BassWatch {
    fn default() -> Self {
        BassWatch::new()
    }
}

impl BassWatch {
    pub fn new() -> BassWatch {
        let test = std::env::var_os("ADACIK_TEST_BASS").is_some().then_some(None);
        BassWatch { level: Arc::new(AtomicU32::new(0)), run: None, test }
    }

    /// Whether a capture thread is (or the test beat is) running.
    pub fn active(&self) -> bool {
        match &self.test {
            Some(t) => t.is_some(),
            None => self.run.is_some(),
        }
    }

    /// Starts (`true`) or stops (`false`) the capture. Repeating the current state does nothing.
    pub fn set_active(&mut self, on: bool) {
        if let Some(t) = &mut self.test {
            *t = on.then(|| t.unwrap_or_else(Instant::now));
            return;
        }
        if !on {
            if let Some(r) = self.run.take() {
                r.stop.store(true, Ordering::Relaxed);
                r.stop_ev.set();
            }
            self.level.store(0, Ordering::Relaxed);
            return;
        }
        if self.run.is_some() {
            return;
        }
        let (Some(stop_ev), Some(restart_ev)) = (OwnedEvent::new(true), OwnedEvent::new(false)) else {
            eprintln!("adacik: bass capture not started (no event)");
            return;
        };
        let run = Arc::new(Run { stop: AtomicBool::new(false), stop_ev, restart_ev });
        let (r, level) = (run.clone(), self.level.clone());
        // Small stack: the loop holds a few COM pointers and the meter; the audio engine's own
        // work runs on its threads.
        let spawned = std::thread::Builder::new()
            .name("adacik-bass".into())
            .stack_size(256 * 1024)
            .spawn(move || capture(r, level));
        match spawned {
            Ok(_) => self.run = Some(run),
            Err(e) => eprintln!("adacik: bass capture not started ({e})"),
        }
    }

    /// The highest level (0..1) since the last call, then 0 until the capture reports again.
    pub fn take_level(&self) -> f32 {
        if let Some(t) = &self.test {
            return t.map_or(0.0, test_beat);
        }
        f32::from_bits(self.level.swap(0, Ordering::Relaxed))
    }
}

impl Drop for BassWatch {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

/// A made-up beat for `ADACIK_TEST_BASS`: a kick every 0.5 s (every fourth one softer), each
/// fading over ~120 ms.
fn test_beat(start: Instant) -> f32 {
    let t = start.elapsed().as_secs_f32();
    let beat = (t / 0.5) as u32;
    let since = t - beat as f32 * 0.5;
    let peak = if beat % 4 == 3 { 0.55 } else { 1.0 };
    peak * (-since / 0.12).exp()
}

/// Wakes the capture thread (its restart event) when the default output changes.
#[implement(IMMNotificationClient)]
struct Follow(Arc<OwnedEvent>);

impl IMMNotificationClient_Impl for Follow_Impl {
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
        // Same device the volume follows (media.rs). Core Audio must not be called from inside
        // its own notification: only wake the capture thread.
        if flow == eRender && role == eMultimedia {
            self.0.set();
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

/// How a capture session ended.
enum End {
    Stop,
    /// The default device changed: open the new one.
    Restart,
    /// The device went away or failed mid-stream.
    Lost(HRESULT),
}

/// The thread: open the default output in loopback, pump packets until told otherwise, reopen
/// on a device change, wait and retry after an error.
fn capture(run: Arc<Run>, level: Arc<AtomicU32>) {
    // SAFETY: plain COM initialisation of this (new) thread; balanced below.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        eprintln!("adacik: bass capture not started ({})", e.code());
        return;
    }
    session(&run, &level);
    level.store(0, Ordering::Relaxed);
    // SAFETY: every COM object of this thread was dropped inside `session`.
    unsafe { CoUninitialize() };
}

fn session(run: &Run, level: &AtomicU32) {
    // SAFETY: COM calls on this MTA thread; interfaces are released by their wrappers.
    let enumerator: IMMDeviceEnumerator = match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
        Ok(e) => e,
        Err(e) => {
            eprintln!("adacik: bass capture not started ({})", e.code());
            return;
        }
    };
    let Some(packet_ev) = OwnedEvent::new(false) else {
        eprintln!("adacik: bass capture not started (no event)");
        return;
    };
    let follow: IMMNotificationClient = Follow(run.restart_ev.clone()).into();
    // SAFETY: as above; unregistered before `follow` is dropped.
    let followed = unsafe { enumerator.RegisterEndpointNotificationCallback(&follow) }.is_ok();
    // Logged once per distinct error, so a device that keeps refusing does not flood the log.
    let mut last_err: Option<HRESULT> = None;
    loop {
        if run.stop.load(Ordering::Relaxed) {
            break;
        }
        let end = match Stream::open(&enumerator, &packet_ev) {
            Ok(mut s) => {
                last_err = None;
                s.pump(run, &packet_ev, level)
            }
            Err(e) => End::Lost(e),
        };
        level.store(0, Ordering::Relaxed);
        match end {
            End::Stop => break,
            End::Restart => continue,
            End::Lost(e) => {
                if last_err != Some(e) {
                    eprintln!("adacik: bass capture stopped ({e}), retrying");
                    last_err = Some(e);
                }
                if wait(&[run.stop_ev.0, run.restart_ev.0], RETRY_MS) == Some(0) {
                    break;
                }
            }
        }
    }
    if followed {
        // SAFETY: registered above with this same object.
        let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&follow) };
    }
}

/// Waits for one of `handles`; its index, or None on timeout / failure.
fn wait(handles: &[isize], ms: u32) -> Option<usize> {
    // SAFETY: valid event handles owned by live `OwnedEvent`s.
    let w = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
    let i = w.wrapping_sub(WAIT_OBJECT_0) as usize;
    (i < handles.len()).then_some(i)
}

/// Sample layout of the shared-mode mix format.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sample {
    F32,
    I16,
    I32,
}

/// The mix format's sample type: IEEE float (what the engine uses on every current Windows) or
/// integer PCM, plain or WAVE_FORMAT_EXTENSIBLE.
fn sample_kind(tag: u16, bits: u16, sub: Option<u32>) -> Option<Sample> {
    const PCM: u32 = 1;
    const FLOAT: u32 = 3;
    const EXTENSIBLE: u16 = 0xFFFE;
    let base = match tag {
        EXTENSIBLE => sub?,
        t => t as u32,
    };
    match (base, bits) {
        (FLOAT, 32) => Some(Sample::F32),
        (PCM, 16) => Some(Sample::I16),
        (PCM, 32) => Some(Sample::I32),
        _ => None,
    }
}

/// One loopback stream on the default output device.
struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    kind: Sample,
    meter: BassMeter,
    /// Integer formats are converted here (reused, grows to the largest packet: ~10 ms of audio).
    scratch: Vec<f32>,
}

impl Stream {
    fn open(enumerator: &IMMDeviceEnumerator, packet_ev: &OwnedEvent) -> Result<Stream, HRESULT> {
        // SAFETY: COM calls on the MTA thread that owns these interfaces. The mix format is
        // CoTaskMem-allocated, read through unaligned copies (the struct is packed) and freed once.
        unsafe {
            let dev = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).map_err(|e| e.code())?;
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(|e| e.code())?;
            let fmt = client.GetMixFormat().map_err(|e| e.code())?;
            let f: WAVEFORMATEX = std::ptr::read_unaligned(fmt);
            // WAVEFORMATEXTENSIBLE: Samples (2) and dwChannelMask (4) follow the 18-byte header,
            // then the SubFormat GUID, whose first field is the format tag.
            let sub = (f.wFormatTag == 0xFFFE && f.cbSize >= 22)
                .then(|| std::ptr::read_unaligned((fmt as *const u8).add(24) as *const u32));
            let kind = sample_kind(f.wFormatTag, f.wBitsPerSample, sub);
            let init = match kind {
                Some(_) => client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        0,
                        0,
                        fmt,
                        None,
                    )
                    .map_err(|e| e.code()),
                // E_NOTIMPL-like: nothing in the engine uses other layouts in shared mode
                None => Err(HRESULT(0x8000_4001_u32 as i32)),
            };
            CoTaskMemFree(Some(fmt as *const core::ffi::c_void));
            init?;
            let kind = kind.unwrap_or(Sample::F32);
            client.SetEventHandle(HANDLE(packet_ev.0 as *mut core::ffi::c_void)).map_err(|e| e.code())?;
            let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.code())?;
            client.Start().map_err(|e| e.code())?;
            Ok(Stream {
                client,
                capture,
                channels: f.nChannels.max(1) as usize,
                kind,
                meter: BassMeter::new(f.nSamplesPerSec),
                scratch: Vec::new(),
            })
        }
    }

    /// Reads packets as the engine signals them, until stopped, the device changes or fails.
    fn pump(&mut self, run: &Run, packet_ev: &OwnedEvent, level: &AtomicU32) -> End {
        let handles = [packet_ev.0, run.stop_ev.0, run.restart_ev.0];
        loop {
            match wait(&handles, INFINITE) {
                Some(0) => {}
                Some(1) => return End::Stop,
                Some(2) => return End::Restart,
                _ => return End::Lost(windows::core::Error::from_thread().code()),
            }
            if run.stop.load(Ordering::Relaxed) {
                return End::Stop;
            }
            if let Err(e) = self.drain(level) {
                return End::Lost(e);
            }
        }
    }

    /// Every packet waiting in the engine's buffer through the meter.
    fn drain(&mut self, level: &AtomicU32) -> Result<(), HRESULT> {
        // SAFETY: COM calls on the owning thread; the buffer returned by GetBuffer is valid for
        // `frames * channels` samples of the mix format until ReleaseBuffer.
        unsafe {
            loop {
                if self.capture.GetNextPacketSize().map_err(|e| e.code())? == 0 {
                    return Ok(());
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.code())?;
                let n = frames as usize * self.channels;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let lv = if silent {
                    self.meter.silence(frames as usize)
                } else {
                    match self.kind {
                        Sample::F32 => {
                            let s = std::slice::from_raw_parts(data as *const f32, n);
                            self.meter.feed(s, self.channels)
                        }
                        Sample::I16 => {
                            let s = std::slice::from_raw_parts(data as *const i16, n);
                            self.scratch.clear();
                            self.scratch.extend(s.iter().map(|v| *v as f32 / 32768.0));
                            self.meter.feed(&self.scratch, self.channels)
                        }
                        Sample::I32 => {
                            let s = std::slice::from_raw_parts(data as *const i32, n);
                            self.scratch.clear();
                            self.scratch.extend(s.iter().map(|v| *v as f32 / 2_147_483_648.0));
                            self.meter.feed(&self.scratch, self.channels)
                        }
                    }
                };
                self.capture.ReleaseBuffer(frames).map_err(|e| e.code())?;
                level.fetch_max(lv.max(0.0).to_bits(), Ordering::Relaxed);
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stops the stream this thread started; errors (device gone) change nothing.
        let _ = unsafe { self.client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_formats() {
        assert_eq!(sample_kind(3, 32, None), Some(Sample::F32));
        assert_eq!(sample_kind(0xFFFE, 32, Some(3)), Some(Sample::F32));
        assert_eq!(sample_kind(0xFFFE, 16, Some(1)), Some(Sample::I16));
        assert_eq!(sample_kind(1, 32, None), Some(Sample::I32));
        assert_eq!(sample_kind(1, 24, None), None);
        assert_eq!(sample_kind(0xFFFE, 32, None), None);
    }

    #[test]
    fn test_beat_pulses() {
        let now = Instant::now();
        let v = test_beat(now);
        assert!(v > 0.9 && v <= 1.0, "{v}");
    }
}
