//! Automatic updates: the state the island shows and the pure parts of a check (updater.js and
//! what electron-updater does for it with the GitHub provider).
//!
//! A check reads the latest GitHub release, takes its `latest.yml` (written by electron-builder
//! next to the installer: version, file name, SHA-512 and size), compares the version with ours,
//! downloads the installer and accepts it only if its size and SHA-512 match `latest.yml`, exactly
//! what electron-updater verifies. Prereleases are never offered (`allowPrerelease = false`).

use serde_json::Value;
use crate::{say, sayf};

/// updater.js `state.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    /// No check yet.
    #[default]
    Idle,
    /// A development build: nothing to update (`npm start` in the reference).
    Dev,
    Checking,
    /// Up to date.
    None,
    Downloading,
    /// Downloaded and verified; installs on quit or on "Kur".
    Ready,
    Error,
}

/// updater.js `state` (what the island paints).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateState {
    pub status: Status,
    /// The version being downloaded / ready.
    pub version: String,
    pub percent: u8,
    /// First line of the error, at most 160 characters (shown as the button's tooltip).
    pub error: String,
}

impl UpdateState {
    /// app.js `updLabel`: the text of the update button in the settings header.
    pub fn label(&self) -> String {
        match self.status {
            Status::Checking => say!("Denetleniyor…", "Checking…").into(),
            Status::Downloading => sayf!("{} indiriliyor %{}", "Downloading {} {}%", self.version, self.percent),
            Status::Ready => sayf!("{} hazır · Şimdi kur", "{} is ready · Install now", self.version),
            Status::None => say!("Güncel · Denetle", "Up to date · Check").into(),
            Status::Error => say!("Denetlenemedi · Tekrar dene", "Check failed · Try again").into(),
            Status::Dev => say!("Geliştirme sürümü", "Development build").into(),
            Status::Idle => say!("Güncellemeleri denetle", "Check for updates").into(),
        }
    }

    /// app.js `paintUpd`: the button does nothing while a check or download runs (or in a
    /// development build).
    pub fn busy(&self) -> bool {
        matches!(self.status, Status::Checking | Status::Downloading | Status::Dev)
    }
}

/// updater.js: the error text kept for the tooltip (first line, 160 characters).
pub fn short_error(e: &str) -> String {
    e.lines().next().unwrap_or("").chars().take(160).collect()
}

/// A semantic version `MAJOR.MINOR.PATCH[-pre][+build]`, an optional leading `v` allowed (tags).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub nums: [u64; 3],
    /// Dot-separated prerelease identifiers; empty for a release.
    pub pre: Vec<String>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, p),
            None => (s, ""),
        };
        let mut nums = [0u64; 3];
        let mut parts = core.split('.');
        for n in &mut nums {
            let p = parts.next()?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *n = p.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let pre: Vec<String> = if pre.is_empty() { Vec::new() } else { pre.split('.').map(String::from).collect() };
        if pre.iter().any(|p| p.is_empty()) {
            return None;
        }
        Some(Version { nums, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// semver precedence (build metadata ignored).
    pub fn cmp_semver(&self, o: &Version) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match self.nums.cmp(&o.nums) {
            Equal => {}
            other => return other,
        }
        match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => return Equal,
            (true, false) => return Greater,
            (false, true) => return Less,
            _ => {}
        }
        for (a, b) in self.pre.iter().zip(&o.pre) {
            let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Less,
                (Err(_), Ok(_)) => Greater,
                _ => a.cmp(b),
            };
            if ord != Equal {
                return ord;
            }
        }
        self.pre.len().cmp(&o.pre.len())
    }
}

/// electron-updater's decision: offer `latest` only if it is a release (no prereleases) and
/// strictly newer than `current`.
pub fn is_update(latest: &str, current: &str) -> bool {
    match (Version::parse(latest), Version::parse(current)) {
        (Some(l), Some(c)) => !l.is_prerelease() && l.cmp_semver(&c) == std::cmp::Ordering::Greater,
        _ => false,
    }
}

/// One file of `latest.yml`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FeedFile {
    pub url: String,
    /// Base64 SHA-512 of the file.
    pub sha512: String,
    pub size: Option<u64>,
}

/// `latest.yml` as electron-builder writes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Feed {
    pub version: String,
    pub files: Vec<FeedFile>,
    /// The legacy top-level `path` / `sha512` (older feeds have only these).
    pub path: String,
    pub sha512: String,
}

/// A scalar value: plain, 'single quoted' ('' is a quote) or "double quoted" (no escapes are
/// written by electron-builder for these fields).
fn yml_value(v: &str) -> String {
    let t = v.trim();
    if let Some(x) = t.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        x.replace("''", "'")
    } else if let Some(x) = t.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        x.to_string()
    } else {
        t.to_string()
    }
}

