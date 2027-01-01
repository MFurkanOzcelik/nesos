//! Notification history and the rules around it (app.js `onNotif` / `notify` / `vNotifs`).
//!
//! Pure: the UI feeds in what the notification worker read from the Action Center and keeps the
//! timers; everything that decides what is kept, shown, merged or dropped lives here so it can be
//! tested without Windows.
//!
//! Stored like Electron 1.3.0 in `state.json`: `notifs` (newest first, at most [`HISTORY_MAX`]),
//! `notifSeen` (ms epoch of the last visit to the page), `notifIcons` (app name -> base64 PNG of
//! the toast's own logo) and `appIcons` (AppUserModelId -> base64 PNG of the app's icon).

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use crate::{lang, say, sayf};

/// `S.notifs.slice(0, 150)`.
pub const HISTORY_MAX: usize = 150;
/// `NQ.queue`: at most 5 waiting, the oldest is dropped.
pub const QUEUE_MAX: usize = 5;
/// A notification stays on the island this long (`setTimeout(endNotif, 5500)`).
pub const SHOW_MS: u64 = 5500;
/// After the cursor leaves a held notification it goes this much later.
pub const HOLD_RELEASE_MS: u64 = 1200;
/// Pause between two notifications (`setTimeout(nextNotif, 450)`).
pub const GAP_MS: u64 = 450;
/// The same "app|title|body" within this window is shown once (Phone Link relays twice).
pub const DEDUPE_MS: i64 = 8000;
/// WhatsApp's empty placeholder waits this long for the real message.
pub const WA_HOLD_MS: u64 = 4000;
/// ...and is dropped when real WhatsApp content came this recently.
pub const WA_RECENT_MS: i64 = 6000;
/// Our own toasts (the timer's): the island already said it.
pub const OWN_AID: &str = "com.adacik.app";
/// Side of the normalised icon (`normIcon`: a 64 px square).
pub const ICON_PX: u32 = 64;

/// One history entry, field for field the Electron object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Notif {
    #[serde(default)]
    pub id: String,
    /// `Date.now()` when it came.
    #[serde(default, deserialize_with = "ms")]
    pub at: i64,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub aid: String,
    /// Nesos page the notification leads to (phone link, calendar); "" for Windows toasts.
    #[serde(default)]
    pub to: String,
}

/// JS numbers may come back as floats; any number (or nothing usable) is accepted.
fn ms<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        _ => 0,
    })
}

/// What the worker read from one new toast.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Toast {
    pub app: String,
    pub aid: String,
    pub title: String,
    pub body: String,
}

/// History and last-seen stamp from the state file (`notifs`, `notifSeen`). Wrong-typed entries
/// are skipped, like the settings loader does.
pub fn from_state(extra: &Map<String, Value>) -> (Vec<Notif>, i64) {
    let list = match extra.get("notifs") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| serde_json::from_value::<Notif>(v.clone()).ok())
            .take(HISTORY_MAX)
            .collect(),
        _ => Vec::new(),
    };
    let seen = extra
        .get("notifSeen")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(0);
    (list, seen)
}

/// Keys of an icon map in the state file (the icons themselves stay on disk).
pub fn icon_keys(extra: &Map<String, Value>, map: &str) -> Vec<String> {
    match extra.get(map) {
        Some(Value::Object(m)) => m.iter().filter(|(_, v)| v.as_str().is_some_and(|s| !s.is_empty())).map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    }
}

/// Reads only the wanted icons from the state file: `keys` as `event::icon_key` builds them
/// (`a:<aid>` from `appIcons`, `n:<app>` from `notifIcons`, `w:<origin>` from `launchIcons`).
/// Every other value in the file, including all the other icons, is skipped by the parser
/// without being built, so a large icon collection never sits in memory as a whole. Returns `(key, base64 PNG)`.
pub fn read_icons(path: &std::path::Path, keys: &[String]) -> Vec<(String, String)> {
    use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};
    use std::fmt;

    struct Want<'a> {
        keys: &'a [String],
        out: &'a mut Vec<(String, String)>,
    }
    struct Icons<'a, 'b>(&'a mut Want<'b>, &'static str);

    impl<'de> Visitor<'de> for Icons<'_, '_> {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an icon map")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
            while let Some(k) = m.next_key::<String>()? {
                let key = format!("{}{k}", self.1);
                if self.0.keys.contains(&key) {
                    // Read as any value: a wrong-typed entry must not derail the parser.
                    if let Value::String(v) = m.next_value::<Value>()? {
                        self.0.out.push((key, v));
                    }
                } else {
                    m.next_value::<IgnoredAny>()?;
                }
            }
            Ok(())
        }
    }
    impl<'de> DeserializeSeed<'de> for Icons<'_, '_> {
        type Value = ();
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_map(self)
        }
    }
    impl<'de> Visitor<'de> for &mut Want<'_> {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("the state object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
            while let Some(k) = m.next_key::<String>()? {
                match k.as_str() {
                    "appIcons" => m.next_value_seed(Icons(self, "a:"))?,
                    "notifIcons" => m.next_value_seed(Icons(self, "n:"))?,
                    // Quick launch favicons by origin (crate::launch); same format.
                    "launchIcons" => m.next_value_seed(Icons(self, "w:"))?,
                    _ => {
                        m.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(())
        }
    }
    let Ok(bytes) = std::fs::read(path) else { return Vec::new() };
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let mut out = Vec::new();
    let mut want = Want { keys, out: &mut out };
    let mut d = serde_json::Deserializer::from_slice(body);
    // A broken file or a wrong-typed map just yields what was read so far.
    let _ = d.deserialize_map(&mut want);
    out
}

