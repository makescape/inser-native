//! Revue INT-64 (I63-A02) : démarrage coupé par un changement de connexion, file d'un client
//! en lecture seule, création externe sans confirmation, objectif relu après un refus ou
//! remplacé avant sa relecture. Harness simulé, stockages en mémoire, aucun réseau.

use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::{AppContext, Entity, TestAppContext};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::common::*;
use crate::compose::storage::{LocalStore, StoreName, local_store};
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::store::*;

const REPO: &str = "C:/Projets/inser";

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn storage(cx: &mut TestAppContext) -> LocalStore {
    cx.update(local_store)
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    t.await;
    cx.run_until_parked();
}

fn new_task(consigne: &str) -> NewTask {
    NewTask {
        repo: Some(REPO.into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: consigne.into(),
        ..Default::default()
    }
}

/// `harness_start` reste sans réponse jusqu'à `release`, puis répond « pas de réponse ».
fn held_start(cx: &mut TestAppContext) -> oneshot::Sender<()> {
    let (release, wait) = oneshot::channel::<()>();
    let wait = Arc::new(Mutex::new(Some(wait)));
    let held: Override = Arc::new(move |_, _| {
        let wait = wait.lock().take();
        Box::pin(async move {
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            Err("termorcharness n'a pas répondu à harness_start".to_string())
        })
    });
    mock(cx).set_override("harness_start", Some(held));
    release
}

fn reader(writer: bool) -> Option<inser_core::harness::service::Connection> {
    Some(inser_core::harness::service::Connection { generation: 1, cursor: 0, writer, interrupted: false, uncertain: 0 })
}

// ---------- [P1] démarrage coupé par la connexion ----------

// La réponse du démarrage arrive sur une connexion périmée (perte du lien ou déconnexion) :
// elle reste sans effet, mais la réservation de la session et celle du volet de brouillon
// partent avec elle. Sinon Stop serait différé pour toujours et le volet indisponible.
#[gpui_kit::test]
async fn demarrage_coupe_par_la_connexion_libere_ses_reservations(cx: &mut TestAppContext) {
    for disconnect in [false, true] {
        let label = if disconnect { "déconnexion" } else { "perte du lien" };
        let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
        connect(&s, cx).await;
        let release = held_start(cx);
        let (id, started) = act(&s, cx, |s, cx| s.begin_task_from(new_task("Démarre."), Some(DraftSlot::Second), cx));
        cx.run_until_parked();
        assert!(read(&s, cx, |s| s.rt.starting.contains(&id)), "{label} : démarrage en cours");
        assert_eq!(read(&s, cx, |s| s.starting_draft_slots()), [DraftSlot::Second], "{label}");
        act(&s, cx, |s, cx| if disconnect { s.disconnect(cx) } else { s.lose("lien coupé".into(), None, cx) });
        release.send(()).expect("démarrage en attente");
        cx.run_until_parked();
        assert_eq!(started.await, None, "{label} : réponse périmée sans effet");
        assert!(!read(&s, cx, |s| s.rt.starting.contains(&id)), "{label} : la session ne diffère plus Stop");
        assert!(read(&s, cx, |s| s.starting_draft_slots().is_empty()), "{label} : le volet de brouillon est libre");
        assert!(act(&s, cx, |s, cx| s.open_draft(DraftSlot::Second, None, cx)), "{label} : le brouillon se rouvre");
    }
}

// ---------- [P1] file d'un client en lecture seule ----------

async fn idle_task(cx: &mut TestAppContext) -> (Entity<AgentsStore>, String) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.start_task(new_task("Premier tour."), cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    settle(&s, cx);
    (s, id)
}

fn message(text: &str) -> ComposedMessage {
    ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }
}

fn queue_during_turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, texts: &[&str]) -> Vec<String> {
    act(s, cx, |s, cx| {
        s.tasks.get_mut(id).unwrap().state = TaskState::Running;
        for t in texts {
            assert!(s.queue_message(id, message(t), cx));
        }
        s.queues[id].items.iter().map(|m| m.id.clone()).collect()
    })
}

