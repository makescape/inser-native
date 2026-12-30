//! Le côté appareil : l'identité de cette copie d'Inser, les hôtes qu'elle a rejoints, ses appels.
//!
//! - L'association et l'effet incertain sont écrits **avant** l'envoi : un arrêt au mauvais moment
//!   laisse une question à rapprocher, jamais un oubli ni un renvoi.
//! - Le contenu des hôtes (titres, messages, demandes) n'est **jamais** écrit. Il vit en mémoire dans
//!   [`Desk`], qui l'efface au retrait, à l'échéance ou au changement de propriétaire.
//! - Les appels bloquent : ils se font hors du fil de l'interface.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustls::{ClientConnection, StreamOwned};
use serde::{Deserialize, Serialize};

use super::super::client::{Blocked, Desk, Pending, Remote};
use super::super::live::Unserved;
use super::super::pairing::{EnrollState, Enrollment, PairCall, PairCode, PairTransport, Paired, Ticket};
use super::super::{Call, ClientKind, Code, Command, Decision, Failure, Receipt, Refusal, Reply, RequestView, Transport};
use super::code::read_ticket;
use super::first_target;
use super::host::{contract, Folder};
use super::keys::{Keys, Role};
use super::tls::{self, Purpose};
use super::tunnel::{Route, Trouble, Tunnels};
use super::wire::{self, Ask, Ready, Tell, ASK_MAX, LINK, TELL_MAX};
use super::{own_account, random_hex, Clock};
use crate::harness::private_files as files;
use crate::harness::ssh::{check_destination, program::Program};
use crate::i18n::tr;
use crate::tr_format;

const FORMAT: u32 = 1;
const FILE: &str = "device.json";
const FILE_MAX: u64 = 1024 * 1024;
const HELLO: Duration = Duration::from_secs(5);
/// Le même accueil, d'un ordinateur à l'autre.
const FAR_HELLO: Duration = Duration::from_secs(12);
/// Une décision attend la réponse du harness de l'hôte.
const ANSWER: Duration = Duration::from_secs(45);
/// Un suivi reçoit un signe au moins toutes les 30 secondes.
const SILENCE: Duration = Duration::from_secs(75);
/// Hôtes rejoints au plus.
const MAX_HOSTS: usize = 32;

/// Ce qui est gardé d'un hôte : comment le joindre, ce qui a été accordé, ce qui reste à vérifier.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Joined {
    label: String,
    /// Son socket, sur l'ordinateur où il tourne.
    socket: PathBuf,
    /// L'accès SSH vers cet ordinateur ; absent : c'est celui-ci.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<String>,
    paired: Paired,
    #[serde(default)]
    last_sync_ms: Option<i64>,
    #[serde(default)]
    uncertain: Option<Pending>,
    /// L'association est close pour cette raison.
    #[serde(default)]
    closed: Option<Code>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Book {
    format: u32,
    hosts: BTreeMap<String, Joined>,
    /// Le code d'une association dont la réponse n'est pas connue. Effacé dès qu'elle l'est.
    #[serde(default)]
    joining: Option<String>,
    /// L'accès SSH de cette association.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    joining_ssh: Option<String>,
}

impl Book {
    fn save(&self, dir: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        files::write(dir, FILE, &bytes)
    }
}

/// Pourquoi une association n'a pas eu lieu, ou n'est pas confirmée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    /// Le texte collé n'est pas un code d'association.
    NotACode,
    /// Le code de cette copie d'Inser elle-même.
    Own,
    /// Le code vient d'un autre ordinateur, et aucun accès SSH n'est donné.
    Elsewhere,
    /// L'accès SSH saisi n'est ni un alias, ni `compte@hôte`.
    Destination(String),
    /// L'autre ordinateur n'a pas été joint : rien n'a été remis.
    Ssh(Trouble),
    /// Une association précédente attend encore son reçu.
    Pending,
    Limit,
    Refused(PairCode),
    /// Rien n'est parti : l'écriture locale a échoué.
    NotSaved(String),
}

