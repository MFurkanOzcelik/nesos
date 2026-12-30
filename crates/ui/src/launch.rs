//! Quick launch page (app.js `vLaunch`): shortcuts to programs, folders, links and settings.
//!
//! The list is the `launch` key of the state file (`null` until the user changes the defaults).
//! Icons are asked from the shell when the page opens and dropped when it closes; web links show
//! their site's favicon, fetched once per site and kept in the state file (`launchIcons`, read
//! from disk only while the page asks). In edit mode a tile's name can be changed (`name` of the
//! stored item, the field Electron 1.3.0 reads too).

use std::collections::HashMap;
use std::rc::Rc;

use adacik_core::event::{EventSender, Patch, Pixels};
use adacik_core::launch::{self, Item};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, Launch, LaunchItem, with_ctx};
use adacik_core::say;

/// Logical size the tile draws its icon at; icons are made at this times the scale factor.
const ICON_LOGICAL: f32 = 36.0;

/// app.js `ic(name)` paths for the glyphs a shortcut may carry (`down` for Downloads).
fn glyph_path(name: &str) -> &'static str {
    match name {
        "down" => "M12 4v12M6 11l6 6 6-6M5 20h14",
        "folder" => "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
        _ => "",
    }
}

pub(crate) struct LaunchState {
    /// `None`: the defaults (nothing stored yet).
    list: Option<Vec<Item>>,
    tx: EventSender,
    /// Icons by source while the page is open; `None` = asked, none (yet).
    icons: HashMap<String, Option<slint::Image>>,
    /// The tiles' model while the page is open: rows are updated in place, so a late icon does
    /// not rebuild the tiles (which would replay their fade-in and end a rename being typed).
    model: Option<Rc<VecModel<LaunchItem>>>,
    /// An icon worker is running (one at a time: a favicon fetch can take seconds, and a page
    /// reopened meanwhile must not fetch the same site again).
    busy: bool,
    editing: bool,
    /// The folder dialog is up.
    browsing: bool,
}

impl LaunchState {
    pub(crate) fn new(list: Option<Vec<Item>>, tx: EventSender) -> LaunchState {
        LaunchState { list, tx, icons: HashMap::new(), model: None, busy: false, editing: false, browsing: false }
    }

    fn items(&self) -> Vec<Item> {
        let mut list = self.list.clone().unwrap_or_else(launch::defaults);
        // (the language may have changed since they were read)
        launch::localize(&mut list);
        list
    }
}

/// Where a shortcut's icon comes from (`it.icon || it.target`).
fn source(it: &Item) -> &str {
    it.icon.as_deref().unwrap_or(&it.target)
}

fn image(p: &Pixels) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h))
}

impl Ctx {
    pub(crate) fn launch_page_h(&self) -> f64 {
        launch::page_height(self.ql.borrow().items().len())
    }

    fn launch_save(&self, list: Vec<Item>) {
        self.save(Patch::Set { key: "launch".into(), value: launch::to_value(&list) });
        self.ql.borrow_mut().list = Some(list);
    }

