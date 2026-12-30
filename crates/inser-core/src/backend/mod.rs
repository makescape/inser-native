//! Abstraction d'un workspace : système de fichiers, liste des fichiers,
//! recherche, exécution de programmes, terminaux et surveillance des fichiers.
//!
//! Le frontend ne sait jamais où tourne le code : il passe par ce trait.
//! `LocalBackend` l'implémente pour la machine locale, `SshBackend` pour une
//! machine distante (SSH, sans agent installé sur le serveur).
//!
//! Règles pour les méthodes du trait, afin qu'une implémentation distante reste
//! possible : asynchrones, adressées par chemin, sans type Tauri, et les
//! résultats longs remontent par un `sink` plutôt que dans la valeur de retour.
//! Ce qui vit longtemps (terminal, surveillance) est rendu sous forme de
//! poignée : la lâcher arrête la ressource.
//!
//! Git passe par `exec` (la CLI `git`), jamais par une bibliothèque liée :
//! il fonctionnera tel quel au bout d'une connexion SSH.

/// US34 : lecteurs bornés des historiques Codex et Claude choisis explicitement.
pub mod imports;
pub mod local;
mod local_exec;
mod local_process;
pub use local_process::project_actions;
mod local_pty;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use local_pty::verified as verified_terminal;
mod local_watch;
/// US23 : aperçu d'une page locale rendue hors processus (voir `docs/apercu-session.md`).
pub mod preview;
pub mod ssh;
/// US35 : lectures seules des tickets GitHub et Linear.
pub mod tickets;
pub mod window_capture;
/// US26 : réservation d'un simulateur iOS ou d'un émulateur Android, capture qualifiée.
pub mod devices;

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::i18n::tr;
use async_trait::async_trait;
use serde::{Deserialize, Serialize, Serializer};

fn file_too_large(size: u64, limit: u64) -> String {
    crate::tr_format!("File too large ({size} MB, limit {limit} MB)", "fichier trop volumineux ({size} Mo, limite {limit} Mo)")
}

/// Borne de lecture d'un enregistrement, pour les messages (local et SSH) : en Mo quand elle
/// tombe juste, sinon en octets exacts (une version attendue de 20 Mo + 1 octet ne doit pas
/// s'afficher « 21 Mo », que le fichier refusé n'atteint peut-être pas).
fn save_limit(limit: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if limit.is_multiple_of(MIB) {
        let mb = limit / MIB;
        crate::tr_format!("{mb} MB", "{mb} Mo")
    } else {
        crate::tr_format!("{limit} bytes", "{limit} octets")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{}", file_too_large(*.0, *.1))]
    TooLarge(u64, u64),
    #[error("{}", tr("Binary file or non-UTF-8 encoding", "fichier binaire ou encodage non UTF-8"))]
    NotUtf8,
    #[error("{prefix}{0}", prefix = tr("Invalid regular expression: ", "expression régulière invalide : "))]
    InvalidPattern(String),
    /// Le programme demandé à `exec` n'existe pas (local : introuvable dans le
    /// PATH ; SSH : code de sortie 127 du shell distant).
    #[error("{prefix}{0}", prefix = tr("Program not found: ", "programme introuvable : "))]
    ProgramNotFound(String),
    #[error("{0}")]
    Other(String),
}

impl Serialize for BackendError {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, BackendError>;

/// Faux serveur de langage des tests (exemple `fake_lsp`).
#[cfg(test)]
pub(crate) fn fake_lsp_path() -> PathBuf {
    local_process::tests::fake_lsp()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

/// Empreinte d'un contenu de fichier : taille et SHA-256 des octets exacts (fins de
/// ligne comprises). Calculée par l'appelant sur le texte lu (`read_file` rend les
/// octets du disque tels quels) et par le backend au moment d'écrire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiskVersion {
    pub len: u64,
    pub digest: [u8; 32],
}

impl DiskVersion {
    pub fn of(bytes: &[u8]) -> Self {
        let mut digest = [0u8; 32];
        digest.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
        Self { len: bytes.len() as u64, digest }
    }
}

/// État d'un chemin observé sur le disque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskState {
    /// Aucun fichier à ce chemin.
    Missing,
    Present(DiskVersion),
}

/// Ce que l'appelant s'attend à trouver sur le disque avant d'écrire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveBase {
    /// Écrire quoi qu'il y ait (contrat historique de `write_file`).
    Any,
    /// Création : le fichier ne doit pas exister.
    Missing,
    /// Le fichier doit encore avoir ce contenu.
    Version(DiskVersion),
}

