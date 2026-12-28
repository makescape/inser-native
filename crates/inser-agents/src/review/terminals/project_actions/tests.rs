//! US20 · T102 : accords versionnés, journal durable, portes des dépendances, idempotence par
//! copie, reprise après fermeture et fermeture sécurisée. Hôte double contrôlé : aucun processus.

use std::cell::RefCell;

use gpui_kit::TestAppContext;
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::*;
use crate::review::test_env::*;

const PROJECT: &str = "/p/projet";
const A: &str = "/p/wt/a";
const B: &str = "/p/wt/b";

fn spec(id: &str, kind: StepKind, trigger: StepTrigger, deps: &[&str], fingerprint: &str) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        label: format!("Action {id}"),
        kind,
        trigger,
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        fingerprint: fingerprint.into(),
        command: vec!["bin/outil".into(), id.into()],
        cwd: ".".into(),
        timeout_secs: 60,
    }
}

fn specs() -> Vec<ActionSpec> {
    vec![
        spec("setup", StepKind::Setup, StepTrigger::Create, &[], "f-setup-1"),
        spec("test", StepKind::Test, StepTrigger::Manual, &["setup"], "f-test-1"),
        spec("cleanup", StepKind::Cleanup, StepTrigger::Close, &[], "f-clean-1"),
    ]
}

fn ok() -> Finish {
    Finish::from_end(EndKind::Exited, Some(0), 120, "fini\n".into(), false)
}

fn failed(code: i32) -> Finish {
    Finish::from_end(EndKind::Exited, Some(code), 80, "erreur\n".into(), false)
}

fn ledger(storage: &Storage, owner: &str) -> ActionLedger {
    ActionLedger::open(storage.clone(), PROJECT, owner).unwrap()
}

fn approve_all(l: &mut ActionLedger, specs: &[ActionSpec]) {
    for s in specs {
        l.approve(s, 1).unwrap();
    }
}

// --- Journal ----------------------------------------------------------------------------------

/// FR-020 · seule la lecture est permise sans accord ; l'accord ne vaut que pour la définition
/// exacte et le projet qui l'a reçu.
#[test]
fn project_actions_approval_is_bound_to_exact_definition_and_project() {
    let storage = Storage::memory();
    let mut l = ledger(&storage, "i1");
    let specs = specs();
    let setup = &specs[0];
    let created = TriggerEvent::created("crea-a");
    assert_eq!(l.check(A, setup, &specs, &created), Err(Blocked::NeedsApproval));
    l.approve(setup, 1).unwrap();
    assert_eq!(l.approval_state(setup), ApprovalState::Approved);
    assert_eq!(l.check(A, setup, &specs, &created), Ok(1));
    // Commande, dossier, déclencheur ou rôle changés : l'accord ne couvre plus.
    for changed in [
        ActionSpec { fingerprint: "f-setup-2".into(), ..setup.clone() },
        ActionSpec { cwd: "web".into(), ..setup.clone() },
        ActionSpec { trigger: StepTrigger::Manual, ..setup.clone() },
        ActionSpec { kind: StepKind::Run, ..setup.clone() },
    ] {
        let list = vec![changed.clone()];
        assert_eq!(l.approval_state(&changed), ApprovalState::Changed);
        assert_eq!(l.check(A, &changed, &list, &TriggerEvent::manual("m")), Err(Blocked::DefinitionChanged));
    }
    // Un autre projet ne voit pas cet accord.
    let other = ActionLedger::open(storage.clone(), "/p/autre", "i1").unwrap();
    assert_eq!(other.check(A, setup, &specs, &created), Err(Blocked::NeedsApproval));
    // L'accord est durable et révocable.
    let again = ledger(&storage, "i2");
    assert_eq!(again.approval_state(setup), ApprovalState::Approved);
    l.revoke("setup").unwrap();
    assert_eq!(l.approval_state(setup), ApprovalState::Missing);
    // Un événement qui ne correspond pas au déclencheur ne lance rien.
    l.approve(setup, 2).unwrap();
    assert_eq!(l.check(A, setup, &specs, &TriggerEvent::closed("x")), Err(Blocked::WrongTrigger));
}

