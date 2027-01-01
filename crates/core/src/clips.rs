//! Clipboard history (main.js `addClip`, `clips:*`; app.js `tClip`, `drawClips`).
//!
//! The list is the `clips` key of the state file, same shape as 1.3.0 writes it. Images live as
//! `<hash>.png` in the `clips` folder next to the state file; the list keeps their size and a
//! small thumbnail (`thumb`, a PNG data URL). Thumbnails are not kept in memory: a new one rides
//! along with the next save only, and the saver carries the stored ones over (see
//! [`crate::event::Patch::SetCarry`]).

use serde_json::{Map, Value};

/// main.js `CLIP_MAX`: longer texts stay out of the history (it lives in state.json, rewritten on
/// every save). Counted like JS `length` (UTF-16 units).
pub const TEXT_MAX: usize = 1_000_000;
/// Unpinned entries kept, and how many of them may be images.
pub const KEEP: usize = 40;
pub const KEEP_IMAGES: usize = 15;
/// The page shows at most this many (Electron: 24, before it could tell kinds apart).
pub const PAGE_MAX: usize = 60;
/// Thumbnail box: 240 wide for landscape, 180 high for portrait (`img.resize`).
pub const THUMB_W: u32 = 240;
pub const THUMB_H: u32 = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// `hash` names the file (`<hash>.png`).
    Image { hash: String, w: u32, h: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub id: String,
    /// Copied at (ms since the epoch).
    pub at: i64,
    pub pinned: bool,
    pub content: Content,
    /// A new image's thumbnail (data URL), until it has been handed to the saver once.
    pub thumb: Option<String>,
}

impl Clip {
    pub fn hash(&self) -> Option<&str> {
        match &self.content {
            Content::Image { hash, .. } => Some(hash),
            Content::Text(_) => None,
        }
    }
}

/// What the clipboard watcher read after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Copied {
    Text(String),
    /// The file is written already. `shot`: the Snipping Tool wrote it (a screenshot).
    Image { hash: String, w: u32, h: u32, thumb: String, shot: bool },
}

/// The stored list (main.js startup): entries that are neither text nor image are dropped, and
/// images whose file is gone (they could not be copied again). `exists` answers for a hash.
pub fn from_state(extra: &Map<String, Value>, exists: impl Fn(&str) -> bool, mut new_id: impl FnMut() -> String) -> Vec<Clip> {
    let Some(Value::Array(a)) = extra.get("clips") else { return Vec::new() };
    let mut out = Vec::with_capacity(a.len());
    for v in a {
        let Value::Object(o) = v else { continue };
        let ty = o.get("type").and_then(Value::as_str);
        let content = if ty == Some("image") {
            let Some(hash) = o.get("hash").and_then(Value::as_str) else { continue };
            if !exists(hash) {
                continue;
            }
            let dim = |k| o.get(k).and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as u32;
            Content::Image { hash: hash.to_string(), w: dim("w"), h: dim("h") }
        } else {
            let Some(t) = o.get("text").and_then(Value::as_str) else { continue };
            Content::Text(t.to_string())
        };
        let id = match o.get("id").and_then(Value::as_str) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => new_id(),
        };
        out.push(Clip {
            id,
            at: o.get("at").and_then(Value::as_f64).unwrap_or(0.0) as i64,
            pinned: o.get("pinned").and_then(Value::as_bool).unwrap_or(false),
            content,
            thumb: None,
        });
    }
    out
}

fn same(a: &Content, b: &Content) -> bool {
    match (a, b) {
        (Content::Image { hash: x, .. }, Content::Image { hash: y, .. }) => x == y,
        (Content::Text(x), Content::Text(y)) => x == y,
        _ => false,
    }
}

/// main.js `addClip`: puts the copy on top (an equal entry moves up and keeps its id and pin),
/// then trims to [`KEEP`] unpinned entries, at most [`KEEP_IMAGES`] of them images. Returns
/// `None` when nothing changed (too long, blank, or already on top), otherwise the image hashes
/// whose files are no longer used.
pub fn add(list: &mut Vec<Clip>, content: Content, thumb: Option<String>, now: i64, new_id: impl FnOnce() -> String) -> Option<Vec<String>> {
    if let Content::Text(t) = &content
        && (t.trim().is_empty() || t.encode_utf16().count() > TEXT_MAX)
    {
        return None;
    }
    let old = list.iter().position(|c| same(&c.content, &content));
    if old == Some(0) {
        return None;
    }
    let (id, pinned) = match old {
        Some(i) => {
            let c = list.remove(i);
            (c.id, c.pinned)
        }
        None => (new_id(), false),
    };
    list.insert(0, Clip { id, at: now, pinned, content, thumb });
    let (mut n, mut im) = (0, 0);
    let mut gone = Vec::new();
    list.retain(|c| {
        if c.pinned {
            return true;
        }
        let keep = match c.content {
            Content::Image { .. } => {
                im += 1;
                im <= KEEP_IMAGES && {
                    n += 1;
                    n <= KEEP
                }
            }
            Content::Text(_) => {
                n += 1;
                n <= KEEP
            }
        };
        if !keep && let Some(h) = c.hash() {
            gone.push(h.to_string());
        }
        keep
    });
    gone.retain(|h| !list.iter().any(|c| c.hash() == Some(h)));
    Some(gone)
}

