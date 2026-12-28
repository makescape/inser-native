//! Les deux vraies fenêtres, sur le TestPlatform en mémoire de GPUI. Aucun événement système.

use std::path::PathBuf;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, VisualTestContext, px, size};
use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    HarnessClient,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, View};
use inser_editor::EditorHandle;
use inser_ui::actions::{OpenFolderAlone, ShowGit, SwitchToAgents, ToggleMode};
use inser_ui::mode::AppMode;
use inser_ui::tokens::Template;

use super::{Mode, Shell};
use crate::agents_window::AgentsWindow;
use crate::state::{OpenWindows, load_windows};
use crate::windows;

/// Les vues chargent ui.json et le catalogue SSH à leur création. Isoler ces chemins dans
/// un processus enfant sans changer l'environnement des autres tests du binaire.
fn isolated() -> bool {
    const CHILD: &str = "INSER_NAVIGATION_TEST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    // Un dossier par test : ils tournent en parallèle dans le même processus.
    let test = std::thread::current().name().unwrap().replace("::", "-");
    let dir = std::env::temp_dir().join(format!("inser-nav-{}-{test}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([std::thread::current().name().unwrap(), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("INSER_DATA_DIR", &dir)
        .env("INSER_SSH_HOME", &dir)
        .env("INSER_HARNESS", "mock")
        .env("INSER_MOCK_APP_UPDATE", "empty")
        .output();
    std::fs::remove_dir_all(&dir).unwrap();
    let out = output.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    false
}

fn ui_path() -> PathBuf {
    inser_ui::core::paths().data_dir.unwrap().join("ui.json")
}

/// Lance l'application avec ces fenêtres, à la taille minimale.
fn start(cx: &mut TestAppContext, front: Mode, both: bool) {
    start_on(cx, front, both, MockHarness::new(MockOptions::instant()));
}

/// Comme [`start`], sur ce moteur simulé.
fn start_on(cx: &mut TestAppContext, front: Mode, both: bool, engine: MockHarness) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        inser_ui::core::CoreHandle::init(inser_ui::core::paths(), cx).unwrap();
        inser_ui::workspace::WorkspaceHandle::init(cx);
        crate::keymap::init(cx);
        inser_remote::init(cx);
        inser_lsp::init(cx);
        inser_terminal::init(cx);
        inser_workbench::init(cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(engine)));
        inser_agents::init(cx);
        inser_agents_ui::init(cx);
        inser_agents_settings::init(cx);
        inser_agents_shell::init(cx);
        inser_agents_shell::set_settings_factory(cx, |w, cx| inser_agents_shell::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(w, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(w, cx)).into()),
        });
        inser_editor::init_with(inser_editor::Startup::Nothing, cx);
        crate::keymap::finish(cx);
        windows::init(Some(ui_path()), cx);
        windows::start(OpenWindows { front, both }, cx);
    });
    settle(cx);
}

/// La fenêtre de `mode`, si elle est ouverte.
fn window(cx: &mut TestAppContext, mode: Mode) -> Option<AnyWindowHandle> {
    cx.update(|cx| windows::handle(mode, cx))
}

fn opened(cx: &mut TestAppContext, mode: Mode) -> AnyWindowHandle {
    window(cx, mode).unwrap_or_else(|| panic!("{mode:?} n'est pas ouverte"))
}

/// Laisse finir les tâches, puis dessine les fenêtres ouvertes à la taille minimale.
fn settle(cx: &mut TestAppContext) {
    cx.run_until_parked();
    for mode in [Mode::Agents, Mode::Editor] {
        if let Some(w) = window(cx, mode) {
            cx.simulate_window_resize(w, size(px(720.), px(480.)));
            cx.update_window(w, |_, w, cx| w.render_frame(cx)).unwrap();
        }
    }
    cx.run_until_parked();
}

fn click(cx: &mut TestAppContext, mode: Mode, id: &'static str) {
    let w = opened(cx, mode);
    cx.update_window(w, |_, w, cx| w.click(id, cx)).unwrap();
    settle(cx);
}

fn press(cx: &mut TestAppContext, mode: Mode, keys: &str) {
    let keys = inser_ui::keys::keystrokes_for(keys, cfg!(target_os = "macos"));
    let w = opened(cx, mode);
    cx.update_window(w, |_, w, cx| w.press(&keys, cx)).unwrap();
    settle(cx);
}

fn dispatch(cx: &mut TestAppContext, mode: Mode, action: impl gpui_kit::Action) {
    let w = opened(cx, mode);
    cx.update_window(w, |_, w, cx| w.dispatch_action(Box::new(action), cx)).unwrap();
    settle(cx);
}

