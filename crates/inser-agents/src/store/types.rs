//! Types de l'état du store du mode Agents (port des types de `store.ts`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::harness::*;

/// La vue du mode Agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Board,
    Sessions,
    Settings,
}

/// Vues de travail : celles auxquelles la page des réglages rend la main.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkView {
    Board,
    Sessions,
}

impl From<WorkView> for View {
    fn from(v: WorkView) -> Self {
        match v {
            WorkView::Board => View::Board,
            WorkView::Sessions => View::Sessions,
        }
    }
}

/// Disposition des volets : un, côte à côte, l'un sous l'autre ou en grille.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    One,
    Cols,
    Rows,
    Grid,
    /// Les deux premiers volets à gauche, le troisième sur toute la hauteur à droite.
    #[serde(rename = "two-left")]
    TwoLeft,
}

pub const MAX_PANES: usize = 4;

/// La clé de rédaction suit le compositeur, quel que soit son emplacement visuel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftSlot {
    Primary,
    Second,
    Third,
    Fourth,
}

impl DraftSlot {
    pub const ALL: [Self; MAX_PANES] = [Self::Primary, Self::Second, Self::Third, Self::Fourth];

    pub fn key(self) -> &'static str {
        match self {
            Self::Primary => crate::compose::drafts::NEW_DRAFT,
            Self::Second => "new-pane-2",
            Self::Third => "new-pane-3",
            Self::Fourth => "new-pane-4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPane {
    pub at: usize,
    pub slot: DraftSlot,
}

/// Bord du volet actif où déposer une session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl SessionEdge {
    pub fn layout(self) -> Layout {
        match self {
            Self::Left | Self::Right => Layout::Cols,
            Self::Top | Self::Bottom => Layout::Rows,
        }
    }
}

/// Bornes d'une largeur réglable (px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WidthRange {
    pub min: f64,
    pub max: f64,
    pub initial: f64,
}

/// Largeurs de la barre latérale et du panneau de contexte (AC-1.4), en px.
/// Avec les marges, la poignée et les bordures, le fil cède 256 px en Classique.
/// Studio ajuste le défaut à la marge plus fine de sa barre.
pub const NAV_WIDTH: WidthRange = WidthRange { min: 224.0, max: 360.0, initial: 224.0 };
/// Le panneau de contexte n'a pas de plafond fixe : c'est la place laissée au fil qui le borne,
/// au rendu (`inser_agents_shell::view::context_width`). Sa largeur par défaut est proportionnelle
/// à cette place (la moitié) : `initial` n'est que le plancher, sans emploi propre.
pub const CONTEXT_WIDTH: WidthRange = WidthRange { min: 320.0, max: f64::INFINITY, initial: 320.0 };

/// Une largeur ramenée à ses bornes, au pixel ; `None` : pas un nombre fini.
pub fn width_in(value: f64, range: WidthRange) -> Option<f64> {
    value.is_finite().then(|| value.clamp(range.min, range.max).round())
}

/// Le fichier à montrer dans l'onglet Changements d'une session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangesFocus {
    pub task_id: String,
    pub path: Option<String>,
    /// Une même demande répétée compte.
    pub tick: u64,
}

/// L'aperçu `delta` en cours d'une tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub kind: DeltaKind,
    pub text: String,
}

/// Transcript d'une tâche : entrées dédoublonnées par `seq`, et l'aperçu `delta` en cours.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskLog {
    pub entries: Vec<Entry>,
    pub delta: Option<Delta>,
    /// `harness_transcript` a répondu (sinon : seulement des updates reçues).
    pub loaded: bool,
}

/// Changements d'une tâche, chargés à la demande.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangesSlot {
    Loading { data: Option<Changes> },
    Ready { data: Changes },
    /// Le reçu désigne `path`, la copie retirée. La tâche peut nommer un autre dossier, `origin`.
    Released {
        origin: String,
        path: String,
        remade: bool,
        /// Le garde de reprise Bash expire avec le reçu et la connexion.
        managed: Option<Box<crate::harness::managed::ManagedRelease>>,
    },
    Error { error: String, data: Option<Changes> },
}