/// Le départ est sur le disque avant le lancement ; si l'écriture échoue, rien ne part.
#[test]
fn project_actions_start_is_journaled_before_launch() {
    let storage = Storage::memory();
    let mut l = ledger(&storage, "i1");
    let specs = specs();
    approve_all(&mut l, &specs);
    let run = l.begin(A, &specs[0], &specs, &TriggerEvent::created("crea-a"), 10).unwrap();
    assert_eq!((run.state, run.attempt, run.owner.as_str()), (RunState::Starting, 1, "i1"));
    let saved = storage.get(&ledger_key(PROJECT)).unwrap();
    assert!(saved.contains(&run.run_id) && saved.contains("\"starting\""), "{saved}");
    storage.set_failing(Some("disque plein"));
    let refused = l.begin(B, &specs[0], &specs, &TriggerEvent::created("crea-b"), 11);
    assert!(matches!(&refused, Err(Blocked::Storage(e)) if e.contains("disque plein")), "{refused:?}");
    storage.set_failing(None);
    assert!(l.runs_of(B).is_empty(), "aucun départ journalisé pour B");
}

/// SC-020 · deux créations simultanées et un événement répété : exactement deux préparations.
#[test]
fn project_actions_repeated_event_runs_once_per_copy() {
    let storage = Storage::memory();
    let (mut w1, mut w2) = (ledger(&storage, "i1"), ledger(&storage, "i1"));
    let specs = specs();
    approve_all(&mut w1, &specs);
    let ea = TriggerEvent::created("crea-a");
    let eb = TriggerEvent::created("crea-b");
    // Deux vues du même journal (deux fenêtres) : la seconde relit sous verrou.
    assert!(w1.begin(A, &specs[0], &specs, &ea, 1).is_ok());
    assert!(w2.begin(B, &specs[0], &specs, &eb, 1).is_ok());
    assert!(matches!(w2.begin(A, &specs[0], &specs, &ea, 2), Err(Blocked::AlreadyHandled { run_id: Some(_) })));
    let a = w1.last_run(A, "setup").unwrap().run_id.clone();
    w1.finish(&a, ok(), 3).unwrap();
    // Même après la fin, l'événement répété ne relance rien.
    assert!(matches!(w1.begin(A, &specs[0], &specs, &ea, 4), Err(Blocked::AlreadyHandled { .. })));
    let file = ledger(&storage, "i1");
    let setups: Vec<_> = file.file().runs.iter().filter(|r| r.action_id == "setup").collect();
    assert_eq!(setups.len(), 2);
    assert_eq!(setups.iter().map(|r| r.copy.as_str()).collect::<HashSet<_>>(), HashSet::from([A, B]));
}

/// AC-20.2 · échec ou définition changée : les dépendants restent bloqués, l'étape en échec se
/// relance, et un échec sur A laisse B utilisable.
#[test]
fn project_actions_dependencies_block_and_failed_step_can_be_retried() {
    let storage = Storage::memory();
    let mut l = ledger(&storage, "i1");
    let specs = specs();
    approve_all(&mut l, &specs);
    let test = &specs[1];
    assert_eq!(l.check(A, test, &specs, &TriggerEvent::manual("m0")), Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::NeverRan }));
    let ra = l.begin(A, &specs[0], &specs, &TriggerEvent::created("ca"), 1).unwrap();
    let rb = l.begin(B, &specs[0], &specs, &TriggerEvent::created("cb"), 1).unwrap();
    assert_eq!(l.check(A, test, &specs, &TriggerEvent::manual("m1")), Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::Running }));
    l.finish(&ra.run_id, failed(2), 2).unwrap();
    l.finish(&rb.run_id, ok(), 2).unwrap();
    assert_eq!(l.check(A, test, &specs, &TriggerEvent::manual("m2")), Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::Failed }));
    assert_eq!(l.check(B, test, &specs, &TriggerEvent::manual("m2")), Ok(1), "B reste utilisable");
    // Relance ciblée de l'étape en échec : nouvelle tentative, puis les dépendants partent.
    let retry = l.begin(A, &specs[0], &specs, &TriggerEvent::manual("m3"), 3).unwrap();
    assert_eq!(retry.attempt, 2);
    l.finish(&retry.run_id, ok(), 4).unwrap();
    assert_eq!(l.check(A, test, &specs, &TriggerEvent::manual("m4")), Ok(1));
    // La préparation change : son accord tombe et ses dépendants sont bloqués.
    let mut next = specs.clone();
    next[0].fingerprint = "f-setup-2".into();
    assert_eq!(l.check(A, &next[0], &next, &TriggerEvent::manual("m5")), Err(Blocked::DefinitionChanged));
    assert_eq!(l.check(A, &next[1], &next, &TriggerEvent::manual("m5")), Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::Changed }));
    let steps = l.steps(A, &next);
    assert_eq!(steps[0].approval, ApprovalState::Changed);
    assert!(steps[1].gate.is_err());
}

