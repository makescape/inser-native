//! File d'attente des messages d'une session (port de `compose/queue.ts`, AC-3.2, AC-3.3).
//! termorcharness refuse un envoi pendant un tour (« la tâche travaille déjà ») : pendant un tour,
//! Entrée met le message ici, et il part seul, un par tour, quand la tâche est libre et sans
//! carte. Un Stop ou un échec suspend la file : continuer est alors le choix de l'utilisateur.
//!
//! Chaque message passe par ici, un envoi direct compris : écrit dans le stockage local avant
//! l'appel, il y reste jusqu'à la réponse du harness. Son identifiant est sa clé d'idempotence
//! (`idempotencyKey`). Une réponse perdue le rend « incertain » : il n'est jamais renvoyé seul. Il
//! est livré si le journal de la tâche porte sa clé (`turn.queued_by_user`,
//! `idempotencyKeyDigest` = sha256 de la clé), absent si une lecture faite sur une tâche libre ne
//! la porte pas ; sinon il reste incertain. Pur.

use inser_core::i18n::tr;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::drafts::DraftFile;
use crate::harness::{JournalEvent, MessageOrigin, PermissionMode, TaskState};
use crate::thread::notices::user_stop_error;

/// `Waiting` : attend son tour ; `Flying` : envoyé, sans réponse encore ; `Uncertain` : réponse
/// perdue, peut-être admis ; `Absent` : le journal prouve qu'il n'a pas été admis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueState {
    Waiting,
    Flying,
    Uncertain,
    Absent,
    /// La ligne est réservée au guidage. Aucun envoi ordinaire, même après
    /// relance. La clé de message ne prouve rien pour ce RPC sans clé.
    Guiding { turn: u32, attempt: u64 },
}

/// Référence de la correction et limites de sa consigne privée dans le message.
/// Aucune permission ne survit à la fermeture de l'application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedCorrection {
    pub id: String,
    pub profile: String,
    pub source: String,
    pub edited_bytes: Option<usize>,
    /// Retrait demandé pour refaire la préparation. L'original reste sur disque
    /// jusqu'au remplacement atomique sous sa clé après une nouvelle confirmation.
    #[serde(skip)]
    pub revising: bool,
}

/// Seul le compositeur connaît la séparation entre texte libre et pièces vérifiées.
/// L’édition ne doit jamais la deviner en découpant une consigne écrite à la main.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedDraft {
    pub(crate) profile: String,
    pub(crate) destination: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_model: Option<String>,
    pub(crate) text_len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pieces: Option<serde_json::Value>,
    pub(crate) seal: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    /// État local de l’éditeur. Les pièces jointes restent dans `files`, en un seul exemplaire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Box<QueuedDraft>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<QueuedCorrection>,
    /// Empreintes ordonnées des lignes générées, uniquement pour reprendre une
    /// consigne retouchée. Indépendantes du marqueur et du droit de départ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub correction_intro: Vec<String>,
    /// Identifiant et clé d'idempotence (1 à 256 octets).
    pub id: String,
    pub task_id: String,
    /// Destination Bash identifiée. Les anciennes entrées restent à vérifier.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bash: bool,
    /// La conversation affichée au dépôt dans la file. Un retour à un message
    /// impose de relire les entrées préparées sur la révision précédente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_revision: Option<u64>,
    pub text: String,
    #[serde(default)]
    pub files: Vec<DraftFile>,
    /// Le mode choisi dans le compositeur à l'écriture (`None` : celui de la tâche).
    #[serde(default)]
    pub mode: Option<PermissionMode>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Le mode rapide du modèle (`FastTier.id`) ; absent d'un message écrit avant lui.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    /// Le moteur pour lequel `model`, `effort` et `fast` ont été choisis (celui que montrait le
    /// compositeur) ; absent d'un message écrit avant lui. Ce n'est pas le moteur du message :
    /// celui-ci se décide à son envoi (`AgentsStore::engine_choice`, voir `store::engine`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Rang dans la file : le plus petit part le premier.
    pub at: f64,
    pub state: QueueState,
    /// Heure du dernier envoi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<i64>,
    /// Pourquoi il attend encore (refus) ou reste incertain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Ce que la dernière vérification au journal n'a pu trancher (lecture coupée, journal
    /// injoignable), gardé à part de `reason` : le motif d'un refus reste lisible (US51).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Écrit après un Stop, ou explicitement repris pendant sa réponse : la suspension
    /// de ce Stop ne le retient pas. Un autre échec le suspend toujours.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after_stop: bool,
    /// Relais de quota : la destination que l'utilisateur a confirmée. Le message ne part que
    /// là, même relu après un redémarrage ; sinon la file se suspend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_to: Option<Destination>,
    /// US90 · le client MCP qui a écrit ce message, renvoyé avec lui à l'hôte qui l'annonce,
    /// même relu après un redémarrage. Absent d'un message écrit par l'utilisateur ou avant US90 ;
    /// « Modifier » le rend au brouillon, d'où il repart sans origine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    /// Écrit dans la fenêtre, où une personne répond aux cartes : son tour le dit au harness
    /// (`TurnFields::attended`). Absent : écrit par un client MCP (US43), ou gardé par une file
    /// d'avant ce champ ; il part alors sans le dire, et le harness garde la carte de Docker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attended: bool,
}