fn sent_texts(cx: &mut TestAppContext) -> Vec<String> {
    mock(cx).calls_to("harness_send").iter().map(|p| p["consigne"].as_str().unwrap_or_default().to_string()).collect()
}

/// L'état écrit de chaque message de la file, par identifiant.
fn disk_states(cx: &mut TestAppContext) -> Vec<(String, String)> {
    let mut states: Vec<(String, String)> = storage(cx)
        .all(StoreName::Queue)
        .unwrap()
        .into_iter()
        .map(|(k, v)| (k, v["state"].as_str().unwrap_or_default().to_string()))
        .collect();
    states.sort();
    states
}

// Une seconde instance rattachée en lecteur sur le même profil : la reprise à la connexion ne
// relit ni ne réécrit la file du propriétaire (un message en vol y reste en vol).
#[gpui_kit::test]
async fn lecteur_ne_reprend_pas_la_file_du_proprietaire(cx: &mut TestAppContext) {
    let (owner, id) = idle_task(cx).await;
    let ids = queue_during_turn(&owner, cx, &id, &["En vol."]);
    // Le propriétaire a marqué le message en vol avant d'appeler le harness.
    let store = storage(cx);
    let (key, mut value) = store.all(StoreName::Queue).unwrap().into_iter().find(|(k, _)| *k == ids[0]).expect("écrit");
    value["state"] = json!("flying");
    store.put(StoreName::Queue, &key, &value).unwrap();
    mock(cx).clear_calls();
    // Seconde fenêtre sur le même stockage, lecteur du service.
    let second = cx.update(|cx| {
        cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.liveness_ms = None;
            s
        })
    });
    act(&second, cx, |s, cx| {
        s.service_link = reader(false);
        s.recover_queues(cx).detach();
    });
    settle(&second, cx);
    assert_eq!(disk_states(cx), [(ids[0].clone(), "flying".to_string())], "la file du propriétaire est intacte");
    assert!(sent_texts(cx).is_empty());
}

// Lecteur connecté : la fin d'un tour ne fait rien partir et n'écrit aucun « en vol » dans la
// file du propriétaire ; un nouveau message est refusé avec la raison de la lecture seule.
#[gpui_kit::test]
async fn lecteur_ne_fait_pas_avancer_la_file(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Attend."]);
    mock(cx).clear_calls();
    act(&s, cx, |s, cx| {
        s.service_link = reader(false);
        s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
        s.advance_queue(&id, cx).detach();
    });
    settle(&s, cx);
    assert!(sent_texts(cx).is_empty());
    assert_eq!(disk_states(cx), [(ids[0].clone(), "waiting".to_string())], "rien n'est marqué en vol");
    let written = storage(cx).all(StoreName::Queue).unwrap();
    assert_eq!(written[0].1.get("reason"), None, "aucun refus écrit dans la file du propriétaire");
    assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty(), "la file du propriétaire n'est pas suspendue");
    assert!(!act(&s, cx, |s, cx| s.queue_message(&id, message("Encore."), cx)));
    assert!(errors(cx).iter().any(|e| e.contains("Read only")), "{:?}", errors(cx));
    assert_eq!(disk_states(cx).len(), 1);
    act(&s, cx, |s, cx| {
        s.lose("coupure".into(), None, cx);
        assert!(!s.queue_message(&id, message("Hors ligne."), cx));
        s.remove_queued(&id, &ids[0], cx);
        s.drop_queue(&id, cx);
        assert!(s.queues.contains_key(&id));
    });
    assert_eq!(storage(cx).all(StoreName::Queue).unwrap(), written);
    assert!(sent_texts(cx).is_empty());
}

