//! US53 · AC-53.2 : une action « à la création » approuvée sans aucune tentative journalisée pour
//! la copie le dit sur sa ligne, à la place du statut de dernière exécution, avec le bouton
//! ordinaire. État lu à l'ouverture, jamais relu ensuite ; au clic sur cette ligne, le journal
//! est lu sur le disque sans rien adopter. Vue réelle rendue dans l'onglet Terminal (fenêtre de
//! test), harness simulé, vraie session en worktree du mock, hôte d'actions double (aucun
//! processus), stockage en mémoire partagé par deux instances d'Inser du même profil. Anglais
//! puis français.

use std::cell::RefCell;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, PermissionMode, Placement, set_harness_client};
use inser_agents::persist::{Storage, set_storage, storage};
use inser_agents::review::terminals::project_actions::{ActionLedger, ledger_key};
use inser_agents::store::{AgentsStore, NewTask};
use inser_core::i18n::{Language, with_language};

use super::*;
use crate::review::task_terminal::TaskTerminal;

/// Identité canonique rendue par l'hôte double, quelle que soit la copie.
const PROJECT: &str = "/canonique/projet";
/// Un dépôt connu du harness simulé : ses sessions en worktree ont une vraie copie neuve.
const REPO: &str = "C:/Projets/inser";
const EN: &str = "No attempt recorded for this copy";
const FR: &str = "Aucune tentative enregistrée pour cette copie";
const ELSEWHERE_EN: &str = "Attempt already recorded by another Inser window";
const ELSEWHERE_FR: &str = "Tentative déjà enregistrée par une autre fenêtre d’Inser";
const AGAIN_EN: &str = "Another Inser window already recorded an attempt. Nothing was started now. Click Run again to start it anyway.";
const AGAIN_FR: &str = "Une autre fenêtre d’Inser a déjà enregistré une tentative. Rien n’est parti maintenant. Un nouveau clic sur Lancer la lance quand même.";

fn spec(id: &str, trigger: StepTrigger, version: u32) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        label: format!("Action {id}"),
        kind: if trigger == StepTrigger::Create { StepKind::Setup } else { StepKind::Run },
        trigger,
        depends_on: vec![],
        fingerprint: format!("f-{id}-{version}"),
        command: vec!["bin/outil".into(), id.into()],
        cwd: ".".into(),
        timeout_secs: 60,
    }
}

struct State {
    version: u32,
    /// U53-E03 · Ajoute `lint`, à la création, qui dépend de `setup`.
    chain: bool,
    refuse: Option<String>,
    loads: usize,
    starts: Vec<LaunchRequest>,
    senders: Vec<UnboundedSender<HostEvent>>,
}

/// Hôte double partagé par les deux instances : définitions `setup` (à la création) et `serve`
/// (manuelle), version modifiable ; un départ reste en cours jusqu'à [`Host::finish`].
#[derive(Clone)]
struct Host(Rc<RefCell<State>>);

impl Host {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(State { version: 1, chain: false, refuse: None, loads: 0, starts: vec![], senders: vec![] })))
    }
    fn specs(&self) -> Vec<ActionSpec> {
        let (v, chain) = (self.0.borrow().version, self.0.borrow().chain);
        let mut specs = vec![spec("setup", StepTrigger::Create, v), spec("serve", StepTrigger::Manual, v)];
        if chain {
            specs.insert(1, ActionSpec { depends_on: vec!["setup".into()], ..spec("lint", StepTrigger::Create, v) });
        }
        specs
    }
    fn starts(&self) -> usize {
        self.0.borrow().starts.len()
    }
    fn loads(&self) -> usize {
        self.0.borrow().loads
    }
    /// Termine avec succès la dernière exécution partie.
    fn finish(&self) {
        let tx = self.0.borrow_mut().senders.pop().expect("une exécution en cours");
        tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(0), 1_200, "prêt\n".into(), false))).unwrap();
    }
}

impl ActionHost for Host {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        self.0.borrow_mut().loads += 1;
        let specs = self.specs();
        // Identité canonique : le dossier du projet lui-même (session sur place) aussi.
        let copy = if copy == project { PROJECT.to_string() } else { copy };
        Box::pin(futures::future::ready(Ok(Loaded { project: PROJECT.into(), copy, specs, absent: false, error: None })))
    }
    fn start(&self, launch: LaunchRequest, events: UnboundedSender<HostEvent>, _: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        let mut s = self.0.borrow_mut();
        if let Some(reason) = s.refuse.clone() {
            return Box::pin(futures::future::ready(Err(reason)));
        }
        s.starts.push(launch);
        s.senders.push(events);
        Box::pin(futures::future::ready(Ok(Started { pid: Some(4100), marker: Some(1) })))
    }
    fn stop(&self, _: &str) -> bool {
        false
    }
    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Alive
    }
    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err("non détenu".into())
    }
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        mock.settle();
        cx.run_until_parked();
    }
}

