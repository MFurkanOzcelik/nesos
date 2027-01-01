//! Home grid: the tile catalogue and how tiles are split into pages and packed into cells.
//!
//! A straight port of `app.js` (`DEFAULT_ORDER`, `TILES`, `ALLOWED`, `spanOf`, `designFor`,
//! `order`, `fits`, `rowsUsed`, `layout`, `moveTile`, `hideTile`, resize), so a layout saved by
//! 1.3.0 comes out identical. Showing the grid never writes back into the settings ([`pages`]);
//! edit mode does, like `layout()` there ([`layout`], [`move_tile`], [`hide_tile`],
//! [`resize_tile`]).

use crate::lang::english;
use crate::settings::Settings;

pub const COLS: u8 = 4;
pub const ROWS: u8 = 3;

/// The drawing a tile uses for its span (`s-small`, `s-wide`, `s-big`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Design {
    Small,
    Wide,
    Big,
}

impl Design {
    fn span(self) -> (u8, u8) {
        match self {
            Design::Small => (1, 1),
            Design::Wide => (2, 1),
            Design::Big => (2, 2),
        }
    }

    fn from_name(s: &str) -> Option<Design> {
        match s {
            "small" => Some(Design::Small),
            "wide" => Some(Design::Wide),
            "big" => Some(Design::Big),
            _ => None,
        }
    }
}

pub struct TileDef {
    pub id: &'static str,
    /// Tile label (`TILES[id].name`), Turkish and English like the title.
    names: [&'static str; 2],
    /// Header title of the page the tile opens (`TITLES`); for tiles that act instead of opening a
    /// page (DND, screenshot, OCR) it is the tile name for now.
    titles: [&'static str; 2],
    /// Allowed designs, the first is the default (`ALLOWED`, falling back to small/wide).
    allowed: &'static [Design],
}

use Design::{Big, Small, Wide};
const BIG_WIDE: &[Design] = &[Big, Wide];
// Electron's timer and clipboard stopped at two cells.
const ANY: &[Design] = &[Big, Wide, Small];
const WIDE_SMALL: &[Design] = &[Wide, Small];
const SMALL_WIDE: &[Design] = &[Small, Wide];

const fn t(id: &'static str, names: [&'static str; 2], titles: [&'static str; 2], allowed: &'static [Design]) -> TileDef {
    TileDef { id, names, titles, allowed }
}

impl TileDef {
    pub fn name(&self) -> &'static str {
        self.names[english() as usize]
    }

    pub fn title(&self) -> &'static str {
        self.titles[english() as usize]
    }
}

/// `TILES`, in `DEFAULT_ORDER`. Electron's "coffee" (keep the screen awake) tile is dropped on
/// purpose (user decision 2026-12-08); a saved "coffee" id is ignored like any unknown id.
pub const TILES: &[TileDef] = &[
    t("timer", ["Zamanlayıcı", "Timer"], ["Zamanlayıcı", "Timer"], ANY),
    t("media", ["Medya", "Media"], ["Medya", "Media"], BIG_WIDE),
    t("clipboard", ["Pano", "Clipboard"], ["Pano", "Clipboard"], ANY),
    t("text", ["Metin araçları", "Text tools"], ["Metin araçları", "Text tools"], SMALL_WIDE),
    t("launch", ["Hızlı başlat", "Quick launch"], ["Hızlı başlat", "Quick launch"], SMALL_WIDE),
    t("shot", ["Ekran görüntüsü", "Screenshot"], ["Ekran görüntüsü", "Screenshot"], SMALL_WIDE),
    t("shelf", ["Dosya rafı", "File shelf"], ["Dosya rafı", "File shelf"], SMALL_WIDE),
    t("dnd", ["Rahatsız etme", "Do not disturb"], ["Rahatsız etme", "Do not disturb"], WIDE_SMALL),
    t("notes", ["Notlar", "Notes"], ["Notlar", "Notes"], WIDE_SMALL),
    t("pick", ["Renk seçici", "Colour picker"], ["Renk seçici", "Colour picker"], SMALL_WIDE),
    t("calc", ["Hesap makinesi", "Calculator"], ["Hesap makinesi", "Calculator"], SMALL_WIDE),
    t("monitor", ["Sistem izleyici", "System monitor"], ["Sistem izleyici", "System monitor"], SMALL_WIDE),
    t("settings", ["Ayarlar", "Settings"], ["Ayarlar", "Settings"], SMALL_WIDE),
    t("calendar", ["Takvim", "Calendar"], ["Takvim", "Calendar"], WIDE_SMALL),
    t("start", ["Başlat", "Start"], ["Başlat", "Start"], WIDE_SMALL),
    t("qr", ["QR kod", "QR code"], ["QR kod", "QR code"], SMALL_WIDE),
    t("ocr", ["Metin yakala", "Capture text"], ["Metin yakala", "Capture text"], SMALL_WIDE),
    t("translate", ["Çeviri", "Translation"], ["Çeviri", "Translation"], SMALL_WIDE),
    t("fx", ["Döviz", "Currency"], ["Döviz çevirici", "Currency converter"], SMALL_WIDE),
    t("phonelink", ["Telefon", "Phone"], ["Telefon bağlantısı", "Phone link"], SMALL_WIDE),
    t("notifs", ["Bildirimler", "Notifications"], ["Bildirimler", "Notifications"], SMALL_WIDE),
    // not in Electron; last, so it takes a free cell and moves nothing
    t("remind", ["Hatırlatma", "Reminder"], ["Hatırlatmalar", "Reminders"], SMALL_WIDE),
    t("mixer", ["Ses", "Volume"], ["Ses", "Volume"], SMALL_WIDE),
];

