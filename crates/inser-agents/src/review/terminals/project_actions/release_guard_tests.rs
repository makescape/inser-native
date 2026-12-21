//! US20 × US21 · Avant `harness_worktree_release` : les nettoyages approuvés de la copie partent
//! (une fois par copie), leur fin est attendue, et la libération est refusée tant qu'une action
//! retient le dossier (`active`, `to_verify`, `cleanup_incomplete`). Harness simulé, hôte de
//! libération en mémoire, hôte d'actions double : aucun processus, aucun dossier réel.

use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::TestAppContext;
use inser_core::i18n::{Language, with_language};
use parking_lot::Mutex;

use super::*;
use crate::harness::client::release_double::{Contract, HostCopy, ReleaseHost, install};
use crate::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
use crate::harness::{Placement, TaskState};
use crate::review::actions::release::{Obstacle, Step, WorktreeReleases, obstacle_text};
use crate::review::test_env::*;
use crate::store::AgentsStore;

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

#[derive(Default)]
struct State {
    starts: Vec<LaunchRequest>,
    senders: HashMap<String, mpsc::UnboundedSender<HostEvent>>,
    stops: Vec<String>,
}

/// Mêmes définitions pour toute copie : un serveur manuel et un nettoyage à la fermeture.
#[derive(Clone, Default)]
struct Host(Rc<RefCell<State>>);

impl Host {
    fn started(&self, action: &str) -> Vec<String> {
        self.0.borrow().starts.iter().filter(|s| s.action_id == action).map(|s| s.run_id.clone()).collect()
    }
    fn finish(&self, run_id: &str, code: i32) {
        let tx = self.0.borrow().senders.get(run_id).cloned().expect("exécution connue");
        tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(code), 50, String::new(), false))).unwrap();
    }
}

impl ActionHost for Host {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let specs = vec![spec("serve", StepKind::Run, StepTrigger::Manual), spec("clean", StepKind::Cleanup, StepTrigger::Close)];
        Box::pin(futures::future::ready(Ok(Loaded { project, copy, specs, absent: false, error: None })))
    }
    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, _: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        let mut s = self.0.borrow_mut();
        s.senders.insert(launch.run_id.clone(), events);
        s.starts.push(launch);
        Box::pin(futures::future::ready(Ok(Started { pid: Some(4400), marker: Some(1) })))
    }
    fn stop(&self, run_id: &str) -> bool {
        self.0.borrow_mut().stops.push(run_id.into());
        let tx = self.0.borrow().senders.get(run_id).cloned();
        tx.is_some_and(|tx| tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Stopped, None, 10, String::new(), false))).is_ok())
    }
    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Gone
    }
    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err("non détenu".into())
    }
}

struct Fixture {
    store: Entity<AgentsStore>,
    id: String,
    actions: Entity<ProjectActions>,
    host: Host,
    release: Arc<Mutex<ReleaseHost>>,
    releases: Entity<WorktreeReleases>,
}

/// Une session simulée sur worktree, fermée, que l'hôte de libération sait libérer ; le store
/// global des actions de projet sur l'hôte double. La session n'est pas encore ouverte côté
/// actions : la libération l'ouvre elle-même.
async fn fixture(cx: &mut TestAppContext) -> Fixture {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, "C:/Projets/inser", Placement::Worktree).await;
    let mut host = ReleaseHost::new(Contract::Attested);
    host.copies.insert(id.clone(), HostCopy::clean(&format!("/copies-simulees/{id}")));
    let release = Arc::new(Mutex::new(host));
    install(&mock(cx), release.clone());
    act(&store, cx, |s, _| {
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
        s.session_protocols.worktree_release_protocol = Some(crate::review::actions::release::RELEASE_PROTOCOL);
        s.tasks.get_mut(&id).expect("session").state = TaskState::Closed;
    });
    let host = Host::default();
    let actions = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    cx.update(|cx| ProjectActions::set_global(cx, actions.clone()));
    let releases = cx.update(WorktreeReleases::global);
    Fixture { store, id, actions, host, release, releases }
}

