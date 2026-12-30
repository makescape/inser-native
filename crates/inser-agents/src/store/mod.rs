//! Le store du mode Agents (port de `store.ts`, `useAgents`) : l'état termorcharness reçu par le
//! [`HarnessClient`] (tâches, transcripts, cartes, changements, réglages lus) et l'état de vue
//! (board ou volets, disposition, historique, largeurs). Aucune donnée en dur : tout vient de
//! `subscribe`, `transcript` et `changes`.
//!
//! Une seule entité, globale : [`AgentsStore::global`]. Chaque action est une méthode
//! `&mut self, …, cx: &mut Context<Self>` ; une action asynchrone rend une `Task<…>` qu'on peut
//! attendre ou `detach()`. Chaque changement appelle `cx.notify()` et émet
//! [`AgentsEvent::Changed`] ; les vues s'abonnent par `cx.observe(&store, …)` (ou
//! `cx.subscribe` pour les événements précis : [`AgentsEvent`]).
//!
//! Les réponses d'une connexion abandonnée (`generation` dépassée) sont ignorées, comme dans
//! l'original.

use inser_core::i18n::tr;

pub(crate) mod approvals;
pub mod attachment;
pub mod compact;
mod connect;
pub(crate) mod device_message;
mod engine;
mod extensions;
mod fresh;
mod managed;
mod memory;
mod policy;
pub use rewrite::RewriteWith;
pub use managed::ManagedChoice;
mod native_import;
pub use native_import::Continuation;
pub mod history;
mod goals;
pub mod inbox;
mod lineage;
mod panes;
mod pr_ci;
pub(crate) mod preview;
mod pure;
mod questions;
mod queue;
mod relay;
mod rewrite;
pub mod roots;
mod scheduled;
mod sessions;
mod settings;
mod types;

#[cfg(test)]
mod tests;

pub use attachment::{RemoteDraft, RemoteWork};
pub use approvals::{plan_reading, recorded_decision};
pub use engine::*;
pub use connect::StartOutcome;
pub use pr_ci::{CiDriver, CiFollow};
pub use goals::GoalTrack;
pub use questions::QuestionDraft;
pub use relay::{QuotaOffer, RelayTarget};
pub use relay::preview::{
    AffectedMessage, MessageFate, Omission, PreparedContext, RelayDecision, RelayKind, RelayPreview, RelayRefusal, RelaySide,
    SUMMARY_MAX_BYTES, ThreadSummary, mask_account, stale_text as relay_stale_text, summarize as relay_summary,
};
pub use sessions::comparison::comparison_refusal;
pub use sessions::{ChildLinks, KeptSession, PrMark, PrMarkState, WorktreesTarget, home_of, kept_reason};
pub use pure::*;
pub use types::*;
pub use extensions::{CatalogKey, Catalogs, ExtensionOp, ExtensionsSlot, RemoteServer, SignIn, SignPhase, remote_servers};
pub use memory::{MemoryOp, MemorySlot};
pub use policy::{AuditSlot, PolicySlot, Standing};

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use futures::future::Shared;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use indexmap::IndexMap;

use crate::catalog::{CATALOG_KEY, Catalog, PROJECTS_KEY, parse_catalog};
use crate::compose::queue::SessionQueue;
use crate::derive::{DisplayState, display_state};
use crate::harness::*;
use crate::persist;
use crate::settings::follow::ActivityItem;
use crate::settings::pages::SettingsPage;
use crate::toasts::{ToastAction, ToastOptions, Tone};
use crate::usage::{UsageSlot, UsageTarget, choosable_accounts, effective_account, task_account};
use crate::usage_summary::{USAGE_PREFS_KEY, UsagePrefs, parse_usage_prefs};

/// Ce que la fenêtre retrouve après un rechargement : la vue, les volets ouverts et les largeurs.
pub const SCREEN_KEY: &str = "inser.agents.screen";

/// Méthodes retirées d'orcharness (assemblage, budget partagé) : appelées seulement si
/// l'inventaire du harness les cite ([`AgentsStore::harness_announces`], AC-5.1).
pub const ANNOUNCED_ONLY: [&str; 3] = ["harness_plan_assembly", "harness_budget_pool", "harness_budget_set"];

/// Événements du store. `Changed` suit chaque changement d'état ; les autres disent un fait
/// précis à qui veut y réagir (défilement du fil, sons, focus…).
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum AgentsEvent {
    /// L'état a changé (tout champ).
    Changed,
    /// Une update du harness vient d'être appliquée.
    Update(Update),
    /// Le lien avec le harness a changé (`link`).
    LinkChanged(HarnessLink),
    /// Une session a été ouverte dans un volet (`open_session`).
    SessionOpened(String),
    /// La session est déjà dans une autre fenêtre, à ramener au premier plan.
    FocusDetached(String),
    /// La fenêtre propriétaire doit montrer le fil, puis sa première décision en attente.
    RevealDecision(String),
    /// L’alerte désigne une demande précise et sa révision.
    RevealRequest(crate::attention::AttentionKey),
    /// Une citation rouverte ou le tour d'un sous-agent. Seul le fil de `task` montre l'entrée `seq`
    /// ([`AgentsStore::reveal_entry`], prise une fois par [`AgentsStore::take_reveal`]).
    RevealEntry { task: String, seq: i64 },
    /// Une commande du fil détaché ouvre une page de la fenêtre principale.
    FocusMain,
    /// La fenêtre qui possède le fil pilote aussi son panneau de contexte.
    DetachedContext { task_id: String, open: bool },
    /// Une session a quitté la fenêtre (supprimée par le harness).
    SessionRemoved(String),
}

/// Ce que le fil fait d'une demande de révélation prise ([`AgentsStore::take_reveal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryReveal {
    /// L'entrée est dans le transcript chargé : défiler jusqu'à elle.
    Found(i64),
    /// Le transcript chargé ne la contient pas (compactée, retirée, autre époque) : le fil
    /// reste où il est et le dit.
    Missing(i64),
    /// Le message qui ouvre le tour d'un sous-agent. Absent si la fiche a changé.
    Parent { turn: u32, seq: Option<i64> },
}

/// La lecture des moteurs (`harness_engines`) de la connexion en cours.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EnginesRead {
    /// Pas encore lus, ou relus en ce moment.
    #[default]
    Pending,
    /// Lus : la liste peut être vide.
    Loaded,
    /// Refusés : le détail est déjà expurgé ([`crate::defaults::engines_error_detail`]).
    Failed(String),
}

/// Un enregistrement de la configuration d'un moteur, numéroté à son envoi
/// ([`AgentsStore::begin_engine_save`]) sur la connexion d'alors : sa réponse
/// ([`AgentsStore::engine_save_applied`]) est écartée si la connexion a changé ou si un
/// enregistrement envoyé après lui a déjà été appliqué.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineSave {
    engine: String,
    generation: u64,
    revision: u64,
}

/// Ce qu'il faut fermer avant de lâcher le dossier d'une session (ses terminaux) : rend la tâche
/// à attendre. Inscrit par [`AgentsStore::on_session_release`].
pub type ReleaseHook = Rc<dyn Fn(String, &mut App) -> Task<()>>;

#[derive(PartialEq)]
struct MeasuredTurns {
    index: TurnChangesIndex,
    proof: VerifiedSessionFolder,
}

impl MeasuredTurns {
    fn matches(&self, id: &str, origin: &str, folder: &str) -> bool {
        self.proof.task_id == id && self.proof.origin == origin && self.proof.folder == folder
            && u64::try_from(self.proof.created) == Ok(self.index.created)
            && u64::try_from(self.proof.created_ms) == Ok(self.index.created_ms)
    }
}

