//! Le côté hôte : ce qui écoute, ce qui est gardé, ce qui est coupé.
//!
//! - Tout ce qui donne ou retire un droit est écrit **avant** d'être annoncé ([`Inner::commit`]). Si
//!   l'écriture échoue, un accord est annulé ; un retrait reste appliqué et le dit.
//! - Une décision ou un message est écrit avant d'être tenté. Sans réponse du harness, il reste
//!   **incertain**, y compris après un redémarrage, jusqu'à une preuve ou au choix du propriétaire.
//!   Le texte d'un message n'est jamais écrit.
//! - Le harness est lu hors de tout verrou, et jamais pour une session hors des droits de l'appareil.
//! - Une connexion porte une seule demande. Un retrait ferme les connexions ouvertes de l'appareil,
//!   même au milieu d'une réponse.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::super::alert::AlertBook;
use super::super::live::{Act, Board, Effect, Order, Post, Projector, Source, Unserved};
use super::super::pairing::{InvitationView, Offer, PairCall, PairCode, RightsChange, Scope, Secret};
use super::super::saved::{SavedAuthority, MAX_DEVICES};
use super::super::{
    Authority, Call, ClientKind, Code, Command, DeviceState, DeviceView, Operation, Refusal, Reply, Target, CONTRACT,
};
use super::code::{ticket_code, ThreadLink};
use super::keys::{id_of, Keys, Role};
use super::tls::{self, Purpose};
use super::wire::{self, Ask, Ready, Tell, ASK_MAX, CHUNK, LINK, TELL_MAX};
use super::{account, own_account, random, random_hex, Clock, SOCKET, SOCKET_MAX};
use crate::file_lock::Locked;
use crate::harness::guest::thread::{self, ThreadStore};
use crate::harness::guest::Refusal as ThreadRefusal;
use crate::harness::mobile::ProjectSource;
use crate::harness::private_files as files;
use crate::i18n::tr;
use crate::tr_format;

const FORMAT: u32 = 1;
const FILE: &str = "host.json";
const FILE_MAX: u64 = 8 * 1024 * 1024;
const THREADS: &str = "threads";
/// Délai d'un pair pour se présenter puis pour envoyer sa demande.
const HELLO: Duration = Duration::from_secs(5);
/// Délai d'un morceau de réponse ; un lecteur plus lent est détaché.
const SEND: Duration = Duration::from_secs(10);
/// Connexions servies en même temps ; au-delà, la suivante est fermée sans avoir rien remis.
const MAX_PEERS: usize = 32;
/// Un suivi silencieux relit les droits à ce rythme.
const TICK: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(30);
/// Le temps laissé à un suivi pour annoncer sa fin avant la fermeture du socket.
const GOODBYE: Duration = Duration::from_millis(300);
/// « Dernière synchronisation » s'écrit au plus à ce rythme.
const SEEN_MS: i64 = 30_000;

/// Le dossier privé d'un profil, tenu par ce seul processus.
#[derive(Clone)]
pub struct Folder {
    dir: PathBuf,
    _held: Arc<Locked>,
}

impl Folder {
    /// Crée ou reprend `<profil>/nearby`. Refusé si une autre fenêtre le tient.
    pub fn open(profile: &Path) -> Result<Self, String> {
        let dir = files::private_dir(&profile.join(super::FOLDER))?;
        let held = files::lock(&dir, "lock")?.ok_or_else(files::held_elsewhere)?;
        Ok(Self { dir, _held: Arc::new(held) })
    }

