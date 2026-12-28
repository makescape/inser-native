//! Le moteur réel : un `chrome-headless-shell` fourni explicitement par l'hôte, validé avant
//! tout lancement, lancé sans réseau de contrôle avec un profil vierge propre à l'onglet.
//!
//! L'exécutable ne vient jamais du dépôt, d'une variable d'environnement ou d'un texte de la
//! session : l'hôte passe son chemin à [`engine_from_host`] avec les racines interdites (dépôt,
//! worktrees, dossiers de session).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use super::{Reach, RenderEngine, TabId, UnavailableReason, Viewport};
use crate::i18n::tr;

/// Seul nom d'exécutable accepté.
pub const ENGINE_FILE_NAME: &str = "chrome-headless-shell";
/// Fichier témoin d'un profil créé par inser : sans lui, rien n'est supprimé.
pub const PROFILE_MARKER: &str = ".inser-preview-profile";
const MARKER_PREFIX: &str = "inser-preview v2";

/// Options qui ouvriraient un accès réseau au moteur, désactiveraient ses protections ou
/// importeraient des données : jamais passées.
pub const FORBIDDEN_FLAGS: &[&str] = &[
    "--no-sandbox",
    "--disable-setuid-sandbox",
    "--disable-gpu-sandbox",
    "--single-process",
    "--no-zygote",
    "--disable-web-security",
    "--disable-site-isolation-trials",
    "--allow-running-insecure-content",
    "--ignore-certificate-errors",
    "--remote-debugging-port",
    "--remote-debugging-address",
    "--remote-allow-origins",
    "--load-extension",
    "--proxy-server",
    "--profile-directory",
];

/// Le relais de l'onglet de l'agent : un nom réservé que rien ne résout (RFC 2606).
pub const CLOSED_PROXY: &str = "http://relais.invalid:1";
/// L'option reste interdite avec toute autre valeur ([`FORBIDDEN_FLAGS`]).
pub const CLOSED_PROXY_FLAG: &str = "--proxy-server=";

fn open_profile_file(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

/// Inventorier uniquement les index demandés, sans suivre un lien ni ouvrir les
/// archives de conversations. Une entrée disparue pendant la lecture impose un réessai.
pub fn read_profile_indexes(dir: &Path, is_index: impl Fn(&str) -> bool) -> io::Result<Vec<(String, String)>> {
    use std::io::Read;
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if !meta.is_dir() => return Err(unmanaged()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
        _ => {}
    }
    let mut indexes = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some((key, extension)) = name.to_str().and_then(|n| n.rsplit_once('.')) else { continue };
        if !extension.eq_ignore_ascii_case("json") || !is_index(key) {
            continue;
        }
        if !entry.file_type()?.is_file() {
            return Err(unmanaged());
        }
        let mut file = open_profile_file(&entry.path())?;
        if !file.metadata()?.is_file() {
            return Err(unmanaged());
        }
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        indexes.push((key.to_string(), text));
    }
    Ok(indexes)
}

/// Cette préférence autorise une exécution : refuser une redirection vers un
/// fichier de projet, un tube ou un fichier modifiable par un autre utilisateur.
pub fn read_setting(path: &Path) -> io::Result<Option<String>> {
    read_private(path, 16384)
}

/// Même protection pour le registre des racines, plus grand que le choix du moteur.
pub fn read_private(path: &Path, limit: u64) -> io::Result<Option<String>> {
    use std::io::Read;
    let parent = path.parent().ok_or_else(unmanaged)?;
    match std::fs::symlink_metadata(parent) {
        Ok(meta) if !meta.is_dir() => return Err(unmanaged()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        _ => {}
    }
    let file = match open_profile_file(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(unmanaged());
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY : getuid n'a ni argument ni effet.
        if meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o022 != 0 || meta.nlink() != 1 {
            return Err(unmanaged());
        }
    }
    let mut text = String::new();
    file.take(limit.saturating_add(1)).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(unmanaged());
    }
    Ok(Some(text))
}

/// Un exécutable validé. Il n'est construit que par [`TrustedExecutable::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedExecutable {
    path: PathBuf,
    selection: EngineSelection,
    device: u64,
}

/// L'identité conservée avec le choix explicite. La relire ne confère aucune confiance.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineSelection {
    path: PathBuf,
    canonical: PathBuf,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    size: u64,
}

