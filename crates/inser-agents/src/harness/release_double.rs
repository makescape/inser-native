//! US21 · Hôte de libération simulé : des copies artificielles en mémoire, jamais de fichier, de
//! dossier, de Git ni de daemon. Il sert les deux méthodes sur le harness simulé
//! ([`install`]) et applique strictement l'un des deux contrats :
//!
//! - [`Contract::Current`] : le contrat des Kernel publiés (0.6.1, 0.6.8), qui déclarent les deux
//!   méthodes dans `server_methods` sans annoncer la garantie (US54). Entrée `{taskId}` ; sortie
//!   `{status: ready|retained|released, checkpoint|reason}`, jamais l'inventaire qu'Inser lit
//!   (forme relevée par le plan amont, AMONT-4 ; le vocabulaire de `reason` est ici illustratif).
//!   Comme un hôte ancien, il ignore les champs inconnus (`previewToken`) et exécute quand même :
//!   aucun aperçu confirmé ne lie l'effet. Le client ne doit jamais l'appeler.
//! - [`Contract::Attested`] : la proposition d'Inser. Sous un verrou (le `Mutex`), l'hôte compare
//!   le jeton à la version courante, puis chaque condition ; tout écart conserve la copie.
//!
//! Chaque changement d'état ([`ReleaseHost::touch`]) change la version : un fichier apparu, une
//! activité, un partage ou un objet orphelin après l'aperçu périment son jeton.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Value, json};

use super::release::*;
use crate::harness::mock::MockHarness;

/// Le contrat que l'hôte simulé applique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contract {
    Current,
    Attested,
}

/// Une panne à venir, consommée au premier appel concerné. Le suffixe dit, à la lecture d'un
/// test, si l'effet a eu lieu : il est gardé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Fault {
    /// L'effet a lieu, la réponse se perd.
    LoseAfterEffect,
    /// La réponse se perd avant l'effet.
    LoseBeforeEffect,
    /// La réponse arrive illisible, après l'effet.
    GarbledAfterEffect,
}

/// Une copie simulée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCopy {
    pub path: String,
    pub managed: bool,
    pub closed: bool,
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
    pub ignored: Vec<String>,
    pub submodules: Vec<String>,
    pub links: Vec<String>,
    pub unrecoverable: Vec<String>,
    pub recovery: Vec<RecoveryPoint>,
    pub activities: Vec<ReleaseActivity>,
    pub shared_with: Vec<String>,
    pub present: bool,
    pub version: u64,
    pub receipt: Option<String>,
}

impl HostCopy {
    /// Une copie gérée, fermée et propre.
    pub fn clean(path: &str) -> Self {
        Self {
            path: path.into(),
            managed: true,
            closed: true,
            tracked: vec![],
            untracked: vec![],
            ignored: vec![],
            submodules: vec![],
            links: vec![],
            unrecoverable: vec![],
            recovery: vec![RecoveryPoint { name: "checkpoint 1".into(), saved: true }],
            activities: vec![],
            shared_with: vec![],
            present: true,
            version: 1,
            receipt: None,
        }
    }

    fn kept_reason(&self) -> Option<KeptReason> {
        if !self.managed {
            Some(KeptReason::NotManaged)
        } else if !self.closed {
            Some(KeptReason::NotClosed)
        } else if !self.activities.is_empty() {
            Some(KeptReason::Busy)
        } else if !self.shared_with.is_empty() {
            Some(KeptReason::Shared)
        } else if !self.unrecoverable.is_empty() || self.recovery.iter().any(|r| !r.saved) {
            Some(KeptReason::Unrecoverable)
        } else if !(self.tracked.is_empty() && self.untracked.is_empty() && self.submodules.is_empty() && self.links.is_empty()) {
            Some(KeptReason::Changed)
        } else {
            None
        }
    }
}

/// L'hôte simulé.
#[derive(Debug)]
pub struct ReleaseHost {
    pub contract: Contract,
    pub copies: BTreeMap<String, HostCopy>,
    /// L'horloge de l'hôte (ms) ; l'aperçu donne un permis de `permit_ms`.
    pub now_ms: i64,
    pub permit_ms: i64,
    pub fault: Option<Fault>,
    /// L'aperçu répond une erreur de lien tant que c'est vrai.
    pub preview_down: bool,
    /// Les chemins effectivement supprimés, dans l'ordre.
    pub removed: Vec<String>,
    pub previews: Vec<Value>,
    pub releases: Vec<Value>,
    /// L'échéance du permis du dernier aperçu de chaque copie.
    permits: BTreeMap<String, i64>,
}

impl ReleaseHost {
    pub fn new(contract: Contract) -> Self {
        Self {
            contract,
            copies: BTreeMap::new(),
            now_ms: 1_000_000,
            permit_ms: 60_000,
            fault: None,
            preview_down: false,
            removed: vec![],
            previews: vec![],
            releases: vec![],
            permits: BTreeMap::new(),
        }
    }

    /// Change une copie : sa version avance, tout jeton antérieur est périmé.
    pub fn touch(&mut self, task_id: &str, change: impl FnOnce(&mut HostCopy)) {
        let copy = self.copies.get_mut(task_id).expect("copie simulée");
        change(copy);
        copy.version += 1;
    }

