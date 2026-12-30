//! Une autre copie d'Inser, sur cette machine ou sur une autre jointe par SSH (US44, US45, US48).
//!
//! [`Nearby`] réunit les deux côtés pour l'interface :
//!
//! - **Hôte** : ouvrir ou fermer l'accès, inviter, voir et retirer un appareil, partager un fil figé ;
//! - **Appareil** : rejoindre un hôte, suivre ses fils, répondre une fois à une demande, envoyer un
//!   message ;
//! - **Lecteur** : ouvrir un lien vers un seul fil, sans association.
//!
//! Rien n'existe avant un geste : ni dossier, ni clé, ni socket ([`init`] ne reprend que ce qu'un
//! geste précédent a laissé ouvert). Le transport et ses règles sont dans
//! `inser_core::harness::attachment::link`. Tout appel qui attend un autre processus se fait hors du
//! fil de l'interface.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedSender};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use inser_core::harness::attachment::client::{Blocked, Remote};
use inser_core::harness::attachment::link::code::ThreadLink;
use inser_core::harness::attachment::link::device::{Device, JoinError, Signal, Stop, check_ssh};
use inser_core::harness::attachment::link::host::{DeviceRow, Folder, Host, Invite, Invited, Overview, invite_refusal};
use inser_core::harness::attachment::link::keys::short;
use inser_core::harness::attachment::link::reader::{ReadError, Reader};
use inser_core::harness::attachment::link::tunnel::{Trouble, Tunnels};
use inser_core::harness::attachment::link;
use inser_core::harness::attachment::live::Unserved;
use inser_core::harness::attachment::pairing::InvitationState;
use inser_core::harness::attachment::{ClientKind, Cursor, Decision, DeviceState, Operation, RequestView};
use inser_core::harness::guest::thread::{self, Author, Capture, Cover, Message, Page, Preview};
use inser_core::harness::guest::{Refusal, State};
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::compose::attachments::split_attachments;
use crate::harness::{AuditNoteDetail, AuditNoteEvent, Block, Entry, Role, current_harness_client};
use crate::store::AgentsStore;

mod source;
#[cfg(test)]
mod tests;

use source::{HarnessSource, Job};

/// Début de la clé d'un message venu d'un appareil associé.
pub(crate) const DEVICE_KEY: &str = "nearby:";
/// Les changements du store sont regroupés avant d'être annoncés aux appareils.
const SETTLE: Duration = Duration::from_millis(150);
/// Attente avant de rejoindre de nouveau un hôte absent, doublée jusqu'au plafond.
const RETRY: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// Un fil partagé affiché relit son lien à ce rythme : un retrait l'efface de l'écran.
const READER_CHECK: Duration = Duration::from_secs(5);

/// Où une phrase se lit : à côté du geste qu'elle conclut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Host,
    Device,
    Reader,
    Share,
}

/// Une phrase pour l'utilisateur, et si elle dit un échec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub place: Place,
    pub text: String,
    pub error: bool,
    about: About,
    /// Les lectures de l'hôte lancées avant elle ne peuvent pas la dire dépassée.
    after: u64,
}

/// Ce qu'une phrase décrit. Quand cet état est dépassé, elle disparaît.
#[derive(Debug, Clone, PartialEq, Eq)]
enum About {
    /// Le geste lui-même : le suivant la remplace.
    Gesture,
    /// Un hôte dont la première lecture est en cours.
    Reading(String),
    /// Un message envoyé à ce fil. Le tour suivant, lu ici, le montre mieux que cette phrase.
    Message { host: String, session: String, after: u32 },
    /// Une réponse à cette demande, le fil étant lu jusqu'à ce curseur.
    Request { host: String, session: String, request: String, read: Option<Cursor> },
    /// Cet appareil n'a plus d'accès.
    Removed(String),
    AllRemoved,
}

/// La demande à laquelle cette copie a répondu en dernier, par hôte : ce que ses avis nomment.
#[derive(Clone)]
struct Asked {
    session: String,
    request: String,
    summary: String,
}

/// Un message parti d'ici : son fil, et le dernier tour alors montré.
#[derive(Clone)]
struct Outgoing {
    session: String,
    after: u32,
}

/// Un hôte rejoint, tel qu'il était à la dernière lecture.
#[derive(Clone)]
pub struct RemoteHost {
    pub remote: Remote,
    /// L'accès SSH qui mène à son ordinateur ; `None` : il est sur celui-ci.
    pub ssh: Option<String>,
    /// Pourquoi cet autre ordinateur n'a pas été joint.
    pub trouble: Option<Trouble>,
    /// Pourquoi l'hôte, joint, ne sert rien.
    pub unserved: Option<Unserved>,
    /// Le fil ouvert ici.
    pub thread: Option<String>,
    /// Les demandes ouvertes de ce fil, relues en entier.
    pub requests: Vec<RequestView>,
}

impl RemoteHost {
    /// Le nom à montrer ici. Un hôte protégé s'appelle « Cet ordinateur » chez lui : d'un autre
    /// ordinateur, c'est l'accès SSH saisi ici qui le nomme, avec le dossier de son profil s'il en dit un.
    pub fn name(&self) -> String {
        named(self.remote.label(), self.ssh.as_deref())
    }
}

fn named(label: &str, ssh: Option<&str>) -> String {
    match (ssh, label.split_once(" · ")) {
        (None, _) => label.into(),
        (Some(ssh), Some((_, folder))) => format!("{ssh} · {folder}"),
        (Some(ssh), None) => ssh.into(),
    }
}

/// Le fil partagé que cette copie lit.
#[derive(Debug, Clone)]
pub struct Reading {
    link: ThreadLink,
    pub cover: Option<Cover>,
    pub pages: Vec<Page>,
    /// Pourquoi rien, ou plus rien, n'est montré.
    pub ended: Option<String>,
}

/// Ce que l'appareil sait, copié sous son verrou.
struct Known {
    joining: Option<String>,
    hosts: Vec<RemoteHost>,
}

impl Known {
    fn of(device: &Device) -> Self {
        Self {
            joining: device.joining().map(str::to_owned),
            hosts: device
                .remotes()
                .map(|r| RemoteHost {
                    remote: r.clone(),
                    ssh: device.ssh(r.host_id()).map(str::to_owned),
                    trouble: device.trouble(r.host_id()),
                    unserved: device.unserved(r.host_id()),
                    thread: None,
                    requests: Vec::new(),
                })
                .collect(),
        }
    }
}

