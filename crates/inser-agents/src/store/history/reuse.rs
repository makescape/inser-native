//! Réutiliser le texte d'un message sous Bash, si cette session ne propose
//! aucun retour certifié. Aucun appel au moteur ni lecture d'un fichier joint.

use super::*;
use crate::compose::attachments::split_attachments;
use crate::compose::drafts::DraftsStore;
use crate::compose::excerpts::{Instruction, digest};
use crate::thread::rows::UserRow;

#[cfg(test)]
mod tests;

/// L'aperçu éphémère ne contient que le texte déjà filtré.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextReuse {
    pub ticket: u64,
    pub turn: i64,
    pub text: String,
    pub attachments: bool,
    pub masked: bool,
    pub review: bool,
}

#[derive(PartialEq, Eq)]
struct Source {
    epoch: u64,
    profile: String,
    revision: i64,
    entries: usize,
    seq: i64,
    time: i64,
    turn: i64,
    digest: String,
    task: String,
}

pub(super) struct Preview {
    source: Source,
    draft: crate::compose::drafts::saved::DraftStamp,
    shown: TextReuse,
}

fn stale() -> &'static str {
    tr("The thread or draft changed. Select the message again.",
       "Le fil ou le brouillon a changé. Sélectionne à nouveau le message.")
}

fn is_first(draft: &str, text: &str) -> bool {
    draft.strip_prefix(text).is_some_and(|rest| rest.is_empty() || rest.starts_with("\n\n"))
}

impl AgentsStore {
    fn accepts_local_text(&self, id: &str) -> bool {
        self.is_bash() && self.session_connected(id) && self.connected
            && !self.switching_harness() && !self.rewind_offered_for(id) && !self.undo_turn_offered()
            && !self.rt.conversation_revisions.contains_key(id) && !self.rt.history.rewinds.contains_key(id)
            && !self.worker_session(id) && !crate::catalog::is_hidden(&self.catalog, id)
    }

    /// Ne pas confondre le numéro de tour avec le rang de l'entrée, réutilisable
    /// après une réécriture. Une consigne de guidage n'ouvre pas un nouveau tour.
    fn local_message(&self, id: &str, seq: i64) -> Option<(&Entry, i64, &str)> {
        if seq <= 0 || !self.accepts_local_text(id) { return None }
        let entries = &self.logs.get(id)?.entries;
        let mut matching = entries.iter().filter(|e| e.seq == seq);
        let entry = matching.next()?;
        let turn = entry.turn.filter(|n| *n > 0)?;
        let [Block::Text { text }] = entry.content.as_slice() else { return None };
        if matching.next().is_some() || entry.role != Role::User || entry.origin.is_some() || entry.message.is_some()
            || text.trim().is_empty() || entries.iter().find(|e| e.turn == Some(turn) && e.role == Role::User)?.seq != seq
        {
            return None;
        }
        Some((entry, turn, text))
    }

    pub fn reusable_turn(&self, id: &str, row: &UserRow) -> Option<i64> {
        let seq = row.id.strip_suffix(":0")?.parse().ok()?;
        let (entry, turn, text) = self.local_message(id, seq)?;
        if entry.ts_ms != row.ts || row.origin.is_some() || text != row.text
            || text.contains('\n') && split_attachments(text).0.trim().is_empty()
        {
            return None;
        }
        Some(turn)
    }

