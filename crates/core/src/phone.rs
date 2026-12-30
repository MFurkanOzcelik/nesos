//! Phone link data (phone.js `Phone`): the `phone` key of the state file and the pure rules
//! around it. The server, the encryption and the files are in `adacik-phone`; this is what both
//! it and the UI need to agree on.
//!
//! Stored shape, as 1.3.0 writes it:
//! `{ pair, port, devices: { <id>: { v: 2, key, kind, name, ua, added, lastSeen, model? } },
//!    items: [{ id, at, dev, dir, type, text | name, size, path }], merge: { nu, old } | null }`.
//! `pair` is the one-time pairing secret the QR code carries; `key` a phone's own device key
//! (base64url, 32 bytes). Both are secrets: they never go into a log.

use serde_json::{Map, Value};
use crate::{say, sayf};

/// phone.js `addItem`: `.slice(0, 200)`.
pub const ITEMS_MAX: usize = 200;
/// `sendFiles`: at most this many files per send.
pub const SEND_MAX: usize = 200;
/// `sendText` / `/msg`: `.slice(0, 10000)`.
pub const TEXT_MAX: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    /// `v`: 2 for phones paired with encryption. Older entries keep theirs and get no key.
    pub v: Option<i64>,
    /// The device key (base64url); `None` for a legacy phone, which has to scan again.
    pub key: Option<String>,
    /// "iphone", "android" or "other".
    pub kind: String,
    pub name: String,
    pub ua: String,
    pub added: i64,
    pub last_seen: i64,
    /// The detected name, kept once the user renamed the phone ("reset" brings it back).
    pub model: Option<String>,
    pub legacy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Text(String),
    /// `path`: where the file is on this PC (never handed to a phone).
    File { name: String, size: u64, path: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub at: i64,
    pub dev: String,
    /// true: from the phone (`dir: 'in'`), false: to the phone (`'out'`).
    pub incoming: bool,
    pub kind: ItemKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The phone that just paired, and the earlier one it may be.
    pub nu: String,
    pub old: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Store {
    pub pair: String,
    pub port: u16,
    pub devices: Vec<Device>,
    pub items: Vec<Item>,
    pub merge: Option<Merge>,
}

impl Store {
    /// The `Phone` constructor: phones paired before encryption keep their entry (and history)
    /// but lose their key; items without a phone are dropped; a missing pairing secret is made.
    pub fn from_state(extra: &Map<String, Value>, new_secret: impl FnOnce() -> String) -> Store {
        let p = extra.get("phone").and_then(Value::as_object);
        let get = |k: &str| p.and_then(|p| p.get(k));
        let mut devices = Vec::new();
        if let Some(Value::Object(m)) = get("devices") {
            for (id, d) in m {
                let Some(d) = d.as_object() else { continue };
                let s = |k: &str| d.get(k).and_then(Value::as_str).map(str::to_string);
                let n = |k: &str| d.get(k).and_then(Value::as_f64).map(|x| x as i64).unwrap_or(0);
                let v = d.get("v").and_then(Value::as_i64);
                let encrypted = v == Some(2);
                devices.push(Device {
                    id: id.clone(),
                    v,
                    key: if encrypted { s("key").filter(|k| !k.is_empty()) } else { None },
                    kind: s("kind").unwrap_or_else(|| "other".into()),
                    name: s("name").unwrap_or_else(|| say!("Telefon", "Phone").into()),
                    ua: s("ua").unwrap_or_default(),
                    added: n("added"),
                    last_seen: n("lastSeen"),
                    model: s("model"),
                    legacy: !encrypted || d.get("legacy").and_then(Value::as_bool).unwrap_or(false),
                });
            }
        }
        let items = match get("items") {
            Some(Value::Array(a)) => a.iter().filter_map(item_from).collect(),
            _ => Vec::new(),
        };
        let merge = get("merge").and_then(Value::as_object).and_then(|m| {
            Some(Merge { nu: m.get("nu")?.as_str()?.to_string(), old: m.get("old")?.as_str()?.to_string() })
        });
        let pair = get("pair").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let port = get("port").and_then(Value::as_u64).filter(|&p| p <= u16::MAX as u64).unwrap_or(0) as u16;
        Store { pair: pair.unwrap_or_else(new_secret), port, devices, items, merge }
    }

    pub fn to_value(&self) -> Value {
        let mut devs = Map::new();
        for d in &self.devices {
            let mut o = Map::new();
            if let Some(v) = d.v {
                o.insert("v".into(), v.into());
            }
            o.insert("key".into(), d.key.clone().map_or(Value::Null, Value::from));
            o.insert("kind".into(), d.kind.as_str().into());
            o.insert("name".into(), d.name.as_str().into());
            o.insert("ua".into(), d.ua.as_str().into());
            o.insert("added".into(), d.added.into());
            o.insert("lastSeen".into(), d.last_seen.into());
            if let Some(m) = &d.model {
                o.insert("model".into(), m.as_str().into());
            }
            if d.legacy {
                o.insert("legacy".into(), true.into());
            }
            devs.insert(d.id.clone(), Value::Object(o));
        }
        let mut o = Map::new();
        o.insert("pair".into(), self.pair.as_str().into());
        o.insert("port".into(), self.port.into());
        o.insert("devices".into(), Value::Object(devs));
        o.insert("items".into(), Value::Array(self.items.iter().map(|i| item_value(i, true)).collect()));
        o.insert(
            "merge".into(),
            match &self.merge {
                Some(m) => {
                    let mut x = Map::new();
                    x.insert("nu".into(), m.nu.as_str().into());
                    x.insert("old".into(), m.old.as_str().into());
                    Value::Object(x)
                }
                None => Value::Null,
            },
        );
        Value::Object(o)
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub fn device_mut(&mut self, id: &str) -> Option<&mut Device> {
        self.devices.iter_mut().find(|d| d.id == id)
    }

    /// `addItem`: newest first, 200 kept.
    pub fn add_item(&mut self, it: Item) {
        self.items.insert(0, it);
        self.items.truncate(ITEMS_MAX);
    }

    /// `renameDevice`: control characters out, spaces collapsed, 40 characters; empty puts back
    /// the model name the phone paired with. Returns the name now in use.
    pub fn rename(&mut self, id: &str, name: &str) -> Option<String> {
        let d = self.device_mut(id)?;
        let clean: String = name.chars().filter(|c| (*c as u32) >= 0x20).collect();
        let clean: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
        if d.model.is_none() {
            d.model = Some(d.name.clone());
        }
        d.name = if clean.is_empty() { d.model.clone().unwrap_or_default() } else { clean };
        Some(d.name.clone())
    }

    /// `removeDevice` (data half): the phone, its items and a merge question about it go.
    pub fn remove_device(&mut self, id: &str) {
        self.devices.retain(|d| d.id != id);
        self.items.retain(|i| i.dev != id);
        if self.merge.as_ref().is_some_and(|m| m.nu == id || m.old == id) {
            self.merge = None;
        }
    }

    /// `resolveMerge(yes)`: yes moves the earlier phone's name, date and history to the new one
    /// and forgets the earlier entry. Returns the new phone's id when history moved.
    pub fn resolve_merge(&mut self, yes: bool) -> Option<String> {
        let m = self.merge.take()?;
        if !yes {
            return None;
        }
        let (old_name, old_added) = {
            let old = self.device(&m.old)?;
            (old.name.clone(), old.added)
        };
        let nu = self.device_mut(&m.nu)?;
        nu.name = old_name;
        nu.added = old_added;
        for i in &mut self.items {
            if i.dev == m.old {
                i.dev = m.nu.clone();
            }
        }
        self.devices.retain(|d| d.id != m.old);
        Some(m.nu)
    }

    /// `/pair`: an earlier phone that is not online now and looks the same (same user agent;
    /// for entries without one, same kind and model name), the most recently seen first.
    pub fn twin(&self, new_id: &str, ua: &str, kind: &str, name: &str, online: &[String]) -> Option<String> {
        self.devices
            .iter()
            .filter(|o| o.id != new_id && !online.contains(&o.id))
            .filter(|o| {
                if !o.ua.is_empty() {
                    o.ua == ua
                } else {
                    o.kind == kind && o.model.as_deref().unwrap_or(&o.name) == name
                }
            })
            .max_by_key(|o| o.last_seen)
            .map(|o| o.id.clone())
    }

    /// The phone a screenshot goes to: online first, then the most recently seen
    /// (main.js `shot:phone`).
    pub fn best_device(&self, online: &[String]) -> Option<&Device> {
        self.devices.iter().max_by_key(|d| (online.contains(&d.id), d.last_seen))
    }
}

fn item_from(v: &Value) -> Option<Item> {
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    // `.filter(i => i.dev)`: items of no phone are dropped
    let dev = s("dev").filter(|d| !d.is_empty())?;
    let kind = match o.get("type").and_then(Value::as_str) {
        Some("file") => ItemKind::File {
            name: s("name").unwrap_or_default(),
            size: o.get("size").and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as u64,
            path: s("path"),
        },
        _ => ItemKind::Text(s("text").unwrap_or_default()),
    };
    Some(Item {
        id: s("id").unwrap_or_default(),
        at: o.get("at").and_then(Value::as_f64).unwrap_or(0.0) as i64,
        dev,
        incoming: o.get("dir").and_then(Value::as_str) == Some("in"),
        kind,
    })
}

/// An item as stored (`full`), or as a phone sees it (`pub(it)`: no local path, no device id).
pub fn item_value(i: &Item, full: bool) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), i.id.as_str().into());
    o.insert("at".into(), i.at.into());
    if full {
        o.insert("dev".into(), i.dev.as_str().into());
    }
    o.insert("dir".into(), (if i.incoming { "in" } else { "out" }).into());
    match &i.kind {
        ItemKind::Text(t) => {
            o.insert("type".into(), "text".into());
            o.insert("text".into(), t.as_str().into());
        }
        ItemKind::File { name, size, path } => {
            o.insert("type".into(), "file".into());
            o.insert("name".into(), name.as_str().into());
            o.insert("size".into(), (*size).into());
            if full && let Some(p) = path {
                o.insert("path".into(), p.as_str().into());
            }
        }
    }
    Value::Object(o)
}

