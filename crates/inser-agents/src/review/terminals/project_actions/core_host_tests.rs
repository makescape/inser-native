//! US20 · Hôte réel adossé à `inser-core` : lecture de la définition d'une copie temporaire neuve,
//! refus avant tout départ (empreinte, programme introuvable), installation refusée sans `Core`
//! ou sur le harness simulé. Aucun processus n'est lancé : chaque départ est refusé par la
//! revérification.

use std::sync::Arc;

use gpui_kit::{AppContext as _, TestAppContext};
use inser_core::{Core, Paths};
use serde_json::{Value, json};

use super::*;
use crate::harness::client::{EventSink, HarnessFuture, HarnessTransport, Subscription};
use crate::harness::{HarnessClient, set_harness_client};
use crate::review::terminals::project_actions::{PanelState, SessionRoots};
use crate::review::test_env::*;

struct Env {
    dir: tempfile::TempDir,
    _core: Arc<Core>,
}

impl Env {
    fn project(&self) -> std::path::PathBuf {
        self.dir.path().join("projet")
    }
    fn copy(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("copies").join(name)
    }
}

/// Un `Core` aux dossiers temporaires neufs (son runtime fait tourner l'hôte), un projet et deux
/// copies : `a` a une définition, `b` n'en a pas, `c` en a une refusée.
fn setup(cx: &mut TestAppContext) -> Env {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap());
    let env = Env { dir, _core: core.clone() };
    std::fs::create_dir_all(env.project()).unwrap();
    for name in ["a", "b", "c"] {
        std::fs::create_dir_all(env.copy(name)).unwrap();
    }
    std::fs::create_dir_all(env.copy("a").join(".inser")).unwrap();
    let defs = json!({"version": 1, "actions": [
        {"id": "setup", "label": "Préparer", "kind": "setup", "program": "inser-programme-introuvable-i44", "args": ["--vite"], "trigger": "create"},
        {"id": "clean", "kind": "cleanup", "program": "inser-programme-introuvable-i44", "trigger": "close", "timeoutSecs": 30},
    ]});
    std::fs::write(env.copy("a").join(".inser/actions.json"), serde_json::to_vec(&defs).unwrap()).unwrap();
    std::fs::create_dir_all(env.copy("c").join(".inser")).unwrap();
    std::fs::write(env.copy("c").join(".inser/actions.json"), br#"{"version":1,"actions":[{"id":"a","kind":"run","program":"x","approved":true}]}"#).unwrap();
    cx.update(|cx| cx.set_global(inser_ui::core::CoreHandle(core)));
    env
}

fn text(p: &std::path::Path) -> String {
    p.display().to_string()
}

async fn load(host: &CoreActionHost, project: String, copy: String, cx: &mut TestAppContext) -> Result<Loaded, String> {
    let f = cx.update(|cx| host.load(project, copy, cx));
    f.await
}

/// La définition est lue par `inser-core` (identités canoniques, empreinte exacte) ; sans
/// fichier, la copie est « sans définition » ; un fichier refusé se lit seulement.
#[gpui_kit::test]
async fn project_actions_core_host_reads_the_copy_definition(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let env = setup(cx);
    let host = CoreActionHost::default();
    let loaded = load(&host, text(&env.project()), text(&env.copy("a")), cx).await.unwrap();
    let expected = core::read_definitions(&env.copy("a")).unwrap().unwrap();
    assert_eq!(loaded.copy, text(&std::fs::canonicalize(env.copy("a")).unwrap()));
    assert_eq!(loaded.project, text(&std::fs::canonicalize(env.project()).unwrap()));
    assert_eq!((loaded.absent, loaded.error.clone()), (false, None));
    let ids: Vec<(&str, StepKind, StepTrigger)> = loaded.specs.iter().map(|s| (s.id.as_str(), s.kind, s.trigger)).collect();
    assert_eq!(ids, [("setup", StepKind::Setup, StepTrigger::Create), ("clean", StepKind::Cleanup, StepTrigger::Close)]);
    assert_eq!(loaded.specs[0].fingerprint, expected.actions[0].fingerprint());
    assert_eq!(loaded.specs[0].command, ["inser-programme-introuvable-i44", "--vite"]);
    assert_eq!((loaded.specs[1].cwd.as_str(), loaded.specs[1].timeout_secs), (".", 30));

    let none = load(&host, text(&env.project()), text(&env.copy("b")), cx).await.unwrap();
    assert!(none.absent && none.specs.is_empty() && none.error.is_none(), "{none:?}");
    let refused = load(&host, text(&env.project()), text(&env.copy("c")), cx).await.unwrap();
    assert!(!refused.absent && refused.specs.is_empty());
    assert!(refused.error.as_deref().is_some_and(|e| e.contains("approved")), "{:?}", refused.error);
    // Une copie qui n'existe pas : refus, jamais un autre dossier.
    assert!(load(&host, text(&env.project()), text(&env.copy("absente")), cx).await.is_err());
}

