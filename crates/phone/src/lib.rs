//! Phone link (phone.js): a small HTTP server on the local network. A phone opens it by scanning
//! a QR code (no app, no account). Everything after pairing is end-to-end encrypted, so someone
//! else on the same Wi-Fi who records the traffic sees neither messages, files, file names nor
//! keys.
//!
//! Pairing: the QR code carries a one-time pairing secret in the URL fragment (#p=…), which
//! browsers never send over the network. The phone makes its own random device key, seals it with
//! the pairing secret and sends it; only a phone that saw the QR code can do that. The secret then
//! changes. After that: every request carries a sealed, single-use token (path + time + random),
//! every body and every answer is sealed with the device key (XSalsa20-Poly1305, the format of
//! tweetnacl's secretbox), files go in sealed 256 KiB chunks.
//!
//! Limit: the page itself is plain HTTP. Someone who can actively tamper with the Wi-Fi traffic
//! (not just listen) could serve a modified page; that would need HTTPS with a trusted certificate.
//!
//! Threads: none while no phone is paired and pairing was not started. Otherwise one
//! `adacik-phone` thread asleep in `accept`, one short-lived thread per request, and one per
//! connected phone's event stream, asleep in `read` (it wakes every 20 s to send the keep-alive
//! ping Electron sent; phones and Wi-Fi routers drop idle connections, and a failed ping is how a
//! vanished phone is noticed). Secrets (pairing secret, device keys, tokens) are never logged.

use adacik_core::{say, sayf};

mod crypto;
mod http;
mod net;
mod share;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use adacik_core::event::{Command, Event, EventSender, Patch};
use adacik_core::phone::{self as model, Item, ItemKind, PhoneEvent, Sent, Snapshot, Store};
use serde_json::{Value, json};

pub use crypto::new_secret;
pub use share::Share;

/// File chunks on the wire (sealed one by one).
const CHUNK: usize = 256 * 1024;
/// A token is good for this long around the PC's clock (the page corrects for a wrong phone
/// clock with `/time`).
const TOKEN_MS: i64 = 120_000;
/// The pairing request's own time window.
const PAIR_MS: i64 = 300_000;
/// Used tokens are remembered this long (longer than they are valid).
const NONCE_KEEP_MS: i64 = 5 * 60_000;
/// An upload nobody continued for this long is thrown away.
const UPLOAD_STALE_MS: i64 = 10 * 60_000;
/// The event stream's keep-alive (phone.js `setInterval(..., 20000)`).
const PING: Duration = Duration::from_secs(20);
/// A request has this long to arrive and to be answered; a slow or silent client cannot hold a
/// thread longer.
const IO_TIMEOUT: Duration = Duration::from_secs(20);
/// Requests handled at once (each on its own thread); more are closed right away.
const MAX_CONNS: usize = 32;
/// A received file is refused past this size (Electron had no limit; this keeps a phone from
/// filling the disk by accident).
const UPLOAD_MAX: u64 = 4 << 30;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The page and its scripts hold no data: anyone may load them.
/// Its texts are `{{Turkish|English}}`, see [`page`].
const PAGE: &str = include_str!("../assets/page.html");
/// phone-page.js, unchanged.
const PAGE_JS: &str = include_str!("../assets/p.js");
/// tweetnacl 1.0.3 `nacl-fast.min.js` (public domain, assets/tweetnacl-LICENSE.txt).
const NACL_JS: &str = include_str!("../assets/nacl-fast.min.js");
const CSP: &str = "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n";
const MANIFEST: &str = r##"{"name":"Nesos","short_name":"Nesos","start_url":"/","display":"standalone","background_color":"#000000","theme_color":"#000000"}"##;

struct Client {
    id: u64,
    dev: String,
    stream: TcpStream,
}

struct Upload {
    dev: String,
    dest: PathBuf,
    tmp: PathBuf,
    file: File,
    next: u64,
    size: u64,
    at: i64,
}

struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    listener: Arc<TcpListener>,
    thread: std::thread::JoinHandle<()>,
}

