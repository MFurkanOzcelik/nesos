//! Phone link page (app.js `vPhone`, `paintPhone`, `phSent`, the `phone:state` /
//! `phone:incoming` listeners; main.js `phone:*` handlers and `shot:phone`).
//!
//! The server lives in `adacik-phone` and runs only while a phone is paired or pairing was
//! started (Electron's rule; there is no setting for it). This side draws its snapshot: it is
//! read when the page opens and again on every `PhoneEvent::Changed`, and dropped when the page
//! closes. The only timer is the "Uzakta · 5 dk önce" refresh (app.js `every(…, 30000)`), armed
//! while the page shows a phone that is away.

use std::rc::Rc;
use std::time::Duration;

use adacik_core::notif::Toast;
use adacik_core::phone::{self as model, ItemKind, PhoneEvent, Snapshot};
use adacik_core::sysmon::fmt_bytes;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, PhDev, PhItem, PhoneLink, now_ms, with_ctx};
use adacik_core::{lang, say, sayf};

const AGO_REFRESH: Duration = Duration::from_secs(30);

pub(crate) struct PhoneState {
    pub(crate) link: Option<adacik_phone::Phone>,
    /// `phSel`: the phone the page shows ("" = the first one).
    sel: String,
    /// `phView === 'qr'`: the pairing code is up although a phone is paired.
    qr_view: bool,
    /// Last snapshot while the page is open; ids of the phones known at the last report (a new
    /// one is the phone that just paired).
    snap: Option<Snapshot>,
    known: Option<Vec<String>>,
    /// The QR image is remade only when the link changes.
    qr_for: String,
    /// "Bu telefonu kaldır" was pressed once.
    sure: bool,
}

impl PhoneState {
    pub(crate) fn new(link: Option<adacik_phone::Phone>) -> PhoneState {
        let known = link.as_ref().map(|l| l.snapshot().devices.into_iter().map(|d| d.id).collect());
        PhoneState { link, sel: String::new(), qr_view: false, snap: None, known, qr_for: String::new(), sure: false }
    }
}

/// app.js `phAgo`.
fn ago(t: i64) -> String {
    if t == 0 {
        return String::new();
    }
    let s = (now_ms() - t) / 1000;
    if s < 60 {
        say!("az önce", "just now").into()
    } else if s < 3600 {
        sayf!("{} dk önce", "{} min ago", s / 60)
    } else if s < 86_400 {
        sayf!("{} sa önce", "{} h ago", s / 3600)
    } else {
        let d = adacik_win::local_stamp(t);
        format!("{} {}", d.day, lang::month_short(d.month as usize))
    }
}

impl Ctx {
    fn ph_shown(&self, ui: &Island) -> bool {
        self.open.get() && ui.get_mounted() && ui.get_view() == "phone"
    }

    fn ph_link(&self) -> Option<adacik_phone::Phone> {
        self.ph.borrow().link.clone()
    }

    pub(crate) fn phone_enter(&self, ui: &Island) {
        {
            let mut st = self.ph.borrow_mut();
            st.snap = st.link.as_ref().map(|l| l.snapshot());
            st.sure = false;
        }
        ui.global::<PhoneLink>().set_editing(false);
        self.phone_paint(ui);
    }

    pub(crate) fn phone_leave(&self, ui: &Island) {
        {
            let mut st = self.ph.borrow_mut();
            if st.snap.is_none() {
                return;
            }
            st.snap = None;
            st.qr_for.clear();
            st.sure = false;
            // vPhone starts on the automatic view next time
            st.qr_view = false;
        }
        self.ph_timer.stop();
        let g = ui.global::<PhoneLink>();
        g.set_qr(slint::Image::default());
        g.set_items(ModelRc::default());
        g.set_devs(ModelRc::default());
        g.set_editing(false);
        g.set_over(false);
    }

