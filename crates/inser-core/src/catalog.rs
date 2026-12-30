//! Ce que partagent les deux catalogues signés d'inser : celui du harness (`harness::package`,
//! dépôt `makescape/termorcharness-releases`) et celui d'inser lui-même (`app_update`, R2).
//!
//! Un catalogue est une chaîne JSON signée en Ed25519 (`{"catalog", "signature"}`), la même clé
//! pour les deux ([`PUBLIC_KEYS`]), deux canaux ([`Channel`]), un fichier chacun. Seul le harness
//! historique utilise le repli GitHub ([`fetch_catalog`]). Le téléchargement
//! passe par le curl du système ([`Curl`], HTTPS seulement, progression réelle lue à la taille
//! du fichier écrit, 404 reconnu) ; une archive se vérifie (taille, SHA-256 du catalogue signé)
//! puis s'extrait depuis le même handle, sans lien ni chemin qui sorte du dossier. Une préparation
//! à la fois ([`UpdateCheck`]), une publication à la fois entre processus ([`InstallLock`]).
use crate::i18n::tr;
use crate::tr_format;
use ring::digest::{Context, SHA256};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};

/// Clés publiques Ed25519 des catalogues (hex) : la clé de release générée sous Windows, puis
/// l'ancienne (MacBook), pendant la rotation. Elles signent le harness et inser.
pub(crate) const PUBLIC_KEYS: &[&str] = &[
    "387bcd0b3cbf0c15d24f96c74dfb3813a14caeadf98558618677c68798c3a6ab",
    "0af18e570e88f58132ac29126159c614d756224d580220b6c20473a7762ee9d4",
];
/// La cible de cette machine, nommée comme dans les catalogues (le triplet Rust). Une machine
/// sans cible connue ne trouve aucune version : l'app le dit.
pub const TARGET: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "aarch64-apple-darwin"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "x86_64-apple-darwin"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "x86_64-unknown-linux-gnu"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "aarch64-unknown-linux-gnu"
} else if cfg!(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")) {
    "x86_64-pc-windows-msvc"
} else {
    "unsupported"
};
/// Un téléchargement arrêté parce qu'inser se ferme.
pub(crate) fn stopped() -> &'static str {
    tr("Download interrupted because Inser is closing", "téléchargement interrompu : Inser se ferme")
}


/// Le canal des versions : Stable (par défaut) ou Dernière, chacun son catalogue signé. Le même
/// réglage gouverne le harness et inser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Latest,
}

/// Une version d'un catalogue, telle que la fenêtre la montre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub build: String,
    /// Les sujets des commits depuis la version précédente, du plus récent au plus ancien.
    #[serde(default)]
    pub notes: Vec<String>,
    /// RFC 3339, quand le catalogue la donne.
    #[serde(default)]
    pub published_at: Option<String>,
}

impl ReleaseInfo {
    /// Une version du catalogue : les notes vides retirées.
    pub(crate) fn new(version: &str, build: &str, notes: &[String], published_at: Option<&str>) -> Self {
        Self {
            version: version.to_owned(),
            build: build.to_owned(),
            notes: notes.iter().map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect(),
            published_at: published_at.map(str::to_owned),
        }
    }

    /// Une build sans entrée au catalogue (installée par un inser d'avant) : ni notes ni date.
    pub(crate) fn bare(build: &str) -> Self {
        Self::new(build.split('+').next().unwrap_or(build), build, &[], None)
    }
}

/// Où en est la préparation d'une mise à jour.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Phase {
    /// Rien en cours ni à proposer.
    #[default]
    Idle,
    /// Lecture du catalogue du canal.
    Checking,
    /// Téléchargement de l'archive : octets reçus, sur la taille du catalogue.
    Downloading { received: u64, total: u64 },
    /// Archive reçue : SHA-256, extraction, vérification de ce qu'elle contient.
    Verifying,
    /// Prête : prise au prochain démarrage (`release`).
    Ready,
    /// La préparation n'a pas abouti.
    Failed { reason: String },
    /// Le redémarrage sur la nouvelle version est lancé.
    Installing,
}

/// Le dernier retour à la version précédente : celle qui n'a pas démarré, celle reprise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rollback {
    pub failed: String,
    pub restored: String,
    pub reason: String,
    /// La fin du journal de la version qui n'a pas démarré.
    #[serde(default)]
    pub tail: Option<String>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ce qu'une préparation a donné : la build prête, `None` sans nouveauté, ou pourquoi elle n'a
/// pas abouti.
pub(crate) type Checked = Result<Option<String>, String>;

/// Une préparation à la fois : un appel pendant qu'une autre tourne (celle du démarrage, un
/// second clic) attend sa fin et reprend son résultat, sans relire le catalogue.
#[derive(Default)]
pub(crate) struct UpdateCheck {
    flight: Mutex<Flight>,
    done: Condvar,
}

#[derive(Default)]
struct Flight {
    running: bool,
    /// Les vérifications finies : celui qui attend reconnaît la fin de celle qu'il a trouvée.
    round: u64,
    last: Option<Checked>,
}

impl UpdateCheck {
    pub(crate) fn run(&self, check: impl FnOnce() -> Checked) -> Checked {
        let mut flight = lock(&self.flight);
        if flight.running {
            let round = flight.round;
            let flight = self
                .done
                .wait_while(flight, |f| f.round == round)
                .unwrap_or_else(|p| p.into_inner());
            return flight
                .last
                .clone()
                .unwrap_or_else(|| Err(tr("Check interrupted", "vérification interrompue").into()));
        }
        flight.running = true;
        drop(flight);
        // Une vérification qui panique ne laisse pas `running` levé : les suivantes attendraient.
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
            .unwrap_or_else(|_| Err(tr("The update check was interrupted", "la recherche de mise à jour s'est interrompue").into()));
        let mut flight = lock(&self.flight);
        flight.running = false;
        flight.round += 1;
        flight.last = Some(checked.clone());
        drop(flight);
        self.done.notify_all();
        checked
    }
}

pub(crate) fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