/// Le bouton Fermer de la fenêtre, garde comprise ; vrai si elle s'est fermée.
fn close(cx: &mut TestAppContext, mode: Mode) -> bool {
    let w = opened(cx, mode);
    if !VisualTestContext::from_window(w, cx).simulate_close() {
        return false;
    }
    // Le système retire ensuite la fenêtre ; une autre passe devant.
    cx.update_window(w, |_, w, _| w.remove_window()).unwrap();
    settle(cx);
    if let Some(other) = window(cx, mode.other()) {
        cx.update_window(other, |_, w, _| w.activate_window()).unwrap();
        settle(cx);
    }
    window(cx, mode).is_none()
}

fn shell(cx: &mut TestAppContext) -> gpui_kit::Entity<Shell> {
    let w = opened(cx, Mode::Editor);
    cx.update_window(w, |_, w, cx| w.root::<gpui_kit::base::Root>().flatten().unwrap().read(cx).view().clone())
        .unwrap()
        .downcast()
        .unwrap()
}

fn agents(cx: &mut TestAppContext) -> gpui_kit::Entity<AgentsWindow> {
    let w = opened(cx, Mode::Agents);
    cx.update_window(w, |_, w, cx| w.root::<gpui_kit::base::Root>().flatten().unwrap().read(cx).view().clone())
        .unwrap()
        .downcast()
        .unwrap()
}

/// Qui est devant : la fenêtre active de la plateforme et le mode que lisent les fonctionnalités.
fn front(cx: &mut TestAppContext) -> Mode {
    // La plateforme de test ne donne pas de première image : la fenêtre s'active par la sécurité.
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    settle(cx);
    let (active, agents) = cx.update(|cx| (cx.active_window(), AppMode::is_agents(cx)));
    let mode = if agents { Mode::Agents } else { Mode::Editor };
    assert_eq!(active, window(cx, mode), "la fenêtre active est celle du mode");
    mode
}

#[gpui_kit::test]
fn chaque_mode_a_sa_fenetre(cx: &mut TestAppContext) {
    if !isolated() {
        return;
    }
    start(cx, Mode::Agents, false);
    assert_eq!(front(cx), Mode::Agents);
    assert!(window(cx, Mode::Editor).is_none());
    let first = opened(cx, Mode::Agents);
    // Un seul bouton « IDE » : dans la barre latérale (au pied dans Studio, sous Board en Classique) ;
    // dans la barre de titre quand elle ne le montre pas.
    let store = cx.update(AgentsStore::global);
    for template in [Template::Studio, Template::Classic] {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = template));
        for settings in [false, true, false] {
            store.update(cx, |s, cx| if settings { s.open_settings(None, cx) } else { s.close_settings(cx) });
            settle(cx);
            cx.update_window(first, |_, w, _| {
                assert!(w.try_find("mode-agents").is_none(), "pas de bouton vers sa propre fenêtre");
                assert_eq!(w.find_all("mode-editor").len(), 1, "{template:?}, réglages : {settings}");
                let ide = w.find("mode-editor");
                assert_eq!((ide.role(), ide.label()), (Some(Role::Button), Some("Open in IDE")));
                let (y, title) = (ide.bounds().center().y, w.find("agents-tb-nav").bounds().center().y);
                match (settings, template) {
                    (true, _) => assert_eq!(y, title, "{template:?}"),
                    (false, Template::Studio) => assert_eq!(y, w.find("agents-nav-usage").bounds().center().y),
                    (false, Template::Classic) => assert!(ide.bounds().top() >= w.find("agents-nav-board").bounds().bottom()),
                }
            })
            .unwrap();
        }
    }

    // Le bouton ouvre l'autre ; elle passe devant, la première reste ouverte.
    click(cx, Mode::Agents, "mode-editor");
    assert_eq!(front(cx), Mode::Editor);
    assert_eq!(opened(cx, Mode::Agents), first);
    assert!(cx.update(|cx| AppMode::agents_open(cx)), "Agents reste à jour derrière l'éditeur");
    assert_eq!(load_windows(Some(&ui_path())), OpenWindows { front: Mode::Editor, both: true });

    // Il la ramène ensuite devant, sans en ouvrir une autre.
    let second = opened(cx, Mode::Editor);
    click(cx, Mode::Editor, "mode-agents");
    assert_eq!(front(cx), Mode::Agents);
    click(cx, Mode::Agents, "mode-editor");
    assert_eq!((front(cx), opened(cx, Mode::Editor)), (Mode::Editor, second));
    assert_eq!(cx.update(|cx| cx.windows().len()), 2);
    press(cx, Mode::Editor, "ctrl-shift-a");
    assert_eq!(front(cx), Mode::Agents);
    press(cx, Mode::Agents, "ctrl-shift-a");
    assert_eq!(front(cx), Mode::Editor);

    // Une vue de l'éditeur demandée depuis Agents s'affiche dans la sienne.
    dispatch(cx, Mode::Editor, SwitchToAgents);
    dispatch(cx, Mode::Agents, ShowGit);
    assert_eq!(front(cx), Mode::Editor);
    assert_eq!(shell(cx).read_with(cx, |s, _| s.sidebar_view), crate::slots::SidebarView::Git);

    // Fermer l'une laisse l'autre, et la rouvrir est toujours possible.
    assert!(close(cx, Mode::Agents));
    assert_eq!(front(cx), Mode::Editor);
    assert!(!cx.update(|cx| AppMode::agents_open(cx)));
    assert_eq!(load_windows(Some(&ui_path())), OpenWindows { front: Mode::Editor, both: false });
    dispatch(cx, Mode::Editor, ToggleMode);
    assert_eq!(front(cx), Mode::Agents);
    // Une notification cliquée rouvre Agents, même fermée.
    assert!(close(cx, Mode::Agents));
    let store = cx.update(AgentsStore::global);
    store.update(cx, |_, cx| cx.emit(inser_agents::store::AgentsEvent::FocusMain));
    settle(cx);
    assert_eq!(front(cx), Mode::Agents);
    assert!(close(cx, Mode::Editor));
    assert_eq!(front(cx), Mode::Agents);
    // La dernière fermée est celle qui se rouvrira.
    assert!(close(cx, Mode::Agents));
    assert_eq!(load_windows(Some(&ui_path())), OpenWindows { front: Mode::Agents, both: false });
}

