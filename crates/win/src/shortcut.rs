//! The installer's shortcuts (`adacik.exe --shortcut <file.lnk>`).
//!
//! Windows shows a toast from an unpackaged app only when a Start menu shortcut carries the app's
//! AppUserModelID (`com.adacik.app`, see `notify::show_toast`). NSIS cannot set that property
//! without a third-party plugin, so the installer asks the program itself to write the shortcut.

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHStrDupW, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

/// System.AppUserModel.ID (propkey.h), written out to keep the EnhancedStorage feature off.
pub(crate) const PKEY_APP_USER_MODEL_ID: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// Writes `lnk` pointing at `target` (started in its folder), with `icon` (an .ico file, index 0)
/// when given and the AppUserModelID `aumid`. An existing file is replaced.
pub fn make_shortcut(lnk: &Path, target: &Path, icon: Option<&Path>, aumid: &str) -> windows::core::Result<()> {
    // SAFETY: COM on this thread for the duration of the call; every interface is released
    // before CoUninitialize (they are dropped at the end of `write`).
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = write(lnk, target, icon, aumid);
        if init.is_ok() {
            CoUninitialize();
        }
        r
    }
}

unsafe fn write(lnk: &Path, target: &Path, icon: Option<&Path>, aumid: &str) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        if let Some(dir) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        if let Some(ico) = icon {
            link.SetIconLocation(&HSTRING::from(ico.as_os_str()), 0)?;
        }
        let store: IPropertyStore = link.cast()?;
        let mut pv = PROPVARIANT::default();
        // VT_LPWSTR owning a CoTaskMem string; PropVariantClear frees it.
        let s = SHStrDupW(PCWSTR(HSTRING::from(aumid).as_ptr()))?;
        (*pv.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*pv.Anonymous.Anonymous).Anonymous.pwszVal = s;
        let set = store.SetValue(&PKEY_APP_USER_MODEL_ID, &pv).and_then(|_| store.Commit());
        let _ = PropVariantClear(&mut pv);
        set?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(lnk.as_os_str()), true)
    }
}
