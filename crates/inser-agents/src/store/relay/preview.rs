//! Aperçu d'un relais entre moteurs ou comptes (US04, FR-004).
//!
//! Avant qu'un message parte sur un autre moteur ou un autre compte, l'aperçu dit la source, la
//! destination (compte masqué), le dossier, le mode, le contenu qu'Inser prépare, la file concernée
//! dans son ordre et ce qui est omis. Il distingue ce texte préparé de la mémoire du moteur, que le
//! harness ne décrit pas : « Mémoire du moteur inconnue », toujours.
//!
//! - Deux portées : le relais après quota ([`RelayKind::Quota`]), qui exige une confirmation, et le
//!   moteur choisi au compositeur ([`RelayKind::Manual`]). Dans ce second cas (US51), l'aperçu
//!   affiche d'avance la demande de poursuite et la confirme dans le fil existant : elle part seule,
//!   les messages en file restent en pause. Son ouverture met la file en pause, une pause visible
//!   et persistée ([`AgentsStore::pause_for_relay_preview`]) : « Annuler » lève celle qu'il a
//!   posée, « Reprendre » toujours ; la vue disparue autrement, elle reste. Un seul relais à la
//!   fois : tant qu'un relais confirmé est en file, rien d'autre ne se confirme.
//!   Sans changement de moteur ni admission par clé annoncés, ou sous Bash, rien ne se confirme
//!   ([`AgentsStore::relay_confirmation_unavailable`]) : l'aperçu montre alors la destination
//!   effective de la file, et le dit.
//! - L'aperçu porte une empreinte : version du choix ([`AgentsStore::relay_epochs`]), connexion,
//!   moteurs, comptes, mode, file, contenu préparé, omissions. Confirmer un écran dont l'empreinte
//!   ne correspond plus ne fait rien partir et rend l'aperçu à relire.
//! - Un message confirmé pour une destination (relais déjà consenti) part là ou nulle part ; un
//!   autre destinataire exige une nouvelle validation (`queue::queued_target`).
//! - Le moteur affiché de la session ne change qu'à la preuve du harness (`task.engine_changed`).
//! - Un nouveau fil part d'un résumé relu, borné à [`SUMMARY_MAX_BYTES`], par le départ normal.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::*;
use crate::compose::queue::QueueState;
use crate::harness::Role;
use crate::thread::notices::engine_name;

/// La taille maximale du résumé d'un nouveau fil (octets UTF-8).
pub const SUMMARY_MAX_BYTES: usize = 8 * 1024;

/// La longueur d'un extrait de message dans l'aperçu (caractères).
const EXCERPT_CHARS: usize = 120;

/// D'où vient l'aperçu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelayKind {
    /// Quota épuisé : la proposition du compositeur, à confirmer.
    Quota,
    /// Un moteur ou un compte choisi au compositeur pour le prochain message.
    Manual,
}

/// Un moteur et son compte, tels qu'affichés.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelaySide {
    pub engine: String,
    pub engine_name: String,
    /// L'identifiant du compte (`None` : moteur sans comptes, ou login du CLI sous Bash).
    pub account: Option<String>,
    /// Son nom, masqué s'il ressemble à une adresse.
    pub account_label: Option<String>,
}

impl RelaySide {
    /// « Claude Code · personal ».
    pub fn label(&self) -> String {
        match &self.account_label {
            Some(account) => format!("{} · {account}", self.engine_name),
            None => self.engine_name.clone(),
        }
    }
}

/// Ce qu'il advient d'un message de la file si l'aperçu est confirmé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageFate {
    /// Il part avec le relais, devant la file.
    Relayed,
    /// Il reste en pause jusqu'à « Reprendre ».
    Paused,
    /// Il partira vers la destination à son envoi.
    ToDestination,
    /// Déjà confirmé pour cette destination.
    Confirmed,
    /// Confirmé pour une autre destination : il attend une nouvelle validation.
    NeedsValidation,
}

impl MessageFate {
    pub fn text(self) -> &'static str {
        match self {
            Self::Relayed => tr("Sent with the relay", "Part avec le relais"),
            Self::Paused => tr("Stays paused until “Resume”", "Reste en pause jusqu’à « Reprendre »"),
            Self::ToDestination => tr("May be sent to the new destination", "Peut partir vers la nouvelle destination"),
            Self::Confirmed => tr("Already confirmed for this destination", "Déjà confirmé pour cette destination"),
            Self::NeedsValidation => tr("Confirmed for another destination: waits for a new confirmation", "Confirmé pour une autre destination : attend une nouvelle validation"),
        }
    }
}

/// Un message concerné, dans l'ordre de départ.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AffectedMessage {
    pub id: String,
    /// Les premiers caractères du message, sur une ligne.
    pub excerpt: String,
    pub attachments: usize,
    pub fate: MessageFate,
}

