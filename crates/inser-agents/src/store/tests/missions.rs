//! `missions.store.test.ts` (cas du store principal) : le réglage Travailleurs au démarrage et à
//! la reprise (AC-3.1), le placement relu du journal, les travailleurs adoptés et rattachés à
//! leur coordinateur (AC-3.2, AC-3.5). Les cas de l'onglet Mission vont avec `review::missions`.

use gpui_kit::{Entity, Task, TestAppContext};
use serde_json::{Map, Value, json};

use super::common::*;
use crate::defaults::TaskDefaultsStore;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::*;
use crate::store::*;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

/// Le mock de ces tests : instantané, graine 5, `plan.auto-advance` allumé, sans `rpcProtocol`
/// (ses travailleurs sont ceux d'avant l'annonce) ; le store connecté.
async fn connected(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let flags = [("plan.auto-advance".to_string(), true)].into_iter().collect();
    let store = fresh_with(cx, MockOptions { seed: Some(5), flags_file: Some(flags), rpc_protocol: None, ..MockOptions::instant() });
    let task = act(&store, cx, |s, cx| s.connect(cx));
    settle(&store, cx);
    task.await;
    settle(&store, cx);
    store
}

async fn run<T: 'static>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, task: Task<T>) -> T {
    settle(store, cx);
    let out = task.await;
    settle(store, cx);
    out
}

fn new_task(repo: Option<&str>, placement: Placement, consigne: &str) -> NewTask {
    NewTask {
        repo: repo.map(str::to_string),
        engine: "claude".into(),
        placement: Some(placement),
        mode: Some(PermissionMode::Auto),
        consigne: consigne.into(),
        ..Default::default()
    }
}

async fn start(store: &Entity<AgentsStore>, cx: &mut TestAppContext, consigne: &str) -> Option<String> {
    let t = act(store, cx, |s, cx| s.start_task(new_task(Some("C:/Projets/inser"), Placement::Worktree, consigne), cx));
    run(store, cx, t).await
}

fn set_workers(cx: &mut TestAppContext, on: bool) {
    cx.update(|cx| {
        let defaults = TaskDefaultsStore::global(cx);
        defaults.update(cx, |d, cx| d.set_workers(on, cx));
    });
}

#[gpui_kit::test]
async fn dev_ins_228_reprendre_un_travailleur_apres_suppression_du_coordinateur(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    let m = mock(cx);
    set_workers(cx, true);
    let parent = start(&store, cx, "Lance une mission avec des travailleurs").await.unwrap();
    let worker = format!("{parent}-w1");
    assert_eq!(read(&store, cx, |s| s.coordinator_in(&worker)), Some(parent.clone()));
    act(&store, cx, |s, cx| s.rename_session(&worker, Some("Mon calcul"), cx));
    let deletion = act(&store, cx, |s, cx| s.delete_session(&parent, cx));
    assert_eq!(run(&store, cx, deletion).await, None);
    for restart in [false, true] {
        if restart {
            act(&store, cx, |s, cx| s.disconnect(cx));
            // Le journal de cette fixture produit la création pour une tâche nommée
            // seulement. Rejouer cette même création dans la lecture groupée.
            let task = worker.clone();
            m.set_override("harness_journal", Some(std::sync::Arc::new(move |mut params, mock| {
                if params["kind"] == "task.created" && params["taskId"].is_null() {
                    params["taskId"] = json!(task);
                }
                mock.real_call("harness_journal", params)
            })));
            let connect = act(&store, cx, |s, cx| s.connect(cx));
            run(&store, cx, connect).await;
        }
        read(&store, cx, |s| {
            assert_eq!(s.coordinator_in(&worker), None);
            assert!(s.worker_session(&worker));
            assert!(s.plan_rights(&worker).start_workers.is_err());
            assert_eq!(s.tasks[&worker].state, TaskState::Closed);
            assert_eq!(s.meta[&worker].placement, Some(Placement::Worktree));
            assert_eq!(s.title_of(&worker), "Mon calcul");
        });
        act(&store, cx, |s, cx| {
            s.rename_session(&worker, None, cx);
            assert_eq!(s.title_of(&worker), "Data schema");
            s.rename_session(&worker, Some("Mon calcul"), cx);
        });
        let send = act(&store, cx, |s, cx| s.send(&worker, "SOMME".into(), None, None, cx));
        assert!(run(&store, cx, send).await);
        let calls = m.calls_to("harness_resume");
        assert_eq!(calls.len(), if restart { 2 } else { 1 });
        let call = calls.last().unwrap();
        assert_eq!(call["taskId"], worker);
        assert!(call.get("workers").is_none(), "pas de redélégation");
        let close = act(&store, cx, |s, cx| s.close(&worker, cx));
        run(&store, cx, close).await;
    }
    assert!(cx.update(|cx| TaskDefaultsStore::global(cx).read(cx).defaults.workers));
}

#[gpui_kit::test]
async fn dev_ins_228_une_creation_autonome_prime_sur_le_suffixe(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    set_workers(cx, true);
    let parent = start(&store, cx, "Calcul synthétique").await.unwrap();
    let id = format!("{parent}-w1");
    act(&store, cx, |s, cx| {
        let task = TaskView { task_id: id.clone(), ..s.tasks[&parent].clone() };
        let event = |payload: Value| JournalEvent {
            seq: 1, ts_ms: 0, task_id: id.clone(), turn: None, kind: "task.created".into(),
            payload: payload.as_object().unwrap().clone(),
        };
        s.tasks.insert(id.clone(), task.clone());
        s.meta.entry(id.clone()).or_default().placement = Some(Placement::Worktree);
        // Une autre tâche, un autre dépôt et une charge coupée ne font pas foi.
        let mut other = event(json!({"repo":task.repo,"worker":null}));
        other.task_id = "desk-other".into();
        assert!(!s.remember_kernel_roles(&[
            other,
            event(json!({"repo":"/ailleurs","worker":null})),
            event(json!({"truncated":"{\"worker\":null,"})),
        ]));
        assert_eq!(s.resume_workers(&id, "claude", cx), None);
        assert!(s.remember_kernel_roles(&[event(json!({"repo":task.repo,"worker":null}))]));
        assert_eq!(s.coordinator_in(&id), None);
        assert!(!s.worker_session(&id));
        assert_eq!(s.resume_workers(&id, "claude", cx), Some(true));
        assert!(!s.remember_kernel_roles(&[event(json!({
            "repo":task.repo,"worker":{"coordinator":parent,"title":"Sans rapport"}
        }))]));
        assert_ne!(s.title_of(&id), "Sans rapport");
        assert_eq!(s.resume_workers(&id, "claude", cx), Some(true));
    });
}

