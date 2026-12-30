//! File shelf (app.js `vShelf`, `addShelfFiles`; the screenshot island's "Rafa ekle"): the
//! `shelf` key of the state file, `[{ name, path }]`, same shape as 1.3.0 writes it. Only paths
//! are kept; the files stay where they are.
//!
//! Entries added by this version also carry `added` (Unix ms), shown as "Rafa eklendi" on the
//! page. 1.3.0 reads only `name` / `path`, so the extra field does not bother it; entries it
//! wrote (or rewrote) simply have no `added`.

use serde_json::{Map, Value};

use crate::event::Pixels;
use crate::notif::{LocalStamp, day_number};
use crate::{lang, say, sayf};

/// The screenshot actions keep the newest this many (`.slice(0, 30)`); files dropped onto the
/// shelf are not capped, as in the reference.
pub const SHOT_KEEP: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What the card shows: the file's name.
    pub name: String,
    pub path: String,
    /// When it was put on the shelf (Unix ms); unknown for entries from before this was kept.
    pub added: Option<i64>,
}

impl Item {
    /// A shelf entry for a path: its last component as the name (`f.name`), added `now`.
    pub fn new(path: &str, now: i64) -> Item {
        Item { name: file_name(path).to_string(), path: path.to_string(), added: Some(now) }
    }
}

/// Last component of a Windows path (`path.split('\\').pop()`; `/` counts as a separator too).
pub fn file_name(path: &str) -> &str {
    let p = path.trim_end_matches(['\\', '/']);
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

/// The folder a path is in (`C:\a\b.txt` -> `C:\a`, `C:\b.txt` -> `C:\`); empty when there is
/// none.
pub fn folder_of(path: &str) -> &str {
    let p = path.trim_end_matches(['\\', '/']);
    match p.rfind(['\\', '/']) {
        // keep the separator of a drive root ("C:\")
        Some(i) if i > 0 && p[..i].ends_with(':') => &p[..=i],
        Some(i) => &p[..i],
        None => "",
    }
}

/// `S.shelf`: entries without a string path are dropped; a missing name is made from the path.
pub fn from_state(extra: &Map<String, Value>) -> Vec<Item> {
    let Some(Value::Array(a)) = extra.get("shelf") else { return Vec::new() };
    a.iter()
        .filter_map(|v| {
            let o = v.as_object()?;
            let path = o.get("path")?.as_str()?;
            if path.is_empty() {
                return None;
            }
            let name = match o.get("name").and_then(Value::as_str) {
                Some(n) if !n.is_empty() => n.to_string(),
                _ => file_name(path).to_string(),
            };
            // A number written by JS may come back as a float; anything else counts as unknown.
            let added = o.get("added").and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
            Some(Item { name, path: path.to_string(), added: added.filter(|&t| t > 0) })
        })
        .collect()
}

pub fn to_value(list: &[Item]) -> Value {
    Value::Array(
        list.iter()
            .map(|i| {
                let mut o = Map::new();
                o.insert("name".into(), i.name.as_str().into());
                o.insert("path".into(), i.path.as_str().into());
                if let Some(t) = i.added {
                    o.insert("added".into(), t.into());
                }
                Value::Object(o)
            })
            .collect(),
    )
}

/// `addShelfFiles`: paths not on the shelf yet go to its end. Returns how many were added.
pub fn add_files<'a>(list: &mut Vec<Item>, paths: impl IntoIterator<Item = &'a str>, now: i64) -> usize {
    let mut n = 0;
    for p in paths {
        if p.is_empty() || list.iter().any(|x| x.path == p) {
            continue;
        }
        list.push(Item::new(p, now));
        n += 1;
    }
    n
}

/// The screenshot actions: `[{ name, path }, ...S.shelf.filter(x => x.path !== path)].slice(0, 30)`.
pub fn add_front(list: &mut Vec<Item>, path: &str, now: i64) {
    list.retain(|x| x.path != path);
    list.insert(0, Item::new(path, now));
    list.truncate(SHOT_KEEP);
}

/// The toast after a drop (`n === 1 ? 'Rafa eklendi' : n + ' dosya rafa eklendi'`); `None` when
/// nothing was added.
pub fn added_toast(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some(say!("Rafa eklendi", "Added to the shelf").into()),
        n => Some(sayf!("{n} dosya rafa eklendi", "{n} files added to the shelf")),
    }
}

