//! Les deux fenêtres principales, Agents et Editor, dans un même processus : elles partagent les
//! stores, le moteur et les réglages. Un bouton de chaque barre de titre, ou Ctrl+Maj+A, ouvre l'autre
//! ou la ramène devant. Fermer l'une laisse l'autre ouverte ; fermer la dernière quitte Inser, avec la
//! même confirmation que Quitter. `ui.json` garde celles à rouvrir.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::future::{Either, select};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Global, PromptButton, PromptLevel, Task, TitlebarOptions, Window, WindowBounds,
    WindowId, WindowOptions, point, px, size,
};
use inser_agents::store::{AgentsEvent, AgentsStore, View};
use inser_agents::toasts::{Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::actions::{AddSelectionToMessage, OpenFolderAlone, OpenInIde, SwitchToAgents, SwitchToEditor, ToggleMode};
use inser_ui::mode::AppMode;
use inser_ui::workspace::WorkspaceHandle;

use crate::agents_window::AgentsWindow;
use crate::shell::Shell;
use crate::state::{self, Mode, OpenWindows};

/// Décalage d'une fenêtre ouverte alors que l'autre l'est déjà : les deux restent visibles.
const CASCADE: f32 = 36.0;

/// Le temps laissé au moteur pour dire où travaille la session. Au-delà, l'IDE s'ouvre tel quel et le dit.
const FOLDER_WAIT: Duration = Duration::from_secs(2);

/// Le temps laissé à l'arbre et aux onglets d'un dossier avant de montrer sa fenêtre. Un disque local les
/// donne en quelques millisecondes ; un disque lent ne retient pas la fenêtre plus longtemps.
const READY_WAIT: Duration = Duration::from_millis(250);

#[derive(Default)]
struct MainWindows {
    agents: Option<AnyWindowHandle>,
    editor: Option<AnyWindowHandle>,
    /// `ui.json` ; `None` sans dossier de données.
    path: Option<PathBuf>,
    /// Une confirmation de sortie est affichée, ou acceptée.
    asking: Rc<Cell<bool>>,
    confirmed: Rc<Cell<bool>>,
    /// Le bouton « IDE » attend le dossier de la session ; un nouveau clic remplace l'attente.
    opening: Option<Task<()>>,
}

impl Global for MainWindows {}

impl MainWindows {
    fn slot(&mut self, mode: Mode) -> &mut Option<AnyWindowHandle> {
        match mode {
            Mode::Agents => &mut self.agents,
            Mode::Editor => &mut self.editor,
        }
    }
}

pub(crate) fn handle(mode: Mode, cx: &App) -> Option<AnyWindowHandle> {
    let windows = cx.try_global::<MainWindows>()?;
    match mode {
        Mode::Agents => windows.agents,
        Mode::Editor => windows.editor,
    }
}

/// Pilotée par un agent (mcp-app-desktop), une fenêtre s'ouvre sans prendre le focus : une relance de
/// la boucle de dev ne passe pas devant le travail en cours.
fn piloted() -> bool {
    cfg!(feature = "automation") && std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_some()
}

/// Les actions qui vont d'une fenêtre à l'autre, où que soit le focus, fenêtres de session comprises.
pub fn init(path: Option<PathBuf>, cx: &mut App) {
    cx.set_global(MainWindows { path, ..Default::default() });
    cx.on_action(|_: &ToggleMode, cx| show(if AppMode::is_agents(cx) { Mode::Editor } else { Mode::Agents }, cx));
    cx.on_action(|_: &SwitchToAgents, cx| show(Mode::Agents, cx));
    cx.on_action(|_: &SwitchToEditor, cx| show(Mode::Editor, cx));
    cx.on_action(|a: &OpenFolderAlone, cx| open_folder(a.path.clone(), cx));
    cx.on_action(|_: &OpenInIde, cx| open_session_in_ide(cx));
    cx.on_action(|_: &crate::menus::ReviewUpdates, cx| {
        use inser_agents::settings::pages::{NamedPage, SettingsPage};
        show_then(Mode::Agents, cx, |_, cx| {
            AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
        });
    });
    cx.on_action(|action: &AddSelectionToMessage, cx| {
        use inser_agents_ui::thread::excerpt_inbox::{active_task, receive_selection};
        let action = action.clone();
        show_then(Mode::Agents, cx, move |_, cx| {
            if active_task(cx).is_some() {
                receive_selection(&action, cx);
            } else {
                toast(cx,
                    tr("Open a thread, then add your selection again.", "Ouvre un fil, puis ajoute à nouveau la sélection."),
                    Tone::Error, Default::default());
            }
        });
    });
    // Une notification, ou une décision rejointe : `inser-agents-shell` les suit tant que sa fenêtre
    // est ouverte. Fermée, elle se rouvre, puis reçoit la même demande.
    let store = AgentsStore::global(cx);
    cx.subscribe(&store, |store, event, cx| {
        let wanted = matches!(event, AgentsEvent::FocusMain | AgentsEvent::RevealDecision(_) | AgentsEvent::RevealRequest(_));
        if wanted && handle(Mode::Agents, cx).is_none() {
            let event = event.clone();
            show_then(Mode::Agents, cx, move |_, cx| store.update(cx, |_, cx| cx.emit(event)));
        }
    })
    .detach();
    // Avant les raccourcis : une fenêtre pilotée reçoit les touches sans être activée.
    cx.intercept_keystrokes(|_, window, cx| {
        let window = window.window_handle();
        if let Some(mode) = [Mode::Agents, Mode::Editor].into_iter().find(|m| handle(*m, cx) == Some(window)) {
            front(mode, cx);
        }
    })
    .detach();
    cx.on_window_closed(|cx, id| closed(id, cx)).detach();
}

/// Ouvre les fenêtres du lancement ; celle de devant la dernière.
pub fn start(open: OpenWindows, cx: &mut App) {
    // Le marqueur de démarrage sain d'une mise à jour d'inser : écrit une fois la première image de
    // la fenêtre dessinée, jamais avant l'interface (le script qui a lancé cette version l'attend
    // avant de retirer l'ancienne).
    let core = inser_ui::core::CoreHandle::get(cx);
    let modes = if open.both { vec![open.front.other(), open.front] } else { vec![open.front] };
    for mode in modes {
        let window = open_window(mode, mode == open.front, cx)
            .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        front(mode, cx);
        let core = core.clone();
        let _ = window.update(cx, |_, window, _| window.on_next_frame(move |_, _| core.app_update.mark_started()));
    }
    if !piloted() {
        cx.activate(true);
    }
}

/// `ahead` : elle passe devant à sa première image. Sinon elle s'ouvre derrière, sans prendre le
/// clavier : au lancement, l'ordre des premières images des deux fenêtres n'est pas garanti.
fn open_window(mode: Mode, ahead: bool, cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let piloted = piloted();
    let ahead = ahead && !piloted;
    let dimensions = size(px(1280.0), px(800.0));
    #[cfg(feature = "automation")]
    let dimensions = if piloted { crate::automation::initial_size(cx, dimensions) } else { dimensions };
    // À côté de l'autre, sur le même écran.
    let beside = handle(mode.other(), cx).and_then(|other| {
        other.update(cx, |_, w, cx| (w.window_bounds().get_bounds().origin, w.display(cx).map(|d| d.id()))).ok()
    });
    let (bounds, display_id) = match beside {
        Some((origin, display)) => (Bounds::new(origin + point(px(CASCADE), px(CASCADE)), dimensions), display),
        None => (Bounds::centered(None, dimensions, cx), None),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        window_min_size: Some(size(px(720.0), px(480.0))),
        // Cachée jusqu'à sa première image : sans cela, Windows montre un cadre noir
        // avant le premier rendu (l'app Tauri avait `backgroundColor` = châssis).
        show: !ahead,
        focus: ahead,
        // Les feux de macOS, centrés dans la barre de titre de 40 px (sans effet ailleurs).
        titlebar: Some(TitlebarOptions {
            traffic_light_position: Some(point(px(13.0), px(13.0))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    let window = match mode {
        Mode::Agents => gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| AgentsWindow::new(window, cx)))?.0,
        Mode::Editor => gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(window, cx)))?.0,
    };
    register(mode, window, cx);
    window.update(cx, |_, window, cx| {
        if !ahead {
            return;
        }
        window.on_next_frame(|window, _| window.activate_window());
        // Sécurité : si aucune image n'arrive (fenêtre cachée non peinte), on l'affiche quand même.
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let _ = cx.update(|window, _| {
                    if !window.is_window_active() {
                        window.activate_window();
                    }
                });
            })
            .detach();
    })?;
    Ok(window)
}