#[test]
fn dev_ins_228_identite_du_travailleur_sans_parent_ni_suffixe_fiable() {
    let mut store = AgentsStore::empty();
    let id = "desk-court-w6";
    let creation = |worker: Value| JournalEvent {
        seq: 1, ts_ms: 0, task_id: id.into(), turn: None, kind: "task.created".into(),
        payload: json!({"repo":"/exemple","worker":worker}).as_object().unwrap().clone(),
    };
    store.tasks.insert(id.into(), serde_json::from_value(json!({
        "taskId":id,"repo":"/exemple","engine":"claude","state":"closed"
    })).unwrap());
    assert!(!store.worker_session(id));
    assert!(store.blocks_worker_start(id));
    for autonomous in ["desk-court", "desk-court-w0", "desk-court-w01", "desk-court-w1a"] {
        assert!(!store.blocks_worker_start(autonomous));
    }
    let event = creation(json!({"coordinator":"desk-long-original","title":"Somme"}));
    store.bash = true;
    assert!(!store.remember_kernel_roles(std::slice::from_ref(&event)));
    assert!(!store.worker_session(id));
    assert_ne!(store.title_of(id), "Somme");
    store.bash = false;
    assert!(store.remember_kernel_roles(&[event]));
    assert!(store.worker_session(id));
    assert_eq!(store.coordinator_in(id), None);
    assert_eq!(store.title_of(id), "Somme");
    assert!(store.plan_rights(id).start_workers.is_err());
    let parent = "desk-long-original";
    store.tasks.insert(parent.into(), TaskView { task_id: parent.into(), ..store.tasks[id].clone() });
    assert_eq!(store.coordinator_in(id).as_deref(), Some(parent));
    let invalid = creation(json!({"coordinator":id,"title":"Autre"}));
    assert_eq!(KernelRole::read(&store.tasks[id], &invalid), Some(KernelRole::Invalid));
}

// « AC-3.1 : éteint, aucun `workers` ; allumé, en worktree seulement, au démarrage et à la reprise »
#[gpui_kit::test]
async fn ac_3_1_travailleurs_au_demarrage_et_a_la_reprise(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    let m = mock(cx);
    start(&store, cx, "Corrige le bug").await.expect("démarrée");
    set_workers(cx, true);
    let id = start(&store, cx, "Corrige le bug").await.expect("démarrée");
    // Sans projet : la session travaille sur place, pas de travailleurs.
    let t = act(&store, cx, |s, cx| s.start_task(new_task(None, Placement::Folder, "Corrige le bug"), cx));
    run(&store, cx, t).await;
    let starts = m.calls_to("harness_start");
    assert_eq!(starts.len(), 3);
    assert_eq!(starts[0].get("workers"), None);
    assert_eq!(starts[1]["workers"], json!(true));
    assert_eq!(starts[2]["placement"], json!("folder"));
    assert_eq!(starts[2].get("workers"), None);
    let t = act(&store, cx, |s, cx| s.close(&id, cx));
    run(&store, cx, t).await;
    let t = act(&store, cx, |s, cx| s.send(&id, "Encore".into(), None, None, cx));
    run(&store, cx, t).await;
    assert_eq!(m.calls_to("harness_resume").last().expect("reprise")["workers"], json!(true));
}

#[gpui_kit::test]
async fn dev_ins_178_relire_la_capacite_avant_le_demarrage(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    let m = mock(cx);
    set_workers(cx, true);
    let seen = json!({ "kind": "worktree", "branch": "main", "workerWorktree": true });
    for now in [
        json!({ "kind": "worktree", "branch": "main", "workerWorktree": false }),
        json!({ "kind": "worktree", "branch": "main" }),
        json!({ "kind": "folder", "reason": "in-place", "worktreeOnRequest": true }),
    ] {
        m.set_override("harness_folder_kind", Some(std::sync::Arc::new(move |_, _| {
            let now = now.clone();
            Box::pin(async move { Ok(now) })
        })));
        let mut task = new_task(Some("C:/Projets/inser"), Placement::Worktree, "Relis le filtre");
        task.announced = Some(Some(serde_json::from_value(seen.clone()).unwrap()));
        let t = act(&store, cx, |s, cx| s.start_task(task, cx));
        assert!(run(&store, cx, t).await.is_none());
        assert!(m.calls_to("harness_start").is_empty());
    }
    // Le choix volontaire du dossier sur place reste possible, sans travailleurs.
    let t = act(&store, cx, |s, cx| s.start_task(new_task(Some("C:/Projets/inser"), Placement::Folder, "Sur place"), cx));
    assert!(run(&store, cx, t).await.is_some());
    let starts = m.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["placement"], "folder");
    assert!(starts[0].get("workers").is_none());
}

#[gpui_kit::test]
async fn rpc4_travailleurs_sans_changer_le_mode_le_placement_ni_la_preference(cx: &mut TestAppContext) {
    let store = fresh(cx);
    let m = mock(cx);
    m.set_override("harness_status", Some(std::sync::Arc::new(|_, _| {
        Box::pin(async { Ok(json!({"available": true, "rpcProtocol": 4, "workersProtocol": 1})) })
    })));
    let connect = act(&store, cx, |s, cx| s.connect(cx));
    run(&store, cx, connect).await;
    set_workers(cx, true);
    let worktree = Placement::Worktree;
    use PermissionMode::{Auto, Full, Plan};
    for (protocol, native, mode, enabled) in [
        (Some(1), false, Plan, false),
        (Some(1), false, Auto, true),
        (Some(1), false, Full, true),
        (Some(1), true, Auto, false),
        (Some(0), false, Auto, false),
        (Some(2), false, Auto, false),
        (None, false, Auto, false),
    ] {
        let task = act(&store, cx, |s, cx| {
            s.workers_protocol = protocol;
            s.engines.iter_mut().find(|e| e.id == "claude").unwrap().native = Some(native);
            assert_eq!(s.worker_start_issue("claude", worktree, Some(mode)).is_none(), enabled);
            assert!(s.worker_start_issue("claude", Placement::Folder, Some(mode)).is_some());
            assert!(s.worker_start_issue("inconnu", worktree, Some(mode)).is_some());
            let mut task = new_task(Some("C:/Projets/inser"), worktree, "Vérifie le filtre");
            task.mode = Some(mode);
            s.start_task(task, cx)
        });
        run(&store, cx, task).await.expect("la session demandée démarre");
        let starts = m.calls_to("harness_start");
        let last = starts.last().unwrap();
        assert_eq!(last["engine"], "claude");
        assert_eq!(last["permissionMode"], mode.as_str());
        assert_eq!(last["placement"], "worktree");
        assert_eq!(last.get("workers").and_then(Value::as_bool), enabled.then_some(true));
        assert!(cx.update(|cx| TaskDefaultsStore::global(cx).read(cx).defaults.workers));
    }
}

#[gpui_kit::test]
async fn reprise_sans_travailleurs_si_le_moteur_ou_le_harness_les_refuse(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    let m = mock(cx);
    set_workers(cx, true);
    let id = start(&store, cx, "Corrige le bug").await.expect("démarrée");
    for (protocol, native, expected) in [(0, false, None), (1, true, None), (1, false, Some(true))] {
        let close = act(&store, cx, |s, cx| s.close(&id, cx));
        run(&store, cx, close).await;
        let resume = act(&store, cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.workers_protocol = Some(protocol);
            s.engines.iter_mut().find(|e| e.id == "claude").unwrap().native = Some(native);
            s.send(&id, "Encore".into(), None, None, cx)
        });
        assert!(run(&store, cx, resume).await);
        let resumes = m.calls_to("harness_resume");
        assert_eq!(resumes.last().unwrap().get("workers").and_then(Value::as_bool), expected);
    }
}

