//! `store.test.ts` : branché sur le MockHarness (connexion, tours, cartes, Stop).

use gpui_kit::TestAppContext;
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::common::*;
use crate::harness::*;
use crate::store::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Le mock du client en service.
fn mock(cx: &mut TestAppContext) -> mock::MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connected(store: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
}

fn new_task(store: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, mode: PermissionMode) -> gpui_kit::Task<Option<String>> {
    act(store, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(mode),
                consigne: "Corrige le filtre des sessions fermées.".into(),
                ..Default::default()
            },
            cx,
        )
    })
}

fn blocks(store: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<Block> {
    read(store, cx, |s| s.logs[id].entries.iter().flat_map(|e| e.content.clone()).collect())
}

/// Réponses du daemon Bash Linux. Pas de server_methods, ni de séquences dans le fil.
fn bash_rpc4(mock: &mock::MockHarness) {
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "version":"orcharness-bash 0.1.5", "rpcProtocol":4,
            "sandbox":"bwrap", "workersProtocol":0, "engineSwitchProtocol":1, "stopProtocol":1}))
    }))));
    mock.set_override("harness_engines", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!([{"id":"codex","name":"Codex (Bash)","provider":"chatgpt",
            "logo":"codex","accounts":true,"enabled":true}]))
    }))));
    mock.set_override("harness_journal", Some(Arc::new(|params, _| Box::pin(async move {
        if params["kind"] == "turn.started" {
            return Ok(json!([{"kind":"turn.started","seq":4,"turn":1,"tsMs":125,"taskId":params["taskId"]}]));
        }
        Ok(json!([]))
    }))));
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!([
            {"role":"user","turn":1,"content":[{"type":"text","text":"Lis le guide"}]},
            {"role":"assistant","turn":1,"content":[{"type":"tool_use","id":"bash-1-1","name":"bash","input":{"command":"cat AIDE.md","title":"Lecture"}}]},
            {"role":"user","turn":1,"content":[{"type":"tool_result","toolUseId":"bash-1-1","status":"ok","output":"Guide"}]},
            {"role":"assistant","turn":1,"content":[{"type":"text","text":"Lu"}]}
        ]))
    }))));
    for method in ["harness_start","harness_send","harness_resume"] {
        mock.set_override(method, Some(Arc::new(|params, _| Box::pin(async move {
            Ok(json!({"taskId":params["taskId"]}))
        }))));
    }
}

#[gpui_kit::test]
async fn bash_apercu_delimite_par_le_message_et_le_debut_d_outil(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    connected(&s, cx).await;
    act(&s, cx, |s, _| { s.tasks.insert(A.into(), TaskView { state: TaskState::Running, ..view(A) }); });
    let (release, response) = futures::channel::oneshot::channel();
    let response = std::sync::Mutex::new(Some(response));
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let response = response.lock().unwrap().take();
        Box::pin(async move { if let Some(response) = response { response.await.unwrap() } else { Ok(json!([])) } })
    })));
    let emit = |event| mock.emit_event(HarnessEvent::from_value(event).unwrap());
    let progress = |text| json!({"type":"delta", "taskId":A, "kind":"progress", "text":text});
    let entries = |entry| json!({"type":"entries", "taskId":A, "entries":[entry]});
    let said = |text| json!({"role":"assistant", "turn":1, "content":[{"type":"text", "text":text}]});
    let preview = |cx: &mut TestAppContext| read(&s, cx, |s| s.logs[A].delta.as_ref().map(|d| d.text.clone()));

    emit(progress("Je lis le guide"));
    emit(entries(said("Autre message")));
    cx.run_until_parked();
    assert_eq!(preview(cx).as_deref(), Some("Je lis le guide"));
    emit(entries(said("Je lis le guide")));
    emit(progress("Je vérifie"));
    cx.run_until_parked();
    assert_eq!(preview(cx).as_deref(), Some("Je vérifie"));
    release.send(Ok(json!([said("Autre message"), said("Je lis le guide")]))).unwrap();
    settle(&s, cx);
    assert!(blocks(&s, cx, A).contains(&Block::text("Je lis le guide")));
    assert_eq!(preview(cx).as_deref(), Some("Je vérifie"));

    emit(entries(json!({"role":"assistant","turn":1,"content":[
        {"type":"tool_use","id":"bash-1-1","name":"bash","input":{"command":"pwd"}}
    ]})));
    emit(progress("Terminé"));
    settle(&s, cx);
    assert_eq!(preview(cx).as_deref(), Some("Terminé"));
}

#[gpui_kit::test]
async fn bash_archive_titree_retrouve_son_fil_a_la_reconnexion(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    mock.set_override("harness_journal", Some(Arc::new(|params, _| Box::pin(async move {
        Ok(if params["kind"] == "task.created" {
            json!([{"taskId":A, "seq":1, "tsMs":1, "kind":"task.created",
                "payload":{"repo":"/projet","engine":"codex","title":"Titre du harness"}}])
        } else {
            json!([])
        })
    }))));
    act(&s, cx, |s, _| { s.catalog = crate::catalog::set_archived(&s.catalog, A, Some(2)); });
    connected(&s, cx).await;
    act(&s, cx, |s, cx| {
        assert_eq!(s.title_of(A), "Titre du harness");
        s.rename_session(A, Some("Mon titre"), cx);
        assert_eq!(s.title_of(A), "Mon titre");
        s.rename_session(A, Some(""), cx);
        assert_eq!(s.title_of(A), "Titre du harness");

        let matches = crate::settings::page_models::archived_rows(s, "Lis le guide");
        assert_eq!(matches.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), [A]);
        s.restore_session(A, cx);
        assert!(s.logs[A].loaded);
    });
}

#[gpui_kit::test]
async fn bash_rpc4_restreint_les_lectures_et_retablit_kernel_a_la_reconnexion(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    connected(&s, cx).await;
    act(&s, cx, |s, cx| {
        assert!(s.is_bash());
        assert_eq!(s.engines[0].isolation, Isolation::Bash);
        assert!(!s.engines[0].accounts);
        assert!(s.engine_switch_offered() && !s.workers_offered());
        assert!(s.harness_offers("harness_transcript"));
        assert!(!s.harness_offers("harness_mcp_servers"));
        s.projects = vec!["/Users/local/ancien".into()];
        assert!(s.known_repos(cx).is_empty());
        s.tasks.insert(A.into(), TaskView { repo: "/home/projet".into(), ..view(A) });
        assert_eq!(s.known_repos(cx).into_iter().map(|r| r.path).collect::<Vec<_>>(), ["/home/projet"]);
        s.refresh_goal(A, cx).detach();
        s.goal_action(A, GoalAction::Pause, cx).detach();
        s.tasks.clear();
        s.load_setup("codex", true, cx).detach();
        s.load_flags(true, cx).detach();
        s.load_places(true, cx).detach();
        s.load_mcp(true, cx).detach();
        s.load_usage_summary(true, cx).detach();
        s.load_meters(true, cx).detach();
        s.load_providers(true, cx).detach();
    });
    settle(&s, cx);
    for (method, _) in mock.calls() {
        assert!(crate::harness::client::BASH_METHODS.contains(&method.as_str()), "{method}");
    }
    mock.lose_harness();
    settle(&s, cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "version":"orcharness-kernel 0.4.7", "rpcProtocol":4}))
    }))));
    mock.set_override("harness_engines", None);
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Err("indisponible".into()) }))));
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert!(!s.is_bash());
        assert_eq!(s.projects, ["/Users/local/ancien"]);
        assert!(s.harness_offers("harness_mcp_servers"));
        assert!(!s.settings_method_offered("harness_schedules"));
        assert!(!s.settings_method_offered("harness_opencode_settings"));
    });
}

#[gpui_kit::test]
async fn bash_rpc4_sans_bubblewrap_conserve_la_lecture_et_refuse_un_tour(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":false,"version":"orcharness-bash 0.1.5","rpcProtocol":4,
            "sandbox":"bwrap","sandboxReason":"Bubblewrap or user namespaces unavailable"}))
    }))));
    connected(&s, cx).await;
    act(&s, cx, |s, _| {
        assert!(s.connected && s.harness_offers("harness_transcript"));
        s.tasks.insert(A.into(), TaskView { engine: "codex".into(), ..view(A) });
        let error = s.check_turn_mode(A, Some(PermissionMode::Plan), None, None).unwrap_err();
        assert!(error.contains("Bubblewrap"));
    });
    let start = act(&s, cx, |s, cx| s.start_task(NewTask {
        repo: Some("/projet".into()), placement: Some(Placement::Folder),
        engine: "codex".into(), consigne: "Lis le guide".into(),
        mode: Some(PermissionMode::Plan), ..Default::default()
    }, cx));
    settle(&s, cx);
    assert!(start.await.is_none());
    assert!(mock.calls_to("harness_start").is_empty());
}

fn bash_history(mock: &mock::MockHarness) {
    bash_rpc4(mock);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "version":"orcharness-bash dev", "rpcProtocol":4, "composerProtocol":1,
            "conversationHistoryProtocol":1, "conversationHistoryEngines":[{"engine":"codex","conversation":"recap"}]}))
    }))));
    mock.set_override("harness_journal", Some(Arc::new(|args, _| Box::pin(async move {
        Ok(if args["kind"] == "task.created" {
            json!([{"taskId":A, "seq":1, "tsMs":1, "kind":"task.created",
                "payload":{"repo":"/projet","engine":"codex","conversationHistoryRevision":0}}])
        } else { json!([]) })
    }))));
}

#[gpui_kit::test]
async fn bash_conversation_une_piece_admise_retire_le_droit_d_edition(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_history(&mock);
    connected(&s, cx).await;
    let turn = act(&s, cx, |s, cx| {
        assert_eq!(s.conversation_revision(A), Some(0));
        s.tasks.get_mut(A).unwrap().state = TaskState::Idle;
        s.send_turn(A, "Une pièce".into(), vec![AttachmentInput {
            name: "un.txt".into(), content: "data:text/plain;base64,dW4=".into(),
        }], Some(PermissionMode::Plan), None, None, None, None, None, cx)
    });
    settle(&s, cx);
    turn.await.unwrap();
    assert_eq!(mock.calls_to("harness_send")[0]["expectedConversationRevision"], 0);
    act(&s, cx, |s, _| {
        assert!(!s.rewind_offered_for(A), "l’accusé ne porte plus de révision");
        s.note_conversation_revision(A, 1);
        assert!(!s.rewind_offered_for(A), "un ancien reçu ne réactive pas la session");
    });
}

#[gpui_kit::test]
async fn bash_conversation_reouverture_et_refus_sur_revision_perimee(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_history(&mock);
    mock.set_override("harness_conversation_history", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"busy":false, "turns":[], "undo":null, "redo":{"turn":1,"prompt":"Lis le guide"}, "revision":1, "files":["keep"]}))
    }))));
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert_eq!(s.conversation_revision(A), Some(0));
        assert_eq!(s.tasks[A].state, TaskState::Closed);
        assert_eq!(s.logs[A].entries.len(), 4);
    });
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    mock.set_override("harness_resume", Some(Arc::new(|_, _| Box::pin(async {
        Err("Bash conversation changed. Reload the session before sending.".into())
    }))));
    let send = act(&s, cx, |s, cx| s.send(A, "Ne pas renvoyer".into(), Some(PermissionMode::Plan), None, cx));
    settle(&s, cx);
    assert!(!send.await);
    let resumes = mock.calls_to("harness_resume");
    assert_eq!(resumes.len(), 1);
    assert_eq!(resumes[0]["expectedConversationRevision"], 0);
    read(&s, cx, |s| {
        assert_eq!(s.conversation_revision(A), Some(1));
        assert!(s.transcript_revision(A) > 0, "une modification sans notification invalide aussi les vues");
        assert!(s.logs[A].entries.is_empty(), "le tour annulé ne doit plus figurer dans le fil");
    });
    mock.emit_event(HarnessEvent::from_value(json!({
        "type":"transcriptChanged","taskId":A,"turn":1,"seq":22,"reverted":true,"conversationHistoryRevision":1
    })).unwrap());
    settle(&s, cx);
    assert_eq!(mock.calls_to("harness_conversation_history").len(), 1);
    assert_eq!(mock.calls_to("harness_transcript").len(), 2, "une seule relecture même si la notification arrive après le reçu");
}

#[gpui_kit::test]
async fn bash_conversation_notification_avant_recu_une_seule_relecture(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_history(&mock);
    connected(&s, cx).await;
    let (release, response) = futures::channel::oneshot::channel::<()>();
    let response = std::sync::Mutex::new(Some(response));
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let response = response.lock().unwrap().take();
        Box::pin(async move {
            if let Some(response) = response { response.await.unwrap(); }
            Ok(json!([]))
        })
    })));
    mock.set_override("harness_conversation_history", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"busy":false, "turns":[], "undo":null, "redo":{"turn":1,"prompt":"Lis le guide"}, "revision":1, "files":["keep"]}))
    }))));
    mock.emit_event(HarnessEvent::from_value(json!({
        "type":"transcriptChanged","taskId":A,"turn":1,"seq":22,"reverted":true,"conversationHistoryRevision":1
    })).unwrap());
    cx.run_until_parked();
    let send = act(&s, cx, |s, cx| {
        assert_eq!(s.conversation_revision(A), Some(1));
        assert!(!s.logs[A].loaded);
        s.accept_conversation_revision(A, 1, cx);
        s.send(A, "Attendre la relecture".into(), Some(PermissionMode::Plan), None, cx)
    });
    cx.run_until_parked();
    assert!(!send.await);
    assert!(mock.calls_to("harness_resume").is_empty());
    release.send(()).unwrap();
    settle(&s, cx);
    read(&s, cx, |s| {
        assert!(s.logs[A].loaded && s.logs[A].entries.is_empty());
        assert_eq!(s.transcript_revision(A), 22);
    });
    assert_eq!(mock.calls_to("harness_conversation_history").len(), 1);
    assert_eq!(mock.calls_to("harness_transcript").len(), 2);
}

#[gpui_kit::test]
async fn bash_conversation_revision_par_session_et_file_sur_un_fil_modifie(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_history(&mock);
    mock.set_override("harness_start", Some(Arc::new(|args, _| Box::pin(async move {
        Ok(json!({"taskId":args["taskId"], "conversationHistoryRevision":0}))
    }))));
    connected(&s, cx).await;
    let start = act(&s, cx, |s, cx| s.start_task(NewTask {
        repo: Some("/projet".into()), placement: Some(Placement::Folder), engine: "codex".into(),
        consigne: "Lis le guide".into(), mode: Some(PermissionMode::Plan), ..Default::default()
    }, cx));
    settle(&s, cx);
    let id = start.await.unwrap();
    act(&s, cx, |s, cx| {
        assert!(s.conversation_history_offered());
        assert!(CONVERSATION_METHODS.iter().all(|m| s.harness_offers(m)));
        let kernel = [UNDO_METHOD, REDO_METHOD, HISTORY_METHOD, FORK_METHOD, FORK_RECEIPT_METHOD, TURN_ATTACHMENTS_METHOD];
        s.harness_methods.as_mut().unwrap().extend(kernel.map(String::from));
        assert!(kernel.iter().all(|m| !s.harness_offers(m)), "le Kernel des réglages ne pilote pas le fil");
        assert!(!s.harness_offers("harness_steer") && !s.harness_offers("harness_interrupt_agent"));
        assert!(!s.rewind_offered() && s.rewind_offered_for(&id));
        assert_eq!(s.conversation_revision(&id), Some(0));
        let mut old = view(B);
        old.engine = "codex".into();
        s.tasks.insert(B.into(), old);
        assert_eq!(s.conversation_revision(B), None, "même moteur, session sans annonce");
        s.tasks.insert(C.into(), view(C));
        s.declare_conversation_revision(C, 7);
        assert_eq!(s.conversation_revision(C), None, "moteur non admis");
        s.on_update(Update::Status { task_id:id.clone(), state:TaskState::Running, error:None }, cx);
        assert!(s.queue_message(&id, ComposedMessage {
            text: "À relire".into(), files: vec![], mode: Some(PermissionMode::Plan), choice: TurnChoice::default(),
        }, cx));
        assert_eq!(json!(&s.queues[&id].items[0])["conversationRevision"], 0);
        s.note_conversation_revision(&id, 4);
        s.note_conversation_revision(&id, 1);
        assert_eq!(s.conversation_revision(&id), Some(4), "un reçu ancien ne rembobine pas la révision");
        s.on_update(Update::Status { task_id:id.clone(), state:TaskState::Idle, error:None }, cx);
    });
    settle(&s, cx);
    assert!(mock.calls_to("harness_send").is_empty());
    act(&s, cx, |s, cx| {
        let item = &s.queues[&id].items[0];
        assert_eq!(item.text, "À relire");
        assert_eq!(item.state, crate::compose::queue::QueueState::Waiting);
        assert!(item.reason.as_ref().is_some_and(|r| r.contains("Modifier") || r.contains("Edit")));
        s.lose("déconnecté".into(), None, cx);
        assert!(s.rt.conversation_revisions.is_empty());
    });
}

