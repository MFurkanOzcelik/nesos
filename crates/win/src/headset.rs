//! Bluetooth headphones (helper.cs `WatchBluetooth`, `Battery`, `BluetoothChanges`).
//!
//! A WinRT `DeviceWatcher` on paired classic Bluetooth association endpoints says when a device
//! connects or disconnects (`System.Devices.Aep.IsConnected`). For a connected audio device a
//! second watcher, on the device nodes of its container, carries the battery level Windows fills
//! in for hands-free headsets (`{104EA319-...} 2`) and reports when it changes.
//!
//! The endpoint alone is not to be believed: when Bluetooth is switched off, or the PC shut down,
//! with a headset connected, Windows leaves its endpoint "connected", also after the next start.
//! The device nodes know better, so a headset counts only while one of them is connected too.
//!
//! helper.cs re-read the battery every 10 s (unknown) / 60 s (known) with `FindAllAsync`; here the
//! watcher's `Updated` events replace that polling, so nothing runs on a timer. One worker thread
//! in the multithreaded apartment sleeps on a channel; the WinRT handlers (on pool threads) only
//! post to it.
//!
//! `ADACIK_TEST_BT=1` replaces the watchers with a scripted headset (connect at 80 %, battery at
//! 12 %, disconnect) to try the banners without real hardware.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use adacik_core::activity::{BtDevice, HeadsetReport, bt_changes};
use adacik_core::event::{Event, EventSender};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher,
};
use windows::Foundation::Collections::{IIterable, IMapView};
use windows::Foundation::{IPropertyValue, PropertyType, TypedEventHandler};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{GUID, HSTRING, IInspectable, Interface};

const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";
const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
/// `DEVPKEY_Device_IsConnected` of a device node.
const NODE_ON: &str = "{83DA6326-97A6-4088-9453-A1923F573B29} 15";
/// Classic Bluetooth (BR/EDR) protocol, paired devices only (helper.cs's filter).
const AEP_FILTER: &str = "System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True";

#[derive(Default)]
struct Props {
    on: Option<bool>,
    major: Option<i32>,
    container: Option<String>,
}

enum Msg {
    /// An endpoint was added (with its name) or updated.
    Aep { id: String, name: Option<String>, props: Props },
    AepRemoved(String),
    AepReady,
    /// A device node of a headset's container was added or updated: what it told of itself.
    Node { container: String, node: String, on: Option<bool>, bat: Option<i32> },
    NodeRemoved { container: String, node: String },
    /// All of the container's nodes there are now have been told.
    NodesReady(String),
    Stop,
}

/// Stops the worker when dropped (the "btInfo" switch went off).
pub struct HeadsetWatch(Sender<Msg>);

impl Drop for HeadsetWatch {
    fn drop(&mut self) {
        // Err only when the worker already ended.
        let _ = self.0.send(Msg::Stop);
    }
}

pub fn spawn_headset_watch(tx: EventSender) -> Option<HeadsetWatch> {
    let (mtx, mrx) = mpsc::channel();
    let own = mtx.clone();
    std::thread::Builder::new()
        .name("adacik-bt".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            if std::env::var_os("ADACIK_TEST_BT").is_some() {
                scripted(tx, mrx);
                return;
            }
            // SAFETY: first call on this thread; joins the multithreaded apartment for its lifetime.
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            run(tx, own, mrx);
        })
        .ok()?;
    Some(HeadsetWatch(mtx))
}

fn value(map: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<IPropertyValue> {
    let v = map.Lookup(&HSTRING::from(key)).ok()?;
    v.cast::<IPropertyValue>().ok()
}

fn int_of(v: &IPropertyValue) -> Option<i32> {
    let t = v.Type().ok()?;
    match t {
        PropertyType::UInt8 => v.GetUInt8().ok().map(i32::from),
        PropertyType::Int16 => v.GetInt16().ok().map(i32::from),
        PropertyType::UInt16 => v.GetUInt16().ok().map(i32::from),
        PropertyType::Int32 => v.GetInt32().ok(),
        PropertyType::UInt32 => v.GetUInt32().ok().map(|x| x.min(i32::MAX as u32) as i32),
        _ => None,
    }
}

fn guid_text(g: GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5],
        g.data4[6], g.data4[7]
    )
}

fn props_of(map: windows::core::Result<IMapView<HSTRING, IInspectable>>) -> Props {
    let Ok(map) = map else { return Props::default() };
    Props {
        on: value(&map, CONNECTED).and_then(|v| v.GetBoolean().ok()),
        major: value(&map, MAJOR).and_then(|v| int_of(&v)),
        container: value(&map, CONTAINER).and_then(|v| v.GetGuid().ok()).map(guid_text),
    }
}