pub fn tile(id: &str) -> Option<&'static TileDef> {
    TILES.iter().find(|t| t.id == id)
}

/// 1.2 and older called the quick launch tile "phone".
fn canonical(id: &str) -> &str {
    if id == "phone" { "launch" } else { id }
}

fn min_span(t: &TileDef) -> (u8, u8) {
    if t.allowed.contains(&Small) {
        (1, 1)
    } else if t.allowed.contains(&Wide) {
        (2, 1)
    } else {
        (2, 2)
    }
}

/// Cells `[w, h]` a tile takes: `sizes[id]` as "WxH" (or an old design name), else its default.
pub fn span_of(t: &TileDef, s: &Settings) -> (u8, u8) {
    let (mw, mh) = min_span(t);
    let v = s.sizes.get(t.id).map(String::as_str).unwrap_or("");
    let b = v.as_bytes();
    let (w, h) = if b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'x' && b[2].is_ascii_digit() {
        (b[0] - b'0', b[2] - b'0')
    } else {
        match Design::from_name(v) {
            Some(d) if t.allowed.contains(&d) => d.span(),
            _ => t.allowed[0].span(),
        }
    };
    (w.clamp(mw, COLS), h.clamp(mh, ROWS))
}

/// The drawing that suits a span best (`designFor`).
pub fn design_for(t: &TileDef, (w, h): (u8, u8)) -> Design {
    if w >= 2 && h >= 2 && t.allowed.contains(&Big) {
        Big
    } else if w >= 2 && t.allowed.contains(&Wide) {
        Wide
    } else if t.allowed.contains(&Small) {
        Small
    } else {
        t.allowed[0]
    }
}

/// `pinnedOut`: the media tile can live in its own column right of the pages.
fn pinned_out(id: &str, s: &Settings) -> bool {
    id == "media" && s.media_pin
}

/// Tile order: the saved one (unknown ids and repeats dropped), then any tile it lacks.
pub fn order(s: &Settings) -> Vec<&'static TileDef> {
    let mut o: Vec<&'static TileDef> = Vec::with_capacity(TILES.len());
    if let Some(saved) = &s.order {
        for id in saved {
            if let Some(t) = tile(canonical(id))
                && !o.iter().any(|x| x.id == t.id)
            {
                o.push(t);
            }
        }
    }
    for t in TILES {
        if !o.iter().any(|x| x.id == t.id) {
            o.push(t);
        }
    }
    o
}

/// One tile placed on a page, in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub tile: &'static TileDef,
    pub col: u8,
    pub row: u8,
    pub w: u8,
    pub h: u8,
}

impl std::fmt::Debug for TileDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id)
    }
}

impl PartialEq for TileDef {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl Eq for TileDef {}

/// A size being tried out (edit mode, while a resize handle is dragged): tile id and span.
pub type Over<'a> = Option<(&'a str, (u8, u8))>;