impl JoinError {
    pub fn explain(&self) -> String {
        match self {
            Self::NotACode => tr(
                "This is not a pairing code. Copy the whole code from the other copy of Inser.",
                "Ce n'est pas un code d'association. Copie le code entier depuis l'autre copie d'Inser.",
            )
            .into(),
            Self::Own => tr(
                "This code comes from this copy of Inser. Use it in another one, opened with another profile.",
                "Ce code vient de cette copie d'Inser. Utilise-le dans une autre, ouverte sur un autre profil.",
            )
            .into(),
            Self::Elsewhere => tr(
                "This code comes from another computer. Choose “Another computer” and give your SSH access to it.",
                "Ce code vient d'un autre ordinateur. Choisis « Un autre ordinateur » et indique ton accès SSH.",
            )
            .into(),
            Self::Destination(reason) => reason.clone(),
            Self::Ssh(trouble) => {
                tr_format!("{} The code was not used.", "{} Le code n'a pas servi.", trouble.explain())
            }
            Self::Pending => PairCode::Uncertain.explain().into(),
            Self::Limit => tr(
                "Too many hosts on this device. Remove one first.",
                "Trop d'hôtes sur cet appareil. Retires-en un d'abord.",
            )
            .into(),
            Self::Refused(code) => code.explain().into(),
            Self::NotSaved(reason) => tr_format!("Nothing was sent. {reason}", "Rien n'est parti. {reason}"),
        }
    }
}

/// L'accès SSH saisi peut-il servir ? À vérifier avant de prendre le code, qui ne se recopie qu'une fois.
pub fn check_ssh(destination: &str) -> Result<(), JoinError> {
    check_destination(destination.trim()).map_err(JoinError::Destination)
}

/// Cette copie d'Inser en tant qu'appareil.
pub struct Device {
    folder: Folder,
    keys: Keys,
    client: ClientKind,
    clock: Clock,
    desk: Desk,
    book: Book,
    joining: Option<(Enrollment, Address)>,
    unserved: BTreeMap<String, Unserved>,
    tunnels: Tunnels,
}

/// Où est un hôte : son socket et, sur un autre ordinateur, l'accès SSH qui y mène.
#[derive(Clone)]
struct Address {
    socket: PathBuf,
    ssh: Option<String>,
}

impl Address {
    /// Le compte sous lequel l'hôte verra cet appareil. Ici, celui de ce processus. Sur un autre
    /// ordinateur, celui qu'ouvre l'accès SSH : son numéro n'est pas le nôtre. L'hôte l'atteste lui-même et
    /// refuse tout autre que le sien.
    fn account(&self, ticket: &Ticket) -> String {
        match self.ssh {
            None => own_account(),
            Some(_) => ticket.destination.account.clone(),
        }
    }

    fn route(&self, tunnels: &Tunnels, host_id: &str) -> Route {
        match &self.ssh {
            None => Route::Here(self.socket.clone()),
            Some(destination) => tunnels.to(host_id, destination, &self.socket),
        }
    }
}

impl Joined {
    fn address(&self) -> Address {
        Address { socket: self.socket.clone(), ssh: self.ssh.clone() }
    }
}

impl Device {
    pub fn open(folder: &Folder, client: ClientKind, clock: Clock) -> Result<Self, String> {
        Self::open_with(folder, client, clock, Program::system().ok())
    }

    /// `ssh` : le programme des tuyaux vers un autre ordinateur.
    pub(super) fn open_with(folder: &Folder, client: ClientKind, clock: Clock, ssh: Option<Program>) -> Result<Self, String> {
        let keys = Keys::load_or_create(folder.dir(), Role::Device)?;
        let path = folder.dir().join(FILE);
        let book = match files::read(&path, FILE_MAX)? {
            None => Book { format: FORMAT, ..Book::default() },
            Some(bytes) => serde_json::from_slice::<Book>(&bytes).ok().filter(|b| b.format == FORMAT).ok_or_else(|| {
                tr_format!(
                    "Unreadable list of hosts: {}. The file was left as it is.",
                    "Liste des hôtes illisible : {}. Le fichier est resté tel quel.",
                    path.display()
                )
            })?,
        };
        let account = own_account();
        let mut desk = Desk::new(keys.id(), &account, client).with_run(&random_hex(8)?);
        for (id, host) in &book.hosts {
            desk.known_as(id, host.ssh.is_some().then_some(host.paired.account.as_str()));
            desk.restore(id, &host.label, host.last_sync_ms, host.uncertain.clone(), host.closed);
        }
        let joining = book.joining.as_deref().and_then(read_ticket).map(|(ticket, socket)| {
            let address = Address { socket, ssh: book.joining_ssh.clone() };
            let account = address.account(&ticket);
            (Enrollment::resumed_uncertain(ticket, keys.id(), &account, client), address)
        });
        let tunnels = Tunnels::new(folder.dir(), ssh);
        // Rien ne s'ouvre ici : un tuyau connu attend son premier appel.
        for (id, host) in book.hosts.iter().filter(|(_, h)| h.closed.is_none()) {
            host.address().route(&tunnels, id);
        }
        Ok(Self { folder: folder.clone(), keys, client, clock, desk, book, joining, unserved: BTreeMap::new(), tunnels })
    }