pub(crate) fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("{} : {e}", path.display()))?;
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    Ok(context
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Empreinte hexadécimale d’un contenu déjà lu.
pub fn sha256_of_bytes(bytes: &[u8]) -> String {
    ring::digest::digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `x.y.z` en nombres ; `None` pour toute autre forme (pré-version, build).
pub(crate) fn numeric(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|p| p.parse::<u64>().ok());
    let triple = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(triple)
}

/// `candidate` est d'une version strictement plus récente que `than` (le `+build` ignoré).
pub(crate) fn newer(candidate: &str, than: &str) -> bool {
    let version = |build: &str| numeric(build.split('+').next().unwrap_or(build));
    matches!((version(candidate), version(than)), (Some(a), Some(b)) if a > b)
}

/// Une build de catalogue : `version+` puis sept chiffres hexadécimaux (le commit court).
pub(crate) fn catalog_build(version: &str, build: &str) -> bool {
    numeric(version).is_some()
        && build.split_once('+').is_some_and(|(number, revision)| {
            number == version && revision.len() == 7 && revision.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// Un chemin relatif et sans détour (`..`, racine, lecteur, flux NTFS `:`) : il reste dans `dir`.
/// Écrit avec `/` : un `\` est refusé partout, il n'a pas le même sens d'une machine à l'autre
/// (séparateur sous Windows, caractère d'un nom ailleurs).
pub(crate) fn beneath(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if relative.is_empty()
        || relative.contains(':')
        || relative.contains('\\')
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(tr_format!("Path rejected in package: {relative}", "chemin refusé dans le paquet : {relative}"));
    }
    Ok(dir.join(path))
}

/// Aucun lien (lien symbolique, jonction) entre `dir` et `path` : un fichier vérifié est bien
/// celui du dossier, pas celui qu'un lien posé après coup désigne.
pub(crate) fn without_links(dir: &Path, path: &Path) -> Result<(), String> {
    let mut at = path;
    while at != dir {
        let linked = fs::symlink_metadata(at)
            .map_err(|e| format!("{} : {e}", at.display()))?
            .file_type()
            .is_symlink();
        if linked {
            return Err(tr_format!("Link rejected in package: {}", "lien refusé dans le paquet : {}", at.display()));
        }
        at = at.parent().ok_or(tr("Path outside the package", "chemin hors du paquet"))?;
    }
    Ok(())
}

/// Le curl du système, par son chemin complet (jamais celui du `PATH`) : `curl.exe` est livré
/// avec Windows 10 et 11, `/usr/bin/curl` avec macOS et les distributions Linux courantes.
pub(crate) fn system_curl() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let (path, missing) = (
        std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32").join("curl.exe")),
        tr("curl.exe not found in System32", "curl.exe introuvable dans System32"),
    );
    #[cfg(not(windows))]
    let (path, missing) = (Some(PathBuf::from("/usr/bin/curl")), tr("curl not found (/usr/bin/curl)", "curl introuvable (/usr/bin/curl)"));
    path.filter(|path| path.is_file()).ok_or_else(|| missing.to_owned())
}

/// Un téléchargement qui n'a pas abouti.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FetchError {
    /// Le serveur a répondu 404 : le fichier n'existe pas (un canal sans catalogue publié).
    Missing(String),
    /// Tout le reste : DNS, TLS, délai, autre code HTTP (5xx…), taille, arrêt.
    Failed(String),
}

impl From<FetchError> for String {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Missing(reason) | FetchError::Failed(reason) => reason,
        }
    }
}

/// Ce qui va chercher un fichier : le curl du système ([`Curl`]), ou un faux dans les tests.
pub(crate) trait Fetch: Send + Sync {
    /// `url` dans `output`, au plus `limit` octets, en `seconds` au plus. `progress` reçoit les
    /// octets déjà écrits, plusieurs fois pendant le transfert, et rend `false` pour l'arrêter.
    /// Un échec ne laisse pas `output` derrière lui.
    fn fetch(
        &self,
        url: &str,
        output: &Path,
        limit: u64,
        seconds: u32,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), FetchError>;
}

/// D'où viennent les catalogues : qui les télécharge, et les clés qui les signent.
pub(crate) struct Source {
    pub fetch: Box<dyn Fetch>,
    pub keys: Vec<String>,
}

impl Source {
    /// La seule porte vers le réseau : les règles d'une organisation peuvent la fermer.
    pub(crate) fn get(&self, url: &str, output: &Path, limit: u64, seconds: u32, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), FetchError> {
        crate::policy::updates().map_err(FetchError::Failed)?;
        self.fetch.fetch(url, output, limit, seconds, progress)
    }
}

impl Default for Source {
    fn default() -> Self {
        Self { fetch: Box::new(Curl), keys: PUBLIC_KEYS.iter().map(|k| (*k).to_owned()).collect() }
    }
}

/// Le curl du système, en HTTPS seulement : pas de pile TLS de plus dans inser. L'avancement
/// se lit à la taille du fichier que curl écrit ; le code HTTP de la dernière réponse (après
/// redirections) arrive sur sa sortie standard (`--write-out`), pour reconnaître un 404.
struct Curl;

// Une réponse temporisée diffère aussi un clic manuel ou la recherche en arrière-plan
// de la même archive. Aucune attente bloquante ni relance automatique.
static DELAYS: Mutex<Vec<(String, SystemTime)>> = Mutex::new(Vec::new());

fn delay_response(delays: &mut Vec<(String, SystemTime)>, url: &str, code: &str, value: &str, now: SystemTime) {
    if !matches!(code, "403" | "429" | "503") {
        return;
    }
    let deadline = if let Ok(seconds) = value.parse::<u64>() {
        now.checked_add(Duration::from_secs(seconds))
    } else {
        chrono::DateTime::parse_from_rfc2822(value).ok().map(SystemTime::from)
    };
    let Some(until) = deadline.filter(|t| *t > now) else { return };
    if let Some((_, previous)) = delays.iter_mut().find(|(u, _)| u == url) {
        *previous = (*previous).max(until);
    } else {
        delays.push((url.to_owned(), until));
    }
}