/// `ntUnread()`.
pub fn unread(list: &[Notif], seen: i64) -> usize {
    list.iter().filter(|n| n.at > seen).count()
}

/// Width of the closed island for a notification: roughly what the text needs, 200..=320 px
/// (compact layout: 56 px of icon and padding around the text, which keeps its size).
pub fn island_width(title: &str, body: &str) -> f32 {
    let t = title.chars().count() as f32 * 7.4;
    let b = body.chars().count() as f32 * 6.3;
    (56.0 + t.max(b)).round().clamp(200.0, 320.0)
}

/// A sign-in message's code is shown this long: it is read and typed, not only noticed.
pub const CODE_SHOW_MS: u64 = 12_000;

/// The one-time code a sign-in message carries: "Doğrulama kodunuz: 482 913", "G-482913 is your
/// verification code". A number counts only next to a word that calls it a code; the nearest one
/// wins, so "sonu 4821 olan kartınız" stays out.
pub fn login_code(title: &str, body: &str) -> Option<String> {
    const CODE: &[&str] = &[
        "kod", "kodu", "kodun", "kodunu", "kodunuz", "kodunuzu", "code", "otp", "pin", "pini", "passcode", "sifre", "sifresi", "sifren",
        "sifreniz", "parola", "parolanız", "dogrulama", "verification",
    ];
    /// Codes that sign nobody in.
    const OTHER: &[&str] = &[
        "posta", "indirim", "promosyon", "kampanya", "hediye", "kupon", "urun", "alan", "hata", "siparis", "takip", "kargo", "davet", "promo",
        "discount", "coupon", "gift", "product", "area", "zip", "postal", "error", "order", "tracking", "invite", "referral",
    ];
    /// Words between the code and what calls it one.
    const NEAR: usize = 8;
    let text = format!("{title} {body}");
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|w| w.split(['’', '\'']).next().unwrap_or(w).trim_matches(|c: char| !c.is_alphanumeric()))
        .collect();
    let keys: Vec<String> = words.iter().map(|w| crate::start::fold(w)).collect();
    let any = |i: usize, of: &[&str]| keys.get(i).is_some_and(|k| of.contains(&k.as_str()));
    let called: Vec<usize> = (0..keys.len()).filter(|i| any(*i, CODE) && !(*i > 0 && any(i - 1, OTHER))).collect();
    let figures = |s: &str, n: std::ops::RangeInclusive<usize>| n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let number = |i: usize| -> Option<String> {
        let w = words[i];
        if figures(w, 3..=3) && words.get(i + 1).is_some_and(|n| figures(n, 3..=3)) {
            return Some(format!("{w}{}", words[i + 1]));
        }
        let (head, tail) = w.split_once('-').unwrap_or(("", w));
        if figures(head, 3..=4) && figures(tail, 3..=4) {
            return Some(format!("{head}{tail}"));
        }
        // "G-482913"; an amount and a year are not codes
        let lead = head.len() <= 3 && head.bytes().all(|b| b.is_ascii_alphabetic());
        let amount = any(i + 1, &["tl", "try", "usd", "eur", "lira", "dolar", "euro"]);
        let year = tail.len() == 4 && (tail.starts_with("19") || tail.starts_with("20"));
        (lead && figures(tail, 4..=8) && !amount && !year).then(|| tail.to_string())
    };
    (0..words.len())
        .filter_map(|i| Some((called.iter().map(|k| k.abs_diff(i)).min().filter(|d| *d <= NEAR)?, number(i)?)))
        .min_by_key(|c| c.0)
        .map(|c| c.1)
}

/// Title and text line of the island (`nextNotif`): the title, or the app's name without one.
pub fn island_lines(n: &Notif) -> (String, String) {
    let title = if !n.title.is_empty() {
        n.title.clone()
    } else if !n.app.is_empty() {
        n.app.clone()
    } else {
        say!("Bildirim", "Notification").into()
    };
    (title, n.body.clone())
}

