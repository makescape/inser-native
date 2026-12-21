//! Import d'historiques Codex et Claude (US34, T174) : un lot versionné par profil cible.
//!
//! L'utilisateur choisit chaque fichier et son fournisseur ([`ImportSource`]), le compte référencé
//! (un libellé, jamais un secret), les projets remappés ou gardés et, au besoin, le dossier d'un
//! fil ; un fil sans destination explicite n'est pas importé. Les fichiers sont lus par les
//! lecteurs bornés d'`inser_core::backend::imports`, en lecture seule : aucun original n'est
//! déplacé, modifié ni effacé, rien n'est écrit à côté d'eux ni dans un worktree adopté.
//!
//! Stockage ([`Storage`], dossier de données de l'app) : une archive par conversation sous une clé
//! déterministe (profil, fournisseur, identifiant externe), écrite en entier, puis l'index du
//! profil ([`index_key`]). Une interruption entre les deux est réparée à la relance : l'archive
//! est reconnue par son empreinte de révision et l'index complété. Une même conversation ne
//! devient jamais un doublon : même révision, reconnue ; révision plus longue, mise à jour ;
//! version plus ancienne, ignorée. Le même identifiant chez deux fournisseurs donne deux fils.
//! Un index ou une archive illisible, ou d'une version future, n'est jamais écrasé.
//!
//! Le journal de l'index est minimal et privé : date, fournisseur, empreinte courte du chemin et
//! code du résultat ; ni chemin, ni contenu, ni compte. Aucun tour n'est démarré, aucun appel au
//! harness : un fil importé est une archive consultable. La reprise native et la copie d'extraits
//! dans un nouveau brouillon sont dans [`resume`].

mod resume;

use std::path::{Path, PathBuf};

use inser_core::backend::imports::{
    FolderProbe, HistoryLimits, HistoryMessage, HistoryProvider, HistoryRead, HistoryReadError, IgnoredCounts, SkippedRecord,
    probe_folder, read_history, redact,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Storage;
use crate::compose::queue::key_digest;

pub use resume::{
    EXCERPT_MAX_CHARS, ExcerptPickError, HostResumeContract, NativeRefusal, NativeResume, NewDraftRefusal, excerpt_text,
    excerpt_to_new_draft, native_resume,
};

/// Version du format des index et archives.
pub const IMPORT_FORMAT: u32 = 1;
const JOURNAL_MAX: usize = 200;
const ACCOUNT_MAX: usize = 80;
/// Fichiers au plus par lot ; au-delà, le lot entier est refusé sans rien lire.
pub const MAX_SOURCES: usize = 100;

/// Les bornes de lecture d'un fil importé : celles du lecteur, avec moins de messages et des
/// messages plus courts, pour qu'une archive reste lisible d'un bloc. Les messages au-delà sont
/// comptés comme lignes ignorées (« trop de messages »), jamais perdus en silence.
pub fn import_limits() -> HistoryLimits {
    HistoryLimits { max_messages: 2_000, max_message_chars: 16_000, ..HistoryLimits::default() }
}

/// Un lot refusé en entier : rien n'est lu ni écrit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchRefusal {
    /// Un autre import du même profil est en cours (autre volet, autre fenêtre).
    Busy,
    TooManySources { max: usize },
}

impl BatchRefusal {
    pub fn label(self) -> String {
        match self {
            Self::Busy => tr(
                "Another import of this profile is running; nothing was imported. Try again when it ends.",
                "Un autre import de ce profil est en cours ; rien n’a été importé. Réessaie quand il sera fini.",
            )
            .into(),
            Self::TooManySources { max } => tr_format!(
                "Choose at most {max} files per import; nothing was read.",
                "Choisis au plus {max} fichiers par import ; rien n’a été lu."
            ),
        }
    }
}

/// Imports en cours dans ce processus : (stockage, profil).
static RUNNING: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

