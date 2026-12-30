// Same idle loop, plus what phase 3b needs: WinRT media session manager (with a change
// subscription) and the Core Audio endpoint volume, then idle.
#![windows_subsystem = "windows"]
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Mgr;
use windows::Foundation::TypedEventHandler;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG};
fn main() -> windows::core::Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let mgr = Mgr::RequestAsync()?.join()?;
    let _title = mgr.GetCurrentSession().and_then(|s| s.TryGetMediaPropertiesAsync()?.join()?.Title());
    let _tok = mgr.CurrentSessionChanged(&TypedEventHandler::new(|_, _| Ok(())))?;
    let vol: f32 = unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let ep: IAudioEndpointVolume = en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        ep.GetMasterVolumeLevelScalar()?
    };
    std::hint::black_box(vol);
    let mut m = MSG::default();
    unsafe { while GetMessageW(&mut m, None, 0, 0).as_bool() {} }
    Ok(())
}
