//! Reminders: a link or a file dropped on the island comes back at a chosen time (not in
//! Electron; the user chose the look: card "C", waiting card "C", page "B").
//!
//! * `remcard`, the card a drop opens (and a row of the page): name, note, time;
//! * the closed island's card for what is due (`closed::Mode::Remind`), there until answered;
//! * `remind`, the page: day by day.
//!
//! One single-shot timer waits for the next reminder; nothing polls. What became due while the PC
//! slept or was off is found by the check at start and when the screen comes back.

use std::rc::Rc;
use std::time::Duration;

use adacik_core::event::Patch;
use adacik_core::remind::{self, Clock, Item, Row};
use adacik_win::Drag;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::shot::{ActTarget, Tint, icon};
use crate::{Ctx, Island, Rem, RemRow, Shelf, now_ms, with_ctx};
use adacik_core::{say, sayf};

const CARD: &str = "remcard";
const PAGE: &str = "remind";

/// What the card is about, until it is saved or put away.
struct Draft {
    /// The reminder being changed; `None`: a new one.
    id: Option<i64>,
    target: String,
    name: String,
    at: i64,
    /// The time typed in the field, once it is one.
    typed: Option<i64>,
}

pub(crate) struct RemState {
    /// Sorted by time.
    list: Vec<Item>,
    draft: Option<Draft>,
    timer: slint::Timer,
    /// How many are due (they are at the front of the list).
    due: usize,
    /// The last check: only what came due after it is news.
    checked: i64,
}

impl RemState {
    pub(crate) fn new(list: Vec<Item>) -> RemState {
        RemState { list, draft: None, timer: slint::Timer::default(), due: 0, checked: 0 }
    }
}

pub(crate) fn clock() -> Clock {
    let now = now_ms();
    Clock { now, off: crate::cal::off_min(now) }
}

fn offers(c: Clock) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(remind::presets(c).iter().map(|p| SharedString::from(p.0)).collect::<Vec<_>>()))
}

fn free_id(list: &[Item]) -> i64 {
    let mut id = now_ms();
    while list.iter().any(|x| x.id == id) {
        id += 1;
    }
    id
}

/// The small line under a name.
fn sub_of(it: &Item) -> String {
    if it.note.is_empty() { remind::place(&it.target) } else { it.note.clone() }
}

/// `when` and the small line, if there is one.
fn with_sub(when: String, it: &Item) -> String {
    let sub = sub_of(it);
    if sub.is_empty() { when } else { format!("{when} · {sub}") }
}

impl Ctx {
    /// Something is held over the island, or a card is open whose link or file would be lost if
    /// the panel just closed.
    pub(crate) fn rem_pending(&self) -> bool {
        self.dragged_over()
            || self.rem.borrow().draft.as_ref().is_some_and(|d| d.id.is_none())
    }

    fn rem_save(&self) {
        {
            let mut st = self.rem.borrow_mut();
            remind::sort(&mut st.list);
            self.save(Patch::Set { key: remind::KEY.into(), value: remind::to_value(&st.list) });
        }
        self.rem_check();
    }

    /// What is due goes on the island, and the timer is set for the next one.
    pub(crate) fn rem_check(&self) {
        let c = clock();
        let (n, news) = {
            let mut st = self.rem.borrow_mut();
            let (n, next) = remind::due(&st.list, c.now);
            match next {
                Some(at) => {
                    let wait = Duration::from_millis((at - c.now).max(50) as u64);
                    st.timer.start(slint::TimerMode::SingleShot, wait, || with_ctx(|ctx| ctx.rem_check()));
                }
                None => st.timer.stop(),
            }
            let news = st.list[..n].iter().rev().find(|i| i.at > st.checked).map(|i| i.name.clone());
            (st.due, st.checked) = (n, c.now);
            (n, news)
        };
        let Some(ui) = self.ui.upgrade() else { return };
        self.rem_paint_due(&ui, c);
        let was = std::mem::replace(&mut self.closed.borrow_mut().remind, n > 0);
        if was != (n > 0) {
            self.refresh_closed();
        }
        // With the panel open the card is not on screen yet.
        if let Some(name) = news.filter(|_| self.open.get()) {
            self.toast(&sayf!("Hatırlatma: {name}", "Reminder: {name}"));
        }
        self.rem_paint_page(&ui);
    }

