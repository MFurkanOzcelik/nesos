// Release builds must not open a console window next to the island.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use adacik_core::event;
use adacik_core::notif;
use adacik_core::settings::{self, Settings};
use adacik_core::store::Saver;

fn main() -> Result<(), adacik_ui::PlatformError> {
    // Installer: `--shortcut <file.lnk>` writes a shortcut to this program (with the app's
    // AppUserModelID and the `nesos.ico` next to it) and exits without starting the island.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "--shortcut") {
        std::process::exit(match (args.next(), std::env::current_exe()) {
            (Some(lnk), Ok(exe)) => {
                let ico = exe.with_file_name("nesos.ico");
                let ico = ico.is_file().then_some(ico.as_path());
                match adacik_win::make_shortcut(std::path::Path::new(&lnk), &exe, ico, notif::OWN_AID) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("adacik: shortcut failed: {e}");
                        1
                    }
                }
            }
            _ => 2,
        });
    }
    // Messages go to stderr: invisible in a normal start, captured when stderr is redirected.
    let mut notifs = Vec::new();
    let mut notif_seen = 0;
    let mut app_icon_keys = Vec::new();
    let mut notif_icon_keys = Vec::new();
    let mut tools = adacik_ui::ToolsInit::default();
    let mut weather = adacik_core::weather::Cache::default();
    let mut fx_cache = None;
    let mut cal_cache = adacik_core::calendar::CalCache::default();
    let mut calsync = adacik_core::calendar::CalSync::default();
    let mut local_events = adacik_core::calendar::LocalEvents::new();
    let mut notes = Vec::new();
    let mut clips = Vec::new();
    let mut launch = None;
    let mut start_used = Default::default();
    let mut reminders = Vec::new();
    let mut spotify = None;
    let mut shelf = Vec::new();
    let mut phone_store = None;
    let mut unreadable = false;
    adacik_ui::set_language(&Settings::default());
    let (settings, save_path) = match settings::state_path() {
        None => {
            eprintln!("adacik: %APPDATA% is not set; starting with defaults, settings are not saved");
            (Settings::default(), None)
        }
        Some(path) => match settings::load(&path) {
            // Only the settings and the notification history (plus the names of the stored
            // icons) stay in memory; the saver re-reads the rest when it writes, and icons are
            // read from the file when a page needs them.
            Ok(state) => {
                // First: names made below are in the interface language already.
                adacik_ui::set_language(&state.settings);
                (notifs, notif_seen) = notif::from_state(&state.extra);
                app_icon_keys = notif::icon_keys(&state.extra, "appIcons");
                notif_icon_keys = notif::icon_keys(&state.extra, "notifIcons");
                // Calculator history and picked colours (small top-level keys).
                tools = adacik_ui::tools_state(&state.extra);
                // Last forecast / place and exchange rates (a few KB): the panel shows them at
                // once and asks the network only when they are old.
                weather = adacik_core::weather::Cache::from_state(&state.extra);
                fx_cache = adacik_core::rates::FxCache::from_state(&state.extra);
                // Last calendar sync, its sources and the island's own entries.
                cal_cache = adacik_core::calendar::CalCache::from_state(&state.extra);
                calsync = adacik_core::calendar::CalSync::from_state(&state.extra);
                local_events = adacik_core::calendar::local_events_from_state(&state.extra);
                // Notes, quick launch shortcuts and the clipboard history (texts and picture
                // names; the pictures stay in the `clips` folder, thumbnails in the file).
                notes = adacik_core::notes::from_state(&state.extra);
                launch = adacik_core::launch::from_state(&state.extra);
                start_used = adacik_core::start::used_from_state(&state.extra);
                reminders = adacik_core::remind::from_state(&state.extra);
                spotify = adacik_core::spotify::Link::from_state(&state.extra);
                // File shelf: names and paths only, the files stay where they are.
                shelf = adacik_core::shelf::from_state(&state.extra);
                // Phone link: pairing secret, paired phones (with their keys) and their items.
                phone_store = Some(adacik_core::phone::Store::from_state(&state.extra, adacik_phone::new_secret));
                let dir = clip_dir(&path);
                let mut salt = std::process::id() as u64;
                clips = adacik_core::clips::from_state(
                    &state.extra,
                    |h| dir.join(format!("{h}.png")).is_file(),
                    || adacik_ui::new_clip_id(&mut salt),
                );
                (state.settings, Some(path))
            }
            Err(e) => {
                // Never overwrite a file we could not read: it may hold notes and clips that a
                // later version (or the user) can still recover.
                eprintln!(
                    "adacik: state file unreadable ({e}); starting with defaults and NOT saving, \
                     the file is left untouched"
                );
                unreadable = true;
                (Settings::default(), None)
            }
        },
    };

    // A trial on a copied state file, or a debug build, must not put itself in the startup list.
    if settings.login && !cfg!(debug_assertions) && std::env::var_os("ADACIK_STATE").is_none() {
        if let Err(e) = adacik_win::repair_login_item() {
            eprintln!("adacik: start with Windows not repaired ({e})");
        }
    }

    let (events_tx, events) = event::channel();
    if unreadable {
        events_tx.send(event::Event::StateUnreadable);
    }
    // Battery, Do Not Disturb, full screen, screen on/off: one event-driven thread.
    if let Err(e) = adacik_win::spawn_system_watch(events_tx.clone()) {
        eprintln!("adacik: system watcher not started ({e}); battery and DND stay hidden");
    }
    // Now playing and the master volume: one more event-driven thread (WinRT / Core Audio).
    let media = match adacik_win::spawn_media_watch(events_tx.clone()) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!("adacik: media watcher not started ({e})");
            None
        }
    };
    // Windows notifications (woken by the shell's toast WNF signal) and their icons.
    let notif = match adacik_win::spawn_notif_watch(events_tx.clone(), save_path.clone()) {
        Ok(n) => Some(n),
        Err(e) => {
            eprintln!("adacik: notification watcher not started ({e})");
            None
        }
    };
    // Clipboard history: one thread asleep until Windows says the clipboard changed. Only when
    // the state is saved: pictures written to the folder must end up in a list that is kept.
    let clip_dir = save_path.as_deref().map(clip_dir);
    let clip_ctl = match &clip_dir {
        Some(dir) => match adacik_win::spawn_clip_watch(events_tx.clone(), dir.clone(), save_path.clone()) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("adacik: clipboard watcher not started ({e}); no clipboard history");
                None
            }
        },
        None => None,
    };
    // Weather / exchange rates: no thread until a page asks (each request runs on its own).
    let net = adacik_net::Net::new(events_tx.clone());
    // Updates: no thread until a check runs (a minute after start, then every 6 hours).
    let updater = adacik_net::update::Updater::new(events_tx.clone());
    let ui_tx = events_tx.clone();
    let phone_tx = events_tx.clone();
    let saving = save_path.is_some();
    let saver = Saver::spawn(save_path, events_tx);
    // Phone link: no thread until a phone is paired (or pairing is started). Only when the state
    // is saved: a pairing that is not kept would leave the phone with a key nobody knows.
    let phone = match (phone_store, adacik_win::downloads_dir()) {
        (Some(store), Some(dl)) if saving => Some(adacik_phone::Phone::new(store, phone_tx, saver.sender(), &dl)),
        _ => None,
    };
    let result = adacik_ui::run(adacik_ui::Init {
        settings,
        commands: saver.sender(),
        events,
        media,
        notifs,
        notif_seen,
        app_icon_keys,
        notif_icon_keys,
        notif,
        tools,
        net,
        weather,
        fx_cache,
        cal_cache,
        calsync,
        local_events,
        notes,
        clips,
        launch,
        start_used,
        reminders,
        spotify,
        clip_ctl,
        clip_dir,
        events_tx: ui_tx,
        shelf,
        phone,
        updater: updater.clone(),
    });
    // Like Electron's will-quit: a save still inside its debounce window is written now.
    saver.shutdown();
    // electron-updater autoInstallOnAppQuit: a downloaded, verified update installs now (no-op
    // when there is none, when "Kur" already started it, or with the test feed).
    updater.install_on_quit();
    result
}

/// main.js `clipDir()`: `clips` next to the state file.
fn clip_dir(state: &std::path::Path) -> std::path::PathBuf {
    state.parent().map_or_else(|| std::path::PathBuf::from("clips"), |p| p.join("clips"))
}
