//! The translation page (app.js vTranslate, main.js `translate`). The request runs on an
//! `adacik-net` thread (`adacik_net::translate`); this module keeps the page state (`TR`), the
//! page's own undo history and the language choice (`settings.tr`).
//!
//! Everything here lives for the session like Electron's `TR` object: the text, the last result
//! and the history (at most 100 entries of at most 800 characters, so well under 200 KB).

use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::Translation;
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, Tr, TrLang, with_ctx};
use adacik_core::{lang, say, sayf};

/// app.js LANGS: the language list, in the page's order.
pub(crate) const LANGS: [(&str, [&str; 2]); 26] = [
    ("auto", ["Algıla", "Detect"]),
    ("tr", ["Türkçe", "Turkish"]),
    ("en", ["İngilizce", "English"]),
    ("de", ["Almanca", "German"]),
    ("fr", ["Fransızca", "French"]),
    ("es", ["İspanyolca", "Spanish"]),
    ("it", ["İtalyanca", "Italian"]),
    ("pt", ["Portekizce", "Portuguese"]),
    ("nl", ["Felemenkçe", "Dutch"]),
    ("ru", ["Rusça", "Russian"]),
    ("uk", ["Ukraynaca", "Ukrainian"]),
    ("pl", ["Lehçe", "Polish"]),
    ("el", ["Yunanca", "Greek"]),
    ("bg", ["Bulgarca", "Bulgarian"]),
    ("ro", ["Romence", "Romanian"]),
    ("sv", ["İsveççe", "Swedish"]),
    ("ar", ["Arapça", "Arabic"]),
    ("fa", ["Farsça", "Persian"]),
    ("az", ["Azerbaycanca", "Azerbaijani"]),
    ("ka", ["Gürcüce", "Georgian"]),
    ("ku", ["Kürtçe", "Kurdish"]),
    ("hi", ["Hintçe", "Hindi"]),
    ("ja", ["Japonca", "Japanese"]),
    ("ko", ["Korece", "Korean"]),
    ("zh-CN", ["Çince", "Chinese"]),
    ("id", ["Endonezce", "Indonesian"]),
];

/// Debounces of the reference: typing, a replaced text, a language change, a swap / reopen.
const TYPE_MS: u64 = 450;
const SET_TEXT_MS: u64 = 150;
const LANG_MS: u64 = 100;
const SWAP_MS: u64 = 50;
/// A typing pause this long becomes an undo step (`ht = setTimeout(remember, 600)`).
const REMEMBER_MS: u64 = 600;
const HIST_MAX: usize = 100;
/// "Kopyalandı" stays on the button this long.
const COPIED_MS: u64 = 1200;

/// `langName(c)`: exact code first, then the same base language (`zh-TW` -> Çince), else the code.
pub(crate) fn lang_name(c: &str) -> String {
    let base = c.split('-').next().unwrap_or(c);
    LANGS
        .iter()
        .find(|(code, _)| *code == c || code.split('-').next() == Some(base))
        .map_or_else(|| c.to_string(), |(_, n)| n[lang::english() as usize].to_string())
}

/// `{ from: 'auto', to: 'en', ...S.settings.tr }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrCfg {
    pub from: String,
    pub to: String,
}

impl TrCfg {
    pub(crate) fn from_value(v: Option<&Value>) -> TrCfg {
        let get = |k: &str, d: &str| {
            v.and_then(|v| v.get(k)).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(d).to_string()
        };
        TrCfg { from: get("from", "auto"), to: get("to", "en") }
    }

    /// Keeps any other key the stored object had.
    fn into_value(self, old: Option<&Value>) -> Value {
        let mut m = old.and_then(Value::as_object).cloned().unwrap_or_default();
        m.insert("from".into(), self.from.into());
        m.insert("to".into(), self.to.into());
        Value::Object(m)
    }
}