/// phone.js `deviceOf(ua)`: kind and a name from the browser's user agent.
pub fn device_of(ua: &str) -> (&'static str, String) {
    let low = ua.to_ascii_lowercase();
    if low.contains("iphone") {
        return ("iphone", "iPhone".into());
    }
    if low.contains("ipad") {
        return ("iphone", "iPad".into());
    }
    if low.contains("android") {
        return ("android", android_model(ua).unwrap_or_else(|| say!("Android telefon", "Android phone").into()));
    }
    ("other", say!("Telefon", "Phone").into())
}

/// `ua.match(/Android [\d.]+; ([^;)]+?)(?: Build|\))/)`, without the reduced user agent's "K".
fn android_model(ua: &str) -> Option<String> {
    let mut rest = ua;
    while let Some(i) = rest.find("Android ") {
        let after = &rest[i + 8..];
        let ver_len = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').count();
        rest = &after[ver_len..];
        if ver_len == 0 || !rest.starts_with("; ") {
            continue;
        }
        let tail = &rest[2..];
        // the lazy group runs up to the first " Build" or ")", and may not hold ';' or ')'
        let stop = tail.find([';', ')']).unwrap_or(tail.len());
        let seg = &tail[..stop];
        let cand = match seg.find(" Build") {
            Some(b) => &seg[..b],
            None if tail[stop..].starts_with(')') => seg,
            None => continue,
        };
        if cand.is_empty() {
            continue;
        }
        let m = cand.trim();
        return if m == "K" || m.is_empty() { None } else { Some(m.to_string()) };
    }
    None
}