impl ChangesSlot {
    pub(super) fn into_data(self) -> Option<Changes> {
        match self {
            Self::Loading { data } | Self::Error { data, .. } => data,
            Self::Ready { data } => Some(data),
            Self::Released { .. } => None,
        }
    }

    pub fn data(&self) -> Option<&Changes> {
        match self {
            Self::Loading { data } | Self::Error { data, .. } => data.as_ref(),
            Self::Ready { data } => Some(data),
            Self::Released { .. } => None,
        }
    }
}

/// Ce que termorcharness ne garde pas et que la fenêtre a choisi : modèle, effort et mode envoyés.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskMeta {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<PermissionMode>,
    pub placement: Option<Placement>,
    pub fast: Option<String>,
    /// Le moteur auquel `model`, `effort` et `fast` appartiennent ; `None` : celui de la tâche.
    /// Une session qui a changé de moteur ne les donne jamais au nouveau
    /// ([`AgentsStore::task_choice`]).
    pub engine: Option<String>,
}

impl TaskMeta {
    /// Le modèle, l'effort et le mode rapide retenus, s'ils sont ceux de `engine`.
    pub fn choice_for(&self, engine: &str) -> TurnChoice {
        if self.engine.as_deref().is_some_and(|e| e != engine) {
            // Rien de nommé : le moteur prend son dernier choix dans la session, sinon ses défauts.
            return TurnChoice { model: None, effort: None, fast: Some(None) };
        }
        TurnChoice { model: self.model.clone(), effort: self.effort.clone(), fast: Some(self.fast.clone()) }
    }
}

/// Modèle et effort choisis pour les prochains messages d'une tâche.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnChoice {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Le mode rapide du modèle (`FastTier.id`) ; `None` : celui retenu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<Option<String>>,
}

/// Ce qu'un refus devient pour l'appelant de `start_task` (le chat latéral l'affiche dans sa colonne).
pub type OnError = std::rc::Rc<dyn Fn(String, &mut gpui_kit::App)>;

/// Paramètres de création d'une tâche (écran « nouvelle session »).
#[derive(Clone, Default)]
pub struct NewTask {
    /// `None` : sans projet, dans un dossier de session du harness (placement `folder`).
    pub repo: Option<String>,
    pub engine: String,
    pub placement: Option<Placement>,
    pub mode: Option<PermissionMode>,
    pub consigne: String,
    /// Objectif confirmé avant le premier tour. La consigne reste locale pour l'écho.
    pub goal: Option<crate::harness::GoalDefinition>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Instance de fournisseur, exigée par un moteur sans instance implicite.
    pub instance: Option<String>,
    /// Compte d'un moteur qui en a plusieurs ; `None` : son compte par défaut.
    pub account: Option<String>,
    /// Fichiers joints au premier message (URL data).
    pub attachments: Vec<AttachmentInput>,
    pub fast: Option<String>,
    /// Ce que l'écran a annoncé du dossier : `Some(None)` : rien encore ; `None` : pas de contrôle.
    pub announced: Option<Option<FolderKind>>,
    /// Le chat latéral de cette session : la nouvelle tâche est marquée dès sa vue provisoire.
    pub side_of: Option<String>,
    /// Lecture seule d'une copie liée. Le chat garde son propre dossier pour son historique.
    pub side_checkout: Option<crate::review::folder::SessionCheckout>,
    /// Les dossiers supplémentaires confirmés, chacun avec ses droits. `None` : le projet seul.
    pub roots: Option<crate::new_session::roots::Departure>,
    /// La conversation importée que ce premier message poursuit, ou rien ne part.
    pub continuation: Option<super::Continuation>,
    /// Un refus va ici au lieu d'une notification.
    pub on_error: Option<OnError>,
    /// US90 · une création demandée par un client MCP : son nom local et sa demande, envoyés
    /// avec le premier message si l'hôte l'annonce. `None` : créée sur le bureau.
    pub origin: Option<MessageOrigin>,
    /// Créée par un client MCP, même sans origine valable : son premier tour ne dit pas qu'une
    /// personne répond aux cartes (`TurnFields::attended`).
    pub external: bool,
}

