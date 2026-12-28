//! Le contenu des fichiers non suivis, montrés comme ajoutés en entier dans le dossier courant.
//!
//! Git les liste sans les comparer. Ils sont lus ici directement : ni git ni aucun programme, donc aucun
//! filtre ni réglage du dépôt. Seuls sont ouverts ceux que `ls-files --others --exclude-standard` a
//! nommés, s'ils sont des fichiers ordinaires. Chaque dossier du chemin s'ouvre depuis le précédent sans
//! suivre de lien : un chemin remplacé pendant la lecture ne mène jamais hors du dossier de la session.

use std::collections::HashSet;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use super::{Budget, ChangeStatus, ComparedFile, ComparedLine, MAX_FILES, MAX_FILE_LINES, Omitted, Part, Site, Whole, run_ok};
use crate::backend::{Backend, Result};

/// Fichiers lus au plus ; au-delà, ils sont listés sans leurs lignes.
pub(super) const MAX_READ: usize = 500;
/// Taille d'un fichier lu, et de tous.
pub(super) const MAX_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

/// Termine la lecture du dossier sans ajouter les non suivis à l’index.
/// L’empreinte porte aussi sur les lignes affichées quand seul leur texte change.
pub(super) async fn append(
    backend: &dyn Backend, repo: Site<'_>, files: &mut Vec<ComparedFile>, budget: Budget,
    tracked: &[&[u8]], net: bool,
) -> Result<(usize, u64)> {
    let listing = run_ok(backend, repo.command(&["ls-files", "--others", "--exclude-standard", "-z"])).await?;
    let mut stamp = DefaultHasher::new();
    tracked.hash(&mut stamp);
    listing.stdout.hash(&mut stamp);
    let mut paths: Vec<&[u8]> = listing.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
    let available = MAX_FILES.saturating_sub(files.len());
    let mut omitted = files.len().saturating_sub(MAX_FILES);
    files.truncate(MAX_FILES);
    if net && !paths.is_empty() {
        // Une suppression indexée puis une recréation non suivie sont deux états
        // distincts en vue locale. Le diff net ne permet pas de les additionner.
        let known: HashSet<_> = files.iter().map(|file| file.path.as_str()).collect();
        let mut ambiguous = HashSet::new();
        paths.retain(|&path| {
            let name = String::from_utf8_lossy(nested(path).unwrap_or(path));
            if known.contains(name.as_ref()) {
                ambiguous.insert(name);
                return false;
            }
            true
        });
        files.retain(|file| !ambiguous.contains(file.path.as_str()));
        omitted += ambiguous.len();
    }
    paths.sort_unstable();
    omitted += paths.len().saturating_sub(available);
    paths.truncate(available);
    let contents = if backend.is_remote() {
        paths.iter().map(|_| Content::omitted(Omitted::Remote)).collect()
    } else {
        read(repo.root, paths.iter().map(|path| path.to_vec()).collect(), budget).await
    };
    files.extend(paths.into_iter().zip(contents).map(|(path, content)| {
        let nested = nested(path);
        content.binary.hash(&mut stamp);
        content.omitted.hash(&mut stamp);
        content.whole.map(|whole| whole.lines).hash(&mut stamp);
        for line in &content.lines {
            line.text.hash(&mut stamp);
        }
        ComparedFile {
            part: Part::Untracked,
            status: ChangeStatus::Untracked,
            path: String::from_utf8_lossy(nested.unwrap_or(path)).into_owned(),
            old_path: None,
            binary: content.binary,
            lines: content.lines,
            omitted: content.omitted.filter(|_| nested.is_none()),
            whole: content.whole,
            repository: nested.is_some(),
        }
    }));
    Ok((omitted, stamp.finish()))
}

/// Ce que montre un fichier non suivi.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Content {
    pub(super) binary: bool,
    pub(super) lines: Vec<ComparedLine>,
    pub(super) omitted: Option<Omitted>,
    pub(super) whole: Option<Whole>,
}

impl Content {
    fn omitted(reason: Omitted) -> Self {
        Self { omitted: Some(reason), ..Self::default() }
    }
}

/// Le contenu de chacun de `paths`, dans l'ordre, tel que git les nomme sous `root`.
pub(super) async fn read(root: &Path, paths: Vec<Vec<u8>>, mut budget: Budget) -> Vec<Content> {
    let root: PathBuf = root.to_path_buf();
    let count = paths.len();
    let read = tokio::task::spawn_blocking(move || {
        let mut bytes = MAX_TOTAL_BYTES;
        let content = |(i, path): (usize, &Vec<u8>)| if i < MAX_READ { one(&root, path, &mut budget, &mut bytes) } else { Content::omitted(Omitted::TotalLimit) };
        paths.iter().enumerate().map(content).collect::<Vec<_>>()
    });
    // Une lecture interrompue ne se présente pas comme des fichiers vides.
    read.await.unwrap_or_else(|_| (0..count).map(|_| Content::omitted(Omitted::Unreadable)).collect())
}