#[gpui_kit::test]
fn les_deux_fenetres_se_rouvrent_au_lancement(cx: &mut TestAppContext) {
    if !isolated() {
        return;
    }
    start(cx, Mode::Editor, true);
    assert_eq!(front(cx), Mode::Editor);
    assert!(window(cx, Mode::Agents).is_some());
    // Chacune ses couleurs, composants de gpui-kit compris, dans l'ordre où elles se dessinent.
    for mode in [Mode::Agents, Mode::Editor, Mode::Agents] {
        let w = opened(cx, mode);
        cx.update_window(w, |_, w, cx| {
            w.render_frame(cx);
            let surface = if mode == Mode::Agents { inser_ui::appearance::Surface::Agents } else { inser_ui::appearance::Surface::Editor };
            assert_eq!(inser_ui::appearance::surface(cx), surface);
        })
        .unwrap();
    }
}

/// Fermer l'éditeur ne perd ni le texte non enregistré, ni les onglets, ni la disposition ; quitter
/// demande toujours confirmation.
#[gpui_kit::test]
async fn fermer_l_editeur_garde_les_modifications(cx: &mut TestAppContext) {
    if !isolated() {
        return;
    }
    cx.executor().allow_parking();
    let dir = ui_path().with_file_name("projet");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("note.txt"), "sur le disque").unwrap();
    start(cx, Mode::Agents, false);
    assert_eq!(front(cx), Mode::Agents);

    // Le dossier demandé par Agents s'ouvre dans la fenêtre de l'éditeur.
    let path = dir.to_string_lossy().into_owned();
    let editor = cx.update(|cx| EditorHandle::get(cx));
    let wait = async |cx: &mut TestAppContext, what: &str, ready: &dyn Fn(&mut TestAppContext) -> bool| {
        for _ in 0..200 {
            settle(cx);
            if ready(cx) {
                return;
            }
            cx.background_executor.timer(std::time::Duration::from_millis(10)).await;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{what}");
    };
    dispatch(cx, Mode::Agents, OpenFolderAlone { path: path.clone() });
    wait(cx, "fenêtre ouverte", &|cx| window(cx, Mode::Editor).is_some()).await;
    editor.read_with(cx, |s, _| assert!(s.folders.iter().any(|f| f.status == inser_ui::workspace::FolderStatus::Mounted)));
    assert_eq!(front(cx), Mode::Editor);
    let file = editor.read_with(cx, |s, _| inser_ui::workspace::FileKey {
        machine: s.folders[0].machine.clone(),
        path: format!("{}/note.txt", s.folders[0].path),
    });
    editor.update(cx, |s, cx| s.open_file(file.clone(), None, cx)).detach();
    wait(cx, "fichier ouvert", &|cx| editor.read_with(cx, |s, cx| s.buffer_text(&file, cx).is_some())).await;
    editor.update(cx, |s, cx| s.request_focus(cx));
    settle(cx);
    press(cx, Mode::Editor, "home");
    let w = opened(cx, Mode::Editor);
    cx.update_window(w, |_, w, cx| w.input("pas enregistré, ", cx)).unwrap();
    settle(cx);
    let text = |cx: &mut TestAppContext| editor.read_with(cx, |s, cx| s.buffer_text(&file, cx)).unwrap();
    let edited = text(cx);
    assert!(edited.contains("pas enregistré") && edited.contains("sur le disque"), "{edited}");
    press(cx, Mode::Editor, "ctrl-b");
    assert!(!shell(cx).read_with(cx, |s, _| s.sidebar_open));

    // Agents reste ouverte : rien n'est perdu, donc rien n'est demandé.
    assert!(close(cx, Mode::Editor));
    assert!(!cx.has_pending_prompt());
    assert_eq!(text(cx), edited);
    // Le même dossier : l'éditeur revient tel quel, sans proposer d'abandonner quoi que ce soit.
    dispatch(cx, Mode::Agents, OpenFolderAlone { path });
    settle(cx);
    assert!(!cx.has_pending_prompt());
    assert_eq!(front(cx), Mode::Editor);
    assert_eq!(text(cx), edited);
    assert!(!shell(cx).read_with(cx, |s, _| s.sidebar_open), "la disposition revient");
    // Et le texte se modifie encore, dans la nouvelle fenêtre.
    editor.update(cx, |s, cx| s.request_focus(cx));
    settle(cx);
    let w = opened(cx, Mode::Editor);
    cx.update_window(w, |_, w, cx| w.input("encore ", cx)).unwrap();
    settle(cx);
    assert!(text(cx).contains("encore "), "{}", text(cx));

    // La dernière fenêtre, elle, demande confirmation.
    assert!(close(cx, Mode::Agents));
    assert!(!close(cx, Mode::Editor));
    assert!(cx.has_pending_prompt());
    assert_eq!(std::fs::read_to_string(dir.join("note.txt")).unwrap(), "sur le disque");
}