/// Clé de `models` / `model_errors` : le moteur, ou `moteur@instance`.
pub fn catalog_key(engine: &str, instance: Option<&str>) -> String {
    match instance {
        Some(i) if !i.is_empty() => format!("{engine}@{i}"),
        _ => engine.to_string(),
    }
}

/// Clé de `EngineSetup.views` du compte unique d'un moteur sans comptes multiples.
pub const ONLY_ACCOUNT: &str = "";

/// Action d'un compte sur la page d'un moteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountAction {
    Add,
    Rename,
    Remove,
    Logout,
}

/// Ce qui tourne sur un moteur depuis ses réglages : une opération à la fois par moteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineOp {
    Install,
    Update,
    Refresh,
    /// Connexion en cours ; `url` dès que `harness_login_url` la rend. `code` : celui à saisir sur
    /// cette page, pour une connexion par code.
    Login { account: String, url: Option<String>, code: Option<String> },
    Account { account: Option<String>, action: AccountAction },
}

/// Programme et comptes d'un moteur, lus à l'ouverture des réglages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineSetup {
    pub program: Option<EngineMaintenance>,
    pub program_error: Option<String>,
    /// Le harness parle à ce moteur sans programme sur la machine (Grok) : rien à lire ni à installer.
    pub no_program: bool,
    pub accounts: Option<Vec<ListedAccount>>,
    pub accounts_error: Option<String>,
    /// `harness_account` par id de compte (`ONLY_ACCOUNT` pour un moteur à un seul compte).
    pub views: BTreeMap<String, AccountView>,
    pub view_errors: BTreeMap<String, String>,
    pub loading: bool,
    pub op: Option<EngineOp>,
    /// Refus ou échec de la dernière action, affiché sur la page du moteur.
    pub error: Option<String>,
}

impl EngineSetup {
    /// Le programme a été demandé : lu, refusé, ou sans objet.
    pub fn program_read(&self) -> bool {
        self.program.is_some() || self.program_error.is_some() || self.no_program
    }
}

pub fn empty_setup() -> EngineSetup {
    EngineSetup::default()
}

/// Action en cours sur les instances de fournisseur : une à la fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderOp {
    Add { driver: String },
    Update { instance: String },
    Remove { instance: String },
}

/// Instances de fournisseur, lues à l'ouverture de leur page. Aucune clé ici.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProvidersSlot {
    pub instances: Option<Vec<InstanceView>>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<ProviderOp>,
    pub action_error: Option<String>,
}

/// Action en cours sur les serveurs MCP de l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpOp {
    Add,
    Remove { name: String },
    Enable { name: String },
}

/// Dernier test d'un serveur (`harness_mcp_probe`).
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeSlot {
    Running,
    Done(McpProbe),
    Error(String),
}

/// Serveurs MCP et le dernier test de chacun.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpSlot {
    /// Les dossiers de la dernière demande. Son identité départage deux réponses arrivées à l'envers.
    pub(super) folders: Option<std::sync::Arc<[String]>>,
    pub settings: Option<McpSettings>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<McpOp>,
    pub action_error: Option<String>,
    pub probes: BTreeMap<String, ProbeSlot>,
}