impl SaveBase {
    /// La comparaison et la copie de secours restent bornées même si le fichier grossit.
    /// Une version déjà enregistrée par l'éditeur peut dépasser la limite d'ouverture.
    fn read_limit(&self) -> u64 {
        match self {
            Self::Version(v) => local::MAX_FILE_BYTES.max(v.len),
            _ => local::MAX_FILE_BYTES,
        }
    }

    /// Vrai si l'état observé correspond à l'attente.
    pub fn accepts(&self, current: &DiskState) -> bool {
        match (self, current) {
            (SaveBase::Any, _) => true,
            (SaveBase::Missing, DiskState::Missing) => true,
            (SaveBase::Version(v), DiskState::Present(c)) => v == c,
            _ => false,
        }
    }
}

/// Résultat d'un enregistrement contrôlé (`Backend::save_file`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Écrit ; empreinte du contenu désormais sur le disque.
    Saved(DiskVersion),
    /// Rien n'a été écrit : le disque ne correspond pas à l'attente.
    Conflict(DiskState),
}

/// Fichiers d'un workspace, relatifs à la racine, séparés par `/`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileList {
    pub files: Vec<String>,
    /// La limite a été atteinte : la liste est incomplète.
    pub truncated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub pattern: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    /// Faux : `pattern` est un texte littéral.
    #[serde(default)]
    pub regex: bool,
    /// Nombre maximal d'occurrences avant d'arrêter (défaut : `DEFAULT_MAX_MATCHES`).
    #[serde(default)]
    pub max_matches: Option<usize>,
}

pub const DEFAULT_MAX_MATCHES: usize = 20_000;

/// Une ligne qui contient au moins une occurrence.
///
/// Les colonnes sont en unités UTF-16, comme les positions de CodeMirror.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineMatch {
    /// Numéro de ligne, à partir de 1.
    pub line: u64,
    /// Début de la première occurrence dans la ligne complète, à partir de 1.
    pub col: u32,
    /// Fin (exclue) de la première occurrence, à partir de 1.
    pub end_col: u32,
    /// Extrait affichable de la ligne (indentation retirée, coupé si trop long).
    pub preview: String,
    /// Occurrences dans `preview`, `[début, fin)` en unités UTF-16.
    pub ranges: Vec<[u32; 2]>,
}

/// Occurrences d'un fichier, `path` relatif à la racine et séparé par `/`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMatches {
    pub path: String,
    pub matches: Vec<LineMatch>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSummary {
    pub files: usize,
    pub matches: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

/// Reçoit les résultats d'une recherche au fil de l'eau, un fichier à la fois.
/// Peut être appelé depuis plusieurs threads.
pub trait SearchSink: Send + Sync {
    fn file(&self, matches: FileMatches);
}

/// Jeton d'annulation partagé entre l'appelant et une opération longue.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Vrai si les deux jetons sont le même (copies d'un même jeton).
    pub fn same(&self, other: &CancelToken) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Programme à lancer, sans shell : `args` sont passés tels quels, aucune
/// interpolation, aucun développement de jokers.
#[derive(Debug, Clone, Default)]
pub struct ExecRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Variables ajoutées à l'environnement hérité.
    pub env: Vec<(String, String)>,
    /// Partir d'un environnement vide : seules les variables de `env` sont données. Refusé par SSH.
    pub clear_env: bool,
    /// Envoyé sur l'entrée standard, qui est ensuite fermée. `None` : entrée vide.
    pub stdin: Option<Vec<u8>>,
    /// Au-delà, le processus est tué et `timed_out` vaut vrai.
    pub timeout: Option<Duration>,
    /// Un dossier dont le programme a besoin : supprimé avec la dernière copie de la demande.
    pub held: Option<Arc<tempfile::TempDir>>,
}