fn span_with(t: &TileDef, s: &Settings, over: Over) -> (u8, u8) {
    match over {
        Some((id, (w, h))) if id == t.id => {
            let (mw, mh) = min_span(t);
            (w.clamp(mw, COLS), h.clamp(mh, ROWS))
        }
        _ => span_of(t, s),
    }
}

/// Packs tiles the way CSS grid `row dense` does (each tile takes the first free spot scanning
/// rows top to bottom). Tiles that find no spot are left out; the flag is false when any is.
pub fn pack_with(tiles: &[&'static TileDef], s: &Settings, over: Over) -> (Vec<Placed>, bool) {
    let mut g = [[false; COLS as usize]; ROWS as usize];
    let mut out = Vec::with_capacity(tiles.len());
    let mut all = true;
    for &t in tiles {
        let (w, h) = span_with(t, s, over);
        let mut spot = None;
        'find: for r in 0..=ROWS.saturating_sub(h) {
            for c in 0..=COLS.saturating_sub(w) {
                let free = (r..r + h).all(|y| (c..c + w).all(|x| !g[y as usize][x as usize]));
                if free {
                    spot = Some((c, r));
                    break 'find;
                }
            }
        }
        match spot {
            Some((c, r)) => {
                for y in r..r + h {
                    for x in c..c + w {
                        g[y as usize][x as usize] = true;
                    }
                }
                out.push(Placed { tile: t, col: c, row: r, w, h });
            }
            None => all = false,
        }
    }
    (out, all)
}