/// Places des moteurs ; une limite s'enregistre par moteur, la dernière demandée gagne.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacesSlot {
    pub view: Option<PlacesView>,
    pub error: Option<String>,
    pub loading: bool,
    /// Limite en cours d'enregistrement, par moteur (`None` : sans limite).
    pub saving: BTreeMap<String, Option<u32>>,
    pub action_errors: BTreeMap<String, String>,
}

/// Budget partagé d'une tâche coordinatrice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PoolSlot {
    pub pool: Option<PoolView>,
    pub error: Option<String>,
    pub loading: bool,
    pub saving: bool,
    pub action_error: Option<String>,
}

/// Action en cours sur la confiance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustOp {
    Read { folder: String },
    Trust { project: String },
    Distrust { project: String },
}

/// Décisions de confiance de la machine et le dossier lu pour une nouvelle décision.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrustSlot {
    pub projects: Option<Vec<ProjectTrust>>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<TrustOp>,
    pub action_error: Option<String>,
    /// Le dossier lu, en attente d'une décision.
    pub reading: Option<ProjectTrust>,
}

/// Drapeaux de la machine ; un seul s'enregistre à la fois.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlagsSlot {
    pub flags: Option<Vec<FlagView>>,
    pub error: Option<String>,
    pub loading: bool,
    /// Nom du drapeau en cours d'enregistrement.
    pub saving: Option<String>,
    pub action_error: Option<String>,
}

/// Le fichier d'un module expérimental (relais de quota, secrets, planifications).
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleSlot<V, Op> {
    pub view: Option<V>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<Op>,
    /// Refus de la dernière action, tel quel (expurgé de la valeur d'un secret qui vient de partir).
    pub action_error: Option<String>,
}

impl<V, Op> Default for ModuleSlot<V, Op> {
    fn default() -> Self {
        Self { view: None, error: None, loading: false, op: None, action_error: None }
    }
}

/// Enregistrement de la chaîne de relais d'une instance source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbacksOp {
    pub instance: String,
}
pub type FallbacksSlot = ModuleSlot<QuotaFallbacks, FallbacksOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsOpKind {
    Save,
    Set,
    Remove,
}

/// Identités enregistrées (`Save`, `name` vide pour un ajout), valeur envoyée (`Set`) ou retirée (`Remove`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretsOp {
    pub kind: SecretsOpKind,
    pub name: String,
}
pub type SecretsSlot = ModuleSlot<SecretIdentities, SecretsOp>;

/// Enregistrement des planifications pour l'une d'elles (`id` vide pour un ajout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulesOp {
    pub id: String,
}
pub type SchedulesSlot = ModuleSlot<Schedules, SchedulesOp>;

/// Intervalle de relecture pendant une connexion (lien) ou une mise à jour, en ms.
pub const SETUP_POLL_MS: u64 = 800;

/// Le lien avec le harness (AC-1.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessLink {
    /// Abonnement en cours (`attempt` : son essai, 1 ou 2).
    Connecting { attempt: u32 },
    Ready,
    /// Perdu (refus, paquet absent, arrêt) ; `attempts` absent quand le daemon s'est arrêté après un abonnement.
    Lost { reason: String, attempts: Option<u32> },
}

impl HarnessLink {
    /// Perdu faute de paquet installé (catalogue injoignable, ou canal sans version pour cette
    /// machine) : un état à installer, pas une panne à relancer.
    pub fn missing_package(&self) -> bool {
        use crate::harness::core::{NO_PACKAGE, NO_RELEASE};
        matches!(self, HarnessLink::Lost { reason, .. } if reason == NO_PACKAGE || reason == NO_RELEASE)
    }

    /// Le catalogue répond, mais le canal n'a aucune version pour cette machine.
    pub fn no_release(&self) -> bool {
        matches!(self, HarnessLink::Lost { reason, .. } if reason == crate::harness::core::NO_RELEASE)
    }