    fn rem_paint_due(&self, ui: &Island, c: Clock) {
        let st = self.rem.borrow();
        let g = ui.global::<Rem>();
        // Nothing due: the card is on its way out and keeps its text.
        let Some(it) = st.list.first().filter(|_| st.due > 0) else { return };
        g.set_due_name(it.name.as_str().into());
        g.set_due_link(remind::is_link(&it.target));
        g.set_due_plain(it.target.is_empty());
        // On time needs no words; late says when it was meant for.
        let late = c.now - it.at >= 5 * 60_000;
        let sub = if late { with_sub(remind::when_name(it.at, c), it) } else { sub_of(it) };
        g.set_due_sub(sub.into());
        g.set_due_more(st.due as i32 - 1);
        g.set_snoozing(false);
    }

    fn rem_paint_page(&self, ui: &Island) {
        if !ui.get_mounted() || ui.get_view() != PAGE {
            return;
        }
        let c = clock();
        let st = self.rem.borrow();
        let rows: Vec<RemRow> = remind::rows(&st.list, c)
            .into_iter()
            .map(|r| match r {
                Row::Day(d) => RemRow { head: true, name: d.into(), ..Default::default() },
                Row::Item(i, due) => {
                    let it = &st.list[i];
                    RemRow {
                        head: false,
                        name: it.name.as_str().into(),
                        sub: if due { with_sub(remind::day_name(it.at, c), it) } else { sub_of(it) }.into(),
                        time: remind::time_name(it.at, c).into(),
                        lit: due || c.split(it.at).0 == c.today(),
                        i: i as i32,
                    }
                }
            })
            .collect();
        let g = ui.global::<Rem>();
        g.set_offers(offers(c));
        g.set_rows(ModelRc::new(VecModel::from(rows)));
    }

    pub(crate) fn rem_enter(&self, ui: &Island) {
        self.rem_paint_page(ui);
    }

    /// The page went. A card left without an answer: its file goes to the shelf, so it is not
    /// lost; a link was put away on purpose (the panel does not close by itself under it).
    pub(crate) fn rem_leave(&self, ui: &Island) {
        let view = ui.get_view();
        if view != PAGE {
            ui.global::<Rem>().set_rows(ModelRc::default());
        }
        if view == CARD {
            return;
        }
        let g = ui.global::<Rem>();
        g.set_over(false);
        g.set_has_draft(false);
        let d = self.rem.borrow_mut().draft.take();
        if let Some(d) = d.filter(|d| d.id.is_none() && !d.target.is_empty() && !remind::is_link(&d.target)) {
            self.shelf_add(&[d.target]);
        }
    }

    // ---------- the card ----------

    fn rem_card(&self, ui: &Island, d: Draft, note: &str) {
        let c = clock();
        let g = ui.global::<Rem>();
        g.set_over(false);
        g.set_name(if d.name.is_empty() { say!("Yeni hatırlatma", "New reminder") } else { &d.name }.into());
        g.set_place(remind::place(&d.target).into());
        g.set_link(remind::is_link(&d.target));
        g.set_plain(d.target.is_empty());
        g.set_editing(d.id.is_some());
        g.set_when(remind::when_name(d.at, c).into());
        g.set_offers(offers(c));
        g.set_picking(false);
        g.set_note(note.into());
        g.set_has_draft(true);
        self.rem.borrow_mut().draft = Some(d);
        if ui.get_view() != CARD {
            ui.set_view_title(say!("Hatırlat", "Remind me").into());
            ui.set_view(CARD.into());
        }
    }

    pub(crate) fn rem_new(&self, target: &str, title: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let at = remind::presets(clock())[1].1;
        let d = Draft { id: None, target: target.into(), name: remind::name_of(target, title), at, typed: None };
        self.rem_card(&ui, d, "");
    }

