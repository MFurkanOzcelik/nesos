//! The currency page (app.js vFx, main.js `fx:rates`). Parsing and maths are `adacik_tools::fx`;
//! this module keeps the rates and moves values to the `Fx` global.
//!
//! Rates come from the state file's `fxCache` while it is younger than 6 hours; otherwise one
//! `adacik-net` thread fetches them when the page opens. The lookup table for the converter
//! (~170 entries) is built only while the page is open.

use std::rc::Rc;

use adacik_core::event::Patch;
use adacik_core::rates::{self, FxCache};
use adacik_tools::fx::{FxOutcome, Rates, fx_eval, fx_money};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Fx, FxPop, Island, now_ms};
use adacik_core::{lang, say};

/// vFx `POP`: the pairs under the field.
fn pop() -> Vec<(&'static str, String)> {
    let home = lang::home_money();
    // The first two pairs of these that are not the home money, then the pair of the two.
    ["USD", "EUR", "GBP"].into_iter().filter(|a| *a != home).map(|a| (a, home.clone())).chain([("EUR", "USD".into())]).collect()
}

pub(crate) struct FxState {
    cache: Option<FxCache>,
    /// `FX.rates` is set this session (conversions work, the caption shows a date).
    loaded: bool,
    updated: i64,
    stale: bool,
    err: String,
    busy: bool,
    /// `FX.q`: the field, kept for the session.
    q: String,
    /// The table `fx_eval` reads; only while the page is open.
    table: Option<Rates>,
    /// `FX.last`: the result to copy (text, raw value).
    last: Option<(String, f64)>,
}

impl FxState {
    pub(crate) fn new(cache: Option<FxCache>) -> FxState {
        FxState {
            cache,
            loaded: false,
            updated: 0,
            stale: false,
            err: String::new(),
            busy: false,
            q: String::new(),
            table: None,
            last: None,
        }
    }

    /// The rates of `cache` take effect (`FX.rates = r.rates`, ...).
    fn take_cache(&mut self, stale: bool) {
        let Some(c) = &self.cache else { return };
        self.loaded = true;
        self.updated = c.updated;
        self.stale = stale;
        self.err.clear();
    }
}

/// `String(+x.toFixed(2))`.
fn fixed2(v: f64) -> String {
    let n: f64 = format!("{v:.2}").parse().unwrap_or(v);
    if n == 0.0 { "0".into() } else { format!("{n}") }
}

