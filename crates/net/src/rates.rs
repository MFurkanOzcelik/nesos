//! main.js `fx:rates`: ExchangeRate-API's open endpoint (daily USD table, no key).
//!
//! It has neither gold nor yesterday. Both come from the open currency-api tables (daily files on
//! jsDelivr, no key), which can be asked for by date. They are extras: without them the page only
//! lacks the gold row and the arrows.

use std::time::Duration;

use adacik_core::lang;
use adacik_core::rates::{FxCache, GOLD};
use adacik_core::calendar::{civil_from_days, days_from_civil};
use serde_json::Value;

use crate::http;

const URL: &str = "https://open.er-api.com/v6/latest/USD";
/// main.js `getJson(url, 12000)`.
const TIMEOUT: Duration = Duration::from_secs(12);
/// main.js `getJson` sends this User-Agent.
const USER_AGENT: &str = "Mozilla/5.0 Nesos";
const EXTRA_TIMEOUT: Duration = Duration::from_secs(5);
/// Grams in the troy ounce gold is traded in.
const OUNCE: f64 = 31.103_476_8;

/// `day`: "latest" or "2026-12-31".
fn day_url(day: &str) -> String {
    format!("https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@{day}/v1/currencies/usd.min.json")
}

/// The day before "2027-01-01".
fn day_before(date: &str) -> Option<String> {
    let mut p = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) - 1);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Units per dollar in one day's table; gold in grams.
fn per_dollar(j: &Value, code: &str) -> Option<f64> {
    let of = |k: &str| j.get("usd")?.get(k)?.as_f64().filter(|v| *v > 0.0);
    if code == GOLD { of("xau").map(|v| v * OUNCE) } else { of(&code.to_lowercase()) }
}

/// Gold and the last two days of the currencies the page shows.
fn extras(c: &http::Client, table: &mut FxCache) {
    let get = |day: &str| {
        c.get_json(&day_url(day), EXTRA_TIMEOUT).map_err(|e| crate::weather::log("rates by day", &e)).ok()
    };
    let Some(last) = get("latest") else { return };
    if let Some(v) = per_dollar(&last, GOLD) {
        table.rates.push((GOLD.into(), v));
    }
    let Some(before) = last.get("date").and_then(Value::as_str).and_then(day_before).and_then(|d| get(&d)) else { return };
    table.days = days(&last, &before, &lang::home_money());
}

fn days(last: &Value, before: &Value, home: &str) -> Vec<(String, f64, f64)> {
    let mut codes = vec!["USD", "EUR", "GBP", "CHF", "TRY", GOLD];
    if !codes.contains(&home) {
        codes.push(home);
    }
    codes.into_iter().filter_map(|k| Some((k.to_string(), per_dollar(last, k)?, per_dollar(before, k)?))).collect()
}

/// `j.result === 'success'` -> the stored shape.
fn parse(j: &Value, now: i64) -> Option<FxCache> {
    if j.get("result").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let rates = j
        .get("rates")?
        .as_object()?
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
        .collect();
    let updated = j.get("time_last_update_unix").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0;
    Some(FxCache { base: "USD".into(), rates, updated: updated as i64, fetched_at: now, days: Vec::new() })
}

/// `first` gets the plain table, so nobody waits for the extras.
pub fn fetch(now: impl Fn() -> i64, first: impl FnOnce(FxCache)) -> Option<FxCache> {
    let got = http::Client::new(USER_AGENT).and_then(|c| c.get_json(URL, TIMEOUT).map(|j| (c, j)));
    match got {
        Ok((c, j)) => {
            let mut table = parse(&j, now())?;
            first(table.clone());
            extras(&c, &mut table);
            Some(table)
        }
        Err(e) => {
            crate::weather::log("exchange rates", &e);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gold_and_the_day_before() {
        assert_eq!(day_before("2027-01-01").as_deref(), Some("2026-12-31"));
        assert_eq!(day_before("2028-03-01").as_deref(), Some("2028-02-29"));
        assert_eq!(day_before("latest"), None);
        let (a, b) = (json!({"date": "x", "usd": {"try": 50, "eur": 0.5, "xau": 0.001}}), json!({"usd": {"try": 40, "xau": 0.002}}));
        assert_eq!(per_dollar(&a, GOLD), Some(0.001 * OUNCE));
        let d = days(&a, &b, "TRY");
        assert_eq!(d.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), ["TRY", GOLD]);
        assert_eq!((d[0].1, d[0].2), (50.0, 40.0));
    }

    /// Real request; run with `--ignored`.
    #[test]
    #[ignore]
    fn live_rates() {
        let c = fetch(|| 1, |t| assert!(t.days.is_empty())).expect("rates");
        let of = |k: &str| c.rates.iter().find(|r| r.0 == k).map(|r| r.1).expect("rate");
        let gram = of("TRY") / of(GOLD);
        println!("a gram of gold: {gram:.0} TRY, {:?}", c.change(GOLD, "TRY"));
        assert!(gram > 100.0);
        assert!(c.change("USD", "TRY").is_some_and(|p| p.abs() < 30.0));
    }

    #[test]
    fn parses_the_open_endpoint() {
        let j = json!({"result": "success", "time_last_update_unix": 1764547351, "base_code": "USD",
            "rates": {"USD": 1, "TRY": 42.45}});
        let c = parse(&j, 9).unwrap();
        assert_eq!(c.updated, 1764547351000);
        assert_eq!(c.fetched_at, 9);
        assert_eq!(c.rates, vec![("USD".to_string(), 1.0), ("TRY".to_string(), 42.45)]);
        assert_eq!(parse(&json!({"result": "error"}), 0), None);
    }
}
