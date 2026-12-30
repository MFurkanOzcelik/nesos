//! The one thread that writes the state file.
//!
//! Saves are debounced like Electron's `saveStore()` (300 ms after the last change), and a pending
//! save is written before the thread stops, like its `will-quit` handler. The thread blocks on its
//! channel (with a deadline only while a save is pending), so it costs nothing while idle.
//!
//! Only `settings` is kept in memory. At write time the file is read again and everything else in
//! it (notes, clips, caches, phone pairing, ...) is carried over untouched; keeping that whole tree
//! resident all the time would cost far more RAM than the occasional re-read.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::event::{Command, Event, EventSender, Patch};
use crate::settings::{self, Settings};

/// Electron: `saveStore()` -> `setTimeout(writeStore, 300)`.
pub const SAVE_DELAY: Duration = Duration::from_millis(300);

/// Handle to the saver thread.
pub struct Saver {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    /// Starts the saver. `path: None` means saving is disabled (no `%APPDATA%`, or the existing
    /// file could not be read and must not be overwritten); commands are then accepted and dropped.
    pub fn spawn(path: Option<PathBuf>, events: EventSender) -> Saver {
        Saver::spawn_with_delay(path, events, SAVE_DELAY)
    }

    fn spawn_with_delay(path: Option<PathBuf>, events: EventSender, delay: Duration) -> Saver {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("adacik-saver".into())
            // Tiny stack: the thread only parses/serialises the state file.
            .stack_size(256 * 1024)
            .spawn(move || run(rx, path, events, delay))
            .expect("spawning the saver thread");
        Saver { tx, thread: Some(thread) }
    }

    /// Sender for the UI thread.
    pub fn sender(&self) -> Sender<Command> {
        self.tx.clone()
    }

    /// Writes a pending save now and waits for the thread to finish.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Everything waiting for the next write.
#[derive(Default)]
struct Pending {
    settings: Option<Box<Settings>>,
    /// In arrival order; a later `Set` of the same key replaces an earlier one.
    patches: Vec<Patch>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.settings.is_none() && self.patches.is_empty()
    }

    fn add(&mut self, mut p: Patch) {
        match &mut p {
            Patch::Set { key, .. } => self.patches.retain(|q| !matches!(q, Patch::Set { key: k, .. } if k == key)),
            Patch::SetCarry { key, value, by, carry } => {
                // An earlier pending list may hold a field the new one leaves out (a thumbnail
                // that was never written yet): carry it over before it is replaced.
                for q in &self.patches {
                    if let Patch::SetCarry { key: k, value: old, .. } = q
                        && k == key
                    {
                        carry_over(value, old, by, carry);
                    }
                }
                let key = key.clone();
                self.patches.retain(|q| !matches!(q, Patch::SetCarry { key: k, .. } if *k == key));
            }
            Patch::MapInsert { map, key, .. } => self.patches.retain(
                |q| !matches!(q, Patch::MapInsert { map: m, key: k, .. } if m == map && k == key),
            ),
        }
        self.patches.push(p);
    }
}

fn run(rx: Receiver<Command>, path: Option<PathBuf>, events: EventSender, delay: Duration) {
    let mut pending = Pending::default();
    let mut deadline: Option<Instant> = None;
    loop {
        let msg = match deadline {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(d) => rx.recv_timeout(d.saturating_duration_since(Instant::now())),
        };
        match msg {
            Ok(Command::SaveSettings(s)) => {
                // Like clearTimeout + setTimeout: every change restarts the quiet period.
                pending.settings = Some(s);
                deadline = Some(Instant::now() + delay);
            }
            Ok(Command::Patch(p)) => {
                pending.add(p);
                deadline = Some(Instant::now() + delay);
            }
            Err(RecvTimeoutError::Timeout) => {
                deadline = None;
                if !pending.is_empty() {
                    write(path.as_ref(), std::mem::take(&mut pending), &events);
                }
            }
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                if !pending.is_empty() {
                    write(path.as_ref(), std::mem::take(&mut pending), &events);
                }
                return;
            }
        }
    }
}

/// Items of `new` lacking `carry` take it from the item of `old` with the same `by` value.
fn carry_over(new: &mut Value, old: &Value, by: &str, carry: &str) {
    let (Value::Array(new), Value::Array(old)) = (new, old) else { return };
    for item in new.iter_mut() {
        let Value::Object(o) = item else { continue };
        if o.contains_key(carry) {
            continue;
        }
        let Some(k) = o.get(by).filter(|k| !k.is_null()).cloned() else { continue };
        let found = old.iter().find_map(|x| {
            let x = x.as_object()?;
            (x.get(by) == Some(&k)).then(|| x.get(carry).cloned()).flatten()
        });
        if let Some(v) = found {
            o.insert(carry.to_string(), v);
        }
    }
}

fn apply(state: &mut settings::State, p: Patch) {
    match p {
        Patch::Set { key, value } => {
            state.extra.insert(key, value);
        }
        Patch::SetCarry { key, mut value, by, carry } => {
            if let Some(old) = state.extra.get(&key) {
                carry_over(&mut value, old, by, carry);
            }
            state.extra.insert(key, value);
        }
        Patch::MapInsert { map, key, value } => {
            let slot = state.extra.entry(map).or_insert_with(|| Value::Object(Default::default()));
            if !slot.is_object() {
                *slot = Value::Object(Default::default());
            }
            if let Value::Object(m) = slot {
                m.insert(key, value);
            }
        }
    }
}