    /// `draw()`: the tiles and the page's height for them.
    fn launch_draw(&self, ui: &Island) {
        let (rows, ask) = {
            let st = self.ql.borrow();
            let mut ask = Vec::new();
            let rows: Vec<LaunchItem> = st
                .items()
                .iter()
                .map(|it| {
                    let glyph = it.glyph.as_deref().map(glyph_path).unwrap_or("");
                    let icon = if glyph.is_empty() {
                        match st.icons.get(source(it)) {
                            Some(i) => i.clone(),
                            None => {
                                if !ask.iter().any(|s| s == source(it)) {
                                    ask.push(source(it).to_string());
                                }
                                None
                            }
                        }
                    } else {
                        None
                    };
                    LaunchItem {
                        name: it.name.as_str().into(),
                        target: it.target.as_str().into(),
                        web: launch::is_web(&it.target),
                        glyph: glyph.into(),
                        has_icon: icon.is_some(),
                        icon: icon.unwrap_or_default(),
                    }
                })
                .collect();
            (rows, ask)
        };
        let model = self.ql.borrow().model.clone();
        match model {
            Some(m) if m.row_count() == rows.len() => {
                for (i, r) in rows.into_iter().enumerate() {
                    if m.row_data(i).as_ref() != Some(&r) {
                        m.set_row_data(i, r);
                    }
                }
            }
            _ => {
                let m = Rc::new(VecModel::from(rows));
                ui.global::<Launch>().set_items(ModelRc::from(m.clone()));
                self.ql.borrow_mut().model = Some(m);
            }
        }
        if !ask.is_empty() && !self.ql.borrow().busy {
            let mut st = self.ql.borrow_mut();
            // Asked once per page visit: sources that turn out to have no icon keep the glyph.
            for s in &ask {
                st.icons.insert(s.clone(), None);
            }
            st.busy = true;
            let px = (ICON_LOGICAL * ui.window().scale_factor()).round() as u32;
            adacik_win::launch_icons(
                st.tx.clone(),
                ask,
                px,
                adacik_core::settings::state_path(),
                adacik_net::favicon::fetch,
            );
        }
        if self.open.get() && ui.get_view() == "launch" {
            self.apply_view_size(ui);
        }
    }

    pub(crate) fn on_launch_icons(
        &self,
        icons: Vec<(String, Pixels)>,
        names: Vec<(String, String)>,
        favicons: Vec<(String, String)>,
        done: bool,
    ) {
        if done {
            self.ql.borrow_mut().busy = false;
        }
        // Fetched once per site: kept even when the page has closed meanwhile.
        for (origin, b64) in favicons {
            self.save(Patch::MapInsert { map: "launchIcons".into(), key: origin, value: b64.into() });
        }
        // A Start menu app gets the name the Start menu shows, unless the user named it.
        if !names.is_empty() {
            let mut items = self.ql.borrow().items();
            let mut changed = false;
            for it in &mut items {
                if let Some((_, n)) = names.iter().find(|(s, _)| *s == it.target)
                    && *n != it.name
                    && launch::is_auto_name(&it.name, &it.target)
                {
                    it.name = n.clone();
                    changed = true;
                }
            }
            if changed {
                self.launch_save(items);
            }
        }
        let Some(ui) = self.ui.upgrade() else { return };
        if !(self.open.get() && ui.get_mounted() && ui.get_view() == "launch") {
            return;
        }
        {
            let mut st = self.ql.borrow_mut();
            for (src, p) in &icons {
                st.icons.insert(src.clone(), Some(image(p)));
            }
        }
        self.launch_draw(&ui);
    }

    pub(crate) fn launch_enter(&self, ui: &Island) {
        self.ql.borrow_mut().editing = false;
        let g = ui.global::<Launch>();
        g.set_editing(false);
        g.set_renaming(-1);
        self.launch_draw(ui);
    }

    pub(crate) fn launch_leave(&self, ui: &Island) {
        // A rename being typed is kept, as if the field had lost focus.
        self.launch_commit_rename(ui);
        {
            let mut st = self.ql.borrow_mut();
            st.icons = HashMap::new();
            st.model = None;
            st.editing = false;
        }
        let g = ui.global::<Launch>();
        g.set_items(ModelRc::default());
        g.set_editing(false);
    }

    /// A click on a shortcut (not while editing): open it and close the panel.
    fn launch_run(self: &Rc<Self>, i: i32) {
        let target = {
            let st = self.ql.borrow();
            if st.editing {
                return;
            }
            let items = st.items();
            let Some(it) = usize::try_from(i).ok().and_then(|i| items.get(i).cloned()) else { return };
            it.target
        };
        adacik_win::launch(&target);
        Ctx::bump(&self.hover_gen);
        self.close_panel();
    }

    fn launch_remove(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        // Clicking a tile's "x" does not take the focus from a name being typed on another.
        self.launch_commit_rename(&ui);
        let mut items = self.ql.borrow().items();
        let Some(i) = usize::try_from(i).ok().filter(|&i| i < items.len()) else { return };
        items.remove(i);
        self.launch_save(items);
        self.launch_draw(&ui);
    }

