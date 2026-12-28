//! Même découpage pour le rendu, la fiche de session et la cible du glisser.
//! Trois ou quatre fils se replient sur deux bandes si la ligne ne tient plus.

use gpui_kit::{Bounds, Pixels, Point, Size, point, px, size};
use inser_agents::store::Layout;
use inser_ui::metrics::GAP;

use crate::session_panel::layout::Canvas;
use crate::view::{SPLIT_MIN_HEIGHT, SPLIT_MIN_WIDTH};

pub(crate) const SWITCHER: f32 = 28.;
/// Quatre colonnes explicites doivent tenir à 75 % d’un écran 16 pouces.
const COMPACT_WIDTH: f32 = 248.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct PaneLayout {
    axis: Layout,
    count: usize,
    room: Size<Pixels>,
    bands: usize,
    left: Option<Pixels>,
}

impl PaneLayout {
    pub fn fits_rows(height: Pixels, count: usize) -> bool {
        height >= px((SPLIT_MIN_HEIGHT + GAP) * count as f32 - GAP)
    }

    pub fn new(axis: Layout, count: usize, room: Size<Pixels>) -> Self {
        let fits_cols = |n: usize| {
            let min = if n >= 3 { COMPACT_WIDTH } else { SPLIT_MIN_WIDTH };
            room.width >= px((min + GAP) * n as f32 - GAP)
        };
        let fits_rows = |n| Self::fits_rows(room.height, n);
        let straight = match axis {
            Layout::Cols => fits_cols(count),
            Layout::Rows => fits_rows(count),
            Layout::Grid | Layout::TwoLeft => false,
            Layout::One => true,
        };
        // Une grille ne tient plus sur un écran très bas ou très étroit. Utiliser
        // l’axe encore disponible sans écraser la préférence lors du redimensionnement.
        let (axis, bands) = if count < 2 || straight {
            (axis, count)
        } else if count > 2 && fits_cols(2) && fits_rows(2) {
            (axis, 2)
        } else if count > 2 && fits_cols(count) {
            (Layout::Cols, count)
        } else if count > 2 && fits_rows(count) {
            (Layout::Rows, count)
        } else {
            (axis, 1)
        };
        Self { axis, count, room, bands, left: None }
    }

    /// Largeur à gauche et largeur à partager, sans la gouttière. À trois
    /// volets empilés, la première ligne reste entière et interdit la poignée.
    pub fn column_widths(self) -> Option<(f32, f32)> {
        if self.bands != 2 || self.axis == Layout::One || (self.axis == Layout::Rows && self.count != 4) {
            return None;
        }
        let available = f32::from(self.room.width) - GAP;
        if !available.is_finite() || available <= 2. * SPLIT_MIN_WIDTH {
            return None;
        }
        Some((self.left.map_or(available / 2., f32::from), available))
    }

    pub fn with_left_ratio(mut self, ratio: Option<f64>) -> Self {
        self.left = self.column_widths().and_then(|(_, available)| {
            let r = ratio.filter(|&r| r > 0. && r < 1.)?;
            let width = ((f64::from(available) * r) as f32).clamp(SPLIT_MIN_WIDTH, available - SPLIT_MIN_WIDTH);
            (width != available / 2.).then_some(px(width))
        });
        self
    }

    pub fn tabs(self) -> bool {
        self.count > 1 && self.bands == 1
    }

    /// À trois, la grille réserve la bande entière au premier volet ou au dernier.
    pub fn rect(self, position: usize) -> Bounds<Pixels> {
        if self.tabs() || self.count < 2 {
            let top = if self.tabs() { px(SWITCHER + GAP) } else { px(0.) };
            return Bounds::new(point(px(0.), top), size(self.room.width, (self.room.height - top).max(px(0.))));
        }
        let (band, inner, length) = if self.bands == self.count {
            (position, 0, 1)
        } else if self.count == 3 && self.axis == Layout::TwoLeft {
            if position < 2 { (0, position, 2) } else { (1, 0, 1) }
        } else if self.count == 3 {
            if position == 0 { (0, 0, 1) } else { (1, position - 1, 2) }
        } else {
            (position / 2, position % 2, 2)
        };
        let slice = |total: Pixels, index: usize, n: usize| {
            let step = (total + px(GAP)) / n as f32;
            (step * index as f32, step - px(GAP))
        };
        let (col, cols, row, rows) = if self.axis == Layout::Rows || (self.count == 4 && self.bands == 2) {
            (inner, length, band, self.bands)
        } else {
            (band, self.bands, inner, length)
        };
        let (x, width) = if let Some(left) = self.left {
            if col == 0 { (px(0.), left) } else { (left + px(GAP), self.room.width - px(GAP) - left) }
        } else {
            slice(self.room.width, col, cols)
        };
        let (y, height) = slice(self.room.height, row, rows);
        Bounds::new(point(x, y), size(width, height))
    }

