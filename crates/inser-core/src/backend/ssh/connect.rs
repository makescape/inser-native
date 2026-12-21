//! Ouverture d'une connexion SSH : réseau, vérification de la clé d'hôte,
//! authentification.
//!
//! La connexion se fait par étapes, parce qu'elle peut avoir besoin de
//! l'utilisateur : clé d'hôte inconnue à approuver, phrase de passe d'une clé,
//! mot de passe. Chaque étape rend la main (`Step`) ; l'appelant répond avec
//! `PendingAuth::answer` sans que la connexion soit perdue entre-temps.
//!
//! Ordre d'authentification : agent SSH, fichiers de clé, mot de passe (ou
//! clavier interactif). Les secrets ne sont ni journalisés ni écrits : ils
//! vivent dans un `Zeroizing<String>` le temps d'une tentative.

use crate::i18n::tr;
use crate::tr_format;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, DisconnectReason, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::{decode_secret_key, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{MethodKind, MethodSet};
use serde::Serialize;
use zeroize::Zeroizing;

use super::config::Resolved;
use super::known_hosts::{self, HostKeyStatus};
use super::{ConnState, EventFn, Session, SshBackend};

/// Délai pour joindre l'hôte et terminer l'échange de clés.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Délai pour chaque étape d'authentification.
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
/// Clés de l'agent essayées au plus (les serveurs coupent après ~6 échecs).
const MAX_AGENT_KEYS: usize = 5;
/// Saisies erronées tolérées pour un même secret.
const MAX_TRIES: u32 = 3;

pub type DynAgent = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;
pub type AgentFuture = Pin<Box<dyn Future<Output = Option<DynAgent>> + Send>>;
/// Ouvre une connexion à l'agent SSH (absent : `None`).
pub type AgentConnector = Arc<dyn Fn() -> AgentFuture + Send + Sync>;

/// Fichiers et services de la machine locale, injectables pour les tests.
#[derive(Clone)]
pub struct SshPaths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub known_hosts: PathBuf,
    pub agent: Option<AgentConnector>,
}

impl SshPaths {
    /// `~/.ssh/config`, `~/.ssh/known_hosts` et l'agent du système.
    ///
    /// `INSER_SSH_HOME` (développement, essais) remplace le dossier personnel :
    /// config, known_hosts et clés y sont lus et écrits, sans agent.
    pub fn system() -> Option<Self> {
        if let Some(home) = std::env::var_os("INSER_SSH_HOME").map(PathBuf::from) {
            return Some(Self {
                config: home.join(".ssh").join("config"),
                known_hosts: home.join(".ssh").join("known_hosts"),
                home,
                agent: None,
            });
        }
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)?;
        Some(Self {
            config: home.join(".ssh").join("config"),
            known_hosts: home.join(".ssh").join("known_hosts"),
            home,
            agent: Some(system_agent()),
        })
    }

    /// Clés par défaut d'OpenSSH, utilisées quand la config n'en déclare pas.
    pub fn default_identities(&self) -> Vec<PathBuf> {
        ["id_ed25519", "id_ecdsa", "id_rsa"]
            .iter()
            .map(|name| self.home.join(".ssh").join(name))
            .collect()
    }
}

