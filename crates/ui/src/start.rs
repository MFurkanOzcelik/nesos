//! Start page (app.js `vStart`): the Start menu's programs with a search field, the most opened
//! ones on top.
//!
//! A PC has a few hundred programs, so only the ones near the visible part of the list exist as
//! elements, and only their icons are read. The list and the icons go when the page closes; how
//! often each program was opened from here stays (`startUsed` in the state file).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adacik_core::event::{EventSender, Patch, Pixels};
use adacik_core::start::{self, App, Cell, Kind, Move, Used};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, PAGE_MAX_H, PAGE_TOP, Start, StartCell, now_ms};

/// Logical sizes the icons are drawn at, and made at (times the scale factor).
const TILE_ICON: f32 = 32.0;
const ROW_ICON: f32 = 24.0;
/// The list's visible height: the page without the search field and the gap under it.
const VIEW_H: i32 = (PAGE_MAX_H - PAGE_TOP) as i32 - 42;
/// The rows kept around the visible part change only when the list has moved this far.
const BLOCK: i32 = 114;

/// An icon: the app's id and whether it is a tile's (bigger) one.
type Key = (String, bool);

pub(crate) struct StartState {
    tx: EventSender,
    used: HashMap<String, Used>,
    /// `None`: not read yet.
    apps: Option<Vec<App>>,
    query: String,
    cells: Vec<Cell>,
    height: i32,
    sel: Option<usize>,
    /// Where the list is scrolled to, in blocks.
    block: i32,
    icons: HashMap<Key, slint::Image>,
    asked: HashSet<Key>,
    /// An icon worker is running; the next one starts when it has answered.
    busy: bool,
    model: Rc<VecModel<StartCell>>,
}

impl StartState {
    pub(crate) fn new(used: HashMap<String, Used>, tx: EventSender) -> StartState {
        StartState {
            tx,
            used,
            apps: None,
            query: String::new(),
            cells: Vec::new(),
            height: 0,
            sel: None,
            block: 0,
            icons: HashMap::new(),
            asked: HashSet::new(),
            busy: false,
            model: Rc::default(),
        }
    }

    pub(crate) fn used(&self) -> &HashMap<String, Used> {
        &self.used
    }

    /// Takes the icon worker's turn; `false` while it is still busy.
    pub(crate) fn icons_begin(&mut self) -> bool {
        !std::mem::replace(&mut self.busy, true)
    }
}

impl Ctx {
    pub(crate) fn start_enter(&self, ui: &Island) {
        let g = ui.global::<Start>();
        {
            let st = self.start.borrow();
            g.set_cells(ModelRc::from(st.model.clone()));
            adacik_win::start_apps(st.tx.clone());
        }
        g.set_loading(true);
        g.set_height(0.0);
    }

    pub(crate) fn start_leave(&self, ui: &Island) {
        {
            let mut st = self.start.borrow_mut();
            // `busy` stays: the worker still answers.
            let (used, busy) = (std::mem::take(&mut st.used), st.busy);
            *st = StartState { busy, ..StartState::new(used, st.tx.clone()) };
        }
        ui.global::<Start>().set_cells(ModelRc::default());
    }

    fn start_shown(&self) -> Option<Island> {
        let ui = self.ui.upgrade()?;
        (self.open.get() && ui.get_mounted() && ui.get_view() == "start").then_some(ui)
    }

    pub(crate) fn on_start_apps(self: &Rc<Self>, apps: Vec<App>) {
        if self.ui.upgrade().is_some_and(|ui| ui.get_view() == crate::command::VIEW) {
            return self.cmd_apps(apps);
        }
        let Some(ui) = self.start_shown() else { return };
        self.start.borrow_mut().apps = Some(apps);
        ui.global::<Start>().set_loading(false);
        self.start_layout(&ui);
    }

