//! La mise à jour d'inser lui-même, sur le modèle de celle du harness (`crate::harness`) : le
//! catalogue signé du canal (Cloudflare R2, la même clé et le même canal que le
//! harness), la préparation en arrière-plan (téléchargement, taille et SHA-256, extraction du
//! bundle, `codesign --verify`), puis, à la demande, un remplacement fait par un script détaché
//! (`swap.sh`) une fois inser fermé, avec retour à l'ancienne version si la nouvelle ne signale
//! pas son démarrage.
//!
//! Seul un inser lancé depuis un bundle macOS (`…/inser.app/Contents/MacOS/inser`) se met à jour
//! depuis le catalogue. Un inser lancé par `cargo run` (ou depuis `target/`) est une build de
//! développement : aucun catalogue n'est lu, ses sources se mettent à jour par git ([`sources`] :
//! `git fetch` de l'upstream, commits à récupérer, `git pull --ff-only`), et `make dev` le
//! recompile et le relance. Sur les autres systèmes, la mise à jour automatique n'existe pas.
//! `INSER_APP_BUNDLE=<chemin d'un .app>` force le mode bundle (essais).
//!
//! Tout vit sous `<données locales>/app-update/` : le bundle prêt (`<build>/inser.app`, la build
//! avec `_` pour `+`), le marqueur de démarrage sain (`started.txt`, la build de l'inser qui a
//! ouvert sa fenêtre), le journal du remplacement (`swap.log`), le script (`swap.sh`) et son
//! verrou (`swap.lock/`), le reçu du remplacement en cours (`swap.transaction`), et le fichier de retour arrière (`rollback.txt`) que le script écrit
//! pour l'inser relancé.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tr_format;
use crate::catalog::{
    self, catalog_build, checked_extract, hex, lock, newer, numeric, signed_catalog, unique, Checked,
    InstallLock, Layout, UpdateCheck,
};
pub use crate::catalog::{Channel, Phase, ReleaseInfo, Rollback, Unconfirmed, TARGET};
pub use sources::{commits, pulled_sentence, SourceUpdate};

mod sources;

/// La build de cet inser : `INSER_BUILD` à la compilation (`0.2.0+abcdef0`, posé par la
/// publication), sinon la version du workspace suivie de `+dev`.
pub const BUILD: &str = match option_env!("INSER_BUILD") {
    Some(build) => build,
    None => concat!(env!("CARGO_PKG_VERSION"), "+dev"),
};
/// Force le mode bundle sur ce `.app` (essais de la mise à jour hors d'un vrai bundle).
pub const BUNDLE_ENV: &str = "INSER_APP_BUNDLE";
/// Domaine public du bucket R2 dédié aux versions d'inser.
const RELEASES: &str = "https://inser-releases.pulseview.app/";
/// Le produit que le catalogue doit annoncer.
const PRODUCT: &str = "inser";
const CATALOG_LIMIT: u64 = 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 512 * 1024 * 1024;
/// Le bundle à la racine de l'archive, et son exécutable.
const BUNDLE: &str = "inser.app";
const EXECUTABLE: &str = "Contents/MacOS/inser";
/// Le marqueur de démarrage sain : la build de l'inser qui a ouvert sa fenêtre.
pub const MARKER: &str = "started.txt";
/// Le journal du remplacement (le script, puis la sortie de l'inser qu'il lance).
pub const LOG: &str = "swap.log";
/// Le retour arrière écrit par le script, lu au démarrage suivant.
pub const ROLLBACK: &str = "rollback.txt";
/// La build ratée dont l'utilisateur a fermé le retour arrière (« Masquer ») : elle reste écartée
/// (`rollback.txt` est gardé), mais la page ne le redit plus.
pub const ROLLBACK_SEEN: &str = "rollback-seen.txt";
const SCRIPT: &str = "swap.sh";
const SWAP_LOCK: &str = "swap.lock";
/// Le reçu du remplacement en cours, écrit par le script (`<jeton>`, ancienne build, nouvelle
/// build, bundle), et sa copie `receipt` dans le dossier privé `<bundle>.swap.<jeton>`.
const RECEIPT: &str = "swap.transaction";
/// Le script du remplacement, écrit à côté de son journal avant chaque lancement.
const SWAP_SCRIPT: &str = include_str!("swap.sh");
/// Ce que le script attend : la fermeture d'inser, puis le marqueur de la nouvelle version.
const EXIT_WAIT: u32 = 60;
const HEALTHY_WAIT: u32 = 60;
/// Un journal plus grand que ça repart de zéro au prochain remplacement.
const LOG_LIMIT: u64 = 1024 * 1024;
/// L'intervalle de la préparation en arrière-plan, tant qu'inser tourne : un quart d'heure, pour
/// qu'une publication se voie vite (le catalogue pèse 64 Kio au plus ; le paquet ne se télécharge
/// qu'une fois, quand une version plus récente paraît).
const PREPARE_EVERY: Duration = Duration::from_secs(15 * 60);

/// Le catalogue signé d'inser pour `channel`.
pub fn catalog_url(channel: Channel) -> String {
    let file = match channel {
        Channel::Stable => "inser-catalog.json",
        Channel::Latest => "inser-catalog-latest.json",
    };
    format!("{RELEASES}{file}")
}

/// D'où vient l'inser qui tourne.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provenance {
    /// Un paquet macOS éligible aux mises à jour signées. Son chemin ne prouve pas sa provenance.
    Bundle,
    /// Une application de développement empaquetée, hors des canaux publics.
    LocalBundle,
    /// `cargo run`, `target/…` : une build de développement, mise à jour par git.
    #[default]
    Development,
    /// Un système où la mise à jour automatique n'existe pas (seul macOS l'a).
    Unsupported,
}

/// L'installation d'inser : sa provenance, et son bundle quand il en a un.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub provenance: Provenance,
    pub app: Option<PathBuf>,
}

impl Install {
    /// L'installation de l'inser qui tourne : `INSER_APP_BUNDLE`, sinon le bundle qui contient
    /// son exécutable.
    pub fn detect() -> Self {
        let forced = std::env::var_os(BUNDLE_ENV).filter(|v| !v.is_empty()).map(PathBuf::from);
        let exe = std::env::current_exe().ok().map(|exe| exe.canonicalize().unwrap_or(exe));
        Self::of(exe.as_deref(), forced.as_deref(), cfg!(target_os = "macos")).for_build(BUILD)
    }

    fn for_build(mut self, build: &str) -> Self {
        // Une préversion locale porte le même numéro qu'une version distribuée : seule sa
        // compilation la distingue. Les 0.0.x n'ont jamais été distribuées.
        // Un chemin .app et une signature Developer ID ne constituent pas un reçu d'installation.
        let number = build.split('+').next().unwrap_or(build);
        let local = crate::LOCAL_PREVIEW || build.ends_with("+dev") || number.starts_with("0.0.");
        if self.provenance == Provenance::Bundle && local {
            self.provenance = Provenance::LocalBundle;
        }
        self
    }

