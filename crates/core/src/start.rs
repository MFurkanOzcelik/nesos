//! Start page (app.js `vStart`): the Start menu's programs, the ones opened most from the page on
//! top, and a search over all of them. Pure: which programs are listed, in what order, and where
//! each one sits on the page; Windows and the drawing are elsewhere.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::clips::lower_tr;
use crate::say;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// Its id in Windows' Apps folder (`shell:AppsFolder\<id>` opens it).
    pub id: String,
}

/// How often a program was opened from the page, and when last (ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    pub n: u32,
    pub at: i64,
}

/// The state file's key: `{ "<id>": { "n": 3, "at": 1700000000000 } }`.
pub const USED_KEY: &str = "startUsed";
/// Programs in "Sık açılanlar": one row.
pub const TOP: usize = 6;

pub fn used_from_state(extra: &Map<String, Value>) -> HashMap<String, Used> {
    let Some(Value::Object(m)) = extra.get(USED_KEY) else { return HashMap::new() };
    m.iter()
        .filter_map(|(id, v)| {
            let n = v.get("n")?.as_u64()?.min(u32::MAX as u64) as u32;
            Some((id.clone(), Used { n, at: v.get("at").and_then(Value::as_i64).unwrap_or(0) }))
        })
        .collect()
}

pub fn used_value(u: Used) -> Value {
    json!({ "n": u.n, "at": u.at })
}

/// Lower case without the Turkish marks, so "arac" finds "Araçlar" and "dism" finds "DISM".
pub fn fold(s: &str) -> String {
    lower_tr(s)
        .chars()
        .map(|c| match c {
            'ı' | 'î' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ü' | 'û' => 'u',
            'ö' => 'o',
            'ç' => 'c',
            'â' => 'a',
            c => c,
        })
        .collect()
}

/// Turkish dictionary order: ç after c, ı before i; digits and signs first.
fn order(name: &str) -> Vec<(u32, bool)> {
    lower_tr(name)
        .chars()
        .map(|c| match c {
            'ç' => ('c' as u32, true),
            'ğ' => ('g' as u32, true),
            'ı' => ('h' as u32, true),
            'ö' => ('o' as u32, true),
            'ş' => ('s' as u32, true),
            'ü' => ('u' as u32, true),
            c => (c as u32, false),
        })
        .collect()
}

/// Entries that are not programs: uninstallers, manuals and links that installers leave in the
/// Start menu (main.js skipped them by name too). A packaged app (`family!app`) is always one.
fn is_noise(a: &App) -> bool {
    if a.id.contains('!') {
        return false;
    }
    let id = a.id.to_ascii_lowercase();
    let web = ["http://", "https://"].iter().any(|p| id.starts_with(p));
    let doc = [".chm", ".txt", ".htm", ".html", ".url", ".pdf", ".rtf", ".md"].iter().any(|e| id.ends_with(e));
    let n = fold(&a.name);
    let named = ["readme", "read me", "documentation", "release notes"].iter().any(|w| n.contains(w))
        || n.split_whitespace().any(|w| w == "uninstall" || w == "kaldir")
        || [" help", " faq", " website", " web site", " manual"].iter().any(|w| n.ends_with(w));
    web || doc || named
}

/// The page's list: programs only, each name once, in dictionary order.
pub fn tidy(mut apps: Vec<App>) -> Vec<App> {
    apps.retain(|a| !a.name.trim().is_empty() && !is_noise(a));
    apps.sort_by_cached_key(|a| order(&a.name));
    apps.dedup_by(|b, a| lower_tr(&a.name) == lower_tr(&b.name));
    apps
}

/// Programs whose name has `q`: those that start with it, then those with a word that does, then
/// the rest; each group in list order. Everything for an empty query.
pub fn find(apps: &[App], q: &str) -> Vec<usize> {
    let q = fold(q.trim());
    if q.is_empty() {
        return (0..apps.len()).collect();
    }
    let mut v = ranked(apps, &q);
    v.sort();
    v.into_iter().map(|(_, i)| i).collect()
}

/// The programs `q` most likely means, best first: as [`find`], but of those that match equally
/// well the most opened one leads.
pub fn best(apps: &[App], used: &HashMap<String, Used>, q: &str, max: usize) -> Vec<usize> {
    let q = fold(q.trim());
    if q.is_empty() {
        return Vec::new();
    }
    let mut v = ranked(apps, &q);
    v.sort_by_key(|&(rank, i)| (rank, std::cmp::Reverse(used.get(&apps[i].id).map_or(0, |u| u.n)), i));
    v.into_iter().take(max).map(|(_, i)| i).collect()
}

