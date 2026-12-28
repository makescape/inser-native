//! Lecture bornée de lignes d'un fichier à un commit donné, en lecture seule (US10, AC-10.2 :
//! « charger le bloc omis » d'un diff de session).
//!
//! Tout passe par `Backend::exec` avec des arguments en vecteur : aucun shell, aucun texte de
//! l'utilisateur interprété. Seules des commandes de lecture sont lancées (`rev-parse`,
//! `ls-tree`, `cat-file`) ; rien n'est écrit dans le dépôt. Les transports de git sont interdits
//! et la récupération paresseuse d'objets absents (clone partiel) est coupée : aucun accès réseau.
//!
//! Refus explicites : chemin non relatif ou sortant (`..`, absolu, `\`, `:`), révision qui n'est
//! pas un identifiant de commit ou qu'on ne trouve pas, dossier qui n'est pas la racine d'un dépôt,
//! fichier absent à cette révision, entrée qui n'est pas un fichier ordinaire (lien symbolique,
//! sous-module, dossier), fichier trop gros, binaire ou non UTF-8, plage invalide, trop longue ou
//! au-delà de la fin du fichier.
//!
//! [`read_folder_lines`] lit les mêmes lignes dans le fichier du dossier, quand la révision n'est pas
//! dans le dépôt (le Kernel garde les points d'une session sur place dans son propre historique) ou
//! que le diff finit à la copie de travail. Rien n'y garantit le contenu : les lignes visibles du
//! diff doivent y être, aux mêmes numéros, sinon la lecture est refusée.

use std::path::Path;

use tokio::io::AsyncReadExt as _;

use crate::backend::Backend;
use crate::i18n::tr;
use crate::tr_format;

/// Lignes lues au plus en une demande.
pub const MAX_LINES: u32 = 1_000;
/// Taille maximale du fichier lu à la révision.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Texte rendu au plus (somme des lignes).
pub const MAX_BYTES: usize = 256 * 1024;

/// Les plafonds appliqués (réduits dans les tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub lines: u32,
    pub file_bytes: u64,
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { lines: MAX_LINES, file_bytes: MAX_FILE_BYTES, bytes: MAX_BYTES }
    }
}

/// Les lignes `first..first + lines.len()` (numérotées à partir de 1) de `path` au commit
/// `commit`, sans fin de ligne (`\n` ou `\r\n`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineBlock {
    /// Identifiant complet du commit lu ; `None` : le fichier du dossier.
    pub commit: Option<String>,
    pub path: String,
    pub first: u32,
    pub lines: Vec<String>,
    /// Nombre de lignes du fichier lu.
    pub total: u32,
}

/// Pourquoi les lignes ne sont pas rendues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadLinesError {
    /// Chemin vide, absolu, avec `..`, `.`, `\`, `:` ou un caractère de commande.
    Path,
    /// Pas un identifiant de commit (4 à 64 chiffres hexadécimaux).
    Revision,
    /// Plage vide, inversée ou commençant à 0.
    Range,
    TooManyLines { limit: u32 },
    /// Le dossier n'est pas la racine d'un dépôt Git local.
    NotRepository,
    UnknownRevision,
    /// Le fichier n'existe pas à cette révision.
    Missing,
    /// Lien symbolique, sous-module ou dossier.
    NotFile,
    TooLarge { bytes: u64, limit: u64 },
    Binary,
    NotUtf8,
    /// La plage dépasse la fin du fichier (`lines` lignes).
    OutOfRange { lines: u32 },
    /// Le fichier du dossier n'a plus les lignes visibles du diff, ou n'est plus là.
    FileChanged,
    /// Échec de git ou du backend.
    Backend(String),
}

impl ReadLinesError {
    pub fn message(&self) -> String {
        match self {
            Self::Path => tr("This file path is not inside the repository.", "Ce chemin de fichier n’est pas dans le dépôt.").into(),
            Self::Revision => tr("This revision is not a commit identifier.", "Cette révision n’est pas un identifiant de commit.").into(),
            Self::Range => tr("This line range is empty or invalid.", "Cette plage de lignes est vide ou invalide.").into(),
            Self::TooManyLines { limit } => tr_format!(
                "Too many lines to load at once (at most {}).",
                "Trop de lignes à charger d’un coup ({} au plus).",
                limit
            ),
            Self::NotRepository => tr(
                "This folder is not the root of a local Git repository.",
                "Ce dossier n’est pas la racine d’un dépôt Git local.",
            )
            .into(),
            Self::UnknownRevision => tr("This revision is not in the repository.", "Cette révision est absente du dépôt.").into(),
            Self::Missing => tr("This file does not exist at this revision.", "Ce fichier n’existe pas à cette révision.").into(),
            Self::NotFile => tr(
                "At this revision, this path is a link, a submodule or a folder, not a file.",
                "À cette révision, ce chemin est un lien, un sous-module ou un dossier, pas un fichier.",
            )
            .into(),
            Self::TooLarge { bytes, limit } => tr_format!(
                "This file is too large to read ({} bytes, at most {}).",
                "Ce fichier est trop gros pour être lu ({} octets, {} au plus).",
                bytes,
                limit
            ),
            Self::Binary => tr("This file is binary at this revision.", "Ce fichier est binaire à cette révision.").into(),
            Self::NotUtf8 => tr("This file is not UTF-8 text at this revision.", "Ce fichier n’est pas du texte UTF-8 à cette révision.").into(),
            Self::OutOfRange { lines } => tr_format!(
                "These lines are past the end of the file ({} lines at this revision).",
                "Ces lignes dépassent la fin du fichier ({} lignes à cette révision).",
                lines
            ),
            Self::FileChanged => tr(
                "The file changed since this diff. Reload the changes.",
                "Le fichier a changé depuis ce diff. Recharge les changements.",
            )
            .into(),
            Self::Backend(error) => tr_format!("Git could not read the lines: {}", "Git n’a pas pu lire les lignes : {}", error),
        }
    }
}

