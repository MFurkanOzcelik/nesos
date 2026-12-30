//! The small islands beside the shell: the timer's bubble next to it, then Claude's
//! (`crate::claude`), each with a panel that drops out of it. They are drawn in the island's window
//! (`SideBubble`, `SidePanel` in the markup), each with its own pane of glass; here is where they end
//! up, for the window's size and region.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::{CLOSE_DELAY, Claude, Ctx, Island, OPEN_BELOW, OPEN_SIDE, Rect, Tmr, with_ctx};

/// Between shell, bubble and panel; like Smooth's islands.
const GAP: f64 = 8.0;

/// x, y, width, height (logical, window coordinates).
type Place = (f64, f64, f64, f64);

/// The timer's bubble as the cursor uses it.
#[derive(Default)]
pub(crate) struct Side {
    over: Cell<bool>,
    leave: RefCell<slint::Timer>,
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

    // ---------- place and size ----------

    /// Where they end up, numbered like the panes of glass from 1: Claude's bubble and panel, the
    /// timer's bubble and card. Mirrors the markup. `None` for what is not there.
    fn side_boxes(&self, ui: &Island) -> [Option<Place>; 4] {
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
        [claude, panel, timer, card]
    }

    /// Their parts of the window region: a bubble with the way up to the screen's edge, a panel
    /// with the gap to its bubble.
    pub(crate) fn side_rects(&self, ui: &Island) -> [Rect; 4] {
        let s = ui.window().scale_factor() as f64;
        let max = self.win_w.get() + self.win_side.get();
        let px = |v: f64| (v * s).round() as i32;
        let rect = |b: Option<Place>, panel: bool| {
            let Some((x, y, w, h)) = b else { return crate::NO_RECT };
            // The markup keeps a panel inside the window.
            let (x, up) = if panel { (x.min(max - OPEN_SIDE - w).max(OPEN_SIDE), GAP) } else { (x, y) };
            (px(x.max(0.0)), px((y - up).max(0.0)), px((x + w).min(max)), px((y + h).min(self.win_h.get())))
        };
        let [claude, panel, timer, card] = self.side_boxes(ui);
        [rect(claude, false), rect(panel, true), rect(timer, false), rect(card, true)]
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
    let g = ui.global::<Tmr>();
    let c = ctx.clone();
    g.on_tap(move || {
        if let Some(ui) = c.ui.upgrade() {
            c.timer_card(!ui.global::<Tmr>().get_card());
        }
    });
}
