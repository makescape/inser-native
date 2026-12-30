//! US39 · Propriétaire de profil persistant (`contracts/services.md#us39`).
//!
//! Par défaut, un profil reste **lié** : le daemon vit sur l'entrée standard d'inser et s'arrête
//! avec lui ([`super::HarnessState::shutdown`]). Rien de ce module ne s'exécute alors, aucun
//! fichier n'est créé.
//!
//! En mode **persistant**, choisi explicitement pour le seul profil Kernel local, un processus
//! propriétaire dédié ([`run_owner`], lancé par [`spawn_owner`]) tient le verrou du profil
//! (`owner.lock`) et l'entrée standard du Kernel. Les fenêtres deviennent des clients : elles se
//! rattachent par un socket Unix privé ([`Attachment`]), se détachent en quittant, et le Kernel
//! continue. Il s'arrête sur une commande explicite (avec décision sur les travaux actifs) ou
//! s'il perd son tube, c'est-à-dire si le propriétaire disparaît.
//!
//! Tout vit dans `<profil>.service/`, à côté du profil, jamais dedans :
//!
//! | Fichier | Rôle |
//! |---|---|
//! | `mode.json` | Le choix lié ou persistant, et le profil auquel il s'applique. |
//! | `owner.lock` | Verrou exclusif tenu par le propriétaire pendant toute sa vie. |
//! | `owner.recovery` | Dernier état sûr pendant un accusé ou après une restauration incertaine. |
//! | `owner.recovery.pending` | Lien privé conservé pendant la suppression de la sauvegarde. |
//! | `owner.json` | Génération, état, commandes admises sans réponse et effets incertains. |
//! | `token` | Jeton aléatoire de la génération en cours, exigé à chaque rattachement. |
//! | `s` | Le socket local du propriétaire. |
//!
//! Le dossier est privé (`0700`, même utilisateur) et chaque fichier `0600`. Aucune adresse de
//! serveur, aucun secret dans les arguments ni dans les journaux. Aucun service système, agent de
//! lancement, démarrage à l'ouverture de session, planification du système ni écoute réseau : c'est
//! Inser qui, à son ouverture, démarre ou rejoint le propriétaire d'un profil persistant
//! (`HarnessState::open_service`), sauf si l'utilisateur l'a arrêté. Les règles
//! programmées de l'utilisateur ([`super::schedule`], dossier `schedules/`) ne partent que tant que
//! ce propriétaire tourne, et seulement si son Kernel admet un départ par clé (US61).
use crate::i18n::tr;
use crate::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "macos")]
mod client;
#[cfg(target_os = "macos")]
pub(super) use client::Profiles;
#[cfg(target_os = "macos")]
pub use client::{Reading, Projection};
#[cfg(target_os = "macos")]
mod barrier;
#[cfg(target_os = "macos")]
mod owner;
#[cfg(all(test, target_os = "macos"))]
mod tests;

#[cfg(target_os = "macos")]
pub use client::{Applied, Attachment, Decision, Delivery, Identity, ProjectionEvents, ResumeProof, Resumed, Subscriber};

/// Version du contrat entre clients et propriétaire. Un client d'une autre version est refusé
/// au rattachement, jamais servi à moitié.
pub const SERVICE_VERSION: u32 = 2;
/// Code du refus de restituer un lot de pièces plus grand qu’une réponse du service.
pub const TURN_ATTACHMENTS_TOO_LARGE: &str = "turn_attachments_too_large";
/// Format des fichiers du dossier de service.
const FORMAT: u32 = 1;
const SUFFIX: &str = ".service";
const MODE_FILE: &str = "mode.json";
const LOCK_FILE: &str = "owner.lock";
const RECORD_FILE: &str = "owner.json";
const RECOVERY_FILE: &str = "owner.recovery";
const PENDING_FILE: &str = "owner.recovery.pending";
const TOKEN_FILE: &str = "token";
const SOCKET_FILE: &str = "s";
/// Le verrou que le Kernel pose dans son profil (même nom que `recovery::KERNEL_LOCK`).
const KERNEL_LOCK: &str = "termorch-kerneld.lock";
/// `sun_path` fait 104 octets sous macOS : marge pour le zéro final.
const SOCKET_MAX: usize = 100;
/// Les fichiers du dossier sont petits ; une taille plus grande est une altération.
const FILE_MAX: u64 = 1024 * 1024;
/// Effets incertains gardés au plus : les plus anciens restent comptés, jamais oubliés en silence.
const UNCERTAIN_MAX: usize = 64;

