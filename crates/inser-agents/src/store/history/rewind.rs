//! Revenir à un message (DEV-INS-94, DEV-INS-109), quand le harness annonce
//! `turnHistoryProtocol: 1` ou, pour une session Bash éligible, `conversationHistoryProtocol: 1`.
//! Annuler un tour nommé en disant ce que deviennent les fichiers, le
//! rétablir, ou repartir de ce message dans une nouvelle session (`variantForkProtocol: 1`). Sans
//! ces annonces, [`super`] garde l'interface précédente. Sous Bash, les fichiers restent en place.
//!
//! - **Rien n'est réécrit sans choix.** Le panneau lit d'abord l'état du fil et ce que chaque
//!   fichier deviendrait (`harness_turn_history`). `files` part toujours, « garder » au départ.
//! - **Un tour à la fois.** Revenir plus loin que le dernier message annule les tours un par un, du
//!   dernier vers le message choisi, et s'arrête au premier refus : ce qui est annulé le reste, et
//!   se rétablit.
//! - **Une seule fois.** Chaque appel porte une clé, écrite avant l'envoi. Réponse perdue, lien
//!   coupé ou fenêtre fermée : le reçu se relit sous cette clé. Seul un effet resté inachevé dans
//!   l'hôte fait repartir le même appel, avec la même clé, que l'hôte n'applique qu'une fois.
//! - **Les consignes données pendant un tour** n'en ouvrent pas : elles partent avec lui. Leur texte
//!   n'est pas perdu : le résultat les montre, et les ajoute au champ de saisie sur demande.
//! - La file de la session attend tant que l'effet n'est pas connu ([`AgentsStore::turn_edit_busy`]).

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use gpui_kit::{App, AsyncApp, Context, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Les phrases du panneau et des refus.
pub mod words;
mod attachments;
mod bash;
#[cfg(test)]
mod tests;
use attachments::Attachments;

use super::super::{AgentsStore, HarnessLink};
use crate::compose::attachments::split_attachments;
use crate::compose::drafts::{Draft, DraftsStore, ReturnedMessage};
use crate::compose::references::sent::Restored;
use crate::harness::*;
use crate::persist::storage;
use crate::thread::rows::AssistantRow;

/// Où continuer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    /// Dans cette session : les tours suivants sont annulés un par un.
    Here,
    /// Dans une nouvelle session, celle-ci intacte.
    Apart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindPhase {
    /// Lecture du fil et des fichiers.
    Reading,
    /// Le choix de l'utilisateur est attendu.
    Choosing,
    /// `done` tours annulés sur `total`.
    Running { action: RewindAction, done: usize, total: usize },
    /// Un effet dont la réponse s'est perdue : rien d'autre avant de savoir.
    Unconfirmed { reason: String },
    /// Terminé, refusé, ou seulement un rétablissement à proposer.
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RewindAction {
    Undo,
    Redo,
    Branch,
}

/// Ce qui a arrêté un retour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Refused(TurnHistoryRefused),
    NoVariant(VariantRefused),
    /// Rien n'a été fait, avec le motif.
    Failed(String),
    /// Le lien ou la fenêtre s'est coupé : la suite n'est pas reprise seule.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Les tours annulés, le dernier d'abord ; `stop` : ce qui a empêché d'aller plus loin.
    /// `guides` : les consignes données pendant le tour dont le texte est revenu.
    Undone { receipts: Vec<TurnHistoryReceipt>, stop: Option<Stop>, guides: Vec<String> },
    /// Après relance, l'hôte confirme le message du brouillon, sans les reçus précédents.
    Recovered { turn: i64, guides: Vec<String> },
    /// La variante est relue avant l’envoi de son premier message.
    BranchGuides { turn: i64, guides: Vec<String> },
    Redone(TurnHistoryReceipt),
    /// La nouvelle session, et les fichiers non suivis restés dans la première.
    /// `target` : le message à modifier ou la réponse conservée.
    Branched { source: String, task_id: String, target: i64, after_response: bool, left_out: Vec<String>, guides: Vec<String> },
    Nothing(Stop),
}

/// Le tour à modifier ou la réponse à conserver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub turn: i64,
    /// Le message qui a ouvert ce tour ou, pour une réponse, sa citation à l'écran.
    pub text: String,
    /// Les consignes données pendant ce tour.
    pub guides: Vec<String>,
    /// Celles des tours suivants, qui partiraient aussi.
    pub later_guides: usize,
}

/// Identité dans le transcript local, jamais envoyée à l’hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Response {
    id: String,
    ts: i64,
    epoch: u64,
    revision: i64,
    entries: usize,
    bash: Option<bash::Scope>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindState {
    pub phase: RewindPhase,
    pub target: Option<Target>,
    pub route: Route,
    pub files: TurnFiles,
    /// Les fichiers non suivis à emporter dans la nouvelle session.
    pub untracked: BTreeSet<String>,
    pub view: Option<TurnHistoryView>,
    pub outcome: Option<Outcome>,
    response: Option<Response>,
    /// La preuve d’une réponse précédant un message choisi. La conserver
    /// séparément : le choix « ici » reste une annulation de ce message.
    shared_edit: Option<bash::Offer>,
    draft_skipped: bool,
    /// La vérification se fait avant le choix. Les octets ne vivent que jusqu’au reçu.
    attachments: Attachments,
    /// Une annulation multiple peut s’arrêter avant le tour dont les pièces ont été vérifiées.
    previous_with_files: bool,
    /// Cet état est celui de la nouvelle session, ouverte.
    opened: bool,
    /// Le texte versé au brouillon par la dernière annulation : une annulation plus ancienne le
    /// remplace.
    inserted: Option<String>,
    /// Résumé d’affichage seulement. La demande et les reçus conservent le texte exact.
    card_preview: Option<String>,
    review_text: bool,
    ticket: u64,
}

impl Default for RewindState {
    fn default() -> Self {
        Self {
            phase: RewindPhase::Settled,
            target: None,
            route: Route::Here,
            files: TurnFiles::Keep,
            untracked: BTreeSet::new(),
            view: None,
            outcome: None,
            response: None,
            shared_edit: None,
            draft_skipped: false,
            attachments: Attachments::None,
            previous_with_files: false,
            opened: false,
            inserted: None,
            card_preview: None,
            review_text: false,
            ticket: 0,
        }
    }
}

impl RewindState {
    pub fn message_preview(&self) -> Option<&str> {
        self.card_preview.as_deref().or_else(|| self.target.as_ref().map(|t| t.text.as_str()))
    }

    pub fn review_text(&self) -> bool {
        self.review_text
    }

    pub fn draft_skipped(&self) -> bool {
        self.draft_skipped
    }

    pub fn shared_text_needs_review(&self) -> bool {
        self.target.as_ref().is_some_and(|target| AgentsStore::review_blocks(&target.text))
    }

    /// Une réponse se garde dans une nouvelle session. Ce geste ne permet pas d’annuler.
    pub fn after_response(&self) -> bool {
        self.response.is_some()
    }

    /// État des pièces du message, distinct des changements dans le dossier du projet.
    pub fn attachment_notice(&self) -> Option<&'static str> {
        self.attachments.notice()
    }

    pub fn attachments_missing(&self) -> bool {
        matches!(self.attachments, Attachments::Missing | Attachments::ServiceLimit | Attachments::Full)
    }

    fn acting(&self) -> bool {
        matches!(self.phase, RewindPhase::Running { .. } | RewindPhase::Unconfirmed { .. })
    }

    /// Les tours à annuler dans cette session, le dernier d'abord.
    pub fn turns_to_undo(&self) -> Vec<i64> {
        if self.after_response() {
            return Vec::new();
        }
        let (Some(target), Some(view)) = (&self.target, &self.view) else { return Vec::new() };
        view.turns.iter().rev().copied().filter(|turn| *turn >= target.turn).collect()
    }

    /// Le dernier tour gardé par une nouvelle session ; 0 avant le premier message.
    pub fn anchor(&self) -> Option<i64> {
        let target = self.target.as_ref()?;
        let turns = &self.view.as_ref()?.turns;
        turns.contains(&target.turn).then(|| if self.after_response() {
            target.turn
        } else {
            turns.iter().copied().filter(|turn| *turn < target.turn).max().unwrap_or(0)
        })
    }

    pub fn preview(&self) -> Option<&TurnHistoryPreview> {
        self.view.as_ref()?.preview.as_ref()
    }

    /// Ce que ramener les fichiers à l’état d’avant ferait pour le premier tour annulé.
    pub fn undo_preview(&self) -> Option<&RestorePreview> {
        self.preview()?.undo.as_ref()
    }

    pub fn redo_preview(&self) -> Option<&RestorePreview> {
        self.preview()?.redo.as_ref()
    }

    /// Cet état est celui de la nouvelle session, déjà ouverte.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// Le tour à rétablir, tant que l'hôte le garde.
    pub fn redo(&self) -> Option<&TurnRef> {
        (self.phase == RewindPhase::Settled).then_some(())?;
        self.view.as_ref()?.redo.as_ref()
    }

    /// Pourquoi aucune nouvelle session ne peut partir d'ici. Le dossier disparu laisse encore les
    /// fichiers d'un point de la conversation.
    pub fn apart_blocked(&self) -> Option<&VariantRefused> {
        self.preview()?.no_variant.as_ref().filter(|refused| refused.code != VariantRefusal::SourceMissing)
    }

    fn source_missing(&self) -> bool {
        self.preview().and_then(|p| p.no_variant.as_ref()).is_some_and(|refused| refused.code == VariantRefusal::SourceMissing)
    }

    /// Garder les fichiers actuels est possible : ils sont encore là.
    pub fn can_keep(&self) -> bool {
        self.route == Route::Here || !self.source_missing()
    }

    /// Rétablir avec les fichiers est possible, et change quelque chose.
    pub fn can_redo_files(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.files.contains(&TurnFiles::Restore))
            && self.redo_preview().is_some_and(|p| p.refused.is_none() && !p.files.is_empty())
    }

    /// Remettre les fichiers est possible, d'après la lecture.
    pub fn can_restore(&self) -> bool {
        let offered = self.view.as_ref().is_some_and(|view| view.files.contains(&TurnFiles::Restore));
        match self.route {
            // Une nouvelle session reçoit des fichiers à elle : rien n'est réécrit ici.
            Route::Apart => self.view.as_ref().is_none_or(|view| view.revision.is_none()),
            Route::Here => offered && self.undo_preview().is_none_or(|p| p.refused.is_none()),
        }
    }
}

