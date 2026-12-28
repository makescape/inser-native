//! `queue.store.test.ts` : la file d'attente du compositeur dans le store (AC-3.2, AC-3.3), sur
//! le mock instantané, avec un stockage local en mémoire.

use std::sync::Arc;

use gpui_kit::{AppContext, Entity, TestAppContext};
use serde_json::{Value, json};

use super::common::*;
use crate::compose::drafts::{Draft, DraftFile, DraftsStore, NEW_DRAFT};
use crate::compose::queue::{Hold, QueueState, QueuedMessage};
use crate::compose::storage::{LocalStore, StoreName, local_store};
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::store::*;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn storage(cx: &mut TestAppContext) -> LocalStore {
    cx.update(local_store)
}

async fn connected(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    s
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    t.await;
    cx.run_until_parked();
}

/// Le harness joue tout ce qui attend, et le store y répond.
fn settle_all(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    settle(s, cx);
}

fn first_turn(mode: PermissionMode) -> NewTask {
    NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(mode),
        consigne: "Premier tour.".into(),
        ..Default::default()
    }
}

/// Une tâche dont le premier tour s'arrête sur une approbation.
async fn asking_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    mock(cx).confirm_next();
    new_task(s, cx, PermissionMode::Auto).await
}

/// Une tâche démarrée ; son premier tour attend (`settle_all` le joue).
async fn new_task(s: &Entity<AgentsStore>, cx: &mut TestAppContext, mode: PermissionMode) -> String {
    let t = act(s, cx, |s, cx| s.start_task(first_turn(mode), cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    cx.run_until_parked();
    id
}

fn message(text: &str, files: Vec<DraftFile>) -> ComposedMessage {
    ComposedMessage { text: text.into(), files, mode: None, choice: TurnChoice::default() }
}

async fn write(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, text: &str) -> bool {
    let ok = act(s, cx, |s, cx| s.queue_message(id, message(text, vec![]), cx));
    cx.run_until_parked();
    ok
}

/// Les messages de l'utilisateur au transcript.
fn said(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<String> {
    read(s, cx, |s| {
        s.logs
            .get(id)
            .map(|l| {
                l.entries
                    .iter()
                    .filter(|e| e.role == Role::User)
                    .flat_map(|e| e.content.iter().filter_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None }))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn queued(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<QueuedMessage> {
    read(s, cx, |s| s.queues.get(id).map(|q| q.items.clone()).unwrap_or_default())
}

fn table(store: &LocalStore, name: StoreName) -> Vec<(String, Value)> {
    store.all(name).unwrap_or_default()
}

#[gpui_kit::test]
async fn rpc4_un_ancien_message_ask_attend_le_statut_puis_reste_modifiable(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let m = mock(cx);
    act(&s, cx, |s, cx| s.disconnect(cx));
    let old = json!({
        "id": "ancien", "taskId": id, "at": 1, "state": "waiting", "text": "Mon brouillon",
        "files": [], "mode": "ask", "model": null, "effort": null
    });
    storage(cx).put(StoreName::Queue, "ancien", &old).unwrap();
    let (tx, rx) = futures::channel::oneshot::channel::<Value>();
    let pending = std::sync::Mutex::new(Some(rx));
    m.set_override("harness_status", Some(Arc::new(move |_, _| {
        let read = pending.lock().unwrap().take().expect("un seul statut");
        Box::pin(async move { read.await.map_err(|e| e.to_string()) })
    })));
    let s = cx.update(|cx| {
        let s = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, s.clone());
        s
    });
    install(cx, m.clone());
    connect(&s, cx).await;
    assert!(m.calls_to("harness_send").is_empty());
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Waiting);
    tx.send(json!({"available": true, "rpcProtocol": 4})).unwrap();
    settle_all(&s, cx);
    assert!(m.calls_to("harness_send").is_empty());
    assert!(m.calls_to("harness_resume").is_empty());
    let kept = queued(&s, cx, &id);
    assert_eq!(kept[0].state, QueueState::Waiting);
    assert!(kept[0].reason.as_ref().is_some_and(|reason| reason.contains("Ask")));
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), Some(Hold::Failed));
    act(&s, cx, |s, cx| {
        s.send_queued_now(&id, "ancien", cx);
        assert!(s.edit_queued(&id, "ancien", cx));
        assert_eq!(s.mode_choice.get(&id), Some(&PermissionMode::Ask));
    });
    settle_all(&s, cx);
    assert!(m.calls_to("harness_send").is_empty());
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&id).text), "Mon brouillon");
}

#[gpui_kit::test]
async fn bash_bloque_les_anciens_fichiers_et_objectifs_avant_un_stop(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let mock = mock(cx);
    let file = DraftFile { name: "notes.txt".into(), size: 2, content: "data:text/plain;base64,b2s=".into() };
    for msg in [message("À lire", vec![file]), message("   /goal terminer", vec![])] {
        act(&s, cx, |s, cx| {
            s.bash = false;
            s.tasks.get_mut(&id).unwrap().state = TaskState::Running;
            assert!(s.queue_message(&id, msg.clone(), cx));
            let mid = s.queues[&id].items[0].id.clone();
            s.bash = true;
            assert!(!s.queue_message(&id, msg.clone(), cx));
            s.send_queued_now(&id, &mid, cx);
            s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
            s.pump(&id, false, cx).detach();
            let q = &s.queues[&id];
            assert_eq!(q.hold, Some(Hold::Failed));
            assert_eq!(q.items.len(), 1);
            assert_eq!(q.items[0].text, msg.text);
            assert_eq!(q.items[0].files, msg.files);
            assert!(q.items[0].reason.as_deref().is_some_and(|r| r.contains("Bash")));
            assert!(!s.echoes.contains_key(&id));
            s.remove_queued(&id, &mid, cx);
        });
    }
    cx.run_until_parked();
    assert!(mock.calls_to("harness_send").is_empty());
    assert!(mock.calls_to("harness_stop").is_empty());
}