// Propriété perdue puis reprise : la file est relue sur le disque, jamais fusionnée avec une
// copie périmée. Un message que le propriétaire a envoyé entre-temps ne repart pas.
#[gpui_kit::test]
async fn propriete_reprise_relit_la_file(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    act(&s, cx, |s, _| s.adopt_service_link(reader(false)));
    act(&s, cx, |s, cx| {
        s.hold_queue(&id, cx);
        assert!(s.change_queue(&id, cx, |_| crate::compose::queue::empty_queue()).is_err());
    });
    // L'autre instance, propriétaire, envoie « Un. » et le retire de la file.
    storage(cx).delete(StoreName::Queue, &ids[0]).unwrap();
    mock(cx).clear_calls();
    act(&s, cx, |s, cx| {
        let mut pending = reader(true).unwrap();
        pending.uncertain = 1;
        s.adopt_service_link(Some(pending));
        s.recover_queues(cx).detach();
        assert!(!s.queue_message(&id, message("Doute."), cx));
        assert!(s.queues.is_empty());
    });
    settle(&s, cx);
    assert_eq!(disk_states(cx), [(ids[1].clone(), "waiting".to_string())]);
    assert!(sent_texts(cx).is_empty());
    act(&s, cx, |s, cx| {
        s.adopt_service_link(reader(true));
        s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
        s.recover_queues(cx).detach();
    });
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["Deux."], "seul le message encore écrit part");
}

// ---------- [P2] création externe sans confirmation ----------

mod external {
    use std::sync::atomic::{AtomicI64, Ordering};

    use inser_core::control_mcp::{ActionKind, Category, Channel, Clock, ControlMcp, GrantDuration, GrantRequest, RequestId, RequestState};

    use super::*;
    use crate::settings::mcp::control::snapshot_from_store;

    struct Manual(AtomicI64);

    impl Clock for Manual {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn tool(ch: &mut Channel, name: &str, args: Value) -> Value {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } }).to_string();
        serde_json::from_str(&ch.handle_line(&line).expect("réponse")).unwrap()
    }

    fn receipt(r: &Value) -> Value {
        assert_eq!(r["result"]["isError"], json!(false), "{r}");
        r["result"]["structuredContent"].clone()
    }

    // La connexion tombe pendant le démarrage d'une session demandée de l'extérieur : la vue
    // provisoire reste (en échec), mais rien ne confirme la création. Le reçu est
    // « indéterminé », jamais « fait » avec une session qui n'existe pas.
    #[gpui_kit::test]
    async fn creation_externe_coupee_reste_indeterminee(cx: &mut TestAppContext) {
        let (s, _) = idle_task(cx).await;
        let server = Arc::new(ControlMcp::with_clock(Arc::new(Manual(AtomicI64::new(1_800_000_000_000))), [9u8; 32]));
        server.publish(read(&s, cx, snapshot_from_store));
        server.set_enabled(true);
        let project = crate::catalog::folder_key(REPO);
        let x = server
            .grant(GrantRequest {
                name: "X".into(),
                projects: [project.clone()].into(),
                categories: [Category::Projects, Category::Sessions].into(),
                duration: GrantDuration::UntilClose,
            })
            .expect("autorisé");
        server.set_action_right(&x, &project, ActionKind::CreateSession, Some(3)).expect("droit");
        let mut ch = server.channel(&x);
        let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string();
        assert!(ch.handle_line(&init).is_some());
        let listed = receipt(&tool(&mut ch, "list_projects", json!({})));
        let project_id = listed["projects"][0]["id"].as_str().unwrap().to_string();
        let r = tool(&mut ch, "create_session", json!({ "requestKey": "k-1", "project": project_id, "prompt": "Crée." }));
        let rid = RequestId::from_raw(receipt(&r)["request"].as_str().expect("reçu"));
        server.decide(&rid, true).expect("approuvée");

        let release = held_start(cx);
        let admitted = act(&s, cx, |s, cx| s.admit_external(&server, cx));
        cx.run_until_parked();
        act(&s, cx, |s, cx| s.lose("lien coupé".into(), None, cx));
        release.send(()).expect("démarrage en attente");
        cx.run_until_parked();
        admitted.await;
        let request = server.requests().into_iter().find(|q| q.id == rid).expect("demande");
        assert_eq!(request.state, RequestState::Indeterminate, "{request:?}");
        assert_eq!(request.result_session, None);
    }
}

// ---------- [P2] objectif relu après un refus, ou remplacé avant sa relecture ----------

mod goals {
    use std::collections::BTreeMap;

    use super::*;
    use crate::harness::mock::goals::{GoalHost, install_goal_host};
    use crate::thread::goals::GoalDefinition;