/// AC-20.3 · après une fermeture pendant un lancement : le processus connu est retrouvé, sinon
/// marqué à vérifier ; aucune exécution inconnue n'est relancée tant qu'elle n'est pas tranchée.
#[test]
fn project_actions_reopen_finds_or_marks_to_verify_without_restarting() {
    let storage = Storage::memory();
    let mut before = ledger(&storage, "avant");
    let specs = vec![
        spec("serve", StepKind::Run, StepTrigger::Manual, &[], "f-serve"),
        spec("watch", StepKind::Run, StepTrigger::Manual, &[], "f-watch"),
        spec("build", StepKind::Run, StepTrigger::Manual, &[], "f-build"),
    ];
    approve_all(&mut before, &specs);
    let serve = before.begin(A, &specs[0], &specs, &TriggerEvent::manual("1"), 1).unwrap();
    before.mark_running(&serve.run_id, Some(4242), Some(77)).unwrap();
    let watch = before.begin(A, &specs[1], &specs, &TriggerEvent::manual("2"), 1).unwrap();
    before.mark_running(&watch.run_id, Some(4343), Some(88)).unwrap();
    let build = before.begin(A, &specs[2], &specs, &TriggerEvent::manual("3"), 1).unwrap();
    drop(before);

    let mut after = ledger(&storage, "apres");
    let probe = |pid: u32, marker: i64| if (pid, marker) == (4242, 77) { ProbeState::Alive } else { ProbeState::Gone };
    assert_eq!(after.reconcile(&probe).unwrap(), 3);
    let state = |l: &ActionLedger, id: &str| l.file().runs.iter().find(|r| r.run_id == id).unwrap().state;
    assert_eq!(state(&after, &serve.run_id), RunState::Found);
    assert_eq!(state(&after, &watch.run_id), RunState::ToVerify);
    assert_eq!(state(&after, &build.run_id), RunState::ToVerify, "départ non confirmé");
    assert!(matches!(after.check(A, &specs[0], &specs, &TriggerEvent::manual("4")), Err(Blocked::AlreadyRunning { .. })));
    assert!(matches!(after.check(A, &specs[2], &specs, &TriggerEvent::manual("4")), Err(Blocked::NeedsVerification { .. })));
    // Une fin tardive venue de l'ancienne instance ne s'applique pas ici.
    assert!(!after.finish(&serve.run_id, ok(), 5).unwrap());
    // Tranché par l'utilisateur : une nouvelle tentative devient possible.
    assert!(after.acknowledge(&build.run_id, 6).unwrap());
    assert_eq!(after.check(A, &specs[2], &specs, &TriggerEvent::manual("5")), Ok(2));
    // Un retrouvé arrêté sur demande ne bloque plus.
    assert!(after.found_stopped(&serve.run_id, 7).unwrap());
    assert_eq!(after.check(A, &specs[0], &specs, &TriggerEvent::manual("6")), Ok(2));
    // Système sans vérification d'identité : à vérifier, jamais « retrouvé ».
    let mut other = ledger(&storage, "i3");
    let again = other.begin(B, &specs[0], &specs, &TriggerEvent::manual("7"), 8).unwrap();
    other.mark_running(&again.run_id, Some(1), Some(1)).unwrap();
    let mut third = ledger(&storage, "i4");
    third.reconcile(&|_, _| ProbeState::Unknown).unwrap();
    assert_eq!(state(&third, &again.run_id), RunState::ToVerify);
}

