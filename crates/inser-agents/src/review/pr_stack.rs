//! US18 · T086, T088 · Le pupitre de pile d'un profil : une opération explicite à la fois,
//! séquencée couche par couche, interrompue à la première divergence.
//!
//! - [`StackDesk::observe`] recalcule la pile à chaque lecture (et donc après chaque reçu) avec
//!   la ligne de base acceptée, les reçus de squash (US17) et les revalidations acquises. La
//!   première lecture fixe la ligne de base ; une relation changée ensuite reste isolée jusqu'à
//!   sa correction ([`StackDesk::acknowledge`], seulement pour une relation déclarée). Une
//!   relation déduite, ambiguë ou cyclique n'est jamais acceptée ici : elle se corrige sur la forge.
//! - [`prepare`] montre l'aperçu d'une seule étape, celle que la pile propose ; [`confirm`] exige
//!   l'empreinte montrée et ne laisse partir qu'une opération par dépôt et compte ; `inser-core`
//!   relit tout et refuse toute divergence avant l'unique effet. Aucune étape suivante n'est
//!   lancée d'ici : la pile est relue puis une nouvelle étape est proposée.
//! - Une issue à vérifier bloque tout nouvel aperçu, toute confirmation et la fusion de la pile
//!   jusqu'à la relecture ([`reconcile`]). Rien n'est renvoyé à l'aveugle.
//! - Les reçus survivent aux échecs, aux interruptions et aux relances ([`StackJournal`]).
//! - [`StackDesk::squash_gate`] est le verrou aval à appeler avant toute fusion réelle (US17).

use std::collections::BTreeMap;
use std::sync::Arc;

use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_ci::squash::SquashReceipt;
use inser_core::session_panel::pr_stack::{
    self as protocol, Baseline, Link, OpPreview, OpResult, Revalidation, StackBlock, StackForge, StackInputs, StackProjection,
    StackReading, StackReceipt, StackScope, Step,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::persist::Storage;

/// Reçus gardés au plus.
pub const MAX_RECEIPTS: usize = 32;
/// Reçus de squash (US17) gardés au plus.
pub const MAX_SQUASHED: usize = 32;
/// Version du journal gardé.
pub const JOURNAL_VERSION: u8 = 1;

/// Où en est une opération.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// API publique, sérialisée dans le journal et filtrée par motif dans inser-agents-shell : mettre `Settled` en boîte la changerait sans gain mesuré.
#[allow(clippy::large_enum_variant)]
pub enum OpStage {
    Previewed,
    Sending,
    Settled(OpResult),
}

/// L'opération en cours d'une pile (dépôt et compte).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpIntent {
    pub preview: OpPreview,
    pub stage: OpStage,
    /// Envois partis (jamais plus d'un sans relecture concluante).
    pub sent: u32,
    pub updated_at_ms: i64,
}

impl OpIntent {
    pub fn locked(&self) -> bool {
        match &self.stage {
            OpStage::Previewed => false,
            OpStage::Sending => true,
            OpStage::Settled(result) => result.unsettled(),
        }
    }

    pub fn result(&self) -> Option<&OpResult> {
        match &self.stage {
            OpStage::Settled(result) => Some(result),
            _ => None,
        }
    }
}

fn locked_block(intent: &OpIntent) -> StackBlock {
    if intent.stage == OpStage::Sending { StackBlock::Busy } else { StackBlock::MustReconcile }
}

/// Ce qu'une lecture a changé pour l'aperçu montré.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub projection: StackProjection,
    /// L'aperçu retiré et pourquoi (tête, base ou pile changées).
    pub dropped: Vec<StackBlock>,
}

/// Les piles d'un profil ; sérialisable pour être gardé.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackDesk {
    baselines: BTreeMap<String, Baseline>,
    intents: BTreeMap<String, OpIntent>,
    receipts: Vec<StackReceipt>,
    squashed: Vec<SquashReceipt>,
}

/// Les entrées de la projection, possédées.
#[derive(Clone, Debug, Default)]
pub struct OwnedInputs {
    pub squashed: Vec<SquashReceipt>,
    pub baseline: Baseline,
    pub revalidated: Vec<Revalidation>,
}

impl OwnedInputs {
    pub fn get(&self) -> StackInputs<'_> {
        StackInputs { squashed: &self.squashed, baseline: &self.baseline, revalidated: &self.revalidated }
    }
}