/// Le bouton « IDE » montre l'éditeur une fois le dossier de la session en place, jamais avant : ni l'espace
/// de travail précédent, ni un espace vide. Un dossier fermé revient avec ses onglets.
#[gpui_kit::test]
async fn le_bouton_ide_montre_le_dossier_deja_ouvert(cx: &mut TestAppContext) {
    use futures::{FutureExt as _, channel::oneshot};
    use inser_ui::workspace::{FileKey, FolderStatus};
    use std::sync::{Arc, Mutex};
    if !isolated() {
        return;
    }
    cx.executor().allow_parking();
    let dir = ui_path().with_file_name("projet");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap().to_string_lossy().into_owned();
    std::fs::write(format!("{dir}/note.txt"), "bonjour").unwrap();

    // Le moteur ne dit où travaille la session qu'à l'ouverture de cette vanne.
    let gate: Arc<Mutex<Option<oneshot::Receiver<()>>>> = Default::default();
    let engine = MockHarness::new(MockOptions::instant());
    let (held, repo) = (gate.clone(), dir.clone());
    engine.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let created = params["kind"] == "task.created";
        let wait = if created { held.lock().unwrap().take() } else { None };
        let events = if created {
            serde_json::json!([{ "seq": 1, "taskId": "s", "turn": null, "tsMs": 0, "kind": "task.created",
                "payload": { "repo": repo, "inPlace": true } }])
        } else {
            serde_json::json!([])
        };
        async move {
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            Ok(events)
        }
        .boxed()
    })));
    start_on(cx, Mode::Agents, false, engine);
    assert_eq!(front(cx), Mode::Agents);
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| {
        s.tasks.insert("s".into(), serde_json::from_value(serde_json::json!({
            "taskId": "s", "repo": dir, "engine": "codex", "state": "idle" })).unwrap());
        s.open_session("s", false, cx);
    });
    settle(cx);
    let editor = cx.update(|cx| EditorHandle::get(cx));
    let wait = async |cx: &mut TestAppContext, what: &str, ready: &dyn Fn(&mut TestAppContext) -> bool| {
        for _ in 0..200 {
            settle(cx);
            if ready(cx) {
                return;
            }
            cx.background_executor.timer(std::time::Duration::from_millis(10)).await;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{what}");
    };
    let hold = || {
        let (open, wait) = oneshot::channel();
        *gate.lock().unwrap() = Some(wait);
        open
    };
    let ready = |cx: &mut TestAppContext| {
        editor.read_with(cx, |s, _| {
            s.folders.len() == 1 && s.folders[0].path == dir && s.folders[0].status == FolderStatus::Mounted
                && s.children.contains_key(&FileKey::local(&dir))
        })
    };

    // Fenêtre fermée : elle ne s'ouvre qu'avec son dossier et son arbre.
    let open = hold();
    click(cx, Mode::Agents, "mode-editor");
    assert!(window(cx, Mode::Editor).is_none(), "le dossier n'est pas encore connu");
    open.send(()).unwrap();
    wait(cx, "IDE ouvert", &|cx| window(cx, Mode::Editor).is_some()).await;
    assert!(ready(cx), "la fenêtre s'ouvre sur son dossier");
    assert_eq!(front(cx), Mode::Editor);
    let file = FileKey::local(format!("{dir}/note.txt"));
    editor.update(cx, |s, cx| s.open_file(file.clone(), None, cx)).detach();
    wait(cx, "fichier ouvert", &|cx| editor.read_with(cx, |s, cx| s.buffer_text(&file, cx).is_some())).await;

    // La croix du dossier : l'espace de travail devient vide, le dossier reste dans les récents.
    let id = editor.read_with(cx, |s, _| s.folders[0].id);
    click(cx, Mode::Editor, format!("root-remove-{id}").leak());
    let paths = |cx: &mut TestAppContext| {
        editor.read_with(cx, |s, _| s.recents.iter().map(|w| w.folders.iter().map(|f| f.spec.path().to_owned()).collect()).collect::<Vec<Vec<_>>>())
    };
    editor.read_with(cx, |s, _| assert!(s.info.is_some() && s.folders.is_empty() && s.buffers.is_empty()));
    assert_eq!(paths(cx), [[dir.clone()]]);

    // Fenêtre déjà ouverte : Agents reste devant tant que le dossier n'est pas revenu, avec ses onglets.
    dispatch(cx, Mode::Editor, SwitchToAgents);
    let open = hold();
    click(cx, Mode::Agents, "mode-editor");
    assert_eq!(front(cx), Mode::Agents, "l'espace vide ne passe pas devant");
    open.send(()).unwrap();
    wait(cx, "IDE devant", &|cx| !cx.update(|cx| AppMode::is_agents(cx))).await;
    assert!(ready(cx), "la fenêtre passe devant avec son dossier");
    wait(cx, "onglet revenu", &|cx| editor.read_with(cx, |s, cx| s.buffer_text(&file, cx).is_some())).await;

    // Fermé puis ajouté : le même espace de travail revient, sans doublon dans les récents.
    let id = editor.read_with(cx, |s, _| s.folders[0].id);
    click(cx, Mode::Editor, format!("root-remove-{id}").leak());
    let spec = inser_editor::model::FolderSpec::Local { path: dir.clone() };
    editor.update(cx, |s, cx| s.add_folder(spec, cx)).detach();
    wait(cx, "dossier ajouté", &|cx| ready(cx)).await;
    editor.update(cx, |s, cx| s.refresh_recents(cx));
    assert_eq!(paths(cx), [[dir.clone()]]);

    // Des modifications non enregistrées : la question se pose dans l'éditeur, devant. Refusée, rien ne change.
    wait(cx, "onglet revenu", &|cx| editor.read_with(cx, |s, cx| s.buffer_text(&file, cx).is_some())).await;
    editor.update(cx, |s, cx| s.request_focus(cx));
    settle(cx);
    let w = opened(cx, Mode::Editor);
    cx.update_window(w, |_, w, cx| w.input("modifié ", cx)).unwrap();
    settle(cx);
    assert!(editor.read_with(cx, |s, _| s.has_unsaved()));
    // La croix de l'onglet et celle du dossier demandent aussi avant de jeter le texte.
    let id = editor.read_with(cx, |s, _| s.folders[0].id);
    let root: &'static str = format!("root-remove-{id}").leak();
    for (button, what) in [(None, "onglet"), (Some(root), "dossier")] {
        match button {
            Some(id) => click(cx, Mode::Editor, id),
            None => press(cx, Mode::Editor, "ctrl-w"),
        }
        assert!(cx.has_pending_prompt(), "{what}");
        cx.simulate_prompt_answer("Cancel");
        settle(cx);
        assert!(ready(cx) && editor.read_with(cx, |s, _| s.has_unsaved()), "{what}");
    }
    let other = ui_path().with_file_name("autre");
    std::fs::create_dir_all(&other).unwrap();
    dispatch(cx, Mode::Editor, SwitchToAgents);
    dispatch(cx, Mode::Agents, OpenFolderAlone { path: other.to_string_lossy().into_owned() });
    assert_eq!(front(cx), Mode::Editor);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    settle(cx);
    assert!(ready(cx) && editor.read_with(cx, |s, cx| s.buffer_text(&file, cx)).unwrap().contains("modifié"));

    // Un moteur muet ne laisse pas le bouton sans effet : l'IDE s'ouvre tel quel et le dit.
    dispatch(cx, Mode::Editor, SwitchToAgents);
    let _muet = hold();
    click(cx, Mode::Agents, "mode-editor");
    assert_eq!(front(cx), Mode::Agents);
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    settle(cx);
    assert_eq!(front(cx), Mode::Editor);
    editor.read_with(cx, |s, _| assert!(s.error.as_deref().is_some_and(|e| e.contains("did not answer")), "{:?}", s.error));
}

