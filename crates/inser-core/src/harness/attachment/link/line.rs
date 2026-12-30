//! La ligne d'un téléphone vers un hôte de cette machine : une connexion, une demande, une réponse.
//!
//! Chaque échange se termine par une des trois issues de [`Told`]. La frontière est unique : tant qu'aucun
//! octet de la demande n'a pu partir, c'est [`Told::NotSent`] ; ensuite, sans réponse lisible, c'est
//! [`Told::MaybeSent`]. Rien n'est renvoyé, rien n'est écrit sur le disque.

use std::io;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustls::{CertificateError, ClientConnection, StreamOwned};
use serde::Serialize;

use super::code::Endpoint;
use super::keys::Keys;
use super::socket::Socket;
use super::tls::{self, Purpose};
use super::wire::{self, Ask, Ready, Tell, ASK_MAX, LINK, TELL_MAX};
use super::super::ClientKind;

/// Un suivi reçoit un signe au moins toutes les 30 secondes.
const SILENCE: Duration = Duration::from_secs(75);

/// Pourquoi une demande n'est pas partie, ou n'a pas de réponse sûre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Personne ne répond à cette adresse.
    Unreachable,
    /// L'adresse n'est pas celle de cette machine : cette version n'en joint pas d'autre.
    NotLocal,
    /// Un autre programme, ou un autre Mac, répond à cette adresse.
    OtherKey,
    /// L'hôte parle une autre version de la ligne.
    Incompatible,
    /// La demande est trop longue.
    TooLarge,
    Cancelled,
    Deadline,
    /// La ligne est tombée après l'envoi.
    Lost,
    /// Une réponse est venue, mais elle ne se lit pas ou ne correspond pas à la demande.
    Unreadable,
    /// L'hôte ne connaît pas l'issue non plus.
    Unknown,
}

pub enum Told {
    Answer(Ready, Box<Tell>),
    NotSent(Why),
    MaybeSent(Why),
}

#[derive(Default)]
struct Held {
    cancelled: AtomicBool,
    socket: Mutex<Option<Socket>>,
}

/// Annule un échange depuis un autre fil, même avant qu'il commence.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Held>);

impl Cancel {
    fn slot(&self) -> MutexGuard<'_, Option<Socket>> {
        self.0.socket.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(socket) = self.slot().take() {
            socket.shutdown();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Confie la ligne à l'annulation. `false` : elle est déjà demandée.
    fn hold(&self, socket: Socket) -> bool {
        let mut slot = self.slot();
        if self.cancelled() {
            socket.shutdown();
            return false;
        }
        *slot = Some(socket);
        true
    }

    fn release(&self) {
        self.slot().take();
    }
}

type Tls = StreamOwned<ClientConnection, Socket>;

fn left(until: Instant) -> Option<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

fn why(e: &io::Error, cancel: &Cancel, until: Instant, otherwise: Why) -> Why {
    if cancel.cancelled() {
        return Why::Cancelled;
    }
    let refused = e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match refused {
        Some(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)) => Why::OtherKey,
        _ if left(until).is_none() => Why::Deadline,
        _ => otherwise,
    }
}

/// Joint l'hôte et attend qu'il parle. Tout échec ici certifie que rien n'a été remis.
fn greet(keys: &Keys, to: &Endpoint, host_id: &str, client: ClientKind, until: Instant, cancel: &Cancel) -> Result<(Tls, Ready), Why> {
    let address = to.address().ok_or(Why::NotLocal)?;
    if cancel.cancelled() {
        return Err(Why::Cancelled);
    }
    let limit = left(until).ok_or(Why::Deadline)?;
    let raw = TcpStream::connect_timeout(&address, limit).map_err(|e| why(&e, cancel, until, Why::Unreachable))?;
    let _ = raw.set_nodelay(true);
    let mut socket = Socket::from(raw);
    socket.by(Some(until));
    let held = socket.try_clone().map_err(|_| Why::Unreachable)?;
    if !cancel.hold(held) {
        return Err(Why::Cancelled);
    }
    let greeted = (|| {
        let config = tls::client(keys, host_id, Purpose::Attach(client)).map_err(io::Error::other)?;
        let connection = ClientConnection::new(config, tls::unused_name()).map_err(io::Error::other)?;
        let mut tls = StreamOwned::new(connection, socket);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock)?;
        }
        let ready: Ready = wire::receive(&mut tls, TELL_MAX)?;
        Ok::<_, io::Error>((tls, ready))
    })();
    greeted.map_err(|e| {
        cancel.release();
        why(&e, cancel, until, Why::Unreachable)
    })
}