fn pack(tiles: &[&'static TileDef], s: &Settings) -> (Vec<Placed>, bool) {
    pack_with(tiles, s, None)
}

fn fits(tiles: &[&'static TileDef], s: &Settings) -> bool {
    pack(tiles, s).1
}

/// Whether a page still fits with one tile at a trial size (the resize tag turns amber if not).
pub fn fits_with(tiles: &[&'static TileDef], s: &Settings, over: Over) -> bool {
    pack_with(tiles, s, over).1
}

/// Rows a page actually uses (`rowsUsed`).
pub fn rows_used(page: &[Placed]) -> u8 {
    page.iter().map(|p| p.row + p.h).max().unwrap_or(0)
}

/// Home panel geometry in logical px, shared by the UI markup and the window sizing.
///
/// Compact layout ("D · Akıllı düzen", 2026-12-06): Electron's 76.5 x 64 cells with 8 px gaps,
/// 16/20 px panel padding, a 150 px weather card and a 161 px media column made a 747 x 278
/// window. Text sizes stay; cells, gaps, padding and the side columns shrink, giving 640 x 222
/// for the default three-row grid with the weather card and pinned media.
pub mod geo {
    use super::{COLS, ROWS};

    /// One cell of the pages.
    pub const CELL_W: f32 = 66.0;
    pub const CELL_H: f32 = 50.0;
    /// Between cells, and between the panel's columns.
    pub const GAP: f32 = 6.0;
    /// Panel padding around the grid (left, right, top and bottom).
    pub const PAD: f32 = 12.0;
    /// The weather card left of the pages.
    pub const WEATHER_CARD_W: f32 = 128.0;
    /// The page dots / edit pencil column right of the pages.
    pub const DOTS_W: f32 = 22.0;
    /// Pinned media: two cells wide.
    pub const MEDIA_CARD_W: f32 = 2.0 * CELL_W + GAP;

    /// Width of a page of tiles.
    pub fn pages_w() -> f32 {
        COLS as f32 * CELL_W + (COLS - 1) as f32 * GAP
    }

    /// Height of a page with `rows` rows (1..=ROWS).
    pub fn page_h(rows: u8) -> f32 {
        let r = rows.clamp(1, ROWS) as f32;
        r * CELL_H + (r - 1.0) * GAP
    }

    /// Panel width for the settings that add columns.
    pub fn panel_w(weather: bool, media_pin: bool) -> f32 {
        2.0 * PAD
            + if weather { WEATHER_CARD_W + GAP } else { 0.0 }
            + pages_w()
            + GAP
            + DOTS_W
            + if media_pin { GAP + MEDIA_CARD_W } else { 0.0 }
    }

    /// The panel's base height (`base-h`; the shell adds 6, the dark theme 12 more): padding
    /// above the pages, the pages, and padding below them minus that 6.
    pub fn base_h(rows: u8) -> f32 {
        PAD + page_h(rows) + PAD - 6.0
    }
}

/// app.js `layout()`: the pages and the hidden tiles, cleaned up. Outside edit mode empty pages
/// (other than the first) are dropped; while editing they stay so a page can be emptied and
/// filled again.
fn compute(s: &Settings, edit: bool) -> (Vec<Vec<&'static TileDef>>, Vec<&'static TileDef>) {
    // Without saved pages, `layout()` also starts over with nothing hidden.
    let mut hidden: Vec<&'static TileDef> = Vec::new();
    if s.pages.is_some() {
        for id in &s.hidden {
            if let Some(t) = tile(id)
                && !hidden.contains(&t)
            {
                hidden.push(t);
            }
        }
    }
    let is_hidden = |id: &str| hidden.iter().any(|h| h.id == id);

    let raw: Vec<Vec<&'static TileDef>> = match &s.pages {
        Some(saved) => saved
            .iter()
            .map(|p| p.iter().filter_map(|id| tile(canonical(id))).collect())
            .collect(),
        None => {
            let mut pages = Vec::new();
            let mut cur: Vec<&'static TileDef> = Vec::new();
            // The pinned media tile is taken out before the pages are cut; Electron cut them first,
            // so a new user's first page held one tile and a hole.
            for t in order(s).into_iter().filter(|t| !pinned_out(t.id, s)) {
                cur.push(t);
                if !fits(&cur, s) {
                    cur.pop();
                    pages.push(std::mem::take(&mut cur));
                    cur.push(t);
                }
            }
            pages.push(cur);
            pages
        }
    };

    let mut seen: Vec<&str> = Vec::new();
    let mut pages: Vec<Vec<&'static TileDef>> = raw
        .into_iter()
        .map(|p| {
            p.into_iter()
                .filter(|t| {
                    let keep = !is_hidden(t.id) && !pinned_out(t.id, s) && !seen.contains(&t.id);
                    if keep {
                        seen.push(t.id);
                    }
                    keep
                })
                .collect()
        })
        .collect();

    // Tiles missing from the saved pages (new in this version) go where they fit.
    for t in TILES {
        if seen.contains(&t.id) || is_hidden(t.id) || pinned_out(t.id, s) {
            continue;
        }
        let slot = pages.iter_mut().find(|p| {
            let mut probe = (*p).clone();
            probe.push(t);
            fits(&probe, s)
        });
        match slot {
            Some(p) => p.push(t),
            None => pages.push(vec![t]),
        }
    }

    // Anything that no longer fits (e.g. after a size change) spills onto the next page.
    let mut i = 0;
    while i < pages.len() {
        while pages[i].len() > 1 && !fits(&pages[i], s) {
            let t = pages[i].pop().expect("len > 1");
            if i + 1 == pages.len() {
                pages.push(Vec::new());
            }
            pages[i + 1].insert(0, t);
        }
        i += 1;
    }

    if !edit {
        let mut idx = 0;
        pages.retain(|p| {
            let keep = !p.is_empty() || idx == 0;
            idx += 1;
            keep
        });
    }
    if pages.is_empty() {
        pages.push(Vec::new());
    }
    (pages, hidden)
}

/// Pages of tiles as the home grid shows them (`layout()` outside edit mode), without writing
/// anything back.
pub fn pages(s: &Settings) -> Vec<Vec<&'static TileDef>> {
    compute(s, false).0
}

fn ids(pages: &[Vec<&'static TileDef>]) -> Vec<Vec<String>> {
    pages.iter().map(|p| p.iter().map(|t| t.id.to_string()).collect()).collect()
}

/// `layout()` proper: cleans up the pages and the hidden list and stores both in the settings
/// (edit mode, and once more when it ends). Returns the pages.
pub fn layout(s: &mut Settings, edit: bool) -> Vec<Vec<&'static TileDef>> {
    let (pages, hidden) = compute(s, edit);
    s.pages = Some(ids(&pages));
    s.hidden = hidden.iter().map(|t| t.id.to_string()).collect();
    pages
}

/// Pages with every tile's cell position.
pub fn placed_pages(s: &Settings) -> Vec<Vec<Placed>> {
    pages(s).iter().map(|p| pack(p, s).0).collect()
}

/// The edit board: every page (empty ones too) plus a spare empty page at the end to drop tiles
/// on (vGrid in edit mode). Stores the cleaned-up layout like `layout()` does.
pub fn edit_pages(s: &mut Settings) -> Vec<Vec<Placed>> {
    let mut pages = layout(s, true);
    if pages.last().is_some_and(|p| !p.is_empty()) {
        pages.push(Vec::new());
    }
    pages.iter().map(|p| pack(p, s).0).collect()
}

/// The page `id` is on, if any.
pub fn page_of(s: &Settings, id: &str) -> Option<usize> {
    s.pages.as_ref()?.iter().position(|p| p.iter().any(|x| x == id))
}

/// Pages from the settings as tiles (unknown ids dropped), for the edit operations below; they
/// run after `layout()` so the stored pages are clean already.
fn stored(s: &Settings) -> Vec<Vec<&'static TileDef>> {
    s.pages
        .as_ref()
        .map(|ps| ps.iter().map(|p| p.iter().filter_map(|id| tile(id)).collect()).collect())
        .unwrap_or_default()
}