    fn of(exe: Option<&Path>, forced: Option<&Path>, macos: bool) -> Self {
        if !macos {
            return Self { provenance: Provenance::Unsupported, app: None };
        }
        match forced.map(Path::to_path_buf).or_else(|| exe.and_then(bundle_of)) {
            Some(app) => Self { provenance: Provenance::Bundle, app: Some(app) },
            None => Self { provenance: Provenance::Development, app: None },
        }
    }
}

/// Un paquet local est remplacé par une nouvelle compilation explicite.
pub fn local_update_line() -> &'static str {
    tr(
        "Rebuild Inser locally to update it. Automatic updates are off for this build.",
        "Pour mettre à jour Inser, recompile-le localement. Les mises à jour automatiques sont désactivées pour cette version.",
    )
}

/// Le bundle d'un exécutable `…/X.app/Contents/MacOS/<nom>`.
pub(crate) fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let fits = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
    fits.then(|| app.to_path_buf())
}

#[derive(Deserialize)]
struct Catalog {
    schema: u32,
    product: String,
    releases: Vec<Release>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    version: String,
    build: String,
    target: String,
    size: u64,
    sha256: String,
    url: String,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    published_at: Option<String>,
}

impl Release {
    fn info(&self) -> ReleaseInfo {
        ReleaseInfo::new(&self.version, &self.build, &self.notes, self.published_at.as_deref())
    }
}

/// Les entrées d'un catalogue d'inser signé par l'une de `keys` qui conviennent à cette machine,
/// la plus récente d'abord.
fn parse<K: AsRef<str>>(bytes: &[u8], keys: &[K]) -> Result<Vec<Release>, String> {
    let catalog = signed_catalog(bytes, keys, "Inser")?;
    let catalog: Catalog = serde_json::from_str(&catalog).map_err(|e| tr_format!(
        "Could not read the Inser catalog: {e}",
        "catalogue d'Inser illisible : {e}"
    ))?;
    if catalog.schema != 1 || catalog.product != PRODUCT {
        return Err(tr("Unsupported Inser catalog format", "format de catalogue d'Inser non pris en charge").into());
    }
    let for_target: Vec<Release> = catalog.releases.into_iter().filter(|r| r.target == TARGET).collect();
    let offered = !for_target.is_empty();
    let mut found: Vec<Release> = for_target
        .into_iter()
        .filter(|r| {
            catalog_build(&r.version, &r.build)
                && r.size > 0
                && r.size <= ARCHIVE_LIMIT
                && hex::<32>(&r.sha256).is_some()
                && r.url == format!("{RELEASES}v{}/inser-{}.tar.gz", r.version, r.target)
        })
        .collect();
    // Des entrées pour cette machine, toutes invalides : une erreur du catalogue, pas un canal vide.
    if offered && found.is_empty() {
        return Err(tr_format!(
            "The Inser catalog has no valid entry for {TARGET}",
            "le catalogue d'Inser n'a aucune entrée valide pour {TARGET}"
        ));
    }
    found.sort_by_key(|r| std::cmp::Reverse(numeric(&r.version)));
    Ok(found)
}

/// Les versions du canal pour cette machine ; vide si le catalogue du canal n'est pas publié (404)
/// ou n'a aucune entrée pour [`TARGET`] (le canal vide).
fn releases(work: &Path, channel: Channel, source: &catalog::Source) -> Result<Vec<Release>, String> {
    match catalog::read_once(work, &catalog_url(channel), CATALOG_LIMIT, catalog::CATALOG_SECONDS, source)? {
        Some(bytes) => parse(&bytes, &source.keys),
        None => Ok(Vec::new()),
    }
}

/// Ce que la recherche dit quand le catalogue lu vient du CDN (l'origine n'a pas répondu) sans
/// proposer de version plus récente : ni « à jour », ni canal vide sûr (DEV-INS-5).
pub fn unconfirmed_sentence(unconfirmed: &Unconfirmed) -> String {
    tr_format!(
        "GitHub did not confirm the catalog. Releases from the last 5 minutes may be missing. {} Check again in a few minutes.",
        "GitHub n'a pas confirmé le catalogue. Une version de moins de 5 minutes peut manquer. {} Relancez la recherche dans quelques minutes.",
        unconfirmed.reason
    )
}

/// La mise à jour d'inser telle que la fenêtre la montre (`app_update_watch`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateStatus {
    /// La build qui tourne ([`BUILD`]).
    pub build: String,
    pub provenance: Provenance,
    pub channel: Channel,
    pub phase: Phase,
    /// La version que la préparation vise ou a prête.
    #[serde(default)]
    pub release: Option<ReleaseInfo>,
    /// La dernière version du canal pour cette machine, au dernier catalogue lu.
    #[serde(default)]
    pub latest: Option<String>,
    /// La build qui tourne est plus récente que la dernière du canal : elle reste.
    #[serde(default)]
    pub ahead: bool,
    /// Le canal dont le dernier catalogue lu ne propose aucune version pour cette machine
    /// (catalogue non publié, 404, ou sans entrée pour [`TARGET`]) : distinct de « à jour ».
    /// Lié au canal lu : un autre canal choisi depuis ne le reprend pas. Effacé par un échec.
    #[serde(default)]
    pub empty_channel: Option<Channel>,
    /// Compatibilité avec les anciens états GitHub. Toujours absent sur R2.
    #[serde(default)]
    pub unconfirmed: Option<Unconfirmed>,
    /// Le dernier remplacement revenu à l'ancienne version (lu au démarrage).
    #[serde(default)]
    pub rollback: Option<Rollback>,
    /// Build de développement dont les sources sont là : leur mise à jour par git. `Ready` :
    /// des commits sont à récupérer ; `Installing` : `git pull` tourne ; `Failed` : la phrase
    /// de ce qui l'empêche.
    #[serde(default)]
    pub sources: Option<SourceUpdate>,
}

impl AppUpdateStatus {
    /// Ne pas afficher la dernière lecture ni proposer le bundle prêt de l'ancien canal.
    pub fn select_channel(&mut self, channel: Channel) {
        if self.channel != channel && self.provenance == Provenance::Bundle {
            self.empty_channel = None;
            self.unconfirmed = None;
            self.latest = None;
            self.ahead = false;
            if !matches!(self.phase, Phase::Installing) {
                self.release = None;
                self.phase = Phase::Idle;
            }
        }
        self.channel = channel;
    }
}

