//! Sonde locale d'un dossier choisi : lecture seule des métadonnées, aucune écriture, aucun Git.
//! À déplacer dans inser-core si le coordinateur regroupe les E/S (voir le reçu US19).

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::{Probe, ProbeError, RootHost, RootIdentity, plain_absolute, wire_path};

/// Identifie `path` sur cette machine : chemin canonique, objet du système de fichiers, dépôt
/// Git englobant (le premier ancêtre qui contient `.git`).
pub fn local_probe(path: &str) -> Probe {
    let requested = Path::new(path);
    if !plain_absolute(requested) {
        return Err(ProbeError::NotAbsolute);
    }
    let canonical = fs::canonicalize(requested).map_err(|e| match e.kind() {
        ErrorKind::NotFound => ProbeError::Missing,
        _ => ProbeError::Unreadable,
    })?;
    let meta = fs::metadata(&canonical).map_err(|_| ProbeError::Unreadable)?;
    if !meta.is_dir() {
        return Err(ProbeError::NotDirectory);
    }
    let repository = canonical.ancestors().find(|a| a.join(".git").exists()).map(wire_path).transpose()?;
    Ok(RootIdentity { host: RootHost::Local, canonical: wire_path(&canonical)?, file_id: file_id(&meta), repository })
}

#[cfg(unix)]
fn file_id(meta: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    Some((meta.dev(), meta.ino()))
}

/// Windows : pas d'identifiant stable sans API instable ; le chemin canonique décide.
#[cfg(not(unix))]
fn file_id(_meta: &fs::Metadata) -> Option<(u64, u64)> {
    None
}
