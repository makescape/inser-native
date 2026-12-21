//! Déplacements entre fenêtres, sans ouvrir de fenêtre native.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{Entity, TestAppContext};

use super::common::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::compose::queue::Hold;
use crate::store::{AgentsEvent, AgentsStore, Layout, SessionEdge, View};

fn workspace(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let store = fresh(cx);
    with_panes(&store, cx);
    act(&store, cx, |s, _| {
        for id in [A, B, C] {
            s.logs.entry(id.into()).or_default().loaded = true;
        }
    });
    store
}

#[gpui_kit::test]
fn rouvrir_le_fil_detache_active_sa_fenetre_sans_naviguer(cx: &mut TestAppContext) {
    let store = workspace(cx);
    let focus = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|cx| {
        let focus = focus.clone();
        cx.subscribe(&store, move |_, ev: &AgentsEvent, _| {
            if let AgentsEvent::FocusDetached(id) = ev {
                focus.borrow_mut().push(id.clone());
            }
        })
    });
    act(&store, cx, |s, cx| {
        s.set_layout(Layout::One, cx);
        s.mark_unread(B, cx);
        assert!(s.detach_session(B, cx));
        assert!(!s.detach_session(B, cx));
        assert_eq!(s.panes, [A]);
        assert!(s.is_detached(B) && !s.catalog.contains_key(B));
        assert!(s.listed_tasks().iter().any(|task| task.task_id == B));
        s.show_board(cx);
        let before = (s.screen(), s.past.clone(), s.future.clone());
        s.mark_unread(B, cx);
        s.mark_read(B, cx);
        assert!(!s.catalog.contains_key(B));
        s.mark_unread(B, cx);
        s.open_session(B, false, cx);
        assert!(!s.catalog.contains_key(B));
        s.open_session(B, true, cx);
        assert_eq!((s.screen(), s.past.clone(), s.future.clone()), before);
    });
    assert_eq!(focus.borrow().as_slice(), [B, B]);
    let again = AgentsStore::from_storage(&cx.update(|cx| crate::persist::storage(cx)));
    assert!(!again.is_detached(B));
    assert_eq!(again.panes, [A]);
}

#[gpui_kit::test]
fn fermer_la_fenetre_preserve_la_session_sa_file_et_son_brouillon(cx: &mut TestAppContext) {
    let store = workspace(cx);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(A, Draft::text("à terminer"), cx));
    act(&store, cx, |s, cx| {
        s.active = 1;
        s.queues.entry(A.into()).or_default().hold = Some(Hold::Failed);
        assert!(s.detach_session(A, cx));
        assert_eq!(s.panes, [B]);
        assert_eq!(s.active, 0);
        assert!(s.forget_detached(A, cx));
        assert!(!s.forget_detached(A, cx));
        assert_eq!(s.panes, [B]);
        assert!(s.tasks.contains_key(A) && s.logs[A].loaded);
        assert_eq!(s.queues[A].hold, Some(Hold::Failed));
        s.open_session(A, false, cx);
        assert_eq!(s.shown_panes(), [A]);
    });
    assert_eq!(
        drafts.read_with(cx, |d, _| d.draft(A)),
        Draft::text("à terminer")
    );
}

#[gpui_kit::test]
fn historique_et_division_ecartent_les_fils_detaches(cx: &mut TestAppContext) {
    let store = workspace(cx);
    act(&store, cx, |s, cx| {
        s.active = 1;
        s.open_session(C, false, cx);
        assert!(s.detach_session(B, cx));
        s.go_back(cx);
        assert_eq!(s.panes, [A]);
        assert_eq!(s.active, 0);
        s.go_forward(cx);
        assert_eq!(s.panes, [A, C]);
        assert!(s.detach_session(C, cx));
        s.set_layout(Layout::Rows, cx);
        s.split_pane(0, cx);
        assert_eq!(s.panes, [A]);
        assert!(s.forget_detached(B, cx));
        s.split_pane(0, cx);
        assert_eq!(s.panes, [A, B]);
        s.close_pane(1, cx);
        s.set_layout(Layout::Cols, cx);
        assert_eq!(s.panes, [A, B]);
    });
}

#[gpui_kit::test]
fn le_bord_fixe_la_position_du_fil_et_conserve_le_volet_actif(cx: &mut TestAppContext) {
    use SessionEdge::*;

    let store = workspace(cx);
    act(&store, cx, |s, cx| {
        for (edge, layout, panes, active) in [
            (Left, Layout::Cols, [C, A, B], 0),
            (Right, Layout::Cols, [A, B, C], 2),
            (Top, Layout::Rows, [C, A, B], 0),
            (Bottom, Layout::Rows, [A, B, C], 2),
        ] {
            s.panes = vec![A.into(), B.into()];
            s.active = 1;
            assert!(s.detach_session(C, cx));
            assert!(s.dock_session(C, Some(edge), cx));
            assert_eq!(s.layout, layout);
            assert_eq!(s.shown_panes(), panes);
            assert_eq!(s.active, active);
            assert!(!s.is_detached(C));
            assert!(s.listed_tasks().iter().any(|task| task.task_id == A));
        }
        // Déplacer l'actif, puis un dépôt de la liste au centre.
        assert!(s.dock_session(C, Some(Left), cx));
        assert_eq!(s.panes, [C, A, B]);
        s.close_pane(1, cx);
        assert!(s.dock_session(A, None, cx));
        assert_eq!(s.panes, [A, B]);
        s.new_session(None, cx);
        assert!(s.dock_session(C, Some(Bottom), cx));
        assert_eq!(s.panes, [C]);
        assert_eq!(s.active, 0);
    });
}

