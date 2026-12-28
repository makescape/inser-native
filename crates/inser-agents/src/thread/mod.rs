//! Le fil d'une session (port de la logique de `features/agents/thread/*.ts`) : lignes du fil,
//! notices, sous-agents, missions, objectifs, approbations, recherche, navigation. Sans vue.

pub mod agents;
pub mod approval;
pub mod changes;
pub mod context_usage;
pub mod find;
pub mod goal_words;
pub mod goals;
pub mod images;
pub mod lineage;
pub mod mission;
pub mod nav;
pub mod notices;
pub mod rows;
pub mod trust;
pub mod turn_edits;

use gpui_kit::App;

/// Crée les stores du fil (`ThreadNav`).
pub fn init(cx: &mut App) {
    nav::ThreadNav::init(cx);
}
