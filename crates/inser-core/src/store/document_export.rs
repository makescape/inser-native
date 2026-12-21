//! US47 · Enregistrer l'export d'une vue de document : l'écriture, et elle seule.
//!
//! Le texte exporté est produit par `inser_agents::review::tabs::document` ; la décision
//! (« Enregistrer l'export… », emplacement choisi par l'utilisateur, vue figée à cet instant) est
//! prise côté interface. Ici, uniquement l'effet sur disque, avec ses garde-fous :
//!
//! - un nouveau fichier seulement : jamais d'écrasement, ni d'un fichier, ni d'un dossier, ni
//!   d'un lien (même pendant) placé au nom choisi ;
//! - aucun chemin relatif ni composant `.`/`..` : le chemin vient du sélecteur standard ou du
//!   dossier privé du profil résolu par Inser, jamais du document ;
//! - un nom sûr sur toutes les plateformes ([`safe_file_name`]) ;
//! - au plus [`MAX_EXPORT_BYTES`] ;
//! - écriture complète dans un temporaire voisin (`0600`, `fsync`), puis lien sans remplacement :
//!   une interruption ne laisse ni fichier partiel ni temporaire, et une nouvelle demande
//!   explicite peut être faite (jamais de nouvel essai automatique) ;
//! - relu après écriture : un contenu différent est retiré et signalé.
//!
//! Dossier d'exports privé : `<données>/exports/<profil>/` (`0700`), distinct pour chaque
//! profil. [`propose_in`] annonce le chemin sans rien créer ; [`save_private`] n'écrit qu'après
//! confirmation et seulement directement dans ce dossier.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};

use crate::i18n::tr;
use crate::store::library::{ProfileId, valid_piece_name};

/// Sous-dossier des exports privés dans le dossier de données de l'application.
pub const EXPORTS_DIR: &str = "exports";
/// Taille maximale d'un export de vue.
pub const MAX_EXPORT_BYTES: u64 = 4 * 1024 * 1024;
/// Longueur maximale d'un nom de fichier d'export, en octets.
pub const MAX_NAME: usize = 120;
/// Extension des exports de vue.
pub const EXTENSION: &str = ".md";
/// Nom de repli quand rien d'utilisable ne reste du nom proposé.
pub const DEFAULT_NAME: &str = "document-view.md";
/// Suffixes essayés au plus pour annoncer un nom libre dans le dossier privé.
const MAX_SUFFIX: u32 = 999;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    #[error("{} ({} KiB > {} KiB)", tr("The export is too large. Nothing was written.", "L’export est trop volumineux. Rien n’a été écrit."), .size / 1024, MAX_EXPORT_BYTES / 1024)]
    TooLarge { size: u64 },
    #[error("{}", tr("This file name can’t be used. Nothing was written.", "Ce nom de fichier n’est pas utilisable. Rien n’a été écrit."))]
    InvalidName,
    #[error("{}", tr("This folder can’t be used. Nothing was written.", "Ce dossier n’est pas utilisable. Rien n’a été écrit."))]
    InvalidFolder,
    #[error("{prefix}{}", .0.display(), prefix = tr("Already exists, nothing was overwritten: ", "Existe déjà, rien n’a été écrasé : "))]
    Exists(PathBuf),
    #[error("{}", tr("Storage is full. Nothing was written.", "Le stockage est plein. Rien n’a été écrit."))]
    StorageFull,
    #[error("{}", tr("Saving the export was interrupted. Nothing was written.", "L’enregistrement de l’export a été interrompu. Rien n’a été écrit."))]
    Interrupted,
    #[error("{prefix}{0}", prefix = tr("Export storage: ", "stockage de l’export : "))]
    Io(String),
}

impl ExportError {
    /// Code stable (tests, journaux expurgés).
    pub fn kind(&self) -> &'static str {
        match self {
            ExportError::TooLarge { .. } => "tooLarge",
            ExportError::InvalidName => "invalidName",
            ExportError::InvalidFolder => "invalidFolder",
            ExportError::Exists(_) => "exists",
            ExportError::StorageFull => "storageFull",
            ExportError::Interrupted => "interrupted",
            ExportError::Io(_) => "io",
        }
    }
}

fn io_err(e: io::Error) -> ExportError {
    match e.kind() {
        io::ErrorKind::StorageFull => ExportError::StorageFull,
        io::ErrorKind::Interrupted => ExportError::Interrupted,
        k => ExportError::Io(k.to_string()),
    }
}

/// Pannes simulées (tests de reprise) : après le temporaire, ou après le lien final.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    AfterTemp,
    AfterLink,
}

/// Un nom de fichier sûr dérivé de `proposed` : jamais de séparateur, de caractère de contrôle,
/// de point initial ni de chemin ; terminé par [`EXTENSION`] ; au plus [`MAX_NAME`] octets.
pub fn safe_file_name(proposed: &str) -> String {
    let stem = proposed.strip_suffix(EXTENSION).unwrap_or(proposed);
    let mapped: String = stem
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c })
        .collect();
    let mut stem: String = mapped.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    stem = stem.trim_start_matches(['.', ' ', '-']).trim_end_matches(['.', ' ', '-']).to_owned();
    while stem.len() + EXTENSION.len() > MAX_NAME {
        stem.pop();
    }
    let stem = stem.trim_end_matches(['.', ' ', '-']);
    if stem.is_empty() { DEFAULT_NAME.to_owned() } else { format!("{stem}{EXTENSION}") }
}

