//! "Telefona gönder" on a shelf card (main.js `share:start`): a one-file HTTP server on the LAN
//! address with a random path. The phone scans a QR code and the browser downloads the file; no
//! pairing, no encryption (the link itself is the secret, like 1.3.0). It stops when stopped, when
//! another file is shared, or after 10 minutes (the UI's one-shot timer). One `adacik-share`
//! thread asleep in `accept` while it runs, one short-lived thread per download.

use std::fs::File;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use adacik_core::event::{Event, EventSender};
use adacik_core::phone::PhoneEvent;

use crate::{crypto, http, net};
use adacik_core::{say, sayf};

/// Downloads at once; more are closed right away.
const MAX_CONNS: usize = 8;

pub struct Share {
    pub url: String,
    pub name: String,
    pub size: u64,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

/// `encodeURIComponent`.
fn uri_component(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn decode_path(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl Share {
    /// `share:start`. Errors are the texts the reference shows.
    pub fn start(file: &str, tx: EventSender) -> Result<Share, String> {
        let path = PathBuf::from(file);
        let meta = std::fs::metadata(&path).map_err(|_| say!("Dosya bulunamadı", "File not found").to_string())?;
        if meta.is_dir() {
            return Err(say!("Klasörler gönderilemez, bir dosya seç", "Folders cannot be sent, choose a file").into());
        }
        let local = std::env::var("ADACIK_PHONE_LOCAL").is_ok_and(|v| v == "1");
        let ip = if local { Some(Ipv4Addr::LOCALHOST) } else { net::lan_ip() };
        let ip = ip.ok_or_else(|| say!("Yerel ağ bağlantısı bulunamadı", "No local network connection").to_string())?;
        let l = TcpListener::bind((ip, 0)).map_err(|e| sayf!("Sunucu açılamadı: {e}", "The server could not start: {e}"))?;
        let addr = l.local_addr().map_err(|e| sayf!("Sunucu açılamadı: {e}", "The server could not start: {e}"))?;
        let token = crypto::b64(&crypto::random_vec(9));
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let url = format!("http://{}:{}/{token}/{}", ip, addr.port(), uri_component(&name));
        let stop = Arc::new(AtomicBool::new(false));
        let want = format!("/{token}/{name}");
        let flag = stop.clone();
        let hits = Arc::new(AtomicU32::new(0));
        let conns = Arc::new(AtomicUsize::new(0));
        let (p2, n2) = (path.clone(), name.clone());
        std::thread::Builder::new()
            .name("adacik-share".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                for c in l.incoming() {
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(s) = c else { continue };
                    if conns.fetch_add(1, Ordering::AcqRel) >= MAX_CONNS {
                        conns.fetch_sub(1, Ordering::AcqRel);
                        continue;
                    }
                    let (want, p, n, hits, tx, flag, conns2) =
                        (want.clone(), p2.clone(), n2.clone(), hits.clone(), tx.clone(), flag.clone(), conns.clone());
                    let ok = std::thread::Builder::new().name("adacik-share-req".into()).stack_size(128 * 1024).spawn(
                        move || {
                            if let Ok(true) = serve(s, &want, &p, &n)
                                && !flag.load(Ordering::Acquire)
                            {
                                let h = hits.fetch_add(1, Ordering::AcqRel) + 1;
                                tx.send(Event::Phone(PhoneEvent::ShareHit(h)));
                            }
                            conns2.fetch_sub(1, Ordering::AcqRel);
                        },
                    );
                    if ok.is_err() {
                        conns.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            })
            .map_err(|e| sayf!("Sunucu açılamadı: {e}", "The server could not start: {e}"))?;
        Ok(Share { url, name, size: meta.len(), addr, stop })
    }
}

impl Drop for Share {
    /// `stopShare`.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // wakes `accept` so the thread sees the flag
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
    }
}

/// One request: the file when the path is exactly ours, 404 otherwise. True when the whole file
/// went out.
fn serve(mut s: TcpStream, want: &str, path: &PathBuf, name: &str) -> io::Result<bool> {
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    s.set_write_timeout(Some(Duration::from_secs(60)))?;
    let Some(req) = http::read_head(&mut s)? else { return Ok(false) };
    let ok_path = decode_path(&req.path).is_some_and(|p| p == want);
    let file = if ok_path { File::open(path).ok() } else { None };
    let Some(mut f) = file else {
        http::status(&mut s, 404)?;
        return Ok(false);
    };
    let len = f.metadata()?.len();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\nContent-Disposition: attachment; filename*=UTF-8''{}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        uri_component(name)
    );
    s.write_all(head.as_bytes())?;
    io::copy(&mut f, &mut s)?;
    s.flush()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn serves_only_its_path_and_counts() {
        // SAFETY: tests in this crate do not read this variable concurrently with other writers.
        unsafe { std::env::set_var("ADACIK_PHONE_LOCAL", "1") };
        let dir = std::env::temp_dir().join(format!("adacik-share-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rapor ğ.pdf");
        std::fs::write(&f, b"hello share").unwrap();
        let (tx, rx) = adacik_core::event::channel();
        let sh = Share::start(&f.to_string_lossy(), tx).unwrap();
        assert!(sh.url.contains("/rapor%20%C4%9F.pdf"));
        let path = sh.url.splitn(4, '/').nth(3).unwrap();
        let get = |p: &str| {
            let mut s = TcpStream::connect(sh.addr).unwrap();
            s.write_all(format!("GET /{p} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).unwrap();
            let mut v = Vec::new();
            s.read_to_end(&mut v).unwrap();
            String::from_utf8_lossy(&v).into_owned()
        };
        let r = get(path);
        assert!(r.starts_with("HTTP/1.1 200") && r.ends_with("hello share"));
        assert!(get("wrong/rapor%20%C4%9F.pdf").starts_with("HTTP/1.1 404"));
        std::thread::sleep(Duration::from_millis(100));
        let mut hits = 0;
        rx.drain(|e| {
            if let Event::Phone(PhoneEvent::ShareHit(n)) = e {
                hits = n;
            }
        });
        assert_eq!(hits, 1);
        assert!(Share::start(&dir.to_string_lossy(), adacik_core::event::channel().0).is_err());
        drop(sh);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