    /// Les tuyaux vers d'autres ordinateurs, à ouvrir ou à fermer sans tenir l'appareil.
    pub fn tunnels(&self) -> Tunnels {
        self.tunnels.clone()
    }

    /// L'accès SSH par lequel cet hôte est joint ; `None` : il est sur cet ordinateur.
    pub fn ssh(&self, host_id: &str) -> Option<&str> {
        self.book.hosts.get(host_id)?.ssh.as_deref()
    }

    /// Pourquoi l'autre ordinateur n'a pas été joint, à la dernière tentative.
    pub fn trouble(&self, host_id: &str) -> Option<Trouble> {
        self.tunnels.trouble(host_id)
    }

    pub fn id(&self) -> &str {
        self.keys.id()
    }

    pub fn remotes(&self) -> impl Iterator<Item = &Remote> {
        self.desk.remotes()
    }

    pub fn remote(&self, host_id: &str) -> Option<&Remote> {
        self.desk.remote(host_id)
    }

    /// Pourquoi l'hôte joint ne sert rien, à la dernière lecture.
    pub fn unserved(&self, host_id: &str) -> Option<Unserved> {
        self.unserved.get(host_id).copied()
    }

    /// Une association attend son reçu ; le libellé de l'hôte visé.
    pub fn joining(&self) -> Option<&str> {
        self.joining.as_ref().map(|(e, _)| e.ticket().label.as_str())
    }

    fn save(&self) -> Result<(), String> {
        self.book.save(self.folder.dir())
    }

    // ---------- association ----------

    /// Rejoint l'hôte d'un code collé, sur cet ordinateur. Une réponse perdue laisse l'association à
    /// rapprocher.
    pub fn join(&mut self, text: &str) -> Result<Paired, JoinError> {
        self.join_at(text, None)
    }

    /// Rejoint l'hôte d'un code collé, sur l'ordinateur que l'accès SSH `destination` désigne.
    pub fn join_over_ssh(&mut self, text: &str, destination: &str) -> Result<Paired, JoinError> {
        check_ssh(destination)?;
        self.join_at(text, Some(destination.trim().to_owned()))
    }

    fn join_at(&mut self, text: &str, ssh: Option<String>) -> Result<Paired, JoinError> {
        if self.joining.is_some() {
            return Err(JoinError::Pending);
        }
        let (ticket, socket) = read_ticket(text).ok_or(JoinError::NotACode)?;
        let host_id = ticket.destination.host_id.clone();
        // Deux ordinateurs peuvent ranger leur profil au même chemin : seule la clé dit qui est qui.
        if Keys::known_id(self.folder.dir(), Role::Host).as_deref() == Some(host_id.as_str()) {
            return Err(JoinError::Own);
        }
        let folder = socket.parent();
        if ssh.is_none() && (folder == Some(self.folder.dir()) || !folder.is_some_and(Path::is_dir)) {
            return Err(JoinError::Elsewhere);
        }
        let known = self.book.hosts.contains_key(&ticket.destination.host_id);
        if !known && self.book.hosts.len() >= MAX_HOSTS {
            return Err(JoinError::Limit);
        }
        let address = Address { socket, ssh: ssh.clone() };
        let account = address.account(&ticket);
        let mut enrollment = Enrollment::new(ticket, self.keys.id(), &account, self.client);
        (self.book.joining, self.book.joining_ssh) = (Some(text.to_owned()), ssh);
        if let Err(reason) = self.save() {
            (self.book.joining, self.book.joining_ssh) = (None, None);
            return Err(JoinError::NotSaved(reason));
        }
        let route = address.route(&self.tunnels, &host_id);
        let joined = enrollment.claim(&mut PairLine { keys: &self.keys, client: self.client, route: &route });
        self.joined(enrollment, address, joined)
    }

