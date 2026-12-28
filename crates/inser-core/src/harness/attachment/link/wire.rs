//! Les trames du transport local : une longueur sur 4 octets, puis du JSON borné.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::super::live::Unserved;
use super::super::pairing::{Destination, Gesture, PairCode, Paired, Scope};
use super::super::{Code, Command, Refusal, Reply, Target};
use crate::harness::guest::thread;

/// Version des trames. Une autre version n'est jamais interprétée.
pub(super) const LINK: u32 = 1;
/// Un message de 64 Kio, tous ses caractères échappés, et son enveloppe.
pub(super) const ASK_MAX: usize = 512 * 1024;
pub(super) const TELL_MAX: usize = 8 * 1024 * 1024;
/// Taille d'un morceau de réponse : les droits sont relus entre deux.
pub(super) const CHUNK: usize = 16 * 1024;

/// La première trame, envoyée par l'hôte : la demande peut partir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub link: u32,
    /// Absent : l'hôte sert ses fils. Présent : pourquoi il n'en sert aucun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unserved: Option<Unserved>,
}

/// Une demande. Aucun champ d'identité : l'hôte la tire de la connexion.
#[derive(Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub(super) enum Ask {
    Pair {
        contract: String,
        invitation: String,
        secret: String,
        destination: Destination,
        scope: Scope,
        gesture: Gesture,
    },
    Call {
        contract: String,
        target: Target,
        command: Command,
    },
    /// Garde la connexion ouverte : l'hôte dit quand quelque chose a changé, puis la fin.
    Watch {
        contract: String,
        target: Target,
    },
    Thread {
        contract: String,
        share: String,
        token: String,
        want: thread::Ask,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "tell", content = "value", rename_all = "snake_case")]
pub(super) enum Tell {
    Paired(Paired),
    PairRefused(PairCode),
    Reply(Box<Reply>),
    Refused(Refusal),
    /// Quelque chose a changé : relire. Ne dit ni quoi, ni où.
    Changed,
    /// Fin d'un suivi : l'accès n'est plus en vigueur.
    Closed(Code),
    Thread(thread::Reply),
    ThreadRefused(String),
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(super) fn encode(value: &impl Serialize, max: usize) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(value).map_err(io::Error::other)?;
    let len = u32::try_from(body.len()).ok().filter(|_| body.len() <= max).ok_or_else(|| invalid("frame too large"))?;
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub(super) fn send(to: &mut impl Write, value: &impl Serialize, max: usize) -> io::Result<()> {
    to.write_all(&encode(value, max)?)?;
    to.flush()
}

pub(super) fn receive<T: DeserializeOwned>(from: &mut impl Read, max: usize) -> io::Result<T> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        return Err(invalid("frame too large"));
    }
    // La longueur annoncée ne réserve rien d'avance : seuls les octets reçus comptent.
    let mut body = Vec::new();
    from.take(len as u64).read_to_end(&mut body)?;
    if body.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&body).map_err(|_| invalid("unreadable frame"))
}