/// Une action partie d'un menu ou d'un raccourci tient encore la fenêtre : la question de Quitter, un dialogue
/// ou le choix d'un dossier distant s'y ouvrent quand même.
#[gpui_kit::test]
async fn une_action_globale_atteint_sa_fenetre(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use inser_remote::model::{ConnStatus, Connection, Target};
    if !isolated() {
        return;
    }
    cx.executor().allow_parking();
    let dir = ui_path().with_file_name("projet");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap().to_string_lossy().into_owned();
    std::fs::write(format!("{dir}/note.txt"), "bonjour").unwrap();
    start(cx, Mode::Editor, false);
    assert_eq!(front(cx), Mode::Editor);
    cx.update(crate::menus::init);
    let window = opened(cx, Mode::Editor);
    let editor = cx.update(|cx| EditorHandle::get(cx));
    let spec = inser_editor::model::FolderSpec::Local { path: dir.clone() };
    editor.update(cx, |s, cx| s.open_folder_alone(spec, cx)).await;
    let file = inser_ui::workspace::FileKey::local(format!("{dir}/note.txt"));
    editor.update(cx, |s, cx| s.open_file(file, None, cx)).await;
    editor.update(cx, |s, cx| s.request_focus(cx));
    settle(cx);

    let dialog = |cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| w.has_active_dialog(cx)).unwrap();
    dispatch(cx, Mode::Editor, inser_editor::actions::SaveWorkspaceAs);
    assert!(dialog(cx), "nom du workspace");
    cx.update_window(window, |_, w, cx| w.close_dialog(cx)).unwrap();
    editor.update(cx, |s, cx| s.request_focus(cx));
    settle(cx);

    cx.update_window(window, |_, w, cx| w.input("modifié ", cx)).unwrap();
    settle(cx);
    assert!(editor.read_with(cx, |s, _| s.has_unsaved()));
    if cfg!(target_os = "macos") {
        dispatch(cx, Mode::Editor, crate::menus::Quit);
        assert!(cx.has_pending_prompt(), "quitter perdrait le texte");
        cx.simulate_prompt_answer("Cancel");
        settle(cx);
    }

    // Connecté en SSH, Ctrl+O choisit le dossier sur la machine distante.
    let remote = cx.update(|cx| inser_remote::RemoteHandle::get(cx));
    remote.update(cx, |r, cx| {
        r.connections = vec![Connection {
            session: 1,
            machine: "ssh:dev@hote:22".into(),
            info: inser_core::backend::ssh::SessionInfo {
                alias: "hote".into(), host: "192.0.2.1".into(), port: 22, user: "dev".into(), home: "/home/dev".into() },
            target: Target::host("hote"),
            status: ConnStatus::Connected,
            lost_message: None,
        }];
        cx.notify();
    });
    dispatch(cx, Mode::Editor, inser_ui::actions::OpenFolder);
    assert!(remote.read_with(cx, |r, _| r.picker.is_some()) && dialog(cx), "dossier distant");
}