    pub fn text_reuse_blocker(&self, id: &str, drafts: &DraftsStore) -> Option<&'static str> {
        if let Some(reason) = self.rewind_blocker(id) { return Some(reason) }
        let Some(scope) = self.saved_draft_scope(id) else { return Some(tr(
            "Wait until the session and its profile can be verified.",
            "Attends que la session et son profil soient vérifiés.",
        )) };
        if !self.accepts_local_text(id) || self.rt.queue_profile.as_ref() != Some(&scope.profile)
            || !self.rt.queue_loaded || self.rt.unsure_holds.contains(id) || self.edit_unsettled(id)
            || self.variant_busy(id) || self.fresh_context_armed(id)
            || self.queues.get(id).is_some_and(|q| !q.items.is_empty() || q.relay_pause.is_some())
        {
            return Some(tr("Check the queue, pending sends and any /clear choice first.",
                "Vérifie d’abord la file, les envois en attente et tout choix /clear."));
        }
        if drafts.correction_id(id).is_some() || drafts.goal_mode(id) || drafts.picking_folder(id)
            || drafts.reading_attachments(id) || drafts.excerpts_hidden(id)
            || drafts.excerpt_set(id).is_some_and(|s| s.profile != scope.profile || s.task != id)
            || drafts.returned_message(id).is_some_and(|m| m.profile != scope.profile || m.inserted || m.cards.is_some() || !m.files.is_empty())
        {
            return Some(tr("Finish reviewing your draft and its attachments first.",
                "Termine d’abord la relecture de ton brouillon et de ses pièces jointes."));
        }
        None
    }

    fn local_source(&self, id: &str, seq: i64) -> Option<Source> {
        let (entry, turn, text) = self.local_message(id, seq)?;
        let task = self.tasks.get(id)?;
        Some(Source {
            epoch: self.epoch, profile: self.saved_draft_scope(id)?.profile,
            revision: self.transcript_revision(id), entries: self.entries_of(id).len(),
            seq, time: entry.ts_ms, turn, digest: digest(text),
            task: digest(&serde_json::json!([id,task.engine,task.instance,task.repo,task.account]).to_string()),
        })
    }

    pub fn preview_text_reuse(&mut self, id: &str, row: &UserRow, cx: &mut Context<Self>) {
        let Some(turn) = self.reusable_turn(id, row) else { return };
        let Some(seq) = row.id.strip_suffix(":0").and_then(|s| s.parse().ok()) else { return };
        let Some(source) = self.local_source(id, seq) else { return };
        if let Err(e) = self.load_fresh_contexts(cx) { return Self::fail(cx, e) }
        let drafts = DraftsStore::global(cx);
        if let Some(reason) = self.text_reuse_blocker(id, drafts.read(cx)) { return Self::fail(cx, reason) }
        if !drafts.read(cx).loaded { drafts.update(cx, |d, cx| d.load(cx)) }
        let (body, files) = split_attachments(&row.text);
        let safe = Instruction::new(&body);
        if safe.text().is_empty() { return Self::fail(cx, stale()) }
        let text = if safe.text() == body.trim() { body.clone() } else { safe.text().to_owned() };
        let shown = TextReuse {
            turn, ticket: self.next_ticket(), text, masked: safe.masked() != 0,
            attachments: !files.is_empty(), review: Self::review_blocks(&body),
        };
        let draft = drafts.read(cx).draft_stamp(id);
        self.select_history_profile();
        self.rt.history.reuses.insert(id.into(), Preview { source, draft, shown });
        self.changed_volatile(cx);
    }

    pub fn text_reuse(&self, id: &str) -> Option<&TextReuse> {
        let preview = self.rt.history.reuses.get(id)?;
        let source = &preview.source;
        (self.accepts_local_text(id) && self.connected_profile().is_some()
            && self.epoch == source.epoch && self.draft_profile() == source.profile
            && self.transcript_revision(id) == source.revision
            && self.entries_of(id).len() == source.entries).then_some(&preview.shown)
    }

    pub fn text_reuse_warning(&self, id: &str, drafts: &DraftsStore) -> Option<&'static str> {
        let preview = self.rt.history.reuses.get(id)?;
        if preview.draft != drafts.draft_stamp(id) { return Some(stale()) }
        if drafts.drafts.get(id).is_some_and(|d| is_first(&d.text, &preview.shown.text)) {
            return Some(tr("This text already starts your draft.", "Ce texte est déjà au début du brouillon."));
        }
        self.text_reuse_blocker(id, drafts)
    }

    /// Une confirmation unique, même si deux fenêtres ont présenté la même
    /// action ou si le texte a été effacé puis ressaisi entre les deux clics.
    pub fn finish_text_reuse(&mut self, id: &str, ticket: u64, add: bool, cx: &mut Context<Self>) {
        if self.text_reuse(id).is_none_or(|shown| shown.ticket != ticket) { return }
        let drafts = DraftsStore::global(cx);
        if add && let Some(reason) = self.text_reuse_warning(id, drafts.read(cx)) {
            return Self::fail(cx, reason);
        }
        let Some(preview) = self.rt.history.reuses.remove(id) else { return };
        self.changed_volatile(cx);
        if !add { return }
        if self.local_source(id, preview.source.seq).as_ref() != Some(&preview.source)
            || !drafts.update(cx, |d, cx| d.recover_for_rewind(id, cx))
            || preview.draft != drafts.read(cx).draft_stamp(id)
            || self.text_reuse_blocker(id, drafts.read(cx)).is_some()
        {
            return Self::fail(cx, stale());
        }
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft(id);
            if is_first(&draft.text, &preview.shown.text) { return }
            draft.text = if draft.text.is_empty() { preview.shown.text }
                else { format!("{}\n\n{}", preview.shown.text, draft.text) };
            d.set_draft(id, draft, cx);
            // En cas d'échec, DraftsStore conserve le champ et signale la non-sauvegarde.
            d.flush(id, cx);
        });
    }
}
