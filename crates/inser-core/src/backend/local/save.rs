//! Enregistrement sûr d'un fichier local.
//!
//! - Le contenu part dans un fichier temporaire voisin, synchronisé, puis renommé par-dessus
//!   la cible : un échec (disque plein, limite de taille, interruption) laisse la version
//!   précédente intacte. Le propriétaire, les droits, les attributs étendus et les ACL de la
//!   cible sont repris (macOS : `copyfile`, étiquettes Finder et indicateur « masqué »
//!   compris ; Linux : attributs étendus, ACL POSIX et étiquette SELinux comprises ;
//!   Windows : `ReplaceFileW`, qui garde attributs, ACL et flux secondaires). Ce qui ne peut
//!   pas être repris fait passer à la réécriture sur place, qui garde tout.
//! - Les liens symboliques sont suivis : la cible est remplacée, le lien reste un lien. Le
//!   lien est résolu de nouveau à la dernière étape : s'il mène ailleurs, l'enregistrement
//!   reprend depuis le début sur la nouvelle cible (et sa version).
//! - Un fichier à plusieurs liens physiques (Unix, NTFS), dont on ne peut pas reprendre le
//!   propriétaire ou les métadonnées, ou dans un dossier où l'on ne peut pas créer de
//!   fichier, est réécrit sur place (les autres noms voient le nouveau contenu) après une
//!   écriture d'essai ; un échec en cours de route remet l'ancien contenu, relu juste avant,
//!   ou le dépose dans une copie de secours. Le nombre de liens est relu juste avant un
//!   renommage : un lien apparu pendant l'écriture fait reprendre par la réécriture sur place.
//! - Un fichier en lecture seule n'est pas remplacé. Droits, propriétaire, indicateurs, date
//!   de changement d'état (Unix) et attributs étendus (macOS, Linux) sont relus juste avant
//!   le renommage : changés pendant l'écriture, ils font reprendre l'enregistrement plutôt
//!   que d'être écrasés par ceux repris au départ.
//! - Les écritures d'un même fichier par ce processus sont sérialisées, quelle que soit la
//!   casse du nom demandé (volumes insensibles à la casse) ; la version attendue
//!   est vérifiée avant d'écrire, puis à la dernière étape sur le fichier encore ouvert, avec
//!   son identité : le chemin doit toujours désigner ce fichier (sinon on recommence).
//! - Une création ne remplace jamais un fichier apparu entre-temps : renommage exclusif
//!   (macOS `renameatx_np`, Windows `MoveFileExW`), sinon lien physique, sinon création
//!   exclusive du fichier lui-même.
//! - Une écriture sans contrôle (`SaveBase::Any`) ne lit pas la cible : un fichier en écriture
//!   seule reste enregistrable par remplacement, avec son propriétaire et ses droits (ses
//!   attributs étendus et ACL, illisibles sans droit de lecture, ne peuvent pas être repris).
//!   La réécriture sur place, elle, doit relire l'ancien contenu pour pouvoir le remettre :
//!   sans droit de lecture, elle est refusée.

use std::collections::HashMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use crate::backend::{BackendError, DiskState, DiskVersion, Result, SaveBase, SaveOutcome};
use crate::tr_format;
use super::{MAX_FILE_BYTES, read_limited};

/// Étapes où les tests provoquent une panne ou une écriture extérieure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Écriture du fichier temporaire (ou de l'essai d'une réécriture sur place).
    WriteTemp,
    SyncTemp,
    /// Reprise des métadonnées sur le fichier temporaire ; une erreur vaut « non reprises »
    /// (réécriture sur place).
    Metadata,
    /// Juste avant la dernière vérification (lien, identité, version).
    BeforeReplace,
    /// Renommage (ou lien) du fichier temporaire sur la cible.
    Replace,
    /// Création : renommage exclusif ; une erreur vaut « non pris en charge ».
    NoReplace,
    /// Création : lien physique exclusif ; une erreur vaut « non pris en charge ».
    Link,
    /// Création : juste avant la création exclusive du fichier lui-même.
    Exclusive,
    /// Au milieu d'une réécriture sur place (ou d'une création exclusive directe).
    WriteInPlace,
    /// Remise de l'ancien contenu après l'échec d'une réécriture sur place.
    Restore,
}

type Fault<'a> = &'a dyn Fn(Step) -> io::Result<()>;

/// Liens symboliques suivis au plus (comme `MAXSYMLINKS`).
const MAX_LINKS: usize = 40;
/// Longueur gardée du nom de la cible dans les noms temporaires.
const NAME_KEEP: usize = 96;
/// Reprises au plus quand la cible change de fichier pendant l'enregistrement.
const ATTEMPTS: usize = 4;

pub(crate) fn save(path: &Path, contents: &[u8], base: &SaveBase) -> Result<SaveOutcome> {
    save_with(path, contents, base, &|_| Ok(()))
}