// ---------- what the page shows about a file ----------

/// What Windows says about a shelf file, read off the UI thread while the page is open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileFacts {
    pub path: String,
    /// False when the path no longer exists ("Dosya bulunamadı").
    pub exists: bool,
    /// A folder: no size is shown (adding one up would mean walking it).
    pub dir: bool,
    pub size: u64,
    /// Last write time (Unix ms).
    pub modified: Option<i64>,
    /// Windows' type name ("PDF Belgesi", "Dosya klasörü"), as Explorer's Type column shows it.
    pub kind: String,
    /// The shell counts it as a picture: it gets a thumbnail and its pixel size.
    pub image: bool,
    pub dims: Option<(u32, u32)>,
    /// The small list icon (or picture thumbnail), straight RGBA at the size asked for.
    pub icon: Option<Pixels>,
}

/// Bytes with a decimal comma, 1024 based like Explorer: "512 B", "1,5 KB", "2,4 MB", "120 MB".
/// One decimal under 100 (dropped when it is 0), none from 100 up.
pub fn fmt_size(b: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    // Rounding can carry into the next unit (1023,96 KB -> "1024 KB"); step up then.
    if (v * 10.0).round() / 10.0 >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let s = if v < 99.95 {
        let t = format!("{v:.1}");
        t.strip_suffix(".0").map(str::to_string).unwrap_or(t).replace('.', lang::point().encode_utf8(&mut [0; 4]))
    } else {
        format!("{v:.0}")
    };
    format!("{s} {}", UNITS[u])
}

fn files(n: usize) -> String {
    if n == 1 { say!("1 dosya", "1 file").into() } else { sayf!("{n} dosya", "{n} files") }
}

/// The line above the list: "3 dosya · 12,4 MB" (no size while none is known yet).
pub fn summary(count: usize, total: Option<u64>) -> String {
    match total {
        Some(t) => format!("{} · {}", files(count), fmt_size(t)),
        None => files(count),
    }
}

/// A row's second line: "PDF Belgesi · 2,4 MB", the type alone for a folder, "Dosya bulunamadı"
/// for a missing file, empty while nothing is known.
pub fn row_line(f: Option<&FileFacts>) -> String {
    let Some(f) = f else { return String::new() };
    if !f.exists {
        return say!("Dosya bulunamadı", "File not found").into();
    }
    match (f.kind.is_empty(), f.dir) {
        (true, true) => String::new(),
        (true, false) => fmt_size(f.size),
        (false, true) => f.kind.clone(),
        (false, false) => format!("{} · {}", f.kind, fmt_size(f.size)),
    }
}

