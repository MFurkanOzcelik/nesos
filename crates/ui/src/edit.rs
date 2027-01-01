//! Tile edit mode (app.js vGrid with `ui.edit`): every page on one scrolling board, tiles dragged
//! between places and pages, resized from their edges, removed to the "Kaldırılanlar" tray and
//! brought back from it.
//!
//! The board's tile model is updated row by row (never replaced while editing), so a tile that
//! moves keeps its instance and glides to its new cell, like app.js `flipTiles`.

use std::rc::Rc;
use std::time::Duration;

use adacik_core::grid::{self, Placed, geo};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{Ctx, Edit, EditPage, HiddenChip, Island, TileData, with_ctx};
use adacik_core::sayf;

/// Board geometry, as in the `Board` global: label 22 + gap 6 + page (3 rows) + 10 between boxes;
/// cells as on the home grid (core::grid::geo).
const LBL: f32 = 22.0;
const PH: f32 = 3.0 * CELL_Y - geo::GAP;
const STRIDE: f32 = LBL + 6.0 + PH + 10.0;
const CELL_X: f32 = geo::CELL_W + geo::GAP;
const CELL_Y: f32 = geo::CELL_H + geo::GAP;
/// SIZES.grid in edit mode: BOARD_H + 112 for the tray and the "Bitti" row. Electron showed two
/// whole pages (482 + 118); the compact layout caps every panel at PAGE_MAX_H, so the board shows
/// one page box and the top 48 px of the next (a visible drop target that says the board scrolls).
pub(crate) const EDIT_H: f64 = crate::PAGE_MAX_H;

fn tile_data(p: &Placed, page: usize) -> TileData {
    TileData {
        id: p.tile.id.into(),
        name: p.tile.name().into(),
        title: p.tile.title().into(),
        design: match grid::design_for(p.tile, (p.w, p.h)) {
            grid::Design::Small => 0,
            grid::Design::Wide => 1,
            grid::Design::Big => 2,
        },
        page: page as i32,
        col: p.col.into(),
        row: p.row.into(),
        w: p.w.into(),
        h: p.h.into(),
        dim: false,
    }
}

/// Where a drop at board position (x, y) goes: the page under it and the tile it landed on
/// (`before`). `None` when it landed on the moved tile's own place (app.js: dropping a tile on
/// itself does nothing). `tiles` are the board's current rows.
fn drop_target(tiles: &[TileData], pages: usize, id: &str, x: f32, y: f32) -> Option<(usize, Option<String>)> {
    let page = ((y.max(0.0) / STRIDE) as usize).min(pages.saturating_sub(1));
    let top = page as f32 * STRIDE + LBL + 6.0;
    let hit = tiles.iter().find(|t| {
        if t.page as usize != page {
            return false;
        }
        let (tx, ty) = (t.col as f32 * CELL_X, top + t.row as f32 * CELL_Y);
        let (tw, th) = (t.w as f32 * CELL_X - geo::GAP, t.h as f32 * CELL_Y - geo::GAP);
        x >= tx && x < tx + tw && y >= ty && y < ty + th
    });
    match hit {
        Some(t) if t.id == id => None,
        h => Some((page, h.map(|t| t.id.to_string()))),
    }
}

impl Ctx {
    /// "Kutuları düzenle" (settings) / the pencil under the page dots: home grid in edit mode,
    /// first page in view.
    pub(crate) fn edit_start(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.edit_on.set(true);
        ui.global::<Edit>().set_on(true);
        ui.set_page(0);
        ui.global::<Edit>().set_show_page(-1);
        self.load_grid(&ui);
        if ui.get_view() != "" {
            ui.set_view(SharedString::new());
        } else {
            self.apply_view_size(&ui);
        }
    }

    /// "Bitti", or the panel closing: the layout is cleaned up and stored (`layout(); save`).
    pub(crate) fn edit_end(&self, resize: bool) {
        if !self.edit_on.replace(false) {
            return;
        }
        self.update_settings(|s| {
            grid::layout(s, false);
        });
        let Some(ui) = self.ui.upgrade() else { return };
        let g = ui.global::<Edit>();
        g.set_on(false);
        g.set_tiles(ModelRc::default());
        g.set_pages(ModelRc::default());
        g.set_hidden(ModelRc::default());
        *self.edit_model.borrow_mut() = None;
        ui.set_page(0);
        if ui.get_mounted() {
            self.load_grid(&ui);
        }
        if resize {
            self.apply_view_size(&ui);
        }
    }

