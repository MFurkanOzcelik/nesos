//! A small blocking HTTPS client on top of WinHTTP: GET, and other verbs for the Spotify API.
//!
//! Why WinHTTP: TLS (Schannel), the system proxy / PAC discovery and gzip decoding all come with
//! Windows, so no HTTP or TLS crate is compiled in and nothing of it stays in memory between
//! requests beyond the system DLLs. One [`Client`] is one WinHTTP session; a job that makes several
//! requests (location, place name, forecast) reuses it so the connections can be kept alive, and
//! drops it when the job ends.
//!
//! `https://` and (for calendar feeds a user pastes) `http://` URLs with an optional port are
//! accepted; the caller builds the query already percent-encoded ([`encode_component`]). URLs are
//! never logged: they carry the city the user typed, the text to translate, or a calendar's secret
//! address.

use std::fmt;
use std::time::{Duration, Instant};

use serde_json::Value;

/// API answers are a few KB (the rates table ~5 KB, a forecast ~2 KB); anything far larger is not
/// what we asked for and is not buffered. Calendar feeds pass their own, larger limit.
const MAX_BODY: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A WinHTTP call failed; the Win32 error code (12002 timeout, 12007 name not resolved,
    /// 12029 cannot connect, ...).
    Win(&'static str, u32),
    /// The server answered with a status outside 200..=299 (`!r.ok` in the reference).
    Status(u32),
    BadUrl,
    TooLarge,
    TimedOut,
    Json,
    /// The sink refused a chunk (a download could not be written to disk).
    Write,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Win(call, code) => write!(f, "{call} failed ({code})"),
            Error::Status(s) => write!(f, "HTTP {s}"),
            Error::BadUrl => f.write_str("unsupported URL"),
            Error::TooLarge => f.write_str("answer too large"),
            Error::TimedOut => f.write_str("timed out"),
            Error::Json => f.write_str("answer is not JSON"),
            Error::Write => f.write_str("could not write the download"),
        }
    }
}

/// `encodeURIComponent`: everything but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as UTF-8 `%XX`.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A URL split for WinHTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target<'a> {
    host: &'a str,
    port: u16,
    path: &'a str,
    secure: bool,
}

/// `https://host[:port]/rest` (or `http://`) -> its parts. Userinfo is refused.
fn split_url(url: &str) -> Option<Target<'_>> {
    let (rest, secure) = match url.strip_prefix("https://") {
        Some(r) => (r, true),
        None => (url.strip_prefix("http://")?, false),
    };
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|&p| p != 0)?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some(Target { host, port, path, secure })
}

