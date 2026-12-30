//! The system monitor page and tile (app.js `vMon`, `tMonitor`; main.js `sys:stats`, `sys:top`):
//! the pure parts. Sampling itself lives in `adacik-win` (Win32 counters, no WMI), the timers that
//! drive it in the UI, and only while the page or the tile can be seen.

use std::collections::HashMap;
use crate::sayf;

/// app.js `vMon`: the page samples every second, the process list every 3 s; the home grid's
/// gauge every 1.5 s (`every(pollGauges, 1500)`).
pub const PAGE_MS: u64 = 1000;
pub const TOP_MS: u64 = 3000;
pub const TILE_MS: u64 = 1500;
/// Samples each chart keeps (`hist.cpu = Array(40)`).
pub const HIST_LEN: usize = 40;
/// Rows of the "En çok kullananlar" list (`.slice(0, 9)`).
pub const TOP_ROWS: usize = 9;

/// Processor time since boot, all processors together, in 100 ns ticks (`GetSystemTimes`):
/// `total` is kernel + user, and kernel time already includes the idle time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTimes {
    pub idle: u64,
    pub total: u64,
}

/// CPU use in percent between two readings (`(1 - di / dt) * 100`), 0 without a previous one.
pub fn cpu_pct(prev: Option<CpuTimes>, now: CpuTimes) -> f64 {
    let Some(p) = prev else { return 0.0 };
    let dt = now.total.saturating_sub(p.total) as f64;
    let di = now.idle.saturating_sub(p.idle) as f64;
    if dt > 0.0 { ((1.0 - di / dt) * 100.0).clamp(0.0, 100.0) } else { 0.0 }
}

/// One reading of everything the page shows (`sys:stats`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: f64,
    /// Logical processors (`os.cpus().length`, which the page calls "iş parçacığı").
    pub threads: u32,
    pub uptime_s: u64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_total: u64,
    pub disk_free: u64,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
}

impl Stats {
    pub fn mem_pct(&self) -> f64 {
        if self.mem_total == 0 { 0.0 } else { self.mem_used as f64 / self.mem_total as f64 * 100.0 }
    }

    pub fn disk_used_frac(&self) -> f64 {
        if self.disk_total == 0 {
            0.0
        } else {
            (self.disk_total.saturating_sub(self.disk_free)) as f64 / self.disk_total as f64
        }
    }
}

/// Bytes moved over the network since boot (all hardware interfaces), and when they were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NetBytes {
    pub rx: u64,
    pub tx: u64,
    pub at_ms: u64,
}

/// Download / upload rate between two readings (bytes per second); zero without a previous one.
pub fn net_rate(prev: Option<NetBytes>, now: NetBytes) -> (f64, f64) {
    let Some(p) = prev else { return (0.0, 0.0) };
    let s = now.at_ms.saturating_sub(p.at_ms) as f64 / 1000.0;
    if s <= 0.0 {
        return (0.0, 0.0);
    }
    let r = |a: u64, b: u64| (a as f64 - b as f64).max(0.0) / s;
    (r(now.rx, p.rx), r(now.tx, p.tx))
}

/// `dec(v, n)`: fixed decimals with a decimal comma.
pub fn dec(v: f64, n: usize) -> String {
    format!("{v:.n$}").replace('.', crate::lang::point().encode_utf8(&mut [0; 4]))
}

/// JS `Math.round` for the non-negative values used here.
fn round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

/// app.js `bytes()`.
pub fn fmt_bytes(b: u64) -> String {
    let f = b as f64;
    if f >= 1e9 {
        format!("{} GB", dec(f / 1_073_741_824.0, 1))
    } else if f >= 1e6 {
        format!("{} MB", round(f / 1_048_576.0))
    } else if b >= 1024 {
        format!("{} KB", round(f / 1024.0))
    } else {
        format!("{b} B")
    }
}

/// app.js `rate()`.
pub fn fmt_rate(b: f64) -> String {
    if b >= 1e6 {
        format!("{} MB/s", dec(b / 1e6, 1))
    } else if b >= 1e3 {
        format!("{} KB/s", dec(b / 1e3, if b >= 1e4 { 0 } else { 1 }))
    } else {
        format!("{} B/s", round(b))
    }
}

