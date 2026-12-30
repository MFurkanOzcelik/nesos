//! The volume mixer's list: Windows' audio sessions, one line per program (not in Electron).

use crate::clips::lower_tr;

/// One audio session.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    /// The program's path; [`SYSTEM`] for Windows' own sounds.
    pub key: String,
    pub name: String,
    pub level: f32,
    pub muted: bool,
}

pub const SYSTEM: &str = "";

/// One program, with every session it has open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub key: String,
    pub name: String,
    /// Percent, of the loudest session.
    pub level: u8,
    /// Every session is.
    pub muted: bool,
}

/// Sessions to programs, by name; Windows' own sounds last.
pub fn apps(voices: &[Voice]) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for v in voices {
        let level = crate::closed::volume_pct(v.level);
        match out.iter_mut().find(|a| a.key == v.key) {
            Some(a) => {
                a.level = a.level.max(level);
                a.muted &= v.muted;
            }
            None => out.push(App { key: v.key.clone(), name: v.name.clone(), level, muted: v.muted }),
        }
    }
    out.sort_by_cached_key(|a| (a.key == SYSTEM, lower_tr(&a.name), a.key.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(key: &str, name: &str, level: f32, muted: bool) -> Voice {
        Voice { key: key.into(), name: name.into(), level, muted }
    }

    #[test]
    fn one_line_per_program() {
        let l = apps(&[
            v(SYSTEM, "Sistem sesleri", 1.0, false),
            v("c:\\s.exe", "Spotify", 0.8, false),
            v("c:\\d.exe", "Discord", 0.2, true),
            v("c:\\d.exe", "Discord", 0.456, false),
            v("c:\\x\\d.exe", "Discord", 0.5, true),
        ]);
        let got: Vec<_> = l.iter().map(|a| (a.name.as_str(), a.level, a.muted)).collect();
        assert_eq!(
            got,
            [("Discord", 46, false), ("Discord", 50, true), ("Spotify", 80, false), ("Sistem sesleri", 100, false)]
        );
    }
}