/// Fenêtre, stockages en mémoire, harness simulé connecté, et une session en worktree créée
/// **sans** store d'actions : sa création n'a déclenché aucune action, comme si Inser s'était
/// fermé entre la réponse de démarrage et le déclencheur.
async fn created_then_closed(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness, String) {
    created_then_closed_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() }).await
}

async fn created_then_closed_with(cx: &mut TestAppContext, options: MockOptions) -> (Entity<AgentsStore>, MockHarness, String) {
    let mock = MockHarness::new(options);
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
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
    let id = start(&store, &mock, cx, Placement::Worktree).await;
    assert!(cx.update(|cx| ProjectActions::try_global(cx)).is_none(), "aucun déclencheur n'a pu partir");
    (store, mock, id)
}

async fn start(store: &Entity<AgentsStore>, mock: &MockHarness, cx: &mut TestAppContext, placement: Placement) -> String {
    start_in(store, mock, cx, REPO, placement).await
}

async fn start_in(store: &Entity<AgentsStore>, mock: &MockHarness, cx: &mut TestAppContext, repo: &str, placement: Placement) -> String {
    if !store.read_with(cx, |s, _| s.connected) {
        let connect = store.update(cx, |s, cx| s.connect(cx));
        settle(cx, mock);
        connect.await;
    }
    let task = NewTask {
        repo: Some(repo.into()),
        engine: "claude".into(),
        placement: Some(placement),
        mode: Some(PermissionMode::Auto),
        consigne: "Premier tour.".into(),
        ..Default::default()
    };
    let started = store.update(cx, |s, cx| s.start_task(task, cx));
    settle(cx, mock);
    let id = started.await.expect("session démarrée");
    settle(cx, mock);
    id
}

/// L'accord de `setup` (et de `serve`), donné auparavant pour ce projet.
fn approve(cx: &mut TestAppContext, host: &Host) {
    cx.update(|cx| {
        let mut ledger = ActionLedger::open(storage(cx), PROJECT, "accord").unwrap();
        for s in host.specs() {
            ledger.approve(&s, 1).unwrap();
        }
    });
}

/// Le store d'actions d'une instance d'Inser (propriétaire distinct), sur le stockage du profil.
fn instance(cx: &mut TestAppContext, host: &Host, global: bool) -> Entity<ProjectActions> {
    let actions = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    if global {
        cx.update(|cx| ProjectActions::set_global(cx, actions.clone()));
    }
    actions
}

fn window_of(cx: &mut TestAppContext, task: String) -> (AnyWindowHandle, Entity<TaskTerminal>) {
    let (window, terminal) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(900.0)) })),
            ..Default::default()
        };
        let mut made = None;
        let window = gpui_kit::open_window(options, cx, |window, cx| {
            let terminal = cx.new(|cx| TaskTerminal::new(task, 1, window, cx));
            made = Some(terminal.clone());
            terminal
        })
        .unwrap()
        .0;
        (window, made.unwrap())
    });
    (window, terminal)
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Une autre fenêtre, pour faire perdre puis reprendre le focus à la première.
fn elsewhere(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Blank)).unwrap().0)
}

fn refocus(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, other: AnyWindowHandle) {
    cx.update_window(other, |_, w, _| w.activate_window()).unwrap();
    settle(cx, mock);
    cx.update_window(window, |_, w, _| w.activate_window()).unwrap();
    settle(cx, mock);
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|n| n.label().map(str::to_string))
    })
    .unwrap()
}

fn ledger_bytes(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| storage(cx).try_get(&ledger_key(PROJECT)).unwrap())
}

