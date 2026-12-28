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

/// « En cours depuis » compte du message qui a ouvert le tour : une consigne reçue pendant qu'il
/// travaille ne le remet pas à zéro, le message suivant si.
#[gpui_kit::test]
fn une_consigne_ne_remet_pas_le_compteur_a_zero(cx: &mut TestAppContext) {
    let s = two(cx);
    act(&s, cx, |s, _| {
        let mut say = |role: Role, turn: Option<i64>, ts_ms: i64| {
            let entries = &mut s.logs.entry(A.into()).or_default().entries;
            let seq = entries.len() as i64 + 1;
            entries.push(Entry { v: 1, seq, ts_ms, turn, role, message: None, content: vec![Block::text("Continue")], origin: None });
            s.working_since(A)
        };
        assert_eq!(say(Role::Assistant, Some(1), 500), None);
        assert_eq!(say(Role::User, Some(1), 1_000), Some(1_000));
        assert_eq!(say(Role::User, Some(2), 20_000), Some(20_000));
        assert_eq!(say(Role::Assistant, Some(2), 25_000), Some(20_000));
        assert_eq!(say(Role::User, Some(2), 33_000), Some(20_000), "première consigne");
        assert_eq!(say(Role::User, Some(2), 40_000), Some(20_000), "seconde consigne");
        assert_eq!(say(Role::User, Some(3), 60_000), Some(60_000));
        // Sans numéro de tour (ancien harness), chaque message en ouvre un, comme dans le fil.
        assert_eq!(say(Role::User, None, 70_000), Some(70_000));
        assert_eq!(say(Role::User, None, 80_000), Some(80_000));
    });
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

#[gpui_kit::test]
fn le_deplacement_de_carte_persiste_et_cede_devant_une_nouvelle_activite(cx: &mut TestAppContext) {
    use crate::derive::DisplayState;
    let store = two(cx);
    act(&store, cx, |s, cx| {
        let cards = [A.to_owned(), B.to_owned()];
        let before = s.catalog[A].clone();
        assert!(!s.move_inbox_card(A, &cards, Some((A, false)), false, cx));
        assert!(!s.move_inbox_card(A, &cards, Some(("absent", false)), false, cx));
        assert!(!s.move_inbox_card(A, &cards, Some((B, false)), true, cx));
        assert!(!s.move_inbox_card(B, &cards, Some((A, true)), false, cx));
        assert!(s.move_inbox_card(B, &cards, Some((A, false)), false, cx));
        assert_eq!(s.catalog[A], before, "la voisine garde son tri automatique");
        let restored = AgentsStore::from_storage(&crate::persist::storage(cx));
        assert_eq!(restored.catalog[B].card_order, s.catalog[B].card_order);
        let placement = restored.catalog[B].card_order.unwrap();
        let section = |activity| {
            let facts = |id: &str| crate::inbox::Facts {
                state: DisplayState::Idle, question: false, pr_done: false, entry: restored.catalog.get(id),
                activity: Some(if id == A { placement.slot } else { activity }),
            };
            crate::inbox::shelves(&cards, facts, |_| None, |_| None, crate::now_ms())
        };
        assert_eq!(section(placement.placed)[0].1, [B, A]);
        assert!(restored.catalog[B].order_at(Some(placement.placed + 1)).is_none());
        assert!(s.move_inbox_card(B, &cards, None, true, cx));
        assert!(s.catalog[B].pinned);
        s.pin_session(B, false, cx);
        assert!(s.catalog[B].card_order.is_none());
    });
}

#[gpui_kit::test]
fn la_date_de_report_survit_a_la_relance_et_le_reveil_est_precis(cx: &mut TestAppContext) {
    let store = two(cx);
    act(&store, cx, |s, cx| {
        let now = crate::now_ms();
        let (day, time) = crate::inbox::snooze_default();
        let until = crate::inbox::custom_snooze(&day, &time, now).unwrap();
        let ids = [B.to_string()];
        assert_eq!(s.snooze_sessions(&ids, now, cx), 0);
        assert!(s.undo.is_none());
        assert_eq!(s.snooze_sessions(&ids, until, cx), 1);
        let mut restored = AgentsStore::from_storage(&crate::persist::storage(cx));
        restored.tasks.insert(B.into(), view(B));
        assert_eq!(restored.next_wake(now), Some(until));
        let facts = restored.inbox_facts(B, crate::derive::DisplayState::Idle, None);
        assert_eq!(facts.shelf(until - 1), Shelf::Snoozed);
        assert_eq!(facts.status(until), Some(RowStatus::Woke));
        assert_eq!(restored.next_wake(until), None);
        assert!(s.undo_arrange(cx));
        assert_eq!(seen(s, B).0, Shelf::Active);
        assert_eq!(AgentsStore::from_storage(&crate::persist::storage(cx)).next_wake(now), None);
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