/// Ce qu'a donné « Rechercher une mise à jour » (`app_update_check`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AppCheck {
    /// Build de développement ou système sans mise à jour : rien n'est lu.
    Unavailable,
    UpToDate,
    /// Catalogue non publié ou sans entrée pour cette cible.
    EmptyChannel { channel: Channel },
    /// Une version plus récente est prête : prise au redémarrage d'inser.
    Ready { build: String },
    /// Build de développement : des commits de l'upstream sont à récupérer (`git pull`).
    Commits { count: u32 },
}

/// Ce que le script a laissé : le retour arrière, et si la build ratée est à écarter (elle a
/// été lancée) ou seulement à dire (le remplacement s'est arrêté avant).
#[derive(Debug, Clone, PartialEq, Eq)]
struct RollbackFile {
    rollback: Rollback,
    rejected: bool,
}

impl RollbackFile {
    /// Seules les raisons écrites par `swap.sh` ont une traduction. Le journal,
    /// les chemins et les diagnostics d'une autre version restent tels quels.
    fn english_reason(&self) -> Option<String> {
        let reason = &self.rollback.reason;
        if self.rejected {
            let build = &self.rollback.failed;
            let detail = reason.strip_prefix("inser ")?.strip_prefix(build.as_str())?;
            if detail == " s'est arrêté au démarrage" {
                return Some(format!("Inser {build} exited during startup"));
            }
            if detail == " : reprise du retour arrière interrompu" {
                return Some(format!("Inser {build}: resuming an interrupted rollback"));
            }
            let seconds = detail.strip_prefix(" n'a pas signalé son démarrage en ")?.strip_suffix(" s")?;
            return seconds.parse::<u32>().ok().map(|s| format!("Inser {build} did not confirm startup within {s} s"));
        }
        for (prefix, suffix, message) in [
            ("la nouvelle version est introuvable (", ")", "New version not found at"),
            ("déplacement impossible vers ", "", "Could not move the new version to"),
            ("copie impossible vers ", "", "Could not copy the new version to"),
            ("l'ancienne version ne se déplace pas (", ")", "Could not move the previous version from"),
            ("la nouvelle version ne se met pas en place (", ")", "Could not install the new version at"),
            ("verrou impossible : ", "", "Could not lock the update folder at"),
            ("dossier de remplacement impossible à côté de ", "", "Could not create the replacement folder next to"),
            ("écriture impossible : ", "", "Could not write the replacement record at"),
            ("transaction de remplacement illisible : ", "", "Could not read the replacement record at"),
            ("transaction de remplacement incohérente : ", "", "The replacement record does not match this update:"),
            ("ancienne version déjà présente dans ", "", "A previous version is already waiting in"),
        ] {
            if let Some(path) = reason.strip_prefix(prefix).and_then(|p| p.strip_suffix(suffix)).filter(|p| !p.is_empty()) {
                return Some(format!("{message} {path}"));
            }
        }
        None
    }

    fn for_display(mut self) -> Rollback {
        if !crate::i18n::is_fr() {
            if let Some(label) = self.english_reason() {
                self.rollback.reason = label;
            }
        }
        self.rollback
    }
}

fn read_rollback(dir: &Path) -> Option<RollbackFile> {
    let text = fs::read_to_string(dir.join(ROLLBACK)).ok()?;
    let (head, tail) = text.split_once("\n\n").unwrap_or((&text, ""));
    let field = |name: &str| {
        head.lines().find_map(|line| line.strip_prefix(name).and_then(|rest| rest.strip_prefix('='))).map(str::trim)
    };
    let tail = tail.trim();
    Some(RollbackFile {
        rollback: Rollback {
            failed: field("failed").filter(|b| !b.is_empty())?.to_owned(),
            restored: field("restored").unwrap_or_default().to_owned(),
            reason: field("reason").unwrap_or_default().to_owned(),
            tail: (!tail.is_empty()).then(|| tail.to_owned()),
        },
        rejected: field("rejected") == Some("yes"),
    })
}

/// La phrase d'un retour à l'ancienne version.
pub fn rollback_sentence(rollback: &Rollback) -> String {
    tr_format!("Inser {} could not start. Reverted to {}.", "Inser {} n'a pas démarré : Inser est revenu à {}.", rollback.failed, rollback.restored)
}

/// Le contrôle de distribution du bundle extrait, remplacé dans les tests.
type Verify = fn(&Path) -> Result<(), String>;

/// La forme d'un bundle : `Contents/Info.plist`, et l'exécutable, exécutable.
fn bundle_shape(app: &Path) -> Result<(), String> {
    if !app.join("Contents/Info.plist").is_file() {
        return Err(tr_format!("Incomplete bundle: missing Info.plist ({})", "bundle incomplet : Info.plist absent ({})", app.display()));
    }
    let exe = app.join(EXECUTABLE);
    let meta = fs::symlink_metadata(&exe).map_err(|_| tr_format!("Incomplete bundle: missing {EXECUTABLE}", "bundle incomplet : {EXECUTABLE} absent"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return Err(tr_format!("Incomplete bundle: {EXECUTABLE} is not executable", "bundle incomplet : {EXECUTABLE} n'est pas exécutable"));
        }
    }
    #[cfg(not(unix))]
    if !meta.is_file() {
        return Err(tr_format!("Incomplete bundle: missing {EXECUTABLE}", "bundle incomplet : {EXECUTABLE} absent"));
    }
    Ok(())
}

/// La signature du catalogue ne remplace pas la décision de macOS sur l'application.
fn system_verify(app: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let out = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tr_format!("codesign: {e}", "codesign : {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(tr_format!("Could not verify the bundle signature: {}", "la signature du bundle ne se vérifie pas : {}", said.trim()));
    }
    let assessment = Command::new("/usr/sbin/spctl")
        .args(["--assess", "--type", "execute", "--verbose"])
        .arg(app)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tr_format!("spctl: {e}", "spctl : {e}"))?;
    if !assessment.status.success() {
        let detail = String::from_utf8_lossy(&assessment.stderr);
        return Err(tr_format!("macOS rejected this update: {}", "macOS a refusé cette mise à jour : {}", detail.trim()));
    }
    Ok(())
}

/// Le dossier du bundle prêt d'une build : `0.2.0+abcdef0` → `0.2.0_abcdef0`.
fn folder_of(build: &str) -> String {
    build.replace('+', "_")
}

/// Un dossier de bundle prêt : `0.2.0_abcdef0`, rendu en build.
fn build_of_folder(name: &str) -> Option<String> {
    let build = name.replacen('_', "+", 1);
    let (version, _) = build.split_once('+')?;
    catalog_build(version, &build).then_some(build)
}