fn last_state(actions: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Option<RunState> {
    actions.read_with(cx, |a, _| a.steps(id).into_iter().find(|s| s.spec.id == "setup").and_then(|s| s.last.map(|r| r.state)))
}

/// Fermeture entre la réponse de démarrage et le déclencheur, puis réouverture : la ligne de
/// `setup` (approuvée, à la création, jamais tentée pour cette copie) le dit, en anglais puis en
/// français, avec le bouton Lancer ordinaire ; `serve` (manuelle) ne dit rien. Focus perdu puis
/// repris : aucune lecture, journal inchangé à l'octet. Le clic lance une fois, et le signal part.
#[gpui_kit::test]
async fn project_actions_panel_says_no_attempt_after_closing_before_the_trigger(cx: &mut TestAppContext) {
    let (_store, mock, id) = created_then_closed(cx).await;
    let host = Host::new();
    approve(cx, &host);
    let actions = instance(cx, &host, true);
    let bytes = ledger_bytes(cx);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(EN));
    assert_eq!(label(cx, window, "project-action-run-setup").as_deref(), Some("Run · Action setup"));
    assert_eq!(label(cx, window, "project-action-status-serve"), None, "action manuelle : aucun signal");
    assert!(label(cx, window, "project-action-run-serve").is_some());
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("project-action-status-setup").label(), Some(FR));
            assert_eq!(w.find("project-action-run-setup").label(), Some("Lancer · Action setup"));
        });
    })
    .unwrap();
    let loads = host.loads();
    let other = elsewhere(cx);
    refocus(cx, &mock, window, other);
    refocus(cx, &mock, window, other);
    assert_eq!(host.loads(), loads, "focus : aucune lecture de la définition");
    assert_eq!(ledger_bytes(cx), bytes, "affichage et focus : journal inchangé à l'octet");
    assert_eq!(host.starts(), 0, "rien ne part seul");

    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("project-action-run-setup", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(host.starts(), 1, "le bouton ordinaire lance une fois");
    assert_eq!(last_state(&actions, &id, cx), Some(RunState::Running));
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Running"));
}

fn click(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    settle(cx, mock);
}

/// B montre la fenêtre, A est une autre instance sur la même copie, ouverte après B.
async fn two_instances(cx: &mut TestAppContext) -> (MockHarness, String, Host, Entity<ProjectActions>, Entity<ProjectActions>, AnyWindowHandle) {
    let (_store, mock, id) = created_then_closed(cx).await;
    let host = Host::new();
    approve(cx, &host);
    let b = instance(cx, &host, true);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    let a = instance(cx, &host, false);
    let opened = a.update(cx, |a, cx| a.open_session(&id, cx));
    settle(cx, &mock);
    opened.await.unwrap();
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(EN));
    (mock, id, host, a, b, window)
}

/// Deux instances. A lance puis finit. B montre toujours l'état lu à l'ouverture, même après une
/// perte et une reprise du focus (aucune lecture, journal inchangé). B clique : rien ne part, la
/// ligne et la notice le disent (anglais, français), Lancer reste offert. B reclique : une seule
/// exécution de plus.
#[gpui_kit::test]
async fn project_actions_panel_two_instances_click_after_a_finished_run(cx: &mut TestAppContext) {
    let (mock, id, host, a, b, window) = two_instances(cx).await;
    a.update(cx, |a, cx| a.run(&id, "setup", cx)).unwrap();
    settle(cx, &mock);
    host.finish();
    settle(cx, &mock);
    assert_eq!(last_state(&a, &id, cx), Some(RunState::Succeeded));
    let (bytes, loads) = (ledger_bytes(cx), host.loads());
    let other = elsewhere(cx);
    refocus(cx, &mock, window, other);
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(EN), "état lu à l'ouverture, rien n'est relu");
    assert_eq!((ledger_bytes(cx), host.loads()), (bytes.clone(), loads), "focus : aucune lecture, aucune écriture");

    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), 1, "rien ne part sur ce clic");
    assert_eq!(last_state(&b, &id, cx), None, "rien n'est adopté dans le modèle de B");
    assert_eq!(ledger_bytes(cx), bytes, "lecture seule");
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(ELSEWHERE_EN));
    assert_eq!(label(cx, window, "project-action-blocked-setup").as_deref(), Some(AGAIN_EN));
    assert_eq!(label(cx, window, "project-actions-notice"), None, "rien de commun aux autres vues");
    // Un second terminal de la même session, dans la même fenêtre d'Inser : il garde l'état lu à
    // l'ouverture, sans la phrase de l'autre vue.
    let second = cx.update(|cx| cx.new(|cx| ProjectActionsPanel::with_actions(id.clone(), b.clone(), cx)));
    assert!(second.read_with(cx, |p, _| p.elsewhere.is_empty()));
    assert_eq!(b.read_with(cx, |b, _| b.copies[&id].notice.clone()), None);
    assert_eq!(label(cx, window, "project-action-run-setup").as_deref(), Some("Run · Action setup"), "Lancer reste offert");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(ELSEWHERE_FR));
        assert_eq!(Blocked::StartedElsewhere { run_id: String::new() }.message(), AGAIN_FR);
    });

    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), 2, "une seule exécution de plus");
    assert_eq!(last_state(&b, &id, cx), Some(RunState::Running));
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Running · attempt 2"));
    assert_eq!(label(cx, window, "project-actions-notice"), None);
    assert_eq!(label(cx, window, "project-action-blocked-setup"), None);
}

