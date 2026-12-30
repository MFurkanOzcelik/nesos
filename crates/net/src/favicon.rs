//! A quick launch web link's own icon (C7): asked only from the site itself, never from a
//! third-party favicon service, and only once per site (the caller caches the result in the state
//! file under `launchIcons`).
//!
//! The page is read up to its `</head>` (at most [`PAGE_MAX`]) for `<link rel="icon">` /
//! `apple-touch-icon` entries; the biggest bitmap one up to 256 px is tried first, then the rest,
//! then `/favicon.ico`. Icon links pointing to another site are skipped (a CDN host would see the
//! request); a subdomain of the link's own site counts as the site. SVG icons are skipped: Windows'
//! image decoders do not read them. WinHTTP follows the site's own redirects.

use std::time::Duration;

/// The page head is enough; pages stream far more than that after it.
const PAGE_MAX: usize = 512 * 1024;
/// A favicon is a few KB; a 256 px PNG well under this.
const ICON_MAX: usize = 1 << 20;
const TIMEOUT: Duration = Duration::from_secs(8);
/// At most this many `<link>` icons are tried before `/favicon.ico`.
const TRIES: usize = 3;
/// Some sites refuse requests without a browser-like agent.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Nesos";

/// `scheme://host[:port]`, the host lower case; `None` for anything but http(s).
fn origin_of(url: &str) -> Option<(String, String)> {
    let lower = url.get(..8).map(str::to_ascii_lowercase).unwrap_or_default();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &url[8..])
    } else if lower.starts_with("http://") {
        ("http", &url[7..])
    } else {
        return None;
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if auth.is_empty() || auth.contains('@') {
        return None;
    }
    let auth = auth.to_lowercase();
    let host = auth.rsplit_once(':').map_or(auth.as_str(), |(h, _)| h).to_string();
    Some((format!("{scheme}://{auth}"), host))
}

/// True when `host` belongs to the site of `page_host`: the same host, or a subdomain of it with
/// a leading `www.` ignored (`static.example.com` for `www.example.com`).
fn same_site(host: &str, page_host: &str) -> bool {
    let site = page_host.strip_prefix("www.").unwrap_or(page_host);
    host == page_host || host == site || host.strip_suffix(site).is_some_and(|p| p.ends_with('.'))
}

/// The value of attribute `name` in one tag's text (`<link ...>`), entity `&amp;` decoded.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name).map(|i| i + from) {
        from = i + name.len();
        // whole attribute name: preceded by a space, followed by `=`
        if i == 0 || !b[i - 1].is_ascii_whitespace() {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let v = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split(|c: char| c.is_ascii_whitespace() || c == '>').next().unwrap_or(""),
        };
        return Some(v.trim().replace("&amp;", "&"));
    }
    None
}

/// `href` against the page it was found on.
fn resolve(href: &str, page: &str, origin: &str) -> Option<String> {
    let href = href.trim();
    let l = href.get(..8).map(str::to_ascii_lowercase).unwrap_or_else(|| href.to_ascii_lowercase());
    if l.starts_with("http://") || l.starts_with("https://") {
        return Some(href.to_string());
    }
    if href.is_empty() || (href.contains(':') && !href.starts_with('/')) {
        return None; // data:, javascript:, ...
    }
    if let Some(r) = href.strip_prefix("//") {
        let scheme = origin.split("://").next().unwrap_or("https");
        return Some(format!("{scheme}://{r}"));
    }
    if href.starts_with('/') {
        return Some(format!("{origin}{href}"));
    }
    // relative to the page's folder
    let path = page.get(origin.len()..).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    Some(format!("{origin}{dir}/{href}"))
}

/// Icon URLs a page's head names, best first: bitmaps by declared size (up to 256 px, bigger
/// first; `apple-touch-icon` counts as 180 px, an icon without a size as 16 px), other sites and
/// SVG left out.
pub fn candidates(html: &str, page: &str) -> Vec<String> {
    let Some((origin, host)) = origin_of(page) else { return Vec::new() };
    let lower = html.to_ascii_lowercase();
    let mut found: Vec<(u32, String)> = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link").map(|i| i + from) {
        let end = lower[i..].find('>').map_or(lower.len(), |e| i + e);
        from = end.max(i + 5);
        let tag = &html[i..end];
        let Some(rel) = attr(tag, "rel").map(|r| r.to_ascii_lowercase()) else { continue };
        let words: Vec<&str> = rel.split_ascii_whitespace().collect();
        let touch = words.iter().any(|w| w.starts_with("apple-touch-icon"));
        if !touch && !words.contains(&"icon") {
            continue; // also skips `mask-icon` (SVG)
        }
        let Some(href) = attr(tag, "href") else { continue };
        let ty = attr(tag, "type").unwrap_or_default().to_ascii_lowercase();
        let path = href.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        if ty.contains("svg") || path.ends_with(".svg") {
            continue;
        }
        let Some(url) = resolve(&href, page, &origin) else { continue };
        let Some((_, h)) = origin_of(&url) else { continue };
        if !same_site(&h, &host) {
            continue;
        }
        let declared = attr(tag, "sizes")
            .and_then(|s| s.split_ascii_whitespace().filter_map(|t| t.split(['x', 'X']).next()?.parse::<u32>().ok()).max());
        let size = declared.unwrap_or(if touch { 180 } else { 16 });
        if !found.iter().any(|(_, u)| *u == url) {
            found.push((size, url.replace(' ', "%20")));
        }
    }
    // Up to 256 px bigger is better; past that, smaller is (less to download, same look).
    let rank = |s: u32| if s <= 256 { s } else { 256u32.saturating_sub((s - 256) / 8) };
    found.sort_by(|a, b| rank(b.0).cmp(&rank(a.0)));
    found.into_iter().map(|(_, u)| u).collect()
}