/// L'état hors de la vue : abonnement, lectures en cours, générations.
#[derive(Default)]
struct Runtime {
    /// Session confiée à une autre fenêtre → dépôt d'origine. Survit à une coupure du lien.
    detached: HashMap<String, String>,
    /// Une seule destination par fil, citation ou tour parent.
    reveals: HashMap<String, sessions::PendingReveal>,
    sent_quotes: HashMap<String, queue::Quotes>,
    /// Uniquement pour rattacher une citation à son tour Bash. Ne vaut pas
    /// annonce de l’admission Kernel, des relais ou des créations.
    bash_quote_admission: bool,
    /// Dernière source identifiée. L'abonnement actif est, lui, oublié dès la coupure.
    session_source: Option<connect::SessionSource>,
    subscription: Option<Subscription>,
    promoting: bool,
    #[cfg(target_os = "macos")]
    projection: connect::projection::Projection,
    pending_reads: Vec<Shared<Task<()>>>,
    connected_to: Option<HarnessClient>,
    /// Le transport sans décision d'écriture, encore consultable en liaison perdue.
    service_guard: Option<std::sync::Arc<dyn HarnessTransport>>,
    connecting: Option<Shared<Task<()>>>,
    /// La lecture des moteurs en vol et sa génération : un second appui la rejoint.
    engines_reading: Option<(u64, Shared<Task<()>>)>,
    /// Génération de connexion : une réponse d'une connexion abandonnée est ignorée.
    generation: u64,
    /// US90 · la génération de la connexion dont un statut lu a annoncé l'origine d'un message
    /// (voir [`AgentsStore::message_origin_shown`]).
    origin_announced: Option<u64>,
    /// L'attente avant un nouvel essai d'abonnement : annulée, elle finit tout de suite.
    retry_wait: Option<futures::channel::oneshot::Sender<()>>,
    /// La notification de la dernière perte de lien (« Relancer ») : retirée quand le harness
    /// redevient prêt, son échec n'ayant plus lieu d'être.
    lost_toast: Option<u64>,
    /// Les updates reçues avant le snapshot sont rejouées après lui.
    ready: bool,
    /// Les anciens coordinateurs proposaient l'assemblage sans annoncer workersProtocol.
    legacy_workers: bool,
    /// Le daemon Bash peut répondre aux lectures sans disposer de l'isolation requise.
    bash_unavailable: bool,
    /// Le harness des sessions change : voir [`AgentsStore::switching_harness`].
    switching: bool,
    /// Les comptes et leur usage ont été lus une première fois sur ce lien (ou refusés).
    meters_read: bool,
    early: Vec<(Option<u64>, HarnessEvent)>,
    loading_transcripts: HashMap<String, (u64, Shared<Task<()>>)>,
    /// Une seule relecture en attente si plusieurs outils Bash finissent pendant la lecture.
    dirty_bash_transcripts: HashSet<String>,
    /// La présence de la clé confirme la prise en charge pour cette session Bash,
    /// y compris à la révision zéro. À oublier à chaque changement de lien.
    conversation_revisions: HashMap<String, u64>,
    next_transcript_read: u64,
    /// La sélection de modèle peut arriver après la première lecture du travailleur.
    mode_reads: HashMap<String, u64>,
    next_mode_read: u64,
    /// La lecture de la session et celle d'un moteur choisi peuvent se croiser.
    opencode_reads: HashMap<String, engine::OpenCodeReads>,
    /// La fin d'un tour ou une restauration peut invalider une lecture déjà en vol.
    loading_changes: HashMap<String, u64>,
    next_changes_read: u64,
    changes_revisions: HashMap<String, u64>,
    measured_turns: HashMap<String, MeasuredTurns>,
    transcript_resets: HashMap<String, i64>,
    transcript_revisions: HashMap<String, i64>,
    harness_titles: HashMap<String, String>,
    kernel_roles: HashMap<String, KernelRole>,
    /// Travailleurs inconnus en cours de lecture, et le dernier état reçu de chacun.
    adopting: HashSet<String>,
    seen_states: HashMap<String, (TaskState, Option<String>)>,
    /// Les sessions des règles programmées.
    rules: scheduled::RuleSessions,
    loading_models: HashSet<String>,
    /// Réglages de moteur en cours de lecture, avec la génération qui les lit : la fin d'une
    /// lecture d'une connexion abandonnée ne libère pas celle de la connexion suivante.
    loading_setup: HashMap<String, u64>,
    /// Réglages de moteur à relire dès la fin de la lecture en vol de la même génération : elle
    /// est partie avant un enregistrement de leur configuration.
    setup_again: HashMap<String, u64>,
    /// Les enregistrements de chaque moteur sur la connexion en cours : demandés, appliqués, et
    /// l'état activé que le dernier appliqué a confirmé.
    engine_saves: HashMap<String, settings::EngineSaves>,
    /// Numéro de la prochaine lecture des moteurs (croissant, jamais remis à zéro) : une lecture
    /// partie avant un enregistrement appliqué ne dit pas son état activé.
    next_engines_read: u64,
    /// Génération et numéro de la dernière lecture des moteurs publiée : une lecture partie
    /// avant elle, sur la même connexion, ne remplace pas sa liste.
    engines_applied: Option<(u64, u64)>,
    /// Limite voulue pour chaque moteur pendant qu'une autre s'enregistre : la dernière gagne.
    wanted_limits: HashMap<String, Option<u32>>,
    loading_places: bool,
    /// Moteurs dont la mise à jour est suivie.
    following_updates: HashSet<String>,
    /// `harness_install_cancel` demandé : l'échec qui suit n'est pas une erreur.
    install_cancelled: bool,
    /// La lecture de l'usage dans le temps en cours ; `true` dedans : une relecture est demandée après.
    summary_read: Option<Rc<Cell<bool>>>,
    /// Lectures de compte (`harness_account`) en cours, par compte : les compteurs et les réglages
    /// des moteurs les partagent.
    usage_reads: HashMap<String, settings::AccountRead>,
    /// Dernière lecture de compte de chaque fournisseur : une à la fois.
    usage_chains: HashMap<String, settings::AccountRead>,
    /// Numéro de la prochaine lecture de compte (croissant, jamais remis à zéro).
    next_account_read: u64,
    /// La file gardée a été relue du stockage local.
    queue_loaded: bool,
    queue_profile: Option<String>,
    /// Une surveillance par clé, détenue seulement pendant l'attente de cette entrée.
    queue_checks: HashMap<String, Rc<crate::review::actions::correction::Confirmed>>,
    /// La relecture de la file a échoué : notifié une fois, rien ne part seul d'ici sa réussite.
    queue_read_failed: bool,
    /// Annuler et rétablir le dernier tour (US05) : l'édition de chaque session.
    history: history::HistoryRuntime,
    /// Files dont la suspension écrite peut différer de celle en mémoire (écriture refusée) :
    /// la prochaine écriture la réécrit.
    unsure_holds: HashSet<String>,
    #[cfg(test)]
    revoke_after_pause_failure: bool,
    /// Suspensions demandées (Stop, archivage) pendant que la file gardée était illisible :
    /// posées sur la file relue dès sa relecture, avant tout envoi.
    pending_holds: HashMap<String, crate::compose::queue::Hold>,
    /// L'admission du dernier message parti de chaque session (`id`, issue) : un refus de
    /// quota n'est rapporté à ce message qu'une fois sa réponse connue.
    admissions: HashMap<String, (String, relay::Admission)>,
    /// Refus de quota relus avant la réponse à l'envoi de leur message : `(génération, erreur)`,
    /// réexaminés à son admission.
    deferred_quota: HashMap<String, (u64, String)>,
    /// Le dernier refus de quota traité par session (`seq` au journal) : jamais deux relais pour lui.
    quota_seen: HashMap<String, i64>,
    /// Messages incertains en cours de vérification.
    verifying: HashSet<String>,
    /// Le modèle et l'effort montrés pour chaque moteur quitté au compositeur d'une session.
    engine_picks: EnginePicks,
    /// Les volets et le changement de mode partagent ce verrou jusqu'à `cardClosed`.
    answering: HashSet<String>,
    /// Ce que ce poste a répondu, pour le dire aux appareils associés.
    answers: approvals::device::Answers,
    /// Les questions sont indépendantes des autorisations, y compris en accès complet.
    answering_questions: HashSet<String>,
    question_errors: HashMap<String, String>,
    /// La dernière lecture d'une question en veille, invalidée à sa clôture.
    question_reads: HashMap<String, u64>,
    next_question_read: u64,
    /// La dernière relecture des propositions de plan demandée par session : une plus ancienne
    /// qui répond après elle est ignorée.
    plan_reads: HashMap<String, (u64, Shared<Task<()>>)>,
    next_plan_read: u64,
    plan_profile: Option<String>,
    plan_writer: Option<bool>,
    plan_files: HashMap<String, Result<Option<String>, String>>,
    /// Tâches dont `harness_start` est en vol (vue provisoire), et celles arrêtées entre-temps.
    starting: HashSet<String>,
    starting_drafts: HashMap<String, DraftSlot>,
    stop_after_start: HashSet<String>,
    /// Échap demandé jusqu'à la fin du tour, même quand la file était vide au moment du Stop.
    user_stops: HashSet<String>,
    /// Abonnements dont le quota est épuisé, par clé de compteur (`store::relay`).
    used_up: HashMap<String, relay::UsedUp>,
    /// Le message du tour en cours de chaque session, pour le renvoyer sur un autre compte.
    sent: HashMap<String, Rc<relay::SentMessage>>,
    /// L'état Idle peut précéder la réponse au Stop de cette tâche. Aucun tour suivant
    /// ne doit partir tant que cet appel risque encore de l'arrêter.
    stop_calls: HashMap<String, Shared<Task<connect::StopAck>>>,
    /// La veille de vivacité du lien (`watch_liveness`) et la notification « ne répond pas ».
    liveness: Option<Task<()>>,
    unresponsive_toast: Option<u64>,
    release_hooks: Vec<(u64, ReleaseHook)>,
    next_hook: u64,
    /// Ce qui a été écrit dans le stockage (catalogue, projets, écran) : rien n'est réécrit sans changement.
    saved_catalog: Option<Catalog>,
    saved_projects: Option<Vec<String>>,
    saved_screen: Option<serde_json::Value>,
    /// Guidage : profil de ce lien, moteurs qui l'ont refusé, appels en vol.
    steer: queue::SteerRuntime,
    fresh: fresh::FreshContexts,
    /// Réduction du contexte : tentatives en vol sur ce lien, méthode refusée.
    compact: compact::CompactRuntime,
    /// Liaison effective par profil et tâche, indépendante du cache des PR lues.
    pr_bindings: HashMap<(String, String), PrBinding>,
    /// La PR que la liste montre pour chaque session, lue une fois (`AgentsStore::pr_mark`).
    pr_marks: std::cell::RefCell<HashMap<(String, String), Option<PrMark>>>,
    /// Chaque préparation garde son signal jusqu’à son remplacement ou son abandon.
    pr_head_checks: Vec<PrHeadCheck>,
    /// US12 : suivis des contrôles GitHub, partagés entre fenêtres (`store::pr_ci`).
    ci: pr_ci::CiWatches,
}