/// app.js `uptime()`: "2 g 3 sa 15 dk".
pub fn fmt_uptime(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    let mut out = String::new();
    if d > 0 {
        out.push_str(&sayf!("{d} g ", "{d} d "));
    }
    if h > 0 {
        out.push_str(&sayf!("{h} sa ", "{h} h "));
    }
    out.push_str(&sayf!("{m} dk", "{m} min"));
    out
}

/// The cards' lines (`vMon` poll).
pub fn cpu_sub(s: &Stats) -> String {
    sayf!("{} iş parçacığı · {} açık", "{} threads · up {}", s.threads, fmt_uptime(s.uptime_s))
}

pub fn mem_sub(s: &Stats) -> String {
    let (all, used) = (round(s.mem_total as f64 / 1_073_741_824.0), dec(s.mem_used as f64 / 1_073_741_824.0, 1));
    sayf!("{all} GB'ın {used} GB'ı kullanımda", "{used} of {all} GB in use")
}

pub fn disk_sub(s: &Stats) -> String {
    let (all, free) = (round(s.disk_total as f64 / 1e9), round(s.disk_free as f64 / 1e9));
    sayf!("{all} GB'ın {free} GB'ı boş", "{free} of {all} GB free")
}

/// `.bar2 i.full`: the system drive is more than 90 % full.
pub fn disk_full(s: &Stats) -> bool {
    s.disk_used_frac() > 0.9
}

/// The page's four charts (`hist`), kept across visits like the module-level array.
#[derive(Debug, Clone, PartialEq)]
pub struct History {
    pub cpu: Vec<f64>,
    pub mem: Vec<f64>,
    pub down: Vec<f64>,
    pub up: Vec<f64>,
    init: bool,
}

impl Default for History {
    fn default() -> Self {
        let z = vec![0.0; HIST_LEN];
        History { cpu: z.clone(), mem: z.clone(), down: z.clone(), up: z, init: false }
    }
}

impl History {
    /// `hist.x.push(v); hist.x.shift()`; the first reading fills the CPU and memory charts so
    /// they do not rise from zero.
    pub fn push(&mut self, s: &Stats) {
        let mp = s.mem_pct();
        if !self.init {
            self.init = true;
            self.cpu.fill(s.cpu);
            self.mem.fill(mp);
        }
        for (h, v) in [(&mut self.cpu, s.cpu), (&mut self.mem, mp), (&mut self.down, s.down), (&mut self.up, s.up)] {
            h.remove(0);
            h.push(v);
        }
    }

    /// `Math.max(5e4, ...hist.down, ...hist.up)`: the network chart's top.
    pub fn net_max(&self) -> f64 {
        self.down.iter().chain(self.up.iter()).fold(5e4, |m, v| m.max(*v))
    }
}

/// Chart size in viewbox units (`spark()`: 300 x 100, stretched to the card).
pub const SPARK_W: f64 = 300.0;
pub const SPARK_H: f64 = 100.0;

/// app.js `spark()` path: the line through the samples, and the same line closed along the
/// bottom for the filled area under it.
pub fn spark_paths(a: &[f64], max: f64) -> (String, String) {
    if a.len() < 2 || max <= 0.0 {
        return (String::new(), String::new());
    }
    let n = (a.len() - 1) as f64;
    let mut line = String::with_capacity(a.len() * 14);
    for (i, v) in a.iter().enumerate() {
        let x = i as f64 / n * SPARK_W;
        let y = SPARK_H - (v / max).clamp(0.0, 1.0) * SPARK_H * 0.9 - 3.0;
        line.push_str(&format!("{}{x:.1} {y:.1} ", if i == 0 { "M" } else { "L" }));
    }
    let line = line.trim_end().to_string();
    let area = format!("{line} L{SPARK_W} {SPARK_H} L0 {SPARK_H}Z");
    (line, area)
}

/// One running process as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    /// Image name without ".exe" (`Get-Process`'s ProcessName).
    pub name: String,
    /// Working set in bytes.
    pub mem: u64,
    /// Processor time (kernel + user) in 100 ns ticks.
    pub time: u64,
}

