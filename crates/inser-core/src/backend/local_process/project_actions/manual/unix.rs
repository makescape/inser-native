use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use super::AddError;
use super::super::{ActionKind, DefinitionError, Trigger, parse_definitions, tr, tr_format, MAX_FILE_BYTES};

const DIR: &CStr = c".inser";
const FILE: &CStr = c"actions.json";
const EMPTY: &str = "{\n  \"version\": 1,\n  \"actions\": [\n  ]\n}\n";

fn conflict() -> io::Error {
    io::Error::other(tr(
        "The folder or actions.json changed. Reopen the script editor to check the file.",
        "Le dossier ou actions.json a changé. Rouvrez l’éditeur de script pour vérifier le fichier.",
    ))
}

fn invalid() -> io::Error {
    io::Error::other(tr(
        "Check actions.json for duplicate keys or invalid content.",
        "Vérifiez les clés en double ou le contenu incorrect dans actions.json.",
    ))
}

fn value_len(text: &str) -> io::Result<usize> {
    let mut value = serde_json::Deserializer::from_str(text).into_iter::<serde::de::IgnoredAny>();
    value.next().ok_or_else(invalid)??;
    Ok(value.byte_offset())
}

/// Vérifier les clés avant de choisir une définition. Une valeur JSON
/// désérialisée seule ne conserve que la dernière occurrence d'une clé.
fn member(text: &str, wanted: &str) -> io::Result<Range<usize>> {
    let mut keys = HashSet::new();
    let mut at = None;
    let mut rest = text.trim_start().strip_prefix('{').ok_or_else(invalid)?;
    loop {
        let mut key = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let name = key.next().ok_or_else(invalid)??;
        if !keys.insert(name.clone()) {
            return Err(invalid());
        }
        rest = rest[key.byte_offset()..].trim_start().strip_prefix(':').ok_or_else(invalid)?.trim_start();
        let len = value_len(rest)?;
        if name == wanted {
            let start = text.len() - rest.len();
            at = Some(start..start + len);
        }
        let Some(next) = rest[len..].trim_start().strip_prefix(',') else { break };
        rest = next;
    }
    at.ok_or_else(invalid)
}

struct Layout {
    insertion: usize,
    empty: bool,
    manual: Vec<(String, Range<usize>)>,
}

/// Garder les octets source, y compris les valeurs implicites, annotations
/// imbriquées et fins de ligne. Seule une virgule adjacente part avec l'objet.
fn layout(text: &str) -> io::Result<Layout> {
    let definitions = parse_definitions(text.as_bytes()).map_err(io::Error::other)?;
    let array = member(text, "actions")?;
    let mut from = array.start + 1;
    let close = array.end - 1;
    let count = definitions.actions.len();
    let mut manual = Vec::new();
    for (i, action) in definitions.actions.into_iter().enumerate() {
        let rest = text[from..close].trim_start();
        let len = value_len(rest)?;
        member(&rest[..len], "id")?;
        let end = close - rest.len() + len;
        let comma = close - rest[len..].trim_start().len();
        let more = i + 1 < count;
        if more && text.as_bytes().get(comma) != Some(&b',') || !more && comma != close {
            return Err(invalid());
        }
        if action.kind == ActionKind::Run && action.trigger == Trigger::Manual {
            let range = match (i, more) {
                (0, false) => from..end,
                (0, true) => from..comma + 1,
                (_, false) => from - 1..end,
                (_, true) => from - 1..comma,
            };
            manual.push((action.id, range));
        }
        from = comma + 1;
    }
    Ok(Layout { insertion: text[..close].trim_end().len(), empty: count == 0, manual })
}

type Identity = (u64, u64);

fn identity(file: &File) -> io::Result<Identity> {
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

#[derive(PartialEq, Eq)]
struct Root {
    given: PathBuf,
    identity: Identity,
}

#[cfg(target_os = "macos")]
fn open_root(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    // macOS annonce aussi ses dossiers temporaires sous /var et /tmp. Résoudre ces deux
    // alias système seulement, puis refuser les liens sur toute la suite du chemin annoncé.
    let physical = if path.starts_with("/var") || path.starts_with("/tmp") {
        Path::new("/private").join(path.strip_prefix("/").map_err(io::Error::other)?)
    } else {
        path.to_owned()
    };
    File::options().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY).open(physical)
}

