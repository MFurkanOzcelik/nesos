//! The system monitor page and tile (app.js `vMon`, `tMonitor`, `pollGauges`).
//!
//! Required polling: Windows has no change notification for processor load, memory in use or
//! bytes on the wire, so they are read on a timer, the same intervals as Electron: every second
//! while the page is open (the process list every 3 s), every 1.5 s while the home grid shows the
//! tile. Only then: closing the panel or leaving for another page stops the timers, and nothing
//! of the monitor runs or is kept besides the last CPU / network counters (to work out the next
//! rate); a load, a rate and the page's charts always start anew when they come back on screen, so
//! that nothing old passes for now. The readings are plain Win32 calls on this thread (crate
//! adacik-win::sysinfo), no worker thread but a short one for the programs' icons, no WMI.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::Pixels;
use adacik_core::sysmon::{self, CpuTimes, Group, History, NetBytes, Stats, TopPrev};
use slint::{Color, ComponentHandle, Image, Model, ModelRc, SharedString, TimerMode, VecModel};

use crate::{Ctx, Island, MonDrive, MonRow, SysMon, Theme, now_ms, with_ctx};
use adacik_core::{lang, sayf};

/// Logical size of a program's icon.
const ICON: f32 = 20.0;
/// `SysMon.sel`: the section whose list goes by memory.
const MEMORY: i32 = 1;
/// The first load and rates come this soon after the counters they are measured from.
const FIRST_MS: u64 = 400;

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
    rows: Rc<VecModel<MonRow>>,
    /// Programs' icons by the name in the list; what was asked for, by path. Only while the page
    /// is open.
    icons: HashMap<String, Image>,
    asked: HashMap<String, String>,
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
        {
            let mut st = self.mon.borrow_mut();
            (st.prev_cpu, st.prev_net) = (None, None);
        }
        if want == Shown::Off {
            return;
        }
        let page = want == Shown::Page;
        self.mon_sample(page);
        let every = Duration::from_millis(if page { sysmon::PAGE_MS } else { sysmon::TILE_MS });
        self.mon_timer.start(TimerMode::SingleShot, Duration::from_millis(FIRST_MS), move || {
            with_ctx(|ctx| {
                ctx.mon_sample(page);
                ctx.mon_timer.start(TimerMode::Repeated, every, move || with_ctx(|ctx| ctx.mon_sample(page)));
            });
        });
        if page {
            if let Some(ui) = self.ui.upgrade() {
                ui.global::<SysMon>().set_rows(ModelRc::from(self.mon.borrow().rows.clone()));
            }
            self.mon_top();
            self.top_timer.start(TimerMode::SingleShot, Duration::from_millis(sysmon::TOP_FIRST_MS), || {
                with_ctx(|ctx| {
                    ctx.mon_top();
                    let every = Duration::from_millis(sysmon::TOP_MS);
                    ctx.top_timer.start(TimerMode::Repeated, every, || with_ctx(|ctx| ctx.mon_top()));
                });
            });
        }
    }

    pub(crate) fn mon_on_page(&self) -> bool {
        self.mon.borrow().shown == Shown::Page
    }

    /// One reading (`sys:stats`); the tile wants only CPU and memory (`{ net: false }`).
    fn mon_sample(&self, page: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let cpu_now = adacik_win::cpu_times();
        let (mem_used, mem_total) = adacik_win::memory();
        let mut st = self.mon.borrow_mut();
        let first = st.prev_cpu.is_none();
        let cpu = sysmon::cpu_pct(st.prev_cpu, cpu_now);
        st.prev_cpu = Some(cpu_now);
        let mut s = Stats { cpu, mem_used, mem_total, ..Default::default() };
        let g = ui.global::<SysMon>();
        g.set_mem(s.mem_pct() as f32);
        if !first {
            g.set_cpu(cpu as f32);
        }
        if !page {
            return;
        }
        let round = |v: f64| (v + 0.5).floor() as i64;
        s.uptime_s = adacik_win::uptime_s();
        g.set_cpu_sub(sysmon::cpu_sub(&s).into());
        g.set_mem_v(lang::percent(round(s.mem_pct())).into());
        g.set_mem_sub(sysmon::mem_sub(&s).into());
        if let Some(n) = adacik_win::net_bytes(now_ms().max(0) as u64) {
            (s.down, s.up) = sysmon::net_rate(st.prev_net, n);
            st.prev_net = Some(n);
        }
        // The counters alone say nothing yet.
        if first {
            for set in [SysMon::set_cpu_v, SysMon::set_down_v, SysMon::set_up_v] {
                set(&g, "—".into());
            }
            g.set_net_peak(SharedString::new());
            return;
        }
        st.hist.push(&s);
        let h = &st.hist;
        g.set_cpu_v(lang::percent(round(s.cpu)).into());
        g.set_down_v(sysmon::fmt_rate(s.down).into());
        g.set_up_v(sysmon::fmt_rate(s.up).into());
        g.set_net_peak(sayf!("en çok {}", "peak {}", sysmon::fmt_rate(h.net_peak())).into());
        let mini = |v: &[f64], max: f64, tint| chart(sysmon::CHART_MINI, max, &[(v, tint, false)]);
        g.set_cpu_mini(mini(&h.cpu, 100.0, g.get_cpu_tint()));
        g.set_mem_mini(mini(&h.mem, 100.0, g.get_mem_tint()));
        g.set_down_mini(mini(&h.down, h.net_max(), ui.global::<Theme>().get_accent()));
        draw_chart(&ui, h);
    }

    /// `sys:top`: the process list, grouped by name, with each group's CPU share since the last
    /// reading; and the drives, which change as slowly.
    fn mon_top(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let procs = adacik_win::processes();
        let cores = adacik_win::logical_cpus();
        {
            let mut st = self.mon.borrow_mut();
            let st = &mut *st;
            st.groups = sysmon::group_procs(&procs, now_ms().max(0) as u64, cores, &mut st.top_prev);
        }
        drop(procs);
        self.mon_rows(&ui);
        let drives: Vec<MonDrive> = adacik_win::drives()
            .iter()
            .map(|d| MonDrive {
                name: d.name.as_str().into(),
                free: d.free_text().into(),
                sub: d.sub().into(),
                frac: d.used_frac() as f32,
                full: d.full(),
            })
            .collect();
        ui.global::<SysMon>().set_drives(ModelRc::new(VecModel::from(drives)));
    }

    fn mon_choose(&self, sel: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<SysMon>().set_sel(sel);
        {
            let mut st = self.mon.borrow_mut();
            st.by_mem = sel == MEMORY;
            draw_chart(&ui, &st.hist);
        }
        self.mon_rows(&ui);
    }

    fn mon_rows(&self, ui: &Island) {
        let mut st = self.mon.borrow_mut();
        let st = &mut *st;
        // Without a second reading there is no order by processor use.
        let known = st.by_mem || st.groups.iter().any(|g| g.cpu_known);
        let list = if known { sysmon::top_rows(&st.groups, st.by_mem) } else { Vec::new() };
        let mut ask = Vec::new();
        for (i, r) in list.iter().enumerate() {
            let icon = st.icons.get(&r.name);
            if let (None, Some(path)) = (icon, r.pid.and_then(adacik_win::process_path))
                && st.asked.insert(path.clone(), r.name.clone()).is_none()
            {
                ask.push(path);
            }
            let row = MonRow {
                name: r.name.as_str().into(),
                value: r.value.as_str().into(),
                other: r.other.as_str().into(),
                bar: r.bar,
                windows: r.pid.is_none(),
                letter: r.name.chars().next().map(String::from).unwrap_or_default().into(),
                has_icon: icon.is_some(),
                icon: icon.cloned().unwrap_or_default(),
            };
            // In place, so the bars move from where they are.
            match st.rows.row_data(i) {
                None => st.rows.push(row),
                Some(old) if old != row => st.rows.set_row_data(i, row),
                Some(_) => {}
            }
        }
        while st.rows.row_count() > list.len() {
            st.rows.remove(st.rows.row_count() - 1);
        }
        if !ask.is_empty() {
            let px = (ICON * ui.window().scale_factor()).round() as u32;
            adacik_win::mixer_icons(self.share_tx.clone(), ask, px);
        }
    }

    pub(crate) fn on_mon_icons(&self, icons: Vec<(String, Pixels)>) {
        {
            let mut st = self.mon.borrow_mut();
            for (path, p) in icons {
                if let Some(name) = st.asked.get(&path).cloned() {
                    st.icons.insert(name, crate::rgba_image(crate::glow::Pixels { w: p.w, h: p.h, rgba: p.rgba }));
                }
            }
        }
        if let Some(ui) = self.ui.upgrade() {
            self.mon_rows(&ui);
        }
    }

    /// The page closed: its list, process readings (a few hundred entries), icons and charts go.
    fn mon_leave_page(&self) {
        {
            let mut st = self.mon.borrow_mut();
            *st = MonState { shown: st.shown, by_mem: st.by_mem, ..Default::default() };
        }
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<SysMon>();
            g.set_rows(ModelRc::default());
            for set in [SysMon::set_chart, SysMon::set_cpu_mini, SysMon::set_mem_mini, SysMon::set_down_mini] {
                set(&g, Image::default());
            }
        }
    }
}