/// Letter shown when there is no icon (`ntFallback`).
pub fn letter(app: &str) -> String {
    let c = app.trim().chars().next().unwrap_or('?');
    // tr-TR upper case: i -> İ, ı -> I.
    match c {
        'i' => "İ".into(),
        'ı' => "I".into(),
        c => c.to_uppercase().collect(),
    }
}

/// `ntGlyph`: the icon (instead of the letter) a notification of one of our pages shows when it
/// has no app icon. "" = none. The names are the UI's icon names ("phone", "cal").
pub fn glyph(to: &str) -> &'static str {
    match to {
        "phone" => "phone",
        "calendar" => "cal",
        _ => "",
    }
}

/// `PHONE_LINK` test.
fn is_phone_link(aid: &str) -> bool {
    aid.to_ascii_lowercase().starts_with("microsoft.yourphone_")
}

/// Bidi marks Phone Link puts around relayed text.
fn strip_marks(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).collect()
}

/// "(3 mesaj)" / "(2 messages)" at the end of `s`, with the spaces before it: the part before.
fn strip_count(s: &str) -> Option<&str> {
    let t = s.strip_suffix(')')?;
    let open = t.rfind('(')?;
    let inner = t[open + 1..].to_lowercase();
    let digits = inner.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let word = inner[digits..].trim_start();
    if !matches!(word, "mesaj" | "message" | "messages") {
        return None;
    }
    Some(t[..open].trim_end())
}

/// Phone Link relays a message from the phone under its own name, with the app as the title and
/// "Chat (3 mesaj): text" as the body. Such a relay is shown as the app it came from (`relayed`).
/// `aid_of(name)` finds that app's own AppUserModelId (from the history or the stored icons).
pub fn relayed(t: &Toast, aid_of: impl Fn(&str) -> String) -> (Toast, bool) {
    let title = t.title.trim();
    let body = strip_marks(&t.body);
    let body = body.trim();
    if !is_phone_link(&t.aid)
        || title.is_empty()
        || title.chars().count() > 24
        || title.contains(':')
        || title.contains('·')
        || body.is_empty()
    {
        return (t.clone(), false);
    }
    // ^(.{1,80}?)(?:\s*\(\d+\s*(?:mesaj|messages?)\))?:\s+([\s\S]+)$ : the first ':' that has
    // whitespace and text after it and at most 80 characters (count suffix aside) before it.
    for (i, _) in body.match_indices(':') {
        let rest = &body[i + 1..];
        if !rest.starts_with(char::is_whitespace) || rest.trim_start().is_empty() {
            continue;
        }
        let head = &body[..i];
        let chat = strip_count(head).unwrap_or(head);
        let n = chat.chars().count();
        if n == 0 || n > 80 || chat.contains('\n') {
            continue;
        }
        let app_aid = aid_of(title);
        return (
            Toast {
                app: title.to_string(),
                aid: if app_aid.is_empty() { t.aid.clone() } else { app_aid },
                title: chat.trim().to_string(),
                body: rest.trim().to_string(),
            },
            true,
        );
    }
    (t.clone(), false)
}

/// WhatsApp's "You may have new messages" with nothing else (`WA_EMPTY` and an empty body).
pub fn is_wa_placeholder(t: &Toast) -> bool {
    if !is_whatsapp(&t.app) || !t.body.trim().is_empty() {
        return false;
    }
    let s = t.title.trim().to_lowercase();
    let s = s.strip_suffix('.').unwrap_or(&s);
    if s == "you may have new message" || s == "you may have new messages" {
        return true;
    }
    let Some(mid) = s.strip_prefix("yeni mesaj").and_then(|r| r.strip_suffix(" olabilir")) else {
        return false;
    };
    let mid = mid.strip_prefix("lar").unwrap_or(mid);
    matches!(mid, "" | "ın" | "iniz" | "ınız")
}

pub fn is_whatsapp(app: &str) -> bool {
    app.to_lowercase().contains("whatsapp")
}

/// `recentMsgs`: the same message from two sources (WhatsApp itself and Phone Link) shows once.
#[derive(Debug, Default)]
pub struct Dedupe(Vec<(String, i64)>);

impl Dedupe {
    /// True when `t` is new (and remembers it); false for a repeat within [`DEDUPE_MS`].
    pub fn admit(&mut self, t: &Toast, now: i64) -> bool {
        let key = format!("{}|{}|{}", t.app, t.title, t.body).to_lowercase();
        self.0.retain(|(_, at)| now - *at <= DEDUPE_MS);
        if self.0.iter().any(|(k, _)| *k == key) {
            return false;
        }
        self.0.push((key, now));
        true
    }
}