fn one(root: &Path, path: &[u8], budget: &mut Budget, bytes: &mut u64) -> Content {
    if nested(path).is_some() {
        return Content::default();
    }
    // Sans ligne encore permise, il est lu quand même : son compte reste juste.
    if *bytes == 0 {
        return Content::omitted(Omitted::TotalLimit);
    }
    let read = open(root, path).and_then(|file| match file {
        Some(file) if file.metadata()?.len() <= MAX_BYTES => {
            let mut content = Vec::new();
            file.take(MAX_BYTES + 1).read_to_end(&mut content)?;
            Ok(Some(content).filter(|content| content.len() as u64 <= MAX_BYTES).ok_or(Omitted::TooLarge))
        }
        Some(_) => Ok(Err(Omitted::TooLarge)),
        None => Ok(Err(Omitted::NotFile)),
    });
    let content = match read {
        Ok(Ok(content)) => content,
        Ok(Err(reason)) => return Content::omitted(reason),
        Err(_) => return Content::omitted(Omitted::Unreadable),
    };
    *bytes = bytes.saturating_sub(content.len() as u64);
    // Comme git : un octet nul au début dit un fichier binaire.
    if content[..content.len().min(8000)].contains(&0) {
        return Content { binary: true, ..Content::default() };
    }
    let mut all: Vec<&[u8]> = content.split(|b| *b == b'\n').collect();
    if content.is_empty() || content.ends_with(b"\n") {
        all.pop();
    }
    let limit = budget.left.min(MAX_FILE_LINES);
    let lines: Vec<ComparedLine> = (1u32..).zip(all.iter().take(limit)).map(|(n, line)| ComparedLine { old: None, new: Some(n), text: String::from_utf8_lossy(line).into_owned() }).collect();
    budget.left -= lines.len();
    let cut = all.len() > limit;
    let omitted = cut.then_some(if budget.left == 0 { Omitted::TotalLimit } else { Omitted::FileLimit });
    let whole = cut.then_some(Whole { lines: all.len(), added: all.len(), removed: 0 });
    Content { binary: false, lines, omitted, whole }
}

/// Git finit par `/` le chemin d'un dépôt imbriqué, qu'il liste sans y entrer : ce chemin, sans la barre.
pub(super) fn nested(path: &[u8]) -> Option<&[u8]> {
    path.strip_suffix(b"/")
}

/// Un nom que git ne donne jamais seul : il remonterait ou resterait sur place.
fn sideways(segment: &[u8]) -> bool {
    matches!(segment, b"" | b"." | b"..")
}

/// Ouvre un fichier ordinaire sous `root`. `None` : un lien, un dossier ou un fichier spécial, jamais ouvert.
#[cfg(unix)]
fn open(root: &Path, path: &[u8]) -> io::Result<Option<File>> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut at = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(root)?;
    let mut segments = path.split(|b| *b == b'/').peekable();
    while let Some(segment) = segments.next() {
        if sideways(segment) {
            return Ok(None);
        }
        let name = CString::new(segment)?;
        let last = segments.peek().is_none();
        // SAFETY: `at` est ouvert, `name` finit par un octet nul, et `stat` n'est lu qu'après un succès.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(at.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if stat.st_mode & libc::S_IFMT != if last { libc::S_IFREG } else { libc::S_IFDIR } {
            return Ok(None);
        }
        let kind = if last { libc::O_NONBLOCK } else { libc::O_DIRECTORY };
        // SAFETY: comme ci-dessus ; le descripteur rendu n'appartient qu'au `File` créé aussitôt.
        let opened = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind) };
        if opened < 0 {
            let error = io::Error::last_os_error();
            // Remplacé par un lien depuis la vérification.
            return if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) { Ok(None) } else { Err(error) };
        }
        at = unsafe { File::from_raw_fd(opened) };
    }
    Ok(at.metadata()?.is_file().then_some(at))
}

#[cfg(not(unix))]
fn open(root: &Path, path: &[u8]) -> io::Result<Option<File>> {
    let path = std::str::from_utf8(path).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut full = root.to_path_buf();
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        if sideways(segment.as_bytes()) || segment.contains(['\\', ':']) {
            return Ok(None);
        }
        full.push(segment);
        let kind = std::fs::symlink_metadata(&full)?.file_type();
        if kind.is_symlink() || if segments.peek().is_none() { !kind.is_file() } else { !kind.is_dir() } {
            return Ok(None);
        }
    }
    let file = File::open(&full)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

#[cfg(test)]
mod tests;
