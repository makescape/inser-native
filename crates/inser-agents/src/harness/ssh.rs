//! Un fil SSH explicite par profil, destination, projet, hôte et moteur.
//! Aucun changement du client global, même pendant une reconnexion.
use super::HarnessFuture;
use crate::persist::Storage;
use futures::{FutureExt, future::AbortHandle, lock::Mutex};
use inser_core::{Core, harness::ssh::Connection, i18n::tr};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub use inser_core::harness::{HarnessKind, ssh::Target};
use receipt::Receipt;

mod operation;
mod proof;
mod receipt;
#[cfg(test)]
mod tests;

pub use receipt::{forget, remember, remembered};

/// Chaque envoi SSH attend un tour physique. Une commande d’objectif peut
/// modifier la boucle du moteur sans ouvrir ce tour.
pub fn message_error(text: &str) -> Option<&'static str> {
    if text.trim().is_empty() || text.contains('\0') || text.len() > 65_536 {
        Some(tr(
            "Enter a message of at most 64 KiB without null characters.",
            "Saisis un message de 64 Kio au maximum, sans caractère nul.",
        ))
    } else if crate::thread::goals::is_goal_command(text) {
        Some(tr(
            "Goals aren’t available in SSH threads. Edit your message before sending.",
            "Les objectifs ne sont pas disponibles sur un fil SSH. Modifie la consigne avant l’envoi.",
        ))
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Empty,
    Starting,
    Running,
    Waiting,
    Idle,
    Resumable,
    Closed,
    Failed,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub user: bool,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub phase: Phase,
    pub task_id: Option<String>,
    pub messages: Vec<Message>,
    pub detail: Option<String>,
    /// La dernière tentative dont le démarrage est attesté. Ce n'est pas
    /// une empreinte de la consigne ni une clé utilisable pour la rejouer.
    pub accepted: Option<String>,
}

#[derive(Clone)]
pub struct Session(Arc<Inner>);

struct Inner {
    core: Arc<Core>,
    storage: Storage,
    target: Target,
    machine: String,
    build: String,
    account: Option<String>,
    stop_turn: AtomicBool,
    host_identity_masked: Option<bool>,
    channel: Mutex<Option<Channel>>,
    closed: AtomicBool,
    active: parking_lot::Mutex<Option<AbortHandle>>,
}

struct Channel {
    connection: Connection,
    seen: Option<operation::Seen>,
    reconnect: bool,
}

enum Action {
    Read,
    Start(String, String),
    Send(String, String),
    Resume(String, String, operation::Seen),
    Stop(operation::Seen),
    Reset,
}

fn disconnected() -> String {
    tr("Remote connection closed. Reconnect.", "Liaison distante fermée. Reconnecte-toi.").into()
}

fn unsupported_stop() -> String {
    tr(
        "This host cannot target a specific turn. No stop sent.",
        "Cet hôte ne sait pas cibler un tour précis. Aucun arrêt envoyé.",
    ).into()
}

// Une demande d'arrêt annulée par la fenêtre ne doit pas laisser une
// vérification SSH continuer sur le runtime après l'abandon du geste.
struct StopInFlight(Option<Session>);

impl Drop for StopInFlight {
    fn drop(&mut self) {
        if let Some(session) = self.0.take() { session.disconnect(); }
    }
}

fn busy() -> String {
    tr(
        "An SSH operation on this session is already in progress. Refresh the session first.",
        "Une opération SSH est en cours sur ce fil. Actualise-le d’abord.",
    ).into()
}

fn run<T: Send + 'static>(
    core: &Arc<Core>, task: impl Future<Output = Result<T, String>> + Send + 'static,
) -> HarnessFuture<T> {
    let job = core.runtime().spawn(task);
    async move { job.await.map_err(|_| disconnected())? }.boxed()
}

impl Session {
    pub fn connect(core: Arc<Core>, storage: Storage, target: Target) -> HarnessFuture<Self> {
        run(&core.clone(), async move {
            target.validate()?;
            let saved = Receipt::load(&storage, &target)?;
            let connection = Connection::connect(&target, saved.as_ref().map(|r| &r.seal)).await?;
            let account = connection.account()
                .filter(|id| saved.as_ref().is_none_or(|r| r.account == *id))
                .map(str::to_owned);
            Ok(Self(Arc::new(Inner {
                core, storage, target, account,
                machine: connection.machine().into(),
                build: connection.build().into(),
                stop_turn: AtomicBool::new(connection.can_stop_turn()),
                host_identity_masked: connection.host_identity_masked(),
                channel: Mutex::new(Some(Channel { connection, seen: None, reconnect: false })),
                active: Default::default(),
                closed: AtomicBool::new(false),
            })))
        })
    }

