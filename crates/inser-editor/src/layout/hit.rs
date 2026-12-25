//! Géométrie du dépôt pendant un glisser (editor/layout/hit.ts) : quelle zone est visée
//! sous le pointeur. Module pur : les rectangles sont mesurés par l'appelant.

use super::tree::{Edge, GroupId, LayoutNode, Rect, can_split, remove_group};

#[derive(Clone, Debug, PartialEq)]
pub enum DropTarget {
    Tabs { group: GroupId, index: usize },
    Edge { group: GroupId, edge: Edge, preview: Rect },
    Center { group: GroupId, preview: Rect },
    None,
}

impl DropTarget {
    pub fn group(&self) -> Option<GroupId> {
        match self {
            DropTarget::Tabs { group, .. } | DropTarget::Edge { group, .. } | DropTarget::Center { group, .. } => {
                Some(*group)
            }
            DropTarget::None => None,
        }
    }
}

/// Ce qui se glisse, vu de la géométrie. `alone` : l'onglet est le seul de son groupe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragSource {
    Tab { group: GroupId, alone: bool },
    Group { group: GroupId },
    File,
}

/// Mesures d'un groupe, dans le repère du pointeur.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct GroupMetrics {
    pub id: GroupId,
    pub rect: Rect,
    pub tabs_rect: Rect,
    pub tab_rects: Vec<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Part de la largeur (ou hauteur) d'un groupe qui compte comme bord.
pub const EDGE_FRACTION: f64 = 0.25;

fn inside(p: Point, r: Rect) -> bool {
    p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height
}

/// Index d'insertion : avant le premier onglet dont le milieu est à droite du point.
fn insert_index(p: Point, tabs: &[Rect]) -> usize {
    tabs.iter().position(|t| t.x + t.width / 2.0 > p.x).unwrap_or(tabs.len())
}

/// Bord le plus proche si le point est dans son quart.
fn near_edge(p: Point, r: Rect) -> Option<Edge> {
    let fx = if r.width > 0.0 { (p.x - r.x) / r.width } else { 0.5 };
    let fy = if r.height > 0.0 { (p.y - r.y) / r.height } else { 0.5 };
    let d = [(Edge::Left, fx), (Edge::Right, 1.0 - fx), (Edge::Top, fy), (Edge::Bottom, 1.0 - fy)];
    let mut best = d[0];
    for e in d {
        if e.1 < best.1 {
            best = e;
        }
    }
    (best.1 < EDGE_FRACTION).then_some(best.0)
}

/// Moitié du groupe du côté `edge` : place du futur groupe.
pub fn half_rect(r: Rect, edge: Edge) -> Rect {
    let (w, h) = (r.width / 2.0, r.height / 2.0);
    match edge {
        Edge::Left => Rect::new(r.x, r.y, w, r.height),
        Edge::Right => Rect::new(r.x + w, r.y, w, r.height),
        Edge::Top => Rect::new(r.x, r.y, r.width, h),
        Edge::Bottom => Rect::new(r.x, r.y + h, r.width, h),
    }
}

