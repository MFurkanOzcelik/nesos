//! What the closed island shows besides media (app.js `onAct`, `onActDone`, `onBt`, `paintAct`,
//! `paintPriv`, `paintInfo`'s headset, the brightness half of `showOsd`).
//!
//! The watchers (adacik-win) run only while their switch is on: camera / microphone with
//! "privacy", downloads and copies with "progress", Bluetooth headphones with "btInfo". Turning
//! one off stops its thread and forgets what it reported. Brightness comes from the system
//! watcher, which runs anyway.

use adacik_core::activity::{self, Headset, HeadsetBanner, HeadsetReport, Transfer, TransferDone};
use adacik_core::event::EventSender;
use slint::ComponentHandle;

use crate::shot::{ActTarget, Tint};
use crate::{Act, Ctx, Live};
use adacik_core::{say, sayf};

/// Banner icons (the same strings as the `Ic8` global; cam / mic only appear here).
mod icon {
    pub(super) const CAM: &str = "M15 10l5-3v10l-5-3M4.5 6h8A2.5 2.5 0 0 1 15 8.5v7a2.5 2.5 0 0 1-2.5 2.5h-8A2.5 2.5 0 0 1 2 15.5v-7A2.5 2.5 0 0 1 4.5 6z";
    pub(super) const MIC: &str = "M12 2a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V5a3 3 0 0 1 3-3zM5 11a7 7 0 0 0 14 0M12 18v4";
    pub(super) const CHECK: &str = "M20 6 9 17l-5-5";
    pub(super) const HEADPHONES: &str = "M3 14v-2a9 9 0 0 1 18 0v2M4.5 14h1a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2zM18.5 14h1a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2z";
}

pub(crate) struct LiveState {
    tx: EventSender,
    priv_watch: Option<adacik_win::PrivacyWatch>,
    xfer_watch: Option<adacik_win::TransferWatch>,
    bt_watch: Option<adacik_win::HeadsetWatch>,
    /// `ACT.cam`, `ACT.mic`, `ACT.prog`, `BT`.
    cam: Vec<String>,
    mic: Vec<String>,
    prog: Vec<Transfer>,
    headset: Headset,
    /// `V.br`: the last brightness; the first report is only the baseline.
    bright: Option<u8>,
}

impl LiveState {
    pub(crate) fn new(tx: EventSender) -> LiveState {
        LiveState {
            tx,
            priv_watch: None,
            xfer_watch: None,
            bt_watch: None,
            cam: Vec::new(),
            mic: Vec::new(),
            prog: Vec::new(),
            headset: Headset::default(),
            bright: None,
        }
    }
}

impl Ctx {
    /// Starts the watchers whose switch is on and stops the others (settings applied).
    pub(crate) fn sync_watchers(&self) {
        let (privacy, progress, bt) = {
            let s = self.settings.borrow();
            (s.privacy, s.progress, s.bt_info)
        };
        {
            let mut lv = self.live.borrow_mut();
            let lv = &mut *lv;
            if privacy && lv.priv_watch.is_none() {
                lv.priv_watch = adacik_win::spawn_privacy_watch(lv.tx.clone());
            } else if !privacy && lv.priv_watch.take().is_some() {
                lv.cam.clear();
                lv.mic.clear();
            }
            if progress && lv.xfer_watch.is_none() {
                lv.xfer_watch = adacik_win::spawn_transfer_watch(lv.tx.clone());
            } else if !progress && lv.xfer_watch.take().is_some() {
                lv.prog.clear();
            }
            if bt && lv.bt_watch.is_none() {
                lv.bt_watch = adacik_win::spawn_headset_watch(lv.tx.clone());
            } else if !bt && lv.bt_watch.take().is_some() {
                lv.headset.clear();
            }
        }
        // The dot and the headset also follow the switches themselves.
        self.paint_live();
    }

    /// `onAct` (camera / microphone half): who just started gets a banner, like a phone.
    pub(crate) fn on_privacy(&self, cam: Vec<String>, mic: Vec<String>) {
        let news = {
            let mut lv = self.live.borrow_mut();
            if lv.priv_watch.is_none() {
                return; // a report that was on its way when the switch went off
            }
            let n = activity::new_users(&lv.cam, &lv.mic, &cam, &mic);
            lv.cam = cam;
            lv.mic = mic;
            n
        };
        self.paint_live();
        match news {
            Some((true, names)) => {
                self.banner(icon::CAM, Tint::Ok, say!("Kamera kullanılıyor", "Camera in use"), &names, ActTarget::None, activity::PRIV_BANNER_MS)
            }
            Some((false, names)) => {
                self.banner(icon::MIC, Tint::Warn, say!("Mikrofon kullanılıyor", "Microphone in use"), &names, ActTarget::None, activity::PRIV_BANNER_MS)
            }
            None => {}
        }
    }

