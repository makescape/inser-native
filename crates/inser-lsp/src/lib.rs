//! Serveurs de langage d'inser (src/lsp/* et src/features/problems/* de l'app React).
//!
//! - `init` : le `LspStore` global, l'attache aux éditeurs de code (hooks d'inser-ui),
//!   les commandes et raccourcis (F12, Maj+F12, F2, Maj+Alt+F, redémarrage).
//! - Vues : `ProblemsView` et `ReferencesView` (panneau du bas), `LspStatus`,
//!   `ProblemCounts` et `LspNotice` (barre d'état).
//! - Les compteurs d'erreurs et d'avertissements sont aussi publiés dans
//!   `Workspace::problems`.

pub mod client;
pub mod languages;
pub mod markdown;
pub mod paths;
pub mod providers;
pub mod server_key;
pub mod session;
pub mod state;
pub mod store;
pub mod text;
pub mod views;

use gpui_kit::{App, KeyBinding, actions};
use inser_core::i18n::tr;
use inser_ui::actions::ShowProblems;
use inser_ui::commands::{Command, Commands};
use inser_ui::hooks::Hooks;

pub use store::LspStore;
pub use views::problems::ProblemsView;
pub use views::references::ReferencesView;
pub use views::status::{LspNotice, LspStatus, ProblemCounts};

actions!(
    lsp,
    [
        /// Aller à la définition (F12).
        GoToDefinition,
        /// Rechercher toutes les références (Maj+F12).
        FindReferences,
        /// Renommer le symbole (F2).
        RenameSymbol,
        /// Mettre en forme le document (Maj+Alt+F).
        FormatDocument,
        /// Redémarrer le serveur de langage.
        RestartLanguageServer,
        /// Effacer la liste de l'onglet « Références » (bouton de l'en-tête du panneau).
        ClearReferences,
        /// Fermer l'erreur d'un serveur affichée dans la barre d'état.
        DismissServerError,
    ]
);

/// Conditions des commandes (`enabled` de builtin.ts) : un langage connu pour le fichier
/// actif ; le redémarrage veut en plus une racine montée.
fn has_language(cx: &App) -> bool {
    session::active_has_language(cx)
}

fn can_restart(cx: &App) -> bool {
    let mounted = cx.has_global::<inser_ui::workspace::WorkspaceHandle>()
        && inser_ui::workspace::WorkspaceHandle::get(cx)
            .read(cx)
            .folders
            .iter()
            .any(|f| f.status == inser_ui::workspace::FolderStatus::Mounted);
    mounted && has_language(cx)
}

/// Branche le LSP : à appeler après `WorkspaceHandle::init` et `CoreHandle::init`.
pub fn init(cx: &mut App) {
    let store = LspStore::init_global(cx);

    Hooks::on_buffer_opened(cx, {
        let store = store.downgrade();
        move |editor, file, window, cx| {
            let (store, editor, file) = (store.clone(), editor.clone(), file.clone());
            let window = window.window_handle();
            // L'éditeur peut être en cours de mise à jour : l'attache se fait juste après.
            cx.defer(move |cx| {
                store.update(cx, |s, cx| s.attach(editor, file, window, cx)).ok();
            });
        }
    });
    Hooks::on_buffer_closed(cx, {
        let store = store.downgrade();
        move |file, cx| {
            let (store, file) = (store.clone(), file.clone());
            cx.defer(move |cx| {
                store.update(cx, |s, cx| s.detach(&file, cx)).ok();
            });
        }
    });

    // Raccourci comme palette : rien quand la commande n'est pas disponible.
    cx.on_action(|_: &GoToDefinition, cx| {
        if has_language(cx) {
            session::go_to_definition(cx)
        }
    });
    cx.on_action(|_: &FindReferences, cx| {
        if has_language(cx) {
            session::find_references(cx)
        }
    });
    cx.on_action(|_: &RenameSymbol, cx| {
        if has_language(cx) {
            session::rename_symbol(cx)
        }
    });
    cx.on_action(|_: &FormatDocument, cx| {
        if has_language(cx) {
            session::format_document(cx)
        }
    });
    // Le bouton « arrêté » de la barre d'état redémarre aussi sans fichier actif.
    cx.on_action(|_: &RestartLanguageServer, cx| session::restart_language_server(cx));
    cx.on_action(|_: &ClearReferences, cx| ReferencesView::clear(cx));
    cx.on_action(|_: &DismissServerError, cx| {
        if let Some(store) = LspStore::global(cx) {
            store.update(cx, |s, cx| s.dismiss_error(cx));
        }
    });

    cx.bind_keys([
        KeyBinding::new("f12", GoToDefinition, None),
        KeyBinding::new("shift-f12", FindReferences, None),
        KeyBinding::new("f2", RenameSymbol, None),
        KeyBinding::new("shift-alt-f", FormatDocument, None),
    ]);

    // Mêmes id et titres que inser/src/commands/builtin.ts.
    let commands: [(&'static str, &'static str, Box<dyn gpui_kit::Action>); 6] = [
        ("editor.goToDefinition", tr("Go to definition", "Aller à la définition"), Box::new(GoToDefinition)),
        ("editor.findReferences", tr("Find all references", "Rechercher toutes les références"), Box::new(FindReferences)),
        ("editor.rename", tr("Rename symbol", "Renommer le symbole"), Box::new(RenameSymbol)),
        ("editor.formatDocument", tr("Format document", "Mettre en forme le document"), Box::new(FormatDocument)),
        ("lsp.restart", tr("Restart language server", "Redémarrer le serveur de langage"), Box::new(RestartLanguageServer)),
        ("view.problems", tr("Show problems", "Afficher les problèmes"), Box::new(ShowProblems)),
    ];
    for (id, title, action) in commands {
        Commands::register(cx, Command { id, title: title.into(), category: None, action });
    }
    for id in ["editor.goToDefinition", "editor.findReferences", "editor.rename", "editor.formatDocument"] {
        Commands::set_enabled(cx, id, has_language);
    }
    Commands::set_enabled(cx, "lsp.restart", can_restart);
}
