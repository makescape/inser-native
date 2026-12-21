//! La carte de proposition de plan dans deux fenêtres : même proposition, même note, même verrou ;
//! le passage en Auto demande un consentement propre à la vue.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use gpui_kit::{AnyWindowHandle, Focusable as _, TestAppContext, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{
    HarnessClient, PlanDecisionKind, SessionProtocols, TaskView, set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{HarnessLink, PlanAttempt, PlanReading, PlanSlot, PlanStale};
use serde_json::{Value, json};

use super::*;

const TASK: &str = "desk-1795942800000-abc123";

fn plan() -> ProposedPlan {
    ProposedPlan {
        task_id: TASK.into(),
        turn: 1,
        seq: 7,
        plan_id: format!("plan-{}", "1a2b3c4d".repeat(8)),
        text: "1. Lire le schéma\n2. Écrire la migration".into(),
        engine: "codex".into(),
        revision: "c0ffee1234".into(),
    }
}

fn task(state: TaskState) -> TaskView {
    TaskView {
        task_id: TASK.into(),
        repo: "C:/Projets/inser".into(),
        engine: "codex".into(),
        account: None,
        instance: "codex".into(),
        isolation: None,
        state,
        error: None,
    }
}

/// Un store prêt à décider sur la version `plan()`.
fn offered(store: &mut AgentsStore) {
    store.connected = true;
    store.link = HarnessLink::Ready;
    store.rpc_protocol = Some(4);
    store.session_protocols = SessionProtocols {
        plan_decision_protocol: Some(1),
        ..Default::default()
    };
    store.harness_methods = Some(HashSet::from(["harness_plan_decide".to_string()]));
    store.tasks.insert(TASK.into(), task(TaskState::Idle));
    let reading = PlanReading {
        latest: Some(plan()),
        ..Default::default()
    };
    store.plans.insert(
        TASK.into(),
        PlanSlot {
            reading: Some(reading),
            ..Default::default()
        },
    );
}

type CardWindow = (AnyWindowHandle, Entity<PlanCard>);

fn two_windows(
    cx: &mut TestAppContext,
) -> (
    CardWindow,
    CardWindow,
    Entity<AgentsStore>,
    Arc<Mutex<Vec<Value>>>,
) {
    let mock = MockHarness::new(MockOptions::instant());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen = sent.clone();
    mock.set_override(
        "harness_plan_decide",
        Some(Arc::new(move |params, _| {
            seen.lock().unwrap().push(params);
            Box::pin(async { Ok(Value::Null) })
        })),
    );
    // Le journal de la proposition injectée : relu après la décision, le tour suivant pas encore parti.
    let p = plan();
    let journal = json!([
        {"seq": 1, "tsMs": 1, "taskId": TASK, "kind": "task.created", "payload": {"permissionMode": "plan"}},
        {"seq": p.seq, "tsMs": 2, "taskId": TASK, "turn": p.turn, "kind": "plan.proposed",
            "payload": {"planId": p.plan_id, "text": p.text, "engine": p.engine, "revision": p.revision}},
        {"seq": p.seq + 1, "tsMs": 3, "taskId": TASK, "turn": p.turn, "kind": "turn.finished", "payload": {"checkpoint": p.revision}},
    ]);
    mock.set_override(
        "harness_journal",
        Some(Arc::new(move |_, _| {
            let journal = journal.clone();
            Box::pin(async move { Ok(journal) })
        })),
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            offered(&mut s);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let open = |cx: &mut App| {
            let store = store.clone();
            gpui_kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| PlanCard::new(TASK.into(), store, w, cx))
            })
            .unwrap()
        };
        (open(cx), open(cx), store, sent)
    })
}

