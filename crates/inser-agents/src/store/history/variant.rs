//! Modifier depuis un message choisi (US06, FR-006) : le parcours du store.
//!
//! [`AgentsStore::edit_from_message`] ouvre l'aperçu : la frontière juste avant le message (la base
//! pour le premier), les tours affectés, les effets externes déjà produits, les fichiers et leurs
//! écarts selon le choix. Rien ne part avant [`AgentsStore::confirm_variant`], qui exige le jeton
//! de l'aperçu affiché (une autre fenêtre ou un choix changé le périme), un fil et des fichiers
//! inchangés, une session au repos sans édition en cours.
//!
//! La confirmation écrit d'abord le reçu ([`VariantRecord`], par profil, sans contenu de fichier) ;
//! un stockage insuffisant refuse avant toute copie. Puis copie isolée, relecture, vérification
//! séparée du préfixe de fil et du contenu, et seulement alors le brouillon de la variante (son
//! texte, jamais envoyé). Une réponse perdue, un refus, une copie partielle ou une interruption
//! laissent la variante non démarrée et identifiable : [`AgentsStore::resume_variant`] relit la
//! même variante (jamais une seconde création), [`AgentsStore::keep_variant_draft_only`] garde le
//! texte à côté du brouillon de la source. Aucune annulation en série, aucune restauration de la
//! source, aucun envoi automatique.
//!
//! Sans garantie de l'hôte (tous les hôtes actuels), l'action reste le refus sûr : le texte devient
//! récupérable, rien n'est appelé. Le double strict ([`crate::review::variant::double`]) qualifie
//! le parcours, sous harness simulé seulement.

use std::collections::BTreeSet;
use std::time::Duration;

