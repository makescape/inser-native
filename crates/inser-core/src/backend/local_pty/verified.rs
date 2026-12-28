//! Terminal local de session Bash. portable-pty peut remplacer un dossier disparu par HOME.
//! Il ne lance donc qu’Inser dans /, puis le fils vérifie et rejoint le dossier avant le shell.

use super::{BackendError, PtyOptions, Result, default_shell, shell_name};
use crate::i18n::tr;
use std::fs::File;
use std::io::{self, IsTerminal};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path};

/// Branche avant toute lecture de profil et initialisation de fenêtre.
pub const ARG: &str = "--verified-session-pty";
const FOLDER: &str = "INSER_PTY_SESSION_FOLDER";
const IDENTITY: &str = "INSER_PTY_SESSION_IDENTITY";

fn refused() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn fingerprint(dir: &File) -> io::Result<String> {
    let m = dir.metadata()?;
    let born = m.created()?.duration_since(std::time::UNIX_EPOCH).map_err(|_| refused())?.as_nanos();
    if born == 0 || !m.is_dir() {
        return Err(refused());
    }
    Ok(format!("{}:{}:{born}", m.dev(), m.ino()))
}

/// Même identité et même marche sans liens que le daemon, ancêtres compris.
fn open(folder: &Path, identity: &str) -> io::Result<File> {
    let mut parts = folder.components();
    if parts.next() != Some(Component::RootDir) || folder.file_name().is_none() {
        return Err(refused());
    }
    let mut dir = File::open("/")?;
    for part in parts {
        let Component::Normal(name) = part else { return Err(refused()) };
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|_| refused())?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;
        // SAFETY: un seul nom terminé par NUL, relatif au répertoire encore ouvert.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: descripteur neuf, transféré une seule fois.
        dir = unsafe { File::from_raw_fd(fd) };
    }
    if fingerprint(&dir)? != identity {
        return Err(refused());
    }
    Ok(dir)
}

pub(crate) fn options(folder: String, identity: String, cols: u16, rows: u16) -> Result<(PtyOptions, String)> {
    let (shell, _) = default_shell();
    if !Path::new(&shell).is_absolute() || open(Path::new(&folder), &identity).is_err() {
        return Err(BackendError::Other(tr(
            "Cannot verify the original session folder or local shell.",
            "Impossible de vérifier le dossier d’origine de la session ou le shell local.",
        ).into()));
    }
    let exe = std::env::current_exe()?.into_os_string().into_string().map_err(|_| refused())?;
    let options = PtyOptions {
        cwd: Some("/".into()), cols, rows,
        shell: Some(exe),
        args: vec![ARG.into()],
        env: vec![(FOLDER.into(), folder), (IDENTITY.into(), identity)],
    };
    Ok((options, shell_name(&shell)))
}

/// Dans le fils uniquement. N’accepte ni commande ni arguments de la session.
pub fn run() -> i32 {
    let enter = || -> io::Result<()> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(refused());
        }
        let folder = std::env::var(FOLDER).map_err(|_| refused())?;
        let identity = std::env::var(IDENTITY).map_err(|_| refused())?;
        let (shell, _) = default_shell();
        if !Path::new(&shell).is_absolute() {
            return Err(refused());
        }
        let dir = open(Path::new(&folder), &identity)?;
        // SAFETY: le processus intermédiaire est seul. Jamais de chdir dans le bureau.
        if unsafe { libc::fchdir(dir.as_raw_fd()) } != 0
            || std::env::current_dir()?.as_os_str() != folder.as_str()
        {
            return Err(refused());
        }
        Err(std::process::Command::new(shell)
            .env_remove(FOLDER).env_remove(IDENTITY).env("PWD", folder).exec())
    };
    if enter().is_err() {
        eprintln!("Session folder or shell unavailable. Dossier de session ou shell indisponible.");
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn dev_ins_182_terminal_verifie_la_racine_et_tous_les_ancetres() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let parent = base.join("projet");
        let folder = parent.join("atelier");
        fs::create_dir_all(&folder).unwrap();
        let original = File::open(&folder).unwrap();
        let identity = fingerprint(&original).unwrap();
        assert!(open(&folder, &identity).is_ok());
        assert!(open(&folder, "").is_err());
        assert!(open(&folder, &format!("{identity}0")).is_err());
        assert!(open(Path::new("atelier"), &identity).is_err());
        assert!(open(&parent.join("../projet/atelier"), &identity).is_err());
        let moved = base.join("ancien");
        fs::rename(&folder, &moved).unwrap();
        assert!(open(&folder, &identity).is_err());
        fs::create_dir(&folder).unwrap();
        assert!(open(&folder, &identity).is_err());
        fs::remove_dir(&folder).unwrap();
        symlink(&moved, &folder).unwrap();
        assert!(open(&folder, &identity).is_err());
        fs::remove_file(&folder).unwrap();
        fs::rename(&moved, &folder).unwrap();
        fs::rename(&parent, &moved).unwrap();
        symlink(&moved, &parent).unwrap();
        assert!(open(&folder, &identity).is_err());
    }
}
