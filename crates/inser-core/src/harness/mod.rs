//! Le harness du mode Agents, hors du processus d'inser. Le paquet (`package`) désigne
//! le daemon à lancer sur `--stdio` (`daemon`) : `orcharness-kerneld` pour Orcharness,
//! `termorcharnessd` pour les paquets du catalogue signé.
//!
//! Un paquet Orcharness qui épingle `bin/orcharness-bash` offre aussi Bash : la fenêtre choisit
//! le harness ([`HarnessKind`], Réglages › Application), pris au prochain démarrage du daemon.
//! Bash tourne sur son propre profil (`orcharness-bash`, jamais celui du Kernel). S'il manque au
//! paquet, si son bac à sable est indisponible ou s'il ne démarre pas, le Kernel prend sa place,
//! et la raison est dite ([`Launched::notice`]), jamais tue.
//!
//! Les comptes, les programmes, l'usage, les fournisseurs et les serveurs MCP sont ceux de la
//! machine, pas d'un harness : sous Bash, le Kernel du même paquet tourne à côté et répond aux
//! méthodes des réglages ([`MACHINE_METHODS`]), jamais à celles des sessions.
/// US44 : rattachement Agents distant, distinct de l'accès dossier SSH et du lien de service local.
pub mod attachment;
pub mod client_tools;
mod daemon;
/// Le harness du dépôt voisin, dans une build de développement.
pub mod dev_link;
#[cfg(any(test, feature = "automation"))]
mod e2e_profile;
mod flags_file;
/// US48 : contrat invité `inser.guest/1`, distinct du rattachement d'un hôte (US44).
pub mod guest;
pub mod mobile;
mod package;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod private_files;
pub mod recovery;
mod relay;
/// US40 : règles programmées bornées, registre durable des versions et occurrences.
pub mod schedule;
pub mod service;
/// MD-01 : sessions Linux par OpenSSH, sans bascule du harness local.
pub mod ssh;
/// US41 : déclencheurs d'événements (adaptateurs, livraison dédupliquée, étapes bornées).
pub mod triggers;

pub use relay::{RelayAccount, UsageWindow, account_refusal, claude_limit, is_account_refusal};

use daemon::Daemon;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use crate::i18n::tr;
use crate::tr_format;
use crate::catalog::{lock, Checked, UpdateCheck};
pub use crate::catalog::{Phase, ReleaseInfo, Rollback};
pub use flags_file::Written;
pub use package::{Channel, KERNEL_BUILD, KERNEL_RELEASE_URL, NO_PACKAGE, NO_RELEASE, TARGET};
/// Le chemin du daemon Bash dans un paquet (`bin/orcharness-bash`, `.exe` sous Windows).
pub use package::{BASH_PROGRAM, Recovery};

/// Forme exigée par `api::task_id` : `^desk-[A-Za-z0-9_-]{3,75}$`.
pub fn is_task_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("desk-") else { return false };
    (3..=75).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Un paquet imposé avant le démarrage aurait priorité sur tout changement manuel.
pub fn fixed_package_reason() -> Option<&'static str> {
    if package::bundled() {
        Some(tr(
            "Orcharness is included in this preview. Rebuild Inser to replace it.",
            "Orcharness est inclus dans cette préversion. Recompile Inser pour le remplacer.",
        ))
    } else if package::local() {
        Some(tr(
            "Unset INSER_HARNESS_PACKAGE and restart Inser before choosing another package.",
            "Retire INSER_HARNESS_PACKAGE puis relance Inser pour choisir un autre paquet.",
        ))
    } else {
        None
    }
}

/// Version publique de macOS pour le diagnostic. Aucun nom de machine ni de compte.
pub fn system_label() -> String {
    #[cfg(target_os = "macos")]
    {
        let mut bytes = [0u8; 64];
        let mut size = bytes.len();
        // La taille passée au noyau est celle du tampon et nous ne demandons aucune écriture.
        let result = unsafe {
            libc::sysctlbyname(
                c"kern.osproductversion".as_ptr(), bytes.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0,
            )
        };
        if result == 0 {
            if let Some(version) = bytes.get(..size).and_then(|b| std::ffi::CStr::from_bytes_until_nul(b).ok())
                .and_then(|c| c.to_str().ok()).filter(|v| v.split('.').all(|n| n.parse::<u32>().is_ok()))
            {
                return format!("macOS {version}");
            }
        }
        "macOS".to_owned()
    }
    #[cfg(not(target_os = "macos"))]
    std::env::consts::OS.to_owned()
}

/// Deux raisons de refus servent aussi à la détection des paquets manquants.
/// Les traduire seulement au moment de les afficher.
pub fn message(reason: &str) -> &str {
    match reason {
        NO_PACKAGE => tr("No harness package is installed.", NO_PACKAGE),
        NO_RELEASE => tr("The selected channel has no harness release for this computer.", NO_RELEASE),
        _ => reason,
    }
}

fn closing() -> &'static str {
    tr("Inser is closing. The harness will not start", "Inser se ferme : le harness ne démarre plus")
}

/// Le journal du daemon (son stderr), à côté des paquets.
const LOG: &str = "termorcharnessd.log";
const KERNEL_DATA: &str = "ORCHARNESS_KERNEL_DATA";
/// Le dossier de données de Bash, choisi explicitement : inser le passe en `--data`.
const BASH_DATA: &str = "ORCHARNESS_BASH_DATA";
/// Le nom du profil Kernel et de celui de Bash, à côté des paquets.
const KERNEL_PROFILE: &str = "orcharness";
const BASH_PROFILE: &str = "orcharness-bash";
/// Le daemon Bash, tel qu'il se nomme dans `harness_status.version` et dans les erreurs.
const BASH_DAEMON: &str = "orcharness-bash";
/// Le délai qu'un daemon qui démarre a pour répondre : passé, il ne démarre
/// pas, et inser revient au paquet de repli.
const PROBE_LIMIT: Duration = Duration::from_secs(60);
/// Le délai laissé au service en arrière-plan pour être prêt : la sonde de son Kernel, et la marge
/// de son propre démarrage.
const SERVICE_LIMIT: Duration = Duration::from_secs(PROBE_LIMIT.as_secs() + 15);
/// Celui du Kernel qui ne sert que les réglages à côté de Bash : les sessions ne l'attendent pas
/// plus longtemps.
const MACHINE_LIMIT: Duration = Duration::from_secs(20);

/// Ce que les réglages lisent et changent de la machine, quel que soit le harness des sessions.
/// Aucune de ces méthodes n'a besoin d'une session.
const MACHINE_METHODS: &[&str] = &[
    "harness_account", "harness_engine_accounts", "harness_engine_account_add", "harness_engine_account_rename",
    "harness_engine_account_remove", "harness_login", "harness_login_url", "harness_login_device_code",
    "harness_login_cancel", "harness_logout", "harness_engine_maintenance",
    "harness_engine_install", "harness_install_cancel", "harness_engine_update", "harness_engine_places",
    "harness_set_engine_limit", "harness_kernels", "harness_provider_instances", "harness_provider_instance_add",
    "harness_provider_instance_update", "harness_provider_instance_remove", "harness_provider_endpoint_add",
    "harness_mcp_servers", "harness_mcp_add", "harness_mcp_remove", "harness_mcp_enable", "harness_mcp_probe",
    // La connexion d'un serveur nommé hors session : celui d'une extension vaut pour les deux harness.
    "harness_mcp_login", "harness_mcp_login_status", "harness_mcp_login_cancel", "harness_mcp_logout",
    "harness_opencode_settings", "harness_opencode_settings_save", "harness_activity", "harness_usage_summary",
    "harness_flags", "harness_flag_set", "harness_trusted_projects", "harness_project_trust", "harness_trust_project",
    "harness_distrust_project", "harness_secret_identities", "harness_secret_identities_save",
    "harness_secret_value_set", "harness_secret_value_remove", "harness_memory", "harness_memory_add",
    "harness_memory_decide", "harness_memory_forget", "harness_memory_resume", "harness_extensions",
    "harness_extension_review", "harness_extension_install", "harness_extension_set", "harness_extension_remove",
    "harness_extension_hook",
];
/// Les moteurs et leurs modèles tels que le Kernel les décrit, pour les réglages sous Bash, qui a
/// les siens pour les sessions.
pub const MACHINE_ENGINES: &str = "harness_machine_engines";
pub const MACHINE_MODELS: &str = "harness_machine_models";
/// L'intervalle de la préparation en arrière-plan, tant qu'inser tourne : un quart d'heure, pour
/// qu'une publication se voie vite (le catalogue pèse 64 Kio au plus ; le paquet ne se télécharge
/// qu'une fois, quand une version plus récente paraît).
const PREPARE_EVERY: Duration = Duration::from_secs(15 * 60);

/// Le harness qu'inser lance depuis le paquet : le Kernel (`launch.program`), ou Bash
/// (`bin/orcharness-bash`) quand le paquet l'épingle. Chacun a son profil et ses sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    #[default]
    Kernel,
    Bash,
}

impl HarnessKind {
    /// Son nom, tel que l'interface le dit (le même dans les deux langues).
    pub fn name(self) -> &'static str {
        match self {
            HarnessKind::Kernel => "Kernel",
            HarnessKind::Bash => "Bash",
        }
    }
}

/// Ce qui tourne, tel que la fenêtre le montre : le harness lancé, sa version annoncée, si le
/// paquet offre Bash, et pourquoi le harness choisi n'est pas celui qui tourne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launched {
    pub kind: HarnessKind,
    /// `harness_status.version` : `orcharness-kernel 0.5.5`, `orcharness-bash 0.2.0`.
    #[serde(default)]
    pub version: Option<String>,
    /// Le paquet qui tourne épingle `bin/orcharness-bash`.
    pub bash: bool,
    /// Bash était choisi mais le Kernel tourne à sa place : la raison.
    #[serde(default)]
    pub notice: Option<String>,
}

/// Le dossier d'un profil d'inser (`orcharness`, `orcharness-bash`), à côté des paquets ; un
/// dossier explicite non vide l'emporte.
fn profile_dir(packages: Option<&Path>, configured: Option<&OsStr>, folder: &str) -> Result<PathBuf, String> {
    if let Some(dir) = configured.filter(|d| !d.to_str().is_some_and(|s| s.trim().is_empty())) {
        return Ok(PathBuf::from(dir));
    }
    let local = packages
        .and_then(Path::parent)
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or(tr("Could not find the local Inser data folder for Orcharness", "dossier des données locales d'Inser introuvable pour Orcharness"))?;
    std::path::absolute(local.join(folder))
        .map_err(|e| tr_format!("Could not find the Orcharness data folder: {e}", "dossier de données d'Orcharness introuvable : {e}"))
}

/// Le profil par défaut d'orcharness est celui d'orcli. Le daemon d'inser possède
/// son propre journal et son propre verrou, à côté des paquets, même après leur
/// remplacement. Un dossier explicite reste prioritaire pour ce seul processus.
fn configure_profile(
    command: &mut Command,
    protocol: u64,
    packages: Option<&Path>,
    configured: Option<&OsStr>,
) -> Result<(), String> {
    if protocol != package::ORCHARNESS_RPC {
        return Ok(());
    }
    command.env(KERNEL_DATA, profile_dir(packages, configured, KERNEL_PROFILE)?);
    Ok(())
}

/// Le profil de Bash : `orcharness-bash` à côté de celui du Kernel (même règle pour un
/// `INSER_DATA_DIR` personnalisé), ou `ORCHARNESS_BASH_DATA`. Jamais le profil du Kernel :
/// deux harnesses sur les mêmes données mêleraient leurs sessions.
fn bash_profile(packages: Option<&Path>, configured: Option<&OsStr>, kernel: Option<&OsStr>) -> Result<PathBuf, String> {
    let bash = profile_dir(packages, configured, BASH_PROFILE)?;
    let kernel = profile_dir(packages, kernel, KERNEL_PROFILE).ok();
    let same = |a: &Path, b: &Path| {
        let resolved = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p)).unwrap_or_else(|_| p.to_path_buf());
        resolved(a) == resolved(b)
    };
    if kernel.is_some_and(|kernel| same(&bash, &kernel)) {
        return Err(tr_format!(
            "The Bash data folder must differ from the Kernel's ({}). Change {BASH_DATA}.",
            "Le dossier de données de Bash doit être distinct de celui du Kernel ({}) : change {BASH_DATA}.",
            bash.display()
        ));
    }
    Ok(bash)
}

/// Depuis le Finder, Bash ne reçoit que le PATH système. Contrairement au Kernel,
/// il y cherche directement les CLI. Garder la priorité des chemins hérités sans
/// ajouter de chemin relatif ni lancer de shell interactif.
#[cfg(target_os = "macos")]
fn bash_path(inherited: Option<&OsStr>, home: Option<&Path>) -> Result<std::ffi::OsString, String> {
    let mut paths = Vec::new();
    for dir in inherited.into_iter().flat_map(std::env::split_paths) {
        if dir.is_absolute() && !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    if paths.is_empty() {
        paths.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
    }
    // Inclure aussi les emplacements créés par une installation depuis les réglages
    // après le démarrage du daemon.
    let user = home.filter(|p| p.is_absolute()).into_iter().flat_map(|home| {
        [".local/bin", ".opencode/bin", ".grok/bin", ".bun/bin", ".npm-global/bin"].map(|dir| home.join(dir))
    });
    for dir in user.chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from)) {
        if !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    std::env::join_paths(paths).map_err(|e| tr_format!("Invalid Bash PATH: {e}", "PATH de Bash invalide : {e}"))
}

/// Un `harness_status` de Bash prêt à servir : il se dit `orcharness-bash`, et son bac à sable
/// est disponible (sinon `sandboxReason` dit pourquoi).
fn bash_ready(status: &Value) -> Result<(), String> {
    let version = status.get("version").and_then(Value::as_str).unwrap_or_default();
    if version.split_whitespace().next() != Some(BASH_DAEMON) {
        return Err(tr_format!(
            "The Bash program answered as \"{version}\", not {BASH_DAEMON}",
            "Le programme Bash s'annonce « {version} », pas {BASH_DAEMON}"
        ));
    }
    if status.get("available").and_then(Value::as_bool) != Some(true) {
        let reason = status
            .get("sandboxReason")
            .and_then(Value::as_str)
            .filter(|r| !r.trim().is_empty())
            .unwrap_or(tr("no reason given", "sans raison donnée"));
        return Err(tr_format!("The Bash sandbox is unavailable: {reason}", "Le bac à sable de Bash est indisponible : {reason}"));
    }
    Ok(())
}

/// Pourquoi un daemon qui répond ne peut pas servir, d'après son `harness_status`.
fn unavailable_reason(status: &Value) -> Option<String> {
    (status.get("available").and_then(Value::as_bool) == Some(false)).then(|| {
        status
            .get("reason")
            .and_then(Value::as_str)
            .filter(|r| !r.trim().is_empty())
            .unwrap_or(tr("no reason given", "sans raison donnée"))
            .to_owned()
    })
}

/// Ce que la fenêtre dit quand Bash, choisi, laisse la place au Kernel.
fn bash_notice(reason: &str) -> String {
    tr_format!(
        "Bash did not start, so the Kernel is running instead. {reason}",
        "Bash n'a pas démarré : le Kernel tourne à sa place. {reason}"
    )
}

pub struct HarnessState {
    #[cfg(any(test, feature = "automation"))]
    test_root: Option<PathBuf>,
    /// Dossier des paquets termorcharness (`Paths::packages_dir`) ; `None` : introuvable.
    packages_dir: Option<PathBuf>,
    daemon: Mutex<Option<Arc<Daemon>>>,
    #[cfg(target_os = "macos")]
    profiles: service::Profiles,
    #[cfg(target_os = "macos")]
    service_guard: AtomicBool,
    /// Le Kernel lancé à côté de Bash pour les réglages.
    machine: Mutex<Option<Arc<Daemon>>>,
    /// DEV-INS-307 : ce qu'inser prête à l'agent, à travers le Kernel.
    lender: Arc<client_tools::Lender>,
    package: Mutex<Option<package::Installed>>,
    /// Un seul démarrage à la fois : deux appels ne lancent pas deux daemons.
    starting: Mutex<()>,
    recovery: Mutex<recovery::Gate>,
    /// inser se ferme : aucun daemon ne démarre plus, celui qui démarrait s'arrête aussitôt.
    closing: AtomicBool,
    /// La préparation d'une mise à jour, une à la fois : celle du démarrage, de l'heure, ou
    /// demandée par la fenêtre.
    update: UpdateCheck,
    /// Le dernier démarrage refusé (paquet ou lancement) et sa raison, pour le diagnostic ;
    /// oublié au démarrage suivant qui aboutit.
    last_start: Mutex<Option<(Stage, String)>>,
    /// Les catalogues : qui les télécharge, quelles clés les signent.
    source: Arc<package::Source>,
    /// Le canal choisi par la fenêtre (Réglages › Application).
    channel: Mutex<Channel>,
    /// Le harness choisi par la fenêtre (Réglages › Application), pris au prochain démarrage.
    kind: Mutex<HarnessKind>,
    /// Le lien vers le paquet du dépôt voisin (build de debug seulement), ce que les démarrages et
    /// les vérifications en ont donné, et la fenêtre qui le suit.
    dev: Mutex<Option<dev_link::DevLink>>,
    dev_seen: Mutex<dev_link::Seen>,
    dev_watcher: Mutex<Option<dev_link::Watcher>>,
    /// Ce que le dernier démarrage abouti a lancé ; `None` avant, ou après un démarrage refusé.
    launched: Mutex<Option<Launched>>,
    /// Où en est la mise à jour, tel que la fenêtre le montre.
    status: Mutex<UpdateStatus>,
    /// La fenêtre qui suit `status` : chaque changement lui est envoyé.
    watcher: Mutex<Option<crate::Sink<UpdateStatus>>>,
    /// La build qui n'a pas démarré (retour au repli) : la préparation de fond ne la repropose
    /// pas ; une recherche demandée, si.
    rejected: Mutex<Option<String>>,
    /// La préparation de l'heure est lancée (une fois).
    ticking: AtomicBool,
    /// Réveille la préparation de l'heure à la fermeture d'inser.
    wake: Arc<(Mutex<bool>, Condvar)>,
    /// Le test d'un Bash muet abrège son délai sans écourter celui du Kernel de secours.
    bash_probe_limit: Duration,
    /// La commande dédiée qui tient un profil persistant ([`service::run_owner_command`]),
    /// déclarée par l'application qui la sert. Sans elle, le mode persistant n'est pas offert.
    service_entry: Mutex<Option<service::Entry>>,
    /// Inser a déjà joint, ou essayé de joindre, son harness depuis son ouverture.
    opened: AtomicBool,
}

impl Default for HarnessState {
    fn default() -> Self {
        Self::with_source(None, package::Source::default())
    }
}

impl ReleaseInfo {
    fn of(release: &package::Release) -> Self {
        Self::new(&release.version, &release.build, &release.notes, release.published_at.as_deref())
    }
}

/// La mise à jour du harness telle que la fenêtre la montre (`harness_update_watch`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub channel: Channel,
    pub phase: Phase,
    /// La version que la préparation vise ou a prête.
    #[serde(default)]
    pub release: Option<ReleaseInfo>,
    /// La version installée la plus récente (qui tourne, ou prise au prochain démarrage).
    #[serde(default)]
    pub installed: Option<String>,
    /// L'origine n'a pas répondu. Une copie signée du CDN peut omettre la dernière publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfirmed: Option<crate::catalog::Unconfirmed>,
    /// La dernière version du canal pour cette machine, au dernier catalogue lu.
    #[serde(default)]
    pub latest: Option<String>,
    /// La version installée est plus récente que la dernière du canal (passage de Dernière à
    /// Stable) : elle reste, jamais rétrogradée.
    #[serde(default)]
    pub ahead: bool,
    /// Le catalogue ne remplace pas ce paquet : local, ou tiers d'un autre harness.
    #[serde(default)]
    pub out_of_catalog: bool,
    /// Aucun paquet sur la machine : la préparation en cours est sa première installation.
    #[serde(default)]
    pub first_install: bool,
    #[serde(default)]
    pub rollback: Option<Rollback>,
}

/// Ce qu'a donné « Redémarrer pour mettre à jour » (`harness_update_apply`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum Applied {
    /// Le nouveau daemon tourne et répond.
    Updated { build: String },
    /// Le nouveau n'a pas démarré : le précédent a repris.
    RolledBack(Rollback),
    /// Aucun daemon ne tourne plus : la raison et la fin du journal.
    Failed { reason: String, tail: Option<String> },
}

/// Ce que la fenêtre montre d'une recherche de mise à jour (`harness_package_update`).
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateView {
    /// Paquet local (`INSER_HARNESS_PACKAGE`) : le catalogue ne le remplace pas.
    Local,
    /// Le catalogue ne propose rien de plus récent que la version installée.
    UpToDate,
    /// Aucun paquet plus récent dans le cache. La propagation n'est pas confirmée.
    Unconfirmed { reason: String },
    /// Une version plus récente est installée (maintenant ou avant) et attend le redémarrage.
    Pending { build: String },
}

impl UpdateView {
    /// `installed` : ce que la vérification vient d'installer ; `pending` : ce qui attendait déjà.
    fn of(installed: Option<String>, pending: Option<String>) -> Self {
        installed
            .or(pending)
            .map_or(Self::UpToDate, |build| Self::Pending { build })
    }
}

/// Le service persistant réserve le profil dont Bash a aussi besoin.
pub fn persistent_kernel_reason() -> &'static str {
    tr(
        "Bash needs the Kernel profile. Stop its background service and choose Stop with Inser first.",
        "Bash a besoin du profil Kernel. Arrête son service en arrière-plan et choisis d’abord Arrêter avec Inser.",
    )
}