fn running() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<String>> {
    RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Le stockage (son dossier, ou l'instance en mémoire partagée par ses clones) et le profil.
fn run_key(storage: &Storage, profile: &str) -> String {
    let place = match &*storage.backend.lock() {
        super::Backend::Dir(dir) => format!("dir:{}", dir.to_string_lossy()),
        super::Backend::Memory(_) => format!("mem:{:p}", std::sync::Arc::as_ptr(&storage.backend)),
    };
    format!("{place}\n{profile}")
}

/// Le profil réservé le temps d'un import ; relâché à la fin, même sur un arrêt ou une panique.
struct RunGuard(String);

impl RunGuard {
    fn take(storage: &Storage, profile: &str) -> Option<Self> {
        let key = run_key(storage, profile);
        // Le verrou est relâché avant de construire le garde : un garde refusé ne doit jamais
        // exister (son `Drop` libérerait l'import d'un autre).
        let taken = running().insert(key.clone());
        if taken { Some(Self(key)) } else { None }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// Un import de `profile` vers `storage` est en cours dans ce processus.
pub fn import_running(storage: &Storage, profile: &str) -> bool {
    running().contains(&run_key(storage, profile))
}

// --- Plan ------------------------------------------------------------------------------------

/// Un fichier choisi par l'utilisateur, avec son fournisseur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSource {
    pub provider: HistoryProvider,
    pub path: PathBuf,
    /// Libellé du compte (sans secret) ; un libellé qui contient un secret est écarté.
    pub account: Option<String>,
    /// Dossier choisi pour ce fil seul ; prime sur les remappages.
    pub destination: Option<String>,
}

/// Un projet déplacé : `from` (dossier déclaré par la source) devient `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRemap {
    pub from: String,
    pub to: String,
}

/// Le lot confirmé par l'utilisateur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPlan {
    /// Profil cible (`AgentsStore::draft_profile`).
    pub profile: String,
    pub sources: Vec<ImportSource>,
    pub remaps: Vec<ProjectRemap>,
    /// Projets gardés à leur dossier d'origine, confirmés explicitement.
    pub keep: Vec<String>,
    /// Worktrees existants à adopter : externes, jamais supprimés par Inser.
    pub adopt: Vec<PathBuf>,
}

impl ImportPlan {
    /// La destination explicite d'un fil : son dossier choisi, sinon le remappage le plus précis
    /// de son dossier d'origine, sinon ce dossier s'il est gardé. Aucune devinette.
    pub fn destination_for(&self, source: &ImportSource, origin: Option<&str>) -> Option<String> {
        if let Some(d) = source.destination.as_deref().filter(|d| absolute(d)) {
            return Some(trim_sep(d).to_string());
        }
        let origin = origin?;
        let remap = self
            .remaps
            .iter()
            .filter(|r| absolute(&r.to))
            .filter_map(|r| under(origin, &r.from).map(|rest| (trim_sep(&r.from).len(), r, rest)))
            .max_by_key(|(len, _, _)| *len);
        if let Some((_, r, rest)) = remap {
            return Some(format!("{}{rest}", trim_sep(&r.to)));
        }
        self.keep.iter().any(|k| under(origin, k).is_some()).then(|| origin.to_string())
    }
}

fn trim_sep(p: &str) -> &str {
    p.trim_end_matches(['/', '\\'])
}

fn absolute(p: &str) -> bool {
    Path::new(p).is_absolute() || p.starts_with('/') || p.starts_with("\\\\") || p.get(1..3).is_some_and(|s| s == ":\\" || s == ":/")
}

/// Le reste de `path` sous `root` (`""` si égal), à une frontière de dossier.
fn under<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = trim_sep(root);
    if root.is_empty() {
        return None;
    }
    let rest = path.strip_prefix(root)?;
    (rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\')).then_some(rest)
}

/// Un libellé de compte gardable : court, sans secret reconnaissable.
pub fn account_label(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || redact(raw).1 > 0 {
        return None;
    }
    Some(raw.chars().take(ACCOUNT_MAX).collect())
}

// --- Stockage ---------------------------------------------------------------------------------

/// Clé de l'index des imports d'un profil.
pub fn index_key(profile: &str) -> String {
    format!("inser.agents.imports.v{IMPORT_FORMAT}.{}", profile_part(profile))
}

fn profile_part(profile: &str) -> String {
    let safe = !profile.is_empty() && profile.len() <= 64 && profile.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if safe { profile.to_string() } else { format!("p-{}", &key_digest(profile)[..24]) }
}

/// Clé de l'archive d'une conversation : sans collision entre fournisseurs ni profils.
fn archive_key(profile: &str, provider: HistoryProvider, id: &str) -> String {
    let digest = key_digest(&format!("{}\n{id}", provider.key()));
    format!("{}.{}.{}", index_key(profile), provider.key(), &digest[..32])
}

/// Une conversation importée, en lecture seule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedThread {
    pub format: u32,
    pub profile: String,
    pub provider: HistoryProvider,
    /// Version du lecteur qui l'a lue.
    pub reader: String,
    pub conversation_id: String,
    pub revision: String,
    pub account: Option<String>,
    pub origin: Option<String>,
    pub destination: String,
    pub title: String,
    pub started_at: Option<String>,
    pub messages: Vec<HistoryMessage>,
    pub skipped: Vec<SkippedRecord>,
    pub skipped_total: usize,
    pub ignored: IgnoredCounts,
    pub redacted: usize,
    pub imported_at: i64,
    pub updated_at: i64,
    pub revisions: u32,
}

