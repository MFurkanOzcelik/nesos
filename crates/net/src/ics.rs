//! calsync.js `fetchIcs`, the network half: GET an iCalendar feed. The caller normalises the URL
//! (`webcal://` -> `https://`), reads local paths itself and checks the body; parsing is
//! `adacik_tools::ics`. The URL is never logged: for Google and Outlook it is a secret address.

use std::time::Duration;

use crate::http::{self, Error};
use adacik_core::say;

/// calsync.js: `AbortController` after 20 s.
const TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = "Nesos-Calendar/1.0";
/// A feed with years of history can be several MB; far beyond this is not a calendar.
const MAX_BODY: usize = 16 << 20;

/// The text of the feed, or the message the sources page shows for it (the reference's
/// `e.name === 'AbortError' ? 'Zaman aşımı' : e.message`).
pub fn fetch(url: &str) -> Result<String, String> {
    let got = http::Client::new(USER_AGENT).and_then(|c| c.get_limited(url, TIMEOUT, MAX_BODY));
    match got {
        // `r.text()` decodes as UTF-8, replacing what is not
        Ok(b) => Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        Err(e) => {
            crate::weather::log("calendar feed", &e);
            Err(message(&e))
        }
    }
}

/// What Chromium's fetch would have put in `e.message`.
fn message(e: &Error) -> String {
    match e {
        Error::Status(s) => format!("HTTP {s}"),
        // ERROR_WINHTTP_TIMEOUT, or our own read deadline
        Error::TimedOut | Error::Win(_, 12002) => say!("Zaman aşımı", "Timed out").into(),
        _ => "fetch failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_like_fetch() {
        assert_eq!(message(&Error::Status(404)), "HTTP 404");
        assert_eq!(message(&Error::Win("WinHttpReceiveResponse", 12002)), "Zaman aşımı");
        assert_eq!(message(&Error::Win("WinHttpSendRequest", 12007)), "fetch failed");
    }
}
