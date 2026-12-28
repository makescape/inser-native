//! US20 · Le panneau monté dans l'onglet Terminal de la session affichée (fenêtre de test,
//! harness simulé, fixture de recette en mémoire, aucun processus) : visible pour la session qui
//! a des définitions, absent sans définition ou sans hôte, atteignable au clavier, FR et EN ;
//! fixture refusée hors du harness simulé ou sans le déclencheur.

use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::client::{EventSink, HarnessFuture, HarnessTransport, Subscription};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::terminals::project_actions::UnavailableHost;
use inser_agents::store::AgentsStore;
use inser_core::i18n::{Language, with_language};
use serde_json::Value;

use super::*;
use crate::review::task_terminal::TaskTerminal;

/// Fenêtre, stockages en mémoire, harness simulé, store du mode Agents vide.
fn base(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store);
    });
}

/// L'onglet Terminal `1` de `task`, tel que la colonne de revue le monte.
fn terminal_tab(cx: &mut TestAppContext, task: &'static str) -> AnyWindowHandle {
    let window = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(900.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| TaskTerminal::new(task, 1, window, cx))).unwrap().0
    });
    cx.run_until_parked();
    window
}

#[gpui_kit::test]
fn terminal_bash_manuel_sans_montage_des_actions_du_projet(cx: &mut TestAppContext) {
    base(cx);
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, _| s.bash = true));
    let window = terminal_tab(cx, "manuel");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-project-actions").is_none());
        assert!(ProjectActions::try_global(cx).is_none());
        let old = cx.new(|cx| TaskTerminal::new("manuel", 9, w, cx));
        assert!(old.read(cx).actions.is_none());
        AgentsStore::global(cx).update(cx, |s, _| s.bash = false);
        old.update(cx, |t, cx| {
            t.shown(cx);
            t.on_grid(80, 24, cx);
            assert!(t.sent.is_none(), "un onglet hérité de Bash ne doit pas démarrer sous Kernel");
        });
        assert!(ProjectActions::try_global(cx).is_none());
    }).unwrap();
}

/// Un hôte sans définition pour la copie.
struct NoDefinition;

impl ActionHost for NoDefinition {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        Box::pin(futures::future::ready(Ok(Loaded { project, copy, specs: vec![], absent: true, error: None })))
    }
    fn start(&self, _: LaunchRequest, _: futures::channel::mpsc::UnboundedSender<HostEvent>, _: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        Box::pin(futures::future::ready(Err("aucune définition".to_string())))
    }
    fn stop(&self, _: &str) -> bool {
        false
    }
    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Unknown
    }
    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err("aucune définition".into())
    }
}

/// Recette native : avec la fixture (harness simulé, déclencheur posé), le panneau est monté en
/// tête de l'onglet Terminal de la session ; Tab atteint ses gestes, nommés « geste · libellé » ;
/// un geste agit sur le store ; libellés en anglais puis en français.
#[gpui_kit::test]
fn project_actions_panel_is_mounted_in_the_terminal_tab(cx: &mut TestAppContext) {
    base(cx);
    let store = cx.update(|cx| install_recipe(cx, Some(RECIPE_VALUE))).unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| ProjectActions::try_global(cx).is_some_and(|g| g == store)), "fixture posée en global");
    let window = terminal_tab(cx, FIXTURE_TASK);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-project-actions").is_some(), "panneau monté en tête de l'onglet");
        assert_eq!(w.find("project-actions-title").label(), Some("Project actions"));
        assert_eq!(w.find("project-action-retry-test").label(), Some("Retry · Unit tests"));
        assert_eq!(w.find("project-action-status-serve").label(), Some("Running"));
        // L'en-tête du terminal reste là, sous le panneau.
        assert!(w.try_find("task-terminal-error").is_some() || w.try_find("task-terminal-status").is_some());
        assert_eq!(w.find("project-action-run-setup").label(), Some("Run · Install dependencies"));
        assert_eq!(w.find("project-action-stop-serve").label(), Some("Stop · Dev server"));
        // Clavier : hors du terminal, Tab parcourt les gestes dans l'ordre (Lancer « setup »,
        // Relancer « test », Arrêter « serve ») ; Entrée active le troisième. Les boutons du
        // dépôt n'exposent pas leur focus aux tests : la preuve est l'effet, sur « serve » seul.
        w.blur(cx);
        w.render_frame(cx);
        for _ in 0..3 {
            w.press("tab", cx);
        }
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let state = |id: &str, cx: &mut TestAppContext| store.read_with(cx, |a, _| a.steps(FIXTURE_TASK).into_iter().find(|s| s.spec.id == id).and_then(|s| s.last.map(|r| (r.state, r.attempt))));
    assert_eq!(state("serve", cx), Some((RunState::Stopped, 1)), "Entrée sur « Arrêter » arrête l'exécution détenue");
    assert_eq!(state("setup", cx), Some((RunState::Succeeded, 1)), "« setup » n'a pas été relancée");
    assert_eq!(state("test", cx), Some((RunState::Failed, 1)), "« test » n'a pas été relancée");
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("project-actions-title").label(), Some("Actions du projet"));
            assert_eq!(w.find("project-action-retry-serve").label(), Some("Relancer · Dev server"));
            assert_eq!(w.find("project-action-status-test").label(), Some("Échec · 3,2 s · code 1"));
        });
    })
    .unwrap();
}