/// Processes of one name (`Group-Object ProcessName`, which ignores case).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub count: u32,
    pub mem: u64,
    /// Seconds of processor time, all of the group's processes together.
    pub time_s: f64,
    /// Share of all processors since the previous reading, in percent.
    pub cpu: f64,
    /// `cpu` is a measured share: false on the first reading (and for a group that just
    /// appeared), where there is nothing to compare with yet and 0 would be a made-up value.
    pub cpu_known: bool,
}

/// Previous reading of the process list (`prevProc`): processor seconds by lower-case name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TopPrev {
    pub at_ms: u64,
    pub times: HashMap<String, f64>,
}

/// Groups the processes by name and works out each group's CPU share against the previous
/// reading (`(t - prev) / dt / cores * 100`), then remembers this reading for the next one.
pub fn group_procs(procs: &[Proc], now_ms: u64, cores: u32, prev: &mut Option<TopPrev>) -> Vec<Group> {
    let mut idx: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Group> = Vec::new();
    for p in procs {
        let key = p.name.to_lowercase();
        let i = *idx.entry(key).or_insert_with(|| {
            out.push(Group { name: p.name.clone(), count: 0, mem: 0, time_s: 0.0, cpu: 0.0, cpu_known: false });
            out.len() - 1
        });
        let g = &mut out[i];
        g.count += 1;
        g.mem += p.mem;
        g.time_s += p.time as f64 / 1e7;
    }
    if let Some(pv) = prev.as_ref() {
        let dt = now_ms.saturating_sub(pv.at_ms) as f64 / 1000.0;
        if dt > 0.0 {
            for g in &mut out {
                if let Some(o) = pv.times.get(&g.name.to_lowercase()) {
                    g.cpu = ((g.time_s - o) / dt / cores.max(1) as f64 * 100.0).max(0.0);
                    g.cpu_known = true;
                }
            }
        }
    }
    *prev = Some(TopPrev {
        at_ms: now_ms,
        times: out.iter().map(|g| (g.name.to_lowercase(), g.time_s)).collect(),
    });
    out
}

/// One row of the list as the page draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct TopRow {
    /// Name with a capital first letter, "×N" for several processes.
    pub name: String,
    /// "%1,5"
    pub cpu: String,
    /// "312 MB"
    pub mem: String,
    /// Width of the row's bar, 0..=0.9 of the row (`v / mx * 100 * .9 %`).
    pub bar: f32,
}