impl std::fmt::Display for ReadLinesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for ReadLinesError {}

/// Les lignes `first..=last` de `path` (relatif à `repo`, séparateur `/`) au commit `rev`.
pub async fn read_lines(backend: &dyn Backend, repo: &Path, rev: &str, path: &str, first: u32, last: u32) -> Result<LineBlock, ReadLinesError> {
    read_lines_with(backend, repo, rev, path, first, last, Limits::default()).await
}

/// [`read_lines`], mais une plage qui dépasse la fin du fichier s'y arrête : les lignes manquantes
/// ne sont pas un refus, et `total` dit où finit le fichier.
pub async fn read_lines_to_end(backend: &dyn Backend, repo: &Path, rev: &str, path: &str, first: u32, last: u32) -> Result<LineBlock, ReadLinesError> {
    read_range(backend, repo, rev, path, first, last, Limits::default(), true).await
}

/// [`read_lines`] avec d'autres plafonds.
pub async fn read_lines_with(
    backend: &dyn Backend, repo: &Path, rev: &str, path: &str, first: u32, last: u32, limits: Limits,
) -> Result<LineBlock, ReadLinesError> {
    read_range(backend, repo, rev, path, first, last, limits, false).await
}

#[allow(clippy::too_many_arguments)]
async fn read_range(
    backend: &dyn Backend, repo: &Path, rev: &str, path: &str, first: u32, last: u32, limits: Limits, to_end: bool,
) -> Result<LineBlock, ReadLinesError> {
    checked(repo, path, first, last, limits)?;
    if !commit_id(rev) {
        return Err(ReadLinesError::Revision);
    }
    // La racine d'un arbre de travail, pas un sous-dossier : le chemin est relatif à elle.
    let prefix = exec(backend, command(repo, &["rev-parse", "--show-prefix"])).await?;
    if !prefix.success() || !prefix.stdout_text().trim().is_empty() {
        return Err(ReadLinesError::NotRepository);
    }
    let spec = format!("{rev}^{{commit}}");
    let resolved = exec(backend, command(repo, &["rev-parse", "--verify", "--quiet", &spec])).await?;
    let commit = resolved.stdout_text().trim().to_string();
    if !resolved.success() || !matches!(commit.len(), 40 | 64) || !commit_id(&commit) || !commit.starts_with(&rev.to_ascii_lowercase()) {
        return Err(ReadLinesError::UnknownRevision);
    }
    // L'entrée de l'arbre du commit : un lien n'y est qu'un blob de type 120000, jamais suivi.
    let listed = exec(backend, command(repo, &["ls-tree", "-z", "--full-tree", &commit, "--", path])).await?;
    if !listed.success() {
        return Err(ReadLinesError::Backend(super::failure_text(&listed)));
    }
    let entry = listed.stdout.split(|b| *b == 0).filter_map(|raw| {
        let raw = std::str::from_utf8(raw).ok()?;
        let (meta, name) = raw.split_once('\t')?;
        let mut meta = meta.split(' ');
        Some((meta.next()?.to_string(), meta.next()?.to_string(), meta.next()?.to_string(), name))
    }).find(|(.., name)| *name == path);
    let Some((mode, kind, blob, _)) = entry else { return Err(ReadLinesError::Missing) };
    if kind != "blob" || !matches!(mode.as_str(), "100644" | "100755") || !commit_id(&blob) {
        return Err(ReadLinesError::NotFile);
    }
    let size = exec(backend, command(repo, &["cat-file", "-s", &blob])).await?;
    let size = size.success().then(|| size.stdout_text().trim().parse::<u64>().ok()).flatten()
        .ok_or_else(|| ReadLinesError::Backend(super::failure_text(&size)))?;
    if size > limits.file_bytes {
        return Err(ReadLinesError::TooLarge { bytes: size, limit: limits.file_bytes });
    }
    let content = exec(backend, command(repo, &["cat-file", "blob", &blob])).await?;
    if !content.success() || content.stdout.len() as u64 != size {
        return Err(ReadLinesError::Backend(super::failure_text(&content)));
    }
    let text = text_of(content.stdout)?;
    let (lines, total) = pick(&all_lines(&text), first, last, limits, to_end)?;
    Ok(LineBlock { commit: Some(commit), path: path.to_string(), first, lines, total })
}