// « le placement d'une tâche relue du journal vient de `task.created.inPlace`, même coupé »
#[test]
fn le_placement_d_une_tache_relue_vient_de_task_created() {
    let ev = |task_id: &str, payload: Value| JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: task_id.into(),
        turn: None,
        kind: "task.created".into(),
        payload: payload.as_object().cloned().unwrap_or_else(Map::new),
    };
    let placements = past_placements(&[
        ev("desk-1-aaaaaa", json!({ "inPlace": false })),
        ev("desk-2-bbbbbb", json!({ "inPlace": true })),
        ev("desk-3-cccccc", json!({ "truncated": "{\"repo\":\"C:/p\",\"inPlace\":false,\"rules" })),
        ev("desk-4-dddddd", json!({ "repo": "C:/p" })),
    ]);
    let mut got: Vec<(String, Placement)> = placements.into_iter().collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            ("desk-1-aaaaaa".to_string(), Placement::Worktree),
            ("desk-2-bbbbbb".to_string(), Placement::Folder),
            ("desk-3-cccccc".to_string(), Placement::Worktree)
        ]
    );
}

// « AC-3.2, AC-3.5 : les travailleurs sont adoptés, rattachés et nommés ; leur demande se répond chez eux »
#[gpui_kit::test]
async fn ac_3_2_les_travailleurs_sont_adoptes_rattaches_et_nommes(cx: &mut TestAppContext) {
    let store = connected(cx).await;
    set_workers(cx, true);
    let id = start(&store, cx, "Lance une mission avec des travailleurs").await.expect("démarrée");
    settle(&store, cx);
    let mut workers: Vec<String> =
        read(&store, cx, |s| s.tasks.keys().filter(|t| s.coordinator_in(t).as_deref() == Some(id.as_str())).cloned().collect());
    workers.sort();
    assert_eq!(workers, (1..=4).map(|n| format!("{id}-w{n}")).collect::<Vec<_>>());
    assert_eq!(read(&store, cx, |s| s.title_of(&format!("{id}-w1"))), "Data schema");
    assert_eq!(read(&store, cx, |s| s.tasks[&format!("{id}-w2")].state), TaskState::Failed);
    let card = read(&store, cx, |s| s.cards.values().find(|c| s.coordinator_in(&c.task_id).as_deref() == Some(id.as_str())).cloned())
        .expect("carte d'un travailleur");
    assert_eq!(card.name, "fs.write");
    let t = act(&store, cx, |s, cx| s.answer(&card.id, AnswerDecision::Allow, Scope::Once, cx));
    run(&store, cx, t).await;
    assert!(read(&store, cx, |s| s.cards.is_empty()));
    assert_eq!(read(&store, cx, |s| s.tasks[&card.task_id].state), TaskState::Idle);
}

// ---------- AC-5.1 : assemblage et budget partagé seulement sur annonce explicite ----------

/// Le daemon réel tel que la fenêtre le voit, servi par le mock : les appels passent tels quels.
struct Reel(MockHarness);

impl HarnessTransport for Reel {
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        self.0.call(method, params)
    }
    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        self.0.subscribe(sink)
    }
    fn as_mock(&self) -> Option<&MockHarness> {
        Some(&self.0)
    }
    fn is_real(&self) -> bool {
        true
    }
}

const RETIREES: [&str; 3] = ["harness_plan_assembly", "harness_budget_pool", "harness_budget_set"];

fn inventory(methods: &[&str]) -> Option<std::collections::HashSet<String>> {
    Some(methods.iter().map(|m| m.to_string()).collect())
}

/// Budget partagé allumé dans le mock, une tâche coordinatrice démarrée, puis la fenêtre
/// branchée sur un daemon « réel » : l'inventaire et le protocole sont posés par chaque test.
async fn pool_session(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness, String) {
    let flags = [("orchestration.pool".to_string(), true)].into_iter().collect();
    let store = fresh_with(cx, MockOptions { seed: Some(5), flags_file: Some(flags), ..MockOptions::instant() });
    let task = act(&store, cx, |s, cx| s.connect(cx));
    settle(&store, cx);
    task.await;
    settle(&store, cx);
    let id = start(&store, cx, "Coordonne les travailleurs").await.expect("démarrée");
    let m = mock(cx);
    install(cx, Reel(m.clone()));
    m.clear_calls();
    (store, m, id)
}

// « AC-5.1 : ni RPC 2, ni RPC 4, ni l'absence de protocole ne prouvent une méthode retirée »
#[test]
fn ac_5_1_une_decouverte_absente_ou_en_attente_ne_prouve_aucune_methode_retiree() {
    let mut s = AgentsStore::empty();
    for link in [HarnessLink::Connecting { attempt: 1 }, HarnessLink::Ready] {
        s.link = link.clone();
        for rpc in [None, Some(1), Some(2), Some(4)] {
            s.rpc_protocol = rpc;
            s.harness_methods = None;
            for method in RETIREES {
                assert!(!s.settings_method_offered(method), "{method} offert sans inventaire ({link:?}, RPC {rpc:?})");
            }
            // Un inventaire lu qui ne les cite pas.
            s.harness_methods = inventory(&["harness_journal", "harness_flags"]);
            for method in RETIREES {
                assert!(!s.settings_method_offered(method), "{method} offert hors inventaire ({link:?}, RPC {rpc:?})");
            }
        }
    }
    // Annoncées, elles valent sur un lien établi seulement.
    s.harness_methods = inventory(&RETIREES);
    s.rpc_protocol = Some(4);
    s.link = HarnessLink::Ready;
    assert!(RETIREES.iter().all(|m| s.settings_method_offered(m)));
    s.link = HarnessLink::Lost { reason: "coupé".into(), attempts: None };
    assert!(RETIREES.iter().all(|m| !s.settings_method_offered(m) && !s.harness_announces(m)));
    assert!(!s.budget_readable() && !s.budget_editable());

    // Lecture et écriture du budget partagé sont deux capacités distinctes.
    s.link = HarnessLink::Ready;
    for (methods, readable, editable) in [
        (&["harness_budget_pool"][..], true, false),
        (&["harness_budget_set"][..], false, false),
        (&["harness_budget_pool", "harness_budget_set"][..], true, true),
    ] {
        s.harness_methods = inventory(methods);
        assert_eq!((s.budget_readable(), s.budget_editable()), (readable, editable), "{methods:?}");
        assert!(!s.hidden_settings_pages().contains(&crate::settings::pages::NamedPage::Budgets) == readable);
    }
    // Sous Bash, l'inventaire du Kernel voisin ne rend pas le budget aux sessions Bash.
    s.bash = true;
    assert!(!s.budget_readable() && !s.budget_editable());
}

// « AC-5.1 : sans inventaire, la page Budgets n'émet ni lecture ni écriture, quel que soit le protocole »
#[gpui_kit::test]
async fn ac_5_1_budget_sans_inventaire_aucun_appel(cx: &mut TestAppContext) {
    let (store, m, id) = pool_session(cx).await;
    for rpc in [None, Some(2), Some(4)] {
        act(&store, cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = rpc;
            s.harness_methods = None;
            s.budgets.clear();
        });
        let t = act(&store, cx, |s, cx| s.load_budget(&id, true, cx));
        run(&store, cx, t).await;
        let t = act(&store, cx, |s, cx| s.set_budget(&id, Some(1_000), None, cx));
        assert!(!run(&store, cx, t).await, "RPC {rpc:?}");
        assert!(m.calls_to("harness_budget_pool").is_empty(), "lecture émise en RPC {rpc:?}");
        assert!(m.calls_to("harness_budget_set").is_empty(), "écriture émise en RPC {rpc:?}");
        let slot = read(&store, cx, |s| s.budgets[&id].clone());
        assert!(slot.pool.is_none() && !slot.loading && !slot.saving, "{slot:?}");
        assert!(slot.error.is_some(), "le refus de lecture se dit : {slot:?}");
    }
}

