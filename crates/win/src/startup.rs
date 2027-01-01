//! "Start with Windows" (settings.login) and, for the settings page, the colour dialog and the installed fonts.

use std::io;

use windows_sys::Win32::Foundation::{COLORREF, ERROR_FILE_NOT_FOUND, HWND};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};

/// Value name Electron's `app.setLoginItemSettings` used: it defaults to the AppUserModelId
/// (`app.setAppUserModelId('com.adacik.app')` in main.js). Writing the same name means a user
/// coming from 1.3.0 gets their existing entry replaced instead of a second one next to it.
const VALUE_NAME: &str = "com.adacik.app";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The two keys under HKCU. `ADACIK_RUN_KEY` (tests and manual trials) moves both under that
/// subkey, so a trial never touches the user's real startup list.
fn keys() -> (String, String) {
    match std::env::var("ADACIK_RUN_KEY") {
        Ok(base) if !base.is_empty() => (format!("{base}\\Run"), format!("{base}\\StartupApproved\\Run")),
        _ => (RUN_KEY.into(), APPROVED_KEY.into()),
    }
}

fn check(rc: u32) -> io::Result<()> {
    if rc == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(rc as i32)) }
}

/// Deleting a value that is not there is not an error (Electron ignored it as well).
fn delete_value(key: &str) -> io::Result<()> {
    let (k, n) = (wide(key), wide(VALUE_NAME));
    // SAFETY: NUL-terminated UTF-16 strings that outlive the call.
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
    if rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(rc) }
}

/// The Run value: this program's quoted path.
fn write_run(run: &str) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let cmd = wide(&format!("\"{}\"", exe.display()));
    let (k, n) = (wide(run), wide(VALUE_NAME));
    // SAFETY: NUL-terminated UTF-16 strings; the data length is the buffer's size in bytes,
    // terminator included, as REG_SZ wants. RegSetKeyValueW creates the key if it is missing.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            n.as_ptr(),
            REG_SZ,
            cmd.as_ptr().cast(),
            (cmd.len() * 2) as u32,
        )
    })
}

/// Called at start while "Start with Windows" is on: the switch is kept in the state file, so it
/// goes on showing "on" when the Run value was lost or names a program that is gone. Only then is
/// the value written again. The StartupApproved mark stays: "off" in Task Manager is the user's
/// choice. Returns whether it wrote.
pub fn repair_login_item() -> io::Result<bool> {
    let (run, _) = keys();
    repair(&run)
}

fn repair(run: &str) -> io::Result<bool> {
    if read_run(run).is_some_and(|cmd| std::path::Path::new(cmd.trim_matches('"')).is_file()) {
        return Ok(false);
    }
    write_run(run).map(|()| true)
}

/// Electron's `setLoginItemSettings({ openAtLogin })` on Windows: on, the Run value is the quoted
/// executable path (`FormatCommandLineString`, no arguments) and any StartupApproved entry is
/// removed (`enabled` defaults to true, so a "disabled in Task Manager" mark is cleared); off,
/// both values are deleted.
pub fn set_login_item(on: bool) -> io::Result<()> {
    let (run, approved) = keys();
    if on {
        write_run(&run)?;
        delete_value(&approved)
    } else {
        delete_value(&approved)?;
        delete_value(&run)
    }
}

/// The command line registered to start with Windows, if any (read only).
pub fn login_item() -> Option<String> {
    read_run(&keys().0)
}

fn read_run(run: &str) -> Option<String> {
    let (k, n) = (wide(run), wide(VALUE_NAME));
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated strings; `buf` is `len` bytes long and outlives the call.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            n.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return None;
    }
    let chars = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..chars.min(buf.len())]))
}

