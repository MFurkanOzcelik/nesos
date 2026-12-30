//! "Ses" page: the master volume and one bar per program (not in Electron; the user chose look
//! "C", bars that fill). The sessions are watched only while the page is open.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adacik_core::event::{EventSender, Pixels};
use adacik_core::mixer::{App, SYSTEM};
use adacik_win::Mixer;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{Ctx, Island, MixRow, PAGE_MAX_H, PAGE_TOP, Sound};

/// Logical size of a program's icon.
const ICON: f32 = 22.0;
/// The master bar, and one line of two programs, each with the gap under it.
const LINE: f64 = 50.0;

pub(crate) struct MixerState {
    tx: EventSender,
    watch: Option<Mixer>,
    list: Vec<App>,
    /// A bar is being dragged: lists that arrive meanwhile wait, or the bars could change places
    /// under the finger.
    held: bool,
    late: Option<Vec<App>>,
    icons: HashMap<String, slint::Image>,
    asked: HashSet<String>,
    /// Lines of the last visit, for the page's height until the list is here.
    lines: usize,
    model: Rc<VecModel<MixRow>>,
}

impl MixerState {
    pub(crate) fn new(tx: EventSender) -> MixerState {
        MixerState {
            tx,
            watch: None,
            list: Vec::new(),
            held: false,
            late: None,
            icons: HashMap::new(),
            asked: HashSet::new(),
            lines: 2,
            model: Rc::default(),
        }
    }
}

impl Ctx {
    pub(crate) fn mixer_page_h(&self) -> f64 {
        (PAGE_TOP + LINE * (1 + self.mixer.borrow().lines) as f64).min(PAGE_MAX_H)
    }

    pub(crate) fn mixer_enter(&self, ui: &Island) {
        let mut st = self.mixer.borrow_mut();
        let g = ui.global::<Sound>();
        g.set_rows(ModelRc::from(st.model.clone()));
        g.set_loading(true);
        st.watch = Mixer::start(st.tx.clone());
    }

    pub(crate) fn mixer_leave(&self, ui: &Island) {
        let mut st = self.mixer.borrow_mut();
        if st.watch.is_some() {
            *st = MixerState { lines: st.lines, ..MixerState::new(st.tx.clone()) };
            ui.global::<Sound>().set_rows(ModelRc::default());
        }
    }

    pub(crate) fn on_mixer(&self, list: Vec<App>) {
        {
            let mut st = self.mixer.borrow_mut();
            if st.watch.is_none() {
                return;
            }
            if st.held {
                st.late = Some(list);
                return;
            }
            st.list = list;
        }
        self.mixer_draw();
    }

    fn mixer_draw(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let grew = {
            let mut st = self.mixer.borrow_mut();
            let st = &mut *st;
            let mut ask = Vec::new();
            for (n, a) in st.list.iter().enumerate() {
                let icon = st.icons.get(&a.key);
                if icon.is_none() && a.key != SYSTEM && st.asked.insert(a.key.clone()) {
                    ask.push(a.key.clone());
                }
                let row = MixRow {
                    name: a.name.as_str().into(),
                    level: a.level as i32,
                    muted: a.muted,
                    has_icon: icon.is_some(),
                    icon: icon.cloned().unwrap_or_default(),
                    system: a.key == SYSTEM,
                };
                // In place: the bar being used stays the same element.
                match st.model.row_data(n) {
                    None => st.model.push(row),
                    Some(old) if old != row => st.model.set_row_data(n, row),
                    Some(_) => {}
                }
            }
            while st.model.row_count() > st.list.len() {
                st.model.remove(st.model.row_count() - 1);
            }
            if !ask.is_empty() {
                let px = (ICON * ui.window().scale_factor()).round() as u32;
                adacik_win::mixer_icons(st.tx.clone(), ask, px);
            }
            let lines = st.list.len().div_ceil(2).max(1);
            std::mem::replace(&mut st.lines, lines) != lines
        };
        ui.global::<Sound>().set_loading(false);
        if grew && self.open.get() && ui.get_view() == "mixer" {
            self.apply_view_size(&ui);
        }
    }

    pub(crate) fn on_mixer_icons(&self, icons: Vec<(String, Pixels)>) {
        if self.mixer.borrow().watch.is_none() {
            return;
        }
        self.mixer.borrow_mut().icons.extend(icons.into_iter().map(|(k, p)| (k, crate::rgba_image(crate::glow::Pixels { w: p.w, h: p.h, rgba: p.rgba }))));
        self.mixer_draw();
    }

    /// A program's bar moved (`done`: let go).
    fn mixer_set(&self, i: i32, level: i32, done: bool) {
        {
            let mut st = self.mixer.borrow_mut();
            let st = &mut *st;
            let Some(a) = usize::try_from(i).ok().and_then(|i| st.list.get_mut(i)) else { return };
            (a.level, a.muted) = (level.clamp(0, 100) as u8, false);
            if let Some(m) = &st.watch {
                m.set(&a.key, a.level);
            }
            st.held = !done;
            if done && let Some(mut l) = st.late.take() {
                // It was read before this last change.
                if let Some(b) = l.iter_mut().find(|b| b.key == a.key) {
                    (b.level, b.muted) = (a.level, a.muted);
                }
                st.list = l;
            }
        }
        self.mixer_draw();
    }

    fn mixer_flip(&self, i: i32) {
        {
            let mut st = self.mixer.borrow_mut();
            let st = &mut *st;
            let Some(a) = usize::try_from(i).ok().and_then(|i| st.list.get_mut(i)) else { return };
            a.muted = !a.muted;
            if let Some(m) = &st.watch {
                m.mute(&a.key, a.muted);
            }
        }
        self.mixer_draw();
    }
}

/// Connects the `Sound` global's callbacks (the master bar uses `Media`'s).
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Sound>();
    let c = ctx.clone();
    g.on_set(move |i, v, done| c.mixer_set(i, v, done));
    let c = ctx.clone();
    g.on_flip(move |i| c.mixer_flip(i));
}