// « AC-5.1 : `harness_budget_pool` seul : le budget se lit, mais aucune écriture ne part »
#[gpui_kit::test]
async fn ac_5_1_budget_lecture_seule_sans_harness_budget_set(cx: &mut TestAppContext) {
    let (store, m, id) = pool_session(cx).await;
    act(&store, cx, |s, _| {
        s.rpc_protocol = Some(4);
        s.harness_methods = inventory(&["harness_budget_pool", "harness_journal"]);
    });
    let t = act(&store, cx, |s, cx| s.load_budget(&id, true, cx));
    run(&store, cx, t).await;
    assert_eq!(m.calls_to("harness_budget_pool").len(), 1);
    assert!(read(&store, cx, |s| s.budgets[&id].pool.is_some()));
    for (tokens, usd) in [(Some(1_000_000), None), (None, Some(2.5)), (None, None)] {
        let t = act(&store, cx, |s, cx| s.set_budget(&id, tokens, usd, cx));
        assert!(!run(&store, cx, t).await);
    }
    assert!(m.calls_to("harness_budget_set").is_empty(), "{:?}", m.calls_to("harness_budget_set"));
    let slot = read(&store, cx, |s| s.budgets[&id].clone());
    assert!(!slot.saving && slot.pool.is_some());
    assert!(slot.action_error.is_some(), "le refus d'écriture se dit : {slot:?}");
    // L'écriture seule, sans la lecture du budget partagé, ne suffit pas non plus.
    act(&store, cx, |s, _| s.harness_methods = inventory(&["harness_budget_set"]));
    let t = act(&store, cx, |s, cx| s.set_budget(&id, Some(1_000), None, cx));
    assert!(!run(&store, cx, t).await);
    assert!(m.calls_to("harness_budget_set").is_empty());
}

// « AC-5.1 : écriture annoncée ; panneau resté ouvert pendant une perte de lien ; interruption en vol »
#[gpui_kit::test]
async fn ac_5_1_budget_ecriture_annoncee_puis_lien_perdu(cx: &mut TestAppContext) {
    let (store, m, id) = pool_session(cx).await;
    let both = || inventory(&["harness_budget_pool", "harness_budget_set"]);
    act(&store, cx, |s, _| {
        s.rpc_protocol = Some(4);
        s.harness_methods = both();
    });
    let t = act(&store, cx, |s, cx| s.load_budget(&id, true, cx));
    run(&store, cx, t).await;
    let t = act(&store, cx, |s, cx| s.set_budget(&id, Some(1_000_000), None, cx));
    assert!(run(&store, cx, t).await);
    let sets = m.calls_to("harness_budget_set");
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0]["shared"], json!(true));
    assert_eq!(sets[0]["tokens"], json!(1_000_000));
    assert_eq!(read(&store, cx, |s| s.budgets[&id].pool.as_ref().unwrap().tokens), Some(1_000_000));

    // L'écriture acceptée a pu faire relire le budget (`poolChanged`) : compté ici.
    let reads = m.calls_to("harness_budget_pool").len();

    // Le panneau reste ouvert, le lien tombe : plus rien ne part, ni après une reconnexion
    // dont la découverte n'a pas répondu, ni pendant la connexion suivante.
    act(&store, cx, |s, cx| s.lose("harness injoignable".into(), None, cx));
    assert!(read(&store, cx, |s| s.budgets[&id].pool.is_some()), "le budget lu reste affiché");
    for (link, methods) in [
        (None, both()),
        (Some(HarnessLink::Ready), None),
        (Some(HarnessLink::Connecting { attempt: 1 }), both()),
    ] {
        act(&store, cx, |s, _| {
            if let Some(link) = link.clone() {
                s.link = link;
            }
            s.harness_methods = methods.clone();
            s.rpc_protocol = Some(2);
        });
        let t = act(&store, cx, |s, cx| s.set_budget(&id, Some(2_000_000), None, cx));
        assert!(!run(&store, cx, t).await, "{link:?}");
        let t = act(&store, cx, |s, cx| s.load_budget(&id, true, cx));
        run(&store, cx, t).await;
    }
    assert_eq!(m.calls_to("harness_budget_set").len(), 1);
    assert_eq!(m.calls_to("harness_budget_pool").len(), reads);

    // Interruption : l'écriture part, le lien tombe avant la réponse. L'effet est incertain :
    // ni rejeu, ni enregistrement bloqué, un message invite à relire.
    act(&store, cx, |s, cx| {
        s.link = HarnessLink::Ready;
        s.harness_methods = both();
        s.budgets.get_mut(&id).unwrap().error = None;
        s.dismiss_budget_error(&id, cx);
    });
    let t = act(&store, cx, |s, cx| {
        let t = s.set_budget(&id, Some(3_000_000), None, cx);
        s.lose("harness injoignable".into(), None, cx);
        t
    });
    assert!(!run(&store, cx, t).await);
    assert_eq!(m.calls_to("harness_budget_set").len(), 2, "une seule émission, aucun rejeu");
    let slot = read(&store, cx, |s| s.budgets[&id].clone());
    assert!(!slot.saving, "{slot:?}");
    assert!(slot.action_error.is_some(), "{slot:?}");
}

// US28 · T141 et T143 : capacités dissociées, pause pendant une admission, fin d'un plan avec
// travail actif. Le coordinateur et ses trois étapes sont ceux du double typé
// (`harness::mock::mission::departures`) : A tourne, B dépend de A, C attend la seule place ;
// rien ne part sans `admit()`, déclencheur explicite de la simulation.
mod us28 {
    use gpui_kit::{Entity, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::harness::mock::mission::departures::{CALL, ControlAnswer, DepartureDouble, HostRights, LOST, PLAN, TURN};
    use crate::review::missions::{Attempt, CommandOutcome, DepartureRow, Missions, SessionRead, WaitCause};
    use crate::review::missions::departures::{outcome_line, scope_lines};

    const COORD: &str = "desk-1795950000000-coord";

    struct Bench {
        store: Entity<AgentsStore>,
        mock: MockHarness,
        double: DepartureDouble,
        missions: Entity<Missions>,
    }

    /// Le coordinateur en cours, en worktree et en Auto, sur un hôte qui annonce `rights`.
    fn bench(cx: &mut TestAppContext, rights: HostRights) -> Bench {
        let store = fresh(cx);
        let mock = mock(cx);
        let double = DepartureDouble::three_steps(COORD);
        double.set_rights(rights);
        double.install(&mock);
        act(&store, cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.workers_protocol = Some(1);
            s.plan_control_protocol = Some(1);
            s.harness_methods = Some(rights.inventory());
            let mut task = view(COORD);
            task.state = TaskState::Running;
            s.tasks.insert(COORD.into(), task);
            let meta = s.meta.entry(COORD.into()).or_default();
            meta.placement = Some(Placement::Worktree);
            meta.mode = Some(PermissionMode::Auto);
        });
        let missions = cx.update(Missions::global);
        Bench { store, mock, double, missions }
    }

    impl Bench {
        async fn read(&self, cx: &mut TestAppContext) {
            let t = self.missions.update(cx, |m, cx| m.read(COORD, CALL, Some(TURN), cx));
            run(&self.store, cx, t).await;
        }

        fn board(&self, cx: &mut TestAppContext) -> Vec<DepartureRow> {
            let store = self.store.clone();
            self.missions.read_with(cx, |m, cx| m.departures(store.read(cx), COORD, CALL)).expect("plan lu")
        }