impl Ctx {
    fn fx_clipboard(&self, text: &str) {
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_clipboard_text(hwnd, text);
        }
    }

    /// The stored rates are young enough to use as they are.
    pub(crate) fn fx_fresh(&self) -> bool {
        self.fx.borrow().cache.as_ref().is_some_and(|c| c.fresh(now_ms()))
    }

    /// Asks for new rates, once at a time; [`Ctx::on_rates`] gets the answer.
    pub(crate) fn fx_fetch(&self) {
        if !std::mem::replace(&mut self.fx.borrow_mut().busy, true) {
            self.net.rates();
        }
    }

    pub(crate) fn fx_cache<T>(&self, f: impl FnOnce(&FxCache) -> T) -> Option<T> {
        self.fx.borrow().cache.as_ref().map(f)
    }

    /// vFx opened: paint with what is known, then `fx:rates` (cache or fetch).
    pub(crate) fn fx_enter(&self) {
        if self.fx_fresh() {
            self.fx.borrow_mut().take_cache(false);
        } else {
            self.fx_fetch();
        }
        self.fx_table();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fx>().set_q(self.fx.borrow().q.as_str().into());
        }
        self.fx_paint();
        self.fx_pop();
    }

    pub(crate) fn fx_leave(&self) {
        {
            let mut f = self.fx.borrow_mut();
            f.table = None;
            f.last = None;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fx>().set_pop(ModelRc::default());
        }
    }

    /// (Re)builds the converter's table from the cache once rates are in use.
    fn fx_table(&self) {
        let mut f = self.fx.borrow_mut();
        f.table = match (&f.cache, f.loaded) {
            (Some(c), true) => Some(c.rates.iter().cloned().collect()),
            _ => None,
        };
    }

    pub(crate) fn on_rates(&self, r: Option<FxCache>) {
        let ok = r.is_some();
        {
            let mut f = self.fx.borrow_mut();
            f.busy = false;
            match r {
                Some(c) => {
                    self.save(Patch::Set { key: "fxCache".into(), value: c.to_value() });
                    f.cache = Some(c);
                    f.take_cache(false);
                }
                // The stored table, marked "(çevrimdışı)"; without one, the error.
                None if f.cache.is_some() => f.take_cache(true),
                None => f.err = rates::err_text().into(),
            }
        }
        self.smart_rates();
        self.cmd_rates(ok);
        let Some(ui) = self.ui.upgrade() else { return };
        if ui.get_mounted() && ui.get_view() == "fx" {
            self.fx_table();
            self.fx_paint();
            self.fx_pop();
        }
    }

    /// The caption under / beside the result: source and date of the rates.
    fn fx_caption(&self) -> String {
        let f = self.fx.borrow();
        if !f.err.is_empty() {
            return f.err.clone();
        }
        if f.updated == 0 {
            return say!("Kurlar yükleniyor…", "Loading rates…").into();
        }
        let (d, today) = (adacik_win::local_stamp(f.updated), adacik_win::local_stamp(now_ms()));
        let when = if (d.year, d.month, d.day) == (today.year, today.month, today.day) {
            say!("bugün", "today").to_string()
        } else {
            format!("{} {}", d.day, lang::month_short(d.month as usize))
        };
        format!("ExchangeRate-API · {when}{}", if f.stale { say!(" (çevrimdışı)", " (offline)") } else { "" })
    }

    /// vFx `paint()`.
    fn fx_paint(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (r, empty) = {
            let f = self.fx.borrow();
            (fx_eval(&f.q, f.table.as_ref()), f.q.trim().is_empty())
        };
        let (out, err, fx, last) = match r {
            None => (String::new(), false, false, None),
            // `{ pending: true }` has no `fx` flag: no caption while rates load.
            Some(FxOutcome::Pending) => ("…".to_string(), false, false, None),
            Some(FxOutcome::Error(e)) => (e, true, false, None),
            Some(FxOutcome::Money { text, raw, .. }) => (text.clone(), false, true, Some((text, raw))),
            Some(FxOutcome::Plain { text, raw }) => (text.clone(), false, false, Some((text, raw))),
        };
        let src = if fx || empty { self.fx_caption() } else { String::new() };
        let has = last.is_some();
        self.fx.borrow_mut().last = last;
        let g = ui.global::<Fx>();
        g.set_out(out.into());
        g.set_err(err);
        g.set_has(has);
        g.set_src(src.into());
    }

    /// The popular pairs (only once there are rates).
    fn fx_pop(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let rows: Vec<FxPop> = match &self.fx.borrow().table {
            Some(t) => pop()
                .into_iter()
                .map(|(a, b)| {
                    let rate = |k: &str| t.get(k).copied().unwrap_or(f64::NAN);
                    FxPop {
                        label: format!("1 {a}").into(),
                        value: fx_money(rate(&b) / rate(a), &b).into(),
                        q: format!("1 {} to {}", a.to_lowercase(), b.to_lowercase()).into(),
                    }
                })
                .collect(),
            None => Vec::new(),
        };
        ui.global::<Fx>().set_pop(ModelRc::new(VecModel::from(rows)));
    }

    fn fx_edited(&self, q: &str) {
        self.fx.borrow_mut().q = q.to_string();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fx>().set_q(SharedString::from(q));
        }
        self.fx_paint();
    }

    /// Enter: the number, rounded to 2 decimals, to the clipboard.
    fn fx_enter_key(&self) {
        let Some((_, raw)) = self.fx.borrow().last.clone() else { return };
        self.fx_clipboard(&fixed2(raw));
        self.toast(say!("Kopyalandı", "Copied"));
    }

    /// The copy button: the result as shown.
    fn fx_copy(&self) {
        let Some((text, _)) = self.fx.borrow().last.clone() else { return };
        self.fx_clipboard(&text);
        self.toast(say!("Kopyalandı", "Copied"));
    }
}

pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Fx>();
    let c = ctx.clone();
    g.on_edited(move |q: SharedString| c.fx_edited(&q));
    let c = ctx.clone();
    g.on_enter(move || c.fx_enter_key());
    let c = ctx.clone();
    g.on_copy(move || c.fx_copy());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_copy_like_js() {
        assert_eq!(fixed2(4000.0), "4000");
        assert_eq!(fixed2(12.345678), "12.35");
        assert_eq!(fixed2(0.001), "0");
        assert_eq!(fixed2(-0.001), "0");
        assert_eq!(fixed2(1.5), "1.5");
    }
}