/// `clips:remove`: the entry goes; returns its image hash when that file is no longer used.
pub fn remove(list: &mut Vec<Clip>, id: &str) -> Option<Option<String>> {
    let i = list.iter().position(|c| c.id == id)?;
    let c = list.remove(i);
    Some(c.hash().filter(|h| !list.iter().any(|x| x.hash() == Some(h))).map(str::to_string))
}

/// `clips:pin`.
pub fn toggle_pin(list: &mut [Clip], id: &str) -> bool {
    match list.iter_mut().find(|c| c.id == id) {
        Some(c) => {
            c.pinned = !c.pinned;
            true
        }
        None => false,
    }
}

/// `clips:clear`: everything but the pinned entries; returns the image hashes to delete.
pub fn clear(list: &mut Vec<Clip>) -> Vec<String> {
    let gone: Vec<String> = list.iter().filter(|c| !c.pinned).filter_map(|c| c.hash().map(str::to_string)).collect();
    list.retain(|c| c.pinned);
    gone.into_iter().filter(|h| !list.iter().any(|c| c.hash() == Some(h))).collect()
}

/// The JSON written for `clips` (main.js item shape and key order). Images without a thumbnail
/// in memory get theirs from the stored list (`Patch::SetCarry`).
pub fn to_value(list: &[Clip]) -> Value {
    Value::Array(
        list.iter()
            .map(|c| {
                let mut o = Map::new();
                match &c.content {
                    Content::Text(t) => {
                        o.insert("type".into(), "text".into());
                        o.insert("text".into(), t.as_str().into());
                    }
                    Content::Image { hash, w, h } => {
                        o.insert("type".into(), "image".into());
                        o.insert("hash".into(), hash.as_str().into());
                        o.insert("w".into(), (*w).into());
                        o.insert("h".into(), (*h).into());
                        if let Some(t) = &c.thumb {
                            o.insert("thumb".into(), t.as_str().into());
                        }
                    }
                }
                o.insert("id".into(), c.id.as_str().into());
                o.insert("at".into(), c.at.into());
                o.insert("pinned".into(), c.pinned.into());
                Value::Object(o)
            })
            .collect(),
    )
}

/// JS `toLocaleLowerCase('tr-TR')`: I -> ı, İ -> i.
pub fn lower_tr(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'I' => vec!['ı'],
            'İ' => vec!['i'],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

/// drawClips `match`: images answer to "görsel" / "gorsel" / "resim" / "image" typed first.
///
/// Not in the reference: text matches with dotted and dotless i folded together. With Turkish
/// lowering alone "DISM" became "dısm" and the query "dism" missed it (app.js did the same).
pub fn matches(c: &Clip, q_lower: &str) -> bool {
    if q_lower.is_empty() {
        return true;
    }
    match &c.content {
        Content::Image { .. } => ["görsel", "gorsel", "resim", "image"].iter().any(|w| q_lower.starts_with(w)),
        Content::Text(t) => fold_i(&lower_tr(t)).contains(&fold_i(q_lower)),
    }
}

/// "ı" -> "i", so an English word typed with "i" finds upper-case text and the other way round.
pub(crate) fn fold_i(s: &str) -> String {
    s.replace('ı', "i")
}

/// What a copied thing is, for its sign and the page's filter; the numbers are the page's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text = 1,
    Link = 2,
    Image = 3,
    Color = 4,
    Code = 5,
}

/// The filter's other choices, before and after the kinds.
pub const ALL: i32 = 0;
pub const PINNED: i32 = 6;

impl Clip {
    pub fn kind(&self) -> Kind {
        match &self.content {
            Content::Image { .. } => Kind::Image,
            Content::Text(t) => kind(t),
        }
    }
}

