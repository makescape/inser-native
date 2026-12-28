//! La file envoie la consigne déjà composée. L’éditeur restaure le brouillon
//! d’origine pour relecture, sans conserver d’autorisation de nouvel envoi.

use super::*;
use crate::compose::excerpts::{ExcerptSet, compose_checked, digest};
use crate::compose::queue::QueuedDraft;
use crate::model_choice::selected_model;

fn unavailable() -> String {
    tr(
        "Cannot verify the original draft. The message stays in the queue. Check the session and its profile.",
        "Impossible de vérifier le brouillon d’origine. Le message reste en file. Vérifie la session et son profil.",
    ).into()
}

fn model_unavailable() -> String {
    tr(
        "The original model or one of its options is unavailable. The queue is paused. Check the model list and try again.",
        "Le modèle d’origine ou l’une de ses options est indisponible. La file est suspendue. Vérifie les modèles puis réessaie.",
    ).into()
}

/// Le texte, sa frontière, les pièces et le choix appartiennent à cette seule
/// entrée. Un déplacement dans la file ou une réponse perdue ne les changent pas.
fn seal(m: &QueuedMessage, saved: &QueuedDraft) -> Result<String, String> {
    let data = serde_json::to_string(&(
        &m.task_id, &m.id, m.bash, m.conversation_revision, digest(&m.text),
        &m.engine, &m.model, &m.effort, &m.fast, m.mode,
        &saved.profile, &saved.destination, &saved.resolved_model, saved.text_len, &saved.pieces,
    )).map_err(|_| unavailable())?;
    Ok(digest(&data))
}

impl AgentsStore {
    /// Le sélecteur peut utiliser un alias du modèle concret inscrit au
    /// journal. Sans lien explicite dans le catalogue, les deux restent distincts.
    pub(super) fn same_queued_model(&self, m: &QueuedMessage, model: &str) -> bool {
        self.queued_model(m).is_some_and(|info| info.id == model || info.resolved_id.as_deref() == Some(model))
    }

    pub(super) fn verified_plain_message(&self, m: &QueuedMessage) -> bool {
        let Some(saved) = &m.draft else { return false };
        saved.pieces.is_none() && saved.text_len == m.text.len() && saved.profile == self.draft_profile()
            && self.editor_destination(&m.task_id).as_ref() == Some(&saved.destination)
            && self.editor_choice(m, saved).is_ok() && seal(m, saved).is_ok_and(|s| s == saved.seal)
    }

    /// La destination reste liée au dossier, à l’instance et au compte, sans
    /// recopier leur chemin ni l’identité du compte dans la file.
    fn editor_destination(&self, id: &str) -> Option<String> {
        let task = self.tasks.get(id)?;
        let pending = self.pending_engine(id);
        let engine = pending.map_or(task.engine.as_str(), |p| p.engine.as_str());
        let account = pending.map_or(task.account.as_deref(), |p| p.account.as_deref());
        let instance = (task.engine == engine).then_some(task.instance.as_str());
        let target = serde_json::to_string(&(&task.repo, engine, instance, crate::store::engine::account_id(account))).ok()?;
        Some(digest(&target))
    }

    /// Une copie libre du même bloc reste dans le texte. Seule la fin produite
    /// par le compositeur compte, relevée avant l’unique écriture en file.
    pub(super) fn save_queued_draft(&self, m: &QueuedMessage, cx: &mut App) -> Result<QueuedDraft, String> {
        let task = &m.task_id;
        let profile = self.draft_profile();
        let drafts = DraftsStore::global(cx);
        let set = drafts.read(cx).excerpt_set(task).filter(|s| !s.pieces.is_empty());
        let mut saved = QueuedDraft {
            profile,
            destination: self.editor_destination(task).ok_or_else(unavailable)?,
            resolved_model: self.queued_model(m).and_then(|i| i.resolved_id.clone()),
            text_len: m.text.len(),
            pieces: None,
            seal: String::new(),
        };
        if let Some(set) = set {
            if !set.writable() || set.profile != saved.profile || set.task != *task {
                return Err(unavailable());
            }
            // Vérifié par le compositeur juste avant l'appel. La recomposition
            // retrouve la limite sans chercher un motif dans le texte.
            let blocks = compose_checked("", &set.pieces, |_| Ok(())).map_err(|e| e.message())?;
            let prefix = m.text.strip_suffix(&blocks).ok_or_else(unavailable)?;
            saved.text_len = if prefix.is_empty() { 0 } else { prefix.strip_suffix("\n\n").ok_or_else(unavailable)?.len() };
            let mut raw = set.to_value();
            for entry in raw["pieces"].as_array_mut().ok_or_else(unavailable)? {
                entry.as_object_mut().ok_or_else(unavailable)?.remove("preview");
            }
            saved.pieces = Some(raw);
        }
        saved.seal = seal(m, &saved)?;
        Ok(saved)
    }

