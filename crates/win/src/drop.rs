//! What is dragged onto the island: files, and links from a browser.
//!
//! winit registers a drop target of its own, but it only knows files (`CF_HDROP`). [`watch_drops`]
//! puts ours in its place; it takes both. It lives on the window's own thread (winit has
//! initialised OLE there), and the window's end revokes it like winit's own.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Foundation::{HGLOBAL, HWND, POINTL, S_OK};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{HSTRING, Ref, implement};

/// A drag that started in the island itself (`drag_out`) is on its way: not ours to take.
pub(crate) static OWN: AtomicBool = AtomicBool::new(false);

const CF_UNICODETEXT: u16 = 13;
const CF_HDROP: u16 = 15;
/// Text longer than this is not an address.
const URL_MAX: usize = 4096;
/// `FILEGROUPDESCRIPTORW`: a count, then per file 72 bytes before its 260-character name.
const FGD_NAME: usize = 4 + 72;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drag {
    /// Something we take came over the window; `true`: files, `false`: a link.
    Over(bool),
    /// It went elsewhere.
    Left,
    Files(Vec<String>),
    /// The address and what the browser calls it ("" when it does not say).
    Link(String, String),
}

/// Reports drags over `hwnd` until the window goes. Call it on the window's thread; `on` runs
/// there too, inside the drag, so it should only queue the work.
pub fn watch_drops(hwnd: isize, on: impl Fn(Drag) + Send + Sync + 'static) {
    let hwnd = HWND(hwnd as *mut _);
    let target: IDropTarget = Target { on: Box::new(on), takes: Default::default() }.into();
    // SAFETY: a live window of this thread; OLE keeps its own reference to the target.
    unsafe {
        // Err: nothing was registered, which is what we want.
        let _ = RevokeDragDrop(hwnd);
        if let Err(e) = RegisterDragDrop(hwnd, &target) {
            eprintln!("adacik: the island does not take drops: {e}");
        }
    }
}

#[implement(IDropTarget)]
struct Target {
    on: Box<dyn Fn(Drag) + Send + Sync>,
    /// The drag that is over the window is one we take (atomic only because the macro asks for
    /// `Sync`; one thread uses it).
    takes: AtomicBool,
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let data = data.as_ref().filter(|_| !OWN.load(Relaxed));
        let files = data.and_then(|d| if has(d, CF_HDROP) { Some(true) } else { link(d).map(|_| false) });
        self.takes.store(files.is_some(), Relaxed);
        self.answer(effect);
        if let Some(f) = files {
            (self.on)(Drag::Over(f));
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        self.answer(effect);
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.takes.swap(false, Relaxed) {
            (self.on)(Drag::Left);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.answer(effect);
        if !self.takes.swap(false, Relaxed) {
            return Ok(());
        }
        let got = data.as_ref().and_then(|d| match files(d) {
            f if !f.is_empty() => Some(Drag::Files(f)),
            _ => link(d).map(|(u, t)| Drag::Link(u, t)),
        });
        (self.on)(got.unwrap_or(Drag::Left));
        Ok(())
    }
}

impl Target_Impl {
    /// Never "move": the source would delete its file.
    fn answer(&self, effect: *mut DROPEFFECT) {
        // SAFETY: OLE passes a valid in/out pointer: what the source allows, then our choice.
        unsafe {
            let Some(e) = effect.as_mut() else { return };
            *e = if !self.takes.load(Relaxed) {
                DROPEFFECT_NONE
            } else if e.contains(DROPEFFECT_COPY) {
                DROPEFFECT_COPY
            } else {
                // a source that allows neither refuses the drop itself
                DROPEFFECT(e.0 & DROPEFFECT_LINK.0)
            };
        }
    }
}

fn format(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn registered(name: &str) -> u16 {
    // SAFETY: a plain call with a string that outlives it; 0 (no such format) finds nothing later.
    unsafe {
        windows::Win32::System::DataExchange::RegisterClipboardFormatW(&HSTRING::from(name)) as u16
    }
}

fn has(d: &IDataObject, cf: u16) -> bool {
    // S_OK only: the shell's object says S_FALSE, a success code, for a format it lacks.
    // SAFETY: a live data object; the format outlives the call.
    unsafe { d.QueryGetData(&format(cf)) == S_OK }
}

/// Hands the format's memory to `f`.
fn with_global<T>(d: &IDataObject, cf: u16, f: impl FnOnce(HGLOBAL) -> Option<T>) -> Option<T> {
    // SAFETY: the medium is ours after GetData and released once, after `f` is done with it; the
    // union holds an HGLOBAL because that is the only kind asked for (checked all the same).
    unsafe {
        let mut m = d.GetData(&format(cf)).ok()?;
        let r = if m.tymed == TYMED_HGLOBAL.0 as u32 && !m.u.hGlobal.is_invalid() { f(m.u.hGlobal) } else { None };
        ReleaseStgMedium(&mut m);
        r
    }
}

fn bytes(d: &IDataObject, cf: u16, max: usize) -> Option<Vec<u8>> {
    with_global(d, cf, |h| {
        // SAFETY: a valid global block; read only within its own size while it is locked.
        unsafe {
            let p = GlobalLock(h) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p, GlobalSize(h).min(max)).to_vec();
            // Err also means "not locked any more", which is the point.
            let _ = GlobalUnlock(h);
            Some(v)
        }
    })
}

/// UTF-16 up to the first NUL.
fn utf16(b: &[u8]) -> String {
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&u)
}