    /// Relit le reçu d'une association dont la réponse a été perdue. Ne réclame rien.
    pub fn resume_join(&mut self) -> Option<Result<Paired, JoinError>> {
        let (mut enrollment, address) = self.joining.take()?;
        let route = address.route(&self.tunnels, &enrollment.ticket().destination.host_id);
        let joined = enrollment.reconcile(&mut PairLine { keys: &self.keys, client: self.client, route: &route });
        Some(self.joined(enrollment, address, joined))
    }

    fn joined(&mut self, enrollment: Enrollment, address: Address, joined: Result<Paired, PairCode>) -> Result<Paired, JoinError> {
        match joined {
            Ok(paired) => {
                self.desk.known_as(&paired.host_id, address.ssh.is_some().then_some(paired.account.as_str()));
                enrollment.attach(&mut self.desk);
                let host = Joined {
                    label: enrollment.ticket().label.clone(),
                    socket: address.socket.clone(),
                    ssh: address.ssh.clone(),
                    paired: paired.clone(),
                    last_sync_ms: None,
                    // Un effet incertain d'une association précédente n'est jamais levé par la nouvelle.
                    uncertain: self.desk.remote(&paired.host_id).and_then(|r| r.uncertain().cloned()),
                    closed: None,
                };
                self.book.hosts.insert(paired.host_id.clone(), host);
                self.reopen(&paired.host_id);
                let code = (self.book.joining.take(), self.book.joining_ssh.take());
                if let Err(reason) = self.save() {
                    // L'hôte a associé cet appareil, ici rien n'est gardé : le reçu se relira.
                    (self.book.joining, self.book.joining_ssh) = code;
                    self.joining = Some((enrollment, address));
                    return Err(JoinError::NotSaved(reason));
                }
                Ok(paired)
            }
            Err(code) => {
                let open = enrollment.state() == EnrollState::Uncertain;
                let host_id = enrollment.ticket().destination.host_id.clone();
                let trouble = self.tunnels.trouble(&host_id).filter(|_| code == PairCode::HostOffline);
                if open {
                    self.joining = Some((enrollment, address));
                } else {
                    // Refus ou rien de remis : le secret n'a plus à rester ici.
                    (self.book.joining, self.book.joining_ssh) = (None, None);
                    self.reopen(&host_id);
                    self.save().map_err(JoinError::NotSaved)?;
                }
                Err(trouble.map_or(JoinError::Refused(code), JoinError::Ssh))
            }
        }
    }

    /// Ne garde que le tuyau d'un hôte associé, tel qu'il est écrit.
    fn reopen(&self, host_id: &str) {
        match self.book.hosts.get(host_id).filter(|h| h.closed.is_none() && h.ssh.is_some()) {
            Some(host) => drop(host.address().route(&self.tunnels, host_id)),
            None => self.tunnels.close(host_id),
        }
    }

    /// Oublie un hôte sur cet appareil. Son propriétaire le voit encore jusqu'à ce qu'il le retire.
    pub fn forget(&mut self, host_id: &str) -> Result<bool, String> {
        let known = self.desk.detach(host_id);
        self.unserved.remove(host_id);
        self.book.hosts.remove(host_id);
        self.tunnels.close(host_id);
        self.save().map(|()| known)
    }

    // ---------- lectures et décision ----------

