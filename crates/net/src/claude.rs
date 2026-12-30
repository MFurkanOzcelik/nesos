//! The listener Claude Code's hooks post to, on this PC only, and the switch that registers them in
//! Claude's settings file. What the messages mean is `adacik_core::claude`'s business.
//!
//! No thread while the switch is off. While it is on: one asleep in `accept`, and one per Claude
//! session asleep until that program ends (a crashed one says nothing, and its ring would turn for
//! ever). A permission or a question keeps its connection open until it is answered. Claude does not close it
//! when the answer is given in its own app, but it writes in its session file that it waits no
//! more; so as long as something is asked, and only then, that folder is watched.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use adacik_core::claude::{self, ASK_SECS, HEADER, News, PATH, PORT, SessionFile, What};
use adacik_core::event::{Event, EventSender};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent, WaitForMultipleObjects,
};

use crate::cng;
use adacik_core::say;

const STACK: usize = 128 * 1024;
const HEAD_MAX: usize = 16 * 1024;
/// A file Claude wants to write comes whole.
const BODY_MAX: usize = 8 * 1024 * 1024;
/// Claude sends a message in one go; nobody gets to hold a thread longer.
const READ_MAX: Duration = Duration::from_secs(5);

/// An event any number of threads can wait for; stays set.
struct Signal(HANDLE);
// SAFETY: a kernel handle, valid in every thread until the last owner closes it.
unsafe impl Send for Signal {}
unsafe impl Sync for Signal {}
impl Signal {
    fn new() -> Option<Arc<Signal>> {
        // SAFETY: plain call; manual reset, not set, no name.
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        (h != 0).then(|| Arc::new(Signal(h)))
    }
    fn set(&self) {
        // SAFETY: the handle is open as long as `self`.
        unsafe { SetEvent(self.0) };
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: ours, and nobody waits for it any more.
        unsafe { CloseHandle(self.0) };
    }
}

/// Something that waits for the user.
struct Wait {
    session: String,
    done: Arc<Signal>,
    /// Where the answer goes; a question for the Claude app alone has none.
    to: Option<TcpStream>,
}

struct Inner {
    tx: EventSender,
    dir: PathBuf,
    key: String,
    port: u16,
    next: AtomicU32,
    waits: Mutex<HashMap<u32, Wait>>,
    /// Sessions whose process is watched.
    watched: Mutex<HashSet<String>>,
    stopping: AtomicBool,
    stop: Arc<Signal>,
}

/// Claude's settings, the listener, and the answers. Used from the UI thread.
pub struct Claude {
    tx: EventSender,
    dir: Option<PathBuf>,
    running: Option<(Arc<Inner>, JoinHandle<()>)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn home() -> Option<PathBuf> {
    // Where Claude Code itself looks.
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => Some(d.into()),
        None => Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".claude")),
    }
}

impl Claude {
    /// Listens if the hooks are registered: Claude's file is the only place that says so.
    pub fn new(tx: EventSender) -> Claude {
        let mut me = Claude { tx, dir: home(), running: None };
        if let Some(key) = me.dir.as_deref().and_then(|d| claude::key(&std::fs::read_to_string(d.join("settings.json")).ok()?)) {
            if me.listen(key, PORT).is_none() {
                me.tx.send(Event::Claude(Box::new(News::Down)));
            }
        }
        me
    }

    /// Claude Code has been used on this PC.
    pub fn here(&self) -> bool {
        self.dir.as_ref().is_some_and(|d| d.is_dir())
    }

    pub fn on(&self) -> bool {
        self.running.is_some()
    }