#[gpui_kit::test]
async fn bash_un_tour_tres_court_libere_la_file_apres_relecture_du_transcript(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    connected(&s, cx).await;
    let task = NewTask {
        repo: Some("/projet".into()), placement: Some(Placement::Folder), engine: "codex".into(),
        consigne: "Lis le guide".into(), mode: Some(PermissionMode::Plan), ..Default::default()
    };
    let (id, started) = act(&s, cx, |s, cx| s.begin_task(task, cx));
    settle(&s, cx);
    assert_eq!(started.await, Some(id.clone()));
    let (release, response) = futures::channel::oneshot::channel::<()>();
    let response = std::sync::Mutex::new(Some(response));
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let response = response.lock().unwrap().take();
        Box::pin(async move {
            if let Some(response) = response {
                response.await.unwrap();
            }
            Ok(json!([{"role":"user","turn":1,"content":[{"type":"text","text":"Lis le guide"}]}]))
        })
    })));
    act(&s, cx, |s, cx| {
        let status = |state| Update::Status { task_id: id.clone(), state, error: None };
        s.on_update(status(TaskState::Running), cx);
        assert!(s.queue_message(&id, ComposedMessage {
            text: "Et le second fichier".into(), files: vec![], mode: Some(PermissionMode::Plan),
            choice: TurnChoice::default(),
        }, cx));
        s.on_update(status(TaskState::Idle), cx);
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_send").is_empty());
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    assert_eq!(read(&s, cx, |s| s.echoes[&id].text.clone()), "Et le second fichier");
}

#[gpui_kit::test]
async fn bash_rpc4_tours_transcript_et_decision_reseau_manuelle(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    bash_rpc4(&mock);
    connected(&s, cx).await;
    let start = act(&s, cx, |s,cx| s.start_task(NewTask {
        repo: Some("/projet".into()), placement: Some(Placement::Worktree),
        engine: "codex".into(), consigne: "Lis le guide".into(),
        mode: Some(PermissionMode::Plan), ..Default::default()
    }, cx));
    settle(&s, cx);
    let id = start.await.unwrap();
    let args = &mock.calls_to("harness_start")[0];
    assert_eq!(args["permissionMode"], "plan");
    assert_eq!(args["placement"], "worktree");
    // Démarré depuis la fenêtre : une personne répond aux cartes du tour.
    assert_eq!(args["attended"], true);
    assert!(args.get("workers").is_none());
    act(&s, cx, |s,cx| {
        for state in [TaskState::Running, TaskState::Idle] {
            s.on_update(Update::Status { task_id:id.clone(), state, error:None }, cx);
        }
    });
    settle(&s, cx);
    read(&s, cx, |s| {
        assert!(!s.echoes.contains_key(&id));
        let rows = &s.logs[&id].entries;
        assert_eq!(rows.iter().map(|e| e.seq).collect::<Vec<_>>(), [1,2,3,4]);
        assert!(rows.iter().all(|e| e.ts_ms == 125));
        assert!(matches!(&rows[1].content[0], Block::ToolUse { name, executor: Executor::Harness, .. } if name=="bash"));
    });
    for (state, method) in [(TaskState::Idle, "harness_send"), (TaskState::Closed, "harness_resume")] {
        let send = act(&s, cx, |s,cx| {
            s.tasks.get_mut(&id).unwrap().state = state;
            s.send(&id, "Suite".into(), None, None, cx)
        });
        settle(&s, cx);
        assert!(send.await);
        assert_eq!(mock.calls_to(method)[0]["permissionMode"], "plan");
        assert_eq!(mock.calls_to(method)[0]["attended"], true, "{method}");
    }
    act(&s, cx, |s,cx| {
        s.on_update(Update::Card { card: serde_json::from_value(json!({
            "id":"ask-once","taskId":id,"turn":1,"kind":"host_call","name":"bash.https",
            "summary":"Autoriser cette connexion ?", "input":{"host":"example.org","port":443},"groupable":false
        })).unwrap() }, cx);
        s.choose_mode(&id, PermissionMode::Full, cx);
    });
    settle(&s, cx);
    assert!(mock.calls_to("harness_answer").is_empty());
}

#[gpui_kit::test]
async fn reprise_rpc4_moteur_courant_archives_et_sessions_de_la_fenetre_seulement(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    let cli = "desk-cli-abc-123";
    let row = |id: &str, title: &str, archived: bool| json!({
        "taskId":id, "repo":"/projet", "engine":"codex", "instance":"codex", "account":null,
        "title":title, "archived":archived, "createdAtMs":1, "updatedAtMs":8
    });
    let rows = json!([row(A, "Session durable", false), row(B, "Archive", true), row(cli, "CLI", false), row("desk-cli-abc-123-w1", "CLI", false)]);
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["harness_sessions"])) }))));
    mock.set_override("harness_sessions", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(rows.clone()))))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async {
        let created = |id: &str| json!({
            "taskId":id,"kind":"task.created","tsMs":1,"seq":1,
            "payload":{"repo":"/projet","engine":"claude","instance":"claude","inPlace":true}
        });
        Ok(json!([created(A), created(C), created("desk-cli-abc-123")]))
    }))));
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    act(&s, cx, |s, _| s.panes = vec![A.into(), B.into(), C.into(), cli.into()]);
    connected(&s, cx).await;
    assert_eq!(mock.calls_to("harness_sessions"), [json!({"includeArchived":true})]);
    assert_eq!(mock.calls_to("harness_transcript"), [json!({"taskId":A})]);
    read(&s, cx, |s| {
        assert_eq!(s.panes, [A]);
        assert_eq!(s.tasks.len(), 2);
        assert_eq!(s.tasks[A].engine, "codex");
        assert_eq!(s.tasks[A].state, TaskState::Closed);
        assert_eq!(s.title_of(A), "Session durable");
        assert_eq!(s.catalog[B].archived, Some(8));
        assert!(!s.meta.contains_key(cli));
    });
    act(&s, cx, |s, cx| {
        s.restore_session(B, cx);
        s.rename_session(A, Some("Mon titre"), cx);
    });
    mock.lose_harness();
    settle(&s, cx);
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert_eq!(s.title_of(A), "Mon titre");
        assert_eq!(s.listed_tasks().len(), 2);
    });
    for method in ["harness_resume","harness_start","harness_send","harness_session_title_set","harness_session_archive_set"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
}

#[gpui_kit::test]
async fn reprise_rpc4_instance_opaque_requiert_un_choix_avant_tout_envoi(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "rpcProtocol":4, "engineSwitchProtocol":1}))
    }))));
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["harness_sessions"])) }))));
    mock.set_override("harness_sessions", Some(Arc::new(|_, _| Box::pin(async {
        let row = |id: &str, engine: Option<&str>, instance: &str| json!({
            "taskId":id, "repo":"/projet", "engine":engine, "instance":instance, "account":"compte",
            "title":"Session", "archived":false, "createdAtMs":1, "updatedAtMs":8
        });
        Ok(json!([row(A, None, "instance-1"), row(B, Some("claude"), "instance-2"), row(C, None, "codex")]))
    }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!([{"taskId":A, "seq":1, "tsMs":1, "kind":"task.created", "payload":{"repo":"/projet","instance":"instance-1"}}]))
    }))));
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    mock.set_override("harness_resume", Some(Arc::new(|params, _| Box::pin(async move {
        Ok(json!({
            "taskId":params["taskId"], "repo":"/projet", "state":"running",
            "engine":params["engine"], "instance":params["engine"]
        }))
    }))));
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert_eq!(s.tasks[A].engine, "");
        assert_eq!(s.tasks[B].engine, "claude");
        assert_eq!(s.tasks[C].engine, "", "le nom de l'instance ne prouve pas le moteur");
        assert!(s.logs[A].loaded);
    });
    let message = || ComposedMessage { text: "Ma suite".into(), ..Default::default() };
    assert!(!act(&s, cx, |s, cx| s.queue_message(A, message(), cx)));
    assert_eq!(last_error(cx).as_deref(), Some(engine_required()));
    let direct = act(&s, cx, |s, cx| s.send(C, "Ma suite".into(), None, None, cx));
    settle(&s, cx);
    assert!(!direct.await);
    assert!(read(&s, cx, |s| s.queues.is_empty() && s.echoes.is_empty()));
    act(&s, cx, |s, cx| s.choose_engine(A, "codex", None, Default::default(), cx));
    settle(&s, cx);
    assert!(mock.calls_to("harness_resume").is_empty());
    assert!(act(&s, cx, |s, cx| s.queue_message(A, message(), cx)));
    settle(&s, cx);
    assert!(act(&s, cx, |s, cx| s.queue_message(B, message(), cx)));
    settle(&s, cx);
    let resumes = mock.calls_to("harness_resume");
    assert_eq!(resumes.len(), 2);
    assert_eq!(resumes[0]["engine"], "codex");
    assert!(resumes[0].get("instance").is_none() && resumes[0].get("account").is_none());
    assert_eq!(resumes[1]["engine"], "claude");
    assert_eq!(resumes[1]["instance"], "instance-2");
    assert_eq!(resumes[1]["account"], "compte");
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
async fn reprise_rpc4_moteur_du_travailleur_avant_et_apres_le_statut(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    let (tx, rx) = futures::channel::oneshot::channel::<serde_json::Value>();
    let pending = std::sync::Mutex::new(Some(rx));
    mock.set_override("harness_status", Some(Arc::new(move |_, _| {
        let read = pending.lock().unwrap().take().expect("un seul statut");
        Box::pin(async move { read.await.map_err(|e| e.to_string()) })
    })));
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["harness_workers"])) }))));
    mock.set_override("harness_journal", Some(Arc::new(|params, _| Box::pin(async move {
        if params["taskId"].is_null() || params["kind"] != "task.created" {
            return Ok(json!([]));
        }
        Ok(json!([{"taskId":params["taskId"], "seq":1, "tsMs":1, "kind":"task.created",
            "payload":{"repo":"/projet","instance":"instance-opaque"}}]))
    }))));
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    mock.set_override("harness_workers", Some(Arc::new(|_, _| Box::pin(async {
        let row = |n: usize| json!({"taskId":format!("{A}-w{n}"), "title":"Travail", "engine":"claude", "state":"working"});
        Ok(json!({"enabled":true, "workers":[row(1), row(2), row(3)]}))
    }))));
    connected(&s, cx).await;
    act(&s, cx, |s, _| { s.tasks.insert(A.into(), view(A)); });
    let worker = |n: usize| Update::Status { task_id: format!("{A}-w{n}"), state: TaskState::Running, error: None };
    act(&s, cx, |s, cx| s.on_update(worker(1), cx));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.tasks[&format!("{A}-w1")].engine.is_empty()));
    assert!(mock.calls_to("harness_workers").is_empty());
    tx.send(json!({"available":true, "rpcProtocol":4, "workersProtocol":1})).unwrap();
    settle(&s, cx);
    assert_eq!(mock.calls_to("harness_workers"), [json!({"taskId":A})]);
    act(&s, cx, |s, cx| {
        s.on_update(worker(1), cx);
        s.on_update(worker(2), cx);
        s.on_update(worker(2), cx);
    });
    settle(&s, cx);
    read(&s, cx, |s| {
        for n in 1..=2 {
            let task = &s.tasks[&format!("{A}-w{n}")];
            assert_eq!(task.engine, "claude");
            assert_eq!(task.instance, "instance-opaque");
        }
    });
    act(&s, cx, |s, cx| {
        s.workers_protocol = None;
        s.on_update(worker(3), cx);
    });
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.tasks[&format!("{A}-w3")].engine.is_empty()));
    assert_eq!(mock.calls_to("harness_workers").len(), 2);
    assert!(mock.calls_to("harness_resume").is_empty());
}

#[gpui_kit::test]
async fn reprise_journal_sans_liste_ne_deduit_le_moteur_que_sur_les_anciens_protocoles(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!([{"taskId":A, "seq":1, "tsMs":1, "kind":"task.created", "payload":{"repo":"/projet","instance":"claude"}}]))
    }))));
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    for (protocol, expected) in [(1, "claude"), (2, "claude"), (4, "")] {
        mock.set_override("harness_status", Some(Arc::new(move |_, _| Box::pin(async move {
            Ok(json!({"available":true, "rpcProtocol":protocol, "engineSwitchProtocol":1}))
        }))));
        connected(&s, cx).await;
        assert_eq!(read(&s, cx, |s| s.tasks[A].engine.clone()), expected);
        act(&s, cx, |s, cx| s.disconnect(cx));
    }
}

#[gpui_kit::test]
async fn reprise_rpc4_liste_indisponible_conserve_le_volet_et_filtre_le_journal(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["harness_sessions"])) }))));
    mock.set_override("harness_sessions", Some(Arc::new(|_, _| Box::pin(async { Err("indisponible".into()) }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([
        {"taskId":"desk-cli-abc-123", "seq":1, "tsMs":1, "kind":"task.created", "payload":{"repo":"/projet","engine":"codex"}}
    ])) }))));
    act(&s, cx, |s, _| s.panes = vec![A.into()]);
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert_eq!(s.panes, [A]);
        assert!(s.tasks.is_empty());
        assert_eq!(s.link, HarnessLink::Ready);
    });
    assert!(mock.calls_to("harness_transcript").is_empty());
    assert!(last_toast(cx).unwrap().0.contains("indisponible"));
}

#[gpui_kit::test]
async fn passage_a_bash_retire_le_fil_kernel_meme_si_le_journal_est_incomplet(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "version":"orcharness-bash 0.0.1", "rpcProtocol":4}))
    }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("indisponible".into()) }))));
    mock.set_override("harness_sessions", Some(Arc::new(|_, _| Box::pin(async { Err("indisponible".into()) }))));
    act(&s, cx, |s, _| {
        s.panes = vec![A.into()];
        s.layout = Layout::Cols;
        s.draft_panes = vec![DraftPane { at: 1, slot: DraftSlot::Second }];
        s.assign_draft_project(DraftSlot::Second, Some("/autre".into()));
        s.rt.switching = true;
    });
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert!(s.is_bash() && s.link == HarnessLink::Ready);
        assert!(s.panes.is_empty());
        assert_eq!(s.draft_index(DraftSlot::Second), Some(0));
        assert_eq!(s.draft_project(DraftSlot::Second).map(String::as_str), Some("/autre"));
    });
    assert!(mock.calls_to("harness_resume").is_empty());
}