#[gpui_kit::test]
async fn bash_une_reponse_perdue_ne_devient_jamais_une_preuve_d_absence(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let mock = mock(cx);
    let count = mock.calls_to("harness_journal").len();
    mock.set_override("harness_send", Some(Arc::new(|_, _| Box::pin(async { Err("connexion perdue".into()) }))));
    act(&s, cx, |s, _| s.bash = true);
    assert!(write(&s, cx, &id, "Un seul envoi").await);
    let mid = queued(&s, cx, &id)[0].id.clone();
    act(&s, cx, |s, cx| {
        s.check_queued(&id, &mid, cx).detach();
        s.send_queued_now(&id, &mid, cx);
        s.advance_queue(&id, cx).detach();
    });
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    assert!(mock.calls_to("harness_send")[0]["idempotencyKey"].is_null());
    assert_eq!(mock.calls_to("harness_journal").len(), count);
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Uncertain);
    assert!(act(&s, cx, |s, cx| s.edit_queued(&id, &mid, cx)));
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&id).text), "Un seul envoi");
    assert!(queued(&s, cx, &id).is_empty());
}

#[gpui_kit::test]
async fn bash_refuse_les_portees_longues_et_le_motif_du_refus(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let mock = mock(cx);
    let card: Card = serde_json::from_value(json!({
        "id":"https", "taskId":"a", "turn":1, "kind":"host_call", "name":"bash.https",
        "summary":"HTTPS", "input":{"host":"example.org","port":443}, "groupable":false
    })).unwrap();
    act(&s, cx, |s, cx| {
        s.bash = true;
        s.cards.insert(card.id.clone(), card.clone());
        s.denial_note_protocol = Some(1);
        assert!(!s.denial_note_offered(&card));
        s.deny_with_note(&card, "test".into(), cx).detach();
        s.answer("https", AnswerDecision::Allow, Scope::Task, cx).detach();
        s.answer("https", AnswerDecision::Allow, Scope::Turn, cx).detach();
        s.approve_by_mode("https", cx).detach();
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_answer").is_empty());
    mock.set_override("harness_answer", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
    act(&s, cx, |s, cx| s.answer("https", AnswerDecision::Deny, Scope::Once, cx).detach());
    cx.run_until_parked();
    let calls = mock.calls_to("harness_answer");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["scope"], "once");
    assert_eq!(calls[0]["decision"], "deny");
    assert!(calls[0]["note"].is_null());
}

/// Une carte Bash qui annonce le tour (`allowForTurn`) part avec la portée `turn` ; jamais la
/// tâche, et jamais le tour pour une carte d'un Bash plus ancien qui ne l'annonce pas.
#[gpui_kit::test]
async fn bash_carte_pour_le_tour_envoie_turn_et_jamais_la_tache(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let mock = mock(cx);
    mock.set_override("harness_answer", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
    let card = |id: &str, name: &str, input: Value| -> Card {
        serde_json::from_value(json!({
            "id":id, "taskId":"a", "turn":1, "kind":"host_call", "name":name, "summary":"?", "input":input, "groupable":false
        })).unwrap()
    };
    let cards = [
        card("docker", "bash.docker", json!({"command":"docker ps", "folder":"/p", "warning":"w", "allowForTurn":true})),
        card("https", "bash.https", json!({"host":"api.stripe.com", "port":443, "allowForTurn":true})),
        card("old", "bash.https", json!({"host":"api.stripe.com", "port":443})),
    ];
    act(&s, cx, |s, cx| {
        s.bash = true;
        for c in &cards {
            s.cards.insert(c.id.clone(), c.clone());
        }
        s.answer("docker", AnswerDecision::Allow, Scope::Task, cx).detach();
        s.answer("old", AnswerDecision::Allow, Scope::Turn, cx).detach();
        s.answer("docker", AnswerDecision::Allow, Scope::Turn, cx).detach();
        s.answer("https", AnswerDecision::Allow, Scope::Turn, cx).detach();
        s.answer("old", AnswerDecision::Allow, Scope::Once, cx).detach();
    });
    cx.run_until_parked();
    let sent: Vec<_> = mock.calls_to("harness_answer").iter()
        .map(|c| (c["cardId"].as_str().unwrap_or_default().to_owned(), c["decision"].clone(), c["scope"].clone()))
        .collect();
    assert_eq!(sent, [
        ("docker".to_owned(), json!("allow"), json!("turn")),
        ("https".to_owned(), json!("allow"), json!("turn")),
        ("old".to_owned(), json!("allow"), json!("once")),
    ]);
}

/// DEV-INS-96 · la réponse nomme le dossier de la carte, pour elle seule. Aucun mode n'accorde une
/// écriture hors du projet, aucune portée ne s'étend à une autre demande.
#[gpui_kit::test]
async fn dev_ins_96_la_reponse_nomme_le_dossier_et_le_mode_n_en_accorde_aucun(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    let mock = mock(cx);
    mock.set_override("harness_answer", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
    let card = |card_id: &str, root: Value| -> Card {
        serde_json::from_value(json!({
            "id":card_id, "taskId":id, "turn":1, "kind":"host_call", "name":"fs.write", "summary":"src/index.rs",
            "input":{"path":"src/index.rs"}, "groupable":true, "root":root
        })).unwrap()
    };
    let client = card("client", json!({"id":"x-1", "path":"/w/client", "primary":false}));
    let docs = card("docs", json!({"id":"x-2", "path":"/w/docs", "primary":false}));
    let options: Vec<_> = crate::thread::approval::card_options(&client).iter().map(|o| (o.decision, o.scope)).collect();
    assert_eq!(options, [(AnswerDecision::Deny, Scope::Once), (AnswerDecision::Allow, Scope::Once)]);
    act(&s, cx, |s, cx| {
        for c in [&client, &docs] {
            s.cards.insert(c.id.clone(), c.clone());
        }
        s.choose_mode(&id, PermissionMode::Full, cx);
        s.answer_lifted(&id, cx);
        s.approve_by_mode("docs", cx).detach();
        s.answer("client", AnswerDecision::Allow, Scope::Task, cx).detach();
        s.answer("client", AnswerDecision::Allow, Scope::Turn, cx).detach();
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_answer").is_empty(), "{:?}", mock.calls_to("harness_answer"));
    act(&s, cx, |s, cx| {
        s.answer("client", AnswerDecision::Allow, Scope::Once, cx).detach();
        s.answer("docs", AnswerDecision::Deny, Scope::Once, cx).detach();
    });
    cx.run_until_parked();
    let sent: Vec<_> = mock.calls_to("harness_answer").iter()
        .map(|c| (c["cardId"].clone(), c["decision"].clone(), c["rootId"].clone())).collect();
    assert_eq!(sent, [(json!("client"), json!("allow"), json!("x-1")), (json!("docs"), json!("deny"), json!("x-2"))]);
}

/// Passer en Full pendant qu'une carte Docker du Kernel attend ne l'approuve pas : elle garde sa
/// carte dans tout mode. Le code en attente, lui, est levé comme avant.
#[gpui_kit::test]
async fn full_n_approuve_jamais_docker_du_kernel(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    let mock = mock(cx);
    mock.set_override("harness_answer", Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
    let card = |card_id: &str, name: &str, groupable: bool, input: Value| -> Card {
        serde_json::from_value(json!({
            "id":card_id, "taskId":id, "turn":1, "kind":"host_call", "name":name, "summary":"?", "input":input, "groupable":groupable
        })).unwrap()
    };
    let docker = card("docker", "command.docker", true, json!({"argv":["docker","ps"], "cwd":"/p", "warning":"w", "allowForTurn":true}));
    let host = card("host", "command.once", false, json!({"argv":["make"], "cwd":"/p"}));
    let job = card("job", "rlm.job_start", true, json!({"command":"pytest"}));
    act(&s, cx, |s, cx| {
        for c in [&docker, &host, &job] {
            s.cards.insert(c.id.clone(), c.clone());
        }
        s.choose_mode(&id, PermissionMode::Full, cx);
    });
    cx.run_until_parked();
    let answered: Vec<_> = mock.calls_to("harness_answer").iter().map(|c| c["cardId"].as_str().unwrap_or_default().to_owned()).collect();
    assert_eq!(answered, ["job"]);
}

#[gpui_kit::test]
async fn approbation_en_vol_partagee_par_les_volets_et_le_changement_de_mode(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    assert!(write(&s, cx, &id, "/diff").await);
    settle_all(&s, cx);
    let card = read(&s, cx, |s| s.cards.values().find(|c| c.task_id == id).unwrap().clone());
    let mock = mock(cx);
    let method = "harness_answer";
    assert!(mock.calls_to("harness_card_payload").is_empty());
    act(&s, cx, |s, cx| {
        s.service_link = Some(inser_core::harness::service::Connection {
            writer: true, generation: 1, cursor: 0, interrupted: false, uncertain: 0,
        });
        s.link = HarnessLink::Connecting { attempt: 1 };
        s.choose_mode(&id, PermissionMode::Full, cx);
        assert!(!s.mode_choice.contains_key(&id));
        s.approve_by_mode(&card.id, cx).detach();
        assert!(!s.answering_card(&card.id));
        s.link = HarnessLink::Ready;
        s.mode_choice.insert(id.clone(), PermissionMode::Full);
        s.adopt_service_link(Some(inser_core::harness::service::Connection {
            generation: 2, ..s.service_link.unwrap()
        }));
        s.answer_lifted(&id, cx);
        assert!(!s.answering_card(&card.id));
        s.service_link = None;
    });
    assert!(read(&s, cx, |s| s.card_write_diff_offered(&card) && s.denial_note_offered(&card)));
    act(&s, cx, |s, cx| {
        s.card_write_diff_protocol = None;
        s.denial_note_protocol = None;
        assert!(!s.card_write_diff_offered(&card) && !s.denial_note_offered(&card));
        s.deny_with_note(&card, "Motif non offert.".into(), cx).detach();
        s.card_write_diff_protocol = Some(1);
        s.denial_note_protocol = Some(1);
        s.deny_with_note(&card, " ".into(), cx).detach();
    });
    settle_all(&s, cx);
    assert!(mock.calls_to(method).is_empty());
    mock.set_override(method, Some(Arc::new(|params, _| {
        assert_eq!(params["scope"], "once");
        assert_eq!(params["decision"], "deny");
        assert_eq!(params["note"], "Motif de test.");
        Box::pin(async { Err("Motif de test.".into()) })
    })));
    act(&s, cx, |s, cx| {
        s.deny_with_note(&card, "Motif de test.".into(), cx).detach();
        s.answer(&card.id, AnswerDecision::Allow, Scope::Once, cx).detach();
        s.choose_mode(&id, PermissionMode::Full, cx);
        assert!(s.answering_card(&card.id));
    });
    settle_all(&s, cx);
    assert_eq!(mock.calls_to(method).len(), 1);
    assert!(last_error(cx).is_some_and(|e| e.contains("Denial unconfirmed") && !e.contains("Motif de test.")));
    assert!(read(&s, cx, |s| !s.answering_card(&card.id) && s.waiting(&id)));
    mock.set_override(method, None);
    act(&s, cx, |s, cx| {
        s.answer(&card.id, AnswerDecision::Deny, Scope::Once, cx).detach();
        s.deny_with_note(&card, "Deuxième envoi".into(), cx).detach();
    });
    settle_all(&s, cx);
    assert_eq!(mock.calls_to(method).len(), 2);
    assert!(read(&s, cx, |s| !s.waiting(&id) && !s.answering_card(&card.id) && !s.card_write_diff_offered(&card)));
}

#[gpui_kit::test]
async fn question_retrouvee_apres_reconnexion_en_attente_meme_en_acces_complet(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    assert!(write(&s, cx, &id, "/question").await);
    settle_all(&s, cx);
    let request = read(&s, cx, |s| s.question_for(&id).unwrap().clone());
    assert_eq!(request.turn, 2);
    assert!(!act(&s, cx, |s, cx| s.archive_session(&id, cx)));
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Full, cx));
    let mock = mock(cx);
    mock.lose_harness();
    settle_all(&s, cx);
    assert!(read(&s, cx, |s| s.questions.is_empty()));
    connect(&s, cx).await;
    settle_all(&s, cx);
    read(&s, cx, |s| {
        assert_eq!(s.question_for(&id), Some(&request));
        assert_eq!(s.pending_requests(&id), 1);
        assert!(s.waiting(&id));
        assert_eq!(s.display_states()[&id], crate::derive::DisplayState::Needs);
    });
    assert!(mock.calls_to("harness_answer_question").is_empty());
    assert!(write(&s, cx, &id, "La suite.").await);
    settle_all(&s, cx);
    assert_eq!(queued(&s, cx, &id).len(), 1);
    act(&s, cx, |s, cx| s.answer_question(&request.id, QuestionAnswers::new(), cx)).detach();
    settle_all(&s, cx);
    assert!(!read(&s, cx, |s| s.waiting(&id)));
    assert!(queued(&s, cx, &id).is_empty());
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "/question", "La suite."]);
}

#[gpui_kit::test]
async fn question_refus_reessai_et_double_envoi(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    assert!(write(&s, cx, &id, "/question").await);
    settle_all(&s, cx);
    let q = read(&s, cx, |s| s.question_for(&id).unwrap().id.clone());
    let mock = mock(cx);
    let method = "harness_answer_question";
    let invalid = QuestionAnswers::from([("inconnue".into(), vec!["x".into()])]);
    act(&s, cx, |s, cx| s.answer_question(&q, invalid, cx)).detach();
    assert!(read(&s, cx, |s| s.question_error(&q).is_some()));
    assert!(mock.calls_to(method).is_empty());

    mock.set_override(method, Some(Arc::new(|_, _| Box::pin(async { Err("Incident de test".into()) }))));
    let answers = QuestionAnswers::from([("scope".into(), vec!["Interface".into()])]);
    act(&s, cx, |s, cx| {
        s.answer_question(&q, answers.clone(), cx).detach();
        s.answer_question(&q, answers.clone(), cx).detach();
        assert!(s.answering_question(&q));
    });
    settle_all(&s, cx);
    assert_eq!(mock.calls_to(method), [json!({"questionId":q,"answers":{"scope":["Interface"]}})]);
    read(&s, cx, |s| {
        assert!(s.waiting(&id));
        assert!(!s.answering_question(&q));
        assert!(s.question_error(&q).unwrap().contains("Incident de test"));
    });
    mock.set_override(method, None);
    act(&s, cx, |s, cx| s.answer_question(&q, answers, cx)).detach();
    settle_all(&s, cx);
    read(&s, cx, |s| {
        assert!(!s.waiting(&id));
        assert!(!s.answering_question(&q));
        assert!(s.question_error(&q).is_none());
    });
    assert_eq!(mock.calls_to(method).len(), 2);
}

// « AC-3.2 : pendant un tour, les messages attendent ; un par tour, chacun une fois »
#[gpui_kit::test]
async fn pendant_un_tour_les_messages_attendent(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    assert_ne!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    assert!(write(&s, cx, &id, "Deuxième.").await);
    assert!(write(&s, cx, &id, "Troisième.").await);
    // Écrits avant tout envoi.
    let mut texts: Vec<String> = table(&storage(cx), StoreName::Queue).iter().map(|(_, m)| m["text"].as_str().unwrap_or("").to_string()).collect();
    texts.sort();
    assert_eq!(texts, ["Deuxième.", "Troisième."]);
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.state).collect::<Vec<_>>(), [QueueState::Waiting, QueueState::Waiting]);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième.", "Troisième."]);
    assert!(queued(&s, cx, &id).is_empty());
    assert!(table(&storage(cx), StoreName::Queue).is_empty());
    // Chacun admis une fois, sous sa clé.
    let journal = MockHarness::block_on(cx.update(harness_client).journal(JournalCall {
        limit: 50,
        kind: Some("turn.queued_by_user".into()),
        task_id: Some(id.clone()),
        ..Default::default()
    }))
    .expect("journal");
    assert_eq!(journal.len(), 2);
}

// « AC-3.2 : sur une tâche libre, le message part tout de suite ; monter et supprimer »
#[gpui_kit::test]
async fn monter_supprimer_puis_direct(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    for t in ["A.", "B.", "C."] {
        write(&s, cx, &id, t).await;
    }
    let q = queued(&s, cx, &id);
    let (a, c) = (q[0].id.clone(), q[2].id.clone());
    act(&s, cx, |s, cx| {
        s.move_queued(&id, &c, cx);
        s.remove_queued(&id, &a, cx);
    });
    cx.run_until_parked();
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["C.", "B."]);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "C.", "B."]);
    // Libre, file vide : direct.
    write(&s, cx, &id, "D.").await;
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id).last().map(String::as_str), Some("D."));
}