impl Fixture {
    async fn open(&self, cx: &mut TestAppContext) {
        let id = self.id.clone();
        let t = self.actions.update(cx, |a, cx| a.open_session(&id, cx));
        wait(t, cx).await.unwrap();
    }
    async fn preview(&self, cx: &mut TestAppContext) {
        let id = self.id.clone();
        let t = self.releases.update(cx, |r, cx| r.preview(&id, cx));
        wait(t, cx).await;
    }
    fn confirm(&self, cx: &mut TestAppContext) -> Task<()> {
        let id = self.id.clone();
        self.releases.update(cx, |r, cx| r.confirm(&id, cx))
    }
    fn slot(&self, cx: &mut TestAppContext) -> crate::review::actions::release::ReleaseSlot {
        self.releases.read_with(cx, |r, _| r.slot(&self.id).clone())
    }
    fn sent(&self) -> usize {
        self.release.lock().releases.len()
    }
    fn state(&self, cx: &mut TestAppContext, action: &str) -> Option<RunState> {
        self.actions.read_with(cx, |a, _| a.steps(&self.id).into_iter().find(|s| s.spec.id == action).and_then(|s| s.last.map(|r| r.state)))
    }
}

/// AC-20.3 · Le nettoyage approuvé part avant la libération ; rien n'est envoyé tant qu'il
/// tourne ; sa réussite laisse partir un seul appel.
#[gpui_kit::test]
async fn project_actions_release_waits_for_the_approved_cleanup(cx: &mut TestAppContext) {
    let f = fixture(cx).await;
    f.open(cx).await;
    let id = f.id.clone();
    f.actions.update(cx, |a, cx| a.approve(&id, "clean", cx)).unwrap();
    f.preview(cx).await;
    assert_eq!(f.slot(cx).step, Step::Ready);
    let done = f.confirm(cx);
    settle(cx);
    let cleans = f.host.started("clean");
    assert_eq!(cleans.len(), 1, "nettoyage approuvé lancé une fois");
    assert_eq!(f.slot(cx).step, Step::Closing);
    assert_eq!(f.sent(), 0, "rien n'est parti pendant le nettoyage");
    f.host.finish(&cleans[0], 0);
    wait(done, cx).await;
    let after = f.slot(cx);
    assert_eq!(after.step, Step::Released, "{:?}", after.error);
    assert_eq!(f.sent(), 1);
    assert!(f.host.0.borrow().stops.is_empty(), "rien n'a été arrêté");
}

/// La session n'était pas ouverte côté actions : la libération l'ouvre, et une exécution
/// active retient la copie ; la libération est refusée, l'exécution n'est pas arrêtée, puis
/// part une fois l'exécution arrêtée par l'utilisateur. FR et EN.
#[gpui_kit::test]
async fn project_actions_release_is_refused_while_a_run_is_active(cx: &mut TestAppContext) {
    let f = fixture(cx).await;
    f.open(cx).await;
    let id = f.id.clone();
    f.actions.update(cx, |a, cx| a.approve(&id, "serve", cx)).unwrap();
    let run = f.actions.update(cx, |a, cx| a.run(&id, "serve", cx)).unwrap();
    settle(cx);
    assert_eq!(f.state(cx, "serve"), Some(RunState::Running));

    f.preview(cx).await;
    let shown = f.slot(cx);
    let expected = CloseReadiness { active: vec![run.clone()], to_verify: vec![], cleanup_incomplete: vec![], keep_folder: true };
    assert!(shown.obstacles.contains(&Obstacle::ProjectActions(expected.clone())), "{:?}", shown.obstacles);
    let done = f.confirm(cx);
    wait(done, cx).await;
    let refused = f.slot(cx);
    assert_eq!(refused.step, Step::Ready);
    assert_eq!(f.sent(), 0, "libération refusée");
    assert_eq!(f.state(cx, "serve"), Some(RunState::Running), "l'exécution n'est pas arrêtée en douce");
    let text = refused.error.clone().unwrap_or_default();
    assert!(text.contains(&format!("1 running ({run})")), "{text}");
    with_language(Language::French, || {
        let fr = obstacle_text(&Obstacle::ProjectActions(expected.clone()));
        assert!(fr.contains(&format!("1 en cours ({run})")) && fr.contains("onglet Terminal"), "{fr}");
    });

    f.actions.update(cx, |a, cx| a.stop(&id, &run, cx)).unwrap();
    settle(cx);
    f.preview(cx).await;
    assert!(!f.slot(cx).obstacles.iter().any(|o| matches!(o, Obstacle::ProjectActions(_))));
    let done = f.confirm(cx);
    wait(done, cx).await;
    assert_eq!(f.slot(cx).step, Step::Released);
    assert_eq!(f.sent(), 1);
}

