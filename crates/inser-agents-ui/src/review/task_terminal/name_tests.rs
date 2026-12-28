//! DEV-INS-114 · Le corps d'un terminal de session expose le rôle et un nom accessible, comme
//! le terminal de l'éditeur (« Terminal input » / « Saisie du terminal ») ; le nom porte le rang
//! affiché de l'onglet dans la session (« Terminal 2 »), pas l'identifiant global. Fenêtre de
//! test, harness simulé, store du mode Agents vide : aucun shell n'est lancé (dossier introuvable).

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, Bounds, ElementId, Role, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;
use inser_core::i18n::{Language, with_language};

use super::*;

/// Deux terminaux de la même session, l'un sous l'autre, comme deux onglets montrés tour à tour.
struct Pair {
    first: Entity<TaskTerminal>,
    second: Entity<TaskTerminal>,
}

impl Render for Pair {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().key_context("AgentsView").size_full().flex().flex_col().child(self.first.clone()).child(self.second.clone())
    }
}

/// Fenêtre, stockages en mémoire, harness simulé ; les terminaux `7` et `42` (identifiants
/// globaux) de la session `t-nom`, aux rangs 1 et 2.
pub(super) fn pair(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<TaskTerminal>, Entity<TaskTerminal>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store);
    });
    let (window, first, second) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(900.0)) })),
            ..Default::default()
        };
        let mut made = None;
        let window = gpui_kit::open_window(options, cx, |window, cx| {
            let first = cx.new(|cx| TaskTerminal::new("t-nom", 7, window, cx));
            let second = cx.new(|cx| TaskTerminal::new("t-nom", 42, window, cx));
            first.update(cx, |t, cx| t.set_rank(Some(1), cx));
            second.update(cx, |t, cx| t.set_rank(Some(2), cx));
            made = Some((first.clone(), second.clone()));
            cx.new(|_| Pair { first, second })
        })
        .unwrap()
        .0;
        let (first, second) = made.unwrap();
        (window, first, second)
    });
    cx.run_until_parked();
    (window, first, second)
}