/// Méthodes en lecture, permises à un client consultant. Toute autre méthode est une mutation,
/// réservée au client écrivain.
const READS: &[&str] = &[
    "subscribe", "server_methods", "server_version", "harness_status", "harness_sessions",
    "harness_workers", "harness_plan_state", "harness_card_payload", "harness_goal_get",
    "harness_journal", "harness_folder_kind", "harness_kernels",
    "harness_transcript", "harness_changes", "harness_list_dir", "harness_read_file",
    "harness_engines", "harness_models", "harness_engine_accounts", "harness_account",
    "harness_provider_instances", "harness_mcp_servers", "harness_engine_places", "harness_memory", "harness_extensions", "harness_catalog",
    "harness_budget_pool", "harness_trusted_projects", "harness_project_trust", "harness_flags",
    "harness_quota_fallbacks", "harness_secret_identities", "harness_usage_summary",
    "harness_activity", "harness_opencode_settings", "harness_start_admission",
    "harness_send_admission",
    "harness_native_import_check",
    "harness_turn_history", "harness_turn_attachments", "harness_fork_receipt", "harness_question_left",
    "harness_policy", "harness_audit",
];

/// Ce qu'un client peut demander au Kernel à travers le propriétaire. Les méthodes du serveur
/// (`server_shutdown`…) et le contrat mobile (`mobile_*`) ne passent jamais : l'arrêt est une
/// commande du service, et aucun rattachement distant n'est annoncé.
pub(crate) fn relayed(method: &str) -> bool {
    matches!(method, "subscribe" | "server_methods" | "server_version")
        || (method.starts_with("harness_") && !matches!(method, "harness_mcp_serve" | "harness_mcp_reply" | "harness_mcp_gateway"))
}

/// Une méthode qui peut changer une session, un réglage ou le disque.
pub fn is_mutation(method: &str) -> bool {
    !READS.contains(&method)
}

/// Le choix fait pour un profil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Le daemon vit et s'arrête avec inser : le comportement historique.
    #[default]
    Bound,
    /// Un propriétaire dédié garde le daemon après la fermeture d'inser.
    Persistent,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModeFile {
    format: u32,
    mode: Mode,
    profile: PathBuf,
    /// La dernière génération du propriétaire quand ce choix a été fait : un arrêt demandé avant
    /// lui ne vaut plus.
    #[serde(default)]
    chosen_after: u64,
}

/// L'état écrit par le propriétaire, seul écrivain de `owner.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordState {
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
    /// Le Kernel a fermé sa sortie alors que le propriétaire vivait.
    Lost,
}

/// Une commande transmise au Kernel dont la réponse n'est pas encore revenue. Écrite avant
/// l'envoi : après une panne, elle devient un effet incertain, jamais renvoyée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inflight {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

/// Pourquoi l'effet d'une commande n'est pas connu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cause {
    /// Le client est parti avant la réponse.
    ClientLeft,
    /// Le Kernel n'a pas répondu dans le délai.
    NoAnswer,
    /// Le Kernel s'est arrêté pendant la commande.
    HostLost,
    /// Le propriétaire précédent s'est interrompu pendant la commande.
    HostInterrupted,
}

/// Un effet à vérifier dans le fil avant toute reprise. Le contenu de la commande n'est pas gardé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Uncertain {
    pub generation: u64,
    pub method: String,
    #[serde(default)]
    pub task_id: Option<String>,
    pub cause: Cause,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub format: u32,
    pub service_version: u32,
    pub generation: u64,
    pub state: RecordState,
    /// Pour l'affichage seulement : inser ne signale ni ne tue un processus d'après ce numéro.
    pub pid: u32,
    pub profile: PathBuf,
    #[serde(default)]
    pub reason: Option<String>,
    /// La génération interrompue sans arrêt propre, tant qu'aucun écrivain ne l'a reconnue.
    #[serde(default)]
    pub interrupted: Option<u64>,
    #[serde(default)]
    pub inflight: Vec<Inflight>,
    #[serde(default)]
    pub uncertain: Vec<Uncertain>,
}

impl Record {
    /// L'état de la génération suivante : une génération précédente qui n'a pas fini proprement
    /// est interrompue et ses commandes admises deviennent incertaines.
    fn next(previous: Option<&Record>, profile: &Path) -> Self {
        let mut record = Record {
            format: FORMAT,
            service_version: SERVICE_VERSION,
            generation: previous.map_or(1, |p| p.generation.saturating_add(1)),
            state: RecordState::Starting,
            pid: std::process::id(),
            profile: profile.to_path_buf(),
            reason: None,
            interrupted: previous.and_then(|p| p.interrupted),
            inflight: Vec::new(),
            uncertain: previous.map(|p| p.uncertain.clone()).unwrap_or_default(),
        };
        if let Some(previous) = previous {
            if previous.crashed() && (!previous.inflight.is_empty() || !previous.uncertain.is_empty()) {
                record.interrupted = Some(previous.generation);
            }
            let cause = if previous.state == RecordState::Lost { Cause::HostLost } else { Cause::HostInterrupted };
            for call in &previous.inflight {
                record.remember(Uncertain { generation: previous.generation, method: call.method.clone(), task_id: call.task_id.clone(), cause });
            }
        }
        record
    }