/// Dans A, le programme est introuvable : rien n'est parti. B clique : la ligne parle d'une
/// tentative enregistrée, jamais d'un lancement ; B reclique et lance.
#[gpui_kit::test]
async fn project_actions_panel_refused_attempt_elsewhere_is_not_called_started(cx: &mut TestAppContext) {
    let (mock, id, host, a, b, window) = two_instances(cx).await;
    host.0.borrow_mut().refuse = Some("programme introuvable".into());
    let _ = a.update(cx, |a, cx| a.run(&id, "setup", cx));
    settle(cx, &mock);
    assert_eq!(last_state(&a, &id, cx), Some(RunState::Refused));
    host.0.borrow_mut().refuse = None;
    let before = host.starts();
    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), before, "rien ne part sur ce clic");
    let status = label(cx, window, "project-action-status-setup").unwrap();
    assert_eq!(status, ELSEWHERE_EN);
    assert!(!status.contains("started") && !ELSEWHERE_FR.contains("lancée"));
    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), before + 1);
    assert_eq!(last_state(&b, &id, cx), Some(RunState::Running));
}

/// Deux instances. A lance et tourne encore. B clique : rien ne part. B reclique : refus
/// ordinaire de `main` (« déjà en cours »), rien ne part.
#[gpui_kit::test]
async fn project_actions_panel_two_instances_click_while_the_other_runs(cx: &mut TestAppContext) {
    let (mock, id, host, a, b, window) = two_instances(cx).await;
    a.update(cx, |a, cx| a.run(&id, "setup", cx)).unwrap();
    settle(cx, &mock);
    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), 1);
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(ELSEWHERE_EN));
    click(cx, &mock, window, "project-action-run-setup");
    assert_eq!(host.starts(), 1, "refus ordinaire : rien ne part");
    assert_eq!(label(cx, window, "project-actions-notice").as_deref(), Some("Already running in this copy."));
    assert_eq!(label(cx, window, "project-action-blocked-setup"), None, "plus d'invitation à recliquer après ce refus (revue RU53C-R03)");
    assert_eq!(last_state(&b, &id, cx), None, "le refus n'adopte rien");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(ELSEWHERE_FR));
        assert_eq!(Blocked::AlreadyRunning { run_id: String::new() }.message(), "Déjà en cours dans cette copie.");
    });
    assert_eq!(last_state(&a, &id, cx), Some(RunState::Running), "A tourne toujours");
}