    /// Le volet touche-t-il le haut de la zone, et son coin droit ?
    pub fn at_top(self, position: usize) -> (bool, bool) {
        let rect = self.rect(position);
        let top = self.tabs() || rect.top() <= px(0.);
        (top, top && rect.right() >= self.room.width - px(1.))
    }

    pub fn height(self) -> f32 {
        self.room.height.into()
    }

    pub fn canvas(self, position: usize) -> Canvas {
        let rect = self.rect(position);
        let width = (f32::from(rect.size.width) - 2.).max(0.);
        Canvas { width, height: (f32::from(rect.size.height) - 2.).max(0.), narrowest: width }
    }

    pub fn hit(self, at: Point<Pixels>) -> Option<usize> {
        (0..self.count).find(|&i| self.rect(i).contains(&at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Layout::{Cols, Grid, Rows, TwoLeft};

    #[test]
    fn dev_ins_301_la_poignee_suit_la_separation_commune_aux_deux_colonnes() {
        let room = size(px(1000. + GAP), px(800.));
        for (axis, count, left) in [
            (Cols, 2, vec![0]), (Grid, 3, vec![0]), (TwoLeft, 3, vec![0, 1]),
            (Grid, 4, vec![0, 2]), (Rows, 4, vec![0, 2]),
        ] {
            let equal = PaneLayout::new(axis, count, room);
            assert_eq!(equal.column_widths(), Some((500., 1000.)));
            let layout = equal.with_left_ratio(Some(0.6));
            assert_eq!(layout.column_widths(), Some((600., 1000.)));
            assert_eq!(layout.with_left_ratio(None), equal);
            for i in 0..count {
                let rect = layout.rect(i);
                let width = if left.contains(&i) { 600. } else { 400. };
                assert_eq!(rect.size.width, px(width));
                assert_eq!(rect.left(), if left.contains(&i) { px(0.) } else { px(600. + GAP) });
                assert_eq!(layout.canvas(i).width, width - 2.);
                assert_eq!(layout.hit(rect.center()), Some(i));
                assert_eq!(layout.at_top(i), equal.at_top(i));
            }
            assert_eq!(layout.hit(point(px(600. + GAP / 2.), px(20.))), None);
        }
    }

    #[test]
    fn dev_ins_301_les_replis_preservent_le_choix_et_les_deux_largeurs_minimales() {
        let ratio = Some(0.7);
        let grid = |width| PaneLayout::new(TwoLeft, 3, size(px(width + GAP), px(800.)));
        let large = grid(1200.).with_left_ratio(ratio);
        assert_eq!(large.column_widths(), Some((840., 1200.)));
        let narrow = 2. * SPLIT_MIN_WIDTH + 10.;
        assert_eq!(grid(narrow).with_left_ratio(ratio).rect(2).size.width, px(SPLIT_MIN_WIDTH));
        assert_eq!(grid(narrow).with_left_ratio(Some(0.01)).rect(0).size.width, px(SPLIT_MIN_WIDTH));
        let minimum = grid(2. * SPLIT_MIN_WIDTH).with_left_ratio(ratio);
        assert!(!minimum.tabs());
        assert_eq!(minimum.column_widths(), None);
        assert_eq!(minimum.rect(2).size.width, px(SPLIT_MIN_WIDTH));
        assert!(grid(500.).with_left_ratio(ratio).tabs());
        assert_eq!(grid(1200.).with_left_ratio(ratio), large);
        for invalid in [0., 1., -1., f64::NAN, f64::INFINITY] {
            assert_eq!(large.with_left_ratio(Some(invalid)), grid(1200.));
        }
    }

    #[test]
    fn dev_ins_301_pas_de_poignee_sans_deux_colonnes_reglables() {
        for (axis, count, width, height) in [
            (Layout::One, 1, 1500., 900.), (Rows, 2, 1500., 900.), (Rows, 3, 1500., 800.),
            (Rows, 4, 1500., 1300.), (Cols, 3, 1500., 800.), (Cols, 4, 1500., 800.),
            (Grid, 3, 1500., 420.), (Grid, 4, 500., 1300.), (Cols, 2, 500., 400.),
        ] {
            let layout = PaneLayout::new(axis, count, size(px(width), px(height)));
            assert_eq!(layout.column_widths(), None);
            assert_eq!(layout.with_left_ratio(Some(0.6)), layout);
        }
    }

    /// Une seule rangée de commandes : celle du volet en haut à droite, quelle que soit la disposition.
    #[test]
    fn one_pane_owns_the_top_right_corner() {
        for (axis, count, corner, top) in [
            (Layout::One, 1, vec![0], vec![0]),
            (Cols, 2, vec![1], vec![0, 1]),
            (Rows, 2, vec![0], vec![0]),
            (Grid, 3, vec![1], vec![0, 1]),
            (TwoLeft, 3, vec![2], vec![0, 2]),
            (Grid, 4, vec![1], vec![0, 1]),
        ] {
            let layout = PaneLayout::new(axis, count, size(px(1400.), px(900.)));
            let at = |f: fn((bool, bool)) -> bool| (0..count).filter(|&i| f(layout.at_top(i))).collect::<Vec<_>>();
            assert_eq!(at(|(_, right)| right), corner, "{axis:?}");
            assert_eq!(at(|(top, _)| top), top, "{axis:?}");
        }
        let tabs = PaneLayout::new(Cols, 2, size(px(300.), px(200.)));
        assert!(tabs.tabs());
        assert_eq!(tabs.at_top(0), (true, true));
    }

    #[test]
    fn dev_ins_291_left_stack_keeps_the_last_pane_full_height_when_it_fits() {
        let room = size(px(1476.), px(1000.));
        let layout = PaneLayout::new(TwoLeft, 3, room);
        let [first, second, last] = [0, 1, 2].map(|i| layout.rect(i));
        assert_eq!(first.left(), second.left());
        assert_eq!(first.size, second.size);
        assert!(first.bottom() < second.top());
        assert!(first.right() < last.left());
        assert_eq!(last.size.height, room.height);
        assert_eq!(last.right(), room.width);
        assert_eq!(PaneLayout::new(Grid, 3, room).rect(0).size.height, room.height);

        let short = PaneLayout::new(TwoLeft, 3, size(room.width, px(430.)));
        assert!(short.rect(1).right() < short.rect(2).left());
        let narrow = PaneLayout::new(TwoLeft, 3, size(px(510.), px(1300.)));
        assert!(narrow.rect(1).bottom() < narrow.rect(2).top());
        assert!(PaneLayout::new(TwoLeft, 3, size(px(510.), px(430.))).tabs());
    }

    #[test]
    fn four_columns_grid_and_tabs_follow_the_space_left_by_the_panels() {
        let for_width = |width| PaneLayout::new(Cols, 4, size(px(width), px(786.)));
        let threshold = 4. * COMPACT_WIDTH + 3. * GAP;
        let wide = for_width(threshold);
        assert_eq!(wide.rect(3).size.width, px(COMPACT_WIDTH));
        assert_eq!(wide.rect(0).top(), wide.rect(3).top());
        let grid = for_width(threshold - 1.);
        assert_eq!(grid.rect(0).left(), grid.rect(2).left());
        assert_eq!(grid.rect(0).top(), grid.rect(1).top());
        assert!(grid.rect(0).bottom() < grid.rect(2).top());
        let tabs = for_width(2. * SPLIT_MIN_WIDTH + GAP - 1.);
        assert!(tabs.tabs());
        assert_eq!(tabs.rect(0).top(), px(SWITCHER + GAP));
        assert_eq!(tabs.rect(0).bottom(), px(786.));
        let short = PaneLayout::new(Grid, 4, size(px(threshold), px(430.)));
        assert_eq!(short.rect(3).size.width, px(COMPACT_WIDTH));
        let narrow = PaneLayout::new(Grid, 4, size(px(510.), px(1300.)));
        assert_eq!(narrow.rect(3).size.width, px(510.));
        assert!(narrow.rect(2).bottom() < narrow.rect(3).top());
    }

    #[test]
    fn drop_targets_match_the_visible_panes_including_three_way_splits() {
        for count in [2, 3, 4] {
            for axis in [Cols, Rows, Grid, TwoLeft] {
                if (axis == Grid && count == 2) || (axis == TwoLeft && count != 3) {
                    continue;
                }
                for (width, height) in [(1042., 786.), (710., 608.), (1475., 1240.)] {
                    let layout = PaneLayout::new(axis, count, size(px(width), px(height)));
                    assert!(!layout.tabs());
                    for i in 0..count {
                        let cell = layout.rect(i);
                        assert_eq!(layout.hit(cell.center()), Some(i));
                        assert!(cell.left() >= px(0.) && cell.top() >= px(0.));
                        assert!(cell.right() <= px(width + 0.001) && cell.bottom() <= px(height + 0.001));
                        for j in 0..i {
                            let other = layout.rect(j);
                            assert!(other.right() < cell.left() || other.bottom() < cell.top());
                        }
                    }
                }
            }
        }
    }
}