/// Un moteur et son compte, confirmés par l'utilisateur pour un message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub engine: String,
    /// `None` : le login du CLI de ce moteur (Bash).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Ce que disait le bouton (« Claude Code · personal »).
    #[serde(default)]
    pub label: String,
}

/// Un message à mettre en file (sans rang ni état).
#[derive(Debug, Clone, PartialEq)]
pub struct NewMessage {
    pub bash: bool,
    pub id: String,
    pub task_id: String,
    pub text: String,
    pub files: Vec<DraftFile>,
    pub mode: Option<PermissionMode>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: Option<String>,
    /// Le moteur du choix de modèle (voir `QueuedMessage::engine`).
    pub engine: Option<String>,
    /// Écrit après un Stop, la file suspendue par lui (voir `QueuedMessage::after_stop`).
    pub after_stop: bool,
    /// Voir `QueuedMessage::confirmed_to`.
    pub confirmed_to: Option<Destination>,
    /// Voir `QueuedMessage::origin`.
    pub origin: Option<MessageOrigin>,
    /// Voir `QueuedMessage::attended`.
    pub attended: bool,
}

/// Pourquoi la file ne part plus seule : Stop de l'utilisateur (ou archivage), échec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hold {
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionQueue {
    /// Dans l'ordre de départ.
    pub items: Vec<QueuedMessage>,
    pub hold: Option<Hold>,
    /// « Envoyer maintenant » : ce message passe devant la suspension, dès que la tâche est libre.
    pub urgent: Option<String>,
    /// Échap sur un nouvel envoi pendant la réponse au Stop précédent. Seule la
    /// suspension est persistée. Après une coupure, la reprise reste explicite.
    pub stop_on_admission: Option<String>,
    /// Pause voulue d'un relais (US51) : rien ne part seul. La marque de l'aperçu qui l'a posée, que
    /// son « Annuler » lève ; [`KEPT_PAUSE`] après une confirmation ou une relecture. Persistée
    /// avec la suspension (`Holds`).
    pub relay_pause: Option<u64>,
    /// Le message dont le tour, en échec, a posé la suspension « échec » (`Step::Hold`) ; seul cet
    /// échec, celui d'un quota traité, peut devenir la pause d'un relais (US51). En mémoire seulement.
    pub failed_by: Option<String>,
}

impl SessionQueue {
    pub fn guiding(&self) -> bool {
        self.items.iter().any(|m| matches!(m.state, QueueState::Guiding { .. }))
    }
}

/// La pause d'un relais qu'aucun aperçu ne peut plus lever seul (voir `SessionQueue::relay_pause`).
pub const KEPT_PAUSE: u64 = 0;

static PAUSES: AtomicU64 = AtomicU64::new(KEPT_PAUSE);

