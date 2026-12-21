//! Enregistrement sûr d'un fichier distant, par SFTP.
//!
//! - Le contenu part dans un fichier temporaire voisin de la cible, créé en exclusivité
//!   (`EXCLUDE`), écrit, synchronisé (`fsync@openssh.com` quand le serveur le propose), fermé
//!   avec accusé, puis contrôlé (taille). Une coupure réseau pendant l'envoi laisse l'original
//!   intact : il n'est jamais ouvert en écriture, tronqué ni effacé.
//! - Remplacer un fichier existant exige `posix-rename@openssh.com` (renommage atomique qui
//!   écrase la cible). Sans cette extension, refus avec un message : pas de réécriture sur place,
//!   pas d'effacement préalable.
//! - Une création ne remplace jamais un fichier apparu entre-temps : lien physique
//!   (`hardlink@openssh.com`, échoue si la cible existe) ou renommage SFTP simple, qui n'écrase
//!   pas chez OpenSSH, après une dernière vérification.
//! - Les droits de la cible sont repris ; un propriétaire impossible à reprendre fait refuser.
//!   Ils sont relus juste avant le remplacement : changés pendant l'envoi (`chmod`, lecture
//!   seule, `chown`), ils font reprendre l'enregistrement plutôt que d'être écrasés.
//!   Les liens symboliques sont suivis (le lien reste un lien) ; dossiers et fichiers spéciaux
//!   sont refusés ; un fichier en lecture seule n'est pas remplacé.
//! - La version attendue est vérifiée avant l'envoi puis juste avant le remplacement. Chaque
//!   vérification relit l'entrée après le contenu : une cible supprimée, remplacée ou modifiée
//!   pendant la lecture (taille, propriétaire, droits ou date de modification différents) est
//!   relue, quelques fois au plus, puis l'enregistrement échoue sans rien écrire.
//! - La lecture d'une cible est bornée (20 Mo, ou la taille attendue si elle est plus grande) :
//!   au-delà, erreur explicite, cible et temporaire inchangés ou retirés, rien de téléchargé de
//!   plus.
//! - Juste avant le remplacement, le chemin demandé est résolu de nouveau : un lien redirigé
//!   pendant l'envoi fait tout reprendre sur la nouvelle destination (quelques fois au plus).
//! - Les enregistrements d'un même backend sont sérialisés.
//! - Échec : seul le temporaire créé par l'opération est supprimé, et seulement tant qu'on sait
//!   que ce chemin est encore le sien. Accusé manquant (délai, coupure) sur le remplacement :
//!   rien n'est rejoué, l'issue est signalée comme incertaine.
//!
//! Limites de SFTP v3 : le nombre de liens physiques n'est pas transmis (un fichier à plusieurs
//! noms est détaché des autres), ni les ACL ni les attributs étendus (perdus au remplacement).
//! Ni inode ni date plus fine que la seconde : un remplacement ou une réécriture sur place de
//! même taille, mêmes droits et même propriétaire, dans la même seconde que la lecture, ne se
//! voit pas. Le protocole n'a pas de remplacement conditionnel : une écriture extérieure entre
//! la dernière vérification et le renommage (quelques allers-retours) est écrasée.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::{File, Metadata};
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::{Session, join, lost_message};
use crate::backend::{BackendError, DiskState, DiskVersion, Result, SaveBase, SaveOutcome};
use crate::tr_format;

/// Liens symboliques suivis au plus (comme `MAXSYMLINKS`).
const MAX_LINKS: usize = 40;
/// Longueur gardée du nom de la cible dans les noms temporaires.
const NAME_KEEP: usize = 96;
/// Noms temporaires essayés avant d'abandonner.
const TEMP_TRIES: usize = 16;
/// Droits du temporaire avant de reprendre ceux de la cible : personne d'autre ne le lit.
const TEMP_MODE: u32 = 0o600;
/// Bits de droits (setuid, setgid, sticky compris) repris de la cible.
const MODE_BITS: u32 = 0o7777;
/// Reprises au plus quand le lien demandé change de destination pendant l'enregistrement.
const ATTEMPTS: usize = 4;
/// Lectures au plus de la cible quand elle change pendant qu'on la lit.
const STABLE_TRIES: usize = 3;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// État partagé des enregistrements d'une connexion (sous le verrou qui les sérialise).
#[derive(Debug, Default)]
pub(super) struct SaveState {
    /// `posix-rename@openssh.com` : inconnu tant qu'aucun remplacement n'a été tenté.
    atomic_replace: Option<bool>,
}