impl StackDesk {
    pub fn intent(&self, scope: &StackScope) -> Option<&OpIntent> {
        self.intents.get(&scope.key())
    }

    /// Tous les reçus, des plus anciens aux plus récents.
    pub fn receipts(&self) -> &[StackReceipt] {
        &self.receipts
    }

    /// Les reçus d'une pile.
    pub fn receipts_for<'a>(&'a self, scope: &'a StackScope) -> impl Iterator<Item = &'a StackReceipt> + 'a {
        let key = scope.key();
        self.receipts.iter().filter(move |r| r.scope_key == key)
    }

    pub fn baseline(&self, scope: &StackScope) -> Option<&Baseline> {
        self.baselines.get(&scope.key())
    }

    /// Range une fusion confirmée par US17 (une fois).
    pub fn note_squash(&mut self, receipt: &SquashReceipt) {
        if !self.squashed.iter().any(|r| r.pr.same(&receipt.pr) && r.merged_commit == receipt.merged_commit) {
            self.squashed.push(receipt.clone());
            if self.squashed.len() > MAX_SQUASHED {
                self.squashed.remove(0);
            }
        }
    }

    pub fn inputs(&self, scope: &StackScope) -> OwnedInputs {
        let key = scope.key();
        OwnedInputs {
            squashed: self.squashed.iter().filter(|r| r.account.eq_ignore_ascii_case(&scope.account)).cloned().collect(),
            baseline: self.baselines.get(&key).cloned().unwrap_or_default(),
            revalidated: self.receipts.iter().filter(|r| r.scope_key == key).filter_map(|r| r.revalidation().cloned()).collect(),
        }
    }

    /// Recalcule la pile d'une lecture fraîche. Complète la ligne de base avec les nouvelles
    /// relations certaines sans jamais remplacer une relation acceptée ; retire un aperçu que la
    /// lecture contredit.
    pub fn observe(&mut self, scope: &StackScope, reading: &StackReading) -> Observed {
        let inputs = self.inputs(scope);
        let projection = protocol::project(reading, inputs.get());
        if projection.account.eq_ignore_ascii_case(&scope.account) && reading.scope == *scope {
            let baseline = self.baselines.entry(scope.key()).or_default();
            for (key, parent) in projection.baseline() {
                baseline.entry(key).or_insert(parent);
            }
        }
        let mut dropped = Vec::new();
        if let Some(intent) = self.intents.get(&scope.key()).filter(|i| i.stage == OpStage::Previewed) {
            let preview = &intent.preview;
            match projection.layer(&preview.layer) {
                Some(layer) if matches!(preview.kind, protocol::OpKind::CreateChild { .. }) => {
                    if !layer.obs.head_ref.eq(&preview.base_ref_after) {
                        dropped.push(StackBlock::RelationChanged);
                    }
                }
                Some(layer) => {
                    if !layer.obs.head_sha.eq_ignore_ascii_case(&preview.head_sha) {
                        dropped.push(StackBlock::HeadChanged);
                    }
                    if matches!(preview.kind, protocol::OpKind::Retarget { .. }) && layer.obs.base_ref != preview.base_ref_before {
                        dropped.push(StackBlock::BaseChanged);
                    }
                }
                None => dropped.push(StackBlock::RelationChanged),
            }
            if projection.isolated.iter().any(|l| l.obs.pr.same(&preview.layer)) && !dropped.contains(&StackBlock::RelationChanged) {
                dropped.push(StackBlock::RelationChanged);
            }
            if !dropped.is_empty() {
                self.intents.remove(&scope.key());
            }
        }
        Observed { projection, dropped }
    }

    /// Accepte la relation déclarée actuelle d'une couche dont la parenté a changé. Une relation
    /// déduite, ambiguë ou cyclique attend sa correction sur la forge.
    pub fn acknowledge(&mut self, scope: &StackScope, projection: &StackProjection, pr: &inser_core::session_panel::pr_link::PrRef) -> Result<(), StackBlock> {
        if let Some(intent) = self.intents.get(&scope.key()).filter(|i| i.locked()) {
            return Err(locked_block(intent));
        }
        if projection.scope != *scope {
            return Err(StackBlock::RelationChanged);
        }
        let Some(layer) = projection.layer(pr) else { return Err(StackBlock::NotProposed) };
        let Link::Changed { now, .. } = &layer.link else { return Err(StackBlock::Uncertain) };
        self.baselines.entry(scope.key()).or_default().insert(pr.key(), now.clone());
        if self.intents.get(&scope.key()).is_some_and(|i| !i.locked()) {
            self.intents.remove(&scope.key());
        }
        Ok(())
    }

    /// Verrou aval : la fusion réelle (US17) de `pr` est refusée si la pile la bloque ou si une
    /// opération de pile attend son issue.
    pub fn squash_gate(&self, scope: &StackScope, projection: &StackProjection, pr: &inser_core::session_panel::pr_link::PrRef) -> Result<(), Vec<StackBlock>> {
        if let Some(intent) = self.intents.get(&scope.key()).filter(|i| i.locked()) {
            return Err(vec![locked_block(intent)]);
        }
        if projection.scope.key() != scope.key() || !projection.account.eq_ignore_ascii_case(&scope.account) {
            return Err(vec![StackBlock::RelationChanged]);
        }
        protocol::squash_gate(projection, pr)
    }

    fn store_preview(&mut self, scope: &StackScope, preview: OpPreview, now_ms: i64) -> Result<(), Vec<StackBlock>> {
        if let Some(intent) = self.intents.get(&scope.key()).filter(|i| i.locked()) {
            return Err(vec![locked_block(intent)]);
        }
        self.intents.insert(scope.key(), OpIntent { preview, stage: OpStage::Previewed, sent: 0, updated_at_ms: now_ms });
        Ok(())
    }

    /// Prend l'aperçu montré pour l'envoyer : même empreinte, même portée, confirmable, aucun
    /// autre envoi ni issue à relire.
    pub fn begin(&mut self, scope: &StackScope, fingerprint: &str, now_ms: i64) -> Result<OpPreview, Vec<StackBlock>> {
        let Some(intent) = self.intents.get_mut(&scope.key()) else {
            return Err(vec![StackBlock::FingerprintMismatch]);
        };
        if intent.locked() {
            return Err(vec![locked_block(intent)]);
        }
        if intent.stage != OpStage::Previewed || intent.preview.fingerprint != fingerprint || !intent.preview.intact() {
            return Err(vec![StackBlock::FingerprintMismatch]);
        }
        if intent.preview.scope != *scope {
            return Err(vec![StackBlock::Scope(tr("The account or profile changed", "Le compte ou le profil a changé").into())]);
        }
        if !intent.preview.blocks.is_empty() {
            return Err(intent.preview.blocks.clone());
        }
        intent.stage = OpStage::Sending;
        intent.sent += 1;
        intent.updated_at_ms = now_ms;
        Ok(intent.preview.clone())
    }

    /// Range l'issue de `preview` ; ignorée si l'opération a été remplacée entre-temps.
    pub fn settle(&mut self, preview: &OpPreview, result: OpResult, now_ms: i64) {
        let Some(intent) = self.intents.get_mut(&preview.scope.key()) else { return };
        if intent.preview.fingerprint != preview.fingerprint {
            return;
        }
        if let OpResult::Done(receipt) = &result
            && !self.receipts.iter().any(|r| r.fingerprint == receipt.fingerprint && r.layer.same(&receipt.layer))
        {
            self.receipts.push(receipt.clone());
            if self.receipts.len() > MAX_RECEIPTS {
                self.receipts.remove(0);
            }
        }
        intent.stage = OpStage::Settled(result);
        intent.updated_at_ms = now_ms;
    }

    /// L'aperçu dont l'issue doit être relue.
    pub fn pending(&self, scope: &StackScope) -> Option<&OpPreview> {
        self.intents.get(&scope.key()).filter(|i| matches!(&i.stage, OpStage::Settled(r) if r.unsettled())).map(|i| &i.preview)
    }

    /// Après une relance : un envoi interrompu a une issue inconnue.
    pub fn reopen(&mut self, now_ms: i64) {
        for intent in self.intents.values_mut() {
            if intent.stage == OpStage::Sending {
                intent.stage = OpStage::Settled(OpResult::ToVerify {
                    reason: tr(
                        "Inser closed while the stack operation was being sent. Read the stack again.",
                        "Inser s’est fermé pendant l’envoi de l’opération de pile. Relis la pile.",
                    )
                    .into(),
                });
                intent.updated_at_ms = now_ms;
            }
        }
    }

    /// Retire un aperçu ou une issue réglée ; jamais une issue à relire.
    pub fn dismiss(&mut self, scope: &StackScope) -> bool {
        if self.intents.get(&scope.key()).is_some_and(|i| !i.locked()) {
            self.intents.remove(&scope.key());
            return true;
        }
        false
    }
}

