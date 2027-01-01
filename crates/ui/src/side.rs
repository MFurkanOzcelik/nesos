//! The small islands beside the shell: the timer's bubble next to it, then Claude's
//! (`crate::claude`), each with a panel that drops out of it, and last the one with what the user
//! chose to see while the island rests (date, weather, own words). They are drawn in the island's window
//! (`SideBubble`, `SidePanel` in the markup), each with its own pane of glass; here is where they end
//! up, for the window's size and region.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adacik_core::closed::{self, OPEN_TOP};
use adacik_core::say;
use slint::ComponentHandle;

use crate::cal::local_day;
use crate::{CLOSE_DELAY, Claude, Ctx, Island, OPEN_BELOW, OPEN_SIDE, Rect, Rest, Tmr, now_ms, with_ctx};

/// Between shell, bubble and panel; like Smooth's islands.
const GAP: f64 = 8.0;

/// x, y, width, height (logical, window coordinates).
type Place = (f64, f64, f64, f64);

/// The timer's bubble as the cursor uses it.
#[derive(Default)]
pub(crate) struct Side {
    over: Cell<bool>,
    leave: RefCell<slint::Timer>,
    /// The weather's refresh while the resting island's bubble shows it.
    pub(crate) wx_timer: slint::Timer,
    /// What its icon was drawn for: weather code, by day, dark theme.
    pub(crate) sky: Cell<Option<(Option<i64>, bool, bool)>>,
}

impl Ctx {
    /// A bubble came, went or changed its size.
    pub(crate) fn side_fit(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tmr>();
        if !ui.get_tbub_on() && g.get_card() {
            g.set_card(false);
        }
        self.fit_window(&ui);
        self.update_region();
        // The time on the bubble ticks only while it can be seen.
        self.tm_schedule();
    }

    pub(crate) fn timer_card(&self, open: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tmr>();
        if g.get_card() == open {
            return;
        }
        if open {
            // The panels would lie over each other.
            self.claude_away();
        }
        g.set_card(open);
        self.side_fit();
    }

    /// The cursor came onto the timer's bubble or its card, or left them.
    pub(crate) fn timer_over(&self, over: bool) {
        if self.side.over.replace(over) == over {
            return;
        }
        let leave = self.side.leave.borrow();
        if over {
            leave.stop();
        } else if self.ui.upgrade().is_some_and(|ui| ui.global::<Tmr>().get_card()) {
            leave.start(slint::TimerMode::SingleShot, CLOSE_DELAY, || with_ctx(|ctx| ctx.timer_card(false)));
        }
    }

    // ---------- beside the resting island ----------

