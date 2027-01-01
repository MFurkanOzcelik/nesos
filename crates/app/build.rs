//! Puts the app's icon into the exe, so that Explorer and Task Manager show it. The linker takes a
//! compiled resource file; the few records an icon needs are written here rather than bringing in
//! a crate, or needing the SDK's rc.exe.

use std::{env, fs, path::PathBuf};

const ICO: &str = "../../installer/nesos.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

/// Appends one resource (RESOURCEHEADER with numeric type and name, then its data).
fn record(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // header size
    for v in [0xffff, kind, 0xffff, id] {
        res.extend(v.to_le_bytes());
    }
    res.extend([0; 16]); // data version, flags, language (neutral), version, characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICO}");
    let ico = fs::read(ICO).expect("the app icon");
    let u16_at = |i: usize| u16::from_le_bytes(ico[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(ico[i..i + 4].try_into().unwrap()) as usize;

    let mut res = Vec::new();
    record(&mut res, 0, 0, &[]); // marks a 32-bit resource file
    // The group is the .ico's own directory, with each picture's file offset replaced by its id.
    let mut group = ico[..6].to_vec();
    for i in 0..u16_at(4) {
        let e = 6 + usize::from(i) * 16;
        let (len, at) = (u32_at(e + 8), u32_at(e + 12));
        record(&mut res, RT_ICON, i + 1, &ico[at..at + len]);
        group.extend(&ico[e..e + 12]);
        group.extend((i + 1).to_le_bytes());
    }
    record(&mut res, RT_GROUP_ICON, 1, &group);

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icon.res");
    fs::write(&out, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