    /// `onAct` (transfers half): the act pill follows the running transfers.
    pub(crate) fn on_transfers(&self, prog: Vec<Transfer>) {
        {
            let mut lv = self.live.borrow_mut();
            if lv.xfer_watch.is_none() {
                return;
            }
            lv.prog = prog;
        }
        self.paint_live();
    }

    /// `onActDone`.
    pub(crate) fn on_transfer_done(&self, d: TransferDone) {
        if self.live.borrow().xfer_watch.is_none() {
            return;
        }
        let (title, sub) = activity::done_banner(&d);
        match d {
            TransferDone::Copy => {
                self.banner(icon::CHECK, Tint::Ok, &title, &sub, ActTarget::None, activity::COPY_DONE_MS)
            }
            TransferDone::Download { path, .. } => {
                self.banner(icon::CHECK, Tint::Ok, &title, &sub, ActTarget::Reveal(path), activity::DL_DONE_MS)
            }
        }
    }

    /// `onBt`.
    pub(crate) fn on_headset(&self, r: HeadsetReport) {
        let b = {
            let mut lv = self.live.borrow_mut();
            if lv.bt_watch.is_none() {
                return;
            }
            let banners = self.settings.borrow().bt_info;
            lv.headset.apply(&r, banners)
        };
        self.paint_live();
        let (title, sub, tint, ring, ms) = match b {
            None => return,
            Some(HeadsetBanner::Connected { name, bat }) => (
                name,
                if bat >= 0 { sayf!("Bağlandı · pil %{bat}", "Connected · battery {bat}%") } else { say!("Bağlandı", "Connected").into() },
                Tint::Plain,
                bat,
                activity::BT_ON_MS,
            ),
            Some(HeadsetBanner::Gone { name }) => (name, say!("Bağlantı kesildi", "Disconnected").into(), Tint::Plain, -1, activity::BT_OFF_MS),
            Some(HeadsetBanner::Low { name, bat }) => {
                (name, sayf!("Pil azaldı · %{bat}", "Battery low · {bat}%"), Tint::Err, bat, activity::BT_LOW_MS)
            }
        };
        self.banner(icon::HEADPHONES, tint, &title, &sub, ActTarget::None, ms);
        if ring >= 0
            && let Some(ui) = self.ui.upgrade()
        {
            ui.global::<Act>().set_ring(ring);
        }
    }

    /// The display's brightness changed (by the keys, the quick settings, the power plan): the
    /// indicator shows it like a volume change.
    pub(crate) fn on_brightness(&self, v: u8) {
        let prev = self.live.borrow_mut().bright.replace(v);
        if prev.is_some_and(|p| p != v) {
            self.show_osd_raw(3, v.into());
        }
    }

    /// The closed island's pieces that follow these reports: the dot, the headset in the info
    /// pill, the transfers on the act pill, and the island's size and mode.
    pub(crate) fn paint_live(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let lv = self.live.borrow();
        let l = ui.global::<Live>();
        let cam_mic = !lv.cam.is_empty() || !lv.mic.is_empty();
        let privacy = self.settings.borrow().privacy;
        l.set_priv(privacy && cam_mic);
        l.set_priv_cam(!lv.cam.is_empty());
        l.set_priv_tip(activity::priv_tip(&lv.cam, &lv.mic).into());
        match lv.headset.cur() {
            Some((_, name, bat)) => {
                l.set_bt(self.settings.borrow().bt_info);
                l.set_bt_bat(*bat);
                l.set_bt_low(lv.headset.low_now());
                l.set_bt_tip(
                    if *bat >= 0 { sayf!("{name} · pil %{bat}", "{name} · battery {bat}%") } else { name.clone() }.into(),
                );
            }
            None => l.set_bt(false),
        }
        let a = ui.global::<Act>();
        if let Some(v) = activity::progress_view(&lv.prog) {
            a.set_copy(v.copy);
            a.set_prog_title(v.title.into());
            a.set_prog_meta(v.meta.into());
            a.set_prog_pct(v.pct.map_or(0.0, |p| p as f32 / 100.0));
            if self.closed.borrow().banner_w.is_none() {
                a.set_banner(false);
            }
        }
        let transfers = !lv.prog.is_empty();
        let headset = lv.headset.cur().is_some();
        drop(lv);
        let changed = {
            let mut c = self.closed.borrow_mut();
            let was = (c.cam_mic, c.transfers, c.headset);
            c.cam_mic = cam_mic;
            c.transfers = transfers;
            c.headset = headset;
            was != (cam_mic, transfers, headset)
        };
        if changed {
            self.refresh_closed();
        }
    }
}
