//! Song search through Spotify: what its answers mean, without the network (adacik-net) or the
//! page (adacik-ui). Not in Electron.
//!
//! The user registers a free app of their own at Spotify and gives us its public client ID, so
//! there is no secret of ours in the program and no account of ours in between.

use serde_json::{Map, Value, json};
use crate::say;

/// State file key: `{ client, token }`; `token` is encrypted by Windows for this user.
pub const KEY: &str = "spotify";
/// What the user registers at Spotify. For a loopback address Spotify accepts any port at
/// sign-in as long as the path is the same, so a free one is taken then.
pub const REDIRECT: &str = "http://127.0.0.1:8321/callback";
pub const CALLBACK_PATH: &str = "/callback";
/// Shorter queries find everything and nothing, and requests are counted.
pub const MIN_QUERY: usize = 2;

/// The stored connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub client: String,
    /// The sealed refresh token, base64.
    pub token: String,
}

impl Link {
    pub fn from_state(extra: &Map<String, Value>) -> Option<Link> {
        let o = extra.get(KEY)?.as_object()?;
        let text = |k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        Some(Link { client: client_id(&text("client")?)?, token: text("token")? })
    }

    pub fn value(&self) -> Value {
        json!({ "client": self.client, "token": self.token })
    }
}

/// The client ID in what was pasted: 32 hex digits.
pub fn client_id(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    pub uri: String,
    /// Its album: played from there, the music goes on after the song.
    pub album: String,
    pub name: String,
    pub by: String,
    pub ms: i64,
    /// Address of a small cover ("" without one).
    pub cover: String,
}

/// Why something did not work, as the island says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The permission was withdrawn or ran out.
    Login,
    /// The user connected before the island asked for this permission.
    Scope,
    Premium,
    /// The account may not use this app registration, or the app lacks the Web API.
    Denied,
    /// Too many requests.
    Busy,
    Offline,
    /// No Spotify to play on, and it could not be started.
    NoPlayer,
    /// Something can only be queued behind a playing song.
    Idle,
    Other,
}

impl Fault {
    pub fn text(self) -> &'static str {
        match self {
            Fault::Login => say!("Spotify bağlantısı sona ermiş, Ayarlar’dan yeniden bağla", "The Spotify connection has ended, connect again in Settings"),
            Fault::Scope => say!("Sırayı görmek için Spotify’dan bir izin daha gerekiyor", "Spotify needs one more permission to show the queue"),
            Fault::Premium => say!("Bu hesapta Spotify Premium yok", "This account has no Spotify Premium"),
            Fault::Denied => say!("Spotify bu uygulama kaydına izin vermedi", "Spotify refused this app registration"),
            Fault::Busy => say!("Spotify’ın istek sınırına ulaşıldı, biraz sonra dene", "Spotify’s request limit is reached, try again shortly"),
            Fault::Offline => say!("Spotify’a ulaşılamadı", "Could not reach Spotify"),
            Fault::NoPlayer => say!("Spotify uygulaması bulunamadı", "The Spotify app was not found"),
            Fault::Idle => say!("Sıraya eklemek için önce bir şarkı başlat", "Start a song first to add to the queue"),
            Fault::Other => say!("Spotify isteği tamamlamadı", "Spotify did not complete the request"),
        }
    }

    /// What an answer of the Web API means; `None` for success.
    pub fn of(status: u32, body: &Value) -> Option<Fault> {
        let reason = body["error"]["reason"].as_str().unwrap_or("");
        let says = body["error"]["message"].as_str().unwrap_or("").to_ascii_lowercase();
        match status {
            200..=299 => None,
            401 => Some(Fault::Login),
            403 if reason == "PREMIUM_REQUIRED" || says.contains("premium") => Some(Fault::Premium),
            // "Restriction violated" and its like are about the player, not the account.
            403 if !reason.is_empty() || says.contains("restriction") => Some(Fault::Other),
            403 if says.contains("scope") => Some(Fault::Scope),
            403 => Some(Fault::Denied),
            404 if reason == "NO_ACTIVE_DEVICE" || says.contains("device") => Some(Fault::NoPlayer),
            429 => Some(Fault::Busy),
            _ => Some(Fault::Other),
        }
    }
}

/// News from the network threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// Signed in; to be stored.
    Linked(Link),
    /// Sign-in ended without a connection; the text to show ("" when the user stopped it).
    NotLinked(&'static str),
    /// Spotify gave a new token in place of the old one; to be stored.
    Token(String),
    /// Songs for request number `seq`: a search, or what plays next.
    Found { seq: u32, result: Result<Vec<Track>, Fault> },
    Cover { url: String, image: crate::event::Pixels },
    /// Spotify was not running and is being started.
    Starting,
    Played(Result<(), Fault>),
    Queued(Result<(), Fault>),
    /// The `spotify:` address of the page asked for with `page`.
    Page(String),
}

