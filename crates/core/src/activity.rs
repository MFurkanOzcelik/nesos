//! What the closed island shows besides media (helper.cs `Activity`, app.js `ACT`, `onAct`,
//! `onActDone`, `onBt`, `paintAct`, `paintPriv`): camera / microphone in use, downloads and
//! Explorer copies, Bluetooth headphones. The pure parts; the watchers are in `adacik-win`.

use std::collections::HashMap;
use crate::{lang, say, sayf};

/// A transfer in progress (helper.cs `Progress()` items).
#[derive(Debug, Clone, PartialEq)]
pub enum Transfer {
    /// A browser download: its temporary file's name without the temporary extension (empty
    /// while the browser does not know it yet), bytes so far, bytes per second.
    Download { name: String, bytes: u64, rate: f64 },
    /// An Explorer copy / move and its progress window's percentage.
    Copy { pct: u8 },
}

/// A transfer that just finished (helper.cs `{"done":…}` lines).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferDone {
    /// The temporary file got its final name.
    Download { name: String, path: String, size: u64 },
    /// The copy progress window went away.
    Copy,
}

/// A Bluetooth headset connected, went away or its battery changed (helper.cs `{"bt":…}`).
/// `bat` is -1 while unknown. `first` is the first report of this device since the watcher
/// started (it was connected already: the island just shows it, no banner).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadsetReport {
    pub id: String,
    pub name: String,
    pub on: bool,
    pub bat: i32,
    pub first: bool,
}

/// Banner lengths (app.js `banner(..., ms)`).
pub const PRIV_BANNER_MS: u64 = 2600;
pub const COPY_DONE_MS: u64 = 2500;
pub const DL_DONE_MS: u64 = 4000;
pub const BT_ON_MS: u64 = 3200;
pub const BT_OFF_MS: u64 = 2500;
pub const BT_LOW_MS: u64 = 4000;
/// "Pil azaldı" at or below this, once per connection.
pub const BT_LOW_PCT: i32 = 15;

/// app.js `mb()`: "1,25 GB", "3,4 MB", "12 KB" (never below 1 KB). A value that would be written as
/// 1024 goes to the next unit (the reference showed "1024 KB" and had no TB).
pub fn fmt_size(b: f64) -> String {
    let mut v = (b / 1024.0).max(1.0);
    for (unit, places) in [("KB", 0), ("MB", 1), ("GB", 2)] {
        let k = 10f64.powi(places);
        let r = (v * k).round() / k;
        if r < 1024.0 {
            return format!("{r:.*} {unit}", places as usize).replace('.', lang::point().encode_utf8(&mut [0; 4]));
        }
        v /= 1024.0;
    }
    format!("{v:.2} TB").replace('.', lang::point().encode_utf8(&mut [0; 4]))
}

/// How `paintAct` draws the first running transfer.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressView {
    pub copy: bool,
    pub title: String,
    /// Right-hand text: "%45" or "12,3 MB · 1,2 MB/sn", plus " · +N" for more transfers.
    pub meta: String,
    /// The bar's fill for a copy; `None` for a download (its total is unknown: the bar flows).
    pub pct: Option<u8>,
}

pub fn progress_view(prog: &[Transfer]) -> Option<ProgressView> {
    let first = prog.first()?;
    let more = prog.len() - 1;
    let more = if more > 0 { format!(" · +{more}") } else { String::new() };
    Some(match first {
        Transfer::Copy { pct } => ProgressView {
            copy: true,
            title: say!("Dosyalar kopyalanıyor", "Copying files").into(),
            meta: format!("{}{more}", lang::percent(pct)),
            pct: Some(*pct),
        },
        Transfer::Download { name, bytes, rate } => {
            let mut sub = fmt_size(*bytes as f64);
            if *rate > 1024.0 {
                sub.push_str(&sayf!(" · {}/sn", " · {}/s", fmt_size(*rate)));
            }
            ProgressView {
                copy: false,
                title: if name.is_empty() { say!("İndiriliyor", "Downloading").into() } else { name.clone() },
                meta: format!("{sub}{more}"),
                pct: None,
            }
        }
    })
}