/// Empreinte différente ou programme introuvable : refus certain, aucun processus détenu, aucun
/// événement émis.
#[gpui_kit::test]
async fn project_actions_core_host_refuses_before_any_start(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let env = setup(cx);
    let host = CoreActionHost::default();
    let loaded = load(&host, text(&env.project()), text(&env.copy("a")), cx).await.unwrap();
    let copy = loaded.copy.clone();
    for (fingerprint, needle) in [("empreinte-ancienne".to_string(), "setup"), (loaded.specs[0].fingerprint.clone(), "inser-programme-introuvable-i44")] {
        let (tx, mut rx) = mpsc::unbounded();
        let launch = LaunchRequest { run_id: "1-setup".into(), copy: copy.clone(), action_id: "setup".into(), fingerprint };
        let started = cx.update(|cx| host.start(launch, tx, cx)).await;
        let err = started.expect_err("refusé avant le départ");
        assert!(err.contains(needle), "{err}");
        assert_eq!(host.held(), 0);
        assert!(rx.try_recv().is_err(), "aucun événement");
    }
    assert!(!host.stop("1-setup"), "rien n'est détenu");
}

/// Branché sur le store : la session s'ouvre sur la copie réelle, ses étapes se lisent, un départ
/// refusé par la revérification est journalisé « non lancé » et se relance.
#[gpui_kit::test]
async fn project_actions_core_host_drives_the_store(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let env = setup(cx);
    let pa = cx.new(|_| ProjectActions::new(Rc::new(CoreActionHost::default())));
    let roots = SessionRoots { project: text(&env.project()), copy: text(&env.copy("a")), worktree: true };
    let t = pa.update(cx, |p, cx| p.open("ta", roots, cx));
    wait(t, cx).await.unwrap();
    assert_eq!(pa.read_with(cx, |p, _| p.panels.get("ta").cloned()), Some(PanelState::Ready));
    assert_eq!(pa.read_with(cx, |p, _| p.steps("ta").len()), 2);
    pa.update(cx, |p, cx| p.approve("ta", "setup", cx)).unwrap();
    assert!(pa.update(cx, |p, cx| p.run("ta", "setup", cx)).is_ok());
    // La revérification tourne sur le runtime de `Core`, hors de l'horloge du test : sa durée suit
    // la charge du poste (plus de 500 ms observées sous charge). L'issue attendue ne dépend pas de
    // l'ordre ; l'échéance ne sépare que « lent » de « jamais rendu ».
    let started = std::time::Instant::now();
    loop {
        settle(cx);
        let last = pa.read_with(cx, |p, _| p.steps("ta")[0].last.clone());
        if last.as_ref().is_some_and(|r| !r.state.is_active()) {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "départ jamais rendu après 60 s : {last:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let last = pa.read_with(cx, |p, _| p.steps("ta")[0].last.clone()).unwrap();
    assert_eq!(last.state, crate::review::terminals::project_actions::RunState::Refused);
    assert!(last.note.as_deref().is_some_and(|n| n.contains("inser-programme-introuvable-i44")), "{:?}", last.note);
}

struct Offline;

impl HarnessTransport for Offline {
    fn call(&self, _: &str, _: Value) -> HarnessFuture<Value> {
        Box::pin(futures::future::ready(Err("hors ligne".to_string())))
    }
    fn subscribe(&self, _: EventSink) -> HarnessFuture<Subscription> {
        Box::pin(futures::future::ready(Err("hors ligne".to_string())))
    }
}

/// Installation : refusée sans `Core` et sur le harness simulé (rien n'est inscrit) ; inscrite
/// sinon, sur le store global.
#[gpui_kit::test]
async fn project_actions_core_host_install_is_refused_without_core_or_on_mock(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let refused = cx.update(install_core_host);
    assert_eq!(refused, Err("Project actions are not available in this window.".into()));
    let _env = setup(cx);
    let mock = cx.update(install_core_host);
    assert!(mock.as_ref().is_err_and(|e| e.contains("simulated harness")), "{mock:?}");
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(Offline))));
    assert_eq!(cx.update(install_core_host), Ok(()));
    // Le store global a maintenant l'hôte réel : une copie inexistante est refusée par
    // `inser-core`, et non plus « indisponible dans cette fenêtre ».
    let pa = cx.update(ProjectActions::global);
    let roots = SessionRoots { project: "/inser-i44-introuvable/p".into(), copy: "/inser-i44-introuvable/c".into(), worktree: true };
    let t = pa.update(cx, |p, cx| p.open("tz", roots, cx));
    let err = wait(t, cx).await.unwrap_err();
    assert!(err.contains("/inser-i44-introuvable/p"), "{err}");
}