/// `Date.now().toString(36) + Math.random().toString(36).slice(2, 6)`.
pub fn new_id(now: i64, salt: u64) -> String {
    let mut s = base36(now.max(0) as u64);
    // xorshift of the salt for the 4 "random" characters
    let mut x = salt ^ 0x9e37_79b9_7f4a_7c15 ^ (now as u64).rotate_left(17);
    for _ in 0..4 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push(char::from_digit((x % 36) as u32, 36).unwrap_or('0'));
    }
    s
}

fn base36(mut v: u64) -> String {
    if v == 0 {
        return "0".into();
    }
    let mut d = Vec::new();
    while v > 0 {
        d.push(char::from_digit((v % 36) as u32, 36).unwrap_or('0'));
        v /= 36;
    }
    d.iter().rev().collect()
}

/// Adds a notification to the front of the history (`notify`), keeping at most [`HISTORY_MAX`].
pub fn push(list: &mut Vec<Notif>, n: Notif) {
    list.insert(0, n);
    list.truncate(HISTORY_MAX);
}

/// The JSON written for `notifs`.
pub fn to_value(list: &[Notif]) -> Value {
    serde_json::to_value(list).unwrap_or(Value::Array(Vec::new()))
}

/// Local calendar date and time, as the UI gets it from Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalStamp {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// 0 = Sunday, like JS `getDay()`.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

/// `ntAgo`: "şimdi", "N dk", or the time of day.
pub fn ago(at: i64, now: i64, local: LocalStamp) -> String {
    let s = (now - at) / 1000;
    if s < 60 {
        say!("şimdi", "now").into()
    } else if s < 3600 {
        sayf!("{} dk", "{} min", s / 60)
    } else {
        format!("{:02}:{:02}", local.hour, local.minute)
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
pub(crate) fn day_number(y: i32, m: u8, d: u8) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `ntDay`: "Bugün", "Dün", or "2 Aralık Çarşamba" (tr-TR day, long month, long weekday).
pub fn day_label(at: LocalStamp, today: LocalStamp) -> String {
    let diff = day_number(today.year, today.month, today.day) - day_number(at.year, at.month, at.day);
    match diff {
        0 => say!("Bugün", "Today").into(),
        1 => say!("Dün", "Yesterday").into(),
        _ => {
            let (day, month, weekday) = (at.day, lang::month(at.month as usize), lang::weekday(at.weekday as usize));
            sayf!("{day} {month} {weekday}", "{weekday} {day} {month}")
        }
    }
}

// ---------- icons ----------

/// `normIcon`: trims an icon to its visible pixels and centres it in a 64 px square. A solid
/// shape (filled circle / square) is drawn a bit smaller so it looks as big as a line logo next
/// to it; an all-white logo goes on a dark rounded square so it does not vanish on a light panel.
/// `rgba` is straight alpha, `w` x `h`. Returns 64 x 64 straight RGBA, or `None` when nothing is
/// visible.
pub fn norm_icon(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    let (mut n, mut lum, mut sat) = (0usize, 0f64, 0f64);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            let p = &rgba[(y * w + x) * 4..][..4];
            if p[3] <= 24 {
                continue;
            }
            any = true;
            n += 1;
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            let mx = p[0].max(p[1]).max(p[2]) as f64;
            let mn = p[0].min(p[1]).min(p[2]) as f64;
            lum += mx / 255.0;
            sat += if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
        }
    }
    if !any {
        return None;
    }
    let white = lum / n as f64 > 0.86 && sat / (n as f64) < 0.12;
    let (bw, bh) = ((x1 - x0 + 1) as f64, (y1 - y0 + 1) as f64);
    let s2 = ICON_PX as f64;
    let fill = n as f64 / (bw * bh);
    let k = (if white { 0.62 } else if fill > 0.72 { 0.94 } else { 1.0 }) * s2 / bw.max(bh);
    let (dw, dh) = (bw * k, bh * k);
    let (ox, oy) = ((s2 - dw) / 2.0, (s2 - dh) / 2.0);
    let size = ICON_PX as usize;
    let mut out = vec![0u8; size * size * 4];
    if white {
        rounded_plate(&mut out, size, 15.0, [0x1f, 0x1f, 0x23]);
    }
    // Supersampled bilinear: enough samples per output pixel to cover its source footprint.
    let ss = (1.0 / k).ceil().clamp(1.0, 6.0) as usize;
    let sample = |sx: f64, sy: f64| -> [f64; 4] {
        // premultiplied bilinear sample of the source, clamped to the trimmed box
        let fx = (sx - 0.5).clamp(x0 as f64, x1 as f64);
        let fy = (sy - 0.5).clamp(y0 as f64, y1 as f64);
        let (ix, iy) = (fx.floor() as usize, fy.floor() as usize);
        let (tx, ty) = (fx - ix as f64, fy - iy as f64);
        let mut acc = [0f64; 4];
        for (dx, dy, wgt) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
            let (px, py) = ((ix + dx).min(x1), (iy + dy).min(y1));
            let p = &rgba[(py * w + px) * 4..][..4];
            let a = p[3] as f64 / 255.0;
            acc[0] += p[0] as f64 * a * wgt;
            acc[1] += p[1] as f64 * a * wgt;
            acc[2] += p[2] as f64 * a * wgt;
            acc[3] += a * wgt;
        }
        acc
    };
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f64, y as f64);
            if fx + 1.0 <= ox || fx >= ox + dw || fy + 1.0 <= oy || fy >= oy + dh {
                continue;
            }
            let mut acc = [0f64; 4];
            let mut cnt = 0.0;
            for j in 0..ss {
                for i in 0..ss {
                    let px = fx + (i as f64 + 0.5) / ss as f64;
                    let py = fy + (j as f64 + 0.5) / ss as f64;
                    if px < ox || px >= ox + dw || py < oy || py >= oy + dh {
                        cnt += 1.0;
                        continue;
                    }
                    let s = sample(x0 as f64 + (px - ox) / k, y0 as f64 + (py - oy) / k);
                    for c in 0..4 {
                        acc[c] += s[c];
                    }
                    cnt += 1.0;
                }
            }
            let a = acc[3] / cnt;
            if a <= 0.0 {
                continue;
            }
            let src = [acc[0] / cnt / a, acc[1] / cnt / a, acc[2] / cnt / a];
            let o = &mut out[(y * size + x) * 4..][..4];
            // source-over onto whatever is there (the dark plate, or nothing)
            let da = o[3] as f64 / 255.0;
            let ra = a + da * (1.0 - a);
            for c in 0..3 {
                let v = (src[c] * a + o[c] as f64 * da * (1.0 - a)) / ra;
                o[c] = v.round().clamp(0.0, 255.0) as u8;
            }
            o[3] = (ra * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(out)
}

