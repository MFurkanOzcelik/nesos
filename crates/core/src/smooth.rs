//! What Nesos takes from the Smooth shell (github.com/fursonek/smooth) when both are installed:
//! its look, and which messages it already shows itself.
//!
//! Only reads `%LOCALAPPDATA%\Smooth\config.toml`; the file is Smooth's own and is never written.
//! It also holds personal fields (name, town, accounts): only the keys below are ever looked at.
//! A small reader instead of a TOML crate: these are plain `key = value` lines, and anything
//! unexpected falls back to Smooth's own default, which is what Smooth does too.

/// Where the accent comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    Wallpaper,
    Windows,
    Custom(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Smooth {
    /// "auto" | "dark" | "light", as in our own settings.
    pub theme: &'static str,
    pub accent: Accent,
    /// See-through at all (live or wallpaper glass).
    pub glass: bool,
    /// Share of the tint over the blur.
    pub tint: f32,
    pub springy: bool,
    /// Motion speed factor.
    pub speed: f32,
    /// Size of everything it draws, on top of Windows' own scale.
    pub size: f64,
    /// Smooth takes the volume keys and shows the volume itself.
    pub volume: bool,
    /// It shows notifications, and screenshots, in its pill.
    pub notifs: bool,
    pub shots: bool,
    /// Its own Do Not Disturb.
    pub quiet: bool,
    /// The sound bars take the cover's colour.
    pub album_colour: bool,
    /// Titles too long for the pill slide past.
    pub marquee: bool,
}

impl Default for Smooth {
    fn default() -> Self {
        Smooth {
            theme: "dark",
            accent: Accent::Wallpaper,
            glass: true,
            tint: 0.62,
            springy: true,
            speed: 1.0,
            size: 1.0,
            volume: true,
            notifs: true,
            shots: true,
            quiet: false,
            album_colour: true,
            marquee: true,
        }
    }
}

impl Smooth {
    pub fn parse(text: &str) -> Smooth {
        let mut s = Smooth::default();
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[') {
                section = name.trim_end_matches(']');
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let v = value.trim().trim_matches('"');
            let on = |default: bool| v.parse().unwrap_or(default);
            match (section, key.trim()) {
                ("look", "theme") => {
                    s.theme = match v {
                        "light" => "light",
                        "auto" => "auto",
                        _ => "dark",
                    }
                }
                ("look", "accent") => {
                    s.accent = match v {
                        "windows" => Accent::Windows,
                        _ => hex(v).map_or(Accent::Wallpaper, Accent::Custom),
                    }
                }
                ("look", "glass") => s.glass = v != "solid",
                ("look", "tint") => {
                    s.tint = v.parse().ok().filter(|t: &f32| t.is_finite()).map_or(s.tint, |t| t.clamp(0.3, 0.95))
                }
                ("look", "style") => s.springy = v != "calm",
                ("look", "speed") => {
                    s.speed = match v {
                        "relaxed" => 0.72,
                        "snappy" => 1.4,
                        _ => 1.0,
                    }
                }
                ("look", "album_colour") => s.album_colour = on(true),
                ("look", "marquee") => s.marquee = on(true),
                ("general", "size") => s.size = size_factor(v),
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

/// The names of the sizes, smallest first; our own setting uses Smooth's steps, so that following
/// it or not never changes what can be picked.
pub const SIZES: [&str; 4] = ["small", "normal", "large", "larger"];

/// What a size's name means; anything else is the normal size.
pub fn size_factor(name: &str) -> f64 {
    match name {
        "small" => 0.88,
        "large" => 1.14,
        "larger" => 1.3,
        _ => 1.0,
    }
}

/// The name of a size `size_factor` gave.
pub fn size_name(factor: f64) -> &'static str {
    SIZES.into_iter().find(|n| size_factor(n) == factor).unwrap_or("normal")
}

fn hex(v: &str) -> Option<u32> {
    let h = v.trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_look_and_the_duties() {
        let s = Smooth::parse(
            "[general]\r\nsize = \"small\"\r\nmedia_keys = false\r\n\r\n[look]\r\ntheme = \"light\"\r\nglass = \"wallpaper\"\r\ntint = 0.6976197\r\n\
             accent = \"windows\"\r\nstyle = \"calm\"\r\nspeed = \"snappy\"\r\nmarquee = false\r\nalbum_colour = false\r\n\r\n[alerts]\r\ndo_not_disturb = true\r\nin_pill = true\r\nshots = false\r\n",
        );
        assert_eq!((s.theme, s.accent, s.glass, s.springy, s.speed), ("light", Accent::Windows, true, false, 1.4));
        assert!((s.tint - 0.6976).abs() < 0.001);
        assert_eq!((s.volume, s.notifs, s.shots, s.quiet), (false, true, false, true));
        assert_eq!((s.album_colour, s.marquee, s.size), (false, false, 0.88));
    }

    #[test]
    fn sizes_have_a_name_each() {
        for n in SIZES {
            assert_eq!(size_name(size_factor(n)), n);
        }
        assert_eq!(size_factor("odd"), 1.0);
    }

    #[test]
    fn falls_back_like_smooth_does() {
        assert_eq!(Smooth::parse(""), Smooth::default());
        let s = Smooth::parse("[general]\nsize = \"odd\"\n[look]\ntint = 9.0\naccent = \"#3366ff\"\nspeed = \"odd\"\n[look\ntheme\n");
        assert_eq!((s.tint, s.accent, s.speed, s.size), (0.95, Accent::Custom(0x3366ff), 1.0, 1.0));
        assert_eq!(Smooth::parse("[look]\ntint = nan\naccent = \"red\"").accent, Accent::Wallpaper);
        assert_eq!(Smooth::parse("[look]\ntint = nan").tint, 0.62);
    }

    #[test]
    fn a_key_counts_only_in_its_own_section() {
        // [bar] and others may reuse a name
        assert_eq!(Smooth::parse("[bar]\ntheme = \"light\"\nshots = false\n"), Smooth::default());
    }
}