#[derive(Default)]
struct PrBinding {
    revision: u64,
    last_choice: u64,
    automatic: Option<(String, String, inser_core::session_panel::pr_link::LinkOrigin)>,
}

/// Portée d’une lecture distante, indépendante de la fiche qui la lance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrHeadRead {
    task_id: String,
    project: Option<String>,
    profile: String,
    epoch: u64,
    revision: u64,
}

#[derive(Debug)]
pub(crate) enum PrHeadChange {
    Moved,
    Unreadable(String),
}

struct PrHeadCheck {
    scope: PrHeadRead,
    key: crate::review::actions::correction::CorrectionKey,
    refusal: std::rc::Weak<std::cell::OnceCell<PrHeadChange>>,
}

/// Le store du mode Agents. Champs publics en lecture ; on les change par les méthodes.
pub struct AgentsStore {
    // ---------- données venues du harness (remises à zéro par `disconnect`) ----------
    pub connected: bool,
    pub link: HarnessLink,
    /// Tâches connues, dans l'ordre d'arrivée.
    pub tasks: IndexMap<String, TaskView>,
    pub logs: HashMap<String, TaskLog>,
    /// Cartes ouvertes, par id, dans l'ordre d'arrivée.
    pub cards: IndexMap<String, Card>,
    /// Questions interactives en attente, par identifiant de demande.
    pub questions: IndexMap<String, QuestionRequest>,
    pub changes: HashMap<String, ChangesSlot>,
    pub meta: HashMap<String, TaskMeta>,
    pub engines: Vec<EngineDescriptor>,
    /// Où en est la lecture de [`Self::engines`] : en cours, lue (même vide) ou refusée.
    pub engines_read: EnginesRead,
    /// Ceux du Kernel lancé à côté de Bash ([`Self::settings_engines`]).
    pub machine_engines: Vec<EngineDescriptor>,
    /// Le harness Bash accepte une session sans projet (`noProjectProtocol`).
    pub bash_no_project: bool,
    /// Les sessions Bash joignent les serveurs MCP des réglages.
    pub bash_mcp: bool,
    /// Le compositeur d'une session Bash offre ce que celui du Kernel offre ([`Self::text_only`]).
    pub bash_composer: bool,
    /// Les moteurs que Bash lance sur un compte des réglages, en plus de Claude Code
    /// ([`Self::session_accounts`]).
    pub bash_account_engines: Vec<String>,
    /// Le proxy Bash sait limiter Yolo au registre npm public sur le port 443.
    pub bash_npm_registry: bool,
    /// Bash sait supprimer une session (`deleteProtocol`) ; un daemon plus ancien, non.
    pub bash_delete: bool,
    /// Il garde alors un worktree qui contient du travail inachevé (`deleteProtocol` 2).
    pub bash_keeps_work: bool,
    /// Le fil d'une session Bash peut avoir des sous-agents, donc l'onglet Agents (`subagentsProtocol`).
    pub bash_subagents: bool,
    /// Les méthodes que le harness connecté offre (`server_methods`) ; `None` tant qu'elles ne
    /// sont pas lues, ou sous le harness simulé : tout est alors supposé offert, sauf
    /// [`ANNOUNCED_ONLY`], qui exige une annonce explicite.
    pub harness_methods: Option<HashSet<String>>,
    /// Point de reprise à la dernière synchronisation complète du profil persistant.
    pub service_link: Option<inser_core::harness::service::Connection>,
    /// Changement observé, à annoncer aussi si la relecture échoue.
    pub service_restarted: bool,
    /// Daemon orcharness-bash reconnu dans le statut de cette connexion.
    pub bash: bool,
    /// Ce qu'inser a lancé pour cette connexion (Kernel ou Bash, sa version, pourquoi Bash
    /// choisi n'a pas pu servir) ; `None` sous le harness simulé, ou avant la connexion.
    pub harness_launch: Option<crate::harness::core::Launched>,
    /// Catalogue `harness_models` de chaque moteur (clé [`catalog_key`]), chargé à la demande.
    pub models: HashMap<String, Vec<ModelInfo>>,
    /// Erreur du dernier chargement du catalogue d'un moteur (son catalogue est alors vide).
    pub model_errors: HashMap<String, String>,
    /// Programme et comptes de chaque moteur, chargés à l'ouverture des réglages.
    pub setup: BTreeMap<String, EngineSetup>,
    pub providers: ProvidersSlot,
    pub mcp: McpSlot,
    pub places: PlacesSlot,
    /// Budget partagé, par tâche coordinatrice.
    pub budgets: HashMap<String, PoolSlot>,
    pub trust: TrustSlot,
    pub memory: MemorySlot,
    pub policy: PolicySlot,
    pub extensions: ExtensionsSlot,
    pub(crate) catalogs: Catalogs,
    /// Indépendants du cache de la page Confiance, vidé à chaque reconnexion.
    pub(crate) preview: preview::Inventory,
    pub flags: FlagsSlot,
    pub fallbacks: FallbacksSlot,
    pub secrets: SecretsSlot,
    pub schedules: SchedulesSlot,
    /// Usage des comptes lus pour les compteurs, par `usage_key`.
    pub usage: HashMap<String, UsageSlot>,
    /// Comptes de chaque moteur à comptes : un compteur chacun (`meters_of`).
    pub meter_accounts: BTreeMap<String, Vec<ListedAccount>>,
    pub usage_history: UsageHistory,
    /// Sessions dont la suppression attend la réponse du harness.
    pub deleting: HashSet<String>,
    /// Version du protocole annoncé par le harness connecté.
    pub rpc_protocol: Option<u32>,
    /// Valable seulement pour cette connexion, croisé avec son inventaire de méthodes.
    pub session_protocols: SessionProtocols,
    /// `goalProtocol` de `harness_status`, lu à la connexion.
    pub goal_protocol: Option<u32>,
    /// La découverte des travailleurs et la commande des plans sont indépendantes.
    pub workers_protocol: Option<u32>,
    pub agent_stops: crate::thread::agents::AgentStops,
    pub plan_control_protocol: Option<u32>,
    pub card_payload_protocol: Option<u32>,
    pub card_write_diff_protocol: Option<u32>,
    /// L'hôte ouvre des dossiers supplémentaires avec des droits par dossier.
    pub rooted_starts: bool,
    /// Sessions à droits par dossier et annulations en cours ([`roots`]).
    pub folders: roots::Folders,
    pub denial_note_protocol: Option<u32>,
    /// `engineSwitchProtocol` de `harness_status`, lu à la connexion : `None` tant qu'il ne l'est
    /// pas, `Some(0)` s'il est absent (harness trop ancien) ou le statut illisible.
    pub engine_switch_protocol: Option<u32>,
    /// Les changements de moteur repris (`reverted`) de chaque session, par `seq` de leur notice :
    /// l'erreur que le fil montre à leur place.
    pub engine_reverts: HashMap<String, BTreeMap<i64, String>>,
    /// L'objectif de chaque session.
    pub goals: HashMap<String, GoalSlot>,
    /// La proposition de plan de chaque session et la décision en cours, pour toutes ses vues.
    pub plans: HashMap<String, PlanSlot>,
    /// La note de révision de chaque session, gardée à part du plan affiché et d'un lien à l'autre.
    plan_notes: HashMap<String, String>,
    /// Accord, définition demandée, incertitude et preuves de l'objectif de chaque session
    /// (US29). Gardé à la reconnexion : l'état, lui, est toujours relu auprès de l'hôte.
    pub goal_tracks: HashMap<String, GoalTrack>,

