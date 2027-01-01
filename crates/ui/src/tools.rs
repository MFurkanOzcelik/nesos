//! The tool pages (Aşama 4): calculator, text tools, colour picker, timer + stopwatch, QR, plus
//! the timer tile and the closed island's countdown pill.
//!
//! The logic lives in `adacik-tools` (translated from app.js and tested there); this module only
//! moves values between it, the Slint globals and the state file. Saved like Electron:
//! `calcHist` and `colors` are top-level keys (`Command::Patch`), `settings.timer`,
//! `settings.qr` and `settings.rad` belong to the typed settings and go out with them
//! (`Command::SaveSettings`), so a later settings save never writes an old copy back.
//!
//! Timing: the countdown wakes the UI thread once per displayed second only while its time is on
//! screen (the bubble beside the island, home tile, timer page), and otherwise once, when it runs out. The
//! stopwatch's centiseconds and the "done" shake ride on the 30 fps Ticker, which runs only while
//! one of them is visible. Nothing runs while nothing is going on.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::event::{Command, NotifRequest, Patch};
use adacik_core::settings::Settings;
use adacik_tools::calc::{self, CalcHistEntry, HIST_MAX};
use adacik_tools::color::{self, COLORS_MAX};
use adacik_tools::qr::{self, QrError, QrOpts};
use adacik_tools::text::{self, TextTool as Transform};
use adacik_tools::timer::{self, DONE_HOLD_MS, Finish, Stopwatch, Timer};
use serde_json::{Map, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{
    Calc, CalcEdit, CalcRow, Colors, Ctx, Island, Keyb, LapRow, Qr, Swatch, TextTool, Theme, Tmr,
    now_ms, with_ctx,
};
use adacik_core::{say, sayf};

/// A timer wake-up lands this long after the second boundary, so a shot firing a hair early
/// (timer resolution ~15.6 ms) still reads the new second.
const TM_SLACK_MS: f64 = 20.0;
/// tshake .5s x 4.
const SHAKE: Duration = Duration::from_millis(2000);
/// toast(): on screen for 1.7 s.
const TOAST: Duration = Duration::from_millis(1700);
/// QR text / label re-render (app.js `setTimeout(render, 90)`).
const QR_DEBOUNCE: Duration = Duration::from_millis(90);
/// The island hides before the screen is frozen for the colour picker (Electron faded it out and
/// waited 180 ms); hiding is immediate, DWM needs a frame or two.
const PICK_HIDE: Duration = Duration::from_millis(120);
/// After picking, the panel closes unless the cursor came back (app.js doPick: 1200 ms).
const PICK_CLOSE: Duration = Duration::from_millis(1200);
/// `maxlength` of the timer label and the QR label fields.
const TIMER_LABEL_MAX: usize = 28;
const QR_LABEL_MAX: usize = 40;

/// What the state file holds for the tools besides the settings.
#[derive(Default)]
pub struct ToolsInit {
    pub calc_hist: Vec<CalcHistEntry>,
    pub colors: Vec<String>,
}

/// Reads `calcHist` and `colors` from the state file's top-level keys (`S.calcHist`,
/// `S.colors`). A stored `null` value (JSON of NaN / Infinity) comes back as NaN.
pub fn tools_state(extra: &Map<String, Value>) -> ToolsInit {
    let calc_hist = match extra.get("calcHist") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                let o = v.as_object()?;
                let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                Some(CalcHistEntry { e: s("e"), r: s("r"), v: o.get("v").and_then(Value::as_f64).unwrap_or(f64::NAN) })
            })
            .take(HIST_MAX)
            .collect(),
        _ => Vec::new(),
    };
    let colors = match extra.get("colors") {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).take(COLORS_MAX).collect(),
        _ => Vec::new(),
    };
    ToolsInit { calc_hist, colors }
}

/// A number as JS `JSON.stringify` writes it: whole numbers without ".0", NaN/Infinity as null.
fn num(v: f64) -> Value {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e15 {
        Value::from(v as i64)
    } else {
        Value::from(v)
    }
}

/// `Object.assign(T, S.settings.timer || {}); T.left = T.dur`.
fn timer_from(s: &Settings) -> Timer {
    let mut t = Timer::default();
    if let Some(Value::Object(o)) = &s.timer {
        if let Some(d) = o.get("dur").and_then(Value::as_f64) {
            t.dur = d;
        }
        if let Some(l) = o.get("label").and_then(Value::as_str) {
            t.label = l.to_string();
        }
        let flag = |k: &str, d: bool| o.get(k).and_then(Value::as_bool).unwrap_or(d);
        t.sound = flag("sound", t.sound);
        t.notify = flag("notify", t.notify);
        t.repeat = flag("repeat", t.repeat);
    }
    t.left = t.dur;
    t
}

/// `qrOpts()`: the defaults overlaid with `S.settings.qr`.
fn qr_from(s: &Settings) -> QrOpts {
    let mut o = QrOpts::default();
    if let Some(Value::Object(m)) = &s.qr {
        for (k, v) in m {
            if let Some(v) = v.as_str() {
                o.set(k, v);
            }
        }
    }
    o
}