/// Agent OpenSSH : tube nommé sous Windows, `SSH_AUTH_SOCK` ailleurs.
pub fn system_agent() -> AgentConnector {
    Arc::new(|| {
        Box::pin(async {
            #[cfg(windows)]
            {
                let pipe = std::env::var("SSH_AUTH_SOCK")
                    .ok()
                    .filter(|s| s.starts_with(r"\\.\pipe\"))
                    .unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".to_string());
                let client = tokio::time::timeout(
                    Duration::from_secs(2),
                    AgentClient::connect_named_pipe(pipe),
                )
                .await
                .ok()?
                .ok()?;
                Some(client.dynamic())
            }
            #[cfg(unix)]
            {
                let client = AgentClient::connect_env().await.ok()?;
                Some(client.dynamic())
            }
        }) as AgentFuture
    })
}

/// Échec de connexion, avec un message en français pour l'utilisateur.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectError {
    Unreachable { message: String },
    Timeout { message: String },
    #[serde(rename_all = "camelCase")]
    HostKeyMismatch {
        message: String,
        fingerprint: String,
        known_hosts: String,
        line: usize,
    },
    AuthFailed { message: String },
    Unsupported { message: String },
    Other { message: String },
}

impl ConnectError {
    pub fn message(&self) -> &str {
        match self {
            ConnectError::Unreachable { message }
            | ConnectError::Timeout { message }
            | ConnectError::HostKeyMismatch { message, .. }
            | ConnectError::AuthFailed { message }
            | ConnectError::Unsupported { message }
            | ConnectError::Other { message } => message,
        }
    }
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// Clé présentée par un hôte absent de known_hosts.
#[derive(Debug, Clone)]
pub struct UnknownHost {
    pub host: String,
    pub port: u16,
    pub key: PublicKey,
    pub fingerprint: String,
    pub algorithm: String,
    /// L'hôte est déjà connu avec une clé d'un autre type.
    pub other_types: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    Passphrase,
    Password,
}

/// Secret demandé à l'utilisateur.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPrompt {
    pub kind: SecretKind,
    /// Clé concernée (chemin) ou `utilisateur@hôte`.
    pub subject: String,
    /// La saisie précédente a été refusée.
    pub retry: bool,
}

/// Étape suivante d'une connexion.
pub enum Step {
    Connected(SshBackend),
    UnknownHost(UnknownHost),
    NeedSecret(Box<PendingAuth>, SecretPrompt),
}

/// Décision prise pendant l'échange de clés, relue après coup.
#[derive(Debug, Clone)]
enum HostCheck {
    Known,
    Unknown(PublicKey, bool),
    Mismatch(PublicKey, usize),
    Revoked(PublicKey, usize),
    Failed(String),
}

/// Gestionnaire russh côté client : vérifie la clé d'hôte, signale la perte
/// de connexion.
pub(crate) struct Client {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    check: Arc<Mutex<Option<HostCheck>>>,
    state: Arc<ConnState>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // Un certificat d'hôte n'est pas vérifié contre une autorité : on
        // compare sa clé publique, comme une clé simple.
        let key = key.public_key();
        let decision = match known_hosts::check(&self.known_hosts, &self.host, self.port, &key) {
            Ok(HostKeyStatus::Known) => HostCheck::Known,
            Ok(HostKeyStatus::Unknown { other_types }) => HostCheck::Unknown(key, other_types),
            Ok(HostKeyStatus::Mismatch { line }) => HostCheck::Mismatch(key, line),
            Ok(HostKeyStatus::Revoked { line }) => HostCheck::Revoked(key, line),
            Err(e) => HostCheck::Failed(tr_format!("Could not read {}: {e}", "lecture de {} impossible : {e}",
                self.known_hosts.display()
            )),
        };
        let accept = matches!(decision, HostCheck::Known);
        *self.check.lock().unwrap() = Some(decision);
        Ok(accept)
    }

    async fn disconnected(&mut self, reason: DisconnectReason<Self::Error>) -> Result<(), Self::Error> {
        match reason {
            DisconnectReason::ReceivedDisconnect(info) => {
                self.state.mark_lost(if info.message.is_empty() {
                    tr("The server closed the connection", "le serveur a fermé la connexion").to_string()
                } else {
                    tr_format!("The server closed the connection: {}", "le serveur a fermé la connexion : {}", info.message)
                });
                Ok(())
            }
            DisconnectReason::Error(e) => {
                self.state.mark_lost(tr_format!("Connection interrupted: {e}", "connexion interrompue : {e}"));
                Err(e)
            }
        }
    }
}

pub(crate) type Handle = client::Handle<Client>;

fn client_config() -> client::Config {
    client::Config {
        // Le serveur ne répond plus : coupé après ~45 s, signalé à l'utilisateur.
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        inactivity_timeout: None,
        nodelay: true,
        ..client::Config::default()
    }
}