    // ---------- état de la fenêtre ----------
    /// Sessions dont le premier objectif a passé la confirmation (en mémoire).
    pub goals_confirmed: HashSet<String>,
    /// Les derniers faits reçus du harness depuis l'ouverture de la fenêtre (page Activité).
    pub activity: Vec<ActivityItem>,
    pub view: View,
    /// Vue rendue à la fermeture des réglages.
    pub last_view: WorkView,
    pub settings_page: SettingsPage,
    /// Le drapeau que la page Développement doit amener en vue ; elle le prend une fois.
    pub settings_flag: Option<String>,
    /// Écrans quittés (le dernier en fin de liste) et ceux qu'on peut retrouver après un retour.
    pub past: Vec<Screen>,
    pub future: Vec<Screen>,
    /// Moteurs dépliés sous « Agents » dans la navigation des réglages.
    pub settings_engines_open: bool,
    pub layout: Layout,
    /// Les tâches seules, dans l’ordre de lecture. Les brouillons ont leurs propres clés.
    pub panes: Vec<String>,
    draft_panes: Vec<DraftPane>,
    other_draft_repos: BTreeMap<DraftSlot, String>,
    /// Voir [`AgentsStore::active_project`].
    pane_project: Option<PaneProject>,
    /// Part de la largeur réservée au volet gauche. Sans choix, les deux volets sont égaux.
    pub pane_left_ratio: Option<f64>,
    /// Index du volet actif.
    pub active: usize,
    pub nav_open: bool,
    /// Le panneau de contexte : gardé dans l'écran (`contextOpen`), fermé au premier lancement.
    pub context_open: bool,
    pub nav_width: f64,
    /// Le défaut suit le template jusqu'au premier réglage de la poignée.
    nav_width_chosen: bool,
    /// Largeur choisie à la poignée ; `None` tant qu'elle ne l'a jamais été : le panneau prend
    /// alors la moitié de la place (`inser_agents_shell::view::context_width`).
    pub context_width: Option<f64>,
    pub changes_focus: Option<ChangesFocus>,
    /// Abonnement en cours depuis qu'il est prêt : change à chaque relance (clé de relecture des écrans).
    pub epoch: u64,
    /// Le projet du fil à venir ; `None` : sans projet.
    pub draft_repo: Option<String>,
    /// Titres choisis, épingles, non lues, archives.
    pub catalog: Catalog,
    /// Les files des sessions ; une session sans message n'y est pas.
    pub queues: BTreeMap<String, SessionQueue>,
    /// Le message parti de chaque session, affiché avant que le transcript le porte.
    pub echoes: HashMap<String, Echo>,
    /// Le guidage du tour en cours (US01) : intentions gardées, journaux relus, résultats.
    pub steering: Steering,
    /// La réduction du contexte (US03) : tentative, échantillons datés et résultat, par session.
    pub compaction: compact::Compactions,
    /// Le mode choisi au compositeur et pas encore envoyé (il part avec le message suivant).
    pub mode_choice: HashMap<String, PermissionMode>,
    /// Quota épuisé : l'abonnement que le compositeur propose pour la suite.
    pub quota_offers: HashMap<String, QuotaOffer>,
    /// Le moteur choisi au compositeur pour le prochain message (voir `store::engine`). Gardé
    /// d'un lien à l'autre : un daemon redémarré entre le choix et l'envoi ne le perd pas.
    pub engine_choice: HashMap<String, EngineChoice>,
    /// Aperçu de relais (US04) : version par session, avancée à chaque changement du choix de
    /// moteur, de l'offre de quota ou de la file. Un aperçu lu avant ne se confirme plus.
    pub relay_epochs: HashMap<String, u64>,
    /// Les sessions dont un nouveau fil, préparé par l'aperçu, est en cours de départ.
    pub relay_threads: HashSet<String>,
    /// La réponse en flux d'un tour coupé par la perte du harness : elle reste affichée là où elle
    /// est arrivée (après l'entrée `after_seq`), le harness ne l'ayant jamais écrite.
    pub cut: HashMap<String, CutReply>,
    /// Depuis quand (ms) le harness, connecté, ne répond plus à `harness_status` (gelé, saturé).
    pub unresponsive: Option<i64>,
    pub session_query: String,
    /// Projets auxquels la liste se limite (`folder_key`, `""` : sans projet) ; aucun : tous.
    pub project_filter: Vec<String>,
    /// Projets ajoutés (« Ajouter un projet »), gardés même sans session.
    pub projects: Vec<String>,
    pub palette_open: bool,
    pub palette_page: crate::palette::PalettePage,
    pub adding_project: bool,
    /// La fenêtre de `/wt`, ouverte pour ce dossier.
    pub worktrees: Option<WorktreesTarget>,
    /// Les copies laissées par des sessions supprimées, montrées jusqu'à la fermeture de leur fenêtre.
    pub kept_copies: Vec<KeptSession>,
    /// Le dossier dont « Publier » est ouvert ([`AgentsStore::open_delivery`]).
    pub delivery: Option<crate::review::delivery::Source>,
    /// Le dossier (sa clé) d'où partira chaque worktree annoncé, et son nom.
    staged_worktrees: BTreeMap<DraftSlot, (String, String)>,
    managed_drafts: managed::ManagedDrafts,
    continuations: native_import::Continuations,
    pub usage_prefs: UsagePrefs,
    /// Les sections dépliées au bas de la liste des sessions (template Studio).
    pub open_shelves: Vec<crate::inbox::Shelf>,
    /// Les dernières recherches dans la liste ([`crate::search::remember`]).
    pub recent_searches: Vec<String>,
    /// Le dernier rangement de sessions, quelques secondes.
    pub undo: Option<inbox::Undo>,
    /// La fenêtre principale a le focus : ce qu'elle montre est lu.
    window_focused: bool,
    /// Le rangement de la liste (template Studio), et les projets repliés de l'arbre.
    pub session_grouping: crate::session_list::Grouping,
    pub folded_projects: Vec<String>,
    /// Projets épinglés en tête de l'arbre, par clé.
    pub pinned_projects: Vec<String>,

    /// L'attente avant un nouvel essai d'abonnement, en ms (`LINK_RETRY_MS` ; 0 dans les tests).
    pub link_retry_ms: u64,
    /// Intervalle de relecture des réglages (`SETUP_POLL_MS`).
    pub setup_poll_ms: u64,
    /// Vivacité du lien : un `harness_status` toutes les `.0` ms, sans réponse en `.1` ms le
    /// harness « ne répond pas » (`LIVENESS_MS` ; `None` : pas de veille, dans les tests).
    pub liveness_ms: Option<(u64, u64)>,
    rt: Runtime,
}

impl EventEmitter<AgentsEvent> for AgentsStore {}

struct AgentsGlobal(Entity<AgentsStore>);

impl Global for AgentsGlobal {}

impl AgentsStore {
    #[cfg(test)]
    pub(crate) fn sent_correction(&self, task: &str) -> Option<&str> {
        self.rt.sent.get(task)?.correction.as_deref()
    }

    /// État initial, sans rien lire du stockage : aucune tâche, le fil et son compositeur.
    pub fn empty() -> Self {
        Self {
            connected: false,
            link: HarnessLink::Connecting { attempt: 1 },
            harness_methods: None,
            service_link: None,
            service_restarted: false,
            bash: false,
            harness_launch: None,
            tasks: IndexMap::new(),
            logs: HashMap::new(),
            cards: IndexMap::new(),
            questions: IndexMap::new(),
            changes: HashMap::new(),
            meta: HashMap::new(),
            engines: Vec::new(),
            engines_read: EnginesRead::Pending,
            machine_engines: Vec::new(),
            bash_no_project: false,
            bash_mcp: false,
            bash_composer: false,
            bash_account_engines: Vec::new(),
            bash_npm_registry: false,
            bash_delete: false,
            bash_keeps_work: false,
            bash_subagents: false,
            models: HashMap::new(),
            model_errors: HashMap::new(),
            setup: BTreeMap::new(),
            providers: ProvidersSlot::default(),
            mcp: McpSlot::default(),
            places: PlacesSlot::default(),
            budgets: HashMap::new(),
            trust: TrustSlot::default(),
            memory: MemorySlot::default(),
            policy: PolicySlot::default(),
            extensions: ExtensionsSlot::default(),
            catalogs: Catalogs::default(),
            preview: preview::Inventory::default(),
            flags: FlagsSlot::default(),
            fallbacks: FallbacksSlot::default(),
            secrets: SecretsSlot::default(),
            schedules: SchedulesSlot::default(),
            usage: HashMap::new(),
            meter_accounts: BTreeMap::new(),
            usage_history: UsageHistory::default(),
            deleting: HashSet::new(),
            rpc_protocol: None,
            session_protocols: SessionProtocols::default(),
            goal_protocol: None,
            workers_protocol: None,
            agent_stops: Default::default(),
            plan_control_protocol: None,
            card_payload_protocol: None,
            card_write_diff_protocol: None,
            rooted_starts: false,
            folders: Default::default(),
            denial_note_protocol: None,
            engine_switch_protocol: None,
            engine_reverts: HashMap::new(),
            goals: HashMap::new(),
            plans: HashMap::new(),
            plan_notes: HashMap::new(),
            goal_tracks: HashMap::new(),
            goals_confirmed: HashSet::new(),
            activity: Vec::new(),
            view: View::Sessions,
            last_view: WorkView::Sessions,
            settings_page: SettingsPage::default(),
            settings_flag: None,
            past: Vec::new(),
            future: Vec::new(),
            settings_engines_open: true,
            layout: Layout::Cols,
            panes: Vec::new(),
            draft_panes: Vec::new(),
            other_draft_repos: BTreeMap::new(),
            pane_project: None,
            pane_left_ratio: None,
            worktrees: None,
            kept_copies: Vec::new(),
            delivery: None,
            staged_worktrees: BTreeMap::new(),
            managed_drafts: Default::default(),
            continuations: Default::default(),
            active: 0,
            nav_open: true,
            context_open: false,
            nav_width: NAV_WIDTH.initial,
            nav_width_chosen: false,
            context_width: None,
            changes_focus: None,
            epoch: 0,
            draft_repo: None,
            catalog: Catalog::default(),
            queues: BTreeMap::new(),
            echoes: HashMap::new(),
            steering: Steering::default(),
            compaction: compact::Compactions::default(),
            mode_choice: HashMap::new(),
            quota_offers: HashMap::new(),
            engine_choice: HashMap::new(),
            relay_epochs: HashMap::new(),
            relay_threads: HashSet::new(),
            unresponsive: None,
            cut: HashMap::new(),
            session_query: String::new(),
            project_filter: Vec::new(),
            projects: Vec::new(),
            palette_open: false,
            palette_page: crate::palette::PalettePage::Home,
            adding_project: false,
            usage_prefs: UsagePrefs::default(),
            open_shelves: vec![],
            recent_searches: vec![],
            undo: None,
            window_focused: true,
            session_grouping: Default::default(),
            folded_projects: vec![],
            pinned_projects: vec![],
            link_retry_ms: LINK_RETRY_MS,
            setup_poll_ms: SETUP_POLL_MS,
            liveness_ms: Some(LIVENESS_MS),
            rt: Runtime::default(),
        }
    }