    /// A card for typed words, at one of the offered times. They go into its line, where a link
    /// or a path is still seen as one (`rem_done`).
    fn rem_plain(&self, i: usize, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(&(_, at)) = remind::presets(clock()).get(i) else { return };
        self.rem_card(&ui, Draft { id: None, target: String::new(), name: String::new(), at, typed: None }, text.trim());
    }

    fn rem_edit(&self, i: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(it) = usize::try_from(i).ok().and_then(|i| self.rem.borrow().list.get(i).cloned()) else { return };
        let d = Draft { id: Some(it.id), target: it.target, name: it.name, at: it.at, typed: None };
        self.rem_card(&ui, d, &it.note);
    }

    fn rem_set_time(&self, at: i64) {
        let Some(ui) = self.ui.upgrade() else { return };
        if let Some(d) = &mut self.rem.borrow_mut().draft {
            (d.at, d.typed) = (at, None);
        }
        let g = ui.global::<Rem>();
        g.set_when(remind::when_name(at, clock()).into());
        g.set_picking(false);
    }

    /// The time field changed: what it means, or "" while it is not a time.
    fn rem_typed(&self, text: &str) -> SharedString {
        let c = clock();
        let at = remind::typed(text, c);
        if let Some(d) = &mut self.rem.borrow_mut().draft {
            d.typed = at;
        }
        at.map(|at| remind::when_name(at, c)).unwrap_or_default().into()
    }

    /// Enter in the time field.
    fn rem_typed_ok(&self) {
        let at = self.rem.borrow().draft.as_ref().and_then(|d| d.typed);
        match at {
            Some(at) => self.rem_set_time(at),
            None => self.toast(say!("Zamanı şöyle yaz: cuma 18:30 ya da 20 dk", "Write the time like this: friday 6:30 pm or 20 min")),
        }
    }

    /// "Hatırlat" / "Kaydet".
    fn rem_done(self: &Rc<Self>, note: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let unsaid = |d: &Draft| d.name.is_empty() && note.trim().is_empty();
        if self.rem.borrow().draft.as_ref().is_some_and(unsaid) {
            return self.toast(say!("Neyi hatırlatacağımı yaz", "Write what to remind you of"));
        }
        let Some(mut d) = self.rem.borrow_mut().draft.take() else { return };
        // A time typed but not confirmed with Enter counts too.
        let at = d.typed.unwrap_or(d.at);
        let mut note = note.trim().to_string();
        let plain = d.name.is_empty();
        if plain {
            // A pasted link opens like one dropped on the island.
            d.target = remind::target_of(&note).unwrap_or_default();
            d.name = remind::name_of(&d.target, &note);
            note.clear();
        }
        {
            let list = &mut self.rem.borrow_mut().list;
            match d.id {
                Some(id) => {
                    if let Some(it) = list.iter_mut().find(|x| x.id == id) {
                        (it.at, it.note) = (at, note);
                    }
                }
                None => list.push(Item { id: free_id(list), target: d.target, name: d.name.clone(), note, at }),
            }
        }
        self.rem_save();
        let when = remind::when_name(at, clock());
        if d.id.is_some() || plain {
            self.rem_go(&ui, PAGE, say!("Hatırlatmalar", "Reminders"));
        } else if self.held_open() {
            self.rem_go(&ui, "", "");
            self.toast(&sayf!("{when} için hatırlatılacak", "Reminder set: {when}"));
        } else {
            Ctx::bump(&self.hover_gen);
            self.close_panel();
            self.banner(icon::BELL, Tint::Accent, &when, say!("için hatırlatma kuruldu", "reminder set"), ActTarget::Page(PAGE, say!("Hatırlatmalar", "Reminders")), 2800);
        }
    }

    /// A new one from typed words (crate::command): something to say, or a link or path to open.
    /// Returns its time in words.
    pub(crate) fn rem_add(&self, at: i64, name: &str) -> String {
        let target = remind::target_of(name).unwrap_or_default();
        let name = remind::name_of(&target, name);
        {
            let list = &mut self.rem.borrow_mut().list;
            list.push(Item { id: free_id(list), target, name, note: String::new(), at });
        }
        self.rem_save();
        remind::when_name(at, clock())
    }