/// Un appel parti ou sur le point de l'être, écrit avant l'envoi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    v: u32,
    task_id: String,
    key: String,
    /// Une révision n’est demandée que pour le protocole de conversation de Bash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    call: StepCall,
    /// Pour relire les pièces de ce seul tour si la fenêtre ferme avant le reçu.
    #[serde(default, skip_serializing_if = "is_zero")]
    attachment_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    piece_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<Box<Step>>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
enum StepCall {
    Undo { turn: i64, files: TurnFiles, target: i64, #[serde(default)] guides: Vec<String> },
    Redo { turn: i64, files: TurnFiles },
    Branch { fork_id: String, target: i64, anchor: i64, files: VariantFiles, untracked: Vec<String>, text: String, #[serde(default)] guides: Vec<String> },
    Shared(bash::Shared),
}

impl Step {
    fn new(task_id: &str, call: StepCall, revision: Option<u64>) -> Self {
        let kind = match call {
            StepCall::Undo { .. } => "undo",
            StepCall::Redo { .. } => "redo",
            StepCall::Branch { .. } => "variant",
            StepCall::Shared(_) => "conversation-variant",
        };
        Self { v: 1, task_id: task_id.into(), key: fresh_key(kind), revision, call, attachment_count: 0, piece_token: None, previous: None }
    }

    /// La série se poursuit seulement du sommet connu vers la même cible.
    /// On garde la dernière clé acquise pendant qu'on note la suivante, sans
    /// accumuler les messages ni dupliquer les pièces.
    fn after(mut self, mut previous: Step) -> Self {
        previous.previous = None;
        self.previous = Some(Box::new(previous));
        self
    }

    fn previous_undo(&self) -> Option<&Step> {
        let earlier = self.previous.as_deref()?;
        let (StepCall::Undo { turn, target, files, .. }, StepCall::Undo { turn: from, target: to, files: choice, .. })
            = (&self.call, &earlier.call) else { return None };
        let same_revision = match (self.revision, earlier.revision) {
            (Some(now), Some(before)) => before.checked_add(1) == Some(now),
            (None, None) => true,
            _ => false,
        };
        (earlier.v == self.v && earlier.task_id == self.task_id && !earlier.key.is_empty() && earlier.key != self.key
            && earlier.previous.is_none() && from > turn && turn >= target && *target > 0
            && to == target && choice == files && same_revision).then_some(earlier)
    }

    /// Coupure après l'écriture de la clé suivante, avant son admission.
    /// La clé d'un tour déjà annulé ne sert qu'à le relire, jamais à le relancer.
    async fn recover(mut self, client: &HarnessClient, cx: &mut AsyncApp) -> (Self, Known) {
        let known = self.confirm(client, tr("the answer was lost", "la réponse s’est perdue").into(), cx).await;
        if matches!(known, Known::Answer(Answer::Nothing(_))) && self.previous_undo().is_some()
            && let Some(previous) = self.previous.take()
        {
            let previous = *previous;
            let known = match previous.read(client).await {
                Ok(Kept::Known(answer)) => Known::Answer(answer),
                Err(reason) => Known::Unknown(reason),
                Ok(_) => Known::Unknown(tr(
                    "The last undo couldn’t be verified. Check again before continuing.",
                    "Impossible de vérifier la dernière annulation. Vérifie à nouveau avant de continuer.",
                ).into()),
            };
            return (previous, known);
        }
        (self, known)
    }

    fn original_turn(&self) -> Option<i64> {
        match self.call {
            StepCall::Undo { turn, .. } => Some(turn),
            // Une ancre égale à la cible la conserve. Aucun message à rendre au brouillon.
            StepCall::Branch { target, anchor, .. } => (anchor < target).then_some(target),
            StepCall::Shared(ref shared) => shared.message_turn(),
            StepCall::Redo { .. } => None,
        }
    }

    fn action(&self) -> RewindAction {
        match self.call {
            StepCall::Undo { .. } => RewindAction::Undo,
            StepCall::Redo { .. } => RewindAction::Redo,
            StepCall::Branch { .. } | StepCall::Shared(_) => RewindAction::Branch,
        }
    }

    /// Un reçu relu après coup doit répondre au même message et au même choix.
    /// En particulier, aucun brouillon ne rejoint une autre session sur un reçu périmé.
    fn accepts(&self, answer: &Answer) -> bool {
        match (&self.call, answer) {
            (StepCall::Shared(shared), Answer::Shared(receipt)) => shared.accepts(self, receipt),
            (StepCall::Branch { fork_id, anchor, .. }, Answer::Branched(receipt)) => {
                !fork_id.is_empty() && *fork_id != self.task_id && *fork_id == receipt.task_id
                    && self.task_id == receipt.source && *anchor == receipt.anchor_turn
            }
            (StepCall::Undo { turn, files, .. } | StepCall::Redo { turn, files }, Answer::Edited(receipt)) => {
                let action_matches = match self.call {
                    StepCall::Undo { .. } => receipt.action == TurnHistoryAction::Undo
                        && receipt.turns.last().is_none_or(|t| t < turn),
                    _ => receipt.action == TurnHistoryAction::Redo && receipt.turns.last() == Some(turn),
                };
                action_matches && *turn > 0 && *turn == receipt.turn
                    && self.revision.is_none_or(|revision| revision.checked_add(1).is_some_and(|r| receipt.revision == Some(r)))
                    && receipt.turns.first().is_none_or(|t| *t > 0)
                    && receipt.turns.windows(2).all(|pair| pair[0] < pair[1])
                    && matches!((files, receipt.files),
                        (TurnFiles::Keep, TurnFilesEffect::Kept) | (TurnFiles::Restore, TurnFilesEffect::Restored))
            }
            (_, Answer::Edited(_) | Answer::Branched(_) | Answer::Shared(_)) => false,
            _ => true,
        }
    }

    async fn send(&self, client: &HarnessClient, return_attachments: bool) -> HarnessResult<Answer> {
        let edit = |action, turn, files| {
            let call = NamedTurnEdit {
                task_id: self.task_id.clone(),
                expected_turn: turn,
                files,
                idempotency_key: self.key.clone(),
            };
            match self.revision {
                Some(revision) => client.edit_conversation_turn(action, call, revision, return_attachments),
                None => client.edit_named_turn(action, call),
            }
        };
        let edited = |result| match result {
            TurnHistoryResult::Done(receipt) => Answer::Edited(receipt),
            TurnHistoryResult::Refused(refused) => Answer::Refused(refused),
        };
        match &self.call {
            StepCall::Shared(shared) => shared.send(self, client).await,
            StepCall::Undo { turn, files, .. } => edit(TurnHistoryAction::Undo, *turn, *files).await.map(edited),
            StepCall::Redo { turn, files } => edit(TurnHistoryAction::Redo, *turn, *files).await.map(edited),
            StepCall::Branch { fork_id, anchor, files, untracked, .. } => client
                .fork_variant(NamedFork {
                    task_id: self.task_id.clone(),
                    fork_id: fork_id.clone(),
                    variant_id: self.key.clone(),
                    anchor_turn: *anchor,
                    files: *files,
                    untracked: (*files == VariantFiles::Keep).then(|| untracked.clone()),
                })
                .await
                .map(|result| match result {
                    VariantForkResult::Done(receipt) => Answer::Branched(receipt),
                    VariantForkResult::Refused(refused) => Answer::NoVariant(refused),
                }),
        }
    }

    /// Ce que l'hôte a gardé sous cette clé. Une lecture.
    async fn read(&self, client: &HarnessClient) -> HarnessResult<Kept> {
        if let StepCall::Shared(shared) = &self.call {
            return shared.read(self, client).await;
        }
        if let StepCall::Branch { .. } = self.call {
            let call = VariantReceiptCall { task_id: self.task_id.clone(), variant_id: self.key.clone() };
            return client.fork_receipt(call).await.map(|found| match found {
                VariantLookup::Done(receipt) => Kept::Known(Answer::Branched(receipt)),
                VariantLookup::Pending => Kept::Pending,
                VariantLookup::Deleted | VariantLookup::None => Kept::Nothing,
            });
        }
        let call = TurnHistoryRead { task_id: self.task_id.clone(), idempotency_key: Some(self.key.clone()), preview: false };
        let read = if self.revision.is_some() { client.conversation_history(call) } else { client.turn_history(call) };
        read.await.and_then(|view| self.lookup(view))
    }

    fn lookup(&self, view: TurnHistoryView) -> HarnessResult<Kept> {
        match view.receipt {
            Some(TurnHistoryLookup::Done(receipt)) => {
                let top = match receipt.action {
                    TurnHistoryAction::Undo => view.redo,
                    TurnHistoryAction::Redo => view.undo,
                };
                // Les hôtes rendent le reçu d'origine même si quelqu'un a déjà
                // rétabli le tour ou continué le fil dans une autre fenêtre.
                let current = view.turns == receipt.turns && top.is_some_and(|t| t.turn == receipt.turn)
                    && (self.revision.is_none() || view.revision == receipt.revision && !view.files.is_empty());
                let answer = Answer::Edited(receipt);
                if !self.accepts(&answer) {
                    return Err(mismatched_receipt());
                }
                Ok(if !current {
                    Kept::Known(Answer::Overtaken)
                } else if view.busy {
                    Kept::Working
                } else {
                    Kept::Known(answer)
                })
            }
            Some(TurnHistoryLookup::Pending) => Ok(Kept::Pending),
            Some(TurnHistoryLookup::None) => Ok(Kept::Nothing),
            // Un hôte qui ne rend pas le reçu demandé n'a rien prouvé.
            None => Err(tr("no receipt in the answer", "aucun reçu dans la réponse").into()),
        }
    }

    /// Relit le reçu jusqu'à savoir. `error` : pourquoi la réponse manque.
    async fn confirm(&self, client: &HarnessClient, error: String, cx: &mut AsyncApp) -> Known {
        for wait in WAITS_MS {
            match self.read(client).await {
                Ok(Kept::Known(answer)) => return Known::Answer(answer),
                Ok(Kept::Nothing) => return Known::Answer(Answer::Nothing(error)),
                Err(e) => return Known::Unknown(e),
                Ok(Kept::Working) => {
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                    continue;
                }
                // Bash renvoie un résultat atomique. Seul Kernel sait
                // terminer une édition commencée sous la même clé.
                Ok(Kept::Pending) if self.revision.is_some() => return Known::Unknown(mismatched_receipt()),
                Ok(Kept::Pending) => {}
            }
            // Commencée, jamais finie : le même appel, sous la même clé, la termine. Encore en
            // cours, il répond `busy` et n'a rien fait.
            match self.send(client, false).await {
                Ok(Answer::Refused(refused)) if refused.code == TurnHistoryRefusal::Busy => {}
                Ok(Answer::NoVariant(refused)) if refused.code == VariantRefusal::Busy => {}
                Ok(answer) => return Known::Answer(answer),
                Err(_) => {}
            }
            cx.background_executor().timer(Duration::from_millis(wait)).await;
        }
        Known::Unknown(tr("the harness is still working on it", "le harness y travaille encore").into())
    }
}

/// Attentes entre deux relectures d'un effet en cours dans l'hôte.
const WAITS_MS: [u64; 5] = [250, 500, 1000, 2000, 4000];

enum Answer {
    Edited(TurnHistoryReceipt),
    Refused(TurnHistoryRefused),
    Branched(VariantReceipt),
    Shared(Box<ConversationForkReceipt>),
    NoVariant(VariantRefused),
    /// Une autre édition a déjà remplacé ce résultat.
    Overtaken,
    /// Aucun effet, avec l'erreur reçue.
    Nothing(String),
}

enum Kept {
    Known(Answer),
    Working,
    Pending,
    Nothing,
}

enum Known {
    Answer(Answer),
    /// Ni réponse ni reçu lisible.
    Unknown(String),
}

fn mismatched_receipt() -> String {
    tr(
        "The receipt doesn’t match this request. Check again before continuing.",
        "Ce reçu ne correspond pas à la demande. Vérifie à nouveau avant de continuer.",
    ).into()
}

fn conversation_changed() -> String {
    tr(
        "The conversation has changed. Open the message again before continuing.",
        "La conversation a changé. Rouvre le message avant de continuer.",
    ).into()
}

fn steps_key(profile: &str) -> String {
    format!("inser.agents.rewind.{profile}")
}

fn read_steps(value: &Value) -> Vec<Step> {
    let steps = value.as_array().into_iter().flatten();
    steps.filter_map(|step| serde_json::from_value::<Step>(step.clone()).ok()).filter(|step| step.v == 1).collect()
}

/// L'état de toutes les sessions (champ de [`super::HistoryRuntime`]).
pub(super) type Rewinds = HashMap<String, RewindState>;

/// Les textes de l'utilisateur dans le tour `turn` : le message qui l'a ouvert, puis les consignes
/// données pendant la réponse.
fn said_in(entries: &[Entry], turn: i64) -> Vec<String> {
    super::message_order(entries).into_iter().filter(|(t, _)| *t == turn).map(|(_, text)| split_attachments(&text).0).collect()
}

impl AgentsStore {
    // ---------- lecture ----------

    /// Le harness annule et rétablit un tour nommé, et relit ses reçus.
    pub fn rewind_offered(&self) -> bool {
        let protocol = self.session_protocols.turn_history_protocol;
        !self.is_bash() && [UNDO_METHOD, REDO_METHOD, HISTORY_METHOD].iter().all(|method| self.session_method(method, protocol))
    }

    /// Une annonce globale ne suffit pas pour les sessions Bash créées avant ce protocole.
    pub fn rewind_offered_for(&self, task_id: &str) -> bool {
        self.rewind_offered() || self.conversation_revision(task_id).is_some()
    }

    /// Le harness ouvre une nouvelle session depuis un message, et relit ses reçus.
    pub fn branch_offered(&self) -> bool {
        let protocol = self.session_protocols.variant_fork_protocol;
        self.rewind_offered() && [FORK_METHOD, FORK_RECEIPT_METHOD].iter().all(|method| self.session_method(method, protocol))
    }

    pub fn rewind(&self, task_id: &str) -> Option<&RewindState> {
        if !self.rewind_offered_for(task_id) || self.rt.history.profile.as_ref().is_some_and(|p| *p != self.draft_profile()) {
            return None;
        }
        self.rt.history.rewinds.get(task_id)
    }

    /// Un effet en cours ou inconnu : la file et les autres commandes de la session attendent.
    pub(super) fn rewind_busy(&self, task_id: &str) -> bool {
        self.rewind(task_id).is_some_and(RewindState::acting)
    }

    /// Ce qui empêche de revenir à un message maintenant.
    pub fn rewind_blocker(&self, task_id: &str) -> Option<&'static str> {
        let Some(task) = self.tasks.get(task_id) else {
            return Some(tr("Unknown session.", "Session inconnue."));
        };
        if let Some(reason) = self.read_only_service() {
            return Some(reason);
        }
        if self.rewind_busy(task_id) {
            return Some(tr("This session is already going back to a message.", "Cette session revient déjà à un message."));
        }
        let busy = matches!(task.state, TaskState::Starting | TaskState::Running)
            || self.compaction_in_flight(task_id)
            || self.plan(task_id).is_some_and(|p| p.attempt.is_some())
            || self.pending_requests(task_id) > 0
            || self.echoes.contains_key(task_id)
            || self.rt.stop_calls.contains_key(task_id)
            || self.rt.starting.contains(task_id)
            || self.steering.intents.contains_key(task_id);
        if busy {
            return Some(tr(
                "Wait until the agent has finished, or stop it: a message is still in progress.",
                "Attends la fin de l’agent, ou arrête-le : un message est encore en cours.",
            ));
        }
        self.reloading(task_id).then(|| tr(
            "The thread is being read again. Try once it is shown.",
            "Le fil est en cours de relecture. Réessaie une fois affiché.",
        ))
    }

    fn rewind_mut(&mut self, task_id: &str) -> &mut RewindState {
        self.select_history_profile();
        self.rt.history.rewinds.entry(task_id.to_string()).or_default()
    }

    // ---------- choix ----------

    /// La dernière réponse du tour, retrouvée par entrée et bloc dans ce fil même.
    /// Des outils et des notices peuvent encore suivre, mais pas une autre réponse.
    fn response_in<'a>(&'a self, task_id: &str, id: &str, ts: i64, text: &str) -> Option<(i64, &'a str)> {
        if !(self.branch_offered() || self.shared_offered(task_id)) || self.tasks.get(task_id)?.task_id != task_id {
            return None;
        }
        let entries = &self.logs.get(task_id).filter(|log| log.loaded)?.entries;
        let (seq, block) = id.split_once(':')?;
        let seq: i64 = seq.parse().ok()?;
        let block: usize = block.parse().ok()?;
        let mut matches = entries.iter().enumerate().filter(|(_, entry)| {
            entry.seq == seq && entry.role == Role::Assistant
                && entry.content.get(block).and_then(Block::message_text).is_some()
        });
        let (at, entry) = matches.next()?;
        let turn = entry.turn.filter(|turn| *turn > 0)?;
        let reply = entry.content[block].message_text()?;
        let speaks = |block: &Block| block.message_text().is_some_and(|t| !t.trim().is_empty());
        if matches.next().is_some() || entry.ts_ms != ts || reply != text || reply.trim().is_empty()
            || entry.message == Some(MessageKind::Progress)
            || self.is_bash() && (block != 0 || entry.content.len() != 1
                || entries[at + 1..].iter().any(|e| e.turn == Some(turn)))
            || entry.content[block + 1..].iter().any(speaks)
            || !entries[..at].iter().any(|e| e.turn == Some(turn) && e.role == Role::User && e.content.iter().any(speaks))
            || entries[at + 1..].iter().any(|e| e.turn == Some(turn) && (e.is_turn_interruption()
                || matches!(e.role, Role::User | Role::Assistant) && e.content.iter().any(speaks)))
        {
            return None;
        }
        Some((turn, reply))
    }

