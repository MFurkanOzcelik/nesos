//! The bubble beside the island: what Claude Code is doing (not in Electron; the user chose look
//! "D" as a bubble of its own, like the islands of Smooth's bar). It exists only while Claude works,
//! waits for the user or has finished; the tick stays until the user has gone to that session (or
//! put it away). A click opens its own panel with the sessions, and one on a session goes there; a
//! permission Claude asks for opens it by itself, with the whole command and two buttons, and so
//! does a question, with its choices and a field for other words.
//!
//! The messages come from `adacik_net::claude`, the list of sessions is `adacik_core::claude`'s.
//! The bubble and its panel are drawn in the island's window (see `crate::side`).

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::claude::{self as core, Face, Item, Look, News, Phase, Pick, Session, Sessions};
use adacik_core::event::EventSender;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{CLOSE_DELAY, Claude as Global, ClaudeChoice, ClaudeRow, Ctx, Island, now_ms, with_ctx};
use adacik_core::{say, sayf};

/// How long a finished session is named.
const TOLD: Duration = Duration::from_secs(5);
/// A card that has just come down takes no click yet: it was meant for what was there before.
const GUARD: Duration = Duration::from_millis(600);
const ROWS: usize = 6;

pub(crate) struct ClaudeState {
    net: adacik_net::claude::Claude,
    list: Sessions,
    told: Option<Session>,
    told_timer: slint::Timer,
    /// For jobs in the background that nothing is heard of any more.
    rest_timer: slint::Timer,
    /// The user opened the list.
    listed: bool,
    /// The permission or question on the card, since when, and whether the user put it away.
    card: Option<(u32, Instant)>,
    away: bool,
    /// What the user has picked so far, one for each question of the card, and which one is shown.
    picks: Vec<Pick>,
    step: usize,
    choices: Rc<VecModel<ClaudeChoice>>,
    /// The cursor is on the bubble or its panel.
    over: bool,
    leave_timer: slint::Timer,
    /// Moves the times on while the list is open.
    clock: slint::Timer,
    model: Rc<VecModel<ClaudeRow>>,
    /// The sessions of its rows.
    ids: Vec<String>,
}

impl ClaudeState {
    pub(crate) fn new(tx: EventSender) -> ClaudeState {
        ClaudeState {
            net: adacik_net::claude::Claude::new(tx),
            list: Sessions::default(),
            told: None,
            told_timer: slint::Timer::default(),
            rest_timer: slint::Timer::default(),
            listed: false,
            card: None,
            away: false,
            picks: Vec::new(),
            step: 0,
            choices: Rc::default(),
            over: false,
            leave_timer: slint::Timer::default(),
            clock: slint::Timer::default(),
            model: Rc::default(),
            ids: Vec::new(),
        }
    }
}

/// What the mark shows (Slint's `ClaudeMark`).
fn mark(p: &Phase) -> i32 {
    match p {
        Phase::Working => 0,
        Phase::Ask(..) | Phase::Question(..) => 1,
        Phase::Done => 2,
        Phase::Failed(_) => 3,
    }
}

impl Ctx {
    pub(crate) fn on_claude(self: &Rc<Self>, n: News) {
        if n == News::Down {
            return self.toast(say!("Claude durumu: 8322 numaralı bağlantı noktası dolu", "Claude status: port 8322 is in use"));
        }
        {
            let mut st = self.claude.borrow_mut();
            let new = st.list.take(n, now_ms());
            // It is at work again already.
            if st.told.as_ref().is_some_and(|t| !st.list.get(&t.id).is_some_and(Session::over)) {
                st.told = None;
            }
            if let Some(s) = new {
                st.told = Some(s);
                st.told_timer.start(slint::TimerMode::SingleShot, TOLD, || {
                    with_ctx(|ctx| {
                        ctx.claude.borrow_mut().told = None;
                        ctx.claude_sync();
                    });
                });
            }
        }
        self.claude_rest();
        self.claude_sync();
    }