struct St {
    store: Store,
    server: Option<Server>,
    /// The server is meant to run, also while there is no network to run it on.
    wanted: bool,
    ip: Option<Ipv4Addr>,
    clients: Vec<Client>,
    next_client: u64,
    /// Single-use request tokens seen in the last minutes.
    nonces: HashMap<String, i64>,
    /// Upload id -> the file being received. An upload is taken out while a chunk is written.
    uploads: HashMap<String, Upload>,
}

struct Inner {
    st: Mutex<St>,
    tx: EventSender,
    save: Sender<Command>,
    /// Downloads\Nesos: where files from phones go.
    dir: PathBuf,
    host: String,
    /// Listen on 127.0.0.1 instead of the LAN (tests, `ADACIK_PHONE_LOCAL=1`).
    local: bool,
    conns: AtomicUsize,
}

/// The phone link; cheap to clone (the UI keeps one).
#[derive(Clone)]
pub struct Phone {
    inner: Arc<Inner>,
}

impl Phone {
    /// phone.js constructor. `downloads` is the Downloads folder; received files go into its
    /// `Nesos` folder. Phones already paired make the server start (they should be able to
    /// reach the PC again); otherwise nothing runs until [`Phone::start`].
    pub fn new(store: Store, tx: EventSender, save: Sender<Command>, downloads: &Path) -> Phone {
        let local = std::env::var("ADACIK_PHONE_LOCAL").is_ok_and(|v| v == "1");
        Phone::with(store, tx, save, downloads.join("Nesos"), local)
    }

    fn with(store: Store, tx: EventSender, save: Sender<Command>, dir: PathBuf, local: bool) -> Phone {
        let has = !store.devices.is_empty();
        let p = Phone {
            inner: Arc::new(Inner {
                st: Mutex::new(St {
                    store,
                    server: None,
                    wanted: has,
                    ip: None,
                    clients: Vec::new(),
                    next_client: 0,
                    nonces: HashMap::new(),
                    uploads: HashMap::new(),
                }),
                tx,
                save,
                dir,
                host: net::hostname(),
                local,
                conns: AtomicUsize::new(0),
            }),
        };
        // the normalised entry (legacy phones without keys, no old token) is what is stored
        p.inner.persist(&p.inner.lock());
        if has && let Err(e) = p.start() {
            eprintln!("adacik: phone link not started ({e})");
        }
        if !local {
            // Lives as long as the program, like the link itself.
            let weak = Arc::downgrade(&p.inner);
            net::on_address_change(move || {
                if let Some(inner) = weak.upgrade() {
                    Phone { inner }.follow(net::lan_ip());
                }
            });
        }
        p
    }

    /// Where files from phones are saved.
    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    /// `state()`.
    pub fn snapshot(&self) -> Snapshot {
        let st = self.inner.lock();
        let online = online(&st);
        let url = match &st.server {
            Some(s) => format!("http://{}:{}/#p={}", s.addr.ip(), s.addr.port(), st.store.pair),
            None => String::new(),
        };
        let ip = match (st.server.is_some(), st.ip) {
            (true, Some(ip)) => Some(ip),
            _ if self.inner.local => Some(Ipv4Addr::LOCALHOST),
            _ => net::lan_ip(),
        };
        Snapshot {
            running: st.server.is_some(),
            url,
            ip: ip.map(|i| i.to_string()),
            devices: model::device_views(&st.store, &online),
            items: st.store.items.clone(),
            merge: model::merge_view(&st.store),
        }
    }

    /// `start()`: listens on the LAN address, on the port used last time when it is free (a
    /// page saved to the home screen keeps working), else on any port.
    pub fn start(&self) -> Result<(), String> {
        let ip = if self.inner.local { Some(Ipv4Addr::LOCALHOST) } else { net::lan_ip() };
        let Some(ip) = ip else { return Err(say!("Yerel ağ bağlantısı bulunamadı", "No local network connection").into()) };
        let mut st = self.inner.lock();
        if st.server.is_some() {
            return Ok(());
        }
        self.start_on(&mut st, ip)?;
        drop(st);
        self.inner.push();
        Ok(())
    }

