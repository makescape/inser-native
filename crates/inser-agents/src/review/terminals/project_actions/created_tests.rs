//! US20 · Raccord 3 : la création confirmée d'une session en worktree déclenche, une fois, les
//! actions approuvées « à la création » de sa copie. Harness simulé, hôte d'actions double :
//! aucun processus, aucun dossier réel.

use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::TestAppContext;
use serde_json::json;

use super::*;
use crate::harness::{PermissionMode, Placement};
use crate::review::test_env::*;
use crate::store::{AgentsStore, NewTask};

const REPO: &str = "C:/Projets/inser";
/// Identité canonique rendue par l'hôte double, quelle que soit la copie.
const PROJECT: &str = "/canonique/inser";

fn spec(id: &str, kind: StepKind, trigger: StepTrigger) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        label: format!("Action {id}"),
        kind,
        trigger,
        depends_on: vec![],
        fingerprint: format!("f-{id}"),
        command: vec!["bin/outil".into(), id.into()],
        cwd: ".".into(),
        timeout_secs: 60,
    }
}

/// Deux actions à la création (dont une jamais approuvée dans les tests) et une manuelle.
fn definitions() -> Vec<ActionSpec> {
    vec![
        spec("setup", StepKind::Setup, StepTrigger::Create),
        spec("lint", StepKind::Test, StepTrigger::Create),
        spec("serve", StepKind::Run, StepTrigger::Manual),
    ]
}

/// U53-E03 · Crochet appelé à chaque départ accepté par l'hôte double.
type OnStart = Rc<dyn Fn(&LaunchRequest, &App)>;

#[derive(Default)]
struct State {
    absent: bool,
    refuse: Option<String>,
    /// Vrai : un processus retrouvé après réouverture est vivant (même identité).
    alive: bool,
    /// U53-E02 · Définitions imposées à la place de [`definitions`].
    specs: Option<Vec<ActionSpec>>,
    /// U53-E02 · Arrêts demandés à l'hôte, par exécution.
    stops: Vec<String>,
    /// U53-E03 · Appelé à chaque départ accepté (une autre instance agit pendant ce départ).
    on_start: Option<OnStart>,
    loads: Vec<String>,
    starts: Vec<LaunchRequest>,
    senders: Vec<mpsc::UnboundedSender<HostEvent>>,
}

#[derive(Clone, Default)]
struct Host(Rc<RefCell<State>>);

impl Host {
    fn starts(&self) -> Vec<LaunchRequest> {
        self.0.borrow().starts.clone()
    }
    fn loads(&self) -> usize {
        self.0.borrow().loads.len()
    }
}

impl ActionHost for Host {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let mut s = self.0.borrow_mut();
        s.loads.push(copy.clone());
        // Identité canonique : le dossier du projet lui-même (session sur place) aussi.
        let copy = if copy == project { PROJECT.to_string() } else { copy };
        let (specs, absent) = if s.absent { (vec![], true) } else { (s.specs.clone().unwrap_or_else(definitions), false) };
        Box::pin(futures::future::ready(Ok(Loaded { project: PROJECT.into(), copy, specs, absent, error: None })))
    }
    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        let hook = {
            let mut s = self.0.borrow_mut();
            if let Some(reason) = s.refuse.clone() {
                return Box::pin(futures::future::ready(Err(reason)));
            }
            s.starts.push(launch.clone());
            s.senders.push(events);
            s.on_start.clone()
        };
        if let Some(hook) = hook {
            hook(&launch, cx);
        }
        Box::pin(futures::future::ready(Ok(Started { pid: Some(4100), marker: Some(1) })))
    }
    /// Seul un enfant lancé par cet hôte s'arrête : sa fin « arrêtée » est rapportée.
    fn stop(&self, run_id: &str) -> bool {
        let mut s = self.0.borrow_mut();
        s.stops.push(run_id.into());
        let Some(at) = s.starts.iter().position(|l| l.run_id == run_id) else { return false };
        s.senders[at].unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Stopped, None, 10, String::new(), false))).is_ok()
    }
    fn probe(&self, _: u32, _: i64) -> ProbeState {
        if self.0.borrow().alive { ProbeState::Alive } else { ProbeState::Gone }
    }
    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err("non détenu".into())
    }
}