    fn claude_rest(&self) {
        let mut st = self.claude.borrow_mut();
        let Some(ms) = st.list.rest(now_ms()) else { return st.rest_timer.stop() };
        st.rest_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms.max(1) as u64), || {
            with_ctx(|ctx| {
                ctx.claude_rest();
                ctx.claude_sync();
            });
        });
    }

    /// Brings the bubble and its panel in line with the sessions.
    pub(crate) fn claude_sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Global>();
        let mut guard = self.claude.borrow_mut();
        let st = &mut *guard;
        let face = st.list.face();
        let look = match (&face, &st.told) {
            (Face::Ask, _) => Some((1, say!("İzin bekliyor", "Needs permission").to_string())),
            (Face::Question, _) => Some((1, say!("Sorusu var", "Has a question").into())),
            (_, Some(s)) => Some(match s.phase {
                Phase::Failed(why) => (3, format!("{}: {why}", s.name)),
                _ => (2, s.name.clone()),
            }),
            (Face::Working(n), None) => Some((0, if *n > 1 { n.to_string() } else { String::new() })),
            // The last one that finished gives the mark.
            (Face::Over, None) => {
                let n = st.list.over().count();
                st.list.over().last().map(|s| (mark(&s.phase), if n > 1 { n.to_string() } else { String::new() }))
            }
            (Face::Hidden, None) => None,
        };
        let on = look.is_some();
        // While it fades out it keeps saying what it said.
        if let Some((mark, label)) = look {
            g.set_mark(mark);
            g.set_label(label.into());
            // Next to the ring of those that still work.
            let over = st.list.over().last().filter(|_| mark == 0).map_or(0, |s| self::mark(&s.phase));
            g.set_over(over);
        }
        // (a question for the Claude app alone has no card)
        let front = st.list.front().filter(|f| !matches!(f.1.phase, Phase::Question(_, None)));
        let id = front.as_ref().map(|a| a.0);
        let new = id != st.card.map(|c| c.0);
        let over = new && st.card.is_some();
        if new {
            if over {
                g.set_turn(g.get_turn() + 1);
            }
            st.card = id.map(|i| (i, Instant::now()));
            st.away = false;
        }
        match front.map(|(_, s)| (s, &s.phase)) {
            Some((s, Phase::Ask(_, a))) => {
                g.set_quiz(false);
                g.set_title(a.title.as_str().into());
                g.set_name(s.name.as_str().into());
                g.set_text(a.text.as_str().into());
                g.set_cut(a.cut);
            }
            Some((s, Phase::Question(_, Some(q)))) if new => {
                st.picks = vec![Pick::default(); q.items.len()];
                st.step = 0;
                g.set_quiz(true);
                let alone = st.list.list().len() < 2;
                g.set_name(if alone { "".into() } else { s.name.as_str().into() });
                question(&g, &st.choices, &q.items, &st.picks, 0);
            }
            _ => {}
        }
        if !on {
            st.listed = false;
        }
        let card = id.is_some() && !st.away;
        // The list stays as it was behind a card that closes with it.
        if card || st.listed {
            g.set_asking(card);
        }
        g.set_open(card || st.listed);
        g.set_on(on);
        if st.listed && !card {
            fill(st);
            if !st.clock.running() {
                st.clock.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
                    with_ctx(|ctx| fill(&mut ctx.claude.borrow_mut()));
                });
            }
        } else {
            st.clock.stop();
        }
        // A night of work must not redraw a ring nobody sees.
        g.set_awake(self.screen_active.get() && !self.fs_hidden.get());
        drop(guard);
        if g.get_open() {
            // Both drop to the same place.
            self.timer_card(false);
        }
        self.fit_window(&ui);
        self.update_region();
        if over {
            self.claude_blur();
        }
    }

    /// The card is done with: typing goes back to the app below, unless the panel is in use.
    fn claude_blur(&self) {
        if !self.open.get() && self.hwnd.get() != 0 {
            adacik_win::release_focus(self.hwnd.get());
        }
    }

    /// A click on the bubble: its panel, or away with it.
    fn claude_tap(&self) {
        {
            let mut st = self.claude.borrow_mut();
            if st.card.is_some() {
                st.away = !st.away;
                st.listed = false;
            } else {
                st.listed = !st.listed;
            }
        }
        self.claude_sync();
    }

    fn claude_answer(&self, allow: bool) {
        {
            let mut st = self.claude.borrow_mut();
            let Some((id, since)) = st.card.filter(|_| !st.away) else { return };
            // Never a yes to something that was not shown whole.
            let whole = |p: &Phase| matches!(p, Phase::Ask(i, a) if *i == id && !a.cut);
            if since.elapsed() < GUARD || allow && !st.list.front().is_some_and(|f| whole(&f.1.phase)) {
                return;
            }
            st.net.answer(id, &core::answer(allow));
            st.list.settle(id);
        }
        self.claude_sync();
    }

    /// A choice was clicked.
    fn claude_choose(&self, i: usize) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Global>();
        {
            let mut st = self.claude.borrow_mut();
            let st = &mut *st;
            let Some((id, since)) = st.card.filter(|_| !st.away) else { return };
            let Some((_, Session { phase: Phase::Question(at, Some(q)), .. })) = st.list.front() else { return };
            let (Some(item), Some(pick)) = (q.items.get(st.step), st.picks.get_mut(st.step)) else { return };
            // (a double click meant the question before)
            if *at != id || since.elapsed() < GUARD || i >= item.choices.len() {
                return;
            }
            if item.multi {
                match pick.chosen.binary_search(&i) {
                    Ok(at) => drop(pick.chosen.remove(at)),
                    Err(at) => pick.chosen.insert(at, i),
                }
            } else {
                pick.chosen = vec![i];
                g.set_own("".into());
            }
            choices(&g, &st.choices, item, pick);
            if item.multi || item.choices.iter().any(|c| c.look != Look::Nothing) {
                return;
            }
        }
        self.claude_next();
    }

    /// Own words instead of a choice, where only one answer can be given.
    fn claude_typed(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut st = self.claude.borrow_mut();
        let st = &mut *st;
        let Some((_, Session { phase: Phase::Question(_, Some(q)), .. })) = st.list.front() else { return };
        let (Some(item), Some(pick)) = (q.items.get(st.step), st.picks.get_mut(st.step)) else { return };
        if !item.multi && !pick.chosen.is_empty() {
            pick.chosen.clear();
            choices(&ui.global::<Global>(), &st.choices, item, pick);
        }
    }

    /// On to the next question, or off with the answers.
    fn claude_next(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Global>();
        let missing = {
            let mut st = self.claude.borrow_mut();
            let st = &mut *st;
            let Some((id, since)) = st.card.filter(|_| !st.away) else { return };
            let Some((_, Session { phase: Phase::Question(at, Some(q)), .. })) = st.list.front() else { return };
            if *at != id || since.elapsed() < GUARD {
                return;
            }
            let Some(pick) = st.picks.get_mut(st.step) else { return };
            pick.own = g.get_own().trim().to_string();
            if pick.chosen.is_empty() && pick.own.is_empty() {
                true
            } else if st.step + 1 < st.picks.len() {
                st.step += 1;
                st.card = Some((id, Instant::now()));
                question(&g, &st.choices, &q.items, &st.picks, st.step);
                false
            } else {
                let body = q.answer(&st.picks);
                st.net.answer(id, &body);
                st.list.settle(id);
                false
            }
        };
        if missing {
            return self.toast(say!("Önce bir seçenek seç ya da yanıt yaz", "Pick a choice or write an answer first"));
        }
        self.claude_sync();
    }

    fn claude_back(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Global>();
        {
            let mut st = self.claude.borrow_mut();
            let st = &mut *st;
            let Some((_, Session { phase: Phase::Question(_, Some(q)), .. })) = st.list.front() else { return };
            if st.step == 0 {
                return;
            }
            st.picks[st.step].own = g.get_own().to_string();
            st.step -= 1;
            question(&g, &st.choices, &q.items, &st.picks, st.step);
        }
        self.claude_sync();
    }

    /// The card goes away without an answer; the bubble still says that one is wanted.
    fn claude_leave(&self) {
        self.claude.borrow_mut().away = true;
        self.claude_sync();
        self.claude_blur();
    }

    /// The timer's card wants the place of the panel.
    pub(crate) fn claude_away(&self) {
        {
            let mut st = self.claude.borrow_mut();
            if !st.listed && (st.card.is_none() || st.away) {
                return;
            }
            st.listed = false;
            st.away = true;
        }
        self.claude_sync();
        self.claude_blur();
    }

    /// Claude's own window, where the question stands as well.
    fn claude_show(&self) {
        let Some(id) = self.claude.borrow().list.front().map(|f| f.1.id.clone()) else { return };
        if self.claude_go(&id) {
            self.claude.borrow_mut().away = true;
            self.claude_sync();
        }
    }

    /// To session `id`: in the Claude app, or the window it runs in.
    fn claude_go(&self, id: &str) -> bool {
        let (link, pid) = {
            let st = self.claude.borrow();
            (st.list.get(id).and_then(|s| core::link(&s.app)), st.net.process(id))
        };
        // The window first: the app leaves out a link it does not want to follow.
        let shown = pid.is_some_and(adacik_win::show_program);
        if let Some(l) = &link {
            adacik_win::launch(l);
        } else if !shown {
            self.toast(say!("Claude’un penceresi bulunamadı", "Claude’s window was not found"));
            return false;
        }
        true
    }

    /// A click on row `i` of the list: to that session, or (`go` false) only away with it.
    fn claude_row(&self, i: i32, go: bool) {
        let Some(id) = self.claude.borrow().ids.get(i.max(0) as usize).cloned() else { return };
        if go && !self.claude_go(&id) {
            return;
        }
        {
            let mut st = self.claude.borrow_mut();
            st.list.seen(&id);
            if st.told.as_ref().is_some_and(|t| t.id == id) {
                st.told = None;
            }
            if go {
                st.listed = false;
            }
        }
        self.claude_sync();
    }

    /// The cursor came onto the bubble or its panel, or left them.
    pub(crate) fn claude_over(&self, over: bool) {
        let mut st = self.claude.borrow_mut();
        if std::mem::replace(&mut st.over, over) == over {
            return;
        }
        if over {
            st.leave_timer.stop();
        } else if st.listed {
            st.leave_timer.start(slint::TimerMode::SingleShot, CLOSE_DELAY, || {
                with_ctx(|ctx| {
                    ctx.claude.borrow_mut().listed = false;
                    ctx.claude_sync();
                });
            });
        }
    }

    fn claude_switch(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let r = {
            let mut st = self.claude.borrow_mut();
            let on = !st.net.on();
            let r = st.net.switch(on);
            if !st.net.on() {
                st.list.clear();
                st.told = None;
            }
            ui.global::<Global>().set_enabled(st.net.on());
            r.map(|()| on)
        };
        self.claude_sync();
        match r {
            Ok(true) => self.toast(say!("Claude’un bir sonraki işinden itibaren görünür", "Shows from Claude’s next task on")),
            Ok(false) => {}
            Err(e) => self.toast(e),
        }
    }

}

