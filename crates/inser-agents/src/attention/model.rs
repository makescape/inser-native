//! US36 · Le modèle pur de l'attention : identités qualifiées, état séparé (lu, reporté, dernier
//! avis), projection depuis les sources et avis minimaux. Aucune E/S ici.

use std::collections::{BTreeMap, HashSet};

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backlog::{AgendaItem, Due};
use crate::catalog::{is_archived, is_hidden};
use crate::harness::TaskState;
use crate::persist::Storage;
use crate::store::{AgentsStore, ChangesSlot};

/// Version du fichier d'attention.
pub const ATTENTION_VERSION: u32 = 1;
const STORAGE_PREFIX: &str = "inser.agents.attention.v1.";
/// Préfixe versionné d'une clé d'attention, partagé avec les avis système et le client mobile (US45).
pub const KEY_PREFIX: &str = "attn:v1:";
/// L'hôte local. Un hôte distant (US44) apportera sa propre identité.
pub const LOCAL_HOST: &str = "local";

/// La clé de stockage de l'attention d'un profil, séparée du backlog et des préférences.
pub fn attention_storage_key(profile: &str) -> String {
    format!("{STORAGE_PREFIX}{profile}")
}

fn unreadable() -> String {
    tr(
        "Saved reminders can’t be read. They were kept unchanged and stay read-only.",
        "Les rappels enregistrés sont illisibles. Ils restent inchangés, en lecture seule.",
    )
    .into()
}

fn unknown_version() -> String {
    tr(
        "Reminders were saved by another version of Inser. They stay read-only.",
        "Les rappels ont été enregistrés par une autre version d’Inser. Ils restent en lecture seule.",
    )
    .into()
}

pub(crate) fn busy() -> String {
    tr(
        "Reminders are being updated in another window. Try again.",
        "Les rappels sont en cours de mise à jour dans une autre fenêtre. Réessaie.",
    )
    .into()
}

/// Ce qui demande l'attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttentionKind {
    /// Une autorisation (carte ouverte).
    Permission,
    /// Une question de l'agent.
    Question,
    /// Une session en échec.
    Failure,
    /// Des changements prêts à relire.
    Review,
    /// Une tâche du backlog arrivée à échéance.
    Due,
    /// Une délégation sans retour d'admission.
    Verify,
}

impl AttentionKind {
    pub const ALL: [Self; 6] = [
        Self::Permission,
        Self::Question,
        Self::Failure,
        Self::Review,
        Self::Due,
        Self::Verify,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Failure => "failure",
            Self::Review => "review",
            Self::Due => "due",
            Self::Verify => "verify",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == text)
    }

    /// Une décision qui bloque un agent : jamais masquée par un report.
    pub fn blocking(self) -> bool {
        matches!(self, Self::Permission | Self::Question)
    }

    fn rank(self) -> u8 {
        match self {
            Self::Permission | Self::Question => 0,
            Self::Failure | Self::Due => 1,
            Self::Review | Self::Verify => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Permission => tr("Approval", "Autorisation"),
            Self::Question => tr("Question", "Question"),
            Self::Failure => tr("Failed", "Échec"),
            Self::Review => tr("To review", "À relire"),
            Self::Due => tr("Due", "Échéance"),
            Self::Verify => tr("To verify", "À vérifier"),
        }
    }

    /// Le texte minimal d'un avis : jamais d'extrait, de titre ni de commande.
    pub fn alert_text(self) -> &'static str {
        match self {
            Self::Permission => tr(
                "An agent is waiting for your approval",
                "Un agent attend ton autorisation",
            ),
            Self::Question => tr("An agent is asking a question", "Un agent te pose une question"),
            Self::Failure => tr("A session failed", "Une session a échoué"),
            Self::Review => tr("Changes are ready to review", "Des changements sont à relire"),
            Self::Due => tr("A task is due", "Une tâche arrive à échéance"),
            Self::Verify => tr("A delegation needs checking", "Une délégation est à vérifier"),
        }
    }
}

