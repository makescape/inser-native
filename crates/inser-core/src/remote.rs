//! Commandes Remote SSH : hôtes connus, connexion par étapes, choix du
//! dossier distant, et rattachement des connexions abouties comme machines
//! du workspace (`machine_attach`, `machine_release`, `machine_replace`).
//!
//! Les secrets (phrase de passe, mot de passe) arrivent du frontend par
//! `ssh_answer`, ne sont jamais journalisés ni écrits, et sont effacés de la
//! mémoire (`Zeroizing`) dès la tentative faite.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::i18n::tr;
use crate::Sink;

use crate::backend::ssh::config::{self, HostEntry, SshConfig};
use crate::backend::ssh::known_hosts;
use crate::backend::ssh::{
    connect, ConnectError, PendingAuth, SecretPrompt, SessionEvent, SessionInfo, SshBackend,
    SshPaths, Step, UnknownHost,
};
use crate::backend::{Backend, BackendError, DirEntry, Result};
use crate::commands::{AppState, MachineKey, LOCAL};

enum Pending {
    Host(Box<UnknownHost>),
    Auth(Box<PendingAuth>),
}

pub struct RemoteState {
    paths: Option<SshPaths>,
    next_id: AtomicU32,
    /// Connexions ouvertes pas encore rattachées à une machine, par identifiant.
    sessions: Mutex<HashMap<u32, SshBackend>>,
    /// Connexions qui attendent l'utilisateur, par jeton.
    pending: Mutex<HashMap<u32, Pending>>,
}

impl RemoteState {
    pub fn new() -> Self {
        Self::with_paths(SshPaths::system())
    }

    pub fn with_paths(paths: Option<SshPaths>) -> Self {
        Self {
            paths,
            next_id: AtomicU32::new(1),
            sessions: Mutex::default(),
            pending: Mutex::default(),
        }
    }

    fn paths(&self) -> Result<&SshPaths> {
        self.paths
            .as_ref()
            .ok_or_else(|| BackendError::Other(tr("Home folder not found. SSH is unavailable", "dossier personnel introuvable : SSH indisponible").into()))
    }

    fn session(&self, id: u32) -> Result<SshBackend> {
        self.sessions
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or_else(|| BackendError::Other(tr("SSH connection closed", "connexion SSH fermée").into()))
    }

    /// Retire la connexion `id` des connexions en attente (pour la rattacher).
    fn take_session(&self, id: u32) -> Result<SshBackend> {
        self.sessions
            .lock()
            .unwrap()
            .remove(&id)
            .ok_or_else(|| BackendError::Other(tr("SSH connection closed", "connexion SSH fermée").into()))
    }

    /// Ferme les connexions non rattachées et oublie les demandes en attente.
    pub fn close_all(&self) {
        self.pending.lock().unwrap().clear();
        let closed: Vec<SshBackend> = self.sessions.lock().unwrap().drain().map(|(_, b)| b).collect();
        for backend in closed {
            backend.close();
        }
    }
}

/// Clé de la machine d'une connexion : `ssh:<utilisateur>@<alias>:<port>`, où
/// l'alias est celui de la config SSH, ou l'hôte saisi. Même alias, même
/// utilisateur et même port donnent la même machine.
pub fn machine_key(info: &SessionInfo) -> MachineKey {
    format!("ssh:{}@{}:{}", info.user, info.alias, info.port)
}

/// Rattache la connexion `session` sous sa clé. Si la machine est déjà
/// ouverte, la nouvelle connexion est fermée et l'existante gardée.
pub fn attach(state: &AppState, session: SshBackend) -> MachineKey {
    let key = machine_key(&session.info());
    if let Some(refused) = state.attach_machine(&key, Arc::new(session)) {
        refused.close();
    }
    key
}

/// Ferme la machine `key` : tout ce qui y tourne s'arrête, puis la connexion
/// se ferme. Sans effet sur `local`.
pub fn release(state: &AppState, key: &str) {
    if key == LOCAL {
        return;
    }
    if let Some(backend) = state.remove_machine(key) {
        backend.close();
    }
}

/// Reconnexion : la connexion `session` remplace celle de la machine `key`
/// (tout ce qui tournait sur l'ancienne s'arrête, et elle se ferme).
pub fn replace(state: &AppState, key: &str, session: SshBackend) -> Result<()> {
    if key == LOCAL {
        session.close();
        return Err(BackendError::Other(tr("The local machine cannot be replaced", "la machine locale ne se remplace pas").into()));
    }
    if let Some(old) = state.replace_machine(key, Arc::new(session)) {
        old.close();
    }
    Ok(())
}

impl Default for RemoteState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostList {
    pub hosts: Vec<HostEntry>,
    pub config_path: String,
    pub warnings: Vec<String>,
}