fn text(d: &IDataObject, cf: u16) -> Option<String> {
    Some(utf16(&bytes(d, cf, (URL_MAX + 1) * 2)?)).filter(|t| t.len() < URL_MAX)
}

/// The dragged link and its title. Firefox gives both in one format; Chrome and Edge name the
/// shortcut file they would make of it after the page or the link's text.
fn link(d: &IDataObject) -> Option<(String, String)> {
    let moz = text(d, registered("text/x-moz-url")).unwrap_or_default();
    let (moz_url, moz_title) = moz.split_once('\n').unwrap_or((&moz, ""));
    let url = [text(d, registered("UniformResourceLocatorW")).unwrap_or_default(), moz_url.trim().into()]
        .into_iter()
        .find(|u| !u.is_empty())
        .or_else(|| text(d, CF_UNICODETEXT).map(|t| t.trim().to_string()))
        .filter(|u| adacik_core::remind::is_link(u) && !u.contains(char::is_whitespace))?;
    let title = if moz_title.trim().is_empty() {
        bytes(d, registered("FileGroupDescriptorW"), FGD_NAME + 520)
            .and_then(|b| Some(utf16(b.get(FGD_NAME..)?)))
            .and_then(|n| n.strip_suffix(".url").map(str::to_string))
            .unwrap_or_default()
    } else {
        moz_title.trim().to_string()
    };
    Some((url, title))
}

