//! Notes (app.js `vNotes`, `tNotes`): the `notes` key of the state file, `[{ id, text }]`.
//!
//! Not in Electron: `pin` and `at` (last edited, ms) next to them, written only when set, and
//! lines to tick off. Such a line is stored as plain text, `[ ] milk` or `[x] milk`, so a note
//! stays one text that an older version, or the phone, can still read.

use serde_json::{Map, Value};

use crate::clips::{fold_i, lower_tr};

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// `Date.now()` when it was made (the first one is `1`); kept as stored.
    pub id: Value,
    pub text: String,
    pub pinned: bool,
    /// Last edited, 0 = not known (written by an older version).
    pub at: i64,
}

impl Note {
    pub fn new(now: i64) -> Note {
        Note { id: now.into(), text: String::new(), pinned: false, at: now }
    }

    /// The list entry: its first line, or "Adsız" (`text.split('\n')[0] || 'Adsız'`).
    pub fn title(&self) -> &str {
        match self.text.split('\n').next().map(str::trim_end) {
            Some(l) if !l.is_empty() => l,
            _ => crate::say!("Adsız", "Untitled"),
        }
    }

    /// The faint line under the title: how far its list is, or the beginning of the rest, at most
    /// [`PREVIEW_CHARS`] characters (a long note must not cost a long string in the list model).
    pub fn preview(&self) -> String {
        let (done, all) = self.ticks();
        if all > 0 {
            return crate::sayf!("{done} / {all} tamam", "{done} / {all} done");
        }
        let mut out = String::new();
        for l in self.text.split('\n').skip(1).map(str::trim).filter(|l| !l.is_empty()) {
            if !out.is_empty() {
                out.push_str(if out.ends_with(|c: char| c.is_alphanumeric()) { ", " } else { " " });
            }
            out.push_str(l);
            if let Some((cut, _)) = out.char_indices().nth(PREVIEW_CHARS) {
                out.truncate(cut);
                break;
            }
        }
        out
    }

    /// Lines to tick off: how many are done, and how many there are.
    pub fn ticks(&self) -> (usize, usize) {
        self.text.split('\n').skip(1).filter_map(|l| mark(l)).fold((0, 0), |(d, n), m| (d + usize::from(m.0), n + 1))
    }

    /// Nothing but whitespace (or lines to tick off without a word).
    pub fn is_blank(&self) -> bool {
        self.text.split('\n').all(|l| mark(l).map_or(l, |m| m.1).trim().is_empty())
    }

    /// When it was last edited, or made; 0 = not known.
    pub fn when(&self) -> i64 {
        // Older ids are a time too, but the very first note has the id 1.
        if self.at > 0 { self.at } else { self.id.as_i64().filter(|&t| t > 1_000_000_000_000).unwrap_or(0) }
    }

    /// What "Kopyala" puts on the clipboard: the ticks as signs other programs show.
    pub fn plain(&self) -> String {
        let mut out = String::with_capacity(self.text.len());
        for (i, l) in self.text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            match mark(l).filter(|_| i > 0) {
                Some((done, rest)) => {
                    out.push_str(if done { "☑ " } else { "☐ " });
                    out.push_str(rest);
                }
                None => out.push_str(l),
            }
        }
        out
    }
}

/// Characters of a list entry's second line.
pub const PREVIEW_CHARS: usize = 80;

