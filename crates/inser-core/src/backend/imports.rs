//! Lecteurs locaux bornés des historiques Codex et Claude (US34, T175).
//!
//! Seul le fichier que l'utilisateur a choisi est lu, en lecture seule : aucun dossier n'est
//! parcouru, aucun dossier personnel deviné, aucune configuration ni jeton consulté, aucun lien
//! suivi (le fichier choisi lui-même ne doit pas être un lien, et il doit rester le même entre le
//! contrôle et l'ouverture). La taille du fichier, de chaque ligne, le nombre et la longueur des
//! messages sont bornés.
//!
//! Chaque fournisseur a son lecteur versionné ([`HistoryProvider::format`]) : un fichier Claude
//! choisi comme Codex est refusé ([`HistoryReadError::WrongFormat`]), et inversement. Chaque ligne
//! est validée seule : une ligne illisible est isolée ([`SkippedRecord`]) sans perdre le reste.
//! Seuls les messages visibles de l'utilisateur et de l'agent sont gardés ; outils, sorties de
//! commandes, raisonnements, contexte injecté et sous-agents sont comptés comme ignorés
//! ([`IgnoredCounts`]), jamais importés ni interprétés. Les secrets reconnaissables sont masqués.

mod claude;
mod codex;
mod redact;
#[cfg(test)]
mod tests;

use std::fs::{File, Metadata};
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;

pub use redact::{REDACTED, redact};

/// L'outil CLI dont vient l'historique : choisi par l'utilisateur pour chaque fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryProvider {
    Codex,
    Claude,
}

impl HistoryProvider {
    pub const ALL: [Self; 2] = [Self::Codex, Self::Claude];

    /// Identifiant stable (clés, journal).
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }

    /// Nom affiché (nom propre, identique dans les deux langues).
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
        }
    }

    /// Version du lecteur : un format futur aura son propre lecteur.
    pub fn format(self) -> &'static str {
        match self {
            Self::Codex => "codex-rollout-jsonl-v1",
            Self::Claude => "claude-project-jsonl-v1",
        }
    }
}

/// Bornes de lecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryLimits {
    pub max_file_bytes: u64,
    pub max_line_bytes: usize,
    pub max_messages: usize,
    /// En caractères ; au-delà, le message est coupé et marqué.
    pub max_message_chars: usize,
    /// Lignes ignorées détaillées (numéro et raison) ; les suivantes sont seulement comptées.
    pub max_skipped_listed: usize,
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 32 * 1024 * 1024,
            max_line_bytes: 2 * 1024 * 1024,
            max_messages: 5_000,
            max_message_chars: 32_000,
            max_skipped_listed: 50,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryRole {
    User,
    Assistant,
}

impl HistoryRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => tr("You", "Toi"),
            Self::Assistant => tr("Agent", "Agent"),
        }
    }
}

/// Un message visible, texte seul.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMessage {
    pub role: HistoryRole,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Pourquoi une ligne n'a pas été lue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    InvalidJson,
    NotUtf8,
    LineTooLong,
    /// Dernière ligne coupée (écriture en cours ou fichier tronqué).
    PartialLastLine,
    UnexpectedShape,
    /// Ligne d'une autre conversation que celle du fichier.
    OtherConversation,
    TooManyMessages,
}

impl SkipReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidJson => "invalid-json",
            Self::NotUtf8 => "not-utf8",
            Self::LineTooLong => "line-too-long",
            Self::PartialLastLine => "partial-last-line",
            Self::UnexpectedShape => "unexpected-shape",
            Self::OtherConversation => "other-conversation",
            Self::TooManyMessages => "too-many-messages",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::InvalidJson => tr("unreadable JSON", "JSON illisible"),
            Self::NotUtf8 => tr("not UTF-8 text", "texte non UTF-8"),
            Self::LineTooLong => tr("line too long", "ligne trop longue"),
            Self::PartialLastLine => tr("incomplete last line", "dernière ligne incomplète"),
            Self::UnexpectedShape => tr("unexpected record", "enregistrement inattendu"),
            Self::OtherConversation => tr("belongs to another conversation", "appartient à une autre conversation"),
            Self::TooManyMessages => tr("message limit reached", "limite de messages atteinte"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedRecord {
    /// Numéro de ligne, à partir de 1.
    pub line: usize,
    pub reason: SkipReason,
}

/// Enregistrements lisibles volontairement non importés.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoredCounts {
    /// Appels d'outils, commandes et leurs sorties.
    pub tools: usize,
    /// Raisonnements (jamais montrés).
    pub reasoning: usize,
    /// Contexte injecté, instructions, commandes locales, messages système.
    pub context: usize,
    /// Le reste : métadonnées, compteurs, sous-agents, types inconnus.
    pub other: usize,
}

