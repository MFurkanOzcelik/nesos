//! End to end over 127.0.0.1: a client that does what phone-page.js does (pair, tokens,
//! messages, sealed uploads and downloads, the event stream) against the real server.

use super::*;
use std::io::{BufRead, BufReader};
use std::sync::mpsc;

struct Rig {
    phone: Phone,
    events: adacik_core::event::EventReceiver,
    _save: mpsc::Receiver<Command>,
    dir: PathBuf,
}

fn rig(name: &str) -> Rig {
    let dir = std::env::temp_dir().join(format!("adacik-phone-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (tx, events) = adacik_core::event::channel();
    let (save, save_rx) = mpsc::channel();
    let store = Store { pair: crypto::new_secret(), ..Store::default() };
    let phone = Phone::with(store, tx, save, dir.join("Nesos"), true);
    Rig { phone, events, _save: save_rx, dir }
}

fn addr(p: &Phone) -> SocketAddr {
    p.inner.lock().server.as_ref().unwrap().addr
}

/// One request; the whole answer (the server closes the connection).
fn req(a: SocketAddr, method: &str, path: &str, body: &[u8], ua: &str) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(a).unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nUser-Agent: {ua}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&all[..end]).into_owned();
    let code = head[9..12].parse().unwrap();
    (code, head, all[end + 4..].to_vec())
}

struct Client {
    id: String,
    key: [u8; 32],
}

impl Client {
    fn tok(&self, p: &str, extra: Value) -> String {
        let mut o = json!({ "p": p, "t": now_ms(), "n": crypto::b64(&crypto::random_vec(12)) });
        if let (Some(o), Some(x)) = (o.as_object_mut(), extra.as_object()) {
            for (k, v) in x {
                o.insert(k.clone(), v.clone());
            }
        }
        format!("?i={}&a={}", self.id, crypto::seal(&self.key, &o))
    }
}

const UA: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36";

fn pair(a: SocketAddr, secret: &str) -> Option<Client> {
    let key: [u8; 32] = crypto::random_vec(32).try_into().unwrap();
    let pk = crypto::key_of(secret).unwrap();
    let body = crypto::seal(&pk, &json!({ "key": crypto::b64(&key), "t": now_ms() }));
    let (code, _, b) = req(a, "POST", "/pair", body.as_bytes(), UA);
    if code != 200 {
        return None;
    }
    let j = crypto::open(&key, &String::from_utf8_lossy(&b))?;
    assert_eq!(j["name"], "Pixel 8");
    Some(Client { id: j["id"].as_str()?.to_string(), key })
}

fn secret_of(url: &str) -> String {
    url.split("#p=").nth(1).unwrap().to_string()
}

/// Next server-sent event (name, data) from the stream.
fn next_event(r: &mut BufReader<TcpStream>) -> (String, String) {
    let (mut ev, mut data) = (String::new(), String::new());
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).unwrap() == 0 {
            return (String::new(), String::new());
        }
        let l = l.trim_end();
        if l.is_empty() {
            if !ev.is_empty() {
                return (ev, data);
            }
            continue;
        }
        if let Some(x) = l.strip_prefix("event: ") {
            ev = x.into();
        } else if let Some(x) = l.strip_prefix("data: ") {
            data = x.into();
        }
    }
}