/// Ce qu'un report vise : la limite de l'API GitHub vaut pour toutes ses adresses (une adresse
/// IP, 60 requêtes par heure sans jeton), celle d'un autre serveur pour cette adresse seule.
fn delay_key(url: &str) -> &str {
    if url.starts_with(GITHUB_API) {
        GITHUB_API
    } else {
        url
    }
}

/// Le délai demandé par une réponse refusée : `Retry-After`, sinon, quand l'API GitHub dit sa
/// limite épuisée (`x-ratelimit-remaining: 0`), les secondes jusqu'à `x-ratelimit-reset` (heure
/// Unix). Vide si la réponse ne demande rien.
fn requested_pause(retry_after: &str, remaining: &str, reset: &str, now: SystemTime) -> String {
    if !retry_after.is_empty() {
        return retry_after.to_owned();
    }
    let now = now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match (remaining, reset.parse::<u64>()) {
        ("0", Ok(reset)) if reset > now => (reset - now).to_string(),
        _ => String::new(),
    }
}

fn waiting(delays: &mut Vec<(String, SystemTime)>, url: &str, now: SystemTime) -> Option<String> {
    delays.retain(|(_, until)| *until > now);
    let (_, until) = delays.iter().find(|(u, _)| u == url)?;
    let remaining = until.duration_since(now).ok()?;
    let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
    Some(tr_format!("The server asks to wait {seconds} s before trying again.", "Le serveur demande d’attendre {seconds} s avant de réessayer."))
}

impl Fetch for Curl {
    fn fetch(
        &self,
        url: &str,
        output: &Path,
        limit: u64,
        seconds: u32,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), FetchError> {
        let key = delay_key(url);
        if let Some(message) = waiting(&mut DELAYS.lock().unwrap_or_else(|e| e.into_inner()), key, SystemTime::now()) {
            return Err(FetchError::Failed(message));
        }
        let mut command = Command::new(system_curl().map_err(FetchError::Failed)?);
        command
            .args([
                "--disable",
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
            ])
            .args([
                "--proto-redir",
                "=https",
                "--max-filesize",
                &limit.to_string(),
            ])
            .args([
                "--max-time",
                &seconds.to_string(),
                "--write-out",
                "%{http_code}\n%header{retry-after}\n%header{x-ratelimit-remaining}\n%header{x-ratelimit-reset}",
            ]);
        for header in request_headers(url) {
            command.arg("--header").arg(header);
        }
        command
            .arg("--output")
            .arg(output)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn().map_err(|e| FetchError::Failed(tr_format!("curl: {e}", "curl : {e}")))?;
        // Les en-têtes HTTP peuvent être longs. Lire dès le départ pour ne pas
        // bloquer curl, sans garder le contenu d'un en-tête arbitraire.
        let report = child.stdout.take().map(|mut pipe| std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.by_ref().take(512).read_to_end(&mut bytes)?;
            let extra = std::io::copy(&mut pipe, &mut std::io::sink())?;
            if extra != 0 {
                bytes.truncate(3);
            }
            Ok::<_, std::io::Error>(String::from_utf8_lossy(&bytes).into_owned())
        }));
        let stop = |child: &mut std::process::Child, error: String| {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(output);
            Err(FetchError::Failed(error))
        };
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => return stop(&mut child, tr_format!("curl: {e}", "curl : {e}")),
            }
            if !progress(fs::metadata(output).map_or(0, |m| m.len())) {
                return stop(&mut child, stopped().to_owned());
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        };
        let mut errors = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut errors);
        }
        let report = report.and_then(|reader| reader.join().ok()).and_then(Result::ok);
        if !status.success() {
            let _ = fs::remove_file(output);
            let mut lines = report.as_deref().unwrap_or_default().lines();
            let code = lines.next().unwrap_or("000").trim();
            let retry_after = lines.next().unwrap_or_default().trim();
            let remaining = lines.next().unwrap_or_default().trim();
            let reset = lines.next().unwrap_or_default().trim();
            let mut delays = DELAYS.lock().unwrap_or_else(|e| e.into_inner());
            let now = SystemTime::now();
            let pause = requested_pause(retry_after, remaining, reset, now);
            delay_response(&mut delays, key, code, &pause, now);
            let refusal = refusal(url, code, errors.trim());
            if let Some(wait) = waiting(&mut delays, key, now) {
                return Err(FetchError::Failed(format!("{} {wait}", String::from(refusal))));
            }
            return Err(refusal);
        }
        progress(fs::metadata(output).map_or(0, |m| m.len()));
        Ok(())
    }
}

/// Un curl qui a échoué, d'après le code HTTP de sa dernière réponse : seul un 404 du serveur
/// dit que le fichier manque ; sans réponse (`000` : DNS, TLS, délai) ou avec un autre code
/// (5xx…), c'est une panne.
pub(crate) fn refusal(url: &str, code: &str, errors: &str) -> FetchError {
    let reason = tr_format!("Download rejected ({url}): {errors}", "téléchargement refusé ({url}) : {errors}");
    match code {
        "404" => FetchError::Missing(reason),
        "429" => FetchError::Failed(tr_format!(
            "The server is limiting requests (HTTP 429). Try again later. {reason}",
            "Le serveur limite les requêtes (HTTP 429). Réessaie plus tard. {reason}"
        )),
        "403" => FetchError::Failed(tr_format!(
            "Access denied (HTTP 403). Check access or a possible request limit. {reason}",
            "Accès refusé (HTTP 403). Vérifie les accès ou une éventuelle limite de requêtes. {reason}"
        )),
        _ => FetchError::Failed(reason),
    }
}