        fn wait(&self, cx: &mut TestAppContext, node: &str) -> Option<WaitCause> {
            self.board(cx).into_iter().find(|r| r.node == node).and_then(|r| r.wait)
        }

        async fn command(&self, cx: &mut TestAppContext, action: PlanAction) {
            let store = self.store.clone();
            let target = self.missions.read_with(cx, |m, cx| m.plan_target(store.read(cx), COORD, CALL)).expect("plan affiché");
            assert_eq!((target.task_id.as_str(), target.plan.as_str()), (COORD, PLAN));
            let t = self.missions.update(cx, |m, cx| m.command(&target, action, cx));
            run(&self.store, cx, t).await;
        }

        fn paused(&self, cx: &mut TestAppContext) -> Option<bool> {
            let epoch = read(&self.store, cx, |s| s.epoch);
            self.missions.read_with(cx, |m, _| m.session_plan(COORD, epoch).and_then(|p| p.state.as_ref()).map(|s| s.paused))
        }

        fn outcome(&self, cx: &mut TestAppContext) -> Option<CommandOutcome> {
            self.missions.read_with(cx, |m, _| m.last_command(COORD).map(|c| c.outcome.clone()))
        }

        fn controls(&self) -> Vec<String> {
            self.mock.calls_to("harness_plan_control").iter().map(|p| p["action"].as_str().unwrap_or_default().to_string()).collect()
        }

        fn scope(&self, cx: &mut TestAppContext) -> Option<crate::review::missions::StopScope> {
            let store = self.store.clone();
            self.missions.read_with(cx, |m, cx| m.stop_scope(store.read(cx), COORD, CALL))
        }
    }

    fn worker(n: usize) -> String {
        format!("{COORD}-w{n}")
    }

    #[gpui_kit::test]
    async fn mission_rpc4_us28_consultation_seule_meme_si_le_serveur_sait_agir(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        act(&b.store, cx, |s, _| {
            s.service_link = Some(inser_core::harness::service::Connection {
                generation: 1, cursor: 9, writer: false, interrupted: false, uncertain: 0,
            });
        });
        b.read(cx).await;
        let rights = read(&b.store, cx, |s| s.plan_rights(COORD));
        assert!(rights.workers_list && rights.plan_state);
        assert!(b.scope(cx).is_none());
        assert!(!rights.plan_control && rights.start_workers.is_err());
        b.command(cx, PlanAction::Pause).await;
        assert!(b.controls().is_empty());
    }

    // T143 : lire, lancer, consulter et contrôler sont quatre droits ; aucun ne suit d'un autre.
    #[test]
    fn mission_rpc4_us28_quatre_droits_dissocies() {
        let mut s = AgentsStore::empty();
        s.link = HarnessLink::Ready;
        s.rpc_protocol = Some(4);
        s.tasks.insert(COORD.into(), view(COORD));
        let meta = s.meta.entry(COORD.into()).or_default();
        meta.placement = Some(Placement::Worktree);
        meta.mode = Some(PermissionMode::Auto);
        s.engines = vec![serde_json::from_value(json!({
            "id":"claude","name":"Claude","logo":"","provider":"anthropic","providerName":"Anthropic","accounts":false,"isolation":"kernel"
        })).expect("moteur fictif")];
        let all = ["harness_journal", "harness_workers", "harness_plan_state", "harness_plan_control"];
        for (workers, plan, methods, expected) in [
            (Some(1), Some(1), &all[..], (true, true, true, true)),
            (Some(1), Some(1), &["harness_journal", "harness_workers"][..], (true, true, false, false)),
            (None, Some(1), &["harness_journal", "harness_plan_state", "harness_plan_control"][..], (false, false, true, true)),
            (Some(1), Some(1), &["harness_journal", "harness_plan_control"][..], (false, true, false, true)),
            (Some(1), None, &all[..], (true, true, false, false)),
            (Some(0), Some(1), &all[..], (false, false, true, true)),
        ] {
            s.workers_protocol = workers;
            s.plan_control_protocol = plan;
            s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
            let rights = s.plan_rights(COORD);
            let got = (rights.workers_list, rights.start_workers.is_ok(), rights.plan_state, rights.plan_control);
            assert_eq!(got, expected, "{workers:?} {plan:?} {methods:?}");
        }
        // Le lancement suit la session : dossier sans worktree, mode Plan, moteur natif, Bash.
        s.workers_protocol = Some(1);
        s.harness_methods = Some(all.iter().map(|m| m.to_string()).collect());
        s.meta.get_mut(COORD).unwrap().mode = Some(PermissionMode::Plan);
        assert!(s.plan_rights(COORD).start_workers.is_err());
        assert!(s.plan_rights(COORD).workers_list, "la liste reste lisible");
        s.meta.get_mut(COORD).unwrap().mode = Some(PermissionMode::Auto);
        s.meta.get_mut(COORD).unwrap().placement = Some(Placement::Folder);
        assert!(s.plan_rights(COORD).start_workers.is_err());
        s.meta.get_mut(COORD).unwrap().placement = None;
        assert!(s.plan_rights(COORD).start_workers.is_err(), "placement inconnu : aucun lancement supposé");
        s.meta.get_mut(COORD).unwrap().placement = Some(Placement::Worktree);
        s.engines.clear();
        let rights = s.plan_rights(COORD);
        assert!(rights.start_workers.is_err() && rights.workers_list, "une liste lisible ne prouve pas la création");
        // Lien perdu : aucun droit.
        s.link = HarnessLink::Lost { reason: "coupé".into(), attempts: None };
        let rights = s.plan_rights(COORD);
        assert!(!rights.workers_list && !rights.plan_state && !rights.plan_control && rights.start_workers.is_err());
    }