    /// The PC's address may have changed (network joined, left or switched, DHCP): a server that is
    /// meant to run listens on the new one, or waits for one. The reference stayed on the address
    /// it had started with, and did not start at all without one.
    fn follow(&self, ip: Option<Ipv4Addr>) {
        let mut st = self.inner.lock();
        if !st.wanted || (st.server.is_some() && st.ip == ip) || (st.server.is_none() && ip.is_none()) {
            return;
        }
        stop_server(&mut st);
        if let Some(ip) = ip
            && let Err(e) = self.start_on(&mut st, ip)
        {
            eprintln!("adacik: phone link not started ({e})");
        }
        drop(st);
        self.inner.push();
    }

    fn start_on(&self, st: &mut St, ip: Ipv4Addr) -> Result<(), String> {
        let l = TcpListener::bind((ip, st.store.port))
            .or_else(|_| TcpListener::bind((ip, 0)))
            .map_err(|e| sayf!("Sunucu açılamadı: {e}", "The server could not start: {e}"))?;
        let addr = l.local_addr().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let inner = self.inner.clone();
        let flag = stop.clone();
        let listener = Arc::new(l);
        let l = listener.clone();
        let thread = std::thread::Builder::new()
            .name("adacik-phone".into())
            .stack_size(64 * 1024)
            .spawn(move || accept_loop(inner, &l, flag))
            .map_err(|e| e.to_string())?;
        st.server = Some(Server { addr, stop, listener, thread });
        st.wanted = true;
        st.ip = Some(ip);
        st.store.port = addr.port();
        self.inner.persist(st);
        Ok(())
    }

    /// `stop()`.
    pub fn stop(&self) {
        let mut st = self.inner.lock();
        st.wanted = false;
        stop_server(&mut st);
        drop(st);
        self.inner.push();
    }

    /// `renameDevice`.
    pub fn rename(&self, id: &str, name: &str) -> Option<String> {
        let mut st = self.inner.lock();
        let n = st.store.rename(id, name)?;
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
        Some(n)
    }

    /// `removeDevice`: its key stops working and its items go away; without phones the pairing
    /// secret changes and the server stops.
    pub fn remove_device(&self, id: &str) {
        let mut st = self.inner.lock();
        st.store.remove_device(id);
        st.clients.retain(|c| {
            if c.dev == id {
                let _ = c.stream.shutdown(Shutdown::Both);
            }
            c.dev != id
        });
        if st.store.devices.is_empty() {
            st.store.pair = crypto::new_secret();
            st.wanted = false;
            stop_server(&mut st);
        }
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
    }

    /// `newPairingCode`.
    pub fn new_pairing_code(&self) {
        let mut st = self.inner.lock();
        st.store.pair = crypto::new_secret();
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
    }

    /// `resolveMerge(yes)`.
    pub fn resolve_merge(&self, yes: bool) {
        let mut st = self.inner.lock();
        if let Some(nu) = st.store.resolve_merge(yes) {
            let hello = self.inner.hello(&st, &nu);
            broadcast(&mut st, &nu, "hello", &hello);
        }
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
    }

    /// `sendFiles`: several files at once; a folder sends the files directly inside it (not its
    /// subfolders), up to 200 files.
    pub fn send_files(&self, paths: &[String], dev: &str) -> Sent {
        if self.inner.lock().store.device(dev).is_none() {
            return Sent::default();
        }
        let mut files: Vec<(PathBuf, u64)> = Vec::new();
        let mut skipped = 0;
        for p in paths {
            match fs::metadata(p) {
                Ok(m) if m.is_file() => files.push((PathBuf::from(p), m.len())),
                Ok(m) if m.is_dir() => match fs::read_dir(p) {
                    Ok(rd) => {
                        for e in rd.flatten() {
                            let name = e.file_name().to_string_lossy().into_owned();
                            let Ok(ft) = e.file_type() else { continue };
                            let low = name.to_ascii_lowercase();
                            if ft.is_file() && !name.starts_with('.') && low != "desktop.ini" && low != "thumbs.db" {
                                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                                files.push((e.path(), size));
                            } else if ft.is_dir() {
                                skipped += 1;
                            }
                        }
                    }
                    Err(_) => skipped += 1,
                },
                _ => skipped += 1,
            }
        }
        if files.len() > model::SEND_MAX {
            skipped += files.len() - model::SEND_MAX;
            files.truncate(model::SEND_MAX);
        }
        let mut st = self.inner.lock();
        for (p, size) in &files {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = Some(p.to_string_lossy().into_owned());
            self.inner.add_item(&mut st, dev, false, ItemKind::File { name, size: *size, path });
        }
        self.inner.persist(&st);
        drop(st);
        if !files.is_empty() {
            self.inner.push();
        }
        Sent { n: files.len(), skipped }
    }