fn files(d: &IDataObject) -> Vec<String> {
    with_global(d, CF_HDROP, |h| {
        let h = HDROP(h.0);
        // SAFETY: the block of a CF_HDROP; each buffer is as long as the call is told.
        unsafe {
            let n = DragQueryFileW(h, u32::MAX, None);
            Some(
                (0..n)
                    .map(|i| {
                        let mut b = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                        let len = DragQueryFileW(h, i, Some(&mut b)) as usize;
                        String::from_utf16_lossy(&b[..len])
                    })
                    .filter(|p| !p.is_empty())
                    .collect(),
            )
        }
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use windows::Win32::System::Com::{STGMEDIUM, STGMEDIUM_0};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
    use windows::Win32::System::Ole::{DROPEFFECT_MOVE, OleInitialize};
    use windows::Win32::UI::Shell::SHCreateDataObject;

    /// The shell's own data object with these formats in it.
    fn object(formats: &[(u16, Vec<u8>)]) -> IDataObject {
        unsafe {
            let _ = OleInitialize(None);
            let d: IDataObject = SHCreateDataObject(None, None, None).unwrap();
            for (cf, b) in formats {
                let h = GlobalAlloc(GMEM_MOVEABLE, b.len()).unwrap();
                std::ptr::copy_nonoverlapping(b.as_ptr(), GlobalLock(h) as *mut u8, b.len());
                let _ = GlobalUnlock(h);
                let m = STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: h },
                    pUnkForRelease: std::mem::ManuallyDrop::new(None),
                };
                d.SetData(&format(*cf), &m, true).unwrap();
            }
            d
        }
    }
    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }
    fn named(file: &str) -> Vec<u8> {
        let mut b = vec![0u8; FGD_NAME + 520];
        b[0] = 1;
        let w = wide(file);
        b[FGD_NAME..FGD_NAME + w.len()].copy_from_slice(&w);
        b
    }
    fn hdrop(paths: &[&str]) -> Vec<u8> {
        // DROPFILES: offset of the names, a point, two flags (the second: wide)
        let mut b = vec![0u8; 20];
        b[0] = 20;
        b[16] = 1;
        for p in paths {
            b.extend(wide(p));
        }
        b.extend([0, 0]);
        b
    }

    /// The whole way of a drag through the target, as OLE calls it.
    fn drop_on(d: &IDataObject, allowed: DROPEFFECT) -> (Vec<Drag>, DROPEFFECT) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let t: IDropTarget = Target { on: Box::new(move |x| s.lock().unwrap().push(x)), takes: Default::default() }.into();
        let mut e = allowed;
        let at = POINTL::default();
        unsafe {
            t.DragEnter(d, MODIFIERKEYS_FLAGS(0), at, &mut e).unwrap();
            let first = e;
            e = allowed;
            t.DragOver(MODIFIERKEYS_FLAGS(0), at, &mut e).unwrap();
            assert_eq!(e, first);
            e = allowed;
            t.Drop(d, MODIFIERKEYS_FLAGS(0), at, &mut e).unwrap();
        }
        let v = seen.lock().unwrap().clone();
        (v, e)
    }

    #[test]
    fn links_from_browsers() {
        let url = "https://ornek.com/a?b=1";
        // Chrome, Edge, Brave
        let chrome = object(&[
            (registered("UniformResourceLocatorW"), wide(url)),
            (registered("FileGroupDescriptorW"), named("Işık rehberi.url")),
            (CF_UNICODETEXT, wide(url)),
        ]);
        let want = Drag::Link(url.into(), "Işık rehberi".into());
        assert_eq!(drop_on(&chrome, DROPEFFECT_COPY | DROPEFFECT_LINK), (vec![Drag::Over(false), want], DROPEFFECT_COPY));
        // Firefox
        let moz = object(&[(registered("text/x-moz-url"), wide(&format!("{url}\nBaşlık")))]);
        let want = Drag::Link(url.into(), "Başlık".into());
        assert_eq!(drop_on(&moz, DROPEFFECT_LINK), (vec![Drag::Over(false), want], DROPEFFECT_LINK));
        // an address dragged as plain text
        let plain = object(&[(CF_UNICODETEXT, wide(&format!(" {url} ")))]);
        assert_eq!(link(&plain), Some((url.into(), String::new())));
    }

    #[test]
    fn other_things_are_refused() {
        for t in ["süt al", "javascript:alert(1)", "https://a.b ve başka söz", "file:///c:/x"] {
            let d = object(&[(CF_UNICODETEXT, wide(t))]);
            assert_eq!(drop_on(&d, DROPEFFECT_COPY), (vec![], DROPEFFECT_NONE), "{t}");
        }
    }

    #[test]
    fn files_are_copied_never_moved() {
        let d = object(&[(CF_HDROP, hdrop(&["C:\\a\\ş.txt", "C:\\b"]))]);
        let want = vec![Drag::Over(true), Drag::Files(vec!["C:\\a\\ş.txt".into(), "C:\\b".into()])];
        assert_eq!(drop_on(&d, DROPEFFECT_COPY | DROPEFFECT_MOVE), (want, DROPEFFECT_COPY));
        assert_eq!(drop_on(&d, DROPEFFECT_MOVE).1, DROPEFFECT_NONE);
    }
}