    // AC-28.1, SC-028 : la pause garde A suivie, zéro départ pendant la pause ; la pause se lit
    // dans l'état global partagé par toutes les fenêtres.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_pause_garde_a_et_aucun_depart(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        b.read(cx).await;
        let rows = b.board(cx);
        assert_eq!(rows[0].attempt, Attempt::Worker(worker(1)));
        assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "working" && w.worktree.is_some()));
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::Prerequisite(vec!["Data schema".into()])));
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Held("No free worker slot.".into())));

        b.command(cx, PlanAction::Pause).await;
        assert_eq!(b.mock.calls_to("harness_plan_control"), [json!({"taskId": COORD, "action": "pause"})]);
        assert_eq!(b.outcome(cx), Some(CommandOutcome::Confirmed));
        // Déjà en pause : la même commande ne repart pas.
        b.command(cx, PlanAction::Pause).await;
        assert_eq!(b.controls(), ["pause"]);
        for _ in 0..3 {
            assert!(b.double.admit().is_empty(), "aucun départ pendant la pause");
        }
        b.read(cx).await;
        assert_eq!(b.paused(cx), Some(true));
        let rows = b.board(cx);
        assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "working"), "A reste suivie");
        assert_eq!(rows[0].wait, None);
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::Prerequisite(vec!["Data schema".into()])));
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Paused));
        assert_eq!(b.double.spawned(), ["a"]);
        assert!(b.mock.calls_to("harness_plan_control").len() == 1);
    }

    // T141 : la pause part pendant une admission que l'hôte a déjà faite. Le départ prouvé reste
    // visible comme tel, la pause ne l'annule pas et bloque les suivants.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_pause_pendant_une_admission(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        b.read(cx).await;
        b.double.finish("a");
        // L'hôte admet B pendant que la vue montre encore A en cours.
        assert_eq!(b.double.admit(), ["b"]);
        b.command(cx, PlanAction::Pause).await;
        assert_eq!(b.controls(), ["pause"]);
        assert!(b.double.admit().is_empty());
        b.read(cx).await;
        let rows = b.board(cx);
        assert_eq!(rows[0].plan_state, "done");
        assert_eq!(rows[1].attempt, Attempt::Worker(worker(2)), "le départ admis est relié par l'hôte");
        assert!(matches!(&rows[1].session, SessionRead::Host(w) if w.state == "working"));
        assert_eq!(rows[1].wait, None);
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Paused));
        assert_eq!(b.double.spawned(), ["a", "b"]);
    }

    // AC-28.2, SC-028 : A échoue pendant la pause ; la reprise rend C éligible sans annoncer de
    // départ, B reste bloquée avec sa raison ; zéro départ dépendant de l'échec.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_echec_pendant_la_pause_puis_reprise(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        b.read(cx).await;
        b.command(cx, PlanAction::Pause).await;
        b.double.fail("a", "tests rouges");
        b.read(cx).await;
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::PrerequisiteFailed(vec!["Data schema".into()])));
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Paused));

        b.command(cx, PlanAction::Resume).await;
        assert_eq!(b.controls(), ["pause", "resume"]);
        assert_eq!(b.outcome(cx), Some(CommandOutcome::Confirmed));
        let line = b.missions.read_with(cx, |m, _| outcome_line(m.last_command(COORD).unwrap(), 0)).expect("issue");
        assert!(line.contains("No new worker is announced"), "{line}");
        b.read(cx).await;
        assert_eq!(b.paused(cx), Some(false));
        let rows = b.board(cx);
        assert_eq!(rows[0].plan_state, "failed");
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Eligible));
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::PrerequisiteFailed(vec!["Data schema".into()])));
        assert_eq!(rows.iter().filter(|r| r.worker().is_some()).count(), 1, "aucun départ sans preuve");
        assert_eq!(b.double.spawned(), ["a"]);
        // Le départ n'a lieu que sur l'admission de l'hôte ; B jamais.
        assert_eq!(b.double.admit(), ["c"]);
        assert!(b.double.admit().is_empty());
        b.double.finish("c");
        assert!(b.double.admit().is_empty());
        assert_eq!(b.double.spawned(), ["a", "c"]);
        b.read(cx).await;
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::PrerequisiteFailed(vec!["Data schema".into()])));
    }

    // AC-28.3, SC-028 : l'arrêt exige l'accord d'une portée détaillée et revalidée ; la réponse
    // se perd, les états sont relus séparément ; reconnecté en lecture seule, rien n'est rejoué.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_arret_global_accord_distinct_reponse_perdue_puis_lecture_seule(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        b.read(cx).await;
        // Sans accord : ni la commande ordinaire ni l'identité du plan n'envoient d'arrêt.
        let t = b.missions.update(cx, |m, cx| m.control_plan(COORD, CALL, PlanAction::Stop, cx));
        run(&b.store, cx, t).await;
        b.command(cx, PlanAction::Stop).await;
        assert!(b.controls().is_empty());

        let scope = b.scope(cx).expect("portée");
        assert!(scope.coordinator_running);
        assert_eq!(scope.active_workers, Some(vec![(worker(1), "Data schema".to_string())]));
        assert_eq!(scope.pending, ["Export route", "Export tests"]);
        let lines = scope_lines(&scope).join("\n");
        assert!(lines.contains("current turn may be interrupted") && lines.contains("whole session") && lines.contains("Data schema"), "{lines}");

        // Accord donné sur une portée devenue fausse (le tour du coordinateur s'est fini) : refusé.
        act(&b.store, cx, |s, _| s.tasks.get_mut(COORD).unwrap().state = TaskState::Idle);
        let t = b.missions.update(cx, |m, cx| m.stop_plan(&scope, cx));
        run(&b.store, cx, t).await;
        assert!(b.controls().is_empty(), "portée changée : rien n'est parti");
        let refused = b.missions.read_with(cx, |m, _| m.session_plan(COORD, 0).and_then(|p| p.action_error.clone()));
        assert!(refused.is_some_and(|e| e.contains("has changed")));
        act(&b.store, cx, |s, _| s.tasks.get_mut(COORD).unwrap().state = TaskState::Running);

        // Accord sur la portée relue ; l'hôte arrête tout, la réponse se perd.
        let scope = b.scope(cx).expect("portée relue");
        let (workers_before, state_before) = (b.mock.calls_to("harness_workers").len(), b.mock.calls_to("harness_plan_state").len());
        b.double.answer_next(ControlAnswer::Lose);
        let t = b.missions.update(cx, |m, cx| m.stop_plan(&scope, cx));
        run(&b.store, cx, t).await;
        assert_eq!(b.mock.calls_to("harness_plan_control"), [json!({"taskId": COORD, "action": "stop"})]);
        assert_eq!(b.outcome(cx), Some(CommandOutcome::Unknown(LOST.into())));
        assert!(!b.double.coordinator_running());
        assert_eq!(b.double.worker_state("a").as_deref(), Some("interrupted"));
        // Relus séparément, une fois chacun, sans renvoi.
        assert_eq!(b.mock.calls_to("harness_plan_state").len(), state_before + 1);
        assert_eq!(b.mock.calls_to("harness_workers").len(), workers_before + 1);
        assert_eq!(b.paused(cx), Some(true));
        let rows = b.board(cx);
        assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "interrupted"));
        assert_eq!(b.wait(cx, "b"), Some(WaitCause::PrerequisiteFailed(vec!["Data schema".into()])));

        // Le lien tombe ; reconnecté à un hôte en lecture seule.
        b.double.set_rights(HostRights::READ_ONLY);
        act(&b.store, cx, |s, _| {
            s.link = HarnessLink::Lost { reason: "coupé".into(), attempts: None };
            s.link = HarnessLink::Ready;
            s.epoch += 1;
            s.harness_methods = Some(HostRights::READ_ONLY.inventory());
            s.tasks.get_mut(COORD).unwrap().state = TaskState::Idle;
        });
        b.read(cx).await;
        assert_eq!(b.outcome(cx), Some(CommandOutcome::Unknown(LOST.into())), "l'issue inconnue survit à la reconnexion");
        let epoch = read(&b.store, cx, |s| s.epoch);
        let line = b.missions.read_with(cx, |m, _| outcome_line(m.last_command(COORD).unwrap(), epoch)).expect("issue");
        assert!(line.contains("Nothing will be resent"), "{line}");
        let rights = read(&b.store, cx, |s| s.plan_rights(COORD));
        assert!(rights.workers_list && !rights.plan_control);
        assert!(rights.missing().iter().any(|l| l.contains("offers no plan commands")));
        assert!(b.scope(cx).is_none(), "aucun arrêt proposé sans commande");
        b.command(cx, PlanAction::Resume).await;
        b.command(cx, PlanAction::Pause).await;
        assert_eq!(b.controls(), ["stop"], "aucune commande ancienne ni nouvelle");
        let rows = b.board(cx);
        assert_eq!(rows[0].plan_state, "interrupted", "le journal relu dit l'arrêt");
        assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "interrupted"));
        assert_eq!(b.paused(cx), Some(true));
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::Paused));
        assert_eq!(b.double.spawned(), ["a"]);
    }

    // AC-28.3 : la connexion tombe avant toute réponse ; l'arrêt devient incertain au nouveau lien,
    // l'état se relit, rien n'est renvoyé.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_arret_sans_reponse_puis_nouveau_lien(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::FULL);
        b.read(cx).await;
        let scope = b.scope(cx).expect("portée");
        b.double.answer_next(ControlAnswer::Hang);
        b.missions.update(cx, |m, cx| m.stop_plan(&scope, cx)).detach();
        settle(&b.store, cx);
        assert_eq!(b.outcome(cx), Some(CommandOutcome::InFlight));
        assert!(b.scope(cx).is_none(), "une commande en vol interdit un second arrêt");
        act(&b.store, cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.epoch += 1;
        });
        b.read(cx).await;
        assert!(matches!(b.outcome(cx), Some(CommandOutcome::Unknown(_))));
        assert_eq!(b.paused(cx), Some(true));
        assert_eq!(b.controls(), ["stop"]);
        let rows = b.board(cx);
        assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "interrupted"));
        // Oublier l'issue n'appelle rien.
        b.missions.update(cx, |m, cx| m.dismiss_command(COORD, cx));
        assert_eq!(b.outcome(cx), None);
        assert_eq!(b.controls(), ["stop"]);
    }

    // FR-028 : sans la liste des travailleurs (option Missions absente), les commandes du plan
    // restent proposées ; sans protocole, rien n'est appelé et chaque absence est dite.
    #[gpui_kit::test]
    async fn mission_rpc4_us28_sans_missions_puis_sans_protocole(cx: &mut TestAppContext) {
        let b = bench(cx, HostRights::PLAN_ONLY);
        b.double.set_enabled(false);
        act(&b.store, cx, |s, _| {
            s.workers_protocol = None;
            let mut local = view(&worker(1));
            local.state = TaskState::Running;
            s.tasks.insert(worker(1), local);
        });
        b.read(cx).await;
        assert!(b.mock.calls_to("harness_workers").is_empty());
        assert_eq!(b.mock.calls_to("harness_plan_state").len(), 1);
        let rows = b.board(cx);
        assert_eq!(rows[0].session, SessionRead::Local(TaskState::Running));
        assert_eq!(rows[0].worktree(), None);
        let scope = b.scope(cx).expect("arrêt proposé");
        assert_eq!(scope.active_workers, None, "liste illisible : portée maximale annoncée");
        b.command(cx, PlanAction::Pause).await;
        assert_eq!(b.controls(), ["pause"]);
        let rights = read(&b.store, cx, |s| s.plan_rights(COORD));
        assert!(!rights.workers_list && rights.plan_state && rights.plan_control);

        // Sans protocole de plan ni inventaire correspondant : aucune lecture ni commande.
        b.double.set_rights(HostRights::NONE);
        act(&b.store, cx, |s, _| {
            s.plan_control_protocol = None;
            s.harness_methods = Some(HostRights::NONE.inventory());
        });
        let reads = b.mock.calls_to("harness_plan_state").len();
        b.read(cx).await;
        assert_eq!(b.mock.calls_to("harness_plan_state").len(), reads);
        assert_eq!(b.wait(cx, "c"), Some(WaitCause::PlanUnknown));
        b.command(cx, PlanAction::Resume).await;
        assert_eq!(b.controls(), ["pause"]);
        assert!(b.scope(cx).is_none());
        let missing = read(&b.store, cx, |s| s.plan_rights(COORD)).missing();
        assert!(missing.len() >= 3, "{missing:?}");
    }
}

