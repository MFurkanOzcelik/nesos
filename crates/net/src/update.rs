//! Automatic updates from GitHub Releases (updater.js + electron-updater, GitHub provider).
//!
//! A check runs on its own short-lived `adacik-update` thread: it reads the latest release,
//! its `latest.yml`, compares the version, downloads the installer into a cache folder and keeps
//! it only if its size and SHA-512 are the ones `latest.yml` names (what electron-updater
//! verifies). Every step is reported with [`Event::Update`]. Nothing runs between checks; the
//! schedule (a minute after start, then every 6 hours) is a pair of UI timers.
//!
//! The installer runs when the app quits ([`Updater::install_on_quit`], electron-updater's
//! `autoInstallOnAppQuit`) or at once when the user clicks "Kur" ([`Updater::install`],
//! `quitAndInstall(isSilent = true, isForceRunAfter = true)`). The command line is the NSIS one
//! electron-updater uses (`/S --updated`, plus `--force-run` to start the app again).
//!
//! Development builds never check (updater.js: `!app.isPackaged`): the updater is on only in a
//! build made with `ADACIK_UPDATER=1` in the environment (the release pipeline), or when the test
//! hook `ADACIK_UPDATE_FEED` names a local feed: a folder or an `http://127.0.0.1:<port>/` base
//! holding `latest.yml` and the installer (`KLON_UPDATE_URL` in the reference). With the test
//! hook the installer is downloaded and verified but never started: the step is only logged.
//! `ADACIK_UPDATE_DIR` moves the download folder (tests keep it out of `%LOCALAPPDATA%`).

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use adacik_core::event::{Event, EventSender};
use adacik_core::update::{self as upd, Status, UpdateState};

use crate::http;
use adacik_core::{say, sayf};

/// The release feed of the published app (package.json `build.publish`).
const RELEASE_API: &str = "https://api.github.com/repos/MFurkanOzcelik/nesos/releases/latest";
const USER_AGENT: &str = "Nesos-Updater";
/// Every WinHTTP step of a check or download.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// `latest.yml` is a few hundred bytes.
const MAX_FEED: usize = 64 * 1024;
/// The 1.3.0 installer is 108 MB; anything far larger is not ours.
const MAX_INSTALLER: u64 = 1 << 30;

#[derive(Clone)]
enum Source {
    GitHub,
    /// `ADACIK_UPDATE_FEED`: a local folder or an `http(s)://` base URL.
    Test(String),
}

/// Starts checks and runs the verified installer.
#[derive(Clone)]
pub struct Updater {
    tx: EventSender,
    /// `None`: a development build, the updater is off.
    source: Option<Source>,
    dir: Option<PathBuf>,
    /// The verified installer, set by the check thread; taken by the first install.
    ready: Arc<Mutex<Option<PathBuf>>>,
}

impl Updater {
    pub fn new(tx: EventSender) -> Updater {
        let test = std::env::var("ADACIK_UPDATE_FEED").ok().filter(|v| !v.trim().is_empty());
        let source = match test {
            Some(f) => Some(Source::Test(f.trim().to_string())),
            None if option_env!("ADACIK_UPDATER") == Some("1") => Some(Source::GitHub),
            None => None,
        };
        let dir = std::env::var_os("ADACIK_UPDATE_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("adacik-updater").join("pending")));
        Updater { tx, source, dir, ready: Arc::new(Mutex::new(None)) }
    }

    /// False in a development build (updater.js `status: 'dev'`).
    pub fn enabled(&self) -> bool {
        self.source.is_some() && self.dir.is_some()
    }

    /// One check (and download). The caller keeps at most one in flight (updater.js skips a
    /// check while checking, downloading or ready).
    pub fn check(&self) {
        let (Some(source), Some(dir)) = (self.source.clone(), self.dir.clone()) else {
            let state = UpdateState { status: Status::Dev, ..Default::default() };
            self.tx.send(Event::Update { state, installer: None });
            return;
        };
        let tx = self.tx.clone();
        let ready = self.ready.clone();
        let own_dir = std::env::var_os("ADACIK_UPDATE_DIR").is_none();
        let started = std::thread::Builder::new()
            .name("adacik-update".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let send = |state: UpdateState, installer: Option<PathBuf>| {
                    tx.send(Event::Update { state, installer });
                };
                send(UpdateState { status: Status::Checking, ..Default::default() }, None);
                match run(&source, &dir, own_dir, env!("CARGO_PKG_VERSION"), &send) {
                    Ok(None) => send(UpdateState { status: Status::None, ..Default::default() }, None),
                    Ok(Some((version, path))) => {
                        *ready.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
                        send(UpdateState { status: Status::Ready, version, percent: 100, ..Default::default() }, Some(path));
                    }
                    Err(e) => {
                        eprintln!("adacik: update check failed ({e})");
                        send(UpdateState { status: Status::Error, error: upd::short_error(&e), ..Default::default() }, None);
                    }
                }
            });
        if let Err(e) = started {
            eprintln!("adacik: update thread not started ({e})");
        }
    }