impl EngineSelection {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn validate(&self, roots: &[PathBuf]) -> Result<TrustedExecutable, UnavailableReason> {
        let exe = TrustedExecutable::validate(&self.path, roots)?;
        if exe.selection != *self {
            return Err(refused(tr(
                "the file changed. Select it again in Settings › Agents or restart with --preview-engine",
                "le fichier a changé. Sélectionne-le à nouveau dans Réglages › Agents ou relance avec --preview-engine",
            )));
        }
        Ok(exe)
    }
}

fn refused(reason: &str) -> UnavailableReason {
    UnavailableReason::NotTrusted(reason.to_string())
}

impl TrustedExecutable {
    pub fn selection(&self) -> EngineSelection {
        self.selection.clone()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Dernier contrôle dans le fils juste avant exec. Aucun verrou ni allocation.
    #[cfg(target_os = "macos")]
    pub(super) fn check_before_exec(&self, path: &std::ffi::CStr) -> io::Result<()> {
        let mut stat = std::mem::MaybeUninit::uninit();
        // SAFETY : chemin terminé par NUL, structure initialisée si lstat réussit.
        let stat = unsafe {
            if libc::lstat(path.as_ptr(), stat.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            stat.assume_init()
        };
        if stat.st_dev as u64 != self.device || stat.st_ino != self.selection.inode
            || stat.st_mode & libc::S_IFMT != libc::S_IFREG
            || stat.st_size as u64 != self.selection.size
            || (stat.st_mtime, stat.st_mtime_nsec) != self.selection.modified
            || (stat.st_ctime, stat.st_ctime_nsec) != self.selection.changed
        {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        Ok(())
    }

    /// Chemin absolu d'un fichier ordinaire nommé `chrome-headless-shell`, exécutable,
    /// appartenant à l'utilisateur ou à root, non modifiable par d'autres, hors des racines
    /// interdites. Rien n'est exécuté.
    #[cfg(target_os = "macos")]
    pub fn validate(path: &Path, forbidden_roots: &[PathBuf]) -> Result<Self, UnavailableReason> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if !path.is_absolute() || path.to_str().is_none_or(|p| p.chars().any(char::is_control)) {
            return Err(refused(tr("the path must be absolute", "le chemin doit être absolu")));
        }
        let real = std::fs::canonicalize(path).map_err(|_| refused(tr("the file cannot be found", "le fichier est introuvable")))?;
        if real.file_name().and_then(|n| n.to_str()) != Some(ENGINE_FILE_NAME) || path.file_name() != real.file_name() {
            return Err(refused(tr("only chrome-headless-shell is accepted", "seul chrome-headless-shell est accepté")));
        }
        let meta = std::fs::metadata(&real).map_err(|_| refused(tr("the file cannot be read", "le fichier est illisible")))?;
        let mode = meta.permissions().mode();
        if !meta.is_file() || mode & 0o111 == 0 {
            return Err(refused(tr("the file is not executable", "le fichier n’est pas exécutable")));
        }
        if meta.nlink() != 1 {
            return Err(refused(tr("choose a file without hard links", "choisis un fichier sans lien physique")));
        }
        if mode & 0o022 != 0 {
            return Err(refused(tr("other users can modify the file", "d’autres utilisateurs peuvent modifier le fichier")));
        }
        // SAFETY : getuid n'a ni argument ni effet.
        let me = unsafe { libc::getuid() };
        if meta.uid() != me && meta.uid() != 0 {
            return Err(refused(tr("the file belongs to another user", "le fichier appartient à un autre utilisateur")));
        }
        let parent = real.parent().and_then(|p| std::fs::metadata(p).ok());
        if parent.is_none_or(|p| p.permissions().mode() & 0o002 != 0) {
            return Err(refused(tr("its folder can be modified by anyone", "son dossier est modifiable par tous")));
        }
        // Les alias du volume (casse, normalisation Unicode) désignent le même dossier.
        let uncertain = || refused(tr("cannot verify the project and session folders", "impossible de vérifier les dossiers de projet et de session"));
        let ancestors = real.ancestors().skip(1).chain(path.ancestors().skip(1)).map(|p| {
            std::fs::metadata(p).map(|m| (m.dev(), m.ino())).map_err(|_| uncertain())
        }).collect::<Result<Vec<_>, _>>()?;
        for root in forbidden_roots {
            if !root.is_absolute() {
                return Err(uncertain());
            }
            let root = match std::fs::canonicalize(root) {
                Ok(root) => root,
                // Un ancien projet supprimé ne contient pas le fichier existant. Revoir
                // cette racine aussi à chaque lancement, au cas où elle serait recréée.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !real.starts_with(root) => continue,
                Err(_) => return Err(uncertain()),
            };
            let folder = std::fs::metadata(&root).map_err(|_| uncertain())?;
            if real.starts_with(&root) || path.starts_with(&root) || ancestors.contains(&(folder.dev(), folder.ino())) {
                return Err(refused(tr("the engine cannot come from a project or session folder", "le moteur ne peut pas venir d’un dossier de projet ou de session")));
            }
        }
        let selection = EngineSelection {
            path: path.into(), canonical: real.clone(), inode: meta.ino(),
            modified: (meta.mtime(), meta.mtime_nsec()), changed: (meta.ctime(), meta.ctime_nsec()), size: meta.len(),
        };
        Ok(Self { path: real, selection, device: meta.dev() })
    }

    #[cfg(not(target_os = "macos"))]
    pub fn validate(_path: &Path, _forbidden_roots: &[PathBuf]) -> Result<Self, UnavailableReason> {
        Err(UnavailableReason::UnsupportedPlatform)
    }
}

/// Répertoire du lancement, conservé même si le dossier courant change ensuite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchDirectory(Result<PathBuf, UnavailableReason>);

impl LaunchDirectory {
    pub fn capture() -> Self {
        Self(std::env::current_dir().map_err(|_| refused(tr(
            "cannot identify the launch folder", "impossible de déterminer le dossier de lancement",
        ))))
    }

    /// Une racine relative d'espace de travail doit encore pouvoir être résolue.
    /// Ne pas lui appliquer la tolérance des anciens projets absolus supprimés.
    pub fn workspace_root(&self, path: &Path) -> Result<PathBuf, UnavailableReason> {
        if path.is_absolute() {
            return Ok(path.into());
        }
        let root = self.0.as_ref().map_err(Clone::clone)?.join(path);
        let unresolved = |_| refused(tr(
            "cannot resolve the workspace folder from the launch folder",
            "impossible de résoudre le dossier de travail depuis le dossier de lancement",
        ));
        let root = std::fs::canonicalize(root).map_err(unresolved)?;
        let meta = std::fs::metadata(&root).map_err(unresolved)?;
        if path.as_os_str().is_empty() || !meta.is_dir() {
            return Err(refused(tr("invalid workspace folder", "dossier de travail invalide")));
        }
        Ok(root)
    }
}

type Check = dyn Fn(Option<&EngineSelection>) -> Result<TrustedExecutable, UnavailableReason> + Send + Sync;

/// La coquille remplace le contrôle, jamais l'hôte ni ses onglets. Un changement
/// pendant la lecture du disque invalide cette lecture avant le lancement.
#[derive(Clone)]
pub struct EngineSource(Arc<RwLock<Arc<Check>>>);

impl EngineSource {
    pub fn new(check: impl Fn() -> Result<TrustedExecutable, UnavailableReason> + Send + Sync + 'static) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(move |_| check()))))
    }

    pub fn replace(&self, check: impl Fn() -> Result<TrustedExecutable, UnavailableReason> + Send + Sync + 'static) {
        self.replace_for_process(move |_| check());
    }

    /// Un processus vivant garde son choix de lancement, jamais ses anciennes racines.
    pub fn replace_for_process(&self, check: impl Fn(Option<&EngineSelection>) -> Result<TrustedExecutable, UnavailableReason> + Send + Sync + 'static) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(check);
    }

    pub fn check(&self) -> Result<(), UnavailableReason> {
        self.checked(|_| ())
    }

    pub(super) fn checked<T>(&self, use_exe: impl FnOnce(&TrustedExecutable) -> T) -> Result<T, UnavailableReason> {
        self.checked_for(None, use_exe)
    }

    pub(super) fn checked_for<T>(&self, running: Option<&TrustedExecutable>, use_exe: impl FnOnce(&TrustedExecutable) -> T) -> Result<T, UnavailableReason> {
        let changed = || refused(tr("the settings changed. Try again", "les réglages ont changé. Réessaie"));
        let check = self.0.read().map_err(|_| changed())?.clone();
        let exe = check(running.map(|e| &e.selection))?;
        if running.is_some_and(|expected| expected != &exe) {
            return Err(refused(tr("cannot verify the running engine", "impossible de vérifier le moteur actif")));
        }
        let current = self.0.read().map_err(|_| changed())?;
        if !Arc::ptr_eq(&current, &check) {
            return Err(changed());
        }
        Ok(use_exe(&exe))
    }

    pub fn engine(self) -> Result<Arc<dyn RenderEngine>, UnavailableReason> {
        #[cfg(target_os = "macos")]
        return Ok(Arc::new(super::chrome::ChromeEngine::new(self)));
        #[cfg(not(target_os = "macos"))]
        Err(UnavailableReason::UnsupportedPlatform)
    }
}

/// Le moteur choisi par l'hôte, ou la raison du repli externe.
pub fn engine_from_host(path: Option<&Path>, forbidden_roots: &[PathBuf]) -> Result<Arc<dyn RenderEngine>, UnavailableReason> {
    let Some(path) = path else { return Err(UnavailableReason::NotProvided) };
    let choice = TrustedExecutable::validate(path, forbidden_roots)?.selection();
    let roots = forbidden_roots.to_vec();
    EngineSource::new(move || choice.validate(&roots)).engine()
}

/// Ce qui sera lancé : programme, arguments et environnement complet (aucun hérité).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub current_dir: PathBuf,
}

/// DEV-INS-323 : le moteur ne sait résoudre que ce Mac. La règle vaut pour tout le processus :
/// images, `fetch`, WebSocket, workers, nouvelles fenêtres et adresses numériques comprises. WebRTC
/// a son propre chemin UDP, fermé à part. L'hôte vient d'un lien vérifié, en boucle locale.
///
/// DEV-INS-307 : pour l'onglet de l'agent, tout passe en plus par un relais qui n'existe pas, sauf
/// les serveurs du fil. Son nom n'est résolu par personne : aucun programme ne peut prendre sa place.
/// `<-loopback>` retire l'exception que le moteur accorde d'office à la boucle locale.
fn reach_args(reach: &Reach) -> Vec<String> {
    let (host, ports) = match reach {
        Reach::Anywhere => return vec![],
        Reach::Local(host) => (host, None),
        Reach::Servers(host, ports) => (host, Some(ports)),
    };
    let mut args = Vec::new();
    if let Some(ports) = ports {
        let mut bypass = "<-loopback>".to_string();
        let known = ["localhost", "*.localhost", "127.0.0.1", "[::1]"];
        for host in known.into_iter().chain((!known.contains(&host.as_str())).then_some(host.as_str())) {
            for port in ports {
                bypass.push_str(&format!(";{host}:{port}"));
            }
        }
        args.push(format!("{CLOSED_PROXY_FLAG}{CLOSED_PROXY}"));
        args.push(format!("--proxy-bypass-list={bypass}"));
    }
    let mut rules = "MAP * ~NOTFOUND".to_string();
    // Le moteur compare une adresse IPv6 sans ses crochets.
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let known = ["localhost", "*.localhost", "127.0.0.1", "::1"];
    for host in known.into_iter().chain((!known.contains(&host)).then_some(host)) {
        rules.push_str(&format!(" , EXCLUDE {host}"));
    }
    args.extend([format!("--host-resolver-rules={rules}"), "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into()]);
    args
}

pub fn launch_plan(exe: &TrustedExecutable, profile: &Path, viewport: Viewport, reach: &Reach) -> LaunchPlan {
    let mut args = vec![
        // Transport sur les descripteurs 3 et 4 hérités : aucun port, aucun autre client.
        "--remote-debugging-pipe".to_string(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--disable-default-apps".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--disable-breakpad".into(),
        "--mute-audio".into(),
        // Ni trousseau du Mac ni gestionnaire de mots de passe de l'utilisateur.
        "--use-mock-keychain".into(),
        "--password-store=basic".into(),
        "--deny-permission-prompts".into(),
        format!("--window-size={},{}", viewport.width, viewport.height),
    ];
    args.extend(reach_args(reach));
    args.push("about:blank".into());
    let env = vec![
        ("HOME".to_string(), profile.display().to_string()),
        ("TMPDIR".to_string(), profile.join("tmp").display().to_string()),
        ("PATH".to_string(), "/usr/bin:/bin".to_string()),
    ];
    LaunchPlan { program: exe.path.clone(), args, env, current_dir: profile.to_path_buf() }
}

fn session_folder(session: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, session.as_bytes());
    format!("s-{}", &data_encoding::HEXLOWER.encode(digest.as_ref())[..24])
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn unmanaged() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "not a managed preview profile")
}

fn require_directory(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || !std::fs::symlink_metadata(path)?.is_dir() {
        return Err(unmanaged());
    }
    Ok(())
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match private_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            #[cfg(test)]
            between(Step::SessionFound, path);
            require_directory(path)
        }
        Err(e) => Err(e),
    }
}