/// Reads the small YAML subset electron-builder writes for `latest.yml`: top-level `key: value`
/// lines and a `files:` list of `- url / sha512 / size` maps. Anything else is ignored.
pub fn parse_feed(text: &str) -> Option<Feed> {
    let mut feed = Feed::default();
    let mut in_files = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented {
            in_files = false;
            let Some((k, v)) = line.split_once(':') else { continue };
            match k.trim() {
                "version" => feed.version = yml_value(v),
                "path" => feed.path = yml_value(v),
                "sha512" => feed.sha512 = yml_value(v),
                "files" => in_files = true,
                _ => {}
            }
            continue;
        }
        if !in_files {
            continue;
        }
        let mut item = line.trim_start();
        if let Some(rest) = item.strip_prefix('-') {
            feed.files.push(FeedFile::default());
            item = rest.trim_start();
            if item.is_empty() {
                continue;
            }
        }
        let Some(f) = feed.files.last_mut() else { continue };
        let Some((k, v)) = item.split_once(':') else { continue };
        match k.trim() {
            "url" => f.url = yml_value(v),
            "sha512" => f.sha512 = yml_value(v),
            "size" => f.size = yml_value(v).parse().ok(),
            _ => {}
        }
    }
    if feed.files.is_empty() && !feed.path.is_empty() {
        feed.files.push(FeedFile { url: feed.path.clone(), sha512: feed.sha512.clone(), size: None });
    }
    (!feed.version.is_empty() && !feed.files.is_empty()).then_some(feed)
}

/// electron-updater (NSIS target): the first file that is an `.exe`, else the first file.
pub fn pick_installer(feed: &Feed) -> Option<&FeedFile> {
    feed.files
        .iter()
        .find(|f| f.url.to_ascii_lowercase().ends_with(".exe"))
        .or(feed.files.first())
        .filter(|f| !f.url.is_empty() && !f.sha512.is_empty())
}

/// A file name from the feed is used as a local file name: only a plain name is accepted (no
/// folders, no `..`, nothing Windows reserves).
pub fn safe_file_name(url: &str) -> Option<String> {
    let name = url.rsplit('/').next()?;
    let name = name.split(['?', '#']).next()?;
    let ok = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_. ".contains(c));
    ok.then(|| name.to_string())
}

/// GitHub's `releases/latest` answer: the tag and every asset as (name, download URL). `None`
/// for a draft or prerelease (that endpoint never returns those, but a test feed might).
pub fn release_assets(release: &Value) -> Option<(String, Vec<(String, String)>)> {
    if release.get("draft").and_then(Value::as_bool) == Some(true)
        || release.get("prerelease").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let tag = release.get("tag_name")?.as_str()?.to_string();
    let assets = release
        .get("assets")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?;
            let url = a.get("browser_download_url")?.as_str()?;
            url.starts_with("https://").then(|| (name.to_string(), url.to_string()))
        })
        .collect();
    Some((tag, assets))
}

/// The download URL of the asset named `name` (GitHub turns spaces into dots in asset names,
/// electron-builder writes the feed with the asset name already).
pub fn asset_url<'a>(assets: &'a [(String, String)], name: &str) -> Option<&'a str> {
    assets.iter().find(|(n, _)| n == name).map(|(_, u)| u.as_str())
}

/// Standard base64 (with or without padding) -> bytes.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The download is accepted only when its SHA-512 is the one `latest.yml` names (electron-updater
/// "sha512 checksum mismatch").
pub fn sha512_matches(expected_b64: &str, digest: &[u8]) -> bool {
    base64_decode(expected_b64).is_some_and(|e| e.len() == 64 && e == digest)
}