// « AC-3.3 : un Stop suspend la file ; « Reprendre » la relance »
#[gpui_kit::test]
async fn stop_suspend_reprendre_relance(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    // Le tour attend une décision : il est en cours.
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    write(&s, cx, &id, "Après l'arrêt.").await;
    let t = act(&s, cx, |s, cx| s.stop(&id, cx));
    settle_all(&s, cx);
    t.await;
    settle_all(&s, cx);
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), Some(Hold::Stopped));
    assert_eq!(said(&s, cx, &id), ["Premier tour."]);
    assert_eq!(table(&storage(cx), StoreName::Holds), vec![(id.clone(), json!("stopped"))]);
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Après l'arrêt."]);
    assert!(read(&s, cx, |s| !s.queues.contains_key(&id)));
    assert!(table(&storage(cx), StoreName::Holds).is_empty());
}

// « AC-3.3 : « Envoyer maintenant » arrête le tour et passe devant »
#[gpui_kit::test]
async fn envoyer_maintenant_passe_devant(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    write(&s, cx, &id, "Ensuite.").await;
    write(&s, cx, &id, "Urgent.").await;
    let urgent = queued(&s, cx, &id)[1].id.clone();
    // Le tour du message urgent attend lui aussi une décision : il est en cours.
    mock(cx).confirm_next();
    act(&s, cx, |s, cx| s.send_queued_now(&id, &urgent, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id).get(1).map(String::as_str), Some("Urgent."));
    // Le reste attend la fin du tour du message urgent : la file n'est pas suspendue.
    assert_eq!(
        queued(&s, cx, &id).iter().map(|m| (m.text.clone(), m.state)).collect::<Vec<_>>(),
        [("Ensuite.".to_string(), QueueState::Waiting)]
    );
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), None);
}