pub(super) async fn save(s: &Session, path: &str, contents: &[u8], base: &SaveBase) -> Result<SaveOutcome> {
    s.check()?;
    let mut state = s.saves.lock().await;
    s.check()?;
    for _ in 0..ATTEMPTS {
        match attempt(s, &mut state, path, contents, base).await? {
            Done::Written => return Ok(SaveOutcome::Saved(DiskVersion::of(contents))),
            Done::Conflict(now) => return Ok(SaveOutcome::Conflict(now)),
            // Lien redirigé pendant l'envoi : rien n'a été écrit, on recommence sur la
            // nouvelle destination (et sa version).
            Done::Moved => {}
        }
    }
    Err(kept_changing(path))
}

fn kept_changing(path: &str) -> BackendError {
    BackendError::Other(tr_format!(
        "{path} kept changing during the save; nothing was written",
        "{path} n'a cessé de changer pendant l'enregistrement ; rien n'a été écrit"
    ))
}

pub(super) fn too_large(target: &str, limit: u64) -> BackendError {
    let limit = crate::backend::save_limit(limit);
    BackendError::Other(tr_format!(
        "{target} is larger than {limit} on the server: it was neither compared nor replaced",
        "{target} dépasse {limit} sur le serveur : il n'a été ni comparé ni remplacé"
    ))
}

async fn attempt(s: &Session, state: &mut SaveState, path: &str, contents: &[u8], base: &SaveBase) -> Result<Done> {
    let target = resolve_links(s, path).await?;
    let Some((dir, name)) = split(&target) else {
        return Err(BackendError::Other(tr_format!("Invalid file path: {path}", "chemin de fichier invalide : {path}")));
    };
    let checked = *base != SaveBase::Any;
    let limit = base.read_limit();
    let found = inspect(s, &target, checked.then_some(limit)).await?;
    let before = disk_state(&found);
    if checked && !base.accepts(&before) {
        return Ok(Done::Conflict(before));
    }

    if found.is_some() {
        // Sans renommage atomique, inutile d'envoyer : le remplacement serait refusé.
        if state.atomic_replace == Some(false) {
            return Err(no_atomic_replace(&target));
        }
        writable(s, &target).await?;
    }

    let mode = found.as_ref().map(|_| TEMP_MODE);
    let (temp, file) = create_temp(s, dir, name, mode).await?;
    let mut op = Upload { s, target: &target, temp: &temp, limit };
    if let Err(e) = op.fill(file, contents, found.as_ref().map(|f| &f.meta)).await {
        return Err(op.abandon(e).await);
    }

    // Dernière vérification : la cible n'a pas bougé pendant l'envoi. Le temporaire porte le
    // propriétaire et les droits relevés au départ : changés entre-temps (`chmod`, lecture
    // seule, `chown`), le renommage les écraserait. Reprise alors, qui repart des métadonnées
    // actuelles (et refuse un fichier passé en lecture seule).
    let mut changed = false;
    if checked {
        let now = match inspect(s, &target, Some(limit)).await {
            Ok(now) => now,
            Err(e) => return Err(op.abandon(e).await),
        };
        let state = disk_state(&now);
        if state != before {
            op.discard().await;
            return Ok(Done::Conflict(state));
        }
        changed = matches!((&found, &now), (Some(was), Some(now)) if !same_entry(&was.meta, &now.meta));
    } else if let Some(was) = &found {
        // Sans contrôle, le contenu extérieur est écrasé exprès ; seuls comptent les droits.
        match stat_file(s, &target).await {
            Ok(Some(now)) => changed = !same_rights(&was.meta, &now),
            Ok(None) => {}
            Err(e) => return Err(op.abandon(e).await),
        }
    }
    if changed {
        if op.discard().await {
            return Ok(Done::Moved);
        }
        return Err(op.leftover(kept_changing(path)));
    }
    // Le chemin demandé mène toujours à `target` (contrôlé ou non) : un lien redirigé pendant
    // l'envoi ferait écrire l'ancienne destination alors que le chemin lit la nouvelle.
    match resolve_links(s, path).await {
        Ok(now) if now == target => {}
        Ok(_) => {
            if op.discard().await {
                return Ok(Done::Moved);
            }
            return Err(op.leftover(kept_changing(path)));
        }
        Err(e) => return Err(op.abandon(e).await),
    }

    match found {
        Some(_) => op.replace(state).await,
        None => op.create(checked).await,
    }
}