    /// Fills the board from the settings; existing tiles are updated in place.
    pub(crate) fn edit_paint(&self, ui: &Island) {
        let (rows, pages, hidden) = {
            let mut s = self.settings.borrow_mut();
            let pages = grid::edit_pages(&mut s);
            let rows: Vec<TileData> =
                pages.iter().enumerate().flat_map(|(pi, p)| p.iter().map(move |t| tile_data(t, pi))).collect();
            let boxes: Vec<EditPage> = pages
                .iter()
                .enumerate()
                .map(|(i, p)| EditPage { n: i as i32 + 1, count: p.len() as i32, spare: p.is_empty() && i + 1 == pages.len() && i > 0 })
                .collect();
            let hidden: Vec<HiddenChip> = s
                .hidden
                .iter()
                .filter_map(|id| grid::tile(id))
                .map(|t| HiddenChip { id: t.id.into(), name: t.name().into() })
                .collect();
            (rows, boxes, hidden)
        };
        let g = ui.global::<Edit>();
        let model = self.edit_model.borrow().clone();
        match model {
            Some(m) => {
                // Gone first (from the end, so indices stay valid), then moved, then new.
                for i in (0..m.row_count()).rev() {
                    if m.row_data(i).is_some_and(|r| !rows.iter().any(|n| n.id == r.id)) {
                        m.remove(i);
                    }
                }
                for r in rows {
                    match (0..m.row_count()).find(|&i| m.row_data(i).is_some_and(|x| x.id == r.id)) {
                        Some(i) => {
                            if m.row_data(i).as_ref() != Some(&r) {
                                m.set_row_data(i, r);
                            }
                        }
                        None => m.push(r),
                    }
                }
            }
            None => {
                let m = Rc::new(VecModel::from(rows));
                g.set_tiles(ModelRc::from(m.clone()));
                *self.edit_model.borrow_mut() = Some(m);
            }
        }
        g.set_pages(ModelRc::new(VecModel::from(pages)));
        g.set_hidden(ModelRc::new(VecModel::from(hidden)));
    }

    /// Runs `f` on the settings, saves, then repaints the board once the current input event is
    /// done (the element that called may be one the repaint removes).
    fn edit_apply(&self, f: impl FnOnce(&mut adacik_core::settings::Settings) -> usize) {
        let mut moved = 0;
        self.update_settings(|s| moved = f(s));
        if moved > 0 {
            self.toast(&sayf!("{moved} kutu sonraki sayfaya geçti", "{moved} moved to the next page"));
        }
        slint::Timer::single_shot(Duration::ZERO, || {
            with_ctx(|ctx| {
                if !ctx.edit_on.get() {
                    return;
                }
                if let Some(ui) = ctx.ui.upgrade() {
                    ctx.edit_paint(&ui);
                }
            });
        });
    }

    fn edit_drop(&self, id: &str, x: f32, y: f32) {
        let target = {
            let m = self.edit_model.borrow();
            let tiles: Vec<TileData> = m.as_ref().map(|m| m.iter().collect()).unwrap_or_default();
            let pages = self.ui.upgrade().map_or(1, |ui| ui.global::<Edit>().get_pages().row_count());
            drop_target(&tiles, pages, id, x, y)
        };
        let Some((page, before)) = target else { return };
        let id = id.to_string();
        self.edit_apply(move |s| grid::move_tile(s, &id, page, before.as_deref()));
    }

    fn edit_hide(&self, id: &str) {
        let id = id.to_string();
        self.edit_apply(move |s| {
            grid::hide_tile(s, &id);
            0
        });
    }

    /// A tray chip: onto the page in view (`moveTile(id, ui.page)`).
    fn edit_add(&self, id: &str, page: i32) {
        let id = id.to_string();
        let page = page.max(0) as usize;
        self.edit_apply(move |s| grid::move_tile(s, &id, page, None));
    }

