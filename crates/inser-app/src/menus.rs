//! Barre de menus de macOS. Windows n'en a pas : la barre de titre et la palette portent
//! tout. Sous macOS, sans elle, le menu de l'app est vide et Cmd+Q, Cmd+H, Cmd+M n'existent pas.
//!
//! Les éléments envoient les actions de l'app ; macOS affiche à côté le raccourci qui leur
//! est lié. Les actions de fenêtre (Quitter, Réduire…) sont traitées ici, pour toute l'app :
//! elles valent où que soit le focus, même quand rien ne l'a.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction, PromptLevel, SystemMenuType, Window, actions};
use inser_agents::app_update::{AppCheck, AppUpdateModel, BUILD};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::actions::*;

/// `f` sur la fenêtre active, sinon sur la première ; rien sans fenêtre. Après l'action en cours : un menu
/// ou un raccourci tient encore la fenêtre, qui refuserait `f`.
fn on_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(handle) = cx.active_window().or_else(|| cx.windows().into_iter().next()) {
            let _ = handle.update(cx, |_, window, cx| f(window, cx));
        }
    });
}

actions!(
    inser_app,
    [
        /// Quitter l'app, après confirmation s'il reste des modifications ou des tours en cours.
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        ToggleFullScreen,
        CheckUpdates,
        ReviewUpdates,
        GettingStarted,
        ReportIssue,
        ShowNotices,
    ]
);

const ISSUES: &str = "https://github.com/makescape/inser-native/issues/new";

/// Ressource scellée dans le bundle. En développement, consulter le texte du dépôt.
fn resource(file: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundled = exe.parent()?.parent()?.join("Resources").join(file);
    if bundled.is_file() {
        return Some(bundled);
    }
    if cfg!(debug_assertions) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file);
        return path.canonicalize().ok().filter(|p| p.is_file());
    }
    None
}

fn reveal(file: &str, cx: &mut App) {
    if let Some(path) = resource(file) {
        cx.reveal_path(&path);
    } else {
        on_window(cx, |window, cx| {
            drop(window.prompt(
                PromptLevel::Warning,
                tr("The bundled document is missing", "Le document intégré est introuvable"),
                Some(tr("Reinstall Inser from the official release.", "Réinstallez Inser depuis la version officielle.")),
                &["OK"], cx,
            ));
        });
    }
}

fn update_summary(result: &Result<AppCheck, String>) -> String {
    match result {
        Ok(AppCheck::Ready { build }) => tr_format!(
            "Inser {build} is ready. Review the update in Agents before restarting.",
            "Inser {build} est prête. Consultez la mise à jour dans Agents avant de redémarrer."
        ),
        Ok(AppCheck::Commits { count }) => tr_format!("Source updates available ({count}).", "Mises à jour des sources disponibles ({count})."),
        Ok(AppCheck::EmptyChannel { channel }) => inser_agents::app_update::empty_channel_sentence(*channel),
        Ok(AppCheck::UpToDate) => tr("Inser is up to date.", "Inser est à jour.").into(),
        Ok(AppCheck::Unavailable) => tr("Updates are unavailable for this build.", "Les mises à jour sont indisponibles pour cette version.").into(),
        Err(reason) => tr_format!("Could not check for updates. {reason}", "Recherche de mises à jour impossible. {reason}"),
    }
}

fn update_result(result: Result<AppCheck, String>, cx: &mut App) {
    on_window(cx, move |window, cx| {
        let review = matches!(result, Ok(AppCheck::Ready { .. } | AppCheck::Commits { .. }));
        let actions = [tr("Review in Agents", "Voir dans Agents"), tr("Later", "Plus tard")];
        let answer = window.prompt(
            if result.is_err() { PromptLevel::Warning } else { PromptLevel::Info },
            &format!("Inser {BUILD}"), Some(&update_summary(&result)),
            if review { &actions[..] } else { &["OK"] }, cx,
        );
        if review {
            window.spawn(cx, async move |cx| {
                if matches!(answer.await, Ok(0)) {
                    let _ = cx.update(|window, cx| window.dispatch_action(Box::new(ReviewUpdates), cx));
                }
            }).detach();
        }
    });
}