// « un stockage qui refuse : rien ne part, le message reste au compositeur »
#[gpui_kit::test]
async fn stockage_qui_refuse(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    storage(cx).set_failing(Some("quota dépassé"));
    assert!(!write(&s, cx, &id, "Perdu ?").await);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour."]);
    assert!(queued(&s, cx, &id).is_empty());
    assert!(errors(cx).iter().any(|e| e.contains("quota dépassé")));
}

// « AC-3.3 : une réponse perdue après l'admission : la preuve au journal, jamais deux fois »
#[gpui_kit::test]
async fn reponse_perdue_apres_admission(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let f: Override = Arc::new(|params: Value, m: &MockHarness| {
        let real = m.real_call("harness_send", params);
        Box::pin(async move {
            real.await?;
            Err("connexion perdue".to_string())
        })
    });
    mock(cx).set_override("harness_send", Some(f));
    write(&s, cx, &id, "Une fois.").await;
    settle_all(&s, cx);
    assert!(queued(&s, cx, &id).is_empty());
    assert_eq!(said(&s, cx, &id).iter().filter(|t| *t == "Une fois.").count(), 1);
}

// « AC-3.3 : un refus sans admission : le message attend de nouveau, la file suspendue, sa raison dite »
#[gpui_kit::test]
async fn refus_sans_admission(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let f: Override = Arc::new(|_, _| Box::pin(async { Err("modèle indisponible".to_string()) }));
    mock(cx).set_override("harness_send", Some(f));
    write(&s, cx, &id, "Refusé.").await;
    settle_all(&s, cx);
    assert_eq!(
        queued(&s, cx, &id).iter().map(|x| (x.state, x.reason.clone())).collect::<Vec<_>>(),
        [(QueueState::Waiting, Some("modèle indisponible".to_string()))]
    );
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), Some(Hold::Failed));
}