    pub fn response_turn(&self, task_id: &str, row: &AssistantRow) -> Option<i64> {
        if row.progress {
            return None;
        }
        self.response_in(task_id, &row.id, row.ts, &row.text).map(|(turn, _)| turn)
    }

    /// Garde la réponse comprise, même à la fin de la conversation. Le texte ne sert
    /// qu'à identifier le choix à l'écran. Seul le numéro de tour désigne le point.
    pub fn open_response_fork(&mut self, task_id: &str, row: &AssistantRow, cx: &mut Context<Self>) -> Task<()> {
        if row.progress || !self.response_host(cx) || self.rewind_blocker(task_id).is_some() {
            return Task::ready(());
        }
        let Some((turn, reply)) = self.response_in(task_id, &row.id, row.ts, &row.text) else { return Task::ready(()) };
        let target = Target { turn, text: reply.to_owned(), guides: Vec::new(), later_guides: 0 };
        let response = Response {
            id: row.id.clone(), ts: row.ts, epoch: self.epoch, revision: self.transcript_revision(task_id),
            entries: self.entries_of(task_id).len(), bash: None,
        };
        *self.rewind_mut(task_id) = RewindState {
            target: Some(target), response: Some(response), route: Route::Apart, phase: RewindPhase::Reading,
            ..RewindState::default()
        };
        self.read_history(task_id, cx)
    }

