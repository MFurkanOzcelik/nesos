//! main.js `fx:rates`: ExchangeRate-API's open endpoint (daily USD table, no key).

use std::time::Duration;

use adacik_core::rates::FxCache;
use serde_json::Value;

use crate::http;

const URL: &str = "https://open.er-api.com/v6/latest/USD";
/// main.js `getJson(url, 12000)`.
const TIMEOUT: Duration = Duration::from_secs(12);
/// main.js `getJson` sends this User-Agent.
const USER_AGENT: &str = "Mozilla/5.0 Nesos";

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
    Some(FxCache { base: "USD".into(), rates, updated: updated as i64, fetched_at: now })
}

pub fn fetch(now: impl Fn() -> i64) -> Option<FxCache> {
    let got = http::Client::new(USER_AGENT).and_then(|c| c.get_json(URL, TIMEOUT));
    match got {
        Ok(j) => parse(&j, now()),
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