/// Ce qui n'est pas transmis, ou pas connu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Omission {
    /// Messages en file qui ne partent pas avec le relais.
    QueuedNotSent(usize),
    /// Le tour refusé a lancé un outil : son message n'est pas renvoyé.
    NotReplayed,
    /// Ce que le moteur garde des tours précédents n'est pas décrit par le harness.
    EngineMemoryUnknown,
    /// Le résumé dépasse la limite : les plus anciens échanges sont retirés.
    SummaryTruncated { dropped: usize },
    /// Appels d'outils et résultats non repris dans le résumé.
    ToolStepsLeftOut(usize),
    /// Pièces jointes du message refusé, non reprises dans le nouveau fil.
    AttachmentsLeftOut(usize),
    /// Le nouveau fil travaille dans son propre dossier.
    FilesNotCarried,
    /// Le fil n'a pas encore été relu : pas de résumé.
    HistoryUnread,
}

impl Omission {
    pub fn text(&self) -> String {
        match self {
            Self::QueuedNotSent(n) => tr_format!(
                "Queued messages not sent with the relay: {n}. They stay paused until you choose “Resume”.",
                "Messages en file non transmis avec le relais : {n}. Ils restent en pause jusqu’à « Reprendre »."
            ),
            Self::NotReplayed => tr(
                "The refused message is not resent because its turn already ran a tool. Only a request to continue is sent.",
                "Le message refusé n’est pas renvoyé : son tour a déjà lancé un outil. Seule une demande de poursuite part.",
            )
            .into(),
            Self::EngineMemoryUnknown => tr(
                "Engine memory unknown. Inser only describes what it prepares. The harness does not report what the next engine keeps from earlier turns.",
                "Mémoire du moteur inconnue. Inser ne décrit que ce qu’il prépare. Le harness n’annonce pas ce que le moteur suivant garde des tours précédents.",
            )
            .into(),
            Self::SummaryTruncated { dropped } => tr_format!(
                "The summary exceeds {} bytes. Oldest exchanges left out: {dropped}.",
                "Le résumé dépasse {} octets. Échanges les plus anciens omis : {dropped}.",
                SUMMARY_MAX_BYTES
            ),
            Self::ToolStepsLeftOut(n) => tr_format!("Tool steps left out of the summary: {n}.", "Étapes d’outils absentes du résumé : {n}."),
            Self::AttachmentsLeftOut(n) => tr_format!(
                "Attachments not carried to the new thread: {n}.",
                "Pièces jointes non reprises dans le nouveau fil : {n}."
            ),
            Self::FilesNotCarried => tr(
                "The new thread works in its own folder. Changes made in this session are not carried over.",
                "Le nouveau fil travaille dans son propre dossier. Les modifications de cette session ne sont pas reprises.",
            )
            .into(),
            Self::HistoryUnread => tr(
                "The conversation has not been read yet. The summary is empty.",
                "La conversation n’a pas encore été relue. Le résumé est vide.",
            )
            .into(),
        }
    }
}

/// Le message qu'Inser prépare pour la destination.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreparedContext {
    pub text: String,
    pub attachments: usize,
    /// Le message refusé repart tel quel ; sinon, une demande de poursuite.
    pub resend: bool,
}

/// Le résumé proposé pour un nouveau fil, à relire et modifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadSummary {
    pub text: String,
    pub omissions: Vec<Omission>,
    pub max_bytes: usize,
}

/// L'aperçu d'un relais. Il ne se confirme que tant que son empreinte reste la même.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPreview {
    pub task_id: String,
    pub kind: RelayKind,
    pub from: RelaySide,
    pub to: RelaySide,
    /// Le dossier de la session.
    pub folder: String,
    pub mode: Option<PermissionMode>,
    /// La limite annoncée par le refus (relais après quota).
    pub limit: Option<String>,
    pub prepared: Option<PreparedContext>,
    pub queue: Vec<AffectedMessage>,
    pub omissions: Vec<Omission>,
    pub summary: ThreadSummary,
    /// Pourquoi la confirmation ne ferait rien partir.
    pub blocked: Option<String>,
    /// La confirmation est offerte : le harness annonce le changement de moteur et l'admission
    /// par clé (hors Bash pour un choix manuel). Sinon, `blocked` dit pourquoi.
    pub offered: bool,
    pub fingerprint: u64,
}

/// La réponse à une confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayDecision {
    /// Le relais attend son admission vers la destination confirmée.
    Queued,
    /// L'écran confirmé n'est plus à jour : rien n'est parti, relire l'aperçu (`None` : plus rien à relayer).
    Stale(Option<Box<RelayPreview>>),
    /// Rien n'est parti (contrôles du relais, ou rien à confirmer).
    Refused,
}

/// Pourquoi un nouveau fil ne part pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayRefusal {
    Stale(Option<Box<RelayPreview>>),
    Empty,
    TooLong { bytes: usize, max: usize },
    /// Un départ est déjà en cours pour cette session.
    InFlight,
    Unavailable(String),
}