/// `onActDone`: the banner for a finished transfer (title, second line).
pub fn done_banner(d: &TransferDone) -> (String, String) {
    match d {
        TransferDone::Copy => (say!("Kopyalama tamamlandı", "Copy finished").into(), String::new()),
        TransferDone::Download { name, size, .. } => {
            (name.clone(), sayf!("İndirildi · {} · göstermek için tıkla", "Downloaded · {} · click to show it", fmt_size(*size as f64)))
        }
    }
}

/// `onAct`: who just started using the camera, or else the microphone (a camera app that also
/// records sound is said once, as the camera). `Some((true, names))` for the camera.
pub fn new_users(old_cam: &[String], old_mic: &[String], cam: &[String], mic: &[String]) -> Option<(bool, String)> {
    let new_cam: Vec<&str> = cam.iter().filter(|n| !old_cam.contains(n)).map(String::as_str).collect();
    if !new_cam.is_empty() {
        return Some((true, new_cam.join(", ")));
    }
    let new_mic: Vec<&str> =
        mic.iter().filter(|n| !old_mic.contains(n) && !cam.contains(n)).map(String::as_str).collect();
    if !new_mic.is_empty() {
        return Some((false, new_mic.join(", ")));
    }
    None
}

/// `#pdot`'s title: "Kamera: Zoom · Mikrofon: Discord".
pub fn priv_tip(cam: &[String], mic: &[String]) -> String {
    let mut parts = Vec::new();
    if !cam.is_empty() {
        parts.push(sayf!("Kamera: {}", "Camera: {}", cam.join(", ")));
    }
    if !mic.is_empty() {
        parts.push(sayf!("Mikrofon: {}", "Microphone: {}", mic.join(", ")));
    }
    parts.join(" · ")
}

/// Browsers write a download into one of these and rename it at the end (helper.cs `tmpExt`).
pub fn is_tmp_download(file: &str) -> bool {
    let lower = file.to_lowercase();
    [".crdownload", ".part", ".partial", ".download", ".opdownload"].iter().any(|e| lower.ends_with(e))
}

/// The name shown for a temporary download file: without its temporary extension; Chrome's
/// "Unconfirmed 123.crdownload" placeholder reads as no name yet.
pub fn download_name(tmp_file: &str) -> String {
    let stem = tmp_file.rsplit_once('.').map_or(tmp_file, |(s, _)| s);
    if stem.starts_with("Unconfirmed ") { String::new() } else { stem.to_string() }
}

/// helper.cs `Progress()`: the download rate, smoothed (`rate * .6 + r * .4`), from the size
/// change over `dt` seconds. Readings closer than 0.2 s keep the old rate.
pub fn next_rate(rate: f64, prev: u64, size: u64, dt: f64) -> f64 {
    if dt <= 0.2 {
        return rate;
    }
    let r = (size as f64 - prev as f64).max(0.0) / dt;
    if rate == 0.0 { r } else { rate * 0.6 + r * 0.4 }
}

/// helper.cs `CopyPercent()`: Explorer's progress window title ("45% complete", "%45 tamamlandı").
/// No number reads as 0 (the window is there, the percentage not yet).
pub fn copy_pct(title: &str) -> u8 {
    let b = title.as_bytes();
    let digits_at = |i: usize| {
        let mut j = i;
        while j < b.len() && j - i < 3 && b[j].is_ascii_digit() {
            j += 1;
        }
        (j > i).then(|| (title[i..j].parse::<u16>().unwrap_or(0).min(100) as u8, j))
    };
    for i in 0..b.len() {
        // "%  45"
        if b[i] == b'%' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if let Some((v, _)) = digits_at(j) {
                return v;
            }
        }
        // "45 %": the number must start here (not inside a longer one)
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit())
            && let Some((v, mut j)) = digits_at(i)
        {
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b'%' {
                return v;
            }
        }
    }
    0
}