/// Puts question `step` on the card, with what was picked for it before.
fn question(g: &Global, model: &VecModel<ClaudeChoice>, items: &[Item], picks: &[Pick], step: usize) {
    let (item, pick) = (&items[step], &picks[step]);
    g.set_question(item.text.as_str().into());
    g.set_step(if items.len() > 1 { format!("{} / {}", step + 1, items.len()).into() } else { "".into() });
    g.set_first(step == 0);
    g.set_last(step + 1 == items.len());
    g.set_multi(item.multi);
    g.set_peek(item.choices.iter().any(|c| matches!(c.look, Look::Text(_))));
    g.set_drawn(item.choices.iter().any(|c| c.look == Look::Drawing));
    g.set_own(pick.own.as_str().into());
    choices(g, model, item, pick);
    g.set_turn(g.get_turn() + 1);
}

fn choices(g: &Global, model: &VecModel<ClaudeChoice>, item: &Item, pick: &Pick) {
    let row = |(i, c): (usize, &core::Choice)| ClaudeChoice {
        label: c.label.as_str().into(),
        about: c.about.as_str().into(),
        preview: if let Look::Text(t) = &c.look { t.as_str().into() } else { SharedString::new() },
        drawn: c.look == Look::Drawing,
        on: pick.chosen.contains(&i),
    };
    let rows = item.choices.iter().enumerate().map(row);
    if model.row_count() == item.choices.len() {
        // In place: the row under the cursor stays the one it is.
        rows.enumerate().for_each(|(i, r)| model.set_row_data(i, r));
    } else {
        model.set_vec(rows.collect::<Vec<_>>());
    }
    g.set_taken(pick.chosen.last().map_or(-1, |i| *i as i32));
}