/// app.js `cycle(id, dir)`: the next language on one side, never the one on the other side.
pub(crate) fn cycle(c: &TrCfg, src: bool, dir: i32) -> TrCfg {
    let list: Vec<&str> = LANGS.iter().map(|l| l.0).filter(|code| src || *code != "auto").collect();
    let n = list.len() as i32;
    let cur = if src { &c.from } else { &c.to };
    let pos = list.iter().position(|x| x == cur).map_or(-1, |p| p as i32);
    let mut i = (pos + dir).rem_euclid(n);
    let other = if src { &c.to } else { &c.from };
    if list[i as usize] == other {
        i = (i + dir).rem_euclid(n);
    }
    let mut out = c.clone();
    let v = list[i as usize].to_string();
    if src { out.from = v } else { out.to = v }
    out
}

/// A pick from the full list (app.js lmenu click): the same language on both sides is resolved
/// the reference's way.
pub(crate) fn pick(c: &TrCfg, src: bool, code: &str) -> TrCfg {
    let mut cc = c.clone();
    if src {
        cc.from = code.to_string();
        if cc.from == cc.to {
            cc.to = if cc.from == "en" { "tr".into() } else { "en".into() };
        }
    } else {
        cc.to = code.to_string();
        if cc.from == cc.to {
            cc.from = "auto".into();
        }
    }
    cc
}

/// app.js swap: the target becomes the source; an auto source becomes the detected language (or
/// a sensible guess) on the target side.
pub(crate) fn swapped(c: &TrCfg, detected: &str) -> TrCfg {
    let new_to = if c.from == "auto" {
        if !detected.is_empty() {
            detected.to_string()
        } else if c.to == "tr" {
            "en".into()
        } else {
            "tr".into()
        }
    } else {
        c.from.clone()
    };
    TrCfg { from: c.to.clone(), to: new_to }
}

/// JS `text.length` (UTF-16 units).
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// app.js `TR`.
pub(crate) struct TrState {
    text: String,
    out: String,
    detected: String,
    via: String,
    hist: Vec<String>,
    hi: usize,
    seq: u32,
    busy: bool,
    err: String,
    /// The language list: 0 hidden, 1 for the source, 2 for the target.
    menu: i32,
    /// Debounced request, undo-step and "Kopyalandı" timers.
    run_timer: slint::Timer,
    hist_timer: slint::Timer,
    copied_timer: slint::Timer,
}

impl TrState {
    pub(crate) fn new() -> TrState {
        TrState {
            text: String::new(),
            out: String::new(),
            detected: String::new(),
            via: say!("Google Çeviri", "Google Translate").into(),
            hist: vec![String::new()],
            hi: 0,
            seq: 0,
            busy: false,
            err: String::new(),
            menu: 0,
            run_timer: slint::Timer::default(),
            hist_timer: slint::Timer::default(),
            copied_timer: slint::Timer::default(),
        }
    }

    /// `remember()`: the text becomes an undo step unless it already is the current one.
    fn remember(&mut self) {
        if self.hist.get(self.hi) == Some(&self.text) {
            return;
        }
        self.hist.truncate(self.hi + 1);
        self.hist.push(self.text.clone());
        if self.hist.len() > HIST_MAX {
            self.hist.remove(0);
        }
        self.hi = self.hist.len() - 1;
    }
}

impl Ctx {
    fn tr_cfg(&self) -> TrCfg {
        TrCfg::from_value(self.settings.borrow().tr.as_ref())
    }

    fn tr_set_cfg(&self, c: TrCfg) {
        {
            let mut s = self.settings.borrow_mut();
            let v = c.into_value(s.tr.as_ref());
            s.tr = Some(v);
        }
        self.save_settings();
    }

    /// The panel is about to open on this foreign text (from the closed island): into Turkish,
    /// whatever the page was last used for.
    pub(crate) fn tr_open(&self, ui: &Island, text: &str) {
        let c = TrCfg { from: "auto".into(), to: "tr".into() };
        if self.tr_cfg() != c {
            self.tr_set_cfg(c);
        }
        {
            let mut t = self.tr.borrow_mut();
            t.text = adacik_net::translate::clip(text);
            t.out.clear();
            t.err.clear();
            t.detected.clear();
            t.remember();
        }
        ui.set_view_title(say!("Çeviri", "Translation").into());
        ui.set_view("translate".into());
    }

