//! Timer and stopwatch logic. Translation of app.js "timer + stopwatch" (~944-1010, `vTimer`
//! parser at ~1035). Time is always passed in (`now_ms` = `Date.now()`), nothing here reads a clock
//! and nothing plays sounds, shows notifications or saves: those side effects are returned/left to
//! the caller.

use crate::js::{clamp, js_number, js_round, trim};
use adacik_core::{say, sayf};

/// Milliseconds the "done" state stays before it resets to the full duration (`timerFinish`'s
/// `setTimeout(..., 6000)`). The caller schedules one shot and then calls [`Timer::clear_done`].
pub const DONE_HOLD_MS: u64 = 6000;

/// app.js `T`. `dur`/`left` are seconds, `end` is an absolute time in ms while running.
#[derive(Debug, Clone, PartialEq)]
pub struct Timer {
    pub dur: f64,
    pub left: f64,
    pub running: bool,
    pub end: f64,
    pub done: bool,
    pub label: String,
    pub sound: bool,
    pub notify: bool,
    pub repeat: bool,
}

impl Default for Timer {
    /// The reference's initial `T` (25 minutes, sound and notification on).
    fn default() -> Self {
        Timer {
            dur: 1500.0,
            left: 1500.0,
            running: false,
            end: 0.0,
            done: false,
            label: String::new(),
            sound: true,
            notify: true,
            repeat: false,
        }
    }
}

/// What `timerFinish` would do besides changing state; the UI performs these.
#[derive(Debug, Clone, PartialEq)]
pub struct Finish {
    /// `T.label || 'Zamanlayıcı'`.
    pub name: String,
    /// Play the chime (`T.sound`).
    pub chime: bool,
    /// Show a notification with `name` and `body` (`T.notify`).
    pub notify: bool,
    /// Notification body: `fmtT(T.dur) + ' doldu.'`.
    pub body: String,
    /// Toast text: "<name>: süre doldu" or "<name>: süre doldu, yeniden başladı".
    pub toast: String,
    /// `T.repeat`: the timer restarted by itself (no "done" state).
    pub restarted: bool,
}

impl Timer {
    /// Settings subset that `saveTimer` persists (`S.settings.timer`): dur, label, sound, notify, repeat.
    /// Loading is `Object.assign(T, saved); T.left = T.dur`.
    pub fn from_saved(dur: f64, label: &str, sound: bool, notify: bool, repeat: bool) -> Timer {
        Timer { dur, left: dur, label: label.to_string(), sound, notify, repeat, ..Timer::default() }
    }

    /// `timerStart()`.
    pub fn start(&mut self, now_ms: f64) {
        if self.left <= 0.0 {
            self.left = self.dur;
        }
        self.end = now_ms + self.left * 1000.0;
        self.running = true;
        self.done = false;
    }

    /// `timerPause()`.
    pub fn pause(&mut self, now_ms: f64) {
        self.left = 0.0f64.max((self.end - now_ms) / 1000.0);
        self.running = false;
    }

    /// `timerReset()`.
    pub fn reset(&mut self) {
        self.running = false;
        self.done = false;
        self.left = self.dur;
    }

    /// `timerSet(sec)`: 5 s .. 24 h. The caller persists afterwards (`saveTimer`).
    pub fn set(&mut self, sec: f64) {
        self.dur = clamp(js_round(sec), 5.0, 24.0 * 3600.0);
        if !self.running {
            self.left = self.dur;
        }
        self.done = false;
    }

    /// Play/pause button (`if (T.running) timerPause(); else timerStart();`).
    pub fn toggle(&mut self, now_ms: f64) {
        if self.running { self.pause(now_ms) } else { self.start(now_ms) }
    }

    /// Island tile +/-5 min buttons (`d` = +300 or -300 seconds).
    pub fn adjust_tile(&mut self, d: f64) {
        if self.running {
            self.move_end(d);
            self.dur = clamp(self.dur + d, 60.0, 86400.0);
        } else {
            self.set(self.dur + d);
        }
    }