    fn token(task_id: &str, copy: &HostCopy) -> String {
        format!("{task_id}@v{}", copy.version)
    }

    pub fn preview(&mut self, params: Value) -> Result<Value, String> {
        self.previews.push(params.clone());
        let call: ReleasePreviewCall = serde_json::from_value(params).map_err(|e| format!("invalid params: {e}"))?;
        if self.preview_down {
            return Err(format!("harness unreachable: {PREVIEW_METHOD}"));
        }
        let copy = self.copies.get(&call.task_id).ok_or_else(|| "unknown task".to_string())?;
        if self.contract == Contract::Current {
            return Ok(Self::published(copy));
        }
        let mut value = json!({
            "taskId": call.task_id, "path": copy.path, "managed": copy.managed, "taskClosed": copy.closed,
            "branch": format!("inser/{}", call.task_id), "head": format!("{:07x}", copy.version),
            "tracked": copy.tracked, "untracked": copy.untracked, "ignored": copy.ignored,
            "submodules": copy.submodules, "links": copy.links, "unrecoverable": copy.unrecoverable,
            "recovery": copy.recovery, "activities": copy.activities, "sharedWith": copy.shared_with,
            "kept": [format!("branch inser/{}", call.task_id)],
        });
        if let Some(receipt) = copy.receipt.clone().filter(|_| !copy.present) {
            value["released"] = json!({"receipt": receipt, "path": copy.path});
        } else {
            value["previewToken"] = json!(Self::token(&call.task_id, copy));
            let until = self.now_ms + self.permit_ms;
            self.permits.insert(call.task_id.clone(), until);
            value["expiresAtMs"] = json!(until);
            value["guarantees"] = json!({"exclusive":true, "revalidated":true, "keepsOnDrift":true});
        }
        Ok(value)
    }

    pub fn release(&mut self, params: Value) -> Result<Value, String> {
        self.releases.push(params.clone());
        let fault = self.fault.take();
        if fault == Some(Fault::LoseBeforeEffect) {
            return Err(format!("harness did not respond to {RELEASE_METHOD}"));
        }
        let task_id = match self.contract {
            // Les Kernel publiés : `taskId` seul est lu, tout autre champ est ignoré sans le dire ;
            // l'état courant décide, sans lien avec l'aperçu confirmé.
            Contract::Current => {
                let task_id = params.get("taskId").and_then(Value::as_str).ok_or_else(|| "invalid params: missing field `taskId`".to_string())?;
                let copy = self.copies.get(task_id).ok_or_else(|| "unknown task".to_string())?;
                if !copy.present || copy.kept_reason().is_some() {
                    return Ok(Self::published(copy));
                }
                task_id.to_string()
            }
            Contract::Attested => {
                let call: ReleaseCall = serde_json::from_value(params).map_err(|e| format!("invalid params: {e}"))?;
                let copy = self.copies.get(&call.task_id).ok_or_else(|| "unknown task".to_string())?;
                let kept = if !copy.present || call.preview_token != Self::token(&call.task_id, copy) {
                    Some(KeptReason::Changed)
                } else if self.permits.get(&call.task_id).is_none_or(|until| self.now_ms > *until) {
                    Some(KeptReason::Expired)
                } else {
                    copy.kept_reason()
                };
                if let Some(reason) = kept {
                    return Ok(json!({"outcome":"kept","reason":reason}));
                }
                call.task_id
            }
        };
        let copy = self.copies.get_mut(&task_id).ok_or_else(|| "unknown task".to_string())?;
        copy.present = false;
        let receipt = format!("receipt-{task_id}-{}", copy.version);
        copy.receipt = Some(receipt.clone());
        self.removed.push(copy.path.clone());
        match fault {
            Some(Fault::LoseAfterEffect) => Err(format!("harness did not respond to {RELEASE_METHOD}")),
            Some(Fault::GarbledAfterEffect) => Ok(json!({"outcome":"released"})),
            _ if self.contract == Contract::Current => Ok(Self::published(copy)),
            _ => Ok(json!({"outcome":"released","receipt":receipt,"path":copy.path})),
        }
    }

    /// La réponse d'un Kernel publié : `released`, `retained` avec motif, ou `ready`.
    fn published(copy: &HostCopy) -> Value {
        let checkpoint = format!("{:07x}", copy.version);
        if !copy.present {
            json!({"status":"released","checkpoint":checkpoint})
        } else if let Some(reason) = copy.kept_reason() {
            json!({"status":"retained","reason":reason})
        } else {
            json!({"status":"ready","checkpoint":checkpoint})
        }
    }
}

/// Sert les deux méthodes du harness simulé avec `host` ; les autres restent celles du mock.
pub fn install(mock: &MockHarness, host: Arc<Mutex<ReleaseHost>>) {
    let h = host.clone();
    mock.set_override(
        PREVIEW_METHOD,
        Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = h.lock().preview(params);
            Box::pin(async move { reply })
        })),
    );
    mock.set_override(
        RELEASE_METHOD,
        Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = host.lock().release(params);
            Box::pin(async move { reply })
        })),
    );
}
