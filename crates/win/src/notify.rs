//! Windows notifications: new toasts from the Action Center, app icons, opening the sending app.
//!
//! Source: `UserNotificationListener` (read-only; for an unpackaged app Windows answers from the
//! global "Notification access" privacy switch, see `docs/ARCHITECTURE.md`). Asking it for the
//! list costs Windows ~40 ms, so it is only asked when a toast was really shown: the shell bumps
//! two WNF states for every toast (published / Action Center count changed). The Electron helper
//! read their change stamps once per loop (~3x/s); here a WNF subscription wakes the worker, which
//! reads the list right away and once more [`REREAD`] later (the toast may not be stored yet when
//! the stamp moves). Nothing runs in between: the thread sleeps on its channel.
//!
//! The worker also answers the UI's icon and open-app requests, so all COM / WinRT work happens
//! on this one MTA thread and nothing of it on the UI thread.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use adacik_core::event::{Event, EventSender, Icon, NotifRequest, Toast};
use adacik_core::notif::{self, ICON_PX};
use windows::Foundation::Size;
use windows::Storage::Streams::IRandomAccessStream;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::Shell::SHCreateItemFromParsingName;
use windows::core::{HSTRING, Interface};

use crate::img;
use crate::system::{RtlSubscribeWnfStateChangeNotification, ntdll_proc};

// helper.cs `ToastStamp()`: toast published, and the Action Center's count changed.
const WNF_TOAST_PUBLISHED: u64 = 0x0D83_063E_A3BD_0035;
const WNF_ACTION_CENTER: u64 = 0x0D83_063E_A3BC_1035;

/// Second read after a signal (the helper's "once more next round", ~330 ms there).
const REREAD: Duration = Duration::from_millis(400);
/// Logos larger than this are scaled down while decoding (they are cut to 64 px anyway).
const DECODE_MAX: u32 = 256;

enum Msg {
    /// A WNF stamp moved: a toast was shown (or the Action Center changed).
    Signal,
    Req(NotifRequest),
}

/// Sends requests (icons, open app) to the notification worker.
#[derive(Clone)]
pub struct NotifControl(Sender<Msg>);

impl NotifControl {
    pub fn send(&self, r: NotifRequest) {
        // Err only when the worker is gone (it failed to start); nothing to answer then.
        let _ = self.0.send(Msg::Req(r));
    }
}

/// Starts the worker. `state` is the state file the stored icons are read from (`None`: none).
pub fn spawn_notif_watch(tx: EventSender, state: Option<PathBuf>) -> std::io::Result<NotifControl> {
    let (mtx, mrx) = mpsc::channel();
    let ctl = NotifControl(mtx.clone());
    std::thread::Builder::new()
        .name("adacik-notif".into())
        // Small stack: WinRT calls, a 64 px icon and short strings.
        .stack_size(512 * 1024)
        .spawn(move || {
            // SAFETY: first call on this thread; joins the multithreaded apartment for its lifetime.
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            if let Some(v) = std::env::var_os("ADACIK_TEST_NOTIF") {
                scripted_toasts(tx.clone(), v == "code");
            }
            let listener = open_listener();
            let mut w = Worker { tx, state, listener, present: HashSet::new() };
            if w.listener.is_some() {
                // Whatever is in the Action Center already is not news (helper: prime).
                w.read(true);
                if !subscribe(mtx) {
                    eprintln!("adacik: toast WNF signal unavailable; new notifications are not read");
                    w.listener = None;
                }
            }
            w.run(mrx);
        })?;
    Ok(ctl)
}

/// `ADACIK_TEST_NOTIF=1`: a made-up toast every 12 s (first after 4 s), to try the island's
/// notification look without touching the user's real notifications; `=code`: a sign-in message.
/// Test aid only.
fn scripted_toasts(tx: EventSender, code: bool) {
    let _ = std::thread::Builder::new().name("adacik-test-notif".into()).stack_size(64 * 1024).spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        for n in 1u32.. {
            let toast = Toast {
                app: "Deneme".into(),
                aid: String::new(),
                title: format!("Deneme bildirimi {n}"),
                body: if code { format!("Doğrulama kodunuz: {}", 482_912 + n) } else { "Kapanış animasyonunu denemek için".into() },
            };
            tx.send(Event::Toast { toast, logo: None });
            std::thread::sleep(Duration::from_secs(12));
        }
    });
}

/// The listener when this user allows notification access; asks Windows once otherwise, like the
/// helper (Windows shows its own prompt, or answers from the privacy setting).
fn open_listener() -> Option<UserNotificationListener> {
    let l = UserNotificationListener::Current().ok()?;
    let mut acc = l.GetAccessStatus().ok()?;
    if acc != UserNotificationListenerAccessStatus::Allowed {
        acc = l.RequestAccessAsync().and_then(|op| op.join()).unwrap_or(acc);
    }
    if acc == UserNotificationListenerAccessStatus::Allowed {
        Some(l)
    } else {
        eprintln!("adacik: notification access is {acc:?}; Windows notifications are not shown");
        None
    }
}