/// Percent of a download, 0..=100 (`Math.round(p.percent)`).
pub fn percent(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    ((done.min(total) as f64 * 100.0 / total as f64).round()) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const YML: &str = "version: 1.3.0\nfiles:\n  - url: Adacik-Setup-1.3.0.exe\n    sha512: AG7I6o5NmzagppyA98yFWGv0O3Kxy+ddzhRtGJvcDPL//uRWTOQzpc8sn0NurEGS9CcW1HruGzM5lOaSTjsbJg==\n    size: 113357134\npath: Adacik-Setup-1.3.0.exe\nsha512: AG7I6o5NmzagppyA98yFWGv0O3Kxy+ddzhRtGJvcDPL//uRWTOQzpc8sn0NurEGS9CcW1HruGzM5lOaSTjsbJg==\nreleaseDate: '2026-11-20T21:08:10.212Z'\n";

    #[test]
    fn compares_versions() {
        assert!(is_update("1.4.0", "1.3.0"));
        assert!(is_update("v1.3.10", "1.3.9"));
        assert!(is_update("2.0.0", "1.99.99"));
        assert!(!is_update("1.3.0", "1.3.0"));
        assert!(!is_update("1.2.9", "1.3.0"));
        // No prereleases (allowPrerelease = false), even if newer.
        assert!(!is_update("1.4.0-beta.1", "1.3.0"));
        assert!(is_update("1.3.0", "1.3.0-rc.1"));
        assert!(!is_update("junk", "1.3.0"));
        assert!(!is_update("1.4", "1.3.0"));
        let a = Version::parse("1.0.0-alpha.1").unwrap();
        let b = Version::parse("1.0.0-alpha.beta").unwrap();
        let c = Version::parse("1.0.0-beta.11").unwrap();
        let d = Version::parse("1.0.0-beta.2").unwrap();
        assert_eq!(a.cmp_semver(&b), std::cmp::Ordering::Less);
        assert_eq!(d.cmp_semver(&c), std::cmp::Ordering::Less);
        assert_eq!(Version::parse("1.2.3+build.5").unwrap().nums, [1, 2, 3]);
    }

    #[test]
    fn parses_electron_builder_feed() {
        let f = parse_feed(YML).unwrap();
        assert_eq!(f.version, "1.3.0");
        assert_eq!(f.files.len(), 1);
        let i = pick_installer(&f).unwrap();
        assert_eq!(i.url, "Adacik-Setup-1.3.0.exe");
        assert_eq!(i.size, Some(113357134));
        assert_eq!(base64_decode(&i.sha512).unwrap().len(), 64);
        // Legacy feed: only path + sha512.
        let old = parse_feed("version: '1.2.0'\npath: A.exe\nsha512: QUJD\n").unwrap();
        assert_eq!(old.version, "1.2.0");
        assert_eq!(old.files[0].url, "A.exe");
        assert!(parse_feed("files:\n  - url: a.exe\n").is_none());
        assert!(parse_feed("").is_none());
    }

    #[test]
    fn picks_the_exe() {
        let f = Feed {
            version: "1.0.0".into(),
            files: vec![
                FeedFile { url: "a.blockmap".into(), sha512: "x".into(), size: None },
                FeedFile { url: "A.EXE".into(), sha512: "y".into(), size: None },
            ],
            ..Feed::default()
        };
        assert_eq!(pick_installer(&f).unwrap().url, "A.EXE");
    }

    #[test]
    fn file_names_are_plain() {
        assert_eq!(safe_file_name("Adacik-Setup-1.4.0.exe").as_deref(), Some("Adacik-Setup-1.4.0.exe"));
        assert_eq!(safe_file_name("https://h/x/Adacik Setup.exe?a=1").as_deref(), Some("Adacik Setup.exe"));
        assert_eq!(safe_file_name("..\\evil.exe"), None);
        assert_eq!(safe_file_name(".."), None);
        assert_eq!(safe_file_name("a/"), None);
        assert_eq!(safe_file_name("c:evil.exe"), None);
    }

    #[test]
    fn reads_github_release() {
        let j: Value = serde_json::from_str(
            r#"{"tag_name":"v1.4.0","draft":false,"prerelease":false,"assets":[
                {"name":"latest.yml","browser_download_url":"https://github.com/o/r/releases/download/v1.4.0/latest.yml"},
                {"name":"Adacik-Setup-1.4.0.exe","browser_download_url":"https://github.com/o/r/releases/download/v1.4.0/Adacik-Setup-1.4.0.exe"},
                {"name":"bad","browser_download_url":"http://insecure/x"}]}"#,
        )
        .unwrap();
        let (tag, assets) = release_assets(&j).unwrap();
        assert_eq!(tag, "v1.4.0");
        assert_eq!(assets.len(), 2);
        assert!(asset_url(&assets, "latest.yml").unwrap().ends_with("/latest.yml"));
        assert_eq!(asset_url(&assets, "nope"), None);
        let pre: Value = serde_json::from_str(r#"{"tag_name":"v2","prerelease":true,"assets":[]}"#).unwrap();
        assert!(release_assets(&pre).is_none());
    }

    #[test]
    fn decodes_base64_and_checks_sha512() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("+/+/").unwrap(), vec![0xfb, 0xff, 0xbf]);
        assert!(base64_decode("a$b").is_none());
        let d = [7u8; 64];
        let b64 = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBw==";
        assert!(sha512_matches(b64, &d));
        assert!(!sha512_matches(b64, &[8u8; 64]));
        assert!(!sha512_matches("aGVsbG8=", b"hello"));
    }

    #[test]
    fn labels_like_app_js() {
        let mut s = UpdateState::default();
        assert_eq!(s.label(), "Güncellemeleri denetle");
        s.status = Status::Downloading;
        s.version = "1.4.0".into();
        s.percent = 42;
        assert_eq!(s.label(), "1.4.0 indiriliyor %42");
        assert!(s.busy());
        s.status = Status::Ready;
        assert_eq!(s.label(), "1.4.0 hazır · Şimdi kur");
        assert!(!s.busy());
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(300, 200), 100);
        assert_eq!(short_error("a\nb"), "a");
    }
}