/// AC-20.3 · un nettoyage annulé, en échec ou à vérifier garde le dossier ; réussi, il libère.
#[test]
fn project_actions_interrupted_cleanup_keeps_the_folder() {
    let storage = Storage::memory();
    let mut l = ledger(&storage, "i1");
    let specs = specs();
    approve_all(&mut l, &specs);
    // Nettoyage jamais lancé : rien ne retient la copie.
    assert_eq!(l.close_readiness(A, &specs), CloseReadiness::default());
    let clean = l.begin(A, &specs[2], &specs, &TriggerEvent::closed("fermeture-a"), 1).unwrap();
    let running = l.close_readiness(A, &specs);
    assert!(running.keep_folder && running.active == [clean.run_id.clone()]);
    l.finish(&clean.run_id, Finish::from_end(EndKind::Stopped, None, 50, String::new(), false), 2).unwrap();
    let cancelled = l.close_readiness(A, &specs);
    assert!(cancelled.keep_folder && cancelled.cleanup_incomplete == [clean.run_id.clone()], "{cancelled:?}");
    // Rien n'est relancé par l'événement répété ; la relance est un geste manuel.
    assert!(matches!(l.begin(A, &specs[2], &specs, &TriggerEvent::closed("fermeture-a"), 3), Err(Blocked::AlreadyHandled { .. })));
    let again = l.begin(A, &specs[2], &specs, &TriggerEvent::manual("m"), 3).unwrap();
    l.finish(&again.run_id, ok(), 4).unwrap();
    assert!(!l.close_readiness(A, &specs).keep_folder);
    // B n'est pas concerné par A.
    assert!(l.close_readiness(B, &specs).active.is_empty());
}

/// Fin répétée ignorée ; sortie conservée bornée.
#[test]
fn project_actions_finish_is_idempotent_and_bounded() {
    let storage = Storage::memory();
    let mut l = ledger(&storage, "i1");
    let specs = specs();
    approve_all(&mut l, &specs);
    let run = l.begin(A, &specs[0], &specs, &TriggerEvent::manual("m"), 1).unwrap();
    assert!(l.mark_running(&run.run_id, Some(9), Some(9)).unwrap());
    let long = format!("début{}fin", "é".repeat(OUTPUT_KEEP));
    assert!(l.finish(&run.run_id, Finish::from_end(EndKind::Exited, Some(0), 5, long, false), 2).unwrap());
    assert!(!l.finish(&run.run_id, failed(1), 3).unwrap(), "une seule fin");
    let kept = l.last_run(A, "setup").unwrap();
    assert_eq!((kept.state, kept.code, kept.duration_ms), (RunState::Succeeded, Some(0), Some(5)));
    assert!(kept.truncated && kept.output.len() <= OUTPUT_KEEP && kept.output.ends_with("fin"));
    // Historique borné par action et par copie.
    for i in 0..(HISTORY_PER_ACTION + 5) {
        let r = l.begin(A, &specs[0], &specs, &TriggerEvent::manual(format!("h{i}")), 10).unwrap();
        l.finish(&r.run_id, ok(), 11).unwrap();
    }
    assert_eq!(l.runs_of(A).len(), HISTORY_PER_ACTION);
}

/// Un journal abîmé, d'une autre version ou d'un autre projet n'est jamais écrasé ; un journal
/// verrouillé par une autre instance refuse l'écriture.
#[test]
fn project_actions_damaged_foreign_or_locked_log_is_never_overwritten() {
    let storage = Storage::memory();
    let key = ledger_key(PROJECT);
    storage.set(&key, "{abîmé").unwrap();
    assert!(ActionLedger::open(storage.clone(), PROJECT, "i1").is_err());
    storage.set(&key, &json!({"version": 9, "project": PROJECT, "approvals": [], "runs": [], "handled": [], "seq": 0}).to_string()).unwrap();
    assert!(ActionLedger::open(storage.clone(), PROJECT, "i1").unwrap_err().contains("version 9"));
    storage.set(&key, &json!({"version": 1, "project": "/ailleurs", "approvals": [], "runs": [], "handled": [], "seq": 0}).to_string()).unwrap();
    assert!(ActionLedger::open(storage.clone(), PROJECT, "i1").is_err());
    assert!(storage.get(&key).unwrap().contains("/ailleurs"), "rien d'écrasé");

    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(dir.path().join("agents"));
    let mut l = ActionLedger::open(disk.clone(), PROJECT, "i1").unwrap();
    let held = disk.guard(&key).unwrap();
    assert!(l.approve(&specs()[0], 1).unwrap_err().contains("in use elsewhere"));
    drop(held);
    l.approve(&specs()[0], 1).unwrap();
    assert!(std::fs::read_to_string(dir.path().join("agents").join(format!("{key}.json"))).unwrap().contains("f-setup-1"));
}

