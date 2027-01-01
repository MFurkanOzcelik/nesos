//! The currency page (app.js vFx, main.js `fx:rates`). Parsing and maths are `adacik_tools::fx`;
//! this module keeps the rates and moves values to the `Fx` global.
//!
//! Rates come from the state file's `fxCache` while it is younger than 6 hours; otherwise one
//! `adacik-net` thread fetches them when the page opens. The lookup table for the converter
//! (~170 entries) is built only while the page is open.

use std::rc::Rc;

use adacik_core::event::Patch;
use adacik_core::rates::{self, FxCache, GOLD};
use adacik_tools::command;
use adacik_tools::fx::{FxOutcome, Rates, fx_ask, fx_eval, fx_money, fx_name};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Fx, FxDay, Island, now_ms};
use adacik_core::{lang, say, sayf};

/// The day's rates beside the result: three currencies that are not the home money, and gold.
fn daily() -> Vec<&'static str> {
    let home = lang::home_money();
    ["USD", "EUR", "GBP", "CHF"].into_iter().filter(|a| *a != home).take(3).chain([GOLD]).collect()
}

fn daily_name(code: &str) -> &'static str {
    match code {
        "USD" => say!("Dolar", "Dollar"),
        "EUR" => "Euro",
        "GBP" => say!("Sterlin", "Pound"),
        "CHF" => say!("İsviçre frangı", "Swiss franc"),
        _ => say!("Gram altın", "Gold, 1 g"),
    }
}

/// The result on the page: what was asked, and the numbers to copy and to turn around.
struct Shown {
    text: String,
    raw: f64,
    /// From, to and the rate; `None` for plain maths.
    pair: Option<(String, String, f64)>,
}