    /// Moves the end by `d` seconds, within 1 s .. 24 h from now. The end follows the capped time
    /// left; the reference moved it by the full `d`, so past the cap the two came apart.
    fn move_end(&mut self, d: f64) {
        let left = clamp(self.left + d, 1.0, 86400.0);
        self.end += (left - self.left) * 1000.0;
        self.left = left;
    }

    /// Timer page +/-1 min buttons (`d` = +60 or -60 seconds). Its floor is 5 s, the tile's 1 min,
    /// as in the reference.
    pub fn adjust_page(&mut self, d: f64) {
        if self.running {
            self.move_end(d);
            self.dur = clamp(self.dur + d, 5.0, 86400.0);
        } else {
            self.set(self.dur + d);
        }
    }

    /// "+1 dk" on the island's card: more time, for a countdown that is paused as well (the page's
    /// buttons would set that one back to its full time).
    pub fn extend(&mut self, d: f64) {
        if self.running {
            self.adjust_page(d);
        } else if self.paused() {
            self.left = clamp(self.left + d, 1.0, 86400.0);
            self.dur = clamp(self.dur + d, 5.0, 86400.0);
        }
    }

    /// Stopped on the way.
    pub fn paused(&self) -> bool {
        !self.running && !self.done && self.left > 0.0 && self.left < self.dur
    }

    /// Typed duration (`bt.onchange`): returns false when it cannot be understood ("Süre anlaşılamadı").
    pub fn set_from_text(&mut self, text: &str) -> bool {
        match parse_duration(text) {
            Some(s) if s > 0.0 => {
                self.reset();
                self.set(s);
                true
            }
            _ => false,
        }
    }

    /// `timerTick()` state part: refreshes `left` and finishes when it reaches 0.
    pub fn tick(&mut self, now_ms: f64) -> Option<Finish> {
        if self.running {
            self.left = 0.0f64.max((self.end - now_ms) / 1000.0);
            if self.left <= 0.0 {
                return Some(self.finish(now_ms));
            }
        }
        None
    }

    /// `timerFinish()`.
    fn finish(&mut self, now_ms: f64) -> Finish {
        let name = if self.label.is_empty() { say!("Zamanlayıcı", "Timer").to_string() } else { self.label.clone() };
        let mut f = Finish {
            chime: self.sound,
            notify: self.notify,
            body: format!("{} doldu.", fmt_t(self.dur)),
            toast: String::new(),
            restarted: self.repeat,
            name,
        };
        if self.repeat {
            self.end = now_ms + self.dur * 1000.0;
            self.left = self.dur;
            f.toast = sayf!("{}: süre doldu, yeniden başladı", "{}: time is up, started again", f.name);
        } else {
            self.running = false;
            self.done = true;
            self.left = 0.0;
            f.toast = sayf!("{}: süre doldu", "{}: time is up", f.name);
        }
        f
    }

    /// The delayed callback of `timerFinish` ([`DONE_HOLD_MS`] after finishing): leaves the "done"
    /// state and shows the full duration again. No-op if the user already did something else.
    pub fn clear_done(&mut self) {
        if !self.done {
            return;
        }
        self.done = false;
        self.left = self.dur;
    }
}

fn pad2(n: f64) -> String {
    format!("{:0>2}", num_str(n))
}

fn num_str(n: f64) -> String {
    if n.is_nan() { "NaN".into() } else { format!("{n}") }
}

/// app.js `fmtT(s)`: "m:ss" or "h:mm:ss" (rounds up, never negative).
pub fn fmt_t(s: f64) -> String {
    let s = 0.0f64.max(s.ceil());
    if s.is_nan() {
        return "NaN:NaN".into();
    }
    let h = (s / 3600.0).floor();
    let m = (s % 3600.0 / 60.0).floor();
    let x = s % 60.0;
    let head = if h != 0.0 { format!("{}:{}", num_str(h), pad2(m)) } else { num_str(m) };
    format!("{head}:{}", pad2(x))
}