/// phone.js `safeName`: a received file's name, safe to put in a folder: path separators,
/// reserved and control characters become `_`, leading dots go, 180 characters, "dosya" ("file" in English) when
/// nothing is left. Also refuses Windows' reserved device names (CON, NUL, COM1, ...), which
/// Node's `fs` would have opened as devices.
pub fn safe_name(n: &str) -> String {
    let mut s: String = n
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 0x20 { '_' } else { c })
        .collect();
    s = s.trim_start_matches('.').chars().take(180).collect();
    // Windows drops trailing dots and spaces itself, which could turn "a.txt." into another name.
    let trimmed = s.trim_end_matches(['.', ' ']).len();
    s.truncate(trimmed);
    if s.is_empty() {
        return say!("dosya", "file").into();
    }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    s
}

/// `uniquePath`'s naming: "a.txt", "a (1).txt", "a (2).txt", ...
pub fn numbered(name: &str, i: u32) -> String {
    if i == 0 {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(d) if d > 0 => format!("{} ({i}){}", &name[..d], &name[d..]),
        _ => format!("{name} ({i})"),
    }
}

/// The phone row the page shows (`state().devices`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub last_seen: i64,
    pub online: bool,
    pub legacy: bool,
}

/// `state().merge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeView {
    pub nu: String,
    pub old: String,
    pub old_name: String,
}

/// phone.js `state()`: what the page draws.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub running: bool,
    /// The pairing link (`http://ip:port/#p=<secret>`); empty while the server is down.
    pub url: String,
    pub ip: Option<String>,
    pub devices: Vec<DeviceView>,
    pub items: Vec<Item>,
    pub merge: Option<MergeView>,
}

impl Snapshot {
    pub fn paired(&self) -> bool {
        !self.devices.is_empty()
    }
}