/// Se connecte à l'hôte décrit par `resolved`. `on_event` recevra la perte
/// de connexion une fois la session ouverte.
pub async fn connect(paths: &SshPaths, resolved: Resolved, on_event: EventFn) -> Result<Step, ConnectError> {
    if let Some(directive) = resolved.unsupported.first() {
        return Err(ConnectError::Unsupported {
            message: tr_format!(
                    "The SSH configuration for “{}” uses {directive}, which Inser does not support yet. Connection canceled to avoid connecting directly.",
                    "{directive} est défini pour « {} » dans la configuration SSH : non pris en charge par Inser pour l'instant. Connexion annulée plutôt que tentée en direct.",
                resolved.alias
            ),
        });
    }
    let target = format!("{}:{}", resolved.host_name, resolved.port);
    let stream = match tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect((resolved.host_name.as_str(), resolved.port)),
    )
    .await
    {
        Err(_) => {
            return Err(ConnectError::Timeout {
                message: tr_format!("{target} did not respond within {} s.", "{target} ne répond pas (délai de {} s dépassé).", CONNECT_TIMEOUT.as_secs()),
            })
        }
        Ok(Err(e)) => {
            let message = match e.kind() {
                std::io::ErrorKind::ConnectionRefused => {
                    tr_format!(
                        "{target} refused the connection. Is an SSH server running on this port?",
                        "{target} refuse la connexion (aucun serveur SSH sur ce port ?)."
                    )
                }
                _ => tr_format!("Could not reach {target}: {e}", "Impossible de joindre {target} : {e}"),
            };
            return Err(ConnectError::Unreachable { message });
        }
        Ok(Ok(stream)) => stream,
    };
    let _ = stream.set_nodelay(true);

    let state = Arc::new(ConnState::new(on_event));
    let check = Arc::new(Mutex::new(None));
    let handler = Client {
        host: resolved.host_name.clone(),
        port: resolved.port,
        known_hosts: paths.known_hosts.clone(),
        check: check.clone(),
        state: state.clone(),
    };
    let outcome = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect_stream(Arc::new(client_config()), stream, handler),
    )
    .await;
    let decision = check.lock().unwrap().clone();
    let handle = match outcome {
        Err(_) => {
            return Err(ConnectError::Timeout {
                message: tr_format!("{target}: key exchange timed out.", "{target} : l'échange de clés n'a pas abouti à temps."),
            })
        }
        Ok(Ok(handle)) => handle,
        Ok(Err(e)) => {
            return Err(match decision {
                Some(HostCheck::Unknown(key, other_types)) => {
                    return Ok(Step::UnknownHost(UnknownHost {
                        host: resolved.host_name.clone(),
                        port: resolved.port,
                        fingerprint: known_hosts::fingerprint(&key),
                        algorithm: key.algorithm().as_str().to_string(),
                        key,
                        other_types,
                    }))
                }
                Some(HostCheck::Mismatch(key, line)) => ConnectError::HostKeyMismatch {
                    message: tr_format!(
                            "The host key for {} has changed (received fingerprint {}). It differs from the one saved on line {line} of {}. This could indicate a man-in-the-middle attack. Connection refused. If the change is legitimate, remove the old line from that file.",
                            "La clé d'hôte de {} a changé (empreinte reçue {}). Elle ne correspond pas à celle enregistrée ligne {line} de {}. Il peut s'agir d'une attaque de l'homme du milieu : connexion refusée. Si le changement est légitime, retirez l'ancienne ligne de ce fichier.",
                        known_hosts::host_label(&resolved.host_name, resolved.port),
                        known_hosts::fingerprint(&key),
                        paths.known_hosts.display()
                    ),
                    fingerprint: known_hosts::fingerprint(&key),
                    known_hosts: paths.known_hosts.display().to_string(),
                    line,
                },
                Some(HostCheck::Revoked(key, line)) => ConnectError::HostKeyMismatch {
                    message: tr_format!(
                            "The host key for {} was revoked (line {line} of {}). Connection refused.",
                            "La clé d'hôte de {} est révoquée (ligne {line} de {}) : connexion refusée.",
                        resolved.host_name,
                        paths.known_hosts.display()
                    ),
                    fingerprint: known_hosts::fingerprint(&key),
                    known_hosts: paths.known_hosts.display().to_string(),
                    line,
                },
                Some(HostCheck::Failed(message)) => ConnectError::Other { message },
                Some(HostCheck::Known) | None => ConnectError::Unreachable {
                    message: tr_format!("SSH negotiation failed with {target}: {e}", "Échec de la négociation SSH avec {target} : {e}"),
                },
            })
        }
    };

    let mut identities = if resolved.identity_files.is_empty() {
        paths.default_identities()
    } else {
        resolved.identity_files.clone()
    };
    identities.dedup();
    let mut queue = VecDeque::new();
    if paths.agent.is_some() && !resolved.identities_only {
        queue.push_back(Method::Agent);
    }
    queue.extend(identities.into_iter().map(Method::Key));
    queue.push_back(Method::Password);

    let pending = PendingAuth {
        handle,
        resolved,
        state,
        agent: paths.agent.clone(),
        queue,
        waiting: None,
        tried: Vec::new(),
        methods: None,
        probed: false,
    };
    pending.advance().await
}