/// Le contrôle de la base gérée, rejoué avant chaque essai : parent créé au besoin, base créée
/// privée ou, si elle existe, refusée si ce n'est pas un dossier (lien, fichier).
fn ensure_base(base: &Path) -> io::Result<()> {
    std::fs::create_dir_all(base.parent().ok_or_else(unmanaged)?)?;
    ensure_private_dir(base)
}

/// Essais de création d'un profil, le premier compris, quand le dossier de sa session disparaît.
const SESSION_ATTEMPTS: usize = 4;

/// Le dossier de session retiré à l'instant par la fermeture du dernier onglet de la session
/// (`remove_if_idle`) : introuvable (`ENOENT`), ou `EINVAL` quand, sous macOS, le retrait croise
/// la création. Seules ces erreurs du système ; ni un refus de droits, ni un disque plein, ni un
/// lien ou un fichier à la place du dossier (refusés par `require_directory`).
fn session_vanished(error: &io::Error) -> bool {
    error.raw_os_error().is_some() && matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidInput)
}

#[cfg(test)]
#[path = "tests_launch_race.rs"]
mod race_tests;

/// Profil vierge réservé jusqu'à la fermeture du processus. Le verrou est
/// conservé par le pilote, y compris si l'onglet n'est plus au premier plan.
pub(super) fn leased_profile(base: &Path, session: &str, tab: TabId) -> io::Result<(PathBuf, std::fs::File)> {
    use std::io::Write;
    if !base.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "profile base must be absolute"));
    }
    let folder = session_folder(session);
    let session_dir = base.join(&folder);
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = format!("t{}-{}-{nonce:x}", tab.0, std::process::id());
    let profile = session_dir.join(&name);
    // La fermeture du dernier onglet de la session, dans cette instance ou une autre, retire le
    // dossier de session vide : s'il disparaît avant que le témoin n'y soit, tout est refait,
    // contrôles compris, un nombre borné de fois. La base est contrôlée de nouveau avant chaque
    // essai : un essai ne part jamais d'une base devenue lien ou fichier depuis l'essai précédent,
    // et son refus arrête l'ouverture sans nouvel essai.
    let mut attempt = 1;
    let mut marker = loop {
        ensure_base(base)?;
        let created = ensure_private_dir(&session_dir)
            .and_then(|()| {
                #[cfg(test)]
                between(Step::SessionReady, &session_dir);
                private_dir(&profile)
            })
            .and_then(|()| {
                #[cfg(test)]
                between(Step::ProfileReady, &profile);
                std::fs::File::create_new(profile.join(PROFILE_MARKER)).inspect_err(|_| {
                    // Ce dossier vient d'être créé ici, vide, sous ce nom propre à l'onglet.
                    let _ = std::fs::remove_dir_all(&profile);
                })
            });
        match created {
            Ok(marker) => break marker,
            Err(error) if attempt < SESSION_ATTEMPTS && session_vanished(&error) => attempt += 1,
            Err(error) => return Err(error),
        }
    };
    let mut create = || -> io::Result<()> {
        marker.try_lock()?;
        private_dir(&profile.join("tmp"))?;
        writeln!(marker, "{MARKER_PREFIX} {folder} {name}")
    };
    match create() {
        Ok(()) => Ok((profile, marker)),
        Err(error) => {
            // Le processus n'a pas démarré. Ce dossier vient d'être créé ici.
            drop(marker);
            let _ = std::fs::remove_dir_all(&profile);
            Err(error)
        }
    }
}

