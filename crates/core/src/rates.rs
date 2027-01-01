//! Exchange rates as main.js keeps them in the state file (`fxCache`):
//! `{ base: 'USD', rates: {CODE: rate}, updated: ms, fetchedAt: ms }`.

use serde_json::{Map, Value};

/// main.js `fx:rates`: the stored table is reused for 6 hours.
pub const TTL_MS: i64 = 6 * 3600 * 1000;
/// Shown when there is no table at all and the fetch failed.
pub fn err_text() -> &'static str {
    crate::say!("Kurlar alınamadı. İnternet bağlantını kontrol et.", "The rates could not be loaded. Check your internet connection.")
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxCache {
    pub base: String,
    /// In the order the API sent them (the file keeps that order).
    pub rates: Vec<(String, f64)>,
    /// When the API last updated its rates (`time_last_update_unix * 1000`).
    pub updated: i64,
    /// When we fetched them.
    pub fetched_at: i64,
    /// Units of a few currencies per dollar on the last two days of another source, which has
    /// yesterday's table too: (code, last day, day before). Only good for their relation.
    pub days: Vec<(String, f64, f64)>,
}

/// A gram of gold as a currency. No ISO code; the table has it beside the real ones.
pub const GOLD: &str = "GAU";

impl FxCache {
    /// Reads `fxCache` from the state file's top-level keys; `None` when missing or malformed.
    pub fn from_state(extra: &Map<String, Value>) -> Option<FxCache> {
        let o = extra.get("fxCache")?.as_object()?;
        let rates = o
            .get("rates")?
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
            .collect();
        let int = |k: &str| o.get(k).and_then(Value::as_f64).map_or(0, |v| v as i64);
        Some(FxCache {
            base: o.get("base").and_then(Value::as_str).unwrap_or("USD").to_string(),
            rates,
            updated: int("updated"),
            fetched_at: int("fetchedAt"),
            days: o.get("days").and_then(Value::as_object).map_or_else(Vec::new, |d| {
                d.iter()
                    .filter_map(|(k, v)| {
                        let day = |i| v.get(i).and_then(Value::as_f64);
                        Some((k.clone(), day(0)?, day(1)?))
                    })
                    .collect()
            }),
        })
    }

    /// How many per cent more of `to` one `from` is worth than the day before.
    pub fn change(&self, from: &str, to: &str) -> Option<f64> {
        let of = |k: &str| self.days.iter().find(|d| d.0 == k).filter(|d| d.1 > 0.0 && d.2 > 0.0);
        let (a, b) = (of(from)?, of(to)?);
        Some(((b.1 / a.1) / (b.2 / a.2) - 1.0) * 100.0)
    }

    pub fn to_value(&self) -> Value {
        let mut rates = Map::new();
        for (k, v) in &self.rates {
            rates.insert(k.clone(), json_num(*v));
        }
        let mut m = Map::new();
        m.insert("base".into(), self.base.clone().into());
        m.insert("rates".into(), Value::Object(rates));
        m.insert("updated".into(), self.updated.into());
        m.insert("fetchedAt".into(), self.fetched_at.into());
        if !self.days.is_empty() {
            let days = self.days.iter().map(|(k, a, b)| (k.clone(), Value::Array(vec![json_num(*a), json_num(*b)])));
            m.insert("days".into(), Value::Object(days.collect()));
        }
        Value::Object(m)
    }

    /// `Date.now() - c.fetchedAt < 6 * 36e5`.
    pub fn fresh(&self, now: i64) -> bool {
        now - self.fetched_at < TTL_MS
    }
}

/// A number as `JSON.stringify` writes it (whole numbers without ".0").
fn json_num(v: f64) -> Value {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e15 { Value::from(v as i64) } else { Value::from(v) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip() {
        let extra = json!({"fxCache": {"base": "USD", "rates": {"USD": 1, "TRY": 42.4512, "EUR": 0.86},
            "updated": 1764547351000i64, "fetchedAt": 1764600000000i64}});
        let c = FxCache::from_state(extra.as_object().unwrap()).unwrap();
        assert_eq!(c.rates[1], ("TRY".to_string(), 42.4512));
        assert_eq!(c.to_value(), extra["fxCache"]);
        assert!(c.fresh(1764600000000 + TTL_MS - 1));
        assert!(!c.fresh(1764600000000 + TTL_MS));
    }

    #[test]
    fn change_since_yesterday() {
        let extra = json!({"fxCache": {"base": "USD", "rates": {"USD": 1}, "updated": 1, "fetchedAt": 2,
            "days": {"USD": [1, 1], "TRY": [51, 50], "EUR": [0.5, 0.5], "GBP": [0, 1]}}});
        let c = FxCache::from_state(extra.as_object().unwrap()).unwrap();
        assert_eq!(c.to_value(), extra["fxCache"]);
        assert_eq!(c.change("USD", "TRY").map(|p| (p * 100.0).round()), Some(200.0));
        assert_eq!(c.change("EUR", "USD"), Some(0.0));
        assert_eq!(c.change("GBP", "TRY"), None);
        assert_eq!(c.change("GAU", "TRY"), None);
    }

    #[test]
    fn malformed_is_none() {
        assert_eq!(FxCache::from_state(json!({"fxCache": {"rates": 3}}).as_object().unwrap()), None);
        assert_eq!(FxCache::from_state(&Map::new()), None);
    }
}
