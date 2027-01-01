//! Screenshot island, text capture and the closed island's short banners (app.js `SHOT`,
//! `shotAct`, `doShot`, `doOcr`, `vOcr`, `banner`, `onClipNew`, `dndChanged`; main.js
//! `onScreenshot`, `shot:save`).
//!
//! Nothing here runs while idle: the island's screenshot and its banner each have one one-shot
//! timer, armed only while they are on screen.

use std::time::{Duration, Instant};

use adacik_core::closed;
use adacik_core::event::ShotInfo;
use adacik_core::shot;
use slint::{Color, ComponentHandle, SharedString};

use crate::smooth::Shows;
use crate::{Act, Ctx, Island, Shot, Theme, now_ms, with_ctx};
use adacik_core::{say, sayf};

/// The "changes are not saved" banner: how long it stays, and how soon it may come back.
const UNSAVED_MS: u64 = 6000;
const UNSAVED_AGAIN: Duration = Duration::from_secs(300);

/// doShot / doOcr: the panel closes and this long later the screen is frozen (app.js 260 ms), so
/// neither it nor its closing animation ends up in the picture.
const CAPTURE_DELAY: Duration = Duration::from_millis(260);
/// Our own clipboard writes (capture, OCR text) do not get a "copied" note: the island already
/// says what happened. The watcher reports a change a moment after the write.
const OWN_WRITE_QUIET: Duration = Duration::from_millis(1500);
/// The thumbnail is dropped once the island has shrunk back (the fade-out still shows it).
const THUMB_DROP: Duration = Duration::from_millis(700);

/// Banner icons (app.js `ic()` paths; the same strings as the `Ic7` / `Ic` / `Ic6` globals).
pub(crate) mod icon {
    pub(super) const SHELF: &str = "M3 3h18a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4";
    pub(super) const PHONE: &str = "M8.5 2h7A2.5 2.5 0 0 1 18 4.5v15a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 19.5v-15A2.5 2.5 0 0 1 8.5 2zM11 18h2";
    /// The offers for copied text (crate::smart).
    pub(crate) const CALENDAR: &str = "M5 4h14a2 2 0 0 1 2 2v13a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM16 2v4M8 2v4M3 10h18";
    pub(crate) const LINK: &str = "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71";
    pub(crate) const MONEY: &str = "M7 16V4M3 8l4-4 4 4M17 8v12M21 16l-4 4-4-4";
    pub(crate) const TRANSLATE: &str = "M5 8l6 6M4 14l6-6 2-3M2 5h12M7 2h1M22 22l-5-10-5 10M14 18h6";
    pub(crate) const SONG: &str = "M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0M21 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0";
    pub(crate) const CHECK: &str = "M20 6 9 17l-5-5";
    pub(super) const X: &str = "M6 6l12 12M18 6L6 18";
    pub(super) const SCAN: &str = "M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2M7 8h8M7 12h10M7 16h6";
    pub(super) const IMAGE: &str = "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM11 9a2 2 0 1 1-4 0a2 2 0 1 1 4 0M21 15l-3.09-3.09a2 2 0 0 0-2.82 0L6 21";
    pub(super) const COPY: &str = "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2";
    pub(crate) const BELL: &str = "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0";
}

/// How long a banner stays after the cursor that held it left.
const BANNER_LEFT_MS: u64 = 1500;

/// Where a click on a banner leads (app.js `banner.action` / `banner.path`).
#[derive(Clone)]
pub(crate) enum ActTarget {
    None,
    /// A page and its title.
    Page(&'static str, &'static str),
    /// Show the file in Explorer.
    Reveal(String),
    /// "Nesos x hazır": install the downloaded update now.
    Update,
}

/// The banner's colour (`--c`).
pub(crate) enum Tint {
    Plain,
    Accent,
    Rgb(u32),
    /// The status tokens (Theme.ok / warn / err): green success, amber warning, red error.
    Ok,
    Warn,
    Err,
}

struct Cur {
    path: String,
}

#[derive(Default)]
pub(crate) struct ShotState {
    cur: Option<Cur>,
    hold: bool,
    busy: bool,
    /// When the last screenshot was shown (`SHOT.at`, for `snipEcho`).
    at: i64,
    bar_gen: i32,
    /// A capture is under way (`shooting`).
    shooting: bool,
    /// The text on the "Metin yakala" page (`OCR.text`).
    ocr_text: String,
    act: Option<ActTarget>,
    /// Do Not Disturb as last seen, and since when it is on (`dndSince`).
    dnd_last: Option<bool>,
    dnd_since: i64,
    quiet_until: Option<Instant>,
    /// When the running countdown ends; what was left of it while the cursor holds the card.
    ends: Option<Instant>,
    left: Duration,
}