    /// The card's other button: "Rafa koy" (new file), "Vazgeç" (new link), "Sil" (saved one).
    fn rem_other(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let Some(d) = self.rem.borrow_mut().draft.take() else { return };
        match d.id {
            Some(id) => {
                self.rem.borrow_mut().list.retain(|x| x.id != id);
                self.rem_save();
                self.rem_go(&ui, PAGE, say!("Hatırlatmalar", "Reminders"));
            }
            None if d.target.is_empty() => self.rem_go(&ui, PAGE, say!("Hatırlatmalar", "Reminders")),
            None if remind::is_link(&d.target) => self.rem_go(&ui, "", ""),
            None => {
                self.shelf_add(&[d.target]);
                self.rem_go(&ui, "shelf", say!("Dosya rafı", "File shelf"));
            }
        }
    }

    fn rem_go(&self, ui: &Island, view: &str, title: &str) {
        ui.set_view_title(title.into());
        ui.set_view(view.into());
    }

    /// The page's field. True when it should be cleared.
    fn rem_paste(&self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        match remind::target_of(text) {
            Some(t) => self.rem_new(&t, ""),
            None => self.rem_plain(0, text),
        }
        true
    }

    // ---------- due ----------

    /// The cursor is on the due card: its buttons are meant, not the panel. True when taken.
    pub(crate) fn rem_hover(&self) -> bool {
        !self.open.get()
            && adacik_core::closed::mode(&self.closed.borrow(), &self.settings.borrow())
                == adacik_core::closed::Mode::Remind
    }

    /// The due card's buttons.
    fn rem_act(&self, a: &str) {
        let Some(it) = ({
            let st = self.rem.borrow();
            st.list.first().filter(|_| st.due > 0).cloned()
        }) else {
            return;
        };
        match a {
            "open" if remind::is_link(&it.target) => {
                adacik_win::launch(&it.target);
                self.rem_drop(it.id);
            }
            "open" => {
                // Off the UI thread: a drive that is away can take seconds to say so.
                let run = move || {
                    let there = std::path::Path::new(&it.target).exists();
                    if there {
                        adacik_win::launch(&it.target);
                    }
                    // Err only when the event loop is gone.
                    let _ = slint::invoke_from_event_loop(move || with_ctx(|ctx| ctx.rem_opened(it.id, there)));
                };
                // Err only when the thread cannot start; the card stays then.
                let _ = std::thread::Builder::new().name("adacik-remind".into()).stack_size(256 * 1024).spawn(run);
            }
            "done" => self.rem_drop(it.id),
            _ => {
                let Some(i) = ["s0", "s1", "s2"].iter().position(|s| *s == a) else { return };
                if let Some(x) = self.rem.borrow_mut().list.iter_mut().find(|x| x.id == it.id) {
                    x.at = remind::snooze(clock(), i);
                }
                self.rem_save();
            }
        }
    }

    fn rem_opened(&self, id: i64, there: bool) {
        if there {
            self.rem_drop(id);
        } else if let Some(ui) = self.ui.upgrade() {
            ui.global::<Rem>().set_due_sub(say!("Dosya bulunamadı: taşınmış ya da silinmiş", "File not found: moved or deleted").into());
        }
    }

    fn rem_drop(&self, id: i64) {
        self.rem.borrow_mut().list.retain(|x| x.id != id);
        self.rem_save();
    }

    // ---------- drags ----------