#[gpui_kit::test]
fn un_depot_perime_ne_rouvre_pas_une_archive(cx: &mut TestAppContext) {
    let store = workspace(cx);
    act(&store, cx, |s, cx| {
        assert!(s.detach_session(C, cx));
        assert!(s.archive_session(C, cx));
        assert!(!s.is_detached(C));
        s.show_board(cx);
        for id in [C, "absent"] {
            assert!(!s.detach_session(id, cx));
            assert!(!s.dock_session(id, Some(SessionEdge::Top), cx));
        }
        assert_eq!(s.view, View::Board);
        assert_eq!(s.panes, [A, B]);
        assert!(s.detach_session(A, cx));
        assert!(s.detach_session(B, cx));
        s.archive_sessions(&[A.to_string(), B.to_string()], cx);
        assert!(!s.is_detached(A) && !s.is_detached(B));
    });
}

#[gpui_kit::test]
fn ouvrir_le_travailleur_ou_la_bifurcation_active_une_seule_fenetre(cx: &mut TestAppContext) {
    let store = workspace(cx);
    let events = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|cx| {
        let events = events.clone();
        cx.subscribe(&store, move |_, ev: &AgentsEvent, _| {
            if matches!(ev, AgentsEvent::FocusMain | AgentsEvent::FocusDetached(_)) {
                events.borrow_mut().push(ev.clone());
            }
        })
    });
    act(&store, cx, |s, cx| {
        s.open_related_session(A, B, cx);
        assert!(s.detach_session(A, cx));
        s.open_related_session(A, C, cx);
        assert_eq!(s.panes, [C]);
        assert!(s.detach_session(B, cx));
        s.open_related_session(A, B, cx);
        assert_eq!(s.panes, [C]);
        assert!(s.archive_session(B, cx));
        s.open_related_session(A, B, cx);
        s.open_related_session(A, "supprimée", cx);
        assert_eq!(s.panes, [C]);
        assert!(s.is_detached(A));
    });
    assert_eq!(
        events.borrow().as_slice(),
        [AgentsEvent::FocusMain, AgentsEvent::FocusDetached(B.into())]
    );
}

#[gpui_kit::test]
fn les_outils_du_fil_detache_laissent_le_panneau_principal_intact(cx: &mut TestAppContext) {
    use crate::review::links::file_link;
    use crate::review::open::{open_agents, open_file_link, open_mission};
    use crate::review::tabs::{ReviewTab, ReviewTabs, active_tab};

    let store = workspace(cx);
    let tabs = cx.update(ReviewTabs::global);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|cx| {
        let requests = requests.clone();
        cx.subscribe(&store, move |_, ev: &AgentsEvent, _| match ev {
            AgentsEvent::DetachedContext { task_id, open } => {
                assert_eq!(task_id, C);
                requests.borrow_mut().push(*open);
            }
            AgentsEvent::FocusMain => panic!("le panneau appartient à la fenêtre du fil"),
            _ => {}
        })
    });
    act(&store, cx, |s, cx| {
        s.active = 1;
        assert!(s.detach_session(C, cx));
        s.tasks.insert("side".into(), view("side"));
        s.catalog = crate::catalog::set_side(&s.catalog, "side", Some(C));
        assert!(!s.can_move_session("side"));
        s.show_changes(C, Some("a.rs".into()), cx);
        let tick = s.changes_focus.as_ref().unwrap().tick;
        s.show_changes(C, Some("b.rs".into()), cx);
        let next = s.changes_focus.as_ref().unwrap();
        assert_eq!(
            (next.task_id.as_str(), next.path.as_deref(), next.tick),
            (C, Some("b.rs"), tick + 1)
        );
    });
    cx.update(|cx| {
        open_file_link(C, &file_link("README.md#L3").unwrap(), cx);
        assert_eq!(*active_tab(&tabs.read(cx).tabs(C)), ReviewTab::Files);
        open_agents(C, Some("worker"), cx);
        assert_eq!(
            *active_tab(&tabs.read(cx).tabs(C)),
            ReviewTab::Agents {
                agent: Some("worker".into()), turn: None
            }
        );
        open_mission(C, "appel", Some(2), cx);
        assert_eq!(
            *active_tab(&tabs.read(cx).tabs(C)),
            ReviewTab::Mission {
                call: Some("appel".into()),
                turn: Some(2)
            }
        );
        crate::settings::session_link::open_task("side", cx);
        assert_eq!(*active_tab(&tabs.read(cx).tabs(C)), ReviewTab::Side);
    });
    act(&store, cx, |s, cx| {
        assert!(!s.context_open);
        s.set_context_open(true, cx);
        s.set_session_context(C, false, cx);
        assert!(s.context_open && s.is_detached(C));
        assert_eq!(s.panes, [A, B]);
        assert_eq!(s.active, 1);
    });
    assert_eq!(
        requests.borrow().as_slice(),
        [true, true, true, true, true, true, false]
    );
}