enum Done {
    Written,
    Conflict(DiskState),
    /// Le chemin demandé ne mène plus à la cible inspectée ; rien n'a été écrit.
    Moved,
}

/// Cible trouvée : fichier ordinaire, avec son empreinte si elle a été demandée.
struct Found {
    meta: Metadata,
    version: Option<DiskVersion>,
}

fn disk_state(found: &Option<Found>) -> DiskState {
    match found {
        None => DiskState::Missing,
        // Sans empreinte (`SaveBase::Any`) l'état n'est comparé à rien.
        Some(f) => DiskState::Present(f.version.unwrap_or(DiskVersion { len: 0, digest: [0; 32] })),
    }
}

fn status_code(e: &SftpError) -> Option<StatusCode> {
    match e {
        SftpError::Status(status) => Some(status.status_code),
        _ => None,
    }
}

/// Erreur SFTP : réponse du serveur, ou panne du transport (connexion perdue ?).
async fn fail(s: &Session, path: &str, e: SftpError) -> BackendError {
    if status_code(&e).is_some() {
        return s.sftp_error(path, e);
    }
    transport(s, e.to_string()).await
}

/// Erreur sans réponse du serveur. La fermeture de la connexion peut être vue un peu après
/// l'échec de la requête : on lui laisse un instant pour donner le bon message.
async fn transport(s: &Session, e: String) -> BackendError {
    for _ in 0..10 {
        if s.handle.is_closed() || s.state.is_lost() {
            s.state.mark_lost(lost_message().into());
            return BackendError::Other(lost_message().into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    BackendError::Other(tr_format!("SFTP: {e}", "SFTP : {e}"))
}

fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(i) => &path[..i],
        None => ".",
    }
}

/// Dossier et nom d'un chemin de fichier ; `None` s'il ne désigne pas un fichier.
fn split(path: &str) -> Option<(&str, &str)> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some((parent(path), name))
}

fn is_absolute(path: &str) -> bool {
    // POSIX, ou `C:/…` d'un serveur sous Windows.
    path.starts_with('/') || (path.len() >= 3 && path.as_bytes()[1] == b':' && path.as_bytes()[2] == b'/')
}

/// Suit les liens symboliques jusqu'au fichier réel (absent compris : création à travers un
/// lien cassé).
async fn resolve_links(s: &Session, path: &str) -> Result<String> {
    let mut current = path.to_string();
    for _ in 0..MAX_LINKS {
        match s.sftp.symlink_metadata(current.clone()).await {
            Ok(m) if m.file_type().is_symlink() => {
                let link = match s.sftp.read_link(current.clone()).await {
                    Ok(link) => link,
                    Err(e) => return Err(fail(s, &current, e).await),
                };
                current = if is_absolute(&link) { link } else { join(parent(&current), &link) };
            }
            Ok(_) => return Ok(current),
            Err(e) if status_code(&e) == Some(StatusCode::NoSuchFile) => return Ok(current),
            Err(e) => return Err(fail(s, &current, e).await),
        }
    }
    Err(BackendError::Other(tr_format!("Too many symbolic links: {path}", "trop de liens symboliques : {path}")))
}

