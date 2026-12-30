//! What the shelf page shows about its files: Windows' type name, size, dates, picture size, the
//! icon (a thumbnail for pictures) and the info panel's big preview.
//!
//! One `adacik-shelf` thread per visit of the page ([`ShelfLook`]): it sleeps on its channel and
//! ends when the page drops the handle. Shell calls can take a while (network paths, a first
//! thumbnail of a big photo), so they never run on the UI thread; each file is answered with its
//! own [`Event::ShelfFile`] so the list fills in as it goes.
//!
//! COM: a single-threaded apartment. Some thumbnail and icon handlers are apartment-threaded; in
//! the MTA COM would start a host STA thread for them that then stays for the process' lifetime.
//! Nothing is kept across requests, so the thread never has to pump messages for anyone.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use adacik_core::event::{Event, EventSender, Pixels};
use adacik_core::shelf::FileFacts;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{GUID, HSTRING};

enum Ask {
    /// Facts and the list icon (fitting `px` x `px`) for each path.
    Files { paths: Vec<String>, px: u32 },
    /// The info panel's image: a picture's thumbnail fitting `w` x `h`, or the icon at `icon` px.
    Preview { path: String, w: u32, h: u32, icon: u32 },
}

/// The shelf page's reader thread; dropping it ends the thread (after the file it is on).
pub struct ShelfLook {
    tx: Sender<Ask>,
}

impl ShelfLook {
    /// `None` when the thread cannot start (the page then shows names only).
    pub fn start(events: EventSender) -> Option<ShelfLook> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("adacik-shelf".into())
            .stack_size(512 * 1024)
            .spawn(move || run(rx, events))
            .ok()?;
        Some(ShelfLook { tx })
    }

    pub fn files(&self, paths: Vec<String>, px: u32) {
        // Err only when the thread is gone; the rows keep their names then.
        let _ = self.tx.send(Ask::Files { paths, px });
    }

    pub fn preview(&self, path: String, w: u32, h: u32, icon: u32) {
        let _ = self.tx.send(Ask::Preview { path, w, h, icon });
    }
}

fn run(rx: Receiver<Ask>, events: EventSender) {
    // SAFETY: COM for the shell on this thread, released before it ends.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    type Preview = Option<(String, u32, u32, u32)>;
    fn take(a: Ask, files: &mut VecDeque<(String, u32)>, preview: &mut Preview) {
        match a {
            Ask::Files { paths, px } => files.extend(paths.into_iter().map(|p| (p, px))),
            // Only the newest selection matters: arrowing through the list skips the ones between.
            Ask::Preview { path, w, h, icon } => *preview = Some((path, w, h, icon)),
        }
    }
    let mut files: VecDeque<(String, u32)> = VecDeque::new();
    let mut preview: Preview = None;
    'outer: loop {
        if files.is_empty() && preview.is_none() {
            match rx.recv() {
                Ok(a) => take(a, &mut files, &mut preview),
                Err(_) => break,
            }
        }
        // Whatever else is queued, so a new selection jumps ahead of the remaining files.
        loop {
            match rx.try_recv() {
                Ok(a) => take(a, &mut files, &mut preview),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }
        if let Some((path, w, h, icon)) = preview.take() {
            let image = preview_image(&path, w, h, icon);
            events.send(Event::ShelfPreview { path, image });
        } else if let Some((path, px)) = files.pop_front() {
            events.send(Event::ShelfFile(Box::new(facts(path, px))));
        }
    }
    // SAFETY: balances the CoInitializeEx above.
    unsafe { CoUninitialize() };
}

// Shell property keys (propkey.h).
const PKEY_PERCEIVED_TYPE: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x28636aa6_953d_11d2_b5d6_00c04fd918d0), pid: 9 };
const PKEY_IMAGE_WIDTH: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x6444048f_4c8b_11d1_8b70_080036b11a03), pid: 3 };
const PKEY_IMAGE_HEIGHT: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x6444048f_4c8b_11d1_8b70_080036b11a03), pid: 4 };
/// `PERCEIVED_TYPE_IMAGE`.
const PERCEIVED_IMAGE: i32 = 2;

fn facts(path: String, px: u32) -> FileFacts {
    let Ok(meta) = std::fs::metadata(&path) else {
        return FileFacts { path, ..Default::default() };
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let dir = meta.is_dir();
    let h = HSTRING::from(path.as_str());
    let (image, dims) = if dir { (false, None) } else { picture(&h) };
    let icon = crate::img::shell_image_fit(&h, px, px, !image)        .map(|(rgba, w, h)| adacik_core::shelf::fit(Pixels { w, h, rgba }, px, px));
    FileFacts {
        kind: type_name(&path),
        path,
        exists: true,
        dir,
        size: if dir { 0 } else { meta.len() },
        modified,
        image,
        dims,
        icon,
    }
}

/// Whether the shell counts the file as a picture, and its pixel size when the property handler
/// knows it (read from the header, the picture is not decoded).
fn picture(path: &HSTRING) -> (bool, Option<(u32, u32)>) {
    // SAFETY: COM calls on this thread's apartment; the item is released when dropped.
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(path, None) else { return (false, None) };
        let image = item.GetInt32(&PKEY_PERCEIVED_TYPE).map(|t| t == PERCEIVED_IMAGE).unwrap_or(false);
        if !image {
            return (false, None);
        }
        let dims = match (item.GetUInt32(&PKEY_IMAGE_WIDTH), item.GetUInt32(&PKEY_IMAGE_HEIGHT)) {
            (Ok(w), Ok(h)) if w > 0 && h > 0 => Some((w, h)),
            _ => None,
        };
        (true, dims)
    }
}

/// Explorer's "Type" for the file (`SHGFI_TYPENAME`), in the user's language; empty when the
/// shell has none.
fn type_name(path: &str) -> String {
    use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_TYPENAME, SHGetFileInfoW};
    let w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `w` is NUL-terminated and outlives the call; `sfi` is ours.
    unsafe {
        let mut sfi: SHFILEINFOW = std::mem::zeroed();
        if SHGetFileInfoW(w.as_ptr(), 0, &mut sfi, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME) == 0 {
            return String::new();
        }
        let n = sfi.szTypeName.iter().position(|&c| c == 0).unwrap_or(sfi.szTypeName.len());
        String::from_utf16_lossy(&sfi.szTypeName[..n])
    }
}

fn preview_image(path: &str, w: u32, h: u32, icon: u32) -> Option<Pixels> {
    if !std::path::Path::new(path).exists() {
        return None;
    }
    let p = HSTRING::from(path);
    let (image, _) = picture(&p);
    let (bw, bh) = if image { (w, h) } else { (icon, icon) };
    let (rgba, w, h) = crate::img::shell_image_fit(&p, bw, bh, !image)?;
    // Cached thumbnails come back bigger than asked for.
    Some(adacik_core::shelf::fit(Pixels { w, h, rgba }, bw, bh))
}
