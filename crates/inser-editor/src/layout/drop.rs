//! Ce que fait un dépôt (editor/layout/drop.ts) : la zone visée et l'objet glissé donnent
//! une action du store. Module pur.

use inser_ui::workspace::FileKey;

use super::hit::{DragSource, DropTarget, GroupMetrics};
use super::tree::{Edge, GroupId, Rect};
use crate::model::{TabDestination, TabKey};

/// Ce qui se glisse : un onglet (`alone` : seul de son groupe), un groupe entier
/// (poignée `⠿`) ou un fichier de l'explorateur.
#[derive(Clone, Debug, PartialEq)]
pub enum DragItem {
    Tab { group: GroupId, tab: TabKey, alone: bool },
    Group { group: GroupId },
    File { file: FileKey },
}

impl DragItem {
    pub fn source(&self, copy: bool) -> DragSource {
        match self {
            // Une copie ne quitte pas son groupe : il garde ses bords.
            DragItem::Tab { group, alone, .. } => DragSource::Tab { group: *group, alone: *alone && !copy },
            DragItem::Group { group } => DragSource::Group { group: *group },
            DragItem::File { .. } => DragSource::File,
        }
    }
}

/// Place d'un fichier déposé.
#[derive(Clone, Debug, PartialEq)]
pub enum FilePlace {
    Index(usize),
    Edge(Edge),
    Center,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DropAction {
    None,
    MoveTab { from: GroupId, tab: TabKey, to: TabDestination, copy: bool },
    MoveGroup { id: GroupId, target: GroupId, edge: Edge },
    MergeGroup { id: GroupId, into: GroupId },
    OpenFile { file: FileKey, group: GroupId, place: FilePlace },
}

/// Action d'un dépôt de `item` sur `target` ; `copy` (Ctrl) ne vaut que pour un onglet.
pub fn drop_action(item: &DragItem, target: &DropTarget, copy: bool) -> DropAction {
    let (group, place) = match target {
        DropTarget::None => return DropAction::None,
        DropTarget::Tabs { group, index } => (*group, FilePlace::Index(*index)),
        DropTarget::Edge { group, edge, .. } => (*group, FilePlace::Edge(*edge)),
        DropTarget::Center { group, .. } => (*group, FilePlace::Center),
    };
    match item {
        DragItem::Tab { group: from, tab, .. } => {
            let to = match place {
                FilePlace::Index(i) => TabDestination::Index(group, i),
                FilePlace::Edge(e) => TabDestination::Edge(group, e),
                FilePlace::Center => TabDestination::Center(group),
            };
            DropAction::MoveTab { from: *from, tab: tab.clone(), to, copy }
        }
        DragItem::Group { group: id } => {
            if group == *id {
                return DropAction::None;
            }
            match target {
                DropTarget::Edge { edge, .. } => DropAction::MoveGroup { id: *id, target: group, edge: *edge },
                _ => DropAction::MergeGroup { id: *id, into: group },
            }
        }
        DragItem::File { file } => DropAction::OpenFile { file: file.clone(), group, place },
    }
}

/// Hauteur d'un onglet, pour le repère d'une barre vide.
const TAB_HEIGHT: f64 = 28.0;

/// Repère vertical d'insertion dans une barre d'onglets (2 px), au milieu de l'espace
/// entre deux onglets ; borné à la partie visible de la barre.
pub fn marker_rect(target: &DropTarget, metrics: &[GroupMetrics]) -> Option<Rect> {
    let DropTarget::Tabs { group, index } = target else { return None };
    let m = metrics.iter().find(|g| g.id == *group)?;
    let tabs = &m.tab_rects;
    let bar = m.tabs_rect;
    let (y, height) = match tabs.first() {
        Some(r) => (r.y, r.height),
        None => (bar.y + (bar.height - TAB_HEIGHT) / 2.0, TAB_HEIGHT),
    };
    let mut x = if *index < tabs.len() {
        let next = tabs[*index];
        match index.checked_sub(1).and_then(|i| tabs.get(i)) {
            Some(prev) => (prev.x + prev.width + next.x) / 2.0,
            None => next.x - 2.0,
        }
    } else {
        tabs.last().map(|l| l.x + l.width + 2.0).unwrap_or(bar.x + 2.0)
    };
    x = x.max(bar.x + 1.0).min(bar.x + bar.width - 1.0);
    Some(Rect::new(x - 1.0, y, 2.0, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x, y, w, h)
    }
    fn tab() -> DragItem {
        DragItem::Tab { group: 1, tab: TabKey::File(FileKey::local("/a.rs")), alone: false }
    }
    fn file() -> DragItem {
        DragItem::File { file: FileKey::local("/b.rs") }
    }
    const GROUP: DragItem = DragItem::Group { group: 1 };
    const TABS: DropTarget = DropTarget::Tabs { group: 2, index: 1 };
    fn edge() -> DropTarget {
        DropTarget::Edge { group: 2, edge: Edge::Right, preview: r(50.0, 0.0, 50.0, 100.0) }
    }
    fn center() -> DropTarget {
        DropTarget::Center { group: 2, preview: r(0.0, 0.0, 100.0, 100.0) }
    }

    #[test]
    fn actions_de_depot() {
        assert_eq!(drop_action(&tab(), &DropTarget::None, false), DropAction::None);
        assert_eq!(drop_action(&GROUP, &DropTarget::None, false), DropAction::None);
        assert_eq!(drop_action(&file(), &DropTarget::None, false), DropAction::None);
        assert_eq!(
            drop_action(&tab(), &TABS, false),
            DropAction::MoveTab {
                from: 1,
                tab: TabKey::File(FileKey::local("/a.rs")),
                to: TabDestination::Index(2, 1),
                copy: false
            }
        );
        assert!(matches!(drop_action(&tab(), &edge(), false), DropAction::MoveTab { to: TabDestination::Edge(2, Edge::Right), .. }));
        assert!(matches!(drop_action(&tab(), &center(), false), DropAction::MoveTab { to: TabDestination::Center(2), .. }));
        assert!(matches!(drop_action(&tab(), &center(), true), DropAction::MoveTab { copy: true, .. }));
        assert!(matches!(
            drop_action(&tab(), &DropTarget::Tabs { group: 1, index: 0 }, false),
            DropAction::MoveTab { from: 1, to: TabDestination::Index(1, 0), .. }
        ));
        assert_eq!(drop_action(&GROUP, &edge(), false), DropAction::MoveGroup { id: 1, target: 2, edge: Edge::Right });
        assert_eq!(drop_action(&GROUP, &center(), false), DropAction::MergeGroup { id: 1, into: 2 });
        assert_eq!(drop_action(&GROUP, &TABS, false), DropAction::MergeGroup { id: 1, into: 2 });
        assert_eq!(
            drop_action(&GROUP, &DropTarget::Center { group: 1, preview: r(0.0, 0.0, 1.0, 1.0) }, false),
            DropAction::None
        );
        assert_eq!(drop_action(&GROUP, &center(), true), DropAction::MergeGroup { id: 1, into: 2 });
        assert_eq!(
            drop_action(&file(), &center(), true),
            DropAction::OpenFile { file: FileKey::local("/b.rs"), group: 2, place: FilePlace::Center }
        );
        assert!(matches!(drop_action(&file(), &TABS, false), DropAction::OpenFile { group: 2, place: FilePlace::Index(1), .. }));
        assert!(matches!(drop_action(&file(), &edge(), false), DropAction::OpenFile { place: FilePlace::Edge(Edge::Right), .. }));
    }

    #[test]
    fn repere_d_insertion() {
        let metrics = vec![
            GroupMetrics {
                id: 2,
                rect: r(0.0, 0.0, 400.0, 300.0),
                tabs_rect: r(30.0, 0.0, 370.0, 36.0),
                tab_rects: vec![r(30.0, 4.0, 80.0, 28.0), r(114.0, 4.0, 60.0, 28.0)],
            },
            GroupMetrics { id: 3, rect: r(400.0, 0.0, 400.0, 300.0), tabs_rect: r(430.0, 0.0, 370.0, 36.0), tab_rects: vec![] },
        ];
        assert_eq!(marker_rect(&DropTarget::Tabs { group: 2, index: 1 }, &metrics), Some(r(111.0, 4.0, 2.0, 28.0)));
        assert_eq!(marker_rect(&DropTarget::Tabs { group: 2, index: 0 }, &metrics), Some(r(30.0, 4.0, 2.0, 28.0)));
        assert_eq!(marker_rect(&DropTarget::Tabs { group: 2, index: 2 }, &metrics), Some(r(175.0, 4.0, 2.0, 28.0)));
        assert_eq!(marker_rect(&DropTarget::Tabs { group: 3, index: 0 }, &metrics), Some(r(431.0, 4.0, 2.0, 28.0)));
        assert_eq!(marker_rect(&center(), &metrics), None);
        assert_eq!(marker_rect(&DropTarget::Tabs { group: 9, index: 0 }, &metrics), None);
    }
}