    /// Perdu parce que le profil est réglé pour continuer en arrière-plan et qu'aucun service ne
    /// le tient : la raison est le refus du cœur avant tout lancement lié, dans l'une ou l'autre
    /// langue. « Démarrer » est dans Réglages › Application.
    pub fn service_stopped(&self) -> bool {
        matches!(self, HarnessLink::Lost { reason, .. } if SERVICE_STOPPED.contains(&reason.as_str()))
    }
}

/// Le refus du cœur (`service::bound_start_allowed`) quand le profil persistant n'a pas de service.
const SERVICE_STOPPED: [&str; 2] = [
    "This profile is set to keep running in the background. Start or attach its service, or switch it back to bound mode in Settings › Application. No second harness was started.",
    "Ce profil est réglé pour continuer en arrière-plan. Démarre ou rattache son service, ou reviens au mode lié dans Réglages › Application. Aucun second harness n'a démarré.",
];

/// Ce qu'un écran dit en attendant le harness : connexion, nouvel essai, arrêt, ou aucun paquet.
pub fn link_waiting(link: &HarnessLink) -> &'static str {
    match link {
        _ if link.missing_package() => tr("No harness installed", "Aucun harness installé"),
        HarnessLink::Lost { .. } => tr("Harness stopped", "Harness arrêté"),
        HarnessLink::Connecting { attempt } if *attempt > 1 => tr("Retrying…", "Nouvel essai…"),
        _ => tr("Connecting to the harness…", "Connexion au harness…"),
    }
}

/// Essais d'abonnement avant de dire le lien perdu.
pub const LINK_ATTEMPTS: u32 = 2;
/// L'attente avant l'essai suivant, en ms (réglable : 0 dans les tests, `AgentsStore::link_retry_ms`).
pub const LINK_RETRY_MS: u64 = 2000;

/// Raison affichée quand le daemon s'arrête après l'abonnement.
pub fn harness_stopped() -> &'static str {
    tr("The harness stopped.", "Le harness s'est arrêté.")
}

/// Aucun moteur n'est établi dans le journal de cette session.
pub fn engine_required() -> &'static str {
    tr("Choose an engine to resume this session.", "Choisis un moteur pour reprendre cette session.")
}

/// Ce que devient un tour en cours quand le lien avec le harness est perdu : il ne finira pas
/// sous les yeux de la fenêtre ; « Relancer » relit l'état vrai de la session. Son issue est
/// inconnue : il a pu finir avant la coupure sans que la fin soit reçue, il n'est donc pas dit
/// « interrompu » (le harness le dira lui-même, `turn.interrupted`, s'il l'a été).
pub fn lost_turn() -> &'static str {
    tr(
        "Lost the connection to the harness during this turn. “Restart” reads the session again.",
        "Liaison avec le harness perdue pendant ce tour. « Relancer » relit la session.",
    )
}

/// Vivacité du lien : un `harness_status` toutes les 5 s, sans réponse en 10 s le harness « ne
/// répond pas » (moins de 15 s ; un long outil ne le déclenche pas : le harness répond pendant).
pub const LIVENESS_MS: (u64, u64) = (5_000, 10_000);

/// La notification d'un harness connecté qui ne répond plus.
pub fn unresponsive() -> &'static str {
    tr(
        "The harness is not responding. The current turn is waiting. Inser will retry automatically. Choose “Restart” to restart the harness.",
        "Le harness ne répond pas : le tour en cours attend. Inser réessaie seul ; « Relancer » redémarre le harness.",
    )
}

/// L'usage dans le temps (« Réglages → Usage », `harness_usage_summary`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageHistory {
    /// La période de `summary` (pas forcément celle choisie).
    pub period: Option<crate::usage_summary::UsagePeriod>,
    pub summary: Option<UsageSummary>,
    pub error: Option<String>,
    pub loading: bool,
    /// Le harness répond « méthode inconnue : harness_usage_summary » (AC-4.3).
    pub unsupported: bool,
    /// Heure de la dernière réponse (lecture ou refus).
    pub at: Option<i64>,
}