struct Sides {
    host: Arc<Host>,
    device: Arc<Mutex<Device>>,
    /// Les tuyaux SSH de l'appareil, à ouvrir ou fermer sans prendre son verrou.
    tunnels: Tunnels,
}

enum Event {
    Job(Job),
    /// L'état de l'hôte a changé sous une action d'un appareil.
    Host,
    Remote(String, Signal),
}

/// Les deux côtés du rattachement, pour toutes les fenêtres.
pub struct Nearby {
    profile: Option<PathBuf>,
    sides: Option<Sides>,
    source: Option<Arc<HarnessSource>>,
    events: UnboundedSender<Event>,
    pub overview: Option<Overview>,
    pub hosts: Vec<RemoteHost>,
    /// L'hôte d'une association dont la réponse n'est pas connue.
    pub joining: Option<String>,
    /// Le dernier code émis, montré jusqu'à ce que le propriétaire le cache.
    pub invited: Option<Arc<Invited>>,
    code_expiry: Option<Task<()>>,
    /// Le dernier lien de fil créé, avec sa session.
    pub shared: Option<(String, ThreadLink)>,
    pub reading: Option<Reading>,
    pub note: Option<Note>,
    busy: HashSet<String>,
    again: HashSet<String>,
    threads: HashMap<String, String>,
    watching: HashMap<String, Stop>,
    retries: HashMap<String, Duration>,
    settling: bool,
    reader_check: Option<Task<()>>,
    /// La clé jetable de cette copie en tant que lecteur : jamais écrite, la même jusqu'à sa fermeture.
    reader: Option<Reader>,
    asked: HashMap<String, Asked>,
    /// Le dernier message parti d'ici, par hôte, et ceux que l'hôte a pris : la vue vide alors le champ.
    outgoing: HashMap<String, Outgoing>,
    delivered: HashMap<(String, String), u64>,
    /// Lectures de l'état de l'hôte lancées depuis l'ouverture.
    reads: u64,
    /// La fenêtre a demandé à voir la liste des appareils ; les réglages prennent la demande une fois.
    devices_asked: bool,
    _events: Task<()>,
    _store: Subscription,
}

struct NearbyGlobal(Entity<Nearby>);

impl Global for NearbyGlobal {}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Un nom se choisit librement : l'identifiant, lui, vient de la clé et ne s'imite pas.
pub fn called(name: Option<&str>, device: &str) -> String {
    match name {
        Some(name) => format!("{name} ({})", short(device)),
        None => short(device).to_owned(),
    }
}

/// Reprend ce qui était ouvert ou rejoint, si un geste précédent l'a voulu. Sinon ne crée rien.
pub fn init(cx: &mut App) {
    let profile = profile_dir(cx);
    if profile.as_deref().is_some_and(Folder::exists) {
        Nearby::global(cx).update(cx, |n, cx| n.resume(cx));
    }
}

fn profile_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<inser_ui::core::CoreHandle>().and_then(|core| core.0.paths.data_dir.clone())
}