/// Le pupitre d'un profil, partagé entre fenêtres et tâches.
#[derive(Clone, Debug, Default)]
pub struct SharedDesk(pub Arc<Mutex<StackDesk>>);

impl SharedDesk {
    pub fn new(desk: StackDesk) -> Self {
        Self(Arc::new(Mutex::new(desk)))
    }

    pub fn mutex(&self) -> &Mutex<StackDesk> {
        &self.0
    }

    pub fn read<T>(&self, f: impl FnOnce(&StackDesk) -> T) -> T {
        f(&self.0.lock())
    }

    pub fn update<T>(&self, f: impl FnOnce(&mut StackDesk) -> T) -> T {
        f(&mut self.0.lock())
    }
}

/// L'étape proposée maintenant, la seule actionnable.
pub fn next_step(projection: &StackProjection) -> Option<&Step> {
    projection.steps.first()
}

/// Lit la pile puis l'observe (chaîne recalculée, aperçu contredit retiré).
pub async fn read(desk: &Mutex<StackDesk>, forge: &dyn StackForge, scope: &StackScope, now_ms: i64) -> Result<Observed, Vec<StackBlock>> {
    let reading = protocol::read_checked(forge, scope, now_ms).await?;
    Ok(desk.lock().observe(scope, &reading))
}