/// Ce que la fenêtre montre du harness de la machine.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageView {
    /// Protocole du paquet installé. La version d'un programme vient de son statut.
    pub package_rpc: u64,
    pub recovery: Option<Recovery>,
    /// Le nom du paquet : « termorcharness », ou celui d'un paquet tiers (« Termorcharness »).
    pub name: String,
    pub build: String,
    /// `local`, `installé`, `catalogue`, `épinglé` ou `tiers` (installé à la main).
    pub source: &'static str,
    pub warning: Option<String>,
    pub running: bool,
    /// Une version plus récente, installée depuis le démarrage du daemon : prise au prochain.
    pub pending: Option<String>,
    /// Le harness qui tourne (Kernel ou Bash), sa version annoncée, et pourquoi ce n'est pas
    /// celui choisi.
    pub kind: HarnessKind,
    pub daemon: Option<String>,
    pub notice: Option<String>,
    /// Le paquet épingle `bin/orcharness-bash` : le choix Bash est offert.
    pub bash: bool,
}

impl HarnessState {
    /// `packages_dir` : le dossier des paquets (`Paths::packages_dir`), qui remplace
    /// `app_local_data_dir()/codeharness` de Tauri.
    pub fn new(packages_dir: Option<PathBuf>) -> Self {
        Self::with_source(packages_dir, package::Source::default())
    }

    fn with_source(packages_dir: Option<PathBuf>, source: package::Source) -> Self {
        Self {
            #[cfg(any(test, feature = "automation"))]
            test_root: std::env::var_os("INSER_E2E_ROOT").map(PathBuf::from),
            packages_dir,
            daemon: Mutex::default(),
            #[cfg(target_os = "macos")]
            profiles: service::Profiles::default(),
            #[cfg(target_os = "macos")]
            service_guard: AtomicBool::new(false),
            machine: Mutex::default(),
            lender: Arc::default(),
            package: Mutex::default(),
            starting: Mutex::default(),
            recovery: Mutex::default(),
            closing: AtomicBool::new(false),
            update: UpdateCheck::default(),
            last_start: Mutex::default(),
            source: Arc::new(source),
            channel: Mutex::default(),
            kind: Mutex::default(),
            dev: Mutex::new(dev_link::DevLink::current()),
            dev_seen: Mutex::default(),
            dev_watcher: Mutex::default(),
            launched: Mutex::default(),
            status: Mutex::default(),
            watcher: Mutex::default(),
            rejected: Mutex::default(),
            ticking: AtomicBool::new(false),
            wake: Arc::default(),
            bash_probe_limit: PROBE_LIMIT,
            service_entry: Mutex::default(),
            opened: AtomicBool::new(false),
        }
    }

    /// DEV-INS-307 : prête `tools` à l'agent, dès maintenant et à chaque lancement du Kernel.
    pub fn lend_tools(&self, tools: Arc<dyn client_tools::ClientTools>) {
        self.lender.lend(tools);
    }

    /// Le harness en service prend les outils prêtés (lu sans attendre ni lancer).
    pub fn takes_tools(&self) -> bool {
        self.lender.heard()
    }

    /// Les outils prêtés ont changé (réglage) : le Kernel l'apprend aussitôt.
    pub fn tools_changed(&self) {
        self.lender.offer();
    }

    fn packages_dir(&self) -> Result<PathBuf, String> {
        self.packages_dir
            .clone()
            .ok_or_else(|| tr("Could not find the local Inser data folder", "dossier des données locales d'Inser introuvable").to_owned())
    }

    /// Le harness à lancer au prochain démarrage du daemon ; la fenêtre le pose avant de joindre
    /// le harness, et redémarre celui qui tourne pour en changer.
    pub fn set_kind(&self, kind: HarnessKind) {
        *lock(&self.kind) = kind;
    }

    /// Ce que le dernier démarrage abouti a lancé (lu sans attendre ni lancer).
    pub fn launched(&self) -> Option<Launched> {
        let mut launched = lock(&self.launched).clone()?;
        // La prise de main change le rôle sans relancer le daemon.
        if let Some(link) = self.service_connection() {
            let public = if link.writer {
                tr("Connected to the background service. Quitting keeps this profile running.",
                   "Rattachement au service en arrière-plan. Ce profil reste actif quand tu quittes.")
            } else {
                tr("Read only. Another client controls the background service.",
                   "Consultation seule. Un autre client contrôle le service en arrière-plan.")
            };
            let notice = if link.interrupted || link.uncertain > 0 {
                tr_format!("{public} Check the threads. A previous command may have been interrupted.",
                           "{public} Vérifie les fils. Une commande précédente a pu être interrompue.")
            } else {
                public.to_owned()
            };
            launched.notice = Some(match launched.notice {
                Some(profile) => format!("{profile}\n{notice}"),
                None => notice,
            });
        }
        Some(launched)
    }

    /// Le canal des versions ; la fenêtre le pose avant de joindre le harness. Changé pendant
    /// qu'un harness tourne, le catalogue du nouveau canal est relu (en arrière-plan).
    pub fn set_channel(self: &Arc<Self>, channel: Channel) {
        let changed = std::mem::replace(&mut *lock(&self.channel), channel) != channel;
        self.report(|s| {
            if s.channel != channel {
                s.latest = None;
                s.ahead = false;
                s.unconfirmed = None;
            }
            s.channel = channel;
        });
        if changed {
            *lock(&self.rejected) = None;
            let state = Arc::clone(self);
            std::thread::spawn(move || state.prepare_in_background());
        }
    }

    /// Change ce que la fenêtre montre de la mise à jour, puis le lui envoie.
    fn report(&self, change: impl FnOnce(&mut UpdateStatus)) {
        let status = {
            let mut status = lock(&self.status);
            let before = status.clone();
            change(&mut status);
            if *status == before {
                return;
            }
            status.clone()
        };
        let watcher = lock(&self.watcher).clone();
        if let Some(watcher) = watcher {
            watcher(status);
        }
    }

    /// L'avancement d'une installation depuis le catalogue ; `false` arrête le téléchargement
    /// (inser se ferme). Le téléchargement n'est dit qu'à chaque pour cent de plus.
    /// Un rappel de la préparation du catalogue : sans effet quand Dev est la sélection active,
    /// comme pour tout paquet local, même pour un téléchargement commencé avant.
    fn report_catalog(&self, change: impl FnOnce(&mut UpdateStatus)) {
        if !self.local() {
            self.report(change);
        }
    }

    fn on_step(&self, step: package::Step) -> bool {
        match step {
            package::Step::Checking { kernel } => self.report_catalog(|s| {
                s.first_install = true;
                // Une réparation du paquet historique n'annonce jamais le Kernel.
                s.release = self.source.kernel.as_ref().filter(|_| kernel).map(ReleaseInfo::of);
                s.phase = Phase::Checking;
            }),
            package::Step::Downloading { received, total } => self.report_catalog(|s| {
                let percent = |r: u64| r.saturating_mul(100).checked_div(total).unwrap_or(0);
                let shown = match s.phase {
                    Phase::Downloading { received: before, .. } => percent(before) == percent(received),
                    _ => false,
                };
                if !shown {
                    s.phase = Phase::Downloading { received, total };
                }
            }),
            package::Step::Verifying => self.report_catalog(|s| s.phase = Phase::Verifying),
        }
        !self.closing.load(Ordering::SeqCst)
    }

    /// Lance le daemon de `installed` et attend qu'il réponde ; sinon il est arrêté, et la raison
    /// rendue. Avec la réponse, son `harness_status` (Orcharness).
    fn launch(&self, installed: &package::Installed, log: &Path, limit: Duration) -> Result<(Arc<Daemon>, Option<Value>), String> {
        let mut command = Command::new(&installed.program);
        command.args(&installed.args);
        configure_profile(
            &mut command,
            installed.rpc_protocol,
            self.packages_dir.as_deref(),
            std::env::var_os(KERNEL_DATA).as_deref(),
        )?;
        // US39 : un profil confié à un service en arrière-plan n'a jamais de seconde copie liée.
        // Un profil ordinaire n'a pas de dossier de service : rien n'est lu de plus.
        if installed.rpc_protocol == package::ORCHARNESS_RPC {
            let (dir, profile) = self.service_paths()?;
            service::bound_start_allowed(&dir, &profile)?;
        }
        let daemon = Daemon::start(&mut command, log, None)?;
        match daemon.answers(None, installed.rpc_protocol, limit) {
            Ok(status) => Ok((Arc::new(daemon), status)),
            Err(reason) => {
                daemon.stop(Duration::from_secs(5));
                Err(format!("{} {} : {reason}", installed.name, installed.build))
            }
        }
    }

    /// Lance le daemon Bash du paquet, `--data <profil Bash> --stdio`, et attend qu'il réponde
    /// comme le Kernel (RPC 4), en se disant `orcharness-bash`, bac à sable prêt ; sinon il est
    /// arrêté, et la raison rendue.
    fn launch_bash(&self, installed: &package::Installed, log: &Path) -> Result<(Arc<Daemon>, Value), String> {
        let program = installed.bash.as_ref().ok_or_else(|| {
            tr_format!(
                "This harness package does not include Bash ({}).",
                "Ce paquet de harness ne contient pas Bash ({}).",
                package::BASH_PROGRAM
            )
        })?;
        let data = self.bash_data_dir()?;
        let mut command = Command::new(program);
        command.arg("--data").arg(&data).arg(package::STDIO_ARG);
        #[cfg(target_os = "macos")]
        command.env("PATH", bash_path(std::env::var_os("PATH").as_deref(), dirs::home_dir().as_deref())?);
        // Le profil du Kernel n'a rien à faire chez Bash.
        command.env_remove(KERNEL_DATA);
        let daemon = Daemon::start(&mut command, log, None)?;
        let checked = daemon
            .answers(Some(BASH_DAEMON), package::ORCHARNESS_RPC, self.bash_probe_limit)
            .and_then(|status| status.ok_or_else(|| tr("Missing or invalid daemon RPC protocol", "protocole RPC du daemon absent ou illisible").to_owned()))
            .and_then(|status| bash_ready(&status).map(|()| status));
        match checked {
            Ok(status) => Ok((Arc::new(daemon), status)),
            Err(reason) => {
                daemon.stop(Duration::from_secs(5));
                Err(reason)
            }
        }
    }

    /// Le daemon qui tourne, lancé (et son paquet installé au besoin) s'il n'y en a pas. Une
    /// version du catalogue qui ne démarre pas laisse la place au paquet de repli.
    fn daemon(self: &Arc<Self>) -> Result<Arc<Daemon>, String> {
        self.start_daemon(true)?.ok_or_else(service_unavailable)
    }

    fn start_daemon(self: &Arc<Self>, attach: bool) -> Result<Option<Arc<Daemon>>, String> {
        if let Some(daemon) = lock(&self.daemon).as_ref().filter(|d| d.is_alive()) {
            return Ok(Some(Arc::clone(daemon)));
        }
        let _starting = lock(&self.starting);
        if self.closing.load(Ordering::SeqCst) {
            return Err(closing().into());
        }
        if let Some(daemon) = lock(&self.daemon).as_ref().filter(|d| d.is_alive()) {
            return Ok(Some(Arc::clone(daemon)));
        }
        // Retenu d'abord : un démarrage refusé plus bas ne se représente pas comme un paquet neuf.
        let selected = self.select_source();
        let root = self.packages_dir()?;
        let failed = |stage: Stage| move |e: &String| *lock(&self.last_start) = Some((stage, e.clone()));
        let channel = *lock(&self.channel);
        // Un paquet qui ne démarre plus n'est plus celui que la fenêtre montre (retiré, altéré).
        let (service_dir, profile) = self.service_paths()?;
        let persistent = service::read_mode(&service_dir, &profile)
            .inspect_err(failed(Stage::Daemon))? == service::Mode::Persistent;
        // Les réglages peuvent lire le paquet, jamais réserver la place d'écrivain.
        if persistent && !attach {
            return Ok(None);
        }
        let opening = !self.opened.swap(true, Ordering::SeqCst);
        self.stop_machine();
        // Un daemon dont la sortie s'est fermée peut encore tenir le verrou de ses données :
        // il est attendu (tué au besoin) avant qu'un autre ne démarre sur elles.
        let previous = lock(&self.daemon).take();
        if let Some(dead) = previous {
            dead.stop(Duration::from_secs(5));
        }
        let installed = (if persistent {
            // Une reconnexion n'installe ni version suivante ni autre famille.
            self.probe(&root)
        } else if let Some(dev_link::Selected::Dev(dir)) = &selected {
            dev_link::verified(dir)
        } else {
            package::ensure_with(&root, channel, &self.source, &mut |step| self.on_step(step))
        })
            .inspect_err(failed(Stage::Package))
            .inspect_err(|e| {
                *lock(&self.package) = None;
                // Un clic de reprise ne s'applique pas à un prochain paquet.
                *lock(&self.recovery) = recovery::Gate::default();
                // Sans catalogue joignable, ou sans version pour cette machine, la fenêtre dit
                // qu'il manque un paquet ; un autre échec est celui de l'installation.
                let missing = e == NO_PACKAGE || e == NO_RELEASE;
                self.report(|s| {
                    s.phase = if missing { Phase::Idle } else { Phase::Failed { reason: e.clone() } };
                    s.first_install &= !missing;
                });
            })?;
        // Le Kernel ouvre un journal même quand il ne sert que les réglages de Bash.
        // La décision précède donc les deux lancements et leur éventuel repli.
        let refused = |reason: &String| {
            *lock(&self.last_start) = Some((Stage::Daemon, reason.clone()));
            *lock(&self.launched) = None;
            self.report(|s| {
                s.phase = Phase::Idle;
                s.first_install = false;
            });
        };
        let profile_notice = self.profile_decision(&installed).inspect_err(refused)?;
        // US39 : le profil Kernel confié au service en arrière-plan (sessions, ou réglages à côté
        // de Bash) n'a pas de copie liée. Refusé avant tout lancement : ni repli, ni build écartée.
        if persistent {
            if installed.rpc_protocol != package::ORCHARNESS_RPC || *lock(&self.kind) != HarnessKind::Kernel {
                let reason = tr(
                    "This profile belongs to the background Kernel. Choose Kernel or stop the service in Settings.",
                    "Ce profil appartient au Kernel en arrière-plan. Choisis Kernel ou arrête le service dans Réglages.",
                ).to_owned();
                refused(&reason);
                return Err(reason);
            }
            service::compatible().inspect_err(refused)?;
            if opening {
                self.open_service(&installed, &service_dir, &profile).inspect_err(refused)?;
            }
            let view = service::inspect(&service_dir, &profile);
            if !matches!(view.owner, service::Owner::Running { .. }) {
                service::bound_start_allowed(&service_dir, &profile).inspect_err(refused)?;
            }
        } else if installed.rpc_protocol == package::ORCHARNESS_RPC {
            let (dir, profile) = self.service_paths().inspect_err(refused)?;
            service::bound_start_allowed(&dir, &profile).inspect_err(refused)?;
        }
        let first = lock(&self.status).first_install;
        if first || matches!(lock(&self.status).phase, Phase::Installing) {
            self.report(|s| s.phase = Phase::Installing);
        }
        let log = root.join(LOG);
        *lock(&self.launched) = None;
        // Bash choisi : son daemon d'abord. S'il ne peut pas servir, le Kernel du même paquet
        // prend sa place, et la raison reste dite (`Launched::notice`).
        let mut notice = None;
        let bash = match *lock(&self.kind) {
            HarnessKind::Kernel => None,
            HarnessKind::Bash => match self.launch_bash(&installed, &log) {
                Ok(started) => Some(started),
                Err(reason) => {
                    let said = bash_notice(&reason);
                    package::log_line(&root, &format!("[inser] {said}"));
                    notice = Some(said);
                    None
                }
            },
        };
        // L'échec du Kernel qui suit un refus de Bash dit les deux.
        let with_notice = |reason: String| match &notice {
            Some(notice) => format!("{notice}\n{reason}"),
            None => reason,
        };
        let (installed, (daemon, status), kind) = match bash {
            Some((daemon, status)) => (installed, (daemon, Some(status)), HarnessKind::Bash),
            #[cfg(target_os = "macos")]
            None if persistent => {
                // Le propriétaire peut accorder un rôle puis disparaître avant la
                // sonde ou l'instantané. Un échec ne rend pas le profil au mode lié.
                self.service_guard.store(true, Ordering::SeqCst);
                let daemon = Daemon::attach_service(&self.profiles, &service_dir, &profile, &installed.manifest).inspect_err(refused)?;
                let status = daemon.answers(None, installed.rpc_protocol, PROBE_LIMIT).inspect_err(refused)?;
                (installed, (Arc::new(daemon), status), HarnessKind::Kernel)
            }
            None => match self.launch(&installed, &log, PROBE_LIMIT) {
                Ok(started) => (installed, started, HarnessKind::Kernel),
                Err(reason) => {
                    let reason = with_notice(reason);
                    // La fin du journal de ce lancement, avant que celui du repli ne la suive.
                    let tail = read_tail(&log);
                    self.note_stopped(tail.as_deref());
                    match package::fall_back(&root, &installed) {
                        Ok(previous) => {
                            let label = package::Family::of(previous.rpc_protocol).label();
                            package::log_line(
                                &root,
                                &tr_format!("[inser] {reason}. Reverting to {label} {}", "[inser] {reason} : retour à {label} {}", previous.build),
                            );
                            let started = self.launch(&previous, &log, PROBE_LIMIT).map_err(with_notice).inspect_err(failed(Stage::Daemon))?;
                            *lock(&self.rejected) = Some(installed.build.clone());
                            let rollback = Rollback {
                                failed: installed.build.clone(),
                                restored: previous.build.clone(),
                                reason,
                                tail,
                            };
                            self.report(|s| {
                                s.phase = Phase::Failed {
                                    reason: tr_format!("{} {} could not start. Reverted to {}.", "{} {} n'a pas démarré : Inser est revenu à {}.",
                                        package::Family::of(installed.rpc_protocol).label(), rollback.failed, rollback.restored
                                    ),
                                };
                                s.rollback = Some(rollback);
                            });
                            (previous, started, HarnessKind::Kernel)
                        }
                        Err(_) => {
                            failed(Stage::Daemon)(&reason);
                            self.report(|s| s.phase = Phase::Failed { reason: reason.clone() });
                            return Err(reason);
                        }
                    }
                }
            },
        };
        *lock(&self.last_start) = None;
        self.note_unavailable(status.as_ref().and_then(unavailable_reason).as_deref());
        // Sous Bash, le Kernel sert les réglages. Sans lui, ses pages manquent et les sessions vont.
        if kind == HarnessKind::Bash {
            match self.launch(&installed, &log, PROBE_LIMIT.min(MACHINE_LIMIT)) {
                Ok((machine, beside)) => {
                    // Ses seuls événements pour inser sont les demandes d'outils prêtés.
                    let (lender, kernel) = (self.lender.clone(), Arc::downgrade(&machine));
                    machine.subscribe(Box::new(move |event| {
                        if let Some(kernel) = kernel.upgrade().filter(|_| event.get("type").and_then(Value::as_str) == Some("mcpRequest")) {
                            lender.answer(&kernel, event);
                        }
                    }));
                    self.lender.started(&machine, beside.as_ref());
                    *lock(&self.machine) = Some(machine);
                    if let Some(reason) = beside.as_ref().and_then(unavailable_reason) {
                        self.note_settings(&reason, None);
                    }
                    // Les sessions Bash joignent les serveurs MCP du Kernel à travers inser.
                    let serves = status.as_ref().and_then(|s| s.get("mcpProtocol")).and_then(Value::as_u64).unwrap_or(0) >= 1;
                    if serves {
                        if let Err(reason) = daemon.call("harness_mcp_serve", Value::Null) {
                            package::log_line(&root, &format!("[inser] Bash sans serveurs MCP : {reason}"));
                        }
                    }
                }
                Err(reason) => {
                    self.note_settings(&reason, read_tail(&log).as_deref());
                    package::log_line(&root, &format!("[inser] réglages sans Kernel : {reason}"));
                }
            }
        }
        if kind == HarnessKind::Kernel && !persistent {
            self.lender.started(&daemon, status.as_ref());
        }
        // Le repli est un paquet dont le Kernel a démarré et peut servir : Bash seul ne le prouve
        // pas, et un Kernel qui répond en se disant indisponible non plus. Le repli d'avant reste
        // alors désigné, donc gardé par le ménage. Un daemon d'avant RPC 4 n'annonce rien.
        if kind == HarnessKind::Kernel && !persistent {
            if status.as_ref().is_none_or(|s| s.get("available").and_then(Value::as_bool) == Some(true)) {
                package::remember_fallback(&root, &installed);
            } else {
                package::log_line(&root, &format!("[inser] {} {} se dit indisponible : le paquet de repli ne change pas", installed.name, installed.build));
            }
        }
        if let Some(profile) = profile_notice {
            notice = Some(match notice {
                Some(other) => format!("{profile}\n{other}"),
                None => profile,
            });
        }
        *lock(&self.launched) = Some(Launched {
            kind,
            version: status.as_ref().and_then(|s| s.get("version")).and_then(Value::as_str).map(str::to_owned),
            bash: installed.bash.is_some(),
            notice,
        });
        let installed_build = installed.build.clone();
        let out_of_catalog = installed.source == "local"
            || (installed.source == package::THIRD_PARTY && installed.id != package::CATALOG_ID);
        *lock(&self.package) = Some(installed);
        *lock(&self.daemon) = Some(Arc::clone(&daemon));
        #[cfg(target_os = "macos")]
        if !persistent {
            self.service_guard.store(false, Ordering::SeqCst);
        }
        self.report(|s| {
            if matches!(s.phase, Phase::Installing) {
                s.phase = Phase::Idle;
                s.release = None;
            }
            // Dev prend la place : une version du catalogue prête ou en route ne le concerne pas.
            if matches!(selected, Some(dev_link::Selected::Dev(_))) {
                *s = UpdateStatus { channel: s.channel, ..UpdateStatus::default() };
            }
            s.first_install = false;
            s.installed = Some(installed_build);
            s.out_of_catalog = out_of_catalog;
        });
        // `shutdown` a pu passer pendant ce démarrage, avant que le daemon ne soit rangé : il
        // s'arrête ici (le prendre de `self.daemon` évite un double arrêt).
        if self.closing.load(Ordering::SeqCst) {
            let previous = lock(&self.daemon).take();
            if let Some(daemon) = previous {
                daemon.stop(Duration::from_secs(5));
            }
            self.stop_machine();
            return Err(closing().into());
        }
        // Le daemon démarre sans attendre le réseau. Ensuite : le ménage (les versions d'avant,
        // ni celle de `current.txt`, ni celle qui tourne, ni le repli), puis la préparation d'une
        // version plus récente, installée à côté et prise au prochain démarrage.
        let dir = lock(&self.package).as_ref().map(|p| p.dir.clone());
        let state = Arc::clone(self);
        std::thread::spawn(move || {
            package::prune(&root, dir.as_deref());
            state.prepare_in_background();
        });
        self.ensure_ticking();
        Ok(Some(daemon))
    }