/// The site's icon for web link `page`: the first answer `usable` accepts (it decodes it).
/// `Ok(None)`: the site answered but has no usable icon; `Err(())`: the site could not be reached
/// (offline, name not resolved, timeout), so the caller asks again another time.
#[cfg(windows)]
pub fn fetch(page: &str, usable: &dyn Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>, ()> {
    use crate::http::{Client, Error};
    let Some((origin, _)) = origin_of(page) else { return Ok(None) };
    let page = page.split('#').next().unwrap_or(page);
    let client = Client::new(USER_AGENT).map_err(|_| ())?;
    let mut head = Vec::new();
    let r = client.get_stream(page, TIMEOUT, None, PAGE_MAX as u64, &mut |_| {}, &mut |c| {
        // Stop once the head is in: the icon links are there. Only the new chunk (and the 6
        // bytes before it, for a tag split across chunks) is searched.
        let from = head.len().saturating_sub(6);
        head.extend_from_slice(c);
        !head[from..].windows(7).any(|w| w.eq_ignore_ascii_case(b"</head>"))
    });
    let mut reached = true;
    match r {
        // Unreachable: try again another time. Any answer (also 404 or too large) means the
        // site is there; its /favicon.ico may still work.
        Err(Error::Win(..)) | Err(Error::TimedOut) => reached = false,
        Ok(_) | Err(_) => {}
    }
    let mut urls = if head.is_empty() { Vec::new() } else { candidates(&String::from_utf8_lossy(&head), page) };
    drop(head);
    urls.truncate(TRIES);
    let ico = format!("{origin}/favicon.ico");
    if !urls.contains(&ico) {
        urls.push(ico);
    }
    for u in urls {
        match client.get_limited(&u, TIMEOUT, ICON_MAX) {
            Ok(b) if usable(&b) => return Ok(Some(b)),
            Ok(_) => {}
            Err(Error::Win(..)) | Err(Error::TimedOut) => {}
            Err(_) => reached = true,
        }
    }
    if reached { Ok(None) } else { Err(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_site_icons_best_first() {
        let html = r#"<html><head>
            <link rel="icon" href="/favicon-16.png" sizes="16x16">
            <LINK REL="shortcut icon" HREF="favicon.ico">
            <link rel="icon" type="image/svg+xml" href="/i.svg">
            <link rel="mask-icon" href="/m.svg">
            <link rel="apple-touch-icon" href="https://cdn.other.net/t.png">
            <link rel=icon href=/big.png?v=2&amp;x=1 sizes="32x32 192x192">
            <link rel="apple-touch-icon" href="//static.example.com/touch.png">
            <link rel="stylesheet" href="/s.css">
        </head>"#;
        assert_eq!(
            candidates(html, "https://www.example.com/a/b?q=1"),
            vec![
                "https://www.example.com/big.png?v=2&x=1",
                "https://static.example.com/touch.png",
                "https://www.example.com/favicon-16.png",
                "https://www.example.com/a/favicon.ico",
            ]
        );
        assert!(candidates(html, "ftp://x").is_empty());
    }

    #[test]
    fn sites() {
        assert!(same_site("example.com", "www.example.com"));
        assert!(same_site("cdn.example.com", "www.example.com"));
        assert!(same_site("a.b.io", "b.io"));
        assert!(!same_site("badexample.com", "example.com"));
        assert!(!same_site("github.githubassets.com", "github.com"));
        assert_eq!(origin_of("HTTPS://Ex.com:8443/x").unwrap(), ("https://ex.com:8443".into(), "ex.com".into()));
        assert_eq!(resolve("data:image/png;base64,AA", "https://a.io/", "https://a.io"), None);
        assert_eq!(resolve("i.png", "https://a.io", "https://a.io").as_deref(), Some("https://a.io/i.png"));
        assert_eq!(attr("<link data-rel=x rel=icon>", "rel").as_deref(), Some("icon"));
    }
}
