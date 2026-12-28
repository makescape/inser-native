//! US42 · « Contrôler Inser » : logique des réglages du serveur MCP de lecture d'Inser
//! (`inser_core::control_mcp`), distinct des serveurs MCP qu'Inser consomme (« Serveurs MCP »,
//! `mcp.json`). Les autorisations vivent en mémoire dans le serveur, jamais dans un fichier de
//! réglages : elles disparaissent à la fermeture d'Inser.
//!
//! Interface explicite des données : [`snapshot_from_store`] réduit le store (identifiants,
//! dossier du projet, état, nombres, date de dernière activité) ; aucun titre, message, sortie,
//! compte, moteur ni texte d'erreur n'y entre. Le serveur ne lit que cet instantané.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{App, Global};
use inser_core::control_mcp::{
    ActionKind, ActivitySummary, Category, ClientStatus, ClientView, ControlMcp, ControlSnapshot, GrantDuration, GrantError, GrantRequest,
    ProjectRecord, RefusalEntry, RefusalReason, RequestRefusal, RequestState, RequestView, RightError, SessionRecord, SessionState,
};
#[cfg(test)]
use inser_core::control_mcp::ClientId;
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::catalog::{folder_key, is_archived};
use crate::derive::{is_loose, norm};
use crate::harness::{TaskState, escape_invisible_message, shown_label};
use crate::store::{AgentsStore, HarnessLink, SteerOffer};

mod observed;
pub(crate) use observed::observed_turn;
#[cfg(test)]
pub(crate) use observed::{set_test_observation, snapshot_with_observations};

// ---------- ce qu'Inser publie ----------

/// Ce que le serveur peut savoir d'une session : rien qui vienne de son contenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSource {
    pub id: String,
    /// Dossier du projet ; vide, ou dossier de la session (`<données>/sessions/<tâche>`) : session
    /// sans projet, jamais publiée.
    pub repo: String,
    pub state: TaskState,
    pub archived: bool,
    pub pending_approvals: u32,
    pub pending_questions: u32,
    pub changed_files: Option<u32>,
    /// Horodatage de la dernière entrée du fil, sans son contenu.
    pub last_activity_ms: Option<i64>,
    /// US43 · le tour qui travaille selon le fil (`visible_turn`).
    pub turn: Option<u32>,
    /// US43 · « Guider ce tour » est possible maintenant (`steer_offer` prêt).
    pub steerable: bool,
}

fn session_state(s: &SessionSource) -> SessionState {
    if s.archived {
        return SessionState::Archived;
    }
    match s.state {
        TaskState::Failed => SessionState::Failed,
        TaskState::Closed => SessionState::Closed,
        TaskState::Starting => SessionState::Starting,
        _ if s.pending_approvals + s.pending_questions > 0 => SessionState::Waiting,
        TaskState::Running => SessionState::Running,
        TaskState::Idle => SessionState::Idle,
    }
}

/// Sur un volume POSIX sensible à la casse, deux projets peuvent ne différer
/// que par une capitale. Le regroupement visuel du catalogue ne donne pas accès aux deux.
pub(crate) fn control_project_key(path: &str) -> String {
    if path.starts_with('/') {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() { "/".into() } else { trimmed.to_owned() }
    } else {
        folder_key(path)
    }
}

/// Une session sans projet : aucun dossier, ou celui que le harness lui a créé
/// (`<données>/sessions/<tâche>`, US89 : la forme du Kernel réel). Son dossier n'est pas un
/// projet et son nom est l'identifiant brut de la session : jamais publiée. `data_root` : le
/// dossier de données du harness connecté (`dataDir`) ; le dossier doit être exactement
/// `<data_root>/sessions/<tâche>` (séparateurs et casse comme `is_loose`), pour qu'un vrai
/// projet ailleurs, au chemin terminé de même, garde ses sessions. Racine encore inconnue : la
/// règle de la liste des sessions (`is_loose`, sur le seul suffixe), par prudence.
fn without_project(s: &SessionSource, data_root: Option<&str>) -> bool {
    if s.repo.trim().is_empty() {
        return true;
    }
    match data_root.map(str::trim).filter(|r| !r.is_empty()) {
        Some(root) => norm(&s.repo).to_lowercase() == format!("{}/sessions/{}", norm(root), s.id).to_lowercase(),
        None => is_loose(&s.id, &s.repo),
    }
}

/// L'instantané publié : projets ajoutés puis ceux des sessions, dédoublonnés par dossier ;
/// la clé (le dossier) reste en mémoire, le serveur n'en rend que le dernier segment.
/// `profile` : identité hachée du profil connecté (`draft_profile`), jamais un chemin.
pub fn control_snapshot(projects: &[String], sessions: &[SessionSource], complete: bool, profile: Option<String>) -> ControlSnapshot {
    control_snapshot_in(projects, sessions, complete, profile, None)
}

/// [`control_snapshot`] quand le dossier de données du harness connecté (`dataDir`) est connu.
pub fn control_snapshot_in(
    projects: &[String], sessions: &[SessionSource], complete: bool, profile: Option<String>, data_root: Option<&str>,
) -> ControlSnapshot {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let sessions: Vec<&SessionSource> = sessions.iter().filter(|s| !without_project(s, data_root)).collect();
    for path in projects.iter().chain(sessions.iter().map(|s| &s.repo)) {
        if path.trim().is_empty() {
            continue;
        }
        let key = control_project_key(path);
        if seen.insert(key.clone()) {
            out.push(ProjectRecord { key, label: path.clone() });
        }
    }
    let sessions = sessions
        .iter()
        .map(|s| SessionRecord {
            key: s.id.clone(),
            project: control_project_key(&s.repo),
            state: session_state(s),
            updated_at_ms: s.last_activity_ms,
            activity: ActivitySummary { pending_approvals: s.pending_approvals, pending_questions: s.pending_questions, changed_files: s.changed_files },
            turn: s.turn,
            stop_target: None,
            steerable: s.steerable,
        })
        .collect();
    ControlSnapshot { projects: out, sessions, complete, profile }
}

/// Le store réduit à ce que le serveur peut lire. Incomplet tant que le harness n'est pas prêt.
pub fn snapshot_from_store(store: &AgentsStore) -> ControlSnapshot {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let sessions: Vec<SessionSource> = store
        .tasks
        .values()
        .map(|t| SessionSource {
            id: t.task_id.clone(),
            repo: t.repo.clone(),
            state: t.state,
            archived: is_archived(&store.catalog, &t.task_id),
            pending_approvals: count(store.cards.values().filter(|c| c.task_id == t.task_id).count()),
            pending_questions: count(store.questions.values().filter(|q| q.task_id == t.task_id).count()),
            changed_files: store.changes.get(&t.task_id).and_then(|c| c.data()).map(|c| count(c.files.len())),
            last_activity_ms: store.logs.get(&t.task_id).and_then(|l| l.entries.last()).map(|e| e.ts_ms),
            turn: store.visible_turn(&t.task_id),
            steerable: matches!(store.steer_offer(&t.task_id), SteerOffer::Ready { .. }),
        })
        .collect();
    let ready = store.link == HarnessLink::Ready;
    control_snapshot_in(&store.projects, &sessions, ready, ready.then(|| store.draft_profile()), store.connected_profile())
}