#[gpui_kit::test]
async fn reprise_rpc4_relecture_du_transcript_ignore_une_ancienne_reponse(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    connected(&s, cx).await;
    let entry = |seq: i64, text: &str| Entry {
        v: 1, seq, ts_ms: 1, turn: Some(1), role: Role::User, message: None, content: vec![Block::text(text)],
        origin: None,
    };
    let (send, receive) = futures::channel::oneshot::channel();
    let receive = std::sync::Mutex::new(Some(receive));
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let receive = receive.lock().unwrap().take().expect("ancienne lecture");
        Box::pin(async move { receive.await.unwrap() })
    })));
    act(&s, cx, |s, cx| {
        s.tasks.insert(A.into(), view(A));
        s.logs.entry(A.into()).or_default().entries.push(entry(2, "Ancien"));
        s.load_transcript(A, true, cx).detach();
    });
    cx.run_until_parked();
    let response = json!([entry(3, "Restauré")]);
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(response.clone()))))));
    act(&s, cx, |s, cx| {
        let change = Update::TranscriptChanged { task_id:A.into(), seq:10, turn:1, reverted:true };
        s.on_update(change.clone(), cx);
        s.on_update(change, cx);
        s.on_update(Update::Entries { task_id:A.into(), seq:11, entries:vec![entry(11, "Suite")] }, cx);
        s.on_update(Update::SessionMetadataChanged { task_id:A.into(), seq:12, title:Some("Titre relu".into()), archived:None }, cx);
    });
    settle(&s, cx);
    send.send(Ok(json!([entry(2, "Périmé")]))).unwrap();
    settle(&s, cx);
    assert_eq!(mock.calls_to("harness_transcript").len(), 2);
    assert_eq!(blocks(&s,cx,A), [Block::text("Restauré"), Block::text("Suite")]);
    read(&s, cx, |s| {
        assert_eq!(s.transcript_revision(A), 10);
        assert_eq!(s.title_of(A), "Titre relu");
    });
}

// Ask n'existe plus : refusé avant tout appel, même par un harness qui le connaît encore.
#[gpui_kit::test]
async fn ask_ne_part_vers_aucun_harness(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::json!({"available": true, "rpcProtocol": 3})) })
    })));
    connected(&s, cx).await;
    let start = new_task(&s, cx, PermissionMode::Ask);
    settle(&s, cx);
    assert_eq!(start.await, None);
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(last_error(cx).is_some_and(|e| e.contains("Ask")));
    let message = act(&s, cx, |s, cx| {
        s.tasks.insert(A.into(), view(A));
        s.send(A, "À vérifier".into(), Some(PermissionMode::Ask), None, cx)
    });
    settle(&s, cx);
    assert!(!message.await);
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
async fn rpc4_refuse_ask_et_un_mode_ecarte_par_le_modele(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::json!({"available": true, "rpcProtocol": 4})) })
    })));
    connected(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.rpc_protocol), Some(4));
    let pending = new_task(&s, cx, PermissionMode::Ask);
    settle(&s, cx);
    assert_eq!(pending.await, None);
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(read(&s, cx, |s| s.tasks.is_empty() && s.echoes.is_empty()));
    assert!(last_error(cx).is_some_and(|e| e.contains("Ask")));

    let pending = new_task(&s, cx, PermissionMode::Auto);
    settle(&s, cx);
    let id = pending.await.expect("démarrée en Auto");
    settle(&s, cx);
    let choice = TurnChoice { model: Some("restreint".into()), ..Default::default() };
    act(&s, cx, |s, cx| {
        let model = serde_json::from_value(serde_json::json!({
            "id": "restreint", "name": "Restreint", "modes": ["auto"]
        })).expect("modèle");
        s.models.insert("claude".into(), vec![model]);
        s.choose(&id, choice.clone(), cx);
        s.choose_mode(&id, PermissionMode::Full, cx);
        assert!(!s.mode_choice.contains_key(&id));
    });
    for mode in [PermissionMode::Ask, PermissionMode::Plan, PermissionMode::Full] {
        let send = act(&s, cx, |s, cx| s.send(&id, "Ne doit pas partir".into(), Some(mode), Some(choice.clone()), cx));
        settle(&s, cx);
        assert!(!send.await);
    }
    assert!(mock.calls_to("harness_send").is_empty());
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert_eq!(read(&s, cx, |s| s.rpc_protocol), None);
}

// AC-1.4 / AC-1.1 : startTask crée la tâche en starting, puis le tour se joue et revient idle
#[gpui_kit::test]
async fn start_task_puis_le_tour_revient_idle(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    let pending = new_task(&s, cx, PermissionMode::Auto);
    cx.run_until_parked();
    let id = read(&s, cx, |s| s.tasks.keys().next().cloned()).expect("tâche provisoire");
    settle(&s, cx);
    assert_eq!(pending.await, Some(id.clone()));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    assert_eq!(read(&s, cx, |s| (s.meta[&id].mode, s.meta[&id].placement)), (Some(PermissionMode::Auto), Some(Placement::Worktree)));
    let b = blocks(&s, cx, &id);
    assert!(matches!(b[0], Block::Text { .. }));
    assert!(b.iter().any(|b| matches!(b, Block::ToolUse { .. })));
    assert!(b.iter().any(|b| matches!(b, Block::ToolResult { .. })));
}

// AC-1.2 : la carte s'affiche, allow la ferme et le tour finit
#[gpui_kit::test]
async fn la_carte_puis_allow(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    mock(cx).confirm_next();
    let pending = new_task(&s, cx, PermissionMode::Auto);
    settle(&s, cx);
    let id = pending.await.expect("démarrée");
    settle(&s, cx);
    let card = read(&s, cx, |s| s.cards.values().next().cloned()).expect("carte");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    let t = act(&s, cx, |s, cx| s.answer(&card.id, AnswerDecision::Allow, Scope::Turn, cx));
    settle(&s, cx);
    t.await;
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.cards.is_empty()));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
    assert!(blocks(&s, cx, &id).iter().any(|b| matches!(b, Block::ToolResult { status, .. } if status == "ok")));
    // L'activité garde la demande et la fin du tour.
    let kinds: Vec<String> = read(&s, cx, |s| s.activity.iter().map(|a| a.kind.as_str().to_string()).collect());
    assert_eq!(kinds, vec!["idle".to_string(), "card".to_string()]);
}

// AC-1.6 : Stop pendant une carte ferme la carte, ajoute la notice et passe idle, la tâche ouverte
#[gpui_kit::test]
async fn stop_pendant_une_carte(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    mock(cx).confirm_next();
    let pending = new_task(&s, cx, PermissionMode::Auto);
    settle(&s, cx);
    let id = pending.await.expect("démarrée");
    settle(&s, cx);
    let t = act(&s, cx, |s, cx| s.stop(&id, cx));
    settle(&s, cx);
    t.await;
    settle(&s, cx);
    let stop = "tour arrêté avant sa fin : arrêté par l’utilisateur";
    assert!(read(&s, cx, |s| s.cards.is_empty()));
    assert_eq!(read(&s, cx, |s| (s.tasks[&id].state, s.tasks[&id].error.clone())), (TaskState::Idle, Some(stop.into())));
    let sent = act(&s, cx, |s, cx| s.send(&id, "Reprends.".into(), Some(PermissionMode::Auto), None, cx));
    settle(&s, cx);
    assert!(sent.await);
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| (s.tasks[&id].state, s.tasks[&id].error.clone())), (TaskState::Idle, None));
    assert_eq!(last_error(cx), None);
}

// AC-1.5 : prêt après le snapshot ; un arrêt du daemon le dit et « Relancer » réabonne
#[gpui_kit::test]
async fn arret_du_daemon_puis_relancer(cx: &mut TestAppContext) {
    // En RPC 4, la barre de titre porte seule l'arrêt : la notification est celle d'avant l'annonce.
    let s = fresh_with(cx, mock::MockOptions { rpc_protocol: None, ..mock::MockOptions::instant() });
    connected(&s, cx).await;
    mock(cx).lose_harness();
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { reason: harness_stopped().into(), attempts: None });
    let (_, label, id) = last_toast(cx).expect("notification");
    assert_eq!(label.as_deref(), Some("Restart"));
    cx.update(|cx| crate::toasts::activate_toast(cx, id));
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
}

#[gpui_kit::test]
async fn arret_rpc4_un_seul_relancer_et_les_diagnostics_restent_visibles(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"available":true, "rpcProtocol":4}))
    }))));
    connected(&s, cx).await;
    mock.lose_harness();
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { reason: "The harness stopped.".into(), attempts: None });
    assert!(last_toast(cx).is_none());
    connected(&s, cx).await;
    let detail = "orcharness-kerneld : journal indisponible (code 7)";
    act(&s, cx, |s, cx| s.lose(detail.into(), None, cx));
    let (text, label, _) = last_toast(cx).expect("diagnostic");
    assert_eq!(text, detail);
    assert_eq!(label.as_deref(), Some("Restart"));
    connected(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert!(last_toast(cx).is_none());
}

// AC-1.5 : un abonnement refusé laisse le lien perdu avec sa raison ; l'arrêt d'une connexion abandonnée est ignoré
#[gpui_kit::test]
async fn abonnement_refuse_lien_perdu(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook: SubscribeHook = Arc::new(|_, _, _| Box::pin(async { Err("paquet termorcharness absent".to_string()) }));
    install(cx, Wrapped { mock: mock::MockHarness::new(mock::MockOptions::instant()), subscribe: hook, calls });
    connected(&s, cx).await;
    assert_eq!(
        read(&s, cx, |s| s.link.clone()),
        HarnessLink::Lost { reason: "paquet termorcharness absent".into(), attempts: Some(2) }
    );
    assert_eq!(last_error(cx).as_deref(), Some("paquet termorcharness absent"));

    install(cx, mock::MockHarness::new(mock::MockOptions::instant()));
    connected(&s, cx).await;
    let first = mock(cx);
    install(cx, mock::MockHarness::new(mock::MockOptions::instant()));
    connected(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    first.lose_harness();
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
}

// AC-1.5 : un premier abonnement refusé est réessayé ; le second aboutit, sans notification
#[gpui_kit::test]
async fn premier_refus_reessaye(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let calls = failing_first(cx, 1);
    connected(&s, cx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(read(&s, cx, |s| (s.link.clone(), s.connected)), (HarnessLink::Ready, true));
    assert!(errors(cx).is_empty());
}

// AC-1.5 : deux refus perdent le lien, une seule notification ; « Réessayer » repart du premier essai
#[gpui_kit::test]
async fn deux_refus_perdent_le_lien(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let calls = failing_first(cx, 3);
    connected(&s, cx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        read(&s, cx, |s| s.link.clone()),
        HarnessLink::Lost { reason: "daemon absent (essai 2)".into(), attempts: Some(2) }
    );
    assert_eq!(errors(cx), vec!["daemon absent (essai 2)".to_string()]);
    let again = act(&s, cx, |s, cx| s.connect(cx));
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Connecting { attempt: 1 });
    settle(&s, cx);
    again.await;
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    // Le harness de nouveau prêt : la notification d'échec n'a plus lieu d'être.
    assert!(errors(cx).is_empty());
}

// AC-1.5 : une connexion abandonnée pendant l'attente du second essai ne fait plus rien
#[gpui_kit::test]
async fn connexion_abandonnee_pendant_l_attente(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, _| s.link_retry_ms = 30_000);
    let calls = failing_first(cx, 5);
    let connecting = act(&s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Connecting { attempt: 2 });
    act(&s, cx, |s, cx| s.disconnect(cx));
    cx.run_until_parked();
    drop(connecting);
    cx.executor().advance_clock(std::time::Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Connecting { attempt: 1 });
    assert!(errors(cx).is_empty());
}

// AC-1.5 : un arrêt du daemon pendant un abonnement refusé ne coupe pas le second essai
#[gpui_kit::test]
async fn arret_pendant_un_abonnement_refuse(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook: SubscribeHook = Arc::new(|n, sink, mock| {
        // Comme le Rust : le daemon parti dit `harnessLost` à l'abonné, puis l'appel échoue.
        if n == 1 {
            lost(&sink);
            return Box::pin(async { Err("termorcharness s'est arrêté (voir termorcharnessd.log)".to_string()) });
        }
        mock.subscribe(sink)
    });
    install(cx, Wrapped { mock: mock::MockHarness::new(mock::MockOptions::instant()), subscribe: hook, calls: calls.clone() });
    connected(&s, cx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(read(&s, cx, |s| s.link.clone()), HarnessLink::Ready);
    assert!(errors(cx).is_empty());
}

// close puis send rouvre la tâche (harness_resume)
#[gpui_kit::test]
async fn close_puis_send_rouvre(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let pending = new_task(&s, cx, PermissionMode::Auto);
    settle(&s, cx);
    let id = pending.await.expect("démarrée");
    settle(&s, cx);
    let t = act(&s, cx, |s, cx| s.close(&id, cx));
    settle(&s, cx);
    t.await;
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Closed);
    let sent = act(&s, cx, |s, cx| s.send(&id, "On reprend.".into(), None, None, cx));
    settle(&s, cx);
    assert!(sent.await);
    settle(&s, cx);
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
}

// ---------- US02 : décider sur la version exacte du plan (T008) ----------

/// Le harness simulé annonce `planDecisionProtocol` et `harness_plan_decide` sur option seulement.
fn plan_options() -> mock::MockOptions {
    mock::MockOptions { plan_decision: true, ..mock::MockOptions::instant() }
}

/// Une session en Plan dont le premier tour a proposé un plan A, encore courant.
async fn plan_a(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext) -> (String, ProposedPlan) {
    connected(s, cx).await;
    assert!(read(s, cx, |s| s.plan_decision_offered()));
    let pending = new_task(s, cx, PermissionMode::Plan);
    settle(s, cx);
    let id = pending.await.expect("démarrée");
    settle(s, cx);
    let plan = read(s, cx, |s| s.plan(&id).and_then(|p| p.current().cloned())).expect("plan A courant");
    (id, plan)
}

/// Les départs de tour et changements de mode de `id` au journal, dans l'ordre.
fn turns_started(mock: &mock::MockHarness, id: &str) -> Vec<JournalEvent> {
    let call = JournalCall {
        limit: 500,
        kinds: Some(vec!["plan.proposed".into(), "turn.started".into(), "task.mode_changed".into()]),
        task_id: Some(id.into()),
        ..Default::default()
    };
    let mut events = mock::MockHarness::block_on(HarnessClient::new(mock.clone()).journal(call)).expect("journal");
    events.retain(|e| e.kind != "plan.proposed");
    events.sort_by_key(|e| e.seq);
    events
}