/// Pas de repli sur le dossier principal : worktree du journal ou session sur place seulement.
#[test]
fn project_actions_session_roots_never_fall_back_to_the_main_folder() {
    let created = |payload: serde_json::Value| JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: "t".into(),
        turn: None,
        kind: "task.created".into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    };
    assert_eq!(
        session_roots(PROJECT, Some(&created(json!({"worktree": A, "inPlace": false})))),
        Ok(SessionRoots { project: PROJECT.into(), copy: A.into(), worktree: true })
    );
    assert_eq!(
        session_roots(PROJECT, Some(&created(json!({"inPlace": true})))),
        Ok(SessionRoots { project: PROJECT.into(), copy: PROJECT.into(), worktree: false })
    );
    for uncertain in [json!({"inPlace": false}), json!({}), json!({"worktree": ""})] {
        assert!(session_roots(PROJECT, Some(&created(uncertain.clone()))).is_err(), "{uncertain}");
    }
    assert!(session_roots(PROJECT, None).is_err());
    assert!(session_roots("", Some(&created(json!({"inPlace": true})))).is_err());
}

#[test]
fn project_actions_creation_stays_with_its_kernel_session() {
    use crate::harness::{Isolation, TaskState, TaskView, core::{HarnessKind, Launched}};
    use crate::store::{AgentsStore, HarnessLink};

    let mut store = AgentsStore::empty();
    store.connected = true;
    store.link = HarnessLink::Ready;
    store.tasks.insert("s".into(), TaskView {
        task_id: "s".into(), repo: PROJECT.into(), engine: "claude".into(), instance: "claude".into(),
        account: None, isolation: Some(Isolation::Kernel), state: TaskState::Running, error: None,
    });
    // Le paquet peut proposer Bash tout en exécutant le Kernel.
    store.harness_launch = Some(Launched { kind: HarnessKind::Kernel, version: None, bash: true, notice: None });
    let generation = store.connection_generation();
    assert!(same_connection(&store, "s", generation));
    assert!(!same_connection(&store, "s", generation + 1));
    assert!(session_open(&store, "s"));
    assert!(!session_ended(&store, "s"));

    // Même numéro de tâche après une bascule, ou une source qui n'a pas encore été relue.
    store.bash = true;
    assert!(!same_connection(&store, "s", generation));
    assert!(!session_open(&store, "s"), "la création Bash ne doit pas activer les actions du Kernel");
    assert!(session_ended(&store, "s"));
    store.bash = false;
    store.harness_launch.as_mut().unwrap().kind = HarnessKind::Bash;
    assert!(!same_connection(&store, "s", generation));
    assert!(!session_open(&store, "s") && session_ended(&store, "s"));
    store.harness_launch = None;
    store.tasks.get_mut("s").unwrap().isolation = Some(Isolation::Bash);
    assert!(!session_open(&store, "s") && session_ended(&store, "s"));

    store.tasks.get_mut("s").unwrap().isolation = Some(Isolation::Native);
    assert!(session_open(&store, "s"), "un moteur natif servi par le Kernel reste admis");
    store.tasks.clear();
    assert!(!session_open(&store, "s") && !session_ended(&store, "s"), "une session absente à la reconnexion reste inconnue");
}

#[test]
fn project_actions_messages_in_english_and_french() {
    let blocked = Blocked::Dependency { id: "setup".into(), reason: DepReason::Failed };
    assert_eq!(blocked.message(), "Blocked: “setup” did not succeed. Retry it first.");
    assert_eq!(RunState::ToVerify.label(), "To verify");
    with_language(Language::French, || {
        assert_eq!(blocked.message(), "« setup » a échoué. Relance-la d’abord.");
        assert_eq!(RunState::ToVerify.label(), "À vérifier");
        assert_eq!(StepKind::Cleanup.label(), "Nettoyage");
        assert_eq!(Blocked::DefinitionChanged.message(), "La définition a changé depuis ton accord. Relis-la.");
        assert_eq!(Blocked::NeedsApproval.message(), "Relis cette définition et approuve-la avant de lancer l’action.");
    });
}