/// A paired classic Bluetooth device as the watcher sees it (helper.cs `Bt`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BtDevice {
    pub name: String,
    /// Class of Device major class; 4 is "Audio/Video" (headphones, earbuds, speakers).
    pub major: i32,
    pub on: bool,
    pub bat: i32,
}

/// helper.cs `BluetoothChanges()`: reports for audio devices whose connection or battery changed
/// since the last call. `sent` remembers what was last reported per device id; a device that is
/// first seen disconnected is only remembered, and one missing from `devices` is disconnected
/// (its report has no name).
pub fn bt_changes(sent: &mut HashMap<String, String>, devices: &[(String, BtDevice)]) -> Vec<HeadsetReport> {
    let mut out = Vec::new();
    for (id, b) in devices {
        if b.major != 4 {
            continue;
        }
        let bat = if b.on { b.bat } else { -1 };
        let state = format!("{}:{bat}", if b.on { 1 } else { 0 });
        let prev = sent.get(id);
        let first = prev.is_none();
        if first && !b.on {
            sent.insert(id.clone(), state);
            continue;
        }
        if prev == Some(&state) {
            continue;
        }
        sent.insert(id.clone(), state);
        out.push(HeadsetReport { id: id.clone(), name: b.name.clone(), on: b.on, bat, first });
    }
    // Off the list altogether (Bluetooth switched off, the device removed): Windows sends no
    // "disconnected" for it, so a device last reported connected is gone now.
    for (id, state) in sent.iter_mut() {
        if state.starts_with("1:") && !devices.iter().any(|(d, b)| d == id && b.major == 4) {
            *state = "0:-1".into();
            out.push(HeadsetReport { id: id.clone(), name: String::new(), on: false, bat: -1, first: false });
        }
    }
    out
}

/// The headset the island shows, and the banners `onBt` raises.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Headset {
    /// The connected headsets (id, name, battery or -1), the one connected last at the end.
    on: Vec<(String, String, i32)>,
    /// "Pil azaldı" already said for this connection (`ACT.low`).
    low: HashMap<String, bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadsetBanner {
    /// "Bağlandı · pil %N" with the battery ring.
    Connected { name: String, bat: i32 },
    Gone { name: String },
    Low { name: String, bat: i32 },
}

impl Headset {
    /// `onBt(b)`; `banners` is "btInfo is on" (the pill follows the report either way).
    pub fn apply(&mut self, b: &HeadsetReport, banners: bool) -> Option<HeadsetBanner> {
        let at = self.on.iter().position(|c| c.0 == b.id);
        let was = at.is_some();
        let mut name = b.name.clone();
        match at {
            Some(i) if b.on => self.on[i] = (b.id.clone(), b.name.clone(), b.bat),
            Some(i) => name = self.on.remove(i).1,
            None if b.on => self.on.push((b.id.clone(), b.name.clone(), b.bat)),
            None => {}
        }
        if b.first || !banners {
            return None;
        }
        if b.on && !was {
            self.low.insert(b.id.clone(), false);
            Some(HeadsetBanner::Connected { name: b.name.clone(), bat: b.bat })
        } else if !b.on && was {
            Some(HeadsetBanner::Gone { name })
        } else if b.on && b.bat >= 0 && b.bat <= BT_LOW_PCT && !self.low.get(&b.id).copied().unwrap_or(false) {
            self.low.insert(b.id.clone(), true);
            Some(HeadsetBanner::Low { name: b.name.clone(), bat: b.bat })
        } else {
            None
        }
    }

    /// `BT`: the headset shown, the one connected last of those still connected.
    pub fn cur(&self) -> Option<&(String, String, i32)> {
        self.on.last()
    }

    /// The headset's battery is low (`#infoBt.low`).
    pub fn low_now(&self) -> bool {
        self.cur().is_some_and(|c| c.2 >= 0 && c.2 <= BT_LOW_PCT)
    }

