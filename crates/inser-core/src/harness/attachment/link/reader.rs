//! Le lecteur d'un fil partagé : une autre copie d'Inser, sans association.
//!
//! Une lecture utilise une clé jetable et le secret du lien. Le lecteur n'écrit rien : une page est relue
//! auprès de l'hôte, qui recontrôle le lien à chaque fois.

use super::super::Failure;
use super::code::ThreadLink;
use super::device::exchange;
use super::keys::{Keys, Role};
use super::tls::Purpose;
use super::tunnel::Route;
use super::wire::{Ask, Tell, LINK};
use crate::harness::guest::thread::{self, refusal_of, Cover, Page, Reply};
use crate::harness::guest::Refusal;
use crate::i18n::tr;

/// Pourquoi une lecture n'a rien rendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Refused(Refusal),
    /// L'accès de l'hôte est fermé, ou son Inser ne tourne plus.
    Unreachable,
    /// La lecture a été coupée avant la fin : rien d'incomplet n'est montré.
    Cut,
}

impl ReadError {
    pub fn explain(self) -> String {
        match self {
            Self::Refused(refusal) => refusal.to_string(),
            Self::Unreachable => tr(
                "The copy of Inser that shared this thread is not answering. It must be open, with access open.",
                "La copie d'Inser qui a partagé ce fil ne répond pas. Elle doit être ouverte, avec l'accès ouvert.",
            )
            .into(),
            Self::Cut => tr(
                "Reading was cut before the end. The link may have been revoked. Nothing partial is shown.",
                "La lecture a été coupée avant la fin. Le lien a peut-être été révoqué. Rien d'incomplet n'est montré.",
            )
            .into(),
        }
    }
}

/// Un lecteur : une clé jetable, en mémoire, propre à cette copie d'Inser en cours d'exécution. Elle ne
/// donne aucun droit : elle évite de compter chaque relecture comme un nouveau lecteur.
#[derive(Clone)]
pub struct Reader(Keys);

impl Reader {
    pub fn new() -> Result<Self, ReadError> {
        Keys::ephemeral(Role::Device).map(Self).map_err(|_| ReadError::Unreachable)
    }

    /// Toute demande d'un lecteur, y compris hors du lien : l'hôte décide.
    pub fn ask(&self, link: &ThreadLink, want: thread::Ask) -> Result<Reply, ReadError> {
        let ask = Ask::Thread {
            contract: thread::CONTRACT.into(),
            share: link.share.clone(),
            token: link.token.clone(),
            want,
        };
        // Un fil partagé reste sur cet ordinateur : aucun lien ne passe par SSH.
        let route = Route::Here(link.socket.clone());
        let (ready, told) =
            exchange(&self.0, &route, &link.host_id, Purpose::Thread, &ask).map_err(|_| ReadError::Unreachable)?;
        if ready.link != LINK {
            return Err(ReadError::Refused(Refusal::Invalid));
        }
        match told {
            Ok(Tell::Thread(reply)) => Ok(reply),
            Ok(Tell::ThreadRefused(code)) => Err(ReadError::Refused(refusal_of(&code))),
            Ok(_) => Err(ReadError::Refused(Refusal::Unavailable)),
            Err(Failure::Lost) => Err(ReadError::Cut),
            Err(_) => Err(ReadError::Unreachable),
        }
    }

    pub fn open(&self, link: &ThreadLink) -> Result<Cover, ReadError> {
        match self.ask(link, thread::Ask::Open)? {
            Reply::Cover(cover) => Ok(cover),
            Reply::Page(_) => Err(ReadError::Refused(Refusal::Unavailable)),
        }
    }

    pub fn page(&self, link: &ThreadLink, index: u32) -> Result<Page, ReadError> {
        match self.ask(link, thread::Ask::Page { index })? {
            Reply::Page(page) if page.index == index => Ok(page),
            _ => Err(ReadError::Refused(Refusal::Unavailable)),
        }
    }
}