/// État de la cible, sans suivre de lien ; refuse ce qui n'est pas un fichier ordinaire.
///
/// `limit` : lire aussi son contenu (au plus `limit` octets) pour en donner l'empreinte. La
/// lecture passe par un descripteur ouvert, qui continuerait de lire l'ancien fichier s'il
/// était remplacé ou supprimé entre-temps : l'entrée est donc revue après la lecture et doit
/// être toujours là, inchangée (taille, propriétaire, droits, date de modification) et de la
/// taille lue ; sinon la comparaison est refaite, quelques fois au plus.
async fn inspect(s: &Session, target: &str, limit: Option<u64>) -> Result<Option<Found>> {
    let Some(limit) = limit else {
        return Ok(stat_file(s, target).await?.map(|meta| Found { meta, version: None }));
    };
    for _ in 0..STABLE_TRIES {
        let Some(meta) = stat_file(s, target).await? else { return Ok(None) };
        // Trop gros d'après ses métadonnées : rien n'est téléchargé.
        if meta.size.is_some_and(|size| size > limit) {
            return Err(too_large(target, limit));
        }
        // Disparu entre-temps : la vérification suivante le dira.
        let Some(version) = hash_file(s, target, limit).await? else { continue };
        match stat_file(s, target).await? {
            Some(after) if same_entry(&meta, &after) && after.size.is_none_or(|size| size == version.len) => {
                return Ok(Some(Found { meta: after, version: Some(version) }));
            }
            _ => {}
        }
    }
    Err(kept_changing(target))
}

/// Ce que SFTP v3 laisse voir d'une entrée (ni inode ni date plus fine que la seconde) ;
/// la date d'accès, que la lecture elle-même change, n'en fait pas partie.
fn same_entry(a: &Metadata, b: &Metadata) -> bool {
    (a.size, a.uid, a.gid, a.permissions, a.mtime) == (b.size, b.uid, b.gid, b.permissions, b.mtime)
}

/// Propriétaire, groupe et droits : ce que le temporaire reprend de la cible (`adopt`).
fn same_rights(a: &Metadata, b: &Metadata) -> bool {
    (a.uid, a.gid, a.permissions) == (b.uid, b.gid, b.permissions)
}

/// Métadonnées de la cible, sans suivre de lien ; `None` : rien à ce chemin.
async fn stat_file(s: &Session, target: &str) -> Result<Option<Metadata>> {
    let meta = match s.sftp.symlink_metadata(target.to_string()).await {
        Ok(m) => m,
        Err(e) if status_code(&e) == Some(StatusCode::NoSuchFile) => return Ok(None),
        Err(e) => return Err(fail(s, target, e).await),
    };
    // Sans droits transmis, le type est inconnu : traité comme un fichier ordinaire.
    if meta.permissions.is_some() {
        match meta.file_type() {
            FileType::File => {}
            FileType::Dir => {
                return Err(BackendError::Other(tr_format!("{target} is a folder", "{target} est un dossier")));
            }
            FileType::Symlink => {
                return Err(BackendError::Other(tr_format!(
                    "{target} was replaced by a link during the save",
                    "{target} a été remplacé par un lien pendant l'enregistrement"
                )));
            }
            FileType::Other => {
                return Err(BackendError::Other(tr_format!(
                    "{target} is not a regular file",
                    "{target} n'est pas un fichier ordinaire"
                )));
            }
        }
    }
    Ok(Some(meta))
}

/// Empreinte du fichier distant, lu par morceaux (identique à `DiskVersion::of` de son
/// contenu) ; `None` s'il n'existe plus. Au-delà de `limit` octets (métadonnées absentes ou
/// dépassées, fichier qui grossit après elles), la lecture s'arrête : erreur explicite.
async fn hash_file(s: &Session, path: &str, limit: u64) -> Result<Option<DiskVersion>> {
    let mut file = match s.sftp.open(path.to_string()).await {
        Ok(file) => file,
        Err(e) if status_code(&e) == Some(StatusCode::NoSuchFile) => return Ok(None),
        Err(e) => return Err(fail(s, path, e).await),
    };
    let read = hash_stream(&mut file, limit).await;
    // Lecture seule : un échec de fermeture ne change rien au contenu lu.
    let _ = file.close().await;
    match read {
        Ok(Some(version)) => Ok(Some(version)),
        Ok(None) => Err(too_large(path, limit)),
        Err(e) => Err(io_fail(s, path, e).await),
    }
}