    type Host = Arc<Mutex<GoalHost>>;

    const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

    async fn bounded(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness, Host, String) {
        let mut file = BTreeMap::new();
        file.insert("runtime.goal".to_string(), true);
        let s = fresh_with(cx, MockOptions { seed: Some(7), flags_file: Some(file), steering: Some(Default::default()), ..MockOptions::instant() });
        let t = act(&s, cx, |s, cx| s.connect(cx));
        settle(&s, cx);
        t.await;
        settle(&s, cx);
        let t = act(&s, cx, |s, cx| s.start_task(new_task("Corrige le filtre des sessions fermées."), cx));
        settle(&s, cx);
        let id = t.await.expect("démarrée");
        settle(&s, cx);
        let m = mock(cx);
        let host = Host::default();
        install_goal_host(&m, host.clone());
        act(&s, cx, |s, _| {
            s.harness_methods.get_or_insert_with(Default::default).extend(GOAL_METHODS.iter().map(|m| m.to_string()));
        });
        m.clear_calls();
        (s, m, host, id)
    }

    fn def(continuations: u32) -> GoalDefinition {
        GoalDefinition {
            objective: "Rends la CI verte".into(),
            checks: vec!["cargo test -p inser-agents".into()],
            limits: GoalLimits { continuations: Some(continuations), seconds: Some(1_800), tokens: None },
        }
    }

    /// La réponse de création reste en vol. L'écho est local, le message du journal arrivera par le flux.
    async fn starting_goal(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness, String, oneshot::Sender<()>, gpui_kit::Task<StartOutcome>) {
        let (s, m, _, _) = bounded(cx).await;
        let release = held_start(cx);
        let (id, started) = act(&s, cx, |s, cx| {
            s.session_protocols.start_admission_protocol = Some(1);
            s.session_protocols.start_goal_protocol = Some(1);
            let task = NewTask { goal: Some(def(2)), ..new_task("/goal Rends la CI verte") };
            s.begin_draft_start(task, DraftSlot::Second, None, cx)
        });
        cx.run_until_parked();
        assert_eq!(m.calls_to("harness_start").len(), 1);
        assert!(read(&s, cx, |s| s.echoes.contains_key(&id) && s.logs[&id].entries.is_empty()));
        (s, m, id, release, started)
    }

    fn goal_message() -> Entry {
        Entry {
            v: 1, seq: 4, ts_ms: 4, turn: None, role: Role::User, message: None,
            content: vec![Block::Text { text: "/goal Rends la CI verte".into() }], origin: None,
        }
    }

    fn goal_in_thread(s: &Entity<AgentsStore>, id: &str, cx: &mut TestAppContext) {
        act(s, cx, |s, cx| {
            s.on_update(Update::Status { task_id: id.into(), state: TaskState::Running, error: None }, cx);
            s.on_update(Update::Entries { task_id: id.into(), seq: 4, entries: vec![goal_message()] }, cx);
        });
    }

    #[gpui_kit::test]
    async fn depart_borne_observe_garde_le_fil_apres_reponse_perdue(cx: &mut TestAppContext) {
        let (s, m, id, release, started) = starting_goal(cx).await;
        goal_in_thread(&s, &id, cx);
        release.send(()).unwrap();
        settle(&s, cx);
        assert!(read(&s, cx, |s| s.tasks.contains_key(&id) && s.logs[&id].entries.len() == 1), "fil déjà confirmé perdu");
        assert!(matches!(started.await, StartOutcome::Admitted { task, current: true } if task == id));
        assert!(read(&s, cx, |s| !s.rt.starting.contains(&id) && s.starting_draft_slots().is_empty()));
        assert_eq!(m.calls_to("harness_start").len(), 1);
        assert!(m.calls_to("harness_start_admission").is_empty());
        assert!(m.calls_to("harness_goal_set").is_empty());
    }