struct ControlPublisher(String);

impl Global for ControlPublisher {}

// Deux profils peuvent contenir le même dossier. Un changement de profil
// invalide les autorisations avant de rendre visible le nouvel instantané.
fn publish_profile(server: &Arc<ControlMcp>, store: &gpui_kit::Entity<AgentsStore>, force: bool, cx: &mut App) {
    let profile = store.read(cx).draft_profile();
    let changed = cx.try_global::<ControlPublisher>().is_some_and(|p| p.0 != profile);
    if changed {
        server.forget_profile();
        AgentsStore::forget_external_guides(cx);
    }
    if changed || !cx.has_global::<ControlPublisher>() {
        cx.set_global(ControlPublisher(profile));
    }
    if force || changed || server.enabled() {
        let mut snapshot = snapshot_from_store(store.read(cx));
        observed::complete(&mut snapshot, server, store, cx);
        server.publish(snapshot);
    } else {
        observed::clear(cx);
    }
}

/// Publie immédiatement la liste des projets à l'ouverture des réglages.
/// Un seul abonnement suit les lectures actives et les changements de profil.
pub fn install_publisher(server: Arc<ControlMcp>, cx: &mut App) {
    let store = AgentsStore::global(cx);
    let installed = cx.has_global::<ControlPublisher>();
    publish_profile(&server, &store, true, cx);
    if installed {
        return;
    }
    observed::watch(&server, &store, cx);
    cx.observe(&store, move |store, cx| {
        publish_profile(&server, &store, false, cx);
    })
    .detach();
}

// ---------- autoriser un client ----------

/// Durées proposées ; toutes s'arrêtent aussi à la fermeture d'Inser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DurationChoice {
    Minutes15,
    #[default]
    Hour1,
    Hours8,
    UntilClose,
}

impl DurationChoice {
    pub const ALL: [Self; 4] = [Self::Minutes15, Self::Hour1, Self::Hours8, Self::UntilClose];

    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes15 => tr("15 min", "15 min"),
            Self::Hour1 => tr("1 hour", "1 heure"),
            Self::Hours8 => tr("8 hours", "8 heures"),
            Self::UntilClose => tr("Until Inser closes", "Jusqu’à la fermeture"),
        }
    }

    pub fn grant(self) -> GrantDuration {
        match self {
            Self::Minutes15 => GrantDuration::Minutes(15),
            Self::Hour1 => GrantDuration::Minutes(60),
            Self::Hours8 => GrantDuration::Minutes(8 * 60),
            Self::UntilClose => GrantDuration::UntilClose,
        }
    }
}

/// Le formulaire « Autoriser un client ». `projects` : clés de projet publiées.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantDraft {
    pub name: String,
    pub projects: BTreeSet<String>,
    pub sessions: bool,
    pub activity: bool,
    pub duration: DurationChoice,
}

impl GrantDraft {
    /// Les sessions cochées, le résumé d'activité non, une heure.
    pub fn new() -> Self {
        Self { sessions: true, ..Self::default() }
    }
}

/// De quoi autoriser : un nom et au moins un projet.
pub fn grant_ready(d: &GrantDraft) -> bool {
    !d.name.trim().is_empty() && !d.projects.is_empty()
}

/// L'autorisation envoyée : les projets admis sont toujours lisibles ; le résumé d'activité
/// n'a de sens qu'avec les sessions.
pub fn grant_request(d: &GrantDraft) -> GrantRequest {
    let mut categories = BTreeSet::from([Category::Projects]);
    if d.sessions {
        categories.insert(Category::Sessions);
        if d.activity {
            categories.insert(Category::Activity);
        }
    }
    GrantRequest { name: d.name.trim().to_string(), projects: d.projects.clone(), categories, duration: d.duration.grant() }
}

pub fn grant_error_text(e: GrantError) -> &'static str {
    match e {
        GrantError::EmptyName => tr("Name the client.", "Nomme le client."),
        GrantError::NameTooLong => tr("Use a shorter name, on one line.", "Choisis un nom plus court, sur une ligne."),
        GrantError::DuplicateName => tr("A client already has this name.", "Un client porte déjà ce nom."),
        GrantError::NoProject => tr("Choose at least one project.", "Choisis au moins un projet."),
        GrantError::UnknownProject => tr("A chosen project is no longer known to Inser.", "Un projet choisi n’est plus connu d’Inser."),
        GrantError::NoCategory => tr("Choose what the client may read.", "Choisis ce que le client peut lire."),
        GrantError::InvalidDuration => tr("Choose a duration.", "Choisis une durée."),
        GrantError::Closed => tr("Inser is closing.", "Inser se ferme."),
    }
}

pub fn category_label(c: Category) -> &'static str {
    match c {
        Category::Projects => tr("Projects", "Projets"),
        Category::Sessions => tr("Sessions", "Sessions"),
        Category::Activity => tr("Activity summary", "Résumé d’activité"),
    }
}

pub fn category_help(c: Category) -> &'static str {
    match c {
        Category::Projects => tr("Folder name of each chosen project.", "Nom du dossier de chaque projet choisi."),
        Category::Sessions => tr("Opaque id, state and last update of each session.", "Identifiant opaque, état et dernière mise à jour de chaque session."),
        Category::Activity => tr(
            "Counts only: pending approvals, pending questions, changed files.",
            "Des nombres seulement : approbations et questions en attente, fichiers modifiés.",
        ),
    }
}

/// Ce que dit la section, toujours affiché : lire n'est jamais agir, et un client n'approuve
/// jamais (US43 : il ne fait que proposer ce que tu autorises).
pub fn read_only_note() -> &'static str {
    tr(
        "Read only by default. Titles, messages and paths stay private. Only you can approve requests to create, send, guide or stop. Clients can never approve.",
        "Lecture seule par défaut. Titres, messages et chemins restent privés. À toi de valider dans le Board pour créer, envoyer, guider ou arrêter. Le client ne peut jamais approuver.",
    )
}

// ---------- clients autorisés ----------

pub fn status_label(view: &ClientView) -> &'static str {
    match view.status {
        ClientStatus::Active => tr("active", "actif"),
        ClientStatus::Expired => tr("expired", "expiré"),
    }
}