/// "12:58’de": a time of day with the ending it is read with ("on iki elli sekizde").
pub fn at_time(h: u8, m: u8) -> String {
    if adacik_core::lang::english() {
        return format!("{h:02}:{m:02}");
    }
    // The last number that is spoken; a full hour has no minutes.
    let n = if m == 0 { h } else { m };
    let end = match (n / 10, n % 10) {
        (4, 0) => "ta",
        (0 | 1 | 3, 0) | (_, 6 | 9) => "da",
        (_, 3..=5) => "te",
        _ => "de",
    };
    format!("{h:02}:{m:02}’{end}")
}

/// app.js `fmtSW(ms)`: "mm:ss,cc" (centiseconds, minutes keep counting past 59).
pub fn fmt_sw(ms: f64) -> String {
    let t = (ms / 10.0).floor();
    format!(
        "{}:{}{}{}",
        pad2((t / 6000.0).floor()),
        pad2((t / 100.0).floor() % 60.0),
        adacik_core::lang::point(),
        pad2(t % 100.0)
    )
}

/// vTimer `parse`: "25" = 25 minutes, "1:30" = 1 min 30 s, "1:00:00" = one hour; a comma works as
/// decimal point ("1,5" = 90 s). `None` when not understood. Quirk kept: empty parts count as 0
/// ("1::2" = 1 h 2 s) because JS `Number('')` is 0.
/// Also with units: "10 dk", "1 saat 30 dk", "1,5 saat", "yarım saat".
pub fn parse_duration(input: &str) -> Option<f64> {
    if let Some(s) = with_units(input) {
        return Some(s);
    }
    let v = trim(input).replacen(',', ".", 1);
    let b = v.as_bytes();
    // /^\d+(\.\d+)?$/
    let int_end = b.iter().take_while(|c| c.is_ascii_digit()).count();
    let plain = int_end > 0
        && (int_end == b.len() || (b[int_end] == b'.' && int_end + 1 < b.len() && b[int_end + 1..].iter().all(|c| c.is_ascii_digit())));
    if plain {
        return Some(v.parse::<f64>().ok()? * 60.0);
    }
    let p: Vec<f64> = v.split(':').map(js_number).collect();
    if v.is_empty() || p.iter().any(|x| x.is_nan()) {
        return None;
    }
    match p.len() {
        3 => Some(p[0] * 3600.0 + p[1] * 60.0 + p[2]),
        2 => Some(p[0] * 60.0 + p[1]),
        _ => None,
    }
}

/// "1 saat 30 dk" in seconds: numbers each followed by a unit, no unit twice.
fn with_units(input: &str) -> Option<f64> {
    let s = adacik_core::clips::lower_tr(input);
    let mut words: Vec<String> = Vec::new();
    // "10dk" is two words as well.
    for w in s.split_whitespace() {
        let cut = w.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ','))).unwrap_or(w.len());
        let mut rest = w;
        if cut > 0 {
            words.push(w[..cut].replace(',', "."));
            rest = &w[cut..];
        }
        // "1sa5dk"
        while let Some(d) = rest.find(|c: char| c.is_ascii_digit()) {
            words.push(rest[..d].to_string());
            rest = &rest[d..];
            let e = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            words.push(rest[..e].to_string());
            rest = &rest[e..];
        }
        if !rest.is_empty() {
            words.push(rest.to_string());
        }
    }
    let mut it = words.iter().map(String::as_str).peekable();
    let (mut total, mut seen) = (0.0, Vec::new());
    while let Some(w) = it.next() {
        let mut n = match w {
            "yarım" | "yarim" => 0.5,
            w if w.starts_with(|c: char| c.is_ascii_digit()) => w.parse::<f64>().ok()?,
            _ => return None,
        };
        if n >= 1.0 && it.next_if(|w| matches!(*w, "buçuk" | "bucuk")).is_some() {
            n += 0.5;
        }
        let unit = match it.next()? {
            "saat" | "sa" | "h" | "hour" | "hours" | "hr" | "hrs" => 3600.0,
            "dakika" | "dk" | "dak" | "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "saniye" | "sn" | "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            _ => return None,
        };
        if seen.contains(&(unit as u32)) {
            return None;
        }
        seen.push(unit as u32);
        total += n * unit;
    }
    (!seen.is_empty()).then_some(total)
}