    /// Ce profil a-t-il déjà servi ? Sans rien créer.
    pub fn exists(profile: &Path) -> bool {
        profile.join(super::FOLDER).is_dir()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostFile {
    format: u32,
    host_id: String,
    profile: String,
    open: bool,
    authority: SavedAuthority,
    /// Décisions et messages tentés dont l'issue n'est pas connue.
    #[serde(default)]
    inflight: Vec<Act>,
    #[serde(default)]
    alerts: AlertBook,
}

type Key = (String, String);

struct State {
    authority: Authority,
    projector: Projector,
    alerts: AlertBook,
    inflight: BTreeMap<Key, Act>,
    /// Ceux que ce processus est en train de tenter : leur issue va arriver.
    trying: BTreeSet<Key>,
    open: bool,
    unserved: Option<Unserved>,
    saved_at_ms: i64,
    /// Le dernier échec d'écriture, montré au propriétaire.
    fault: Option<String>,
}

/// Une connexion ouverte.
struct Peer {
    who: Mutex<Who>,
    raw: UnixStream,
    cut: AtomicBool,
}

#[derive(Clone, PartialEq, Eq)]
enum Who {
    Device(String),
    /// Un lecteur dont le lien n'est pas encore connu.
    Reader,
    Share(String),
}

struct Listening {
    stop: Arc<AtomicBool>,
    path: PathBuf,
}

struct Inner {
    folder: Folder,
    keys: Keys,
    profile: String,
    clock: Clock,
    source: Arc<dyn Source>,
    config: Arc<ServerConfig>,
    threads: ThreadStore,
    state: Mutex<State>,
    /// Une lecture du harness à la fois : une réponse ancienne ne recouvre jamais une plus récente.
    reading: Mutex<()>,
    peers: Mutex<Vec<Arc<Peer>>>,
    pulse: (Mutex<u64>, Condvar),
    listening: Mutex<Option<Listening>>,
    on_change: Box<dyn Fn() + Send + Sync>,
}

/// Un appareil associé, vu par le propriétaire.
#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub view: DeviceView,
    pub last_seen_ms: Option<i64>,
    pub rights: Option<RightsChange>,
    /// Il suit cet hôte en ce moment.
    pub connected: bool,
    /// Notifications préparées pour lui, jamais envoyées.
    pub alerts: usize,
}

/// Tout ce que l'interface de l'hôte montre.
#[derive(Debug, Clone)]
pub struct Overview {
    pub id: String,
    pub label: String,
    pub open: bool,
    pub unserved: Option<Unserved>,
    pub projects: Vec<ProjectSource>,
    pub offered: Vec<Operation>,
    pub devices: Vec<DeviceRow>,
    pub invitations: Vec<InvitationView>,
    pub uncertain: Vec<Act>,
    pub shares: Vec<thread::Summary>,
    pub fault: Option<String>,
}

/// Ce que le propriétaire choisit pour un appareil. Le compte est celui de cet utilisateur : aucun
/// autre ne peut atteindre le socket.
#[derive(Debug, Clone)]
pub struct Invite {
    pub client: ClientKind,
    pub projects: BTreeSet<String>,
    pub operations: BTreeSet<Operation>,
    pub duration_ms: i64,
    pub ttl_ms: i64,
}

/// Une invitation émise et son code, remis une seule fois et effacé de la mémoire à la libération.
pub struct Invited {
    pub view: InvitationView,
    pub code: Zeroizing<String>,
}

pub struct Host(Arc<Inner>);

impl Drop for Host {
    fn drop(&mut self) {
        self.suspend();
    }
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    /// Relit les droits gardés. N'écoute rien : voir [`Host::start`] et [`Host::was_open`].
    pub fn open(
        folder: &Folder,
        label: &str,
        profile: &str,
        source: Arc<dyn Source>,
        clock: Clock,
        on_change: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let keys = Keys::load_or_create(folder.dir(), Role::Host)?;
        let now = clock();
        let path = folder.dir().join(FILE);
        let kept = match files::read(&path, FILE_MAX)? {
            None => None,
            Some(bytes) => Some(
                serde_json::from_slice::<HostFile>(&bytes)
                    .ok()
                    .filter(|f| f.format == FORMAT && f.host_id == keys.id() && f.profile == profile)
                    .and_then(|f| {
                        let HostFile { authority, open, inflight, alerts, .. } = f;
                        Some((Authority::restore(keys.id(), label, profile, authority, now)?, open, inflight, alerts))
                    })
                    .ok_or_else(|| {
                        tr_format!(
                            "Unreadable paired devices: {}. Nothing was opened and the file was left as it is.",
                            "Appareils associés illisibles : {}. Rien n'a été ouvert et le fichier est resté tel quel.",
                            path.display()
                        )
                    })?,
            ),
        };
        let (mut authority, open, inflight, alerts) =
            kept.unwrap_or_else(|| (Authority::fresh(keys.id(), label, profile, now), false, Vec::new(), AlertBook::default()));
        authority.tidy();
        let threads = ThreadStore::open(folder.dir().join(THREADS), clock.clone())?;
        let state = State {
            authority,
            projector: Projector::new(&random_hex(16)?),
            alerts,
            inflight: inflight.into_iter().map(|a| ((a.device().to_owned(), a.key().to_owned()), a)).collect(),
            trying: BTreeSet::new(),
            open,
            unserved: None,
            saved_at_ms: now,
            fault: None,
        };
        Ok(Self(Arc::new(Inner {
            config: tls::server(&keys)?,
            folder: folder.clone(),
            keys,
            profile: profile.into(),
            clock,
            source,
            threads,
            state: Mutex::new(state),
            reading: Mutex::new(()),
            peers: Mutex::new(Vec::new()),
            pulse: (Mutex::new(0), Condvar::new()),
            listening: Mutex::new(None),
            on_change,
        })))
    }

    pub fn id(&self) -> &str {
        self.0.keys.id()
    }

    /// Le propriétaire avait laissé l'accès ouvert.
    pub fn was_open(&self) -> bool {
        guard(&self.0.state).open
    }

    pub fn is_listening(&self) -> bool {
        guard(&self.0.listening).is_some()
    }

    pub fn socket(&self) -> PathBuf {
        self.0.folder.dir().join(SOCKET)
    }

    /// Ouvre l'accès : un geste du propriétaire, ou la reprise de ce geste après une relance.
    pub fn start(&self) -> Result<(), String> {
        self.0.listen(self.socket())?;
        let mut state = guard(&self.0.state);
        state.open = true;
        if let Err(reason) = self.0.persist(&mut state) {
            drop(state);
            self.0.silence();
            return Err(reason);
        }
        Ok(())
    }

    /// Ferme l'accès et coupe tout ce qui est ouvert. Les associations restent, inactives.
    pub fn stop(&self) -> Result<(), String> {
        self.0.silence();
        let mut state = guard(&self.0.state);
        state.open = false;
        self.0.persist(&mut state)
    }