/// Programme introuvable : le départ est refusé (« Non lancé »), le motif est visible, et la
/// ligne ne prétend plus qu'aucune tentative n'est enregistrée.
#[gpui_kit::test]
async fn project_actions_panel_refused_start_shows_why_and_no_signal(cx: &mut TestAppContext) {
    let (_store, mock, id) = created_then_closed(cx).await;
    let host = Host::new();
    host.0.borrow_mut().refuse = Some("Le programme « bin/outil » est introuvable dans la copie.".into());
    approve(cx, &host);
    let actions = instance(cx, &host, true);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("project-action-run-setup", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(last_state(&actions, &id, cx), Some(RunState::Refused));
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Not started"));
    assert!(label(cx, window, "project-actions-notice").is_some_and(|n| n.contains("introuvable")), "motif visible");
    assert_eq!(label(cx, window, "project-action-retry-setup").as_deref(), Some("Retry · Action setup"));
    with_language(Language::French, || assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Non lancé")));
}

/// Hôte dont la première lecture attend un signal : la création reste en cours dans l'instance.
#[derive(Clone)]
struct Gated(Host, Rc<RefCell<Option<futures::channel::oneshot::Receiver<()>>>>);

impl ActionHost for Gated {
    fn load(&self, project: String, copy: String, cx: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let load = self.0.load(project, copy, cx);
        match self.1.borrow_mut().take() {
            Some(gate) => Box::pin(async move {
                let _ = gate.await;
                load.await
            }),
            None => load,
        }
    }
    fn start(&self, launch: LaunchRequest, events: UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        self.0.start(launch, events, cx)
    }
    fn stop(&self, run_id: &str) -> bool {
        self.0.stop(run_id)
    }
    fn probe(&self, pid: u32, marker: i64) -> ProbeState {
        self.0.probe(pid, marker)
    }
    fn stop_found(&self, pid: u32, marker: i64) -> Result<(), String> {
        self.0.stop_found(pid, marker)
    }
}

/// La ligne de `setup` ne dit rien, en anglais et en français.
fn silent(cx: &mut TestAppContext, window: AnyWindowHandle, why: &str) {
    assert!(label(cx, window, "project-action-command-setup").is_some(), "{why} : panneau monté");
    assert_eq!(label(cx, window, "project-action-status-setup"), None, "{why}");
    with_language(Language::French, || assert_eq!(label(cx, window, "project-action-status-setup"), None, "{why} (français)"));
}

/// Chaque exclusion, vue rendue : session sur place, chat latéral, travailleur, création encore
/// en cours dans cette instance, événement de création en attente dans cette instance. L'accord de
/// `setup` est donné partout ; aucune de ces lignes ne prétend qu'aucune tentative n'existe.
#[gpui_kit::test]
async fn project_actions_panel_no_attempt_exclusions(cx: &mut TestAppContext) {
    let (store, mock, main) = created_then_closed(cx).await;
    let host = Host::new();
    approve(cx, &host);
    let (release, gate) = futures::channel::oneshot::channel();
    let actions = cx.new(|_| ProjectActions::new(Rc::new(Gated(host.clone(), Rc::new(RefCell::new(Some(gate)))))));
    cx.update(|cx| ProjectActions::set_global(cx, actions.clone()));

    // Création en cours, le déclencheur attend la lecture de la copie qu'il a lui-même ouverte :
    // le panneau reste en lecture, rien n'est monté, rien n'est signalé.
    let creating = start(&store, &mock, cx, Placement::Worktree).await;
    let (window, _) = window_of(cx, creating.clone());
    settle(cx, &mock);
    assert_eq!(host.starts(), 0, "le déclencheur attend");
    assert_eq!(label(cx, window, "project-action-command-setup"), None, "copie encore en lecture");
    assert_eq!(label(cx, window, "project-action-status-setup"), None);
    release.send(()).unwrap();
    settle(cx, &mock);
    assert_eq!(host.starts(), 1, "le déclencheur ordinaire est parti");
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Running"));

    // Création en cours, le déclencheur attend encore le journal de création : le panneau a lu la
    // copie avant lui et la montre ; sa ligne ne dit rien jusqu'au déclencheur.
    let (open_gate, held) = futures::channel::oneshot::channel::<()>();
    let held = std::sync::Mutex::new(Some(held));
    mock.set_override("harness_journal", Some(std::sync::Arc::new(move |params: serde_json::Value, m: &MockHarness| {
        let wait = if params["kind"] == "task.created" { held.lock().unwrap().take() } else { None };
        let real = m.real_call("harness_journal", params);
        Box::pin(async move {
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            real.await
        })
    })));
    let creating = start(&store, &mock, cx, Placement::Worktree).await;
    let (window, _) = window_of(cx, creating.clone());
    settle(cx, &mock);
    assert_eq!(host.starts(), 1, "le déclencheur attend le journal");
    silent(cx, window, "création en cours, copie lue par le panneau");
    open_gate.send(()).unwrap();
    settle(cx, &mock);
    mock.set_override("harness_journal", None);
    assert_eq!(host.starts(), 2, "le déclencheur ordinaire est parti");
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some("Running"));

    // Sur place (dossier sans dépôt : aucune copie créée).
    let starts = host.starts();
    let in_place = start_in(&store, &mock, cx, "C:/Dossiers/notes", Placement::Folder).await;
    assert_eq!(host.starts(), starts, "aucun déclencheur pour une session sur place");
    let (window, _) = window_of(cx, in_place);
    settle(cx, &mock);
    silent(cx, window, "sur place");

    // Chat latéral d'une session en worktree.
    let task = NewTask {
        repo: Some(REPO.into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Une question à côté.".into(),
        side_of: Some(main.clone()),
        ..Default::default()
    };
    let started = store.update(cx, |s, cx| s.start_task(task, cx));
    settle(cx, &mock);
    let side = started.await.expect("chat latéral démarré");
    let (window, _) = window_of(cx, side);
    settle(cx, &mock);
    silent(cx, window, "chat latéral");

    // Créée ici sans accord, puis approuvée depuis la ligne : approuver n'est pas lancer. Rien ne
    // part, et la ligne dit « Aucune tentative enregistrée », ici comme dans une autre instance.
    let before = host.starts();
    cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "ailleurs").unwrap().revoke("setup").unwrap());
    let pending = start(&store, &mock, cx, Placement::Worktree).await;
    let (window, _) = window_of(cx, pending.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-approve-setup").as_deref(), Some("Approve · Action setup"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("project-action-approve-setup", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-approval-setup").as_deref(), Some("Approved for this project"));
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(EN));
    assert_eq!(host.starts(), before, "l'accord ne lance rien");
    let reopened = instance(cx, &host, true);
    let (window, _) = window_of(cx, pending);
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(EN));
    drop(reopened);
}