impl IgnoredCounts {
    pub fn total(&self) -> usize {
        self.tools + self.reasoning + self.context + self.other
    }
}

/// Une conversation lue et validée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRead {
    pub provider: HistoryProvider,
    pub conversation_id: String,
    /// Dossier de travail déclaré par la source (jamais visité).
    pub cwd: Option<String>,
    pub started_at: Option<String>,
    /// Résumé de la source ou première ligne du premier message ; vide sinon.
    pub title: String,
    pub messages: Vec<HistoryMessage>,
    pub skipped: Vec<SkippedRecord>,
    pub skipped_total: usize,
    pub ignored: IgnoredCounts,
    /// Secrets masqués.
    pub redacted: usize,
    /// Empreinte de révision : SHA-256 hexadécimal des octets lus.
    pub revision: String,
    pub source_bytes: u64,
}

/// Le fichier entier est refusé.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HistoryReadError {
    #[error("{}", tr("The selected file no longer exists.", "Le fichier choisi n’existe plus."))]
    Missing,
    #[error("{}", tr("Links are not followed: choose the file itself.", "Les liens ne sont pas suivis : choisis le fichier lui-même."))]
    Link,
    #[error("{}", tr("Not a regular file.", "Ce n’est pas un fichier ordinaire."))]
    NotAFile,
    #[error("{}", tr("The path must be absolute.", "Le chemin doit être absolu."))]
    Relative,
    #[error("{}", super::file_too_large(size.div_ceil(1024 * 1024), limit / (1024 * 1024)))]
    TooLarge { size: u64, limit: u64 },
    #[error("{}", tr("The file changed while it was read. Try again.", "Le fichier a changé pendant la lecture. Réessaie."))]
    Changed,
    #[error("{prefix}{0}", prefix = tr("Unreadable file: ", "fichier illisible : "))]
    Unreadable(String),
    #[error("{}", wrong_format(*.0))]
    WrongFormat(HistoryProvider),
    #[error("{}", tr("No conversation found in this file.", "Aucune conversation trouvée dans ce fichier."))]
    NoConversation,
    #[error("{}", tr("Invalid conversation identifier.", "Identifiant de conversation invalide."))]
    InvalidId,
}

fn wrong_format(provider: HistoryProvider) -> String {
    let name = provider.label();
    crate::tr_format!("This file is not a {name} history.", "Ce fichier n’est pas un historique {name}.")
}

impl HistoryReadError {
    /// Code stable pour le journal (sans chemin ni contenu).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Link => "link",
            Self::NotAFile => "not-a-file",
            Self::Relative => "relative",
            Self::TooLarge { .. } => "too-large",
            Self::Changed => "changed",
            Self::Unreadable(_) => "unreadable",
            Self::WrongFormat(_) => "wrong-format",
            Self::NoConversation => "no-conversation",
            Self::InvalidId => "invalid-id",
        }
    }
}

/// Lit le fichier `path` choisi par l'utilisateur comme un historique `provider`.
pub fn read_history(provider: HistoryProvider, path: &Path, limits: &HistoryLimits) -> Result<HistoryRead, HistoryReadError> {
    inspect_history(provider, path, limits, |read, _| read)
}

/// Vérifie un prolongement sur les octets qui ont produit les messages. Les octets
/// non masqués ne sortent pas du lecteur et ne sont jamais relus par un autre chemin.
pub struct HistoryPrefix<'a>(&'a [u8]);

impl HistoryPrefix<'_> {
    pub fn extends(&self, revision: &str, previous_size: Option<u64>) -> bool {
        use ring::digest::{Context, SHA256, digest};

        if let Some(size) = previous_size {
            return size > 0 && size < self.0.len() as u64 && hex(digest(&SHA256, &self.0[..size as usize]).as_ref()) == revision;
        }

        // Anciennes archives sans taille. Une seule passe aux frontières JSONL
        // possibles (avec ou sans le dernier saut de ligne), jamais un hachage
        // complet à chaque ligne. Les messages visibles seuls ne suffisent pas.
        if revision.len() != 64 || !revision.is_ascii() {
            return false;
        }
        let Ok(expected) = (0..64).step_by(2).map(|i| u8::from_str_radix(&revision[i..i + 2], 16)).collect::<Result<Vec<_>, _>>() else {
            return false;
        };
        let mut hash = Context::new(&SHA256);
        for line in self.0.split_inclusive(|&byte| byte == b'\n') {
            let Some(content) = line.strip_suffix(b"\n") else { break };
            hash.update(content);
            if !content.is_empty() && hash.clone().finish().as_ref() == expected {
                return true;
            }
            hash.update(b"\n");
            if !content.is_empty() && hash.clone().finish().as_ref() == expected {
                return true;
            }
        }
        false
    }
}