    /// Une génération qui tenait le profil sans l'avoir rendu.
    fn crashed(&self) -> bool {
        matches!(self.state, RecordState::Starting | RecordState::Running | RecordState::Stopping)
    }

    fn remember(&mut self, uncertain: Uncertain) {
        if self.uncertain.len() >= UNCERTAIN_MAX {
            self.uncertain.remove(0);
        }
        self.uncertain.push(uncertain);
    }
}

/// Les bornes du propriétaire et de ses clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    /// Le délai d'un client pour se présenter, et d'un rattachement pour aboutir.
    pub hello: Duration,
    /// Le délai du Kernel pour répondre à son premier `harness_status`.
    pub probe: Duration,
    /// Le délai d'une commande transmise au Kernel.
    pub call: Duration,
    /// Le délai laissé au Kernel pour s'arrêter après la fermeture de son entrée.
    pub stop_grace: Duration,
    /// La taille d'une ligne envoyée par un client.
    pub request_bytes: usize,
    /// La taille d'une ligne reçue par un client (instantané compris).
    pub reply_bytes: usize,
    pub clients: usize,
    pub calls_per_client: usize,
    /// Les événements gardés pour rattraper un client ; au-delà, il relit un instantané complet.
    pub backlog_events: usize,
    pub backlog_bytes: usize,
    /// Les messages en attente vers un client ; au-delà, il est détaché et devra se resynchroniser.
    pub queue: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            hello: Duration::from_secs(5),
            probe: Duration::from_secs(60),
            call: Duration::from_secs(300),
            stop_grace: Duration::from_secs(10),
            request_bytes: 1024 * 1024,
            reply_bytes: 64 * 1024 * 1024,
            clients: 4,
            calls_per_client: 16,
            backlog_events: 4096,
            backlog_bytes: 16 * 1024 * 1024,
            queue: 1024,
        }
    }
}

/// Ce que le propriétaire lance : le Kernel du paquet vérifié, sur le profil choisi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    pub manifest: String,
    pub profile: PathBuf,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Le journal du Kernel (son stderr), celui du mode lié.
    pub log: PathBuf,
    #[serde(default)]
    pub limits: Limits,
}

/// La commande dédiée, non graphique, du binaire d'inser qui appelle [`run_owner_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub program: PathBuf,
    /// Les arguments avant le dossier de service (`["--harness-owner"]` par exemple).
    pub args: Vec<OsString>,
}

/// Un propriétaire lancé et prêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    pub generation: u64,
    pub pid: u32,
}

/// Comment le propriétaire s'est terminé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Arrêt explicite, Kernel arrêté.
    Stopped,
    /// Le Kernel s'est arrêté de lui-même.
    Lost,
}

/// Le propriétaire tel qu'on le voit sans s'y rattacher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Absent,
    Starting,
    Running { generation: u64, pid: u32 },
    Stopping,
    /// Verrou ou état illisible, ou en train de changer : rien ne démarre.
    Indeterminate(String),
}

/// Le service d'un profil, lu sans rien lancer ni écrire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceView {
    /// Pourquoi ce poste ne peut pas garder le harness après fermeture.
    pub incompatible: Option<String>,
    pub mode: Result<Mode, String>,
    pub owner: Owner,
    pub interrupted: Option<u64>,
    pub uncertain: Vec<Uncertain>,
    /// La raison du dernier démarrage refusé du propriétaire.
    pub last_failure: Option<String>,
    /// L'utilisateur a arrêté le service depuis qu'il a choisi le mode : il ne redémarre qu'à sa
    /// demande. Une coupure (Mac éteint, processus tué, Kernel perdu) n'est pas un arrêt.
    pub stopped: bool,
}

/// L'hôte tel que son propriétaire le décrit (`service: status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub revision: u64,
    pub service_version: u32,
    pub generation: u64,
    pub pid: u32,
    pub clients: usize,
    pub writer_attached: bool,
    pub cursor: u64,
    /// Les tâches qui travaillent ; `None` : le Kernel n'a pas pu les lister (indéterminé).
    pub active: Option<Vec<String>>,
    /// Les décisions qui attendent (cartes et questions) ; `None` : indéterminé.
    pub blocking: Option<Vec<String>>,
    pub commands_in_progress: usize,
    pub interrupted: Option<u64>,
    pub uncertain: Vec<Uncertain>,
}