    /// Ouvre le choix pour le message du tour `turn` : lit d'abord le fil et les fichiers. Rien
    /// n'est modifié.
    pub fn open_rewind(&mut self, task_id: &str, turn: i64, cx: &mut Context<Self>) -> Task<()> {
        if !self.rewind_offered_for(task_id) || self.rewind_blocker(task_id).is_some() {
            return Task::ready(());
        }
        let Some(log) = self.logs.get(task_id) else { return Task::ready(()) };
        let messages = super::message_order(&log.entries);
        let mut said = messages.iter().filter(|(t, _)| *t == turn);
        let Some((_, prompt)) = said.next() else { return Task::ready(()) };
        let (text, files) = if self.is_bash() && !self.harness_offers(TURN_ATTACHMENTS_METHOD) {
            (prompt.clone(), vec![])
        } else {
            split_attachments(prompt)
        };
        let later = messages.iter().map(|(t, _)| *t).filter(|t| *t > turn).collect::<Vec<_>>();
        let opened: BTreeSet<i64> = later.iter().copied().collect();
        let guides = said.map(|(_, text)| split_attachments(text).0).collect();
        let target = Target { turn, text, guides, later_guides: later.len() - opened.len() };
        let preview = self.preview_cards(task_id, turn, &target.text).map(|cards| cards.summary(&target.text));
        let state = self.rewind_mut(task_id);
        state.response = None;
        state.shared_edit = None;
        state.draft_skipped = false;
        state.card_preview = preview;
        state.review_text = false;
        state.attachments = if files.is_empty() { Attachments::None } else { Attachments::Expected { turn, count: files.len() } };
        state.target = Some(target);
        state.route = Route::Here;
        state.files = TurnFiles::Keep;
        state.untracked.clear();
        state.outcome = None;
        state.phase = RewindPhase::Reading;
        self.read_history(task_id, cx)
    }

    fn read_attachments(&self, task_id: &str, turn: i64, count: usize, cx: &mut Context<Self>) -> Task<Attachments> {
        let Ok(number) = u32::try_from(turn) else { return Task::ready(Attachments::Missing) };
        if !self.session_method(TURN_ATTACHMENTS_METHOD, self.session_protocols.turn_attachments_protocol) {
            return Task::ready(Attachments::Missing);
        }
        let read = Self::client(cx).turn_attachments(TurnAttachmentsCall { task_id: task_id.into(), turn: number });
        cx.background_executor().spawn(async move {
            match read.await {
                Ok(files) => Attachments::received(turn, count, files),
                Err(e) if turn_attachments_too_large(&e) => Attachments::ServiceLimit,
                Err(_) => Attachments::Missing,
            }
        })
    }