#[gpui_kit::test]
fn historique_brouillon_et_barre_etroite(cx: &mut TestAppContext) {
    if !isolated() {
        return;
    }
    start(cx, Mode::Editor, true);
    let editor = shell(cx);
    let w = opened(cx, Mode::Editor);
    cx.update_window(w, |_, w, _| {
        assert_eq!(w.find("tb-back").disabled(), Some(true));
        assert_eq!(w.find("tb-forward").disabled(), Some(true));
    })
    .unwrap();
    let settings = |cx: &mut TestAppContext| editor.read_with(cx, |s, _| s.settings_open);
    press(cx, Mode::Editor, "ctrl-,");
    assert!(settings(cx));
    click(cx, Mode::Editor, "tb-back");
    assert!(!settings(cx));
    click(cx, Mode::Editor, "tb-forward");
    assert!(settings(cx));
    click(cx, Mode::Editor, "tb-back");

    let store = cx.update(AgentsStore::global);
    let drafts = cx.update(DraftsStore::global);
    let w = opened(cx, Mode::Agents);
    let draft = "brouillon";
    click(cx, Mode::Editor, "mode-agents");
    cx.update_window(w, |_, w, cx| w.input(draft, cx)).unwrap();
    settle(cx);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), draft);
    let input = cx.update_window(w, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    // Chaque fenêtre garde son champ actif.
    click(cx, Mode::Agents, "mode-editor");
    click(cx, Mode::Editor, "mode-agents");
    cx.update_window(w, |_, w, _| assert!(input.is_focused(w))).unwrap();
    // Dans la barre de titre, le bouton est un arrêt de Tab.
    store.update(cx, |s, cx| s.open_settings(None, cx));
    settle(cx);
    let switch = agents(cx).read_with(cx, |a, _| a.switch_focus().clone());
    cx.update_window(w, |_, w, cx| w.focus(&switch, cx)).unwrap();
    press(cx, Mode::Agents, "enter");
    assert_eq!(front(cx), Mode::Editor);
    click(cx, Mode::Editor, "mode-agents");
    store.update(cx, |s, cx| s.close_settings(cx));
    settle(cx);

    store.update(cx, |s, cx| s.show_board(cx));
    settle(cx);
    let view = |cx: &mut TestAppContext| store.read_with(cx, |s, _| s.view);
    click(cx, Mode::Agents, "tb-back");
    assert_eq!(view(cx), View::Sessions);
    press(cx, Mode::Agents, "ctrl-alt-right");
    assert_eq!(view(cx), View::Board);
    press(cx, Mode::Agents, "ctrl-,");
    assert_eq!(view(cx), View::Settings);
    // L'historique de l'éditeur n'est pas celui d'Agents.
    click(cx, Mode::Editor, "tb-forward");
    assert!(settings(cx));
    assert_eq!(view(cx), View::Settings);
    click(cx, Mode::Agents, "tb-back");
    click(cx, Mode::Agents, "tb-back");
    assert_eq!(view(cx), View::Sessions);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), draft);

    // Le contrôle qui a le clavier disparaît, comme « Arrêter ce sous-agent » une fois cliqué : les
    // raccourcis de la fenêtre répondent toujours. Ici, le bouton « IDE », montré dans les réglages.
    store.update(cx, |s, cx| s.open_settings(None, cx));
    settle(cx);
    cx.update_window(w, |_, w, cx| w.focus(&switch, cx)).unwrap();
    settle(cx);
    store.update(cx, |s, cx| s.close_settings(cx));
    settle(cx);
    assert_ne!(view(cx), View::Settings);
    cx.update_window(w, |_, w, _| assert!(!switch.is_rendered(w))).unwrap();
    press(cx, Mode::Agents, "ctrl-,");
    assert_eq!(view(cx), View::Settings);

    // Studio range la barre de titre au-dessus de la barre latérale. Dans les réglages, elle porte le
    // bouton « IDE » : il garde son nom tant qu'il tient, l'historique s'efface d'abord.
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = Template::Studio));
    store.update(cx, |s, cx| s.open_settings(None, cx));
    for (width, font, named, arrows) in [(224., 13, true, true), (224., 17, true, false), (260., 17, true, true)] {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = font));
        store.update(cx, |s, cx| s.set_nav_width(width, cx));
        settle(cx);
        cx.update_window(w, |_, w, cx| {
            if !inser_agents_shell::bar_floats(cx) {
                return;
            }
            let switch = w.find("mode-editor").bounds();
            assert_eq!(switch.size.width > px(40.), named, "{width} px, police {font} : {switch:?}");
            assert_eq!(w.try_find("tb-back").is_some(), arrows, "{width} px, police {font}");
            let center = px(inser_agents_shell::bar_center(cx));
            for id in ["agents-tb-nav", "mode-editor"].into_iter().chain(arrows.then_some("tb-forward")) {
                assert_eq!(w.find(id).bounds().center().y, center, "{id}");
            }
            if arrows {
                assert!(switch.right() <= w.find("tb-back").bounds().left());
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn barre_d_etat_absente_sans_dossier(cx: &mut TestAppContext) {
    use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};
    if !isolated() {
        return;
    }
    start(cx, Mode::Editor, false);
    let window = opened(cx, Mode::Editor);
    let shown = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            // Les réglages sont en bas de la carte de la barre d'activités.
            (w.try_find("status-bar").is_some(), w.find("st-settings").bounds().bottom())
        })
        .unwrap()
    };
    let (bar, low) = shown(cx);
    assert!(!bar);
    let folder = Folder {
        id: 1,
        root: FileKey::local(std::env::temp_dir().to_string_lossy()),
        name: "projet".into(),
        status: FolderStatus::Mounted,
        remote: None,
        error: None,
    };
    let workspace = cx.update(|cx| WorkspaceHandle::get(cx));
    workspace.update(cx, |w, cx| {
        w.folders = vec![folder];
        cx.notify();
    });
    let (bar, high) = shown(cx);
    assert!(bar);
    assert_eq!(low - high, px(inser_ui::vscode::STATUS_BAR - inser_ui::vscode::GAP));
    workspace.update(cx, |w, cx| {
        w.folders.clear();
        cx.notify();
    });
    assert_eq!(shown(cx), (false, low));
}