    fn tr_shown(&self) -> bool {
        self.open.get() && self.ui.upgrade().is_some_and(|ui| ui.get_mounted() && ui.get_view() == "translate")
    }

    /// vTranslate opened.
    pub(crate) fn tr_enter(&self, ui: &Island) {
        let g = ui.global::<Tr>();
        let (text, rerun) = {
            let mut t = self.tr.borrow_mut();
            t.menu = 0;
            (t.text.clone(), !t.text.is_empty() && t.out.is_empty())
        };
        g.set_text(text.into());
        g.set_gen(g.get_gen().wrapping_add(1));
        g.set_menu(0);
        g.set_langs(ModelRc::default());
        g.set_copied(false);
        self.tr_paint_langs();
        self.tr_paint_out();
        // `if (TR.text && !TR.out) schedule(50)`
        if rerun {
            self.tr_schedule(SWAP_MS);
        }
    }

    /// Leaving the page: a pending request is not sent (the reference would send it and drop the
    /// answer); a later visit asks again when there is no result.
    pub(crate) fn tr_leave(&self, ui: &Island) {
        let mut t = self.tr.borrow_mut();
        t.run_timer.stop();
        t.copied_timer.stop();
        t.menu = 0;
        drop(t);
        let g = ui.global::<Tr>();
        g.set_langs(ModelRc::default());
        g.set_menu(0);
    }

    fn tr_paint_langs(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tr>();
        let c = self.tr_cfg();
        let t = self.tr.borrow();
        let auto = c.from == "auto";
        g.set_src_auto(auto);
        g.set_src_name(if auto {
            if t.detected.is_empty() { SharedString::new() } else { lang_name(&t.detected).into() }
        } else {
            lang_name(&c.from).into()
        });
        g.set_dst_name(lang_name(&c.to).into());
    }

    fn tr_paint_out(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tr>();
        let t = self.tr.borrow();
        g.set_busy(t.busy);
        g.set_err(!t.err.is_empty());
        let shown = if !t.err.is_empty() {
            t.err.clone()
        } else if !t.out.is_empty() {
            t.out.clone()
        } else if t.text.trim().is_empty() {
            say!("Çeviri burada görünür", "The translation shows here").into()
        } else {
            String::new()
        };
        g.set_out(shown.into());
        g.set_ph(t.err.is_empty() && t.out.is_empty());
        g.set_can_copy(!t.out.is_empty() && t.err.is_empty());
        g.set_count(format!("{}/800", js_len(&t.text)).into());
        g.set_foot(sayf!("{} ile çevrildi · Ctrl+Z geri al · Ctrl+Shift+Z yinele", "Translated by {} · Ctrl+Z undo · Ctrl+Shift+Z redo", t.via).into());
    }

