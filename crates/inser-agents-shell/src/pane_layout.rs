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
            Layout::Grid => false,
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
        Self { axis, count, room, bands }
    }

    pub fn tabs(self) -> bool {
        self.count > 1 && self.bands == 1
    }

    /// En grille impaire, le premier volet prend la bande entière.
    pub fn rect(self, position: usize) -> Bounds<Pixels> {
        if self.tabs() || self.count < 2 {
            let top = if self.tabs() { px(SWITCHER + GAP) } else { px(0.) };
            return Bounds::new(point(px(0.), top), size(self.room.width, (self.room.height - top).max(px(0.))));
        }
        let (band, inner, length) = if self.bands == self.count {
            (position, 0, 1)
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
        let (x, width) = slice(self.room.width, col, cols);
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
    use Layout::{Cols, Grid, Rows};

    /// Une seule rangée de commandes : celle du volet en haut à droite, quelle que soit la disposition.
    #[test]
    fn one_pane_owns_the_top_right_corner() {
        for (axis, count, corner, top) in [
            (Layout::One, 1, vec![0], vec![0]),
            (Cols, 2, vec![1], vec![0, 1]),
            (Rows, 2, vec![0], vec![0]),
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
            for axis in [Cols, Rows, Grid] {
                if axis == Grid && count == 2 {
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
