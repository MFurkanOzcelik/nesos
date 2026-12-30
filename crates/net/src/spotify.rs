//! Spotify's Web API: sign-in, song search, play and queue (`core::spotify` reads the answers).
//!
//! Sign-in is Authorization Code with PKCE: the browser opens Spotify's own page, and the answer
//! comes back to a listener on 127.0.0.1 that exists only meanwhile. We never see a password and
//! need no secret of our own. The refresh token is kept sealed (DPAPI), in memory too, and opened
//! only to ask for the hour-long access token. Neither is ever logged, nor are addresses.
//!
//! Every job is a short-lived thread like the others of this crate.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use adacik_core::event::{Event, EventSender, Pixels};
use adacik_core::notif::{base64_decode, base64_encode};
use adacik_core::spotify::{self, Callback, Fault, Link, News, Track};
use serde_json::{Value, json};

use crate::http::{Client, encode_component};
use crate::{STACK, cng};
use adacik_core::say;

const TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "Nesos/1.4";
/// Playing and queueing, the list of devices to pick this PC from, and what plays next (it needs
/// both of the reading ones).
const SCOPES: &str =
    "user-modify-playback-state%20user-read-playback-state%20user-read-currently-playing";
/// A row's cover is ~2 KB.
const COVER_MAX: usize = 256 * 1024;
/// Songs per search; also the most Spotify gives.
const LIMIT: u32 = 10;
/// Spotify was started by us: it needs a few seconds until it answers to the Web API, which has
/// no event for that, so its device list is asked for once a second this often.
const START_TRIES: u32 = 15;
const START_STEP: Duration = Duration::from_secs(1);

const DONE_PAGE: &str = "<!doctype html><html><meta charset=utf-8><title>Nesos</title><body style=\"font:16px Segoe UI,sans-serif;display:grid;place-items:center;height:90vh;color-scheme:light dark\"><p>";

/// What this crate cannot do itself (adacik-win's side).
#[derive(Clone, Copy)]
pub struct Tools {
    /// Opens a web page or a `spotify:` address.
    pub open: fn(&str),
    /// Decodes a picture to a square of this side.
    pub decode: fn(&[u8], u32) -> Option<Pixels>,
}

#[derive(Default)]
struct Session {
    client: String,
    sealed: Vec<u8>,
    access: String,
    until: Option<Instant>,
}

struct Inner {
    tx: EventSender,
    tools: Tools,
    session: Mutex<Session>,
    /// The running sign-in: its stop flag and port.
    login: Mutex<Option<(Arc<AtomicBool>, u16)>>,
    /// The newest search; covers for an older one are not worth fetching.
    seq: AtomicU32,
    /// A test server on this PC in place of Spotify (`ADACIK_SPOTIFY=http://127.0.0.1:<port>`).
    fake: Option<String>,
}

