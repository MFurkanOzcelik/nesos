//! The steps of the look settings: how large the island is drawn, how much shows through its
//! glass, and how it moves. The numbers began as the Smooth shell's; they are Nesos' own now and
//! nothing outside decides them.

/// `islandSize`, smallest first.
pub const SIZES: [&str; 4] = ["small", "normal", "large", "larger"];
/// `glass`: what shows through the panel: the windows behind it, only the wallpaper (calmer, it
/// does not change with them), or nothing.
pub const GLASS: [&str; 3] = ["live", "wallpaper", "solid"];
/// `motionStyle`: whether movement overshoots a little.
pub const STYLES: [&str; 2] = ["springy", "calm"];
/// `motionSpeed`, slowest first.
pub const SPEEDS: [&str; 3] = ["relaxed", "normal", "snappy"];
/// Accent colours offered next to the ones taken from Windows and the wallpaper; the first is
/// Nesos' own.
pub const ACCENTS: [u32; 8] =
    [0xf08a24, 0xfacc15, 0x4ade80, 0x2dd4bf, 0x7aa2f7, 0xa78bfa, 0xf472b6, 0xfb7185];
/// `border`: the thin line around the island and its panels.
pub const BORDERS: [&str; 3] = ["off", "normal", "clear"];
/// `transparency` (percent) of a new island.
pub const TRANSPARENCY: u8 = 75;

/// What a size's name means, on top of Windows' own scale; anything else is the normal size.
pub fn size_factor(name: &str) -> f64 {
    match name {
        "small" => 0.88,
        "large" => 1.14,
        "larger" => 1.3,
        _ => 1.0,
    }
}

/// The panel's tint over the blur at 0 % and at 100 % `transparency`. 0.62 is as thin as light text
/// over a white window allows.
const TINT: (f32, f32) = (0.95, 0.62);

/// Share of the panel's tint over the blur.
pub fn glass_tint(transparency: u8, dark: bool) -> f32 {
    let t = TINT.0 + (TINT.1 - TINT.0) * f32::from(transparency.min(100)) / 100.0;
    // White glass needs more body than black, or a dark window makes it look dirty and the text on
    // it hard to read (accent::LIGHT_GLASS is the darkest it may get).
    if dark { t } else { 1.0 - (1.0 - t) * 0.42 }
}

/// The `transparency` that gives a dark panel this tint, or the nearest there is.
pub fn transparency(tint: f32) -> u8 {
    ((TINT.0 - tint) / (TINT.0 - TINT.1) * 100.0).round().clamp(0.0, 100.0) as u8
}

/// The line around the glass: its colour, and how much of it there is at the top and the bottom.
pub fn border(name: &str, dark: bool) -> (u32, f32, f32) {
    match (name, dark) {
        ("off", _) => (0xffffff, 0.0, 0.0),
        ("clear", true) => (0xffffff, 0.45, 0.27),
        // White on light glass can be no clearer than it is.
        ("clear", false) => (0x000000, 0.30, 0.18),
        (_, true) => (0xffffff, 0.16, 0.048),
        (_, false) => (0xffffff, 0.70, 0.21),
    }
}

pub fn speed_factor(name: &str) -> f32 {
    match name {
        "relaxed" => 0.72,
        "snappy" => 1.4,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_names_mean_normal() {
        assert_eq!(size_factor("odd"), size_factor("normal"));
        assert_eq!(speed_factor("odd"), speed_factor("normal"));
        assert_eq!(border("odd", true), border("normal", true));
    }

    #[test]
    fn steps_go_one_way() {
        assert!(SIZES.windows(2).all(|w| size_factor(w[0]) < size_factor(w[1])));
        assert!(SPEEDS.windows(2).all(|w| speed_factor(w[0]) < speed_factor(w[1])));
        for dark in [true, false] {
            assert!((0..100).all(|t| glass_tint(t, dark) > glass_tint(t + 1, dark)));
            assert_eq!(glass_tint(100, dark), glass_tint(255, dark));
        }
    }

    #[test]
    fn borders_get_clearer() {
        for dark in [true, false] {
            let [off, normal, clear] = BORDERS.map(|b| border(b, dark));
            assert!(off.1 == 0.0 && off.2 == 0.0);
            assert!(normal.2 > 0.0 && clear.2 > 0.0 && normal != clear);
        }
    }

    #[test]
    fn a_tint_finds_its_transparency() {
        assert!((0..=100).all(|t| transparency(glass_tint(t, true)) == t));
        assert_eq!((transparency(0.3), transparency(2.0), transparency(f32::NAN)), (100, 0, 0));
    }

    #[test]
    fn light_glass_stays_as_light_as_the_text_colours_expect() {
        // Its darkest place is the top of the panel (accent::panel_tint, a grey accent) over black.
        let (top, _) = crate::accent::panel_tint(0x808080, false);
        let floor = crate::accent::LIGHT_GLASS & 0xff00;
        let seen = (top >> 8 & 0xff) as f32 * glass_tint(100, false);
        assert!(seen >= (floor >> 8) as f32, "{seen}");
    }
}
