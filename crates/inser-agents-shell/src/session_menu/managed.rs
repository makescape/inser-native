//! Une vérification explicitement choisie, indépendante de la libération Kernel.

use super::*;
use gpui_kit::{Task, Window};
use inser_agents::review::actions::release::{ManagedOffer, check_released_copy, managed_freed_text};
use inser_agents::review::managed::CopyCheck;

/// La preuve Bash appartient seulement au menu qui l'a demandée. Une
/// lecture refusée laisse les autres actions de la session disponibles.
#[derive(Default)]
pub(crate) enum MenuRelease {
    #[default]
    None,
    Pending,
    Changed,
    Managed(Box<ManagedOffer>),
}

impl MenuRelease {
    pub(crate) fn pending(reading: bool) -> Self {
        if reading { Self::Pending } else { Self::None }
    }

    // Abandonner la tâche externe ne suffit pas lorsqu’une réponse est déjà
    // prête. Seul le menu possède le témoin qui autorise encore son enregistrement.
    pub(crate) fn read(id: &str, owner: &std::rc::Rc<()>, cx: &mut App) -> Option<Task<Self>> {
        let menu = std::rc::Rc::downgrade(owner);
        if AgentsStore::try_global(cx)?.read(cx).is_bash() {
            let read = ManagedOffer::read_menu(id, menu, cx)?;
            return Some(cx.spawn(async move |_| match read.await {
                Some(offer) => Self::Managed(Box::new(offer)),
                None => Self::None,
            }));
        }
        let read = check_released_copy(id, menu, cx)?;
        Some(cx.spawn(async move |_| if read.await { Self::None } else { Self::Changed }))
    }
}

pub(super) fn release_item(
    s: &AgentsStore, id: &str, state: MenuRelease, open: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<MenuItem> {
    if s.released_copy(id).is_some() {
        return Some(MenuItem::action(tr("Worktree freed", "Copie libérée"), |_, _| {}).disabled(true).title(managed_freed_text()));
    }
    if s.session_protocols.managed_resume_protocol != Some(1) || s.session_protocols.worktree_release_protocol != Some(1) {
        return None;
    }
    let offered = CopyCheck::offer(s, id)?;
    let label = release::menu_label();
    let blocked = |reason| MenuItem::action(label.clone(), |_, _| {}).disabled(true).title(reason);
    if let Err(why) = offered { return Some(blocked(why)) }
    if s.is_detached(id) {
        return Some(blocked(tr("Close the other window first.", "Ferme d’abord l’autre fenêtre.")));
    }
    Some(match state {
        MenuRelease::Pending => blocked(tr("Checking where the worktree came from…", "Vérification de l’origine de la copie…")),
        MenuRelease::Managed(proof) if proof.matches(s, id) => {
            let id = id.to_owned();
            MenuItem::action(label, move |window, cx| {
                if proof.select(&id, cx) { open(window, cx); }
            }).title(tr(
                "Preview the worktree before freeing it. The thread stays.",
                "Vérifie ce qui sera retiré avant de libérer la copie. Le fil reste.",
            ))
        }
        _ => blocked(tr(
            "Bash could not confirm a managed worktree for this session. Reopen the menu to check again.",
            "Bash n’a pas confirmé de copie gérée pour cette session. Rouvre le menu pour vérifier de nouveau.",
        )),
    })
}

pub(super) fn menu_item(s: &AgentsStore, id: &str) -> Option<MenuItem> {
    let offered = CopyCheck::offer(s, id)?;
    let label = tr("Check worktree…", "Vérifier la copie…");
    Some(match offered {
        Ok(check) => MenuItem::action(label, move |_, cx| check.run(cx)).title(tr(
            "Compare the files with the starting commit. Nothing will be changed or removed.",
            "Comparer les fichiers au commit de départ. Aucun fichier ne sera modifié ni supprimé.",
        )),
        Err(reason) => MenuItem::action(label, |_, _| {}).disabled(true).title(reason),
    })
}
