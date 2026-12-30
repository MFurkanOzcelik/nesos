//! Quick launch shortcuts (app.js `vLaunch`, `QL_DEFAULT`, `qlName`): the `launch` key of the
//! state file, `null` until the user changes the defaults.

use crate::say;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// A path, `%known folder%`, URL, `ms-settings:` link or a program name (`wt.exe`).
    pub target: String,
    /// A built-in glyph instead of the file's icon ("down" for Downloads).
    pub glyph: Option<String>,
    /// Where to take the icon from when the target has none of its own.
    pub icon: Option<String>,
}

fn item(name: &str, target: &str, glyph: Option<&str>, icon: Option<&str>) -> Item {
    Item { name: name.into(), target: target.into(), glyph: glyph.map(Into::into), icon: icon.map(Into::into) }
}

/// `QL_DEFAULT`.
pub fn defaults() -> Vec<Item> {
    vec![
        item(say!("Dosya Gezgini", "File Explorer"), "C:\\Windows\\explorer.exe", None, None),
        item(say!("İndirilenler", "Downloads"), "%downloads%", Some("down"), None),
        item(say!("Ayarlar", "Settings"), "ms-settings:", None, Some("C:\\Windows\\ImmersiveControlPanel\\SystemSettings.exe")),
        item(say!("Görev Yöneticisi", "Task Manager"), "C:\\Windows\\System32\\Taskmgr.exe", None, None),
        item("Terminal", "wt.exe", None, Some("C:\\Windows\\System32\\cmd.exe")),
        item(say!("Not Defteri", "Notepad"), "C:\\Windows\\System32\\notepad.exe", None, None),
    ]
}

/// Gives the default shortcuts their name in the interface language, whichever one they were
/// stored in (1.2 and older stored them in English, vLaunch `TRN`). A name the user gave stays.
pub fn localize(list: &mut [Item]) {
    let defs = defaults();
    for it in list {
        let name = match it.name.as_str() {
            "Explorer" | "File Explorer" | "Dosya Gezgini" => say!("Dosya Gezgini", "File Explorer"),
            "Downloads" | "İndirilenler" => say!("İndirilenler", "Downloads"),
            "Settings" | "Ayarlar" => say!("Ayarlar", "Settings"),
            "Task Manager" | "Görev Yöneticisi" => say!("Görev Yöneticisi", "Task Manager"),
            "Notepad" | "Not Defteri" => say!("Not Defteri", "Notepad"),
            _ => continue,
        };
        if defs.iter().any(|d| d.target == it.target) {
            it.name = name.into();
        }
    }
}

/// The stored list; `None` while it is `null` (or not a list), when the page shows the defaults.
pub fn from_state(extra: &Map<String, Value>) -> Option<Vec<Item>> {
    let Some(Value::Array(a)) = extra.get("launch") else { return None };
    let mut list: Vec<Item> = a
        .iter()
        .filter_map(|v| {
            let o = v.as_object()?;
            let s = |k| o.get(k).and_then(Value::as_str).map(str::to_string);
            let target = s("target")?;
            let name = s("name").unwrap_or_else(|| name_for(&target));
            Some(Item { name, target, glyph: s("glyph"), icon: s("icon") })
        })
        .collect();
    localize(&mut list);
    Some(list)
}

pub fn to_value(list: &[Item]) -> Value {
    Value::Array(
        list.iter()
            .map(|i| {
                let mut o = Map::new();
                o.insert("name".into(), i.name.as_str().into());
                o.insert("target".into(), i.target.as_str().into());
                if let Some(g) = &i.glyph {
                    o.insert("glyph".into(), g.as_str().into());
                }
                if let Some(c) = &i.icon {
                    o.insert("icon".into(), c.as_str().into());
                }
                Value::Object(o)
            })
            .collect(),
    )
}