/// La décision donnée avant un arrêt : exactement les travaux et décisions vus.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopDecision {
    pub generation: u64,
    pub revision: u64,
    pub active: Vec<String>,
    pub blocking: Vec<String>,
}

impl StopDecision {
    /// La décision qui accepte d'arrêter ce que `status` montre ; `None` si l'état est indéterminé.
    pub fn of(status: &HostStatus) -> Option<Self> {
        Some(Self { generation: status.generation, revision: status.revision, active: status.active.clone()?, blocking: status.blocking.clone()? })
    }
}

/// Le rôle demandé au rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Writer,
    Reader,
}

/// Ce que le propriétaire répond à un rattachement accepté.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    pub manifest: String,
    pub service_version: u32,
    pub generation: u64,
    /// Ce client est l'écrivain du profil ; sinon il consulte.
    pub writer: bool,
    pub cursor: u64,
    /// Les méthodes du Kernel de cette génération. À relire après chaque rattachement.
    pub capabilities: Vec<String>,
    /// Toujours faux : aucun rattachement distant ni mobile n'est offert.
    pub remote: bool,
    #[serde(default)]
    pub interrupted: Option<u64>,
    #[serde(default)]
    pub uncertain: usize,
}

/// État des commandes relevé par le propriétaire sous le verrou de la lecture.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Effects {
    pub interrupted: bool,
    pub uncertain: usize,
    pub commands_in_progress: usize,
}

/// État effectif du client de cette application, distinct du mode choisi et du propriétaire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection {
    pub generation: u64,
    pub cursor: u64,
    pub writer: bool,
    pub interrupted: bool,
    pub uncertain: usize,
}

/// Le dossier de service d'un profil : `<profil>.service`, à côté de lui.
pub fn service_dir(profile: &Path) -> PathBuf {
    let mut name = profile.file_name().map_or_else(|| OsString::from("profile"), OsStr::to_os_string);
    name.push(SUFFIX);
    profile.with_file_name(name)
}

/// Ce poste peut-il garder un harness après la fermeture d'inser ?
pub fn compatible() -> Result<(), String> {
    if cfg!(target_os = "macos") {
        Ok(())
    } else {
        Err(tr(
            "Keeping the harness running after quitting is only available on macOS for now. Quitting stops active turns.",
            "Garder le harness actif après avoir quitté n'est disponible que sous macOS pour l'instant. Quitter arrête les tours en cours.",
        )
        .into())
    }
}

fn unreadable(path: &Path, error: &io::Error) -> String {
    tr_format!("Could not read {}: {error}", "Lecture impossible de {} : {error}", path.display())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let resolved = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p)).unwrap_or_else(|_| p.to_path_buf());
    resolved(a) == resolved(b)
}

/// Lit un petit fichier du dossier ; `None` s'il est absent.
fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(tr("Not a regular file", "Fichier ordinaire requis")));
    }
    Ok(file)
}

fn read_small(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(path, &e)),
    };
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt as _;
        let meta = file.metadata().map_err(|e| unreadable(path, &e))?;
        // SAFETY : lecture de l’identité effective de cette application.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(tr("The service file is not private.", "Le fichier du service n'est pas privé.").into());
        }
        check_private(path.parent().ok_or_else(|| tr("No parent folder.", "Dossier parent absent.").to_owned())?, true)?;
    }
    let mut bytes = Vec::new();
    file.take(FILE_MAX + 1).read_to_end(&mut bytes).map_err(|e| unreadable(path, &e))?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(tr_format!("{} is too large", "{} est trop grand", path.display()));
    }
    Ok(Some(bytes))
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

#[derive(Debug)]
enum WriteFailure {
    BeforeRename(String),
    AfterRename(String),
}

impl From<WriteFailure> for String {
    fn from(error: WriteFailure) -> Self {
        match error {
            WriteFailure::BeforeRename(reason) | WriteFailure::AfterRename(reason) => reason,
        }
    }
}

/// Après le renommage, l'ancien fichier n'est plus visible, même si la synchronisation échoue.
fn write_private(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), WriteFailure> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = NEXT.fetch_add(1, Ordering::Relaxed);
    let staged = dir.join(format!(".{name}.{}.{stamp}", std::process::id()));
    let path = dir.join(name);
    let before = |e: io::Error| WriteFailure::BeforeRename(tr_format!(
        "Could not write {}: {e}", "Écriture impossible de {} : {e}", path.display()
    ));
    let mut file = private_options().open(&staged).map_err(before)?;
    let mut replace = || {
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(all(test, target_os = "macos"))]
        tests::fault(name, "rename")?;
        fs::rename(&staged, &path)
    };
    if let Err(e) = replace() {
        let _ = fs::remove_file(&staged);
        return Err(before(e));
    }
    let sync = || {
        #[cfg(all(test, target_os = "macos"))]
        tests::fault(name, "sync")?;
        File::open(dir)?.sync_all()
    };
    sync().map_err(|e| WriteFailure::AfterRename(tr_format!(
        "Replaced {} but could not sync its folder: {e}",
        "{} remplacé, mais synchronisation de son dossier impossible : {e}", path.display()
    )))
}

