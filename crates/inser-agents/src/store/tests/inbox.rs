//! Ce que la liste retient d'une session quand un tour commence, finit ou qu'on la regarde.

use super::common::*;
use crate::harness::{Block, Entry, Role, TaskState, Update};
use crate::inbox::{FOREVER, RowStatus, Shelf};
use crate::store::{AgentsStore, View};
use gpui_kit::{Context, Entity, TestAppContext};

fn two(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        for id in [A, B] {
            s.tasks.insert(id.into(), view(id));
        }
        s.view = View::Sessions;
        s.open_session(A, false, cx);
        // Remises en vue : leur âge ne les range pas.
        s.unsettle_sessions(&[A.into(), B.into()], cx);
    });
    s
}

/// L'état d'une session change ; un tour qui part laisse son message au journal, comme en vrai.
fn state(s: &mut AgentsStore, id: &str, state: TaskState, cx: &mut Context<AgentsStore>) {
    if state == TaskState::Running {
        let entries = &mut s.logs.entry(id.into()).or_default().entries;
        let seq = entries.len() as i64 + 1;
        entries.push(Entry { v: 1, seq, ts_ms: crate::now_ms(), turn: None, role: Role::User, message: None, content: vec![Block::text("Continue")], origin: None });
    }
    s.on_update(Update::Status { task_id: id.into(), state, error: None }, cx);
}

fn seen(s: &AgentsStore, id: &str) -> (Shelf, Option<RowStatus>) {
    let now = crate::now_ms();
    let facts = s.inbox_facts(id, crate::derive::display_state(s.tasks[id].state, s.waiting(id)), None);
    (facts.shelf(now), facts.status(now))
}

/// Un tour fini hors de l'écran se signale « Terminée » ; sous les yeux, non ; arrêté par
/// l'utilisateur, non plus.
#[gpui_kit::test]
async fn un_tour_fini_hors_de_l_ecran_se_signale(cx: &mut TestAppContext) {
    let s = two(cx);
    act(&s, cx, |s, cx| {
        for id in [A, B] {
            state(s, id, TaskState::Running, cx);
            assert_eq!(seen(s, id), (Shelf::Working, Some(RowStatus::Working)));
            state(s, id, TaskState::Idle, cx);
        }
        assert_eq!(seen(s, A), (Shelf::Active, None), "à l'écran");
        assert_eq!(seen(s, B), (Shelf::Active, Some(RowStatus::Done)));
        s.open_session(B, false, cx);
        assert_eq!(seen(s, B), (Shelf::Active, None), "ouverte, elle est lue");
        // La fenêtre n'a plus le focus : ce qu'elle montre n'est pas lu pour autant.
        s.set_window_focused(false, cx);
        state(s, B, TaskState::Running, cx);
        state(s, B, TaskState::Idle, cx);
        assert_eq!(seen(s, B).1, Some(RowStatus::Done));
        s.set_window_focused(true, cx);
        assert_eq!(seen(s, B).1, None);
        state(s, A, TaskState::Running, cx);
        s.rt.user_stops.insert(A.into());
        state(s, A, TaskState::Idle, cx);
        assert_eq!(seen(s, A).1, None, "arrêtée par l'utilisateur");
    });
}

/// Un nouveau tour sort la session de « Classées » et de « Reportées » ; l'ouvrir ne le fait pas.
#[gpui_kit::test]
async fn un_nouveau_tour_remet_la_session_en_vue(cx: &mut TestAppContext) {
    let s = two(cx);
    act(&s, cx, |s, cx| {
        let b = [B.to_string()];
        assert_eq!(s.settle_sessions(&b, cx), 1);
        assert_eq!(seen(s, B).0, Shelf::Settled);
        s.open_session(B, false, cx);
        state(s, B, TaskState::Starting, cx);
        state(s, B, TaskState::Idle, cx);
        assert_eq!(seen(s, B).0, Shelf::Settled, "ouvrir prépare le moteur, sans la remettre en vue");
        state(s, B, TaskState::Running, cx);
        state(s, B, TaskState::Idle, cx);
        assert_eq!(seen(s, B).0, Shelf::Active);
        assert_eq!(s.snooze_sessions(&b, FOREVER, cx), 1);
        assert_eq!(seen(s, B).0, Shelf::Snoozed);
        s.wake_sessions(&b, cx);
        assert_eq!(seen(s, B).0, Shelf::Active);
    });
}

/// Une session qui travaille ne se classe pas ; « Annuler » ne rend que ce qui a bougé, et
/// l'annulation expire.
#[gpui_kit::test]
async fn annuler_rend_les_sessions_rangees(cx: &mut TestAppContext) {
    let s = two(cx);
    let both = [A.to_string(), B.to_string()];
    act(&s, cx, |s, cx| {
        state(s, A, TaskState::Running, cx);
        assert_eq!(s.settle_sessions(&both, cx), 1);
        assert_eq!(s.undo.as_ref().map(|u| u.label.as_str()), Some("Settled"));
        assert_eq!((seen(s, A).0, seen(s, B).0), (Shelf::Working, Shelf::Settled));
        assert!(s.undo_arrange(cx));
        assert_eq!(seen(s, B).0, Shelf::Active);
        assert!(!s.undo_arrange(cx));
        s.settle_sessions(&both, cx);
    });
    cx.executor().advance_clock(crate::store::inbox::UNDO_FOR + std::time::Duration::from_millis(10));
    cx.run_until_parked();
    act(&s, cx, |s, _| assert!(s.undo.is_none()));
}