#[test]
fn project_actions_start_order_puts_dependencies_first() {
    let list = vec![
        spec("c", StepKind::Test, StepTrigger::Create, &["b"], "c"),
        spec("b", StepKind::Setup, StepTrigger::Create, &["a"], "b"),
        spec("a", StepKind::Setup, StepTrigger::Create, &[], "a"),
    ];
    let order: Vec<&str> = start_order(&list).iter().map(|s| s.id.as_str()).collect();
    assert_eq!(order, ["a", "b", "c"]);
}

// --- Store et hôte double ---------------------------------------------------------------------

#[derive(Default)]
struct FakeState {
    specs: HashMap<String, Vec<ActionSpec>>,
    starts: Vec<LaunchRequest>,
    /// Le journal relu au moment de chaque départ (preuve de l'écriture préalable).
    journal_at_start: Vec<String>,
    senders: HashMap<String, mpsc::UnboundedSender<HostEvent>>,
    stops: Vec<String>,
    refuse_next: Option<String>,
}

#[derive(Clone, Default)]
struct FakeHost(Rc<RefCell<FakeState>>);

impl FakeHost {
    fn finish(&self, run_id: &str, finish: Finish) {
        let tx = self.0.borrow().senders.get(run_id).cloned().expect("exécution connue");
        tx.unbounded_send(HostEvent::Output("sortie\n".into())).unwrap();
        tx.unbounded_send(HostEvent::Finished(finish)).unwrap();
    }

    fn started_for(&self, copy: &str, action: &str) -> Vec<String> {
        self.0.borrow().starts.iter().filter(|s| s.copy == copy && s.action_id == action).map(|s| s.run_id.clone()).collect()
    }
}

impl ActionHost for FakeHost {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let specs = self.0.borrow().specs.get(&copy).cloned();
        Box::pin(futures::future::ready(
            specs.map(|specs| Loaded { project, copy, specs, absent: false, error: None }).ok_or_else(|| "copie inconnue".to_string()),
        ))
    }

    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        let mut s = self.0.borrow_mut();
        if let Some(reason) = s.refuse_next.take() {
            return Box::pin(futures::future::ready(Err(reason)));
        }
        s.journal_at_start.push(crate::persist::storage(cx).get(&ledger_key(PROJECT)).unwrap_or_default());
        let n = s.starts.len() as u32;
        s.senders.insert(launch.run_id.clone(), events);
        s.starts.push(launch);
        Box::pin(futures::future::ready(Ok(Started { pid: Some(100 + n), marker: Some(1000 + i64::from(n)) })))
    }

    fn stop(&self, run_id: &str) -> bool {
        self.0.borrow_mut().stops.push(run_id.into());
        let tx = self.0.borrow().senders.get(run_id).cloned();
        match tx {
            Some(tx) => tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Stopped, None, 10, String::new(), false))).is_ok(),
            None => false,
        }
    }

    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Gone
    }

    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err("non détenu".into())
    }
}

fn roots(copy: &str) -> SessionRoots {
    SessionRoots { project: PROJECT.into(), copy: copy.into(), worktree: true }
}

async fn open(pa: &Entity<ProjectActions>, task: &str, copy: &str, cx: &mut TestAppContext) {
    let t = pa.update(cx, |p, cx| p.open(task, roots(copy), cx));
    wait(t, cx).await.unwrap();
}