fn current_plan(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<ProposedPlan> {
    read(s, cx, |s| s.plan(id).and_then(|p| p.current().cloned()))
}

// AC-02.1, AC-02.2, SC-002 : deux décisions sur A depuis deux vues, une seule suite, en Plan ;
// puis A ne s'approuve plus et B s'approuve une fois, en Auto.
#[gpui_kit::test]
async fn plan_deux_decisions_concurrentes_une_seule_suite_puis_b_approuve(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    assert!(a.plan_id.starts_with("plan-") && a.plan_id.len() == 69);
    assert!(!a.text.is_empty() && !a.revision.is_empty());
    mock.clear_calls();
    // La note se partage entre les deux vues ; le verrou aussi.
    act(&s, cx, |s, cx| s.set_plan_note(&id, "préserve la migration".into(), cx));
    let (revise, approve) = act(&s, cx, |s, cx| {
        let revise = s.keep_planning(&id, &a.plan_id, cx);
        assert!(!s.plan_decidable(&id, &a.plan_id), "verrou partagé dès l'envoi");
        (revise, s.approve_plan(&id, &a.plan_id, cx))
    });
    settle(&s, cx);
    revise.await;
    approve.await;
    settle(&s, cx);
    let sent = mock.calls_to("harness_plan_decide");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["decision"], "keep_planning");
    // Une seule suite, toujours en Plan, avec la note.
    let after: Vec<_> = turns_started(&mock, &id).into_iter().filter(|e| e.seq > a.seq).collect();
    assert_eq!(after.iter().filter(|e| e.kind == "turn.started").count(), 1, "{after:?}");
    assert!(!after.iter().any(|e| e.kind == "task.mode_changed"));
    assert!(after[0].payload["consigne"].as_str().unwrap_or_default().contains("préserve la migration"));
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
    // La révision résolue : la note envoyée est retirée, la décision est relue au journal.
    assert_eq!(read(&s, cx, |s| s.plan_note(&id).to_string()), "");
    let b = current_plan(&s, cx, &id).expect("plan B");
    assert_ne!(b.plan_id, a.plan_id);
    // Valider l'ancienne version A : refusé ici, sans appel.
    mock.clear_calls();
    act(&s, cx, |s, cx| s.approve_plan(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    assert!(mock.calls_to("harness_plan_decide").is_empty());
    assert!(read(&s, cx, |s| s.plan(&id).and_then(|p| p.notice.clone())).is_some());
    // B approuvé deux fois de suite : un seul appel, exactement les clés du contrat.
    let (one, two) = act(&s, cx, |s, cx| (s.approve_plan(&id, &b.plan_id, cx), s.approve_plan(&id, &b.plan_id, cx)));
    settle(&s, cx);
    one.await;
    two.await;
    settle(&s, cx);
    assert_eq!(
        mock.calls_to("harness_plan_decide"),
        vec![json!({"taskId": id, "planId": b.plan_id, "decision": "approve", "mode": "auto", "attended": true})]
    );
    let after: Vec<_> = turns_started(&mock, &id).into_iter().filter(|e| e.seq > b.seq).collect();
    assert_eq!(after.iter().filter(|e| e.kind == "turn.started").count(), 1);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Auto));
    let decided = read(&s, cx, |s| s.plan(&id).and_then(|p| p.reading.clone())).expect("relu");
    assert_eq!(decided.latest.as_ref().map(|p| p.plan_id.clone()), Some(b.plan_id.clone()));
    assert_eq!(decided.recorded, Some(PlanRecorded::Approved));
    assert!(decided.current().is_none());
}

// T008 : la note se compte en octets UTF-8, sans caractère nul ; une révision n'envoie jamais de mode.
#[gpui_kit::test]
async fn plan_note_de_revision_bornee_en_octets(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    let wire = Arc::new(parking_lot::Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = wire.clone();
    mock.set_override("harness_plan_decide", Some(Arc::new(move |params, mock| {
        seen.lock().push(params.clone());
        mock.real_call("harness_plan_decide", params)
    })));
    // 4 097 octets accentués : refusé avant tout appel, la note reste.
    let long = format!("{}a", "é".repeat(2048));
    assert_eq!(long.len(), 4097);
    act(&s, cx, |s, cx| s.set_plan_note(&id, long.clone(), cx));
    act(&s, cx, |s, cx| s.keep_planning(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    assert!(wire.lock().is_empty());
    assert_eq!(read(&s, cx, |s| s.plan_note(&id).to_string()), long);
    let notice = read(&s, cx, |s| s.plan(&id).and_then(|p| p.notice.clone())).unwrap_or_default();
    assert!(notice.contains("4,096") || notice.contains("4 096"), "{notice}");
    // Un caractère nul : refusé aussi.
    act(&s, cx, |s, cx| s.set_plan_note(&id, "avant\0après".into(), cx));
    act(&s, cx, |s, cx| s.keep_planning(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    assert!(wire.lock().is_empty());
    assert!(read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)));
    // 4 096 octets accentués : envoyés tels quels, sans mode.
    let exact = "é".repeat(2048);
    act(&s, cx, |s, cx| s.set_plan_note(&id, exact.clone(), cx));
    act(&s, cx, |s, cx| s.keep_planning(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    let sent = wire.lock().clone();
    assert_eq!(sent, vec![json!({"taskId": id, "planId": a.plan_id, "decision": "keep_planning", "note": exact, "attended": true})]);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
    let reading = read(&s, cx, |s| s.plan(&id).and_then(|p| p.reading.clone())).expect("relu");
    assert_ne!(reading.latest.map(|p| p.plan_id), Some(a.plan_id.clone()));
}

// AC-02.3 : B remplace A ailleurs ; valider A ne reporte rien sur B, la note reste.
#[gpui_kit::test]
async fn plan_remplace_ailleurs_aucun_accord_reporte_sur_b(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    act(&s, cx, |s, cx| s.set_plan_note(&id, "garde l’API publique".into(), cx));
    // Une autre fenêtre (un autre client) demande une révision de A ; cette vue l'ignore encore.
    let other = json!({"taskId": id, "planId": a.plan_id, "decision": "keep_planning"});
    let approve = act(&s, cx, |s, cx| {
        mock::MockHarness::block_on(mock.real_call("harness_plan_decide", other)).expect("révision ailleurs");
        assert!(s.plan_decidable(&id, &a.plan_id), "la vue n'a pas encore relu");
        s.approve_plan(&id, &a.plan_id, cx)
    });
    settle(&s, cx);
    approve.await;
    settle(&s, cx);
    // Le harness a refusé l'accord sur A : aucune exécution, le mode reste Plan.
    let after: Vec<_> = turns_started(&mock, &id).into_iter().filter(|e| e.seq > a.seq).collect();
    assert_eq!(after.iter().filter(|e| e.kind == "turn.started").count(), 1);
    assert!(!after.iter().any(|e| e.kind == "task.mode_changed"));
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
    let b = current_plan(&s, cx, &id).expect("B courant");
    assert_ne!(b.plan_id, a.plan_id);
    let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
    assert!(slot.attempt.is_none(), "{slot:?}");
    assert!(slot.notice.is_some());
    assert_eq!(read(&s, cx, |s| s.plan_note(&id).to_string()), "garde l’API publique");
    assert!(read(&s, cx, |s| s.plan_decidable(&id, &b.plan_id)));
}

// AC-02.3 : réponse perdue puis lien coupé ; la note reste, rien n'est renvoyé à l'aveugle, la
// décision enregistrée est relue au retour.
#[gpui_kit::test]
async fn plan_reponse_perdue_relit_le_journal_sans_nouvel_envoi(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    act(&s, cx, |s, cx| s.set_plan_note(&id, "préserve la migration".into(), cx));
    // La décision est prise en compte, mais la réponse se perd avec le lien.
    mock.set_override("harness_plan_decide", Some(Arc::new(|params, mock| {
        let _ = mock::MockHarness::block_on(mock.real_call("harness_plan_decide", params));
        mock.lose_harness();
        Box::pin(async { Err("connexion perdue".to_string()) })
    })));
    mock.clear_calls();
    act(&s, cx, |s, cx| s.keep_planning(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    assert!(matches!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { .. }));
    let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
    assert!(matches!(slot.attempt.as_ref().map(|t| &t.phase), Some(PlanPhase::Unconfirmed { .. })), "{slot:?}");
    assert_eq!(read(&s, cx, |s| s.plan_note(&id).to_string()), "préserve la migration");
    // Aucun nouvel accord à l'aveugle tant que le journal n'est pas relu.
    act(&s, cx, |s, cx| s.approve_plan(&id, &a.plan_id, cx)).await;
    assert_eq!(mock.calls_to("harness_plan_decide").len(), 1);
    // Retour : la décision enregistrée est relue, la révision est résolue sans second appel.
    mock.set_override("harness_plan_decide", None);
    connected(&s, cx).await;
    settle(&s, cx);
    assert_eq!(mock.calls_to("harness_plan_decide").len(), 1);
    let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
    assert!(slot.attempt.is_none(), "{slot:?}");
    assert_eq!(read(&s, cx, |s| s.plan_note(&id).to_string()), "");
    let after: Vec<_> = turns_started(&mock, &id).into_iter().filter(|e| e.seq > a.seq).collect();
    assert_eq!(after.iter().filter(|e| e.kind == "turn.started").count(), 1);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
}

// Une réponse `null` n'est pas le départ du tour : l'exécution ne s'affiche qu'au tour suivant.
#[gpui_kit::test]
async fn plan_reponse_vide_n_affiche_pas_l_execution(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    // Le harness accepte sans rien démarrer encore.
    mock.set_override("harness_plan_decide", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
    act(&s, cx, |s, cx| s.approve_plan(&id, &a.plan_id, cx)).await;
    settle(&s, cx);
    let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
    assert_eq!(slot.attempt.as_ref().map(|t| t.phase.clone()), Some(PlanPhase::Accepted));
    assert_eq!(slot.reading.as_ref().and_then(|r| r.recorded), None);
    assert!(!read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)));
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
}

// Sans option du simulateur : rien n'est proposé ni lu.
#[gpui_kit::test]
async fn plan_sans_protocole_aucune_decision_ni_lecture(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    assert!(!read(&s, cx, |s| s.plan_decision_offered()));
    let pending = new_task(&s, cx, PermissionMode::Plan);
    settle(&s, cx);
    let id = pending.await.expect("démarrée");
    settle(&s, cx);
    let mock = mock(cx);
    assert!(mock.calls_to("harness_journal").iter().all(|c| !c.to_string().contains("plan.proposed")));
    assert!(read(&s, cx, |s| s.plan(&id).is_none()));
    let fake = format!("plan-{}", "a".repeat(64));
    act(&s, cx, |s, cx| s.approve_plan(&id, &fake, cx)).await;
    assert!(mock.calls_to("harness_plan_decide").is_empty());
}

async fn close(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    let closed = cx.update(harness_client).close(TaskCall::new(id));
    settle(s, cx);
    closed.await.expect("fermée");
    settle(s, cx);
    assert_eq!(read(s, cx, |s| s.tasks[id].state), TaskState::Closed);
}

// Vu dans l'app : relancée pendant qu'un plan attend, ses boutons étaient inactifs. La décision
// rouvre la session, une seule fois ; un harness qui ne le fait pas garde les boutons éteints.
#[gpui_kit::test]
async fn plan_decide_sur_une_session_fermee(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, a) = plan_a(&s, cx).await;
    let mock = mock(cx);
    close(&s, cx, &id).await;
    assert_eq!(current_plan(&s, cx, &id).as_ref(), Some(&a), "le plan attend toujours");
    act(&s, cx, |s, _| s.session_protocols.dormant_decision_protocol = None);
    assert!(!read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)));
    act(&s, cx, |s, _| s.session_protocols.dormant_decision_protocol = Some(1));
    assert!(read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)));
    mock.clear_calls();
    let (one, two) = act(&s, cx, |s, cx| (s.approve_plan(&id, &a.plan_id, cx), s.approve_plan(&id, &a.plan_id, cx)));
    settle(&s, cx);
    one.await;
    two.await;
    settle(&s, cx);
    assert_eq!(mock.calls_to("harness_plan_decide").len(), 1);
    assert!(mock.calls_to("harness_resume").is_empty() && mock.calls_to("harness_send").is_empty(), "le harness la rouvre seul");
    let after: Vec<_> = turns_started(&mock, &id).into_iter().filter(|e| e.seq > a.seq).collect();
    assert_eq!(after.iter().filter(|e| e.kind == "turn.started").count(), 1);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Auto));
    let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
    assert_eq!(slot.reading.as_ref().and_then(|r| r.recorded), Some(PlanRecorded::Approved));
    assert!(slot.attempt.is_none() && slot.told().is_none(), "{slot:?}");
}

// Le harness refuse : la phrase est dans la langue de la fenêtre, le nouveau plan est montré.
#[gpui_kit::test]
async fn plan_refuse_se_dit_dans_la_langue_et_montre_le_nouveau(cx: &mut TestAppContext) {
    // L'autre décision peut aussi se lire au journal avant que le refus n'arrive.
    for (language, said) in [
        (Language::English, ["A newer plan replaced this one.", "Another decision on this plan was recorded first."]),
        (Language::French, ["Un plan plus récent a remplacé celui-ci.", "Une autre décision sur ce plan a été enregistrée d’abord."]),
    ] {
        let s = fresh_with(cx, plan_options());
        let (id, a) = plan_a(&s, cx).await;
        let mock = mock(cx);
        // Révisé depuis une autre fenêtre : celle-ci montre encore l'ancien.
        let other = json!({"taskId": id, "planId": a.plan_id, "decision": "keep_planning"});
        mock.set_override("harness_plan_decide", Some(Arc::new(|_, _| {
            Box::pin(async { Err("the proposed plan is unknown or has been superseded".to_string()) })
        })));
        let approve = act(&s, cx, |s, cx| {
            mock::MockHarness::block_on(mock.real_call("harness_plan_decide", other)).expect("révision ailleurs");
            with_language(language, || s.approve_plan(&id, &a.plan_id, cx))
        });
        with_language(language, || settle(&s, cx));
        approve.await;
        with_language(language, || settle(&s, cx));
        let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
        assert!(slot.told().is_some_and(|t| said.iter().any(|s| t.starts_with(s))), "{slot:?}");
        assert!(slot.attempt.is_none());
        assert_ne!(slot.current().map(|p| p.plan_id.clone()), Some(a.plan_id.clone()), "le nouveau plan est là");
        assert!(slot.current().is_some());
    }
}