/// Straight-RGBA `p` scaled down (area average, alpha-weighted so transparent pixels do not darken
/// edges) to fit inside `max_w` x `max_h`, shape kept; unchanged when it already fits. The shell
/// hands back cached thumbnails bigger than asked for, and the software renderer's own
/// downscaling only samples 2x2 source pixels (it looked pixelated).
pub fn fit(p: Pixels, max_w: u32, max_h: u32) -> Pixels {
    let (w, h) = (p.w as usize, p.h as usize);
    if (p.w <= max_w && p.h <= max_h) || w == 0 || h == 0 || max_w == 0 || max_h == 0 || p.rgba.len() < w * h * 4 {
        return p;
    }
    let k = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let tw = ((w as f64 * k).round() as usize).clamp(1, max_w as usize);
    let th = ((h as f64 * k).round() as usize).clamp(1, max_h as usize);
    let mut out = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut acc = [0f64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let q = &p.rgba[(y * w + x) * 4..][..4];
                    let a = q[3] as f64;
                    acc[0] += q[0] as f64 * a;
                    acc[1] += q[1] as f64 * a;
                    acc[2] += q[2] as f64 * a;
                    acc[3] += a;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as f64;
            let c = |v: f64| if acc[3] > 0.0 { (v / acc[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
            out.extend_from_slice(&[c(acc[0]), c(acc[1]), c(acc[2]), (acc[3] / n).round() as u8]);
        }
    }
    Pixels { w: tw as u32, h: th as u32, rgba: out }
}

/// A moment on the info panel, relative near today like the notifications page:
/// "Bugün 14:05", "Dün 09:12", "2 Aralık 14:05" this year, "2 Aralık 2025" before.
pub fn when(at: LocalStamp, today: LocalStamp) -> String {
    let diff = day_number(today.year, today.month, today.day) - day_number(at.year, at.month, at.day);
    let month = lang::month(at.month as usize);
    match diff {
        0 => sayf!("Bugün {:02}:{:02}", "Today {:02}:{:02}", at.hour, at.minute),
        1 => sayf!("Dün {:02}:{:02}", "Yesterday {:02}:{:02}", at.hour, at.minute),
        _ if at.year == today.year => format!("{} {month} {:02}:{:02}", at.day, at.hour, at.minute),
        _ => format!("{} {month} {}", at.day, at.year),
    }
}

/// A folder path cut to about `max` characters from the middle, keeping the drive (or share)
/// and the folders nearest the file: `C:\Users\a\Belgeler\İş\2026` -> `C:\…\İş\2026`. The
/// renderer can only elide at the end, which would hide the part that tells folders apart.
pub fn short_folder(path: &str, max: usize) -> String {
    if path.chars().count() <= max {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split('\\').collect();
    // `\\server\share\...` keeps `\\server\share`; `C:\...` keeps `C:`.
    let head_n = if path.starts_with("\\\\") { 4.min(parts.len()) } else { 1 };
    let head = parts[..head_n].join("\\");
    let mut tail: Vec<&str> = Vec::new();
    let mut len = head.chars().count() + 2; // "\…"
    for p in parts[head_n..].iter().rev() {
        let n = p.chars().count() + 1;
        if !tail.is_empty() && len + n > max {
            break;
        }
        tail.push(p);
        len += n;
    }
    tail.reverse();
    if head_n + tail.len() >= parts.len() {
        return path.to_string();
    }
    format!("{head}\\…\\{}", tail.join("\\"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_from_paths() {
        assert_eq!(file_name(r"C:\Users\a\Belge.pdf"), "Belge.pdf");
        assert_eq!(file_name(r"C:\Users\a\Klasör\"), "Klasör");
        assert_eq!(file_name("x.txt"), "x.txt");
        assert_eq!(folder_of(r"C:\Users\a\Belge.pdf"), r"C:\Users\a");
        assert_eq!(folder_of(r"C:\b.txt"), r"C:\");
        assert_eq!(folder_of(r"\\nas\pay\x.zip"), r"\\nas\pay");
        assert_eq!(folder_of("x.txt"), "");
    }

    #[test]
    fn reads_and_writes_the_stored_shape() {
        let v = json!({ "shelf": [
            { "name": "a.txt", "path": "C:\\a.txt" },
            { "path": "C:\\d\\b.png", "added": 1_765_000_000_000i64 },
            { "name": "c", "path": "C:\\c", "added": 1.7e12 },
            { "name": "d", "path": "C:\\d", "added": "dün" },
            { "name": "bozuk" },
            7
        ] });
        let list = from_state(v.as_object().unwrap());
        let item = |name: &str, path: &str, added| Item { name: name.into(), path: path.into(), added };
        assert_eq!(list, vec![
            item("a.txt", "C:\\a.txt", None),
            item("b.png", "C:\\d\\b.png", Some(1_765_000_000_000)),
            item("c", "C:\\c", Some(1_700_000_000_000)),
            item("d", "C:\\d", None),
        ]);
        // Entries without `added` are written back exactly as 1.3.0 wrote them.
        assert_eq!(to_value(&list[..2]), json!([
            { "name": "a.txt", "path": "C:\\a.txt" },
            { "name": "b.png", "path": "C:\\d\\b.png", "added": 1_765_000_000_000i64 }
        ]));
        assert!(from_state(json!({}).as_object().unwrap()).is_empty());
    }

    #[test]
    fn drops_skip_known_paths() {
        let mut l = vec![Item::new("C:\\a", 1)];
        assert_eq!(add_files(&mut l, ["C:\\a", "C:\\b", "C:\\b", ""], 5), 1);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].path, "C:\\b");
        assert_eq!(l[1].added, Some(5));
        assert_eq!(added_toast(0), None);
        assert_eq!(added_toast(1).as_deref(), Some("Rafa eklendi"));
        assert_eq!(added_toast(3).as_deref(), Some("3 dosya rafa eklendi"));
    }

    #[test]
    fn screenshots_go_first_and_cap_at_30() {
        let mut l: Vec<Item> = (0..30).map(|i| Item::new(&format!("C:\\{i}"), 1)).collect();
        add_front(&mut l, "C:\\5", 2);
        assert_eq!(l[0].path, "C:\\5");
        assert_eq!(l[0].added, Some(2));
        assert_eq!(l.len(), 30);
        add_front(&mut l, "C:\\new", 3);
        assert_eq!(l[0].path, "C:\\new");
        assert_eq!(l.len(), 30);
        assert_eq!(l[29].path, "C:\\28");
    }

    #[test]
    fn sizes_in_turkish() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(1023), "1023 B");
        assert_eq!(fmt_size(1024), "1 KB");
        assert_eq!(fmt_size(1536), "1,5 KB");
        assert_eq!(fmt_size(2_516_582), "2,4 MB");
        assert_eq!(fmt_size(125 * 1024 * 1024), "125 MB");
        assert_eq!(fmt_size(1024 * 1024 - 1), "1 MB");
        assert_eq!(fmt_size(3 * 1024 * 1024 * 1024 + 300 * 1024 * 1024), "3,3 GB");
        assert_eq!(summary(3, Some(2_516_582)), "3 dosya · 2,4 MB");
        assert_eq!(summary(1, None), "1 dosya");
    }

    #[test]
    fn row_lines() {
        let f = FileFacts { exists: true, kind: "PDF Belgesi".into(), size: 2_516_582, ..Default::default() };
        assert_eq!(row_line(Some(&f)), "PDF Belgesi · 2,4 MB");
        let d = FileFacts { exists: true, dir: true, kind: "Dosya klasörü".into(), ..Default::default() };
        assert_eq!(row_line(Some(&d)), "Dosya klasörü");
        assert_eq!(row_line(Some(&FileFacts::default())), "Dosya bulunamadı");
        assert_eq!(row_line(None), "");
    }

    #[test]
    fn moments() {
        let st = |y, m, d, h, mi| LocalStamp { year: y, month: m, day: d, weekday: 0, hour: h, minute: mi };
        let today = st(2026, 12, 8, 15, 0);
        assert_eq!(when(st(2026, 12, 8, 9, 5), today), "Bugün 09:05");
        assert_eq!(when(st(2026, 12, 7, 23, 59), today), "Dün 23:59");
        assert_eq!(when(st(2026, 1, 2, 14, 5), today), "2 Ocak 14:05");
        assert_eq!(when(st(2025, 12, 31, 14, 5), today), "31 Aralık 2025");
        // across a year boundary "Dün" still wins
        assert_eq!(when(st(2025, 12, 31, 8, 0), st(2026, 1, 1, 8, 0)), "Dün 08:00");
    }

    #[test]
    fn big_images_fit_their_box() {
        // 4x2: left half opaque red, right half transparent
        let px = |r: u8, a: u8| [r, 0, 0, a];
        let row: Vec<u8> = [px(200, 255), px(200, 255), px(0, 0), px(0, 0)].concat();
        let p = Pixels { w: 4, h: 2, rgba: [row.clone(), row].concat() };
        let f = fit(p.clone(), 2, 2);
        assert_eq!((f.w, f.h), (2, 1));
        assert_eq!(f.rgba, vec![200, 0, 0, 255, 0, 0, 0, 0]);
        // already fits: untouched
        assert_eq!(fit(p.clone(), 4, 4), p);
        // mixed block keeps the colour, halves the alpha
        let g = fit(p, 1, 1);
        assert_eq!((g.w, g.h), (1, 1));
        assert_eq!(g.rgba, vec![200, 0, 0, 128]);
    }

    #[test]
    fn folders_cut_in_the_middle() {
        assert_eq!(short_folder(r"C:\Users\a", 30), r"C:\Users\a");
        assert_eq!(short_folder(r"C:\Users\ayse\Belgeler\İş\2026", 18), r"C:\…\İş\2026");
        assert_eq!(short_folder(r"\\nas\paylasim\Arsiv\Eski\Faturalar", 26), r"\\nas\paylasim\…\Faturalar");
        // one very long last folder is kept whole (the renderer elides its end)
        assert_eq!(short_folder(r"C:\a\Çok uzun bir klasör adı burada", 12), r"C:\…\Çok uzun bir klasör adı burada");
    }
}