fn span(ms: i64) -> String {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// « expire dans 12 min », « jusqu'à la fermeture d'Inser », « expiré ».
pub fn expiry_text(expires_at_ms: Option<i64>, now_ms: i64) -> String {
    match expires_at_ms {
        None => tr("until Inser closes", "jusqu’à la fermeture d’Inser").into(),
        Some(at) if at <= now_ms => tr("expired", "expiré").into(),
        Some(at) => {
            let left = span(at - now_ms);
            tr_format!("expires in {left}", "expire dans {left}")
        }
    }
}

/// « il y a 3 min », « à l'instant ».
pub fn ago(at_ms: i64, now_ms: i64) -> String {
    let d = now_ms - at_ms;
    if d < 60_000 {
        return tr("just now", "à l’instant").into();
    }
    let s = span(d - d % 60_000);
    tr_format!("{s} ago", "il y a {s}")
}

/// « Lit alpha, beta · Projets, Sessions » : ce que le client lit, jamais un pouvoir d'agir.
pub fn scope_line(view: &ClientView, label: impl Fn(&str) -> String) -> String {
    let projects: Vec<String> = view.projects.iter().map(|k| label(k)).collect();
    let cats: Vec<&str> = view.categories.iter().map(|c| category_label(*c)).collect();
    let (projects, cats) = (projects.join(", "), cats.join(", "));
    tr_format!("Reads {projects} · {cats}", "Lit {projects} · {cats}")
}

/// « 12 lectures · dernière il y a 3 min · 2 refus ».
pub fn usage_line(view: &ClientView, now_ms: i64) -> String {
    let mut parts = Vec::new();
    match view.last_read_at_ms {
        None => parts.push(tr("No reads yet", "Aucune lecture").to_string()),
        Some(at) => {
            let n = view.reads;
            let when = ago(at, now_ms);
            parts.push(tr_format!("{n} read{}", "{n} lecture{}", if n > 1 { "s" } else { "" }));
            parts.push(tr_format!("last {when}", "dernière {when}"));
        }
    }
    if view.refusals > 0 {
        let n = view.refusals;
        // « refus » est invariable.
        let s = if n > 1 { "s" } else { "" };
        parts.push(tr_format!("{n} refusal{s}", "{n} refus"));
    }
    parts.join(" · ")
}

/// Le nom d'un client tel qu'on le montre : le même que dans le fil, caractères invisibles visibles.
pub fn shown_client(name: &str) -> String {
    shown_label(name).unwrap_or_default()
}

/// Un nom de projet, un chemin ou un identifiant, en entier, caractères invisibles visibles.
pub fn shown_place(place: &str) -> String {
    crate::derive::shown_project(place)
}

pub fn revoke_question(name: &str) -> String {
    let name = shown_client(name);
    tr_format!(
        "Revoke “{name}”? Its next read and any open page are refused now. Sessions keep running.",
        "Retirer « {name} » ? Sa prochaine lecture et toute page en cours sont refusées dès maintenant. Les sessions continuent."
    )
}

/// US89 · la commande à donner au client MCP (transport stdio) pour joindre sa voie locale :
/// `program` (l'exécutable d'inser, [`inser_core::control_mcp::bridge_program`]) lancé en pont,
/// chaque chemin cité pour un shell. Aucun outil externe ; `nc -U <voie>` reste un équivalent
/// manuel. Toujours la commande seule, sans `cd` : une voie au chemin relatif (développement)
/// est dite par [`relative_note`]. `None` si un chemin ne s'écrit pas en texte.
pub fn connect_command(program: &Path, socket: &Path) -> Option<String> {
    inser_core::control_mcp::bridge_command_line(program, socket)
}

/// US89 · la ligne sous la commande d'une voie au chemin relatif (Inser lancé avec un dossier
/// temporaire relatif, en développement) : la commande et la configuration JSON ne valent que
/// depuis le dossier où Inser a été lancé, `launch_dir`, nommé s'il est connu, absolu et écrit
/// en texte ; sinon la ligne le dit sans nommer de dossier. Voie absolue : `None`, aucune ligne.
pub fn relative_note(socket: &Path, launch_dir: Option<&Path>) -> Option<String> {
    if !socket.is_relative() {
        return None;
    }
    Some(match launch_dir.filter(|d| d.is_absolute()).and_then(|d| d.to_str()) {
        Some(dir) => tr_format!(
            "This channel path is relative: the command and the JSON config work only when started from the folder Inser was started from, {dir}.",
            "Le chemin de cette voie est relatif : la commande et la configuration JSON ne marchent que lancées depuis le dossier où Inser a été lancé, {dir}."
        ),
        None => tr(
            "This channel path is relative: the command and the JSON config work only when started from the folder Inser was started from, which Inser cannot name here.",
            "Le chemin de cette voie est relatif : la commande et la configuration JSON ne marchent que lancées depuis le dossier où Inser a été lancé, qu’Inser ne peut pas nommer ici.",
        )
        .to_string(),
    })
}

/// US89 · la même commande pour la configuration JSON d'un client MCP (`command` et `args`, sans
/// shell), à placer sous le nom choisi dans `mcpServers`.
pub fn connect_config(program: &Path, socket: &Path) -> Option<String> {
    inser_core::control_mcp::bridge_config_json(program, socket)
}

// ---------- journal des refus ----------

pub fn refusal_label(r: RefusalReason) -> &'static str {
    match r {
        RefusalReason::ServerOff => tr("Server off", "Serveur éteint"),
        RefusalReason::UnknownClient => tr("Unknown or revoked client", "Client inconnu ou retiré"),
        RefusalReason::Revoked => tr("Client revoked", "Client retiré"),
        RefusalReason::Expired => tr("Authorization expired", "Autorisation expirée"),
        RefusalReason::NotInitialized => tr("Read before initialization", "Lecture avant l’initialisation"),
        RefusalReason::OutOfScope => tr("Project or session outside the scope", "Projet ou session hors du périmètre"),
        RefusalReason::CategoryNotGranted => tr("Information not granted", "Information non accordée"),
        RefusalReason::HistoryNotOffered => tr("History or output requested: never shared", "Historique ou sortie demandé : jamais partagé"),
        RefusalReason::MutationRefused => tr("Action blocked by read-only access", "Action refusée en lecture seule"),
        RefusalReason::UnknownMethod => tr("Unsupported request", "Requête non prise en charge"),
        RefusalReason::UnknownTool => tr("Unknown tool", "Outil inconnu"),
        RefusalReason::InvalidArguments => tr("Invalid arguments", "Arguments invalides"),
        RefusalReason::InvalidCursor => tr("Expired or foreign page cursor", "Curseur de page expiré ou étranger"),
        RefusalReason::Malformed => tr("Unreadable message", "Message illisible"),
        RefusalReason::TooLarge => tr("Message too large", "Message trop grand"),
        RefusalReason::TooManyConnections => tr("Too many connections", "Trop de connexions"),
        RefusalReason::ForeignPeer => tr("Connection from another account", "Connexion d’un autre compte"),
        RefusalReason::ActionNotGranted => tr("Action not allowed for this project", "Action non autorisée pour ce projet"),
        RefusalReason::KeyConflict => tr("Same request key, different content", "Même clé de demande, contenu différent"),
        RefusalReason::LimitReached => tr("Action limit reached", "Plafond de l’action atteint"),
        RefusalReason::TurnChanged => tr("Targeted turn changed or ended", "Tour visé remplacé ou fini"),
        RefusalReason::TargetUnavailable => tr("Target not guaranteed right now", "Cible non garantie pour l’instant"),
        RefusalReason::NotSupported => tr("Engine can’t take this action", "Le moteur ne permet pas cette action"),
        RefusalReason::TooManyRequests => tr("Too many waiting requests", "Trop de demandes en attente"),
    }
}

