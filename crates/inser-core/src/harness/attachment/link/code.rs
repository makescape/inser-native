//! Les deux textes remis **hors bande** par le propriétaire : le code d'association d'un appareil et le
//! lien d'un fil partagé. Chacun porte l'empreinte de la clé de l'hôte, donc son identité, et un
//! secret : à copier soi-même, jamais journalisé.

use std::collections::BTreeSet;
#[cfg(feature = "host")]
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use data_encoding::BASE64URL_NOPAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::super::pairing::{Destination, Scope, Secret, Ticket};
use super::super::Operation;
#[cfg(feature = "host")]
use crate::harness::guest::valid_share_id;

pub const TICKET_PREFIX: &str = "inser-local://pair/";
/// Le code d'un téléphone. Il porte une adresse et les noms des projets, que le consentement montre.
pub const PHONE_PREFIX: &str = "inser://pair/";
pub const THREAD_PREFIX: &str = "inser-local://thread/";
/// Un code collé plus long n'est pas un code.
const CODE_MAX: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TicketCode {
    v: u32,
    socket: PathBuf,
    invitation: String,
    label: String,
    destination: Destination,
    scope: Scope,
    issued_at_ms: i64,
    expires_at_ms: i64,
    secret: String,
}

#[cfg(feature = "host")]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadCode {
    v: u32,
    socket: PathBuf,
    host_id: String,
    share: String,
    token: String,
}

fn pack(prefix: &str, value: &impl Serialize) -> Option<String> {
    let json = serde_json::to_vec(value).ok()?;
    Some(format!("{prefix}{}", BASE64URL_NOPAD.encode(&json)))
}

fn unpack<T: DeserializeOwned>(prefix: &str, text: &str) -> Option<T> {
    // Un copier-coller peut couper le code en lignes ; aucun caractère du code n'est une espace.
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).take(CODE_MAX + 1).collect();
    let body = compact.strip_prefix(prefix).filter(|b| b.len() <= CODE_MAX)?;
    serde_json::from_slice(&BASE64URL_NOPAD.decode(body.as_bytes()).ok()?).ok()
}

/// Le code d'association complet, secret compris.
pub fn ticket_code(ticket: &Ticket, socket: &Path) -> Option<String> {
    pack(
        TICKET_PREFIX,
        &TicketCode {
            v: 1,
            socket: socket.to_owned(),
            invitation: ticket.invitation.clone(),
            label: ticket.label.clone(),
            destination: ticket.destination.clone(),
            scope: ticket.scope.clone(),
            issued_at_ms: ticket.issued_at_ms(),
            expires_at_ms: ticket.expires_at_ms(),
            secret: ticket.secret().expose().to_owned(),
        },
    )
}

/// Lit un code d'association collé. Tout autre texte n'associe rien.
pub fn read_ticket(text: &str) -> Option<(Ticket, PathBuf)> {
    let code: TicketCode = unpack(TICKET_PREFIX, text).filter(|c: &TicketCode| c.v == 1 && c.socket.is_absolute())?;
    let secret = Secret::new(&code.secret)?;
    let validity = (code.issued_at_ms, code.expires_at_ms);
    let ticket = Ticket::received(code.invitation, code.label, code.destination, code.scope, validity, secret)?;
    Some((ticket, code.socket))
}

/// Où un téléphone joint l'hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn local(port: u16) -> Self {
        Self { host: Ipv4Addr::LOCALHOST.to_string(), port }
    }

    /// L'adresse à joindre. Cette version ne connaît que la machine elle-même.
    pub fn address(&self) -> Option<SocketAddr> {
        (self.port != 0 && self.host == Ipv4Addr::LOCALHOST.to_string()).then(|| (Ipv4Addr::LOCALHOST, self.port).into())
    }
}

/// Un projet du code : consentir à un identifiant seul ne serait pas consentir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NamedProject {
    pub id: String,
    pub label: String,
}

const PHONE_CODE: u32 = 2;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PhoneCode {
    v: u32,
    endpoint: Endpoint,
    invitation: String,
    label: String,
    destination: Destination,
    projects: Vec<NamedProject>,
    operations: BTreeSet<Operation>,
    duration_ms: i64,
    issued_at_ms: i64,
    expires_at_ms: i64,
    secret: String,
}