pub(crate) fn install_available_host(cx: &mut TestAppContext) -> impl Fn() -> usize + use<> {
    let host = Host::default();
    install_actions(cx, &host);
    move || host.loads()
}

fn install_actions(cx: &mut TestAppContext, host: &Host) -> Entity<ProjectActions> {
    let actions = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    cx.update(|cx| ProjectActions::set_global(cx, actions.clone()));
    actions
}

/// Accords donnés auparavant pour ce projet (une autre copie, une autre fenêtre).
fn approve(cx: &mut TestAppContext, ids: &[&str]) {
    cx.update(|cx| {
        let mut ledger = ActionLedger::open(storage(cx), PROJECT, "accord").unwrap();
        for s in definitions().iter().filter(|s| ids.contains(&s.id.as_str())) {
            ledger.approve(s, 1).unwrap();
        }
    });
}

fn new_task(placement: Placement) -> NewTask {
    NewTask {
        repo: Some(REPO.into()),
        engine: "claude".into(),
        placement: Some(placement),
        mode: Some(PermissionMode::Auto),
        consigne: "Premier tour.".into(),
        ..Default::default()
    }
}

fn generation(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> u64 {
    read(store, cx, |s| s.connection_generation())
}

fn last(actions: &Entity<ProjectActions>, id: &str, action: &str, cx: &mut TestAppContext) -> Option<RunRecord> {
    actions.read_with(cx, |a, _| a.steps(id).into_iter().find(|s| s.spec.id == action).and_then(|s| s.last))
}

/// Création confirmée : un seul départ, celui de l'action approuvée « à la création », dans le
/// worktree inscrit au journal, avec la clé stable `<tâche>:created`. L'action « à la création »
/// non approuvée et l'action manuelle approuvée ne partent pas.
#[gpui_kit::test]
async fn project_actions_created_session_starts_approved_create_actions_once(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup", "serve"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;

    let starts = host.starts();
    assert_eq!(starts.len(), 1, "un seul départ : {starts:?}");
    assert_eq!(starts[0].action_id, "setup");
    assert!(starts[0].copy.contains("worktrees") && starts[0].copy.ends_with(&id), "copie du journal : {}", starts[0].copy);
    let run = last(&actions, &id, "setup", cx).expect("départ journalisé");
    assert_eq!((run.trigger, run.event.as_str(), run.state), (StepTrigger::Create, created_event_key(&id).as_str(), RunState::Running));
    assert_eq!(created_event_key(&id), format!("{id}:created"));
    assert_eq!(last(&actions, &id, "lint", cx), None, "non approuvée : aucun départ");
    assert_eq!(last(&actions, &id, "serve", cx), None, "manuelle : aucun départ");
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Ready));
}

/// Rien n'est approuvé : la copie est lue (le panneau peut proposer l'accord), rien ne part.
#[gpui_kit::test]
async fn project_actions_created_session_without_approval_starts_nothing(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.loads(), 1, "la copie est lue");
    assert!(host.starts().is_empty());
    let steps = actions.read_with(cx, |a, _| a.steps(&id));
    assert!(steps.iter().all(|s| s.approval == ApprovalState::Missing && s.last.is_none()), "{steps:?}");
}