/// Zone visée par le point. `tree` et `b` vérifient qu'un bord peut être divisé ; quand
/// la source quitte sa place (groupe déplacé, onglet seul), sur l'arbre sans elle.
pub fn hit_test(point: Point, metrics: &[GroupMetrics], source: DragSource, tree: &LayoutNode, b: Rect) -> DropTarget {
    if matches!(source, DragSource::Group { .. }) && metrics.len() <= 1 {
        return DropTarget::None;
    }
    let own = match source {
        DragSource::Tab { group, .. } | DragSource::Group { group } => Some(group),
        DragSource::File => None,
    };
    let leaves = matches!(source, DragSource::Group { .. } | DragSource::Tab { alone: true, .. });
    let check_tree = match own {
        Some(id) if leaves => remove_group(tree, id).unwrap_or_else(|| tree.clone()),
        _ => tree.clone(),
    };

    // La barre d'onglets passe avant le reste du groupe.
    for m in metrics {
        if !inside(point, m.tabs_rect) {
            continue;
        }
        if matches!(source, DragSource::Group { .. }) {
            return if Some(m.id) == own {
                DropTarget::None
            } else {
                DropTarget::Center { group: m.id, preview: m.rect }
            };
        }
        return DropTarget::Tabs { group: m.id, index: insert_index(point, &m.tab_rects) };
    }

    for m in metrics {
        if !inside(point, m.rect) {
            continue;
        }
        let me = Some(m.id) == own;
        if me && leaves {
            return DropTarget::None;
        }
        // Un fichier lâché sur un groupe vide s'y ouvre : aucun bord proposé.
        let edge = if matches!(source, DragSource::File) && m.tab_rects.is_empty() {
            None
        } else {
            near_edge(point, m.rect)
        };
        if let Some(edge) = edge
            && can_split(&check_tree, m.id, edge, b)
        {
            return DropTarget::Edge { group: m.id, edge, preview: half_rect(m.rect, edge) };
        }
        // Centre de son propre groupe : l'onglet y est déjà.
        if me {
            return DropTarget::None;
        }
        return DropTarget::Center { group: m.id, preview: m.rect };
    }
    DropTarget::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::tree::{Dir, layout_list, single};

    const TAB_H: f64 = 30.0;
    const BOX: Rect = Rect { x: 0.0, y: 0.0, width: 1000.0, height: 600.0 };

    fn g(id: GroupId) -> LayoutNode {
        single(id)
    }
    fn row(children: Vec<LayoutNode>) -> LayoutNode {
        let n = children.len();
        LayoutNode::Split { dir: Dir::Row, children, sizes: vec![1.0 / n as f64; n] }
    }
    fn metrics_for(tree: &LayoutNode, b: Rect, counts: &[(GroupId, usize)]) -> Vec<GroupMetrics> {
        layout_list(tree, b)
            .into_iter()
            .map(|(id, rect)| {
                let n = counts.iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or(1);
                GroupMetrics {
                    id,
                    rect,
                    tabs_rect: Rect::new(rect.x, rect.y, rect.width, TAB_H),
                    tab_rects: (0..n).map(|i| Rect::new(rect.x + i as f64 * 100.0, rect.y, 100.0, TAB_H)).collect(),
                }
            })
            .collect()
    }
    fn two() -> LayoutNode {
        row(vec![g(1), g(2)])
    }
    fn m2() -> Vec<GroupMetrics> {
        metrics_for(&two(), BOX, &[(1, 2), (2, 1)])
    }
    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    const FILE: DragSource = DragSource::File;
    fn tab(group: GroupId, alone: bool) -> DragSource {
        DragSource::Tab { group, alone }
    }
    fn grp(group: GroupId) -> DragSource {
        DragSource::Group { group }
    }
    fn hit(pt: Point, m: &[GroupMetrics], s: DragSource) -> DropTarget {
        hit_test(pt, m, s, &two(), BOX)
    }

    #[test]
    fn barre_d_onglets() {
        let m = m2();
        assert_eq!(hit(p(40.0, 10.0), &m, FILE), DropTarget::Tabs { group: 1, index: 0 });
        assert_eq!(hit(p(60.0, 10.0), &m, FILE), DropTarget::Tabs { group: 1, index: 1 });
        assert_eq!(hit(p(149.0, 10.0), &m, FILE), DropTarget::Tabs { group: 1, index: 1 });
        assert_eq!(hit(p(150.0, 10.0), &m, FILE), DropTarget::Tabs { group: 1, index: 2 });
        assert_eq!(hit(p(900.0, 10.0), &m, tab(1, false)), DropTarget::Tabs { group: 2, index: 1 });
        let e = metrics_for(&two(), BOX, &[(1, 1), (2, 0)]);
        assert_eq!(hit(p(700.0, 10.0), &e, FILE), DropTarget::Tabs { group: 2, index: 0 });
        assert_eq!(hit(p(995.0, 300.0), &e, FILE), DropTarget::Center { group: 2, preview: e[1].rect });
        assert!(matches!(hit(p(995.0, 300.0), &e, tab(1, false)), DropTarget::Edge { .. }));
        assert_eq!(hit(p(995.0, 5.0), &m, FILE), DropTarget::Tabs { group: 2, index: 1 });
        assert_eq!(hit(p(40.0, 10.0), &m, tab(1, false)), DropTarget::Tabs { group: 1, index: 0 });
        assert_eq!(hit(p(700.0, 10.0), &m, tab(2, true)), DropTarget::Tabs { group: 2, index: 1 });
        assert_eq!(hit(p(700.0, 10.0), &m, grp(1)), DropTarget::Center { group: 2, preview: m[1].rect });
        assert_eq!(hit(p(40.0, 10.0), &m, grp(1)), DropTarget::None);
    }

    #[test]
    fn bords() {
        let m = m2();
        let r2 = m[1].rect;
        assert_eq!(
            hit(p(990.0, 300.0), &m, FILE),
            DropTarget::Edge {
                group: 2,
                edge: Edge::Right,
                preview: Rect::new(r2.x + r2.width / 2.0, 0.0, r2.width / 2.0, 600.0)
            }
        );
        assert_eq!(
            hit(p(520.0, 300.0), &m, FILE),
            DropTarget::Edge { group: 2, edge: Edge::Left, preview: Rect::new(r2.x, 0.0, r2.width / 2.0, 600.0) }
        );
        assert_eq!(
            hit(p(750.0, 100.0), &m, FILE),
            DropTarget::Edge { group: 2, edge: Edge::Top, preview: Rect::new(r2.x, 0.0, r2.width, 300.0) }
        );
        assert_eq!(
            hit(p(750.0, 560.0), &m, FILE),
            DropTarget::Edge { group: 2, edge: Edge::Bottom, preview: Rect::new(r2.x, 300.0, r2.width, 300.0) }
        );
        assert!(matches!(hit(p(r2.x + 7.0, 590.0), &m, FILE), DropTarget::Edge { edge: Edge::Left, .. }));
        assert!(matches!(hit(p(560.0, 595.0), &m, FILE), DropTarget::Edge { edge: Edge::Bottom, .. }));
        assert_eq!(hit(p(628.0, 300.0), &m, FILE), DropTarget::Center { group: 2, preview: r2 });
        let b = Rect::new(0.0, 0.0, 700.0, 600.0);
        let m = metrics_for(&two(), b, &[(1, 2), (2, 1)]);
        assert_eq!(hit_test(p(690.0, 300.0), &m, FILE, &two(), b), DropTarget::Center { group: 2, preview: m[1].rect });
        assert!(matches!(hit_test(p(520.0, 590.0), &m, FILE, &two(), b), DropTarget::Edge { .. }));
        let pt = p(690.0, 300.0);
        assert!(matches!(hit_test(pt, &m, tab(1, true), &two(), b), DropTarget::Edge { group: 2, edge: Edge::Right, .. }));
        assert!(matches!(hit_test(pt, &m, grp(1), &two(), b), DropTarget::Edge { group: 2, edge: Edge::Right, .. }));
        assert!(matches!(hit_test(pt, &m, tab(1, false), &two(), b), DropTarget::Center { group: 2, .. }));
    }

    #[test]
    fn centre_et_exclusions() {
        let m = m2();
        assert_eq!(hit(p(750.0, 300.0), &m, tab(1, false)), DropTarget::Center { group: 2, preview: m[1].rect });
        assert_eq!(hit(p(750.0, 300.0), &m, grp(1)), DropTarget::Center { group: 2, preview: m[1].rect });
        assert_eq!(hit(p(250.0, 300.0), &m, tab(1, false)), DropTarget::None);
        assert!(matches!(hit(p(480.0, 300.0), &m, tab(1, false)), DropTarget::Edge { group: 1, edge: Edge::Right, .. }));
        assert!(matches!(hit(p(10.0, 300.0), &m, tab(1, false)), DropTarget::Edge { group: 1, edge: Edge::Left, .. }));
        let b = Rect::new(0.0, 0.0, 700.0, 600.0);
        let mm = metrics_for(&two(), b, &[(1, 2), (2, 1)]);
        assert_eq!(hit_test(p(340.0, 300.0), &mm, tab(1, false), &two(), b), DropTarget::None);
        for pt in [p(250.0, 300.0), p(10.0, 300.0), p(250.0, 590.0)] {
            assert_eq!(hit(pt, &m, tab(1, true)), DropTarget::None);
            assert_eq!(hit(pt, &m, grp(1)), DropTarget::None);
        }
        assert!(matches!(hit(p(750.0, 300.0), &m, tab(1, true)), DropTarget::Center { group: 2, .. }));
        let one = g(1);
        let m1 = metrics_for(&one, BOX, &[(1, 3)]);
        for pt in [p(10.0, 10.0), p(500.0, 300.0), p(990.0, 300.0), p(500.0, 590.0)] {
            assert_eq!(hit_test(pt, &m1, grp(1), &one, BOX), DropTarget::None);
        }
        let m1 = metrics_for(&one, BOX, &[(1, 1)]);
        assert!(matches!(hit_test(p(500.0, 300.0), &m1, FILE, &one, BOX), DropTarget::Center { group: 1, .. }));
        assert!(matches!(hit_test(p(990.0, 300.0), &m1, FILE, &one, BOX), DropTarget::Edge { edge: Edge::Right, .. }));
        assert_eq!(hit_test(p(500.0, 10.0), &m1, FILE, &one, BOX), DropTarget::Tabs { group: 1, index: 1 });
        assert_eq!(hit(p(500.0, 300.0), &m, FILE), DropTarget::None);
        assert_eq!(hit(p(-5.0, 300.0), &m, FILE), DropTarget::None);
        assert_eq!(hit(p(300.0, 700.0), &m, FILE), DropTarget::None);
        assert_eq!(hit(p(300.0, 300.0), &[], FILE), DropTarget::None);
    }

    #[test]
    fn trois_groupes_le_voisin_reprend_la_place() {
        let three = row(vec![g(1), g(3), g(2)]);
        let m = metrics_for(&three, BOX, &[(1, 1), (2, 1), (3, 1)]);
        let r3 = m.iter().find(|x| x.id == 3).unwrap().rect;
        assert_eq!(
            hit_test(p(r3.x + r3.width - 5.0, 300.0), &m, grp(2), &three, BOX),
            DropTarget::Edge {
                group: 3,
                edge: Edge::Right,
                preview: Rect::new(r3.x + r3.width / 2.0, 0.0, r3.width / 2.0, 600.0)
            }
        );
        let r1 = m.iter().find(|x| x.id == 1).unwrap().rect;
        assert!(matches!(hit_test(p(r1.x + 5.0, 300.0), &m, grp(2), &three, BOX), DropTarget::Center { .. }));
    }
}