    /// L'état initial complété de ce que le stockage garde : écran, catalogue, projets, préférences d'usage.
    pub fn from_storage(storage: &persist::Storage) -> Self {
        let mut s = Self::empty();
        let screen = parse_screen(&storage.get_json(SCREEN_KEY));
        if let Some(v) = screen.view {
            s.view = v;
        }
        if let Some(v) = screen.last_view {
            s.last_view = v;
        }
        if let Some(v) = screen.layout {
            s.layout = v;
        }
        if let Some(v) = screen.panes {
            s.panes = v;
        }
        s.draft_panes = screen.draft_panes;
        // Un écran gardé avant cette règle a pu retenir la copie d'une session.
        s.other_draft_repos = screen.other_draft_repos.into_iter().map(|(slot, repo)| (slot, crate::derive::session_project(repo))).collect();
        if let Some(v) = screen.active {
            s.active = v;
        }
        if let Some(v) = screen.draft_repo {
            s.draft_repo = v.map(crate::derive::session_project);
        }
        s.pane_project = screen.pane_project;
        s.pane_left_ratio = screen.pane_left_ratio;
        if let Some(v) = screen.nav_width {
            s.nav_width = v;
            s.nav_width_chosen = true;
        }
        s.context_width = screen.context_width;
        if let Some(v) = screen.context_open {
            s.context_open = v;
        }
        s.catalog = parse_catalog(&storage.get_json(CATALOG_KEY));
        // Une erreur laisse la barre disponible. La relecture stricte reste
        // obligatoire avant toute modification ou exécution.
        if let Ok(Some(projects)) = storage.projects() {
            s.rt.saved_projects = Some(projects.clone());
            s.projects = projects;
        }
        s.usage_prefs = parse_usage_prefs(&storage.get_json(USAGE_PREFS_KEY));
        s.open_shelves = crate::session_list::parse_kept(&storage.get_json(crate::inbox::SHELVES_KEY));
        s.recent_searches = crate::session_list::parse_kept(&storage.get_json(crate::search::RECENT_KEY));
        s.session_grouping = crate::session_list::parse_kept(&storage.get_json(crate::session_list::GROUPING_KEY));
        s.folded_projects = crate::session_list::parse_kept(&storage.get_json(crate::session_list::FOLDED_PROJECTS_KEY));
        s.pinned_projects = crate::session_list::parse_kept(&storage.get_json(crate::session_list::PINNED_PROJECTS_KEY));
        // Ce qui vient d'être lu n'est pas à réécrire.
        s.rt.saved_catalog = Some(s.catalog.clone());
        s.rt.saved_screen = Some(s.screen_json());
        s
    }

    /// Le store global, créé par [`init`] (ou à la première demande, depuis le stockage en service).
    pub fn global(cx: &mut App) -> Entity<AgentsStore> {
        if let Some(g) = cx.try_global::<AgentsGlobal>() {
            return g.0.clone();
        }
        let storage = persist::storage(cx);
        let entity = cx.new(|_| AgentsStore::from_storage(&storage));
        cx.set_global(AgentsGlobal(entity.clone()));
        entity
    }

    /// Le store global s'il existe déjà.
    pub fn try_global(cx: &App) -> Option<Entity<AgentsStore>> {
        cx.try_global::<AgentsGlobal>().map(|g| g.0.clone())
    }

    /// Remplace le store global (tests).
    pub fn set_global(cx: &mut App, store: Entity<AgentsStore>) {
        cx.set_global(AgentsGlobal(store));
    }

    // ---------- outils internes ----------

    /// Signale un changement : stockage (catalogue, projets, écran), `notify`, `Changed`.
    pub(crate) fn changed(&mut self, cx: &mut Context<Self>) {
        self.persist(cx);
        cx.emit(AgentsEvent::Changed);
        cx.notify();
    }

    /// Un changement qui ne touche ni le catalogue, ni les projets, ni l'écran (un morceau de
    /// réponse en flux) : pas de passage par le stockage, seulement `notify` et `Changed`.
    pub(crate) fn changed_volatile(&mut self, cx: &mut Context<Self>) {
        cx.emit(AgentsEvent::Changed);
        cx.notify();
    }

    fn screen_json(&self) -> serde_json::Value {
        let nav_width = self.nav_width_chosen.then_some(self.nav_width);
        let mut screen = stored_screen_json(&self.screen(), nav_width, self.context_width, self.context_open);
        if let Some(screen) = screen.as_object_mut() {
            if let Some(project) = &self.pane_project {
                screen.insert("paneProject".into(), serde_json::json!(project));
            }
            if let Some(ratio) = self.pane_left_ratio {
                screen.insert("paneLeftRatio".into(), serde_json::json!(ratio));
            }
        }
        screen
    }

    /// Le catalogue des sessions et l'écran sont gardés à chaque changement ; un stockage
    /// indisponible ne gêne rien.
    fn persist(&mut self, cx: &mut Context<Self>) {
        let storage = persist::storage(cx);
        if self.rt.saved_catalog.as_ref() != Some(&self.catalog) {
            let _ = storage.set_json(CATALOG_KEY, &self.catalog);
            self.rt.saved_catalog = Some(self.catalog.clone());
        }
        self.pane_project = self.active_project();
        let screen = self.screen_json();
        if self.rt.saved_screen.as_ref() != Some(&screen) {
            let _ = storage.set_json(SCREEN_KEY, &screen);
            self.rt.saved_screen = Some(screen);
        }
    }

    /// Le client du harness en service.
    pub(crate) fn client(cx: &mut App) -> HarnessClient {
        harness_client(cx)
    }

    /// Une notification (AC-1.6).
    pub(crate) fn toast(cx: &mut App, text: impl Into<String>, tone: Tone) {
        crate::toasts::toast(cx, text.into(), tone, ToastOptions::default());
    }

    /// Une notification avec un bouton qui agit sur le store ; rend son id.
    pub(crate) fn toast_action(
        cx: &mut Context<Self>,
        text: impl Into<String>,
        tone: Tone,
        label: &str,
        run: impl Fn(&mut AgentsStore, &mut Context<AgentsStore>) + 'static,
    ) -> u64 {
        Self::toast_action_for(cx, text, tone, label, None, run)
    }

    /// [`Self::toast_action`] avec une durée (`Some(0)` : reste jusqu'à sa fermeture).
    pub(crate) fn toast_action_for(
        cx: &mut Context<Self>,
        text: impl Into<String>,
        tone: Tone,
        label: &str,
        duration: Option<i64>,
        run: impl Fn(&mut AgentsStore, &mut Context<AgentsStore>) + 'static,
    ) -> u64 {
        let this: WeakEntity<AgentsStore> = cx.weak_entity();
        let run = Rc::new(run);
        let action = ToastAction {
            label: label.to_string(),
            run: Rc::new(move |cx: &mut App| {
                let run = run.clone();
                let _ = this.update(cx, |s, cx| run(s, cx));
            }),
        };
        crate::toasts::toast(cx, text.into(), tone, ToastOptions { action: Some(action), duration })
    }

    /// Une erreur du client, notifiée sans toucher au reste de l'état (AC-1.6).
    pub(crate) fn fail(cx: &mut App, error: impl Into<String>) {
        Self::toast(cx, error, Tone::Error);
    }

    /// L'écran affiché (pour l'historique).
    pub fn screen(&self) -> Screen {
        Screen {
            view: self.view,
            settings_page: self.settings_page.clone(),
            last_view: self.last_view,
            layout: self.layout,
            panes: self.panes.clone(),
            draft_panes: self.draft_panes.clone(),
            other_draft_repos: self.other_draft_repos.clone(),
            active: self.active,
            draft_repo: self.draft_repo.clone(),
        }
    }

    // ---------- sélecteurs ----------

    /// Volets affichés : le premier seulement en disposition « un volet ».
    pub fn shown_panes(&self) -> Vec<String> {
        shown_panes(self.layout, &self.panes)
    }

    /// Les tâches et les derniers diffs restent affichés après une rupture du lien.
    pub fn session_connected(&self, id: &str) -> bool {
        matches!(self.link, HarnessLink::Ready) && self.tasks.contains_key(id)
    }

    /// Nombre de demandes bloquantes, y compris les questions sans carte d'autorisation.
    pub fn pending_requests(&self, id: &str) -> usize {
        self.cards.values().filter(|c| c.task_id == id).count()
            + self.questions.values().filter(|q| q.task_id == id).count()
    }

    /// La dernière réécriture du transcript effectivement relue, même à longueur égale.
    pub fn transcript_revision(&self, id: &str) -> i64 {
        self.rt.transcript_revisions.get(id).copied().unwrap_or_default()
    }

