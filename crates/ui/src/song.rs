//! Finding a song and playing it in Spotify (not in Electron; the user chose looks "B" and "D"):
//! the search beside the player on the media page, and the same search as a bar of its own on
//! Ctrl+Alt+S. What plays next is the third list, in the search's place on the media page (look "A").
//! All of it exists only once the user has connected Spotify on its settings page.
//!
//! The requests are `adacik_net::spotify`'s; this module keeps the page state. Results and covers
//! are dropped when the page closes.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::Patch;
use adacik_core::spotify::{self, Fault, Link, News, Track};
use adacik_net::spotify::{Spotify, Tools};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::shot::{ActTarget, Tint, icon};
use crate::{Ctx, Island, Song, SongRow, with_ctx};
use adacik_core::say;

/// A request after this pause in typing: every one counts against the user's own quota.
const TYPE_PAUSE: Duration = Duration::from_millis(400);
/// Spotify's own servers hear of a new song a little after its program shows it.
const QUEUE_LAG: Duration = Duration::from_millis(1200);
/// `Song.panel` while what plays next stands beside the player.
const QUEUE: i32 = 2;
/// Nobody signs in for longer than this; the listener does not wait on.
const LOGIN_MAX: Duration = Duration::from_secs(300);
/// Cover side and corner in a row, logical px.
const COVER: f32 = 34.0;
const COVER_R: f32 = 8.0;
/// The bar: 12 px around the field, then rows with a gap above; more rows scroll.
const BAR_H: f64 = 18.0 + 34.0;
const BAR_W: f64 = 440.0;
const ROW_H: f64 = 46.0;
const BAR_ROWS: usize = 6;
/// Spotify's own page for registering an app.
const DEV_PAGE: &str = "https://developer.spotify.com/dashboard/create";

pub(crate) struct SongState {
    net: Spotify,
    linked: bool,
    /// The user's client ID, to ask for a further permission.
    client: String,
    query: String,
    seq: u32,
    found: Vec<Track>,
    sel: usize,
    covers: HashMap<String, slint::Image>,
    model: Rc<VecModel<SongRow>>,
    timer: slint::Timer,
    login_timer: slint::Timer,
}

impl SongState {
    pub(crate) fn new(link: Option<Link>, tx: adacik_core::event::EventSender) -> SongState {
        let tools = Tools { open: adacik_win::launch, decode: adacik_win::decode_square };
        SongState {
            net: Spotify::new(tx, tools, link.as_ref()),
            linked: link.is_some(),
            client: link.as_ref().map(|l| l.client.clone()).unwrap_or_default(),
            query: String::new(),
            seq: 0,
            found: Vec::new(),
            sel: 0,
            covers: HashMap::new(),
            model: Rc::default(),
            timer: slint::Timer::default(),
            login_timer: slint::Timer::default(),
        }
    }
}

impl Ctx {
    pub(crate) fn song_linked(&self) -> bool {
        self.song.borrow().linked
    }