    /// `sendText`.
    pub fn send_text(&self, text: &str, dev: &str) -> bool {
        let t = text.trim();
        let mut st = self.inner.lock();
        if t.is_empty() || st.store.device(dev).is_none() {
            return false;
        }
        let t: String = t.chars().take(model::TEXT_MAX).collect();
        self.inner.add_item(&mut st, dev, false, ItemKind::Text(t));
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
        true
    }

    /// `remove(id)`: off the list (here and on the phone); the file itself stays.
    pub fn remove(&self, id: &str) {
        let mut st = self.inner.lock();
        let dev = st.store.items.iter().find(|i| i.id == id).map(|i| i.dev.clone());
        st.store.items.retain(|i| i.id != id);
        if let Some(d) = dev {
            broadcast(&mut st, &d, "remove", &Value::from(id));
        }
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
    }

    /// `clear(dev)`.
    pub fn clear(&self, dev: &str) {
        let mut st = self.inner.lock();
        st.store.items.retain(|i| i.dev != dev);
        broadcast(&mut st, dev, "clear", &Value::from(1));
        self.inner.persist(&st);
        drop(st);
        self.inner.push();
    }

    /// `pathOf(id)`: the file of an item on this PC.
    pub fn path_of(&self, id: &str) -> Option<String> {
        let st = self.inner.lock();
        match &st.store.items.iter().find(|i| i.id == id)?.kind {
            ItemKind::File { path, .. } => path.clone(),
            ItemKind::Text(_) => None,
        }
    }

    /// main.js `shot:phone`: a file to the phone seen most recently (online first). `Err(true)`
    /// when no phone is paired, `Err(false)` when the file is gone; else the phone's name and
    /// whether it is connected.
    pub fn send_to_best(&self, path: &str) -> Result<(String, bool), bool> {
        let (id, name, on) = {
            let st = self.inner.lock();
            let online = online(&st);
            let d = st.store.best_device(&online).ok_or(true)?;
            (d.id.clone(), d.name.clone(), online.contains(&d.id))
        };
        if self.send_files(&[path.to_string()], &id).n > 0 { Ok((name, on)) } else { Err(false) }
    }
}

fn online(st: &St) -> Vec<String> {
    st.clients.iter().map(|c| c.dev.clone()).collect()
}