// ---------- US43 · droits d'action et demandes externes ----------

/// Plafonds proposés pour un droit d'action.
pub const LIMIT_CHOICES: [u32; 3] = [1, 3, 10];

pub fn action_label(a: ActionKind) -> &'static str {
    match a {
        ActionKind::CreateSession => tr("Create sessions", "Créer des sessions"),
        ActionKind::SendMessage => tr("Send messages", "Envoyer des messages"),
        ActionKind::GuideTurn => tr("Guide the running turn", "Guider le tour en cours"),
        ActionKind::StopTurn => tr("Stop the running turn", "Arrêter le tour en cours"),
    }
}

pub fn action_help(a: ActionKind) -> &'static str {
    match a {
        ActionKind::CreateSession => tr(
            "Uses your default agent without full access.",
            "Ton agent par défaut, sans accès complet.",
        ),
        ActionKind::SendMessage => tr("Adds a message to the session queue.", "Ajoute un message à la file de la session."),
        ActionKind::GuideTurn => tr("Only while the observed turn is running.", "Uniquement si le tour observé est en cours."),
        ActionKind::StopTurn => tr("Keeps the session open.", "La session reste ouverte."),
    }
}

/// « Peut proposer : alpha · Créer des sessions (1/3) » ; « Aucune action » sans droit.
pub fn rights_line(view: &ClientView, label: impl Fn(&str) -> String) -> String {
    if view.rights.is_empty() {
        return tr("May not propose any action", "Ne peut proposer aucune action").into();
    }
    let parts: Vec<String> = view
        .rights
        .iter()
        .map(|r| format!("{} · {} ({}/{})", label(&r.project), action_label(r.action), r.used, r.limit))
        .collect();
    let list = parts.join(", ");
    tr_format!("May propose: {list}", "Peut proposer : {list}")
}

pub fn limit_label(n: u32) -> String {
    tr_format!("at most {n}", "{n} au plus")
}

pub fn right_error_text(e: RightError) -> &'static str {
    match e {
        RightError::UnknownClient => tr("This client is no longer authorized.", "Ce client n’est plus autorisé."),
        RightError::ProjectOutOfScope => tr("Allow reading this project first.", "Autorise d’abord la lecture de ce projet."),
        RightError::InvalidLimit => tr("Choose a limit.", "Choisis un plafond."),
        RightError::Closed => tr("Inser is closing.", "Inser se ferme."),
    }
}

/// L'état d'une demande, tel que le bureau le dit.
pub fn request_state_label(s: RequestState) -> &'static str {
    match s {
        RequestState::Pending => tr("Waiting for your decision", "Attend ta décision"),
        RequestState::Approved => tr("Approved, starting", "Approuvée, en cours d’admission"),
        RequestState::Admitted => tr("In progress", "En cours"),
        RequestState::Done => tr("Done", "Faite"),
        RequestState::Refused(_) => tr("Refused", "Refusée"),
        RequestState::Indeterminate => tr("Unverified: never retried", "À vérifier : jamais renvoyée"),
    }
}

pub fn request_refusal_text(r: RequestRefusal) -> &'static str {
    match r {
        RequestRefusal::Denied => tr("You denied it.", "Tu l’as refusée."),
        RequestRefusal::Expired => tr("It expired before a decision.", "Elle a expiré avant une décision."),
        RequestRefusal::Revoked => tr("The client was revoked.", "Le client a été retiré."),
        RequestRefusal::ServerOff => tr("The server was turned off.", "Le serveur a été éteint."),
        RequestRefusal::RightsChanged => tr("The client’s right changed.", "Le droit du client a changé."),
        RequestRefusal::LimitReached => tr("The action limit is reached.", "Le plafond de l’action est atteint."),
        RequestRefusal::TurnChanged => tr("The turn changed or ended. Nothing was sent.", "Le tour a changé ou a fini. Rien n’est parti."),
        RequestRefusal::TargetUnavailable => tr("The session or project is not available.", "La session ou le projet n’est pas disponible."),
        RequestRefusal::ProfileChanged => tr("Inser switched to another profile.", "Inser est passé sur un autre profil."),
        RequestRefusal::NotSupported => tr("The engine can’t take this action here.", "Le moteur ne permet pas cette action ici."),
        RequestRefusal::EngineRefused => tr("Inser or the engine refused it before any effect.", "Inser ou le moteur l’a refusée avant tout effet."),
    }
}

/// L'effet demandé, en une ligne : « Créer une session dans alpha », « Guider le tour 7 de
/// Titre ». `project` : nom du projet ; `title` : titre local de la session visée, qui peut venir
/// du premier message d'un client. Leurs caractères invisibles se voient.
pub fn effect_line(r: &RequestView, project: &str, title: Option<&str>) -> String {
    let title = title.map_or_else(|| tr("a session", "une session").to_string(), |t| excerpt(t, usize::MAX));
    let project = shown_place(project);
    let turn = r.turn.unwrap_or_default();
    match r.kind {
        ActionKind::CreateSession => tr_format!("Create a session in {project}", "Créer une session dans {project}"),
        ActionKind::SendMessage => tr_format!("Send a message to “{title}”", "Envoyer un message à « {title} »"),
        ActionKind::GuideTurn => tr_format!("Guide turn {turn} of “{title}”", "Guider le tour {turn} de « {title} »"),
        ActionKind::StopTurn => tr_format!("Stop turn {turn} of “{title}”", "Arrêter le tour {turn} de « {title} »"),
    }
}

/// « Proposé par Assistant A » : l'origine, toujours montrée.
pub fn origin_line(r: &RequestView) -> String {
    let name = shown_client(&r.client_name);
    tr_format!("Proposed by {name} (MCP)", "Proposée par {name} (MCP)")
}

/// Le texte proposé, sur une ligne, sans caractère de contrôle, borné ; ses caractères invisibles
/// se voient.
pub fn excerpt(text: &str, max: usize) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        escape_invisible_message(&flat)
    } else {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", escape_invisible_message(&cut))
    }
}

/// L'échéance d'une demande en attente : « expire dans 9 min ».
pub fn request_expiry(r: &RequestView, now_ms: i64) -> String {
    expiry_text(Some(r.expires_at_ms), now_ms)
}

struct ExternalReconciler;

impl Global for ExternalReconciler {}

