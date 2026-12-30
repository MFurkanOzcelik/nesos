//! Just enough HTTP/1.1 for the phone page: one request per connection (`Connection: close`),
//! a `Content-Length` body, no chunked uploads (browsers send a length for the bodies the page
//! makes). Every limit is checked before memory is taken for it.

use std::io::{self, Read, Write};
use std::net::TcpStream;

/// Request line and headers together (a phone's are under 2 KB).
const HEAD_MAX: usize = 16 * 1024;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub user_agent: String,
    pub content_length: Option<usize>,
    /// Bytes of the body that arrived with the head.
    pub early: Vec<u8>,
}

impl Request {
    /// `URLSearchParams.get(k)`: the first value, percent-decoded (`+` is a space).
    pub fn param(&self, k: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (a, b) = kv.split_once('=').unwrap_or((kv, ""));
            (decode(a) == k).then(|| decode(b))
        })
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the request line and headers. `Ok(None)` for anything that is not a usable request.
pub fn read_head(s: &mut TcpStream) -> io::Result<Option<Request>> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let end = loop {
        let n = s.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(p) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            break from + p;
        }
        if buf.len() > HEAD_MAX {
            return Ok(None);
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let early = buf[end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (first.next(), first.next()) else { return Ok(None) };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut req = Request {
        method: method.to_string(),
        path: path.to_string(),
        query: query.to_string(),
        user_agent: String::new(),
        content_length: None,
        early,
    };
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            req.content_length = Some(v.parse().map_err(|_| io::Error::other("length"))?);
        } else if k.eq_ignore_ascii_case("user-agent") {
            req.user_agent = v.chars().take(512).collect();
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            // a body of unknown length: refused (the page never sends one)
            return Ok(None);
        }
    }
    Ok(Some(req))
}

/// `body(q, max)`: the whole body, refused past `max` bytes.
pub fn read_body(s: &mut TcpStream, req: &mut Request, max: usize) -> io::Result<Vec<u8>> {
    let len = req.content_length.unwrap_or(0);
    if len > max {
        return Err(io::Error::other("too big"));
    }
    let mut body = std::mem::take(&mut req.early);
    body.truncate(len);
    let have = body.len();
    body.resize(len, 0);
    s.read_exact(&mut body[have..])?;
    Ok(body)
}

/// Headers every answer carries: no caching, no MIME sniffing, no referrer, not embeddable.
const SEC: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n";

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    }
}

/// `send(code, type, data, extra)`.
pub fn send(s: &mut TcpStream, code: u16, ctype: &str, data: &[u8], extra: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\n{SEC}{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reason(code),
        data.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(data)?;
    s.flush()
}

/// A bare status with no body (`r.writeHead(n); r.end()`).
pub fn status(s: &mut TcpStream, code: u16) -> io::Result<()> {
    let head = format!("HTTP/1.1 {code} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", reason(code));
    s.write_all(head.as_bytes())
}

/// Head of a streamed answer that ends when the connection closes.
pub fn stream_head(s: &mut TcpStream, ctype: &str, extra: &str) -> io::Result<()> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nCache-Control: no-store\r\n{extra}Connection: close\r\n\r\n");
    s.write_all(head.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_decode() {
        let r = Request {
            method: "GET".into(),
            path: "/items".into(),
            query: "i=ab%20c&a=x-y_z&e=%zz&p=a+b".into(),
            user_agent: String::new(),
            content_length: None,
            early: Vec::new(),
        };
        assert_eq!(r.param("i").as_deref(), Some("ab c"));
        assert_eq!(r.param("a").as_deref(), Some("x-y_z"));
        assert_eq!(r.param("e").as_deref(), Some("%zz"));
        assert_eq!(r.param("p").as_deref(), Some("a b"));
        assert_eq!(r.param("q"), None);
    }
}