impl Nearby {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(known) = cx.try_global::<NearbyGlobal>() {
            return known.0.clone();
        }
        let profile = profile_dir(cx);
        let entity = cx.new(|cx| Self::new(profile, cx));
        cx.set_global(NearbyGlobal(entity.clone()));
        entity
    }

    /// Pose l'entité que les vues partagent (essais, second profil).
    pub fn set_global(cx: &mut App, nearby: Entity<Self>) {
        cx.set_global(NearbyGlobal(nearby));
    }

    /// Une copie sur le profil `profile` ; rien n'y est écrit avant un geste.
    pub fn new(profile: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let (events, mut incoming) = mpsc::unbounded();
        let store = AgentsStore::global(cx);
        let observe = cx.observe(&store, |this: &mut Self, _, cx| this.store_changed(cx));
        let pump = cx.spawn(async move |this, cx| {
            while let Some(event) = incoming.next().await {
                if this.update(cx, |n, cx| n.receive(event, cx)).is_err() {
                    break;
                }
            }
        });
        cx.on_app_quit(|this, _| {
            // Le choix du propriétaire reste écrit ; seuls le socket et les tuyaux SSH disparaissent.
            this.watching.values().for_each(Stop::stop);
            let sides = this.sides.as_ref().map(|s| (s.host.clone(), s.tunnels.clone()));
            async move {
                if let Some((host, tunnels)) = sides {
                    smol::unblock(move || {
                        host.suspend();
                        tunnels.close_all();
                    })
                    .await;
                }
            }
        })
        .detach();
        Self {
            profile,
            sides: None,
            source: None,
            events,
            overview: None,
            hosts: Vec::new(),
            joining: None,
            invited: None,
            code_expiry: None,
            shared: None,
            reading: None,
            note: None,
            busy: HashSet::new(),
            again: HashSet::new(),
            threads: HashMap::new(),
            watching: HashMap::new(),
            retries: HashMap::new(),
            settling: false,
            reader_check: None,
            reader: None,
            asked: HashMap::new(),
            outgoing: HashMap::new(),
            delivered: HashMap::new(),
            reads: 0,
            devices_asked: false,
            _events: pump,
            _store: observe,
        }
    }

    // ---------- mise en place ----------

    fn label(&self) -> String {
        // `INSER_DATA_DIR=<dossier>` range ce profil sous `<dossier>/roaming` : c'est `<dossier>` qui le nomme.
        let named = self.profile.as_deref().map(|p| if p.ends_with("roaming") { p.parent().unwrap_or(p) } else { p });
        let folder = named.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
        // Même règle que partout (`machine`) : un poste protégé reste « Cet ordinateur », son nom n'est
        // ni montré, ni lu.
        let machine = crate::machine::name().unwrap_or(tr("This computer", "Cet ordinateur"));
        // Le dossier d'un profil choisi distingue deux copies ; le dossier ordinaire n'apprend rien.
        if folder.is_empty() || folder.starts_with(inser_core::APP_IDENTIFIER) {
            machine.into()
        } else {
            format!("{machine} · {folder}")
        }
    }

    /// Prend le dossier du profil, relit clés, droits et hôtes. Sans effet si c'est déjà fait.
    fn prepare(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.sides.is_some() {
            return Ok(());
        }
        let profile = self.profile.clone().ok_or_else(|| {
            tr("No profile folder on this computer.", "Aucun dossier de profil sur cet ordinateur.").to_owned()
        })?;
        std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
        let folder = Folder::open(&profile)?;
        let clock = link::system_clock();
        let (jobs, mut asked) = mpsc::unbounded();
        let source = Arc::new(HarnessSource::new(crate::harness::client::fresh_task_id(), jobs));
        let changed = self.events.clone();
        let host = Host::open(
            &folder,
            &self.label(),
            "inser",
            source.clone(),
            clock.clone(),
            Box::new(move || {
                let _ = changed.unbounded_send(Event::Host);
            }),
        )?;
        let device = Device::open(&folder, ClientKind::Desktop, clock)?;
        let events = self.events.clone();
        cx.spawn(async move |_, _| {
            while let Some(job) = asked.next().await {
                if events.unbounded_send(Event::Job(job)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.source = Some(source);
        self.adopt(Known::of(&device));
        let tunnels = device.tunnels();
        self.sides = Some(Sides { host: Arc::new(host), device: Arc::new(Mutex::new(device)), tunnels });
        self.copy_store(cx);
        // Sans protection, le nom se lit hors du fil de l'interface, puis remplace le libellé générique.
        if crate::machine::name().is_none() {
            cx.spawn(async move |this, cx| {
                smol::unblock(crate::machine::read).await;
                let _ = this.update(cx, |n, _| {
                    if let Some(sides) = &n.sides {
                        sides.host.relabel(&n.label());
                    }
                });
            })
            .detach();
        }
        Ok(())
    }

    /// Au lancement : rouvre l'accès laissé ouvert et suit de nouveau les hôtes rejoints.
    fn resume(&mut self, cx: &mut Context<Self>) {
        if let Err(reason) = self.prepare(cx) {
            self.fail(Place::Host, reason, cx);
            return;
        }
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        if host.was_open()
            && let Err(reason) = host.start()
        {
            self.fail(Place::Host, reason, cx);
        }
        self.refresh(cx);
        self.follow_all(cx);
    }

    /// Fait `then` une fois l'action notée au journal d'audit, si une règle en demande un. Sans note,
    /// elle n'a pas lieu.
    fn noted(&mut self, place: Place, event: AuditNoteEvent, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        let store = AgentsStore::global(cx);
        let Some(note) = store.update(cx, |s, cx| s.note_action(event, AuditNoteDetail::default(), cx)) else {
            return then(self, cx);
        };
        cx.spawn(async move |this, cx| {
            let noted = note.await;
            let _ = this.update(cx, |n, cx| match noted {
                Ok(()) => then(n, cx),
                Err(reason) => n.fail(place, reason, cx),
            });
        })
        .detach();
    }

    /// Note une fermeture ou un retrait, qui a lieu même si le journal ne s'écrit pas.
    fn note_closing(&self, event: AuditNoteEvent, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        if let Some(note) = store.update(cx, |s, cx| s.note_action(event, AuditNoteDetail::default(), cx)) {
            note.detach();
        }
    }

    fn fail(&mut self, place: Place, text: String, cx: &mut Context<Self>) {
        self.say(place, text, true, About::Gesture, cx);
    }

    fn say(&mut self, place: Place, text: String, error: bool, about: About, cx: &mut Context<Self>) {
        self.note = Some(Note { place, text, error, about, after: self.reads });
        cx.notify();
    }

    /// Retire la phrase dont l'état est dépassé.
    fn drop_stale_note(&mut self) {
        let stale = match self.note.as_ref().map(|n| &n.about) {
            None | Some(About::Gesture | About::Reading(_)) => false,
            Some(About::Message { host, session, after }) => self
                .host(host)
                .filter(|h| !h.remote.state().closed() && h.thread.as_deref() == Some(session))
                .is_none_or(|h| h.remote.shown_turn(session).is_some_and(|turn| turn > *after)),
            Some(About::Request { host, session, request, read }) => {
                let shown = self.host(host).filter(|h| !h.remote.state().closed() && h.thread.as_deref() == Some(session));
                shown.and_then(|h| h.remote.timeline(session)).is_none_or(|timeline| {
                    let since = |epoch: &str| read.as_ref().filter(|c| c.epoch == epoch).map_or(0, |c| c.seq);
                    let after = timeline.cursor().map_or(0, |c| since(&c.epoch));
                    // Une autre demande est arrivée, ou a été tranchée, depuis cette réponse.
                    timeline.events().iter().any(|e| e.seq > after && e.request_id.as_ref().is_some_and(|id| id != request))
                })
            }
            Some(About::Removed(device)) => self.overview.as_ref().is_some_and(|o| {
                !o.devices.iter().any(|d| d.view.device == *device && d.view.state != DeviceState::Active)
            }),
            Some(About::AllRemoved) => self.overview.as_ref().is_some_and(|o| {
                o.devices.iter().any(|d| d.view.state == DeviceState::Active)
                    || o.invitations.iter().any(|i| i.state == InvitationState::Pending)
            }),
        };
        if stale {
            self.note = None;
        }
    }

    /// Un code consommé, échu ou annulé quitte l'écran et la mémoire ; un lien fermé aussi.
    fn drop_spent_secrets(&mut self) {
        let Some(overview) = &self.overview else { return };
        let spent = self.invited.as_ref().is_some_and(|invited| {
            overview.invitations.iter().any(|i| i.id == invited.view.id && i.state != InvitationState::Pending)
        });
        let closed = self.shared.as_ref().is_some_and(|(_, link)| {
            overview.shares.iter().any(|s| s.id == link.share() && s.state != State::Active)
        });
        if spent {
            self.forget_code();
        }
        if closed {
            self.shared = None;
        }
    }

    fn forget_code(&mut self) {
        self.invited = None;
        self.code_expiry = None;
    }

    /// La phrase à montrer à cet endroit.
    pub fn note_at(&self, place: Place) -> Option<&Note> {
        self.note.as_ref().filter(|n| n.place == place)
    }

    pub fn is_busy(&self, what: &str) -> bool {
        self.busy.contains(what)
    }

    /// Exécute `work` hors du fil de l'interface, une seule fois à la fois par nom.
    fn work<T: Send + 'static>(
        &mut self,
        what: &str,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> bool {
        if !self.busy.insert(what.to_owned()) {
            return false;
        }
        cx.notify();
        let what = what.to_owned();
        cx.spawn(async move |this, cx| {
            let done = smol::unblock(work).await;
            let _ = this.update(cx, |n, cx| {
                n.busy.remove(&what);
                then(n, done, cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn receive(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Job(job) => {
                let (Some(source), Some(host)) = (self.source.clone(), self.sides.as_ref().map(|s| s.host.id().to_owned())) else {
                    return;
                };
                AgentsStore::global(cx).update(cx, |store, cx| source::run(job, &source, &host, store, cx));
            }
            Event::Host => {
                self.mark_followers();
                cx.notify();
                self.refresh(cx);
            }
            Event::Remote(host, signal) => self.signalled(host, signal, cx),
        }
    }

    // ---------- hôte ----------

    /// L'accès est-il ouvert maintenant ?
    pub fn is_open(&self) -> bool {
        self.sides.as_ref().is_some_and(|s| s.host.is_listening())
    }

    pub fn host_id(&self) -> Option<&str> {
        self.sides.as_ref().map(|s| s.host.id())
    }

    /// Les appareils qui suivent ce poste en ce moment : téléphones et autres copies d'Inser.
    pub fn followers(&self) -> impl Iterator<Item = &DeviceRow> {
        self.overview.iter().flat_map(|o| &o.devices).filter(|d| d.connected)
    }

    /// Demande aux réglages d'amener la liste des appareils sous les yeux.
    pub fn ask_devices(&mut self, cx: &mut Context<Self>) {
        self.devices_asked = true;
        cx.notify();
    }

    pub fn take_devices_asked(&mut self) -> bool {
        std::mem::take(&mut self.devices_asked)
    }

    /// Montre cet état de l'hôte. Il a pu être lu avant la dernière connexion ou coupure.
    fn show(&mut self, overview: Overview) {
        self.overview = Some(overview);
        self.mark_followers();
    }

    /// Relit qui suit ce poste, sans attendre le harness : une coupure se voit même s'il ne répond pas.
    fn mark_followers(&mut self) {
        let (Some(sides), Some(overview)) = (&self.sides, &mut self.overview) else { return };
        let followers = sides.host.followers();
        for row in &mut overview.devices {
            row.connected = row.view.state == DeviceState::Active && followers.contains(&row.view.device);
        }
    }

    fn copy_store(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(source), Some(sides)) = (&self.source, &self.sides) else { return false };
        let store = AgentsStore::global(cx);
        let client = current_harness_client(cx);
        source.update(sides.host.id(), client, store.read(cx))
    }

    fn store_changed(&mut self, cx: &mut Context<Self>) {
        // Accès fermé : aucun appareil ne regarde, rien n'est copié.
        if self.settling || !self.is_open() {
            return;
        }
        self.settling = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |n, cx| {
                n.settling = false;
                if n.copy_store(cx)
                    && let Some(sides) = &n.sides
                {
                    sides.host.poke();
                    // Sans appareil connecté, rien d'autre ne ferait relire ce que voit le propriétaire.
                    n.refresh(cx);
                }
            });
        })
        .detach();
    }

    /// Ouvre l'accès à cette machine. Le geste vaut jusqu'à [`Self::close`], relances comprises.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        if let Err(reason) = self.prepare(cx) {
            return self.fail(Place::Host, reason, cx);
        }
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.noted(Place::Host, AuditNoteEvent::AccessOpened, cx, move |n, cx| match host.start() {
            Ok(()) => n.refresh(cx),
            Err(reason) => n.fail(Place::Host, reason, cx),
        });
    }

    /// Ferme l'accès et coupe tout. Les associations et les liens restent, inactifs.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.note_closing(AuditNoteEvent::AccessClosed, cx);
        self.forget_code();
        self.shared = None;
        self.work("host", cx, move || (host.stop(), host.overview()), |n, (stopped, overview), cx| {
            n.show(overview);
            match stopped {
                Ok(()) => n.note = None,
                Err(reason) => n.fail(Place::Host, reason, cx),
            }
        });
    }

    /// Ouvre ou ferme la porte d'un iPhone simulé sur ce Mac. Une construction publiée n'en a pas.
    #[cfg(debug_assertions)]
    pub fn set_door(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.note = None;
        // Le code d'un téléphone porte l'adresse de la porte : il ne survit pas à sa fermeture.
        if self.invited.as_ref().is_some_and(|i| i.view.destination.client == ClientKind::Mobile) {
            self.forget_code();
        }
        self.work("door", cx, move || {
            let done = if open { host.open_door().map(drop) } else { host.close_door() };
            (done, host.overview())
        }, |n, (done, overview), cx| {
            n.show(overview);
            if let Err(reason) = done {
                n.fail(Place::Host, reason, cx);
            }
        });
    }

    /// Relit l'état de l'hôte.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        let read = self.reads + 1;
        let started = self.work("overview", cx, move || host.overview(), move |n, overview, cx| {
            n.show(overview);
            n.drop_spent_secrets();
            if n.note.as_ref().is_some_and(|note| note.after < read) {
                n.drop_stale_note();
            }
            if n.again.remove("overview") {
                n.refresh(cx);
            }
        });
        if started {
            self.reads = read;
        } else {
            self.again.insert("overview".into());
        }
    }

    /// Un accès aux projets choisis, en lecture, avec ou sans réponse ponctuelle. Le code n'est montré
    /// qu'ici et ne se retrouve pas.
    pub fn invite(&mut self, client: ClientKind, projects: BTreeSet<String>, operations: BTreeSet<Operation>, duration_ms: i64, cx: &mut Context<Self>) {
        if let Err(reason) = inser_core::policy::remote() {
            return self.fail(Place::Host, reason, cx);
        }
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        let invite = Invite {
            client,
            projects,
            operations,
            duration_ms,
            ttl_ms: inser_core::harness::attachment::pairing::INVITATION_MAX_MS,
        };
        self.note = None;
        self.noted(Place::Host, AuditNoteEvent::AccessInvited, cx, move |n, cx| {
            n.work("invite", cx, move || host.invite(invite), |n, invited, cx| match invited {
                Ok(invited) => {
                    n.show_code(invited, cx);
                    n.refresh(cx);
                }
                Err(code) => n.fail(Place::Host, invite_refusal(code).into(), cx),
            });
        });
    }

    /// Montre un code jusqu'à son usage, son annulation ou son échéance, même si rien d'autre ne bouge.
    fn show_code(&mut self, invited: Invited, cx: &mut Context<Self>) {
        let left = (invited.view.expires_at_ms - crate::now_ms()).max(0);
        self.invited = Some(Arc::new(invited));
        self.code_expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(left.unsigned_abs())).await;
            let _ = this.update(cx, |n, cx| {
                n.invited = None;
                n.refresh(cx);
                cx.notify();
            });
        }));
    }

    pub fn hide_code(&mut self, cx: &mut Context<Self>) {
        self.forget_code();
        cx.notify();
    }

    pub fn cancel_invitation(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.note = None;
        if self.invited.as_ref().is_some_and(|i| i.view.id == id) {
            self.forget_code();
        }
        if let Err(reason) = host.cancel(id) {
            self.fail(Place::Host, reason, cx);
        }
        self.refresh(cx);
    }

    /// Retire un appareil tout de suite, lecture en cours comprise.
    pub fn revoke(&mut self, device: &str, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        let device = device.to_owned();
        // Le retrait efface le nom : le lire avant.
        let called = self.called(&device);
        self.note = None;
        self.note_closing(AuditNoteEvent::AccessRevoked, cx);
        self.work(&format!("revoke:{device}"), cx, move || (host.revoke(&device), device), move |n, (revoked, device), cx| {
            match revoked {
                Ok(_) => {
                    let text = tr_format!("Access removed: {}", "Accès retiré : {}", called);
                    n.say(Place::Host, text, false, About::Removed(device), cx);
                }
                Err(reason) => n.fail(Place::Host, reason, cx),
            }
            n.refresh(cx);
        });
    }

    pub fn revoke_all(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.forget_code();
        self.note = None;
        self.note_closing(AuditNoteEvent::AccessRevoked, cx);
        self.work("revoke-all", cx, move || host.revoke_all(), |n, revoked, cx| {
            match revoked {
                Ok(()) => {
                    let text = tr("Every device and invitation was removed.", "Tous les appareils et invitations sont retirés.");
                    n.say(Place::Host, text.into(), false, About::AllRemoved, cx);
                }
                Err(reason) => n.fail(Place::Host, reason, cx),
            }
            n.refresh(cx);
        });
    }

    /// Le propriétaire a relu le fil : la décision incertaine a été prise, ou non.
    pub fn settle(&mut self, device: &str, key: &str, applied: bool, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        self.note = None;
        if let Err(reason) = host.settle(device, key, applied) {
            self.fail(Place::Host, reason, cx);
        }
        self.refresh(cx);
    }

    /// Comment nommer cet appareil dans une phrase : son nom s'il en a un, toujours son identifiant court.
    pub fn called(&self, device: &str) -> String {
        let name = self.overview.iter().flat_map(|o| &o.devices).find(|d| d.view.device == device).and_then(|d| d.name.as_deref());
        called(name, device)
    }

    // ---------- partage d'un fil ----------

    /// Ce que le lecteur recevrait du fil `session`, jusqu'au dernier tour fini. Relit le fil d'abord.
    pub fn preview(&self, session: &str, cx: &mut Context<Self>) -> Task<Result<Preview, String>> {
        let store = AgentsStore::global(cx);
        let read = store.update(cx, |s, cx| s.load_transcript(session, false, cx));
        let session = session.to_owned();
        let profile = self.profile.clone();
        cx.spawn(async move |_, cx| {
            read.await;
            let (capture, last, repo) = cx.update(|cx| {
                let store = store.read(cx);
                let Some(task) = store.tasks.get(&session) else {
                    return Err(tr("This thread is no longer here.", "Ce fil n'est plus là.").to_owned());
                };
                let entries = store.logs.get(&session).map(|l| l.entries.as_slice()).unwrap_or_default();
                let capture = Capture { session: session.clone(), title: store.title_of(&session), messages: messages_of(entries), attached: attached_in(entries) };
                let running = matches!(task.state, crate::harness::TaskState::Running | crate::harness::TaskState::Starting);
                // Le tour en cours peut encore changer : il n'est pas partagé.
                let last = capture.last_turn().saturating_sub(u32::from(running));
                Ok((capture, last, task.repo.clone()))
            })?;
            let profile = profile.map(|p| p.display().to_string()).unwrap_or_default();
            // Expurger un très long fil prend une demi-seconde : hors du fil de l'interface.
            let prepared = cx.background_spawn(async move { thread::prepare(&capture, last, &[&repo, &session, &profile]) }).await;
            prepared.map_err(|_| {
                tr(
                    "Nothing to share yet: this thread has no finished turn, or it is too long.",
                    "Rien à partager pour l'instant : ce fil n'a aucun tour fini, ou il est trop long.",
                )
                .to_owned()
            })
        })
    }

    /// Crée un lien vers la copie figée de `preview`.
    pub fn share(&mut self, preview: Preview, duration_ms: i64, cx: &mut Context<Self>) {
        if let Err(reason) = inser_core::policy::remote() {
            return self.fail(Place::Share, reason, cx);
        }
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        let session = preview.session.clone();
        self.note = None;
        self.noted(Place::Share, AuditNoteEvent::LinkShared, cx, move |n, cx| {
            n.work("share", cx, move || host.share(&preview, duration_ms), move |n, shared, cx| match shared {
                Ok(link) => {
                    n.shared = Some((session, link));
                    n.refresh(cx);
                }
                Err(Refusal::NoService) => n.fail(
                    Place::Share,
                    tr("Open access to this computer first.", "Ouvre d'abord l'accès à cet ordinateur.").into(),
                    cx,
                ),
                Err(refusal) => n.fail(Place::Share, refusal.to_string(), cx),
            });
        });
    }

    pub fn hide_link(&mut self, cx: &mut Context<Self>) {
        self.shared = None;
        cx.notify();
    }

    pub fn revoke_share(&mut self, share: &str, cx: &mut Context<Self>) {
        let Some(host) = self.sides.as_ref().map(|s| s.host.clone()) else { return };
        if self.shared.as_ref().is_some_and(|(_, link)| link.share() == share) {
            self.shared = None;
        }
        let share = share.to_owned();
        self.note = None;
        self.note_closing(AuditNoteEvent::AccessRevoked, cx);
        self.work(&format!("unshare:{share}"), cx, move || host.revoke_share(&share), |n, revoked, cx| {
            match revoked {
                Ok(_) => n.say(Place::Host, tr("Link revoked.", "Lien révoqué.").into(), false, About::Gesture, cx),
                Err(_) => n.fail(
                    Place::Host,
                    tr(
                        "The link is closed, but this could not be fully recorded. Try again.",
                        "Le lien est fermé, mais cela n'a pas pu être entièrement enregistré. Recommence.",
                    )
                    .into(),
                    cx,
                ),
            }
            n.refresh(cx);
        });
    }

    // ---------- appareil ----------

    /// Exécute `work` sur l'appareil, hors du fil de l'interface : une décision peut attendre l'autre
    /// copie longtemps, et ce fil ne prend jamais ce verrou. Le tuyau SSH vers `host` s'ouvre avant de le
    /// prendre : un ordinateur lent ou éteint ne retient pas les autres hôtes.
    fn on_device<T: Send + 'static>(
        &mut self,
        what: &str,
        host: Option<&str>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut Device) -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> bool {
        let Some((device, tunnels)) = self.sides.as_ref().map(|s| (s.device.clone(), s.tunnels.clone())) else { return true };
        let host = host.map(str::to_owned);
        let work = move || {
            if let Some(host) = &host {
                tunnels.warm(host);
            }
            let mut device = guard(&device);
            let done = work(&mut device);
            (done, Known::of(&device))
        };
        self.work(what, cx, work, move |n, (done, known), cx| {
            n.adopt(known);
            then(n, done, cx);
        })
    }

    /// Montre ce que l'appareil sait maintenant.
    fn adopt(&mut self, known: Known) {
        self.joining = known.joining;
        let mut read: HashMap<String, Vec<RequestView>> =
            self.hosts.drain(..).map(|h| (h.remote.host_id().to_owned(), h.requests)).collect();
        self.hosts = known
            .hosts
            .into_iter()
            .map(|host| {
                let id = host.remote.host_id();
                let thread = self.threads.get(id).cloned();
                // Une demande lue auparavant ne reste montrée que si son fil la dit encore ouverte.
                let live = thread.as_deref().and_then(|t| host.remote.timeline(t)).map(|t| t.active()).unwrap_or_default();
                let mut requests = read.remove(id).unwrap_or_default();
                requests.retain(|r| live.iter().any(|a| a.request_id == r.request_id && a.revision == r.revision));
                RemoteHost { thread, requests, ..host }
            })
            .collect();
    }

    pub fn host(&self, id: &str) -> Option<&RemoteHost> {
        self.hosts.iter().find(|h| h.remote.host_id() == id)
    }

    /// Dit pourquoi l'accès SSH saisi ne peut pas servir ; `true` s'il convient.
    pub fn accepts_ssh(&mut self, ssh: &str, cx: &mut Context<Self>) -> bool {
        check_ssh(ssh).map_err(|reason| self.fail(Place::Device, reason.explain(), cx)).is_ok()
    }

    /// Rejoint l'hôte d'un code collé. `ssh` : l'accès à son ordinateur quand ce n'est pas celui-ci.
    pub fn join(&mut self, code: &str, ssh: Option<&str>, cx: &mut Context<Self>) {
        self.note = None;
        if let Err(reason) = self.prepare(cx) {
            return self.fail(Place::Device, reason, cx);
        }
        let (code, ssh) = (code.to_owned(), ssh.map(str::to_owned));
        let join = move |device: &mut Device| {
            let paired = match &ssh {
                Some(ssh) => device.join_over_ssh(&code, ssh),
                None => device.join(&code),
            };
            paired.map(|p| p.host_id)
        };
        self.on_device("join", None, cx, join, Self::joined);
    }

    /// Relit le reçu d'une association interrompue. Ne réclame rien.
    pub fn resume_join(&mut self, cx: &mut Context<Self>) {
        self.on_device("join", None, cx, Device::resume_join, |n, joined, cx| {
            if let Some(joined) = joined {
                n.joined(joined.map(|p| p.host_id), cx);
            }
        });
    }

    fn joined(&mut self, joined: Result<String, JoinError>, cx: &mut Context<Self>) {
        match joined {
            Ok(host) => {
                let text = tr("Paired. Reading its threads…", "Associé. Lecture de ses fils…");
                self.say(Place::Device, text.into(), false, About::Reading(host.clone()), cx);
                self.sync(&host, cx);
                self.follow(&host, cx);
            }
            Err(reason) => self.fail(Place::Device, reason.explain(), cx),
        }
    }

    /// Relit un hôte, le fil ouvert ici et ses demandes.
    pub fn sync(&mut self, host: &str, cx: &mut Context<Self>) {
        let what = format!("sync:{host}");
        let (id, thread) = (host.to_owned(), self.threads.get(host).cloned());
        let read = move |device: &mut Device| {
            let sessions: Vec<&str> = thread.as_deref().into_iter().collect();
            let synced = device.sync(&id, &sessions);
            let active: Vec<String> = thread
                .as_deref()
                .filter(|_| synced.is_ok())
                .and_then(|t| device.remote(&id)?.timeline(t))
                .map(|t| t.active().iter().map(|a| a.request_id.clone()).collect())
                .unwrap_or_default();
            let requests: Vec<RequestView> = active.iter().filter_map(|r| device.request(&id, r).ok()).collect();
            (id, synced, requests)
        };
        let started = self.on_device(&what, Some(host), cx, read, |n, (id, synced, requests), cx| {
            if let Some(host) = n.hosts.iter_mut().find(|h| h.remote.host_id() == id) {
                host.requests = requests;
            }
            // Lu ou non, la ligne de l'hôte dit maintenant où il en est.
            if n.note.as_ref().is_some_and(|note| note.about == About::Reading(id.clone())) {
                n.note = None;
            }
            if synced.is_ok() {
                n.retries.remove(&id);
                n.drop_stale_note();
            } else if n.host(&id).is_none_or(|h| h.remote.state().closed()) {
                // L'accès est fini : l'avis d'une réponse citerait encore la demande de l'hôte.
                n.asked.remove(&id);
                n.drop_stale_note();
            }
            if n.again.remove(&format!("sync:{id}")) {
                n.sync(&id, cx);
            }
        });
        if !started {
            self.again.insert(what);
        }
    }

    /// Ouvre un fil de l'hôte ici, ou le referme avec `None`.
    pub fn show_thread(&mut self, host: &str, session: Option<&str>, cx: &mut Context<Self>) {
        match session {
            Some(session) => self.threads.insert(host.into(), session.into()),
            None => self.threads.remove(host),
        };
        if let Some(shown) = self.hosts.iter_mut().find(|h| h.remote.host_id() == host) {
            shown.thread = session.map(str::to_owned);
            shown.requests.clear();
        }
        self.drop_stale_note();
        cx.notify();
        if session.is_some() {
            self.sync(host, cx);
        }
    }

    /// Répond une fois, à la révision affichée.
    pub fn decide(&mut self, host: &str, view: &RequestView, decision: Decision, cx: &mut Context<Self>) {
        let (id, view) = (host.to_owned(), view.clone());
        self.note = None;
        let asked = Asked { session: view.session_id.clone(), request: view.request_id.clone(), summary: view.summary.clone() };
        self.asked.insert(id.clone(), asked);
        self.on_device("decide", Some(host), cx, move |d| (d.decide(&id, &view, decision), id), move |n, (answer, id), cx| {
            let answer = answer.map(|_| match decision {
                Decision::Allow => tr("Approved once", "Approuvé une fois"),
                Decision::Deny => tr("Denied", "Refusé"),
            });
            n.answered(&id, answer, cx);
            n.sync(&id, cx);
        });
    }

    /// Envoie un message au fil montré ici, à la suite de ce qui y est affiché. Le texte reste à la vue
    /// jusqu'à ce que l'hôte l'ait pris ([`Self::delivered`]).
    pub fn send(&mut self, host: &str, session: &str, text: String, cx: &mut Context<Self>) {
        let after = self.host(host).and_then(|h| h.remote.shown_turn(session)).unwrap_or(0);
        self.note = None;
        self.outgoing.insert(host.to_owned(), Outgoing { session: session.into(), after });
        let (id, session) = (host.to_owned(), session.to_owned());
        self.on_device("decide", Some(host), cx, move |d| (d.send(&id, &session, &text), id), |n, (sent, id), cx| {
            n.sent(&id, sent.map(drop), cx);
            n.sync(&id, cx);
        });
    }

    /// Combien de messages l'hôte a pris pour ce fil depuis l'ouverture d'Inser.
    pub fn delivered(&self, host: &str, session: &str) -> u64 {
        self.delivered.get(&(host.to_owned(), session.to_owned())).copied().unwrap_or(0)
    }

    /// Dit ce qu'est devenu un message.
    fn sent(&mut self, host: &str, sent: Result<(), Blocked>, cx: &mut Context<Self>) {
        let outgoing = self.outgoing.get(host).cloned();
        let about = outgoing.as_ref().map_or(About::Gesture, |o| About::Message {
            host: host.into(),
            session: o.session.clone(),
            after: o.after,
        });
        match sent {
            Ok(()) => {
                if let Some(o) = outgoing {
                    *self.delivered.entry((host.to_owned(), o.session)).or_default() += 1;
                }
                self.say(Place::Device, tr("Message sent.", "Message envoyé.").into(), false, about, cx);
            }
            Err(blocked) => self.say(Place::Device, blocked.explain(), true, about, cx),
        }
    }

    /// Relit le reçu d'une décision ou d'un message dont la réponse a été perdue.
    pub fn reconcile(&mut self, host: &str, cx: &mut Context<Self>) {
        let id = host.to_owned();
        self.note = None;
        let message = self.host(host).and_then(|h| h.remote.uncertain()).is_some_and(|p| p.operation == Operation::TurnSend);
        self.on_device("decide", Some(host), cx, move |d| (d.reconcile(&id), id), move |n, (answer, id), cx| {
            match answer {
                Some(answer) if message => n.sent(&id, answer.map(drop), cx),
                Some(answer) => n.answered(&id, answer.map(|_| tr("The host took this answer", "L'hôte a pris cette réponse")), cx),
                None => {}
            }
            n.sync(&id, cx);
        });
    }

    /// Dit ce qu'est devenue une réponse, en nommant sa demande.
    fn answered(&mut self, host: &str, answer: Result<&'static str, Blocked>, cx: &mut Context<Self>) {
        let read = |n: &Self, session: &str| n.host(host)?.remote.timeline(session)?.cursor().cloned();
        let asked = self.asked.get(host).cloned();
        let about = asked.as_ref().map_or(About::Gesture, |a| About::Request {
            host: host.into(),
            session: a.session.clone(),
            request: a.request.clone(),
            read: read(self, &a.session),
        });
        // Après une relance, seul le reçu reste : la demande n'a plus de nom ici.
        let named = asked.map(|a| a.summary).filter(|s| !s.trim().is_empty());
        let (text, error) = match (answer, named) {
            (Ok(done), Some(name)) => (tr_format!("{done}: {name}", "{done} : {name}"), false),
            (Ok(done), None) => (format!("{done}."), false),
            (Err(blocked), Some(name)) => (tr_format!("{name}: {}", "{name} : {}", blocked.explain()), true),
            (Err(blocked), None) => (blocked.explain(), true),
        };
        self.say(Place::Device, text, error, about, cx);
    }

    /// L'utilisateur a vérifié sur l'hôte lui-même.
    pub fn verified(&mut self, host: &str, cx: &mut Context<Self>) {
        let id = host.to_owned();
        self.on_device("decide", None, cx, move |d| d.verified(&id), |_, _, _| ());
    }

    /// Oublie un hôte ici. Son propriétaire voit encore cet appareil jusqu'à ce qu'il le retire.
    pub fn forget(&mut self, host: &str, cx: &mut Context<Self>) {
        if let Some(stop) = self.watching.remove(host) {
            stop.stop();
        }
        self.threads.remove(host);
        self.outgoing.remove(host);
        // Tout de suite, sans attendre une lecture en cours.
        if let Some(sides) = &self.sides {
            let (tunnels, id) = (sides.tunnels.clone(), host.to_owned());
            cx.background_executor().spawn(async move { tunnels.close(&id) }).detach();
        }
        let id = host.to_owned();
        self.on_device(&format!("forget:{host}"), None, cx, move |d| d.forget(&id), |n, forgotten, cx| {
            if let Err(reason) = forgotten {
                n.fail(Place::Device, reason, cx);
            }
        });
    }

    fn follow_all(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> =
            self.hosts.iter().filter(|h| !h.remote.state().closed()).map(|h| h.remote.host_id().to_owned()).collect();
        for host in open {
            self.sync(&host, cx);
            self.follow(&host, cx);
        }
    }

    /// Suit un hôte sur son propre fil d'exécution.
    fn follow(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some(device) = self.sides.as_ref().map(|s| s.device.clone()) else { return };
        let (events, id) = (self.events.clone(), host.to_owned());
        let stop = Stop::default();
        let until = stop.clone();
        let started = std::thread::Builder::new().name("inser-nearby-follow".into()).spawn(move || {
            let Some(watcher) = guard(&device).watcher(&id, until) else { return };
            watcher.run(|signal| {
                let _ = events.unbounded_send(Event::Remote(id.clone(), signal));
            });
        });
        if started.is_ok()
            && let Some(before) = self.watching.insert(host.to_owned(), stop)
        {
            before.stop();
        }
        cx.notify();
    }

    fn signalled(&mut self, host: String, signal: Signal, cx: &mut Context<Self>) {
        if !self.watching.contains_key(&host) {
            return;
        }
        self.sync(&host, cx);
        if signal == Signal::Changed {
            return;
        }
        // La ligne est finie : la relecture dit si l'accès l'est aussi. Sinon, suivre de nouveau.
        let wait = *self.retries.entry(host.clone()).and_modify(|w| *w = (*w * 2).min(RETRY_MAX)).or_insert(RETRY);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |n, cx| {
                let open = n.host(&host).is_some_and(|h| !h.remote.state().closed());
                if open && n.watching.contains_key(&host) {
                    n.follow(&host, cx);
                }
            });
        })
        .detach();
    }

    // ---------- lecteur ----------

    /// Ouvre un lien vers un fil partagé. Aucune association, aucune clé gardée.
    pub fn read(&mut self, text: &str, cx: &mut Context<Self>) {
        self.reader_check = None;
        let Some(link) = ThreadLink::parse(text) else {
            self.reading = None;
            return self.fail(
                Place::Reader,
                tr(
                    "This is not a link to a shared thread. Copy the whole link.",
                    "Ce n'est pas un lien vers un fil partagé. Copie le lien entier.",
                )
                .into(),
                cx,
            );
        };
        self.note = None;
        let reader = match self.reader.clone().map_or_else(Reader::new, Ok) {
            Ok(reader) => self.reader.insert(reader).clone(),
            Err(reason) => return self.fail(Place::Reader, reason.explain(), cx),
        };
        self.reading = Some(Reading { link: link.clone(), cover: None, pages: Vec::new(), ended: None });
        let target = link.clone();
        self.work(
            "read",
            cx,
            move || reader.open(&target).and_then(|cover| Ok((cover, reader.page(&target, 0)?))),
            move |n, read, cx| {
                let Some(reading) = n.reading.as_mut().filter(|r| r.link == link) else { return };
                match read {
                    Ok((cover, page)) => {
                        reading.cover = Some(cover);
                        reading.pages = vec![page];
                        n.check_reading(cx);
                    }
                    Err(reason) => reading.ended = Some(reason.explain()),
                }
            },
        );
    }

    /// Lit la page suivante du fil partagé.
    pub fn read_more(&mut self, cx: &mut Context<Self>) {
        let Some(reading) = self.reading.as_ref().filter(|r| r.ended.is_none()) else { return };
        let (link, index) = (reading.link.clone(), u32::try_from(reading.pages.len()).unwrap_or(u32::MAX));
        let (target, Some(reader)) = (link.clone(), self.reader.clone()) else { return };
        self.work("read", cx, move || reader.page(&target, index), move |n, read, _| {
            let Some(reading) = n.reading.as_mut().filter(|r| r.link == link) else { return };
            match read {
                Ok(page) => reading.pages.push(page),
                Err(reason) => reading.end(reason.explain()),
            }
        });
    }

    /// Un lien fermé pendant l'affichage efface ce qui est à l'écran.
    fn check_reading(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = self.reader.clone() else { return };
        self.reader_check = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(READER_CHECK).await;
                let Ok(Some(link)) = this.read_with(cx, |n, _| n.reading.as_ref().filter(|r| r.ended.is_none()).map(|r| r.link.clone()))
                else {
                    return;
                };
                let (target, reader) = (link.clone(), reader.clone());
                let Err(ReadError::Refused(refusal)) = smol::unblock(move || reader.open(&target)).await else {
                    continue;
                };
                let _ = this.update(cx, |n, cx| {
                    if let Some(reading) = n.reading.as_mut().filter(|r| r.link == link) {
                        reading.end(refusal.to_string());
                        cx.notify();
                    }
                });
                return;
            }
        }));
    }

    pub fn stop_reading(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        self.reader_check = None;
        cx.notify();
    }
}