/// L'identité d'un élément à traiter, la même pour le Board, la palette, les fenêtres, les avis
/// système et, plus tard, le client mobile : profil, hôte, nature, fil (ou tâche), demande et révision.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionKey {
    pub profile: String,
    pub host: String,
    pub kind: AttentionKind,
    /// La session qui porte la demande, ou la tâche du backlog.
    pub thread: String,
    /// La demande (carte, question) ou l'objet suivi.
    pub request: String,
    /// La génération : tour de la demande, checkpoint, instant d'échéance…
    pub revision: String,
}

fn escape(text: &str) -> String {
    text.replace('%', "%25").replace(':', "%3A")
}

fn unescape(text: &str) -> String {
    text.replace("%3A", ":").replace("%25", "%")
}

impl AttentionKey {
    pub fn matches_card(&self, card: &crate::harness::Card) -> bool {
        self.kind == AttentionKind::Permission
            && self.thread == card.task_id
            && self.request == card.id
            && self.revision == request_revision(card.turn, card)
    }

    pub fn matches_question(&self, q: &crate::harness::QuestionRequest) -> bool {
        self.kind == AttentionKind::Question
            && self.thread == q.task_id
            && self.request == q.id
            && self.revision == request_revision(q.turn, q)
    }

    /// `attn:v1:<profil>:<hôte>:<nature>:<fil>:<demande>:<révision>`, chaque champ échappé.
    pub fn encode(&self) -> String {
        format!(
            "{KEY_PREFIX}{}:{}:{}:{}:{}:{}",
            escape(&self.profile),
            escape(&self.host),
            self.kind.as_str(),
            escape(&self.thread),
            escape(&self.request),
            escape(&self.revision)
        )
    }

    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix(KEY_PREFIX)?;
        let parts: Vec<&str> = rest.split(':').collect();
        let [profile, host, kind, thread, request, revision] = parts.as_slice() else {
            return None;
        };
        let key = Self {
            profile: unescape(profile),
            host: unescape(host),
            kind: AttentionKind::parse(kind)?,
            thread: unescape(thread),
            request: unescape(request),
            revision: unescape(revision),
        };
        ([profile, host, thread, request, revision]
            .iter()
            .all(|p| !p.trim().is_empty() && !p.contains(char::is_control))
            && key.encode() == text)
            .then_some(key)
    }
}

impl std::fmt::Display for AttentionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.encode())
    }
}

/// Un report : l'instant UTC du retour et la zone dans laquelle il a été choisi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snooze {
    pub until: Due,
    pub set_ms: i64,
}

/// Par quel canal l'occurrence a été traitée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    /// Avis système remis au transport.
    System,
    /// Rappel dans l'application seulement (avis système coupé ou refusé).
    InApp,
    /// Écartée sans avis (réglage coupé, base posée à l'activation).
    Withheld,
}

/// L'état gardé d'un élément : lu, reporté et dernier avis sont distincts. La résolution
/// appartient à la source : un élément résolu disparaît de la projection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze: Option<Snooze>,
    /// L'occurrence déjà traitée (instant prévu ; `0` : à l'apparition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_for: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Delivery>,
}

/// Ce que montre un avis système.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Privacy {
    /// La nature seule (par défaut).
    #[default]
    Minimal,
    /// La nature et le nom court du projet. Jamais d'extrait.
    Project,
}

fn yes() -> bool {
    true
}

/// Les réglages d'attention du profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionSettings {
    /// Avis système : désactivés tant que l'utilisateur ne les a pas choisis.
    #[serde(default)]
    pub system: bool,
    #[serde(default)]
    pub privacy: Privacy,
    /// Avis pour les autorisations et questions.
    #[serde(default = "yes")]
    pub decisions: bool,
    /// Rappels des échéances et des reports.
    #[serde(default = "yes")]
    pub reminders: bool,
}