/// L'API REST de GitHub : l'origine du catalogue historique (DEV-INS-5).
pub(crate) const GITHUB_API: &str = "https://api.github.com/";
/// Le CDN de GitHub : il garde un fichier jusqu'à cinq minutes (`Cache-Control: max-age=300`).
const GITHUB_RAW: &str = "https://raw.githubusercontent.com/";
/// Le plus long qu'une lecture de l'origine attende, sur [`CATALOG_SECONDS`].
pub(crate) const ORIGIN_SECONDS: u32 = 10;
/// Le délai cumulé de la lecture d'un catalogue, origine puis repli : une version publiée se
/// voit, ou son attente se dit, en moins de 30 s.
pub(crate) const CATALOG_SECONDS: u32 = 25;
const _: () = assert!(ORIGIN_SECONDS < CATALOG_SECONDS && CATALOG_SECONDS < 30);

/// Où un catalogue publié dans un dépôt GitHub public se lit : l'origine
/// (l'API des contenus, au format brut), puis la copie du CDN si l'origine ne répond pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogLocation {
    pub origin: String,
    pub cache: String,
}

/// Le fichier `file` de la branche `main` de `repository` (`propriétaire/dépôt`).
pub(crate) fn github_catalog(repository: &str, file: &str) -> CatalogLocation {
    CatalogLocation {
        origin: format!("{GITHUB_API}repos/{repository}/contents/{file}?ref=main"),
        cache: format!("{GITHUB_RAW}{repository}/main/{file}"),
    }
}

/// Les en-têtes d'une requête : pour l'API, le contenu brut, une version d'API figée et une
/// relecture demandée aux caches intermédiaires. Aucun jeton ; rien pour les autres adresses.
pub(crate) fn request_headers(url: &str) -> &'static [&'static str] {
    if url.starts_with(GITHUB_API) {
        &["Accept: application/vnd.github.raw+json", "X-GitHub-Api-Version: 2022-11-28", "Cache-Control: no-cache"]
    } else {
        &[]
    }
}

/// D'où vient le dernier catalogue lu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Freshness {
    /// L'origine a répondu : le catalogue (ou son absence, 404) est celui de la branche demandée.
    Origin,
    /// L'origine n'a pas répondu (la raison) : la copie du CDN peut dater de cinq minutes.
    Cache(String),
}

/// Un catalogue lu : ses octets (`None` sur 404), et d'où ils viennent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogRead {
    pub bytes: Option<Vec<u8>>,
    pub freshness: Freshness,
}

/// Le dernier catalogue d'un canal lu sans confirmation de l'origine : une version publiée
/// depuis moins de cinq minutes peut y manquer. Ce n'est ni « à jour » ni un canal vide sûr.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unconfirmed {
    pub channel: Channel,
    /// Pourquoi l'origine n'a pas confirmé (délai, limite de requêtes, réseau).
    pub reason: String,
}

/// Le fichier de `url` lu dans `work` (puis effacé), en `seconds` au plus : ses octets, ou
/// `None` si le serveur répond 404.
pub(crate) fn read_once(work: &Path, url: &str, limit: u64, seconds: u32, source: &Source) -> Result<Option<Vec<u8>>, String> {
    let file = work.join(format!(".catalog.{}.json", unique()));
    let read = match source.get(url, &file, limit, seconds, &mut |_| true) {
        Ok(()) => fs::read(&file).map(Some).map_err(|e| e.to_string()),
        Err(FetchError::Missing(_)) => Ok(None),
        Err(error) => Err(error.into()),
    };
    let _ = fs::remove_file(&file);
    read
}

/// Le catalogue de `at` : l'origine d'abord (un 404 y dit qu'il n'est pas publié), puis, si elle
/// ne répond pas, la copie du CDN, marquée [`Freshness::Cache`]. Une panne des deux reste une
/// erreur. Les deux lectures tiennent ensemble en [`CATALOG_SECONDS`].
pub(crate) fn fetch_catalog(work: &Path, at: &CatalogLocation, limit: u64, source: &Source) -> Result<CatalogRead, String> {
    let started = std::time::Instant::now();
    fetch_catalog_timed(work, at, limit, source, &|| started.elapsed())
}

/// [`fetch_catalog`], le temps écoulé lu par `elapsed` (une horloge simulée dans les tests).
pub(crate) fn fetch_catalog_timed(
    work: &Path,
    at: &CatalogLocation,
    limit: u64,
    source: &Source,
    elapsed: &dyn Fn() -> Duration,
) -> Result<CatalogRead, String> {
    let origin = match read_once(work, &at.origin, limit, ORIGIN_SECONDS, source) {
        Ok(bytes) => return Ok(CatalogRead { bytes, freshness: Freshness::Origin }),
        Err(reason) => reason,
    };
    let spent = elapsed();
    let spent = spent.as_secs().saturating_add(u64::from(spent.subsec_nanos() != 0));
    let left = u64::from(CATALOG_SECONDS).saturating_sub(spent);
    if left == 0 {
        return Err(tr_format!(
            "The catalog could not be read within {CATALOG_SECONDS} s. GitHub API: {origin}",
            "Le catalogue n'a pas pu être lu en {CATALOG_SECONDS} s. API GitHub : {origin}"
        ));
    }
    match read_once(work, &at.cache, limit, left as u32, source) {
        Ok(bytes) => Ok(CatalogRead { bytes, freshness: Freshness::Cache(origin) }),
        Err(cache) => Err(tr_format!("{cache} (GitHub API: {origin})", "{cache} (API GitHub : {origin})")),
    }
}

#[derive(Deserialize)]
struct Envelope {
    catalog: String,
    signature: String,
}

/// La chaîne du catalogue de l'enveloppe `bytes`, si l'une de `keys` l'a signée ; `product`
/// nomme le catalogue dans l'erreur.
pub(crate) fn signed_catalog<K: AsRef<str>>(bytes: &[u8], keys: &[K], product: &str) -> Result<String, String> {
    let envelope: Envelope =
        serde_json::from_slice(bytes).map_err(|e| tr_format!("Could not read the catalog: {e}", "catalogue illisible : {e}"))?;
    let signature = hex::<64>(&envelope.signature).ok_or(tr("Invalid catalog signature", "signature du catalogue invalide"))?;
    let signed = keys.iter().filter_map(|key| hex::<32>(key.as_ref())).any(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(envelope.catalog.as_bytes(), &signature)
            .is_ok()
    });
    if !signed {
        return Err(tr_format!("Invalid signature for the {product} catalog", "la signature du catalogue {product} est invalide"));
    }
    Ok(envelope.catalog)
}