/// Suit une fenêtre principale qui vient de s'ouvrir, et garde sa fermeture.
pub(crate) fn register(mode: Mode, window: AnyWindowHandle, cx: &mut App) {
    *cx.global_mut::<MainWindows>().slot(mode) = Some(window);
    if mode == Mode::Agents {
        AppMode::set_agents_open(cx, true);
    }
    let _ = window.update(cx, |_, window, cx| {
        window.on_window_should_close(cx, move |window, cx| handle(mode.other(), cx).is_some() || may_quit(window, cx));
    });
}

/// La fenêtre de `mode` est celle où l'on travaille : la palette et les raccourcis la suivent.
pub fn front(mode: Mode, cx: &mut App) {
    if handle(mode, cx).is_some() && AppMode::is_agents(cx) != (mode == Mode::Agents) || !cx.has_global::<AppMode>() {
        AppMode::set_agents(cx, mode == Mode::Agents);
        save(mode, cx);
    }
}

fn save(front: Mode, cx: &App) {
    let open = OpenWindows { front, both: handle(front.other(), cx).is_some() };
    state::save_windows(cx.global::<MainWindows>().path.as_deref(), open);
}

/// Ouvre la fenêtre de `mode`, ou la ramène devant.
pub fn show(mode: Mode, cx: &mut App) {
    show_then(mode, cx, |_, _| {});
}