pub(crate) fn save_with(path: &Path, contents: &[u8], base: &SaveBase, fault: Fault) -> Result<SaveOutcome> {
    for _ in 0..ATTEMPTS {
        match attempt(path, contents, base, fault)? {
            Done::Written => return Ok(SaveOutcome::Saved(DiskVersion::of(contents))),
            Done::Conflict(state) => return Ok(SaveOutcome::Conflict(state)),
            // Lien redirigé, fichier renommé ou remplacé : rien n'a été écrit, on recommence.
            Done::Moved => {}
        }
    }
    Err(BackendError::Other(tr_format!(
        "{} kept changing during the save; nothing was written",
        "{} n'a cessé de changer pendant l'enregistrement ; rien n'a été écrit",
        path.display()
    )))
}

enum Done {
    Written,
    Conflict(DiskState),
    /// La cible n'est plus le fichier inspecté ; rien n'a été écrit.
    Moved,
}

/// Chemin demandé, fichier réel qu'il désigne et attente de l'appelant.
struct Spot<'a> {
    path: &'a Path,
    target: &'a Path,
    dir: &'a Path,
    base: &'a SaveBase,
}

impl Spot<'_> {
    fn checked(&self) -> bool {
        *self.base != SaveBase::Any
    }
}

fn attempt(path: &Path, contents: &[u8], base: &SaveBase, fault: Fault) -> Result<Done> {
    let target = resolve_links(path)?;
    if target.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr_format!("Invalid file path: {}", "chemin de fichier invalide : {}", path.display()),
        )
        .into());
    }
    let dir = parent_of(&target);
    let lock = lock_for(lock_key(&target, &dir)?);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let at = Spot { path, target: &target, dir: &dir, base };
    let found = inspect(&target, at.checked().then_some(base.read_limit()))?;
    if let Some(state) = found.state {
        if !base.accepts(&state) {
            return Ok(Done::Conflict(state));
        }
    }
    match (found.meta, found.ident) {
        (Some(meta), Some(ident)) => replace(&at, &meta, ident, found.src, found.state, contents, fault),
        _ => create(&at, contents, fault),
    }
}

/// Suit les liens symboliques jusqu'au fichier réel (absent compris : création à travers
/// un lien cassé).
fn resolve_links(path: &Path) -> Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() => {
                let link = fs::read_link(&current)?;
                current = if link.is_absolute() { link } else { parent_of(&current).join(link) };
            }
            Ok(_) => return Ok(current),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(current),
            Err(e) => return Err(e.into()),
        }
    }
    Err(io::Error::other(tr_format!("Too many symbolic links: {}", "trop de liens symboliques : {}", path.display())).into())
}

fn parent_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Identité d'un fichier sur son volume (inode, ou index de fichier NTFS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileId {
    dev: u64,
    ino: u64,
}

/// Ce que désigne le chemin, dossier compris : un autre posé à sa place, même identique, n'a pas la même.
pub(crate) fn identity(path: &Path) -> Option<FileId> {
    ident_at(path).ok().flatten().map(|found| found.id)
}

#[derive(Debug, Clone, Copy)]
struct Ident {
    id: FileId,
    /// Nombre de liens physiques.
    links: u64,
}

#[cfg(unix)]
fn ident_of_meta(m: &Metadata) -> Ident {
    use std::os::unix::fs::MetadataExt;
    Ident { id: FileId { dev: m.dev(), ino: m.ino() }, links: m.nlink() }
}

/// Identité du fichier ouvert.
#[cfg(unix)]
fn ident_of(file: &File) -> io::Result<Ident> {
    Ok(ident_of_meta(&file.metadata()?))
}

/// Identité de ce que désigne le chemin, sans suivre un lien ; `None` : rien à ce chemin.
#[cfg(unix)]
fn ident_at(path: &Path) -> io::Result<Option<Ident>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(ident_of_meta(&m))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn ident_of(file: &File) -> io::Result<Ident> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    // SAFETY : structure simple remplie par l'appel ; poignée valide le temps de l'appel.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Ident {
        id: FileId {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        },
        links: u64::from(info.nNumberOfLinks),
    })
}

#[cfg(windows)]
fn ident_at(path: &Path) -> io::Result<Option<Ident>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    // Ni lecture ni écriture (comme `fs::symlink_metadata`), sans suivre un lien.
    match OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path) {
        Ok(f) => ident_of(&f).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Système sans identité de fichier connue : refus plutôt qu'une écriture non vérifiée.
#[cfg(not(any(unix, windows)))]
fn ident_of(_: &File) -> io::Result<Ident> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(unix, windows)))]
fn ident_at(_: &Path) -> io::Result<Option<Ident>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Clé du verrou d'écriture : le chemin réel, ou l'identité d'un fichier à plusieurs liens
/// physiques (réécrit sur place, ses noms partagent le verrou).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum LockKey {
    /// Chemin canonique mis en minuscules : sur un volume insensible à la casse (APFS, NTFS),
    /// `File.txt` et `file.txt` désignent le même fichier et doivent partager le verrou. Sur
    /// un volume sensible à la casse, deux fichiers distincts partagent alors un verrou : ils
    /// sont seulement sérialisés, rien n'est perdu.
    Path(String),
    File(FileId),
}

