//! Bluetooth headphones (helper.cs `WatchBluetooth`, `Battery`, `BluetoothChanges`).
//!
//! A WinRT `DeviceWatcher` on paired classic Bluetooth association endpoints says when a device
//! connects or disconnects (`System.Devices.Aep.IsConnected`). For a connected audio device a
//! second watcher, on the device nodes of its container, carries the battery level Windows fills
//! in for hands-free headsets (`{104EA319-...} 2`) and reports when it changes.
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
    /// A device node of a headset's container reported its battery (or lost it: `None`).
    Bat { container: String, node: String, bat: Option<i32> },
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

fn battery_of(map: windows::core::Result<IMapView<HSTRING, IInspectable>>) -> Option<i32> {
    value(&map.ok()?, BATTERY).and_then(|v| int_of(&v)).filter(|b| (0..=100).contains(b))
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

/// The device nodes of one headset (its container), for the battery level.
fn battery_watch(post: &Sender<Msg>, container: &str) -> windows::core::Result<Watch> {
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from(format!("System.Devices.ContainerId:=\"{{{container}}}\"")),
        &names(&[BATTERY]),
        DeviceInformationKind::Device,
    )?;
    let (p, c) = (post.clone(), container.to_string());
    let added = w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, d| {
        if let Some(d) = d.as_ref() {
            let _ = p.send(Msg::Bat { container: c.clone(), node: d.Id()?.to_string_lossy(), bat: battery_of(d.Properties()) });
        }
        Ok(())
    }))?;
    let (p, c) = (post.clone(), container.to_string());
    let updated = w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let bat = battery_of(u.Properties());
            // An update without the property is about something else; keep the last level.
            if bat.is_some() {
                let _ = p.send(Msg::Bat { container: c.clone(), node: u.Id()?.to_string_lossy(), bat });
            }
        }
        Ok(())
    }))?;
    let (p, c) = (post.clone(), container.to_string());
    let removed = w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, u| {
        if let Some(u) = u.as_ref() {
            let _ = p.send(Msg::Bat { container: c.clone(), node: u.Id()?.to_string_lossy(), bat: None });
        }
        Ok(())
    }))?;
    let done = w.EnumerationCompleted(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(|_, _| Ok(())))?;
    w.Start()?;
    Ok(Watch { w, tokens: [added, updated, removed, done] })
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
    // Container -> its watcher and the battery each of its nodes reported.
    let mut bats: HashMap<String, (Watch, HashMap<String, i32>)> = HashMap::new();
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
            Msg::Bat { container, node, bat } => {
                if let Some((_, nodes)) = bats.get_mut(&container) {
                    match bat {
                        Some(b) => nodes.insert(node, b),
                        None => nodes.remove(&node),
                    };
                }
            }
        }
        // Battery watchers exactly for the connected audio devices.
        let want: Vec<String> =
            devs.values().filter(|d| d.on && d.major == 4).filter_map(|d| d.container.clone()).collect();
        bats.retain(|c, _| want.contains(c));
        for c in want {
            if !bats.contains_key(&c)
                && let Ok(w) = battery_watch(&post, &c)
            {
                bats.insert(c, (w, HashMap::new()));
            }
        }
        if !ready {
            continue;
        }
        let mut list: Vec<(String, BtDevice)> = devs
            .iter()
            .map(|(id, d)| {
                let bat = d
                    .container
                    .as_ref()
                    .and_then(|c| bats.get(c))
                    .and_then(|(_, nodes)| nodes.values().copied().max())
                    .unwrap_or(-1);
                (id.clone(), BtDevice { name: d.name.clone(), major: d.major, on: d.on, bat })
            })
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        for r in bt_changes(&mut sent, &list) {
            tx.send(Event::Headset(r));
        }
    }
    drop(bats);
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