/// The stored pages as tiles (after `layout()`), for trying out a size on one of them.
pub fn stored_pages(s: &Settings) -> Vec<Vec<&'static TileDef>> {
    stored(s)
}

/// Makes room on page `p`: its last tiles other than `keep` move to the top of the next page
/// (a new page right after it if there is none) until it fits. Returns how many moved.
fn make_room(pages: &mut Vec<Vec<&'static TileDef>>, p: usize, keep: &str, s: &Settings) -> usize {
    let mut moved = 0;
    while !fits(&pages[p], s) {
        let Some(i) = pages[p].iter().rposition(|t| t.id != keep) else { break };
        let other = pages[p].remove(i);
        if p + 1 >= pages.len() {
            pages.insert(p + 1, Vec::new());
        }
        pages[p + 1].insert(0, other);
        moved += 1;
    }
    moved
}

/// app.js `moveTile`: puts tile `id` on page `to`, before tile `before` (or at the end), taking it
/// out of the hidden tray if it was there. A full page passes its last tiles on to the next one;
/// the count is returned ("N kutu sonraki sayfaya geçti").
pub fn move_tile(s: &mut Settings, id: &str, to: usize, before: Option<&str>) -> usize {
    let Some(t) = tile(id) else { return 0 };
    let mut pages: Vec<Vec<&'static TileDef>> =
        stored(s).into_iter().map(|p| p.into_iter().filter(|x| x.id != id).collect()).collect();
    while pages.len() <= to {
        pages.push(Vec::new());
    }
    let tgt = &mut pages[to];
    match before.and_then(|b| tgt.iter().position(|x| x.id == b)) {
        Some(i) => tgt.insert(i, t),
        None => tgt.push(t),
    }
    let moved = make_room(&mut pages, to, id, s);
    s.pages = Some(ids(&pages));
    s.hidden.retain(|h| h != id);
    layout(s, true);
    moved
}

/// app.js `hideTile`: the tile leaves its page for the "Kaldırılanlar" tray.
pub fn hide_tile(s: &mut Settings, id: &str) {
    if tile(id).is_none() {
        return;
    }
    if let Some(ps) = &mut s.pages {
        for p in ps.iter_mut() {
            p.retain(|x| x != id);
        }
    }
    s.hidden.retain(|h| h != id);
    s.hidden.push(id.to_string());
    layout(s, true);
}

/// The end of a resize drag (`startResize` up): stores the span as "WxH" and makes room on the
/// tile's page. Returns how many tiles moved on to the next page.
pub fn resize_tile(s: &mut Settings, id: &str, span: (u8, u8)) -> usize {
    let Some(t) = tile(id) else { return 0 };
    let (mw, mh) = min_span(t);
    let (w, h) = (span.0.clamp(mw, COLS), span.1.clamp(mh, ROWS));
    s.sizes.insert(id.to_string(), format!("{w}x{h}"));
    let mut pages = stored(s);
    let moved = match pages.iter().position(|p| p.iter().any(|x| x.id == id)) {
        Some(p) => make_room(&mut pages, p, id, s),
        None => 0,
    };
    s.pages = Some(ids(&pages));
    layout(s, true);
    moved
}