fn lock_key(target: &Path, dir: &Path) -> Result<LockKey> {
    if let Ok(Some(ident)) = ident_at(target) {
        if ident.links > 1 {
            return Ok(LockKey::File(ident.id));
        }
    }
    // Fichier existant : son nom tel qu'enregistré sur le volume (macOS et Windows rendent la
    // casse et la forme Unicode stockées) ; absent : le dossier réel et le nom demandé.
    let name = target.file_name().unwrap_or_default();
    let real = match fs::canonicalize(target) {
        Ok(real) => real,
        Err(_) => fs::canonicalize(dir)?.join(name),
    };
    Ok(LockKey::Path(real.to_string_lossy().to_lowercase()))
}

static LOCKS: LazyLock<Mutex<HashMap<LockKey, Weak<Mutex<()>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock_for(key: LockKey) -> Arc<Mutex<()>> {
    let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(lock) = map.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    map.retain(|_, w| w.strong_count() > 0);
    let lock = Arc::new(Mutex::new(()));
    map.insert(key, Arc::downgrade(&lock));
    lock
}

/// Ce que l'inspection a trouvé à la cible.
struct Found {
    /// Métadonnées, si c'est un fichier ordinaire.
    meta: Option<Metadata>,
    ident: Option<Ident>,
    /// Le fichier, gardé ouvert en lecture pour la dernière vérification de la version.
    src: Option<File>,
    /// État observé ; `None` quand la version n'est pas demandée (`SaveBase::Any`).
    state: Option<DiskState>,
}

const ABSENT: Found = Found { meta: None, ident: None, src: None, state: Some(DiskState::Missing) };

fn too_large(target: &Path, limit: u64) -> BackendError {
    let limit = crate::backend::save_limit(limit);
    BackendError::Other(tr_format!(
        "{} is larger than {limit}: it was neither compared nor replaced",
        "{} dépasse {limit} : il n'a été ni comparé ni remplacé",
        target.display()
    ))
}

/// Empreinte bornée du fichier ouvert ; trop grand (d'après ses métadonnées ou à la lecture,
/// qui s'arrête au premier octet de trop) : erreur explicite.
fn hash_bounded(file: &mut File, target: &Path, limit: u64) -> Result<DiskVersion> {
    if file.metadata()?.len() > limit {
        return Err(too_large(target, limit));
    }
    hash_reader(file, limit)?.ok_or_else(|| too_large(target, limit))
}

/// État de la cible. `limit` : lire son contenu (contrôle de version, au plus `limit` octets),
/// sinon seulement ses métadonnées, ce qui n'exige pas le droit de lecture.
fn inspect(target: &Path, limit: Option<u64>) -> Result<Found> {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ABSENT),
        Err(e) => return Err(e.into()),
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Err(BackendError::Other(tr_format!(
            "{} was replaced by a link during the save",
            "{} a été remplacé par un lien pendant l'enregistrement",
            target.display()
        )));
    }
    if kind.is_dir() {
        return Err(BackendError::Other(tr_format!("{} is a folder", "{} est un dossier", target.display())));
    }
    if !kind.is_file() {
        return Err(BackendError::Other(tr_format!(
            "{} is not a regular file",
            "{} n'est pas un fichier ordinaire",
            target.display()
        )));
    }
    let Some(limit) = limit else {
        return Ok(match ident_at(target)? {
            Some(ident) => Found { meta: Some(meta), ident: Some(ident), src: None, state: None },
            None => ABSENT,
        });
    };
    let mut src = match File::open(target) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ABSENT),
        Err(e) => return Err(e.into()),
    };
    // Identité et métadonnées du fichier ouvert : la dernière étape compare le chemin à lui.
    let ident = ident_of(&src)?;
    let meta = src.metadata()?;
    // Métadonnées mensongères ou fichier qui grossit : la lecture reste bornée.
    let state = DiskState::Present(hash_bounded(&mut src, target, limit)?);
    Ok(Found { meta: Some(meta), ident: Some(ident), src: Some(src), state: Some(state) })
}

/// Empreinte d'un fichier, lu par morceaux (identique à `DiskVersion::of` de son contenu).
#[cfg(test)]
pub(crate) fn hash_file(path: &Path) -> io::Result<DiskVersion> {
    hash_reader(&mut File::open(path)?, u64::MAX).map(|v| v.expect("aucune limite"))
}