/// Crée le dossier de service privé, ou vérifie celui qui existe : un dossier ordinaire, à cet
/// utilisateur, fermé aux autres. Rend son chemin résolu.
fn prepare_dir(dir: &Path) -> Result<PathBuf, String> {
    compatible()?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::DirBuilderExt;
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(tr_format!("Could not create {}: {e}", "Création impossible de {} : {e}", dir.display())),
        }
        check_private(dir, true)?;
        dir.canonicalize().map_err(|e| unreadable(dir, &e))
    }
    #[cfg(not(target_os = "macos"))]
    unreachable!("compatible() refuse les autres plateformes")
}

/// Un chemin privé : pas un lien, à l'utilisateur effectif, sans droit pour le groupe ni les autres.
#[cfg(target_os = "macos")]
fn check_private(path: &Path, dir: bool) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, &e))?;
    // SAFETY : geteuid ne lit que l'identité du processus.
    let uid = unsafe { libc::geteuid() };
    let kind = if dir { meta.is_dir() } else { !meta.file_type().is_symlink() };
    if !kind || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(tr_format!(
            "{} is not private to this user. Nothing was started.",
            "{} n'est pas privé à cet utilisateur. Rien n'a démarré.",
            path.display()
        ));
    }
    Ok(())
}

/// Le mode choisi pour `profile`. Absent : lié. Illisible ou d'un autre profil : refus prudent.
pub fn read_mode(dir: &Path, profile: &Path) -> Result<Mode, String> {
    read_choice(dir, profile).map(|choice| choice.map_or(Mode::Bound, |file| file.mode))
}

fn read_choice(dir: &Path, profile: &Path) -> Result<Option<ModeFile>, String> {
    let path = dir.join(MODE_FILE);
    let Some(bytes) = read_small(&path)? else { return Ok(None) };
    let file: ModeFile = serde_json::from_slice(&bytes).map_err(|_| {
        tr_format!("{} is unreadable. Choose the mode again.", "{} est illisible. Choisis de nouveau le mode.", path.display())
    })?;
    if file.format != FORMAT {
        return Err(tr_format!(
            "{} comes from another version of Inser (format {}).",
            "{} vient d'une autre version d'Inser (format {}).",
            path.display(),
            file.format
        ));
    }
    if file.mode == Mode::Persistent && !same_path(&file.profile, profile) {
        return Err(tr_format!(
            "Background mode was chosen for another profile ({}).",
            "Le mode en arrière-plan a été choisi pour un autre profil ({}).",
            file.profile.display()
        ));
    }
    Ok(Some(file))
}

/// Enregistre le choix pour `profile`. Revenir au mode lié exige qu'aucun propriétaire ne
/// tienne le profil : son arrêt doit être attesté. Un profil jamais passé en arrière-plan reste
/// sans dossier de service.
pub fn write_mode(dir: &Path, profile: &Path, mode: Mode) -> Result<(), String> {
    if mode == Mode::Bound {
        if matches!(fs::symlink_metadata(dir), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Ok(());
        }
        match inspect(dir, profile).owner {
            Owner::Absent => {}
            Owner::Indeterminate(reason) => return Err(reason),
            _ => {
                return Err(tr(
                    "The background service still holds this profile. Stop it before going back to bound mode.",
                    "Le service en arrière-plan tient encore ce profil. Arrête-le avant de revenir au mode lié.",
                )
                .into())
            }
        }
    }
    let dir = prepare_dir(dir)?;
    let profile = std::path::absolute(profile).map_err(|e| unreadable(profile, &e))?;
    // Un état illisible interdit déjà tout démarrage : rien à en retenir ici.
    let chosen_after = read_record(&dir).ok().flatten().map_or(0, |r| r.generation);
    let bytes = serde_json::to_vec_pretty(&ModeFile { format: FORMAT, mode, profile, chosen_after }).map_err(|e| e.to_string())?;
    write_private(&dir, MODE_FILE, &bytes).map_err(String::from)
}