/// L'objectif lu d'une session, l'action en cours et le dernier refus du harness.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GoalSlot {
    pub goal: Option<GoalState>,
    pub acting: Option<GoalAction>,
    pub error: Option<String>,
}

/// Un écran de l'historique (précédent, suivant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub view: View,
    /// La page appartient à l'historique de la fenêtre, pas à l'écran gardé sur disque.
    #[serde(skip)]
    pub settings_page: crate::settings::pages::SettingsPage,
    pub last_view: WorkView,
    pub layout: Layout,
    pub panes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub draft_panes: Vec<DraftPane>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub other_draft_repos: BTreeMap<DraftSlot, String>,
    pub active: usize,
    pub draft_repo: Option<String>,
}

/// La session du volet actif et son projet (`None` : sans projet). Gardés avec l'écran : le harness
/// qui répond ensuite peut ne pas la connaître.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneProject {
    pub task: String,
    pub repo: Option<String>,
}

/// L'écran gardé, revalidé champ par champ (chaque champ absent : le défaut).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredScreen {
    pub view: Option<View>,
    pub last_view: Option<WorkView>,
    pub layout: Option<Layout>,
    pub panes: Option<Vec<String>>,
    pub draft_panes: Vec<DraftPane>,
    pub other_draft_repos: BTreeMap<DraftSlot, String>,
    pub active: Option<usize>,
    pub draft_repo: Option<Option<String>>,
    pub pane_project: Option<PaneProject>,
    pub nav_width: Option<f64>,
    /// Part choisie de la largeur disponible pour les volets de gauche.
    pub pane_left_ratio: Option<f64>,
    /// Largeur choisie à la poignée ; absente : jamais choisie (défaut proportionnel).
    pub context_width: Option<f64>,
    /// Le panneau de contexte ouvert (absent ou illisible : fermé).
    pub context_open: Option<bool>,
}

/// Un message tel que le compositeur le met en file.
#[derive(Debug, Clone, Default)]
pub struct ComposedMessage {
    pub text: String,
    pub files: Vec<crate::compose::drafts::DraftFile>,
    pub mode: Option<PermissionMode>,
    pub choice: TurnChoice,
}

/// La réponse reçue en flux d'un tour coupé par la perte du harness (`AgentsStore::cut`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutReply {
    /// Le dernier `seq` du transcript à la coupure : la réponse se place après lui.
    pub after_seq: i64,
    pub text: String,
    pub ts: i64,
}

/// Le message qui vient de partir, montré tout de suite dans le fil (bulle de l'utilisateur et
/// « Travaille depuis ») jusqu'à ce que le transcript le porte : l'aller-retour avec le harness
/// (et la reprise d'une session fermée) ne retarde plus l'affichage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Echo {
    /// L'id du message en file (`QueuedMessage.id`).
    pub id: String,
    pub text: String,
    pub ts: i64,
    /// Le dernier `seq` du transcript au départ : une entrée de l'utilisateur au-delà le remplace.
    pub after_seq: i64,
    /// Un tour a commencé depuis le départ : sa fin sans entrée de l'utilisateur retire l'écho.
    pub running_seen: bool,
    /// Parti avec un autre moteur ou un autre compte : le harness annonce d'abord le démarrage
    /// du nouveau moteur (`starting` puis `idle`), avant le tour. Cet `idle` ne finit rien.
    pub switching: bool,
}

/// Où en est une intention de guidage : l'appel est parti sans réponse encore, ou sa réponse
/// manque (perdue, `uncertain`, fenêtre fermée) et rien ne prouve la réception.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SteerPhase {
    Sending,
    Unverified,
}

