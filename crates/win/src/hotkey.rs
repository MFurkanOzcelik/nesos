//! System-wide keyboard shortcuts (main.js `globalShortcut`).
//!
//! `RegisterHotKey` against the island's own window: Windows posts `WM_HOTKEY` to it, and the
//! window subclass of `watch_system_settings` (which has to be installed first) hands the id to
//! the callback set with `on_hotkey`. No hook, no extra thread, nothing runs between presses.
//! Registration, unregistration and the callback all belong to the window's (UI) thread.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{GetLastError, HWND};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};

use crate::window::Hwnd;

thread_local! {
    static ON_HOTKEY: RefCell<Option<Box<dyn Fn(i32)>>> = const { RefCell::new(None) };
}

/// Sets what runs when a registered shortcut is pressed (its id as given to `register_hotkey`).
/// It runs inside the window procedure: it should only schedule work on the UI loop.
pub fn on_hotkey(f: impl Fn(i32) + 'static) {
    ON_HOTKEY.with(|c| *c.borrow_mut() = Some(Box::new(f)));
}

/// Called by the window subclass for `WM_HOTKEY` (wParam = id).
pub(crate) fn pressed(id: i32) {
    ON_HOTKEY.with(|c| {
        if let Some(f) = c.borrow().as_ref() {
            f(id);
        }
    });
}

/// Registers Ctrl+Alt+`key` (an ASCII capital letter or digit, which is its virtual-key code)
/// under `id`. Held keys do not repeat the message (MOD_NOREPEAT: holding Ctrl+Alt+N must not
/// toggle the pin back and forth). Err carries the Win32 error, typically 1409
/// (ERROR_HOTKEY_ALREADY_REGISTERED) when another app owns the combination.
pub fn register_hotkey(hwnd: Hwnd, id: i32, key: u8) -> Result<(), u32> {
    // SAFETY: plain call on a window owned by this thread; no pointers.
    let ok = unsafe { RegisterHotKey(hwnd as HWND, id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, key as u32) };
    if ok != 0 {
        Ok(())
    } else {
        // SAFETY: reads this thread's last-error value, right after the failing call.
        Err(unsafe { GetLastError() })
    }
}

/// Releases a shortcut registered with `register_hotkey`. Failure (not registered) is harmless.
pub fn unregister_hotkey(hwnd: Hwnd, id: i32) {
    // SAFETY: plain call on a window owned by this thread; no pointers.
    unsafe {
        UnregisterHotKey(hwnd as HWND, id);
    }
}