impl Ctx {
    // ---------- screenshot island ----------

    /// main.js `shot:new` -> app.js: a Snipping Tool screenshot appears in the island.
    pub(crate) fn on_shot(&self, info: ShotInfo) {
        if !self.settings.borrow().shot_island || self.smooth_shows(Shows::Shots) {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let tw = closed::shot_thumb_w(info.w, info.h);
        {
            let mut st = self.sh.borrow_mut();
            st.cur = Some(Cur { path: info.path });
            st.hold = false;
            st.busy = false;
            st.at = now_ms();
        }
        let g = ui.global::<Shot>();
        let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&info.thumb.rgba, info.thumb.w, info.thumb.h);
        g.set_thumb(slint::Image::from_rgba8(px));
        g.set_thumb_w(tw);
        g.set_head(shot::head_line(info.saved, info.w, info.h).into());
        g.set_saved(info.saved);
        g.set_busy(false);
        self.closed.borrow_mut().shot_thumb_w = Some(tw);
        self.refresh_closed();
        self.shot_timer_start(Duration::from_millis(shot::SHOW_MS));
    }

    /// `shotTimer(ms)`: the island goes after `left`; the bar along its bottom runs down
    /// meanwhile, from the share of `SHOW_MS` that is left (full for a new screenshot).
    fn shot_timer_start(&self, left: Duration) {
        let Some(ui) = self.ui.upgrade() else { return };
        let bar_gen = {
            let mut st = self.sh.borrow_mut();
            st.bar_gen = st.bar_gen.wrapping_add(1);
            st.ends = Some(Instant::now() + left);
            st.bar_gen
        };
        let g = ui.global::<Shot>();
        g.set_bar_ms(left.as_millis() as i64);
        g.set_bar_from((left.as_millis() as f32 / shot::SHOW_MS as f32).min(1.0));
        g.set_running(true);
        g.set_bar_gen(bar_gen);
        self.shot_timer.start(slint::TimerMode::SingleShot, left, || {
            with_ctx(|ctx| ctx.end_shot(false));
        });
    }

    /// `shotHold`: hovering the screenshot keeps it (the cursor is on its way to a button);
    /// leaving without choosing resumes the countdown. True when the hover was taken for that.
    pub(crate) fn shot_hover(&self, on: bool) -> bool {
        if on {
            let is_shot = !self.open.get()
                && closed::mode(&self.closed.borrow(), &self.settings.borrow()) == closed::Mode::Shot;
            if !is_shot || self.sh.borrow().cur.is_none() {
                return false;
            }
            {
                let mut st = self.sh.borrow_mut();
                // A second hover while held keeps what was left at the first one.
                if !st.hold {
                    st.left = st.ends.map_or(Duration::ZERO, |e| e.saturating_duration_since(Instant::now()));
                }
                st.hold = true;
            }
            self.shot_timer.stop();
            if let Some(ui) = self.ui.upgrade() {
                ui.global::<Shot>().set_running(false);
            }
            true
        } else {
            let (was, busy) = {
                let mut st = self.sh.borrow_mut();
                (std::mem::replace(&mut st.hold, false), st.busy)
            };
            if !was {
                return false;
            }
            if !busy && self.sh.borrow().cur.is_some() {
                let left = self.sh.borrow().left.max(Duration::from_millis(shot::MIN_AFTER_HOVER_MS));
                self.shot_timer_start(left);
            }
            true
        }
    }