// « AC-3.3 : redémarrage pendant un envoi : incertain, vérifié au journal, rien de renvoyé seul »
#[gpui_kit::test]
async fn redemarrage_pendant_un_envoi(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let m = mock(cx);
    // Deux messages en vol à la fermeture : l'un admis, l'autre jamais parti.
    let client = cx.update(harness_client);
    let sent = client.send(SendCall {
        turn: TurnFields { consigne: "Admis.".into(), ..Default::default() },
        idempotency_key: Some("msg-admis".into()),
        task_id: id.clone(),
        ..Default::default()
    });
    settle_all(&s, cx);
    sent.await.expect("admis");
    settle_all(&s, cx);
    let store = storage(cx);
    let base = json!({"taskId": id, "files": [], "mode": null, "model": null, "effort": null, "state": "flying", "sentAt": 1});
    let with = |extra: Value| {
        let mut v = base.clone();
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        v
    };
    store.put(StoreName::Queue, "msg-admis", &with(json!({"id": "msg-admis", "text": "Admis.", "at": 1}))).unwrap();
    store.put(StoreName::Queue, "msg-perdu", &with(json!({"id": "msg-perdu", "text": "Perdu.", "at": 2}))).unwrap();
    // La fenêtre redémarre : le même stockage, un store neuf, le même harness.
    act(&s, cx, |s, cx| s.disconnect(cx));
    let s = cx.update(|cx| {
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    install(cx, m.clone());
    connect(&s, cx).await;
    settle_all(&s, cx);
    // Admis : retiré ; l'autre : absent, jamais renvoyé seul.
    assert_eq!(
        queued(&s, cx, &id).iter().map(|x| (x.id.clone(), x.state)).collect::<Vec<_>>(),
        [("msg-perdu".to_string(), QueueState::Absent)]
    );
    act(&s, cx, |s, cx| s.load_transcript(&id, true, cx)).await;
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id).iter().filter(|t| *t == "Perdu.").count(), 0);
    // « Renvoyer » : même clé, une fois.
    act(&s, cx, |s, cx| s.send_queued_now(&id, "msg-perdu", cx));
    settle_all(&s, cx);
    act(&s, cx, |s, cx| s.send_queued_now(&id, "msg-perdu", cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id).iter().filter(|t| *t == "Perdu.").count(), 1);
    assert!(queued(&s, cx, &id).is_empty());
}

