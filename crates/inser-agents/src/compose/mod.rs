//! Le compositeur du mode Agents (port de `compose/*.ts`) : pièces jointes, brouillons, extraits
//! de travail (US07), références consultables (US08), notes de revue (US10), mentions, file
//! d'attente et leur stockage local.

pub mod attachments;
pub mod drafts;
pub mod excerpts;
pub mod mentions;
pub mod notes;
/// US38 : texte d'un prompt MCP inséré dans un brouillon, annulable.
pub mod prompts;
pub mod queue;
pub mod references;
pub mod storage;

use gpui_kit::App;

/// Pose le stockage local de l'app et le store des brouillons.
pub fn init(cx: &mut App) {
    storage::init(cx);
    drafts::init(cx);
}