/// The saved notes. Entries without a text string are read with an empty one. Electron made an
/// empty note when there was none; here an empty list stays empty.
pub fn from_state(extra: &Map<String, Value>) -> Vec<Note> {
    match extra.get("notes") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                let o = v.as_object()?;
                Some(Note {
                    id: o.get("id").cloned().unwrap_or(Value::Null),
                    text: o.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                    pinned: o.get("pin").and_then(Value::as_bool).unwrap_or(false),
                    at: o.get("at").and_then(Value::as_i64).unwrap_or(0),
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn to_value(list: &[Note]) -> Value {
    Value::Array(
        list.iter()
            .map(|n| {
                let mut o = Map::new();
                o.insert("id".into(), n.id.clone());
                o.insert("text".into(), n.text.as_str().into());
                if n.pinned {
                    o.insert("pin".into(), true.into());
                }
                if n.at > 0 {
                    o.insert("at".into(), n.at.into());
                }
                Value::Object(o)
            })
            .collect(),
    )
}

/// The tile's line: the first note's first non-blank line (`split('\n').find(l => l.trim())`).
pub fn tile_line(list: &[Note]) -> &str {
    list.first().and_then(|n| n.text.split('\n').find(|l| !l.trim().is_empty())).unwrap_or("")
}

/// Where a note belongs that was just edited, made or (un)pinned: on top, under the pinned ones
/// unless it is one of them. Returns its new place.
pub fn lift(list: &mut Vec<Note>, i: usize) -> usize {
    let n = list.remove(i);
    let to = if n.pinned { 0 } else { list.iter().take_while(|n| n.pinned).count() };
    list.insert(to, n);
    to
}

/// The notes a search shows: every word of it is in the note, whatever the case.
pub fn find(list: &[Note], q: &str) -> Vec<usize> {
    let words: Vec<String> = q.split_whitespace().map(|w| fold_i(&lower_tr(w))).collect();
    (0..list.len())
        .filter(|&i| {
            words.is_empty() || {
                let t = fold_i(&lower_tr(&list[i].text));
                words.iter().all(|w| t.contains(w))
            }
        })
        .collect()
}

// ---- a note as the page shows it: a title, and blocks under it ----

/// Lines that are written in one field: either one line to tick off, or any number of plain ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub todo: bool,
    pub done: bool,
    pub text: String,
}

/// A place in the blocks: which one, and the byte in its text.
pub type Spot = (usize, usize);

/// `[ ] milk`, `[x] milk`, and the signs other programs copy: done, and the rest of the line.
fn mark(l: &str) -> Option<(bool, &str)> {
    let t = l.trim_start();
    let t = t.strip_prefix("- ").filter(|r| r.starts_with('[')).unwrap_or(t);
    for (m, done) in [("[ ]", false), ("[]", false), ("[x]", true), ("[X]", true), ("☐", false), ("☑", true), ("☒", true)] {
        if let Some(r) = t.strip_prefix(m) {
            return match r.strip_prefix(' ') {
                Some(r) => Some((done, r)),
                None => r.is_empty().then_some((done, r)),
            };
        }
    }
    None
}

/// The title and the blocks of a note's text; there is always a block to write in.
pub fn open(text: &str) -> (String, Vec<Block>) {
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    (title.trim_end_matches('\r').to_string(), group(read(body), None).0)
}

/// The other way round.
pub fn close(title: &str, blocks: &[Block]) -> String {
    let mut out = title.replace('\n', " ");
    if matches!(blocks, [b] if !b.todo && b.text.is_empty()) {
        return out;
    }
    for b in blocks {
        out.push('\n');
        if b.todo {
            out.push_str(if b.done { "[x] " } else { "[ ] " });
        }
        out.push_str(&b.text);
    }
    out
}

fn read(body: &str) -> Vec<Block> {
    body.split('\n')
        .map(|l| {
            let l = l.trim_end_matches('\r');
            match mark(l) {
                Some((done, rest)) => Block { todo: true, done, text: rest.to_string() },
                None => Block { text: l.to_string(), ..Block::default() },
            }
        })
        .collect()
}

/// One entry per line, and where `at` is in them.
fn lines(blocks: &[Block], at: Spot) -> (Vec<Block>, Spot) {
    let mut out = Vec::new();
    let mut to = (0, 0);
    for (i, b) in blocks.iter().enumerate() {
        let mut off = 0;
        for l in b.text.split('\n') {
            if i == at.0 && (off..=off + l.len()).contains(&at.1) {
                to = (out.len(), at.1 - off);
            }
            out.push(Block { todo: b.todo, done: b.done, text: l.to_string() });
            off += l.len() + 1;
        }
    }
    (out, to)
}

/// Plain lines that follow each other become one block again.
fn group(lines: Vec<Block>, at: Option<Spot>) -> (Vec<Block>, Spot) {
    let mut out: Vec<Block> = Vec::new();
    let mut to = (0, 0);
    for (i, l) in lines.into_iter().enumerate() {
        let here = at.filter(|a| a.0 == i).map(|a| a.1);
        match out.last_mut().filter(|b| !b.todo && !l.todo) {
            Some(b) => {
                b.text.push('\n');
                let start = b.text.len();
                b.text.push_str(&l.text);
                if let Some(c) = here {
                    to = (out.len() - 1, start + c);
                }
            }
            None => {
                if let Some(c) = here {
                    to = (out.len(), c);
                }
                out.push(l);
            }
        }
    }
    if out.is_empty() {
        out.push(Block::default());
    }
    (out, to)
}

/// A field was typed or pasted in. Where the text no longer fits its block (several lines in one to
/// tick off, or a `[ ] ` written by hand) the blocks are made anew and the caret's place is
/// returned; otherwise the field goes on as it is.
pub fn typed(blocks: &mut Vec<Block>, i: usize, text: &str, caret: usize) -> Option<Spot> {
    let b = blocks.get_mut(i)?;
    b.text = text.to_string();
    let todo = b.todo;
    let split = if todo { text.contains('\n') } else { text.split('\n').any(|l| mark(l).is_some()) };
    if !split {
        return None;
    }
    let (mut ls, mut at) = lines(blocks, (i, caret));
    for (n, l) in ls.iter_mut().enumerate() {
        if let Some((done, rest)) = mark(&l.text) {
            let cut = l.text.len() - rest.len();
            if at.0 == n {
                at.1 = at.1.saturating_sub(cut);
            }
            *l = Block { todo: true, done, text: rest.to_string() };
        }
    }
    let (b, at) = group(ls, Some(at));
    *blocks = b;
    Some(at)
}

/// Enter in a line to tick off: the next one; in an empty one the list ends.
pub fn enter(blocks: &mut Vec<Block>, at: Spot) -> Spot {
    let (mut ls, (n, c)) = lines(blocks, at);
    let Some(l) = ls.get_mut(n) else { return at };
    let to = if l.todo && l.text.trim().is_empty() {
        *l = Block::default();
        (n, 0)
    } else {
        let c = if l.text.is_char_boundary(c) { c } else { l.text.len() };
        let rest = l.text.split_off(c);
        let todo = l.todo;
        ls.insert(n + 1, Block { todo, done: false, text: rest });
        (n + 1, 0)
    };
    let (b, to) = group(ls, Some(to));
    *blocks = b;
    to
}

/// Backspace at the beginning of a block. `None`: there is nothing before it but the title, and
/// the first line goes there (`title` gets it).
pub fn back(blocks: &mut Vec<Block>, i: usize, title: &mut String) -> Option<Spot> {
    let (mut ls, (n, _)) = lines(blocks, (i, 0));
    let mut to = None;
    if ls.get(n)?.todo {
        ls[n] = Block { text: std::mem::take(&mut ls[n].text), ..Block::default() };
        to = Some((n, 0));
    } else if n > 0 {
        let l = ls.remove(n);
        let c = ls[n - 1].text.len();
        ls[n - 1].text.push_str(&l.text);
        to = Some((n - 1, c));
    } else {
        title.push_str(&ls.remove(0).text);
    }
    let (b, at) = group(ls, to);
    *blocks = b;
    to.map(|_| at)
}

/// The line at `at` becomes one to tick off, or a plain one again.
pub fn toggle(blocks: &mut Vec<Block>, at: Spot) -> Spot {
    let (mut ls, to) = lines(blocks, at);
    if let Some(l) = ls.get_mut(to.0) {
        l.todo = !l.todo;
        l.done = false;
    }
    let (b, to) = group(ls, Some(to));
    *blocks = b;
    to
}

/// Somewhere to go on writing under a list: a plain line at the end, unless there is one.
pub fn tail(blocks: &mut Vec<Block>) -> Spot {
    if blocks.last().is_none_or(|b| b.todo) {
        blocks.push(Block::default());
    }
    let i = blocks.len() - 1;
    (i, blocks[i].text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn note(t: &str) -> Note {
        Note { text: t.into(), ..Note::new(1) }
    }

    #[test]
    fn read_write_and_labels() {
        let Value::Object(m) = json!({"notes": [{"id": 5, "text": "\n  \nikinci satır\nson"}, {"id": 6}, 3]}) else {
            unreachable!()
        };
        let l = from_state(&m);
        assert_eq!(l.len(), 2);
        assert_eq!(tile_line(&l), "ikinci satır");
        assert_eq!(l[0].title(), "Adsız");
        assert_eq!(l[1].text, "");
        // an untouched note is written back as it was
        assert_eq!(to_value(&l)[1], json!({"id": 6, "text": ""}));
        assert!(from_state(&Map::new()).is_empty());
        assert_eq!(note("Başlık\ngövde").title(), "Başlık");

        let v = json!([{"id": 7, "text": "a", "pin": true, "at": 9}]);
        let Value::Object(m) = json!({ "notes": v }) else { unreachable!() };
        let l = from_state(&m);
        assert!(l[0].pinned && l[0].when() == 9);
        assert_eq!(to_value(&l), v);
        let old = Note { id: 1_700_000_000_000i64.into(), at: 0, ..note("") };
        assert_eq!(old.when(), 1_700_000_000_000);
        assert_eq!(Note { id: 1.into(), at: 0, ..old }.when(), 0);
    }

    #[test]
    fn second_lines() {
        assert_eq!(note("Alışveriş\r\nsüt  \n\n  \nekmek.\nyumurta").preview(), "süt, ekmek. yumurta");
        assert_eq!(note("Tek satır").preview(), "");
        assert_eq!(note("b\n[x] süt\n[ ] ekmek\nnot").preview(), "1 / 2 tamam");
        // long lines are cut on a character boundary
        let long = format!("b\n{}", "ğ".repeat(PREVIEW_CHARS + 20));
        assert_eq!(note(&long).preview().chars().count(), PREVIEW_CHARS);
        assert!(note(" \n\t\n[ ] \n").is_blank());
        assert!(!note("\nx").is_blank());
        assert_eq!(note("a\n[x] b\nc").plain(), "a\n☑ b\nc");
    }

    #[test]
    fn places_and_search() {
        let mut l: Vec<Note> = ["a", "b", "IŞIK listesi"].iter().map(|t| note(t)).collect();
        assert_eq!(lift(&mut l, 2), 0);
        l[2].pinned = true;
        assert_eq!(lift(&mut l, 2), 0);
        assert_eq!(l[0].text, "b");
        assert_eq!(lift(&mut l, 2), 1); // never above a pinned one
        assert_eq!(find(&l, "ışık LİST"), [2]);
        assert_eq!(find(&l, " ").len(), 3);
        assert!(find(&l, "yok").is_empty());
    }

    fn b(t: &str) -> Vec<Block> {
        open(&format!("t\n{t}")).1
    }

    #[test]
    fn blocks_round_trip() {
        for t in ["", "tek", "a\nb\n\nc", "a\n[ ] b\n[x] c\nson\nsatır", "a\n[ ] b\n", "\n[x] "] {
            let (title, blocks) = open(t);
            assert_eq!(close(&title, &blocks), t, "{t:?}");
        }
        assert_eq!(b("bir\niki\n[ ] üç").len(), 2);
        assert_eq!(b("- [X] a\n☐ b"), b("[x] a\n[ ] b"));
        // a bracket that is no box stays text
        assert!(b("[1] kaynak\n[x]y").iter().all(|b| !b.todo));
    }

    #[test]
    fn writing_in_blocks() {
        // Enter: the next box, and out of the list from an empty one
        let mut l = b("[x] süt ekmek");
        assert_eq!(enter(&mut l, (0, 5)), (1, 0));
        assert_eq!(l, b("[x] süt \n[ ] ekmek"));
        let mut l = b("[ ] a\n[ ] \nson");
        assert_eq!(enter(&mut l, (1, 0)), (1, 0));
        assert_eq!(l, b("[ ] a\n\nson"));

        // Backspace: first the box goes, then the line joins the one above, then the title
        let mut title = "t".to_string();
        let mut l = b("[ ] a\n[ ] b\nc");
        assert_eq!(back(&mut l, 1, &mut title), Some((1, 0)));
        assert_eq!(l, b("[ ] a\nb\nc"));
        assert_eq!(back(&mut l, 1, &mut title), Some((0, 1)));
        assert_eq!(l, b("[ ] ab\nc"));
        let mut l = b("x\ny");
        assert_eq!(back(&mut l, 0, &mut title), None);
        assert_eq!((title.as_str(), &l), ("tx", &b("y")));

        // the button: one line out of several, and back
        let mut l = b("a\nbç\nc");
        let at = toggle(&mut l, (0, 3));
        assert_eq!((at, &l), ((1, 1), &b("a\n[ ] bç\nc")));
        assert_eq!(toggle(&mut l, at), (0, 3));
        assert_eq!(l, b("a\nbç\nc"));

        // typing: nothing to rearrange, a box written by hand, a list pasted into one
        let mut l = b("a");
        assert_eq!(typed(&mut l, 0, "ab", 2), None);
        assert_eq!(typed(&mut l, 0, "ab\n[] ", 6), Some((1, 0)));
        assert_eq!(l, b("ab\n[ ] "));
        assert_eq!(typed(&mut l, 1, "x\ny", 3), Some((2, 1)));
        assert_eq!(l, b("ab\n[ ] x\n[ ] y"));
        assert_eq!(tail(&mut l), (3, 0));
        assert_eq!(tail(&mut l), (3, 0));
    }
}