// US27 · T137 : arrêt d’un seul enfant du tour.
mod agent_stop;

// US33 · T162 : séquence de dépendances, conflit, reprise d'assemblage et hôte privé de cette
// fonction, par le store global de l'onglet Mission. Le harness simulé reste celui des autres
// cas : il ne reçoit jamais `harness_plan_assembly` ni `harness_budget_pool`.
mod assembly {
    use std::sync::Arc;

    use gpui_kit::{Entity, TestAppContext};

    use super::*;
    use crate::harness::assembly::{AssemblyHost, RETIRED};
    use crate::review::missions::assembly::double::{Fault, MISSION, Us33Host};
    use crate::review::missions::assembly::{Assemblies, Blocker, CheckState, FlowStatus, Refusal, Uncertainty};

    fn assemblies(cx: &mut TestAppContext, host: Option<Arc<Us33Host>>) -> Entity<Assemblies> {
        let a = cx.update(Assemblies::global);
        a.update(cx, |a, cx| a.set_host(host.map(|h| h as Arc<dyn AssemblyHost>), cx));
        a
    }

    fn status(a: &Entity<Assemblies>, cx: &mut TestAppContext) -> Option<FlowStatus> {
        a.read_with(cx, |a, _| a.flow(MISSION).map(|f| f.status()))
    }

    fn no_retired_rpc(mock: &MockHarness) {
        let sent: Vec<String> = mock.calls().into_iter().map(|(m, _)| m).collect();
        for retired in RETIRED {
            assert!(!sent.iter().any(|m| m == retired), "{retired} envoyé : {sent:?}");
        }
        assert!(!sent.iter().any(|m| m.contains("assembl")), "aucun RPC d'assemblage : {sent:?}");
    }

    // Hôte réel (aucun double) : mode manuel explicite, aucun appel, la mission reste lisible.
    #[gpui_kit::test]
    async fn mission_us33_hote_prive_de_la_fonction_reste_manuel(cx: &mut TestAppContext) {
        let store = connected(cx).await;
        set_workers(cx, true);
        start(&store, cx, "Lance une mission").await.expect("démarrée");
        let mock = mock(cx);
        let a = assemblies(cx, None);
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        assert!(!a.read_with(cx, |a, _| a.host_active()));
        assert_eq!(status(&a, cx), None, "rien n'est lu sans hôte capable");
        for result in [
            a.update(cx, |a, cx| a.refresh(MISSION, cx)),
            a.update(cx, |a, cx| a.assemble(MISSION, cx).map(|_| ())),
            a.update(cx, |a, cx| a.reconcile(MISSION, cx).map(|_| ())),
            a.update(cx, |a, cx| a.admit(MISSION, "c", cx).map(|_| ())),
            a.update(cx, |a, cx| a.retry(MISSION, "b", cx).map(|_| ())),
        ] {
            assert_eq!(result, Err(Refusal::Manual));
        }
        assert_eq!(status(&a, cx), Some(FlowStatus::Manual));
        settle(&store, cx);
        no_retired_rpc(&mock);
        // Un double qui ne sait pas assembler : manuel après un seul appel de lecture.
        let h = Arc::new(Us33Host::compatible().unsupported());
        let a = assemblies(cx, Some(h.clone()));
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        assert_eq!(a.update(cx, |a, cx| a.assemble(MISSION, cx)), Err(Refusal::Manual));
        assert_eq!(status(&a, cx), Some(FlowStatus::Manual));
        assert_eq!(h.calls(), ["snapshot"]);
        no_retired_rpc(&mock);
    }