    /// `endShot(force)`.
    fn end_shot(&self, force: bool) {
        {
            let mut st = self.sh.borrow_mut();
            if st.cur.is_none() || (st.hold && !force) {
                return;
            }
            st.cur = None;
            st.hold = false;
            st.busy = false;
        }
        self.shot_timer.stop();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Shot>().set_running(false);
        }
        self.closed.borrow_mut().shot_thumb_w = None;
        self.refresh_closed();
        slint::Timer::single_shot(THUMB_DROP, || {
            with_ctx(|ctx| {
                if ctx.sh.borrow().cur.is_none()
                    && let Some(ui) = ctx.ui.upgrade()
                {
                    ui.global::<Shot>().set_thumb(slint::Image::default());
                }
            });
        });
    }

    /// `shotAct(a)`: the island's buttons and its thumbnail.
    fn shot_act(&self, a: &str) {
        let (path, busy) = {
            let st = self.sh.borrow();
            match &st.cur {
                Some(c) => (c.path.clone(), st.busy),
                None => return,
            }
        };
        if busy {
            return;
        }
        match a {
            "thumb" | "open" => {
                adacik_win::launch(&path);
                self.end_shot(true);
            }
            "ocr" => {
                // Can take a second or two: the button says so meanwhile.
                self.sh.borrow_mut().busy = true;
                self.shot_timer.stop();
                if let Some(ui) = self.ui.upgrade() {
                    let g = ui.global::<Shot>();
                    g.set_running(false);
                    g.set_busy(true);
                }
                let started = adacik_win::read_file_text(path.clone(), |t| {
                    // Err only when the event loop is gone.
                    let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.shot_ocr_done(t)));
                });
                if !started {
                    self.shot_ocr_done(None);
                }
            }
            "shelf" => {
                self.shelf_add_front(&path);
                self.end_shot(true);
                self.banner(
                    icon::SHELF,
                    Tint::Accent,
                    say!("Dosya rafına eklendi", "Added to the file shelf"),
                    say!("Rafı açmak için tıkla", "Click to open the shelf"),
                    ActTarget::Page("shelf", say!("Dosya rafı", "File shelf")),
                    2800,
                );
            }
            "phone" => {
                // To the phone seen most recently (online first), main.js `shot:phone`.
                let r = self.phone_shot(&path);
                self.end_shot(true);
                match r {
                    Err(true) => self.banner(
                        icon::PHONE,
                        Tint::Plain,
                        say!("Bağlı telefon yok", "No phone connected"),
                        say!("Bir telefon bağlamak için tıkla", "Click to connect a phone"),
                        ActTarget::Page("phone", say!("Telefon bağlantısı", "Phone link")),
                        3500,
                    ),
                    Err(false) => {
                        self.banner(icon::PHONE, Tint::Rgb(0xff453a), say!("Gönderilemedi", "Not sent"), say!("Dosya bulunamadı", "File not found"), ActTarget::None, 2600)
                    }
                    Ok((name, online)) => {
                        let (title, sub) = if online {
                            (sayf!("{name} cihazına gönderildi", "Sent to {name}"), say!("Telefondaki Nesos sayfasından indir", "Download it from the Nesos page on the phone"))
                        } else {
                            (sayf!("{name} için hazır", "Ready for {name}"), say!("Telefon bağlanınca indirebilir", "It can be downloaded once the phone connects"))
                        };
                        self.banner(icon::PHONE, Tint::Accent, &title, sub, ActTarget::None, 3200);
                    }
                }
            }
            "save" => {
                let saved = adacik_win::save_shot_copy(&path);
                self.end_shot(true);
                match saved {
                    Some(p) => self.banner(
                        icon::CHECK,
                        Tint::Rgb(0x34c759),
                        say!("Ekran görüntüsü kaydedildi", "Screenshot saved"),
                        say!("Resimler › Ekran görüntüleri · göstermek için tıkla", "Pictures › Screenshots · click to show it"),
                        ActTarget::Reveal(p),
                        3500,
                    ),
                    None => self.banner(icon::X, Tint::Rgb(0xff453a), say!("Kaydedilemedi", "Could not save"), "", ActTarget::None, 3500),
                }
            }
            _ => {}
        }
    }

    fn shot_ocr_done(&self, text: Option<String>) {
        self.end_shot(true);
        let t = text.unwrap_or_default();
        if t.is_empty() {
            self.banner(icon::SCAN, Tint::Plain, say!("Görüntüde metin bulunamadı", "No text in the picture"), say!("Görüntü yine panoda", "The picture is still on the clipboard"), ActTarget::None, 2600);
            return;
        }
        let sub = shot::ocr_banner_sub(&t);
        self.own_clip_text(&t);
        self.sh.borrow_mut().ocr_text = t;
        self.banner(
            icon::SCAN,
            Tint::Accent,
            say!("Metin panoya kopyalandı", "Text copied"),
            &sub,
            ActTarget::Page("ocr", say!("Metin yakala", "Capture text")),
            4200,
        );
    }

    /// The Snipping Tool's own "copied" toast right after a screenshot (`snipEcho`): the island
    /// already said it.
    pub(crate) fn snip_echo(&self, aid: &str) -> bool {
        aid.to_ascii_lowercase().contains("screensketch") && now_ms() - self.sh.borrow().at < shot::SNIP_ECHO_MS
    }

    /// The closed island was clicked. True when that is all (no panel): the screenshot island
    /// has its own buttons, and a banner that points at a file shows it. A banner that leads to
    /// a page sets that page for the panel about to open.
    pub(crate) fn closed_click(&self) -> bool {
        let Some(ui) = self.ui.upgrade() else { return false };
        let m = closed::mode(&self.closed.borrow(), &self.settings.borrow());
        match m {
            closed::Mode::Shot => true,
            closed::Mode::Remind => {
                ui.set_view_title(say!("Hatırlatmalar", "Reminders").into());
                ui.set_view("remind".into());
                false
            }
            closed::Mode::Act => {
                if self.banner_page() {
                    return false;
                }
                let target = self.sh.borrow_mut().act.take();
                match target {
                    Some(ActTarget::Reveal(p)) => {
                        adacik_win::reveal(&p);
                        self.end_banner();
                        true
                    }
                    // app.js: the "new version ready" banner installs now.
                    Some(ActTarget::Update) => {
                        self.end_banner();
                        self.update_install();
                        true
                    }
                    other => {
                        self.sh.borrow_mut().act = other;
                        false
                    }
                }
            }
            _ => false,
        }
    }

    /// A banner about a page: the panel about to open shows that page. False when there is none.
    pub(crate) fn banner_page(&self) -> bool {
        let Some(ui) = self.ui.upgrade() else { return false };
        if closed::mode(&self.closed.borrow(), &self.settings.borrow()) != closed::Mode::Act {
            return false;
        }
        let Some(ActTarget::Page(v, title)) = self.sh.borrow().act else { return false };
        self.end_banner();
        ui.set_view_title(title.into());
        ui.set_view(v.into());
        true
    }

    /// The cursor came onto the island or left it. A banner that does something on a click ("show
    /// the file", "install") waits for it, and the panel must not open over it: true then.
    pub(crate) fn banner_hover(&self, on: bool) -> bool {
        if !matches!(self.sh.borrow().act, Some(ActTarget::Reveal(_) | ActTarget::Update)) {
            return false;
        }
        if !on {
            // Only a banner that was held.
            if !self.act_timer.running() {
                self.banner_ends_in(BANNER_LEFT_MS);
            }
            return false;
        }
        let shown = !self.open.get() && closed::mode(&self.closed.borrow(), &self.settings.borrow()) == closed::Mode::Act;
        if shown {
            self.act_timer.stop();
        }
        shown
    }

    fn banner_ends_in(&self, ms: u64) {
        self.act_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), || {
            with_ctx(|ctx| ctx.end_banner());
        });
    }

    // ---------- banner (#act) ----------

    /// `banner(b, ms)`: a short message on the closed island.
    pub(crate) fn banner(&self, icon: &str, tint: Tint, title: &str, sub: &str, target: ActTarget, ms: u64) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Act>();
        g.set_icon(icon.into());
        let (tinted, c) = match tint {
            Tint::Plain => (false, Color::default()),
            Tint::Accent => (true, ui.global::<Theme>().get_ink()),
            Tint::Rgb(v) => (true, crate::rgb(v)),
            Tint::Ok => (true, ui.global::<Theme>().get_ok()),
            Tint::Warn => (true, ui.global::<Theme>().get_warn()),
            Tint::Err => (true, ui.global::<Theme>().get_err()),
        };
        g.set_tinted(tinted);
        g.set_tint(c);
        g.set_title(title.into());
        g.set_sub(SharedString::from(sub));
        g.set_ring(-1);
        g.set_banner(true);
        self.sh.borrow_mut().act = Some(target);
        self.closed.borrow_mut().banner_w = Some(closed::banner_w(title, sub));
        self.refresh_closed();
        self.banner_ends_in(ms);
    }

    /// The settings file cannot be read or written: said once, then at most every
    /// [`UNSAVED_AGAIN`], as every change fails the same way.
    pub(crate) fn tell_unsaved(&self, title: &str, sub: &str) {
        if self.unsaved_at.get().is_some_and(|t| t.elapsed() < UNSAVED_AGAIN) {
            return;
        }
        self.unsaved_at.set(Some(Instant::now()));
        self.banner(icon::X, Tint::Err, title, sub, ActTarget::None, UNSAVED_MS);
    }

    fn end_banner(&self) {
        self.act_timer.stop();
        self.sh.borrow_mut().act = None;
        // Running transfers take the act pill back; otherwise the banner fades out as it was.
        if self.closed.borrow().transfers
            && let Some(ui) = self.ui.upgrade()
        {
            ui.global::<Act>().set_banner(false);
        }
        if self.closed.borrow_mut().banner_w.take().is_some() {
            self.refresh_closed();
        }
    }

    /// `onClipNew`: something was copied anywhere in Windows (never says what: it may be a
    /// password). `image` is `(w, h)`, otherwise `len` is the text's length in JS characters.
    pub(crate) fn copy_note(&self, image: Option<(u32, u32)>, len: usize) {
        if !self.settings.borrow().copy_note || self.open.get() || self.dnd_on() || self.own_write_quiet() {
            return;
        }
        let (icon, (title, sub)) = match image {
            Some((w, h)) => (icon::IMAGE, shot::copy_note_image(w, h)),
            None => (icon::COPY, shot::copy_note_text(len)),
        };
        self.banner(icon, Tint::Accent, title, &sub, ActTarget::Page("clipboard", say!("Pano", "Clipboard")), shot::COPY_NOTE_MS);
    }

    pub(crate) fn own_write_quiet(&self) -> bool {
        self.picking.get() || self.sh.borrow().quiet_until.is_some_and(|t| Instant::now() < t)
    }

    pub(crate) fn quiet_own_write(&self) {
        self.sh.borrow_mut().quiet_until = Some(Instant::now() + OWN_WRITE_QUIET);
    }

    pub(crate) fn own_clip_text(&self, t: &str) {
        self.quiet_own_write();
        self.clipboard_put(t);
    }

    /// `dndChanged`: when Do Not Disturb ends and notifications came in meanwhile, the island
    /// says how many. Called after every closed-look refresh; acts only on a change.
    pub(crate) fn dnd_watch(&self) {
        let now = self.dnd_on();
        let n = {
            let mut st = self.sh.borrow_mut();
            let Some(was) = st.dnd_last.replace(now) else { return };
            if was == now {
                return;
            }
            if now {
                st.dnd_since = now_ms();
                return;
            }
            let since = std::mem::take(&mut st.dnd_since);
            if since == 0 {
                return;
            }
            self.nt.borrow().list.iter().filter(|e| e.at >= since).count()
        };
        if n > 0 {
            self.banner(
                icon::BELL,
                Tint::Plain,
                say!("Rahatsız etme kapandı", "Do not disturb is off"),
                &sayf!("{n} bildirim geldi · görmek için tıkla", "{n} notifications came in · click to see them"),
                ActTarget::Page("notifs", say!("Bildirimler", "Notifications")),
                4500,
            );
        }
    }

    // ---------- capture tiles (doShot / doOcr) ----------

    /// Closes the panel and hides the island (an empty window region, as the colour picker
    /// does: hiding would hand the foreground away), then starts the capture.
    pub(crate) fn capture_start(self: &std::rc::Rc<Self>, ocr: bool) {
        if self.sh.borrow().shooting || self.picking.get() {
            return;
        }
        self.sh.borrow_mut().shooting = true;
        // app.js doShot / doOcr: `wasPinned`, unpinned quietly until the capture is over.
        self.pin_suspend();
        self.picking.set(true);
        if self.open.get() {
            crate::Ctx::bump(&self.hover_gen);
            self.close_panel();
        }
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_window_region(hwnd, &[]);
            self.region.set(crate::NO_REGION);
        }
        slint::Timer::single_shot(CAPTURE_DELAY, move || {
            let started = if ocr {
                adacik_win::read_text(|r| {
                    // Err only when the event loop is gone.
                    let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.ocr_captured(r)));
                })
            } else {
                adacik_win::shoot(|r| {
                    // Err only when the event loop is gone.
                    let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.shot_captured(r)));
                })
            };
            if !started {
                with_ctx(|ctx| {
                    ctx.capture_over();
                    ctx.pin_restore();
                    ctx.toast(if ocr { say!("Yakalanamadı", "Could not capture") } else { say!("Ekran görüntüsü alınamadı", "Could not take the screenshot") });
                });
            }
        });
    }

    fn capture_over(&self) {
        self.sh.borrow_mut().shooting = false;
        self.quiet_own_write();
        self.picking.set(false);
        self.update_region();
        // Everything drawn while the region was empty never reached the screen: repaint all of
        // it (twice: once with the invisible tint, once without).
        if let Some(ui) = self.ui.upgrade() {
            ui.set_flush(ui.get_flush().wrapping_add(1));
            slint::Timer::single_shot(Duration::from_millis(40), || {
                with_ctx(|ctx| {
                    if let Some(ui) = ctx.ui.upgrade() {
                        ui.set_flush(ui.get_flush().wrapping_add(1));
                    }
                });
            });
        }
    }

    fn shot_captured(self: &std::rc::Rc<Self>, r: adacik_win::ShotOut) {
        self.capture_over();
        // doShot pins back (and so reopens the panel) whatever the outcome.
        self.pin_restore();
        match r {
            adacik_win::ShotOut::Cancelled => {}
            adacik_win::ShotOut::Failed(e) => self.toast(&sayf!("Ekran görüntüsü alınamadı: {e}", "Could not take the screenshot: {e}")),
            adacik_win::ShotOut::Saved { path } => {
                self.shelf_add_front(&path);
                self.toast(say!("Ekran görüntüsü kopyalandı · Dosya rafında da var", "Screenshot copied · Also on the file shelf"));
            }
        }
    }

    fn ocr_captured(self: &std::rc::Rc<Self>, r: adacik_win::TextOut) {
        self.capture_over();
        // doOcr pins back after a cancel, and after the page has opened. It does not after an
        // error, which looks like an oversight: here a failed capture pins back too.
        let text = match r {
            adacik_win::TextOut::Cancelled => return self.pin_restore(),
            adacik_win::TextOut::Failed(e) => {
                self.pin_restore();
                return self.toast(&sayf!("Yakalanamadı: {e}", "Could not capture: {e}"));
            }
            adacik_win::TextOut::Text(t) => t,
        };
        if !text.is_empty() {
            self.own_clip_text(&text);
        }
        let found = !text.is_empty();
        self.sh.borrow_mut().ocr_text = text;
        if let Some(ui) = self.ui.upgrade() {
            ui.set_view_title(say!("Metin yakala", "Capture text").into());
            ui.set_view("ocr".into());
            if self.open.get() {
                self.ocr_enter(&ui);
            } else {
                self.open_panel();
            }
        }
        self.pin_restore();
        self.toast(if found { say!("Metin panoya kopyalandı", "Text copied") } else { say!("Seçilen alanda metin bulunamadı", "No text in the selected area") });
    }

    // ---------- "Metin yakala" page (vOcr) ----------

    pub(crate) fn ocr_enter(&self, ui: &Island) {
        let g = ui.global::<Shot>();
        let t = self.sh.borrow().ocr_text.clone();
        g.set_count(ocr_count(&t).into());
        g.set_text(t.into());
        g.set_load(g.get_load().wrapping_add(1));
    }

    pub(crate) fn ocr_leave(&self, ui: &Island) {
        ui.global::<Shot>().set_text(SharedString::new());
    }

    fn ocr_edited(&self, t: &str) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Shot>().set_count(ocr_count(t).into());
        }
        self.sh.borrow_mut().ocr_text = t.to_string();
    }

    fn ocr_copy(&self, t: &str) {
        if t.is_empty() {
            return;
        }
        self.clipboard_put(t);
        self.toast(say!("Kopyalandı", "Copied"));
    }
}

/// `#ocount`: the length (JS characters) with a hint, or where the text comes from.
fn ocr_count(t: &str) -> String {
    if t.is_empty() {
        say!("Windows metin tanıma", "Windows text recognition").into()
    } else {
        sayf!("{} karakter · düzenleyebilirsin", "{} characters · you can edit it", adacik_core::clips::js_len(t))
    }
}

pub(crate) fn wire(ctx: &std::rc::Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Shot>();
    let c = ctx.clone();
    g.on_act(move |a: SharedString| c.shot_act(&a));
    let c = ctx.clone();
    g.on_take(move || c.capture_start(false));
    let c = ctx.clone();
    g.on_capture_text(move || c.capture_start(true));
    let c = ctx.clone();
    g.on_again(move || c.capture_start(true));
    let c = ctx.clone();
    g.on_edited(move |t: SharedString| c.ocr_edited(&t));
    let c = ctx.clone();
    g.on_copy(move |t: SharedString| c.ocr_copy(&t));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_count_line() {
        assert_eq!(ocr_count(""), "Windows metin tanıma");
        assert_eq!(ocr_count("ab😀"), "4 karakter · düzenleyebilirsin");
    }
}
