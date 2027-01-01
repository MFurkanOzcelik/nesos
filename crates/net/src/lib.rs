//! Blocking network jobs: weather, currency, translation, lyrics, calendar feeds, quick launch
//! favicons and the update check (`update`, its own thread).
//!
//! Threading: every job runs on its own short-lived `adacik-net` thread that ends with the job
//! and reports through the event channel. Requests are rare (a forecast at most every 20 minutes
//! while the panel shows it, rates every 6 hours) and only ever start from a user action, so a
//! permanent worker would sit idle almost all the time; a short-lived thread costs nothing while
//! idle and a few ms to start. Several jobs may overlap (a city search while a forecast loads); the
//! UI keeps at most one of each kind in flight (the reference's `busy` promises).

use std::time::{SystemTime, UNIX_EPOCH};

use adacik_core::event::{Event, EventSender};

#[cfg(windows)]
mod cng;
pub mod favicon;
pub mod http;
pub mod ics;
pub mod lyrics;
pub mod rates;
pub mod translate;
#[cfg(windows)]
mod sha512;
#[cfg(windows)]
pub mod claude;
pub mod spotify;
#[cfg(windows)]
pub mod update;
pub mod weather;

pub use weather::WeatherJob;

/// The net threads only touch WinHTTP and serde_json; 256 KB of reserved stack is plenty and is
/// committed only as far as it is used.
const STACK: usize = 256 * 1024;
/// The calendar sync also talks to WinRT's appointment store (COM activation, RPC to the
/// calendar service), which wants more stack than WinHTTP; still only reserved, not committed.
const BIG_STACK: usize = 1024 * 1024;

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Starts network jobs; each answers with one [`Event`].
#[derive(Clone)]
pub struct Net {
    tx: EventSender,
}

impl Net {
    pub fn new(tx: EventSender) -> Net {
        Net { tx }
    }

    fn spawn(&self, job: impl FnOnce() -> Event + Send + 'static) {
        self.spawn_with(STACK, job);
    }

    fn spawn_with(&self, stack: usize, job: impl FnOnce() -> Event + Send + 'static) {
        let tx = self.tx.clone();
        let started = std::thread::Builder::new()
            .name("adacik-net".into())
            .stack_size(stack)
            .spawn(move || {
                tx.send(job());
            });
        if let Err(e) = started {
            eprintln!("adacik: network thread not started ({e})");
        }
    }

    /// Place + forecast, answered with [`Event::Weather`].
    pub fn weather(&self, job: WeatherJob) {
        self.spawn(move || {
            let (data, auto) = weather::fetch(&job, now_ms);
            Event::Weather { data, auto }
        });
    }

    /// City search, answered with [`Event::WeatherSearch`].
    pub fn search(&self, q: String) {
        self.spawn(move || {
            let places = http::Client::new(weather::USER_AGENT)
                .ok()
                .and_then(|c| weather::search_with(&c, &q));
            Event::WeatherSearch { q, places }
        });
    }

    /// Exchange rates, answered with [`Event::Rates`]: at once, and a second time with gold and
    /// the day before (the same `fetched_at`).
    pub fn rates(&self) {
        let tx = self.tx.clone();
        self.spawn(move || {
            Event::Rates(rates::fetch(now_ms, |first| {
                tx.send(Event::Rates(Some(first)));
            }))
        });
    }

    /// Translation number `seq`, answered with [`Event::Translated`].
    pub fn translate(&self, seq: u32, text: String, from: String, to: String) {
        self.spawn(move || Event::Translated { seq, result: translate::translate(&text, &from, &to) });
    }

    /// Lyrics for the song `key` (`title|artist`), answered with [`Event::Lyrics`].
    pub fn lyrics(&self, key: String, title: String, artist: String, dur: f64) {
        self.spawn(move || Event::Lyrics { lyrics: lyrics::find(&title, &artist, dur), key });
    }

    /// A calendar sync built by the caller (Windows calendar + feeds + merge), on its own
    /// short-lived thread with a larger stack; it answers with the event it returns.
    pub fn calendar(&self, job: impl FnOnce() -> Event + Send + 'static) {
        self.spawn_with(BIG_STACK, job);
    }
}