/// Hôtes déclarés dans `~/.ssh/config` (alias sans joker).
pub fn ssh_hosts(state: &AppState) -> Result<HostList> {
    let paths = state.remote.paths()?;
    let config = SshConfig::load(&paths.config, &paths.home);
    Ok(HostList {
        hosts: config.hosts(&paths.home),
        config_path: paths.config.display().to_string(),
        warnings: config.warnings,
    })
}

/// Hôte à joindre : un alias de la config, ou un nom d'hôte saisi.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectTarget {
    pub host: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    /// Nom d'hôte réel enregistré avec l'alias (dossier SSH d'un workspace) :
    /// destination si `host` n'est pas déclaré dans la config de ce poste
    /// (fichier importé d'une autre machine). La clé de machine garde l'alias.
    #[serde(default)]
    pub hostname: Option<String>,
}

/// Réglages de connexion pour `target`, ou `None` sans hôte.
fn resolve_target(config: &SshConfig, target: &ConnectTarget, home: &std::path::Path) -> Option<config::Resolved> {
    let (user, host, port) = if target.user.is_none() && target.port.is_none() {
        // Saisie libre : `utilisateur@hôte:port`, sinon un alias tel quel.
        config::parse_manual(&target.host).unwrap_or((None, target.host.trim().to_string(), None))
    } else {
        (target.user.clone(), target.host.trim().to_string(), target.port)
    };
    if host.is_empty() {
        return None;
    }
    let fallback = target
        .hostname
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty() && *h != host && !config.declares(&host));
    Some(match fallback {
        Some(hostname) => {
            let mut resolved = config.resolve(hostname, user.as_deref(), port, home);
            resolved.alias = host;
            resolved
        }
        None => config.resolve(&host, user.as_deref(), port, home),
    })
}

/// Étape d'une connexion, telle que la voit le frontend.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectStep {
    Connected {
        session: u32,
        info: SessionInfo,
        /// Clé de la machine (voir `machine_key`), pour reconnaître un hôte
        /// déjà ouvert.
        machine: MachineKey,
    },
    #[serde(rename_all = "camelCase")]
    UnknownHost {
        token: u32,
        host: String,
        port: u16,
        fingerprint: String,
        algorithm: String,
        other_types: bool,
    },
    NeedSecret {
        token: u32,
        prompt: SecretPrompt,
    },
    Failed {
        error: ConnectError,
    },
}

fn store(remote: &RemoteState, id: u32, step: std::result::Result<Step, ConnectError>) -> ConnectStep {
    match step {
        Ok(Step::Connected(backend)) => {
            let info = backend.info();
            let machine = machine_key(&info);
            remote.sessions.lock().unwrap().insert(id, backend);
            ConnectStep::Connected { session: id, info, machine }
        }
        Ok(Step::UnknownHost(unknown)) => {
            let step = ConnectStep::UnknownHost {
                token: id,
                host: unknown.host.clone(),
                port: unknown.port,
                fingerprint: unknown.fingerprint.clone(),
                algorithm: unknown.algorithm.clone(),
                other_types: unknown.other_types,
            };
            remote.pending.lock().unwrap().insert(id, Pending::Host(Box::new(unknown)));
            step
        }
        Ok(Step::NeedSecret(pending, prompt)) => {
            remote.pending.lock().unwrap().insert(id, Pending::Auth(pending));
            ConnectStep::NeedSecret { token: id, prompt }
        }
        Err(error) => ConnectStep::Failed { error },
    }
}

/// Ouvre une connexion. La perte ultérieure de la connexion arrive par `on_event`.
pub async fn ssh_connect(
    state: &AppState,
    target: ConnectTarget,
    on_event: Sink<SessionEvent>,
) -> Result<ConnectStep> {
    let paths = state.remote.paths()?.clone();
    let config = SshConfig::load(&paths.config, &paths.home);
    let Some(resolved) = resolve_target(&config, &target, &paths.home) else {
        return Ok(ConnectStep::Failed {
            error: ConnectError::Other { message: tr("Enter a host.", "Indiquez un hôte.").into() },
        });
    };
    let id = state.remote.next_id.fetch_add(1, Ordering::Relaxed);
    let on_event = Arc::new(move |event: SessionEvent| {
        on_event(event);
    });
    let step = connect(&paths, resolved, on_event).await;
    Ok(store(&state.remote, id, step))
}