/// Exclusion, vue rendue : un travailleur de mission (copie gérée par son coordinateur), adopté
/// par la fenêtre, avec l'accord de `setup` donné : sa ligne ne dit rien.
#[gpui_kit::test]
async fn project_actions_panel_no_attempt_excludes_a_worker(cx: &mut TestAppContext) {
    let flags = [("plan.auto-advance".to_string(), true)].into_iter().collect();
    let options = MockOptions { seed: Some(5), flags_file: Some(flags), rpc_protocol: None, ..MockOptions::instant() };
    let (store, mock, _) = created_then_closed_with(cx, options).await;
    let host = Host::new();
    approve(cx, &host);
    let _actions = instance(cx, &host, true);
    // Travailleur d'une mission (copie gérée par son coordinateur).
    cx.update(|cx| inser_agents::defaults::TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_workers(true, cx)));
    let task = NewTask {
        repo: Some(REPO.into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Lance une mission avec des travailleurs".into(),
        ..Default::default()
    };
    let started = store.update(cx, |s, cx| s.start_task(task, cx));
    settle(cx, &mock);
    let coordinator = started.await.expect("mission démarrée");
    settle(cx, &mock);
    let worker = format!("{coordinator}-w1");
    for _ in 0..20 {
        if store.read_with(cx, |s, _| s.tasks.contains_key(&worker)) {
            break;
        }
        settle(cx, &mock);
    }
    assert!(store.read_with(cx, |s, _| s.tasks.contains_key(&worker)), "travailleur connu de la fenêtre");
    assert!(store.read_with(cx, |s, _| s.coordinator_in(&worker).as_deref() == Some(coordinator.as_str())), "travailleur adopté");
    let (window, _) = window_of(cx, worker.clone());
    settle(cx, &mock);
    silent(cx, window, "travailleur");

    let copies: Vec<String> = host.0.borrow().starts.iter().map(|l| l.copy.clone()).collect();
    assert!(copies.iter().all(|c| c.ends_with(&coordinator)), "seule la copie du coordinateur se prépare : {copies:?}");
}

/// Dix-sept tentatives lancées depuis la ligne : l'élagage du journal en garde dix, et la ligne
/// montre la dernière (« tentative 17 »), jamais le signal, en anglais et en français.
#[gpui_kit::test]
async fn project_actions_panel_pruned_history_shows_no_signal(cx: &mut TestAppContext) {
    let (_store, mock, id) = created_then_closed(cx).await;
    let host = Host::new();
    approve(cx, &host);
    let actions = instance(cx, &host, true);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    for _ in 0..17 {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("project-action-run-setup", cx);
        })
        .unwrap();
        settle(cx, &mock);
        host.finish();
        settle(cx, &mock);
    }
    assert_eq!(host.starts(), 17);
    let kept = actions.read_with(cx, |a, _| a.copies[&id].ledger.file().runs.iter().filter(|r| r.action_id == "setup").count());
    assert_eq!(kept, inser_agents::review::terminals::project_actions::HISTORY_PER_ACTION, "élagué");
    assert!(label(cx, window, "project-action-status-setup").is_some_and(|l| l.starts_with("Succeeded · attempt 17")));
    with_language(Language::French, || {
        assert!(label(cx, window, "project-action-status-setup").is_some_and(|l| l.starts_with("Réussi · tentative 17")));
    });
}

/// U53-E01 · Forme réelle des `task.created` (Kernel 0.6.1 et 0.6.8).
#[path = "real_kernel_tests.rs"]
mod real_kernel;