/// Area-average resize of a square straight-alpha icon (`size` px) to `to` px. Slint's software
/// renderer samples only the 2x2 source pixels nearest each target pixel, so a 64 px icon drawn
/// at 32 px skips every other row and column and its edges come out jagged; icons are therefore
/// shrunk here, once, to the exact physical size they are drawn at. Each target pixel averages
/// the source area it covers (premultiplied, partial pixels weighted by overlap).
pub fn shrink(rgba: &[u8], size: u32, to: u32) -> Vec<u8> {
    let (n, m) = (size as usize, to as usize);
    if m == 0 || n == 0 || rgba.len() < n * n * 4 {
        return Vec::new();
    }
    if m == n {
        return rgba[..n * n * 4].to_vec();
    }
    let k = n as f64 / m as f64; // source px per target px
    // source spans [i*k, (i+1)*k) per target index, as (pixel, weight) lists
    let spans: Vec<Vec<(usize, f64)>> = (0..m)
        .map(|i| {
            let (a, b) = (i as f64 * k, (i as f64 + 1.0) * k);
            let mut v = Vec::new();
            let mut p = a.floor() as usize;
            while (p as f64) < b && p < n {
                let w = (b.min(p as f64 + 1.0) - a.max(p as f64)).max(0.0);
                if w > 0.0 {
                    v.push((p, w));
                }
                p += 1;
            }
            v
        })
        .collect();
    let mut out = vec![0u8; m * m * 4];
    for (ty, ys) in spans.iter().enumerate() {
        for (tx, xs) in spans.iter().enumerate() {
            let mut acc = [0f64; 4];
            let mut wsum = 0.0;
            for &(sy, wy) in ys {
                for &(sx, wx) in xs {
                    let p = &rgba[(sy * n + sx) * 4..][..4];
                    let w = wx * wy;
                    let a = p[3] as f64 / 255.0;
                    acc[0] += p[0] as f64 * a * w;
                    acc[1] += p[1] as f64 * a * w;
                    acc[2] += p[2] as f64 * a * w;
                    acc[3] += a * w;
                    wsum += w;
                }
            }
            if wsum <= 0.0 || acc[3] <= 0.0 {
                continue;
            }
            let o = &mut out[(ty * m + tx) * 4..][..4];
            for c in 0..3 {
                o[c] = (acc[c] / acc[3]).round().clamp(0.0, 255.0) as u8;
            }
            o[3] = (acc[3] / wsum * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Opaque rounded square over the whole `size` x `size` image, edges anti-aliased.
fn rounded_plate(out: &mut [u8], size: usize, r: f64, rgb: [u8; 3]) {
    let s = size as f64;
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            // distance outside the rounded rectangle, in pixels
            let qx = (cx - s / 2.0).abs() - (s / 2.0 - r);
            let qy = (cy - s / 2.0).abs() - (s / 2.0 - r);
            let d = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let o = &mut out[(y * size + x) * 4..][..4];
                o[..3].copy_from_slice(&rgb);
                o[3] = (cov * 255.0).round() as u8;
            }
        }
    }
}

/// `iconColor`: the icon's main colour for the light around the island. Pixels are weighted by
/// how colourful they are and bucketed by hue; the strongest bucket wins, brightened so it can
/// glow. `None` for a grey or empty icon (the accent colour is used then).
pub fn icon_color(rgba: &[u8], size: u32) -> Option<u32> {
    let size = size as usize;
    if size < 2 || rgba.len() < size * size * 4 {
        return None;
    }
    // Electron drew the icon into 32x32 first; average down to roughly that.
    let step = (size / 32).max(1);
    let mut bins = [[0f64; 4]; 24];
    let mut y = 0;
    while y + step <= size {
        let mut x = 0;
        while x + step <= size {
            let mut p = [0f64; 4];
            for j in 0..step {
                for i in 0..step {
                    let q = &rgba[((y + j) * size + x + i) * 4..][..4];
                    for c in 0..4 {
                        p[c] += q[c] as f64;
                    }
                }
            }
            let nn = (step * step) as f64;
            let (r8, g8, b8, a8) = (p[0] / nn, p[1] / nn, p[2] / nn, p[3] / nn);
            x += step;
            if a8 < 140.0 {
                continue;
            }
            let (r, g, b) = (r8 / 255.0, g8 / 255.0, b8 / 255.0);
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let s = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
            if s < 0.25 || mx < 0.2 {
                continue;
            }
            let h = if mx == mn {
                0.0
            } else if mx == r {
                ((g - b) / (mx - mn) + 6.0) % 6.0
            } else if mx == g {
                (b - r) / (mx - mn) + 2.0
            } else {
                (r - g) / (mx - mn) + 4.0
            };
            let k = &mut bins[((h / 6.0 * 24.0).floor() as usize) % 24];
            let wgt = s * s * mx;
            k[0] += wgt;
            k[1] += r8 * wgt;
            k[2] += g8 * wgt;
            k[3] += b8 * wgt;
        }
        y += step;
    }
    let best = bins.iter().fold([0f64; 4], |a, k| if k[0] > a[0] { *k } else { a });
    // Electron's threshold (2) was for 1024 samples; scale it to the samples taken here.
    let samples = ((size / step) * (size / step)) as f64;
    if best[0] <= 2.0 * samples / 1024.0 {
        return None;
    }
    let (mut r, mut g, mut b) = (best[1] / best[0], best[2] / best[0], best[3] / best[0]);
    let mx = r.max(g).max(b);
    if mx < 170.0 {
        let f = 170.0 / mx;
        r *= f;
        g *= f;
        b *= f;
    }
    let c = |v: f64| v.min(255.0).round() as u32;
    Some((c(r) << 16) | (c(g) << 8) | c(b))
}

// ---------- base64 (icons are stored as base64 PNG) ----------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(B64[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Lenient decoder: skips whitespace and padding; `None` on any other foreign character.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn toast(app: &str, aid: &str, title: &str, body: &str) -> Toast {
        Toast { app: app.into(), aid: aid.into(), title: title.into(), body: body.into() }
    }

    #[test]
    fn codes_of_sign_in_messages() {
        for (title, body, want) in [
            ("BANKA", "Doğrulama kodunuz: 482913. Kimseyle paylaşmayın.", Some("482913")),
            ("Google", "G-482913 is your Google verification code.", Some("482913")),
            ("WhatsApp", "WhatsApp kodunuz: 482-913", Some("482913")),
            ("Instagram", "482 913 is your Instagram code.", Some("482913")),
            ("BANKA", "Sonu 4821 olan kartınızla 1500 TL tutarındaki işlem için şifreniz 774210'dır", Some("774210")),
            ("Steam", "Giriş kodu 2291", Some("2291")),
            // no code to sign in with
            ("Kargo", "Takip kodu 99887766", None),
            ("Market", "İndirim kodu 2027 ile 100 TL", None),
            ("Anne", "Saat 1930 gibi gel, 4 kişiyiz", None),
            ("Banka", "Hesabınıza 15000 TL geldi", None),
            ("Yılbaşı", "Kod yazarken 2027 oldu", None),
            ("", "", None),
        ] {
            assert_eq!(login_code(title, body).as_deref(), want, "{title}: {body}");
        }
    }

    #[test]
    fn glyph_follows_nt_glyph() {
        assert_eq!(glyph("phone"), "phone");
        assert_eq!(glyph("calendar"), "cal");
        assert_eq!(glyph(""), "");
        assert_eq!(glyph("weather"), "");
    }

    #[test]
    fn history_round_trip_keeps_the_electron_shape() {
        let extra = json!({
            "notifs": [
                {"id": "lq1abcd", "at": 1733112345678u64, "app": "Mail", "title": "T", "body": "B", "aid": "x!y", "to": ""},
                {"id": "z", "at": 1.5e12, "app": "Other"},
                "garbage"
            ],
            "notifSeen": 1733112345000u64,
            "notifIcons": {"Mail": "iVBOR", "Empty": ""},
        });
        let (list, seen) = from_state(extra.as_object().unwrap());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].at, 1_733_112_345_678);
        assert_eq!(list[1].at, 1_500_000_000_000);
        assert_eq!(list[1].title, "");
        assert_eq!(seen, 1_733_112_345_000);
        assert_eq!(unread(&list, seen), 1);
        assert_eq!(icon_keys(extra.as_object().unwrap(), "notifIcons"), vec!["Mail".to_string()]);
        let v = to_value(&list[..1]);
        assert_eq!(v, json!([{"id": "lq1abcd", "at": 1733112345678u64, "app": "Mail", "title": "T", "body": "B", "aid": "x!y", "to": ""}]));
    }

    #[test]
    fn reads_only_wanted_icons() {
        let dir = std::env::temp_dir().join(format!("adacik-notif-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("state.json");
        std::fs::write(
            &p,
            json!({"settings": {}, "appIcons": {"x!y": "AAA", "q": "ZZZ"}, "notes": [{"a": 1}],
                   "notifIcons": {"Mail": "BBB", "Bad": 5},
                   "launchIcons": {"https://a.io": "CCC", "https://b.io": "", "https://c.io": "DDD"}})
            .to_string(),
        )
        .unwrap();
        let keys = ["a:x!y".to_string(), "n:Mail".into(), "n:Bad".into(), "n:None".into(), "w:https://a.io".into(), "w:https://b.io".into()];
        let mut got = read_icons(&p, &keys);
        got.sort();
        assert_eq!(
            got,
            vec![
                ("a:x!y".into(), "AAA".into()),
                ("n:Mail".into(), "BBB".into()),
                ("w:https://a.io".into(), "CCC".into()),
                // An empty entry is reported: "no icon, do not ask again".
                ("w:https://b.io".into(), "".into()),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_is_capped() {
        let mut l = Vec::new();
        for i in 0..160 {
            push(&mut l, Notif { id: i.to_string(), ..Default::default() });
        }
        assert_eq!(l.len(), HISTORY_MAX);
        assert_eq!(l[0].id, "159");
    }

    #[test]
    fn island_width_bounds() {
        assert_eq!(island_width("Hi", ""), 200.0);
        assert_eq!(island_width(&"x".repeat(30), ""), (56.0f32 + 30.0 * 7.4).round());
        assert_eq!(island_width("", &"y".repeat(200)), 320.0);
        let n = Notif { app: "Mail".into(), body: "b".into(), ..Default::default() };
        assert_eq!(island_lines(&n), ("Mail".into(), "b".into()));
        assert_eq!(island_lines(&Notif::default()).0, "Bildirim");
        assert_eq!(letter(" ilk"), "İ");
        assert_eq!(letter("mail"), "M");
        assert_eq!(letter(""), "?");
    }

    #[test]
    fn phone_link_relays_become_the_app() {
        let pl = "Microsoft.YourPhone_8wekyb3d8bbwe!App";
        let (t, r) = relayed(&toast("Phone Link", pl, "WhatsApp", "\u{200e}Ayşe (3 mesaj): selam: nasılsın"), |a| {
            if a == "WhatsApp" { "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App".into() } else { String::new() }
        });
        assert!(r);
        assert_eq!(t.app, "WhatsApp");
        assert_eq!(t.aid, "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App");
        assert_eq!(t.title, "Ayşe");
        assert_eq!(t.body, "selam: nasılsın");
        // Phone Link's own notices stay as they are.
        let own = toast("Phone Link", pl, "Telefonunuz bağlandı", "Hazır");
        assert!(!relayed(&own, |_| String::new()).1);
        // Other apps are never touched.
        let other = toast("Mail", "x!y", "Ali", "Ayşe: selam");
        assert!(!relayed(&other, |_| String::new()).1);
        // Unknown app: keeps Phone Link's aid.
        let (t, _) = relayed(&toast("Phone Link", pl, "Telegram", "Ali: hey"), |_| String::new());
        assert_eq!((t.app.as_str(), t.aid.as_str(), t.title.as_str()), ("Telegram", pl, "Ali"));
    }

    #[test]
    fn whatsapp_placeholder() {
        assert!(is_wa_placeholder(&toast("WhatsApp", "", "You may have new messages.", "")));
        assert!(is_wa_placeholder(&toast("WhatsApp", "", "Yeni mesajlarınız olabilir", " ")));
        assert!(is_wa_placeholder(&toast("WhatsApp", "", "yeni mesaj olabilir", "")));
        assert!(!is_wa_placeholder(&toast("WhatsApp", "", "You may have new messages", "Ali: x")));
        assert!(!is_wa_placeholder(&toast("Mail", "", "You may have new messages", "")));
    }

    #[test]
    fn dedupe_window() {
        let mut d = Dedupe::default();
        let t = toast("WhatsApp", "", "Ali", "selam");
        assert!(d.admit(&t, 1000));
        assert!(!d.admit(&toast("whatsapp", "", "ALI", "Selam"), 5000));
        assert!(d.admit(&t, 1000 + DEDUPE_MS + 1));
    }

    #[test]
    fn ids_and_dates() {
        let id = new_id(1_733_112_345_678, 7);
        // (1733112345678).toString(36) in JS
        assert!(id.starts_with("m46icci6"), "{id}");
        assert_eq!(id.len(), base36(1_733_112_345_678).len() + 4);
        assert_ne!(new_id(1, 1), new_id(1, 2));
        let st = |y, m, d, wd| LocalStamp { year: y, month: m, day: d, weekday: wd, hour: 9, minute: 5 };
        assert_eq!(day_label(st(2026, 12, 2, 3), st(2026, 12, 2, 3)), "Bugün");
        assert_eq!(day_label(st(2026, 11, 30, 1), st(2026, 12, 1, 2)), "Dün");
        assert_eq!(day_label(st(2026, 2, 28, 6), st(2026, 3, 2, 1)), "28 Şubat Cumartesi");
        assert_eq!(ago(0, 59_000, st(2026, 1, 1, 4)), "şimdi");
        assert_eq!(ago(0, 125_000, st(2026, 1, 1, 4)), "2 dk");
        assert_eq!(ago(0, 3_600_000, st(2026, 1, 1, 4)), "09:05");
    }

    #[test]
    fn base64_round_trip() {
        for s in [&b""[..], b"f", b"fo", b"foo", b"foob", b"\x00\xff\x10binary"] {
            assert_eq!(base64_decode(&base64_encode(s)).unwrap(), s);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert!(base64_decode("ab$c").is_none());
    }

    fn solid(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let f = &f;
        (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect::<Vec<u8>>()
    }

    #[test]
    fn icons_are_trimmed_centred_and_coloured() {
        // a 10x10 red square in the corner of a 40x40 transparent image
        let img = solid(40, 40, |x, y| if x < 10 && y < 10 { [230, 20, 20, 255] } else { [0; 4] });
        let out = norm_icon(&img, 40, 40).unwrap();
        assert_eq!(out.len(), 64 * 64 * 4);
        // solid shape: 94 % of 64 = ~60 px, centred -> the 2 px margins are empty, the middle red
        assert_eq!(out[(1 * 64 + 1) * 4 + 3], 0);
        let mid = &out[(32 * 64 + 32) * 4..][..4];
        assert_eq!(mid, &[230, 20, 20, 255]);
        assert_eq!(icon_color(&out, 64), Some(0xe61414));
        // white logo goes on a dark plate
        let w = solid(16, 16, |x, _| if x % 4 < 2 { [255, 255, 255, 255] } else { [0; 4] });
        let out = norm_icon(&w, 16, 16).unwrap();
        assert_eq!(&out[(2 * 64 + 32) * 4..][..4], &[0x1f, 0x1f, 0x23, 255]);
        assert_eq!(icon_color(&out, 64), None);
        assert!(norm_icon(&[0u8; 16], 2, 2).is_none());
    }

    #[test]
    fn shrink_averages_the_covered_area() {
        // 1 px black/white stripes average to grey at half size, not to one of the stripes
        let img = solid(64, 64, |x, _| if x % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
        let out = shrink(&img, 64, 32);
        assert_eq!(out.len(), 32 * 32 * 4);
        assert!(out.chunks(4).all(|p| (127..=128).contains(&p[0]) && p[3] == 255));
        // a half-transparent edge keeps its colour (premultiplied average) and halves its alpha
        let img = solid(4, 4, |x, _| if x < 2 { [200, 10, 10, 255] } else { [0; 4] });
        let out = shrink(&img, 4, 1);
        assert_eq!(&out[..4], &[200, 10, 10, 128]);
        // odd ratio (64 -> 26) covers every source pixel exactly once
        let img = solid(64, 64, |_, _| [10, 20, 30, 255]);
        assert!(shrink(&img, 64, 26).chunks(4).all(|p| p == [10, 20, 30, 255]));
        assert_eq!(shrink(&img, 64, 64), img);
        assert!(shrink(&[0u8; 4], 2, 1).is_empty());
    }
}