/// Reconnexion, relecture du journal, nouvel appel et nouvelle fenêtre sur le même stockage :
/// aucun nouveau départ.
#[gpui_kit::test]
async fn project_actions_created_trigger_is_not_replayed(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.starts().len(), 1);

    // Reconnexion : la session est relue du harness, son `task.created` aussi.
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    let t = act(&store, cx, |s, cx| s.load_transcript(&id, true, cx));
    wait(t, cx).await;
    assert!(read(&store, cx, |s| s.tasks.contains_key(&id)), "session relue");
    assert_eq!(host.starts().len(), 1, "la reconnexion ne relance rien");

    // Même création signalée de nouveau, connexion courante. U53-E04 : dans cette instance, la
    // reconnexion l'a invalidée pour de bon ; rien n'est relu ni lancé.
    let generation = generation(&store, cx);
    let pending = CreatedOutcome::Triggered(vec![("lint".to_string(), Err(Blocked::NeedsApproval))]);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    assert_eq!(wait(t, cx).await, CreatedOutcome::Skipped(closed_meanwhile()), "invalidée par la reconnexion");
    assert_eq!(host.starts().len(), 1);

    // Une autre fenêtre (autre instance, même stockage) : l'événement est durablement traité.
    let other = install_actions(cx, &host);
    let t = other.update(cx, |a, cx| a.session_created(&id, generation, cx));
    assert_eq!(wait(t, cx).await, pending);
    assert_eq!(host.starts().len(), 1, "aucun départ redoublé");
}