    pub(crate) fn on_start_icons(&self, icons: Vec<(String, bool, Pixels)>, done: bool) {
        if done {
            self.start.borrow_mut().busy = false;
        }
        self.cmd_icons(&icons);
        let Some(ui) = self.start_shown() else { return };
        {
            let mut st = self.start.borrow_mut();
            for (id, big, p) in icons {
                let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h);
                st.icons.insert((id, big), slint::Image::from_rgba8(px));
            }
        }
        self.start_draw(&ui);
    }

    /// The query or the list changed: what is on the page, from the top.
    fn start_layout(&self, ui: &Island) {
        {
            let mut st = self.start.borrow_mut();
            let (cells, h) = start::layout(st.apps.as_deref().unwrap_or(&[]), &st.used, &st.query);
            // Enter opens the first result; nothing is chosen before anything is typed.
            st.sel = (!st.query.trim().is_empty() && !cells.is_empty()).then_some(0);
            st.cells = cells;
            st.height = h;
            st.block = 0;
        }
        let g = ui.global::<Start>();
        g.set_height(self.start.borrow().height as f32);
        self.start_scroll_to(ui, 0);
        self.start_draw(ui);
    }

    fn start_scroll_to(&self, ui: &Island, y: i32) {
        let g = ui.global::<Start>();
        g.set_to_y(y as f32);
        g.set_to(g.get_to().wrapping_add(1));
    }

    /// The elements near the visible part, and a request for the icons they miss.
    fn start_draw(&self, ui: &Island) {
        let mut st = self.start.borrow_mut();
        let st = &mut *st;
        let Some(apps) = &st.apps else { return };
        let (from, to) = ((st.block - 1) * BLOCK, (st.block + 2) * BLOCK + VIEW_H);
        let mut ask: Vec<Key> = Vec::new();
        let mut rows = Vec::new();
        for (i, c) in st.cells.iter().enumerate().filter(|(_, c)| c.y + c.h > from && c.y < to) {
            let mut row = StartCell { i: i as i32, col: c.col as i32, y: c.y as f32, h: c.h as f32, ..Default::default() };
            match c.kind {
                Kind::Label(t) => row.text = t.into(),
                Kind::Tile(a) | Kind::Row(a) => {
                    let big = matches!(c.kind, Kind::Tile(_));
                    row.kind = if big { 1 } else { 2 };
                    row.text = apps[a].name.as_str().into();
                    let key = (apps[a].id.clone(), big);
                    if let Some(icon) = st.icons.get(&key) {
                        row.icon = icon.clone();
                        row.has_icon = true;
                    } else if !st.asked.contains(&key) {
                        ask.push(key);
                    }
                }
            }
            rows.push(row);
        }
        // In place, so a moving list and late icons do not rebuild the elements.
        for (n, r) in rows.iter().enumerate() {
            match st.model.row_data(n) {
                None => st.model.push(r.clone()),
                Some(old) if old != *r => st.model.set_row_data(n, r.clone()),
                Some(_) => {}
            }
        }
        while st.model.row_count() > rows.len() {
            st.model.remove(st.model.row_count() - 1);
        }
        ui.global::<Start>().set_sel(st.sel.map_or(-1, |s| s as i32));
        if !ask.is_empty() && !st.busy {
            st.busy = true;
            // Asked once per visit: a program without an icon keeps the placeholder.
            st.asked.extend(ask.iter().cloned());
            let s = ui.window().scale_factor();
            adacik_win::start_icons(st.tx.clone(), ask, (TILE_ICON * s).round() as u32, (ROW_ICON * s).round() as u32);
        }
    }

    fn start_scrolled(&self, y: f32) {
        let Some(ui) = self.start_shown() else { return };
        let block = (y as i32).max(0) / BLOCK;
        if self.start.borrow().block != block {
            self.start.borrow_mut().block = block;
            self.start_draw(&ui);
        }
    }

    fn start_search(&self, q: &str) {
        let Some(ui) = self.start_shown() else { return };
        self.start.borrow_mut().query = q.to_string();
        self.start_layout(&ui);
    }

    /// An arrow key; `y`: where the list is scrolled to now.
    fn start_step(&self, m: Move, y: f32) {
        let Some(ui) = self.start_shown() else { return };
        let (c, first, end) = {
            let mut st = self.start.borrow_mut();
            let Some(s) = start::step(&st.cells, st.sel, m) else { return };
            st.sel = Some(s);
            let first = st.cells.iter().position(|c| c.app().is_some()) == Some(s) || st.cells[s].y <= 24;
            (st.cells[s], first, (st.height - VIEW_H).max(0))
        };
        ui.global::<Start>().set_sel(self.start.borrow().sel.map_or(-1, |s| s as i32));
        let y = y as i32;
        // The first line comes with the heading above it.
        let to = if first { 0 } else { y.clamp(c.y + c.h - VIEW_H, c.y.max(c.y + c.h - VIEW_H)) };
        if to != y {
            self.start_scroll_to(&ui, to.clamp(0, end));
        }
    }

    /// Opens a program: a click, or Enter for the chosen one (`i` = -1).
    fn start_run(self: &Rc<Self>, i: i32) {
        let id = {
            let st = self.start.borrow();
            let i = usize::try_from(i).ok().or(st.sel);
            let app = i.and_then(|i| st.cells.get(i)).and_then(Cell::app);
            let Some(a) = app.and_then(|a| st.apps.as_ref()?.get(a)) else { return };
            a.id.clone()
        };
        self.start_app(&id);
    }

    /// Opens a program by its id and counts it.
    pub(crate) fn start_app(self: &Rc<Self>, id: &str) {
        let u = {
            let mut st = self.start.borrow_mut();
            let u = st.used.entry(id.into()).or_insert(Used { n: 0, at: 0 });
            *u = Used { n: u.n.saturating_add(1), at: now_ms() };
            *u
        };
        self.save(Patch::MapInsert { map: start::USED_KEY.into(), key: id.into(), value: start::used_value(u) });
        self.start_open(&format!("shell:AppsFolder\\{id}"));
    }

    /// A program or one of the header's folders; the panel closes.
    pub(crate) fn start_open(self: &Rc<Self>, target: &str) {
        adacik_win::launch(target);
        Ctx::bump(&self.hover_gen);
        self.close_panel();
    }
}

/// Connects the `Start` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Start>();
    let c = ctx.clone();
    g.on_search(move |q: SharedString| c.start_search(&q));
    let c = ctx.clone();
    g.on_scrolled(move |y| c.start_scrolled(y));
    let c = ctx.clone();
    g.on_step(move |d, y| {
        c.start_step([Move::Up, Move::Down, Move::Left, Move::Right][d.clamp(0, 3) as usize], y)
    });
    let c = ctx.clone();
    g.on_run(move |i| c.start_run(i));
    let c = ctx.clone();
    g.on_folder(move |f: SharedString| c.start_open(&f));
}