enum Method {
    Agent,
    Key(PathBuf),
    Password,
}

enum Waiting {
    Passphrase {
        path: PathBuf,
        text: Zeroizing<String>,
        tries: u32,
    },
    Password {
        tries: u32,
    },
}

/// Connexion établie et vérifiée, en cours d'authentification.
pub struct PendingAuth {
    handle: Handle,
    resolved: Resolved,
    state: Arc<ConnState>,
    agent: Option<AgentConnector>,
    queue: VecDeque<Method>,
    waiting: Option<Waiting>,
    /// Clés publiques déjà proposées (agent), pour ne pas redemander la
    /// phrase de passe d'une clé que l'agent détient.
    tried: Vec<PublicKey>,
    /// Méthodes acceptées par le serveur, d'après son dernier refus.
    methods: Option<MethodSet>,
    probed: bool,
}

fn auth_error(e: impl fmt::Display) -> ConnectError {
    ConnectError::Other {
        message: tr_format!("Authentication error: {e}", "Erreur pendant l'authentification : {e}"),
    }
}

async fn timed<T, E: fmt::Display>(future: impl Future<Output = Result<T, E>>) -> Result<T, ConnectError> {
    match tokio::time::timeout(AUTH_TIMEOUT, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(auth_error(e)),
        Err(_) => Err(ConnectError::Timeout {
            message: tr("The server stopped responding during authentication.", "Le serveur ne répond plus pendant l'authentification.").into(),
        }),
    }
}

impl PendingAuth {
    pub fn label(&self) -> String {
        format!("{}@{}", self.resolved.user, self.resolved.host_name)
    }

    fn allows(&self, kind: MethodKind) -> bool {
        self.methods.as_ref().is_none_or(|m| m.contains(&kind))
    }

    /// Note le résultat d'une tentative ; vrai si l'authentification a réussi.
    fn record(&mut self, result: AuthResult) -> bool {
        match result {
            AuthResult::Success => true,
            AuthResult::Failure { remaining_methods, .. } => {
                if !remaining_methods.is_empty() {
                    self.methods = Some(remaining_methods);
                }
                false
            }
        }
    }

