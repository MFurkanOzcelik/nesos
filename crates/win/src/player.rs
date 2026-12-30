//! Where a song plays: brings the player's window to the front, in a browser on the song's tab.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use adacik_core::event::{Event, EventSender};
use adacik_core::players::tab_fit;
use windows::Win32::Foundation::{HWND, PROPERTYKEY};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, TreeScope_Children, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
    UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{GUID, HSTRING};

use crate::shortcut::PKEY_APP_USER_MODEL_ID;

/// System.Link.TargetParsingPath (propkey.h): the program behind a Start menu entry.
const PKEY_LINK_TARGET: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

/// A name that fits this well has the song's own title in it.
const SURE: u32 = 4;

/// Reading a browser's own controls stops after this; the window comes to the front all the same.
const LOOK: Duration = Duration::from_secs(2);

/// Shows where the player `app` (an AppUserModelId) plays `song`, on a short-lived thread, and
/// answers with [`Event::PlayerShown`]. Call it while the island still has the keyboard: only
/// then does Windows let it bring another window to the front.
pub fn show_player(tx: EventSender, app: String, song: String) {
    let run = move || {
        // SAFETY: COM on this thread, released before it ends; `show` drops its interfaces first.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            show(&app, &song, |ok| {
                tx.send(Event::PlayerShown(ok));
            });
            CoUninitialize();
        }
    };
    // Err only when the thread cannot start; nothing happens then.
    let _ = std::thread::Builder::new().name("adacik-player".into()).stack_size(512 * 1024).spawn(run);
}

/// `say` hears whether there was anything to show. Windows may still refuse to bring it to the
/// front (when the user went on to another window meanwhile); its taskbar button flashes then.
fn show(app: &str, song: &str, say: impl FnOnce(bool)) {
    let entry = format!("shell:AppsFolder\\{app}");
    // SAFETY: COM call on this thread's apartment.
    let item: Option<IShellItem2> = unsafe { SHCreateItemFromParsingName(&HSTRING::from(entry.as_str()), None).ok() };
    let program = item.as_ref().and_then(target);
    let mine: Vec<(isize, String)> = windows().into_iter().filter(|w| belongs(w.0, app, program.as_deref())).collect();
    // The tab in front names its window, so most of the time no tabs need to be read.
    if let Some(w) = mine.iter().filter(|w| tab_fit(&w.1, song) >= SURE).max_by_key(|w| tab_fit(&w.1, song)) {
        crate::window::to_front(w.0);
        return say(true);
    }
    let tab = mine.iter().filter(|w| has_tabs(w.0)).filter_map(|w| Some((w.0, best_tab(w.0, song)?)));
    if let Some((w, (_, tab))) = tab.max_by_key(|(_, (fit, _))| *fit) {
        // The window first: a browser may take its time with the tab.
        crate::window::to_front(w);
        say(true);
        return select(&tab);
    }
    if let Some(w) = mine.first() {
        crate::window::to_front(w.0);
        return say(true);
    }
    // No window that is known to be its own (a Store app, one in the tray): starting it again is
    // how Windows brings such an app back.
    if item.is_some() {
        crate::shell::launch(&entry);
    }
    say(item.is_some());
}

/// The program a Start menu entry starts.
fn target(item: &IShellItem2) -> Option<String> {
    // SAFETY: COM call on this thread; the string is ours and freed after copying.
    unsafe {
        let p = item.GetString(&PKEY_LINK_TARGET).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn belongs(hwnd: isize, app: &str, program: Option<&str>) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if window_app(hwnd).is_some_and(|id| id.eq_ignore_ascii_case(app)) {
        return true;
    }
    let mut pid = 0;
    // SAFETY: a query on a window; one that has gone leaves `pid` 0.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let Some(path) = crate::clip::process_path(pid) else { return false };
    // Programs without an id of their own are known by their file name ("vlc.exe").
    program.is_some_and(|p| p.eq_ignore_ascii_case(&path))
        || path.rsplit('\\').next().is_some_and(|f| f.eq_ignore_ascii_case(app))
}

/// The AppUserModelId a window carries.
fn window_app(hwnd: isize) -> Option<String> {
    // SAFETY: COM calls on this thread; the value frees itself.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(HWND(hwnd as *mut _)).ok()?;
        let id = store.GetValue(&PKEY_APP_USER_MODEL_ID).ok()?.to_string();
        (!id.is_empty()).then_some(id)
    }
}

/// Firefox and everything built on Chromium.
fn has_tabs(hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 64];
    // SAFETY: a query into our own buffer of the length passed.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    class == "MozillaWindowClass" || class.starts_with("Chrome_WidgetWin_")
}