    /// `paintPhone`.
    fn phone_paint(&self, ui: &Island) {
        let g = ui.global::<PhoneLink>();
        let mut st = self.ph.borrow_mut();
        let Some(snap) = st.snap.clone() else { return };
        g.set_ip(snap.ip.clone().unwrap_or_default().into());
        g.set_paired(snap.paired());
        if !snap.paired() && !snap.running {
            st.qr_view = false;
            g.set_mode(0);
            self.ph_timer.stop();
            return;
        }
        if !snap.paired() || st.qr_view {
            if st.qr_for != snap.url {
                let o = adacik_tools::qr::QrOpts {
                    style: "square".into(),
                    corners: "square".into(),
                    color: "#111111".into(),
                    bg: "white".into(),
                    label: String::new(),
                };
                let img = adacik_tools::qr::qr_svg(&o, &snap.url, None)
                    .ok()
                    .and_then(|s| slint::Image::load_from_svg_data(s.as_bytes()).ok())
                    .unwrap_or_default();
                g.set_qr(img);
                st.qr_for = snap.url.clone();
            }
            g.set_addr(snap.url.split('#').next().unwrap_or("").into());
            g.set_mode(1);
            self.ph_timer.stop();
            return;
        }
        // ---- connected ----
        let dv = snap.devices.iter().find(|d| d.id == st.sel).or(snap.devices.first()).cloned();
        let Some(dv) = dv else { return };
        st.sel = dv.id.clone();
        let sure = st.sure;
        drop(st);
        let devs: Vec<PhDev> = if snap.devices.len() > 1 {
            snap.devices.iter().map(|d| PhDev { id: d.id.as_str().into(), name: d.name.as_str().into(), on: d.online }).collect()
        } else {
            Vec::new()
        };
        g.set_devs(ModelRc::new(VecModel::from(devs)));
        g.set_sel(dv.id.as_str().into());
        g.set_name(dv.name.as_str().into());
        g.set_kind(dv.kind.as_str().into());
        g.set_online(dv.online);
        g.set_status(
            (if dv.online {
                say!("Bağlı · şifreli", "Connected · encrypted").to_string()
            } else if dv.legacy {
                say!("QR kodu yeniden okutmalı", "Must scan the QR code again").into()
            } else {
                sayf!("Uzakta · {}", "Away · {}", ago(dv.last_seen))
            })
            .into(),
        );
        g.set_sure(sure);
        let m = snap.merge.clone();
        g.set_merge(m.is_some());
        g.set_merge_name(m.map(|m| m.old_name).unwrap_or_default().into());
        let items: Vec<PhItem> = snap
            .items
            .iter()
            .filter(|i| i.dev == dv.id)
            .map(|i| {
                let (file, title, size) = match &i.kind {
                    ItemKind::File { name, size, .. } => (true, name.clone(), format!(" · {}", fmt_bytes(*size))),
                    ItemKind::Text(t) => (false, t.replace(['\r', '\n'], " "), String::new()),
                };
                let meta = format!("{}{size} · {}", if i.incoming { say!("Telefondan", "From the phone") } else { say!("Telefona", "To the phone") }, ago(i.at));
                PhItem { id: i.id.as_str().into(), incoming: i.incoming, file, title: title.into(), meta: meta.into() }
            })
            .collect();
        // same rows: leave the model alone (a repaint must not reset the list's scroll)
        let cur = g.get_items();
        if cur.row_count() != items.len() || items.iter().enumerate().any(|(n, it)| cur.row_data(n).as_ref() != Some(it)) {
            g.set_items(ModelRc::new(VecModel::from(items)));
        }
        g.set_mode(2);
        // "Uzakta · N dk önce" moves on while the page is open
        if dv.online {
            self.ph_timer.stop();
        } else if !self.ph_timer.running() {
            self.ph_timer.start(slint::TimerMode::Repeated, AGO_REFRESH, || {
                with_ctx(|ctx| {
                    if let Some(ui) = ctx.ui.upgrade()
                        && ctx.ph_shown(&ui)
                    {
                        ctx.phone_paint(&ui);
                    }
                })
            });
        }
    }

    pub(crate) fn on_phone(&self, ev: PhoneEvent) {
        match ev {
            PhoneEvent::Changed => {
                let Some(link) = self.ph_link() else { return };
                let snap = link.snapshot();
                let ids: Vec<String> = snap.devices.iter().map(|d| d.id.clone()).collect();
                let fresh = {
                    let mut st = self.ph.borrow_mut();
                    let fresh = st
                        .known
                        .as_ref()
                        .and_then(|k| snap.devices.iter().find(|d| !k.contains(&d.id)))
                        .map(|d| (d.id.clone(), d.name.clone()));
                    st.known = Some(ids);
                    if let Some((id, _)) = &fresh {
                        st.sel = id.clone();
                        st.qr_view = false;
                    }
                    if st.snap.is_some() {
                        st.snap = Some(snap);
                    }
                    fresh
                };
                let Some(ui) = self.ui.upgrade() else { return };
                if !self.ph_shown(&ui) {
                    return;
                }
                if let Some((_, name)) = fresh {
                    ui.global::<PhoneLink>().set_editing(false);
                    self.toast(&sayf!("{name} bağlandı", "{name} connected"));
                }
                self.phone_paint(&ui);
            }
            PhoneEvent::Incoming { from, file, text, name, size } => {
                if let Some(ui) = self.ui.upgrade()
                    && self.ph_shown(&ui)
                {
                    return;
                }
                let body = if file { sayf!("{name} alındı · {}", "{name} received · {}", fmt_bytes(size)) } else { text };
                let t = Toast {
                    app: if from.is_empty() { say!("Telefon", "Phone").into() } else { from },
                    aid: String::new(),
                    title: (if file { say!("Dosya alındı", "File received") } else { say!("Yeni mesaj", "New message") }).into(),
                    body,
                };
                self.notify(t, None, "phone");
            }
            PhoneEvent::ShareHit(n) => self.share_hit(n),
        }
    }