    /// La dernière lecture qui a modifié le diff affiché. Une relecture à l'identique
    /// préserve les confirmations et commentaires déjà ouverts sur cet aperçu.
    pub fn changes_revision(&self, id: &str) -> u64 {
        self.rt.changes_revisions.get(id).copied().unwrap_or_default()
    }

    /// La liste ne vaut que pour la session locale et la dernière lecture confirmée.
    pub fn measured_turns(&self, id: &str) -> Option<&TurnChangesIndex> {
        if !self.harness_offers(TURN_CHANGES_METHOD) || !self.session_connected(id) {
            return None;
        }
        let data = self.changes.get(id)?.data()?;
        let measured = self.rt.measured_turns.get(id)?;
        if data.state != ChangesState::Ready || !measured.matches(id, &self.tasks.get(id)?.repo, &data.repo) {
            return None;
        }
        Some(&measured.index)
    }

    /// La session attend une décision ou une précision.
    pub fn waiting(&self, id: &str) -> bool {
        waiting(&self.tasks, &self.cards, id)
            || (self.tasks.get(id).is_none_or(|t| t.state != TaskState::Closed) && self.question_for(id).is_some())
    }

    /// Les sessions montrées (liste, Board) : sans les archivées ni les chats latéraux.
    pub fn listed_tasks(&self) -> Vec<&TaskView> {
        listed_tasks(&self.tasks, &self.catalog).collect()
    }

    /// Les titres choisis restent prioritaires sur le nom de la mission.
    fn known_title(&self, id: &str) -> Option<&str> {
        self.catalog.get(id).and_then(|entry| entry.title.as_deref())
            .or_else(|| self.rt.harness_titles.get(id).map(String::as_str))
            .or_else(|| match self.rt.kernel_roles.get(id)? {
                KernelRole::Worker { title, .. } => title.as_deref(),
                _ => None,
            })
    }

    /// À défaut de titre, le premier message ou son écho s’il n’est pas encore dans le fil.
    pub fn title_of(&self, id: &str) -> String {
        if let Some(title) = self.known_title(id) {
            return title.to_owned();
        }
        // Un suffixe ressemblant à celui d’un travailleur ne l’emporte pas sur sa création.
        let title = if self.rt.kernel_roles.contains_key(id) {
            crate::derive::task_title(id, self.logs.get(id).map(|l| l.entries.as_slice()))
        } else {
            title_of(&self.catalog, &self.logs, id)
        };
        match self.echoes.get(id) {
            Some(echo) if title == id => echo_title(id, &echo.text),
            _ if title == id && self.tasks.get(id).is_some_and(|t| t.state == TaskState::Failed) => {
                tr("Failed session", "Session en échec").into()
            }
            _ => title,
        }
    }

    /// Le titre là où la place compte (en-tête, dialogue) : entier s'il a été choisi ou rédigé,
    /// coupé tant que c'est le premier message de la session.
    pub fn short_title_of(&self, id: &str) -> String {
        let title = self.title_of(id);
        let settled = self.known_title(id).is_some();
        if settled || title == id { title } else { crate::derive::provisional_title(&title) }
    }

    /// Titre de chaque tâche, par id (`useTitles`).
    pub fn titles(&self) -> HashMap<String, String> {
        self.tasks.keys().map(|id| (id.clone(), self.title_of(id))).collect()
    }

    /// État d'affichage de chaque tâche montrée, par id (`useDisplayStates`).
    pub fn display_states(&self) -> HashMap<String, DisplayState> {
        let asking: HashSet<&str> = self.cards.values().map(|c| c.task_id.as_str())
            .chain(self.questions.values().map(|q| q.task_id.as_str()))
            .collect();
        self.listed_tasks()
            .into_iter()
            .map(|t| (t.task_id.clone(), display_state(t.state, asking.contains(t.task_id.as_str()))))
            .collect()
    }

    /// Les commandes de session ne doivent jamais reprendre un inventaire de réglages
    /// du Kernel lancé à côté de Bash, ni supposer une capacité pendant la reconnexion.
    fn session_method(&self, method: &str, protocol: Option<u32>) -> bool {
        if !self.connected || !matches!(self.link, HarnessLink::Ready) || self.rpc_protocol != Some(4) || protocol != Some(1) {
            return false;
        }
        // Bash n'a pas de `server_methods` (`harness_methods` y décrit le Kernel des réglages) :
        // l'annonce de son statut vaut pour la seule méthode qu'elle nomme.
        if self.is_bash() {
            return crate::harness::client::BASH_ANNOUNCED.contains(&method);
        }
        self.harness_methods.as_ref().is_some_and(|methods| methods.contains(method))
    }

    /// US90 · l'hôte garde l'origine d'un message (`messageOriginProtocol` 1). Sans cette
    /// annonce, `origin` ne part jamais : un hôte plus ancien l'ignorerait sans rien dire.
    pub fn message_origin_offered(&self) -> bool {
        self.connected && matches!(self.link, HarnessLink::Ready) && !self.is_bash()
            && self.rpc_protocol == Some(4)
            && self.session_protocols.message_origin_protocol == Some(MESSAGE_ORIGIN_PROTOCOL)
    }

    /// US90 · retient ce qu'un statut que cette connexion vient de lire dit de l'origine (champs
    /// `rpc_protocol`, `session_protocols` et Bash déjà relus). `fresh` : premier statut d'une
    /// nouvelle connexion, qui remplace la mémoire de la précédente (un statut illisible n'annonce
    /// rien). Sinon, une annonce déjà lue sur cette connexion reste : un statut relu sans le champ
    /// ne fait pas clignoter l'étiquette.
    pub fn note_message_origin(&mut self, fresh: bool) {
        let generation = self.rt.generation;
        let announced = !self.is_bash() && self.rpc_protocol == Some(4)
            && self.session_protocols.message_origin_protocol == Some(MESSAGE_ORIGIN_PROTOCOL);
        if announced {
            self.rt.origin_announced = Some(generation);
        } else if fresh || self.rt.origin_announced != Some(generation) {
            self.rt.origin_announced = None;
        }
    }

    /// US90 · « Envoyé par… » s'affiche : la dernière annonce connue (lue sur cette connexion, ou
    /// sur la précédente tant que la suivante n'a pas lu son propre statut) dit que l'hôte garde
    /// l'origine. Une perte passagère du lien ou de l'annonce ne la retire pas ; une connexion
    /// dont le statut n'annonce rien, si.
    pub fn message_origin_shown(&self) -> bool {
        self.rt.origin_announced.is_some()
    }

    /// L'origine qui part avec un message : rien si l'hôte ne l'annonce pas.
    pub(crate) fn origin_to_send(&self, origin: Option<MessageOrigin>) -> Option<MessageOrigin> {
        origin.filter(|_| self.message_origin_offered())
    }

    pub fn steering_offered(&self, engine: &str) -> bool {
        self.session_method("harness_steer", self.session_protocols.steer_protocol)
            && !engine.trim().is_empty()
            && self.session_protocols.steering_engines.iter().any(|e| e == engine)
    }

    pub(crate) fn targeted_stop_offered(&self) -> bool {
        self.session_method("harness_stop_turn", self.session_protocols.stop_turn_protocol)
            && self.read_only_service().is_none() && !self.switching_harness()
    }

    fn reading_service(&self) -> bool {
        matches!(self.link, HarnessLink::Connecting { .. }) && self.rt.subscription.as_ref().is_some_and(Subscription::persistent)
    }

    /// Le service relit les décisions avant de se déclarer prêt, même en consultation.
    /// La réponse et l'accès aux brouillons privés restent réservés au profil écrivain.
    fn decision_readable(&self, method: &str, protocol: Option<u32>) -> bool {
        (self.reading_service() || (self.connected && self.link == HarnessLink::Ready))
            && !self.is_bash() && self.rpc_protocol == Some(4)
            && protocol == Some(1)
            && self.harness_methods.as_ref().is_some_and(|methods| methods.contains(method))
    }

    fn plan_readable(&self) -> bool {
        self.decision_readable("harness_journal", self.session_protocols.plan_decision_protocol)
    }

    fn left_question_readable(&self) -> bool {
        self.decision_readable("harness_question_left", self.session_protocols.dormant_decision_protocol)
    }

    pub fn plan_decision_offered(&self) -> bool {
        self.read_only_service().is_none() && self.session_method("harness_plan_decide", self.session_protocols.plan_decision_protocol)
    }

    /// Le harness rouvre une session fermée pour un plan qu'on décide ou une question à laquelle
    /// on répond (`dormantDecisionProtocol`).
    pub fn dormant_decisions_offered(&self) -> bool {
        self.read_only_service().is_none() && self.session_method("harness_question_left", self.session_protocols.dormant_decision_protocol)
    }

    pub fn compaction_offered(&self) -> bool {
        self.session_method("harness_compact", self.session_protocols.compaction_protocol)
    }

    pub fn agent_interrupt_offered(&self) -> bool {
        self.session_method("harness_interrupt_agent", self.session_protocols.agent_interrupt_protocol)
    }

    pub fn undo_turn_offered(&self) -> bool {
        self.session_method("harness_undo_turn", self.session_protocols.turn_edit_protocol)
    }

    pub fn redo_turn_offered(&self) -> bool {
        self.session_method("harness_redo_turn", self.session_protocols.turn_edit_protocol)
    }