    async fn try_key(&mut self, key: PrivateKey) -> Result<bool, ConnectError> {
        let hash = if key.algorithm().is_rsa() {
            timed(self.handle.best_supported_rsa_hash()).await?.flatten()
        } else {
            None
        };
        self.tried.push(key.public_key().clone());
        let user = self.resolved.user.clone();
        let result = timed(
            self.handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)),
        )
        .await?;
        Ok(self.record(result))
    }

    async fn try_agent(&mut self) -> Result<bool, ConnectError> {
        let Some(connect) = self.agent.clone() else {
            return Ok(false);
        };
        let Some(mut agent) = connect().await else {
            return Ok(false);
        };
        let Ok(Ok(identities)) =
            tokio::time::timeout(Duration::from_secs(5), agent.request_identities()).await
        else {
            return Ok(false);
        };
        let keys: Vec<PublicKey> = identities
            .into_iter()
            .filter_map(|identity| match identity {
                AgentIdentity::PublicKey { key, .. } => Some(key),
                AgentIdentity::Certificate { .. } => None,
            })
            .take(MAX_AGENT_KEYS)
            .collect();
        for key in keys {
            if !self.allows(MethodKind::PublicKey) {
                break;
            }
            let hash = if key.algorithm().is_rsa() {
                timed(self.handle.best_supported_rsa_hash()).await?.flatten()
            } else {
                None
            };
            self.tried.push(key.clone());
            let user = self.resolved.user.clone();
            match tokio::time::timeout(
                AUTH_TIMEOUT,
                self.handle.authenticate_publickey_with(user, key, hash, &mut agent),
            )
            .await
            {
                Ok(Ok(result)) => {
                    if self.record(result) {
                        return Ok(true);
                    }
                }
                // L'agent refuse de signer : clé suivante.
                Ok(Err(_)) => continue,
                Err(_) => {
                    return Err(ConnectError::Timeout {
                        message: tr("The SSH agent or server is not responding.", "L'agent SSH ou le serveur ne répond pas.").into(),
                    })
                }
            }
        }
        Ok(false)
    }

    async fn try_password(&mut self, password: &Zeroizing<String>) -> Result<bool, ConnectError> {
        let user = self.resolved.user.clone();
        if self.allows(MethodKind::Password) {
            let result = timed(
                self.handle
                    .authenticate_password(user.clone(), password.as_str()),
            )
            .await?;
            if self.record(result) {
                return Ok(true);
            }
        }
        // Serveurs PAM : le mot de passe passe par le clavier interactif.
        if self.allows(MethodKind::KeyboardInteractive) {
            let mut response = timed(
                self.handle
                    .authenticate_keyboard_interactive_start(user, None),
            )
            .await?;
            for _ in 0..4 {
                match response {
                    KeyboardInteractiveAuthResponse::Success => return Ok(true),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                        if !remaining_methods.is_empty() {
                            self.methods = Some(remaining_methods);
                        }
                        return Ok(false);
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                        // Les invites masquées reçoivent le mot de passe, les autres rien.
                        let answers = prompts
                            .iter()
                            .map(|p| if p.echo { String::new() } else { password.to_string() })
                            .collect();
                        response = timed(
                            self.handle
                                .authenticate_keyboard_interactive_respond(answers),
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(false)
    }

    /// Répond à la dernière demande : `None` passe la clé (ou abandonne le
    /// mot de passe).
    pub async fn answer(mut self, secret: Option<Zeroizing<String>>) -> Result<Step, ConnectError> {
        match self.waiting.take() {
            Some(Waiting::Passphrase { path, text, tries }) => {
                if let Some(passphrase) = secret {
                    match decode_secret_key(&text, Some(passphrase.as_str())) {
                        Ok(key) => {
                            drop(passphrase);
                            if self.try_key(key).await? {
                                return self.finish().await;
                            }
                        }
                        Err(_) if tries + 1 < MAX_TRIES => {
                            let subject = path.display().to_string();
                            self.waiting = Some(Waiting::Passphrase { path, text, tries: tries + 1 });
                            return Ok(Step::NeedSecret(
                                Box::new(self),
                                SecretPrompt { kind: SecretKind::Passphrase, subject, retry: true },
                            ));
                        }
                        Err(_) => {}
                    }
                }
            }
            Some(Waiting::Password { tries }) => {
                let Some(password) = secret else {
                    return Err(ConnectError::AuthFailed {
                        message: tr("Connection canceled. No password entered.", "Connexion annulée : aucun mot de passe saisi.").into(),
                    });
                };
                if self.try_password(&password).await? {
                    return self.finish().await;
                }
                drop(password);
                if tries + 1 < MAX_TRIES
                    && (self.allows(MethodKind::Password) || self.allows(MethodKind::KeyboardInteractive))
                {
                    self.waiting = Some(Waiting::Password { tries: tries + 1 });
                    let subject = self.label();
                    return Ok(Step::NeedSecret(
                        Box::new(self),
                        SecretPrompt { kind: SecretKind::Password, subject, retry: true },
                    ));
                }
                return Err(ConnectError::AuthFailed {
                    message: tr_format!(
                        "Authentication failed for {}. Incorrect password.",
                        "Authentification refusée pour {} : mot de passe incorrect.", self.label()),
                });
            }
            None => {}
        }
        self.advance().await
    }

    /// Essaie les méthodes restantes jusqu'à réussir ou devoir demander un secret.
    async fn advance(mut self) -> Result<Step, ConnectError> {
        if !self.probed {
            self.probed = true;
            // « none » : le serveur annonce ses méthodes (ou accepte sans rien).
            let user = self.resolved.user.clone();
            let result = timed(self.handle.authenticate_none(user)).await?;
            if self.record(result) {
                return self.finish().await;
            }
        }
        while let Some(method) = self.queue.pop_front() {
            match method {
                Method::Agent => {
                    if self.allows(MethodKind::PublicKey) && self.try_agent().await? {
                        return self.finish().await;
                    }
                }
                Method::Key(path) => {
                    if !self.allows(MethodKind::PublicKey) {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let text = Zeroizing::new(text);
                    match decode_secret_key(&text, None) {
                        Ok(key) => {
                            if self.tried.iter().any(|k| k.key_data() == key.public_key().key_data()) {
                                continue;
                            }
                            if self.try_key(key).await? {
                                return self.finish().await;
                            }
                        }
                        Err(russh::keys::Error::KeyIsEncrypted) => {
                            if self.agent_had(&path) {
                                continue;
                            }
                            let subject = path.display().to_string();
                            self.waiting = Some(Waiting::Passphrase { path, text, tries: 0 });
                            return Ok(Step::NeedSecret(
                                Box::new(self),
                                SecretPrompt { kind: SecretKind::Passphrase, subject, retry: false },
                            ));
                        }
                        // Format non reconnu : clé suivante.
                        Err(_) => continue,
                    }
                }
                Method::Password => {
                    if self.allows(MethodKind::Password) || self.allows(MethodKind::KeyboardInteractive) {
                        self.waiting = Some(Waiting::Password { tries: 0 });
                        let subject = self.label();
                        return Ok(Step::NeedSecret(
                            Box::new(self),
                            SecretPrompt { kind: SecretKind::Password, subject, retry: false },
                        ));
                    }
                }
            }
        }
        Err(ConnectError::AuthFailed {
            message: tr_format!(
                    "Authentication failed for {}. The server accepted none of the available authentication methods.",
                    "Authentification refusée pour {} : ni l'agent SSH, ni les clés, ni le mot de passe n'ont été acceptés.",
                self.label()
            ),
        })
    }

    /// La clé publique voisine (`.pub`) a déjà été proposée par l'agent.
    fn agent_had(&self, path: &Path) -> bool {
        let mut public = path.as_os_str().to_owned();
        public.push(".pub");
        russh::keys::load_public_key(PathBuf::from(public))
            .map(|key| self.tried.iter().any(|k| k.key_data() == key.key_data()))
            .unwrap_or(false)
    }

    /// Authentifié : ouvre SFTP et relève le dossier personnel.
    async fn finish(self) -> Result<Step, ConnectError> {
        let label = self.label();
        let session = Session::open(self.handle, self.resolved, self.state)
            .await
            .map_err(|e| ConnectError::Other {
                message: tr_format!(
                    "Connected to {label}, but could not open the session: {e}",
                    "Connecté à {label}, mais l'ouverture de la session a échoué : {e}"
                ),
            })?;
        Ok(Step::Connected(SshBackend::from_session(session)))
    }
}