/// Création refusée, réponse perdue (le harness a pourtant journalisé `task.created`) ou réponse
/// d'une connexion précédente : aucun départ, la copie n'est même pas lue.
#[gpui_kit::test]
async fn project_actions_refused_lost_or_stale_creation_starts_nothing(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup", "lint"]);
    connected(&store, cx).await;
    let m = mock(cx);

    // Refusée par le harness.
    m.set_override("harness_start", Some(Arc::new(|_, _| Box::pin(async { Err("Démarrage refusé par le harness.".to_string()) }))));
    let t = act(&store, cx, |s, cx| s.start_task(new_task(Placement::Worktree), cx));
    assert_eq!(wait(t, cx).await, None);

    // Perdue : le harness a démarré la session, la réponse n'arrive pas.
    wrap(&m, "harness_start", |_| {}, |_| Err("The harness did not respond to harness_start.".into()));
    let (lost, t) = act(&store, cx, |s, cx| s.begin_task(new_task(Placement::Worktree), cx));
    assert_eq!(wait(t, cx).await, None);
    let journaled = m.real_call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": lost }));
    let journaled = journaled.await.unwrap();
    assert_eq!(journaled.as_array().map(Vec::len), Some(1), "task.created journalisé malgré la réponse perdue");

    // D'une connexion précédente : la réponse arrive après une reconnexion.
    let (release, response) = futures::channel::oneshot::channel::<()>();
    let response = std::sync::Mutex::new(Some(response));
    m.set_override("harness_start", Some(Arc::new(move |params, m| {
        let response = response.lock().unwrap().take();
        let real = m.real_call("harness_start", params);
        Box::pin(async move {
            if let Some(response) = response {
                let _ = response.await;
            }
            real.await
        })
    })));
    let (stale, t) = act(&store, cx, |s, cx| s.begin_task(new_task(Placement::Worktree), cx));
    settle(cx);
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    release.send(()).unwrap();
    assert_eq!(wait(t, cx).await, None, "réponse d'une autre connexion");
    m.set_override("harness_start", None);

    assert!(host.starts().is_empty(), "{:?}", host.starts());
    assert_eq!(host.loads(), 0, "aucune copie lue");
    actions.read_with(cx, |a, _| {
        for id in [&lost, &stale] {
            assert!(!a.panels.contains_key(id.as_str()) && !a.copies.contains_key(id.as_str()), "{id}");
        }
    });

    // Une création signalée avec la génération d'une connexion abandonnée ne fait rien non plus.
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let starts = host.starts();
    assert_eq!(starts.iter().map(|s| s.action_id.as_str()).collect::<Vec<_>>(), ["setup", "lint"], "les deux approuvées");
    assert!(starts.iter().all(|s| s.copy.ends_with(&id)), "{starts:?}");
    let old = generation(&store, cx) - 1;
    let fresh = install_actions(cx, &host);
    let t = fresh.update(cx, |a, cx| a.session_created(&id, old, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert!(!fresh.read_with(cx, |a, _| a.panels.contains_key(&id)));
}

/// Le départ est refusé juste avant le lancement : la session est bien démarrée, l'exécution
/// est journalisée « non lancée » et le motif est visible dans le panneau.
#[gpui_kit::test]
async fn project_actions_created_start_failure_keeps_the_session_and_shows_why(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().refuse = Some("Le programme « bin/outil » est introuvable dans la copie.".into());
    let actions = install_actions(cx, &host);
    approve(cx, &["setup"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;

    assert!(read(&store, cx, |s| s.tasks.get(&id).is_some_and(|t| t.state != crate::harness::TaskState::Starting)), "session démarrée");
    let run = last(&actions, &id, "setup", cx).expect("départ journalisé");
    assert_eq!(run.state, RunState::Refused);
    assert!(run.note.as_deref().is_some_and(|n| n.contains("introuvable")), "{:?}", run.note);
    let notice = actions.read_with(cx, |a, _| a.copies.get(&id).and_then(|c| c.notice.clone()));
    assert!(notice.as_deref().is_some_and(|n| n.contains("introuvable")), "motif visible : {notice:?}");
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Ready));
    assert!(host.starts().is_empty());
}

/// Sans hôte réel (harness simulé), sans store d'actions, sans définition, ou sur une session
/// sur place : rien ne part, et rien n'est monté pour rien.
#[gpui_kit::test]
async fn project_actions_created_trigger_needs_host_definition_and_worktree(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    // Aucun store d'actions dans la fenêtre : la création n'en crée pas.
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(cx.update(|cx| ProjectActions::try_global(cx)).is_none());

    // Hôte indisponible : rien n'est lu ni affiché.
    let unavailable = cx.new(|_| ProjectActions::new(Rc::new(UnavailableHost)));
    cx.update(|cx| ProjectActions::set_global(cx, unavailable.clone()));
    let other = session(&store, cx, REPO, Placement::Worktree).await;
    unavailable.read_with(cx, |a, _| assert!(a.panels.is_empty() && a.copies.is_empty(), "{:?}", a.panels));
    let generation = generation(&store, cx);
    let t = unavailable.update(cx, |a, cx| a.session_created(&other, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));

    // Pas de `.inser/actions.json` : la copie est lue, rien ne part, aucune erreur.
    let host = Host::default();
    host.0.borrow_mut().absent = true;
    let actions = install_actions(cx, &host);
    approve(cx, &["setup"]);
    let absent = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.loads(), 1);
    assert!(host.starts().is_empty());
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&absent).cloned()), Some(PanelState::Ready));

    // Session sur place (dossier sans dépôt, aucune copie créée) : rien, même approuvé.
    host.0.borrow_mut().absent = false;
    let in_place = session(&store, cx, "C:/Dossiers/notes", Placement::Folder).await;
    assert_eq!(read(&store, cx, |s| s.meta.get(&in_place).and_then(|m| m.placement)), Some(Placement::Folder));
    assert_eq!(host.loads(), 1, "la session sur place n'est pas lue");
    assert!(host.starts().is_empty());
    assert!(!actions.read_with(cx, |a, _| a.panels.contains_key(&in_place)));
    let _ = id;
}

/// Un chat latéral en worktree n'est pas une copie de travail à préparer : aucun départ, sa copie
/// n'est même pas lue, y compris si la création est signalée directement.
#[gpui_kit::test]
async fn project_actions_side_chat_in_worktree_starts_nothing(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup"]);
    let main = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.starts().len(), 1, "la session principale prépare sa copie");
    let loads = host.loads();

    let t = act(&store, cx, |s, cx| s.start_task(NewTask { side_of: Some(main.clone()), ..new_task(Placement::Worktree) }, cx));
    let side = wait(t, cx).await.expect("chat latéral démarré");
    assert!(read(&store, cx, |s| crate::catalog::is_side(&s.catalog, &side)), "marqué chat latéral");
    assert_eq!(read(&store, cx, |s| s.meta.get(&side).and_then(|m| m.placement)), Some(Placement::Worktree));
    assert_eq!(host.starts().len(), 1, "aucun départ pour le chat latéral : {:?}", host.starts());
    assert_eq!(host.loads(), loads, "sa copie n'est pas lue");
    assert!(!actions.read_with(cx, |a, _| a.panels.contains_key(&side)));

    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&side, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert_eq!(host.starts().len(), 1);
    assert_eq!(host.loads(), loads);
}

