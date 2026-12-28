//! La colonne de revue d'une session (`features/agents/review/*.tsx`) : fichiers, terminaux,
//! chat latéral, sous-agents, mission, nouvel onglet, actions de revue, lignes de code.

pub mod agents_tab;
pub mod code_lines;
pub mod diff_list;
pub mod files_tab;
pub mod mission_tab;
pub mod new_tab;
pub mod preview;
pub mod review_actions;
pub mod side_chat;
pub mod task_terminal;
pub(crate) mod ui;

pub use agents_tab::AgentsTab;
pub use code_lines::CodeLines;
pub use diff_list::DiffList;
pub use files_tab::FilesTab;
pub use mission_tab::MissionTab;
pub use new_tab::NewTab;
pub use review_actions::ReviewActionsView;
pub use side_chat::SideChat;
pub use task_terminal::TaskTerminal;

use gpui_kit::App;

pub fn init(cx: &mut App) {
    code_lines::find::init(cx);
    diff_list::find::init(cx);
    task_terminal::find::init(cx);
}
