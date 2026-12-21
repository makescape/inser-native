//! US23 · la colonne de droite et ses onglets d'aperçu : libellé, icône, vue montée, premier plan
//! selon l'onglet et la fenêtre, libération du moteur à la fermeture de l'onglet, de la session ou
//! de la fenêtre. Contrat natif et double synthétique ; aucun navigateur ni processus.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::review::preview::double::{FakeControl, FakeEngine};
use inser_agents::review::preview::{PreviewTabs, open_verified, set_external_opener, set_preview_host};
use inser_core::backend::preview::{EngineCapabilities, EngineCommand, PreviewHost, PreviewStatus, TabSnapshot};
use inser_core::session_panel::servers::{LinkMode, ProcessIdentity, VerifiedLink};
use inser_core::{Core, Paths};

use super::*;

#[test]
fn us23_libelle_icone_et_etat_vide_de_l_apercu() {
    use inser_core::i18n::{Language, with_language};
    let one = vec![ReviewTab::Changes, ReviewTab::Preview { id: 4 }];
    assert_eq!(tab_label(&one[1], &one), "Preview");
    let two = vec![ReviewTab::Preview { id: 4 }, ReviewTab::Terminal { id: 1 }, ReviewTab::Preview { id: 9 }];
    assert_eq!(tab_label(&two[2], &two), "Preview 2");
    assert_eq!(tab_label(&two[1], &two), "Terminal");
    assert_eq!(tab_icon(&ReviewTab::Preview { id: 4 }), Lucide::Globe);
    let (title, text) = no_session_screen(&ReviewTab::Preview { id: 4 });
    assert!(!title.is_empty() && text.starts_with("Start a session"));
    with_language(Language::French, || {
        assert_eq!(tab_label(&one[1], &one), "Aperçu");
        assert_eq!(tab_label(&two[0], &two), "Aperçu 1");
    });
}

struct Env {
    _dir: tempfile::TempDir,
    _core: Arc<Core>,
    engine: FakeControl,
    store: Entity<AgentsStore>,
}

fn setup(cx: &mut TestAppContext) -> Env {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{
        HarnessClient,
        mock::{MockHarness, MockOptions},
        set_harness_client,
    };
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{HarnessLink, View};
    use serde_json::json;

    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap(),
    );
    let (engine, control) = FakeEngine::new(EngineCapabilities::full("fake"));
    let host = Arc::new(PreviewHost::new(Ok(Arc::new(engine)), dir.path().join("profiles")));
    let mock = MockHarness::new(MockOptions::instant());
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        set_preview_host(cx, Some(host));
        set_external_opener(cx, Rc::new(|url: &str, _: &mut App| panic!("ouverture externe inattendue : {url}")));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["desk-a".into()];
            for id in ["desk-a", "desk-b"] {
                s.tasks.insert(id.into(), serde_json::from_value(json!({"taskId": id, "repo": "/Users/dev/proj", "engine": "codex", "state": "idle"})).unwrap());
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    Env { _dir: dir, _core: core, engine: control, store }
}

fn link(task: &str, port: u16) -> VerifiedLink {
    VerifiedLink {
        url: format!("http://127.0.0.1:{port}/"),
        mode: LinkMode::Verified,
        task_id: task.into(),
        process: Some(ProcessIdentity { pid: u32::from(port), started: 1 }),
        checked_at_ms: inser_agents::now_ms(),
    }
}

fn snap(cx: &mut TestAppContext, id: u64) -> Option<TabSnapshot> {
    cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(id).and_then(|e| e.snapshot().cloned()))
}

fn live(cx: &mut TestAppContext, id: u64) -> bool {
    snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live)
}

fn closing(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| PreviewTabs::global(cx).read(cx).closing())
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let _ = cx.update_window(window, |_, w, cx| w.render_frame(cx));
    cx.run_until_parked();
}

fn settle(cx: &mut TestAppContext, window: Option<AnyWindowHandle>, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let reached = crate::test_wait::until(Duration::from_millis(10), || {
        if let Some(window) = window {
            render(cx, window);
        }
        cx.run_until_parked();
        done(cx)
    });
    assert!(reached, "délai dépassé : {what}");
}

/// La colonne monte la vue d'aperçu dans son onglet ; quitter l'onglet le met en arrière-plan ;
/// la croix libère le moteur et le profil ; une session supprimée libère les siens ; une fenêtre
/// fermée cesse de montrer ses aperçus. Le serveur n'est jamais visé (aucune API ne le permet).
#[gpui_kit::test]
fn us23_colonne_monte_l_apercu_et_libere_son_moteur(cx: &mut TestAppContext) {
    let env = setup(cx);
    let window = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.0), px(600.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::for_session("desk-a".into(), w, cx)))
        })
        .unwrap()
        .0;
    let a = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    settle(cx, Some(window), "aperçu de A en direct", |cx| live(cx, a));
    let ta = snap(cx, a).unwrap().tab;
    let key = format!("preview-{a}");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let set = ReviewTabs::global(cx).read(cx).tabs("desk-a");
        assert_eq!(tab_key(active_tab(&set)), key);
        assert_eq!(tab_label(active_tab(&set), &set.open), "Preview");
        assert!(w.try_find("preview-surface").is_some(), "la vue d'aperçu est montée dans la colonne");
        assert_eq!(w.find("preview-status").label().map(|l| l.starts_with("Live · http://127.0.0.1:3000")), Some(true));
    })
    .unwrap();

    // Onglet Changements affiché : l'aperçu passe en arrière-plan ; retour : il reprend.
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| assert!(t.select("desk-a", 0, cx))));
    settle(cx, Some(window), "arrière-plan", |cx| snap(cx, a).is_some_and(|s| !s.focus.foreground));
    assert!(env.engine.commands(ta).contains(&EngineCommand::Foreground(false)));
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| assert!(t.select("desk-a", 1, cx))));
    settle(cx, Some(window), "premier plan", |cx| snap(cx, a).is_some_and(|s| s.focus.foreground));

    // La croix (même chemin que Suppr, Ctrl+W, clic du milieu et menu) : moteur et profil
    // libérés, l'onglet disparaît.
    cx.update(|cx| ContextPanel::close("desk-a", &key, cx));
    settle(cx, Some(window), "moteur de A libéré", |cx| env.engine.shutdowns() == vec![ta] && closing(cx) == 0);
    assert!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(a).is_none()));
    assert!(cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs("desk-a").open.iter().all(|t| !matches!(t, ReviewTab::Preview { .. }))));

    // Une autre session, supprimée : son aperçu est libéré au rendu suivant de la colonne.
    let b = cx.update(|cx| open_verified(cx, "desk-b", link("desk-b", 3001)));
    settle(cx, Some(window), "aperçu de B en direct", |cx| live(cx, b));
    let tb = snap(cx, b).unwrap().tab;
    env.store.update(cx, |s, cx| {
        s.tasks.shift_remove("desk-b");
        cx.notify();
    });
    settle(cx, Some(window), "moteur de B libéré", |cx| env.engine.shutdowns() == vec![ta, tb] && closing(cx) == 0);

    // Fenêtre fermée : l'aperçu qu'elle montrait passe en arrière-plan (il reste à sa session).
    let a2 = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3002)));
    settle(cx, Some(window), "nouvel aperçu de A", |cx| live(cx, a2) && snap(cx, a2).is_some_and(|s| s.focus.foreground));
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    settle(cx, None, "fenêtre fermée", |cx| snap(cx, a2).is_some_and(|s| !s.focus.foreground));
    assert_eq!(env.engine.live(), vec![snap(cx, a2).unwrap().tab]);
}