/// The address of the song or episode in a `/v1/me/player/currently-playing` answer, when it is
/// `title`: Spotify's servers may still be at the last one, or at another device.
pub fn page(v: &Value, title: &str) -> Option<String> {
    let uri = v["item"]["uri"].as_str()?;
    let id = uri.strip_prefix("spotify:track:").or_else(|| uri.strip_prefix("spotify:episode:"))?;
    // It is handed to Windows to open: nothing but an address gets there.
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric());
    (plain && v["item"]["name"].as_str()?.trim() == title.trim()).then(|| uri.to_string())
}

/// The songs of a `/v1/search?type=track` answer.
pub fn tracks(v: &Value) -> Vec<Track> {
    let items = v["tracks"]["items"].as_array().into_iter().flatten();
    items.filter_map(track).filter(|t| t.uri.starts_with("spotify:track:")).collect()
}

/// What plays next, from a `/v1/me/player/queue` answer: songs, but also podcasts and local files.
pub fn upcoming(v: &Value) -> Vec<Track> {
    let mut list: Vec<Track> = v["queue"].as_array().into_iter().flatten().filter_map(track).collect();
    // With little left to play Spotify fills the answer up with the same song over and over.
    list.dedup_by(|a, b| a.uri == b.uri);
    list
}

fn track(t: &Value) -> Option<Track> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let (uri, name) = (text(&t["uri"]), text(&t["name"]));
    if uri.is_empty() || name.is_empty() {
        return None;
    }
    let by = t["artists"].as_array().map_or_else(
        || text(&t["show"]["name"]),
        |a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "),
    );
    // 640, 300 and 64 px: the smallest that is not blurry in a row.
    let cover = t["album"]["images"].as_array().or_else(|| t["images"].as_array()).and_then(|a| {
        a.iter().filter(|i| i["width"].as_i64().unwrap_or(0) >= 60).min_by_key(|i| i["width"].as_i64())
    });
    Some(Track {
        uri,
        album: text(&t["album"]["uri"]),
        name,
        by,
        ms: t["duration_ms"].as_i64().unwrap_or(0),
        cover: cover.map_or_else(String::new, |i| text(&i["url"])),
    })
}

/// Where to play when nothing is active: this PC by name, else any computer.
pub fn device(v: &Value, pc: &str) -> Option<String> {
    let list = v["devices"].as_array()?;
    let usable = |d: &&Value| {
        d["type"].as_str() == Some("Computer") && d["is_restricted"].as_bool() != Some(true) && d["id"].is_string()
    };
    let this = list.iter().filter(usable).find(|d| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(pc)));
    this.or_else(|| list.iter().find(usable)).and_then(|d| d["id"].as_str()).map(str::to_string)
}

/// The browser's request at the end of the sign-in.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    Code(String),
    /// The user said no (or Spotify did).
    Refused,
    /// Not ours: a favicon, another program, a wrong `state`.
    Other,
}

/// Reads `GET /callback?code=..&state=.. HTTP/1.1`.
pub fn callback(line: &str, state: &str) -> Callback {
    let mut parts = line.split(' ');
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else { return Callback::Other };
    let Some((CALLBACK_PATH, query)) = target.split_once('?') else { return Callback::Other };
    let get = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('='));
    if state.is_empty() || get("state") != Some(state) {
        return Callback::Other;
    }
    match get("code") {
        // It goes on into a form body as it is.
        Some(c) if !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~%".contains(&b)) => {
            Callback::Code(c.to_string())
        }
        _ => Callback::Refused,
    }
}