/// The windows a user can switch to, from the top, with their titles.
fn windows() -> Vec<(isize, String)> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowTextW, IsWindowVisible,
        WS_EX_TOOLWINDOW,
    };
    unsafe extern "system" fn look(hwnd: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the live list below; the rest are queries on a window that exists.
        unsafe {
            if IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER) == 0
                && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
            {
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                if n > 0 {
                    (*(l as *mut Vec<(isize, String)>)).push((hwnd, String::from_utf16_lossy(&buf[..n])));
                }
            }
        }
        1
    }
    let mut out: Vec<(isize, String)> = Vec::new();
    // SAFETY: `out` outlives the enumeration.
    unsafe { EnumWindows(Some(look), &raw mut out as LPARAM) };
    out
}

/// The tab of a browser window that fits the song best, and how well.
fn best_tab(hwnd: isize, song: &str) -> Option<(u32, IUIAutomationElement)> {
    let mut best: Option<(u32, IUIAutomationElement)> = None;
    for (name, tab) in tabs(hwnd).ok()? {
        let fit = tab_fit(&name, song);
        if fit > best.as_ref().map_or(0, |b| b.0) {
            best = Some((fit, tab));
        }
    }
    best
}

/// The tabs in a browser's own controls. The page itself is left out: it can be huge, it is not
/// our business, and it may have "tabs" of its own.
fn tabs(hwnd: isize) -> windows::core::Result<Vec<(String, IUIAutomationElement)>> {
    let end = Instant::now() + LOOK;
    let mut out = Vec::new();
    // SAFETY: COM calls on this thread; every element is owned by the list or the queue.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let all = uia.CreateTrueCondition()?;
        // Name and kind come along with the element instead of by a call each.
        let with = uia.CreateCacheRequest()?;
        with.AddProperty(UIA_NamePropertyId)?;
        with.AddProperty(UIA_ControlTypePropertyId)?;
        let mut todo = VecDeque::from([uia.ElementFromHandle(HWND(hwnd as *mut _))?]);
        while let Some(at) = todo.pop_front() {
            if Instant::now() > end {
                break;
            }
            // A control may go away while it is read.
            let Ok(kids) = at.FindAllBuildCache(TreeScope_Children, &all, &with) else { continue };
            for i in 0..kids.Length().unwrap_or(0) {
                let Ok(kid) = kids.GetElement(i) else { continue };
                match kid.CachedControlType() {
                    Ok(k) if k == UIA_TabItemControlTypeId => {
                        out.push((kid.CachedName().map(|n| String::from_utf16_lossy(&n)).unwrap_or_default(), kid));
                    }
                    Ok(k) if k != UIA_DocumentControlTypeId => todo.push_back(kid),
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

fn select(tab: &IUIAutomationElement) {
    // SAFETY: COM calls on this thread; a tab closed meanwhile makes them fail.
    unsafe {
        // What a screen reader's "press" does. Edge takes 10 ms for it, and two seconds for Select.
        if let Ok(p) = tab.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) {
            let _ = p.DoDefaultAction();
        }
        if let Ok(p) = tab.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            && !p.CurrentIsSelected().is_ok_and(|s| s.as_bool())
        {
            let _ = p.Select();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Switches a browser to the tab of a song (same variables as below).
    #[test]
    #[ignore = "depends on the PC"]
    fn goes_there() {
        let var = |n: &str| std::env::var(n).unwrap();
        // SAFETY: COM for this test thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let t = Instant::now();
        show(&var("ADACIK_PLAYER"), &var("ADACIK_SONG"), |ok| println!("shown {ok} {:?}", t.elapsed()));
    }

    /// Looks for a song in a player that runs on this PC and changes nothing:
    /// `ADACIK_PLAYER=<id>` and `ADACIK_SONG=<title>`.
    #[test]
    #[ignore = "depends on the PC"]
    fn where_it_plays() {
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        let (app, song) = (var("ADACIK_PLAYER"), var("ADACIK_SONG"));
        // SAFETY: COM for this test thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let entry = HSTRING::from(format!("shell:AppsFolder\\{app}"));
        // SAFETY: COM call on this thread's apartment.
        let item: Option<IShellItem2> = unsafe { SHCreateItemFromParsingName(&entry, None).ok() };
        let program = item.as_ref().and_then(target);
        println!("entry {} program {}", item.is_some(), program.is_some());
        for (w, title) in windows().into_iter().filter(|w| belongs(w.0, &app, program.as_deref())) {
            let t = Instant::now();
            let fits: Vec<u32> = tabs(w).unwrap().iter().map(|(n, _)| tab_fit(n, &song)).collect();
            println!("window fits {}, tabs {fits:?}, {:?}", tab_fit(&title, &song), t.elapsed());
        }
    }
}