fn kind(t: &str) -> Kind {
    let t = t.trim();
    if !t.contains(char::is_whitespace) && t.len() < 4000 && (crate::remind::is_link(t) || t.starts_with("www.")) {
        return Kind::Link;
    }
    if t.len() < 40 && crate::smart::color(t).is_some() {
        return Kind::Color;
    }
    if is_code(t) { Kind::Code } else { Kind::Text }
}

/// A command or a piece of a program. Only signs that prose does not have count; the beginning of
/// a long text is enough.
fn is_code(t: &str) -> bool {
    const RUN: &[&str] = &[
        "npm", "npx", "pnpm", "yarn", "git", "cargo", "rustup", "pip", "pip3", "docker", "kubectl", "curl", "wget", "sudo", "apt",
        "winget", "choco", "dotnet", "ssh", "cd", "mkdir", "node", "python",
    ];
    let end = t.char_indices().nth(4000).map_or(t.len(), |(i, _)| i);
    let t = &t[..end];
    let mut lines = t.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    let mut words = first.split_whitespace();
    if words.next().is_some_and(|w| RUN.contains(&w)) && words.next().is_some() && first.is_ascii() {
        return true;
    }
    let sign = |l: &str| {
        l.ends_with([';', '{', '}']) || l.contains("()") || l.contains("=>") || l.contains("</") || l.contains("::") || l.contains(" == ")
    };
    let (n, all) = std::iter::once(first).chain(lines).fold((0, 0), |(n, all), l| (n + usize::from(sign(l)), all + 1));
    n * 3 >= all && n > 0
}

/// Indices of the entries the page shows for query `q` and the filter's choice: matching ones,
/// pinned first (stable), at most [`PAGE_MAX`].
pub fn page_list(list: &[Clip], q: &str, only: i32) -> Vec<usize> {
    let qq = lower_tr(q.trim());
    let fits = |c: &Clip| match only {
        ALL => true,
        PINNED => c.pinned,
        k => c.kind() as i32 == k,
    };
    let mut v: Vec<usize> = (0..list.len()).filter(|&i| matches(&list[i], &qq) && fits(&list[i])).collect();
    v.sort_by_key(|&i| !list[i].pinned);
    v.truncate(PAGE_MAX);
    v
}

/// app.js `ago`.
pub fn ago(at: i64, now: i64) -> String {
    let s = (now - at) as f64 / 1000.0;
    if s < 8.0 {
        crate::say!("şimdi", "now").into()
    } else if s < 60.0 {
        crate::sayf!("{} sn", "{} s", s.floor())
    } else if s < 3600.0 {
        crate::sayf!("{} dk", "{} min", (s / 60.0).floor())
    } else if s < 86400.0 {
        crate::sayf!("{} sa", "{} h", (s / 3600.0).floor())
    } else {
        crate::sayf!("{} g", "{} d", (s / 86400.0).floor())
    }
}

/// tClip: a text on one line (`text.replace(/\s+/g, ' ')`).
pub fn one_line(t: &str) -> String {
    let mut out = String::with_capacity(t.len().min(256));
    let mut ws = false;
    for c in t.chars() {
        if c.is_whitespace() {
            if !ws {
                out.push(' ');
            }
            ws = true;
        } else {
            out.push(c);
            ws = false;
        }
    }
    out
}

/// JS `length` of a text (UTF-16 units): "N karakter".
pub fn js_len(t: &str) -> usize {
    t.encode_utf16().count()
}

/// Thumbnail size for an image (`resize(w >= h ? { width: min(w, 240) } : { height: min(h, 180) })`).
pub fn thumb_size(w: u32, h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    if w >= h {
        let tw = w.min(THUMB_W);
        (tw, ((h as u64 * tw as u64 + w as u64 / 2) / w as u64).max(1) as u32)
    } else {
        let th = h.min(THUMB_H);
        (((w as u64 * th as u64 + h as u64 / 2) / h as u64).max(1) as u32, th)
    }
}

/// Box-filter downscale of straight RGBA (every source pixel counts once; alpha-weighted so
/// transparent pixels do not darken the edges).
pub fn downscale(px: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let (w, h, tw, th) = (w as usize, h as usize, tw.max(1) as usize, th.max(1) as usize);
    let mut out = vec![0u8; tw * th * 4];
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return out;
    }
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1).min(h));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1).min(w));
            let mut acc = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = &px[(y * w + x) * 4..][..4];
                    let a = p[3] as u64;
                    acc[0] += p[0] as u64 * a;
                    acc[1] += p[1] as u64 * a;
                    acc[2] += p[2] as u64 * a;
                    acc[3] += a;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            let o = &mut out[(ty * tw + tx) * 4..][..4];
            if acc[3] > 0 {
                for c in 0..3 {
                    o[c] = ((acc[c] + acc[3] / 2) / acc[3]) as u8;
                }
            }
            o[3] = ((acc[3] + n / 2) / n) as u8;
        }
    }
    out
}