    /// Inser se ferme : plus rien n'écoute, mais le choix du propriétaire reste écrit. Une relance
    /// reprend là où il l'a laissé.
    pub fn suspend(&self) {
        self.0.silence();
        self.0.save_seen(true);
    }

    /// Change le libellé montré aux appareils. Ce n'est jamais une identité.
    pub fn relabel(&self, label: &str) {
        guard(&self.0.state).authority.set_label(label);
        self.0.beat();
    }

    /// Le harness ou la fenêtre a changé : les appareils qui suivent cet hôte relisent.
    pub fn poke(&self) {
        self.0.beat();
    }

    /// L'état complet, relu auprès du harness. Bloquant : à appeler hors du fil de l'interface.
    pub fn overview(&self) -> Overview {
        self.0.reconcile();
        let fresh = self.0.fresh(None, |state, _| self.0.view(state));
        fresh.unwrap_or_else(|| self.0.view(&mut guard(&self.0.state)))
    }

    /// Émet une invitation à usage unique et son code. Refusée si l'accès est fermé : personne ne
    /// pourrait la présenter.
    pub fn invite(&self, invite: Invite) -> Result<Invited, PairCode> {
        if !self.is_listening() {
            return Err(PairCode::HostOffline);
        }
        let secret = random_hex(32).ok().and_then(|s| Secret::new(&s)).ok_or(PairCode::Unknown)?;
        let offer = Offer {
            account: own_account(),
            client: invite.client,
            scope: Scope { projects: invite.projects, operations: invite.operations, duration_ms: invite.duration_ms },
            ttl_ms: invite.ttl_ms,
        };
        let issued = self
            .0
            .fresh(None, |state, now| {
                let active = state.authority.devices().iter().filter(|d| d.state == DeviceState::Active).count();
                if active >= MAX_DEVICES {
                    return Err(PairCode::InvitationLimit);
                }
                let before = state.authority.save();
                let issued = state.authority.invite(offer, secret)?;
                self.0.commit(state, before, now).map_err(|_| PairCode::Unknown)?;
                Ok(issued)
            })
            .unwrap_or(Err(PairCode::HostOffline))?;
        let code = ticket_code(&issued.ticket, &self.socket()).ok_or(PairCode::Unknown)?;
        Ok(Invited { view: issued.view, code: Zeroizing::new(code) })
    }

    pub fn cancel(&self, invitation: &str) -> Result<bool, String> {
        let mut state = self.0.now_state();
        let done = state.authority.cancel_invitation(invitation);
        self.0.persist(&mut state).map(|()| done)
    }

    /// Retire un appareil : ses connexions sont coupées, lecture en cours comprise. Si l'écriture
    /// échoue, il reste retiré ici, mais l'erreur dit qu'une relance pourrait le rendre.
    pub fn revoke(&self, device: &str) -> Result<bool, String> {
        let (done, saved) = {
            let mut state = self.0.now_state();
            let done = state.authority.revoke(device);
            state.alerts.forget(device);
            (done, self.0.persist(&mut state))
        };
        self.0.cut(|who| matches!(who, Who::Device(d) if d == device));
        (self.0.on_change)();
        saved.map(|()| done).map_err(not_recorded)
    }

    /// Retire tous les appareils et toutes les invitations d'un coup : nouvelle génération.
    pub fn revoke_all(&self) -> Result<(), String> {
        let saved = {
            let mut state = self.0.now_state();
            state.authority.change_owner();
            state.alerts.clear();
            self.0.persist(&mut state)
        };
        self.0.cut(|who| matches!(who, Who::Device(_)));
        (self.0.on_change)();
        saved.map_err(not_recorded)
    }

    /// Réduit les droits d'un appareil, sans jamais les étendre ni les prolonger.
    pub fn restrict(&self, device: &str, projects: BTreeSet<String>, operations: BTreeSet<Operation>) -> Result<(), Refusal> {
        let restricted = self.0.fresh(None, |state, now| {
            let before = state.authority.save();
            state.authority.restrict(device, projects, operations)?;
            self.0.commit(state, before, now).map_err(|_| Refusal::new(Code::Unknown))
        });
        restricted.unwrap_or(Err(Refusal::new(Code::HostOffline)))?;
        // Une réponse déjà en route portait les anciens droits.
        self.0.cut(|who| matches!(who, Who::Device(d) if d == device));
        (self.0.on_change)();
        Ok(())
    }

    /// Le propriétaire a relu le fil et dit ce qu'est devenu une décision ou un message incertain.
    pub fn settle(&self, device: &str, key: &str, applied: bool) -> Result<bool, String> {
        let mut state = self.0.now_state();
        let id = (device.to_owned(), key.to_owned());
        if state.trying.contains(&id) || state.inflight.remove(&id).is_none() {
            return Ok(false);
        }
        if !applied {
            state.authority.retract(device, key);
        }
        self.0.persist(&mut state)?;
        drop(state);
        self.0.beat();
        (self.0.on_change)();
        Ok(true)
    }

    /// La notification qu'un appareil recevrait pour ses demandes. Construite, jamais envoyée.
    pub fn alerts(&self, device: &str) -> Vec<crate::harness::mobile::AlertPayload> {
        guard(&self.0.state).alerts.of(device)
    }