fn node_msg(container: &str, id: windows::core::Result<HSTRING>, map: windows::core::Result<IMapView<HSTRING, IInspectable>>) -> windows::core::Result<Msg> {
    let map = map?;
    Ok(Msg::Node {
        container: container.to_string(),
        node: id?.to_string_lossy(),
        on: value(&map, NODE_ON).and_then(|v| v.GetBoolean().ok()),
        bat: value(&map, BATTERY).and_then(|v| int_of(&v)).filter(|b| (0..=100).contains(b)),
    })
}

fn names(list: &[&str]) -> IIterable<HSTRING> {
    IIterable::from(list.iter().map(|s| HSTRING::from(*s)).collect::<Vec<_>>())
}

/// A started watcher and its handler registrations (removed before it is let go).
struct Watch {
    w: DeviceWatcher,
    tokens: [i64; 4],
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Errors only if the watcher is already stopped / the handler gone: nothing to undo then.
        let _ = self.w.Stop();
        let _ = self.w.RemoveAdded(self.tokens[0]);
        let _ = self.w.RemoveUpdated(self.tokens[1]);
        let _ = self.w.RemoveRemoved(self.tokens[2]);
        let _ = self.w.RemoveEnumerationCompleted(self.tokens[3]);
    }
}

fn aep_watch(post: &Sender<Msg>) -> windows::core::Result<Watch> {
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from(AEP_FILTER),
        &names(&[CONNECTED, MAJOR, CONTAINER]),
        DeviceInformationKind::AssociationEndpoint,
    )?;
    let p = post.clone();
    let added = w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, d| {
        if let Some(d) = d.as_ref() {
            let _ = p.send(Msg::Aep {
                id: d.Id()?.to_string_lossy(),
                name: Some(d.Name()?.to_string_lossy()),
                props: props_of(d.Properties()),
            });
        }
        Ok(())
    }))?;
    let p = post.clone();
    let updated = w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let _ = p.send(Msg::Aep { id: u.Id()?.to_string_lossy(), name: None, props: props_of(u.Properties()) });
        }
        Ok(())
    }))?;
    let p = post.clone();
    let removed = w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let _ = p.send(Msg::AepRemoved(u.Id()?.to_string_lossy()));
        }
        Ok(())
    }))?;
    let p = post.clone();
    let done = w.EnumerationCompleted(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(move |_, _| {
        let _ = p.send(Msg::AepReady);
        Ok(())
    }))?;
    w.Start()?;
    Ok(Watch { w, tokens: [added, updated, removed, done] })
}

/// The device nodes of one headset (its container): whether it is really there, and its battery.
fn node_watch(post: &Sender<Msg>, container: &str) -> windows::core::Result<Watch> {
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from(format!("System.Devices.ContainerId:=\"{{{container}}}\"")),
        &names(&[BATTERY, NODE_ON]),
        DeviceInformationKind::Device,
    )?;
    let (p, c) = (post.clone(), container.to_string());
    let added = w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, d| {
        if let Some(d) = d.as_ref() {
            let _ = p.send(node_msg(&c, d.Id(), d.Properties())?);
        }
        Ok(())
    }))?;
    let (p, c) = (post.clone(), container.to_string());
    let updated = w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let _ = p.send(node_msg(&c, u.Id(), u.Properties())?);
        }
        Ok(())
    }))?;
    let (p, c) = (post.clone(), container.to_string());
    let removed = w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let _ = p.send(Msg::NodeRemoved { container: c.clone(), node: u.Id()?.to_string_lossy() });
        }
        Ok(())
    }))?;
    let (p, c) = (post.clone(), container.to_string());
    let done = w.EnumerationCompleted(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(move |_, _| {
        let _ = p.send(Msg::NodesReady(c.clone()));
        Ok(())
    }))?;
    w.Start()?;
    Ok(Watch { w, tokens: [added, updated, removed, done] })
}

/// What a headset's device nodes have told so far: (connected, battery) of each.
#[derive(Default)]
struct Nodes {
    list: HashMap<String, (bool, Option<i32>)>,
    ready: bool,
}

impl Nodes {
    /// An update tells only what changed; the rest stays.
    fn put(&mut self, node: String, on: Option<bool>, bat: Option<i32>) {
        let n = self.list.entry(node).or_default();
        n.0 = on.unwrap_or(n.0);
        n.1 = bat.or(n.1);
    }

    /// `None`: not known yet. A headset without any node is taken at its endpoint's word.
    fn on(&self) -> Option<bool> {
        self.ready.then(|| self.list.is_empty() || self.list.values().any(|n| n.0))
    }

    fn battery(&self) -> i32 {
        self.list.values().filter_map(|n| n.1).max().unwrap_or(-1)
    }
}

struct Dev {
    name: String,
    major: i32,
    on: bool,
    container: Option<String>,
}