/// SC-020 de bout en bout sur le store : deux créations simultanées et un événement répété
/// donnent exactement deux préparations ; un échec sur A laisse B utilisable ; une nouvelle
/// définition demande un nouvel accord, sans départ.
#[gpui_kit::test]
async fn project_actions_two_copies_repeated_creation_and_new_definition(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let host = FakeHost::default();
    host.0.borrow_mut().specs.insert(A.into(), specs());
    host.0.borrow_mut().specs.insert(B.into(), specs());
    let pa = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    open(&pa, "ta", A, cx).await;
    open(&pa, "tb", B, cx).await;

    // Sans accord : lecture seule, aucun départ.
    let r = pa.update(cx, |p, cx| p.trigger("ta", TriggerEvent::created("crea-sans-accord"), cx));
    assert!(r.iter().all(|(_, r)| matches!(r, Err(Blocked::NeedsApproval))), "{r:?}");
    assert!(host.0.borrow().starts.is_empty());

    pa.update(cx, |p, cx| {
        for id in ["setup", "test", "cleanup"] {
            p.approve("ta", id, cx).unwrap();
        }
    });
    pa.update(cx, |p, cx| {
        p.trigger("ta", TriggerEvent::created("crea-a"), cx);
        p.trigger("tb", TriggerEvent::created("crea-b"), cx);
        p.trigger("ta", TriggerEvent::created("crea-a"), cx);
    });
    settle(cx);
    assert_eq!(host.0.borrow().starts.len(), 2, "exactement deux préparations");
    assert!(host.0.borrow().journal_at_start.iter().all(|j| j.contains("\"starting\"")), "départ journalisé avant lancement");
    let (sa, sb) = (host.started_for(A, "setup")[0].clone(), host.started_for(B, "setup")[0].clone());
    assert_eq!(pa.read_with(cx, |p, _| p.copies["ta"].ledger.last_run(A, "setup").map(|r| (r.state, r.pid))), Some((RunState::Running, Some(100))));

    host.finish(&sa, failed(3));
    host.finish(&sb, ok());
    settle(cx);
    // A en échec : les tests de A restent bloqués, ceux de B partent.
    let blocked = pa.update(cx, |p, cx| p.run("ta", "test", cx));
    assert_eq!(blocked, Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::Failed }));
    assert!(pa.update(cx, |p, cx| p.run("tb", "test", cx)).is_ok());
    // Relance ciblée de la préparation de A.
    assert!(pa.update(cx, |p, cx| p.run("ta", "setup", cx)).is_ok());
    settle(cx);
    assert_eq!(host.started_for(A, "setup").len(), 2);
    assert_eq!(host.started_for(B, "setup").len(), 1);
    let steps = pa.read_with(cx, |p, _| p.steps("ta"));
    assert_eq!(steps[0].last.as_ref().map(|r| r.attempt), Some(2));

    // La définition change dans A : nouvel accord requis, aucun départ.
    let mut next = specs();
    next[0].fingerprint = "f-setup-2".into();
    next[0].command.push("--en-plus".into());
    host.0.borrow_mut().specs.insert(A.into(), next);
    let ra = host.started_for(A, "setup")[1].clone();
    host.finish(&ra, ok());
    settle(cx);
    open(&pa, "ta", A, cx).await;
    let starts = host.0.borrow().starts.len();
    assert_eq!(pa.update(cx, |p, cx| p.run("ta", "setup", cx)), Err(Blocked::DefinitionChanged));
    assert!(matches!(pa.update(cx, |p, cx| p.run("ta", "test", cx)), Err(Blocked::Dependency { reason: DepReason::Changed, .. })));
    assert_eq!(host.0.borrow().starts.len(), starts);
    assert_eq!(pa.read_with(cx, |p, _| p.copies["ta"].notice.clone()), Some(Blocked::Dependency { id: "setup".into(), reason: DepReason::Changed }.message()));
}

/// Un refus juste avant le départ est certain : l'étape n'a pas tourné et se relance.
#[gpui_kit::test]
async fn project_actions_refused_start_is_recorded_and_retryable(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let host = FakeHost::default();
    host.0.borrow_mut().specs.insert(A.into(), specs());
    let pa = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    open(&pa, "ta", A, cx).await;
    pa.update(cx, |p, cx| p.approve("ta", "setup", cx)).unwrap();
    host.0.borrow_mut().refuse_next = Some("L’action « setup » a changé depuis son accord.".into());
    assert!(pa.update(cx, |p, cx| p.run("ta", "setup", cx)).is_ok());
    settle(cx);
    let last = pa.read_with(cx, |p, _| p.copies["ta"].ledger.last_run(A, "setup").cloned()).unwrap();
    assert_eq!(last.state, RunState::Refused);
    assert!(pa.read_with(cx, |p, _| p.copies["ta"].notice.clone()).unwrap().contains("changé"));
    assert!(host.0.borrow().starts.is_empty());
    assert!(pa.update(cx, |p, cx| p.run("ta", "setup", cx)).is_ok());
    settle(cx);
    assert_eq!(host.0.borrow().starts.len(), 1);
}