/// `shell:AppsFolder\<AppUserModelId>` (a Start menu app, e.g. an MSIX package): the id.
pub fn apps_folder_id(t: &str) -> Option<&str> {
    const PRE: &str = "shell:appsfolder\\";
    let id = t.get(PRE.len()..).filter(|_| t[..PRE.len()].eq_ignore_ascii_case(PRE))?;
    (!id.is_empty()).then_some(id)
}

/// True when `name` is what the island picked by itself for `target` (not one the user typed):
/// [`name_for`], or the whole AppUserModelId that older builds showed for a Start menu app.
/// Only such names are replaced by the app's display name once Windows reports it.
pub fn is_auto_name(name: &str, target: &str) -> bool {
    name == name_for(target) || apps_folder_id(target) == Some(name)
}

/// Longest name kept from a rename (the tile shows about 14 characters anyway).
pub const NAME_MAX: usize = 60;

/// A renamed shortcut's name: trimmed and capped; empty brings back the automatic name.
pub fn renamed(input: &str, target: &str) -> String {
    let t = input.trim();
    if t.is_empty() {
        return name_for(target);
    }
    t.chars().take(NAME_MAX).collect::<String>().trim_end().to_string()
}

/// `scheme://host[:port]` of a web link, lower case and without the default port: the key its
/// favicon is cached under (`launchIcons` in the state file). `None` for anything else.
pub fn origin(t: &str) -> Option<String> {
    if !is_web(t) {
        return None;
    }
    let (scheme, rest) = t.split_once("://")?;
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if auth.is_empty() || auth.contains('@') {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let auth = auth.to_lowercase();
    let auth = match (scheme.as_str(), auth.rsplit_once(':')) {
        ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_string(),
        _ => auth,
    };
    Some(format!("{scheme}://{auth}"))
}

pub fn is_web(target: &str) -> bool {
    let t = target.as_bytes();
    let pre = |p: &[u8]| t.len() >= p.len() && t[..p.len()].eq_ignore_ascii_case(p);
    pre(b"http:") || pre(b"https:")
}

/// `qlName`: host name for web links, "Ayarlar" for settings links, else the file name without
/// a program / shortcut extension.
pub fn name_for(t: &str) -> String {
    if is_web(t) {
        let rest = t.split_once("//").map_or(t, |(_, r)| r);
        let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        let host = host.split(':').next().unwrap_or(host).to_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        return if host.is_empty() { t.to_string() } else { host.to_string() };
    }
    if t.len() >= 12 && t[..12].eq_ignore_ascii_case("ms-settings:") {
        return say!("Ayarlar", "Settings").into();
    }
    // A Start menu app until Windows reports its display name: the app part of the id
    // (`Claude_pzs8sxrjxfjjc!Claude` -> `Claude`).
    if let Some(id) = apps_folder_id(t) {
        let app = id.rsplit('!').next().unwrap_or(id);
        return if app.is_empty() { id.to_string() } else { app.to_string() };
    }
    let trimmed = t.trim_end_matches(['\\', '/']);
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    let lower = base.to_ascii_lowercase();
    let stem = [".exe", ".lnk", ".url", ".bat", ".cmd"]
        .iter()
        .find(|e| lower.ends_with(*e))
        .map_or(base, |e| &base[..base.len() - e.len()]);
    if stem.is_empty() { t.to_string() } else { stem.to_string() }
}

/// vLaunch `add`: trims, drops surrounding quotes, `www.` becomes https. `None` for nothing.
pub fn normalize(t: &str) -> Option<String> {
    let mut t = t.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t = &t[1..t.len() - 1];
    }
    if t.is_empty() {
        return None;
    }
    if t.len() >= 4 && t[..4].eq_ignore_ascii_case("www.") {
        return Some(format!("https://{t}"));
    }
    Some(t.to_string())
}