/// Une machine SSH connectée prend le fond plein de VS Code dans la barre d'état. GPUI abandonne le
/// processus de debug quand un élément reçoit deux styles de survol : cette pastille en avait deux.
#[gpui_kit::test]
fn barre_d_etat_avec_une_machine_ssh(cx: &mut TestAppContext) {
    use inser_remote::model::{ConnStatus, Connection, Target};
    use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};
    if !isolated() {
        return;
    }
    start(cx, Mode::Editor, false);
    let window = opened(cx, Mode::Editor);
    let remote = cx.update(|cx| inser_remote::RemoteHandle::get(cx));
    cx.update(|cx| WorkspaceHandle::get(cx)).update(cx, |w, cx| {
        w.folders = vec![Folder {
            id: 1,
            root: FileKey::local(std::env::temp_dir().to_string_lossy()),
            name: "projet".into(),
            status: FolderStatus::Mounted,
            remote: None,
            error: None,
        }];
        cx.notify();
    });
    for count in 1..=3 {
        for status in [ConnStatus::Connected, ConnStatus::Lost] {
            remote.update(cx, |r, cx| {
                r.connections = (0..count)
                    .map(|n| Connection {
                        session: n,
                        machine: format!("ssh:dev@hote{n}:22"),
                        info: inser_core::backend::ssh::SessionInfo {
                            alias: format!("hote{n}"),
                            host: "192.0.2.1".into(),
                            port: 22,
                            user: "dev".into(),
                            home: "/home/dev".into(),
                        },
                        target: Target::host(format!("hote{n}")),
                        status,
                        lost_message: None,
                    })
                    .collect();
                cx.notify();
            });
            settle(cx);
            cx.update_window(window, |_, w, _| assert!(w.try_find("status-bar").is_some(), "{count} {status:?}")).unwrap();
        }
    }
}