    // Recette : deux producteurs sur la même ligne, un consommateur. Conflit, nouvelle tentative,
    // copie créée puis réponse coupée, lecture, copie unique, contrôle, départ sur la copie.
    #[gpui_kit::test]
    async fn mission_us33_sequence_conflit_reprise_et_copie_unique(cx: &mut TestAppContext) {
        let store = connected(cx).await;
        let mock = mock(cx);
        let h = Arc::new(Us33Host::conflicting());
        let project = h.project();
        let a = assemblies(cx, Some(h.clone()));
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        assert_eq!(h.count("snapshot"), 1, "lu une fois au premier affichage");
        assert_eq!(status(&a, cx), Some(FlowStatus::Blocked));
        let v1 = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().proposal().unwrap().clone());
        assert!(v1.blockers().iter().any(|b| matches!(b, Blocker::Conflict(c) if c.nodes == ["a", "b"])));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Err(Refusal::Blocked));
        assert_eq!(a.update(cx, |a, cx| a.retry(MISSION, "b", cx)), Ok(2));
        let v2 = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().proposal().unwrap().clone());
        assert_eq!((v2.version(), v2.supersedes()), (2, Some(1)));
        assert_eq!(a.read_with(cx, |a, _| a.flow(MISSION).unwrap().attempts("b").len()), 2);

        h.fault(Fault::LoseAfterCreate);
        assert_eq!(a.update(cx, |a, cx| a.agree(MISSION, v2.version(), v2.digest(), cx)), Ok(true));
        assert_eq!(a.update(cx, |a, cx| a.assemble(MISSION, cx)), Err(Refusal::Uncertain));
        assert_eq!(status(&a, cx), Some(FlowStatus::Uncertain(Uncertainty::Lost)));
        assert_eq!(a.update(cx, |a, cx| a.assemble(MISSION, cx)), Err(Refusal::Uncertain));
        let notice = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().notice().map(str::to_string));
        assert_eq!(notice.as_deref(), Some(Refusal::Uncertain.message().as_str()));
        assert_eq!(a.update(cx, |a, cx| a.reconcile(MISSION, cx)), Ok(true));
        assert_eq!((h.count("materialize"), h.copies()), (1, 1));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Err(Refusal::ChecksMissing(vec!["tests".into()])));
        assert_eq!(a.update(cx, |a, cx| a.run_checks(MISSION, cx)), Ok(true));
        assert!(a.read_with(cx, |a, _| matches!(a.flow(MISSION).unwrap().checks()[0].1, CheckState::Passed(_))));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Ok(true));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Ok(false));
        assert_eq!(status(&a, cx), Some(FlowStatus::Admitted));
        let copy = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().copy().cloned().unwrap());
        assert_eq!(h.starts().iter().map(|(n, d, _)| (n.clone(), d.clone())).collect::<Vec<_>>(), [("c".to_string(), copy.digest.clone())]);
        assert_eq!(h.project(), project);
        settle(&store, cx);
        no_retired_rpc(&mock);
    }

    // Un nouveau résultat pendant la revue rend la proposition caduque : le dépendant reste
    // bloqué, l'ancien contrôle est obsolète, l'accord vu ne vaut plus.
    #[gpui_kit::test]
    async fn mission_us33_nouveau_resultat_bloque_le_dependant(cx: &mut TestAppContext) {
        let _store = connected(cx).await;
        let h = Arc::new(Us33Host::compatible());
        let a = assemblies(cx, Some(h.clone()));
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        let v1 = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().proposal().unwrap().clone());
        a.update(cx, |a, cx| a.agree(MISSION, v1.version(), v1.digest(), cx)).unwrap();
        a.update(cx, |a, cx| a.assemble(MISSION, cx)).unwrap();
        a.update(cx, |a, cx| a.run_checks(MISSION, cx)).unwrap();
        assert_eq!(status(&a, cx), Some(FlowStatus::Verified));
        let mut files = crate::review::missions::assembly::double::compatible_route();
        files.insert("src/route.rs".into(), "pub fn route() -> &'static str { \"/v2\" }\n".into());
        h.push_result("b", crate::harness::assembly::AttemptOutcome::Succeeded, files);
        a.update(cx, |a, cx| a.refresh(MISSION, cx)).unwrap();
        assert_eq!(status(&a, cx), Some(FlowStatus::AwaitingAgreement));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Err(Refusal::NoCopy));
        assert_eq!(a.update(cx, |a, cx| a.agree(MISSION, v1.version(), v1.digest(), cx)), Err(Refusal::ProposalChanged));
        assert!(a.read_with(cx, |a, _| matches!(a.flow(MISSION).unwrap().checks()[0].1, CheckState::Obsolete(_))));
        assert!(h.starts().is_empty());
    }

    // AC-33.2 : B échoue après la vérification (même tentative). Le dépendant reste bloqué ; la
    // nouvelle tentative, d'abord en cours, garde le blocage ; son résultat révise la proposition
    // et C démarre sur la copie vérifiée de ce résultat. Aucun RPC historique.
    #[gpui_kit::test]
    async fn mission_us33_echec_apres_verification_puis_resultat_de_la_reprise(cx: &mut TestAppContext) {
        use crate::harness::assembly::AttemptOutcome;
        use crate::review::missions::assembly::double::compatible_route;
        let store = connected(cx).await;
        let mock = mock(cx);
        let h = Arc::new(Us33Host::compatible());
        let a = assemblies(cx, Some(h.clone()));
        a.update(cx, |a, cx| a.ensure(MISSION, cx));
        let v1 = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().proposal().unwrap().clone());
        a.update(cx, |a, cx| a.agree(MISSION, v1.version(), v1.digest(), cx)).unwrap();
        a.update(cx, |a, cx| a.assemble(MISSION, cx)).unwrap();
        a.update(cx, |a, cx| a.run_checks(MISSION, cx)).unwrap();
        assert_eq!(status(&a, cx), Some(FlowStatus::Verified));

        h.set_outcome("b", AttemptOutcome::Failed { reason: "tests rouges".into() });
        a.update(cx, |a, cx| a.refresh(MISSION, cx)).unwrap();
        assert_eq!(status(&a, cx), Some(FlowStatus::Blocked));
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Err(Refusal::Blocked));
        assert_eq!(a.read_with(cx, |a, _| a.flow(MISSION).unwrap().retryable()), ["b"]);

        h.plan_retry("b", AttemptOutcome::Running, compatible_route());
        assert_eq!(a.update(cx, |a, cx| a.retry(MISSION, "b", cx)), Ok(2));
        assert_eq!(status(&a, cx), Some(FlowStatus::Blocked), "tentative en cours : dépendants bloqués");
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Err(Refusal::Blocked));
        let mut done = compatible_route();
        done.insert("src/route.rs".into(), "pub fn route() -> &'static str { \"/final\" }\n".into());
        h.complete("b", AttemptOutcome::Succeeded, done);
        a.update(cx, |a, cx| a.refresh(MISSION, cx)).unwrap();
        let v3 = a.read_with(cx, |a, _| a.flow(MISSION).unwrap().proposal().unwrap().clone());
        assert_eq!((v3.version(), v3.supersedes()), (3, Some(2)));
        a.update(cx, |a, cx| a.agree(MISSION, v3.version(), v3.digest(), cx)).unwrap();
        a.update(cx, |a, cx| a.assemble(MISSION, cx)).unwrap();
        a.update(cx, |a, cx| a.run_checks(MISSION, cx)).unwrap();
        assert_eq!(a.update(cx, |a, cx| a.admit(MISSION, "c", cx)), Ok(true));
        assert!(h.starts()[0].2["src/route.rs"].contains("/final"));
        assert_eq!((h.copies(), h.starts().len()), (2, 1));
        settle(&store, cx);
        no_retired_rpc(&mock);
    }
}
