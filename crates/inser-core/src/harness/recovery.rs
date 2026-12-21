//! La reprise d'un profil termorcharness 0.2.x (RPC 2) dans le profil Kernel d'inser, sur une
//! copie privée. Le système de fichiers seulement : la conversion du journal et de `mcp.json`,
//! l'ouverture par un vrai Kernel et le choix de l'utilisateur appartiennent à l'appelant
//! (`prepare`), hors du fil de l'interface et avant le lancement du Kernel.
//!
//! La source n'est jamais écrite : ni fichier ajouté, ni verrou créé, ni effacement. La copie se
//! prépare dans un dossier privé à côté de la destination (même volume), vérifiée fichier par
//! fichier (SHA-256), puis devient la destination en un seul renommage exclusif sous macOS
//! (`renameatx_np` + `RENAME_EXCL`), qui ne remplace jamais rien, pas même un dossier vide.
//! Ailleurs, la reprise est refusée plutôt que d'imiter cette garantie. Une destination déjà là,
//! même vide, n'est jamais touchée : rejouer la demande signale la coexistence.
use crate::i18n::tr;
use crate::tr_format;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Le journal de termorcharness : sa présence fait un profil historique.
const JOURNAL: &str = "journal.sqlite3";
/// Le verrou de `termorcharnessd` (`File::try_lock` exclusif, 0.2.23).
const LEGACY_LOCK: &str = "termorcharnessd.lock";
/// Le verrou du Kernel : un dossier qui le porte a déjà servi à un Kernel (orcli ou inser).
const KERNEL_LOCK: &str = "termorch-kerneld.lock";

/// Ce que la reprise offre au démarrage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Pas de profil historique : le démarrage reste inchangé.
    NoLegacy,
    /// Seul le profil historique existe : la reprise peut être proposée.
    Offered,
    /// Les deux existent : le profil Kernel sert, l'ancien reste où il est.
    Coexist,
}

/// Ce que la reprise ferait, sans rien créer ni verrouiller.
pub fn inspect(source: &Path, destination: &Path, bash: &Path) -> Result<Availability, String> {
    absolute(source, destination, bash)?;
    if !legacy(source)? {
        return Ok(Availability::NoLegacy);
    }
    distinct(source, destination, bash)?;
    match fs::symlink_metadata(destination) {
        Ok(_) => Ok(Availability::Coexist),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Availability::Offered),
        Err(e) => Err(failure(destination, &e)),
    }
}

/// Copie `source` vers `destination`, appelle `prepare` sur la copie vérifiée puis la publie.
/// Tout échec ou annulation avant la publication retire la copie préparée et laisse la
/// destination absente ; la source n'est jamais écrite.
pub fn recover(
    source: &Path,
    destination: &Path,
    bash: &Path,
    cancel: &AtomicBool,
    prepare: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    absolute(source, destination, bash)?;
    if !legacy(source)? {
        return Err(tr_format!(
            "No termorcharness data to recover in {}.",
            "Aucune donnée termorcharness à reprendre dans {}.",
            source.display()
        ));
    }
    distinct(source, destination, bash)?;
    #[cfg(target_os = "macos")]
    return macos::recover(source, destination, cancel, prepare);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (cancel, prepare);
        Err(tr(
            "Recovering a termorcharness profile is only available on macOS. The old profile is unchanged.",
            "La reprise d'un profil termorcharness n'est disponible que sous macOS. L'ancien profil est inchangé.",
        )
        .to_owned())
    }
}