fn stop_server(st: &mut St) {
    for c in st.clients.drain(..) {
        let _ = c.stream.shutdown(Shutdown::Both);
    }
    if let Some(s) = st.server.take() {
        s.stop.store(true, Ordering::Release);
        // `accept` has no timeout. Connecting to it would wake it, but not when its address is
        // gone. More than one try: the thread may be just about to call it.
        for _ in 0..20 {
            net::cancel_accept(&s.listener);
            if s.thread.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    for (_, u) in st.uploads.drain() {
        drop(u.file);
        let _ = fs::remove_file(&u.tmp);
    }
}

/// Writes one event to every stream of `dev` (`broadcast`). A failed write is left to the
/// stream's own thread, which notices the closed connection.
fn broadcast(st: &mut St, dev: &str, ev: &str, data: &Value) {
    let Some(k) = st.store.device(dev).and_then(|d| d.key.as_deref()).and_then(crypto::key_of) else { return };
    let msg = format!("event: {ev}\ndata: {}\n\n", crypto::seal(&k, data));
    for c in st.clients.iter_mut().filter(|c| c.dev == dev) {
        let _ = c.stream.write_all(msg.as_bytes());
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, St> {
        // A handler that panicked mid-way leaves plain data behind; keep serving.
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn persist(&self, st: &St) {
        // Err only when the saver is gone (app exit).
        let _ = self.save.send(Command::Patch(Patch::Set { key: "phone".into(), value: st.store.to_value() }));
    }

    fn push(&self) {
        self.tx.send(Event::Phone(PhoneEvent::Changed));
    }

    fn add_item(&self, st: &mut St, dev: &str, incoming: bool, kind: ItemKind) -> Item {
        let it = Item { id: crypto::random_hex(6), at: now_ms(), dev: dev.to_string(), incoming, kind };
        st.store.add_item(it.clone());
        broadcast(st, dev, "item", &model::item_value(&it, false));
        it
    }

    fn hello(&self, st: &St, dev: &str) -> Value {
        let items: Vec<Value> =
            st.store.items.iter().filter(|i| i.dev == dev).map(|i| model::item_value(i, false)).collect();
        let name = st.store.device(dev).map(|d| d.name.clone()).unwrap_or_default();
        json!({ "pc": self.host, "name": name, "items": items })
    }

    /// Forgets used tokens and abandoned uploads (Electron's 20 s interval; here on the ping
    /// and on every new token instead of a timer of its own).
    fn prune(st: &mut St) {
        let now = now_ms();
        st.nonces.retain(|_, t| *t >= now - NONCE_KEEP_MS);
        st.uploads.retain(|_, u| {
            let keep = u.at >= now - UPLOAD_STALE_MS;
            if !keep {
                let _ = fs::remove_file(&u.tmp);
            }
            keep
        });
    }
}

fn accept_loop(inner: Arc<Inner>, l: &TcpListener, stop: Arc<AtomicBool>) {
    for conn in l.incoming() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(s) = conn else { continue };
        if inner.conns.fetch_add(1, Ordering::AcqRel) >= MAX_CONNS {
            inner.conns.fetch_sub(1, Ordering::AcqRel);
            continue; // dropped: closes it
        }
        let inner2 = inner.clone();
        let spawned = std::thread::Builder::new().name("adacik-phone-req".into()).stack_size(256 * 1024).spawn(move || {
            let _ = handle(&inner2, s);
            inner2.conns.fetch_sub(1, Ordering::AcqRel);
        });
        if spawned.is_err() {
            inner.conns.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

const TEXT: &str = "text/plain";

/// The page in the island's language; its script follows the `lang` it finds there.
fn page() -> String {
    let mut parts = PAGE.split("{{");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        if let Some((pair, rest)) = p.split_once("}}")
            && let Some((tr, en)) = pair.split_once('|')
        {
            out += if adacik_core::lang::english() { en } else { tr };
            out += rest;
        }
    }
    out
}

fn handle(inner: &Arc<Inner>, mut s: TcpStream) -> io::Result<()> {
    s.set_read_timeout(Some(IO_TIMEOUT))?;
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    let _ = s.set_nodelay(true);
    let Some(mut req) = http::read_head(&mut s)? else { return Ok(()) };
    let route = req.path.clone();
    let post = req.method == "POST";
    match route.as_str() {
        "/favicon.ico" => return http::status(&mut s, 204),
        "/manifest.json" => return http::send(&mut s, 200, "application/manifest+json", MANIFEST.as_bytes(), ""),
        "/" => return http::send(&mut s, 200, "text/html; charset=utf-8", page().as_bytes(), CSP),
        // lets the phone allow for a wrong clock
        "/time" => return http::send(&mut s, 200, TEXT, now_ms().to_string().as_bytes(), ""),
        "/p.js" => return http::send(&mut s, 200, "text/javascript; charset=utf-8", PAGE_JS.as_bytes(), ""),
        "/nacl.js" => return http::send(&mut s, 200, "text/javascript; charset=utf-8", NACL_JS.as_bytes(), ""),
        "/pair" if post => return pair(inner, &mut s, &mut req),
        _ => {}
    }
    // A request from a paired phone: ?i=<device id>&a=<sealed {p: path, t: time, n: random, …}>.
    // Each token works once, for that path, within 2 minutes.
    let Some((dev, k, a)) = auth(inner, &req, &route) else { return http::send(&mut s, 403, TEXT, b"device", "") };
    match route.as_str() {
        "/events" => events(inner, s, dev, k),
        "/items" => {
            let items = inner.hello(&inner.lock(), &dev)["items"].clone();
            http::send(&mut s, 200, TEXT, crypto::seal(&k, &items).as_bytes(), "")
        }
        "/msg" if post => {
            let body = match http::read_body(&mut s, &mut req, 64_000) {
                Ok(b) => b,
                Err(_) => return http::status(&mut s, 500),
            };
            let m = crypto::open(&k, &String::from_utf8_lossy(&body));
            let text: String = m
                .as_ref()
                .and_then(|m| m.get("text"))
                .map(|t| t.as_str().map(str::to_string).unwrap_or_else(|| t.to_string()))
                .unwrap_or_default()
                .chars()
                .take(model::TEXT_MAX)
                .collect();
            if text.trim().is_empty() {
                return http::send(&mut s, 400, TEXT, b"empty", "");
            }
            let from = {
                let mut st = inner.lock();
                inner.add_item(&mut st, &dev, true, ItemKind::Text(text.clone()));
                inner.persist(&st);
                st.store.device(&dev).map(|d| d.name.clone()).unwrap_or_default()
            };
            inner.push();
            inner.tx.send(Event::Phone(PhoneEvent::Incoming { from, file: false, text, name: String::new(), size: 0 }));
            http::send(&mut s, 200, TEXT, b"ok", "")
        }
        "/up" if post => upload(inner, &mut s, &mut req, &dev, &k, &a),
        r => match r.strip_prefix("/file/") {
            Some(id) if id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => {
                download(inner, &mut s, &dev, &k, id)
            }
            _ => http::status(&mut s, 404),
        },
    }
}

fn auth(inner: &Inner, req: &http::Request, route: &str) -> Option<(String, [u8; 32], Value)> {
    let dev = req.param("i")?;
    let mut st = inner.lock();
    let k = crypto::key_of(st.store.device(&dev)?.key.as_deref()?)?;
    let a = crypto::open(&k, &req.param("a")?)?;
    let n = a.get("n")?.as_str()?.to_string();
    let t = a.get("t")?.as_f64()? as i64;
    if a.get("p")?.as_str()? != route || (now_ms() - t).abs() > TOKEN_MS || st.nonces.contains_key(&n) {
        return None;
    }
    Inner::prune(&mut st);
    st.nonces.insert(n, now_ms());
    Some((dev, k, a))
}

/// First visit from the QR code.
fn pair(inner: &Arc<Inner>, s: &mut TcpStream, req: &mut http::Request) -> io::Result<()> {
    let body = http::read_body(s, req, 4096).unwrap_or_default();
    let mut st = inner.lock();
    let pk = crypto::key_of(&st.store.pair);
    let r = pk.and_then(|k| crypto::open(&k, &String::from_utf8_lossy(&body)));
    let dkey = r.as_ref().and_then(|r| r.get("key")?.as_str()).and_then(crypto::key_of);
    let t = r.as_ref().and_then(|r| r.get("t")?.as_f64()).unwrap_or(0.0) as i64;
    let Some(dkey) = dkey.filter(|_| (now_ms() - t).abs() <= PAIR_MS) else {
        drop(st);
        return http::send(s, 403, TEXT, b"pair", "");
    };
    let ua = req.user_agent.clone();
    let (kind, name) = model::device_of(&ua);
    let id = crypto::random_hex(5);
    let now = now_ms();
    st.store.devices.push(model::Device {
        id: id.clone(),
        v: Some(2),
        key: Some(crypto::b64(&dkey)),
        kind: kind.into(),
        name: name.clone(),
        ua: ua.clone(),
        added: now,
        last_seen: now,
        model: None,
        legacy: false,
    });
    // a QR code pairs one phone; the panel shows the next one
    st.store.pair = crypto::new_secret();
    // A phone whose saved key got lost (other browser, the PC's address changed…) pairs as new.
    // If an earlier phone of the same model is around, ask on the PC whether it's the same one.
    let on = online(&st);
    st.store.merge = st.store.twin(&id, &ua, kind, &name, &on).map(|old| model::Merge { nu: id.clone(), old });
    inner.persist(&st);
    drop(st);
    inner.push();
    let answer = crypto::seal(&dkey, &json!({ "id": id, "name": name, "pc": inner.host }));
    http::send(s, 200, TEXT, answer.as_bytes(), "")
}

/// The event stream: `hello` with the phone's items, then `item` / `remove` / `clear` as they
/// happen and a ping every 20 s.
fn events(inner: &Arc<Inner>, mut s: TcpStream, dev: String, k: [u8; 32]) -> io::Result<()> {
    http::stream_head(&mut s, "text/event-stream", "")?;
    let writer = s.try_clone()?;
    let id = {
        let mut st = inner.lock();
        let hello = inner.hello(&st, &dev);
        s.write_all(format!("event: hello\ndata: {}\n\n", crypto::seal(&k, &hello)).as_bytes())?;
        st.next_client += 1;
        let id = st.next_client;
        // a stuck phone cannot hold the lock (and the UI) for long while we write to it
        let _ = writer.set_write_timeout(Some(Duration::from_secs(3)));
        st.clients.push(Client { id, dev: dev.clone(), stream: writer });
        if let Some(d) = st.store.device_mut(&dev) {
            d.last_seen = now_ms();
        }
        inner.persist(&st);
        id
    };
    inner.push();
    s.set_read_timeout(Some(PING))?;
    let mut sink = [0u8; 256];
    loop {
        match s.read(&mut sink) {
            Ok(0) => break,
            Ok(_) => {} // a phone has nothing to say on this connection; ignored
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                let mut st = inner.lock();
                Inner::prune(&mut st);
                let Some(c) = st.clients.iter_mut().find(|c| c.id == id) else { break };
                if c.stream.write_all(b"event: ping\ndata: 1\n\n").is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = s.shutdown(Shutdown::Both);
    let mut st = inner.lock();
    let was = st.clients.len();
    st.clients.retain(|c| c.id != id);
    let gone = st.clients.len() != was;
    if let Some(d) = st.store.device_mut(&dev) {
        d.last_seen = now_ms();
    }
    inner.persist(&st);
    drop(st);
    if gone {
        inner.push();
    }
    Ok(())
}

/// One sealed chunk of a file; the token carries `up` (upload id), `seq`, `last` and `name`.
fn upload(
    inner: &Arc<Inner>,
    s: &mut TcpStream,
    req: &mut http::Request,
    dev: &str,
    k: &[u8; 32],
    a: &Value,
) -> io::Result<()> {
    let body = match http::read_body(s, req, CHUNK * 2 + 64) {
        Ok(b) => b,
        Err(_) => return http::status(s, 500),
    };
    let chunk = crypto::open_bytes(k, &body);
    let up_id = a.get("up").and_then(Value::as_str).map(str::to_string);
    let (Some(chunk), Some(up_id)) = (chunk, up_id) else { return http::send(s, 400, TEXT, b"bad", "") };
    let seq = a.get("seq").and_then(Value::as_u64);
    let last = a.get("last").and_then(Value::as_bool).unwrap_or(false);
    let taken = inner.lock().uploads.remove(&up_id);
    let mut up = match taken {
        Some(u) => u,
        None => {
            if seq != Some(0) {
                return http::send(s, 409, TEXT, b"order", "");
            }
            let name = model::safe_name(a.get("name").and_then(Value::as_str).unwrap_or(""));
            match new_upload(&inner.dir, &name, dev) {
                Some(u) => u,
                None => return http::send(s, 500, TEXT, b"write", ""),
            }
        }
    };
    if up.dev != dev || seq != Some(up.next) {
        // Put back what belongs to someone else / a later retry; Electron answered the same.
        if up.next > 0 || up.dev != dev {
            inner.lock().uploads.insert(up_id, up);
        } else {
            let _ = fs::remove_file(&up.tmp);
        }
        return http::send(s, 409, TEXT, b"order", "");
    }
    up.at = now_ms();
    up.next += 1;
    up.size += chunk.len() as u64;
    if up.size > UPLOAD_MAX || up.file.write_all(&chunk).is_err() {
        drop(up.file);
        let _ = fs::remove_file(&up.tmp);
        return http::send(s, 500, TEXT, b"write", "");
    }
    if !last {
        inner.lock().uploads.insert(up_id, up);
        return http::send(s, 200, TEXT, b"ok", "");
    }
    let Upload { file, tmp, mut dest, size, .. } = up;
    let ok = file.sync_all().is_ok();
    drop(file);
    // the name may have been taken meanwhile (fs::rename would replace it)
    if dest.exists()
        && let Some(n) = dest.file_name().map(|n| n.to_string_lossy().into_owned())
    {
        dest = unique(&inner.dir, &n);
    }
    if !ok || fs::rename(&tmp, &dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return http::send(s, 500, TEXT, b"write", "");
    }
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let from = {
        let mut st = inner.lock();
        let path = Some(dest.to_string_lossy().into_owned());
        inner.add_item(&mut st, dev, true, ItemKind::File { name: name.clone(), size, path });
        inner.persist(&st);
        st.store.device(dev).map(|d| d.name.clone()).unwrap_or_default()
    };
    inner.push();
    inner.tx.send(Event::Phone(PhoneEvent::Incoming { from, file: true, text: String::new(), name: name.clone(), size }));
    http::send(s, 200, TEXT, crypto::seal(k, &json!({ "name": name })).as_bytes(), "")
}

/// `uniquePath`: "a.txt", "a (1).txt", ... in `dir`, also skipping names an upload still writes.
fn unique(dir: &Path, name: &str) -> PathBuf {
    let mut i = 0;
    loop {
        let p = dir.join(model::numbered(name, i));
        let mut tmp = p.clone().into_os_string();
        tmp.push(".part");
        if !p.exists() && !Path::new(&tmp).exists() {
            return p;
        }
        i += 1;
    }
}

fn new_upload(dir: &Path, name: &str, dev: &str) -> Option<Upload> {
    fs::create_dir_all(dir).ok()?;
    for _ in 0..8 {
        let dest = unique(dir, name);
        let mut tmp = dest.clone().into_os_string();
        tmp.push(".part");
        let tmp = PathBuf::from(tmp);
        // create_new: two uploads of the same name never share a file
        if let Ok(file) = fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            return Some(Upload { dev: dev.to_string(), dest, tmp, file, next: 0, size: 0, at: now_ms() });
        }
    }
    None
}

/// Sealed chunks: `[4-byte length][nonce ‖ box]` …
fn download(inner: &Arc<Inner>, s: &mut TcpStream, dev: &str, k: &[u8; 32], id: &str) -> io::Result<()> {
    let path = {
        let st = inner.lock();
        st.store.items.iter().find(|i| i.id == id && i.dev == dev).and_then(|i| match &i.kind {
            ItemKind::File { path, .. } => path.clone(),
            ItemKind::Text(_) => None,
        })
    };
    let Some(mut f) = path.and_then(|p| File::open(p).ok()) else { return http::status(s, 404) };
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return http::status(s, 404);
    }
    http::stream_head(s, "application/octet-stream", "")?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let mut n = 0;
        while n < CHUNK {
            match f.read(&mut buf[n..])? {
                0 => break,
                r => n += r,
            }
        }
        if n == 0 {
            break;
        }
        let b = crypto::seal_bytes(k, &buf[..n]);
        s.write_all(&(b.len() as u32).to_be_bytes())?;
        s.write_all(&b)?;
        if n < CHUNK {
            break;
        }
    }
    s.flush()
}

#[cfg(test)]
mod tests;