/// Rows the page shows (1 to 3, six shortcuts a row) and the panel height for them
/// (`fit()`: rows * 92 + 84 plus Electron's 66 px header; compact layout: 76 px tiles every
/// 84 px, a 54 px header; three rows fit the 360 px limit, more shortcuts scroll above the field).
/// Below the tiles: a 12 px gap, the 34 px field and the page's 6 px bottom margin (Electron's
/// drop hint line is not shown: this page takes no dropped files).
pub fn page_height(n: usize) -> f64 {
    let rows = n.div_ceil(6).clamp(1, 3);
    (54.0 + rows as f64 * 84.0 + BELOW).min(360.0)
}
const BELOW: f64 = 46.0;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names() {
        assert_eq!(name_for("https://www.Example.com/a?b"), "example.com");
        assert_eq!(name_for("ms-settings:display"), "Ayarlar");
        assert_eq!(name_for("C:\\Tools\\App.EXE"), "App");
        assert_eq!(name_for("D:\\Projeler\\"), "Projeler");
        assert_eq!(name_for("wt.exe"), "wt");
        assert_eq!(normalize("  \"C:\\a b\\c.exe\" "), Some("C:\\a b\\c.exe".into()));
        assert_eq!(normalize("www.site.org"), Some("https://www.site.org".into()));
        assert_eq!(normalize("  "), None);
        assert_eq!(page_height(0), 54.0 + 84.0 + 46.0);
        assert_eq!(page_height(7), 54.0 + 2.0 * 84.0 + 46.0);
        assert_eq!(page_height(13), 54.0 + 3.0 * 84.0 + 46.0);
        assert!(page_height(30) <= 360.0);
    }

    #[test]
    fn start_menu_apps_and_renames() {
        let t = "shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude";
        assert_eq!(apps_folder_id(t), Some("Claude_pzs8sxrjxfjjc!Claude"));
        assert_eq!(apps_folder_id("SHELL:APPSFOLDER\\x"), Some("x"));
        assert_eq!(apps_folder_id("shell:AppsFolder\\"), None);
        assert_eq!(apps_folder_id("C:\\a.exe"), None);
        assert_eq!(apps_folder_id("sh"), None);
        assert_eq!(name_for(t), "Claude");
        assert_eq!(name_for("shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), "App");
        assert!(is_auto_name("Claude", t));
        assert!(is_auto_name("Claude_pzs8sxrjxfjjc!Claude", t)); // what older builds stored
        assert!(!is_auto_name("Claude AI", t));
        assert!(is_auto_name("notepad", "C:\\Windows\\notepad.exe"));
        assert_eq!(renamed("  Not  ", "C:\\a.exe"), "Not");
        assert_eq!(renamed("   ", "C:\\a.exe"), "a");
        assert_eq!(renamed(&"ş".repeat(80), "x").chars().count(), NAME_MAX);
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://www.Example.com/a?b").as_deref(), Some("https://www.example.com"));
        assert_eq!(origin("HTTP://h.io:80/").as_deref(), Some("http://h.io"));
        assert_eq!(origin("https://h.io:8443#x").as_deref(), Some("https://h.io:8443"));
        assert_eq!(origin("https://u@h.io/"), None);
        assert_eq!(origin("C:\\x"), None);
    }

    #[test]
    fn stored_list() {
        let Value::Object(m) = json!({"launch": [
            {"name": "Explorer", "target": "C:\\Windows\\explorer.exe"},
            {"name": "Downloads", "target": "%downloads%", "glyph": "down"},
            {"name": "Explorer", "target": "D:\\x.exe"},
            {"name": "no target"}
        ]}) else {
            unreachable!()
        };
        let l = from_state(&m).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].name, "Dosya Gezgini");
        assert_eq!(l[1].glyph.as_deref(), Some("down"));
        assert_eq!(l[2].name, "Explorer"); // not one of the defaults
        assert_eq!(to_value(&l)[1], json!({"name": "İndirilenler", "target": "%downloads%", "glyph": "down"}));
        assert!(from_state(&Map::new()).is_none());
    }
}