fn absolute(source: &Path, destination: &Path, bash: &Path) -> Result<(), String> {
    for path in [source, destination, bash] {
        let plain = path.is_absolute()
            && path.file_name().is_some()
            && !path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir));
        if !plain {
            return Err(tr_format!(
                "{} is not an absolute folder path.",
                "{} n'est pas le chemin absolu d'un dossier.",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Un profil historique : un dossier réel (pas un lien) avec un journal régulier non vide, jamais
/// ouvert par un Kernel. Ce qui ressemble à un profil sans en être un sûrement est refusé.
fn legacy(source: &Path) -> Result<bool, String> {
    let ambiguous = |what: &str| {
        Err(tr_format!(
            "{} is ambiguous ({what}). Nothing was copied: check TERMORCHARNESS_DATA, then try again.",
            "{} est ambigu ({what}). Rien n'a été copié : vérifie TERMORCHARNESS_DATA puis réessaie.",
            source.display()
        ))
    };
    match lstat(source)? {
        None => return Ok(false),
        Some(m) if m.file_type().is_symlink() => return ambiguous(tr("symbolic link", "lien symbolique")),
        Some(m) if !m.is_dir() => return ambiguous(tr("not a folder", "pas un dossier")),
        Some(_) => {}
    }
    match lstat(&source.join(JOURNAL))? {
        None => return Ok(false),
        Some(m) if !m.is_file() => return ambiguous(tr("the journal is not a regular file", "le journal n'est pas un fichier ordinaire")),
        Some(m) if m.len() == 0 => return Ok(false),
        Some(_) => {}
    }
    if lstat(&source.join(KERNEL_LOCK))?.is_some() {
        return ambiguous(tr("a Kernel already used this folder", "un Kernel a déjà utilisé ce dossier"));
    }
    Ok(true)
}

/// L'ancien profil, la destination et le profil Bash : distincts et jamais l'un dans l'autre,
/// liens symboliques, racines réelles et casse (APFS l'ignore par défaut) compris.
fn distinct(source: &Path, destination: &Path, bash: &Path) -> Result<(), String> {
    for (a, b) in [(source, destination), (source, bash), (destination, bash)] {
        if related(a, b)? {
            return Err(tr_format!(
                "{} and {} must be distinct folders, neither inside the other. Nothing was copied: change TERMORCHARNESS_DATA, ORCHARNESS_KERNEL_DATA or ORCHARNESS_BASH_DATA, then try again.",
                "{} et {} doivent être des dossiers distincts, l'un hors de l'autre. Rien n'a été copié : change TERMORCHARNESS_DATA, ORCHARNESS_KERNEL_DATA ou ORCHARNESS_BASH_DATA puis réessaie.",
                a.display(),
                b.display()
            ));
        }
    }
    Ok(())
}

fn related(a: &Path, b: &Path) -> Result<bool, String> {
    let (a, b) = (real(a)?, real(b)?);
    let folded = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let (fa, fb) = (folded(&a), folded(&b));
    if fa.starts_with(&fb) || fb.starts_with(&fa) {
        return Ok(true);
    }
    // Les alias que le texte ne montre pas (montages, liens fermes) : l'un est-il un ancêtre de
    // l'autre sur le disque ?
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        let inside = |child: &Path, parent: &Path| id(parent).is_some_and(|p| child.ancestors().any(|a| id(a) == Some(p)));
        if inside(&a, &b) || inside(&b, &a) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Le chemin réel : l'ancêtre existant le plus long résolu, puis le reste tel quel.
fn real(path: &Path) -> Result<PathBuf, String> {
    let mut existing = path;
    let mut rest = Vec::new();
    while lstat(existing)?.is_none() {
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else { break };
        rest.push(name);
        existing = parent;
    }
    let mut out = existing.canonicalize().map_err(|e| failure(existing, &e))?;
    out.extend(rest.iter().rev());
    Ok(out)
}

fn lstat(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failure(path, &e)),
    }
}

/// Le chemin et l'erreur du système : jamais un contenu.
fn failure(path: &Path, error: &io::Error) -> String {
    tr_format!("{}: {error}", "{} : {error}", path.display())
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    /// L'espace libre vu par la reprise, pour éprouver le refus sans remplir un disque.
    static FREE_SPACE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::file_lock::Locked;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::sync::atomic::Ordering;

    /// La marge laissée au-delà de la copie, pour la conversion du journal par `prepare`.
    const MARGIN: u64 = 64 << 20;
    const CHUNK: usize = 1 << 20;

    type Id = (u64, u64);

    fn id(m: &fs::Metadata) -> Id {
        (m.dev(), m.ino())
    }

    /// Une entrée de la source, telle que relevée avant la copie et revérifiée avant publication.
    #[derive(Debug, PartialEq, Eq)]
    struct Entry {
        rel: PathBuf,
        dir: bool,
        id: Id,
        len: u64,
        mtime: (i64, i64),
        executable: bool,
    }

    pub(super) fn recover(
        source: &Path,
        destination: &Path,
        cancel: &AtomicBool,
        prepare: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let real = real(destination)?;
        let (Some(parent), Some(name)) = (real.parent(), real.file_name()) else {
            return Err(failure(destination, &io::ErrorKind::InvalidInput.into()));
        };
        // Entre deux reprises : le verrou du dossier parent, sans y créer de fichier.
        let parent_dir = File::open(parent).map_err(|e| failure(parent, &e))?;
        let parent_id = id(&parent_dir.metadata().map_err(|e| failure(parent, &e))?);
        if !fs::metadata(parent).is_ok_and(|m| m.is_dir() && id(&m) == parent_id) {
            return Err(failure(parent, &io::ErrorKind::NotADirectory.into()));
        }
        let _parent_held = lock(&parent_dir, parent, tr_format!(
            "Another recovery into {} is in progress. Wait for it to finish, then try again.",
            "Une autre reprise vers {} est en cours. Attends qu'elle se termine puis réessaie.",
            parent.display()
        ))?;
        // Le verrou de termorcharnessd, tenu jusqu'à la publication : le daemon ne peut ni
        // tourner ni démarrer pendant la copie. Sans lui, l'exclusivité ne se prouve pas.
        let lock_path = source.join(LEGACY_LOCK);
        let daemon = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&lock_path)
            .ok()
            .filter(|f| f.metadata().is_ok_and(|m| m.is_file()))
            .ok_or_else(|| tr_format!(
                "{} has no {LEGACY_LOCK}, so Inser cannot check that termorcharness is stopped. Start and quit termorcharness once, then try again.",
                "{} n'a pas de {LEGACY_LOCK} : Inser ne peut pas vérifier que termorcharness est arrêté. Lance puis quitte termorcharness une fois, puis réessaie.",
                source.display()
            ))?;
        let daemon_id = id(&daemon.metadata().map_err(|e| failure(&lock_path, &e))?);
        let _daemon_held = lock(&daemon, &lock_path, tr_format!(
            "termorcharness is using {}. Quit it (and Inser if it runs the termorcharness package), then try again.",
            "termorcharness utilise {}. Quitte-le (ainsi qu'Inser s'il lance le paquet termorcharness) puis réessaie.",
            source.display()
        ))?;
        absent(&real)?;
        let entries = scan(source)?;
        space(parent, &entries)?;
        stop(cancel)?;

        let staging = Staging::create(parent, name)?;
        for entry in &entries {
            stop(cancel)?;
            copy(source, &staging.path, entry, cancel)?;
        }
        File::open(&staging.path).and_then(|d| d.sync_all()).map_err(|e| failure(&staging.path, &e))?;
        stop(cancel)?;
        prepare(&staging.path)?;
        stop(cancel)?;

        // Revalidation sous verrous : la source n'a pas bougé, les verrous et les dossiers sont
        // toujours ceux du départ, la destination toujours absente.
        if scan(source)? != entries || !lstat(&lock_path)?.is_some_and(|m| id(&m) == daemon_id) {
            return Err(changed(source));
        }
        if !fs::metadata(parent).is_ok_and(|m| id(&m) == parent_id) || !staging.ours() {
            return Err(failure(parent, &io::ErrorKind::NotFound.into()));
        }
        absent(&real)?;
        rename_exclusive(&staging.path, &real).map_err(|e| match e.raw_os_error() {
            Some(libc::EEXIST | libc::ENOTEMPTY) => coexist(&real),
            _ => failure(&real, &e),
        })?;
        staging.published();
        let _ = parent_dir.sync_all();
        Ok(())
    }

    fn stop(cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::SeqCst) {
            return Err(tr(
                "Recovery cancelled. Nothing was published and the termorcharness profile is unchanged.",
                "Reprise annulée. Rien n'a été publié et le profil termorcharness est inchangé.",
            )
            .to_owned());
        }
        Ok(())
    }

    /// Rendu explicitement à la fin de la reprise, réussie ou non (US50, `crate::file_lock`) : une
    /// copie du descripteur héritée par un enfant ne bloque ni la reprise suivante ni le daemon.
    fn lock<'a>(file: &'a File, path: &Path, busy: String) -> Result<Locked<&'a File>, String> {
        match file.try_lock() {
            Ok(()) => Ok(Locked::held(file)),
            Err(fs::TryLockError::WouldBlock) => Err(busy),
            Err(fs::TryLockError::Error(e)) => Err(failure(path, &e)),
        }
    }

    fn coexist(destination: &Path) -> String {
        tr_format!(
            "{} already exists: the Kernel keeps this profile and the termorcharness profile stays where it is. Nothing was copied or replaced.",
            "{} existe déjà : le Kernel garde ce profil et le profil termorcharness reste à sa place. Rien n'a été copié ni remplacé.",
            destination.display()
        )
    }

    fn absent(destination: &Path) -> Result<(), String> {
        match lstat(destination)? {
            None => Ok(()),
            Some(_) => Err(coexist(destination)),
        }
    }

    /// Chaque dossier et fichier ordinaire de la source, sans suivre de lien. Un lien ou un
    /// fichier spécial (tube, socket, périphérique) arrête la reprise et est nommé.
    fn scan(source: &Path) -> Result<Vec<Entry>, String> {
        let mut entries = Vec::new();
        let mut obstacles = Vec::new();
        let mut stack = vec![PathBuf::new()];
        while let Some(rel) = stack.pop() {
            let dir = source.join(&rel);
            let mut children = fs::read_dir(&dir)
                .and_then(|list| list.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>())
                .map_err(|e| failure(&dir, &e))?;
            children.sort();
            for child in children {
                let rel = rel.join(child);
                let path = source.join(&rel);
                let m = fs::symlink_metadata(&path).map_err(|e| failure(&path, &e))?;
                if !(m.is_dir() || m.is_file()) {
                    obstacles.push(rel);
                    continue;
                }
                if m.is_dir() {
                    stack.push(rel.clone());
                }
                entries.push(Entry {
                    dir: m.is_dir(),
                    id: id(&m),
                    len: if m.is_file() { m.len() } else { 0 },
                    mtime: (m.mtime(), m.mtime_nsec()),
                    executable: m.is_file() && m.mode() & 0o111 != 0,
                    rel,
                });
            }
        }
        if !obstacles.is_empty() {
            obstacles.sort();
            let list = obstacles.iter().take(5).map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
            return Err(tr_format!(
                "{} contains symbolic links or special files that Inser does not copy: {list}. Nothing was copied: remove or replace them in a copy you control, then try again.",
                "{} contient des liens symboliques ou des fichiers spéciaux qu'Inser ne copie pas : {list}. Rien n'a été copié : utilise une copie que tu contrôles ou un outil de conversion Orcharness.",
                source.display()
            ));
        }
        entries.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(entries)
    }

    fn space(parent: &Path, entries: &[Entry]) -> Result<(), String> {
        let needed = entries.iter().fold(MARGIN, |total, e| {
            total.saturating_add(e.len.div_ceil(4096).saturating_mul(4096)).saturating_add(4096)
        });
        let free = free_space(parent)?;
        if free < needed {
            return Err(tr_format!(
                "Not enough space next to {}: {} MB needed, {} MB free. Nothing was copied: free some space, then try again.",
                "Pas assez d'espace à côté de {} : {} Mo nécessaires, {} Mo libres. Rien n'a été copié : libère de l'espace puis réessaie.",
                parent.display(),
                needed.div_ceil(1 << 20),
                free >> 20
            ));
        }
        Ok(())
    }

    fn free_space(dir: &Path) -> Result<u64, String> {
        #[cfg(test)]
        if let Some(free) = FREE_SPACE.with(|f| f.get()) {
            return Ok(free);
        }
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|e| failure(dir, &e.into()))?;
        // SAFETY : chaîne terminée par un zéro et structure remplie par l'appel.
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut stat) } != 0 {
            return Err(failure(dir, &io::Error::last_os_error()));
        }
        Ok(stat.f_bavail.saturating_mul(u64::from(stat.f_bsize)))
    }

    /// Copie une entrée avec des droits privés (le bit exécutable conservé), puis compare
    /// l'empreinte SHA-256 relue de la copie à celle lue de la source.
    fn copy(source: &Path, staging: &Path, entry: &Entry, cancel: &AtomicBool) -> Result<(), String> {
        let to = staging.join(&entry.rel);
        if entry.dir {
            return fs::DirBuilder::new()
                .mode(0o700)
                .create(&to)
                .and_then(|()| fs::set_permissions(&to, fs::Permissions::from_mode(0o700)))
                .map_err(|e| failure(&to, &e));
        }
        let from = source.join(&entry.rel);
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&from)
            .map_err(|e| failure(&from, &e))?;
        if !input.metadata().is_ok_and(|m| m.is_file() && id(&m) == entry.id) {
            return Err(changed(source));
        }
        let mode = if entry.executable { 0o700 } else { 0o600 };
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&to)
            .map_err(|e| written(&to, e))?;
        output.set_permissions(fs::Permissions::from_mode(mode)).map_err(|e| failure(&to, &e))?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; CHUNK];
        let mut total = 0u64;
        loop {
            stop(cancel)?;
            let n = input.read(&mut buffer).map_err(|e| failure(&from, &e))?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(|e| written(&to, e))?;
            total += n as u64;
        }
        output.sync_all().map_err(|e| written(&to, e))?;
        drop(output);
        if total != entry.len || sha(&to, cancel)? != digest.finish().as_ref() {
            return Err(tr_format!(
                "The copy of {} does not match the original. Nothing was published: try again.",
                "La copie de {} ne correspond pas à l'original. Rien n'a été publié : réessaie.",
                entry.rel.display()
            ));
        }
        Ok(())
    }

    fn sha(path: &Path, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let mut file = File::open(path).map_err(|e| failure(path, &e))?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; CHUNK];
        loop {
            stop(cancel)?;
            let n = file.read(&mut buffer).map_err(|e| failure(path, &e))?;
            if n == 0 {
                return Ok(digest.finish().as_ref().to_vec());
            }
            digest.update(&buffer[..n]);
        }
    }

    fn changed(source: &Path) -> String {
        tr_format!(
            "{} changed during the copy. Nothing was published: quit every termorcharness, then try again.",
            "{} a changé pendant la copie. Rien n'a été publié : quitte tout termorcharness puis réessaie.",
            source.display()
        )
    }

    fn written(path: &Path, e: io::Error) -> String {
        if e.raw_os_error() == Some(libc::ENOSPC) {
            return tr(
                "The disk is full. Nothing was published: free some space, then try again.",
                "Le disque est plein. Rien n'a été publié : libère de l'espace puis réessaie.",
            )
            .to_owned();
        }
        failure(path, &e)
    }

    /// Renomme `from` en `to` seulement si `to` n'existe pas, pas même vide, en une opération.
    pub(super) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        // SAFETY : chaînes terminées par un zéro, valides le temps de l'appel.
        if unsafe { libc::renameatx_np(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_EXCL) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Le dossier privé de la préparation, à côté de la destination : retiré à l'échec, à
    /// l'annulation ou à une panique, seulement s'il est toujours celui que la reprise a créé.
    struct Staging {
        path: PathBuf,
        id: Id,
        armed: bool,
    }

    impl Staging {
        fn create(parent: &Path, name: &std::ffi::OsStr) -> Result<Self, String> {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            for attempt in 0..16u32 {
                let path = parent.join(format!(".{}.recovery-{}-{stamp:x}-{attempt}", name.to_string_lossy(), std::process::id()));
                match fs::DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => {
                        let m = fs::symlink_metadata(&path).map_err(|e| failure(&path, &e))?;
                        let staging = Staging { id: id(&m), path, armed: true };
                        fs::set_permissions(&staging.path, fs::Permissions::from_mode(0o700))
                            .map_err(|e| failure(&staging.path, &e))?;
                        return Ok(staging);
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(written(&path, e)),
                }
            }
            Err(failure(parent, &io::ErrorKind::AlreadyExists.into()))
        }

        fn ours(&self) -> bool {
            fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_dir() && id(&m) == self.id)
        }

        fn published(mut self) {
            self.armed = false;
        }
    }

    impl Drop for Staging {
        fn drop(&mut self) {
            if self.armed && self.ours() {
                // `remove_dir_all` ne suit pas les liens.
                let _ = fs::remove_dir_all(&self.path);
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;

mod convert;
mod start;
pub use start::{Decision, Offer};
pub(super) use start::Gate;