#[cfg(target_os = "linux")]
fn open_root(path: &Path) -> io::Result<File> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // O_NOFOLLOW ne protège que le dernier composant. Chaque ouverture part donc
    // du descripteur précédent, y compris sur les noyaux sans openat2.
    let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_PATH;
    let mut folder = File::options().read(true).custom_flags(flags).open("/")?;
    for component in path.components() {
        let name = match component {
            Component::Normal(name) => CString::new(name.as_bytes())?,
            Component::RootDir | Component::CurDir => continue,
            _ => return Err(conflict()),
        };
        // SAFETY: descripteur vivant, composant unique terminé par NUL, sans création.
        let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: seul propriétaire du descripteur ouvert au-dessus.
        folder = unsafe { File::from_raw_fd(fd) };
    }
    Ok(folder)
}

fn root(path: &Path) -> io::Result<(Root, File)> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(conflict());
    }
    let file = open_root(path).map_err(|e| if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
        io::Error::other(tr("Choose a folder without symbolic links.", "Choisissez un dossier sans liens symboliques."))
    } else { e })?;
    let id = identity(&file)?;
    #[cfg(target_os = "macos")]
    let announced = path.symlink_metadata()?;
    // Un ancêtre a pu être renommé pendant la descente. Revérifier sans
    // symlink_metadata, qui suivrait un lien substitué à cet ancêtre.
    #[cfg(target_os = "linux")]
    let announced = open_root(path)?.metadata()?;
    if !announced.is_dir() || (announced.dev(), announced.ino()) != id {
        return Err(conflict());
    }
    Ok((Root { given: path.into(), identity: id }, file))
}

/// Composant unique sous un descripteur déjà vérifié. Ne jamais ouvrir de périphérique ou de tube.
fn child(parent: &File, name: &CStr, directory: bool) -> io::Result<Option<File>> {
    let fd = parent.as_raw_fd();
    // SAFETY: descripteur vivant, nom terminé par NUL et sortie lue après succès seulement.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(fd, name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) };
    }
    let kind = if directory { libc::S_IFDIR } else { libc::S_IFREG };
    if stat.st_mode & libc::S_IFMT != kind || (!directory && stat.st_nlink != 1) {
        return Err(io::Error::other(tr(
            "Use a real .inser folder and a regular actions.json file with no links.",
            "Utilisez un dossier .inser et un fichier actions.json ordinaires, sans liens.",
        )));
    }
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | if directory { libc::O_DIRECTORY } else { libc::O_NONBLOCK };
    // SAFETY: mêmes arguments, descripteur transféré une seule fois après succès.
    let raw = unsafe { libc::openat(fd, name.as_ptr(), flags) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(raw) };
    #[cfg(target_os = "macos")]
    let expected = (stat.st_dev as u64, stat.st_ino);
    #[cfg(target_os = "linux")]
    let expected = (stat.st_dev, stat.st_ino);
    if identity(&file)? != expected {
        return Err(conflict());
    }
    Ok(Some(file))
}

#[derive(PartialEq, Eq)]
struct Revision {
    id: Identity,
    modified: (i64, i64),
    mode: u32,
    text: String,
}

fn revision(dir: &File, name: &CStr) -> io::Result<Option<Revision>> {
    let Some(file) = child(dir, name, false)? else { return Ok(None) };
    let meta = file.metadata()?;
    // SAFETY: geteuid n'a ni argument ni précondition.
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o200 == 0 {
        return Err(io::Error::other(tr(
            "actions.json must be your own writable file without links.",
            "actions.json doit vous appartenir et être modifiable, sans liens.",
        )));
    }
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)?;
    Ok(Some(Revision {
        id: (meta.dev(), meta.ino()),
        modified: (meta.mtime(), meta.mtime_nsec()),
        mode: meta.mode() & 0o777,
        text,
    }))
}

/// État présenté à l'ouverture. Une seconde sauvegarde de ce même état sera refusée.
pub struct ScriptFile {
    project: Root,
    copy: Root,
    directory: Option<Identity>,
    previous: Option<Revision>,
    layout: Layout,
}

impl ScriptFile {
    pub fn open(project: &Path, copy: &Path, worktree: bool) -> Result<Self, String> {
        Self::read(project, copy, worktree).map_err(|e| e.to_string())
    }

    fn read(project: &Path, copy: &Path, worktree: bool) -> io::Result<Self> {
        let (project, _) = root(project)?;
        let (copy, folder) = root(copy)?;
        if (project.identity == copy.identity) == worktree {
            return Err(io::Error::other(tr(
                "The session log and the local folders disagree.",
                "Le journal de la session et les dossiers locaux ne concordent pas.",
            )));
        }
        let dir = child(&folder, DIR, true)?;
        let directory = dir.as_ref().map(identity).transpose()?;
        let previous = dir.as_ref().map(|d| revision(d, FILE)).transpose()?.flatten();
        let layout = layout(previous.as_ref().map_or(EMPTY, |r| r.text.as_str()))?;
        Ok(Self { project, copy, directory, previous, layout })
    }

