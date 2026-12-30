//! main.js `translate`: Google Translate's public web endpoint (auto-detects the language), then
//! MyMemory's free API when Google fails. Neither needs a key. The text is never logged.

use std::time::Duration;

use adacik_core::event::Translation;
use serde_json::Value;

use crate::http::{self, encode_component};
use adacik_core::say;

/// main.js `getJson(url)` default (10 s) and its User-Agent.
const TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "Mozilla/5.0 Nesos";
/// The page and main.js both cut the text at 800 characters.
pub const MAX_CHARS: usize = 800;
/// Shown when both services failed (offline, blocked, quota).
fn err_text() -> String {
    say!("Çeviri yapılamadı. İnternet bağlantını kontrol et.", "Could not translate. Check your internet connection.").into()
}

/// `text.slice(0, 800)` (JS counts UTF-16 units; characters outside the BMP are rare here).
pub fn clip(text: &str) -> String {
    let mut n = 0;
    text.chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= MAX_CHARS
        })
        .collect()
}

fn google_url(text: &str, from: &str, to: &str) -> String {
    let sl = if from.is_empty() { "auto" } else { from };
    format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t&dj=1&q={}",
        encode_component(sl),
        encode_component(to),
        encode_component(text)
    )
}

/// `{ sentences: [{ trans }], src }` -> joined text.
fn parse_google(j: &Value) -> Translation {
    let text = j
        .get("sentences")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.get("trans").and_then(Value::as_str)).collect::<String>())
        .unwrap_or_default();
    Translation {
        text,
        detected: j.get("src").and_then(Value::as_str).unwrap_or("").to_string(),
        via: say!("Google Çeviri", "Google Translate").into(),
    }
}

fn mymemory_url(text: &str, from: &str, to: &str) -> String {
    let src = if from.is_empty() || from == "auto" { "autodetect" } else { from };
    format!(
        "https://api.mymemory.translated.net/get?q={}&langpair={}",
        encode_component(text),
        encode_component(&format!("{src}|{to}"))
    )
}

/// MyMemory answers HTTP 200 with its own `responseStatus` (403 for a bad pair, 429 for quota).
fn parse_mymemory(j: &Value) -> Option<Translation> {
    let status = j.get("responseStatus");
    let failed = match status {
        // `j.responseStatus && +j.responseStatus !== 200`
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0 && v != 200.0),
        Some(Value::String(s)) => !s.is_empty() && s.trim().parse::<f64>().map_or(true, |v| v != 200.0),
        _ => false,
    };
    if failed {
        return None;
    }
    let d = j.get("responseData")?;
    let detected = d.get("detectedLanguage").and_then(Value::as_str).unwrap_or("");
    Some(Translation {
        text: d.get("translatedText").and_then(Value::as_str).unwrap_or("").to_string(),
        detected: detected.split('-').next().unwrap_or("").to_string(),
        via: "MyMemory".into(),
    })
}

/// Blocking: Google, then MyMemory. `Err` carries the message the page shows.
pub fn translate(text: &str, from: &str, to: &str) -> Result<Translation, String> {
    let text = clip(text);
    if text.trim().is_empty() {
        return Ok(Translation { text: String::new(), detected: String::new(), via: String::new() });
    }
    let client = http::Client::new(USER_AGENT).map_err(|_| err_text())?;
    match client.get_json(&google_url(&text, from, to), TIMEOUT) {
        Ok(j) => return Ok(parse_google(&j)),
        Err(e) => crate::weather::log("translation (Google)", &e),
    }
    match client.get_json(&mymemory_url(&text, from, to), TIMEOUT) {
        Ok(j) => parse_mymemory(&j).ok_or_else(err_text),
        Err(e) => {
            crate::weather::log("translation (MyMemory)", &e);
            Err(err_text())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls_are_encoded() {
        assert_eq!(
            google_url("Merhaba dünya", "auto", "en"),
            "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl=en&dt=t&dj=1&q=Merhaba%20d%C3%BCnya"
        );
        assert_eq!(mymemory_url("a&b", "auto", "zh-CN"), "https://api.mymemory.translated.net/get?q=a%26b&langpair=autodetect%7Czh-CN");
        assert_eq!(mymemory_url("x", "tr", "en"), "https://api.mymemory.translated.net/get?q=x&langpair=tr%7Cen");
    }

    #[test]
    fn google_sentences_join() {
        let j = json!({"sentences": [{"trans": "Hello ", "orig": "Merhaba "}, {"trans": "world"}], "src": "tr"});
        let t = parse_google(&j);
        assert_eq!(t.text, "Hello world");
        assert_eq!(t.detected, "tr");
        assert_eq!(t.via, "Google Çeviri");
    }

    #[test]
    fn mymemory_status_check() {
        let ok = json!({"responseStatus": 200, "responseData": {"translatedText": "Hi", "detectedLanguage": "tr-TR"}});
        let t = parse_mymemory(&ok).unwrap();
        assert_eq!((t.text.as_str(), t.detected.as_str(), t.via.as_str()), ("Hi", "tr", "MyMemory"));
        assert_eq!(parse_mymemory(&json!({"responseStatus": "403", "responseData": {}})), None);
        assert_eq!(parse_mymemory(&json!({"responseStatus": 429, "responseData": {}})), None);
    }

    #[test]
    fn clips_at_800() {
        assert_eq!(clip(&"ş".repeat(900)).chars().count(), 800);
        assert_eq!(clip("kısa"), "kısa");
    }
}