    /// Partage un seul fil, figé tel que l'aperçu le montre.
    pub fn share(&self, preview: &thread::Preview, duration_ms: i64) -> Result<ThreadLink, ThreadRefusal> {
        if !self.is_listening() {
            return Err(ThreadRefusal::NoService);
        }
        let created = self.0.threads.create(preview, duration_ms, random)?;
        (self.0.on_change)();
        Ok(ThreadLink::new(&self.socket(), self.id(), &created.share, &created.token))
    }

    /// Les partages de fil, sans lire le harness.
    pub fn shares(&self, session: Option<&str>) -> Vec<thread::Summary> {
        self.0.threads.list(session)
    }

    /// Ferme un lien et coupe ses lectures en cours.
    pub fn revoke_share(&self, share: &str) -> Result<bool, ThreadRefusal> {
        let done = self.0.threads.revoke(share);
        self.0.cut(|who| matches!(who, Who::Share(s) if s == share));
        (self.0.on_change)();
        done
    }
}

fn not_recorded(reason: String) -> String {
    tr_format!(
        "Access is cut, but this could not be recorded: it could come back after a restart. Try again. {reason}",
        "L'accès est coupé, mais ce retrait n'a pas pu être enregistré : il pourrait revenir après une relance. Recommence. {reason}"
    )
}

impl Inner {
    fn now_state(&self) -> MutexGuard<'_, State> {
        let mut state = guard(&self.state);
        state.authority.now_ms = (self.clock)();
        state
    }

    fn persist(&self, state: &mut State) -> Result<(), String> {
        let file = HostFile {
            format: FORMAT,
            host_id: self.keys.id().into(),
            profile: self.profile.clone(),
            open: state.open,
            authority: state.authority.save(),
            inflight: state.inflight.values().cloned().collect(),
            alerts: state.alerts.clone(),
        };
        let written = serde_json::to_vec(&file).map_err(|e| e.to_string()).and_then(|bytes| files::write(self.folder.dir(), FILE, &bytes));
        state.saved_at_ms = (self.clock)();
        state.fault = written.as_ref().err().cloned();
        written
    }

    /// Écrit un nouveau droit, ou l'annule : rien n'est accordé sans trace.
    fn commit(&self, state: &mut State, before: SavedAuthority, now: i64) -> Result<(), String> {
        state.authority.tidy();
        let Err(reason) = self.persist(state) else { return Ok(()) };
        let label = state.authority.label().to_owned();
        let previous = Authority::restore(self.keys.id(), &label, &self.profile, before, now);
        state.authority = previous.unwrap_or_else(|| Authority::fresh(self.keys.id(), &label, &self.profile, now));
        Err(reason)
    }

    fn save_seen(&self, now: bool) {
        let mut state = guard(&self.state);
        if now || (self.clock)().saturating_sub(state.saved_at_ms) >= SEEN_MS {
            // La date de synchronisation seule : son échec est montré, aucun droit n'en dépend.
            let _ = self.persist(&mut state);
        }
    }