/// `dir` accepte un nouveau fichier (le remplacement y renomme le bundle).
fn writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".inser-update-{}", unique()));
    let created = fs::OpenOptions::new().write(true).create_new(true).open(&probe);
    created.and_then(|file| {
        drop(file);
        fs::remove_file(&probe)
    }).map_err(|e| {
        let place = dir.display();
        if place.to_string().contains("/AppTranslocation/") {
            tr_format!(
                "macOS is running Inser from a temporary, read-only location ({place}). Move Inser.app to Applications, reopen it, then restart to update.",
                "macOS fait tourner Inser depuis un emplacement temporaire en lecture seule ({place}) : déplace Inser.app dans Applications, relance-le, puis redémarre pour mettre à jour."
            )
        } else {
            tr_format!(
                "Cannot write to the Inser folder ({place}: {e}). Move Inser.app to a writable folder (~/Applications) or install the new version manually.",
                "Le dossier d'Inser n'est pas inscriptible ({place} : {e}) : déplace Inser.app dans un dossier où tu peux écrire (~/Applications), ou installe la nouvelle version à la main."
            )
        }
    })
}

/// Le processus `pid` tourne.
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Un remplacement tourne (le verrou du script, tenu par un processus vivant). Un verrou dont le
/// pid manque encore est tenu s'il a moins de deux minutes.
fn swap_running(dir: &Path) -> bool {
    let lock = dir.join(SWAP_LOCK);
    let Ok(meta) = fs::metadata(&lock) else { return false };
    match fs::read_to_string(lock.join("pid")).ok().and_then(|p| p.trim().parse::<u32>().ok()) {
        Some(pid) => alive(pid),
        None => meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age < Duration::from_secs(120)),
    }
}

/// Le processus peut être déjà fermé au premier contrôle du script. Le témoin
/// vit dans cet enfant seulement, sans changer les arguments d'une reprise.
fn fresh_swap(dir: &Path, pid: u32) -> std::process::Command {
    let mut command = std::process::Command::new("/bin/sh");
    let pid = pid.to_string();
    command.arg(dir.join(SCRIPT)).arg(&pid).env("INSER_SWAP_PARENT", pid);
    command
}

/// Détache le script d'inser : sa propre session (macOS) ou son groupe de processus, pour qu'il
/// survive à la fermeture de l'app.
fn detach(command: &mut std::process::Command) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY : `setsid` est sûr entre fork et exec (async-signal-safe), rien d'autre n'y est fait.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

pub struct AppUpdateState {
    /// `<données locales>/app-update` ; `None` : introuvable.
    dir: Option<PathBuf>,
    install: Install,
    /// La build qui tourne ([`BUILD`], une autre dans les tests).
    build: String,
    source: catalog::Source,
    verify: Verify,
    channel: Mutex<Channel>,
    status: Mutex<AppUpdateStatus>,
    watcher: Mutex<Option<crate::Sink<AppUpdateStatus>>>,
    update: UpdateCheck,
    /// La build lancée qui n'a pas démarré (`rollback.txt`) : plus jamais reproposée, seule une
    /// plus récente l'est.
    rejected: Mutex<Option<String>>,
    /// Le démarrage (ménage, retour arrière, première préparation, préparation de l'heure) est lancé.
    started: AtomicBool,
    closing: AtomicBool,
    /// Le remplacement (ou le `git pull`) est lancé : un second appui ne le relance pas.
    applying: AtomicBool,
    wake: Arc<(Mutex<bool>, Condvar)>,
    /// Build de développement : la racine de ses sources, quand elle est encore là.
    sources: Option<PathBuf>,
    /// Une commande git à la fois sur les sources (le fetch de l'heure, un `git pull`).
    git: Mutex<()>,
}

impl AppUpdateState {
    /// `dir` : `<données locales>/app-update`.
    pub fn new(dir: Option<PathBuf>) -> Self {
        let install = Install::detect();
        let sources = (install.provenance == Provenance::Development).then(sources::detect).flatten();
        Self::with(dir, install, BUILD, catalog::Source::default(), system_verify).with_sources(sources)
    }

    /// Les sources d'une build de développement (`None` : la ligne « mise à jour par git » seule).
    fn with_sources(mut self, root: Option<PathBuf>) -> Self {
        let status = self.status.get_mut().unwrap_or_else(|p| p.into_inner());
        status.sources = root.as_ref().map(|root| SourceUpdate { root: root.display().to_string(), ..SourceUpdate::default() });
        self.sources = root;
        self
    }

    fn with(dir: Option<PathBuf>, install: Install, build: &str, source: catalog::Source, verify: Verify) -> Self {
        let install = install.for_build(build);
        let status = AppUpdateStatus { build: build.to_owned(), provenance: install.provenance, ..AppUpdateStatus::default() };
        Self {
            dir,
            install,
            build: build.to_owned(),
            source,
            verify,
            channel: Mutex::default(),
            status: Mutex::new(status),
            watcher: Mutex::default(),
            update: UpdateCheck::default(),
            rejected: Mutex::default(),
            started: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            applying: AtomicBool::new(false),
            wake: Arc::default(),
            sources: None,
            git: Mutex::default(),
        }
    }

    pub fn install(&self) -> &Install {
        &self.install
    }

    pub fn status(&self) -> AppUpdateStatus {
        lock(&self.status).clone()
    }

    fn dir(&self) -> Result<PathBuf, String> {
        let dir = self.dir.clone().ok_or(tr("Could not find the local Inser data folder", "dossier des données locales d'Inser introuvable"))?;
        fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        Ok(dir)
    }

    /// Change ce que la fenêtre montre, puis le lui envoie.
    fn report(&self, change: impl FnOnce(&mut AppUpdateStatus)) {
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

    /// Le canal (le même que celui du harness). Changé après le démarrage, le catalogue du
    /// nouveau canal est relu en arrière-plan.
    pub fn set_channel(self: &Arc<Self>, channel: Channel) {
        let changed = std::mem::replace(&mut *lock(&self.channel), channel) != channel;
        self.report(|s| s.select_channel(channel));
        if changed && self.started.load(Ordering::SeqCst) {
            let state = Arc::clone(self);
            std::thread::spawn(move || state.prepare_in_background());
        }
    }

    /// Le démarrage, une fois : ménage, retour arrière laissé par le script, puis la préparation
    /// tout de suite et toutes les heures, jusqu'à la fermeture d'inser.
    pub fn start(self: &Arc<Self>) {
        if self.install.provenance == Provenance::LocalBundle || self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let state = Arc::downgrade(self);
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || {
            match state.upgrade() {
                Some(state) => {
                    state.startup();
                    state.prepare_in_background();
                }
                None => return,
            }
            loop {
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
            }
        });
    }

    /// Le retour arrière laissé par le script, puis le ménage (sauf pendant un remplacement : la
    /// nouvelle version qui démarre ne retire pas l'ancienne avant son marqueur).
    fn startup(&self) {
        if self.install.provenance != Provenance::Bundle {
            return;
        }
        let Ok(dir) = self.dir() else { return };
        self.read_rollback(&dir);
        if !swap_running(&dir) {
            self.cleanup(&dir);
        }
    }