impl ExecRequest {
    pub fn new(program: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            cwd: cwd.into(),
            ..Self::default()
        }
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// `None` : arrêté par un signal, par le délai ou par l'annulation.
    pub code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
}

impl ExecOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Terminal interactif à ouvrir.
#[derive(Debug, Clone, Default)]
pub struct PtyOptions {
    /// `None` : dossier personnel de l'utilisateur.
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
    /// `None` : shell par défaut de la machine (voir `LocalBackend`).
    pub shell: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Reçoit la sortie d'un terminal, depuis un thread quelconque.
pub trait PtySink: Send + Sync {
    /// Octets bruts : une séquence UTF-8 peut être coupée entre deux appels.
    fn output(&self, data: &[u8]);
    /// Appelé une seule fois, après la dernière sortie.
    fn exit(&self, code: Option<i32>);
}

/// Poignée d'un terminal ouvert. La lâcher tue le processus.
#[async_trait]
pub trait Pty: Send + Sync {
    /// Nom court du shell lancé (`pwsh`, `bash`…), pour l'affichage.
    fn shell_name(&self) -> String;
    /// Identité du processus local du terminal. Un PID distant n'identifie rien sur cet hôte.
    fn local_process_id(&self) -> Option<u32> {
        None
    }
    async fn write(&self, data: &[u8]) -> Result<()>;
    async fn resize(&self, cols: u16, rows: u16) -> Result<()>;
    async fn kill(&self) -> Result<()>;
}

/// Programme à lancer et à garder en vie (serveur de langage…), sans shell :
/// `args` sont passés tels quels. Entrée et sorties sont des tubes.
#[derive(Debug, Clone, Default)]
pub struct ProcessRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Variables ajoutées à l'environnement hérité.
    pub env: Vec<(String, String)>,
}

/// Programme trouvé par `Backend::locate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// Chemin à lancer tel quel.
    pub program: String,
    /// Variables à passer dans `ProcessRequest::env` pour le lancer.
    pub env: Vec<(String, String)>,
}

/// Reçoit les sorties d'un processus, depuis un thread ou une tâche quelconque.
pub trait ProcessSink: Send + Sync {
    /// Octets bruts de la sortie standard, dans l'ordre.
    fn stdout(&self, data: &[u8]);
    fn stderr(&self, data: &[u8]);
    /// Appelé une seule fois, après la dernière sortie (`None` : tué ou signal).
    fn exit(&self, code: Option<i32>);
}

/// Processus lancé par `spawn_process`. Le lâcher le tue.
#[async_trait]
pub trait Process: Send + Sync {
    /// Écrit sur l'entrée standard (un appel = un bloc, jamais entrelacé).
    async fn write(&self, data: &[u8]) -> Result<()>;
    /// Ferme l'entrée standard (fin de fichier pour le programme).
    async fn close_stdin(&self) -> Result<()>;
    async fn kill(&self) -> Result<()>;
}

/// Changements observés sous la racine surveillée, déjà regroupés.
///
/// Volontairement pauvre (des chemins, ou « tout revoir ») : une implémentation
/// distante pourra le produire en comparant deux relevés successifs.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEvent {
    /// Chemins absolus créés, modifiés ou supprimés (fichiers ou dossiers).
    pub paths: Vec<String>,
    /// Des événements ont été perdus : tout l'état dérivé est à recharger.
    pub rescan: bool,
}

pub trait WatchSink: Send + Sync {
    fn event(&self, event: WatchEvent);
}

/// Surveillance en cours ; la lâcher l'arrête.
pub trait WatchHandle: Send + Sync {}

#[async_trait]
pub trait Backend: Send + Sync {
    /// Contenu d'un dossier, dossiers d'abord puis ordre alphabétique.
    async fn read_dir(&self, path: &Path) -> Result<Vec<DirEntry>>;
    async fn read_file(&self, path: &Path) -> Result<String>;
    async fn write_file(&self, path: &Path, contents: &str) -> Result<()>;