/// Empreinte d'un fichier ouvert, relu depuis le début ; jamais plus de `limit + 1` octets
/// demandés au lecteur. `None` : plus de `limit` octets.
fn hash_reader<R: Read + Seek>(file: &mut R, limit: u64) -> io::Result<Option<DiskVersion>> {
    file.seek(SeekFrom::Start(0))?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    let mut bounded = file.take(limit.saturating_add(1));
    loop {
        let n = match bounded.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        len += n as u64;
        if len > limit {
            return Ok(None);
        }
        ctx.update(&buf[..n]);
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(ctx.finish().as_ref());
    Ok(Some(DiskVersion { len, digest }))
}

/// Dernière étape, juste avant d'écrire : le chemin demandé mène toujours à `target`, qui
/// désigne toujours le fichier inspecté. `Some(Moved)` sinon (absent compris : la reprise
/// rendra le conflit ou la création qui convient).
fn moved(at: &Spot, id: Option<FileId>) -> Result<Option<Done>> {
    if resolve_links(at.path)? != at.target {
        return Ok(Some(Done::Moved));
    }
    let Some(id) = id else { return Ok(None) };
    Ok(match ident_at(at.target)? {
        Some(now) if now.id == id => None,
        _ => Some(Done::Moved),
    })
}

/// Fichier temporaire voisin de la cible, supprimé s'il n'a pas pris sa place.
struct Temp {
    path: PathBuf,
    /// Fermé (`None`) avant un remplacement qui l'exige (Windows).
    file: Option<File>,
    armed: bool,
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

impl Temp {
    fn create(dir: &Path, target: &Path, kind: &str) -> io::Result<Temp> {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut end = name.len().min(NAME_KEEP);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
        for _ in 0..16 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".{}.inser-{kind}-{}-{seq}", &name[..end], std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Temp { path, file: Some(file), armed: true }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    fn file(&mut self) -> io::Result<&mut File> {
        self.file.as_mut().ok_or_else(|| io::Error::other("temporary file already closed"))
    }

    fn fill(&mut self, contents: &[u8], fault: Fault) -> io::Result<()> {
        fault(Step::WriteTemp)?;
        self.file()?.write_all(contents)?;
        fault(Step::SyncTemp)?;
        self.file()?.sync_all()
    }

    /// Le fichier a pris sa place : plus rien à supprimer.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        self.file = None;
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Rend durable l'entrée du dossier après un renommage. Le contenu est déjà synchronisé :
/// un échec ici n'est pas une perte, l'enregistrement reste réussi.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Conflit avec le fichier apparu à la place d'une création (lecture bornée : trop grand,
/// erreur explicite ; rien n'a été écrit).
fn appeared(target: &Path) -> Result<Done> {
    Ok(Done::Conflict(inspect(target, Some(MAX_FILE_BYTES))?.state.unwrap_or(DiskState::Missing)))
}

/// Création : jamais par-dessus un fichier apparu entre-temps (sauf `SaveBase::Any`).
fn create(at: &Spot, contents: &[u8], fault: Fault) -> Result<Done> {
    let mut temp = Temp::create(at.dir, at.target, "save")?;
    temp.fill(contents, fault)?;
    fault(Step::BeforeReplace)?;
    if let Some(done) = moved(at, None)? {
        return Ok(done);
    }
    fault(Step::Replace)?;
    if !at.checked() {
        temp.file = None;
        fs::rename(&temp.path, at.target)?;
        temp.disarm();
        sync_dir(at.dir);
        return Ok(Done::Written);
    }

    // 1. Renommage qui échoue si la cible existe.
    match fault(Step::NoReplace).and_then(|_| rename_exclusive(&mut temp, at.target)) {
        Ok(()) => {
            temp.disarm();
            sync_dir(at.dir);
            return Ok(Done::Written);
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return appeared(at.target),
        // Non pris en charge ici : le moyen suivant, tout aussi exclusif.
        Err(_) => {}
    }
    // 2. Un lien physique échoue aussi si la cible existe.
    match fault(Step::Link).and_then(|_| fs::hard_link(&temp.path, at.target)) {
        Ok(()) => {
            drop(temp);
            sync_dir(at.dir);
            return Ok(Done::Written);
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return appeared(at.target),
        Err(_) => {}
    }
    // 3. Système de fichiers sans l'un ni l'autre : création exclusive du fichier lui-même,
    //    puis écriture. Rien n'existait à ce nom : un échec retire seulement notre fichier.
    drop(temp);
    fault(Step::Exclusive)?;
    let mut file = match OpenOptions::new().write(true).create_new(true).open(at.target) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return appeared(at.target),
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = rewrite(&mut file, contents, Some(fault)) {
        let mine = ident_of(&file).ok().map(|i| i.id);
        drop(file);
        // Retiré seulement s'il s'agit toujours du fichier que l'on vient de créer.
        if mine.is_some() && ident_at(at.target).ok().flatten().map(|i| i.id) == mine {
            let _ = fs::remove_file(at.target);
        }
        return Err(e.into());
    }
    sync_dir(at.dir);
    Ok(Done::Written)
}

/// Renomme `temp` sur `target` seulement si `target` n'existe pas, en une opération.
#[cfg(target_os = "macos")]
fn rename_exclusive(temp: &mut Temp, target: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(temp.path.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(target.as_os_str().as_bytes())?;
    // SAFETY : chaînes terminées par un zéro, valides le temps de l'appel.
    if unsafe { libc::renameatx_np(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn rename_exclusive(temp: &mut Temp, target: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    temp.file = None;
    let (from, to) = (wide(&temp.path), wide(target));
    // Sans MOVEFILE_REPLACE_EXISTING : échoue (ERROR_ALREADY_EXISTS) si la cible existe.
    // SAFETY : chaînes larges terminées par un zéro, valides le temps de l'appel.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Linux et autres : pas de renommage exclusif sans nouvelle dépendance ; le lien physique
/// ou la création exclusive prennent le relais.
#[cfg(not(any(target_os = "macos", windows)))]
fn rename_exclusive(_: &mut Temp, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn read_only(target: &Path) -> BackendError {
    BackendError::Io(io::Error::new(
        io::ErrorKind::PermissionDenied,
        tr_format!("{} is read-only or access is denied", "{} est en lecture seule ou l'accès est refusé", target.display()),
    ))
}

/// Ouvre la cible en écriture (et en lecture si `read`), sans la tronquer : un fichier en
/// lecture seule est refusé.
fn open_writable(target: &Path, read: bool) -> Result<File> {
    OpenOptions::new().read(read).write(true).open(target).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => read_only(target),
        _ => e.into(),
    })
}

/// Attributs étendus d'un fichier (nom, valeur), triés par nom.
type Attrs = Vec<(Vec<u8>, Vec<u8>)>;

/// Le fichier temporaire prend le propriétaire, le groupe, les attributs étendus, les ACL et
/// les droits de la cible. Une erreur : la cible perdrait quelque chose à être remplacée.
/// Rend les attributs étendus de la cible lus juste avant leur copie (`None` : non repris
/// ici), relus avant le renommage : changés pendant l'écriture, ils font reprendre.
///
/// `unchecked` (écriture sans contrôle) : une cible que l'on n'a pas le droit de lire ne
/// laisse lire ni ses attributs étendus ni ses ACL, et ne peut pas non plus être réécrite sur
/// place (l'ancien contenu ne pourrait pas être remis). Elle est alors remplacée avec son
/// propriétaire et ses droits seulement, comme le demande l'écriture sans contrôle.
fn adopt(temp: &mut Temp, target: &Path, meta: &Metadata, unchecked: bool, fault: Fault) -> io::Result<Option<Attrs>> {
    let path = temp.path.clone();
    let file = temp.file()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mine = file.metadata()?;
        if mine.uid() != meta.uid() || mine.gid() != meta.gid() {
            std::os::unix::fs::fchown(&*file, Some(meta.uid()), Some(meta.gid()))?;
        }
    }
    fault(Step::Metadata)?;
    // Lus avant la copie : un changement entre lecture et copie fait reprendre (au pire une
    // reprise de trop), jamais un attribut périmé gardé.
    #[cfg(target_os = "macos")]
    let extended = xattrs(target).and_then(|attrs| mac::copy_extended(target, &path).map(|()| Some(attrs)));
    #[cfg(target_os = "linux")]
    let extended = xattrs(target).and_then(|attrs| linux::apply(&attrs, file).map(|()| Some(attrs)));
    // Autres Unix : attributs étendus non repris, donc pas de remplacement.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    let extended: io::Result<Option<Attrs>> = Err(io::ErrorKind::Unsupported.into());
    // Windows : `ReplaceFileW` reprend attributs, ACL et flux au moment du remplacement.
    #[cfg(not(unix))]
    let extended: io::Result<Option<Attrs>> = Ok(None);
    let _ = (&path, target);
    let attrs = match extended {
        Ok(attrs) => attrs,
        Err(e) if unchecked && e.kind() == io::ErrorKind::PermissionDenied && unreadable(target) => None,
        Err(e) => return Err(e),
    };
    // Après le changement de propriétaire (qui efface setuid/setgid) et la pose des ACL
    // POSIX (qui touchent aux bits de groupe).
    file.set_permissions(meta.permissions())?;
    #[cfg(target_os = "macos")]
    mac::copy_flags(file, meta)?;
    Ok(attrs)
}

/// Mêmes métadonnées reprises par `adopt` (droits, propriétaire, groupe ; indicateurs sous
/// macOS ; lecture seule ailleurs) : le fichier temporaire est encore fidèle à la cible.
///
/// Unix : la date de changement d'état (`ctime`, à la nanoseconde) aussi. Tout `chmod`,
/// `chown`, attribut étendu ou ACL posé la fait avancer, ce qui couvre les ACL macOS que
/// `xattrs` ne lit pas. Sa granularité peut être grossière (Linux : un tic d'horloge) : les
/// attributs étendus eux-mêmes sont en plus relus par `same_xattrs`.
fn same_meta(was: &Metadata, now: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (was.mode(), was.uid(), was.gid()) != (now.mode(), now.uid(), now.gid()) {
            return false;
        }
        if (was.ctime(), was.ctime_nsec()) != (now.ctime(), now.ctime_nsec()) {
            return false;
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        if was.st_flags() != now.st_flags() {
            return false;
        }
    }
    was.permissions() == now.permissions()
}

/// La cible refuse la lecture à ce processus.
fn unreadable(target: &Path) -> bool {
    File::open(target).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
}

/// Les attributs étendus de la cible sont toujours ceux repris par le fichier temporaire
/// (`None` : non repris ici, rien à comparer). Illisibles maintenant : reprise aussi, qui
/// décidera sur l'état actuel.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn same_xattrs(target: &Path, was: Option<&Attrs>) -> bool {
    was.is_none_or(|was| xattrs(target).is_ok_and(|now| now == *was))
}

/// Ailleurs, rien n'est repris ici (`adopt` rend `None`).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn same_xattrs(_: &Path, _: Option<&Attrs>) -> bool {
    true
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const ERANGE: i32 = 34;

/// Lit une valeur de taille inconnue (taille, puis lecture ; recommence si elle a grandi).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sized(limit: usize, mut call: impl FnMut(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    for _ in 0..8 {
        let n = call(std::ptr::null_mut(), 0);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize > limit {
            return Err(io::Error::other("extended attributes too large to copy"));
        }
        let mut buf = vec![0u8; n as usize];
        if n == 0 {
            return Ok(buf);
        }
        let m = call(buf.as_mut_ptr(), buf.len());
        if m >= 0 {
            buf.truncate(m as usize);
            return Ok(buf);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERANGE) {
            return Err(e);
        }
    }
    Err(io::Error::other("extended attributes kept changing"))
}

/// Attributs étendus de `path` (sans suivre un lien), triés ; système de fichiers sans
/// attributs : aucun. Un attribut retiré entre la liste et sa lecture est ignoré.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn xattrs(path: &Path) -> io::Result<Attrs> {
    #[cfg(target_os = "macos")]
    use mac::{MISSING, UNSUPPORTED, list, value};
    #[cfg(target_os = "linux")]
    use linux::{MISSING, UNSUPPORTED, list, value};
    use std::os::unix::ffi::OsStrExt;
    let src = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // Une fourche de ressources macOS peut être bien plus grande que le texte. Si l'ensemble
    // dépasse le budget de lecture d'un fichier, on gardera les attributs sur place.
    let mut remaining = MAX_FILE_BYTES as usize;
    let names = match sized(remaining, |p, n| list(&src, p, n)) {
        Ok(names) => names,
        Err(e) if e.raw_os_error().is_some_and(|c| UNSUPPORTED.contains(&c)) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    remaining -= names.len();
    let mut attrs = Vec::new();
    for name in names.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let cname = std::ffi::CString::new(name)?;
        match sized(remaining, |p, n| value(&src, &cname, p, n)) {
            Ok(v) => {
                remaining -= v.len();
                attrs.push((name.to_vec(), v));
            }
            Err(e) if e.raw_os_error() == Some(MISSING) => {}
            Err(e) => return Err(e),
        }
    }
    attrs.sort();
    Ok(attrs)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::CString;
    use std::fs::{File, Metadata};
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    /// `COPYFILE_NOFOLLOW_SRC` de `<copyfile.h>`.
    const NOFOLLOW_SRC: u32 = 1 << 18;

    /// Système de fichiers sans attributs étendus.
    pub(super) const UNSUPPORTED: [i32; 2] = [libc::ENOTSUP, libc::EOPNOTSUPP];
    /// Attribut absent.
    pub(super) const MISSING: i32 = libc::ENOATTR;

    /// Noms des attributs étendus, sans suivre un lien.
    pub(super) fn list(path: &CString, buf: *mut u8, size: usize) -> isize {
        // SAFETY : chaîne terminée par un zéro ; tampon de `size` octets (ou nul, taille 0).
        unsafe { libc::listxattr(path.as_ptr(), buf.cast(), size, libc::XATTR_NOFOLLOW) }
    }

    /// Valeur d'un attribut étendu, sans suivre un lien.
    pub(super) fn value(path: &CString, name: &CString, buf: *mut u8, size: usize) -> isize {
        // SAFETY : idem.
        unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), buf.cast(), size, 0, libc::XATTR_NOFOLLOW) }
    }

    /// Attributs étendus (étiquettes Finder, provenance, quarantaine…) et ACL, sans le
    /// contenu ni les dates.
    pub(super) fn copy_extended(from: &Path, to: &Path) -> io::Result<()> {
        let from = CString::new(from.as_os_str().as_bytes())?;
        let to = CString::new(to.as_os_str().as_bytes())?;
        let flags = libc::COPYFILE_ACL | libc::COPYFILE_XATTR | NOFOLLOW_SRC;
        // SAFETY : chaînes terminées par un zéro ; pas d'état copyfile.
        if unsafe { libc::copyfile(from.as_ptr(), to.as_ptr(), std::ptr::null_mut(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Indicateurs « masqué » et « pas de sauvegarde » de la cible.
    pub(super) fn copy_flags(file: &File, meta: &Metadata) -> io::Result<()> {
        use std::os::macos::fs::MetadataExt;
        let keep = meta.st_flags() & (libc::UF_HIDDEN | libc::UF_NODUMP);
        if keep == 0 {
            return Ok(());
        }
        let have = file.metadata()?.st_flags();
        // SAFETY : descripteur ouvert le temps de l'appel.
        if unsafe { libc::fchflags(file.as_raw_fd(), have | keep) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Attributs étendus sous Linux (ACL POSIX et étiquette SELinux comprises), par les appels
/// de la bibliothèque C déjà liée (glibc et musl), sans dépendance de plus.
#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::fs::File;
    use std::io;
    use std::os::unix::io::AsRawFd;

    use super::{Attrs, sized};

    extern "C" {
        fn llistxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
        fn lgetxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
        fn fgetxattr(fd: c_int, name: *const c_char, value: *mut c_void, size: usize) -> isize;
        fn fsetxattr(fd: c_int, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    }

    /// Système de fichiers sans attributs étendus (`EOPNOTSUPP`).
    pub(super) const UNSUPPORTED: [i32; 1] = [95];
    /// Attribut absent (`ENODATA`).
    pub(super) const MISSING: i32 = 61;

    /// Noms des attributs étendus, sans suivre un lien.
    pub(super) fn list(path: &CString, buf: *mut u8, size: usize) -> isize {
        // SAFETY : chaîne terminée par un zéro ; tampon de `size` octets (ou nul, taille 0).
        unsafe { llistxattr(path.as_ptr(), buf.cast(), size) }
    }

    /// Valeur d'un attribut étendu, sans suivre un lien.
    pub(super) fn value(path: &CString, name: &CString, buf: *mut u8, size: usize) -> isize {
        // SAFETY : idem.
        unsafe { lgetxattr(path.as_ptr(), name.as_ptr(), buf.cast(), size) }
    }

    /// Pose sur `to` les attributs lus sur la cible (ACL POSIX et étiquette SELinux comprises).
    pub(super) fn apply(attrs: &Attrs, to: &File) -> io::Result<()> {
        let fd = to.as_raw_fd();
        for (name, value) in attrs {
            let name = CString::new(name.as_slice())?;
            // Même valeur déjà présente (étiquette SELinux héritée du dossier) : rien à poser.
            // SAFETY : chaîne terminée par un zéro, tampons de la taille annoncée, descripteur
            // ouvert.
            if sized(value.len(), |p, n| unsafe { fgetxattr(fd, name.as_ptr(), p.cast(), n) }).is_ok_and(|have| have == *value) {
                continue;
            }
            // SAFETY : idem.
            if unsafe { fsetxattr(fd, name.as_ptr(), value.as_ptr().cast(), value.len(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Met le fichier temporaire à la place de la cible.
fn commit(temp: &mut Temp, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
        temp.file = None;
        let (replaced, replacement) = (wide(target), wide(&temp.path));
        // Sans REPLACEFILE_IGNORE_*_ERRORS : un attribut ou une ACL non repris fait échouer,
        // la cible reste intacte et le fichier temporaire est supprimé.
        // SAFETY : chaînes larges terminées par un zéro ; pas de sauvegarde.
        let ok = unsafe {
            ReplaceFileW(replaced.as_ptr(), replacement.as_ptr(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(windows))]
    fs::rename(&temp.path, target)?;
    temp.disarm();
    Ok(())
}

fn replace(
    at: &Spot,
    meta: &Metadata,
    ident: Ident,
    src: Option<File>,
    before: Option<DiskState>,
    contents: &[u8],
    fault: Fault,
) -> Result<Done> {
    // Lecture seule : ni remplacement ni réécriture. Le droit d'écrire suffit à remplacer.
    drop(open_writable(at.target, false)?);
    if ident.links <= 1 {
        match Temp::create(at.dir, at.target, "save") {
            Ok(mut temp) => {
                if let Ok(attrs) = adopt(&mut temp, at.target, meta, !at.checked(), fault) {
                    temp.fill(contents, fault)?;
                    fault(Step::BeforeReplace)?;
                    // Version relue sur le fichier encore ouvert (lecture bornée : grossi
                    // au-delà de la limite, erreur explicite, le temporaire est retiré), puis
                    // identité du chemin.
                    if let (Some(mut src), Some(before)) = (src, before) {
                        let now = DiskState::Present(hash_bounded(&mut src, at.target, at.base.read_limit())?);
                        if now != before {
                            return Ok(Done::Conflict(now));
                        }
                    }
                    if let Some(done) = moved(at, Some(ident.id))? {
                        return Ok(done);
                    }
                    // Un lien physique créé entre-temps serait détaché par le renommage (il
                    // garderait l'ancien contenu) : reprise, qui réécrira le fichier sur place.
                    if ident_at(at.target)?.is_some_and(|now| now.links > 1) {
                        return Ok(Done::Moved);
                    }
                    // Droits, propriétaire, indicateurs, attributs étendus ou ACL changés
                    // pendant l'écriture (`chmod`, lecture seule, étiquette Finder, `user.*`…) :
                    // le renommage remettrait ceux, périmés, repris par le fichier temporaire.
                    // Reprise, qui repartira des métadonnées actuelles (et refusera un fichier
                    // passé en lecture seule).
                    if !same_meta(meta, &fs::symlink_metadata(at.target)?) || !same_xattrs(at.target, attrs.as_ref()) {
                        return Ok(Done::Moved);
                    }
                    fault(Step::Replace)?;
                    commit(&mut temp, at.target)?;
                    sync_dir(at.dir);
                    return Ok(Done::Written);
                }
                // Propriétaire ou métadonnées non repris : réécriture sur place.
            }
            // Dossier où l'on ne peut pas créer de fichier : réécriture sur place.
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) => {}
            Err(e) => return Err(e.into()),
        }
    }
    in_place(at, ident.id, before, contents, fault)
}

/// Réécrit le fichier lui-même (même inode : liens physiques, propriétaire et métadonnées
/// gardés).
fn in_place(at: &Spot, id: FileId, before: Option<DiskState>, contents: &[u8], fault: Fault) -> Result<Done> {
    // Essai : le nouveau contenu tient-il sur ce disque (place, limite de taille) ?
    if let Ok(mut trial) = Temp::create(at.dir, at.target, "trial") {
        trial.fill(contents, fault)?;
    }
    // Lecture aussi : l'ancien contenu est gardé pour être remis en cas d'échec.
    let mut file = open_writable(at.target, true)?;
    fault(Step::BeforeReplace)?;
    // Dernière étape : le fichier ouvert est celui inspecté, son contenu (relu maintenant,
    // c'est lui qui sera remis) a la version attendue et le chemin le désigne toujours.
    if ident_of(&file)?.id != id {
        return Ok(Done::Moved);
    }
    file.seek(SeekFrom::Start(0))?;
    let limit = at.base.read_limit();
    let old = match read_limited(&file, file.metadata()?.len(), limit) {
        Err(BackendError::TooLarge(..)) if at.checked() => return Err(too_large(at.target, limit)),
        other => other?,
    };
    if let Some(before) = before {
        let now = DiskState::Present(DiskVersion::of(&old));
        if now != before {
            return Ok(Done::Conflict(now));
        }
    }
    if let Some(done) = moved(at, Some(id))? {
        return Ok(done);
    }
    let Err(e) = rewrite(&mut file, contents, Some(fault)) else {
        return Ok(Done::Written);
    };
    let restored = fault(Step::Restore).and_then(|_| rewrite(&mut file, &old, None));
    if restored.is_ok() {
        return Err(e.into());
    }
    let kept = keep_copy(at.dir, at.target, &old);
    Err(BackendError::Other(match kept {
        Some(copy) => tr_format!(
            "{e}. The file may be damaged; its previous content was saved to {}",
            "{e}. Le fichier est peut-être abîmé ; son contenu précédent est dans {}",
            copy.display()
        ),
        None => tr_format!(
            "{e}. The file may be damaged and its previous content could not be saved",
            "{e}. Le fichier est peut-être abîmé et son contenu précédent n'a pas pu être mis de côté"
        ),
    }))
}

fn rewrite(file: &mut File, bytes: &[u8], fault: Option<Fault>) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let half = bytes.len() / 2;
    file.write_all(&bytes[..half])?;
    if let Some(fault) = fault {
        fault(Step::WriteInPlace)?;
    }
    file.write_all(&bytes[half..])?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

/// Copie de secours de l'ancien contenu, à côté de la cible ou dans le dossier temporaire.
fn keep_copy(dir: &Path, target: &Path, bytes: &[u8]) -> Option<PathBuf> {
    for place in [dir.to_path_buf(), std::env::temp_dir()] {
        if let Ok(mut copy) = Temp::create(&place, target, "recovered") {
            if copy.file().and_then(|f| f.write_all(bytes).and_then(|_| f.sync_all())).is_ok() {
                copy.disarm();
                return Some(copy.path.clone());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