    fn with<T>(&mut self, host_id: &str, f: impl FnOnce(&mut Desk, &mut CallLine<'_>, i64) -> T) -> (T, bool) {
        let now = (self.clock)();
        let mut line = CallLine {
            keys: &self.keys,
            client: self.client,
            dir: self.folder.dir(),
            tunnels: &self.tunnels,
            book: &mut self.book,
            lost: false,
            unserved: None,
        };
        let done = f(&mut self.desk, &mut line, now);
        let CallLine { lost, unserved, .. } = line;
        match unserved.flatten() {
            Some(reason) => self.unserved.insert(host_id.to_owned(), reason),
            None => self.unserved.remove(host_id),
        };
        self.keep(host_id);
        (done, lost)
    }

    /// Écrit ce qui doit survivre : l'effet incertain, la fin d'une association, la date.
    fn keep(&mut self, host_id: &str) {
        let (Some(remote), Some(kept)) = (self.desk.remote(host_id), self.book.hosts.get_mut(host_id)) else { return };
        let closed = remote.state().closed().then(|| remote.last_code().unwrap_or(Code::NotPaired));
        if closed.is_some() {
            self.tunnels.close(host_id);
        }
        let next = (remote.last_sync_ms(), remote.uncertain().cloned(), closed);
        let renamed = kept.label != remote.label();
        if !renamed && (&kept.last_sync_ms, &kept.uncertain, &kept.closed) == (&next.0, &next.1, &next.2) {
            return;
        }
        kept.label = remote.label().to_owned();
        let only_date = !renamed && (&kept.uncertain, &kept.closed) == (&next.1, &next.2);
        (kept.last_sync_ms, kept.uncertain, kept.closed) = next;
        // Une date perdue se relira ; le reste a déjà été écrit avant l'envoi, ou le sera au prochain
        // passage puisque l'état en mémoire le garde.
        if self.save().is_err() && !only_date {
            kept_failed(&mut self.book, host_id);
        }
    }

    /// Relit l'hôte et les fils demandés.
    pub fn sync(&mut self, host_id: &str, sessions: &[&str]) -> Result<(), Code> {
        let mut result = Err(Code::HostOffline);
        for _ in 0..2 {
            let (done, lost) = self.with(host_id, |desk, line, now| desk.sync(line, host_id, sessions, now));
            result = done;
            // Coupé au milieu d'une lecture : c'est peut-être un retrait. Une lecture se refait sans
            // risque, et l'hôte dit alors pourquoi.
            if !(lost && result == Err(Code::HostOffline)) {
                break;
            }
        }
        result?;
        // Les droits relus ne dépassent jamais le reçu de l'association.
        let wider = match (self.desk.remote(host_id).and_then(Remote::welcome), self.book.hosts.get(host_id)) {
            (Some(welcome), Some(joined)) => joined.paired.covers(welcome).is_err(),
            _ => false,
        };
        if wider {
            let code = self.desk.refused(host_id, Code::NotPaired);
            self.keep(host_id);
            return Err(code);
        }
        Ok(())
    }

    /// Relit une demande avant de la montrer.
    pub fn request(&mut self, host_id: &str, request: &str) -> Result<RequestView, Blocked> {
        let target = self.desk.remote(host_id).and_then(Remote::welcome).map(|w| {
            (super::super::Target { host_id: host_id.into(), owner_generation: w.owner_generation, grant_version: w.grant_version }, w.account.clone())
        });
        let Some((target, account)) = target else { return Err(Blocked::Refused(Code::NotPaired)) };
        let call = Call {
            contract: contract(),
            device: self.keys.id().into(),
            account,
            client: self.client,
            target,
            command: Command::Request { request: request.into() },
        };
        let (answer, _) = self.with(host_id, |desk, line, _| match line.call(&call) {
            Ok(Ok(Reply::Request(view))) if view.host_id == host_id && view.request_id == request => Ok(view),
            Ok(Ok(_)) => Err(desk.refused(host_id, Code::WrongHost)),
            Ok(Err(refusal)) => Err(desk.refused(host_id, refusal.code)),
            Err(_) => Err(Code::HostOffline),
        });
        answer.map_err(Blocked::Refused)
    }

    /// Répond une fois, à la révision affichée.
    pub fn decide(&mut self, host_id: &str, view: &RequestView, decision: Decision) -> Result<Receipt, Blocked> {
        self.with(host_id, |desk, line, now| {
            desk.decide(line, host_id, &view.session_id, &view.request_id, view.revision, decision, now)
        })
        .0
    }

    /// Envoie un message à la session `session`, à la suite de ce qui est montré ici : si le fil de
    /// l'hôte a bougé depuis, rien ne part.
    pub fn send(&mut self, host_id: &str, session: &str, text: &str) -> Result<Receipt, Blocked> {
        self.with(host_id, |desk, line, now| desk.send(line, host_id, session, text, now)).0
    }

    /// Relit le reçu d'une décision ou d'un message incertain. Rien n'est renvoyé.
    pub fn reconcile(&mut self, host_id: &str) -> Option<Result<Receipt, Blocked>> {
        self.with(host_id, |desk, line, _| desk.reconcile(line, host_id)).0
    }

    /// L'utilisateur a vérifié lui-même sur l'hôte ce qu'est devenu l'effet incertain.
    pub fn verified(&mut self, host_id: &str) -> bool {
        let lifted = self.desk.verified(host_id).is_some();
        self.keep(host_id);
        lifted
    }

    /// De quoi suivre un hôte sur un autre fil d'exécution, jusqu'à ce que `stop` l'arrête.
    pub fn watcher(&self, host_id: &str, stop: Stop) -> Option<Watcher> {
        let joined = self.book.hosts.get(host_id).filter(|h| h.closed.is_none())?;
        Some(Watcher {
            keys: self.keys.clone(),
            client: self.client,
            host_id: host_id.into(),
            route: joined.address().route(&self.tunnels, host_id),
            stop,
        })
    }
}

/// L'écriture d'un état a échoué : la prochaine tentative ne doit pas la croire faite.
fn kept_failed(book: &mut Book, host_id: &str) {
    if let Some(kept) = book.hosts.get_mut(host_id) {
        kept.last_sync_ms = None;
    }
}

// ---------- ligne ----------

pub(super) struct Connected {
    pub(super) tls: StreamOwned<ClientConnection, UnixStream>,
    pub(super) ready: Ready,
}

/// Joint l'hôte et attend qu'il parle. Tout échec ici certifie que rien n'a été remis.
pub(super) fn connect(keys: &Keys, route: &Route, host_id: &str, purpose: Purpose) -> io::Result<Connected> {
    let socket = route.open()?;
    let connected = greet(keys, &socket, route.far(), host_id, purpose);
    route.told(connected.is_ok());
    connected
}

fn greet(keys: &Keys, socket: &Path, far: bool, host_id: &str, purpose: Purpose) -> io::Result<Connected> {
    // Un code collé peut nommer n'importe quel chemin : seul un socket privé de cet utilisateur convient.
    let meta = std::fs::symlink_metadata(socket)?;
    let folder = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if !meta.file_type().is_socket() || meta.uid() != files::euid() || files::check_dir(folder).is_err() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // `ssh` nomme son socket un instant avant d'y écouter.
    let mut tries = 0;
    let raw = loop {
        match UnixStream::connect(socket) {
            Err(e) if far && e.kind() == io::ErrorKind::ConnectionRefused && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            opened => break opened?,
        }
    };
    let patience = if far { FAR_HELLO } else { HELLO };
    raw.set_read_timeout(Some(patience))?;
    raw.set_write_timeout(Some(patience))?;
    let config = tls::client(keys, host_id, purpose).map_err(io::Error::other)?;
    let connection = ClientConnection::new(config, tls::unused_name()).map_err(io::Error::other)?;
    let mut tls = StreamOwned::new(connection, raw);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    let ready: Ready = wire::receive(&mut tls, TELL_MAX)?;
    Ok(Connected { tls, ready })
}

/// Une demande, une réponse. `Unreachable` avant l'envoi, `Lost` dès qu'un octet a pu partir.
pub(super) fn exchange(
    keys: &Keys,
    route: &Route,
    host_id: &str,
    purpose: Purpose,
    ask: &Ask,
) -> Result<(Ready, Result<Tell, Failure>), Failure> {
    let frame = wire::encode(ask, ASK_MAX).map_err(|_| Failure::Unreachable)?;
    let Connected { mut tls, ready } = connect(keys, route, host_id, purpose).map_err(|_| Failure::Unreachable)?;
    if ready.link != LINK {
        return Ok((ready, Err(Failure::Unreachable)));
    }
    let sent = tls
        .sock
        .set_read_timeout(Some(ANSWER))
        .and_then(|()| io::Write::write_all(&mut tls, &frame))
        .and_then(|()| io::Write::flush(&mut tls))
        .and_then(|()| wire::receive::<Tell>(&mut tls, TELL_MAX));
    Ok((ready, sent.map_err(|_| Failure::Lost)))
}

struct PairLine<'a> {
    keys: &'a Keys,
    client: ClientKind,
    route: &'a Route,
}