/// Empreinte d'un flux lu depuis sa position ; `None` : plus de `limit` octets. Au plus
/// `limit + 1` octets sortent du lecteur. russh-sftp peut anticiper des lectures réseau.
async fn hash_stream<R: AsyncRead + Unpin>(reader: &mut R, limit: u64) -> std::io::Result<Option<DiskVersion>> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    let mut bounded = reader.take(limit.saturating_add(1));
    loop {
        let n = match bounded.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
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

async fn io_fail(s: &Session, path: &str, e: std::io::Error) -> BackendError {
    if s.handle.is_closed() || s.state.is_lost() {
        return transport(s, e.to_string()).await;
    }
    match e.kind() {
        std::io::ErrorKind::TimedOut
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::ConnectionReset => transport(s, e.to_string()).await,
        _ => BackendError::Other(format!("{path} : {e}")),
    }
}

fn read_only(target: &str) -> BackendError {
    BackendError::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        tr_format!("{target} is read-only or access is denied", "{target} est en lecture seule ou l'accès est refusé"),
    ))
}

pub(super) fn no_atomic_replace(target: &str) -> BackendError {
    BackendError::Other(tr_format!(
        "The SSH server cannot replace {target} atomically (posix-rename@openssh.com extension missing): \
         nothing was written, so the file cannot be left truncated by a network failure",
        "le serveur SSH ne sait pas remplacer {target} d'un seul coup (extension posix-rename@openssh.com absente) : \
         rien n'a été écrit, pour qu'une coupure réseau ne puisse pas laisser le fichier tronqué"
    ))
}

/// La cible accepte-t-elle l'écriture ? Ouverte sans troncature ni création, puis refermée :
/// un fichier en lecture seule n'est pas remplacé (le renommage ne regarde que le dossier).
async fn writable(s: &Session, target: &str) -> Result<()> {
    match s.sftp.open_with_flags(target.to_string(), OpenFlags::WRITE).await {
        Ok(file) => {
            let _ = file.close().await;
            Ok(())
        }
        Err(e) if status_code(&e) == Some(StatusCode::PermissionDenied) => Err(read_only(target)),
        Err(e) => Err(fail(s, target, e).await),
    }
}

/// Nom temporaire voisin : `.<nom>.inser-save-<pid>-<n>`.
fn temp_name(name: &str) -> String {
    let mut end = name.len().min(NAME_KEEP);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".{}.inser-save-{}-{seq}", &name[..end], std::process::id())
}

/// Crée un temporaire en exclusivité dans `dir`. Un nom déjà pris est remplacé par un autre ;
/// une création sans réponse n'est pas retentée (on ne sait pas si le fichier est le nôtre).
async fn create_temp(s: &Session, dir: &str, name: &str, mode: Option<u32>) -> Result<(String, File)> {
    let mut last = None;
    for _ in 0..TEMP_TRIES {
        let temp = join(dir, &temp_name(name));
        let attrs = FileAttributes { permissions: mode, ..FileAttributes::empty() };
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        match s.sftp.open_with_flags_and_attributes(temp.clone(), flags, attrs).await {
            Ok(file) => return Ok((temp, file)),
            // SFTP v3 n'a pas de code « existe déjà » : OpenSSH répond un échec générique.
            Err(e) if status_code(&e) == Some(StatusCode::Failure) => {
                let taken = s.sftp.symlink_metadata(temp.clone()).await.is_ok();
                let err = s.sftp_error(&temp, e);
                if !taken {
                    return Err(err);
                }
                last = Some(err);
            }
            Err(e) if status_code(&e) == Some(StatusCode::PermissionDenied) => {
                return Err(BackendError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    tr_format!(
                        "Cannot create a file in {dir}: the save needs it to avoid truncating the original",
                        "impossible de créer un fichier dans {dir} : l'enregistrement en a besoin pour ne pas tronquer l'original"
                    ),
                )));
            }
            Err(e) => return Err(fail(s, &temp, e).await),
        }
    }
    Err(last.unwrap_or_else(|| {
        BackendError::Other(tr_format!(
            "Cannot create a temporary file in {dir}",
            "impossible de créer un fichier temporaire dans {dir}"
        ))
    }))
}