    /// La préparation de l'heure, lancée une fois : elle s'arrête avec inser.
    fn ensure_ticking(self: &Arc<Self>) {
        if self.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        let state = Arc::downgrade(self);
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || loop {
            let (closing, signal) = &*wake;
            let waited = signal
                .wait_timeout_while(lock(closing), PREPARE_EVERY, |closing| !*closing)
                .unwrap_or_else(|p| p.into_inner());
            if *waited.0 {
                return;
            }
            drop(waited);
            match state.upgrade() {
                Some(state) => state.prepare_in_background(),
                None => return,
            }
        });
    }

    /// La préparation de fond : seulement quand un harness a démarré (la première installation
    /// est celle du démarrage).
    fn prepare_in_background(&self) {
        if lock(&self.package).is_some() && !self.closing.load(Ordering::SeqCst) {
            let _ = self.prepare(false);
        }
    }

    /// Lit le catalogue du canal et prépare une version plus récente que celle installée :
    /// téléchargée, vérifiée, installée à côté (prise au prochain démarrage). Une préparation à
    /// la fois ; ce qu'elle donne va aussi au journal du daemon. `asked` : demandée par la
    /// fenêtre, elle repropose même une version qui n'a pas démarré.
    fn prepare(&self, asked: bool) -> Checked {
        if self.outside_catalog() {
            return Ok(None);
        }
        crate::policy::updates()?;
        self.can_change_package()?;
        let root = self.packages_dir()?;
        if asked {
            *lock(&self.rejected) = None;
        }
        self.update.run(|| {
            let checked = self.prepare_once(&root);
            // La préparation reste dans la famille du paquet qui tourne.
            let running = lock(&self.package).as_ref().map(|p| package::Family::of(p.rpc_protocol));
            let label = running
                .unwrap_or_else(|| match package::catalog_base(&root) {
                    package::Base::Kernel(_) => package::Family::Kernel,
                    package::Base::Fresh if self.source.kernel.is_some() => package::Family::Kernel,
                    _ => package::Family::Legacy,
                })
                .label();
            let line = match &checked {
                Ok(None) => return checked,
                Ok(Some(build)) => {
                    tr_format!(
                        "[inser] {label} {build} is ready and will be used at next startup",
                        "[inser] {label} {build} prêt : pris au prochain démarrage"
                    )
                }
                Err(error) => tr_format!("[inser] Could not update {label}: {error}", "[inser] mise à jour de {label} impossible : {error}"),
            };
            package::log_line(&root, &line);
            checked
        })
    }

    fn prepare_once(&self, root: &Path) -> Checked {
        let current = lock(&self.package).clone();
        // Le paquet qui tourne prouve aussi la série du Kernel si les pointeurs
        // ou le dossier ont disparu depuis son démarrage.
        let running_catalog = current.as_ref().filter(|p| package::catalogued(p.source));
        let family = match (package::catalog_base(root), running_catalog) {
            (package::Base::Fresh | package::Base::Doubt | package::Base::Kernel(None), Some(p))
                if p.rpc_protocol == package::ORCHARNESS_RPC => package::Base::Kernel(Some(p.build.clone())),
            (package::Base::Fresh | package::Base::Doubt, Some(p)) => package::Family::of(p.rpc_protocol).base(),
            (base, _) => base,
        };
        if family == package::Base::Doubt {
            let reason = package::doubt(root);
            self.report_catalog(|s| s.phase = Phase::Failed { reason: reason.clone() });
            return Err(reason);
        }
        let base = match &family {
            package::Base::OutOfCatalog => {
                self.report_catalog(|s| {
                    s.out_of_catalog = true;
                    s.unconfirmed = None;
                    s.release = None;
                    s.latest = None;
                    s.ahead = false;
                    if !matches!(s.phase, Phase::Installing) {
                        s.phase = Phase::Idle;
                    }
                });
                return Ok(None);
            }
            package::Base::Installed(base) | package::Base::Kernel(base) => base.clone(),
            package::Base::Fresh | package::Base::Doubt => None,
        };
        let channel = *lock(&self.channel);
        let running = current.as_ref().map(|p| p.build.clone());
        let installed = match (base, running.clone()) {
            (Some(a), Some(b)) if package::newer(&b, &a) => Some(b),
            (a, b) => a.or(b),
        };
        self.report_catalog(|s| {
            s.out_of_catalog = false;
            s.unconfirmed = None;
            s.installed = installed.clone();
            s.phase = Phase::Checking;
        });
        let fail = |reason: String| {
            self.report_catalog(|s| s.phase = Phase::Failed { reason: reason.clone() });
            Err(reason)
        };
        let (releases, freshness) = match package::available_read(root, channel, &self.source, &family) {
            Ok(read) => read,
            Err(reason) => return fail(reason),
        };
        if *lock(&self.channel) != channel {
            return fail(tr("The channel changed during the check. Check again.", "Le canal a changé pendant la recherche. Relancez-la.").into());
        }
        let latest = releases.first();
        let ahead = match (&installed, latest) {
            (Some(installed), Some(latest)) => package::newer(installed, &latest.build),
            _ => false,
        };
        self.report_catalog(|s| {
            if s.channel == channel {
                s.latest = latest.map(|r| r.build.clone());
                s.ahead = ahead;
                s.unconfirmed = match freshness {
                    crate::catalog::Freshness::Origin => None,
                    crate::catalog::Freshness::Cache(reason) => Some(crate::catalog::Unconfirmed { channel, reason }),
                };
            }
        });
        let rejected = lock(&self.rejected).clone();
        let label = latest
            .map(|l| package::Family::of(l.rpc_protocol))
            .or_else(|| current.as_ref().map(|p| package::Family::of(p.rpc_protocol)))
            .unwrap_or(package::Family::Legacy)
            .label();
        let refused = |build: &str| {
            let restored = running.clone().unwrap_or_default();
            fail(tr_format!(
                "{label} {build} could not start. Staying on {restored}.",
                "{label} {build} n'a pas démarré : Inser reste sur {restored}."
            ))
        };
        if let Some(latest) = latest.filter(|l| installed.as_deref().is_none_or(|i| package::newer(&l.build, i))) {
            if rejected.as_deref() == Some(latest.build.as_str()) {
                return refused(&latest.build);
            }
            self.report_catalog(|s| {
                s.release = Some(ReleaseInfo::of(latest));
                s.rollback = None;
            });
            return match package::install(root, latest, &self.source, &mut |step| self.on_step(step)) {
                // Une autre instance a posé entre-temps un paquet de l'autre famille : rien n'est
                // prêt, et il n'est pas annoncé.
                Ok(package) if package::Family::of(package.rpc_protocol) != package::Family::of(latest.rpc_protocol) => {
                    self.report_catalog(|s| {
                        s.release = None;
                        s.phase = Phase::Idle;
                    });
                    Ok(None)
                }
                Ok(package) => {
                    let release = releases
                        .iter()
                        .find(|r| r.build == package.build)
                        .map_or_else(|| ReleaseInfo::bare(&package.build), ReleaseInfo::of);
                    self.report_catalog(|s| {
                        s.release = Some(release);
                        s.installed = Some(package.build.clone());
                        s.phase = Phase::Ready;
                    });
                    Ok(Some(package.build))
                }
                Err(reason) => fail(reason),
            };
        }
        // Rien de plus récent au catalogue ; une version déjà prête attend peut-être encore.
        let pending = current.as_ref().and_then(|p| pending_for(root, p));
        match pending {
            Some(build) if rejected.as_deref() == Some(build.as_str()) => refused(&build),
            Some(build) => {
                let release = releases.iter().find(|r| r.build == build).map_or_else(|| ReleaseInfo::bare(&build), ReleaseInfo::of);
                self.report_catalog(|s| {
                    s.release = Some(release);
                    s.phase = Phase::Ready;
                });
                Ok(Some(build))
            }
            None => {
                self.report_catalog(|s| {
                    s.release = None;
                    s.phase = Phase::Idle;
                });
                Ok(None)
            }
        }
    }

    /// Le daemon qui tourne, sans en lancer un : un appel n'en démarre pas un auquel la
    /// fenêtre n'est pas abonnée (après un arrêt, « Relancer » réabonne d'abord).
    fn running(&self) -> Result<Arc<Daemon>, String> {
        lock(&self.daemon)
            .as_ref()
            .filter(|d| d.is_alive())
            .map(Arc::clone)
            .ok_or_else(|| tr("The harness stopped. Restart it.", "Le harness s'est arrêté. Relance-le.").to_owned())
    }

    /// Profil Bash résolu comme au lancement, pour sa lecture d'usage même sous Kernel.
    pub(crate) fn bash_data_dir(&self) -> Result<PathBuf, String> {
        bash_profile(
            self.packages_dir.as_deref(),
            std::env::var_os(BASH_DATA).as_deref(),
            std::env::var_os(KERNEL_DATA).as_deref(),
        )
    }

    /// Résolution locale pour la vérification ponctuelle d’une issue. Même règle
    /// qu’au lancement, sans interroger le daemon ni créer de répertoire.
    pub fn ticket_profiles(&self) -> Option<(PathBuf, PathBuf)> {
        let kernel = profile_dir(self.packages_dir.as_deref(), std::env::var_os(KERNEL_DATA).as_deref(), KERNEL_PROFILE).ok()?;
        let bash = self.bash_data_dir().ok()?;
        (kernel.is_absolute() && bash.is_absolute()).then_some((kernel, bash))
    }

    /// Le dossier de données du Kernel, ou du harness qui tourne (`harness_status`) : les historiques locaux y
    /// lisent son journal, en lecture seule, pour écarter les sessions qu'il compte déjà.
    pub(crate) fn data_dir(&self) -> Result<PathBuf, String> {
        let daemon = self.machine().map_or_else(|| self.running(), Ok)?;
        Self::daemon_data_dir(&daemon)
    }

    fn daemon_data_dir(daemon: &Daemon) -> Result<PathBuf, String> {
        let status = daemon.call("harness_status", Value::Null)?;
        status
            .get("dataDir")
            .and_then(Value::as_str)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| tr("Unknown harness data folder", "dossier de données du harness inconnu").to_owned())
    }

    /// À la fermeture d'inser : le daemon s'arrête avec ses agents, le journal les garde. Un
    /// démarrage en cours n'attend pas (un téléchargement peut durer) : il s'arrête de lui-même
    /// en voyant `closing`. La préparation de l'heure s'arrête aussi.
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.cancel_recovery();
        let (closing, signal) = &*self.wake;
        *lock(closing) = true;
        signal.notify_all();
        let previous = lock(&self.daemon).take();
        if let Some(daemon) = previous {
            daemon.stop(Duration::from_secs(5));
        }
        self.stop_machine();
    }

    fn stop_machine(&self) {
        let machine = lock(&self.machine).take();
        if let Some(machine) = machine {
            machine.stop(Duration::from_secs(5));
        }
    }

    /// Le Kernel qui sert les réglages à côté de Bash ; `None` quand un seul harness tourne.
    fn machine(&self) -> Option<Arc<Daemon>> {
        lock(&self.machine).as_ref().map(Arc::clone)
    }

    /// Une demande MCP d'une session Bash, passée au Kernel qui tient les serveurs, et sa réponse.
    /// inser n'y change rien : Bash a déjà décidé l'appel, avec les arguments envoyés.
    fn serve_mcp(machine: Option<Arc<Daemon>>, bash: &Daemon, event: Value) {
        let request = event.get("request").cloned().unwrap_or_default();
        let answer = match machine {
            Some(machine) => machine.call_long("harness_mcp_gateway", request),
            None => Err(tr("MCP servers are unavailable. Restart the harness.", "Serveurs MCP indisponibles. Relance le harness.").to_owned()),
        };
        let reply = match answer {
            Ok(result) => serde_json::json!({ "id": event.get("id"), "result": result }),
            Err(error) => serde_json::json!({ "id": event.get("id"), "error": error }),
        };
        let _ = bash.call("harness_mcp_reply", reply);
    }

    /// Un message d'une session Bash sur un compte Claude, ChatGPT ou Grok : le Kernel à côté, qui
    /// tient les comptes, donne le dossier de celui-ci (`accountHome`), jamais une connexion : le
    /// programme officiel la lit et la renouvelle là. Le compte principal sans connexion à lui
    /// tourne sur le login du CLI, comme chez le Kernel.
    fn with_account_home(machine: Option<&Daemon>, method: &str, mut params: Value, confirmed: bool) -> Result<Value, String> {
        let Some(machine) = machine.filter(|_| matches!(method,
            "harness_start" | "harness_start_managed_worktree" | "harness_resume" | "harness_resume_managed_worktree"
            | "harness_send" | "harness_send_fresh" | "harness_rewrite_text"
        )) else {
            return Ok(params);
        };
        let account = params.get("account").and_then(Value::as_str).filter(|a| !a.is_empty() && *a != "cli").map(str::to_owned);
        // Bash nomme Claude Code à sa façon, et le lance quand aucun moteur n'est nommé.
        let engine = match params.get("engine").and_then(Value::as_str) {
            None | Some("claude" | "claude-bash") => Some("claude"),
            Some(engine @ ("codex" | "grok")) => Some(engine),
            // Un moteur sans comptes à lui : Bash le refuse lui-même.
            Some(_) => None,
        };
        if let Some((account, engine)) = account.zip(engine) {
            let found = machine.call("harness_engine_account_home", serde_json::json!({ "engine": engine, "account": account }))
                .map_err(|_| account_refusal().to_owned())?;
            match found.get("home").and_then(Value::as_str).filter(|home| !home.trim().is_empty()) {
                Some(home) => params["accountHome"] = Value::from(home),
                None if !confirmed && account == "default" && found.get("home") == Some(&Value::Null) => {
                    params["account"] = Value::from("cli");
                }
                None => return Err(account_refusal().to_owned()),
            }
        }
        Ok(params)
    }

    /// Le daemon est publié après son éventuel voisin, retiré avant lui.
    /// Les saisir ensemble sans prendre le verrou d'un démarrage (E/S longues).
    fn route(&self) -> Result<Route, String> {
        let held = lock(&self.daemon);
        let primary = held.as_ref().filter(|d| d.is_alive())
            .ok_or(tr("The harness stopped. Restart it.", "Le harness s'est arrêté. Relance-le."))?;
        Ok(Route { primary: primary.clone(), machine: self.machine() })
    }

    /// Arrête le daemon à la demande de la fenêtre ; le prochain appel le relance. Attend un
    /// démarrage en cours, pour arrêter aussi le daemon qu'il lance.
    fn stop(&self) -> Result<(), String> {
        let _starting = lock(&self.starting);
        let previous = lock(&self.daemon).take();
        let result = previous.map_or(Ok(()), |daemon| daemon.stop_for_restart(Duration::from_secs(5)));
        self.stop_machine();
        result
    }

    /// [`fixed_package_reason`], ou le harness de développement choisi dans cette fenêtre.
    pub fn fixed_package_reason(&self) -> Option<&'static str> {
        fixed_package_reason().or_else(|| self.local_dir().map(|_| tr(
            "The dev harness is in use. Choose Latest under Harness source before choosing another package.",
            "Le harness Dev est utilisé. Choisis Dernière dans Source du harness avant de choisir un autre paquet.",
        )))
    }

    fn can_change_package(&self) -> Result<(), String> {
        if let Some(reason) = self.fixed_package_reason() {
            return Err(reason.into());
        }
        self.service_released()
    }

    /// Le service en arrière-plan garde le paquet qui l'a lancé : aucun autre ne prend son profil.
    fn service_released(&self) -> Result<(), String> {
        let (dir, profile) = self.service_paths()?;
        match service::inspect(&dir, &profile).owner {
            service::Owner::Absent => Ok(()),
            service::Owner::Indeterminate(reason) => Err(reason),
            _ => Err(tr(
                "Stop the background service in Settings before changing its package.",
                "Arrête le service en arrière-plan dans Réglages avant de changer son paquet.",
            ).into()),
        }
    }

    /// Redémarre le harness sur la version prête : le paquet tiers qu'elle remplace n'est plus
    /// désigné (son dossier reste, comme repli), le daemon s'arrête, le nouveau démarre et
    /// répond, sinon le précédent reprend.
    fn apply(self: &Arc<Self>) -> Result<Applied, String> {
        self.can_change_package()?;
        let root = self.packages_dir()?;
        let running = lock(&self.package).clone();
        let target = running.as_ref().and_then(|p| pending_for(&root, p));
        let Some(target) = target else {
            return Err(tr("No harness update is ready.", "Aucune mise à jour du harness n'est prête.").into());
        };
        *lock(&self.rejected) = None;
        self.report(|s| {
            s.phase = Phase::Installing;
            s.rollback = None;
        });
        if running.is_some_and(|p| p.source == package::THIRD_PARTY) {
            if let Err(reason) = package::detach_third_party(&root) {
                self.report(|s| s.phase = Phase::Failed { reason: reason.clone() });
                return Err(reason);
            }
        }
        self.stop()?;
        let started = self.daemon();
        let rollback = lock(&self.status).rollback.clone();
        Ok(match (started, rollback) {
            (Ok(_), Some(rollback)) if rollback.failed == target => Applied::RolledBack(rollback),
            (Ok(_), _) => Applied::Updated {
                build: lock(&self.package).as_ref().map_or(target, |p| p.build.clone()),
            },
            (Err(reason), _) => Applied::Failed { reason, tail: read_tail(&root.join(LOG)) },
        })
    }
}

/// Lit le paquet du service sans rattachement. En mode lié, démarre le daemon au besoin.
pub async fn harness_package(state: &Arc<HarnessState>) -> Result<PackageView, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let (running, installed) = match state.start_daemon(false) {
            Ok(None) => (false, state.probe(&state.packages_dir()?)?),
            started => {
                let running = started.as_ref().is_ok_and(|d| d.as_ref().is_some_and(|d| d.is_alive()));
                let installed = lock(&state.package).clone().ok_or_else(|| {
                    started.err().unwrap_or_else(|| tr("The harness did not start", "Le harness n'a pas démarré").to_owned())
                })?;
                (running, installed)
            }
        };
        let pending = state.packages_dir().ok().and_then(|root| pending_for(&root, &installed));
        let launched = state.launched();
        Ok(PackageView {
            package_rpc: installed.rpc_protocol,
            recovery: if installed.source == "local" {
                None
            } else {
                state.packages_dir().ok().map(|root| package::recovery(&root, &installed))
            },
            name: installed.name,
            build: installed.build,
            source: if installed.source == "local" && package::bundled() { "bundled" } else { installed.source },
            warning: installed.warning,
            running,
            pending,
            kind: launched.as_ref().map(|l| l.kind).unwrap_or_default(),
            daemon: launched.as_ref().and_then(|l| l.version.clone()),
            notice: launched.filter(|_| running).and_then(|l| l.notice),
            bash: installed.bash.is_some(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// La version prête qui remplacera `running` au prochain démarrage : jamais pour le paquet de
/// développement, ni pour un paquet tiers d'un autre harness, ni d'une autre famille que la
/// sienne (un Kernel installé avant un paquet termorcharness tiers plus ancien, par exemple).
fn pending_for(root: &Path, running: &package::Installed) -> Option<String> {
    let replaced = match running.source {
        "local" => false,
        package::THIRD_PARTY => running.id == package::CATALOG_ID,
        _ => true,
    };
    replaced.then(|| package::pending_in_family(root, running)).flatten()
}

/// Prépare maintenant une version plus récente du catalogue du canal : téléchargée, vérifiée,
/// installée à côté (celle qui tourne reste jusqu'au redémarrage du harness). Une préparation
/// déjà en cours, celle du démarrage par exemple, est attendue plutôt que doublée. Sans effet
/// sur un paquet local ou tiers d'un autre harness ; un catalogue injoignable rejette la
/// promesse avec sa raison.
pub async fn harness_package_update(state: &Arc<HarnessState>) -> Result<UpdateView, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let root = state.packages_dir()?;
        if state.outside_catalog() || package::catalog_base(&root) == package::Base::OutOfCatalog {
            return Ok(UpdateView::Local);
        }
        let channel = *lock(&state.channel);
        let prepared = state.prepare(true)?;
        if *lock(&state.channel) != channel {
            return Err(tr("The channel changed during the check. Check again.", "Le canal a changé pendant la recherche. Relancez-la.").into());
        }
        let running = lock(&state.package).clone();
        let pending = running.and_then(|p| pending_for(&root, &p));
        let result = UpdateView::of(prepared, pending);
        let status = lock(&state.status);
        if let Some(unconfirmed) = status.unconfirmed.as_ref().filter(|u| {
            u.channel == channel && result == UpdateView::UpToDate
        }) {
            return Ok(UpdateView::Unconfirmed { reason: unconfirmed.reason.clone() });
        }
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Suit la mise à jour du harness : `on_status` reçoit l'état tout de suite, puis à chaque
/// changement (une fenêtre à la fois : la dernière abonnée). Lance la préparation de l'heure.
pub fn harness_update_watch(state: &Arc<HarnessState>, on_status: crate::Sink<UpdateStatus>) {
    *lock(&state.watcher) = Some(Arc::clone(&on_status));
    let status = lock(&state.status).clone();
    on_status(status);
    state.ensure_ticking();
}

/// Le canal des versions (Réglages › Application) : à poser avant de joindre le harness.
pub fn harness_set_channel(state: &Arc<HarnessState>, channel: Channel) {
    state.set_channel(channel);
}

/// Le harness à lancer (Réglages › Application) : à poser avant de joindre le harness ; pris au
/// prochain démarrage du daemon (la fenêtre redémarre celui qui tourne).
pub fn harness_set_kind(state: &Arc<HarnessState>, kind: HarnessKind) {
    state.set_kind(kind);
}

/// Ce que le dernier démarrage abouti a lancé, sans attendre ni lancer.
pub fn harness_launched(state: &Arc<HarnessState>) -> Option<Launched> {
    state.launched()
}

/// « Redémarrer pour mettre à jour » : le harness redémarre sur la version prête ; si elle ne
/// démarre pas, le paquet précédent reprend ([`Applied`]).
pub async fn harness_update_apply(state: &Arc<HarnessState>) -> Result<Applied, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.apply())
        .await
        .map_err(|e| e.to_string())?
}

/// Ce qu'une installation de paquet tiers a posé (`harness_package_install`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledView {
    pub id: String,
    pub name: String,
    pub build: String,
}