impl Default for AttentionSettings {
    fn default() -> Self {
        Self {
            system: false,
            privacy: Privacy::Minimal,
            decisions: true,
            reminders: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionFile {
    pub version: u32,
    #[serde(default)]
    pub settings: AttentionSettings,
    #[serde(default)]
    pub entries: BTreeMap<String, EntryState>,
}

impl Default for AttentionFile {
    fn default() -> Self {
        Self {
            version: ATTENTION_VERSION,
            settings: AttentionSettings::default(),
            entries: BTreeMap::new(),
        }
    }
}

/// Lecture vérifiée : version connue, clés valides et toutes du profil. `Err` : gardé tel quel.
pub fn read_attention(storage: &Storage, profile: &str) -> Result<AttentionFile, String> {
    let Some(text) = storage
        .try_get(&attention_storage_key(profile))
        .map_err(|_| unreadable())?
    else {
        return Ok(AttentionFile::default());
    };
    let value: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if value.get("version").and_then(Value::as_u64) != Some(u64::from(ATTENTION_VERSION)) {
        return Err(unknown_version());
    }
    let file: AttentionFile = serde_json::from_value(value).map_err(|_| unreadable())?;
    if file
        .entries
        .keys()
        .any(|k| AttentionKey::parse(k).is_none_or(|key| key.profile != profile))
    {
        return Err(unreadable());
    }
    Ok(file)
}

/// Un élément tel que sa source le décrit, avant l'état gardé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub key: AttentionKey,
    /// La session à ouvrir (celle de la demande, ou la session liée à une tâche).
    pub session: Option<String>,
    /// La tâche du backlog, pour une échéance ou une vérification.
    pub task: Option<String>,
    pub project: String,
    /// Titre montré dans l'application seulement, jamais dans un avis système.
    pub title: String,
    /// L'échéance, avec la zone d'origine.
    pub due: Option<Due>,
}

// Le numéro de tour ne suffit pas lorsqu’une demande est remplacée sur le même tour.
// Ces deux types ne contiennent que des valeurs JSON et des champs nommés.
fn request_revision(turn: impl std::fmt::Display, value: &impl Serialize) -> String {
    let payload = serde_json::to_string(value).expect("serializable request fields");
    format!("{turn}-{}", crate::compose::excerpts::digest(&payload))
}

/// Réunit les sources : demandes, échecs, relectures du store et tâches dues du backlog.
/// Une même source annoncée deux fois ne produit qu'une entrée.
pub fn collect_sources(s: &AgentsStore, agenda: &[AgendaItem], profile: &str, host: &str, now: i64) -> Vec<Source> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let key = |kind, thread: &str, request: &str, revision: String| AttentionKey {
        profile: profile.to_string(),
        host: host.to_string(),
        kind,
        thread: thread.to_string(),
        request: request.to_string(),
        revision,
    };
    // Mêmes règles que les décisions de la barre latérale : la session qui porte la demande est
    // ouverte, ni archivée ni supprimée ; un chat latéral compte pour sa session mère.
    let open = |id: &str| !s.deleting.contains(id) && s.tasks.get(id).is_some_and(|t| t.state != TaskState::Closed);
    let shown = |id: &str| {
        let session = s.catalog.get(id).and_then(|e| e.side.as_deref()).unwrap_or(id);
        open(id) && !is_archived(&s.catalog, id) && open(session) && !is_hidden(&s.catalog, session)
    };
    let project = |id: &str| {
        let session = s.catalog.get(id).and_then(|e| e.side.as_deref()).unwrap_or(id);
        s.tasks.get(session).map(|t| t.repo.clone()).unwrap_or_default()
    };
    let mut push = |source: Source| {
        if seen.insert(source.key.clone()) {
            out.push(source);
        }
    };
    for card in s.cards.values().filter(|c| shown(&c.task_id)) {
        push(Source {
            key: key(
                AttentionKind::Permission,
                &card.task_id,
                &card.id,
                request_revision(card.turn, card),
            ),
            session: Some(card.task_id.clone()),
            task: None,
            project: project(&card.task_id),
            title: s.title_of(&card.task_id),
            due: None,
        });
    }
    for q in s.questions.values().filter(|q| shown(&q.task_id)) {
        push(Source {
            key: key(AttentionKind::Question, &q.task_id, &q.id, request_revision(q.turn, q)),
            session: Some(q.task_id.clone()),
            task: None,
            project: project(&q.task_id),
            title: s.title_of(&q.task_id),
            due: None,
        });
    }
    for task in s.tasks.values() {
        let id = task.task_id.as_str();
        if !shown(id) || is_hidden(&s.catalog, id) {
            continue;
        }
        if task.state == TaskState::Failed {
            let revision = crate::compose::excerpts::digest(task.error.as_deref().unwrap_or_default());
            push(Source {
                key: key(AttentionKind::Failure, id, id, revision[..12].to_string()),
                session: Some(id.to_string()),
                task: None,
                project: task.repo.clone(),
                title: s.title_of(id),
                due: None,
            });
        } else if task.state == TaskState::Idle
            && let Some(ChangesSlot::Ready { data }) = s.changes.get(id)
            && let Some(checkpoint) = crate::derive::review_checkpoint(data)
        {
            push(Source {
                key: key(AttentionKind::Review, id, id, checkpoint.to_string()),
                session: Some(id.to_string()),
                task: None,
                project: task.repo.clone(),
                title: s.title_of(id),
                due: None,
            });
        }
    }
    for item in agenda {
        if let Some(due) = item.due.as_ref().filter(|d| d.at_ms <= now) {
            push(Source {
                key: key(AttentionKind::Due, &item.task_id, &item.task_id, due.at_ms.to_string()),
                session: item.session.clone(),
                task: Some(item.task_id.clone()),
                project: item.project.clone(),
                title: item.title.clone(),
                due: Some(due.clone()),
            });
        }
        if item.to_verify {
            push(Source {
                key: key(AttentionKind::Verify, &item.task_id, &item.task_id, "admission".into()),
                session: None,
                task: Some(item.task_id.clone()),
                project: item.project.clone(),
                title: item.title.clone(),
                due: None,
            });
        }
    }
    out
}

/// Un élément à traiter : sa source et son état gardé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionItem {
    /// La clé encodée ([`AttentionKey::encode`]).
    pub id: String,
    pub source: Source,
    pub state: EntryState,
    /// Le report court encore.
    pub snoozed: bool,
}