/// Les fenêtres où la fermeture du dernier onglet d'une session peut retirer son dossier
/// pendant l'ouverture d'un autre onglet : les tests y placent ce retrait.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Le dossier (base ou session) existait déjà, pas encore vérifié.
    SessionFound,
    /// Le dossier de session est prêt, le profil pas encore créé.
    SessionReady,
    /// Le profil est créé, son témoin pas encore.
    ProfileReady,
}

#[cfg(test)]
type Hook = Box<dyn FnMut(Step, &Path)>;

#[cfg(test)]
thread_local! {
    static BETWEEN: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
}

/// Crochet de test propre au fil appelant ; rendu à la fin de `run`.
#[cfg(test)]
fn with_hook<T>(hook: impl FnMut(Step, &Path) + 'static, run: impl FnOnce() -> T) -> T {
    BETWEEN.with_borrow_mut(|h| *h = Some(Box::new(hook)));
    let out = run();
    BETWEEN.with_borrow_mut(|h| *h = None);
    out
}

#[cfg(test)]
fn between(step: Step, path: &Path) {
    BETWEEN.with_borrow_mut(|h| if let Some(h) = h { h(step, path) });
}

#[cfg(test)]
pub(super) fn create_profile(base: &Path, session: &str, tab: TabId) -> io::Result<PathBuf> {
    Ok(leased_profile(base, session, tab)?.0)
}