fn plan_event(seq: i64, turn: Option<i64>, kind: &str, payload: serde_json::Value) -> JournalEvent {
    JournalEvent { seq, ts_ms: seq, task_id: A.into(), turn, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
}

fn proposed(seq: i64, id: &str) -> JournalEvent {
    plan_event(seq, Some(1), "plan.proposed", json!({"planId": id, "text": "1. Lire\n2. Corriger", "engine": "codex", "revision": "abc123"}))
}

/// Un plan en attente, puis ce qu'une décision a laissé au journal.
fn after_plan(id: &str, then: &[(&str, serde_json::Value)]) -> Vec<JournalEvent> {
    let mut events = vec![
        plan_event(1, None, "task.created", json!({"permissionMode": "plan"})),
        plan_event(2, Some(1), "turn.started", json!({})),
        proposed(3, id),
        plan_event(4, Some(1), "turn.finished", json!({"checkpoint": "abc123"})),
    ];
    events.extend((5..).zip(then).map(|(seq, (kind, payload))| plan_event(seq, None, kind, payload.clone())));
    events
}

// Ce que le Kernel écrit quand il rouvre la session d'un plan : la décision, le mode qu'elle
// donne, puis son tour, ou son retrait avec la raison.
#[test]
fn plan_lecture_d_une_decision_sans_tour() {
    let a = format!("plan-{}", "0123456789abcdef".repeat(4));
    let decided = |admission: &str, mode: &str| ("turn.queued_by_user", json!({"admissionId": admission, "decision": {"plan": a}, "permissionMode": mode}));
    let mode = |to: &str| ("task.mode_changed", json!({"to": to}));
    let failed = |admission: &str, reason: &str| ("turn.admission_failed", json!({"admissionId": admission, "reason": reason}));
    // Coupée par un arrêt, avant puis après le changement de mode : elle attend.
    for cut in [vec![decided("1", "auto")], vec![decided("1", "auto"), mode("auto")]] {
        let reading = plan_reading(&after_plan(&a, &cut));
        assert_eq!((reading.stale, reading.waiting), (None, Some(PlanDecisionKind::Approve)));
        assert!(reading.current().is_some());
    }
    assert_eq!(plan_reading(&after_plan(&a, &[decided("1", "plan")])).waiting, Some(PlanDecisionKind::KeepPlanning));
    // Retirée : le plan attend, avec la raison.
    let withdrawn = [decided("1", "auto"), mode("auto"), mode("plan"), failed("1", "codex exited")];
    let reading = plan_reading(&after_plan(&a, &withdrawn));
    assert_eq!((reading.stale, reading.waiting, reading.failed.as_deref()), (None, None, Some("codex exited.")));
    // Décidée de nouveau : l'échec d'avant ne compte plus.
    let mut again = withdrawn.to_vec();
    again.push(decided("2", "auto"));
    let reading = plan_reading(&after_plan(&a, &again));
    assert_eq!((reading.waiting, reading.failed), (Some(PlanDecisionKind::Approve), None));
    // Le mode changé par quelqu'un d'autre périme toujours le plan.
    let mut moved = withdrawn.to_vec();
    moved.push(mode("auto"));
    assert_eq!(plan_reading(&after_plan(&a, &moved)).stale, Some(PlanStale::ModeChanged));
    assert_eq!(plan_reading(&after_plan(&a, &[mode("auto")])).stale, Some(PlanStale::ModeChanged));
}

// Un refus du harness avant tout enregistrement : une phrase, et les boutons restent si le plan
// est toujours le bon.
#[gpui_kit::test]
async fn plan_refuse_avant_enregistrement_garde_ses_boutons(cx: &mut TestAppContext) {
    for (error, said) in [
        ("the approved mode exceeds this task's permission ceiling", "This session can’t switch to Auto."),
        ("task desk-1 is releasing its worktree", "Another operation is running on this session."),
        ("the task is already working", "A turn is already running in this session."),
        // Inconnu : le journal est relu, et la raison reste avec ce qu'il montre.
        ("no such account", "Decision unconfirmed (no such account). The log shows no follow-up"),
    ] {
        let s = fresh_with(cx, plan_options());
        let (id, a) = plan_a(&s, cx).await;
        let mock = mock(cx);
        close(&s, cx, &id).await;
        mock.set_override("harness_plan_decide", Some(Arc::new(move |_, _| Box::pin(async move { Err(error.to_string()) }))));
        act(&s, cx, |s, cx| s.approve_plan(&id, &a.plan_id, cx)).await;
        settle(&s, cx);
        let told = read(&s, cx, |s| s.plan(&id).and_then(|p| p.told())).unwrap_or_default();
        assert!(told.starts_with(said), "{error} : {told}");
        assert!(read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)), "{error}");
        assert!(turns_started(&mock, &id).iter().all(|e| e.seq < a.seq));
    }
}

// Un plan de plus de 4 096 caractères : le harness coupe la charge de sa décision et de son tour.
// L'admission suffit à les rapprocher ; la note envoyée se reconnaît au début du texte.
#[test]
fn plan_long_sa_decision_se_lit_malgre_la_coupe() {
    let a = format!("plan-{}", "0123456789abcdef".repeat(4));
    let turn = |seq, payload| plan_event(seq, Some(2), "turn.started", payload);
    for (mode, recorded) in [("auto", PlanRecorded::Approved), ("plan", PlanRecorded::KeptPlanning)] {
        let mut events = after_plan(&a, &[
            ("turn.queued_by_user", json!({"truncated": "{\"admissionId\":", "admissionId": "1", "decision": {"plan": a}, "permissionMode": mode})),
            ("task.mode_changed", json!({"to": mode})),
        ]);
        events.push(turn(7, json!({"truncated": "{\"admissionId\":", "admissionId": "1"})));
        let reading = plan_reading(&events);
        assert_eq!((reading.recorded, reading.waiting, reading.current().is_some()), (Some(recorded), None, false), "{mode}");
        // Un tour d'une autre admission n'est pas cette décision.
        events.last_mut().unwrap().payload.insert("admissionId".into(), json!("9"));
        assert_eq!(plan_reading(&events).recorded, Some(PlanRecorded::Other));
    }
}

// La session ne se rouvre pas : le plan reste, avec la raison, et se décide de nouveau. Même
// après une relance de la fenêtre, qui avait retenu l'accord.
#[gpui_kit::test]
async fn plan_non_execute_reste_en_attente_avec_la_raison(cx: &mut TestAppContext) {
    for (then, said) in [
        (vec![("turn.admission_failed", json!({"admissionId": "1", "reason": "codex exited"}))], "nothing ran: codex exited. The plan is still waiting"),
        (vec![], "Your decision is recorded, but nothing has started yet."),
    ] {
        let s = fresh_with(cx, plan_options());
        let (id, a) = plan_a(&s, cx).await;
        let mock = mock(cx);
        close(&s, cx, &id).await;
        // Le harness accepte ; le journal dit ensuite ce qu'il en est advenu.
        let mut journal = after_plan(&a.plan_id, &[("turn.queued_by_user", json!({"admissionId": "1", "decision": {"plan": a.plan_id}, "permissionMode": "auto"}))]);
        journal.extend(then.into_iter().map(|(kind, payload)| plan_event(6, None, kind, payload)));
        for event in &mut journal {
            event.task_id = id.clone();
        }
        let journal = serde_json::to_value(&journal).unwrap();
        mock.set_override("harness_journal", Some(Arc::new(move |_, _| {
            let journal = journal.clone();
            Box::pin(async move { Ok(journal) })
        })));
        mock.set_override("harness_plan_decide", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
        act(&s, cx, |s, cx| s.approve_plan(&id, &a.plan_id, cx)).await;
        settle(&s, cx);
        let slot = read(&s, cx, |s| s.plan(&id).cloned()).expect("emplacement");
        assert!(slot.attempt.is_none(), "{slot:?}");
        assert!(slot.told().is_some_and(|t| t.contains(said)), "{:?}", slot.told());
        assert!(read(&s, cx, |s| s.plan_decidable(&id, &a.plan_id)), "les boutons reviennent");
    }
}

// Une question posée quand l'app s'est arrêtée : elle revient avec la session fermée, la réponse
// part une fois avec la tâche, et un refus se dit dans une phrase.
#[gpui_kit::test]
async fn question_laissee_par_un_arret(cx: &mut TestAppContext) {
    let s = fresh_with(cx, plan_options());
    let (id, _) = plan_a(&s, cx).await;
    let mock = mock(cx);
    let left = json!({"id": "question-7", "taskId": id, "turn": 1, "questions": [
        {"id": "base", "header": "Base", "question": "Laquelle ?", "options": [{"label": "SQLite", "description": ""}, {"label": "Postgres", "description": ""}]}
    ]});
    let shown = left.clone();
    mock.set_override("harness_question_left", Some(Arc::new(move |_, _| {
        let left = shown.clone();
        Box::pin(async move { Ok(left) })
    })));
    assert!(read(&s, cx, |s| s.question_for(&id).is_none()), "ouverte : le harness la dit lui-même");
    close(&s, cx, &id).await;
    let question = read(&s, cx, |s| s.question_for(&id).cloned()).expect("relue à la fermeture");
    assert_eq!(question.id, "question-7");
    let answers = QuestionAnswers::from([("base".into(), vec!["SQLite".into()])]);
    // Refusée : la question reste, avec une phrase.
    mock.set_override("harness_answer_question", Some(Arc::new(|_, _| Box::pin(async { Err("task desk-1 is releasing its worktree".to_string()) }))));
    act(&s, cx, |s, cx| s.answer_question("question-7", answers.clone(), cx)).await;
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.question_error("question-7").is_some_and(|e| e.starts_with("Another operation is running"))));
    // Acceptée : deux clics, un envoi, et la question s'en va.
    mock.set_override("harness_answer_question", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
    mock.set_override("harness_question_left", None);
    mock.clear_calls();
    let (one, two) = act(&s, cx, |s, cx| (s.answer_question("question-7", answers.clone(), cx), s.answer_question("question-7", answers.clone(), cx)));
    settle(&s, cx);
    one.await;
    two.await;
    settle(&s, cx);
    assert_eq!(
        mock.calls_to("harness_answer_question"),
        [json!({"questionId": "question-7", "answers": {"base": ["SQLite"]}, "taskId": id, "attended": true})]
    );
    assert!(read(&s, cx, |s| s.question_for(&id).is_none()));
}

// T008/T009 : la proposition courante, ses invalidations et la décision relue au journal.
#[test]
fn plan_lecture_du_journal_courante_perimee_et_decision_enregistree() {
    let a = format!("plan-{}", "0123456789abcdef".repeat(4));
    let created = plan_event(1, None, "task.created", json!({"permissionMode": "plan"}));
    let finished = |seq, checkpoint: &str| plan_event(seq, Some(1), "turn.finished", json!({"checkpoint": checkpoint}));
    let base = vec![created.clone(), plan_event(2, Some(1), "turn.started", json!({})), proposed(3, &a), finished(4, "abc123")];
    let reading = plan_reading(&base);
    assert_eq!(reading.current().map(|p| (p.plan_id.as_str(), p.turn, p.seq)), Some((a.as_str(), 1, 3)));
    assert_eq!(reading.recorded, None);
    // Tour pas fini, ou fini sur une autre révision, ou fin d'un autre tour.
    assert_eq!(plan_reading(&base[..3]).stale, Some(PlanStale::NotFinished));
    let mut other = base.clone();
    other[3] = finished(4, "abc124");
    assert_eq!(plan_reading(&other).stale, Some(PlanStale::NotFinished));
    other[3] = plan_event(4, Some(2), "turn.finished", json!({"checkpoint": "abc123"}));
    assert_eq!(plan_reading(&other).stale, Some(PlanStale::NotFinished));
    // Chaque événement qui invalide.
    for (kind, why) in [
        ("turn.started", PlanStale::TurnStarted),
        ("checkpoint.restore_started", PlanStale::Restored),
        ("checkpoint.restored", PlanStale::Restored),
        ("task.rebased", PlanStale::Rebased),
        ("task.engine_changed", PlanStale::EngineChanged),
        ("task.mode_changed", PlanStale::ModeChanged),
    ] {
        let mut events = base.clone();
        events.push(plan_event(5, Some(2), kind, json!({"to": "plan"})));
        let reading = plan_reading(&events);
        assert!(reading.current().is_none(), "{kind}");
        assert_eq!(reading.stale, Some(why), "{kind}");
    }
    // Mode autre que Plan, ou inconnu.
    let mut auto = base.clone();
    auto[0] = plan_event(1, None, "task.created", json!({"permissionMode": "auto"}));
    assert_eq!(plan_reading(&auto).stale, Some(PlanStale::NotPlanMode));
    assert_eq!(plan_reading(&base[1..]).stale, Some(PlanStale::NotPlanMode));
    // Une proposition plus récente remplace A ; illisible, elle ne rend pas A courante.
    let b = format!("plan-{}", "f".repeat(64));
    let mut replaced = base.clone();
    replaced.extend([proposed(5, &b), finished(6, "abc123")]);
    assert_eq!(plan_reading(&replaced).current().map(|p| p.plan_id.clone()), Some(b.clone()));
    for bad in [
        json!({"planId": "plan-court", "text": "x", "engine": "codex", "revision": "abc123"}),
        json!({"planId": format!("plan-{}", "A".repeat(64)), "text": "x", "engine": "codex", "revision": "abc123"}),
        json!({"planId": b, "text": "", "engine": "codex", "revision": "abc123"}),
        json!({"planId": b, "text": "x", "engine": "codex"}),
        json!({"truncated": "{\"planId\":\"plan-…"}),
    ] {
        let mut events = base.clone();
        events.extend([plan_event(5, Some(1), "plan.proposed", bad.clone()), finished(6, "abc123")]);
        let reading = plan_reading(&events);
        assert!(reading.current().is_none() && reading.latest.is_none() && reading.unreadable, "{bad}");
    }
    // Sans tour, la proposition n'est pas lisible non plus.
    let mut no_turn = base.clone();
    no_turn[2].turn = None;
    assert!(plan_reading(&no_turn).unreadable);
    // Un tour ordinaire, même en mode Plan, ne confirme pas une note de révision.
    let mut unrelated = base.clone();
    unrelated.push(plan_event(5, Some(2), "turn.started", json!({"consigne":"tout autre message"})));
    assert_eq!(recorded_decision(&unrelated, &a), Some(PlanRecorded::Other));
    unrelated[4].task_id = "autre".into();
    assert!(plan_reading(&unrelated).unreadable);
    assert_eq!(recorded_decision(&unrelated, &a), None);
    // Reconnaître la suite exacte de la proposition, avec son mode effectif.
    let mut approved = base.clone();
    approved.extend([
        plan_event(5, None, "task.mode_changed", json!({"to": "auto"})),
        plan_event(6, Some(2), "turn.started", json!({"consigne":"The operator approved the following plan. Implement it now within the session's permissions.\n\n1. Lire\n2. Corriger"})),
    ]);
    assert_eq!(plan_reading(&approved).recorded, Some(PlanRecorded::Approved));
    assert_eq!(recorded_decision(&approved, &a), Some(PlanRecorded::Approved));
    let mut revised = base.clone();
    revised.push(plan_event(5, Some(2), "turn.started", json!({"consigne":"Continue planning and consider this operator feedback:\nnote\n\nPrevious proposal:\n1. Lire\n2. Corriger"})));
    assert_eq!(recorded_decision(&revised, &a), Some(PlanRecorded::KeptPlanning));
    // Une restauration avant le tour suivant : ce tour ne tranche pas la proposition.
    let mut restored = base.clone();
    restored.extend([plan_event(5, None, "checkpoint.restored", json!({})), plan_event(6, Some(2), "turn.started", json!({}))]);
    assert_eq!(recorded_decision(&restored, &a), None);
    assert_eq!(recorded_decision(&base, &a), None);
}


#[gpui_kit::test]
async fn plan_reprise_isole_le_profil_et_refuse_une_version_inconnue(cx:&mut TestAppContext) {
    let store = fresh_with(cx,plan_options());
    let (id,plan) = plan_a(&store,cx).await;
    let (disk,key) = act(&store,cx,|s,cx|{
        s.set_plan_note(&id,"conserver A".into(),cx);
        (crate::persist::storage(cx),s.plan_key(&id))
    });
    let text=disk.get(&key).expect("note durable");
    assert!(text.contains("conserver A"));
    act(&store,cx,|s,cx|{
        let mut restarted=AgentsStore::empty();
        restarted.rt.plan_profile=s.rt.plan_profile.clone();
        restarted.restore_plan(&id,cx);
        assert_eq!(restarted.plan_note(&id),"conserver A");
        let mut other=AgentsStore::empty();
        other.rt.plan_profile=Some("autre-profil".into());
        other.restore_plan(&id,cx);
        assert_eq!(other.plan_note(&id),"");
    });
    let newer=json!({"version":2,"note":"ne pas effacer","pending":null}).to_string();
    disk.set(&key,&newer).unwrap();
    let client=mock(cx);
    client.clear_calls();
    act(&store,cx,|s,cx|s.approve_plan(&id,&plan.plan_id,cx)).await;
    assert!(client.calls_to("harness_plan_decide").is_empty());
    assert_eq!(disk.get(&key).as_deref(),Some(newer.as_str()));
    act(&store,cx,|s,cx|{
        s.rt.plan_files.clear();
        s.restore_plan(&id,cx);
        assert!(!s.plan_decidable(&id,&plan.plan_id));
        s.set_plan_note(&id,"local".into(),cx);
    });
    assert_eq!(disk.get(&key),Some(newer));
}

