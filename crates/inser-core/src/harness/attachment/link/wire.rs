//! Les trames du transport local : une longueur sur 4 octets, puis du JSON borné.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::super::live::Unserved;
use super::super::pairing::{Destination, Gesture, PairCode, Paired, Scope};
use super::super::{Code, Command, Refusal, Reply, Target};
#[cfg(feature = "host")]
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
pub enum Ask {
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
    /// Garde la connexion ouverte : l'hôte dit quand quelque chose a changé, puis la fin. L'appareil
    /// répond à chaque signe par [`echo`].
    Watch {
        contract: String,
        target: Target,
        /// Le nom que son utilisateur donne à l'appareil, pour l'affichage seulement ([`shown_name`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    #[cfg(feature = "host")]
    Thread {
        contract: String,
        share: String,
        token: String,
        want: thread::Ask,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "tell", content = "value", rename_all = "snake_case")]
pub enum Tell {
    Paired(Paired),
    PairRefused(PairCode),
    Reply(Box<Reply>),
    Refused(Refusal),
    /// Quelque chose a changé : relire. Ne dit ni quoi, ni où.
    Changed,
    /// Fin d'un suivi : l'accès n'est plus en vigueur.
    Closed(Code),
    #[cfg(feature = "host")]
    Thread(thread::Reply),
    #[cfg(feature = "host")]
    ThreadRefused(String),
}

/// Longueur d'un nom d'appareil, en scalaires Unicode : Rust et Swift comptent alors pareil.
#[cfg(feature = "host")]
const NAME_MAX: usize = 40;

/// Un nom d'appareil qui peut s'afficher. Il vient de l'appareil : ni ligne coupée, ni texte retourné, qui
/// le feraient passer pour autre chose.
#[cfg(feature = "host")]
pub(super) fn shown_name(name: &str) -> Option<&str> {
    let steers = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let fits = !name.is_empty() && name.trim() == name && name.chars().count() <= NAME_MAX;
    (fits && !name.chars().any(|c| c.is_control() || steers(c))).then_some(name)
}

/// « Toujours là » : une trame vide. Une app gelée garde sa connexion ouverte, seul son silence la trahit.
/// Un hôte plus ancien ne lit rien pendant un suivi : elle ne le gêne pas.
pub(super) fn echo(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[0; 4])?;
    to.flush()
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