/// Compare éventuellement une révision déjà gardée à cette lecture bornée.
pub fn inspect_history<T>(
    provider: HistoryProvider, path: &Path, limits: &HistoryLimits,
    inspect: impl FnOnce(HistoryRead, HistoryPrefix<'_>) -> T,
) -> Result<T, HistoryReadError> {
    let bytes = read_selected(path, limits.max_file_bytes)?;
    let mut b = Builder::new(limits);
    let lines = split_lines(&bytes, limits);
    let meta = match provider {
        HistoryProvider::Codex => codex::parse(lines, &mut b)?,
        HistoryProvider::Claude => claude::parse(lines, &mut b)?,
    };
    if b.messages.is_empty() {
        return Err(HistoryReadError::NoConversation);
    }
    b.skipped.sort_by_key(|s| s.line);
    let title = meta.title.filter(|t| !t.is_empty()).unwrap_or_else(|| {
        b.messages
            .iter()
            .find(|m| m.role == HistoryRole::User)
            .map(|m| m.text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string())
            .unwrap_or_default()
    });
    let read = HistoryRead {
        provider,
        conversation_id: meta.id,
        cwd: meta.cwd,
        started_at: meta.started_at,
        title: truncate_chars(&title, 120).0,
        messages: b.messages,
        skipped: b.skipped,
        skipped_total: b.skipped_total,
        ignored: b.ignored,
        redacted: b.redacted,
        revision: hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref()),
        source_bytes: bytes.len() as u64,
    };
    Ok(inspect(read, HistoryPrefix(&bytes)))
}

/// Ce qu'est un dossier choisi (worktree à adopter), sans le parcourir ni suivre de lien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProbe {
    Directory,
    Missing,
    Link,
    NotADirectory,
    Relative,
    Unreadable,
}

impl FolderProbe {
    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => tr("Folder found.", "Dossier trouvé."),
            Self::Missing => tr("The folder no longer exists.", "Le dossier n’existe plus."),
            Self::Link => tr("Links are not followed: choose the folder itself.", "Les liens ne sont pas suivis : choisis le dossier lui-même."),
            Self::NotADirectory => tr("Not a folder.", "Ce n’est pas un dossier."),
            Self::Relative => tr("The path must be absolute.", "Le chemin doit être absolu."),
            Self::Unreadable => tr("The folder cannot be read.", "Le dossier est illisible."),
        }
    }
}

pub fn probe_folder(path: &Path) -> FolderProbe {
    if !path.is_absolute() {
        return FolderProbe::Relative;
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => FolderProbe::Link,
        Ok(m) if m.is_dir() => FolderProbe::Directory,
        Ok(_) => FolderProbe::NotADirectory,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FolderProbe::Missing,
        Err(_) => FolderProbe::Unreadable,
    }
}

// --- Lecture bornée ---------------------------------------------------------------------------