/// "3:41".
pub fn length(ms: i64) -> String {
    let s = (ms.max(0) + 500) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_the_song() {
        let v = |uri: &str| json!({"item": {"uri": uri, "name": "A"}});
        assert_eq!(page(&v("spotify:track:1aB"), "A ").as_deref(), Some("spotify:track:1aB"));
        assert_eq!(page(&v("spotify:track:1"), "B"), None);
        for bad in ["spotify:track:", "spotify:track:1 /x", "spotify:local:a:b:c:1", "https://x", "calc.exe"] {
            assert_eq!(page(&v(bad), "A"), None, "{bad}");
        }
        assert_eq!(page(&Value::Null, "A"), None);
    }

    #[test]
    fn reads_songs() {
        let v = json!({"tracks": {"items": [
            {"uri": "spotify:track:1", "name": "A", "duration_ms": 221400, "artists": [{"name": "X"}, {"name": "Y"}],
             "album": {"uri": "spotify:album:9", "images": [{"url": "big", "width": 640}, {"url": "mid", "width": 300}, {"url": "small", "width": 64}]}},
            {"uri": "spotify:track:2", "name": "B", "artists": [], "album": {"images": []}},
            {"uri": "spotify:episode:3", "name": "C"},
            null
        ]}});
        let t = tracks(&v);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].by.as_str(), t[0].cover.as_str(), t[0].album.as_str()), ("X, Y", "small", "spotify:album:9"));
        assert_eq!(length(t[0].ms), "3:41");
        assert_eq!(t[1].cover, "");
        assert!(tracks(&json!({})).is_empty());
    }

    #[test]
    fn reads_what_comes_next() {
        let song = |n: u32| json!({"uri": format!("spotify:track:{n}"), "name": n.to_string(), "artists": [{"name": "X"}]});
        let cast = json!({"uri": "spotify:episode:5", "name": "Bölüm", "show": {"name": "Yayın"}, "images": [{"url": "c", "width": 64}]});
        let v = json!({"currently_playing": song(1), "queue": [song(2), cast, song(2), song(3), song(3), song(3)]});
        let t = upcoming(&v);
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["2", "Bölüm", "2", "3"]);
        assert_eq!((t[1].by.as_str(), t[1].cover.as_str()), ("Yayın", "c"));
        assert!(upcoming(&Value::Null).is_empty());
    }

    #[test]
    fn what_went_wrong() {
        let e = |reason: &str, message: &str| json!({"error": {"reason": reason, "message": message}});
        assert_eq!(Fault::of(204, &Value::Null), None);
        assert_eq!(Fault::of(401, &Value::Null), Some(Fault::Login));
        assert_eq!(Fault::of(403, &e("PREMIUM_REQUIRED", "")), Some(Fault::Premium));
        assert_eq!(Fault::of(403, &e("UNKNOWN", "Player command failed: Restriction violated")), Some(Fault::Other));
        assert_eq!(Fault::of(403, &Value::Null), Some(Fault::Denied));
        assert_eq!(Fault::of(403, &e("", "Insufficient client scope")), Some(Fault::Scope));
        assert_eq!(Fault::of(404, &e("NO_ACTIVE_DEVICE", "")), Some(Fault::NoPlayer));
        assert_eq!(Fault::of(404, &e("", "Resource not found")), Some(Fault::Other));
        assert_eq!(Fault::of(429, &Value::Null), Some(Fault::Busy));
    }

    #[test]
    fn plays_on_this_pc_first() {
        let d = |id: &str, name: &str, kind: &str| json!({"id": id, "name": name, "type": kind});
        let v = json!({"devices": [d("p", "Phone", "Smartphone"), d("o", "Other", "Computer"), d("m", "MyPC", "Computer")]});
        assert_eq!(device(&v, "MYPC").as_deref(), Some("m"));
        assert_eq!(device(&v, "x").as_deref(), Some("o"));
        assert_eq!(device(&json!({"devices": [d("p", "Phone", "Smartphone")]}), "x"), None);
        let locked = json!({"devices": [{"id": "l", "name": "x", "type": "Computer", "is_restricted": true}]});
        assert_eq!(device(&locked, "x"), None);
    }

    #[test]
    fn sign_in_answer() {
        assert_eq!(callback("GET /callback?code=AQ-b_1&state=s1 HTTP/1.1", "s1"), Callback::Code("AQ-b_1".into()));
        assert_eq!(callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1"), Callback::Refused);
        // Without our own `state` it is somebody else's page trying to sign us in.
        assert_eq!(callback("GET /callback?code=AQ&state=zz HTTP/1.1", "s1"), Callback::Other);
        assert_eq!(callback("GET /callback?code=AQ HTTP/1.1", ""), Callback::Other);
        assert_eq!(callback("GET /favicon.ico HTTP/1.1", "s1"), Callback::Other);
        assert_eq!(callback("POST /callback?code=AQ&state=s1 HTTP/1.1", "s1"), Callback::Other);
        assert_eq!(callback("GET /callback?code=a+b&state=s1 HTTP/1.1", "s1"), Callback::Refused);
    }

    #[test]
    fn stored_link() {
        let id = "0123456789abcdef0123456789ABCDEF";
        assert_eq!(client_id(&format!(" {id}\n")).as_deref(), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(client_id("0123"), None);
        assert_eq!(client_id("zz23456789abcdef0123456789abcdef"), None);
        let l = Link { client: client_id(id).unwrap(), token: "T".into() };
        let mut m = Map::new();
        m.insert(KEY.into(), l.value());
        assert_eq!(Link::from_state(&m), Some(l));
        m.insert(KEY.into(), Value::Null);
        assert_eq!(Link::from_state(&m), None);
    }
}