/// Verrou aval à appeler dans la fusion réelle (US17), juste avant l'envoi : relit la pile de
/// la PR de `scope` et refuse toute fusion d'une couche dépendante, incertaine ou à revalider,
/// ou pendant une opération de pile en attente. Lecture seule.
pub async fn squash_gate_fresh(desk: &Mutex<StackDesk>, forge: &dyn StackForge, scope: &StackScope, now_ms: i64) -> Result<(), Vec<StackBlock>> {
    let observed = read(desk, forge, scope, now_ms).await?;
    desk.lock().squash_gate(scope, &observed.projection, &scope.pr)
}

/// Prépare l'aperçu de `step` (lectures seulement) et le garde comme opération montrée. Le
/// verrou n'est jamais tenu pendant les lectures.
pub async fn prepare(desk: &Mutex<StackDesk>, forge: &dyn StackForge, scope: &StackScope, step: &Step, now_ms: i64) -> Result<OpPreview, Vec<StackBlock>> {
    let inputs = {
        let desk = desk.lock();
        if let Some(intent) = desk.intent(scope).filter(|i| i.locked()) {
            return Err(vec![locked_block(intent)]);
        }
        desk.inputs(scope)
    };
    let preview = protocol::prepare(forge, scope, step, inputs.get(), now_ms).await?;
    desk.lock().store_preview(scope, preview.clone(), now_ms)?;
    Ok(preview)
}

/// Confirme l'aperçu d'empreinte `fingerprint` : un seul envoi, relu par `inser-core` avant et
/// après l'effet. Une divergence l'interrompt et rien d'autre n'est tenté.
pub async fn confirm(desk: &Mutex<StackDesk>, forge: &dyn StackForge, scope: &StackScope, fingerprint: &str, now_ms: i64) -> OpResult {
    run_confirmation(desk, forge, scope, fingerprint, now_ms, None).await
}

/// La fiche fournit son journal. L’intention doit être durable avant l’appel à la forge.
/// Au retour, le propriétaire du journal enregistre ensemble l’issue et les reçus.
pub async fn confirm_recorded(
    desk: &Mutex<StackDesk>,
    forge: &dyn StackForge,
    scope: &StackScope,
    fingerprint: &str,
    now_ms: i64,
    journal: &StackJournal,
) -> OpResult {
    run_confirmation(desk, forge, scope, fingerprint, now_ms, Some(journal)).await
}