    /// Edit mode: a new name for shortcut `i`; an empty one brings back the automatic name.
    fn launch_rename(&self, i: i32, name: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.launch_set_name(i, name) {
            self.launch_draw(&ui);
        }
    }

    /// Stores a new name for shortcut `i`; true when it changed.
    fn launch_set_name(&self, i: i32, name: &str) -> bool {
        let mut items = self.ql.borrow().items();
        let Some(it) = usize::try_from(i).ok().and_then(|i| items.get_mut(i)) else { return false };
        let name = launch::renamed(name, &it.target);
        if name == it.name {
            return false;
        }
        it.name = name;
        self.launch_save(items);
        true
    }

    /// Ends a rename the tile could not end itself (edit mode switched off, a tile removed, page
    /// left): keeps the typed name like a blur would. The caller redraws.
    fn launch_commit_rename(&self, ui: &Island) {
        let g = ui.global::<Launch>();
        let i = g.get_renaming();
        if i < 0 {
            return;
        }
        g.set_renaming(-1);
        self.launch_set_name(i, &g.get_draft());
    }

    /// `add(t)`: a new shortcut, unless it is there already ("Zaten ekli").
    fn launch_add(&self, t: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        // The field empties whatever happens (`qin.value = ''` after every add).
        let g = ui.global::<Launch>();
        g.set_cleared(g.get_cleared().wrapping_add(1));
        let Some(t) = launch::normalize(t) else { return };
        let mut items = self.ql.borrow().items();
        if items.iter().any(|x| x.target == t) {
            self.toast(say!("Zaten ekli", "Already there"));
            return;
        }
        items.push(Item { name: launch::name_for(&t), target: t, glyph: None, icon: None });
        self.launch_save(items);
        self.launch_draw(&ui);
    }

    /// "Gözat": the folder picker; the chosen one is added.
    fn launch_browse(&self) {
        if self.ql.borrow().browsing {
            return;
        }
        self.ql.borrow_mut().browsing = true;
        // The panel stays open behind the dialog (like the colour dialog).
        self.choosing.set(true);
        let started = adacik_win::browse_folder(self.hwnd.get(), |p| {
            // Err only when the event loop is gone; nothing to add to then.
            let _ = slint::invoke_from_event_loop(move || {
                with_ctx(|ctx| {
                    ctx.ql.borrow_mut().browsing = false;
                    ctx.choosing.set(false);
                    if let Some(p) = p {
                        ctx.launch_add(&p);
                    }
                    ctx.keep_open();
                })
            });
        });
        if !started {
            self.ql.borrow_mut().browsing = false;
            self.choosing.set(false);
        }
    }

    fn launch_reset(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Launch>().set_renaming(-1);
        self.launch_save(launch::defaults());
        self.launch_draw(&ui);
        self.toast(say!("Varsayılanlara dönüldü", "Back to the defaults"));
    }

    fn launch_toggle_edit(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let on = {
            let mut st = self.ql.borrow_mut();
            st.editing = !st.editing;
            st.editing
        };
        if !on {
            self.launch_commit_rename(&ui);
            self.launch_draw(&ui);
        }
        ui.global::<Launch>().set_editing(on);
    }
}

/// Connects the `Launch` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Launch>();
    let c = ctx.clone();
    g.on_run(move |i| c.launch_run(i));
    let c = ctx.clone();
    g.on_remove(move |i| c.launch_remove(i));
    let c = ctx.clone();
    g.on_rename(move |i, t: SharedString| c.launch_rename(i, &t));
    let c = ctx.clone();
    g.on_add(move |t: SharedString| c.launch_add(&t));
    let c = ctx.clone();
    g.on_browse(move || c.launch_browse());
    let c = ctx.clone();
    g.on_reset(move || c.launch_reset());
    let c = ctx.clone();
    g.on_toggle_edit(move || c.launch_toggle_edit());
}