    /// The media page's search or queue is open (it takes the lyrics' place).
    pub(crate) fn song_on(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| ui.global::<Song>().get_on())
    }

    /// Height of the bar's panel for what it shows.
    pub(crate) fn song_bar_size(&self) -> (f64, f64) {
        let st = self.song.borrow();
        let note = self.ui.upgrade().is_some_and(|ui| !ui.global::<Song>().get_note().is_empty());
        let rows = match st.found.len().min(BAR_ROWS) {
            0 if note => 1,
            n => n,
        };
        (BAR_W, BAR_H + if rows > 0 { 8.0 + rows as f64 * ROW_H } else { 0.0 })
    }

    pub(crate) fn song_leave(&self, ui: &Island) {
        {
            let mut st = self.song.borrow_mut();
            st.timer.stop();
            st.seq = st.seq.wrapping_add(1);
            st.query.clear();
            st.found = Vec::new();
            st.covers = HashMap::new();
            st.model.set_vec(Vec::new());
        }
        let g = ui.global::<Song>();
        g.set_panel(0);
        g.set_again(false);
        g.set_busy(false);
        g.set_note(SharedString::new());
        // Away from the settings page nobody sees the sign-in go on, but it does: the browser is
        // in front then. Only its own button and the time limit end it.
    }

    /// Ctrl+Alt+S: the bar, or away with it.
    pub(crate) fn song_bar(self: &Rc<Self>) {
        self.bar("song", say!("Şarkı ara", "Search songs"));
    }

    fn song_panel(&self) -> i32 {
        self.ui.upgrade().map_or(0, |ui| ui.global::<Song>().get_panel())
    }

    /// The media page's search and queue buttons.
    fn song_toggle(&self, panel: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let to = if self.song_panel() == panel { 0 } else { panel };
        self.song_leave(&ui);
        ui.global::<Song>().set_panel(to);
        self.apply_view_size(&ui);
        if to == QUEUE {
            self.song_upcoming();
        }
    }

    fn song_upcoming(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Song>().set_busy(true);
        let mut st = self.song.borrow_mut();
        st.seq = st.seq.wrapping_add(1);
        st.net.upcoming(st.seq);
    }

    /// The next song has begun: it is no longer one of those to come.
    pub(crate) fn song_moved_on(&self) {
        if self.song_panel() == QUEUE {
            self.song.borrow().timer.start(slint::TimerMode::SingleShot, QUEUE_LAG, || {
                with_ctx(|ctx| ctx.song_upcoming());
            });
        }
    }

    fn song_edited(&self, q: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let q = q.trim();
        {
            let mut st = self.song.borrow_mut();
            if st.query == q {
                return;
            }
            st.query = q.to_string();
            // Whatever is still on its way belongs to the old text.
            st.seq = st.seq.wrapping_add(1);
            st.timer.stop();
        }
        if q.chars().count() < spotify::MIN_QUERY {
            self.song.borrow_mut().found = Vec::new();
            ui.global::<Song>().set_busy(false);
            return self.song_paint(&ui, "");
        }
        self.song.borrow().timer.start(slint::TimerMode::SingleShot, TYPE_PAUSE, || {
            with_ctx(|ctx| ctx.song_search());
        });
    }

    fn song_search(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Song>().set_busy(true);
        let st = self.song.borrow();
        st.timer.stop();
        st.net.search(st.seq, st.query.clone());
    }

    fn song_paint(&self, ui: &Island, note: &str) {
        {
            let mut st = self.song.borrow_mut();
            st.sel = 0;
            let rows: Vec<SongRow> = st
                .found
                .iter()
                .map(|t| {
                    let cover = st.covers.get(&t.cover);
                    SongRow {
                        name: t.name.as_str().into(),
                        by: t.by.as_str().into(),
                        len: spotify::length(t.ms).into(),
                        has_cover: cover.is_some(),
                        cover: cover.cloned().unwrap_or_default(),
                    }
                })
                .collect();
            st.model.set_vec(rows);
        }
        let g = ui.global::<Song>();
        g.set_sel(0);
        g.set_note(note.into());
        if ui.get_view() == "song" {
            self.apply_view_size(ui);
        }
    }

    pub(crate) fn on_spotify(self: &Rc<Self>, n: News) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Song>();
        match n {
            News::Linked(l) => {
                {
                    let mut st = self.song.borrow_mut();
                    st.linked = true;
                    st.client = l.client.clone();
                    st.login_timer.stop();
                }
                self.save(Patch::Set { key: spotify::KEY.into(), value: l.value() });
                self.hotkeys_sync();
                self.song_state(&ui, false, "");
                self.banner(icon::CHECK, Tint::Ok, say!("Spotify bağlandı", "Spotify is connected"), say!("Ctrl+Alt+S ile şarkı ara", "Search songs with Ctrl+Alt+S"), ActTarget::None, 4000);
                if self.song_panel() == QUEUE {
                    g.set_again(false);
                    self.song_upcoming();
                }
            }
            News::NotLinked(why) => {
                self.song.borrow().login_timer.stop();
                self.song_state(&ui, false, why);
            }
            // One that was on its way when the user disconnected is not kept.
            News::Token(_) if !self.song.borrow().linked => {}
            News::Token(token) => self.save(Patch::MapInsert {
                map: spotify::KEY.into(),
                key: "token".into(),
                value: token.into(),
            }),
            News::Found { seq, result } => {
                if seq != self.song.borrow().seq {
                    return;
                }
                g.set_busy(false);
                let queue = self.song_panel() == QUEUE;
                g.set_again(queue && matches!(result, Err(Fault::Scope | Fault::Login)));
                let note = match result {
                    Ok(t) => {
                        let none = t.is_empty();
                        self.song.borrow_mut().found = t;
                        match (none, queue) {
                            (false, _) => "",
                            (true, true) => say!("Sırada şarkı yok", "Nothing up next"),
                            (true, false) => say!("Şarkı bulunamadı", "No songs found"),
                        }
                    }
                    Err(f) => {
                        self.song.borrow_mut().found = Vec::new();
                        f.text()
                    }
                };
                self.song_paint(&ui, note);
                let st = self.song.borrow();
                let mut miss: Vec<String> = Vec::new();
                for t in &st.found {
                    if !t.cover.is_empty() && !st.covers.contains_key(&t.cover) && !miss.contains(&t.cover) {
                        miss.push(t.cover.clone());
                    }
                }
                if !miss.is_empty() {
                    st.net.covers(seq, miss, crate::art::side(COVER, ui.window().scale_factor()));
                }
            }
            News::Cover { url, image } => {
                let mut st = self.song.borrow_mut();
                let r = COVER_R * ui.window().scale_factor();
                let Some(p) = crate::art::rounded(&image.rgba, image.w, image.w, r) else { return };
                let image = crate::rgba_image(p);
                let mut used = false;
                for (i, t) in st.found.iter().enumerate().filter(|(_, t)| t.cover == url) {
                    used = true;
                    if let Some(row) = st.model.row_data(i) {
                        st.model.set_row_data(i, SongRow { cover: image.clone(), has_cover: true, by: t.by.as_str().into(), ..row });
                    }
                }
                // One of a page that is gone by now is not kept.
                if used {
                    st.covers.insert(url, image);
                }
            }
            News::Page(uri) if self.open.get() => self.start_open(&uri),
            News::Page(uri) => adacik_win::launch(&uri),
            News::Starting => {
                self.song_say(say!("Spotify açılıyor", "Opening Spotify"), Tint::Plain, 6000);
            }
            News::Played(Ok(())) => {}
            News::Queued(Ok(())) => self.song_say(say!("Sıraya eklendi", "Added to the queue"), Tint::Ok, 1800),
            News::Played(Err(f)) | News::Queued(Err(f)) => self.song_say(f.text(), Tint::Err, 4000),
        }
    }

    /// The page of the song that plays, in the Spotify app.
    pub(crate) fn song_page(&self, title: String, by: String) {
        self.song.borrow().net.page(title, by);
    }

    /// Under the open panel, or on the closed island.
    fn song_say(&self, text: &str, tint: Tint, ms: u64) {
        if self.open.get() {
            return self.toast(text);
        }
        let ic = if matches!(tint, Tint::Ok) { icon::CHECK } else { icon::SONG };
        self.banner(ic, tint, "Spotify", text, ActTarget::None, ms);
    }

    /// Enter, or a click on row `i` (-1: the chosen one).
    fn song_run(self: &Rc<Self>, i: i32, queue: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let st = self.song.borrow();
            // Enter before the pause is over: search now.
            if st.found.is_empty() && st.timer.running() {
                drop(st);
                return self.song_search();
            }
            let i = usize::try_from(i).unwrap_or(st.sel);
            let Some(t) = st.found.get(i) else { return };
            if queue {
                return st.net.queue(t.uri.clone());
            }
            st.net.play(t.clone());
        }
        if ui.get_view() == "song" {
            self.bar_close();
        }
    }

    fn song_step(&self, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut st = self.song.borrow_mut();
        let last = st.found.len().saturating_sub(1);
        st.sel = st.sel.saturating_add_signed(by as isize).min(last);
        ui.global::<Song>().set_sel(st.sel as i32);
    }

    // ---------- the settings page ----------

    fn song_state(&self, ui: &Island, busy: bool, note: &str) {
        if ui.get_view() == "spotify" {
            self.apply_view_size(ui);
        }
        let g = ui.global::<Song>();
        g.set_linked(self.song.borrow().linked);
        g.set_linking(busy);
        g.set_link_note(note.into());
    }

    fn song_link(&self, id: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(id) = spotify::client_id(id) else {
            return self.song_state(&ui, false, say!("Client ID 32 harf ve rakamdan oluşur", "The Client ID is 32 letters and digits"));
        };
        let st = self.song.borrow();
        st.net.login(id);
        st.login_timer.start(slint::TimerMode::SingleShot, LOGIN_MAX, || {
            with_ctx(|ctx| ctx.song.borrow().net.cancel());
        });
        drop(st);
        self.song_state(&ui, true, say!("Tarayıcıda açılan sayfada izin ver", "Allow it on the page in your browser"));
    }

    fn song_unlink(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut st = self.song.borrow_mut();
            st.linked = false;
            st.net.forget();
        }
        self.save(Patch::Set { key: spotify::KEY.into(), value: serde_json::Value::Null });
        self.hotkeys_sync();
        self.song_state(&ui, false, "");
    }
}