    /// Registers the hooks and listens, or takes them out again. The error is for the user.
    pub fn switch(&mut self, on: bool) -> Result<(), &'static str> {
        let dir = self.dir.clone().ok_or(say!("Claude Code bulunamadı", "Claude Code was not found"))?;
        if !on {
            write_hooks(&dir, None)?;
            self.close();
            return Ok(());
        }
        let key = cng::random_text().ok_or(say!("Anahtar üretilemedi", "Could not make a key"))?;
        self.close();
        // Listen first: hooks nobody answers would only show errors in Claude.
        self.listen(key.clone(), PORT).ok_or(say!("8322 numaralı bağlantı noktası dolu", "Port 8322 is in use"))?;
        write_hooks(&dir, Some(&key)).inspect_err(|_| self.close())
    }

    fn listen(&mut self, key: String, port: u16) -> Option<u16> {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
        let port = l.local_addr().ok()?.port();
        let inner = Arc::new(Inner {
            tx: self.tx.clone(),
            dir: self.dir.clone()?,
            key,
            port,
            next: AtomicU32::new(1),
            waits: Mutex::default(),
            watched: Mutex::default(),
            stopping: AtomicBool::new(false),
            stop: Signal::new()?,
        });
        let me = inner.clone();
        let t = std::thread::Builder::new().name("adacik-claude".into()).stack_size(STACK).spawn(move || {
            for c in l.incoming() {
                if me.stopping.load(Ordering::Acquire) {
                    return;
                }
                let Ok(c) = c else { continue };
                let me = me.clone();
                spawn(move || me.serve(c));
            }
        });
        self.running = Some((inner, t.ok()?));
        Some(port)
    }

    fn close(&mut self) {
        let Some((me, thread)) = self.running.take() else { return };
        me.stopping.store(true, Ordering::Release);
        me.stop.set();
        // The listener blocks in accept; a connection of our own is what wakes it. Waited for, so
        // that the port is free again.
        if TcpStream::connect((Ipv4Addr::LOCALHOST, me.port)).is_ok() {
            let _ = thread.join();
        }
        // Whoever still asks goes on in the Claude app.
        for (_, w) in lock(&me.waits).drain() {
            w.end("");
        }
    }

    /// The user's answer to `id`, as `adacik_core::claude` words it.
    pub fn answer(&self, id: u32, body: &str) {
        if let Some(w) = self.running.as_ref().and_then(|(me, _)| lock(&me.waits).remove(&id)) {
            w.end(body);
        }
    }

    /// The process that runs `session`.
    pub fn process(&self, session: &str) -> Option<u32> {
        self.running.as_ref()?.0.session(session).map(|s| s.pid).filter(|p| *p != 0)
    }
}

impl Wait {
    fn end(self, body: &str) {
        if let Some(s) = self.to {
            reply(&s, 200, body);
        }
        self.done.set();
    }
}

fn spawn(job: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name("adacik-claude".into()).stack_size(STACK).spawn(job) {
        eprintln!("adacik: thread not started ({e})");
    }
}

fn reply(mut s: &TcpStream, status: u16, body: &str) {
    let _ = s.write_all(
        format!("HTTP/1.1 {status} -\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
            .as_bytes(),
    );
    let _ = s.shutdown(Shutdown::Both);
}

/// Adds our hooks to Claude's settings, or removes them. The file is replaced in one step, and the
/// one from before is kept next to it when hooks go in.
fn write_hooks(dir: &Path, key: Option<&str>) -> Result<(), &'static str> {
    let odd = say!("Claude’un ayar dosyası okunamadı, değiştirilmedi", "Claude’s settings file could not be read, nothing changed");
    // (a linked file stays a link)
    let path = dir.join("settings.json");
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(odd),
    };
    let new = claude::edit(&old, key).ok_or(odd)?;
    if new == old || old.is_empty() && key.is_none() {
        return Ok(());
    }
    let fail = say!("Claude’un ayar dosyası yazılamadı", "Claude’s settings file could not be written");
    if key.is_some() && !old.is_empty() && claude::key(&old).is_none() {
        std::fs::write(path.with_file_name("settings.json.adacik-yedek"), &old).map_err(|_| fail)?;
    }
    let tmp = path.with_file_name("settings.json.adacik-tmp");
    std::fs::write(&tmp, new).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        fail
    })
}

impl Inner {
    fn news(&self, n: News) {
        self.tx.send(Event::Claude(Box::new(n)));
    }