    /// "Kur": starts the installer (silent, the app starts again afterwards). True when it was
    /// started; the caller then quits. With the test feed it is only logged.
    pub fn install(&self) -> bool {
        self.launch(true)
    }

    /// The app is quitting: a downloaded update installs now (silently, without restarting).
    pub fn install_on_quit(&self) {
        self.launch(false);
    }

    fn launch(&self, run_after: bool) -> bool {
        let Some(path) = self.ready.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
        let mut args = vec!["/S", "--updated"];
        if run_after {
            args.push("--force-run");
        }
        if matches!(self.source, Some(Source::Test(_))) {
            eprintln!(
                "adacik: update: test feed, installer NOT started (would run {} {})",
                path.display(),
                args.join(" ")
            );
            return false;
        }
        match std::process::Command::new(&path).args(&args).spawn() {
            Ok(_) => true,
            Err(e) => {
                eprintln!("adacik: installer not started ({e})");
                false
            }
        }
    }
}

/// `Ok(None)`: up to date. `Ok(Some(version, installer))`: downloaded and verified.
fn run(
    source: &Source,
    dir: &Path,
    own_dir: bool,
    current: &str,
    send: &dyn Fn(UpdateState, Option<PathBuf>),
) -> Result<Option<(String, PathBuf)>, String> {
    let client = || http::Client::new(USER_AGENT).map_err(net_err);
    // The feed and a way to turn its file name into a download location.
    enum Loc {
        Url(String),
        File(PathBuf),
    }
    let (feed, locate): (upd::Feed, Box<dyn Fn(&str) -> Option<Loc>>) = match source {
        Source::GitHub => {
            let c = client()?;
            let release = c.get_json(RELEASE_API, STEP_TIMEOUT).map_err(net_err)?;
            let (_tag, assets) = upd::release_assets(&release).ok_or(say!("Sürüm bilgisi okunamadı", "The version information could not be read"))?;
            let yml_url = upd::asset_url(&assets, "latest.yml").ok_or(say!("Sürümde latest.yml yok", "The release has no latest.yml"))?.to_string();
            let text = c.get_limited(&yml_url, STEP_TIMEOUT, MAX_FEED).map_err(net_err)?;
            let feed = upd::parse_feed(&String::from_utf8_lossy(&text)).ok_or(say!("latest.yml okunamadı", "latest.yml could not be read"))?;
            (feed, Box::new(move |name: &str| upd::asset_url(&assets, name).map(|u| Loc::Url(u.to_string()))))
        }
        Source::Test(base) if base.starts_with("http://") || base.starts_with("https://") => {
            let base = base.trim_end_matches('/').to_string();
            let text = client()?.get_limited(&format!("{base}/latest.yml"), STEP_TIMEOUT, MAX_FEED).map_err(net_err)?;
            let feed = upd::parse_feed(&String::from_utf8_lossy(&text)).ok_or(say!("latest.yml okunamadı", "latest.yml could not be read"))?;
            (feed, Box::new(move |name: &str| Some(Loc::Url(format!("{base}/{}", http::encode_component(name))))))
        }
        Source::Test(folder) => {
            let folder = PathBuf::from(folder);
            let text = fs::read_to_string(folder.join("latest.yml")).map_err(|e| sayf!("latest.yml okunamadı ({e})", "latest.yml could not be read ({e})"))?;
            let feed = upd::parse_feed(&text).ok_or(say!("latest.yml okunamadı", "latest.yml could not be read"))?;
            (feed, Box::new(move |name: &str| Some(Loc::File(folder.join(name)))))
        }
    };
    if !upd::is_update(&feed.version, current) {
        return Ok(None);
    }
    let file = upd::pick_installer(&feed).ok_or(say!("latest.yml'de kurulum dosyası yok", "latest.yml names no setup file"))?;
    let name = upd::safe_file_name(&file.url).ok_or(say!("Geçersiz dosya adı", "Invalid file name"))?;
    if file.size.is_some_and(|s| s > MAX_INSTALLER) {
        return Err(say!("Kurulum dosyası çok büyük", "The setup file is too large").into());
    }
    let version = feed.version.clone();
    let progress = |p: u8| {
        send(UpdateState { status: Status::Downloading, version: version.clone(), percent: p, ..Default::default() }, None)
    };
    progress(0);
    fs::create_dir_all(dir).map_err(|e| sayf!("İndirme klasörü açılamadı ({e})", "The download folder could not be opened ({e})"))?;
    let dest = dir.join(&name);
    // Downloaded before (an earlier run that did not install): reused if it still verifies.
    if dest.is_file() && verify_file(&dest, file) {
        return Ok(Some((version, dest)));
    }
    if own_dir {
        clean(dir, &name);
    }
    let part = dir.join(format!("{name}.part"));
    let _ = fs::remove_file(&part);
    let result = (|| -> Result<(), String> {
        let mut out = fs::File::create(&part).map_err(|e| sayf!("Dosya yazılamadı ({e})", "The file could not be written ({e})"))?;
        let mut hash = crate::sha512::Sha512::new().ok_or(say!("SHA-512 kullanılamıyor", "SHA-512 is not available"))?;
        let mut done: u64 = 0;
        let total = std::cell::Cell::new(file.size.unwrap_or(0));
        let mut shown = 0u8;
        let mut write = |chunk: &[u8]| -> bool {
            if out.write_all(chunk).is_err() {
                return false;
            }
            hash.update(chunk);
            done += chunk.len() as u64;
            let p = upd::percent(done, total.get());
            if p != shown {
                shown = p;
                progress(p);
            }
            true
        };
        match locate(&name).ok_or(say!("Kurulum dosyası sürümde yok", "The setup file is not in the release"))? {
            Loc::Url(u) => {
                client()?
                    .get_stream(&u, STEP_TIMEOUT, None, MAX_INSTALLER, &mut |len| {
                        if total.get() == 0 {
                            total.set(len);
                        }
                    }, &mut write)
                    .map_err(net_err)?;
            }
            Loc::File(p) => {
                let mut src = fs::File::open(&p).map_err(|e| sayf!("Kurulum dosyası okunamadı ({e})", "The setup file could not be read ({e})"))?;
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = src.read(&mut buf).map_err(|e| sayf!("Kurulum dosyası okunamadı ({e})", "The setup file could not be read ({e})"))?;
                    if n == 0 {
                        break;
                    }
                    if !write(&buf[..n]) {
                        return Err(say!("Dosya yazılamadı", "The file could not be written").into());
                    }
                }
            }
        }
        out.flush().map_err(|e| sayf!("Dosya yazılamadı ({e})", "The file could not be written ({e})"))?;
        drop(out);
        if file.size.is_some_and(|s| s != done) {
            return Err(sayf!("Boyut uyuşmuyor ({done} / {})", "The size does not match ({done} / {})", file.size.unwrap_or(0)));
        }
        let digest = hash.finish().ok_or(say!("SHA-512 hesaplanamadı", "SHA-512 could not be computed"))?;
        if !upd::sha512_matches(&file.sha512, &digest) {
            return Err(say!("Doğrulama başarısız: SHA-512 uyuşmuyor", "Verification failed: SHA-512 does not match").into());
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    let _ = fs::remove_file(&dest);
    fs::rename(&part, &dest).map_err(|e| sayf!("Dosya taşınamadı ({e})", "The file could not be moved ({e})"))?;
    Ok(Some((version, dest)))
}

/// Size and SHA-512 of a file already on disk.
fn verify_file(path: &Path, file: &upd::FeedFile) -> bool {
    let Ok(mut f) = fs::File::open(path) else { return false };
    let Some(mut hash) = crate::sha512::Sha512::new() else { return false };
    let mut buf = vec![0u8; 64 * 1024];
    let mut len: u64 = 0;
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hash.update(&buf[..n]);
                len += n as u64;
            }
            Err(_) => return false,
        }
    }
    file.size.is_none_or(|s| s == len) && hash.finish().is_some_and(|d| upd::sha512_matches(&file.sha512, &d))
}

/// Old installers and broken downloads in our own cache folder (never in a folder the test hook
/// names), so an installed update does not leave 100 MB behind.
fn clean(dir: &Path, keep: &str) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if n != keep.to_ascii_lowercase() && (n.ends_with(".exe") || n.ends_with(".part")) {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn net_err(e: http::Error) -> String {
    match e {
        http::Error::Win(_, 12007) => say!("Sunucu bulunamadı (çevrimdışı?)", "Server not found (offline?)").into(),
        http::Error::Win(_, 12002) | http::Error::TimedOut => say!("Zaman aşımı", "Timed out").into(),
        http::Error::Win(_, 12029) => say!("Sunucuya bağlanılamadı", "Could not connect to the server").into(),
        http::Error::Status(404) => say!("Sürüm bulunamadı (HTTP 404)", "Release not found (HTTP 404)").into(),
        http::Error::Status(s) => sayf!("Sunucu hatası (HTTP {s})", "Server error (HTTP {s})"),
        http::Error::Write => say!("Dosya yazılamadı", "The file could not be written").into(),
        other => other.to_string(),
    }
}