unsafe extern "system" fn on_wnf(
    _name: u64,
    _stamp: u32,
    _type_id: *const c_void,
    context: *mut c_void,
    _buffer: *const c_void,
    _length: u32,
) -> i32 {
    // Runs on an ntdll worker thread; the context is the Sender leaked in `subscribe`.
    // SAFETY: the sender lives for the rest of the process.
    let tx = unsafe { &*(context as *const Sender<Msg>) };
    let _ = tx.send(Msg::Signal);
    0
}

/// Subscribes to both toast WNF states. Each fires once right away (change stamp 0), which
/// just causes one harmless extra read.
fn subscribe(tx: Sender<Msg>) -> bool {
    let Some(f) = ntdll_proc(b"RtlSubscribeWnfStateChangeNotification\0") else { return false };
    // SAFETY: signature as declared in system.rs.
    let subscribe: RtlSubscribeWnfStateChangeNotification = unsafe { std::mem::transmute(f) };
    // Leaked on purpose: the subscriptions last for the life of the process and their callbacks
    // may run at any time on another thread.
    let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
    let mut ok = 0;
    for name in [WNF_TOAST_PUBLISHED, WNF_ACTION_CENTER] {
        let mut sub: *mut c_void = std::ptr::null_mut();
        // SAFETY: valid out-pointer, callback and context that outlive the subscription.
        if unsafe { subscribe(&mut sub, name, 0, on_wnf, ctx, std::ptr::null(), 0, 0) } == 0 {
            ok += 1;
        }
    }
    if ok == 0 {
        // SAFETY: not handed to ntdll after all, so it is ours to free.
        drop(unsafe { Box::from_raw(ctx as *mut Sender<Msg>) });
    }
    ok > 0
}

struct Worker {
    tx: EventSender,
    state: Option<PathBuf>,
    listener: Option<UserNotificationListener>,
    /// Ids in the Action Center at the last read. Only these are remembered (the helper kept every
    /// id ever seen), so the set stays as small as the Action Center.
    present: HashSet<u32>,
}

impl Worker {
    fn run(&mut self, rx: Receiver<Msg>) {
        let mut reread: Option<Instant> = None;
        loop {
            let msg = match reread {
                None => rx.recv().ok(),
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => {
                        reread = None;
                        self.read(false);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => None,
                },
            };
            let Some(msg) = msg else { return };
            match msg {
                Msg::Signal => {
                    // A burst of signals (both states move per toast) costs one read now and one
                    // re-read after the burst.
                    if reread.is_none() {
                        self.read(false);
                    }
                    reread = Some(Instant::now() + REREAD);
                }
                Msg::Req(NotifRequest::AppIcon(aid)) => {
                    let icon = app_icon(&aid).and_then(|(px, w, h)| finish_icon(&px, w, h));
                    self.tx.send(Event::AppIcon { aid, icon });
                }
                Msg::Req(NotifRequest::StoredIcons(keys)) => self.stored_icons(&keys),
                Msg::Req(NotifRequest::OpenApp(aid)) => open_app(&aid),
                Msg::Req(NotifRequest::Show { title, body }) => {
                    if let Err(e) = show_toast(&title, &body) {
                        eprintln!("adacik: notification not shown ({e})");
                    }
                }
            }
        }
    }

    /// Reads the Action Center; every toast not there last time is sent to the UI (unless
    /// `prime`, the first read at start).
    fn read(&mut self, prime: bool) {
        let Some(l) = &self.listener else { return };
        let Ok(list) = l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|op| op.join()) else {
            return;
        };
        let n = list.Size().unwrap_or(0);
        let mut now = HashSet::with_capacity(n as usize);
        for i in 0..n {
            let Ok(un) = list.GetAt(i) else { continue };
            let Ok(id) = un.Id() else { continue };
            now.insert(id);
            if prime || self.present.contains(&id) {
                continue;
            }
            let (toast, logo) = describe(&un);
            self.tx.send(Event::Toast { toast, logo });
        }
        self.present = now;
    }

    fn stored_icons(&self, keys: &[String]) {
        let Some(path) = &self.state else {
            self.tx.send(Event::StoredIcons(Vec::new()));
            return;
        };
        let got = notif::read_icons(path, keys)
            .into_iter()
            .filter_map(|(k, b64)| {
                let png = notif::base64_decode(&b64)?;
                let (rgba, _, _) = img::decode_bytes(&png, img::Scale::Exact(ICON_PX))?;
                Some((k, Icon { size: ICON_PX, rgba, png_b64: String::new() }))
            })
            .collect();
        self.tx.send(Event::StoredIcons(got));
    }
}