// « une session supprimée emporte sa file et son brouillon ; archivée, sa file attend »
#[gpui_kit::test]
async fn suppression_emporte_file_et_brouillon(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let a = new_task(&s, cx, PermissionMode::Auto).await;
    let b = new_task(&s, cx, PermissionMode::Auto).await;
    write(&s, cx, &a, "A en file.").await;
    write(&s, cx, &b, "B en file.").await;
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        d.set_draft(&a, Draft::text("brouillon"), cx);
        d.flush(&a, cx);
    });
    assert!(act(&s, cx, |s, cx| s.archive_session(&b, cx)));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.queues[&b].hold), Some(Hold::Stopped));
    let t = act(&s, cx, |s, cx| s.delete_session(&a, cx));
    cx.run_until_parked();
    assert_eq!(t.await, None);
    cx.run_until_parked();
    assert!(read(&s, cx, |s| !s.queues.contains_key(&a)));
    let store = storage(cx);
    assert_eq!(
        table(&store, StoreName::Queue).iter().map(|(_, m)| m["taskId"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>(),
        std::slice::from_ref(&b)
    );
    assert!(!store.has(StoreName::Drafts, &a));
    assert!(drafts.read_with(cx, |d, _| !d.drafts.contains_key(NEW_DRAFT)));
}

// « « Modifier » : le message revient au brouillon et quitte la file »
#[gpui_kit::test]
async fn modifier_revient_au_brouillon(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    write(&s, cx, &id, "À revoir.").await;
    let first = queued(&s, cx, &id)[0].id.clone();
    assert!(act(&s, cx, |s, cx| s.edit_queued(&id, &first, cx)));
    assert!(queued(&s, cx, &id).is_empty());
    let drafts = cx.update(DraftsStore::global);
    assert_eq!(drafts.read_with(cx, |d, _| d.drafts[&id].text.clone()), "À revoir.");
    let stored = table(&storage(cx), StoreName::Drafts);
    assert_eq!(stored.iter().find(|(k, _)| *k == id).map(|(_, v)| v["text"].clone()), Some(json!("À revoir.")));
}

// « AC-3.1 : les fichiers joints partent avec le message, sous la même clé »
#[gpui_kit::test]
async fn fichiers_joints_partent_avec_le_message(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    settle_all(&s, cx);
    let files = vec![DraftFile { name: "notes.txt".into(), size: 5, content: "data:text/plain;base64,aGVsbG8=".into() }];
    let ok = act(&s, cx, |s, cx| s.queue_message(&id, message("Lis-le.", files), cx));
    cx.run_until_parked();
    assert!(ok);
    settle_all(&s, cx);
    let last = said(&s, cx, &id).last().cloned().unwrap_or_default();
    let re = regex::Regex::new(r"^Lis-le\.\n\nFiles attached by the user, in the task folder:\n- \.orcharness-attachments/[^/]+/notes\.txt$").unwrap();
    assert!(re.is_match(&last), "{last}");
    assert!(read(&s, cx, |s| !s.queues.contains_key(&id)));
}

// P01 rapide : Échap arrive avant le premier écho, alors qu'il n'y a encore rien à suspendre.
fn stop_before_echo(s: &Entity<AgentsStore>, cx: &mut TestAppContext, mode: PermissionMode) -> String {
    act(s, cx, |s, cx| {
        let (id, started) = s.begin_task(first_turn(mode), cx);
        started.detach();
        s.stop(&id, cx).detach();
        s.choose_mode(&id, PermissionMode::Auto, cx);
        let next = ComposedMessage { mode: Some(PermissionMode::Auto), ..message("Deuxième tour.", vec![]) };
        assert!(s.queue_message(&id, next, cx));
        id
    })
}

#[gpui_kit::test]
async fn ecrit_apres_l_arret_au_demarrage_sur_file_vide(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = stop_before_echo(&s, cx, PermissionMode::Plan);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour."]);
    assert!(queued(&s, cx, &id).is_empty());
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Auto));
    assert!(write(&s, cx, &id, "Troisième tour.").await);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour.", "Troisième tour."]);
}

// Une seule minuterie du mock : le démarrage du premier tour. Laisser le deuxième
// aller à son terme avec settle_all masquerait la perte du deuxième Échap.
fn start_first_turn(mock: &MockHarness, cx: &mut TestAppContext) {
    cx.run_until_parked();
    assert!(mock.step());
    cx.run_until_parked();
}

fn check_two_stops(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    let calls: Vec<_> = mock(cx).calls().into_iter().map(|(method, _)| method)
        .filter(|m| matches!(m.as_str(), "harness_start" | "harness_send" | "harness_stop")).collect();
    assert_eq!(calls, ["harness_start", "harness_stop", "harness_send", "harness_stop"]);
    assert_eq!(said(s, cx, id), ["Premier tour.", "Deuxième tour."]);
    assert!(queued(s, cx, id).is_empty());
    read(s, cx, |s| {
        assert_eq!(s.tasks[id].state, TaskState::Idle);
        assert!(s.tasks[id].error.as_deref().is_some_and(crate::thread::notices::user_stop_error));
        assert!(!s.echoes.contains_key(id));
    });
}

#[gpui_kit::test]
async fn p01_deux_echap_avant_le_premier_echo_arretent_chacun_leur_tour(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = stop_before_echo(&s, cx, PermissionMode::Plan);
    act(&s, cx, |s, cx| s.stop(&id, cx).detach());
    start_first_turn(&m, cx);
    check_two_stops(&s, cx, &id);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Auto));
    assert!(write(&s, cx, &id, "Troisième tour.").await);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour.", "Troisième tour."]);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    assert_eq!(m.calls_to("harness_stop").len(), 2);
}

// L’événement Idle arrive avant l’accusé de réception du premier arrêt.
fn second_stop_during_ack(
    s: &Entity<AgentsStore>, cx: &mut TestAppContext, m: &MockHarness, id: &str,
) -> futures::channel::oneshot::Sender<()> {
    let (release, response) = futures::channel::oneshot::channel();
    let response = std::sync::Mutex::new(Some(response));
    m.set_override("harness_stop", Some(Arc::new(move |params, mock| {
        let response = response.lock().unwrap().take();
        let stopped = mock.real_call("harness_stop", params);
        Box::pin(async move {
            if let Some(response) = response {
                response.await.unwrap();
            }
            stopped.await
        })
    })));
    act(s, cx, |s, cx| s.stop(id, cx).detach());
    cx.run_until_parked();
    act(s, cx, |s, cx| {
        assert_eq!(s.tasks[id].state, TaskState::Idle);
        assert!(s.queue_message(id, message("Deuxième tour.", vec![]), cx));
        let q = &s.queues[id];
        assert_eq!(q.urgent.as_ref(), Some(&q.items[0].id));
        s.stop(id, cx).detach();
    });
    cx.run_until_parked();
    assert!(m.calls_to("harness_send").is_empty());
    assert_eq!(m.calls_to("harness_stop").len(), 1);
    release
}