    /// The selected phone's id and name.
    fn ph_dev(&self) -> Option<(String, String)> {
        let st = self.ph.borrow();
        let snap = st.snap.as_ref()?;
        let d = snap.devices.iter().find(|d| d.id == st.sel).or(snap.devices.first())?;
        Some((d.id.clone(), d.name.clone()))
    }

    fn ph_connect(&self) {
        let Some(link) = self.ph_link() else {
            self.toast(say!("Telefon bağlantısı başlatılamadı", "The phone link could not start"));
            return;
        };
        if let Err(e) = link.start() {
            self.toast(&e);
            return;
        }
        let snap = link.snapshot();
        {
            let mut st = self.ph.borrow_mut();
            st.qr_view = true;
            st.snap = Some(snap);
        }
        if let Some(ui) = self.ui.upgrade() {
            self.phone_paint(&ui);
        }
    }

    fn ph_set_view(&self, qr: bool) {
        self.ph.borrow_mut().qr_view = qr;
        if let Some(ui) = self.ui.upgrade() {
            self.phone_paint(&ui);
        }
    }

    fn ph_cancel(&self) {
        let paired = self.ph.borrow().snap.as_ref().is_some_and(|s| s.paired());
        if paired {
            self.ph_set_view(false);
        } else if let Some(l) = self.ph_link() {
            l.stop();
        }
    }

    fn ph_copy_link(&self) {
        let url = self.ph.borrow().snap.as_ref().map(|s| s.url.clone()).unwrap_or_default();
        if url.is_empty() {
            return;
        }
        self.own_clip_text(&url);
        self.toast(say!("Bağlantı kopyalandı", "Link copied"));
    }

    fn ph_pick_dev(&self, id: &str) {
        {
            let mut st = self.ph.borrow_mut();
            st.sel = id.to_string();
            st.sure = false;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<PhoneLink>().set_editing(false);
            self.phone_paint(&ui);
        }
    }

    fn ph_merge(&self, yes: bool) {
        let Some(link) = self.ph_link() else { return };
        if yes {
            let nu = self.ph.borrow().snap.as_ref().and_then(|s| s.merge.as_ref().map(|m| m.nu.clone()));
            if let Some(nu) = nu {
                self.ph.borrow_mut().sel = nu;
            }
            self.toast(say!("Geçmiş taşındı", "History moved"));
        }
        link.resolve_merge(yes);
    }

    fn ph_send(&self, text: &str) {
        let (Some(link), Some((id, name))) = (self.ph_link(), self.ph_dev()) else { return };
        if link.send_text(text, &id) {
            if let Some(ui) = self.ui.upgrade() {
                let g = ui.global::<PhoneLink>();
                g.set_sent(g.get_sent() + 1);
            }
            self.toast(&sayf!("{name} cihazına gönderildi", "Sent to {name}"));
        }
    }

    fn ph_send_clip(&self) {
        let (Some(link), Some((id, _))) = (self.ph_link(), self.ph_dev()) else { return };
        let t = adacik_win::clipboard_text(self.hwnd.get()).unwrap_or_default();
        if !t.trim().is_empty() && link.send_text(&t, &id) {
            self.toast(say!("Pano telefona gönderildi", "Clipboard sent to the phone"));
        } else {
            self.toast(say!("Panoda metin yok", "No text on the clipboard"));
        }
    }

    /// `phone:browse` + `phSent`: the panel stays open behind the dialog.
    fn ph_pick_files(&self) {
        let Some((id, _)) = self.ph_dev() else { return };
        if self.choosing.get() {
            return;
        }
        self.choosing.set(true);
        let started = adacik_win::browse_files(self.hwnd.get(), move |paths| {
            // Err only when the event loop is gone.
            let _ = slint::invoke_from_event_loop(move || {
                with_ctx(|ctx| {
                    ctx.choosing.set(false);
                    if !paths.is_empty() {
                        ctx.ph_send_files(&paths, &id);
                    }
                    ctx.keep_open();
                })
            });
        });
        if !started {
            self.choosing.set(false);
        }
    }

    fn ph_send_files(&self, paths: &[String], id: &str) {
        let Some(link) = self.ph_link() else { return };
        if let Some(t) = model::sent_toast(link.send_files(paths, id)) {
            self.toast(&t);
        }
    }