impl PairTransport for PairLine<'_> {
    fn pair(&mut self, call: &PairCall) -> Result<Result<Paired, PairCode>, Failure> {
        let ask = Ask::Pair {
            contract: call.contract.clone(),
            invitation: call.invitation.clone(),
            secret: call.secret.expose().to_owned(),
            destination: call.destination.clone(),
            scope: call.scope.clone(),
            gesture: call.gesture,
        };
        let purpose = Purpose::Attach(self.client);
        let (ready, told) = exchange(self.keys, self.route, &call.destination.host_id, purpose, &ask)?;
        if ready.link != LINK {
            return Ok(Err(PairCode::ContractIncompatible));
        }
        Ok(match told? {
            Tell::Paired(paired) => Ok(paired),
            Tell::PairRefused(code) => Err(code),
            _ => Err(PairCode::Unknown),
        })
    }
}

struct CallLine<'a> {
    keys: &'a Keys,
    client: ClientKind,
    dir: &'a Path,
    tunnels: &'a Tunnels,
    book: &'a mut Book,
    /// Un appel a été remis sans que sa réponse arrive.
    lost: bool,
    /// Ce qu'a dit l'hôte à la dernière connexion ; `None` : jamais joint.
    unserved: Option<Option<Unserved>>,
}

impl Transport for CallLine<'_> {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        let host_id = &call.target.host_id;
        let route = self.book.hosts.get(host_id).map(|h| h.address().route(self.tunnels, host_id)).ok_or(Failure::Unreachable)?;
        // Ni appareil, ni compte, ni type de client dans la demande : l'hôte les tire de la connexion.
        let ask = Ask::Call { contract: call.contract.clone(), target: call.target.clone(), command: call.command.clone() };
        let (ready, told) = exchange(self.keys, &route, host_id, Purpose::Attach(self.client), &ask)?;
        if ready.link != LINK {
            return Ok(Err(Refusal::new(Code::ContractIncompatible)));
        }
        self.unserved = Some(ready.unserved);
        self.lost |= told.is_err();
        Ok(match told? {
            Tell::Reply(reply) => Ok(*reply),
            Tell::Refused(refusal) => Err(refusal),
            _ => Err(Refusal::new(Code::Unknown)),
        })
    }

    fn before_write(&mut self, host_id: &str, pending: &Pending) -> Result<(), Failure> {
        let joined = self.book.hosts.get_mut(host_id).ok_or(Failure::Unreachable)?;
        joined.uncertain = Some(pending.clone());
        self.book.save(self.dir).map_err(|_| {
            if let Some(joined) = self.book.hosts.get_mut(host_id) {
                joined.uncertain = None;
            }
            Failure::Unreachable
        })
    }
}