    fn read_rollback(&self, dir: &Path) {
        let Some(file) = read_rollback(dir) else {
            let _ = fs::remove_file(dir.join(ROLLBACK_SEEN));
            return;
        };
        // Une build au moins aussi récente que la ratée tourne : le retour arrière est passé.
        if !newer(&file.rollback.failed, &self.build) {
            let _ = fs::remove_file(dir.join(ROLLBACK));
            let _ = fs::remove_file(dir.join(ROLLBACK_SEEN));
            return;
        }
        if file.rejected {
            *lock(&self.rejected) = Some(file.rollback.failed.clone());
        } else {
            // Rien n'a été lancé : dit une fois, la build reste proposée.
            let _ = fs::remove_file(dir.join(ROLLBACK));
        }
        // Déjà fermé par l'utilisateur pour cette build : écartée, mais plus redite.
        let seen = fs::read_to_string(dir.join(ROLLBACK_SEEN)).ok();
        if seen.as_deref().map(str::trim) == Some(file.rollback.failed.as_str()) {
            return;
        }
        self.report(|s| s.rollback = Some(file.for_display()));
    }

    /// « Masquer » le retour arrière : la page ne le redit plus, à ce démarrage ni aux suivants.
    /// La build ratée reste écartée (seule une plus récente est proposée) ; une version plus
    /// récente qui tourne efface le tout. Une écriture impossible le masque pour ce démarrage
    /// seulement, et le dit.
    pub fn dismiss_rollback(&self) -> Result<(), String> {
        let Some(rollback) = self.status().rollback else { return Ok(()) };
        self.report(|s| s.rollback = None);
        let dir = self.dir()?;
        fs::write(dir.join(ROLLBACK_SEEN), format!("{}\n", rollback.failed)).map_err(|e| format!("{} : {e}", dir.join(ROLLBACK_SEEN).display()))
    }