fn read_selected(path: &Path, max: u64) -> Result<Vec<u8>, HistoryReadError> {
    if !path.is_absolute() {
        return Err(HistoryReadError::Relative);
    }
    let before = std::fs::symlink_metadata(path).map_err(io_error)?;
    if before.file_type().is_symlink() {
        return Err(HistoryReadError::Link);
    }
    if !before.is_file() {
        return Err(HistoryReadError::NotAFile);
    }
    if before.len() > max {
        return Err(HistoryReadError::TooLarge { size: before.len(), limit: max });
    }
    let file = File::open(path).map_err(io_error)?;
    let opened = file.metadata().map_err(io_error)?;
    if !same_file(&before, &opened) {
        return Err(HistoryReadError::Changed);
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    file.take(max + 1).read_to_end(&mut bytes).map_err(io_error)?;
    if bytes.len() as u64 > max {
        return Err(HistoryReadError::TooLarge { size: bytes.len() as u64, limit: max });
    }
    Ok(bytes)
}

fn io_error(e: std::io::Error) -> HistoryReadError {
    if e.kind() == std::io::ErrorKind::NotFound {
        HistoryReadError::Missing
    } else {
        // Le genre seul : le message d'origine peut citer le chemin.
        HistoryReadError::Unreadable(e.kind().to_string())
    }
}

#[cfg(unix)]
fn same_file(before: &Metadata, opened: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    opened.is_file() && before.dev() == opened.dev() && before.ino() == opened.ino()
}

#[cfg(not(unix))]
fn same_file(before: &Metadata, opened: &Metadata) -> bool {
    opened.is_file() && before.len() == opened.len() && before.modified().ok() == opened.modified().ok()
}

/// Chaque ligne non vide avec son numéro : un objet JSON, ou la raison de l'isoler. Le lecteur
/// isole dans l'ordre du fichier.
pub(super) type Lines = Vec<(usize, Result<Value, SkipReason>)>;

fn split_lines(bytes: &[u8], limits: &HistoryLimits) -> Lines {
    let ends_with_newline = bytes.last() == Some(&b'\n');
    let segments: Vec<&[u8]> = bytes.split(|c| *c == b'\n').collect();
    let count = segments.len();
    let mut out = Vec::new();
    for (i, seg) in segments.into_iter().enumerate() {
        let number = i + 1;
        let last = i + 1 == count;
        let seg = seg.strip_suffix(b"\r").unwrap_or(seg);
        if seg.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let line = if seg.len() > limits.max_line_bytes {
            Err(SkipReason::LineTooLong)
        } else {
            match std::str::from_utf8(seg) {
                Err(_) => Err(SkipReason::NotUtf8),
                Ok(text) => match serde_json::from_str::<Value>(text) {
                    Ok(v) if v.is_object() => Ok(v),
                    Ok(_) => Err(SkipReason::UnexpectedShape),
                    Err(_) if last && !ends_with_newline => Err(SkipReason::PartialLastLine),
                    Err(_) => Err(SkipReason::InvalidJson),
                },
            }
        };
        out.push((number, line));
    }
    out
}

// --- Construction commune ---------------------------------------------------------------------

/// Ce qu'un lecteur rend en plus des messages.
pub(super) struct Meta {
    pub id: String,
    pub cwd: Option<String>,
    pub started_at: Option<String>,
    pub title: Option<String>,
}

pub(super) struct Builder<'a> {
    limits: &'a HistoryLimits,
    pub messages: Vec<HistoryMessage>,
    pub skipped: Vec<SkippedRecord>,
    pub skipped_total: usize,
    pub ignored: IgnoredCounts,
    pub redacted: usize,
}

impl<'a> Builder<'a> {
    fn new(limits: &'a HistoryLimits) -> Self {
        Self { limits, messages: vec![], skipped: vec![], skipped_total: 0, ignored: IgnoredCounts::default(), redacted: 0 }
    }

    pub fn skip(&mut self, line: usize, reason: SkipReason) {
        self.skipped_total += 1;
        if self.skipped.len() < self.limits.max_skipped_listed {
            self.skipped.push(SkippedRecord { line, reason });
        }
    }

    /// Un message visible : secrets masqués, longueur bornée, vide ignoré.
    pub fn message(&mut self, line: usize, role: HistoryRole, text: &str, at: Option<&str>) {
        if text.trim().is_empty() {
            return;
        }
        if self.messages.len() >= self.limits.max_messages {
            self.skip(line, SkipReason::TooManyMessages);
            return;
        }
        let (clean, masked) = redact(text);
        self.redacted += masked;
        let (text, truncated) = truncate_chars(clean.trim_end(), self.limits.max_message_chars);
        self.messages.push(HistoryMessage { role, text, at: at.and_then(timestamp), truncated });
    }

    /// Un texte court de la source (titre) : masqué, borné.
    pub fn short_text(&mut self, text: &str, max: usize) -> String {
        let (clean, masked) = redact(text.trim());
        self.redacted += masked;
        truncate_chars(clean.lines().next().unwrap_or_default().trim(), max).0
    }
}

/// Identifiant externe réutilisable comme clé : 1 à 128 caractères `[A-Za-z0-9._:-]`.
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        && !id.starts_with('.')
}

/// Un dossier déclaré par la source : absolu, borné, sans caractère de contrôle. Jamais visité.
pub(super) fn cwd(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?;
    let absolute = s.starts_with('/')
        || s.starts_with("\\\\")
        || (s.len() > 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && matches!(s.as_bytes()[2], b'/' | b'\\'));
    (absolute && s.len() <= 4096 && !s.chars().any(char::is_control)).then(|| s.to_string())
}

/// Un horodatage court et ASCII, gardé tel quel.
pub(super) fn timestamp(s: &str) -> Option<String> {
    (!s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_graphic())).then(|| s.to_string())
}

/// Texte d'un contexte injecté plutôt que d'un message (instructions, environnement, commandes).
pub(super) fn injected(text: &str) -> bool {
    const MARKERS: [&str; 10] = [
        "<environment_context>",
        "<user_instructions>",
        "<permissions instructions>",
        "<system-reminder>",
        "<command-name>",
        "<command-message>",
        "<command-args>",
        "<local-command-stdout>",
        "<local-command-stderr>",
        "# AGENTS.md instructions",
    ];
    let t = text.trim_start();
    MARKERS.iter().any(|m| t.starts_with(m))
}

pub(super) fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (format!("{}…", &text[..at]), true),
        None => (text.to_string(), false),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