#[gpui_kit::test]
fn dev_ins_212_aucune_saisie_pendant_la_verification(cx: &mut TestAppContext) {
    let (window, _, second) = pair(cx);
    cx.update_window(window, |_, w, cx| {
        TaskTerminals::global(cx).update(cx, |t, cx| {
            t.views.insert(7, TermView::Resolving);
            t.views.insert(42, TermView::Running { folder: "/projet".into(), shell: None });
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-status").is_some());
        assert!(w.find_all_by_role(Role::TextInput).is_empty());
        assert!(second.read(cx).focus.is_focused(w));
        w.press("escape", cx);
        assert!(!second.read(cx).focus.is_focused(w), "Échap quitte le terminal encore en attente");
    }).unwrap();
}

#[gpui_kit::test]
fn dev_ins_212_le_refus_reste_lisible_sans_champ_de_saisie(cx: &mut TestAppContext) {
    let (window, _, _) = pair(cx);
    cx.update_window(window, |_, w, cx| {
        TaskTerminals::global(cx).update(cx, |t, cx| {
            t.views.insert(7, TermView::Error { error: "Worktree freed.".into() });
            t.views.insert(42, TermView::Running { folder: "/projet".into(), shell: Some("sh".into()) });
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_by_label("Worktree freed.").role(), Some(Role::Label));
        assert!(w.try_find_by_label("Terminal 1 input").is_none());
        assert_eq!(w.find_by_label("Terminal 2 input").role(), Some(Role::TextInput));
    }).unwrap();
}

/// L'identifiant de l'élément qui porte ce nom accessible (pour le cliquer).
fn id_of(w: &Window, label: &str) -> ElementId {
    w.find_by_label(label).path().last().cloned().expect("élément identifié")
}

/// Le shell est déjà ouvert avant la mesure de la grille, sans démarrer de processus.
pub(super) fn opened(terminal: &Entity<TaskTerminal>, cx: &mut App) {
    let id = terminal.update(cx, |t, _| {
        t.sent = Some(t.grid.get().unwrap_or((80, 24)));
        t.id
    });
    TaskTerminals::global(cx).update(cx, |t, cx| {
        t.views.insert(id, TermView::Running { folder: "/projet".into(), shell: Some("sh".into()) });
        cx.notify();
    });
}

/// Deux terminaux d'une session : rôle de saisie, noms distincts au rang de l'onglet, en anglais
/// puis en français ; le focus se pose sur celui qu'on vise par son nom.
#[gpui_kit::test]
fn session_terminals_expose_role_and_ranked_name(cx: &mut TestAppContext) {
    let (window, first, second) = pair(cx);
    cx.update_window(window, |_, w, cx| {
        opened(&first, cx);
        opened(&second, cx);
        w.render_frame(cx);
        let inputs = w.find_all_by_role(Role::TextInput);
        assert_eq!(inputs.len(), 2, "un champ de saisie par terminal");
        let one = w.find_by_label("Terminal 1 input");
        let two = w.find_by_label("Terminal 2 input");
        assert_eq!(one.role(), Some(Role::TextInput));
        assert_eq!(two.role(), Some(Role::TextInput));
        assert_ne!(one.path(), two.path());
        // Le rang de la session, jamais l'identifiant global du terminal.
        assert!(w.try_find_by_label("Terminal 42 input").is_none());
        assert!(w.try_find_by_label("Terminal 7 input").is_none());

        // Focus par le nom : hors de tout terminal, puis sur le premier, puis sur le second.
        w.blur(cx);
        w.render_frame(cx);
        assert_eq!(w.find_by_label("Terminal 1 input").focused(), Some(false));
        assert_eq!(w.find_by_label("Terminal 2 input").focused(), Some(false));
        let first = id_of(w, "Terminal 1 input");
        w.click(first, cx);
        w.render_frame(cx);
        assert_eq!(w.find_by_label("Terminal 1 input").focused(), Some(true));
        assert_eq!(w.find_by_label("Terminal 2 input").focused(), Some(false));
        let second = id_of(w, "Terminal 2 input");
        w.click(second, cx);
        w.render_frame(cx);
        assert_eq!(w.find_by_label("Terminal 1 input").focused(), Some(false));
        assert_eq!(w.find_by_label("Terminal 2 input").focused(), Some(true));

        with_language(Language::French, || {
            w.render_frame(cx);
            let un = w.find_by_label("Saisie du terminal 1");
            let deux = w.find_by_label("Saisie du terminal 2");
            assert_eq!(un.role(), Some(Role::TextInput));
            assert_eq!(deux.role(), Some(Role::TextInput));
            assert_eq!(deux.focused(), Some(true));
            let un = id_of(w, "Saisie du terminal 1");
            w.click(un, cx);
            w.render_frame(cx);
            assert_eq!(w.find_by_label("Saisie du terminal 1").focused(), Some(true));
            assert!(w.try_find_by_label("Terminal 1 input").is_none());
        });
    })
    .unwrap();
}

/// Un seul terminal dans la session : le nom du terminal de l'éditeur, sans rang ; un rang qui
/// change (un autre onglet fermé) renomme la zone au rendu suivant.
#[gpui_kit::test]
fn session_terminal_name_follows_its_rank(cx: &mut TestAppContext) {
    let (window, first, second) = pair(cx);
    // Le premier onglet se ferme : le second devient le seul terminal de la session.
    cx.update(|cx| {
        first.update(cx, |t, cx| t.set_rank(Some(2), cx));
        second.update(cx, |t, cx| t.set_rank(None, cx));
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        opened(&first, cx);
        opened(&second, cx);
        w.render_frame(cx);
        assert_eq!(w.find_by_label("Terminal input").role(), Some(Role::TextInput));
        assert_eq!(w.find_by_label("Terminal 2 input").role(), Some(Role::TextInput));
        assert!(w.try_find_by_label("Terminal 1 input").is_none());
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find_by_label("Saisie du terminal").role(), Some(Role::TextInput));
            assert!(w.try_find_by_label("Saisie du terminal 2").is_some());
        });
    })
    .unwrap();
}