/// The first `max` characters (an `<input maxlength>`).
fn cap(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

pub(crate) struct Tools {
    calc_hist: Vec<CalcHistEntry>,
    ans: f64,
    /// The calculator field as last reported (DEG/RAD re-evaluates it).
    calc_input: String,
    colors: Vec<String>,
    t: Timer,
    sw: Stopwatch,
    /// app.js `tMode === 'sw'`: the timer page shows the stopwatch.
    sw_page: bool,
    qr: QrOpts,
    /// `QR.text`: kept for the session, not saved.
    /// The chosen kind and what was typed for each (qr::payload). Only in memory: a Wi-Fi
    /// password goes nowhere but into the code.
    qr_kind: i32,
    qr_in: [String; qr::FIELDS],
    shake_at: Option<Instant>,
    /// The text page's field; `text_mine`: written or changed there, so it stays for the session.
    text: String,
    text_mine: bool,
    text_undo: Vec<String>,
}

impl Tools {
    pub(crate) fn new(init: ToolsInit, s: &Settings) -> Tools {
        Tools {
            ans: calc::initial_ans(&init.calc_hist),
            calc_hist: init.calc_hist,
            calc_input: String::new(),
            colors: init.colors,
            t: timer_from(s),
            sw: Stopwatch::default(),
            sw_page: false,
            qr: qr_from(s),
            qr_kind: 0,
            qr_in: Default::default(),
            shake_at: None,
            text: String::new(),
            text_mine: false,
            text_undo: Vec::new(),
        }
    }
}

/// Byte offset `i` moved back onto a character boundary of `s` (and into it).
fn boundary(s: &str, i: i32) -> usize {
    let mut i = (i.max(0) as usize).min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// A keypad key (vCalc `ins` / AC / ⌫) applied to the field: new text and caret.
fn calc_key(key: &str, text: &str, cur: i32, anc: i32) -> (String, usize) {
    let (a, b) = {
        let (x, y) = (boundary(text, cur), boundary(text, anc));
        (x.min(y), x.max(y))
    };
    match key {
        "AC" => (String::new(), 0),
        // The reference deletes the character before the selection start, selection or not.
        "BS" => match text[..a].chars().next_back() {
            Some(c) => {
                let at = a - c.len_utf8();
                (format!("{}{}", &text[..at], &text[a..]), at)
            }
            None => (text.to_string(), a),
        },
        k => (format!("{}{k}{}", &text[..a], &text[b..]), a + k.len()),
    }
}

/// Windows' line ends as plain ones.
fn lines(t: &str) -> String {
    t.replace("\r\n", "\n")
}

impl Ctx {
    fn ui_handle(&self) -> Option<Island> {
        self.ui.upgrade()
    }

    /// Settings changed by a tool page: written by the saver, nothing else to re-apply.
    pub(crate) fn save_settings(&self) {
        let snapshot = Box::new(self.settings.borrow().clone());
        // Err only when the saver is gone, i.e. the app is shutting down.
        let _ = self.commands.send(Command::SaveSettings(snapshot));
    }

    pub(crate) fn clipboard_put(&self, text: &str) {
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_clipboard_text(hwnd, text);
        }
    }

    /// app.js `toast(t)`.
    pub(crate) fn toast(&self, text: &str) {
        let Some(ui) = self.ui_handle() else { return };
        self.toast_up.set(true);
        self.fit_window(&ui);
        ui.set_toast_text(text.into());
        ui.set_toast_show(true);
        self.update_region();
        self.toast_timer.start(slint::TimerMode::SingleShot, TOAST, || {
            with_ctx(|ctx| {
                ctx.toast_up.set(false);
                if let Some(ui) = ctx.ui.upgrade() {
                    ui.set_toast_show(false);
                    ctx.fit_window(&ui);
                }
                ctx.update_region();
            });
        });
    }

    /// A page was opened (`VIEWS[name](view)`).
    pub(crate) fn enter_tool_page(&self, ui: &Island, view: &str) {
        match view {
            "calc" => {
                {
                    let mut tl = self.tl.borrow_mut();
                    // vCalc: `let ans = S.calcHist[0]?.v || 0`, the field starts empty.
                    tl.ans = calc::initial_ans(&tl.calc_hist);
                    tl.calc_input.clear();
                }
                let g = ui.global::<Calc>();
                g.set_rad(self.settings.borrow().rad);
                g.set_result("0".into());
                g.set_ok(false);
                self.paint_calc_hist();
            }
            "text" => self.text_enter(ui),
            "pick" => self.paint_colors(),
            "timer" => {
                self.tm_paint();
                self.tm_paint_laps();
            }
            "qr" => {
                let g = ui.global::<Qr>();
                {
                    let tl = self.tl.borrow();
                    g.set_kind(tl.qr_kind);
                    g.set_label(tl.qr.label.as_str().into());
                }
                self.qr_fields(ui);
                self.paint_qr_opts();
                self.qr_render();
            }
            _ => {}
        }
        self.tm_schedule();
    }

    /// Leaving a page drops what it built: models, the QR image.
    pub(crate) fn leave_tool_pages(&self, ui: &Island) {
        ui.global::<Calc>().set_hist(ModelRc::default());
        ui.global::<Colors>().set_list(ModelRc::default());
        ui.global::<Tmr>().set_laps(ModelRc::default());
        let q = ui.global::<Qr>();
        q.set_img(slint::Image::default());
        q.set_state(0);
        self.qr_timer.stop();
        let t = ui.global::<TextTool>();
        t.set_text(SharedString::new());
        {
            let mut tl = self.tl.borrow_mut();
            tl.text_undo = Vec::new();
            // What was only looked at comes from the clipboard again; what was written stays.
            if !tl.text_mine {
                tl.text = String::new();
            }
        }
    }

    // ---------- calculator (vCalc) ----------

    fn paint_calc_hist(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let rows: Vec<CalcRow> = self
            .tl
            .borrow()
            .calc_hist
            .iter()
            .map(|h| CalcRow { e: h.e.as_str().into(), r: h.r.as_str().into() })
            .collect();
        ui.global::<Calc>().set_hist(ModelRc::new(VecModel::from(rows)));
    }

    fn calc_live(&self, text: &str) {
        let Some(ui) = self.ui_handle() else { return };
        let deg = !self.settings.borrow().rad;
        let ans = {
            let mut tl = self.tl.borrow_mut();
            tl.calc_input = text.to_string();
            tl.ans
        };
        let (out, ok) = calc::live_text(text, deg, ans);
        let g = ui.global::<Calc>();
        g.set_result(out.into());
        g.set_ok(ok);
    }

    fn calc_commit(&self, text: &str) -> SharedString {
        let Some(ui) = self.ui_handle() else { return text.into() };
        let deg = !self.settings.borrow().rad;
        let r = {
            let mut tl = self.tl.borrow_mut();
            let ans = tl.ans;
            calc::commit(&mut tl.calc_hist, text, deg, ans)
        };
        let g = ui.global::<Calc>();
        match r {
            Ok(Some(c)) => {
                {
                    let mut tl = self.tl.borrow_mut();
                    tl.ans = c.ans;
                    tl.calc_input.clear();
                }
                g.set_result(c.text.into());
                g.set_ok(true);
                self.save_calc_hist();
                self.paint_calc_hist();
                self.clipboard_put(&c.clipboard);
                SharedString::new()
            }
            Ok(None) => text.into(),
            Err(_) => {
                g.set_result(say!("Hata", "Error").into());
                g.set_ok(false);
                text.into()
            }
        }
    }

    fn save_calc_hist(&self) {
        let v: Vec<Value> = self
            .tl
            .borrow()
            .calc_hist
            .iter()
            .map(|h| {
                let mut o = Map::new();
                o.insert("e".into(), h.e.clone().into());
                o.insert("r".into(), h.r.clone().into());
                o.insert("v".into(), num(h.v));
                Value::Object(o)
            })
            .collect();
        self.save(Patch::Set { key: "calcHist".into(), value: Value::Array(v) });
    }

    fn calc_set_rad(&self, rad: bool) {
        self.settings.borrow_mut().rad = rad;
        self.save_settings();
        if let Some(ui) = self.ui_handle() {
            ui.global::<Calc>().set_rad(rad);
        }
        let input = self.tl.borrow().calc_input.clone();
        self.calc_live(&input);
    }

    // ---------- text tools (vText) ----------

    /// The page opens with what was written on it, or else with the copied text.
    fn text_enter(&self, ui: &Island) {
        /// A long log would only make the page slow; the button still takes it.
        const TAKE: usize = 50_000;
        if !self.tl.borrow().text_mine {
            let src = adacik_win::clipboard_text(self.hwnd.get()).filter(|t| t.len() <= TAKE).unwrap_or_default();
            self.tl.borrow_mut().text = lines(&src);
        }
        self.text_show(ui);
    }

    /// The field takes the text Rust has (a tool, the clipboard or undo changed it).
    fn text_show(&self, ui: &Island) {
        let g = ui.global::<TextTool>();
        g.set_text(self.tl.borrow().text.as_str().into());
        g.set_load(g.get_load().wrapping_add(1));
        self.text_count(ui);
    }

    fn text_count(&self, ui: &Island) {
        let tl = self.tl.borrow();
        let g = ui.global::<TextTool>();
        g.set_count(text::count(&tl.text).into());
        g.set_has(!tl.text.trim().is_empty());
        g.set_undo(!tl.text_undo.is_empty());
    }

    fn text_edited(&self, t: &str) {
        let Some(ui) = self.ui_handle() else { return };
        {
            let mut tl = self.tl.borrow_mut();
            tl.text = t.to_string();
            tl.text_mine = !t.trim().is_empty();
        }
        self.text_count(&ui);
    }

    /// Another text takes the place of this one, which "Geri al" brings back.
    fn text_put(&self, new: String) {
        /// Steps back; a text can be long.
        const STEPS: usize = 20;
        let Some(ui) = self.ui_handle() else { return };
        {
            let mut tl = self.tl.borrow_mut();
            if tl.text == new {
                return;
            }
            let old = std::mem::replace(&mut tl.text, new);
            tl.text_mine = true;
            if tl.text_undo.len() == STEPS {
                tl.text_undo.remove(0);
            }
            tl.text_undo.push(old);
        }
        self.text_show(&ui);
    }

    fn text_run(&self, i: i32) {
        let Some(tool) = usize::try_from(i).ok().and_then(|i| Transform::ALL.get(i)) else { return };
        let out = tool.apply(&self.tl.borrow().text);
        self.text_put(out);
    }

    fn text_paste(&self) {
        match adacik_win::clipboard_text(self.hwnd.get()).filter(|t| !t.is_empty()) {
            Some(t) => self.text_put(lines(&t)),
            None => self.toast(say!("Panoda metin yok", "There is no text on the clipboard")),
        }
    }

    fn text_undo(&self) {
        let Some(ui) = self.ui_handle() else { return };
        {
            let mut tl = self.tl.borrow_mut();
            let Some(old) = tl.text_undo.pop() else { return };
            tl.text_mine = !old.trim().is_empty();
            tl.text = old;
        }
        self.text_show(&ui);
    }

    fn text_copy(&self) {
        let out = self.tl.borrow().text.clone();
        if out.is_empty() {
            return;
        }
        self.clipboard_put(&out);
        self.toast(say!("Kopyalandı", "Copied"));
    }

    // ---------- colours (vColor, doPick) ----------

    fn paint_colors(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let list: Vec<Swatch> = self
            .tl
            .borrow()
            .colors
            .iter()
            .map(|c| {
                let rgb = crate::parse_hex(c).unwrap_or(0);
                Swatch {
                    hex: c.to_uppercase().into(),
                    c: slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8),
                }
            })
            .collect();
        ui.global::<Colors>().set_list(ModelRc::new(VecModel::from(list)));
    }

    fn color_copy(&self, i: i32) {
        let Some(c) = self.tl.borrow().colors.get(i as usize).cloned() else { return };
        self.clipboard_put(&c);
        self.toast(say!("Kopyalandı", "Copied"));
    }

    pub(crate) fn start_pick(&self) {
        if self.picking.replace(true) {
            return;
        }
        // The island disappears from the frozen screen by an empty window region rather than
        // by hiding: a hidden window hands the foreground to another app, and the picker could
        // then not take the keyboard (Esc, arrows, Enter). update_region() leaves it alone until
        // the pick is over.
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_window_region(hwnd, &[]);
            self.region.set(crate::NO_REGION);
        }
        slint::Timer::single_shot(PICK_HIDE, || {
            let started = adacik_win::pick_color(|r| {
                // Err only when the event loop is gone; nothing to show the colour in then.
                let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.on_picked(r)));
            });
            if !started {
                with_ctx(|ctx| ctx.on_picked(None));
            }
        });
    }

    fn on_picked(self: &Rc<Self>, r: Option<u32>) {
        self.picking.set(false);
        self.update_region();
        if let Some(ui) = self.ui_handle() {
            ui.window().request_redraw();
        }
        if let Some(rgb) = r {
            let hex = adacik_win::hex_upper(rgb);
            {
                let mut tl = self.tl.borrow_mut();
                color::add_color(&mut tl.colors, &hex.to_lowercase());
            }
            let v: Vec<Value> = self.tl.borrow().colors.iter().map(|c| Value::from(c.as_str())).collect();
            self.save(Patch::Set { key: "colors".into(), value: Value::Array(v) });
            self.clipboard_put(&hex);
            self.toast(&sayf!("{hex} kopyalandı", "{hex} copied"));
            if self.ui_handle().is_some_and(|ui| ui.get_view() == "pick") {
                self.paint_colors();
            }
        }
        // The cursor may have left the island while picking: close unless it came back or the
        // panel is pinned.
        let ctx = self.clone();
        slint::Timer::single_shot(PICK_CLOSE, move || {
            if !ctx.hovering.get() && ctx.open.get() && !ctx.typing.get() && !ctx.picking.get() && !ctx.pinned.get() {
                ctx.close_panel();
            }
        });
    }

    // ---------- timer + stopwatch ----------

    /// `saveTimer()`.
    fn save_timer(&self) {
        let v = {
            let tl = self.tl.borrow();
            let mut o = Map::new();
            o.insert("dur".into(), num(tl.t.dur));
            o.insert("label".into(), tl.t.label.clone().into());
            o.insert("sound".into(), tl.t.sound.into());
            o.insert("notify".into(), tl.t.notify.into());
            o.insert("repeat".into(), tl.t.repeat.into());
            Value::Object(o)
        };
        self.settings.borrow_mut().timer = Some(v);
        self.save_settings();
    }

    /// A countdown is running or stopped on the way.
    pub(crate) fn tm_counting(&self) -> bool {
        let t = &self.tl.borrow().t;
        t.running || t.paused()
    }

    /// A new countdown in place of whatever the timer was doing (crate::command).
    pub(crate) fn tm_begin(&self, secs: i64, label: &str) {
        {
            let t = &mut self.tl.borrow_mut().t;
            t.reset();
            t.set(secs as f64);
            t.label = cap(label, TIMER_LABEL_MAX).trim().to_string();
            t.start(now_ms() as f64);
        }
        self.save_timer();
        self.tm_update();
    }

    /// Something changed the countdown or the stopwatch: `timerTick()` and repaint.
    pub(crate) fn tm_update(&self) {
        let now = now_ms() as f64;
        let fin = self.tl.borrow_mut().t.tick(now);
        if let Some(f) = fin {
            self.tm_finish(f);
        }
        self.tm_paint();
        self.tm_schedule();
    }

    /// `timerFinish()`'s side effects.
    fn tm_finish(&self, f: Finish) {
        if f.chime {
            adacik_win::chime();
        }
        if f.notify {
            self.ask(NotifRequest::Show { title: f.name.clone(), body: f.body.clone() });
        }
        // The bubble says it as well, but not that it started over.
        if f.restarted || !self.settings.borrow().timer_pill {
            self.toast(&f.toast);
        }
        if f.restarted {
            return;
        }
        self.tm_done_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(DONE_HOLD_MS), || {
            with_ctx(|ctx| {
                ctx.tl.borrow_mut().t.clear_done();
                ctx.tm_update();
            });
        });
        // The end shakes (bubble: tshake .5s x4, ring: shake .45s x3), unless motion is reduced.
        let Some(ui) = self.ui_handle() else { return };
        if ui.global::<Theme>().get_reduce_motion() {
            return;
        }
        self.tl.borrow_mut().shake_at = Some(Instant::now());
        let g = ui.global::<Tmr>();
        g.set_shake(0);
        g.set_shaking(true);
        self.shake_timer.start(slint::TimerMode::SingleShot, SHAKE, || {
            with_ctx(|ctx| {
                ctx.tl.borrow_mut().shake_at = None;
                if let Some(ui) = ctx.ui.upgrade() {
                    ui.global::<Tmr>().set_shaking(false);
                }
            });
        });
    }

    /// The settings may have switched the bubble.
    pub(crate) fn tm_bubble(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let tl = self.tl.borrow();
        self.bubble_paint(&ui.global::<Tmr>(), &tl.t, &tl.sw, now_ms() as f64);
    }

    /// The bubble beside the island. One that is fading out keeps what it said.
    fn bubble_paint(&self, g: &Tmr, t: &Timer, sw: &Stopwatch, now: f64) {
        let kind = shown_kind(t, sw).filter(|_| self.settings.borrow().timer_pill);
        g.set_on(kind.is_some());
        let Some(kind) = kind else { return };
        g.set_kind(kind);
        let time = if kind > 2 {
            // without the hundredths
            timer::fmt_sw(sw.time(now)).split([',', '.']).next().unwrap_or_default().to_string()
        } else {
            // two digits for the minutes: the bubble keeps its width
            format!("{:0>5}", timer::fmt_t(t.left))
        };
        g.set_left(time.into());
        g.set_frac_left(if t.dur > 0.0 { (t.left / t.dur) as f32 } else { 0.0 });
        g.set_note(match kind {
            0 => {
                let e = adacik_win::local_stamp(t.end as i64);
                sayf!("{} biter", "ends at {}", timer::at_time(e.hour as u8, e.minute as u8)).into()
            }
            1 => say!("Duraklatıldı", "Paused").into(),
            2 => say!("Süre doldu", "Time is up").into(),
            _ => say!("Kronometre", "Stopwatch").into(),
        });
    }

    pub(crate) fn tm_paint(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let g = ui.global::<Tmr>();
        let now = now_ms() as f64;
        let tl = self.tl.borrow();
        let (t, sw) = (&tl.t, &tl.sw);
        let frac = if t.dur != 0.0 { (t.left / t.dur) as f32 } else { 0.0 };
        g.set_time(timer::fmt_t(t.left).into());
        g.set_frac(frac);
        g.set_running(t.running);
        g.set_done(t.done);
        self.bubble_paint(&g, t, sw, now);
        // vTimer paint()
        let shown = if t.left != 0.0 { t.left } else if t.done { 0.0 } else { t.dur };
        g.set_big(timer::fmt_t(shown).into());
        g.set_sub(
            if t.done {
                say!("süre doldu", "time is up")
            } else if !t.label.is_empty() {
                t.label.as_str()
            } else if t.running {
                say!("çalışıyor", "running")
            } else {
                say!("hazır", "ready")
            }
            .into(),
        );
        g.set_preset(if t.dur % 60.0 == 0.0 { (t.dur / 60.0) as i32 } else { -1 });
        g.set_label(t.label.as_str().into());
        g.set_sound(t.sound);
        g.set_notify(t.notify);
        g.set_repeat(t.repeat);
        g.set_sw_page(tl.sw_page);
        g.set_sw_running(sw.running);
        g.set_sw_time(timer::fmt_sw(sw.time(now)).into());
    }

    fn tm_paint_laps(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let tl = self.tl.borrow();
        let rows: Vec<LapRow> = (0..tl.sw.laps.len())
            .map(|i| {
                let (n, d, t) = tl.sw.lap_row(i);
                LapRow {
                    n: sayf!("Tur {n}", "Lap {n}").into(),
                    d: format!("+{}", timer::fmt_sw(d)).into(),
                    t: timer::fmt_sw(t).into(),
                }
            })
            .collect();
        ui.global::<Tmr>().set_laps(ModelRc::new(VecModel::from(rows)));
    }

    /// Where the countdown's time is visible right now.
    fn tm_shown(&self) -> (bool, bool) {
        let Some(ui) = self.ui_handle() else { return (false, false) };
        let open = self.open.get() && ui.get_mounted();
        let view = ui.get_view();
        let pill = ui.get_tbub_on() && self.screen_active.get() && !self.fs_hidden.get();
        let sw_page = self.tl.borrow().sw_page;
        let countdown = pill || (open && view.is_empty()) || (open && view == "timer" && !sw_page);
        (countdown, pill)
    }

    /// Arms the one timer wake-up (or none). Display updates are aligned to the second the text
    /// changes at; without anyone looking only the end is armed.
    pub(crate) fn tm_schedule(&self) {
        let (shown, pill) = self.tm_shown();
        let now = now_ms() as f64;
        let wait = {
            let tl = self.tl.borrow();
            let (t, sw) = (&tl.t, &tl.sw);
            let mut wait: Option<f64> = None;
            if t.running {
                let rem = (t.end - now).max(0.0);
                wait = Some(if shown {
                    // fmtT rounds up: the text changes when `rem` crosses a whole second.
                    let r = rem % 1000.0;
                    if r < 1.0 && rem >= 1.0 { 1000.0 } else { r }
                } else {
                    rem
                });
            }
            // The bubble shows the stopwatch as mm:ss.
            if pill && shown_kind(t, sw) == Some(3) {
                let w = 1000.0 - sw.time(now) % 1000.0;
                wait = Some(wait.map_or(w, |x| x.min(w)));
            }
            wait
        };
        match wait {
            Some(ms) => self.tm_timer.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis((ms + TM_SLACK_MS) as u64),
                || with_ctx(|ctx| ctx.tm_update()),
            ),
            None => self.tm_timer.stop(),
        }
    }

    /// A Ticker frame (33 ms) while the shake or the stopwatch page is on.
    pub(crate) fn on_frame(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let g = ui.global::<Tmr>();
        let tl = self.tl.borrow();
        if let Some(at) = tl.shake_at {
            g.set_shake(at.elapsed().as_millis() as i64);
        }
        if tl.sw_page && tl.sw.running && self.open.get() && ui.get_view() == "timer" {
            g.set_sw_time(timer::fmt_sw(tl.sw.time(now_ms() as f64)).into());
        }
    }

    // ---------- QR (vQr) ----------

    fn qr_payload(&self) -> String {
        let tl = self.tl.borrow();
        qr::payload(tl.qr_kind, &tl.qr_in)
    }

    /// The fields take what Rust has.
    fn qr_fields(&self, ui: &Island) {
        let g = ui.global::<Qr>();
        let v: Vec<SharedString> = self.tl.borrow().qr_in.iter().map(|s| s.as_str().into()).collect();
        g.set_fields(ModelRc::new(VecModel::from(v)));
        g.set_load(g.get_load().wrapping_add(1));
    }

    fn qr_choose(&self, kind: i32) {
        let Some(ui) = self.ui_handle() else { return };
        self.tl.borrow_mut().qr_kind = kind;
        self.qr_fields(&ui);
        ui.global::<Qr>().set_kind(kind);
        self.qr_render();
    }

    fn qr_paste(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let Some(v) = adacik_win::clipboard_text(self.hwnd.get()).filter(|v| !v.trim().is_empty()) else {
            return self.toast(say!("Panoda metin yok", "No text on the clipboard"));
        };
        {
            let mut tl = self.tl.borrow_mut();
            let i = qr::main_field(tl.qr_kind);
            tl.qr_in[i] = v.trim().to_string();
        }
        self.qr_fields(&ui);
        self.qr_render();
    }

    fn paint_qr_opts(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let g = ui.global::<Qr>();
        let tl = self.tl.borrow();
        g.set_style(tl.qr.style.as_str().into());
        g.set_corners(tl.qr.corners.as_str().into());
        g.set_color(tl.qr.color.as_str().into());
        g.set_bg(tl.qr.bg.as_str().into());
    }

    /// `S.settings.qr = { style, corners, color, bg, label }`.
    fn save_qr(&self) {
        let v = {
            let tl = self.tl.borrow();
            let mut o = Map::new();
            o.insert("style".into(), tl.qr.style.clone().into());
            o.insert("corners".into(), tl.qr.corners.clone().into());
            o.insert("color".into(), tl.qr.color.clone().into());
            o.insert("bg".into(), tl.qr.bg.clone().into());
            o.insert("label".into(), tl.qr.label.clone().into());
            Value::Object(o)
        };
        self.settings.borrow_mut().qr = Some(v);
        self.save_settings();
    }

    /// `render()`: the code as an SVG image, or the empty / too-long state. The rasterised image
    /// lives only while the page is open (dropped in `leave_tool_pages`).
    fn qr_render(&self) {
        let Some(ui) = self.ui_handle() else { return };
        let g = ui.global::<Qr>();
        let (svg, clear) = {
            let text = self.qr_payload();
            let tl = self.tl.borrow();
            if text.is_empty() {
                g.set_state(0);
                g.set_img(slint::Image::default());
                return;
            }
            (qr::qr_svg(&tl.qr, &text, None), tl.qr.bg == "clear")
        };
        match svg.map(|s| slint::Image::load_from_svg_data(s.as_bytes())) {
            Ok(Ok(img)) => {
                let sz = img.size();
                g.set_aspect(if sz.width > 0 { sz.height as f32 / sz.width as f32 } else { 1.0 });
                g.set_clear(clear);
                g.set_img(img);
                g.set_state(1);
            }
            Ok(Err(_)) | Err(QrError::TooLong) => {
                g.set_img(slint::Image::default());
                g.set_state(2);
            }
        }
    }

    fn qr_debounce(&self) {
        self.qr_timer.start(slint::TimerMode::SingleShot, QR_DEBOUNCE, || {
            with_ctx(|ctx| ctx.qr_render());
        });
    }

    fn qr_svg_text(&self) -> Option<String> {
        let text = self.qr_payload();
        if text.is_empty() {
            return None;
        }
        qr::qr_svg(&self.tl.borrow().qr, &text, None).ok()
    }

    /// `#qcopy`
    fn qr_copy(&self) {
        let Some(svg) = self.qr_svg_text() else { return };
        let st = self.clips.borrow();
        let (Some((rgba, w, h)), Some(ctl)) = (qr_pixels(&svg), &st.ctl) else {
            drop(st);
            return self.toast(say!("Kopyalanamadı", "Could not copy"));
        };
        self.quiet_own_write();
        ctl.copy_picture(rgba, w, h, toast_when_done(say!("QR kod panoya kopyalandı", "QR code copied"), say!("Kopyalanamadı", "Could not copy")));
    }

    /// `#qpng`
    fn qr_save_png(&self) {
        let Some(svg) = self.qr_svg_text() else { return };
        let Some((rgba, w, h)) = qr_pixels(&svg) else { return self.toast(say!("Kaydedilemedi", "Could not save")) };
        adacik_win::save_png("QR", rgba, w, h, toast_when_done(say!("PNG kaydedildi: Resimler\\Nesos", "PNG saved: Pictures\\Nesos"), say!("Kaydedilemedi", "Could not save")));
    }
}