/// Le code d'un téléphone, secret compris. `None` si un projet accordé n'a pas de nom ici.
pub fn phone_code(ticket: &Ticket, endpoint: &Endpoint, projects: Vec<NamedProject>) -> Option<String> {
    let named: BTreeSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    if named != ticket.scope.projects.iter().map(String::as_str).collect() || projects.len() != named.len() {
        return None;
    }
    pack(
        PHONE_PREFIX,
        &PhoneCode {
            v: PHONE_CODE,
            endpoint: endpoint.clone(),
            invitation: ticket.invitation.clone(),
            label: ticket.label.clone(),
            destination: ticket.destination.clone(),
            projects,
            operations: ticket.scope.operations.clone(),
            duration_ms: ticket.scope.duration_ms,
            issued_at_ms: ticket.issued_at_ms(),
            expires_at_ms: ticket.expires_at_ms(),
            secret: ticket.secret().expose().to_owned(),
        },
    )
}

/// Ce qu'un téléphone lit d'un code, avant tout envoi.
#[derive(Debug, Clone)]
pub struct PhoneTicket {
    pub ticket: Ticket,
    pub endpoint: Endpoint,
    pub projects: Vec<NamedProject>,
}

/// Pourquoi un texte n'associe rien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BadCode {
    NotACode,
    /// Un code d'une version que cette application ne lit pas.
    OtherVersion,
    /// Le code d'une autre copie d'Inser sur ordinateur.
    ForAComputer,
}

/// Lit le code collé ou scanné par un téléphone. Tout autre texte n'associe rien.
pub fn read_phone(text: &str) -> Result<PhoneTicket, BadCode> {
    #[derive(Deserialize)]
    struct Version {
        v: u32,
    }
    if text.trim_start().starts_with(TICKET_PREFIX) {
        return Err(BadCode::ForAComputer);
    }
    let Version { v } = unpack(PHONE_PREFIX, text).ok_or(BadCode::NotACode)?;
    if v != PHONE_CODE {
        return Err(BadCode::OtherVersion);
    }
    let code: PhoneCode = unpack(PHONE_PREFIX, text).ok_or(BadCode::NotACode)?;
    let read = || {
        let secret = Secret::new(&code.secret)?;
        let ids: BTreeSet<String> = code.projects.iter().map(|p| p.id.clone()).collect();
        let whole = !ids.is_empty() && ids.len() == code.projects.len() && !code.operations.is_empty() && code.duration_ms > 0;
        let scope = Scope { projects: ids, operations: code.operations.clone(), duration_ms: code.duration_ms };
        let validity = (code.issued_at_ms, code.expires_at_ms);
        let ticket = Ticket::received(code.invitation.clone(), code.label.clone(), code.destination.clone(), scope, validity, secret)?;
        whole.then_some(ticket)
    };
    let ticket = read().ok_or(BadCode::NotACode)?;
    Ok(PhoneTicket { ticket, endpoint: code.endpoint, projects: code.projects })
}

/// Un lien vers un seul fil partagé. `Debug` et [`ThreadLink::masked`] cachent son secret.
#[cfg(feature = "host")]
#[derive(Clone, PartialEq, Eq)]
pub struct ThreadLink {
    pub(super) socket: PathBuf,
    pub(super) host_id: String,
    pub(super) share: String,
    pub(super) token: String,
}

#[cfg(feature = "host")]
impl ThreadLink {
    pub(super) fn new(socket: &Path, host_id: &str, share: &str, token: &str) -> Self {
        Self { socket: socket.to_owned(), host_id: host_id.into(), share: share.into(), token: token.into() }
    }

    /// Le lien complet : à montrer seulement sur demande du propriétaire.
    pub fn url(&self) -> Option<String> {
        let code = ThreadCode {
            v: 1,
            socket: self.socket.clone(),
            host_id: self.host_id.clone(),
            share: self.share.clone(),
            token: self.token.clone(),
        };
        pack(THREAD_PREFIX, &code)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let code: ThreadCode = unpack(THREAD_PREFIX, text)?;
        let valid = code.v == 1
            && code.socket.is_absolute()
            && super::super::valid_id(&code.host_id)
            && valid_share_id(&code.share)
            && code.token.len() == 64;
        valid.then_some(Self { socket: code.socket, host_id: code.host_id, share: code.share, token: code.token })
    }

    pub fn share(&self) -> &str {
        &self.share
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub fn masked(&self) -> String {
        format!("{THREAD_PREFIX}{}…", self.share.get(..9).unwrap_or(&self.share))
    }
}

#[cfg(feature = "host")]
impl fmt::Debug for ThreadLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}