    /// Relit où en est le fil, avec l'aperçu des fichiers.
    pub(in crate::store) fn read_history(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let ticket = self.next_ticket();
        let edit = self.prepare_shared_edit(task_id, cx);
        let shared = self.tasks.get(task_id)
            .filter(|_| self.is_bash() && self.rewind(task_id).is_some_and(RewindState::after_response))
            .cloned();
        let state = self.rewind_mut(task_id);
        state.ticket = ticket;
        state.view = None;
        let files = match state.attachments {
            Attachments::Expected { turn, count } => Some(self.read_attachments(task_id, turn, count, cx)),
            _ => None,
        };
        self.changed(cx);
        let bash = self.is_bash();
        let call = TurnHistoryRead { task_id: task_id.into(), idempotency_key: None, preview: !bash };
        let client = Self::client(cx);
        let read = if bash { client.conversation_history(call) } else { client.turn_history(call) };
        let id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let mut answer = read.await;
            // Une preuve manquante ferme cette seule possibilité. L’annulation
            // dans le fil et ses propres vérifications restent indépendantes.
            let proof = if let (Some(edit), Ok(view)) = (edit, &answer) {
                edit.verify(&client, view).await
            } else { None };
            let scope = if let Some(task) = shared {
                match bash::Scope::read(&client, &task).await {
                    Ok(scope) => Some(scope),
                    Err(error) => { answer = Err(error); None }
                }
            } else { None };
            let verified = if let Some(files) = files { Some(files.await) } else { None };
            let _ = this.update(cx, |s, cx| {
                let offer = proof.filter(|o| o.current(s, &id));
                if let Some(state) = s.rt.history.rewinds.get_mut(&id).filter(|state| state.ticket == ticket) {
                    state.shared_edit = offer;
                    if let Some(files) = verified {
                        state.attachments = files;
                    }
                    if let Some(response) = &mut state.response {
                        response.bash = scope;
                    }
                }
                s.history_read(&id, ticket, answer, cx);
            });
        })
    }

    fn history_read(&mut self, task_id: &str, ticket: u64, answer: HarnessResult<TurnHistoryView>, cx: &mut Context<Self>) {
        let profile = self.draft_profile();
        if self.rt.history.rewinds.get(task_id).is_none_or(|s| s.ticket != ticket) {
            return;
        }
        let answer = match answer {
            Ok(view) if self.is_bash() => {
                match (self.conversation_revision(task_id), view.revision) {
                    (Some(current), Some(read)) if read == current
                        || read > current && !self.rewind(task_id).is_some_and(RewindState::after_response) => {
                        self.accept_conversation_revision(task_id, read, cx);
                        Ok(view)
                    }
                    _ => Err(conversation_changed()),
                }
            }
            result => result,
        };
        let Some(state) = self.rt.history.rewinds.get_mut(task_id) else { return };
        let choosing = state.phase == RewindPhase::Reading;
        match answer {
            Ok(view) => {
                let gone = choosing && state.target.as_ref().is_some_and(|target| !view.turns.contains(&target.turn));
                let busy = view.busy;
                if matches!(state.outcome, None | Some(Outcome::Recovered { .. })) {
                    state.outcome = None;
                    if let Some(redo) = &view.redo
                        && let Some(saved) = DraftsStore::global(cx).read(cx).returned_message(task_id)
                            .filter(|m| m.profile == profile && m.turn == redo.turn)
                    {
                        state.inserted = returned_prefix(saved, &redo.prompt);
                        state.review_text = saved.cards.is_none() && Self::review_blocks(&redo.prompt);
                        if !choosing && !saved.added && !saved.guides.is_empty() {
                            state.outcome = Some(Outcome::Recovered { turn: redo.turn, guides: saved.guides.clone() });
                        }
                    }
                }
                state.view = Some(view);
                if choosing {
                    state.phase = RewindPhase::Choosing;
                    if busy {
                        self.rewind_nothing(task_id, Stop::Failed(tr(
                            "The session is still working. Try again once it has finished.",
                            "La session travaille encore. Réessaie une fois qu’elle a fini.",
                        ).into()));
                    } else if gone {
                        self.rewind_nothing(task_id, Stop::Failed(tr(
                            "This message is no longer in the conversation. The thread was read again.",
                            "Ce message n’est plus dans la conversation. Le fil a été relu.",
                        ).into()));
                        self.load_transcript(task_id, true, cx).detach();
                    } else if state.after_response() {
                        if let Some(refused) = state.apart_blocked().cloned() {
                            self.rewind_nothing(task_id, Stop::NoVariant(refused));
                        } else if !state.can_keep() {
                            state.files = TurnFiles::Restore;
                        }
                    }
                }
            }
            Err(e) if choosing => self.rewind_nothing(task_id, Stop::Failed(tr_format!(
                "The thread couldn’t be read ({e}). Nothing was changed.",
                "Le fil n’a pas pu être lu ({e}). Rien n’a changé.",
            ))),
            // Après une édition : son résultat reste affiché, sans rétablissement à proposer.
            Err(_) => {}
        }
        self.changed(cx);
    }

    fn rewind_nothing(&mut self, task_id: &str, stop: Stop) {
        let state = self.rewind_mut(task_id);
        state.attachments = Attachments::None;
        state.target = None;
        state.response = None;
        state.phase = RewindPhase::Settled;
        state.outcome = Some(Outcome::Nothing(stop));
    }

    fn choosing(&mut self, task_id: &str) -> Option<&mut RewindState> {
        self.rt.history.rewinds.get_mut(task_id).filter(|state| state.phase == RewindPhase::Choosing)
    }

    pub fn choose_rewind_route(&mut self, task_id: &str, route: Route, cx: &mut Context<Self>) {
        let apart = self.branch_offered() || self.shared_edit_offered(task_id, cx);
        if let Some(state) = self.choosing(task_id)
            && !state.after_response()
            && (route == Route::Here || (apart && state.anchor().is_some() && state.apart_blocked().is_none()))
        {
            state.route = route;
            if !state.can_restore() {
                state.files = TurnFiles::Keep;
            } else if !state.can_keep() {
                state.files = TurnFiles::Restore;
            }
            self.changed(cx);
        }
    }

    pub fn choose_rewind_files(&mut self, task_id: &str, files: TurnFiles, cx: &mut Context<Self>) {
        if let Some(state) = self.choosing(task_id)
            && if files == TurnFiles::Keep { state.can_keep() } else { state.can_restore() }
        {
            state.files = files;
            self.changed(cx);
        }
    }

    /// Emporte ou laisse un fichier que Git ne suit pas.
    pub fn toggle_rewind_untracked(&mut self, task_id: &str, path: &str, cx: &mut Context<Self>) {
        if let Some(state) = self.choosing(task_id)
            && state.preview().is_some_and(|p| p.untracked.iter().any(|known| known == path))
        {
            if !state.untracked.remove(path) {
                state.untracked.insert(path.to_string());
            }
            self.changed(cx);
        }
    }

    /// Ferme le panneau. Sans effet tant qu'une réponse est attendue ou perdue.
    pub fn close_rewind(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.rt.history.rewinds.get(task_id).is_none_or(RewindState::acting) {
            return false;
        }
        self.rt.history.rewinds.remove(task_id);
        self.changed(cx);
        true
    }

    // ---------- effets ----------

    /// Fait ce qui est choisi.
    pub fn confirm_rewind(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.rewind_blocker(task_id).is_some() {
            return Task::ready(());
        }
        let Some(state) = self.rewind(task_id).filter(|state| state.phase == RewindPhase::Choosing) else {
            return Task::ready(());
        };
        let Some(target) = state.target.clone() else { return Task::ready(()) };
        if let Some(response) = &state.response
            && (state.route != Route::Apart || !self.response_host(cx) || self.epoch != response.epoch
                || self.transcript_revision(task_id) != response.revision || self.entries_of(task_id).len() != response.entries
                || self.response_in(task_id, &response.id, response.ts, &target.text).map(|(turn, _)| turn) != Some(target.turn))
        {
            self.rewind_nothing(task_id, Stop::Failed(conversation_changed()));
            self.changed(cx);
            return Task::ready(());
        }
        let call = match state.route {
            Route::Here => {
                let Some(&turn) = state.turns_to_undo().first() else { return Task::ready(()) };
                StepCall::Undo { turn, files: state.files, target: target.turn, guides: self.guides_of(task_id, turn) }
            }
            Route::Apart if self.is_bash() => {
                if !state.after_response() && !self.shared_edit_offered(task_id, cx) {
                    self.rewind_nothing(task_id, Stop::Failed(conversation_changed()));
                    self.changed(cx);
                    return Task::ready(());
                }
                let Some(shared) = self.shared_choice(task_id, state, &target) else {
                    self.rewind_nothing(task_id, Stop::Failed(conversation_changed()));
                    self.changed(cx);
                    return Task::ready(());
                };
                StepCall::Shared(shared)
            }
            Route::Apart => {
                let Some(anchor) = state.anchor().filter(|_| self.branch_offered()) else { return Task::ready(()) };
                let keep = state.files == TurnFiles::Keep;
                if state.apart_blocked().is_some() || (keep && !state.can_keep()) {
                    return Task::ready(());
                }
                StepCall::Branch {
                    fork_id: fresh_task_id(),
                    target: target.turn,
                    anchor,
                    files: if keep { VariantFiles::Keep } else { VariantFiles::FromPoint },
                    untracked: if keep { state.untracked.iter().cloned().collect() } else { Vec::new() },
                    text: if state.after_response() { String::new() } else { target.text },
                    guides: target.guides,
                }
            }
        };
        let total = if matches!(call, StepCall::Undo { .. }) { state.turns_to_undo().len() } else { 1 };
        let revision = state.view.as_ref().and_then(|view| view.revision).filter(|_| self.is_bash());
        let step = Step::new(task_id, call, revision);
        self.start_step(step, 0, total, cx)
    }

    /// Les consignes données pendant le tour `turn`, lues avant qu'il ne quitte le fil.
    fn guides_of(&self, task_id: &str, turn: i64) -> Vec<String> {
        self.logs.get(task_id).map(|log| said_in(&log.entries, turn).into_iter().skip(1).collect()).unwrap_or_default()
    }

    /// Ajoute au champ de saisie, à la suite du message rendu, les consignes du tour annulé.
    pub fn add_rewind_guides(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let Some(state) = self.rt.history.rewinds.get_mut(task_id) else { return };
        let Some(Outcome::Undone { guides, .. } | Outcome::Branched { guides, .. }
            | Outcome::Recovered { guides, .. } | Outcome::BranchGuides { guides, .. }) = &mut state.outcome else { return };
        let guides = std::mem::take(guides).join("\n\n");
        if guides.is_empty() {
            return;
        }
        let returned = state.inserted.clone().unwrap_or_default();
        let profile = self.draft_profile();
        let inserted = DraftsStore::global(cx).update(cx, |drafts, cx| {
            let mut draft = drafts.draft(task_id);
            let ours = drafts.returned_message(task_id).is_some_and(|saved| saved.profile == profile && saved.inserted);
            // Une retouche dans le texte rendu reste à sa place, même si elle en prolonge le dernier mot.
            let inserted = if let Some(rest) = draft.text.strip_prefix(&returned)
                .filter(|rest| ours && !returned.is_empty() && (rest.is_empty() || rest.starts_with("\n\n")))
            {
                let whole = format!("{returned}\n\n{guides}");
                draft.text = format!("{whole}{rest}");
                Some(whole)
            } else {
                draft.text = if draft.text.is_empty() { guides } else { format!("{}\n\n{guides}", draft.text) };
                None
            };
            drafts.set_draft(task_id, draft, cx);
            if let Some(mut saved) = drafts.returned_message(task_id).filter(|m| m.profile == profile).cloned() {
                saved.added = true;
                saved.note_prefix(inserted.as_deref());
                drafts.mark_returned(task_id, Some(saved));
            }
            drafts.flush(task_id, cx);
            inserted
        });
        if let Some(state) = self.rt.history.rewinds.get_mut(task_id) {
            state.inserted = inserted;
        }
        self.changed(cx);
    }

    /// Rétablit le dernier tour annulé ; `files` : le choix de l'utilisateur, comme à l'annulation.
    pub fn redo_rewind(&mut self, task_id: &str, files: TurnFiles, cx: &mut Context<Self>) -> Task<()> {
        if self.rewind_blocker(task_id).is_some() {
            return Task::ready(());
        }
        let Some(turn) = self.rewind(task_id).and_then(|state| state.redo()).map(|redo| redo.turn) else {
            return Task::ready(());
        };
        let revision = self.rewind(task_id).and_then(|s| s.view.as_ref()?.revision).filter(|_| self.is_bash());
        self.start_step(Step::new(task_id, StepCall::Redo { turn, files }, revision), 0, 1, cx)
    }

    /// Relit le reçu d'un effet resté sans réponse. Rien n'est demandé une seconde fois.
    pub fn check_rewind(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let unconfirmed = self.rewind(task_id).is_some_and(|state| matches!(state.phase, RewindPhase::Unconfirmed { .. }));
        let step = self.steps(cx).into_iter().find(|step| step.task_id == task_id);
        match step {
            Some(step) if unconfirmed && self.can_check_step(&step, cx) => self.follow_step(step, None, cx),
            _ => Task::ready(()),
        }
    }

    /// Même après la perte du droit d'éditer, Bash peut encore relire le reçu.
    fn can_check_step(&self, step: &Step, cx: &App) -> bool {
        if matches!(step.call, StepCall::Shared(_)) {
            step.revision.is_some() && self.response_host(cx) && self.harness_offers(CONVERSATION_FORK_RECEIPT_METHOD)
                && self.tasks.contains_key(&step.task_id)
        } else if step.revision.is_some() {
            self.conversation_history_offered() && self.tasks.contains_key(&step.task_id)
        } else {
            self.rewind_offered()
        }
    }

    /// Écrit la clé, puis envoie. Sans écriture, rien ne part : la réponse perdue serait sans reçu.
    fn start_step(&mut self, mut step: Step, done: usize, total: usize, cx: &mut Context<Self>) -> Task<()> {
        if self.is_bash() && (step.revision.is_none() || step.revision != self.conversation_revision(&step.task_id)
            || !matches!(step.call, StepCall::Undo { files: TurnFiles::Keep, .. } | StepCall::Redo { files: TurnFiles::Keep, .. } | StepCall::Shared(_)))
        {
            self.rewind_nothing(&step.task_id, Stop::Failed(conversation_changed()));
            self.changed(cx);
            return self.read_history(&step.task_id, cx);
        }
        if (!self.is_bash() || self.harness_offers(TURN_ATTACHMENTS_METHOD))
            && let Some(turn) = step.original_turn()
            && let Some(log) = self.logs.get(&step.task_id)
            && let Some((_, prompt)) = super::message_order(&log.entries).into_iter().find(|(t, _)| *t == turn)
        {
            step.attachment_count = split_attachments(&prompt).1.len();
        }
        if let StepCall::Undo { turn, .. } = step.call {
            step.piece_token = self.rewind_piece_token(&step.task_id, turn, &step.key);
        }
        if let Err(e) = self.keep_step(&step.task_id, Some(&step), cx) {
            let id = step.task_id.clone();
            let stop = Stop::Failed(tr_format!(
                "The next request was not sent: Inser couldn’t note it first ({e}).",
                "La demande suivante n’est pas partie : Inser n’a pas pu la noter d’abord ({e}).",
            ));
            return if self.not_sent(&step, done, stop, cx) { self.read_history(&id, cx) } else { Task::ready(()) };
        }
        let action = step.action();
        let state = self.rewind_mut(&step.task_id);
        if done == 0 {
            state.previous_with_files = false;
            state.outcome = None;
        }
        state.phase = RewindPhase::Running { action, done, total };
        self.follow_step(step, Some((done, total)), cx)
    }

    /// La demande suivante n'a pas été notée. Seule la dernière annulation a pu aboutir.
    fn not_sent(&mut self, step: &Step, done: usize, stop: Stop, cx: &mut Context<Self>) -> bool {
        let id = &step.task_id;
        match self.rewind_mut(id).outcome.take() {
            Some(Outcome::Undone { receipts, guides, .. }) if done > 0 => {
                let saved = self.undone(step, receipts, Some(stop), guides, cx);
                self.finish_step(id, saved, cx)
            }
            _ => {
                self.rewind_nothing(id, stop);
                self.changed(cx);
                false
            }
        }
    }

    /// La file ne repart qu'une fois le brouillon en sécurité. Une panne
    /// de disque peut empêcher aussi bien la prochaine note que cette écriture.
    fn finish_step(&mut self, id: &str, saved_draft: bool, cx: &mut Context<Self>) -> bool {
        if !saved_draft {
            self.rewind_mut(id).phase = RewindPhase::Unconfirmed { reason: tr(
                "The change was confirmed but the draft couldn’t be saved. Check again to retry saving.",
                "La modification est confirmée, mais le brouillon n’a pas pu être enregistré. Vérifie à nouveau pour réessayer.",
            ).into() };
            self.changed(cx);
            return false;
        }
        // Après le texte et l'état : une fermeture ici relit le même reçu, sans second effet.
        let forgotten = self.keep_step(id, None, cx);
        if let Some(state) = self.rt.history.rewinds.get_mut(id) {
            state.phase = RewindPhase::Settled;
            state.target = None;
            state.response = None;
        }
        if let Err(e) = forgotten {
            Self::toast(cx, tr_format!(
                "This request stays noted: it will be checked again at the next start ({e}).",
                "Cette demande reste notée : elle sera revérifiée au prochain lancement ({e}).",
            ), crate::toasts::Tone::Warning);
        }
        self.changed(cx);
        self.release_queue(id, cx);
        true
    }

    /// `sent` : l'appel part maintenant ; sinon seul son reçu est lu.
    fn follow_step(&mut self, step: Step, sent: Option<(usize, usize)>, cx: &mut Context<Self>) -> Task<()> {
        let ticket = self.next_ticket();
        let action = step.action();
        let destination = if let StepCall::Shared(call) = &step.call && call.message_turn().is_some() {
            let drafts = DraftsStore::global(cx);
            Some((drafts.clone(), call.destination().to_owned(), drafts.read(cx).edit_revision(call.destination())))
        } else { None };
        let state = self.rewind_mut(&step.task_id);
        let selected = if sent.is_some() && destination.is_some() { state.target.clone() } else { None };
        state.ticket = ticket;
        let (done, total) = sent.unwrap_or((0, 1));
        state.phase = RewindPhase::Running { action, done, total };
        self.changed(cx);
        let client = Self::client(cx);
        let return_attachments = step.revision.is_some() && self.harness_offers(TURN_ATTACHMENTS_METHOD);
        cx.spawn(async move |this, cx| {
            let (step, mut known) = match sent {
                None => step.recover(&client, cx).await,
                Some(_) => {
                    let known = match step.send(&client, return_attachments).await {
                        Ok(answer) => Known::Answer(answer),
                        Err(e) => step.confirm(&client, e, cx).await,
                    };
                    (step, known)
                }
            };
            let mut message = None;
            if let (StepCall::Shared(shared), Known::Answer(Answer::Shared(_))) = (&step.call, &known)
                && shared.message_turn().is_some()
            {
                match shared.message_after_fork(&step, &client, selected).await {
                    Ok(returned) => message = returned,
                    Err(reason) => known = Known::Unknown(reason),
                }
            }
            let files = if sent.is_none() && step.attachment_count != 0
                && (message.is_some() || matches!(known, Known::Answer(Answer::Edited(_) | Answer::Branched(_))))
            {
                this.update(cx, |s, cx| {
                    s.rt.history.rewinds.get(&step.task_id).filter(|state| state.ticket == ticket)?;
                    step.original_turn().map(|turn| s.read_attachments(&step.task_id, turn, step.attachment_count, cx))
                }).ok().flatten()
            } else {
                None
            };
            let verified = if let Some(files) = files { Some(files.await) } else { None };
            let next = this.update(cx, |s, cx| {
                if let Some(state) = s.rt.history.rewinds.get_mut(&step.task_id).filter(|state| state.ticket == ticket) {
                    if let Some(files) = verified {
                        state.attachments = files;
                    }
                    if let Some((drafts, child, revision)) = destination {
                        state.target = message.filter(|_| drafts.read(cx).edit_revision(&child) == revision);
                    }
                }
                s.step_known(step, ticket, sent, known, cx)
            }).ok().flatten();
            if let Some(next) = next {
                next.await;
            }
        })
    }

    /// `sent` : `None` après une coupure, la suite n'est alors pas reprise seule.
    fn step_known(&mut self, step: Step, ticket: u64, sent: Option<(usize, usize)>, known: Known, cx: &mut Context<Self>) -> Option<Task<()>> {
        let id = step.task_id.clone();
        // Coupure entre-temps : le reçu, écrit, sera relu à la reconnexion.
        self.rt.history.rewinds.get(&id).filter(|state| state.ticket == ticket)?;
        let known = match known {
            Known::Answer(answer) if !step.accepts(&answer) => Known::Unknown(mismatched_receipt()),
            Known::Answer(Answer::Edited(ref receipt)) if step.revision.is_some()
                && self.conversation_revision(&id).is_none_or(|current| Some(current) > receipt.revision)
                => Known::Answer(Answer::Overtaken),
            known => known,
        };
        let answer = match known {
            Known::Unknown(reason) => {
                self.rewind_mut(&id).phase = RewindPhase::Unconfirmed { reason };
                self.changed(cx);
                return None;
            }
            Known::Answer(answer) => answer,
        };
        if step.revision.is_some() && let Answer::Edited(receipt) = &answer && let Some(revision) = receipt.revision {
            self.accept_conversation_revision(&id, revision, cx);
        }
        let receipts = |state: &RewindState| match &state.outcome {
            Some(Outcome::Undone { receipts, .. }) => receipts.clone(),
            _ => Vec::new(),
        };
        let mut next = None;
        let mut saved_draft = true;
        match (&step.call, answer) {
            (_, Answer::Overtaken) => {
                self.rewind_nothing(&id, Stop::Failed(conversation_changed()));
                self.rewind_mut(&id).view = None;
            }
            (StepCall::Undo { target, files, guides, .. }, Answer::Edited(receipt)) => {
                let revision = receipt.revision.filter(|_| step.revision.is_some());
                let last = receipt.turns.last().copied().filter(|turn| turn >= target);
                let mut all = receipts(self.rewind_mut(&id));
                // Relu deux fois, le même reçu ne compte qu'une fois.
                if !all.contains(&receipt) {
                    all.push(receipt);
                }
                if let (Some(turn), Some((done, total))) = (last, sent) {
                    self.rewind_mut(&id).previous_with_files = step.attachment_count > 0;
                    self.rewind_mut(&id).outcome = Some(Outcome::Undone { receipts: all, stop: None, guides: guides.clone() });
                    let guides = self.guides_of(&id, turn);
                    let step = Step::new(&id, StepCall::Undo { turn, files: *files, target: *target, guides }, revision).after(step);
                    return Some(self.start_step(step, done + 1, total, cx));
                }
                saved_draft = self.undone(&step, all, last.map(|_| Stop::Interrupted), guides.clone(), cx);
            }
            (StepCall::Undo { .. }, answer) => {
                let stop = stopped(answer);
                match receipts(self.rewind_mut(&id)) {
                    none if none.is_empty() => self.rewind_nothing(&id, stop),
                    all => {
                        // Celles du dernier tour annulé, pas de celui qui vient d'être refusé.
                        let guides = match &self.rewind_mut(&id).outcome {
                            Some(Outcome::Undone { guides, .. }) => guides.clone(),
                            _ => Vec::new(),
                        };
                        saved_draft = self.undone(&step, all, Some(stop), guides, cx);
                    }
                }
            }
            (StepCall::Redo { .. }, Answer::Edited(receipt)) => {
                // Le même texte pouvait déjà être dans le brouillon avant l'annulation.
                let profile = self.draft_profile();
                let drafts = DraftsStore::global(cx);
                saved_draft = if !drafts.update(cx, |d, cx| d.recover_for_rewind(&id, cx)) {
                    false
                } else if let Some(saved) = drafts.read(cx).returned_message(&id)
                    .filter(|m| m.profile == profile && m.turn == receipt.turn && m.original_text(&receipt.prompt).is_some()).cloned()
                {
                    take_message(&id, &returned_prefix(&saved, &receipt.prompt).unwrap_or_default(), &saved.files, cx)
                } else {
                    // Une première écriture refusée a pu retirer le marqueur en mémoire.
                    drafts.update(cx, |d, cx| d.flush_rewind(&id, cx))
                };
                self.rewind_mut(&id).attachments = Attachments::None;
                self.rewind_mut(&id).inserted = None;
                self.rewind_mut(&id).review_text = false;
                self.rewind_mut(&id).outcome = Some(Outcome::Redone(receipt));
            }
            (StepCall::Shared(_), Answer::Shared(receipt)) => {
                if let Some(turn) = step.original_turn() {
                    saved_draft = self.adopt_shared_message(&step, turn, *receipt, sent.is_some(), cx);
                } else {
                    self.adopt_shared(*receipt, sent.is_some(), cx);
                }
            }
            (StepCall::Branch { target, text, guides, .. }, Answer::Branched(receipt)) => {
                saved_draft = self.branched(&step, *target, (text, guides), receipt, sent.is_some(), cx);
            }
            (_, answer) => self.rewind_nothing(&id, stopped(answer)),
        }
        if !self.finish_step(&id, saved_draft, cx) {
            return None;
        }
        if !matches!(step.call, StepCall::Branch { .. } | StepCall::Shared(_)) && self.rewind_offered_for(&id) {
            self.load_changes(&id, cx).detach();
            next = Some(self.read_history(&id, cx));
        }
        next
    }

    /// Fin d'une annulation : le texte du message le plus ancien revient dans le champ de saisie.
    fn undone(&mut self, step: &Step, receipts: Vec<TurnHistoryReceipt>, stop: Option<Stop>, guides: Vec<String>, cx: &mut Context<Self>) -> bool {
        let task_id = &step.task_id;
        let Some(receipt) = receipts.last() else { return false };
        let text = &receipt.prompt;
        let profile = self.draft_profile();
        if !DraftsStore::global(cx).update(cx, |d, cx| d.recover_for_rewind(task_id, cx)) {
            return false;
        }
        // Après effacement, même un texte retapé à l'identique appartient au nouveau brouillon.
        let previous = self.rewind_mut(task_id).inserted.take();
        let saved = DraftsStore::global(cx).read(cx).returned_message(task_id).cloned();
        if let Some(saved) = saved.filter(|m| m.profile == profile)
            && receipt.turn != saved.turn
        {
            let prefix = previous.filter(|_| saved.inserted).unwrap_or_default();
            if !take_message(task_id, &prefix, &saved.files, cx) {
                return false;
            }
        }
        let admitted = step.previous_undo().filter(|s| s.original_turn() == Some(receipt.turn)).unwrap_or(step);
        let operation = admitted.key.clone();
        let cards = admitted.piece_token.as_deref().and_then(|token| {
            self.returned_cards(task_id, receipt.turn, &operation, token, text, cx)
        });
        let returned = ReturnedMessage {
            profile, turn: receipt.turn, operation, inserted: false, prefix_len: 0, guides: guides.clone(), added: false, files: vec![], cards: None,
        };
        let state = self.rewind_mut(task_id);
        if step.original_turn() != Some(receipt.turn) {
            // Le retour a été interrompu avant la cible. Ses pièces ne sont pas celles du reçu.
            state.attachments = if state.previous_with_files { Attachments::Missing } else { Attachments::None };
        }
        let result = put_with_cards(task_id, text, returned, cards, &mut state.attachments, cx);
        let drafts = DraftsStore::global(cx);
        let saved = drafts.read(cx).returned_message(task_id);
        state.inserted = saved.and_then(|m| returned_prefix(m, text));
        state.review_text = saved.is_none_or(|m| m.cards.is_none()) && Self::review_blocks(text);
        state.outcome = Some(Outcome::Undone { receipts, stop, guides });
        result.saved
    }

    /// La nouvelle session s'ouvre si l'utilisateur vient de la demander.
    /// Seul le geste sur un message à modifier remplit son brouillon.
    fn branched(&mut self, step: &Step, target: i64, (text, guides): (&str, &[String]), receipt: VariantReceipt, open: bool, cx: &mut Context<Self>) -> bool {
        let source = step.task_id.as_str();
        let id = receipt.task_id.clone();
        // Même distinction à la relecture du reçu. Avant un message, l’ancre est
        // strictement antérieure à la cible, y compris si des tours ont été annulés.
        let after_response = target == receipt.anchor_turn;
        let title = if after_response {
            tr_format!("{} (after response {target})", "{} (après la réponse {target})", self.title_of(source))
        } else {
            tr_format!("{} (from message {target})", "{} (depuis le message {target})", self.title_of(source))
        };
        self.adopt_fork(source, ForkView {
            task_id: id.clone(),
            source: receipt.source.clone(),
            checkpoint: String::new(),
            turn: Some(receipt.anchor_turn),
            repo: receipt.folder.clone().unwrap_or_else(|| receipt.repo.clone()),
            worktree: receipt.worktree,
        }, cx);
        self.catalog = crate::catalog::set_title(&self.catalog, &id, Some(&title));
        let mut attachments = std::mem::take(&mut self.rewind_mut(source).attachments);
        let result = if after_response {
            DraftResult { inserted: false, saved: true }
        } else {
            let returned = ReturnedMessage {
                profile: self.draft_profile(), turn: target, operation: step.key.clone(), inserted: false, prefix_len: 0, guides: guides.to_vec(), added: false, files: vec![], cards: None,
            };
            put_message(&id, text, returned, &mut attachments, cx)
        };
        let inserted = result.inserted.then(|| text.to_string());
        let open = open && result.saved;
        let guides = guides.to_vec();
        let outcome = Outcome::Branched { source: source.into(), task_id: id.clone(), target, after_response, left_out: receipt.left_out, guides };
        let state = self.rewind_mut(if open { &id } else { source });
        state.attachments = attachments;
        state.review_text = !after_response && Self::review_blocks(text);
        state.inserted = inserted.filter(|_| open);
        state.outcome = Some(outcome);
        state.phase = RewindPhase::Settled;
        state.opened = open;
        if open {
            self.rt.history.rewinds.remove(source);
            self.open_session(&id, false, cx);
        }
        self.changed(cx);
        result.saved
    }

    /// Les messages annulés qui reviendraient après le prochain rétabli, dans l'ordre.
    pub fn redo_queue(&self, task_id: &str) -> Vec<i64> {
        let Some(next) = self.rewind(task_id).and_then(|state| state.redo()).map(|redo| redo.turn) else { return Vec::new() };
        let mut turns = crate::thread::turn_edits::redoable(self.entries_of(task_id));
        // L'hôte fait foi : un fil lu trop tôt ne promet rien.
        if turns.first() != Some(&next) {
            return Vec::new();
        }
        turns.remove(0);
        turns
    }

    /// Ouvre la nouvelle session depuis le panneau de la première.
    pub fn open_branched(&mut self, source: &str, cx: &mut Context<Self>) {
        let Some(Outcome::Branched { task_id, .. }) = self.rewind(source).and_then(|state| state.outcome.clone()) else { return };
        self.close_rewind(source, cx);
        self.open_session(&task_id, false, cx);
    }

    // ---------- fil relu, message parti, lien coupé ----------

    /// Après un rétablissement il peut en rester d'autres. Le fil indique quand relire la suite,
    /// seul l'hôte décide si le prochain message peut effectivement revenir.
    pub(crate) fn rewind_after_transcript(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if !self.rewind_offered_for(task_id) {
            return;
        }
        let revision = self.conversation_revision(task_id);
        self.shared_branch_guides(task_id, cx);
        let next = crate::thread::turn_edits::redoable(self.entries_of(task_id)).first().copied();
        match self.rt.history.rewinds.get(task_id) {
            None if next.is_some() || revision.is_some_and(|n| n > 0) => self.read_history(task_id, cx).detach(),
            // L'effet qu'on ne pouvait pas confirmer vient peut-être d'arriver.
            Some(state) if matches!(state.phase, RewindPhase::Unconfirmed { .. }) => self.check_rewind(task_id, cx).detach(),
            // Une autre fenêtre a fait bouger le fil depuis.
            Some(state) if state.phase == RewindPhase::Settled && state.view.as_ref().is_some_and(|view| {
                if revision.is_some() { revision != view.revision } else { state.redo().map(|turn| turn.turn) != next }
            }) => {
                self.read_history(task_id, cx).detach();
            }
            _ => {}
        }
    }

    /// Un message vient d'être admis : l'ancienne suite n'est plus rétablissable.
    pub(super) fn rewind_departed(&mut self, task_id: &str) {
        if self.rt.history.rewinds.get(task_id).is_some_and(|state| !state.acting()) {
            self.rt.history.rewinds.remove(task_id);
        }
    }

    /// La session n'existe plus.
    pub(in crate::store) fn forget_rewind(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.rt.history.rewinds.remove(task_id);
        // Au pire, une clé d'une session disparue reste notée : elle ne se relit qu'avec elle.
        let _ = self.keep_step(task_id, None, cx);
    }

    /// Le lien se ferme : un effet en cours devient inconnu, une lecture est abandonnée.
    pub(super) fn rewinds_lost(&mut self) {
        self.rt.history.rewinds.retain(|_, state| {
            // Les réponses de l'ancien lien sont ignorées.
            state.ticket = u64::MAX;
            if state.acting() {
                state.phase = RewindPhase::Unconfirmed { reason: tr("the connection closed", "la connexion s’est fermée").into() };
                return true;
            }
            state.phase == RewindPhase::Settled && state.outcome.is_some()
        });
    }

    /// Reconnecté ou relancé : relit le reçu de chaque demande restée sans réponse. Aucune suite
    /// n'est reprise seule.
    pub(super) fn reconcile_rewinds(&mut self, cx: &mut Context<Self>) {
        if !(self.rewind_offered() || self.conversation_history_offered()) || !matches!(self.link, HarnessLink::Ready) {
            return;
        }
        for step in self.steps(cx) {
            if !self.can_check_step(&step, cx) {
                continue;
            }
            let followed = self.rt.history.rewinds.get(&step.task_id).is_some_and(|state| matches!(state.phase, RewindPhase::Running { .. }));
            if !followed {
                self.follow_step(step, None, cx).detach();
            }
        }
        // Les fils relus avant de connaître les capacités du harness.
        let read: Vec<String> = self.logs.iter().filter(|(_, log)| log.loaded).map(|(id, _)| id.clone()).collect();
        for id in read {
            self.rewind_after_transcript(&id, cx);
        }
    }

    // ---------- demandes notées ----------

    fn steps(&self, cx: &App) -> Vec<Step> {
        read_steps(&storage(cx).get_json(&steps_key(&self.draft_profile())))
    }

    /// Note la demande de `task_id`, une au plus par session ; `None` : elle est réglée.
    fn keep_step(&self, task_id: &str, step: Option<&Step>, cx: &App) -> Result<(), String> {
        let storage = storage(cx);
        let key = steps_key(&self.draft_profile());
        let _guard = storage.guard(&key)?;
        let kept = match storage.try_get(&key)? {
            Some(text) => serde_json::from_str::<Vec<Step>>(&text).map_err(|error| error.to_string())?,
            None if step.is_none() => return Ok(()),
            None => Vec::new(),
        };
        let mut steps: Vec<Step> = kept.iter().filter(|known| known.task_id != task_id).cloned().collect();
        steps.extend(step.cloned());
        if steps == kept {
            return Ok(());
        }
        storage.set_private_durable(&key, &steps)
    }
}