    fn serve(self: Arc<Self>, s: TcpStream) {
        let Some(body) = request(&s, &self.key, self.port) else { return reply(&s, 403, "") };
        let Some(msg) = claude::message(&body) else { return reply(&s, 200, "") };
        drop(body);
        let session = msg.session.clone();
        // Unless it asks for more, a session that goes on has its answers.
        if !matches!(msg.what, What::Ask(_) | What::Question(_)) {
            let mut waits = lock(&self.waits);
            let old: Vec<u32> = waits.iter().filter(|(_, w)| w.session == session).map(|(i, _)| *i).collect();
            let old: Vec<_> = old.iter().filter_map(|i| waits.remove(i)).collect();
            drop(waits);
            old.into_iter().for_each(|w| w.end(""));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let SessionFile { name, app, pid, .. } = self.session(&session).unwrap_or_default();
        let done = match msg.what {
            What::Ask(_) | What::Question(_) => Signal::new(),
            _ => None,
        };
        let asks = matches!(msg.what, What::Ask(_) | What::Question(Some(_)));
        let keep = done.as_ref().filter(|_| asks).and_then(|_| s.try_clone().ok());
        if keep.is_none() {
            // Not held up by anything here.
            reply(&s, 200, "");
        }
        let Some(done) = done.filter(|_| !asks || keep.is_some()) else {
            if !matches!(msg.what, What::Ended) {
                self.watch_process(&session, pid);
            }
            return self.news(News::Event { id, name, app, msg });
        };
        lock(&self.waits).insert(id, Wait { session: session.clone(), done: done.clone(), to: keep });
        self.news(News::Event { id, name, app, msg });
        if asks {
            // Claude ended or gave up: the connection breaks.
            let done = done.clone();
            let _ = s.set_read_timeout(None);
            let Ok(mut c) = s.try_clone() else { return };
            spawn(move || {
                let _ = c.read(&mut [0]);
                done.set();
            });
        }
        self.wait(&session, &done);
        // Still there: the answer did not come from here.
        if let Some(w) = lock(&self.waits).remove(&id) {
            w.end("");
            self.news(News::Settled(id));
        }
        let _ = s.shutdown(Shutdown::Both);
    }

    /// Until `done`, or until Claude's session file says that it waits no longer.
    fn wait(&self, session: &str, done: &Signal) {
        let until = Instant::now() + Duration::from_secs(ASK_SECS);
        let dir: Vec<u16> = self.dir.join("sessions").to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated path that outlives the call.
        let changes = unsafe {
            FindFirstChangeNotificationW(dir.as_ptr(), 0, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME)
        };
        let handles = [done.0, changes];
        let n = if changes == INVALID_HANDLE_VALUE { 1 } else { 2 };
        let mut waited = false;
        loop {
            // The hook runs a moment before the file says "waiting".
            match self.session(session) {
                Some(f) if f.waits => waited = true,
                Some(_) if waited => break,
                _ => {}
            }
            let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            // SAFETY: `n` open handles.
            if left == 0 || unsafe { WaitForMultipleObjects(n, handles.as_ptr(), 0, left) } != WAIT_OBJECT_0 + 1 {
                break;
            }
            // Written in more than one step: this one may come before the file is whole again.
            std::thread::sleep(Duration::from_millis(30));
            // SAFETY: the open change handle.
            unsafe { FindNextChangeNotification(changes) };
        }
        if n == 2 {
            // SAFETY: ours, closed once.
            unsafe { FindCloseChangeNotification(changes) };
        }
    }

    /// Name, "waits for the user" and process of a session, from Claude's own files.
    fn session(&self, id: &str) -> Option<SessionFile> {
        std::fs::read_dir(self.dir.join("sessions")).ok()?.flatten().find_map(|f| {
            // A small file for each running Claude; anything big is something else.
            let small = f.metadata().is_ok_and(|m| m.is_file() && m.len() < 64 * 1024);
            claude::session_file(&small.then(|| std::fs::read_to_string(f.path()).ok())??, id)
        })
    }

    fn watch_process(self: &Arc<Self>, session: &str, pid: u32) {
        if pid == 0 || !lock(&self.watched).insert(session.to_string()) {
            return;
        }
        // SAFETY: plain call; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        let (me, session) = (self.clone(), session.to_string());
        if process == 0 {
            lock(&self.watched).remove(&session);
            return;
        }
        spawn(move || {
            // SAFETY: two open handles; the signal lives as long as `me`.
            let r = unsafe {
                let r = WaitForMultipleObjects(2, [me.stop.0, process].as_ptr(), 0, INFINITE);
                CloseHandle(process);
                r
            };
            lock(&me.watched).remove(&session);
            if r == WAIT_OBJECT_0 + 1 {
                me.news(News::Gone(session));
            }
        });
    }
}

/// The body of a message that is Claude's: right place, right secret.
fn request(mut s: &TcpStream, key: &str, port: u16) -> Option<Vec<u8>> {
    let start = Instant::now();
    s.set_read_timeout(Some(READ_MAX)).ok()?;
    let (mut b, mut buf) = (Vec::new(), [0u8; 8192]);
    let mut more = |b: &mut Vec<u8>| -> Option<()> {
        let n = s.read(&mut buf).ok().filter(|n| *n > 0 && start.elapsed() < READ_MAX)?;
        b.extend_from_slice(&buf[..n]);
        Some(())
    };
    let end = loop {
        if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if b.len() > HEAD_MAX {
            return None;
        }
        more(&mut b)?;
    };
    let len = {
        let head = std::str::from_utf8(&b[..end]).ok()?;
        let mut lines = head.split("\r\n");
        if lines.next()? != format!("POST {PATH} HTTP/1.1") {
            return None;
        }
        let get = |name: &str| {
            head.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
        };
        // The same time for every wrong secret, however much of it is right.
        let given = get(HEADER)?.as_bytes();
        let same = given.len() == key.len() && given.iter().zip(key.as_bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
        if !same || get("Host")? != format!("127.0.0.1:{port}") {
            return None;
        }
        get("Content-Length")?.parse::<usize>().ok().filter(|n| *n <= BODY_MAX)?
    };
    b.drain(..end + 4);
    while b.len() < len {
        more(&mut b)?;
    }
    b.truncate(len);
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use adacik_core::event::{self, EventReceiver};

    struct Rig {
        claude: Claude,
        rx: EventReceiver,
        queue: std::cell::RefCell<std::collections::VecDeque<Event>>,
        port: u16,
        dir: PathBuf,
    }
    fn rig(name: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("adacik-claude-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let (tx, rx) = event::channel();
        let mut claude = Claude { tx, dir: Some(dir.clone()), running: None };
        let port = claude.listen("geheim".into(), 0).unwrap();
        Rig { claude, rx, queue: Default::default(), port, dir }
    }
    impl Rig {
        fn send(&self, key: &str, body: &str) -> TcpStream {
            let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let p = self.port;
            write!(c, "POST {PATH} HTTP/1.1\r\nhost: 127.0.0.1:{p}\r\nx-adacik: {key}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            c
        }
        fn next(&self) -> Option<Event> {
            self.rx.drain(|e| self.queue.borrow_mut().push_back(e));
            self.queue.borrow_mut().pop_front()
        }
        fn news(&self) -> News {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if let Some(Event::Claude(n)) = self.next() {
                    return *n;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no news")
        }
        fn status(&self, status: &str) {
            let f = format!(r#"{{"pid":0,"sessionId":"s","name":"Web sitesi","status":"{status}"}}"#);
            std::fs::write(self.dir.join("sessions/1.json"), f).unwrap();
        }
    }
    impl Drop for Rig {
        fn drop(&mut self) {
            self.claude.close();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
    fn read(mut c: TcpStream) -> String {
        let mut s = String::new();
        c.read_to_string(&mut s).unwrap();
        s
    }
    const ASK: &str = r#"{"session_id":"s","cwd":"C:\\web","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}}"#;

    #[test]
    fn only_claude_is_heard() {
        let r = rig("key");
        let stop = r#"{"session_id":"s","cwd":"C:\\web","hook_event_name":"Stop"}"#;
        assert!(read(r.send("falsch", stop)).starts_with("HTTP/1.1 403"));
        assert!(read(r.send("", stop)).starts_with("HTTP/1.1 403"));
        r.status("busy");
        assert!(read(r.send("geheim", stop)).starts_with("HTTP/1.1 200"));
        let News::Event { name, msg, .. } = r.news() else { panic!() };
        assert_eq!((name.as_str(), msg.what), ("Web sitesi", What::Done));
        assert!(r.next().is_none());
    }

    #[test]
    fn a_permission_is_answered_here() {
        let r = rig("allow");
        for allow in [true, false] {
            let c = r.send("geheim", ASK);
            let News::Event { id, .. } = r.news() else { panic!() };
            r.claude.answer(id, &claude::answer(allow));
            assert!(read(c).ends_with(&claude::answer(allow)));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(r.next().is_none(), "our own answer is no news");
        assert!(lock(&r.claude.running.as_ref().unwrap().0.waits).is_empty());
    }

    #[test]
    fn a_permission_answered_in_the_app_goes_away() {
        let r = rig("app");
        r.status("busy");
        let c = r.send("geheim", ASK);
        let News::Event { id, .. } = r.news() else { panic!() };
        r.status("waiting");
        std::thread::sleep(Duration::from_millis(200));
        assert!(r.next().is_none(), "still waits");
        r.status("busy");
        assert_eq!(r.news(), News::Settled(id));
        assert!(read(c).ends_with("\r\n\r\n"), "no decision");
    }

    #[test]
    fn a_permission_of_a_claude_that_is_gone_goes_away() {
        let r = rig("gone");
        let c = r.send("geheim", ASK);
        let News::Event { id, .. } = r.news() else { panic!() };
        drop(c);
        assert_eq!(r.news(), News::Settled(id));
    }

    #[test]
    fn switching_off_lets_claude_go_on() {
        let mut r = rig("off");
        let c = r.send("geheim", ASK);
        r.news();
        r.claude.close();
        assert!(read(c).ends_with("\r\n\r\n"));
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, r.port)).is_ok(), "the port is free again");
    }

    #[test]
    fn hooks_are_written_and_taken_out() {
        let r = rig("file");
        let f = r.dir.join("settings.json");
        let old = "{\n  \"model\": \"x\"\n}";
        std::fs::write(&f, old).unwrap();
        write_hooks(&r.dir, Some("k")).unwrap();
        assert_eq!(claude::key(&std::fs::read_to_string(&f).unwrap()).as_deref(), Some("k"));
        assert_eq!(std::fs::read_to_string(r.dir.join("settings.json.adacik-yedek")).unwrap(), old);
        write_hooks(&r.dir, None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), old);
        std::fs::write(&f, "{ broken").unwrap();
        assert!(write_hooks(&r.dir, Some("k")).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{ broken");
    }
}