pub fn init(cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    cx.on_action(|_: &CheckUpdates, cx| AppUpdateModel::check_then(cx, update_result));
    cx.on_action(|_: &ShowNotices, cx| reveal("THIRD_PARTY_NOTICES.md", cx));
    cx.on_action(|_: &GettingStarted, cx| reveal("GETTING_STARTED.md", cx));
    cx.on_action(|_: &ReportIssue, cx| {
        on_window(cx, |window, cx| {
            let answer = window.prompt(
                PromptLevel::Info,
                tr("Report an issue on GitHub?", "Signaler un problème sur GitHub ?"),
                Some(&tr_format!(
                    "Reports are public. Include Inser {BUILD}, your macOS version and the steps to reproduce. Remove names, private paths, code, logs and keys. No data will be attached automatically.",
                    "Les signalements sont publics. Indiquez Inser {BUILD}, votre version de macOS et les étapes pour reproduire le problème. Retirez les noms, chemins privés, code, journaux et clés. Aucun contenu ne sera joint automatiquement."
                )),
                &[tr("Open GitHub", "Ouvrir GitHub"), tr("Cancel", "Annuler")], cx,
            );
            cx.spawn(async move |cx| {
                if matches!(answer.await, Ok(0)) {
                    cx.update(|cx| cx.open_url(ISSUES));
                }
            }).detach();
        });
    });
    cx.on_action(|_: &Quit, cx| {
        if cx.windows().is_empty() {
            return cx.quit();
        }
        on_window(cx, |window, cx| {
            // La même confirmation que la fermeture de la dernière fenêtre.
            if crate::windows::may_quit(window, cx) {
                cx.quit();
            }
        });
    });
    cx.on_action(|_: &Minimize, cx| {
        on_window(cx, |window, _| window.minimize_window());
    });
    cx.on_action(|_: &Zoom, cx| {
        on_window(cx, |window, _| window.zoom_window());
    });
    cx.on_action(|_: &ToggleFullScreen, cx| {
        on_window(cx, |window, _| window.toggle_fullscreen());
    });
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]);
    // Fermer une fenêtre laisse l'application en vie jusqu'à la dernière.
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.set_menus([
        Menu::new("Inser").items([
            MenuItem::action(tr("Check for Updates…", "Rechercher une mise à jour…"), CheckUpdates),
            MenuItem::action(tr("Settings…", "Réglages…"), OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(tr("Hide Inser", "Masquer Inser"), Hide),
            MenuItem::action(tr("Hide Others", "Masquer les autres"), HideOthers),
            MenuItem::action(tr("Show All", "Tout afficher"), ShowAll),
            MenuItem::separator(),
            MenuItem::action(tr("Quit Inser", "Quitter Inser"), Quit),
        ]),
        Menu::new(tr("File", "Fichier")).items([
            MenuItem::action(tr("Open Folder…", "Ouvrir un dossier…"), OpenFolder),
            MenuItem::separator(),
            MenuItem::action(tr("Save", "Enregistrer"), Save),
            MenuItem::action(tr("Save All", "Tout enregistrer"), SaveAll),
            MenuItem::separator(),
            MenuItem::action(tr("Close Tab", "Fermer l'onglet"), CloseTab),
        ]),
        Menu::new(tr("Edit", "Édition")).items([
            MenuItem::os_action(tr("Undo", "Annuler"), Undo, OsAction::Undo),
            MenuItem::os_action(tr("Redo", "Rétablir"), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(tr("Cut", "Couper"), Cut, OsAction::Cut),
            MenuItem::os_action(tr("Copy", "Copier"), Copy, OsAction::Copy),
            MenuItem::os_action(tr("Paste", "Coller"), Paste, OsAction::Paste),
            MenuItem::action(tr("Add Selection to Message", "Ajouter la sélection au message"), AddToMessage),
            MenuItem::os_action(tr("Select All", "Tout sélectionner"), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(tr("View", "Présentation")).items([
            MenuItem::action(tr("Command Palette…", "Palette de commandes…"), CommandPalette),
            MenuItem::action(tr("Go to File…", "Aller au fichier…"), QuickOpen),
            MenuItem::separator(),
            MenuItem::action(tr("Sidebar", "Panneau latéral"), ToggleSidebar),
            MenuItem::action(tr("Bottom Panel", "Panneau du bas"), ToggleBottomPanel),
            MenuItem::action("Terminal", ToggleTerminal),
            MenuItem::separator(),
            MenuItem::action(tr("Switch Between Agents and IDE", "Basculer Agents / IDE"), ToggleMode),
            MenuItem::separator(),
            MenuItem::action(tr("Full Screen", "Plein écran"), ToggleFullScreen),
        ]),
        Menu::new(tr("Window", "Fenêtre")).items([
            MenuItem::action(tr("Minimize", "Réduire"), Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Agents", SwitchToAgents),
            MenuItem::action("IDE", SwitchToEditor),
        ]),
        Menu::new(tr("Help", "Aide")).items([
            MenuItem::action(tr("Show Getting Started in Finder", "Afficher le guide de démarrage dans le Finder"), GettingStarted),
            MenuItem::action(tr("Show Third-Party Notices in Finder", "Afficher les licences dans le Finder"), ShowNotices),
            MenuItem::separator(),
            MenuItem::action(tr("Report an Issue…", "Signaler un problème…"), ReportIssue),
        ]),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_menu_montre_le_resultat_de_la_recherche_sans_ouvrir_agents() {
        assert_eq!(update_summary(&Ok(AppCheck::UpToDate)), "Inser is up to date.");
        let empty = Ok(AppCheck::EmptyChannel { channel: inser_agents::app_update::Channel::Stable });
        assert_eq!(update_summary(&empty), "The Stable channel doesn't offer any Inser release for this machine yet.");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(update_summary(&empty), "Le canal Stable ne propose encore aucune version d'Inser pour cette machine.");
        });
        assert!(update_summary(&Ok(AppCheck::Unavailable)).contains("unavailable"));
        assert!(update_summary(&Err("offline".into())).ends_with("offline"));
        assert!(update_summary(&Ok(AppCheck::Commits { count: 3 })).contains("(3)"));
        let ready = Ok(AppCheck::Ready { build: "1.0.0+abcdef0".into() });
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert!(update_summary(&ready).contains("1.0.0+abcdef0 est prête"));
        });
        assert_eq!(ISSUES, "https://github.com/makescape/inser-native/issues/new");
    }
}
