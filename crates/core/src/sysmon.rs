//! The system monitor page and tile (app.js `vMon`, `tMonitor`; main.js `sys:stats`, `sys:top`):
//! the pure parts. Sampling itself lives in `adacik-win` (Win32 counters, no WMI), the timers that
//! drive it in the UI, and only while the page or the tile can be seen.

use std::collections::HashMap;
use crate::{say, sayf};

/// app.js `vMon`: the page samples every second, the process list every 3 s; the home grid's
/// gauge every 1.5 s (`every(pollGauges, 1500)`).
pub const PAGE_MS: u64 = 1000;
pub const TOP_MS: u64 = 3000;
pub const TILE_MS: u64 = 1500;
/// Samples each chart keeps (`hist.cpu = Array(40)`).
pub const HIST_LEN: usize = 40;
/// Rows of the list of the busiest programs.
pub const TOP_ROWS: usize = 5;
/// The second reading of the processes comes this soon: a share of the processor needs two.
pub const TOP_FIRST_MS: u64 = 1000;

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
    pub uptime_s: u64,
    pub mem_used: u64,
    pub mem_total: u64,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
}

impl Stats {
    pub fn mem_pct(&self) -> f64 {
        if self.mem_total == 0 { 0.0 } else { self.mem_used as f64 / self.mem_total as f64 * 100.0 }
    }
}

/// A built-in drive.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Drive {
    /// "C:"
    pub name: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn used_frac(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.total.saturating_sub(self.free) as f64 / self.total as f64 }
    }

    /// `.bar2 i.full`: more than 90 % full.
    pub fn full(&self) -> bool {
        self.used_frac() > 0.9
    }

    /// "21 GB boş", in the units Explorer uses.
    pub fn free_text(&self) -> String {
        sayf!("{} boş", "{} free", fmt_disk(self.free))
    }

    /// "464 GB · %96 dolu"
    pub fn sub(&self) -> String {
        let used = crate::lang::percent(round(self.used_frac() * 100.0));
        sayf!("{} · {used} dolu", "{} · {used} full", fmt_disk(self.total))
    }
}

/// "464 GB", "1,8 TB", "9,4 GB".
pub fn fmt_disk(b: u64) -> String {
    let gb = b as f64 / 1_073_741_824.0;
    if gb >= 1000.0 {
        format!("{} TB", dec(gb / 1024.0, 1))
    } else {
        format!("{} GB", if gb < 10.0 { dec(gb, 1) } else { round(gb).to_string() })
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

/// The lines beside the big number.
pub fn cpu_sub(s: &Stats) -> String {
    sayf!("{} açık", "up {}", fmt_uptime(s.uptime_s))
}

/// "9,9 / 16 GB"
pub fn mem_sub(s: &Stats) -> String {
    let gb = |b: u64| b as f64 / 1_073_741_824.0;
    format!("{} / {} GB", dec(gb(s.mem_used), 1), round(gb(s.mem_total)))
}

/// The page's charts: the last [`HIST_LEN`] seconds, as far as they were watched.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct History {
    pub cpu: Vec<f64>,
    pub mem: Vec<f64>,
    pub down: Vec<f64>,
    pub up: Vec<f64>,
}

impl History {
    pub fn push(&mut self, s: &Stats) {
        for (h, v) in [(&mut self.cpu, s.cpu), (&mut self.mem, s.mem_pct()), (&mut self.down, s.down), (&mut self.up, s.up)] {
            if h.len() == HIST_LEN {
                h.remove(0);
            }
            h.push(v);
        }
    }

    /// The busiest second of the network chart, either way.
    pub fn net_peak(&self) -> f64 {
        self.down.iter().chain(self.up.iter()).fold(0.0, |m: f64, v| m.max(*v))
    }

    /// That chart's top: the peak, but the trickle of an idle connection stays low.
    pub fn net_max(&self) -> f64 {
        self.net_peak().max(1e4)
    }
}

/// Width and height of the charts as the page lays them out: the chosen section's, the network's
/// and the small ones in the side list.
pub const CHART: (f64, f64) = (408.0, 90.0);
pub const CHART_NET: (f64, f64) = (408.0, 230.0);
pub const CHART_MINI: (f64, f64) = (56.0, 26.0);

/// app.js `spark()` path: the line through the samples, and the same line closed along the
/// bottom for the filled area under it. The newest sample is at the right edge; seconds that were
/// not watched stay empty instead of being made up.
pub fn spark_paths(a: &[f64], max: f64, (w, h): (f64, f64)) -> (String, String) {
    if a.len() < 2 || max <= 0.0 {
        return (String::new(), String::new());
    }
    let step = w / (HIST_LEN - 1) as f64;
    let point = |i: usize| {
        // the whole line stays inside, its stroke too
        (w - (a.len() - 1 - i) as f64 * step, h - 2.0 - (a[i] / max).clamp(0.0, 1.0) * (h - 4.0))
    };
    let (x0, y0) = point(0);
    let mut line = format!("M{x0:.1} {y0:.1}");
    for i in 1..a.len() {
        // level at every sample, so the curve never goes past one
        let ((xa, ya), (x, y)) = (point(i - 1), point(i));
        let m = (xa + x) / 2.0;
        line.push_str(&format!("C{m:.1} {ya:.1} {m:.1} {y:.1} {x:.1} {y:.1}"));
    }
    let area = format!("{line}L{w} {h}L{x0:.1} {h}Z");
    (line, area)
}

/// One running process as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    /// Image name without ".exe" (`Get-Process`'s ProcessName).
    pub name: String,
    pub pid: u32,
    /// Memory of its own in bytes (the private working set, Task Manager's number). The whole
    /// working set counts what programs share once for each of them.
    pub mem: u64,
    /// Processor time (kernel + user) in 100 ns ticks.
    pub time: u64,
}