    fn tr_schedule(&self, ms: u64) {
        self.tr.borrow().run_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), || {
            with_ctx(|ctx| ctx.tr_run());
        });
    }

    /// app.js `run()`.
    fn tr_run(&self) {
        let c = self.tr_cfg();
        let (text, seq) = {
            let mut t = self.tr.borrow_mut();
            t.seq = t.seq.wrapping_add(1);
            if t.text.trim().is_empty() {
                t.out.clear();
                t.err.clear();
                t.detected.clear();
                t.busy = false;
                (None, t.seq)
            } else {
                t.busy = true;
                (Some(t.text.clone()), t.seq)
            }
        };
        self.tr_paint_out();
        match text {
            Some(text) => self.net.translate(seq, text, c.from, c.to),
            None => self.tr_paint_langs(),
        }
    }

    /// The answer of request `seq`; a newer request (or a closed page) makes it stale.
    pub(crate) fn on_translated(&self, seq: u32, result: Result<Translation, String>) {
        if seq != self.tr.borrow().seq || !self.tr_shown() {
            return;
        }
        let from_auto = self.tr_cfg().from == "auto";
        {
            let mut t = self.tr.borrow_mut();
            t.busy = false;
            match result {
                Err(e) => {
                    t.err = e;
                    t.out.clear();
                }
                Ok(r) => {
                    t.err.clear();
                    t.out = r.text;
                    t.detected = if from_auto { r.detected } else { String::new() };
                    if !r.via.is_empty() {
                        t.via = r.via;
                    }
                }
            }
        }
        self.tr_paint_out();
        self.tr_paint_langs();
    }

    /// `tin.oninput` (the field is cut at 800 like `maxlength`).
    fn tr_edited(&self, v: &str) {
        let clipped = adacik_net::translate::clip(v);
        let cut = clipped.len() != v.len();
        self.tr.borrow_mut().text = clipped;
        if cut {
            self.tr_reload_field();
        }
        self.tr_paint_out();
        self.tr_schedule(TYPE_MS);
        self.tr.borrow().hist_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(REMEMBER_MS),
            || with_ctx(|ctx| ctx.tr.borrow_mut().remember()),
        );
    }

    /// The field shows `TR.text` again (it was replaced from here).
    fn tr_reload_field(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tr>();
        g.set_text(self.tr.borrow().text.as_str().into());
        g.set_gen(g.get_gen().wrapping_add(1));
    }

    /// `setText(v)`.
    fn tr_set_text(&self, v: String) {
        self.tr.borrow_mut().text = v;
        self.tr_reload_field();
        self.tr_paint_out();
        self.tr_schedule(SET_TEXT_MS);
    }

    fn tr_undo(&self) {
        let v = {
            let mut t = self.tr.borrow_mut();
            t.hist_timer.stop();
            t.remember();
            if t.hi == 0 {
                return;
            }
            t.hi -= 1;
            t.hist[t.hi].clone()
        };
        self.tr_set_text(v);
    }

    fn tr_redo(&self) {
        let v = {
            let mut t = self.tr.borrow_mut();
            if t.hi + 1 >= t.hist.len() {
                return;
            }
            t.hi += 1;
            t.hist[t.hi].clone()
        };
        self.tr_set_text(v);
    }

    fn tr_cycle(&self, src: bool, dir: i32) {
        let c = cycle(&self.tr_cfg(), src, dir);
        self.tr_set_cfg(c);
        self.tr.borrow_mut().detected.clear();
        self.tr_paint_langs();
        self.tr_schedule(LANG_MS);
    }

    fn tr_menu_toggle(&self, src: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Tr>();
        let side = if src { 1 } else { 2 };
        if self.tr.borrow().menu == side {
            self.tr_menu_close();
            return;
        }
        let c = self.tr_cfg();
        let cur = if src { &c.from } else { &c.to };
        let list: Vec<TrLang> = LANGS
            .iter()
            .filter(|l| src || l.0 != "auto")
            .map(|(code, name)| TrLang { code: (*code).into(), name: name[lang::english() as usize].into(), on: code == cur })
            .collect();
        g.set_langs(ModelRc::new(VecModel::from(list)));
        g.set_menu(side);
        self.tr.borrow_mut().menu = side;
    }

    fn tr_menu_close(&self) {
        self.tr.borrow_mut().menu = 0;
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Tr>();
            g.set_menu(0);
            g.set_langs(ModelRc::default());
        }
    }

    fn tr_pick(&self, i: i32) {
        let src = self.tr.borrow().menu == 1;
        let code = LANGS.iter().filter(|l| src || l.0 != "auto").nth(i.max(0) as usize).map(|l| l.0);
        let Some(code) = code else { return };
        let c = pick(&self.tr_cfg(), src, code);
        self.tr_set_cfg(c);
        self.tr.borrow_mut().detected.clear();
        self.tr_menu_close();
        self.tr_paint_langs();
        self.tr_schedule(LANG_MS);
    }

    fn tr_swap(&self) {
        let c = self.tr_cfg();
        let replaced = {
            let mut t = self.tr.borrow_mut();
            t.hist_timer.stop();
            t.remember();
            let next = swapped(&c, &t.detected);
            t.detected.clear();
            let prev_out = t.out.clone();
            drop(t);
            self.tr_set_cfg(next);
            let mut t = self.tr.borrow_mut();
            if prev_out.is_empty() {
                false
            } else {
                t.text = prev_out;
                t.remember();
                true
            }
        };
        if replaced {
            self.tr_reload_field();
        }
        self.tr_paint_langs();
        self.tr_paint_out();
        self.tr_schedule(SWAP_MS);
    }

    fn tr_copy(&self) {
        let out = self.tr.borrow().out.clone();
        if out.is_empty() {
            return;
        }
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_clipboard_text(hwnd, &out);
        }
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Tr>().set_copied(true);
        self.tr.borrow().copied_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(COPIED_MS), || {
            with_ctx(|ctx| {
                if let Some(ui) = ctx.ui.upgrade() {
                    ui.global::<Tr>().set_copied(false);
                }
            });
        });
    }
}