impl AttentionItem {
    pub fn kind(&self) -> AttentionKind {
        self.source.key.kind
    }

    pub fn blocking(&self) -> bool {
        self.kind().blocking()
    }

    pub fn read(&self) -> bool {
        self.state.read_ms.is_some()
    }

    /// Dans la liste « À traiter » : une décision bloquante y reste même reportée.
    pub fn active(&self) -> bool {
        self.blocking() || !self.snoozed
    }

    /// Compté au badge : une décision bloquante, ou un élément ni lu ni reporté.
    pub fn counted(&self) -> bool {
        self.blocking() || (!self.snoozed && !self.read())
    }

    /// L'occurrence du prochain avis : le retour du report, l'échéance, ou l'apparition (`0`).
    pub fn occurrence(&self) -> i64 {
        match (&self.state.snooze, &self.source.due) {
            (Some(s), _) => s.until.at_ms,
            (None, Some(due)) => due.at_ms,
            (None, None) => 0,
        }
    }

    /// Un rappel (échéance ou retour de report), par opposition à l'avis d'une nouvelle demande.
    pub fn is_reminder(&self) -> bool {
        self.state.snooze.is_some() || self.kind() == AttentionKind::Due
    }

    /// Ce qui reste à avertir maintenant, selon les réglages. `None` : rien.
    pub fn pending(&self, settings: &AttentionSettings, now: i64) -> bool {
        let occurrence = self.occurrence();
        if occurrence > now || self.state.delivered_for == Some(occurrence) {
            return false;
        }
        if self.is_reminder() {
            // Un rappel se présente dans l'application même sans avis système.
            return true;
        }
        settings.system && settings.decisions && self.blocking()
    }
}