fn check_recovery(dir: &Path) -> Result<(), String> {
    for name in [RECOVERY_FILE, PENDING_FILE] {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(&path, &e)),
            Ok(_) => return Err(tr_format!(
                "Service state indeterminate. Check {} and {RECORD_FILE} before restarting.",
                "État du service indéterminé. Vérifie {} et {RECORD_FILE} avant de redémarrer.", path.display()
            )),
        }
    }
    Ok(())
}

fn read_record(dir: &Path) -> Result<Option<Record>, String> {
    let path = dir.join(RECORD_FILE);
    let Some(bytes) = read_small(&path)? else { return Ok(None) };
    let record: Record = serde_json::from_slice(&bytes)
        .map_err(|_| tr_format!("{} is unreadable", "{} est illisible", path.display()))?;
    if record.format != FORMAT {
        return Err(tr_format!(
            "{} comes from another version of Inser (format {}).",
            "{} vient d'une autre version d'Inser (format {}).",
            path.display(),
            record.format
        ));
    }
    Ok(Some(record))
}

fn write_record(dir: &Path, record: &Record) -> Result<(), WriteFailure> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| WriteFailure::BeforeRename(e.to_string()))?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(WriteFailure::BeforeRename(tr("Service state too large.", "État du service trop volumineux.").into()));
    }
    write_private(dir, RECORD_FILE, &bytes)
}

/// L'état d'un verrou, lu sans attendre. Un verrou libre est aussitôt relâché.
#[derive(Debug, PartialEq, Eq)]
enum Held {
    Free,
    Taken,
    Unknown(String),
}

fn probe(path: &Path) -> Held {
    probing(path, || {})
}

/// `during` tourne pendant que la sonde tient un verrou libre (les tests y lancent un enfant).
/// US50 · le verrou pris est rendu explicitement ([`crate::file_lock`]) : un enfant lancé par un
/// autre fil pendant la sonde garde une copie du descripteur jusqu'à son `exec`, et le propriétaire
/// lancé juste après se croyait doublé.
fn probing(path: &Path, during: impl FnOnce()) -> Held {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Held::Free,
        Err(e) => return Held::Unknown(unreadable(path, &e)),
    };
    match file.try_lock() {
        Ok(()) => {
            let _held = crate::file_lock::Locked::held(file);
            during();
            Held::Free
        }
        Err(fs::TryLockError::WouldBlock) => Held::Taken,
        Err(fs::TryLockError::Error(e)) => Held::Unknown(unreadable(path, &e)),
    }
}

fn changing() -> String {
    tr("The background service is changing state. Try again.", "Le service en arrière-plan change d'état. Réessaie.").into()
}

/// Le service de `profile`, sans rien lancer ni écrire.
pub fn inspect(dir: &Path, profile: &Path) -> ServiceView {
    let before = read_record(dir);
    let lock = probe(&dir.join(LOCK_FILE));
    let after = read_record(dir);
    let state = |r: &Result<Option<Record>, String>| r.as_ref().ok().map(|r| r.as_ref().map(|r| (r.generation, r.state)));
    let record = after.as_ref().ok().cloned().flatten();
    let owner = match (&lock, &after) {
        (Held::Unknown(reason), _) => Owner::Indeterminate(reason.clone()),
        (_, Err(reason)) => Owner::Indeterminate(reason.clone()),
        _ if state(&before) != state(&after) => Owner::Indeterminate(changing()),
        (Held::Free, _) => check_recovery(dir).map_or_else(Owner::Indeterminate, |()| Owner::Absent),
        (Held::Taken, Ok(None)) => Owner::Starting,
        (Held::Taken, Ok(Some(r))) => match r.state {
            RecordState::Running => Owner::Running { generation: r.generation, pid: r.pid },
            RecordState::Stopping => Owner::Stopping,
            _ => Owner::Starting,
        },
    };
    let crashed = lock == Held::Free && record.as_ref().is_some_and(Record::crashed);
    let (interrupted, uncertain) = match &record {
        Some(r) if crashed => {
            let next = Record::next(Some(r), profile);
            (next.interrupted, next.uncertain)
        }
        Some(r) => (r.interrupted, r.uncertain.clone()),
        None => (None, Vec::new()),
    };
    let choice = read_choice(dir, profile);
    let chosen_after = choice.as_ref().ok().and_then(Option::as_ref).map_or(0, |file| file.chosen_after);
    ServiceView {
        incompatible: compatible().err(),
        mode: choice.map(|choice| choice.map_or(Mode::Bound, |file| file.mode)),
        owner,
        interrupted,
        uncertain,
        stopped: record.as_ref().is_some_and(|r| matches!(r.state, RecordState::Stopping | RecordState::Stopped) && r.generation > chosen_after),
        last_failure: record.filter(|r| r.state == RecordState::Failed).and_then(|r| r.reason),
    }
}

