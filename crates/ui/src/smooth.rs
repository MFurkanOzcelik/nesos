//! Living next to the Smooth shell (core::smooth): its look on our island, and not showing twice
//! what it already shows.

use std::cell::RefCell;
use std::time::Duration;

use adacik_core::settings::Settings;
use adacik_core::smooth::{Smooth, size_factor};

use crate::{Ctx, apply_appearance, with_ctx};

thread_local! {
    /// Smooth's settings as last read; `None` while it is not installed.
    static SMOOTH: RefCell<Option<Smooth>> = const { RefCell::new(None) };
    static REREAD: slint::Timer = slint::Timer::default();
}

/// How long the folder must be quiet before the file is read again. Smooth writes a temporary file
/// and renames it over the settings, and Windows refuses that rename while anyone has the old file
/// open: reading on the first change made Smooth's own save fail.
const SETTLED: Duration = Duration::from_millis(400);

/// Something both programs would show.
#[derive(Clone, Copy)]
pub(crate) enum Shows {
    Volume,
    Notifs,
    Shots,
}

fn read() -> Option<Smooth> {
    adacik_win::smooth_config().map(|t| Smooth::parse(&t))
}

/// Reads Smooth's settings and follows their changes. Before the first `apply_appearance`.
pub(crate) fn start() {
    SMOOTH.with(|s| *s.borrow_mut() = read());
    adacik_win::watch_smooth(|| {
        // Err: the event loop is gone.
        let _ = slint::invoke_from_event_loop(|| {
            REREAD.with(|t| t.start(slint::TimerMode::SingleShot, SETTLED, reread));
        });
    });
}

fn reread() {
    // Smooth's folder also holds files that change all day: only a different setting counts.
    let Some(new) = read() else { return };
    if SMOOTH.with(|s| s.borrow().as_ref() == Some(&new)) {
        return;
    }
    SMOOTH.with(|s| *s.borrow_mut() = Some(new));
    with_ctx(|ctx| {
        if let Some(ui) = ctx.ui.upgrade() {
            apply_appearance(&ui, &ctx.settings.borrow());
            ctx.rescale(&ui);
            ctx.prefs_paint(&ui);
        }
        // Its Do Not Disturb may have changed with it.
        ctx.refresh_closed();
        ctx.paint_notifs_if_shown();
    });
}

pub(crate) fn installed() -> bool {
    SMOOTH.with(|s| s.borrow().is_some())
}

/// The look to take over: Smooth is installed and "Görünümü Smooth'tan al" is on.
pub(crate) fn look(s: &Settings) -> Option<Smooth> {
    if s.smooth_look { SMOOTH.with(|x| x.borrow().clone()) } else { None }
}

/// How large the island is drawn, on top of Windows' own scale: Smooth's size while its look is
/// taken over, our own setting otherwise.
pub(crate) fn size(s: &Settings) -> f64 {
    look(s).map_or_else(|| size_factor(&s.island_size), |l| l.size)
}

impl Ctx {
    /// Smooth's Do Not Disturb counts only while it runs. Looked up whenever ours is asked for, so
    /// nothing has to follow Smooth's coming and going.
    pub(crate) fn sync_smooth_dnd(&self) {
        let on = SMOOTH.with(|s| s.borrow().as_ref().is_some_and(|c| c.quiet)) && adacik_win::smooth_running();
        if self.closed.borrow().smooth_dnd != on {
            self.closed.borrow_mut().smooth_dnd = on;
        }
    }

    /// Smooth runs and shows this itself, and the user did not ask for it here as well.
    pub(crate) fn smooth_shows(&self, what: Shows) -> bool {
        let s = self.settings.borrow();
        let here_too = match what {
            Shows::Volume => s.smooth_osd,
            Shows::Notifs => s.smooth_notifs,
            Shows::Shots => s.smooth_shots,
        };
        !here_too
            && SMOOTH.with(|x| {
                x.borrow().as_ref().is_some_and(|c| match what {
                    Shows::Volume => c.volume,
                    Shows::Notifs => c.notifs,
                    Shows::Shots => c.shots,
                })
            })
            && adacik_win::smooth_running()
    }
}
