// Baseline: idle message loop, windows-sys only.
#![windows_subsystem = "windows"]
use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG};
fn main() {
    let mut m: MSG = unsafe { std::mem::zeroed() };
    unsafe { while GetMessageW(&mut m, 0, 0, 0) > 0 {} }
}