/// Sans définition dans la copie, ou sans hôte disponible, rien n'est monté au-dessus du
/// terminal.
#[gpui_kit::test]
fn project_actions_panel_is_absent_without_definition(cx: &mut TestAppContext) {
    base(cx);
    let roots = SessionRoots { project: "/p/projet".into(), copy: "/p/wt/sans".into(), worktree: true };
    for host in [Rc::new(NoDefinition) as Rc<dyn ActionHost>, Rc::new(UnavailableHost)] {
        let store = cx.new(|_| ProjectActions::new(host));
        let opened = store.update(cx, |a, cx| a.open_in("t-sans", roots.clone(), Storage::memory(), cx));
        cx.run_until_parked();
        drop(opened);
        cx.update(|cx| ProjectActions::set_global(cx, store));
        let window = terminal_tab(cx, "t-sans");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("task-terminal-project-actions").is_none());
            assert!(w.try_find("project-actions-title").is_none());
            assert!(w.try_find("task-terminal-error").is_some() || w.try_find("task-terminal-status").is_some(), "le terminal reste");
        })
        .unwrap();
    }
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

/// La fixture ne se pose qu'avec le déclencheur exact et sur le harness simulé ; sinon rien ne
/// change dans la fenêtre.
#[gpui_kit::test]
fn project_actions_recipe_needs_the_trigger_and_the_simulated_harness(cx: &mut TestAppContext) {
    base(cx);
    for trigger in [None, Some("oui")] {
        let err = cx.update(|cx| install_recipe(cx, trigger)).unwrap_err();
        assert!(err.contains("INSER_PROJECT_ACTIONS_RECIPE=fixture"), "{err}");
    }
    with_language(Language::French, || {
        let err = cx.update(|cx| install_recipe(cx, None)).unwrap_err();
        assert!(err.starts_with("Définis INSER_PROJECT_ACTIONS_RECIPE=fixture"), "{err}");
    });
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(Offline))));
    let err = cx.update(|cx| install_recipe(cx, Some(RECIPE_VALUE))).unwrap_err();
    assert!(err.contains("simulated harness"), "{err}");
    assert!(cx.update(|cx| ProjectActions::try_global(cx).is_none()), "rien n'est posé");
}

/// L'onglet Terminal monté entre deux autres arrêts de Tab, comme dans la colonne de revue (bande
/// d'onglets avant, reste de la fenêtre après). Chaque contrôle voisin note son activation.
struct Column {
    terminal: Entity<TaskTerminal>,
    pressed: Rc<std::cell::RefCell<Vec<&'static str>>>,
}

impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let outside = |id: &'static str, label: &'static str, pressed: Rc<std::cell::RefCell<Vec<&'static str>>>| {
            Button::new(id).label(label).on_click(move |_, _, _| pressed.borrow_mut().push(id))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(outside("outside-before", "Avant", self.pressed.clone()))
            .child(self.terminal.clone())
            .child(outside("outside-after", "Après", self.pressed.clone()))
    }
}

/// Les contrôles voisins activés depuis l'ouverture.
type Pressed = Rc<std::cell::RefCell<Vec<&'static str>>>;

/// L'onglet Terminal `1` de `task` dans sa colonne, avec sa vue, son panneau d'actions et le
/// relevé des contrôles voisins activés.
fn mounted(cx: &mut TestAppContext, task: &'static str) -> (AnyWindowHandle, Entity<TaskTerminal>, Entity<ProjectActionsPanel>, Pressed) {
    let pressed = Pressed::default();
    let seen = pressed.clone();
    let (window, terminal) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(900.0)) })),
            ..Default::default()
        };
        let mut made = None;
        let window = gpui_kit::open_window(options, cx, |window, cx| {
            let terminal = cx.new(|cx| TaskTerminal::new(task, 1, window, cx));
            made = Some(terminal.clone());
            cx.new(|_| Column { terminal, pressed: seen })
        })
        .unwrap()
        .0;
        (window, made.unwrap())
    });
    cx.run_until_parked();
    let panel = terminal.read_with(cx, |t, _| t.actions.clone()).expect("panneau du terminal Kernel");
    (window, terminal, panel, pressed)
}