/// Une ligne de l'index : ce qu'il faut pour lister, sans le contenu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEntry {
    pub key: String,
    pub provider: HistoryProvider,
    pub conversation_id: String,
    pub revision: String,
    pub account: Option<String>,
    pub origin: Option<String>,
    pub destination: String,
    pub title: String,
    pub messages: usize,
    pub skipped: usize,
    pub imported_at: i64,
    pub updated_at: i64,
    pub revisions: u32,
}

impl ThreadEntry {
    fn of(key: &str, a: &ArchivedThread) -> Self {
        Self {
            key: key.to_string(),
            provider: a.provider,
            conversation_id: a.conversation_id.clone(),
            revision: a.revision.clone(),
            account: a.account.clone(),
            origin: a.origin.clone(),
            destination: a.destination.clone(),
            title: a.title.clone(),
            messages: a.messages.len(),
            skipped: a.skipped_total,
            imported_at: a.imported_at,
            updated_at: a.updated_at,
            revisions: a.revisions,
        }
    }
}

/// Un worktree existant adopté : externe, hors du cycle de suppression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptedFolder {
    pub path: String,
    pub adopted_at: i64,
}

/// Une ligne du journal : minimale et privée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub at: i64,
    pub provider: HistoryProvider,
    /// 16 caractères hexadécimaux du SHA-256 du chemin choisi.
    pub source: String,
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    format: u32,
    profile: String,
    #[serde(default)]
    threads: Vec<ThreadEntry>,
    #[serde(default)]
    adopted: Vec<AdoptedFolder>,
    #[serde(default)]
    journal: Vec<JournalEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStoreError {
    Unreadable(String),
    Corrupt,
    NewerFormat(u32),
    Missing,
    Storage(String),
}

impl std::fmt::Display for ImportStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "{}{e}", tr("Import storage unreadable: ", "stockage des imports illisible : ")),
            Self::Corrupt => f.write_str(tr(
                "Import storage is damaged; it is left untouched.",
                "Le stockage des imports est abîmé ; il est laissé tel quel.",
            )),
            Self::NewerFormat(format) => f.write_str(&tr_format!(
                "Imports were saved by a newer version of Inser (format {format}); they are left untouched.",
                "Les imports viennent d’une version plus récente d’Inser (format {format}) ; ils sont laissés tels quels."
            )),
            Self::Missing => f.write_str(tr("This imported thread no longer exists.", "Ce fil importé n’existe plus.")),
            Self::Storage(e) => write!(f, "{}{e}", tr("Could not save the import: ", "impossible d’enregistrer l’import : ")),
        }
    }
}