/// Se connecter à un hôte SSH n'ouvre aucun dialogue et ne déplace rien : l'attente est sur sa ligne.
/// L'abandonner rend la main tout de suite, même si l'hôte ne répond pas. Une question se ferme d'un
/// clic dehors, sans laisser de cadre vide.
#[gpui_kit::test]
fn connexion_ssh_sur_la_ligne_de_l_hote(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use inser_remote::model::{OpenMode, Target};
    use std::net::TcpListener;
    if !isolated() {
        return;
    }
    cx.executor().allow_parking();
    // Un hôte qui accepte la connexion et ne dit rien ; un autre qui la refuse.
    let mute = TcpListener::bind("127.0.0.1:0").unwrap();
    let mute_port = mute.local_addr().unwrap().port();
    let closed_port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    start(cx, Mode::Editor, false);
    dispatch(cx, Mode::Editor, inser_ui::actions::ShowRemote);
    let window = opened(cx, Mode::Editor);
    let remote = cx.update(|cx| inser_remote::RemoteHandle::get(cx));
    let connect = |host: &str, cx: &mut TestAppContext| {
        remote.update(cx, |r, cx| r.connect(Target::host(host), host.into(), None, OpenMode::Replace, cx));
        settle(cx);
    };
    let pending = |cx: &mut TestAppContext| remote.read_with(cx, |r, _| r.pending().into_iter().map(|p| p.label).collect::<Vec<_>>());
    let dialog = |cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| w.has_active_dialog(cx)).unwrap();

    let (first, second) = (format!("a@127.0.0.1:{mute_port}"), format!("b@127.0.0.1:{mute_port}"));
    connect(&first, cx);
    assert_eq!(pending(cx), std::slice::from_ref(&first));
    assert!(!dialog(cx));
    cx.update_window(window, |_, w, _| assert!(w.try_find("status-bar").is_none())).unwrap();
    // Le dernier hôte choisi l'emporte.
    connect(&second, cx);
    assert_eq!(pending(cx), std::slice::from_ref(&second));
    let cancel: &'static str = format!("cancel-{}", Target::host(second.clone()).key()).leak();
    click(cx, Mode::Editor, cancel);
    assert!(pending(cx).is_empty());
    // L'abandon libère la cible : un nouvel essai repart sans attendre l'ancien.
    connect(&second, cx);
    assert_eq!(pending(cx), [second]);
    click(cx, Mode::Editor, cancel);

    // « Reconnecter », sur un dossier hors ligne de l'explorateur, relance la connexion.
    let editor = cx.update(|cx| EditorHandle::get(cx));
    let remote_tag = inser_ui::workspace::RemoteTag { alias: "127.0.0.1".into(), user: "c".into(), host: "127.0.0.1".into(), port: mute_port };
    let spec = inser_editor::model::FolderSpec::Ssh { path: "/srv".into(), remote: remote_tag, machine: None };
    editor.update(cx, |s, cx| s.add_folder(spec, cx)).detach();
    dispatch(cx, Mode::Editor, inser_ui::actions::ShowExplorer);
    assert_eq!(pending(cx).len(), 1);
    let (id, machine) = editor.read_with(cx, |s, _| (s.folders[0].id, s.folders[0].machine.clone()));
    let stop = |cx: &mut TestAppContext| {
        let key = remote.read_with(cx, |r, _| r.pending()[0].target.key());
        remote.update(cx, |r, cx| r.cancel_connect(&key, cx));
        editor.update(cx, |s, cx| s.set_machine_offline(&machine, None, cx));
        settle(cx);
        assert!(pending(cx).is_empty());
    };
    stop(cx);
    click(cx, Mode::Editor, format!("status-reconnect-{id}").leak());
    editor.read_with(cx, |s, _| assert_eq!((s.folders[0].status, &s.folders[0].error), (inser_ui::workspace::FolderStatus::Mounting, &None)));
    assert_eq!(pending(cx).len(), 1);
    stop(cx);
    editor.update(cx, |s, cx| s.remove_folders(vec![id], cx)).detach();
    dispatch(cx, Mode::Editor, inser_ui::actions::ShowRemote);

    connect(&format!("a@127.0.0.1:{closed_port}"), cx);
    let asked = |cx: &mut TestAppContext| remote.read_with(cx, |r, _| r.flow.is_some());
    for _ in 0..200 {
        if asked(cx) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        settle(cx);
    }
    settle(cx);
    assert!(asked(cx) && dialog(cx));
    assert!(pending(cx).is_empty(), "une connexion refusée ne se fait plus attendre");
    VisualTestContext::from_window(window, cx).simulate_click(gpui_kit::point(px(300.), px(460.)), Default::default());
    settle(cx);
    assert!(!asked(cx) && !dialog(cx));
}
