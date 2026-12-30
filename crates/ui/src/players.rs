//! The switch between players in the media page's bar (not in Electron; the user chose look "2").
//! It is there only while Windows knows more than one; the media worker does the switching.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adacik_core::event::{EventSender, MediaCommand, Pixels};
use adacik_core::{notif, players};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{Ctx, Island, Media, MediaApp};
use adacik_core::say;

/// Logical px.
const ICON: f32 = 16.0;

pub(crate) struct PlayersState {
    tx: EventSender,
    ids: Vec<String>,
    /// Name and icon by id; kept, they are small and few.
    known: HashMap<String, (String, Option<slint::Image>)>,
    asked: HashSet<String>,
    /// What the icons were made for.
    scale: f32,
}

impl PlayersState {
    pub(crate) fn new(tx: EventSender) -> PlayersState {
        PlayersState { tx, ids: Vec::new(), known: HashMap::new(), asked: HashSet::new(), scale: 0.0 }
    }
}

impl Ctx {
    pub(crate) fn on_media_apps(&self, ids: Vec<String>, sel: usize) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.players.borrow_mut();
            let st = &mut *st;
            let scale = ui.window().scale_factor();
            if st.scale != scale {
                st.scale = scale;
                st.asked.clear();
            }
            st.ids = ids;
            let ask: Vec<String> = st.ids.iter().filter(|id| !st.asked.contains(*id)).cloned().collect();
            if !ask.is_empty() {
                st.asked.extend(ask.iter().cloned());
                adacik_win::media_icons(st.tx.clone(), ask, (ICON * scale).round() as u32);
            }
        }
        self.players_paint(&ui);
        ui.global::<Media>().set_app(sel as i32);
    }

    pub(crate) fn on_media_icons(&self, list: Vec<(String, String, Option<Pixels>)>) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.players.borrow_mut().known.extend(list.into_iter().map(|(id, name, icon)| {
            let icon = icon.map(|p| crate::rgba_image(crate::glow::Pixels { w: p.w, h: p.h, rgba: p.rgba }));
            (id, (name, icon))
        }));
        self.players_paint(&ui);
    }

    fn players_paint(&self, ui: &Island) {
        let st = self.players.borrow();
        let row = |id: &String| {
            let (name, icon) = st.known.get(id).cloned().unwrap_or_else(|| (id.clone(), None));
            MediaApp {
                letter: notif::letter(&name).into(),
                name: name.into(),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
            }
        };
        let rows: Vec<MediaApp> = st.ids.iter().map(row).collect();
        ui.global::<Media>().set_apps(ModelRc::new(VecModel::from(rows)));
    }

    fn players_choose(&self, i: i32) {
        let (Some(ui), Ok(n)) = (self.ui.upgrade(), usize::try_from(i)) else { return };
        let g = ui.global::<Media>();
        if g.get_app() == i {
            return;
        }
        g.set_app(i);
        // It is about the player shown until now.
        self.play_lock.set(None);
        if let Some(c) = &self.media_ctl {
            c.send(MediaCommand::App(n));
        }
    }

    /// A click on the page's cover: to the song where it plays. The panel closes once that is in
    /// front; closing it now would take from the island the right to bring it there.
    fn players_show(&self) {
        let Some(i) = self.media.borrow().clone() else { return };
        if players::is_spotify(&i.app) {
            self.song_page(i.title, i.artist);
        } else {
            adacik_win::show_player(self.players.borrow().tx.clone(), i.app, i.title);
        }
    }

    pub(crate) fn on_player_shown(self: &Rc<Self>, shown: bool) {
        if !shown {
            self.toast(say!("Şarkının çaldığı pencere bulunamadı", "The window playing the song was not found"));
        } else if self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.close_panel();
        }
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let c = ctx.clone();
    ui.global::<Media>().on_choose(move |i| c.players_choose(i));
    let c = ctx.clone();
    ui.global::<Media>().on_show(move || c.players_show());
}
