//! Les deux textes remis **hors bande** par le propriétaire : le code d'association d'un appareil et le
//! lien d'un fil partagé. Chacun porte l'empreinte de la clé de l'hôte, donc son identité, et un
//! secret : à copier soi-même, jamais journalisé.

use std::fmt;
use std::path::{Path, PathBuf};

use data_encoding::BASE64URL_NOPAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::super::pairing::{Destination, Scope, Secret, Ticket};
use crate::harness::guest::valid_share_id;

pub const TICKET_PREFIX: &str = "inser-local://pair/";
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

/// Un lien vers un seul fil partagé. `Debug` et [`ThreadLink::masked`] cachent son secret.
#[derive(Clone, PartialEq, Eq)]
pub struct ThreadLink {
    pub(super) socket: PathBuf,
    pub(super) host_id: String,
    pub(super) share: String,
    pub(super) token: String,
}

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

impl fmt::Debug for ThreadLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}