/// Fermeture sécurisée : seuls les enfants détenus de cette copie sont arrêtés ; un nettoyage
/// annulé garde le dossier ; l'autre copie continue.
#[gpui_kit::test]
async fn project_actions_close_stops_only_owned_runs_of_the_copy(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let host = FakeHost::default();
    let mut list = specs();
    list.push(spec("serve", StepKind::Run, StepTrigger::Manual, &[], "f-serve"));
    host.0.borrow_mut().specs.insert(A.into(), list.clone());
    host.0.borrow_mut().specs.insert(B.into(), list);
    let pa = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    open(&pa, "ta", A, cx).await;
    open(&pa, "tb", B, cx).await;
    pa.update(cx, |p, cx| {
        for id in ["cleanup", "serve"] {
            p.approve("ta", id, cx).unwrap();
        }
    });
    pa.update(cx, |p, cx| {
        p.run("ta", "serve", cx).unwrap();
        p.run("tb", "serve", cx).unwrap();
        p.trigger("ta", TriggerEvent::closed("fermeture-a"), cx);
    });
    settle(cx);
    assert_eq!(host.0.borrow().starts.len(), 3);
    let t = pa.update(cx, |p, cx| p.close("ta", 1000, cx));
    let readiness = wait(t, cx).await.unwrap();
    let stops = host.0.borrow().stops.clone();
    assert_eq!(stops.len(), 2, "serve et cleanup de A seulement : {stops:?}");
    assert!(stops.iter().all(|s| host.started_for(A, "serve").contains(s) || host.started_for(A, "cleanup").contains(s)));
    assert!(readiness.keep_folder && readiness.cleanup_incomplete.len() == 1 && readiness.active.is_empty(), "{readiness:?}");
    let b = pa.read_with(cx, |p, _| p.copies["tb"].ledger.last_run(B, "serve").map(|r| r.state));
    assert_eq!(b, Some(RunState::Running), "B continue");
    // Une exécution d'une autre copie ne s'arrête pas depuis A.
    let rb = host.started_for(B, "serve")[0].clone();
    assert!(pa.update(cx, |p, cx| p.stop("ta", &rb, cx)).is_err());
}

/// Après réouverture par une autre instance : rien ne repart seul, l'exécution inconnue est à
/// vérifier et bloque sa relance.
#[gpui_kit::test]
async fn project_actions_reopen_after_close_marks_unknown_runs(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let host = FakeHost::default();
    host.0.borrow_mut().specs.insert(A.into(), specs());
    let first = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    first.update(cx, |p, _| p.set_owner("premiere"));
    open(&first, "ta", A, cx).await;
    first.update(cx, |p, cx| p.approve("ta", "setup", cx)).unwrap();
    first.update(cx, |p, cx| p.trigger("ta", TriggerEvent::created("crea-a"), cx));
    settle(cx);
    assert_eq!(host.0.borrow().starts.len(), 1);
    // Fermeture brutale : la seconde instance rouvre.
    let second = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    open(&second, "ta", A, cx).await;
    let last = second.read_with(cx, |p, _| p.copies["ta"].ledger.last_run(A, "setup").cloned()).unwrap();
    assert_eq!(last.state, RunState::ToVerify);
    let r = second.update(cx, |p, cx| p.trigger("ta", TriggerEvent::created("crea-a"), cx));
    assert!(r.is_empty(), "{r:?}");
    assert!(matches!(second.update(cx, |p, cx| p.run("ta", "setup", cx)), Err(Blocked::NeedsVerification { .. })));
    assert_eq!(host.0.borrow().starts.len(), 1, "aucune exécution inconnue redoublée");
    second.update(cx, |p, cx| p.acknowledge("ta", &last.run_id, cx)).unwrap();
    assert!(second.update(cx, |p, cx| p.run("ta", "setup", cx)).is_ok());
}

/// U53-D01 · Événements en attente et exécutions parties depuis.
#[path = "pending_tests.rs"]
mod pending;
