//! The media page's position and synced lyrics (app.js `M.pos/M.at`, `mpos`, `fetchLyrics`,
//! `lyricIdx`, the vMedia frame loop and the mini pill's lyric line).
//!
//! The position is extrapolated from the last timeline report (the media worker sends one only
//! when the position jumps), so nothing polls: Ticker frames repaint while the page or the mini
//! pill is on screen and the song plays. Lyrics are kept only for the current song and dropped
//! on a track change; the page's line model exists only while the page is open.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adacik_core::event::{Lyrics, MediaCommand};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Ctx, Island, Lyr, Media, with_ctx};
use adacik_core::{closed, say};

/// If no timeline report follows a track change, the lyrics are asked for without a duration
/// after this long (the report normally comes right after the track info).
const FETCH_FALLBACK: Duration = Duration::from_millis(1000);

/// app.js `fmt(s)`: m:ss.
pub(crate) fn fmt(s: f64) -> String {
    let s = s.max(0.0).floor() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// `lyricIdx(p)`: the last line that has started (-1 before the first, or for plain lyrics).
pub(crate) fn lyric_idx(lines: &[(f64, String)], plain: bool, p: f64) -> i32 {
    if plain {
        return -1;
    }
    let mut k = -1;
    for (i, l) in lines.iter().enumerate() {
        if l.0 <= p {
            k = i as i32;
        }
    }
    k
}

/// The media pill's edge is about this many pixels long.
const OUTLINE_STEPS: f64 = 500.0;

/// Start and end (seconds) of line `k`: the next line's start, or 6 s for the last one.
fn line_span(lines: &[(f64, String)], k: usize) -> (f64, f64) {
    let s = lines[k].0;
    (s, lines.get(k + 1).map_or(s + 6.0, |l| l.0))
}

#[derive(Default)]
pub(crate) struct LyrState {
    /// `M.pos` (s) at `at`, `M.dur` (s), and whether it was playing then.
    pos: f64,
    dur: f64,
    at: Option<Instant>,
    playing: bool,
    /// Where the bar is held (s) while it is dragged: shown instead of the position, which goes on
    /// underneath.
    hold: Option<f64>,
    /// `M.key` (`title|artist`) and its lyrics.
    key: String,
    lines: Vec<(f64, String)>,
    plain: bool,
    /// A track change waits for its timeline (duration) before asking lrclib.
    pending: bool,
    fetch_timer: slint::Timer,
}

impl LyrState {
    /// `mpos()`.
    fn mpos(&self) -> f64 {
        let run = if self.playing { self.at.map_or(0.0, |a| a.elapsed().as_secs_f64()) } else { 0.0 };
        let max = if self.dur > 0.0 { self.dur } else { 1e9 };
        (self.pos + run).clamp(0.0, max)
    }

    /// The bar is being dragged.
    pub(crate) fn held(&self) -> bool {
        self.hold.is_some()
    }

    fn anchor(&mut self) {
        self.pos = self.mpos();
        self.at = Some(Instant::now());
    }
}

impl Ctx {
    fn lyr_page_shown(&self, ui: &Island) -> bool {
        self.open.get() && ui.get_mounted() && ui.get_view() == "media"
    }

    /// A play state the user pressed or the session reported: the position keeps counting from
    /// where it is.
    pub(crate) fn lyr_set_playing(&self, playing: bool) {
        let mut l = self.lyr.borrow_mut();
        if l.playing != playing {
            l.anchor();
            l.playing = playing;
        }
    }

    /// After a media report: a new song drops the old lyrics and asks for its own.
    pub(crate) fn lyr_after_media(&self, new_track: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let info = self.media.borrow().clone();
        match &info {
            Some(i) => self.lyr_set_playing(i.playing),
            None => self.lyr_set_playing(false),
        }
        if !new_track {
            return;
        }
        {
            let mut l = self.lyr.borrow_mut();
            l.key = info.as_ref().map(|i| format!("{}|{}", i.title, i.artist)).unwrap_or_default();
            l.lines = Vec::new();
            l.plain = false;
            l.pos = 0.0;
            l.dur = 0.0;
            l.at = Some(Instant::now());
            l.hold = None;
            l.pending = false;
            l.fetch_timer.stop();
        }
        self.lyr_paint_lines(&ui);
        self.lyr_frame();
        if info.is_some() && self.settings.borrow().lyrics {
            self.lyr.borrow_mut().pending = true;
            self.lyr.borrow().fetch_timer.start(slint::TimerMode::SingleShot, FETCH_FALLBACK, || {
                with_ctx(|ctx| ctx.lyr_fetch());
            });
        }
    }

    /// `fetchLyrics()` for the current song (once per track change or switch-on).
    fn lyr_fetch(&self) {
        let (key, dur) = {
            let mut l = self.lyr.borrow_mut();
            if !l.pending {
                return;
            }
            l.pending = false;
            l.fetch_timer.stop();
            (l.key.clone(), l.dur)
        };
        let Some(i) = self.media.borrow().clone() else { return };
        if !self.settings.borrow().lyrics {
            return;
        }
        self.net.lyrics(key, i.title, i.artist, dur);
    }

    /// The session's position report (only sent when it jumps: seek, track start, resume).
    pub(crate) fn on_timeline(&self, pos: f64, dur: f64) {
        // a new track held for the track-change blend gets its position when it goes in
        if self.timeline_held(pos, dur) {
            return;
        }
        {
            let mut l = self.lyr.borrow_mut();
            l.pos = pos;
            l.dur = dur;
            l.at = Some(Instant::now());
        }
        if self.lyr.borrow().pending {
            self.lyr_fetch();
        }
        self.lyr_frame();
    }

    pub(crate) fn on_lyrics(&self, key: String, lyrics: Lyrics) {
        let Some(ui) = self.ui.upgrade() else { return };
        {
            let mut l = self.lyr.borrow_mut();
            if key != l.key || !self.settings.borrow().lyrics {
                return;
            }
            l.plain = !lyrics.synced && !lyrics.lines.is_empty();
            l.lines = lyrics.lines;
        }
        self.lyr_paint_lines(&ui);
        self.lyr_frame();
    }

    /// The page's line model: only while the page is open and lyrics are on.
    fn lyr_paint_lines(&self, ui: &Island) {
        let g = ui.global::<Lyr>();
        let l = self.lyr.borrow();
        g.set_live(!l.plain && !l.lines.is_empty());
        g.set_plain(l.plain);
        g.set_cur(-1);
        if self.lyr_page_shown(ui) && self.settings.borrow().lyrics && !l.lines.is_empty() {
            let v: Vec<SharedString> = l.lines.iter().map(|x| SharedString::from(x.1.as_str())).collect();
            g.set_lines(ModelRc::new(VecModel::from(v)));
        } else {
            g.set_lines(ModelRc::default());
        }
    }

    pub(crate) fn lyr_enter(&self, ui: &Island) {
        ui.global::<Lyr>().set_on(self.settings.borrow().lyrics);
        self.lyr_paint_lines(ui);
        self.lyr_frame();
    }

    pub(crate) fn lyr_leave(&self, ui: &Island) {
        self.lyr.borrow_mut().hold = None;
        let g = ui.global::<Lyr>();
        g.set_lines(ModelRc::default());
        g.set_cur(-1);
    }

    /// One frame of the page and the mini pill: times, progress, the sung line and its fill.
    pub(crate) fn lyr_frame(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let l = self.lyr.borrow();
        let p = l.hold.unwrap_or_else(|| l.mpos());
        let k = lyric_idx(&l.lines, l.plain, p);
        let fill = |shift: f64, scale: f64| {
            let (s, e) = line_span(&l.lines, k as usize);
            (((p - s) / (e - s).max(0.5) - shift) / scale).clamp(0.0, 1.0)
        };
        // the mini pill: the line being sung, sliding along with the singing when it is long
        let m = ui.global::<Media>();
        if k >= 0 {
            m.set_line(l.lines[k as usize].1.as_str().into());
            m.set_line_prog(fill(0.1, 0.75) as f32);
        } else if !m.get_line().is_empty() {
            m.set_line(SharedString::new());
            m.set_line_prog(0.0);
        }
        m.set_outline(self.song_outline(if l.dur > 0.0 { p / l.dur } else { 0.0 }).into());
        if !self.lyr_page_shown(&ui) {
            return;
        }
        let g = ui.global::<Lyr>();
        g.set_a(fmt(p).into());
        g.set_b(if l.dur > 0.0 { format!("-{}", fmt(l.dur - p)).into() } else { SharedString::new() });
        g.set_frac(if l.dur > 0.0 { (p / l.dur) as f32 } else { 0.0 });
        g.set_cur(k);
        g.set_p(if k >= 0 { fill(0.0, 1.0) as f32 } else { 0.0 });
    }

    /// How much of the closed pill's edge the song has filled. In steps of about a pixel, so a
    /// frame that would look the same repaints nothing.
    fn song_outline(&self, frac: f64) -> String {
        let (c, s) = (self.closed.borrow(), self.settings.borrow());
        let mode = closed::mode(&c, &s);
        if !s.song_line || mode != closed::Mode::Mini {
            return String::new();
        }
        let (w, h) = closed::size(&c, &s, self.near.get());
        let capsule = closed::is_capsule(&s);
        // As the markup rounds the shell (closed-rr).
        let r = closed::radius(mode, &s).min(if capsule { h / 2.0 } else { h }) * s.corners.min(100) as f32 / 100.0;
        closed::outline(w, h, r, capsule, ((frac * OUTLINE_STEPS).round() / OUTLINE_STEPS) as f32)
    }

    /// The bar is grabbed (`start`) or moved. A song that changes under the pointer lets go of it,
    /// so the rest of that drag does nothing.
    fn lyr_drag(&self, frac: f64, start: bool) {
        {
            let mut l = self.lyr.borrow_mut();
            if l.dur <= 0.0 || (!start && l.hold.is_none()) {
                return;
            }
            l.hold = Some(frac.clamp(0.0, 1.0) * l.dur);
        }
        self.lyr_frame();
    }

    /// The bar is let go: the song moves there, once. Not while the next song is on its way in
    /// (the session is at that one already, the page still shows the last).
    fn lyr_drop(&self) {
        let hold = self.lyr.borrow_mut().hold.take();
        match hold {
            Some(s) if self.pending.borrow().is_none() => self.lyr_seek_to(s),
            _ => self.lyr_frame(),
        }
    }

    /// `mseek(s)`.
    fn lyr_seek_to(&self, s: f64) {
        {
            let mut l = self.lyr.borrow_mut();
            l.pos = s;
            l.at = Some(Instant::now());
        }
        if let Some(c) = &self.media_ctl {
            c.send(MediaCommand::Seek((s * 1000.0).round() as i64));
        }
        self.lyr_frame();
    }

    /// The bar's lyrics button (app.js `#lyrBtn`).
    fn lyr_toggle(&self) {
        let on = !self.settings.borrow().lyrics;
        self.lyr_set(on, true);
    }

    /// Lyrics on/off, from the media page's button (`from_page`: with its toast) or the settings
    /// switch (vSettings only calls `fetchLyrics()`).
    pub(crate) fn lyr_set(&self, on: bool, from_page: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.settings.borrow_mut().lyrics = on;
        self.save_settings();
        ui.global::<Lyr>().set_on(on);
        {
            let mut l = self.lyr.borrow_mut();
            l.lines = Vec::new();
            l.plain = false;
            l.pending = on && self.media.borrow().is_some();
        }
        if on {
            if from_page {
                self.toast(say!("Sözler lrclib.net’te aranıyor", "Looking for lyrics on lrclib.net"));
            }
            self.lyr_fetch();
        }
        self.lyr_paint_lines(&ui);
        self.lyr_frame();
        // The page is 760 wide with lyrics, 300 without (`go('media')`).
        self.apply_view_size(&ui);
    }
}

/// Connects the `Lyr` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Lyr>();
    g.set_on(ctx.settings.borrow().lyrics);
    let c = ctx.clone();
    g.on_toggle(move || c.lyr_toggle());
    let c = ctx.clone();
    g.on_drag(move |f, start| c.lyr_drag(f as f64, start));
    let c = ctx.clone();
    g.on_drop(move || {
        c.lyr_drop();
        c.closes_if_left();
    });
    let c = ctx.clone();
    g.on_cancel(move || {
        c.lyr.borrow_mut().hold = None;
        c.lyr_frame();
        c.closes_if_left();
    });
    let c = ctx.clone();
    g.on_step(move |by| {
        let (p, dur) = { let l = c.lyr.borrow(); (l.mpos(), l.dur) };
        if dur > 0.0 {
            c.lyr_seek_to((p + by as f64).clamp(0.0, dur));
        }
    });
    let c = ctx.clone();
    g.on_seek_line(move |i| {
        let t = c.lyr.borrow().lines.get(i.max(0) as usize).map(|l| l.0);
        if let Some(t) = t.filter(|t| *t >= 0.0) {
            c.lyr_seek_to(t);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_index() {
        assert_eq!(fmt(0.0), "0:00");
        assert_eq!(fmt(125.9), "2:05");
        let l = vec![(1.0, "a".to_string()), (4.0, "b".to_string())];
        assert_eq!(lyric_idx(&l, false, 0.5), -1);
        assert_eq!(lyric_idx(&l, false, 1.0), 0);
        assert_eq!(lyric_idx(&l, false, 9.0), 1);
        assert_eq!(lyric_idx(&l, true, 9.0), -1);
        assert_eq!(line_span(&l, 1), (4.0, 10.0));
    }
}