/// Lit une valeur versionnée : absente, `None` ; illisible ou future, une erreur (rien ne l'écrase).
fn read_versioned<T: for<'de> Deserialize<'de>>(storage: &Storage, key: &str) -> Result<Option<T>, ImportStoreError> {
    let Some(text) = storage.try_get(key).map_err(ImportStoreError::Unreadable)? else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(&text).map_err(|_| ImportStoreError::Corrupt)?;
    let format = value.get("format").and_then(Value::as_u64).ok_or(ImportStoreError::Corrupt)?;
    if format > u64::from(IMPORT_FORMAT) {
        return Err(ImportStoreError::NewerFormat(u32::try_from(format).unwrap_or(u32::MAX)));
    }
    serde_json::from_value(value).map(Some).map_err(|_| ImportStoreError::Corrupt)
}

fn read_index(storage: &Storage, profile: &str) -> Result<Index, ImportStoreError> {
    match read_versioned::<Index>(storage, &index_key(profile))? {
        Some(index) if index.profile == profile => Ok(index),
        Some(_) => Err(ImportStoreError::Corrupt),
        None => Ok(Index { format: IMPORT_FORMAT, profile: profile.to_string(), threads: vec![], adopted: vec![], journal: vec![] }),
    }
}

/// Relit l'index, applique `change` et l'écrit en entier.
fn update_index<R>(storage: &Storage, profile: &str, change: impl FnOnce(&mut Index) -> R) -> Result<R, ImportStoreError> {
    let mut index = read_index(storage, profile)?;
    let out = change(&mut index);
    index.format = IMPORT_FORMAT;
    if index.journal.len() > JOURNAL_MAX {
        let extra = index.journal.len() - JOURNAL_MAX;
        index.journal.drain(..extra);
    }
    storage.set_json(&index_key(profile), &index).map_err(ImportStoreError::Storage)?;
    Ok(out)
}

/// Les fils importés du profil, du plus récent au plus ancien.
pub fn imported_threads(storage: &Storage, profile: &str) -> Result<Vec<ThreadEntry>, ImportStoreError> {
    let mut threads = read_index(storage, profile)?.threads;
    threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.key.cmp(&b.key)));
    Ok(threads)
}

pub fn adopted_folders(storage: &Storage, profile: &str) -> Result<Vec<AdoptedFolder>, ImportStoreError> {
    Ok(read_index(storage, profile)?.adopted)
}