    /// What the bubble shows and whether it is there, whenever the closed island changed.
    pub(crate) fn rest_sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let seen = self.screen_active.get() && !self.fs_hidden.get();
        let (on, weather) = {
            let s = self.settings.borrow();
            let on = !self.open.get() && closed::resting(&self.closed.borrow(), &s);
            ui.global::<Rest>().set_words(s.rest_text.as_str().into());
            (on, s.rest_weather)
        };
        self.rest_date();
        self.rest_weather(on && weather && seen);
        ui.global::<Rest>().set_on(on);
    }

    /// The date: with the clock's ticks, so it turns at midnight.
    pub(crate) fn rest_date(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let date = if self.settings.borrow().rest_date {
            let t = adacik_win::local_time();
            closed::date_text("full", t.day, t.month, t.weekday)
        } else {
            String::new()
        };
        ui.global::<Rest>().set_date(date.into());
    }

    /// Typed in the settings. The bubble is away while the panel is open and takes them as it comes back.
    pub(crate) fn rest_words(&self, typed: &str) {
        self.settings.borrow_mut().rest_text = closed::rest_words(typed);
        self.wx_save_settings();
    }

    /// A click on the bubble: 1 the date, 2 the weather, 0 the user's words.
    fn rest_tap(self: &Rc<Self>, part: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        // The cursor is here already: the panel closes when it leaves, like one opened from the pill.
        Ctx::bump(&self.hover_gen);
        self.hovering.set(true);
        match part {
            1 => self.cal_open_day(&ui, local_day(now_ms()), ""),
            2 => {
                ui.set_view_title(say!("Hava durumu", "Weather").into());
                ui.set_view("weather".into());
            }
            _ => {}
        }
        self.open_panel();
    }

    // ---------- place and size ----------

    /// Where they end up, numbered like the panes of glass from 1: Claude's bubble and panel, the
    /// timer's bubble and card, the resting island's bubble. Mirrors the markup. `None` for what is not there.
    fn side_boxes(&self, ui: &Island) -> [Option<Place>; 5] {
        let shell = self.shell_width(ui);
        let mid = self.shell_center(shell);
        let left = self.edge() == adacik_win::Edge::Right;
        let (h, y) = (ui.get_bub_h() as f64, ui.get_bub_y() as f64);
        // The edge the next bubble stands beside.
        let mut edge = if left { mid - shell / 2.0 } else { mid + shell / 2.0 };
        let mut bubble = |on: bool, w: f32, panel: Option<(f32, f32)>| -> [Option<Place>; 2] {
            if !on {
                return [None; 2];
            }
            let w = w as f64;
            let x = if left { edge - GAP - w } else { edge + GAP };
            edge = if left { x } else { x + w };
            let panel = panel.map(|(pw, ph)| (if left { x + w - pw as f64 } else { x }, y + h + GAP, pw as f64, ph as f64));
            [Some((x, y, w, h)), panel]
        };
        let (t, c) = (ui.global::<Tmr>(), ui.global::<Claude>());
        let [timer, card] = bubble(ui.get_tbub_on(), ui.get_tbub_w(), t.get_card().then(|| (ui.get_tpan_w(), ui.get_tpan_h())));
        let [claude, panel] = bubble(c.get_on(), ui.get_bub_w(), c.get_open().then(|| (ui.get_bpan_w(), ui.get_bpan_h())));
        let rest = if self.edge() == adacik_win::Edge::Center {
            // The other side of the island is its own.
            let w = ui.get_rbub_w() as f64;
            ui.get_rbub_on().then(|| (mid - shell / 2.0 - GAP - w, y, w, h))
        } else {
            bubble(ui.get_rbub_on(), ui.get_rbub_w(), None)[0]
        };
        [claude, panel, timer, card, rest]
    }

    /// Their parts of the window region: a bubble with a little of the way up to the screen's edge, a panel
    /// with the gap to its bubble.
    pub(crate) fn side_rects(&self, ui: &Island) -> [Rect; 5] {
        let s = ui.window().scale_factor() as f64;
        let max = self.win_w.get() + self.win_side.get();
        let px = |v: f64| (v * s).round() as i32;
        let rect = |b: Option<Place>, panel: bool| {
            let Some((x, y, w, h)) = b else { return crate::NO_RECT };
            // The markup keeps a panel inside the window.
            let (x, up) = if panel { (x.min(max - OPEN_SIDE - w).max(OPEN_SIDE), GAP) } else { (x, y.min(OPEN_TOP as f64)) };
            (px(x.max(0.0)), px((y - up).max(0.0)), px((x + w).min(max)), px((y + h).min(self.win_h.get())))
        };
        let [claude, panel, timer, card, rest] = self.side_boxes(ui);
        [rect(claude, false), rect(panel, true), rect(timer, false), rect(card, true), rect(rest, false)]
    }

    /// The closed window's width with the resting island's bubble left of a centred island: it grows
    /// on both sides, or the island would not stay in its middle. Usually the window is wide enough.
    pub(crate) fn rest_win_w(&self, ui: &Island) -> f64 {
        if !ui.get_rbub_on() || self.edge() != adacik_win::Edge::Center {
            return 0.0;
        }
        let w = self.shell_width(ui) + 2.0 * (GAP + ui.get_rbub_w() as f64 + OPEN_SIDE);
        // In steps, like `side_room`.
        (w / 32.0).ceil() * 32.0
    }

    /// Room they need beside and below the window's own: width on the bubbles' side, height.
    pub(crate) fn side_room(&self, ui: &Island, base_w: f64) -> (f64, f64) {
        // Worked out for the coming window width, in which the shell keeps its place.
        let (now_w, now_side) = (self.win_w.replace(base_w), self.win_side.replace(0.0));
        let boxes = self.side_boxes(ui);
        self.win_w.set(now_w);
        self.win_side.set(now_side);
        let (mut side, mut h) = (0.0f64, 0.0f64);
        for (x, y, w, bh) in boxes.into_iter().flatten() {
            side = side.max(if self.edge() == adacik_win::Edge::Right { -x } else { x + w - base_w } + OPEN_SIDE);
            h = h.max(y + bh + OPEN_BELOW);
        }
        // Not past the screen's edge.
        let free = {
            let s = self.scale();
            let w = (base_w * s).round() as i32;
            let (x, _) = adacik_win::top_position(adacik_win::Edge::Center, w);
            let screen = 2 * x + w;
            (if self.edge() == adacik_win::Edge::Center { x } else { screen - w }) as f64 / s
        };
        // In steps: every other width would be a new buffer.
        (((side / 32.0).ceil() * 32.0).clamp(0.0, free.max(0.0)), h)
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let c = ctx.clone();
    ui.on_side_fit(move || c.side_fit());
    let c = ctx.clone();
    ui.on_clock_fit(move |w| c.clock_fit(w));
    let g = ui.global::<Tmr>();
    let c = ctx.clone();
    g.on_tap(move || {
        if let Some(ui) = c.ui.upgrade() {
            c.timer_card(!ui.global::<Tmr>().get_card());
        }
    });
    let c = ctx.clone();
    ui.global::<Rest>().on_tap(move |part| c.rest_tap(part));
}