/// `drawTop()`: the nine biggest by CPU or by memory (ties by memory).
pub fn top_rows(groups: &[Group], by_mem: bool) -> Vec<TopRow> {
    let key = |g: &Group| if by_mem { g.mem as f64 } else { g.cpu };
    let mut l: Vec<&Group> = groups.iter().collect();
    l.sort_by(|a, b| {
        key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal).then(b.mem.cmp(&a.mem))
    });
    l.truncate(TOP_ROWS);
    let mx = l.iter().map(|g| key(g)).fold(1e-9, f64::max);
    l.iter()
        .map(|g| {
            let mut c = g.name.chars();
            let first: String = c.next().map(|f| f.to_uppercase().collect()).unwrap_or_default();
            let mut name = format!("{first}{}", c.as_str());
            if g.count > 1 {
                name.push_str(&format!(" ×{}", g.count));
            }
            TopRow {
                name,
                cpu: if g.cpu_known { crate::lang::percent(dec(g.cpu, 1)) } else { "—".into() },
                mem: fmt_bytes(g.mem),
                bar: ((key(g) / mx).max(0.0) * 0.9) as f32,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_between_readings() {
        let a = CpuTimes { idle: 100, total: 200 };
        let b = CpuTimes { idle: 150, total: 300 };
        assert_eq!(cpu_pct(None, b), 0.0);
        assert_eq!(cpu_pct(Some(a), b), 50.0);
        assert_eq!(cpu_pct(Some(b), b), 0.0);
    }

    #[test]
    fn net_rates() {
        let a = NetBytes { rx: 1000, tx: 500, at_ms: 1000 };
        let b = NetBytes { rx: 3000, tx: 400, at_ms: 3000 };
        assert_eq!(net_rate(None, b), (0.0, 0.0));
        // a counter that went backwards (interface reset) reads as 0, not negative
        assert_eq!(net_rate(Some(a), b), (1000.0, 0.0));
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2 KB");
        assert_eq!(fmt_bytes(300 * 1_048_576), "300 MB");
        assert_eq!(fmt_bytes(2_147_483_648), "2,0 GB");
        assert_eq!(fmt_rate(12.4), "12 B/s");
        assert_eq!(fmt_rate(1500.0), "1,5 KB/s");
        assert_eq!(fmt_rate(25_000.0), "25 KB/s");
        assert_eq!(fmt_rate(2_500_000.0), "2,5 MB/s");
        assert_eq!(fmt_uptime(59), "0 dk");
        assert_eq!(fmt_uptime(3 * 3600 + 15 * 60), "3 sa 15 dk");
        assert_eq!(fmt_uptime(86_400 + 60), "1 g 1 dk");
        let s = Stats {
            threads: 8,
            uptime_s: 3700,
            mem_used: 9 * 1_073_741_824 + 322_122_547,
            mem_total: 16 * 1_073_741_824,
            disk_total: 500_000_000_000,
            disk_free: 120_000_000_000,
            ..Default::default()
        };
        assert_eq!(cpu_sub(&s), "8 iş parçacığı · 1 sa 1 dk açık");
        assert_eq!(mem_sub(&s), "16 GB'ın 9,3 GB'ı kullanımda");
        assert_eq!(disk_sub(&s), "500 GB'ın 120 GB'ı boş");
        assert!(!disk_full(&s));
        assert!(disk_full(&Stats { disk_free: 40_000_000_000, ..s }));
    }

    #[test]
    fn history_fills_on_first_reading() {
        let mut h = History::default();
        let s = Stats { cpu: 30.0, mem_used: 1, mem_total: 4, down: 10.0, ..Default::default() };
        h.push(&s);
        assert!(h.cpu.iter().all(|v| *v == 30.0));
        assert!(h.mem.iter().all(|v| *v == 25.0));
        assert_eq!(h.down.iter().filter(|v| **v == 10.0).count(), 1);
        assert_eq!(h.cpu.len(), HIST_LEN);
        h.push(&Stats { cpu: 60.0, down: 80_000.0, ..s });
        assert_eq!(*h.cpu.last().unwrap(), 60.0);
        assert_eq!(h.cpu[0], 30.0);
        assert_eq!(h.net_max(), 80_000.0);
        assert_eq!(History::default().net_max(), 5e4);
    }

    #[test]
    fn spark_path_shape() {
        let (line, area) = spark_paths(&[0.0, 100.0], 100.0);
        assert_eq!(line, "M0.0 97.0 L300.0 7.0");
        assert_eq!(area, "M0.0 97.0 L300.0 7.0 L300 100 L0 100Z");
        // values over the top are clamped
        assert_eq!(spark_paths(&[200.0, 50.0], 100.0).0, "M0.0 7.0 L300.0 52.0");
        assert_eq!(spark_paths(&[1.0], 100.0).0, "");
    }

    #[test]
    fn processes_group_and_rank() {
        let p = |n: &str, mem, time| Proc { name: n.into(), mem, time };
        let mut prev = None;
        let list = [p("chrome", 100, 10_000_000), p("Chrome", 50, 10_000_000), p("code", 400, 0)];
        let g = group_procs(&list, 1000, 2, &mut prev);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].count, g[0].mem, g[0].cpu, g[0].cpu_known), (2, 150, 0.0, false));
        // the first reading has no share to show yet
        assert_eq!(top_rows(&g, false)[0].cpu, "—");
        // one second later chrome used 1 s more processor time on 2 cores: 50 %
        let list = [p("chrome", 100, 15_000_000), p("chrome", 50, 15_000_000), p("code", 400, 0)];
        let g = group_procs(&list, 2000, 2, &mut prev);
        assert!((g[0].cpu - 50.0).abs() < 1e-9);
        let rows = top_rows(&g, false);
        assert_eq!(rows[0].name, "Chrome ×2");
        assert_eq!(rows[0].cpu, "%50,0");
        assert_eq!(rows[0].bar, 0.9);
        assert_eq!(rows[1].name, "Code");
        let rows = top_rows(&g, true);
        assert_eq!(rows[0].name, "Code");
        assert_eq!(rows[0].mem, "400 B");
    }
}