    /// Bash ne reprend le fil édité que sur les moteurs qui annoncent ce mode.
    pub fn conversation_history_offered(&self) -> bool {
        self.is_bash() && self.session_protocols.conversation_history_engines.iter().any(|e| !e.engine.trim().is_empty() && e.conversation == "recap")
            && CONVERSATION_METHODS.iter().all(|m| self.session_method(m, self.session_protocols.conversation_history_protocol))
    }

    /// Une ancienne session du même moteur peut ne pas admettre d’édition.
    pub fn conversation_revision(&self, task_id: &str) -> Option<u64> {
        let task = self.tasks.get(task_id)?;
        if task.engine.trim().is_empty() || !self.conversation_history_offered() || !self.session_protocols.conversation_history_engines.iter()
            .any(|e| e.engine == task.engine && e.conversation == "recap")
        {
            return None;
        }
        self.rt.conversation_revisions.get(task_id).copied()
    }

    /// Seuls la création et le rattachement confirment l’éligibilité de cette session.
    fn declare_conversation_revision(&mut self, task_id: &str, revision: u64) {
        if self.conversation_history_offered() && self.tasks.contains_key(task_id) && u32::try_from(revision).is_ok() {
            let current = self.rt.conversation_revisions.entry(task_id.into()).or_default();
            *current = (*current).max(revision);
        }
    }

    /// Un ancien reçu ne réactive pas une session passée sur un autre moteur ou
    /// ayant reçu une pièce jointe. Il ne rabaisse jamais la révision connue.
    fn note_conversation_revision(&mut self, task_id: &str, revision: u64) -> bool {
        if self.conversation_revision(task_id).is_some_and(|known| revision > known) && u32::try_from(revision).is_ok() {
            self.rt.conversation_revisions.insert(task_id.into(), revision);
            return true;
        }
        false
    }

    /// Le rattachement visuel exige que le coordinateur soit encore présent.
    pub fn coordinator_in(&self, id: &str) -> Option<String> {
        match self.rt.kernel_roles.get(id) {
            Some(KernelRole::Worker { coordinator, .. }) => self.tasks.contains_key(coordinator).then(|| coordinator.clone()),
            Some(_) => None,
            None if !self.is_bash() => coordinator_in(&self.tasks, id),
            None => None,
        }
    }

    /// Le rôle d’un travailleur survit à la suppression de son coordinateur.
    pub fn worker_session(&self, id: &str) -> bool {
        !self.is_bash() && match self.rt.kernel_roles.get(id) {
            Some(role) => matches!(role, KernelRole::Worker { .. }),
            None => self.coordinator_in(id).is_some(),
        }
    }

    /// Sans création complète, éviter la redélégation sans pour autant affirmer
    /// que la session est un travailleur dans l’interface.
    fn blocks_worker_start(&self, id: &str) -> bool {
        match self.rt.kernel_roles.get(id) {
            Some(role) => !matches!(role, KernelRole::Standalone),
            None => !self.is_bash() && crate::thread::mission::worker_id_shape(id),
        }
    }

    /// Le harness connecté offre `method`. Vrai tant que ses méthodes ne sont pas connues : un
    /// harness d'un autre protocole (termorcharness) n'a pas tout ce qu'inser sait appeler, et
    /// les pages qui en dépendent sont masquées (`settings::pages::required_method`).
    pub fn harness_offers(&self, method: &str) -> bool {
        if method == "harness_stop_turn" {
            return self.targeted_stop_offered();
        }
        // À la déconnexion ou si le statut du Bash lancé est illisible, l'absence
        // d'inventaire ne doit pas ouvrir le dossier comme sur un ancien Kernel.
        if matches!(method, "harness_list_dir" | "harness_read_file") {
            let wrong_host = self.harness_launch.as_ref().is_some_and(|l| {
                (l.kind == crate::harness::core::HarnessKind::Bash) != self.is_bash()
            });
            if !self.connected || wrong_host {
                return false;
            }
        }
        // Annoncé par le daemon des sessions : le Kernel lancé à côté n’en dit rien.
        if self.is_bash() && method == "harness_delete" {
            return self.bash_delete;
        }
        if method == SET_TURN_RETENTION_METHOD {
            return self.harness_offers(TURN_CHANGES_METHOD)
                && self.session_method(method, self.session_protocols.turn_retention_protocol);
        }
        if method == TURN_CHANGES_METHOD {
            return self.is_bash() && self.service_link.is_none() && self.read_only_service().is_none()
                && !self.switching_harness()
                && self.harness_launch.as_ref().is_some_and(|l| l.kind == crate::harness::core::HarnessKind::Bash && l.bash)
                && self.session_protocols.verified_session_folder_protocol == Some(1)
                && self.session_method(method, self.session_protocols.turn_changes_protocol);
        }
        if CONVERSATION_METHODS.contains(&method) {
            return self.conversation_history_offered();
        }
        if CONVERSATION_FORK_METHODS.contains(&method) {
            return self.conversation_history_offered()
                && self.session_protocols.verified_session_folder_protocol == Some(1)
                && self.session_method(method, self.session_protocols.conversation_fork_protocol);
        }
        if self.is_bash() && matches!(method, HISTORY_METHOD | UNDO_METHOD | REDO_METHOD | FORK_METHOD | FORK_RECEIPT_METHOD) {
            return false;
        }
        if crate::harness::managed::METHODS.contains(&method) {
            return self.managed_copy_host();
        }
        if method == crate::harness::managed::RESUME
            || self.is_bash() && matches!(method, crate::harness::release::PREVIEW_METHOD | crate::harness::release::RELEASE_METHOD)
        {
            return self.managed_release_host();
        }
        if self.is_bash() && crate::harness::client::BASH_ANNOUNCED.contains(&method) {
            return match method {
                "harness_steer" => self.session_method(method, self.session_protocols.steer_protocol),
                "harness_send_fresh" => self.session_method(method, self.session_protocols.fresh_context_protocol),
                crate::harness::POLICY_METHOD => self.session_method(method, self.session_protocols.policy_protocol),
                crate::harness::AUDIT_METHOD | crate::harness::AUDIT_NOTE_METHOD => self.session_method(method, self.session_protocols.audit_protocol),
                crate::harness::client::CATALOG_METHOD => self.session_method(method, self.session_protocols.extensions_protocol),
                "harness_list_dir" | "harness_read_file" => self.session_method(method, self.session_protocols.task_files_protocol),
                TURN_ATTACHMENTS_METHOD => self.session_method(method, self.session_protocols.turn_attachments_protocol),
                "harness_interrupt_agent" => self.agent_interrupt_offered(),
                _ => false,
            };
        }
        // Bash, et les méthodes des réglages quand un Kernel les sert à côté (`harness_methods`).
        if self.is_bash() && self.harness_methods.is_none() {
            return crate::harness::client::BASH_METHODS.contains(&method);
        }
        self.harness_methods.as_ref().is_none_or(|methods| methods.contains(method))
    }

    /// Les moteurs de la machine, que montrent les réglages, l'usage et les comptes. Sous Bash, qui
    /// nomme et décrit les siens à sa façon, ce sont ceux du Kernel lancé à côté ; pendant une
    /// bascule, ceux d'avant.
    pub fn settings_engines(&self) -> &[EngineDescriptor] {
        if (self.is_bash() || self.engines.is_empty()) && !self.machine_engines.is_empty() {
            &self.machine_engines
        } else {
            &self.engines
        }
    }

    /// Le harness des sessions change (Kernel, Bash) : ce qui est de la machine reste affiché.
    pub fn switching_harness(&self) -> bool {
        self.rt.switching
    }

    /// La première lecture des compteurs d'usage est attendue : ni arrivée, ni sans objet (harness
    /// arrêté, qui ne sert pas les comptes, ou moteurs refusés).
    pub fn meters_pending(&self) -> bool {
        match self.link {
            HarnessLink::Connecting { .. } => true,
            HarnessLink::Lost { .. } => false,
            HarnessLink::Ready => {
                !self.rt.meters_read && self.harness_offers("harness_engine_accounts") && !matches!(self.engines_read, EnginesRead::Failed(_))
            }
        }
    }

    /// Les moteurs sont attendus : le lien s'ouvre, ou leur première lecture est en cours.
    pub fn engines_pending(&self) -> bool {
        self.engines.is_empty()
            && match self.link {
                HarnessLink::Connecting { .. } => true,
                HarnessLink::Ready => self.engines_read == EnginesRead::Pending,
                HarnessLink::Lost { .. } => false,
            }
    }

    /// Cette page ne règle que le Kernel : les sessions Bash n'en tiennent pas compte.
    pub fn kernel_only(&self, page: crate::settings::pages::NamedPage) -> bool {
        use crate::settings::pages::NamedPage as P;
        // Les serveurs MCP, et la confiance dont ceux d'un projet dépendent, valent aussi pour Bash.
        let shared = self.bash_mcp && matches!(page, P::Mcp | P::Trust);
        // Les notes, si ce Bash les demande au Kernel avant chaque message.
        let shared = shared || (page == P::Memory && self.session_protocols.memory_protocol == Some(1))
            || (page == P::Extensions && self.session_protocols.extensions_protocol == Some(1));
        self.is_bash() && !shared && matches!(page, P::Mcp | P::Trust | P::Flags | P::Secrets | P::Slots | P::Memory | P::Extensions)
    }