/// [`inspect`], une fois passé le démarrage qu'un autre processus a commencé, sans attendre plus
/// que `limit`.
pub(super) fn inspect_settled(dir: &Path, profile: &Path, limit: Duration) -> ServiceView {
    let deadline = std::time::Instant::now() + limit;
    loop {
        let view = inspect(dir, profile);
        let moving = match &view.owner {
            Owner::Starting => true,
            Owner::Indeterminate(reason) => *reason == changing(),
            _ => false,
        };
        if !moving || std::time::Instant::now() >= deadline {
            return view;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn persistent_refusal() -> String {
    tr(
        "This profile is set to keep running in the background. Start or attach its service, or switch it back to bound mode in Settings › Application. No second harness was started.",
        "Ce profil est réglé pour continuer en arrière-plan. Démarre ou rattache son service, ou reviens au mode lié dans Réglages › Application. Aucun second harness n'a démarré.",
    )
    .into()
}

/// Le démarrage lié d'un Kernel sur `profile` est-il permis ? Un profil sans dossier de service
/// (le cas ordinaire) l'est sans rien lire de plus. Sinon, ni mode persistant, ni propriétaire
/// présent ou indéterminé : une absence de service n'autorise jamais une seconde copie.
pub fn bound_start_allowed(dir: &Path, profile: &Path) -> Result<(), String> {
    if matches!(fs::symlink_metadata(dir), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    let view = inspect(dir, profile);
    match view.mode {
        Ok(Mode::Bound) => {}
        Ok(Mode::Persistent) => return Err(persistent_refusal()),
        Err(reason) => return Err(reason),
    }
    match view.owner {
        Owner::Absent => Ok(()),
        Owner::Indeterminate(reason) => Err(reason),
        _ => Err(persistent_refusal()),
    }
}

/// Le chemin du socket, refusé s'il dépasse ce que le système accepte.
fn socket_path(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(SOCKET_FILE);
    if path.as_os_str().len() > SOCKET_MAX {
        return Err(tr_format!(
            "The service folder path is too long for a local socket ({} bytes, {SOCKET_MAX} at most). Choose a shorter data folder.",
            "Le chemin du dossier de service est trop long pour un socket local ({} octets, {SOCKET_MAX} au plus). Choisis un dossier de données plus court.",
            path.as_os_str().len()
        ));
    }
    Ok(path)
}

/// Lance le propriétaire de `launch.profile` par la commande dédiée `entry` et attend qu'il soit
/// prêt. Exige le mode persistant pour ce profil et aucun propriétaire présent. Le processus est
/// détaché du groupe d'inser : quitter inser ne l'arrête pas. S'il n'est pas prêt dans `limit`,
/// ce processus, lancé ici, est arrêté.
pub fn spawn_owner(entry: &Entry, dir: &Path, launch: &Launch, limit: Duration) -> Result<Started, String> {
    let dir = prepare_dir(dir)?;
    socket_path(&dir)?;
    if read_mode(&dir, &launch.profile)? != Mode::Persistent {
        return Err(tr(
            "Background mode is not chosen for this profile. Nothing was started.",
            "Le mode en arrière-plan n'est pas choisi pour ce profil. Rien n'a démarré.",
        )
        .into());
    }
    let view = inspect(&dir, &launch.profile);
    match view.owner {
        Owner::Absent => {}
        Owner::Indeterminate(reason) => return Err(reason),
        _ => {
            return Err(tr(
                "A background service already holds this profile. Attach to it instead.",
                "Un service en arrière-plan tient déjà ce profil. Rattache-toi à lui.",
            )
            .into())
        }
    }
    let previous = read_record(&dir)?.map_or(0, |r| r.generation);
    let bytes = serde_json::to_vec_pretty(launch).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(tr("Launch description too large.", "Description de lancement trop grande.").into());
    }
    let mut command = std::process::Command::new(&entry.program);
    command
        .args(&entry.args)
        .arg(&dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|e| tr_format!("Could not start the background service: {e}", "Impossible de démarrer le service en arrière-plan : {e}"))?;
    if let Err(e) = child.stdin.take().ok_or_else(|| io::Error::other("stdin")).and_then(|mut pipe| pipe.write_all(&bytes)) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(tr_format!("Could not send startup details: {e}", "Envoi des paramètres de démarrage impossible : {e}"));
    }
    let pid = child.id();
    let deadline = std::time::Instant::now() + limit;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            let reason = read_record(&dir).ok().flatten().filter(|r| r.generation > previous).and_then(|r| r.reason);
            return Err(reason.unwrap_or_else(|| {
                tr("The background service stopped during startup.", "Le service en arrière-plan s'est arrêté au démarrage.").into()
            }));
        }
        if let Ok(Some(record)) = read_record(&dir) {
            if record.generation > previous && record.pid == pid && record.state == RecordState::Running {
                // Recueillir sa fin quand elle viendra, sans jamais l'attendre ici.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(Started { generation: record.generation, pid });
            }
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr(
                "The background service was not ready in time and was stopped.",
                "Le service en arrière-plan n'était pas prêt à temps : il a été arrêté.",
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Le propriétaire de `config.profile`, jusqu'à son arrêt explicite ou la perte du Kernel.
/// Bloquant ; refusé hors de macOS, sans mode persistant, ou si le profil est déjà tenu.
pub fn run_owner(dir: &Path, launch: &Launch) -> Result<Ended, String> {
    compatible()?;
    #[cfg(target_os = "macos")]
    return owner::run(dir, launch);
    #[cfg(not(target_os = "macos"))]
    unreachable!("compatible() refuse les autres plateformes")
}

/// La commande interne n'accepte aucun chemin d'exécutable venant du dossier de service.
/// Son seul paramètre est lu sur le tube de la fenêtre et comparé à la cible vérifiée localement.
pub fn run_owner_command(dir: &Path, packages: Option<PathBuf>) -> i32 {
    let state = super::HarnessState::new(packages);
    let Ok((expected_dir, profile)) = state.service_paths() else { return 1 };
    if !same_path(dir, &expected_dir) || read_mode(dir, &profile) != Ok(Mode::Persistent) {
        return 1;
    }
    let Ok(root) = state.packages_dir() else { return 1 };
    receive_owner(dir, |launch| {
        let Ok(current) = state.probe(&root) else { return false };
        current.rpc_protocol == super::package::ORCHARNESS_RPC
            && same_path(&profile, &launch.profile)
            && current.manifest == launch.manifest
            && current.program == launch.program && current.args == launch.args
            && launch.log == root.join(super::LOG)
            && launch.limits == Limits::default()
    })
}

fn receive_owner(dir: &Path, validate: impl FnOnce(&Launch) -> bool) -> i32 {
    use std::io::IsTerminal as _;
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return 1;
    }
    let mut bytes = Vec::new();
    if stdin.lock().take(FILE_MAX + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > FILE_MAX {
        return 1;
    }
    let Ok(launch) = serde_json::from_slice::<Launch>(&bytes) else { return 1 };
    if !validate(&launch) {
        return 1;
    }
    match run_owner(dir, &launch) {
        Ok(Ended::Stopped) => 0,
        Ok(Ended::Lost) => 2,
        Err(_) => 1,
    }
}

/// Les tâches qui travaillent et les décisions qui attendent, d'après un instantané `subscribe`.
/// `None` si l'instantané ne les décrit pas : l'état est alors indéterminé.
pub fn jobs_of(snapshot: &Value) -> Option<(Vec<String>, Vec<String>)> {
    let ids = |items: &Value, field: &str| -> Option<Vec<String>> {
        let mut ids = items.as_array()?.iter().map(|i| i.get(field)?.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>()?;
        ids.sort();
        if ids.iter().any(|id| id.trim().is_empty()) || ids.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        Some(ids)
    };
    let tasks = snapshot.get("tasks")?.as_array()?;
    let mut active = Vec::new();
    for task in tasks {
        let state = task.get("state")?.as_str()?;
        let task_id = task.get("taskId")?.as_str()?.to_owned();
        if task_id.trim().is_empty() {
            return None;
        }
        match state {
            "starting" | "running" => active.push(task_id),
            "idle" | "failed" | "closed" => {}
            _ => return None,
        }
    }
    active.sort();
    if active.windows(2).any(|w| w[0] == w[1]) {
        return None;
    }
    let mut blocking = ids(snapshot.get("cards")?, "id")?;
    blocking.extend(ids(snapshot.get("questions")?, "id")?);
    blocking.sort();
    Some((active, blocking))
}

#[cfg(target_os = "macos")]
pub(super) fn reread() -> String {
    tr(
        "Read and apply the current service state before deciding again. Nothing was sent.",
        "Relis et applique l'état actuel du service avant de décider de nouveau. Rien n'a été envoyé.",
    ).into()
}

#[cfg(target_os = "macos")]
fn incompatible_version() -> String {
    tr(
        "Incompatible service version. Stop the service with its version of Inser, then restart it here.",
        "Version de service incompatible. Arrête le service avec sa version d'Inser puis redémarre-le ici.",
    ).into()
}

#[cfg(target_os = "macos")]
fn random_key() -> Result<[u8; 32], String> {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| tr("No secure random source", "Aucune source aléatoire sûre").to_owned())?;
    Ok(bytes)
}
