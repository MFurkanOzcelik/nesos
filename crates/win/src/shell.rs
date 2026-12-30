//! Quick launch: opening a shortcut, the folder picker of "Gözat" and the shortcuts' icons
//! (main.js `launch`, `browse`, `icon:get`). Each runs on its own short-lived thread, so the
//! island keeps drawing while the shell works (network paths can take seconds) and nothing of
//! it stays around afterwards.

use std::path::{Path, PathBuf};

use adacik_core::event::{Event, EventSender, Pixels};
use adacik_core::{launch, notif};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_RoamingAppData, FOLDERID_Videos, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::core::{GUID, HSTRING};

fn known(id: &GUID) -> Option<String> {
    // SAFETY: the returned string is ours and freed with CoTaskMemFree after copying.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// main.js `tok`: a whole target written as `%name%` is one of Electron's `app.getPath` names
/// (`%downloads%` for the Downloads shortcut); anything else stays as it is.
pub fn resolve(t: &str) -> String {
    let Some(name) = t.strip_prefix('%').and_then(|r| r.strip_suffix('%')) else { return t.to_string() };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return t.to_string();
    }
    let id = match name {
        "home" => &FOLDERID_Profile,
        "appData" => &FOLDERID_RoamingAppData,
        "desktop" => &FOLDERID_Desktop,
        "documents" => &FOLDERID_Documents,
        "downloads" => &FOLDERID_Downloads,
        "music" => &FOLDERID_Music,
        "pictures" => &FOLDERID_Pictures,
        "videos" => &FOLDERID_Videos,
        "temp" => return std::env::temp_dir().to_string_lossy().trim_end_matches('\\').to_string(),
        _ => return t.to_string(),
    };
    known(id).unwrap_or_else(|| t.to_string())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// main.js `launch`: paths open with their program (`shell.openPath`), links with theirs
/// (`openExternal`), anything else is handed to Windows the way `start` would (program names on
/// the PATH or in App Paths, such as `wt.exe`). One ShellExecute covers all three; it shows
/// Windows' own message when the target does not exist, as `start` did.
pub fn launch(target: &str) {
    let t = resolve(target);
    // Err only when the thread cannot start; nothing is launched then.
    let _ = std::thread::Builder::new().name("adacik-launch".into()).stack_size(256 * 1024).spawn(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        const SW_SHOWNORMAL: i32 = 1;
        // SAFETY: COM for the shell's verbs on this thread, released before it ends; the wide
        // strings outlive the call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let (verb, file) = (wide("open"), wide(&t));
            ShellExecuteW(0, verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
            CoUninitialize();
        }
    });
}

/// main.js `browse`: `showOpenDialog({ properties: ['openFile', 'openDirectory'] })`, which on
/// Windows is a folder picker (a dialog cannot be both there). Owned by the island; `done` gets
/// the folder, or `None` on cancel, on the dialog's thread. False when the thread did not start.
pub fn browse_folder(owner: isize, done: impl FnOnce(Option<String>) + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("adacik-browse".into())
        .spawn(move || {
            // SAFETY: COM on this thread for the dialog, released before the thread ends.
            let r = unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let r = (|| -> Option<String> {
                    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                    let o = d.GetOptions().ok()?;
                    d.SetOptions(o | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
                    d.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _))).ok()?;
                    let item = d.GetResult().ok()?;
                    let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                    let s = p.to_string().ok();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })();
                CoUninitialize();
                r
            };
            done(r);
        })
        .is_ok()
}

/// main.js `phone:browse`: `showOpenDialog({ properties: ['openFile', 'multiSelections'] })`.
/// Owned by the island; `done` gets the chosen files (empty on cancel) on the dialog's thread.
/// False when the thread did not start.
pub fn browse_files(owner: isize, done: impl FnOnce(Vec<String>) + Send + 'static) -> bool {
    use windows::Win32::UI::Shell::FOS_ALLOWMULTISELECT;
    std::thread::Builder::new()
        .name("adacik-browse".into())
        .spawn(move || {
            // SAFETY: COM on this thread for the dialog, released before the thread ends.
            let r = unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let r = (|| -> Option<Vec<String>> {
                    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                    let o = d.GetOptions().ok()?;
                    d.SetOptions(o | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM).ok()?;
                    d.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _))).ok()?;
                    let items = d.GetResults().ok()?;
                    let mut out = Vec::new();
                    for i in 0..items.GetCount().ok()? {
                        let Ok(item) = items.GetItemAt(i) else { continue };
                        let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
                        if let Ok(s) = p.to_string() {
                            out.push(s);
                        }
                        CoTaskMemFree(Some(p.0 as *const _));
                    }
                    Some(out)
                })();
                CoUninitialize();
                r
            };
            done(r.unwrap_or_default());
        })
        .is_ok()
}

