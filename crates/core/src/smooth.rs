//! What Nesos reads from the Smooth shell (github.com/fursonek/smooth) when both are installed:
//! which messages it already shows itself, and its Do Not Disturb. Its look is only read once, for
//! those who had the island follow it (`adopt`).
//!
//! Only reads `%LOCALAPPDATA%\Smooth\config.toml`; the file is Smooth's own and is never written.
//! It also holds personal fields (name, town, accounts): only the keys below are ever looked at.
//! A small reader instead of a TOML crate: these are plain `key = value` lines, and anything
//! unexpected falls back to Smooth's own default, which is what Smooth does too.

use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq)]
pub struct Smooth {
    /// Smooth takes the volume keys and shows the volume itself.
    pub volume: bool,
    /// It shows notifications, and screenshots, in its pill.
    pub notifs: bool,
    pub shots: bool,
    /// Its own Do Not Disturb.
    pub quiet: bool,
}

impl Default for Smooth {
    fn default() -> Self {
        Smooth { volume: true, notifs: true, shots: true, quiet: false }
    }
}

/// The `section`, `key` and `value` of every line that has them.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut section = "";
    text.lines().map(str::trim).filter_map(move |line| {
        if let Some(name) = line.strip_prefix('[') {
            section = name.trim_end_matches(']');
            return None;
        }
        let (key, value) = line.split_once('=')?;
        Some((section, key.trim(), value.trim().trim_matches('"')))
    })
}

impl Smooth {
    pub fn parse(text: &str) -> Smooth {
        let mut s = Smooth::default();
        for (section, key, v) in entries(text) {
            let on = |default: bool| v.parse().unwrap_or(default);
            match (section, key) {
                ("general", "media_keys") => s.volume = on(true),
                ("alerts", "in_pill") => s.notifs = on(true),
                ("alerts", "shots") => s.shots = on(true),
                ("alerts", "do_not_disturb") => s.quiet = on(false),
                _ => {}
            }
        }
        s
    }
}

/// Up to 1.4.0 the island could follow Smooth's look. Writes that look into our own settings, each
/// value to the nearest one we have, so that nobody's island changes with the update.
pub fn adopt(text: &str, s: &mut Settings) {
    // Smooth's defaults, for the keys its file leaves out.
    s.theme = "dark".into();
    s.accent_mode = "wallpaper".into();
    s.island_size = "normal".into();
    let (mut solid, mut tint) = (false, 0.62f32);
    let (mut calm, mut speed) = (false, "normal");
    for (section, key, v) in entries(text) {
        match (section, key) {
            ("look", "theme") if matches!(v, "light" | "auto") => s.theme = v.into(),
            ("look", "accent") if v == "windows" => s.accent_mode = "windows".into(),
            ("look", "accent") => {
                if let Some(c) = hex(v) {
                    s.accent_mode = "custom".into();
                    s.accent = format!("#{c:06x}");
                }
            }
            ("look", "glass") => solid = v == "solid",
            ("look", "tint") => tint = v.parse().ok().filter(|t: &f32| t.is_finite()).unwrap_or(tint),
            ("look", "style") => calm = v == "calm",
            ("look", "speed") => speed = v,
            ("general", "size") if crate::look::SIZES.contains(&v) => s.island_size = v.into(),
            _ => {}
        }
    }
    s.glass = if solid { "solid" } else { "live" }.into();
    s.transparency = crate::look::transparency(tint);
    s.motion_style = if calm { "calm" } else { "springy" }.into();
    s.motion_speed = if crate::look::SPEEDS.contains(&speed) { speed } else { "normal" }.into();
}

fn hex(v: &str) -> Option<u32> {
    let h = v.trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adopted(text: &str) -> Settings {
        let mut s = Settings::default();
        adopt(text, &mut s);
        s
    }

    #[test]
    fn reads_the_duties() {
        let s = Smooth::parse(
            "[general]\r\nmedia_keys = false\r\n\r\n[alerts]\r\ndo_not_disturb = true\r\nin_pill = true\r\nshots = false\r\n",
        );
        assert_eq!((s.volume, s.notifs, s.shots, s.quiet), (false, true, false, true));
    }

    #[test]
    fn the_followed_look_becomes_our_own() {
        let s = adopted(
            "[general]\r\nsize = \"large\"\r\n[look]\r\ntheme = \"light\"\r\nglass = \"wallpaper\"\r\ntint = 0.6976197\r\n\
             accent = \"windows\"\r\nstyle = \"springy\"\r\nspeed = \"snappy\"\r\n",
        );
        assert_eq!((s.theme.as_str(), s.accent_mode.as_str(), s.island_size.as_str()), ("light", "windows", "large"));
        assert_eq!((s.glass.as_str(), s.transparency), ("live", 76));
        assert_eq!((s.motion_style.as_str(), s.motion_speed.as_str()), ("springy", "snappy"));
        let s = adopted("[look]\nglass = \"solid\"\naccent = \"#3366FF\"\nstyle = \"calm\"\nspeed = \"snappy\"\n");
        assert_eq!((s.accent_mode.as_str(), s.accent.as_str()), ("custom", "#3366ff"));
        assert_eq!((s.glass.as_str(), s.motion_style.as_str(), s.motion_speed.as_str()), ("solid", "calm", "snappy"));
    }

    #[test]
    fn falls_back_like_smooth_does() {
        assert_eq!(Smooth::parse(""), Smooth::default());
        let s = adopted("[general]\nsize = \"odd\"\n[look]\ntint = nan\naccent = \"red\"\nspeed = \"odd\"\n[look\ntheme\n");
        assert_eq!(s, adopted(""));
        assert_eq!((s.theme.as_str(), s.accent_mode.as_str(), s.island_size.as_str()), ("dark", "wallpaper", "normal"));
        assert_eq!((s.glass.as_str(), s.transparency, s.motion_speed.as_str()), ("live", 100, "normal"));
        assert_eq!(adopted("[look]\ntint = 9.0").transparency, 0);
    }

    #[test]
    fn a_key_counts_only_in_its_own_section() {
        // [bar] and others may reuse a name
        assert_eq!(Smooth::parse("[bar]\nshots = false\n"), Smooth::default());
        assert_eq!(adopted("[bar]\ntheme = \"light\"\n").theme, "dark");
    }
}