    #[gpui_kit::test]
    async fn depart_borne_arrete_des_le_message_meme_si_la_reponse_se_perd(cx: &mut TestAppContext) {
        for before in [true, false] {
            let (s, m, id, release, started) = starting_goal(cx).await;
            m.set_override("harness_stop", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(true)) }))));
            if before {
                act(&s, cx, |s, cx| s.stop(&id, cx)).detach();
                cx.run_until_parked();
                assert!(m.calls_to("harness_stop").is_empty(), "l’écho seul ne suffit pas");
            }
            goal_in_thread(&s, &id, cx);
            if !before {
                act(&s, cx, |s, cx| s.stop(&id, cx)).detach();
            }
            cx.run_until_parked();
            let stops = m.calls_to("harness_stop");
            assert_eq!(stops.len(), 1, "Échap attend la réponse de création");
            assert_eq!(stops[0]["taskId"], id);
            release.send(()).unwrap();
            settle(&s, cx);
            assert!(matches!(started.await, StartOutcome::Admitted { task, current: true } if task == id));
            assert_eq!(m.calls_to("harness_stop").len(), 1);
            assert_eq!(m.calls_to("harness_start").len(), 1);
            assert!(read(&s, cx, |s| !s.rt.stop_after_start.contains(&id)));
        }
    }

    #[gpui_kit::test]
    async fn depart_borne_sans_flux_seule_l_admission_correspondante_confirme(cx: &mut TestAppContext) {
        for (state, turn, same, accepted) in [
            ("starting", false, true, true), ("started", true, true, true),
            ("interrupted", false, true, false), ("deleted", true, true, false),
            ("started", true, false, false), ("started", false, true, false),
        ] {
            let (s, m, id, release, started) = starting_goal(cx).await;
            let proof = json!({
                "admitted": true, "taskId": if same { &id } else { A }, "state": state,
                "turnStarted": turn, "admittedAtMs": 2, "knownSinceMs": 1,
            });
            m.set_override("harness_start_admission", Some(Arc::new(move |_, _| {
                let proof = proof.clone();
                Box::pin(async move { Ok(proof) })
            })));
            release.send(()).unwrap();
            settle(&s, cx);
            let starts = m.calls_to("harness_start");
            assert_eq!(starts.len(), 2);
            assert_eq!(starts[0], starts[1]);
            assert_eq!(m.calls_to("harness_start_admission"), [json!({"idempotencyKey": starts[0]["idempotencyKey"]})]);
            let outcome = started.await;
            assert_eq!(matches!(outcome, StartOutcome::Admitted { ref task, current: true } if task == &id), accepted, "{state}");
            assert_eq!(read(&s, cx, |s| s.tasks.contains_key(&id)), accepted, "{state}");
        }
    }

    #[gpui_kit::test]
    async fn depart_borne_confirme_par_la_cle_relit_le_message_et_libere_echap(cx: &mut TestAppContext) {
        let (s, m, id, release, started) = starting_goal(cx).await;
        let proof = json!({
            "admitted": true, "taskId": id, "state": "started", "turnStarted": true,
            "admittedAtMs": 2, "knownSinceMs": 1,
        });
        m.set_override("harness_start_admission", Some(Arc::new(move |_, _| {
            let proof = proof.clone();
            Box::pin(async move { Ok(proof) })
        })));
        m.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([goal_message()])) }))));
        m.set_override("harness_stop", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(true)) }))));
        act(&s, cx, |s, cx| s.stop(&id, cx)).detach();
        release.send(()).unwrap();
        settle(&s, cx);
        assert!(matches!(started.await, StartOutcome::Admitted { task, current: true } if task == id));
        assert_eq!(m.calls_to("harness_start").len(), 1, "aucun renvoi après Échap");
        assert_eq!(m.calls_to("harness_stop"), [json!({"taskId": id})]);
        assert!(read(&s, cx, |s| s.logs[&id].entries.len() == 1 && !s.echoes.contains_key(&id)));
        assert!(read(&s, cx, |s| !s.rt.stop_after_start.contains(&id)));
    }

    async fn define(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, d: &GoalDefinition) -> Result<GoalState, String> {
        let d = d.clone();
        let t = act(s, cx, |s, cx| {
            s.agree_goal(id, d.clone(), cx);
            s.define_goal(id, d, cx)
        });
        settle(s, cx);
        let out = t.await;
        settle(s, cx);
        out
    }

    fn shown(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<GoalState> {
        read(s, cx, |s| s.goals.get(id).and_then(|g| g.goal.clone()))
    }

    fn pending(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<GoalDefinition> {
        read(s, cx, |s| s.goal_tracks.get(id).and_then(|t| t.pending.clone()))
    }

    // Une autre fenêtre a déjà ouvert un objectif à la même cible et aux mêmes contrôles, que
    // cette fenêtre n'a pas encore vu. La définition est refusée ; la relecture ne la prend pas
    // pour un succès, ni avec des limites plus larges que l'accord, ni avec des limites
    // couvertes mais un objectif créé avant l'envoi.
    #[gpui_kit::test]
    async fn refus_puis_objectif_deja_ouvert_n_est_pas_un_succes(cx: &mut TestAppContext) {
        for (label, continuations) in [("limites plus larges", 40), ("limites couvertes, objectif antérieur", 1)] {
            let (s, m, host, id) = bounded(cx).await;
            {
                let mut h = host.lock();
                h.now_ms = Some(1_000);
                let other = GoalSet {
                    task_id: id.clone(),
                    objective: "Rends la CI verte".into(),
                    checks: vec!["cargo test -p inser-agents".into()],
                    limits: GoalLimits { continuations: Some(continuations), seconds: Some(1_800), tokens: None },
                    ..Default::default()
                };
                h.set(&other).expect("objectif de l'autre fenêtre");
                h.now_ms = None;
            }
            let out = define(&s, cx, &id, &def(2)).await;
            assert!(out.as_ref().is_err_and(|e| e.contains("already has a goal")), "{label} : {out:?}");
            assert_eq!(m.calls_to("harness_goal_set").len(), 1, "{label}");
            assert_eq!(pending(&s, cx, &id), Some(def(2)), "{label} : la définition reste à corriger");
            // L'état relu fait foi : l'objectif de l'autre fenêtre est montré, avec le refus.
            assert_eq!(shown(&s, cx, &id).map(|g| g.limits.continuations), Some(continuations), "{label}");
            assert!(read(&s, cx, |s| s.goals[&id].error.clone()).is_some_and(|e| e.contains("already has a goal")), "{label}");
        }
    }

    // `harness_goal_set` réussit, puis une autre action remplace ou efface l'objectif avant la
    // relecture : l'état relu est montré, jamais la réponse initiale d'un objectif disparu.
    #[gpui_kit::test]
    async fn relecture_apres_definition_fait_foi(cx: &mut TestAppContext) {
        for replaced in [true, false] {
            let label = if replaced { "remplacé" } else { "effacé" };
            let (s, m, host, id) = bounded(cx).await;
            let h = host.clone();
            let task = id.clone();
            let get: Override = Arc::new(move |_, _| {
                let mut h = h.lock();
                let out = if replaced {
                    h.retarget(&task, "Publie la version");
                    h.get(&task).map(|g| serde_json::to_value(g).unwrap())
                } else {
                    Ok(Value::Null)
                };
                Box::pin(async move { out })
            });
            m.set_override("harness_goal_get", Some(get));
            let out = define(&s, cx, &id, &def(2)).await;
            let defined = out.unwrap_or_else(|e| panic!("{label} : la définition a eu lieu ({e})"));
            assert_eq!(defined.objective, "Rends la CI verte", "{label}");
            assert_eq!(m.calls_to("harness_goal_set").len(), 1, "{label}");
            assert_eq!(pending(&s, cx, &id), None, "{label} : rien à renvoyer");
            let now = shown(&s, cx, &id);
            if replaced {
                assert_eq!(now.map(|g| (g.objective, g.status)), Some(("Publie la version".into(), GoalStatus::Paused)), "{label}");
            } else {
                assert_eq!(now, None, "{label}");
            }
            assert!(read(&s, cx, |s| s.goals[&id].error.clone()).is_some_and(|e| e.contains("changed or cleared")), "{label}");
            assert!(!read(&s, cx, |s| s.goal_tracks[&id].uncertain), "{label}");
        }
    }
}