/// Smallest span a tile can be resized to (`minSpan`).
pub fn min_span_of(id: &str) -> (u8, u8) {
    tile(id).map(min_span).unwrap_or((1, 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn ids(p: &[&TileDef]) -> Vec<&'static str> {
        p.iter().map(|t| t.id).collect()
    }

    #[test]
    fn compact_geometry() {
        assert_eq!(geo::pages_w(), 282.0);
        assert_eq!(geo::page_h(1), 50.0);
        assert_eq!(geo::page_h(3), 162.0);
        assert_eq!(geo::page_h(0), 50.0);
        assert_eq!(geo::page_h(9), 162.0);
        // Default: weather card + pages + dots + pinned media; the window adds 2 x 14 of shadow.
        assert_eq!(geo::panel_w(true, true), 612.0);
        assert_eq!(geo::panel_w(true, true) + 28.0, 640.0);
        assert_eq!(geo::panel_w(false, false), 24.0 + 282.0 + 6.0 + 22.0);
        assert_eq!(geo::panel_w(true, false), 612.0 - 144.0);
        assert_eq!(geo::base_h(3), 180.0);
        assert_eq!(geo::base_h(1), 68.0);
        // Spans: a big tile is two cells and the gap between them.
        assert_eq!(geo::MEDIA_CARD_W, 138.0);
    }

    #[test]
    fn default_layout_fills_its_pages() {
        let s = Settings::default();
        let p = pages(&s);
        assert_eq!(ids(&p[0]), ["timer", "clipboard", "text", "launch", "shot", "shelf"]);
        assert_eq!(ids(&p[1]), ["dnd", "notes", "pick", "calc", "monitor", "settings", "calendar", "start"]);
        assert_eq!(ids(&p[2]), ["qr", "ocr", "translate", "fx", "phonelink", "notifs", "remind", "mixer"]);
        assert_eq!(p.len(), 3);
        let placed = placed_pages(&s);
        let cells = |p: &[Placed]| p.iter().map(|t| t.w * t.h).sum::<u8>();
        assert_eq!((cells(&placed[0]), cells(&placed[1]), cells(&placed[2])), (COLS * ROWS, COLS * ROWS, 2 * COLS));
        // two big tiles on top, small ones below
        let c = |pg: usize, i: usize| (placed[pg][i].col, placed[pg][i].row, placed[pg][i].w, placed[pg][i].h);
        assert_eq!(c(0, 1), (2, 0, 2, 2));
        assert_eq!(c(0, 2), (0, 2, 1, 1));
        assert_eq!(c(1, 6), (0, 2, 2, 1));
    }

    #[test]
    fn saved_pages_hidden_and_unknown_ids() {
        let mut s = Settings::default();
        s.pages = Some(vec![
            vec!["phone".into(), "bogus".into(), "calc".into(), "calc".into()],
            vec![],
            vec!["notes".into()],
        ]);
        s.hidden = vec!["qr".into()];
        let p = pages(&s);
        // phone -> launch, unknown and repeated ids dropped, empty page removed.
        assert_eq!(&ids(&p[0])[..2], ["launch", "calc"]);
        assert!(p.iter().all(|pg| !pg.iter().any(|t| t.id == "qr" || t.id == "media")));
        // Every other tile still appears exactly once.
        let n: usize = p.iter().map(Vec::len).sum();
        assert_eq!(n, TILES.len() - 2);
    }

    #[test]
    fn spans_sizes_and_designs() {
        let mut s = Settings::default();
        let mut sizes = BTreeMap::new();
        sizes.insert("timer".to_string(), "9x9".to_string());
        sizes.insert("dnd".to_string(), "small".to_string());
        sizes.insert("calc".to_string(), "big".to_string()); // not allowed for calc
        s.sizes = sizes;
        let timer = tile("timer").unwrap();
        assert_eq!(span_of(timer, &s), (4, 3));
        assert_eq!(design_for(timer, (4, 3)), Big);
        assert_eq!(span_of(tile("dnd").unwrap(), &s), (1, 1));
        assert_eq!(span_of(tile("calc").unwrap(), &s), (1, 1));
        assert_eq!(design_for(tile("calc").unwrap(), (2, 1)), Wide);
        assert_eq!(design_for(tile("notes").unwrap(), (1, 1)), Small);
        // The timer and the clipboard have a small drawing too; the media tile's smallest is wide.
        for (id, span, design) in [("clipboard", (1, 1), Small), ("timer", (1, 1), Small), ("media", (2, 1), Wide)] {
            s.sizes.insert(id.into(), "1x1".into());
            let t = tile(id).unwrap();
            assert_eq!((span_of(t, &s), min_span_of(id), design_for(t, span)), (span, span, design), "{id}");
        }
    }

    #[test]
    fn unpinned_media_takes_a_cell_and_order_is_respected() {
        let mut s = Settings::default();
        s.media_pin = false;
        s.order = Some(vec!["media".into(), "notifs".into()]);
        let p = pages(&s);
        assert_eq!(&ids(&p[0])[..2], ["media", "notifs"]);
    }

    fn saved(s: &Settings) -> Vec<Vec<String>> {
        s.pages.clone().unwrap()
    }

    #[test]
    fn layout_writes_back_and_keeps_empty_pages_only_while_editing() {
        let mut s = Settings::default();
        let mut p = super::ids(&pages(&s));
        p.insert(1, Vec::new());
        p[2].retain(|id| id != "notes");
        p[2].push("calc".into()); // a repeat
        s.pages = Some(p);
        s.hidden = vec!["notes".into(), "bogus".into(), "notes".into()];
        let p = layout(&mut s, true);
        // The empty page stays while editing; the hidden list is cleaned.
        assert!(p[1].is_empty());
        assert_eq!(s.hidden, ["notes"]);
        assert_eq!(saved(&s).iter().flatten().filter(|id| *id == "calc").count(), 1);
        let p = layout(&mut s, false);
        assert!(p.iter().skip(1).all(|pg| !pg.is_empty()));
        assert!(!saved(&s).iter().flatten().any(|id| id == "notes" || id == "media"));
    }

    #[test]
    fn move_tile_makes_room_on_a_full_page() {
        let mut s = Settings::default();
        layout(&mut s, true);
        // Page 1 (two big tiles + 4 small) is full: a wide tile dropped first pushes the page's
        // last tiles on to the next page.
        let moved = move_tile(&mut s, "start", 0, Some("timer"));
        assert!(moved >= 1);
        let p = saved(&s);
        assert_eq!(p[0][0], "start");
        assert_eq!(p.iter().flatten().filter(|id| *id == "start").count(), 1);
        // Every page still fits.
        for pg in &p {
            let ts: Vec<_> = pg.iter().filter_map(|id| tile(id)).collect();
            assert!(fits(&ts, &s));
        }
        // To a page past the end: a new page.
        let n = p.len();
        move_tile(&mut s, "qr", n, None);
        assert_eq!(saved(&s).last().unwrap(), &vec!["qr".to_string()]);
    }

    #[test]
    fn hide_then_bring_back() {
        let mut s = Settings::default();
        layout(&mut s, true);
        hide_tile(&mut s, "calc");
        assert_eq!(s.hidden, ["calc"]);
        assert!(page_of(&s, "calc").is_none());
        move_tile(&mut s, "calc", 0, None);
        assert!(s.hidden.is_empty());
        assert_eq!(page_of(&s, "calc"), Some(0));
    }

    #[test]
    fn resize_stores_span_and_spills() {
        let mut s = Settings::default();
        layout(&mut s, true);
        // clipboard is 2x2 on the full page 1: growing it to 4x3 leaves room for nothing else.
        let moved = resize_tile(&mut s, "clipboard", (4, 3));
        assert_eq!(s.sizes["clipboard"], "4x3");
        assert_eq!(moved, 5);
        assert_eq!(saved(&s)[0], ["clipboard"]);
        resize_tile(&mut s, "clipboard", (1, 1));
        assert_eq!(s.sizes["clipboard"], "1x1");
        // Never below the tile's smallest drawing.
        resize_tile(&mut s, "media", (1, 1));
        assert_eq!(s.sizes["media"], "2x1");
        // A trial size only checks.
        let pg: Vec<_> = ["timer", "calc"].iter().filter_map(|id| tile(id)).collect();
        assert!(fits_with(&pg, &s, Some(("calc", (2, 1)))));
        assert!(!fits_with(&pg, &s, Some(("calc", (4, 3)))));
    }

    #[test]
    fn edit_board_has_a_spare_page() {
        let mut s = Settings::default();
        let b = edit_pages(&mut s);
        assert!(b.last().unwrap().is_empty());
        assert!(b.len() >= 2 && !b[b.len() - 2].is_empty());
        assert!(s.pages.is_some());
    }
}
