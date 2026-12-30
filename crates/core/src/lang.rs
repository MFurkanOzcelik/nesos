//! The interface language. Every text is written in both, side by side: `say!("Bugün", "Today")`
//! here, `Lang.en ? "Today" : "Bugün"` in the markup. A missing half does not compile, and there is
//! no table to load.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Values of the `language` setting; "system" is Turkish on a Turkish Windows and English elsewhere.
pub const LANGS: [&str; 3] = ["system", "tr", "en"];

/// The currency of the user's country ("USD"); `None` until told, and never asked for in Turkish.
static MONEY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

// Debug builds (the tests) can speak English on one thread while others go on in Turkish.
#[cfg(debug_assertions)]
thread_local! {
    static HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn english() -> bool {
    #[cfg(debug_assertions)]
    if HERE.get() {
        return true;
    }
    ENGLISH.load(Relaxed)
}

/// Takes the setting over; `windows_turkish` is asked only for "system".
pub fn choose(setting: &str, windows_turkish: impl FnOnce() -> bool) {
    let en = match setting {
        "tr" => false,
        "en" => true,
        _ => !windows_turkish(),
    };
    ENGLISH.store(en, Relaxed);
}

/// The Windows region's currency, for prices shown in the user's own money.
pub fn set_money(code: Option<String>) {
    if let Ok(mut m) = MONEY.lock() {
        *m = code;
    }
}

/// What prices are turned into: the lira in Turkish, else the money of the Windows region.
pub fn home_money() -> String {
    if !english() {
        return "TRY".into();
    }
    MONEY.lock().ok().and_then(|m| m.clone()).unwrap_or_else(|| "USD".into())
}

/// Runs `f` with English texts on this thread (tests only).
#[cfg(debug_assertions)]
pub fn in_english<T>(f: impl FnOnce() -> T) -> T {
    HERE.set(true);
    let r = f();
    HERE.set(false);
    r
}

/// A fixed text in the interface language.
#[macro_export]
macro_rules! say {
    ($tr:expr, $en:expr $(,)?) => {
        if $crate::lang::english() { $en } else { $tr }
    };
}

/// `format!` in the interface language; both texts use every argument.
#[macro_export]
macro_rules! sayf {
    ($tr:literal, $en:literal $(, $($a:tt)*)?) => {
        if $crate::lang::english() { format!($en $(, $($a)*)?) } else { format!($tr $(, $($a)*)?) }
    };
}

const MONTHS: [[&str; 2]; 12] = [
    ["Ocak", "January"],
    ["Şubat", "February"],
    ["Mart", "March"],
    ["Nisan", "April"],
    ["Mayıs", "May"],
    ["Haziran", "June"],
    ["Temmuz", "July"],
    ["Ağustos", "August"],
    ["Eylül", "September"],
    ["Ekim", "October"],
    ["Kasım", "November"],
    ["Aralık", "December"],
];
/// Sunday first, like JS `getDay()`.
const WEEKDAYS: [[&str; 3]; 7] = [
    ["Pazar", "Sunday", "Paz"],
    ["Pazartesi", "Monday", "Pzt"],
    ["Salı", "Tuesday", "Sal"],
    ["Çarşamba", "Wednesday", "Çar"],
    ["Perşembe", "Thursday", "Per"],
    ["Cuma", "Friday", "Cum"],
    ["Cumartesi", "Saturday", "Cmt"],
];

/// The first three letters.
fn three(s: &'static str) -> &'static str {
    s.char_indices().nth(3).map_or(s, |(i, _)| &s[..i])
}

/// `m` is 1..=12; empty for anything else.
pub fn month(m: usize) -> &'static str {
    MONTHS.get(m.wrapping_sub(1)).map_or("", |n| n[english() as usize])
}

/// "Oca", "Jan".
pub fn month_short(m: usize) -> &'static str {
    three(month(m))
}

/// `d` is 0..=6 from Sunday; empty for anything else.
pub fn weekday(d: usize) -> &'static str {
    WEEKDAYS.get(d).map_or("", |n| n[english() as usize])
}

/// "Pzt", "Mon".
pub fn weekday_short(d: usize) -> &'static str {
    WEEKDAYS.get(d).map_or("", |n| if english() { three(n[1]) } else { n[2] })
}

/// `s` in capitals: a Turkish i keeps its dot, an English one loses it.
pub fn upper(s: &str) -> String {
    if english() {
        return s.to_uppercase();
    }
    s.replace('i', "İ").to_uppercase()
}

/// The decimal mark of the numbers we write.
pub fn point() -> char {
    if english() { '.' } else { ',' }
}

/// "%80", "80%".
pub fn percent(n: impl std::fmt::Display) -> String {
    sayf!("%{n}", "{n}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_both_languages() {
        assert_eq!((month(8), month_short(8), month(13)), ("Ağustos", "Ağu", ""));
        assert_eq!((weekday(1), weekday_short(1), weekday(9)), ("Pazartesi", "Pzt", ""));
        assert_eq!((upper("birim"), point(), percent(5)), ("BİRİM".into(), ',', "%5".into()));
        in_english(|| {
            assert_eq!((month(8), month_short(5)), ("August", "May"));
            assert_eq!((weekday(0), weekday_short(3)), ("Sunday", "Wed"));
            assert_eq!((upper("birim"), point(), percent(5)), ("BIRIM".into(), '.', "5%".into()));
            let n = 3;
            assert_eq!(sayf!("{n} öğe, {}", "{n} items, {}", "x"), "3 items, x");
        });
        assert_eq!(say!("Bugün", "Today"), "Bugün");
    }
}