/// App name, AppUserModelId, texts and logo of one toast (helper.cs `NewNotifications`).
fn describe(un: &UserNotification) -> (Toast, Option<Icon>) {
    let info = un.AppInfo().ok();
    let display = info.as_ref().and_then(|i| i.DisplayInfo().ok());
    let app = display.as_ref().and_then(|d| d.DisplayName().ok()).map(|h| h.to_string_lossy()).unwrap_or_default();
    let aid = info.as_ref().and_then(|i| i.AppUserModelId().ok()).map(|h| h.to_string_lossy()).unwrap_or_default();
    let mut texts: Vec<String> = Vec::new();
    if let Some(v) = (|| {
        let b = un.Notification().ok()?.Visual().ok()?.GetBinding(&KnownNotificationBindings::ToastGeneric().ok()?).ok()?;
        b.GetTextElements().ok()
    })() {
        for i in 0..v.Size().unwrap_or(0) {
            if let Some(t) = v.GetAt(i).ok().and_then(|t| t.Text().ok()) {
                texts.push(t.to_string_lossy());
            }
        }
    }
    let title = texts.first().cloned().unwrap_or_default();
    let body = texts.get(1..).map(|r| r.join(" ")).unwrap_or_default();
    // The toast's own logo; the app icon proper is asked for separately. Asked at the stored
    // icon's 64 px (the helper asked 32): a 32 px logo blown up to the 64 px icon and back down
    // to the card looked soft. Windows hands over the nearest size the app ships.
    let logo = display.and_then(|d| {
        let px = ICON_PX as f32;
        let stream = d.GetLogo(Size { Width: px, Height: px }).ok()?.OpenReadAsync().and_then(|op| op.join()).ok()?;
        let stream: IRandomAccessStream = stream.cast().ok()?;
        let (px, w, h) = img::decode_stream(&stream, img::Scale::Max(DECODE_MAX))?;
        finish_icon(&px, w, h)
    });
    (Toast { app, aid, title, body }, logo)
}

/// Normalises a decoded icon (core `norm_icon`) and adds the PNG the state file stores.
fn finish_icon(px: &[u8], w: u32, h: u32) -> Option<Icon> {
    let rgba = notif::norm_icon(px, w, h)?;
    let png_b64 = img::encode_png(&rgba, ICON_PX, ICON_PX).map(|b| notif::base64_encode(&b)).unwrap_or_default();
    Some(Icon { size: ICON_PX, rgba, png_b64 })
}

/// main.js only lets these through to PowerShell / explorer: the AUMID alphabet, no quotes.
fn valid_aid(aid: &str) -> bool {
    !aid.is_empty()
        && aid.chars().all(|c| c.is_alphanumeric() || c == '_' || ".!-{}\\ ".contains(c))
}

/// The app's icon as Windows' Apps folder draws it (appicon.ps1 `KlonIcon.Get`), 64 px.
/// Store apps come "plated" (logo on a coloured square); the script's manifest lookup for the
/// bare logo is not ported.
fn app_icon(aid: &str) -> Option<(Vec<u8>, u32, u32)> {
    if !valid_aid(aid) {
        return None;
    }
    img::shell_image(&HSTRING::from(format!("shell:AppsFolder\\{aid}")), ICON_PX, false)
}

/// A silent toast under our own AppUserModelId (Electron sets the same id, and the installer's
/// Start menu shortcut carries it; without that shortcut Windows drops the toast). The listener
/// skips toasts from this id, so it never comes back as a notification on the island.
fn show_toast(title: &str, body: &str) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>",
        esc(title),
        esc(body)
    );
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(notif::OWN_AID))?.Show(&toast)
}

/// Opens the app a notification came from, when Windows lists it in its Apps folder (main.js
/// `notifs:openApp`). Failure is silent: the button simply does nothing then.
fn open_app(aid: &str) {
    if !valid_aid(aid) {
        return;
    }
    let path = HSTRING::from(format!("shell:AppsFolder\\{aid}"));
    // SAFETY: COM call on this MTA thread.
    let listed = unsafe { SHCreateItemFromParsingName::<_, _, windows::Win32::UI::Shell::IShellItem>(&path, None) }.is_ok();
    if listed {
        let _ = std::process::Command::new("explorer.exe").arg(format!("shell:AppsFolder\\{aid}")).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aid_filter() {
        assert!(valid_aid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert!(valid_aid("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\notepad.exe"));
        assert!(!valid_aid("x\" & calc"));
        assert!(!valid_aid(""));
    }
}