fn write(path: Option<&PathBuf>, p: Pending, events: &EventSender) {
    let Some(path) = path else {
        events.send(Event::SaveFailed("saving is disabled for this session".into()));
        return;
    };
    // Re-read so every key we do not hold in memory survives. If the file became unreadable
    // meanwhile, writing would replace it with settings only, so give up instead.
    let mut state = match settings::load(path) {
        Ok(st) => st,
        Err(e) => {
            events.send(Event::SaveFailed(e.to_string()));
            return;
        }
    };
    if let Some(s) = p.settings {
        state.settings = *s;
    }
    for patch in p.patches {
        apply(&mut state, patch);
    }
    if let Err(e) = settings::save(path, &state) {
        events.send(Event::SaveFailed(e.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "adacik-store-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("state.json")
    }

    fn with_theme(t: &str) -> Box<Settings> {
        Box::new(Settings { theme: t.into(), ..Settings::default() })
    }

    #[test]
    fn debounces_and_keeps_other_keys() {
        let path = scratch();
        fs::write(&path, json!({"settings": {"theme": "auto"}, "notes": [{"id": 1}]}).to_string())
            .unwrap();
        let (tx, _rx) = event::channel();
        let saver = Saver::spawn_with_delay(Some(path.clone()), tx, Duration::from_millis(150));
        let s = saver.sender();
        s.send(Command::SaveSettings(with_theme("dark"))).unwrap();
        s.send(Command::SaveSettings(with_theme("light"))).unwrap();
        // Still inside the quiet period: nothing written yet.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(settings::load(&path).unwrap().settings.theme, "auto");
        std::thread::sleep(Duration::from_millis(300));
        let st = settings::load(&path).unwrap();
        assert_eq!(st.settings.theme, "light"); // only the last change counts
        assert_eq!(st.extra.get("notes"), Some(&json!([{"id": 1}])));
        saver.shutdown();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn shutdown_flushes_pending_save() {
        let path = scratch();
        let (tx, _rx) = event::channel();
        let saver = Saver::spawn_with_delay(Some(path.clone()), tx, Duration::from_secs(60));
        saver.sender().send(Command::SaveSettings(with_theme("dark"))).unwrap();
        saver.shutdown();
        assert_eq!(settings::load(&path).unwrap().settings.theme, "dark");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_file_is_never_overwritten() {
        let path = scratch();
        fs::write(&path, "{ broken").unwrap();
        let (tx, rx) = event::channel();
        let saver = Saver::spawn_with_delay(Some(path.clone()), tx, Duration::from_millis(10));
        saver.sender().send(Command::SaveSettings(with_theme("dark"))).unwrap();
        saver.shutdown();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ broken");
        let mut failed = 0;
        rx.drain(|e| failed += matches!(e, Event::SaveFailed(_)) as u32);
        assert_eq!(failed, 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn patches_merge_into_the_file() {
        let path = scratch();
        fs::write(
            &path,
            json!({"settings": {"theme": "dark"}, "notifIcons": {"Mail": "AAA"}, "notes": [1]}).to_string(),
        )
        .unwrap();
        let (tx, _rx) = event::channel();
        let saver = Saver::spawn_with_delay(Some(path.clone()), tx, Duration::from_secs(60));
        let s = saver.sender();
        let set = |k: &str, v| Command::Patch(Patch::Set { key: k.into(), value: v });
        s.send(set("notifSeen", json!(1))).unwrap();
        s.send(set("notifSeen", json!(2))).unwrap();
        let ins = |m: &str, k: &str, v: &str| {
            Command::Patch(Patch::MapInsert { map: m.into(), key: k.into(), value: json!(v) })
        };
        s.send(ins("notifIcons", "Teams", "BBB")).unwrap();
        s.send(ins("appIcons", "x!y", "CCC")).unwrap();
        saver.shutdown();
        let st = settings::load(&path).unwrap();
        assert_eq!(st.settings.theme, "dark"); // no settings change: kept from the file
        assert_eq!(st.extra["notifSeen"], json!(2));
        assert_eq!(st.extra["notifIcons"], json!({"Mail": "AAA", "Teams": "BBB"}));
        assert_eq!(st.extra["appIcons"], json!({"x!y": "CCC"}));
        assert_eq!(st.extra["notes"], json!([1]));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn disabled_saver_writes_nothing() {
        let path = scratch();
        let (tx, _rx) = event::channel();
        let saver = Saver::spawn_with_delay(None, tx, Duration::from_millis(10));
        saver.sender().send(Command::SaveSettings(with_theme("dark"))).unwrap();
        saver.shutdown();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn set_carry_keeps_stored_and_pending_fields() {
        let path = scratch();
        fs::write(&path, json!({"clips": [{"hash": "a", "thumb": "TA"}, {"hash": "b", "thumb": "TB"}]}).to_string())
            .unwrap();
        let (tx, _rx) = event::channel();
        let saver = Saver::spawn_with_delay(Some(path.clone()), tx, Duration::from_millis(100));
        let s = saver.sender();
        let carry = |v| Command::Patch(Patch::SetCarry { key: "clips".into(), value: v, by: "hash", carry: "thumb" });
        // A new image with its thumbnail, then (before the write) the list without it.
        s.send(carry(json!([{"hash": "c", "thumb": "TC"}, {"hash": "a"}, {"hash": "b"}]))).unwrap();
        s.send(carry(json!([{"text": "x"}, {"hash": "c"}, {"hash": "a"}]))).unwrap();
        saver.shutdown();
        let st = settings::load(&path).unwrap();
        assert_eq!(st.extra["clips"], json!([{"text": "x"}, {"hash": "c", "thumb": "TC"}, {"hash": "a", "thumb": "TA"}]));
    }
}
