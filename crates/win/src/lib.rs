//! Win32/WinRT bindings (media, volume, notifications, ...). Runs on its own threads.
//!
//! Nothing in here knows about the UI stack: windows are passed in as raw `HWND` values and
//! callbacks are plain closures, so the `ui` crate decides how to get back onto its own thread.

#[cfg(windows)]
mod bass;
#[cfg(windows)]
mod calendar;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod clip;
#[cfg(windows)]
mod drop;
#[cfg(windows)]
mod files;
#[cfg(windows)]
mod glass;
#[cfg(windows)]
mod headset;
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod img;
#[cfg(windows)]
mod locale;
#[cfg(windows)]
mod media;
#[cfg(windows)]
mod mixer;
#[cfg(windows)]
mod notify;
#[cfg(windows)]
mod ocr;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod privacy;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod shelf;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod shot;
#[cfg(windows)]
mod smooth;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod sysinfo;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod transfers;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use bass::BassWatch;
#[cfg(windows)]
pub use calendar::{Appointment, read_appointments};
#[cfg(windows)]
pub use capture::{ShotOut, TextOut, read_text, shoot};
#[cfg(windows)]
pub use clip::{ClipControl, process_path, spawn_clip_watch};
#[cfg(windows)]
pub use ocr::read_file_text;
#[cfg(windows)]
pub use drop::{Drag, watch_drops};
#[cfg(windows)]
pub use shelf::ShelfLook;
#[cfg(windows)]
pub use shortcut::make_shortcut;
#[cfg(windows)]
pub use shot::{clean_shot_tmp, drag_out, reveal, save_shot_copy};
#[cfg(windows)]
pub use shell::{FaviconFetch, browse_files, browse_folder, downloads_dir, launch, launch_icons, resolve as resolve_folder, start_apps, start_icons};
#[cfg(windows)]
pub use locale::{region_currency, windows_turkish};
#[cfg(windows)]
pub use media::{MediaControl, media_icons, spawn_media_watch};
#[cfg(windows)]
pub use mixer::{Mixer, mixer_icons};
#[cfg(windows)]
pub use glass::{GlassLook, GlassShape, PANES, attach_glass, drop_glass, look_glass, shape_glass};
#[cfg(windows)]
pub use headset::{HeadsetWatch, spawn_headset_watch};
#[cfg(windows)]
pub use hotkey::{on_hotkey, register_hotkey, unregister_hotkey};
#[cfg(windows)]
pub use files::{open_save_dir, save_file, save_png};
#[cfg(windows)]
pub use notify::{NotifControl, spawn_notif_watch};
#[cfg(windows)]
pub use img::{decode_square, wallpaper_accent};
pub use picker::{hex_upper, pick_color};
#[cfg(windows)]
pub use player::show_player;
#[cfg(windows)]
pub use privacy::{PrivacyWatch, spawn_privacy_watch};
#[cfg(windows)]
pub use smooth::{smooth_config, smooth_running, watch_smooth};
#[cfg(windows)]
pub use sound::chime;
#[cfg(windows)]
pub use sysinfo::{cpu_times, drives, logical_cpus, memory, net_bytes, processes, uptime_s};
#[cfg(windows)]
pub use transfers::{TransferWatch, spawn_transfer_watch};
#[cfg(windows)]
pub use startup::{choose_color, font_families, login_item, repair_login_item, set_login_item};
#[cfg(windows)]
pub use system::{LocalTime, local_stamp, local_time, power_status, spawn_system_watch};

#[cfg(windows)]
pub use window::{
    Edge, Hwnd, accent_color, animations_enabled, apps_use_light_theme, clipboard_text, has_focus,
    make_tool_window, place_window, release_focus, show_program, set_clipboard_text, set_shown,
    set_window_region, system_scale, take_focus, top_position, transparency_enabled, watch_system_settings,
};