/// Racines d'une création : seulement le worktree inscrit pour cette tâche ; jamais une
/// session sur place, un travailleur, une autre tâche ou un journal incertain.
#[test]
fn project_actions_created_roots_are_strict() {
    let event = |task: &str, payload: serde_json::Value| JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: task.into(),
        turn: None,
        kind: "task.created".into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    };
    let ok = created_roots("desk-a", REPO, Some(&event("desk-a", json!({ "worktree": "/wt/desk-a", "inPlace": false }))));
    assert_eq!(ok, Ok(SessionRoots { project: REPO.into(), copy: "/wt/desk-a".into(), worktree: true }));
    for (task, payload) in [
        ("desk-a", json!({ "inPlace": true })),
        ("desk-a", json!({ "inPlace": false })),
        ("desk-a", json!({ "worktree": "/wt/desk-a-w1", "worker": { "coordinator": "desk-a" } })),
        ("desk-b", json!({ "worktree": "/wt/desk-b" })),
    ] {
        assert!(created_roots("desk-a", REPO, Some(&event(task, payload.clone()))).is_err(), "{task} {payload}");
    }
    assert!(created_roots("desk-a", REPO, None).is_err());
    assert!(created_roots("desk-a", "", Some(&event("desk-a", json!({ "worktree": "/wt/desk-a" })))).is_err());
}

/// US53 · « Aucune tentative enregistrée pour cette copie ».
#[path = "no_attempt_tests.rs"]
mod no_attempt;

/// U53-D01 · Une action « à la création » présente à la création sans accord, approuvée ensuite
/// puis lancée à la main dans l'instance qui a créé la session, part une seule fois, à la main.
/// L'événement de création resté en attente ne la relance pas à la fin de l'exécution manuelle,
/// ni quand la préparation déjà partie se termine.
#[gpui_kit::test]
async fn project_actions_create_action_approved_later_and_run_by_hand_starts_once(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let lint_starts = |host: &Host| host.starts().iter().filter(|s| s.action_id == "lint").count();
    assert_eq!(host.starts().len(), 1, "seule « setup » part à la création");
    assert_eq!(lint_starts(&host), 0);

    actions.update(cx, |a, cx| a.approve(&id, "lint", cx)).unwrap();
    assert!(actions.update(cx, |a, cx| a.run(&id, "lint", cx)).is_ok());
    settle(cx);
    assert_eq!(lint_starts(&host), 1);
    // Fin de l'exécution manuelle de « lint », puis de « setup » : chaque fin fait avancer
    // l'événement de création encore en attente.
    for action in ["lint", "setup"] {
        let at = host.starts().iter().rposition(|s| s.action_id == action).unwrap();
        let tx = host.0.borrow().senders[at].clone();
        tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(0), 10, "ok\n".into(), false))).unwrap();
        settle(cx);
    }
    let triggers: Vec<StepTrigger> =
        actions.read_with(cx, |a, _| a.copies[&id].ledger.runs_of(&a.copies[&id].copy).iter().filter(|r| r.action_id == "lint").map(|r| r.trigger).collect());
    assert_eq!((lint_starts(&host), triggers), (1, vec![StepTrigger::Manual]), "un seul départ, à la main");
    assert_eq!(host.starts().len(), 2);
}

/// U53-E01 · Forme réelle des `task.created` (Kernel 0.6.1 et 0.6.8).
#[path = "real_kernel_tests.rs"]
mod real_kernel;