    fn view(&self, state: &mut State) -> Overview {
        let connected: BTreeSet<String> = guard(&self.peers)
            .iter()
            .filter_map(|p| match &*guard(&p.who) {
                Who::Device(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        let authority = &state.authority;
        Overview {
            id: self.keys.id().into(),
            label: authority.label().into(),
            open: guard(&self.listening).is_some(),
            unserved: state.unserved,
            projects: authority.source().projects.clone(),
            offered: authority.offered().iter().copied().collect(),
            devices: authority
                .devices()
                .into_iter()
                .map(|view| DeviceRow {
                    last_seen_ms: authority.last_seen(&view.device),
                    rights: authority.rights_receipt(&view.device).cloned(),
                    connected: view.state == DeviceState::Active && connected.contains(&view.device),
                    alerts: state.alerts.of(&view.device).len(),
                    view,
                })
                .collect(),
            invitations: authority.invitations(),
            uncertain: state.inflight.iter().filter(|(k, _)| !state.trying.contains(*k)).map(|(_, o)| o.clone()).collect(),
            shares: self.threads.list(None),
            fault: state.fault.clone(),
        }
    }

    /// Lit le harness hors de tout verrou, range ce qu'il montre, puis exécute `then` sur cet état
    /// sans le relâcher. `None` : le fil demandé n'a pas pu être lu, rien n'est répondu.
    fn fresh<T>(&self, thread: Option<(&str, &str)>, then: impl FnOnce(&mut State, i64) -> T) -> Option<T> {
        let _one = guard(&self.reading);
        let read = self.source.offer().and_then(|offered| Ok((offered, self.source.board()?)));
        let (offered, board, unserved) = match read {
            Ok((offered, board)) => (offered, board, None),
            Err(reason) => (BTreeSet::new(), Board::default(), Some(reason)),
        };
        // Le journal d'une session hors des droits n'est jamais lu, même pour être refusé.
        let readable = thread.filter(|(session, device)| {
            let project = board.threads.iter().find(|t| t.id == *session).map(|t| &t.project);
            let state = self.now_state();
            let granted = state.authority.grant(device).is_some_and(|g| g.operations.contains(&Operation::ThreadRead));
            let projects = state.authority.projects_of(device);
            granted && project.is_some_and(|p| projects.is_some_and(|list| list.contains(p)))
        });
        let lines = match readable {
            Some((session, _)) => Some((session, self.source.lines(session).ok()?)),
            None => None,
        };
        let mut state = self.now_state();
        let now = state.authority.now_ms;
        let state = &mut *state;
        if let Some((session, lines)) = lines {
            state.projector.follow(session, lines);
        }
        if unserved.is_none() {
            state.projector.requests(&board, now);
        }
        state.unserved = unserved;
        let Board { projects, threads, .. } = board;
        let served = readable.map(|(session, _)| session);
        let (sessions, requests) = state.projector.sources(threads, served, now);
        state.authority.refresh(offered, projects, sessions, requests);
        self.prepare_alerts(state, now);
        Some(then(state, now))
    }

    /// Une charge opaque par demande ouverte et par appareil qui peut la lire. Rien n'est envoyé.
    fn prepare_alerts(&self, state: &mut State, now: i64) {
        let project = |session: &str| state.authority.session(session).map(|s| s.project.clone());
        let open: Vec<(String, String)> =
            state.projector.open(now).filter_map(|r| Some((r.id.clone(), project(&r.session)?))).collect();
        if open.is_empty() {
            return;
        }
        let devices: Vec<(String, BTreeSet<String>)> = state
            .authority
            .devices()
            .into_iter()
            .filter(|d| d.state == DeviceState::Active && d.operations.contains(&Operation::DiffRead))
            .map(|d| (d.device, d.projects.into_iter().collect()))
            .collect();
        for (device, projects) in devices {
            for (request, _) in open.iter().filter(|(_, p)| projects.contains(p)) {
                state.alerts.prepare(&device, request, random);
            }
        }
    }

    /// Cherche une preuve pour chaque décision et chaque message incertain.
    fn reconcile(&self) {
        let doubtful: Vec<(Key, Act)> = {
            let state = guard(&self.state);
            state.inflight.iter().filter(|(k, _)| !state.trying.contains(*k)).map(|(k, o)| (k.clone(), o.clone())).collect()
        };
        for (key, act) in doubtful {
            let Some(applied) = self.source.evidence(&act) else { continue };
            let mut state = self.now_state();
            if state.inflight.remove(&key).is_none() {
                continue;
            }
            if applied {
                state.projector.done(&act);
            } else {
                state.authority.retract(&key.0, &key.1);
            }
            let _ = self.persist(&mut state);
        }
    }

    // ---------- connexions ----------

    fn listen(self: &Arc<Self>, path: PathBuf) -> Result<(), String> {
        let mut slot = guard(&self.listening);
        if slot.is_some() {
            return Ok(());
        }
        if path.as_os_str().len() > SOCKET_MAX {
            return Err(tr_format!(
                "The profile folder path is too long for a local socket ({} characters, {SOCKET_MAX} at most).",
                "Le chemin du dossier du profil est trop long pour un socket local ({} caractères, {SOCKET_MAX} au plus).",
                path.as_os_str().len()
            ));
        }
        let failed = |e: io::Error| tr_format!("Could not open the local socket: {e}", "Ouverture du socket local impossible : {e}");
        files::check_dir(self.folder.dir())?;
        // Le dossier est tenu par ce processus : un socket déjà là vient d'un arrêt brutal.
        files::remove(&path)?;
        let listener = UnixListener::bind(&path).map_err(failed)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(failed)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (inner, stopping) = (Arc::downgrade(self), stop.clone());
        std::thread::Builder::new()
            .name("inser-nearby".into())
            .spawn(move || accept(&listener, &inner, &stopping))
            .map_err(failed)?;
        *slot = Some(Listening { stop, path });
        Ok(())
    }

    /// N'écoute plus et coupe tout, sans changer le choix du propriétaire.
    fn silence(&self) {
        let Some(listening) = guard(&self.listening).take() else { return };
        listening.stop.store(true, Ordering::SeqCst);
        // Réveille l'attente d'une connexion, puis retire le socket.
        let _ = UnixStream::connect(&listening.path);
        let _ = files::remove(&listening.path);
        self.cut(|_| true);
    }

    fn beat(&self) {
        let (count, wake) = &self.pulse;
        let mut count = guard(count);
        *count = count.wrapping_add(1);
        wake.notify_all();
    }

    /// Coupe les connexions visées. Un suivi a un court instant pour dire pourquoi il finit ; une
    /// réponse en cours s'arrête au morceau suivant, ou tout de suite si son lecteur ne lit plus.
    fn cut(&self, hit: impl Fn(&Who) -> bool) {
        let targets: Vec<Arc<Peer>> = guard(&self.peers).iter().filter(|p| hit(&guard(&p.who))).cloned().collect();
        for peer in &targets {
            peer.cut.store(true, Ordering::SeqCst);
        }
        self.beat();
        let until = Instant::now() + GOODBYE;
        let gone = |peer: &Arc<Peer>| !guard(&self.peers).iter().any(|p| Arc::ptr_eq(p, peer));
        while Instant::now() < until && !targets.iter().all(gone) {
            std::thread::sleep(Duration::from_millis(5));
        }
        for peer in targets.iter().filter(|p| !gone(p)) {
            let _ = peer.raw.shutdown(std::net::Shutdown::Both);
        }
    }

    fn serve(self: &Arc<Self>, raw: UnixStream) -> io::Result<()> {
        // Le socket est privé ; l'utilisateur du pair est vérifié quand même, et devient son compte.
        let uid = peer_uid(&raw).filter(|uid| *uid == files::euid()).ok_or(io::ErrorKind::PermissionDenied)?;
        raw.set_nonblocking(false)?;
        raw.set_read_timeout(Some(HELLO))?;
        raw.set_write_timeout(Some(SEND))?;
        let kept = raw.try_clone()?;
        let connection = ServerConnection::new(self.config.clone()).map_err(io::Error::other)?;
        let mut tls = StreamOwned::new(connection, raw);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock)?;
        }
        let device = tls.conn.peer_certificates().and_then(|c| id_of(Role::Device, c.first()?));
        let (Some(device), Some(purpose)) = (device, Purpose::of(tls.conn.alpn_protocol())) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let who = if purpose == Purpose::Thread { Who::Reader } else { Who::Device(device.clone()) };
        let peer = Arc::new(Peer { who: Mutex::new(who), raw: kept, cut: AtomicBool::new(false) });
        {
            let mut peers = guard(&self.peers);
            if peers.len() >= MAX_PEERS || guard(&self.listening).is_none() {
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
            peers.push(peer.clone());
        }
        let _leave = Leave { inner: self, peer: &peer };
        let unserved = self.source.offer().err();
        wire::send(&mut tls, &Ready { link: LINK, unserved }, TELL_MAX)?;
        let ask: Ask = wire::receive(&mut tls, ASK_MAX)?;
        match (purpose, ask) {
            (Purpose::Attach(client), Ask::Pair { contract, invitation, secret, destination, scope, gesture }) => {
                let Some(secret) = Secret::new(&secret) else {
                    return self.tell(&mut tls, &peer, &Tell::PairRefused(PairCode::InvalidParams), || true);
                };
                let account = account(uid);
                let call = PairCall { contract, device, account, client, invitation, secret, destination, scope, gesture };
                let told = self.pair(&call);
                self.tell(&mut tls, &peer, &told, || true)
            }
            (Purpose::Attach(client), Ask::Call { contract, target, command }) => {
                let call = Call { contract, device, account: account(uid), client, target, command };
                let answer = self.answer(&call).ok_or(io::ErrorKind::ConnectionAborted)?;
                let told = match answer {
                    Ok(reply) => Tell::Reply(Box::new(reply)),
                    Err(refusal) => Tell::Refused(refusal),
                };
                let sent = self.tell(&mut tls, &peer, &told, || true);
                self.save_seen(false);
                sent
            }
            (Purpose::Attach(client), Ask::Watch { contract, target }) => {
                let hello = Call { contract, device, account: account(uid), client, target, command: Command::Hello };
                self.watch(&mut tls, &peer, &hello)
            }
            (Purpose::Thread, Ask::Thread { contract, share, token, want }) => {
                *guard(&peer.who) = Who::Share(share.clone());
                let answer = if contract == thread::CONTRACT {
                    self.threads.serve(&share, &token, &want, &device)
                } else {
                    Err(ThreadRefusal::Invalid)
                };
                match answer {
                    Ok(reply) => self.tell(&mut tls, &peer, &Tell::Thread(reply), || self.threads.still(&share).is_ok()),
                    Err(refusal) => self.tell(&mut tls, &peer, &Tell::ThreadRefused(refusal.code().into()), || true),
                }
            }
            // Un appareil associé ne lit pas un fil partagé, un lecteur n'atteint aucune méthode d'appareil.
            (Purpose::Attach(_), Ask::Thread { .. }) => {
                self.tell(&mut tls, &peer, &Tell::ThreadRefused(ThreadRefusal::Outside.code().into()), || true)
            }
            (Purpose::Thread, _) => self.tell(&mut tls, &peer, &Tell::Refused(Refusal::new(Code::NotPaired)), || true),
        }
    }

    /// Envoie une réponse par morceaux. Entre deux, un retrait ou une échéance arrête l'envoi : le
    /// lecteur ne reçoit jamais une trame entière.
    fn tell(
        &self,
        tls: &mut StreamOwned<ServerConnection, UnixStream>,
        peer: &Peer,
        told: &Tell,
        still: impl Fn() -> bool,
    ) -> io::Result<()> {
        let frame = wire::encode(told, TELL_MAX)?;
        for chunk in frame.chunks(CHUNK) {
            if peer.cut.load(Ordering::SeqCst) || !still() {
                let _ = peer.raw.shutdown(std::net::Shutdown::Both);
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            io::Write::write_all(tls, chunk)?;
            io::Write::flush(tls)?;
        }
        tls.conn.send_close_notify();
        io::Write::flush(tls)
    }

    fn pair(&self, call: &PairCall) -> Tell {
        let paired = self.fresh(None, |state, now| {
            let before = state.authority.save();
            let paired = state.authority.pair(call);
            // Même un refus change le registre : un secret erroné compte.
            match (paired, self.commit(state, before, now)) {
                (Ok(receipt), Ok(())) => Tell::Paired(receipt),
                (Err(code), _) => Tell::PairRefused(code),
                // Non écrite, l'association a été annulée : la relecture du reçu le dira.
                (Ok(_), Err(_)) => Tell::PairRefused(PairCode::Unknown),
            }
        });
        (self.on_change)();
        paired.unwrap_or(Tell::PairRefused(PairCode::Unknown))
    }

    /// Répond à un appel ; `None` si le harness n'a pas pu lire le fil demandé.
    fn answer(&self, call: &Call) -> Option<Result<Reply, Refusal>> {
        let id = (call.device.clone(), key_of(&call.command).unwrap_or_default().to_owned());
        match &call.command {
            Command::Decide { .. } | Command::Send { .. } => Some(self.carry_out(call, id)),
            Command::Receipt { .. } => {
                self.reconcile();
                self.fresh(None, |state, _| self.receipt(state, call, &id))
            }
            Command::Snapshot { session } | Command::Events { session, .. } => {
                self.fresh(Some((session, &call.device)), |state, _| state.authority.answer(call))
            }
            _ => self.fresh(None, |state, _| {
                let mut answer = state.authority.answer(call);
                if let Ok(Reply::Request(view)) = &mut answer {
                    // Lu en partie seulement par l'hôte : l'appareil doit le savoir.
                    view.diff.truncated |= state.projector.incomplete(&view.request_id);
                }
                answer
            }),
        }
    }

    /// Ce qu'est devenue une clé, lu d'un seul tenant : entre deux verrous, une action pourrait être
    /// admise ici puis refusée par le harness.
    fn receipt(&self, state: &mut State, call: &Call, id: &Key) -> Result<Reply, Refusal> {
        state.authority.check(call)?;
        // Admise mais sans issue connue : ni reçu, ni « rien n'a été pris ».
        if state.inflight.contains_key(id) {
            return Err(Refusal::new(Code::Unknown));
        }
        let before = state.authority.is_spent(&id.0, &id.1);
        let answer = state.authority.answer(call);
        if !before && state.authority.is_spent(&id.0, &id.1) && self.persist(state).is_err() {
            // Après une relance, cette clé agirait encore : ne rien affirmer.
            state.authority.unspend(&id.0, &id.1);
            return Err(Refusal::new(Code::Unknown));
        }
        answer
    }

    /// Une décision ou un message : contrôlé, écrit, tenté une fois, puis clos par son issue.
    fn carry_out(&self, call: &Call, id: Key) -> Result<Reply, Refusal> {
        // Un message se compare au dernier tour du fil : il est relu d'abord, dans les droits de
        // l'appareil comme toute lecture.
        let thread = match &call.command {
            Command::Send { session, .. } => Some((session.as_str(), call.device.as_str())),
            _ => None,
        };
        let admitted = self.fresh(thread, |state, now| {
            if state.inflight.contains_key(&id) {
                return Err(Refusal::new(Code::Unknown));
            }
            let busy = thread.is_some_and(|(session, _)| {
                state.authority.session(session).is_some_and(|s| matches!(s.state.as_str(), "starting" | "running" | "waiting"))
            });
            let before = state.authority.admitted();
            let reply = state.authority.answer(call)?;
            if state.authority.admitted() == before {
                // La même clé, les mêmes paramètres : le même reçu, sans rien refaire.
                return Ok((reply, None));
            }
            let prepared = if busy { Err(Code::AgentBusy) } else { act_of(&state.projector, call, &id, now) };
            let act = match prepared {
                Ok(act) => act,
                Err(code) => {
                    state.authority.retract(&id.0, &id.1);
                    return Err(Refusal::new(code));
                }
            };
            state.inflight.insert(id.clone(), act.clone());
            state.trying.insert(id.clone());
            if self.persist(state).is_err() {
                state.inflight.remove(&id);
                state.trying.remove(&id);
                state.authority.retract(&id.0, &id.1);
                return Err(Refusal::new(Code::ReceiptLimit));
            }
            Ok((reply, Some(act)))
        });
        // Le fil n'a pas pu être relu : rien n'est admis.
        let (reply, act) = admitted.unwrap_or(Err(Refusal::new(Code::HostOffline)))?;
        let Some(act) = act else { return Ok(reply) };
        let effect = match (&act, &call.command) {
            (Act::Decision(order), _) => self.source.decide(order),
            (Act::Message(post), Command::Send { text, .. }) => self.source.send(post, text),
            (Act::Message(_), _) => Effect::Refused(Refusal::new(Code::InvalidParams)),
        };
        let mut state = self.now_state();
        state.trying.remove(&id);
        let outcome = match effect {
            Effect::Applied => {
                state.inflight.remove(&id);
                state.projector.done(&act);
                Ok(reply)
            }
            Effect::Refused(refusal) => {
                state.inflight.remove(&id);
                state.authority.retract(&id.0, &id.1);
                Err(refusal)
            }
            Effect::Uncertain => Err(Refusal::new(Code::Unknown)),
        };
        // Si cette écriture échoue, le fichier garde « incertaine » : plus prudent que la réalité.
        let _ = self.persist(&mut state);
        drop(state);
        self.beat();
        (self.on_change)();
        outcome
    }

    /// Suit cet hôte : un signe à chaque changement, puis la raison de la fin.
    fn watch(
        &self,
        tls: &mut StreamOwned<ServerConnection, UnixStream>,
        peer: &Peer,
        hello: &Call,
    ) -> io::Result<()> {
        let allowed = || self.now_state().authority.answer(hello).err().map(|r| r.code);
        let mut seen = *guard(&self.pulse.0);
        let mut last = Instant::now();
        if let Some(code) = allowed() {
            return wire::send(tls, &Tell::Closed(code), TELL_MAX);
        }
        wire::send(tls, &Tell::Changed, TELL_MAX)?;
        loop {
            let beat = {
                let (count, wake) = &self.pulse;
                let count = guard(count);
                let woken = wake.wait_timeout_while(count, TICK, |c| *c == seen && !peer.cut.load(Ordering::SeqCst));
                *woken.unwrap_or_else(PoisonError::into_inner).0
            };
            let ended = if guard(&self.listening).is_none() { Some(Code::HostOffline) } else { allowed() };
            if let Some(code) = ended {
                return wire::send(tls, &Tell::Closed(code), TELL_MAX);
            }
            if peer.cut.load(Ordering::SeqCst) {
                // Droits réduits : l'appareil relit, puis suit de nouveau.
                return wire::send(tls, &Tell::Closed(Code::GrantChanged), TELL_MAX);
            }
            if beat != seen || last.elapsed() >= HEARTBEAT {
                seen = beat;
                last = Instant::now();
                wire::send(tls, &Tell::Changed, TELL_MAX)?;
            }
        }
    }
}

/// Retire la connexion de la liste quand elle finit, quelle que soit la raison.
struct Leave<'a> {
    inner: &'a Inner,
    peer: &'a Arc<Peer>,
}

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        guard(&self.inner.peers).retain(|p| !Arc::ptr_eq(p, self.peer));
    }
}