    pub fn clear(&mut self) {
        self.on.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn sizes() {
        // what rounds up to 1024 is written in the next unit
        assert_eq!(fmt_size(1_048_575.0), "1,0 MB");
        assert_eq!(fmt_size(1_047_552.0), "1023 KB");
        assert_eq!(fmt_size(1_073_741_823.0), "1,00 GB");
        assert_eq!(fmt_size(3072.0 * 1_073_741_824.0), "3,00 TB");
        assert_eq!(fmt_size(10.0), "1 KB");
        assert_eq!(fmt_size(5000.0), "5 KB");
        assert_eq!(fmt_size(3.5 * 1_048_576.0), "3,5 MB");
        assert_eq!(fmt_size(1.25 * 1_073_741_824.0), "1,25 GB");
    }

    #[test]
    fn progress_lines() {
        assert_eq!(progress_view(&[]), None);
        let v = progress_view(&[Transfer::Copy { pct: 45 }]).unwrap();
        assert_eq!((v.copy, v.title.as_str(), v.meta.as_str(), v.pct), (true, "Dosyalar kopyalanıyor", "%45", Some(45)));
        let v = progress_view(&[
            Transfer::Download { name: "".into(), bytes: 3 * 1_048_576, rate: 2.0 * 1_048_576.0 },
            Transfer::Copy { pct: 1 },
        ])
        .unwrap();
        assert_eq!(v.title, "İndiriliyor");
        assert_eq!(v.meta, "3,0 MB · 2,0 MB/sn · +1");
        assert_eq!(v.pct, None);
        // a slow trickle does not show its rate
        let v = progress_view(&[Transfer::Download { name: "a.zip".into(), bytes: 2048, rate: 900.0 }]).unwrap();
        assert_eq!(v.meta, "2 KB");
        assert_eq!(
            done_banner(&TransferDone::Download { name: "a.zip".into(), path: "x".into(), size: 2048 }),
            ("a.zip".into(), "İndirildi · 2 KB · göstermek için tıkla".into())
        );
        assert_eq!(done_banner(&TransferDone::Copy).0, "Kopyalama tamamlandı");
    }

    #[test]
    fn camera_before_microphone() {
        assert_eq!(new_users(&[], &[], &s(&["Zoom"]), &s(&["Zoom"])), Some((true, "Zoom".into())));
        assert_eq!(new_users(&s(&["Zoom"]), &[], &s(&["Zoom"]), &s(&["Zoom"])), None);
        assert_eq!(new_users(&[], &[], &[], &s(&["Discord", "Teams"])), Some((false, "Discord, Teams".into())));
        assert_eq!(new_users(&[], &s(&["Discord"]), &[], &s(&["Discord"])), None);
        assert_eq!(priv_tip(&s(&["Zoom"]), &s(&["Discord"])), "Kamera: Zoom · Mikrofon: Discord");
        assert_eq!(priv_tip(&[], &s(&["A", "B"])), "Mikrofon: A, B");
    }

    #[test]
    fn download_files() {
        assert!(is_tmp_download("x.zip.crdownload"));
        assert!(is_tmp_download("X.PART"));
        assert!(!is_tmp_download("x.zip"));
        assert_eq!(download_name("film.mkv.part"), "film.mkv");
        assert_eq!(download_name("Unconfirmed 81233.crdownload"), "");
        assert_eq!(next_rate(0.0, 0, 1000, 1.0), 1000.0);
        assert_eq!(next_rate(1000.0, 1000, 3000, 1.0), 1000.0 * 0.6 + 2000.0 * 0.4);
        assert_eq!(next_rate(500.0, 0, 1000, 0.1), 500.0);
    }

    #[test]
    fn copy_titles() {
        assert_eq!(copy_pct("45% complete"), 45);
        assert_eq!(copy_pct("%45 tamamlandı"), 45);
        assert_eq!(copy_pct("% 7 tamamlandı"), 7);
        assert_eq!(copy_pct("100 % complete"), 100);
        assert_eq!(copy_pct("Copying 3 items"), 0);
        assert_eq!(copy_pct(""), 0);
    }

    #[test]
    fn bluetooth_reports() {
        let mut sent = HashMap::new();
        let dev = |on, bat, major| BtDevice { name: "Buds".into(), major, on, bat };
        // first seen disconnected: remembered, not reported
        assert!(bt_changes(&mut sent, &[("a".into(), dev(false, -1, 4))]).is_empty());
        // not audio: ignored
        assert!(bt_changes(&mut sent, &[("k".into(), dev(true, 50, 5))]).is_empty());
        let r = bt_changes(&mut sent, &[("a".into(), dev(true, -1, 4))]);
        assert_eq!(r, vec![HeadsetReport { id: "a".into(), name: "Buds".into(), on: true, bat: -1, first: false }]);
        assert!(bt_changes(&mut sent, &[("a".into(), dev(true, -1, 4))]).is_empty());
        assert_eq!(bt_changes(&mut sent, &[("a".into(), dev(true, 80, 4))])[0].bat, 80);
        // connected when the watcher started: first
        let mut fresh = HashMap::new();
        assert!(bt_changes(&mut fresh, &[("a".into(), dev(true, 70, 4))])[0].first);
    }

    /// Switching Bluetooth off (or removing the headset) takes the device off Windows' list
    /// without an "off" report.
    #[test]
    fn a_device_off_the_list_is_gone() {
        let mut sent = HashMap::new();
        let on = BtDevice { name: "Buds".into(), major: 4, on: true, bat: 70 };
        bt_changes(&mut sent, &[("a".into(), on.clone())]);
        let r = bt_changes(&mut sent, &[]);
        assert_eq!((r.len(), r[0].id.as_str(), r[0].on, r[0].first), (1, "a", false, false));
        assert!(bt_changes(&mut sent, &[]).is_empty());
        // back again: a new connection, with its banner
        let r = bt_changes(&mut sent, &[("a".into(), on)]);
        assert!(r[0].on && !r[0].first);
    }

    #[test]
    fn two_headsets() {
        let rep = |id: &str, on, bat| HeadsetReport {
            id: id.into(),
            name: if on { id.to_uppercase() } else { String::new() },
            on,
            bat,
            first: false,
        };
        let mut h = Headset::default();
        h.apply(&rep("a", true, 60), true);
        h.apply(&rep("b", true, 80), true);
        assert_eq!(h.cur().unwrap().1, "B");
        // a battery report of the first one is not a new connection
        assert_eq!(h.apply(&rep("a", true, 59), true), None);
        assert_eq!(h.cur().unwrap().1, "B");
        // the second one goes: the first is still connected (its name is known from before)
        assert_eq!(h.apply(&rep("b", false, -1), true), Some(HeadsetBanner::Gone { name: "B".into() }));
        assert_eq!(h.cur(), Some(&("a".to_string(), "A".to_string(), 59)));
        assert_eq!(h.apply(&rep("a", false, -1), true), Some(HeadsetBanner::Gone { name: "A".into() }));
        assert!(h.cur().is_none());
    }

    #[test]
    fn headset_banners() {
        let rep = |on, bat, first| HeadsetReport { id: "a".into(), name: "Buds".into(), on, bat, first };
        let mut h = Headset::default();
        assert_eq!(h.apply(&rep(true, 60, true), true), None);
        assert!(h.cur().is_some());
        let mut h = Headset::default();
        assert_eq!(h.apply(&rep(true, 60, false), true), Some(HeadsetBanner::Connected { name: "Buds".into(), bat: 60 }));
        assert_eq!(h.apply(&rep(true, 50, false), true), None);
        assert_eq!(h.apply(&rep(true, 14, false), true), Some(HeadsetBanner::Low { name: "Buds".into(), bat: 14 }));
        assert!(h.low_now());
        assert_eq!(h.apply(&rep(true, 12, false), true), None);
        assert_eq!(h.apply(&rep(false, -1, false), true), Some(HeadsetBanner::Gone { name: "Buds".into() }));
        assert!(h.cur().is_none());
        // btInfo off: the state follows, no banners
        assert_eq!(h.apply(&rep(true, 60, false), false), None);
        assert!(h.cur().is_some());
    }
}