/// Un nom propre à cet appel : deux inser (ou une mise à jour et un démarrage) n'écrivent
/// jamais dans les mêmes fichiers de travail.
pub(crate) fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
}

pub(crate) const LOCK: &str = ".install.lock";
/// Un verrou plus vieux que ça est celui d'un inser arrêté en pleine installation.
pub(crate) const LOCK_STALE: std::time::Duration = std::time::Duration::from_secs(600);

/// Le verrou des installations de `root` : une seule publie à la fois (dossier installé,
/// pointeurs). Rendu au drop.
pub(crate) struct InstallLock(PathBuf);

impl InstallLock {
    pub(crate) fn take(root: &Path) -> Result<Self, String> {
        let path = root.join(LOCK);
        let deadline = std::time::Instant::now() + LOCK_STALE;
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|at| at.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE);
                    if stale {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if std::time::Instant::now() > deadline {
                        return Err(tr("Another installation is still running", "une autre installation ne finit pas").into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => return Err(format!("{} : {e}", path.display())),
            }
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Écrit `text` dans `root/file` en entier : un fichier temporaire, puis le renommage.
pub(crate) fn write_pointer(root: &Path, file: &str, text: &str) -> Result<(), String> {
    let part = root.join(format!(".{file}.{}.part", unique()));
    File::create(&part)
        .and_then(|mut out| out.write_all(text.as_bytes()).and_then(|()| out.sync_all()))
        .map_err(|e| e.to_string())?;
    fs::rename(&part, root.join(file)).map_err(|e| {
        let _ = fs::remove_file(&part);
        e.to_string()
    })
}

/// Comment une archive s'extrait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// Un paquet du harness : des contenus seulement, son manifeste pose ensuite les droits
    /// d'exécution.
    Package,
    /// Un bundle macOS (`inser.app/`) : le droit d'exécution vient de l'archive (0755 ou 0644,
    /// jamais setuid), et les fichiers AppleDouble (`._*`) qu'un tar de macOS ajoute sont
    /// laissés de côté (ils ne font pas partie du bundle signé).
    Bundle,
}

/// L'archive ouverte une seule fois, sans partage en écriture : sa taille et son SHA-256 vérifiés
/// contre le catalogue signé, puis extraite depuis ce même handle.
pub(crate) fn checked_extract(archive: &Path, size: u64, sha256: &str, into: &Path, layout: Layout) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1); // FILE_SHARE_READ
    }
    let mut file = options.open(archive).map_err(|e| e.to_string())?;
    let found = file.metadata().map_err(|e| e.to_string())?.len();
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    let digest: String = context
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if found != size || digest != sha256.to_ascii_lowercase() {
        return Err(tr("The downloaded archive does not match the signed catalog", "l'archive téléchargée ne correspond pas au catalogue signé").into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    extract_from(file, into, layout)
}

/// Fichiers et dossiers seulement, chacun sous `into` et créé ici (jamais un fichier déjà là,
/// ni deux fois le même) : un lien ou un chemin qui en sort arrête tout.
pub(crate) fn extract_from(file: File, into: &Path, layout: Layout) -> Result<(), String> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let mut relative = path.to_string_lossy().trim_end_matches('/').to_owned();
        if layout == Layout::Bundle {
            // `tar -C dossier -czf … .` écrit `./inser.app/…`.
            relative = relative.strip_prefix("./").map_or(relative.clone(), str::to_owned);
        }
        if relative.is_empty() || relative == "." {
            continue;
        }
        let entry_type = entry.header().entry_type();
        if layout == Layout::Bundle {
            let apple_double = path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("._"));
            if apple_double || entry_type == tar::EntryType::XGlobalHeader {
                continue;
            }
        }
        let target = beneath(into, &relative)?;
        match entry_type {
            tar::EntryType::Directory => {
                fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                without_links(into, &target)?;
            }
            tar::EntryType::Regular => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    // Avant d'écrire : aucun dossier du chemin n'est devenu un lien (jonction).
                    without_links(into, parent)?;
                }
                let mut out = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|e| format!("{relative} : {e}"))?;
                std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                if layout == Layout::Bundle {
                    use std::os::unix::fs::PermissionsExt;
                    let executable = entry.header().mode().is_ok_and(|mode| mode & 0o111 != 0);
                    let mode = if executable { 0o755 } else { 0o644 };
                    fs::set_permissions(&target, fs::Permissions::from_mode(mode)).map_err(|e| format!("{relative} : {e}"))?;
                }
            }
            other => {
                return Err(tr_format!("Archive entry {other:?} rejected: {relative}", "entrée {other:?} refusée dans l'archive : {relative}"
                ))
            }
        }
    }
    Ok(())
}