fn stopped(answer: Answer) -> Stop {
    match answer {
        Answer::Refused(refused) => Stop::Refused(refused),
        Answer::NoVariant(refused) => Stop::NoVariant(refused),
        Answer::Overtaken => Stop::Failed(conversation_changed()),
        Answer::Nothing(error) => Stop::Failed(tr_format!(
            "The harness did not do it ({error}). Nothing was changed.",
            "Le harness ne l’a pas fait ({error}). Rien n’a changé.",
        )),
        // L'hôte a répondu pour une autre demande : son reçu fait foi, pas cette réponse.
        Answer::Edited(_) | Answer::Branched(_) | Answer::Shared(_) => Stop::Failed(tr(
            "The harness gave an unexpected answer. Read the thread again.",
            "Le harness a donné une réponse inattendue. Relis le fil.",
        ).into()),
    }
}

fn returned_prefix(saved: &ReturnedMessage, prompt: &str) -> Option<String> {
    // Le reçu contient déjà le texte de l’éditeur. Il peut lui-même citer une liste de pièces.
    let prompt = saved.original_text(prompt)?;
    (saved.inserted && !prompt.is_empty()).then(|| {
        if saved.added { format!("{prompt}\n\n{}", saved.guides.join("\n\n")) } else { prompt.to_string() }
    })
}