#[gpui_kit::test]
async fn plan_un_recu_nefface_pas_la_note_retouchee_depuis_une_autre_vue(cx:&mut TestAppContext) {
    let store = fresh_with(cx,plan_options());
    let (id,plan) = plan_a(&store,cx).await;
    let task=act(&store,cx,|s,cx|{
        s.set_plan_note(&id,"ancienne consigne".into(),cx);
        let pending=s.keep_planning(&id,&plan.plan_id,cx);
        s.set_plan_note(&id,"autre consigne".into(),cx);
        let mut recovered=AgentsStore::empty();
        recovered.rt.plan_profile=s.rt.plan_profile.clone();
        recovered.restore_plan(&id,cx);
        assert_eq!(recovered.plan_note(&id),"autre consigne");
        assert!(matches!(recovered.plan(&id).and_then(|p|p.attempt.as_ref()).map(|a|&a.phase),
                         Some(PlanPhase::Unconfirmed {checked:false})));
        pending
    });
    settle(&store,cx);
    task.await;
    settle(&store,cx);
    assert_eq!(read(&store,cx,|s|s.plan_note(&id).to_string()),"autre consigne");
    let calls=mock(cx).calls_to("harness_plan_decide");
    assert_eq!(calls.len(),1);
    assert_eq!(calls[0]["note"],"ancienne consigne");
}

#[gpui_kit::test]
async fn plan_disque_plein_ne_part_pas(cx:&mut TestAppContext) {
    let store = fresh_with(cx,plan_options());
    let (id,plan) = plan_a(&store,cx).await;
    let client=mock(cx);
    client.clear_calls();
    let disk=cx.update(|cx|crate::persist::storage(cx));
    disk.set_failing(Some("disque plein"));
    act(&store,cx,|s,cx|{
        s.set_plan_note(&id,"texte conservé".into(),cx);
        s.approve_plan(&id,&plan.plan_id,cx)
    }).await;
    disk.set_failing(None);
    assert!(client.calls_to("harness_plan_decide").is_empty());
    assert_eq!(read(&store,cx,|s|s.plan_note(&id).to_string()),"texte conservé");
    assert!(read(&store,cx,|s|s.plan(&id).and_then(|p|p.notice.as_ref()).is_some_and(|text|text.contains("disque plein"))));
}

/// US05 · Annuler et rétablir un tour (T021). Trois tours terminés, un quatrième texte au
/// brouillon ; ordre des messages et empreinte des fichiers relevés avant et après chaque édition.
mod edition {
    use super::*;
    use crate::compose::drafts::{Draft, DraftsStore};
    use crate::store::history::{EditOp, EditPhase, ThreadPrint, UndoOffer, files_digest};

    const DRAFT: &str = "Quatrième texte non envoyé.";
    const TURNS: [&str; 3] = ["Tour un.", "Tour deux.", "Tour trois."];