/// Outils des tests des catalogues : une clé de test, des catalogues qu'elle signe, un faux réseau.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    fn pair() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
    }

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// La clé publique de test, en hex.
    pub fn test_key() -> String {
        hex_of(pair().public_key().as_ref())
    }

    /// L'enveloppe d'un catalogue signé par la clé de test.
    pub fn signed(catalog: &str) -> Vec<u8> {
        let signature = hex_of(pair().sign(catalog.as_bytes()).as_ref());
        serde_json::to_vec(&serde_json::json!({ "catalog": catalog, "signature": signature })).unwrap()
    }

    /// Un faux réseau : les octets de chaque URL (une autre répond 404), une URL dont le
    /// téléchargement se coupe en route, le réseau coupé (aucune réponse), et les URL demandées.
    #[derive(Default)]
    pub struct Fake {
        pub files: Mutex<HashMap<String, Vec<u8>>>,
        pub cut: Mutex<Option<String>>,
        pub offline: Mutex<bool>,
        pub asked: Mutex<Vec<String>>,
        /// Les URL qui répondent ce code HTTP (`000` : délai dépassé, sans réponse).
        pub failing: Mutex<HashMap<String, &'static str>>,
        /// Le délai accordé à chaque demande, dans l'ordre.
        pub timeouts: Mutex<Vec<u32>>,
        /// L'URL dont le téléchargement s'arrête après son premier morceau, tant qu'elle est là.
        pub stall: Mutex<Option<String>>,
    }

    impl Fake {
        pub fn serve(&self, url: &str, bytes: Vec<u8>) {
            self.files.lock().unwrap().insert(url.to_owned(), bytes);
        }

        pub fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }

        /// `url` répond `code` (ou ne répond pas, `000`) jusqu'à [`Fake::heal`].
        pub fn fail(&self, url: &str, code: &'static str) {
            self.failing.lock().unwrap().insert(url.to_owned(), code);
        }

        pub fn heal(&self, url: &str) {
            self.failing.lock().unwrap().remove(url);
        }

        pub fn timeouts(&self) -> Vec<u32> {
            self.timeouts.lock().unwrap().clone()
        }
    }

    pub struct Net(pub Arc<Fake>);

    impl Fetch for Net {
        fn fetch(
            &self,
            url: &str,
            output: &Path,
            limit: u64,
            seconds: u32,
            progress: &mut dyn FnMut(u64) -> bool,
        ) -> Result<(), FetchError> {
            let failed = |reason: &str| FetchError::Failed(reason.to_owned());
            self.0.asked.lock().unwrap().push(url.to_owned());
            self.0.timeouts.lock().unwrap().push(seconds);
            if *self.0.offline.lock().unwrap() {
                return Err(refusal(url, "000", "curl: (6) Could not resolve host"));
            }
            let code = self.0.failing.lock().unwrap().get(url).copied();
            if let Some(code) = code {
                let said = match code {
                    "000" => format!("curl: (28) Operation timed out after {seconds}000 milliseconds"),
                    code => format!("curl: (22) The requested URL returned error: {code}"),
                };
                return Err(refusal(url, code, &said));
            }
            let bytes = self.0.files.lock().unwrap().get(url).cloned();
            let bytes = bytes.ok_or_else(|| refusal(url, "404", "The requested URL returned error: 404"))?;
            if bytes.len() as u64 > limit {
                return Err(failed("fichier trop grand"));
            }
            let cut = self.0.cut.lock().unwrap().as_deref() == Some(url);
            let mut out = File::create(output).map_err(|e| failed(&e.to_string()))?;
            let mut written = 0;
            for (index, chunk) in bytes.chunks(bytes.len().div_ceil(4).max(1)).enumerate() {
                if cut && index == 2 {
                    drop(out);
                    let _ = fs::remove_file(output);
                    return Err(failed("téléchargement interrompu : connexion perdue"));
                }
                out.write_all(chunk).map_err(|e| failed(&e.to_string()))?;
                written += chunk.len() as u64;
                if !progress(written) {
                    drop(out);
                    let _ = fs::remove_file(output);
                    return Err(failed(stopped()));
                }
                while self.0.stall.lock().unwrap().as_deref() == Some(url) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            Ok(())
        }
    }

    /// Les catalogues de `fake`, signés par la clé de test.
    pub fn source(fake: &Arc<Fake>) -> Source {
        Source { fetch: Box::new(Net(Arc::clone(fake))), keys: vec![test_key()] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers_and_never_go_back() {
        assert!(newer("0.2.10+abcdef0", "0.2.9+1234567"));
        assert!(!newer("0.2.2+abcdef0", "0.2.3+1234567"));
        assert!(!newer("0.2.3+abcdef0", "0.2.3+1234567"));
        assert!(!newer("0.3.0-rc.1+abcdef0", "0.2.3+1234567"));
        // Une build de développement se compare par sa version.
        assert!(newer("0.2.0+abcdef0", "0.1.0+dev"));
        assert!(!newer("0.1.0+abcdef0", "0.1.0+dev"));
        assert!(catalog_build("0.2.0", "0.2.0+abcdef0"));
        assert!(!catalog_build("0.2.0", "0.2.1+abcdef0"));
        assert!(!catalog_build("0.2.0", "0.2.0+dev"));
        assert!(!catalog_build("0.2", "0.2+abcdef0"));
    }

    #[test]
    fn a_signed_catalog_is_checked_against_the_keys() {
        assert!(PUBLIC_KEYS.iter().all(|key| hex::<32>(key).is_some()));
        let bytes = testing::signed(r#"{"schema":1,"releases":[]}"#);
        assert_eq!(signed_catalog(&bytes, &[testing::test_key()], "x").unwrap(), r#"{"schema":1,"releases":[]}"#);
        // Les clés compilées ne reconnaissent pas la clé de test.
        assert_eq!(signed_catalog(&bytes, PUBLIC_KEYS, "Inser").unwrap_err(), "Invalid signature for the Inser catalog");
        assert!(signed_catalog(b"{\"catalog\":\"{}\",\"signature\":\"00\"}", PUBLIC_KEYS, "x").unwrap_err().contains("signature"));
        assert!(signed_catalog(b"pas du json", PUBLIC_KEYS, "x").unwrap_err().contains("Could not read the catalog"));
    }

    /// Une archive `.tar.gz` de ces entrées (chemin, contenu, mode).
    fn archive_of(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        let mut tar = tar::Builder::new(gz);
        for (path, content, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            tar.append_data(&mut header, path, *content).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_bundle_keeps_its_executable_bit_and_drops_apple_double_files() {
        let work = tempfile::tempdir().unwrap();
        let bytes = archive_of(&[
            ("inser.app/Contents/Info.plist", b"plist", 0o644),
            ("inser.app/Contents/MacOS/inser", b"programme", 0o4755),
            ("inser.app/Contents/._Info.plist", b"xattr", 0o644),
        ]);
        let archive = work.path().join("a.tar.gz");
        fs::write(&archive, &bytes).unwrap();
        let into = work.path().join("out");
        fs::create_dir(&into).unwrap();
        let sha = sha256_of_bytes(&bytes);
        // Un SHA-256 ou une taille qui ne correspondent pas : rien n'est extrait.
        assert!(checked_extract(&archive, bytes.len() as u64, &"0".repeat(64), &into, Layout::Bundle).is_err());
        assert!(checked_extract(&archive, 1, &sha, &into, Layout::Bundle).is_err());
        assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
        checked_extract(&archive, bytes.len() as u64, &sha, &into, Layout::Bundle).unwrap();
        assert!(!into.join("inser.app/Contents/._Info.plist").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &str| fs::metadata(into.join(p)).unwrap().permissions().mode() & 0o7777;
            // Jamais setuid : 0755 ou 0644.
            assert_eq!(mode("inser.app/Contents/MacOS/inser"), 0o755);
            assert_eq!(mode("inser.app/Contents/Info.plist"), 0o644);
        }
    }

    #[test]
    fn one_install_publishes_at_a_time_and_a_stale_lock_is_taken_back() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let first = InstallLock::take(root).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let waiting = root.to_path_buf();
        let second = std::thread::spawn(move || {
            let lock = InstallLock::take(&waiting).unwrap();
            sent.send(()).unwrap();
            drop(lock);
        });
        assert!(
            received
                .recv_timeout(std::time::Duration::from_millis(500))
                .is_err(),
            "pris deux fois"
        );
        drop(first);
        received
            .recv_timeout(crate::test_wait::PATIENCE)
            .unwrap();
        second.join().unwrap();
        // Celui d'un inser arrêté en pleine installation : repris.
        let old = File::create(root.join(LOCK)).unwrap();
        old.set_modified(std::time::SystemTime::now() - LOCK_STALE * 2)
            .unwrap();
        drop(old);
        drop(InstallLock::take(root).unwrap());
        assert!(!root.join(LOCK).exists());
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn failure_is_classified_by_status_not_by_the_spelling_of_curl_diagnostics() {
        let url = "https://example.invalid/stable";
        let reason: String = refusal(url, "429", "échec").into();
        assert!(reason.contains("limiting requests (HTTP 429)"), "{reason}");
        let denied: String = refusal(url, "403", "échec").into();
        assert!(denied.contains("403") && denied.contains("denied"), "{denied}");
        let other: String = refusal(url, "500", "returned error: 429").into();
        assert!(!other.contains("limiting requests"));
    }

    #[test]
    fn retry_after_defers_only_this_resource_and_preserves_a_longer_wait() {
        let url = "https://example.invalid/release";
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let mut delays = Vec::new();
        delay_response(&mut delays, url, "429", "90", now);
        delay_response(&mut delays, url, "429", "5", now);
        assert!(waiting(&mut delays, "https://example.invalid/elsewhere", now).is_none());
        assert!(waiting(&mut delays, url, now).unwrap().contains("90"));
        assert!(waiting(&mut delays, url, now + Duration::from_secs(90)).is_none());
        assert!(delays.is_empty());
        delay_response(&mut delays, url, "503", "Sun, 13 Sep 2020 12:28:40 GMT", now);
        assert!(waiting(&mut delays, url, now).unwrap().contains("120"));
        assert!(waiting(&mut delays, url, now + Duration::from_secs(120)).is_none());
        for (code, value) in [("429", "invalid"), ("404", "60"), ("403", "-1"), ("429", "0"), ("429", "18446744073709551615")] {
            delay_response(&mut delays, url, code, value, now);
            assert!(waiting(&mut delays, url, now).is_none(), "{code} {value}");
        }
    }

    /// DEV-INS-5 : la limite de l'API GitHub (`x-ratelimit-reset` sans `Retry-After`) diffère toutes
    /// les lectures de l'API, jamais celles du CDN ni des archives ; `Retry-After` l'emporte.
    #[test]
    fn an_exhausted_api_limit_defers_every_api_read_until_its_reset() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(requested_pause("90", "0", "1700000500", now), "90");
        assert_eq!(requested_pause("", "0", "1700000120", now), "120");
        for (remaining, reset) in [("5", "1700000120"), ("0", "1699999999"), ("0", "1700000000"), ("0", "demain"), ("", "")] {
            assert_eq!(requested_pause("", remaining, reset, now), "", "{remaining} {reset}");
        }
        let stable = github_catalog("makescape/termorcharness-releases", "termorcharness-catalog.json");
        let harness = github_catalog("makescape/termorcharness-releases", "termorcharness-catalog-latest.json");
        let archive = "https://inser-releases.pulseview.app/v0.1.3/inser-aarch64-apple-darwin.tar.gz";
        let mut delays = Vec::new();
        let pause = requested_pause("", "0", "1700000120", now);
        delay_response(&mut delays, delay_key(&stable.origin), "403", &pause, now);
        assert!(waiting(&mut delays, delay_key(&harness.origin), now).unwrap().contains("120"));
        assert!(waiting(&mut delays, delay_key(&stable.cache), now).is_none());
        assert!(waiting(&mut delays, delay_key(archive), now).is_none());
        assert!(waiting(&mut delays, delay_key(&harness.origin), now + Duration::from_secs(120)).is_none());
    }
}

/// DEV-INS-5 : les deux canaux du harness se lisent à l'origine (API GitHub), puis, seulement si elle ne
/// répond pas, sur le CDN, marqué comme tel ; le tout en [`CATALOG_SECONDS`] au plus.
#[cfg(test)]
mod freshness_tests {
    use super::testing::*;
    use super::*;
    use std::sync::Arc;

    fn latest() -> CatalogLocation {
        github_catalog("makescape/termorcharness-releases", "termorcharness-catalog-latest.json")
    }

    fn read(fake: &Arc<Fake>, at: &CatalogLocation, spent: Duration) -> Result<CatalogRead, String> {
        let work = tempfile::tempdir().unwrap();
        let read = fetch_catalog_timed(work.path(), at, 1024, &source(fake), &|| spent);
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 0, "rien ne reste du catalogue lu");
        read
    }

    #[test]
    fn both_harness_channels_read_the_github_origin_without_a_token() {
        let at = latest();
        assert_eq!(at.origin, "https://api.github.com/repos/makescape/termorcharness-releases/contents/termorcharness-catalog-latest.json?ref=main");
        assert_eq!(at.cache, "https://raw.githubusercontent.com/makescape/termorcharness-releases/main/termorcharness-catalog-latest.json");
        let harness = github_catalog("makescape/termorcharness-releases", "termorcharness-catalog.json");
        assert_eq!(
            harness.origin,
            "https://api.github.com/repos/makescape/termorcharness-releases/contents/termorcharness-catalog.json?ref=main"
        );
        let headers = request_headers(&at.origin);
        assert!(headers.contains(&"Accept: application/vnd.github.raw+json"), "{headers:?}");
        assert!(headers.contains(&"X-GitHub-Api-Version: 2022-11-28"), "{headers:?}");
        assert!(headers.iter().all(|h| !h.to_ascii_lowercase().starts_with("authorization")), "aucun jeton");
        assert!(request_headers(&at.cache).is_empty());
        assert!(request_headers("https://inser-releases.pulseview.app/v0.1.3/a.tar.gz").is_empty());
    }

    #[test]
    fn the_origin_is_authoritative_for_a_catalog_and_for_its_absence() {
        let fake = Arc::new(Fake::default());
        let at = latest();
        // Le CDN sert encore l'ancien catalogue ; l'origine, le nouveau.
        fake.serve(&at.cache, b"ancien".to_vec());
        fake.serve(&at.origin, b"nouveau".to_vec());
        let fresh = read(&fake, &at, Duration::ZERO).unwrap();
        assert_eq!(fresh, CatalogRead { bytes: Some(b"nouveau".to_vec()), freshness: Freshness::Origin });
        assert_eq!(fake.asked(), std::slice::from_ref(&at.origin));
        assert_eq!(fake.timeouts(), [ORIGIN_SECONDS]);
        // Un vrai 404 de l'origine : le canal n'est pas publié, même si le CDN garde une copie.
        fake.files.lock().unwrap().remove(&at.origin);
        let missing = read(&fake, &at, Duration::ZERO).unwrap();
        assert_eq!(missing, CatalogRead { bytes: None, freshness: Freshness::Origin });
        assert_eq!(fake.asked(), [at.origin.clone(), at.origin.clone()]);
    }

    #[test]
    fn an_origin_without_an_answer_falls_back_to_the_cache_and_says_so() {
        let at = latest();
        for (code, said) in [("000", "timed out"), ("403", "HTTP 403"), ("429", "HTTP 429"), ("500", "500"), ("503", "503")] {
            let fake = Arc::new(Fake::default());
            fake.serve(&at.origin, b"nouveau".to_vec());
            fake.serve(&at.cache, b"ancien".to_vec());
            fake.fail(&at.origin, code);
            let stale = read(&fake, &at, Duration::from_secs(1)).unwrap();
            assert_eq!(stale.bytes.as_deref(), Some(&b"ancien"[..]), "{code}");
            assert!(matches!(&stale.freshness, Freshness::Cache(reason) if reason.contains(said)), "{code} : {stale:?}");
            assert_eq!(fake.asked(), [at.origin.clone(), at.cache.clone()], "{code} : une seule demande à chacun");
            // Le CDN répond 404 : rien de sûr, pas plus qu'un canal vide confirmé.
            fake.files.lock().unwrap().remove(&at.cache);
            let absent = read(&fake, &at, Duration::from_secs(1)).unwrap();
            assert!(absent.bytes.is_none() && matches!(absent.freshness, Freshness::Cache(_)), "{code} : {absent:?}");
            // Les deux en panne : une erreur qui dit les deux.
            fake.fail(&at.cache, "502");
            let error = read(&fake, &at, Duration::from_secs(1)).unwrap_err();
            assert!(error.contains("502") && error.contains(said) && error.contains("GitHub API"), "{code} : {error}");
            // L'origine revient : elle fait foi à nouveau.
            fake.heal(&at.origin);
            assert_eq!(read(&fake, &at, Duration::ZERO).unwrap().freshness, Freshness::Origin);
        }
        // Réseau coupé : une panne, jamais un canal vide.
        let fake = Arc::new(Fake::default());
        *fake.offline.lock().unwrap() = true;
        assert!(read(&fake, &at, Duration::ZERO).unwrap_err().contains("resolve host"));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert!(read(&fake, &at, Duration::ZERO).unwrap_err().contains("API GitHub"));
        });
    }

    #[test]
    fn the_origin_and_the_cache_share_one_bounded_delay() {
        let at = latest();
        let fake = Arc::new(Fake::default());
        fake.serve(&at.cache, b"ancien".to_vec());
        fake.fail(&at.origin, "000");
        // L'origine a pris tout son délai : le CDN a le reste, jamais plus.
        let spent = Duration::from_secs(u64::from(ORIGIN_SECONDS));
        assert!(read(&fake, &at, spent).is_ok());
        assert_eq!(fake.timeouts(), [ORIGIN_SECONDS, CATALOG_SECONDS - ORIGIN_SECONDS]);
        // Une fraction de seconde compte pour une seconde entière.
        let fake = Arc::new(Fake::default());
        fake.serve(&at.cache, b"ancien".to_vec());
        fake.fail(&at.origin, "000");
        assert!(read(&fake, &at, Duration::from_millis(9_200)).is_ok());
        assert_eq!(fake.timeouts(), [ORIGIN_SECONDS, CATALOG_SECONDS - 10]);
        assert!(fake.timeouts().iter().sum::<u32>() <= CATALOG_SECONDS);
        // Délai épuisé : aucune autre demande, une erreur qui le dit.
        for spent in [CATALOG_SECONDS, CATALOG_SECONDS + 7] {
            let fake = Arc::new(Fake::default());
            fake.serve(&at.cache, b"ancien".to_vec());
            fake.fail(&at.origin, "000");
            let error = read(&fake, &at, Duration::from_secs(u64::from(spent))).unwrap_err();
            assert!(error.contains(&format!("within {CATALOG_SECONDS} s")), "{error}");
            assert_eq!(fake.asked(), std::slice::from_ref(&at.origin));
        }
    }
}
