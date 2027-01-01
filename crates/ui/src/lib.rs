//! Window, drawing, animation and input (Slint, software renderer).
//!
//! The island is one transparent, topmost tool window. While closed only a thin strip is drawn and
//! the window region is clipped to the hover zone around it, so the rest of the screen stays
//! clickable. Hover opens the panel; everything is driven by window messages, one-shot timers and
//! worker events, nothing ticks while the island sits idle.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use adacik_core::accent;
use adacik_core::closed;
use adacik_core::event::{
    Command, Cover, Event, EventReceiver, Icon, MediaCommand, MediaInfo, NotifRequest, Patch, Power,
    Toast, icon_key,
};
use adacik_core::grid;
use adacik_core::notif::{self, Notif};
use adacik_core::settings::Settings;
use adacik_core::look;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};

pub use prefs::set_language;
pub use slint::PlatformError;
pub use tools::{ToolsInit, tools_state};
use smooth::Shows;
use adacik_core::{lang, say, sayf};

/// A clipboard history id for a stored entry that has none (main.js `newId`).
pub fn new_clip_id(salt: &mut u64) -> String {
    clips::new_id(now_ms(), salt)
}

mod activity;
mod art;
mod cal;
mod clips;
mod edit;
mod fx;
mod glow;
mod keys;
mod launch;
mod lyrics;
mod notes;
mod phone;
mod mixer;
mod prefs;
mod remind;
mod shelf;
mod shot;
mod smart;
mod smooth;
mod claude;
mod command;
mod side;
mod players;
mod song;
mod start;
mod sysmon;
mod tools;
mod translate;
mod update;
mod weather;

slint::slint! {
    #[edition = "1.19"]

    // The interface language: every text below is written in both, side by side. Rust has the same
    // pair as `say!` (core::lang).
    export global Lang {
        in property <bool> en;
    }

    // style.css tokens. Dark values are the final "near-black glass" override, light ones the
    // [data-theme="light"] block.
    export global Theme {
        in property <bool> dark: true;
        in property <color> accent: #f08a24;
        in property <color> on-accent: #16120a;
        // The accent of small text and icons: darker on the light theme (core::accent::ink).
        in property <color> ink: #f08a24;
        // Windows "Animation effects" off: like Electron's prefers-reduced-motion rule, the
        // transitions become (practically) instant.
        in property <bool> reduce-motion: false;

        // Panel tint, top and bottom: a near-black (or near-white) touch of the accent's hue, worked
        // out in Rust (core::accent::panel_tint). Also the background of popovers.
        in property <color> panel-1: #1a1715;
        in property <color> panel-2: #13100d;
        // panel-1 -> panel-2, dithered (crate::glow::panel_strip); empty until Rust sets it
        in property <image> panel-bg;
        // The glass window behind the island (adacik-win) draws the panel's background and shadow;
        // off where Windows cannot blur, and the panel is opaque then.
        in property <bool> glass: false;
        // Surfaces and text follow the Smooth shell's palette (docs/PLAN_SMOOTH.md), so that the
        // two look like one system: card, what is under the pointer (card + glow), what is chosen.
        // Border of one logical pixel. The software renderer cuts border widths down to whole pixels,
        // so below 100 % a plain 1px would draw nothing; Rust keeps this one at a pixel or more.
        in property <length> hair: 1px;
        out property <color> panel-line: dark ? #ffffff17 : #00000014;
        // The open panel's edge catches the light a little more than the lines inside it.
        out property <color> rim: border == 0 ? transparent
            : border == 2 ? (dark ? #ffffff73 : #0000004d)
            : dark ? #ffffff21 : #ffffffb3;
        // settings.border: 0 none, 1 normal, 2 clearer
        in property <int> border: 1;
        // settings.shadows and settings.corners as shares: how dark the shadows are, and how round
        // the island, its bubbles and what pops up. The cards inside keep their corners.
        in property <float> shadow: 1;
        in property <float> round: 1;
        public pure function shade(c: color) -> color {
            return c.transparentize(1 - self.shadow);
        }
        out property <color> tile: dark ? #ffffff11 : #ffffff80;
        out property <color> tile-h: dark ? #ffffff20 : #ffffffbf;
        out property <color> tile-a: dark ? #ffffff2b : #ffffffe6;
        out property <color> key: dark ? #ffffff1f : #ffffffbf;
        out property <color> key-h: dark ? #ffffff2b : #ffffff;
        out property <color> well: dark ? #ffffff11 : #0000000d;
        out property <color> txt: dark ? #f6f6f8 : #16161a;
        // Light: darker than Smooth's 62 % and 44 %. Over a black window the light glass is only
        // #c7c9cc, where the fainter one gave 2.9:1; now it has 4.7:1.
        out property <color> sub: dark ? #ffffffa8 : rgba(0, 0, 0, 0.72);
        out property <color> dim: dark ? #ffffff6b : rgba(0, 0, 0, 0.60);
        // `sub` without the transparency, for icons in places that move: the software renderer draws a
        // path once for every part of the window it repaints, and a see-through one gets brighter
        // each time.
        out property <color> sub-solid: dark ? #b4b5b7 : #424347;
        out property <color> faint: dark ? #ffffff1f : #00000024;
        // Status colours, one per meaning everywhere: green success, amber warning, red error /
        // destructive. The light-theme values are darker so small text on the pale panel keeps
        // a 4.5:1 contrast (the dark-theme ones washed out to ~2.5:1 there).
        out property <color> ok: dark ? #4ade80 : #11602a;
        out property <color> warn: dark ? #fbbf24 : #7d4500;
        // Processor and memory load in percent: their own colour until it gets high. The number
        // always stands next to it, so the colour is never the only sign.
        public pure function load(percent: float, own: color) -> color {
            return percent > 92 ? self.err : percent > 80 ? self.warn : own;
        }
        out property <color> err: dark ? #f87171 : #a02114;

        // Corners, one per kind of surface.
        out property <length> r-panel: 28px * round;
        out property <length> r-menu: 18px * round;
        out property <length> r-card: 16px;
        out property <length> r-tile: 15px;
        out property <length> r-field: 14px;
        out property <length> r-row: 12px;
        out property <length> r-ctl: 10px;
        out property <length> r-tip: 11px * round;

        // Motion, one duration per kind of movement; the curves are in Ease. `springy` off (the
        // calm style) drops the overshoot; `speed` is 0.72 relaxed, 1 normal, 1.4 snappy.
        in property <bool> springy: true;
        in property <float> speed: 1;
        // Family of an installed font (settings.font); empty = Windows' own.
        in property <string> font;
        // Durations collapse with reduce-motion.
        out property <duration> d-open: reduce-motion ? 1ms : 420ms / speed;
        out property <duration> d-close: reduce-motion ? 1ms : 360ms / speed;
        out property <duration> d-follow: reduce-motion ? 1ms : 300ms / speed;
        out property <duration> d-touch: reduce-motion ? 1ms : 200ms / speed;
        out property <duration> d-press: reduce-motion ? 1ms : 90ms / speed;
        // Content: the old one leaves fast, the new one comes in while it settles.
        out property <duration> d-in: reduce-motion ? 1ms : 150ms / speed;
        out property <duration> d-out: reduce-motion ? 1ms : 80ms / speed;
        out property <duration> enter: reduce-motion ? 1ms : 380ms / speed;
        // Items of a grid or list come in as a short wave, at most 120 ms behind the first.
        public pure function wave(i: int) -> duration {
            return reduce-motion ? 0ms : Math.min(120ms, i * 10ms) / speed;
        }
    }

    // The curves of Theme's durations: cubic-bezier fits (within 1 %) of Smooth's springs, so nothing
    // has to be simulated: open w15 z0.78, close w19 z1, follow w22 z0.82, touch w32 z1. Not in
    // Theme because that one is public to Rust, which cannot take a curve.
    global Ease {
        out property <easing> open: Theme.springy ? cubic-bezier(0.27, 0.23, 0.2, 1.2) : cubic-bezier(0.28, 0.32, 0.18, 0.97);
        out property <easing> close: cubic-bezier(0.28, 0.32, 0.18, 0.97);
        out property <easing> follow: Theme.springy ? cubic-bezier(0.26, 0.23, 0.18, 1.17) : cubic-bezier(0.28, 0.32, 0.18, 0.97);
        out property <easing> touch: cubic-bezier(0.25, 0.26, 0.17, 1);
        out property <easing> out: cubic-bezier(0.16, 1, 0.3, 1);
    }

    // Clock for the looping closed-pill motion (eq bars, sliding title). Fed by a 30 fps Rust
    // timer instead of animation-tick(), which redraws at the display rate (~60 fps) and cost
    // about 3 % of a core while music played; 30 fps halves that and still reads as smooth.
    export global Ticker {
        in property <duration> now;
    }

    // A player in the switch (crate::players); `letter` stands in for a missing icon.
    export struct MediaApp { name: string, letter: string, icon: image, has-icon: bool }

    // Now playing, filled from the media worker. The cover images are small: one rounded copy
    // per place at its exact pixel size (crate::art; the tile's only while the panel is open,
    // the page's only while that page is open) and, only while the media page is open, the
    // frosted glow behind that page (crate::glow).
    export global Media {
        in property <bool> has: false;
        in property <string> title: "";
        in property <string> artist: "";
        // the players to switch between (none with fewer than two) and the one shown
        in property <[MediaApp]> apps;
        in property <int> app;
        callback choose(int);
        // to the song where it plays
        callback show();
        // A track change is one motion on one timeline: Rust flips `xf` once (when the new
        // cover is there, or COVER_WAIT has passed) and every place derives the same progress
        // from it (`k`, 0 -> 1 or back, over `xdur`, ease-in-out). Covers and glow blend old ->
        // new along it; text, progress and lyrics dip out and back in (|2k - 1|), Rust swapping
        // their content at the midpoint while they are invisible. Same-track cover updates
        // only flip `art-b`, whose blend uses the same duration and curve.
        in property <bool> xf: false;
        out property <duration> xdur: Theme.reduce-motion ? 1ms : 500ms;
        in property <bool> playing: false;
        in property <bool> has-cover: false;
        // Two slots per place so a new cover crossfades over the old one: `art-b` says which
        // holds the current cover; Rust empties the other once the fade is over.
        in property <bool> art-b: false;
        in property <image> pill-a;
        in property <image> pill-b;
        // The media tile's cover fills the tile, shaded toward the bottom for the text over it
        // (crate::art::tile_cover). Its size depends on the grid, so the tile reports it.
        in property <image> tile-a;
        in property <image> tile-b;
        // the tile's logical width and height, and whether it is the big (stacked) design
        callback tile-size(length, length, bool);
        in property <image> page-a;
        in property <image> page-b;
        // The page cover fades into the glow instead of sitting on it (crate::art::PAGE_MELT).
        in property <bool> page-melt: false;
        // #glow behind the media page (opacity baked in) and the shade over it (--glow-dim);
        // `glow` is slot a, `glow-b` slot b (same `art-b` switch as the covers)
        in property <image> glow;
        in property <image> glow-b;
        in property <float> glow-dim: 0.15;
        in property <float> glow-dim-b: 0.15;
        // Master volume of the default output device, 0..100 (-1 not known yet), and its mute
        // switch. The page moves them at once; Rust sends them on (vol-input at most every 50 ms
        // while dragging, vol-change when it ends).
        in-out property <int> vol: -1;
        in-out property <bool> muted: false;
        callback vol-input(int);
        callback vol-change(int);
        callback mute(bool);
        // The synced lyric line being sung (empty: show title · artist) and how far into it
        // (0..1); a long line slides along with the singing.
        in property <string> line;
        in property <float> line-prog;
        // The closed pill's edge as far as the song has got (core::closed::outline; settings.songLine),
        // empty while it is off or the player tells no length.
        in property <bool> edge: true;
        in property <string> outline;
        callback toggle();
        callback prev();
        callback next();
        // Bass pulse around the closed mini pill (settings.bass): the cover's main colour
        // (crate::art::tint; the accent for a grey cover or none) and the bass level 0..1, set
        // from the capture on Ticker frames only while the pulse runs.
        in property <bool> bass-on: true;
        // A title too long for the closed island slides (settings.marquee).
        in property <bool> marquee: true;
        in property <bool> has-tint: false;
        in property <color> cover-tint;
        // settings.albumColour: off, both of them are the accent
        in property <bool> album-colour: true;
        out property <color> tint: self.has-tint && self.album-colour ? self.cover-tint : Theme.accent;
        // The same colour where it has to read on the panel (core::accent::legible), for the
        // sound bars.
        in property <color> cover-on-dark;
        in property <color> cover-on-light;
        out property <color> bars: !self.has-tint || !self.album-colour ? Theme.accent
            : Theme.dark ? self.cover-on-dark : self.cover-on-light;
        in property <float> bass;
    }

    // One row of the notifications page: a day header when `day` is set, a card otherwise.
    export struct NotifRow {
        day: string,
        id: string,
        app: string,
        ago: string,
        title: string,
        body: string,
        icon: image,
        has-icon: bool,
        letter: string,
        glyph: string,
        // unread (.new), the one just clicked on the island (.focus), opened up (.exp),
        // fading out after "remove" (.gone)
        fresh: bool,
        focus: bool,
        exp: bool,
        gone: bool,
        // "Aç" (one of our pages, `to`), "Uygulamayı aç" (the sending app), or empty
        open-label: string,
        // what its own button says: the code of a sign-in message, "Katıl" for a call, or empty
        code: string,
        call: bool,
    }

    // App filter chip on the notifications page ("Tümü" has an empty app).
    export struct NotifChip {
        app: string,
        label: string,
        count: int,
        icon: image,
        has-icon: bool,
        letter: string,
        sel: bool,
        // kept off the island
        muted: bool,
    }

    // Notifications: the one on the closed island and the page (filled from Rust).
    export global Notifs {
        in property <string> title;
        in property <string> body;
        in property <string> letter;
        in property <string> glyph;
        in property <image> icon;
        in property <bool> has-icon;
        // width of the closed island for the notification shown last (kept after it ends)
        in property <length> island-w: 280px;
        // its own button, as in NotifRow, and how wide it is
        in property <string> code;
        in property <bool> call;
        in property <length> code-w;
        callback take-code();
        callback copy-code(int);
        // the only app on the page, and whether it is kept off the island
        in property <string> one;
        in property <bool> one-muted;
        callback mute();
        // The sending app's main colour for the light around the island (accent without one).
        in property <color> glow: #f08a24;

        in property <[NotifRow]> rows;
        in property <[NotifChip]> chips;
        in property <bool> any;
        in property <bool> dnd;
        // whose Do Not Disturb is followed ("Windows", "Smooth"; "" = our own switch, or off)
        in property <string> dnd-by;
        in property <bool> off;
        in property <bool> sure;
        callback toggle(int);
        callback remove(int);
        callback copy(int);
        callback open-app(int);
        callback filter(string);
        callback clear();
        callback dnd-toggle();
        // tNotifs: unread count (`ntUnread()`) and "app · title" of the newest one ("" = none).
        in property <int> unread;
        in property <string> last;
    }

    // ---- stage 7: screenshot island, text capture, file shelf, activity banner ----
    // app.js icons, circles and rects written as paths (Slint's Path takes path commands only).
    export global Ic7 {
        out property <string> shot: "M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0";
        out property <string> scan: "M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2M7 8h8M7 12h10M7 16h6";
        out property <string> shelf: "M3 3h18a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4";
        out property <string> phone: "M8.5 2h7A2.5 2.5 0 0 1 18 4.5v15a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 19.5v-15A2.5 2.5 0 0 1 8.5 2zM11 18h2";
        out property <string> bell: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0";
        out property <string> check: "M20 6 9 17l-5-5";
        out property <string> doc: "M7 3h7l4 4v14H7zM14 3v4h4";
    }

    // A shelf file in the list: `sub` is "Tür · boyut" (empty until read, "Dosya bulunamadı"
    // for a missing file); `icon` is Windows' icon, a thumbnail for pictures.
    export struct ShelfRow { name: string, path: string, sub: string, missing: bool, icon: image, has-icon: bool }
    // The info panel's file. Empty values hide their row; `folder` is cut in the middle,
    // `folder-full` is its tooltip.
    export struct ShelfInfo {
        name: string, kind: string, missing: bool, size: string, modified: string, added: string,
        dims: string, folder: string, folder-full: string,
    }
    // vShelf: the files on the shelf (a list and the selected file's info panel); `over` while
    // files are dragged over the island.
    export global Shelf {
        in property <[ShelfRow]> items;
        // "N dosya · toplam boyut"
        in property <string> summary;
        in property <int> sel;
        in property <ShelfInfo> info;
        // the panel's picture or icon and its logical size (its pixels drawn 1:1)
        in property <image> preview;
        in property <bool> has-preview;
        in property <length> preview-w;
        in property <length> preview-h;
        in property <bool> over;
        // The empty page's dashed frame, made for its size.
        in property <string> dashes;
        callback frame(float, float);
        callback browse();
        callback select(int);
        callback open(int);
        callback reveal(int);
        callback remove(int);
        callback drag(int);
        // Sending one file to a phone by QR code (main.js `share:start`); `sharing` while the
        // one-file server runs. The panel shows it whenever the shelf is open.
        in property <bool> sharing;
        in property <image> share-qr;
        in property <string> share-name;
        in property <int> share-hits;
        callback share(int);
        callback share-stop();
        callback share-copy();
    }

    // The screenshot island (#shotv) and the text capture page (vOcr).
    export global Shot {
        in property <image> thumb;
        in property <length> thumb-w: 100px;
        in property <string> head;
        in property <bool> saved;
        // "Metni çıkar" is reading: its button says "Okunuyor…".
        in property <bool> busy;
        // The countdown bar along the bottom (.sbar): each new `bar-gen` runs it from full to
        // empty in `bar-ms`; `running` false freezes it where it is (hover hold).
        in property <int> bar-gen;
        in property <duration> bar-ms: 6000ms;
        // Where a new run of the bar starts (1 = full; less when it resumes after a hover).
        in property <float> bar-from: 1;
        in property <bool> running;
        callback act(string);
        callback take();
        callback capture-text();
        // vOcr: `load` bumps when Rust replaces the text.
        in property <string> text;
        in property <int> load;
        // "N karakter · düzenleyebilirsin" / "Windows metin tanıma"
        in property <string> count;
        callback edited(string);
        callback again();
        callback copy(string);
    }

    // #act: a short banner on the closed island (banner()).
    export global Act {
        in property <string> icon;
        // `--c`: the banner's colour; without one the icon is plain text colour.
        in property <color> tint;
        in property <bool> tinted;
        in property <string> title;
        in property <string> sub;
        // A banner is up; otherwise the act pill shows the running transfers (paintAct).
        in property <bool> banner;
        // .acring: the headset's battery next to its banner (-1: none).
        in property <int> ring: -1;
        // Transfers: the first one's title and right-hand text, a copy's fill (0..1); a
        // download's total is unknown, its bar flows instead.
        in property <bool> copy;
        in property <string> prog-title;
        in property <string> prog-meta;
        in property <float> prog-pct;
    }

    // Stage 8 icons (app.js ic() paths, rects and circles written as paths).
    export global Ic8 {
        out property <string> headphones: "M3 14v-2a9 9 0 0 1 18 0v2M4.5 14h1a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2zM18.5 14h1a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2z";
        out property <string> down: "M12 4v12M6 11l6 6 6-6M5 20h14";
        out property <string> files: "M8 3h7l5 5v10a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM15 3v5h5M3 7v12a2 2 0 0 0 2 2h9";
        out property <string> sun: "M16 12a4 4 0 1 1-8 0a4 4 0 1 1 8 0M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41";
    }

    // Camera / microphone in use (#pdot) and the connected headset (#infoBt).
    export global Live {
        in property <bool> priv;
        in property <bool> priv-cam;
        in property <string> priv-tip;
        in property <bool> bt;
        // The headset battery, 0..=100; -1 when Windows does not report it (ring left empty).
        in property <int> bt-bat: -1;
        in property <bool> bt-low;
        in property <string> bt-tip;
    }

    // The system monitor page (vMon) and tile (tMonitor), filled from Rust while shown.
    // `windows`: a part of Windows, which has no icon of its own.
    export struct MonRow { name: string, value: string, other: string, bar: float, windows: bool, letter: string, has-icon: bool, icon: image }
    export struct MonDrive { name: string, free: string, sub: string, frac: float, full: bool }
    export global SysMon {
        // Which section: 0 processor, 1 memory, 2 network, 3 storage.
        in-out property <int> sel;
        // the tile's gauge, 0..100
        in property <float> cpu;
        in property <float> mem;
        in property <string> cpu-v;
        in property <string> cpu-sub;
        in property <string> mem-v;
        in property <string> mem-sub;
        in property <string> down-v;
        in property <string> up-v;
        in property <string> net-peak;
        // the chosen section's, and the small ones of the side list
        in property <image> chart;
        in property <image> cpu-mini;
        in property <image> mem-mini;
        in property <image> down-mini;
        in property <[MonRow]> rows;
        // the system's first
        in property <[MonDrive]> drives;
        callback choose(int);
        // Each reading's own colour, the same on the home tile and on the page.
        out property <color> teal: Theme.dark ? #2fc7a8 : #107a64;
        out property <color> cpu-tint: Theme.load(self.cpu, Theme.accent);
        out property <color> mem-tint: Theme.load(self.mem, self.teal);
    }

    // The window's one tooltip (Electron's `title="…"`, which Chromium shows as a native balloon).
    // Slint has none, so every control that had a title carries a `Tipper`, which writes what to
    // show and where into this global; the Island draws a single balloon from it on top of the
    // open panel. No per-control timers: the 500 ms delay is one Slint Timer in the Island that
    // runs only while `armed`.
    global Tip {
        in-out property <string> text;
        // The anchor (the hovered control) in window coordinates.
        in-out property <length> ax;
        in-out property <length> ay;
        in-out property <length> aw;
        in-out property <length> ah;
        // Above the anchor if it fits: under a settings row the next one is read.
        in-out property <bool> above;
        // Waiting out the delay / on screen.
        in-out property <bool> armed;
        in-out property <bool> shown;
        // A tip was on screen a moment ago: the next one shows at once (Windows' "reshow"), so
        // running the cursor along a row of buttons reads them without waiting each time.
        in-out property <bool> warm;
        // Which Tipper owns the tip: a leave from one that no longer owns it changes nothing (the
        // enter of the next control may be handled before the leave of the previous one).
        in-out property <int> seq;
    }

    // Covers its parent (give it the parent's size) and drives `Tip` for it: `on` is "hovered or
    // keyboard-focused", `pressed` hides the tip at once (as a native tooltip does on click) and
    // keeps it away until the cursor leaves and comes back. An empty `text` shows nothing.
    component Tipper inherits Rectangle {
        in property <string> text;
        in property <bool> on;
        in property <bool> pressed;
        in property <bool> above;
        property <int> me: -1;
        function take() {
            if root.text == "" { return; }
            Tip.seq += 1;
            root.me = Tip.seq;
            Tip.text = root.text;
            Tip.ax = root.absolute-position.x;
            Tip.ay = root.absolute-position.y;
            Tip.aw = root.width;
            Tip.ah = root.height;
            Tip.above = root.above;
            if Tip.shown || Tip.warm {
                Tip.armed = false;
                Tip.shown = true;
            } else {
                Tip.armed = true;
            }
        }
        function drop() {
            if Tip.seq != root.me { return; }
            root.me = -1;
            if Tip.shown { Tip.warm = true; }
            Tip.armed = false;
            Tip.shown = false;
        }
        changed on => { if self.on { root.take(); } else { root.drop(); } }
        changed pressed => {
            if self.pressed && Tip.seq == root.me {
                Tip.armed = false;
                Tip.shown = false;
                Tip.warm = false;
            }
        }
        // A label that changes under the cursor ("Notu sil" -> "Silmek için tekrar bas").
        changed text => { if Tip.seq == root.me { Tip.text = self.text; } }
    }

    // app.js ic(): 24-unit stroke icons, stroke-width 1.75, round caps. `solid` is a second
    // shape drawn filled (play / skip triangles).
    component Icon inherits Rectangle {
        in property <string> d: "";
        in property <string> solid: "";
        in property <color> tint: Theme.txt;
        in property <float> weight: 1.75;
        property <float> k: self.width / 24px;
        if root.d != "": Path {
            width: root.width;
            height: root.height;
            viewbox-x: 0;
            viewbox-y: 0;
            viewbox-width: 24;
            viewbox-height: 24;
            commands: root.d;
            fill: transparent;
            stroke: root.tint;
            stroke-width: root.weight * root.k * 1px;
            stroke-line-cap: round;
        }
        if root.solid != "": Path {
            width: root.width;
            height: root.height;
            viewbox-x: 0;
            viewbox-y: 0;
            viewbox-width: 24;
            viewbox-height: 24;
            commands: root.solid;
            fill: root.tint;
        }
    }

    // drawArt(): the cover, or a grey square with a note when there is none. The software
    // renderer neither rounds an image's corners nor smooths its scaling, so Rust hands each
    // place (`kind`: 0 mini pill, 1 big tile, 2 small tile, 3 media page) a copy already at its
    // pixel size with the corners in its alpha (crate::art; sizes and radii must match there).
    // A new cover fades in over the old one (350 ms ease-out, at once with reduce-motion), and a
    // hairline on top keeps light covers from melting into a light panel and dark ones into a
    // dark one.
    // Slot a lies under slot b and stays opaque whenever there is a cover: b fades in over it
    // (a -> b) or out of it (b -> a, Rust has just put the new cover into a). Fading both at once
    // dipped the cover halfway (two half-transparent layers let the panel through).
    component Art inherits Rectangle {
        in property <int> kind;
        // 0 the mini pill, 3 the media page (the tile draws its own, see MediaTileContent)
        property <image> a: kind == 0 ? Media.pill-a : Media.page-a;
        property <image> b: kind == 0 ? Media.pill-b : Media.page-b;
        property <duration> fade: Media.xdur;
        Rectangle {
            border-radius: root.border-radius;
            background: #80808859;
            opacity: Media.has-cover ? 0 : 1;
            animate opacity { duration: root.fade; easing: ease-in-out; }
            Icon {
                x: parent.width * 0.2;
                y: parent.height * 0.2;
                width: parent.width * 0.6;
                height: parent.height * 0.6;
                d: "M9 18V6l11-2v12M4 18a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M15 16a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0";
                tint: #ffffff8c;
                weight: 2;
            }
        }
        Image {
            width: parent.width;
            height: parent.height;
            source: root.a;
            image-fit: fill;
            opacity: Media.has-cover ? 1 : 0;
            animate opacity { duration: root.fade; easing: ease-in-out; }
        }
        Image {
            width: parent.width;
            height: parent.height;
            source: root.b;
            image-fit: fill;
            opacity: Media.has-cover && Media.art-b ? 1 : 0;
            animate opacity { duration: root.fade; easing: ease-in-out; }
        }
        Rectangle {
            border-radius: root.border-radius;
            // one physical pixel at any scale: a hairline, not a frame (none on a melting cover)
            visible: !(root.kind == 3 && Media.page-melt);
            // (a touch more: it is cut down to a whole number)
            border-width: 1.01phx;
            border-color: Theme.dark ? #ffffff1a : #0000001a;
        }
    }

    // .mctl button: round, sub colour, tile-h on hover, pressed scale .84. The tile's play/pause
    // one (`primary`) sits in a soft disc instead of Electron's solid accent one, which weighed
    // too much against the cover; `on-art` draws it in white for the tile's shaded cover.
    component RoundButton inherits Rectangle {
        in property <bool> primary: false;
        in property <bool> on-art: false;
        in property <length> size: 28px;
        in property <string> d: "";
        in property <string> solid: "";
        in property <float> weight: 1.75;
        in property <length> icon: 14px;
        in property <string> label;
        callback clicked();
        width: self.size;
        height: self.size;
        accessible-role: button;
        accessible-label: self.label;
        property <float> s: touch.pressed ? 0.84 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.width / 2;
            background: root.on-art
                ? (root.primary ? (touch.has-hover ? #ffffff47 : #ffffff2e) : touch.has-hover ? #ffffff24 : transparent)
                : (root.primary ? (touch.has-hover ? Theme.tile-h : Theme.tile-a) : touch.has-hover ? Theme.tile-h : transparent);
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: root.icon * root.s;
            height: root.icon * root.s;
            d: root.d;
            solid: root.solid;
            weight: root.weight;
            tint: root.on-art
                ? (root.primary || touch.has-hover ? #ffffff : #ffffffe0)
                : (root.primary || touch.has-hover ? Theme.txt : Theme.sub);
        }
        Tipper { width: root.width; height: root.height; text: root.label; on: touch.has-hover; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // The media tile (Electron .t-media, redrawn): the cover fills the tile with the tile's own
    // corners, shaded toward the bottom (crate::art::tile_cover, which also guarantees 4.5:1 for
    // the white text there), with the title (up to two lines), the artist and the transport on
    // it. Wide (one row): title and artist beside a play button, the title taking both lines
    // when it would not fit on one. No cover: the same layout on the plain tile in theme
    // colours. "Çalan bir şey yok" without a session. Drawn above the tile's own TouchArea so
    // the buttons get their clicks; the rest of it lets clicks through to open the media page.
    component MediaTileContent inherits Rectangle {
        in property <bool> big;
        in property <bool> hover;
        in property <length> radius: Theme.r-tile;
        // The tile's own size (the box shrinks while pressed): what the cover copy is made for.
        in property <length> full-w;
        in property <length> full-h;
        init => { Media.tile-size(self.full-w, self.full-h, self.big); }
        changed full-w => { Media.tile-size(self.full-w, self.full-h, self.big); }
        changed full-h => { Media.tile-size(self.full-w, self.full-h, self.big); }
        changed big => { Media.tile-size(self.full-w, self.full-h, self.big); }
        property <bool> art: Media.has && Media.has-cover;
        property <duration> fade: Media.xdur;
        property <color> ink: self.art ? #ffffff : Theme.txt;
        // artist: white at .82 on the shade (still 4.5:1 there, see art::TEXT_LUMA)
        property <color> ink2: self.art ? #ffffffd1 : Theme.sub;
        animate ink, ink2 { duration: root.fade; }
        property <string> note: "M9 18V6l11-2v12M4 18a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M15 16a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0";

        if Media.has: Image {
            width: parent.width;
            height: parent.height;
            source: Media.tile-a;
            image-fit: fill;
            // under slot b, opaque while there is a cover (see Art)
            opacity: root.art ? 1 : 0;
            animate opacity { duration: root.fade; easing: ease-in-out; }
        }
        if Media.has: Image {
            width: parent.width;
            height: parent.height;
            source: Media.tile-b;
            image-fit: fill;
            opacity: root.art && Media.art-b ? 1 : 0;
            animate opacity { duration: root.fade; easing: ease-in-out; }
        }
        // hover: the plain tile lightens its own background; over the cover a faint veil does it
        if Media.has: Rectangle {
            border-radius: root.radius;
            background: root.art && root.hover ? #ffffff12 : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }

        if Media.has && root.big: VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            padding-top: 10px;
            padding-bottom: 8px;
            alignment: end;
            // no cover (yet): the note glyph in the room the cover would fill
            if !root.art: Rectangle {
                vertical-stretch: 1;
                Icon {
                    x: (parent.width - self.width) / 2;
                    y: (parent.height - self.height) / 2;
                    width: 30px;
                    height: 30px;
                    d: root.note;
                    tint: Theme.faint;
                }
            }
            Text {
                text: Media.title;
                property <float> k: Media.xf ? 1 : 0;
                animate k { duration: Media.xdur; easing: ease-in-out; }
                opacity: Math.abs(2 * self.k - 1);
                color: root.ink;
                font-size: 13px;
                font-weight: 600;
                wrap: word-wrap;
                overflow: elide;
                // two lines at most (17.3 px a line); max-height alone let the layout give it a third
                height: min(self.preferred-height, 35px);
            }
            if Media.artist != "": Text {
                text: Media.artist;
                property <float> k: Media.xf ? 1 : 0;
                animate k { duration: Media.xdur; easing: ease-in-out; }
                opacity: Math.abs(2 * self.k - 1);
                color: root.ink2;
                font-size: 11.5px;
                overflow: elide;
            }
            Rectangle { height: 6px; }
            HorizontalLayout {
                alignment: center;
                spacing: 8px;
                VerticalLayout {
                    alignment: center;
                    RoundButton {
                        label: Lang.en ? "Previous" : "Önceki";
                        on-art: root.art;
                        size: 30px;
                        d: "M6 5v14"; weight: 2.2;
                        solid: "M19 5l-10 7 10 7z";
                        clicked => { Media.prev(); }
                    }
                }
                RoundButton {
                    label: Lang.en ? "Play / pause" : "Oynat / duraklat";
                    primary: true;
                    on-art: root.art;
                    size: 34px;
                    icon: 15px;
                    d: Media.playing ? "M8.5 5v14M15.5 5v14" : "";
                    weight: 3;
                    solid: Media.playing ? "" : "M8 5v14l11-7z";
                    clicked => { Media.toggle(); }
                }
                VerticalLayout {
                    alignment: center;
                    RoundButton {
                        label: Lang.en ? "Next" : "Sonraki";
                        on-art: root.art;
                        size: 30px;
                        d: "M18 5v14"; weight: 2.2;
                        solid: "M5 5l10 7-10 7z";
                        clicked => { Media.next(); }
                    }
                }
            }
        }
        // Wide: the title alone takes both lines when one line would cut it.
        probe := Text {
            visible: false;
            text: Media.title;
            font-size: 12.5px;
            font-weight: 600;
        }
        property <bool> long: probe.preferred-width > root.width - 10px - 8px - 8px - 30px;
        if Media.has && !root.big: HorizontalLayout {
            padding-left: 10px;
            padding-right: 8px;
            spacing: 8px;
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 1;
                Text {
                    text: Media.title;
                    property <float> k: Media.xf ? 1 : 0;
                    animate k { duration: Media.xdur; easing: ease-in-out; }
                    opacity: Math.abs(2 * self.k - 1);
                    color: root.ink;
                    font-size: 12.5px;
                    font-weight: 600;
                    wrap: root.long ? word-wrap : no-wrap;
                    overflow: elide;
                    height: min(self.preferred-height, root.long ? 34px : 17px);
                }
                if !root.long && Media.artist != "": Text {
                    text: Media.artist;
                    property <float> k: Media.xf ? 1 : 0;
                    animate k { duration: Media.xdur; easing: ease-in-out; }
                    opacity: Math.abs(2 * self.k - 1);
                    color: root.ink2;
                    font-size: 11.5px;
                    overflow: elide;
                }
            }
            VerticalLayout {
                alignment: center;
                RoundButton {
                    label: Lang.en ? "Play / pause" : "Oynat / duraklat";
                    primary: true;
                    on-art: root.art;
                    size: 30px;
                    d: Media.playing ? "M8.5 5v14M15.5 5v14" : "";
                    weight: 3;
                    solid: Media.playing ? "" : "M8 5v14l11-7z";
                    clicked => { Media.toggle(); }
                }
            }
        }
        if !Media.has: Rectangle {
            if root.big: VerticalLayout {
                alignment: center;
                spacing: 6px;
                HorizontalLayout {
                    alignment: center;
                    Icon {
                        width: 26px; height: 26px; tint: Theme.dim;
                        d: root.note;
                    }
                }
                Text {
                    text: Lang.en ? "Nothing is playing" : "Çalan bir şey yok";
                    color: Theme.dim;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                }
            }
            if !root.big: HorizontalLayout {
                alignment: center;
                spacing: 6px;
                VerticalLayout {
                    alignment: center;
                    Icon {
                        width: 20px; height: 20px; tint: Theme.dim;
                        d: root.note;
                    }
                }
                Text {
                    text: Lang.en ? "Nothing is playing" : "Çalan bir şey yok";
                    color: Theme.dim;
                    font-size: 12.5px;
                    vertical-alignment: center;
                }
            }
        }
    }

    // .eq: three accent bars pulsing (scaleY .3 -> 1, .9s ease-in-out, staggered by a third).
    // Instantiated only while the mini pill is visible and playing, so the per-frame
    // animation-tick() never runs otherwise.
    component EqBars inherits Rectangle {
        in property <bool> animated;
        width: 3 * 2.5px + 2 * 2px;
        for i in 3: Rectangle {
            property <float> ph: root.animated
                ? Math.mod(Ticker.now / 900ms + i / 3, 1) : 0;
            property <float> sc: root.animated
                ? 0.3 + 0.7 * (0.5 - 0.5 * Math.cos(ph * 360deg)) : 0.35;
            x: i * 4.5px;
            width: 2.5px;
            height: 13px * self.sc;
            y: (parent.height - self.height) / 2;
            border-radius: 1.25px;
            background: Media.bars;
            animate background { duration: Theme.d-follow; }
        }
    }

    export struct TileData {
        id: string,
        name: string,
        title: string,
        // 0 = s-small, 1 = s-wide, 2 = s-big
        design: int,
        page: int,
        col: int,
        row: int,
        w: int,
        h: int,
        // edit mode: the tile no longer fits at the size being tried out
        dim: bool,
    }

    // Keyboard ring, like `button:focus-visible { outline: 2px solid accent; outline-offset: 2px }`.
    component FocusRing inherits Rectangle {
        in property <length> radius;
        in property <length> w;
        in property <length> h;
        x: -4px;
        y: -4px;
        width: self.w + 8px;
        height: self.h + 8px;
        border-radius: self.radius + 4px;
        border-width: 2px;
        border-color: Theme.accent;
    }

    // A list that scrolls. A thin mark shows the place in it while it moves, and a row that an edge
    // cuts off goes softer the less of it is left (`soft`, asked for by the row itself: the
    // software renderer has no gradient masks, and a gradient painted over the rows would show as
    // a band on the glass).
    component Scroller inherits Flickable {
        // The mark stays: for a list whose first look does not tell that there is more below.
        in property <bool> marked: false;
        public pure function soft(y: length, h: length) -> float {
            return 1 - 0.8 * Math.clamp(Math.max(-(y + root.content-y), y + h + root.content-y - root.height)
                / Math.max(1px, Math.min(h, 48px)), 0, 1);
        }
        @children
        mark := Rectangle {
            property <length> over: root.content-height - root.height;
            property <length> at: -root.content-y;
            property <bool> lit: false;
            changed at => {
                self.lit = true;
                out.restart();
            }
            out := Timer {
                interval: 900ms;
                running: mark.lit;
                triggered => { mark.lit = false; }
            }
            visible: self.over > 1px;
            x: root.width - self.width;
            y: self.at + (root.height - self.height) * Math.clamp(self.at / Math.max(1px, self.over), 0, 1);
            width: 3px;
            height: Math.max(24px, root.height * (root.height / Math.max(1px, root.content-height)));
            border-radius: 1.5px;
            background: Theme.dim;
            opacity: self.lit ? 1 : root.marked ? 0.6 : 0;
            animate opacity { duration: self.lit ? Theme.d-in : Theme.d-follow; }
        }
    }

    // ---------- tool pages (Aşama 4): calculator, text tools, colours, timer, QR ----------

    // app.js ic() paths used by the tool pages.
    global Ic {
        out property <string> timer: "M5 22h14M5 2h14M17 22v-4.17a2 2 0 0 0-.59-1.42L12 12l-4.41 4.41A2 2 0 0 0 7 17.83V22M7 2v4.17a2 2 0 0 0 .59 1.42L12 12l4.41-4.41A2 2 0 0 0 17 6.17V2";
        out property <string> plus: "M12 5v14M5 12h14";
        out property <string> minus: "M5 12h14";
        out property <string> play: "M8 5v14l11-7z";
        out property <string> pause: "M8.5 5v14M15.5 5v14";
        out property <string> undo: "M4 4v6h6M4.5 10a8 8 0 1 1 1.8 7";
        out property <string> flag: "M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1zM4 22v-7";
        out property <string> bksp: "M8 5h12v14H8l-6-7zM12 9l5 6M17 9l-5 6";
        out property <string> enter: "M20 5v7a3 3 0 0 1-3 3H5M9 11l-4 4 4 4";
        out property <string> pick: "M2 22l1-1h3l9-9M3 21v-3l9-9M15 6l3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4z";
        out property <string> qr: "M4 3h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM17 3h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM4 16h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1zM21 16h-3a2 2 0 0 0-2 2v3M21 21v.01M12 7v3a2 2 0 0 1-2 2H7M3 12h.01M12 3h.01M12 16v.01M16 12h1M21 12v.01M12 21v-1";
        out property <string> x: "M6 6l12 12M18 6L6 18";
        out property <string> clip: "M9 2h6a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1zM16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2";
        out property <string> video: "M4 7h9a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2zM15 11l6-3v8l-6-3z";
        out property <string> copy: "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2";
        out property <string> down: "M12 4v12M6 11l6 6 6-6M5 20h14";
        out property <string> folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z";
        out property <string> loc: "M12 21s-6.5-5.6-6.5-11a6.5 6.5 0 0 1 13 0c0 5.4-6.5 11-6.5 11zM14.3 10a2.3 2.3 0 1 1-4.6 0a2.3 2.3 0 1 1 4.6 0";
        out property <string> refresh: "M3 12a9 9 0 0 1 15-6.7L21 8M21 3v5h-5M21 12a9 9 0 0 1-15 6.7L3 16M3 21v-5h5";
    }

    // A text field has the keyboard: the panel stays open when the cursor leaves (app.js typing()).
    export global Keyb {
        callback typing(bool);
        // A key's text is something to write, not Shift or an arrow.
        pure callback writes(string) -> bool;
    }

    export struct CalcRow { e: string, r: string }
    // The input after a key press / history pick: its text and caret (byte offset).
    export struct CalcEdit { text: string, caret: int }

    export global Calc {
        in property <string> result: "0";
        in property <bool> ok;
        in property <bool> rad;
        in property <[CalcRow]> hist;
        callback edited(string);
        // Enter or "=": the input afterwards ("" once a result is stored, unchanged otherwise).
        callback commit(string) -> string;
        // A keypad key: what it inserts, the text, caret and selection anchor (byte offsets).
        callback key(string, string, int, int) -> CalcEdit;
        callback pick(int) -> CalcEdit;
        callback set-rad(bool);
    }

    export global TextTool {
        in property <string> text;
        // The field takes `text` whenever this changes.
        in property <int> load;
        in property <string> count;
        in property <bool> has;
        in property <bool> undo;
        callback edited(string);
        callback run(int);
        callback paste();
        callback back();
        callback copy();
    }

    export struct Swatch { hex: string, c: color }
    export global Colors {
        in property <[Swatch]> list;
        callback pick();
        callback copy(int);
    }

    export struct LapRow { n: string, d: string, t: string }
    // The countdown and the stopwatch: the tile, the bubble beside the island and the page read from here.
    // The bubble beside the resting island (crate::side); empty = not shown.
    export global Rest {
        in property <bool> on;
        in property <string> date;
        in property <image> icon;
        in property <string> temp;
        in property <string> cond;
        in property <string> words;
        // 1 the date, 2 the weather, 0 the words
        callback tap(int);
    }

    export global Tmr {
        in property <string> time;
        in property <float> frac: 1;
        in property <bool> running;
        in property <bool> done;
        // The bubble beside the island: 0 the countdown, 1 it is paused, 2 it ran out, 3 the
        // stopwatch, 4 it is stopped; its digits, and what is left of the countdown.
        in property <bool> on;
        in property <int> kind;
        in property <string> left;
        in property <float> frac-left: 1;
        // The card under it, and the small text in there.
        in property <bool> card;
        in property <string> note;
        callback tap();
        callback extend(int);
        // Time since the countdown ran out; the Ticker runs while `shaking` (2 s).
        in property <bool> shaking;
        in property <duration> shake;
        in property <string> big;
        in property <string> sub;
        in property <int> preset;
        in property <string> label;
        in property <bool> sound;
        in property <bool> notify;
        in property <bool> repeat;
        in property <bool> sw-page;
        in property <string> sw-time: "00:00,00";
        in property <bool> sw-running;
        in property <[LapRow]> laps;
        callback tile(int);
        callback toggle();
        callback reset();
        callback adjust(int);
        callback preset-set(int);
        callback typed(string);
        callback label-edited(string) -> string;
        callback opt(int);
        callback mode(bool);
        callback sw-toggle();
        callback sw-lap();
        callback sw-reset();
    }

    export global Qr {
        in property <image> img;
        // 0 nothing typed, 1 a code, 2 too long for a code
        in property <int> state;
        // height / width of the code (a label adds a strip below)
        in property <float> aspect: 1;
        in property <bool> clear;
        // 0 a link, 1 Wi-Fi, 2 a contact, 3 a text, and what was typed for them
        // (qr::FIELDS of them); a field takes its text again whenever `load` changes
        in property <int> kind;
        in property <[string]> fields;
        in property <int> load;
        in property <string> label;
        in property <string> style;
        in property <string> corners;
        in property <string> color;
        in property <string> bg;
        callback choose(int);
        callback field-edited(int, string);
        callback label-edited(string) -> string;
        callback set(string, string);
        callback paste();
        callback copy();
        callback save-png();
        callback save-svg();
        callback open-dir();
    }

    // ---------- network pages (Aşama 5a): weather card + page, currency ----------

    export struct WxDay { name: string, icon: image, rain: string, lo: string, hi: string, said: string }
    // A label of the chart: `x` and `y` are the curve's point as parts of the drawing.
    export struct WxHour { i: int, temp: string, time: string, x: float, y: float, midnight: bool }
    export struct WxPlace { name: string, sub: string }

    // The weather card and page (paintWxCard / vWeather), filled from Rust.
    export global Wx {
        // 0 loading, 1 error message, 2 a forecast
        in property <int> state;
        in property <string> msg;
        in property <image> icon;
        in property <string> temp;
        in property <string> cond;
        in property <string> place;
        in property <string> hilo;
        in property <string> feels;
        in property <string> hum;
        in property <string> wind;
        // set only when "now" is a forecast of hours ago (no connection)
        in property <string> old;
        in property <[WxDay]> days;
        // The chart (weather.rs draws curve and bars as one image): the chosen day, how many hours
        // it has, and the chosen hours, -1 for none.
        in property <int> day;
        in property <int> count;
        in property <image> chart;
        in property <[WxHour]> hours;
        in-out property <int> from: -1;
        in-out property <int> to: -1;
        in property <string> sum-title;
        in property <image> sum-icon;
        in property <string> sum-temp;
        in property <string> sum-rain;
        in property <bool> sum-wet;
        in property <string> sum-wind;
        in property <string> sum-said;
        callback pick-day(int);
        callback ranged();
        public function choose(a: int, b: int) {
            root.from = a;
            root.to = b;
            root.ranged();
        }
        // The search field is open in the header.
        in-out property <bool> searching;
        public function stop-search() {
            root.searching = false;
            root.query("");
        }
        // City search results: 0 hidden, 1 the list, 2 "Bulunamadı", 3 "Arama yapılamadı"
        in property <int> res;
        in property <[WxPlace]> places;
        callback query(string);
        callback pick(int);
        callback auto();
    }

    // way: 1 up, -1 down, 0 neither
    export struct FxDay { code: string, name: string, value: string, change: string, way: int, q: string }

    // The currency converter (vFx).
    export global Fx {
        // FX.q: what was typed, kept for the session; the field takes it whenever `load` changes
        in property <string> q;
        in property <int> load;
        // "100 Amerikan doları", the result, "1 USD = ₺51,85"; empty without a result
        in property <string> asked;
        in property <string> out;
        in property <string> rate;
        // instead of a result: why there is none
        in property <string> note;
        // the header's caption
        in property <string> src;
        in property <[FxDay]> days;
        callback edited(string);
        callback say(string);
        callback enter();
        callback copy();
        callback turn();
    }

    export global Digits {
        // the character at a place of a text (Slint cannot index one)
        pure callback at(string, int) -> string;
    }

    // A number that counts while it is on screen. Segoe's "1" is narrower than its other digits and
    // Slint cannot ask for the even ones (no font-feature), so every digit gets a cell as wide as a
    // "0" and nothing next to a changing digit moves.
    component Num inherits Rectangle {
        in property <string> text;
        in property <brush> ink: Theme.txt;
        in property <length> font-size: 13px;
        in property <int> font-weight: 600;
        // 0 left, 0.5 centred, 1 right
        in property <float> align: 0;
        accessible-role: AccessibleRole.text;
        accessible-label: root.text;
        preferred-width: row.preferred-width;
        preferred-height: zero.preferred-height;
        zero := Text {
            visible: false;
            accessible-role: none;
            text: "0";
            font-size: root.font-size;
            font-weight: root.font-weight;
        }
        property <length> step: Math.round(zero.preferred-width / 1phx) * 1phx;
        row := HorizontalLayout {
            x: (parent.width - self.width) * root.align;
            width: self.preferred-width;
            for i in root.text.character-count: Rectangle {
                property <string> c: Digits.at(root.text, i);
                width: self.c.is-float() ? root.step : t.preferred-width;
                t := Text {
                    x: (parent.width - self.width) / 2;
                    width: self.preferred-width;
                    height: parent.height;
                    accessible-role: none;
                    text: parent.c;
                    color: root.ink;
                    font-size: root.font-size;
                    font-weight: root.font-weight;
                    vertical-alignment: center;
                }
            }
        }
    }

    // .lb: small upper-case caption.
    component Lb inherits Text {
        color: Theme.dim;
        font-size: 11px;
        font-weight: 600;
        letter-spacing: 0.44px;
    }

    // A bare one-line text input with a placeholder. TextInput does not scroll by itself, so it
    // is moved sideways to keep the caret in view (what std-widgets' LineEdit does).
    component Input inherits Rectangle {
        in property <string> placeholder;
        in-out property <string> text <=> inp.text;
        in property <length> font-size: 13px;
        in property <int> font-weight: 400;
        in property <TextHorizontalAlignment> align: left;
        in property <color> ink: Theme.txt;
        out property <bool> focused: inp.has-focus;
        out property <int> cursor: inp.cursor-position-byte-offset;
        out property <int> anchor: inp.anchor-position-byte-offset;
        callback edited(string);
        callback accepted();
        callback key(KeyEvent) -> EventResult;
        public function focus-in() { inp.focus(); }
        public function blur() { inp.clear-focus(); }
        public function select-all() { inp.select-all(); }
        public function caret(p: int) { inp.set-selection-offsets(p, p); }
        clip: true;
        if inp.text == "" && inp.preedit-text == "": Text {
            width: parent.width;
            height: parent.height;
            text: root.placeholder;
            color: Theme.dim;
            font-size: root.font-size;
            horizontal-alignment: root.align;
            vertical-alignment: center;
            overflow: elide;
        }
        inp := TextInput {
            property <length> scroll: 0;
            x: Math.min(0px, Math.max(self.scroll, root.width - self.width));
            width: Math.max(root.width, self.preferred-width + 2px);
            height: root.height;
            color: root.ink;
            font-size: root.font-size;
            font-weight: root.font-weight;
            horizontal-alignment: root.align;
            vertical-alignment: center;
            selection-background-color: Theme.accent.with-alpha(0.4);
            selection-foreground-color: Theme.txt;
            cursor-position-changed(p) => {
                if p.x + self.scroll < 0 {
                    self.scroll = -p.x;
                } else if p.x + self.scroll > root.width - 2px {
                    self.scroll = root.width - 2px - p.x;
                }
            }
            changed has-focus => { Keyb.typing(self.has-focus); }
            edited => { root.edited(self.text); }
            accepted => { root.accepted(); }
            key-pressed(e) => { root.key(e) }
        }
    }

    // Light that spreads from where a card was pressed. Goes right above the card's background and
    // under its content, so nothing written on the card is ever washed out.
    component Bloom inherits Rectangle {
        in property <bool> pressed;
        in property <length> px;
        in property <length> py;
        property <length> cx;
        property <length> cy;
        property <bool> go;
        property <float> seen;
        property <float> k: root.go ? 1 : 0;
        animate k { duration: root.go ? 420ms / Theme.speed : 0ms; easing: Ease.out; }
        changed pressed => {
            if self.pressed && !Theme.reduce-motion {
                root.cx = root.px;
                root.cy = root.py;
                root.go = false;
                // read at 0 before it is sent off, or the change would not animate
                root.seen = root.k;
                root.go = true;
            }
        }
        clip: true;
        visible: self.opacity > 0;
        opacity: root.pressed && !Theme.reduce-motion ? 1 : 0;
        animate opacity { duration: root.pressed ? 0ms : 280ms / Theme.speed; easing: ease-out; }
        Rectangle {
            property <length> r: Math.max(root.width, root.height) * (0.25 + 0.95 * root.k);
            x: root.cx - self.r;
            y: root.cy - self.r;
            width: 2 * self.r;
            height: 2 * self.r;
            background: @radial-gradient(circle, Theme.txt.with-alpha(0.14) 0%, Theme.txt.with-alpha(0.08) 45%, transparent 71%);
        }
    }

    // The highlight under the cursor in a list: it glides to the neighbour the cursor moves to and
    // fades in place otherwise. One per list, before the rows, which report their own hover.
    component Glide inherits Rectangle {
        property <int> at: -1;
        property <bool> slide;
        property <length> gx;
        property <length> gy;
        property <length> gw;
        property <length> gh;
        public function hover(i: int, on: bool, ix: length, iy: length, iw: length, ih: length) {
            if on {
                root.slide = self.opacity > 0.1;
                root.gx = ix;
                root.gy = iy;
                root.gw = iw;
                root.gh = ih;
                root.at = i;
            } else if root.at == i {
                root.at = -1;
            }
        }
        x: root.gx;
        y: root.gy;
        width: root.gw;
        height: root.gh;
        animate x, y, width, height { duration: root.slide ? Theme.d-touch : 0ms; easing: Ease.touch; }
        background: Theme.tile-h;
        opacity: root.at >= 0 ? 1 : 0;
        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
    }

    // .field: the input in a sunken box with an accent ring while focused.
    component Field inherits Rectangle {
        in property <string> placeholder;
        in-out property <string> text <=> i.text;
        in property <length> radius: Theme.r-field;
        out property <bool> focused: i.focused;
        callback edited(string);
        callback accepted();
        callback key(KeyEvent) -> EventResult;
        public function focus-in() { i.focus-in(); }
        public function blur() { i.blur(); }
        height: 34px;
        border-radius: root.radius;
        background: Theme.well;
        border-width: i.focused ? 1.5px : Theme.hair;
        border-color: i.focused ? Theme.accent : Theme.panel-line;
        animate border-color { duration: Theme.d-touch; easing: Ease.touch; }
        TouchArea {
            mouse-cursor: MouseCursor.text;
            clicked => { i.focus-in(); }
        }
        i := Input {
            x: 12px;
            width: parent.width - 24px;
            height: parent.height;
            placeholder: root.placeholder;
            edited(t) => { root.edited(t); }
            accepted => { root.accepted(); }
            key(e) => { root.key(e) }
        }
    }

    // .btn / .btn.pri: pill button with an optional icon; scale .94 while pressed.
    component Btn inherits Rectangle {
        in property <string> text;
        in property <string> icon;
        in property <length> icon-size: 15px;
        in property <bool> primary;
        in property <bool> enabled: true;
        in property <length> radius: Theme.r-field;
        in property <int> weight: 600;
        // Electron's `title`; empty = no tip.
        in property <string> tooltip;
        callback clicked();
        height: 34px;
        preferred-width: lay.preferred-width;
        accessible-role: button;
        accessible-label: root.text;
        opacity: root.enabled ? 1 : 0.4;
        property <float> s: touch.pressed ? 0.94 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: root.radius;
            background: root.primary
                ? (touch.has-hover && root.enabled ? Theme.accent.brighter(0.08) : Theme.accent)
                : (touch.has-hover && root.enabled ? Theme.key-h : Theme.tile-a);
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        lay := HorizontalLayout {
            alignment: center;
            padding-left: 16px;
            padding-right: 16px;
            spacing: 7px;
            if root.icon != "": VerticalLayout {
                alignment: center;
                Icon {
                    width: root.icon-size;
                    height: root.icon-size;
                    d: root.icon;
                    tint: root.primary ? Theme.on-accent : Theme.txt;
                }
            }
            Text {
                text: root.text;
                color: root.primary ? Theme.on-accent : Theme.txt;
                font-weight: root.weight;
                vertical-alignment: center;
            }
        }
        if keys.has-focus: FocusRing { radius: root.radius; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if root.enabled && (e.text == Key.Return || e.text == " ") {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            enabled: root.enabled;
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
        if root.tooltip != "": Tipper { width: root.width; height: root.height; text: root.tooltip; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
    }

    // .qchips / .tpre button: a choice; the chosen one is tinted with the accent.
    component Chip inherits Rectangle {
        in property <string> text;
        in property <bool> on;
        in property <length> font-size: 12px;
        callback clicked();
        height: 28px;
        accessible-role: button;
        accessible-label: root.text;
        property <float> s: touch.pressed ? 0.94 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.height / 2;
            background: root.on ? Theme.accent.with-alpha(0.22) : touch.has-hover ? Theme.tile-h : Theme.tile;
            border-width: root.on ? 1.5px : 0px;
            border-color: Theme.accent.with-alpha(0.7);
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Text {
            text: root.text;
            color: root.on ? Theme.ink : touch.has-hover ? Theme.txt : Theme.sub;
            font-size: root.font-size;
            font-weight: root.on ? 600 : 400;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
        if keys.has-focus: FocusRing { radius: root.height / 2; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .sw: on/off switch.
    component Switch inherits Rectangle {
        in property <bool> on;
        in property <string> label;
        callback toggled();
        // Keyboard focus arrived: a scrolling parent brings the row into view.
        callback focus-in();
        width: 40px;
        height: 22px;
        border-radius: 11px;
        accessible-role: checkbox;
        accessible-checkable: true;
        accessible-checked: root.on;
        accessible-label: root.label;
        background: root.on ? Theme.accent : Theme.faint;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        // The knob stretches towards the middle while pressed.
        Rectangle {
            width: touch.pressed ? 19px : 16px;
            animate width { duration: Theme.d-touch; easing: Ease.touch; }
            x: root.on ? 37px - self.width : 3px;
            animate x { duration: Theme.d-follow; easing: Ease.follow; }
            y: 3px;
            height: 16px;
            border-radius: 8px;
            background: root.on ? Theme.on-accent : Theme.dark ? Theme.txt : #ffffff;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        if keys.has-focus: FocusRing { radius: 11px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            changed has-focus => { if self.has-focus { root.focus-in(); } }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.toggled();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.toggled(); }
        }
    }

    // .sline: a setting row, its name and a switch.
    component SwitchLine inherits HorizontalLayout {
        in property <string> text;
        in property <bool> on;
        callback toggled();
        // Row top (window coordinates) and height when its switch takes keyboard focus.
        callback focus-in(length, length);
        min-height: 34px;
        // The label already ends far left of the switch; a smaller gap lets the longest settings
        // label ("Windows'un rahatsız etme modunu izle") fit unclipped.
        spacing: 6px;
        // app.js vSettings: some rows explain themselves in a `title` on hover.
        in property <string> tip;
        Rectangle {
            horizontal-stretch: 1;
            Text {
                width: parent.width;
                height: parent.height;
                text: root.text;
                color: Theme.txt;
                vertical-alignment: center;
                overflow: elide;
            }
            if root.tip != "": Tipper { width: parent.width; height: parent.height; text: root.tip; on: lh.has-hover; above: true; }
            lh := TouchArea { enabled: root.tip != ""; }
        }
        VerticalLayout {
            alignment: center;
            Switch {
                on: root.on;
                label: root.text;
                toggled => { root.toggled(); }
                focus-in => { root.focus-in(root.absolute-position.y, root.height); }
            }
        }
    }

    // .seg: two or three options in a sunken pill.
    component Seg inherits Rectangle {
        in property <[string]> items;
        in property <int> sel;
        // Room around each label (both sides together); the settings rows use less.
        in property <length> pad: 22px;
        callback chosen(int);
        callback focus-in();
        height: 28px;
        border-radius: 12px;
        background: Theme.well;
        preferred-width: lay.preferred-width;
        max-width: lay.preferred-width;
        // The mark glides from the old choice (a) to the new one (b). Cells only know their place
        // once they are laid out, so they report it when the choice changes; until the first change
        // the chosen cell draws the mark itself.
        property <bool> moved;
        property <bool> placed;
        property <length> ax;
        property <length> aw;
        property <length> bx;
        property <length> bw;
        property <bool> go;
        property <float> seen;
        property <float> k: root.go ? 1 : 0;
        animate k { duration: root.go ? Theme.d-follow : 0ms; easing: Ease.follow; }
        // Both run after a change, in either order.
        function leave(x: length, w: length) {
            if !root.placed {
                root.ax = x;
                root.aw = w;
                root.placed = true;
            }
        }
        function arrive(x: length, w: length) {
            if root.moved {
                // from wherever it is, also halfway
                root.ax = mark.x;
                root.aw = mark.width;
                root.placed = true;
            }
            root.bx = x;
            root.bw = w;
            root.go = false;
            // read at 0 before it is sent off, or the change would not animate
            root.seen = root.k;
            root.go = true;
            root.moved = true;
        }
        mark := Rectangle {
            visible: root.moved;
            // the curve goes a little past its end: not out of the pill
            x: Math.clamp(root.placed ? root.ax + (root.bx - root.ax) * root.k : root.bx, 2px, root.width - 2px - self.width);
            y: 2px;
            width: root.placed ? root.aw + (root.bw - root.aw) * root.k : root.bw;
            height: 24px;
            border-radius: 10px;
            background: Theme.tile-a;
        }
        lay := HorizontalLayout {
            padding: 2px;
            for it[i] in root.items: cell := Rectangle {
                property <bool> on: i == root.sel;
                changed on => {
                    if self.on { root.arrive(self.x, self.width); } else { root.leave(self.x, self.width); }
                }
                height: 24px;
                // as wide as its bold text, so a new choice does not push the others aside
                bold := Text {
                    visible: false;
                    accessible-role: none;
                    text: it;
                    font-size: 12px;
                    font-weight: 600;
                }
                preferred-width: bold.preferred-width + root.pad;
                border-radius: 10px;
                background: self.on && !root.moved ? Theme.tile-a : transparent;
                accessible-role: button;
                accessible-label: it;
                t := Text {
                    text: it;
                    color: cell.on || ta.has-hover ? Theme.txt : Theme.sub;
                    font-size: 12px;
                    font-weight: cell.on ? 600 : 400;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
                if k.has-focus: FocusRing { radius: 10px; w: parent.width; h: parent.height; }
                k := FocusScope {
                    focus-on-click: false;
                    changed has-focus => { if self.has-focus { root.focus-in(); } }
                    key-pressed(e) => {
                        if e.text == Key.Return || e.text == " " {
                            root.chosen(i);
                            return accept;
                        }
                        reject
                    }
                }
                ta := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { root.chosen(i); }
                }
            }
        }
    }

    // The players Windows knows, by their icons; the mark glides to the one shown.
    component PlayerSwitch inherits Rectangle {
        // The bar has room for four.
        property <int> n: Math.min(Media.apps.length, 4);
        width: 4px + root.n * 28px;
        height: 28px;
        border-radius: 12px;
        background: Theme.well;
        Rectangle {
            visible: Media.app < root.n;
            x: 2px + Media.app * 28px;
            animate x { duration: Theme.d-follow; easing: Ease.follow; }
            y: 2px;
            width: 28px;
            height: 24px;
            border-radius: 10px;
            background: Theme.tile-a;
        }
        for a[i] in Media.apps: Rectangle {
            visible: i < root.n;
            x: 2px + i * 28px;
            y: 2px;
            width: 28px;
            height: 24px;
            accessible-role: button;
            accessible-label: a.name + (i == Media.app ? (Lang.en ? ", shown" : ", gösterilen") : "");
            accessible-action-default => { Media.choose(i); }
            Rectangle {
                x: 6px;
                y: 4px;
                width: 16px;
                height: 16px;
                opacity: i == Media.app || pt.has-hover || pk.has-focus ? 1 : 0.55;
                animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                if a.has-icon: Image { width: 16px; height: 16px; source: a.icon; }
                if !a.has-icon: Text {
                    text: a.letter;
                    color: Theme.txt;
                    font-size: 12px;
                    font-weight: 600;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
            }
            if pk.has-focus: FocusRing { radius: 10px; w: parent.width; h: parent.height; }
            pk := FocusScope {
                focus-on-click: false;
                enabled: i < root.n;
                key-pressed(e) => {
                    if e.text == Key.Return || e.text == " " {
                        Media.choose(i);
                        return accept;
                    }
                    reject
                }
            }
            Tipper { width: parent.width; height: parent.height; text: a.name; on: pt.has-hover; pressed: pt.pressed; }
            pt := TouchArea {
                mouse-cursor: MouseCursor.pointer;
                clicked => { Media.choose(i); }
            }
        }
    }

    // SVG ring: faint track plus a rounded progress arc from 12 o'clock clockwise (the
    // stroke-dashoffset rings of the timer). Sizes in viewbox units, like the SVG.
    component Ring inherits Rectangle {
        in property <float> frac;
        in property <float> size;
        in property <float> radius;
        in property <float> stroke;
        in property <color> tint: Theme.accent;
        property <float> c: root.size / 2;
        property <float> k: root.width / 1px / root.size;
        property <string> circle: "M " + (root.c - root.radius) + " " + root.c
            + " A " + root.radius + " " + root.radius + " 0 1 0 " + (root.c + root.radius) + " " + root.c
            + " A " + root.radius + " " + root.radius + " 0 1 0 " + (root.c - root.radius) + " " + root.c;
        Path {
            width: root.width;
            height: root.height;
            viewbox-x: 0;
            viewbox-y: 0;
            viewbox-width: root.size;
            viewbox-height: root.size;
            commands: root.circle;
            fill: transparent;
            stroke: Theme.faint;
            stroke-width: root.stroke * root.k * 1px;
        }
        if root.frac > 0.001: Path {
            property <angle> a: root.frac * 360deg;
            width: root.width;
            height: root.height;
            viewbox-x: 0;
            viewbox-y: 0;
            viewbox-width: root.size;
            viewbox-height: root.size;
            commands: root.frac >= 0.999 ? root.circle
                : "M " + root.c + " " + (root.c - root.radius)
                    + " A " + root.radius + " " + root.radius + " 0 " + (root.frac > 0.5 ? "1" : "0") + " 1 "
                    + (root.c + root.radius * Math.sin(self.a)) + " " + (root.c - root.radius * Math.cos(self.a));
            fill: transparent;
            stroke: root.tint;
            stroke-width: root.stroke * root.k * 1px;
            stroke-line-cap: round;
        }
    }

    // .tctl button (timer tile): 26 x 24, sub colour; the play button in the accent.
    component TinyBtn inherits Rectangle {
        in property <string> d;
        in property <string> solid;
        in property <float> weight: 1.75;
        in property <length> glyph: 15px;
        in property <bool> accent;
        in property <string> label;
        callback clicked();
        width: 26px;
        height: 24px;
        accessible-role: button;
        accessible-label: root.label;
        property <float> s: touch.pressed ? 0.82 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: 8px;
            background: touch.has-hover ? Theme.tile-h : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: root.glyph * root.s;
            height: root.glyph * root.s;
            d: root.d;
            solid: root.solid;
            weight: root.weight;
            tint: root.accent ? Theme.ink : touch.has-hover ? Theme.txt : Theme.sub;
        }
        if keys.has-focus: FocusRing { radius: 8px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.label; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // Electron .icon: 28px, radius 8, sub colour; tile-h + txt on hover; scale(.86) when pressed.
    // `on` tints it like `.dndb.on` (a colour and a faint pill of it).
    component IconButton inherits Rectangle {
        in property <string> commands;
        in property <string> tooltip;
        in property <length> glyph: 16px;
        in property <bool> on: false;
        in property <color> on-color: Theme.txt;
        out property <bool> hovered: touch.has-hover || keys.has-focus;
        callback clicked();

        width: 28px;
        height: 28px;
        accessible-role: button;
        accessible-label: root.tooltip;
        property <float> s: touch.pressed ? 0.86 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }

        Rectangle {
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: Theme.r-ctl;
            background: root.on ? root.on-color.with-alpha(0.16)
                : touch.has-hover ? Theme.tile-h : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Path {
            width: root.glyph;
            height: root.glyph;
            viewbox-width: 24;
            viewbox-height: 24;
            commands: root.commands;
            fill: transparent;
            stroke: root.on ? root.on-color : touch.has-hover ? Theme.txt : Theme.sub;
            stroke-width: 1.75px * root.glyph / 16px;
            stroke-line-cap: round;
            animate stroke { duration: Theme.d-touch; easing: Ease.touch; }
        }
        if keys.has-focus: FocusRing { radius: Theme.r-ctl; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.tooltip; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .round(.big): accent circle with play / pause.
    component RoundBtn inherits Rectangle {
        in property <bool> playing;
        in property <length> size: 52px;
        in property <length> glyph: 22px;
        in property <string> label;
        callback clicked();
        width: root.size;
        height: root.size;
        accessible-role: button;
        accessible-label: root.label;
        property <float> s: touch.pressed ? 0.88 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.width / 2;
            background: touch.has-hover ? Theme.accent.brighter(0.08) : Theme.accent;
        }
        Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: root.glyph * root.s;
            height: root.glyph * root.s;
            d: root.playing ? Ic.pause : "";
            weight: 3;
            solid: root.playing ? "" : Ic.play;
            tint: Theme.on-accent;
        }
        if keys.has-focus: FocusRing { radius: root.size / 2; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.label; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // `.done .ring { animation: shake .45s 3 }` (±5° turns) as a sideways wobble: the ring's
    // arc is empty when done, so the turn showed only in the digits, which a sideways move
    // reads the same as.
    global Shake {
        out property <float> q: Math.mod(Tmr.shake / 1ms, 450) / 450;
        out property <length> ring: Tmr.done && Tmr.shaking && Tmr.shake < 1350ms
            ? 4px * (self.q < 0.25 ? -self.q * 4 : self.q < 0.75 ? -1 + (self.q - 0.25) * 4 : 1 - (self.q - 0.75) * 4)
            : 0px;
    }

    // Electron tTimer: ring + controls (big tile), or time + bar + controls (wide tile). The small
    // one is the ring alone, the size of the monitor's gauge.
    component TimerTileContent inherits Rectangle {
        in property <int> design;
        property <bool> big: root.design == 2;
        property <float> f: Tmr.frac;
        animate f { duration: 300ms; easing: linear; }
        if root.big: VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            padding-top: 6px;
            padding-bottom: 6px;
            HorizontalLayout {
                spacing: 7px;
                height: 18px;
                VerticalLayout {
                    alignment: center;
                    Icon { width: 16px; height: 16px; d: Ic.timer; tint: Theme.sub; }
                }
                Text {
                    text: Lang.en ? "Timer" : "Zamanlayıcı";
                    color: Theme.txt;
                    font-weight: 600;
                    vertical-alignment: center;
                    horizontal-stretch: 1;
                }
            }
            // Compact layout: a 52 px ring (Electron 62) keeps a 2x2 tile at 106 px.
            HorizontalLayout {
                alignment: center;
                Rectangle {
                    width: 52px;
                    height: 52px;
                    Ring { x: Shake.ring; width: parent.width; height: parent.height; frac: root.f; size: 52; radius: 24; stroke: 2.6; }
                    Num {
                        x: Shake.ring;
                        width: parent.width;
                        height: parent.height;
                        text: Tmr.time;
                        // "1:02:03" is wider than the ring's inside: smaller digits with hours
                        font-size: Tmr.time.character-count > 5 ? 11px : 15px;
                        align: 0.5;
                    }
                }
            }
            Rectangle { vertical-stretch: 1; }
            HorizontalLayout {
                alignment: center;
                spacing: 14px;
                TinyBtn { label: Lang.en ? "−5 min" : "−5 dk"; d: Ic.minus; clicked => { Tmr.tile(-1); } }
                TinyBtn {
                    label: Lang.en ? "Start / pause" : "Başlat / duraklat";
                    accent: true;
                    glyph: 16px;
                    d: Tmr.running ? Ic.pause : "";
                    weight: Tmr.running ? 3 : 1.75;
                    solid: Tmr.running ? "" : Ic.play;
                    clicked => { Tmr.tile(0); }
                }
                TinyBtn { label: Lang.en ? "+5 min" : "+5 dk"; d: Ic.plus; clicked => { Tmr.tile(1); } }
            }
        }
        if root.design == 0: Rectangle {
            x: (parent.width - self.width) / 2 + Shake.ring;
            y: (parent.height - self.height) / 2;
            width: 46px;
            height: 46px;
            Ring { width: parent.width; height: parent.height; frac: root.f; size: 46; radius: 21; stroke: 2.6; }
            Num {
                width: parent.width;
                height: parent.height;
                text: Tmr.time;
                // "1:02:03" is wider than the ring's inside
                font-size: Tmr.time.character-count > 5 ? 9px : 12px;
                align: 0.5;
            }
        }
        // Wide (two 66 px cells): the time, its bar and the three buttons; the timer icon is
        // left out so the time keeps its size.
        if root.design == 1: HorizontalLayout {
            padding-left: 9px;
            padding-right: 3px;
            spacing: 4px;
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 1;
                spacing: 7px;
                HorizontalLayout {
                    // with hours the digits shrink so the three buttons stay inside the tile
                    Num {
                        text: Tmr.time;
                        font-size: Tmr.time.character-count > 5 ? 14px : 18px;
                        horizontal-stretch: 1;
                    }
                }
                Rectangle {
                    height: 3px;
                    border-radius: 2px;
                    background: Theme.faint;
                    clip: true;
                    Rectangle {
                        x: 0;
                        width: parent.width * root.f;
                        background: Theme.accent;
                    }
                }
            }
            HorizontalLayout {
                spacing: 0px;
                VerticalLayout { alignment: center; TinyBtn { label: Lang.en ? "−5 min" : "−5 dk"; d: Ic.minus; glyph: 14px; clicked => { Tmr.tile(-1); } } }
                VerticalLayout {
                    alignment: center;
                    TinyBtn {
                        label: Lang.en ? "Start / pause" : "Başlat / duraklat";
                        accent: true;
                        glyph: 16px;
                        d: Tmr.running ? Ic.pause : "";
                        weight: Tmr.running ? 3 : 1.75;
                        solid: Tmr.running ? "" : Ic.play;
                        clicked => { Tmr.tile(0); }
                    }
                }
                VerticalLayout { alignment: center; TinyBtn { label: Lang.en ? "+5 min" : "+5 dk"; d: Ic.plus; glyph: 14px; clicked => { Tmr.tile(1); } } }
            }
        }
    }

    // Electron .tile: tile background, tile-h on hover, scale(.965) while pressed (.08s in, spring
    // back over .4s). Scaling is done by shrinking the box around its centre, which every renderer
    // handles; the label does not scale with it, which at 3.5 % is not visible.
    // .wxc: the weather card left of the pages (paintWxCard). `one-row`: only one row of tiles, so
    // icon, degrees and place sit side by side (.wxc.row).
    component WeatherCard inherits Rectangle {
        in property <bool> one-row;
        // .wxload
        if Wx.state != 2 && !root.one-row: VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            alignment: center;
            spacing: 6px;
            HorizontalLayout {
                alignment: center;
                Image { width: 30px; height: 30px; source: Wx.icon; }
            }
            Text {
                text: Wx.state == 1 ? Wx.msg : (Lang.en ? "Loading the weather…" : "Hava durumu yükleniyor…");
                color: Theme.dim;
                font-size: 12px;
                horizontal-alignment: center;
                wrap: word-wrap;
            }
        }
        if Wx.state != 2 && root.one-row: HorizontalLayout {
            padding-left: 10px;
            padding-right: 10px;
            spacing: 6px;
            VerticalLayout {
                alignment: center;
                Image { width: 30px; height: 30px; source: Wx.icon; }
            }
            Text {
                text: Wx.state == 1 ? Wx.msg : (Lang.en ? "Loading the weather…" : "Hava durumu yükleniyor…");
                color: Theme.dim;
                font-size: 12px;
                vertical-alignment: center;
                overflow: elide;
                horizontal-stretch: 1;
            }
        }
        if Wx.state == 2 && !root.one-row: VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            padding-top: 10px;
            padding-bottom: 10px;
            alignment: center;
            // .wxi: 48px, pulled 4px up; centred like the rest of the card (user's choice)
            Rectangle {
                height: 46px;
                Image { x: (parent.width - self.width) / 2; y: -4px; width: 48px; height: 48px; source: Wx.icon; }
            }
            Text {
                height: 33px;
                text: Wx.temp;
                color: Theme.txt;
                font-size: 30px;
                font-weight: 600;
                letter-spacing: -0.5px;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
            Text {
                text: Wx.cond;
                color: Theme.sub;
                font-size: 12px;
                horizontal-alignment: center;
                overflow: elide;
            }
            // .wxl: pin + place, margin-top 6px
            HorizontalLayout {
                padding-top: 6px;
                spacing: 4px;
                alignment: center;
                VerticalLayout {
                    alignment: center;
                    Icon { width: 11px; height: 11px; d: Ic.loc; tint: Theme.ink; }
                }
                Text {
                    text: Wx.place;
                    color: Theme.txt;
                    font-size: 12px;
                    font-weight: 600;
                    overflow: elide;
                    // pin (11) + gap (4) + card padding (20): a long place still elides
                    max-width: root.width - 35px;
                }
            }
            Text {
                text: Wx.hilo;
                color: Theme.dim;
                font-size: 11.5px;
                horizontal-alignment: center;
            }
        }
        if Wx.state == 2 && root.one-row: HorizontalLayout {
            padding-left: 8px;
            padding-right: 8px;
            spacing: 6px;
            VerticalLayout {
                alignment: center;
                Image { width: 28px; height: 28px; source: Wx.icon; }
            }
            Text {
                text: Wx.temp;
                color: Theme.txt;
                font-size: 20px;
                font-weight: 600;
                vertical-alignment: center;
            }
            HorizontalLayout {
                spacing: 4px;
                horizontal-stretch: 1;
                VerticalLayout {
                    alignment: center;
                    Icon { width: 11px; height: 11px; d: Ic.loc; tint: Theme.ink; }
                }
                Text {
                    text: Wx.place;
                    color: Theme.txt;
                    font-size: 12px;
                    font-weight: 600;
                    vertical-alignment: center;
                    overflow: elide;
                    horizontal-stretch: 1;
                }
            }
        }
    }

    // ---------- Aşama 6: notes, clipboard history, quick launch, tile edit mode ----------

    global Ic6 {
        out property <string> note: "M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7M18.4 2.6a1.4 1.4 0 0 1 3 3l-9 9a2 2 0 0 1-.85.5l-2.87.84a.5.5 0 0 1-.62-.62l.84-2.87a2 2 0 0 1 .5-.85z";
        out property <string> expand: "M14 4h6v6M10 20H4v-6M20 4l-7 7M4 20l7-7";
        out property <string> image: "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM11 9a2 2 0 1 1-4 0a2 2 0 1 1 4 0M21 15l-3.09-3.09a2 2 0 0 0-2.82 0L6 21";
        out property <string> pin: "M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z";
        // `pin` turned by -30 degrees about the centre (style.css `#shell.pinned #pinBtn svg`):
        // the software renderer cannot rotate a path, so the turn is baked into the points.
        out property <string> pin-tilt: "M14.5 16.33L17 20.66M8.78 12.43A2 2 0 0 1 8.72 14.53L7.62 16.2A2 2 0 0 0 7.56 18.31L7.94 18.96A1 1 0 0 0 9.3 19.33L19.7 13.33A1 1 0 0 0 20.06 11.96L19.68 11.31A2 2 0 0 0 17.83 10.31L15.83 10.42A2 2 0 0 1 13.98 9.43L12.1 6.17A1 1 0 0 1 12.46 4.8A2 2 0 0 0 10.46 1.34L3.54 5.34A2 2 0 0 0 5.54 8.8A1 1 0 0 1 6.9 9.17z";
        out property <string> trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13";
        out property <string> search: "M17.5 11a6.5 6.5 0 1 1-13 0a6.5 6.5 0 1 1 13 0M20 20l-4.5-4.5";
        out property <string> pencil: "M4 20l1-4L16 5l3 3L8 19z";
        out property <string> rocket: "M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09zM12 15l-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2zM9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5";
        out property <string> globe: "M21 12a9 9 0 1 1-18 0a9 9 0 1 1 18 0M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18";
    }

    // ---- notes (app.js vNotes): the list with a search on the left, the open note beside it ----
    // A list entry: the note's first line ("Adsız" if blank), what follows or how far its ticks
    // are, the day it was last written in.
    export struct NoteItem { title: string, sub: string, day: string, pinned: bool, blank: bool }
    // A field of the open note: one line to tick off, or any number of plain ones. `gen` changes
    // whenever Rust wrote the text, so a field that is used again takes it.
    export struct NoteBlock { todo: bool, done: bool, text: string, gen: int }
    export global Notes {
        in property <[NoteItem]> items;
        // The open note's place in `items`; -1 when a search hides it.
        in property <int> sel: -1;
        // There are notes at all; one is open.
        in property <bool> any;
        in property <bool> has;
        in property <bool> pinned;
        in-out property <string> query;
        in property <string> title;
        // The title takes `title` whenever this changes.
        in property <int> load;
        in property <[NoteBlock]> blocks;
        // Set by Rust to put the caret in a field (-1 the title) at a byte offset; the field
        // clears it once done (Rust cannot focus an element itself).
        in-out property <bool> caret;
        in property <int> caret-row;
        in property <int> caret-at;
        // Where the caret was last, for the tick button.
        in-out property <int> at-row: -1;
        in-out property <int> at-pos;
        // A field of the note has the keyboard.
        in-out property <bool> typing;
        // The tile's line: the first note's first non-blank line.
        in property <string> tile-line;
        // "Notu sil" armed: a second press within 3 s deletes a note that has text.
        in property <bool> arm;
        callback search(string);
        callback select(int);
        callback add();
        callback remove();
        callback pin();
        callback copy();
        callback title-typed(string);
        callback title-enter(int);
        callback typed(int, string, int);
        callback enter(int, int);
        callback back(int);
        callback step(int, int);
        callback tick(int);
        callback toggle();
        callback tail();
    }

    // What a page says while there is nothing on it: what it is for, and the way to begin.
    component Welcome inherits Rectangle {
        in property <string> icon;
        in property <string> title;
        in property <string> text;
        VerticalLayout {
            alignment: center;
            spacing: 4px;
            HorizontalLayout {
                alignment: center;
                Rectangle {
                    width: 48px;
                    height: 48px;
                    border-radius: 24px;
                    background: Theme.accent.with-alpha(0.16);
                    Icon { width: 20px; height: 20px; d: root.icon; tint: Theme.ink; }
                }
            }
            Rectangle { height: 4px; }
            Text { text: root.title; color: Theme.txt; font-size: 14px; font-weight: 600; horizontal-alignment: center; }
            HorizontalLayout {
                alignment: center;
                Text {
                    width: Math.min(380px, root.width - 32px);
                    text: root.text;
                    color: Theme.sub;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                    wrap: word-wrap;
                }
            }
            HorizontalLayout {
                alignment: center;
                padding-top: 8px;
                spacing: 8px;
                @children
            }
        }
    }

    component NoteRow inherits Rectangle {
        in property <NoteItem> it;
        in property <bool> on;
        out property <bool> hovered: ct.has-hover;
        callback activate();
        callback focused();
        height: 44px;
        border-radius: Theme.r-row;
        accessible-role: button;
        accessible-label: root.it.title;
        accessible-description: root.it.sub;
        accessible-action-default => { root.activate(); }
        Bloom { width: parent.width; height: parent.height; border-radius: Theme.r-row; pressed: ct.pressed; px: ct.pressed-x; py: ct.pressed-y; }
        HorizontalLayout {
            x: 10px;
            y: 4px;
            width: parent.width - 20px;
            height: 19px;
            spacing: 5px;
            Text {
                horizontal-stretch: 1;
                text: root.it.title;
                color: root.it.blank ? Theme.dim : Theme.txt;
                font-size: 13px;
                font-weight: 600;
                vertical-alignment: center;
                overflow: elide;
            }
            if root.it.pinned: VerticalLayout {
                alignment: center;
                Icon { width: 11px; height: 11px; d: Ic6.pin; tint: Theme.ink; }
            }
            Text { text: root.it.day; color: Theme.dim; font-size: 11.5px; vertical-alignment: center; }
        }
        Text {
            x: 10px;
            y: 22px;
            width: parent.width - 20px;
            height: 17px;
            text: root.it.sub;
            color: Theme.sub;
            font-size: 12px;
            vertical-alignment: center;
            overflow: elide;
        }
        if ck.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        ck := FocusScope {
            focus-on-click: false;
            changed has-focus => { if self.has-focus { root.focused(); } }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.activate();
                    return accept;
                }
                reject
            }
        }
        ct := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.activate(); }
        }
    }

    component NoteLine inherits Rectangle {
        in property <NoteBlock> b;
        in property <int> i;
        in property <bool> last;
        // the caret's line went to this height of the block
        callback caret-at(length);
        property <length> cy;
        property <int> gen: root.b.gen;
        changed gen => { ti.text = root.b.text; }
        height: Math.max(root.b.todo ? 25px : 21px, ti.preferred-height + (root.b.todo ? 6px : 2px));
        if root.b.todo: Rectangle {
            x: 1px;
            y: 4px;
            width: 16px;
            height: 16px;
            border-radius: 5px;
            background: root.b.done ? Theme.accent : tk.has-hover ? Theme.tile-h : transparent;
            border-width: root.b.done ? 0px : 1.5px;
            border-color: Theme.dim;
            accessible-role: checkbox;
            accessible-checkable: true;
            accessible-checked: root.b.done;
            accessible-label: root.b.text;
            accessible-action-default => { Notes.tick(root.i); }
            if root.b.done: Icon { width: 11px; height: 11px; d: Ic7.check; weight: 2.6; tint: Theme.on-accent; }
            if kk.has-focus: FocusRing { radius: 5px; w: 16px; h: 16px; }
            kk := FocusScope {
                focus-on-click: false;
                key-pressed(e) => {
                    if e.text == Key.Return || e.text == " " {
                        Notes.tick(root.i);
                        return accept;
                    }
                    reject
                }
            }
            tk := TouchArea {
                x: -4px;
                y: -4px;
                width: 24px;
                height: 24px;
                mouse-cursor: MouseCursor.pointer;
                clicked => { Notes.tick(root.i); }
            }
        }
        Timer {
            interval: 16ms;
            running: Notes.caret && Notes.caret-row == root.i;
            triggered => {
                Notes.caret = false;
                ti.focus();
                ti.set-selection-offsets(Notes.caret-at, Notes.caret-at);
            }
        }
        if Notes.blocks.length == 1 && !root.b.todo && ti.text == "" && ti.preedit-text == "": Text {
            x: 0;
            y: 1px;
            text: Lang.en ? "Write something…" : "Bir şeyler yaz…";
            color: Theme.dim;
            font-size: 13.5px;
        }
        ti := TextInput {
            x: root.b.todo ? 26px : 0px;
            y: root.b.todo ? 3px : 1px;
            width: parent.width - self.x;
            height: self.preferred-height;
            single-line: false;
            wrap: word-wrap;
            color: root.b.done ? Theme.dim : Theme.txt;
            font-size: 13.5px;
            accessible-label: root.b.todo ? (Lang.en ? "Item" : "Madde") : (Lang.en ? "Note" : "Not");
            selection-background-color: Theme.accent.with-alpha(0.4);
            selection-foreground-color: Theme.txt;
            init => { self.text = root.b.text; }
            changed has-focus => {
                Notes.typing = self.has-focus;
                Keyb.typing(self.has-focus);
                if self.has-focus {
                    Notes.at-row = root.i;
                    Notes.at-pos = self.cursor-position-byte-offset;
                }
            }
            edited => { Notes.typed(root.i, self.text, self.cursor-position-byte-offset); }
            cursor-position-changed(p) => {
                root.cy = p.y;
                if self.has-focus {
                    Notes.at-row = root.i;
                    Notes.at-pos = self.cursor-position-byte-offset;
                    root.caret-at(p.y);
                }
            }
            key-pressed(e) => {
                if e.text == Key.Return && root.b.todo && !e.modifiers.shift {
                    Notes.enter(root.i, self.cursor-position-byte-offset);
                    return accept;
                }
                if e.text == Key.Backspace && self.cursor-position-byte-offset == 0 && self.anchor-position-byte-offset == 0 {
                    Notes.back(root.i);
                    return accept;
                }
                if e.text == Key.UpArrow && !e.modifiers.shift && root.cy < 4px {
                    Notes.step(root.i, -1);
                    return accept;
                }
                if e.text == Key.DownArrow && !e.modifiers.shift && !root.last && root.cy + 24px > self.preferred-height {
                    Notes.step(root.i, 1);
                    return accept;
                }
                reject
            }
        }
        // A done line is struck through; one that wraps is only dimmed.
        if root.b.done && ti.preferred-height < 26px: Rectangle {
            x: 26px;
            y: 3px + ti.preferred-height / 2;
            width: Math.min(ti.preferred-width, ti.width);
            height: 1phx;
            background: Theme.dim;
        }
    }

    component NotesPage inherits Rectangle {
        property <length> side: 212px;
        if !Notes.any: Rectangle {
            border-radius: Theme.r-card;
            background: Theme.tile;
            Welcome {
                icon: Ic6.note;
                title: Lang.en ? "Your notes live here" : "Notların burada durur";
                text: Lang.en ? "Write anything down, or make a list and tick it off. Ctrl+Alt+M opens a new note from anywhere."
                    : "Aklına geleni yaz ya da işaretlenebilir bir liste yap. Ctrl+Alt+M her yerden yeni not açar.";
                Btn { primary: true; icon: Ic.plus; icon-size: 14px; text: Lang.en ? "New note" : "Yeni not"; clicked => { Notes.add(); } }
            }
        }
        // the list
        if Notes.any: Rectangle {
            x: 0;
            width: root.side;
            height: parent.height;
            border-radius: Theme.r-card;
            background: Theme.tile;
            Rectangle {
                x: 6px;
                y: 6px;
                width: parent.width - 12px;
                height: 32px;
                border-radius: Theme.r-ctl;
                background: Theme.well;
                border-width: q.focused ? 1.5px : Theme.hair;
                border-color: q.focused ? Theme.accent : Theme.panel-line;
                TouchArea { mouse-cursor: MouseCursor.text; clicked => { q.focus-in(); } }
                Icon { x: 10px; width: 14px; height: 14px; d: Ic6.search; tint: Theme.dim; }
                q := Input {
                    x: 32px;
                    width: parent.width - 42px;
                    height: parent.height;
                    placeholder: Lang.en ? "Search notes" : "Notlarda ara";
                    init => { self.text = Notes.query; }
                    edited(t) => { Notes.search(t); }
                    accepted => { if Notes.items.length > 0 { Notes.select(0); } }
                }
            }
            nl := Scroller {
                x: 6px;
                y: 44px;
                width: parent.width - 12px;
                height: parent.height - 50px;
                content-height: Notes.items.length * 46px - 2px;
                function reveal(i: int) {
                    if i < 0 { return; }
                    if i * 46px + self.content-y < 0 {
                        self.content-y = -i * 46px;
                    } else if i * 46px + 44px + self.content-y > self.height {
                        self.content-y = self.height - i * 46px - 44px;
                    }
                }
                property <int> sel: Notes.sel;
                changed sel => { self.reveal(self.sel); }
                Rectangle {
                    width: parent.width;
                    height: nl.content-height;
                    // what is open: slides to the note that is chosen
                    Rectangle {
                        visible: Notes.sel >= 0;
                        y: Math.max(0, Notes.sel) * 46px;
                        height: 44px;
                        border-radius: Theme.r-row;
                        background: Theme.tile-a;
                        opacity: nl.soft(self.y, self.height);
                        animate y { duration: Theme.d-follow; easing: Ease.follow; }
                    }
                    gl := Glide { border-radius: Theme.r-row; }
                    for n[i] in Notes.items: row := NoteRow {
                        y: i * 46px;
                        width: parent.width;
                        opacity: nl.soft(self.y, self.height);
                        it: n;
                        on: i == Notes.sel;
                        property <bool> hov: self.hovered && !self.on;
                        changed hov => { gl.hover(i, self.hov, 0px, i * 46px, nl.width, 44px); }
                        activate => { Notes.select(i); }
                        focused => { nl.reveal(i); }
                    }
                }
            }
            if Notes.items.length == 0: Text {
                y: 56px;
                width: parent.width;
                text: Lang.en ? "No matches" : "Eşleşen not yok";
                color: Theme.sub;
                font-size: 12.5px;
                horizontal-alignment: center;
            }
        }
        // the open note
        if Notes.any && Notes.has: Rectangle {
            x: root.side + 8px;
            width: parent.width - self.x;
            height: parent.height;
            border-radius: Theme.r-card;
            background: Theme.tile;
            fl := Scroller {
                x: 16px;
                y: 12px;
                width: parent.width - 26px;
                height: parent.height - 12px - 40px;
                content-height: Math.max(self.height, body.preferred-height);
                function show(y: length) {
                    if y + self.content-y < 0 {
                        self.content-y = -y;
                    } else if y + 24px + self.content-y > self.height {
                        self.content-y = Math.min(0px, self.height - y - 24px);
                    }
                }
                // the space under the last line goes on writing there
                TouchArea {
                    y: body.preferred-height;
                    height: Math.max(0px, fl.content-height - self.y);
                    mouse-cursor: MouseCursor.text;
                    clicked => { Notes.tail(); }
                }
                body := VerticalLayout {
                    width: fl.width - 8px;
                    alignment: start;
                    head := Rectangle {
                        height: Math.max(24px, ht.preferred-height) + 6px;
                        property <int> load: Notes.load;
                        changed load => {
                            ht.text = Notes.title;
                            fl.content-y = 0;
                        }
                        Timer {
                            interval: 16ms;
                            running: Notes.caret && Notes.caret-row < 0;
                            triggered => {
                                Notes.caret = false;
                                ht.focus();
                                ht.set-selection-offsets(Notes.caret-at, Notes.caret-at);
                            }
                        }
                        if ht.text == "" && ht.preedit-text == "": Text {
                            x: 0;
                            y: 0;
                            text: Lang.en ? "Title" : "Başlık";
                            color: Theme.dim;
                            font-size: 17px;
                            font-weight: 600;
                        }
                        ht := TextInput {
                            property <length> cy;
                            y: 0;
                            width: parent.width;
                            height: self.preferred-height;
                            single-line: false;
                            wrap: word-wrap;
                            color: Theme.txt;
                            font-size: 17px;
                            font-weight: 600;
                            accessible-label: Lang.en ? "Title" : "Başlık";
                            selection-background-color: Theme.accent.with-alpha(0.4);
                            selection-foreground-color: Theme.txt;
                            init => { self.text = Notes.title; }
                            changed has-focus => {
                                Notes.typing = self.has-focus;
                                Keyb.typing(self.has-focus);
                                if self.has-focus { Notes.at-row = -1; }
                            }
                            edited => { Notes.title-typed(self.text); }
                            cursor-position-changed(p) => {
                                self.cy = p.y;
                                if self.has-focus { fl.show(p.y); }
                            }
                            key-pressed(e) => {
                                if e.text == Key.Return {
                                    Notes.title-enter(self.cursor-position-byte-offset);
                                    return accept;
                                }
                                if e.text == Key.DownArrow && !e.modifiers.shift && self.cy + 28px > self.preferred-height {
                                    Notes.step(-1, 1);
                                    return accept;
                                }
                                reject
                            }
                        }
                    }
                    for b[i] in Notes.blocks: line := NoteLine {
                        b: b;
                        i: i;
                        last: i == Notes.blocks.length - 1;
                        caret-at(y) => { fl.show(line.y + y); }
                    }
                }
            }
            HorizontalLayout {
                x: 10px;
                y: parent.height - 36px;
                width: parent.width - 20px;
                height: 28px;
                spacing: 4px;
                IconButton {
                    commands: "M9 6h12M9 12h12M9 18h12M3.500 6h.01M3.500 12h.01M3.500 18h.01";
                    tooltip: Lang.en ? "To-do line" : "Yapılacak satırı";
                    clicked => { Notes.toggle(); }
                }
                IconButton {
                    commands: Ic6.pin;
                    glyph: 15px;
                    tooltip: Notes.pinned ? (Lang.en ? "Unpin" : "Sabitlemeyi kaldır") : (Lang.en ? "Pin to the top" : "Üste sabitle");
                    on: Notes.pinned;
                    on-color: Theme.ink;
                    clicked => { Notes.pin(); }
                }
                IconButton {
                    commands: Ic.copy;
                    glyph: 15px;
                    tooltip: Lang.en ? "Copy note" : "Notu kopyala";
                    clicked => { Notes.copy(); }
                }
                Rectangle { horizontal-stretch: 1; }
                IconButton {
                    commands: Ic6.trash;
                    tooltip: Notes.arm ? (Lang.en ? "Press again to delete" : "Silmek için tekrar bas") : (Lang.en ? "Delete note" : "Notu sil");
                    on: Notes.arm;
                    on-color: Theme.err;
                    clicked => { Notes.remove(); }
                }
            }
        }
    }

    // tNotes: the first line of the first note.
    component NotesTileContent inherits Rectangle {
        VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            padding-top: 8px;
            alignment: start;
            spacing: 3px;
            HorizontalLayout {
                spacing: 7px;
                VerticalLayout {
                    alignment: center;
                    Icon { width: 16px; height: 16px; d: Ic6.note; tint: Theme.sub; }
                }
                Text { text: Lang.en ? "Notes" : "Notlar"; color: Theme.txt; font-weight: 600; vertical-alignment: center; }
            }
            Text {
                text: Notes.tile-line != "" ? Notes.tile-line : (Lang.en ? "Write something" : "Bir şeyler yaz");
                color: Notes.tile-line != "" ? Theme.sub : Theme.dim;
                font-size: 12.5px;
                overflow: elide;
            }
        }
    }

    // ---- clipboard history (app.js tClip / vClip) ----
    export struct ClipLine { text: string, image: bool, pinned: bool }
    // kind: 1 text, 2 link, 3 picture, 4 colour, 5 code (clips::Kind)
    export struct ClipRow { id: string, kind: int, title: string, sub: string, time: string, pinned: bool, color: color, thumb: image, has-thumb: bool }
    export global Clips {
        // The tile's lines (newest first, at most three).
        in property <[ClipLine]> lines;
        in property <[ClipRow]> rows;
        in property <bool> any;
        // Changes whenever `rows` were made anew.
        in property <int> drawn;
        in property <int> sel: -1;
        // 0 all, a kind, 6 pinned
        in property <int> only;
        in-out property <string> query;
        // The large view beside the list (settings.clipPreview), and what it shows.
        in property <bool> preview;
        in property <int> kind;
        in property <string> text;
        in property <string> meta;
        in property <color> color;
        in property <image> picture;
        in property <bool> pinned;
        callback search(string);
        callback filter(int);
        callback choose(string);
        callback step(int);
        callback copy(string);
        callback open(string);
        callback pin(string);
        callback remove(string);
        callback clear();
        callback toggle-preview();
        public pure function chosen() -> string { return self.sel >= 0 ? self.rows[self.sel].id : ""; }
    }

    component ClipTileContent inherits Rectangle {
        in property <bool> big;
        // Compact layout: fits a 50 px wide tile (header + one line) and a 106 px big one.
        VerticalLayout {
            padding-left: 10px;
            padding-right: 10px;
            padding-top: 8px;
            padding-bottom: 4px;
            spacing: 6px;
            alignment: start;
            HorizontalLayout {
                spacing: 7px;
                VerticalLayout {
                    alignment: center;
                    Icon { width: 16px; height: 16px; d: Ic.clip; tint: Theme.sub; }
                }
                Text { text: Lang.en ? "Clipboard" : "Pano"; color: Theme.txt; font-weight: 600; vertical-alignment: center; horizontal-stretch: 1; }
                VerticalLayout {
                    alignment: center;
                    Icon { width: 12px; height: 12px; d: Ic6.expand; tint: Theme.sub; }
                }
            }
            if Clips.lines.length > 0: VerticalLayout {
                spacing: 6px;
                for l[i] in Clips.lines: HorizontalLayout {
                    visible: root.big || i == 0;
                    height: root.big || i == 0 ? 16px : 0px;
                    spacing: 6px;
                    if l.pinned && !l.image: VerticalLayout {
                        alignment: center;
                        Rectangle { width: 6px; height: 6px; border-radius: 3px; background: Theme.accent; }
                    }
                    if l.image: VerticalLayout {
                        alignment: center;
                        Icon { width: 13px; height: 13px; d: Ic6.image; tint: Theme.sub; }
                    }
                    Text {
                        text: l.text;
                        color: Theme.sub;
                        font-size: 12.5px;
                        vertical-alignment: center;
                        overflow: elide;
                        horizontal-stretch: 1;
                    }
                }
            }
        }
        if Clips.lines.length == 0: Text {
            y: 30px;
            height: parent.height - 30px;
            width: parent.width;
            text: Lang.en ? "Copy something" : "Bir şey kopyala";
            color: Theme.dim;
            font-size: 12.5px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // The sign of a copied thing: the colour itself, the picture, or what kind it is.
    component ClipSign inherits Rectangle {
        in property <ClipRow> r;
        width: 30px;
        height: 30px;
        border-radius: 9px;
        clip: true;
        background: root.r.kind == 4 ? root.r.color
            : root.r.kind == 2 ? Theme.accent.with-alpha(0.18)
            : root.r.kind == 5 ? Theme.ok.with-alpha(0.18) : Theme.tile-a;
        if root.r.has-thumb: Image { width: 30px; height: 30px; source: root.r.thumb; image-fit: cover; }
        if root.r.kind != 4 && !root.r.has-thumb: Icon {
            width: 15px;
            height: 15px;
            d: root.r.kind == 2 ? "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"
                : root.r.kind == 3 ? Ic6.image
                : root.r.kind == 5 ? "M8 7l-5 5 5 5M16 7l5 5-5 5" : "M5 7V5h14v2M9 19h6M12 5v14";
            tint: root.r.kind == 2 ? Theme.ink : root.r.kind == 5 ? Theme.ok : Theme.sub;
        }
    }

    // A small button on a row; the caller puts its touch area in.
    component ClipAct inherits Rectangle {
        in property <string> d;
        in property <string> label;
        in property <bool> on;
        in property <bool> lit;
        y: 8px;
        width: 28px;
        height: 28px;
        border-radius: 14px;
        background: root.on ? Theme.tile-a : transparent;
        accessible-role: button;
        accessible-label: root.label;
        Icon { width: 14px; height: 14px; d: root.d; tint: root.lit ? Theme.ink : root.on ? Theme.txt : Theme.sub; }
        @children
    }

    component ClipItem inherits Rectangle {
        in property <ClipRow> r;
        in property <bool> on;
        // no large view: a click copies
        in property <bool> wide;
        callback focused();
        // The buttons take the pointer from the row, which stays lit under them.
        out property <bool> hovered: ct.has-hover || b1.has-hover || b2.has-hover;
        height: 44px;
        border-radius: Theme.r-row;
        accessible-role: button;
        accessible-label: root.r.title;
        accessible-description: root.r.sub + " · " + root.r.time;
        accessible-action-default => { root.act(); }
        function act() {
            Clips.choose(root.r.id);
            if root.wide { Clips.copy(root.r.id); }
        }
        Bloom { width: parent.width; height: parent.height; border-radius: Theme.r-row; pressed: ct.pressed; px: ct.pressed-x; py: ct.pressed-y; }
        ClipSign { x: 8px; r: root.r; }
        Text {
            x: 48px;
            y: 4px;
            width: parent.width - self.x - 72px;
            height: 19px;
            text: root.r.title;
            color: Theme.txt;
            font-size: 13px;
            vertical-alignment: center;
            overflow: elide;
        }
        Text {
            x: 48px;
            y: 22px;
            width: parent.width - self.x - 72px;
            height: 17px;
            text: root.r.sub;
            color: Theme.sub;
            font-size: 11.5px;
            vertical-alignment: center;
            overflow: elide;
        }
        ct := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.act(); }
            double-clicked => { if !root.wide { Clips.copy(root.r.id); } }
        }
        HorizontalLayout {
            x: parent.width - self.width - 10px;
            width: 62px;
            height: parent.height;
            alignment: end;
            spacing: 5px;
            visible: !root.hovered;
            if root.r.pinned: VerticalLayout {
                alignment: center;
                Icon { width: 11px; height: 11px; d: Ic6.pin; tint: Theme.ink; }
            }
            Text { text: root.r.time; color: Theme.dim; font-size: 11.5px; vertical-alignment: center; }
        }
        // on the row: copy beside the large view, which has the rest; pin and delete without it
        ClipAct {
            x: parent.width - 62px;
            visible: root.hovered && root.wide;
            d: Ic6.pin;
            lit: root.r.pinned;
            label: root.r.pinned ? (Lang.en ? "Unpin" : "Sabitlemeyi kaldır") : (Lang.en ? "Pin" : "Sabitle");
            on: b1.has-hover;
            b1 := TouchArea { mouse-cursor: MouseCursor.pointer; clicked => { Clips.pin(root.r.id); } }
        }
        ClipAct {
            x: parent.width - 34px;
            visible: root.hovered;
            d: root.wide ? Ic6.trash : Ic.copy;
            label: root.wide ? (Lang.en ? "Delete" : "Sil") : (Lang.en ? "Copy" : "Kopyala");
            on: b2.has-hover;
            b2 := TouchArea {
                mouse-cursor: MouseCursor.pointer;
                clicked => { if root.wide { Clips.remove(root.r.id); } else { Clips.copy(root.r.id); } }
            }
        }
        if ck.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        // Keyboard: Enter / Space copies, P pins, Delete removes.
        ck := FocusScope {
            focus-on-click: false;
            changed has-focus => {
                if self.has-focus {
                    root.focused();
                    Clips.choose(root.r.id);
                }
            }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    Clips.copy(root.r.id);
                    return accept;
                }
                if e.text == "p" || e.text == "P" {
                    Clips.pin(root.r.id);
                    return accept;
                }
                if e.text == Key.Delete {
                    Clips.remove(root.r.id);
                    return accept;
                }
                reject
            }
        }
    }

    // The search of the page's header. Up and down choose, Enter copies.
    component ClipSearch inherits Field {
        // Came with its shortcut: ready to type.
        in property <bool> by-key;
        property <bool> armed: true;
        changed by-key => { root.armed = true; }
        width: 190px;
        height: 28px;
        radius: 14px;
        placeholder: Lang.en ? "Search" : "Ara";
        init => { self.text = Clips.query; }
        // The field can take the keyboard only after the page has been laid out once.
        Timer {
            interval: 60ms;
            running: root.by-key && root.armed;
            triggered => {
                root.armed = false;
                root.focus-in();
            }
        }
        edited(t) => { Clips.search(t); }
        accepted => { if Clips.sel >= 0 { Clips.copy(Clips.chosen()); } }
        key(e) => {
            if e.text == Key.DownArrow {
                Clips.step(1);
                return accept;
            }
            if e.text == Key.UpArrow {
                Clips.step(-1);
                return accept;
            }
            reject
        }
    }

    component ClipPage inherits Rectangle {
        property <length> side: Clips.preview ? 306px : root.width;
        animate side { duration: Theme.d-follow; easing: Ease.follow; }
        if !Clips.any: Rectangle {
            border-radius: Theme.r-card;
            background: Theme.tile;
            Welcome {
                icon: Ic.clip;
                title: Lang.en ? "What you copy waits here" : "Kopyaladıkların burada birikir";
                text: Lang.en ? "Texts, links, colours and pictures. Ctrl+Alt+V opens this page from anywhere."
                    : "Metin, bağlantı, renk ve görseller. Ctrl+Alt+V bu sayfayı her yerden açar.";
            }
        }
        if Clips.any: Seg {
            x: 0;
            y: 0;
            items: Lang.en ? ["All", "Text", "Links", "Pictures", "Colours", "Code", "Pinned"]
                : ["Tümü", "Metin", "Bağlantı", "Görsel", "Renk", "Kod", "Sabit"];
            sel: Clips.only;
            chosen(i) => { Clips.filter(i); }
        }
        if Clips.any: Rectangle {
            x: 0;
            y: 36px;
            width: root.side;
            height: parent.height - 36px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            list := Scroller {
                x: 6px;
                y: 6px;
                width: parent.width - 12px;
                height: parent.height - 12px;
                content-height: Clips.rows.length * 46px - 2px;
                function reveal(i: int) {
                    if i < 0 { return; }
                    if i * 46px + self.content-y < 0 {
                        self.content-y = -i * 46px;
                    } else if i * 46px + 44px + self.content-y > self.height {
                        self.content-y = self.height - i * 46px - 44px;
                    }
                }
                property <int> sel: Clips.sel;
                changed sel => { self.reveal(self.sel); }
                Rectangle {
                    width: parent.width;
                    height: list.content-height;
                    Rectangle {
                        visible: Clips.sel >= 0;
                        y: Math.max(0, Clips.sel) * 46px;
                        height: 44px;
                        border-radius: Theme.r-row;
                        background: Theme.tile-a;
                        opacity: list.soft(self.y, self.height);
                        animate y { duration: Theme.d-follow; easing: Ease.follow; }
                    }
                    gl := Glide { border-radius: Theme.r-row; }
                    for c[i] in Clips.rows: row := ClipItem {
                        y: i * 46px;
                        width: parent.width;
                        opacity: list.soft(self.y, self.height);
                        r: c;
                        on: i == Clips.sel;
                        wide: !Clips.preview;
                        property <bool> hov: self.hovered && !self.on;
                        changed hov => { gl.hover(i, self.hov, 0px, i * 46px, list.width, 44px); }
                        focused => { list.reveal(i); }
                    }
                }
            }
            if Clips.rows.length == 0: Text {
                y: 20px;
                width: parent.width;
                text: Clips.query != "" ? (Lang.en ? "No matches" : "Eşleşen öğe yok") : (Lang.en ? "Nothing of this kind" : "Bu türden bir şey yok");
                color: Theme.sub;
                font-size: 12.5px;
                horizontal-alignment: center;
            }
        }
        // the large view
        if Clips.any && Clips.preview && Clips.sel >= 0: Rectangle {
            x: root.side + 8px;
            y: 36px;
            width: parent.width - self.x;
            height: parent.height - 36px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            clip: true;
            if Clips.kind == 3: Rectangle {
                x: 10px;
                y: 10px;
                width: parent.width - 20px;
                height: parent.height - 10px - 68px;
                border-radius: 10px;
                background: Theme.well;
                clip: true;
                Image { width: parent.width; height: parent.height; source: Clips.picture; image-fit: contain; }
            }
            if Clips.kind == 4: Rectangle {
                x: 10px;
                y: 10px;
                width: parent.width - 20px;
                height: parent.height - 10px - 96px;
                border-radius: 10px;
                background: Clips.color;
            }
            if Clips.kind == 4: Text {
                x: 16px;
                y: parent.height - 90px;
                text: Clips.text;
                color: Theme.txt;
                font-size: 15px;
                font-weight: 600;
            }
            if Clips.kind != 3 && Clips.kind != 4: view := Scroller {
                x: 16px;
                y: 14px;
                width: parent.width - 26px;
                height: parent.height - 14px - 70px;
                content-height: Math.max(self.height, vt.preferred-height);
                property <string> shown: Clips.text;
                changed shown => { self.content-y = 0; }
                // an input that cannot be changed: a part of the text can be selected and copied
                vt := TextInput {
                    width: view.width - 8px;
                    height: Math.max(view.height, self.preferred-height);
                    read-only: true;
                    single-line: false;
                    wrap: word-wrap;
                    text: Clips.text;
                    color: Theme.txt;
                    font-size: 13px;
                    selection-background-color: Theme.accent.with-alpha(0.4);
                    selection-foreground-color: Theme.txt;
                }
            }
            Text {
                x: 16px;
                y: parent.height - 64px;
                width: parent.width - 32px;
                text: Clips.meta;
                color: Theme.sub;
                font-size: 12px;
                overflow: elide;
            }
            HorizontalLayout {
                x: 10px;
                y: parent.height - 40px;
                width: parent.width - 20px;
                height: 30px;
                spacing: 6px;
                Btn {
                    width: self.preferred-width;
                    height: 30px;
                    radius: 15px;
                    primary: true;
                    icon: Ic.copy;
                    icon-size: 13px;
                    text: Lang.en ? "Copy" : "Kopyala";
                    clicked => { Clips.copy(Clips.chosen()); }
                }
                if Clips.kind == 2: Btn {
                    width: self.preferred-width;
                    height: 30px;
                    radius: 15px;
                    text: Lang.en ? "Open" : "Aç";
                    clicked => { Clips.open(Clips.chosen()); }
                }
                Rectangle { horizontal-stretch: 1; }
                IconButton {
                    commands: Ic6.pin;
                    glyph: 15px;
                    tooltip: Clips.pinned ? (Lang.en ? "Unpin" : "Sabitlemeyi kaldır") : (Lang.en ? "Pin" : "Sabitle");
                    on: Clips.pinned;
                    on-color: Theme.ink;
                    clicked => { Clips.pin(Clips.chosen()); }
                }
                IconButton {
                    commands: Ic6.trash;
                    tooltip: Lang.en ? "Delete" : "Sil";
                    clicked => { Clips.remove(Clips.chosen()); }
                }
            }
        }
    }

    // ---- quick launch (app.js vLaunch) ----
    export struct LaunchItem { name: string, target: string, web: bool, glyph: string, icon: image, has-icon: bool }
    export global Launch {
        in property <[LaunchItem]> items;
        in property <bool> editing;
        // Edit mode: the tile whose name is being typed (-1: none) and what is typed so far (Rust
        // keeps it when edit mode ends or the page closes before Enter / blur).
        in-out property <int> renaming: -1;
        in-out property <string> draft;
        // Bumped to empty the input after an add.
        in property <int> cleared;
        callback run(int);
        callback remove(int);
        callback rename(int, string);
        callback add(string);
        callback browse();
        callback reset();
        callback toggle-edit();
    }

    component LaunchTile inherits Rectangle {
        in property <LaunchItem> it;
        in property <int> index;
        height: 76px;
        border-radius: Theme.r-tile;
        accessible-role: button;
        accessible-label: root.it.name;
        property <float> s: lt.pressed ? 0.94 : 1;
        animate s { duration: lt.pressed ? Theme.d-press : Theme.d-follow; easing: lt.pressed ? Ease.touch : Ease.follow; }
        property <bool> ready;
        init => { self.ready = true; }
        // seen: faded in; soft: cut off by the list's edge (Scroller)
        in property <float> soft: 1;
        property <float> seen: self.ready ? 1 : 0;
        animate seen { duration: Theme.enter; delay: Theme.wave(root.index); easing: Ease.out; }
        opacity: self.seen * self.soft;
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: Theme.r-tile;
            background: lt.has-hover ? Theme.tile-h : Theme.tile;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
            Bloom {
                width: parent.width;
                height: parent.height;
                border-radius: Theme.r-tile;
                pressed: lt.pressed;
                px: lt.pressed-x;
                py: lt.pressed-y;
            }
        }
        // the icon lifts a little on hover
        property <length> lift: lt.has-hover && !Theme.reduce-motion ? -2px : 0px;
        animate lift { duration: Theme.d-follow; easing: Ease.follow; }
        if root.it.has-icon: Image {
            x: (parent.width - 36px) / 2;
            y: 11px + root.lift;
            width: 36px;
            height: 36px;
            source: root.it.icon;
            image-fit: contain;
        }
        if !root.it.has-icon: Rectangle {
            x: (parent.width - 36px) / 2;
            y: 11px + root.lift;
            width: 36px;
            height: 36px;
            border-radius: 9px;
            background: root.it.glyph != "" ? Theme.accent.with-alpha(0.22) : Theme.tile-a;
            Icon {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                width: root.it.glyph != "" ? 20px : 18px;
                height: self.width;
                d: root.it.glyph != "" ? root.it.glyph : root.it.web ? Ic6.globe : Ic6.rocket;
                tint: root.it.glyph != "" ? Theme.ink : Theme.sub;
            }
        }
        property <bool> renaming: Launch.editing && Launch.renaming == root.index;
        // Edit mode: the name sits in a field-like well, so it reads as editable (a click on the
        // tile types a new name; the phone page's name works the same way).
        if Launch.editing && !root.renaming: Rectangle {
            x: parent.width * 0.05;
            y: 50px;
            width: parent.width * 0.9;
            height: 21px;
            border-radius: 6px;
            background: Theme.well;
            border-width: Theme.hair;
            border-color: lt.has-hover ? Theme.accent.with-alpha(0.6) : Theme.panel-line;
        }
        if !root.renaming: Text {
            x: parent.width * 0.05 + (Launch.editing ? 4px : 0px);
            y: 53px;
            width: parent.width * 0.9 - (Launch.editing ? 8px : 0px);
            text: root.it.name;
            color: Theme.txt;
            font-size: 12px;
            horizontal-alignment: center;
            overflow: elide;
        }
        Tipper {
            width: parent.width;
            height: parent.height;
            text: Launch.editing ? (Lang.en ? "Rename" : "Adını değiştir") : root.it.target;
            on: (lt.has-hover || lk.has-focus) && !root.renaming;
            pressed: lt.pressed;
        }
        lt := TouchArea {
            mouse-cursor: Launch.editing ? MouseCursor.text : MouseCursor.pointer;
            clicked => {
                if !Launch.editing {
                    Launch.run(root.index);
                } else {
                    root.start-rename();
                }
            }
        }
        if root.renaming: Rectangle {
            x: parent.width * 0.05;
            y: 50px;
            width: parent.width * 0.9;
            height: 21px;
            border-radius: 6px;
            background: Theme.well;
            border-width: 1.5px;
            border-color: Theme.accent;
            Input {
                x: 4px;
                width: parent.width - 8px;
                height: parent.height;
                font-size: 12px;
                align: center;
                placeholder: Lang.en ? "Name" : "Ad";
                init => {
                    self.text = root.it.name;
                    Launch.draft = root.it.name;
                    self.focus-in();
                    self.select-all();
                }
                edited(t) => { Launch.draft = t; }
                accepted => { root.finish-rename(true, self.text); }
                key(e) => {
                    if e.text == Key.Escape {
                        root.finish-rename(false, "");
                        return accept;
                    }
                    reject
                }
                changed focused => {
                    if !self.focused { root.finish-rename(true, self.text); }
                }
            }
        }
        // .rm: only while editing
        if Launch.editing: Rectangle {
            x: parent.width - 23px;
            y: 5px;
            width: 18px;
            height: 18px;
            border-radius: 9px;
            background: rt.has-hover ? Theme.key-h : Theme.tile-a;
            accessible-role: button;
            accessible-label: Lang.en ? "Remove " + root.it.name : root.it.name + " kaldır";
            Icon { x: 4px; y: 4px; width: 10px; height: 10px; d: Ic.x; tint: Theme.txt; }
            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Remove " + root.it.name : root.it.name + " kaldır"; on: rt.has-hover; pressed: rt.pressed; }
            rt := TouchArea {
                mouse-cursor: MouseCursor.pointer;
                clicked => { Launch.remove(root.index); }
            }
        }
        if lk.has-focus: FocusRing { radius: Theme.r-tile; w: root.width; h: root.height; }
        lk := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if (e.text == Key.Return || e.text == " ") && !Launch.editing {
                    Launch.run(root.index);
                    return accept;
                }
                if (e.text == Key.Return || e.text == " " || e.text == Key.F2) && Launch.editing {
                    root.start-rename();
                    return accept;
                }
                if e.text == Key.Delete {
                    Launch.remove(root.index);
                    return accept;
                }
                reject
            }
        }

        function start-rename() { Launch.renaming = root.index; }
        // Enter, Esc and the blur that follows them all land here: only the first one counts.
        function finish-rename(keep: bool, t: string) {
            if Launch.renaming != root.index { return; }
            Launch.renaming = -1;
            if keep { Launch.rename(root.index, t); }
        }
    }

    component LaunchPage inherits Rectangle {
        property <int> cleared: Launch.cleared;
        changed cleared => { qin.text = ""; }
        VerticalLayout {
            spacing: 0px;
            // .qgrid: six columns, 1-3 rows, scrolls past that (compact layout: 76 px tiles every
            // 84 px; the field below stays in view)
            list := Scroller {
                vertical-stretch: 1;
                min-height: 0px;
                preferred-height: Math.min(3, Math.max(1, Math.ceil(Launch.items.length / 6))) * 84px - 8px;
                max-height: self.preferred-height;
                content-height: qg.height;
                qg := Rectangle {
                    width: parent.width;
                    height: Math.max(76px, Math.ceil(Launch.items.length / 6) * 84px - 8px);
                    for it[i] in Launch.items: LaunchTile {
                        x: Math.mod(i, 6) * (self.width + 8px);
                        y: Math.floor(i / 6) * 84px;
                        width: (parent.width - 5 * 8px) / 6;
                        soft: list.soft(self.y, self.height);
                        it: it;
                        index: i;
                    }
                    if Launch.items.length == 0: Text {
                        x: 4px;
                        y: 0;
                        height: 76px;
                        text: Lang.en ? "No shortcuts. Add one below." : "Kısayol yok. Aşağıdan ekle.";
                        color: Theme.dim;
                        vertical-alignment: center;
                    }
                }
            }
            // No .qhint: the reference's says "drop files here", which this page does not take,
            // and a stand-in only repeated the field's placeholder (core::launch::page_height).
            Rectangle { vertical-stretch: 1; min-height: 12px; }
            // .qadd
            HorizontalLayout {
                vertical-stretch: 0;
                spacing: 8px;
                height: 34px;
                qin := Field {
                    horizontal-stretch: 1;
                    placeholder: Lang.en ? "Paste a path, a website or an ms-settings: link" : "Bir yol, web sitesi veya ms-settings: bağlantısı yapıştır";
                    accepted => { Launch.add(self.text); }
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Browse" : "Gözat";
                    icon: Ic.folder;
                    clicked => { Launch.browse(); }
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Add" : "Ekle";
                    icon: Ic.plus;
                    primary: true;
                    clicked => { Launch.add(qin.text); }
                }
            }
        }
    }

    // .nbell + .nbadge
    // ---- "Akıllı kopya": the offer on the closed island (crate::smart) ----
    export global Smart {
        in property <string> text;
        // "": a dot in `color` instead.
        in property <string> icon;
        in property <color> color;
        in property <string> button;
        callback act();
    }

    // ---- song search in Spotify (crate::song) ----
    export struct SongRow { name: string, by: string, len: string, cover: image, has-cover: bool }
    export global Song {
        in property <bool> linked;
        // beside the player on the media page: 1 the search, 2 what plays next
        in property <int> panel;
        out property <bool> on: panel != 0;
        in property <[SongRow]> rows;
        in property <int> sel;
        in property <bool> busy;
        // in place of the rows: nothing found, or what went wrong
        in property <string> note;
        // the queue needs a further permission of the user's
        in property <bool> again;
        callback allow();
        // the search's or the queue's button
        callback toggle(int);
        callback edited(string);
        callback step(int);
        // row, or -1 for the chosen one
        callback play(int);
        callback queue(int);
        callback close();
        // settings page
        in property <bool> linking;
        in property <string> link-note;
        in property <string> address;
        callback link(string);
        callback cancel();
        callback unlink();
        callback dev-page();
        callback copy-address();
    }

    // ---- the islands beside the shell (crate::side) ----

    // A small island of its own next to the shell: it moves along with the shell's animated edge.
    component SideBubble inherits Rectangle {
        in property <bool> on;
        in property <bool> left;
        // The edge of what it stands beside, and the window's width.
        in property <length> next;
        in property <length> room;
        in property <length> w;
        in property <length> h;
        in property <length> top;
        in property <length> dx;
        in property <bool> island-open;
        in property <duration> geo-dur;
        // Beside a notch it hangs from the screen's edge as well: 1.
        in property <float> flat;
        in property <bool> expanded;
        in property <string> name;
        // No panel drops out of it: a click leads into the island's.
        in property <bool> plain;
        // Where it was clicked.
        out property <length> at: bt.mouse-x;
        callback tap();
        // Its size or presence changed: the window may have to.
        callback fit();
        callback told(length, length, length, length, length, length, float);
        // Comes out from under its neighbour's edge, and goes back there.
        property <float> in: self.on ? 1 : 0;
        animate in { duration: self.on ? Theme.d-open : Theme.d-close; easing: self.on ? Ease.open : Ease.close; }
        property <length> off: (1 - self.in) * -20px;
        // What the next bubble has to leave free.
        out property <length> takes: Math.max(0, self.in) * (self.width + 8px);
        width: Math.round(self.wa / 1phx) * 1phx;
        property <length> wa: self.w;
        animate wa { duration: Theme.d-follow; easing: Ease.follow; }
        height: self.h;
        animate height { duration: Theme.d-follow; easing: Ease.follow; }
        x: Math.round((self.dx + (self.left ? self.next - 8px - self.width - self.off
            : Math.min(self.next + 8px + self.off, self.room - self.width))) / 1phx) * 1phx;
        y: Math.round(self.ya / 1phx) * 1phx;
        property <length> ya: self.top;
        animate ya { duration: root.geo-dur; easing: root.island-open ? Ease.open : Ease.close; }
        opacity: self.on ? 1 : 0;
        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
        visible: self.opacity > 0;
        property <length> bot-r: self.height / 2 * Theme.round;
        property <length> top-r: self.bot-r * (1 - self.flat);
        border-top-left-radius: self.top-r;
        border-top-right-radius: self.top-r;
        border-bottom-left-radius: self.bot-r;
        border-bottom-right-radius: self.bot-r;
        background: Theme.glass ? transparent : Theme.panel-2;
        clip: true;
        changed on => { root.fit(); }
        changed w => { root.fit(); }
        changed x => { self.moved(); }
        changed y => { self.moved(); }
        changed width => { self.moved(); }
        changed height => { self.moved(); }
        changed opacity => { self.moved(); }
        changed top-r => { self.moved(); }
        public function moved() {
            root.told(self.x, self.y, self.width, self.height, self.top-r, self.bot-r, self.opacity);
        }
        accessible-role: button;
        accessible-label: root.name;
        accessible-expandable: !root.plain;
        accessible-expanded: root.expanded;
        accessible-action-default => { root.tap(); }
        Rectangle {
            background: bt.pressed ? Theme.tile-a : bt.has-hover ? Theme.tile-h : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
            border-top-left-radius: parent.border-top-left-radius;
            border-top-right-radius: parent.border-top-right-radius;
            border-bottom-left-radius: parent.border-bottom-left-radius;
            border-bottom-right-radius: parent.border-bottom-right-radius;
            border-width: Theme.glass ? 0px : Theme.hair;
            border-color: Theme.rim;
        }
        @children
        if bk.has-focus: FocusRing { radius: root.bot-r; w: parent.width; h: parent.height; }
        bk := FocusScope {
            enabled: root.on;
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.tap();
                    return accept;
                }
                reject
            }
        }
        bt := TouchArea {
            enabled: root.on;
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.tap(); }
        }
    }

    // What a bubble opens: it grows out of it.
    component SidePanel inherits Rectangle {
        in property <bool> on;
        in property <bool> left;
        // The bubble: left edge, width, bottom.
        in property <length> bx;
        in property <length> bw;
        in property <length> by;
        in property <length> room;
        in property <length> w;
        in property <length> h;
        // On a screen too narrow for both it lies over the open panel: no glass to look through.
        in property <bool> covers;
        // Its height is known: the rows of a list are only laid out after they were set.
        callback fit();
        callback told(length, length, length, length, length, length, float);
        changed on => { root.fit(); }
        changed h => { root.fit(); }
        property <length> ha: self.on ? self.h : 32px;
        animate ha { duration: self.on ? Theme.d-open : Theme.d-close; easing: self.on ? Ease.open : Ease.close; }
        width: self.w;
        height: Math.round(self.ha / 1phx) * 1phx;
        x: Math.round(Math.max(14px, Math.min(self.left ? self.bx + self.bw - self.w : self.bx, self.room - 14px - self.w)) / 1phx) * 1phx;
        y: self.by + 8px;
        opacity: self.on ? 1 : 0;
        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
        visible: self.opacity > 0;
        property <length> r: Math.min(24px, self.height / 2) * Theme.round;
        border-radius: self.r;
        background: Theme.glass && !self.covers ? transparent : Theme.panel-2;
        border-width: Theme.glass ? 0px : Theme.hair;
        border-color: Theme.rim;
        clip: true;
        changed x => { self.moved(); }
        changed y => { self.moved(); }
        changed width => { self.moved(); }
        changed height => { self.moved(); }
        changed opacity => { self.moved(); }
        public function moved() {
            root.told(self.x, self.y, self.width, self.height, self.r, self.r, self.opacity);
        }
        @children
    }

    // Beside the time in the bubble: what is left as a ring, two bars, a tick, or a stopwatch.
    component TimerMark inherits Rectangle {
        width: 16px;
        height: 16px;
        property <float> f: Tmr.frac-left;
        animate f { duration: 300ms; easing: linear; }
        if Tmr.kind == 0: Ring { width: 16px; height: 16px; frac: root.f; size: 16; radius: 6.2; stroke: 2.3; }
        if Tmr.kind == 1 || Tmr.kind == 4: Icon { x: 1px; y: 1px; width: 14px; height: 14px; d: "M8.5 5v14M15.5 5v14"; weight: 3; tint: Theme.sub; }
        if Tmr.kind == 2: Icon { x: 1px; y: 1px; width: 14px; height: 14px; d: "M20 6 9 17l-5-5"; weight: 3; tint: Theme.ok; }
        if Tmr.kind == 3: Icon { width: 16px; height: 16px; d: "M12 6a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15M12 9.5v4M9.5 2.5h5"; weight: 2.2; tint: Theme.ink; }
    }

    component TimerCard inherits Rectangle {
        property <bool> bar: Tmr.kind < 2;
        property <float> f: Tmr.frac-left;
        animate f { duration: 300ms; easing: linear; }
        out property <length> need: 36px + (self.bar ? 14px : 0px) + 14px + 30px;
        accessible-role: groupbox;
        accessible-label: Tmr.kind > 2 ? (Lang.en ? "Stopwatch" : "Kronometre") : (Lang.en ? "Timer" : "Zamanlayıcı");
        HorizontalLayout {
            y: 0;
            height: 36px;
            spacing: 12px;
            Num { text: Tmr.left; font-size: 30px; }
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 1;
                if Tmr.kind <= 2 && Tmr.label != "": Text { text: Tmr.label; color: Theme.txt; font-size: 12px; horizontal-alignment: right; overflow: elide; }
                Text { text: Tmr.note; color: Theme.sub; font-size: 12px; horizontal-alignment: right; overflow: elide; }
            }
        }
        if root.bar: Rectangle {
            y: 44px;
            height: 4px;
            border-radius: 2px;
            background: Theme.faint;
            Rectangle {
                x: 0;
                width: parent.width * root.f;
                border-radius: 2px;
                background: Tmr.kind == 1 ? Theme.dim : Theme.accent;
            }
        }
        HorizontalLayout {
            y: root.need - 30px;
            height: 30px;
            spacing: 6px;
            if root.bar: Btn { height: 30px; radius: 15px; text: Lang.en ? "+1 min" : "+1 dk"; weight: 400; clicked => { Tmr.extend(1); } }
            if root.bar: Btn { height: 30px; radius: 15px; text: Lang.en ? "+5 min" : "+5 dk"; weight: 400; clicked => { Tmr.extend(5); } }
            Rectangle { horizontal-stretch: 1; }
            if Tmr.kind <= 2: Btn { height: 30px; radius: 15px; text: Tmr.kind == 2 ? (Lang.en ? "Dismiss" : "Kapat") : (Lang.en ? "End" : "Bitir"); weight: 400; clicked => { Tmr.reset(); } }
            if Tmr.kind <= 2: Btn { height: 30px; radius: 15px; primary: true; text: Tmr.kind == 0 ? (Lang.en ? "Pause" : "Duraklat") : Tmr.kind == 1 ? (Lang.en ? "Resume" : "Devam et") : (Lang.en ? "Restart" : "Tekrar başlat"); clicked => { Tmr.toggle(); } }
            if Tmr.kind > 2: Btn { height: 30px; radius: 15px; text: Lang.en ? "Reset" : "Sıfırla"; weight: 400; clicked => { Tmr.sw-reset(); } }
            if Tmr.kind > 2: Btn { height: 30px; radius: 15px; primary: true; text: Tmr.kind == 3 ? (Lang.en ? "Stop" : "Durdur") : (Lang.en ? "Resume" : "Devam et"); clicked => { Tmr.sw-toggle(); } }
        }
    }

    // ---- Claude Code's bubble beside the island (crate::claude) ----
    // `mark`: 0 works, 1 waits for the user, 2 finished, 3 failed
    export struct ClaudeRow { mark: int, name: string, info: string }
    export struct ClaudeChoice { label: string, about: string, preview: string, drawn: bool, on: bool }
    export global Claude {
        // Claude Code is used on this PC; the switch in the settings
        in property <bool> here;
        in property <bool> enabled;
        callback switch();
        // the bubble
        in property <bool> on;
        in property <int> mark;
        in property <string> label;
        // the mark of what is finished, while others still work (0: nothing is)
        in property <int> over;
        // somebody can see it
        in property <bool> awake: true;
        // its panel: the list, or a card: a permission, or a question
        in property <bool> open;
        in property <bool> asking;
        in property <bool> quiz;
        in property <[ClaudeRow]> rows;
        // a row: to its session; or away with one that is finished
        callback go(int);
        callback seen(int);
        in property <string> title;
        in property <string> name;
        in property <string> text;
        in property <bool> cut;
        callback tap();
        callback answer(bool);
        // the question card; `name` is empty while only one session is there
        in property <string> question;
        in property <string> step;
        in property <bool> first;
        in property <bool> last;
        in property <bool> multi;
        in property <[ClaudeChoice]> choices;
        // the last choice taken, or -1
        in property <int> taken: -1;
        // Some choice comes with a text to look at, or with a drawing only Claude's window shows.
        in property <bool> peek;
        in property <bool> drawn;
        in-out property <string> own;
        // counts the questions shown
        in property <int> turn;
        callback choose(int);
        callback typed();
        callback next();
        callback back();
        callback show();
        callback leave();
    }

    // A turning ring, a yellow dot, a tick, a cross: told apart by shape, not by colour alone.
    component ClaudeMark inherits Rectangle {
        in property <int> mark;
        in property <bool> live;
        width: 14px;
        height: 14px;
        if root.mark == 0: Rectangle {
            property <angle> a: root.live && !Theme.reduce-motion ? Math.mod(Ticker.now / 1.1s, 1) * 360deg : 0deg;
            Path {
                width: 14px;
                height: 14px;
                viewbox-width: 14;
                viewbox-height: 14;
                commands: "M 1 7 A 6 6 0 1 0 13 7 A 6 6 0 1 0 1 7";
                fill: transparent;
                stroke: Theme.faint;
                stroke-width: 2px;
            }
            // a quarter and a bit of the way round
            Path {
                width: 14px;
                height: 14px;
                viewbox-width: 14;
                viewbox-height: 14;
                commands: "M " + (7 + 6 * Math.cos(parent.a)) + " " + (7 + 6 * Math.sin(parent.a))
                    + " A 6 6 0 0 1 " + (7 + 6 * Math.cos(parent.a + 110deg)) + " " + (7 + 6 * Math.sin(parent.a + 110deg));
                fill: transparent;
                stroke: Theme.accent;
                stroke-width: 2px;
                stroke-line-cap: round;
            }
        }
        if root.mark == 1: Rectangle {
            width: 10px;
            height: 10px;
            border-radius: 5px;
            background: Theme.warn;
        }
        if root.mark == 2: Icon { width: 14px; height: 14px; d: "M20 6 9 17l-5-5"; weight: 3; tint: Theme.ok; }
        if root.mark == 3: Icon { width: 14px; height: 14px; d: "M18 6 6 18M6 6l12 12"; weight: 3; tint: Theme.err; }
    }

    component ClaudeList inherits Rectangle {
        VerticalLayout {
            alignment: start;
            spacing: 6px;
            for r[i] in Claude.rows: Rectangle {
                property <bool> over: r.mark >= 2;
                property <bool> lit: rt.has-hover || xt.has-hover;
                height: 36px;
                border-radius: Theme.r-field;
                background: rt.pressed ? Theme.tile-a : self.lit ? Theme.tile-h : Theme.tile;
                animate background { duration: Theme.d-touch; easing: Ease.touch; }
                accessible-role: list-item;
                accessible-label: r.name + ", " + (r.mark == 0 ? (Lang.en ? "working, " : "çalışıyor, ") : r.mark == 2 ? (Lang.en ? "done, " : "bitti, ") : "") + r.info;
                accessible-action-default => { Claude.go(i); }
                rt := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { Claude.go(i); }
                }
                HorizontalLayout {
                    padding-left: 12px;
                    padding-right: 12px;
                    spacing: 9px;
                    VerticalLayout { alignment: center; ClaudeMark { mark: r.mark; live: true; } }
                    Text { text: r.name; color: Theme.txt; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                    Num { text: r.info; ink: r.mark == 1 || r.mark == 3 ? Theme.txt : Theme.sub; font-size: 12px; font-weight: 400; opacity: over && lit ? 0 : 1; }
                }
                // In the place of the time.
                Rectangle {
                    x: parent.width - 34px;
                    width: 34px;
                    visible: over && lit;
                    Icon { x: 10px; y: (parent.height - self.height) / 2; width: 12px; height: 12px; d: Ic.x; weight: 2.2; tint: xt.has-hover ? Theme.txt : Theme.sub; }
                }
                xt := TouchArea {
                    x: parent.width - 34px;
                    width: 34px;
                    enabled: over;
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { Claude.seen(i); }
                }
                if rk.has-focus: FocusRing { radius: Theme.r-field; w: parent.width; h: parent.height; }
                // Enter / Space goes there, Delete puts a finished one away.
                rk := FocusScope {
                    focus-on-click: false;
                    key-pressed(e) => {
                        if e.text == Key.Return || e.text == " " {
                            Claude.go(i);
                            return accept;
                        }
                        if e.text == Key.Delete && over {
                            Claude.seen(i);
                            return accept;
                        }
                        reject
                    }
                }
            }
        }
    }

    // A permission: what for, whose, all of it, and the two answers.
    component ClaudeAsk inherits Rectangle {
        // The text box ends here; longer texts scroll.
        property <length> box-h: Math.min(tx.preferred-height + 18px, 138px);
        out property <length> need: 20px + 8px + self.box-h + 10px + 30px;
        accessible-role: groupbox;
        accessible-label: "Claude: " + Claude.title;
        HorizontalLayout {
            x: 4px;
            y: 0;
            width: parent.width - 8px;
            height: 20px;
            spacing: 8px;
            Text { text: Claude.title; color: Theme.txt; font-weight: 600; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
            Text { text: Claude.name; color: Theme.sub; font-size: 12px; vertical-alignment: center; max-width: 120px; overflow: elide; }
        }
        Rectangle {
            y: 28px;
            height: root.box-h;
            border-radius: Theme.r-field;
            background: Theme.well;
            clip: true;
            sc := Scroller {
                x: 12px;
                y: 9px;
                width: parent.width - 16px;
                height: parent.height - 18px;
                content-height: tx.preferred-height;
                marked: true;
                tx := Text {
                    x: 0;
                    y: 0;
                    width: parent.width - 8px;
                    text: Claude.text;
                    color: Theme.txt;
                    font-size: 12px;
                    wrap: word-wrap;
                    accessible-role: text;
                }
            }
        }
        HorizontalLayout {
            y: 28px + root.box-h + 10px;
            height: 30px;
            spacing: 8px;
            alignment: end;
            if Claude.cut: Text {
                text: Lang.en ? "Too long to show, answer it in Claude" : "Uzun olduğu için Claude’da yanıtla";
                color: Theme.sub;
                font-size: 12px;
                vertical-alignment: center;
            }
            if !Claude.cut: Btn { height: 30px; radius: 15px; text: Lang.en ? "Deny" : "Reddet"; clicked => { Claude.answer(false); } }
            if !Claude.cut: Btn { height: 30px; radius: 15px; text: Lang.en ? "Allow" : "İzin ver"; primary: true; clicked => { Claude.answer(true); } }
        }
        // Each request starts at its top.
        property <string> t: Claude.text;
        changed t => { sc.content-y = 0; }
    }

    // A question with its choices. A click on one is the answer, unless there is more to do than
    // that: several can be taken, or there is something to look at first.
    component ClaudeQuiz inherits Rectangle {
        property <bool> sure: Claude.multi || Claude.peek || Claude.drawn || Claude.own != "" || Claude.taken >= 0;
        property <int> under: -1;
        property <int> was: -1;
        property <int> shown: self.under >= 0 ? self.under : Claude.taken >= 0 ? Claude.taken : self.was;
        property <length> list-h: Math.min(col.preferred-height, 280px);
        property <length> peek-h: Claude.peek ? 146px : 0px;
        out property <length> need: self.list-h + self.peek-h + 8px + 34px + 10px + 30px;
        accessible-role: groupbox;
        accessible-label: (Lang.en ? "Claude asks: " : "Claude soruyor: ") + Claude.question + (Claude.step == "" ? "" : ", " + Claude.step);
        sc := Scroller {
            y: 0;
            height: root.list-h;
            content-height: col.preferred-height;
            marked: true;
            col := VerticalLayout {
                y: 0;
                width: root.width;
                alignment: start;
                spacing: 6px;
                VerticalLayout {
                    padding-left: 4px;
                    padding-right: 4px;
                    padding-bottom: 4px;
                    spacing: 2px;
                    if Claude.name != "": Text { text: Claude.name; color: Theme.sub; font-size: 12px; overflow: elide; }
                    HorizontalLayout {
                        spacing: 10px;
                        Text { text: Claude.question; color: Theme.txt; font-weight: 600; wrap: word-wrap; horizontal-stretch: 1; accessible-role: text; }
                        if Claude.step != "": VerticalLayout { alignment: start; Num { text: Claude.step; ink: Theme.sub; font-size: 12px; font-weight: 400; } }
                    }
                }
                for c[i] in Claude.choices: Rectangle {
                    border-radius: Theme.r-field;
                    background: c.on ? Theme.tile-a : ta.has-hover ? Theme.tile-h : Theme.tile;
                    animate background { duration: Theme.d-touch; easing: Ease.touch; }
                    accessible-role: button;
                    accessible-label: c.label + (c.about == "" ? "" : ", " + c.about);
                    accessible-checkable: root.sure;
                    accessible-checked: c.on;
                    accessible-action-default => { Claude.choose(i); }
                    HorizontalLayout {
                        padding: 8px;
                        padding-left: 12px;
                        padding-right: 12px;
                        spacing: 10px;
                        if Claude.multi: VerticalLayout {
                            alignment: center;
                            Rectangle {
                                width: 18px;
                                height: 18px;
                                border-radius: 6px;
                                border-width: c.on ? 0px : 1.5px;
                                border-color: Theme.dim;
                                background: c.on ? Theme.accent : transparent;
                                if c.on: Icon { x: 3px; y: 3px; width: 12px; height: 12px; d: "M20 6 9 17l-5-5"; weight: 3; tint: Theme.on-accent; }
                            }
                        }
                        VerticalLayout {
                            alignment: center;
                            horizontal-stretch: 1;
                            Text { text: c.label; color: Theme.txt; wrap: word-wrap; }
                            if c.about != "": Text { text: c.about; color: Theme.sub; font-size: 12px; wrap: word-wrap; }
                        }
                        if !Claude.multi && c.on: VerticalLayout {
                            alignment: center;
                            Icon { width: 14px; height: 14px; d: "M20 6 9 17l-5-5"; weight: 3; tint: Theme.txt; }
                        }
                    }
                    if ck.has-focus: FocusRing { radius: Theme.r-field; w: parent.width; h: parent.height; }
                    ck := FocusScope {
                        focus-on-click: false;
                        changed has-focus => { root.look(i, self.has-focus); }
                        key-pressed(e) => {
                            if e.text == Key.Return || e.text == " " {
                                Claude.choose(i);
                                return accept;
                            }
                            reject
                        }
                    }
                    ta := TouchArea {
                        mouse-cursor: MouseCursor.pointer;
                        changed has-hover => { root.look(i, self.has-hover); }
                        clicked => { Claude.choose(i); }
                    }
                }
            }
        }
        function look(i: int, on: bool) {
            if on {
                root.under = i;
                root.was = i;
            } else if root.under == i {
                root.under = -1;
            }
        }
        if Claude.peek: pk := Rectangle {
            y: root.list-h + 8px;
            height: 138px;
            border-radius: Theme.r-field;
            background: Theme.well;
            clip: true;
            property <bool> any: root.shown >= 0 && root.shown < Claude.choices.length;
            property <string> preview: self.any ? Claude.choices[root.shown].preview : "";
            changed preview => {
                pv.content-x = 0;
                pv.content-y = 0;
            }
            pv := Scroller {
                x: 12px;
                y: 9px;
                width: parent.width - 16px;
                height: parent.height - 18px;
                content-width: Math.max(self.width, pt.preferred-width + 8px);
                content-height: Math.max(self.height, pt.preferred-height);
                marked: true;
                pt := Text {
                    x: 0;
                    y: 0;
                    text: pk.preview;
                    color: Theme.txt;
                    font-family: "Consolas";
                    font-size: 12px;
                    accessible-role: text;
                }
            }
            if self.preview == "": Text {
                text: !parent.any ? (Lang.en ? "Point at a choice to preview it" : "Önizleme için bir seçeneğin üzerine gel")
                    : Claude.choices[root.shown].drawn ? (Lang.en ? "This picture opens in Claude" : "Bu görsel Claude’da açılır") : (Lang.en ? "No preview" : "Önizlemesi yok");
                color: Theme.sub;
                font-size: 12px;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
        own := Field {
            y: root.list-h + root.peek-h + 8px;
            placeholder: Lang.en ? "Write something else" : "Başka bir şey yaz";
            text <=> Claude.own;
            edited => { Claude.typed(); }
            accepted => { if Claude.own != "" { Claude.next(); } }
            key(e) => {
                if e.text == Key.Escape {
                    self.blur();
                    Claude.leave();
                    return accept;
                }
                reject
            }
        }
        HorizontalLayout {
            y: root.list-h + root.peek-h + 8px + 34px + 10px;
            height: 30px;
            spacing: 8px;
            Btn { height: 30px; radius: 15px; text: Claude.drawn ? (Lang.en ? "See the picture in Claude" : "Görseli Claude’da gör") : (Lang.en ? "Open in Claude" : "Claude’da aç"); weight: 400; clicked => { Claude.show(); } }
            Rectangle { horizontal-stretch: 1; }
            if !Claude.first: Btn { height: 30px; radius: 15px; text: Lang.en ? "Back" : "Geri"; clicked => { Claude.back(); } }
            if root.sure: Btn { height: 30px; radius: 15px; text: Claude.last ? (Lang.en ? "Send" : "Gönder") : (Lang.en ? "Next" : "İleri"); primary: true; clicked => { Claude.next(); } }
        }
        // Each question starts at its top, and one that is over lets go of the keyboard.
        property <int> turn: Claude.turn;
        changed turn => {
            sc.content-y = 0;
            root.under = -1;
            root.was = -1;
            own.blur();
        }
    }

    // ---- "Ses": the master volume and one bar per program (crate::mixer) ----
    export struct MixRow { name: string, level: int, muted: bool, has-icon: bool, icon: image, system: bool }
    export global Sound {
        in property <[MixRow]> rows;
        in property <bool> loading;
        // Which row, percent, and whether the bar was let go.
        callback set(int, int, bool);
        callback flip(int);
    }

    // The whole bar is the slider; its start is the mute button, and the fill never gets shorter
    // than that (like VolRow).
    component SoundBar inherits Rectangle {
        in property <string> name;
        in property <int> level;
        in property <bool> muted;
        in property <bool> main;
        in property <bool> has-icon;
        in property <image> icon;
        // Off when the list scrolls: one turn of the wheel does one thing.
        in property <bool> wheel: true;
        callback set(int, bool);
        callback flip();
        property <length> span: self.width - self.height;
        function put(v: int, done: bool) { root.set(Math.clamp(v, 0, 100), done); }
        pure function at(x: length) -> int { return Math.round((x - root.height) / root.span * 100); }
        height: 42px;
        border-radius: Theme.r-row;
        background: ta.has-hover ? Theme.tile-h : Theme.tile;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        accessible-role: slider;
        accessible-label: root.name;
        accessible-value: root.level;
        accessible-value-minimum: 0;
        accessible-value-maximum: 100;
        accessible-value-step: 1;
        accessible-action-increment => { root.put(root.level + 1, true); }
        accessible-action-decrement => { root.put(root.level - 1, true); }
        Rectangle {
            x: 0;
            width: root.height + root.span * root.level / 100;
            border-radius: Theme.r-row;
            background: root.main ? Theme.accent.with-alpha(0.5) : Theme.txt.with-alpha(0.15);
            opacity: root.muted ? 0.35 : 1;
            animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
        }
        ta := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            pointer-event(e) => {
                if e.button == PointerEventButton.left {
                    if e.kind == PointerEventKind.down {
                        root.put(root.at(self.mouse-x), false);
                    } else if e.kind == PointerEventKind.up {
                        root.put(root.at(self.mouse-x), true);
                    }
                }
                // Taken away in the middle: it stays where it is.
                if e.kind == PointerEventKind.cancel {
                    root.put(root.level, true);
                }
            }
            moved => {
                if self.pressed {
                    root.put(root.at(self.mouse-x), false);
                }
            }
            scroll-event(e) => {
                if !root.wheel {
                    return reject;
                }
                if e.delta-y != 0 {
                    root.put(root.level + (e.delta-y > 0 ? 2 : -2), true);
                }
                accept
            }
        }
        Text {
            x: 44px;
            width: parent.width - self.x - 58px;
            text: root.name;
            color: root.muted ? Theme.sub : Theme.txt;
            font-size: 13px;
            font-weight: root.main ? 600 : 400;
            vertical-alignment: center;
            overflow: elide;
        }
        Text {
            x: parent.width - self.width - 14px;
            width: 44px;
            text: root.muted ? (Lang.en ? "Muted" : "Kapalı") : root.level;
            color: root.muted ? Theme.sub : Theme.txt;
            font-size: 12px;
            horizontal-alignment: right;
            vertical-alignment: center;
        }
        mute := Rectangle {
            x: 0;
            width: self.height;
            accessible-role: button;
            accessible-label: root.name + (root.muted ? (Lang.en ? ": unmute" : ": sesi aç") : (Lang.en ? ": mute" : ": sesi kapat"));
            accessible-action-default => { root.flip(); }
            if root.has-icon && !root.muted: Image {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                width: 22px;
                height: 22px;
                source: root.icon;
                image-fit: contain;
            }
            if !root.has-icon || root.muted: Icon {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                width: 18px;
                height: 18px;
                tint: root.muted ? Theme.sub : Theme.txt;
                d: root.muted ? "M11 5 6 9H2v6h4l5 4zM22 9l-6 6M16 9l6 6"
                    : "M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14";
            }
            Tipper { width: parent.width; height: parent.height; text: root.muted ? (Lang.en ? "Unmute" : "Sesi aç") : (Lang.en ? "Mute" : "Sesi kapat"); on: mt.has-hover || mk.has-focus; pressed: mt.pressed; }
            if mk.has-focus: FocusRing { radius: Theme.r-row; w: mute.width; h: mute.height; }
            mk := FocusScope {
                focus-on-click: false;
                key-pressed(e) => {
                    if e.text == Key.Return || e.text == " " {
                        root.flip();
                        return accept;
                    }
                    reject
                }
            }
            mt := TouchArea {
                mouse-cursor: MouseCursor.pointer;
                clicked => { root.flip(); }
            }
        }
        if keys.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.RightArrow || e.text == Key.UpArrow {
                    root.put(root.level + 1, true);
                    return accept;
                }
                if e.text == Key.LeftArrow || e.text == Key.DownArrow {
                    root.put(root.level - 1, true);
                    return accept;
                }
                reject
            }
        }
    }

    component MixerPage inherits Rectangle {
        SoundBar {
            y: 0;
            width: parent.width;
            main: true;
            name: Lang.en ? "Main volume" : "Ana ses";
            level: Media.vol < 0 ? 0 : Media.vol;
            muted: Media.muted;
            set(v, done) => {
                Media.vol = v;
                Media.muted = false;
                if done { Media.vol-change(v); } else { Media.vol-input(v); }
            }
            flip => {
                Media.muted = !Media.muted;
                Media.mute(Media.muted);
            }
        }
        list := Scroller {
            y: 50px;
            width: parent.width;
            height: parent.height - 50px;
            // Dragging belongs to the bars.
            interactive: false;
            content-height: Math.ceil(Sound.rows.length / 2) * 50px - 8px;
            for r[i] in Sound.rows: SoundBar {
                x: Math.mod(i, 2) * (self.width + 8px);
                y: Math.floor(i / 2) * 50px;
                width: (list.width - 8px) / 2;
                opacity: list.soft(self.y, self.height);
                name: r.name;
                level: r.level;
                muted: r.muted;
                has-icon: r.has-icon;
                icon: r.icon;
                wheel: list.content-height <= list.height;
                set(v, done) => { Sound.set(i, v, done); }
                flip => { Sound.flip(i); }
            }
        }
        if Sound.rows.length == 0 && !Sound.loading: Text {
            y: 50px;
            width: parent.width;
            height: 42px;
            text: Lang.en ? "No app is playing sound" : "Ses açan uygulama yok";
            color: Theme.dim;
            font-size: 13px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // ---- Reminders: the card of a drop, the due card, the page by day (crate::remind) ----
    global RemIc {
        out property <string> clock: "M21 12a9 9 0 1 1-18 0a9 9 0 1 1 18 0M12 7v5l3.5 2";
        out property <string> link: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71";
        out property <string> chev: "M6 9l6 6 6-6";
    }

    // A day heading, or a reminder (`i`: its place in the list; `lit`: due or today).
    export struct RemRow { head: bool, name: string, sub: string, time: string, lit: bool, i: int }
    export global Rem {
        // the card
        in property <bool> over;
        in property <bool> has-draft;
        in property <bool> editing;
        in property <bool> link;
        in property <bool> plain;
        in property <string> name;
        in property <string> place;
        in-out property <string> note;
        in property <string> when;
        in property <[string]> offers;
        in-out property <bool> picking;
        callback offer(int);
        // What the typed time means ("" while it is none), and Enter on it.
        callback typed(string) -> string;
        callback typed-ok();
        callback done(string);
        callback other();
        // the page
        in property <[RemRow]> rows;
        callback edit(int);
        // True when the field should be cleared.
        callback paste(string) -> bool;
        // A reminder with nothing to open, at one of the offered times.
        callback plain-at(int, string);
        // the due card
        in property <string> due-name;
        in property <string> due-sub;
        in property <bool> due-link;
        // nothing to open, it only says something
        in property <bool> due-plain;
        in property <int> due-more;
        in-out property <bool> snoozing;
        callback act(string);
    }

    component RemHead inherits Rectangle {
        in property <string> name;
        in property <string> sub;
        in property <bool> link;
        in property <bool> plain;
        in property <int> more;
        height: 44px;
        Rectangle {
            x: 0;
            width: 44px;
            height: 44px;
            border-radius: Theme.r-row;
            background: Theme.tile;
            Icon { width: 20px; height: 20px; d: root.plain ? RemIc.clock : root.link ? RemIc.link : Ic7.doc; tint: Theme.txt; }
        }
        Text {
            x: 56px;
            y: root.sub == "" ? 13px : 4px;
            width: parent.width - self.x - (root.more > 0 ? 36px : 0px);
            height: 19px;
            text: root.name;
            color: Theme.txt;
            font-size: 14px;
            font-weight: 600;
            vertical-alignment: center;
            overflow: elide;
        }
        Text {
            x: 56px;
            y: 23px;
            width: parent.width - self.x;
            height: 17px;
            text: root.sub;
            color: Theme.sub;
            font-size: 12px;
            vertical-alignment: center;
            overflow: elide;
        }
        // others are due too
        if root.more > 0: Text {
            x: parent.width - self.width;
            y: 4px;
            height: 19px;
            text: "+" + root.more;
            color: Theme.sub;
            font-size: 12px;
            vertical-alignment: center;
            accessible-label: root.more + (Lang.en ? " more reminders" : " hatırlatma daha");
        }
    }

    // Equal widths, whatever the text.
    component RemBtn inherits Btn {
        height: 30px;
        horizontal-stretch: 1;
        min-width: 0px;
        preferred-width: 0px;
    }

    component RemField inherits Rectangle {
        in property <string> placeholder;
        in property <string> icon;
        in-out property <string> text <=> f.text;
        out property <bool> focused: f.focused;
        // Room at the right end.
        in property <length> tail: 0px;
        callback edited(string);
        callback accepted();
        callback key(KeyEvent) -> EventResult;
        public function focus-in() { f.focus-in(); }
        // An offset past the end is taken as the end.
        public function to-end() { f.caret(1000000); }
        height: 34px;
        border-radius: Theme.r-field;
        background: Theme.well;
        border-width: f.focused ? 1.5px : Theme.hair;
        border-color: f.focused ? Theme.accent : Theme.panel-line;
        animate border-color { duration: Theme.d-touch; easing: Ease.touch; }
        TouchArea {
            mouse-cursor: MouseCursor.text;
            clicked => { f.focus-in(); }
        }
        Icon { x: 12px; width: 15px; height: 15px; d: root.icon; tint: Theme.dim; }
        f := Input {
            x: 36px;
            width: parent.width - 48px - root.tail;
            height: parent.height;
            placeholder: root.placeholder;
            edited(t) => { root.edited(t); }
            accepted => { root.accepted(); }
            key(e) => { root.key(e) }
        }
        accessible-role: groupbox;
        accessible-label: root.placeholder;
    }

    component RemCard inherits Rectangle {
        // Something is over the island and not let go yet.
        if !Rem.has-draft: Rectangle {
            border-radius: Theme.r-card;
            border-width: 1.5px;
            border-color: Rem.over ? Theme.accent : Theme.faint;
            background: Rem.over ? Theme.tile : transparent;
            animate border-color, background { duration: Theme.d-touch; easing: Ease.touch; }
            VerticalLayout {
                alignment: center;
                spacing: 8px;
                HorizontalLayout {
                    alignment: center;
                    Icon { width: 24px; height: 24px; d: RemIc.clock; tint: Theme.txt; }
                }
                Text {
                    text: Lang.en ? "Drop it here, pick a time" : "Buraya bırak, zamanını seç";
                    color: Theme.txt;
                    font-size: 13px;
                    horizontal-alignment: center;
                }
            }
        }
        if Rem.has-draft: VerticalLayout {
            alignment: start;
            spacing: 8px;
            RemHead { name: Rem.name; sub: Rem.place; link: Rem.link; plain: Rem.plain; }
            if !Rem.picking: RemField {
                icon: Ic6.note;
                // without a link, a file or a name, the line is what to remind of
                placeholder: Rem.plain && Rem.place == "" && !Rem.editing ? (Lang.en ? "What should I remind you of?" : "Neyi hatırlatayım?") : (Lang.en ? "Add a note" : "Not ekle");
                init => {
                    self.text = Rem.note;
                    if Rem.plain && !Rem.editing { self.focus-in(); }
                }
                edited(t) => { Rem.note = t; }
                accepted => { Rem.done(Rem.note); }
            }
            // the chosen time; a click offers others
            if !Rem.picking: row := Rectangle {
                height: 34px;
                border-radius: Theme.r-field;
                background: rt.has-hover ? Theme.key-h : Theme.tile;
                animate background { duration: Theme.d-touch; easing: Ease.touch; }
                accessible-role: button;
                accessible-label: (Lang.en ? "Time: " : "Zaman: ") + Rem.when;
                accessible-action-default => { Rem.picking = true; }
                Icon { x: 12px; width: 15px; height: 15px; d: RemIc.clock; tint: Theme.ink; }
                Text {
                    x: 36px;
                    height: parent.height;
                    text: Rem.when;
                    color: Theme.txt;
                    font-size: 13px;
                    font-weight: 600;
                    vertical-alignment: center;
                }
                Icon { x: parent.width - 27px; width: 15px; height: 15px; d: RemIc.chev; tint: Theme.sub; }
                if rk.has-focus: FocusRing { radius: Theme.r-field; w: row.width; h: row.height; }
                rk := FocusScope {
                    focus-on-click: false;
                    key-pressed(e) => {
                        if e.text == Key.Return || e.text == " " {
                            Rem.picking = true;
                            return accept;
                        }
                        reject
                    }
                }
                rt := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { Rem.picking = true; }
                }
            }
            if Rem.picking: RemField {
                property <string> means;
                icon: RemIc.clock;
                placeholder: Lang.en ? "friday 6:30 pm, 20 min, tomorrow evening" : "cuma 18:30, 20 dk, yarın akşam";
                tail: 120px;
                init => { self.focus-in(); }
                edited(t) => { self.means = Rem.typed(t); }
                accepted => { Rem.typed-ok(); }
                Text {
                    x: parent.width - self.width - 12px;
                    width: 116px;
                    height: parent.height;
                    text: parent.means;
                    color: Theme.ink;
                    font-size: 12px;
                    font-weight: 600;
                    horizontal-alignment: right;
                    vertical-alignment: center;
                    overflow: elide;
                }
            }
            if Rem.picking: Rectangle {
                height: 34px;
                HorizontalLayout {
                    y: 3px;
                    height: 28px;
                    spacing: 6px;
                    for o[i] in Rem.offers: Chip {
                        text: o;
                        horizontal-stretch: 1;
                        clicked => { Rem.offer(i); }
                    }
                }
            }
            HorizontalLayout {
                spacing: 8px;
                RemBtn {
                    height: 34px;
                    text: Rem.editing ? (Lang.en ? "Delete" : "Sil") : Rem.link || Rem.plain ? (Lang.en ? "Cancel" : "Vazgeç") : (Lang.en ? "To the shelf" : "Rafa koy");
                    clicked => { Rem.other(); }
                }
                RemBtn {
                    height: 34px;
                    text: Rem.editing ? (Lang.en ? "Save" : "Kaydet") : (Lang.en ? "Remind me" : "Hatırlat");
                    primary: true;
                    clicked => { Rem.done(Rem.note); }
                }
            }
        }
    }

    component RemPage inherits Rectangle {
        VerticalLayout {
            spacing: 8px;
            add := RemField {
                icon: RemIc.clock;
                placeholder: Lang.en ? "What should I remind you of? Write it or paste a link" : "Neyi hatırlatayım? Yaz ya da bağlantı yapıştır";
                accepted => { if Rem.paste(self.text) { self.text = ""; } }
            }
            list := Scroller {
                vertical-stretch: 1;
                content-height: rows.preferred-height;
                rows := VerticalLayout {
                    width: parent.width;
                    for r in Rem.rows: item := Rectangle {
                        height: r.head ? 26px : 42px;
                        opacity: list.soft(self.y, self.height);
                        if r.head: Text {
                            x: 8px;
                            y: 4px;
                            height: 20px;
                            text: r.name;
                            color: Theme.sub;
                            font-size: 12.5px;
                            font-weight: 600;
                            vertical-alignment: center;
                        }
                        if !r.head: Rectangle {
                            height: 40px;
                            border-radius: Theme.r-row;
                            background: it.has-hover ? Theme.tile-h : transparent;
                            accessible-role: button;
                            accessible-label: r.time + " " + r.name;
                            accessible-action-default => { Rem.edit(r.i); }
                            Text {
                                x: 8px;
                                width: 44px;
                                height: parent.height;
                                text: r.time;
                                color: Theme.txt;
                                font-size: 13px;
                                vertical-alignment: center;
                            }
                            Rectangle {
                                x: 54px;
                                width: 3px;
                                height: 28px;
                                border-radius: 1.5px;
                                background: r.lit ? Theme.accent : Theme.faint;
                            }
                            Text {
                                x: 68px;
                                y: r.sub == "" ? 11px : 3px;
                                width: parent.width - self.x - 10px;
                                height: 18px;
                                text: r.name;
                                color: Theme.txt;
                                font-size: 13px;
                                vertical-alignment: center;
                                overflow: elide;
                            }
                            Text {
                                x: 68px;
                                y: 20px;
                                width: parent.width - self.x - 10px;
                                height: 16px;
                                text: r.sub;
                                color: Theme.sub;
                                font-size: 12px;
                                vertical-alignment: center;
                                overflow: elide;
                            }
                            if ik.has-focus: FocusRing { radius: Theme.r-row; w: item.width; h: 40px; }
                            ik := FocusScope {
                                focus-on-click: false;
                                key-pressed(e) => {
                                    if e.text == Key.Return || e.text == " " {
                                        Rem.edit(r.i);
                                        return accept;
                                    }
                                    reject
                                }
                            }
                            it := TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => { Rem.edit(r.i); }
                            }
                        }
                    }
                }
            }
        }
        if Rem.rows.length == 0: Rectangle {
            y: 42px;
            height: parent.height - 42px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            Welcome {
                icon: RemIc.clock;
                title: Lang.en ? "What you want to get back to waits here" : "Sonra bakacakların burada bekler";
                text: Lang.en ? "Write above what to remember and choose when. A link or a file can also be dragged onto the island."
                    : "Ne hatırlatacağımı yukarıya yaz, zamanını seç. Bir bağlantıyı ya da dosyayı adanın üstüne de sürükleyebilirsin.";
                for o[i] in Rem.offers: Btn {
                    width: self.preferred-width;
                    height: 30px;
                    radius: 15px;
                    weight: 500;
                    text: o;
                    clicked => { Rem.plain-at(i, add.text); }
                }
            }
        }
    }

    // ---- Start page (app.js vStart): most opened programs, then all of them, with a search ----
    // kind 0: a heading, 1: a tile, 2: a row; `i` is its place on the page.
    export struct StartCell { i: int, kind: int, col: int, y: float, h: float, text: string, icon: image, has-icon: bool }
    export global Start {
        // Only what is near the visible part of the list.
        in property <[StartCell]> cells;
        in property <float> height;
        in property <bool> loading;
        in property <int> sel: -1;
        // Rust moves the list: to `to-y` whenever `to` changes.
        in property <int> to;
        in property <float> to-y;
        callback search(string);
        callback scrolled(float);
        // An arrow key (0 up, 1 down, 2 left, 3 right) and where the list is now.
        callback step(int, float);
        // -1: the chosen one.
        callback run(int);
        callback folder(string);
    }

    component StartItem inherits Rectangle {
        in property <StartCell> c;
        property <bool> tile: root.c.kind == 1;
        property <length> side: root.tile ? 32px : 24px;
        accessible-role: button;
        accessible-label: root.c.text;
        accessible-action-default => { Start.run(root.c.i); }
        border-radius: Theme.r-row;
        background: root.c.i == Start.sel ? Theme.tile-a : st.has-hover ? Theme.tile-h : transparent;
        Bloom {
            width: parent.width;
            height: parent.height;
            border-radius: Theme.r-row;
            pressed: st.pressed;
            px: st.pressed-x;
            py: st.pressed-y;
        }
        if root.c.has-icon: Image {
            x: root.tile ? (parent.width - self.width) / 2 : 8px;
            y: root.tile ? 10px : (parent.height - self.height) / 2;
            width: root.side;
            height: root.side;
            source: root.c.icon;
            image-fit: contain;
        }
        if !root.c.has-icon: Rectangle {
            x: root.tile ? (parent.width - self.width) / 2 : 8px;
            y: root.tile ? 10px : (parent.height - self.height) / 2;
            width: root.side;
            height: root.side;
            border-radius: 7px;
            background: Theme.tile;
        }
        Text {
            x: root.tile ? 6px : 42px;
            y: root.tile ? 47px : 0px;
            width: parent.width - self.x - (root.tile ? 6px : 10px);
            height: root.tile ? 18px : parent.height;
            text: root.c.text;
            color: Theme.txt;
            font-size: root.tile ? 12px : 13px;
            horizontal-alignment: root.tile ? center : left;
            vertical-alignment: center;
            overflow: elide;
        }
        st := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { Start.run(root.c.i); }
        }
    }

    component StartPage inherits Rectangle {
        // sq.focus() after 300 ms, like the QR page
        property <bool> arm: true;
        Timer {
            interval: 300ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                q.focus-in();
            }
        }
        property <int> to: Start.to;
        changed to => { list.content-y = -Start.to-y * 1px; }
        VerticalLayout {
            spacing: 8px;
            Rectangle {
                height: 34px;
                border-radius: Theme.r-field;
                background: Theme.well;
                border-width: q.focused ? 1.5px : Theme.hair;
                border-color: q.focused ? Theme.accent : Theme.panel-line;
                animate border-color { duration: Theme.d-touch; easing: Ease.touch; }
                TouchArea {
                    mouse-cursor: MouseCursor.text;
                    clicked => { q.focus-in(); }
                }
                HorizontalLayout {
                    padding-left: 12px;
                    padding-right: 12px;
                    spacing: 9px;
                    VerticalLayout {
                        alignment: center;
                        Icon { width: 15px; height: 15px; d: Ic6.search; tint: Theme.dim; }
                    }
                    q := Input {
                        horizontal-stretch: 1;
                        placeholder: Lang.en ? "Search apps" : "Uygulama ara";
                        edited(t) => { Start.search(t); }
                        accepted => { Start.run(-1); }
                        // The field keeps the focus; the arrows choose in the list (left and right
                        // only while there is no text to move in). Esc empties the field first.
                        key(e) => {
                            if e.text == Key.UpArrow { Start.step(0, -list.content-y / 1px); return accept; }
                            if e.text == Key.DownArrow { Start.step(1, -list.content-y / 1px); return accept; }
                            if e.text == Key.LeftArrow && self.text == "" { Start.step(2, -list.content-y / 1px); return accept; }
                            if e.text == Key.RightArrow && self.text == "" { Start.step(3, -list.content-y / 1px); return accept; }
                            if e.text == Key.Escape && self.text != "" {
                                self.text = "";
                                Start.search("");
                                return accept;
                            }
                            reject
                        }
                    }
                }
            }
            list := Scroller {
                vertical-stretch: 1;
                property <length> at: self.content-y;
                changed at => { Start.scrolled(-self.at / 1px); }
                content-height: Math.max(1px, Start.height * 1px);
                all := Rectangle {
                    width: parent.width;
                    height: Math.max(1px, Start.height * 1px);
                    for c in Start.cells: Rectangle {
                        property <length> w: c.kind == 0 ? parent.width
                            : c.kind == 1 ? (parent.width - 5 * 8px) / 6 : (parent.width - 8px) / 2;
                        x: c.col * (self.w + 8px);
                        y: c.y * 1px;
                        width: self.w;
                        height: c.h * 1px;
                        opacity: list.soft(self.y, self.height);
                        if c.kind == 0: Text {
                            x: 8px;
                            y: 0px;
                            height: 20px;
                            text: c.text;
                            color: Theme.sub;
                            font-size: 12.5px;
                            font-weight: 600;
                            vertical-alignment: center;
                        }
                        if c.kind != 0: StartItem {
                            width: parent.width;
                            // two neighbouring rows' highlights do not touch
                            height: parent.height - (c.kind == 2 ? 2px : 0px);
                            c: c;
                        }
                    }
                }
            }
        }
        if Start.height == 0: Text {
            y: 42px;
            width: parent.width;
            height: 60px;
            text: Start.loading ? (Lang.en ? "Loading apps…" : "Uygulamalar yükleniyor…") : (Lang.en ? "No apps found" : "Uygulama bulunamadı");
            color: Theme.dim;
            font-size: 13px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    component NotifBell inherits Rectangle {
        width: 30px;
        height: 30px;
        Icon { x: 5px; y: 5px; width: 20px; height: 20px; d: Ic7.bell; tint: Theme.txt; }
        if Notifs.unread > 0: Rectangle {
            property <string> n: Notifs.unread > 99 ? "99+" : Notifs.unread;
            x: parent.width - 12px;
            y: -3px;
            height: 16px;
            width: Math.max(16px, nt.preferred-width + 8px);
            border-radius: 8px;
            background: Theme.accent;
            nt := Text {
                text: parent.n;
                color: Theme.on-accent;
                font-size: 10px;
                font-weight: 600;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
    }

    // tNotifs: the bell with the unread badge (.nbell, .nbadge); wide adds the newest one.
    component NotifTileContent inherits Rectangle {
        in property <bool> wide;
        if !root.wide: NotifBell {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
        }
        if root.wide: HorizontalLayout {
            padding-left: 12px;
            padding-right: 12px;
            spacing: 12px;
            VerticalLayout {
                alignment: center;
                NotifBell {}
            }
            VerticalLayout {
                alignment: center;
                spacing: 2px;
                horizontal-stretch: 1;
                Text { text: Lang.en ? "Notifications" : "Bildirimler"; color: Theme.txt; font-weight: 600; overflow: elide; }
                Text {
                    text: Notifs.last != "" ? Notifs.last : (Lang.en ? "No notifications" : "Bildirim yok");
                    color: Theme.sub;
                    font-size: 11.5px;
                    overflow: elide;
                }
            }
        }
    }

    // ---------- system monitor (vMon, tMonitor) ----------
    // .gauge: CPU on the outer ring (accent), memory on the inner one (teal), CPU in the
    // middle; the arcs ease to each new reading over 1.2 s (stroke-dashoffset transition).
    component Gauge inherits Rectangle {
        property <float> c: SysMon.cpu / 100;
        property <float> m: SysMon.mem / 100;
        animate c, m { duration: Theme.reduce-motion ? 1ms : 1200ms; easing: Ease.out; }
        property <color> cc: SysMon.cpu-tint;
        property <color> mc: SysMon.mem-tint;
        animate cc, mc { duration: Theme.d-follow; }
        in property <length> side: 46px;
        width: self.side;
        height: self.side;
        Ring { width: parent.width; height: parent.height; frac: root.c; size: 44; radius: 19; stroke: 3.2; tint: root.cc; }
        Ring { width: parent.width; height: parent.height; frac: root.m; size: 44; radius: 14; stroke: 2.6; tint: root.mc; }
        Num {
            width: parent.width;
            height: parent.height;
            text: Lang.en ? Math.round(SysMon.cpu) + "%" : "%" + Math.round(SysMon.cpu);
            font-size: 11px;
            align: 0.5;
        }
    }

    // .t-mon: the gauge, with its legend when the tile is wide.
    component MonitorTileContent inherits Rectangle {
        in property <bool> wide;
        HorizontalLayout {
            alignment: center;
            // The compact wide cell (~136 px) is narrower than Electron's: a smaller gauge and
            // tighter gaps leave the legend room for its names.
            padding-left: root.wide ? 6px : 0px;
            padding-right: root.wide ? 6px : 0px;
            spacing: 6px;
            VerticalLayout {
                alignment: center;
                Gauge { side: root.wide ? 38px : 46px; }
            }
            if root.wide: VerticalLayout {
                alignment: center;
                spacing: 4px;
                horizontal-stretch: 1;
                HorizontalLayout {
                    spacing: 4px;
                    VerticalLayout {
                        alignment: center;
                        Rectangle { width: 7px; height: 7px; border-radius: 3.5px; background: SysMon.cpu-tint; }
                    }
                    Text { text: Lang.en ? "Processor" : "İşlemci"; color: Theme.sub; font-size: 11px; horizontal-stretch: 1; overflow: elide; }
                    Num { text: Lang.en ? Math.round(SysMon.cpu) + "%" : "%" + Math.round(SysMon.cpu); font-size: 11px; }
                }
                HorizontalLayout {
                    spacing: 4px;
                    VerticalLayout {
                        alignment: center;
                        Rectangle { width: 7px; height: 7px; border-radius: 3.5px; background: SysMon.mem-tint; }
                    }
                    Text { text: Lang.en ? "Memory" : "Bellek"; color: Theme.sub; font-size: 11px; horizontal-stretch: 1; overflow: elide; }
                    Num { text: Lang.en ? Math.round(SysMon.mem) + "%" : "%" + Math.round(SysMon.mem); font-size: 11px; }
                }
            }
        }
    }

    // How full something is.
    component FillBar inherits Rectangle {
        in property <float> frac;
        in property <color> tint;
        height: 5px;
        border-radius: self.height / 2;
        background: Theme.faint;
        Rectangle {
            x: 0;
            width: parent.width * Math.clamp(root.frac, 0, 1);
            animate width { duration: Theme.reduce-motion ? 1ms : 600ms; easing: Ease.out; }
            border-radius: self.height / 2;
            background: root.tint;
        }
    }

    // A section of the monitor in its side list: icon, name, value now, and a small picture of it.
    component MonTab inherits Rectangle {
        in property <int> at;
        in property <string> name;
        in property <string> value;
        in property <string> icon;
        property <bool> on: SysMon.sel == root.at;
        border-radius: Theme.r-row;
        background: touch.has-hover && !root.on ? Theme.tile : transparent;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        accessible-role: tab;
        accessible-label: root.name + ", " + root.value;
        accessible-item-selected: root.on;
        accessible-action-default => { SysMon.choose(root.at); }
        Icon {
            x: 11px;
            y: (parent.height - self.height) / 2;
            width: 18px;
            height: 18px;
            d: root.icon;
            tint: root.on ? Theme.txt : Theme.sub-solid;
        }
        VerticalLayout {
            x: 40px;
            width: parent.width - self.x - 72px;
            alignment: center;
            spacing: 1px;
            Text { text: root.name; color: Theme.sub; font-size: 12px; }
            Num { text: root.value; font-size: 14.5px; }
        }
        Rectangle {
            x: parent.width - self.width - 11px;
            y: (parent.height - self.height) / 2;
            width: 56px;
            height: 26px;
            @children
        }
        if keys.has-focus: FocusRing { x: 0px; y: 0px; radius: Theme.r-row - 4px; w: root.width - 8px; h: root.height - 8px; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    SysMon.choose(root.at);
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { SysMon.choose(root.at); }
        }
    }

    // A card of the chosen section; it comes in with a short fade.
    component MonCard inherits Rectangle {
        property <bool> ready: false;
        init => { self.ready = true; }
        opacity: self.ready ? 1 : 0;
        animate opacity { duration: Theme.d-in; easing: Ease.out; }
        border-radius: Theme.r-card;
        background: Theme.tile;
        clip: true;
    }

    // One of the programs that use the most: icon, name, its share as a bar, both numbers.
    component MonProgram inherits Rectangle {
        in property <MonRow> r;
        accessible-role: list-item;
        accessible-label: root.r.name + ", " + root.r.value + ", " + root.r.other;
        Rectangle {
            x: 10px;
            y: (parent.height - self.height) / 2;
            width: 20px;
            height: 20px;
            border-radius: 6px;
            background: root.r.has-icon ? transparent : Theme.faint;
            if root.r.has-icon: Image { width: 20px; height: 20px; source: root.r.icon; }
            // Windows' four panes
            if root.r.windows: Path {
                x: 5px;
                y: 5px;
                width: 10px;
                height: 10px;
                viewbox-width: 10;
                viewbox-height: 10;
                commands: "M0 0h4.5v4.5h-4.5zM5.5 0h4.5v4.5h-4.5zM0 5.5h4.5v4.5h-4.5zM5.5 5.5h4.5v4.5h-4.5z";
                fill: Theme.sub-solid;
            }
            if !root.r.has-icon && !root.r.windows: Text {
                text: root.r.letter;
                color: Theme.txt;
                font-size: 11.5px;
                font-weight: 600;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
        Text {
            x: 40px;
            width: bar.x - self.x - 10px;
            height: parent.height;
            text: root.r.name;
            color: Theme.txt;
            font-size: 13px;
            vertical-alignment: center;
            overflow: elide;
        }
        bar := FillBar {
            x: parent.width - 234px;
            y: (parent.height - self.height) / 2;
            width: 104px;
            frac: root.r.bar;
            tint: SysMon.sel == 1 ? SysMon.teal : Theme.accent;
        }
        Num { x: parent.width - 126px; width: 56px; height: parent.height; text: root.r.value; font-size: 13px; align: 1; }
        Num { x: parent.width - 68px; width: 56px; height: parent.height; text: root.r.other; ink: Theme.sub; font-size: 12px; font-weight: 400; align: 1; }
    }

    // vMon: the four readings on the left; the chosen one's last seconds on the right, and for the
    // processor and the memory the programs that use the most of it.
    component MonitorPage inherits Rectangle {
        Rectangle {
            x: 0px;
            y: 0px;
            width: 200px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            accessible-role: tab-list;
            property <length> step: (self.height - 12px) / 4;
            Rectangle {
                x: 6px;
                y: 6px + SysMon.sel * parent.step;
                animate y { duration: Theme.d-follow; easing: Ease.follow; }
                width: parent.width - 12px;
                height: parent.step;
                border-radius: Theme.r-row;
                background: Theme.tile-a;
            }
            MonTab {
                at: 0;
                x: 6px; y: 6px; width: parent.width - 12px; height: parent.step;
                name: Lang.en ? "Processor" : "İşlemci";
                value: SysMon.cpu-v;
                icon: "M8.5 6h7A2.5 2.5 0 0 1 18 8.5v7a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 15.5v-7A2.5 2.5 0 0 1 8.5 6zM10 3v3M14 3v3M10 18v3M14 18v3M3 10h3M3 14h3M18 10h3M18 14h3";
                Image { width: 56px; height: 26px; image-fit: fill; source: SysMon.cpu-mini; }
            }
            MonTab {
                at: 1;
                x: 6px; y: 6px + parent.step; width: parent.width - 12px; height: parent.step;
                name: Lang.en ? "Memory" : "Bellek";
                value: SysMon.mem-v;
                icon: "M5 7h14a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2zM8 10.5v3M12 10.5v3M16 10.5v3M7 17v3M17 17v3";
                Image { width: 56px; height: 26px; image-fit: fill; source: SysMon.mem-mini; }
            }
            MonTab {
                at: 2;
                x: 6px; y: 6px + 2 * parent.step; width: parent.width - 12px; height: parent.step;
                name: Lang.en ? "Network" : "Ağ";
                value: SysMon.down-v;
                icon: "M8 4v15M4 15l4 4 4-4M16 20V5M12 9l4-4 4 4";
                Image { width: 56px; height: 26px; image-fit: fill; source: SysMon.down-mini; }
            }
            MonTab {
                at: 3;
                x: 6px; y: 6px + 3 * parent.step; width: parent.width - 12px; height: parent.step;
                name: Lang.en ? "Storage" : "Depolama";
                value: SysMon.drives.length > 0 ? SysMon.drives[0].free : "";
                icon: "M6 5h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3zM7 15h5M16.9 15h0.2";
                if SysMon.drives.length > 0: FillBar {
                    y: 10px;
                    frac: SysMon.drives[0].frac;
                    tint: SysMon.drives[0].full ? Theme.err : Theme.accent;
                }
            }
        }

        if SysMon.sel < 2: load := MonCard {
            x: 208px;
            y: 0px;
            width: parent.width - self.x;
            height: 134px;
            property <bool> m: SysMon.sel == 1;
            Image {
                y: 44px;
                width: parent.width;
                height: parent.height - self.y;
                image-fit: fill;
                source: SysMon.chart;
            }
            HorizontalLayout {
                x: 14px;
                y: 6px;
                width: parent.width - 28px;
                height: 36px;
                spacing: 10px;
                Num { text: load.m ? SysMon.mem-v : SysMon.cpu-v; font-size: 26px; }
                Text { text: load.m ? SysMon.mem-sub : SysMon.cpu-sub; color: Theme.sub; font-size: 12.5px; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                Text { text: Lang.en ? "last 40 s" : "son 40 sn"; color: Theme.dim; font-size: 11.5px; vertical-alignment: center; }
            }
        }
        if SysMon.sel < 2: MonCard {
            x: 208px;
            y: 142px;
            width: parent.width - self.x;
            height: parent.height - self.y;
            if SysMon.rows.length == 0: Text {
                text: Lang.en ? "Measuring…" : "Ölçülüyor…";
                color: Theme.sub;
                font-size: 12.5px;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
            for r[i] in SysMon.rows: MonProgram {
                x: 0px;
                y: 6px + i * self.height;
                width: parent.width;
                height: (parent.height - 12px) / 5;
                r: r;
            }
        }

        if SysMon.sel == 2: MonCard {
            x: 208px;
            y: 0px;
            width: parent.width - self.x;
            Image {
                y: 72px;
                width: parent.width;
                height: parent.height - self.y;
                image-fit: fill;
                source: SysMon.chart;
            }
            HorizontalLayout {
                x: 14px;
                y: 10px;
                width: parent.width - 28px;
                height: 52px;
                spacing: 26px;
                for n[i] in [SysMon.down-v, SysMon.up-v]: VerticalLayout {
                    alignment: center;
                    accessible-role: groupbox;
                    accessible-label: (i == 0 ? (Lang.en ? "Download " : "İndirme ") : (Lang.en ? "Upload " : "Yükleme ")) + n;
                    HorizontalLayout {
                        spacing: 6px;
                        // the line's colour in the chart
                        VerticalLayout {
                            alignment: center;
                            Rectangle { width: 8px; height: 8px; border-radius: 4px; background: i == 0 ? Theme.accent : SysMon.teal; }
                        }
                        Text { text: i == 0 ? (Lang.en ? "Download" : "İndirme") : (Lang.en ? "Upload" : "Yükleme"); color: Theme.sub; font-size: 12.5px; }
                    }
                    Num { text: n; font-size: 22px; }
                }
                Rectangle { horizontal-stretch: 1; }
                VerticalLayout {
                    alignment: center;
                    Text { text: Lang.en ? "last 40 s" : "son 40 sn"; color: Theme.dim; font-size: 11.5px; horizontal-alignment: right; }
                    Text { text: SysMon.net-peak; color: Theme.dim; font-size: 11.5px; horizontal-alignment: right; }
                }
            }
        }

        if SysMon.sel == 3: MonCard {
            x: 208px;
            y: 0px;
            width: parent.width - self.x;
            ds := Scroller {
                x: 0px;
                y: 0px;
                width: parent.width;
                height: parent.height;
                content-height: Math.max(self.height, dl.preferred-height);
                dl := VerticalLayout {
                    width: ds.width;
                    height: ds.content-height;
                    alignment: center;
                    padding: 16px;
                    spacing: 22px;
                    for d in SysMon.drives: VerticalLayout {
                        spacing: 8px;
                        accessible-role: groupbox;
                        accessible-label: d.name + " " + d.free + ", " + d.sub;
                        HorizontalLayout {
                            spacing: 10px;
                            Text { text: d.name; color: Theme.sub; font-size: 20px; font-weight: 600; vertical-alignment: bottom; }
                            Num { text: d.free; font-size: 20px; }
                            Text { text: d.sub; color: Theme.sub; font-size: 12.5px; horizontal-stretch: 1; horizontal-alignment: right; vertical-alignment: center; overflow: elide; }
                        }
                        FillBar { height: 8px; frac: d.frac; tint: d.full ? Theme.err : Theme.accent; }
                    }
                }
            }
        }
    }

    component Tile inherits Rectangle {
        in property <TileData> data;
        // app.js TILES[id].icon for the tiles drawn as an icon when small ("" = no icon: the
        // calendar shows its name, the live tiles draw their own content).
        property <string> glyph: root.icon-of(root.data.id);
        pure function icon-of(id: string) -> string {
            if id == "text" { return "M4 7V4h16v3M9 20h6M12 4v16"; }
            if id == "clipboard" { return Ic.clip; }
            if id == "launch" { return Ic6.rocket; }
            if id == "shot" { return Ic7.shot; }
            if id == "shelf" { return Ic7.shelf; }
            if id == "pick" { return Ic.pick; }
            if id == "calc" { return "M6 2h12a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM8 6h8M16 14v4M16 10h.01M12 10h.01M8 10h.01M12 14h.01M8 14h.01M12 18h.01M8 18h.01"; }
            if id == "settings" { return "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2zM15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0"; }
            if id == "qr" { return Ic.qr; }
            if id == "ocr" { return Ic7.scan; }
            if id == "translate" { return "M5 8l6 6M4 14l6-6 2-3M2 5h12M7 2h1M22 22l-5-10-5 10M14 18h6"; }
            if id == "fx" { return "M14 8a6 6 0 1 1-12 0a6 6 0 1 1 12 0M18.09 10.37A6 6 0 1 1 10.34 18M7 6h1v4M16.71 13.88l.7.71-2.82 2.82"; }
            if id == "phonelink" { return Ic7.phone; }
            if id == "dnd" { return "M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1z"; }
            if id == "notes" { return Ic6.note; }
            if id == "remind" { return RemIc.clock; }
            if id == "mixer" { return "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6"; }
            if id == "start" { return "M4.5 3h4A1.5 1.5 0 0 1 10 4.5v4A1.5 1.5 0 0 1 8.5 10h-4A1.5 1.5 0 0 1 3 8.5v-4A1.5 1.5 0 0 1 4.5 3zM15.5 3h4A1.5 1.5 0 0 1 21 4.5v4a1.5 1.5 0 0 1-1.5 1.5h-4A1.5 1.5 0 0 1 14 8.5v-4A1.5 1.5 0 0 1 15.5 3zM15.5 14h4a1.5 1.5 0 0 1 1.5 1.5v4a1.5 1.5 0 0 1-1.5 1.5h-4a1.5 1.5 0 0 1-1.5-1.5v-4a1.5 1.5 0 0 1 1.5-1.5zM4.5 14h4A1.5 1.5 0 0 1 10 15.5v4A1.5 1.5 0 0 1 8.5 21h-4A1.5 1.5 0 0 1 3 19.5v-4A1.5 1.5 0 0 1 4.5 14z"; }
            return "";
        }
        // .t-dnd.on: Do Not Disturb is on (ours or Windows').
        property <bool> dnd-lit: root.data.id == "dnd" && Notifs.dnd;
        // tWide / tDnd: the short line under a wide row tile's title.
        property <string> row-sub: root.data.id == "dnd"
            ? (Notifs.dnd-by != "" ? (Lang.en ? "On in " + Notifs.dnd-by : Notifs.dnd-by + "’ta açık") : Notifs.dnd ? (Lang.en ? "On" : "Açık") : (Lang.en ? "Off" : "Kapalı"))
            : root.data.id == "start" ? (Lang.en ? "Apps and search" : "Uygulamalar ve arama") : "";
        in property <bool> current: true;
        in property <int> index;
        in property <length> radius: Theme.r-tile;
        callback activate();
        callback focused();

        // .enter > * { animation: rise } as a short wave (Theme.wave)
        property <bool> ready: false;
        init => { self.ready = true; }
        opacity: self.ready ? 1 : 0;
        animate opacity {
            duration: Theme.enter;
            delay: Theme.wave(root.index);
            easing: Ease.out;
        }

        property <float> s: touch.pressed ? 0.965 : 1;
        animate s {
            duration: touch.pressed ? Theme.d-press : Theme.d-follow;
            easing: touch.pressed ? Ease.touch : Ease.follow;
        }

        box := Rectangle {
            width: parent.width * root.s;
            height: parent.height * root.s;
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2 + (root.ready ? 0px : -5px);
            animate y {
                duration: Theme.enter;
                delay: Theme.wave(root.index);
                easing: Ease.out;
            }
            border-radius: root.radius;
            // Side pages fade back (.page:not(.cur) { opacity: .25 }).
            opacity: root.current ? 1 : 0.25;
            animate opacity { duration: Theme.enter; easing: Ease.out; }
            // .tile.s-small.t-dnd.on: tinted with the DND violet.
            background: root.dnd-lit && root.data.design == 0
                ? #a78bfa.mix(touch.has-hover ? Theme.tile-h : Theme.tile, 0.16)
                : touch.has-hover ? Theme.tile-h : Theme.tile;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }

            clip: true;
            Bloom {
                width: parent.width;
                height: parent.height;
                border-radius: root.radius;
                pressed: touch.pressed;
                px: touch.pressed-x;
                py: touch.pressed-y;
            }
            // Content is the title for now; icons and live content come with each module.
            // Small tools show their icon instead (see `glyph`); the calendar keeps its name.
            if root.data.design == 0 && root.glyph == "" && root.data.id != "media" && root.data.id != "timer"
                && root.data.id != "weather" && root.data.id != "notifs" && root.data.id != "monitor"
                && !(root.data.id == "calendar" && Cal.tile-day != ""): Text {
                // 66 px cells: "görüntüsü" needs the room
                x: 2px;
                width: parent.width - 4px;
                height: parent.height;
                text: root.data.name;
                color: touch.has-hover ? Theme.txt : Theme.sub;
                font-size: 11.5px;
                font-weight: 600;
                horizontal-alignment: center;
                vertical-alignment: center;
                wrap: word-wrap;
                overflow: elide;
            }
            if root.data.design == 1 && root.data.id != "media" && root.data.id != "timer"
                && root.data.id != "weather" && root.data.id != "notes"
                && root.data.id != "clipboard" && root.data.id != "notifs" && root.data.id != "monitor"
                && root.row-sub == "": Text {
                x: 10px;
                width: parent.width - 20px;
                height: parent.height;
                text: root.data.name;
                color: Theme.txt;
                font-weight: 600;
                vertical-alignment: center;
                overflow: elide;
            }
            if root.data.design == 2 && root.data.id != "media" && root.data.id != "timer"
                && root.data.id != "weather" && root.data.id != "notes"
                && root.data.id != "clipboard" && root.data.id != "monitor": Text {
                x: 10px;
                y: 8px;
                width: parent.width - 20px;
                text: root.data.name;
                color: Theme.txt;
                font-weight: 600;
                overflow: elide;
            }
        }

        // .tile.s-small: the icon alone (app.js drawTile, `ic(T.icon, 20)`); its name fades in
        // along the bottom edge while the cursor is on it and the icon moves up to make room
        // (`.tile.s-small[data-name]::after`, .18s). Also on keyboard focus: an icon alone does
        // not say where Enter goes.
        property <bool> named: touch.has-hover || keys.has-focus;
        property <duration> name-dur: Theme.reduce-motion ? 0ms : 180ms;
        if root.data.design == 0 && root.glyph != "": Rectangle {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            Icon {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2 + (root.named ? -6px : 0px);
                animate y { duration: root.name-dur; easing: Ease.out; }
                width: 20px;
                height: 20px;
                d: root.glyph;
                tint: root.dnd-lit ? #a78bfa : Theme.txt;
            }
            Text {
                x: 4px;
                width: parent.width - 8px;
                y: parent.height - 6px - self.height + (root.named ? 0px : 3px);
                animate y { duration: root.name-dur; }
                text: root.data.name;
                color: Theme.sub;
                font-size: 10px;
                font-weight: 600;
                horizontal-alignment: center;
                overflow: elide;
                opacity: root.named ? 1 : 0;
                animate opacity { duration: root.name-dur; }
            }
        }

        // .t-day: the small calendar tile shows today (weekday in the accent, the day under it).
        if root.data.design == 0 && root.data.id == "calendar" && Cal.tile-day != "": VerticalLayout {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            alignment: center;
            Text {
                text: Cal.tile-wd;
                color: Theme.ink;
                font-size: 10px;
                font-weight: 700;
                letter-spacing: 0.4px;
                horizontal-alignment: center;
            }
            Text {
                text: Cal.tile-day;
                color: Theme.txt;
                font-size: 20px;
                font-weight: 600;
                horizontal-alignment: center;
            }
        }

        // .t-row (tWide, tDnd): icon, title, and a short line under it.
        if root.data.design == 1 && root.row-sub != "": HorizontalLayout {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            padding-left: 12px;
            padding-right: 8px;
            spacing: 9px;
            VerticalLayout {
                alignment: center;
                Icon {
                    width: 20px;
                    height: 20px;
                    d: root.glyph;
                    tint: root.dnd-lit ? #a78bfa : Theme.sub;
                }
            }
            VerticalLayout {
                alignment: center;
                spacing: 1px;
                Text {
                    text: root.data.name;
                    color: Theme.txt;
                    font-weight: 600;
                    overflow: elide;
                }
                Text {
                    text: root.row-sub;
                    color: Theme.dim;
                    font-size: 12px;
                    overflow: elide;
                }
            }
        }

        if keys.has-focus: FocusRing { radius: root.radius; w: root.width; h: root.height; }

        keys := FocusScope {
            // Mouse clicks never focus, so the ring only ever shows for the keyboard.
            focus-on-click: false;
            changed has-focus => {
                if self.has-focus { root.focused(); }
            }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.activate();
                    return accept;
                }
                reject
            }
        }
        // app.js tTimer: `el.title = 'Ayrıntılar için tıkla'` (the small tools show their name instead).
        Tipper { width: root.width; height: root.height; text: root.data.id == "timer" ? (Lang.en ? "Click for details" : "Ayrıntılar için tıkla")
            : root.data.id == "monitor" ? (Lang.en ? "Processor and memory — click for details" : "İşlemci ve bellek — ayrıntılar için tıkla")
            : root.data.id == "dnd" && root.data.design != 0 ? (root.dnd-lit ? (Lang.en ? "Notifications stay off the island" : "Bildirimler adada gösterilmez") : (Lang.en ? "Click: keep notifications off the island" : "Tıkla: bildirimleri adada gösterme"))
            : ""; on: touch.has-hover; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.activate(); }
        }
        if root.data.id == "media": MediaTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            big: root.data.design == 2;
            hover: touch.has-hover;
            radius: root.radius;
            full-w: root.width;
            full-h: root.height;
        }
        if root.data.id == "timer": TimerTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            design: root.data.design;
        }
        // tNotes / tClip (the small size keeps the plain name, as in app.js)
        if root.data.id == "notes" && root.data.design != 0: NotesTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
        }
        if root.data.id == "notifs" && root.data.design != 2: NotifTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            wide: root.data.design == 1;
        }
        if root.data.id == "clipboard" && root.data.design != 0: ClipTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            big: root.data.design == 2;
        }
        // tMonitor: the gauge in every size, its legend when wide.
        if root.data.id == "monitor": MonitorTileContent {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            wide: root.data.design == 1;
        }
        // Drawn over the TouchArea like the media tile; it has no controls, so clicks fall
        // through to it and open the weather page.
        if root.data.id == "weather": WeatherCard {
            x: box.x;
            y: box.y;
            width: box.width;
            height: box.height;
            opacity: box.opacity;
            one-row: root.data.design != 2;
        }
    }

    // .nic / #notifIcon: the app icon, or its first letter on the accent colour.
    component AppIcon inherits Rectangle {
        in property <image> source;
        in property <bool> has;
        in property <string> letter;
        // path of the page icon shown instead of the letter ("" = letter)
        in property <string> glyph;
        in property <length> font: 14px;
        in property <length> radius: 10px;
        border-radius: root.has ? Math.min(root.radius, 9px) : root.radius;
        background: root.has ? transparent : Theme.accent;
        clip: true;
        if root.has: Image {
            width: parent.width;
            height: parent.height;
            source: root.source;
            image-fit: contain;
        }
        // `ntGlyph`: a notification of one of our pages shows that page's icon, not a letter
        if !root.has && root.glyph != "": Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width / 2;
            height: parent.height / 2;
            d: root.glyph;
            tint: Theme.on-accent;
        }
        if !root.has && root.glyph == "": Text {
            width: parent.width;
            height: parent.height;
            text: root.letter;
            color: Theme.on-accent;
            font-size: root.font;
            font-weight: 600;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
    }

    // .ntc: one notification on the page. Click opens it up (full text); the actions float over
    // the right edge on hover (and stay while it is open).
    component NotifCard inherits Rectangle {
        in property <NotifRow> item;
        in property <int> index;
        // `lay` is moved sideways for the "gone" slide, which takes it out of the implicit
        // layout; its height has to be passed on by hand.
        preferred-height: lay.preferred-height;
        min-height: lay.min-height;
        border-radius: Theme.r-card;
        background: touch.has-hover ? Theme.key : Theme.tile;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        // .ntc.gone: fades and slides right before it is removed
        opacity: root.item.gone ? 0 : 1;
        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }

        lay := HorizontalLayout {
            x: root.item.gone ? 16px : 0px;
            animate x { duration: Theme.reduce-motion ? 1ms : 200ms; easing: Ease.out; }
            padding-left: 10px;
            padding-right: 12px;
            padding-top: 9px;
            padding-bottom: 9px;
            spacing: 10px;
            VerticalLayout {
                alignment: start;
                AppIcon {
                    width: 32px;
                    height: 32px;
                    source: root.item.icon;
                    has: root.item.has-icon;
                    letter: root.item.letter;
                    glyph: root.item.glyph;
                    font: 17px;
                }
            }
            VerticalLayout {
                horizontal-stretch: 1;
                spacing: 1px;
                HorizontalLayout {
                    spacing: 8px;
                    Text {
                        text: root.item.app;
                        color: Theme.sub;
                        font-size: 11.5px;
                        overflow: elide;
                        horizontal-stretch: 1;
                    }
                    Text { text: root.item.ago; color: Theme.dim; font-size: 11.5px; }
                }
                if root.item.title != "": Text {
                    text: root.item.title;
                    color: Theme.txt;
                    font-size: 13px;
                    font-weight: 600;
                    wrap: root.item.exp ? word-wrap : no-wrap;
                    overflow: elide;
                }
                // two lines, or everything while open (-webkit-line-clamp: 2)
                if root.item.body != "": Text {
                    text: root.item.body;
                    color: Theme.sub;
                    font-size: 12.5px;
                    wrap: word-wrap;
                    overflow: elide;
                    max-height: root.item.exp ? 100000px : 34px;
                }
            }
        }
        // .ntc.new::before: unread dot
        if root.item.fresh: Rectangle {
            x: 4px;
            y: (root.height - 4px) / 2;
            width: 4px;
            height: 4px;
            border-radius: 2px;
            background: Theme.accent;
        }
        // .ntc.focus: the one just clicked on the island
        if root.item.focus: Rectangle {
            border-radius: Theme.r-card;
            border-width: Theme.hair;
            border-color: Theme.accent;
        }
        // The card's pointer area sits over its content (which has no controls of its own) and
        // holds the action buttons, which take their own clicks before it does.
        property <float> acts-k: touch.has-hover || root.item.exp ? 1 : 0;
        animate acts-k { duration: Theme.reduce-motion ? 1ms : 150ms; easing: ease-in-out; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { Notifs.toggle(root.index); }
            // .nta: actions over the right edge (bottom right while open). A child of `touch`,
            // so the pointer on them still counts as over the card: as a sibling above it they
            // took the hover away, which removed them, which gave it back (a flicker loop). Made
            // only while shown and for the fade-out after (`acts-k`), not once per card.
            if root.acts-k > 0: Rectangle {
                opacity: root.acts-k;
                x: root.width - self.width - 10px;
                y: root.item.exp ? root.height - self.height - 10px : (root.height - self.height) / 2;
                width: acts.preferred-width;
                height: 36px;
                border-radius: Theme.r-row;
                background: Theme.key;
                acts := HorizontalLayout {
                    padding: 4px;
                    spacing: 2px;
                    if root.item.code != "": Btn {
                        height: 28px;
                        radius: 14px;
                        primary: true;
                        icon: root.item.call ? Ic.video : Ic.copy;
                        icon-size: 12px;
                        text: root.item.code;
                        tooltip: root.item.call ? "" : Lang.en ? "Copy the code" : "Kodu kopyala";
                        clicked => { Notifs.copy-code(root.index); }
                    }
                    if root.item.open-label != "": Rectangle {
                        width: open-txt.preferred-width + 24px;
                        border-radius: 14px;
                        background: open-ta.has-hover ? Theme.tile-h : Theme.tile-a;
                        open-txt := Text {
                            text: root.item.open-label;
                            color: Theme.txt;
                            font-size: 12px;
                            font-weight: 600;
                            horizontal-alignment: center;
                            vertical-alignment: center;
                        }
                        open-ta := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Notifs.open-app(root.index); }
                        }
                    }
                    if root.item.open-label != "": Rectangle { width: 2px; }
                    IconButton {
                        commands: "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2";
                        tooltip: Lang.en ? "Copy" : "Kopyala";
                        glyph: 14px;
                        clicked => { Notifs.copy(root.index); }
                    }
                    IconButton {
                        commands: "M6 6l12 12M18 6L6 18";
                        tooltip: Lang.en ? "Remove" : "Kaldır";
                        glyph: 12px;
                        clicked => { Notifs.remove(root.index); }
                    }
                }
            }
        }
    }

    // vNotifs: app chips (when more than one app sent something), the Do Not Disturb note, the
    // history grouped by day, or the empty state.
    component NotifsPage inherits Rectangle {
        VerticalLayout {
            spacing: 8px;
            if Notifs.chips.length > 0: Flickable {
                height: 30px;
                content-width: chips.preferred-width;
                chips := HorizontalLayout {
                    height: 28px;
                    spacing: 6px;
                    for c[i] in Notifs.chips: Rectangle {
                        border-radius: 14px;
                        background: c.sel || cta.has-hover ? Theme.key : Theme.tile;
                        animate background { duration: Theme.d-touch; easing: Ease.touch; }
                        if c.sel: Rectangle {
                            border-radius: 14px;
                            border-width: Theme.hair;
                            border-color: Theme.faint;
                        }
                        HorizontalLayout {
                            padding-left: i == 0 ? 12px : 8px;
                            padding-right: 10px;
                            spacing: 6px;
                            if c.app != "": VerticalLayout {
                                alignment: center;
                                AppIcon {
                                    width: 16px;
                                    height: 16px;
                                    radius: 5px;
                                    source: c.icon;
                                    has: c.has-icon;
                                    letter: c.letter;
                                    font: 9px;
                                }
                            }
                            Text {
                                text: c.label;
                                color: c.sel || cta.has-hover ? Theme.txt : Theme.sub;
                                font-size: 12px;
                                vertical-alignment: center;
                            }
                            if c.muted: VerticalLayout {
                                alignment: center;
                                Icon {
                                    width: 12px;
                                    height: 12px;
                                    tint: Theme.dim;
                                    d: "M8.700 3.700A6 6 0 0 1 18 8c0 2.400.35 4.200.85 5.600M17 17H3s3-2 3-9c0-.6.1-1.200.25-1.700M10.300 21a1.940 1.940 0 0 0 3.400 0M2 2l20 20";
                                }
                            }
                            Text {
                                text: c.count;
                                color: Theme.dim;
                                font-size: 11px;
                                vertical-alignment: center;
                            }
                        }
                        cta := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Notifs.filter(c.app); }
                        }
                    }
                }
            }
            list := Scroller {
                vertical-stretch: 1;
                content-height: col.preferred-height;
                col := VerticalLayout {
                    width: list.width - 2px;
                    spacing: 6px;
                    // .ntdnd
                    if Notifs.dnd: Rectangle {
                        border-radius: Theme.r-card;
                        background: Theme.tile.mix(#a78bfa, 0.9);
                        HorizontalLayout {
                            padding-left: 12px;
                            padding-right: 12px;
                            padding-top: 9px;
                            padding-bottom: 9px;
                            spacing: 8px;
                            VerticalLayout {
                                alignment: center;
                                Icon {
                                    width: 14px;
                                    height: 14px;
                                    tint: #a78bfa;
                                    d: "M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1z";
                                }
                            }
                            Text {
                                text: (Notifs.dnd-by != "" ? (Lang.en ? Notifs.dnd-by + " is in do not disturb" : Notifs.dnd-by + " rahatsız etme modunda") : (Lang.en ? "Do not disturb is on" : "Rahatsız etme açık"))
                                    + (Lang.en ? " · new notifications stay off the island and gather here" : " · yeni bildirimler adada gösterilmez, burada birikir");
                                color: Theme.sub;
                                font-size: 12.5px;
                                wrap: word-wrap;
                                horizontal-stretch: 1;
                            }
                        }
                    }
                    if Notifs.one != "": Rectangle {
                        height: 38px;
                        border-radius: Theme.r-card;
                        background: Theme.tile;
                        SwitchLine {
                            x: 12px;
                            width: parent.width - 24px;
                            height: parent.height;
                            text: Lang.en ? "Show " + Notifs.one + " on the island" : Notifs.one + " bildirimleri adada görünsün";
                            on: !Notifs.one-muted;
                            toggled => { Notifs.mute(); }
                        }
                    }
                    for r[i] in Notifs.rows: Rectangle {
                        opacity: list.soft(self.y, self.height);
                        if r.day != "": Text {
                            x: 4px;
                            y: i == 0 ? 0px : 6px;
                            text: r.day;
                            color: Theme.dim;
                            font-size: 11px;
                            font-weight: 600;
                            letter-spacing: 0.44px;
                        }
                        // The day header has no layout of its own: its height comes from here.
                        height: r.day != "" ? (i == 0 ? 15px : 21px) : card.preferred-height;
                        card := NotifCard {
                            visible: r.day == "";
                            item: r;
                            index: i;
                        }
                    }
                }
            }
        }
        if Notifs.rows.length == 0: VerticalLayout {
            y: Notifs.dnd ? 60px : 0px;
            height: root.height - self.y;
            alignment: center;
            spacing: 6px;
            HorizontalLayout {
                alignment: center;
                Icon {
                    width: 28px;
                    height: 28px;
                    tint: Theme.dim;
                    d: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0";
                }
            }
            Text {
                text: Lang.en ? "No notifications" : "Bildirim yok";
                color: Theme.sub;
                font-weight: 600;
                horizontal-alignment: center;
            }
            Text {
                text: Notifs.off ? (Lang.en ? "Windows notifications are off · Turn them on in Settings" : "Windows bildirimleri kapalı · Ayarlar’dan açabilirsin")
                    : (Lang.en ? "New notifications are kept here" : "Gelen bildirimler burada saklanır");
                color: Theme.dim;
                font-size: 12px;
                horizontal-alignment: center;
            }
        }
    }

    struct CalcKeyDef { l: string, k: string, c: string }

    // vCalc .keys button: f (function), n (digit), o (operator), q (=), ac.
    component CalcKey inherits Rectangle {
        in property <CalcKeyDef> def;
        callback pressed-key();
        height: 38px;
        accessible-role: button;
        accessible-label: root.def.k == "BS" ? (Lang.en ? "Delete" : "Sil") : root.def.k == "=" ? (Lang.en ? "Calculate" : "Hesapla") : root.def.l;
        property <bool> h: touch.has-hover;
        property <float> s: touch.pressed ? 0.9 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        property <color> fg: root.def.c == "n" || root.def.c == "ac" ? Theme.txt
            : root.def.c == "o" ? Theme.ink
            : root.def.c == "q" ? Theme.on-accent : Theme.sub;
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: Theme.r-ctl;
            background: root.def.c == "n" ? (root.h ? Theme.key-h : Theme.key)
                : root.def.c == "o" ? Theme.accent.with-alpha(root.h ? 0.36 : 0.26)
                : root.def.c == "q" ? (root.h ? Theme.accent.brighter(0.08) : Theme.accent)
                : root.h ? Theme.tile-h : Theme.tile;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        if root.def.k != "BS" && root.def.k != "=": Text {
            text: root.def.l;
            color: root.fg;
            font-size: root.def.c == "n" || root.def.c == "o" ? 15px : 13px;
            font-weight: root.def.c == "f" ? 400 : 600;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
        if root.def.k == "BS" || root.def.k == "=": Icon {
            property <length> g: root.def.k == "=" ? 18px : 16px;
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: self.g;
            height: self.g;
            d: root.def.k == "=" ? Ic.enter : Ic.bksp;
            tint: root.fg;
        }
        if keys.has-focus: FocusRing { radius: Theme.r-ctl; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.pressed-key();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.pressed-key(); }
        }
    }

    // vCalc: input with the live result, keypad, history.
    component CalcPage inherits Rectangle {
        property <[CalcKeyDef]> keypad: [
            { l: "sin", k: "sin(", c: "f" }, { l: "cos", k: "cos(", c: "f" }, { l: "tan", k: "tan(", c: "f" },
            { l: "(", k: "(", c: "f" }, { l: ")", k: ")", c: "f" }, { l: "AC", k: "AC", c: "ac" },
            { l: "ln", k: "ln(", c: "f" }, { l: "7", k: "7", c: "n" }, { l: "8", k: "8", c: "n" },
            { l: "9", k: "9", c: "n" }, { l: "÷", k: "÷", c: "o" }, { l: "⌫", k: "BS", c: "f" },
            { l: "log", k: "log(", c: "f" }, { l: "4", k: "4", c: "n" }, { l: "5", k: "5", c: "n" },
            { l: "6", k: "6", c: "n" }, { l: "×", k: "×", c: "o" }, { l: "%", k: "%", c: "o" },
            { l: "√", k: "√(", c: "f" }, { l: "1", k: "1", c: "n" }, { l: "2", k: "2", c: "n" },
            { l: "3", k: "3", c: "n" }, { l: "−", k: "−", c: "o" }, { l: "xʸ", k: "^", c: "o" },
            { l: "π", k: "π", c: "f" }, { l: "0", k: "0", c: "n" }, { l: Lang.en ? "." : ",", k: Lang.en ? "." : ",", c: "n" },
            { l: "ans", k: "ans", c: "f" }, { l: "+", k: "+", c: "o" }, { l: "=", k: "=", c: "q" },
        ];
        // setTimeout(() => cx.focus(), 300)
        property <bool> arm: true;
        Timer {
            interval: 300ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                cx.focus-in();
            }
        }
        // Compact layout: 340 px display and keypad, 38 px keys 5 apart (Electron 380, 42, 6).
        HorizontalLayout {
            spacing: 14px;
            VerticalLayout {
                width: 340px;
                spacing: 8px;
                alignment: start;
                Rectangle {
                    height: 76px;
                    border-radius: Theme.r-card;
                    background: Theme.tile;
                    VerticalLayout {
                        padding-left: 12px;
                        padding-right: 12px;
                        padding-top: 8px;
                        padding-bottom: 6px;
                        cx := Input {
                            height: 22px;
                            font-size: 14px;
                            placeholder: Lang.en ? "Type a sum: 12% of 80, 5 km to mi" : "Bir işlem yaz: 80'in %12'si, 5 km to mi";
                            edited(t) => { Calc.edited(t); }
                            accepted => { self.text = Calc.commit(self.text); }
                        }
                        Rectangle { vertical-stretch: 1; }
                        Text {
                            text: Calc.result;
                            color: Calc.ok ? Theme.txt : Theme.dim;
                            animate color { duration: Theme.d-touch; easing: Ease.touch; }
                            font-size: 26px;
                            font-weight: 600;
                            horizontal-alignment: right;
                            overflow: elide;
                        }
                    }
                }
                Rectangle {
                    height: 5 * 38px + 4 * 5px;
                    for k[i] in root.keypad: CalcKey {
                        x: Math.mod(i, 6) * (self.width + 5px);
                        y: Math.floor(i / 6) * 43px;
                        width: (parent.width - 5 * 5px) / 6;
                        def: k;
                        pressed-key => {
                            if k.k == "=" {
                                cx.text = Calc.commit(cx.text);
                            } else {
                                let e = Calc.key(k.k, cx.text, cx.cursor, cx.anchor);
                                cx.text = e.text;
                                cx.caret(e.caret);
                                Calc.edited(cx.text);
                            }
                            cx.focus-in();
                        }
                    }
                }
            }
            VerticalLayout {
                spacing: 8px;
                Lb { text: Lang.en ? "HISTORY" : "GEÇMİŞ"; }
                if Calc.hist.length == 0: Text {
                    height: 220px;
                    text: Lang.en ? "Press Enter to keep the result" : "Sonucu saklamak için Enter’a bas";
                    color: Theme.dim;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
                if Calc.hist.length == 0: Rectangle { vertical-stretch: 1; }
                if Calc.hist.length > 0: list := Scroller {
                    vertical-stretch: 1;
                    content-height: col.preferred-height;
                    hl := Glide { border-radius: Theme.r-ctl; }
                    col := VerticalLayout {
                        width: list.width;
                        spacing: 2px;
                        for h[i] in Calc.hist: Rectangle {
                            opacity: list.soft(self.y, self.height);
                            accessible-role: button;
                            accessible-label: h.e + " = " + h.r;
                            VerticalLayout {
                                padding-left: 8px;
                                padding-right: 8px;
                                padding-top: 7px;
                                padding-bottom: 7px;
                                Text {
                                    text: h.e;
                                    color: Theme.dim;
                                    font-size: 11.5px;
                                    horizontal-alignment: right;
                                    overflow: elide;
                                }
                                Text {
                                    text: h.r;
                                    color: Theme.txt;
                                    font-size: 15px;
                                    font-weight: 600;
                                    horizontal-alignment: right;
                                    overflow: elide;
                                }
                            }
                            ta := TouchArea {
                                changed has-hover => { hl.hover(i, self.has-hover, parent.x, parent.y, parent.width, parent.height); }
                                mouse-cursor: MouseCursor.pointer;
                                clicked => {
                                    let e = Calc.pick(i);
                                    cx.text = e.text;
                                    cx.caret(e.caret);
                                    Calc.edited(cx.text);
                                    cx.focus-in();
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    struct TextBtn { t: string, i: int }

    component TextTools inherits HorizontalLayout {
        in property <string> name;
        in property <[TextBtn]> tools;
        spacing: 8px;
        height: 30px;
        alignment: start;
        Text { width: 66px; text: root.name; color: Theme.sub; font-size: 12.5px; font-weight: 600; vertical-alignment: center; }
        for t in root.tools: Btn {
            height: 30px;
            radius: 15px;
            weight: 500;
            enabled: TextTool.has;
            text: t.t;
            clicked => { TextTool.run(t.i); }
        }
    }

    // vText: a field to write or paste in (the copied text is there already), and its tools.
    component TextPage inherits Rectangle {
        property <int> load: TextTool.load;
        changed load => { ed.text = TextTool.text; }
        Rectangle {
            y: 0;
            width: parent.width;
            height: parent.height - 3 * 38px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            border-width: ed.has-focus ? 1.5px : 0px;
            border-color: Theme.accent.with-alpha(0.6);
            TouchArea {
                mouse-cursor: MouseCursor.text;
                clicked => { ed.focus(); }
            }
            fl := Scroller {
                x: 14px;
                y: 12px;
                width: parent.width - 24px;
                height: parent.height - 12px - 34px;
                content-height: Math.max(self.height, ed.preferred-height);
                if ed.text == "" && ed.preedit-text == "": Text {
                    y: 0;
                    width: parent.width;
                    text: Lang.en ? "Write or paste a text here…" : "Metni buraya yaz ya da yapıştır…";
                    color: Theme.dim;
                    font-size: 13.5px;
                }
                ed := TextInput {
                    width: parent.width - 8px;
                    height: Math.max(fl.height, self.preferred-height);
                    single-line: false;
                    wrap: word-wrap;
                    color: Theme.txt;
                    font-size: 13.5px;
                    accessible-label: Lang.en ? "Text" : "Metin";
                    selection-background-color: Theme.accent.with-alpha(0.4);
                    selection-foreground-color: Theme.txt;
                    init => { self.text = TextTool.text; }
                    changed has-focus => { Keyb.typing(self.has-focus); }
                    edited => { TextTool.edited(self.text); }
                    cursor-position-changed(p) => {
                        if p.y + fl.content-y < 0 {
                            fl.content-y = -p.y;
                        } else if p.y + 22px + fl.content-y > fl.height {
                            fl.content-y = Math.min(0px, fl.height - p.y - 22px);
                        }
                    }
                }
            }
            HorizontalLayout {
                x: 14px;
                y: parent.height - 32px;
                width: parent.width - 20px;
                height: 28px;
                Text {
                    horizontal-stretch: 1;
                    text: TextTool.count;
                    color: Theme.sub;
                    font-size: 12px;
                    vertical-alignment: center;
                }
                if TextTool.undo: IconButton {
                    commands: "M9 14l-5-5 5-5M4 9h10a6 6 0 0 1 0 12h-2";
                    glyph: 15px;
                    tooltip: Lang.en ? "Undo" : "Geri al";
                    clicked => { TextTool.back(); }
                }
            }
        }
        VerticalLayout {
            x: 4px;
            y: parent.height - 3 * 38px + 8px;
            width: parent.width - 4px;
            spacing: 8px;
            alignment: start;
            TextTools {
                name: Lang.en ? "Letters" : "Harfler";
                tools: Lang.en ? [{ t: "UPPER", i: 0 }, { t: "lower", i: 1 }, { t: "Title Case", i: 2 }, { t: "Sentence case", i: 3 }]
                    : [{ t: "BÜYÜK", i: 0 }, { t: "küçük", i: 1 }, { t: "Başlık Düzeni", i: 2 }, { t: "Cümle düzeni", i: 3 }];
            }
            TextTools {
                name: Lang.en ? "Clean up" : "Temizle";
                tools: Lang.en ? [{ t: "Fix spaces", i: 4 }, { t: "Remove blank lines", i: 5 }, { t: "Remove duplicates", i: 6 }]
                    : [{ t: "Boşlukları düzelt", i: 4 }, { t: "Boş satırları sil", i: 5 }, { t: "Tekrarları sil", i: 6 }];
            }
            TextTools {
                name: Lang.en ? "Lines" : "Satırlar";
                tools: Lang.en ? [{ t: "Sort A to Z", i: 7 }, { t: "Make one line", i: 8 }, { t: "Number them", i: 9 }]
                    : [{ t: "A’dan Z’ye sırala", i: 7 }, { t: "Tek satır yap", i: 8 }, { t: "Numaralandır", i: 9 }];
            }
        }
    }

    // .swatch: the colour with its code; lifts 2px on hover, click copies.
    component SwatchTile inherits Rectangle {
        in property <Swatch> sw;
        callback clicked();
        accessible-role: button;
        accessible-label: root.sw.hex;
        Rectangle {
            y: touch.has-hover ? -2px : 0px;
            animate y { duration: Theme.d-follow; easing: Ease.follow; }
            height: parent.height;
            border-radius: 10px;
            background: root.sw.c;
            // text-shadow: 0 1px 3px rgba(0,0,0,.6)
            Text {
                x: 7px;
                y: parent.height - 7px - self.height + 1px;
                text: root.sw.hex;
                color: #00000080;
                font-size: 11px;
                font-weight: 600;
            }
            Text {
                x: 7px;
                y: parent.height - 7px - self.height;
                text: root.sw.hex;
                color: #ffffff;
                font-size: 11px;
                font-weight: 600;
            }
        }
        if keys.has-focus: FocusRing { radius: 10px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // vColor: "pick from the screen" and the picked colours.
    component ColorPage inherits Rectangle {
        VerticalLayout {
            spacing: 12px;
            alignment: start;
            HorizontalLayout {
                spacing: 10px;
                alignment: start;
                Btn {
                    primary: true;
                    icon: Ic.pick;
                    text: Lang.en ? "Pick from screen" : "Ekrandan seç";
                    clicked => { Colors.pick(); }
                }
                Text {
                    text: Lang.en ? "Click any pixel to copy its colour code." : "Herhangi bir piksele tıkla, renk kodu kopyalanır.";
                    color: Theme.dim;
                    font-size: 12.5px;
                    vertical-alignment: center;
                }
            }
            if Colors.list.length == 0: Rectangle {
                height: 136px;
                border-radius: Theme.r-card;
                background: Theme.tile;
                Text {
                    text: Lang.en ? "The colours you pick show here" : "Seçtiğin renkler burada görünür";
                    color: Theme.dim;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
            }
            if Colors.list.length > 0: Rectangle {
                height: Math.ceil(Colors.list.length / 6) * 72px - 8px;
                for c[i] in Colors.list: SwatchTile {
                    x: Math.mod(i, 6) * (self.width + 8px);
                    y: Math.floor(i / 6) * 72px;
                    width: (parent.width - 5 * 8px) / 6;
                    height: 64px;
                    sw: c;
                    clicked => { Colors.copy(i); }
                }
            }
        }
    }

    // vTimer: the big ring with the editable time, controls, presets, label and options.
    component TimerPage inherits Rectangle {
        property <float> f: Tmr.frac;
        animate f { duration: 300ms; easing: linear; }
        property <[int]> presets: [1, 3, 5, 10, 15, 25, 45, 60];
        HorizontalLayout {
            spacing: 22px;
            VerticalLayout {
                width: 250px;
                alignment: center;
                spacing: 14px;
                HorizontalLayout {
                    alignment: center;
                    Rectangle {
                        width: 200px;
                        height: 200px;
                        Ring { x: Shake.ring; width: parent.width; height: parent.height; frac: root.f; size: 200; radius: 90; stroke: 9; }
                        VerticalLayout {
                            x: Shake.ring;
                            width: parent.width;
                            height: parent.height;
                            alignment: center;
                            spacing: 2px;
                            HorizontalLayout {
                                alignment: center;
                                // .btime: the time itself is the field ("25", "1:30", "1:00:00")
                                Rectangle {
                                    width: 150px;
                                    height: 54px;
                                    border-radius: 10px;
                                    background: bt.focused ? Theme.tile-h : bta.has-hover ? Theme.tile : transparent;
                                    animate background { duration: Theme.d-touch; easing: Ease.touch; }
                                    // what the field held when it got the focus: changed on leave = typed
                                    property <string> at-focus;
                                    property <string> shown: Tmr.big;
                                    init => { bt.text = Tmr.big; }
                                    changed shown => {
                                        if !bt.focused { bt.text = self.shown; }
                                    }
                                    Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Click to type the time (such as 25, 1:30 or 1:00:00)" : "Süreyi yazmak için tıkla (ör. 25, 1:30 veya 1:00:00)"; on: bta.has-hover; pressed: bta.pressed; }
                                    bta := TouchArea {
                                        mouse-cursor: MouseCursor.text;
                                        clicked => { bt.focus-in(); }
                                    }
                                    bt := Input {
                                        x: 4px;
                                        width: parent.width - 8px;
                                        font-size: 40px;
                                        font-weight: 600;
                                        align: center;
                                        // while it only shows the time, the even digits below do
                                        ink: self.focused ? Theme.txt : transparent;
                                        changed focused => {
                                            if self.focused {
                                                parent.at-focus = self.text;
                                                self.select-all();
                                            } else {
                                                if self.text != parent.at-focus { Tmr.typed(self.text); }
                                                self.text = Tmr.big;
                                            }
                                        }
                                        accepted => { self.blur(); }
                                        key(e) => {
                                            if e.text == Key.Escape {
                                                self.text = Tmr.big;
                                                parent.at-focus = Tmr.big;
                                                self.blur();
                                            }
                                            reject
                                        }
                                    }
                                    if !bt.focused: Num {
                                        width: parent.width;
                                        height: parent.height;
                                        text: bt.text;
                                        font-size: 40px;
                                        align: 0.5;
                                    }
                                }
                            }
                            Text {
                                text: Tmr.sub;
                                color: Theme.sub;
                                font-size: 12px;
                                horizontal-alignment: center;
                                overflow: elide;
                            }
                        }
                    }
                }
                HorizontalLayout {
                    alignment: center;
                    spacing: 10px;
                    VerticalLayout {
                        alignment: center;
                        IconButton { commands: Ic.minus; tooltip: Lang.en ? "−1 min" : "−1 dk"; glyph: 18px; clicked => { Tmr.adjust(-1); } }
                    }
                    RoundBtn { label: Lang.en ? "Start / pause" : "Başlat / duraklat"; playing: Tmr.running; clicked => { Tmr.toggle(); } }
                    VerticalLayout {
                        alignment: center;
                        IconButton { commands: Ic.plus; tooltip: Lang.en ? "+1 min" : "+1 dk"; glyph: 18px; clicked => { Tmr.adjust(1); } }
                    }
                    VerticalLayout {
                        alignment: center;
                        IconButton { commands: Ic.undo; tooltip: Lang.en ? "Reset" : "Sıfırla"; glyph: 16px; clicked => { Tmr.reset(); } }
                    }
                }
            }
            VerticalLayout {
                spacing: 6px;
                alignment: start;
                Rectangle { height: 0px; }
                Lb { text: Lang.en ? "PRESETS" : "HAZIR SÜRELER"; }
                Rectangle {
                    height: 2 * 30px + 6px;
                    for m[i] in root.presets: Chip {
                        x: Math.mod(i, 4) * (self.width + 6px);
                        y: Math.floor(i / 4) * 36px;
                        width: (parent.width - 3 * 6px) / 4;
                        height: 30px;
                        font-size: 12.5px;
                        text: m + (Lang.en ? " min" : " dk");
                        on: Tmr.preset == m;
                        clicked => { Tmr.preset-set(m); }
                    }
                }
                Rectangle { height: 0px; }
                Lb { text: Lang.en ? "LABEL" : "ETİKET"; }
                tl := Field {
                    placeholder: Lang.en ? "Such as Brew the tea" : "Ör. Çay demlensin";
                    init => { self.text = Tmr.label; }
                    edited(t) => { self.text = Tmr.label-edited(t); }
                }
                Rectangle { height: 0px; }
                Lb { text: Lang.en ? "OPTIONS" : "SEÇENEKLER"; }
                SwitchLine { min-height: 28px; text: Lang.en ? "Play a sound at the end" : "Bitince ses çal"; on: Tmr.sound; toggled => { Tmr.opt(0); } }
                SwitchLine { min-height: 28px; text: Lang.en ? "Show a notification" : "Bildirim göster"; on: Tmr.notify; toggled => { Tmr.opt(1); } }
                SwitchLine { min-height: 28px; text: Lang.en ? "Start again at the end" : "Bitince yeniden başlat"; on: Tmr.repeat; toggled => { Tmr.opt(2); } }
            }
        }
    }

    // vStopwatch: the running time, controls and the laps.
    component StopwatchPage inherits Rectangle {
        HorizontalLayout {
            spacing: 22px;
            VerticalLayout {
                width: 250px;
                alignment: center;
                spacing: 14px;
                Num {
                    text: Tmr.sw-time;
                    font-size: 46px;
                    align: 0.5;
                }
                HorizontalLayout {
                    alignment: center;
                    spacing: 10px;
                    VerticalLayout {
                        alignment: center;
                        IconButton { commands: Ic.undo; tooltip: Lang.en ? "Reset" : "Sıfırla"; glyph: 16px; clicked => { Tmr.sw-reset(); } }
                    }
                    RoundBtn { label: Lang.en ? "Start / stop" : "Başlat / durdur"; playing: Tmr.sw-running; clicked => { Tmr.sw-toggle(); } }
                    VerticalLayout {
                        alignment: center;
                        Btn { text: Lang.en ? "Lap" : "Tur"; icon: Ic.flag; enabled: Tmr.sw-running; clicked => { Tmr.sw-lap(); } }
                    }
                }
            }
            VerticalLayout {
                spacing: 6px;
                Lb { text: Lang.en ? "LAPS" : "TURLAR"; }
                if Tmr.laps.length == 0: Text {
                    text: Lang.en ? "Press “Lap” to keep a split time" : "Ara süre kaydetmek için “Tur”a bas";
                    color: Theme.dim;
                    font-size: 12.5px;
                }
                if Tmr.laps.length == 0: Rectangle { vertical-stretch: 1; }
                if Tmr.laps.length > 0: laps := Scroller {
                    vertical-stretch: 1;
                    content-height: lc.preferred-height;
                    lc := VerticalLayout {
                        width: laps.width - 4px;
                        spacing: 2px;
                        for l in Tmr.laps: Rectangle {
                            opacity: laps.soft(self.y, self.height);
                            border-radius: 8px;
                            background: Theme.tile;
                            HorizontalLayout {
                                padding-left: 10px;
                                padding-right: 10px;
                                padding-top: 8px;
                                padding-bottom: 8px;
                                spacing: 12px;
                                Text { width: 52px; text: l.n; color: Theme.sub; }
                                Text { text: l.d; color: Theme.dim; horizontal-stretch: 1; }
                                Num { text: l.t; }
                            }
                        }
                    }
                }
            }
        }
    }

    // .qcolors button: a round swatch; the chosen one gets a ring with a gap.
    component QrColor inherits Rectangle {
        in property <string> value;
        in property <string> name;
        in property <brush> fill;
        in property <bool> on;
        callback clicked();
        width: 22px;
        height: 22px;
        accessible-role: button;
        accessible-label: root.name;
        property <float> s: touch.has-hover ? 1.12 : 1;
        animate s { duration: Theme.d-follow; easing: Ease.follow; }
        if root.on: Rectangle {
            x: -4px;
            y: -4px;
            width: 30px;
            height: 30px;
            border-radius: 15px;
            border-width: 2px;
            border-color: Theme.txt;
        }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.width / 2;
            background: root.fill;
            border-width: Theme.hair;
            border-color: #ffffff26;
        }
        if keys.has-focus: FocusRing { radius: 11px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: parent.width; height: parent.height; text: root.name; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    struct QrChoice { v: string, l: string }

    // A row of .qchips for one option.
    component QrChips inherits Rectangle {
        in property <[QrChoice]> list;
        in property <string> key;
        in property <string> cur;
        height: 28px;
        for c[i] in root.list: Chip {
            x: i * (self.width + 5px);
            width: (parent.width - (root.list.length - 1) * 5px) / root.list.length;
            text: c.l;
            on: root.cur == c.v;
            clicked => { Qr.set(root.key, c.v); }
        }
    }

    // A colour of the code.
    component QrSpot inherits VerticalLayout {
        in property <string> value;
        in property <string> name;
        in property <brush> fill;
        alignment: center;
        QrColor { fill: root.fill; name: root.name; on: Qr.color == root.value; clicked => { Qr.set("color", root.value); } }
    }

    component QrLook inherits VerticalLayout {
        in property <string> name;
        spacing: 5px;
        Text { text: root.name; color: Theme.sub; font-size: 12px; font-weight: 600; }
        @children
    }

    component QrRule inherits Rectangle {
        height: Theme.hair;
        Rectangle { x: 14px; width: parent.width - 28px; background: Theme.faint; }
    }

    // What the code is to hold: a link, a Wi-Fi network, a contact, any text.
    component QrKind inherits Rectangle {
        in property <string> d;
        in property <string> text;
        in property <bool> on;
        callback clicked();
        border-radius: Theme.r-row;
        background: root.on ? Theme.key-h : touch.has-hover ? Theme.tile-h : Theme.tile;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        accessible-role: tab;
        accessible-label: root.text;
        accessible-item-selected: root.on;
        accessible-action-default => { root.clicked(); }
        Icon { y: 11px; width: 17px; height: 17px; d: root.d; tint: root.on ? Theme.txt : Theme.sub; }
        Text {
            y: 33px;
            width: parent.width;
            text: root.text;
            color: root.on ? Theme.txt : Theme.sub;
            font-size: 12px;
            font-weight: root.on ? 600 : 400;
            horizontal-alignment: center;
        }
        if keys.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // One named line of the card: "Ağ adı", "Parola", "Telefon".
    component QrLine inherits Rectangle {
        in property <string> label;
        in property <string> hint;
        in property <int> i;
        // a password: dots until the eye is clicked
        in property <bool> secret;
        in property <bool> first;
        in property <bool> ready;
        property <bool> shown;
        changed ready => { if self.ready && self.first { inp.focus(); } }
        height: 44px;
        TouchArea {
            mouse-cursor: MouseCursor.text;
            clicked => { inp.focus(); }
        }
        // 3px off the edges: a repaint of these must not reach the pixel row of the line between
        // two rows, which would not be drawn again.
        Text { x: 14px; y: 3px; height: parent.height - 6px; text: root.label; color: inp.has-focus ? Theme.ink : Theme.sub; font-size: 13px; vertical-alignment: center; }
        Rectangle {
            x: 92px;
            y: 3px;
            width: parent.width - self.x - (root.secret ? 40px : 14px);
            height: parent.height - 6px;
            clip: true;
            if inp.text == "" && inp.preedit-text == "": Text {
                width: parent.width;
                height: parent.height;
                text: root.hint;
                color: Theme.dim;
                font-size: 13px;
                horizontal-alignment: right;
                vertical-alignment: center;
            }
            inp := TextInput {
                property <length> scroll: 0;
                x: Math.min(0px, Math.max(self.scroll, parent.width - self.width));
                width: Math.max(parent.width, self.preferred-width + 2px);
                height: parent.height;
                color: Theme.txt;
                font-size: 13px;
                horizontal-alignment: right;
                vertical-alignment: center;
                input-type: root.secret && !root.shown ? InputType.password : InputType.text;
                selection-background-color: Theme.accent.with-alpha(0.4);
                selection-foreground-color: Theme.txt;
                accessible-label: root.label;
                init => {
                    self.text = Qr.fields[root.i];
                    if root.ready && root.first { self.focus(); }
                }
                edited => { Qr.field-edited(root.i, self.text); }
                changed has-focus => { Keyb.typing(self.has-focus); }
                cursor-position-changed(p) => {
                    if p.x + self.scroll < 0 {
                        self.scroll = -p.x;
                    } else if p.x + self.scroll > parent.width - 2px {
                        self.scroll = parent.width - 2px - p.x;
                    }
                }
            }
        }
        if root.secret: IconButton {
            x: parent.width - 36px;
            y: 8px;
            width: 28px;
            height: 28px;
            commands: root.shown ? "M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8zM15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0" : "M17.9 17.9A10 10 0 0 1 12 20C5 20 1 12 1 12a18 18 0 0 1 5-5.9M9.9 4.2A9 9 0 0 1 12 4c7 0 11 8 11 8a18 18 0 0 1-2.2 3.2M1 1l22 22";
            glyph: 15px;
            tooltip: root.shown ? (Lang.en ? "Hide the password" : "Parolayı gizle") : (Lang.en ? "Show the password" : "Parolayı göster");
            clicked => { root.shown = !root.shown; }
        }
    }

    // The whole card as one field, for a link or a text.
    component QrArea inherits Rectangle {
        in property <string> hint;
        in property <int> i;
        in property <bool> ready;
        property <int> load: Qr.load;
        changed load => { ed.text = Qr.fields[root.i]; }
        changed ready => { if self.ready { ed.focus(); } }
        TouchArea {
            mouse-cursor: MouseCursor.text;
            clicked => { ed.focus(); }
        }
        fl := Scroller {
            x: 14px;
            y: 12px;
            width: parent.width - 20px;
            height: parent.height - 12px - 40px;
            content-height: Math.max(self.height, ed.preferred-height);
            if ed.text == "" && ed.preedit-text == "": Text {
                y: 0;
                width: parent.width - 8px;
                text: root.hint;
                color: Theme.dim;
                font-size: 13px;
                wrap: word-wrap;
            }
            ed := TextInput {
                width: parent.width - 8px;
                height: Math.max(fl.height, self.preferred-height);
                single-line: false;
                wrap: char-wrap;
                color: Theme.txt;
                font-size: 13px;
                accessible-label: root.hint;
                selection-background-color: Theme.accent.with-alpha(0.4);
                selection-foreground-color: Theme.txt;
                init => {
                    self.text = Qr.fields[root.i];
                    if root.ready { self.focus(); }
                }
                changed has-focus => { Keyb.typing(self.has-focus); }
                edited => { Qr.field-edited(root.i, self.text); }
                cursor-position-changed(p) => {
                    if p.y + fl.content-y < 0 {
                        fl.content-y = -p.y;
                    } else if p.y + 20px + fl.content-y > fl.height {
                        fl.content-y = Math.min(0px, fl.height - p.y - 20px);
                    }
                }
            }
        }
        Btn {
            x: 8px;
            y: parent.height - 36px;
            width: self.preferred-width;
            height: 28px;
            radius: 14px;
            weight: 500;
            icon: Ic.clip;
            icon-size: 13px;
            text: Lang.en ? "Paste" : "Yapıştır";
            clicked => { Qr.paste(); }
        }
    }

    // vQr: what to share and how it looks on the left, the code on the right.
    component QrPage inherits Rectangle {
        property <bool> ready;
        // The looks take the place of the fields.
        property <bool> looks;
        property <length> side: 296px;
        property <length> left: root.width - root.side - 14px;
        // setTimeout(() => txt.focus(), 300)
        Timer {
            interval: 300ms;
            running: !root.ready;
            triggered => { root.ready = true; }
        }
        if !root.looks: HorizontalLayout {
            x: 0;
            y: 0;
            width: root.left;
            height: 58px;
            spacing: 8px;
            QrKind { horizontal-stretch: 1; d: RemIc.link; text: Lang.en ? "Link" : "Bağlantı"; on: Qr.kind == 0; clicked => { Qr.choose(0); } }
            QrKind { horizontal-stretch: 1; d: "M5 12.55a11 11 0 0 1 14.08 0M1.42 9a16 16 0 0 1 21.16 0M8.53 16.11a6 6 0 0 1 6.95 0M12 20h.01"; text: "Wi-Fi"; on: Qr.kind == 1; clicked => { Qr.choose(1); } }
            QrKind { horizontal-stretch: 1; d: "M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M16 7a4 4 0 1 1-8 0a4 4 0 1 1 8 0"; text: Lang.en ? "Contact" : "Kişi"; on: Qr.kind == 2; clicked => { Qr.choose(2); } }
            QrKind { horizontal-stretch: 1; d: "M5 7V5h14v2M9 19h6M12 5v14"; text: Lang.en ? "Text" : "Metin"; on: Qr.kind == 3; clicked => { Qr.choose(3); } }
        }
        if !root.looks: Rectangle {
            x: 0;
            y: 66px;
            width: root.left;
            height: parent.height - 66px - 86px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            if Qr.kind == 0: QrArea { i: 0; ready: root.ready; hint: Lang.en ? "Paste or type a link" : "Bir bağlantı yapıştır ya da yaz"; }
            if Qr.kind == 3: QrArea { i: 6; ready: root.ready; hint: Lang.en ? "Any text" : "Herhangi bir metin"; }
            if Qr.kind == 1: VerticalLayout {
                alignment: start;
                QrLine { i: 1; first: true; ready: root.ready; label: Lang.en ? "Network" : "Ağ adı"; }
                QrRule {}
                QrLine { i: 2; secret: true; ready: root.ready; label: Lang.en ? "Password" : "Parola"; hint: Lang.en ? "none" : "yoksa boş bırak"; }
                QrRule {}
                Text {
                    x: 14px;
                    height: 50px;
                    width: root.left - 28px;
                    text: Lang.en ? "Whoever scans it with the phone's camera joins without typing the password." : "Telefonun kamerasıyla okutan, parolayı yazmadan bağlanır.";
                    color: Theme.sub;
                    font-size: 12px;
                    wrap: word-wrap;
                    vertical-alignment: center;
                }
            }
            if Qr.kind == 2: VerticalLayout {
                alignment: start;
                QrLine { i: 3; first: true; ready: root.ready; label: Lang.en ? "Name" : "Ad soyad"; }
                QrRule {}
                QrLine { i: 4; ready: root.ready; label: Lang.en ? "Phone" : "Telefon"; }
                QrRule {}
                QrLine { i: 5; ready: root.ready; label: Lang.en ? "Email" : "E-posta"; }
            }
        }
        if root.looks: VerticalLayout {
            x: 0;
            y: 0;
            width: root.left;
            height: parent.height - 86px;
            alignment: space-between;
            QrLook { name: Lang.en ? "Pattern" : "Desen"; QrChips { key: "style"; cur: Qr.style;
                list: [{ v: "dots", l: Lang.en ? "Dots" : "Nokta" }, { v: "liquid", l: Lang.en ? "Liquid" : "Akışkan" }, { v: "lines", l: Lang.en ? "Lines" : "Çizgi" },
                    { v: "rounded", l: Lang.en ? "Round" : "Yuvarlak" }, { v: "square", l: Lang.en ? "Square" : "Kare" }]; } }
            QrLook { name: Lang.en ? "Corners" : "Köşeler"; QrChips { key: "corners"; cur: Qr.corners;
                list: [{ v: "round", l: Lang.en ? "Round" : "Yuvarlak" }, { v: "circle", l: Lang.en ? "Circle" : "Daire" }, { v: "leaf", l: Lang.en ? "Leaf" : "Yaprak" },
                    { v: "square", l: Lang.en ? "Square" : "Kare" }]; } }
            QrLook { name: Lang.en ? "Background" : "Arka plan"; QrChips { key: "bg"; cur: Qr.bg;
                list: [{ v: "white", l: Lang.en ? "White" : "Beyaz" }, { v: "cream", l: Lang.en ? "Cream" : "Krem" }, { v: "night", l: Lang.en ? "Night" : "Gece" },
                    { v: "clear", l: Lang.en ? "Clear" : "Şeffaf" }]; } }
            QrLook { name: Lang.en ? "Label" : "Alt yazı"; Field {
                height: 30px;
                placeholder: Lang.en ? "such as Scan to visit" : "ör. Ziyaret için okut";
                init => { self.text = Qr.label; }
                edited(t) => { self.text = Qr.label-edited(t); }
            } }
        }
        HorizontalLayout {
            x: 4px;
            y: root.height - 78px;
            width: root.left - 4px;
            height: 34px;
            spacing: 15px;
            QrSpot { value: "#111111"; fill: #111111; name: Lang.en ? "Black" : "Siyah"; }
            QrSpot { value: "#e8710a"; fill: #e8710a; name: Lang.en ? "Orange" : "Turuncu"; }
            QrSpot { value: "#a11cbf"; fill: #a11cbf; name: Lang.en ? "Purple" : "Mor"; }
            QrSpot { value: "#1e88e5"; fill: rgb(30, 136, 229); name: Lang.en ? "Blue" : "Mavi"; }
            QrSpot { value: "#0f9d58"; fill: #0f9d58; name: Lang.en ? "Green" : "Yeşil"; }
            QrSpot { value: "grad"; fill: @linear-gradient(135deg, #e2620c 0%, #c41e3a 100%); name: Lang.en ? "Sunset" : "Gün batımı"; }
            Rectangle { horizontal-stretch: 1; }
            VerticalLayout {
                alignment: center;
                IconButton {
                    commands: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6";
                    glyph: 16px;
                    tooltip: root.looks ? (Lang.en ? "Back to the content" : "İçeriğe dön") : (Lang.en ? "Pattern, corners, background" : "Desen, köşeler, arka plan");
                    on: root.looks;
                    on-color: Theme.ink;
                    clicked => { root.looks = !root.looks; }
                }
            }
        }
        HorizontalLayout {
            x: 0;
            y: root.height - 34px;
            width: root.left;
            height: 34px;
            spacing: 8px;
            Btn { horizontal-stretch: 1; primary: true; icon: Ic.copy; text: Lang.en ? "Copy" : "Kopyala"; enabled: Qr.state == 1; clicked => { Qr.copy(); } }
            Btn { horizontal-stretch: 1; icon: Ic.down; text: root.looks ? "PNG" : Lang.en ? "Save" : "Kaydet"; enabled: Qr.state == 1; clicked => { Qr.save-png(); } }
            if root.looks: Btn { horizontal-stretch: 1; icon: Ic.down; text: "SVG"; enabled: Qr.state == 1; clicked => { Qr.save-svg(); } }
        }
        Rectangle {
            x: parent.width - root.side;
            y: 0;
            width: root.side;
            height: parent.height;
            border-radius: Theme.r-card;
            background: Qr.state == 1 && !Qr.clear ? transparent : Theme.tile;
            clip: true;
            // its own ground is rounded already; a label below makes it taller than wide
            if Qr.state == 1: Image {
                property <length> w: Math.min(parent.width, parent.height / Qr.aspect);
                width: self.w;
                height: self.w * Qr.aspect;
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                source: Qr.img;
                image-fit: contain;
                accessible-role: image;
                accessible-label: Lang.en ? "The QR code" : "QR kod";
            }
            if Qr.state != 1: VerticalLayout {
                alignment: center;
                spacing: 10px;
                HorizontalLayout {
                    alignment: center;
                    Icon { width: 30px; height: 30px; d: Qr.state == 2 ? Ic.x : Ic.qr; tint: Theme.dim; }
                }
                HorizontalLayout {
                    alignment: center;
                    Text {
                        width: 220px;
                        text: Qr.state == 2 ? (Lang.en ? "The text is too long for a QR code" : "Metin bir QR kod için çok uzun")
                            : Qr.kind == 1 ? (Lang.en ? "Type the network's name" : "Ağın adını yaz, kod burada belirir")
                            : Qr.kind == 2 ? (Lang.en ? "Type a name or a number" : "Bir ad ya da numara yaz, kod burada belirir")
                            : (Lang.en ? "The code appears here as you type" : "Yazdıkça kod burada belirir");
                        color: Theme.sub;
                        font-size: 12.5px;
                        wrap: word-wrap;
                        horizontal-alignment: center;
                    }
                }
            }
        }
    }

    // One line of the weather page's left card.
    component WxFact inherits HorizontalLayout {
        in property <string> name;
        in property <string> value;
        height: 22px;
        Text { text: root.name; color: Theme.sub; font-size: 12px; vertical-alignment: center; }
        Text {
            text: root.value;
            color: Theme.txt;
            font-size: 12px;
            font-weight: 600;
            horizontal-stretch: 1;
            horizontal-alignment: right;
            vertical-alignment: center;
        }
    }

    // The hours of the chosen day: temperatures as a curve, the chance of rain as bars. Dragging
    // over it chooses hours, a click one of them; the line on top sums them up.
    component WxChart inherits Rectangle {
        border-radius: Theme.r-card;
        background: Theme.tile;
        clip: true;
        property <bool> chosen: Wx.from >= 0;
        // weather.rs: CHART_W, CHART_H, CHART_PAD
        property <length> pad: self.width * 20 / 444;
        property <length> step: (self.width - 2 * self.pad) / Math.max(1, Wx.count - 1);
        property <length> plot-y: 62px;
        property <length> plot-h: 112px;
        pure function at(x: length) -> int {
            return Math.clamp(Math.round((x - root.pad) / root.step), 0, Wx.count - 1);
        }
        pure function px(i: int) -> length { return root.pad + i * root.step; }
        // The other end while dragging, and where the keyboard stands.
        property <int> anchor;
        property <int> cursor;
        function drag(i: int) {
            root.cursor = i;
            Wx.choose(Math.min(root.anchor, i), Math.max(root.anchor, i));
        }

        accessible-role: slider;
        accessible-label: Wx.sum-said;
        accessible-value: root.cursor;
        accessible-value-minimum: 0;
        accessible-value-maximum: Wx.count - 1;
        accessible-value-step: 1;
        accessible-action-increment => { root.anchor = Math.min(root.cursor + 1, Wx.count - 1); root.drag(root.anchor); }
        accessible-action-decrement => { root.anchor = Math.max(root.cursor - 1, 0); root.drag(root.anchor); }

        // the summary
        HorizontalLayout {
            x: 14px;
            y: 6px;
            width: parent.width - 28px;
            height: 30px;
            spacing: 12px;
            Text {
                text: Wx.sum-title;
                color: Theme.txt;
                font-size: 13px;
                font-weight: 600;
                vertical-alignment: center;
            }
            if root.chosen: VerticalLayout {
                alignment: center;
                Image { width: 20px; height: 20px; source: Wx.sum-icon; }
            }
            Text { text: Wx.sum-temp; color: Theme.txt; font-size: 12.5px; vertical-alignment: center; }
            Text {
                text: Wx.sum-rain;
                color: Wx.sum-wet ? (Theme.dark ? #6cb6ff : #1160ad) : Theme.sub;
                font-size: 12.5px;
                font-weight: Wx.sum-wet ? 600 : 400;
                vertical-alignment: center;
            }
            Text {
                text: root.chosen ? Wx.sum-wind : Lang.en ? "drag for a range" : "aralık için sürükle";
                color: root.chosen ? Theme.sub : Theme.dim;
                font-size: root.chosen ? 12.5px : 11.5px;
                horizontal-stretch: 1;
                horizontal-alignment: root.chosen ? left : right;
                vertical-alignment: center;
                overflow: elide;
            }
        }

        // the chosen hours
        Rectangle {
            visible: root.chosen;
            x: root.px(Wx.from) - 10px;
            y: 40px;
            width: (Wx.to - Wx.from) * root.step + 20px;
            height: parent.height - 46px;
            border-radius: Theme.r-row;
            background: Theme.tile-h;
        }
        if root.chosen && Wx.to > Wx.from: Rectangle {
            property <length> w: (Wx.to - Wx.from) * root.step + 20px;
            x: root.px(Wx.from) - 10px;
            y: root.plot-y + 30px;
            width: self.w;
            height: 18px;
            Rectangle { x: 3px; width: 3px; border-radius: 1.5px; background: Theme.sub-solid; }
            Rectangle { x: parent.width - 6px; width: 3px; border-radius: 1.5px; background: Theme.sub-solid; }
        }

        // Another day fades in.
        property <int> day: Wx.day;
        property <bool> shown: true;
        property <float> seen;
        property <float> k: root.shown ? 1 : 0;
        animate k { duration: root.shown ? Theme.d-follow : 0ms; easing: Ease.touch; }
        changed day => {
            root.shown = false;
            // read at 0 before it is sent off, or the change would not animate
            root.seen = root.k;
            root.shown = true;
        }
        Rectangle {
            opacity: root.k;
            for h in Wx.hours: Rectangle {
                x: root.px(h.i) - 20px;
                y: 0;
                width: 40px;
                if h.midnight: Rectangle {
                    x: 20px;
                    y: 44px;
                    width: 1px;
                    height: root.height - 74px;
                    background: Theme.faint;
                }
                Text {
                    y: root.plot-y + h.y * root.plot-h - 22px;
                    width: 40px;
                    text: h.temp;
                    color: Theme.txt;
                    font-size: 12.5px;
                    font-weight: 600;
                    horizontal-alignment: center;
                }
                Text {
                    y: root.height - 24px;
                    width: 40px;
                    text: h.time;
                    color: root.chosen && h.i >= Wx.from && h.i <= Wx.to ? Theme.txt : Theme.sub;
                    font-size: 11.5px;
                    horizontal-alignment: center;
                }
            }
            Image {
                x: 0;
                y: root.plot-y;
                width: root.width;
                height: root.plot-h;
                image-fit: fill;
                source: Wx.chart;
            }
        }
        if Wx.count == 0: Text {
            text: Lang.en ? "No hours for this day" : "Bu gün için saatlik tahmin yok";
            color: Theme.sub;
            font-size: 12px;
            horizontal-alignment: center;
            vertical-alignment: center;
        }

        if keys.has-focus: Rectangle {
            border-radius: root.border-radius;
            border-width: 2px;
            border-color: Theme.accent;
        }
        keys := FocusScope {
            focus-on-click: false;
            enabled: Wx.count > 0;
            key-pressed(e) => {
                if e.text == Key.LeftArrow || e.text == Key.RightArrow {
                    root.go(e.text == Key.LeftArrow ? -1 : 1, e.modifiers.shift);
                    return accept;
                }
                reject
            }
        }
        function go(d: int, extend: bool) {
            if !root.chosen {
                root.cursor = 0;
                root.anchor = 0;
            } else {
                root.cursor = Math.clamp(root.cursor + d, 0, Wx.count - 1);
                if !extend { root.anchor = root.cursor; }
            }
            root.drag(root.cursor);
        }
        ta := TouchArea {
            y: 38px;
            height: parent.height - 38px;
            enabled: Wx.count > 0;
            mouse-cursor: MouseCursor.pointer;
            // The click may be one on the only chosen hour: that lets go of it.
            property <bool> again;
            // A click is not quite still: hours are chosen from a real movement on.
            property <bool> moving;
            pointer-event(e) => {
                if e.button != PointerEventButton.left { return; }
                if e.kind == PointerEventKind.down {
                    let i = root.at(self.mouse-x);
                    self.moving = false;
                    let wide = root.chosen && Wx.to > Wx.from;
                    self.again = Wx.from == i && Wx.to == i;
                    // An end of the range is a handle.
                    root.anchor = wide && Math.abs((self.mouse-x - root.px(Wx.from)) / 1px) <= 10 ? Wx.to
                        : wide && Math.abs((self.mouse-x - root.px(Wx.to)) / 1px) <= 10 ? Wx.from : i;
                    root.drag(i);
                } else if e.kind == PointerEventKind.up && self.again && Wx.from == Wx.to {
                    Wx.choose(-1, -1);
                }
            }
            moved => {
                if Math.abs((self.mouse-x - self.pressed-x) / 1px) > 5 {
                    self.moving = true;
                }
                if self.pressed && self.moving && root.at(self.mouse-x) != root.cursor {
                    root.drag(root.at(self.mouse-x));
                }
            }
        }
    }

    // vWeather: now on the left; the hours and the days on the right.
    component WeatherPage inherits Rectangle {
        if Wx.state != 2: VerticalLayout {
            alignment: center;
            spacing: 6px;
            HorizontalLayout {
                alignment: center;
                Image { width: 40px; height: 40px; source: Wx.icon; }
            }
            Text {
                text: Wx.state == 1 ? Wx.msg : (Lang.en ? "Loading…" : "Yükleniyor…");
                color: Theme.sub;
                font-size: 12px;
                horizontal-alignment: center;
            }
        }
        if Wx.state == 2: HorizontalLayout {
            spacing: 8px;
            // .wxnow
            Rectangle {
                width: 152px;
                border-radius: Theme.r-card;
                background: Theme.tile;
                VerticalLayout {
                    alignment: center;
                    padding-left: 14px;
                    padding-right: 14px;
                    HorizontalLayout {
                        alignment: center;
                        Image { width: 66px; height: 66px; source: Wx.icon; }
                    }
                    Text {
                        height: 52px;
                        text: Wx.temp;
                        color: Theme.txt;
                        font-size: 44px;
                        font-weight: 600;
                        letter-spacing: -1.2px;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                    Text {
                        text: Wx.cond;
                        color: Theme.txt;
                        font-size: 13.5px;
                        font-weight: 600;
                        horizontal-alignment: center;
                        wrap: word-wrap;
                    }
                    if Wx.old != "": Text {
                        text: Wx.old;
                        color: Theme.warn;
                        font-size: 11.5px;
                        horizontal-alignment: center;
                        wrap: word-wrap;
                    }
                    Rectangle { height: 14px; }
                    WxFact { name: Lang.en ? "Feels like" : "Hissedilen"; value: Wx.feels; }
                    WxFact { name: Lang.en ? "Humidity" : "Nem"; value: Wx.hum; }
                    WxFact { name: Lang.en ? "Wind" : "Rüzgâr"; value: Wx.wind; }
                }
            }
            VerticalLayout {
                horizontal-stretch: 1;
                spacing: 8px;
                WxChart { vertical-stretch: 1; }
                // the days
                strip := Rectangle {
                    height: 82px;
                    border-radius: Theme.r-card;
                    background: Theme.tile;
                    property <length> cell: (self.width - 10px) / Math.max(1, Wx.days.length);
                    dh := Glide { border-radius: Theme.r-row; }
                    Rectangle {
                        x: 5px + Wx.day * strip.cell;
                        y: 5px;
                        width: strip.cell;
                        height: parent.height - 10px;
                        border-radius: Theme.r-row;
                        background: Theme.tile-a;
                        animate x { duration: Theme.d-follow; easing: Ease.follow; }
                    }
                    for d[i] in Wx.days: Rectangle {
                        x: 5px + i * strip.cell;
                        y: 5px;
                        width: strip.cell;
                        height: parent.height - 10px;
                        accessible-role: tab;
                        accessible-label: d.said;
                        accessible-item-selected: i == Wx.day;
                        accessible-action-default => { Wx.pick-day(i); }
                        Text {
                            y: 6px;
                            width: parent.width;
                            text: d.name;
                            color: Theme.txt;
                            font-size: 12.5px;
                            font-weight: 600;
                            horizontal-alignment: center;
                        }
                        HorizontalLayout {
                            y: 24px;
                            width: parent.width;
                            height: 24px;
                            alignment: center;
                            spacing: 3px;
                            VerticalLayout {
                                alignment: center;
                                Image { width: 22px; height: 22px; source: d.icon; }
                            }
                            if d.rain != "": Text {
                                text: d.rain;
                                color: Theme.dark ? #6cb6ff : #1160ad;
                                font-size: 11.5px;
                                font-weight: 600;
                                vertical-alignment: center;
                            }
                        }
                        HorizontalLayout {
                            y: 49px;
                            width: parent.width;
                            height: 18px;
                            alignment: center;
                            spacing: 5px;
                            Text { text: d.hi; color: Theme.txt; font-size: 12.5px; vertical-alignment: center; }
                            Text { text: d.lo; color: Theme.sub; font-size: 12.5px; vertical-alignment: center; }
                        }
                        if dk.has-focus: FocusRing { x: 2px; y: 2px; radius: Theme.r-row - 6px; w: parent.width - 12px; h: parent.height - 12px; }
                        dk := FocusScope {
                            focus-on-click: false;
                            key-pressed(e) => {
                                if e.text == Key.Return || e.text == " " {
                                    Wx.pick-day(i);
                                    return accept;
                                }
                                reject
                            }
                        }
                        TouchArea {
                            changed has-hover => { dh.hover(i, self.has-hover, parent.x, parent.y, parent.width, parent.height); }
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Wx.pick-day(i); }
                        }
                    }
                }
            }
        }
        // The city search under the header's field; a click beside it closes it.
        if Wx.searching: TouchArea {
            clicked => { Wx.stop-search(); }
        }
        if Wx.searching && Wx.res != 0: Rectangle {
            x: parent.width - self.width - 36px;
            y: 0;
            width: 230px;
            height: list.preferred-height;
            border-radius: Theme.r-menu;
            background: Theme.panel-2;
            border-width: Theme.hair;
            border-color: Theme.rim;
            drop-shadow-offset-y: 6px;
            drop-shadow-blur: 16px;
            drop-shadow-color: Theme.shade(#00000059);
            // What is under it must not get the clicks.
            TouchArea { }
            hl := Glide { border-radius: Theme.r-field; }
            list := VerticalLayout {
                padding: 4px;
                for p[i] in Wx.places: Rectangle {
                    accessible-role: button;
                    accessible-label: p.name + ", " + p.sub;
                    accessible-action-default => { Wx.pick(i); }
                    VerticalLayout {
                        padding-left: 10px;
                        padding-right: 10px;
                        padding-top: 5px;
                        padding-bottom: 5px;
                        Text { text: p.name; color: Theme.txt; font-weight: 600; overflow: elide; }
                        Text { text: p.sub; color: Theme.sub; font-size: 11.5px; overflow: elide; }
                    }
                    pt := TouchArea {
                        changed has-hover => { hl.hover(i, self.has-hover, parent.x, parent.y, parent.width, parent.height); }
                        mouse-cursor: MouseCursor.pointer;
                        clicked => { Wx.pick(i); }
                    }
                }
                if Wx.res >= 2: VerticalLayout {
                    padding: 8px;
                    Text {
                        text: Wx.res == 2 ? (Lang.en ? "Not found" : "Bulunamadı") : (Lang.en ? "The search failed" : "Arama yapılamadı");
                        color: Theme.sub;
                        font-size: 12px;
                    }
                }
            }
        }
    }

    // One of the day's rates. A click asks for it in the field.
    component FxDayRow inherits Rectangle {
        in property <FxDay> d;
        height: 48px;
        border-radius: Theme.r-row;
        background: touch.has-hover ? Theme.tile-h : transparent;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        accessible-role: button;
        accessible-label: root.d.name + ", " + root.d.value;
        accessible-description: root.d.way == 0 ? root.d.change
            : root.d.way > 0 ? (Lang.en ? "up " : "yükseldi ") + root.d.change : (Lang.en ? "down " : "düştü ") + root.d.change;
        accessible-action-default => { Fx.say(root.d.q); }
        property <color> tone: root.d.code == "USD" ? Theme.ok : root.d.code == "EUR" ? Theme.ink
            : root.d.code == "GAU" ? Theme.warn : #a855f7;
        Bloom { width: parent.width; height: parent.height; border-radius: Theme.r-row; pressed: touch.pressed; px: touch.pressed-x; py: touch.pressed-y; }
        Rectangle {
            x: 10px;
            y: 9px;
            width: 30px;
            height: 30px;
            border-radius: 15px;
            background: root.tone.with-alpha(0.18);
            Text {
                text: root.d.code == "USD" ? "$" : root.d.code == "EUR" ? "€" : root.d.code == "GBP" ? "£" : root.d.code == "GAU" ? "Au" : "Fr";
                color: root.tone;
                font-size: root.d.code == "GAU" || root.d.code == "CHF" ? 12px : 14px;
                font-weight: 600;
            }
        }
        Text {
            x: 50px;
            y: root.d.change == "" ? 14px : 5px;
            height: 20px;
            text: root.d.name;
            color: Theme.txt;
            font-size: 13px;
            font-weight: 600;
            vertical-alignment: center;
        }
        if root.d.change != "": Rectangle {
            x: 50px;
            y: 25px;
            height: 16px;
            width: 110px;
            if root.d.way != 0: Path {
                x: 0;
                y: 4px;
                width: 8px;
                height: 7px;
                viewbox-width: 8;
                viewbox-height: 7;
                commands: root.d.way > 0 ? "M4 0L8 7H0Z" : "M0 0H8L4 7Z";
                fill: root.d.way > 0 ? Theme.ok : Theme.err;
            }
            Text {
                x: root.d.way != 0 ? 12px : 0px;
                height: parent.height;
                text: root.d.change;
                color: root.d.way > 0 ? Theme.ok : root.d.way < 0 ? Theme.err : Theme.sub;
                font-size: 11.5px;
                vertical-alignment: center;
            }
        }
        Text {
            x: parent.width - self.width - 12px;
            height: parent.height;
            text: root.d.value;
            color: Theme.txt;
            font-size: 14px;
            font-weight: 600;
            vertical-alignment: center;
        }
        if keys.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        // The price of an ounce on the exchanges, not what a shop asks.
        if root.d.code == "GAU": Tipper {
            width: root.width;
            height: root.height;
            text: Lang.en ? "From the world price of an ounce" : "Dünya ons fiyatından; kuyumcuda farklı olabilir";
            on: touch.has-hover;
            pressed: touch.pressed;
        }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    Fx.say(root.d.q);
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { Fx.say(root.d.q); }
        }
    }

    // vFx: say it in a line, read it large; the day's rates beside it.
    component FxPage inherits Rectangle {
        // setTimeout(() => inp.focus(), 300)
        property <bool> arm: true;
        property <int> load: Fx.load;
        changed load => {
            inp.text = Fx.q;
            inp.focus-in();
        }
        Timer {
            interval: 300ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                inp.focus-in();
            }
        }
        Rectangle {
            y: 0;
            height: 42px;
            border-radius: Theme.r-field;
            background: Theme.well;
            border-width: inp.focused ? 1.5px : Theme.hair;
            border-color: inp.focused ? Theme.accent : Theme.panel-line;
            animate border-color { duration: Theme.d-touch; easing: Ease.touch; }
            TouchArea {
                mouse-cursor: MouseCursor.text;
                clicked => { inp.focus-in(); }
            }
            Icon { x: 15px; y: 13px; width: 16px; height: 16px; d: Ic6.search; tint: Theme.dim; }
            inp := Input {
                x: 42px;
                width: parent.width - self.x - 14px;
                height: parent.height;
                font-size: 15px;
                placeholder: Lang.en ? "100 usd to eur" : "100 dolar kaç tl";
                init => { self.text = Fx.q; }
                edited(t) => { Fx.edited(t); }
                // Enter copies the rounded number.
                accepted => { Fx.enter(); }
            }
        }
        Rectangle {
            x: 0;
            y: 50px;
            width: (parent.width - 8px) / 2;
            height: parent.height - 50px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            if Fx.out == "" && Fx.note == "": VerticalLayout {
                padding: 16px;
                spacing: 8px;
                alignment: start;
                Text { text: Lang.en ? "Ask in your own words" : "Aklından geçtiği gibi yaz"; color: Theme.txt; font-size: 13.5px; font-weight: 600; }
                Rectangle { height: 2px; }
                for t in Lang.en ? ["250 usd to eur", "40 pounds to usd", "5 gold to usd"] : ["250 dolar kaç tl", "1500 tl kaç euro", "5 gram altın kaç tl"]: HorizontalLayout {
                    alignment: start;
                    Btn { width: self.preferred-width; height: 30px; radius: 15px; weight: 500; text: t; clicked => { Fx.say(t); } }
                }
            }
            if Fx.note != "": Text {
                x: 16px;
                width: parent.width - 32px;
                height: parent.height;
                text: Fx.note;
                color: Theme.sub;
                font-size: 13px;
                wrap: word-wrap;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
            if Fx.out != "": Rectangle {
                Text {
                    x: 18px;
                    y: 18px;
                    width: parent.width - 36px;
                    text: Fx.asked;
                    color: Theme.sub;
                    font-size: 13px;
                    overflow: elide;
                }
                out := Text {
                    x: 18px;
                    y: 40px;
                    width: parent.width - 36px;
                    height: 44px;
                    text: Fx.out;
                    color: Theme.txt;
                    // as large as its length allows
                    font-size: Fx.out.character-count <= 11 ? 32px : Fx.out.character-count <= 15 ? 24px : 17px;
                    font-weight: 600;
                    vertical-alignment: center;
                    overflow: elide;
                }
                Text {
                    x: 18px;
                    y: 90px;
                    width: parent.width - 36px;
                    text: Fx.rate;
                    color: Theme.sub;
                    font-size: 12.5px;
                    overflow: elide;
                }
                HorizontalLayout {
                    x: 16px;
                    y: parent.height - 46px;
                    width: parent.width - 32px;
                    height: 30px;
                    spacing: 8px;
                    alignment: start;
                    Btn {
                        width: self.preferred-width;
                        height: 30px;
                        radius: 15px;
                        icon: Ic.copy;
                        icon-size: 13px;
                        text: Lang.en ? "Copy" : "Kopyala";
                        clicked => { Fx.copy(); }
                    }
                    if Fx.rate != "": Btn {
                        width: self.preferred-width;
                        height: 30px;
                        radius: 15px;
                        icon: "M7 4v16M3 8l4-4 4 4M17 20V4M21 16l-4 4-4-4";
                        icon-size: 13px;
                        text: Lang.en ? "Swap" : "Çevir";
                        clicked => { Fx.turn(); }
                    }
                }
            }
        }
        Rectangle {
            x: (parent.width + 8px) / 2;
            y: 50px;
            width: (parent.width - 8px) / 2;
            height: parent.height - 50px;
            border-radius: Theme.r-card;
            background: Theme.tile;
            VerticalLayout {
                padding: 6px;
                spacing: 2px;
                alignment: center;
                for d in Fx.days: FxDayRow { d: d; }
            }
        }
    }


    // ---------- Aşama 5b: translation, media page + lyrics, calendar ----------

    export struct TrLang { code: string, name: string, on: bool }

    // The translation page (vTranslate), filled from Rust.
    export global Tr {
        in property <string> text;
        // Bumped when Rust replaces the text (swap, undo/redo, cut at 800): the field reloads.
        in property <int> gen;
        in property <string> out;
        in property <bool> busy;
        in property <bool> err;
        // the output is the placeholder ("Çeviri burada görünür")
        in property <bool> ph;
        in property <bool> can-copy;
        in property <bool> copied;
        in property <string> count;
        in property <string> foot;
        in property <bool> src-auto;
        in property <string> src-name;
        in property <string> dst-name;
        // language list: 0 hidden, 1 under the source, 2 under the target
        in property <int> menu;
        in property <[TrLang]> langs;
        callback edited(string);
        callback cycle(bool, int);
        callback menu-toggle(bool);
        callback menu-close();
        callback pick(int);
        callback swap();
        callback copy();
        callback undo();
        callback redo();
    }

    // Lyrics on the media page (vMedia .lyr) and the progress under the cover.
    export global Lyr {
        in property <bool> on;
        // the current song has synced lyrics (the mini pill shows the sung line)
        in property <bool> live;
        in property <[string]> lines;
        in property <bool> plain;
        // the line being sung (-1 before the first), and how far into it (0..1)
        in property <int> cur: -1;
        in property <float> p;
        in property <string> a;
        in property <string> b;
        in property <float> frac;
        callback toggle();
        callback seek-line(int);
        // The bar under the cover: it follows the pointer (0..1, `true` when it is grabbed) and the
        // song moves when it is let go; `step` moves by seconds.
        callback drag(float, bool);
        callback drop();
        callback cancel();
        callback step(int);
    }

    export struct CalCell { day: string, key: string, we: bool, oth: bool, today: bool, sel: bool, ev: bool }
    // `join`: the address of its video call, or empty
    export struct CalRow { time: string, title: string, loc: string, join: string, color: color, accent: bool, from: string, local: bool, id: string }
    export struct CalFeed { name: string, url: string, color: color, stat: string, kind: int }

    // The calendar (vCal) and its sources page (vCalSrc).
    export global Cal {
        // The small calendar tile (.t-day): short weekday ("PZT") and day of the month, set when
        // the panel opens.
        in property <string> tile-wd;
        callback join(string);
        in property <string> tile-day;
        in property <string> month;
        in property <string> year;
        in property <[string]> weeks;
        in property <[CalCell]> cells;
        in property <string> wd;
        in property <string> big;
        in property <string> sub;
        in property <[CalRow]> rows;
        in property <[CalRow]> up;
        in property <string> sync-text;
        in property <bool> syncing;
        // month change: the new dates come in from this side (px); `snap` places them there
        // without animation, then Rust clears it and they glide into place
        in property <length> shift;
        in property <bool> snap;
        // the month that is leaving: drawn where it was while `snap` is set, then sliding the
        // other way (-shift) and fading out; Rust drops it once it is gone
        // where the leaving month slides to (px, the opposite of where the new one comes from)
        in property <length> shift-out;
        in property <string> old-month;
        in property <string> old-year;
        in property <[string]> old-weeks;
        in property <[CalCell]> old-cells;
        // sources page
        in property <bool> win-on;
        in property <string> win-stat;
        // 0 not synced yet, 1 ok, 2 error
        in property <int> win-kind;
        in property <[CalFeed]> feeds;
        in property <int> remind;
        callback month-step(int);
        // Text the entry field starts with, once.
        in-out property <string> draft;
        callback pick(string);
        // false: there is no name in it, so the text stays in the field
        callback add(string) -> bool;
        callback remove(string);
        callback sync();
        callback win-toggle();
        callback feed-remove(int);
        // name, url; returns true when the fields should be cleared
        callback feed-add(string, string) -> bool;
        callback remind-set(int);
    }

    // .lsel button: 34px circle, dim; tile-h and txt on hover, scale .85 while pressed.
    component LselBtn inherits Rectangle {
        in property <string> d;
        in property <string> label;
        callback clicked();
        width: 34px;
        height: 34px;
        accessible-role: button;
        accessible-label: root.label;
        property <float> s: touch.pressed ? 0.85 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.width / 2;
            background: touch.has-hover ? Theme.tile-h : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: 14px * root.s;
            height: 14px * root.s;
            d: root.d;
            tint: touch.has-hover ? Theme.txt : Theme.dim;
        }
        if keys.has-focus: FocusRing { radius: 17px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.label; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .lsel: previous / name (opens the list) / next.
    component LangSel inherits Rectangle {
        in property <bool> dst;
        in property <bool> auto;
        in property <string> name;
        callback cycle(int);
        callback open();
        height: 38px;
        border-radius: 19px;
        background: Theme.tile;
        border-width: root.dst ? 1.5px : Theme.hair;
        border-color: root.dst ? Theme.accent.with-alpha(0.75) : Theme.panel-line;
        HorizontalLayout {
            padding: 2px;
            LselBtn {
                d: "M15 5l-7 7 7 7";
                label: Lang.en ? "Previous language" : "Önceki dil";
                clicked => { root.cycle(-1); }
            }
            Rectangle {
                horizontal-stretch: 1;
                border-radius: 10px;
                background: nt.has-hover ? Theme.tile : transparent;
                animate background { duration: Theme.d-touch; easing: Ease.touch; }
                accessible-role: button;
                accessible-label: root.name;
                HorizontalLayout {
                    alignment: center;
                    if root.auto: Text {
                        text: Lang.en ? "Detect" : "Algıla";
                        color: Theme.sub;
                        font-weight: 500;
                        vertical-alignment: center;
                    }
                    if root.name != "": Text {
                        text: root.auto ? " · " + root.name : root.name;
                        color: Theme.txt;
                        font-weight: 600;
                        vertical-alignment: center;
                        overflow: elide;
                    }
                }
                nt := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { root.open(); }
                }
            }
            LselBtn {
                d: "M9 5l7 7-7 7";
                label: Lang.en ? "Next language" : "Sonraki dil";
                clicked => { root.cycle(1); }
            }
        }
    }

    component TranslatePage inherits Rectangle {
        // setTimeout(() => tin.focus(), 300)
        property <bool> arm: true;
        Timer {
            interval: 300ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                tin.focus();
            }
        }
        property <int> g: Tr.gen;
        changed g => { tin.text = Tr.text; }

        VerticalLayout {
            spacing: 12px;
            // .trbar: source | swap | target
            HorizontalLayout {
                spacing: 10px;
                // equal halves whatever the names' lengths (`.lsel { flex: 1 }`)
                LangSel {
                    width: (parent.width - 36px - 20px) / 2;
                    auto: Tr.src-auto;
                    name: Tr.src-name;
                    cycle(d) => { Tr.cycle(true, d); }
                    open => { Tr.menu-toggle(true); }
                }
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 36px;
                        height: 36px;
                        accessible-role: button;
                        accessible-label: Lang.en ? "Swap the languages" : "Dilleri değiştir";
                        border-radius: 18px;
                        background: sw.has-hover ? Theme.tile-h : Theme.tile;
                        animate background { duration: Theme.d-touch; easing: Ease.touch; }
                        property <float> s: sw.pressed ? 0.9 : 1;
                        animate s { duration: sw.pressed ? Theme.d-press : Theme.d-follow; easing: sw.pressed ? Ease.touch : Ease.follow; }
                        Icon {
                            x: (parent.width - self.width) / 2;
                            y: (parent.height - self.height) / 2;
                            width: 16px * parent.s;
                            height: 16px * parent.s;
                            d: "M7 4 3 8l4 4M3 8h14M17 20l4-4-4-4M21 16H7";
                        }
                        Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Swap the languages" : "Dilleri değiştir"; on: sw.has-hover; pressed: sw.pressed; }
                        sw := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Tr.swap(); }
                        }
                    }
                }
                LangSel {
                    width: (parent.width - 36px - 20px) / 2;
                    dst: true;
                    name: Tr.dst-name;
                    cycle(d) => { Tr.cycle(false, d); }
                    open => { Tr.menu-toggle(false); }
                }
            }
            // .trpanes
            HorizontalLayout {
                vertical-stretch: 1;
                spacing: 12px;
                Rectangle {
                    horizontal-stretch: 1;
                    border-radius: Theme.r-card;
                    background: Theme.tile;
                    TouchArea {
                        mouse-cursor: MouseCursor.text;
                        clicked => { tin.focus(); }
                    }
                    fl := Scroller {
                        x: 16px;
                        y: 14px;
                        width: parent.width - 32px;
                        height: parent.height - 28px - 14px;
                        content-height: Math.max(self.height, tin.preferred-height);
                        if tin.text == "" && tin.preedit-text == "": Text {
                            y: 0;
                            width: parent.width;
                            text: Lang.en ? "Type or paste text to translate" : "Çevrilecek metni yaz veya yapıştır";
                            color: Theme.dim;
                            font-size: 16px;
                            wrap: word-wrap;
                        }
                        tin := TextInput {
                            width: parent.width;
                            height: Math.max(fl.height, self.preferred-height);
                            single-line: false;
                            wrap: word-wrap;
                            color: Theme.txt;
                            font-size: 16px;
                            selection-background-color: Theme.accent.with-alpha(0.4);
                            selection-foreground-color: Theme.txt;
                            init => { self.text = Tr.text; }
                            changed has-focus => { Keyb.typing(self.has-focus); }
                            edited => { Tr.edited(self.text); }
                            cursor-position-changed(p) => {
                                if p.y + fl.content-y < 0 {
                                    fl.content-y = -p.y;
                                } else if p.y + 24px + fl.content-y > fl.height {
                                    fl.content-y = fl.height - p.y - 24px;
                                }
                            }
                            // own undo history, so swaps and pastes can be undone too
                            key-pressed(e) => {
                                if e.modifiers.control && (e.text == "z" || e.text == "Z") {
                                    if e.modifiers.shift { Tr.redo(); } else { Tr.undo(); }
                                    return accept;
                                }
                                if e.modifiers.control && (e.text == "y" || e.text == "Y") {
                                    Tr.redo();
                                    return accept;
                                }
                                reject
                            }
                        }
                    }
                    Text {
                        x: parent.width - self.width - 14px;
                        y: parent.height - self.height - 10px;
                        text: Tr.count;
                        color: Theme.dim;
                        font-size: 11.5px;
                    }
                }
                Rectangle {
                    horizontal-stretch: 1;
                    border-radius: Theme.r-card;
                    background: Theme.tile;
                    Scroller {
                        x: 16px;
                        y: 14px;
                        width: parent.width - 32px;
                        height: parent.height - 28px - 34px;
                        content-height: Math.max(self.height, out.preferred-height);
                        out := Text {
                            y: 0;
                            width: parent.width;
                            vertical-alignment: top;
                            text: Tr.out;
                            wrap: word-wrap;
                            color: Tr.err ? Theme.err : Tr.ph ? Theme.dim : Theme.txt;
                            font-size: Tr.err ? 13.5px : 16px;
                            opacity: Tr.busy ? 0.5 : 1;
                            animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                        }
                    }
                    if Tr.can-copy: Btn {
                        width: self.preferred-width;
                        x: parent.width - self.width - 12px;
                        y: parent.height - self.height - 10px;
                        height: 30px;
                        radius: 15px;
                        text: Tr.copied ? (Lang.en ? "Copied" : "Kopyalandı") : (Lang.en ? "Copy" : "Kopyala");
                        clicked => { Tr.copy(); }
                    }
                }
            }
            Text {
                text: Tr.foot;
                color: Theme.dim;
                font-size: 11.5px;
            }
        }

        // .lmenu: the full list under the name that was clicked; any click elsewhere closes it.
        if Tr.menu != 0: TouchArea {
            clicked => { Tr.menu-close(); }
        }
        if Tr.menu != 0: Rectangle {
            x: Tr.menu == 1 ? 0px : parent.width - self.width;
            y: 44px;
            width: parent.width / 2 - 23px;
            height: Math.min(220px, grid.preferred-height + 12px);
            border-radius: Theme.r-menu;
            background: Theme.panel-1;
            border-width: Theme.hair;
            border-color: Theme.panel-line;
            drop-shadow-offset-y: 8px;
            drop-shadow-blur: 24px;
            drop-shadow-color: Theme.shade(#00000066);
            clip: true;
            list := Scroller {
                x: 6px;
                y: 6px;
                width: parent.width - 12px;
                height: parent.height - 12px;
                content-height: grid.preferred-height;
                grid := Rectangle {
                    width: parent.width;
                    preferred-height: Math.ceil(Tr.langs.length / 2) * 33px;
                    hl := Glide { border-radius: Theme.r-row; }
                    for l[i] in Tr.langs: Rectangle {
                        x: Math.mod(i, 2) * (parent.width + 3px) / 2;
                        y: Math.floor(i / 2) * 33px;
                        width: (parent.width - 3px) / 2;
                        height: 30px;
                        opacity: list.soft(self.y, self.height);
                        accessible-role: button;
                        accessible-label: l.name;
                        Text {
                            x: 10px;
                            width: parent.width - 14px;
                            text: l.name;
                            color: l.on ? Theme.ink : lt.has-hover ? Theme.txt : Theme.sub;
                            font-size: 12.5px;
                            font-weight: l.on ? 600 : 400;
                            vertical-alignment: center;
                            overflow: elide;
                        }
                        lt := TouchArea {
                            changed has-hover => { hl.hover(i, self.has-hover, parent.x, parent.y, parent.width, parent.height); }
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Tr.pick(i); }
                        }
                    }
                }
            }
        }
    }

    // .mleft .mctl .pp: 40px, the text colour with the panel colour on it.
    // .vol on the media page: mute button, slider, value (app.js vMedia). The wheel over it moves
    // it 2 % a notch; arrow keys 1 %.
    component VolRow inherits Rectangle {
        height: 26px;
        property <int> v: Media.vol < 0 ? 0 : Media.vol;
        function set(x: int, done: bool) {
            Media.vol = Math.clamp(x, 0, 100);
            Media.muted = false;
            if done { Media.vol-change(Media.vol); } else { Media.vol-input(Media.vol); }
        }
        TouchArea {
            scroll-event(e) => {
                // Slint reports wheel-up as positive delta-y
                if e.delta-y != 0 {
                    root.set(root.v + (e.delta-y > 0 ? 2 : -2), true);
                }
                accept
            }
        }
        HorizontalLayout {
            spacing: 8px;
            bar := Rectangle {
                horizontal-stretch: 1;
                accessible-role: slider;
                accessible-label: Lang.en ? "Volume" : "Ses";
                accessible-value: root.v;
                accessible-value-minimum: 0;
                accessible-value-maximum: 100;
                accessible-value-step: 1;
                // A thick bar with the mute button in its rounded start: the fill never gets
                // shorter than that, and the values run over the rest.
                property <length> span: self.width - self.height;
                pure function at(x: length) -> int {
                    return Math.round((x - self.height / 2) / self.span * 100);
                }
                ta := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    pointer-event(e) => {
                        if e.kind == PointerEventKind.down && e.button == PointerEventButton.left {
                            root.set(bar.at(self.mouse-x), false);
                        }
                        if e.kind == PointerEventKind.up && e.button == PointerEventButton.left {
                            root.set(bar.at(self.mouse-x), true);
                        }
                    }
                    moved => {
                        if self.pressed {
                            root.set(bar.at(self.mouse-x), false);
                        }
                    }
                }
                Rectangle {
                    border-radius: self.height / 2;
                    background: ta.has-hover ? Theme.key-h : Theme.key;
                    animate background { duration: Theme.d-touch; easing: Ease.touch; }
                    Rectangle {
                        x: 0;
                        width: parent.height + bar.span * (Media.muted ? 0 : root.v) / 100;
                        border-radius: self.height / 2;
                        background: Theme.txt;
                        opacity: Media.muted ? 0.45 : 1;
                        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                    }
                }
                Icon {
                    x: (parent.height - self.width) / 2;
                    y: (parent.height - self.height) / 2;
                    width: 14px;
                    height: 14px;
                    tint: Theme.panel-2;
                    d: Media.muted || root.v == 0 ? "M11 5 6 9H2v6h4l5 4zM22 9l-6 6M16 9l6 6"
                        : root.v < 50 ? "M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7"
                        : "M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14";
                }
                mute := Rectangle {
                    x: 0;
                    width: self.height;
                    accessible-role: button;
                    accessible-label: Lang.en ? "Mute / unmute" : "Sesi kapat / aç";
                    accessible-action-default => { self.flip(); }
                    function flip() {
                        Media.muted = !Media.muted;
                        Media.mute(Media.muted);
                    }
                    Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Mute / unmute" : "Sesi kapat / aç"; on: mt.has-hover || mk.has-focus; pressed: mt.pressed; }
                    if mk.has-focus: FocusRing { radius: mute.height / 2; w: mute.width; h: mute.height; }
                    mk := FocusScope {
                        focus-on-click: false;
                        key-pressed(e) => {
                            if e.text == Key.Return || e.text == " " {
                                mute.flip();
                                return accept;
                            }
                            reject
                        }
                    }
                    mt := TouchArea {
                        mouse-cursor: MouseCursor.pointer;
                        clicked => { mute.flip(); }
                    }
                }
                if keys.has-focus: FocusRing { radius: bar.height / 2; w: bar.width; h: bar.height; }
                keys := FocusScope {
                    focus-on-click: false;
                    key-pressed(e) => {
                        if e.text == Key.RightArrow || e.text == Key.UpArrow {
                            root.set(root.v + 1, true);
                            return accept;
                        }
                        if e.text == Key.LeftArrow || e.text == Key.DownArrow {
                            root.set(root.v - 1, true);
                            return accept;
                        }
                        reject
                    }
                }
            }
            Num {
                width: 24px;
                text: Media.vol < 0 ? "–" : Media.muted ? "0" : root.v;
                align: 1;
                font-size: 11.5px;
                ink: Theme.sub;
            }
        }
    }

    component BigPlay inherits Rectangle {
        callback clicked();
        width: 40px;
        height: 40px;
        accessible-role: button;
        accessible-label: Lang.en ? "Play / pause" : "Oynat / duraklat";
        property <float> s: touch.pressed ? 0.88 : touch.has-hover ? 1.06 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.width / 2;
            background: Theme.txt;
            drop-shadow-offset-y: 6px;
            drop-shadow-blur: 16px;
            drop-shadow-color: #00000059;
        }
        Icon {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: 18px * root.s;
            height: 18px * root.s;
            d: Media.playing ? Ic.pause : "";
            solid: Media.playing ? "" : Ic.play;
            weight: 3;
            tint: Theme.panel-2.with-alpha(1);
        }
        Tipper { width: root.width; height: root.height; text: Lang.en ? "Play / pause" : "Oynat / duraklat"; on: touch.has-hover; pressed: touch.pressed; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // Search field over its results: beside the player on the media page, and alone as the bar of
    // Ctrl+Alt+S.
    // Cover, name, singer and length of a song; the row around it is its user's.
    component SongCell inherits Rectangle {
        in property <SongRow> r;
        in property <bool> timed: true;
        if root.r.has-cover: Image { x: 5px; y: 5px; width: 34px; height: 34px; source: root.r.cover; }
        if !root.r.has-cover: Rectangle { x: 5px; y: 5px; width: 34px; height: 34px; border-radius: 8px; background: Theme.tile; }
        Text {
            x: 49px;
            y: 5px;
            width: parent.width - self.x - 48px;
            height: 18px;
            text: root.r.name;
            color: Theme.txt;
            font-size: 13px;
            vertical-alignment: center;
            overflow: elide;
        }
        Text {
            x: 49px;
            y: 23px;
            width: parent.width - self.x - 48px;
            height: 16px;
            text: root.r.by;
            color: Theme.sub;
            font-size: 12px;
            vertical-alignment: center;
            overflow: elide;
        }
        if root.timed: Text {
            x: parent.width - self.width - 11px;
            height: parent.height;
            text: root.r.len;
            color: Theme.dim;
            font-size: 12px;
            vertical-alignment: center;
        }
    }

    // What plays next in Spotify. Only to look at: Spotify lets no program change the order.
    component SongQueue inherits Rectangle {
        Text {
            x: 0;
            y: 0;
            height: 28px;
            text: Lang.en ? "Up next" : "Sırada";
            color: Theme.sub;
            font-size: 12.5px;
            font-weight: 600;
            vertical-alignment: center;
        }
        list := Scroller {
            y: 32px;
            width: parent.width;
            height: parent.height - self.y;
            content-height: Math.max(1px, Song.rows.length * 46px);
            Rectangle {
                width: parent.width;
                height: Math.max(1px, Song.rows.length * 46px);
                for r[i] in Song.rows: Rectangle {
                    y: i * 46px;
                    width: parent.width;
                    height: 44px;
                    opacity: list.soft(self.y, self.height);
                    accessible-role: list-item;
                    accessible-label: r.name + ", " + r.by;
                    SongCell { width: parent.width; height: parent.height; r: r; }
                }
            }
        }
        if Song.rows.length == 0 && (Song.note != "" || Song.busy): VerticalLayout {
            alignment: center;
            spacing: 12px;
            Text {
                text: Song.note != "" ? Song.note : (Lang.en ? "Getting the queue…" : "Sıra alınıyor…");
                color: Theme.sub;
                font-size: 13px;
                horizontal-alignment: center;
                wrap: word-wrap;
            }
            if Song.again: HorizontalLayout {
                alignment: center;
                Btn { text: Lang.en ? "Allow" : "İzin ver"; primary: true; clicked => { Song.allow(); } }
            }
        }
    }

    // ---- the command bar (crate::command) ----

    // kind 0: a program (`pic`), 1: a sum or a price, 2: timer, 3: reminder, 4: calendar, 5: note, 6: player
    export struct CmdRow { kind: int, title: string, sub: string, pic: image, has-pic: bool }
    export global Cmd {
        in property <[CmdRow]> rows;
        in property <int> sel;
        // only makes reminders (Ctrl+Alt+H)
        in property <bool> remind;
        callback edited(string);
        callback step(int);
        // row, or -1 for the chosen one
        callback run(int);
        callback close();
        pure public function icon(kind: int) -> string {
            kind == 0 ? Ic6.rocket : kind == 1 ? "M5 9h14M5 15h14" : kind == 2 ? RemIc.clock
                : kind == 3 ? "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0"
                : kind == 4 ? "M5 4h14a2 2 0 0 1 2 2v13a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM16 2v4M8 2v4M3 10h18"
                : kind == 6 ? "M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0M21 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
                : kind == 7 ? "M12 3a9 9 0 1 0 0 18a9 9 0 0 0 0-18M3 12h18M12 3c2.5 2.6 3.8 5.700 3.8 9s-1.300 6.400-3.800 9c-2.500-2.600-3.800-5.700-3.800-9s1.300-6.400 3.800-9"
                : Ic6.note
        }
    }

    component CmdBar inherits Rectangle {
        // Opened again while the last one was still fading out: starts empty.
        in property <int> seq;
        changed seq => {
            q.text = "";
            Cmd.edited("");
            root.arm = true;
        }
        // Typed before the field could take it.
        in-out property <string> early;
        property <bool> arm: true;
        // The field can take the keyboard only after the page has been laid out once.
        Timer {
            interval: 60ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                q.focus-in();
                if root.early != "" {
                    q.text = root.early;
                    root.early = "";
                    q.to-end();
                    Cmd.edited(q.text);
                }
            }
        }
        // The chosen row stays in sight.
        property <int> sel: Cmd.sel;
        changed sel => {
            let top = Cmd.sel * 46px;
            if top < -list.content-y {
                list.content-y = -top;
            } else if top + 46px > -list.content-y + list.height {
                list.content-y = list.height - top - 46px;
            }
        }
        VerticalLayout {
            spacing: 8px;
            q := RemField {
                vertical-stretch: 0;
                icon: Cmd.remind ? RemIc.clock : "M5 7l5 5-5 5M12 17h7";
                placeholder: Cmd.remind ? (Lang.en ? "What to remind you of: tomorrow 3 pm dentist" : "Ne hatırlatayım? Yarın 15:00 dişçi") : Lang.en ? "App, sum, 10 min tea, tomorrow 3 pm dentist…" : "Uygulama, hesap, 10 dk çay, yarın 15:00 dişçi…";
                edited(t) => {
                    list.content-y = 0;
                    Cmd.edited(t);
                }
                accepted => { Cmd.run(-1); }
                key(e) => {
                    if e.text == Key.UpArrow { Cmd.step(-1); return accept; }
                    if e.text == Key.DownArrow { Cmd.step(1); return accept; }
                    if e.text == Key.Escape && self.text != "" {
                        self.text = "";
                        Cmd.edited("");
                        return accept;
                    }
                    if e.text == Key.Escape { Cmd.close(); return accept; }
                    reject
                }
            }
            list := Scroller {
                vertical-stretch: 1;
                content-height: Math.max(1px, Cmd.rows.length * 46px);
                Rectangle {
                    width: parent.width;
                    height: Math.max(1px, Cmd.rows.length * 46px);
                    for r[i] in Cmd.rows: row := Rectangle {
                        property <bool> chosen: i == Cmd.sel;
                        y: i * 46px;
                        width: parent.width;
                        height: 44px;
                        opacity: list.soft(self.y, self.height);
                        border-radius: Theme.r-row;
                        background: self.chosen ? Theme.tile-a : st.has-hover ? Theme.tile-h : transparent;
                        animate background { duration: Theme.d-touch; easing: Ease.touch; }
                        accessible-role: button;
                        accessible-label: r.title + ", " + r.sub;
                        accessible-action-default => { Cmd.run(i); }
                        Bloom {
                            width: parent.width;
                            height: parent.height;
                            border-radius: Theme.r-row;
                            pressed: st.pressed;
                            px: st.pressed-x;
                            py: st.pressed-y;
                        }
                        if r.has-pic: Image { x: 10px; y: 10px; width: 24px; height: 24px; source: r.pic; }
                        if !r.has-pic: Rectangle {
                            x: 8px;
                            y: 8px;
                            width: 28px;
                            height: 28px;
                            border-radius: 9px;
                            background: Theme.tile;
                            Icon { width: 16px; height: 16px; d: Cmd.icon(r.kind); tint: Theme.txt; }
                        }
                        Text {
                            x: 46px;
                            y: 5px;
                            width: parent.width - self.x - (row.chosen ? 56px : 12px);
                            height: 18px;
                            text: r.title;
                            color: Theme.txt;
                            font-size: 13px;
                            vertical-alignment: center;
                            overflow: elide;
                        }
                        Text {
                            x: 46px;
                            y: 23px;
                            width: parent.width - self.x - (row.chosen ? 56px : 12px);
                            height: 16px;
                            text: r.sub;
                            color: Theme.sub;
                            font-size: 12px;
                            vertical-alignment: center;
                            overflow: elide;
                        }
                        if row.chosen: Text {
                            x: parent.width - self.width - 12px;
                            height: parent.height;
                            text: "Enter";
                            color: Theme.dim;
                            font-size: 12px;
                            vertical-alignment: center;
                        }
                        st := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { q.focus-in(); Cmd.run(i); }
                        }
                    }
                }
            }
        }
    }

    component SongSearch inherits Rectangle {
        in property <bool> bar;
        // Opened again while the last one was still fading out: starts empty.
        in property <int> seq;
        changed seq => {
            q.text = "";
            Song.edited("");
            root.arm = true;
        }
        // Typed before the field could take it.
        in-out property <string> early;
        property <bool> arm: true;
        // The field can take the keyboard only after the page has been laid out once.
        Timer {
            interval: 60ms;
            running: root.arm;
            triggered => {
                root.arm = false;
                q.focus-in();
                if root.early != "" {
                    q.text = root.early;
                    root.early = "";
                    q.to-end();
                    Song.edited(q.text);
                }
            }
        }
        // The chosen row stays in sight.
        property <int> sel: Song.sel;
        changed sel => {
            let top = Song.sel * 46px;
            if top < -list.content-y {
                list.content-y = -top;
            } else if top + 46px > -list.content-y + list.height {
                list.content-y = list.height - top - 46px;
            }
        }
        VerticalLayout {
            spacing: 8px;
            q := RemField {
                vertical-stretch: 0;
                icon: Ic6.search;
                placeholder: Lang.en ? "Search songs" : "Şarkı ara";
                edited(t) => {
                    list.content-y = 0;
                    Song.edited(t);
                }
                accepted => { Song.play(-1); }
                key(e) => {
                    if e.text == Key.UpArrow { Song.step(-1); return accept; }
                    if e.text == Key.DownArrow { Song.step(1); return accept; }
                    if e.text == Key.Return && e.modifiers.shift { Song.queue(-1); return accept; }
                    if e.text == Key.Escape && self.text != "" {
                        self.text = "";
                        Song.edited("");
                        return accept;
                    }
                    if e.text == Key.Escape && root.bar { Song.close(); return accept; }
                    if e.text == Key.Escape { Song.toggle(1); return accept; }
                    reject
                }
            }
            list := Scroller {
                vertical-stretch: 1;
                content-height: Math.max(1px, Song.rows.length * 46px);
                Rectangle {
                    width: parent.width;
                    height: Math.max(1px, Song.rows.length * 46px);
                    for r[i] in Song.rows: row := Rectangle {
                        property <bool> lit: i == Song.sel || st.has-hover || qt.has-hover;
                        y: i * 46px;
                        width: parent.width;
                        height: 44px;
                        opacity: list.soft(self.y, self.height);
                        border-radius: Theme.r-row;
                        background: i == Song.sel ? Theme.tile-a : self.lit ? Theme.tile-h : transparent;
                        animate background { duration: Theme.d-touch; easing: Ease.touch; }
                        accessible-role: button;
                        accessible-label: r.name + ", " + r.by;
                        accessible-action-default => { Song.play(i); }
                        Bloom {
                            width: parent.width;
                            height: parent.height;
                            border-radius: Theme.r-row;
                            pressed: st.pressed;
                            px: st.pressed-x;
                            py: st.pressed-y;
                        }
                        st := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { q.focus-in(); Song.play(i); }
                        }
                        SongCell { width: parent.width; height: parent.height; r: r; timed: !row.lit; }
                        // Over the row's own area, so it plays nothing.
                        Rectangle {
                            x: parent.width - 42px;
                            width: 40px;
                            height: parent.height;
                            visible: row.lit;
                            Rectangle {
                                x: 4px;
                                y: (parent.height - self.height) / 2;
                                width: 32px;
                                height: 32px;
                                border-radius: 16px;
                                background: qt.has-hover ? Theme.key-h : transparent;
                                Icon { x: 7px; y: 7px; width: 18px; height: 18px; d: "M3 6h11M3 12h11M3 18h7M18 12v8M14 16h8"; tint: Theme.txt; }
                            }
                            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Add to the queue (Shift+Enter)" : "Sıraya ekle (Shift+Enter)"; on: qt.has-hover; pressed: qt.pressed; }
                            qt := TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => { q.focus-in(); Song.queue(i); }
                            }
                        }
                    }
                }
            }
        }
        if Song.rows.length == 0 && (Song.note != "" || (Song.busy && !root.bar)): Text {
            y: 42px;
            width: parent.width;
            height: 46px;
            text: Song.note != "" ? Song.note : (Lang.en ? "Searching…" : "Aranıyor…");
            color: Theme.sub;
            font-size: 13px;
            horizontal-alignment: center;
            vertical-alignment: center;
            overflow: elide;
        }
    }

    // Connecting Spotify: three steps, or that it is connected.
    component SpotifyStep inherits Rectangle {
        in property <string> n;
        in property <string> text;
        in property <string> sub;
        height: 52px;
        border-radius: Theme.r-row;
        background: Theme.tile;
        HorizontalLayout {
            padding-left: 14px;
            padding-right: 9px;
            spacing: 12px;
            Text { text: root.n; color: Theme.sub; font-weight: 600; vertical-alignment: center; }
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 1;
                Text { text: root.text; color: Theme.txt; font-size: 13px; overflow: elide; }
                if root.sub != "": Text { text: root.sub; color: Theme.sub; font-size: 12px; overflow: elide; }
            }
            VerticalLayout {
                alignment: center;
                @children
            }
        }
    }

    component SpotifyPage inherits Rectangle {
        if Song.linked: VerticalLayout {
            alignment: start;
            spacing: 8px;
            SpotifyStep {
                n: "✓";
                text: Lang.en ? "Spotify is connected" : "Spotify bağlı";
                sub: Lang.en ? "Search songs with Ctrl+Alt+S from anywhere, or on the Media page" : "Her yerden Ctrl+Alt+S ile ya da Medya sayfasından şarkı ara";
                Btn { text: Lang.en ? "Disconnect" : "Bağlantıyı kes"; clicked => { Song.unlink(); } }
            }
        }
        if !Song.linked: VerticalLayout {
            alignment: start;
            spacing: 8px;
            SpotifyStep {
                n: "1";
                text: Lang.en ? "Register a free app at Spotify" : "Spotify’da ücretsiz bir uygulama kaydı aç";
                sub: Lang.en ? "Any name and description; tick the “Web API” box" : "Ad ve açıklama serbest; “Web API” kutusunu işaretle";
                Btn { text: Lang.en ? "Open the page" : "Sayfayı aç"; clicked => { Song.dev-page(); } }
            }
            SpotifyStep {
                n: "2";
                text: Lang.en ? "Add this address under “Redirect URIs”" : "“Redirect URIs” alanına bu adresi ekle";
                sub: Song.address;
                Btn { text: Lang.en ? "Copy" : "Kopyala"; clicked => { Song.copy-address(); } }
            }
            HorizontalLayout {
                // The number stands in line with those of the cards above.
                padding-left: 14px;
                spacing: 8px;
                Text { width: 12px; text: "3"; color: Theme.sub; font-weight: 600; vertical-alignment: center; }
                id := Field {
                    horizontal-stretch: 1;
                    placeholder: Lang.en ? "Paste the app’s “Client ID”" : "Kaydın “Client ID” değerini yapıştır";
                    accepted => { if !Song.linking { Song.link(self.text); } }
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Song.linking ? (Lang.en ? "Cancel" : "Vazgeç") : (Lang.en ? "Connect" : "Bağlan");
                    primary: !Song.linking;
                    clicked => { if Song.linking { Song.cancel(); } else { Song.link(id.text); } }
                }
            }
            Text {
                text: Song.link-note != "" ? Song.link-note
                    : (Lang.en ? "Needs Spotify Premium. You sign in on Spotify’s own page in your browser; Nesos never sees your password. What you search for goes only to Spotify." : "Spotify Premium gerekir. Girişi tarayıcında Spotify’ın kendi sayfasında yaparsın; Nesos şifreni görmez. Aradığın kelimeler yalnızca Spotify’a gider.");
                color: Song.link-note != "" ? Theme.txt : Theme.dim;
                font-size: 12px;
                wrap: word-wrap;
                accessible-role: text;
            }
        }
    }

    component MediaPage inherits Rectangle {
        // Track change (Media.xf): progress, time and lyrics dip out and back in with the title,
        // on the same timeline as the cover and the glow behind the page.
        property <float> k: Media.xf ? 1 : 0;
        animate k { duration: Media.xdur; easing: ease-in-out; }
        property <float> dip: Math.abs(2 * self.k - 1);
        if !Media.has && Song.panel == 1: SongSearch { }
        if !Media.has && Song.panel == 2: SongQueue { }
        if !Media.has && !Song.on: Rectangle {
            height: 132px;
            y: 0;
            border-radius: Theme.r-card;
            background: Theme.tile;
            VerticalLayout {
                alignment: center;
                spacing: 8px;
                HorizontalLayout {
                    alignment: center;
                    Icon {
                        width: 28px;
                        height: 28px;
                        tint: Theme.dim;
                        d: "M9 18V6l11-2v12M4 18a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M15 16a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0";
                    }
                }
                Text {
                    text: Lang.en ? "Nothing is playing. Start music in any app." : "Çalan bir şey yok. Herhangi bir uygulamada müzik başlat.";
                    color: Theme.dim;
                    horizontal-alignment: center;
                }
            }
        }
        if Media.has: HorizontalLayout {
            spacing: 22px;
            // .mleft
            VerticalLayout {
                width: Lyr.on || Song.on ? 236px : root.width;
                alignment: start;
                HorizontalLayout {
                    alignment: center;
                    Rectangle {
                        width: 108px;
                        height: 108px;
                        // Electron scales the paused cover to .93; 100/108 keeps both sizes whole
                        // pixels, so the copy made for each (crate::art) is drawn 1:1 at rest.
                        property <float> s: (Media.playing ? 1 : 100 / 108) * (cover.pressed ? 0.96 : 1);
                        animate s { duration: Theme.d-follow; easing: Ease.follow; }
                        // A soft, light shadow on its own rounded box under the cover (the image
                        // itself casts none).
                        if !Media.page-melt: Rectangle {
                            x: (parent.width - self.width) / 2;
                            y: (parent.height - self.height) / 2;
                            width: parent.width * parent.s;
                            height: parent.height * parent.s;
                            border-radius: 12px * parent.s;
                            // the renderer casts no shadow from a box without a fill; this one
                            // is all but invisible under the cover's anti-aliased corners
                            background: #00000014;
                            drop-shadow-offset-y: 6px;
                            drop-shadow-blur: 18px;
                            drop-shadow-color: #00000047;
                        }
                        Art {
                            kind: 3;
                            x: (parent.width - self.width) / 2;
                            y: (parent.height - self.height) / 2;
                            width: parent.width * parent.s;
                            height: parent.height * parent.s;
                            border-radius: 12px * parent.s;
                        }
                        accessible-role: button;
                        accessible-label: Lang.en ? "Open where it plays" : "Çaldığı yerde aç";
                        accessible-action-default => { Media.show(); }
                        if cover-keys.has-focus: FocusRing { radius: 12px; w: 108px; h: 108px; }
                        cover-keys := FocusScope {
                            focus-on-click: false;
                            key-pressed(e) => {
                                if e.text == Key.Return || e.text == " " {
                                    Media.show();
                                    return accept;
                                }
                                reject
                            }
                        }
                        cover := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Media.show(); }
                        }
                    }
                }
                Text {
                    text: Media.title;
                    property <float> k: Media.xf ? 1 : 0;
                    animate k { duration: Media.xdur; easing: ease-in-out; }
                    opacity: Math.abs(2 * self.k - 1);
                    color: Theme.txt;
                    font-size: 15px;
                    font-weight: 600;
                    horizontal-alignment: center;
                    overflow: elide;
                    height: 32px;
                    vertical-alignment: bottom;
                }
                Text {
                    text: Media.artist;
                    property <float> k: Media.xf ? 1 : 0;
                    animate k { duration: Media.xdur; easing: ease-in-out; }
                    opacity: Math.abs(2 * self.k - 1);
                    color: Theme.sub;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                    overflow: elide;
                }
                // .prog: drag or click to jump. The line is thin, what can be grabbed is not.
                Rectangle { height: 3px; }
                seek := Rectangle {
                    height: 17px;
                    opacity: root.dip;
                    property <length> mid: 10px;
                    property <bool> lit: tr.has-hover || tr.pressed || sk.has-focus;
                    accessible-role: slider;
                    accessible-label: Lang.en ? "Position in the song" : "Şarkıdaki yer";
                    accessible-value: Lyr.a;
                    accessible-action-increment => { Lyr.step(5); }
                    accessible-action-decrement => { Lyr.step(-5); }
                    if sk.has-focus: FocusRing { radius: 8px; w: seek.width; h: seek.height; }
                    sk := FocusScope {
                        focus-on-click: false;
                        key-pressed(e) => {
                            if e.text == Key.RightArrow || e.text == Key.UpArrow {
                                Lyr.step(5);
                                return accept;
                            }
                            if e.text == Key.LeftArrow || e.text == Key.DownArrow {
                                Lyr.step(-5);
                                return accept;
                            }
                            reject
                        }
                    }
                    tr := TouchArea {
                        // a player that tells no length cannot be moved
                        enabled: Lyr.b != "";
                        mouse-cursor: MouseCursor.pointer;
                        pointer-event(e) => {
                            if e.button == PointerEventButton.left {
                                if e.kind == PointerEventKind.down {
                                    Lyr.drag(self.mouse-x / self.width, true);
                                } else if e.kind == PointerEventKind.up {
                                    Lyr.drop();
                                }
                            }
                            if e.kind == PointerEventKind.cancel {
                                Lyr.cancel();
                            }
                        }
                        moved => {
                            if self.pressed {
                                Lyr.drag(self.mouse-x / self.width, false);
                            }
                        }
                    }
                    Rectangle {
                        y: seek.mid - self.height / 2;
                        height: seek.lit ? 6px : 4px;
                        animate height { duration: Theme.d-touch; easing: Ease.touch; }
                        border-radius: self.height / 2;
                        background: Theme.faint;
                        fill := Rectangle {
                            x: 0;
                            width: parent.width * Math.clamp(Lyr.frac, 0, 1);
                            border-radius: self.height / 2;
                            background: Theme.txt;
                        }
                    }
                    Rectangle {
                        property <length> d: seek.lit && Lyr.b != "" ? 12px : 0px;
                        animate d { duration: Theme.d-touch; easing: Ease.touch; }
                        x: Math.clamp(fill.width - self.d / 2, 0px, seek.width - self.d);
                        y: seek.mid - self.d / 2;
                        width: self.d;
                        height: self.d;
                        border-radius: self.d / 2;
                        background: Theme.txt;
                    }
                }
                HorizontalLayout {
                    padding-top: 4px;
                    Num { text: Lyr.a; ink: Theme.dim; font-size: 11px; font-weight: 400; opacity: root.dip; }
                    Rectangle { horizontal-stretch: 1; }
                    Num { text: Lyr.b; ink: Theme.dim; font-size: 11px; font-weight: 400; opacity: root.dip; }
                }
                HorizontalLayout {
                    alignment: center;
                    spacing: 22px;
                    padding-top: 2px;
                    VerticalLayout {
                        alignment: center;
                        RoundButton {
                            label: Lang.en ? "Previous" : "Önceki";
                            d: "M6 5v14"; weight: 2.2;
                            solid: "M19 5l-10 7 10 7z";
                            icon: 16px;
                            clicked => { Media.prev(); }
                        }
                    }
                    BigPlay { clicked => { Media.toggle(); } }
                    VerticalLayout {
                        alignment: center;
                        RoundButton {
                            label: Lang.en ? "Next" : "Sonraki";
                            d: "M18 5v14"; weight: 2.2;
                            solid: "M5 5l10 7-10 7z";
                            icon: 16px;
                            clicked => { Media.next(); }
                        }
                    }
                }
                Rectangle { height: 10px; }
                VolRow { }
            }
            if Song.panel == 1: SongSearch { horizontal-stretch: 1; }
            if Song.panel == 2: SongQueue { horizontal-stretch: 1; }
            // .lyr
            if Lyr.on && !Song.on: lyr := Rectangle {
                horizontal-stretch: 1;
                clip: true;
                opacity: root.dip;
                border-radius: Theme.r-card;
                background: Lyr.lines.length == 0 ? Theme.tile : transparent;
                // centre of the line being sung, inside the list
                property <length> target: 0;
                property <int> c: Lyr.cur;
                changed c => {
                    if self.c < 0 { self.target = 0; }
                }
                // mask-image: lines fade out towards the top and bottom edges (22% each way for
                // synced lyrics, 8% / 12% for plain text). The software renderer has no masks or
                // gradient text, so each line fades as a whole by where its middle is. Painting
                // panel-coloured bands over the edges instead cut the lyrics out of the cover glow
                // as a separate box.
                pure function fade(y: length, top: float, bottom: float) -> float {
                    return Math.clamp(Math.min(y / (self.height * top), (self.height - y) / (self.height * bottom)), 0, 1);
                }
                // wheel: free scrolling for 3 s, then back to the line being sung
                property <bool> free: false;
                property <length> free-y: 0;
                ft := Timer {
                    interval: 3s;
                    running: lyr.free;
                    triggered => { lyr.free = false; }
                }
                if Lyr.lines.length == 0: Text {
                    text: Lang.en ? "No lyrics found for this song" : "Bu şarkının sözleri bulunamadı";
                    color: Theme.sub;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
                if Lyr.lines.length > 0 && !Lyr.plain: Rectangle {
                // the wheel reaches it through the lines (they ignore it)
                TouchArea {
                    scroll-event(e) => {
                        if !lyr.free {
                            lyr.free-y = lyr.height * 0.42 - lyr.target;
                        }
                        lyr.free = true;
                        ft.restart();
                        // Slint reports wheel-down as negative delta-y
                        lyr.free-y = Math.clamp(lyr.free-y + e.delta-y, lyr.height * 0.42 - list.preferred-height, lyr.height * 0.42);
                        accept
                    }
                }
                list := VerticalLayout {
                    x: 4px;
                    width: parent.width - 12px;
                    y: lyr.free ? lyr.free-y : lyr.height * 0.42 - lyr.target;
                    animate y {
                        duration: Theme.reduce-motion ? 1ms : lyr.free ? 220ms : 700ms;
                        easing: Ease.out;
                    }
                    for l[i] in Lyr.lines: ln := Rectangle {
                        property <bool> act: i == Lyr.cur;
                        changed act => {
                            if self.act { lyr.target = self.y + self.height / 2; }
                        }
                        init => {
                            if self.act { lyr.target = self.y + self.height / 2; }
                        }
                        border-radius: 8px;
                        HorizontalLayout {
                            padding-top: 6px;
                            padding-bottom: 6px;
                            lb := Text {
                                text: l;
                                wrap: word-wrap;
                                font-size: 19px;
                                font-weight: 600;
                                letter-spacing: -0.25px;
                                color: ln.act ? Theme.sub : lt.has-hover ? Theme.sub : Theme.dim;
                                property <float> past: i < Lyr.cur && !lyr.free && !lt.has-hover ? 0.5 : 1;
                                animate past { duration: 400ms; }
                                opacity: self.past * lyr.fade(list.y + ln.y + ln.height / 2, 0.22, 0.22);
                            }
                        }
                        // The sung part of the current line (.ln.act's txt -> sub gradient at
                        // Lyr.p). The software renderer cannot fill text with a gradient, so the
                        // same text in txt is laid over it and clipped to the sung part. A line
                        // that wraps fills one row at a time: Lyr.p is spread over the rows (each
                        // counted as the full width; the renderer does not say where a row ends).
                        if ln.act: sung := Rectangle {
                            x: 0;
                            y: 0;
                            width: ln.width;
                            height: ln.height;
                            // one row's height, from the same font unwrapped
                            probe := Text {
                                visible: false;
                                text: "Ag";
                                font-size: 19px;
                                font-weight: 600;
                            }
                            property <length> rh: Math.max(1px, probe.preferred-height);
                            property <int> rows: Math.max(1, Math.round(lb.height / self.rh));
                            property <float> at: Lyr.p * self.rows;
                            property <int> k: Math.clamp(Math.floor(self.at), 0, self.rows - 1);
                            property <float> frac: Math.clamp(self.at - self.k, 0, 1);
                            // rows already sung
                            Rectangle {
                                x: 0;
                                y: 0;
                                width: parent.width;
                                height: lb.y + sung.k * sung.rh;
                                clip: true;
                                Text {
                                    x: lb.x;
                                    y: lb.y;
                                    width: lb.width;
                                    height: lb.height;
                                    text: l;
                                    wrap: word-wrap;
                                    font-size: 19px;
                                    font-weight: 600;
                                    letter-spacing: -0.25px;
                                    color: Theme.txt;
                                    opacity: lb.opacity;
                                }
                            }
                            // the row being sung
                            row := Rectangle {
                                x: 0;
                                y: lb.y + sung.k * sung.rh;
                                width: lb.x + lb.width * sung.frac;
                                height: sung.rh;
                                clip: true;
                                Text {
                                    x: lb.x;
                                    y: lb.y - row.y;
                                    width: lb.width;
                                    height: lb.height;
                                    text: l;
                                    wrap: word-wrap;
                                    font-size: 19px;
                                    font-weight: 600;
                                    letter-spacing: -0.25px;
                                    color: Theme.txt;
                                    opacity: lb.opacity;
                                }
                            }
                        }
                        lt := TouchArea {
                            mouse-cursor: MouseCursor.pointer;
                            clicked => { Lyr.seek-line(i); }
                        }
                    }
                }
                }
                if Lyr.lines.length > 0 && Lyr.plain: pf := Flickable {
                    content-height: plist.preferred-height + 32px;
                    plist := VerticalLayout {
                        y: 16px;
                        x: 4px;
                        width: parent.width - 12px;
                        for l in Lyr.lines: pl := Text {
                            opacity: lyr.fade(pf.content-y + plist.y + pl.y + pl.height / 2, 0.08, 0.12);
                            text: l;
                            wrap: word-wrap;
                            color: Theme.sub;
                            font-size: 15.5px;
                            font-weight: 600;
                            height: self.preferred-height + 6px;
                            vertical-alignment: center;
                        }
                    }
                }
            }
        }
    }

    // .cg .d: a day of the month grid.
    component DayCell inherits Rectangle {
        in property <CalCell> c;
        callback clicked();
        accessible-role: button;
        accessible-label: root.c.key;
        property <float> s: touch.pressed ? 0.86 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: 32px * root.s;
            height: 32px * root.s;
            border-radius: self.width / 2;
            background: root.c.today ? Theme.accent : touch.has-hover ? Theme.tile-h : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
            border-width: root.c.sel && !root.c.today ? 1.5px : 0px;
            border-color: Theme.accent;
            Text {
                text: root.c.day;
                color: root.c.today ? Theme.on-accent : root.c.oth ? Theme.faint : root.c.we ? Theme.sub : Theme.txt;
                font-weight: root.c.today ? 600 : 400;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
            if root.c.ev: Rectangle {
                x: (parent.width - 4px) / 2;
                y: parent.height - 3px - 4px;
                width: 4px;
                height: 4px;
                border-radius: 2px;
                background: root.c.today ? Theme.on-accent : Theme.accent;
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .evl .e: time, coloured dot, title (+ place); the island's own ones can be removed.
    component CalLine inherits Rectangle {
        in property <CalRow> r;
        in property <length> time-w: 78px;
        height: 18px;
        // wraps the row, so it is hovered while the cursor is anywhere on it (the x included)
        hover := TouchArea {
        HorizontalLayout {
            spacing: 8px;
            Text {
                width: root.time-w;
                text: root.r.time;
                color: Theme.sub;
                font-size: 12.5px;
                vertical-alignment: center;
                overflow: elide;
            }
            VerticalLayout {
                alignment: center;
                Rectangle {
                    width: 8px;
                    height: 8px;
                    border-radius: 4px;
                    background: root.r.accent ? Theme.accent : root.r.color;
                }
            }
            // `<span>title<small> · loc</small></span>`: the place follows the title directly
            HorizontalLayout {
                horizontal-stretch: 1;
                alignment: start;
                Text {
                    horizontal-stretch: 0;
                    text: root.r.title;
                    color: Theme.txt;
                    font-size: 12.5px;
                    vertical-alignment: center;
                    overflow: elide;
                }
                if root.r.loc != "": Text {
                    horizontal-stretch: 1;
                    text: " · " + root.r.loc;
                    color: Theme.dim;
                    font-size: 12.5px;
                    vertical-alignment: center;
                    overflow: elide;
                }
            }
            if root.r.join != "": Rectangle {
                width: jl.preferred-width + 20px;
                border-radius: 9px;
                background: jt.pressed ? Theme.accent.darker(12%) : jt.has-hover ? Theme.accent.brighter(12%) : Theme.accent;
                accessible-role: button;
                accessible-label: jl.text + ": " + root.r.title;
                accessible-action-default => { Cal.join(root.r.join); }
                animate background { duration: Theme.d-touch; easing: Ease.touch; }
                jl := Text {
                    x: 10px;
                    height: parent.height;
                    text: Lang.en ? "Join" : "Katıl";
                    color: Theme.on-accent;
                    font-size: 11.5px;
                    font-weight: 600;
                    vertical-alignment: center;
                }
                jt := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { Cal.join(root.r.join); }
                }
            }
            if root.r.local: Rectangle {
                width: 16px;
                opacity: hover.has-hover ? 1 : 0;
                animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                Icon {
                    x: 2px;
                    y: (parent.height - self.height) / 2;
                    width: 12px;
                    height: 12px;
                    d: Ic.x;
                    tint: Theme.dim;
                }
                Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Remove" : "Kaldır"; on: xr.has-hover; pressed: xr.pressed; }
                xr := TouchArea {
                    mouse-cursor: MouseCursor.pointer;
                    clicked => { Cal.remove(root.r.id); }
                }
            }
        }
        }
    }

    component CalPage inherits Rectangle {
        HorizontalLayout {
            spacing: 14px;
            // .month (compact layout: 330 wide, days still 32 px)
            Rectangle {
                width: 330px;
                border-radius: Theme.r-card;
                background: Theme.tile;
                clip: true;
                // wheel over the month flips months (one per notch, at most one per 380 ms)
                property <bool> wheel-lock: false;
                Timer {
                    interval: 380ms;
                    running: parent.wheel-lock;
                    triggered => { parent.wheel-lock = false; }
                }
                TouchArea {
                    scroll-event(e) => {
                        if !parent.wheel-lock && e.delta-y != 0 {
                            parent.wheel-lock = true;
                            Cal.month-step(e.delta-y < 0 ? 1 : -1);
                        }
                        accept
                    }
                }
                VerticalLayout {
                    padding-left: 14px;
                    padding-right: 14px;
                    padding-top: 12px;
                    padding-bottom: 10px;
                    spacing: 8px;
                    // .mh
                    HorizontalLayout {
                        spacing: 6px;
                        Rectangle {
                        width: mtt.preferred-width;
                        // the old title fades out (150 ms) while the new one fades in after it
                        if Cal.old-cells.length > 0: HorizontalLayout {
                            spacing: 6px;
                            opacity: Cal.snap ? 1 : 0;
                            animate opacity { duration: Cal.snap || Theme.reduce-motion ? 0ms : 150ms; easing: cubic-bezier(0.4, 0, 1, 1); }
                            Text {
                                text: Cal.old-month;
                                color: Theme.txt;
                                font-size: 19px;
                                font-weight: 600;
                                vertical-alignment: center;
                            }
                            Text {
                                text: Cal.old-year;
                                color: Theme.dim;
                                font-size: 18px;
                                vertical-alignment: center;
                            }
                        }
                        mtt := HorizontalLayout {
                            spacing: 6px;
                            opacity: Cal.snap ? 0 : 1;
                            animate opacity { duration: Cal.snap || Theme.reduce-motion ? 0ms : 300ms; delay: Cal.snap ? 0ms : 150ms; }
                            Text {
                                text: Cal.month;
                                color: Theme.txt;
                                font-size: 19px;
                                font-weight: 600;
                                vertical-alignment: center;
                            }
                            Text {
                                text: Cal.year;
                                color: Theme.dim;
                                font-size: 18px;
                                vertical-alignment: center;
                            }
                        }
                        }
                        Rectangle { horizontal-stretch: 1; }
                        VerticalLayout {
                            alignment: center;
                            IconButton {
                                commands: "M15 5l-7 7 7 7";
                                tooltip: Lang.en ? "Previous month" : "Önceki ay";
                                glyph: 14px;
                                clicked => { Cal.month-step(-1); }
                            }
                        }
                        VerticalLayout {
                            alignment: center;
                            IconButton {
                                commands: "M9 5l7 7-7 7";
                                tooltip: Lang.en ? "Next month" : "Sonraki ay";
                                glyph: 14px;
                                clicked => { Cal.month-step(1); }
                            }
                        }
                    }
                    // .cg: week numbers + 7 days
                    cg := Rectangle {
                        property <length> cw: (self.width - 22px) / 7;
                        height: 19px + 6 * 34px;
                        for h[i] in Lang.en ? ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] : ["Pt", "Sa", "Ça", "Pe", "Cu", "Ct", "Pz"]: Text {
                            x: 22px + i * parent.cw;
                            y: 0;
                            width: parent.cw;
                            height: 19px;
                            text: h;
                            color: i > 4 ? Theme.dim : Theme.sub;
                            font-size: 11px;
                            font-weight: 600;
                            horizontal-alignment: center;
                        }
                        // .cal-ghost: the leaving month slides out the other way (ease-out, under
                        // the incoming one, so it never takes a click)
                        if Cal.old-cells.length > 0: Rectangle {
                            y: 19px;
                            height: 6 * 34px;
                            x: Cal.snap ? 0 : -Cal.shift-out;
                            animate x { duration: Cal.snap || Theme.reduce-motion ? 0ms : 260ms; easing: Ease.out; }
                            opacity: Cal.snap ? 1 : 0;
                            animate opacity { duration: Cal.snap || Theme.reduce-motion ? 0ms : 260ms; easing: Ease.out; }
                            visible: self.opacity > 0;
                            for w[r] in Cal.old-weeks: Text {
                                x: 0;
                                y: r * 34px;
                                width: 22px;
                                height: 32px;
                                text: w;
                                color: Theme.faint;
                                font-size: 10px;
                                horizontal-alignment: center;
                                vertical-alignment: center;
                            }
                            for c[i] in Cal.old-cells: DayCell {
                                x: 22px + Math.mod(i, 7) * cg.cw;
                                y: Math.floor(i / 7) * 34px;
                                width: cg.cw;
                                height: 32px;
                                c: c;
                            }
                        }
                        Rectangle {
                            y: 19px;
                            height: 6 * 34px;
                            x: Cal.shift;
                            animate x { duration: Cal.snap || Theme.reduce-motion ? 0ms : 340ms; delay: Cal.snap ? 0ms : 150ms; easing: cubic-bezier(0.2, 0.9, 0.25, 1); }
                            opacity: Cal.snap ? 0 : 1;
                            animate opacity { duration: Cal.snap || Theme.reduce-motion ? 0ms : 340ms; delay: Cal.snap ? 0ms : 150ms; easing: cubic-bezier(0.2, 0.9, 0.25, 1); }
                            for w[r] in Cal.weeks: Text {
                                x: 0;
                                y: r * 34px;
                                width: 22px;
                                height: 32px;
                                text: w;
                                color: Theme.faint;
                                font-size: 10px;
                                horizontal-alignment: center;
                                vertical-alignment: center;
                            }
                            for c[i] in Cal.cells: DayCell {
                                x: 22px + Math.mod(i, 7) * cg.cw;
                                y: Math.floor(i / 7) * 34px;
                                width: cg.cw;
                                height: 32px;
                                c: c;
                                clicked => { Cal.pick(c.key); }
                            }
                        }
                    }
                }
            }
            // .side
            VerticalLayout {
                horizontal-stretch: 1;
                padding-top: 4px;
                Text {
                    text: Cal.wd;
                    color: Theme.ink;
                    font-size: 11px;
                    font-weight: 600;
                    letter-spacing: 0.33px;
                }
                Text {
                    text: Cal.big;
                    color: Theme.txt;
                    font-size: 26px;
                    font-weight: 600;
                }
                Text {
                    text: Cal.sub;
                    color: Theme.sub;
                    font-size: 12px;
                }
                Rectangle { height: 14px; }
                list := Scroller {
                    vertical-stretch: 1;
                    content-height: evl.preferred-height;
                    evl := VerticalLayout {
                        width: parent.width;
                        spacing: 6px;
                        alignment: start;
                        for r in Cal.rows: CalLine { r: r; opacity: list.soft(self.y, self.height); }
                        if Cal.rows.length == 0: Text {
                            text: Lang.en ? "No plans" : "Plan yok";
                            color: Theme.dim;
                            font-size: 12.5px;
                        }
                        if Cal.up.length > 0: Lb {
                            text: Lang.en ? "Coming up" : "Yaklaşanlar";
                            height: 24px;
                            vertical-alignment: bottom;
                        }
                        for u in Cal.up: CalLine { r: u; opacity: list.soft(self.y, self.height); }
                    }
                }
                // .add
                HorizontalLayout {
                    spacing: 8px;
                    padding-top: 8px;
                    evin := Field {
                        horizontal-stretch: 1;
                        placeholder: Lang.en ? "Add: tomorrow 3 pm dentist" : "Ekle: yarın 15:00 dişçi";
                        accepted => { if Cal.add(self.text) { self.text = ""; } }
                        // The time that was copied along with a day; the name is still missing.
                        init => {
                            if Cal.draft != "" {
                                self.text = Cal.draft;
                                Cal.draft = "";
                            }
                        }
                    }
                    VerticalLayout {
                        alignment: center;
                        Rectangle {
                            width: 34px;
                            height: 34px;
                            accessible-role: button;
                            accessible-label: Lang.en ? "Add event" : "Etkinlik ekle";
                            property <float> s: ag.pressed ? 0.88 : 1;
                            animate s { duration: ag.pressed ? Theme.d-press : Theme.d-follow; easing: ag.pressed ? Ease.touch : Ease.follow; }
                            Rectangle {
                                x: (parent.width - self.width) / 2;
                                y: (parent.height - self.height) / 2;
                                width: parent.width * parent.s;
                                height: parent.height * parent.s;
                                border-radius: self.width / 2;
                                background: ag.has-hover ? Theme.accent.brighter(0.08) : Theme.accent;
                            }
                            Icon {
                                x: (parent.width - self.width) / 2;
                                y: (parent.height - self.height) / 2;
                                width: 16px;
                                height: 16px;
                                d: Ic.plus;
                                tint: Theme.on-accent;
                            }
                            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Add event" : "Etkinlik ekle"; on: ag.has-hover; pressed: ag.pressed; }
                            ag := TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => {
                                    if Cal.add(evin.text) { evin.text = ""; }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    component CalSrcPage inherits Rectangle {
        VerticalLayout {
            spacing: 8px;
            alignment: start;
            Rectangle {
                vertical-stretch: 0;
                height: 52px;
                border-radius: Theme.r-row;
                background: Theme.tile;
                HorizontalLayout {
                    padding-left: 12px;
                    padding-right: 12px;
                    spacing: 12px;
                    VerticalLayout {
                        alignment: center;
                        Rectangle { width: 8px; height: 8px; border-radius: 4px; background: #7aa7ff; }
                    }
                    VerticalLayout {
                        alignment: center;
                        horizontal-stretch: 1;
                        Text { text: Lang.en ? "Windows Calendar" : "Windows Takvimi"; color: Theme.txt; font-weight: 600; overflow: elide; }
                        Text {
                            text: Lang.en ? "The Outlook, Microsoft and other accounts you added to Windows" : "Windows’a eklediğin Outlook, Microsoft ve diğer hesaplar";
                            color: Theme.dim;
                            font-size: 11.5px;
                            overflow: elide;
                        }
                    }
                    if Cal.win-on: Text {
                        text: Cal.win-stat;
                        max-width: 180px;
                        color: Cal.win-kind == 1 ? Theme.ok : Cal.win-kind == 2 ? Theme.err : Theme.dim;
                        font-size: 11.5px;
                        vertical-alignment: center;
                        overflow: elide;
                    }
                    VerticalLayout {
                        alignment: center;
                        Switch {
                            on: Cal.win-on;
                            label: Lang.en ? "Windows Calendar" : "Windows Takvimi";
                            toggled => { Cal.win-toggle(); }
                        }
                    }
                }
            }
            // Compact layout: past the 360 px page the linked feeds scroll here, so the "add"
            // row and the reminder stay in view.
            if Cal.feeds.length > 0: list := Scroller {
                vertical-stretch: 1;
                min-height: 0px;
                preferred-height: Cal.feeds.length * 60px - 8px;
                content-height: Cal.feeds.length * 60px - 8px;
                VerticalLayout {
                    width: parent.width;
                    spacing: 8px;
                    for f[i] in Cal.feeds: Rectangle {
                        height: 52px;
                        opacity: list.soft(self.y, self.height);
                        border-radius: Theme.r-row;
                        background: Theme.tile;
                        HorizontalLayout {
                            padding-left: 12px;
                            padding-right: 12px;
                            spacing: 12px;
                            VerticalLayout {
                                alignment: center;
                                Rectangle { width: 8px; height: 8px; border-radius: 4px; background: f.color; }
                            }
                            VerticalLayout {
                                alignment: center;
                                horizontal-stretch: 1;
                                Text { text: f.name; color: Theme.txt; font-weight: 600; overflow: elide; }
                                Text { text: f.url; color: Theme.dim; font-size: 11.5px; overflow: elide; }
                            }
                            Text {
                                text: f.stat;
                                max-width: 180px;
                                color: f.kind == 1 ? Theme.ok : f.kind == 2 ? Theme.err : Theme.dim;
                                font-size: 11.5px;
                                vertical-alignment: center;
                                overflow: elide;
                            }
                            VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13";
                                    tooltip: Lang.en ? "Remove" : "Kaldır";
                                    glyph: 15px;
                                    clicked => { Cal.feed-remove(i); }
                                }
                            }
                        }
                    }
                }
            }
            Lb { text: Lang.en ? "Add a calendar link" : "Takvim bağlantısı ekle"; height: 20px; vertical-alignment: bottom; vertical-stretch: 0; }
            HorizontalLayout {
                vertical-stretch: 0;
                spacing: 8px;
                fname := Field { width: 130px; placeholder: Lang.en ? "Name (such as Work)" : "Ad (ör. İş)"; }
                furl := Field {
                    horizontal-stretch: 1;
                    placeholder: Lang.en ? "iCal / ICS link (https:// or webcal://)" : "iCal / ICS bağlantısı (https:// veya webcal://)";
                    accepted => {
                        if Cal.feed-add(fname.text, self.text) {
                            fname.text = "";
                            self.text = "";
                        }
                    }
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Add" : "Ekle";
                    icon: Ic.plus;
                    primary: true;
                    clicked => {
                        if Cal.feed-add(fname.text, furl.text) {
                            fname.text = "";
                            furl.text = "";
                        }
                    }
                }
            }
            // .chelp: bold labels in --sub, the parts to look for in italics
            StyledText {
                text: Lang.en
                    ? (Theme.dark ? @markdown("<font color=\"#ffffffa3\">**Google Calendar:**</font> Settings → your calendar → “Integrate calendar” → *Secret address in iCal format*. "
                    "<font color=\"#ffffffa3\">**Outlook:**</font> Settings → Calendar → Shared calendars → Publish a calendar → the *ICS* link. "
                    "The link stays on this PC; calendars are only read.")
                    : @markdown("<font color=\"#0000009e\">**Google Calendar:**</font> Settings → your calendar → “Integrate calendar” → *Secret address in iCal format*. "
                    "<font color=\"#0000009e\">**Outlook:**</font> Settings → Calendar → Shared calendars → Publish a calendar → the *ICS* link. "
                    "The link stays on this PC; calendars are only read."))
                    : Theme.dark ? @markdown("<font color=\"#ffffffa3\">**Google Takvim:**</font> Ayarlar → takvimin → “Takvimi entegre et” → *iCal biçimindeki gizli adres*. "
                    "<font color=\"#ffffffa3\">**Outlook:**</font> Ayarlar → Takvim → Paylaşılan takvimler → Takvim yayımla → *ICS* bağlantısı. "
                    "Bağlantı yalnızca bu bilgisayarda saklanır; takvimler sadece okunur.")
                    : @markdown("<font color=\"#0000009e\">**Google Takvim:**</font> Ayarlar → takvimin → “Takvimi entegre et” → *iCal biçimindeki gizli adres*. "
                    "<font color=\"#0000009e\">**Outlook:**</font> Ayarlar → Takvim → Paylaşılan takvimler → Takvim yayımla → *ICS* bağlantısı. "
                    "Bağlantı yalnızca bu bilgisayarda saklanır; takvimler sadece okunur.");
                default-color: Theme.dim;
                default-font-size: 11.5px;
                vertical-stretch: 0;
            }
            HorizontalLayout {
                vertical-stretch: 0;
                spacing: 10px;
                Text {
                    text: Lang.en ? "Reminder" : "Hatırlatma";
                    color: Theme.sub;
                    font-size: 12.5px;
                    vertical-alignment: center;
                }
                VerticalLayout {
                    alignment: center;
                    Seg {
                        items: Lang.en ? ["Off", "5 min", "10 min", "15 min", "30 min"] : ["Kapalı", "5 dk", "10 dk", "15 dk", "30 dk"];
                        sel: Cal.remind;
                        chosen(i) => { Cal.remind-set(i); }
                    }
                }
                Rectangle { horizontal-stretch: 1; }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Sync now" : "Şimdi eşitle";
                    icon: Ic.refresh;
                    clicked => { Cal.sync(); }
                }
            }
        }
    }

    // ---------- settings page (app.js vSettings) ----------

    // The settings as the page shows them; Rust fills them on entering the page and after every
    // change. Segments: -1 when the stored value is none of the options (nothing is lit, as in
    // vSettings' seg()).
    // note: why it does not work now, if so
    export struct KeyRow { id: int, name: string, key: string, on: bool, note: string }
    export global Prefs {
        // The section on show (SettingsPage). Kept, so that coming back lands on the same one.
        in-out property <int> section;
        // 0 auto, 1 dark, 2 light
        in property <int> theme;
        // 0 windows, 1 wallpaper, 2.. one of `accents`, -1 a colour of the user's own
        in property <int> accent;
        in property <[color]> accents;
        in property <color> own-accent;
        // 0 notch, 1 capsule
        in property <int> shape;
        // logical pixels, 0..24
        in property <int> distance: 6;
        in property <bool> clock12;
        in property <bool> clock-seconds;
        // 0 none, 1 short, 2 full; both written for today
        in property <int> clock-date;
        in property <string> date-short;
        in property <string> date-full;
        // 0 always, 1 when low, 2 never
        in property <int> battery-number;
        // 0 small, 1 normal, 2 large, 3 larger
        in property <int> island-size;
        // 0 live, 1 wallpaper, 2 solid; Windows' transparency effects off = always solid
        in property <int> glass;
        in property <bool> see-through: true;
        // 0..100
        in property <int> transparency;
        in property <int> shadows: 100;
        in property <int> corners: 100;
        // 0 off, 1 normal, 2 clearer
        in property <int> border: 1;
        // empty = Windows' own
        in property <string> font;
        // 0 springy, 1 calm; 0 relaxed, 1 normal, 2 snappy
        in property <int> motion-style;
        in property <int> motion-speed: 1;
        in property <bool> marquee;
        in property <bool> song-line;
        in property <bool> hidden-line;
        in property <bool> rest-date;
        in property <bool> rest-weather;
        in property <string> rest-text;
        callback rest-words(string);
        in property <bool> album-colour;
        // 0 left, 1 centre, 2 right
        in property <int> position: 1;
        in property <bool> hover-open;
        in property <bool> always-show;
        in property <bool> privacy;
        in property <bool> progress;
        in property <bool> bt-info;
        in property <bool> copy-note;
        in property <bool> smart-copy;
        in property <bool> wheel-volume;
        in property <bool> shot-island;
        in property <bool> weather;
        in property <bool> on-top;
        in property <bool> mini;
        in property <bool> lyrics;
        in property <bool> bass;
        in property <bool> login;
        in property <bool> hide-fullscreen;
        in property <bool> notifs;
        in property <bool> dnd-win;
        in property <bool> osd;
        in property <bool> media-pin;
        in property <bool> auto-update;
        // The update button in the settings header (app.js #supd): label, tooltip (the error),
        // highlighted when an update is ready, disabled while checking / downloading.
        in property <string> upd-label: Lang.en ? "Check for updates" : "Güncellemeleri denetle";
        in property <string> upd-tip;
        in property <bool> upd-ready;
        in property <bool> upd-busy;
        callback update-click();
        in property <bool> timer-pill;
        // the shortcuts, in the page's order; toggled by id
        in property <[KeyRow]> keys;
        callback toggle-key(int);
        // Smooth shell: installed (its rows show only then), and what to show here although it
        // shows it too.
        in property <bool> smooth-here;
        in property <bool> smooth-dnd;
        in property <bool> smooth-osd;
        in property <bool> smooth-notifs;
        in property <bool> smooth-shots;
        in property <string> version;
        in property <int> language;
        // key as stored in state.json ("theme", "accentMode", ...), option index
        callback choose(string, int);
        callback own-accent-pick();
        // the installed fonts while their list is open ("" = Windows' own), and the one picked
        in property <[string]> fonts;
        in-out property <bool> font-list-open;
        callback font-list(bool);
        callback font-pick(string);
        // key as stored in state.json ("hoverOpen", ...)
        callback toggle(string);
        callback reset-layout();
        callback clear-clips();
        callback quit();
    }

    // .sline with a .seg on the right.
    component SegLine inherits HorizontalLayout {
        in property <string> text;
        in property <[string]> items;
        in property <int> sel;
        callback chosen(int);
        callback focus-in(length, length);
        min-height: 31px;
        spacing: 8px;
        Text {
            text: root.text;
            color: Theme.txt;
            vertical-alignment: center;
            horizontal-stretch: 1;
            overflow: elide;
        }
        VerticalLayout {
            alignment: center;
            Seg {
                pad: 14px;
                items: root.items;
                sel: root.sel;
                chosen(i) => { root.chosen(i); }
                focus-in => { root.focus-in(root.absolute-position.y, root.height); }
            }
        }
    }

    // Where the accent comes from: Windows, the wallpaper, one of the colours, or the user's own.
    component AccentDot inherits Rectangle {
        in property <string> name;
        in property <color> fill;
        // a glyph instead of a colour
        in property <string> icon;
        in property <bool> on;
        callback clicked();
        callback focus-in(length, length);
        width: 26px;
        height: 28px;
        accessible-role: button;
        accessible-label: root.name + (root.on ? (Lang.en ? ", selected" : ", seçili") : "");
        accessible-action-default => { root.clicked(); }
        property <float> s: touch.pressed ? 0.88 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        // the ring of the chosen one
        Rectangle {
            x: 1px;
            y: 2px;
            width: 24px;
            height: 24px;
            border-radius: 12px;
            border-width: 2px;
            border-color: Theme.txt;
            opacity: root.on ? 1 : 0;
            animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: 18px * root.s;
            height: self.width;
            border-radius: self.width / 2;
            background: root.icon == "" ? root.fill : touch.has-hover ? Theme.key-h : Theme.key;
            if root.icon != "": Icon {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                width: 11px;
                height: 11px;
                weight: 2.2;
                d: root.icon;
                tint: Theme.txt;
            }
        }
        if keys.has-focus: FocusRing { radius: 13px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            changed has-focus => { if self.has-focus { root.focus-in(root.absolute-position.y, root.height); } }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.name; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; above: true; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .sline with a slider on the right, 0..100.
    component SliderLine inherits HorizontalLayout {
        in property <string> text;
        in property <int> value;
        in property <int> max: 100;
        // what a drag rounds to, and an arrow key moves by
        in property <int> step: 1;
        in property <int> key-step: 5;
        in property <string> shown: Lang.en ? root.value + "%" : "%" + root.value;
        in property <bool> enabled: true;
        callback set(int);
        callback focus-in(length, length);
        min-height: 31px;
        spacing: 8px;
        opacity: root.enabled ? 1 : 0.4;
        Text {
            text: root.text;
            color: Theme.txt;
            vertical-alignment: center;
            horizontal-stretch: 1;
            overflow: elide;
        }
        bar := Rectangle {
            width: 180px;
            property <length> span: self.width - 16px;
            function put(v: int) {
                if root.enabled && Math.clamp(v, 0, root.max) != root.value { root.set(Math.clamp(v, 0, root.max)); }
            }
            accessible-role: slider;
            accessible-label: root.text;
            accessible-enabled: root.enabled;
            accessible-value: root.value;
            accessible-value-minimum: 0;
            accessible-value-maximum: root.max;
            accessible-value-step: root.key-step;
            accessible-action-increment => { self.put(root.value + root.key-step); }
            accessible-action-decrement => { self.put(root.value - root.key-step); }
            Rectangle {
                x: 0px;
                y: (parent.height - self.height) / 2;
                height: 6px;
                border-radius: 3px;
                background: Theme.key;
                Rectangle {
                    x: 0px;
                    width: knob.x + 8px;
                    border-radius: 3px;
                    background: Theme.accent;
                }
            }
            knob := Rectangle {
                x: bar.span * root.value / root.max;
                y: (parent.height - self.height) / 2;
                width: 16px;
                height: 16px;
                border-radius: 8px;
                background: #ffffff;
                border-width: Theme.dark ? 0px : Theme.hair;
                border-color: #00000040;
            }
            if keys.has-focus: FocusRing { radius: 10px; w: bar.width; h: bar.height; }
            keys := FocusScope {
                focus-on-click: false;
                enabled: root.enabled;
                changed has-focus => { if self.has-focus { root.focus-in(root.absolute-position.y, root.height); } }
                key-pressed(e) => {
                    if e.text == Key.LeftArrow || e.text == Key.DownArrow {
                        bar.put(root.value - root.key-step);
                        return accept;
                    }
                    if e.text == Key.RightArrow || e.text == Key.UpArrow {
                        bar.put(root.value + root.key-step);
                        return accept;
                    }
                    reject
                }
            }
            ta := TouchArea {
                enabled: root.enabled;
                mouse-cursor: MouseCursor.pointer;
                function follow() { bar.put(Math.round((self.mouse-x - 8px) / bar.span * root.max / root.step) * root.step); }
                pointer-event(e) => {
                    if e.button == PointerEventButton.left && e.kind == PointerEventKind.down { self.follow(); }
                }
                moved => { if self.pressed { self.follow(); } }
            }
        }
        VerticalLayout {
            alignment: center;
            Num { width: 38px; align: 1; text: root.shown; ink: Theme.sub; font-size: 12.5px; font-weight: 400; }
        }
    }

    // A small round button in the corner of a page: only its icon, the name comes up on hover. One
    // that throws something away (`ask`) opens up on the first press and says so; only the second
    // press does it. Left alone, it closes again.
    component CornerBtn inherits Rectangle {
        in property <string> text;
        in property <string> icon;
        in property <string> ask;
        in property <bool> warn;
        callback clicked();
        property <bool> armed;
        property <bool> hot: touch.has-hover || self.armed;
        property <color> ink: self.armed || (self.hot && root.warn) ? Theme.err : self.hot ? Theme.txt : Theme.sub-solid;
        function press() {
            if root.ask != "" && !root.armed {
                root.armed = true;
            } else {
                root.armed = false;
                root.clicked();
            }
        }
        Timer { interval: 3s; running: root.armed; triggered => { root.armed = false; } }
        height: 30px;
        width: root.armed ? said.preferred-width + 44px : 30px;
        animate width { duration: Theme.d-follow; easing: Ease.close; }
        accessible-role: button;
        accessible-label: root.armed ? root.ask : root.text;
        accessible-action-default => { root.press(); }
        property <float> s: touch.pressed ? 0.9 : 1;
        animate s { duration: touch.pressed ? Theme.d-press : Theme.d-follow; easing: touch.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: self.height / 2;
            background: root.hot ? Theme.key-h : Theme.key;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Rectangle {
            clip: true;
            Icon { x: 8px; y: 8px; width: 14px; height: 14px; d: root.icon; tint: root.ink; }
            said := Text {
                x: 30px;
                height: parent.height;
                visible: root.width > 31px;
                text: root.ask;
                color: root.ink;
                font-size: 12px;
                font-weight: 600;
                vertical-alignment: center;
            }
        }
        if keys.has-focus: FocusRing { radius: 15px; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.press();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: root.width; height: root.height; text: root.text; on: touch.has-hover || keys.has-focus; pressed: touch.pressed; above: true; }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.press(); }
        }
    }

    // A name in the settings' side menu. The mark behind the chosen one is the menu's own: it
    // glides from one name to the next.
    component SetTab inherits Rectangle {
        in property <int> at;
        in property <string> text;
        in property <string> icon;
        in property <bool> filled;
        callback again();
        property <bool> on: Prefs.section == root.at;
        y: root.at * 36px;
        height: 34px;
        border-radius: Theme.r-row;
        background: touch.has-hover && !root.on ? Theme.tile : transparent;
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        accessible-role: tab;
        accessible-label: root.text;
        accessible-item-selected: root.on;
        accessible-action-default => { Prefs.section = root.at; }
        Icon { x: 11px; y: 9px; width: 16px; height: 16px; d: root.icon; tint: root.on ? Theme.txt : Theme.sub-solid; }
        // half of the disc: light and dark
        if root.filled: Path {
            x: 11px;
            y: 9px;
            width: 16px;
            height: 16px;
            viewbox-width: 24;
            viewbox-height: 24;
            commands: "M12 3a9 9 0 0 1 0 18z";
            fill: root.on ? Theme.txt : Theme.sub-solid;
        }
        Text {
            x: 37px;
            width: parent.width - self.x - 6px;
            height: parent.height;
            text: root.text;
            color: Theme.txt;
            font-size: 13px;
            font-weight: root.on ? 600 : 400;
            vertical-alignment: center;
            overflow: elide;
        }
        if keys.has-focus: FocusRing { radius: Theme.r-row; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    Prefs.section = root.at;
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { Prefs.section = root.at; root.again(); }
        }
    }

    // Between two settings.
    component SetRule inherits Rectangle {
        height: Theme.hair;
        background: Theme.panel-line;
    }

    // One shortcut: its letter on a key, what it does, its switch.
    component KeyLine inherits Rectangle {
        in property <KeyRow> r;
        callback focus-in(length, length);
        Rectangle {
            x: 0px;
            y: (parent.height - self.height) / 2;
            width: 22px;
            height: 22px;
            border-radius: 6px;
            background: Theme.tile-a;
            Text {
                text: root.r.key;
                color: root.r.on && root.r.note == "" ? Theme.txt : Theme.dim;
                font-size: 12px;
                font-weight: 600;
            }
        }
        VerticalLayout {
            x: 31px;
            width: parent.width - self.x - 46px;
            alignment: center;
            Text {
                text: root.r.name;
                color: root.r.on ? Theme.txt : Theme.sub;
                overflow: elide;
            }
            if root.r.note != "": Text {
                text: root.r.note;
                color: Theme.warn;
                font-size: 11px;
                overflow: elide;
            }
        }
        Switch {
            x: parent.width - self.width;
            y: (parent.height - self.height) / 2;
            on: root.r.on;
            label: root.r.name + ", Ctrl+Alt+" + root.r.key + (root.r.note != "" ? ", " + root.r.note : "");
            toggled => { Prefs.toggle-key(root.r.id); }
            focus-in => { root.focus-in(root.absolute-position.y, root.height); }
        }
    }

    // One installed font; picking it changes the whole island at once, which is the preview.
    component FontLine inherits Rectangle {
        in property <string> family;
        callback focus-in(length, length);
        property <bool> on: Prefs.font == root.family;
        property <string> name: root.family == "" ? "Segoe UI" : root.family;
        height: 31px;
        accessible-role: button;
        accessible-label: root.name + (root.on ? (Lang.en ? ", selected" : ", seçili") : "");
        accessible-action-default => { Prefs.font-pick(root.family); }
        Rectangle {
            x: 0px;
            y: 1px;
            height: 29px;
            border-radius: Theme.r-ctl;
            background: root.on ? Theme.tile-a : touch.has-hover ? Theme.tile : transparent;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        Text {
            x: 10px;
            width: parent.width - 20px;
            height: parent.height;
            text: root.name;
            color: Theme.txt;
            font-weight: root.on ? 600 : 400;
            vertical-alignment: center;
            overflow: elide;
        }
        if keys.has-focus: FocusRing { radius: Theme.r-ctl; w: root.width; h: root.height; }
        keys := FocusScope {
            focus-on-click: false;
            changed has-focus => { if self.has-focus { root.focus-in(root.absolute-position.y, root.height); } }
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    Prefs.font-pick(root.family);
                    return accept;
                }
                reject
            }
        }
        touch := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { Prefs.font-pick(root.family); }
        }
    }

    // Sections on the left, the chosen one's rows on the right, what acts on the whole island in
    // the corner. Every section fits without scrolling in the compact panel.
    component SettingsPage inherits Rectangle {
        callback go-spotify();
        // Tab moves focus row by row but the Flickable does not follow it, so a row below the
        // fold would take focus out of sight. Scroll just enough to show it (8px margin).
        function reveal(top: length, h: length) {
            let rel = top - sf.absolute-position.y;
            let range = max(0px, sf.content-height - sf.height);
            if rel < 0 {
                sf.content-y = min(0px, sf.content-y - rel + 8px);
            } else if rel + h > sf.height {
                sf.content-y = max(-range, sf.content-y - (rel + h - sf.height) - 8px);
            }
        }
        // The new section's rows come in while the mark is still on its way.
        property <int> section: Prefs.section;
        property <bool> in: true;
        property <float> k: root.in ? 1 : 0;
        property <float> seen;
        animate k { duration: root.in ? Theme.d-in : 0ms; easing: Ease.out; }
        changed section => {
            root.show-fonts(false);
            root.come-in();
        }
        function come-in() {
            sf.content-y = 0;
            root.in = false;
            // read at 0 before it is sent off, or the change would not animate
            root.seen = root.k;
            root.in = true;
        }
        // The list of fonts instead of the look's rows.
        property <bool> fonts;
        property <int> fonts-n: Prefs.fonts.length;
        changed fonts-n => { if self.fonts-n > 0 { root.come-in(); } }
        function show-fonts(open: bool) {
            if open != root.fonts {
                root.fonts = open;
                Prefs.font-list(open);
                root.come-in();
            }
        }
        Rectangle {
            x: 0px;
            y: 0px;
            width: 142px;
            accessible-role: tab-list;
            Rectangle {
                x: 0px;
                y: Prefs.section * 36px;
                animate y { duration: Theme.d-follow; easing: Ease.follow; }
                height: 34px;
                border-radius: Theme.r-row;
                background: Theme.tile-a;
            }
            SetTab { at: 0; text: Lang.en ? "Look" : "Görünüm"; icon: "M21 12a9 9 0 1 1-18 0a9 9 0 1 1 18 0"; filled: true; again => { root.show-fonts(false); } }
            SetTab { at: 1; text: Lang.en ? "Glass" : "Cam"; icon: "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3zM8 11.5l3.5-3.5M8.5 16l7.5-7.5"; }
            SetTab { at: 2; text: Lang.en ? "Island" : "Ada"; icon: "M8 7h8a5 5 0 0 1 0 10H8A5 5 0 0 1 8 7z"; }
            SetTab { at: 3; text: Lang.en ? "Closed island" : "Kapalı ada"; icon: "M4 5h16M9 10h6a3.5 3.5 0 0 1 0 7H9a3.5 3.5 0 0 1 0-7z"; }
            SetTab { at: 4; text: Lang.en ? "Media" : "Medya"; icon: "M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0M21 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0"; }
            SetTab { at: 5; text: Lang.en ? "Notifications" : "Bildirimler"; icon: "M6 9a6 6 0 0 1 12 0c0 6 2 7 2 7H4s2-1 2-7M10 20h4"; }
            SetTab { at: 6; text: Lang.en ? "General" : "Genel"; icon: "M4 7h10M18 7h2M4 17h2M10 17h10M18 7a2 2 0 1 1-4 0a2 2 0 1 1 4 0M10 17a2 2 0 1 1-4 0a2 2 0 1 1 4 0"; }
            SetTab { at: 7; text: Lang.en ? "Shortcuts" : "Kısayollar"; icon: "M4 6h16a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2zM6 10h0.1M10 10h0.1M14 10h0.1M18 10h0.1M8 14h8"; }
        }
        if root.fonts: HorizontalLayout {
            x: 150px;
            y: 0px;
            height: 30px;
            spacing: 8px;
            alignment: start;
            CornerBtn {
                text: Lang.en ? "Back" : "Geri";
                icon: "M15 18l-6-6 6-6";
                clicked => { root.show-fonts(false); }
            }
            Text { text: Lang.en ? "Typeface" : "Yazı tipi"; color: Theme.txt; font-weight: 600; vertical-alignment: center; }
        }
        sf := Scroller {
            x: 150px;
            y: root.fonts ? 38px : 0px;
            marked: root.fonts;
            width: root.width - self.x;
            height: root.height - 38px - self.y;
            content-height: card.height;
            card := Rectangle {
                y: 0px;
                width: sf.width;
                height: Math.max(sf.height, rows.preferred-height);
                border-radius: Theme.r-card;
                background: Theme.tile;
                rows := VerticalLayout {
                    y: 0px;
                    height: self.preferred-height;
                    padding-left: 12px;
                    padding-right: 10px;
                    padding-top: 4px;
                    padding-bottom: 4px;
                    opacity: root.k;
                    if root.fonts: Rectangle {
                        height: Math.ceil(Prefs.fonts.length / 2) * 31px;
                        for f[i] in Prefs.fonts: FontLine {
                            x: Math.mod(i, 2) == 0 ? 0px : parent.width / 2 + 4px;
                            y: Math.floor(i / 2) * 31px;
                            width: parent.width / 2 - 4px;
                            family: f;
                            focus-in(t, h) => { root.reveal(t, h); }
                        }
                    }
                    if Prefs.section == 0 && !root.fonts: VerticalLayout {
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Theme" : "Tema";
                            items: Lang.en ? ["Auto", "Dark", "Light"] : ["Otomatik", "Koyu", "Açık"];
                            sel: Prefs.theme;
                            chosen(i) => { Prefs.choose("theme", i); }
                        }
                        SetRule { }
                        HorizontalLayout {
                            min-height: 31px;
                            Text { text: Lang.en ? "Accent colour" : "Vurgu rengi"; color: Theme.txt; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                            VerticalLayout {
                                alignment: center;
                                HorizontalLayout {
                                    AccentDot {
                                        name: Lang.en ? "As in Windows" : "Windows’taki gibi";
                                        icon: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z";
                                        on: Prefs.accent == 0;
                                        clicked => { Prefs.choose("accent", 0); }
                                        focus-in(t, h) => { root.reveal(t, h); }
                                    }
                                    AccentDot {
                                        name: Lang.en ? "From the wallpaper" : "Duvar kâğıdından";
                                        icon: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM3 16l5-5 5 5 3-3 5 5";
                                        on: Prefs.accent == 1;
                                        clicked => { Prefs.choose("accent", 1); }
                                        focus-in(t, h) => { root.reveal(t, h); }
                                    }
                                    for c[i] in Prefs.accents: AccentDot {
                                        name: Lang.en
                                            ? ["Orange", "Yellow", "Green", "Teal", "Blue", "Purple", "Pink", "Coral"][i]
                                            : ["Turuncu", "Sarı", "Yeşil", "Turkuaz", "Mavi", "Mor", "Pembe", "Mercan"][i];
                                        fill: c;
                                        on: Prefs.accent == i + 2;
                                        clicked => { Prefs.choose("accent", i + 2); }
                                        focus-in(t, h) => { root.reveal(t, h); }
                                    }
                                    AccentDot {
                                        name: Lang.en ? "Your own colour" : "Kendi rengin";
                                        fill: Prefs.own-accent;
                                        icon: self.on ? "" : "M12 5v14M5 12h14";
                                        on: Prefs.accent == -1;
                                        clicked => { Prefs.own-accent-pick(); }
                                        focus-in(t, h) => { root.reveal(t, h); }
                                    }
                                }
                            }
                        }
                        SetRule { }
                        HorizontalLayout {
                            min-height: 31px;
                            spacing: 6px;
                            Text { text: Lang.en ? "Typeface" : "Yazı tipi"; color: Theme.txt; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                            VerticalLayout {
                                alignment: center;
                                Btn {
                                    height: 26px;
                                    radius: 13px;
                                    text: Prefs.font == "" ? "Segoe UI" : Prefs.font;
                                    clicked => { root.show-fonts(true); }
                                }
                            }
                        }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Shape" : "Görünüm şekli";
                            items: Lang.en ? ["Notch", "Capsule"] : ["Çentik", "Kapsül"];
                            sel: Prefs.shape;
                            chosen(i) => { Prefs.choose("shape", i); }
                        }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Size" : "Boyut";
                            items: Lang.en ? ["88%", "100%", "114%", "130%"] : ["%88", "%100", "%114", "%130"];
                            sel: Prefs.island-size;
                            chosen(i) => { Prefs.choose("islandSize", i); }
                        }
                        SetRule { }
                        HorizontalLayout {
                            spacing: 8px;
                            SegLine {
                                horizontal-stretch: 1;
                                focus-in(t, h) => { root.reveal(t, h); }
                                text: Lang.en ? "Motion" : "Hareket";
                                items: Lang.en ? ["Springy", "Calm"] : ["Esnek", "Sakin"];
                                sel: Prefs.motion-style;
                                chosen(i) => { Prefs.choose("motionStyle", i); }
                            }
                            VerticalLayout {
                                alignment: center;
                                Seg {
                                    pad: 14px;
                                    items: Lang.en ? ["Slow", "Normal", "Fast"] : ["Yavaş", "Normal", "Hızlı"];
                                    sel: Prefs.motion-speed;
                                    chosen(i) => { Prefs.choose("motionSpeed", i); }
                                    focus-in => { root.reveal(self.absolute-position.y, self.height); }
                                }
                            }
                        }
                    }
                    if Prefs.section == 1: VerticalLayout {
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Background" : "Arka plan";
                            items: Lang.en ? ["Live glass", "Wallpaper", "Solid"] : ["Canlı cam", "Duvar kâğıdı", "Düz renk"];
                            sel: Prefs.see-through ? Prefs.glass : 2;
                            chosen(i) => { Prefs.choose("glass", i); }
                        }
                        SetRule { }
                        SliderLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Transparency" : "Saydamlık";
                            value: Prefs.transparency;
                            enabled: Prefs.see-through && Prefs.glass != 2;
                            set(v) => { Prefs.choose("transparency", v); }
                        }
                        SetRule { }
                        SliderLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Shadows" : "Gölgeler";
                            value: Prefs.shadows;
                            step: 5;
                            set(v) => { Prefs.choose("shadows", v); }
                        }
                        SetRule { }
                        SliderLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Round corners" : "Köşe yuvarlaklığı";
                            value: Prefs.corners;
                            step: 5;
                            set(v) => { Prefs.choose("corners", v); }
                        }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Border" : "Kenarlık";
                            items: Lang.en ? ["Off", "Normal", "Clearer"] : ["Kapalı", "Normal", "Belirgin"];
                            sel: Prefs.border;
                            chosen(i) => { Prefs.choose("border", i); }
                        }
                    }
                    if Prefs.section == 2: VerticalLayout {
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Position" : "Konum";
                            items: Lang.en ? ["Left", "Centre", "Right"] : ["Sol", "Orta", "Sağ"];
                            sel: Prefs.position;
                            chosen(i) => { Prefs.choose("position", i); }
                        }
                        SetRule { }
                        SliderLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Capsule’s distance from the edge" : "Kapsülün kenardan uzaklığı";
                            value: Prefs.distance;
                            max: 24;
                            key-step: 1;
                            shown: Prefs.distance + " px";
                            enabled: Prefs.shape == 1;
                            set(v) => { Prefs.choose("distance", v); }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Open on hover" : "Üzerine gelince aç"; on: Prefs.hover-open; toggled => { Prefs.toggle("hoverOpen"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Always on top" : "Her zaman üstte"; on: Prefs.on-top; toggled => { Prefs.toggle("onTop"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Hides the island while a game or video is full screen" : "Oyun veya video tam ekrandayken adayı gizler"; text: Lang.en ? "Hide in full screen" : "Tam ekranda gizle"; on: Prefs.hide-fullscreen; toggled => { Prefs.toggle("hideFullscreen"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "The weather now, left on the main page (Open-Meteo)" : "Ana ekranın solunda o anki hava durumu (Open-Meteo)"; text: Lang.en ? "Weather card" : "Hava durumu kartı"; on: Prefs.weather; toggled => { Prefs.toggle("weather"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Show the timer on the island" : "Zamanlayıcıyı adada göster"; on: Prefs.timer-pill; toggled => { Prefs.toggle("timerPill"); } }
                        if Claude.here: SetRule { }
                        if Claude.here: SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "A bubble next to the island while Claude Code works: its state, permission requests and questions. This adds hooks to Claude’s settings file; turning it off removes them" : "Claude Code çalışırken adanın yanında bir balon: durumu, izin istekleri ve soruları. Bunun için Claude’un ayar dosyasına kanca eklenir, kapatınca silinir"; text: Lang.en ? "Claude status" : "Claude durumu"; on: Claude.enabled; toggled => { Claude.switch(); } }
                    }
                    if Prefs.section == 3: VerticalLayout {
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "On: shows the time and battery. Off: hides until the cursor reaches the top edge." : "Açıkken saat ve pil görünür. Kapalıyken imleç üst kenara gelene kadar gizlenir."; text: Lang.en ? "Always show" : "Her zaman göster"; on: Prefs.always-show; toggled => { Prefs.toggle("alwaysShow"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "With “Always show” off: a short line where the island is; it grows and turns yellow when a notification comes" : "“Her zaman göster” kapalıyken adanın yerini kısa bir çizgi gösterir; bildirim gelince uzar ve sararır"; text: Lang.en ? "Thin line while hidden" : "Gizliyken ince çizgi"; on: Prefs.hidden-line; toggled => { Prefs.toggle("hiddenLine"); } }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Clock" : "Saat";
                            items: Lang.en ? ["24 hours", "12 hours"] : ["24 saat", "12 saat"];
                            sel: Prefs.clock12 ? 1 : 0;
                            chosen(i) => { if (i == 1) != Prefs.clock12 { Prefs.toggle("clock12"); } }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Show seconds" : "Saniyeyi göster"; on: Prefs.clock-seconds; toggled => { Prefs.toggle("clockSeconds"); } }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Date" : "Tarih";
                            items: [Lang.en ? "Off" : "Kapalı", Prefs.date-short, Prefs.date-full];
                            sel: Prefs.clock-date;
                            chosen(i) => { Prefs.choose("clockDate", i); }
                        }
                        SetRule { }
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Battery percentage" : "Pil yüzdesi";
                            items: Lang.en ? ["Always", "When low", "Never"] : ["Her zaman", "Azalınca", "Hiç"];
                            sel: Prefs.battery-number;
                            chosen(i) => { Prefs.choose("batteryNumber", i); }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "The closed island’s edge fills as the song goes on" : "Şarkı ilerledikçe kapalı adanın kenarı dolar"; text: Lang.en ? "Song’s progress on the edge" : "Şarkının ilerlemesi kenarda"; on: Prefs.song-line; toggled => { Prefs.toggle("songLine"); } }
                        SetRule { }
                        // What the bubble beside the resting island shows.
                        HorizontalLayout {
                            min-height: 31px;
                            spacing: 6px;
                            Text {
                                text: Lang.en ? "Bubble beside it" : "Yanındaki baloncuk";
                                color: Theme.txt;
                                vertical-alignment: center;
                                horizontal-stretch: 1;
                                overflow: elide;
                            }
                            VerticalLayout {
                                alignment: center;
                                Field {
                                    width: 124px;
                                    height: 28px;
                                    placeholder: Lang.en ? "Your words" : "Kendi yazın";
                                    init => { self.text = Prefs.rest-text; }
                                    edited(t) => { Prefs.rest-words(t); }
                                    changed focused => { if self.focused { root.reveal(self.absolute-position.y, self.height); } }
                                }
                            }
                            VerticalLayout {
                                alignment: center;
                                Chip { width: 54px; text: Lang.en ? "Date" : "Tarih"; on: Prefs.rest-date; clicked => { Prefs.toggle("restDate"); } }
                            }
                            VerticalLayout {
                                alignment: center;
                                Chip { width: Lang.en ? 68px : 54px; text: Lang.en ? "Weather" : "Hava"; on: Prefs.rest-weather; clicked => { Prefs.toggle("restWeather"); } }
                            }
                        }
                    }
                    if Prefs.section == 4: VerticalLayout {
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Show the playing song" : "Çalan şarkıyı göster"; on: Prefs.mini; toggled => { Prefs.toggle("mini"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "On the closed island a song’s name that does not fit slides past" : "Kapalı adaya sığmayan şarkı adı kayarak okunur"; text: Lang.en ? "Scroll long titles" : "Uzun başlıkları kaydır"; on: Prefs.marquee; toggled => { Prefs.toggle("marquee"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "The sound bars and the bass glow; when off they take the accent colour" : "Ses çubukları ve bas dalgası; kapalıyken vurgu rengini alırlar"; text: Lang.en ? "Colour from the album cover" : "Rengi albüm kapağından al"; on: Prefs.album-colour; toggled => { Prefs.toggle("albumColour"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "The media card stays on the right of the main page; when off it sits on the pages like other tiles" : "Medya kartı ana ekranın sağında sabit durur; kapalıyken diğer kutular gibi sayfalarda yer alır"; text: Lang.en ? "Pin media to the right" : "Medyayı sağa sabitle"; on: Prefs.media-pin; toggled => { Prefs.toggle("mediaPin"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "The song’s name and artist are sent to lrclib.net" : "Şarkı adı ve sanatçı lrclib.net'e gönderilir"; text: Lang.en ? "Synced lyrics" : "Senkron şarkı sözleri"; on: Prefs.lyrics; toggled => { Prefs.toggle("lyrics"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "A soft light in the cover’s colour pulses under the closed island with the song’s bass; no sound is recorded" : "Çalan şarkının baslarıyla kapalı hapın altında kapak renginde hafif bir ışık atar; ses kaydedilmez"; text: Lang.en ? "Bass glow" : "Bas dalgası"; on: Prefs.bass; toggled => { Prefs.toggle("bass"); } }
                        SetRule { }
                        HorizontalLayout {
                            min-height: 31px;
                            spacing: 6px;
                            Text { text: Lang.en ? "Song search on Spotify" : "Spotify’da şarkı arama"; color: Theme.txt; vertical-alignment: center; horizontal-stretch: 1; overflow: elide; }
                            VerticalLayout {
                                alignment: center;
                                Btn {
                                    height: 26px;
                                    radius: 13px;
                                    text: Song.linked ? (Lang.en ? "Connected" : "Bağlı") : (Lang.en ? "Connect" : "Bağla");
                                    clicked => { root.go-spotify(); }
                                }
                            }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Volume / brightness indicator" : "Ses / parlaklık göstergesi"; on: Prefs.osd; toggled => { Prefs.toggle("osd"); } }
                    }
                    if Prefs.section == 5: VerticalLayout {
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Shows Windows notifications on the island (they never leave this PC)" : "Windows bildirimlerini adada gösterir (içerik bilgisayardan çıkmaz)"; text: Lang.en ? "Show notifications" : "Bildirimleri göster"; on: Prefs.notifs; toggled => { Prefs.toggle("notifs"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Nesos goes quiet when Do not disturb / Focus is on in Windows" : "Windows'ta Rahatsız etme / Odak açıldığında Nesos da sessize geçer"; text: Lang.en ? "Follow Windows’ do not disturb" : "Windows'un rahatsız etme modunu izle"; on: Prefs.dnd-win; toggled => { Prefs.toggle("dndWin"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "A short note on the island when something is copied (never what it is)" : "Bir şey kopyalandığında adada kısa bir not (içerik gösterilmez)"; text: Lang.en ? "Copy notice" : "Kopyalama bildirimi"; on: Prefs.copy-note; toggled => { Prefs.toggle("copyNote"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "One button on the island for a copied date, price, link, colour or foreign text" : "Kopyalanan tarih, fiyat, bağlantı, renk ya da yabancı metin için adada tek düğme"; text: Lang.en ? "Smart copy" : "Akıllı kopya"; on: Prefs.smart-copy; toggled => { Prefs.toggle("smartCopy"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "A preview on the island after Win+Shift+S: get the text, keep it on the shelf, send it to the phone, drag it" : "Win+Shift+S ile ekran görüntüsü alınca adada önizleme: metni çıkar, rafa ekle, telefona gönder, sürükle"; text: Lang.en ? "Screenshot shortcuts" : "Ekran görüntüsü kısayolları"; on: Prefs.shot-island; toggled => { Prefs.toggle("shotIsland"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Files arriving in Downloads and copies in Explorer" : "İndirilenler klasörüne inen dosyalar ve Gezgin'deki kopyalamalar"; text: Lang.en ? "Download and copy progress" : "İndirme ve kopyalama ilerlemesi"; on: Prefs.progress; toggled => { Prefs.toggle("progress"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Its name and battery when Bluetooth headphones connect" : "Bluetooth kulaklık bağlanınca adı ve pil seviyesi"; text: Lang.en ? "Bluetooth headphone info" : "Bluetooth kulaklık bilgisi"; on: Prefs.bt-info; toggled => { Prefs.toggle("btInfo"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "A green/orange dot while an app uses the camera or the microphone" : "Bir uygulama kamerayı ya da mikrofonu kullanırken adada yeşil/turuncu nokta"; text: Lang.en ? "Camera and microphone dot" : "Kamera ve mikrofon göstergesi"; on: Prefs.privacy; toggled => { Prefs.toggle("privacy"); } }
                    }
                    if Prefs.section == 6: VerticalLayout {
                        SegLine {
                            focus-in(t, h) => { root.reveal(t, h); }
                            text: Lang.en ? "Language" : "Dil";
                            // (a language is called what it calls itself)
                            items: [Lang.en ? "System" : "Sistem", "Türkçe", "English"];
                            sel: Prefs.language;
                            chosen(i) => { Prefs.choose("language", i); }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Start with Windows" : "Başlangıçta aç"; on: Prefs.login; toggled => { Prefs.toggle("login"); } }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Downloads a new version from GitHub in the background and installs it when the app closes" : "Yeni sürümü GitHub'dan arka planda indirir, uygulama kapanınca kurar"; text: Lang.en ? "Update automatically" : "Otomatik güncelle"; on: Prefs.auto-update; toggled => { Prefs.toggle("autoUpdate"); } }
                        if Prefs.smooth-here: SetRule { }
                        if Prefs.smooth-here: Text { height: 30px; text: Lang.en ? "While Smooth runs" : "Smooth açıkken"; color: Theme.sub; font-size: 12.5px; vertical-alignment: center; }
                        if Prefs.smooth-here: SetRule { }
                        if Prefs.smooth-here: SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Nesos goes quiet when Smooth’s do not disturb is on" : "Smooth'ta rahatsız etme açıldığında Nesos da sessize geçer"; text: Lang.en ? "Follow Smooth’s do not disturb" : "Smooth’un rahatsız etme modunu izle"; on: Prefs.smooth-dnd; toggled => { Prefs.toggle("smoothDnd"); } }
                        if Prefs.smooth-here: SetRule { }
                        if Prefs.smooth-here: SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "Smooth shows the volume while it runs; turn this on for the island to show it too" : "Smooth açıkken ses seviyesini o gösterir; bunu açarsan ada da gösterir"; text: Lang.en ? "Volume on the island too" : "Ses göstergesi adada da çıksın"; on: Prefs.smooth-osd; toggled => { Prefs.toggle("smoothOsd"); } }
                        if Prefs.smooth-here: SetRule { }
                        if Prefs.smooth-here: SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "When off, notifications show only in Smooth; Nesos still keeps the history" : "Kapalıyken bildirimler yalnızca Smooth'ta çıkar; geçmişi Nesos yine tutar"; text: Lang.en ? "Notifications on the island too" : "Bildirimler adada da çıksın"; on: Prefs.smooth-notifs; toggled => { Prefs.toggle("smoothNotifs"); } }
                        if Prefs.smooth-here: SetRule { }
                        if Prefs.smooth-here: SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; tip: Lang.en ? "When off, a new screenshot shows only in Smooth" : "Kapalıyken yeni ekran görüntüsü yalnızca Smooth'ta çıkar"; text: Lang.en ? "Screenshots on the island too" : "Ekran görüntüsü adada da çıksın"; on: Prefs.smooth-shots; toggled => { Prefs.toggle("smoothShots"); } }
                    }
                    if Prefs.section == 7: VerticalLayout {
                        Text {
                            height: 26px;
                            text: Lang.en ? "Ctrl + Alt + the letter, from anywhere" : "Ctrl + Alt + harf, her yerden çalışır";
                            color: Theme.sub;
                            font-size: 12.5px;
                            vertical-alignment: center;
                        }
                        SetRule { }
                        // Two columns, read downwards.
                        Rectangle {
                            height: 6 * 31px;
                            for r[i] in Prefs.keys: KeyLine {
                                x: i < 6 ? 0px : parent.width / 2 + 8px;
                                y: Math.mod(i, 6) * 31px;
                                width: parent.width / 2 - 8px;
                                height: 31px;
                                r: r;
                                focus-in(t, h) => { root.reveal(t, h); }
                            }
                        }
                        SetRule { }
                        SwitchLine { focus-in(t, h) => { root.reveal(t, h); } min-height: 31px; text: Lang.en ? "Wheel over the closed island changes the volume" : "Kapalı ada üstünde tekerlek sesi değiştirir"; on: Prefs.wheel-volume; toggled => { Prefs.toggle("wheelVolume"); } }
                    }
                }
            }
        }
        HorizontalLayout {
            y: root.height - self.height;
            height: 30px;
            alignment: end;
            spacing: 8px;
            CornerBtn {
                text: Lang.en ? "Edit tiles" : "Kutuları düzenle";
                icon: "M5 3h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM15 3h4a2 2 0 0 1 2 2v1a2 2 0 0 1-2 2h-4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM15 10h4a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM5 13h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2z";
                clicked => { Edit.start(); }
            }
            CornerBtn {
                text: Lang.en ? "Reset the layout" : "Düzeni sıfırla";
                ask: Lang.en ? "Reset the layout?" : "Düzen sıfırlansın mı?";
                icon: Ic.undo;
                clicked => { Prefs.reset-layout(); }
            }
            CornerBtn {
                text: Lang.en ? "Clear the clipboard" : "Panoyu temizle";
                ask: Lang.en ? "Clear the clipboard?" : "Pano temizlensin mi?";
                icon: "M7 20h13M5 16l9-11 6 5-8 10H8z";
                clicked => { Prefs.clear-clips(); }
            }
            CornerBtn {
                text: Lang.en ? "Quit" : "Çıkış";
                icon: "M12 3v9M6.5 6.5a7.5 7.5 0 1 0 11 0";
                warn: true;
                clicked => { Prefs.quit(); }
            }
        }
    }

    // ---- tile edit mode (app.js vGrid with ui.edit) ----
    export struct EditPage { n: int, count: int, spare: bool }
    export struct HiddenChip { id: string, name: string }
    export global Edit {
        in property <bool> on;
        in property <[TileData]> tiles;
        in property <[EditPage]> pages;
        in property <[HiddenChip]> hidden;
        // Rust asks the board to bring this page into view (a new page after a drop).
        in property <int> show-page: -1;
        // A tile dropped at board position (x, y), in board content coordinates.
        callback drop(string, length, length);
        callback hide(string);
        // From the tray onto the page in view.
        callback add(string, int);
        // The narrowest a tile can be made, in cells (every tile can be one cell high).
        pure callback least-w(string) -> int;
        // A resize handle moved: try (w, h); returns whether the page still fits.
        callback preview(string, int, int) -> bool;
        callback resize(string, int, int);
        callback done();
        callback start();
    }

    // Board geometry (style.css .pgbox / .pglbl / .page): label + 6 gap + page, 10 between boxes.
    // Cells are the home grid's (compact layout, core::grid::geo: 66 x 50, 6 apart).
    global Board {
        out property <length> cw: 66px;
        out property <length> ch: 50px;
        out property <length> gap: 6px;
        out property <length> px: self.cw + self.gap;
        out property <length> py: self.ch + self.gap;
        out property <length> lbl: 22px;
        out property <length> ph: 3 * self.py - self.gap;
        out property <length> stride: self.lbl + 6px + self.ph + 10px;
    }

    // One tile on the board: draggable to another place or page, "−" removes it, the right
    // edge, bottom edge and corner resize it in whole cells.
    component EditTile inherits Rectangle {
        in property <TileData> data;
        in property <int> index;
        // pointer over this tile while another one is dragged (.tile.drop)
        in property <bool> target;
        // the board's drag state, reported up
        callback drag-start(length, length);
        callback drag-move(length, length);
        callback drag-end(length, length);
        callback drag-cancel();
        out property <bool> lifted: mv.dragging;
        out property <bool> sizing: rs-e.pressed || rs-s.pressed || rs-se.pressed;

        // FLIP-like glide when tiles move out of the way (edit only)
        animate x, y, width, height { duration: Theme.reduce-motion ? 1ms : 300ms; easing: cubic-bezier(0.2, 0.9, 0.25, 1); }
        opacity: mv.dragging ? 0.35 : root.data.dim ? 0.4 : 1;
        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }

        Tile {
            width: parent.width;
            height: parent.height;
            data: root.data;
            index: root.index;
            // read-only while arranging: the overlay below takes every click
        }
        if root.target: Rectangle {
            border-radius: Theme.r-tile;
            border-width: 2px;
            border-color: Theme.accent;
        }
        if root.sizing: Rectangle {
            border-radius: Theme.r-tile;
            border-width: 2px;
            border-color: root.fits ? Theme.accent : #ff9f0a;
        }
        // Drag to move. Press, then 5 px of travel starts the drag (a plain click does nothing).
        mv := TouchArea {
            property <bool> dragging;
            mouse-cursor: self.dragging ? MouseCursor.grabbing : MouseCursor.grab;
            moved => {
                if !self.dragging && (Math.abs(self.mouse-x - self.pressed-x) > 5px || Math.abs(self.mouse-y - self.pressed-y) > 5px) {
                    self.dragging = true;
                    root.drag-start(self.pressed-x, self.pressed-y);
                }
                if self.dragging { root.drag-move(self.mouse-x, self.mouse-y); }
            }
            pointer-event(e) => {
                if e.kind == PointerEventKind.up && self.dragging {
                    self.dragging = false;
                    root.drag-end(self.mouse-x, self.mouse-y);
                }
                if e.kind == PointerEventKind.cancel && self.dragging {
                    self.dragging = false;
                    root.drag-cancel();
                }
            }
        }

        // Resize: snaps to cells; the tag says the size, amber when the page overflows. The
        // pointer is followed in window coordinates: the tile (and the handle on it) moves and
        // grows while the size is tried out.
        property <int> w0;
        property <int> h0;
        property <int> cw: root.data.w;
        property <int> ch: root.data.h;
        property <bool> fits: true;
        property <length> ax0;
        property <length> ay0;
        function begin-size(px: length, py: length) {
            root.w0 = root.data.w;
            root.h0 = root.data.h;
            root.cw = root.w0;
            root.ch = root.h0;
            root.fits = true;
            root.ax0 = px;
            root.ay0 = py;
        }
        function try-size(px: length, py: length, ax: int) {
            // ax: 0 = right edge, 1 = bottom edge, 2 = corner
            let w = ax == 1 ? root.w0 : Math.max(Edit.least-w(root.data.id), Math.min(4, Math.round((root.w0 * Board.px + px - root.ax0) / Board.px)));
            let h = ax == 0 ? root.h0 : Math.max(1, Math.min(3, Math.round((root.h0 * Board.py + py - root.ay0) / Board.py)));
            if w != root.cw || h != root.ch {
                root.cw = w;
                root.ch = h;
                root.fits = Edit.preview(root.data.id, w, h);
            }
        }
        function end-size() {
            Edit.resize(root.data.id, root.cw, root.ch);
        }
        rs-e := TouchArea {
            x: parent.width - 7px;
            y: 14px;
            width: 12px;
            height: Math.max(0px, parent.height - 28px);
            mouse-cursor: MouseCursor.ew-resize;
            pointer-event(e) => {
                if e.kind == PointerEventKind.down { root.begin-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y); }
                if e.kind == PointerEventKind.up { root.end-size(); }
            }
            moved => { root.try-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y, 0); }
            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Drag to resize" : "Boyutlandırmak için sürükle"; on: rs-e.has-hover; pressed: rs-e.pressed; }
            Rectangle {
                x: 4px;
                y: (parent.height - self.height) / 2;
                width: 3px;
                height: rs-e.has-hover ? 26px : 18px;
                animate height { duration: Theme.d-touch; easing: Ease.touch; }
                border-radius: 2px;
                background: Theme.accent;
                opacity: rs-e.has-hover ? 1 : 0.75;
            }
        }
        rs-s := TouchArea {
            x: 14px;
            y: parent.height - 7px;
            width: Math.max(0px, parent.width - 28px);
            height: 12px;
            mouse-cursor: MouseCursor.ns-resize;
            pointer-event(e) => {
                if e.kind == PointerEventKind.down { root.begin-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y); }
                if e.kind == PointerEventKind.up { root.end-size(); }
            }
            moved => { root.try-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y, 1); }
            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Drag to resize" : "Boyutlandırmak için sürükle"; on: rs-s.has-hover; pressed: rs-s.pressed; }
            Rectangle {
                x: (parent.width - self.width) / 2;
                y: 4px;
                width: 18px;
                height: 3px;
                border-radius: 2px;
                background: Theme.accent;
                opacity: rs-s.has-hover ? 1 : 0.45;
            }
        }
        rs-se := TouchArea {
            x: parent.width - 14px;
            y: parent.height - 14px;
            width: 18px;
            height: 18px;
            mouse-cursor: MouseCursor.nwse-resize;
            pointer-event(e) => {
                if e.kind == PointerEventKind.down { root.begin-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y); }
                if e.kind == PointerEventKind.up { root.end-size(); }
            }
            moved => { root.try-size(self.absolute-position.x + self.mouse-x, self.absolute-position.y + self.mouse-y, 2); }
            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Drag to resize" : "Boyutlandırmak için sürükle"; on: rs-se.has-hover; pressed: rs-se.pressed; }
            Path {
                x: 1px;
                y: 1px;
                width: 9px;
                height: 9px;
                viewbox-width: 9;
                viewbox-height: 9;
                commands: "M8 0V4.5A3.5 3.5 0 0 1 4.5 8H0";
                fill: transparent;
                stroke: Theme.accent;
                stroke-width: 2.5px;
            }
        }
        if root.sizing: Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: tag.preferred-width + 18px;
            height: 24px;
            border-radius: 10px;
            background: root.fits ? #000000b8 : #c77700;
            tag := Text {
                text: root.cw + " × " + root.ch;
                color: #ffffff;
                font-size: 12px;
                font-weight: 600;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
        // .rm: remove (to the tray)
        Rectangle {
            x: 4px;
            y: 4px;
            width: 18px;
            height: 18px;
            border-radius: 9px;
            background: Theme.txt;
            drop-shadow-blur: 6px;
            drop-shadow-offset-y: 2px;
            drop-shadow-color: #00000059;
            accessible-role: button;
            accessible-label: Lang.en ? "Remove " + root.data.name : root.data.name + " kaldır";
            property <float> s: rmt.pressed ? 0.85 : rmt.has-hover ? 1.15 : 1;
            animate s { duration: Theme.d-follow; easing: Ease.follow; }
            Icon {
                x: (parent.width - self.width) / 2;
                y: (parent.height - self.height) / 2;
                width: 11px * parent.s;
                height: 11px * parent.s;
                d: Ic.minus;
                tint: Theme.panel-2;
                weight: 2.4;
            }
            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Remove " + root.data.name : root.data.name + " kaldır"; on: rmt.has-hover; pressed: rmt.pressed; }
            rmt := TouchArea {
                mouse-cursor: MouseCursor.pointer;
                clicked => { Edit.hide(root.data.id); }
            }
        }
        if ek.has-focus: FocusRing { radius: Theme.r-tile; w: root.width; h: root.height; }
        // Keyboard: Delete / "−" removes the tile.
        ek := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Delete || e.text == "-" {
                    Edit.hide(root.data.id);
                    return accept;
                }
                reject
            }
        }
    }

    component EditBoard inherits Rectangle {
        // the page box nearest the top of the view (tray chips go there)
        out property <int> cur: Math.max(0, Math.min(Edit.pages.length - 1, Math.round(-fl.content-y / Board.stride)));
        property <bool> dragging;
        property <string> drag-id;
        property <length> gx;
        property <length> gy;
        property <length> grab-x;
        property <length> grab-y;
        property <length> gw;
        property <length> gh;
        property <string> gname;
        property <int> show: Edit.show-page;
        changed show => {
            if self.show >= 0 {
                fl.content-y = Math.max(fl.height - fl.content-height, -self.show * Board.stride + 4px);
            }
        }
        fl := Flickable {
            width: parent.width;
            height: parent.height;
            // Dragging moves tiles here; the board scrolls with the wheel (and near its edges
            // while a tile is dragged).
            interactive: false;
            content-height: Edit.pages.length * Board.stride - 10px + 6px;
            for p[pi] in Edit.pages: Rectangle {
                y: pi * Board.stride;
                height: Board.stride - 10px;
                // .pglbl
                Text {
                    x: 4px;
                    y: 0;
                    height: Board.lbl;
                    text: p.spare ? (Lang.en ? "New page" : "Yeni sayfa") : (Lang.en ? "Page " : "Sayfa ") + p.n;
                    color: p.spare ? Theme.ink : Theme.sub;
                    font-size: 11.5px;
                    font-weight: 600;
                    letter-spacing: 0.35px;
                    vertical-alignment: center;
                    Text {
                        x: parent.preferred-width + 4px;
                        y: 0;
                        height: parent.height;
                        text: p.spare ? (Lang.en ? "· drag a tile here" : "· kutuyu buraya sürükle") : "· " + p.count + (Lang.en ? (p.count == 1 ? " tile" : " tiles") : " kutu");
                        color: Theme.dim;
                        font-size: 11.5px;
                        vertical-alignment: center;
                    }
                }
                // .page.edit (the drop target lights up while a tile is over it)
                Rectangle {
                    property <bool> over: root.dragging && root.gy >= pi * Board.stride && root.gy < (pi + 1) * Board.stride;
                    y: Board.lbl + 6px;
                    height: Board.ph;
                    border-radius: Theme.r-card;
                    border-width: self.over ? 2px : Theme.hair;
                    border-color: self.over ? Theme.accent : Theme.faint;
                    background: self.over ? Theme.accent.with-alpha(0.06) : transparent;
                    animate background { duration: Theme.d-touch; easing: Ease.touch; }
                    if p.count == 0: Text {
                        text: Lang.en ? "Drag tiles here" : "Kutuları buraya sürükle";
                        color: Theme.dim;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                    }
                }
            }
            for t[i] in Edit.tiles: EditTile {
                x: t.col * Board.px;
                y: t.page * Board.stride + Board.lbl + 6px + t.row * Board.py;
                width: t.w * Board.cw + (t.w - 1) * Board.gap;
                height: t.h * Board.ch + (t.h - 1) * Board.gap;
                data: t;
                index: i;
                target: root.dragging && t.id != root.drag-id
                    && root.gx >= self.x && root.gx < self.x + self.width
                    && root.gy >= self.y && root.gy < self.y + self.height;
                drag-start(px, py) => {
                    root.drag-id = t.id;
                    root.gname = t.name;
                    root.grab-x = px;
                    root.grab-y = py;
                    root.gw = self.width;
                    root.gh = self.height;
                    root.gx = self.x + px;
                    root.gy = self.y + py;
                    root.dragging = true;
                }
                drag-move(px, py) => {
                    root.gx = self.x + px;
                    root.gy = self.y + py;
                    // Near the top or bottom edge the board scrolls (only while the pointer
                    // moves: no timer runs for it).
                    let vy = root.gy + fl.content-y;
                    if vy < 46px {
                        fl.content-y = Math.min(0px, fl.content-y + Math.ceil((46px - vy) / 4px) * 1px);
                    } else if vy > fl.height - 46px {
                        fl.content-y = Math.max(fl.height - fl.content-height, fl.content-y - Math.ceil((vy - fl.height + 46px) / 4px) * 1px);
                    }
                }
                drag-end(px, py) => {
                    root.dragging = false;
                    Edit.drop(t.id, self.x + px, self.y + py);
                }
                drag-cancel => { root.dragging = false; }
            }
            // The tile being dragged, under the pointer.
            if root.dragging: Rectangle {
                x: root.gx - root.grab-x;
                y: root.gy - root.grab-y;
                width: root.gw;
                height: root.gh;
                border-radius: Theme.r-tile;
                background: Theme.tile-a;
                border-width: 1.5px;
                border-color: Theme.accent;
                drop-shadow-blur: 18px;
                drop-shadow-offset-y: 8px;
                drop-shadow-color: #00000066;
                opacity: 0.9;
                Text {
                    text: root.gname;
                    color: Theme.txt;
                    font-weight: 600;
                    font-size: 12px;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                    wrap: word-wrap;
                }
            }
        }
    }

    // .hchip: a removed tile; click puts it on the page in view.
    component HiddenChipBtn inherits Rectangle {
        in property <HiddenChip> c;
        callback clicked();
        height: 30px;
        width: hl.preferred-width;
        border-radius: 15px;
        accessible-role: button;
        accessible-label: Lang.en ? "Add " + root.c.name : root.c.name + " ekle";
        property <float> s: ht.pressed ? 0.94 : 1;
        animate s { duration: ht.pressed ? Theme.d-press : Theme.d-follow; easing: ht.pressed ? Ease.touch : Ease.follow; }
        Rectangle {
            x: (parent.width - self.width) / 2;
            y: (parent.height - self.height) / 2;
            width: parent.width * root.s;
            height: parent.height * root.s;
            border-radius: 15px;
            background: ht.has-hover ? Theme.tile-h : Theme.tile;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        hl := HorizontalLayout {
            padding-left: 10px;
            padding-right: 10px;
            spacing: 6px;
            Text { text: root.c.name; color: ht.has-hover ? Theme.txt : Theme.sub; font-size: 12px; vertical-alignment: center; }
            VerticalLayout {
                alignment: center;
                Icon { width: 12px; height: 12px; d: Ic.plus; tint: Theme.ink; }
            }
        }
        if hk.has-focus: FocusRing { radius: 15px; w: root.width; h: root.height; }
        hk := FocusScope {
            focus-on-click: false;
            key-pressed(e) => {
                if e.text == Key.Return || e.text == " " {
                    root.clicked();
                    return accept;
                }
                reject
            }
        }
        Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Add to this page" : "Bu sayfaya ekle"; on: ht.has-hover || hk.has-focus; pressed: ht.pressed; }
        ht := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // .sacts button: icon over a short label, tinted background.
    component ShotBtn inherits Rectangle {
        in property <string> icon;
        in property <string> label;
        callback clicked();
        accessible-role: button;
        accessible-label: root.label;
        accessible-action-default => { root.clicked(); }
        border-radius: 12px;
        background: Theme.txt.with-alpha(t.has-hover ? 0.15 : 0.08);
        animate background { duration: Theme.d-touch; easing: Ease.touch; }
        VerticalLayout {
            alignment: center;
            spacing: 3px;
            HorizontalLayout {
                alignment: center;
                Icon { width: 15px; height: 15px; d: root.icon; tint: Theme.ink; }
            }
            Text {
                text: root.label;
                color: Theme.txt;
                font-size: 10.5px;
                font-weight: 600;
                horizontal-alignment: center;
                overflow: elide;
            }
        }
        t := TouchArea {
            mouse-cursor: MouseCursor.pointer;
            clicked => { root.clicked(); }
        }
    }

    // One line of the shelf's info panel: a label and its value (the row is left out when the
    // value is empty). `tip` shows the whole value when it was shortened.
    component ShelfFact inherits Rectangle {
        in property <string> label;
        in property <string> value;
        in property <string> tip;
        height: 18px;
        Text {
            x: 0;
            width: 70px;
            text: root.label;
            color: Theme.sub;
            font-size: 11.5px;
            vertical-alignment: center;
        }
        Text {
            x: 72px;
            width: parent.width - 72px;
            text: root.value;
            color: Theme.txt;
            font-size: 11.5px;
            horizontal-alignment: right;
            vertical-alignment: center;
            overflow: elide;
        }
        if root.tip != "": Tipper { width: root.width; height: root.height; text: root.tip; on: ft.has-hover; pressed: ft.pressed; }
        ft := TouchArea {}
    }

    // vShelf, list and info panel: the files on the left, the selected one's details and actions
    // on the right. The whole page is the drop zone. On a row a press selects, a double-click
    // opens and a press that moves 5px drags the file out (ondragstart); Up/Down, Enter and
    // Delete come from the panel's key handler.
    component ShelfPage inherits Rectangle {
        property <length> row-h: 44px;
        property <length> gap: 2px;
        // Rust makes the images for these sizes (crate::shelf ROW_ICON, PREVIEW_*).
        property <length> side-w: 220px;
        property <bool> any: Shelf.items.length > 0;

        if !root.any: Rectangle {
            border-radius: Theme.r-card;
            background: Shelf.over ? Theme.accent.with-alpha(0.08) : Theme.tile;
            animate background { duration: Theme.d-touch; easing: Ease.touch; }
            // a dashed frame says "drop it here"; Slint has no dashes, so they are drawn
            Path {
                property <float> w: parent.width / 1px - 16;
                property <float> h: parent.height / 1px - 16;
                x: 8px;
                y: 8px;
                width: self.w * 1px;
                height: self.h * 1px;
                viewbox-width: self.w;
                viewbox-height: self.h;
                // Opaque: parts of a path can be painted twice, and a see-through colour shows it.
                stroke: Shelf.over ? Theme.accent : Theme.dark ? rgb(62, 63, 66) : rgb(202, 203, 207);
                stroke-width: 1.5px;
                fill: transparent;
                commands: Shelf.dashes;
                init => { Shelf.frame(self.w, self.h); }
                // the page is still growing when it is made
                changed w => { Shelf.frame(self.w, self.h); }
                changed h => { Shelf.frame(self.w, self.h); }
            }
            Welcome {
                icon: "M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z";
                title: Lang.en ? "Drop files here" : "Dosyaları buraya bırak";
                text: Lang.en ? "They wait here until you need them. Drag them back out into any window."
                    : "Sürükleyip bıraktıkların, sen alana kadar burada durur. Başka pencereye geri sürüklersin.";
                Btn {
                    width: self.preferred-width;
                    height: 30px;
                    radius: 15px;
                    primary: true;
                    icon: Ic.folder;
                    icon-size: 14px;
                    text: Lang.en ? "Choose files" : "Dosya seç";
                    clicked => { Shelf.browse(); }
                }
            }
        }

        // the list
        if root.any: Rectangle {
            x: 0;
            y: 0;
            width: root.width - root.side-w - 10px;
            height: root.height;
            // A selection moved by the keyboard is scrolled into view.
            property <int> sel: Shelf.sel;
            changed sel => {
                if self.sel * (root.row-h + root.gap) + list.content-y < 0 {
                    list.content-y = -self.sel * (root.row-h + root.gap);
                } else if (self.sel + 1) * (root.row-h + root.gap) - root.gap + list.content-y > list.height {
                    list.content-y = list.height - (self.sel + 1) * (root.row-h + root.gap) + root.gap;
                }
            }
            Text {
                x: 10px;
                y: 0;
                width: parent.width - 20px;
                height: 18px;
                text: Shelf.summary;
                color: Theme.sub;
                font-size: 11.5px;
                vertical-alignment: center;
                overflow: elide;
            }
            list := Scroller {
                y: 22px;
                width: parent.width;
                height: parent.height - 22px;
                content-height: Shelf.items.length * (root.row-h + root.gap) - root.gap;
                // The selection: one frame that glides to the next choice. Like the notification
                // filter chips (key + a thin line).
                Rectangle {
                    visible: Shelf.sel >= 0;
                    y: Shelf.sel * (root.row-h + root.gap);
                    width: list.width;
                    height: root.row-h;
                    opacity: list.soft(self.y, self.height);
                    border-radius: Theme.r-row;
                    border-width: Theme.hair;
                    border-color: Theme.faint;
                    background: Theme.key;
                    animate y { duration: Theme.d-follow; easing: Ease.follow; }
                }
                hl := Glide { border-radius: Theme.r-row; }
                for f[i] in Shelf.items: Rectangle {
                    y: i * (root.row-h + root.gap);
                    width: list.width;
                    height: root.row-h;
                    opacity: list.soft(self.y, self.height);
                    accessible-role: list-item;
                    accessible-label: f.name;
                    accessible-description: f.sub;
                    accessible-item-selected: i == Shelf.sel;
                    accessible-action-default => { Shelf.open(i); }
                    Rectangle {
                        x: 10px;
                        width: 26px;
                        height: 26px;
                        opacity: f.missing ? 0.45 : 1;
                        if f.has-icon: Image {
                            width: parent.width;
                            height: parent.height;
                            source: f.icon;
                            image-fit: contain;
                        }
                        if !f.has-icon: Icon { width: 22px; height: 22px; d: Ic7.doc; tint: Theme.sub; }
                    }
                    Text {
                        x: 46px;
                        y: f.sub == "" ? (parent.height - self.height) / 2 : 5px;
                        width: parent.width - 56px;
                        height: 17px;
                        text: f.name;
                        color: f.missing ? Theme.sub : Theme.txt;
                        font-size: 12.5px;
                        vertical-alignment: center;
                        overflow: elide;
                    }
                    if f.sub != "": Text {
                        x: 46px;
                        y: 23px;
                        width: parent.width - 56px;
                        height: 15px;
                        text: f.sub;
                        color: f.missing ? Theme.err : Theme.sub;
                        font-size: 11px;
                        vertical-alignment: center;
                        overflow: elide;
                    }
                    Tipper { width: parent.width; height: parent.height; text: f.path; on: rt.has-hover; pressed: rt.pressed; }
                    rt := TouchArea {
                        property <bool> dragging;
                        changed has-hover => { hl.hover(i, self.has-hover, parent.x, parent.y, parent.width, parent.height); }
                        mouse-cursor: MouseCursor.grab;
                        double-clicked => { Shelf.open(i); }
                        moved => {
                            if self.pressed && !self.dragging
                                && (Math.abs(self.mouse-x - self.pressed-x) > 5px
                                    || Math.abs(self.mouse-y - self.pressed-y) > 5px) {
                                self.dragging = true;
                                Shelf.drag(i);
                            }
                        }
                        pointer-event(e) => {
                            if e.kind == PointerEventKind.down && e.button == PointerEventButton.left {
                                Shelf.select(i);
                            }
                            if e.kind == PointerEventKind.up || e.kind == PointerEventKind.cancel {
                                self.dragging = false;
                            }
                        }
                    }
                }
            }
        }

        // the selected file
        if root.any: Rectangle {
            x: root.width - root.side-w;
            width: root.side-w;
            height: root.height;
            border-radius: Theme.r-card;
            background: Theme.tile;
            // A picture's thumbnail or the file's icon, made for its size here (drawn 1:1).
            Rectangle {
                x: 12px;
                y: 12px;
                width: parent.width - 24px;
                height: 60px;
                // Rust fits it to this box already; the bounds only guard against overflow.
                if Shelf.has-preview: Image {
                    width: Math.min(Shelf.preview-w, parent.width);
                    height: Math.min(Shelf.preview-h, parent.height);
                    image-fit: contain;
                    source: Shelf.preview;
                    accessible-role: image;
                    accessible-label: Shelf.info.name;
                }
                if !Shelf.has-preview && Shelf.info.missing: Icon { width: 40px; height: 40px; d: Ic7.doc; tint: Theme.dim; }
            }
            VerticalLayout {
                x: 12px;
                y: 80px;
                width: parent.width - 24px;
                height: parent.height - 80px - 34px - 22px;
                alignment: start;
                spacing: 1px;
                // at most two lines: the box is cut there and the text elides on the second
                Rectangle {
                    clip: true;
                    height: Math.min(nm.preferred-height, 36px);
                    nm := Text {
                        width: parent.width;
                        height: parent.height;
                        text: Shelf.info.name;
                        color: Theme.txt;
                        font-size: 13px;
                        font-weight: 600;
                        horizontal-alignment: center;
                        vertical-alignment: top;
                        wrap: word-wrap;
                        overflow: elide;
                    }
                }
                Text {
                    text: Shelf.info.kind;
                    color: Shelf.info.missing ? Theme.err : Theme.sub;
                    font-size: 11.5px;
                    horizontal-alignment: center;
                    overflow: elide;
                }
                Rectangle { height: 7px; }
                if Shelf.info.size != "": ShelfFact { label: Lang.en ? "Size" : "Boyut"; value: Shelf.info.size; }
                if Shelf.info.modified != "": ShelfFact { label: Lang.en ? "Modified" : "Değiştirilme"; value: Shelf.info.modified; }
                if Shelf.info.added != "": ShelfFact { label: Lang.en ? "Added" : "Rafa eklendi"; value: Shelf.info.added; }
                if Shelf.info.dims != "": ShelfFact { label: Lang.en ? "Resolution" : "Çözünürlük"; value: Shelf.info.dims; }
                if Shelf.info.folder != "": ShelfFact {
                    label: Lang.en ? "Location" : "Konum";
                    value: Shelf.info.folder;
                    tip: Shelf.info.folder != Shelf.info.folder-full ? Shelf.info.folder-full : "";
                }
            }
            HorizontalLayout {
                x: 12px;
                y: parent.height - 12px - 34px;
                width: parent.width - 24px;
                height: 34px;
                spacing: 4px;
                if !Shelf.info.missing: Btn {
                    horizontal-stretch: 1;
                    primary: true;
                    text: Lang.en ? "Open" : "Aç";
                    clicked => { Shelf.open(Shelf.sel); }
                }
                if !Shelf.info.missing: IconButton {
                    width: 34px;
                    height: 34px;
                    commands: Ic.folder;
                    tooltip: Lang.en ? "Open the folder" : "Konumu aç";
                    clicked => { Shelf.reveal(Shelf.sel); }
                }
                if !Shelf.info.missing: IconButton {
                    width: 34px;
                    height: 34px;
                    commands: Ic7.phone;
                    tooltip: Lang.en ? "Send to phone" : "Telefona gönder";
                    clicked => { Shelf.share(Shelf.sel); }
                }
                if !Shelf.info.missing: IconButton {
                    width: 34px;
                    height: 34px;
                    commands: Ic6.trash;
                    tooltip: Lang.en ? "Take off the shelf" : "Raftan kaldır";
                    clicked => { Shelf.remove(Shelf.sel); }
                }
                // A missing file can only go.
                if Shelf.info.missing: Btn {
                    horizontal-stretch: 1;
                    icon: Ic6.trash;
                    icon-size: 14px;
                    text: Lang.en ? "Take off the shelf" : "Raftan kaldır";
                    clicked => { Shelf.remove(Shelf.sel); }
                }
            }
        }

        // files dragged over the page (the empty page shows it on its own frame)
        if root.any: Rectangle {
            border-radius: Theme.r-card;
            border-width: 1.5px;
            border-color: Shelf.over ? Theme.accent : transparent;
            background: Shelf.over ? Theme.accent.with-alpha(0.06) : transparent;
            animate border-color, background { duration: Theme.d-touch; easing: Ease.touch; }
        }
        // .smodal: covers the shelf while a file is shared; it stays up (and the server keeps
        // running) when the panel closes, until "Durdur" or 10 minutes.
        if Shelf.sharing: Rectangle {
            border-radius: Theme.r-menu;
            background: Theme.panel-2;
            border-width: Theme.hair;
            border-color: Theme.panel-line;
            // swallows clicks so the cards below stay out of reach
            TouchArea {}
            HorizontalLayout {
                padding-left: 14px;
                padding-right: 14px;
                padding-top: 10px;
                padding-bottom: 10px;
                spacing: 18px;
                alignment: start;
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 168px;
                        height: 168px;
                        Image {
                            width: 100%;
                            height: 100%;
                            source: Shelf.share-qr;
                            accessible-role: image;
                            accessible-label: Lang.en ? "QR code of the file link" : "Dosya bağlantısının QR kodu";
                        }
                    }
                }
                VerticalLayout {
                    alignment: center;
                    spacing: 4px;
                    Text { text: Lang.en ? "Send to phone" : "Telefona gönder"; color: Theme.txt; font-size: 15px; font-weight: 700; }
                    Text { text: Shelf.share-name; color: Theme.sub; font-size: 12.5px; overflow: elide; }
                    Text {
                        text: Lang.en ? "With the phone on the same Wi-Fi, scan the code with its camera to download the file. The link stays open for 10 minutes." : "Telefon aynı Wi-Fi ağındayken kamerayla kodu okut, dosya iner. Bağlantı 10 dakika açık kalır.";
                        color: Theme.sub;
                        font-size: 12.5px;
                        wrap: word-wrap;
                        vertical-stretch: 0;
                    }
                    Text {
                        text: Shelf.share-hits > 0 ? (Lang.en ? "Downloaded " + Shelf.share-hits + (Shelf.share-hits == 1 ? " time" : " times") : Shelf.share-hits + " kez indirildi") : (Lang.en ? "Not downloaded yet" : "Henüz indirilmedi");
                        color: Shelf.share-hits > 0 ? Theme.ink : Theme.dim;
                        font-size: 11.5px;
                        font-weight: Shelf.share-hits > 0 ? 600 : 400;
                    }
                    Text {
                        text: Lang.en ? "If Windows Firewall asks, allow “Private networks” only." : "Windows güvenlik duvarı sorarsa yalnızca “Özel ağlar”a izin ver.";
                        color: Theme.dim;
                        font-size: 11.5px;
                        wrap: word-wrap;
                    }
                    HorizontalLayout {
                        padding-top: 6px;
                        spacing: 8px;
                        alignment: start;
                        Btn { icon: Ic.copy; icon-size: 14px; text: Lang.en ? "Copy the link" : "Bağlantıyı kopyala"; clicked => { Shelf.share-copy(); } }
                        Btn { primary: true; text: Lang.en ? "Stop" : "Durdur"; clicked => { Shelf.share-stop(); } }
                    }
                }
            }
        }
    }

    // vOcr: the text read from the screen, editable, with "Yeniden yakala" and "Kopyala".
    component OcrPage inherits Rectangle {
        VerticalLayout {
            spacing: 10px;
            Rectangle {
                vertical-stretch: 1;
                border-radius: Theme.r-card;
                background: Theme.tile;
                border-width: ed.has-focus ? 1.5px : 0px;
                border-color: Theme.accent.with-alpha(0.6);
                TouchArea {
                    mouse-cursor: MouseCursor.text;
                    clicked => { ed.focus(); }
                }
                fl := Scroller {
                    x: 14px;
                    y: 12px;
                    width: parent.width - 28px;
                    height: parent.height - 24px;
                    content-height: Math.max(self.height, ed.preferred-height);
                    // y: 0, where the caret starts (unset, Slint centres it in the box)
                    if ed.text == "" && ed.preedit-text == "": Text {
                        y: 0;
                        width: parent.width;
                        text: Lang.en ? "No text found in this area. Try a larger or clearer one." : "Bu alanda metin bulunamadı. Daha büyük ya da daha net bir alan seçmeyi dene.";
                        color: Theme.dim;
                        font-size: 13px;
                        wrap: word-wrap;
                    }
                    ed := TextInput {
                        property <int> load: Shot.load;
                        changed load => { self.text = Shot.text; }
                        width: parent.width;
                        height: Math.max(fl.height, self.preferred-height);
                        single-line: false;
                        wrap: word-wrap;
                        color: Theme.txt;
                        font-size: 13px;
                        accessible-label: Lang.en ? "Captured text" : "Yakalanan metin";
                        selection-background-color: Theme.accent.with-alpha(0.4);
                        selection-foreground-color: Theme.txt;
                        init => { self.text = Shot.text; }
                        changed has-focus => { Keyb.typing(self.has-focus); }
                        edited => { Shot.edited(self.text); }
                        cursor-position-changed(p) => {
                            if p.y + fl.content-y < 0 {
                                fl.content-y = -p.y;
                            } else if p.y + 20px + fl.content-y > fl.height {
                                fl.content-y = fl.height - p.y - 20px;
                            }
                        }
                    }
                }
            }
            HorizontalLayout {
                spacing: 8px;
                Text {
                    text: Shot.count;
                    color: Theme.dim;
                    font-size: 12px;
                    vertical-alignment: center;
                    horizontal-stretch: 1;
                    overflow: elide;
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Capture again" : "Yeniden yakala";
                    icon: Ic7.scan;
                    clicked => { Shot.again(); }
                }
                Btn {
                    horizontal-stretch: 0;
                    text: Lang.en ? "Copy" : "Kopyala";
                    icon: Ic.copy;
                    primary: true;
                    clicked => { Shot.copy(ed.text); }
                }
            }
        }
    }

    // ---------- phone link (app.js vPhone / paintPhone) ----------
    global Ic9 {
        out property <string> upload: "M12 15V4M7 9l5-5 5 5M5 20h14";
        out property <string> send: "M22 2 15 22 11 13 2 9zM22 2 11 13";
        out property <string> link: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71";
        out property <string> apple: "M12 6.5c.7-1.6 2-2.5 3.5-2.5M16.8 20c-1 .9-2 1-3 .5-1-.4-1.9-.4-2.9 0-1.1.5-2 .4-3-.5C5.5 17.8 4 14.6 4 11.9 4 8.9 6 7 8.3 7c1.2 0 2.1.6 2.9.6s1.9-.7 3.3-.6c1.6.1 2.9.9 3.6 2.2-1.6 1-2.2 2.4-2 4 .2 1.7 1.3 2.9 2.8 3.4-.5 1.3-1.2 2.4-2.1 3.4z";
        out property <string> android: "M5 16V11a7 7 0 0 1 14 0v5zM8 5.5 6.5 3.5M16 5.5l1.5-2M9.5 10h.01M14.5 10h.01";
        out property <string> lock: "M7 11h10a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-6a2 2 0 0 1 2-2zM8 11V8a4 4 0 0 1 8 0v3";
    }
    export struct PhDev { id: string, name: string, on: bool }
    // A row of the list: `incoming` from the phone, `file` or a message (`title` is the file's
    // name or the text), `meta` "Telefondan · 1,2 MB · 5 dk önce".
    export struct PhItem { id: string, incoming: bool, file: bool, title: string, meta: string }
    export global PhoneLink {
        // 0: not connected yet, 1: pairing QR, 2: a phone is paired
        in property <int> mode;
        in property <string> ip;
        in property <image> qr;
        in property <string> addr;
        in property <bool> paired;
        in property <[PhDev]> devs;
        in property <string> sel;
        in property <string> name;
        in property <string> kind;
        in property <bool> online;
        in property <string> status;
        in property <bool> merge;
        in property <string> merge-name;
        in property <[PhItem]> items;
        in property <bool> sure;
        in property <bool> over;
        // bumped by Rust to empty the message field after a send went out
        in property <int> sent;
        // the name is being typed (set here; Rust clears it when another phone is shown)
        in-out property <bool> editing;
        callback connect();
        callback cancel();
        callback copy-link();
        callback pick-dev(string);
        callback merge-answer(bool);
        callback send(string);
        callback pick-files();
        callback send-clip();
        callback rename(string);
        callback show-qr();
        callback unpair();
        callback open(string);
        callback reveal(string);
        callback remove(string);
        callback copy(string);
        callback open-dir();
    }

    // .pchecks span: a green tick (or a red cross) and a short line.
    component PhCheck inherits HorizontalLayout {
        in property <string> text;
        in property <bool> ok: true;
        spacing: 6px;
        VerticalLayout {
            alignment: center;
            Rectangle {
                width: 15px;
                height: 15px;
                border-radius: 7.5px;
                background: root.ok ? #34c759 : #ff5f57;
                Icon {
                    x: 2.5px;
                    y: 2.5px;
                    width: 10px;
                    height: 10px;
                    d: root.ok ? Ic7.check : Ic.x;
                    tint: root.ok ? #062a12 : #2b0605;
                    weight: 3;
                }
            }
        }
        Text { text: root.text; color: Theme.dim; font-size: 11.5px; vertical-alignment: center; }
    }

    component PhRow inherits Rectangle {
        in property <PhItem> item;
        height: 48px;
        border-radius: Theme.r-row;
        background: Theme.tile;
        accessible-role: list-item;
        accessible-label: root.item.title + ", " + root.item.meta;
        rt := TouchArea { }
        HorizontalLayout {
            padding-left: 10px;
            padding-right: 8px;
            spacing: 10px;
            VerticalLayout {
                alignment: center;
                Rectangle {
                    width: 32px;
                    height: 32px;
                    border-radius: 10px;
                    background: root.item.incoming ? Theme.accent.with-alpha(0.2) : Theme.tile-h;
                    Icon {
                        x: 8.5px;
                        y: 8.5px;
                        width: 15px;
                        height: 15px;
                        d: !root.item.file ? Ic9.send : root.item.incoming ? Ic.down : Ic9.upload;
                        tint: root.item.incoming ? Theme.ink : Theme.sub;
                    }
                }
            }
            VerticalLayout {
                alignment: center;
                horizontal-stretch: 1;
                spacing: 1px;
                Text {
                    text: root.item.title;
                    color: Theme.txt;
                    font-size: 13px;
                    font-weight: root.item.file ? 600 : 400;
                    overflow: elide;
                }
                Text { text: root.item.meta; color: Theme.dim; font-size: 11px; overflow: elide; }
            }
            if root.item.file && root.item.incoming: VerticalLayout {
                alignment: center;
                Btn {
                    height: 28px;
                    text: Lang.en ? "Open" : "Aç";
                    clicked => { PhoneLink.open(root.item.id); }
                }
            }
            if root.item.file && root.item.incoming: VerticalLayout {
                alignment: center;
                IconButton {
                    commands: Ic.folder;
                    glyph: 14px;
                    tooltip: Lang.en ? "Show in folder" : "Klasörde göster";
                    clicked => { PhoneLink.reveal(root.item.id); }
                }
            }
            if root.item.file && !root.item.incoming: Text {
                text: Lang.en ? "Ready on the phone" : "Telefonda indirilebilir";
                color: Theme.dim;
                font-size: 11.5px;
                vertical-alignment: center;
            }
            if !root.item.file: VerticalLayout {
                alignment: center;
                IconButton {
                    commands: Ic.copy;
                    glyph: 14px;
                    tooltip: Lang.en ? "Copy" : "Kopyala";
                    clicked => { PhoneLink.copy(root.item.id); }
                }
            }
            // .px: "Listeden kaldır", shown while the row is hovered (or the button focused)
            VerticalLayout {
                alignment: center;
                x-btn := IconButton {
                    width: 24px;
                    height: 24px;
                    opacity: rt.has-hover || self.hovered ? 1 : 0;
                    commands: Ic.x;
                    glyph: 12px;
                    tooltip: Lang.en ? "Remove from the list" : "Listeden kaldır";
                    clicked => { PhoneLink.remove(root.item.id); }
                }
            }
        }
    }

    component PhonePage inherits Rectangle {
        // ---- not connected yet ----
        if PhoneLink.mode == 0: VerticalLayout {
            alignment: center;
            spacing: 8px;
            HorizontalLayout {
                alignment: center;
                go := Rectangle {
                    width: 112px;
                    height: 112px;
                    border-radius: 56px;
                    accessible-role: button;
                    accessible-label: Lang.en ? "Connect" : "Bağlan";
                    accessible-action-default => { PhoneLink.connect(); }
                    property <float> s: gt.pressed ? 0.94 : 1;
                    animate s { duration: gt.pressed ? Theme.d-press : Theme.d-follow; easing: gt.pressed ? Ease.touch : Ease.follow; }
                    Rectangle {
                        x: (parent.width - self.width) / 2;
                        y: (parent.height - self.height) / 2;
                        width: parent.width * go.s;
                        height: parent.height * go.s;
                        border-radius: self.width / 2;
                        background: gt.has-hover ? Theme.accent.brighter(0.08) : Theme.accent;
                    }
                    VerticalLayout {
                        alignment: center;
                        spacing: 6px;
                        HorizontalLayout {
                            alignment: center;
                            Icon { width: 28px; height: 28px; d: Ic.qr; tint: Theme.on-accent; }
                        }
                        Text {
                            text: Lang.en ? "Connect" : "Bağlan";
                            color: Theme.on-accent;
                            font-size: 15px;
                            font-weight: 600;
                            horizontal-alignment: center;
                        }
                    }
                    if gk.has-focus: FocusRing { radius: 56px; w: parent.width; h: parent.height; }
                    gk := FocusScope {
                        focus-on-click: false;
                        key-pressed(e) => {
                            if e.text == Key.Return || e.text == " " {
                                PhoneLink.connect();
                                return accept;
                            }
                            reject
                        }
                    }
                    gt := TouchArea {
                        mouse-cursor: MouseCursor.pointer;
                        clicked => { PhoneLink.connect(); }
                    }
                }
            }
            Text {
                text: Lang.en ? "Connect your iPhone or Android phone" : "iPhone veya Android telefonunu bağla";
                color: Theme.txt;
                font-size: 15px;
                font-weight: 600;
                horizontal-alignment: center;
            }
            HorizontalLayout {
                alignment: center;
                Text {
                    width: 440px;
                    text: Lang.en ? "Scan a QR code with the phone’s camera. No app or account needed; the connection stays on your Wi-Fi." : "Telefonun kamerasıyla bir QR kodu okut. Uygulama ya da hesap gerekmez; bağlantı Wi-Fi ağında kalır.";
                    color: Theme.sub;
                    font-size: 12.5px;
                    horizontal-alignment: center;
                    wrap: word-wrap;
                }
            }
            HorizontalLayout {
                alignment: center;
                padding-top: 10px;
                spacing: 18px;
                PhCheck { ok: PhoneLink.ip != ""; text: PhoneLink.ip != "" ? (Lang.en ? "Network · " : "Ağ · ") + PhoneLink.ip : (Lang.en ? "No network" : "Ağ bulunamadı"); }
                PhCheck { text: Lang.en ? "Send files" : "Dosya gönderme"; }
                PhCheck { text: Lang.en ? "Receive files" : "Dosya alma"; }
                PhCheck { text: Lang.en ? "Messages and links" : "Mesaj ve bağlantılar"; }
            }
        }

        // ---- pairing QR ----
        if PhoneLink.mode == 1: HorizontalLayout {
            alignment: center;
            spacing: 22px;
            VerticalLayout {
                alignment: center;
                Rectangle {
                    width: 196px;
                    height: 196px;
                    border-radius: Theme.r-card;
                    background: #ffffff;
                    Image {
                        x: 12px;
                        y: 12px;
                        width: 172px;
                        height: 172px;
                        source: PhoneLink.qr;
                        image-fit: contain;
                        accessible-role: image;
                        accessible-label: Lang.en ? "Pairing QR code" : "Eşleştirme QR kodu";
                    }
                }
            }
            VerticalLayout {
                alignment: center;
                spacing: 8px;
                width: 330px;
                Text {
                    text: Lang.en ? "Scan it with your phone’s camera" : "Telefonunun kamerasıyla okut";
                    color: Theme.txt;
                    font-size: 15px;
                    font-weight: 600;
                }
                Text {
                    text: Lang.en ? "iPhone: open the Camera app. Android: Camera or Google Lens. Tap the link that shows up and the phone connects by itself." : "iPhone: Kamera uygulamasını aç. Android: Kamera ya da Google Lens. Çıkan bağlantıya dokun, telefon kendiliğinden bağlanır.";
                    color: Theme.sub;
                    font-size: 12.5px;
                    wrap: word-wrap;
                }
                // A wrapped Text is measured at the layout's full width (padding or a row beside
                // it is not taken off), which left a line short and overlapped the buttons; so the
                // text takes the full width and the lock icon hangs in the gap left of it.
                VerticalLayout {
                    spacing: 0px;
                    Rectangle {
                        height: 0px;
                        Icon { x: -16px; y: 2px; width: 12px; height: 12px; d: Ic9.lock; tint: Theme.dim; }
                    }
                    VerticalLayout {
                        Text {
                            text: (Lang.en ? "End-to-end encrypted · This QR code works once, every phone gets a new one. The phone must be on the same Wi-Fi · " : "Uçtan uca şifreli · Bu QR kod tek kullanımlık, her telefon için yenisi çıkar. Telefon aynı Wi-Fi ağında olmalı · ") + PhoneLink.addr + (Lang.en ? " · If Windows Firewall asks, allow “Private networks” only" : " · Windows güvenlik duvarı sorarsa yalnızca “Özel ağlar”a izin ver");
                            color: Theme.dim;
                            font-size: 11.5px;
                            wrap: word-wrap;
                        }
                    }
                }
                HorizontalLayout {
                    alignment: start;
                    spacing: 8px;
                    padding-top: 6px;
                    Btn {
                        text: PhoneLink.paired ? (Lang.en ? "Back" : "Geri") : (Lang.en ? "Cancel" : "İptal");
                        clicked => { PhoneLink.cancel(); }
                    }
                    Btn {
                        text: Lang.en ? "Copy the link" : "Bağlantıyı kopyala";
                        icon: Ic9.link;
                        icon-size: 14px;
                        clicked => { PhoneLink.copy-link(); }
                    }
                }
            }
        }

        // ---- connected: one phone at a time, each with its own files and messages ----
        if PhoneLink.mode == 2: HorizontalLayout {
            spacing: 12px;
            // .pside
            Rectangle {
                width: 212px;
                border-radius: Theme.r-card;
                background: Theme.tile;
                VerticalLayout {
                    padding: 14px;
                    padding-bottom: 12px;
                    spacing: 6px;
                    alignment: start;
                    if PhoneLink.devs.length > 1: HorizontalLayout {
                        alignment: center;
                        spacing: 4px;
                        for d in PhoneLink.devs: Rectangle {
                            height: 24px;
                            min-width: 0px;
                            border-radius: 12px;
                            background: d.id == PhoneLink.sel || ct.has-hover ? Theme.key : Theme.well;
                            border-width: d.id == PhoneLink.sel ? Theme.hair : 0px;
                            border-color: Theme.faint;
                            accessible-role: button;
                            accessible-label: d.name;
                            HorizontalLayout {
                                padding-left: 9px;
                                padding-right: 9px;
                                spacing: 5px;
                                VerticalLayout {
                                    alignment: center;
                                    Rectangle {
                                        width: 6px;
                                        height: 6px;
                                        border-radius: 3px;
                                        background: d.on ? #34c759 : Theme.dim;
                                    }
                                }
                                Text {
                                    text: d.name;
                                    color: d.id == PhoneLink.sel || ct.has-hover ? Theme.txt : Theme.sub;
                                    font-size: 11.5px;
                                    vertical-alignment: center;
                                    overflow: elide;
                                }
                            }
                            ct := TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => { PhoneLink.pick-dev(d.id); }
                            }
                        }
                    }
                    // .pdev: a phone outline with its notch and the platform's mark
                    HorizontalLayout {
                        alignment: center;
                        padding-bottom: 4px;
                        Rectangle {
                            width: PhoneLink.devs.length > 1 ? 46px : 54px;
                            height: PhoneLink.devs.length > 1 ? 76px : 90px;
                            border-radius: 14px;
                            border-width: 2px;
                            border-color: Theme.faint;
                            Rectangle {
                                y: 7px;
                                x: (parent.width - self.width) / 2;
                                width: 20px;
                                height: 4px;
                                border-radius: 2px;
                                background: Theme.faint;
                            }
                            Icon {
                                x: (parent.width - self.width) / 2;
                                y: (parent.height - self.height) / 2;
                                width: 24px;
                                height: 24px;
                                d: PhoneLink.kind == "iphone" ? Ic9.apple : Ic9.android;
                                tint: Theme.sub;
                            }
                        }
                    }
                    // .pname: the name; a click turns it into a field (Enter or clicking away
                    // saves, Esc cancels, an empty name restores the model name)
                    if !PhoneLink.editing: HorizontalLayout {
                        alignment: center;
                        nb := Rectangle {
                            height: 26px;
                            border-radius: 8px;
                            background: nt.has-hover ? Theme.faint : transparent;
                            accessible-role: button;
                            accessible-label: (Lang.en ? "Rename: " : "Adını değiştir: ") + PhoneLink.name;
                            HorizontalLayout {
                                padding-left: 8px;
                                padding-right: 8px;
                                spacing: 6px;
                                Text {
                                    text: PhoneLink.name;
                                    color: Theme.txt;
                                    font-size: 15px;
                                    font-weight: 600;
                                    vertical-alignment: center;
                                    overflow: elide;
                                }
                                VerticalLayout {
                                    alignment: center;
                                    Icon {
                                        width: 12px;
                                        height: 12px;
                                        d: Ic6.pencil;
                                        tint: Theme.dim;
                                        opacity: nt.has-hover || nk.has-focus ? 1 : 0;
                                    }
                                }
                            }
                            if nk.has-focus: FocusRing { radius: 8px; w: parent.width; h: parent.height; }
                            nk := FocusScope {
                                focus-on-click: false;
                                key-pressed(e) => {
                                    if e.text == Key.Return || e.text == " " {
                                        root.start-rename();
                                        return accept;
                                    }
                                    reject
                                }
                            }
                            Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Rename" : "Adını değiştir"; on: nt.has-hover; pressed: nt.pressed; }
                            nt := TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => { root.start-rename(); }
                            }
                        }
                    }
                    if PhoneLink.editing: Rectangle {
                        height: 28px;
                        border-radius: 8px;
                        border-width: Theme.hair;
                        border-color: Theme.accent;
                        background: Theme.tile;
                        ni := Input {
                            x: 8px;
                            width: parent.width - 16px;
                            height: parent.height;
                            font-size: 15px;
                            font-weight: 600;
                            align: center;
                            placeholder: Lang.en ? "Phone’s name" : "Telefonun adı";
                            init => {
                                self.text = PhoneLink.name;
                                self.focus-in();
                                self.select-all();
                            }
                            accepted => { root.finish-rename(true, self.text); }
                            key(e) => {
                                if e.text == Key.Escape {
                                    root.finish-rename(false, "");
                                    return accept;
                                }
                                reject
                            }
                            changed focused => {
                                if !self.focused { root.finish-rename(true, self.text); }
                            }
                        }
                    }
                    HorizontalLayout {
                        alignment: center;
                        spacing: 6px;
                        VerticalLayout {
                            alignment: center;
                            Rectangle {
                                width: 7px;
                                height: 7px;
                                border-radius: 3.5px;
                                background: PhoneLink.online ? #34c759 : Theme.dim;
                            }
                        }
                        Text {
                            text: PhoneLink.status;
                            color: Theme.sub;
                            font-size: 12px;
                            overflow: elide;
                        }
                    }
                    Text {
                        text: Lang.en ? "Open the Nesos page on the phone (or the icon on its home screen). It reconnects by itself." : "Telefonda Nesos sayfasını aç (ya da ana ekrana eklediğin simgeyi). Kendiliğinden yeniden bağlanır.";
                        color: Theme.dim;
                        font-size: 11.5px;
                        horizontal-alignment: center;
                        wrap: word-wrap;
                    }
                }
                VerticalLayout {
                    y: parent.height - self.height;
                    width: parent.width;
                    height: 32px * 2 + 6px + 12px + 2px;
                    padding-left: 14px;
                    padding-right: 14px;
                    padding-bottom: 12px;
                    spacing: 6px;
                    Btn {
                        height: 32px;
                        text: Lang.en ? "Add a phone" : "Telefon ekle";
                        icon: Ic.qr;
                        icon-size: 14px;
                        clicked => { PhoneLink.show-qr(); }
                    }
                    Btn {
                        height: 32px;
                        text: PhoneLink.sure ? (Lang.en ? "Sure? Click again" : "Emin misin? Tekrar tıkla") : (Lang.en ? "Remove this phone" : "Bu telefonu kaldır");
                        clicked => { PhoneLink.unpair(); }
                    }
                }
            }
            // .pmain
            VerticalLayout {
                horizontal-stretch: 1;
                spacing: 10px;
                // .pmerge: question on top, answers on a second row (the column is narrow).
                if PhoneLink.merge: Rectangle {
                    height: 98px;
                    border-radius: Theme.r-card;
                    background: Theme.accent.with-alpha(0.14);
                    border-width: Theme.hair;
                    border-color: Theme.accent.with-alpha(0.4);
                    VerticalLayout {
                        padding-left: 14px;
                        padding-right: 12px;
                        padding-top: 10px;
                        padding-bottom: 10px;
                        spacing: 8px;
                        HorizontalLayout {
                            spacing: 12px;
                            VerticalLayout {
                                alignment: center;
                                Icon { width: 16px; height: 16px; d: Ic7.phone; tint: Theme.ink; }
                            }
                            VerticalLayout {
                                alignment: center;
                                horizontal-stretch: 1;
                                spacing: 2px;
                                Text {
                                    text: Lang.en ? "Is this “" + PhoneLink.merge-name + "” from before?" : "Bu, daha önce bağlanan “" + PhoneLink.merge-name + "” mi?";
                                    color: Theme.txt;
                                    font-size: 13px;
                                    font-weight: 600;
                                    overflow: elide;
                                }
                                Text {
                                    text: Lang.en ? "If so, its old messages and files move to this connection." : "Aynı telefonsa eski mesajlar ve dosyalar bu bağlantıya taşınır.";
                                    color: Theme.sub;
                                    font-size: 12px;
                                    overflow: elide;
                                }
                            }
                        }
                        HorizontalLayout {
                            spacing: 8px;
                            Btn { height: 32px; horizontal-stretch: 1; text: Lang.en ? "Yes, the same" : "Evet, aynı"; primary: true; clicked => { PhoneLink.merge-answer(true); } }
                            Btn { height: 32px; horizontal-stretch: 1; text: Lang.en ? "No" : "Hayır"; clicked => { PhoneLink.merge-answer(false); } }
                        }
                    }
                }
                // .pdrop: files dropped anywhere on the page go to this phone. The column is too
                // narrow for text and both buttons on one line (Electron's page was 820 px wide),
                // so the buttons sit on a second row.
                Rectangle {
                    height: 98px;
                    border-radius: Theme.r-card;
                    background: PhoneLink.over ? Theme.tile-h : Theme.tile;
                    border-width: 1.5px;
                    border-color: PhoneLink.over ? Theme.accent : transparent;
                    animate background, border-color { duration: Theme.d-touch; easing: Ease.touch; }
                    VerticalLayout {
                        padding-left: 12px;
                        padding-right: 12px;
                        padding-top: 10px;
                        padding-bottom: 10px;
                        spacing: 8px;
                        HorizontalLayout {
                            spacing: 10px;
                            VerticalLayout {
                                alignment: center;
                                Rectangle {
                                    width: 34px;
                                    height: 34px;
                                    border-radius: 11px;
                                    background: Theme.tile-h;
                                    Icon { x: 7px; y: 7px; width: 20px; height: 20px; d: Ic9.upload; tint: Theme.sub; }
                                }
                            }
                            VerticalLayout {
                                alignment: center;
                                horizontal-stretch: 1;
                                Text { text: Lang.en ? "Drop files here" : "Dosyaları buraya bırak"; color: Theme.txt; font-size: 13px; font-weight: 600; overflow: elide; }
                                Text {
                                    text: Lang.en ? "Can be downloaded from the Nesos page on " + PhoneLink.name : PhoneLink.name + " üzerindeki Nesos sayfasından indirilebilir";
                                    color: Theme.dim;
                                    font-size: 11.5px;
                                    overflow: elide;
                                }
                            }
                        }
                        HorizontalLayout {
                            spacing: 8px;
                            Btn { height: 32px; horizontal-stretch: 1; text: Lang.en ? "Choose files" : "Dosya seç"; icon: Ic7.doc; icon-size: 14px; clicked => { PhoneLink.pick-files(); } }
                            Btn { height: 32px; horizontal-stretch: 1; text: Lang.en ? "Send clipboard" : "Panoyu gönder"; icon: Ic.clip; icon-size: 14px; clicked => { PhoneLink.send-clip(); } }
                        }
                    }
                }
                HorizontalLayout {
                    spacing: 8px;
                    msg := Field {
                        property <int> sent: PhoneLink.sent;
                        changed sent => { self.text = ""; }
                        horizontal-stretch: 1;
                        placeholder: Lang.en ? "Message or link to " + PhoneLink.name : PhoneLink.name + " cihazına mesaj veya bağlantı yaz";
                        accepted => { PhoneLink.send(self.text); }
                    }
                    Btn {
                        text: Lang.en ? "Send" : "Gönder";
                        icon: Ic9.send;
                        icon-size: 14px;
                        primary: true;
                        clicked => { PhoneLink.send(msg.text); }
                    }
                }
                Rectangle {
                    vertical-stretch: 1;
                    if PhoneLink.items.length == 0: Text {
                        x: (parent.width - self.width) / 2;
                        width: Math.min(380px, parent.width);
                        height: parent.height;
                        text: Lang.en ? "Files and messages show here. Files from the phone are saved in Downloads\\Nesos." : "Dosyalar ve mesajlar burada görünür. Telefondan gelen dosyalar İndirilenler\\Nesos klasörüne kaydedilir.";
                        color: Theme.dim;
                        font-size: 12.5px;
                        horizontal-alignment: center;
                        vertical-alignment: center;
                        wrap: word-wrap;
                    }
                    list := Scroller {
                        width: parent.width;
                        height: parent.height;
                        content-height: PhoneLink.items.length * 54px;
                        for it[i] in PhoneLink.items: PhRow {
                            y: i * 54px;
                            opacity: list.soft(self.y, self.height);
                            width: parent.width;
                            item: it;
                        }
                    }
                }
            }
        }

        function start-rename() { PhoneLink.editing = true; }
        // Enter, Esc and the blur that follows them all land here: only the first one counts.
        function finish-rename(keep: bool, t: string) {
            if !PhoneLink.editing { return; }
            PhoneLink.editing = false;
            if keep { PhoneLink.rename(t); }
        }
    }

    export component Island inherits Window {
        no-frame: true;
        always-on-top: root.on-top;
        background: transparent;
        title: "Nesos";
        // Room for the widest home panel (weather card + pages + dots + pinned media) plus its
        // shadow: 612 + 2 * 14 wide, 6 + 198 + 18 tall (compact layout, core::grid::geo). Taller pages (notifications) make Rust
        // grow the window while they are open and shrink it back afterwards, so the software
        // renderer's buffer is only that large while it has to be.
        in property <length> win-h: 210px;
        // Pages wider than the home panel (up to 640) widen the window the same way.
        in property <length> win-w: 668px;
        // More room on the bubble's side. The shell keeps its place in the window then, and the
        // window its left edge (its right one where the island sits at the right).
        in property <length> win-side: 0px;
        width: root.win-w + root.win-side;
        height: root.win-h;
        // Windows' own face, like Smooth's. Before Windows 11 it is missing and Slint falls back to
        // the system's (Segoe UI).
        default-font-family: Theme.font == "" ? "Segoe UI Variable Text" : Theme.font;
        default-font-size: 13px;

        // Target state; flipping it starts the open/close animation.
        in property <bool> open: false;
        // Panel content exists only while this is true (set with `open`, cleared by Rust once the
        // close animation has settled), so nothing of it lives in memory while closed.
        in property <bool> mounted: false;
        // True while something in the closed pill loops; Rust runs the Ticker only then.
        // The stopwatch page counts centiseconds, which is information rather than motion, so it
        // ticks with reduced motion too.
        out property <bool> wants-tick: (!Theme.reduce-motion
            && ((mini.shown && (Media.playing || box.over > 2px)) || nf.shown || Tmr.shaking))
            || (root.open && root.view == "timer" && Tmr.sw-page && Tmr.sw-running)
            // the media page's position, time and lyric fill (app.js requestAnimationFrame loop)
            || (root.open && root.mounted && root.view == "media" && Media.has && Media.playing)
            // the mini pill's lyric line follows the song even with reduced motion (app.js 250 ms)
            || (mini.shown && Media.playing && (Lyr.live || Media.edge))
            // a download's flowing bar on the closed island (.acbar.flow)
            || actv.flowing
            // Claude's ring
            || (!Theme.reduce-motion && Claude.on && Claude.awake && (Claude.mark == 0 || (Claude.open && !Claude.asking)));
        callback tick-wanted(bool);
        changed wants-tick => { root.tick-wanted(self.wants-tick); }
        // Bass pulse around the mini pill (settings.bass): only while that pill is on screen with
        // music playing. Rust captures the output's bass only while `wants-bass` (the Ticker runs
        // then too and carries the level over); with reduced motion the pulse stands still.
        property <bool> bass-shown: Media.bass-on && mini.shown && !root.tucked && Media.playing;
        out property <bool> wants-bass: self.bass-shown && !Theme.reduce-motion;
        callback bass-wanted(bool);
        changed wants-bass => { root.bass-wanted(self.wants-bass); }
        property <float> pulse: !self.bass-shown ? 0 : Theme.reduce-motion ? 0.3 : Media.bass;
        in property <bool> on-top: true;
        // settings.position: 0 left, 1 centre, 2 right (12px from the screen edge).
        in property <int> edge: 1;

        // Home panel geometry, worked out in Rust from the settings (app.js SIZES.grid).
        in property <length> panel-w: 612px;
        in property <length> base-h: 180px;
        in property <length> ph: 162px;
        in property <int> page-count: 1;
        in property <[TileData]> tiles;
        in property <bool> weather-card: true;
        in property <bool> media-pin: true;
        in property <bool> media-big: true;
        // The weather card stacks icon, degrees and place only with all three rows.
        in property <bool> weather-big: true;

        // Current page and view ("" = home grid). Reset by Rust when the panel closes.
        in-out property <int> page: 0;
        in-out property <string> view: "";
        in-out property <string> view-title: "";
        // the page that was opened with its shortcut (crate::keys)
        in-out property <string> key-page;
        // counts the openings of a bar (crate::keys)
        in property <int> bar-seq;
        // what was typed before the bar's field had the keyboard
        in-out property <string> bar-early;
        // Rust sizes the panel (and the window) for the page and fills it.
        callback view-changed(string);
        changed view => {
            // the "Telefon" tile (`phonelink`) opens the phone page (app.js `go('phone')`)
            if self.view == "phonelink" {
                self.view = "phone";
                return;
            }
            root.forget-tip();
            root.view-changed(self.view);
        }

        // Closed look, worked out in Rust (core::closed): size, corner radius ("999px" = fully
        // round, clamped below), gap above a capsule, and the "tucked away" state.
        in property <length> closed-w: 140px;
        in property <length> closed-h: 8px;
        in property <length> closed-r: 10px;
        in property <length> closed-top: 0px;
        in property <length> open-top: 6px;
        in property <bool> capsule: false;
        in property <bool> tucked: false;
        // settings.hiddenLine, and a notification came since the island was last opened
        in property <bool> hidden-line: true;
        in property <bool> line-news: false;
        // 0 idle, 1 info, 2 now playing, 3 notification, 5 screenshot, 6 banner,
        // 7 volume, 8 reminder, 9 offer for a copied text.
        in property <int> closed-mode: 0;
        // Width the offer needs for all of its text: icon and gaps, 10 px before the button, 5 after.
        out property <float> smart-w: (36px + smt.preferred-width + 10px + smb.preferred-width + 5px) / 1px;

        // Info pill: clock, battery, Do Not Disturb.
        in property <string> clock: "";
        in property <string> clock-date: "";
        // The pill is as wide as its clock needs. Told, not asked for: right after the text is set the
        // digits' cells are not there yet and the width reads too small.
        property <float> clock-w: cbox.width / 1px;
        callback clock-fit(float);
        changed clock-w => { root.clock-fit(root.clock-w); }
        // settings.batteryNumber: 0 always, 1 when low, 2 never
        in property <int> bat-number: 0;
        in property <bool> bat-present: false;
        in property <int> bat-pct: 100;
        in property <bool> bat-charging: false;
        in property <bool> bat-low: false;
        in property <bool> dnd-on: false;

        // Volume indicator: icon 0 muted, 1 low, 2 loud, 3 brightness; level in percent.
        in property <int> osd-icon: 2;
        in property <int> osd-level: 0;

        callback open-requested();
        // the wheel over the closed island, in px as Slint counts them (up is positive)
        callback wheel(float);
        callback close-requested();
        // The shell's outline changed: x, y, width, height, top and bottom radius, opacity.
        callback shell-moved(length, length, length, length, length, length, float);
        public function tell-shell() {
            shell.moved();
            bub.moved();
            bpan.moved();
            tbub.moved();
            tpan.moved();
            rbub.moved();
        }
        // The same for Claude's bubble (1) and its panel (2), the timer's (3) and its card (4), and the
        // resting island's (5).
        callback side-moved(int, length, length, length, length, length, length, float);
        // Where they end up, for the window region.
        out property <length> bub-w: bub.w;
        out property <length> bub-h: root.side-h;
        out property <length> bub-y: bub.top;
        out property <length> bpan-w: bpan.w;
        out property <length> bpan-h: bpan.h;
        out property <bool> tbub-on: tbub.on;
        out property <length> tbub-w: tbub.w;
        out property <bool> rbub-on: rbub.on;
        out property <length> rbub-w: rbub.w;
        out property <length> tpan-w: tpan.w;
        out property <length> tpan-h: tpan.h;
        callback side-fit();
        property <length> side-h: !root.open && root.closed-h >= 28px && root.closed-h <= 36px ? root.closed-h : 32px;
        // Pinned open (app.js `ui.pinned`); the header button asks Rust to flip it.
        in property <bool> pinned;
        callback pin-toggle();

        // The timer's bubble when the time is up (.tdone { animation: tshake .5s 4 }): keyframes
        // 0, -3, 3, -2, 2, 0 px every 20 %.
        property <float> sp: Math.mod(Tmr.shake / 1ms, 500) / 500;
        property <length> shake-dx: Tmr.done && Tmr.shaking
            ? (self.sp < 0.2 ? -15px * self.sp
                : self.sp < 0.4 ? -3px + 30px * (self.sp - 0.2)
                : self.sp < 0.6 ? 3px - 25px * (self.sp - 0.4)
                : self.sp < 0.8 ? -2px + 20px * (self.sp - 0.6)
                : 2px - 10px * (self.sp - 0.8))
            : 0px;

        // #toast: a short message under the island (1.7 s).
        in property <string> toast-text;
        in property <bool> toast-show;

        // sizeShell(): open panels get 6px more.
        property <length> panel-h: root.base-h + 6px;

        // The shell grows on the springy curve and goes back on one that never overshoots. All its
        // parts (size, corners, place) move on the same pair, or the corners would lead the edge.
        property <duration> geo-dur: root.open ? Theme.d-open : Theme.d-close;
        property <duration> line-dur: Theme.d-touch;

        // Bumped by Rust to repaint the whole window: frames drawn while the window region was
        // empty (screen capture) never reached the screen, and the partial renderer would only
        // redraw what changes next, leaving stale pixels elsewhere. Odd values tint the window
        // with an invisible alpha of 1/255 for one frame; the next bump clears it.
        in property <int> flush;
        if Math.mod(root.flush, 2) == 1: Rectangle {
            background: #00000001;
        }

        // Where the hidden island is (settings.hiddenLine): short, and longer in yellow once there is
        // something to see. Inside the strip that takes the cursor there anyway.
        Rectangle {
            property <bool> shown: root.hidden-line && root.tucked && !root.open;
            width: root.line-news ? 96px : 28px;
            height: 4px;
            x: root.edge == 0 ? 12px + (122px - self.width) / 2
                : root.edge == 2 ? root.width - 12px - (122px + self.width) / 2
                : (root.win-w - self.width) / 2;
            y: self.shown ? 3px : -4px;
            opacity: self.shown ? 1 : 0;
            visible: self.opacity > 0;
            border-radius: 2px;
            // Seen on white and on black alike.
            background: root.line-news ? #fbbf24 : #ffffffd0;
            border-width: 1phx;
            border-color: #00000059;
            animate width, y { duration: root.geo-dur; easing: Ease.open; }
            animate opacity, background { duration: root.line-dur; }
        }

        shell := Rectangle {
            // At rest its edges lie on whole pixels at any size, or the line on them would be a blur
            // over two (an even width, because the shell is centred).
            width: Math.round((root.open ? root.panel-w : root.closed-w) / 2phx) * 2phx;
            height: Math.round((root.open ? root.panel-h : root.closed-h) / 1phx) * 1phx;
            x: (root.edge == 0 ? 12px
                : root.edge == 2 ? root.width - 12px - self.width
                : (root.win-w - self.width) / 2);
            // Closed: a notch is glued to the top edge, a capsule floats below it (settings.distance).
            // Open: a notch's panel 6px below it, a capsule's where the capsule was. Tucked: slides up out of sight (.tucked translateY).
            y: root.open ? Math.round(root.open-top / 1phx) * 1phx
                : root.closed-top + (root.tucked ? (root.capsule ? -16px : -10px) : 0px);
            opacity: root.tucked && !root.open ? 0 : 1;
            animate opacity { duration: root.line-dur; }
            // A notch rounds only its bottom corners while closed. `shut` (0 open, 1 closed)
            // blends the open r-panel into the closed radius, which is worked out from the animated
            // height: a capsule's "999px" means half its height. Animating the raw 999px (as
            // before) clamped to half the height within a frame or two, so the opening panel
            // stayed a stadium for most of the motion and snapped into a rounded rectangle at the
            // end (and the closing one snapped into a stadium at once).
            property <float> shut: root.open ? 0 : 1;
            animate shut {
                duration: root.geo-dur;
                easing: root.open ? Ease.open : Ease.close;
            }
            property <length> closed-rr: min(root.closed-r, root.capsule ? self.height / 2 : self.height) * Theme.round;
            property <length> top-r: Theme.r-panel * (1 - self.shut) + (root.capsule ? self.closed-rr : 0px) * self.shut;
            property <length> bot-r: Theme.r-panel * (1 - self.shut) + self.closed-rr * self.shut;
            // Like CSS, a radius never exceeds the side it sits on (half of it when both ends of
            // that side are rounded).
            property <length> lim: root.open || root.capsule ? self.height / 2 : self.height;
            // Box of the closed pill's content: the pill's own size, anchored like the shell
            // (centred, or flush with its screen edge). While the shell grows into the panel or
            // shrinks back, the pill content keeps that box instead of stretching with the shell:
            // stretched, its cover slid to the edge and down, its text re-elided every frame and
            // the battery/eq bars travelled. When a closed pill grows into a wider one it still
            // follows the shell (min), so nothing pokes out of it.
            property <length> cw: min(self.width, root.closed-w);
            property <length> ch: min(self.height, root.closed-h);
            property <length> cx: root.edge == 0 ? 0px
                : root.edge == 2 ? self.width - self.cw
                : (self.width - self.cw) / 2;
            border-top-left-radius: min(self.top-r, self.lim);
            border-top-right-radius: min(self.top-r, self.lim);
            border-bottom-left-radius: min(self.bot-r, self.lim);
            border-bottom-right-radius: min(self.bot-r, self.lim);
            // The dithered strip below covers this once Rust has made it, but it has to stay: a
            // see-through box casts no shadow.
            background: Theme.glass ? transparent : Theme.panel-2;
            // Without glass (which has its own). Toned-down --shadow: it has to fit inside the window
            // region (14px sides, 18px below the panel) or its edge would be cut off. The closed pill
            // fills its region, so there is no room for one.
            drop-shadow-offset-y: 4px;
            drop-shadow-blur: 12px;
            drop-shadow-color: Theme.glass || !root.open ? transparent : Theme.shade(Theme.dark ? #0000008c : #0000004d);
            animate drop-shadow-color { duration: root.geo-dur; }
            clip: true;
            animate width, height {
                duration: root.geo-dur;
                easing: root.open ? Ease.open : Ease.close;
            }
            animate y {
                duration: root.geo-dur;
                easing: root.open ? Ease.open : Ease.close;
            }

            // The glass follows every step of the shell's own animation (these run before the frame is
            // drawn), so the two outlines never part.
            changed x => { self.moved(); }
            changed y => { self.moved(); }
            changed width => { self.moved(); }
            changed height => { self.moved(); }
            changed opacity => { self.moved(); }
            changed shut => { self.moved(); }
            public function moved() {
                root.shell-moved(self.x, self.y, self.width, self.height,
                    self.border-top-left-radius, self.border-bottom-left-radius, self.opacity);
            }

            // The panel gradient without banding: a narrow dithered strip repeated across and
            // stretched (tiling "round" scales a source up to 1.5x its height to fit) down the
            // shell, so it follows the size animation like the gradient did.
            Image {
                width: parent.width;
                height: parent.height;
                visible: !Theme.glass;
                source: Theme.panel-bg;
                horizontal-tiling: repeat;
                vertical-tiling: round;
            }

            // #shell.glow on the media page: the cover, blurred, tints the whole panel, with the
            // shade of `#shell.glow::before` over it (darker for brighter covers). The image is
            // already cut to the panel and carries the CSS opacity (crate::glow).
            // Always instantiated and faded (Electron #glow: opacity .8s): created on demand, the
            // layer popped in and, more visibly, vanished at once when going back to the grid.
            // Two slots like the cover's (Media.art-b): a new track's glow fades in over the old
            // one, which stays opaque underneath until Rust empties it. Rust drops the images
            // only after the fade-out; while closed both are empty, so this costs nothing.
            Rectangle {
                property <bool> on: root.open && root.view == "media" && Media.has && Media.has-cover;
                // Over the glass the cover only tints it, so the blur behind stays alive.
                property <float> o: !self.on ? 0 : Theme.glass ? 0.6 : 1;
                animate o {
                    duration: Theme.reduce-motion ? 1ms : (self.on ? 450ms : Media.xdur);
                    easing: ease-in-out;
                }
                visible: self.o > 0;
                // leaves the glass's line of light free
                property <length> edge: Theme.glass ? 1phx : 0px;
                x: self.edge;
                y: self.edge;
                width: parent.width - 2 * self.edge;
                height: parent.height - 2 * self.edge;
                // the cover crossfade's progress (Art). Both glows are opaque images (glow::page);
                // b goes over a, and the two opacities are chosen so that together they always
                // cover exactly `o`: the renderer applies an opacity to each image on its own.
                property <float> k: Media.art-b ? 1 : 0;
                animate k { duration: Media.xdur; easing: ease-in-out; }
                Image {
                    width: parent.width;
                    height: parent.height;
                    source: Media.glow;
                    image-fit: fill;
                    opacity: Math.min(1, parent.o * (1 - parent.k) / Math.max(0.001, 1 - parent.o * parent.k));
                }
                Image {
                    width: parent.width;
                    height: parent.height;
                    source: Media.glow-b;
                    image-fit: fill;
                    opacity: parent.o * parent.k;
                }
                // each glow's own shade, blended on the same progress
                property <float> dim: Media.glow-dim * (1 - self.k) + Media.glow-dim-b * self.k;
                Rectangle {
                    opacity: parent.o;
                    background: @linear-gradient(180deg, rgba(0, 0, 0, parent.dim * 0.8) 0%,
                        rgba(0, 0, 0, parent.dim) 100%);
                }
            }

            // The line of light on the edge; the glass has its own (win::glass). Where the shell sits
            // on the screen's edge the line along that edge is left out: it is above the shell.
            Rectangle {
                visible: !Theme.glass;
                property <length> over: root.capsule ? 0px : shell.shut * 1phx;
                y: -self.over;
                height: parent.height + self.over;
                border-top-left-radius: parent.border-top-left-radius;
                border-top-right-radius: parent.border-top-right-radius;
                border-bottom-left-radius: parent.border-bottom-left-radius;
                border-bottom-right-radius: parent.border-bottom-right-radius;
                border-width: Theme.hair;
                border-color: Theme.rim;
            }

            // ---------- closed: notification (#nring + #notif) ----------
            // Before the other closed contents: while it fades out, the next pill's content
            // (fading in) is drawn over its opaque inside, not under it.
            nf := Rectangle {
                property <bool> shown: root.closed-mode == 3 && !root.open;
                // Looping light (4.2 s a turn) and breathing glow (2.6 s each way) run off the
                // Ticker, which only runs while this is shown.
                property <bool> live: self.shown && !Theme.reduce-motion;
                // While it is shown the content sits in the pill's box like the other modes. When
                // it goes, the box keeps the notification's own size (Notifs.island-w) while the
                // text fades: taking the next pill's narrower box at once made the text jump
                // sideways and re-elide in the middle of the fade.
                property <length> w: self.shown ? parent.cw : Notifs.island-w;
                x: root.edge == 0 ? 0px : root.edge == 2 ? parent.width - self.w : (parent.width - self.w) / 2;
                width: self.w;
                height: self.shown ? parent.ch : 44px;
                // #nring: a faint ring in the app's colour with one long-tailed light gliding
                // around it; fades in after the island has grown, out when it goes.
                // The ring is the shell's own border: it follows the shell (also while it shrinks
                // back), not the content box.
                ring := Rectangle {
                    x: -nf.x;
                    width: shell.width;
                    height: shell.height;
                    property <float> turn: nf.live ? Math.mod(Ticker.now / 4.2s, 1) : 0.6;
                    property <float> breath: nf.live
                        ? 0.5 - 0.5 * Math.cos(Math.mod(Ticker.now / 2.6s, 2) * 180deg) : 0.5;
                    opacity: nf.shown ? 1 : 0;
                    visible: self.opacity > 0;
                    // In slowly after the island has grown; out quickly with the text, so the next
                    // pill is not left under a fading frame.
                    animate opacity {
                        duration: Theme.reduce-motion ? 1ms : (nf.shown ? 700ms : 150ms);
                        delay: nf.shown && !Theme.reduce-motion ? 200ms : 0ms;
                        easing: cubic-bezier(0.4, 0, 0.2, 1);
                    }
                    border-top-left-radius: shell.border-top-left-radius;
                    border-top-right-radius: shell.border-top-right-radius;
                    border-bottom-left-radius: shell.border-bottom-left-radius;
                    border-bottom-right-radius: shell.border-bottom-right-radius;
                    background: Notifs.glow.with-alpha(0.22);
                    Rectangle {
                        border-top-left-radius: parent.border-top-left-radius;
                        border-top-right-radius: parent.border-top-right-radius;
                        border-bottom-left-radius: parent.border-bottom-left-radius;
                        border-bottom-right-radius: parent.border-bottom-right-radius;
                        background: @conic-gradient(from parent.turn * 360deg,
                            transparent 0deg, transparent 140deg,
                            Notifs.glow.with-alpha(0.25) 220deg, Notifs.glow.with-alpha(0.7) 280deg,
                            Notifs.glow 305deg, Notifs.glow.with-alpha(0.55) 322deg,
                            transparent 350deg);
                    }
                    // The inside, painted with the island's own background: only the 1.5px border
                    // shows the light.
                    Rectangle {
                        x: 1.5px;
                        y: 1.5px;
                        width: parent.width - 3px;
                        height: parent.height - 3px;
                        border-top-left-radius: Math.max(0px, parent.border-top-left-radius - 1.5px);
                        border-top-right-radius: Math.max(0px, parent.border-top-right-radius - 1.5px);
                        border-bottom-left-radius: Math.max(0px, parent.border-bottom-left-radius - 1.5px);
                        border-bottom-right-radius: Math.max(0px, parent.border-bottom-right-radius - 1.5px);
                        background: @linear-gradient(180deg, Theme.panel-1 0%, Theme.panel-2 100%);
                        // ::after: the soft glow along the inside edges, breathing (.12 .. .42)
                        Rectangle {
                            border-radius: parent.border-bottom-left-radius;
                            opacity: 0.12 + 0.3 * ring.breath;
                            background: @linear-gradient(180deg, Notifs.glow.with-alpha(0.55) 0%,
                                transparent 26%, transparent 74%, Notifs.glow.with-alpha(0.55) 100%);
                        }
                    }
                }
                // #notif: icon, title, text; slides down into place each time one comes.
                Rectangle {
                    opacity: nf.shown ? 1 : 0;
                    visible: self.opacity > 0;
                    animate opacity {
                        duration: Theme.reduce-motion ? 1ms : (nf.shown ? 220ms : 120ms);
                        delay: nf.shown && !Theme.reduce-motion ? 140ms : 0ms;
                    }
                    HorizontalLayout {
                        y: nf.shown ? 0px : -4px;
                        animate y {
                            duration: nf.shown && !Theme.reduce-motion ? 500ms : 0ms;
                            delay: nf.shown && !Theme.reduce-motion ? 120ms : 0ms;
                            easing: cubic-bezier(0.2, 0.9, 0.25, 1);
                        }
                        // 9 + 26 + 8 + 14 = notif::island_width's 56 around the text
                        padding-left: 9px;
                        padding-right: Notifs.code != "" ? Notifs.code-w + 15px : 14px;
                        spacing: 8px;
                        VerticalLayout {
                            alignment: center;
                            AppIcon {
                                width: 26px;
                                height: 26px;
                                radius: 8px;
                                source: Notifs.icon;
                                has: Notifs.has-icon;
                                letter: Notifs.letter;
                                glyph: Notifs.glyph;
                                font: 14px;
                            }
                        }
                        VerticalLayout {
                            alignment: center;
                            horizontal-stretch: 1;
                            Text {
                                text: Notifs.title;
                                color: Theme.txt;
                                font-size: 12.5px;
                                font-weight: 600;
                                overflow: elide;
                            }
                            if Notifs.body != "": Text {
                                text: Notifs.body;
                                color: Theme.sub;
                                font-size: 11.5px;
                                overflow: elide;
                            }
                        }
                    }
                }
            }

            // ---------- closed: clock + battery (#info) ----------
            // Fades in .18s after the shell starts growing into the pill, out at once. Always
            // instantiated (a handful of items) so the fade-out can play.
            Rectangle {
                property <bool> shown: root.closed-mode == 1 && !root.open;
                y: 0;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                // Out as fast as the panel content (120 ms): it stays put in its own box now, so a
                // slower fade showed it over the opening panel's tiles.
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }

                // Compact layout (core::closed::size): padding and gaps ~87 % of Electron's.
                // The camera/mic dot sits in 14 px more on the right (#shell.priv #info).
                HorizontalLayout {
                    padding-left: 12px;
                    // 4px: the 24px ring sits about concentric with the rounded end of the 30px pill; at
                    // 2px its anti-aliased edge read as clipped (C17).
                    padding-right: (root.bat-present || Live.bt ? 4px : 12px) + (Live.priv ? 14px : 0px);
                    spacing: 8px;

                    // #infoDnd sits 2px closer to the clock (margin-right: -2px).
                    HorizontalLayout {
                        spacing: 7px;
                        if root.dnd-on: VerticalLayout {
                            alignment: center;
                            Path {
                                width: 13px;
                                height: 13px;
                                viewbox-width: 24;
                                viewbox-height: 24;
                                commands: "M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1z";
                                fill: #a78bfa;
                            }
                        }
                        cbox := Rectangle {
                            width: cn.preferred-width + (root.clock-date == "" ? 0px : 7px + cd.preferred-width);
                            cn := Num {
                                x: 0px;
                                width: self.preferred-width;
                                height: parent.height;
                                text: root.clock;
                                font-size: 11.5px;
                            }
                            cd := Text {
                                x: cn.width + 7px;
                                width: self.preferred-width;
                                height: parent.height;
                                visible: root.clock-date != "";
                                text: root.clock-date;
                                color: Theme.sub;
                                font-size: 11.5px;
                                vertical-alignment: center;
                            }
                        }
                    }

                    // #infoBat { margin-left: auto }
                    Rectangle { horizontal-stretch: 1; }

                    // The connected headset as a twin of the battery ring (user's pick, 2026-12-09):
                    // the level as the ring, the headphones inside, no number (it is in the tooltip
                    // and the accessible name). Blue, red at 15 % or less.
                    if Live.bt: VerticalLayout {
                        alignment: center;
                        Rectangle {
                            property <float> f: Math.max(0, Live.bt-bat) / 100;
                            animate f {
                                duration: Theme.reduce-motion ? 1ms : 800ms;
                                easing: Ease.out;
                            }
                            property <color> tint: Live.bt-low ? Theme.err : #0a84ff;
                            animate tint { duration: Theme.d-follow; }
                            width: 24px;
                            height: 24px;
                            accessible-role: text;
                            accessible-label: Live.bt-tip;
                            Ring {
                                width: parent.width;
                                height: parent.height;
                                frac: Live.bt-bat >= 0 ? Math.max(0.04, parent.f) : 0;
                                size: 24;
                                radius: 10.4;
                                stroke: 2.6;
                                tint: parent.tint;
                            }
                            Icon {
                                x: 6px;
                                y: 6px;
                                width: 12px;
                                height: 12px;
                                d: Ic8.headphones;
                                tint: parent.tint;
                                weight: 2;
                            }
                        }
                    }
                    // Battery ring with the level inside (user's pick, 2026-12-09): one gauge instead
                    // of percent + battery + bolt. Green while charging, red when low.
                    if root.bat-present: VerticalLayout {
                        alignment: center;
                        bring := Rectangle {
                            property <float> f: root.bat-pct / 100;
                            animate f {
                                duration: Theme.reduce-motion ? 1ms : 800ms;
                                easing: Ease.out;
                            }
                            property <color> tint: root.bat-charging ? Theme.ok
                                : root.bat-low ? Theme.err : Theme.txt;
                            animate tint { duration: Theme.d-follow; }
                            width: 24px;
                            height: 24px;
                            accessible-role: text;
                            accessible-label: (Lang.en ? "Battery " + root.bat-pct + "%" : "Pil %" + root.bat-pct)
                                + (root.bat-charging ? (Lang.en ? ", charging" : ", şarj oluyor") : "");
                            Ring {
                                width: parent.width;
                                height: parent.height;
                                frac: Math.max(0.04, parent.f);
                                size: 24;
                                radius: 10.4;
                                stroke: 2.6;
                                tint: parent.tint;
                            }
                            property <bool> number: root.bat-number == 0 || (root.bat-number == 1 && root.bat-low);
                            // Without the number: what the ring is about.
                            if !bring.number: Icon {
                                x: 6px;
                                y: 6px;
                                width: 12px;
                                height: 12px;
                                d: root.bat-charging ? "M13 2 4 14h7l-1 8 9-12h-7z" : "M4 7h12a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2zM22 11v2";
                                tint: parent.tint;
                                weight: 2;
                            }
                            Text {
                                visible: bring.number;
                                text: root.bat-pct;
                                color: parent.tint;
                                // "100" at 9.5px touched the stroke (C17)
                                font-size: root.bat-pct >= 100 ? 8px : 9.5px;
                                font-weight: 600;
                                horizontal-alignment: center;
                                vertical-alignment: center;
                            }
                        }
                    }
                }
            }

            // ---------- closed: now playing (#mini) ----------
            mini := Rectangle {
                property <bool> shown: root.closed-mode == 2 && !root.open;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                // Bass pulse inside: a faint band of the cover's colour rising from the bottom
                // edge, under the text line (most of it below the glyphs).
                // Inside the pill only: tinting its shadow instead showed the window region's
                // square edge around the closed pill.
                // Full height with the shell's own corners: the renderer's clip ignores the
                // radius, so a shorter band showed square corners.
                if root.pulse > 0.01: Rectangle {
                    border-top-left-radius: shell.border-top-left-radius;
                    border-top-right-radius: shell.border-top-right-radius;
                    border-bottom-left-radius: shell.border-bottom-left-radius;
                    border-bottom-right-radius: shell.border-bottom-right-radius;
                    background: @linear-gradient(180deg, transparent 0%, transparent 58%,
                        Media.tint.with-alpha(0.5 * root.pulse) 100%);
                }
                HorizontalLayout {
                    // The cover is a circle in the middle of the pill's round end: a rounded square
                    // left a gap that was thin at the edge and wide at the corners.
                    padding-left: 4px;
                    padding-right: 11px;
                    spacing: 8px;
                    VerticalLayout {
                        alignment: center;
                        Art { kind: 0; width: 24px; height: 24px; border-radius: 12px; }
                    }
                    // #miniText: one line; too long, it slides to its end and back (9s,
                    // alternate, holding 15 % at each end) while the pill is shown.
                    box := Rectangle {
                        horizontal-stretch: 1;
                        clip: true;
                        property <length> over: line.preferred-width - self.width;
                        line := Text {
                            property <bool> lyric: Media.line != "";
                            property <bool> slide: mini.shown && box.over > 2px
                                && Media.marquee && !Theme.reduce-motion && !self.lyric;
                            // The slide starts over for every new line (app.js drops .marquee on
                            // a swap): a global phase showed a new track's title mid-slide.
                            property <duration> since;
                            changed text => { self.since = Ticker.now; }
                            // (Ticker.now starts again from 0 whenever the ticker restarts)
                            property <duration> el: Ticker.now >= self.since ? Ticker.now - self.since : Ticker.now;
                            property <float> t: self.slide ? Math.mod(self.el / 9s, 2) : 0;
                            property <float> u: self.t < 1 ? self.t : 2 - self.t;
                            property <float> e: Math.clamp((self.u - 0.15) / 0.7, 0, 1);
                            // app.js: a lyric line wider than the pill moves with the singing
                            property <bool> sing: self.lyric && mini.shown && box.over > 2px;
                            x: self.sing ? -(box.over + 6px) * Media.line-prog
                                : self.slide ? -(box.over + 6px) * (0.5 - 0.5 * Math.cos(self.e * 180deg)) : 0;
                            width: self.slide || self.sing ? self.preferred-width : parent.width;
                            height: parent.height;
                            // #miniText.swap: on a track change the line dips out 4px down and
                            // the next one settles back in (Rust swaps it at the midpoint)
                            property <float> k: Media.xf ? 1 : 0;
                            animate k { duration: Media.xdur; easing: ease-in-out; }
                            y: (1 - Math.abs(2 * self.k - 1)) * 4px;
                            opacity: Math.abs(2 * self.k - 1);
                            text: self.lyric ? Media.line : Media.title + (Media.artist != "" ? " · " + Media.artist : "");
                            color: Theme.txt;
                            font-size: 12.5px;
                            font-weight: 600;
                            vertical-alignment: center;
                            overflow: elide;
                        }
                    }
                    VerticalLayout {
                        alignment: center;
                        if mini.shown: EqBars {
                            height: 13px;
                            animated: Media.playing && !Theme.reduce-motion;
                        }
                    }
                }
            }

            // The song's progress along the pill's edge, over the glass's own line there. It goes and
            // comes with the song's name (`xf`).
            if Media.outline != "" && mini.visible: Path {
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                opacity: mini.opacity * Math.abs(2 * self.k - 1);
                property <float> k: Media.xf ? 1 : 0;
                animate k { duration: Media.xdur; easing: ease-in-out; }
                // Slint fits the box into the element less the stroke's width: less it here too, or
                // the path would shrink away from the edge.
                viewbox-x: 1;
                viewbox-y: 1;
                viewbox-width: self.width / 1px - 2;
                viewbox-height: self.height / 1px - 2;
                commands: Media.outline;
                fill: transparent;
                stroke: Media.bars;
                stroke-width: 2px;
                stroke-line-cap: round;
            }

            // ---------- closed: volume indicator (#osd) ----------
            Rectangle {
                property <bool> shown: root.closed-mode == 7 && !root.open;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                HorizontalLayout {
                    padding-left: 8px;
                    padding-right: 12px;
                    spacing: 6px;
                    VerticalLayout {
                        alignment: center;
                        horizontal-stretch: 1;
                        // same bar as on the media page: the icon sits in the fill's round start
                        Rectangle {
                            height: 18px;
                            border-radius: self.height / 2;
                            background: Theme.faint;
                            Rectangle {
                                x: 0;
                                width: parent.height + (parent.width - parent.height) * root.osd-level / 100;
                                animate width { duration: Theme.reduce-motion ? 1ms : 180ms; easing: Ease.out; }
                                border-radius: self.height / 2;
                                background: Theme.txt;
                            }
                            Icon {
                                x: 3px;
                                y: 3px;
                                width: 12px;
                                height: 12px;
                                tint: Theme.panel-2;
                                d: root.osd-icon == 3 ? Ic8.sun
                                    : root.osd-icon == 0 ? "M11 5 6 9H2v6h4l5 4zM22 9l-6 6M16 9l6 6"
                                    : root.osd-icon == 1 ? "M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7"
                                    : "M11 5 6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14";
                            }
                        }
                    }
                    Num {
                        width: 26px;
                        text: root.osd-level;
                        font-size: 12px;
                        font-weight: 400;
                        align: 1;
                    }
                }
            }

            // ---------- closed: activity banner / transfers (#act) ----------
            actv := Rectangle {
                property <bool> shown: root.closed-mode == 6 && !root.open;
                // .acbar.flow: a download's bar runs from -32 % to 100 % every 1.3 s
                // (ease-in-out) while it can be seen; with reduced motion it rests at the start.
                property <bool> flowing: self.shown && !Act.banner && !Act.copy && !Theme.reduce-motion;
                property <float> ft: self.flowing ? Math.mod(Ticker.now / 1.3s, 1) : 0.235;
                property <float> fe: 0.5 - 0.5 * Math.cos(self.ft * 180deg);
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                if Act.banner: HorizontalLayout {
                    padding-left: 8px;
                    padding-right: Act.ring >= 0 ? 8px : 14px;
                    spacing: 10px;
                    VerticalLayout {
                        alignment: center;
                        // .acic: the icon in a faint disc of its colour
                        Rectangle {
                            property <color> c: Act.tinted ? Act.tint : Theme.txt;
                            width: 24px;
                            height: 24px;
                            border-radius: 12px;
                            background: self.c.with-alpha(0.18);
                            Icon { x: 4.5px; y: 4.5px; width: 15px; height: 15px; d: Act.icon; tint: parent.c; }
                        }
                    }
                    VerticalLayout {
                        alignment: center;
                        spacing: 2px;
                        horizontal-stretch: 1;
                        Text {
                            text: Act.title;
                            color: Theme.txt;
                            font-size: 12.5px;
                            font-weight: 600;
                            overflow: elide;
                        }
                        if Act.sub != "": Text {
                            text: Act.sub;
                            color: Theme.sub;
                            font-size: 11.5px;
                            overflow: elide;
                        }
                    }
                    // .acring: the battery (green, or the banner's colour)
                    if Act.ring >= 0: VerticalLayout {
                        alignment: center;
                        Rectangle {
                            width: 24px;
                            height: 24px;
                            Ring {
                                width: parent.width;
                                height: parent.height;
                                frac: Act.ring / 100;
                                size: 24;
                                radius: 10.4;
                                stroke: 2.6;
                                tint: Act.tinted ? Act.tint : Theme.ok;
                            }
                            Text {
                                text: Act.ring;
                                color: Theme.txt;
                                font-size: 9.5px;
                                font-weight: 600;
                                horizontal-alignment: center;
                                vertical-alignment: center;
                            }
                        }
                    }
                }
                // paintAct's transfer view: icon, title over the bar, the numbers on the right.
                if !Act.banner: HorizontalLayout {
                    padding-left: 8px;
                    padding-right: 14px;
                    spacing: 10px;
                    VerticalLayout {
                        alignment: center;
                        Rectangle {
                            width: 24px;
                            height: 24px;
                            border-radius: 12px;
                            background: Theme.txt.with-alpha(0.18);
                            Icon { x: 4.5px; y: 4.5px; width: 15px; height: 15px; d: Act.copy ? Ic8.files : Ic8.down; }
                        }
                    }
                    VerticalLayout {
                        alignment: center;
                        spacing: 5px;
                        horizontal-stretch: 1;
                        Text {
                            text: Act.prog-title;
                            color: Theme.txt;
                            font-size: 12.5px;
                            font-weight: 600;
                            overflow: elide;
                        }
                        Rectangle {
                            height: 4px;
                            border-radius: 2px;
                            background: Theme.faint;
                            clip: true;
                            accessible-role: progress-indicator;
                            accessible-label: Act.prog-title;
                            accessible-value: Act.copy ? Math.round(Act.prog-pct * 100) + "%" : "";
                            Rectangle {
                                x: Act.copy ? 0px : parent.width * (-0.32 + 1.32 * actv.fe);
                                width: Act.copy ? parent.width * Math.clamp(Act.prog-pct, 0, 1) : parent.width * 0.32;
                                animate width { duration: Theme.reduce-motion ? 1ms : 500ms; easing: Ease.out; }
                                border-radius: 2px;
                                background: Theme.accent;
                            }
                        }
                    }
                    Text {
                        text: Act.prog-meta;
                        color: Theme.sub;
                        font-size: 11.5px;
                        vertical-alignment: center;
                    }
                }
            }

            // #pdot: an app uses the camera (green) or the microphone (amber). Its title (who)
            // has no balloon on the closed island (hovering it opens the panel); it is the dot's
            // accessible name instead. Top right in the taller pills, centred otherwise.
            if !root.open: Rectangle {
                property <bool> on: Live.priv;
                property <color> c: Live.priv-cam ? Theme.ok : Theme.warn;
                property <bool> high: root.closed-mode == 2 || root.closed-mode == 3 || root.closed-mode == 6 || root.closed-mode == 8;
                width: 7px;
                height: 7px;
                x: parent.cx + parent.cw - (self.high ? 12px : 10px) - self.width;
                y: self.high ? 9px : (parent.ch - self.height) / 2;
                border-radius: 3.5px;
                background: self.c;
                drop-shadow-blur: 8px;
                drop-shadow-color: self.c;
                opacity: self.on ? 1 : 0;
                animate opacity { duration: Theme.reduce-motion ? 1ms : 300ms; }
                visible: self.opacity > 0;
                accessible-role: text;
                accessible-label: Live.priv-tip;
            }
            // Closed: a click opens the panel (the only way in when "open on hover" is off).
            if !root.open: TouchArea {
                clicked => { root.open-requested(); }
                scroll-event(e) => {
                    root.wheel(e.delta-y / 1px);
                    accept
                }
            }

            // ---------- closed: a notification's own button ----------
            // After the TouchArea above: the button takes its click, one beside it opens the page.
            Rectangle {
                property <bool> shown: root.closed-mode == 3 && !root.open && Notifs.code != "";
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                Btn {
                    x: parent.width - self.width - 8px;
                    y: (parent.height - self.height) / 2;
                    width: Notifs.code-w;
                    height: 28px;
                    radius: 14px;
                    primary: true;
                    icon: Notifs.call ? Ic.video : Ic.copy;
                    icon-size: 13px;
                    text: Notifs.code;
                    clicked => { Notifs.take-code(); }
                }
            }

            // ---------- closed: screenshot (#shotv) ----------
            // After the TouchArea above, so its buttons take the clicks; the rest of it does not
            // open the panel (Rust ignores the click in this mode).
            sv := Rectangle {
                property <bool> shown: root.closed-mode == 5 && !root.open;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                // .sbar i: scaleX 1 -> 0, linear, over the time the shot stays.
                property <float> bar: 0;
                property <bool> anim: false;
                animate bar { duration: self.anim ? Shot.bar-ms : 0ms; easing: linear; }
                property <int> gen: Shot.bar-gen;
                changed gen => {
                    self.anim = false;
                    self.bar = Shot.bar-from;
                    self.anim = true;
                    self.bar = 0;
                }
                property <bool> running: Shot.running;
                changed running => {
                    if !self.running {
                        self.anim = false;
                        self.bar = self.bar;
                    }
                }
                HorizontalLayout {
                    padding-left: 9px;
                    padding-right: 10px;
                    padding-top: 8px;
                    padding-bottom: 10px;
                    spacing: 10px;
                    VerticalLayout {
                        alignment: center;
                        // .sthumb: a click opens the screenshot
                        Rectangle {
                            width: Shot.thumb-w;
                            height: 68px;
                            border-radius: 10px;
                            background: #1c1c1f;
                            border-width: Theme.hair;
                            border-color: #ffffff24;
                            clip: true;
                            accessible-role: button;
                            accessible-label: Lang.en ? "Open the screenshot" : "Ekran görüntüsünü aç";
                            Image {
                                width: parent.width;
                                height: parent.height;
                                source: Shot.thumb;
                                image-fit: contain;
                            }
                            TouchArea {
                                mouse-cursor: MouseCursor.pointer;
                                clicked => { Shot.act("thumb"); }
                            }
                        }
                    }
                    VerticalLayout {
                        alignment: center;
                        spacing: 6px;
                        horizontal-stretch: 1;
                        HorizontalLayout {
                            spacing: 8px;
                            padding-left: 2px;
                            Text {
                                text: Lang.en ? "Screenshot" : "Ekran görüntüsü";
                                color: Theme.txt;
                                font-size: 13px;
                                font-weight: 600;
                                horizontal-stretch: 0;
                            }
                            Text {
                                text: Shot.head;
                                color: Theme.sub;
                                font-size: 11.5px;
                                vertical-alignment: center;
                                overflow: elide;
                                horizontal-stretch: 1;
                            }
                        }
                        HorizontalLayout {
                            height: 44px;
                            spacing: 6px;
                            ShotBtn {
                                icon: Ic7.scan;
                                label: Shot.busy ? (Lang.en ? "Reading…" : "Okunuyor…") : (Lang.en ? "Get text" : "Metni çıkar");
                                clicked => { Shot.act("ocr"); }
                            }
                            ShotBtn { icon: Ic7.shelf; label: Lang.en ? "To shelf" : "Rafa ekle"; clicked => { Shot.act("shelf"); } }
                            ShotBtn { icon: Ic7.phone; label: Lang.en ? "To phone" : "Telefona"; clicked => { Shot.act("phone"); } }
                            ShotBtn {
                                icon: Shot.saved ? Ic6.image : Ic.down;
                                label: Shot.saved ? (Lang.en ? "Open" : "Aç") : (Lang.en ? "Save" : "Kaydet");
                                clicked => { Shot.act(Shot.saved ? "open" : "save"); }
                            }
                        }
                    }
                }
                Rectangle {
                    x: 14px;
                    y: parent.height - 6px;
                    width: parent.width - 28px;
                    height: 2px;
                    border-radius: 1px;
                    background: Theme.txt.with-alpha(0.08);
                    clip: true;
                    Rectangle {
                        x: 0;
                        width: parent.width * sv.bar;
                        background: Theme.accent.with-alpha(0.8);
                    }
                }
            }

            // ---------- closed: something to do with what was copied ----------
            // The button lies over the TouchArea above; a click beside it opens the panel.
            Rectangle {
                property <bool> shown: root.closed-mode == 9 && !root.open;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                if Smart.icon != "": Icon {
                    x: 12px;
                    y: (parent.height - self.height) / 2;
                    width: 16px;
                    height: 16px;
                    d: Smart.icon;
                    tint: Theme.sub;
                }
                if Smart.icon == "": Rectangle {
                    x: 11px;
                    y: (parent.height - self.height) / 2;
                    width: 18px;
                    height: 18px;
                    border-radius: 9px;
                    border-width: Theme.hair;
                    border-color: Theme.panel-line;
                    background: Smart.color;
                }
                smt := Text {
                    x: 36px;
                    width: parent.width - self.x - 10px - smb.width - 5px;
                    height: parent.height;
                    text: Smart.text;
                    color: Theme.txt;
                    font-size: 13px;
                    vertical-alignment: center;
                    overflow: elide;
                }
                smb := Btn {
                    x: parent.width - self.width - 5px;
                    y: (parent.height - self.height) / 2;
                    width: self.preferred-width;
                    height: 26px;
                    radius: 13px;
                    text: Smart.button;
                    primary: true;
                    clicked => { Smart.act(); }
                }
            }

            // ---------- closed: a due reminder ----------
            // Buttons over the TouchArea above; a click beside them opens the list.
            Rectangle {
                property <bool> shown: root.closed-mode == 8 && !root.open;
                x: parent.cx;
                width: parent.cw;
                height: parent.ch;
                visible: self.opacity > 0;
                opacity: self.shown ? 1 : 0;
                animate opacity {
                    duration: self.shown ? Theme.d-in : Theme.d-out;
                    delay: self.shown ? Theme.d-out : 0ms;
                }
                // "Ertele" without a choice goes back to the three buttons; one shot, not a loop.
                Timer {
                    interval: 6s;
                    running: Rem.snoozing;
                    triggered => { Rem.snoozing = false; }
                }
                if self.visible: VerticalLayout {
                    padding: 12px;
                    spacing: 10px;
                    RemHead {
                        name: Rem.due-name;
                        sub: Rem.due-sub;
                        link: Rem.due-link;
                        plain: Rem.due-plain;
                        more: Rem.due-more;
                    }
                    HorizontalLayout {
                        spacing: 6px;
                        if !Rem.snoozing && !Rem.due-plain: RemBtn { text: Lang.en ? "Open" : "Aç"; primary: true; clicked => { Rem.act("open"); } }
                        if !Rem.snoozing: RemBtn { text: Lang.en ? "Snooze" : "Ertele"; clicked => { Rem.snoozing = true; } }
                        if !Rem.snoozing: RemBtn { text: Lang.en ? "Done" : "Tamam"; primary: Rem.due-plain; clicked => { Rem.act("done"); } }
                        if Rem.snoozing: RemBtn { text: Lang.en ? "10 min" : "10 dk"; clicked => { Rem.act("s0"); } }
                        if Rem.snoozing: RemBtn { text: Lang.en ? "1 hour" : "1 saat"; clicked => { Rem.act("s1"); } }
                        if Rem.snoozing: RemBtn { text: Lang.en ? "Tomorrow 09:00" : "Yarın 09:00"; clicked => { Rem.act("s2"); } }
                    }
                }
            }

            if root.mounted: Rectangle {
                // Fixed-size content anchored like the shell, so it does not slide sideways while
                // the shell grows.
                x: root.edge == 0 ? 0px
                    : root.edge == 2 ? shell.width - self.width
                    : (shell.width - self.width) / 2;
                y: 0;
                width: root.panel-w;
                height: root.panel-h;
                // Fades in while the glass grows over it, leaves before the glass has shrunk.
                property <bool> ready: false;
                init => {
                    self.ready = true;
                    keys.focus();
                }
                opacity: root.open && self.ready ? 1 : 0;
                animate opacity {
                    duration: root.open ? Theme.d-in : Theme.d-out;
                    delay: root.open ? Theme.d-out : 0ms;
                    easing: Ease.out;
                }

                // Esc goes back / closes, arrows and Page Up/Down flip pages. Key presses the
                // focused tile does not use bubble up to here.
                keys := FocusScope {
                    changed has-focus => {
                        if self.has-focus { Keyb.typing(false); }
                    }
                    key-pressed(e) => {
                        if e.text == Key.Escape {
                            if root.view == "notes" && Notes.typing {
                                // out of the note first, home with the next one
                                keys.focus();
                            } else if root.view == "weather" && Wx.searching {
                                Wx.stop-search();
                            } else if root.view == "weather" && Wx.from >= 0 {
                                Wx.choose(-1, -1);
                            } else if root.view == "calsrc" {
                                root.view-title = (Lang.en ? "Calendar" : "Takvim");
                                root.view = "calendar";
                            } else if root.view == "spotify" {
                                root.view-title = (Lang.en ? "Settings" : "Ayarlar");
                                root.view = "settings";
                            } else if root.view == "remcard" && Rem.editing {
                                root.view-title = (Lang.en ? "Reminders" : "Hatırlatmalar");
                                root.view = "remind";
                            } else if root.view != "" && (root.view != root.key-page || root.pinned) {
                                root.view = "";
                            } else {
                                root.close-requested();
                            }
                            return accept;
                        }
                        // The shelf's list: keys a focused button did not take (the page has no
                        // text field), not while the share window covers it.
                        if root.view == "shelf" && !Shelf.sharing && Shelf.items.length > 0 {
                            if e.text == Key.UpArrow {
                                Shelf.select(Math.max(0, Shelf.sel - 1));
                                return accept;
                            }
                            if e.text == Key.DownArrow {
                                Shelf.select(Math.min(Shelf.items.length - 1, Shelf.sel + 1));
                                return accept;
                            }
                            if e.text == Key.Return {
                                Shelf.open(Shelf.sel);
                                return accept;
                            }
                            if e.text == Key.Delete {
                                Shelf.remove(Shelf.sel);
                                return accept;
                            }
                        }
                        if (root.view == "cmd" || root.view == "song") && e.modifiers.control == e.modifiers.alt && Keyb.writes(e.text) {
                            root.bar-early += e.text;
                            return accept;
                        }
                        if root.view == "" && !Edit.on && (e.text == Key.DownArrow || e.text == Key.PageDown) {
                            root.page = Math.min(root.page + 1, root.page-count - 1);
                            return accept;
                        }
                        if root.view == "" && !Edit.on && (e.text == Key.UpArrow || e.text == Key.PageUp) {
                            root.page = Math.max(root.page - 1, 0);
                            return accept;
                        }
                        reject
                    }

                    // ---------- home grid ----------
                    if root.view == "" && !Edit.on: Rectangle {
                        // Back from a sub page the grid rises back in like a page (.enter), while
                        // the shell resizes to it, instead of popping in. `enter` is read before
                        // `ready` flips so the change animates (see the sub page below).
                        property <bool> ready: false;
                        property <float> enter: self.ready ? 1 : 0;
                        animate enter { duration: Theme.enter; easing: Ease.out; }
                        init => {
                            self.ready = self.enter < 1;
                            // Back from a sub page: its back button (if focused) is gone.
                            keys.focus();
                        }
                        opacity: self.enter;
                        x: 12px;
                        y: 12px - 5px * (1 - self.enter);
                        width: parent.width - 24px;
                        height: root.ph;

                        // Wheel / trackpad: 40px of travel flips a page, at most one every 450ms
                        // (app.js gwrap wheel handler). The Timer only runs while locked.
                        property <length> wheel-acc: 0;
                        property <bool> wheel-lock: false;
                        Timer {
                            interval: 450ms;
                            running: parent.wheel-lock;
                            triggered => { parent.wheel-lock = false; }
                        }
                        TouchArea {
                            scroll-event(e) => {
                                if parent.wheel-lock { return accept; }
                                // Slint reports wheel-down as negative delta-y.
                                parent.wheel-acc -= e.delta-y != 0 ? e.delta-y : e.delta-x;
                                if parent.wheel-acc >= 40px || parent.wheel-acc <= -40px {
                                    root.page = Math.max(0, Math.min(root.page-count - 1,
                                        root.page + (parent.wheel-acc > 0 ? 1 : -1)));
                                    parent.wheel-acc = 0;
                                    parent.wheel-lock = true;
                                }
                                accept
                            }
                        }

                        HorizontalLayout {
                            spacing: Board.gap;

                            if root.weather-card: Tile {
                                width: 128px;
                                radius: Theme.r-tile;
                                index: 0;
                                data: { id: "weather", name: (Lang.en ? "Weather" : "Hava durumu"), title: (Lang.en ? "Weather" : "Hava durumu"),
                                    design: root.weather-big ? 2 : 1 };
                                activate => {
                                    root.view-title = self.data.title;
                                    root.view = self.data.id;
                                }
                            }

                            // .pager: pages stacked vertically, the current one scrolled into view
                            // (.6s, iOS-like curve). 4px of slack on every side keeps focus rings
                            // of edge tiles visible; the 8px gap between pages keeps the
                            // neighbours out of it.
                            Rectangle {
                                width: 4 * Board.cw + 3 * Board.gap;
                                Rectangle {
                                    x: -4px;
                                    y: -4px;
                                    width: parent.width + 8px;
                                    height: parent.height + 8px;
                                    clip: true;
                                    Rectangle {
                                        x: 4px;
                                        y: 4px - root.page * (root.ph + 8px);
                                        animate y {
                                            duration: Theme.reduce-motion ? 1ms : 600ms;
                                            easing: cubic-bezier(0.32, 0.72, 0, 1);
                                        }
                                        for t[i] in root.tiles: Tile {
                                            x: t.col * Board.px;
                                            y: t.page * (root.ph + 8px) + t.row * Board.py;
                                            width: t.w * Board.cw + (t.w - 1) * Board.gap;
                                            height: t.h * Board.ch + (t.h - 1) * Board.gap;
                                            data: t;
                                            index: i + 1;
                                            current: t.page == root.page;
                                            activate => {
                                                // doShot / doOcr: these tiles act instead of opening a page
                                                if t.id == "shot" {
                                                    Shot.take();
                                                } else if t.id == "ocr" {
                                                    Shot.capture-text();
                                                } else if t.id == "dnd" {
                                                    // app.js dndTileClick: a switch, not a page
                                                    Notifs.dnd-toggle();
                                                } else {
                                                    root.view-title = t.title;
                                                    root.view = t.id;
                                                }
                                            }
                                            // Tab into a tile on another page brings that page in.
                                            focused => { root.page = t.page; }
                                        }
                                    }
                                }
                            }

                            // .vcol: page dots on the side (6px, faint; the current one txt),
                            // the pencil that starts edit mode under them.
                            Rectangle {
                                width: 22px;
                                VerticalLayout {
                                    alignment: center;
                                    spacing: 6px;
                                    for i in root.page-count: Rectangle {
                                        x: (parent.width - 6px) / 2;
                                        width: 6px;
                                        height: 6px;
                                        border-radius: 3px;
                                        background: i == root.page ? Theme.txt : Theme.faint;
                                        animate background { duration: Theme.d-touch; easing: Ease.touch; }
                                        Tipper { width: parent.width; height: parent.height; text: (Lang.en ? "Page " : "Sayfa ") + (i + 1); on: pd.has-hover; pressed: pd.pressed; }
                                        pd := TouchArea {
                                            mouse-cursor: MouseCursor.pointer;
                                            clicked => { root.page = i; }
                                        }
                                    }
                                    Rectangle { height: 4px; }
                                    Rectangle {
                                        height: 22px;
                                        opacity: ge.hovered ? 1 : 0.55;
                                        animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                                        // 28 px hit target like every other icon button; it
                                        // overhangs the 22 px column into the gaps around it.
                                        ge := IconButton {
                                            x: (parent.width - self.width) / 2;
                                            y: (parent.height - self.height) / 2;
                                            width: 28px;
                                            height: 28px;
                                            commands: Ic6.pencil;
                                            glyph: 13px;
                                            tooltip: Lang.en ? "Edit tiles" : "Kutuları düzenle";
                                            clicked => { Edit.start(); }
                                        }
                                    }
                                }
                            }

                            if root.media-pin: Tile {
                                width: 2 * Board.cw + Board.gap;
                                index: root.tiles.length + 1;
                                data: { id: "media", name: (Lang.en ? "Media" : "Medya"), title: (Lang.en ? "Media" : "Medya"),
                                    design: root.media-big ? 2 : 1 };
                                activate => {
                                    root.view-title = self.data.title;
                                    root.view = self.data.id;
                                }
                            }
                        }
                    }

                    // ---------- home grid in edit mode (app.js vGrid with ui.edit) ----------
                    if root.view == "" && Edit.on: Rectangle {
                        init => { keys.focus(); }
                        x: 12px;
                        y: 12px;
                        width: parent.width - 24px;
                        height: parent.height - 22px;
                        // edit::BOARD_H: one whole page box and the top of the next (the board
                        // scrolls), so edit mode stays inside the 360 px page limit.
                        property <length> board-h: 248px;
                        // .gwrap: the fixed cards are not edited (.45, no clicks)
                        HorizontalLayout {
                            y: 0;
                            height: parent.board-h;
                            spacing: Board.gap;
                            if root.weather-card: Rectangle {
                                width: 128px;
                                opacity: 0.45;
                                Tile {
                                    radius: Theme.r-tile;
                                    index: 0;
                                    data: { id: "weather", name: (Lang.en ? "Weather" : "Hava durumu"), title: (Lang.en ? "Weather" : "Hava durumu"), design: 2 };
                                }
                                TouchArea { }
                            }
                            eb := EditBoard {
                                width: 4 * Board.cw + 3 * Board.gap;
                            }
                            Rectangle { width: 22px; }
                            if root.media-pin: Rectangle {
                                width: 2 * Board.cw + Board.gap;
                                opacity: 0.45;
                                Tile {
                                    index: 1;
                                    data: { id: "media", name: (Lang.en ? "Media" : "Medya"), title: (Lang.en ? "Media" : "Medya"), design: 2 };
                                }
                                TouchArea { }
                            }
                        }
                        // .tray: removed tiles; a click puts one on the page in view
                        HorizontalLayout {
                            y: parent.board-h + 8px;
                            height: 40px;
                            padding-left: 2px;
                            padding-right: 4px;
                            spacing: 10px;
                            Lb {
                                text: Lang.en ? "REMOVED" : "KALDIRILANLAR";
                                vertical-alignment: center;
                            }
                            Flickable {
                                horizontal-stretch: 1;
                                content-width: Math.max(self.width, hl.preferred-width);
                                hl := HorizontalLayout {
                                    alignment: start;
                                    spacing: 6px;
                                    padding-left: 4px;
                                    for c in Edit.hidden: VerticalLayout {
                                        alignment: center;
                                        HiddenChipBtn {
                                            c: c;
                                            clicked => { Edit.add(c.id, eb.cur); }
                                        }
                                    }
                                }
                                if Edit.hidden.length == 0: Text {
                                    width: parent.width;
                                    height: parent.height;
                                    text: Lang.en ? "Click the − on a tile to remove it. It shows up here." : "Kaldırmak için kutudaki − işaretine dokun. Burada görünür.";
                                    color: Theme.dim;
                                    font-size: 12px;
                                    vertical-alignment: center;
                                    overflow: elide;
                                }
                            }
                        }
                        // .foot: "Bitti" and the hint
                        HorizontalLayout {
                            y: parent.board-h + 8px + 40px + 6px;
                            height: 24px;
                            spacing: 12px;
                            Rectangle {
                                width: dl.preferred-width + 24px;
                                border-radius: 12px;
                                accessible-role: button;
                                accessible-label: Lang.en ? "Finish editing" : "Düzenlemeyi bitir";
                                property <float> s: dt.pressed ? 0.94 : 1;
                                animate s { duration: dt.pressed ? Theme.d-press : Theme.d-follow; easing: dt.pressed ? Ease.touch : Ease.follow; }
                                Rectangle {
                                    x: (parent.width - self.width) / 2;
                                    y: (parent.height - self.height) / 2;
                                    width: parent.width * parent.s;
                                    height: parent.height * parent.s;
                                    border-radius: 12px;
                                    background: dt.has-hover ? Theme.accent.brighter(0.08) : Theme.accent;
                                    animate background { duration: Theme.d-touch; easing: Ease.touch; }
                                }
                                dl := Text {
                                    text: Lang.en ? "Done" : "Bitti";
                                    color: Theme.on-accent;
                                    font-size: 12px;
                                    font-weight: 600;
                                    horizontal-alignment: center;
                                    vertical-alignment: center;
                                }
                                if dk.has-focus: FocusRing { radius: 12px; w: parent.width; h: parent.height; }
                                dk := FocusScope {
                                    focus-on-click: false;
                                    key-pressed(e) => {
                                        if e.text == Key.Return || e.text == " " {
                                            Edit.done();
                                            return accept;
                                        }
                                        reject
                                    }
                                }
                                Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Finish editing" : "Düzenlemeyi bitir"; on: dt.has-hover; pressed: dt.pressed; }
                                dt := TouchArea {
                                    mouse-cursor: MouseCursor.pointer;
                                    clicked => { Edit.done(); }
                                }
                            }
                            Text {
                                text: Lang.en ? "Drag a tile to another page · pull its edge to resize" : "Kutuyu başka sayfaya sürükle · kenarından çekerek boyutlandır";
                                color: Theme.dim;
                                font-size: 11.5px;
                                vertical-alignment: center;
                                overflow: elide;
                                horizontal-stretch: 1;
                            }
                        }
                    }

                    // ---------- sub page: header + (still empty) view ----------
                    if root.view != "": Rectangle {
                        x: 12px;
                        // .enter: the page fades in and rises 5px into place, header included,
                        // while the shell grows or shrinks to the page's size.
                        y: 12px - 5px * (1 - self.enter);
                        width: parent.width - 24px;
                        // The page ends 12 px above the panel's bottom edge (light theme); Rust's
                        // PAGE_TOP is the panel height the header and these paddings take.
                        height: parent.height - 18px;
                        property <bool> ready: false;
                        property <float> enter: self.ready ? 1 : 0;
                        animate enter { duration: Theme.enter; easing: Ease.out; }
                        init => {
                            // Read `enter` (0) before flipping `ready`: a property first computed
                            // after the flip has no old value to animate from, and the page simply
                            // popped in (the same held for every `if` element's init fade).
                            self.ready = self.enter < 1;
                            // The tile that had keyboard focus is gone with the grid; without
                            // this, Esc would have nobody to go to.
                            keys.focus();
                        }
                        opacity: self.enter;

                        // The song search takes its field along when it closes: the keyboard comes
                        // back here (a search that opens asks for it a moment later).
                        property <int> beside: Song.panel;
                        changed beside => { keys.focus(); }

                        // A click on an empty spot takes the focus out of a text field, like a
                        // click on a page's background does in the browser.
                        TouchArea {
                            clicked => { keys.focus(); }
                        }

                        // #bar: 30px, gap 8px, 10px below.
                        if root.view != "song" && root.view != "cmd": HorizontalLayout {
                            y: 0;
                            height: 30px;
                            spacing: 8px;
                            VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: "M19 12H5M11 6l-6 6 6 6";
                                    tooltip: Lang.en ? "Back" : "Geri";
                                    // app.js: `go({ calsrc: 'calendar' }[name] || 'grid')`
                                    clicked => {
                                        if root.view == "calsrc" {
                                            root.view-title = (Lang.en ? "Calendar" : "Takvim");
                                            root.view = "calendar";
                                        } else if root.view == "spotify" {
                                            root.view-title = (Lang.en ? "Settings" : "Ayarlar");
                                            root.view = "settings";
                                        } else if root.view == "remcard" && Rem.editing {
                                            root.view-title = (Lang.en ? "Reminders" : "Hatırlatmalar");
                                            root.view = "remind";
                                        } else {
                                            root.view = "";
                                        }
                                    }
                                }
                            }
                            Text {
                                // The narrow page has no room for it beside three players.
                                text: root.view == "media" && Media.apps.length > 2 && parent.width < 400px ? "" : root.view-title;
                                color: Theme.txt;
                                font-size: 14px;
                                font-weight: 600;
                                vertical-alignment: center;
                                horizontal-stretch: 1;
                            }
                            // #barActions of the notifications page: Do Not Disturb, clear all
                            // (a second click confirms).
                            if root.view == "calc": VerticalLayout {
                                alignment: center;
                                Seg {
                                    items: ["DEG", "RAD"];
                                    sel: Calc.rad ? 1 : 0;
                                    chosen(i) => { Calc.set-rad(i == 1); }
                                }
                            }
                            if root.view == "timer": VerticalLayout {
                                alignment: center;
                                Seg {
                                    items: Lang.en ? ["Timer", "Stopwatch"] : ["Zamanlayıcı", "Kronometre"];
                                    sel: Tmr.sw-page ? 1 : 0;
                                    chosen(i) => { Tmr.mode(i == 1); }
                                }
                            }
                            // The place, which opens the city search, and "find my location"
                            if root.view == "weather" && !Wx.searching: VerticalLayout {
                                alignment: center;
                                Btn {
                                    height: 28px;
                                    max-width: self.preferred-width;
                                    radius: 14px;
                                    text: Wx.place == "" ? (Lang.en ? "Choose a city" : "Şehir seç") : Wx.place;
                                    icon: Ic.loc;
                                    icon-size: 13px;
                                    tooltip: Lang.en ? "Change the city" : "Şehri değiştir";
                                    clicked => { Wx.searching = true; }
                                }
                            }
                            if root.view == "weather" && Wx.searching: VerticalLayout {
                                alignment: center;
                                Field {
                                    width: 230px;
                                    height: 28px;
                                    placeholder: Lang.en ? "Search a city" : "Şehir ara";
                                    init => { self.focus-in(); }
                                    edited(t) => { Wx.query(t); }
                                    // Enter takes the first result.
                                    accepted => { if Wx.res == 1 && Wx.places.length > 0 { Wx.pick(0); } }
                                    key(e) => {
                                        if e.text == Key.Escape {
                                            Wx.stop-search();
                                            keys.focus();
                                            return accept;
                                        }
                                        reject
                                    }
                                }
                            }
                            if root.view == "weather": VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: "M12 2.500v3.500M12 18v3.500M2.500 12H6M18 12h3.500M18 12a6 6 0 1 1-12 0a6 6 0 1 1 12 0";
                                    glyph: 15px;
                                    tooltip: Lang.en ? "Find my location" : "Konumumu bul";
                                    clicked => { Wx.stop-search(); Wx.auto(); }
                                }
                            }
                            if root.view == "text": HorizontalLayout {
                                spacing: 8px;
                                VerticalLayout {
                                    alignment: center;
                                    Btn {
                                        height: 28px;
                                        radius: 14px;
                                        width: self.preferred-width;
                                        icon: Ic.clip;
                                        icon-size: 13px;
                                        text: Lang.en ? "From clipboard" : "Panodan al";
                                        clicked => { TextTool.paste(); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    Btn {
                                        height: 28px;
                                        radius: 14px;
                                        primary: true;
                                        width: self.preferred-width;
                                        enabled: TextTool.has;
                                        icon: Ic.copy;
                                        icon-size: 13px;
                                        text: Lang.en ? "Copy" : "Kopyala";
                                        clicked => { TextTool.copy(); }
                                    }
                                }
                            }
                            if root.view == "fx": Text {
                                text: Fx.src;
                                color: Theme.sub;
                                font-size: 12px;
                                vertical-alignment: center;
                            }
                            if root.view == "qr": VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: Ic.folder;
                                    tooltip: Lang.en ? "Open the saved files folder" : "Kaydedilenler klasörünü aç";
                                    clicked => { Qr.open-dir(); }
                                }
                            }
                            // .trbadge
                            if root.view == "translate": VerticalLayout {
                                alignment: center;
                                Rectangle {
                                    width: 30px;
                                    height: 30px;
                                    border-radius: 15px;
                                    background: Theme.accent;
                                    Tipper { width: parent.width; height: parent.height; text: Lang.en ? "Translation" : "Çeviri"; on: tb.has-hover; }
                                    tb := TouchArea { }
                                    Text {
                                        text: "文A";
                                        color: Theme.on-accent;
                                        font-size: 11.5px;
                                        font-weight: 600;
                                        horizontal-alignment: center;
                                        vertical-alignment: center;
                                    }
                                }
                            }
                            if root.view == "media" && Media.apps.length > 1: VerticalLayout {
                                alignment: center;
                                PlayerSwitch { }
                            }
                            if root.view == "media" && Song.linked: VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: Ic6.search;
                                    tooltip: Song.panel == 1 ? (Lang.en ? "Close the search" : "Aramayı kapat") : (Lang.en ? "Search songs on Spotify" : "Spotify’da şarkı ara");
                                    glyph: 16px;
                                    on: Song.panel == 1;
                                    on-color: Theme.ink;
                                    clicked => { Song.toggle(1); }
                                }
                            }
                            if root.view == "media" && Song.linked && (Media.has || Song.panel == 2): VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: "M3 6h12M3 11h12M3 16h7M15 13.5v7l6-3.5z";
                                    tooltip: Song.panel == 2 ? (Lang.en ? "Close the queue" : "Sırayı kapat") : (Lang.en ? "Next songs on Spotify" : "Spotify’da sıradaki şarkılar");
                                    glyph: 16px;
                                    on: Song.panel == 2;
                                    on-color: Theme.ink;
                                    clicked => { Song.toggle(2); }
                                }
                            }
                            if root.view == "media" && Media.has: VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: "M17 6H3M21 12H8M21 18H8M3 12v6";
                                    tooltip: Lyr.on ? (Lang.en ? "Hide lyrics" : "Şarkı sözlerini kapat") : (Lang.en ? "Show lyrics (searched on lrclib.net)" : "Şarkı sözlerini aç (lrclib.net’te aranır)");
                                    on: Lyr.on && !Song.on;
                                    on-color: Theme.ink;
                                    // The search and the queue cover the lyrics: the first click brings them back.
                                    clicked => {
                                        if Song.on { Song.toggle(Song.panel); if !Lyr.on { Lyr.toggle(); } }
                                        else { Lyr.toggle(); }
                                    }
                                }
                            }
                            if root.view == "calendar": HorizontalLayout {
                                spacing: 4px;
                                alignment: end;
                                Text {
                                    text: Cal.sync-text;
                                    color: Theme.dim;
                                    font-size: 11px;
                                    vertical-alignment: center;
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic.refresh;
                                        tooltip: Lang.en ? "Sync now" : "Şimdi eşitle";
                                        glyph: 15px;
                                        on: Cal.syncing;
                                        clicked => { Cal.sync(); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71";
                                        tooltip: Lang.en ? "Connected calendars" : "Bağlı takvimler";
                                        clicked => {
                                            root.view-title = (Lang.en ? "Connected calendars" : "Bağlı takvimler");
                                            root.view = "calsrc";
                                        }
                                    }
                                }
                            }
                            // #barActions of vSettings: the update button (#supd: check, or
                            // "Şimdi kur" once a download is ready) and the version (.ver).
                            if root.view == "settings": HorizontalLayout {
                                spacing: 8px;
                                VerticalLayout {
                                    alignment: center;
                                    Btn {
                                        height: 28px;
                                        radius: 14px;
                                        weight: 500;
                                        text: Prefs.upd-label;
                                        tooltip: Prefs.upd-tip;
                                        primary: Prefs.upd-ready;
                                        enabled: !Prefs.upd-busy;
                                        clicked => { Prefs.update-click(); }
                                    }
                                }
                                Text {
                                    text: "Nesos " + Prefs.version;
                                    color: Theme.dim;
                                    font-size: 12px;
                                    vertical-alignment: center;
                                }
                            }
                            if root.view == "notes" && Notes.any: VerticalLayout {
                                alignment: center;
                                Btn {
                                    height: 28px;
                                    radius: 14px;
                                    primary: true;
                                    width: self.preferred-width;
                                    icon: Ic.plus;
                                    icon-size: 14px;
                                    text: Lang.en ? "New note" : "Yeni not";
                                    clicked => { Notes.add(); }
                                }
                            }
                            if root.view == "clipboard" && Clips.any: HorizontalLayout {
                                spacing: 6px;
                                VerticalLayout {
                                    alignment: center;
                                    ClipSearch { by-key: root.key-page == "clipboard"; }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM14 4v16";
                                        tooltip: Clips.preview ? (Lang.en ? "Hide the preview" : "Önizlemeyi kapat") : (Lang.en ? "Show the preview" : "Önizlemeyi aç");
                                        on: Clips.preview;
                                        on-color: Theme.ink;
                                        clicked => { Clips.toggle-preview(); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic6.trash;
                                        tooltip: Lang.en ? "Clear everything not pinned" : "Sabitlenmemişleri temizle";
                                        clicked => { Clips.clear(); }
                                    }
                                }
                            }
                            // #pdir: the folder files from phones go to
                            if root.view == "phone" && PhoneLink.paired: VerticalLayout {
                                alignment: center;
                                IconButton {
                                    commands: Ic.folder;
                                    tooltip: Lang.en ? "Received files folder" : "Gelen dosyalar klasörü";
                                    clicked => { PhoneLink.open-dir(); }
                                }
                            }
                            if root.view == "launch": HorizontalLayout {
                                spacing: 4px;
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic.undo;
                                        glyph: 15px;
                                        tooltip: Lang.en ? "Back to the defaults" : "Varsayılanlara dön";
                                        clicked => { Launch.reset(); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic6.pencil;
                                        glyph: 15px;
                                        tooltip: Lang.en ? "Edit" : "Düzenle";
                                        on: Launch.editing;
                                        on-color: Theme.ink;
                                        clicked => { Launch.toggle-edit(); }
                                    }
                                }
                            }
                            if root.view == "start": HorizontalLayout {
                                spacing: 4px;
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic7.doc;
                                        tooltip: Lang.en ? "Documents" : "Belgeler";
                                        clicked => { Start.folder("%documents%"); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic.down;
                                        tooltip: Lang.en ? "Downloads" : "İndirilenler";
                                        clicked => { Start.folder("%downloads%"); }
                                    }
                                }
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: Ic6.image;
                                        tooltip: Lang.en ? "Pictures" : "Resimler";
                                        clicked => { Start.folder("%pictures%"); }
                                    }
                                }
                            }
                            if root.view == "notifs": HorizontalLayout {
                                spacing: 4px;
                                VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: "M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1z";
                                        tooltip: Notifs.dnd-by != "" ? (Lang.en ? Notifs.dnd-by + " is in do not disturb" : Notifs.dnd-by + " rahatsız etme modunda")
                                            : Notifs.dnd ? (Lang.en ? "Turn off do not disturb" : "Rahatsız etmeyi kapat")
                                            : (Lang.en ? "Do not disturb: notifications stay off the island" : "Rahatsız etme: bildirimler adada gösterilmez");
                                        on: Notifs.dnd;
                                        on-color: #a78bfa;
                                        clicked => { Notifs.dnd-toggle(); }
                                    }
                                }
                                if Notifs.any: VerticalLayout {
                                    alignment: center;
                                    IconButton {
                                        commands: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13";
                                        tooltip: Notifs.sure ? (Lang.en ? "Sure? Click again" : "Emin misin? Tekrar tıkla") : (Lang.en ? "Clear all" : "Tümünü temizle");
                                        on: Notifs.sure;
                                        on-color: Theme.err;
                                        clicked => { Notifs.clear(); }
                                    }
                                }
                            }
                        }
                        if root.view == "notifs": NotifsPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "calc": CalcPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "text": TextPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "pick": ColorPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "timer" && !Tmr.sw-page: TimerPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "timer" && Tmr.sw-page: StopwatchPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "qr": QrPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "weather": WeatherPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "fx": FxPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "translate": TranslatePage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "media": MediaPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "song": SongSearch {
                            bar: true;
                            seq: root.bar-seq;
                            early <=> root.bar-early;
                            y: 0;
                            height: parent.height - 6px;
                            width: parent.width;
                        }
                        if root.view == "cmd": CmdBar {
                            seq: root.bar-seq;
                            early <=> root.bar-early;
                            y: 0;
                            height: parent.height - 6px;
                            width: parent.width;
                        }
                        if root.view == "spotify": SpotifyPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "calendar": CalPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "calsrc": CalSrcPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "settings": SettingsPage {
                            go-spotify => {
                                root.view-title = "Spotify";
                                root.view = "spotify";
                            }
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "notes": NotesPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "clipboard": ClipPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "launch": LaunchPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "remind": RemPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "mixer": MixerPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "remcard": RemCard {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "start": StartPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "shelf": ShelfPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "ocr": OcrPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "phone": PhonePage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view == "monitor": MonitorPage {
                            y: 40px;
                            height: parent.height - 40px - 6px;
                            width: parent.width;
                        }
                        if root.view != "notifs" && root.view != "calc" && root.view != "text"
                            && root.view != "pick" && root.view != "timer" && root.view != "qr"
                            && root.view != "weather" && root.view != "fx" && root.view != "translate"
                            && root.view != "media" && root.view != "calendar" && root.view != "calsrc"
                            && root.view != "settings" && root.view != "notes" && root.view != "clipboard"
                            && root.view != "launch" && root.view != "start" && root.view != "remind" && root.view != "mixer" && root.view != "song" && root.view != "cmd" && root.view != "spotify" && root.view != "remcard" && root.view != "shelf" && root.view != "ocr"
                            && root.view != "monitor" && root.view != "phone": Text {
                            y: 40px;
                            height: parent.height - 40px;
                            width: parent.width;
                            text: Lang.en ? "This page is not ready yet." : "Bu sayfa henüz hazır değil.";
                            color: Theme.dim;
                            font-size: 12.5px;
                            horizontal-alignment: center;
                            vertical-alignment: center;
                        }
                    }
                }
            }
        }

        // #pinBtn: pins the panel open (app.js setPinned). In the middle of the panel's top edge,
        // above everything else; its hit area reaches up through the 6 px gap to the screen edge
        // (inside the window region), so a flick to the top of the screen finds it. It ends where
        // the grid and the page header begin (12 px into the panel). Pinned: accent and tilted.
        pin-btn := Rectangle {
            property <bool> live: root.open && root.mounted;
            property <string> tip: root.pinned ? (Lang.en ? "Unpin (Ctrl+Alt+N)" : "Sabitlemeyi kaldır (Ctrl+Alt+N)") : (Lang.en ? "Keep open (Ctrl+Alt+N)" : "Açık sabitle (Ctrl+Alt+N)");
            width: 40px;
            height: shell.y + 12px;
            x: shell.x + (shell.width - self.width) / 2;
            y: 0;
            // style.css: fades in .25s after .15s with the open panel. Out as fast as the panel's
            // content, or it hangs over the pill that is coming back.
            opacity: self.live ? 1 : 0;
            animate opacity {
                duration: Theme.reduce-motion ? 1ms : self.live ? 250ms : Theme.d-out;
                delay: self.live && !Theme.reduce-motion ? 150ms : 0ms;
            }
            visible: self.opacity > 0;
            accessible-role: button;
            accessible-label: self.tip;
            accessible-checkable: true;
            accessible-checked: root.pinned;
            accessible-action-default => { root.pin-toggle(); }
            // #pinBtn:active { transform: scale(.85) }
            property <float> s: pt.pressed ? 0.85 : 1;
            animate s { duration: pt.pressed ? Theme.d-press : Theme.d-follow; easing: pt.pressed ? Ease.touch : Ease.follow; }
            property <length> cy: shell.y + 7px;
            Rectangle {
                width: 26px * parent.s;
                height: 12px * parent.s;
                x: (parent.width - self.width) / 2;
                y: parent.cy - self.height / 2;
                border-radius: self.height / 2;
                background: pt.has-hover ? Theme.tile-h : transparent;
                animate background { duration: Theme.d-touch; easing: Ease.touch; }
            }
            // Upright and tilted pin crossfade (instant with reduced motion).
            Path {
                width: 11px * parent.s;
                height: 11px * parent.s;
                x: (parent.width - self.width) / 2;
                y: parent.cy - self.height / 2;
                viewbox-width: 24;
                viewbox-height: 24;
                commands: Ic6.pin;
                fill: transparent;
                stroke: pt.has-hover ? Theme.txt : Theme.dim;
                stroke-width: 1.2px;
                stroke-line-cap: round;
                opacity: root.pinned ? 0 : 1;
                animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
                animate stroke { duration: Theme.d-touch; easing: Ease.touch; }
            }
            Path {
                width: 11px * parent.s;
                height: 11px * parent.s;
                x: (parent.width - self.width) / 2;
                y: parent.cy - self.height / 2;
                viewbox-width: 24;
                viewbox-height: 24;
                commands: Ic6.pin-tilt;
                fill: transparent;
                stroke: Theme.accent;
                stroke-width: 1.2px;
                stroke-line-cap: round;
                opacity: root.pinned ? 1 : 0;
                animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
            }
            if pk.has-focus: FocusRing {
                x: (parent.width - 26px) / 2 - 4px;
                y: parent.cy - 6px - 4px;
                radius: 6px;
                w: 26px;
                h: 12px;
            }
            pk := FocusScope {
                enabled: parent.live;
                focus-on-click: false;
                key-pressed(e) => {
                    if e.text == Key.Return || e.text == " " {
                        root.pin-toggle();
                        return accept;
                    }
                    reject
                }
            }
            Tipper { width: parent.width; height: parent.height; text: parent.tip; on: pt.has-hover || pk.has-focus; pressed: pt.pressed; }
            pt := TouchArea {
                enabled: parent.live;
                mouse-cursor: MouseCursor.pointer;
                clicked => { root.pin-toggle(); }
            }
        }

        // ---------- the islands beside the shell, each with its panel (crate::side) ----------
        // The timer stands next to the shell, Claude after it.
        tbub := SideBubble {
            on: Tmr.on && !(root.open && root.view == "timer");
            left: root.edge == 2;
            next: root.edge == 2 ? shell.x : shell.x + shell.width;
            room: root.width;
            dx: root.shake-dx;
            h: root.side-h;
            top: root.open ? root.open-top : root.closed-top;
            w: Math.ceil((9px + 16px + 7px + (Tmr.kind == 2 ? td.preferred-width : tn.preferred-width) + 13px) / 1px) * 1px;
            island-open: root.open;
            geo-dur: root.geo-dur;
            flat: root.capsule ? 0 : shell.shut;
            expanded: Tmr.card;
            name: (Tmr.kind > 2 ? (Lang.en ? "Stopwatch: " : "Kronometre: ") : (Lang.en ? "Timer: " : "Zamanlayıcı: ")) + (Tmr.kind == 2 ? (Lang.en ? "time is up" : "süre doldu") : Tmr.left)
                + (Tmr.kind == 1 || Tmr.kind == 4 ? (Lang.en ? ", paused" : ", duraklatıldı") : "");
            tap => { Tmr.tap(); }
            fit => { root.side-fit(); }
            told(x, y, w, h, t, b, o) => { root.side-moved(3, x, y, w, h, t, b, o); }
            TimerMark { x: 9px; y: (parent.height - self.height) / 2; }
            tn := Num {
                x: 32px;
                width: self.preferred-width;
                height: parent.height;
                visible: Tmr.kind != 2;
                text: Tmr.left;
                ink: Tmr.kind == 1 || Tmr.kind == 4 ? Theme.sub : Theme.txt;
            }
            td := Text {
                x: 32px;
                width: self.preferred-width;
                height: parent.height;
                visible: Tmr.kind == 2;
                text: Lang.en ? "Time is up" : "Süre doldu";
                color: Theme.txt;
                font-size: 12.5px;
                vertical-alignment: center;
            }
        }
        tpan := SidePanel {
            on: tbub.on && Tmr.card;
            left: tbub.left;
            bx: tbub.x;
            bw: tbub.width;
            by: tbub.y + tbub.height;
            room: root.width;
            // four buttons in a row
            w: 330px;
            h: 28px + tc.need;
            covers: root.open && self.x < shell.x + shell.width && self.x + self.width > shell.x;
            fit => { root.side-fit(); }
            told(x, y, w, h, t, b, o) => { root.side-moved(4, x, y, w, h, t, b, o); }
            tc := TimerCard {
                x: 14px;
                y: 14px;
                width: tpan.w - 28px;
                height: self.need;
            }
        }
        bub := SideBubble {
            on: Claude.on;
            left: root.edge == 2;
            // Makes room as the timer comes and goes.
            next: root.edge == 2 ? shell.x - tbub.takes : shell.x + shell.width + tbub.takes;
            room: root.width;
            h: root.side-h;
            top: root.open ? root.open-top : root.closed-top;
            property <length> named: Claude.label == "" ? 0px : 7px + Math.min(bl.preferred-width, 190px);
            w: Claude.label == "" && Claude.over == 0 ? self.h
                : Math.ceil((9px + 14px + self.named + (Claude.over > 0 ? 7px + 14px : 0px) + (Claude.label == "" ? 9px : 13px)) / 1px) * 1px;
            island-open: root.open;
            geo-dur: root.geo-dur;
            flat: root.capsule ? 0 : shell.shut;
            expanded: Claude.open;
            name: "Claude: " + (Claude.mark == 0 ? (Claude.label == "" ? (Lang.en ? "working" : "çalışıyor") : Claude.label + (Lang.en ? " sessions working" : " oturum çalışıyor"))
                : Claude.mark == 2 ? Claude.label + (Lang.en ? " is done" : " bitti") : Claude.label == "" ? (Lang.en ? "failed" : "hata verdi") : Claude.label)
                + (Claude.over > 0 ? (Lang.en ? ", one is done" : ", biten var") : "");
            tap => { Claude.tap(); }
            fit => { root.side-fit(); }
            told(x, y, w, h, t, b, o) => { root.side-moved(1, x, y, w, h, t, b, o); }
            ClaudeMark {
                x: Claude.label == "" && Claude.over == 0 ? (parent.width - self.width) / 2 : 9px;
                animate x { duration: Theme.d-follow; easing: Ease.follow; }
                y: (parent.height - self.height) / 2;
                mark: Claude.mark;
                live: bub.on;
            }
            if Claude.over > 0: ClaudeMark {
                x: 9px + 14px + bub.named + 7px;
                y: (parent.height - self.height) / 2;
                mark: Claude.over;
            }
            bl := Text {
                x: 30px;
                width: Math.min(self.preferred-width, 190px);
                height: parent.height;
                visible: Claude.label != "";
                text: Claude.label;
                color: Theme.txt;
                font-size: 12.5px;
                vertical-alignment: center;
                overflow: elide;
            }
        }
        bpan := SidePanel {
            property <bool> quiz: Claude.asking && Claude.quiz;
            on: Claude.on && Claude.open;
            left: bub.left;
            bx: bub.x;
            bw: bub.width;
            by: bub.y + bub.height;
            room: root.width;
            // Wider for a text to look at: its lines do not wrap.
            w: self.quiz && (Claude.peek || Claude.drawn) ? 420px : 300px;
            h: 24px + (self.quiz ? cq.need : Claude.asking ? ca.need : Claude.rows.length * 42px - 6px);
            covers: root.open && self.x < shell.x + shell.width && self.x + self.width > shell.x;
            fit => { root.side-fit(); }
            told(x, y, w, h, t, b, o) => { root.side-moved(2, x, y, w, h, t, b, o); }
            ca := ClaudeAsk {
                visible: Claude.asking && !Claude.quiz;
                x: 12px;
                y: 12px;
                width: bpan.w - 24px;
                height: self.need;
            }
            cq := ClaudeQuiz {
                visible: bpan.quiz;
                x: 12px;
                y: 12px;
                width: bpan.w - 24px;
                height: self.need;
            }
            if !Claude.asking && bpan.visible: ClaudeList {
                x: 12px;
                y: 12px;
                width: bpan.w - 24px;
                height: bpan.h - 24px;
            }
        }

        // What the user wants to see while the island rests: date, weather and own words in one
        // bubble, a thin line between them. Left of the island (user's choice), where it has the side for
        // itself; at a screen edge last in the row, so its coming and going moves no other.
        rbub := SideBubble {
            property <length> dw: Rest.date == "" ? 0px : rd.preferred-width;
            property <length> tw: Rest.temp == "" ? 0px : 16px + 5px + rt.preferred-width;
            property <length> ww: Rest.words == "" ? 0px : Math.min(rw.preferred-width, 170px);
            // 8 px on either side of a line
            property <length> tx: 12px + (self.dw > 0px ? self.dw + 17px : 0px);
            property <length> wx: self.tx + (self.tw > 0px ? self.tw + 17px : 0px);
            // Not before the shell is nearly back to its size: following a closing panel's edge, it
            // would come in from outside the window.
            on: Rest.on && !root.open && shell.width < root.closed-w + 24px && self.dw + self.tw + self.ww > 0px;
            left: root.edge != 0;
            next: root.edge == 1 ? shell.x : root.edge == 2 ? bub.next - bub.takes : bub.next + bub.takes;
            room: root.width;
            h: root.side-h;
            top: root.open ? root.open-top : root.closed-top;
            w: Math.ceil(((self.ww > 0px ? self.wx + self.ww : self.tw > 0px ? self.tx + self.tw : 12px + self.dw) + 12px) / 1px) * 1px;
            island-open: root.open;
            geo-dur: root.geo-dur;
            flat: root.capsule ? 0 : shell.shut;
            plain: true;
            name: Rest.date + (Rest.date != "" && Rest.temp + Rest.words != "" ? ", " : "")
                + (Rest.temp == "" ? "" : Rest.temp + " " + Rest.cond) + (Rest.temp != "" && Rest.words != "" ? ", " : "") + Rest.words;
            tap => { Rest.tap(self.dw > 0px && self.at < self.tx - 8px ? 1 : self.tw > 0px && self.at < self.wx - 8px ? 2 : 0); }
            fit => { root.side-fit(); }
            told(x, y, w, h, t, b, o) => { root.side-moved(5, x, y, w, h, t, b, o); }
            rd := Text {
                x: 12px;
                width: self.preferred-width;
                height: parent.height;
                text: Rest.date;
                color: Theme.txt;
                font-size: 12.5px;
                vertical-alignment: center;
            }
            Rectangle { x: Math.round((rbub.tx - 9px) / 1phx) * 1phx; y: (parent.height - 12px) / 2; width: 1phx; height: 12px; background: Theme.panel-line; visible: rbub.dw > 0px && rbub.tw + rbub.ww > 0px; }
            Image { x: rbub.tx; y: (parent.height - 16px) / 2; width: 16px; height: 16px; source: Rest.icon; visible: rbub.tw > 0px; }
            rt := Text {
                x: rbub.tx + 21px;
                width: self.preferred-width;
                height: parent.height;
                text: Rest.temp;
                color: Theme.txt;
                font-size: 12.5px;
                vertical-alignment: center;
            }
            Rectangle { x: Math.round((rbub.wx - 9px) / 1phx) * 1phx; y: (parent.height - 12px) / 2; width: 1phx; height: 12px; background: Theme.panel-line; visible: rbub.tw > 0px && rbub.ww > 0px; }
            rw := Text {
                x: rbub.wx;
                width: rbub.ww;
                height: parent.height;
                text: Rest.words;
                color: Theme.txt;
                font-size: 12.5px;
                vertical-alignment: center;
                overflow: elide;
            }
        }

        // ---------- the tooltip balloon (Tip) ----------
        // Only over the open panel: hovering the closed pill opens the panel instead. Kept inside
        // the panel (6 px in from its edges) because the window region ends just outside it.
        // Below the control, or above it when asked or there is no room underneath; centred on it and
        // pushed back in at the sides.
        Timer {
            interval: 500ms;
            running: Tip.armed;
            triggered => {
                Tip.armed = false;
                Tip.shown = true;
            }
        }
        // The "reshow" window after a tip went away (see Tip.warm).
        Timer {
            interval: 400ms;
            running: Tip.warm && !Tip.shown;
            triggered => { Tip.warm = false; }
        }
        // A control that disappears while it owns the tip never reports leaving: whatever
        // changes the panel's content also forgets the tip.
        changed open => { root.forget-tip(); }
        changed mounted => { root.forget-tip(); }
        changed page => { root.forget-tip(); }
        property <bool> editing: Edit.on;
        changed editing => { root.forget-tip(); }
        function forget-tip() {
            Tip.armed = false;
            Tip.shown = false;
            Tip.warm = false;
            Tip.seq += 1;
        }
        if root.open && root.mounted && Tip.shown && Tip.text != "": Rectangle {
            property <length> pad: 6px;
            property <length> gap: 6px;
            // one line up to 260 px, wrapped beyond that
            property <length> tw: Math.min(tl.preferred-width, 260px);
            width: self.tw + 16px;
            height: tl.preferred-height + 10px;
            property <length> below: Tip.ay + Tip.ah + self.gap;
            property <length> left: shell.x + self.pad;
            property <length> right: shell.x + shell.width - self.pad - self.width;
            x: Math.max(self.left, Math.min(self.right, Tip.ax + Tip.aw / 2 - self.width / 2));
            property <length> over: Tip.ay - self.gap - self.height;
            y: (!Tip.above || self.over < shell.y + self.pad) && self.below + self.height <= shell.y + shell.height - self.pad
                ? self.below
                : Math.max(shell.y + self.pad, Tip.ay - self.gap - self.height);
            // Fades in like the native balloon (instant with reduced motion); gone at once.
            property <bool> ready;
            init => { self.ready = true; }
            opacity: self.ready ? 1 : 0;
            animate opacity { duration: Theme.d-in; easing: ease-out; }
            border-radius: Theme.r-tip;
            border-width: Theme.hair;
            border-color: Theme.panel-line;
            background: Theme.dark ? #26262a : #ffffff;
            drop-shadow-offset-y: 2px;
            drop-shadow-blur: 8px;
            drop-shadow-color: Theme.shade(Theme.dark ? #00000080 : #00000033);
            tl := Text {
                x: 8px;
                y: 5px;
                width: parent.tw;
                text: Tip.text;
                color: Theme.txt;
                font-size: 12px;
                wrap: word-wrap;
            }
        }

        // #toast: under the island, never takes the cursor. The window grows for it (TOAST_ROOM).
        Rectangle {
            property <length> w: tt.preferred-width + 28px;
            width: self.w;
            height: 32px;
            x: Math.max(0px, Math.min(root.width - self.w, shell.x + shell.width / 2 - self.w / 2));
            y: Math.min(shell.y + shell.height + 12px, root.height - 32px - 10px) + (root.toast-show ? 0px : -8px);
            animate y { duration: Theme.d-follow; easing: Ease.follow; }
            opacity: root.toast-show ? 1 : 0;
            animate opacity { duration: Theme.d-touch; easing: Ease.touch; }
            visible: self.opacity > 0;
            border-radius: 16px * Theme.round;
            background: Theme.panel-1;
            border-width: Theme.hair;
            border-color: Theme.panel-line;
            drop-shadow-offset-y: 4px;
            drop-shadow-blur: 12px;
            drop-shadow-color: Theme.shade(#00000059);
            tt := Text {
                text: root.toast-text;
                color: Theme.txt;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
    }
}

// Logical geometry, mirrors the .slint markup above. The window fits the default home panel
// (core::grid::geo: 612 x 180 with the weather card, three rows and pinned media) and its shadow.
// The window is as wide as the widest panel (PAGE_MAX_W) and its shadow from the start: when it
// grew from 640 to 668 for a page and back, `SetWindowPos` moved it 14px before Slint had drawn
// the new frame, so the whole island jumped sideways for a frame on every such page change (and
// back, once the panel had shrunk). Height changes keep the top edge, so they cannot jump.
// Costs 28 logical px of software buffer (~25 KB at 210 px high, 100 %).
const WIN_W: f64 = PAGE_MAX_W + 2.0 * OPEN_SIDE;
const WIN_H: f64 = 210.0;
const EDGE_GAP: f64 = 12.0;
// Idle hover zone is the window region itself, so every pixel of it swallows clicks (Electron
// polled the cursor instead, which we don't). Kept to a thin band on the top edge: the screen edge
// stops the cursor, so it is still easy to hit, while maximized windows' tabs/title bars below it
// stay clickable. When the island shows something (the info pill, later media, timer, ...) the
// zone is exactly that pill: what is visible is what takes the cursor, everything else passes.
const CLOSED_ZONE_W: f64 = closed::IDLE.0 as f64 + 28.0;
const CLOSED_ZONE_H: f64 = 10.0;
// "Open on hover" off: the idle strip grows to IDLE_NEAR under the cursor; the zone covers it and
// its shadow.
const NEAR_ZONE_W: f64 = closed::IDLE_NEAR.0 as f64 + 30.0;
const NEAR_ZONE_H: f64 = closed::IDLE_NEAR.1 as f64 + 20.0;
// Shadow room around the open panel.
const OPEN_SIDE: f64 = 14.0;
const OPEN_BELOW: f64 = 18.0;
// Extra window height while a message shows under the open panel (12 gap, 32 message, 10 shadow);
// without it the message covered the panel's last row.
const TOAST_ROOM: f64 = 36.0;
// Electron debounces hover: 90 ms before opening, 320 ms before closing.
const OPEN_DELAY: Duration = Duration::from_millis(90);
const CLOSE_DELAY: Duration = Duration::from_millis(320);
// Slack after the shell's size animation (Theme.d-open / d-close) for its last frame, before the
// region shrinks.
const SETTLE_SLACK: Duration = Duration::from_millis(30);
// Track change: Media.xf's blend is 500 ms (Media.xdur); the text, progress and lyrics are
// invisible at its midpoint, where the new track's content goes in.
const XF_MID: Duration = Duration::from_millis(250);
// How long a new track keeps the last cover while its own is on the way (players often set the
// thumbnail a few hundred ms after the title); then the placeholder fades in.
const COVER_WAIT: Duration = Duration::from_millis(1500);
// The cover crossfade is 500 ms (Media.xdur); the slot that faded out is emptied just after it.
const ART_RETIRE: Duration = Duration::from_millis(550);
// The media page's glow fades out in up to 500 ms after leaving the page; dropped just after.
const GLOW_FADE: Duration = Duration::from_millis(550);
// Region kept under the closed island while a toast shows there: 12px gap, the 32px toast and its
// shadow; wide enough for a long label ("Çay demlensin: süre doldu, yeniden başladı").
const TOAST_ZONE_W: f64 = 380.0;
const TOAST_ZONE_H: f64 = 12.0 + 32.0 + 16.0;
// The clock wakes this long after the minute turns, so that a timer firing a hair early (timer
// resolution is ~15.6 ms) still reads the new minute.
const CLOCK_SLACK_MS: u64 = 40;

const FALLBACK_ACCENT: u32 = 0xf08a24;
// Right after play/pause the session can still report the old state for a moment: what the user
// asked for wins for this long (app.js M.lock).
const PLAY_LOCK: Duration = Duration::from_millis(2500);
// The volume indicator is up for OSD_MS; the refresh that takes it down runs a little later
// (app.js: until = now + 1600, refreshClosed after 1650).
const OSD_HIDE: Duration = Duration::from_millis(closed::OSD_MS + 50);
/// app.js `V.hold`: our own volume change takes this long to stop counting as news.
const VOL_HOLD: Duration = Duration::from_millis(1200);
/// app.js vMedia: slider drags reach the device at most every 50 ms.
const VOL_THROTTLE: Duration = Duration::from_millis(50);

/// What `run` needs from the app: the loaded settings and the worker channels.
pub struct Init {
    pub settings: Settings,
    /// To the saver thread.
    pub commands: Sender<Command>,
    /// From the workers.
    pub events: EventReceiver,
    /// To the media worker (play, pause, skip); `None` when it could not start.
    pub media: Option<adacik_win::MediaControl>,
    /// Notification history and last visit to the page, from the state file.
    pub notifs: Vec<Notif>,
    pub notif_seen: i64,
    /// Keys of the icons the state file holds (`appIcons` by AppUserModelId, `notifIcons` by app
    /// name). Only the keys: the icons are read from disk when a page needs them.
    pub app_icon_keys: Vec<String>,
    pub notif_icon_keys: Vec<String>,
    /// To the notification worker (icons, open app); `None` when it could not start.
    pub notif: Option<adacik_win::NotifControl>,
    /// Calculator history and picked colours from the state file.
    pub tools: ToolsInit,
    /// Starts weather / exchange-rate requests (each on a short-lived thread).
    pub net: adacik_net::Net,
    /// `weather` and `fxCache` from the state file.
    pub weather: adacik_core::weather::Cache,
    pub fx_cache: Option<adacik_core::rates::FxCache>,
    /// `calCache`, `calsync` and `events` from the state file.
    pub cal_cache: adacik_core::calendar::CalCache,
    pub calsync: adacik_core::calendar::CalSync,
    pub local_events: adacik_core::calendar::LocalEvents,
    /// `notes`, `clips` and `launch` from the state file (`launch` is `None` while it is `null`).
    pub notes: Vec<adacik_core::notes::Note>,
    pub clips: Vec<adacik_core::clips::Clip>,
    pub launch: Option<Vec<adacik_core::launch::Item>>,
    /// How often programs were opened from the Start page, by id.
    pub start_used: std::collections::HashMap<String, adacik_core::start::Used>,
    pub reminders: Vec<adacik_core::remind::Item>,
    /// The Spotify connection for the song search; `None` until the user makes one.
    pub spotify: Option<adacik_core::spotify::Link>,
    /// To the clipboard thread (copying a picture back, thumbnails); `None` when it could not
    /// start. `clip_dir` holds the pictures; `None` when nothing is saved.
    pub clip_ctl: Option<adacik_win::ClipControl>,
    pub clip_dir: Option<std::path::PathBuf>,
    /// For workers the UI starts itself (quick launch icons).
    pub events_tx: adacik_core::event::EventSender,
    /// `shelf` from the state file.
    pub shelf: Vec<adacik_core::shelf::Item>,
    /// The phone link (server idle until a phone is paired); `None` when it could not be made.
    pub phone: Option<adacik_phone::Phone>,
    /// Automatic updates (off in a development build).
    pub updater: adacik_net::update::Updater,
}

/// Compact layout: no page is wider or taller than this (panel size). Pages whose content does
/// not fit scroll inside (notifications, settings, calendar sources, clipboard, quick launch) or
/// were tightened (calculator, QR); their main actions stay in view.
pub(crate) const PAGE_MAX_W: f64 = 640.0;
pub(crate) const PAGE_MAX_H: f64 = 360.0;
/// A sub page's header (bar, gaps and the panel padding above and below the page): the panel's
/// base height minus this is the page's own height (light theme).
pub(crate) const PAGE_TOP: f64 = 54.0;

/// Panel sizes of the pages that have their own (app.js SIZES, tightened for the compact layout:
/// Electron's 66 px header is 54 here, widths are capped at PAGE_MAX_W); the rest use the home
/// grid's.
fn page_size(view: &str) -> Option<(f64, f64)> {
    Some(match view {
        // Electron 700 x 66 + 380: the list scrolls
        "notifs" => (PAGE_MAX_W, PAGE_MAX_H),
        // 660 x 404: the display and the keys are a little shorter
        "calc" => (600.0, PAGE_MAX_H),
        "text" | "clipboard" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        "pick" => (PAGE_MAX_W, PAGE_TOP + 184.0),
        // vTimer sets SIZES.timer = [680, 66 + 300] for both of its modes
        "timer" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        // 740 x 66 + 396: the options scroll between the field and the buttons
        "qr" => (PAGE_MAX_W, PAGE_MAX_H),
        "weather" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        "fx" => (PAGE_MAX_W, PAGE_TOP + 258.0),
        "translate" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        "calendar" => (PAGE_MAX_W, PAGE_TOP + 286.0),
        // vSettings measured its content (646); here the two columns scroll above the buttons
        "settings" => (PAGE_MAX_W, prefs::PAGE_H),
        "notes" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        // .drop's 190 px minimum, a little tighter; more files scroll
        "shelf" => (PAGE_MAX_W, PAGE_TOP + 300.0),
        // vOcr 620 x 66 + 236: the text area is a little shorter
        "ocr" => (600.0, PAGE_TOP + 214.0),
        // vMon .mon (384 px of cards): 306 here, two rows of cards and nine 26 px app rows
        "monitor" => (PAGE_MAX_W, PAGE_MAX_H),
        // Electron 820 x 66 + 430: the list scrolls, the side column is tighter
        "phone" => (PAGE_MAX_W, PAGE_MAX_H),
        // Electron 760 x 536: the list scrolls
        "start" => (PAGE_MAX_W, PAGE_MAX_H),
        "remind" => (PAGE_MAX_W, PAGE_TOP + 290.0),
        // name, note, time and buttons under each other
        "remcard" => (400.0, PAGE_TOP + 170.0),
        _ => return None,
    })
}
/// Window height for a panel of logical base height `h`: `top` above (6 for a notch), the panel
/// (+6), 18 of shadow below. The home grid (180) gives the 210 of WIN_H.
fn win_h_for(top: f64, base_h: f64) -> f64 {
    top + base_h + 6.0 + OPEN_BELOW
}
/// Decoded icons kept while the notifications page is open: 64 px RGBA is 16 KB each, so this
/// caps the page's icons at ~0.75 MB. A history has far fewer distinct apps in practice (one icon
/// per app, shared by its chip and its cards); everything but the island's current icon is
/// dropped when the panel closes.
const ICON_CACHE_MAX: usize = 48;
/// The page's "N dk" labels are refreshed this often while it is open (app.js every 30 s).
const AGO_REFRESH: Duration = Duration::from_secs(30);

/// A notification waiting for, or on, the island.
#[derive(Clone)]
struct Shown {
    n: Notif,
    /// The toast's own logo, used until (or unless) the app's real icon is known.
    logo: Option<IconImg>,
}

/// The current cover (the worker's square, kept for the glow and for new copies) and what has
/// been made from it (crate::art).
#[derive(Default)]
struct ArtState {
    src: Option<Cover>,
    /// The cover's copies are in the `b` slots (else `a`).
    b: bool,
    /// Scale factor the copies were made for.
    scale: f32,
    /// Pixel side of the media page copy in the current slot; None while there is none.
    page_side: Option<u32>,
    /// The media tile as it reported itself (logical width, height, big design); None while the
    /// panel content is not mounted. Its copy is made only then and dropped on unmount.
    tile: Option<(f32, f32, bool)>,
    /// Physical size and design of the tile copy in the current slot.
    tile_made: Option<(u32, u32, bool)>,
}

/// A decoded icon, at each size the markup draws it, and its main colour.
#[derive(Clone)]
struct IconImg {
    /// notification card (AppIcon 32px)
    img: slint::Image,
    /// on the island (26px)
    band: slint::Image,
    /// filter chip (16px)
    chip: slint::Image,
    color: Option<u32>,
}

impl IconImg {
    /// `scale` is the window's scale factor: each copy is shrunk to its exact physical size
    /// (`notif::shrink`), because the renderer's own downscale skips pixels and looks jagged.
    fn from_icon(i: &Icon, scale: f32) -> IconImg {
        let at = |px: f32| {
            let to = (px * scale).round().max(1.0) as u32;
            let rgba = notif::shrink(&i.rgba, i.size, to);
            if rgba.is_empty() {
                return slint::Image::default();
            }
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, to, to))
        };
        IconImg { img: at(32.0), band: at(26.0), chip: at(16.0), color: notif::icon_color(&i.rgba, i.size) }
    }
}

/// The button a notification brings along.
enum Quick {
    /// The code of a sign-in message, to copy.
    Code(String),
    /// The address of the call its event is about.
    Call(String),
}

impl Quick {
    fn label(self) -> String {
        match self {
            Quick::Code(code) => code,
            Quick::Call(_) => say!("Katıl", "Join").into(),
        }
    }
}

#[derive(Default)]
struct NotifState {
    list: Vec<Notif>,
    seen: i64,
    app_keys: HashSet<String>,
    notif_keys: HashSet<String>,
    /// Decoded icons by `icon_key`.
    icons: HashMap<String, IconImg>,
    /// Stored icons already asked for from the file, and app icons asked from Windows, this
    /// session (app.js ntAsked): each is asked once.
    asked: HashSet<String>,
    queue: VecDeque<Shown>,
    cur: Option<Shown>,
    /// The cursor is on the notification: it stays.
    hold: bool,
    dedupe: notif::Dedupe,
    wa_content_at: i64,
    salt: u64,
    // page
    filter: String,
    exp: HashSet<String>,
    focus: Option<String>,
    /// Ids of the rows in the page model (empty string for day headers).
    row_ids: Vec<String>,
    sure: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// CSS `text-transform: uppercase` for Turkish text (i -> İ).
/// Window region in physical pixels: left, top, right, bottom.
type Rect = (i32, i32, i32, i32);

struct Ctx {
    ui: slint::Weak<Island>,
    hwnd: Cell<adacik_win::Hwnd>,
    open: Cell<bool>,
    /// "Open on hover" off and the cursor is on the closed island: it grows to invite a click.
    near: Cell<bool>,
    // One-shot timers cannot be cancelled once handed to Slint; bumping a generation makes a
    // pending callback a no-op instead. No Timer object outlives its single shot.
    hover_gen: Cell<u32>,
    region_gen: Cell<u32>,
    unmount_gen: Cell<u32>,
    settings: RefCell<Settings>,
    commands: Sender<Command>,
    // Logical panel width of the current home layout (for the open hit region).
    panel_w: Cell<f64>,
    /// Region currently set on the window (empty until the HWND exists).
    region: Cell<Region>,
    /// What the workers reported that decides the closed look.
    closed: RefCell<closed::Closed>,
    /// Display on and session unlocked.
    screen_active: Cell<bool>,
    /// The foreground window is full screen (as reported), and whether the island hides for it.
    fullscreen: Cell<bool>,
    fs_hidden: Cell<bool>,
    /// First Windows DND report applies at once (it is the state at start, not a blip).
    dnd_seen: Cell<bool>,
    // Reusable one-shot timers: re-arming replaces the pending shot, stopping cancels it.
    clock_timer: slint::Timer,
    dnd_timer: slint::Timer,
    osd_timer: slint::Timer,
    // Repeating 33 ms timer behind the Ticker global; runs only while `wants-tick` is true.
    tick_timer: slint::Timer,
    /// Bass capture for the mini pill's pulse (runs only while the pill wants it) and the value
    /// on screen.
    bass: RefCell<adacik_win::BassWatch>,
    bass_shown: Cell<f32>,
    media_ctl: Option<adacik_win::MediaControl>,
    media: RefCell<Option<MediaInfo>>,
    /// Until when, and to which state, a play/pause the user just pressed overrides reports.
    play_lock: Cell<Option<(Instant, bool)>>,
    /// Last volume report; the first one only sets the baseline.
    volume: Cell<Option<(f32, bool)>>,
    /// Until when volume reports are our own slider catching up, and when it last sent one.
    vol_hold: Cell<Option<Instant>>,
    /// The wheel over the closed island: what is left of a notch, and the volume asked for.
    wheel_at: Cell<(f32, i32)>,
    vol_sent: Cell<Option<Instant>>,
    notif_ctl: Option<adacik_win::NotifControl>,
    nt: RefCell<NotifState>,
    /// The island notification's timers: on screen (5.5 s), after a hold (1.2 s), the pause
    /// before the next one (0.45 s). One at a time, so one timer.
    notif_timer: slint::Timer,
    /// WhatsApp's empty placeholder waiting for the real message.
    wa_timer: slint::Timer,
    /// "N dk" labels on the page; runs only while the page is open.
    ago_timer: slint::Timer,
    /// Home grid size (panel width, base height), worked out on open.
    grid_dims: Cell<(f64, f64)>,
    /// Logical window size now, and a generation for the delayed shrink.
    win_h: Cell<f64>,
    win_w: Cell<f64>,
    /// Extra width on the side of the bubbles.
    win_side: Cell<f64>,
    win_gen: Cell<u32>,
    /// Windows' scale where the island is; `scale` adds the island's own size to it.
    sys_scale: Cell<f64>,
    /// Calculator, colours, timer, QR (crate::tools).
    tl: RefCell<tools::Tools>,
    /// The timer's one wake-up: the next second boundary while its time is on screen, the end
    /// otherwise; nothing while it is not running.
    tm_timer: slint::Timer,
    /// "Bitti" stays 6 s (timerFinish).
    tm_done_timer: slint::Timer,
    /// The 2 s shake after the countdown ran out.
    shake_timer: slint::Timer,
    toast_timer: slint::Timer,
    toast_up: Cell<bool>,
    /// QR re-render 90 ms after the last keystroke.
    qr_timer: slint::Timer,
    /// The cursor is over the island's hover zone proper (its target region), not merely over
    /// the window, whose region may still be the larger one waiting to shrink.
    hovering: Cell<bool>,
    /// A text field has the keyboard focus: leaving does not close the panel (app.js typing()).
    typing: Cell<bool>,
    /// The colour picker is up (app.js ui.picking): the island is out of sight and stays open.
    picking: Cell<bool>,
    /// The settings page's colour dialog is up: the panel stays open behind it.
    choosing: Cell<bool>,
    /// app.js `ui.keepUntil`: after the island moved away from the cursor (or a dialog took it),
    /// leaving does not close the panel before this moment.
    keep_until: Cell<Option<Instant>>,
    /// Pinned open (app.js `ui.pinned`, crate::keys): leaving, a full-screen app or a finished
    /// pick does not close the panel. Not saved, as in Electron.
    pinned: Cell<bool>,
    /// A capture unpinned the panel for its duration and pins it back when it is over.
    pin_back: Cell<bool>,
    /// Global shortcuts currently registered (`Hotkey::bit` mask).
    hotkeys: Cell<u16>,
    /// The wanted ones another program owns.
    hotkeys_taken: Cell<u16>,
    net: adacik_net::Net,
    /// Weather card + page (crate::weather).
    wx: RefCell<weather::WxState>,
    /// app.js `every(upd, 10 * 60e3)`: only while the home grid with its weather card is open.
    wx_timer: slint::Timer,
    /// City search, 300 ms after the last keystroke.
    wx_search_timer: slint::Timer,
    /// Currency page (crate::fx).
    fx: RefCell<fx::FxState>,
    /// Translation page (crate::translate).
    tr: RefCell<translate::TrState>,
    /// Media position and lyrics (crate::lyrics).
    lyr: RefCell<lyrics::LyrState>,
    /// Calendar, its sync and reminders (crate::cal).
    cal: RefCell<cal::CalState>,
    /// Panel size the media page's glow was made for; None while there is none.
    glow_size: Cell<Option<(u32, u32)>>,
    /// The current cover and the copies made from it (crate::art).
    art: RefCell<ArtState>,
    /// Empties the faded-out cover slot once the crossfade is over.
    art_timer: slint::Timer,
    /// A new track keeps the last cover until its own arrives (then they crossfade); this gives
    /// up on it after COVER_WAIT and fades to the placeholder. Armed only after a track change.
    cover_wait: slint::Timer,
    /// A new track (and its timeline) held back while the old one is still shown: it goes in at
    /// the midpoint of the track-change blend (Media.xf), which starts once its cover is there
    /// or COVER_WAIT has passed, so cover, background and text move as one.
    pending: RefCell<Option<MediaInfo>>,
    pending_tl: Cell<Option<(f64, f64)>>,
    /// Puts the pending track in at the blend's midpoint (XF_MID).
    mid_timer: slint::Timer,
    /// Drops the media page's glow once it has faded out after leaving the page.
    glow_timer: slint::Timer,
    /// Notes (crate::notes) and the delete button's 3 s "press again".
    notes: RefCell<notes::NotesState>,
    note_arm_timer: slint::Timer,
    /// Clipboard history (crate::clips) and its page's panel height.
    clips: RefCell<clips::ClipsState>,
    /// Quick launch (crate::launch).
    ql: RefCell<launch::LaunchState>,
    start: RefCell<start::StartState>,
    rem: RefCell<remind::RemState>,
    smart: RefCell<smart::SmartState>,
    players: RefCell<players::PlayersState>,
    song: RefCell<song::SongState>,
    cmd: RefCell<command::CmdState>,
    /// The window really has the keyboard (crate::keys).
    bar_focused: Cell<bool>,
    claude: RefCell<claude::ClaudeState>,
    side: side::Side,
    mixer: RefCell<mixer::MixerState>,
    /// Tile edit mode (crate::edit) and the board's tile model while it is on.
    edit_on: Cell<bool>,
    edit_model: RefCell<Option<Rc<VecModel<TileData>>>>,
    /// Screenshot island, banners, text capture (crate::shot): the island's screenshot and its
    /// banner each have one timer, armed only while shown.
    sh: RefCell<shot::ShotState>,
    shot_timer: slint::Timer,
    act_timer: slint::Timer,
    /// When the user was last told that changes are not being saved.
    unsaved_at: Cell<Option<Instant>>,
    /// File shelf (crate::shelf).
    shelf: RefCell<shelf::ShelfState>,
    /// System monitor (crate::sysmon): its sampling timers run only while the page or the
    /// tile is on screen; `mon_tile` is "the home grid has the monitor tile".
    mon: RefCell<sysmon::MonState>,
    mon_timer: slint::Timer,
    top_timer: slint::Timer,
    mon_tile: Cell<bool>,
    /// Camera / microphone, transfers, headset, brightness (crate::activity).
    live: RefCell<activity::LiveState>,
    /// Phone link page (crate::phone) and its "N dk önce" refresh, armed only while the page shows
    /// a phone that is away.
    ph: RefCell<phone::PhoneState>,
    ph_timer: slint::Timer,
    /// A shelf file shared by QR code (crate::shelf), its 10-minute timer and the sender its
    /// server reports downloads through.
    share: RefCell<Option<adacik_phone::Share>>,
    share_timer: slint::Timer,
    share_tx: adacik_core::event::EventSender,
    /// Automatic updates (updater.js): the last state, the check schedule.
    upd: RefCell<update::UpdUi>,
    upd_timer: slint::Timer,
}

thread_local! {
    // The worker event queue; read only on the UI thread, when a wake-up arrives.
    static EVENTS: RefCell<Option<EventReceiver>> = const { RefCell::new(None) };
    static CTX: RefCell<std::rc::Weak<Ctx>> = const { RefCell::new(std::rc::Weak::new()) };
}

const NO_RECT: Rect = (0, 0, 0, 0);
/// The parts of the window region, numbered like the panes of glass (`side`).
type Region = [Rect; adacik_win::PANES];
const NO_REGION: Region = [NO_RECT; adacik_win::PANES];

fn union(a: Rect, b: Rect) -> Rect {
    if b.2 <= b.0 || b.3 <= b.1 {
        return a;
    }
    if a.2 <= a.0 || a.3 <= a.1 {
        return b;
    }
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

impl Ctx {
    fn bump(c: &Cell<u32>) -> u32 {
        let g = c.get().wrapping_add(1);
        c.set(g);
        g
    }

    fn edge(&self) -> adacik_win::Edge {
        match self.settings.borrow().position.as_str() {
            "left" => adacik_win::Edge::Left,
            "right" => adacik_win::Edge::Right,
            _ => adacik_win::Edge::Center,
        }
    }

    /// Horizontal centre (logical, window coordinates) of a shell `w` wide.
    fn shell_center(&self, w: f64) -> f64 {
        let win_w = self.win_w.get();
        match self.edge() {
            adacik_win::Edge::Left => EDGE_GAP + w / 2.0,
            adacik_win::Edge::Right => win_w + self.win_side.get() - EDGE_GAP - w / 2.0,
            adacik_win::Edge::Center => win_w / 2.0,
        }
    }

    /// Width of the shell once it stands still.
    fn shell_width(&self, ui: &Island) -> f64 {
        if self.open.get() { ui.get_panel_w() as f64 } else { ui.get_closed_w() as f64 }
    }

    fn settle_time(ui: &Island) -> Duration {
        let theme = ui.global::<Theme>();
        let ms = theme.get_d_open().max(theme.get_d_close()).max(0) as u64;
        Duration::from_millis(ms) + SETTLE_SLACK
    }

    /// The region the island should end up with in its current state (physical pixels).
    fn target_region(&self, ui: &Island) -> Rect {
        let mut top = 0.0;
        let (cx, w, h) = if self.open.get() {
            let pw = self.panel_w.get();
            let panel_h = ui.get_base_h() as f64 + 6.0;
            let toast = if self.toast_up.get() { TOAST_ROOM } else { 0.0 };
            (self.shell_center(pw), pw + 2.0 * OPEN_SIDE, ui.get_open_top() as f64 + panel_h + OPEN_BELOW + toast)
        } else {
            let s = self.settings.borrow();
            let c = self.closed.borrow();
            let near = self.near.get();
            if closed::mode(&c, &s) == closed::Mode::Idle {
                if near {
                    let lower = (closed::top_offset(&s) - closed::OPEN_TOP).max(0.0) as f64;
                    (self.shell_center(closed::IDLE_NEAR.0 as f64), NEAR_ZONE_W, NEAR_ZONE_H + lower)
                } else {
                    (self.shell_center(closed::IDLE.0 as f64), CLOSED_ZONE_W, CLOSED_ZONE_H)
                }
            } else {
                // The pill itself, with up to 6px of the gap above it, so the cursor parked on the
                // edge still finds a capsule there. One further down leaves what is above it alone.
                let (w, h) = closed::size(&c, &s, near);
                let gap = closed::top_offset(&s);
                top = (gap - closed::OPEN_TOP).max(0.0) as f64;
                let (w, h) = (w as f64, (h + gap) as f64);
                (self.shell_center(w), w, h)
            }
        };
        // A toast under the closed island (timer done, colour copied) needs room below it.
        let (w, h) = if !self.open.get() && self.toast_up.get() {
            (w.max(TOAST_ZONE_W), h + TOAST_ZONE_H)
        } else {
            (w, h)
        };
        let s = ui.window().scale_factor() as f64;
        let left = ((cx - w / 2.0).max(0.0) * s).round() as i32;
        let right = ((cx + w / 2.0).min(self.win_w.get() + self.win_side.get()) * s).round() as i32;
        let bottom = (h.min(self.win_h.get()) * s).round() as i32;
        (left, (top * s).round() as i32, right, bottom)
    }

    fn target_parts(&self, ui: &Island) -> Region {
        let [a, b, c, d, e] = self.side_rects(ui);
        [self.target_region(ui), a, b, c, d, e]
    }

    /// Moves the window region towards the target: growing happens at once (the growing shell
    /// must be able to receive the cursor), shrinking once the shell has finished animating
    /// (otherwise its last frames would be clipped). The target is worked out again when the
    /// shrink is due, so a change in between is simply folded in.
    fn update_region(&self) {
        let (hwnd, Some(ui)) = (self.hwnd.get(), self.ui.upgrade()) else { return };
        if hwnd == 0 || self.picking.get() {
            return;
        }
        let target = self.target_parts(&ui);
        let mut now = self.region.get();
        for (n, t) in now.iter_mut().zip(target) {
            *n = union(*n, t);
        }
        if now != self.region.get() {
            self.region.set(now);
            adacik_win::set_window_region(hwnd, &now);
        }
        let g = Ctx::bump(&self.region_gen);
        if now == target {
            return;
        }
        slint::Timer::single_shot(Ctx::settle_time(&ui), move || {
            with_ctx(|ctx| {
                if ctx.region_gen.get() != g {
                    return;
                }
                let Some(ui) = ctx.ui.upgrade() else { return };
                if ctx.picking.get() {
                    return;
                }
                let target = ctx.target_parts(&ui);
                if target != ctx.region.get() {
                    ctx.region.set(target);
                    adacik_win::set_window_region(ctx.hwnd.get(), &target);
                }
            });
        });
    }

    /// Recomputes the closed look (core::closed) and hands it to the UI; also the region and
    /// whether the clock has to tick.
    fn refresh_closed(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.sync_smooth_dnd();
        let mode = {
            let s = self.settings.borrow();
            let c = self.closed.borrow();
            let near = self.near.get();
            let m = closed::mode(&c, &s);
            let (w, h) = closed::size(&c, &s, near);
            ui.set_closed_w(w);
            ui.set_closed_h(h);
            ui.set_closed_r(closed::radius(m, &s));
            ui.set_closed_top(closed::top_offset(&s));
            ui.set_open_top(closed::open_top(&s));
            ui.set_capsule(closed::is_capsule(&s));
            ui.set_tucked(closed::tucked(m, &s, near));
            ui.set_hidden_line(s.hidden_line);
            ui.set_closed_mode(match m {
                closed::Mode::Info => 1,
                closed::Mode::Mini => 2,
                closed::Mode::Notif => 3,
                closed::Mode::Shot => 5,
                closed::Mode::Act => 6,
                closed::Mode::Osd => 7,
                closed::Mode::Remind => 8,
                closed::Mode::Offer => 9,
                closed::Mode::Idle => 0,
            });
            let dnd = closed::dnd_on(&c, &s);
            ui.set_dnd_on(dnd);
            // The home grid's DND tile follows every change (settings, Windows), page shown or not.
            let n = ui.global::<Notifs>();
            n.set_dnd(dnd);
            n.set_dnd_by(closed::dnd_by(&c, &s).into());
            m
        };
        // The bubbles stand beside the pill, whatever its width.
        self.rest_sync();
        if ui.global::<Claude>().get_on() || ui.get_tbub_on() || ui.get_rbub_on() {
            self.fit_window(&ui);
        }
        self.update_region();
        self.update_clock(mode);
        // The countdown's bubble and its wake-ups depend on the settings and the screen.
        self.tm_bubble();
        self.tm_schedule();
        // Do Not Disturb may have just ended (it follows the settings and Windows).
        self.dnd_watch();
    }

    /// The clock ticks only while someone can see it: closed island in info mode (it keeps going
    /// while the panel is open, which is short), screen on and unlocked, island not hidden for a
    /// full-screen app. Otherwise no timer is armed at all.
    fn update_clock(&self, mode: closed::Mode) {
        let want = mode == closed::Mode::Info && self.screen_active.get() && !self.fs_hidden.get();
        if !want {
            self.clock_timer.stop();
        } else if !self.clock_timer.running() {
            self.tick_clock();
        }
    }

    /// Paints the clock and arms one single-shot timer for just after the next minute boundary.
    /// Electron repainted every 5 s; one wake-up a minute is all an HH:MM clock needs, and aligning
    /// it to the boundary keeps it from lagging up to a minute behind. With seconds (off unless
    /// asked for) it is one a second.
    fn tick_clock(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let t = adacik_win::local_time();
        let seconds = {
            let s = self.settings.borrow();
            ui.set_clock(closed::clock_text(&s, t.hour, t.minute, t.second).into());
            ui.set_clock_date(closed::date_text(&s.clock_date, t.day, t.month, t.weekday).into());
            s.clock_seconds
        };
        self.rest_date();
        let (turn, into) =
            if seconds { (1000, t.millis as u64) } else { (60_000, t.second as u64 * 1000 + t.millis as u64) };
        let wait = u64::saturating_sub(turn, into) + CLOCK_SLACK_MS;
        self.clock_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(wait), || {
            with_ctx(|ctx| ctx.tick_clock());
        });
    }

    /// The drawn clock got another width.
    pub(crate) fn clock_fit(&self, w: f32) {
        self.closed.borrow_mut().clock_w = w;
        self.refresh_closed();
    }

    /// The clock at once, when something else than the time changed how it reads.
    pub(crate) fn retick(&self) {
        if self.clock_timer.running() {
            self.tick_clock();
        }
    }

    fn on_power(&self, p: Power) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_bat_present(p.present);
        ui.set_bat_pct(p.percent.into());
        ui.set_bat_charging(p.charging);
        ui.set_bat_low(p.low());
        let changed = {
            let mut c = self.closed.borrow_mut();
            std::mem::replace(&mut c.battery_present, p.present) != p.present
        };
        if changed {
            self.refresh_closed();
        }
    }

    /// Windows' DND with Electron's filter: a fresh "on" counts only once it has lasted 3 s.
    fn on_windows_dnd(&self, v: i32) {
        self.dnd_timer.stop();
        let cur = self.closed.borrow().windows_dnd;
        if self.dnd_seen.replace(true) && closed::windows_dnd_waits(v, cur) {
            self.dnd_timer.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(closed::WINDOWS_DND_SETTLE_MS),
                move || with_ctx(|ctx| ctx.apply_windows_dnd(v)),
            );
        } else {
            self.apply_windows_dnd(v);
        }
    }

    fn apply_windows_dnd(&self, v: i32) {
        if std::mem::replace(&mut self.closed.borrow_mut().windows_dnd, v) != v {
            self.refresh_closed();
            self.paint_notifs_if_shown();
        }
    }

    /// Hide the island while a game or video runs full screen (main.js onFullscreen).
    fn on_fullscreen(self: &Rc<Self>, full: bool) {
        self.fullscreen.set(full);
        self.apply_fullscreen();
    }

    fn apply_fullscreen(self: &Rc<Self>) {
        let want = self.fullscreen.get() && self.settings.borrow().hide_fullscreen;
        if want == self.fs_hidden.get() {
            return;
        }
        self.fs_hidden.set(want);
        self.claude_sync();
        // A pinned panel stays open behind the hidden window (app.js: `!ui.pinned`) and is there
        // again when the full-screen app goes.
        if want && self.open.get() && !self.pinned.get() {
            Ctx::bump(&self.hover_gen);
            self.close_panel();
        }
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_shown(hwnd, !want);
            if !want && let Some(ui) = self.ui.upgrade() {
                // Nothing in the scene changed while hidden; make sure the first frame after
                // showing is drawn rather than left to whatever the surface held.
                ui.window().request_redraw();
            }
        }
        self.refresh_closed();
    }

    fn on_event(self: &Rc<Self>, ev: Event) {
        match ev {
            Event::SaveFailed(msg) => {
                eprintln!("adacik: settings not saved: {msg}");
                self.tell_unsaved(say!("Değişiklik kaydedilemedi", "A change could not be saved"), say!("Ayar dosyasına yazılamıyor", "The settings file cannot be written"));
            }
            Event::StateUnreadable => {
                self.tell_unsaved(say!("Ayar dosyası okunamadı", "The settings file could not be read"), say!("Değişiklikler bu oturumda kaydedilmeyecek", "Changes will not be saved in this session"));
            }
            Event::Power(p) => self.on_power(p),
            Event::WindowsDnd(v) => self.on_windows_dnd(v),
            Event::Fullscreen(f) => self.on_fullscreen(f),
            Event::ScreenActive(a) => {
                if self.screen_active.replace(a) != a {
                    self.refresh_closed();
                    // The weather card's 10-minute refresh sleeps while nobody can see it.
                    self.wx_screen(a);
                    self.claude_sync();
                    // A calendar sync missed while nobody could see the island runs now.
                    self.cal_screen(a);
                    if a {
                        self.rem_check();
                    }
                }
            }
            Event::TimeChanged => {
                self.rem_check();
                self.retick();
                // The countdown runs on wall-clock time (Date.now() in the reference).
                self.tm_update();
                // Reminders wait for a wall-clock moment.
                self.cal_remind();
            }
            Event::Media(m) => self.on_media(m),
            Event::MediaApps { ids, sel } => self.on_media_apps(ids, sel),
            Event::MediaIcons(i) => self.on_media_icons(i),
            Event::PlayerShown(ok) => self.on_player_shown(ok),
            Event::MediaCover(c) => self.on_cover(c),
            Event::Volume { level, muted } => self.on_volume(level, muted),
            Event::Toast { toast, logo } => self.on_toast(toast, logo),
            Event::AppIcon { aid, icon } => self.on_app_icon(aid, icon),
            Event::StoredIcons(list) => self.on_stored_icons(list),
            Event::Weather { data, auto } => self.on_weather(data, auto),
            Event::WeatherSearch { q, places } => self.on_weather_search(q, places),
            Event::Rates(r) => self.on_rates(r),
            Event::MediaTimeline { pos, dur } => self.on_timeline(pos, dur),
            Event::Translated { seq, result } => self.on_translated(seq, result),
            Event::Lyrics { key, lyrics } => self.on_lyrics(key, lyrics),
            Event::Calendar(c) => self.on_calendar(*c),
            Event::Clip { copied, by_smooth } => self.on_clip(copied, by_smooth),
            Event::ClipThumbs(t) => self.on_clip_thumbs(t),
            Event::ClipPicture(h, p) => self.on_clip_picture(h, &p),
            Event::LaunchIcons { icons, names, favicons, done } => self.on_launch_icons(icons, names, favicons, done),
            Event::StartApps(a) => self.on_start_apps(a),
            Event::StartIcons { icons, done } => self.on_start_icons(icons, done),
            Event::Mixer(l) => self.on_mixer(l),
            Event::Spotify(n) => self.on_spotify(*n),
            Event::Claude(n) => self.on_claude(*n),
            // Whichever of the two pages is open asked for them.
            Event::MixerIcons(i) if self.mon_on_page() => self.on_mon_icons(i),
            Event::MixerIcons(i) => self.on_mixer_icons(i),
            Event::ShelfFile(f) => self.on_shelf_file(*f),
            Event::ShelfPreview { path, image } => self.on_shelf_preview(path, image),
            Event::Shot(i) => self.on_shot(i),
            Event::Privacy { cam, mic } => self.on_privacy(cam, mic),
            Event::Transfers(t) => self.on_transfers(t),
            Event::TransferDone(d) => self.on_transfer_done(d),
            Event::Headset(h) => self.on_headset(h),
            Event::Brightness(b) => self.on_brightness(b),
            Event::Phone(e) => self.on_phone(e),
            Event::Update { state, installer } => self.on_update(state, installer),
        }
    }

    fn on_media(&self, info: Option<MediaInfo>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let reduce = ui.global::<Theme>().get_reduce_motion();
        // A track change is waiting for its cover or its midpoint: later reports for it (or a
        // newer track) only replace what goes in then; nothing at all ends it now.
        if self.pending.borrow().is_some() {
            match info {
                Some(i) if !reduce => {
                    ui.global::<Media>().set_playing(i.playing);
                    *self.pending.borrow_mut() = Some(i);
                    return;
                }
                other => {
                    self.cancel_pending();
                    return self.apply_media(other, false);
                }
            }
        }
        let new_track = {
            let cur = self.media.borrow();
            match (cur.as_ref(), info.as_ref()) {
                (Some(a), Some(b)) => a.title != b.title || a.artist != b.artist,
                _ => false,
            }
        };
        // A new track while one is shown changes in one motion (Media.xf): the old title, cover
        // and glow stay until the new cover is there (players often set it a few hundred ms
        // after the title), then everything blends over together. app.js dropped to the grey
        // note and swapped the text at once, which blinked on every track change.
        if new_track && !reduce {
            if let Some(i) = &info {
                ui.global::<Media>().set_playing(i.playing);
            }
            *self.pending.borrow_mut() = info;
            self.pending_tl.set(None);
            if self.art.borrow().src.is_some() {
                self.cover_wait.start(slint::TimerMode::SingleShot, COVER_WAIT, || {
                    with_ctx(|ctx| {
                        if let Some(ui) = ctx.ui.upgrade() {
                            ctx.clear_art(&ui);
                            ctx.begin_change(&ui);
                        }
                    });
                });
            } else {
                self.begin_change(&ui);
            }
            return;
        }
        self.apply_media(info, false);
    }

    /// Starts the track-change blend: flips Media.xf and puts the pending track in at its
    /// midpoint, while the text, progress and lyrics are invisible.
    fn begin_change(&self, ui: &Island) {
        if self.mid_timer.running() {
            return;
        }
        let g = ui.global::<Media>();
        g.set_xf(!g.get_xf());
        self.mid_timer.start(slint::TimerMode::SingleShot, XF_MID, || {
            with_ctx(|ctx| {
                let Some(info) = ctx.pending.borrow_mut().take() else { return };
                ctx.apply_media(Some(info), true);
                if let Some((pos, dur)) = ctx.pending_tl.take() {
                    ctx.on_timeline(pos, dur);
                }
            });
        });
    }

    fn cancel_pending(&self) {
        self.pending.borrow_mut().take();
        self.pending_tl.set(None);
        self.mid_timer.stop();
        self.cover_wait.stop();
    }

    /// While a new track waits for its midpoint, its position stays with it.
    pub(crate) fn timeline_held(&self, pos: f64, dur: f64) -> bool {
        if self.pending.borrow().is_none() {
            return false;
        }
        self.pending_tl.set(Some((pos, dur)));
        true
    }

    /// Shows a media report. `art_done`: the cover was already settled for it (a held track
    /// change), so a new track does not touch the art again.
    fn apply_media(&self, info: Option<MediaInfo>, art_done: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Media>();
        let same_track = {
            let cur = self.media.borrow();
            match (cur.as_ref(), info.as_ref()) {
                (Some(a), Some(b)) => a.title == b.title && a.artist == b.artist,
                _ => false,
            }
        };
        let mut info = info;
        if let (Some(i), Some((until, want))) = (info.as_mut(), self.play_lock.get())
            && Instant::now() < until
            && same_track
            && i.playing != want
        {
            i.playing = want;
        } else {
            self.play_lock.set(None);
        }
        match &info {
            Some(i) => {
                g.set_has(true);
                g.set_title(i.title.as_str().into());
                g.set_artist(i.artist.as_str().into());
                g.set_playing(i.playing);
            }
            None => {
                g.set_has(false);
                g.set_playing(false);
            }
        }
        if !same_track && !art_done {
            self.clear_art(&ui);
        }
        self.sync_page_art(&ui);
        let playing = info.as_ref().is_some_and(|i| i.playing);
        let had = self.media.borrow().is_some();
        let has = info.is_some();
        *self.media.borrow_mut() = info;
        self.lyr_after_media(!same_track);
        if !same_track {
            self.song_moved_on();
        }
        // vMedia has its own size with and without something playing (`go('media')`).
        if had != has && self.open.get() && ui.get_view() == "media" {
            self.apply_view_size(&ui);
        }
        if std::mem::replace(&mut self.closed.borrow_mut().media_playing, playing) != playing {
            self.refresh_closed();
        }
    }

    fn on_cover(&self, c: Option<Cover>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Media>();
        // "No cover" right after a track change: the player may still put it a moment later;
        // the last cover waits for it (cover_wait decides).
        if c.is_none() && self.cover_wait.running() {
            return;
        }
        let waiting = self.cover_wait.running();
        self.cover_wait.stop();
        match c {
            Some(c) if self.media.borrow().is_some() => {
                let dim = glow::dim(&c.rgba);
                match art::tint(&c.rgba) {
                    Some([r, gr, b]) => {
                        g.set_cover_tint(Color::from_rgb_u8(r, gr, b));
                        let on = |dark| rgb(accent::legible(u32::from_be_bytes([0, r, gr, b]), dark));
                        g.set_cover_on_dark(on(true));
                        g.set_cover_on_light(on(false));
                        g.set_has_tint(true);
                    }
                    None => g.set_has_tint(false),
                }
                g.set_page_melt(art::PAGE_MELT > 0.0);
                {
                    let mut a = self.art.borrow_mut();
                    a.src = Some(c);
                    a.page_side = None;
                    a.tile_made = None;
                    // the new cover goes into the hidden slot and fades in over the old one
                    a.b = !a.b;
                    a.scale = ui.window().scale_factor();
                }
                self.paint_art(&ui, true);
                // the glow's dim goes with its slot, so it blends along with the glow
                if self.art.borrow().b { g.set_glow_dim_b(dim) } else { g.set_glow_dim(dim) }
                g.set_art_b(self.art.borrow().b);
                g.set_has_cover(true);
                self.retire_art_slot();
                // The new glow goes into the new slot and fades in over the old one.
                self.glow_size.set(None);
                self.paint_glow(&ui);
                // A held track change starts with its cover, so both blend on one timeline.
                if waiting {
                    self.begin_change(&ui);
                }
            }
            _ => {
                self.clear_art(&ui);
                if waiting {
                    self.begin_change(&ui);
                }
            }
        }
    }

    /// No cover (new track, or none at all): the copies fade out to the placeholder and are
    /// released after the fade.
    fn clear_art(&self, ui: &Island) {
        let g = ui.global::<Media>();
        g.set_has_cover(false);
        g.set_has_tint(false);
        {
            let mut a = self.art.borrow_mut();
            a.src = None;
            a.page_side = None;
            a.tile_made = None;
        }
        self.retire_art_slot();
        // the glow fades out with has-cover and is dropped after it
        self.paint_glow(ui);
    }

    /// Makes the copies of the current cover for the slot in use: the pill's when `all`, the
    /// tile's while the tile is mounted (for its size), and the media page's while that page is
    /// open (for the cover's size while playing or paused). Each is made once and drawn 1:1
    /// (crate::art).
    fn paint_art(&self, ui: &Island, all: bool) {
        let g = ui.global::<Media>();
        let mut guard = self.art.borrow_mut();
        // a plain &mut, so the fields borrow apart (the cover stays borrowed while the slots'
        // bookkeeping changes)
        let a = &mut *guard;
        let Some(c) = a.src.as_ref() else { return };
        let s = a.scale;
        let copy = |(logical, radius): (f32, f32)| {
            art::rounded(&c.rgba, c.size, art::side(logical, s), radius * s).map(rgba_image).unwrap_or_default()
        };
        let page_copy = |(logical, radius): (f32, f32)| {
            let side = art::side(logical, s);
            let feather = art::PAGE_MELT * side as f32;
            art::melted(&c.rgba, c.size, side, radius * s, feather).map(rgba_image).unwrap_or_default()
        };
        let b = a.b;
        if all {
            let pill = copy(art::PILL);
            if b { g.set_pill_b(pill) } else { g.set_pill_a(pill) }
        }
        let tile = a.tile.map(|(w, h, big)| (art::side(w, s), art::side(h, s), big));
        if tile != a.tile_made {
            let img = tile
                .and_then(|(w, h, big)| {
                    let (from, to) = tile_shade(h as f32 / s, big);
                    art::tile_cover(&c.rgba, c.size, w, h, art::TILE_RADIUS * s, from, to)
                })
                .map(rgba_image)
                .unwrap_or_default();
            a.tile_made = tile;
            if b { g.set_tile_b(img) } else { g.set_tile_a(img) }
        }
        let page = if !self.open.get() || ui.get_view() != "media" {
            None
        } else if g.get_playing() {
            Some(art::PAGE_PLAY)
        } else {
            Some(art::PAGE_PAUSE)
        };
        let side = page.map(|p| art::side(p.0, s));
        if side == a.page_side {
            return;
        }
        let img = page.map(page_copy).unwrap_or_default();
        a.page_side = side;
        if b { g.set_page_b(img) } else { g.set_page_a(img) }
    }

    /// The media page's cover copy follows the page and the play state (called when either
    /// changes); the scale factor is checked here too, so a move to a monitor with another
    /// scale is picked up the next time the page opens.
    fn sync_page_art(&self, ui: &Island) {
        let s = ui.window().scale_factor();
        let rescaled = {
            let mut a = self.art.borrow_mut();
            let changed = a.src.is_some() && a.scale != s;
            if changed {
                a.scale = s;
                a.page_side = None;
                a.tile_made = None;
            }
            changed
        };
        self.paint_art(ui, rescaled);
    }

    /// The media tile reported its size (mounted, resized, or switched design): its cover copy
    /// is made for it.
    fn tile_size(&self, w: f32, h: f32, big: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        if w < 1.0 || h < 1.0 {
            return;
        }
        let s = ui.window().scale_factor();
        {
            let mut a = self.art.borrow_mut();
            a.tile = Some((w, h, big));
            if a.src.is_some() && a.scale != s {
                a.scale = s;
                a.page_side = None;
                a.tile_made = None;
            }
        }
        self.paint_art(&ui, false);
    }

    /// The panel content is gone: so is the tile's cover copy (~90 KB at 100 %).
    fn drop_tile_art(&self, ui: &Island) {
        {
            let mut a = self.art.borrow_mut();
            a.tile = None;
            a.tile_made = None;
        }
        let g = ui.global::<Media>();
        g.set_tile_a(slint::Image::default());
        g.set_tile_b(slint::Image::default());
    }

    /// Bass pulse frame (on the Ticker, which runs whenever the pulse does): the capture's latest
    /// level, held so it fades smoothly between reports; written only when it moves.
    fn bass_frame(&self) {
        let w = self.bass.borrow();
        if !w.active() {
            return;
        }
        let shown = adacik_core::bass::smooth(self.bass_shown.get(), w.take_level(), 0.82);
        if (shown - self.bass_shown.get()).abs() < 0.004 {
            return;
        }
        self.bass_shown.set(shown);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Media>().set_bass(shown);
        }
    }

    /// The pill wants the pulse (or not any more): start or stop the capture.
    fn bass_wanted(&self, on: bool) {
        self.bass.borrow_mut().set_active(on);
        if !on {
            self.bass_shown.set(0.0);
            if let Some(ui) = self.ui.upgrade() {
                ui.global::<Media>().set_bass(0.0);
            }
        }
    }

    /// After the 250 ms crossfade, releases the copies in the slot that is no longer shown (and
    /// both when there is no cover). One single-shot timer, restarted on every change.
    fn retire_art_slot(&self) {
        self.art_timer.start(slint::TimerMode::SingleShot, ART_RETIRE, || {
            with_ctx(|ctx| {
                let Some(ui) = ctx.ui.upgrade() else { return };
                let g = ui.global::<Media>();
                let a = ctx.art.borrow();
                let none = slint::Image::default;
                if a.src.is_none() || a.b {
                    g.set_pill_a(none());
                    g.set_tile_a(none());
                    g.set_page_a(none());
                    if a.src.is_some() {
                        g.set_glow(none());
                    }
                }
                if a.src.is_none() || !a.b {
                    g.set_pill_b(none());
                    g.set_tile_b(none());
                    g.set_page_b(none());
                    if a.src.is_some() {
                        g.set_glow_b(none());
                    }
                }
            });
        });
    }

    /// The media page's glow for the current cover and panel size, worked out once per track and
    /// size (crate::glow) and held only while the page is open.
    fn paint_glow(&self, ui: &Island) {
        let g = ui.global::<Media>();
        if !self.open.get() || ui.get_view() != "media" || self.media.borrow().is_none() || !g.get_has_cover() {
            // The layer fades out first (its markup is still drawing the image); it is dropped
            // once that is over, unless the page comes back before.
            if self.glow_size.get().is_some() && !self.glow_timer.running() {
                self.glow_timer.start(slint::TimerMode::SingleShot, GLOW_FADE, || {
                    with_ctx(|ctx| {
                        if let Some(ui) = ctx.ui.upgrade() {
                            ctx.drop_glow(&ui);
                        }
                    });
                });
            }
            return;
        }
        self.glow_timer.stop();
        // panel-h: base height + 6px
        let (w, h) = (ui.get_panel_w(), ui.get_base_h() + 6.0);
        let key = (w.round() as u32, h.round() as u32);
        if self.glow_size.get() == Some(key) {
            return;
        }
        let img = {
            let a = self.art.borrow();
            let Some(c) = a.src.as_ref() else { return };
            // over the panel's own gradient, so the image is opaque (see glow::page)
            let t = ui.global::<Theme>();
            let rgb = |c: Color| [c.red() as f32, c.green() as f32, c.blue() as f32];
            let base = [rgb(t.get_panel_1()), rgb(t.get_panel_2())];
            glow::page(&c.rgba, c.size, w, h, Some(base)).map(rgba_image).unwrap_or_default()
        };
        // into the slot of the current cover (Media.art-b), like the cover copies
        if self.art.borrow().b { g.set_glow_b(img) } else { g.set_glow(img) }
        self.glow_size.set(Some(key));
    }

    fn drop_glow(&self, ui: &Island) {
        self.glow_timer.stop();
        if self.glow_size.take().is_some() {
            let g = ui.global::<Media>();
            g.set_glow(slint::Image::default());
            g.set_glow_b(slint::Image::default());
        }
    }

    /// Play/pause from the UI: shown at once, then confirmed by the session (app.js mtoggle).
    fn toggle_play(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let want = {
            // A held track change may be of another player, with a state of its own.
            let (mut m, mut next) = (self.media.borrow_mut(), self.pending.borrow_mut());
            let Some(i) = next.as_mut().or(m.as_mut()) else { return };
            i.playing = !i.playing;
            i.playing
        };
        self.play_lock.set(Some((Instant::now() + PLAY_LOCK, want)));
        self.lyr_set_playing(want);
        ui.global::<Media>().set_playing(want);
        self.sync_page_art(&ui);
        if let Some(c) = &self.media_ctl {
            c.send(if want { MediaCommand::Play } else { MediaCommand::Pause });
        }
        self.closed.borrow_mut().media_playing = want;
        self.refresh_closed();
    }

    fn skip(&self, next: bool) {
        self.play_lock.set(None);
        if let Some(c) = &self.media_ctl {
            c.send(if next { MediaCommand::Next } else { MediaCommand::Prev });
        }
    }

    /// A volume change we did not make shows the indicator (keyboard keys, the Windows mixer).
    /// For 1.2 s after the page's slider moved, reports neither show it nor move the slider back
    /// (app.js `V.hold`): they are our own change catching up.
    fn on_volume(&self, level: f32, muted: bool) {
        let prev = self.volume.replace(Some((level, muted)));
        if self.vol_hold.get().is_some_and(|t| Instant::now() < t) {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Media>();
            g.set_vol(closed::volume_pct(level).into());
            g.set_muted(muted);
        }
        if let Some(prev) = prev
            && closed::volume_changed(prev, (level, muted))
        {
            self.show_osd(level, muted);
        }
    }

    /// The media page's slider (app.js vMedia `vr.oninput` / `onchange`): while dragging, at most
    /// one change every 50 ms reaches the device; the last one always does.
    fn set_volume(&self, pct: i32, done: bool) {
        let now = Instant::now();
        self.vol_hold.set(Some(now + VOL_HOLD));
        if !done && self.vol_sent.get().is_some_and(|t| now.duration_since(t) < VOL_THROTTLE) {
            return;
        }
        self.vol_sent.set(Some(now));
        if let Some(c) = &self.media_ctl {
            c.send(MediaCommand::Volume((pct.clamp(0, 100) * 10) as u16));
        }
    }

    /// The wheel over the closed island: 2 % a notch, like the volume keys, with the indicator.
    fn wheel(&self, px: f32) {
        /// What Slint makes of one notch.
        const NOTCH: f32 = 60.0;
        if self.open.get() || !self.settings.borrow().wheel_volume {
            return;
        }
        let Some((level, muted)) = self.volume.get() else { return };
        // Reports of the change before are still on their way: go on from what was asked for.
        let going = self.vol_hold.get().is_some_and(|t| Instant::now() < t);
        let (mut left, want) = self.wheel_at.get();
        let now = if going && want >= 0 { want } else { closed::volume_pct(level).into() };
        // A touchpad sends less than a notch at a time; the other way starts anew.
        if left * px < 0.0 {
            left = 0.0;
        }
        left += px;
        let steps = (left / NOTCH).trunc();
        let pct = (now + 2 * steps as i32).clamp(0, 100);
        self.wheel_at.set((left - steps * NOTCH, pct));
        if steps == 0.0 {
            return;
        }
        // Setting a level also ends the mute (`MediaCommand::Volume`): turning down stays silent.
        if muted && steps < 0.0 {
            self.wheel_at.set((left - steps * NOTCH, -1));
            self.show_osd(level, true);
            return;
        }
        self.set_volume(pct, true);
        self.volume.set(Some((pct as f32 / 100.0, false)));
        self.show_osd(pct as f32 / 100.0, false);
    }

    fn set_mute(&self, on: bool) {
        self.vol_hold.set(Some(Instant::now() + VOL_HOLD));
        if let Some(c) = &self.media_ctl {
            c.send(MediaCommand::Mute(on));
        }
    }

    fn show_osd(&self, level: f32, muted: bool) {
        if self.smooth_shows(Shows::Volume) {
            return;
        }
        self.show_osd_raw(closed::volume_icon(level, muted).into(), if muted { 0 } else { closed::volume_pct(level).into() });
    }

    /// The indicator with an icon (0..2 volume, 3 brightness) and a level in percent.
    fn show_osd_raw(&self, icon: i32, level: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !self.settings.borrow().osd || self.open.get() {
            return;
        }
        ui.set_osd_icon(icon);
        ui.set_osd_level(level);
        if !std::mem::replace(&mut self.closed.borrow_mut().osd, true) {
            self.refresh_closed();
        }
        self.osd_timer.start(slint::TimerMode::SingleShot, OSD_HIDE, || {
            with_ctx(|ctx| {
                ctx.closed.borrow_mut().osd = false;
                ctx.refresh_closed();
            });
        });
    }

    /// Builds the home grid from the settings (app.js vGrid, outside edit mode). Called on every
    /// open, so the tile model exists only while the panel does.
    fn load_grid(&self, ui: &Island) {
        if self.edit_on.get() {
            self.load_edit_grid(ui);
            return;
        }
        let s = self.settings.borrow();
        let pages = grid::placed_pages(&s);
        let rows = pages.iter().map(|p| grid::rows_used(p)).max().unwrap_or(0).max(1);
        let mut tiles = Vec::with_capacity(grid::TILES.len());
        for (pi, page) in pages.iter().enumerate() {
            for p in page {
                tiles.push(TileData {
                    id: p.tile.id.into(),
                    name: p.tile.name().into(),
                    title: p.tile.title().into(),
                    design: match grid::design_for(p.tile, (p.w, p.h)) {
                        grid::Design::Small => 0,
                        grid::Design::Wide => 1,
                        grid::Design::Big => 2,
                    },
                    page: pi as i32,
                    col: p.col.into(),
                    row: p.row.into(),
                    w: p.w.into(),
                    h: p.h.into(),
                    dim: false,
                });
            }
        }
        // SIZES.grid: as tall as the rows the fullest page uses (core::grid::geo).
        let panel_w = grid::geo::panel_w(s.weather, s.media_pin) as f64;
        let base_h = grid::geo::base_h(rows) as f64;
        self.grid_dims.set((panel_w, base_h));
        ui.set_ph(grid::geo::page_h(rows));
        ui.set_page_count(pages.len() as i32);
        ui.set_weather_card(s.weather);
        ui.set_media_pin(s.media_pin);
        ui.set_media_big(rows >= 2);
        // The stacked weather card needs all three rows; with fewer it lays out in one row.
        ui.set_weather_big(rows >= grid::ROWS);
        self.mon_tile.set(tiles.iter().any(|t| t.id == "monitor"));
        ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
        drop(s);
        self.mon_sync();
    }

    /// The home grid while editing: all rows shown, the board, the tray and the "Bitti" row
    /// (SIZES.grid with ui.edit).
    fn load_edit_grid(&self, ui: &Island) {
        let (weather, media_pin) = {
            let s = self.settings.borrow();
            (s.weather, s.media_pin)
        };
        let panel_w = grid::geo::panel_w(weather, media_pin) as f64;
        self.grid_dims.set((panel_w, edit::EDIT_H));
        ui.set_ph(grid::geo::page_h(grid::ROWS));
        ui.set_weather_card(weather);
        ui.set_media_pin(media_pin);
        ui.set_media_big(true);
        ui.set_tiles(ModelRc::default());
        self.mon_tile.set(false);
        self.mon_sync();
        self.edit_paint(ui);
    }

    /// .t-day: today for the small calendar tile (toLocaleDateString tr-TR weekday short, upper
    /// case); the panel is reopened often enough that midnight needs no timer.
    fn paint_today(&self, ui: &Island) {
        let t = adacik_win::local_stamp(now_ms());
        let c = ui.global::<Cal>();
        c.set_tile_wd(lang::weekday_short(t.weekday as usize).to_uppercase().into());
        c.set_tile_day(t.day.to_string().into());
    }

    fn open_panel(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.open.set(true);
        self.near.set(false);
        self.paint_today(&ui);
        Ctx::bump(&self.unmount_gen); // a collapse that is still settling must not unmount us
        if !ui.get_mounted() {
            self.load_grid(&ui);
        }
        // Size for the page it opens on, growing the window and the hit region first so the
        // expanding panel can receive the cursor.
        self.apply_view_size(&ui);
        ui.set_mounted(true);
        ui.set_open(true);
        ui.set_line_news(false);
        // The page it opens on was set before mounting (no view-changed for it).
        self.enter_net_view(&ui.get_view());
        self.enter_page_5b(&ui, &ui.get_view());
        self.enter_page_6(&ui, &ui.get_view());
        self.mon_sync();
    }

    fn close_panel(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        // app.js setOpen(false): `if (ui.edit) { ui.edit = false; layout(); save('settings') }`
        self.edit_end(false);
        self.open.set(false);
        self.typing.set(false);
        ui.set_key_page(SharedString::new());
        ui.set_open(false);
        // The monitor stops sampling at once (its content still fades out with the panel).
        self.mon_sync();
        // Nothing refreshes the weather while the panel is closed (the page's lists stay until
        // the content is unmounted, so the closing fade still shows them).
        self.wx_timer.stop();
        self.wx_search_timer.stop();
        // Electron setOpen(false) -> focus:false -> win.blur(): typing goes back to the app below.
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::release_focus(hwnd);
        }
        // The panel shrinks to whatever the closed island shows now (and the window after it).
        self.refresh_closed();
        self.fit_window(&ui);
        // Keep the content until the shrink animation has finished.
        let g = Ctx::bump(&self.unmount_gen);
        slint::Timer::single_shot(Ctx::settle_time(&ui), move || {
            with_ctx(|ctx| {
                if ctx.unmount_gen.get() != g || ctx.open.get() {
                    return;
                }
                let Some(ui) = ctx.ui.upgrade() else { return };
                ui.set_mounted(false);
                ctx.drop_tile_art(&ui);
                // Drop the tile model and go back home: the next open starts on page 1.
                ui.set_tiles(ModelRc::default());
                ui.set_view(SharedString::new());
                ui.set_page(0);
                ctx.leave_notifs_page(&ui);
                ctx.leave_tool_pages(&ui);
                ctx.leave_net_view();
                ctx.leave_pages_5b(&ui);
                ctx.drop_glow(&ui);
                ctx.leave_pages_6(&ui);
                ctx.drop_net_images(&ui);
            });
        });
    }

    /// Panel size for the current view (app.js SIZES): the notifications page has its own, every
    /// other page still uses the home grid's.
    fn apply_view_size(&self, ui: &Island) {
        let view = ui.get_view();
        let (w, h) = match view.as_str() {
            // vMedia: 760 wide with lyrics, 300 without; a short card when nothing plays
            "media" if self.media.borrow().is_some() => {
                let wide = self.settings.borrow().lyrics || self.song_on();
                (if wide { PAGE_MAX_W } else { 300.0 }, PAGE_TOP + 286.0)
            }
            "media" if self.song_on() => (440.0, PAGE_TOP + 286.0),
            "song" => self.song_bar_size(),
            command::VIEW => self.cmd_size(),
            "spotify" => (560.0, PAGE_TOP + if self.song_linked() { 62.0 } else { 202.0 }),
            "media" => (560.0, PAGE_TOP + 132.0),
            // vCalSrc: one row per linked feed; past PAGE_MAX_H the feed list scrolls
            "calsrc" => (
                PAGE_MAX_W,
                (PAGE_TOP + 232.0 + self.cal.borrow().feeds_len() as f64 * 60.0).min(PAGE_MAX_H),
            ),
            // drawClips / vLaunch `fit()`: as tall as their rows
            "launch" => (PAGE_MAX_W, self.launch_page_h()),
            "mixer" => (560.0, self.mixer_page_h()),
            v => page_size(v).unwrap_or_else(|| self.grid_dims.get()),
        };
        self.panel_w.set(w);
        ui.set_panel_w(w as f32);
        ui.set_base_h(h as f32);
        self.fit_window(ui);
        self.update_region();
        self.paint_glow(ui);
        self.sync_page_art(ui);
    }

    /// Window height for what is shown: grown at once (before the panel grows into it), shrunk
    /// only once the panel has finished shrinking, so no frame is cut off.
    pub(crate) fn fit_window(&self, ui: &Island) {
        let (w, h) = if self.open.get() {
            (
                (ui.get_panel_w() as f64 + 2.0 * OPEN_SIDE).max(WIN_W),
                win_h_for(closed::open_top(&self.settings.borrow()) as f64, ui.get_base_h() as f64).max(WIN_H) + if self.toast_up.get() { TOAST_ROOM } else { 0.0 },
            )
        } else {
            (self.rest_win_w(ui).max(WIN_W), WIN_H)
        };
        let (side, side_h) = self.side_room(ui, w);
        let want = [w, h.max(side_h), side];
        let now = [self.win_w.get(), self.win_h.get(), self.win_side.get()];
        let g = Ctx::bump(&self.win_gen);
        if want == now {
            return;
        }
        // Grow what has to grow now, shrink the rest once the panel has finished shrinking.
        let grow = [0, 1, 2].map(|i| want[i].max(now[i]));
        if grow != now {
            self.set_win_size(ui, grow);
        }
        if grow == want {
            return;
        }
        slint::Timer::single_shot(Ctx::settle_time(ui), move || {
            with_ctx(|ctx| {
                if ctx.win_gen.get() != g {
                    return;
                }
                if let Some(ui) = ctx.ui.upgrade() {
                    ctx.set_win_size(&ui, want);
                    ctx.update_region();
                }
            });
        });
    }

    /// Resizes the window; a wider one also moves so the island stays where it is (centred, or
    /// flush with its screen edge). Done natively in one call so it does not jump for a frame.
    /// `side` is the extra width for the bubbles.
    fn set_win_size(&self, ui: &Island, [w, h, side]: [f64; 3]) {
        let moved = w != self.win_w.get() || side != self.win_side.get() && self.edge() == adacik_win::Edge::Right;
        self.win_w.set(w);
        self.win_h.set(h);
        self.win_side.set(side);
        ui.set_win_w(w as f32);
        ui.set_win_h(h as f32);
        ui.set_win_side(side as f32);
        self.place();
        if moved {
            // The region is in window coordinates, which moved with the window.
            self.region.set(NO_REGION);
            self.update_region();
        }
    }

    /// Physical pixels per logical one: Windows' scale times the island's own size.
    fn scale(&self) -> f64 {
        self.sys_scale.get() * look::size_factor(&self.settings.borrow().island_size)
    }

    /// Puts the window where its edge and its size say.
    fn place(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let s = self.scale();
        let w = ((self.win_w.get() + self.win_side.get()) * s).round() as i32;
        let h = (self.win_h.get() * s).round() as i32;
        // Centred without the extra width, which only one side has.
        let own = if self.edge() == adacik_win::Edge::Center { (self.win_w.get() * s).round() as i32 } else { w };
        let (x, y) = adacik_win::top_position(self.edge(), own);
        match self.hwnd.get() {
            0 => ui.window().set_position(slint::PhysicalPosition::new(x, y)),
            hwnd => {
                adacik_win::place_window(hwnd, x, y, w, h);
                ui.window().set_size(slint::PhysicalSize::new(w as u32, h as u32));
            }
        }
    }

    /// Windows' scale or the island's size may have changed: the renderer is told ours, and the window
    /// with everything measured in pixels follows.
    fn rescale(&self, ui: &Island) {
        let s = self.scale() as f32;
        if self.hwnd.get() == 0 || ui.window().scale_factor() == s {
            return;
        }
        if let Err(e) = ui
            .window()
            .dispatch_event_with_result(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: s })
        {
            eprintln!("adacik: scale {s} not applied ({e})");
            return;
        }
        ui.global::<Theme>().set_hair((1.01 / s).max(1.0));
        self.place();
        self.region.set(NO_REGION);
        self.update_region();
        self.sync_page_art(ui);
        ui.invoke_tell_shell();
    }

    /// The page changed (tile, back button, Esc, or Rust going home on close).
    fn on_view_changed(&self, view: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        if !ui.get_mounted() {
            return;
        }
        // The "Telefon" tile (`phonelink`) opens the phone page (app.js `act: () => go('phone')`).
        if view == "phonelink" {
            ui.set_view_title(say!("Telefon bağlantısı", "Phone link").into());
            ui.set_view("phone".into());
            return;
        }
        if view == "notifs" {
            self.enter_notifs_page(&ui);
        } else {
            self.leave_notifs_page(&ui);
        }
        if ui.get_key_page() != view {
            ui.set_key_page(SharedString::new());
        }
        // The page's text field went with it (no blur event for a removed field).
        self.typing.set(false);
        self.leave_tool_pages(&ui);
        self.enter_tool_page(&ui, view);
        self.leave_net_view();
        self.enter_net_view(view);
        self.leave_pages_5b(&ui);
        self.enter_page_5b(&ui, view);
        self.leave_pages_6(&ui);
        self.enter_page_6(&ui, view);
        self.apply_view_size(&ui);
        self.mon_sync();
    }

    /// Notes, clipboard history and quick launch (crate::notes, crate::clips, crate::launch).
    fn enter_page_6(&self, ui: &Island, view: &str) {
        match view {
            "notes" => self.notes_enter(ui),
            "clipboard" => self.clips_enter(ui),
            "launch" => self.launch_enter(ui),
            "start" => self.start_enter(ui),
            command::VIEW => self.cmd_enter(),
            "remind" => self.rem_enter(ui),
            "mixer" => self.mixer_enter(ui),
            "shelf" => self.shelf_paint(ui),
            "ocr" => self.ocr_enter(ui),
            "phone" => self.phone_enter(ui),
            _ => {}
        }
    }

    fn leave_pages_6(&self, ui: &Island) {
        self.notes_leave(ui);
        self.clips_leave(ui);
        self.launch_leave(ui);
        self.start_leave(ui);
        self.cmd_leave(ui);
        self.rem_leave(ui);
        self.mixer_leave(ui);
        self.song_leave(ui);
        self.shelf_leave(ui);
        self.ocr_leave(ui);
        if ui.get_view() != "phone" {
            self.phone_leave(ui);
        }
    }

    /// Translation, media and calendar pages (crate::translate, crate::lyrics, crate::cal).
    fn enter_page_5b(&self, ui: &Island, view: &str) {
        match view {
            "translate" => self.tr_enter(ui),
            "media" => self.lyr_enter(ui),
            "calendar" | "calsrc" => self.cal_enter(ui, view),
            "settings" => self.prefs_paint(ui),
            _ => {}
        }
    }

    fn leave_pages_5b(&self, ui: &Island) {
        // The glow is not dropped here: on a page change apply_view_size -> paint_glow lets it
        // fade out first (dropping it here cut it off in one frame); the unmount drops it.
        self.sync_page_art(ui);
        self.tr_leave(ui);
        self.lyr_leave(ui);
        self.cal_leave(ui);
    }

    /// The cursor left: cancels a pending open and closes the panel a moment later unless it
    /// came back.
    /// The cursor is off the island.
    fn pointer_left(self: &Rc<Self>) {
        self.hovering.set(false);
        self.notif_hover(false);
        self.shot_hover(false);
        self.smart_hover(false);
        self.banner_hover(false);
        self.leave_later();
    }

    /// A drag that kept the panel open is over: it closes if the cursor is off it by now.
    pub(crate) fn closes_if_left(self: &Rc<Self>) {
        if self.open.get() && !self.hovering.get() {
            self.leave_later();
        }
    }

    fn leave_later(self: &Rc<Self>) {
        let g = Ctx::bump(&self.hover_gen);
        let ctx = self.clone();
        slint::Timer::single_shot(CLOSE_DELAY, move || {
            if ctx.hover_gen.get() != g {
                return;
            }
            // Pinned (held_open), typing, out on the screen with the colour picker, in the
            // colour dialog, dragging the song's bar past the edge (`on_drop` asks again) or just
            // moved by the settings: stay open.
            if ctx.open.get() && !ctx.typing.get() && !ctx.picking.get() && !ctx.lyr.borrow().held() && !ctx.held_open() {
                ctx.close_panel();
            }
            ctx.set_near(false);
        });
    }

    /// "Open on hover" off: the island grows under the cursor and a click opens the panel.
    fn set_near(&self, near: bool) {
        if self.near.get() == near || self.open.get() {
            return;
        }
        self.near.set(near);
        self.refresh_closed();
    }

    /// Applies everything the settings control (app.js applyTheme, main.js store:set).
    fn apply_settings(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        apply_appearance(&ui, &self.settings.borrow());
        let s = self.settings.borrow();
        ui.set_on_top(s.on_top);
        ui.global::<Media>().set_bass_on(s.bass);
        ui.set_bat_number(closed::BATTERY_NUMBERS.iter().position(|b| *b == s.battery_number).unwrap_or(0) as i32);
        let edge = self.edge();
        ui.set_edge(match edge {
            adacik_win::Edge::Left => 0,
            adacik_win::Edge::Center => 1,
            adacik_win::Edge::Right => 2,
        });
        drop(s);
        self.rescale(&ui);
        self.place();
        self.fit_window(&ui);
        self.retick();
        // A new position moves the target: start from scratch instead of uniting with the old one.
        self.region.set(NO_REGION);
        self.refresh_closed();
        self.sync_watchers();
    }

    /// Changes settings from the UI: applied at once, written by the saver after a quiet period.
    fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings.borrow_mut());
        self.apply_settings();
        let snapshot = Box::new(self.settings.borrow().clone());
        // Err only when the saver is gone, i.e. the app is shutting down.
        let _ = self.commands.send(Command::SaveSettings(snapshot));
    }
}

// ---------- notifications (app.js onNotif / notify / nextNotif / vNotifs) ----------
impl Ctx {
    fn save(&self, p: Patch) {
        // Err only when the saver is gone, i.e. the app is shutting down.
        let _ = self.commands.send(Command::Patch(p));
    }

    fn save_list(&self) {
        let v = notif::to_value(&self.nt.borrow().list);
        self.save(Patch::Set { key: "notifs".into(), value: v });
        self.notif_tile();
    }

    fn save_seen(&self, at: i64) {
        self.nt.borrow_mut().seen = at;
        self.save(Patch::Set { key: "notifSeen".into(), value: at.into() });
        self.notif_tile();
    }

    /// tNotifs: the unread count (`ntUnread()`) and the newest one, for the tile.
    fn notif_tile(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let nt = self.nt.borrow();
        let unread = nt.list.iter().filter(|n| n.at > nt.seen).count();
        let last = nt
            .list
            .first()
            .map(|n| format!("{} · {}", n.app, if n.title.is_empty() { &n.body } else { &n.title }))
            .unwrap_or_default();
        let g = ui.global::<Notifs>();
        g.set_unread(unread.min(i32::MAX as usize) as i32);
        g.set_last(last.into());
    }

    fn ask(&self, r: NotifRequest) {
        if let Some(c) = &self.notif_ctl {
            c.send(r);
        }
    }

    fn page_shown(&self) -> bool {
        self.open.get() && self.ui.upgrade().is_some_and(|ui| ui.get_mounted() && ui.get_view() == "notifs")
    }

    fn paint_notifs_if_shown(&self) {
        if self.page_shown() {
            self.paint_notifs();
        }
    }

    fn dnd_on(&self) -> bool {
        self.sync_smooth_dnd();
        closed::dnd_on(&self.closed.borrow(), &self.settings.borrow())
    }

    /// A toast from Windows (`onNotif`): our own and disabled ones are dropped, Phone Link
    /// relays are shown as the app they came from, WhatsApp's empty placeholder waits for the real
    /// message, and the same message from two sources shows once.
    fn on_toast(&self, raw: Toast, logo: Option<Icon>) {
        if !self.settings.borrow().notifs || raw.aid == notif::OWN_AID {
            return;
        }
        let (t, relay) = {
            let nt = self.nt.borrow();
            notif::relayed(&raw, |name| {
                let lname = name.to_lowercase();
                nt.list
                    .iter()
                    .find(|x| x.app == name && !x.aid.is_empty() && !x.aid.to_ascii_lowercase().starts_with("microsoft.yourphone_"))
                    .map(|x| x.aid.clone())
                    .or_else(|| {
                        let squeezed: String = lname.split_whitespace().collect();
                        nt.app_keys.iter().find(|k| k.to_lowercase().contains(&squeezed)).cloned()
                    })
                    .unwrap_or_default()
            })
        };
        // A relayed message gets the real app's icon, not Phone Link's logo.
        let logo = if relay && t.aid != raw.aid { None } else { logo };
        let now = now_ms();
        if notif::is_wa_placeholder(&t) {
            if now - self.nt.borrow().wa_content_at < notif::WA_RECENT_MS {
                return; // the real message is already here
            }
            let t = Toast { title: say!("Yeni WhatsApp mesajı", "New WhatsApp message").into(), body: say!("İçeriği görmek için WhatsApp’ı aç", "Open WhatsApp to see it").into(), ..t };
            self.wa_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(notif::WA_HOLD_MS), move || {
                with_ctx(|ctx| ctx.notify(t.clone(), logo.clone(), ""));
            });
            return;
        }
        if notif::is_whatsapp(&t.app) {
            self.nt.borrow_mut().wa_content_at = now;
            self.wa_timer.stop();
        }
        if !self.nt.borrow_mut().dedupe.admit(&t, now) {
            return;
        }
        self.notify(t, logo, "");
    }

    /// Every notification goes through here: kept in the history, then shown (`notify`).
    fn notify(&self, t: Toast, logo: Option<Icon>, to: &str) {
        let now = now_ms();
        let n = {
            let mut nt = self.nt.borrow_mut();
            nt.salt = nt.salt.wrapping_add(0x9e37_79b9);
            Notif {
                id: notif::new_id(now, nt.salt),
                at: now,
                app: if t.app.is_empty() { say!("Bildirim", "Notification").into() } else { t.app.clone() },
                title: t.title,
                body: t.body,
                aid: t.aid,
                to: to.to_string(),
            }
        };
        let scale = self.icon_scale();
        let logo_img = logo.as_ref().map(|l| IconImg::from_icon(l, scale));
        if let Some(icon) = &logo {
            // S.notifIcons[app] = the toast's logo
            let mut nt = self.nt.borrow_mut();
            nt.notif_keys.insert(n.app.clone());
            nt.icons.insert(icon_key(false, &n.app), logo_img.clone().unwrap());
            drop(nt);
            if !icon.png_b64.is_empty() {
                self.save(Patch::MapInsert {
                    map: "notifIcons".into(),
                    key: n.app.clone(),
                    value: icon.png_b64.clone().into(),
                });
            }
        }
        notif::push(&mut self.nt.borrow_mut().list, n.clone());
        self.save_list();
        self.want_app_icon(&n.aid);
        let muted = self.settings.borrow().notif_mute.contains(&n.app);
        // The hidden island's line says so until the panel is opened, whoever showed it and also under
        // Do Not Disturb: it is silent and moves nothing.
        if !self.open.get() && !muted && !self.snip_echo(&n.aid) {
            if let Some(ui) = self.ui.upgrade() {
                ui.set_line_news(true);
            }
        }
        // The Snipping Tool's own "copied" toast right after a screenshot goes the same way: the
        // island already said it.
        // Smooth already shows what Windows announced; our own (calendar, phone) only we can show.
        let twice = to.is_empty() && self.smooth_shows(Shows::Notifs);
        if twice || muted || self.dnd_on() || self.snip_echo(&n.aid) {
            // Do Not Disturb: into the history without a sound (no island).
            self.paint_notifs_if_shown();
            return;
        }
        if self.open.get() {
            if self.page_shown() {
                self.save_seen(now_ms());
                self.paint_notifs();
            }
            return;
        }
        {
            let mut nt = self.nt.borrow_mut();
            nt.queue.push_back(Shown { n, logo: logo_img });
            while nt.queue.len() > notif::QUEUE_MAX {
                nt.queue.pop_front();
            }
        }
        self.next_notif();
    }

    /// Makes sure the app's own icon gets here: from the state file when it is stored there,
    /// from Windows otherwise (each asked once per session).
    fn want_app_icon(&self, aid: &str) {
        if aid.is_empty() {
            return;
        }
        let key = icon_key(true, aid);
        let req = {
            let mut nt = self.nt.borrow_mut();
            if nt.icons.contains_key(&key) || !nt.asked.insert(key.clone()) {
                None
            } else if nt.app_keys.contains(aid) {
                Some(NotifRequest::StoredIcons(vec![key]))
            } else {
                Some(NotifRequest::AppIcon(aid.to_string()))
            }
        };
        if let Some(r) = req {
            self.ask(r);
        }
    }

    /// The best icon for a notification (`ntIconOf`): the app's own icon, the toast's logo, or
    /// the last logo that app sent.
    /// Scale factor the notification icons are rendered for (1 before the window exists).
    fn icon_scale(&self) -> f32 {
        self.ui.upgrade().map_or(1.0, |ui| ui.window().scale_factor())
    }

    fn icon_of(&self, n: &Notif, logo: Option<&IconImg>) -> Option<IconImg> {
        let nt = self.nt.borrow();
        (!n.aid.is_empty())
            .then(|| nt.icons.get(&icon_key(true, &n.aid)))
            .flatten()
            .or(logo)
            .or_else(|| nt.icons.get(&icon_key(false, &n.app)))
            .cloned()
    }

    fn next_notif(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let cur = {
            let mut nt = self.nt.borrow_mut();
            if nt.cur.is_some() {
                return;
            }
            let Some(s) = nt.queue.pop_front() else { return };
            nt.cur = Some(s.clone());
            s
        };
        let (title, body) = notif::island_lines(&cur.n);
        let g = ui.global::<Notifs>();
        g.set_title(title.as_str().into());
        g.set_body(body.as_str().into());
        g.set_letter(notif::letter(&cur.n.app).into());
        g.set_glyph(glyph_path(&cur.n.to).into());
        self.paint_island_icon();
        let quick = self.quick(&cur.n);
        g.set_call(matches!(quick, Some(Quick::Call(_))));
        let code = quick.map(|q| q.label());
        // Btn: its two sides, the icon with its gap, and 8 px a figure (12.5 px Segoe UI, bold)
        let code_w = code.as_ref().map_or(0.0, |c| 32.0 + 20.0 + 8.0 * c.len() as f32);
        let w = notif::island_width(&title, &body).min(if code.is_some() { 240.0 } else { f32::MAX }) + code_w;
        let show = if code.is_some() { notif::CODE_SHOW_MS } else { notif::SHOW_MS };
        g.set_code(code.unwrap_or_default().into());
        g.set_code_w(code_w);
        g.set_island_w(w);
        self.closed.borrow_mut().notif_w = Some(w);
        self.refresh_closed();
        self.notif_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(show), || {
            with_ctx(|ctx| ctx.end_notif());
        });
    }

    /// Icon and glow colour of the notification on the island.
    fn paint_island_icon(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(cur) = self.nt.borrow().cur.clone() else { return };
        let g = ui.global::<Notifs>();
        let icon = self.icon_of(&cur.n, cur.logo.as_ref());
        g.set_has_icon(icon.is_some());
        g.set_icon(icon.as_ref().map(|i| i.band.clone()).unwrap_or_default());
        let accent = ui.global::<Theme>().get_accent();
        g.set_glow(icon.and_then(|i| i.color).map(rgb).unwrap_or(accent));
    }

    fn end_notif(&self) {
        if self.nt.borrow().hold {
            return;
        }
        self.notif_timer.stop();
        self.nt.borrow_mut().cur = None;
        self.closed.borrow_mut().notif_w = None;
        self.refresh_closed();
        self.notif_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(notif::GAP_MS), || {
            with_ctx(|ctx| ctx.next_notif());
        });
    }

    /// Hovering a notification keeps it on screen instead of opening the panel. Returns true
    /// when the hover was taken for that.
    fn notif_hover(&self, on: bool) -> bool {
        if on {
            if self.open.get() || self.nt.borrow().cur.is_none() || self.closed.borrow().notif_w.is_none() {
                return false;
            }
            let s = self.settings.borrow();
            if closed::mode(&self.closed.borrow(), &s) != closed::Mode::Notif {
                return false;
            }
            drop(s);
            self.nt.borrow_mut().hold = true;
            self.notif_timer.stop();
            true
        } else {
            if !std::mem::replace(&mut self.nt.borrow_mut().hold, false) {
                return false;
            }
            self.notif_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(notif::HOLD_RELEASE_MS), || {
                with_ctx(|ctx| ctx.end_notif());
            });
            true
        }
    }

    /// What a notification's own button does, if it has one.
    fn quick(&self, n: &Notif) -> Option<Quick> {
        self.cal_call(n).map(Quick::Call).or_else(|| notif::login_code(&n.title, &n.body).map(Quick::Code))
    }

    /// The notification's own button on the island.
    fn take_code(&self) {
        let cur = self.nt.borrow().cur.as_ref().map(|c| c.n.clone());
        let Some(quick) = cur.and_then(|n| self.quick(&n)) else { return };
        self.nt.borrow_mut().hold = false;
        self.end_notif();
        let code = match quick {
            Quick::Code(code) => code,
            Quick::Call(link) => {
                adacik_win::launch(&link);
                return;
            }
        };
        self.own_clip_text(&code);
        self.banner(shot::icon::CHECK, shot::Tint::Ok, say!("Kod kopyalandı", "Code copied"), &code, shot::ActTarget::None, 1800);
    }

    /// The switch on the notifications page: the app that is listed alone, on the island or not.
    fn mute_app(&self) {
        let Some(app) = self.nt_one() else { return };
        self.update_settings(|s| {
            if s.notif_mute.contains(&app) {
                s.notif_mute.retain(|a| *a != app);
            } else {
                s.notif_mute.push(app);
            }
        });
        self.paint_notifs();
    }

    /// The app whose notifications are the only ones on the page.
    fn nt_one(&self) -> Option<String> {
        let nt = self.nt.borrow();
        if !nt.filter.is_empty() {
            return Some(nt.filter.clone());
        }
        let first = &nt.list.first()?.app;
        nt.list.iter().all(|n| n.app == *first).then(|| first.clone())
    }

    /// A click on the notification opens it on the notifications page.
    fn open_from_island(&self) -> bool {
        let Some(ui) = self.ui.upgrade() else { return false };
        let id = {
            let s = self.settings.borrow();
            if closed::mode(&self.closed.borrow(), &s) != closed::Mode::Notif {
                return false;
            }
            let mut nt = self.nt.borrow_mut();
            nt.hold = false;
            let id = nt.cur.as_ref().map(|c| c.n.id.clone());
            nt.focus = id.clone();
            id
        };
        if id.is_none() {
            return false;
        }
        self.end_notif();
        ui.set_view_title(say!("Bildirimler", "Notifications").into());
        ui.set_view("notifs".into());
        true
    }

    fn on_app_icon(&self, aid: String, icon: Option<Icon>) {
        let Some(icon) = icon else { return };
        let img = IconImg::from_icon(&icon, self.icon_scale());
        {
            let mut nt = self.nt.borrow_mut();
            nt.icons.insert(icon_key(true, &aid), img);
            nt.app_keys.insert(aid.clone());
        }
        if !icon.png_b64.is_empty() {
            self.save(Patch::MapInsert { map: "appIcons".into(), key: aid.clone(), value: icon.png_b64.into() });
        }
        self.icons_arrived();
    }

    fn on_stored_icons(&self, list: Vec<(String, Icon)>) {
        if list.is_empty() {
            return;
        }
        let scale = self.icon_scale();
        {
            let mut nt = self.nt.borrow_mut();
            for (k, i) in &list {
                nt.icons.insert(k.clone(), IconImg::from_icon(i, scale));
            }
        }
        self.icons_arrived();
    }

    fn icons_arrived(&self) {
        self.paint_island_icon();
        self.paint_notifs_if_shown();
    }

    /// Opening the page (`vNotifs`): painted with the old "seen" stamp (so new ones carry their
    /// dot), then everything counts as seen; icons the page needs are fetched.
    fn enter_notifs_page(&self, ui: &Island) {
        if !self.nt.borrow().row_ids.is_empty() && self.ago_timer.running() {
            return; // already there
        }
        {
            let mut nt = self.nt.borrow_mut();
            nt.sure = false;
            nt.filter.clear();
        }
        self.request_page_icons();
        self.paint_notifs();
        self.save_seen(now_ms());
        let _ = ui;
        self.ago_timer.start(slint::TimerMode::Repeated, AGO_REFRESH, || {
            with_ctx(|ctx| ctx.refresh_ago());
        });
    }

    /// Leaving the page drops its models and every icon but the island's.
    fn leave_notifs_page(&self, ui: &Island) {
        self.ago_timer.stop();
        let g = ui.global::<Notifs>();
        g.set_rows(ModelRc::default());
        g.set_chips(ModelRc::default());
        let mut nt = self.nt.borrow_mut();
        nt.row_ids.clear();
        nt.exp.clear();
        nt.focus = None;
        let keep: Vec<String> = nt
            .cur
            .iter()
            .chain(nt.queue.iter())
            .flat_map(|s| [icon_key(true, &s.n.aid), icon_key(false, &s.n.app)])
            .collect();
        nt.icons.retain(|k, _| keep.contains(k));
        // Icons dropped here may be asked for again next time.
        nt.asked.retain(|k| !k.starts_with("a:") || keep.contains(k));
    }

    /// Icons of the apps in the history: read from the state file when stored there, asked from
    /// Windows otherwise (older entries whose app icon was never fetched).
    fn request_page_icons(&self) {
        let (stored, fetch) = {
            let mut nt = self.nt.borrow_mut();
            let mut stored = Vec::new();
            let mut fetch = Vec::new();
            let mut seen_keys = HashSet::new();
            let pairs: Vec<(String, String)> = nt.list.iter().map(|n| (n.aid.clone(), n.app.clone())).collect();
            for (aid, app) in pairs {
                if stored.len() + nt.icons.len() >= ICON_CACHE_MAX {
                    break;
                }
                let ka = icon_key(true, &aid);
                if !aid.is_empty() && seen_keys.insert(ka.clone()) && !nt.icons.contains_key(&ka) {
                    if nt.app_keys.contains(&aid) {
                        if nt.asked.insert(ka.clone()) {
                            stored.push(ka);
                        }
                        continue;
                    } else if nt.asked.insert(ka) {
                        fetch.push(aid.clone());
                    }
                }
                let kn = icon_key(false, &app);
                if seen_keys.insert(kn.clone()) && !nt.icons.contains_key(&kn) && nt.notif_keys.contains(&app) && nt.asked.insert(kn.clone()) {
                    stored.push(kn);
                }
            }
            (stored, fetch)
        };
        if !stored.is_empty() {
            self.ask(NotifRequest::StoredIcons(stored));
        }
        for aid in fetch {
            self.ask(NotifRequest::AppIcon(aid));
        }
    }

    /// Builds the page (`paintNotifs`).
    fn paint_notifs(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Notifs>();
        let dnd = self.dnd_on();
        g.set_dnd(dnd);
        g.set_dnd_by(closed::dnd_by(&self.closed.borrow(), &self.settings.borrow()).into());
        g.set_off(!self.settings.borrow().notifs);
        let now = now_ms();
        let today = adacik_win::local_stamp(now);
        let mut nt = self.nt.borrow_mut();
        g.set_sure(nt.sure);
        g.set_any(!nt.list.is_empty());
        // apps: who sent what, newest first
        let mut apps: Vec<(String, usize, usize)> = Vec::new(); // app, count, index of newest
        for (i, n) in nt.list.iter().enumerate() {
            match apps.iter_mut().find(|a| a.0 == n.app) {
                Some(a) => a.1 += 1,
                None => apps.push((n.app.clone(), 1, i)),
            }
        }
        if !nt.filter.is_empty() && !apps.iter().any(|a| a.0 == nt.filter) {
            nt.filter.clear();
        }
        let icon_for = |nt: &NotifState, n: &Notif| -> Option<IconImg> {
            (!n.aid.is_empty())
                .then(|| nt.icons.get(&icon_key(true, &n.aid)))
                .flatten()
                .or_else(|| nt.icons.get(&icon_key(false, &n.app)))
                .cloned()
        };
        let chips: Vec<NotifChip> = if apps.len() > 1 {
            std::iter::once(NotifChip {
                app: SharedString::new(),
                label: say!("Tümü", "All").into(),
                count: nt.list.len() as i32,
                icon: Default::default(),
                has_icon: false,
                letter: SharedString::new(),
                sel: nt.filter.is_empty(),
                muted: false,
            })
            .chain(apps.iter().map(|(app, c, i)| {
                let ic = icon_for(&nt, &nt.list[*i]);
                NotifChip {
                    app: app.as_str().into(),
                    label: app.as_str().into(),
                    count: *c as i32,
                    has_icon: ic.is_some(),
                    icon: ic.map(|i| i.chip).unwrap_or_default(),
                    letter: notif::letter(app).into(),
                    sel: nt.filter == *app,
                    muted: self.settings.borrow().notif_mute.contains(app),
                }
            }))
            .collect()
        } else {
            Vec::new()
        };
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let mut day = String::new();
        for n in nt.list.iter().filter(|n| nt.filter.is_empty() || n.app == nt.filter) {
            let at = adacik_win::local_stamp(n.at);
            let d = notif::day_label(at, today);
            if d != day {
                day = d.clone();
                rows.push(NotifRow { day: lang::upper(&d).into(), ..Default::default() });
                ids.push(String::new());
            }
            let ic = icon_for(&nt, n);
            let quick = self.quick(n);
            rows.push(NotifRow {
                day: SharedString::new(),
                id: n.id.as_str().into(),
                app: n.app.as_str().into(),
                ago: notif::ago(n.at, now, at).into(),
                title: n.title.as_str().into(),
                body: n.body.as_str().into(),
                has_icon: ic.is_some(),
                icon: ic.map(|i| i.img).unwrap_or_default(),
                letter: notif::letter(&n.app).into(),
                glyph: glyph_path(&n.to).into(),
                fresh: n.at > nt.seen,
                focus: nt.focus.as_deref() == Some(n.id.as_str()),
                exp: nt.exp.contains(&n.id) || nt.focus.as_deref() == Some(n.id.as_str()),
                gone: false,
                open_label: if notif_page(&n.to).is_some() {
                    say!("Aç", "Open").into()
                } else if !n.aid.is_empty() {
                    say!("Uygulamayı aç", "Open app").into()
                } else {
                    SharedString::new()
                },
                call: matches!(quick, Some(Quick::Call(_))),
                code: quick.map(|q| q.label()).unwrap_or_default().into(),
            });
            ids.push(n.id.clone());
        }
        if let Some(f) = nt.focus.clone() {
            nt.exp.insert(f);
        }
        nt.row_ids = ids;
        drop(nt);
        let one = self.nt_one().unwrap_or_default();
        g.set_one_muted(self.settings.borrow().notif_mute.contains(&one));
        g.set_one(one.into());
        g.set_chips(ModelRc::new(VecModel::from(chips)));
        g.set_rows(ModelRc::new(VecModel::from(rows)));
    }

    /// Updates the "şimdi / N dk / HH:MM" labels in place (no rebuild: hover and open cards stay).
    fn refresh_ago(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let rows = ui.global::<Notifs>().get_rows();
        let now = now_ms();
        let nt = self.nt.borrow();
        for (i, id) in nt.row_ids.iter().enumerate() {
            let Some(n) = nt.list.iter().find(|n| !id.is_empty() && n.id == *id) else { continue };
            let Some(mut r) = rows.row_data(i) else { continue };
            let a: SharedString = notif::ago(n.at, now, adacik_win::local_stamp(n.at)).into();
            if r.ago != a {
                r.ago = a;
                rows.set_row_data(i, r);
            }
        }
    }

    fn row_notif(&self, i: i32) -> Option<Notif> {
        let nt = self.nt.borrow();
        let id = nt.row_ids.get(i as usize)?;
        nt.list.iter().find(|n| !id.is_empty() && n.id == *id).cloned()
    }

    fn toggle_card(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(n) = self.row_notif(i) else { return };
        let rows = ui.global::<Notifs>().get_rows();
        let Some(mut r) = rows.row_data(i as usize) else { return };
        let mut nt = self.nt.borrow_mut();
        r.exp = !r.exp;
        if r.exp {
            nt.exp.insert(n.id);
        } else {
            nt.exp.remove(&n.id);
        }
        rows.set_row_data(i as usize, r);
    }

    fn remove_card(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(n) = self.row_notif(i) else { return };
        let rows = ui.global::<Notifs>().get_rows();
        if let Some(mut r) = rows.row_data(i as usize) {
            r.gone = true;
            rows.set_row_data(i as usize, r);
        }
        // .ntc.gone plays for 200 ms, then the entry goes.
        let id = n.id;
        slint::Timer::single_shot(Duration::from_millis(200), move || {
            with_ctx(|ctx| {
                ctx.nt.borrow_mut().list.retain(|x| x.id != id);
                ctx.save_list();
                ctx.paint_notifs_if_shown();
            });
        });
    }

    fn copy_card(&self, i: i32) {
        let Some(n) = self.row_notif(i) else { return };
        let text = [n.title.as_str(), n.body.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("\n");
        let hwnd = self.hwnd.get();
        if hwnd != 0 {
            adacik_win::set_clipboard_text(hwnd, &text);
        }
    }

    /// app.js: `data-go` opens our own page the notification came from (`to`), `data-aid` the
    /// app that sent it.
    fn open_card_app(&self, i: i32) {
        let Some(n) = self.row_notif(i) else { return };
        if let Some((view, title)) = notif_page(&n.to) {
            if let Some(ui) = self.ui.upgrade() {
                ui.set_view_title(title.into());
                ui.set_view(view.into());
            }
        } else if !n.aid.is_empty() {
            self.ask(NotifRequest::OpenApp(n.aid));
        }
    }

    fn filter_app(&self, app: &str) {
        self.nt.borrow_mut().filter = app.to_string();
        self.paint_notifs();
    }

    /// Trash button: the first click arms it, the second clears (the filtered app, or all).
    fn clear_notifs(&self) {
        {
            let mut nt = self.nt.borrow_mut();
            if !nt.sure {
                nt.sure = true;
                drop(nt);
                if let Some(ui) = self.ui.upgrade() {
                    ui.global::<Notifs>().set_sure(true);
                }
                return;
            }
            let f = std::mem::take(&mut nt.filter);
            if f.is_empty() {
                nt.list.clear();
            } else {
                nt.list.retain(|n| n.app != f);
            }
            nt.sure = false;
        }
        self.save_list();
        self.paint_notifs();
    }

    /// False when it could not be turned: another program's is the one that is on.
    fn toggle_dnd(&self) -> bool {
        let on = self.dnd_on();
        let by = closed::dnd_by(&self.closed.borrow(), &self.settings.borrow());
        if !by.is_empty() {
            // The one being followed is on: the switch is there (app.js dndTileClick).
            self.toast(&sayf!("{by}’ta rahatsız etme açık · Ayarlar’dan izlemeyi kapatabilirsin", "Do not disturb is on in {by} · You can stop following it in Settings"));
            return false;
        }
        self.update_settings(|s| s.dnd = !on);
        self.paint_notifs();
        true
    }
}

fn rgb(v: u32) -> Color {
    Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Opens the island window and runs the UI event loop until the process exits.
pub fn run(init: Init) -> Result<(), PlatformError> {
    let edge = match init.settings.position.as_str() {
        "left" => adacik_win::Edge::Left,
        "right" => adacik_win::Edge::Right,
        _ => adacik_win::Edge::Center,
    };
    let (x, y) = adacik_win::top_position(edge, (WIN_W * adacik_win::system_scale()).round() as i32);
    let on_top = init.settings.on_top;
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(move |attrs| {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_window_level(if on_top {
                    winit::window::WindowLevel::AlwaysOnTop
                } else {
                    winit::window::WindowLevel::Normal
                })
                // Removes the taskbar button; WS_EX_TOOLWINDOW (set later) hides Alt+Tab.
                .with_skip_taskbar(true)
                // Like Electron's showInactive(): appearing must not take focus from the app
                // the user is working in.
                .with_active(false)
                .with_position(winit::dpi::PhysicalPosition::new(x, y))
        })
        .select()?;

    let ui = Island::new()?;
    let tools = tools::Tools::new(init.tools, &init.settings);
    let live_tx = init.events_tx.clone();
    let share_tx = init.events_tx.clone();

    let ctx = Rc::new(Ctx {
        ui: ui.as_weak(),
        hwnd: Cell::new(0),
        open: Cell::new(false),
        near: Cell::new(false),
        hover_gen: Cell::new(0),
        region_gen: Cell::new(0),
        unmount_gen: Cell::new(0),
        settings: RefCell::new(init.settings),
        commands: init.commands,
        panel_w: Cell::new(0.0),
        region: Cell::new(NO_REGION),
        closed: RefCell::new(closed::Closed { windows_dnd: -1, ..Default::default() }),
        screen_active: Cell::new(true),
        fullscreen: Cell::new(false),
        fs_hidden: Cell::new(false),
        dnd_seen: Cell::new(false),
        clock_timer: slint::Timer::default(),
        dnd_timer: slint::Timer::default(),
        osd_timer: slint::Timer::default(),
        tick_timer: slint::Timer::default(),
        media_ctl: init.media,
        media: RefCell::new(None),
        play_lock: Cell::new(None),
        volume: Cell::new(None),
        vol_hold: Cell::new(None),
        wheel_at: Cell::new((0.0, -1)),
        vol_sent: Cell::new(None),
        notif_ctl: init.notif,
        nt: RefCell::new(NotifState {
            list: init.notifs,
            seen: init.notif_seen,
            app_keys: init.app_icon_keys.into_iter().collect(),
            notif_keys: init.notif_icon_keys.into_iter().collect(),
            salt: now_ms() as u64,
            ..Default::default()
        }),
        notif_timer: slint::Timer::default(),
        wa_timer: slint::Timer::default(),
        ago_timer: slint::Timer::default(),
        grid_dims: Cell::new((0.0, grid::geo::base_h(grid::ROWS) as f64)),
        win_h: Cell::new(WIN_H),
        win_w: Cell::new(WIN_W),
        win_side: Cell::new(0.0),
        sys_scale: Cell::new(adacik_win::system_scale()),
        win_gen: Cell::new(0),
        tl: RefCell::new(tools),
        tm_timer: slint::Timer::default(),
        tm_done_timer: slint::Timer::default(),
        shake_timer: slint::Timer::default(),
        toast_timer: slint::Timer::default(),
        toast_up: Cell::new(false),
        qr_timer: slint::Timer::default(),
        hovering: Cell::new(false),
        typing: Cell::new(false),
        picking: Cell::new(false),
        choosing: Cell::new(false),
        keep_until: Cell::new(None),
        pinned: Cell::new(false),
        pin_back: Cell::new(false),
        hotkeys: Cell::new(0),
        hotkeys_taken: Cell::new(0),
        net: init.net,
        wx: RefCell::new(weather::WxState::new(init.weather)),
        wx_timer: slint::Timer::default(),
        wx_search_timer: slint::Timer::default(),
        fx: RefCell::new(fx::FxState::new(init.fx_cache)),
        tr: RefCell::new(translate::TrState::new()),
        lyr: RefCell::new(lyrics::LyrState::default()),
        cal: RefCell::new(cal::CalState::new(init.cal_cache, init.calsync, init.local_events)),
        glow_size: Cell::new(None),
        art: RefCell::new(ArtState::default()),
        bass: RefCell::new(adacik_win::BassWatch::new()),
        bass_shown: Cell::new(0.0),
        art_timer: slint::Timer::default(),
        cover_wait: slint::Timer::default(),
        pending: RefCell::new(None),
        pending_tl: Cell::new(None),
        mid_timer: slint::Timer::default(),
        glow_timer: slint::Timer::default(),
        notes: RefCell::new(notes::NotesState::new(init.notes)),
        note_arm_timer: slint::Timer::default(),
        clips: RefCell::new(clips::ClipsState::new(init.clips, init.clip_ctl, init.clip_dir)),
        smart: RefCell::default(),
        players: RefCell::new(players::PlayersState::new(init.events_tx.clone())),
        song: RefCell::new(song::SongState::new(init.spotify, init.events_tx.clone())),
        cmd: RefCell::new(command::CmdState::new(init.events_tx.clone())),
        bar_focused: Cell::new(false),
        claude: RefCell::new(claude::ClaudeState::new(init.events_tx.clone())),
        side: side::Side::default(),
        mixer: RefCell::new(mixer::MixerState::new(init.events_tx.clone())),
        rem: RefCell::new(remind::RemState::new(init.reminders)),
        start: RefCell::new(start::StartState::new(init.start_used, init.events_tx.clone())),
        ql: RefCell::new(launch::LaunchState::new(init.launch, init.events_tx)),
        edit_on: Cell::new(false),
        edit_model: RefCell::new(None),
        sh: RefCell::new(shot::ShotState::default()),
        shot_timer: slint::Timer::default(),
        act_timer: slint::Timer::default(),
        unsaved_at: Cell::new(None),
        shelf: RefCell::new(shelf::ShelfState::new(init.shelf)),
        mon: RefCell::new(sysmon::MonState::default()),
        mon_timer: slint::Timer::default(),
        top_timer: slint::Timer::default(),
        mon_tile: Cell::new(false),
        live: RefCell::new(activity::LiveState::new(live_tx)),
        ph: RefCell::new(phone::PhoneState::new(init.phone)),
        ph_timer: slint::Timer::default(),
        share: RefCell::new(None),
        share_timer: slint::Timer::default(),
        share_tx,
        upd: RefCell::new(update::UpdUi::new(init.updater)),
        upd_timer: slint::Timer::default(),
    });
    CTX.with(|c| *c.borrow_mut() = Rc::downgrade(&ctx));
    ui.global::<Lang>().set_en(lang::english());
    smooth::start(&ctx);
    ctx.apply_settings();

    // Worker events: the sender wakes this thread through Slint's event loop proxy (a posted
    // window message, no polling); the queue itself is drained here.
    init.events.set_waker(|| {
        // Err only when the event loop is already gone; nothing left to update then.
        let _ = slint::invoke_from_event_loop(drain_events);
    });
    EVENTS.with(|e| *e.borrow_mut() = Some(init.events));
    drain_events();

    {
        let c = ctx.clone();
        ui.on_tick_wanted(move |on| {
            if !on {
                c.tick_timer.stop();
                return;
            }
            let start = Instant::now();
            let ui = c.ui.clone();
            c.tick_timer.start(slint::TimerMode::Repeated, Duration::from_millis(33), move || {
                if let Some(ui) = ui.upgrade() {
                    ui.global::<Ticker>().set_now(start.elapsed().as_millis() as i64);
                }
                // Same frames drive the timer's shake and the stopwatch page's centiseconds,
                // the media page's position and the sung lyric line.
                with_ctx(|ctx| {
                    ctx.on_frame();
                    ctx.lyr_frame();
                    ctx.bass_frame();
                });
            });
        });
    }

    {
        let m = ui.global::<Media>();
        let c = ctx.clone();
        m.on_tile_size(move |w, h, big| c.tile_size(w, h, big));
        let c = ctx.clone();
        ui.on_bass_wanted(move |on| c.bass_wanted(on));
        let c = ctx.clone();
        m.on_toggle(move || c.toggle_play());
        let c = ctx.clone();
        m.on_next(move || c.skip(true));
        let c = ctx.clone();
        m.on_prev(move || c.skip(false));
        let c = ctx.clone();
        m.on_vol_input(move |v| c.set_volume(v, false));
        let c = ctx.clone();
        m.on_vol_change(move |v| c.set_volume(v, true));
        let c = ctx.clone();
        m.on_mute(move |on| c.set_mute(on));
    }
    {
        // The glass is told in physical pixels, and only what changed: one step of the animation
        // changes several of these at once.
        let weak = ui.as_weak();
        let last = Cell::new([adacik_win::GlassShape::default(); adacik_win::PANES]);
        let moved = Rc::new(move |i: usize, x: f32, y: f32, w: f32, h: f32, top_r: f32, bottom_r: f32, opacity: f32| {
            let Some(ui) = weak.upgrade() else { return };
            if !ui.global::<Theme>().get_glass() {
                last.set(Default::default());
                return;
            }
            let k = ui.window().scale_factor();
            let shape = adacik_win::GlassShape {
                x: x * k,
                y: y * k,
                w: w * k,
                h: h * k,
                top_r: top_r * k,
                bottom_r: bottom_r * k,
                opacity,
                scale: k,
            };
            let mut all = last.get();
            if std::mem::replace(&mut all[i], shape) != shape {
                last.set(all);
                adacik_win::shape_glass(i, shape);
            }
        });
        let shell = moved.clone();
        ui.on_shell_moved(move |x, y, w, h, top_r, bottom_r, opacity| shell(0, x, y, w, h, top_r, bottom_r, opacity));
        ui.on_side_moved(move |i, x, y, w, h, top_r, bottom_r, opacity| moved(i as usize, x, y, w, h, top_r, bottom_r, opacity));
    }
    ui.global::<Digits>().on_at(|s, i| s.chars().nth(i as usize).map_or_else(SharedString::default, |c| slint::format!("{c}")));
    {
        let ctx = ctx.clone();
        ui.on_wheel(move |px| ctx.wheel(px));
    }
    {
        let ctx = ctx.clone();
        ui.on_open_requested(move || {
            if !ctx.open.get() {
                // The screenshot island has its own buttons; a banner may point at a file.
                if ctx.closed_click() {
                    return;
                }
                Ctx::bump(&ctx.hover_gen);
                // A notification on the island opens on the notifications page.
                ctx.open_from_island();
                ctx.open_panel();
            }
        });
    }
    tools::wire(&ctx, &ui);
    weather::wire(&ctx, &ui);
    fx::wire(&ctx, &ui);
    translate::wire(&ctx, &ui);
    lyrics::wire(&ctx, &ui);
    cal::wire(&ctx, &ui);
    prefs::wire(&ctx, &ui);
    notes::wire(&ctx, &ui);
    clips::wire(&ctx, &ui);
    launch::wire(&ctx, &ui);
    start::wire(&ctx, &ui);
    remind::wire(&ctx, &ui);
    smart::wire(&ctx, &ui);
    players::wire(&ctx, &ui);
    song::wire(&ctx, &ui);
    command::wire(&ctx, &ui);
    claude::wire(&ctx, &ui);
    side::wire(&ctx, &ui);
    mixer::wire(&ctx, &ui);
    edit::wire(&ctx, &ui);
    keys::wire(&ctx, &ui);
    shot::wire(&ctx, &ui);
    shelf::wire(&ctx, &ui);
    phone::wire(&ctx, &ui);
    update::wire(&ctx, &ui);
    sysmon::wire(&ctx, &ui);
    ctx.notif_tile();
    ctx.cal_start();
    ctx.rem_start();
    ctx.smart_start();
    // cleanShotTmp, 30 s after start (main.js): our own screenshot copies older than 3 days.
    if let Some(dir) = ctx.state_dir() {
        slint::Timer::single_shot(Duration::from_secs(30), move || adacik_win::clean_shot_tmp(dir));
    }
    {
        let c = ctx.clone();
        ui.on_view_changed(move |v: SharedString| c.on_view_changed(&v));
        let n = ui.global::<Notifs>();
        let c = ctx.clone();
        n.on_toggle(move |i| c.toggle_card(i));
        let c = ctx.clone();
        n.on_remove(move |i| c.remove_card(i));
        let c = ctx.clone();
        n.on_copy(move |i| c.copy_card(i));
        let c = ctx.clone();
        n.on_open_app(move |i| c.open_card_app(i));
        let c = ctx.clone();
        n.on_take_code(move || c.take_code());
        let c = ctx.clone();
        n.on_copy_code(move |i| {
            match c.row_notif(i).and_then(|n| c.quick(&n)) {
                Some(Quick::Code(code)) => {
                    c.own_clip_text(&code);
                    c.toast(say!("Kod kopyalandı", "Code copied"));
                }
                Some(Quick::Call(link)) => {
                    adacik_win::launch(&link);
                }
                None => {}
            }
        });
        let c = ctx.clone();
        n.on_mute(move || c.mute_app());
        let c = ctx.clone();
        n.on_filter(move |a: SharedString| c.filter_app(&a));
        let c = ctx.clone();
        n.on_clear(move || c.clear_notifs());
        let c = ctx.clone();
        n.on_dnd_toggle(move || { c.toggle_dnd(); });
    }
    {
        let ctx = ctx.clone();
        ui.on_close_requested(move || {
            // Esc on the home grid: unpins quietly, then closes (app.js keydown Escape).
            ctx.set_pinned(false, true);
            if ctx.open.get() {
                Ctx::bump(&ctx.hover_gen);
                ctx.close_panel();
            }
        });
    }

    // Hover comes from the window's own enter/leave messages. The window region is clipped to the
    // hover zone, so "cursor inside the window" == "cursor near the island": no cursor polling and
    // no global mouse hook (Electron polled every 33-110 ms for this).
    {
        let ctx = ctx.clone();
        ui.window().on_winit_window_event(move |_, event| {
            use winit::event::WindowEvent;
            match event {
                // Right after the panel closes the window region stays panel-sized until the
                // shell has shrunk (update_region), so entering the window is not yet "near the
                // island". Hover starts only once the cursor is inside the target region; the
                // moves that follow every enter deliver that position.
                WindowEvent::CursorMoved { position, .. } => {
                    let Some(ui) = ctx.ui.upgrade() else { return EventResult::Propagate };
                    let on = |(l, t, r, b): Rect| {
                        let (x, y) = (position.x, position.y);
                        x >= l as f64 && x < r as f64 && y >= t as f64 && y < b as f64
                    };
                    // A bubble is no part of the pill: it does not open the panel. But it keeps
                    // an open one, or the bubble would run from the cursor with its edge.
                    let [a, b, c, d, e] = ctx.side_rects(&ui).map(on);
                    ctx.claude_over(a || b);
                    ctx.timer_over(c || d);
                    let side = a || b || c || d || e;
                    if ctx.hovering.get() {
                        if side && !ctx.open.get() {
                            ctx.pointer_left();
                        }
                        return EventResult::Propagate;
                    }
                    if !on(ctx.target_region(&ui)) && !(side && ctx.open.get()) {
                        return EventResult::Propagate;
                    }
                    ctx.hovering.set(true);
                    // Cancels a pending close; schedules an open (or the near state) if closed.
                    let g = Ctx::bump(&ctx.hover_gen);
                    // ...unless it is a notification or a screenshot: hovering keeps it on
                    // screen instead.
                    if ctx.notif_hover(true) || ctx.shot_hover(true) || ctx.rem_hover() || ctx.smart_hover(true) || ctx.banner_hover(true) {
                        return EventResult::Propagate;
                    }
                    if !ctx.open.get() {
                        let ctx = ctx.clone();
                        slint::Timer::single_shot(OPEN_DELAY, move || {
                            if ctx.hover_gen.get() != g || ctx.open.get() {
                                return;
                            }
                            if ctx.settings.borrow().hover_open {
                                ctx.banner_page();
                                ctx.open_panel();
                            } else {
                                ctx.set_near(true);
                            }
                        });
                    }
                }
                WindowEvent::CursorLeft { .. } => {
                    ctx.claude_over(false);
                    ctx.timer_over(false);
                    ctx.pointer_left();
                }
                WindowEvent::Focused(got) => ctx.bar_focus(*got),
                // Slint would take Windows' scale as it is; ours has the island's size in it.
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    ctx.sys_scale.set(*scale_factor);
                    // Later: winit still resizes the window itself after this event.
                    slint::Timer::single_shot(Duration::ZERO, || {
                        with_ctx(|ctx| {
                            if let Some(ui) = ctx.ui.upgrade() {
                                ctx.rescale(&ui);
                            }
                        });
                    });
                    return EventResult::PreventDefault;
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    // Native styling that winit does not expose has to wait until the HWND exists.
    {
        let ctx = ctx.clone();
        slint::spawn_local(async move {
            let Some(ui) = ctx.ui.upgrade() else { return };
            let Ok(w) = ui.window().winit_window().await else { return };
            let Some(hwnd) = hwnd_of(&w) else { return };
            ctx.hwnd.set(hwnd);
            ctx.sys_scale.set(w.scale_factor());
            adacik_win::make_tool_window(hwnd);
            ctx.update_region();
            if ctx.fs_hidden.get() {
                // A full-screen app was already in front when we started.
                adacik_win::set_shown(hwnd, false);
            }
            // Global shortcuts arrive as WM_HOTKEY through the subclass installed just below.
            adacik_win::on_hotkey(|id| {
                // Runs inside the window procedure: only queue the work (Err: loop shutting down).
                let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.on_hotkey(id)));
            });
            adacik_win::watch_system_settings(hwnd, |wallpaper| {
                // Runs inside the window procedure: only queue the update. Err means the event
                // loop is already shutting down, when there is nothing left to repaint.
                let _ = slint::invoke_from_event_loop(move || {
                    if wallpaper {
                        wall_changed();
                    }
                    // Theme "auto" and accent "windows" follow Windows.
                    with_ctx(|ctx| {
                        if let Some(ui) = ctx.ui.upgrade() {
                            apply_appearance(&ui, &ctx.settings.borrow());
                        }
                    });
                });
            });
            // The subclass above keeps the size.
            ctx.rescale(&ui);
            // The glass needs the window, and the subclass above to follow it.
            GLASS_HWND.set(hwnd);
            apply_appearance(&ui, &ctx.settings.borrow());
            // Files and links dragged onto the island (crate::remind).
            adacik_win::watch_drops(hwnd, |d| {
                // Runs inside the drag: only queue the work (Err: loop shutting down).
                let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.on_drag(d)));
            });
            // Registered against the window, so only now that it exists.
            ctx.hotkeys_sync();
        })
        .map_err(|e| PlatformError::Other(e.to_string()))?;
    }

    let r = ui.run();
    // main.js will-quit `globalShortcut.unregisterAll()`; the window still exists here.
    ctx.hotkeys_off();
    r
}

/// Runs `f` with the UI context. Closures posted through `invoke_from_event_loop` must be `Send`,
/// so they cannot carry the (single-threaded) context and look it up here instead.
fn with_ctx(f: impl FnOnce(&Rc<Ctx>)) {
    if let Some(ctx) = CTX.with(|c| c.borrow().upgrade()) {
        f(&ctx);
    }
}

fn drain_events() {
    // Collected first so that no RefCell borrow is held while the handlers run.
    let mut evs = Vec::new();
    EVENTS.with(|e| {
        if let Some(rx) = e.borrow().as_ref() {
            rx.drain(|ev| evs.push(ev));
        }
    });
    with_ctx(|ctx| {
        for ev in evs {
            ctx.on_event(ev);
        }
    });
}

fn hwnd_of(w: &winit::window::Window) -> Option<adacik_win::Hwnd> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match w.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

thread_local! {
    // Wallpaper accent (main.js `accent:wall`) on the UI thread: None = not read yet,
    // Some(None) = the wallpaper has no vivid colour. Read only while the "wallpaper" mode needs
    // it, dropped when the wallpaper changes; WALL_GEN tells a read of the old picture apart.
    static WALL_ACCENT: Cell<Option<Option<u32>>> = const { Cell::new(None) };
    static WALL_BUSY: Cell<bool> = const { Cell::new(false) };
    static WALL_GEN: Cell<u32> = const { Cell::new(0) };
    // The user just picked "Duvar kağıdı": say so if the wallpaper has no colour (app.js toast).
    static WALL_TOAST: Cell<bool> = const { Cell::new(false) };
}

fn wall_no_color() -> &'static str {
    say!("Duvar kağıdında belirgin bir renk yok, Windows rengi kullanılıyor", "No clear colour in the wallpaper, using the Windows colour")
}

/// The wallpaper changed (SPI_SETDESKWALLPAPER): forget its accent.
fn wall_changed() {
    WALL_GEN.set(WALL_GEN.get().wrapping_add(1));
    WALL_ACCENT.set(None);
}

/// "Duvar kağıdı" was picked in the settings (app.js segment handler).
fn wall_picked(ctx: &Ctx) {
    match WALL_ACCENT.get() {
        Some(None) => ctx.toast(wall_no_color()),
        Some(Some(_)) => {}
        None => WALL_TOAST.set(true),
    }
}

/// Decodes the wallpaper on a short-lived thread (a 4K picture takes a while) and re-applies the
/// appearance with its colour.
fn load_wall_accent() {
    if WALL_BUSY.replace(true) {
        return;
    }
    let generation = WALL_GEN.get();
    std::thread::spawn(move || {
        let c = adacik_win::wallpaper_accent();
        // Err: the event loop is gone, nothing left to colour.
        let _ = slint::invoke_from_event_loop(move || {
            WALL_BUSY.set(false);
            if generation == WALL_GEN.get() {
                WALL_ACCENT.set(Some(c));
            }
            with_ctx(|ctx| {
                let wall_mode = ctx.settings.borrow().accent_mode == "wallpaper";
                if WALL_TOAST.replace(false) && wall_mode && c.is_none() {
                    ctx.toast(wall_no_color());
                }
                if let Some(ui) = ctx.ui.upgrade() {
                    // Reads again if the wallpaper changed meanwhile.
                    apply_appearance(&ui, &ctx.settings.borrow());
                }
            });
        });
    });
}

/// Theme, accent and motion (app.js applyTheme). "auto" follows the Windows app mode, accent mode
/// "windows" the Windows accent colour, "wallpaper" the wallpaper's colour (the Windows one while
/// it is being read or when the wallpaper has none).
fn apply_appearance(ui: &Island, s: &Settings) {
    let theme = ui.global::<Theme>();
    let dark = match s.theme.as_str() {
        "dark" => true,
        "light" => false,
        _ => !adacik_win::apps_use_light_theme(),
    };
    theme.set_dark(dark);
    let windows = || adacik_win::accent_color().unwrap_or(FALLBACK_ACCENT);
    let rgb = match s.accent_mode.as_str() {
        "custom" => parse_hex(&s.accent).unwrap_or(FALLBACK_ACCENT),
        "wallpaper" => match WALL_ACCENT.get() {
            Some(c) => c.unwrap_or_else(windows),
            None => {
                load_wall_accent();
                windows()
            }
        },
        _ => windows(),
    };
    theme.set_springy(s.motion_style != "calm");
    theme.set_speed(look::speed_factor(&s.motion_speed));
    theme.set_font(s.font.as_str().into());
    // before the glass, which is told the outlines again when it gets its colours
    theme.set_round(f32::from(s.corners.min(100)) / 100.0);
    theme.set_shadow(f32::from(s.shadows.min(100)) / 100.0);
    theme.set_border(look::BORDERS.iter().position(|b| *b == s.border).unwrap_or(1) as i32);
    let media = ui.global::<Media>();
    media.set_marquee(s.marquee);
    media.set_edge(s.song_line);
    media.set_album_colour(s.album_colour);
    // Dithered panel background in the accent's hue. Opaque: at 96-97 % (style.css) whatever window
    // lay behind the island showed through the dark panel and its see-through tiles as faint
    // ghost layers.
    let (top, bottom) = accent::panel_tint(rgb, dark);
    let color = |c: u32| Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let px = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255];
    theme.set_panel_1(color(top));
    theme.set_panel_2(color(bottom));
    if GLASS_HWND.get() != 0 {
        let tint = (s.glass != "solid").then(|| look::glass_tint(s.transparency, dark));
        glass_sync(ui, tint, s);
    }
    // The strip is only made (and kept) where there is no glass.
    theme.set_panel_bg(if theme.get_glass() {
        slint::Image::default()
    } else {
        rgba_image(glow::panel_strip(px(top), px(bottom)))
    });
    let rgb = accent::for_theme(rgb, dark);
    theme.set_accent(color(rgb));
    theme.set_on_accent(color(accent::on(rgb)));
    theme.set_ink(color(accent::ink(rgb, dark)));
    theme.set_reduce_motion(!adacik_win::animations_enabled());
}

thread_local! {
    // The island's window once it exists; the glass is attached to it.
    static GLASS_HWND: Cell<adacik_win::Hwnd> = const { Cell::new(0) };
}

/// Attaches, recolours or drops the glass (`tint` as `look::glass_tint` gives it, none = a solid
/// panel), following Windows' "Transparency effects".
fn glass_sync(ui: &Island, tint: Option<f32>, s: &Settings) {
    let theme = ui.global::<Theme>();
    let want = tint.is_some()
        && GLASS_HWND.get() != 0
        && adacik_win::transparency_enabled()
        && std::env::var_os("ADACIK_TEST_GLASS").is_none_or(|v| v != "0");
    if want != theme.get_glass() {
        if want {
            theme.set_glass(adacik_win::attach_glass(GLASS_HWND.get()));
        } else {
            adacik_win::drop_glass();
            theme.set_glass(false);
            // `on_shell_moved` only passes changes on: it has to forget what this glass was told,
            // or the next one would never hear of a shell that stood still and stay invisible.
            ui.invoke_tell_shell();
        }
    }
    if let Some(strength) = tint.filter(|_| theme.get_glass()) {
        let hex = |c: Color| (c.red() as u32) << 16 | (c.green() as u32) << 8 | c.blue() as u32;
        adacik_win::look_glass(adacik_win::GlassLook {
            wallpaper: s.glass == "wallpaper",
            shadow: theme.get_shadow(),
            rim: look::border(&s.border, theme.get_dark()),
            top: hex(theme.get_panel_1()),
            bottom: hex(theme.get_panel_2()),
            strength,
            dark: theme.get_dark(),
        });
        ui.invoke_tell_shell();
    }
}

/// Our page a notification opens (`to`, app.js `go(n.to)`) and its title. Only pages that exist
/// here.
fn notif_page(to: &str) -> Option<(&'static str, &'static str)> {
    match to {
        "calendar" => Some(("calendar", say!("Takvim", "Calendar"))),
        "phone" => Some(("phone", say!("Telefon bağlantısı", "Phone link"))),
        _ => None,
    }
}

/// Icon path (24 px viewbox, app.js ICON `phone` / `cal`) for `notif::glyph(to)`; "" = letter.
fn glyph_path(to: &str) -> &'static str {
    match notif::glyph(to) {
        "phone" => "M8.5 2h7A2.5 2.5 0 0 1 18 4.5v15a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 19.5v-15A2.5 2.5 0 0 1 8.5 2zM11 18h2",
        "cal" => "M8 2v4M16 2v4M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM3 10h18",
        _ => "",
    }
}

/// Where the media tile's shade starts and where it is full (shares of the tile's logical
/// height `h`): above the text block of the big design (two title lines, artist, buttons and
/// paddings: 98 px), the whole tile for the wide one, whose text fills its height.
fn tile_shade(h: f32, big: bool) -> (f32, f32) {
    if !big || h <= 0.0 {
        return (0.0, 0.0);
    }
    let to = ((h - 98.0) / h).max(0.0);
    ((to - 0.3).max(0.0), to)
}

/// A straight-alpha RGBA buffer as a Slint image.
fn rgba_image(p: glow::Pixels) -> slint::Image {
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h);
    slint::Image::from_rgba8(px)
}

/// "#rrggbb" (or "#rgb") -> 0xRRGGBB.
fn parse_hex(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("#f08a24"), Some(0xf08a24));
        assert_eq!(parse_hex("#fff"), Some(0xffffff));
        assert_eq!(parse_hex("f08a24"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn region_union() {
        assert_eq!(union((0, 0, 0, 0), (10, 0, 20, 5)), (10, 0, 20, 5));
        assert_eq!(union((10, 0, 20, 5), (0, 0, 15, 30)), (0, 0, 20, 30));
    }
}