/// Connects the `Tr` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Tr>();
    let c = ctx.clone();
    g.on_edited(move |t: SharedString| c.tr_edited(&t));
    let c = ctx.clone();
    g.on_cycle(move |src, d| c.tr_cycle(src, d));
    let c = ctx.clone();
    g.on_menu_toggle(move |src| c.tr_menu_toggle(src));
    let c = ctx.clone();
    g.on_menu_close(move || c.tr_menu_close());
    let c = ctx.clone();
    g.on_pick(move |i| c.tr_pick(i));
    let c = ctx.clone();
    g.on_swap(move || c.tr_swap());
    let c = ctx.clone();
    g.on_copy(move || c.tr_copy());
    let c = ctx.clone();
    g.on_undo(move || c.tr_undo());
    let c = ctx.clone();
    g.on_redo(move || c.tr_redo());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(from: &str, to: &str) -> TrCfg {
        TrCfg { from: from.into(), to: to.into() }
    }

    #[test]
    fn names() {
        assert_eq!(lang_name("tr"), "Türkçe");
        assert_eq!(lang_name("zh-TW"), "Çince");
        assert_eq!(lang_name("xx"), "xx");
    }

    #[test]
    fn defaults_and_keep_unknown_keys() {
        assert_eq!(TrCfg::from_value(None), cfg("auto", "en"));
        let old = json!({"from": "tr", "x": 1});
        let c = TrCfg::from_value(Some(&old));
        assert_eq!(c, cfg("tr", "en"));
        assert_eq!(c.into_value(Some(&old)), json!({"from": "tr", "to": "en", "x": 1}));
    }

    #[test]
    fn cycle_skips_other_side() {
        // auto -> tr -> en(taken) -> de
        assert_eq!(cycle(&cfg("tr", "en"), true, 1).from, "de");
        assert_eq!(cycle(&cfg("auto", "en"), true, -1).from, "id");
        // the target list has no "auto": tr -1 wraps to id
        assert_eq!(cycle(&cfg("auto", "tr"), false, -1).to, "id");
        assert_eq!(cycle(&cfg("en", "de"), false, -1).to, "tr");
    }

    #[test]
    fn pick_and_swap() {
        assert_eq!(pick(&cfg("tr", "en"), true, "en"), cfg("en", "tr"));
        assert_eq!(pick(&cfg("tr", "en"), false, "tr"), cfg("auto", "tr"));
        assert_eq!(swapped(&cfg("auto", "en"), "tr"), cfg("en", "tr"));
        assert_eq!(swapped(&cfg("auto", "tr"), ""), cfg("tr", "en"));
        assert_eq!(swapped(&cfg("de", "fr"), "x"), cfg("fr", "de"));
    }
}