    /// Le fil « 3 tours + brouillon » sur un double de l'édition `edit`.
    async fn three_turns(cx: &mut TestAppContext, edit: Option<mock::MockTurnEdit>) -> (gpui_kit::Entity<AgentsStore>, mock::MockHarness, String) {
        let s = fresh(cx);
        let mock = mock(cx);
        mock.set_turn_edit(edit);
        connected(&s, cx).await;
        let pending = act(&s, cx, |s, cx| s.start_task(NewTask {
            repo: Some("C:/Projets/inser".into()),
            engine: "claude".into(),
            placement: Some(Placement::Worktree),
            mode: Some(PermissionMode::Auto),
            consigne: TURNS[0].into(),
            ..Default::default()
        }, cx));
        settle(&s, cx);
        let id = pending.await.expect("démarrée");
        settle(&s, cx);
        for text in &TURNS[1..] {
            let sent = act(&s, cx, |s, cx| s.send(&id, text.to_string(), None, None, cx));
            settle(&s, cx);
            assert!(sent.await);
            settle(&s, cx);
        }
        let reads = act(&s, cx, |s, cx| (s.load_transcript(&id, true, cx), s.load_changes(&id, cx)));
        settle(&s, cx);
        reads.0.await;
        reads.1.await;
        settle(&s, cx);
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&id, Draft::text(DRAFT), cx)));
        assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
        (s, mock, id)
    }

    fn draft(cx: &mut TestAppContext, id: &str) -> String {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft(id).text)
    }

    fn print(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> ThreadPrint {
        read(s, cx, |s| s.thread_print(id))
    }

    /// L'empreinte des fichiers telle que le harness simulé les tient, calculée hors du store.
    fn host_files(mock: &mock::MockHarness, id: &str) -> String {
        files_digest(&mock.changes_of(id).expect("changements"))
    }

    fn order(texts: &[&str]) -> Vec<(i64, String)> {
        texts.iter().enumerate().map(|(i, t)| (i as i64 + 1, t.to_string())).collect()
    }

    fn start_undo(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> gpui_kit::Task<()> {
        act(s, cx, |s, cx| s.undo_turn(id, cx))
    }

    async fn done(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, task: gpui_kit::Task<()>) {
        settle(s, cx);
        task.await;
        settle(s, cx);
    }

    async fn undo(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
        let task = start_undo(s, cx, id);
        done(s, cx, task).await;
    }

    async fn redo(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
        let task = act(s, cx, |s, cx| s.redo_turn(id, cx));
        done(s, cx, task).await;
    }

    // AC-05.1 et SC-005 : l'aller-retour restitue le même ordre une fois, la même empreinte des
    // fichiers, et le brouillon existant n'est jamais touché ; la consigne est récupérable à côté.
    #[gpui_kit::test]
    async fn annuler_puis_retablir_trois_tours_garde_ordre_fichiers_et_brouillon(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        let before = print(&s, cx, &id);
        assert_eq!(before.order, order(&TURNS));
        let files = before.files.clone().expect("fichiers relus");
        assert_eq!(files, host_files(&mock, &id));
        assert_eq!(offer(&s, cx, &id), UndoOffer::Ready { turn: 3, text: "Tour trois.".into() });

        undo(&s, cx, &id).await;
        assert_eq!(mock.calls_to("harness_undo_turn"), [json!({"taskId": id})]);
        assert_eq!(mock.turn_edits().len(), 1);
        let after = print(&s, cx, &id);
        assert_eq!(after.order, order(&TURNS[..2]));
        assert_eq!(after.files.as_deref(), Some(files.as_str()));
        assert_eq!(host_files(&mock, &id), files);
        assert!(mock.transcript_of(&id).iter().all(|e| e.turn != Some(3)));
        assert_eq!(draft(cx, &id), DRAFT);
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).expect("édition");
            assert_eq!(edit.phase, EditPhase::Ready);
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Tour trois."));
            assert_eq!(edit.redo.as_ref().map(|r| r.turn), Some(3));
            assert!(edit.doubt.is_none() && edit.expired.is_none());
            let report = edit.reports.last().unwrap();
            assert_eq!((report.op, report.turn, &report.before, &report.after), (EditOp::Undo, 3, &before, &after));
        });

        redo(&s, cx, &id).await;
        assert_eq!(mock.calls_to("harness_redo_turn"), [json!({"taskId": id})]);
        assert_eq!(mock.turn_edits().len(), 2);
        let back = print(&s, cx, &id);
        // L'ordre initial revient, une seule fois.
        assert_eq!(back, before);
        assert_eq!(back.order.iter().filter(|(_, t)| t == "Tour trois.").count(), 1);
        // Preuve SC-005 (données fictives) : ordre et empreintes avant, après annulation, après rétablissement.
        for (step, p) in [("avant", &before), ("annulé", &after), ("rétabli", &back)] {
            eprintln!("SC-005 {step}: ordre={:?} ordre#={} fichiers#={}", p.order, &p.order_digest()[..12], &p.files.as_deref().unwrap_or("-")[..12]);
        }
        assert_eq!(host_files(&mock, &id), files);
        assert_eq!(draft(cx, &id), DRAFT);
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).expect("édition");
            assert!(edit.redo.is_none() && edit.recovered.is_none() && edit.doubt.is_none());
            assert_eq!(edit.reports.last().map(|r| (r.op, r.turn)), Some((EditOp::Redo, 3)));
        });
        // Plus rien à rétablir : refusé sans appel.
        redo(&s, cx, &id).await;
        assert_eq!(mock.calls_to("harness_redo_turn").len(), 1);
        assert!(errors(cx).is_empty(), "{:?}", errors(cx));
    }

    // AC-05.2 : un nouveau départ accepté depuis l'annulation clôt le rétablissement ; Inser dit
    // pourquoi et garde le texte récupéré, sans appel.
    #[gpui_kit::test]
    async fn retablir_apres_un_nouveau_tour_explique_l_expiration_et_garde_le_texte(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        undo(&s, cx, &id).await;
        let message = ComposedMessage { text: "Nouvelle consigne.".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message, cx)));
        settle(&s, cx);
        assert_eq!(mock.calls_to("harness_send").len(), 3);
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert!(edit.redo.is_none());
            assert!(edit.expired.as_deref().is_some_and(|r| r.contains("new message")), "{:?}", edit.expired);
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Tour trois."));
        });
        redo(&s, cx, &id).await;
        assert!(mock.calls_to("harness_redo_turn").is_empty());
        assert_eq!(read(&s, cx, |s| s.turn_edit(&id).unwrap().recovered.clone().map(|r| r.text)), Some("Tour trois.".into()));
        assert_eq!(draft(cx, &id), DRAFT);
    }

    // AC-05.2 (envoi hors de la file) : un tour parti d'ailleurs change le sommet ; la suite expire.
    #[gpui_kit::test]
    async fn un_sommet_change_par_un_autre_envoi_expire_le_retablissement(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        undo(&s, cx, &id).await;
        let sent = act(&s, cx, |s, cx| s.send(&id, "Autre fenêtre.".into(), None, None, cx));
        settle(&s, cx);
        assert!(sent.await);
        settle(&s, cx);
        redo(&s, cx, &id).await;
        assert!(mock.calls_to("harness_redo_turn").is_empty());
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert!(edit.redo.is_none() && edit.expired.is_some());
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Tour trois."));
        });
    }

    // Un envoi pendant la relecture attend sa fin : un seul retrait, puis le message part.
    // Un second clic (autre fenêtre, même store) pendant l'édition est refusé sans appel.
    #[gpui_kit::test]
    async fn envoi_et_second_clic_pendant_la_relecture(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        mock.clear_calls();
        let first = start_undo(&s, cx, &id);
        assert!(read(&s, cx, |s| s.turn_edit_busy(&id)));
        let second = start_undo(&s, cx, &id);
        let message = ComposedMessage { text: "Pendant la relecture.".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message, cx)));
        cx.run_until_parked();
        done(&s, cx, first).await;
        second.await;
        let calls: Vec<String> = mock.calls().into_iter().map(|(m, _)| m)
            .filter(|m| matches!(m.as_str(), "harness_undo_turn" | "harness_send")).collect();
        assert_eq!(calls, ["harness_undo_turn", "harness_send"]);
        assert_eq!(mock.turn_edits().len(), 1);
        let texts: Vec<String> = print(&s, cx, &id).order.into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts, ["Tour un.", "Tour deux.", "Pendant la relecture."]);
        assert!(!read(&s, cx, |s| s.turn_edit_busy(&id)));
    }

    // Un événement concurrent : un autre client ajoute un tour entre la lecture du sommet et
    // l'édition ; l'hôte retire ce tour-là. Écart vu, éditions suspendues, texte proposé.
    #[gpui_kit::test]
    async fn evenement_concurrent_suspend_les_editions(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        let task = id.clone();
        mock.set_override("harness_undo_turn", Some(Arc::new(move |params, m| {
            let _ = mock::MockHarness::block_on(m.real_call("harness_send", json!({"taskId": task, "consigne": "Autre client."})));
            m.settle();
            m.real_call("harness_undo_turn", params)
        })));
        undo(&s, cx, &id).await;
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            let doubt = edit.doubt.as_ref().expect("écart");
            assert!(doubt.reason.contains("turn 4"), "{}", doubt.reason);
            assert!(edit.redo.is_none());
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Autre client."));
        });
        mock.set_override("harness_undo_turn", None);
        undo(&s, cx, &id).await;
        assert_eq!(mock.turn_edits().len(), 1);
        assert_eq!(draft(cx, &id), DRAFT);
        assert!(act(&s, cx, |s, cx| s.acknowledge_turn_edit(&id, cx)));
        assert!(matches!(offer(&s, cx, &id), UndoOffer::Ready { turn: 3, .. }));
    }

    // Erreur avant effet : rien n'a changé, le refus est lisible, rien n'est suspendu.
    #[gpui_kit::test]
    async fn erreur_avant_effet_refus_lisible(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit { exclusive: true, reply: mock::TurnEditReply::FailBefore })).await;
        let before = print(&s, cx, &id);
        undo(&s, cx, &id).await;
        assert_eq!(mock.calls_to("harness_undo_turn").len(), 1);
        assert!(mock.turn_edits().is_empty());
        assert_eq!(print(&s, cx, &id), before);
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert!(edit.doubt.is_none() && edit.redo.is_none() && edit.recovered.is_none());
            assert!(edit.refusal.as_deref().is_some_and(|r| r.contains("Nothing changed")), "{:?}", edit.refusal);
        });
        // La lecture préalable des fichiers échoue : l'annulation ne part pas.
        mock.set_turn_edit(Some(mock::MockTurnEdit::default()));
        mock.set_override("harness_changes", Some(Arc::new(|_, _| Box::pin(async { Err("lecture refusée".into()) }))));
        undo(&s, cx, &id).await;
        assert_eq!(mock.calls_to("harness_undo_turn").len(), 1);
        assert!(read(&s, cx, |s| s.turn_edit(&id).unwrap().refusal.clone()).is_some_and(|r| r.contains("Nothing was undone")));
        assert_eq!(draft(cx, &id), DRAFT);
    }

    // Erreur après effet : la relecture montre le retrait ; le texte est gardé, aucun second
    // retrait, aucun rétablissement à l'aveugle. Un effet sur les fichiers est un écart.
    #[gpui_kit::test]
    async fn erreur_apres_effet_ou_fichiers_touches_suspendent(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit { exclusive: true, reply: mock::TurnEditReply::LostAfter })).await;
        undo(&s, cx, &id).await;
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert_eq!(edit.doubt.as_ref().map(|d| d.applied), Some(Some(true)));
            assert!(edit.redo.is_none());
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Tour trois."));
        });
        assert_eq!(print(&s, cx, &id).order, order(&TURNS[..2]));
        undo(&s, cx, &id).await;
        redo(&s, cx, &id).await;
        assert_eq!(mock.turn_edits().len(), 1);
        assert_eq!(mock.calls_to("harness_undo_turn").len(), 1);
        assert!(mock.calls_to("harness_redo_turn").is_empty());

        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit { exclusive: true, reply: mock::TurnEditReply::TouchesFiles })).await;
        undo(&s, cx, &id).await;
        read(&s, cx, |s| {
            let doubt = s.turn_edit(&id).unwrap().doubt.clone().expect("écart");
            assert!(doubt.reason.contains("files"), "{}", doubt.reason);
        });
        assert_eq!(mock.turn_edits().len(), 1);
        assert_eq!(draft(cx, &id), DRAFT);
    }

    // AC-05.3 et recette : la connexion se ferme après l'annulation (accusé perdu). À la
    // reconnexion, le fil est relu avant toute autre action ; aucun second retrait ; une nouvelle
    // consigne part ; le rétablissement n'est pas proposé à l'aveugle.
    #[gpui_kit::test]
    async fn coupure_apres_annulation_relit_le_fil_avant_toute_action(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        let before = print(&s, cx, &id);
        mock.set_override("harness_undo_turn", Some(Arc::new(|params, m| {
            let applied = mock::MockHarness::block_on(m.real_call("harness_undo_turn", params));
            assert!(applied.is_ok());
            m.lose_harness();
            Box::pin(async { Err("connexion fermée".into()) })
        })));
        let task = start_undo(&s, cx, &id);
        settle(&s, cx);
        task.await;
        assert!(matches!(read(&s, cx, |s| s.link.clone()), HarnessLink::Lost { .. }));
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert!(edit.doubt.is_some() && edit.redo.is_none());
            assert!(s.turn_edit_busy(&id));
        });
        mock.set_override("harness_undo_turn", None);
        mock.clear_calls();
        connected(&s, cx).await;
        settle(&s, cx);
        // Le fil est reconstruit : le tour 3 n'y est plus, une seule fois retiré.
        assert_eq!(print(&s, cx, &id).order, order(&TURNS[..2]));
        // L'emplacement du diff est vidé par la coupure : l'empreinte relue fait foi.
        assert_eq!(before.files.as_deref(), Some(host_files(&mock, &id).as_str()));
        read(&s, cx, |s| {
            let edit = s.turn_edit(&id).unwrap();
            assert_eq!(edit.reports.last().map(|r| &r.after.files), Some(&before.files));
            assert_eq!(edit.doubt.as_ref().map(|d| d.applied), Some(Some(true)));
            assert_eq!(edit.recovered.as_ref().map(|r| r.text.as_str()), Some("Tour trois."));
            assert!(!s.turn_edit_busy(&id));
        });
        // Aucun deuxième retrait : le tour 2 reste.
        undo(&s, cx, &id).await;
        assert!(mock.calls_to("harness_undo_turn").is_empty());
        assert_eq!(mock.turn_edits().len(), 1);
        let message = ComposedMessage { text: "Nouvelle consigne.".into(), files: vec![], mode: None, choice: TurnChoice::default() };
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message, cx)));
        settle(&s, cx);
        assert_eq!(mock.calls_to("harness_send").len(), 1);
        let texts: Vec<String> = print(&s, cx, &id).order.into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts, ["Tour un.", "Tour deux.", "Nouvelle consigne."]);
        assert!(act(&s, cx, |s, cx| s.acknowledge_turn_edit(&id, cx)));
        read(&s, cx, |s| assert!(s.turn_edit(&id).unwrap().redo.is_none()));
        assert_eq!(draft(cx, &id), DRAFT);
    }

    // Sans exclusivité démontrée (hôte réel, double partagé) : refus lisible, aucun appel ;
    // la récupération indépendante rend le texte sans toucher ni au fil ni au brouillon.
    #[gpui_kit::test]
    async fn sans_exclusivite_refus_lisible_et_recuperation_independante(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit { exclusive: false, ..Default::default() })).await;
        let before = print(&s, cx, &id);
        let blocked = offer(&s, cx, &id);
        let UndoOffer::Blocked { reason, recover: true } = blocked else { panic!("{blocked:?}") };
        assert!(reason.contains("another window or client"), "{reason}");
        undo(&s, cx, &id).await;
        assert!(mock.calls_to("harness_undo_turn").is_empty());
        assert!(act(&s, cx, |s, cx| s.recover_last_prompt(&id, cx)));
        assert_eq!(read(&s, cx, |s| s.turn_edit(&id).unwrap().recovered.clone().map(|r| r.text)), Some("Tour trois.".into()));
        assert_eq!(print(&s, cx, &id), before);
        assert_eq!(draft(cx, &id), DRAFT);
        assert!(act(&s, cx, |s, cx| s.add_recovered_to_draft(&id, cx)));
        assert_eq!(draft(cx, &id), format!("Tour trois.\n\n{DRAFT}"));
        assert!(mock.turn_edits().is_empty());
        // Sans protocole annoncé : rien n'est proposé.
        mock.set_turn_edit(None);
        mock.lose_harness();
        settle(&s, cx);
        assert_eq!(offer(&s, cx, &id), UndoOffer::Hidden);
        connected(&s, cx).await;
        assert!(read(&s, cx, |s| s.session_protocols.turn_edit_protocol.is_none()));
        assert_eq!(offer(&s, cx, &id), UndoOffer::Hidden);
    }

    // US06 sur hôte incapable (aucun double de qualification) : refus sûr, sans appel ni
    // changement du fil ; le texte de ce message devient récupérable à côté du brouillon.
    #[gpui_kit::test]
    async fn modifier_depuis_un_message_refuse_sur_hote_incapable_et_recupere(cx: &mut TestAppContext) {
        let (s, mock, id) = three_turns(cx, Some(mock::MockTurnEdit::default())).await;
        let before = print(&s, cx, &id);
        let refused = act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx));
        assert!(refused.is_err_and(|r| r.contains("doesn’t guarantee") && r.contains("Nothing was changed")));
        assert_eq!(read(&s, cx, |s| s.turn_edit(&id).unwrap().recovered.clone().map(|r| (r.turn, r.text))), Some((Some(2), "Tour deux.".into())));
        assert!(read(&s, cx, |s| s.variant(&id).is_none_or(|v| v.preview.is_none() && v.record.is_none())));
        assert_eq!(print(&s, cx, &id), before);
        assert!(mock.turn_edits().is_empty() && mock.calls_to("harness_fork_task").is_empty());
        assert_eq!(draft(cx, &id), DRAFT);
    }

    #[gpui_kit::test]
    async fn le_premier_tour_peut_revenir_apres_un_fil_vide(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        for _ in 0..3 {undo(&s,cx,&id).await;}
        assert!(print(&s,cx,&id).order.is_empty());
        redo(&s,cx,&id).await;
        assert_eq!(print(&s,cx,&id).order,order(&TURNS[..1]));
        assert_eq!(m.calls_to("harness_redo_turn").len(),1);
    }

    #[gpui_kit::test]
    async fn un_lecteur_ne_retire_jamais_un_tour(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        act(&s,cx,|s,_|s.service_link=Some(inser_core::harness::service::Connection{
            generation:1,cursor:9,writer:false,interrupted:false,uncertain:0,
        }));
        undo(&s,cx,&id).await;
        assert!(m.calls_to("harness_undo_turn").is_empty());
        assert_eq!(print(&s,cx,&id).order,order(&TURNS));
    }

    #[gpui_kit::test]
    async fn le_recu_du_bon_numero_avec_un_autre_texte_est_ecarte(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        m.set_override("harness_undo_turn", Some(Arc::new(|params,m|{
            let next=m.real_call("harness_undo_turn",params);
            Box::pin(async move {let mut r=next.await?; r["prompt"]=json!("Autre contenu"); Ok(r)})
        })));
        undo(&s,cx,&id).await;
        read(&s,cx,|s| {
            let e=s.turn_edit(&id).unwrap();
            assert!(e.doubt.is_some() && e.redo.is_none());
            assert_eq!(e.recovered.as_ref().map(|t|t.text.as_str()),Some(TURNS[2]));
        });
    }

    #[gpui_kit::test]
    async fn un_envoi_direct_ne_passe_pas_pendant_la_relecture(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        m.clear_calls();
        let pending=start_undo(&s,cx,&id);
        let sent=act(&s,cx,|s,cx|s.send(&id,"Autre fenêtre".into(),None,None,cx));
        done(&s,cx,pending).await;
        assert!(!sent.await);
        assert!(m.calls_to("harness_send").is_empty());
    }

    #[gpui_kit::test]
    async fn le_doublon_de_recuperation_ne_duplique_pas_le_brouillon(cx:&mut TestAppContext) {
        let (s,_,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        undo(&s,cx,&id).await;
        assert!(act(&s,cx,|s,cx|s.add_recovered_to_draft(&id,cx)));
        assert!(!act(&s,cx,|s,cx|s.add_recovered_to_draft(&id,cx)));
        assert_eq!(draft(cx,&id),format!("{}\n\n{DRAFT}",TURNS[2]));
    }

    #[gpui_kit::test]
    async fn coupure_sur_un_retablissement_en_attente_puis_relecture_refusee(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        undo(&s,cx,&id).await;
        assert!(read(&s,cx,|s|s.redo_offer(&id).is_some()));
        m.lose_harness();
        settle(&s,cx);
        m.set_override("harness_transcript", Some(Arc::new(|_,_|Box::pin(async{Err("fil illisible".to_owned())}))));
        connected(&s,cx).await;
        settle(&s,cx);
        read(&s,cx,|s| {
            assert!(s.turn_edit_busy(&id));
            assert!(s.redo_offer(&id).is_none());
            assert!(s.turn_edit(&id).unwrap().doubt.is_some());
        });
        redo(&s,cx,&id).await;
        assert!(m.calls_to("harness_redo_turn").is_empty());
        m.set_override("harness_transcript",None);
        assert!(!act(&s,cx,|s,cx|s.acknowledge_turn_edit(&id,cx)));
        settle(&s,cx);
        assert!(!read(&s,cx,|s|s.turn_edit_busy(&id)));
        assert!(act(&s,cx,|s,cx|s.acknowledge_turn_edit(&id,cx)));
        assert_eq!(print(&s,cx,&id).order,order(&TURNS[..2]));
        assert_eq!(draft(cx,&id),DRAFT);
        assert_eq!(m.turn_edits().len(),1);
    }

    #[gpui_kit::test]
    async fn reprise_sur_un_autre_profil_ne_transporte_pas_le_texte(cx:&mut TestAppContext) {
        let (s,m,id)=three_turns(cx,Some(mock::MockTurnEdit::default())).await;
        undo(&s,cx,&id).await;
        let old=read(&s,cx,|s|s.draft_profile());
        act(&s,cx,|s,_|{
            s.bash=true;
            s.select_history_profile();
            assert_ne!(s.draft_profile(),old);
            assert!(s.turn_edit(&id).is_none());
            s.bash=false;
            s.select_history_profile();
            assert!(s.turn_edit(&id).is_none());
        });
        assert!(!act(&s,cx,|s,cx|s.add_recovered_to_draft(&id,cx)));
        assert_eq!(draft(cx,&id),DRAFT);
        assert!(m.calls_to("harness_redo_turn").is_empty());
    }

    /// L'offre d'annulation, qui consulte le client en service (exclusivité).
    fn offer(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> UndoOffer {
        s.read_with(cx, |s, cx| s.undo_offer(id, cx))
    }
}

/// US06 · Modifier depuis un message choisi (T025, T027, T028). Quatre tours terminés, un brouillon
/// existant ; le double strict de qualification tient deux états de `src/filtre.rs` et un fichier
/// non suivi. Le préfixe de fil et le contenu de chaque copie sont relus et comparés.
mod variante {
    use super::*;
    use crate::compose::drafts::{Draft, DraftsStore};
    use crate::review::variant::double::{Fault, VariantDouble, install_for_tests, us06_current, us06_point};
    use crate::review::variant::{Anchor, Delta, FilesChoice, Phase, records_key, tree_digest};

    const DRAFT: &str = "Brouillon existant de la source.";
    const TURNS: [&str; 4] = ["Tour un.", "Tour deux.", "Tour trois.", "Tour quatre."];

    /// Le fil « 4 tours + brouillon » sur le harness simulé, avec ou sans double de qualification.
    async fn four_turns(cx: &mut TestAppContext, qualified: bool) -> (gpui_kit::Entity<AgentsStore>, mock::MockHarness, String, VariantDouble) {
        let s = fresh(cx);
        let mock = mock(cx);
        let double = VariantDouble::new();
        if qualified {
            assert!(cx.update(|cx| install_for_tests(cx, double.clone())));
        }
        connected(&s, cx).await;
        let pending = act(&s, cx, |s, cx| s.start_task(NewTask {
            repo: Some("C:/Projets/inser".into()),
            engine: "claude".into(),
            placement: Some(Placement::Worktree),
            mode: Some(PermissionMode::Auto),
            consigne: TURNS[0].into(),
            ..Default::default()
        }, cx));
        settle(&s, cx);
        let id = pending.await.expect("démarrée");
        settle(&s, cx);
        for text in &TURNS[1..] {
            let sent = act(&s, cx, |s, cx| s.send(&id, text.to_string(), None, None, cx));
            settle(&s, cx);
            assert!(sent.await);
            settle(&s, cx);
        }
        let reads = act(&s, cx, |s, cx| (s.load_transcript(&id, true, cx), s.load_changes(&id, cx)));
        settle(&s, cx);
        reads.0.await;
        reads.1.await;
        settle(&s, cx);
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&id, Draft::text(DRAFT), cx)));
        assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Idle);
        mock.clear_calls();
        (s, mock, id, double)
    }

    fn draft(cx: &mut TestAppContext, key: &str) -> String {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).text)
    }

    fn order(texts: &[&str]) -> Vec<(i64, String)> {
        texts.iter().enumerate().map(|(i, t)| (i as i64 + 1, t.to_string())).collect()
    }

    fn token(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> u64 {
        read(s, cx, |s| s.variant(id).and_then(|v| v.preview.as_ref()).expect("aperçu").token)
    }

    async fn confirm(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
        let t = token(s, cx, id);
        let task = act(s, cx, |s, cx| s.confirm_variant(id, t, cx));
        settle(s, cx);
        task.await;
        settle(s, cx);
    }

    fn record(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> crate::review::variant::VariantRecord {
        read(s, cx, |s| s.variant(id).and_then(|v| v.record.clone()).expect("reçu"))
    }

    /// Aucun effet sur le harness : ni bifurcation réelle, ni envoi, ni édition du fil.
    fn no_host_effect(mock: &mock::MockHarness) {
        for method in ["harness_fork_task", "harness_send", "harness_start", "harness_undo_turn", "harness_redo_turn", "harness_restore_checkpoint"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
    }

    /// La source n'a pas bougé : fil, brouillon, fichiers courants et non suivis du double.
    fn source_intact(s: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, double: &VariantDouble) {
        assert_eq!(read(s, cx, |s| s.thread_print(id).order), order(&TURNS));
        assert_eq!(draft(cx, id), DRAFT);
        let src = double.source(id).expect("source");
        assert_eq!(tree_digest(&src.current), tree_digest(&us06_current(TURNS.len() as i64)));
        assert_eq!(src.current.get("notes-locales.txt").map(|f| f.tracked), Some(false));
    }

    // AC-06.1 et SC-006 (Conserver mes fichiers) : le deuxième message sur quatre ; le brouillon de
    // la variante reprend son texte, le préfixe est le tour 1, les fichiers sont les fichiers courants
    // (non suivi choisi compris) ; la source, son brouillon et ses fichiers restent intacts.
    #[gpui_kit::test]
    async fn variante_conserver_mes_fichiers_depuis_le_deuxieme_message(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        read(&s, cx, |s| {
            let p = s.variant(&id).unwrap().preview.clone().unwrap();
            assert_eq!(p.anchor, Anchor::Turn(1));
            assert_eq!(p.prefix, order(&TURNS[..1]));
            assert_eq!(p.affected.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [2, 3, 4]);
            assert_eq!(p.text, TURNS[1]);
            assert_eq!(p.choice, FilesChoice::Keep);
            assert_eq!(p.untracked_paths(), ["notes-locales.txt"]);
            assert!(p.diffs().iter().all(|d| d.delta == Delta::UntrackedCopied));
            assert!(p.point_available());
        });
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Ready, "{:?}", rec.reason);
        let copy = double.copy_of(&rec.variant_id).expect("copie");
        assert_eq!(copy.prefix, order(&TURNS[..1]));
        assert_eq!(copy.tree, us06_current(4));
        assert_eq!(copy.tree["src/filtre.rs"].content, us06_current(4)["src/filtre.rs"].content);
        assert_eq!(draft(cx, &rec.variant_id), TURNS[1]);
        assert_eq!(read(&s, cx, |s| s.variant_draft(&id)), Some((rec.variant_id.clone(), TURNS[1].to_string())));
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
        assert_eq!(double.calls().iter().filter(|c| c.starts_with("create:")).count(), 1);
        // Le reçu est gardé pour ce profil, sans contenu de fichier.
        let key = records_key(&read(&s, cx, |s| s.draft_profile()));
        let saved = cx.update(|cx| crate::persist::storage(cx).get(&key)).expect("reçu gardé");
        assert!(saved.contains(&rec.variant_id) && !saved.contains("état B"));
    }

    // AC-06.2 et SC-006 (Repartir des fichiers de ce point) : les écarts sont visibles, la
    // confirmation exige l'aperçu affiché, la copie tient l'état du point et la source garde ses
    // modifications locales et son fichier non suivi.
    #[gpui_kit::test]
    async fn variante_repartir_des_fichiers_du_point(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        let stale = token(&s, cx, &id);
        assert!(act(&s, cx, |s, cx| s.choose_variant_files(&id, FilesChoice::FromPoint, cx)));
        read(&s, cx, |s| {
            let p = s.variant(&id).unwrap().preview.clone().unwrap();
            let diffs = p.diffs();
            assert!(diffs.iter().any(|d| d.path == "src/filtre.rs" && d.delta == Delta::Modified), "{diffs:?}");
            assert!(diffs.iter().any(|d| d.path == "notes-locales.txt" && d.delta == Delta::UntrackedLeft), "{diffs:?}");
        });
        // Un aperçu périmé (autre fenêtre, choix changé) ne confirme rien.
        let task = act(&s, cx, |s, cx| s.confirm_variant(&id, stale, cx));
        settle(&s, cx);
        task.await;
        assert!(double.calls().is_empty() || !double.calls().iter().any(|c| c.starts_with("create:")));
        assert!(read(&s, cx, |s| s.variant(&id).unwrap().refusal.clone()).is_some_and(|r| r.contains("changed")));
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!((rec.phase, rec.choice), (Phase::Ready, FilesChoice::FromPoint), "{:?}", rec.reason);
        let copy = double.copy_of(&rec.variant_id).unwrap();
        assert_eq!(copy.prefix, order(&TURNS[..1]));
        assert_eq!(copy.tree, us06_point(1));
        assert!(!copy.tree.contains_key("notes-locales.txt"));
        assert_ne!(copy.tree["src/filtre.rs"].content, us06_current(4)["src/filtre.rs"].content);
        assert_eq!(draft(cx, &rec.variant_id), TURNS[1]);
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
    }

    // Le premier message part de la base : préfixe vide, fichiers du départ.
    #[gpui_kit::test]
    async fn variante_du_premier_message_part_de_la_base(cx: &mut TestAppContext) {
        let (s, _mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 1, cx)).is_ok());
        assert_eq!(read(&s, cx, |s| s.variant(&id).unwrap().preview.as_ref().unwrap().anchor), Anchor::Base);
        assert!(act(&s, cx, |s, cx| s.choose_variant_files(&id, FilesChoice::FromPoint, cx)));
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Ready, "{:?}", rec.reason);
        let copy = double.copy_of(&rec.variant_id).unwrap();
        assert!(copy.prefix.is_empty());
        assert_eq!(copy.tree, us06_point(0));
        assert_eq!(draft(cx, &rec.variant_id), TURNS[0]);
        source_intact(&s, cx, &id, &double);
    }

    // AC-06.3 (point absent) : le choix du point est refusé sans copie, « Conserver mes fichiers »
    // reste possible, et « Garder le brouillon seul » rend le texte sans rien envoyer.
    #[gpui_kit::test]
    async fn variante_point_absent_repli_explicite_et_brouillon_seul(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        double.remove_point(&id, 1);
        // L'aperçu relit le double : le point manque.
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        read(&s, cx, |s| assert!(!s.variant(&id).unwrap().preview.as_ref().unwrap().point_available()));
        assert!(!act(&s, cx, |s, cx| s.choose_variant_files(&id, FilesChoice::FromPoint, cx)));
        assert!(read(&s, cx, |s| s.variant(&id).unwrap().refusal.clone()).is_some_and(|r| r.contains("point")));
        assert!(!double.calls().iter().any(|c| c.starts_with("create:")));
        assert!(act(&s, cx, |s, cx| s.keep_variant_draft_only(&id, cx)));
        assert_eq!(read(&s, cx, |s| s.turn_edit(&id).unwrap().recovered.clone().map(|r| (r.turn, r.text))), Some((Some(2), TURNS[1].into())));
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
        assert!(double.copies().is_empty());
    }

    // AC-06.3 (copie incomplète) : la variante reste non démarrée et identifiable ; aucune suite
    // ne part ; « Reprendre la copie » complète la même variante (jamais une seconde).
    #[gpui_kit::test]
    async fn variante_copie_incomplete_puis_reprise_de_la_meme(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        double.push_fault(Fault::Partial);
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Incomplete);
        assert!(rec.reason.as_deref().is_some_and(|r| r.contains("notes-locales.txt")), "{:?}", rec.reason);
        assert_eq!(draft(cx, &rec.variant_id), "");
        assert!(read(&s, cx, |s| s.variant_draft(&id)).is_none());
        // Une nouvelle variante attend que celle-ci soit reprise ou réduite au brouillon.
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 3, cx)).is_err_and(|e| e.contains("incomplete")));
        let task = act(&s, cx, |s, cx| s.resume_variant(&id, cx));
        settle(&s, cx);
        task.await;
        settle(&s, cx);
        let resumed = record(&s, cx, &id);
        assert_eq!((resumed.phase, &resumed.variant_id), (Phase::Ready, &rec.variant_id), "{:?}", resumed.reason);
        assert_eq!(double.copy_of(&rec.variant_id).unwrap().tree, us06_current(4));
        assert_eq!(double.copies().len(), 1);
        assert_eq!(double.calls().iter().filter(|c| c.starts_with("create:")).count(), 1);
        assert_eq!(draft(cx, &rec.variant_id), TURNS[1]);
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
    }

    // T025/T028 (interruption entre copie et vérification, redémarrage) : la réponse se perd après
    // la copie ; rien n'est relancé seul. Après redémarrage, la variante est identifiée, relue et
    // vérifiée sans seconde création.
    #[gpui_kit::test]
    async fn variante_reponse_perdue_puis_redemarrage_sans_double_creation(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        double.push_fault(Fault::LoseAnswer);
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Incomplete);
        assert!(double.copy_of(&rec.variant_id).is_some());
        assert_eq!(double.calls().iter().filter(|c| c.starts_with("create:")).count(), 1);
        // Redémarrage : un store neuf, le même stockage et le même double.
        let s2 = cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.setup_poll_ms = 1;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        connected(&s2, cx).await;
        settle(&s2, cx);
        // Relue dès la connexion (sans geste) : relire encore n'ajoute rien.
        assert_eq!(act(&s2, cx, |s, cx| s.restore_variants(cx)), 0);
        let restored = record(&s2, cx, &id);
        assert_eq!((restored.phase, &restored.variant_id), (Phase::Incomplete, &rec.variant_id));
        let task = act(&s2, cx, |s, cx| s.resume_variant(&id, cx));
        settle(&s2, cx);
        task.await;
        settle(&s2, cx);
        assert_eq!(record(&s2, cx, &id).phase, Phase::Ready);
        assert_eq!(double.calls().iter().filter(|c| c.starts_with("create:")).count(), 1);
        assert!(!double.calls().iter().any(|c| c.starts_with("repair:")));
        assert_eq!(draft(cx, &rec.variant_id), TURNS[1]);
        // Restaurer deux fois n'ajoute rien.
        assert_eq!(act(&s2, cx, |s, cx| s.restore_variants(cx)), 0);
        no_host_effect(&mock);
    }

    // AC-06.3 (ouverture après redémarrage) : sans aucun geste, la connexion relit le reçu ; la
    // variante incomplète est affichée non démarrée, avec ses deux issues, sans appel ni envoi, et
    // la source reste accessible et intacte. Un autre profil ne la voit pas.
    #[gpui_kit::test]
    async fn variante_incomplete_identifiee_des_la_reconnexion(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        double.push_fault(Fault::Partial);
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Incomplete);
        let calls = double.calls().len();
        let s2 = cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.setup_poll_ms = 1;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        mock.clear_calls();
        connected(&s2, cx).await;
        settle(&s2, cx);
        let restored = read(&s2, cx, |s| s.variant(&id).and_then(|v| v.record.clone())).expect("relue à la connexion");
        assert_eq!((restored.phase, &restored.variant_id, restored.text.as_str()), (Phase::Incomplete, &rec.variant_id, TURNS[1]));
        assert!(read(&s2, cx, |s| !s.variant_busy(&id) && s.variant_draft(&id).is_none()));
        // Rien n'a été relancé seul : ni copie, ni relecture, ni appel au harness.
        assert_eq!(double.calls().len(), calls);
        no_host_effect(&mock);
        assert_eq!(draft(cx, &id), DRAFT);
        assert_eq!(draft(cx, &rec.variant_id), "");
        act(&s2, cx, |s, _| {
            s.bash = true;
            s.select_history_profile();
            assert!(s.variant(&id).is_none());
        });
    }

    // T028 (stockage insuffisant) : le reçu ne peut pas être écrit, rien n'est copié ; un hôte
    // plein laisse une copie partielle identifiée, la source reste intacte.
    #[gpui_kit::test]
    async fn variante_stockage_insuffisant_sans_effet_sur_la_source(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        let storage = cx.update(|cx| crate::persist::storage(cx));
        storage.set_failing(Some("No space left on device"));
        confirm(&s, cx, &id).await;
        assert!(double.calls().iter().all(|c| !c.starts_with("create:")));
        read(&s, cx, |s| {
            let v = s.variant(&id).unwrap();
            assert!(v.record.is_none() && v.preview.is_some());
            assert!(v.refusal.as_deref().is_some_and(|r| r.contains("No space left on device")), "{:?}", v.refusal);
        });
        storage.set_failing(None);
        double.push_fault(Fault::NoSpace);
        confirm(&s, cx, &id).await;
        let rec = record(&s, cx, &id);
        assert_eq!(rec.phase, Phase::Incomplete);
        assert_eq!(draft(cx, &rec.variant_id), "");
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
    }

    // Retard et double clic : une seule copie ; ni annulation ni seconde confirmation pendant la
    // copie ; aucune suite automatique.
    #[gpui_kit::test]
    async fn variante_retard_et_double_clic_une_seule_creation(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        double.push_fault(Fault::Delay(10_000));
        let t = token(&s, cx, &id);
        let first = act(&s, cx, |s, cx| s.confirm_variant(&id, t, cx));
        cx.run_until_parked();
        let second = act(&s, cx, |s, cx| s.confirm_variant(&id, t, cx));
        assert!(!act(&s, cx, |s, cx| s.cancel_variant(&id, cx)));
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 3, cx)).is_err());
        assert!(read(&s, cx, |s| s.variant(&id).unwrap().busy));
        cx.executor().advance_clock(std::time::Duration::from_secs(11));
        settle(&s, cx);
        first.await;
        second.await;
        assert_eq!(record(&s, cx, &id).phase, Phase::Ready);
        assert_eq!(double.copies().len(), 1);
        source_intact(&s, cx, &id, &double);
        no_host_effect(&mock);
    }

    // T029 (raccord du shell) : les sources dont la variante est en copie se lisent pendant la copie
    // seulement, pour le profil en service ; prête, la source n'y est plus et son brouillon se lit.
    #[gpui_kit::test]
    async fn variante_sources_en_copie_lisibles_pour_le_profil(cx: &mut TestAppContext) {
        let (s, mock, id, double) = four_turns(cx, true).await;
        assert!(read(&s, cx, |s| s.busy_variant_sources()).is_empty());
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        assert!(read(&s, cx, |s| s.busy_variant_sources()).is_empty(), "un aperçu n'est pas une copie");
        double.push_fault(Fault::Delay(10_000));
        let t = token(&s, cx, &id);
        let task = act(&s, cx, |s, cx| s.confirm_variant(&id, t, cx));
        cx.run_until_parked();
        assert_eq!(read(&s, cx, |s| s.busy_variant_sources()), vec![id.clone()]);
        cx.executor().advance_clock(std::time::Duration::from_secs(11));
        settle(&s, cx);
        task.await;
        assert!(read(&s, cx, |s| s.busy_variant_sources()).is_empty());
        assert!(read(&s, cx, |s| s.variant_draft(&id)).is_some());
        // Un autre profil ne voit aucune source, même en copie.
        assert!(act(&s, cx, |s, cx| s.dismiss_variant(&id, cx)));
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 3, cx)).is_ok());
        double.push_fault(Fault::Delay(10_000));
        let t = token(&s, cx, &id);
        let task = act(&s, cx, |s, cx| s.confirm_variant(&id, t, cx));
        cx.run_until_parked();
        act(&s, cx, |s, _| {
            assert_eq!(s.busy_variant_sources(), vec![id.clone()]);
            s.bash = true;
            assert!(s.busy_variant_sources().is_empty());
            s.bash = false;
        });
        cx.executor().advance_clock(std::time::Duration::from_secs(11));
        settle(&s, cx);
        task.await;
        no_host_effect(&mock);
    }

    // Isolation : un autre profil ne voit ni l'aperçu ni le reçu, et ne confirme rien.
    #[gpui_kit::test]
    async fn variante_isolee_par_profil(cx: &mut TestAppContext) {
        let (s, _mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        let t = token(&s, cx, &id);
        act(&s, cx, |s, _| {
            s.bash = true;
            s.select_history_profile();
            assert!(s.variant(&id).is_none());
        });
        let task = act(&s, cx, |s, cx| s.confirm_variant(&id, t, cx));
        settle(&s, cx);
        task.await;
        assert!(double.copies().is_empty());
    }

    // Une annulation de tour (US05) pendant l'aperçu invalide la confirmation : le fil a changé.
    #[gpui_kit::test]
    async fn variante_refusee_si_le_fil_change_apres_l_apercu(cx: &mut TestAppContext) {
        let (s, _mock, id, double) = four_turns(cx, true).await;
        assert!(act(&s, cx, |s, cx| s.edit_from_message(&id, 2, cx)).is_ok());
        act(&s, cx, |s, _| {
            let log = s.logs.get_mut(&id).unwrap();
            let last = log.entries.iter().rposition(|e| e.role == Role::User && e.turn == Some(4)).unwrap();
            log.entries.truncate(last);
        });
        confirm(&s, cx, &id).await;
        assert!(double.copies().is_empty());
        assert!(read(&s, cx, |s| s.variant(&id).unwrap().refusal.clone()).is_some_and(|r| r.contains("changed")));
    }
}