/// Règle les guidages admis à mesure que le store reçoit leur accusé
/// ([`AgentsStore::reconcile_external`]). Sans effet au deuxième appel.
pub fn install_external(server: Arc<ControlMcp>, cx: &mut App) {
    if cx.has_global::<ExternalReconciler>() {
        return;
    }
    let Some(store) = AgentsStore::try_global(cx) else { return };
    cx.set_global(ExternalReconciler);
    cx.observe(&store, move |store, cx| {
        if server.in_flight().iter().any(|r| r.kind == ActionKind::GuideTurn) {
            store.update(cx, |s, cx| s.reconcile_external(&server, cx));
        }
    })
    .detach();
}

/// Une ligne du journal telle que les réglages la montrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalRow {
    pub when: String,
    pub client: String,
    pub what: String,
}

/// Les `max` refus les plus récents, du plus récent au plus ancien.
pub fn refusal_rows(entries: &[RefusalEntry], now_ms: i64, max: usize) -> Vec<RefusalRow> {
    entries
        .iter()
        .rev()
        .take(max)
        .map(|e| RefusalRow {
            when: ago(e.at_ms, now_ms),
            client: if e.client.is_empty() { tr("unknown client", "client inconnu").into() } else { shown_client(&e.client) },
            what: match e.tool {
                Some(tool) => format!("{tool} · {}", refusal_label(e.reason)),
                None => refusal_label(e.reason).into(),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    const NOW: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    fn source(id: &str, repo: &str, state: TaskState) -> SessionSource {
        SessionSource {
            id: id.into(),
            repo: repo.into(),
            state,
            archived: false,
            pending_approvals: 0,
            pending_questions: 0,
            changed_files: None,
            last_activity_ms: None,
            turn: None,
            steerable: false,
        }
    }

    /// L'instantané publié : projets dédoublonnés par dossier, sessions sans projet écartées,
    /// états réduits, rien d'autre que des identifiants, des nombres et des dates.
    #[test]
    fn instantane_reduit() {
        let mut waiting = source("t-2", "/synthetic/Alpha", TaskState::Running);
        waiting.pending_approvals = 2;
        waiting.changed_files = Some(4);
        waiting.last_activity_ms = Some(NOW);
        let mut archived = source("t-3", "/synthetic/beta/", TaskState::Idle);
        archived.archived = true;
        let sessions = [source("t-1", "/synthetic/alpha", TaskState::Idle), waiting, archived, source("t-4", "", TaskState::Running)];
        let snap = control_snapshot(&["/synthetic/alpha".into(), "/synthetic/gamma".into()], &sessions, true, None);
        let keys: Vec<&str> = snap.projects.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["/synthetic/alpha", "/synthetic/gamma", "/synthetic/Alpha", "/synthetic/beta"]);
        assert_eq!(snap.sessions.len(), 3, "la session sans projet n'est jamais publiée");
        assert_eq!(snap.sessions[0].state, SessionState::Idle);
        assert_eq!(snap.sessions[1].state, SessionState::Waiting);
        assert_eq!(snap.sessions[1].project, "/synthetic/Alpha");
        assert_eq!(snap.sessions[1].activity, ActivitySummary { pending_approvals: 2, pending_questions: 0, changed_files: Some(4) });
        assert_eq!(snap.sessions[1].updated_at_ms, Some(NOW));
        assert_eq!(snap.sessions[2].state, SessionState::Archived);
        assert!(snap.complete);
        let mut failed = source("t-5", "/synthetic/alpha", TaskState::Failed);
        failed.pending_questions = 1;
        assert_eq!(control_snapshot(&[], &[failed], false, None).sessions[0].state, SessionState::Failed);
    }

    /// US89 · une session sans projet se reconnaît à son dossier **dans les données du harness**
    /// (`<dataDir>/sessions/<tâche>`) : un vrai projet dont le chemin se termine pareil, ailleurs,
    /// garde ses sessions ; la vraie session sans projet reste exclue. Racine inconnue (pas encore
    /// de statut) : la règle de la liste des sessions (`is_loose`), par prudence.
    #[test]
    fn session_sans_projet_ancree_sur_les_donnees_du_harness() {
        let root = "/anon/Library/kernel";
        let project = source("desk-1797540000000-aaa001", "/anon/work/sessions/desk-1797540000000-aaa001", TaskState::Idle);
        let loose = source("desk-1797534254363-88d157", "/anon/Library/kernel/sessions/desk-1797534254363-88d157", TaskState::Running);
        let loose_slash = source("desk-1797534260746-1f6cec", "/anon/Library/kernel/sessions/desk-1797534260746-1f6cec/", TaskState::Idle);
        let sessions = [project.clone(), loose.clone(), loose_slash.clone(), source("t-4", "", TaskState::Running)];
        let snap = control_snapshot_in(&[], &sessions, true, None, Some(root));
        let keys: Vec<&str> = snap.projects.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["/anon/work/sessions/desk-1797540000000-aaa001"], "le vrai projet reste publié");
        let ids: Vec<&str> = snap.sessions.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(ids, [project.id.as_str()], "seule la session du vrai projet est publiée");
        // Racine écrite à la Windows (simulateur) : même règle.
        let win = source("desk-1", r"C:\Users\kev\.termorcharness\data\sessions\desk-1", TaskState::Idle);
        assert!(control_snapshot_in(&[], std::slice::from_ref(&win), true, None, Some(r"C:\Users\kev\.termorcharness\data\")).sessions.is_empty());
        // Sans racine connue : la règle de la liste des sessions, les deux sont écartées.
        assert!(control_snapshot_in(&[], &[project.clone(), loose], true, None, None).sessions.is_empty());
        assert!(control_snapshot(&[], &[project, win], true, None).sessions.is_empty());
    }

    /// Depuis le store : aucune erreur, aucun titre ni texte de session dans ce qui est publié ;
    /// harness non prêt : résultat incomplet.
    #[test]
    fn instantane_depuis_le_store() {
        let mut store = AgentsStore::empty();
        store.projects = vec!["/synthetic/alpha".into()];
        store.tasks.insert(
            "t-1".into(),
            crate::harness::TaskView {
                task_id: "t-1".into(),
                repo: "/synthetic/alpha".into(),
                engine: "codex".into(),
                account: Some("SECRET-COMPTE".into()),
                instance: String::new(),
                isolation: None,
                state: TaskState::Running,
                error: Some("SECRET-ERREUR".into()),
            },
        );
        let snap = snapshot_from_store(&store);
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].state, SessionState::Running);
        assert!(!snap.complete, "harness pas prêt : incomplet");
        assert_eq!(snap.profile, None, "harness pas prêt : aucun profil, aucune action admise");
        assert_eq!((snap.sessions[0].turn, snap.sessions[0].steerable), (None, false));
        let text = format!("{snap:?}");
        assert!(!text.contains("SECRET") && !text.contains("codex"), "{text}");
        store.link = HarnessLink::Ready;
        let ready = snapshot_from_store(&store);
        assert!(ready.complete);
        assert_eq!(ready.profile, Some(store.draft_profile()), "identité hachée du profil, jamais un chemin");
    }

    /// US89 · T409 · des sessions telles que le Kernel réel les rend, journal anonymisé : la vue
    /// de tâche de `harness_start` capturée sur Kernel 0.6.1 (`proofs/V06-A01/mcp-kernel-061.json`
    /// du run, `$ROOT` remplacé par `/anon`), et deux sessions sans projet dont le dossier est
    /// celui que le Kernel leur crée (`<données>/sessions/<tâche>`, identifiants de la
    /// revérification `verif/lot07.md`). L'instantané ne garde ni moteur, ni compte, ni instance,
    /// ni isolation, ni titre, ni erreur ; le serveur n'en rend ni chemin, ni identifiant brut ;
    /// une session sans projet n'est pas publiée, même avec son dossier à elle.
    #[test]
    fn instantane_reduit_avec_des_sessions_du_kernel_reel() {
        let kernel = [
            r#"{"account": "default", "engine": "codex", "error": null, "instance": "codex", "isolation": "kernel", "repo": "/anon/repo-0", "state": "starting", "taskId": "desk-1797540000000-aaa001"}"#,
            r#"{"account": "default", "engine": "codex", "error": null, "instance": "codex", "isolation": "kernel", "repo": "/anon/repo-1", "state": "starting", "taskId": "desk-1797540000001-bbb002"}"#,
            r#"{"account": "default", "engine": "codex", "error": "Quota épuisé pour ce compte", "instance": "codex", "isolation": "kernel", "repo": "/anon/kernel/sessions/desk-1797534254363-88d157", "state": "idle", "taskId": "desk-1797534254363-88d157"}"#,
            r#"{"account": "default", "engine": "codex", "error": null, "instance": "codex", "isolation": "kernel", "repo": "/anon/kernel/sessions/desk-1797534260746-1f6cec", "state": "running", "taskId": "desk-1797534260746-1f6cec"}"#,
        ];
        let mut store = AgentsStore::empty();
        for raw in kernel {
            let task: crate::harness::TaskView = serde_json::from_str(raw).expect("vue de tâche du Kernel");
            store.catalog = crate::catalog::set_title(&store.catalog, &task.task_id, Some("Titre privé de la session"));
            store.tasks.insert(task.task_id.clone(), task);
        }
        store.link = HarnessLink::Ready;
        let snap = snapshot_from_store(&store);
        // `profile` est l'identité interne du profil, jamais rendue au client.
        let text = format!("{:?} {:?}", snap.projects, snap.sessions);
        for secret in ["codex", "default", "kernel", "Titre", "Quota", "/sessions/", "1797534"] {
            assert!(!text.contains(secret), "« {secret} » dans l'instantané : {text}");
        }
        let projects: Vec<String> = snap.projects.iter().map(|p| p.key.clone()).collect();
        assert_eq!(projects, ["/anon/repo-0", "/anon/repo-1"], "les sessions sans projet ne deviennent pas des projets");
        assert_eq!(snap.sessions.len(), 2);

        // Ce qu'un client autorisé sur les deux projets lit : noms de dossier, identifiants
        // opaques, états ; aucun chemin, identifiant de tâche, moteur, compte ni titre.
        let server = Arc::new(ControlMcp::new());
        server.publish(snap);
        server.set_enabled(true);
        let id = server
            .grant(GrantRequest {
                name: "Assistant".into(),
                projects: projects.iter().cloned().collect(),
                categories: [Category::Projects, Category::Sessions, Category::Activity].into(),
                duration: GrantDuration::UntilClose,
            })
            .unwrap();
        let mut ch = server.channel(&id);
        let mut said = Vec::new();
        for line in [
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_projects","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_sessions","arguments":{}}}"#,
        ] {
            said.push(ch.handle_line(line).expect("une réponse"));
        }
        let sessions: serde_json::Value = serde_json::from_str(&said[2]).unwrap();
        let first = sessions["result"]["structuredContent"]["sessions"][0]["id"].as_str().unwrap().to_string();
        said.push(ch.handle_line(&format!(r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"get_session_status","arguments":{{"session":"{first}"}}}}}}"#)).unwrap());
        let all = said.join("\n");
        assert!(all.contains(r#""name":"repo-0""#) && all.contains(r#""name":"repo-1""#), "{all}");
        assert_eq!(sessions["result"]["structuredContent"]["sessions"].as_array().unwrap().len(), 2, "{all}");
        for secret in ["codex", "default", "kernel", "Titre", "Quota", "/anon", "desk-", "sessions/"] {
            assert!(!all.contains(secret), "« {secret} » rendu au client : {all}");
        }
    }

    /// Le brouillon : l'activité suppose les sessions, les projets sont toujours lisibles, la
    /// durée choisie part telle quelle ; il faut un nom et un projet.
    #[test]
    fn brouillon_vers_autorisation() {
        let mut d = GrantDraft::new();
        assert!(d.sessions && !d.activity);
        assert_eq!(d.duration, DurationChoice::Hour1);
        assert!(!grant_ready(&d));
        d.name = "  Assistant A ".into();
        assert!(!grant_ready(&d));
        d.projects.insert("/synthetic/alpha".into());
        assert!(grant_ready(&d));
        d.activity = true;
        let req = grant_request(&d);
        assert_eq!(req.name, "Assistant A");
        assert_eq!(req.categories, [Category::Projects, Category::Sessions, Category::Activity].into_iter().collect());
        assert_eq!(req.duration, GrantDuration::Minutes(60));
        d.sessions = false;
        assert_eq!(grant_request(&d).categories, [Category::Projects].into_iter().collect(), "activité sans sessions : rien de plus");
        let durations: Vec<GrantDuration> = DurationChoice::ALL.iter().map(|c| c.grant()).collect();
        assert_eq!(durations, [GrantDuration::Minutes(15), GrantDuration::Minutes(60), GrantDuration::Minutes(480), GrantDuration::UntilClose]);
    }

    /// Les textes existent en anglais et en français, pour chaque raison de refus, erreur,
    /// catégorie et durée ; jamais un code brut.
    #[test]
    fn textes_fr_en() {
        for lang in Language::ALL {
            with_language(lang, || {
                let mut seen = HashSet::new();
                for r in RefusalReason::ALL {
                    let l = refusal_label(r);
                    assert!(!l.is_empty() && !l.contains('_'), "{lang:?} {r:?} {l}");
                    assert!(seen.insert(l), "{lang:?} libellé en double : {l}");
                }
                for e in [
                    GrantError::EmptyName,
                    GrantError::NameTooLong,
                    GrantError::DuplicateName,
                    GrantError::NoProject,
                    GrantError::UnknownProject,
                    GrantError::NoCategory,
                    GrantError::InvalidDuration,
                    GrantError::Closed,
                ] {
                    assert!(!grant_error_text(e).is_empty());
                }
                for c in Category::ALL {
                    assert!(!category_label(c).is_empty() && !category_help(c).is_empty());
                }
                for d in DurationChoice::ALL {
                    assert!(!d.label().is_empty());
                }
            });
        }
        with_language(Language::French, || {
            assert_eq!(refusal_label(RefusalReason::MutationRefused), "Action refusée en lecture seule");
            assert_eq!(expiry_text(None, NOW), "jusqu’à la fermeture d’Inser");
            assert_eq!(expiry_text(Some(NOW + 90 * MIN), NOW), "expire dans 1 h 30 min");
        });
        assert_eq!(refusal_label(RefusalReason::MutationRefused), "Action blocked by read-only access");
        assert_eq!(expiry_text(Some(NOW + 12 * MIN), NOW), "expires in 12 min");
        assert_eq!(expiry_text(Some(NOW), NOW), "expired");
    }

    /// La ligne d'un client dit ce qu'il lit, jamais un pouvoir d'agir ; l'usage est chiffré.
    #[test]
    fn lignes_d_un_client() {
        let view = ClientView {
            id: ClientId::from_raw("x_1"),
            name: "A".into(),
            projects: vec!["/synthetic/alpha".into(), "/synthetic/beta".into()],
            categories: vec![Category::Projects, Category::Sessions],
            created_at_ms: NOW - 10 * MIN,
            expires_at_ms: Some(NOW + 50 * MIN),
            status: ClientStatus::Active,
            reads: 0,
            refusals: 0,
            last_read_at_ms: None,
            endpoint: None,
            rights: Vec::new(),
        };
        let label = |k: &str| k.rsplit('/').next().unwrap().to_string();
        assert_eq!(scope_line(&view, label), "Reads alpha, beta · Projects, Sessions");
        assert_eq!(usage_line(&view, NOW), "No reads yet");
        let used = ClientView { reads: 12, refusals: 2, last_read_at_ms: Some(NOW - 3 * MIN), ..view.clone() };
        assert_eq!(usage_line(&used, NOW), "12 reads · last 3 min ago · 2 refusals");
        with_language(Language::French, || {
            assert_eq!(scope_line(&view, label), "Lit alpha, beta · Projets, Sessions");
            assert_eq!(usage_line(&used, NOW), "12 lectures · dernière il y a 3 min · 2 refus");
        });
        for lang in Language::ALL {
            with_language(lang, || {
                let note = read_only_note();
                let verbs: &[&str] = if lang == Language::French { &["créer", "guider", "arrêter"] } else { &["create", "guide", "stop"] };
                for verb in verbs {
                    // Le périmètre ne nomme aucune action ; la note précise les actions soumises à un accord.
                    assert!(!scope_line(&view, label).to_lowercase().contains(verb), "{lang:?}");
                    assert!(!usage_line(&used, NOW).to_lowercase().contains(verb), "{lang:?}");
                    assert!(note.contains(verb), "{lang:?} {note}");
                }
                assert!(note.starts_with(tr("Read only by default.", "Lecture seule par défaut.")));
                assert!(note.contains(tr("never approve", "jamais approuver")), "{lang:?} {note}");
            });
        }
    }

    /// US43 · les textes des droits et des demandes existent en anglais et en français, la
    /// ligne des droits dit « aucune action » par défaut, l'origine est toujours nommée.
    #[test]
    fn textes_des_demandes_externes_fr_en() {
        use inser_core::control_mcp::{ActionRightView, RequestId};
        let request = |kind, state| RequestView {
            id: RequestId::from_raw("r_1"),
            client: ClientId::from_raw("x_1"),
            client_name: "Assistant A".into(),
            kind,
            project: "/synthetic/alpha".into(),
            session: Some("t-1".into()),
            turn: Some(7),
            text: "garde\nl’API".into(),
            created_at_ms: NOW,
            expires_at_ms: NOW + 9 * MIN,
            decided_at_ms: None,
            state,
            result_session: None,
        };
        let mut view = ClientView {
            id: ClientId::from_raw("x_1"),
            name: "A".into(),
            projects: vec!["/synthetic/alpha".into()],
            categories: vec![Category::Projects],
            created_at_ms: NOW,
            expires_at_ms: None,
            status: ClientStatus::Active,
            reads: 0,
            refusals: 0,
            last_read_at_ms: None,
            endpoint: None,
            rights: Vec::new(),
        };
        let label = |k: &str| k.rsplit('/').next().unwrap().to_string();
        assert_eq!(rights_line(&view, label), "May not propose any action");
        view.rights.push(ActionRightView { project: "/synthetic/alpha".into(), action: ActionKind::CreateSession, limit: 3, used: 1 });
        assert_eq!(rights_line(&view, label), "May propose: alpha · Create sessions (1/3)");
        let guide = request(ActionKind::GuideTurn, RequestState::Pending);
        assert_eq!(effect_line(&guide, "alpha", Some("Titre")), "Guide turn 7 of “Titre”");
        assert_eq!(origin_line(&guide), "Proposed by Assistant A (MCP)");
        assert_eq!(excerpt(&guide.text, 80), "garde l’API");
        assert_eq!(excerpt("abcdef", 4), "abc…");
        // Recette RC90 : un nom ou un texte trompeur se voit là où l'on approuve et où l'on retire.
        let trap = RequestView { client_name: "Nord\u{A0}\u{202E}tsE".into(), text: "Supprime\u{202E}eriaf en 12\u{A0}%".into(), ..guide.clone() };
        let shown = r"Nord\u{A0}\u{202E}tsE";
        assert_eq!(origin_line(&trap), format!("Proposed by {shown} (MCP)"));
        assert_eq!(excerpt(&trap.text, 80), "Supprime\\u{202E}eriaf en 12 %");
        assert!(revoke_question(&trap.client_name).starts_with(&format!("Revoke “{shown}”?")));
        with_language(Language::French, || {
            assert_eq!(origin_line(&trap), format!("Proposée par {shown} (MCP)"));
            assert!(revoke_question(&trap.client_name).starts_with(&format!("Retirer « {shown} » ?")));
            assert_eq!(effect_line(&trap, "alpha", Some("Titre\u{202E}x")), "Guider le tour 7 de « Titre\\u{202E}x »");
            let create = request(ActionKind::CreateSession, RequestState::Pending);
            assert_eq!(effect_line(&create, "al\u{200B}pha", None), "Créer une session dans al\\u{200B}pha");
        });
        assert_eq!(request_expiry(&guide, NOW), "expires in 9 min");
        with_language(Language::French, || {
            assert_eq!(rights_line(&view, label), "Peut proposer : alpha · Créer des sessions (1/3)");
            assert_eq!(effect_line(&guide, "alpha", Some("Titre")), "Guider le tour 7 de « Titre »");
            assert_eq!(effect_line(&request(ActionKind::CreateSession, RequestState::Pending), "alpha", None), "Créer une session dans alpha");
            assert_eq!(origin_line(&guide), "Proposée par Assistant A (MCP)");
        });
        for lang in Language::ALL {
            with_language(lang, || {
                let mut seen = HashSet::new();
                for a in ActionKind::ALL {
                    assert!(seen.insert(action_label(a)) && !action_help(a).is_empty(), "{lang:?} {a:?}");
                    assert!(!effect_line(&request(a, RequestState::Pending), "alpha", None).is_empty());
                }
                let mut seen = HashSet::new();
                for r in RequestRefusal::ALL {
                    let t = request_refusal_text(r);
                    assert!(!t.contains('_') && seen.insert(t), "{lang:?} {r:?} {t}");
                }
                for s in [RequestState::Pending, RequestState::Approved, RequestState::Admitted, RequestState::Done, RequestState::Indeterminate] {
                    assert!(!request_state_label(s).is_empty());
                }
                for e in [RightError::UnknownClient, RightError::ProjectOutOfScope, RightError::InvalidLimit, RightError::Closed] {
                    assert!(!right_error_text(e).is_empty());
                }
                for n in LIMIT_CHOICES {
                    assert!(limit_label(n).contains(&n.to_string()));
                }
            });
        }
    }

    /// Le publieur : l'état courant part aussitôt ; ensuite, seulement serveur allumé ; un
    /// deuxième appel n'ajoute pas d'abonnement. Aucune session n'est touchée.
    #[gpui_kit::test]
    fn publieur_suit_le_store(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        let server = Arc::new(ControlMcp::new());
        let store = cx.update(|cx| {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store
        });
        store.update(cx, |s, _| s.projects = vec!["/synthetic/alpha".into()]);
        cx.update(|cx| install_publisher(server.clone(), cx));
        assert_eq!(server.published().projects.len(), 1);
        // Éteint : rien n'est recalculé.
        store.update(cx, |s, cx| {
            s.projects.push("/synthetic/beta".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(server.published().projects.len(), 1);
        server.set_enabled(true);
        cx.update(|cx| install_publisher(server.clone(), cx));
        assert_eq!(server.published().projects.len(), 2, "l'appel publie l'état courant");
        store.update(cx, |s, cx| {
            s.projects.push("/synthetic/gamma".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(server.published().projects.len(), 3);
        let tasks_before = store.read_with(cx, |s, _| s.tasks.len());
        server.shutdown();
        assert_eq!(store.read_with(cx, |s, _| s.tasks.len()), tasks_before);
    }

    /// US89 · la commande à donner au client MCP : l'exécutable d'inser en pont, sans outil
    /// externe ; chemins cités s'ils contiennent une espace ou une apostrophe ; la forme JSON
    /// porte les mêmes mots sans citation.
    #[test]
    fn commande_de_connexion() {
        let program = Path::new("/Applications/Inser.app/Contents/MacOS/inser");
        assert_eq!(
            connect_command(program, Path::new("/tmp/inser-control/ab.sock")).unwrap(),
            "/Applications/Inser.app/Contents/MacOS/inser --control-mcp-bridge /tmp/inser-control/ab.sock"
        );
        assert_eq!(
            connect_command(Path::new("/Users/x/Mes apps/Inser.app/Contents/MacOS/inser"), Path::new("/a b/c'd.sock")).unwrap(),
            r"'/Users/x/Mes apps/Inser.app/Contents/MacOS/inser' --control-mcp-bridge '/a b/c'\''d.sock'"
        );
        let config: serde_json::Value = serde_json::from_str(&connect_config(program, Path::new("/a b/c'd.sock")).unwrap()).unwrap();
        assert_eq!(config, serde_json::json!({ "command": "/Applications/Inser.app/Contents/MacOS/inser", "args": ["--control-mcp-bridge", "/a b/c'd.sock"] }));
        assert!(!connect_command(program, Path::new("/a")).unwrap().contains("nc "));
    }

    /// Le journal se lit du plus récent au plus ancien, borné, avec un nom pour un client inconnu.
    #[test]
    fn journal_lisible() {
        let entries = vec![
            RefusalEntry { at_ms: NOW - 5 * MIN, client: "A".into(), tool: Some("list_sessions"), reason: RefusalReason::OutOfScope },
            RefusalEntry { at_ms: NOW - MIN, client: String::new(), tool: None, reason: RefusalReason::UnknownClient },
        ];
        let rows = refusal_rows(&entries, NOW, 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], RefusalRow { when: "1 min ago".into(), client: "unknown client".into(), what: "Unknown or revoked client".into() });
        assert_eq!(rows[1].what, "list_sessions · Project or session outside the scope");
        assert_eq!(refusal_rows(&entries, NOW, 1).len(), 1);
    }

    #[gpui_kit::test]
    fn profil_suivant_sur_le_meme_projet_exige_un_nouvel_accord(cx:&mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        let server = Arc::new(ControlMcp::new());
        let store = cx.update(|cx| {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store
        });
        store.update(cx, |s, _| {
            s.rpc_protocol = Some(3);
            s.projects = vec!["/synthetic/alpha".into()];
        });
        cx.update(|cx| install_publisher(server.clone(), cx));
        server.set_enabled(true);
        let id = server.grant(GrantRequest {
            name:"Atelier".into(), projects:["/synthetic/alpha".into()].into(),
            categories:[Category::Projects, Category::Sessions].into(),
            duration: GrantDuration::UntilClose,
        }).unwrap();
        cx.update(|cx| install_publisher(server.clone(), cx));
        assert!(server.enabled() && server.clients().len()==1);
        store.update(cx, |s, cx| {
            s.rpc_protocol = Some(1);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!server.enabled());
        assert!(server.clients().is_empty());
        server.set_enabled(true);
        assert!(!server.revoke(&id));
        assert_eq!(server.projects().len(),1);
    }

    #[test]
    fn us43_ne_pas_regrouper_deux_dossiers_posix_distincts() {
        let sessions = [
            source("t-1", "/synthetic/Atelier", TaskState::Idle),
            source("t-2", "/synthetic/atelier", TaskState::Idle),
        ];
        let snap = control_snapshot(&[], &sessions, true, None);
        assert_eq!(snap.projects.len(), 2);
        assert_ne!(snap.sessions[0].project, snap.sessions[1].project);
        assert_eq!(control_project_key("/synthetic/Atelier/"), control_project_key("/synthetic/Atelier"));
        assert_eq!(control_project_key(r"C:\Atelier"), control_project_key("c:/atelier/"));
        let server = ControlMcp::new();
        server.publish(snap);
        server.set_enabled(true);
        let id = server.grant(GrantRequest {
            name: "Test".into(),
            projects: ["/synthetic/Atelier".into()].into(),
            categories: [Category::Projects, Category::Sessions].into(),
            duration: GrantDuration::UntilClose,
        }).unwrap();
        assert!(server.set_action_right(&id, "/synthetic/atelier", ActionKind::SendMessage, Some(1)).is_err());
        assert!(server.set_action_right(&id, "/synthetic/Atelier", ActionKind::SendMessage, Some(1)).is_ok());
    }
}