    pub fn target(&self) -> &Target { &self.0.target }
    pub fn build(&self) -> &str { &self.0.build }
    pub fn machine(&self) -> &str { &self.0.machine }
    pub fn account_ready(&self) -> bool { self.0.account.is_some() && !self.0.closed.load(Ordering::Acquire) }
    pub fn host_identity_masked(&self) -> Option<bool> {
        if self.0.closed.load(Ordering::Acquire) { None } else { self.0.host_identity_masked }
    }
    pub fn can_stop_turn(&self) -> bool { self.account_ready() && self.0.stop_turn.load(Ordering::Acquire) }
    pub fn read(&self) -> HarnessFuture<View> { self.perform(Action::Read) }
    pub fn start(&self, text: String) -> HarnessFuture<View> { self.submit(text, true).1 }
    pub fn send(&self, text: String) -> HarnessFuture<View> { self.submit(text, false).1 }
    pub fn stop(&self) -> HarnessFuture<View> {
        // Capturer le tour au clic, avant le passage sur le runtime ou une
        // actualisation concurrente. Le prévol ne peut pas le remplacer.
        let clicked = self.0.channel.try_lock().ok_or_else(busy).and_then(|slot| {
            let channel = slot.as_ref().ok_or_else(disconnected)?;
            if !self.can_stop_turn() || !channel.connection.can_stop_turn() {
                return Err(unsupported_stop());
            }
            channel.seen.clone().ok_or_else(proof::incomplete)
        });
        let session = self.clone();
        async move {
            let action = Action::Stop(clicked?);
            let mut active = StopInFlight(Some(session.clone()));
            let result = session.perform(action).await;
            active.0.take();
            result
        }.boxed()
    }

    /// Le composeur garde son texte tant que `View::accepted` ne correspond
    /// pas à cet identifiant, y compris si le canal tombe après l'envoi.
    pub fn submit(&self, text: String, first: bool) -> (String, HarnessFuture<View>) {
        let key = receipt::new_key();
        let id = inser_core::harness::ssh::digest(&key);
        let action = if first { Action::Start(text, key) } else { Action::Send(text, key) };
        (id, self.perform(action))
    }

    /// Contrairement à un envoi sur un fil ouvert, la reprise doit être
    /// demandée sur la fin qui était affichée au moment du clic.
    pub fn resume_after_turn(&self, text: String) -> (String, HarnessFuture<View>) {
        let key = receipt::new_key();
        let id = inser_core::harness::ssh::digest(&key);
        let clicked = self.0.channel.try_lock().ok_or_else(busy).and_then(|slot| {
            let channel = slot.as_ref().ok_or_else(disconnected)?;
            channel.seen.clone().ok_or_else(proof::incomplete)
        });
        let result = match clicked {
            Ok(seen) => self.perform(Action::Resume(text, key, seen)),
            Err(error) => async move { Err(error) }.boxed(),
        };
        (id, result)
    }

    /// Oublie le rattachement local d'un fil terminé sur décision explicite.
    /// Ne ferme et ne supprime aucune session sur la machine distante.
    pub fn reset(&self) -> HarnessFuture<View> { self.perform(Action::Reset) }

    /// Interrompt seulement le canal local. L'hôte conserve le tour et le reçu.
    pub fn disconnect(&self) {
        self.0.closed.store(true, Ordering::Release);
        if let Some(abort) = self.0.active.lock().take() {
            abort.abort();
        }
        if let Some(mut slot) = self.0.channel.try_lock() {
            *slot = None;
        }
    }

    fn perform(&self, action: Action) -> HarnessFuture<View> {
        let inner = self.0.clone();
        run(&self.0.core, async move {
            // Les clics ne forment jamais une file implicite, même si deux fenêtres
            // présentent le même compte. Déconnecter annule aussi le contrôle en cours.
            let mut slot = inner.channel.try_lock().ok_or_else(busy)?;
            let channel = slot.as_mut().ok_or_else(disconnected)?;
            let _guard = inner.storage.guard(&Receipt::name(&inner.target)).map_err(|_| busy())?;
            let targeted = matches!(action, Action::Stop(_) | Action::Resume(..));
            let (work, handle) = futures::future::abortable(channel.perform(&inner, action));
            *inner.active.lock() = Some(handle);
            let result = if inner.closed.load(Ordering::Acquire) {
                drop(work);
                Err(disconnected())
            } else {
                work.await.unwrap_or_else(|_| Err(disconnected()))
            };
            inner.active.lock().take();
            if inner.closed.load(Ordering::Acquire) {
                *slot = None;
                return Err(disconnected());
            }
            if channel.reconnect {
                inner.closed.store(true, Ordering::Release);
                *slot = None;
            } else if targeted && result.is_err() {
                // Un autre tour, lu pendant le contrôle mais jamais présenté,
                // ne doit pas devenir la cible d'un deuxième clic.
                channel.seen = None;
            }
            result
        })
    }
}
