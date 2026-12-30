//! Which of several players the island shows. Windows names one as the current one; the user can
//! take another, and keeps it until something else starts to play: then that one is shown, for
//! Windows often goes on naming the old one while both play.

/// Between two songs a player may say for a moment that it does not play: starting again sooner
/// than this is the same playing.
const GAP_MS: i64 = 2000;

struct Player {
    id: String,
    playing: bool,
    /// When it was last heard playing; `None` for one that never was.
    heard: Option<i64>,
}

#[derive(Default)]
pub struct Players {
    /// In the order they came, so a button does not move under the cursor.
    list: Vec<Player>,
    chosen: Option<String>,
}

impl Players {
    /// The players there are at `at` (ms), each with whether it plays.
    pub fn update(&mut self, now: &[(String, bool)], at: i64) {
        self.list.retain(|p| now.iter().any(|(id, _)| *id == p.id));
        for (id, playing) in now {
            let i = self.list.iter().position(|p| p.id == *id).unwrap_or_else(|| {
                self.list.push(Player { id: id.clone(), playing: false, heard: None });
                self.list.len() - 1
            });
            let p = &mut self.list[i];
            let began = *playing && !p.playing && p.heard.is_none_or(|h| at - h >= GAP_MS);
            if *playing || p.playing {
                p.heard = Some(at);
            }
            p.playing = *playing;
            if began && self.chosen.is_some() {
                self.chosen = Some(id.clone());
            }
        }
        if self.chosen.as_ref().is_some_and(|c| !self.list.iter().any(|p| p.id == *c)) {
            self.chosen = None;
        }
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|p| p.id.as_str())
    }

    /// The user takes the player at `i`.
    pub fn choose(&mut self, i: usize) {
        if let Some(p) = self.list.get(i) {
            self.chosen = Some(p.id.clone());
        }
    }

    /// `None`: the one Windows names.
    pub fn chosen(&self) -> Option<&str> {
        self.chosen.as_deref()
    }
}

/// The Spotify app, from the Store or from spotify.com.
pub fn is_spotify(app: &str) -> bool {
    app.starts_with("SpotifyAB.SpotifyMusic_") || app.eq_ignore_ascii_case("Spotify.exe")
}

/// How browsers say in a tab's name that it is the one with the sound.
const SOUND: [&str; 4] = ["audio playing", "playing audio", "ses çalınıyor", "ses çalıyor"];

/// Pages that play music under a title without the song in it.
const SITES: [&str; 4] = ["youtube music", "spotify", "soundcloud", "deezer"];

/// How well a browser tab or window of this name fits the song that plays; 0: not at all, from 4
/// on it has the song's title.
pub fn tab_fit(name: &str, song: &str) -> u32 {
    let (name, song) = (name.to_lowercase(), song.trim().to_lowercase());
    // YouTube counts its notifications in front of the title: "(3) Song - YouTube".
    let title = name.strip_prefix('(').and_then(|r| r.split_once(") ")).filter(|(n, _)| {
        n.trim_end_matches('+').chars().all(|c| c.is_ascii_digit())
    });
    let title = title.map_or(name.as_str(), |t| t.1);
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    // Whole words only, or a short title would be found in every other one.
    let at = |i: usize| edge(title[..i].chars().next_back()) && edge(title[i + song.len()..].chars().next());
    let hit = title.match_indices(&song).map(|(i, _)| i).find(|i| !song.is_empty() && at(*i));
    let has = |list: &[&str]| u32::from(list.iter().any(|s| name.contains(s)));
    hit.map_or(0, |i| if i == 0 { 5 } else { 4 }) + 2 * has(&SOUND) + has(&SITES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_of_a_song() {
        let fit = |n| tab_fit(n, "Şarkı");
        assert!(fit("(3) Şarkı - YouTube") > fit("Bir Şarkı - YouTube"));
        assert!(fit("Bir Şarkı - YouTube") >= 4);
        assert!(fit("Şarkı | YouTube Music") > fit("Şarkı - Vikipedi"));
        assert!(fit("Şarkı - YouTube - Audio playing") > fit("Şarkı - YouTube Music"));
        assert_eq!(fit("Şarkılar - YouTube"), 0);
        assert!(fit("YouTube Music") > 0 && fit("YouTube Music") < 4);
        assert!(fit("Haberler - Audio playing") > fit("YouTube Music"));
        assert_eq!((tab_fit("Haberler", ""), tab_fit("", "a"), fit("(3) ")), (0, 0, 0));
    }

    #[test]
    fn spotify_itself_only() {
        assert!(is_spotify("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify") && is_spotify("Spotify.exe"));
        assert!(!is_spotify("MSEdge") && !is_spotify("308046B0AF4A39CB"));
    }

    fn now(a: bool, b: bool) -> [(String, bool); 2] {
        [("a".into(), a), ("b".into(), b)]
    }

    #[test]
    fn the_choice_stays_until_another_starts() {
        let mut p = Players::default();
        p.update(&now(true, false), 0);
        assert_eq!(p.chosen(), None);
        p.choose(1);
        // Pausing or playing the chosen one, and what plays on, change nothing.
        p.update(&now(true, true), 1000);
        p.update(&now(true, false), 9000);
        assert_eq!(p.chosen(), Some("b"));
        // The next song of the other one is not a start.
        p.update(&now(false, false), 20_000);
        p.update(&now(true, false), 20_400);
        assert_eq!(p.chosen(), Some("b"));
        p.update(&now(false, false), 30_000);
        p.update(&now(true, false), 40_000);
        assert_eq!(p.chosen(), Some("a"));
    }

    #[test]
    fn a_player_that_comes_or_goes() {
        let mut p = Players::default();
        p.update(&now(true, false), 0);
        p.choose(0);
        let mut three = now(true, false).to_vec();
        three.insert(0, ("c".into(), false));
        p.update(&three, 10);
        assert_eq!(p.ids().collect::<Vec<_>>(), ["a", "b", "c"], "the new one goes last");
        assert_eq!(p.chosen(), Some("a"));
        // It starts right after it came.
        three[0].1 = true;
        p.update(&three, 20);
        assert_eq!(p.chosen(), Some("c"));
        p.choose(0);
        p.update(&three[..1], 30);
        assert_eq!((p.chosen(), p.ids().count()), (None, 1));
        p.choose(5);
        assert_eq!(p.chosen(), None);
    }
}