/// Un nettoyage en échec garde le dossier ; un nouvel essai ne le relance pas à l'aveugle ;
/// relancé à la main et réussi, la copie se libère. Une session encore inconnue du store des
/// actions est ouverte par la libération.
#[gpui_kit::test]
async fn project_actions_failed_cleanup_keeps_the_folder_without_rerun(cx: &mut TestAppContext) {
    let f = fixture(cx).await;
    // Accord donné dans une autre fenêtre (même projet, même stockage), session fermée ici.
    f.open(cx).await;
    let id = f.id.clone();
    f.actions.update(cx, |a, cx| a.approve(&id, "clean", cx)).unwrap();
    f.actions.update(cx, |a, cx| a.forget(&id, cx));

    f.preview(cx).await;
    let done = f.confirm(cx);
    settle(cx);
    let cleans = f.host.started("clean");
    assert_eq!(cleans.len(), 1);
    f.host.finish(&cleans[0], 2);
    wait(done, cx).await;
    let kept = f.slot(cx);
    assert_eq!(kept.step, Step::Ready);
    assert_eq!(f.sent(), 0);
    let incomplete = CloseReadiness { active: vec![], to_verify: vec![], cleanup_incomplete: vec![cleans[0].clone()], keep_folder: true };
    assert!(kept.obstacles.contains(&Obstacle::ProjectActions(incomplete)), "{:?}", kept.obstacles);
    assert!(kept.error.as_deref().is_some_and(|e| e.contains("1 cleanup not finished")), "{:?}", kept.error);

    // Nouvel essai : l'événement de fermeture est déjà traité, rien ne repart.
    let done = f.confirm(cx);
    wait(done, cx).await;
    assert_eq!(f.host.started("clean").len(), 1, "aucun nettoyage redoublé");
    assert_eq!(f.sent(), 0);

    // Relance ciblée par l'utilisateur, réussie : la copie se libère.
    let retry = f.actions.update(cx, |a, cx| a.run(&id, "clean", cx)).unwrap();
    settle(cx);
    f.host.finish(&retry, 0);
    settle(cx);
    f.preview(cx).await;
    let done = f.confirm(cx);
    wait(done, cx).await;
    assert_eq!(f.slot(cx).step, Step::Released, "{:?}", f.slot(cx).error);
    assert_eq!(f.sent(), 1);
    let _ = &f.store;
}

/// Sans store d'actions dans la fenêtre, ou sans actions pour la session, rien ne change.
#[gpui_kit::test]
async fn project_actions_release_without_actions_is_unchanged(cx: &mut TestAppContext) {
    let f = fixture(cx).await;
    // L'hôte d'actions n'est pas disponible pour cette session (ouverture refusée).
    f.actions.update(cx, |a, _| a.set_host(Rc::new(UnavailableHost)));
    f.preview(cx).await;
    let done = f.confirm(cx);
    wait(done, cx).await;
    assert_eq!(f.slot(cx).step, Step::Released, "{:?}", f.slot(cx).error);
    assert!(f.host.0.borrow().starts.is_empty());
}

/// Le texte de l'obstacle dit les trois motifs, en anglais puis en français.
#[test]
fn project_actions_release_obstacle_text_in_both_languages() {
    let r = CloseReadiness {
        active: vec!["3-serve".into()],
        to_verify: vec!["1-setup".into(), "2-test".into()],
        cleanup_incomplete: vec!["4-clean".into()],
        keep_folder: true,
    };
    let en = obstacle_text(&Obstacle::ProjectActions(r.clone()));
    assert_eq!(
        en,
        "Project actions keep this worktree: 1 running (3-serve) · 2 to verify (1-setup, 2-test) · 1 cleanup not finished (4-clean). Stop or check them in the Terminal tab, then try again."
    );
    with_language(Language::French, || {
        assert_eq!(
            obstacle_text(&Obstacle::ProjectActions(r.clone())),
            "Des actions du projet retiennent cette copie : 1 en cours (3-serve) · 2 à vérifier (1-setup, 2-test) · 1 nettoyage inachevé (4-clean). Arrêtez-les ou vérifiez-les dans l’onglet Terminal, puis réessayez."
        );
    });
}