/// Installe le paquet tiers de `source` (archive `.tar.gz` ou dossier de paquet) et en fait le
/// harness d'inser (`package::install_third_party`). Le daemon qui tourne garde son paquet :
/// la fenêtre redémarre le harness pour prendre celui-ci.
pub async fn harness_package_install(
    state: &Arc<HarnessState>,
    source: PathBuf,
) -> Result<InstalledView, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        state.can_change_package()?;
        let root = state.packages_dir()?;
        let installed = package::install_third_party(&root, &source)?;
        // Un refus de paquet gardé d'un démarrage précédent ne vaut plus pour celui-ci.
        *lock(&state.last_start) = None;
        Ok(InstalledView {
            id: installed.id,
            name: installed.name,
            build: installed.build,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Retire le paquet tiers : au prochain démarrage du harness, le paquet du catalogue revient.
/// Les données du harness tiers (sessions, journal) restent sur le disque.
pub async fn harness_package_remove(state: &Arc<HarnessState>) -> Result<(), String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        state.can_change_package()?;
        let root = state.packages_dir()?;
        package::remove_third_party(&root)?;
        *lock(&state.last_start) = None;
        // Son dossier vient de partir : la fenêtre ne le montre plus comme le paquet du harness.
        let mut known = lock(&state.package);
        if known.as_ref().is_some_and(|p| p.source == package::THIRD_PARTY) {
            *known = None;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Un appel `harness_*` du contrat, ses paramètres tels quels, au daemon auquel la fenêtre est
/// abonnée (`harness_subscribe` le lance). Les méthodes du serveur (`server_shutdown`…)
/// restent à inser : la fenêtre ne les appelle pas.
pub fn harness_call(state: &Arc<HarnessState>, method: String, params: Value) -> impl std::future::Future<Output = Result<Value, String>> {
    Commands::call(state, None, method, params)
}

/// Vérifie le compte sur le daemon qui va servir le tour, y compris si le message a attendu en file.
pub fn harness_relay(state: &Arc<HarnessState>, method: String, params: Value, to: RelayAccount) -> impl std::future::Future<Output = Result<Value, String>> {
    Commands::capture(state).send(method, params, Some(to))
}

#[derive(Clone)]
struct Route {
    primary: Arc<Daemon>,
    machine: Option<Arc<Daemon>>,
}

impl Route {
    fn serving<'a>(&self, method: &'a str) -> (&Arc<Daemon>, &'a str) {
        let asked = match method {
            MACHINE_ENGINES => Some("harness_engines"),
            MACHINE_MODELS => Some("harness_models"),
            _ => None,
        };
        let daemon = self.machine.as_ref().filter(|_| asked.is_some() || MACHINE_METHODS.contains(&method)).unwrap_or(&self.primary);
        (daemon, asked.unwrap_or(method))
    }

    /// L'absence du Kernel annexe sous Bash ne donne jamais le droit d'écrire chez Bash.
    fn settings_host(&self, state: &HarnessState) -> Result<&Daemon, String> {
        self.check(state)?;
        match (&self.machine, state.machine()) {
            (Some(expected), Some(active)) if Arc::ptr_eq(expected, &active) && active.is_alive() => Ok(expected),
            (None, None) if !state.launched().is_some_and(|l| l.kind == HarnessKind::Bash) => Ok(&self.primary),
            _ => Err(tr(
                "The Kernel settings host changed or stopped. Reopen settings and try again.",
                "Le Kernel qui gère les réglages a changé ou s'est arrêté. Rouvre les réglages et réessaie.",
            ).into()),
        }
    }

    fn check(&self, state: &HarnessState) -> Result<(), String> {
        if !Arc::ptr_eq(&state.running()?, &self.primary) {
            return Err(tr("The harness changed. Check the thread before trying again.", "Le harness a changé. Vérifie le fil avant de réessayer.").into());
        }
        Ok(())
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

/// Le modèle peut préparer le dossier ou les paramètres après la décision.
/// Garder aussi un refus : un accueil ou une promotion tardifs ne le lèvent pas.
#[derive(Clone)]
pub struct Commands {
    state: Arc<HarnessState>,
    captured: Result<(Route, daemon::Permission), String>,
}

impl Commands {
    pub fn capture(state: &Arc<HarnessState>) -> Self {
        let captured = state.route().and_then(|route| {
            let permission = route.primary.capture()?;
            Ok((route, permission))
        });
        Self { state: state.clone(), captured }
    }

    /// Les lectures restent possibles pendant la reprise. Seules les commandes
    /// dépendent du droit saisi avant la préparation de leurs paramètres.
    pub fn call(state: &Arc<HarnessState>, decision: Option<&Self>, method: String, params: Value)
        -> impl std::future::Future<Output = Result<Value, String>>
    {
        let commands = if service::is_mutation(&method) && !matches!(method.as_str(), MACHINE_ENGINES | MACHINE_MODELS) {
            match decision {
                Some(previous) => Self { state: state.clone(), captured: previous.captured.clone() },
                None => Self::capture(state),
            }
        } else {
            let captured = state.route().map(|route| (route, daemon::Permission::default()));
            Self { state: state.clone(), captured }
        };
        commands.send(method, params, None)
    }

    pub fn send(self, method: String, params: Value, to: Option<RelayAccount>) -> impl std::future::Future<Output = Result<Value, String>> {
        let Self { state, captured } = self;
        blocking(move || {
            if to.as_ref().is_some_and(|to| !to.matches(&method, &params)) {
                return Err(account_refusal().to_owned());
            }
            if !method.starts_with("harness_") {
                return Err(tr_format!("Method rejected: {method}", "méthode refusée : {method}"));
            }
            let (route, permission) = captured?;
            route.check(&state)?;
            let (daemon, method) = route.serving(&method);
            daemon.check_permission(&permission)?;
            let machine = &route.machine;
            if let Some(to) = &to {
                if state.launched().is_none_or(|l| l.kind != to.kind) || (to.kind == HarnessKind::Bash) != machine.is_some() {
                    return Err(account_refusal().to_owned());
                }
                to.check(machine.as_deref().unwrap_or(daemon), &params)?;
            }
            let params = HarnessState::with_account_home(machine.as_deref(), method, params, to.is_some())?;
            if to.is_some() && !state.running().is_ok_and(|d| Arc::ptr_eq(&d, daemon)) {
                return Err(account_refusal().to_owned());
            }
            #[cfg(any(test, feature = "automation"))]
            if let Some(root) = &state.test_root {
                if method == "harness_status" {
                    let generation = lock(&daemon.test_profile).begin();
                    let result = daemon.call(method, params);
                    let launch = state.launched();
                    let rpc = lock(&state.package).as_ref().map(|p| p.rpc_protocol);
                    lock(&daemon.test_profile).finish(generation, result.as_ref().ok(), launch.as_ref(), rpc);
                    return result;
                }
                // Une relance en plein scénario invalide le contrôle du lanceur.
                if matches!(method, "harness_start" | "harness_start_managed_worktree" | "harness_send" | "harness_send_fresh"
                    | "harness_resume" | "harness_resume_managed_worktree" | "harness_steer")
                    && (!state.running().is_ok_and(|d| Arc::ptr_eq(&d, daemon)) || !lock(&daemon.test_profile).allows(root))
                {
                    return Err(tr("Nothing sent. Unverified test profile.", "Rien envoyé. Profil de test non vérifié.").to_owned());
                }
            }
            route.check(&state)?;
            daemon.call_captured(permission, method, params)
        })
    }

    pub fn flags(self, name: String, on: Option<bool>) -> impl std::future::Future<Output = Result<flags_file::Written, String>> {
        self.flags_at(name, on, None)
    }

    /// Le chemin confirmé sert uniquement de garde. Seul le Kernel choisit où écrire.
    pub fn flags_at(self, name: String, on: Option<bool>, expected: Option<String>) -> impl std::future::Future<Output = Result<flags_file::Written, String>> {
        let Self { state, captured } = self;
        blocking(move || {
            let (route, permission) = captured?;
            #[cfg(not(target_os = "macos"))]
            let _ = permission;
            let host = route.settings_host(&state)?;
            #[cfg(target_os = "macos")]
            if route.primary.connection().is_some() {
                return route.primary.service_flags(permission, name, on, expected);
            }
            let dir = HarnessState::daemon_data_dir(host)?;
            let _starting = lock(&state.starting);
            route.settings_host(&state)?;
            flags_file::set_confirmed(&dir, &name, on, expected.as_deref())
        })
    }
}

/// US61 · les règles programmées du service auquel cette fenêtre est rattachée, après `action` s'il
/// y en a une. `None` : aucun service rattaché, ou son Kernel n'offre pas l'admission par clé. Un
/// geste exige le droit d'écrire du moment où il est demandé.
pub fn harness_rules(state: &Arc<HarnessState>, action: Option<schedule::Action>)
    -> impl std::future::Future<Output = Result<Option<schedule::RegistryView>, String>> + use<>
{
    let captured = state.route().and_then(|route| {
        let permission = action.is_some().then(|| route.primary.capture()).transpose()?;
        Ok((route, permission))
    });
    let state = Arc::clone(state);
    blocking(move || {
        let (route, permission) = captured?;
        route.check(&state)?;
        #[cfg(target_os = "macos")]
        if route.primary.connection().is_some() {
            return route.primary.service_rules(permission, action);
        }
        let _ = permission;
        if action.is_some() { Err(schedule::no_upstream_guarantee()) } else { Ok(None) }
    })
}

/// Pourquoi une règle Auto ne partirait pas dans `project` (il lui faut une copie séparée), d'après
/// la lecture que fera son départ ; `None` : une copie est possible. `Err` : rien ne le dit.
pub fn harness_rule_refusal(state: &Arc<HarnessState>, project: String) -> impl std::future::Future<Output = Result<Option<String>, String>> + use<> {
    let route = state.route();
    let state = Arc::clone(state);
    blocking(move || {
        let route = route?;
        route.check(&state)?;
        if state.launched().is_some_and(|l| l.kind == HarnessKind::Bash) {
            return Err(tr("Only the Kernel runs scheduled rules.", "Seul le Kernel fait partir les règles programmées.").into());
        }
        let kind = route.primary.call("harness_folder_kind", serde_json::json!({ "folder": project }))?;
        Ok(schedule::copy_refusal(&kind, &project))
    })
}

/// Le Kernel qui sert la confiance et les réglages, y compris les drapeaux, sans lancer de daemon.
pub fn trust_status(state: &Arc<HarnessState>) -> impl std::future::Future<Output = Result<Value, String>> {
    let route = state.route();
    let state = Arc::clone(state);
    blocking(move || {
        let route = route?;
        let status = route.settings_host(&state)?.call("harness_status", Value::Null)?;
        route.settings_host(&state)?;
        Ok(status)
    })
}

/// Les noms des méthodes du daemon qui tourne (`server_methods`). Un harness d'un autre
/// protocole n'offre pas tout ce qu'inser sait appeler : la fenêtre masque ce qui manque. Sous
/// Bash, qui n'a pas cette méthode : celles des réglages que le Kernel sert à côté.
pub fn harness_methods(state: &Arc<HarnessState>) -> impl std::future::Future<Output = Result<Vec<String>, String>> {
    let route = state.route();
    let state = Arc::clone(state);
    blocking(move || {
        let route = route?;
        route.check(&state)?;
        if route.machine.is_none() && state.launched().is_some_and(|l| l.kind == HarnessKind::Bash) {
            return Ok(Vec::new());
        }
        let beside = route.machine.is_some();
        let listed = route.machine.as_ref().unwrap_or(&route.primary).call("server_methods", Value::Null)?;
        let names = listed
            .as_array()
            .ok_or(tr("Unreadable response to server_methods", "réponse illisible à server_methods"))?
            .iter()
            .filter_map(|method| method.get("name").and_then(Value::as_str).map(str::to_owned))
            .filter(|name| !beside || MACHINE_METHODS.contains(&name.as_str()))
            .collect();
        Ok(names)
    })
}

/// Le snapshot (tâches, cartes ouvertes), puis chaque update sur `on_event`. Le dernier
/// abonné au daemon qui tourne reçoit ses updates : un rechargement de la fenêtre remplace le
/// précédent, et un daemon relancé ne parle qu'à ceux qui se sont abonnés à lui.
pub async fn harness_subscribe(
    state: &Arc<HarnessState>,
    on_event: crate::Sink<Value>,
) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        let events = Box::new(move |_, event| on_event(event));
        match harness_projection(state, None, events).await? {
            service::Projection::Bound(value) | service::Projection::Snapshot(value, _) => Ok(value),
            _ => Err(service::reread()),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let state = state.clone();
        blocking(move || subscribe_bound(&state, state.daemon()?, Box::new(move |event| on_event(event)))).await
    }
}

/// L'ancien abonnement ne confirme jamais l'application. Le store qui conserve
/// la projection reçoit en plus la borne, les séquences et la poignée de lecture.
#[cfg(target_os = "macos")]
pub async fn harness_projection(
    state: &Arc<HarnessState>,
    proof: Option<service::ResumeProof>,
    events: service::ProjectionEvents,
) -> Result<service::Projection, String> {
    let state = state.clone();
    blocking(move || {
        let daemon = state.daemon()?;
        if daemon.connection().is_none() {
            return subscribe_bound(&state, daemon, Box::new(move |event| events(None, event))).map(service::Projection::Bound);
        }
        #[cfg(any(test, feature = "automation"))]
        lock(&daemon.test_profile).invalidate();
        let runtime = tokio::runtime::Handle::current();
        let worker = runtime.clone();
        let weak = Arc::downgrade(&daemon);
        let projection = daemon.project(proof.as_ref(), Box::new(move |seq, event| {
            if let Some(server) = weak.upgrade() {
                server.observe_write(&event, &worker);
            }
            events(seq, event);
        }))?;
        if let service::Projection::Snapshot(snapshot, _) = &projection {
            if let Some(cards) = snapshot.get("cards").and_then(Value::as_array) {
                for card in cards {
                    daemon.watch_write(card, &runtime);
                }
            }
        }
        Ok(projection)
    }).await
}

fn subscribe_bound(state: &Arc<HarnessState>, daemon: Arc<Daemon>, on_event: daemon::Subscriber) -> Result<Value, String> {
    #[cfg(any(test, feature = "automation"))]
    lock(&daemon.test_profile).invalidate();
    let route = state.route()?;
    if !Arc::ptr_eq(&route.primary, &daemon) {
        return Err(closing().into());
    }
    let bash = Arc::downgrade(&daemon);
    let lender = state.lender.clone();
    let machine = route.machine.as_ref().map(Arc::downgrade);
    let kernel = state.launched().is_some_and(|l| l.kind == HarnessKind::Kernel)
        && lock(&state.package).as_ref().is_some_and(|p| p.rpc_protocol == package::ORCHARNESS_RPC);
    let runtime = tokio::runtime::Handle::current();
    let worker = runtime.clone();
    daemon.subscribe(Box::new(move |event| {
        if let Some(server) = bash.upgrade().filter(|_| kernel) {
            server.observe_write(&event, &worker);
        }
        if event.get("type").and_then(Value::as_str) != Some("mcpRequest") {
            return on_event(event);
        }
        // Le Kernel demande un outil prêté par inser ; Bash, un serveur que tient le Kernel.
        if let Some(server) = bash.upgrade().filter(|_| kernel) {
            return lender.answer(&server, event);
        }
        // Sur un fil à part : celui-ci lit la sortie du daemon, réponses comprises.
        if let Some(bash) = bash.upgrade() {
            let machine = machine.as_ref().and_then(|d| d.upgrade());
            std::thread::spawn(move || HarnessState::serve_mcp(machine, &bash, event));
        }
    }));
    let snapshot = daemon.call("subscribe", Value::Null)?;
    if let Some(cards) = snapshot.get("cards").and_then(Value::as_array).filter(|_| kernel) {
        for card in cards {
            daemon.watch_write(card, &runtime);
        }
    }
    Ok(snapshot)
}

/// `runtime.goal` ou `plan.auto-advance` dans `flags.json` du harness qui tourne (`flags_file`) :
/// `on` absent le remet à son défaut. Le harness le lit à son prochain démarrage.
pub fn harness_flags_file_set(
    state: &Arc<HarnessState>,
    name: String,
    on: Option<bool>,
) -> impl std::future::Future<Output = Result<flags_file::Written, String>> {
    Commands::capture(state).flags(name, on)
}

/// Arrête le daemon (ses agents avec lui) ; le prochain appel le relance.
pub async fn harness_stop(state: &Arc<HarnessState>) -> Result<(), String> {
    let state = Arc::clone(state);
    blocking(move || state.stop()).await
}

// ---------- US39 : propriétaire de profil persistant ----------

/// Ce qu'un choix de mode a donné.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeChange {
    Applied,
    /// Un harness lié tourne : il garde son comportement jusqu'à son arrêt. Le choix s'applique
    /// au prochain départ, jamais par transfert d'un tour en cours.
    Deferred,
}

/// Le service du profil Kernel, tel que les réglages le montrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSummary {
    pub view: service::ServiceView,
    /// L'application sert la commande dédiée : le mode persistant peut être choisi.
    pub available: bool,
    /// Un harness lié tourne dans cette fenêtre.
    pub bound_running: bool,
    /// L'hôte décrit par son propriétaire, quand il tourne et répond.
    pub host: Option<Result<service::HostStatus, String>>,
}

impl HarnessState {
    /// Le dossier de service et le profil Kernel d'inser (`ORCHARNESS_KERNEL_DATA` l'emporte).
    pub fn service_paths(&self) -> Result<(PathBuf, PathBuf), String> {
        let profile = profile_dir(self.packages_dir.as_deref(), std::env::var_os(KERNEL_DATA).as_deref(), KERNEL_PROFILE)?;
        Ok((service::service_dir(&profile), profile))
    }

    /// L'application déclare la commande dédiée qui appelle [`service::run_owner_command`].
    pub fn declare_service_entry(&self, entry: service::Entry) {
        *lock(&self.service_entry) = Some(entry);
    }

    pub fn service_connection(&self) -> Option<service::Connection> {
        lock(&self.daemon).as_ref().filter(|d| d.is_alive()).and_then(|d| d.connection())
    }

    /// Rattachement commencé, même si le socket a disparu. Ne confère aucun droit.
    #[cfg(target_os = "macos")]
    pub fn attaching_to_service(&self) -> bool {
        self.service_guard.load(Ordering::SeqCst)
    }

    fn bound_running(&self) -> bool {
        lock(&self.daemon).as_ref().is_some_and(|d| d.is_alive() && d.connection().is_none())
    }

    /// Vérifier le profil juste avant de garder le choix. Un service arrêté
    /// peut encore réserver le profil Kernel au prochain démarrage.
    pub fn check_kind_change(&self, kind: HarnessKind) -> Result<(), String> {
        if kind == HarnessKind::Bash {
            let (dir, profile) = self.service_paths()?;
            if service::read_mode(&dir, &profile)? == service::Mode::Persistent {
                return Err(persistent_kernel_reason().into());
            }
        }
        Ok(())
    }

    /// Le choix du mode pour le profil Kernel. Le mode persistant exige la commande dédiée, ce
    /// poste et le Kernel ; revenir au mode lié exige l'arrêt attesté du propriétaire.
    pub fn set_service_mode(&self, mode: service::Mode) -> Result<ModeChange, String> {
        let (dir, profile) = self.service_paths()?;
        if mode == service::Mode::Persistent {
            service::compatible()?;
            if lock(&self.service_entry).is_none() {
                return Err(service_unavailable());
            }
            if *lock(&self.kind) != HarnessKind::Kernel
                || lock(&self.package).as_ref().is_some_and(|p| p.rpc_protocol != package::ORCHARNESS_RPC)
            {
                return Err(tr(
                    "Only the Kernel profile can keep running in the background.",
                    "Seul le profil Kernel peut continuer en arrière-plan.",
                )
                .into());
            }
        }
        // Un démarrage déjà engagé ne doit pas réarmer la garde après le retour au mode lié.
        #[cfg(target_os = "macos")]
        let _starting = (mode == service::Mode::Bound).then(|| lock(&self.starting));
        service::write_mode(&dir, &profile, mode)?;
        #[cfg(target_os = "macos")]
        if mode == service::Mode::Bound {
            self.service_guard.store(false, Ordering::SeqCst);
        }
        Ok(if mode == service::Mode::Persistent && self.bound_running() { ModeChange::Deferred } else { ModeChange::Applied })
    }

    /// Lance le propriétaire du profil Kernel par la commande dédiée. Refusé si un harness lié
    /// tourne encore : ses tours s'arrêteraient, aucun transfert n'est tenté.
    pub fn start_service(&self) -> Result<service::Started, String> {
        let _starting = lock(&self.starting);
        if self.closing.load(Ordering::SeqCst) {
            return Err(closing().into());
        }
        let entry = lock(&self.service_entry).clone().ok_or_else(service_unavailable)?;
        if *lock(&self.kind) != HarnessKind::Kernel {
            return Err(tr("Only the Kernel profile can keep running in the background.", "Seul le profil Kernel peut continuer en arrière-plan.").into());
        }
        if self.bound_running() {
            return Err(tr(
                "The harness is running with this window. Stop it first: its active turns would stop. The background service starts after.",
                "Le harness tourne avec cette fenêtre. Arrête-le d'abord : ses tours en cours s'arrêteraient. Le service démarre ensuite.",
            )
            .into());
        }
        let root = self.packages_dir()?;
        // Relu, jamais repris du dernier démarrage : le lien ou le pointeur a pu changer pendant que
        // l'ancien service tournait, et le propriétaire refuse un autre paquet que le choix actuel.
        self.adopt_files();
        let installed = self.probe(&root)?;
        if installed.rpc_protocol != package::ORCHARNESS_RPC {
            return Err(tr("This harness package cannot run in the background.", "Ce paquet de harness ne peut pas tourner en arrière-plan.").into());
        }
        self.profile_decision(&installed)?;
        let (dir, profile) = self.service_paths()?;
        self.spawn_service(&entry, &installed, &dir, &profile)
    }

    fn spawn_service(&self, entry: &service::Entry, installed: &package::Installed, dir: &Path, profile: &Path) -> Result<service::Started, String> {
        let launch = service::Launch {
            profile: profile.to_path_buf(),
            manifest: installed.manifest.clone(),
            program: installed.program.clone(),
            args: installed.args.clone(),
            log: self.packages_dir()?.join(LOG),
            limits: service::Limits::default(),
        };
        service::spawn_owner(entry, dir, &launch, SERVICE_LIMIT)
    }

    /// À l'ouverture d'Inser, « Continuer » vaut accord : le service absent démarre, et celui qu'une
    /// autre copie d'Inser est en train de lancer est attendu. Un service arrêté par l'utilisateur
    /// reste arrêté, un état douteux ne lance rien, et une liaison perdue ensuite ne relance rien :
    /// l'appelant refuse alors, comme avant. Le verrou du profil garde un seul propriétaire.
    fn open_service(&self, installed: &package::Installed, dir: &Path, profile: &Path) -> Result<(), String> {
        let view = service::inspect_settled(dir, profile, SERVICE_LIMIT);
        let Some(entry) = lock(&self.service_entry).clone().filter(|_| view.owner == service::Owner::Absent && !view.stopped) else {
            return Ok(());
        };
        let Err(reason) = self.spawn_service(&entry, installed, dir, profile) else { return Ok(()) };
        // Une autre copie d'Inser a pu prendre le profil entre-temps : son service est rejoint.
        match service::inspect_settled(dir, profile, SERVICE_LIMIT).owner {
            service::Owner::Running { .. } => Ok(()),
            _ => Err(tr_format!("Could not start the background service: {reason}", "Démarrage du service en arrière-plan impossible : {reason}")),
        }
    }

    /// Le service, lu sans rien lancer ; l'hôte interrogé en consultation s'il tourne.
    pub fn service_summary(&self) -> Result<ServiceSummary, String> {
        let (dir, profile) = self.service_paths()?;
        let view = service::inspect(&dir, &profile);
        let host = matches!(view.owner, service::Owner::Running { .. }).then(|| self.service_host(&dir, &profile));
        Ok(ServiceSummary { view, available: lock(&self.service_entry).is_some(), bound_running: self.bound_running(), host })
    }

    #[cfg(target_os = "macos")]
    fn service_host(&self, dir: &Path, profile: &Path) -> Result<service::HostStatus, String> {
        // Libérer le verrou avant la lecture du socket. Une fenêtre déjà
        // rattachée compte parmi les clients, même si toutes les places sont prises.
        let daemon = lock(&self.daemon).clone();
        if let Some(status) = daemon.filter(|d| d.is_alive()).and_then(|d| d.service_status()) {
            return status;
        }
        let reader = service::Attachment::attach(dir, profile, service::Role::Reader, service::Limits::default())?;
        let status = reader.status().map(|mut host| {
            // Le lecteur d'état éphémère ne représente pas une fenêtre rattachée.
            host.clients = host.clients.saturating_sub(1);
            host
        });
        reader.detach();
        status
    }

    #[cfg(not(target_os = "macos"))]
    fn service_host(&self, _: &Path, _: &Path) -> Result<service::HostStatus, String> {
        service::compatible().map(|()| unreachable!())
    }

    /// L'arrêt explicite du propriétaire, indépendant des fenêtres, avec la décision sur les
    /// travaux vus. Refusé si l'hôte voit autre chose, ou ne peut pas les lister.
    pub fn stop_service(&self, decision: &service::StopDecision) -> Result<(), String> {
        let (dir, profile) = self.service_paths()?;
        #[cfg(target_os = "macos")]
        {
            let reader = service::Attachment::attach(&dir, &profile, service::Role::Reader, service::Limits::default())?;
            reader.stop(decision)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (dir, profile, decision);
            service::compatible()
        }
    }
}

fn service_unavailable() -> String {
    tr(
        "This build of Inser cannot keep the harness running after quitting yet.",
        "Cette version d'Inser ne peut pas encore garder le harness actif après avoir quitté.",
    )
    .into()
}

/// [`HarnessState::service_summary`] hors du fil de la fenêtre.
pub async fn harness_service_summary(state: &Arc<HarnessState>) -> Result<ServiceSummary, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.service_summary()).await.map_err(|e| e.to_string())?
}