/// The Downloads folder (`app.getPath('downloads')`); `ADACIK_DOWNLOADS` replaces it for trying
/// things out without writing into the real one.
pub fn downloads_dir() -> Option<std::path::PathBuf> {
    if let Ok(d) = std::env::var("ADACIK_DOWNLOADS")
        && !d.is_empty()
    {
        return Some(d.into());
    }
    known(&FOLDERID_Downloads).map(Into::into)
}

/// Side of a stored favicon (`launchIcons`): big enough for the 36 px tile at 250 % scaling
/// once Windows' Fant filter resizes it, small enough to keep the state file light.
const FAVICON_STORE_PX: u32 = 96;

/// Fetches a web link's favicon (`adacik_net::favicon::fetch`, passed in so this crate stays
/// free of the network one): the first answer the given check accepts; `Ok(None)` when the site
/// has none, `Err(())` when it could not be reached.
pub type FaviconFetch = fn(&str, &dyn Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>, ()>;

/// main.js `icon:get` for each source, made `px` square (the tiles' physical size, so the
/// renderer draws them 1:1): a file's or folder's icon when it exists, a Start menu app's
/// (`shell:AppsFolder\<aid>`) icon and display name, a web link's favicon from the state file
/// (`state`, `launchIcons`) or, once per site, from the site itself (`fetch`). Answers with
/// [`Event::LaunchIcons`]: the local ones first, then (when some had to be fetched) the fetched
/// ones. Sources without an icon are left out.
pub fn launch_icons(tx: EventSender, sources: Vec<String>, px: u32, state: Option<PathBuf>, fetch: FaviconFetch) {
    // Err only when the thread cannot start; the page keeps its glyphs then.
    let _ = std::thread::Builder::new().name("adacik-icons".into()).stack_size(512 * 1024).spawn(move || {
        // SAFETY: COM for the shell on this thread, released before it ends.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // Favicons decode through WinRT's BitmapDecoder.
        crate::ocr::winrt();
        let px = px.clamp(16, 256);
        let mut icons: Vec<(String, Pixels)> = Vec::new();
        let mut names: Vec<(String, String)> = Vec::new();
        // web sources by origin, in order
        let mut web: Vec<(String, Vec<String>)> = Vec::new();
        for src in sources {
            if let Some(o) = launch::origin(&src) {
                match web.iter_mut().find(|(k, _)| *k == o) {
                    Some((_, v)) => v.push(src),
                    None => web.push((o, vec![src])),
                }
                continue;
            }
            let app = launch::apps_folder_id(&src).is_some();
            let p = resolve(&src);
            if !app && !Path::new(&p).exists() {
                continue;
            }
            let path = HSTRING::from(p.as_str());
            if app && let Some(n) = display_name(&path) {
                names.push((src.clone(), n));
            }
            // Made at the exact size by the shell (it picks the icon's nearest size and scales it
            // smoothly); `fit` only guards against a bigger answer.
            if let Some((rgba, w, h)) = crate::img::shell_image_fit(&path, px, px, true) {
                icons.push((src, adacik_core::shelf::fit(Pixels { w, h, rgba }, px, px)));
            }
        }
        // Stored favicons; "" = the site has none (not asked again).
        let keys: Vec<String> = web.iter().map(|(o, _)| format!("w:{o}")).collect();
        let stored = match &state {
            Some(p) if !keys.is_empty() => notif::read_icons(p, &keys),
            _ => Vec::new(),
        };
        let mut missing = Vec::new();
        for (o, srcs) in web {
            match stored.iter().find(|(k, _)| k.strip_prefix("w:") == Some(o.as_str())) {
                Some((_, b64)) => {
                    if let Some(p) = notif::base64_decode(b64).and_then(|png| favicon_at(&png, px)) {
                        icons.extend(srcs.into_iter().map(|s| (s, p.clone())));
                    }
                }
                None => missing.push((o, srcs)),
            }
        }
        drop(stored);
        let done = missing.is_empty();
        tx.send(Event::LaunchIcons { icons, names, favicons: Vec::new(), done });
        if !done {
            // Once per site: the UI caches the answer (also "none"); only an unreachable site is
            // asked again on a later visit. One site after the other, never in parallel.
            let mut icons = Vec::new();
            let mut favicons = Vec::new();
            let usable = |b: &[u8]| crate::img::decode_icon(b, 1, 1).is_some();
            for (o, srcs) in missing {
                let Ok(got) = fetch(&srcs[0], &usable) else { continue };
                let png = got
                    .and_then(|b| crate::img::decode_icon(&b, 0, FAVICON_STORE_PX))
                    .and_then(|(rgba, side)| crate::img::encode_png(&rgba, side, side));
                match png {
                    Some(png) => {
                        if let Some(p) = favicon_at(&png, px) {
                            icons.extend(srcs.into_iter().map(|s| (s, p.clone())));
                        }
                        favicons.push((o, notif::base64_encode(&png)));
                    }
                    None => favicons.push((o, String::new())),
                }
            }
            tx.send(Event::LaunchIcons { icons, names: Vec::new(), favicons, done: true });
        }
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    });
}

/// Reads the Start menu's programs (what `Get-StartApps` lists: shortcuts and packaged apps; main.js
/// walked the shortcut folders only) and answers with [`Event::StartApps`].
pub fn start_apps(tx: EventSender) {
    // Err only when the thread cannot start; the page keeps saying that it is loading.
    let _ = std::thread::Builder::new().name("adacik-start".into()).stack_size(512 * 1024).spawn(move || {
        // SAFETY: COM for the shell on this thread, released before it ends.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        tx.send(Event::StartApps(adacik_core::start::tidy(apps_folder().unwrap_or_default())));
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    });
}

/// Everything in Windows' Apps folder: display name and id.
fn apps_folder() -> windows::core::Result<Vec<adacik_core::start::App>> {
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN, SIGDN_NORMALDISPLAY,
        SIGDN_PARENTRELATIVEPARSING,
    };
    let text = |it: &IShellItem, what: SIGDN| {
        // SAFETY: the returned string is ours and freed after copying.
        unsafe {
            let p = it.GetDisplayName(what).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    };
    let mut out = Vec::new();
    // SAFETY: COM calls on this thread's apartment; `one` and `got` outlive each call.
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut one = [None];
            let mut got = 0;
            if items.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(it) = one[0].take() else { break };
            if let (Some(name), Some(id)) = (text(&it, SIGDN_NORMALDISPLAY), text(&it, SIGDN_PARENTRELATIVEPARSING)) {
                out.push(adacik_core::start::App { name, id });
            }
        }
    }
    Ok(out)
}