/// The chosen section's chart (the storage has none).
fn draw_chart(ui: &Island, h: &History) {
    let g = ui.global::<SysMon>();
    g.set_chart(match g.get_sel() {
        0 => chart(sysmon::CHART, 100.0, &[(&h.cpu, g.get_cpu_tint(), true)]),
        MEMORY => chart(sysmon::CHART, 100.0, &[(&h.mem, g.get_mem_tint(), true)]),
        2 => {
            let down = (h.down.as_slice(), ui.global::<Theme>().get_accent(), true);
            chart(sysmon::CHART_NET, h.net_max(), &[(&h.up, g.get_teal(), false), down])
        }
        _ => Image::default(),
    });
}

/// Lines over the last seconds, and the area under those that ask for it. A picture, not `Path`
/// elements: where two repainted parts of the window meet, a see-through path shows a seam.
fn chart(size: (f64, f64), max: f64, lines: &[(&[f64], Color, bool)]) -> Image {
    let (w, h) = size;
    let mut body = String::new();
    for (i, &(values, tint, fill)) in lines.iter().enumerate() {
        let (line, area) = sysmon::spark_paths(values, max, size);
        if line.is_empty() {
            return Image::default();
        }
        let c = format!("#{:02x}{:02x}{:02x}", tint.red(), tint.green(), tint.blue());
        if fill {
            body.push_str(&format!(
                r##"<linearGradient id="g{i}" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="{h}"><stop stop-color="{c}" stop-opacity="0.35"/><stop offset="1" stop-color="{c}" stop-opacity="0.04"/></linearGradient><path d="{area}" fill="url(#g{i})"/>"##
            ));
        }
        body.push_str(&format!(r#"<path d="{line}" stroke="{c}" stroke-width="1.8" stroke-linejoin="round"/>"#));
    }
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" fill="none">{body}</svg>"#);
    Image::load_from_svg_data(svg.as_bytes()).unwrap_or_default()
}

pub(crate) fn wire(_ctx: &std::rc::Rc<Ctx>, ui: &Island) {
    ui.global::<SysMon>().on_choose(|i| with_ctx(|ctx| ctx.mon_choose(i)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_are_valid_svg() {
        let (red, v) = (Color::from_rgb_u8(255, 0, 0), [10.0, 40.0, 0.0]);
        let img = chart(sysmon::CHART_NET, 50.0, &[(&v, red, false), (&v, red, true)]);
        assert_eq!((img.size().width, img.size().height), (408, 230));
        // one reading is no line yet
        assert_eq!(chart(sysmon::CHART, 50.0, &[(&v[..1], red, true)]).size().width, 0);
    }
}