/// [`HarnessState::set_service_mode`] hors du fil de la fenêtre.
pub async fn harness_service_set_mode(state: &Arc<HarnessState>, mode: service::Mode) -> Result<ModeChange, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.set_service_mode(mode)).await.map_err(|e| e.to_string())?
}

/// [`HarnessState::start_service`] hors du fil de la fenêtre.
pub async fn harness_service_start(state: &Arc<HarnessState>) -> Result<service::Started, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.start_service()).await.map_err(|e| e.to_string())?
}

/// [`HarnessState::stop_service`] hors du fil de la fenêtre.
pub async fn harness_service_stop(state: &Arc<HarnessState>, decision: service::StopDecision) -> Result<(), String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.stop_service(&decision)).await.map_err(|e| e.to_string())?
}

// ---------- diagnostic (la fenêtre ne joint plus le harness) ----------

/// L'étape d'un démarrage refusé : le paquet (installation, vérification) ou le lancement.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Package,
    Daemon,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    Ok,
    Failed,
    Skipped,
}

/// Une étape du diagnostic : `detail` tient sur une ligne, `excerpt` est le texte technique
/// (raison complète, fin du journal).
#[derive(Debug, PartialEq, Serialize)]
pub struct Step {
    pub id: &'static str,
    pub label: &'static str,
    pub status: StepStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// Ce que `harness_diagnose` rend : le paquet puis le daemon (l'abonnement est l'affaire de la
/// fenêtre), le chemin du journal, et si le paquet est local (`INSER_HARNESS_PACKAGE`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    pub steps: Vec<Step>,
    pub log_path: Option<String>,
    pub local: bool,
}

/// Ce que l'état d'inser dit du daemon, sans le relancer.
#[derive(Debug, PartialEq)]
enum DaemonSeen {
    Running,
    /// Lancé, puis arrêté ; son code de sortie quand le système le donne.
    Exited(Option<i32>),
    /// Son lancement a été refusé, avec la raison.
    Refused(String),
    /// Aucun daemon : jamais lancé, ou arrêté à la demande.
    Absent,
}

/// Lignes et largeur gardées de la fin du journal.
const TAIL_LINES: usize = 20;
const TAIL_WIDTH: usize = 400;
/// Ce qui est lu de la fin du fichier, au plus.
const TAIL_BYTES: u64 = 16 * 1024;

/// La fin du dernier lancement dans `text` : ce qui suit le dernier repère
/// ([`daemon::LAUNCH_MARK`], lui exclu), lignes vides retirées, lignes consécutives identiques
/// regroupées (« … (×10) »), les `TAIL_LINES` dernières gardées, chacune coupée à `TAIL_WIDTH`
/// caractères ; `skip_first` : la première ligne est coupée (lecture au milieu du fichier).
fn tail_of(text: &str, skip_first: bool) -> Option<String> {
    let lines: Vec<&str> = text.lines().skip(usize::from(skip_first)).collect();
    let after = lines
        .iter()
        .rposition(|line| line.starts_with(daemon::LAUNCH_MARK))
        .map_or(0, |i| i + 1);
    let mut groups: Vec<(&str, usize)> = Vec::new();
    for line in lines[after..].iter().map(|l| l.trim_end()) {
        if line.trim().is_empty() {
            continue;
        }
        match groups.last_mut() {
            Some((last, count)) if *last == line => *count += 1,
            _ => groups.push((line, 1)),
        }
    }
    let start = groups.len().saturating_sub(TAIL_LINES);
    let kept: Vec<String> = groups[start..]
        .iter()
        .map(|(line, count)| {
            let line = match line.char_indices().nth(TAIL_WIDTH) {
                Some((cut, _)) => format!("{}…", &line[..cut]),
                None => (*line).to_owned(),
            };
            if *count > 1 {
                format!("{line} (×{count})")
            } else {
                line
            }
        })
        .collect();
    (!kept.is_empty()).then(|| kept.join("\n"))
}

/// La fin du journal du daemon, `None` s'il est absent ou vide.
fn read_tail(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let from = size.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    tail_of(&String::from_utf8_lossy(&bytes), from > 0)
}

/// Un code de sortie lisible : décimal, ou NTSTATUS en hexadécimal (`0xC0000005`).
fn exit_label(code: i32) -> String {
    if code < 0 {
        format!("0x{:08X}", code as u32)
    } else {
        code.to_string()
    }
}

/// Un paquet en échec : ce que la ligne dit, et le texte technique.
#[derive(Debug, PartialEq)]
struct PackageFailure {
    detail: String,
    excerpt: String,
}

/// L'échec du paquet tel que le diagnostic le dit. `local` : le dossier de
/// `INSER_HARNESS_PACKAGE` et s'il existe ; la variable est alors nommée, avec la marche à suivre.
fn package_failure(reason: String, local: Option<(&Path, bool)>) -> PackageFailure {
    let Some((dir, exists)) = local else {
        return PackageFailure {
            detail: tr("unavailable", "inutilisable").into(),
            excerpt: message(&reason).into(),
        };
    };
    let (detail, what) = if exists {
        (
            tr("INSER_HARNESS_PACKAGE points to an unreadable package", "INSER_HARNESS_PACKAGE pointe vers un paquet illisible"),
            tr_format!(
                "This folder does not contain a valid harness package: {reason}",
                "Ce dossier ne contient pas un paquet de harness valide : {reason}"
            ),
        )
    } else {
        (
            tr("INSER_HARNESS_PACKAGE points to a missing folder", "INSER_HARNESS_PACKAGE pointe vers un dossier absent"),
            tr("This folder does not exist.", "Ce dossier n'existe pas.").to_owned(),
        )
    };
    PackageFailure {
        detail: detail.into(),
        excerpt: tr_format!(
                "INSER_HARNESS_PACKAGE = {}\n{what}\n\nRemove this environment variable to use the catalog package, or point it to a built package. Then restart Inser.",
                "INSER_HARNESS_PACKAGE = {}\n{what}\n\nRetire cette variable d'environnement (Inser \
             installe alors le paquet du catalogue) ou fais-la pointer vers un paquet construit, \
             puis relance Inser.",
            dir.display()
        ),
    }
}

