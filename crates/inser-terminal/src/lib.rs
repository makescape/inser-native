//! Terminaux intégrés (features/terminal) : un émulateur VT (`alacritty_terminal`, comme Zed)
//! nourri par les PTY d'inser-core, la grille dessinée en GPUI, et les onglets du panneau du bas.
//!
//! - `init(cx)` : actions, commandes de la palette et raccourcis propres au terminal.
//! - `TerminalPanel::new(window, cx)` : le panneau (onglets compris) ; `TerminalTabs` donne la
//!   bande d'onglets seule si la coquille la veut dans son en-tête.
//! - `TerminalView` : un terminal, réutilisable ailleurs (mode Agents).

pub mod colors;
pub mod emulator;
pub mod input;
pub mod keys;
pub mod panel;
pub mod store;
pub mod target;
pub mod view;

use gpui_kit::{App, KeyBinding, NoAction, actions};
use inser_core::i18n::tr;
use inser_ui::actions::{NewTerminal, ShowTerminal};
use inser_ui::commands::{Command, Commands};

pub use panel::{TerminalPanel, TerminalTabs};
pub use view::{SpawnTarget, TerminalView, TerminalViewEvent};

actions!(terminal, [KillTerminal]);

/// Contexte clavier d'un terminal focalisé.
pub const KEY_CONTEXT: &str = "Terminal";

/// Raccourcis de l'app qui vont au shell quand le terminal a le focus : ceux des commandes
/// non `global` de commands/builtin.ts (registry.ts : `keyZone` « terminal ») ; Tab et
/// Ctrl+C aussi (pris sinon par la fenêtre). Les commandes globales (Ctrl+Maj+P, Ctrl+P,
/// Ctrl+Tab, Ctrl+Maj+Tab, Ctrl+Maj+A, Ctrl+Maj+E/F/G/M, Ctrl+,, Ctrl+`, Ctrl+J,
/// Ctrl+Maj+`) restent à l'app.
const TO_SHELL: &[&str] = &[
    "tab",
    "shift-tab",
    "ctrl-c",
    "ctrl-b",
    "ctrl-o",
    "ctrl-s",
    "ctrl-alt-s",
    "ctrl-w",
    "ctrl-k",
    "ctrl-\\",
    "ctrl-a",
    "ctrl-v",
    "ctrl-shift-v",
    "ctrl-shift-c",
    "escape",
    // Éditeur et LSP : aller à la ligne, chercher, définition, références, renommer, mettre en forme.
    "ctrl-g",
    "ctrl-f",
    "f2",
    "f12",
    "shift-f12",
    "shift-alt-f",
    // Onglets numérotés (mode Agents) ou groupes d'éditeurs (mode Editor).
    "ctrl-1",
    "ctrl-2",
    "ctrl-3",
    "ctrl-4",
    "ctrl-5",
    "ctrl-6",
    "ctrl-7",
    "ctrl-8",
    "ctrl-9",
    // Tour précédent, tour suivant (mode Agents).
    "alt-pageup",
    "alt-pagedown",
    // Onglets de la colonne de droite (mode Agents) : nouvel onglet, suivant, précédent.
    "ctrl-t",
    "ctrl-shift-]",
    "ctrl-shift-[",
];

pub fn init(cx: &mut App) {
    cx.bind_keys(TO_SHELL.iter().map(|k| KeyBinding::new(k, NoAction {}, Some(KEY_CONTEXT))));

    cx.on_action(|_: &NewTerminal, cx: &mut App| {
        with_panel(cx, |panel, window, cx| {
            panel.update(cx, |p, cx| p.new_terminal(None, window, cx));
            // La coquille ouvre le panneau du bas sur le terminal.
            window.dispatch_action(Box::new(ShowTerminal), cx);
        });
    });
    // « Fermer le terminal actif » : seulement s'il y en a un (builtin.ts : `enabled`).
    Commands::set_enabled(cx, "terminal.kill", |cx| {
        cx.try_global::<panel::PanelHandle>().and_then(|h| h.0.upgrade()).is_some_and(|p| p.read(cx).active().is_some())
    });
    cx.on_action(|_: &KillTerminal, cx: &mut App| {
        if !Commands::is_enabled(cx, "terminal.kill") {
            return;
        }
        with_panel(cx, |panel, window, cx| panel.update(cx, |p, cx| p.close_active(window, cx)));
    });

    Commands::register(
        cx,
        Command { id: "terminal.new", title: tr("New terminal", "Nouveau terminal").into(), category: None, action: Box::new(NewTerminal) },
    );
    Commands::register(
        cx,
        Command {
            id: "terminal.kill",
            title: tr("Close active terminal", "Fermer le terminal actif").into(),
            category: None,
            action: Box::new(KillTerminal),
        },
    );
}

/// Le panneau de la fenêtre active, s'il existe.
fn with_panel(cx: &mut App, f: impl FnOnce(gpui_kit::Entity<TerminalPanel>, &mut gpui_kit::Window, &mut App) + 'static) {
    let Some(panel) = cx.try_global::<panel::PanelHandle>().and_then(|h| h.0.upgrade()) else {
        return;
    };
    let Some(window) = cx.active_window() else {
        return;
    };
    let _ = window.update(cx, move |_, window, cx| f(panel, window, cx));
}