/// What the bubble shows (`Tmr.kind`): what runs before what only waits.
fn shown_kind(t: &Timer, sw: &Stopwatch) -> Option<i32> {
    if t.running {
        Some(0)
    } else if t.done {
        Some(2)
    } else if sw.running {
        Some(3)
    } else if t.paused() {
        Some(1)
    } else {
        (sw.acc > 0.0).then_some(4)
    }
}

/// `qrPng`: the code as straight RGBA, 1024 pixels wide.
fn qr_pixels(svg: &str) -> Option<(Vec<u8>, u32, u32)> {
    let img = slint::Image::load_from_svg_data(qr::sized(svg, 1024)?.as_bytes()).ok()?;
    let px = img.to_rgba8()?;
    Some((px.as_bytes().to_vec(), px.width(), px.height()))
}

/// Says how something finished on another thread.
fn toast_when_done(ok: &'static str, failed: &'static str) -> impl FnOnce(bool) + Send + 'static {
    move |done| {
        // Err only when the event loop is gone; nobody to tell then.
        let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.toast(if done { ok } else { failed })));
    }
}

/// Connects the tool globals' callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    {
        let c = ctx.clone();
        ui.global::<Keyb>().on_typing(move |on| c.typing.set(on));
    }
    {
        let g = ui.global::<Calc>();
        let c = ctx.clone();
        g.on_edited(move |t: SharedString| c.calc_live(&t));
        let c = ctx.clone();
        g.on_commit(move |t: SharedString| c.calc_commit(&t));
        let c = ctx.clone();
        g.on_key(move |k: SharedString, t: SharedString, cur, anc| {
            let (text, caret) = calc_key(&k, &t, cur, anc);
            c.tl.borrow_mut().calc_input = text.clone();
            CalcEdit { text: text.into(), caret: caret as i32 }
        });
        let c = ctx.clone();
        g.on_pick(move |i| {
            let text = c.tl.borrow().calc_hist.get(i as usize).map(calc::history_input).unwrap_or_default();
            CalcEdit { caret: text.len() as i32, text: text.into() }
        });
        let c = ctx.clone();
        g.on_set_rad(move |r| c.calc_set_rad(r));
    }
    {
        let g = ui.global::<TextTool>();
        let c = ctx.clone();
        g.on_run(move |i| c.text_run(i));
        let c = ctx.clone();
        g.on_copy(move || c.text_copy());
        let c = ctx.clone();
        g.on_edited(move |t: SharedString| c.text_edited(&t));
        let c = ctx.clone();
        g.on_paste(move || c.text_paste());
        let c = ctx.clone();
        g.on_back(move || c.text_undo());
    }
    {
        let g = ui.global::<Colors>();
        let c = ctx.clone();
        g.on_pick(move || c.start_pick());
        let c = ctx.clone();
        g.on_copy(move |i| c.color_copy(i));
    }
    {
        let g = ui.global::<Tmr>();
        let c = ctx.clone();
        g.on_tile(move |d| {
            let now = now_ms() as f64;
            let save = {
                let mut tl = c.tl.borrow_mut();
                if d == 0 {
                    tl.t.toggle(now);
                    false
                } else {
                    tl.t.adjust_tile(if d > 0 { 300.0 } else { -300.0 });
                    !tl.t.running
                }
            };
            if save {
                c.save_timer();
            }
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_toggle(move || {
            c.tl.borrow_mut().t.toggle(now_ms() as f64);
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_reset(move || {
            c.tl.borrow_mut().t.reset();
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_extend(move |d| {
            c.tl.borrow_mut().t.extend(d as f64 * 60.0);
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_adjust(move |d| {
            let save = {
                let mut tl = c.tl.borrow_mut();
                tl.t.adjust_page(d as f64 * 60.0);
                !tl.t.running
            };
            if save {
                c.save_timer();
            }
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_preset_set(move |m| {
            {
                let mut tl = c.tl.borrow_mut();
                tl.t.reset();
                tl.t.set(m as f64 * 60.0);
            }
            c.save_timer();
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_typed(move |text: SharedString| {
            let ok = c.tl.borrow_mut().t.set_from_text(&text);
            if ok {
                c.save_timer();
            } else {
                c.toast(say!("Süre anlaşılamadı", "That is not a time"));
            }
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_label_edited(move |text: SharedString| {
            let text = cap(&text, TIMER_LABEL_MAX);
            c.tl.borrow_mut().t.label = text.trim().to_string();
            c.save_timer();
            // The card shows the label.
            c.tm_update();
            text.into()
        });
        let c = ctx.clone();
        g.on_opt(move |k| {
            let chime = {
                let mut tl = c.tl.borrow_mut();
                let slot = match k {
                    0 => &mut tl.t.sound,
                    1 => &mut tl.t.notify,
                    _ => &mut tl.t.repeat,
                };
                *slot = !*slot;
                k == 0 && *slot
            };
            c.save_timer();
            if chime {
                adacik_win::chime();
            }
            c.tm_paint();
        });
        let c = ctx.clone();
        g.on_mode(move |sw| {
            c.tl.borrow_mut().sw_page = sw;
            c.typing.set(false);
            c.tm_paint();
            c.tm_paint_laps();
            c.tm_schedule();
        });
        let c = ctx.clone();
        g.on_sw_toggle(move || {
            c.tl.borrow_mut().sw.toggle(now_ms() as f64);
            c.tm_update();
        });
        let c = ctx.clone();
        g.on_sw_lap(move || {
            c.tl.borrow_mut().sw.lap(now_ms() as f64);
            c.tm_paint_laps();
        });
        let c = ctx.clone();
        g.on_sw_reset(move || {
            c.tl.borrow_mut().sw.reset();
            c.tm_paint_laps();
            c.tm_update();
        });
    }
    {
        let g = ui.global::<Qr>();
        let c = ctx.clone();
        g.on_field_edited(move |i, t: SharedString| {
            if let Some(f) = c.tl.borrow_mut().qr_in.get_mut(i as usize) {
                *f = t.to_string();
            }
            c.qr_debounce();
        });
        let c = ctx.clone();
        g.on_choose(move |k| c.qr_choose(k));
        let c = ctx.clone();
        g.on_label_edited(move |t: SharedString| {
            let text = cap(&t, QR_LABEL_MAX);
            c.tl.borrow_mut().qr.label = text.trim().to_string();
            c.save_qr();
            c.qr_debounce();
            text.into()
        });
        let c = ctx.clone();
        g.on_set(move |k: SharedString, v: SharedString| {
            c.tl.borrow_mut().qr.set(&k, &v);
            c.save_qr();
            c.paint_qr_opts();
            c.qr_render();
        });
        let c = ctx.clone();
        g.on_paste(move || c.qr_paste());
        let c = ctx.clone();
        g.on_copy(move || c.qr_copy());
        let c = ctx.clone();
        g.on_save_png(move || c.qr_save_png());
        let c = ctx.clone();
        g.on_save_svg(move || {
            let Some(svg) = c.qr_svg_text() else { return };
            let data = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{svg}");
            match adacik_win::save_file("QR", "svg", data.as_bytes()) {
                Some(_) => c.toast(say!("SVG kaydedildi: Resimler\\Nesos", "SVG saved: Pictures\\Nesos")),
                None => c.toast(say!("Kaydedilemedi", "Could not save")),
            }
        });
        g.on_open_dir(adacik_win::open_save_dir);
    }
    ctx.tm_paint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every module of the picture has the colour the code asks for.
    #[test]
    fn qr_picture() {
        let o = QrOpts { style: "square".into(), corners: "square".into(), color: "#111111".into(), ..QrOpts::default() };
        let text = "https://example.com";
        let (px, w, h) = qr_pixels(&qr::qr_svg(&o, text, None).unwrap()).unwrap();
        assert_eq!((w, h, px.len()), (1024, 1024, 1024 * 1024 * 4));
        let m = qr::encode(text, false).unwrap();
        for r in 0..m.size {
            for c in 0..m.size {
                let at = |v: usize| ((v as f64 + 4.5) * 1024.0 / 33.0) as usize;
                let i = (at(r) * 1024 + at(c)) * 4;
                let want = if m.dark(r, c) { [17, 17, 17, 255] } else { [255; 4] };
                assert_eq!(px[i..i + 4], want, "{r},{c}");
            }
        }
        // a transparent ground stays transparent
        let clear = QrOpts { bg: "clear".into(), ..o };
        assert_eq!(qr_pixels(&qr::qr_svg(&clear, text, None).unwrap()).unwrap().0[..4], [0; 4]);
    }

    #[test]
    fn keypad_edits() {
        assert_eq!(calc_key("7", "12", 1, 1), ("172".into(), 2));
        // a selection is replaced
        assert_eq!(calc_key("+", "1234", 1, 3), ("1+4".into(), 2));
        // ⌫ removes the character before the selection start, multi-byte included
        assert_eq!(calc_key("BS", "2×3", 3, 3), ("23".into(), 1));
        assert_eq!(calc_key("BS", "2×3", 4, 4), ("2×".into(), 3));
        assert_eq!(calc_key("BS", "", 0, 0), ("".into(), 0));
        assert_eq!(calc_key("AC", "1+2", 3, 3), ("".into(), 0));
        // an offset inside a character is moved back onto its start
        assert_eq!(calc_key("1", "×", 1, 1), ("1×".into(), 1));
    }

    #[test]
    fn numbers_like_json_stringify() {
        assert_eq!(num(30.0), json!(30));
        assert_eq!(num(-0.0), json!(0));
        assert_eq!(num(0.5), json!(0.5));
        assert_eq!(num(f64::NAN), Value::Null);
        assert_eq!(num(f64::INFINITY), Value::Null);
    }

    #[test]
    fn state_reading() {
        let m = json!({
            "calcHist": [{ "e": "0/0", "r": "Hata", "v": null }, { "e": "2+2", "r": "4", "v": 4 }, 5],
            "colors": ["#aabbcc", 3, "#112233"],
        });
        let t = tools_state(m.as_object().unwrap());
        assert_eq!(t.calc_hist.len(), 2);
        assert!(t.calc_hist[0].v.is_nan());
        assert_eq!(t.calc_hist[1].v, 4.0);
        assert_eq!(t.colors, ["#aabbcc", "#112233"]);
    }

    #[test]
    fn saved_timer_and_qr() {
        let mut s = Settings::default();
        s.timer = Some(json!({ "dur": 600, "label": "Çay", "sound": false, "notify": true, "repeat": true }));
        s.qr = Some(json!({ "style": "dots", "bg": "night", "bogus": "x", "label": 5 }));
        let t = timer_from(&s);
        assert_eq!((t.dur, t.left, t.label.as_str(), t.sound, t.repeat), (600.0, 600.0, "Çay", false, true));
        let q = qr_from(&s);
        assert_eq!((q.style.as_str(), q.bg.as_str(), q.corners.as_str(), q.label.as_str()), ("dots", "night", "round", ""));
        assert_eq!(cap("ğüşiöç", 3), "ğüş");
    }
}