/// Connects the `Song` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Song>();
    g.set_linked(ctx.song_linked());
    g.set_address(spotify::REDIRECT.into());
    g.set_rows(ModelRc::from(ctx.song.borrow().model.clone()));
    let c = ctx.clone();
    g.on_toggle(move |panel| c.song_toggle(panel));
    let c = ctx.clone();
    g.on_allow(move || {
        let id = c.song.borrow().client.clone();
        c.song_link(&id);
    });
    let c = ctx.clone();
    g.on_edited(move |q: SharedString| c.song_edited(&q));
    let c = ctx.clone();
    g.on_step(move |by| c.song_step(by));
    let c = ctx.clone();
    g.on_play(move |i| c.song_run(i, false));
    let c = ctx.clone();
    g.on_queue(move |i| c.song_run(i, true));
    let c = ctx.clone();
    g.on_close(move || c.bar_close());
    let c = ctx.clone();
    g.on_link(move |id: SharedString| c.song_link(&id));
    let c = ctx.clone();
    g.on_cancel(move || c.song.borrow().net.cancel());
    let c = ctx.clone();
    g.on_unlink(move || c.song_unlink());
    g.on_dev_page(|| adacik_win::launch(DEV_PAGE));
    let c = ctx.clone();
    g.on_copy_address(move || {
        c.own_clip_text(spotify::REDIRECT);
        c.toast(say!("Adres kopyalandı", "Address copied"));
    });
}