    pub fn add(&self, id: &str, program: &str, args: &[String]) -> Result<(), AddError> {
        let action = serde_json::json!({"id": id, "kind": "run", "program": program, "args": args, "trigger": "manual"});
        let mut text = self.previous.as_ref().map_or(EMPTY, |r| r.text.as_str()).to_string();
        let comma = if self.layout.empty { "" } else { "," };
        text.insert_str(self.layout.insertion, &format!("{comma}\n    {action}"));
        parse_definitions(text.as_bytes())?;
        self.save(text.as_bytes()).map_err(|e| AddError::Write(e.to_string()))
    }

    pub fn manual_runs(&self) -> impl Iterator<Item = &str> {
        self.layout.manual.iter().map(|(id, _)| id.as_str())
    }

    /// Mêmes clés canoniques que celles du registre d'exécution. Vérifier
    /// l'identité avant la lecture du registre, puis encore à la publication.
    pub fn ledger_roots(&self) -> Result<(String, String), String> {
        let canonical = |root: &Root| -> io::Result<String> {
            #[cfg(target_os = "macos")]
            let path = root.given.canonicalize()?;
            #[cfg(target_os = "macos")]
            let meta = path.symlink_metadata()?;
            // Chemin absolu, sans parent, ni alias système sur Linux. Normaliser
            // les séparateurs et les points sans résoudre un lien concurrent.
            #[cfg(target_os = "linux")]
            let path: PathBuf = root.given.components().collect();
            #[cfg(target_os = "linux")]
            let meta = open_root(&path)?.metadata()?;
            if !meta.is_dir() || (meta.dev(), meta.ino()) != root.identity {
                return Err(conflict());
            }
            path.into_os_string().into_string().map_err(|_| conflict())
        };
        let roots = || -> io::Result<_> {
            self.current()?;
            Ok((canonical(&self.project)?, canonical(&self.copy)?))
        };
        roots().map_err(|e| e.to_string())
    }

    /// La dernière suppression laisse un tableau vide. Le fichier et son
    /// dossier restent en place, même si Inser les avait créés.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let Some((_, range)) = self.layout.manual.iter().find(|(script, _)| script == id) else {
            return Err(tr(
                "Choose a manual run script from the open file.",
                "Choisis un script d’exécution manuel du fichier ouvert.",
            ).into());
        };
        let mut text = self.previous.as_ref().ok_or_else(|| conflict().to_string())?.text.clone();
        text.replace_range(range.clone(), "");
        parse_definitions(text.as_bytes()).map_err(|error| match error {
            DefinitionError::UnknownDependency { action, .. } => tr_format!(
                "Cannot remove “{id}”. The action “{action}” depends on it.",
                "Impossible de retirer « {id} ». L’action « {action} » en dépend."
            ),
            other => other.to_string(),
        })?;
        self.save(text.as_bytes()).map_err(|e| e.to_string())
    }

    fn current(&self) -> io::Result<File> {
        let (copy, folder) = root(&self.copy.given)?;
        if copy != self.copy || root(&self.project.given)?.0 != self.project {
            return Err(conflict());
        }
        Ok(folder)
    }

    fn save(&self, data: &[u8]) -> io::Result<()> {
        let folder = self.current()?;
        if self.directory.is_none() {
            // SAFETY: nom fixe relatif au dossier vérifié. Une création concurrente est un conflit.
            if unsafe { libc::mkdirat(folder.as_raw_fd(), DIR.as_ptr(), 0o700) } != 0 {
                let error = io::Error::last_os_error();
                return Err(if error.kind() == io::ErrorKind::AlreadyExists { conflict() } else { error });
            }
        }
        let dir = child(&folder, DIR, true)?.ok_or_else(conflict)?;
        let id = identity(&dir)?;
        if self.directory.is_some_and(|expected| id != expected) {
            return Err(conflict());
        }
        dir.try_lock().map_err(io::Error::other)?;
        let staged = Staged::new(&dir)?;
        (&staged.file).write_all(data)?;
        if let Some(old) = &self.previous {
            staged.file.set_permissions(std::fs::Permissions::from_mode(old.mode))?;
        }
        staged.file.sync_all()?;
        let current = child(&self.current()?, DIR, true)?.ok_or_else(conflict)?;
        if identity(&current)? != id || revision(&current, FILE)? != self.previous {
            return Err(conflict());
        }
        staged.publish(self.previous.as_ref())
    }
}

/// L'échange garde l'ancien fichier jusqu'à vérification. La création exclusive protège aussi
/// le cas où une autre application crée actions.json juste avant la publication.
struct Staged<'a> {
    dir: &'a File,
    name: CString,
    file: File,
}