    /// `dragenter`: the panel opens on the card; a file also stays on a page that takes files.
    fn drag_over(&self, files: bool) {
        if !self.drag_begin() || self.edit_on.get() {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        match ui.get_view().as_str() {
            // The phone page takes drops of its own (app.js: `['shelf', 'launch', 'phone']`).
            "phone" if files => ui.global::<crate::PhoneLink>().set_over(true),
            "shelf" | "launch" if files => ui.global::<Shelf>().set_over(true),
            v => {
                ui.global::<Rem>().set_over(true);
                if v != CARD {
                    self.rem_go(&ui, CARD, say!("Hatırlat", "Remind me"));
                }
            }
        }
        if !self.open.get() {
            Ctx::bump(&self.hover_gen);
            self.open_panel();
        }
    }

    fn drag_left(self: &Rc<Self>) {
        if !self.drag_end() {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Shelf>().set_over(false);
            ui.global::<crate::PhoneLink>().set_over(false);
            ui.global::<Rem>().set_over(false);
            // An empty card has nothing to show; when the panel is about to close it goes anyway.
            if self.held_open() && ui.get_view() == CARD && self.rem.borrow().draft.is_none() {
                self.rem_go(&ui, "", "");
            }
        }
        // No mouse messages arrive during a drag, so the usual leave never came: close like it
        // would have unless the cursor is back.
        self.leave_later();
    }

    fn drag_files(&self, paths: Vec<String>) {
        if !self.drag_end() {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Shelf>().set_over(false);
        ui.global::<Rem>().set_over(false);
        if !self.open.get() || !ui.get_mounted() || self.edit_on.get() {
            return;
        }
        match (ui.get_view().as_str(), paths.as_slice()) {
            ("phone", _) => self.phone_drop(&ui, &paths),
            ("shelf", _) => self.shelf_add(&paths),
            (CARD, [one]) => self.rem_new(one, ""),
            // Several at once are a pile to keep at hand, not one thing to be reminded of.
            (CARD, _) => {
                self.shelf_add(&paths);
                self.rem_go(&ui, "shelf", say!("Dosya rafı", "File shelf"));
            }
            _ => {}
        }
    }

    fn drag_link(&self, url: &str, title: &str) {
        if self.drag_end() && self.open.get() && !self.edit_on.get() {
            self.rem_new(url, title);
        }
    }

    pub(crate) fn on_drag(self: &Rc<Self>, d: Drag) {
        match d {
            Drag::Over(files) => self.drag_over(files),
            Drag::Left => self.drag_left(),
            Drag::Files(p) => self.drag_files(p),
            Drag::Link(u, t) => self.drag_link(&u, &t),
        }
    }

    pub(crate) fn rem_start(&self) {
        self.rem_check();
        // `ADACIK_TEST_DROP=<address or path>|<title>`: a made-up drag 4 s after the start, let go
        // 1.5 s later, so the card can be seen without taking over the mouse.
        if let Ok(v) = std::env::var("ADACIK_TEST_DROP") {
            let (target, title) = v.split_once('|').map_or((v.clone(), String::new()), |(a, b)| (a.into(), b.into()));
            let link = remind::is_link(&target);
            slint::Timer::single_shot(Duration::from_secs(4), move || with_ctx(|ctx| ctx.on_drag(Drag::Over(!link))));
            slint::Timer::single_shot(Duration::from_millis(5500), move || {
                let d = if link { Drag::Link(target, title) } else { Drag::Files(vec![target]) };
                with_ctx(|ctx| ctx.on_drag(d));
            });
        }
    }
}

/// Connects the `Rem` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Rem>();
    let c = ctx.clone();
    g.on_offer(move |i| {
        if let Some(p) = usize::try_from(i).ok().and_then(|i| remind::presets(clock()).get(i).copied()) {
            c.rem_set_time(p.1);
        }
    });
    let c = ctx.clone();
    g.on_typed(move |t: SharedString| c.rem_typed(&t));
    let c = ctx.clone();
    g.on_typed_ok(move || c.rem_typed_ok());
    let c = ctx.clone();
    g.on_done(move |n: SharedString| c.rem_done(&n));
    let c = ctx.clone();
    g.on_other(move || c.rem_other());
    let c = ctx.clone();
    g.on_edit(move |i| c.rem_edit(i));
    let c = ctx.clone();
    g.on_paste(move |t: SharedString| c.rem_paste(&t));
    let c = ctx.clone();
    g.on_plain_at(move |i, t: SharedString| c.rem_plain(i as usize, &t));
    let c = ctx.clone();
    g.on_act(move |a: SharedString| c.rem_act(&a));
}