/// The Windows colour dialog, what `<input type="color">` opens in Electron on Windows (Chromium
/// runs ChooseColor with CC_FULLOPEN | CC_RGBINIT, owned by the browser window, on its own
/// thread). Runs on its own short-lived thread so the island keeps drawing; the owner is disabled
/// while the dialog is up, as in Chromium. `done` gets `Some(0xRRGGBB)` on OK and `None` on
/// cancel, on the dialog thread. Returns false when the thread could not start.
pub fn choose_color(owner: isize, initial: u32, done: impl FnOnce(Option<u32>) + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("adacik-color".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            // COLORREF is 0x00BBGGRR.
            let bgr = |v: u32| ((v & 0xff) << 16) | (v & 0xff00) | ((v >> 16) & 0xff);
            let mut custom: [COLORREF; 16] = [0x00ff_ffff; 16];
            let mut cc = CHOOSECOLORW {
                lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
                hwndOwner: owner as HWND,
                hInstance: 0,
                rgbResult: bgr(initial),
                lpCustColors: custom.as_mut_ptr(),
                Flags: CC_FULLOPEN | CC_RGBINIT,
                lCustData: 0,
                lpfnHook: None,
                lpTemplateName: std::ptr::null(),
            };
            // SAFETY: `cc` is fully initialised and `custom` (16 entries, as required) lives
            // until the modal dialog returns.
            let ok = unsafe { ChooseColorW(&mut cc) } != 0;
            done(ok.then(|| bgr(cc.rgbResult)));
        })
        .is_ok()
}

/// The installed font families that can write the interface (Latin with the Turkish letters), by the
/// names the renderer knows them by, in order.
pub fn font_families() -> Vec<String> {
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
        DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    };
    let name = |all: &IDWriteFontCollection, i: u32| -> Option<String> {
        // SAFETY: COM calls on live objects; the buffer has room for the name and its NUL, as
        // GetString asks.
        unsafe {
            let family = all.GetFontFamily(i).ok()?;
            let font = family
                .GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .ok()?;
            let writes = |c: char| font.HasCharacter(c as u32).is_ok_and(|b| b.as_bool());
            if font.IsSymbolFont().as_bool() || !['A', 'ş', 'ğ', 'İ', '₺'].into_iter().all(writes) {
                return None;
            }
            let names = family.GetFamilyNames().ok()?;
            let mut name = vec![0u16; names.GetStringLength(0).ok()? as usize + 1];
            names.GetString(0, &mut name).ok()?;
            name.pop();
            String::from_utf16(&name).ok()
        }
    };
    // SAFETY: as above; `all` is a live out pointer.
    let all = unsafe {
        let mut all = None;
        DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
            .and_then(|f| f.GetSystemFontCollection(&mut all, false))
            .ok()
            .and(all)
    };
    let Some(all) = all else { return Vec::new() };
    // SAFETY: as above.
    let mut found: Vec<String> = (0..unsafe { all.GetFontFamilyCount() }).filter_map(|i| name(&all, i)).collect();
    found.sort_by_key(|n| n.to_lowercase());
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::RegDeleteTreeW;

    #[test]
    fn fonts_that_can_write_the_interface() {
        let t = std::time::Instant::now();
        let all = font_families();
        println!("{} families in {:?}: {all:?}", all.len(), t.elapsed());
        let has = |n: &str| all.iter().any(|x| x == n);
        assert!(has("Segoe UI") && has("Arial"));
        assert!(!has("Wingdings") && !has("Segoe MDL2 Assets"));
    }

    #[test]
    fn repair_writes_only_a_missing_or_dead_entry() {
        // A key of its own, never the real startup list.
        let key = format!("Software\\AdacikTest-{}", std::process::id());
        let own = format!("\"{}\"", std::env::current_exe().unwrap().display());
        let put = |cmd: &str| {
            let (k, n, v) = (wide(&key), wide(VALUE_NAME), wide(cmd));
            // SAFETY: NUL-terminated strings, length in bytes.
            check(unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32)
            })
            .unwrap();
        };
        assert!(repair(&key).unwrap(), "missing");
        assert_eq!(read_run(&key).as_deref(), Some(own.as_str()));
        assert!(!repair(&key).unwrap(), "already right");
        put("\"C:\\no such folder\\Adacik.exe\"");
        assert!(repair(&key).unwrap(), "program gone");
        assert_eq!(read_run(&key).as_deref(), Some(own.as_str()));
        // Another copy that exists keeps its entry.
        let other = format!("\"{}\\explorer.exe\"", std::env::var("SystemRoot").unwrap());
        put(&other);
        assert!(!repair(&key).unwrap(), "another copy");
        assert_eq!(read_run(&key), Some(other));
        let k = wide(&key);
        // SAFETY: NUL-terminated string.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
    }
}
