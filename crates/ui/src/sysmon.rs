//! The system monitor page and tile (app.js `vMon`, `tMonitor`, `pollGauges`).
//!
//! Required polling: Windows has no change notification for processor load, memory in use or
//! bytes on the wire, so they are read on a timer, the same intervals as Electron: every second
//! while the page is open (the process list every 3 s), every 1.5 s while the home grid shows the
//! tile. Only then: closing the panel or leaving for another page stops the timers, and nothing
//! of the monitor runs or is kept besides the last CPU / network counters (to work out the next
//! rate) and the page's 40-sample charts (kept like app.js's module-level `hist`). The readings
//! are plain Win32 calls on this thread (crate adacik-win::sysinfo), no worker thread, no WMI.

use std::time::Duration;

use adacik_core::sysmon::{self, CpuTimes, Group, History, NetBytes, Stats, TopPrev};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, MonRow, SysMon, now_ms, with_ctx};
use adacik_core::{lang, sayf};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Shown {
    #[default]
    Off,
    Tile,
    Page,
}

#[derive(Default)]
pub(crate) struct MonState {
    shown: Shown,
    prev_cpu: Option<CpuTimes>,
    prev_net: Option<NetBytes>,
    hist: History,
    /// The process list's previous reading and its groups; dropped when the page closes.
    top_prev: Option<TopPrev>,
    groups: Vec<Group>,
    by_mem: bool,
}

impl Ctx {
    /// Starts, switches or stops the monitor's timers for what is on screen now. Called whenever
    /// the panel opens or closes, the page changes or the home grid is rebuilt.
    pub(crate) fn mon_sync(&self) {
        let want = match self.ui.upgrade() {
            Some(ui) if self.open.get() && ui.get_mounted() => match ui.get_view().as_str() {
                "monitor" => Shown::Page,
                "" if self.mon_tile.get() => Shown::Tile,
                _ => Shown::Off,
            },
            _ => Shown::Off,
        };
        let was = std::mem::replace(&mut self.mon.borrow_mut().shown, want);
        if was == want {
            return;
        }
        self.mon_timer.stop();
        self.top_timer.stop();
        if was == Shown::Page {
            self.mon_leave_page();
        }
        match want {
            Shown::Off => {}
            Shown::Tile => {
                self.mon_sample(false);
                self.mon_timer.start(slint::TimerMode::Repeated, Duration::from_millis(sysmon::TILE_MS), || {
                    with_ctx(|ctx| ctx.mon_sample(false));
                });
            }
            Shown::Page => {
                self.mon_sample(true);
                self.mon_top();
                self.mon_timer.start(slint::TimerMode::Repeated, Duration::from_millis(sysmon::PAGE_MS), || {
                    with_ctx(|ctx| ctx.mon_sample(true));
                });
                self.top_timer.start(slint::TimerMode::Repeated, Duration::from_millis(sysmon::TOP_MS), || {
                    with_ctx(|ctx| ctx.mon_top());
                });
            }
        }
    }

    /// One reading (`sys:stats`); the tile wants only CPU and memory (`{ net: false }`).
    fn mon_sample(&self, page: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let cpu_now = adacik_win::cpu_times();
        let (mem_used, mem_total) = adacik_win::memory();
        let mut st = self.mon.borrow_mut();
        let cpu = sysmon::cpu_pct(st.prev_cpu, cpu_now);
        st.prev_cpu = Some(cpu_now);
        let mut s = Stats { cpu, mem_used, mem_total, ..Default::default() };
        let g = ui.global::<SysMon>();
        g.set_cpu(cpu as f32);
        g.set_mem(s.mem_pct() as f32);
        if !page {
            return;
        }
        s.threads = adacik_win::logical_cpus();
        s.uptime_s = adacik_win::uptime_s();
        (s.disk_total, s.disk_free) = adacik_win::system_disk();
        if let Some(n) = adacik_win::net_bytes(now_ms().max(0) as u64) {
            (s.down, s.up) = sysmon::net_rate(st.prev_net, n);
            st.prev_net = Some(n);
        }
        st.hist.push(&s);
        let h = &st.hist;
        let round = |v: f64| (v + 0.5).floor() as i64;
        g.set_cpu_v(lang::percent(round(s.cpu)).into());
        g.set_cpu_sub(sysmon::cpu_sub(&s).into());
        g.set_mem_v(lang::percent(round(s.mem_pct())).into());
        g.set_mem_sub(sysmon::mem_sub(&s).into());
        g.set_net_v(SharedString::from(format!("↓ {}", sysmon::fmt_rate(s.down))));
        g.set_net_sub(SharedString::from(sayf!("↑ {} yükleme", "↑ {} up", sysmon::fmt_rate(s.up))));
        g.set_disk_sub(sysmon::disk_sub(&s).into());
        g.set_disk_frac(s.disk_used_frac() as f32);
        g.set_disk_full(sysmon::disk_full(&s));
        let (l, a) = sysmon::spark_paths(&h.cpu, 100.0);
        g.set_cpu_line(l.into());
        g.set_cpu_area(a.into());
        let (l, a) = sysmon::spark_paths(&h.mem, 100.0);
        g.set_mem_line(l.into());
        g.set_mem_area(a.into());
        let max = h.net_max();
        let (l, a) = sysmon::spark_paths(&h.down, max);
        g.set_down_line(l.into());
        g.set_down_area(a.into());
        g.set_up_line(sysmon::spark_paths(&h.up, max).0.into());
    }

    /// `sys:top`: the process list, grouped by name, with each group's CPU share since the last
    /// reading.
    fn mon_top(&self) {
        let procs = adacik_win::processes();
        let cores = adacik_win::logical_cpus();
        let mut st = self.mon.borrow_mut();
        let st = &mut *st;
        st.groups = sysmon::group_procs(&procs, now_ms().max(0) as u64, cores, &mut st.top_prev);
        drop(procs);
        if let Some(ui) = self.ui.upgrade() {
            paint_rows(&ui, &st.groups, st.by_mem);
        }
    }

    fn mon_set_by(&self, by_mem: bool) {
        let mut st = self.mon.borrow_mut();
        st.by_mem = by_mem;
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<SysMon>().set_by_mem(by_mem);
            paint_rows(&ui, &st.groups, by_mem);
        }
    }

    /// The page closed: its list and process readings go (a few hundred entries).
    fn mon_leave_page(&self) {
        {
            let mut st = self.mon.borrow_mut();
            st.groups = Vec::new();
            st.top_prev = None;
        }
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<SysMon>();
            g.set_rows(ModelRc::default());
            g.set_cpu_line(SharedString::new());
            g.set_cpu_area(SharedString::new());
            g.set_mem_line(SharedString::new());
            g.set_mem_area(SharedString::new());
            g.set_down_line(SharedString::new());
            g.set_down_area(SharedString::new());
            g.set_up_line(SharedString::new());
        }
    }
}

fn paint_rows(ui: &Island, groups: &[Group], by_mem: bool) {
    let rows: Vec<MonRow> = sysmon::top_rows(groups, by_mem)
        .into_iter()
        .map(|r| MonRow { name: r.name.into(), cpu: r.cpu.into(), mem: r.mem.into(), bar: r.bar })
        .collect();
    ui.global::<SysMon>().set_rows(ModelRc::new(VecModel::from(rows)));
}

pub(crate) fn wire(_ctx: &std::rc::Rc<Ctx>, ui: &Island) {
    let g = ui.global::<SysMon>();
    g.set_disk_name(std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).into());
    g.on_set_by(|m| with_ctx(|ctx| ctx.mon_set_by(m)));
}