impl RelayRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Stale(_) => stale_text().into(),
            Self::Empty => tr("Write a summary before starting the new thread.", "Écris un résumé avant de démarrer le nouveau fil.").into(),
            Self::TooLong { bytes, max } => tr_format!(
                "The summary is too long ({bytes} of {max} bytes). Shorten it.",
                "Le résumé est trop long ({bytes} sur {max} octets). Raccourcis-le."
            ),
            Self::InFlight => tr("The new thread is already starting.", "Le nouveau fil est déjà en cours de démarrage.").into(),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

/// La raison d'un aperçu lu pendant un tour.
fn wait_turn() -> &'static str {
    tr("Wait for the current turn to end.", "Attends la fin du tour en cours.")
}

/// Le texte d'un aperçu invalidé.
pub fn stale_text() -> &'static str {
    tr(
        "This preview changed. Review it again before confirming.",
        "Cet aperçu a changé. Relis-le avant de confirmer.",
    )
}

/// Un nom de compte affichable : une adresse garde sa première lettre et son domaine.
pub fn mask_account(name: &str) -> String {
    match name.split_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => {
            let first: String = local.chars().take(1).collect();
            format!("{first}•••@{domain}")
        }
        _ => name.to_string(),
    }
}

/// Un libellé « moteur · compte » dont chaque partie qui est une adresse est masquée comme dans
/// l'aperçu ([`mask_account`]) : la destination d'un relais ne la dévoile pas ailleurs.
pub fn mask_label(label: &str) -> String {
    label.split(" · ").map(mask_account).collect::<Vec<_>>().join(" · ")
}

