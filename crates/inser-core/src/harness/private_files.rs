//! Petits fichiers privés du profil : dossier `0700`, fichiers `0600`, à cet utilisateur, sans lien
//! symbolique, écrits en entier ou pas du tout (fichier voisin, synchronisation, renommage,
//! synchronisation du dossier). Un fichier altéré, trop grand ou ouvert à d'autres est refusé et
//! laissé intact.
//!
//! Même règle que `harness::service`, avec une borne propre à chaque appelant.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::file_lock::Locked;
use crate::i18n::tr;
use crate::tr_format;

/// L'utilisateur effectif de ce processus.
pub(crate) fn euid() -> u32 {
    // SAFETY : geteuid ne lit que l'identité du processus.
    unsafe { libc::geteuid() }
}

fn refused(path: &Path) -> String {
    tr_format!(
        "{} is not private to this user. Nothing was opened.",
        "{} n'est pas privé à cet utilisateur. Rien n'a été ouvert.",
        path.display()
    )
}

fn unreadable(path: &Path, error: &io::Error) -> String {
    tr_format!("Could not read {}: {error}", "Lecture impossible de {} : {error}", path.display())
}

/// Un dossier ordinaire, à cet utilisateur, fermé aux autres.
pub(crate) fn check_dir(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, &e))?;
    if meta.is_dir() && meta.uid() == euid() && meta.mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(refused(path))
    }
}

/// Crée le dossier privé, ou vérifie celui qui existe, et rend son chemin résolu.
pub(crate) fn private_dir(dir: &Path) -> Result<PathBuf, String> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(tr_format!("Could not create {}: {e}", "Création impossible de {} : {e}", dir.display()));
        }
    }
    check_dir(dir)?;
    dir.canonicalize().map_err(|e| unreadable(dir, &e))
}

/// Lit un fichier privé d'au plus `max` octets ; `None` s'il est absent.
pub(crate) fn read(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(path, &e)),
    };
    let meta = file.metadata().map_err(|e| unreadable(path, &e))?;
    if !meta.is_file() || meta.uid() != euid() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(refused(path));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| unreadable(path, &e))?;
    if bytes.len() as u64 > max {
        return Err(tr_format!("{} is too large", "{} est trop grand", path.display()));
    }
    Ok(Some(bytes))
}

/// Remplace `dir/name` en entier. Un échec laisse l'ancien contenu, jamais un mélange.
pub(crate) fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = NEXT.fetch_add(1, Ordering::Relaxed);
    let staged = dir.join(format!(".{name}.{}.{stamp}", std::process::id()));
    let path = dir.join(name);
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&staged)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&staged, &path)?;
        File::open(dir)?.sync_all()
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&staged);
        tr_format!("Could not write {}: {e}", "Écriture impossible de {} : {e}", path.display())
    })
}

/// Retire un fichier ; absent, c'est déjà fait.
pub(crate) fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(tr_format!("Could not remove {}: {e}", "Suppression impossible de {} : {e}", path.display())),
    }
}

/// Le verrou exclusif d'un dossier, tenu tant que le garde vit. `None` : un autre processus le tient.
pub(crate) fn lock(dir: &Path, name: &str) -> Result<Option<Locked>, String> {
    let path = dir.join(name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| unreadable(&path, &e))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Locked::held(file))),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(unreadable(&path, &e)),
    }
}

/// Le motif quand un autre processus tient déjà le dossier.
pub(crate) fn held_elsewhere() -> String {
    tr(
        "Another Inser window with this profile already manages paired copies. Use that window.",
        "Une autre fenêtre d'Inser sur ce profil gère déjà les copies associées. Utilise cette fenêtre.",
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    #[test]
    fn a_private_file_is_replaced_whole_and_an_open_or_linked_one_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let dir = private_dir(&base.path().join("d")).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(read(&dir.join("f"), 10).unwrap(), None);
        write(&dir, "f", b"un").unwrap();
        write(&dir, "f", b"deux").unwrap();
        assert_eq!(read(&dir.join("f"), 10).unwrap().unwrap(), b"deux");
        assert_eq!(fs::metadata(dir.join("f")).unwrap().mode() & 0o777, 0o600);
        // Aucun fichier intermédiaire ne reste.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(read(&dir.join("f"), 3).is_err());
        fs::set_permissions(dir.join("f"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&dir.join("f"), 10).is_err());
        symlink(dir.join("f"), dir.join("lien")).unwrap();
        assert!(read(&dir.join("lien"), 10).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&dir).is_err());
    }

    #[test]
    fn a_folder_has_one_holder_at_a_time() {
        let base = tempfile::tempdir().unwrap();
        let dir = private_dir(&base.path().join("d")).unwrap();
        let held = lock(&dir, "l").unwrap();
        assert!(held.is_some() && lock(&dir, "l").unwrap().is_none());
        drop(held);
        assert!(lock(&dir, "l").unwrap().is_some());
    }
}