#[cfg(target_os = "macos")]
const EXCLUSIVE: libc::c_uint = libc::RENAME_EXCL;
#[cfg(target_os = "linux")]
const EXCLUSIVE: libc::c_uint = libc::RENAME_NOREPLACE;
#[cfg(target_os = "macos")]
const SWAP: libc::c_uint = libc::RENAME_SWAP;
#[cfg(target_os = "linux")]
const SWAP: libc::c_uint = libc::RENAME_EXCHANGE;

impl<'a> Staged<'a> {
    fn new(dir: &'a File) -> io::Result<Self> {
        use ring::rand::{SecureRandom as _, SystemRandom};
        let mut random = [0; 16];
        SystemRandom::new().fill(&mut random).map_err(|_| io::Error::other(tr(
            "Could not choose a temporary file name.", "Impossible de choisir un nom de fichier temporaire.",
        )))?;
        let name = CString::new(format!(".actions-{:x}.tmp", u128::from_ne_bytes(random)))?;
        let flags = libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: dossier ouvert, nom terminé par NUL, mode promu et descripteur transféré une fois.
        let raw = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600 as libc::c_int) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { dir, name, file: unsafe { File::from_raw_fd(raw) } })
    }

    fn rename(&self, flags: libc::c_uint) -> io::Result<()> {
        let fd = self.dir.as_raw_fd();
        // SAFETY: les deux noms sont des composants relatifs au même dossier ouvert.
        #[cfg(target_os = "macos")]
        let result = unsafe { libc::renameatx_np(fd, self.name.as_ptr(), fd, FILE.as_ptr(), flags) };
        #[cfg(target_os = "linux")]
        let result = unsafe { libc::renameat2(fd, self.name.as_ptr(), fd, FILE.as_ptr(), flags) };
        if result != 0 {
            let error = io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)) {
                return Err(io::Error::other(tr(
                    "This file system cannot update actions.json atomically.",
                    "Ce système de fichiers ne permet pas de modifier actions.json de façon atomique.",
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    fn publish(self, previous: Option<&Revision>) -> io::Result<()> {
        if !self.matches(&self.name) {
            return Err(conflict());
        }
        let Some(previous) = previous else { return self.rename(EXCLUSIVE) };
        self.rename(SWAP)?;
        if revision(self.dir, &self.name).ok().flatten().as_ref() == Some(previous) {
            return self.unlink();
        }
        if self.matches(FILE) && self.rename(SWAP).is_ok() {
            return Err(conflict());
        }
        let name = self.name.to_string_lossy();
        Err(io::Error::other(tr_format!(
            "Concurrent edit. Check both actions.json and {name} in .inser.",
            "Modification concurrente. Vérifiez actions.json et {name} dans .inser."
        )))
    }

    fn matches(&self, name: &CStr) -> bool {
        let Ok(Some(file)) = child(self.dir, name, false) else { return false };
        matches!((identity(&file), identity(&self.file)), (Ok(a), Ok(b)) if a == b)
    }

    fn unlink(&self) -> io::Result<()> {
        // SAFETY: descripteur et nom valides, le composant vérifié ne peut pas être un dossier.
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if self.matches(&self.name) {
            let _ = self.unlink();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_rejected_atomic_rename_never_falls_back_to_replacing_the_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let path = root.path().join("actions.json");
        std::fs::write(&path, b"before").unwrap();
        let staged = Staged::new(&dir).unwrap();
        (&staged.file).write_all(b"new").unwrap();
        // Ces drapeaux incompatibles font refuser l'opération au noyau.
        let error = staged.rename(SWAP | EXCLUSIVE).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        drop(staged);
        assert_eq!(std::fs::read(path).unwrap(), b"before");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_created_after_the_last_check_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let staged = Staged::new(&dir).unwrap();
        (&staged.file).write_all(b"new").unwrap();
        assert!(revision(&dir, FILE).unwrap().is_none());
        let path = root.path().join("actions.json");
        std::fs::write(&path, b"concurrent").unwrap();
        assert_eq!(staged.publish(None).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(path).unwrap(), b"concurrent");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_revision_changed_during_publication_is_restored() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let path = root.path().join("actions.json");
        std::fs::write(&path, b"before").unwrap();
        let staged = Staged::new(&dir).unwrap();
        (&staged.file).write_all(b"new").unwrap();
        let previous = revision(&dir, FILE).unwrap().unwrap();
        std::fs::write(&path, b"concurrent").unwrap();
        assert!(staged.publish(Some(&previous)).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"concurrent");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