/// Comme [`show`], puis `then` dans cette fenêtre. Après l'action en cours, dont la fenêtre est encore
/// empruntée.
pub fn show_then(mode: Mode, cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        let window = match handle(mode, cx) {
            Some(window) => {
                if !piloted() {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                }
                window
            }
            None => match open_window(mode, true, cx) {
                Ok(window) => window,
                Err(e) => return refused(mode, &e.to_string(), cx),
            },
        };
        front(mode, cx);
        save(mode, cx);
        let _ = window.update(cx, |_, window, cx| then(window, cx));
    });
}

/// L'ouverture a échoué : le dire dans la fenêtre restée ouverte.
fn refused(mode: Mode, reason: &str, cx: &mut App) {
    let message = tr_format!("Could not open the window: {reason}", "Ouverture de la fenêtre impossible : {reason}");
    eprintln!("inser: {message}");
    match mode {
        Mode::Editor => {
            toast(cx, message, Tone::Error, Default::default());
        }
        Mode::Agents => inser_editor::EditorHandle::get(cx).update(cx, |s, cx| s.show_error(message, cx)),
    }
}

/// Le dossier local `path` dans l'éditeur. Déjà ouvert, il y reste tel quel : l'ouvrir seul remplacerait
/// l'espace de travail et ses autres dossiers. Sinon il est en place avant que la fenêtre passe devant,
/// comme dans VS Code (`windowsMainService.open`) : elle ne montre pas l'espace de travail qu'il remplace.
fn open_folder(path: String, cx: &mut App) {
    let store = inser_editor::EditorHandle::get(cx);
    let (shown, unsaved) = {
        let s = store.read(cx);
        let wanted = std::path::Path::new(&path);
        let shown = s.folders.iter().any(|f| f.machine == inser_core::commands::LOCAL && std::path::Path::new(&f.path) == wanted);
        (shown, s.has_unsaved())
    };
    if shown {
        return show(Mode::Editor, cx);
    }
    let spec = inser_editor::model::FolderSpec::Local { path };
    if unsaved {
        // La fenêtre d'abord : la confirmation d'abandon des modifications s'y affiche.
        return show_then(Mode::Editor, cx, move |_, cx| store.update(cx, |s, cx| s.open_folder_alone(spec, cx)).detach());
    }
    let opened = store.update(cx, |s, cx| s.open_folder_alone(spec, cx));
    let limit = cx.background_executor().timer(READY_WAIT);
    cx.spawn(async move |cx| {
        if let Either::Right((_, opened)) = select(opened, limit).await {
            opened.detach();
        }
        cx.update(|cx| show(Mode::Editor, cx));
    })
    .detach();
}

