//! Dialogues du mode Agents ouverts depuis plusieurs endroits (liste des sessions, filtre par
//! projet, menu d'une sélection) : un seul à la fois, posé par `AgentsView` au-dessus du corps.
//! Dans l'original, chaque composant gardait le sien ; ici un état global les réunit.

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global};
use inser_agents::sidebar::ProjectTarget;
use inser_agents::store::WorktreesTarget;

/// Le dialogue ouvert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// Supprimer une session (`DeleteDialog.tsx`).
    Delete(String),
    /// Supprimer plusieurs sessions, ou celles d'un projet (`DeleteSessionsDialog.tsx`).
    DeleteSessions { ids: Vec<String>, project: Option<ProjectTarget> },
    /// Libérer la copie gérée d'une session (US21), distinct de l'archivage et de la suppression.
    ReleaseWorktree(String),
    /// La liste de Studio passe à la session suivante après validation du report.
    Snooze { ids: Vec<String>, list: Option<gpui_kit::WeakEntity<crate::session_list::SessionList>>, epoch: u64 },
    /// `/wt` ; ouvert par `AgentsStore::open_worktrees`, depuis n'importe quel compositeur.
    Worktrees(WorktreesTarget),
    /// Ce que des sessions supprimées laissent sur le disque (`AgentsStore::kept_copies`).
    KeptCopies,
    /// « Publier » un dossier de session ; ouvert par `AgentsStore::open_delivery`, d'où que vienne la demande.
    Delivery(inser_agents::review::delivery::Source),
    /// Partager un fil en lecture seule avec une autre copie d'Inser sur cet ordinateur.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ShareThread(String),
    /// Faire relire par un agent la PR `pr` de la session `main`.
    AgentReview { main: String, pr: Box<inser_core::session_panel::pr_link::PrSnapshot> },
    /// Redémarrer Inser dans la version prête, depuis le bouton bleu du pied.
    AppUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogsEvent {
    Changed,
}

/// L'état global des dialogues.
#[derive(Default)]
pub struct Dialogs {
    pub open: Option<Dialog>,
}

struct GlobalDialogs(Entity<Dialogs>);

impl Global for GlobalDialogs {}

impl EventEmitter<DialogsEvent> for Dialogs {}

impl Dialogs {
    pub fn global(cx: &mut App) -> Entity<Dialogs> {
        if let Some(g) = cx.try_global::<GlobalDialogs>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Dialogs::default());
        cx.set_global(GlobalDialogs(entity.clone()));
        entity
    }

    pub fn show(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.open = Some(dialog);
        cx.emit(DialogsEvent::Changed);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            cx.emit(DialogsEvent::Changed);
            cx.notify();
        }
    }
}

/// Ouvre un dialogue (raccourci).
pub fn show_dialog(dialog: Dialog, cx: &mut App) {
    Dialogs::global(cx).update(cx, |d, cx| d.show(dialog, cx));
}

#[cfg(test)]
mod tests;