/// Une consigne de guidage (US01), gardée dans le stockage local avant l'appel (table des
/// brouillons, clé `<session>#guidage`) et jusqu'à sa résolution. `attempt` est l'identifiant
/// local de la tentative : il ne part jamais au harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerIntent {
    pub attempt: String,
    /// Une ligne réservée porte elle-même sa tentative sur disque. Elle ne
    /// remplace jamais le brouillon ni sa consigne de guidage.
    #[serde(skip)]
    pub queued_id: Option<String>,
    pub task_id: String,
    /// Le dossier de données du harness qui l'a reçue (`dataDir`) : le profil.
    pub profile: String,
    pub engine: String,
    /// Le tour visible au clic (`expectedTurn`).
    pub turn: u32,
    /// La version envoyée : un accusé ne retire du brouillon que ce texte-là.
    pub text: String,
    pub at: i64,
    pub phase: SteerPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Le bouton de la ligne vise cette version du message, sur ce lien et ce tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedSteer {
    pub turn: u32,
    pub(crate) task: String,
    pub(crate) id: String,
    pub(crate) epoch: u64,
    pub(crate) seal: String,
}

/// Une ligne du journal relu pour une consigne à vérifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerJournalLine {
    pub seq: i64,
    pub ts_ms: i64,
    pub turn: Option<i64>,
    pub kind: String,
}

/// Le journal relu pour une tentative, sur la connexion courante.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerJournal {
    Reading,
    Read(Vec<SteerJournalLine>),
    Failed(String),
}

/// Ce qu'est devenue la dernière demande de guidage d'une session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SteerOutcome {
    /// `steered` : reçue, son effet n'est pas garanti.
    Received,
    Busy,
    Unsupported,
    Unavailable,
    Rejected,
    /// Refusée avant tout appel (tour remplacé, pièce jointe, stockage…).
    Refused,
}

/// Le dernier résultat dit pour une session : montré dans toutes les fenêtres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerNotice {
    pub outcome: SteerOutcome,
    pub text: String,
}

/// L'état du guidage des sessions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Steering {
    /// Les intentions non résolues, une au plus par session.
    pub intents: BTreeMap<String, SteerIntent>,
    /// Le journal relu, par tentative ; oublié à chaque connexion.
    pub journals: std::collections::HashMap<String, SteerJournal>,
    pub notices: std::collections::HashMap<String, SteerNotice>,
}

/// Ce que la commande « Guider ce tour » peut faire maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOffer {
    /// Le tour visible, que la consigne cible.
    Ready { turn: u32 },
    /// Une consigne de cette session attend sa réponse ou sa vérification : aucune autre ne part.
    Pending,
    /// Pourquoi le guidage n'est pas possible ; le texte reste, la file reste offerte.
    Unavailable(String),
    /// Le harness de ce lien n'offre pas le guidage, ou ne l'a pas encore dit (Bash, Kernel
    /// ancien, reconnexion) : rien n'est proposé, les écrans restent ceux d'avant.
    Absent,
}

/// Bilan d'une suppression de plusieurs sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteReport {
    pub deleted: Vec<String>,
    /// Le premier refus, tel quel, avec sa session.
    pub failed: Option<(String, String)>,
}

/// Bilan d'un archivage de plusieurs sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveReport {
    pub archived: Vec<String>,
    pub waiting: Vec<String>,
}

// ---------- proposition de plan (US02) ----------

/// Pourquoi la dernière proposition n'attend plus de décision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanStale {
    /// Le tour qui l'a proposée n'est pas fini sur sa révision exacte.
    NotFinished,
    TurnStarted,
    /// `checkpoint.restore_started` ou `checkpoint.restored`.
    Restored,
    Rebased,
    EngineChanged,
    ModeChanged,
    /// La session n'est pas en Plan, ou son mode est illisible.
    NotPlanMode,
}

/// La décision que le journal a retenue : le premier tour qui suit la proposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanRecorded {
    /// Le tour suivant part en Auto.
    Approved,
    /// Le tour suivant reste en Plan.
    KeptPlanning,
    /// Le tour suivant part dans un autre mode, ou le mode est illisible.
    Other,
}