/// Entre au clavier dans le panneau : depuis rien, Tab passe l'arrêt d'avant puis atteint le
/// premier geste.
fn enter_panel(w: &mut Window, cx: &mut App) {
    w.blur(cx);
    w.render_frame(cx);
    w.press("tab", cx);
    w.press("tab", cx);
    w.render_frame(cx);
}

fn approval(store: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Option<ApprovalState> {
    store.read_with(cx, |a, _| a.steps(FIXTURE_TASK).into_iter().find(|s| s.spec.id == id).map(|s| s.approval))
}

/// US53 · AC-53.3 (T274) : le focus dans le panneau, Tab et Maj+Tab parcourent
/// ses gestes puis en sortent vers les contrôles voisins, comme sur la base : aucun piège. Échap
/// dans le panneau rend le focus au terminal ; dans le terminal, Tab, Maj+Tab et Échap restent au
/// shell. Interface anglaise puis française. Fixture de recette (harness simulé,
/// aucun processus).
#[gpui_kit::test]
fn project_actions_panel_tab_leaves_and_escape_returns_to_the_terminal(cx: &mut TestAppContext) {
    base(cx);
    // Les raccourcis gardés par le shell (Tab, Maj+Tab…), posés par l'app au démarrage.
    cx.update(inser_terminal::init);
    let store = cx.update(|cx| install_recipe(cx, Some(RECIPE_VALUE))).unwrap();
    cx.run_until_parked();
    let (window, terminal, panel, pressed) = mounted(cx, FIXTURE_TASK);
    let before = |cx: &mut TestAppContext| store.read_with(cx, |a, _| a.steps(FIXTURE_TASK).into_iter().map(|s| (s.spec.id, s.last.map(|r| (r.state, r.attempt)))).collect::<Vec<_>>());
    let runs = before(cx);
    cx.update_window(window, |_, w, cx| {
        let in_terminal = |w: &Window, cx: &App| terminal.read(cx).focus.is_focused(w);
        let in_panel = |w: &Window, cx: &App| panel.read(cx).contains_focus(w, cx);
        crate::review::task_terminal::name_tests::opened(&terminal, cx);
        w.render_frame(cx);
        assert!(in_terminal(w, cx), "le terminal a le focus à l'ouverture de l'onglet");
        // Dans le terminal : Tab, Maj+Tab et Échap vont au shell, le focus ne bouge pas.
        for key in ["tab", "shift-tab", "escape"] {
            w.press(key, cx);
            assert!(in_terminal(w, cx) && !in_panel(w, cx), "{key} reste au terminal");
        }

        // Dans le panneau (cinq gestes : Lancer setup, Relancer test, Arrêter serve, Approuver
        // lint, Approuver cleanup), Tab parcourt les gestes puis sort vers le contrôle suivant.
        enter_panel(w, cx);
        assert!(in_panel(w, cx) && !in_terminal(w, cx), "Tab entre dans le panneau");
        for i in 0..4 {
            w.press("tab", cx);
            assert!(in_panel(w, cx), "tab n° {i} : geste suivant du panneau");
        }
        w.press("tab", cx);
        assert!(!in_panel(w, cx) && !in_terminal(w, cx), "après le dernier geste, Tab sort du panneau");
        w.press("enter", cx);
        // Maj+Tab depuis le contrôle suivant revient au dernier geste ; Entrée l'active.
        w.press("shift-tab", cx);
        assert!(in_panel(w, cx), "Maj+Tab revient au dernier geste");
        w.press("enter", cx);
        // Maj+Tab depuis le premier geste sort vers le contrôle précédent.
        enter_panel(w, cx);
        w.press("shift-tab", cx);
        assert!(!in_panel(w, cx) && !in_terminal(w, cx), "Maj+Tab depuis le premier geste sort du panneau");
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(*pressed.borrow(), ["outside-after", "outside-before"], "les contrôles voisins sont atteints, dans cet ordre");
    assert_eq!(approval(&store, "cleanup", cx), Some(ApprovalState::Approved), "Maj+Tab depuis le contrôle suivant va au dernier geste");
    assert_eq!(before(cx), runs, "aucune exécution lancée ni arrêtée par la navigation");

    cx.update_window(window, |_, w, cx| {
        let in_terminal = |w: &Window, cx: &App| terminal.read(cx).focus.is_focused(w);
        let in_panel = |w: &Window, cx: &App| panel.read(cx).contains_focus(w, cx);
        enter_panel(w, cx);
        assert!(in_panel(w, cx));
        w.press("escape", cx);
        assert!(in_terminal(w, cx) && !in_panel(w, cx), "Échap rend le focus au terminal");
        w.press("tab", cx);
        assert!(in_terminal(w, cx), "puis Tab va de nouveau au shell");
        with_language(Language::French, || {
            enter_panel(w, cx);
            w.press("escape", cx);
            assert!(in_terminal(w, cx), "Échap, interface française");
        });
    })
    .unwrap();
    assert_eq!(before(cx), runs);
}