/// The devices of `state()`: online first, then the most recently seen.
pub fn device_views(s: &Store, online: &[String]) -> Vec<DeviceView> {
    let mut v: Vec<DeviceView> = s
        .devices
        .iter()
        .map(|d| DeviceView {
            id: d.id.clone(),
            name: d.name.clone(),
            kind: d.kind.clone(),
            last_seen: d.last_seen,
            online: online.contains(&d.id),
            legacy: d.legacy,
        })
        .collect();
    v.sort_by(|a, b| b.online.cmp(&a.online).then(b.last_seen.cmp(&a.last_seen)));
    v
}

/// `state().merge`: only while both phones still exist.
pub fn merge_view(s: &Store) -> Option<MergeView> {
    let m = s.merge.as_ref()?;
    s.device(&m.nu)?;
    let old = s.device(&m.old)?;
    Some(MergeView { nu: m.nu.clone(), old: m.old.clone(), old_name: old.name.clone() })
}

/// What a send of files and folders did (`sendFiles`' `{ n, skipped }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sent {
    pub n: usize,
    pub skipped: usize,
}

/// app.js `phSent(r)`: the toast after files were picked or dropped; `None` = nothing to say.
pub fn sent_toast(r: Sent) -> Option<String> {
    if r.n == 0 && r.skipped == 0 {
        return None;
    }
    if r.n == 0 {
        return Some(say!("Gönderilecek dosya yok · alt klasörler gönderilmez", "Nothing to send · folders inside are not sent").into());
    }
    let head = if r.n == 1 { say!("Dosya", "File").to_string() } else { sayf!("{} dosya", "{} files", r.n) };
    let tail = if r.skipped > 0 { sayf!(" · {} öğe atlandı", " · {} skipped", r.skipped) } else { String::new() };
    Some(sayf!("{head} telefona hazır{tail}", "{head} ready for the phone{tail}"))
}