    pub(super) fn queued_model(&self, m: &QueuedMessage) -> Option<&ModelInfo> {
        let task = self.tasks.get(&m.task_id)?;
        let engine = m.engine.as_deref()?;
        let instance = (task.engine == engine && task.instance != engine && self.engines.iter().any(|e| e.id == engine && e.is_api()))
            .then_some(task.instance.as_str());
        selected_model(self.models.get(&catalog_key(engine, instance))?, m.model.as_deref()?)
    }

    fn editor_choice(&self, m: &QueuedMessage, saved: &QueuedDraft) -> Result<TurnChoice, String> {
        if m.model.is_some() {
            let info = self.queued_model(m).ok_or_else(model_unavailable)?;
            if saved.resolved_model.as_ref().is_some_and(|id| info.resolved_id.as_ref().unwrap_or(&info.id) != id)
                || m.effort.as_ref().is_some_and(|e| !info.efforts.contains(e))
                || m.fast.as_ref().is_some_and(|f| info.fast.as_ref().is_none_or(|tier| tier.id != *f))
            {
                return Err(model_unavailable());
            }
        } else if m.effort.is_some() || m.fast.is_some() {
            return Err(model_unavailable());
        }
        Ok(TurnChoice { model: m.model.clone(), effort: m.effort.clone(), fast: Some(m.fast.clone()) })
    }

    pub(super) fn edit_checked_draft(
        &mut self, id: &str, m: &QueuedMessage, saved: &QueuedDraft, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if m.task_id != id || m.bash != self.is_bash() || !m.attended || m.origin.is_some() || m.confirmed_to.is_some()
            || saved.profile != self.draft_profile() || saved.seal != seal(m, saved)?
        {
            return Err(unavailable());
        }
        if self.turn_edit_busy(id) || self.editor_destination(id).as_ref() != Some(&saved.destination) {
            return Err(tr(
                "The session, engine or account changed. The queue is paused. Return to the original destination before editing.",
                "La session, le moteur ou le compte a changé. La file est suspendue. Reviens à la destination d’origine avant de modifier ce message.",
            ).into());
        }
        let choice = self.editor_choice(m, saved)?;
        let text = m.text.get(..saved.text_len).ok_or_else(unavailable)?;
        let pieces = saved.pieces.as_ref().map(|raw| ExcerptSet::parse(raw).ok_or_else(unavailable)).transpose()?;
        if let Some(set) = &pieces {
            if set.task != id || set.profile != saved.profile || !set.writable() || set.pieces.is_empty()
                || set.references().any(|r| r.profile != set.profile)
                || compose_checked(text, &set.pieces, |_| Ok(())).as_deref() != Ok(m.text.as_str())
            {
                return Err(unavailable());
            }
        } else if text != m.text {
            return Err(unavailable());
        }
        // Une ancienne révision Bash peut être relue dans le champ. L’envoi
        // volontaire vérifiera les références et la révision actuelles.
        let draft = Draft { text: text.to_owned(), files: m.files.clone() };
        DraftsStore::global(cx).update(cx, |d, cx| d.restore_queued_draft(id, draft, pieces, cx))?;
        // La reprise peut resserrer les autorisations, jamais les étendre.
        // Ne pas appeler choose_mode, qui pourrait répondre à une carte active.
        let current = self.mode_choice.get(id).copied().or_else(|| self.meta.get(id).and_then(|meta| meta.mode));
        if let Some(mode) = m.mode && matches!((mode, current),
            (PermissionMode::Plan, _)
            | (PermissionMode::Ask, None | Some(PermissionMode::Auto | PermissionMode::Full))
            | (PermissionMode::Auto, Some(PermissionMode::Full))
        ) {
            self.mode_choice.insert(id.to_owned(), mode);
        }
        self.choose(id, choice, cx);
        Ok(())
    }
}