/// Ce que le journal dit de la dernière proposition de plan d'une session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanReading {
    /// Les tours ouverts par une décision prouvée, y compris les décisions antérieures.
    pub messages: DecisionMessages,
    /// La dernière proposition, si elle est lisible (même périmée).
    pub latest: Option<ProposedPlan>,
    /// `None` avec `latest` : elle attend une décision.
    pub stale: Option<PlanStale>,
    /// La décision relue pour `latest`.
    pub recorded: Option<PlanRecorded>,
    /// Une décision enregistrée dont le tour n'a pas encore démarré : un arrêt a pu le couper. La
    /// même le lance, une seule fois ; une autre la remplace.
    pub waiting: Option<PlanDecisionKind>,
    /// Pourquoi la dernière décision n'a rien lancé : la session ne s'est pas rouverte.
    pub failed: Option<String>,
    /// La dernière proposition est illisible : aucune version plus ancienne ne la remplace.
    pub unreadable: bool,
}

/// Preuves de présentation seulement. Le transcript et les reçus conservent leur texte exact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionMessages(pub(super) std::rc::Rc<BTreeMap<i64, DecisionMessage>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DecisionMessage {
    pub task_id: String,
    pub turn: i64,
    pub prompt: Option<String>,
    pub subject: DecisionSubject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DecisionSubject {
    Plan { kind: PlanDecisionKind, bytes: usize, digest: String },
    Questions(Vec<String>),
}

impl PlanReading {
    fn unstarted(&self) -> Option<String> {
        self.current()?;
        if self.waiting.is_some() {
            return Some(tr(
                "Your decision is recorded, but nothing has started yet. Choose it again to start: it will only run once.",
                "Ta décision est enregistrée, mais rien n’a encore démarré. Choisis-la à nouveau pour la lancer : elle ne sera exécutée qu’une fois.",
            ).into());
        }
        let reason = self.failed.as_deref()?;
        Some(tr_format!(
            "The session couldn’t be reopened, so nothing ran: {reason} The plan is still waiting for your decision.",
            "La session n’a pas pu être rouverte, rien n’a été exécuté : {reason} Le plan attend toujours ta décision."
        ))
    }

    /// La version qui attend une décision.
    pub fn current(&self) -> Option<&ProposedPlan> {
        self.latest.as_ref().filter(|_| self.stale.is_none() && !self.unreadable)
    }
}

/// Où en est une décision envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanPhase {
    /// L'appel est en vol : les deux vues sont verrouillées.
    Sending,
    /// Réponse vide : prise en compte, le tour suivant n'est pas encore au journal.
    Accepted,
    /// Réponse perdue ou refusée : rien ne repart avant relecture du journal. `checked` : relu,
    /// sans suite ni remplacement, une nouvelle décision explicite redevient possible.
    Unconfirmed { checked: bool },
}

/// Une décision demandée sur une version précise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanAttempt {
    pub plan_id: String,
    pub kind: PlanDecisionKind,
    pub phase: PlanPhase,
    /// Ce que le harness a répondu d'une décision non confirmée.
    pub error: Option<String>,
}

/// La proposition de plan d'une session, partagée par toutes ses vues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanSlot {
    pub reading: Option<PlanReading>,
    pub attempt: Option<PlanAttempt>,
    /// Le dernier refus ou remplacement à expliquer, dans chaque vue.
    pub notice: Option<String>,
}

impl PlanSlot {
    /// Ce qu'il faut dire du plan : le dernier refus, sinon ce que le journal montre d'une
    /// décision restée sans tour.
    pub fn told(&self) -> Option<String> {
        self.notice.clone().or_else(|| self.reading.as_ref()?.unstarted())
    }

    pub fn current(&self) -> Option<&ProposedPlan> {
        self.reading.as_ref().and_then(PlanReading::current)
    }
}