/// Une marque de pause propre à un aperçu (jamais [`KEPT_PAUSE`]).
pub fn new_pause() -> u64 {
    PAUSES.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn empty_queue() -> SessionQueue {
    SessionQueue::default()
}

/// Ce que la file sait de la tâche.
#[derive(Debug, Clone, PartialEq)]
pub struct RunView {
    pub state: TaskState,
    pub error: Option<String>,
    pub cards: bool,
}

/// Ce que fait la file maintenant.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Step {
    Send(QueuedMessage),
    Hold,
    Wait,
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Une nouvelle clé : unique sur la machine, sans rien dire du message.
pub fn new_message_id(now_ms: i64) -> String {
    let n = (COUNTER.fetch_add(1, Ordering::SeqCst) + 1) % 1_000_000;
    let random: u128 = rand::random();
    format!("msg-{}-{}-{:032x}", radix36(now_ms.max(0) as u64), radix36(u64::from(n)), random)
}

fn radix36(mut n: u64) -> String {
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(D[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn busy(state: TaskState) -> bool {
    matches!(state, TaskState::Starting | TaskState::Running)
}

/// Suspendue : Stop, échec, pause d'un relais, ou un message dont le sort n'est pas sûr.
pub fn held(q: &SessionQueue) -> bool {
    q.hold.is_some() || q.relay_pause.is_some()
        || q.items.iter().any(|m| matches!(m.state, QueueState::Uncertain | QueueState::Absent | QueueState::Guiding { .. }))
}

pub fn waiting_count(q: Option<&SessionQueue>) -> usize {
    q.map_or(0, |q| q.items.iter().filter(|m| m.state == QueueState::Waiting).count())
}

/// Le prochain pas. Rien ne part pendant un tour, avec une carte ouverte, ou avec un message en
/// vol. `user` : l'utilisateur le demande (« Reprendre », envoi direct), ce qui passe une
/// suspension et rouvre une tâche fermée ou en échec. Un message `urgent` passe la suspension.
/// Une tâche libre dont le dernier tour a échoué suspend la file au lieu d'envoyer.
pub fn next_step(q: Option<&SessionQueue>, run: &RunView, user: bool) -> Step {
    let Some(q) = q else { return Step::Wait };
    if run.cards || busy(run.state) || q.items.iter().any(|m| matches!(m.state, QueueState::Flying | QueueState::Guiding { .. })) {
        return Step::Wait;
    }
    if let Some(urgent) =
        q.urgent.as_ref().and_then(|u| q.items.iter().find(|m| &m.id == u && m.state == QueueState::Waiting))
    {
        // « Envoyer maintenant » a pu attendre la fin d'un tour encore occupé.
        // Si sa règle a expiré entre-temps, attendre un nouveau geste.
        if !user && run.error.as_deref() == Some(SCHEDULED_TIME_LIMIT_ERROR) {
            return if q.hold == Some(Hold::Failed) { Step::Wait } else { Step::Hold };
        }
        return Step::Send(urgent.clone());
    }
    let Some(next) = q.items.iter().find(|m| m.state == QueueState::Waiting) else { return Step::Wait };
    if user {
        return Step::Send(next.clone());
    }
    // La pause d'un relais : seuls un geste de l'utilisateur et le relais prioritaire passent. Un
    // tour qui finit en échec pendant elle s'enregistre à part (`AgentsStore::hold_paused_failure`).
    if q.relay_pause.is_some() {
        return Step::Wait;
    }
    if q.hold == Some(Hold::Failed) || q.items.iter().any(|m| matches!(m.state, QueueState::Uncertain | QueueState::Absent)) {
        return Step::Wait;
    }
    // Un Stop sur file vide n'a rien suspendu. Sinon, seuls les messages écrits depuis ce
    // Stop peuvent partir, en laissant les précédents attendre « Reprendre ».
    let after_stop = |m: &QueuedMessage| m.after_stop || q.stop_on_admission.as_ref() == Some(&m.id);
    let next = if q.hold == Some(Hold::Stopped) {
        let Some(after) = q.items.iter().find(|m| m.state == QueueState::Waiting && after_stop(m)) else { return Step::Wait };
        after
    } else {
        next
    };
    // Un vrai échec peut arriver en même temps que l'arrêt. Dans le doute, suspendre.
    if run.state == TaskState::Failed
        || (run.state == TaskState::Idle && run.error.as_deref().is_some_and(|e| !after_stop(next) || !user_stop_error(e)))
    {
        return Step::Hold;
    }
    if run.state == TaskState::Idle { Step::Send(next.clone()) } else { Step::Wait }
}

/// Un message écrit maintenant attend derrière les autres (tour en cours, ou file qui part
/// seule) ; sinon il part tout de suite, devant.
pub fn goes_to_queue(q: Option<&SessionQueue>, state: TaskState) -> bool {
    if busy(state) {
        return true;
    }
    state == TaskState::Idle && q.is_some_and(|q| q.items.iter().any(|m| m.state == QueueState::Waiting) && !held(q))
}

fn first(q: &SessionQueue) -> f64 {
    q.items.iter().map(|m| m.at).reduce(f64::min).unwrap_or(0.0)
}

fn last(q: &SessionQueue) -> f64 {
    q.items.iter().map(|m| m.at).reduce(f64::max).unwrap_or(0.0)
}

fn ordered(mut items: Vec<QueuedMessage>) -> Vec<QueuedMessage> {
    items.sort_by(|a, b| a.at.total_cmp(&b.at));
    items
}

fn patch(q: &SessionQueue, id: &str, change: impl Fn(&mut QueuedMessage)) -> SessionQueue {
    let items = q
        .items
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if m.id == id {
                change(&mut m);
            }
            m
        })
        .collect();
    SessionQueue { items, ..q.clone() }
}

/// Ajoute `message` à la fin, ou devant et urgent (`now`).
pub fn enqueue(q: &SessionQueue, message: NewMessage, now: bool) -> SessionQueue {
    let at = if now { first(q) - 1.0 } else { last(q) + 1.0 };
    let id = message.id.clone();
    let mut items = q.items.clone();
    items.push(QueuedMessage {
        draft: None,
        correction: None,
        correction_intro: Vec::new(),
        bash: message.bash,
        conversation_revision: None,
        id: message.id,
        task_id: message.task_id,
        text: message.text,
        files: message.files,
        mode: message.mode,
        model: message.model,
        effort: message.effort,
        fast: message.fast,
        engine: message.engine,
        at,
        state: QueueState::Waiting,
        sent_at: None,
        reason: None,
        check: None,
        after_stop: message.after_stop,
        confirmed_to: message.confirmed_to,
        origin: message.origin,
        attended: message.attended,
    });
    SessionQueue {
        items: ordered(items),
        hold: q.hold,
        urgent: if now { Some(id) } else { q.urgent.clone() },
        stop_on_admission: q.stop_on_admission.clone(),
        relay_pause: q.relay_pause,
        failed_by: q.failed_by.clone(),
    }
}

/// Le message part : en vol jusqu'à la réponse.
pub fn flying(q: &SessionQueue, id: &str, now: i64) -> SessionQueue {
    let mut next = patch(q, id, |m| {
        m.state = QueueState::Flying;
        m.sent_at = Some(now);
        m.reason = None;
        m.check = None;
    });
    if next.urgent.as_deref() == Some(id) {
        next.urgent = None;
    }
    if next.stop_on_admission.as_deref() == Some(id) {
        next.stop_on_admission = None;
    }
    // Le relais part sans rien laisser en attente : sa pause n'a plus rien à retenir (US51).
    let relay = next.items.iter().any(|m| m.id == id && m.confirmed_to.is_some());
    if relay && !next.items.iter().any(|m| m.state == QueueState::Waiting) {
        next.relay_pause = None;
    }
    next
}

/// Admis par le harness : il quitte la file.
pub fn delivered(q: &SessionQueue, id: &str) -> SessionQueue {
    SessionQueue {
        items: q.items.iter().filter(|m| m.id != id).cloned().collect(),
        hold: q.hold,
        urgent: q.urgent.clone().filter(|u| u != id),
        stop_on_admission: q.stop_on_admission.clone().filter(|u| u != id),
        relay_pause: q.relay_pause,
        failed_by: q.failed_by.clone(),
    }
}

/// Retiré de la file (« Supprimer ») : comme [`delivered`].
pub fn removed(q: &SessionQueue, id: &str) -> SessionQueue {
    delivered(q, id)
}

/// Refusé sans être admis : il attend de nouveau à sa place. Un refus pour tâche occupée attend
/// la fin du tour ; un autre suspend la file, sa raison dite.
pub fn refused(q: &SessionQueue, id: &str, reason: &str, occupied: bool) -> SessionQueue {
    let mut next = patch(q, id, |m| {
        m.state = QueueState::Waiting;
        m.reason = (!occupied).then(|| reason.to_string());
        m.check = None;
    });
    if !occupied {
        next.hold = Some(Hold::Failed);
    }
    next
}

/// La réponse est perdue : peut-être admis.
pub fn uncertain(q: &SessionQueue, id: &str, reason: &str) -> SessionQueue {
    patch(q, id, |m| {
        m.state = QueueState::Uncertain;
        m.reason = Some(reason.to_string());
    })
}

/// Verdict d'une vérification : `Some(true)` livré, `Some(false)` absent, `None` rien de sûr.
/// `check` dit pourquoi rien n'est sûr ; il ne remplace jamais le motif d'un refus (`reason`).
pub fn settled(q: &SessionQueue, id: &str, found: Option<bool>, check: Option<&str>) -> SessionQueue {
    match found {
        Some(true) => delivered(q, id),
        Some(false) => patch(q, id, |m| {
            m.state = QueueState::Absent;
            m.check = None;
        }),
        None => match check {
            Some(r) => patch(q, id, |m| m.check = Some(r.to_string())),
            None => q.clone(),
        },
    }
}

/// « Renvoyer » (incertain ou absent), sous la même clé : le harness n'admet jamais deux fois.
pub fn resend(q: &SessionQueue, id: &str) -> SessionQueue {
    let at = first(q) - 1.0;
    let next = patch(q, id, |m| {
        m.state = QueueState::Waiting;
        m.at = at;
        m.reason = None;
        m.check = None;
    });
    SessionQueue { items: ordered(next.items), urgent: Some(id.to_string()), stop_on_admission: None, ..next }
}

/// « Envoyer maintenant » : devant, et passe la suspension dès que la tâche est libre.
pub fn send_now(q: &SessionQueue, id: &str) -> SessionQueue {
    match q.items.iter().find(|m| m.id == id) {
        Some(m) if m.state != QueueState::Flying && !q.guiding() => resend(q, id),
        _ => q.clone(),
    }
}

/// Monte d'un cran (échange avec le précédent).
pub fn move_up(q: &SessionQueue, id: &str) -> SessionQueue {
    let mut items = ordered(q.items.clone());
    let Some(i) = items.iter().position(|m| m.id == id).filter(|i| *i > 0) else { return q.clone() };
    let (a_at, b_at) = (items[i - 1].at, items[i].at);
    items.swap(i - 1, i);
    items[i - 1].at = a_at;
    items[i].at = b_at;
    SessionQueue { items, ..q.clone() }
}

/// Suspend la file (seulement si un message y attend).
pub fn with_hold(q: &SessionQueue, hold: Hold) -> SessionQueue {
    if waiting_count(Some(q)) == 0 {
        return q.clone();
    }
    // Une nouvelle suspension retient tout ce qui attend, écrit après un Stop précédent compris.
    let items = q.items.iter().map(|m| QueuedMessage { after_stop: false, ..m.clone() }).collect();
    SessionQueue { items, hold: Some(hold), stop_on_admission: None, ..q.clone() }
}

/// Relue au démarrage : un message en vol quand la fenêtre s'est fermée est incertain.
pub fn restored(q: &SessionQueue) -> SessionQueue {
    let mut hold = q.hold;
    let items = ordered(q.items.clone())
        .into_iter()
        .map(|mut m| {
            if m.state == QueueState::Flying {
                m.state = QueueState::Uncertain;
                m.reason = Some(tr("The window closed while sending", "la fenêtre s'est fermée pendant l'envoi").into());
            } else if matches!(m.state, QueueState::Guiding { .. }) && m.sent_at.is_none() {
                // La fenêtre a fermé pendant la lecture du tour, avant tout appel de guidage.
                hold = Some(Hold::Failed);
                m.state = QueueState::Waiting;
                m.reason = Some(tr("The turn check was interrupted. Review the queue before resuming.",
                    "La vérification du tour a été interrompue. Relis la file avant de la reprendre.").into());
            }
            m
        })
        .collect();
    SessionQueue { items, hold, ..q.clone() }
}

/// Un refus pour tâche occupée (session.rs : rien n'est écrit au journal), changement de moteur
/// compris (« l’agent travaille encore : attends la fin du tour pour changer de moteur ») : le
/// message attend la fin de ce tour, et le moteur choisi reste pour lui.
pub fn occupied_refusal(error: &str) -> bool {
    error.contains("travaille déjà") || error.contains("tour est déjà en cours") || error.contains("travaille encore")
}

/// La clé a déjà servi pour une autre demande : elle a donc été admise.
pub fn key_conflict(error: &str) -> bool {
    // `clé d.idempotence` : apostrophe droite ou typographique.
    ["clé d'idempotence a déjà servi", "clé d’idempotence a déjà servi"].iter().any(|p| error.contains(p))
}

/// sha256 hexadécimal de la clé, tel que le journal le garde (`idempotencyKeyDigest`).
pub fn key_digest(id: &str) -> String {
    sha256(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// La preuve d'admission dans les `turn.queued_by_user` d'une tâche (le plus récent d'abord) :
/// `Some(true)` si l'un porte `digest`, `Some(false)` si la lecture est complète et n'en porte
/// aucun, `None` sinon (lecture coupée à `limit`, charge tronquée sans preuve positive : ce
/// qu'elle porte d'une autre empreinte ne dit pas que la sienne en est absente).
pub fn proof_of(events: &[JournalEvent], digest: &str, limit: usize) -> Option<bool> {
    let mut unsure = events.len() >= limit;
    for e in events {
        if e.kind != "turn.queued_by_user" {
            continue;
        }
        if e.payload.get("idempotencyKeyDigest").and_then(Value::as_str) == Some(digest) {
            return Some(true);
        }
        if let Some(cut) = e.payload.get("truncated").and_then(Value::as_str) {
            if cut.contains(&format!("\"idempotencyKeyDigest\":\"{digest}\"")) {
                return Some(true);
            }
            unsure = true;
        }
    }
    if unsure { None } else { Some(false) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T: &str = "desk-1700000000000-a";

    fn message(id: &str) -> NewMessage {
        NewMessage {
            bash: false,
            id: id.into(),
            task_id: T.into(),
            text: id.into(),
            files: vec![],
            mode: None,
            model: None,
            effort: None,
            fast: None,
            engine: None,
            after_stop: false,
            confirmed_to: None,
            origin: None,
            attended: false,
        }
    }

    fn run(state: TaskState, error: Option<&str>, cards: bool) -> RunView {
        RunView { state, error: error.map(str::to_string), cards }
    }

    fn idle() -> RunView {
        run(TaskState::Idle, None, false)
    }

    fn running() -> RunView {
        run(TaskState::Running, None, false)
    }

    fn ids(q: &SessionQueue) -> Vec<&str> {
        q.items.iter().map(|m| m.id.as_str()).collect()
    }

    fn step(q: &SessionQueue, run: &RunView, user: bool) -> String {
        match next_step(Some(q), run, user) {
            Step::Send(m) => m.id,
            Step::Hold => "hold".into(),
            Step::Wait => "wait".into(),
        }
    }

    fn enq(q: &SessionQueue, id: &str) -> SessionQueue {
        enqueue(q, message(id), false)
    }

    // « une clé par message, de 1 à 256 octets, jamais la même »
    #[test]
    fn one_key_per_message() {
        let a = new_message_id(1);
        let b = new_message_id(1);
        assert_ne!(a, b);
        assert!(a.len() <= 256);
    }

    // « AC-3.2 : pendant un tour, le message attend ; il part seul, un par tour, sur une tâche libre et sans carte »
    #[test]
    fn waits_during_turn() {
        let mut q = enq(&enq(&empty_queue(), "a"), "b");
        assert!(goes_to_queue(Some(&q), TaskState::Running));
        assert_eq!(step(&q, &running(), false), "wait");
        assert_eq!(step(&q, &run(TaskState::Idle, None, true), false), "wait");
        assert_eq!(step(&q, &idle(), false), "a");
        q = flying(&q, "a", 1);
        assert_eq!(step(&q, &idle(), false), "wait");
        q = delivered(&q, "a");
        assert_eq!(ids(&q), ["b"]);
        assert_eq!(step(&q, &idle(), false), "b");
    }

    // « AC-3.2 : monter, envoyer maintenant »
    #[test]
    fn move_up_and_send_now() {
        let mut q = enq(&enq(&enq(&empty_queue(), "a"), "b"), "c");
        q = move_up(&q, "c");
        assert_eq!(ids(&q), ["a", "c", "b"]);
        assert_eq!(move_up(&q, "a"), q);
        q = send_now(&with_hold(&q, Hold::Stopped), "b");
        assert_eq!(ids(&q), ["b", "a", "c"]);
        assert_eq!(step(&q, &running(), false), "wait");
        assert_eq!(step(&q, &idle(), false), "b");
        assert_eq!(flying(&q, "b", 2).urgent, None);
    }

    // « AC-3.3 : Stop ou échec suspendent la file ; « Reprendre » (l'utilisateur) la relance »
    #[test]
    fn stop_or_failure_holds() {
        let mut q = enq(&empty_queue(), "a");
        assert_eq!(step(&q, &run(TaskState::Failed, Some("boom"), false), false), "hold");
        assert_eq!(step(&q, &run(TaskState::Idle, Some("arrêté"), false), false), "hold");
        q = with_hold(&q, Hold::Stopped);
        assert!(held(&q));
        assert_eq!(step(&q, &idle(), false), "wait");
        assert_eq!(step(&q, &idle(), true), "a");
        let closed = run(TaskState::Closed, None, false);
        assert_eq!(step(&enq(&empty_queue(), "a"), &closed, false), "wait");
        assert_eq!(step(&enq(&empty_queue(), "a"), &closed, true), "a");
        assert_eq!(with_hold(&empty_queue(), Hold::Failed).hold, None);
    }

    // « un envoi direct part devant quand la file ne part pas seule »
    #[test]
    fn direct_send_goes_first() {
        let q = enq(&empty_queue(), "a");
        assert!(!goes_to_queue(None, TaskState::Idle));
        assert!(goes_to_queue(Some(&q), TaskState::Idle));
        assert!(!goes_to_queue(Some(&with_hold(&q, Hold::Failed)), TaskState::Idle));
        assert!(!goes_to_queue(Some(&q), TaskState::Closed));
        let now = enqueue(&with_hold(&q, Hold::Failed), message("b"), true);
        assert_eq!(ids(&now), ["b", "a"]);
        assert_eq!(step(&now, &idle(), false), "b");
    }

    // « AC-3.3 : un refus remet le message à sa place ; une tâche occupée ne suspend rien »
    #[test]
    fn refusal_puts_back() {
        let mut q = flying(&enq(&empty_queue(), "a"), "a", 1);
        let busy = refused(&q, "a", "la tâche travaille déjà", true);
        assert_eq!(busy.items[0].state, QueueState::Waiting);
        assert_eq!(busy.hold, None);
        q = refused(&q, "a", "modèle inconnu", false);
        assert_eq!(q.hold, Some(Hold::Failed));
        assert_eq!(q.items[0].reason.as_deref(), Some("modèle inconnu"));
        assert!(occupied_refusal("la tâche travaille déjà"));
        assert!(key_conflict("la clé d’idempotence a déjà servi pour une autre demande"));
    }

    // « AC-3.3 : un message incertain n'est jamais renvoyé seul et retient ce qui le suit »
    #[test]
    fn uncertain_holds_followers() {
        let mut q = enq(&enq(&empty_queue(), "a"), "b");
        q = uncertain(&flying(&q, "a", 1), "a", "connexion perdue");
        assert_eq!(step(&q, &idle(), false), "wait");
        let s = settled(&q, "a", None, Some("journal illisible"));
        // US51 : le diagnostic de la vérification se garde à part ; la cause reste lisible.
        assert_eq!((s.items[0].state, s.items[0].reason.as_deref()), (QueueState::Uncertain, Some("connexion perdue")));
        assert_eq!(s.items[0].check.as_deref(), Some("journal illisible"));
        assert_eq!(ids(&settled(&q, "a", Some(true), None)), ["b"]);
        let absent = settled(&q, "a", Some(false), None);
        assert_eq!(absent.items[0].state, QueueState::Absent);
        assert_eq!(step(&absent, &idle(), false), "wait");
        let again = resend(&absent, "a");
        assert_eq!((again.items[0].id.as_str(), again.items[0].state), ("a", QueueState::Waiting));
        assert_eq!(step(&again, &idle(), false), "a");
    }

    // « AC-3.3 : un message en vol quand la fenêtre s'est fermée revient incertain »
    #[test]
    fn flying_restored_uncertain() {
        let q = restored(&flying(&enq(&empty_queue(), "a"), "a", 1));
        assert_eq!(q.items[0].state, QueueState::Uncertain);
    }

    fn queued(digest: Value, seq: i64) -> JournalEvent {
        JournalEvent {
            seq,
            ts_ms: 0,
            task_id: T.into(),
            turn: None,
            kind: "turn.queued_by_user".into(),
            payload: json!({ "idempotencyKeyDigest": digest, "requestDigest": "r", "consigne": "x", "attachments": [] })
                .as_object()
                .cloned()
                .unwrap_or_default(),
        }
    }

    // « la preuve au journal : la clé, absente d'une lecture complète, ou rien de sûr »
    #[test]
    fn journal_proof() {
        let digest = key_digest("msg-1");
        assert_eq!(key_digest("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(key_digest(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(proof_of(&[queued(json!("autre"), 1), queued(json!(digest), 2)], &digest, 50), Some(true));
        assert_eq!(proof_of(&[queued(json!("autre"), 1)], &digest, 50), Some(false));
        assert_eq!(proof_of(&[queued(json!("autre"), 1)], &digest, 1), None);
        let cut = |text: String| {
            let mut e = queued(Value::Null, 1);
            e.payload = json!({ "truncated": text }).as_object().cloned().unwrap_or_default();
            e
        };
        assert_eq!(proof_of(&[cut(format!("{{\"consigne\":\"…\",\"idempotencyKeyDigest\":\"{digest}\""))], &digest, 50), Some(true));
        assert_eq!(proof_of(&[cut("{\"consigne\":\"très long…".into())], &digest, 50), None);
        // US51 (R51-R03 nº 9) : une autre empreinte valide dans un objet imbriqué, la vraie valeur
        // coupée. Rien ne prouve l'absence : le renvoi reste interdit.
        let other = key_digest("autre");
        let nested = format!("{{\"x\":{{\"idempotencyKeyDigest\":\"{other}\"}},\"idempotencyKeyDig");
        assert_eq!(proof_of(&[cut(nested)], &digest, 50), None);
        assert_eq!(proof_of(&[cut(format!("{{\"idempotencyKeyDigest\":\"{other}\"}}"))], &digest, 50), None);
    }

    // US51 : la pause d'un relais retient la file, même à la fin d'un tour, sur une file vidée
    // puis remplie ; un geste de l'utilisateur et le relais prioritaire passent. Le relais parti
    // sans rien laisser en attente la lève ; un autre message en attente la garde.
    #[test]
    fn la_pause_d_un_relais_retient_la_file() {
        let paused = |q: &SessionQueue| SessionQueue { relay_pause: Some(new_pause()), ..q.clone() };
        let q = paused(&enq(&enq(&empty_queue(), "b"), "c"));
        assert!(held(&q));
        assert_eq!(step(&q, &idle(), false), "wait");
        assert_eq!(step(&q, &idle(), true), "b");
        let refilled = enq(&removed(&removed(&q, "b"), "c"), "b2");
        assert_eq!(step(&refilled, &idle(), false), "wait");
        let to = Destination { engine: "codex".into(), account: None, label: "Codex".into() };
        let relay = enqueue(&q, NewMessage { confirmed_to: Some(to.clone()), ..message("relais") }, true);
        assert_eq!(step(&relay, &idle(), false), "relais");
        assert!(flying(&relay, "relais", 1).relay_pause.is_some(), "b et c attendent encore");
        let alone = enqueue(&paused(&empty_queue()), NewMessage { confirmed_to: Some(to), ..message("relais") }, true);
        assert_eq!(flying(&alone, "relais", 1).relay_pause, None);
        assert_ne!(new_pause(), KEPT_PAUSE);
    }

    // US51 : le motif d'un refus survit à une vérification qui ne tranche pas ; le diagnostic se
    // garde à part.
    #[test]
    fn le_motif_d_un_refus_reste_lisible() {
        let relay = enq(&empty_queue(), "relais");
        let unsure = uncertain(&relay, "relais", "refus du moteur");
        let cut = settled(&unsure, "relais", None, Some("journal tronqué"));
        assert_eq!((cut.items[0].reason.as_deref(), cut.items[0].check.as_deref()), (Some("refus du moteur"), Some("journal tronqué")));
        let absent = settled(&cut, "relais", Some(false), None);
        assert_eq!((absent.items[0].state, absent.items[0].reason.as_deref(), absent.items[0].check.as_deref()), (QueueState::Absent, Some("refus du moteur"), None));
    }

    // « un message écrit après un Stop part, la tâche libre ; ceux d'avant attendent « Reprendre » »
    #[test]
    fn ecrit_apres_un_stop_part_quand_meme() {
        let before = enq(&empty_queue(), "avant");
        let held = with_hold(&before, Hold::Stopped);
        let after = enqueue(&held, NewMessage { after_stop: true, ..message("après") }, false);
        assert_eq!(next_step(Some(&after), &run(TaskState::Running, None, false), false), Step::Wait);
        assert!(matches!(next_step(Some(&after), &idle(), false), Step::Send(m) if m.id == "après"));
        let sent = delivered(&flying(&after, "après", 1), "après");
        assert_eq!(next_step(Some(&sent), &idle(), false), Step::Wait, "le message d'avant le Stop reste suspendu");
        // Un nouveau Stop retient tout, ce qui avait été écrit après le précédent compris.
        let again = with_hold(&after, Hold::Stopped);
        assert!(again.items.iter().all(|m| !m.after_stop));
        assert_eq!(next_step(Some(&again), &idle(), false), Step::Wait);
        // Jamais après un échec ni à côté d'un message incertain.
        let failed = SessionQueue { hold: Some(Hold::Failed), ..after.clone() };
        assert_eq!(next_step(Some(&failed), &idle(), false), Step::Wait);
        let unsure = uncertain(&flying(&after, "avant", 1), "avant", "perdu");
        assert_eq!(next_step(Some(&unsure), &idle(), false), Step::Wait);
        // Absent du JSON tant qu'il est faux (stockage d'avant ce champ relu tel quel).
        assert!(serde_json::to_value(&before.items[0]).unwrap().get("afterStop").is_none());
        assert_eq!(serde_json::to_value(&after.items[1]).unwrap()["afterStop"], true);
    }

    #[test]
    fn seul_un_arret_volontaire_libere_les_messages_suivants() {
        let stop = "turn stopped before its end: stopped by the user";
        let stopped = run(TaskState::Idle, Some(stop), false);
        let before = enq(&empty_queue(), "avant");
        assert_eq!(next_step(Some(&before), &stopped, false), Step::Hold);
        for q in [empty_queue(), with_hold(&before, Hold::Stopped)] {
            let after = enqueue(&q, NewMessage { after_stop: true, ..message("après") }, false);
            assert!(matches!(next_step(Some(&after), &stopped, false), Step::Send(m) if m.id == "après"));
            for error in ["tour arrêté avant sa fin : délai dépassé", "turn stopped before its end: daemon shut down"] {
                assert_eq!(next_step(Some(&after), &run(TaskState::Idle, Some(error), false), false), Step::Hold);
            }
            assert_eq!(next_step(Some(&after), &run(TaskState::Failed, Some(stop), false), false), Step::Hold);
            assert_eq!(next_step(Some(&after), &run(TaskState::Closed, Some(stop), false), false), Step::Wait);
            assert_eq!(next_step(Some(&after), &run(TaskState::Idle, Some(stop), true), false), Step::Wait);
        }
    }

    #[test]
    fn duree_regle_retient_la_file_meme_si_une_priorite_attendait_la_fin() {
        let ended = run(TaskState::Idle, Some(inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR), false);
        let q = enq(&empty_queue(), "avant");
        let after = enqueue(&with_hold(&q, Hold::Stopped), NewMessage { after_stop: true, ..message("après") }, false);
        for queue in [q.clone(), after, send_now(&q, "avant")] {
            assert_eq!(step(&queue, &ended, false), "hold");
            assert_eq!(step(&with_hold(&queue, Hold::Failed), &ended, false), "wait");
            assert_eq!(step(&queue, &ended, true), "avant");
        }
        let urgent = send_now(&enq(&q, "après"), "après");
        assert_eq!(step(&urgent, &ended, true), "après");
        assert_eq!(step(&urgent, &idle(), false), "après");
    }

    #[test]
    fn queued_message_json_shape() {
        let q = enq(&empty_queue(), "a");
        let v = serde_json::to_value(&q.items[0]).unwrap();
        assert_eq!(v["taskId"], T);
        assert_eq!(v["state"], "waiting");
        let back: QueuedMessage = serde_json::from_value(v).unwrap();
        assert_eq!(back, q.items[0]);
    }

    // La destination confirmée d'un relais reste attachée au message : écrite, relue, rendue
    // incertaine puis renvoyée, refusée ou suspendue. Absente, elle n'apparaît pas au JSON.
    #[test]
    fn la_destination_confirmee_suit_le_message() {
        let to = Destination { engine: "claude".into(), account: Some("perso".into()), label: "Claude Code · personal".into() };
        let q = enqueue(&empty_queue(), NewMessage { confirmed_to: Some(to.clone()), ..message("relais") }, true);
        let v = serde_json::to_value(&q.items[0]).unwrap();
        assert_eq!(v["confirmedTo"], json!({"engine": "claude", "account": "perso", "label": "Claude Code · personal"}));
        let back: QueuedMessage = serde_json::from_value(v).unwrap();
        assert_eq!(back.confirmed_to.as_ref(), Some(&to));
        let restored = restored(&flying(&q, "relais", 1));
        assert_eq!(restored.items[0].state, QueueState::Uncertain);
        for after in [resend(&restored, "relais"), refused(&q, "relais", "non", false), with_hold(&q, Hold::Stopped)] {
            assert_eq!(after.items[0].confirmed_to.as_ref(), Some(&to));
        }
        assert!(serde_json::to_value(&enq(&empty_queue(), "a").items[0]).unwrap().get("confirmedTo").is_none());
        let old = json!({"id": "x", "taskId": T, "text": "x", "at": 1, "state": "waiting"});
        assert_eq!(serde_json::from_value::<QueuedMessage>(old).unwrap().confirmed_to, None);
    }
}