/// Un envoi en cours : le temporaire `temp` a été créé par cette opération.
struct Upload<'a> {
    s: &'a Session,
    target: &'a str,
    temp: &'a str,
    /// Octets lus au plus pour comparer une cible apparue (voir `read_limit`).
    limit: u64,
}

impl Upload<'_> {
    /// Écrit le contenu, reprend propriétaire et droits de la cible, ferme avec accusé et
    /// contrôle la taille enregistrée.
    async fn fill(&mut self, mut file: File, contents: &[u8], like: Option<&Metadata>) -> Result<()> {
        let (s, temp) = (self.s, self.temp);
        if let Err(e) = file.write_all(contents).await {
            return Err(io_fail(s, temp, e).await);
        }
        // Attend les accusés de chaque écriture puis, si le serveur propose
        // `fsync@openssh.com`, synchronise le fichier sur son disque (comme `sync_all`).
        if let Err(e) = file.flush().await {
            return Err(io_fail(s, temp, e).await);
        }
        if let Some(like) = like {
            self.adopt(&file, like).await?;
        }
        if let Err(e) = file.close().await {
            return Err(io_fail(s, temp, e).await);
        }
        let meta = match s.sftp.symlink_metadata(temp.to_string()).await {
            Ok(meta) => meta,
            Err(e) => return Err(fail(s, temp, e).await),
        };
        let expected = contents.len() as u64;
        match meta.size {
            Some(size) if size != expected => Err(BackendError::Other(tr_format!(
                "The server stored {size} bytes instead of {expected} in {temp}: {} was not replaced",
                "le serveur a enregistré {size} octets au lieu de {expected} dans {temp} : {} n'a pas été remplacé",
                self.target
            ))),
            _ => Ok(()),
        }
    }

    /// Le temporaire prend le propriétaire, le groupe et les droits de la cible.
    async fn adopt(&self, file: &File, like: &Metadata) -> Result<()> {
        let (s, target) = (self.s, self.target);
        let mine = match file.metadata().await {
            Ok(meta) => meta,
            Err(e) => return Err(fail(s, self.temp, e).await),
        };
        let owner_differs = matches!((like.uid, mine.uid), (Some(a), Some(b)) if a != b)
            || matches!((like.gid, mine.gid), (Some(a), Some(b)) if a != b);
        if owner_differs {
            let owner = FileAttributes { uid: like.uid.or(mine.uid), gid: like.gid.or(mine.gid), ..FileAttributes::empty() };
            if let Err(e) = file.set_metadata(owner).await {
                if status_code(&e).is_none() {
                    return Err(transport(s, e.to_string()).await);
                }
                return Err(BackendError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    tr_format!(
                        "Cannot keep the owner or group of {target} (it belongs to another account): the file was not replaced",
                        "impossible de garder le propriétaire ou le groupe de {target} (il appartient à un autre compte) : le fichier n'a pas été remplacé"
                    ),
                )));
            }
        }
        // Après le changement de propriétaire, qui efface les bits setuid/setgid.
        if let Some(mode) = like.permissions {
            let mode = mode & MODE_BITS;
            if owner_differs || mine.permissions.map(|m| m & MODE_BITS) != Some(mode) {
                let perms = FileAttributes { permissions: Some(mode), ..FileAttributes::empty() };
                if let Err(e) = file.set_metadata(perms).await {
                    return Err(fail(s, self.temp, e).await);
                }
            }
        }
        Ok(())
    }

    /// Supprime le temporaire ; faux s'il a pu rester.
    async fn discard(&self) -> bool {
        match self.s.sftp.remove_file(self.temp.to_string()).await {
            Ok(()) => true,
            Err(e) => status_code(&e) == Some(StatusCode::NoSuchFile),
        }
    }

    /// Échec avant tout remplacement : la cible est intacte, le temporaire est supprimé.
    async fn abandon(&self, err: BackendError) -> BackendError {
        if !self.s.handle.is_closed() && !self.s.state.is_lost() && self.discard().await {
            return err;
        }
        self.leftover(err)
    }

    fn leftover(&self, err: BackendError) -> BackendError {
        let temp = self.temp;
        let note = tr_format!("A temporary file may remain: {temp}", "un fichier temporaire est peut-être resté : {temp}");
        match err {
            BackendError::Io(e) => BackendError::Io(std::io::Error::new(e.kind(), format!("{e}. {note}"))),
            other => BackendError::Other(format!("{other}. {note}")),
        }
    }

    /// Pas de réponse au remplacement : il a pu avoir lieu. Rien n'est rejoué ni supprimé.
    async fn unconfirmed(&self, e: SftpError) -> BackendError {
        let cause = transport(self.s, e.to_string()).await;
        let (target, temp) = (self.target, self.temp);
        BackendError::Other(tr_format!(
            "{cause}. The server did not confirm the save of {target}: it now holds either the previous or the new \
             content, never a mix. Reload it before saving again; {temp} may remain",
            "{cause}. Le serveur n'a pas confirmé l'enregistrement de {target} : il contient soit l'ancien soit le \
             nouveau contenu, jamais un mélange. Rechargez-le avant d'enregistrer à nouveau ; {temp} est peut-être resté"
        ))
    }

    /// Remplacement atomique d'un fichier existant.
    async fn replace(&self, state: &mut SaveState) -> Result<Done> {
        let s = self.s;
        match s.sftp.posix_rename(self.temp.to_string(), self.target.to_string()).await {
            Ok(true) => {
                state.atomic_replace = Some(true);
                Ok(Done::Written)
            }
            Ok(false) => {
                state.atomic_replace = Some(false);
                let err = no_atomic_replace(self.target);
                Err(if self.discard().await { err } else { self.leftover(err) })
            }
            Err(e) if status_code(&e).is_some() => {
                let err = s.sftp_error(self.target, e);
                Err(if self.discard().await { err } else { self.leftover(err) })
            }
            Err(e) => Err(self.unconfirmed(e).await),
        }
    }

    /// Création : jamais par-dessus un fichier apparu entre-temps (sauf `SaveBase::Any`).
    async fn create(&self, checked: bool) -> Result<Done> {
        let (s, temp, target) = (self.s, self.temp, self.target);
        if !checked {
            // Écrire quoi qu'il y ait : le renommage atomique écrase un fichier apparu entre-temps.
            match s.sftp.posix_rename(temp.to_string(), target.to_string()).await {
                Ok(true) => return Ok(Done::Written),
                Ok(false) => {}
                Err(e) if status_code(&e).is_some() => {
                    let err = s.sftp_error(target, e);
                    return Err(if self.discard().await { err } else { self.leftover(err) });
                }
                Err(e) => return Err(self.unconfirmed(e).await),
            }
        } else {
            // Un lien physique échoue si la cible existe : création sans écrasement.
            match s.sftp.hardlink(temp.to_string(), target.to_string()).await {
                Ok(true) => {
                    // Le contenu est en place ; le second nom est retiré (au pire il reste).
                    let _ = self.discard().await;
                    return Ok(Done::Written);
                }
                Ok(false) => {}
                Err(e) if status_code(&e).is_some() => {
                    if let Some(found) = self.appeared().await? {
                        return Ok(found);
                    }
                    // Système de fichiers sans liens physiques : renommage simple.
                }
                Err(e) => return Err(self.unconfirmed(e).await),
            }
        }
        // Le renommage SFTP simple n'écrase pas une cible existante chez OpenSSH.
        match s.sftp.rename(temp.to_string(), target.to_string()).await {
            Ok(()) => Ok(Done::Written),
            Err(e) if status_code(&e).is_some() => {
                if checked {
                    if let Some(found) = self.appeared().await? {
                        return Ok(found);
                    }
                }
                let err = s.sftp_error(target, e);
                Err(if self.discard().await { err } else { self.leftover(err) })
            }
            Err(e) => Err(self.unconfirmed(e).await),
        }
    }

    /// La cible est-elle apparue ? Alors conflit, le temporaire est retiré.
    async fn appeared(&self) -> Result<Option<Done>> {
        let now = match inspect(self.s, self.target, Some(self.limit)).await {
            Ok(now) => now,
            Err(e) => return Err(self.abandon(e).await),
        };
        if now.is_none() {
            return Ok(None);
        }
        self.discard().await;
        Ok(Some(Done::Conflict(disk_state(&now))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_like_posix() {
        assert_eq!(split("/r/a.txt"), Some(("/r", "a.txt")));
        assert_eq!(split("/a.txt"), Some(("/", "a.txt")));
        assert_eq!(split("a.txt"), Some((".", "a.txt")));
        assert_eq!(split("/r/"), None);
        assert_eq!(split("/r/.."), None);
        assert!(is_absolute("/x") && is_absolute("C:/x") && !is_absolute("x/y") && !is_absolute("C:"));
    }

    /// Flux sans fin qui remplit toute la place offerte et compte les octets servis : un
    /// fichier qui grossit pendant la lecture, quoi qu'aient dit ses métadonnées.
    struct Endless {
        served: u64,
    }

    impl AsyncRead for Endless {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let n = buf.remaining();
            buf.put_slice(&vec![b'x'; n]);
            self.served += n as u64;
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn hash_stream_never_asks_more_than_limit_plus_one() {
        for limit in [0, 1, 1000, 64 * 1024 - 1, 64 * 1024, 3 * 64 * 1024 + 7] {
            let mut endless = Endless { served: 0 };
            assert_eq!(hash_stream(&mut endless, limit).await.unwrap(), None, "{limit}");
            assert_eq!(endless.served, limit + 1, "{limit} : octets demandés");
        }
        // Exactement à la limite : même empreinte qu'en mémoire ; un octet de plus : refus.
        let bytes = vec![7u8; 1000];
        assert_eq!(hash_stream(&mut &bytes[..], 1000).await.unwrap(), Some(DiskVersion::of(&bytes)));
        assert_eq!(hash_stream(&mut &bytes[..], 999).await.unwrap(), None);
        assert_eq!(hash_stream(&mut &b""[..], 0).await.unwrap(), Some(DiskVersion::of(b"")));
    }

    #[test]
    fn too_large_names_the_exact_limit() {
        const MIB: u64 = 1024 * 1024;
        let en = too_large("/r/a.log", 20 * MIB).to_string();
        assert!(en.contains("larger than 20 MB on the server"), "{en}");
        let en = too_large("/r/a.log", 20 * MIB + 1).to_string();
        assert!(en.contains("larger than 20971521 bytes on the server"), "{en}");
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let fr = too_large("/r/a.log", 20 * MIB + 1).to_string();
            assert!(fr.contains("dépasse 20971521 octets sur le serveur"), "{fr}");
            let fr = too_large("/r/a.log", 21 * MIB).to_string();
            assert!(fr.contains("dépasse 21 Mo sur le serveur"), "{fr}");
        });
    }

    #[test]
    fn temp_names_are_hidden_unique_and_bounded() {
        let long = "é".repeat(200);
        let a = temp_name(&long);
        let b = temp_name(&long);
        assert_ne!(a, b);
        assert!(a.starts_with('.') && a.contains(".inser-save-"));
        assert!(a.len() < NAME_KEEP + 64, "{a}");
        assert!(temp_name("a.txt").starts_with(".a.txt.inser-save-"));
    }
}
