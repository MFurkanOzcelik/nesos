//! "Akıllı kopya": the closed island offers the one obvious thing to do with what was just copied
//! (not in Electron; the user chose look "A", a pill with one button). What a text is, is decided
//! by `core::smart`; this module shows it and does what its button says.
//!
//! It takes the place of the "copied" note. Nothing leaves the PC before the button is pressed;
//! only a price asks for the exchange rates (without saying which price).

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::calendar::civil_from_days;
use adacik_core::closed::{self, Mode};
use adacik_core::rates::FxCache;
use adacik_core::smart::{self, Offer};
use adacik_tools::fx::{fx_code, fx_money};
use slint::ComponentHandle;

use crate::shot::{ActTarget, Tint, icon};
use crate::{Ctx, Island, Smart, now_ms, with_ctx};
use adacik_core::{lang, say};

/// A price waits this long for the rates; later nobody remembers copying it.
const WAIT: Duration = Duration::from_secs(6);
/// Rates older than this are not shown without their date, and the pill has no room for one.
const OLD_MS: i64 = 24 * 3600 * 1000;

#[derive(Default)]
pub(crate) struct SmartState {
    /// The offer on the island, and what it copies (price, colour) or translates.
    cur: Option<(Offer, String)>,
    /// A price waiting for the rates: when, the copied text, amount and code.
    price: Option<(Instant, String, f64, String)>,
    timer: slint::Timer,
}

fn lang(l: &str) -> &'static str {
    match l {
        "en" => say!("İngilizce metin", "English text"),
        "de" => say!("Almanca metin", "German text"),
        "fr" => say!("Fransızca metin", "French text"),
        "es" => say!("İspanyolca metin", "Spanish text"),
        "ru" => say!("Rusça metin", "Russian text"),
        "ar" => say!("Arapça metin", "Arabic text"),
        "el" => say!("Yunanca metin", "Greek text"),
        "ko" => say!("Korece metin", "Korean text"),
        "ja" => say!("Japonca metin", "Japanese text"),
        "zh" => say!("Çince metin", "Chinese text"),
        _ => say!("Yabancı metin", "Foreign text"),
    }
}

/// The price in the user's own money.
fn at_home(c: &FxCache, v: f64, code: &str) -> Option<String> {
    let rate = |k: &str| c.rates.iter().find(|r| r.0 == k).map(|r| r.1).filter(|r| *r > 0.0);
    let home = lang::home_money();
    Some(fx_money(v * rate(&home)? / rate(code)?, &home))
}

impl Ctx {
    /// A text was copied. False when there is nothing to offer (the plain note is shown then).
    pub(crate) fn smart_copy(&self, text: &str) -> bool {
        if !self.settings.borrow().smart_copy || self.open.get() || self.dnd_on() || self.own_write_quiet() {
            return false;
        }
        let at = adacik_win::local_stamp(now_ms());
        let today = adacik_core::calendar::days_from_civil(at.year as i64, at.month as i64, at.day as i64);
        let now = at.hour as i64 * 60 + at.minute as i64;
        let Some(offer) = smart::read(text, today, now, |c| fx_code(c, None)) else { return false };
        let text = text.trim();
        match offer {
            Offer::Money(v, code) => {
                self.smart.borrow_mut().price = Some((Instant::now(), text.into(), v, code));
                if self.fx_fresh() { self.smart_rates() } else { self.fx_fetch() }
            }
            Offer::Date(ref e) => {
                let (y, m, d) = civil_from_days(e.day);
                let mut s = format!("{d} {}", lang::month_short(m as usize));
                if e.day - today > 300 {
                    s += &format!(" {y}");
                }
                if e.t.contains(':') {
                    s += &format!(", {}", e.t);
                }
                let label = if e.text.is_empty() { say!("Takvimde aç", "Open in calendar") } else { say!("Takvime ekle", "Add to calendar") };
                self.smart_show(offer, "", &s, icon::CALENDAR, label);
            }
            Offer::Link(ref url) => {
                let place = adacik_core::remind::place(url);
                self.smart_show(offer, "", &place, icon::LINK, say!("Sonra hatırlat", "Remind later"));
            }
            Offer::Color(_, ref other) => {
                let other = other.clone();
                self.smart_show(offer, &other, &other, "", say!("Kopyala", "Copy"));
            }
            Offer::Foreign(l) => self.smart_show(offer, text, lang(l), icon::TRANSLATE, say!("Çevir", "Translate")),
        }
        true
    }

