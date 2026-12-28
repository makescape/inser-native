//! Le reçu survit à la perte d'un accusé. Pas de consigne, de réponse, de
//! répertoire, de nom d'hôte ni d'identifiant du fournisseur sur le disque.
use super::{Target, proof::{Birth, incomplete}};
use crate::persist::Storage;
use inser_core::{harness::ssh::{Seal, digest}, i18n::tr};
use rand::distributions::{Alphanumeric, DistString};
use serde::{Deserialize, Serialize};

const SAVED_TARGET: &str = "inser.agents.ssh.target";

fn private_read(storage: &Storage, key: &str) -> Result<Option<String>, String> {
    let raw = match storage.key_path(key) {
        Some(path) => {
            if let Ok(meta) = path.symlink_metadata() {
                if !meta.is_file() {
                    return Err(unavailable());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
                        return Err(unavailable());
                    }
                }
            }
            inser_core::backend::preview::launch::read_private(&path, 32_768)
                .map_err(|_| unavailable())?
        }
        None => storage.try_get(key).map_err(|_| unavailable())?,
    };
    if raw.as_ref().is_some_and(|text| text.len() > 32_768) {
        return Err(unavailable());
    }
    Ok(raw)
}

/// Une destination facultative à préremplir. Ni connexion ni envoi automatique.
pub fn remember(storage: &Storage, target: &Target) -> Result<(), String> {
    target.validate()?;
    let _guard = storage.guard(SAVED_TARGET).map_err(|_| unavailable())?;
    storage.set_private_durable(SAVED_TARGET, target).map_err(|_| unavailable())
}

pub fn remembered(storage: &Storage) -> Result<Option<Target>, String> {
    let Some(raw) = private_read(storage, SAVED_TARGET)? else { return Ok(None) };
    let target: Target = serde_json::from_str(&raw).map_err(|_| unavailable())?;
    target.validate()?;
    Ok(Some(target))
}

/// Retirer la cible des réglages ne doit jamais lever le blocage d'un envoi incertain.
pub fn forget(storage: &Storage) -> Result<(), String> {
    let _guard = storage.guard(SAVED_TARGET).map_err(|_| unavailable())?;
    storage.remove(SAVED_TARGET).map_err(|_| unavailable())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    slot: String,
    pub seal: Seal,
    pub account: String,
    pub task: String,
    pub key: String,
    pub birth: Option<Birth>,
    pub pending: Option<Pending>,
    accepted: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pending {
    pub key: String,
    pub after: i64,
}

pub(super) fn new_key() -> String { format!("ssh-{:032x}", rand::random::<u128>()) }

// Le Kernel masque « sk- » suivi de 32 caractères dans l'accusé de
// harness_start, y compris dans « desk- ». Avec « ssh- » et 27 caractères
// en minuscules, on reste en dessous de ce seuil avec plus de 128 bits.
const TASK_SUFFIX: usize = 27;

fn new_task() -> String {
    let id = Alphanumeric.sample_string(&mut rand::thread_rng(), TASK_SUFFIX).to_ascii_lowercase();
    format!("desk-ssh-{id}")
}

fn valid_task(task: &str) -> bool {
    // Les anciens reçus restent liés à leur fil initial, même si le premier
    // accusé était masqué. La relecture par clé porte l'identifiant entier.
    valid(task, "desk-ssh-", 32) || task.strip_prefix("desk-ssh-").is_some_and(|id| {
        id.len() == TASK_SUFFIX && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn valid(value: &str, prefix: &str, length: usize) -> bool {
    value.strip_prefix(prefix).is_some_and(|id| {
        id.len() == length && id.bytes().all(|c| c.is_ascii_hexdigit())
    })
}

pub(super) fn unavailable() -> String {
    tr(
        "Could not read or save the SSH receipt. Check this profile before trying again.",
        "Impossible de lire ou d’enregistrer le reçu SSH. Vérifie ce profil avant de réessayer.",
    ).into()
}

impl Receipt {
    pub fn first(target: &Target, seal: &Seal, account: &str, key: &str) -> Self {
        Self {
            slot: target.slot(), seal: seal.clone(), account: account.into(),
            task: new_task(), key: key.into(), birth: None, pending: None, accepted: None,
        }
    }

    pub fn follow(&mut self, after: i64, key: &str) {
        self.pending = Some(Pending { key: key.into(), after });
    }

    pub fn confirm_follow(&mut self) -> Result<(), String> {
        let pending = self.pending.take().ok_or_else(incomplete)?;
        self.accepted = Some(digest(&pending.key));
        Ok(())
    }

    pub fn accepted(&self) -> Option<String> {
        if self.birth.is_none() || self.pending.is_some() {
            return None;
        }
        Some(self.accepted.clone().unwrap_or_else(|| digest(&self.key)))
    }

    pub fn name(target: &Target) -> String {
        format!("inser.agents.ssh.{}", target.slot())
    }

    fn validate(&self, target: &Target) -> Result<(), String> {
        if self.slot != target.slot() || !self.seal.complete()
            || !valid(&self.account, "", 64) || !valid_task(&self.task)
            || !valid(&self.key, "ssh-", 32)
            || self.birth.is_some_and(|b| b.seq <= 0 || b.ms <= 0)
            || self.accepted.as_ref().is_some_and(|id| self.birth.is_none() || !valid(id, "", 64))
            || self.pending.as_ref().is_some_and(|p| {
                self.birth.is_none_or(|b| p.after <= b.seq) || !valid(&p.key, "ssh-", 32) || p.key == self.key
            })
        {
            return Err(incomplete());
        }
        Ok(())
    }

    pub fn load(storage: &Storage, target: &Target) -> Result<Option<Self>, String> {
        let key = Self::name(target);
        let Some(raw) = private_read(storage, &key)? else { return Ok(None) };
        let record: Self = serde_json::from_str(&raw).map_err(|_| unavailable())?;
        record.validate(target)?;
        Ok(Some(record))
    }

    pub fn save(&self, storage: &Storage, target: &Target) -> Result<(), String> {
        self.validate(target)?;
        storage.set_private_durable(&Self::name(target), self).map_err(|_| unavailable())
    }
}