#[derive(Clone)]
pub struct Spotify(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Only this PC can stand in for Spotify: the token must not go anywhere else.
fn fake_server(v: &str) -> Option<String> {
    let port: u16 = v.strip_prefix("http://127.0.0.1:")?.parse().ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

impl Spotify {
    pub fn new(tx: EventSender, tools: Tools, link: Option<&Link>) -> Spotify {
        let mut session = Session::default();
        if let Some(l) = link {
            session.client = l.client.clone();
            session.sealed = base64_decode(&l.token).unwrap_or_default();
        }
        Spotify(Arc::new(Inner {
            tx,
            tools,
            session: Mutex::new(session),
            login: Mutex::new(None),
            seq: AtomicU32::new(0),
            fake: std::env::var("ADACIK_SPOTIFY").ok().and_then(|v| fake_server(&v)),
        }))
    }

    fn spawn(&self, job: impl FnOnce(&Inner) + Send + 'static) {
        let me = self.0.clone();
        let started = std::thread::Builder::new()
            .name("adacik-net".into())
            // A search also decodes its covers through WinRT.
            .stack_size(STACK * 2)
            .spawn(move || job(&me));
        if let Err(e) = started {
            eprintln!("adacik: network thread not started ({e})");
        }
    }

    /// Opens Spotify's sign-in page and waits for its answer until [`Spotify::cancel`]. Ends with
    /// [`News::Linked`] or [`News::NotLinked`].
    pub fn login(&self, client: String) {
        self.cancel();
        let stop = Arc::new(AtomicBool::new(false));
        let Ok(l) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else {
            return self.0.news(News::NotLinked(say!("Giriş başlatılamadı", "Could not start the sign-in")));
        };
        let port = l.local_addr().map_or(0, |a| a.port());
        *lock(&self.0.login) = Some((stop.clone(), port));
        self.spawn(move |me| {
            let r = me.sign_in(&client, &l, port, &stop);
            // A newer sign-in has taken over: this one says nothing.
            {
                let mut now = lock(&me.login);
                if now.as_ref().is_none_or(|(s, _)| !Arc::ptr_eq(s, &stop)) {
                    return;
                }
                *now = None;
            }
            me.news(r.map_or_else(News::NotLinked, News::Linked));
        });
    }

    /// Ends a waiting sign-in.
    pub fn cancel(&self) {
        let Some((stop, port)) = lock(&self.0.login).clone() else { return };
        stop.store(true, Ordering::Release);
        // The listener blocks in accept; a connection of our own is what wakes it.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
    }

    /// Drops the connection. On a thread: a running request may hold the session for seconds.
    pub fn forget(&self) {
        self.spawn(|me| *lock(&me.session) = Session::default());
    }

    /// Songs for `q`, answered with [`News::Found`]; a later call makes this one's covers moot.
    pub fn search(&self, seq: u32, q: String) {
        self.0.seq.store(seq, Ordering::Release);
        self.spawn(move |me| {
            let path = format!("/v1/search?type=track&limit={LIMIT}&q={}", encode_component(&q));
            let result = client().and_then(|c| me.api(&c, "GET", &path, None)).map(|v| spotify::tracks(&v));
            me.news(News::Found { seq, result });
        });
    }

    /// What plays next, answered with [`News::Found`] like a search.
    pub fn upcoming(&self, seq: u32) {
        self.0.seq.store(seq, Ordering::Release);
        self.spawn(move |me| {
            let result = client().and_then(|c| me.api(&c, "GET", "/v1/me/player/queue", None));
            me.news(News::Found { seq, result: result.map(|v| spotify::upcoming(&v)) });
        });
    }

    /// Covers of request `seq` as `side` px squares, each answered with [`News::Cover`].
    pub fn covers(&self, seq: u32, urls: Vec<String>, side: u32) {
        self.spawn(move |me| {
            let Ok(c) = client() else { return };
            for url in urls {
                if me.seq.load(Ordering::Acquire) != seq {
                    return;
                }
                // Spotify's own picture host over TLS, or the test server.
                if !url.starts_with("https://") && !me.fake.as_ref().is_some_and(|f| url.starts_with(f.as_str())) {
                    continue;
                }
                let image = c.get_limited(&url, TIMEOUT, COVER_MAX).ok().and_then(|b| (me.tools.decode)(&b, side));
                if let Some(image) = image {
                    me.news(News::Cover { url, image });
                }
            }
        });
    }

    /// Plays a song now, starting Spotify when it is not running. Answered with [`News::Played`].
    pub fn play(&self, t: Track) {
        self.spawn(move |me| {
            let r = client().and_then(|c| me.play(&c, &t));
            me.news(News::Played(r));
        });
    }

    /// The page of the song that plays, answered with [`News::Page`]: its own one, or without a
    /// connection (and for a song Spotify does not name) a search for it.
    pub fn page(&self, title: String, by: String) {
        self.spawn(move |me| {
            let now = client().and_then(|c| me.api(&c, "GET", "/v1/me/player/currently-playing", None));
            let uri = now.ok().and_then(|v| spotify::page(&v, &title));
            let find = || format!("spotify:search:{}", encode_component(format!("{title} {by}").trim()));
            me.news(News::Page(uri.unwrap_or_else(find)));
        });
    }

    /// Puts a song next in the queue. Answered with [`News::Queued`].
    pub fn queue(&self, uri: String) {
        self.spawn(move |me| {
            let path = format!("/v1/me/player/queue?uri={}", encode_component(&uri));
            let r = client().and_then(|c| me.api(&c, "POST", &path, None)).map(|_| ());
            me.news(News::Queued(r.map_err(|f| if f == Fault::NoPlayer { Fault::Idle } else { f })));
        });
    }
}

fn client() -> Result<Client, Fault> {
    Client::new(USER_AGENT).map_err(|_| Fault::Offline)
}

impl Inner {
    fn news(&self, n: News) {
        self.tx.send(Event::Spotify(Box::new(n)));
    }

    fn accounts(&self) -> &str {
        self.fake.as_deref().unwrap_or("https://accounts.spotify.com")
    }

    /// One Web API request. A 401 is tried once more with a new access token: the old one may
    /// have been ended early.
    fn api(&self, c: &Client, verb: &str, path: &str, body: Option<&Value>) -> Result<Value, Fault> {
        let base = self.fake.as_deref().unwrap_or("https://api.spotify.com");
        let text = body.map(Value::to_string).unwrap_or_default();
        let mut token = self.token(c, None)?;
        for again in [true, false] {
            let head = format!("Authorization: Bearer {token}\r\nContent-Type: application/json\r\n");
            let (status, answer) = c
                .call(verb, &format!("{base}{path}"), &head, text.as_bytes(), TIMEOUT)
                .map_err(|_| Fault::Offline)?;
            let answer = serde_json::from_slice(&answer).unwrap_or(Value::Null);
            match Fault::of(status, &answer) {
                None => return Ok(answer),
                Some(Fault::Login) if again => token = self.token(c, Some(&token))?,
                Some(f) => return Err(f),
            }
        }
        Err(Fault::Login)
    }

    /// A valid access token; `stale` is one that was just refused.
    fn token(&self, c: &Client, stale: Option<&str>) -> Result<String, Fault> {
        // Held over the request: a refresh token may be good for one use only, so two threads
        // must not spend it at the same time.
        let mut s = lock(&self.session);
        if s.until.is_some_and(|u| u > Instant::now()) && stale != Some(s.access.as_str()) {
            return Ok(s.access.clone());
        }
        let refresh = cng::unseal(&s.sealed).and_then(|b| String::from_utf8(b).ok()).ok_or(Fault::Login)?;
        let form = format!(
            "grant_type=refresh_token&refresh_token={}&client_id={}",
            encode_component(&refresh),
            s.client
        );
        let (access, secs, new) = self.grant(c, &form)?;
        s.access = access;
        s.until = Some(Instant::now() + Duration::from_secs(secs));
        if let Some(sealed) = new.filter(|n| *n != refresh).and_then(|n| cng::seal(n.as_bytes())) {
            self.news(News::Token(base64_encode(&sealed)));
            s.sealed = sealed;
        }
        Ok(s.access.clone())
    }

    /// `/api/token`: access token, seconds it may be used, refresh token when one came.
    fn grant(&self, c: &Client, form: &str) -> Result<(String, u64, Option<String>), Fault> {
        let url = format!("{}/api/token", self.accounts());
        let (status, body) = c
            .call("POST", &url, "Content-Type: application/x-www-form-urlencoded\r\n", form.as_bytes(), TIMEOUT)
            .map_err(|_| Fault::Offline)?;
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match status {
            200 => {}
            // invalid_grant, invalid_client: only a new sign-in helps.
            400 | 401 => return Err(Fault::Login),
            429 => return Err(Fault::Busy),
            _ => return Err(Fault::Other),
        }
        // It goes into a header line.
        let access = v["access_token"].as_str().filter(|t| t.bytes().all(|b| b.is_ascii_graphic()));
        let access = access.filter(|t| !t.is_empty()).ok_or(Fault::Other)?.to_string();
        // A minute less, so that it does not run out on its way.
        let secs = v["expires_in"].as_u64().unwrap_or(3600).clamp(61, 24 * 3600) - 60;
        Ok((access, secs, v["refresh_token"].as_str().map(str::to_string)))
    }

    fn sign_in(&self, id: &str, l: &TcpListener, port: u16, stop: &AtomicBool) -> Result<Link, &'static str> {
        let failed = say!("Giriş tamamlanamadı", "The sign-in did not finish");
        let (verifier, state) = (cng::random_text().ok_or(failed)?, cng::random_text().ok_or(failed)?);
        let challenge = cng::b64url(&cng::sha256(verifier.as_bytes()).ok_or(failed)?);
        let back = encode_component(&format!("http://127.0.0.1:{port}{}", spotify::CALLBACK_PATH));
        let page = format!(
            "{}/authorize?client_id={id}&response_type=code&redirect_uri={back}&state={state}\
             &scope={SCOPES}&code_challenge_method=S256&code_challenge={challenge}",
            self.accounts()
        );
        if self.fake.is_some() {
            // The test server sends whoever asks straight back here; no browser is opened.
            std::thread::spawn(move || client().ok().map(|c| c.get(&page, TIMEOUT)));
        } else {
            (self.tools.open)(&page);
        }
        let code = loop {
            let Ok((mut s, _)) = l.accept() else { return Err(failed) };
            if stop.load(Ordering::Acquire) {
                return Err("");
            }
            match spotify::callback(&request_line(&mut s), &state) {
                Callback::Code(c) => {
                    answer(&mut s, say!("Nesos Spotify’a bağlandı. Bu sekmeyi kapatabilirsin.", "Nesos is connected to Spotify. You can close this tab."));
                    break c;
                }
                Callback::Refused => {
                    answer(&mut s, say!("Spotify’a bağlanılmadı. Bu sekmeyi kapatabilirsin.", "Not connected to Spotify. You can close this tab."));
                    return Err(say!("Spotify’da izin verilmedi", "Permission was not given at Spotify"));
                }
                Callback::Other => {
                    let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        };
        let form = format!(
            "grant_type=authorization_code&code={code}&redirect_uri={back}&client_id={id}&code_verifier={verifier}"
        );
        let (access, secs, refresh) =
            client().and_then(|c| self.grant(&c, &form)).map_err(|f| if f == Fault::Offline { f.text() } else { failed })?;
        let sealed = refresh.and_then(|r| cng::seal(r.as_bytes())).ok_or(failed)?;
        let token = base64_encode(&sealed);
        *lock(&self.session) = Session {
            client: id.to_string(),
            sealed,
            access,
            until: Some(Instant::now() + Duration::from_secs(secs)),
        };
        Ok(Link { client: id.to_string(), token })
    }

    fn play(&self, c: &Client, t: &Track) -> Result<(), Fault> {
        match self.play_on(c, t, None) {
            Err(Fault::NoPlayer) => {}
            r => return r,
        }
        // Nothing is active: Spotify is open but idle, or not running.
        let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
        let find = || self.api(c, "GET", "/v1/me/player/devices", None).map(|v| spotify::device(&v, &pc));
        if let Some(d) = find()? {
            return self.play_on(c, t, Some(&d));
        }
        self.news(News::Starting);
        if self.fake.is_none() {
            (self.tools.open)("spotify:");
        }
        for _ in 0..START_TRIES {
            std::thread::sleep(START_STEP);
            if let Some(d) = find()? {
                return self.play_on(c, t, Some(&d));
            }
        }
        Err(Fault::NoPlayer)
    }

    fn play_on(&self, c: &Client, t: &Track, device: Option<&str>) -> Result<(), Fault> {
        let path = device.map_or_else(
            || "/v1/me/player/play".to_string(),
            |d| format!("/v1/me/player/play?device_id={}", encode_component(d)),
        );
        if !t.album.is_empty() {
            let body = json!({ "context_uri": t.album, "offset": { "uri": t.uri }, "position_ms": 0 });
            match self.api(c, "PUT", &path, Some(&body)) {
                // The song may be listed under another album in this country: play it alone.
                Err(Fault::Other) => {}
                r => return r.map(|_| ()),
            }
        }
        self.api(c, "PUT", &path, Some(&json!({ "uris": [t.uri], "position_ms": 0 }))).map(|_| ())
    }
}

/// The first line of a request; "" when none comes in time.
fn request_line(s: &mut TcpStream) -> String {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut b = [0u8; 1024];
    // The whole head is read, or closing the socket would reset the browser's connection.
    while buf.len() < 16 * 1024 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
            _ => break,
        }
    }
    let end = buf.iter().position(|b| *b == b'\r').unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn answer(s: &mut TcpStream, text: &str) {
    let page = format!("{DONE_PAGE}{text}</p></body></html>");
    // The code is in the address: it is not kept and not passed on to anyone.
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        page.len()
    );
    let _ = s.write_all(head.as_bytes()).and_then(|()| s.write_all(page.as_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_pc_can_stand_in() {
        assert_eq!(fake_server("http://127.0.0.1:9000").as_deref(), Some("http://127.0.0.1:9000"));
        for v in ["http://127.0.0.1:9000@evil.com", "http://127.0.0.1:9000/x", "https://evil.com", "http://127.0.0.1:"] {
            assert_eq!(fake_server(v), None, "{v}");
        }
    }

    /// One scripted server for everything: sign-in, an ended access token, a search, and playing
    /// with no active device.
    #[test]
    fn against_a_local_server() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut grants = 0;
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let (mut buf, mut b) = (Vec::new(), [0u8; 2048]);
                let req = loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    buf.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&buf).into_owned();
                    if let Some((head, body)) = t.split_once("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok())
                            .unwrap_or(0usize);
                        if body.len() >= len {
                            break t;
                        }
                    }
                    if n == 0 {
                        break t;
                    }
                };
                let line = req.lines().next().unwrap_or("").to_string();
                let body = req.split_once("\r\n\r\n").map_or("", |x| x.1).to_string();
                let first = req.contains("Bearer A1");
                let (status, head, out) = if line.starts_with("GET /authorize?") {
                    let get = |k: &str| {
                        line.split(['?', '&', ' ']).find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).unwrap().to_string()
                    };
                    let to = get("redirect_uri").replace("%3A", ":").replace("%2F", "/");
                    ("302 Found", format!("Location: {to}?code=C0&state={}\r\n", get("state")), String::new())
                } else if line.starts_with("POST /api/token") {
                    grants += 1;
                    let v = json!({"access_token": format!("A{grants}"), "expires_in": 3600, "refresh_token": format!("R{grants}")});
                    ("200 OK", String::new(), v.to_string())
                } else if first {
                    ("401 Unauthorized", String::new(), "{}".into())
                } else if line.contains("/v1/search") {
                    let v = json!({"tracks": {"items": [{"uri": "spotify:track:1", "name": "A", "album": {"uri": "spotify:album:2"}}]}});
                    ("200 OK", String::new(), v.to_string())
                } else if line.starts_with("GET /v1/me/player/queue ") {
                    ("200 OK", String::new(), json!({"queue": [{"uri": "spotify:track:7", "name": "N"}]}).to_string())
                } else if line.starts_with("GET /v1/me/player/currently-playing ") {
                    ("200 OK", String::new(), json!({"item": {"uri": "spotify:track:8", "name": "Ş"}}).to_string())
                } else if line.contains("/devices") {
                    ("200 OK", String::new(), json!({"devices": [{"id": "D 1", "name": "x", "type": "Computer"}]}).to_string())
                } else if line.contains("/play") && line.contains("device_id") && body.contains("uris") {
                    ("204 No Content", String::new(), String::new())
                } else if line.contains("/play") && line.contains("device_id") {
                    ("502 Bad Gateway", String::new(), "{}".into())
                } else {
                    ("404 Not Found", String::new(), json!({"error": {"reason": "NO_ACTIVE_DEVICE"}}).to_string())
                };
                log.lock().unwrap().push(format!("{} | {body}", line.replace(" HTTP/1.1", "")));
                let _ = write!(s, "HTTP/1.1 {status}\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
            }
        });

        let (tx, rx) = adacik_core::event::channel();
        let tools = Tools { open: |_| panic!("nothing may be opened"), decode: |_, _| None };
        let mut me = Spotify::new(tx, tools, None);
        Arc::get_mut(&mut me.0).unwrap().fake = Some(base);
        let mut queue = std::collections::VecDeque::new();
        let mut next = || {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                rx.drain(|e| {
                    if let Event::Spotify(n) = e {
                        queue.push_back(*n);
                    }
                });
                if let Some(n) = queue.pop_front() {
                    return n;
                }
                assert!(Instant::now() < end, "no answer");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let id = "0123456789abcdef0123456789abcdef";
        me.login(id.into());
        let News::Linked(link) = next() else { panic!("not linked") };
        assert_eq!(link.client, id);
        let open = |t: &str| String::from_utf8(cng::unseal(&base64_decode(t).unwrap()).unwrap()).unwrap();
        assert_eq!(open(&link.token), "R1");

        // A1 is refused, so a second one is asked for, and with it comes a new refresh token.
        me.search(1, "a & b".into());
        let News::Token(t) = next() else { panic!("no new token") };
        assert_eq!(open(&t), "R2");
        let News::Found { seq: 1, result: Ok(songs) } = next() else { panic!("not found") };
        assert_eq!(songs[0].uri, "spotify:track:1");

        me.play(songs[0].clone());
        assert_eq!(next(), News::Played(Ok(())));
        me.queue("spotify:track:1".into());
        assert_eq!(next(), News::Queued(Err(Fault::Idle)));

        me.upcoming(2);
        let News::Found { seq: 2, result: Ok(songs) } = next() else { panic!("no queue") };
        assert_eq!(songs[0].uri, "spotify:track:7");

        me.page("Ş".into(), "X".into());
        assert_eq!(next(), News::Page("spotify:track:8".into()));
        me.page("Ş 2".into(), "X".into());
        assert_eq!(next(), News::Page("spotify:search:%C5%9E%202%20X".into()));

        let log = seen.lock().unwrap().clone();
        assert!(log.iter().any(|l| l.starts_with("GET /v1/search?type=track&limit=10&q=a%20%26%20b ")), "{log:?}");
        assert!(log.iter().any(|l| l.starts_with("PUT /v1/me/player/play?device_id=D%201 ") && l.contains("\"uris\"")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("code_verifier=") && l.contains("code=C0")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("refresh_token=R1")), "{log:?}");
    }

    #[test]
    fn a_waiting_sign_in_can_be_stopped() {
        let (tx, rx) = adacik_core::event::channel();
        let me = Spotify::new(tx, Tools { open: |_| {}, decode: |_, _| None }, None);
        me.login("0123456789abcdef0123456789abcdef".into());
        me.cancel();
        let end = Instant::now() + Duration::from_secs(10);
        let mut got = Vec::new();
        while got.is_empty() && Instant::now() < end {
            rx.drain(|e| got.push(e));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(got, [Event::Spotify(Box::new(News::NotLinked("")))]);
    }
}