    /// The rates are here, or did not come: the price that waited for them.
    pub(crate) fn smart_rates(&self) {
        let Some((at, text, v, code)) = self.smart.borrow_mut().price.take() else { return };
        if at.elapsed() > WAIT || self.open.get() || self.dnd_on() {
            return;
        }
        let sum = self.fx_cache(|c| (now_ms() - c.fetched_at < OLD_MS).then(|| at_home(c, v, &code)).flatten()).flatten();
        match sum {
            Some(s) => self.smart_show(Offer::Money(v, code), &s, &format!("{text} = {s}"), icon::MONEY, say!("Kopyala", "Copy")),
            None => self.copy_note(None, adacik_core::clips::js_len(&text)),
        }
    }

    fn smart_show(&self, offer: Offer, value: &str, text: &str, ic: &str, button: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Smart>();
        g.set_text(text.into());
        g.set_icon(ic.into());
        g.set_button(button.into());
        if let Offer::Color(c, _) = offer {
            g.set_color(crate::rgb(c));
        }
        self.smart.borrow_mut().cur = Some((offer, value.into()));
        self.closed.borrow_mut().offer_w = Some(ui.get_smart_w());
        self.refresh_closed();
        // Copied with the cursor on the island already: it stays until that leaves.
        self.smart_wait(smart::SHOWN_MS);
        if self.hovering.get() {
            self.smart_hover(true);
        }
    }

    fn smart_wait(&self, ms: u64) {
        self.smart.borrow().timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), || {
            with_ctx(|ctx| ctx.smart_end());
        });
    }

    fn smart_end(&self) {
        {
            let mut st = self.smart.borrow_mut();
            st.timer.stop();
            st.cur = None;
        }
        if self.closed.borrow_mut().offer_w.take().is_some() {
            self.refresh_closed();
        }
    }

    /// The cursor came onto the offer (it waits then) or left. True when the panel must not open.
    pub(crate) fn smart_hover(&self, on: bool) -> bool {
        if self.smart.borrow().cur.is_none() {
            return false;
        }
        if !on {
            self.smart_wait(smart::LEFT_MS);
            return false;
        }
        let shown = !self.open.get() && closed::mode(&self.closed.borrow(), &self.settings.borrow()) == Mode::Offer;
        if shown {
            self.smart.borrow().timer.stop();
        }
        shown
    }

    /// The button.
    fn smart_act(self: &Rc<Self>) {
        let Some((offer, value)) = self.smart.borrow_mut().cur.take() else { return };
        self.smart_end();
        let Some(ui) = self.ui.upgrade() else { return };
        // The cursor is where the panel or the next banner appears; its old wait is over.
        Ctx::bump(&self.hover_gen);
        match offer {
            Offer::Money(..) | Offer::Color(..) => {
                self.own_clip_text(&value);
                self.banner(icon::CHECK, Tint::Ok, say!("Kopyalandı", "Copied"), &value, ActTarget::None, 1800);
            }
            Offer::Date(e) if e.text.is_empty() => {
                self.cal_open_day(&ui, e.day, &e.t);
                self.open_panel();
            }
            Offer::Date(e) => {
                let text = e.text.clone();
                self.cal_put(e);
                self.banner(
                    icon::CHECK,
                    Tint::Ok,
                    say!("Takvime eklendi", "Added to the calendar"),
                    &text,
                    ActTarget::Page("calendar", say!("Takvim", "Calendar")),
                    2800,
                );
            }
            Offer::Link(url) => {
                self.rem_new(&url, "");
                self.open_panel();
            }
            Offer::Foreign(_) => {
                self.tr_open(&ui, &value);
                self.open_panel();
            }
        }
    }

    /// `ADACIK_TEST_COPY=<text>`: taken as copied 3 s after the start, without the clipboard.
    pub(crate) fn smart_start(&self) {
        if let Ok(t) = std::env::var("ADACIK_TEST_COPY") {
            slint::Timer::single_shot(Duration::from_secs(3), move || {
                with_ctx(|ctx| {
                    if !ctx.smart_copy(&t) {
                        ctx.copy_note(None, adacik_core::clips::js_len(&t));
                    }
                });
            });
        }
    }
}

/// Connects the `Smart` global's callback.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let c = ctx.clone();
    ui.global::<Smart>().on_act(move || c.smart_act());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_in_lira() {
        let c = FxCache {
            rates: vec![("USD".into(), 1.0), ("TRY".into(), 40.0), ("EUR".into(), 0.8)],
            ..Default::default()
        };
        assert_eq!(at_home(&c, 49.0, "USD"), Some(fx_money(1960.0, "TRY")));
        assert_eq!(at_home(&c, 10.0, "EUR"), Some(fx_money(500.0, "TRY")));
        assert_eq!(at_home(&c, 10.0, "XXX"), None);
    }
}