    /// A resize handle moved to (w, h): the page's tiles take their places for that size (app.js
    /// `flipTiles` in `move`); false when something would no longer fit (the amber tag).
    fn edit_preview(&self, id: &str, w: i32, h: i32) -> bool {
        let span = (w.clamp(1, grid::COLS as i32) as u8, h.clamp(1, grid::ROWS as i32) as u8);
        let s = self.settings.borrow();
        let Some(pi) = grid::page_of(&s, id) else { return true };
        let page = grid::stored_pages(&s).into_iter().nth(pi).unwrap_or_default();
        let (placed, ok) = grid::pack_with(&page, &s, Some((id, span)));
        drop(s);
        if let Some(m) = self.edit_model.borrow().as_ref() {
            for i in 0..m.row_count() {
                let Some(mut r) = m.row_data(i) else { continue };
                if r.page as usize != pi {
                    continue;
                }
                let new = match placed.iter().find(|p| p.tile.id == r.id.as_str()) {
                    Some(p) => {
                        let mut d = tile_data(p, pi);
                        d.dim = false;
                        d
                    }
                    // Does not fit any more: stays where it was, faded, until the drag ends.
                    None => {
                        r.dim = true;
                        r
                    }
                };
                if m.row_data(i).as_ref() != Some(&new) {
                    m.set_row_data(i, new);
                }
            }
        }
        ok
    }

    fn edit_resize(&self, id: &str, w: i32, h: i32) {
        let span = (w.clamp(1, grid::COLS as i32) as u8, h.clamp(1, grid::ROWS as i32) as u8);
        let unchanged = grid::tile(id).is_some_and(|t| grid::span_of(t, &self.settings.borrow()) == span);
        let id = id.to_string();
        if unchanged {
            // Back to the cells it started from (a preview may have moved its neighbours).
            if let Some(ui) = self.ui.upgrade() {
                self.edit_paint(&ui);
            }
            return;
        }
        self.edit_apply(move |s| grid::resize_tile(s, &id, span));
    }
}

/// Connects the `Edit` global's callbacks.
pub(crate) fn wire(ctx: &Rc<Ctx>, ui: &Island) {
    let g = ui.global::<Edit>();
    let c = ctx.clone();
    g.on_drop(move |id: SharedString, x, y| c.edit_drop(&id, x, y));
    let c = ctx.clone();
    g.on_hide(move |id: SharedString| c.edit_hide(&id));
    let c = ctx.clone();
    g.on_add(move |id: SharedString, p| c.edit_add(&id, p));
    g.on_least_w(|id: SharedString| grid::min_span_of(&id).0.into());
    let c = ctx.clone();
    g.on_preview(move |id: SharedString, w, h| c.edit_preview(&id, w, h));
    let c = ctx.clone();
    g.on_resize(move |id: SharedString, w, h| c.edit_resize(&id, w, h));
    let c = ctx.clone();
    g.on_done(move || c.edit_end(true));
    let c = ctx.clone();
    g.on_start(move || c.edit_start());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, page: i32, col: i32, row: i32, w: i32, h: i32) -> TileData {
        TileData { id: id.into(), page, col, row, w, h, ..Default::default() }
    }

    #[test]
    fn drops_land_on_the_page_and_tile_under_the_pointer() {
        let tiles = [t("a", 0, 0, 0, 2, 2), t("b", 0, 2, 0, 1, 1), t("c", 1, 0, 0, 1, 1)];
        // On "b" (column 2, first row of page 0).
        assert_eq!(drop_target(&tiles, 3, "a", 2.5 * CELL_X, LBL + 6.0 + 10.0), Some((0, Some("b".into()))));
        // An empty spot of page 0: the end of it.
        assert_eq!(drop_target(&tiles, 3, "a", 3.5 * CELL_X, LBL + 6.0 + 2.5 * CELL_Y), Some((0, None)));
        // Back on its own place: nothing to do.
        assert_eq!(drop_target(&tiles, 3, "a", 10.0, LBL + 6.0 + 10.0), None);
        // Page 1's label area, page 1.
        assert_eq!(drop_target(&tiles, 3, "a", 10.0, STRIDE + 2.0), Some((1, None)));
        assert_eq!(drop_target(&tiles, 3, "b", 10.0, STRIDE + LBL + 6.0 + 10.0), Some((1, Some("c".into()))));
        // Past the last page: the last one (the spare).
        assert_eq!(drop_target(&tiles, 3, "a", 10.0, 9.0 * STRIDE), Some((2, None)));
    }

    #[test]
    fn edit_panel_fits_the_page_limit() {
        // board-h 248 in the markup: one page box (STRIDE) and part of the next
        const BOARD_H: f64 = EDIT_H - 112.0;
        assert_eq!(BOARD_H, 248.0);
        assert!(BOARD_H > STRIDE as f64 && BOARD_H < 2.0 * STRIDE as f64);
        assert!(EDIT_H <= crate::PAGE_MAX_H);
    }
}