/// Retire le texte et les pièces encore intacts, indépendamment l’un des autres.
fn take_message(task_id: &str, text: &str, files: &[String], cx: &mut App) -> bool {
    DraftsStore::global(cx).update(cx, |drafts, cx| {
        if !drafts.recover_for_rewind(task_id, cx) {
            return false;
        }
        if !drafts.take_returned_cards(task_id, cx) {
            return false;
        }
        let mut draft = drafts.draft(task_id);
        let rest = if draft.text == text { Some("") } else { draft.text.strip_prefix(&format!("{text}\n\n")) };
        let take_files = !files.is_empty() && draft.files.get(..files.len()).is_some_and(|head| {
            head.iter().zip(files).all(|(file, expected)| attachments::fingerprint(file) == *expected)
        });
        let rest = rest.filter(|_| !text.is_empty()).map(str::to_owned);
        if take_files || rest.is_some() {
            if let Some(rest) = rest {
                draft.text = rest;
            }
            if take_files {
                drafts.remember_before_rewind(task_id);
                draft.files.drain(..files.len());
            }
            drafts.set_draft(task_id, draft, cx);
        }
        drafts.mark_returned(task_id, None);
        drafts.flush_rewind(task_id, cx)
    })
}

struct DraftResult {
    inserted: bool,
    saved: bool,
}