/// Le dossier d'exports privé d'un profil sous `root` (`<données>/exports`).
pub fn profile_exports_dir(root: &Path, profile: &ProfileId) -> PathBuf {
    root.join(profile.as_str())
}

fn plain_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Le dossier privé est soit absent, soit un vrai dossier (jamais un lien).
fn private_dir_ok(dir: &Path) -> Result<bool, ExportError> {
    if !plain_absolute(dir) {
        return Err(ExportError::InvalidFolder);
    }
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => Ok(true),
        Ok(_) => Err(ExportError::InvalidFolder),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_err(e)),
    }
}

/// Le chemin que l'enregistrement dans le dossier privé `dir` utiliserait pour `proposed`, à
/// annoncer avant confirmation. Lecture seule : rien n'est créé. Un nom déjà pris reçoit un
/// suffixe (`-2`, `-3`…).
pub fn propose_in(dir: &Path, proposed: &str) -> Result<PathBuf, ExportError> {
    let name = safe_file_name(proposed);
    if !private_dir_ok(dir)? {
        return Ok(dir.join(name));
    }
    let stem = name.strip_suffix(EXTENSION).unwrap_or(&name);
    for n in 1..=MAX_SUFFIX {
        let candidate = if n == 1 {
            name.clone()
        } else {
            let suffix = format!("-{n}{EXTENSION}");
            let mut s = stem.to_owned();
            while s.len() + suffix.len() > MAX_NAME {
                s.pop();
            }
            format!("{s}{suffix}")
        };
        let path = dir.join(&candidate);
        if !exists(&path) {
            return Ok(path);
        }
    }
    Err(ExportError::Exists(dir.join(name)))
}

/// Écrit `bytes` dans le nouveau fichier `target`, choisi par l'utilisateur.
pub fn save_new(target: &Path, bytes: &[u8]) -> Result<PathBuf, ExportError> {
    save_new_with(target, bytes, None)
}

fn private_open(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
    let mut f = private_open(path).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { ExportError::Exists(path.to_owned()) } else { io_err(e) })?;
    if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(io_err(e));
    }
    Ok(())
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn temp_name(name: &str) -> Result<String, ExportError> {
    let mut raw = [0u8; 8];
    SystemRandom::new().fill(&mut raw).map_err(|_| ExportError::Io("random".into()))?;
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let short: String = name.chars().take(32).collect();
    Ok(format!(".{short}.{hex}.inser-tmp"))
}

/// [`save_new`] avec une panne simulée (tests de reprise).
#[doc(hidden)]
pub fn save_new_with(target: &Path, bytes: &[u8], fault: Option<Fault>) -> Result<PathBuf, ExportError> {
    let size = bytes.len() as u64;
    if size > MAX_EXPORT_BYTES {
        return Err(ExportError::TooLarge { size });
    }
    if !plain_absolute(target) {
        return Err(ExportError::InvalidFolder);
    }
    let (Some(parent), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str())) else {
        return Err(ExportError::InvalidName);
    };
    // Le dossier choisi doit exister et être un dossier (l'utilisateur l'a choisi : un lien
    // vers un dossier est admis ; le nom final, lui, n'est jamais suivi).
    if !fs::metadata(parent).is_ok_and(|m| m.is_dir()) {
        return Err(ExportError::InvalidFolder);
    }
    if exists(target) {
        return Err(ExportError::Exists(target.to_owned()));
    }
    if name.len() > MAX_NAME || !valid_piece_name(name) {
        return Err(ExportError::InvalidName);
    }
    let tmp = parent.join(temp_name(name)?);
    write_file(&tmp, bytes)?;
    if fault == Some(Fault::AfterTemp) {
        let _ = fs::remove_file(&tmp);
        return Err(ExportError::Interrupted);
    }
    let linked = match fs::hard_link(&tmp, target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(ExportError::Exists(target.to_owned())),
        // Système de fichiers sans liens physiques : création exclusive directe (toujours sans
        // remplacement ; un échec retire le seul fichier créé ici).
        Err(_) => write_file(target, bytes),
    };
    let _ = fs::remove_file(&tmp);
    linked?;
    // Désormais `target` est le fichier créé par cet appel : on peut le retirer en cas d'échec.
    let back_ok = fault != Some(Fault::AfterLink) && fs::read(target).is_ok_and(|b| b == bytes);
    if !back_ok {
        let _ = fs::remove_file(target);
        sync_dir(parent);
        return Err(ExportError::Interrupted);
    }
    sync_dir(parent);
    Ok(target.to_owned())
}

/// Écrit `bytes` dans `target`, annoncé par [`propose_in`] dans le dossier privé `dir`, après
/// confirmation. Le dossier est créé privé au besoin ; une cible ailleurs est refusée.
pub fn save_private(dir: &Path, target: &Path, bytes: &[u8]) -> Result<PathBuf, ExportError> {
    if !plain_absolute(target) || target.parent() != Some(dir) {
        return Err(ExportError::InvalidFolder);
    }
    if !private_dir_ok(dir)? {
        if (bytes.len() as u64) > MAX_EXPORT_BYTES {
            return Err(ExportError::TooLarge { size: bytes.len() as u64 });
        }
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir).map_err(io_err)?;
        if !private_dir_ok(dir)? {
            return Err(ExportError::InvalidFolder);
        }
    }
    save_new(target, bytes)
}

#[cfg(test)]
mod tests;