impl Reading {
    fn end(&mut self, reason: String) {
        self.cover = None;
        self.pages.clear();
        self.ended = Some(reason);
    }

    /// Reste-t-il des pages à lire ?
    pub fn more(&self) -> bool {
        self.cover.as_ref().is_some_and(|c| (self.pages.len() as u32) < c.pages)
    }
}

/// Chaque ligne d'un fil avec son tour ; une ligne sans tour appartient au précédent.
fn turns_of(entries: &[Entry]) -> impl Iterator<Item = (u32, &Entry)> {
    entries.iter().scan(1, |turn, entry| {
        if let Some(own) = entry.turn.and_then(|t| u32::try_from(t).ok()).filter(|t| *t > 0) {
            *turn = own;
        }
        Some((*turn, entry))
    })
}

/// Le tour de chaque fichier ou image joint par l'utilisateur.
fn attached_in(entries: &[Entry]) -> Vec<u32> {
    turns_of(entries)
        .filter(|(_, entry)| entry.role == Role::User)
        .flat_map(|(turn, entry)| {
            let files = entry.content.iter().filter_map(Block::message_text).map(|text| split_attachments(text).1.len()).sum();
            std::iter::repeat_n(turn, files)
        })
        .collect()
}

/// Les messages d'un fil, sans raisonnement, outil, sortie ni avis.
fn messages_of(entries: &[Entry]) -> Vec<Message> {
    let mut messages = Vec::new();
    for (turn, entry) in turns_of(entries) {
        let author = match entry.role {
            Role::User => Author::User,
            Role::Assistant => Author::Agent,
            Role::Tool | Role::System => continue,
        };
        let text: Vec<&str> = entry.content.iter().filter_map(Block::message_text).filter(|t| !t.trim().is_empty()).collect();
        if !text.is_empty() {
            messages.push(Message { turn, author, text: text.join("\n\n") });
        }
    }
    messages
}

/// Combien de copies ont ouvert un lien.
pub fn opened_text(readers: u32) -> String {
    match readers {
        0 => tr("not opened yet", "pas encore ouvert").into(),
        1 => tr("opened by 1 copy", "ouvert par 1 copie").into(),
        n => tr_format!("opened by {n} copies", "ouvert par {n} copies"),
    }
}

/// Le reste d'une durée, pour une échéance : « encore 2 h ».
pub fn remaining(until_ms: i64, now_ms: i64) -> String {
    let minutes = (until_ms - now_ms).max(0) / 60_000;
    match (minutes / 1440, minutes / 60, minutes) {
        (days, ..) if days > 0 => tr_format!("{days} d left", "encore {days} j"),
        (_, hours, _) if hours > 0 => tr_format!("{hours} h left", "encore {hours} h"),
        (.., minutes) if minutes > 0 => tr_format!("{minutes} min left", "encore {minutes} min"),
        _ => tr("less than a minute left", "moins d'une minute").into(),
    }
}