#[gpui_kit::test]
fn deux_fenetres_une_note_un_verrou_et_un_consentement_par_vue(cx: &mut TestAppContext) {
    let ((a, left), (b, right), store, sent) = two_windows(cx);
    let id = plan().plan_id;
    // Contenu, version, effets des deux décisions : les mêmes dans les deux fenêtres.
    for window in [a, b] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("plan-text").label(),
                Some("1. Lire le schéma\n2. Écrire la migration")
            );
            assert!(w.find("plan-version").label().unwrap().contains("1a2b3c4d"));
            assert_eq!(w.find("plan-keep").label(), Some("Keep planning"));
            assert_eq!(
                w.find("plan-approve").label(),
                Some("Approve and switch to Auto…")
            );
            assert!(w.try_find("plan-effect").is_some());
        })
        .unwrap();
    }
    // La note saisie dans une fenêtre est celle de l'autre.
    cx.update_window(a, |_, w, cx| {
        let field = left.read(cx).input.clone();
        w.focus(&field.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("préserve la migration", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        store.read_with(cx, |s, _| s.plan_note(TASK).to_string()),
        "préserve la migration"
    );
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            right.read(cx).input.read(cx).value().as_ref(),
            "préserve la migration"
        );
        assert!(w.find("plan-note-count").label().unwrap().contains("22"));
    })
    .unwrap();
    // « Approuver » demande d'abord une confirmation, dans cette vue seulement.
    cx.update_window(a, |_, w, cx| {
        w.click("plan-approve", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("plan-confirm").label(),
            Some("Approve and switch to Auto")
        );
        assert!(
            w.find("plan-consent")
                .label()
                .unwrap()
                .contains("note is not sent")
        );
    })
    .unwrap();
    assert!(sent.lock().unwrap().is_empty());
    assert!(right.read_with(cx, |v, _| v.confirming.is_none()));
    // L'autre fenêtre demande une révision : un seul envoi, avec la note, sans mode.
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        w.click("plan-keep", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        sent.lock().unwrap().clone(),
        vec![
            json!({"taskId": TASK, "planId": id, "decision": "keep_planning", "note": "préserve la migration"})
        ]
    );
    // La confirmation tardive de la première fenêtre ne part pas : le verrou est partagé.
    left.update(cx, |v, cx| {
        v.confirming = Some(id.clone());
        v.approve(id.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(sent.lock().unwrap().len(), 1);
    for window in [a, b] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("plan-approve").is_none() && w.try_find("plan-confirm").is_none());
            assert!(
                w.find("plan-status")
                    .label()
                    .unwrap()
                    .contains("Revision received")
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn une_note_trop_longue_bloque_la_revision_et_reste_dans_le_champ(cx: &mut TestAppContext) {
    let ((a, _), _, store, sent) = two_windows(cx);
    let long = format!("{}a", "é".repeat(2048));
    store.update(cx, |s, cx| s.set_plan_note(TASK, long.clone(), cx));
    cx.update_window(a, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("plan-note-error").label().unwrap().contains("4,096"));
        assert!(w.find("plan-note-count").label().unwrap().contains("4097"));
        w.click("plan-keep", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(sent.lock().unwrap().is_empty());
    assert_eq!(
        store.read_with(cx, |s, _| s.plan_note(TASK).to_string()),
        long
    );
}

#[test]
fn etat_montre_selon_la_proposition_la_tentative_et_le_tour() {
    let mut store = AgentsStore::empty();
    assert_eq!(plan_view(&store, TASK), None);
    offered(&mut store);
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Awaiting { decidable: true })
    );
    // Un tour en cours : la version n'est plus décidable ici.
    store.tasks.insert(TASK.into(), task(TaskState::Running));
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Awaiting { decidable: false })
    );
    store.tasks.insert(TASK.into(), task(TaskState::Idle));
    let slot = store.plans.get_mut(TASK).unwrap();
    slot.attempt = Some(PlanAttempt {
        plan_id: plan().plan_id,
        kind: PlanDecisionKind::Approve,
        phase: PlanPhase::Sending,
    });
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Sending(PlanDecisionKind::Approve))
    );
    let slot = store.plans.get_mut(TASK).unwrap();
    slot.attempt.as_mut().unwrap().phase = PlanPhase::Unconfirmed { checked: false };
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Unconfirmed)
    );
    // Relu sans suite : décider de nouveau redevient possible, explicitement.
    let slot = store.plans.get_mut(TASK).unwrap();
    slot.attempt.as_mut().unwrap().phase = PlanPhase::Unconfirmed { checked: true };
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Awaiting { decidable: true })
    );
    // Le tour suivant a commencé : la décision relue tant qu'il tourne, puis plus de carte.
    let slot = store.plans.get_mut(TASK).unwrap();
    slot.attempt = None;
    slot.reading = Some(PlanReading {
        latest: Some(plan()),
        stale: Some(PlanStale::TurnStarted),
        recorded: Some(PlanRecorded::Approved),
        unreadable: false,
    });
    store.tasks.insert(TASK.into(), task(TaskState::Running));
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Recorded(PlanRecorded::Approved))
    );
    store.tasks.insert(TASK.into(), task(TaskState::Idle));
    assert_eq!(plan_view(&store, TASK), None);
    // Périmée sans tour suivant : l'explication reste visible.
    let slot = store.plans.get_mut(TASK).unwrap();
    slot.reading = Some(PlanReading {
        latest: Some(plan()),
        stale: Some(PlanStale::ModeChanged),
        ..Default::default()
    });
    slot.notice = Some("remplacé".into());
    assert_eq!(
        plan_view(&store, TASK).map(|v| v.status),
        Some(PlanStatus::Stale)
    );
}

#[test]
fn la_carte_precede_les_changements_et_la_note_se_compte_en_octets() {
    use super::super::{Item, with_plan};
    let mut items = vec![
        Item::Header,
        Item::Changes {
            done: true,
            turning: false,
            asking: false,
        },
        Item::Footer,
    ];
    with_plan(&mut items, None);
    assert_eq!(items.len(), 3);
    let view = PlanView {
        plan: plan(),
        status: PlanStatus::Awaiting { decidable: true },
        notice: None,
    };
    with_plan(&mut items, Some(view.clone()));
    assert_eq!(items[1], Item::Plan(view));
    assert!(matches!(items[2], Item::Changes { .. }));
    assert_eq!(short_version(&plan().plan_id), "1a2b3c4d");
    assert_eq!(note_state(&"é".repeat(2048)).1, None);
    assert!(note_state(&format!("{}a", "é".repeat(2048))).1.is_some());
    assert!(note_state("a\0b").1.is_some());
}

#[gpui_kit::test]
fn gtr_carte_conservee_apres_promotion_utilise_la_note_relue(cx: &mut TestAppContext) {
    let (_, (window, card), store, sent) = two_windows(cx);
    store.update(cx, |s, cx| {
        s.service_link = Some(inser_core::harness::service::Connection {
            writer: false, generation: 1, cursor: 0, interrupted: false, uncertain: 0,
        });
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("plan-keep", cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(sent.lock().unwrap().is_empty());
    // Résultat de la relecture du store, injecté dans la vue déjà ouverte.
    store.update(cx, |s, cx| {
        s.service_link.as_mut().unwrap().writer = true;
        s.set_plan_note(TASK, "texte partagé".into(), cx);
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(card.read(cx).input.read(cx).value().as_ref(), "texte partagé");
        w.click("plan-keep", cx);
    }).unwrap();
    cx.run_until_parked();
    let calls = sent.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["note"], "texte partagé");
}