/// app.js `SW`: stopwatch state. `acc` is accumulated ms, `start` the ms timestamp of the last start.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stopwatch {
    pub running: bool,
    pub start: f64,
    pub acc: f64,
    /// Lap times (total ms), newest first.
    pub laps: Vec<f64>,
}

impl Stopwatch {
    /// `swTime()`.
    pub fn time(&self, now_ms: f64) -> f64 {
        self.acc + if self.running { now_ms - self.start } else { 0.0 }
    }

    /// Start/stop button.
    pub fn toggle(&mut self, now_ms: f64) {
        if self.running {
            self.acc += now_ms - self.start;
            self.running = false;
        } else {
            self.start = now_ms;
            self.running = true;
        }
    }

    /// "Tur" button (only while running).
    pub fn lap(&mut self, now_ms: f64) {
        if self.running {
            let t = self.time(now_ms);
            self.laps.insert(0, t);
        }
    }

    /// Reset button.
    pub fn reset(&mut self) {
        self.running = false;
        self.acc = 0.0;
        self.laps.clear();
    }

    /// Lap row i (0 = newest): (lap number, split since previous lap in ms, total ms).
    pub fn lap_row(&self, i: usize) -> (usize, f64, f64) {
        let l = self.laps[i];
        (self.laps.len() - i, l - self.laps.get(i + 1).copied().unwrap_or(0.0), l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(fmt_t(1500.0), "25:00");
        assert_eq!(fmt_t(59.2), "1:00"); // rounds up
        assert_eq!(fmt_t(3725.0), "1:02:05");
        assert_eq!(fmt_t(0.0), "0:00");
        assert_eq!(fmt_t(-5.0), "0:00");
        assert_eq!(fmt_t(86400.0), "24:00:00");
        assert_eq!(fmt_sw(0.0), "00:00,00");
        assert_eq!(fmt_sw(61_230.0), "01:01,23");
        assert_eq!(fmt_sw(6_000_000.0), "100:00,00");
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_duration("25"), Some(1500.0));
        assert_eq!(parse_duration(" 1,5 "), Some(90.0));
        assert_eq!(parse_duration("1:30"), Some(90.0));
        assert_eq!(parse_duration("1:00:00"), Some(3600.0));
        assert_eq!(parse_duration("0:45"), Some(45.0));
        assert_eq!(parse_duration("1::2"), Some(3602.0));
        assert_eq!(parse_duration("abc"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("1:2:3:4"), None);
        assert_eq!(parse_duration("1e3"), None); // single part that is not plain digits
        assert_eq!(parse_duration("1:x"), None);
    }

    #[test]
    fn durations_with_units() {
        for (t, s) in [
            ("10 dk", 600.0),
            ("10dk", 600.0),
            ("90 sn", 90.0),
            ("1 saat", 3600.0),
            ("1 Saat 30 Dakika", 5400.0),
            ("1sa 5dk 10sn", 3910.0),
            ("1,5 saat", 5400.0),
            ("1 buçuk saat", 5400.0),
            ("2 bucuk dakika", 150.0),
            ("yarım saat", 1800.0),
            ("45 saniye", 45.0),
            ("1h 20m", 4800.0),
        ] {
            assert_eq!(parse_duration(t), Some(s), "{t}");
        }
        for t in ["dk", "10 elma", "10 dk 5", "saat 10", "1 saat saat", "-5 dk", "yarım", "buçuk saat"] {
            assert_eq!(parse_duration(t), None, "{t}");
        }
    }

    /// The +5 / +1 min buttons of a running timer stop at the 24 hours a timer can have.
    #[test]
    fn a_running_timer_stays_within_a_day() {
        let mut t = Timer::from_saved(86_000.0, "", false, false, false);
        t.start(0.0);
        for _ in 0..50 {
            t.adjust_tile(300.0);
            t.adjust_page(60.0);
        }
        assert_eq!((t.left, t.dur, t.end), (86_400.0, 86_400.0, 86_400_000.0));
        t.tick(1000.0);
        assert_eq!(t.left, 86_399.0);
    }

    #[test]
    fn start_pause_finish() {
        let mut t = Timer::from_saved(10.0, "Çay", true, true, false);
        t.start(1000.0);
        assert!(t.running && t.end == 11_000.0);
        assert!(t.tick(4000.0).is_none());
        assert_eq!(t.left, 7.0);
        t.pause(5000.0);
        assert_eq!((t.running, t.left), (false, 6.0));
        t.start(10_000.0);
        let f = t.tick(16_000.0).expect("finished");
        assert_eq!(f.toast, "Çay: süre doldu");
        assert_eq!(f.body, "0:10 doldu.");
        assert!(f.chime && f.notify && !f.restarted);
        assert!(t.done && !t.running && t.left == 0.0);
        t.clear_done();
        assert!(!t.done);
        assert_eq!(t.left, 10.0);
    }

    #[test]
    fn more_time_for_a_paused_countdown() {
        let mut t = Timer::from_saved(600.0, "", false, false, false);
        assert!(!t.paused());
        t.extend(60.0); // nothing is on its way yet
        assert_eq!(t.left, 600.0);
        t.start(0.0);
        t.pause(200_000.0);
        assert!(t.paused());
        t.extend(60.0);
        assert_eq!((t.left, t.dur), (460.0, 660.0));
        t.start(0.0);
        t.extend(300.0);
        assert_eq!((t.left, t.end), (760.0, 760_000.0));
        t.tick(760_000.0);
        assert!(t.done && !t.paused());
    }

    #[test]
    fn endings_of_times() {
        for (h, m, s) in [
            (12, 58, "12:58’de"),
            (9, 5, "09:05’te"),
            (13, 0, "13:00’te"),
            (20, 0, "20:00’de"),
            (0, 0, "00:00’da"),
            (10, 0, "10:00’da"),
            (7, 30, "07:30’da"),
            (7, 40, "07:40’ta"),
            (7, 50, "07:50’de"),
            (7, 46, "07:46’da"),
            (7, 41, "07:41’de"),
            (7, 9, "07:09’da"),
        ] {
            assert_eq!(at_time(h, m), s);
        }
    }

    #[test]
    fn repeat_restarts() {
        let mut t = Timer::from_saved(60.0, "", false, false, true);
        t.start(0.0);
        let f = t.tick(60_000.0).unwrap();
        assert_eq!(f.toast, "Zamanlayıcı: süre doldu, yeniden başladı");
        assert!(t.running && !t.done);
        assert_eq!((t.left, t.end), (60.0, 120_000.0));
    }

    #[test]
    fn set_and_adjust() {
        let mut t = Timer::default();
        t.set(2.0);
        assert_eq!(t.dur, 5.0);
        t.set(1e9);
        assert_eq!(t.dur, 86400.0);
        t.set(90.4);
        assert_eq!((t.dur, t.left), (90.0, 90.0));
        t.adjust_tile(300.0);
        assert_eq!(t.dur, 390.0);
        t.start(0.0);
        t.adjust_tile(-300.0);
        assert_eq!((t.dur, t.left, t.end), (90.0, 90.0, 90_000.0));
        t.adjust_page(-1000.0);
        assert_eq!((t.dur, t.left), (5.0, 1.0));
        assert!(t.set_from_text("1:30"));
        assert!(!t.running);
        assert_eq!(t.dur, 90.0);
        assert!(!t.set_from_text("nope"));
        assert!(!t.set_from_text("0"));
    }

    #[test]
    fn stopwatch() {
        let mut s = Stopwatch::default();
        s.lap(5.0);
        assert!(s.laps.is_empty());
        s.toggle(1000.0);
        s.lap(2500.0);
        s.lap(4000.0);
        assert_eq!(s.laps, vec![3000.0, 1500.0]);
        assert_eq!(s.lap_row(0), (2, 1500.0, 3000.0));
        assert_eq!(s.lap_row(1), (1, 1500.0, 1500.0));
        s.toggle(5000.0);
        assert_eq!(s.time(99_999.0), 4000.0);
        s.reset();
        assert_eq!((s.acc, s.laps.len(), s.running), (0.0, 0, false));
    }
}