fn session_name(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    let hash = name.strip_prefix("s-")?;
    (hash.len() == 24 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then_some(name)
}

/// Ne libérer qu'un profil du bon onglet. Le témoin est attaché à son nom
/// complet et à sa session, même si deux onglets appartiennent au même fil.
fn remove_if_idle(base: &Path, profile: &Path, age: std::time::Duration) -> io::Result<()> {
    use std::io::Read;
    let session = profile.parent().ok_or_else(unmanaged)?;
    if session.parent() != Some(base) {
        return Err(unmanaged());
    }
    for path in [base, session, profile] {
        require_directory(path)?;
    }
    let folder = session_name(session).ok_or_else(unmanaged)?;
    let name = profile.file_name().and_then(|n| n.to_str()).ok_or_else(unmanaged)?;
    let mut parts = name.strip_prefix('t').ok_or_else(unmanaged)?.split('-');
    if parts.next().and_then(|n| n.parse::<u64>().ok()).is_none()
        || parts.next().and_then(|n| n.parse::<u32>().ok()).is_none()
        || parts.next().and_then(|n| u128::from_str_radix(n, 16).ok()).is_none()
        || parts.next().is_some() {
        return Err(unmanaged());
    }
    let path = profile.join(PROFILE_MARKER);
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() > 200 {
        return Err(unmanaged());
    }
    let marker = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    marker.try_lock()?;
    // Rendu explicitement en sortant, retiré ou non (US50, `crate::file_lock`).
    let marker = crate::file_lock::Locked::held(marker);
    let mut contents = String::new();
    (&*marker).take(201).read_to_string(&mut contents)?;
    if contents != format!("{MARKER_PREFIX} {folder} {name}\n") {
        return Err(unmanaged());
    }
    if !age.is_zero() && marker.metadata()?.modified()?.elapsed().map_or(true, |elapsed| elapsed < age) {
        return Ok(());
    }
    std::fs::remove_dir_all(profile)?;
    // Un dossier non vide appartient encore à un autre onglet.
    let _ = std::fs::remove_dir(session);
    Ok(())
}

/// Attente bornée de la libération du témoin, à la fermeture d'un onglet.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Fermeture d'un onglet, son verrou tout juste rendu. Un enfant lancé au même moment par `fork`
/// dans un autre fil (autre moteur, terminal) garde une copie de ce verrou jusqu'à son `exec` :
/// seul ce refus est attendu, borné. Un profil encore réservé au-delà n'est jamais retiré.
pub(super) fn remove_profile(base: &Path, profile: &Path) -> io::Result<()> {
    let deadline = std::time::Instant::now() + RELEASE_WAIT;
    loop {
        match remove_if_idle(base, profile, std::time::Duration::ZERO) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// Reprise après interruption. Ne pas suivre de lien, ni modifier un dossier
/// non reconnu, récemment ouvert ou encore réservé par une autre instance.
pub(super) fn reap(base: &Path, age: std::time::Duration) {
    if require_directory(base).is_err() {
        return;
    }
    let Ok(sessions) = std::fs::read_dir(base) else { return };
    for dir in sessions.flatten() {
        let session = dir.path();
        if session_name(&session).is_none() || require_directory(&session).is_err() {
            continue;
        }
        let Ok(tabs) = std::fs::read_dir(&session) else { continue };
        for tab in tabs.flatten() {
            // Un verrou tenu, un fichier étranger ou un retrait concurrent
            // laissent le démarrage de l'hôte se poursuivre.
            let _ = remove_if_idle(base, &tab.path(), age);
        }
    }
}