/// Les étapes paquet et daemon, d'après ce qui a été observé.
fn diagnosis_steps(
    package: Result<(String, &'static str), PackageFailure>,
    daemon: DaemonSeen,
    tail: Option<String>,
) -> Vec<Step> {
    let step = |id, label, status, detail: Option<String>, excerpt: Option<String>| Step {
        id,
        label,
        status,
        detail,
        excerpt,
    };
    let journal = || tail.clone().unwrap_or_else(|| tr("Empty log", "journal vide").to_owned());
    let package_ok = package.is_ok();
    let first = match package {
        Ok((build, source)) => step(
            "package",
            tr("Harness package", "Paquet du harness"),
            StepStatus::Ok,
            Some(format!("{build} · {}", match source {
                "installé" => tr("installed", "installé"),
                "catalogue" => tr("catalog", "catalogue"),
                "tiers" => tr("third party", "tiers"),
                "épinglé" => tr("pinned", "épinglé"),
                _ => source,
            })),
            None,
        ),
        Err(failure) => step(
            "package",
            tr("Harness package", "Paquet du harness"),
            StepStatus::Failed,
            Some(failure.detail),
            Some(failure.excerpt),
        ),
    };
    let second = match daemon {
        DaemonSeen::Running => step(
            "daemon",
            tr("Harness daemon", "Daemon du harness"),
            StepStatus::Ok,
            Some(tr("running", "en marche").into()),
            None,
        ),
        _ if !package_ok => step("daemon", tr("Harness daemon", "Daemon du harness"), StepStatus::Skipped, None, None),
        DaemonSeen::Exited(code) => step(
            "daemon",
            tr("Harness daemon", "Daemon du harness"),
            StepStatus::Failed,
            Some(code.map_or(tr("stopped", "arrêté").into(), |c| {
                tr_format!("stopped, exit code {}", "arrêté, code de sortie {}", exit_label(c))
            })),
            Some(journal()),
        ),
        DaemonSeen::Refused(reason) => step(
            "daemon",
            tr("Harness daemon", "Daemon du harness"),
            StepStatus::Failed,
            Some(tr("failed to start", "n'a pas démarré").into()),
            Some(match &tail {
                Some(tail) => format!("{reason}\n\n{tail}"),
                None => reason,
            }),
        ),
        DaemonSeen::Absent => step(
            "daemon",
            tr("Harness daemon", "Daemon du harness"),
            StepStatus::Failed,
            Some(tr("not running", "ne tourne pas").into()),
            Some(journal()),
        ),
    };
    vec![first, second]
}

/// Le paquet et le daemon tels qu'inser les voit, sans rien lancer ni installer : un daemon
/// arrêté le reste (« Réessayer » dans la fenêtre réabonne, ce qui le relance).
pub async fn harness_diagnose(state: &Arc<HarnessState>) -> Result<Diagnosis, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let root = state.packages_dir().ok();
        let log = root.as_ref().map(|root| root.join(LOG));
        let failure = lock(&state.last_start).clone();
        let known = lock(&state.package).clone();
        let package = match (&failure, known) {
            (Some((Stage::Package, reason)), _) => Err(reason.clone()),
            (_, Some(p)) => Ok((p.build, p.source)),
            (_, None) => root
                .as_deref()
                .ok_or_else(|| tr("Could not find the Inser data folder", "dossier des données d'Inser introuvable").to_owned())
                .and_then(|root| state.probe(root))
                .map(|p| (p.build, p.source)),
        }
        .map_err(|reason| match (package::local_dir(), state.local_dir()) {
            // Sa raison dit déjà le dossier et la marche à suivre.
            (None, Some(_)) => PackageFailure {
                detail: tr("the dev package cannot be used", "le paquet Dev est inutilisable").into(),
                excerpt: reason,
            },
            (local, _) => package_failure(reason, local.as_deref().map(|dir| (dir, dir.is_dir()))),
        });
        let current = lock(&state.daemon).clone();
        let daemon = match (current, failure) {
            (Some(d), _) if d.is_alive() => DaemonSeen::Running,
            (Some(d), _) => DaemonSeen::Exited(d.exit_code()),
            (None, Some((Stage::Daemon, reason))) => DaemonSeen::Refused(reason),
            (None, _) => DaemonSeen::Absent,
        };
        let tail = log.as_deref().and_then(read_tail);
        Ok(Diagnosis {
            steps: diagnosis_steps(package, daemon, tail),
            // Un journal jamais écrit (aucun daemon lancé) n'est pas montré : son chemin ne
            // mène à rien.
            log_path: log.filter(|p| p.is_file()).map(|p| p.display().to_string()),
            local: state.local(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Contre un vrai paquet (`INSER_HARNESS_PACKAGE`, construit par `bun scripts-package.ts` dans
/// termorcharness) : `cargo test --lib harness::tests -- --ignored`. Données dans un dossier jetable.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn profil_orcharness_isole_hors_des_paquets_meme_si_la_variable_est_vide() {
        let local = std::env::temp_dir().join("inser").join("local");
        let paths = crate::Paths { data_dir: None, local_data_dir: Some(local.clone()) };
        let packages = paths.packages_dir().unwrap();
        let profile = local.join("orcharness");
        let initial = std::env::var_os(KERNEL_DATA);
        for configured in [None, Some(OsStr::new("")), Some(OsStr::new("   "))] {
            let mut command = Command::new("orcharness-kerneld");
            configure_profile(&mut command, 4, Some(&packages), configured).unwrap();
            assert_eq!(
                command.get_envs().collect::<Vec<_>>(),
                [(OsStr::new(KERNEL_DATA), Some(profile.as_os_str()))],
            );
        }
        assert_eq!(std::env::var_os(KERNEL_DATA), initial);
        assert!(!profile.starts_with(&packages));
    }

    #[test]
    fn profil_orcharness_respecte_le_dossier_explicite_et_les_anciens_protocoles() {
        let dir = std::env::temp_dir().join("Profil de test");
        let mut command = Command::new("orcharness-kerneld");
        configure_profile(&mut command, 4, None, Some(dir.as_os_str())).unwrap();
        assert_eq!(
            command.get_envs().collect::<Vec<_>>(),
            [(OsStr::new(KERNEL_DATA), Some(dir.as_os_str()))],
        );
        for protocol in [1, 2] {
            let mut legacy = Command::new("termorcharnessd");
            configure_profile(&mut legacy, protocol, None, Some(dir.as_os_str())).unwrap();
            assert_eq!(legacy.get_envs().count(), 0);
        }
    }

    #[test]
    fn profil_orcharness_refuse_le_repli_sur_le_profil_partage() {
        for packages in [None, Some(Path::new("codeharness"))] {
            let mut command = Command::new("orcharness-kerneld");
            assert!(configure_profile(&mut command, 4, packages, None).is_err());
            assert_eq!(command.get_envs().count(), 0);
        }
    }

    #[test]
    fn a_check_already_running_is_awaited_and_shared_not_repeated() {
        let check = Arc::new(UpdateCheck::default());
        let (release, wait) = mpsc::channel::<()>();
        let (started, running) = mpsc::channel::<()>();
        let first = {
            let check = Arc::clone(&check);
            std::thread::spawn(move || {
                check.run(|| {
                    started.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(Some("0.2.4+ccccccc".into()))
                })
            })
        };
        running.recv().unwrap();
        let second = {
            let check = Arc::clone(&check);
            std::thread::spawn(move || check.run(|| panic!("le catalogue relu deux fois")))
        };
        // Le second attend : il ne rend rien avant la fin du premier.
        std::thread::sleep(Duration::from_millis(100));
        assert!(!second.is_finished());
        release.send(()).unwrap();
        let expected = Ok(Some("0.2.4+ccccccc".to_owned()));
        assert_eq!(first.join().unwrap(), expected);
        assert_eq!(second.join().unwrap(), expected);
        // Finie, la suivante relit le catalogue ; une panique devient une erreur, et ne bloque rien.
        assert_eq!(check.run(|| Ok(None)), Ok(None));
        assert!(check.run(|| panic!("réseau")).is_err());
        assert_eq!(
            check.run(|| Err("hors ligne".into())),
            Err("hors ligne".into())
        );
    }

    #[test]
    fn the_log_tail_keeps_the_last_lines_bounded() {
        let text: String = (1..=30).map(|i| format!("ligne {i}\n\n")).collect();
        let tail = tail_of(&text, false).unwrap();
        assert_eq!(tail.lines().count(), TAIL_LINES);
        assert!(tail.starts_with("ligne 11\n") && tail.ends_with("ligne 30"));
        // Lu au milieu du fichier : la première ligne, coupée, ne compte pas.
        assert_eq!(tail_of("ne 9\nligne 10", true).as_deref(), Some("ligne 10"));
        let long = "é".repeat(TAIL_WIDTH + 10);
        let cut = tail_of(&long, false).unwrap();
        assert_eq!(cut.chars().count(), TAIL_WIDTH + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(tail_of("\n  \n", false), None);

        let path = std::env::temp_dir().join(format!("inser-tail-{}.log", std::process::id()));
        std::fs::write(&path, "x".repeat(TAIL_BYTES as usize) + "\npanique : base verrouillée\n")
            .unwrap();
        assert_eq!(
            read_tail(&path).as_deref(),
            Some("panique : base verrouillée")
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_tail(&path), None);
    }

    #[test]
    fn the_log_tail_starts_after_the_last_launch_mark() {
        let mark = |when: &str| format!("{} {when} ---", daemon::LAUNCH_MARK);
        let text = [
            mark("2026-12-03T08:00:00Z"),
            "termorcharnessd 0.2.4 --stdio".into(),
            "environnement Python prêt".into(),
            mark("2026-12-04T09:12:03Z"),
            "Error: base verrouillée".into(),
        ]
        .join("\n");
        // Le repère lui-même n'est pas rendu, ni ce qui le précède.
        assert_eq!(
            tail_of(&text, false).as_deref(),
            Some("Error: base verrouillée")
        );
        // Un repère seul (lancement sans un mot) : rien à montrer.
        assert_eq!(tail_of(&mark("2026-12-04T09:12:03Z"), false), None);
        // Sans repère dans la fenêtre lue (journal d'avant, ou repère hors fenêtre) : tout compte.
        assert_eq!(tail_of("a\nb", false).as_deref(), Some("a\nb"));
    }

    #[test]
    fn the_log_tail_groups_identical_consecutive_lines() {
        let mut lines = vec!["début".to_owned()];
        lines.extend(std::iter::repeat_n("Error: base verrouillée".to_owned(), 10));
        lines.push("fin".into());
        lines.push("fin  ".into());
        lines.push("début".into());
        assert_eq!(
            tail_of(&lines.join("\n"), false).as_deref(),
            Some("début\nError: base verrouillée (×10)\nfin (×2)\ndébut")
        );
        // Un groupe compte pour une ligne : 30 répétitions ne poussent rien dehors.
        let many = std::iter::repeat_n("même", 30)
            .chain(["autre"])
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(tail_of(&many, false).as_deref(), Some("même (×30)\nautre"));
    }

    #[test]
    fn a_local_package_failure_names_the_variable_and_what_to_do() {
        let dir = Path::new(r"C:\termorcharness\dist\packages\termorcharness-0.2.3");
        let absent = package_failure("os error 3".into(), Some((dir, false)));
        assert_eq!(
            absent.detail,
            "INSER_HARNESS_PACKAGE points to a missing folder"
        );
        assert!(absent.excerpt.starts_with(
            r"INSER_HARNESS_PACKAGE = C:\termorcharness\dist\packages\termorcharness-0.2.3"
        ));
        assert!(absent.excerpt.contains("This folder does not exist."));
        assert!(absent.excerpt.contains("Then restart Inser"));
        let broken = package_failure("harness.json illisible".into(), Some((dir, true)));
        assert_eq!(
            broken.detail,
            "INSER_HARNESS_PACKAGE points to an unreadable package"
        );
        assert!(broken.excerpt.contains("harness.json illisible"));
        let installed = package_failure("catalogue injoignable".into(), None);
        assert_eq!(
            installed,
            PackageFailure {
                detail: "unavailable".into(),
                excerpt: "catalogue injoignable".into()
            }
        );
    }

    #[test]
    fn a_diagnosis_names_the_failed_step_and_skips_what_follows() {
        let ok = || Ok(("0.2.4+abcdef0".to_owned(), "installé"));
        let tail = Some("Error: database is locked".to_owned());
        let status = |steps: &[Step]| steps.iter().map(|s| s.status).collect::<Vec<_>>();

        let running = diagnosis_steps(ok(), DaemonSeen::Running, tail.clone());
        assert_eq!(status(&running), [StepStatus::Ok, StepStatus::Ok]);
        assert_eq!(running[0].detail.as_deref(), Some("0.2.4+abcdef0 · installed"));

        let exited = diagnosis_steps(ok(), DaemonSeen::Exited(Some(3)), tail.clone());
        assert_eq!(status(&exited), [StepStatus::Ok, StepStatus::Failed]);
        assert_eq!(exited[1].detail.as_deref(), Some("stopped, exit code 3"));
        assert_eq!(exited[1].excerpt, tail);
        let crashed = diagnosis_steps(ok(), DaemonSeen::Exited(Some(-1073741819)), None);
        assert_eq!(
            crashed[1].detail.as_deref(),
            Some("stopped, exit code 0xC0000005")
        );
        assert_eq!(crashed[1].excerpt.as_deref(), Some("Empty log"));

        let refused = diagnosis_steps(ok(), DaemonSeen::Refused("accès refusé".into()), tail);
        assert_eq!(
            refused[1].excerpt.as_deref(),
            Some("accès refusé\n\nError: database is locked")
        );

        let missing = diagnosis_steps(
            Err(package_failure("le catalogue est injoignable".into(), None)),
            DaemonSeen::Absent,
            None,
        );
        assert_eq!(status(&missing), [StepStatus::Failed, StepStatus::Skipped]);
        assert_eq!(
            missing[0].excerpt.as_deref(),
            Some("le catalogue est injoignable")
        );
        let json = serde_json::to_value(&missing[1]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "id": "daemon", "label": "Harness daemon", "status": "skipped" })
        );
    }

    #[test]
    fn refusal_codes_stay_stable_in_both_languages() {
        use crate::i18n::{Language, with_language};
        assert_eq!(message(NO_PACKAGE), "No harness package is installed.");
        assert_eq!(message(NO_RELEASE), "The selected channel has no harness release for this computer.");
        assert_eq!(message("arrêté par test"), "arrêté par test");
        with_language(Language::French, || {
            assert_eq!(message(NO_RELEASE), NO_RELEASE);
            assert_eq!(message(NO_PACKAGE), NO_PACKAGE);
            let steps = diagnosis_steps(Ok(("0.2.4+abcdef0".into(), "installé")), DaemonSeen::Running, None);
            assert_eq!(steps[0].detail.as_deref(), Some("0.2.4+abcdef0 · installé"));
            assert_eq!(steps[1].detail.as_deref(), Some("en marche"));
        });
    }

    #[test]
    fn an_update_check_reads_as_up_to_date_or_pending() {
        assert_eq!(UpdateView::of(None, None), UpdateView::UpToDate);
        let pending = |b: &str| UpdateView::Pending { build: b.into() };
        assert_eq!(
            UpdateView::of(Some("0.2.5+a".into()), None),
            pending("0.2.5+a")
        );
        // Installée au démarrage, avant la recherche : elle attend toujours.
        assert_eq!(
            UpdateView::of(None, Some("0.2.4+b".into())),
            pending("0.2.4+b")
        );
        let json = |v: &UpdateView| serde_json::to_value(v).unwrap();
        assert_eq!(
            json(&UpdateView::Local),
            serde_json::json!({ "state": "local" })
        );
        assert_eq!(
            json(&UpdateView::UpToDate),
            serde_json::json!({ "state": "upToDate" })
        );
        assert_eq!(
            json(&pending("0.2.4+b")),
            serde_json::json!({ "state": "pending", "build": "0.2.4+b" })
        );
    }

    #[test]
    fn a_removed_third_party_package_is_no_longer_shown_as_the_harness_package() {
        let work = tempfile::tempdir().unwrap();
        let state = Arc::new(HarnessState::new(Some(work.path().to_path_buf())));
        let known = |source: &'static str| package::Installed {
            id: "termorcharness".into(),
            name: "Termorcharness".into(),
            build: "0.2.4+f4c280f".into(),
            rpc_protocol: 2,
            program: work.path().join("bin/termorcharnessd"),
            args: vec!["--stdio".into()],
            source,
            warning: None,
            manifest: String::new(),
            dir: work.path().to_path_buf(),
            bash: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        if let Some(reason) = fixed_package_reason() {
            let source = work.path().join("unreadable");
            assert_eq!(runtime.block_on(harness_package_install(&state, source)).unwrap_err(), reason);
            assert_eq!(runtime.block_on(harness_package_remove(&state)).unwrap_err(), reason);
            assert!(work.path().read_dir().unwrap().next().is_none());
            return;
        }
        // Le paquet tiers retiré n'est plus le paquet connu, et un refus passé est oublié.
        *lock(&state.package) = Some(known(package::THIRD_PARTY));
        *lock(&state.last_start) = Some((Stage::Package, "ancien refus".into()));
        runtime.block_on(harness_package_remove(&state)).unwrap();
        assert!(lock(&state.package).is_none());
        assert!(lock(&state.last_start).is_none());
        // Un paquet du catalogue qui tourne n'est pas touché par le retrait d'un tiers absent.
        *lock(&state.package) = Some(known("installé"));
        runtime.block_on(harness_package_remove(&state)).unwrap();
        assert_eq!(lock(&state.package).as_ref().map(|p| p.source), Some("installé"));
    }

    #[test]
    #[ignore = "demande un paquet local (INSER_HARNESS_PACKAGE)"]
    fn the_packaged_daemon_answers_and_streams_over_stdio() {
        let root = tempfile::tempdir().unwrap();
        let installed = package::probe(root.path()).unwrap();
        assert_eq!(installed.source, "local");
        assert_eq!(installed.args, ["--stdio"]);
        // Sous Windows, on peut désigner un dossier hors du profil (AppContainer).
        let data_dir = std::env::var_os("INSER_HARNESS_TEST_DATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.path().join("data"));
        let mut args = installed.args.clone();
        args.extend(["--data".into(), data_dir.to_str().unwrap().to_owned()]);
        let (sent, received) = mpsc::channel();
        let events: daemon::Subscriber = Box::new(move |event| {
            let _ = sent.send(event);
        });
        let daemon = Daemon::start(
            Command::new(&installed.program).args(&args),
            &root.path().join("d.log"),
            Some(events),
        ).unwrap();
        daemon.answers(None, installed.rpc_protocol, PROBE_LIMIT).unwrap();
        let version = daemon.call("server_version", Value::Null).unwrap();
        assert_eq!(version, Value::String(installed.build.clone()));
        let status = daemon.call("harness_status", Value::Null).unwrap();
        assert_eq!(status["available"], true, "{status}");
        #[cfg(windows)]
        assert_eq!(status["sandbox"], "appcontainer", "{status}");
        #[cfg(target_os = "macos")]
        assert_eq!(status["sandbox"], "seatbelt", "{status}");
        let engines = daemon.call("harness_engines", Value::Null).unwrap();
        assert!(
            engines.as_array().is_some_and(|e| !e.is_empty()),
            "{engines}"
        );
        let snapshot = daemon.call("subscribe", Value::Null).unwrap();
        assert!(snapshot["tasks"].is_array(), "{snapshot}");
        if installed.rpc_protocol == package::ORCHARNESS_RPC {
            assert_eq!(status["rpcProtocol"], installed.rpc_protocol);
            assert_eq!(status["questionProtocol"], 1);
            assert!(snapshot["questions"].is_array());
            let refusal = daemon.call("harness_answer_question", serde_json::json!({
                "questionId": "question-inconnue", "answers": {}
            })).unwrap_err();
            // Le Kernel peut masquer le détail d'un diagnostic contenant les données du client.
            assert!(refusal.contains("unknown") || refusal.contains("request refused: the diagnostic contained client data"), "{refusal}");
            let after = daemon.call("harness_status", Value::Null).unwrap();
            assert_eq!(after["rpcProtocol"], installed.rpc_protocol);
        }
        let refused = daemon.call("harness_methode_inconnue", Value::Null);
        assert!(refused.is_err());
        assert!(received.try_recv().is_err(), "aucun tour : aucun événement");
        daemon.stop(Duration::from_secs(10));
        assert!(!daemon.is_alive() || daemon.call("server_version", Value::Null).is_err());
    }
}

/// La mise à jour du harness : préparation (catalogue signé par une clé de test, faux réseau),
/// redémarrage, retour au repli. Les daemons sont des scripts `sh` : Unix seulement.
#[cfg(test)]
mod update_tests {
    use super::package::testing::*;
    use super::*;

    struct Bench {
        _work: tempfile::TempDir,
        root: PathBuf,
        fake: Arc<Fake>,
        state: Arc<HarnessState>,
        seen: Arc<Mutex<Vec<UpdateStatus>>>,
    }

    /// Un harness sur un dossier jetable et un faux réseau ; chaque état montré est gardé.
    fn bench() -> Bench {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        std::fs::create_dir_all(&root).unwrap();
        let fake = Arc::new(Fake::default());
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), source(&fake)));
        let seen: Arc<Mutex<Vec<UpdateStatus>>> = Arc::default();
        let sink = Arc::clone(&seen);
        *lock(&state.watcher) = Some(Arc::new(move |status| lock(&sink).push(status)));
        Bench { _work: work, root, fake, state, seen }
    }

    impl Bench {
        fn phases(&self) -> Vec<Phase> {
            let mut phases: Vec<Phase> = lock(&self.seen).iter().map(|s| s.phase.clone()).collect();
            phases.dedup();
            phases
        }

        fn status(&self) -> UpdateStatus {
            lock(&self.state.status).clone()
        }

        /// Le daemon qui tourne, et sa build.
        fn running(&self) -> Option<String> {
            lock(&self.state.package).as_ref().map(|p| p.build.clone()).filter(|_| self.state.running().is_ok())
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.state.shutdown();
        }
    }

    fn local() -> bool {
        package::local()
    }

    fn json(value: serde_json::Value) -> serde_json::Value {
        value
    }

    #[test]
    fn a_preparation_checks_downloads_verifies_then_is_ready() {
        if local() {
            return;
        }
        let b = bench();
        install_current(&b.root, "0.2.4+aaaaaaa", "ancien");
        let notes = json(serde_json::json!({ "notes": ["Canaux Stable et Dernière", "Retour arrière"] }));
        publish(&b.fake, Channel::Stable, &[("0.2.5+bbbbbbb", "nouveau", notes)]);
        assert_eq!(b.state.prepare(true), Ok(Some("0.2.5+bbbbbbb".into())));
        let phases = b.phases();
        assert_eq!(phases.first(), Some(&Phase::Checking));
        assert!(matches!(phases[1], Phase::Downloading { received: 0, .. }), "{phases:?}");
        assert_eq!(&phases[phases.len() - 2..], [Phase::Verifying, Phase::Ready]);
        // Le téléchargement n'avance que vers sa taille, sans reculer.
        let received: Vec<(u64, u64)> = phases
            .iter()
            .filter_map(|p| match p {
                Phase::Downloading { received, total } => Some((*received, *total)),
                _ => None,
            })
            .collect();
        assert!(received.windows(2).all(|w| w[0].0 <= w[1].0), "{received:?}");
        assert_eq!(received.last().map(|(r, t)| r == t), Some(true));
        let status = b.status();
        let release = status.release.unwrap();
        assert_eq!((release.version.as_str(), release.notes.len()), ("0.2.5", 2));
        assert_eq!(status.latest.as_deref(), Some("0.2.5+bbbbbbb"));
        // Installée à côté : prise au prochain démarrage.
        assert_eq!(package::pending(&b.root, "0.2.4+aaaaaaa").as_deref(), Some("0.2.5+bbbbbbb"));
        // Relue, rien n'est retéléchargé : elle attend toujours.
        let asked = b.fake.asked().len();
        // Sans daemon qui tourne, rien n'attend de redémarrage : l'installée est la dernière.
        assert_eq!(b.state.prepare(true), Ok(None));
        assert_eq!(b.fake.asked().len(), asked + 1, "le catalogue seulement");
    }

    #[test]
    fn a_kernel_beside_an_older_manual_termorcharness_is_neither_prepared_nor_pending() {
        if local() {
            return;
        }
        let b = bench();
        // Le Kernel installé automatiquement, puis un paquet termorcharness tiers plus ancien.
        let name = "0.6.1_7ce6881";
        let manifest = orcharness_package(&b.root.join(name), "0.6.1+7ce6881", "kernel", None);
        std::fs::write(b.root.join("current.txt"), format!("{name}\n{manifest}\n")).unwrap();
        let manual = tempfile::tempdir().unwrap();
        package(manual.path(), "0.2.5+ccccccc", manual_program(2, "manuel"));
        let tiers = package::install_third_party(&b.root, manual.path()).unwrap();
        *lock(&b.state.package) = Some(tiers.clone());
        assert_eq!(pending_for(&b.root, &tiers), None);
        assert_eq!(b.state.prepare(true), Ok(None));
        assert_eq!(b.status().phase, Phase::Idle);
        // Rien n'est prêt : le redémarrage le dit au lieu d'attendre une phase `Ready`.
        assert!(b.state.apply().unwrap_err().contains("No harness update is ready"));
        assert!(b.fake.asked().is_empty());
    }

    /// Le changement d'épingle d'une nouvelle version d'inser (DEV-INS-15) : préparé à côté du
    /// Kernel qui tourne, ce n'est pas une première installation ; un candidat incomplet (sans
    /// Bash, sur Mac) est refusé et la paire saine reste désignée, sans rien de prêt.
    #[test]
    fn a_new_pin_is_prepared_beside_the_running_kernel_and_an_incomplete_one_is_refused() {
        if local() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let fake = Arc::new(Fake::default());
        let first = kernel_pin(&fake, "0.6.1+7ce6881", "kernel", Some("bash"));
        let running = package::ensure_with(&root, Channel::Stable, &pinned(&fake, &first, true), &mut |_| true).unwrap();
        package::remember_fallback(&root, &running);
        let watched = |pin: &package::Release| {
            let state = Arc::new(HarnessState::with_source(Some(root.clone()), pinned(&fake, pin, true)));
            let seen: Arc<Mutex<Vec<UpdateStatus>>> = Arc::default();
            let sink = Arc::clone(&seen);
            *lock(&state.watcher) = Some(Arc::new(move |status| lock(&sink).push(status)));
            *lock(&state.package) = Some(running.clone());
            (state, seen)
        };
        let incomplete = kernel_pin(&fake, "0.6.2+bbbbbbb", "kernel", None);
        let (state, seen) = watched(&incomplete);
        let refused = state.prepare(true).unwrap_err();
        assert!(refused.contains("does not include Bash") && refused.contains("stays in place"), "{refused}");
        let status = lock(&state.status).clone();
        assert!(matches!(status.phase, Phase::Failed { .. }) && !status.first_install, "{status:?}");
        assert_eq!(package::current_name(&root).as_deref(), Some("0.6.1_7ce6881"));
        assert_eq!(pending_for(&root, &running), None);
        assert!(lock(&seen).iter().all(|s| s.phase != Phase::Ready));
        state.shutdown();
        // La même version d'inser, avec l'archive complète : prête, prise au prochain démarrage.
        let complete = kernel_pin(&fake, "0.6.2+bbbbbbb", "kernel 0.6.2", Some("bash"));
        let (state, seen) = watched(&complete);
        assert_eq!(state.prepare(true), Ok(Some("0.6.2+bbbbbbb".into())));
        let mut phases: Vec<Phase> = lock(&seen).iter().map(|s| s.phase.clone()).collect();
        phases.dedup();
        assert_eq!(phases.first(), Some(&Phase::Checking));
        assert_eq!(&phases[phases.len() - 2..], [Phase::Verifying, Phase::Ready]);
        let status = lock(&state.status).clone();
        assert!(!status.first_install);
        assert_eq!(status.release.map(|r| r.build).as_deref(), Some("0.6.2+bbbbbbb"));
        assert_eq!(pending_for(&root, &running).as_deref(), Some("0.6.2+bbbbbbb"));
        // Seules les archives épinglées ont été demandées, jamais le catalogue historique.
        assert!(fake.asked().iter().all(|url| url.starts_with("https://github.com/makescape/orcharness/releases/download/")));
        state.shutdown();
    }

    #[test]
    fn a_running_kernel_keeps_its_series_when_the_package_disappears() {
        if local() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let fake = Arc::new(Fake::default());
        let reset = kernel_pin(&fake, "0.0.1+1234567", "kernel", None);
        let running = package::ensure_with(&root, Channel::Stable, &pinned(&fake, &reset, false), &mut |_| true).unwrap();
        let (source, previous) = kernel_fixture(&fake);
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), source));
        std::fs::remove_dir_all(&running.dir).unwrap();
        std::fs::remove_file(root.join("current.txt")).unwrap();
        *lock(&state.package) = Some(running);
        let reason = state.prepare(true).unwrap_err();
        assert!(reason.contains(&reset.build) && reason.contains(&previous.build), "{reason}");
        assert!(matches!(lock(&state.status).phase, Phase::Failed { .. }));
        assert_eq!(fake.asked(), [reset.url]);
        assert!(!root.join("current.txt").exists());
        state.shutdown();
    }

    #[test]
    fn a_running_termorcharness_keeps_its_family_when_its_pointer_and_folder_are_gone() {
        if local() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), source));
        let dir = install_current(&{ std::fs::create_dir_all(&root).unwrap(); root.clone() }, "0.2.4+aaaaaaa", "ancien");
        let running = package::probe(&root).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_file(root.join("current.txt")).unwrap();
        *lock(&state.package) = Some(running);
        // Le catalogue historique répond 404 : rien à préparer, et surtout pas le Kernel.
        assert_eq!(state.prepare(true), Ok(None));
        assert!(!fake.asked().contains(&pin.url), "{:?}", fake.asked());
        assert_eq!(fake.asked(), [Channel::Stable.catalog_url()]);
        assert!(!root.join("current.txt").exists());
        state.shutdown();
    }

    #[test]
    fn an_interrupted_download_or_a_wrong_archive_fails_and_leaves_nothing() {
        if local() {
            return;
        }
        let b = bench();
        install_current(&b.root, "0.2.4+aaaaaaa", "ancien");
        publish(&b.fake, Channel::Stable, &[("0.2.5+bbbbbbb", "nouveau", json(serde_json::json!({})))]);
        let url = b.fake.files.lock().unwrap().keys().find(|u| u.ends_with(".tar.gz")).cloned().unwrap();
        *b.fake.cut.lock().unwrap() = Some(url.clone());
        let error = b.state.prepare(true).unwrap_err();
        assert!(error.contains("interrompu"), "{error}");
        assert!(matches!(b.phases().last(), Some(Phase::Failed { reason }) if reason.contains("interrompu")));
        let left = || {
            let mut names: Vec<String> = std::fs::read_dir(&b.root)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != LOG)
                .collect();
            names.sort();
            names
        };
        assert_eq!(left(), ["0.2.4_aaaaaaa", "current.txt"]);
        // Une archive qui n'a pas le SHA-256 du catalogue : refusée après le téléchargement.
        *b.fake.cut.lock().unwrap() = None;
        let mut bytes = b.fake.files.lock().unwrap()[&url].clone();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        b.fake.serve(&url, bytes);
        let error = b.state.prepare(true).unwrap_err();
        assert!(error.contains("does not match the signed catalog"), "{error}");
        let phases = b.phases();
        assert_eq!(&phases[phases.len() - 2..], [Phase::Verifying, Phase::Failed { reason: error }]);
        assert_eq!(left(), ["0.2.4_aaaaaaa", "current.txt"]);
        assert_eq!(package::pending(&b.root, "0.2.4+aaaaaaa"), None);
        // Un catalogue injoignable : la préparation échoue avec sa raison.
        *lock(&b.fake.offline) = true;
        assert!(b.state.prepare(true).unwrap_err().contains("resolve host"));
        // Un canal sans catalogue publié (404) n'est pas une panne : rien de plus récent.
        *lock(&b.fake.offline) = false;
        b.fake.files.lock().unwrap().clear();
        assert_eq!(b.state.prepare(true), Ok(None));
        assert_eq!((b.status().phase, b.status().latest), (Phase::Idle, None));
    }

    #[tokio::test]
    async fn harness_origin_cache_cannot_confirm_up_to_date() {
        let b = bench();
        let loc = Channel::Stable.catalog_location();
        install_current(&b.root, "0.2.6+ccccccc", "stable");
        b.fake.fail(&loc.origin, "429");
        b.fake.serve(&loc.cache, signed(&catalog(Vec::new())));
        let checked = harness_package_update(&b.state).await.unwrap();
        assert_eq!(b.fake.asked(), [loc.origin.clone(), loc.cache.clone()]);
        let got = serde_json::to_value(&checked).unwrap();
        assert_eq!(got["state"], "unconfirmed");
        assert!(got["reason"].as_str().unwrap().contains("429"));
        assert_eq!(b.status().phase, Phase::Idle);
        b.fake.heal(&loc.origin);
        b.fake.serve(&loc.origin, signed(&catalog(Vec::new())));
        assert_eq!(harness_package_update(&b.state).await.unwrap(), UpdateView::UpToDate);
    }

    #[test]
    fn switching_channel_never_goes_back_to_an_older_version() {
        if local() {
            return;
        }
        let b = bench();
        // Dernière a installé 0.2.6 ; Stable n'a que 0.2.5.
        install_current(&b.root, "0.2.6+ccccccc", "dernière");
        publish(&b.fake, Channel::Stable, &[("0.2.5+bbbbbbb", "stable", json(serde_json::json!({})))]);
        b.state.set_channel(Channel::Stable);
        assert_eq!(b.state.prepare(true), Ok(None));
        let status = b.status();
        assert_eq!((status.phase, status.ahead), (Phase::Idle, true));
        assert_eq!(status.latest.as_deref(), Some("0.2.5+bbbbbbb"));
        assert_eq!(status.installed.as_deref(), Some("0.2.6+ccccccc"));
        assert!(b.fake.asked().iter().all(|u| !u.ends_with(".tar.gz")), "rien de téléchargé");
        assert_eq!(package::current_name(&b.root).as_deref(), Some("0.2.6_ccccccc"));
        // Stable passe devant : sa version est proposée.
        publish(&b.fake, Channel::Stable, &[("0.2.7+ddddddd", "stable", json(serde_json::json!({})))]);
        assert_eq!(b.state.prepare(true), Ok(Some("0.2.7+ddddddd".into())));
        assert!(!b.status().ahead);
    }

    #[test]
    fn the_first_launch_installs_from_the_catalog_or_says_why_it_cannot() {
        if local() {
            return;
        }
        let b = bench();
        // Catalogue injoignable (aucune réponse) : aucun paquet.
        *lock(&b.fake.offline) = true;
        assert_eq!(b.state.daemon().err().as_deref(), Some(NO_PACKAGE));
        assert!(!b.status().first_install);
        *lock(&b.fake.offline) = false;
        // Le canal n'a pas encore de catalogue (404) : aucune version, pas une panne.
        assert_eq!(b.state.daemon().err().as_deref(), Some(NO_RELEASE));
        assert!(!b.status().first_install);
        // Le canal n'a rien pour cette machine.
        b.fake.serve(&Channel::Stable.catalog_url(), signed(&catalog(Vec::new())));
        assert_eq!(b.state.daemon().err().as_deref(), Some(NO_RELEASE));
        #[cfg(unix)]
        {
            publish(&b.fake, Channel::Latest, &[("0.2.5+bbbbbbb", &answering("0.2.5+bbbbbbb"), json(serde_json::json!({})))]);
            b.state.set_channel(Channel::Latest);
            lock(&b.seen).clear();
            b.state.daemon().unwrap();
            assert_eq!(b.running().as_deref(), Some("0.2.5+bbbbbbb"));
            let phases = b.phases();
            assert_eq!(phases.first(), Some(&Phase::Checking));
            assert!(phases.contains(&Phase::Verifying));
            assert!(phases.windows(2).any(|w| w == [Phase::Installing, Phase::Idle]), "{phases:?}");
            assert!(lock(&b.seen).iter().any(|s| s.first_install && matches!(s.phase, Phase::Downloading { .. })));
            assert!(!b.status().first_install);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_new_version_that_does_not_start_gives_way_to_the_previous_one() {
        if local() {
            return;
        }
        let b = bench();
        install_current(&b.root, "0.2.4+aaaaaaa", &answering("0.2.4+aaaaaaa"));
        b.state.daemon().unwrap();
        assert_eq!(b.running().as_deref(), Some("0.2.4+aaaaaaa"));
        publish(&b.fake, Channel::Stable, &[("0.2.5+bbbbbbb", FAILING, json(serde_json::json!({})))]);
        assert_eq!(b.state.prepare(true), Ok(Some("0.2.5+bbbbbbb".into())));
        let Ok(Applied::RolledBack(rollback)) = b.state.apply() else { panic!("{:?}", b.status()) };
        assert_eq!((rollback.failed.as_str(), rollback.restored.as_str()), ("0.2.5+bbbbbbb", "0.2.4+aaaaaaa"));
        assert!(rollback.reason.contains("stopped during startup"), "{}", rollback.reason);
        assert!(rollback.tail.as_deref().is_some_and(|t| t.contains("panique")), "{:?}", rollback.tail);
        // Le précédent tourne, `current.txt` le désigne de nouveau.
        assert_eq!(b.running().as_deref(), Some("0.2.4+aaaaaaa"));
        assert_eq!(package::current_name(&b.root).as_deref(), Some("0.2.4_aaaaaaa"));
        // (La préparation de fond qui suit le démarrage peut avoir redit l'échec, autrement.)
        assert!(matches!(b.status().phase, Phase::Failed { ref reason } if reason.contains("0.2.5+bbbbbbb could not start")));
        assert_eq!(b.status().rollback, Some(rollback));
        // La préparation de fond ne repropose pas la version qui n'a pas démarré.
        assert!(b.state.update.run(|| b.state.prepare_once(&b.root)).unwrap_err().contains("could not start"));
        // Rien n'est prêt : redémarrer pour mettre à jour est refusé.
        assert!(b.state.apply().unwrap_err().contains("No harness update"));
    }

    #[cfg(unix)]
    #[test]
    fn a_ready_version_replaces_an_older_third_party_termorcharness() {
        if local() {
            return;
        }
        let b = bench();
        let source = b.root.parent().unwrap().join("source");
        package(&source, "0.2.4+f4c280f", manual_program(2, &answering("0.2.4+f4c280f")));
        package::install_third_party(&b.root, &source).unwrap();
        b.state.daemon().unwrap();
        assert_eq!(b.running().as_deref(), Some("0.2.4+f4c280f"));
        assert!(!b.status().out_of_catalog);
        publish(&b.fake, Channel::Stable, &[("0.2.5+bbbbbbb", &answering("0.2.5+bbbbbbb"), json(serde_json::json!({})))]);
        assert_eq!(b.state.prepare(true), Ok(Some("0.2.5+bbbbbbb".into())));
        assert_eq!(b.state.apply(), Ok(Applied::Updated { build: "0.2.5+bbbbbbb".into() }));
        assert_eq!(b.running().as_deref(), Some("0.2.5+bbbbbbb"));
        // Le pointeur du paquet tiers est parti ; son dossier part au ménage qui suit.
        assert!(!package::third_party_active(&b.root));
        package::prune(&b.root, None);
        assert!(!b.root.join("tiers-termorcharness-0.2.4_f4c280f").exists());
        // À jour : rien de plus à préparer.
        assert_eq!(b.state.prepare(true), Ok(None));
        assert_eq!(b.status().phase, Phase::Idle);
    }
}


/// Le choix du harness : Bash lancé depuis le paquet sur son propre profil, ou le Kernel à sa
/// place quand Bash ne peut pas servir, la raison dite. Les daemons sont des scripts `sh`
/// qui parlent RPC 4 sur leurs flux standard : Unix seulement.
#[cfg(all(test, unix))]
mod kind_tests {
    use super::package::testing::*;
    use super::*;

    /// Un daemon de test : `who` (son nom) écrit dans son profil, puis `harness_status`,
    /// `subscribe` et `server_version` répondus ; `status` : le corps de `harness_status`.
    fn stub(who: &str, status: &str) -> String {
        let profile = if who == "bash" {
            // Bash reçoit son profil en argument, et rien du Kernel dans son environnement.
            r#"[ "$1" = "--data" ] && [ "$3" = "--stdio" ] && [ "$#" = 3 ] || { echo "argv inattendu : $*" >&2; exit 2; }
data="$2"
mkdir -p "$data" && printf '%s\n' "$@" > "$data/argv" && printf '%s\n' "${ORCHARNESS_KERNEL_DATA:-absent}" > "$data/kernel-env""#
        } else {
            r#"data="$ORCHARNESS_KERNEL_DATA"
mkdir -p "$data""#
        };
        format!(
            r#"#!/bin/sh
{profile}
printf '%s\n' "{who}" > "$data/who"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"harness_status"'*) printf '{{"id":%s,"result":%s}}\n' "$id" '{status}' ;;
    *'"subscribe"'*) printf '{{"id":%s,"result":{{"tasks":[],"cards":[],"questions":[]}}}}\n' "$id" ;;
    *'"server_version"'*) printf '{{"id":%s,"result":"%s"}}\n' "$id" "{who}" ;;
    *'"harness_mcp_gateway"'*) printf '%s\n' "$line" > "$data/asked"; printf '{{"id":%s,"result":{{"servers":[{{"name":"notion"}}]}}}}\n' "$id" ;;
    *'"harness_mcp_serve"'*) printf 'oui' > "$data/serves"; printf '%s\n' "$line" >> "$data/offers"; printf '{{"id":%s,"result":{{"protocol":1}}}}\n' "$id" ;;
    *'"harness_mcp_reply"'*) printf '%s\n' "$line" > "$data/replied"; printf '{{"id":%s,"result":null}}\n' "$id" ;;
    *'"harness_account"'*)
      case "$line" in
        *work*) account=work ;;
        *offline*) account=offline ;;
        *changed*) account=cli ;;
        *) account=default ;;
      esac
      connected=true
      [ "$account" = offline ] && connected=false
      printf '{{"id":%s,"result":{{"account":"%s","provider":"claude","connected":%s}}}}\n' "$id" "$account" "$connected" ;;
    *'"harness_engine_account_home"'*)
      printf '%s\n' "$line" >> "$data/homes"
      case "$line" in
        *timeout*) printf '{{"id":%s,"error":"harness did not respond to harness_engine_account_home"}}\n' "$id"; continue ;;
        *work*) home='"/comptes/work"' ;;
        *) home=null ;;
      esac
      printf '{{"id":%s,"result":{{"home":%s}}}}\n' "$id" "$home" ;;
    *'"harness_send"'*|*'"harness_resume"'*|*'"harness_start"'*) printf '%s\n' "$line" > "$data/sent"; printf '{{"id":%s,"result":null}}\n' "$id" ;;
    *'"harness_catalog"'*) printf '{{"id":%s,"result":null}}\n{{"event":{{"type":"mcpRequest","id":7,"request":{{"op":"servers","session":"s"}}}}}}\n' "$id" ;;
    *) printf '{{"id":%s,"error":"unknown method"}}\n' "$id" ;;
  esac