/// Pour l’exécution locale, une copie adoptée reste un dossier de travail
/// quel que soit le profil courant. Ne pas deviner son index depuis le lien.
pub(crate) fn all_adopted_paths(storage: &Storage) -> Result<Vec<PathBuf>, ImportStoreError> {
    let is_index = |key: &str| {
        let prefix = "inser.agents.imports.v";
        key.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
            && key[prefix.len()..].split_once('.').is_some_and(|(_, part)| !part.contains('.'))
    };
    let indexes = match &*storage.backend.lock() {
        super::Backend::Memory(map) => map.iter().filter(|(k, _)| is_index(k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
        super::Backend::Dir(dir) => inser_core::backend::preview::launch::read_profile_indexes(dir, is_index)
            .map_err(|e| ImportStoreError::Unreadable(e.to_string()))?,
    };
    let mut paths = Vec::new();
    for (key, text) in indexes {
        let index: Index = serde_json::from_str(&text).map_err(|_| ImportStoreError::Corrupt)?;
        if index.format != IMPORT_FORMAT || key != index_key(&index.profile) {
            return Err(ImportStoreError::Corrupt);
        }
        paths.extend(index.adopted.into_iter().map(|a| PathBuf::from(a.path)));
    }
    Ok(paths)
}

pub fn import_journal(storage: &Storage, profile: &str) -> Result<Vec<JournalEntry>, ImportStoreError> {
    Ok(read_index(storage, profile)?.journal)
}

/// Faux pour un worktree adopté (ou un dossier sous lui), et par prudence si l'index est illisible :
/// le cycle de suppression d'Inser doit le laisser en place.
pub fn may_dispose(storage: &Storage, profile: &str, path: &Path) -> bool {
    let Ok(index) = read_index(storage, profile) else { return false };
    let path = path.to_string_lossy();
    !index.adopted.iter().any(|a| under(&path, &a.path).is_some())
}

/// L'archive d'une conversation importée.
pub fn load_thread(storage: &Storage, profile: &str, provider: HistoryProvider, id: &str) -> Result<ArchivedThread, ImportStoreError> {
    let key = archive_key(profile, provider, id);
    match read_archive(storage, &key, profile)? {
        Some(a) if a.provider == provider && a.conversation_id == id => Ok(a),
        Some(_) => Err(ImportStoreError::Corrupt),
        None => Err(ImportStoreError::Missing),
    }
}

fn read_archive(storage: &Storage, key: &str, profile: &str) -> Result<Option<ArchivedThread>, ImportStoreError> {
    match read_versioned::<ArchivedThread>(storage, key)? {
        Some(a) if a.profile != profile => Err(ImportStoreError::Corrupt),
        other => Ok(other),
    }
}

// --- Aperçu -----------------------------------------------------------------------------------

/// Ce que l'import ferait d'une conversation déjà connue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownState {
    New,
    Imported,
    NewRevision,
    OlderRevision,
}

impl KnownState {
    pub fn label(self) -> &'static str {
        match self {
            Self::New => tr("New thread", "Nouveau fil"),
            Self::Imported => tr("Already imported", "Déjà importé"),
            Self::NewRevision => tr("Newer version", "Version plus récente"),
            Self::OlderRevision => tr("Older version, ignored", "Version plus ancienne, ignorée"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewThread {
    pub conversation_id: String,
    pub title: String,
    pub origin: Option<String>,
    pub destination: Option<String>,
    pub messages: usize,
    pub skipped: usize,
    pub ignored: IgnoredCounts,
    pub redacted: usize,
    pub state: KnownState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewEntry {
    /// Nom du fichier seul.
    pub source: String,
    pub provider: HistoryProvider,
    pub account: Option<String>,
    pub read: Result<PreviewThread, HistoryReadError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPreview {
    pub entries: Vec<PreviewEntry>,
    /// Dossiers d'origine distincts, à remapper ou garder.
    pub origins: Vec<String>,
    pub index_error: Option<ImportStoreError>,
    /// Lot refusé en entier (trop de fichiers) : rien n'a été lu.
    pub refused: Option<BatchRefusal>,
}

impl ImportPreview {
    /// Chaque fil lisible a une destination.
    pub fn ready(&self) -> bool {
        self.index_error.is_none()
            && self.refused.is_none()
            && self.entries.iter().any(|e| e.read.is_ok())
            && self.entries.iter().all(|e| e.read.as_ref().map_or(true, |t| t.destination.is_some()))
    }
}

fn file_label(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn known_state(existing: Option<&ArchivedThread>, read: &HistoryRead) -> KnownState {
    match existing {
        None => KnownState::New,
        Some(old) if old.revision == read.revision => KnownState::Imported,
        Some(old) if older(read, old) => KnownState::OlderRevision,
        Some(_) => KnownState::NewRevision,
    }
}

/// `read` est une version antérieure de `old` : ses messages en sont un début strict.
fn older(read: &HistoryRead, old: &ArchivedThread) -> bool {
    read.messages.len() < old.messages.len() && old.messages.starts_with(&read.messages)
}

/// Lit les sources choisies sans rien écrire : volumes, ignorés, mappage et état.
pub fn preview_import(storage: &Storage, plan: &ImportPlan) -> ImportPreview {
    let mut preview = ImportPreview { index_error: read_index(storage, &plan.profile).err(), ..Default::default() };
    if plan.sources.len() > MAX_SOURCES {
        preview.refused = Some(BatchRefusal::TooManySources { max: MAX_SOURCES });
        return preview;
    }
    for source in &plan.sources {
        let read = read_history(source.provider, &source.path, &import_limits()).map(|r| {
            let existing = read_archive(storage, &archive_key(&plan.profile, r.provider, &r.conversation_id), &plan.profile).ok().flatten();
            if let Some(origin) = &r.cwd {
                preview.origins.push(origin.clone());
            }
            PreviewThread {
                destination: plan.destination_for(source, r.cwd.as_deref()),
                state: known_state(existing.as_ref(), &r),
                conversation_id: r.conversation_id,
                title: r.title,
                origin: r.cwd,
                messages: r.messages.len(),
                skipped: r.skipped_total,
                ignored: r.ignored,
                redacted: r.redacted,
            }
        });
        preview.entries.push(PreviewEntry {
            source: file_label(&source.path),
            provider: source.provider,
            account: account_label(source.account.as_deref()),
            read,
        });
    }
    preview.origins.sort();
    preview.origins.dedup();
    preview
}

// --- Import -----------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportFailure {
    Read(HistoryReadError),
    Storage(ImportStoreError),
    /// L'archive existante n'est pas lisible ou vient d'une version future : laissée telle quelle.
    Archive(ImportStoreError),
    Index(ImportStoreError),
    Collision,
}

impl std::fmt::Display for ImportFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) => e.fmt(f),
            Self::Storage(e) | Self::Archive(e) | Self::Index(e) => e.fmt(f),
            Self::Collision => f.write_str(tr(
                "Another thread already uses this place; nothing was overwritten.",
                "Un autre fil occupe déjà cette place ; rien n’a été écrasé.",
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
    Imported,
    Updated,
    AlreadyImported,
    KeptNewer,
    NeedsDestination,
    Failed(ImportFailure),
}

impl ItemOutcome {
    /// Code stable (journal, tests).
    pub fn code(&self) -> String {
        match self {
            Self::Imported => "imported".into(),
            Self::Updated => "updated".into(),
            Self::AlreadyImported => "already-imported".into(),
            Self::KeptNewer => "kept-newer".into(),
            Self::NeedsDestination => "needs-destination".into(),
            Self::Failed(ImportFailure::Read(e)) => format!("failed:{}", e.code()),
            Self::Failed(ImportFailure::Storage(_)) => "failed:storage".into(),
            Self::Failed(ImportFailure::Archive(_)) => "failed:archive".into(),
            Self::Failed(ImportFailure::Index(_)) => "failed:index".into(),
            Self::Failed(ImportFailure::Collision) => "failed:collision".into(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Imported => tr("Imported as a read-only archive", "Importé en archive en lecture seule").into(),
            Self::Updated => tr("Newer version imported", "Version plus récente importée").into(),
            Self::AlreadyImported => tr("Already imported", "Déjà importé").into(),
            Self::KeptNewer => tr("A newer version is already imported", "Une version plus récente est déjà importée").into(),
            Self::NeedsDestination => tr("Choose a destination project", "Choisis un projet de destination").into(),
            Self::Failed(f) => f.to_string(),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportEntry {
    pub source: String,
    pub provider: HistoryProvider,
    pub account: Option<String>,
    pub conversation_id: Option<String>,
    pub title: String,
    pub origin: Option<String>,
    pub destination: Option<String>,
    pub messages: usize,
    pub skipped: Vec<SkippedRecord>,
    pub skipped_total: usize,
    pub ignored: IgnoredCounts,
    pub redacted: usize,
    pub outcome: ItemOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdoptOutcome {
    Adopted,
    AlreadyAdopted,
    Refused(FolderProbe),
    Failed(ImportStoreError),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub entries: Vec<ReportEntry>,
    pub adopted: Vec<(PathBuf, AdoptOutcome)>,
    /// Arrêté avant la fin : la relance reprend là où il s'est arrêté.
    pub interrupted: bool,
    /// Lot refusé en entier : rien n'a été lu ni écrit.
    pub refused: Option<BatchRefusal>,
}

impl ImportReport {
    fn count(&self, f: impl Fn(&ItemOutcome) -> bool) -> usize {
        self.entries.iter().filter(|e| f(&e.outcome)).count()
    }

    pub fn summary(&self) -> String {
        if let Some(refused) = self.refused {
            return refused.label();
        }
        let imported = self.count(|o| matches!(o, ItemOutcome::Imported | ItemOutcome::Updated));
        let known = self.count(|o| matches!(o, ItemOutcome::AlreadyImported | ItemOutcome::KeptNewer));
        let failed = self.count(ItemOutcome::failed);
        let pending = self.count(|o| matches!(o, ItemOutcome::NeedsDestination));
        let mut out = tr_format!(
            "{imported} threads imported · {known} already known · {failed} failed · {pending} without destination",
            "{imported} fils importés · {known} déjà connus · {failed} en échec · {pending} sans destination"
        );
        if self.interrupted {
            out.push_str(tr(" · interrupted, run it again to resume", " · interrompu, relance pour reprendre"));
        }
        out
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Importe le lot `plan`. `proceed(n)` est demandé avant chaque fichier (`n` déjà traités) ;
/// faux arrête proprement : chaque fil déjà écrit l'est en entier et sera reconnu à la relance.
/// Aucun tour n'est démarré. Un lot trop grand, ou un autre import du même profil en cours, est
/// refusé en entier ([`ImportReport::refused`]) sans rien lire ni écrire.
pub fn run_import(storage: &Storage, plan: &ImportPlan, proceed: &mut dyn FnMut(usize) -> bool) -> ImportReport {
    let mut report = ImportReport::default();
    if plan.sources.len() > MAX_SOURCES {
        report.refused = Some(BatchRefusal::TooManySources { max: MAX_SOURCES });
        return report;
    }
    let Some(_guard) = RunGuard::take(storage, &plan.profile) else {
        report.refused = Some(BatchRefusal::Busy);
        return report;
    };
    if let Err(e) = read_index(storage, &plan.profile) {
        report.entries = plan.sources.iter().map(|s| blank_entry(s, ItemOutcome::Failed(ImportFailure::Index(e.clone())))).collect();
        return report;
    }
    for path in &plan.adopt {
        let outcome = adopt(storage, &plan.profile, path);
        report.adopted.push((path.clone(), outcome));
    }
    for (done, source) in plan.sources.iter().enumerate() {
        if !proceed(done) {
            report.interrupted = true;
            break;
        }
        report.entries.push(import_one(storage, plan, source));
    }
    report
}

fn adopt(storage: &Storage, profile: &str, path: &Path) -> AdoptOutcome {
    let probe = probe_folder(path);
    if probe != FolderProbe::Directory {
        return AdoptOutcome::Refused(probe);
    }
    let path = trim_sep(&path.to_string_lossy()).to_string();
    let result = update_index(storage, profile, |index| {
        if index.adopted.iter().any(|a| a.path == path) {
            return AdoptOutcome::AlreadyAdopted;
        }
        index.adopted.push(AdoptedFolder { path, adopted_at: now_ms() });
        AdoptOutcome::Adopted
    });
    result.unwrap_or_else(AdoptOutcome::Failed)
}

fn blank_entry(source: &ImportSource, outcome: ItemOutcome) -> ReportEntry {
    ReportEntry {
        source: file_label(&source.path),
        provider: source.provider,
        account: account_label(source.account.as_deref()),
        conversation_id: None,
        title: String::new(),
        origin: None,
        destination: None,
        messages: 0,
        skipped: vec![],
        skipped_total: 0,
        ignored: IgnoredCounts::default(),
        redacted: 0,
        outcome,
    }
}

fn journal(index: &mut Index, source: &ImportSource, outcome: &ItemOutcome) {
    index.journal.push(JournalEntry {
        at: now_ms(),
        provider: source.provider,
        source: key_digest(&source.path.to_string_lossy())[..16].to_string(),
        outcome: outcome.code(),
    });
}

fn import_one(storage: &Storage, plan: &ImportPlan, source: &ImportSource) -> ReportEntry {
    let mut entry = blank_entry(source, ItemOutcome::NeedsDestination);
    let read = match read_history(source.provider, &source.path, &import_limits()) {
        Ok(read) => read,
        Err(e) => {
            entry.outcome = ItemOutcome::Failed(ImportFailure::Read(e));
            // Erreur traçable sans chemin ni contenu ; un refus du stockage ne change pas l'issue.
            let _ = update_index(storage, &plan.profile, |index| journal(index, source, &entry.outcome));
            return entry;
        }
    };
    entry.conversation_id = Some(read.conversation_id.clone());
    entry.title = read.title.clone();
    entry.origin = read.cwd.clone();
    entry.messages = read.messages.len();
    entry.skipped = read.skipped.clone();
    entry.skipped_total = read.skipped_total;
    entry.ignored = read.ignored;
    entry.redacted = read.redacted;
    let Some(destination) = plan.destination_for(source, read.cwd.as_deref()) else {
        return entry;
    };
    entry.destination = Some(destination.clone());

    let key = archive_key(&plan.profile, read.provider, &read.conversation_id);
    let existing = match read_archive(storage, &key, &plan.profile) {
        Ok(existing) => existing,
        Err(e) => {
            entry.outcome = ItemOutcome::Failed(ImportFailure::Archive(e));
            return entry;
        }
    };
    let account = account_label(source.account.as_deref());
    let now = now_ms();
    let fresh = |imported_at: i64, revisions: u32| ArchivedThread {
        format: IMPORT_FORMAT,
        profile: plan.profile.clone(),
        provider: read.provider,
        reader: read.provider.format().to_string(),
        conversation_id: read.conversation_id.clone(),
        revision: read.revision.clone(),
        account: account.clone(),
        origin: read.cwd.clone(),
        destination: destination.clone(),
        title: read.title.clone(),
        started_at: read.started_at.clone(),
        messages: read.messages.clone(),
        skipped: read.skipped.clone(),
        skipped_total: read.skipped_total,
        ignored: read.ignored,
        redacted: read.redacted,
        imported_at,
        updated_at: now,
        revisions,
    };
    let (outcome, archive, write) = match existing {
        None => (ItemOutcome::Imported, fresh(now, 1), true),
        Some(old) if old.provider != read.provider || old.conversation_id != read.conversation_id => {
            entry.outcome = ItemOutcome::Failed(ImportFailure::Collision);
            return entry;
        }
        Some(old) if old.revision == read.revision && old.destination == destination && old.account == account => {
            (ItemOutcome::AlreadyImported, old, false)
        }
        // Même révision, nouveau projet ou compte : seule la fiche change.
        Some(old) if old.revision == read.revision => {
            (ItemOutcome::Updated, ArchivedThread { destination: destination.clone(), account: account.clone(), updated_at: now, ..old }, true)
        }
        Some(old) if older(&read, &old) => (ItemOutcome::KeptNewer, old, false),
        Some(old) => (ItemOutcome::Updated, fresh(old.imported_at, old.revisions.saturating_add(1)), true),
    };
    if write && let Err(e) = storage.set_json(&key, &archive) {
        entry.outcome = ItemOutcome::Failed(ImportFailure::Storage(ImportStoreError::Storage(e)));
        return entry;
    }
    // L'index suit l'archive ; il est aussi réparé quand l'archive était déjà là.
    let line = ThreadEntry::of(&key, &archive);
    let indexed = update_index(storage, &plan.profile, |index| {
        match index.threads.iter_mut().find(|t| t.key == key) {
            Some(t) => *t = line,
            None => index.threads.push(line),
        }
        journal(index, source, &outcome);
    });
    entry.outcome = match indexed {
        Ok(()) => outcome,
        Err(e) => ItemOutcome::Failed(ImportFailure::Storage(e)),
    };
    entry
}