// ---------- suivi ----------

/// Ce qu'un suivi rapporte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Relire l'hôte.
    Changed,
    /// L'hôte a fermé ce suivi : relire pour savoir ce qui reste.
    Closed(Code),
    /// La ligne est tombée, ou l'hôte n'était pas joignable.
    Gone,
}

/// Arrête un suivi depuis un autre fil.
#[derive(Clone, Default)]
pub struct Stop(Arc<(AtomicBool, Mutex<Option<UnixStream>>)>);

impl Stop {
    pub fn stop(&self) {
        self.0 .0.store(true, Ordering::SeqCst);
        if let Some(raw) = self.0 .1.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = raw.shutdown(std::net::Shutdown::Both);
        }
    }

    fn stopped(&self) -> bool {
        self.0 .0.load(Ordering::SeqCst)
    }
}

/// Un suivi prêt à tourner sur son propre fil d'exécution.
pub struct Watcher {
    keys: Keys,
    client: ClientKind,
    host_id: String,
    route: Route,
    stop: Stop,
}

impl Watcher {
    /// Suit l'hôte jusqu'à la fin de la ligne, et rend la dernière raison.
    pub fn run(self, mut on: impl FnMut(Signal)) -> Signal {
        let end = self.follow(&mut on).unwrap_or(Signal::Gone);
        if !self.stop.stopped() {
            on(end);
        }
        end
    }

    fn follow(&self, on: &mut impl FnMut(Signal)) -> io::Result<Signal> {
        let Connected { mut tls, ready } = connect(&self.keys, &self.route, &self.host_id, Purpose::Attach(self.client))?;
        if ready.link != LINK {
            return Ok(Signal::Closed(Code::ContractIncompatible));
        }
        *self.stop.0 .1.lock().unwrap_or_else(PoisonError::into_inner) = Some(tls.sock.try_clone()?);
        let ask = Ask::Watch { contract: contract(), target: first_target(&self.host_id), name: None };
        wire::send(&mut tls, &ask, ASK_MAX)?;
        tls.sock.set_read_timeout(Some(SILENCE))?;
        while !self.stop.stopped() {
            match wire::receive::<Tell>(&mut tls, TELL_MAX)? {
                Tell::Changed => {
                    wire::echo(&mut tls)?;
                    on(Signal::Changed);
                }
                Tell::Closed(code) => return Ok(Signal::Closed(code)),
                Tell::Refused(refusal) => return Ok(Signal::Closed(refusal.code)),
                _ => return Ok(Signal::Gone),
            }
        }
        Ok(Signal::Gone)
    }
}