    /// Files dropped on the page go to the phone it shows (connected view only).
    pub(crate) fn phone_drop(&self, ui: &Island, paths: &[String]) {
        ui.global::<PhoneLink>().set_over(false);
        if ui.global::<PhoneLink>().get_mode() != 2 {
            return;
        }
        if let Some((id, _)) = self.ph_dev() {
            self.ph_send_files(paths, &id);
        }
    }

    fn ph_rename(&self, name: &str) {
        let (Some(link), Some((id, cur))) = (self.ph_link(), self.ph_dev()) else { return };
        let v = name.trim();
        if v != cur
            && let Some(n) = link.rename(&id, v)
        {
            self.toast(&sayf!("Adı “{n}” oldu", "Renamed to “{n}”"));
        }
    }

    fn ph_unpair(&self) {
        let (Some(link), Some((id, name))) = (self.ph_link(), self.ph_dev()) else { return };
        let sure = std::mem::replace(&mut self.ph.borrow_mut().sure, true);
        if sure {
            {
                let mut st = self.ph.borrow_mut();
                st.sure = false;
                st.sel.clear();
            }
            link.remove_device(&id);
            self.toast(&sayf!("{name} kaldırıldı", "{name} removed"));
        } else if let Some(ui) = self.ui.upgrade() {
            ui.global::<PhoneLink>().set_sure(true);
        }
    }

    fn ph_path(&self, id: &str) -> Option<String> {
        self.ph_link()?.path_of(id)
    }

    fn ph_copy(&self, id: &str) {
        let text = self.ph.borrow().snap.as_ref().and_then(|s| {
            s.items.iter().find(|i| i.id == id).and_then(|i| match &i.kind {
                ItemKind::Text(t) => Some(t.clone()),
                ItemKind::File { .. } => None,
            })
        });
        if let Some(t) = text {
            self.own_clip_text(&t);
            self.toast(say!("Kopyalandı", "Copied"));
        }
    }

    fn ph_open_dir(&self) {
        let Some(link) = self.ph_link() else { return };
        let dir = link.dir().to_path_buf();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("adacik: phone folder not created ({})", e.kind());
            return;
        }
        adacik_win::launch(&dir.to_string_lossy());
    }

    /// main.js `shot:phone` + app.js `shotAct('phone')`: the screenshot goes to the phone seen
    /// most recently. `Err(true)`: no phone; `Err(false)`: the file is gone.
    pub(crate) fn phone_shot(&self, path: &str) -> Result<(String, bool), bool> {
        match self.ph_link() {
            Some(l) => l.send_to_best(path),
            None => Err(true),
        }
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<PhoneLink>();
    let c = ctx.clone();
    g.on_connect(move || c.ph_connect());
    let c = ctx.clone();
    g.on_cancel(move || c.ph_cancel());
    let c = ctx.clone();
    g.on_copy_link(move || c.ph_copy_link());
    let c = ctx.clone();
    g.on_pick_dev(move |id: SharedString| c.ph_pick_dev(&id));
    let c = ctx.clone();
    g.on_merge_answer(move |yes| c.ph_merge(yes));
    let c = ctx.clone();
    g.on_send(move |t: SharedString| c.ph_send(&t));
    let c = ctx.clone();
    g.on_pick_files(move || c.ph_pick_files());
    let c = ctx.clone();
    g.on_send_clip(move || c.ph_send_clip());
    let c = ctx.clone();
    g.on_rename(move |t: SharedString| c.ph_rename(&t));
    let c = ctx.clone();
    g.on_show_qr(move || c.ph_set_view(true));
    let c = ctx.clone();
    g.on_unpair(move || c.ph_unpair());
    let c = ctx.clone();
    g.on_open(move |id: SharedString| {
        if let Some(p) = c.ph_path(&id) {
            adacik_win::launch(&p);
        }
    });
    let c = ctx.clone();
    g.on_reveal(move |id: SharedString| {
        if let Some(p) = c.ph_path(&id) {
            adacik_win::reveal(&p);
        }
    });
    let c = ctx.clone();
    g.on_remove(move |id: SharedString| {
        if let Some(l) = c.ph_link() {
            l.remove(&id);
        }
    });
    let c = ctx.clone();
    g.on_copy(move |id: SharedString| c.ph_copy(&id));
    let c = ctx.clone();
    g.on_open_dir(move || c.ph_open_dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_labels() {
        let n = now_ms();
        assert_eq!(ago(0), "");
        assert_eq!(ago(n - 5_000), "az önce");
        assert_eq!(ago(n - 5 * 60_000), "5 dk önce");
        assert_eq!(ago(n - 3 * 3_600_000), "3 sa önce");
        assert!(ago(n - 3 * 86_400_000).contains(' '));
    }
}