/// The worker -> UI news of the phone link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneEvent {
    /// Anything the page shows changed (`phone:state`); the UI asks for a fresh snapshot.
    Changed,
    /// `phone:incoming`: a message or a file arrived from `from`.
    Incoming { from: String, file: bool, text: String, name: String, size: u64 },
    /// `share:hit`: the shelf file shared by QR code finished downloading for the n-th time.
    ShareHit(u32),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store(v: Value) -> Store {
        let mut m = Map::new();
        m.insert("phone".into(), v);
        Store::from_state(&m, || "NEW".into())
    }

    #[test]
    fn constructor_keeps_paired_and_marks_legacy() {
        let s = store(json!({
            "pair": "P", "port": 51234, "token": "old",
            "devices": {
                "a1": {"v": 2, "key": "K", "kind": "android", "name": "Pixel 7", "ua": "UA", "added": 1, "lastSeen": 5},
                "b2": {"kind": "iphone", "name": "iPhone", "added": 2, "lastSeen": 3}
            },
            "items": [{"id": "x", "at": 9, "dev": "a1", "dir": "in", "type": "text", "text": "hi"}, {"id": "y", "at": 1, "type": "text", "text": "orphan"}],
            "merge": null
        }));
        assert_eq!(s.pair, "P");
        assert_eq!(s.port, 51234);
        assert_eq!(s.devices.len(), 2);
        assert_eq!(s.devices[0].key.as_deref(), Some("K"));
        assert!(!s.devices[0].legacy);
        assert!(s.devices[1].legacy && s.devices[1].key.is_none());
        assert_eq!(s.items.len(), 1);
        let v = s.to_value();
        assert!(v.get("token").is_none());
        assert_eq!(v["devices"]["b2"]["legacy"], json!(true));
        assert_eq!(v["devices"]["b2"]["key"], Value::Null);
        assert_eq!(v["items"][0]["dir"], json!("in"));
        // a round trip keeps everything
        assert_eq!(store(v.clone()), s);
    }

    #[test]
    fn missing_key_makes_a_secret() {
        let s = store(Value::Null);
        assert_eq!(s.pair, "NEW");
        assert!(s.devices.is_empty());
    }

    #[test]
    fn public_items_hide_path_and_device() {
        let i = Item {
            id: "abc".into(),
            at: 7,
            dev: "d".into(),
            incoming: false,
            kind: ItemKind::File { name: "a.png".into(), size: 3, path: Some("C:\\x\\a.png".into()) },
        };
        assert_eq!(item_value(&i, false), json!({"id": "abc", "at": 7, "dir": "out", "type": "file", "name": "a.png", "size": 3}));
        assert_eq!(item_value(&i, true)["path"], json!("C:\\x\\a.png"));
    }

    #[test]
    fn device_names() {
        assert_eq!(device_of("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)"), ("iphone", "iPhone".into()));
        assert_eq!(device_of("Mozilla/5.0 (iPad; CPU OS 17_0)").1, "iPad");
        assert_eq!(
            device_of("Mozilla/5.0 (Linux; Android 13; SM-S911B Build/TP1A) AppleWebKit"),
            ("android", "SM-S911B".into())
        );
        assert_eq!(device_of("Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit").1, "Pixel 8");
        // Chrome's reduced user agent
        assert_eq!(device_of("Mozilla/5.0 (Linux; Android 10; K) AppleWebKit").1, "Android telefon");
        assert_eq!(device_of("Mozilla/5.0 (Windows NT 10.0)"), ("other", "Telefon".into()));
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("../../evil.exe"), "_.._evil.exe");
        assert_eq!(safe_name("..\\..\\x"), "_.._x");
        assert_eq!(safe_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(safe_name("..."), "dosya");
        assert_eq!(safe_name(""), "dosya");
        assert_eq!(safe_name("CON.txt"), "_CON.txt");
        assert_eq!(safe_name("com1"), "_com1");
        assert_eq!(safe_name("console.txt"), "console.txt");
        assert_eq!(safe_name("a.txt. "), "a.txt");
        assert_eq!(safe_name(&"x".repeat(300)).len(), 180);
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered("noext", 1), "noext (1)");
        assert_eq!(numbered(".hidden", 1), ".hidden (1)");
    }

    #[test]
    fn rename_and_reset() {
        let mut s = store(json!({"devices": {"a": {"v": 2, "key": "K", "kind": "android", "name": "Pixel", "ua": "", "added": 1, "lastSeen": 1}}}));
        assert_eq!(s.rename("a", "  Annemin\u{1}   telefonu ").as_deref(), Some("Annemin telefonu"));
        assert_eq!(s.devices[0].model.as_deref(), Some("Pixel"));
        assert_eq!(s.rename("a", "").as_deref(), Some("Pixel"));
        assert_eq!(s.rename("zz", "x"), None);
    }

    #[test]
    fn twin_and_merge() {
        let mut s = store(json!({"devices": {
            "old": {"v": 2, "key": "K", "kind": "android", "name": "Ev", "model": "Pixel", "ua": "UA1", "added": 1, "lastSeen": 10},
            "nu": {"v": 2, "key": "K2", "kind": "android", "name": "Pixel", "ua": "UA1", "added": 50, "lastSeen": 50}
        }, "items": [{"id": "i", "at": 1, "dev": "old", "dir": "in", "type": "text", "text": "t"}]}));
        assert_eq!(s.twin("nu", "UA1", "android", "Pixel", &[]).as_deref(), Some("old"));
        assert_eq!(s.twin("nu", "UA1", "android", "Pixel", &["old".into()]), None);
        assert_eq!(s.twin("nu", "UA2", "android", "Pixel", &[]), None);
        s.merge = Some(Merge { nu: "nu".into(), old: "old".into() });
        assert_eq!(merge_view(&s).unwrap().old_name, "Ev");
        assert_eq!(s.resolve_merge(true).as_deref(), Some("nu"));
        assert_eq!(s.devices.len(), 1);
        assert_eq!(s.devices[0].name, "Ev");
        assert_eq!(s.devices[0].added, 1);
        assert_eq!(s.items[0].dev, "nu");
        assert!(s.merge.is_none());
    }

    #[test]
    fn views_sort_online_first() {
        let s = store(json!({"devices": {
            "a": {"v": 2, "key": "K", "kind": "x", "name": "A", "ua": "", "added": 1, "lastSeen": 99},
            "b": {"v": 2, "key": "K", "kind": "x", "name": "B", "ua": "", "added": 1, "lastSeen": 1}
        }}));
        let v = device_views(&s, &["b".into()]);
        assert_eq!(v[0].id, "b");
        assert!(v[0].online);
        assert_eq!(s.best_device(&[]).unwrap().id, "a");
        assert_eq!(s.best_device(&["b".into()]).unwrap().id, "b");
    }

    #[test]
    fn sent_toasts() {
        assert_eq!(sent_toast(Sent { n: 0, skipped: 0 }), None);
        assert_eq!(sent_toast(Sent { n: 1, skipped: 0 }).unwrap(), "Dosya telefona hazır");
        assert_eq!(sent_toast(Sent { n: 5, skipped: 1 }).unwrap(), "5 dosya telefona hazır · 1 öğe atlandı");
        assert_eq!(sent_toast(Sent { n: 0, skipped: 2 }).unwrap(), "Gönderilecek dosya yok · alt klasörler gönderilmez");
    }
}