/// Les lignes `first..=last` du fichier `path` tel qu'il est dans le dossier `folder`, si chaque ligne
/// de `visible` (numéro, texte) y est toujours. `to_end` : comme [`read_lines_to_end`]. Aucun lien
/// n'est suivi sous `folder`.
pub async fn read_folder_lines(
    folder: &Path, path: &str, first: u32, last: u32, to_end: bool, visible: &[(u32, String)],
) -> Result<LineBlock, ReadLinesError> {
    let limits = Limits::default();
    checked(folder, path, first, last, limits)?;
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => ReadLinesError::FileChanged,
        _ => ReadLinesError::Backend(e.to_string()),
    };
    let mut full = folder.to_path_buf();
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        full.push(segment);
        let kind = tokio::fs::symlink_metadata(&full).await.map_err(io)?.file_type();
        if kind.is_symlink() || (segments.peek().is_none() && !kind.is_file()) {
            return Err(ReadLinesError::NotFile);
        }
    }
    let mut bytes = Vec::new();
    let file = tokio::fs::File::open(&full).await.map_err(io)?;
    file.take(limits.file_bytes + 1).read_to_end(&mut bytes).await.map_err(io)?;
    if bytes.len() as u64 > limits.file_bytes {
        return Err(ReadLinesError::TooLarge { bytes: bytes.len() as u64, limit: limits.file_bytes });
    }
    let text = text_of(bytes)?;
    let all = all_lines(&text);
    let same = |(number, expected): &(u32, String)| {
        let found = number.checked_sub(1).and_then(|i| all.get(i as usize));
        found.is_some_and(|found| end_trimmed(found) == end_trimmed(expected))
    };
    if !visible.iter().all(same) {
        return Err(ReadLinesError::FileChanged);
    }
    let (lines, total) = pick(&all, first, last, limits, to_end)?;
    Ok(LineBlock { commit: None, path: path.to_string(), first, lines, total })
}

/// Ce qui se refuse avant toute lecture.
fn checked(folder: &Path, path: &str, first: u32, last: u32, limits: Limits) -> Result<(), ReadLinesError> {
    if !relative_path(path) {
        return Err(ReadLinesError::Path);
    }
    if first == 0 || last < first {
        return Err(ReadLinesError::Range);
    }
    if last - first >= limits.lines {
        return Err(ReadLinesError::TooManyLines { limit: limits.lines });
    }
    if !folder.is_absolute() {
        return Err(ReadLinesError::NotRepository);
    }
    Ok(())
}

fn text_of(content: Vec<u8>) -> Result<String, ReadLinesError> {
    if content[..content.len().min(8000)].contains(&0) {
        return Err(ReadLinesError::Binary);
    }
    String::from_utf8(content).map_err(|_| ReadLinesError::NotUtf8)
}

fn all_lines(text: &str) -> Vec<&str> {
    let mut all: Vec<&str> = text.split('\n').collect();
    if text.is_empty() || text.ends_with('\n') {
        all.pop();
    }
    all
}

fn end_trimmed(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// Les lignes `first..=last` et le nombre total ; `to_end` : la fin du fichier peut venir avant.
fn pick(all: &[&str], first: u32, last: u32, limits: Limits, to_end: bool) -> Result<(Vec<String>, u32), ReadLinesError> {
    let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
    if last > total && !to_end {
        return Err(ReadLinesError::OutOfRange { lines: total });
    }
    let last = last.min(total);
    let from = (first - 1).min(last);
    let lines: Vec<String> = all[from as usize..last as usize].iter().map(|l| end_trimmed(l).to_string()).collect();
    let bytes = lines.iter().map(String::len).sum::<usize>() + lines.len().saturating_sub(1);
    if bytes > limits.bytes {
        return Err(ReadLinesError::TooLarge { bytes: bytes as u64, limit: limits.bytes as u64 });
    }
    Ok((lines, total))
}

/// Relatif au dépôt, sans détour : aucun segment vide, `.` ou `..`, ni `\`, `:` ou commande.
fn relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

/// Un identifiant de commit, complet ou abrégé : jamais un nom, une option ou une expression.
fn commit_id(rev: &str) -> bool {
    (4..=64).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Une commande git de lecture : messages en anglais, aucun transport, aucune récupération
/// paresseuse d'objet.
fn command(repo: &Path, args: &[&str]) -> crate::backend::ExecRequest {
    let mut request = super::english(super::request(repo, args));
    request.env.push(("GIT_NO_LAZY_FETCH".into(), "1".into()));
    request.env.push(("GIT_ALLOW_PROTOCOL".into(), String::new()));
    request
}

async fn exec(backend: &dyn Backend, request: crate::backend::ExecRequest) -> Result<crate::backend::ExecOutput, ReadLinesError> {
    super::run(backend, request).await.map_err(|error| match error {
        // Le dossier de travail n'existe pas.
        crate::backend::BackendError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => ReadLinesError::NotRepository,
        other => ReadLinesError::Backend(other.to_string()),
    })
}

#[cfg(test)]
mod tests;