    /// Un Bash d'avant les sessions sans projet et les serveurs MCP : ses commandes `/` s'y tiennent.
    pub fn bash_commands_only(&self) -> bool {
        self.is_bash() && !(self.bash_mcp && self.bash_no_project)
    }

    /// Un Bash qui ne prend que du texte : ni fichiers, ni mode rapide, ni compte.
    pub fn text_only(&self) -> bool {
        self.is_bash() && !self.bash_composer
    }

    pub fn is_bash(&self) -> bool {
        self.bash
    }

    /// Les chemins des projets sont ceux d'un hôte Linux distant : un daemon Bash joint par un
    /// relais, hors Linux. Celui qu'inser lance lui-même depuis le paquet travaille sur cette
    /// machine, avec ses dossiers.
    pub fn bash_paths_remote(&self) -> bool {
        let launched_here = self.harness_launch.as_ref().is_some_and(|l| l.kind == crate::harness::core::HarnessKind::Bash);
        self.is_bash() && !cfg!(target_os = "linux") && !launched_here
    }

    /// Le harness connecté cite `method` dans l'inventaire lu pour ce lien. Une découverte en
    /// attente, sans réponse ou absente ne prouve rien, quels que soient le protocole RPC et le
    /// harness (simulé compris).
    pub fn harness_announces(&self, method: &str) -> bool {
        matches!(self.link, HarnessLink::Ready) && self.harness_methods.as_ref().is_some_and(|methods| methods.contains(method))
    }

    /// Lire le budget partagé : `harness_budget_pool` annoncé, hors session Bash.
    pub fn budget_readable(&self) -> bool {
        !self.is_bash() && self.harness_announces("harness_budget_pool")
    }

    /// Enregistrer un plafond partagé : la lecture et `harness_budget_set` annoncés.
    pub fn budget_editable(&self) -> bool {
        self.budget_readable() && self.harness_announces("harness_budget_set")
    }

    /// Les réglages accessibles depuis la navigation. Les pages qui nécessitent un appel
    /// attendent en plus la fin de la connexion avant de monter.
    pub fn settings_method_offered(&self, method: &str) -> bool {
        // Retirées du harness actuel (AC-5.1) : seulement sur annonce explicite.
        if ANNOUNCED_ONLY.contains(&method) {
            return self.harness_announces(method);
        }
        // En RPC 4, une lecture d'inventaire en échec ne ressuscite pas les pages
        // du premier protocole. Les anciens daemons sans inventaire restent utilisables.
        let historical = matches!(method, "harness_schedules" | "harness_quota_fallbacks" | "harness_opencode_settings");
        if self.rpc_protocol == Some(4) && self.harness_methods.is_none() && historical {
            return false;
        }
        // Pendant la connexion, la palette garde ses raccourcis ordinaires. Le panneau
        // attend le lien établi avant de construire la vue et de lancer ses appels.
        if !historical && self.harness_methods.is_none() && !self.is_bash()
            && matches!(self.link, HarnessLink::Connecting { .. })
            && crate::settings::pages::NamedPage::ALL.into_iter()
                .any(|page| crate::settings::pages::required_method(page) == Some(method))
        {
            return true;
        }
        matches!(self.link, HarnessLink::Ready) && self.harness_offers(method)
    }

    pub fn workers_offered(&self) -> bool {
        self.workers_protocol == Some(1) && self.settings_method_offered("harness_workers")
    }

    /// Les admissions et la lecture de la liste des travailleurs sont deux capacités distinctes.
    /// Une réponse absente ou encore en vol ne vaut pas autorisation de lancer un travailleur.
    fn worker_engine_issue(&self, engine: &str) -> Option<&'static str> {
        if self.is_bash() {
            return Some(tr("Workers require the Kernel harness.", "Les travailleurs nécessitent le harness Kernel."));
        }
        let available = match self.workers_protocol {
            Some(protocol) => protocol == 1,
            None => self.rt.legacy_workers && self.rpc_protocol.is_none_or(|v| v == 1),
        };
        if !matches!(self.link, HarnessLink::Ready) || !available {
            return Some(tr("Workers are unavailable on this harness.", "Travailleurs indisponibles sur ce harness."));
        }
        let Some(engine) = self.engines.iter().find(|e| e.id == engine) else {
            return Some(tr("Workers are waiting for the engine catalog.", "Travailleurs en attente du catalogue des moteurs."));
        };
        engine.is_native().then_some(tr("This engine does not support workers.", "Ce moteur ne prend pas en charge les travailleurs."))
    }

    /// Où démarre une session : dans le dossier du projet. Les travailleurs demandent la copie que
    /// le Kernel gère lui-même ; sans elle, ils ne sont pas proposés et la session reste sur place.
    pub fn start_placement(&self, engine: &str, mode: Option<PermissionMode>, workers: bool) -> Placement {
        let isolated = workers && self.worker_start_issue(engine, Placement::Worktree, mode).is_none();
        if isolated { Placement::Worktree } else { Placement::Folder }
    }

    /// Au démarrage, le mode Plan interdit les travailleurs. La reprise d'une session
    /// existante vérifie le moteur et le worktree, sans imposer de changement de mode.
    pub fn worker_start_issue(&self, engine: &str, placement: Placement, mode: Option<PermissionMode>) -> Option<&'static str> {
        if let Some(reason) = self.read_only_service() {
            return Some(reason);
        }
        if !matches!(placement, Placement::Worktree) {
            return Some(tr("Workers require a Git worktree.", "Les travailleurs nécessitent un worktree Git."));
        }
        if let Some(reason) = self.worker_engine_issue(engine) {
            return Some(reason);
        }
        match mode {
            Some(PermissionMode::Auto | PermissionMode::Full) => None,
            _ => Some(tr("Workers require Auto or Yolo mode.", "Les travailleurs nécessitent le mode Auto ou Yolo.")),
        }
    }

    pub fn plan_state_offered(&self) -> bool {
        self.plan_control_protocol == Some(1) && self.settings_method_offered("harness_plan_state")
    }

    pub fn plan_control_offered(&self) -> bool {
        self.read_only_service().is_none() && self.plan_control_protocol == Some(1) && self.settings_method_offered("harness_plan_control")
    }

    /// US28 · T143 : lire les travailleurs, en lancer depuis `task_id`, consulter l'état d'un plan
    /// et le contrôler sont quatre droits distincts. Le lancement suit moteur, worktree et mode
    /// de la session ; une liste vide ou une réponse absente n'en prouve aucun.
    pub fn plan_rights(&self, task_id: &str) -> crate::review::missions::PlanRights {
        let start_workers = match (self.tasks.get(task_id), self.meta.get(task_id).and_then(|m| m.placement.map(|p| (p, m.mode)))) {
            (Some(_), _) if self.blocks_worker_start(task_id) => Err(tr(
                "Only a coordinator can start writing workers.",
                "Seul un coordinateur peut lancer des travailleurs en écriture.",
            )),
            (Some(task), Some((placement, mode))) => self.worker_start_issue(&task.engine, placement, mode).map_or(Ok(()), Err),
            _ => Err(tr("This session’s placement is unknown.", "Le placement de cette session est inconnu.")),
        };
        crate::review::missions::PlanRights {
            workers_list: self.workers_offered(),
            start_workers,
            plan_state: self.plan_state_offered(),
            plan_control: self.plan_control_offered(),
        }
    }

    /// Les pages de réglages que le harness connecté ne peut pas servir.
    pub fn hidden_settings_pages(&self) -> Vec<crate::settings::pages::NamedPage> {
        use crate::settings::pages::{NamedPage, required_method};
        NamedPage::ALL
            .into_iter()
            // La dictée n'existe encore que sur Mac.
            .filter(|page| (*page == NamedPage::Voice && !cfg!(target_os = "macos"))
                || required_method(*page).is_some_and(|method| !self.settings_method_offered(method)))
            .collect()
    }

    /// Le harness est le daemon réel (redémarrage possible).
    pub fn is_real_harness(cx: &App) -> bool {
        current_harness_client(cx).is_some_and(|c| c.is_real())
    }

    // ---------- dossiers des sessions (terminaux) ----------

    /// Inscrit ce qu'il faut fermer avant de lâcher le dossier d'une session ; rend l'id de
    /// l'inscription, à passer à [`Self::off_session_release`].
    pub fn on_session_release(&mut self, hook: ReleaseHook) -> u64 {
        self.rt.next_hook += 1;
        let id = self.rt.next_hook;
        self.rt.release_hooks.push((id, hook));
        id
    }

    pub fn off_session_release(&mut self, id: u64) {
        self.rt.release_hooks.retain(|(h, _)| *h != id);
    }

    /// Ferme ce que la fenêtre tient ouvert dans le dossier de `task_id`, et l'attend (un échec n'arrête rien).
    pub fn release_session(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let tasks: Vec<Task<()>> = self.rt.release_hooks.iter().map(|(_, h)| h(task_id.to_string(), cx)).collect();
        cx.spawn(async move |_, _| {
            futures::future::join_all(tasks).await;
        })
    }
}

/// Crée le store global depuis le stockage en service (sans se connecter : la vue du mode
/// Agents appelle [`AgentsStore::connect`] à son ouverture, comme `AgentsView`).
pub fn init(cx: &mut App) {
    AgentsStore::global(cx);
}