    /// Ce dossier appartient à inser. À côté du bundle, seul le script connaît sa transaction.
    fn cleanup(&self, dir: &Path) {
        let rejected = lock(&self.rejected).clone();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                let leftover = name.starts_with('.') && (name.ends_with(".part") || name.ends_with(".staging") || name.starts_with(".trash-"));
                let stale = is_dir
                    && build_of_folder(&name).is_some_and(|b| !newer(&b, &self.build) || rejected.as_deref() == Some(b.as_str()));
                if leftover || stale {
                    let _ = if is_dir { fs::remove_dir_all(entry.path()) } else { fs::remove_file(entry.path()) };
                }
            }
        }
        if fs::metadata(dir.join(LOG)).is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = fs::write(dir.join(LOG), b"");
        }
    }

    fn prepare_in_background(&self) {
        if !self.closing.load(Ordering::SeqCst) && !self.applying.load(Ordering::SeqCst) {
            let _ = self.prepare();
        }
    }

    /// Lit le catalogue du canal et prépare une version plus récente que celle qui tourne :
    /// téléchargée, vérifiée, extraite, son bundle contrôlé. Une build de développement cherche
    /// plutôt les commits de l'upstream de ses sources. Une préparation à la fois.
    fn prepare(&self) -> Checked {
        // Avant toute requête, git compris.
        crate::policy::updates()?;
        if let Some(root) = &self.sources {
            return self.update.run(|| self.check_sources(root));
        }
        self.update.run(|| {
            // Le changement de canal peut rejoindre une lecture en cours. Relire le nouveau
            // canal dans cette vérification, une seule fois même en cas de changements rapides.
            let channel = *lock(&self.channel);
            let mut checked = self.prepare_once(channel);
            let current = *lock(&self.channel);
            if current != channel {
                checked = self.prepare_once(current);
            }
            if let Ok(dir) = self.dir() {
                let line = match &checked {
                    Ok(None) => None,
                    Ok(Some(build)) => Some(tr_format!(
                        "Inser {build} is ready and will be used after restart",
                        "Inser {build} prêt : pris au prochain redémarrage"
                    )),
                    Err(error) => Some(tr_format!("Could not update Inser: {error}", "mise à jour d'Inser impossible : {error}")),
                };
                if let Some(line) = line {
                    log_line(&dir, &line);
                }
            }
            checked
        })
    }

    fn prepare_once(&self, channel: Channel) -> Checked {
        if self.install.provenance != Provenance::Bundle {
            self.report(|s| s.phase = Phase::Idle);
            return Ok(None);
        }
        let fail = |reason: String| {
            self.report(|s| {
                s.phase = Phase::Failed { reason: reason.clone() };
                s.empty_channel = None;
                s.unconfirmed = None;
            });
            Err(reason)
        };
        let dir = match self.dir() {
            Ok(dir) => dir,
            Err(reason) => return fail(reason),
        };
        self.report(|s| s.phase = Phase::Checking);
        let found = match releases(&dir, channel, &self.source) {
            Ok(read) => read,
            Err(reason) => return fail(reason),
        };
        let changed = || tr("Channel changed. Check again.", "Canal modifié. Relancez la recherche.").to_string();
        if *lock(&self.channel) != channel {
            return fail(changed());
        }
        let latest = found.first();
        let ahead = latest.is_some_and(|l| newer(&self.build, &l.build));
        self.report(|s| {
            s.latest = latest.map(|l| l.build.clone());
            s.ahead = ahead;
            s.empty_channel = latest.is_none().then_some(channel);
            s.unconfirmed = None;
        });
        let Some(candidate) = latest.filter(|l| newer(&l.build, &self.build)) else {
            self.report(|s| {
                s.release = None;
                s.phase = Phase::Idle;
            });
            if *lock(&self.channel) != channel {
                return fail(changed());
            }
            return Ok(None);
        };
        if lock(&self.rejected).as_deref() == Some(candidate.build.as_str()) {
            self.report(|s| s.release = None);
            return fail(tr_format!(
                "Inser {} could not start. Staying on {}.",
                "Inser {} n'a pas démarré : Inser reste sur {}.", candidate.build, self.build));
        }
        self.report(|s| s.release = Some(candidate.info()));
        match self.stage(&dir, candidate) {
            Ok(()) if *lock(&self.channel) != channel => {
                self.report(|s| s.release = None);
                fail(changed())
            }
            Ok(()) => {
                self.report(|s| s.phase = Phase::Ready);
                Ok(Some(candidate.build.clone()))
            }
            Err(reason) => fail(reason),
        }
    }

    /// Le bundle de `release` prêt dans `dir/<build>/inser.app` : déjà là et intact, ou
    /// téléchargé, vérifié contre le catalogue signé, extrait, contrôlé, puis publié.
    fn stage(&self, dir: &Path, release: &Release) -> Result<(), String> {
        let folder = folder_of(&release.build);
        let ready = dir.join(&folder);
        let app = ready.join(BUNDLE);
        if app.is_dir() && bundle_shape(&app).and_then(|()| (self.verify)(&app)).is_ok() {
            return Ok(());
        }
        let unique = unique();
        let archive = dir.join(format!(".{folder}.{unique}.tar.gz.part"));
        let total = release.size;
        self.on_download(0, total);
        let fetched = self.source.get(&release.url, &archive, total, 1800, &mut |received| {
            self.on_download(received.min(total), total);
            !self.closing.load(Ordering::SeqCst)
        });
        if let Err(error) = fetched {
            let _ = fs::remove_file(&archive);
            return Err(error.into());
        }
        self.report(|s| s.phase = Phase::Verifying);
        let staging = dir.join(format!(".{folder}.{unique}.staging"));
        let checked = fs::create_dir(&staging)
            .map_err(|e| e.to_string())
            .and_then(|()| checked_extract(&archive, release.size, &release.sha256, &staging, Layout::Bundle))
            .and_then(|()| {
                let app = staging.join(BUNDLE);
                if !app.is_dir() {
                    return Err(tr_format!("The archive does not contain {BUNDLE} at its root", "l'archive ne contient pas {BUNDLE} à sa racine"));
                }
                bundle_shape(&app)?;
                (self.verify)(&app)
            });
        let _ = fs::remove_file(&archive);
        let published = checked.and_then(|()| {
            let _lock = InstallLock::take(dir)?;
            if ready.exists() {
                let trash = dir.join(format!(".trash-{}", catalog::unique()));
                fs::rename(&ready, &trash).map_err(|e| format!("{} : {e}", ready.display()))?;
                let _ = fs::remove_dir_all(trash);
            }
            fs::create_dir(&ready).map_err(|e| e.to_string())?;
            fs::rename(staging.join(BUNDLE), &app).map_err(|e| e.to_string())
        });
        let _ = fs::remove_dir_all(&staging);
        published?;
        // Les bundles prêts d'avant (une version que celle-ci dépasse) s'en vont.
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != folder && build_of_folder(&name).is_some() {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(())
    }

    /// Build de développement : `git fetch` de l'upstream, puis les commits à récupérer. Rend le
    /// commit de l'upstream (sha court) quand il y en a ; un empêchement (HEAD détachée, pas
    /// d'upstream, réseau, divergence) passe en `Failed`, avec sa phrase.
    fn check_sources(&self, root: &Path) -> Checked {
        let _git = lock(&self.git);
        let before = self.status();
        // Des commits déjà annoncés : la pastille reste pendant le fetch de l'heure.
        if before.phase != Phase::Ready {
            self.report(|s| s.phase = Phase::Checking);
        }
        match sources::check(root, &before.sources.unwrap_or_default()) {
            Ok(checked) => {
                let behind = checked.sources.behind;
                let target = checked.sources.target.clone();
                let phase = match &checked.blocked {
                    Some(reason) => Phase::Failed { reason: reason.clone() },
                    None if behind > 0 => Phase::Ready,
                    None => Phase::Idle,
                };
                self.report(|s| {
                    s.sources = Some(checked.sources);
                    s.phase = phase;
                });
                match checked.blocked {
                    Some(reason) => Err(reason),
                    None => Ok(target.filter(|_| behind > 0)),
                }
            }
            Err(reason) => {
                self.report(|s| s.phase = Phase::Failed { reason: reason.clone() });
                Err(reason)
            }
        }
    }

    /// Build de développement : « Mettre à jour (git pull) ». `git pull --ff-only` sur les sources,
    /// refusé si des fichiers suivis sont modifiés ; un seul à la fois, jamais pendant un fetch.
    /// Rend la phrase du succès : `make dev` recompile et relance inser, l'app ne se ferme pas.
    pub fn pull(&self) -> Result<String, String> {
        crate::policy::updates()?;
        let Some(root) = &self.sources else {
            return Err(match self.install.provenance {
                Provenance::Unsupported => tr(
                    "Automatic updates are unavailable on this platform.",
                    "La mise à jour automatique d'Inser n'existe pas sur cette plateforme.",
                ).into(),
                Provenance::LocalBundle => local_update_line().into(),
                Provenance::Bundle => tr(
                    "This build updates from the signed catalog. Git updates are unavailable.",
                    "Inser se met à jour depuis le catalogue signé, pas par git.",
                ).into(),
                Provenance::Development => tr(
                    "Could not locate the source files for this build. Update them manually with Git.",
                    "Les sources de cette build sont introuvables : mets-les à jour par git à la main.",
                ).into(),
            });
        };
        if self.applying.swap(true, Ordering::SeqCst) {
            return Err(tr("git pull is already running.", "git pull est déjà en cours.").into());
        }
        let pulled = (|| {
            let _git = lock(&self.git);
            if self.status().phase != Phase::Ready {
                return Err(tr("No commits to pull. Check for updates again.", "Aucun commit à récupérer : relance la recherche.").to_owned());
            }
            self.report(|s| s.phase = Phase::Installing);
            match sources::pull(root) {
                Ok(sha) => {
                    self.report(|s| {
                        s.phase = Phase::Idle;
                        if let Some(sources) = &mut s.sources {
                            sources.behind = 0;
                            sources.notes.clear();
                            sources.dirty = false;
                            sources.head = Some(sha.clone());
                            sources.target = Some(sha.clone());
                            sources.pulled = Some(sha.clone());
                        }
                    });
                    Ok(pulled_sentence(&sha))
                }
                Err(refusal) => {
                    let dirty = matches!(refusal, sources::Refusal::Dirty(_));
                    self.report(|s| {
                        s.phase = Phase::Ready;
                        if let Some(sources) = &mut s.sources {
                            sources.dirty |= dirty;
                        }
                    });
                    Err(match refusal {
                        sources::Refusal::Dirty(reason) | sources::Refusal::Failed(reason) => reason,
                    })
                }
            }
        })();
        self.applying.store(false, Ordering::SeqCst);
        pulled
    }

    /// L'avancement du téléchargement, dit à chaque pour cent de plus.
    fn on_download(&self, received: u64, total: u64) {
        self.report(|s| {
            let percent = |r: u64| r.saturating_mul(100).checked_div(total).unwrap_or(0);
            let shown = match s.phase {
                Phase::Downloading { received: before, total: was } => was == total && percent(before) == percent(received),
                _ => false,
            };
            if !shown {
                s.phase = Phase::Downloading { received, total };
            }
        });
    }

    /// « Redémarrer pour mettre à jour » : vérifie que le remplacement peut se faire (bundle
    /// prêt, dossier du bundle inscriptible), écrit le script et le lance détaché. Rend la build
    /// visée ; à la fenêtre de quitter ensuite, le script attend sa fermeture. `args` : les
    /// arguments de l'inser relancé.
    pub fn apply(&self, args: &[OsString]) -> Result<String, String> {
        let (mut command, build) = self.prepare_swap(args)?;
        self.launch_swap(&mut command)?;
        Ok(build)
    }

    fn prepare_swap(&self, args: &[OsString]) -> Result<(Command, String), String> {
        // Une version préparée avant la règle ne s'installe pas non plus.
        crate::policy::updates()?;
        let app = match (&self.install.provenance, &self.install.app) {
            (Provenance::Bundle, Some(app)) => app.clone(),
            (Provenance::LocalBundle, _) => return Err(local_update_line().into()),
            (Provenance::Unsupported, _) => return Err(tr(
                "Automatic updates are unavailable on this platform.",
                "La mise à jour automatique d'Inser n'existe pas sur cette plateforme.",
            ).into()),
            _ => return Err(tr("Development build. Inser updates via Git.", "Build de développement : Inser se met à jour par git.").into()),
        };
        let dir = self.dir()?;
        let status = self.status();
        let release = match (&status.phase, &status.release) {
            (Phase::Ready, Some(release)) => release.clone(),
            _ => return Err(tr("No Inser update is ready.", "Aucune mise à jour d'Inser n'est prête.").into()),
        };
        let staged = dir.join(folder_of(&release.build)).join(BUNDLE);
        bundle_shape(&staged).and_then(|()| (self.verify)(&staged)).map_err(|e| tr_format!(
            "The prepared version is no longer usable ({e}). Check for updates again.",
            "La version prête n'est plus utilisable ({e}) : recherche à nouveau une mise à jour."
        ))?;
        if self.applying.swap(true, Ordering::SeqCst) {
            return Err(tr("Inser is already restarting.", "Le redémarrage d'Inser est déjà lancé.").into());
        }
        let prepared = (|| {
            if !app.is_dir() {
                return Err(tr_format!("Could not find the Inser bundle: {}", "Le bundle d'Inser est introuvable : {}", app.display()));
            }
            writable(app.parent().ok_or(tr("The Inser bundle has no parent folder", "bundle d'Inser sans dossier parent"))?)?;
            if swap_running(&dir) {
                return Err(tr("An Inser replacement is already in progress.", "Un remplacement d'Inser est déjà en cours.").into());
            }
            self.settle_swap(&dir, &app, &release.build)?;
            self.swap_command(&dir, &app, &staged, &release.build, args)
        })();
        match prepared {
            Ok(command) => Ok((command, release.build)),
            Err(reason) => {
                self.applying.store(false, Ordering::SeqCst);
                log_line(&dir, &tr_format!("Inser replacement rejected: {reason}", "remplacement d'Inser refusé : {reason}"));
                Err(reason)
            }
        }
    }

    /// Avant de fermer inser : le reçu d'un remplacement précédent qui ne s'est pas terminé.
    /// Reconnu (le même bundle, son dossier privé réel avec le même reçu) et fini du point de vue
    /// de l'inser qui tourne, il est clos ; c'est celui de `target`, le script le reprendra. Dans
    /// le doute, refusé avec ce qu'il faut vérifier : rien n'est supprimé ni déplacé, inser reste
    /// ouvert. Aucun dossier qui n'est pas celui du reçu n'est touché.
    fn settle_swap(&self, dir: &Path, app: &Path, target: &str) -> Result<(), String> {
        let receipt = dir.join(RECEIPT);
        let mut work = app.as_os_str().to_owned();
        work.push(".swap.*");
        let unsure = |work: &Path| unfinished(&receipt, work);
        match fs::symlink_metadata(&receipt) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(meta) if meta.is_file() => {}
            _ => return Err(unsure(Path::new(&work))),
        }
        let bytes = fs::read(&receipt).map_err(|_| unsure(Path::new(&work)))?;
        let lines: Vec<&str> = bytes.splitn(4, |b| *b == b'\n').map(|l| std::str::from_utf8(l).unwrap_or_default()).collect();
        let [token, old, new, _] = lines[..] else { return Err(unsure(Path::new(&work))) };
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(unsure(Path::new(&work)));
        }
        let mut work = app.as_os_str().to_owned();
        work.push(format!(".swap.{token}"));
        let work = PathBuf::from(work);
        // Le reçu attendu, octet pour octet, tel que le script l'écrit pour ce bundle.
        let mut expected = format!("{token}\n{old}\n{new}\n").into_bytes();
        expected.extend_from_slice(app.as_os_str().as_encoded_bytes());
        expected.push(b'\n');
        if bytes != expected {
            return Err(unsure(&work));
        }
        let copy = work.join("receipt");
        let recognized = match fs::symlink_metadata(&work) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            // Interruption entre le retrait du reçu local et celui du dossier.
            // Vide, il ne retient aucun bundle. Sans son reçu, ne pas y toucher.
            Ok(meta) if meta.is_dir() && fs::read_dir(&work).is_ok_and(|mut items| items.next().is_none()) => false,
            Ok(meta)
                if meta.is_dir()
                    && fs::symlink_metadata(&copy).is_ok_and(|m| m.is_file())
                    && fs::read(&copy).is_ok_and(|c| c == bytes) =>
            {
                true
            }
            _ => return Err(unsure(&work)),
        };
        // L'ancienne version mise de côté par cette transaction.
        let absent = |name| match fs::symlink_metadata(work.join(name)) {
            Ok(_) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            _ => Err(unsure(&work)),
        };
        let kept = recognized && !absent("old")?;
        if new == self.build {
            // La nouvelle version tourne : elle a démarré, l'ancienne n'est plus utile.
        } else if old == self.build && !kept {
            // L'ancienne n'a jamais quitté sa place : ce que le dossier garde est la nouvelle.
            // Une copie partielle sera refaite par le script. S'il reste une copie complète,
            // la clôturer : seule celle que l'on vient de vérifier dans le cache peut partir.
            if new == target && recognized && absent("new")? && absent("failed")? {
                return Ok(());
            }
        } else {
            return Err(unsure(&work));
        }
        // Le reçu du dossier part en dernier : interrompue, la clôture se refait.
        if recognized {
            let entries = fs::read_dir(&work).map_err(|_| unsure(&work))?;
            for entry in entries {
                let entry = entry.map_err(|_| unsure(&work))?;
                if entry.file_name() == "receipt" {
                    continue;
                }
                let gone = match entry.file_type() {
                    Ok(t) if t.is_dir() => fs::remove_dir_all(entry.path()),
                    _ => fs::remove_file(entry.path()),
                };
                gone.map_err(|_| unsure(&work))?;
            }
            fs::remove_file(&copy).and_then(|()| fs::remove_dir(&work)).map_err(|_| unsure(&work))?;
        }
        fs::remove_file(&receipt).map_err(|_| unsure(&work))?;
        let place = work.display();
        log_line(dir, &tr_format!(
            "previous Inser replacement closed ({old} → {new}): {place}",
            "remplacement précédent d'Inser clos ({old} → {new}) : {place}"
        ));
        Ok(())
    }

    /// Écrit `swap.sh` et prépare sa sortie au journal, sans encore le lancer.
    fn swap_command(&self, dir: &Path, app: &Path, staged: &Path, target: &str, args: &[OsString]) -> Result<Command, String> {
        use std::process::Stdio;
        catalog::write_pointer(dir, SCRIPT, SWAP_SCRIPT)?;
        if fs::metadata(dir.join(LOG)).is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = fs::write(dir.join(LOG), b"");
        }
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(LOG))
            .map_err(|e| format!("{LOG} : {e}"))?;
        let mut command = fresh_swap(dir, std::process::id());
        command
            .arg(app)
            .arg(staged)
            .arg(&self.build)
            .arg(target)
            .arg(dir)
            .arg(EXIT_WAIT.to_string())
            .arg(HEALTHY_WAIT.to_string())
            .args(args)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        detach(&mut command);
        Ok(command)
    }

    fn launch_swap(&self, command: &mut Command) -> Result<(), String> {
        if let Err(e) = command.spawn() {
            self.applying.store(false, Ordering::SeqCst);
            let reason = tr_format!("Could not start replacing Inser: {e}", "le remplacement ne se lance pas : {e}");
            if let Some(dir) = &self.dir {
                log_line(dir, &reason);
            }
            return Err(reason);
        }
        self.report(|s| s.phase = Phase::Installing);
        Ok(())
    }

    /// Le marqueur de démarrage sain : la build de cet inser, une fois sa fenêtre ouverte. Le
    /// script d'un remplacement l'attend avant de retirer l'ancienne version. Rien hors d'un bundle.
    pub fn mark_started(&self) {
        if self.install.provenance != Provenance::Bundle {
            return;
        }
        if let Ok(dir) = self.dir() {
            let _ = catalog::write_pointer(&dir, MARKER, &format!("{}\n", self.build));
        }
    }

    /// À la fermeture d'inser : le téléchargement en cours s'arrête, la préparation de l'heure aussi.
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let (closing, signal) = &*self.wake;
        *lock(closing) = true;
        signal.notify_all();
    }
}