/// Le bouton « IDE » de la fenêtre Agents : le dossier de la session affichée (son projet ou son
/// worktree). Sans session, ou si son dossier est sur une autre machine, l'IDE tel quel. Le moteur dit
/// d'abord où est ce dossier : la fenêtre n'apparaît qu'ensuite.
fn open_session_in_ide(cx: &mut App) {
    cx.global_mut::<MainWindows>().opening = None;
    let task = AgentsStore::try_global(cx).and_then(|store| {
        let s = store.read(cx);
        (s.view == View::Sessions && !s.bash_paths_remote()).then(|| inser_agents_ui::thread::excerpt_inbox::active_task(cx))?
    });
    let Some(task) = task else { return show(Mode::Editor, cx) };
    let folder = inser_agents::review::terminals::folder_of(&task, cx);
    let limit = cx.background_executor().timer(FOLDER_WAIT);
    let opening = cx.spawn(async move |cx| {
        let folder = match select(folder, limit).await {
            Either::Left((folder, _)) => folder,
            Either::Right(_) => Err(tr("The engine did not answer.", "Le moteur n’a pas répondu.").into()),
        };
        let folder = folder.and_then(|path| {
            if std::path::Path::new(&path).is_dir() {
                Ok(path)
            } else {
                Err(tr_format!("{path} is not on this computer.", "{path} n’est pas sur cet ordinateur."))
            }
        });
        cx.update(|cx| match folder {
            Ok(path) => open_folder(path, cx),
            // Le refus se lit dans l'éditeur.
            Err(reason) => show_then(Mode::Editor, cx, move |_, cx| {
                inser_editor::EditorHandle::get(cx).update(cx, |s, cx| {
                    s.show_error(tr_format!("Could not open the session folder. {reason}", "Ouverture du dossier de la session impossible. {reason}"), cx);
                });
            }),
        });
    });
    cx.global_mut::<MainWindows>().opening = Some(opening);
}

fn closed(id: WindowId, cx: &mut App) {
    let windows = cx.global_mut::<MainWindows>();
    let mode = [Mode::Agents, Mode::Editor].into_iter().find(|m| windows.slot(*m).is_some_and(|w| w.window_id() == id));
    let Some(mode) = mode else { return };
    *windows.slot(mode) = None;
    match mode {
        Mode::Agents => {
            AppMode::set_agents_open(cx, false);
            AgentsStore::global(cx).update(cx, |s, cx| s.set_window_focused(false, cx));
        }
        Mode::Editor => inser_editor::EditorHandle::get(cx).update(cx, |s, cx| s.window_closed(cx)),
    }
    // La dernière fermée quitte Inser : c'est elle qui se rouvrira.
    if handle(mode.other(), cx).is_some() {
        front(mode.other(), cx);
        save(mode.other(), cx);
    }
}

/// Quitter perdrait-il quelque chose ? Faux tant que la confirmation affichée n'est pas acceptée ; elle
/// quitte alors elle-même. La session de l'éditeur est enregistrée ensuite (`on_app_quit`), avant
/// l'arrêt du backend (`CoreHandle`, dont la tâche de fermeture passe après).
pub fn may_quit(window: &mut Window, cx: &mut App) -> bool {
    let Some(windows) = cx.try_global::<MainWindows>() else { return true };
    let (asking, confirmed) = (windows.asking.clone(), windows.confirmed.clone());
    if confirmed.get() {
        return true;
    }
    let dirty = !WorkspaceHandle::get(cx).read(cx).dirty.is_empty();
    let turns = AgentsStore::global(cx).read(cx).running_turns();
    let attached = inser_ui::core::CoreHandle::get(cx).harness.service_connection().is_some();
    let Some(detail) = close_detail(dirty, turns, attached) else { return true };
    if !asking.replace(true) {
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("Quit Inser", "Quitter Inser"),
            Some(&detail),
            &[PromptButton::ok(tr("Quit", "Quitter")), PromptButton::cancel(tr("Cancel", "Annuler"))],
            cx,
        );
        // Hors de la fenêtre : si elle se ferme pendant la question, la réponse n'est pas perdue.
        cx.spawn(async move |cx| {
            let ok = answer.await.is_ok_and(|i| i == 0);
            asking.set(false);
            if ok {
                confirmed.set(true);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    }
    false
}

fn close_detail(dirty: bool, turns: usize, attached: bool) -> Option<String> {
    let mut effects = Vec::new();
    if dirty {
        effects.push(tr("Some files have unsaved changes.", "Des fichiers ont des modifications non enregistrées.").to_owned());
    }
    if !attached {
        effects.extend(inser_agents::harness::update::running_sentence(turns));
    }
    if effects.is_empty() {
        return None;
    }
    effects.push(tr("Quit anyway?", "Quitter quand même ?").to_owned());
    Some(effects.join(" "))
}

#[cfg(test)]
mod service_close_tests {
    #[test]
    fn closing_checks_the_active_connection_not_just_the_chosen_mode() {
        assert_eq!(super::close_detail(false, 0, false), None);
        assert!(super::close_detail(false, 2, false).unwrap().contains('2'));
        assert!(super::close_detail(true, 1, false).unwrap().contains('1'));
        assert_eq!(super::close_detail(false, 2, true), None);
        assert!(super::close_detail(true, 2, true).is_some_and(|s| !s.contains('2')));
    }
}