#[gpui_kit::test]
async fn p01_un_echec_concurrent_suspend_aussi_le_deuxieme_envoi(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    start_first_turn(&m, cx);
    let release = second_stop_during_ack(&s, cx, &m, &id);
    act(&s, cx, |s, cx| {
        s.stop(&id, cx).detach();
        s.tasks.get_mut(&id).unwrap().error = Some("Quota exhausted".into());
    });
    release.send(()).unwrap();
    settle_all(&s, cx);
    assert!(m.calls_to("harness_send").is_empty());
    assert_eq!(m.calls_to("harness_stop").len(), 1);
    read(&s, cx, |s| {
        assert_eq!(s.queues[&id].hold, Some(Hold::Failed));
        assert!(s.queues[&id].stop_on_admission.is_none());
        assert_eq!(s.queues[&id].items[0].text, "Deuxième tour.");
    });
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour."]);
    assert_eq!(m.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
async fn p01_la_reconnexion_n_envoie_pas_un_message_dont_l_arret_est_perdu(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    start_first_turn(&m, cx);
    let release = second_stop_during_ack(&s, cx, &m, &id);
    m.lose_harness();
    settle_all(&s, cx);
    let _ = release.send(());
    connect(&s, cx).await;
    settle_all(&s, cx);
    assert!(m.calls_to("harness_send").is_empty());
    read(&s, cx, |s| {
        assert_eq!(s.queues[&id].hold, Some(Hold::Stopped));
        assert!(s.queues[&id].stop_on_admission.is_none());
        assert!(s.queues[&id].urgent.is_none());
        assert_eq!(s.queues[&id].items[0].text, "Deuxième tour.");
    });
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour."]);
    assert_eq!(m.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
async fn p01_echap_vise_l_envoi_direct_apres_idle_avant_la_reponse_du_premier_stop(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    start_first_turn(&m, cx);
    let release = second_stop_during_ack(&s, cx, &m, &id);
    release.send(()).unwrap();
    cx.run_until_parked();
    check_two_stops(&s, cx, &id);
}

#[gpui_kit::test]
async fn p01_echap_apres_l_envoi_avant_le_statut_running_du_deuxieme_tour(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = new_task(&s, cx, PermissionMode::Auto).await;
    start_first_turn(&m, cx);
    act(&s, cx, |s, cx| s.stop(&id, cx).detach());
    cx.run_until_parked();
    act(&s, cx, |s, cx| {
        assert!(s.queue_message(&id, message("Deuxième tour.", vec![]), cx));
        assert_eq!(s.tasks[&id].state, TaskState::Idle);
        assert!(s.echoes.contains_key(&id));
        s.stop(&id, cx).detach();
    });
    cx.run_until_parked();
    check_two_stops(&s, cx, &id);
}

#[gpui_kit::test]
async fn p01_retirer_le_message_vise_ne_transfere_pas_son_arret_au_suivant(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let m = mock(cx);
    let id = stop_before_echo(&s, cx, PermissionMode::Plan);
    act(&s, cx, |s, cx| {
        let key = s.queues[&id].items[0].id.clone();
        s.stop(&id, cx).detach();
        s.remove_queued(&id, &key, cx);
        let next = ComposedMessage { mode: Some(PermissionMode::Auto), ..message("Troisième tour.", vec![]) };
        assert!(s.queue_message(&id, next, cx));
    });
    start_first_turn(&m, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Troisième tour."]);
    assert_eq!(m.calls_to("harness_stop").len(), 1);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    assert!(queued(&s, cx, &id).is_empty());
}

// RPC 4 : le premier tour finit de lui-même pendant le trajet du Stop. Si le message
// suivant part dès l'état Idle, l'arrêt encore en transit peut tuer ce deuxième tour.
#[gpui_kit::test]
async fn rpc4_ecrit_apres_l_arret_attend_la_reponse_du_stop(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "rpcProtocol":4, "engineSwitchProtocol":1}))
    }))));
    let (release, delayed) = futures::channel::oneshot::channel();
    let delayed = std::sync::Mutex::new(Some(delayed));
    mock.set_override("harness_stop", Some(Arc::new(move |params, mock| {
        let delayed = delayed.lock().unwrap().take().expect("un seul arrêt");
        let mock = mock.clone();
        Box::pin(async move {
            delayed.await.unwrap();
            mock.real_call("harness_stop", params).await
        })
    })));
    connect(&s, cx).await;
    let id = stop_before_echo(&s, cx, PermissionMode::Plan);
    settle_all(&s, cx);
    assert_eq!(read(&s, cx, |s| s.rpc_protocol), Some(4));
    assert_eq!(mock.calls_to("harness_start")[0]["permissionMode"], "plan");
    assert_eq!(mock.calls_to("harness_stop").len(), 1);
    assert!(mock.calls_to("harness_send").is_empty(), "le prochain tour ne doit pas recevoir un arrêt du précédent");
    assert_eq!(said(&s, cx, &id), ["Premier tour."]);
    let key = queued(&s, cx, &id)[0].id.clone();
    release.send(()).unwrap();
    settle_all(&s, cx);
    let sent = mock.calls_to("harness_send");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["permissionMode"], "auto");
    assert_eq!(sent[0]["idempotencyKey"], key);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour."]);
    assert!(queued(&s, cx, &id).is_empty());
    read(&s, cx, |s| {
        assert_eq!(s.meta[&id].mode, Some(PermissionMode::Auto));
        assert_eq!(s.tasks[&id].state, TaskState::Idle);
        assert!(s.tasks[&id].error.is_none());
    });
}

#[gpui_kit::test]
async fn reprendre_pendant_la_reponse_du_stop_ne_perd_pas_la_demande(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    assert!(write(&s, cx, &id, "À reprendre.").await);
    let mock = mock(cx);
    let (release, response) = futures::channel::oneshot::channel();
    let response = std::sync::Mutex::new(Some(response));
    mock.set_override("harness_stop", Some(Arc::new(move |params, mock| {
        let response = response.lock().unwrap().take().expect("un seul arrêt");
        let stopped = mock.real_call("harness_stop", params);
        Box::pin(async move {
            response.await.unwrap();
            stopped.await
        })
    })));
    act(&s, cx, |s, cx| s.stop(&id, cx).detach());
    settle_all(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle_all(&s, cx);
    assert!(mock.calls_to("harness_send").is_empty());
    release.send(()).unwrap();
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "À reprendre."]);
    assert!(queued(&s, cx, &id).is_empty());
}