/// Reads the icons of `apps` (id, tile-sized or row-sized) at `big` / `small` physical pixels and
/// answers with [`Event::StartIcons`], a few at a time: the shell needs up to 50 ms for an icon it
/// has not made before.
pub fn start_icons(tx: EventSender, apps: Vec<(String, bool)>, big: u32, small: u32) {
    let run = move || {
        // SAFETY: COM for the shell on this thread, released before it ends.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        let icon = |(id, tile): &(String, bool)| {
            let px = if *tile { big } else { small }.clamp(16, 256);
            let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
            let (rgba, w, h) = crate::img::shell_image_fit(&path, px, px, true)?;
            Some((id.clone(), *tile, adacik_core::shelf::fit(Pixels { w, h, rgba }, px, px)))
        };
        let parts = apps.chunks(6).len();
        for (n, part) in apps.chunks(6).enumerate() {
            tx.send(Event::StartIcons { icons: part.iter().filter_map(icon).collect(), done: n + 1 == parts });
        }
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
    };
    // Err only when the thread cannot start; the page keeps its placeholders then.
    let _ = std::thread::Builder::new().name("adacik-icons".into()).stack_size(512 * 1024).spawn(run);
}

/// A stored favicon PNG at `px` square.
fn favicon_at(png: &[u8], px: u32) -> Option<Pixels> {
    let (rgba, side) = crate::img::decode_icon(png, px, px)?;
    Some(Pixels { w: side, h: side, rgba })
}

/// The name the Start menu shows for a shell item (`shell:AppsFolder\<aid>`).
pub(crate) fn display_name(path: &HSTRING) -> Option<String> {
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
    // SAFETY: COM calls on this thread's apartment; the returned string is freed after copying.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(path, None).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads this PC's own list: a look at how long it takes and what is left out.
    #[test]
    #[ignore = "depends on the PC"]
    fn start_menu_of_this_pc() {
        // SAFETY: COM for this test thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let t = std::time::Instant::now();
        let all = apps_folder().unwrap();
        println!("{} in {:?}", all.len(), t.elapsed());
        let kept = adacik_core::start::tidy(all.clone());
        for a in all.iter().filter(|a| !kept.contains(a)) {
            println!("left out: {} [{}]", a.name, a.id);
        }
        let t = std::time::Instant::now();
        let icons = kept.iter().take(24).filter(|a| {
            crate::img::shell_image_fit(&HSTRING::from(format!("shell:AppsFolder\\{}", a.id)), 24, 24, true).is_some()
        });
        println!("kept {}, {} of 24 icons in {:?}", kept.len(), icons.count(), t.elapsed());
        assert!(kept.len() > 10);
    }

    #[test]
    fn known_names() {
        assert_eq!(resolve("C:\\x"), "C:\\x");
        assert_eq!(resolve("%nope%"), "%nope%");
        assert_eq!(resolve("%a b%"), "%a b%");
        let d = resolve("%downloads%");
        assert!(!d.contains('%') && d.len() > 3, "{d}");
    }
}