/// Ajoute le message devant le brouillon. Une relecture du même reçu ne
/// remplace jamais ce que la personne a modifié ou retiré depuis.
fn put_message(task_id: &str, text: &str, returned: ReturnedMessage, files: &mut Attachments, cx: &mut App) -> DraftResult {
    put_with_cards(task_id, text, returned, None, files, cx)
}

fn put_with_cards(
    task_id: &str, text: &str, mut returned: ReturnedMessage, cards: Option<Restored>, files: &mut Attachments, cx: &mut App,
) -> DraftResult {
    DraftsStore::global(cx).update(cx, |drafts, cx| {
        if !drafts.recover_for_rewind(task_id, cx) {
            return DraftResult { inserted: false, saved: false };
        }
        if let Some(known) = drafts.returned_message(task_id)
            && known.profile == returned.profile && known.turn == returned.turn
            && known.operation == returned.operation && !known.operation.is_empty()
        {
            *files = Attachments::None;
            return DraftResult { inserted: known.inserted, saved: drafts.flush_rewind(task_id, cx) };
        }
        if let Some(cards) = cards
            && drafts.put_returned_cards(task_id, &mut returned, text, cards, cx).is_err()
        {
            return DraftResult { inserted: false, saved: false };
        }
        let text = returned.original_text(text).unwrap_or(text);
        let mut draft: Draft = drafts.draft(task_id);
        let insert = !text.trim().is_empty() && draft.text != text && !draft.text.starts_with(&format!("{text}\n\n"));
        let added = files.prepend(returned.turn, &mut draft.files);
        if !added.is_empty() {
            drafts.remember_before_rewind(task_id);
        }
        if insert {
            draft.text = if draft.text.is_empty() { text.to_string() } else { format!("{text}\n\n{}", draft.text) };
        }
        if insert || !added.is_empty() {
            drafts.set_draft(task_id, draft, cx);
        }
        returned.note_prefix(insert.then_some(text));
        returned.files = added;
        drafts.mark_returned(task_id, Some(returned));
        DraftResult { inserted: insert, saved: drafts.flush_rewind(task_id, cx) }
    })
}