#[gpui_kit::test]
async fn reponse_du_stop_perdue_garde_le_message_urgent_jusqu_a_reprise(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    assert!(write(&s, cx, &id, "À envoyer.").await);
    let key = queued(&s, cx, &id)[0].id.clone();
    let mock = mock(cx);
    mock.set_override("harness_stop", Some(Arc::new(move |params, mock| {
        let stopped = mock.real_call("harness_stop", params);
        Box::pin(async move {
            stopped.await?;
            Err("Le harness n'a pas répondu à harness_stop".into())
        })
    })));
    act(&s, cx, |s, cx| s.send_queued_now(&id, &key, cx));
    settle_all(&s, cx);
    assert!(mock.calls_to("harness_send").is_empty());
    read(&s, cx, |s| {
        assert_eq!(s.queues[&id].hold, Some(Hold::Failed));
        assert!(s.queues[&id].urgent.is_none());
        assert_eq!(s.queues[&id].items[0].id, key);
    });
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "À envoyer."]);
    assert!(queued(&s, cx, &id).is_empty());
}

#[gpui_kit::test]
async fn ecrit_apres_l_arret_sur_file_vide(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    act(&s, cx, |s, cx| {
        s.stop(&id, cx).detach();
        assert!(s.queue_message(&id, message("Deuxième tour.", vec![]), cx));
    });
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Deuxième tour."]);
    assert!(queued(&s, cx, &id).is_empty());
}

// « P01 : un message écrit après Échap, pendant la fin du tour arrêté, part ; celui écrit avant
// l'arrêt reste suspendu (« Reprendre ») »
#[gpui_kit::test]
async fn ecrit_apres_l_arret_part(cx: &mut TestAppContext) {
    let s = connected(cx).await;
    // Le tour attend une décision : il est en cours.
    let id = asking_task(&s, cx).await;
    settle_all(&s, cx);
    write(&s, cx, &id, "Écrit avant l'arrêt.").await;
    // Le Stop et le message suivant dans la même frame : le tour arrêté n'est pas encore fini.
    let ok = act(&s, cx, |s, cx| {
        s.stop(&id, cx).detach();
        s.queue_message(&id, message("Écrit après l'arrêt.", vec![]), cx)
    });
    assert!(ok);
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Écrit après l'arrêt."]);
    let left = queued(&s, cx, &id);
    assert_eq!(left.iter().map(|m| (m.text.as_str(), m.state)).collect::<Vec<_>>(), [("Écrit avant l'arrêt.", QueueState::Waiting)]);
    assert_eq!(read(&s, cx, |s| s.queues[&id].hold), Some(Hold::Stopped));

    // Poursuivre la conversation ne doit ni libérer le texte d'avant, ni suspendre le
    // texte écrit pendant le tour suivant.
    assert!(write(&s, cx, &id, "Encore une consigne.").await);
    act(&s, cx, |s, cx| s.choose_mode(&id, PermissionMode::Auto, cx));
    settle_all(&s, cx);
    assert_eq!(said(&s, cx, &id), ["Premier tour.", "Écrit après l'arrêt.", "Encore une consigne."]);
    assert_eq!(queued(&s, cx, &id), left);
}

#[gpui_kit::test]
async fn gtr_retours_perimes_et_stockage_refuse(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    let id = new_task(&store, cx, PermissionMode::Auto).await;
    settle_all(&store, cx);
    let disk = storage(cx);
    let harness = mock(cx);
    harness.clear_calls();
    let writer = inser_core::harness::service::Connection {
        writer: true, generation: 1, cursor: 0, interrupted: false, uncertain: 0,
    };
    act(&store, cx, |s, _| s.adopt_service_link(Some(writer)));
    disk.set_failing(Some("quota"));
    assert!(!write(&store, cx, &id, "à conserver").await);
    disk.set_failing(None);
    assert!(table(&disk, StoreName::Queue).is_empty());
    assert!(harness.calls_to("harness_send").is_empty());

    // L'appel est parti. La réponse ne doit plus pouvoir retirer l'entrée
    // de la file du nouveau propriétaire, même si le moteur répond oui.
    let (release, wait) = futures::channel::oneshot::channel();
    let wait = std::sync::Mutex::new(Some(wait));
    harness.set_override("harness_send", Some(Arc::new(move |_, _| {
        let wait = wait.lock().unwrap().take().unwrap();
        Box::pin(async move { wait.await.unwrap(); Ok(Value::Null) })
    })));
    assert!(write(&store, cx, &id, "en vol").await);
    let flying = table(&disk, StoreName::Queue);
    assert_eq!(flying[0].1["state"], "flying");
    act(&store, cx, |s, cx| s.lose("coupure".into(), None, cx));
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(table(&disk, StoreName::Queue), flying);

    // Relecture sous une autre génération. Même une preuve d'absence
    // arrivée après la perte du droit ne peut changer ce que voit la relève.
    let key = flying[0].0.clone();
    let mut entry = flying[0].1.clone();
    entry["state"] = json!("uncertain");
    disk.put(StoreName::Queue, &key, &entry).unwrap();
    let check = act(&store, cx, |s, cx| {
        s.adopt_service_link(Some(inser_core::harness::service::Connection { generation: 2, ..writer }));
        s.link = HarnessLink::Ready;
        s.queues.get_mut(&id).unwrap().items[0].state = QueueState::Uncertain;
        let check = s.check_queued(&id, &key, cx);
        s.lose("seconde coupure".into(), None, cx);
        check
    });
    check.await;
    assert_eq!(table(&disk, StoreName::Queue), [(key, entry)]);
    assert_eq!(harness.calls_to("harness_send").len(), 1);
}