fn fill(st: &mut ClaudeState) {
    let now = now_ms();
    let shown: Vec<&Session> = st.list.list().into_iter().take(ROWS).collect();
    let rows: Vec<ClaudeRow> = shown
        .iter()
        .map(|s| ClaudeRow {
            mark: mark(&s.phase),
            name: s.name.as_str().into(),
            info: match s.phase {
                Phase::Ask(..) => say!("izin bekliyor", "needs permission").into(),
                Phase::Question(..) => say!("sorusu var", "has a question").into(),
                Phase::Failed(why) => why.into(),
                _ if s.behind() => sayf!("arka planda · {}", "in background · {}", s.time(now)).into(),
                _ => SharedString::from(s.time(now)),
            },
        })
        .collect();
    st.ids = shown.iter().map(|s| s.id.clone()).collect();
    if rows.len() != st.model.row_count() {
        return st.model.set_vec(rows);
    }
    // The times move on every second; new rows would lose the cursor on them.
    for (i, r) in rows.into_iter().enumerate() {
        if st.model.row_data(i).as_ref() != Some(&r) {
            st.model.set_row_data(i, r);
        }
    }
}

/// Connects the `Claude` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Global>();
    {
        let st = ctx.claude.borrow();
        g.set_here(st.net.here());
        g.set_enabled(st.net.on());
        g.set_rows(ModelRc::from(st.model.clone()));
        g.set_choices(ModelRc::from(st.choices.clone()));
    }
    let c = ctx.clone();
    g.on_tap(move || c.claude_tap());
    let c = ctx.clone();
    g.on_answer(move |allow| c.claude_answer(allow));
    let c = ctx.clone();
    g.on_choose(move |i| c.claude_choose(i.max(0) as usize));
    let c = ctx.clone();
    g.on_typed(move || c.claude_typed());
    let c = ctx.clone();
    g.on_next(move || c.claude_next());
    let c = ctx.clone();
    g.on_back(move || c.claude_back());
    let c = ctx.clone();
    g.on_show(move || c.claude_show());
    let c = ctx.clone();
    g.on_go(move |i| c.claude_row(i, true));
    let c = ctx.clone();
    g.on_seen(move |i| c.claude_row(i, false));
    let c = ctx.clone();
    g.on_leave(move || c.claude_leave());
    let c = ctx.clone();
    g.on_switch(move || c.claude_switch());
}
