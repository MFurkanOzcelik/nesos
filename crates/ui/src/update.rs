//! Automatic updates in the island (app.js `paintUpd` / `api.on('update')`, updater.js
//! `schedule`). The checks themselves run in `adacik_net::update`.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adacik_core::update::{Status, UpdateState};
use adacik_net::update::Updater;
use slint::ComponentHandle;

use crate::shot::{ActTarget, Tint};
use crate::{Ctx, Island, Prefs, with_ctx};
use adacik_core::{say, sayf};

/// updater.js: the first check a minute after start (not during start-up, when the island is
/// busy reading its state), then every 6 hours, as long as the app runs. These are the only
/// timers of the updater; nothing else runs between checks.
const FIRST_CHECK: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 3600);

const DOWN: &str = "M12 3v12M7 10l5 5 5-5M5 21h14";

pub(crate) struct UpdUi {
    updater: Updater,
    state: UpdateState,
    /// `updTold`: the version the "ready" banner / toast was shown for (once per version).
    told: String,
}

impl UpdUi {
    pub(crate) fn new(updater: Updater) -> UpdUi {
        UpdUi { updater, state: UpdateState::default(), told: String::new() }
    }
}

impl Ctx {
    /// updater.js `schedule(on)`: (re)starts the check timer, or stops it.
    pub(crate) fn update_schedule(&self, on: bool) {
        self.upd_timer.stop();
        if !on {
            return;
        }
        self.upd_timer.start(slint::TimerMode::SingleShot, FIRST_CHECK, || {
            with_ctx(|ctx| {
                ctx.update_check();
                ctx.upd_timer.start(slint::TimerMode::Repeated, EVERY, || with_ctx(|c| c.update_check()));
            });
        });
    }

    /// updater.js `check`: skipped while a check is running, downloading or done.
    pub(crate) fn update_check(&self) {
        let u = self.upd.borrow();
        if matches!(u.state.status, Status::Checking | Status::Downloading | Status::Ready) {
            return;
        }
        u.updater.check();
    }

    /// "Şimdi kur" / the ready banner: start the installer and quit (it starts the app again).
    pub(crate) fn update_install(&self) {
        if self.upd.borrow().state.status != Status::Ready {
            return;
        }
        let started = self.upd.borrow().updater.install();
        if started {
            let _ = slint::quit_event_loop();
        }
    }

    pub(crate) fn on_update(self: &Rc<Self>, state: UpdateState, _installer: Option<PathBuf>) {
        let ready = state.status == Status::Ready;
        let version = state.version.clone();
        self.upd.borrow_mut().state = state;
        let Some(ui) = self.ui.upgrade() else { return };
        self.update_paint(&ui);
        if ready && self.upd.borrow().told != version {
            self.upd.borrow_mut().told = version.clone();
            if self.open.get() {
                self.toast(&sayf!("Nesos {version} indirildi · kapanınca kurulur", "Nesos {version} downloaded · installs when it closes"));
            } else {
                self.banner(
                    DOWN,
                    Tint::Accent,
                    &sayf!("Nesos {version} hazır", "Nesos {version} is ready"),
                    say!("Kurmak için tıkla · kapanınca da kurulur", "Click to install · also installs when it closes"),
                    ActTarget::Update,
                    8000,
                );
            }
        }
    }

    /// app.js `paintUpd`.
    pub(crate) fn update_paint(&self, ui: &Island) {
        let u = self.upd.borrow();
        let g = ui.global::<Prefs>();
        g.set_upd_label(u.state.label().into());
        g.set_upd_ready(u.state.status == Status::Ready);
        g.set_upd_busy(u.state.busy());
        g.set_upd_tip(if u.state.status == Status::Error { u.state.error.as_str().into() } else { "".into() });
    }
}

/// Connects the update button and starts the schedule (`settings.autoUpdate !== false`).
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let c = ctx.clone();
    ui.global::<Prefs>().on_update_click(move || {
        if c.upd.borrow().state.status == Status::Ready {
            c.update_install();
        } else {
            c.update_check();
        }
    });
    ctx.update_paint(ui);
    ctx.update_schedule(ctx.settings.borrow().auto_update);
}