/// The programs whose name has `q` (folded), and how well it fits: 0 best.
fn ranked(apps: &[App], q: &str) -> Vec<(u8, usize)> {
    apps.iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let n = fold(&a.name);
            let word = |at: usize| !n[..at].chars().next_back().is_some_and(char::is_alphanumeric);
            let rank = match n.find(q)? {
                0 => 0,
                _ if n.match_indices(q).any(|(at, _)| word(at)) => 1,
                _ => 2,
            };
            Some((rank, i))
        })
        .collect()
}

/// The most opened programs still installed, most first (the later one on a tie).
pub fn top(apps: &[App], used: &HashMap<String, Used>) -> Vec<usize> {
    let mut v: Vec<(Used, usize)> = apps.iter().enumerate().filter_map(|(i, a)| Some((*used.get(&a.id)?, i))).collect();
    v.sort_by_key(|(u, i)| (std::cmp::Reverse((u.n, u.at)), *i));
    v.into_iter().take(TOP).map(|(_, i)| i).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Label(&'static str),
    /// A tile of "Sık açılanlar": the app's index.
    Tile(usize),
    /// A row of the list.
    Row(usize),
}

/// One thing on the page: its column (of [`TOP`] for tiles, of 2 for rows) and top edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub kind: Kind,
    pub col: usize,
    pub y: i32,
    pub h: i32,
}

impl Cell {
    pub fn app(&self) -> Option<usize> {
        match self.kind {
            Kind::Label(_) => None,
            Kind::Tile(i) | Kind::Row(i) => Some(i),
        }
    }
}

const LABEL_H: i32 = 24;
const TILE_H: i32 = 72;
const ROW_H: i32 = 38;
const GAP: i32 = 8;

/// What the page shows for `q`, top to bottom, and how tall that is. A search shows only its
/// results, without the headings.
pub fn layout(apps: &[App], used: &HashMap<String, Used>, q: &str) -> (Vec<Cell>, i32) {
    let mut cells = Vec::new();
    let mut y = 0;
    let top = if q.trim().is_empty() { top(apps, used) } else { Vec::new() };
    if !top.is_empty() {
        cells.push(Cell { kind: Kind::Label(say!("Sık açılanlar", "Often opened")), col: 0, y, h: LABEL_H });
        y += LABEL_H;
        cells.extend(top.iter().enumerate().map(|(c, &i)| Cell { kind: Kind::Tile(i), col: c, y, h: TILE_H }));
        y += TILE_H + GAP;
        cells.push(Cell { kind: Kind::Label(say!("Tüm uygulamalar", "All apps")), col: 0, y, h: LABEL_H });
        y += LABEL_H;
    }
    let found = find(apps, q);
    cells.extend(found.iter().enumerate().map(|(n, &i)| Cell {
        kind: Kind::Row(i),
        col: n % 2,
        y: y + (n / 2) as i32 * ROW_H,
        h: ROW_H,
    }));
    (cells, y + found.len().div_ceil(2) as i32 * ROW_H)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
}