fn pseudo(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

#[test]
fn page_pairing_and_tokens() {
    let r = rig("pair");
    assert!(!r.phone.snapshot().running, "nothing runs before pairing is asked for");
    r.phone.start().unwrap();
    let snap = r.phone.snapshot();
    assert!(snap.running && snap.url.starts_with("http://127.0.0.1:"));
    let a = addr(&r.phone);

    let (code, head, body) = req(a, "GET", "/", b"", UA);
    assert_eq!(code, 200);
    assert!(head.contains("Content-Security-Policy: default-src 'none'"));
    assert!(head.contains("X-Frame-Options: DENY"));
    assert!(String::from_utf8_lossy(&body).contains("<script src=\"/nacl.js\"></script>"));
    assert_eq!(req(a, "GET", "/p.js", b"", UA).2, PAGE_JS.as_bytes());
    assert_eq!(req(a, "GET", "/nacl.js", b"", UA).2.len(), NACL_JS.len());
    assert_eq!(req(a, "GET", "/nope", b"", UA).0, 403);

    let secret = secret_of(&snap.url);
    let c = pair(a, &secret).expect("pairs with the QR secret");
    // the secret is single-use
    assert!(pair(a, &secret).is_none());
    assert_ne!(secret_of(&r.phone.snapshot().url), secret);
    assert_eq!(r.phone.snapshot().devices[0].name, "Pixel 8");

    // a token works once, for its own path, within 2 minutes
    let t = c.tok("/items", json!({}));
    let (code, _, b) = req(a, "GET", &format!("/items{t}"), b"", UA);
    assert_eq!(code, 200);
    assert_eq!(crypto::open(&c.key, &String::from_utf8_lossy(&b)).unwrap(), json!([]));
    assert_eq!(req(a, "GET", &format!("/items{t}"), b"", UA).0, 403, "replayed token");
    let t = c.tok("/msg", json!({}));
    assert_eq!(req(a, "GET", &format!("/items{t}"), b"", UA).0, 403, "token of another path");
    let old = json!({ "p": "/items", "t": now_ms() - 130_000, "n": "x1" });
    let t = format!("?i={}&a={}", c.id, crypto::seal(&c.key, &old));
    assert_eq!(req(a, "GET", &format!("/items{t}"), b"", UA).0, 403, "stale token");
    let wrong = Client { id: c.id.clone(), key: [7; 32] };
    assert_eq!(req(a, "GET", &format!("/items{}", wrong.tok("/items", json!({}))), b"", UA).0, 403, "wrong key");

    r.phone.remove_device(&c.id);
    assert!(!r.phone.snapshot().running, "the last phone gone stops the server");
    let _ = fs::remove_dir_all(&r.dir);
}

#[test]
fn messages_files_and_events() {
    let r = rig("flow");
    r.phone.start().unwrap();
    let a = addr(&r.phone);
    let c = pair(a, &secret_of(&r.phone.snapshot().url)).unwrap();

    // event stream: hello first, then what the PC sends
    let mut s = TcpStream::connect(a).unwrap();
    s.write_all(format!("GET /events{} HTTP/1.1\r\nHost: x\r\n\r\n", c.tok("/events", json!({}))).as_bytes()).unwrap();
    let mut rd = BufReader::new(s);
    let mut status = String::new();
    rd.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"));
    let (ev, data) = next_event(&mut rd);
    assert_eq!(ev, "hello");
    assert_eq!(crypto::open(&c.key, &data).unwrap()["items"], json!([]));
    // online once the stream is up (the hello is written before the phone is listed)
    for _ in 0..50 {
        if r.phone.snapshot().devices[0].online {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(r.phone.snapshot().devices[0].online);

    assert!(r.phone.send_text("  merhaba https://example.com  ", &c.id));
    let (ev, data) = next_event(&mut rd);
    assert_eq!(ev, "item");
    let it = crypto::open(&c.key, &data).unwrap();
    assert_eq!(it["text"], "merhaba https://example.com");
    assert_eq!(it["dir"], "out");
    assert!(it.get("dev").is_none() && it.get("path").is_none());

    // a message from the phone
    let body = crypto::seal(&c.key, &json!({ "text": "telefondan" }));
    assert_eq!(req(a, "POST", &format!("/msg{}", c.tok("/msg", json!({}))), body.as_bytes(), UA).0, 200);
    let empty = crypto::seal(&c.key, &json!({ "text": "   " }));
    assert_eq!(req(a, "POST", &format!("/msg{}", c.tok("/msg", json!({}))), empty.as_bytes(), UA).0, 400);
    let (ev, _) = next_event(&mut rd);
    assert_eq!(ev, "item", "the phone's own message is echoed back");

    // a file from the phone in two sealed chunks, with a hostile name
    let data = pseudo(CHUNK + 1000, 3);
    let parts = [&data[..CHUNK], &data[CHUNK..]];
    for (seq, part) in parts.iter().enumerate() {
        let t = c.tok("/up", json!({ "up": "u1", "seq": seq, "last": seq == 1, "name": "..\\..\\evil.txt" }));
        let (code, _, b) = req(a, "POST", &format!("/up{t}"), &crypto::seal_bytes(&c.key, part), UA);
        assert_eq!(code, 200);
        if seq == 1 {
            assert_eq!(crypto::open(&c.key, &String::from_utf8_lossy(&b)).unwrap()["name"], "_.._evil.txt");
        }
    }
    let saved = r.dir.join("Nesos").join("_.._evil.txt");
    assert_eq!(fs::read(&saved).unwrap(), data);
    assert!(!r.dir.join("evil.txt").exists());
    // out of order
    let t = c.tok("/up", json!({ "up": "u2", "seq": 1, "last": true, "name": "x" }));
    assert_eq!(req(a, "POST", &format!("/up{t}"), &crypto::seal_bytes(&c.key, b"x"), UA).0, 409);
    // a chunk sealed with another key
    let t = c.tok("/up", json!({ "up": "u3", "seq": 0, "last": true, "name": "x" }));
    assert_eq!(req(a, "POST", &format!("/up{t}"), &crypto::seal_bytes(&[1; 32], b"x"), UA).0, 400);

    // a file from the PC, read back in sealed chunks
    let src = r.dir.join("src.bin");
    let big = pseudo(2 * CHUNK + 77, 9);
    fs::write(&src, &big).unwrap();
    let sent = r.phone.send_files(&[src.to_string_lossy().into_owned(), r.dir.join("missing").to_string_lossy().into_owned()], &c.id);
    assert_eq!(sent, Sent { n: 1, skipped: 1 });
    let id = r.phone.snapshot().items.iter().find(|i| !i.incoming && matches!(i.kind, ItemKind::File { .. })).unwrap().id.clone();
    let (code, _, b) = req(a, "GET", &format!("/file/{id}{}", c.tok(&format!("/file/{id}"), json!({}))), b"", UA);
    assert_eq!(code, 200);
    let (mut got, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let n = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        got.extend(crypto::open_bytes(&c.key, &b[i + 4..i + 4 + n]).unwrap());
        i += 4 + n;
    }
    assert_eq!(got, big);
    // no token, no file
    assert_eq!(req(a, "GET", &format!("/file/{id}"), b"", UA).0, 403);

    // what the UI was told
    let mut incoming = Vec::new();
    r.events.drain(|e| {
        if let Event::Phone(PhoneEvent::Incoming { file, text, name, from, .. }) = e {
            incoming.push((file, text, name, from));
        }
    });
    assert_eq!(incoming.len(), 2);
    assert_eq!(incoming[0], (false, "telefondan".into(), String::new(), "Pixel 8".into()));
    assert_eq!(incoming[1].2, "_.._evil.txt");

    // removing the phone closes its stream
    r.phone.remove_device(&c.id);
    // (the file items sent meanwhile are still queued on it)
    let mut left = 0;
    while !next_event(&mut rd).0.is_empty() {
        left += 1;
    }
    assert_eq!(left, 2);
    let _ = fs::remove_dir_all(&r.dir);
}

/// The PC joins another network, loses it, and gets one back.
#[test]
fn follows_the_address() {
    let r = rig("follow");
    let (a, b) = (Ipv4Addr::new(127, 0, 0, 1), Ipv4Addr::new(127, 0, 0, 2));
    r.phone.follow(Some(b));
    assert!(!r.phone.snapshot().running, "never started: nothing to follow");
    r.phone.start().unwrap();
    let old = addr(&r.phone);
    r.phone.follow(Some(b));
    let new = addr(&r.phone);
    assert_eq!((new.ip(), new.port()), (std::net::IpAddr::V4(b), old.port()));
    assert_eq!(req(new, "GET", "/time", b"", "x").0, 200);
    assert!(TcpStream::connect(old).is_err());
    // the same address again: left alone
    let same = r.phone.inner.lock().server.as_ref().unwrap().listener.clone();
    r.phone.follow(Some(b));
    assert!(Arc::ptr_eq(&same, &r.phone.inner.lock().server.as_ref().unwrap().listener));
    // offline, and back
    r.phone.follow(None);
    assert!(!r.phone.snapshot().running);
    assert_eq!(Arc::strong_count(&same), 1, "the accept thread ended");
    r.phone.follow(Some(a));
    assert_eq!(req(addr(&r.phone), "GET", "/time", b"", "x").0, 200);
    // stopped by the user: stays stopped
    r.phone.stop();
    r.phone.follow(Some(b));
    assert!(!r.phone.snapshot().running);
    let _ = fs::remove_dir_all(&r.dir);
}

#[test]
fn the_page_speaks_the_language_of_the_island() {
    let tr = super::page();
    let en = adacik_core::lang::in_english(super::page);
    assert!(tr.contains("<html lang=\"tr\">") && tr.contains("Tümünü indir") && !tr.contains("Download all"));
    assert!(en.contains("<html lang=\"en\">") && en.contains("Download all") && !en.contains("Tümünü indir"));
    for p in [&tr, &en] {
        assert!(!p.contains("{{") && p.ends_with(&PAGE[PAGE.len() - 20..]));
    }
}