async fn run_confirmation(
    desk: &Mutex<StackDesk>,
    forge: &dyn StackForge,
    scope: &StackScope,
    fingerprint: &str,
    now_ms: i64,
    journal: Option<&StackJournal>,
) -> OpResult {
    let (preview, inputs) = {
        let mut desk = desk.lock();
        match desk.begin(scope, fingerprint, now_ms) {
            Ok(preview) => {
                if let Some(journal) = journal
                    && let Err(reason) = journal.save(&desk)
                {
                    let refused = OpResult::Refused(vec![StackBlock::Scope(reason)]);
                    desk.settle(&preview, refused.clone(), now_ms);
                    return refused;
                }
                let inputs = desk.inputs(scope);
                (preview, inputs)
            }
            Err(blocks) => return OpResult::Refused(blocks),
        }
    };
    let result = protocol::execute(forge, scope, &preview, inputs.get(), now_ms).await;
    desk.lock().settle(&preview, result.clone(), now_ms);
    result
}

/// Relit l'issue en attente (lecture seule) ; `None` : rien à relire.
pub async fn reconcile(desk: &Mutex<StackDesk>, forge: &dyn StackForge, scope: &StackScope, now_ms: i64) -> Option<OpResult> {
    let preview = desk.lock().pending(scope)?.clone();
    let result = protocol::reconcile(forge, scope, &preview, now_ms).await;
    desk.lock().settle(&preview, result.clone(), now_ms);
    Some(result)
}

// ---------- journal ----------

/// Le pupitre gardé dans le profil : les reçus et les issues à relire survivent aux relances.
#[derive(Clone, Debug)]
pub struct StackJournal {
    store: Storage,
    key: String,
    /// Empreinte de la dernière lecture valide ou de notre dernière écriture, partagée entre fenêtres.
    known: Arc<Mutex<Option<String>>>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u8,
    desk: StackDesk,
}

impl StackJournal {
    pub fn new(store: Storage, profile: &str) -> Self {
        let key = format!("inser.pr_stack.{}", crate::compose::excerpts::digest(profile));
        Self { store, key, known: Arc::default() }
    }

    /// Le pupitre gardé ; un envoi interrompu devient « à vérifier ». Illisible : un pupitre
    /// vide et le motif. Une copie illisible ou changée ne peut pas être écrasée.
    pub fn load(&self, now_ms: i64) -> (StackDesk, Option<String>) {
        let mut known = self.known.lock();
        let text = match self.store.try_get(&self.key) {
            Ok(Some(text)) => text,
            Ok(None) => {
                *known = None;
                return (StackDesk::default(), None);
            }
            Err(_) => return (StackDesk::default(), Some(stack_storage_error())),
        };
        match serde_json::from_str::<Record>(&text) {
            Ok(record) if record.version == JOURNAL_VERSION => {
                *known = Some(crate::compose::excerpts::digest(&text));
                let mut desk = record.desk;
                desk.reopen(now_ms);
                (desk, None)
            }
            _ => (
                StackDesk::default(),
                Some(
                    tr(
                        "Stack record unreadable. Check the pull requests on GitHub before proceeding.",
                        "Reçu de pile illisible. Vérifie les pull requests sur GitHub avant de continuer.",
                    )
                    .into(),
                ),
            ),
        }
    }

    pub fn save(&self, desk: &StackDesk) -> Result<(), String> {
        let mut known = self.known.lock();
        let _guard = self.store.guard(&self.key).map_err(|_| stack_storage_error())?;
        let current = self.store.try_get(&self.key).map_err(|_| stack_storage_error())?;
        if current.as_deref().map(crate::compose::excerpts::digest) != *known {
            return Err(tr(
                "The stack record changed or is unreadable. Reopen Inser and check the pull requests before continuing.",
                "Le journal des piles a changé ou est illisible. Rouvre Inser et vérifie les pull requests avant de continuer.",
            ).into());
        }
        let record = Record { version: JOURNAL_VERSION, desk: desk.clone() };
        let text = serde_json::to_string(&record).map_err(|_| stack_storage_error())?;
        self.store.set_durable(&self.key, &record).map_err(|_| stack_storage_error())?;
        *known = Some(crate::compose::excerpts::digest(&text));
        Ok(())
    }
}

fn stack_storage_error() -> String {
    tr(
        "Cannot access the stack record. Check the profile and free space, then reopen Inser.",
        "Journal des piles indisponible. Vérifie le profil et l’espace libre puis rouvre Inser.",
    ).into()
}

#[cfg(test)]
mod tests;
