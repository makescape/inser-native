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

#[test]
fn seule_une_proposition_explicite_est_annoncee_comme_plan() {
    use inser_core::i18n::{Language, with_language};

    for engine in ["codex", "claude"] {
        with_language(Language::French, || {
            assert_eq!(proposal_heading(engine), "Plan proposé");
            assert_eq!(approval_question(engine, " "), "Passer en Auto et exécuter cette version du plan ?");
        });
    }
    for engine in ["opencode", "acp", "autre", ""] {
        with_language(Language::French, || {
            assert_eq!(proposal_heading(engine), "Réponse en mode Plan");
            let ask = "Utiliser cette réponse comme plan et passer en Auto ?";
            assert_eq!(approval_question(engine, "\n"), ask);
            assert_eq!(approval_question(engine, "À revoir"), format!("{ask} Ta note n’est pas envoyée avec un accord."));
        });
        with_language(Language::English, || {
            assert_eq!(proposal_heading(engine), "Plan mode reply");
            assert_eq!(approval_question(engine, ""), "Use this reply as the plan and switch to Auto?");
            assert!(approval_question(engine, "Revise").ends_with("Your note is not sent with an approval."));
        });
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

fn replace_plan(store: &Entity<AgentsStore>, text: &str, version: &str, cx: &mut TestAppContext) {
    store.update(cx, |s, cx| {
        let current = s.plans.get_mut(TASK).unwrap().reading.as_mut().unwrap().latest.as_mut().unwrap();
        current.text = text.into();
        current.plan_id = format!("plan-{}", version.repeat(8));
        cx.notify();
    });
}

fn long_plan() -> String {
    std::iter::once("# Abricot V1".to_string())
        .chain((1..=21).map(|i| format!("{i}. Répondre \u{60}PLAN_OK\u{60}")))
        .collect::<Vec<_>>().join("\n")
}

#[gpui_kit::test]
fn plan_markdown_copie_le_texte_entier_sans_decider(cx: &mut TestAppContext) {
    let ((window, _), _, store, sent) = two_windows(cx);
    let source = "# Abricot V1\n\n1. Vérifier 2 + 2\n2. Répondre \u{60}PLAN_OK\u{60}";
    replace_plan(&store, source, "abcde123", cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("plan-copy").is_some(), "copie du plan");
        assert!(w.try_find("plan-save").is_some(), "enregistrement du Markdown");
        assert!(w.try_find("plan-toggle").is_none());
        assert_eq!(w.find("plan-text").label(), Some(source));
        w.click("plan-copy", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(format!("{source}\n")));
        w.render_frame(cx);
        assert_eq!(w.find("plan-copy").label(), Some("Copied!"));
        assert!(w.try_find("plan-keep").is_some() && w.try_find("plan-approve").is_some());
    }).unwrap();
    assert!(sent.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn plan_markdown_interprete_le_bloc_de_code_et_localise_les_actions(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    let ((window, _), _, store, sent) = two_windows(cx);
    replace_plan(&store, "# Abricot V1\n\n~~~rust\nlet prix = 2 + 2;\n~~~\n", "22223333", cx);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("plan-copy").label(), Some("Copier le plan"));
            assert_eq!(w.find("plan-save").label(), Some("Enregistrer sous…"));
            assert!(w.try_find("pre").is_some(), "un vrai bloc de code dans le plan Markdown");
        });
    }).unwrap();
    assert!(sent.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn plan_markdown_deplie_et_replie_sans_perdre_la_note(cx: &mut TestAppContext) {
    let ((window, card), _, store, sent) = two_windows(cx);
    let source = long_plan();
    replace_plan(&store, &source, "abcde123", cx);
    cx.update_window(window, |_, w, cx| {
        let field = card.read(cx).input.clone();
        w.focus(&field.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Préserver les étapes", cx);
        w.render_frame(cx);
        assert!(w.try_find("plan-toggle").is_some(), "commande de dépliage du plan long");
        assert_eq!(w.find("plan-toggle").expanded(), Some(false));
        assert!(!w.find("plan-text").label().unwrap().contains("21. Répondre"));
        w.click("plan-copy", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(format!("{source}\n")));
        w.click("plan-toggle", cx);
        w.render_frame(cx);
        assert_eq!(w.find("plan-toggle").expanded(), Some(true));
        assert_eq!(w.find("plan-text").label(), Some(source.as_str()));
        w.press("space", cx);
        w.render_frame(cx);
        assert_eq!(w.find("plan-toggle").expanded(), Some(false));
        assert_eq!(field.read(cx).value().as_ref(), "Préserver les étapes");
    }).unwrap();
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert_eq!(s.plan_note(TASK), "Préserver les étapes"));
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn plan_markdown_seuils_t3_et_lignes_non_vides() {
    assert!(markdown::preview(&"é".repeat(900)).is_none());
    assert!(markdown::preview(&"é".repeat(901)).is_some());
    assert!(markdown::preview(&"🐈".repeat(450)).is_none());
    assert!(markdown::preview(&"🐈".repeat(451)).is_some());
    for ending in ["\r", "\r\n", "\n"] {
        let short = ["x"; 20].join(ending);
        assert!(markdown::preview(&short).is_none());
        let long = ["x"; 21].join(ending);
        assert_eq!(markdown::preview(&long).unwrap(), ["x"; 10].join("\n"));
    }
    let blank = (1..=12).map(|i| format!("Étape {i}")).collect::<Vec<_>>().join("\n\n");
    let shown = markdown::preview(&blank).unwrap();
    assert!(shown.ends_with("Étape 10"));
    assert!(shown.contains("Étape 1\n\nÉtape 2"));
}

#[gpui_kit::test]
fn plan_markdown_ne_replie_qu_un_doublon_visible_du_meme_tour(cx: &mut TestAppContext) {
    use inser_agents::harness::{Block, Entry, Role as Author};
    let ((window, _), _, store, _) = two_windows(cx);
    let block = |turn, content| Entry {
        v: 1, seq: 6, ts_ms: 2, turn: Some(turn), role: Author::Assistant, message: None,
        content: vec![content], origin: None,
    };
    let repeated = block(1, Block::Plan { text: plan().text });
    for (entries, duplicate) in [
        (vec![block(2, Block::Plan { text: plan().text })], false),
        (vec![repeated.clone(), block(1, Block::text("Plan soumis."))], false),
        (vec![repeated], true),
    ] {
        store.update(cx, |s, cx| {
            let log = s.logs.entry(TASK.into()).or_default();
            log.entries = entries;
            log.loaded = true;
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.try_find("plan-text").is_none(), duplicate);
            assert!(w.try_find("plan-copy").is_some() && w.try_find("plan-approve").is_some());
            if duplicate {
                w.click("plan-toggle", cx);
                w.render_frame(cx);
                assert_eq!(w.find("plan-text").label(), Some(plan().text.as_str()));
            }
        }).unwrap();
    }
}

#[gpui_kit::test]
fn plan_markdown_enregistre_uniquement_la_version_choisie_sans_ecraser(cx: &mut TestAppContext) {
    let ((window, _), _, store, sent) = two_windows(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.md");
    let source = long_plan();
    replace_plan(&store, &source, "11112222", cx);
    let save = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("plan-save", cx);
            w.render_frame(cx);
            assert_eq!(w.find("plan-save").disabled(), Some(true));
        }).unwrap();
        assert!(cx.did_prompt_for_new_path());
    };
    save(cx);
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert!(!file.exists());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("plan-save-notice").is_none());
    }).unwrap();
    save(cx);
    replace_plan(&store, "# Framboise V2", "33334444", cx);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{source}\n"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("plan-text").label(), Some("# Framboise V2"));
        assert!(w.try_find("plan-save-notice").is_none(), "pas de succès associé à V2");
    }).unwrap();
    save(cx);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{source}\n"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("plan-save-notice").label().unwrap().contains("already exists"));
        assert!(w.try_find("plan-approve").is_some());
    }).unwrap();
    assert!(sent.lock().unwrap().is_empty());
}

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
fn dev_ins_203_un_plan_en_veille_utilise_le_modele_de_la_session(cx: &mut TestAppContext) {
    let ((window, _), _, store, sent) = two_windows(cx);
    store.update(cx, |s, cx| {
        s.tasks.insert(TASK.into(), task(TaskState::Closed));
        s.session_protocols.dormant_decision_protocol = Some(1);
        s.harness_methods.as_mut().unwrap().insert("harness_question_left".into());
        s.meta.entry(TASK.into()).or_default().model = Some("sonnet".into());
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let text = w.find("plan-session-model").label().unwrap().to_string();
        assert!(text.contains("session") && text.contains("model") && !text.contains("sonnet"), "{text}");
        assert!(w.find("plan-effect").label().unwrap().contains("Auto"));
    }).unwrap();
    assert!(sent.lock().unwrap().is_empty());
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
    // Fermée par une relance de l'app : décidable si le harness la rouvre lui-même.
    store.tasks.insert(TASK.into(), task(TaskState::Closed));
    assert_eq!(plan_view(&store, TASK).map(|v| v.status), Some(PlanStatus::Awaiting { decidable: false }));
    store.session_protocols.dormant_decision_protocol = Some(1);
    store.harness_methods.as_mut().unwrap().insert("harness_question_left".into());
    assert_eq!(plan_view(&store, TASK).map(|v| v.status), Some(PlanStatus::Awaiting { decidable: true }));
    // Elle ne s'est pas rouverte : la raison est sur la carte, les boutons restent.
    let reading = |store: &mut AgentsStore, failed: Option<&str>| {
        store.plans.get_mut(TASK).unwrap().reading.as_mut().unwrap().failed = failed.map(String::from);
    };
    reading(&mut store, Some("codex exited."));
    let view = plan_view(&store, TASK).unwrap();
    assert!(view.notice.is_some_and(|n| n.contains("codex exited.") && n.contains("still waiting")));
    assert_eq!(view.status, PlanStatus::Awaiting { decidable: true });
    // Arrêtée sur une erreur : pareil.
    store.tasks.insert(TASK.into(), task(TaskState::Failed));
    assert_eq!(plan_view(&store, TASK).map(|v| v.status), Some(PlanStatus::Awaiting { decidable: true }));
    reading(&mut store, None);
    // Enregistrée puis coupée par un arrêt : la carte le dit, mais pas pendant le démarrage.
    store.plans.get_mut(TASK).unwrap().reading.as_mut().unwrap().waiting = Some(PlanDecisionKind::Approve);
    assert!(plan_view(&store, TASK).unwrap().notice.is_some_and(|n| n.contains("nothing has started yet")));
    store.tasks.insert(TASK.into(), task(TaskState::Starting));
    assert_eq!(plan_view(&store, TASK).unwrap().notice, None);
    store.plans.get_mut(TASK).unwrap().reading.as_mut().unwrap().waiting = None;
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
        error: None,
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
        ..Default::default()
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
