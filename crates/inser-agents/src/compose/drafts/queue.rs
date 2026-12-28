//! Une reprise depuis le compositeur ne mélange pas deux demandes indépendantes.

use super::*;
use inser_core::i18n::tr;

impl DraftsStore {
    /// L’appelant a déjà suspendu la file. Seule une écriture complète permet
    /// de retirer l’original. Si le stockage tombe, la file reste suspendue.
    pub(crate) fn restore_queued_draft(
        &mut self, key: &str, draft: Draft, pieces: Option<ExcerptSet>, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.restore_detached(key, draft, pieces, false, cx)
    }

    pub(super) fn restore_detached(
        &mut self, key: &str, draft: Draft, mut pieces: Option<ExcerptSet>, goal: bool, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.recover_for_rewind(key, cx) || self.excerpts_ready(key, cx).is_err() || !self.excerpts_saved(key) {
            return Err(tr(
                "Could not read the entire draft. The message stays in the queue. Try again after checking the draft.",
                "Lecture incomplète du brouillon. Le message reste en file. Vérifie le brouillon, puis réessaie.",
            ).into());
        }
        let before = self.draft(key);
        if self.occupied(key) || !before.text.is_empty() || self.correction_id(key).is_some() {
            return Err(tr(
                "The draft is in use. The queue is paused. Finish the current draft before editing this message.",
                "Le brouillon est occupé. La file est suspendue. Termine le brouillon en cours avant de modifier ce message.",
            ).into());
        }
        if let Some(set) = &mut pieces {
            // Une ancienne fenêtre ne doit pas pouvoir modifier la nouvelle carte
            // avec l’identifiant et la version qu’elle avait avant l’envoi.
            set.version = self.excerpts_version(key).max(set.version).checked_add(1).ok_or_else(|| {
                tr("Invalid draft version. The message stays in the queue.", "Version du brouillon invalide. Le message reste en file.").to_owned()
            })?;
        }
        self.set_goal_mode(key, goal, cx);
        self.set_draft(key, draft.clone(), cx);
        let saved = self.flush_rewind(key, cx) && pieces.as_ref().is_none_or(|set| {
            // Le fichier des pièces est remplacé d’un bloc. Ne rien afficher ni
            // réécrire à la fermeture si ce remplacement a été refusé.
            local_store(cx).put(StoreName::Drafts, &format!("{key}{EXCERPTS}"), &set.to_value()).is_ok()
        });
        if !saved {
            if self.draft(key) == draft {
                self.set_goal_mode(key, false, cx);
                self.set_draft(key, before, cx);
                if self.flush_rewind(key, cx) {
                    return Err(tr(
                        "Could not save the draft. The queue is paused. Check local storage and try editing again.",
                        "Écriture du brouillon impossible. La file est suspendue. Vérifie le stockage local avant de réessayer.",
                    ).into());
                }
            }
            return Err(tr(
                "Part of the message may already be in the draft. Check it before resuming the paused queue.",
                "Une partie du message se trouve peut-être déjà dans le brouillon. Vérifie-le avant de reprendre la file suspendue.",
            ).into());
        }
        if let Some(set) = pieces {
            self.notes_checked.remove(key);
            self.shown_read.remove(key);
            self.lost.remove(key);
            self.excerpts_known.insert(key.to_owned());
            self.excerpts.insert(key.to_owned(), set);
            cx.emit(DraftsEvent::Changed);
            cx.notify();
        }
        Ok(())
    }
}