/// Ce qu'il faut garder d'un appel admis avant de le tenter, ou pourquoi il ne peut pas l'être.
fn act_of(projector: &Projector, call: &Call, id: &Key, at_ms: i64) -> Result<Act, Code> {
    let (device, key) = id.clone();
    match &call.command {
        Command::Send { session, turn, .. } => {
            Ok(Act::Message(Post { session: session.clone(), turn: *turn, device, key, at_ms }))
        }
        Command::Decide { session, request, revision, decision, .. } => {
            let card = projector.card(request).filter(|_| !projector.incomplete(request)).ok_or(Code::DiffIncomplete)?;
            Ok(Act::Decision(Order {
                card: card.to_owned(),
                session: session.clone(),
                request: request.clone(),
                revision: *revision,
                decision: *decision,
                device,
                key,
                at_ms,
            }))
        }
        _ => Err(Code::InvalidParams),
    }
}

fn key_of(command: &Command) -> Option<&str> {
    match command {
        Command::Decide { key, .. } | Command::Send { key, .. } | Command::Receipt { key } => Some(key),
        _ => None,
    }
}

fn accept(listener: &UnixListener, inner: &Weak<Inner>, stop: &AtomicBool) {
    loop {
        let accepted = listener.accept();
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(inner) = inner.upgrade() else { return };
        match accepted {
            Ok((raw, _)) => {
                // Un échec concerne ce seul pair : rien n'est journalisé de ce qu'il a envoyé.
                let _ = std::thread::Builder::new().name("inser-nearby-peer".into()).spawn(move || {
                    let _ = inner.serve(raw);
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// L'utilisateur du processus connecté, attesté par le système.
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd as _;
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY : descripteur valide tant que `stream` vit ; deux entiers de sortie.
        let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0;
        ok.then_some(uid)
    }
    #[cfg(target_os = "linux")]
    {
        let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY : descripteur valide ; `peer` a la taille annoncée dans `len`.
        let ok = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                std::ptr::addr_of_mut!(peer).cast(),
                &mut len,
            )
        } == 0;
        ok.then_some(peer.uid)
    }
}

/// Une cible vide pour le premier appel d'un appareil : seul `hello` l'accepte.
pub(super) fn first_target(host_id: &str) -> Target {
    Target { host_id: host_id.into(), owner_generation: 0, grant_version: 0 }
}

/// Les droits proposés par défaut à une autre copie d'Inser : lire. Répondre se choisit.
pub fn reading() -> BTreeSet<Operation> {
    [Operation::SessionsRead, Operation::ThreadRead].into()
}

/// Lire, puis répondre une fois aux demandes.
pub fn answering() -> BTreeSet<Operation> {
    [Operation::SessionsRead, Operation::ThreadRead, Operation::DiffRead, Operation::DecisionOnce].into()
}

/// Lire, puis envoyer des messages. À joindre à [`answering`] quand l'hôte offre les deux.
pub fn sending() -> BTreeSet<Operation> {
    [Operation::SessionsRead, Operation::ThreadRead, Operation::TurnSend].into()
}

/// Un refus d'émettre une invitation, en clair.
pub fn invite_refusal(code: PairCode) -> &'static str {
    match code {
        PairCode::HostOffline => tr(
            "Open access first: nobody could present this code.",
            "Ouvre d'abord l'accès : personne ne pourrait présenter ce code.",
        ),
        other => other.explain(),
    }
}

pub(super) fn contract() -> String {
    CONTRACT.into()
}