/// Un remplacement précédent inachevé qu'inser ne sait pas clore seul : ce qu'il faut vérifier.
fn unfinished(receipt: &Path, work: &Path) -> String {
    tr_format!(
        "A previous Inser update did not finish ({}). Inser stays open and nothing was moved. Check {}: it may hold a previous version of Inser. Keep what you need, delete {}, then restart to update.",
        "Une mise à jour précédente d'Inser ne s'est pas terminée ({}). Inser reste ouvert et rien n'a été déplacé. Vérifie {} : il peut contenir une ancienne version d'Inser. Garde ce qui t'est utile, supprime {}, puis redémarre pour mettre à jour.",
        receipt.display(),
        work.display(),
        receipt.display()
    )
}

/// Une ligne datée au journal du remplacement ; un journal inaccessible ne bloque rien.
fn log_line(dir: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(dir.join(LOG)) {
        let _ = writeln!(log, "[inser] {line}");
    }
}

/// Suit la mise à jour d'inser : `on_status` reçoit l'état tout de suite, puis à chaque
/// changement (une fenêtre à la fois : la dernière abonnée). Lance le démarrage (une fois).
pub fn app_update_watch(state: &Arc<AppUpdateState>, on_status: crate::Sink<AppUpdateStatus>) {
    *lock(&state.watcher) = Some(Arc::clone(&on_status));
    on_status(state.status());
    state.start();
}