/// Applique l'état gardé aux sources. Blocages d'abord, puis échecs et échéances, puis le reste.
pub fn project(sources: Vec<Source>, file: Option<&AttentionFile>, now: i64) -> Vec<AttentionItem> {
    let mut items: Vec<AttentionItem> = sources
        .into_iter()
        .map(|source| {
            let id = source.key.encode();
            let state = file.and_then(|f| f.entries.get(&id)).cloned().unwrap_or_default();
            let snoozed = state.snooze.as_ref().is_some_and(|s| s.until.at_ms > now);
            AttentionItem {
                id,
                source,
                state,
                snoozed,
            }
        })
        .collect();
    items.sort_by(|a, b| {
        (
            !a.active(),
            a.kind().rank(),
            a.source.due.as_ref().map(|d| d.at_ms),
            &a.id,
        )
            .cmp(&(
                !b.active(),
                b.kind().rank(),
                b.source.due.as_ref().map(|d| d.at_ms),
                &b.id,
            ))
    });
    items
}

/// Le badge partagé par le Board, la palette et les fenêtres.
pub fn badge(items: &[AttentionItem]) -> usize {
    items.iter().filter(|i| i.counted()).count()
}

/// Le prochain instant où la projection change d'elle-même : fin d'un report, échéance à venir.
pub fn next_wake(items: &[AttentionItem], agenda: &[AgendaItem], now: i64) -> Option<i64> {
    let snoozes = items
        .iter()
        .filter_map(|i| i.state.snooze.as_ref().map(|s| s.until.at_ms));
    let dues = agenda.iter().filter_map(|a| a.due.as_ref().map(|d| d.at_ms));
    snoozes.chain(dues).filter(|at| *at > now).min()
}

/// Un avis système : le minimum nécessaire, la clé pour revenir à l'élément.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAlert {
    pub key: String,
    pub title: String,
    pub body: String,
    /// Une décision bloquante.
    pub urgent: bool,
}

/// L'avis d'un élément selon la règle de confidentialité : jamais de titre, d'extrait, de
/// question, de commande ni de message d'erreur.
pub fn alert_for(item: &AttentionItem, privacy: Privacy) -> SystemAlert {
    let text = if item.state.snooze.is_some() && item.kind() != AttentionKind::Due {
        tr_format!("Reminder · {}", "Rappel · {}", item.kind().alert_text())
    } else {
        item.kind().alert_text().to_string()
    };
    let body = match privacy {
        Privacy::Minimal => text,
        Privacy::Project if !item.source.project.trim().is_empty() => {
            format!("{text} · {}", crate::derive::shown_project(&crate::derive::repo_name(&item.source.project)))
        }
        Privacy::Project => text,
    };
    SystemAlert {
        key: item.id.clone(),
        title: "Inser".into(),
        body,
        urgent: item.blocking(),
    }
}

/// Un report proposé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnoozePreset {
    pub label: String,
    pub until: Due,
}

/// Dans une heure, puis ce soir 18 h (ou demain 18 h) et demain 9 h, dans la zone donnée.
pub fn snooze_presets(now: i64, zone: &dyn crate::zone::Zone) -> Vec<SnoozePreset> {
    let mut out = vec![SnoozePreset {
        label: tr("In 1 hour", "Dans 1 heure").into(),
        until: Due::at(now + 3_600_000, zone),
    }];
    out.extend(
        crate::backlog::due_presets(now, zone)
            .into_iter()
            .map(|p| SnoozePreset {
                label: p.label,
                until: p.due,
            }),
    );
    out
}