    /// Écrit `contents` seulement si le disque correspond encore à `base` ; sinon rend
    /// `SaveOutcome::Conflict` avec l'état trouvé, sans rien écrire.
    ///
    /// Implémentation par défaut (backends sans écriture atomique) : lecture, comparaison
    /// puis `write_file`, sans protection contre une écriture extérieure entre les deux.
    /// Un fichier existant illisible comme texte (binaire, trop gros) donne l'erreur de
    /// lecture, sauf avec `SaveBase::Any`.
    async fn save_file(&self, path: &Path, contents: &str, base: &SaveBase) -> Result<SaveOutcome> {
        if *base != SaveBase::Any {
            let current = match self.read_file(path).await {
                Ok(text) => DiskState::Present(DiskVersion::of(text.as_bytes())),
                Err(BackendError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => DiskState::Missing,
                Err(e) => return Err(e),
            };
            if !base.accepts(&current) {
                return Ok(SaveOutcome::Conflict(current));
            }
        }
        self.write_file(path, contents).await?;
        Ok(SaveOutcome::Saved(DiskVersion::of(contents.as_bytes())))
    }

    /// Tous les fichiers sous `root`, en respectant `.gitignore`, `.ignore` et
    /// en sautant les fichiers cachés. Au plus `limit` entrées, triées.
    async fn list_files(&self, root: &Path, limit: usize) -> Result<FileList>;

    /// Recherche `query` dans les fichiers texte sous `root` (mêmes règles
    /// d'exclusion que `list_files`). Les résultats partent dans `sink` ;
    /// `cancel` arrête la recherche au plus tôt.
    async fn search(
        &self,
        root: &Path,
        query: &SearchQuery,
        sink: Arc<dyn SearchSink>,
        cancel: CancelToken,
    ) -> Result<SearchSummary>;
    /// Lance `request.program` et attend sa fin. Les échecs du programme ne sont
    /// pas des erreurs (voir `ExecOutput::code`) ; un programme absent donne
    /// `BackendError::ProgramNotFound`. `cancel` tue le processus au plus tôt.
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput>;

    /// Ouvre un shell interactif dans un pseudo-terminal. La sortie part dans
    /// `sink` jusqu'à `PtySink::exit`.
    async fn spawn_pty(&self, options: &PtyOptions, sink: Arc<dyn PtySink>) -> Result<Box<dyn Pty>>;

    /// Lance un programme qui vit longtemps, entrée et sorties en flux. Un
    /// programme absent donne `BackendError::ProgramNotFound`. Les sorties
    /// partent dans `sink` jusqu'à `ProcessSink::exit`.
    async fn spawn_process(
        &self,
        request: &ProcessRequest,
        sink: Arc<dyn ProcessSink>,
    ) -> Result<Box<dyn Process>>;

    /// Chemin de `program` trouvé dans le PATH de la machine du workspace
    /// (sous Windows, avec les extensions de PATHEXT : `.exe`, `.cmd`…).
    async fn which(&self, program: &str) -> Result<Option<String>>;

    /// Comme `which`, avec les variables à ajouter pour lancer le programme
    /// trouvé (à distance, le PATH d'un programme trouvé seulement par un
    /// shell de connexion ou interactif, ex. un script `node` de nvm).
    async fn locate(&self, program: &str) -> Result<Option<Located>> {
        Ok(self.which(program).await?.map(|program| Located { program, env: Vec::new() }))
    }

    /// Vrai pour une machine distante (les PID locaux n'y ont pas de sens).
    fn is_remote(&self) -> bool {
        false
    }

    /// Ferme la connexion de la machine sans la signaler comme perdue (rien
    /// à faire en local).
    fn close(&self) {}

    /// Surveille récursivement `root`. Les internes de `.git` (sauf `HEAD`,
    /// `index` et les références) et le contenu des dossiers lourds
    /// (`node_modules`, `target`…) sont ignorés.
    async fn watch(&self, root: &Path, sink: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>>;
}

#[cfg(test)]
mod save_default_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Backend en mémoire qui n'a que lecture et écriture : `save_file` par défaut.
    #[derive(Default)]
    struct Memory(Mutex<HashMap<PathBuf, Vec<u8>>>);

    #[async_trait]
    impl Backend for Memory {
        async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> {
            unimplemented!()
        }
        async fn read_file(&self, path: &Path) -> Result<String> {
            let bytes = self.0.lock().unwrap().get(path).cloned();
            let bytes = bytes.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
            String::from_utf8(bytes).map_err(|_| BackendError::NotUtf8)
        }
        async fn write_file(&self, path: &Path, contents: &str) -> Result<()> {
            self.0.lock().unwrap().insert(path.to_path_buf(), contents.as_bytes().to_vec());
            Ok(())
        }
        async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> {
            unimplemented!()
        }
        async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> {
            unimplemented!()
        }
        async fn exec(&self, _: &ExecRequest, _: CancelToken) -> Result<ExecOutput> {
            unimplemented!()
        }
        async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
            unimplemented!()
        }
        async fn spawn_process(&self, _: &ProcessRequest, _: Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> {
            unimplemented!()
        }
        async fn which(&self, _: &str) -> Result<Option<String>> {
            unimplemented!()
        }
        async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn default_save_file_checks_before_writing() {
        let m = Memory::default();
        let p = Path::new("/r/a.txt");
        let v = |s: &str| DiskVersion::of(s.as_bytes());

        assert_eq!(m.save_file(p, "v1", &SaveBase::Missing).await.unwrap(), SaveOutcome::Saved(v("v1")));
        assert_eq!(
            m.save_file(p, "x", &SaveBase::Missing).await.unwrap(),
            SaveOutcome::Conflict(DiskState::Present(v("v1")))
        );
        assert_eq!(m.save_file(p, "v2", &SaveBase::Version(v("v1"))).await.unwrap(), SaveOutcome::Saved(v("v2")));
        assert_eq!(
            m.save_file(p, "v3", &SaveBase::Version(v("v1"))).await.unwrap(),
            SaveOutcome::Conflict(DiskState::Present(v("v2")))
        );
        assert_eq!(m.read_file(p).await.unwrap(), "v2");

        // Supprimé : pas recréé en silence.
        m.0.lock().unwrap().clear();
        assert_eq!(m.save_file(p, "v3", &SaveBase::Version(v("v2"))).await.unwrap(), SaveOutcome::Conflict(DiskState::Missing));
        assert!(m.read_file(p).await.is_err());

        // Devenu binaire : erreur visible, rien d'écrit ; `Any` écrit quand même.
        m.0.lock().unwrap().insert(p.to_path_buf(), vec![0xff, 0xfe]);
        assert!(matches!(m.save_file(p, "v4", &SaveBase::Version(v("v2"))).await, Err(BackendError::NotUtf8)));
        assert_eq!(m.save_file(p, "v4", &SaveBase::Any).await.unwrap(), SaveOutcome::Saved(v("v4")));
    }

    #[test]
    fn base_accepts_only_the_expected_state() {
        let a = DiskVersion::of(b"a");
        let b = DiskVersion::of(b"b");
        assert!(SaveBase::Any.accepts(&DiskState::Missing));
        assert!(SaveBase::Any.accepts(&DiskState::Present(a)));
        assert!(SaveBase::Missing.accepts(&DiskState::Missing));
        assert!(!SaveBase::Missing.accepts(&DiskState::Present(a)));
        assert!(SaveBase::Version(a).accepts(&DiskState::Present(a)));
        assert!(!SaveBase::Version(a).accepts(&DiskState::Present(b)));
        assert!(!SaveBase::Version(a).accepts(&DiskState::Missing));
        // Les fins de ligne comptent.
        assert_ne!(DiskVersion::of(b"x\n"), DiskVersion::of(b"x\r\n"));
    }
}

#[cfg(test)]
mod language_tests {
    use super::*;
    use crate::i18n::{Language, with_language};

    #[test]
    fn backend_error_keeps_the_program_and_sizes_intact() {
        let large = BackendError::TooLarge(15, 10);
        let missing = BackendError::ProgramNotFound("À faire".into());
        assert_eq!(large.to_string(), "File too large (15 MB, limit 10 MB)");
        assert_eq!(missing.to_string(), "Program not found: À faire");
        with_language(Language::French, || {
            assert_eq!(large.to_string(), "fichier trop volumineux (15 Mo, limite 10 Mo)");
            assert_eq!(missing.to_string(), "programme introuvable : À faire");
        });
    }
}