/// « Masquer » le retour arrière (`AppUpdateState::dismiss_rollback`).
pub fn app_update_dismiss_rollback(state: &Arc<AppUpdateState>) -> Result<(), String> {
    state.dismiss_rollback()
}

/// Le canal des versions (le même que celui du harness) : à poser avant `app_update_watch`.
pub fn app_update_set_channel(state: &Arc<AppUpdateState>, channel: Channel) {
    state.set_channel(channel);
}

/// « Rechercher une mise à jour » : relit le catalogue du canal maintenant et prépare une version
/// plus récente (une préparation déjà en cours est attendue). Une build qui n'a pas démarré
/// n'est pas reproposée.
pub async fn app_update_check(state: &Arc<AppUpdateState>) -> Result<AppCheck, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        if state.sources.is_some() {
            state.prepare()?;
            return Ok(match state.status().sources.map_or(0, |s| s.behind) {
                0 => AppCheck::UpToDate,
                count => AppCheck::Commits { count },
            });
        }
        if state.install.provenance != Provenance::Bundle {
            return Ok(AppCheck::Unavailable);
        }
        Ok(match state.prepare()? {
            Some(build) => AppCheck::Ready { build },
            None => {
                let read = state.status();
                if read.phase == Phase::Idle && read.empty_channel == Some(read.channel) {
                    AppCheck::EmptyChannel { channel: read.channel }
                } else if read.phase == Phase::Idle && read.latest.is_some() {
                    AppCheck::UpToDate
                } else {
                    return Err(tr("Channel changed. Check again.", "Canal modifié. Relancez la recherche.").into());
                }
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// La vérification macOS peut prendre plusieurs secondes. La fenêtre peut encore annuler
/// le redémarrage en lâchant ce résultat si des fichiers ont changé entre-temps.
pub struct PreparedRestart {
    state: Arc<AppUpdateState>,
    command: Command,
    consumed: bool,
}

impl PreparedRestart {
    pub fn launch(mut self) -> Result<(), String> {
        self.consumed = true;
        self.state.launch_swap(&mut self.command)
    }
}

impl Drop for PreparedRestart {
    fn drop(&mut self) {
        if !self.consumed {
            self.state.applying.store(false, Ordering::SeqCst);
        }
    }
}

pub async fn app_update_prepare_restart(state: &Arc<AppUpdateState>) -> Result<PreparedRestart, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let (command, _) = state.prepare_swap(&args)?;
        Ok(PreparedRestart { state, command, consumed: false })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// « Redémarrer pour mettre à jour » ([`AppUpdateState::apply`]) : le script attend la fermeture
/// d'inser, que la fenêtre fait ensuite. Les arguments de cet inser sont repris.
pub async fn app_update_apply(state: &Arc<AppUpdateState>) -> Result<String, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        state.apply(&args)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Build de développement : « Mettre à jour (git pull) » ([`AppUpdateState::pull`]), hors du
/// thread de la fenêtre. Rend la phrase du succès.
pub async fn app_update_pull(state: &Arc<AppUpdateState>) -> Result<String, String> {
    let state = Arc::clone(state);
    tokio::task::spawn_blocking(move || state.pull()).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests;