use gpui_kit::{Context, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use super::Recovered;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::harness::fresh_task_id;
use crate::persist::storage;
use crate::review::variant::double::{Copy, VariantDouble, activate_from_env, qualified_double};
use crate::review::variant::{
    Anchor, FilesChoice, Mismatch, Phase, Tree, VariantPreview, VariantRecord, affected_of, external_effects, host_refusal,
    mismatch_reason, parse_records, point_missing, prefix_digest, prefix_of, records_key, restored, tree_digest,
    upsert_record, user_order, verify,
};
use crate::store::{AgentsStore, HarnessLink};
use crate::toasts::Tone;

/// La variante d'une session source.
#[derive(Debug, Clone, Default)]
pub struct VariantState {
    /// L'aperçu ouvert, avant confirmation.
    pub preview: Option<VariantPreview>,
    /// La dernière variante confirmée (ou relue au redémarrage).
    pub record: Option<VariantRecord>,
    /// Copie, relecture ou reprise en cours.
    pub busy: bool,
    /// Le dernier refus, lisible, sans effet.
    pub refusal: Option<String>,
    /// L'attendu détaillé (préfixe, fichiers), en mémoire seulement.
    expected: Option<(Vec<(i64, String)>, Tree)>,
    ticket: u64,
}

fn busy_text() -> String {
    tr(
        "A variant of this session is being created.",
        "Une variante de cette session est en cours de création.",
    )
    .into()
}

fn thread_changed() -> String {
    tr(
        "Nothing was copied: the thread changed since the comparison. Open it again from the message.",
        "Rien n’a été copié : le fil a changé depuis la comparaison. Rouvre-la depuis le message.",
    )
    .into()
}

fn preview_changed() -> String {
    tr(
        "Nothing was copied: the comparison changed since it was shown (another window or another choice). Check it, then confirm again.",
        "Rien n’a été copié : la comparaison a changé depuis son affichage (autre fenêtre ou autre choix). Vérifie-la, puis confirme à nouveau.",
    )
    .into()
}

fn files_changed() -> String {
    tr(
        "Nothing was copied: the files changed since the comparison. Open it again from the message.",
        "Rien n’a été copié : les fichiers ont changé depuis la comparaison. Rouvre-la depuis le message.",
    )
    .into()
}

impl AgentsStore {
    // ---------- lecture ----------

    /// La variante de la session `task_id` pour le profil en service.
    pub fn variant(&self, task_id: &str) -> Option<&VariantState> {
        if !matches!(self.link, HarnessLink::Lost { .. })
            && self.rt.history.profile.as_ref().is_some_and(|p| *p != self.draft_profile())
        {
            return None;
        }
        self.rt.history.variants.get(task_id)
    }

    /// Une copie, une relecture ou une reprise est en cours pour cette source.
    pub fn variant_busy(&self, task_id: &str) -> bool {
        self.variant(task_id).is_some_and(|v| v.busy)
    }

    /// Les sessions sources dont la variante est en copie, relecture ou reprise, pour le profil en
    /// service (même garde que [`AgentsStore::variant`]), triées. Le shell n'ouvre le brouillon
    /// d'une variante prête que s'il a vu sa source passer par cet état.
    pub fn busy_variant_sources(&self) -> Vec<String> {
        let mut sources: Vec<String> = self
            .rt
            .history
            .variants
            .keys()
            .filter(|id| self.variant(id).is_some_and(|v| v.busy))
            .cloned()
            .collect();
        sources.sort();
        sources
    }

    /// Le brouillon de la variante vérifiée : son identifiant et son texte (jamais envoyé).
    pub fn variant_draft(&self, task_id: &str) -> Option<(String, String)> {
        self.variant(task_id)
            .and_then(|v| v.record.as_ref())
            .filter(|r| r.phase == Phase::Ready)
            .map(|r| (r.variant_id.clone(), r.text.clone()))
    }

    /// Le parcours complet est qualifié ici (double strict, harness simulé seulement).
    pub fn variant_qualified(cx: &gpui_kit::App) -> bool {
        qualified_double(cx).is_some()
    }

    fn variant_mut(&mut self, task_id: &str) -> &mut VariantState {
        if self.connected && matches!(self.link, HarnessLink::Ready) {
            self.select_history_profile();
        }
        self.rt.history.variants.entry(task_id.to_string()).or_default()
    }

    fn variant_refused(&mut self, task_id: &str, reason: String, cx: &mut Context<Self>) -> Task<()> {
        self.variant_mut(task_id).refusal = Some(reason.clone());
        Self::toast(cx, reason, Tone::Warning);
        self.changed(cx);
        Task::ready(())
    }

    /// Ce qui empêche d'ouvrir ou de confirmer une variante.
    fn variant_blocker(&self, task_id: &str) -> Option<String> {
        if let Some(v) = self.variant(task_id) {
            if v.busy {
                return Some(busy_text());
            }
            if let Some(r) = v.record.as_ref().filter(|r| r.unsettled()) {
                return Some(tr_format!(
                    "The variant from message {} is incomplete: resume the copy or keep the draft only first.",
                    "La variante depuis le message {} est incomplète : reprends la copie ou garde le brouillon seul d’abord.",
                    r.turn
                ));
            }
        }
        if self.edit_unsettled(task_id) {
            return Some(
                tr(
                    "An edit of this thread is in progress or must be checked first.",
                    "Une édition de ce fil est en cours ou doit d’abord être vérifiée.",
                )
                .into(),
            );
        }
        self.session_blocker(task_id).map(Into::into)
    }

    // ---------- aperçu ----------

    /// Ouvre la comparaison depuis le message du tour `turn`. Sur un hôte qui ne garantit pas la
    /// reprise exacte : refus sûr, sans appel ; le texte devient récupérable à côté du brouillon.
    pub fn edit_from_message(&mut self, task_id: &str, turn: i64, cx: &mut Context<Self>) -> Result<(), String> {
        let order = self.logs.get(task_id).map(|l| user_order(&l.entries)).unwrap_or_default();
        let (Some(anchor), Some(text)) = (
            Anchor::before(turn, &order),
            order.iter().find(|(t, _)| *t == turn).map(|(_, text)| text.clone()),
        ) else {
            return Err(tr("This message is no longer in the thread.", "Ce message n’est plus dans le fil.").into());
        };
        activate_from_env(cx);
        let Some(double) = qualified_double(cx) else {
            let reason = host_refusal();
            let edit = self.edit_mut(task_id);
            edit.recovered = Some(Recovered { turn: Some(turn), text });
            edit.refusal = Some(reason.clone());
            self.changed(cx);
            return Err(reason);
        };
        self.restore_variants(cx);
        if let Some(reason) = self.variant_blocker(task_id) {
            // Montré dans le panneau ; pendant une copie, l'état en cours prime.
            if !self.variant_busy(task_id) {
                self.variant_mut(task_id).refusal = Some(reason.clone());
                self.changed(cx);
            }
            return Err(reason);
        }
        double.seed_us06(task_id, &order);
        double.sync_messages(task_id, &order);
        let Some(source) = double.source(task_id) else {
            return Err(tr("This session can’t be read.", "Cette session est illisible.").into());
        };
        let affected = affected_of(&order, turn);
        let turns: Vec<i64> = affected.iter().map(|(t, _)| *t).collect();
        let external = self.logs.get(task_id).map(|l| external_effects(&l.entries, &turns)).unwrap_or_default();
        let untracked: BTreeSet<String> = source.current.iter().filter(|(_, i)| !i.tracked).map(|(p, _)| p.clone()).collect();
        let token = self.next_ticket();
        let preview = VariantPreview {
            source: task_id.to_string(),
            turn,
            text,
            anchor,
            prefix: prefix_of(&order, anchor),
            affected,
            external,
            point: source.points.get(&anchor.key()).cloned(),
            current: source.current,
            choice: FilesChoice::Keep,
            untracked,
            token,
            order_digest: self.thread_print(task_id).order_digest(),
        };
        let v = self.variant_mut(task_id);
        v.preview = Some(preview);
        v.refusal = None;
        if v.record.as_ref().is_some_and(|r| !r.unsettled()) {
            v.record = None;
        }
        self.changed(cx);
        Ok(())
    }

    fn edit_preview(&mut self, task_id: &str, change: impl FnOnce(&mut VariantPreview), cx: &mut Context<Self>) -> bool {
        if self.variant_busy(task_id) || self.variant(task_id).is_none_or(|v| v.preview.is_none()) {
            return false;
        }
        let token = self.next_ticket();
        let v = self.variant_mut(task_id);
        if let Some(p) = v.preview.as_mut() {
            change(p);
            p.token = token;
        }
        v.refusal = None;
        self.changed(cx);
        true
    }

    /// Choisit les fichiers de la variante. Le point absent est refusé avec son motif.
    pub fn choose_variant_files(&mut self, task_id: &str, choice: FilesChoice, cx: &mut Context<Self>) -> bool {
        let point = self.variant(task_id).and_then(|v| v.preview.as_ref()).map(VariantPreview::point_available);
        if choice == FilesChoice::FromPoint && point == Some(false) {
            self.variant_refused(task_id, point_missing(), cx).detach();
            return false;
        }
        self.edit_preview(task_id, |p| p.choice = choice, cx)
    }

    /// Ajoute ou retire un fichier non suivi de la copie (Conserver mes fichiers).
    pub fn toggle_variant_untracked(&mut self, task_id: &str, path: &str, cx: &mut Context<Self>) -> bool {
        let known = self
            .variant(task_id)
            .and_then(|v| v.preview.as_ref())
            .is_some_and(|p| p.current.get(path).is_some_and(|i| !i.tracked));
        known
            && self.edit_preview(
                task_id,
                |p| {
                    if !p.untracked.remove(path) {
                        p.untracked.insert(path.to_string());
                    }
                },
                cx,
            )
    }

    /// Ferme la comparaison sans rien faire. Sans effet pendant une copie.
    pub fn cancel_variant(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.variant_busy(task_id) || self.variant(task_id).is_none_or(|v| v.preview.is_none() && v.refusal.is_none()) {
            return false;
        }
        let v = self.variant_mut(task_id);
        v.preview = None;
        v.refusal = None;
        self.changed(cx);
        true
    }

    /// Masque une variante réglée. Une variante incomplète reste affichée jusqu'à son règlement.
    pub fn dismiss_variant(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.variant(task_id) else { return false };
        if v.busy || v.preview.is_some() || v.record.as_ref().is_some_and(VariantRecord::unsettled) {
            return false;
        }
        self.rt.history.variants.remove(task_id);
        self.changed(cx);
        true
    }

    // ---------- confirmation ----------

    /// Écrit le reçu, copie, relit et vérifie ; ouvre seulement le brouillon de la variante.
    /// `token` : celui de l'aperçu affiché.
    pub fn confirm_variant(&mut self, task_id: &str, token: u64, cx: &mut Context<Self>) -> Task<()> {
        if self.variant_busy(task_id) {
            return Task::ready(());
        }
        let Some(preview) = self.variant(task_id).and_then(|v| v.preview.clone()) else {
            return self.variant_refused(
                task_id,
                tr("Nothing to confirm: open the comparison again.", "Rien à confirmer : rouvre la comparaison.").into(),
                cx,
            );
        };
        if preview.token != token {
            return self.variant_refused(task_id, preview_changed(), cx);
        }
        let Some(double) = qualified_double(cx) else {
            self.variant_mut(task_id).preview = None;
            return self.variant_refused(task_id, host_refusal(), cx);
        };
        if self.thread_print(task_id).order_digest() != preview.order_digest {
            self.variant_mut(task_id).preview = None;
            return self.variant_refused(task_id, thread_changed(), cx);
        }
        if let Some(reason) = self.variant_blocker(task_id) {
            return self.variant_refused(task_id, reason, cx);
        }
        let unchanged = double
            .source(task_id)
            .is_some_and(|s| s.current == preview.current && s.points.get(&preview.anchor.key()) == preview.point.as_ref());
        if !unchanged {
            self.variant_mut(task_id).preview = None;
            return self.variant_refused(task_id, files_changed(), cx);
        }
        let expected = match preview.expected() {
            Ok(tree) => tree,
            Err(reason) => return self.variant_refused(task_id, reason, cx),
        };
        let record = VariantRecord {
            v: 1,
            variant_id: fresh_task_id(),
            source: task_id.to_string(),
            turn: preview.turn,
            anchor: preview.anchor,
            choice: preview.choice,
            untracked: match preview.choice {
                FilesChoice::Keep => preview.untracked.iter().cloned().collect(),
                FilesChoice::FromPoint => vec![],
            },
            text: preview.text.clone(),
            prefix_digest: prefix_digest(&preview.prefix),
            prefix_len: preview.prefix.len(),
            tree_digest: tree_digest(&expected),
            phase: Phase::Copying,
            reason: None,
        };
        if let Err(e) = self.save_variant(&record, cx) {
            return self.variant_refused(
                task_id,
                tr_format!(
                    "Nothing was copied: the variant couldn’t be recorded first ({e}). The source is unchanged.",
                    "Rien n’a été copié : la variante n’a pas pu être enregistrée avant ({e}). La source est inchangée.",
                ),
                cx,
            );
        }
        let ticket = self.next_ticket();
        let v = self.variant_mut(task_id);
        v.busy = true;
        v.record = Some(record);
        v.preview = None;
        v.refusal = None;
        v.expected = Some((preview.prefix.clone(), expected));
        v.ticket = ticket;
        self.changed(cx);
        self.run_variant(task_id, ticket, double, false, cx)
    }

    /// Reprend la variante incomplète : relit la même, la complète ou la crée si elle manque.
    pub fn resume_variant(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.restore_variants(cx);
        if self.variant_busy(task_id) {
            return Task::ready(());
        }
        let Some(record) = self.variant(task_id).and_then(|v| v.record.clone()).filter(VariantRecord::unsettled) else {
            return self.variant_refused(task_id, tr("There is no variant to resume.", "Aucune variante à reprendre.").into(), cx);
        };
        let Some(double) = qualified_double(cx) else {
            return self.variant_refused(task_id, host_refusal(), cx);
        };
        if record.choice == FilesChoice::FromPoint
            && double.source(&record.source).is_none_or(|s| !s.points.contains_key(&record.anchor.key()))
        {
            return self.variant_settled(task_id, record, Phase::Incomplete, Some(point_missing()), cx);
        }
        let ticket = self.next_ticket();
        let v = self.variant_mut(task_id);
        v.busy = true;
        v.refusal = None;
        v.ticket = ticket;
        self.changed(cx);
        self.run_variant(task_id, ticket, double, true, cx)
    }

    fn run_variant(&mut self, task_id: &str, ticket: u64, double: VariantDouble, resume: bool, cx: &mut Context<Self>) -> Task<()> {
        let delay = double.take_delay();
        let id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            if let Some(ms) = delay {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
            }
            // Deux étapes : une fermeture entre la copie et sa vérification laisse un reçu « copiée ».
            let copied = this
                .update(cx, |s, cx| s.variant_copy(&id, ticket, &double, resume, cx))
                .ok()
                .flatten();
            if copied.is_some() {
                let _ = this.update(cx, |s, cx| s.variant_check(&id, ticket, &double, cx));
            }
        })
    }

    fn current_variant(&self, task_id: &str, ticket: u64) -> Option<VariantRecord> {
        self.variant(task_id).filter(|v| v.busy && v.ticket == ticket).and_then(|v| v.record.clone())
    }

    /// La copie (ou, en reprise, la relecture d'abord) ; `None` : rien à vérifier.
    fn variant_copy(&mut self, task_id: &str, ticket: u64, double: &VariantDouble, resume: bool, cx: &mut Context<Self>) -> Option<()> {
        let mut record = self.current_variant(task_id, ticket)?;
        let untracked: BTreeSet<String> = record.untracked.iter().cloned().collect();
        let call = |create: bool| {
            if create {
                double.create(&record.source, &record.variant_id, record.anchor, record.choice, &untracked)
            } else {
                double.repair(&record.source, &record.variant_id, record.anchor, record.choice, &untracked)
            }
        };
        let answer = if resume {
            // Relire d'abord : une copie complète ne se refait pas.
            match double.read(&record.variant_id) {
                Ok(copy) if self.check_copy(task_id, &record, &copy).is_ok() => Ok(()),
                Ok(_) => call(false),
                Err(_) => call(true),
            }
        } else {
            call(true)
        };
        match answer {
            Ok(()) => {
                record.phase = Phase::Copied;
                // Sans reçu « copiée », la relecture au redémarrage reste possible (reçu « en copie »).
                let _ = self.save_variant(&record, cx);
                self.variant_mut(task_id).record = Some(record);
                Some(())
            }
            Err(e) => {
                let exists = double.read(&record.variant_id).is_ok();
                let reason = if exists {
                    tr_format!(
                        "No confirmation for the copy ({e}). The variant stays unstarted and nothing was sent; the source is unchanged. Resume the copy to check it, or keep the draft only.",
                        "Pas de confirmation de la copie ({e}). La variante reste non démarrée et rien n’est parti ; la source est inchangée. Reprends la copie pour la vérifier, ou garde le brouillon seul.",
                    )
                } else {
                    tr_format!(
                        "The copy was refused ({e}). Nothing was created or sent; the source is unchanged. Resume the copy, or keep the draft only.",
                        "La copie a été refusée ({e}). Rien n’a été créé ni envoyé ; la source est inchangée. Reprends la copie, ou garde le brouillon seul.",
                    )
                };
                self.variant_settled(task_id, record, Phase::Incomplete, Some(reason), cx).detach();
                None
            }
        }
    }

    /// Le préfixe de fil et le contenu, séparément ; puis les empreintes du reçu.
    fn check_copy(&self, task_id: &str, record: &VariantRecord, copy: &Copy) -> Result<(), String> {
        if copy.source != record.source {
            return Err(mismatch_reason(&[Mismatch::Digest]));
        }
        if let Some((prefix, tree)) = self.variant(task_id).and_then(|v| v.expected.as_ref()) {
            let mismatches = verify(prefix, tree, &copy.prefix, &copy.tree);
            if !mismatches.is_empty() {
                return Err(mismatch_reason(&mismatches));
            }
        }
        if copy.prefix.len() != record.prefix_len {
            return Err(mismatch_reason(&[Mismatch::PrefixLength { expected: record.prefix_len, found: copy.prefix.len() }]));
        }
        if prefix_digest(&copy.prefix) != record.prefix_digest || tree_digest(&copy.tree) != record.tree_digest {
            return Err(mismatch_reason(&[Mismatch::Digest]));
        }
        Ok(())
    }

    /// Relit la copie et la vérifie ; vérifiée, le brouillon de la variante est créé.
    fn variant_check(&mut self, task_id: &str, ticket: u64, double: &VariantDouble, cx: &mut Context<Self>) {
        let Some(record) = self.current_variant(task_id, ticket) else { return };
        let checked = match double.read(&record.variant_id) {
            Err(e) => Err(tr_format!(
                "The copy couldn’t be read back ({e}). The variant stays unstarted; the source is unchanged.",
                "La copie n’a pas pu être relue ({e}). La variante reste non démarrée ; la source est inchangée.",
            )),
            Ok(copy) => self.check_copy(task_id, &record, &copy),
        };
        if let Err(reason) = checked {
            self.variant_settled(task_id, record, Phase::Incomplete, Some(reason), cx).detach();
            return;
        }
        // Le brouillon de la variante : jamais écrasé s'il existe déjà (reprise après redémarrage).
        let (key, text) = (record.variant_id.clone(), record.text.clone());
        let saved = DraftsStore::global(cx).update(cx, |d, cx| {
            if !d.draft(&key).text.is_empty() {
                return true;
            }
            d.set_draft(&key, Draft::text(text), cx);
            d.flush(&key, cx)
        });
        if !saved {
            let reason = tr(
                "The copy is checked, but its draft couldn’t be saved. Nothing was sent. Resume to try again, or keep the draft only.",
                "La copie est vérifiée, mais son brouillon n’a pas pu être enregistré. Rien n’est parti. Reprends pour réessayer, ou garde le brouillon seul.",
            );
            self.variant_settled(task_id, record, Phase::Incomplete, Some(reason.into()), cx).detach();
            return;
        }
        self.variant_settled(task_id, record, Phase::Ready, None, cx).detach();
    }

    /// Fixe l'issue, l'enregistre et libère la source.
    fn variant_settled(&mut self, task_id: &str, mut record: VariantRecord, phase: Phase, reason: Option<String>, cx: &mut Context<Self>) -> Task<()> {
        record.phase = phase;
        record.reason = reason;
        let saved = self.save_variant(&record, cx);
        let v = self.variant_mut(task_id);
        v.busy = false;
        v.record = Some(record);
        v.refusal = saved.err().map(|e| {
            tr_format!(
                "This outcome couldn’t be recorded ({e}). After a restart, the variant will be checked again.",
                "Cette issue n’a pas pu être enregistrée ({e}). Après un redémarrage, la variante sera vérifiée à nouveau.",
            )
        });
        self.changed(cx);
        Task::ready(())
    }

    /// Garde seulement le texte, à côté du brouillon de la source (rien n'est envoyé ni copié).
    pub fn keep_variant_draft_only(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.variant_busy(task_id) || self.turn_edit_busy(task_id) {
            return false;
        }
        let Some(v) = self.variant(task_id) else { return false };
        let unsettled = v.record.clone().filter(VariantRecord::unsettled);
        let Some((turn, text)) = unsettled
            .as_ref()
            .map(|r| (r.turn, r.text.clone()))
            .or_else(|| v.preview.as_ref().map(|p| (p.turn, p.text.clone())))
        else {
            return false;
        };
        let edit = self.edit_mut(task_id);
        edit.recovered = Some(Recovered { turn: Some(turn), text });
        edit.refusal = None;
        if let Some(record) = unsettled {
            self.variant_settled(task_id, record, Phase::DraftOnly, None, cx).detach();
        }
        self.variant_mut(task_id).preview = None;
        self.changed(cx);
        true
    }

    // ---------- reçus ----------

    fn save_variant(&self, record: &VariantRecord, cx: &mut Context<Self>) -> Result<(), String> {
        let storage = storage(cx);
        let key = records_key(&self.draft_profile());
        let _guard = storage.guard(&key)?;
        let mut list = match storage.try_get(&key)? {
            Some(text) => parse_records(&serde_json::from_str(&text).unwrap_or(Value::Null)),
            None => vec![],
        };
        upsert_record(&mut list, record.clone());
        storage.set_durable(&key, &list)
    }

    /// Relit les reçus du profil : une variante interrompue (fermeture, redémarrage) redevient
    /// identifiable, à reprendre. Rend le nombre de variantes ajoutées. Appelé à chaque connexion
    /// par [`AgentsStore::reconcile_turn_edits`], puis avant chaque aperçu ou reprise.
    pub fn restore_variants(&mut self, cx: &mut Context<Self>) -> usize {
        if !self.connected || !matches!(self.link, HarnessLink::Ready) {
            return 0;
        }
        self.select_history_profile();
        let key = records_key(&self.draft_profile());
        let list = parse_records(&storage(cx).get_json(&key));
        let mut added = 0;
        for record in list.into_iter().filter(VariantRecord::unsettled).map(restored) {
            let v = self.rt.history.variants.entry(record.source.clone()).or_default();
            if v.busy || v.record.as_ref().is_some_and(|r| r.unsettled() || r.variant_id == record.variant_id) {
                continue;
            }
            v.record = Some(record);
            added += 1;
        }
        if added > 0 {
            self.changed(cx);
        }
        added
    }
}