/// Ajoute à known_hosts la clé présentée lors de l'étape `token`. Seule une
/// clé inconnue peut l'être : une clé différente de celle enregistrée est
/// refusée sans recours.
pub fn ssh_trust_host(state: &AppState, token: u32) -> Result<()> {
    let pending = state.remote.pending.lock().unwrap().remove(&token);
    let Some(Pending::Host(unknown)) = pending else {
        return Err(BackendError::Other(tr("Request expired. Reconnect to continue", "demande expirée : reconnectez-vous").into()));
    };
    let paths = state.remote.paths()?;
    known_hosts::append(&paths.known_hosts, &unknown.host, unknown.port, &unknown.key)?;
    Ok(())
}

/// Répond à une demande de secret ; `None` : passer cette clé (ou annuler).
pub async fn ssh_answer(
    state: &AppState,
    token: u32,
    secret: Option<String>,
) -> Result<ConnectStep> {
    let secret = secret.map(Zeroizing::new);
    let pending = state.remote.pending.lock().unwrap().remove(&token);
    let Some(Pending::Auth(pending)) = pending else {
        return Err(BackendError::Other(tr("Request expired. Reconnect to continue", "demande expirée : reconnectez-vous").into()));
    };
    let step = pending.answer(secret).await;
    Ok(store(&state.remote, token, step))
}

/// Abandonne une connexion en attente ou non rattachée (la connexion réseau
/// se ferme). Une connexion déjà rattachée à une machine n'est pas touchée.
pub fn ssh_cancel(state: &AppState, token: u32) {
    state.remote.pending.lock().unwrap().remove(&token);
    let backend = state.remote.sessions.lock().unwrap().remove(&token);
    if let Some(backend) = backend {
        backend.close();
    }
}

/// Contenu d'un dossier distant, pour choisir le dossier à ouvrir.
pub async fn ssh_read_dir(
    state: &AppState,
    session: u32,
    path: PathBuf,
) -> Result<Vec<DirEntry>> {
    let backend = state.remote.session(session)?;
    backend.read_dir(&path).await
}

/// Rattache la connexion aboutie `session` comme machine du workspace et rend
/// sa clé. Si la machine est déjà ouverte, la nouvelle connexion est fermée et
/// l'existante gardée (une seule connexion par hôte).
pub fn machine_attach(state: &AppState, session: u32) -> Result<MachineKey> {
    let backend = state.remote.take_session(session)?;
    Ok(attach(state, backend))
}

/// Ferme la machine `key` (dernière racine retirée, déconnexion) : ses
/// recherches, surveillances, terminaux et serveurs s'arrêtent, puis la
/// connexion se ferme. Jamais pour `local`.
pub fn machine_release(state: &AppState, key: String) {
    release(state, &key);
}

/// Démarrage du frontend : après un rechargement du webview, les machines SSH
/// rattachées restent ouvertes côté Rust. Les ferme toutes (et les connexions
/// en attente), arrête ce qui tournait en local ; seule `local` reste.
pub fn machines_reset(state: &AppState) {
    state.reset_machines();
}

/// Reconnexion de la machine `key` par la connexion aboutie `session`.
pub fn machine_replace(state: &AppState, key: String, session: u32) -> Result<()> {
    let backend = state.remote.take_session(session)?;
    replace(state, &key, backend)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn target(json: serde_json::Value) -> ConnectTarget {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn registered_hostname_is_used_when_the_alias_is_not_declared_here() {
        let home = Path::new("/home/me");
        let config = SshConfig::parse("Host vps\n  HostName vps.local\n  Port 2222\n", home);
        let other = SshConfig::parse("", home);
        let saved = serde_json::json!({ "host": "vps", "user": "deploy", "port": 22, "hostname": "vps.example" });

        // Alias déclaré sur ce poste : la config l'emporte.
        let r = resolve_target(&config, &target(saved.clone()), home).unwrap();
        assert_eq!((r.alias.as_str(), r.host_name.as_str(), r.port), ("vps", "vps.local", 22));
        // Fichier importé sur un poste sans l'alias : le nom enregistré, l'alias gardé.
        let r = resolve_target(&other, &target(saved), home).unwrap();
        assert_eq!((r.alias.as_str(), r.host_name.as_str(), r.user.as_str()), ("vps", "vps.example", "deploy"));

        // Rétrocompatible : sans `hostname`, l'alias tel quel.
        let r = resolve_target(&other, &target(serde_json::json!({ "host": "vps", "user": "deploy", "port": 22 })), home)
            .unwrap();
        assert_eq!(r.host_name, "vps");
        // Saisie libre inchangée.
        let r = resolve_target(&other, &target(serde_json::json!({ "host": "root@h.example:2200" })), home).unwrap();
        assert_eq!((r.alias.as_str(), r.user.as_str(), r.port), ("h.example", "root", 2200));
        assert!(resolve_target(&other, &target(serde_json::json!({ "host": "  " })), home).is_none());
    }
}