/// Name of an image's file: FNV-1a of its size and pixels, 16 hex digits like the reference's
/// (which used the first 16 of a SHA-1 of the PNG bytes). The same picture copied again gets the
/// same name, whatever encoder wrote it.
pub fn image_hash(w: u32, h: u32, px: &[u8]) -> String {
    let mut x: u64 = 0xcbf2_9ce4_8422_2325;
    for b in w.to_le_bytes().iter().chain(h.to_le_bytes().iter()).chain(px.iter()) {
        x ^= *b as u64;
        x = x.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{x:016x}")
}

/// Stored thumbnails for these hashes (`clips[].thumb`, PNG data URLs) as base64 PNG, read from
/// the state file without building the rest of it.
pub fn read_thumbs(path: &std::path::Path, hashes: &[String]) -> Vec<(String, String)> {
    use serde::Deserialize;
    #[derive(Deserialize)]
    struct Item {
        #[serde(default)]
        hash: Option<String>,
        #[serde(default)]
        thumb: Option<String>,
    }
    // Only `clips` is built; every other key of the file is skipped by the parser.
    #[derive(Deserialize)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        clips: Vec<Item>,
    }
    fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Item>, D::Error> {
        // A wrong-typed entry must not hide the others.
        let v = Vec::<Value>::deserialize(d).unwrap_or_default();
        Ok(v.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect())
    }
    let Ok(text) = std::fs::read(path) else { return Vec::new() };
    let Ok(f) = serde_json::from_slice::<Only>(&text) else { return Vec::new() };
    f.clips
        .into_iter()
        .filter_map(|i| {
            let h = i.hash?;
            if !hashes.contains(&h) {
                return None;
            }
            let t = i.thumb?;
            let b64 = t.strip_prefix("data:image/png;base64,")?.to_string();
            Some((h, b64))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(list: &mut Vec<Clip>, t: &str, now: i64) -> Option<Vec<String>> {
        let id = format!("t{now}");
        add(list, Content::Text(t.into()), None, now, || id)
    }
    fn image(list: &mut Vec<Clip>, h: &str, now: i64) -> Option<Vec<String>> {
        let id = format!("i{now}");
        add(list, Content::Image { hash: h.into(), w: 10, h: 10 }, Some("data:x".into()), now, || id)
    }

    #[test]
    fn add_moves_equal_entries_up_and_skips_repeats() {
        let mut l = Vec::new();
        assert!(text(&mut l, "a", 1).is_some());
        assert!(text(&mut l, "b", 2).is_some());
        assert!(text(&mut l, "b", 3).is_none()); // already on top
        assert!(text(&mut l, "   \n", 4).is_none()); // blank
        assert!(text(&mut l, &"x".repeat(TEXT_MAX + 1), 5).is_none());
        toggle_pin(&mut l, "t1");
        assert!(text(&mut l, "a", 6).is_some());
        assert_eq!(l[0].id, "t1");
        assert!(l[0].pinned && l[0].at == 6);
        assert_eq!(l.len(), 2);
        // The same picture again (another hash would be another picture).
        image(&mut l, "h1", 7);
        assert!(image(&mut l, "h1", 8).is_none());
    }

    #[test]
    fn limits_keep_pinned_and_drop_files() {
        let mut l = Vec::new();
        text(&mut l, "pinned", 0);
        toggle_pin(&mut l, "t0");
        let mut gone = Vec::new();
        for i in 1..=20 {
            gone.extend(image(&mut l, &format!("h{i}"), i).unwrap());
        }
        // 15 images at most: the 5 oldest files go.
        assert_eq!(gone, ["h1", "h2", "h3", "h4", "h5"]);
        for i in 21..=80 {
            text(&mut l, &format!("t{i}"), i);
        }
        assert_eq!(l.iter().filter(|c| !c.pinned).count(), KEEP);
        assert!(l.iter().any(|c| c.pinned));
        assert_eq!(clear(&mut l), Vec::<String>::new()); // all images were pushed out already
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn kinds() {
        for (t, k) in [
            ("https://github.com/slint-ui/slint", Kind::Link),
            ("www.ornek.com", Kind::Link),
            ("bak: https://ornek.com", Kind::Text),
            ("#F08A24", Kind::Color),
            ("npm run build", Kind::Code),
            ("fn main() { println!(\"merhaba\"); }", Kind::Code),
            ("let a = 1;\nlet b = 2;\n// son", Kind::Code),
            ("git", Kind::Text),
            ("Toplantı Perşembe 14:30; üçüncü kat", Kind::Text),
            ("Merhaba;\nteklif dosyasını yarın gönderir misiniz?\nTeşekkürler\nAyşe", Kind::Text),
            ("1.250,00 TL", Kind::Text),
        ] {
            assert_eq!(kind(t), k, "{t}");
        }
        let mut l = Vec::new();
        text(&mut l, "#fff000", 1);
        text(&mut l, "merhaba", 2);
        image(&mut l, "h", 3);
        toggle_pin(&mut l, "t2");
        assert_eq!(page_list(&l, "", Kind::Color as i32), [2]);
        assert_eq!(page_list(&l, "", Kind::Image as i32), [0]);
        assert_eq!(page_list(&l, "", PINNED), [1]);
        assert_eq!(page_list(&l, "", ALL), [1, 0, 2]);
    }

    #[test]
    fn remove_and_clear_report_files() {
        let mut l = Vec::new();
        image(&mut l, "a", 1);
        image(&mut l, "b", 2);
        toggle_pin(&mut l, "i2");
        assert_eq!(remove(&mut l, "i1"), Some(Some("a".into())));
        assert_eq!(remove(&mut l, "nope"), None);
        assert_eq!(clear(&mut l), Vec::<String>::new());
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn state_round_trip() {
        let extra = json!({"clips": [
            {"type": "text", "text": "merhaba", "id": "x1", "at": 5, "pinned": true},
            {"text": "no type", "at": 6},
            {"type": "image", "hash": "abc", "w": 4, "h": 3, "thumb": "data:image/png;base64,AA==", "id": "x3", "at": 7},
            {"type": "image", "hash": "gone", "w": 4, "h": 3},
            {"type": "text"},
            7
        ]});
        let Value::Object(m) = extra else { unreachable!() };
        let l = from_state(&m, |h| h == "abc", || "new".into());
        assert_eq!(l.len(), 3);
        assert_eq!(l[1].id, "new");
        assert_eq!(l[2].content, Content::Image { hash: "abc".into(), w: 4, h: 3 });
        let v = to_value(&l);
        assert_eq!(v[0], json!({"type": "text", "text": "merhaba", "id": "x1", "at": 5, "pinned": true}));
        // No thumbnail in memory: the saver carries the stored one over.
        assert!(v[2].get("thumb").is_none());
    }

    #[test]
    fn search_and_page_order() {
        let mut l = Vec::new();
        text(&mut l, "IŞIK", 1);
        text(&mut l, "kalem", 2);
        image(&mut l, "h", 3);
        toggle_pin(&mut l, "t1");
        assert_eq!(page_list(&l, "", ALL), [2, 0, 1]); // pinned first, then newest
        assert_eq!(page_list(&l, "ışık", ALL), [2]);
        assert_eq!(page_list(&l, " Görsel", ALL), [0]);
        assert!(page_list(&l, "zzz", ALL).is_empty());
        // Dotted and dotless i fold together: "işik" finds "IŞIK", "dism" finds "DISM".
        assert_eq!(page_list(&l, "işik", ALL), [2]);
        text(&mut l, "DISM /Online", 4);
        assert_eq!(page_list(&l, "dism", ALL), [0]);
    }

    #[test]
    fn small_helpers() {
        assert_eq!(ago(0, 7_000), "şimdi");
        assert_eq!(ago(0, 59_000), "59 sn");
        assert_eq!(ago(0, 3_600_000), "1 sa");
        assert_eq!(ago(0, 2 * 86_400_000), "2 g");
        assert_eq!(one_line(" a\n\n b\t"), " a b ");
        assert_eq!(js_len("😀a"), 3);
        assert_eq!(thumb_size(1920, 1080), (240, 135));
        assert_eq!(thumb_size(100, 400), (45, 180));
        assert_eq!(thumb_size(50, 20), (50, 20));
        let px = [255, 0, 0, 255, 0, 0, 255, 255].repeat(2);
        assert_eq!(downscale(&px, 2, 2, 1, 1), [128, 0, 128, 255]);
        assert_eq!(image_hash(1, 1, &[0, 0, 0, 0]).len(), 16);
        assert_ne!(image_hash(1, 1, &[0, 0, 0, 0]), image_hash(1, 1, &[0, 0, 0, 1]));
    }
}