/// Une demande, une réponse, en un seul délai. Au retour, la ligne est fermée : plus rien ne part.
pub fn exchange(keys: &Keys, to: &Endpoint, host_id: &str, client: ClientKind, ask: &Ask, until: Instant, cancel: &Cancel) -> Told {
    let Ok(frame) = wire::encode(ask, ASK_MAX) else { return Told::NotSent(Why::TooLarge) };
    let (mut tls, ready) = match greet(keys, to, host_id, client, until, cancel) {
        Ok(line) => line,
        Err(why) => return Told::NotSent(why),
    };
    if ready.link != LINK {
        cancel.release();
        return Told::NotSent(Why::Incompatible);
    }
    if cancel.cancelled() {
        return Told::NotSent(Why::Cancelled);
    }
    let told = io::Write::write_all(&mut tls, &frame)
        .and_then(|()| io::Write::flush(&mut tls))
        .and_then(|()| wire::receive::<Tell>(&mut tls, TELL_MAX));
    tls.sock.shutdown();
    cancel.release();
    match told {
        Ok(told) => Told::Answer(ready, Box::new(told)),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Told::MaybeSent(Why::Unreadable),
        Err(e) => Told::MaybeSent(why(&e, cancel, until, Why::Lost)),
    }
}

/// Ce qu'un suivi rapporte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "signal", content = "code", rename_all = "snake_case")]
pub enum Signal {
    /// Relire l'hôte.
    Changed,
    /// L'hôte a fermé ce suivi : relire pour savoir ce qui reste.
    Closed(super::super::Code),
    /// La ligne est tombée, ou l'hôte n'était pas joignable.
    Gone(Why),
}

/// Un suivi à ouvrir : chez qui, et sous quel nom s'y montrer.
pub struct Follow<'a> {
    pub to: &'a Endpoint,
    pub host_id: &'a str,
    pub client: ClientKind,
    pub name: Option<&'a str>,
}

/// Suit l'hôte jusqu'à la fin de la ligne. `on` reçoit chaque signe ; le dernier est rendu.
pub fn watch(keys: &Keys, asked: &Follow, greeting: Duration, cancel: &Cancel, mut on: impl FnMut(Signal)) -> Signal {
    let until = Instant::now() + greeting;
    let (mut tls, ready) = match greet(keys, asked.to, asked.host_id, asked.client, until, cancel) {
        Ok(line) => line,
        Err(why) => return Signal::Gone(why),
    };
    let end = |why| Signal::Gone(if cancel.cancelled() { Why::Cancelled } else { why });
    let followed = if ready.link == LINK {
        follow(&mut tls, asked, cancel, &mut on).unwrap_or_else(|_| end(Why::Lost))
    } else {
        end(Why::Incompatible)
    };
    tls.sock.shutdown();
    cancel.release();
    followed
}

fn follow(tls: &mut Tls, asked: &Follow, cancel: &Cancel, on: &mut impl FnMut(Signal)) -> io::Result<Signal> {
    let target = super::first_target(asked.host_id);
    let ask = Ask::Watch { contract: super::super::CONTRACT.into(), target, name: asked.name.map(str::to_owned) };
    wire::send(tls, &ask, ASK_MAX)?;
    while !cancel.cancelled() {
        tls.sock.by(Some(Instant::now() + SILENCE));
        match wire::receive::<Tell>(tls, TELL_MAX)? {
            Tell::Changed => {
                wire::echo(tls)?;
                on(Signal::Changed);
            }
            Tell::Closed(code) => return Ok(Signal::Closed(code)),
            Tell::Refused(refusal) => return Ok(Signal::Closed(refusal.code)),
            _ => return Ok(Signal::Gone(Why::Unreadable)),
        }
    }
    Ok(Signal::Gone(Why::Cancelled))
}