#[cfg(windows)]
pub use win::Client;

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::*;

    /// WINHTTP_DECOMPRESSION_FLAG_GZIP only (not in windows-sys). Deflate is left out on purpose:
    /// Open-Meteo answers "Content-Encoding: deflate" when offered it and WinHTTP's deflate
    /// decoder fails on that body (WinHttpReadData -> E_ABORT); offered gzip alone, every API we
    /// call sends gzip.
    const DECOMPRESSION_GZIP: u32 = 1;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn last(call: &'static str) -> Error {
        // SAFETY: plain thread-local read.
        Error::Win(call, unsafe { GetLastError() })
    }

    /// Owns one WinHTTP handle.
    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from WinHTTP and is closed exactly once.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    /// One WinHTTP session (user agent, automatic proxy, timeouts per call).
    pub struct Client {
        session: Handle,
    }

    impl Client {
        pub fn new(user_agent: &str) -> Result<Client, Error> {
            let ua = wide(user_agent);
            // AUTOMATIC_PROXY: the system's proxy settings, WPAD / PAC script included (Windows
            // 8.1+), like Chromium's fetch() in the reference.
            // SAFETY: valid NUL-terminated string; null proxy names as the access type asks.
            let h = unsafe { WinHttpOpen(ua.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0) };
            if h.is_null() {
                return Err(last("WinHttpOpen"));
            }
            let session = Handle(h);
            // gzip answers are decoded by WinHTTP (it also sends Accept-Encoding: gzip).
            // Failure only means bigger answers, so it is not fatal.
            // SAFETY: the option takes a u32 flag set.
            unsafe {
                WinHttpSetOption(
                    session.0,
                    WINHTTP_OPTION_DECOMPRESSION,
                    (&DECOMPRESSION_GZIP as *const u32).cast(),
                    4,
                )
            };
            Ok(Client { session })
        }

        /// GET `url` and parse the body as JSON. `timeout` bounds every step (name lookup,
        /// connect, send, each receive) and the whole read, like the reference's AbortController.
        pub fn get_json(&self, url: &str, timeout: Duration) -> Result<Value, Error> {
            let body = self.get(url, timeout)?;
            serde_json::from_slice(&body).map_err(|_| Error::Json)
        }

        pub fn get(&self, url: &str, timeout: Duration) -> Result<Vec<u8>, Error> {
            self.get_limited(url, timeout, MAX_BODY)
        }

        /// GET with a custom body limit (calendar feeds can be several MB).
        pub fn get_limited(&self, url: &str, timeout: Duration, max_body: usize) -> Result<Vec<u8>, Error> {
            let mut body = Vec::new();
            self.get_stream(url, timeout, Some(Instant::now() + timeout), max_body as u64, &mut |_| {}, &mut |c| {
                body.extend_from_slice(c);
                true
            })?;
            Ok(body)
        }

        /// GET whose body goes to `sink` chunk by chunk (a download far larger than what should
        /// sit in memory). `timeout` bounds every WinHTTP step; `deadline`, when given, the whole
        /// read. `on_length` gets the Content-Length when the server sends one. `sink` returning
        /// false stops with [`Error::Write`].
        pub fn get_stream(
            &self,
            url: &str,
            timeout: Duration,
            deadline: Option<Instant>,
            max_body: u64,
            on_length: &mut dyn FnMut(u64),
            sink: &mut dyn FnMut(&[u8]) -> bool,
        ) -> Result<u64, Error> {
            let (_conn, req, status) = self.send("GET", url, "", &[], timeout, true)?;
            if !(200..=299).contains(&status) {
                return Err(Error::Status(status));
            }
            let mut clen: u64 = 0;
            let mut len = 8u32;
            // SAFETY: a 64-bit number (FLAG_NUMBER64) into `clen`. Missing for chunked answers.
            let has_len = unsafe {
                WinHttpQueryHeaders(
                    req.0,
                    WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
                    null(),
                    (&mut clen as *mut u64).cast(),
                    &mut len,
                    null_mut(),
                )
            };
            if has_len != 0 {
                if clen > max_body {
                    return Err(Error::TooLarge);
                }
                on_length(clen);
            }
            read(&req, deadline, max_body, sink)
        }

        /// One request with its own header lines (each ending in CRLF) and body: the status,
        /// whatever it is, and the answer's body. Redirects are not followed, so that a token in
        /// the headers stays with the host it was meant for.
        pub fn call(
            &self,
            verb: &str,
            url: &str,
            headers: &str,
            body: &[u8],
            timeout: Duration,
        ) -> Result<(u32, Vec<u8>), Error> {
            let (_conn, req, status) = self.send(verb, url, headers, body, timeout, false)?;
            let mut out = Vec::new();
            read(&req, Some(Instant::now() + timeout), MAX_BODY as u64, &mut |c| {
                out.extend_from_slice(c);
                true
            })?;
            Ok((status, out))
        }

        /// Sends a request and waits for the answer's head: connection, request, status.
        fn send(
            &self,
            verb: &str,
            url: &str,
            headers: &str,
            body: &[u8],
            timeout: Duration,
            follow: bool,
        ) -> Result<(Handle, Handle, u32), Error> {
            let t = split_url(url).ok_or(Error::BadUrl)?;
            let (host, path) = (t.host, t.path);
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: valid session handle.
            if unsafe { WinHttpSetTimeouts(self.session.0, ms, ms, ms, ms) } == 0 {
                return Err(last("WinHttpSetTimeouts"));
            }
            let host_w = wide(host);
            // SAFETY: valid session handle and NUL-terminated host.
            let conn = unsafe { WinHttpConnect(self.session.0, host_w.as_ptr(), t.port, 0) };
            if conn.is_null() {
                return Err(last("WinHttpConnect"));
            }
            let conn = Handle(conn);
            let verb = wide(verb);
            let path_w = wide(path);
            // ESCAPE_DISABLE: the path is already percent-encoded and must go out as it is.
            // SAFETY: valid connection handle and NUL-terminated strings; null = defaults.
            let req = unsafe {
                WinHttpOpenRequest(
                    conn.0,
                    verb.as_ptr(),
                    path_w.as_ptr(),
                    null(),
                    null(),
                    null(),
                    if t.secure { WINHTTP_FLAG_SECURE } else { 0 } | WINHTTP_FLAG_ESCAPE_DISABLE,
                )
            };
            if req.is_null() {
                return Err(last("WinHttpOpenRequest"));
            }
            let req = Handle(req);
            if !follow {
                // SAFETY: the option takes a u32.
                let ok = unsafe {
                    WinHttpSetOption(
                        req.0,
                        WINHTTP_OPTION_REDIRECT_POLICY,
                        (&WINHTTP_OPTION_REDIRECT_POLICY_NEVER as *const u32).cast(),
                        4,
                    )
                };
                if ok == 0 {
                    return Err(last("WinHttpSetOption"));
                }
            }
            let head: Vec<u16> = headers.encode_utf16().collect();
            let (hp, bp) = (
                if head.is_empty() { null() } else { head.as_ptr() },
                if body.is_empty() { null() } else { body.as_ptr().cast() },
            );
            let blen = body.len() as u32;
            // SAFETY: valid request handle; headers and body outlive the call that sends them.
            if unsafe { WinHttpSendRequest(req.0, hp, head.len() as u32, bp, blen, blen, 0) } == 0 {
                return Err(last("WinHttpSendRequest"));
            }
            // SAFETY: valid request handle.
            if unsafe { WinHttpReceiveResponse(req.0, null_mut()) } == 0 {
                return Err(last("WinHttpReceiveResponse"));
            }
            let mut status: u32 = 0;
            let mut len = 4u32;
            // SAFETY: the status code is written as a u32 (FLAG_NUMBER) into `status`.
            let ok = unsafe {
                WinHttpQueryHeaders(
                    req.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    null(),
                    (&mut status as *mut u32).cast(),
                    &mut len,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(last("WinHttpQueryHeaders"));
            }
            Ok((conn, req, status))
        }
    }

    /// The body of an answer, chunk by chunk, up to `max_body` bytes.
    fn read(
        req: &Handle,
        deadline: Option<Instant>,
        max_body: u64,
        sink: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<u64, Error> {
        let mut total: u64 = 0;
        let mut buf = [0u8; 8192];
        loop {
            if deadline.is_some_and(|d| Instant::now() > d) {
                return Err(Error::TimedOut);
            }
            let mut got = 0u32;
            // SAFETY: `buf` is writable for its whole length.
            if unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) } == 0 {
                return Err(last("WinHttpReadData"));
            }
            if got == 0 {
                return Ok(total);
            }
            total += got as u64;
            if total > max_body {
                return Err(Error::TooLarge);
            }
            if !sink(&buf[..got as usize]) {
                return Err(Error::Write);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(encode_component("İstanbul"), "%C4%B0stanbul");
        assert_eq!(encode_component("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode_component("A-z_0.9!~*'()"), "A-z_0.9!~*'()");
    }

    #[test]
    fn splits_urls() {
        let t = |host, port, path, secure| Some(Target { host, port, path, secure });
        assert_eq!(split_url("https://api.x.com/v1/f?a=1"), t("api.x.com", 443, "/v1/f?a=1", true));
        assert_eq!(split_url("https://ipwho.is/?fields=a"), t("ipwho.is", 443, "/?fields=a", true));
        assert_eq!(split_url("https://h.io"), t("h.io", 443, "/", true));
        assert_eq!(split_url("http://h.io/c.ics"), t("h.io", 80, "/c.ics", false));
        assert_eq!(split_url("https://h.io:8443/"), t("h.io", 8443, "/", true));
        assert_eq!(split_url("https://u:p@h.io/"), None);
        assert_eq!(split_url("ftp://h.io/"), None);
        assert_eq!(split_url("https://h.io:x/"), None);
    }
}
