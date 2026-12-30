//! Notes (app.js `vNotes`, `tNotes`): the `notes` key of the state file, `[{ id, text }]`.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// `Date.now()` when it was made (the first one is `1`); kept as stored.
    pub id: Value,
    pub text: String,
}

impl Note {
    pub fn new(now: i64) -> Note {
        Note { id: now.into(), text: String::new() }
    }

    /// The list entry: its first line, or "Adsız" (`text.split('\n')[0] || 'Adsız'`).
    pub fn title(&self) -> &str {
        match self.text.split('\n').next() {
            Some(l) if !l.is_empty() => l,
            _ => crate::say!("Adsız", "Untitled"),
        }
    }

    /// The grid card's faint lines under the title: the next non-blank lines, at most
    /// `PREVIEW_LINES` of them, each cut at `PREVIEW_CHARS` characters. The card shows only a few
    /// lines, so a long note must not cost a long string in the list model.
    pub fn preview(&self) -> String {
        let mut out = String::new();
        let lines = self.text.split('\n').skip(1).map(|l| l.trim_end()).filter(|l| !l.trim().is_empty());
        for (i, l) in lines.take(PREVIEW_LINES).enumerate() {
            if i > 0 {
                out.push('\n');
            }
            match l.char_indices().nth(PREVIEW_CHARS) {
                Some((cut, _)) => out.push_str(&l[..cut]),
                None => out.push_str(l),
            }
        }
        out
    }

    /// Nothing but whitespace: the card reads as an empty note.
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// Lines and characters per line a grid card's preview keeps (see [`Note::preview`]).
pub const PREVIEW_LINES: usize = 3;
pub const PREVIEW_CHARS: usize = 160;

/// `S.notes && S.notes.length ? S.notes : [{ id: 1, text: '' }]`. Entries without a text string
/// are read with an empty one.
pub fn from_state(extra: &Map<String, Value>) -> Vec<Note> {
    let mut out: Vec<Note> = match extra.get("notes") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| {
                let o = v.as_object()?;
                Some(Note {
                    id: o.get("id").cloned().unwrap_or(Value::Null),
                    text: o.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    if out.is_empty() {
        out.push(Note { id: 1.into(), text: String::new() });
    }
    out
}

pub fn to_value(list: &[Note]) -> Value {
    Value::Array(
        list.iter()
            .map(|n| {
                let mut o = Map::new();
                o.insert("id".into(), n.id.clone());
                o.insert("text".into(), n.text.as_str().into());
                Value::Object(o)
            })
            .collect(),
    )
}

/// The tile's line: the first note's first non-blank line (`split('\n').find(l => l.trim())`).
pub fn tile_line(list: &[Note]) -> &str {
    list.first().and_then(|n| n.text.split('\n').find(|l| !l.trim().is_empty())).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert_eq!(to_value(&l)[1], json!({"id": 6, "text": ""}));
        let empty = from_state(&Map::new());
        assert_eq!(to_value(&empty), json!([{"id": 1, "text": ""}]));
        assert_eq!(Note { id: 1.into(), text: "Başlık\ngövde".into() }.title(), "Başlık");
    }

    fn note(t: &str) -> Note {
        Note { id: 1.into(), text: t.into() }
    }

    #[test]
    fn preview_lines() {
        // the title line is not repeated; blank lines and trailing spaces/CR are skipped
        assert_eq!(note("Alışveriş\r\nsüt  \n\n  \nekmek\nyumurta\nçay").preview(), "süt\nekmek\nyumurta");
        assert_eq!(note("Tek satır").preview(), "");
        assert_eq!(note("").preview(), "");
        // a blank first line still makes the title "Adsız" and the rest the preview
        let n = note("\n  \nikinci satır");
        assert_eq!((n.title(), n.preview().as_str()), ("Adsız", "ikinci satır"));
        // long lines are cut on a character boundary
        let long = format!("b\n{}", "ğ".repeat(PREVIEW_CHARS + 20));
        assert_eq!(note(&long).preview().chars().count(), PREVIEW_CHARS);
        assert!(note(" \n\t\n").is_blank());
        assert!(!note("\nx").is_blank());
    }
}