/// Les premiers caractères de `text`, sur une ligne.
fn excerpt(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= EXCERPT_CHARS {
        return line;
    }
    let cut: String = line.chars().take(EXCERPT_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// Les `max` premiers octets de `text` au plus, coupés sur un caractère.
fn clip(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Le résumé d'un fil : les échanges (messages de l'utilisateur et réponses en texte), les plus
/// récents gardés d'abord dans la limite ; les outils sont comptés, jamais repris. Pur.
pub fn summarize(entries: &[Entry], loaded: bool) -> (String, Vec<Omission>) {
    let mut omissions = Vec::new();
    if !loaded && entries.is_empty() {
        omissions.push(Omission::HistoryUnread);
        return (String::new(), omissions);
    }
    let (you, agent) = (tr("You", "Toi"), tr("Agent", "Agent"));
    let mut lines = Vec::new();
    let mut tools = 0;
    for entry in entries {
        tools += entry.content.iter().filter(|b| matches!(b, Block::ToolUse { .. })).count();
        let who = match entry.role {
            Role::User => you,
            Role::Assistant => agent,
            Role::Tool | Role::System => continue,
        };
        let text: Vec<&str> = entry.content.iter().filter_map(|b| b.message_text()).map(str::trim).filter(|t| !t.is_empty()).collect();
        if !text.is_empty() {
            lines.push(format!("— {who}{}{}", tr(": ", " : "), text.join("\n")));
        }
    }
    let header = tr(
        "Context carried over from an earlier session (summary prepared by Inser):",
        "Contexte repris d’une session précédente (résumé préparé par Inser) :",
    );
    // Les plus récents d'abord, jusqu'à la limite (en-tête et sauts de ligne compris).
    let mut kept: Vec<String> = Vec::new();
    let mut size = header.len();
    let mut dropped = 0;
    for (i, line) in lines.iter().enumerate().rev() {
        let room = SUMMARY_MAX_BYTES.saturating_sub(size + 1);
        if line.len() <= room {
            size += line.len() + 1;
            kept.push(line.clone());
            continue;
        }
        // Le plus récent, trop long seul, est coupé ; les autres sont retirés.
        if kept.is_empty() && room > 0 {
            kept.push(format!("{}…", clip(line, room.saturating_sub('…'.len_utf8()))));
            dropped += 1;
            dropped += i;
        } else {
            dropped += i + 1;
        }
        break;
    }
    kept.reverse();
    if dropped > 0 {
        omissions.push(Omission::SummaryTruncated { dropped });
    }
    if tools > 0 {
        omissions.push(Omission::ToolStepsLeftOut(tools));
    }
    let text = if kept.is_empty() { String::new() } else { format!("{header}\n{}", kept.join("\n")) };
    (text, omissions)
}

impl AgentsStore {
    /// Un aperçu lu pour `task_id` n'est plus confirmable.
    pub(crate) fn touch_relay(&mut self, task_id: &str) {
        *self.relay_epochs.entry(task_id.to_string()).or_default() += 1;
    }

    fn engine_label(&self, engine: &str) -> String {
        self.engines.iter().find(|e| e.id == engine).map_or_else(|| engine_name(engine), |e| e.name.clone())
    }

    fn relay_side(&self, engine: &str, account: Option<&str>) -> RelaySide {
        let label = match self.account_on(engine, account) {
            Some(listed) => Some(account_name(&listed.account)),
            None => account.map(str::to_string),
        };
        RelaySide {
            engine: engine.to_string(),
            engine_name: self.engine_label(engine),
            account: account.map(str::to_string),
            account_label: label.map(|l| mask_account(&l)),
        }
    }

    /// Pourquoi confirmer le relais de quota ne ferait rien partir (`accept_quota_offer`).
    fn quota_blocked(&self, task_id: &str, offer: &QuotaOffer) -> Option<String> {
        if !self.connected || self.link != HarnessLink::Ready || self.rt.generation != offer.generation {
            return Some(tr("Reconnect to the harness, then review the preview again.", "Reconnecte le harness, puis relis l’aperçu.").into());
        }
        if let Some(reason) = self.relay_confirmation_unavailable(RelayKind::Quota) {
            return Some(reason.into());
        }
        if let Some(reason) = self.relay_in_queue(task_id) {
            return Some(reason.into());
        }
        if !self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Idle | TaskState::Failed)) {
            return Some(wait_turn().into());
        }
        if let Some(choice) = self.pending_engine(task_id) {
            let other = self.relay_side(&choice.engine, choice.account.as_deref()).label();
            return Some(tr_format!(
                "Another destination is selected for the next message ({other}). Select the session’s account again or cancel.",
                "Une autre destination est choisie pour le prochain message ({other}). Choisis de nouveau le compte de la session ou annule."
            ));
        }
        let model = self.task_choice(task_id).model;
        let model = model.as_deref().filter(|_| offer.to.provider == "claude");
        if !self.relay_chain().contains(&offer.to) || !self.has_quota(&offer.to.key, model, crate::now_ms()) {
            return Some(tr_format!(
                "{} is no longer available or has no quota left.",
                "{} n’est plus disponible ou n’a plus de quota.",
                offer.to.label
            ));
        }
        if self.offer_resend(task_id, offer).is_none() {
            return Some(tr(
                "Another message was sent since the refusal or is waiting for its answer. Check the thread, then try again.",
                "Un autre message est parti depuis le refus ou attend sa réponse. Relis le fil puis réessaie.",
            ).into());
        }
        None
    }

    /// La destination d'un choix manuel, sur le compte affiché, si un relais confirmé peut la
    /// vérifier au départ (`confirmed_account`) : un abonnement lu connecté, avec du quota. Le
    /// compte choisi est vérifié directement, quel que soit le moteur.
    fn manual_target(&self, choice: &EngineChoice) -> Option<RelayTarget> {
        let shown = self.account_on(&choice.engine, choice.account.as_deref()).map(|a| a.account.id.clone());
        let model = choice.model.as_deref();
        self.relay_targets(true)
            .into_iter()
            .find(|t| t.engine == choice.engine && t.account == shown)
            .filter(|t| self.has_quota(&t.key, model.filter(|_| t.provider == "claude"), crate::now_ms()))
    }

    /// Pourquoi confirmer le changement manuel ne ferait rien partir (`accept_manual_relay`).
    fn manual_blocked(&self, task_id: &str, choice: &EngineChoice) -> Option<String> {
        if !self.connected || self.link != HarnessLink::Ready {
            return Some(tr("Reconnect to the harness, then review the preview again.", "Reconnecte le harness, puis relis l’aperçu.").into());
        }
        if let Some(reason) = self.relay_confirmation_unavailable(RelayKind::Manual) {
            return Some(reason.into());
        }
        if let Some(reason) = self.relay_in_queue(task_id) {
            return Some(reason.into());
        }
        if !self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Idle | TaskState::Failed)) {
            return Some(wait_turn().into());
        }
        let items = self.queues.get(task_id).map(|q| q.items.as_slice()).unwrap_or_default();
        if items.iter().any(|m| matches!(m.state, QueueState::Flying | QueueState::Uncertain)) {
            return Some(tr(
                "A message is being sent or is unconfirmed. Check it in the queue first.",
                "Un message est en cours d’envoi ou incertain. Vérifie-le d’abord dans la file.",
            ).into());
        }
        // Le mode que montre le compositeur, offert par la destination ? Le contrôle même du dépôt
        // (`enqueue_message`), sur ses entrées : jamais un mode plus restreint appliqué en silence.
        if let Err(reason) = self.check_turn_mode(task_id, self.relay_mode(task_id, None), Some(&self.task_choice(task_id)), Some(&choice.engine)) {
            return Some(reason);
        }
        if self.manual_target(choice).is_none() {
            return Some(tr_format!(
                "{} cannot be confirmed here: no connected subscription with quota left was read for it.",
                "{} ne peut pas être confirmé ici : aucun abonnement connecté avec du quota n’a été lu pour lui.",
                self.relay_side(&choice.engine, choice.account.as_deref()).label()
            ));
        }
        None
    }

    /// Le mode du relais, montré et envoyé (US51) : celui du message refusé, du compositeur, sinon
    /// de la session.
    pub(super) fn relay_mode(&self, task_id: &str, sent: Option<&SentMessage>) -> Option<PermissionMode> {
        sent.and_then(|s| s.mode).or_else(|| self.mode_choice.get(task_id).copied()).or_else(|| self.meta.get(task_id).and_then(|m| m.mode))
    }

    /// L'aperçu de `task_id` s'ouvre sur un changement manuel confirmable : la file se met en
    /// pause. `Some` : la marque de cette pause ([`Self::lift_preview_pause`]) ; `None` : rien posé.
    pub fn pause_for_relay_preview(&mut self, task_id: &str, cx: &mut Context<Self>) -> Option<u64> {
        let manual = !self.quota_offers.contains_key(task_id) && self.pending_engine(task_id).is_some();
        if !manual || self.relay_confirmation_unavailable(RelayKind::Manual).is_some() || self.read_only_service().is_some() {
            return None;
        }
        // Une priorité ordinaire déjà posée (Entrée retenue, « Envoyer maintenant ») passerait la
        // pause : elle est retirée, rien ne part avant la confirmation. Un relais confirmé garde la sienne.
        let kept = |q: &SessionQueue| q.urgent.clone().filter(|u| q.items.iter().any(|m| &m.id == u && m.confirmed_to.is_some()));
        // Déjà en pause : sa marque et sa suspension restent, seule la priorité ordinaire tombe.
        if let Some(q) = self.queues.get(task_id).filter(|q| q.relay_pause.is_some()) {
            if q.urgent != kept(q) {
                self.change_or_fail(task_id, cx, |q| SessionQueue { urgent: kept(q), ..q.clone() });
            }
            return None;
        }
        let mark = crate::compose::queue::new_pause();
        self.change_or_fail(task_id, cx, |q| SessionQueue { relay_pause: Some(mark), urgent: kept(q), ..q.clone() });
        self.queues.get(task_id).is_some_and(|q| q.relay_pause == Some(mark)).then_some(mark)
    }

    /// « Annuler » dans l'aperçu qui a posé la pause `mark` : elle seule est levée, sauf si une
    /// confirmation l'a remplacée depuis. Les autres suspensions restent.
    pub fn lift_preview_pause(&mut self, task_id: &str, mark: u64, cx: &mut Context<Self>) {
        if !self.queues.get(task_id).is_some_and(|q| q.relay_pause == Some(mark)) {
            return;
        }
        if self.change_or_fail(task_id, cx, |q| SessionQueue { relay_pause: None, ..q.clone() }) {
            self.pump(task_id, false, cx).detach();
        }
    }

    /// L'aperçu du relais de `task_id` : la proposition de quota, sinon le moteur choisi au
    /// compositeur. `None` : rien ne changerait de destinataire. Pur.
    pub fn relay_preview(&self, task_id: &str) -> Option<RelayPreview> {
        let task = self.tasks.get(task_id)?;
        let offer = self.quota_offers.get(task_id);
        let choice = self.pending_engine(task_id);
        let (kind, to) = match (offer, choice) {
            (Some(offer), _) => (RelayKind::Quota, self.relay_side(&offer.to.engine, offer.to.account.as_deref())),
            (None, Some(choice)) => (RelayKind::Manual, self.relay_side(&choice.engine, choice.account.as_deref())),
            (None, None) => return None,
        };
        let from = {
            let account = self.session_account(task_id).map(|a| a.account.id.clone()).or_else(|| task.account.clone());
            self.relay_side(&task.engine, account.as_deref())
        };
        let session_mode = self.relay_mode(task_id, None);
        let offered = self.relay_confirmation_unavailable(kind).is_none();
        let items: Vec<&crate::compose::queue::QueuedMessage> =
            self.queues.get(task_id).map(|q| q.items.iter().filter(|m| m.state == QueueState::Waiting).collect()).unwrap_or_default();
        let held = self.queues.get(task_id).is_some_and(|q| q.hold.is_some() || q.relay_pause.is_some());
        let mut omissions = Vec::new();
        // Après quota, ou derrière un relais manuel confirmable, la file reste en pause ; sinon,
        // elle part vers le moteur choisi, sauf un message déjà confirmé pour une autre destination.
        let manual = choice.filter(|_| kind == RelayKind::Manual && !offered);
        let fate_of = |m: &crate::compose::queue::QueuedMessage| match (manual, &m.confirmed_to) {
            (None, _) => MessageFate::Paused,
            (Some(c), Some(to)) if to.engine == c.engine && to.account == c.account => MessageFate::Confirmed,
            (Some(_), Some(_)) => MessageFate::NeedsValidation,
            (Some(_), None) if held => MessageFate::Paused,
            (Some(_), None) => MessageFate::ToDestination,
        };
        let (mode, limit, prepared, blocked) = match (kind, offer) {
            (RelayKind::Quota, Some(offer)) => {
                // Un tour réussi depuis le refus : seule la poursuite part (`offer_resend`).
                let resend = self.offer_resend(task_id, offer).unwrap_or(offer.resend && offer.sent.is_some());
                let prepared = match offer.sent.as_ref().filter(|_| resend) {
                    Some(sent) => PreparedContext { text: sent.text.clone(), attachments: sent.files.len(), resend: true },
                    None => PreparedContext { text: continue_text().into(), attachments: 0, resend: false },
                };
                if !offer.resend && offer.sent.is_some() {
                    omissions.push(Omission::NotReplayed);
                }
                if !items.is_empty() {
                    omissions.push(Omission::QueuedNotSent(items.len()));
                }
                let mode = self.relay_mode(task_id, offer.sent.as_deref());
                (mode, Some(offer.cause.clone()), Some(prepared), self.quota_blocked(task_id, offer))
            }
            (RelayKind::Manual, _) => {
                let blocked = choice.and_then(|c| self.manual_blocked(task_id, c));
                let prepared = offered.then(|| PreparedContext { text: continue_text().into(), attachments: 0, resend: false });
                if offered && !items.is_empty() {
                    omissions.push(Omission::QueuedNotSent(items.len()));
                }
                (session_mode, None, prepared, blocked)
            }
            _ => (session_mode, None, None, None),
        };
        let queue: Vec<AffectedMessage> = items
            .iter()
            .map(|m| AffectedMessage { id: m.id.clone(), excerpt: excerpt(&m.text), attachments: m.files.len(), fate: fate_of(m) })
            .collect();
        omissions.push(Omission::EngineMemoryUnknown);
        let summary = {
            let log = self.logs.get(task_id);
            let entries = log.map(|l| l.entries.as_slice()).unwrap_or_default();
            let (text, mut omitted) = summarize(entries, log.is_some_and(|l| l.loaded));
            let left = offer.and_then(|o| o.sent.as_ref()).map_or(0, |s| s.files.len());
            if left > 0 {
                omitted.push(Omission::AttachmentsLeftOut(left));
            }
            // Un nouveau fil a son propre worktree, ou son propre dossier de session.
            let loose = crate::derive::is_loose(task_id, &task.repo);
            let placement = self.meta.get(task_id).and_then(|m| m.placement);
            if loose || placement != Some(Placement::Folder) {
                omitted.push(Omission::FilesNotCarried);
            }
            ThreadSummary { text, omissions: omitted, max_bytes: SUMMARY_MAX_BYTES }
        };
        let mut preview = RelayPreview {
            task_id: task_id.to_string(),
            kind,
            from,
            to,
            folder: task.repo.clone(),
            mode,
            limit,
            prepared,
            queue,
            omissions,
            summary,
            blocked,
            offered,
            fingerprint: 0,
        };
        preview.fingerprint = self.relay_fingerprint(&preview, items.as_slice());
        Some(preview)
    }

    /// L'empreinte de tout ce que l'aperçu affirme, de la version du choix et de la connexion.
    fn relay_fingerprint(&self, p: &RelayPreview, items: &[&crate::compose::queue::QueuedMessage]) -> u64 {
        let mut h = DefaultHasher::new();
        self.relay_epochs.get(&p.task_id).copied().unwrap_or_default().hash(&mut h);
        self.rt.generation.hash(&mut h);
        (&p.task_id, p.kind, &p.from, &p.to, &p.folder, p.mode, &p.limit).hash(&mut h);
        // Le compte effectif de chaque côté : deux comptes peuvent porter le même libellé (US51).
        for side in [&p.from, &p.to] {
            self.account_on(&side.engine, side.account.as_deref()).map(|a| &a.account.id).hash(&mut h);
        }
        (&p.prepared, &p.queue, &p.omissions, &p.summary, &p.blocked, p.offered).hash(&mut h);
        // Le texte entier des messages, pas seulement l'extrait affiché.
        for m in items {
            (&m.id, &m.text, m.files.len(), m.mode).hash(&mut h);
            m.confirmed_to.as_ref().map(|to| (&to.engine, &to.account)).hash(&mut h);
        }
        if let Some(c) = self.engine_choice.get(&p.task_id) {
            (&c.engine, &c.account, &c.model, &c.effort, &c.fast).hash(&mut h);
        }
        if let Some(offer) = self.quota_offers.get(&p.task_id) {
            (&offer.origin, offer.generation, offer.resend, offer.sent.as_ref().map(|s| (&s.id, &s.text, s.files.len()))).hash(&mut h);
        }
        h.finish()
    }

    /// L'aperçu courant, s'il ne correspond pas à `fingerprint`.
    fn stale_preview(&self, task_id: &str, fingerprint: u64) -> Result<RelayPreview, Option<Box<RelayPreview>>> {
        match self.relay_preview(task_id) {
            Some(p) if p.fingerprint == fingerprint => Ok(p),
            other => Err(other.map(Box::new)),
        }
    }

    /// Confirme l'aperçu lu (`fingerprint`), tant qu'il est le même : le relais de quota, ou la
    /// demande de poursuite d'un changement manuel. Rien d'autre ne part.
    pub fn confirm_relay_preview(&mut self, task_id: &str, fingerprint: u64, cx: &mut Context<Self>) -> RelayDecision {
        // La file gardée est relue d'abord : un message qu'elle ajouterait invalide l'écran lu.
        self.load_queue(cx);
        let preview = match self.stale_preview(task_id, fingerprint) {
            Ok(p) => p,
            Err(current) => {
                Self::toast(cx, stale_text(), Tone::Warning);
                self.changed(cx);
                return RelayDecision::Stale(current);
            }
        };
        if let Some(reason) = preview.blocked {
            Self::fail(cx, reason);
            return RelayDecision::Refused;
        }
        let queued = match preview.kind {
            RelayKind::Quota => self.accept_quota_offer(task_id, cx),
            RelayKind::Manual => self.accept_manual_relay(task_id, cx),
        };
        if queued { RelayDecision::Queued } else { RelayDecision::Refused }
    }

    /// Le changement manuel confirmé (aperçu relu, rien de bloquant) : la demande de poursuite
    /// part seule vers le compte affiché, dans ce fil ; la file reste en pause derrière elle.
    fn accept_manual_relay(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if !self.rt.queue_loaded {
            Self::fail(cx, tr(
                "The saved queue cannot be read. Nothing was sent. Try again once it can be read.",
                "La file gardée est illisible. Rien n’a été envoyé. Réessaie quand elle pourra être relue.",
            ));
            return false;
        }
        let Some(choice) = self.pending_engine(task_id).cloned() else { return false };
        let Some(to) = self.manual_target(&choice) else { return false };
        let previous = self.engine_choice.get(task_id).cloned();
        let mode = self.relay_mode(task_id, None);
        let message = ComposedMessage { text: continue_text().into(), files: Vec::new(), mode, choice: TurnChoice::default() };
        match self.relay_to(task_id, &to, message, None, None, true, cx) {
            Ok(()) => true,
            Err(failure) => {
                // Rien n'est parti : le choix du compositeur reste tel qu'il était.
                if failure == RelayFailure::Enqueue && let Some(previous) = previous {
                    self.engine_choice.insert(task_id.to_string(), previous);
                    self.touch_relay(task_id);
                    self.changed(cx);
                }
                false
            }
        }
    }

    /// Fixture du coordinateur seulement (harness simulé) : le dernier tour de `task_id`, au repos,
    /// est refusé faute de quota (`limit`, par ex. `seven_day`), puis traité par le chemin réel
    /// (`quota_used_up`) : le compte de la session est marqué épuisé et un relais est proposé s'il
    /// existe une destination. Rien n'est envoyé. `false` : pas de double, session occupée, choix
    /// en attente ou aucune destination.
    pub fn simulate_quota_refusal(&mut self, task_id: &str, limit: &str, cx: &mut Context<Self>) -> bool {
        if Self::client(cx).mock().is_none() {
            return false;
        }
        let idle = self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Idle | TaskState::Failed));
        if !idle || self.pending_engine(task_id).is_some() || self.quota_offers.contains_key(task_id) {
            return false;
        }
        let ended = self.rt.sent.get(task_id).cloned();
        // Comme à la lecture réelle : un fil illisible compte comme ayant agi, rien n'est rejoué.
        let acted = self.logs.get(task_id).is_none_or(|l| acted(&l.entries));
        // Le tour refusé est le dernier du fil.
        let turn = self.logs.get(task_id).and_then(|l| l.entries.iter().filter_map(|e| e.turn).max());
        let refusal = QuotaRefusal { seq: 0, limit: Some(limit.to_string()), resets: None, turn };
        self.quota_used_up(task_id, refusal, acted, ended, cx);
        self.quota_offers.contains_key(task_id)
    }

    /// Fixture du coordinateur seulement (harness simulé) : le tour en cours de `task_id` finit,
    /// sans erreur ou sur `error`, par le chemin réel d'une notification du harness (la file avance,
    /// un aperçu ouvert se relit). `false` : pas de double, ou aucun tour en cours.
    pub fn simulate_turn_end(&mut self, task_id: &str, error: Option<&str>, cx: &mut Context<Self>) -> bool {
        if Self::client(cx).mock().is_none() || !self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running)) {
            return false;
        }
        let error = error.map(str::to_string);
        self.on_update(crate::harness::Update::Status { task_id: task_id.to_string(), state: TaskState::Idle, error }, cx);
        true
    }

    /// Démarre un nouveau fil sur la destination de l'aperçu lu (`fingerprint`), avec `summary`
    /// pour premier message, par le départ normal. La session d'origine ne change pas, sa file non
    /// plus ; la proposition de quota est retirée.
    pub fn start_relay_thread(
        &mut self,
        task_id: &str,
        fingerprint: u64,
        summary: &str,
        cx: &mut Context<Self>,
    ) -> Result<Task<Option<String>>, RelayRefusal> {
        if let Some(reason) = self.correction_pending(task_id, cx) {
            return Err(RelayRefusal::Unavailable(reason.into()));
        }
        if self.relay_threads.contains(task_id) {
            return Err(RelayRefusal::InFlight);
        }
        let preview = self.stale_preview(task_id, fingerprint).map_err(RelayRefusal::Stale)?;
        if summary.trim().is_empty() {
            return Err(RelayRefusal::Empty);
        }
        if summary.len() > SUMMARY_MAX_BYTES {
            return Err(RelayRefusal::TooLong { bytes: summary.len(), max: SUMMARY_MAX_BYTES });
        }
        if summary.contains('\0') {
            return Err(RelayRefusal::Unavailable(tr("The summary contains an invalid character.", "Le résumé contient un caractère invalide.").into()));
        }
        if !self.connected || self.link != HarnessLink::Ready {
            return Err(RelayRefusal::Unavailable(tr("Reconnect to the harness first.", "Reconnecte d’abord le harness.").into()));
        }
        let task = self.tasks.get(task_id).cloned().ok_or(RelayRefusal::Stale(None))?;
        // La destination doit encore servir : jamais de compte de remplacement.
        let usable = match preview.kind {
            RelayKind::Quota => self.quota_offers.get(task_id).is_some_and(|o| {
                self.relay_chain().contains(&o.to) && self.has_quota(&o.to.key, None, crate::now_ms())
            }),
            RelayKind::Manual => crate::store::switchable_engines(&self.engines, &task.engine).iter().any(|e| e.id == preview.to.engine),
        };
        if !usable {
            return Err(RelayRefusal::Unavailable(tr_format!(
                "{} is no longer available or has no quota left. Nothing was started.",
                "{} n’est plus disponible ou n’a plus de quota. Rien n’a démarré.",
                preview.to.label()
            )));
        }
        let choice = (preview.kind == RelayKind::Manual).then(|| self.engine_choice.get(task_id).cloned()).flatten();
        let new = NewTask {
            repo: (!crate::derive::is_loose(task_id, &task.repo)).then(|| task.repo.clone()),
            engine: preview.to.engine.clone(),
            placement: self.meta.get(task_id).and_then(|m| m.placement),
            mode: preview.mode,
            consigne: summary.to_string(),
            model: choice.as_ref().and_then(|c| c.model.clone()),
            effort: choice.as_ref().and_then(|c| c.effort.clone()),
            fast: choice.as_ref().and_then(|c| c.fast.clone()),
            account: preview.to.account.clone(),
            ..Default::default()
        };
        // Le nouveau fil remplace la proposition : la session d'origine ne relaiera rien seule.
        let offer = self.quota_offers.remove(task_id);
        if offer.is_some() {
            self.touch_relay(task_id);
        }
        self.relay_threads.insert(task_id.to_string());
        self.changed(cx);
        let generation = self.rt.generation;
        let (_, started) = self.begin_task(new, cx);
        let source = task_id.to_string();
        Ok(cx.spawn(async move |this, cx| {
            let id = started.await;
            let _ = this.update(cx, |s, cx| {
                s.relay_threads.remove(&source);
                // Refusé : la proposition revient (à relire), sauf si la connexion ou l'offre a changé.
                if id.is_none()
                    && generation == s.rt.generation
                    && !s.quota_offers.contains_key(&source)
                    && let Some(offer) = offer
                {
                    s.keep_offer(&source, offer, cx);
                }
                s.changed(cx);
            });
            id
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    fn entry(seq: i64, role: Role, text: &str) -> Entry {
        Entry { v: 1, seq, ts_ms: seq, turn: Some(seq), role, message: None, content: vec![Block::text(text)], origin: None }
    }

    #[test]
    fn un_seul_echange_trop_long_est_coupe_et_signale() {
        let long = "é".repeat(SUMMARY_MAX_BYTES);
        let (text, omitted) = summarize(&[entry(1, Role::User, "court"), entry(2, Role::Assistant, &long)], true);
        assert!(text.len() <= SUMMARY_MAX_BYTES && text.ends_with('…'), "{}", text.len());
        assert!(!text.contains("court"));
        assert_eq!(omitted, [Omission::SummaryTruncated { dropped: 2 }]);
    }

    #[test]
    fn fil_non_relu_et_textes_fr() {
        assert_eq!(summarize(&[], false), (String::new(), vec![Omission::HistoryUnread]));
        with_language(Language::French, || {
            let (text, omitted) = summarize(&[entry(1, Role::User, "Bonjour"), entry(2, Role::System, "ignoré")], true);
            assert_eq!(text, "Contexte repris d’une session précédente (résumé préparé par Inser) :\n— Toi : Bonjour");
            assert!(omitted.is_empty());
            assert!(Omission::EngineMemoryUnknown.text().starts_with("Mémoire du moteur inconnue."));
        });
    }

    #[test]
    fn extrait_et_compte_masque() {
        assert_eq!(excerpt("  a\n\n b  "), "a b");
        assert_eq!(excerpt(&"x".repeat(200)).chars().count(), EXCERPT_CHARS + 1);
        assert_eq!(mask_account("jane@example.org"), "j•••@example.org");
        assert_eq!(mask_account("@x"), "@x");
    }
}