/// Processes of one name (`Group-Object ProcessName`, which ignores case).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    /// One of its processes, to find the program by.
    pub pid: u32,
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
            out.push(Group { name: p.name.clone(), pid: p.pid, mem: 0, time_s: 0.0, cpu: 0.0, cpu_known: false });
            out.len() - 1
        });
        let g = &mut out[i];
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

/// The programs whose file name says little: what to call them, and whether they are a part of
/// Windows (those have no icon of their own). Everything else goes by its file name: the
/// description inside the file is often the maker's jargon.
fn known(name: &str) -> Option<(&'static str, bool)> {
    let win = |n| Some((n, true));
    let app = |n| Some((n, false));
    match name.to_ascii_lowercase().as_str() {
        "svchost" => win(say!("Windows hizmetleri", "Windows services")),
        "system" => win(say!("Windows çekirdeği", "Windows kernel")),
        "secure system" | "lsass" | "lsaiso" => win(say!("Windows oturum güvenliği", "Windows sign-in security")),
        "registry" => win(say!("Kayıt defteri", "Registry")),
        "memory compression" => win(say!("Sıkıştırılmış bellek", "Compressed memory")),
        "dwm" => win(say!("Pencere yöneticisi", "Window manager")),
        "csrss" | "wininit" | "winlogon" | "services" | "smss" => win(say!("Windows oturumu", "Windows session")),
        "msmpeng" | "nissrv" | "securityhealthservice" => win(say!("Windows Güvenliği", "Windows Security")),
        "searchindexer" | "searchhost" | "searchprotocolhost" => win(say!("Windows araması", "Windows search")),
        "startmenuexperiencehost" => win(say!("Başlat menüsü", "Start menu")),
        "shellexperiencehost" | "sihost" => win(say!("Windows kabuğu", "Windows shell")),
        "textinputhost" => win(say!("Windows klavyesi", "Windows keyboard")),
        "runtimebroker" => win(say!("Uygulama izinleri", "App permissions")),
        "taskhostw" => win(say!("Windows görevleri", "Windows tasks")),
        "wmiprvse" => win(say!("Windows yönetimi", "Windows management")),
        "audiodg" => win(say!("Windows sesi", "Windows audio")),
        "tiworker" | "trustedinstaller" | "mousocoreworker" => win("Windows Update"),
        "conhost" => win(say!("Konsol penceresi", "Console window")),
        "explorer" => app(say!("Windows Gezgini", "Windows Explorer")),
        "taskmgr" => app(say!("Görev Yöneticisi", "Task Manager")),
        "phoneexperiencehost" => app(say!("Telefon Bağlantısı", "Phone Link")),
        "crossdeviceservice" | "crossdeviceresume" => win(say!("Cihazlar arası hizmet", "Cross-device service")),
        "googleplaygamesservices" => app("Google Play Games"),
        "nvcontainer" | "nvdisplay.container" => app("NVIDIA"),
        "msedge" => app("Microsoft Edge"),
        "msedgewebview2" => app("Edge WebView2"),
        "code" => app("VS Code"),
        "whatsapp.root" => app("WhatsApp"),
        "winword" => app("Word"),
        "powerpnt" => app("PowerPoint"),
        "olk" => app("Outlook"),
        "ms-teams" => app("Teams"),
        _ => None,
    }
}

/// One row of the list as the page draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct TopRow {
    pub name: String,
    /// The program to take the icon of; `None` for a part of Windows.
    pub pid: Option<u32>,
    /// The number the list is sorted by, and the other one: "%1,5" and "312 MB".
    pub value: String,
    pub other: String,
    /// Length of the row's bar against the longest, 0..=1.
    pub bar: f32,
}