done
"#
        )
    }

    const KERNEL_STATUS: &str = r#"{"rpcProtocol":4,"version":"orcharness-kernel 0.5.5","available":true}"#;
    const BASH_STATUS: &str = r#"{"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"sandbox":"seatbelt"}"#;

    struct Bench {
        work: tempfile::TempDir,
        root: PathBuf,
        state: Arc<HarnessState>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.state.shutdown();
        }
    }

    impl Bench {
        /// Un profil de données sous `local/` (comme `INSER_DATA_DIR/local`).
        fn profile(&self, name: &str) -> PathBuf {
            self.work.path().join("local").join(name)
        }

        fn read(&self, profile: &str, file: &str) -> Option<String> {
            std::fs::read_to_string(self.profile(profile).join(file)).ok().map(|s| s.trim().to_owned())
        }

        fn launched(&self) -> Launched {
            self.state.launched().expect("un harness lancé")
        }
    }

    /// DEV-INS-307 : un outil prêté, qui retient ce qu'on lui demande.
    struct Lent(AtomicBool, Mutex<Vec<Value>>);
    impl client_tools::ClientTools for Lent {
        fn servers(&self) -> Vec<String> {
            if self.0.load(Ordering::SeqCst) { vec!["inser_browser".into()] } else { vec![] }
        }
        fn handle(&self, request: Value, _cancelled: Arc<AtomicBool>) -> Result<Value, String> {
            lock(&self.1).push(request);
            Err("page fermée".into())
        }
    }

    /// Le Kernel, seul ou à côté de Bash, apprend ce qu'inser prête, le demande et reçoit une
    /// réponse. Un Kernel qui n'annonce rien ne reçoit rien.
    #[test]
    fn dev_ins_307_un_outil_prete_est_offert_au_kernel_et_repond_une_fois() {
        if skipped() {
            return;
        }
        const NEW: &str = r#"{"rpcProtocol":4,"version":"orcharness-kernel 0.5.5","available":true,"clientServersProtocol":1}"#;
        let core = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (kind, status, speaks) in [(HarnessKind::Kernel, NEW, true), (HarnessKind::Bash, NEW, true), (HarnessKind::Kernel, KERNEL_STATUS, false)] {
            let b = bench(&stub("kernel", status), Some(&stub("bash", BASH_STATUS)), kind);
            let lent = Arc::new(Lent(AtomicBool::new(true), Mutex::default()));
            b.state.lend_tools(lent.clone());
            b.state.daemon().unwrap();
            assert_eq!(b.state.takes_tools(), speaks, "{kind:?}");
            let offers = || b.read(KERNEL_PROFILE, "offers").unwrap_or_default();
            if !speaks {
                assert_eq!(offers(), "");
                continue;
            }
            assert!(offers().ends_with(r#""params":{"servers":["inser_browser"]}}"#), "{}", offers());
            // La demande arrive par l'abonnement de la fenêtre (Kernel) ou par le Kernel d'à côté.
            core.block_on(harness_subscribe(&b.state, Arc::new(|_| {}))).unwrap();
            let kernel = b.state.machine().unwrap_or_else(|| b.state.running().unwrap());
            kernel.call("harness_catalog", Value::Null).unwrap();
            // Le fichier existe avant d'être écrit.
            let says = |what: &str| b.read(KERNEL_PROFILE, "replied").is_some_and(|said| said.contains(r#""id":7"#) && said.contains(what));
            assert!(crate::test_wait::until(Duration::from_millis(10), || says("page fermée")), "{kind:?}");
            let replied = b.read(KERNEL_PROFILE, "replied").unwrap();
            assert!(replied.contains(r#""id":7"#) && replied.contains("page fermée") && !replied.contains(r#""result""#), "{replied}");
            assert_eq!(lock(&lent.1).len(), 1);
            // Éteint : le Kernel l'apprend, et une demande déjà partie n'est plus servie.
            lent.0.store(false, Ordering::SeqCst);
            b.state.tools_changed();
            assert!(offers().ends_with(r#""params":{"servers":[]}}"#), "{}", offers());
            kernel.call("harness_catalog", Value::Null).unwrap();
            assert!(crate::test_wait::until(Duration::from_millis(10), || says("") && !says("page fermée")));
            assert_eq!(lock(&lent.1).len(), 1, "rien n'est demandé à un outil éteint");
        }
    }

    /// Les variables du développeur décideraient à la place du test.
    fn skipped() -> bool {
        package::local() || [KERNEL_DATA, BASH_DATA].iter().any(|v| std::env::var_os(v).is_some())
    }

    /// Un paquet Orcharness tiers installé, Bash épinglé ou non, et un harness qui le lance.
    fn bench(kernel: &str, bash: Option<&str>, kind: HarnessKind) -> Bench {
        bench_within(Duration::from_secs(20), kernel, bash, kind)
    }

    /// Seul le cas où Bash ne répond jamais a besoin d'un délai court.
    fn bench_within(limit: Duration, kernel: &str, bash: Option<&str>, kind: HarnessKind) -> Bench {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("local").join("codeharness");
        let source = work.path().join("source");
        orcharness_package(&source, "0.5.5+abcdef0", kernel, bash);
        package::install_third_party(&root, &source).unwrap();
        let fake = Arc::new(Fake::default());
        let mut state = HarnessState::with_source(Some(root.clone()), source_of(&fake));
        state.bash_probe_limit = limit;
        let state = Arc::new(state);
        state.set_kind(kind);
        Bench { work, root, state }
    }

    fn source_of(fake: &Arc<Fake>) -> package::Source {
        source(fake)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bash_path_preserves_absolute_overrides_and_discards_relative_directories() {
        let home = Path::new("/Users/test");
        let path = bash_path(Some(OsStr::new(":/custom/bin:.:bin:/usr/bin:/custom/bin:/Users/test/.local/bin:")), Some(home)).unwrap();
        let dirs: Vec<_> = std::env::split_paths(&path).collect();
        assert_eq!(dirs[..3], ["/custom/bin", "/usr/bin", "/Users/test/.local/bin"].map(PathBuf::from));
        assert_eq!(dirs.iter().filter(|p| p.ends_with(".local/bin")).count(), 1);
        assert!(dirs.iter().all(|p| p.is_absolute()));
        for dir in ["/Users/test/.opencode/bin", "/opt/homebrew/bin", "/usr/local/bin"] {
            assert!(dirs.contains(&PathBuf::from(dir)), "{dir}");
        }
        let fallback = bash_path(None, None).unwrap();
        assert_eq!(bash_path(Some(OsStr::new(":.")), Some(Path::new("relative"))).unwrap(), fallback);
        assert!(std::env::split_paths(&fallback).any(|p| p == Path::new("/usr/bin")));
        assert!(bash_path(None, Some(Path::new("/Users/a:/tmp"))).is_err());
    }

    /// Le Finder donne à Inser un PATH système. Rejouer ce démarrage dans un enfant
    /// pour ne pas modifier l'environnement des autres tests.
    #[cfg(target_os = "macos")]
    #[test]
    fn bash_finds_user_engines_when_launched_from_finder() {
        const CHILD: &str = "INSER_TEST_BASH_FINDER";
        if std::env::var_os(CHILD).is_none() {
            let work = tempfile::tempdir().unwrap();
            let home = work.path().join("Home with spaces");
            let bin = home.join(".local/bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink("/usr/bin/true", bin.join("claude")).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["harness::kind_tests::bash_finds_user_engines_when_launched_from_finder", "--exact"])
                .env_clear()
                .env(CHILD, "1")
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && text.contains("1 passed"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
            return;
        }

        let bash = format!("#!/bin/sh\n[ \"$(command -v claude)\" = \"$HOME/.local/bin/claude\" ] || exit 3\n{}", stub("bash", BASH_STATUS));
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&bash), HarnessKind::Bash);
        b.state.daemon().unwrap();
        assert_eq!(b.launched().kind, HarnessKind::Bash, "{:?}", b.launched().notice);
        assert_eq!(std::env::var("PATH").unwrap(), "/usr/bin:/bin:/usr/sbin:/sbin");
    }

    #[test]
    fn bash_starts_from_the_package_over_stdio_on_its_own_profile() {
        if skipped() {
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), HarnessKind::Bash);
        let daemon = b.state.daemon().unwrap();
        let launched = b.launched();
        assert_eq!(launched, Launched { kind: HarnessKind::Bash, version: Some("orcharness-bash 0.2.0".into()), bash: true, notice: None });
        let profile = std::path::absolute(b.profile("orcharness-bash")).unwrap();
        let argv = b.read("orcharness-bash", "argv").unwrap();
        assert_eq!(argv.lines().collect::<Vec<_>>(), ["--data", profile.to_str().unwrap(), "--stdio"]);
        assert_eq!(b.read("orcharness-bash", "kernel-env").as_deref(), Some("absent"));
        // À côté, le Kernel du paquet sert les réglages, sur son propre profil.
        assert_eq!(b.read("orcharness", "who").as_deref(), Some("kernel"));
        let who = |method: &str| b.state.route().unwrap().serving(method).0.call("server_version", Value::Null).unwrap();
        for settings in ["harness_account", "harness_mcp_servers", MACHINE_ENGINES, MACHINE_MODELS] {
            assert_eq!(who(settings), "kernel", "{settings}");
        }
        for session in ["harness_start", "harness_models", "harness_engines", "harness_delete", "harness_status"] {
            assert_eq!(who(session), "bash", "{session}");
        }
        assert_eq!(b.state.route().unwrap().serving(MACHINE_ENGINES).1, "harness_engines");
        let snapshot = daemon.call("subscribe", Value::Null).unwrap();
        assert_eq!(snapshot["tasks"], serde_json::json!([]));
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert_eq!(runtime.block_on(trust_status(&b.state)).unwrap()["version"], "orcharness-kernel 0.5.5");
        let view = runtime.block_on(harness_package(&b.state)).unwrap();
        assert_eq!((view.kind, view.bash, view.daemon.as_deref(), view.notice), (HarnessKind::Bash, true, Some("orcharness-bash 0.2.0"), None));

        // Revenir au Kernel : il démarre sur son profil, celui de Bash reste à Bash.
        b.state.set_kind(HarnessKind::Kernel);
        b.state.stop().unwrap();
        b.state.daemon().unwrap();
        assert_eq!(b.launched().kind, HarnessKind::Kernel);
        assert_eq!(b.launched().version.as_deref(), Some("orcharness-kernel 0.5.5"));
        assert!(b.state.machine().is_none(), "un seul harness");
        assert_eq!(b.read("orcharness", "who").as_deref(), Some("kernel"));
        assert_eq!(b.read("orcharness-bash", "who").as_deref(), Some("bash"));
        // Puis Bash de nouveau : le même profil, toujours le sien.
        b.state.set_kind(HarnessKind::Bash);
        b.state.stop().unwrap();
        b.state.daemon().unwrap();
        assert_eq!(b.launched().kind, HarnessKind::Bash);
        assert_eq!(b.read("orcharness", "who").as_deref(), Some("kernel"));
        assert_eq!(b.read("orcharness-bash", "who").as_deref(), Some("bash"));
    }

    /// Les serveurs MCP d'une session Bash : sa demande va au Kernel, la réponse lui revient, et la
    /// fenêtre n'en voit rien. Un Bash qui ne l'annonce pas n'est pas sollicité.
    #[test]
    fn a_bash_session_reaches_the_mcp_servers_of_the_kernel_beside_it() {
        if skipped() {
            return;
        }
        let with_mcp = BASH_STATUS.replace(r#""available":true"#, r#""available":true,"mcpProtocol":1"#);
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", &with_mcp)), HarnessKind::Bash);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(harness_subscribe(&b.state, Arc::new(move |event: Value| lock(&sink).push(event)))).unwrap();
        assert_eq!(b.read("orcharness-bash", "serves").as_deref(), Some("oui"));
        b.state.running().unwrap().call("harness_catalog", Value::Null).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while b.read("orcharness-bash", "replied").is_none_or(|line| line.is_empty()) {
            assert!(std::time::Instant::now() < deadline, "aucune réponse à Bash");
            std::thread::sleep(Duration::from_millis(20));
        }
        let line = |profile: &str, file: &str| serde_json::from_str::<Value>(&b.read(profile, file).unwrap()).unwrap()["params"].clone();
        assert_eq!(line("orcharness", "asked"), serde_json::json!({ "op": "servers", "session": "s" }));
        assert_eq!(line("orcharness-bash", "replied"), serde_json::json!({ "id": 7, "result": { "servers": [{ "name": "notion" }] } }));
        assert!(lock(&seen).is_empty(), "la fenêtre ne reçoit pas la demande");

        let old = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), HarnessKind::Bash);
        old.state.daemon().unwrap();
        assert_eq!(old.read("orcharness-bash", "serves"), None);
    }

    #[test]
    fn gtr_deferred_call_and_relay_cannot_follow_a_restart() {
        if skipped() { return }
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
            let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), kind);
            b.state.daemon().unwrap();
            let params = serde_json::json!({"taskId":"s","engine":"claude","account":"work"});
            let to = RelayAccount { kind, provider: "claude".into(), engine: "claude".into(), account: Some("work".into()) };
            let call = harness_call(&b.state, "harness_start".into(), params.clone());
            let relay = harness_relay(&b.state, "harness_send".into(), params, to);
            b.state.stop().unwrap();
            b.state.daemon().unwrap();
            let results = (runtime.block_on(call), runtime.block_on(relay));
            assert!(results.0.is_err() && results.1.is_err(), "{kind:?} {results:?}");
            for profile in ["orcharness", "orcharness-bash"] {
                assert!(b.read(profile, "sent").is_none());
            }
        }
    }

    /// DEV-INS-325 : sous Bash, chaque moteur à comptes reçoit le dossier du sien, que le Kernel donne ;
    /// jamais celui d'un autre moteur, ni un dossier pour un moteur sans comptes.
    #[test]
    fn dev_ins_325_bash_demande_le_dossier_du_compte_du_bon_moteur() {
        if skipped() {
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), HarnessKind::Bash);
        b.state.daemon().unwrap();
        for (engine, asked) in [(None, Some("claude")), (Some("claude-bash"), Some("claude")), (Some("codex"), Some("codex")), (Some("grok"), Some("grok")), (Some("opencode"), None)] {
            let mut params = serde_json::json!({ "taskId": "s", "account": "work", "consigne": "essai" });
            if let Some(engine) = engine {
                params["engine"] = engine.into();
            }
            runtime.block_on(harness_call(&b.state, "harness_send".into(), params)).unwrap();
            let sent = serde_json::from_str::<Value>(&b.read("orcharness-bash", "sent").unwrap()).unwrap()["params"].clone();
            assert_eq!(sent["accountHome"].as_str(), asked.map(|_| "/comptes/work"), "{engine:?}");
            if let Some(asked) = asked {
                let homes = b.read("orcharness", "homes").unwrap();
                let last: Value = serde_json::from_str(homes.lines().last().unwrap()).unwrap();
                assert_eq!(last["params"]["engine"], asked, "{engine:?}");
            }
        }
        b.state.stop().unwrap();
    }

    /// La vérification tardive porte sur le compte, son dossier Bash et les paramètres réellement envoyés.
    #[test]
    fn a_confirmed_relay_never_changes_accounts_even_when_bash_loses_the_folder() {
        if skipped() {
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        for kind in [HarnessKind::Bash, HarnessKind::Kernel] {
            let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), kind);
            b.state.daemon().unwrap();
            let profile = if kind == HarnessKind::Bash { "orcharness-bash" } else { "orcharness" };
            let send = |method: &str, account: &str, body: &str| {
                let to = RelayAccount { kind, provider: "claude".into(), engine: "claude".into(), account: Some(account.into()) };
                let params = serde_json::json!({ "taskId":"s", "engine":"claude", "account":body, "consigne":"essai" });
                runtime.block_on(harness_relay(&b.state, method.into(), params, to))
            };
            for method in ["harness_resume", "harness_send"] {
                for (id, body) in [("offline", "offline"), ("changed", "changed"), ("work", "cli")] {
                    assert!(is_account_refusal(&send(method, id, body).unwrap_err()));
                }
                if kind == HarnessKind::Bash {
                    // L'état du compte est encore « connecté », son dossier a déjà disparu.
                    assert!(is_account_refusal(&send(method, "default", "default").unwrap_err()));
                    let params = serde_json::json!({ "taskId": "s", "account": "timeout" });
                    let e = runtime.block_on(harness_call(&b.state, "harness_start".into(), params)).unwrap_err();
                    assert!(is_account_refusal(&e));
                    assert!(!e.contains("did not respond"));
                }
                assert!(b.read(profile, "sent").is_none());
            }
            send("harness_send", "work", "work").unwrap();
            let sent = serde_json::from_str::<Value>(&b.read(profile, "sent").unwrap()).unwrap()["params"].clone();
            assert_eq!(sent["account"], "work");
            assert_eq!(sent["accountHome"].as_str(), (kind == HarnessKind::Bash).then_some("/comptes/work"));
        }
    }

    /// Sans relais, le compte principal sans connexion à lui peut employer le CLI.
    #[test]
    fn a_bash_message_on_a_claude_account_carries_its_folder() {
        if skipped() {
            return;
        }
        let sent = |kind: HarnessKind, profile: &str, params: Value| {
            let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), kind);
            b.state.daemon().unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            runtime.block_on(harness_call(&b.state, "harness_send".into(), params)).unwrap();
            serde_json::from_str::<Value>(&b.read(profile, "sent").unwrap()).unwrap()["params"].clone()
        };
        let on = |account: &str| serde_json::json!({ "taskId": "s", "account": account });
        let bash = |params: Value| sent(HarnessKind::Bash, "orcharness-bash", params);
        assert_eq!(bash(on("work")), serde_json::json!({ "taskId": "s", "account": "work", "accountHome": "/comptes/work" }));
        assert_eq!(bash(on("default")), on("cli"));
        assert_eq!(bash(on("cli")), on("cli"));
        assert_eq!(sent(HarnessKind::Kernel, "orcharness", on("work")), on("work"));
    }

    #[test]
    fn bash_chosen_but_absent_from_the_package_runs_the_kernel_and_says_why() {
        if skipped() {
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), None, HarnessKind::Bash);
        b.state.daemon().unwrap();
        let launched = b.launched();
        assert_eq!((launched.kind, launched.bash), (HarnessKind::Kernel, false));
        let notice = launched.notice.unwrap();
        assert!(notice.starts_with("Bash did not start, so the Kernel is running instead."), "{notice}");
        assert!(notice.contains("does not include Bash") && notice.contains(package::BASH_PROGRAM), "{notice}");
        assert!(!b.profile("orcharness-bash").exists());
        let log = std::fs::read_to_string(b.root.join(LOG)).unwrap();
        assert!(log.contains("[inser] Bash did not start"), "{log}");
    }

    /// Un Kernel qui répond en RPC 4 mais se dit indisponible n'a pas fait ses preuves : il ne
    /// devient pas le repli, et le paquet qui l'était reste sur le disque après le ménage. Le
    /// chemin d'un changement d'épingle : la nouvelle version, préparée à côté, prise ensuite.
    #[test]
    fn an_unavailable_kernel_never_replaces_the_fallback() {
        if skipped() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("local").join("codeharness");
        let fake = Arc::new(Fake::default());
        let first = kernel_pin(&fake, "0.6.1+aaaaaaa", &stub("kernel", KERNEL_STATUS), None);
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), pinned(&fake, &first, false)));
        state.daemon().unwrap();
        state.shutdown();
        let proven = std::fs::read_to_string(root.join("fallback.txt")).unwrap();
        assert_eq!(proven.lines().take(2).collect::<Vec<_>>(), ["catalogue", "0.6.1_aaaaaaa"]);
        // La version suivante d'inser épingle un Kernel qui répond sans être disponible.
        let unavailable = KERNEL_STATUS.replace(r#""available":true"#, r#""available":false,"reason":"sandbox unavailable""#);
        let next = kernel_pin(&fake, "0.6.2+bbbbbbb", &stub("kernel", &unavailable), None);
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), pinned(&fake, &next, false)));
        *lock(&state.package) = Some(package::probe(&root).unwrap());
        assert_eq!(state.prepare(true), Ok(Some("0.6.2+bbbbbbb".into())));
        state.daemon().unwrap();
        let running = lock(&state.package).clone().unwrap();
        assert_eq!(running.build, "0.6.2+bbbbbbb", "le paquet indisponible tourne");
        assert_eq!(std::fs::read_to_string(root.join("fallback.txt")).unwrap(), proven, "le repli éprouvé reste désigné");
        package::prune(&root, Some(&running.dir));
        assert!(root.join("0.6.1_aaaaaaa").is_dir(), "le repli éprouvé reste sur le disque");
        assert!(std::fs::read_to_string(root.join(LOG)).unwrap().contains("0.6.2+bbbbbbb se dit indisponible"));
        state.shutdown();
    }

    #[test]
    fn bash_without_its_sandbox_gives_way_to_the_kernel_with_the_reason() {
        if skipped() {
            return;
        }
        let unavailable = r#"{"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":false,"sandboxReason":"Bubblewrap or user namespaces unavailable"}"#;
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", unavailable)), HarnessKind::Bash);
        b.state.daemon().unwrap();
        let launched = b.launched();
        assert_eq!((launched.kind, launched.bash), (HarnessKind::Kernel, true));
        let notice = launched.notice.unwrap();
        assert!(notice.contains("The Bash sandbox is unavailable: Bubblewrap or user namespaces unavailable"), "{notice}");
        // Bash a bien démarré sur son profil avant de laisser la place.
        assert_eq!(b.read("orcharness-bash", "who").as_deref(), Some("bash"));
        assert_eq!(b.read("orcharness", "who").as_deref(), Some("kernel"));
    }

    #[test]
    fn a_bash_daemon_that_does_not_answer_or_is_not_bash_gives_way_to_the_kernel() {
        if skipped() {
            return;
        }
        let check = |b: Bench, expected: &str| {
            b.state.daemon().unwrap();
            let launched = b.launched();
            assert_eq!(launched.kind, HarnessKind::Kernel);
            let notice = launched.notice.unwrap_or_default();
            assert!(notice.contains(expected), "{expected} : {notice}");
            assert!(b.state.running().is_ok());
        };
        let kernel = stub("kernel", KERNEL_STATUS);
        let silent = "#!/bin/sh\nwhile IFS= read -r line; do :; done\n";
        let b = bench_within(Duration::from_secs(2), &kernel, Some(silent), HarnessKind::Bash);
        check(b, "orcharness-bash did not respond within 2 s");
        for (bash, expected) in [
            // Il s'arrête au démarrage.
            ("#!/bin/sh\necho 'panique : profil verrouillé' >&2\nexit 3\n".to_owned(), "orcharness-bash stopped during startup"),
            // Un autre programme à sa place.
            (stub("bash", KERNEL_STATUS), "answered as \"orcharness-kernel 0.5.5\", not orcharness-bash"),
            // Un autre protocole.
            (stub("bash", r#"{"rpcProtocol":3,"version":"orcharness-bash 0.2.0","available":true}"#), "Daemon RPC 3 is incompatible"),
        ] {
            check(bench(&kernel, Some(&bash), HarnessKind::Bash), expected);
        }
    }

    #[test]
    fn when_the_kernel_fails_too_both_reasons_are_said() {
        if skipped() {
            return;
        }
        let b = bench(FAILING, None, HarnessKind::Bash);
        let error = b.state.daemon().err().unwrap();
        assert!(error.contains("does not include Bash") && error.contains("stopped during startup"), "{error}");
        assert!(b.state.launched().is_none());
    }

    /// DEV-INS-12 : un paquet dont le programme répond un autre protocole que son manifeste est
    /// refusé à l'installation ; le daemon qui tourne et le paquet désigné ne bougent pas.
    #[test]
    fn a_refused_package_leaves_the_running_daemon_and_the_active_package_alone() {
        if skipped() {
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), None, HarnessKind::Kernel);
        let daemon = b.state.daemon().unwrap();
        let pointer = std::fs::read(b.root.join("tiers.txt")).unwrap();
        let candidate = b.work.path().join("candidat");
        orcharness_package(&candidate, "0.6.2+bbbbbbb", &protocol_answer("2"), None);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let error = runtime.block_on(harness_package_install(&b.state, candidate)).unwrap_err();
        assert!(error.contains("answers RPC protocol 2") && error.contains("announces 4"), "{error}");
        assert!(daemon.is_alive());
        assert!(Arc::ptr_eq(&daemon, &b.state.running().unwrap()));
        assert_eq!(std::fs::read(b.root.join("tiers.txt")).unwrap(), pointer);
        // Le démarrage suivant reprend le même paquet.
        b.state.stop().unwrap();
        b.state.daemon().unwrap();
        assert_eq!(lock(&b.state.package).as_ref().map(|p| p.build.clone()).as_deref(), Some("0.5.5+abcdef0"));
        assert_eq!(b.launched().version.as_deref(), Some("orcharness-kernel 0.5.5"));
    }

    #[test]
    fn a_reserved_profile_blocks_bash_before_saving_even_with_the_service_stopped() {
        if skipped() {
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), HarnessKind::Kernel);
        let (dir, profile) = b.state.service_paths().unwrap();
        b.state.check_kind_change(HarnessKind::Bash).unwrap();
        service::write_mode(&dir, &profile, service::Mode::Persistent).unwrap();
        b.state.check_kind_change(HarnessKind::Kernel).unwrap();
        assert_eq!(b.state.check_kind_change(HarnessKind::Bash).unwrap_err(), persistent_kernel_reason());
        assert_eq!(*lock(&b.state.kind), HarnessKind::Kernel);
    }

    #[test]
    fn the_kernel_is_the_default_and_bash_is_never_launched_unasked() {
        if skipped() {
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), Some(&stub("bash", BASH_STATUS)), HarnessKind::Kernel);
        b.state.set_kind(HarnessKind::default());
        b.state.daemon().unwrap();
        assert_eq!(b.launched(), Launched { kind: HarnessKind::Kernel, version: Some("orcharness-kernel 0.5.5".into()), bash: true, notice: None });
        assert!(!b.profile("orcharness-bash").exists());
    }

    #[test]
    fn the_bash_profile_sits_beside_the_kernel_s_and_never_on_it() {
        let local = std::env::temp_dir().join("inser-profils").join("local");
        let packages = local.join("codeharness");
        assert_eq!(bash_profile(Some(&packages), None, None).unwrap(), local.join("orcharness-bash"));
        // Une variable vide ne compte pas ; une valeur explicite l'emporte.
        assert_eq!(bash_profile(Some(&packages), Some(OsStr::new(" ")), None).unwrap(), local.join("orcharness-bash"));
        let chosen = std::env::temp_dir().join("Bash choisi");
        assert_eq!(bash_profile(Some(&packages), Some(chosen.as_os_str()), None).unwrap(), chosen);
        // Jamais le profil du Kernel, qu'il soit celui par défaut ou un dossier explicite.
        let kernel = local.join("orcharness");
        assert!(bash_profile(Some(&packages), Some(kernel.as_os_str()), None).unwrap_err().contains("ORCHARNESS_BASH_DATA"));
        assert!(bash_profile(Some(&packages), Some(chosen.as_os_str()), Some(chosen.as_os_str())).is_err());
        assert!(bash_profile(Some(&packages), None, Some(local.join("orcharness-bash").as_os_str())).is_err());
        // Sans dossier local, pas de repli sur un profil partagé.
        assert!(bash_profile(None, None, None).is_err());
    }

    #[test]
    fn a_bash_status_must_name_bash_and_its_sandbox() {
        assert!(bash_ready(&serde_json::json!({"version": "orcharness-bash 0.2.0", "available": true})).is_ok());
        let missing = bash_ready(&serde_json::json!({"version": "orcharness-bash 0.2.0"})).unwrap_err();
        assert!(missing.ends_with("no reason given"), "{missing}");
        let blank = bash_ready(&serde_json::json!({"version": "orcharness-bash 0.2.0", "available": false, "sandboxReason": " "})).unwrap_err();
        assert!(blank.ends_with("no reason given"), "{blank}");
        assert!(bash_ready(&serde_json::json!({"available": true})).unwrap_err().contains("not orcharness-bash"));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert!(bash_notice("x").starts_with("Bash n'a pas démarré : le Kernel tourne à sa place."));
        });
    }

    /// US39 · AC-39.2 et SC-039 : le profil ordinaire démarre et s'arrête comme avant, sans
    /// dossier de service. Choisi persistant, il n'a plus de copie liée, sans repli ni build
    /// écartée ; revenu au mode lié, il redémarre.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_persistent_kernel_profile_never_gets_a_second_bound_copy() {
        if skipped() || std::env::var_os("TERMORCHARNESS_DATA").is_some() {
            // Les variables du poste décideraient à la place du test : il se rejoue sans elles,
            // dans un processus à lui, et doit y passer.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["harness::kind_tests::a_persistent_kernel_profile_never_gets_a_second_bound_copy", "--exact", "--test-threads=1"])
                .env_remove(package::PACKAGE_ENV)
                .env_remove(KERNEL_DATA)
                .env_remove(BASH_DATA)
                .env_remove("TERMORCHARNESS_DATA")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && text.contains("1 passed"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        let b = bench(&stub("kernel", KERNEL_STATUS), None, HarnessKind::Kernel);
        b.state.daemon().unwrap();
        let (dir, profile) = b.state.service_paths().unwrap();
        assert_eq!(profile, std::path::absolute(b.profile("orcharness")).unwrap());
        assert!(!dir.exists(), "un profil ordinaire n'a aucun dossier de service");
        // Le mode persistant n'est pas offert sans la commande dédiée de l'application.
        assert!(b.state.set_service_mode(service::Mode::Persistent).unwrap_err().contains("cannot keep the harness running"));
        assert!(!dir.exists());
        b.state.declare_service_entry(service::Entry { program: b.work.path().join("absent"), args: Vec::new() });
        // Choisi pendant que le harness lié tourne : différé, rien n'est transféré.
        assert_eq!(b.state.set_service_mode(service::Mode::Persistent), Ok(ModeChange::Deferred));
        assert!(b.state.start_service().unwrap_err().contains("Stop it first"));
        b.state.stop().unwrap();
        let summary = b.state.service_summary().unwrap();
        assert_eq!((summary.view.mode.clone(), summary.view.owner.clone(), summary.available), (Ok(service::Mode::Persistent), service::Owner::Absent, true));

        let refused = b.state.daemon().err().expect("démarrage lié refusé");
        assert!(refused.contains("No second harness"), "{refused}");
        assert!(b.state.launched().is_none());
        assert!(lock(&b.state.rejected).is_none(), "un refus délibéré n'écarte aucune build");
        assert!(lock(&b.state.status).rollback.is_none(), "ni repli");

        // Retour au mode lié : permis sans propriétaire, et le démarrage ordinaire revient.
        assert_eq!(b.state.set_service_mode(service::Mode::Bound), Ok(ModeChange::Applied));
        b.state.daemon().unwrap();
        assert_eq!(b.launched().kind, HarnessKind::Kernel);
        // Fermeture sans service : le daemon s'arrête avec inser, comme avant.
        let daemon = b.state.running().unwrap();
        b.state.shutdown();
        assert!(!daemon.is_alive());
    }
}