pub(crate) struct FxState {
    cache: Option<FxCache>,
    /// `FX.rates` is set this session (conversions work, the caption shows a date).
    loaded: bool,
    updated: i64,
    stale: bool,
    err: String,
    busy: bool,
    /// New rates were asked for in this session.
    tried: bool,
    /// `FX.q`: the field, kept for the session.
    q: String,
    /// The table `fx_eval` reads; only while the page is open.
    table: Option<Rates>,
    /// `FX.last`: the result to copy or to turn around.
    last: Option<Shown>,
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
            tried: false,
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
        let mut f = self.fx.borrow_mut();
        f.tried = true;
        if !std::mem::replace(&mut f.busy, true) {
            self.net.rates();
        }
    }

    pub(crate) fn fx_cache<T>(&self, f: impl FnOnce(&FxCache) -> T) -> Option<T> {
        self.fx.borrow().cache.as_ref().map(f)
    }

    /// vFx opened: paint with what is known, then `fx:rates` (cache or fetch).
    pub(crate) fn fx_enter(&self) {
        // Older ones too: the caption has their day, and new ones are on their way.
        self.fx.borrow_mut().take_cache(false);
        // Also a young table without yesterday in it (the source was out of reach, or an older
        // version stored it), but only once.
        let bare = {
            let f = self.fx.borrow();
            !f.tried && f.cache.as_ref().is_some_and(|c| c.days.is_empty())
        };
        if bare || !self.fx_fresh() {
            self.fx_fetch();
        }
        self.fx_table();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fx>().set_q(self.fx.borrow().q.as_str().into());
        }
        self.fx_paint();
        self.fx_days();
    }

    pub(crate) fn fx_leave(&self) {
        {
            let mut f = self.fx.borrow_mut();
            f.table = None;
            f.last = None;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Fx>().set_days(ModelRc::default());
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
                Some(mut c) => {
                    // The first of two answers: gold and the day before stay as they were until
                    // the second one is here.
                    if let Some(old) = f.cache.take().filter(|o| o.fetched_at != c.fetched_at && c.days.is_empty()) {
                        c.rates.extend(old.rates.into_iter().filter(|r| r.0 == GOLD));
                        c.days = old.days;
                    }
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
            self.fx_days();
        }
    }

    /// The header's caption: when the rates are from.
    fn fx_caption(&self) -> String {
        let f = self.fx.borrow();
        if !f.err.is_empty() {
            return String::new();
        }
        if f.updated == 0 {
            return say!("Kurlar yükleniyor…", "Loading rates…").into();
        }
        let (d, today) = (adacik_win::local_stamp(f.updated), adacik_win::local_stamp(now_ms()));
        let when = if (d.year, d.month, d.day) == (today.year, today.month, today.day) {
            sayf!("Bugün {:02}:{:02}", "Today {:02}:{:02}", d.hour, d.minute)
        } else {
            format!("{} {}", d.day, lang::month_short(d.month as usize))
        };
        sayf!("{when} kuru{}", "Rates: {when}{}", if f.stale { say!(" (çevrimdışı)", " (offline)") } else { "" })
    }

    /// vFx `paint()`: the card with the result.
    fn fx_paint(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (r, empty, fail) = {
            let f = self.fx.borrow();
            let read = |q: &str| fx_eval(q, f.table.as_ref());
            // what the command bar understands ("iki bin lirayla kaç dolar") works here too
            let said = || read(&command::plain(&f.q)).filter(|r| !matches!(r, FxOutcome::Error(_)));
            let r = match read(&f.q) {
                None => said(),
                Some(FxOutcome::Error(e)) => said().or(Some(FxOutcome::Error(e))),
                r => r,
            };
            (r, f.q.trim().is_empty(), f.err.clone())
        };
        let g = ui.global::<Fx>();
        let (mut asked, mut note, mut last) = (String::new(), String::new(), None);
        match r {
            _ if !fail.is_empty() => note = fail,
            None if empty => {}
            None => note = say!("Bunu anlayamadım. Örneğin: 100 dolar kaç tl", "I could not read that. For example: 100 usd to eur").into(),
            Some(FxOutcome::Pending) => note = say!("Kurlar yükleniyor…", "Loading rates…").into(),
            Some(FxOutcome::Error(e)) => note = e,
            Some(FxOutcome::Money { text, raw, from, to, rate }) if raw.is_finite() => {
                let n = format!("{:.2}", raw / rate).parse().unwrap_or(raw / rate);
                // English names are plurals
                let name = if n == 1.0 && from != GOLD { say!(fx_name(&from), from.clone()) } else { fx_name(&from) };
                asked = format!("{} {name}", adacik_tools::calc::nfmt(n));
                last = Some(Shown { text, raw, pair: Some((from, to, rate)) });
            }
            // no rate for it
            Some(FxOutcome::Money { from, to, .. }) => note = sayf!("{from} ile {to} arasında kur yok", "No rate between {from} and {to}"),
            Some(FxOutcome::Plain { text, raw }) => last = Some(Shown { text, raw, pair: None }),
        }
        g.set_asked(asked.into());
        g.set_note(note.into());
        g.set_out(last.as_ref().map_or(SharedString::new(), |l| l.text.as_str().into()));
        g.set_rate(match last.as_ref().and_then(|l| l.pair.as_ref()) {
            Some((from, to, rate)) => {
                let one = if from == GOLD { say!("1 gram altın", "1 g of gold").to_string() } else { format!("1 {from}") };
                format!("{one} = {}", fx_money(*rate, to)).into()
            }
            None => SharedString::new(),
        });
        g.set_src(self.fx_caption().into());
        self.fx.borrow_mut().last = last;
    }

    /// The day's rates, and where they went since yesterday (only once there are rates).
    fn fx_days(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let home = lang::home_money();
        let f = self.fx.borrow();
        let rows: Vec<FxDay> = match (&f.table, &f.cache) {
            (Some(t), Some(c)) => daily()
                .into_iter()
                .filter_map(|code| {
                    let rate = t.get(&home)? / t.get(code)?;
                    let change = c.change(code, &home);
                    let tenths = change.map_or(0.0, |p| (p.abs() * 10.0).round() / 10.0);
                    Some(FxDay {
                        code: code.into(),
                        name: daily_name(code).into(),
                        value: fx_money(rate, &home).into(),
                        change: change.map_or(SharedString::new(), |_| {
                            if tenths == 0.0 {
                                return say!("değişmedi", "no change").into();
                            }
                            lang::percent(&format!("{tenths:.1}").replace('.', &lang::point().to_string())).into()
                        }),
                        way: if tenths == 0.0 { 0 } else if change > Some(0.0) { 1 } else { -1 },
                        q: fx_ask(1.0, code, &home).into(),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        ui.global::<Fx>().set_days(ModelRc::new(VecModel::from(rows)));
    }

    /// "Çevir": the other way around, with the same amount.
    fn fx_turn(&self) {
        let q = match &self.fx.borrow().last {
            Some(Shown { raw, pair: Some((from, to, rate)), .. }) => fx_ask(raw / rate, to, from),
            _ => return,
        };
        self.fx_say(&q);
    }

    /// Puts a question into the field.
    fn fx_say(&self, q: &str) {
        self.fx_edited(q);
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Fx>();
            g.set_load(g.get_load().wrapping_add(1));
        }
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
        let Some(raw) = self.fx.borrow().last.as_ref().map(|l| l.raw) else { return };
        self.fx_clipboard(&fixed2(raw));
        self.toast(say!("Kopyalandı", "Copied"));
    }

    /// The copy button: the result as shown.
    fn fx_copy(&self) {
        let Some(text) = self.fx.borrow().last.as_ref().map(|l| l.text.clone()) else { return };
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
    let c = ctx.clone();
    g.on_turn(move || c.fx_turn());
    let c = ctx.clone();
    g.on_say(move |q: SharedString| c.fx_say(&q));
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
