//! La colonne de revue d'une session (port de la logique de `features/agents/review/*.ts`) :
//! textes des actions, dossiers, fichiers, onglets, liens. Sans vue.

pub mod actions;
pub mod agent_review;
pub mod code_lines;
pub mod copy;
/// Commit, push et PR faits par l'app, sous Kernel et sous Bash (DEV-INS-92).
pub mod delivery;
/// FS-07 : la liste continue du panneau Changements, sans vue.
pub mod diff_list;
pub mod diff_view;
pub mod files;
pub mod folder;
pub mod home;
pub mod links;
/// Vérification de la copie gérée par Bash, sans libération.
pub mod managed;
pub mod missions;
pub mod open;
pub mod panel;
/// US16 : brouillon public de revue GitHub, séparé du compositeur privé.
pub mod pr_review;
pub mod pr_stack;
pub mod preview;
pub mod publication;
pub mod side;
pub mod side_text;
pub mod syntax;
pub mod tabs;
pub mod terminals;
pub mod tree_nav;
/// Variante de reprise depuis un message choisi (US06).
pub mod variant;

#[cfg(test)]
mod release_tests;
#[cfg(test)]
pub(crate) mod test_env;

use gpui_kit::App;

/// Crée les stores de la colonne (`ReviewTabs`, `TaskFiles`, `DiffCompare`, `DiffView`, `SessionPanel`,
/// `ReviewActions`, `SideChats`, `Missions`, `TaskTerminals` et son crochet de libération).
pub fn init(cx: &mut App) {
    tabs::ReviewTabs::init(cx);
    files::TaskFiles::init(cx);
    files::compare::DiffCompare::init(cx);
    diff_view::DiffView::init(cx);
    panel::SessionPanel::init(cx);
    actions::ReviewActions::init(cx);
    side::SideChats::init(cx);
    missions::Missions::init(cx);
    terminals::TaskTerminals::init(cx);
    pr_review::PublicReviews::init(cx);
}