/// The biggest by CPU or by memory (ties by memory).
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
            let (name, windows) = match known(&g.name) {
                Some((n, w)) => (n.to_string(), w),
                None => {
                    let mut c = g.name.chars();
                    let first: String = c.next().map(|f| f.to_uppercase().collect()).unwrap_or_default();
                    (format!("{first}{}", c.as_str()), false)
                }
            };
            let cpu = if g.cpu_known { crate::lang::percent(dec(g.cpu, 1)) } else { "—".into() };
            let (value, other) = if by_mem { (fmt_bytes(g.mem), cpu) } else { (cpu, fmt_bytes(g.mem)) };
            TopRow { name, pid: (!windows).then_some(g.pid), value, other, bar: (key(g) / mx).max(0.0) as f32 }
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
            uptime_s: 3700,
            mem_used: 9 * 1_073_741_824 + 322_122_547,
            mem_total: 16 * 1_073_741_824,
            ..Default::default()
        };
        assert_eq!(cpu_sub(&s), "1 sa 1 dk açık");
        assert_eq!(mem_sub(&s), "9,3 / 16 GB");
    }

    #[test]
    fn drives_as_explorer_counts() {
        // a "500 GB" drive with 22.1 billion bytes free: Explorer says 464 GB and 20,6 GB
        let d = Drive { name: "C:".into(), total: 498_915_909_632, free: 22_148_526_080 };
        assert_eq!((d.free_text().as_str(), d.sub().as_str()), ("21 GB boş", "465 GB · %96 dolu"));
        assert!(d.full() && !Drive { free: 60_000_000_000, ..d }.full());
        assert_eq!(fmt_disk(2_000_398_934_016), "1,8 TB");
        assert_eq!(fmt_disk(9 * 1_073_741_824 + 500_000_000), "9,5 GB");
        assert_eq!(Drive::default().used_frac(), 0.0);
    }

    #[test]
    fn history_is_what_was_watched() {
        let mut h = History::default();
        let s = Stats { cpu: 30.0, mem_used: 1, mem_total: 4, down: 10.0, ..Default::default() };
        h.push(&s);
        assert_eq!((h.cpu.as_slice(), h.mem.as_slice()), (&[30.0][..], &[25.0][..]));
        assert_eq!((h.net_peak(), h.net_max()), (10.0, 1e4));
        for _ in 0..HIST_LEN {
            h.push(&Stats { cpu: 60.0, up: 80_000.0, ..s });
        }
        assert_eq!((h.cpu.len(), h.cpu[0]), (HIST_LEN, 60.0));
        assert_eq!((h.net_peak(), h.net_max()), (80_000.0, 80_000.0));
    }

    #[test]
    fn spark_path_shape() {
        // two seconds: the last two places of the chart
        let (line, area) = spark_paths(&[0.0, 100.0], 100.0, (390.0, 100.0));
        assert_eq!(line, "M380.0 98.0C385.0 98.0 385.0 2.0 390.0 2.0");
        assert_eq!(area, "M380.0 98.0C385.0 98.0 385.0 2.0 390.0 2.0L390 100L380.0 100Z");
        // values over the top are clamped, a full chart starts at the left edge
        assert!(spark_paths(&[200.0; HIST_LEN], 100.0, CHART).0.starts_with("M0.0 2.0C"));
        assert_eq!(spark_paths(&[1.0], 100.0, CHART).0, "");
    }

    #[test]
    fn processes_group_and_rank() {
        let p = |n: &str, mem, time| Proc { name: n.into(), pid: 7, mem, time };
        let mut prev = None;
        let list = [p("chrome", 100, 10_000_000), p("Chrome", 50, 10_000_000), p("code", 400, 0)];
        let g = group_procs(&list, 1000, 2, &mut prev);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].mem, g[0].cpu, g[0].cpu_known), (150, 0.0, false));
        // the first reading has no share to show yet
        assert_eq!(top_rows(&g, false)[0].value, "—");
        // one second later chrome used 1 s more processor time on 2 cores: 50 %
        let list = [p("chrome", 100, 15_000_000), p("chrome", 50, 15_000_000), p("code", 400, 0), p("svchost", 90, 0)];
        let g = group_procs(&list, 2000, 2, &mut prev);
        assert!((g[0].cpu - 50.0).abs() < 1e-9);
        let rows = top_rows(&g, false);
        assert_eq!((rows[0].name.as_str(), rows[0].value.as_str(), rows[0].other.as_str()), ("Chrome", "%50,0", "150 B"));
        assert_eq!((rows[0].bar, rows[0].pid), (1.0, Some(7)));
        assert_eq!((rows[1].name.as_str(), rows[1].bar), ("VS Code", 0.0));
        assert_eq!((rows[2].name.as_str(), rows[2].pid), ("Windows hizmetleri", None));
        let rows = top_rows(&g, true);
        assert_eq!((rows[0].name.as_str(), rows[0].value.as_str(), rows[0].other.as_str()), ("VS Code", "400 B", "%0,0"));
    }
}