/// The cell the arrow key goes to from `sel` (`None`: nothing chosen yet).
pub fn step(cells: &[Cell], sel: Option<usize>, m: Move) -> Option<usize> {
    let ok = |i: &usize| cells[*i].app().is_some();
    let Some(s) = sel.filter(|&s| s < cells.len()) else { return (0..cells.len()).find(ok) };
    match m {
        Move::Right => (s + 1..cells.len()).find(ok),
        Move::Left => (0..s).rev().find(ok),
        Move::Up | Move::Down => (|| {
            // The nearest line above / below, and on it the cell nearest across the page.
            let line = if m == Move::Down {
                (s + 1..cells.len()).filter(ok).map(|i| cells[i].y).find(|&y| y > cells[s].y)
            } else {
                (0..s).rev().filter(ok).map(|i| cells[i].y).find(|&y| y < cells[s].y)
            }?;
            let x = |c: &Cell| match c.kind {
                Kind::Tile(_) => (2 * c.col + 1) * 1000 / (2 * TOP),
                _ => (2 * c.col + 1) * 1000 / 4,
            };
            (0..cells.len()).filter(ok).filter(|&i| cells[i].y == line).min_by_key(|&i| x(&cells[i]).abs_diff(x(&cells[s])))
        })(),
    }
    .or(Some(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> App {
        App { name: name.into(), id: id.into() }
    }
    fn names(v: &[App]) -> Vec<&str> {
        v.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn only_programs_in_order() {
        let l = tidy(vec![
            app("Zoom", "z"),
            app("7-Zip Help", "{6D}\\7-Zip\\7-zip.chm"),
            app("Uninstall Foo", "u"),
            app("Revo Uninstaller", "r"),
            app("Çizim", "c"),
            app("Cetvel", "ce"),
            app("Dosya", "d"),
            app("Foo web", "https://foo.example"),
            app("discord", "di"),
            app("Discord", "di2"),
            app("Node.js documentation", "n"),
            app("Yazıcı Kaldır", "k"),
            app("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App"),
            app("7-Zip", "7"),
            app(" ", "x"),
        ]);
        assert_eq!(names(&l), ["7-Zip", "Cetvel", "Çizim", "discord", "Dosya", "Get Help", "Revo Uninstaller", "Zoom"]);
    }

    #[test]
    fn search_ranks_and_folds() {
        let l = tidy(["Araçlar", "Visual Studio Code", "Codex", "Barcode", "DISM", "Işık"].map(|n| app(n, n)).to_vec());
        let f = |q| find(&l, q).into_iter().map(|i| l[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(f("code"), ["Codex", "Visual Studio Code", "Barcode"]);
        assert_eq!(f("arac"), ["Araçlar"]);
        assert_eq!(f(" dism "), ["DISM"]);
        assert_eq!(f("isik"), ["Işık"]);
        assert_eq!(f("yok"), [""; 0]);
        assert_eq!(f("").len(), 6);
    }

    #[test]
    fn most_opened_on_top() {
        let l: Vec<App> = (0..9).map(|i| app(&format!("a{i}"), &format!("{i}"))).collect();
        let mut used = HashMap::new();
        assert!(layout(&l, &used, "").0.iter().all(|c| matches!(c.kind, Kind::Row(_))));
        for (id, n, at) in [("3", 2, 10), ("1", 5, 1), ("4", 2, 20), ("gone", 99, 1)] {
            used.insert(id.to_string(), Used { n, at });
        }
        assert_eq!(top(&l, &used), [1, 4, 3]);
        let (c, h) = layout(&l, &used, "");
        assert_eq!(c[0].kind, Kind::Label("Sık açılanlar"));
        assert_eq!(c[1].kind, Kind::Tile(1));
        assert_eq!((c[5].kind, c[5].y), (Kind::Row(0), 24 + 72 + 8 + 24));
        assert_eq!(h, 128 + 5 * 38);
        // a search has only its results
        assert_eq!(layout(&l, &used, "a4"), (vec![Cell { kind: Kind::Row(4), col: 0, y: 0, h: 38 }], 38));
    }

    #[test]
    fn arrows_walk_the_page() {
        let l: Vec<App> = (0..5).map(|i| app(&format!("a{i}"), &format!("{i}"))).collect();
        let used = (0..5).map(|i| (i.to_string(), Used { n: 1, at: -i })).collect();
        let (c, _) = layout(&l, &used, "");
        // 0 label, 1-5 tiles, 6 label, 7.. rows
        let go = |s, m| step(&c, s, m).unwrap();
        assert_eq!(go(None, Move::Down), 1);
        assert_eq!(go(Some(1), Move::Down), 7);
        assert_eq!(go(Some(5), Move::Down), 8);
        assert_eq!(go(Some(7), Move::Down), 9);
        assert_eq!(go(Some(8), Move::Down), 10);
        assert_eq!(go(Some(5), Move::Right), 7);
        assert_eq!(go(Some(7), Move::Left), 5);
        assert_eq!(go(Some(10), Move::Down), 11);
        assert_eq!(go(Some(11), Move::Down), 11);
        assert_eq!(go(Some(1), Move::Up), 1);
        assert_eq!(step(&[], None, Move::Down), None);
    }

    #[test]
    fn counts_round_trip() {
        let v = json!({"startUsed": {"a!b": used_value(Used { n: 3, at: 7 }), "bad": 5}});
        let m = used_from_state(v.as_object().unwrap());
        assert_eq!(m, HashMap::from([("a!b".to_string(), Used { n: 3, at: 7 })]));
    }
}