fn run(tx: EventSender, post: Sender<Msg>, rx: Receiver<Msg>) {
    let Ok(aep) = aep_watch(&post) else { return };
    let mut devs: HashMap<String, Dev> = HashMap::new();
    // By container, for the headsets whose endpoint says connected.
    let mut heads: HashMap<String, (Watch, Nodes)> = HashMap::new();
    let mut sent: HashMap<String, String> = HashMap::new();
    let mut ready = false;
    while let Ok(m) = rx.recv() {
        match m {
            Msg::Stop => break,
            Msg::Aep { id, name, props } => {
                let d = devs.entry(id).or_insert_with(|| Dev { name: String::new(), major: -1, on: false, container: None });
                if let Some(n) = name {
                    d.name = n;
                }
                if let Some(v) = props.on {
                    d.on = v;
                }
                if let Some(v) = props.major {
                    d.major = v;
                }
                if props.container.is_some() {
                    d.container = props.container;
                }
            }
            Msg::AepRemoved(id) => {
                devs.remove(&id);
            }
            Msg::AepReady => ready = true,
            Msg::Node { container, node, on, bat } => {
                if let Some((_, n)) = heads.get_mut(&container) {
                    n.put(node, on, bat);
                }
            }
            Msg::NodeRemoved { container, node } => {
                if let Some((_, n)) = heads.get_mut(&container) {
                    n.list.remove(&node);
                }
            }
            Msg::NodesReady(container) => {
                if let Some((_, n)) = heads.get_mut(&container) {
                    n.ready = true;
                }
            }
        }
        // Node watchers exactly for the audio devices whose endpoint says connected.
        let want: Vec<String> =
            devs.values().filter(|d| d.on && d.major == 4).filter_map(|d| d.container.clone()).collect();
        heads.retain(|c, _| want.contains(c));
        for c in want {
            if !heads.contains_key(&c)
                && let Ok(w) = node_watch(&post, &c)
            {
                heads.insert(c, (w, Nodes::default()));
            }
        }
        if !ready {
            continue;
        }
        let mut list: Vec<(String, BtDevice)> = devs
            .iter()
            .filter_map(|(id, d)| {
                let nodes = d.container.as_ref().and_then(|c| heads.get(c)).map(|(_, n)| n);
                // Left out until its nodes have answered: a moment of "disconnected" at the start
                // would make a banner of a headset that was there all along.
                let on = d.on && nodes.map_or(Some(true), Nodes::on)?;
                let bat = nodes.map_or(-1, Nodes::battery);
                Some((id.clone(), BtDevice { name: d.name.clone(), major: d.major, on, bat }))
            })
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        for r in bt_changes(&mut sent, &list) {
            tx.send(Event::Headset(r));
        }
    }
    drop(heads);
    drop(aep);
}

/// `ADACIK_TEST_BT`: a made-up headset, so the banners can be seen without one.
fn scripted(tx: EventSender, rx: Receiver<Msg>) {
    let report = |on: bool, bat: i32| HeadsetReport {
        id: "test".into(),
        name: "Test Kulaklık".into(),
        on,
        bat,
        first: false,
    };
    let steps = [(3, report(true, 80)), (6, report(true, 12)), (6, report(false, -1))];
    for (wait, r) in steps {
        match rx.recv_timeout(Duration::from_secs(wait)) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                tx.send(Event::Headset(r));
            }
            _ => return,
        }
    }
    let _ = rx.recv();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_decide() {
        let mut n = Nodes::default();
        n.put("a".into(), Some(false), Some(68));
        assert_eq!(n.on(), None);
        n.ready = true;
        // the endpoint said connected, every node says it is gone
        assert_eq!(n.on(), Some(false));
        n.put("b".into(), Some(true), None);
        assert_eq!((n.on(), n.battery()), (Some(true), 68));
        // an update about something else changes neither
        n.put("b".into(), None, None);
        n.put("a".into(), None, Some(55));
        assert_eq!((n.on(), n.battery()), (Some(true), 55));
        n.put("b".into(), Some(false), None);
        assert_eq!(n.on(), Some(false));
        assert_eq!(Nodes { ready: true, ..Default::default() }.on(), Some(true));
    }

    /// What the watcher says about this PC's headsets. Meant for the state it once got wrong: a
    /// headset was connected, then Bluetooth was switched off, and nothing may be reported.
    /// `cargo test -p adacik-win --lib headset -- --ignored --nocapture`
    #[test]
    #[ignore = "depends on the PC"]
    fn headsets_of_this_pc() {
        let (tx, rx) = adacik_core::event::channel();
        let _watch = spawn_headset_watch(tx);
        std::thread::sleep(Duration::from_secs(4));
        rx.drain(|e| {
            if let Event::Headset(r) = e {
                println!("{} connected: {} battery: {} at start: {}", r.name, r.on, r.bat, r.first);
            }
        });
    }
}
