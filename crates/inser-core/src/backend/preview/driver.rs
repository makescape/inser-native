//! L'hôte des onglets d'aperçu : un moteur injectable, une tâche par onglet, une file d'entrées
//! bornée et un état publié par `watch`. Aucun appel ne bloque le fil de l'interface : les
//! méthodes de [`PreviewTab`] déposent dans la file ou lisent le dernier état.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::agent::Leave;
use super::{
    launch, AgentError, AgentOp, AgentReply, Decision, EngineCapabilities, EngineCommand, EngineEvent, ExternalOpen, InputRefusal, OpenRefusal, PreviewInput, PreviewOrigin,
    PreviewStatus, Resume, TabId, TabSnapshot, TabState, UnavailableReason, Viewport, MAX_TABS, MAX_TABS_PER_SESSION, STILL_TIMEOUT,
};
use crate::i18n::tr;
use crate::session_panel::servers::VerifiedLink;

/// Délai pour qu'un moteur lancé soit prêt (cible attachée, garde active).
pub const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Délai de fermeture d'un onglet avant abandon de sa tâche.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// Entrées en attente par onglet ; au-delà, [`InputRefusal::Busy`].
const INPUT_QUEUE: usize = 64;
/// U23-A03 : une taille refusée par la file pleine du moteur est renvoyée pendant ce délai au plus.
pub const RESIZE_RETRY_TIMEOUT: Duration = Duration::from_secs(5);
/// U23-A03 : rythme de ces renvois.
const RESIZE_RETRY_EVERY: Duration = Duration::from_millis(100);

/// Ce qu'un lancement reçoit : rien d'autre que l'onglet, son profil vierge et sa taille.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub session: String,
    pub tab: TabId,
    /// Dossier de profil créé pour cet onglet, vide au premier lancement.
    pub profile: PathBuf,
    pub viewport: Viewport,
    pub reach: Reach,
}

/// Ce qu'un processus de rendu peut joindre, fixé à son lancement (DEV-INS-323).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Ce Mac seulement, avec l'hôte du lien vérifié.
    Local(String),
    /// Ces ports de ce Mac seulement, avec l'hôte du lien vérifié : l'onglet que l'agent pilote
    /// (DEV-INS-307). Aucun accord ne l'élargit.
    Servers(String, Vec<u16>),
    /// Tout le réseau, après l'accord donné pour cet onglet ([`PreviewTab::allow_outside`]).
    Anywhere,
}

/// Un processus de rendu détenu par un seul onglet.
#[async_trait]
pub trait RenderProcess: Send {
    /// Identité issue du lancement, pour les moteurs fournis par chemin.
    fn executable(&self) -> Option<&launch::TrustedExecutable> {
        None
    }
    /// Dépose une commande sans attendre.
    fn send(&mut self, command: EngineCommand) -> Result<(), String>;
    /// L'événement suivant ; `None` quand le processus a disparu. Doit pouvoir être annulé.
    async fn next_event(&mut self) -> Option<EngineEvent>;
    /// Arrête ce processus et ses descendants, jamais un autre processus.
    async fn shutdown(self: Box<Self>);
}

/// Un moteur de rendu local. L'hôte le fournit ; les tests passent un double.
#[async_trait]
pub trait RenderEngine: Send + Sync {
    fn capabilities(&self) -> EngineCapabilities;
    fn source(&self) -> Option<&launch::EngineSource> {
        None
    }
    /// Contrôle sur le runtime, jamais dans le rendu.
    fn check(&self) -> Result<(), UnavailableReason> {
        self.source().map_or(Ok(()), launch::EngineSource::check)
    }
    async fn launch(&self, spec: LaunchSpec) -> Result<Box<dyn RenderProcess>, String>;
}

/// Une demande d'ouverture depuis la fiche de session.
pub struct OpenRequest<'a> {
    pub session: &'a str,
    /// Lien relu par US22 au clic (`verify_server` ou `verify_manual`).
    pub link: &'a VerifiedLink,
    pub viewport: Viewport,
    pub now_ms: i64,
    /// Les ports des serveurs du fil, pour l'onglet que l'agent pilote ; `None` : l'onglet de
    /// l'utilisateur, qui joint ce Mac.
    pub servers: Option<&'a [u16]>,
}

#[derive(Default)]
struct Registry {
    next: u64,
    open: BTreeMap<String, BTreeSet<TabId>>,
}

fn lock(registry: &Mutex<Registry>) -> MutexGuard<'_, Registry> {
    registry.lock().unwrap_or_else(|e| e.into_inner())
}

fn release(registry: &Mutex<Registry>, session: &str, tab: TabId) {
    let mut r = lock(registry);
    if let Some(tabs) = r.open.get_mut(session) {
        tabs.remove(&tab);
        if tabs.is_empty() {
            r.open.remove(session);
        }
    }
}

/// Les onglets d'aperçu de toutes les sessions.
pub struct PreviewHost {
    engine: Result<Arc<dyn RenderEngine>, UnavailableReason>,
    profiles: PathBuf,
    reaped: Once,
    registry: Arc<Mutex<Registry>>,
    /// U79-B02 : borne de l'attente d'une capture fixe, dès sa demande.
    still_timeout: Duration,
    /// U23-A03 : borne du renvoi d'une taille refusée par la file pleine du moteur.
    resize_retry: Duration,
}

impl PreviewHost {
    /// `profiles` : dossier dédié aux profils éphémères (jamais un profil de l'utilisateur).
    pub fn new(engine: Result<Arc<dyn RenderEngine>, UnavailableReason>, profiles: PathBuf) -> Self {
        let host = Self { engine, profiles, reaped: Once::new(), registry: Arc::new(Mutex::new(Registry::default())),
            still_timeout: STILL_TIMEOUT, resize_retry: RESIZE_RETRY_TIMEOUT };
        if host.engine.as_ref().is_ok_and(|e| e.check().is_ok()) {
            host.reap_once();
        }
        host
    }

    // L'identité du profil peut manquer à la construction de l'hôte.
    fn reap_once(&self) {
        self.reaped.call_once(|| launch::reap(&self.profiles, Duration::from_secs(3600)));
    }

    /// U23-A03 : une autre borne pour le renvoi d'une taille refusée (tests).
    #[cfg(test)]
    pub(crate) fn with_resize_retry(mut self, bound: Duration) -> Self {
        self.resize_retry = bound;
        self
    }

    /// U79-B02 : une autre borne pour l'attente d'une capture fixe (tests).
    #[cfg(test)]
    pub(crate) fn with_still_timeout(mut self, bound: Duration) -> Self {
        self.still_timeout = bound;
        self
    }

    /// Le moteur et ses garanties, ou la raison du repli externe.
    pub fn availability(&self) -> Result<EngineCapabilities, UnavailableReason> {
        let engine = self.engine.as_ref().map_err(Clone::clone)?;
        let caps = engine.capabilities();
        match caps.missing() {
            Some(missing) => Err(UnavailableReason::Incompatible(missing)),
            None => Ok(caps),
        }
    }

    pub fn has_open_tabs(&self) -> bool {
        !lock(&self.registry).open.is_empty()
    }

    pub fn open_tabs(&self, session: &str) -> Vec<TabId> {
        lock(&self.registry).open.get(session).map(|t| t.iter().copied().collect()).unwrap_or_default()
    }

    /// Ouvre un onglet ; à appeler sur le runtime de `Core`.
    pub async fn open(&self, request: OpenRequest<'_>) -> Result<PreviewTab, OpenRefusal> {
        let (origin, start) = PreviewOrigin::from_link(request.link, request.session, request.now_ms)?;
        let engine = match (&self.engine, self.availability()) {
            (Ok(engine), Ok(_)) => Arc::clone(engine),
            (_, Err(reason)) => return Err(OpenRefusal::Unavailable { reason, external: ExternalOpen { url: start } }),
            (Err(reason), Ok(_)) => return Err(OpenRefusal::Unavailable { reason: reason.clone(), external: ExternalOpen { url: start } }),
        };
        if let Err(reason) = engine.check() {
            return Err(OpenRefusal::Unavailable { reason, external: ExternalOpen { url: start } });
        }
        self.reap_once();
        let tab = {
            let mut r = lock(&self.registry);
            let total: usize = r.open.values().map(BTreeSet::len).sum();
            let mine = r.open.get(request.session).map_or(0, BTreeSet::len);
            if total >= MAX_TABS || mine >= MAX_TABS_PER_SESSION {
                return Err(OpenRefusal::TooManyTabs);
            }
            r.next += 1;
            let tab = TabId(r.next);
            r.open.entry(request.session.to_string()).or_default().insert(tab);
            tab
        };
        let (profile, profile_lock) = match launch::leased_profile(&self.profiles, request.session, tab) {
            Ok(p) => p,
            Err(e) => {
                release(&self.registry, request.session, tab);
                return Err(OpenRefusal::Profile(e.to_string()));
            }
        };
        let host = origin.host().to_string();
        let ports = request.servers.map(|ports| {
            let mut ports = ports.to_vec();
            ports.push(origin.port());
            ports.sort_unstable();
            ports.dedup();
            ports
        });
        let mut state = TabState::new(request.session.to_string(), tab, origin, request.link.mode, start, request.viewport);
        if let Some(ports) = &ports {
            state.keep_to(ports.clone());
        }
        let reach = ports.map_or_else(|| Reach::Local(host.clone()), |ports| Reach::Servers(host.clone(), ports));
        // US24 : seules les capacités annoncées par ce moteur sont ouvertes à l'onglet.
        let caps = engine.capabilities();
        state.allow_proof(caps.element_selection, caps.diagnostics);
        // US79 : sans annonce, chaque image garde une couverture des champs incertaine.
        state.allow_fields(caps.field_survey);
        if caps.proof_checked_at_launch {
            // Fermées jusqu'à la démonstration par le processus lancé, et à chaque relance.
            state.require_proof_check();
        }
        let (publish, snapshot) = watch::channel(state.snapshot());
        let (control, inbox) = mpsc::channel(INPUT_QUEUE);
        let spec = LaunchSpec { session: request.session.to_string(), tab, profile, viewport: request.viewport, reach };
        let task = tokio::spawn(run(Task {
            engine,
            state,
            spec,
            inbox,
            publish,
            profile_lock,
            registry: self.registry.clone(),
            profiles: self.profiles.clone(),
            still_timeout: self.still_timeout,
            resize_retry: self.resize_retry,
        }));
        Ok(PreviewTab { id: tab, session: request.session.to_string(), control, snapshot, hold: Arc::default(), task: Some(task) })
    }
}

enum Control {
    Input(PreviewInput),
    Decide(u64, Decision),
    Resume,
    AllowOutside,
    ServerLost,
    /// DEV-INS-307 : un geste de l'agent et sa réponse.
    Agent(AgentOp, Leave, oneshot::Sender<Result<AgentReply, AgentError>>),
    Close,
}

/// Le geste de l'agent en cours : un seul à la fois, une seule réponse.
struct Asked {
    id: u64,
    acts: bool,
    until: Instant,
    reply: oneshot::Sender<Result<AgentReply, AgentError>>,
}

impl Asked {
    /// Le moteur ne répondra plus : une lecture n'a rien changé, une action est peut-être partie.
    fn lost(self) {
        let why = if self.acts { AgentError::Uncertain } else { AgentError::Frozen };
        let _ = self.reply.send(Err(why));
    }
}

/// La poignée d'un onglet pour la vue. La lâcher ferme l'onglet (moteur et profil), jamais le
/// serveur de développement.
pub struct PreviewTab {
    id: TabId,
    session: String,
    control: mpsc::Sender<Control>,
    snapshot: watch::Receiver<TabSnapshot>,
    /// Les changements de main ([`Leave::of`]).
    hold: Arc<AtomicU64>,
    task: Option<JoinHandle<()>>,
}

impl PreviewTab {
    pub fn id(&self) -> TabId {
        self.id
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    /// Le dernier état publié, sans attente.
    pub fn snapshot(&self) -> TabSnapshot {
        self.snapshot.borrow().clone()
    }

    /// Pour être réveillé à chaque changement (`changed().await`).
    pub fn subscribe(&self) -> watch::Receiver<TabSnapshot> {
        self.snapshot.clone()
    }

    fn post(&self, control: Control) -> Result<(), InputRefusal> {
        self.control.try_send(control).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => InputRefusal::Busy,
            mpsc::error::TrySendError::Closed(_) => InputRefusal::Closed,
        })
    }

    /// Dépose une entrée après les contrôles immédiats (bornes, état publié).
    pub fn send(&self, input: PreviewInput) -> Result<(), InputRefusal> {
        {
            let s = self.snapshot.borrow();
            gate(&s.status, &input)?;
            if !matches!(input, PreviewInput::Resize(_) | PreviewInput::Foreground(_)) {
                TabState::validate(&input, &s.viewport)?;
            }
            // U23-A02 : pas de sélection sur une image périmée ; l'onglet le vérifie aussi.
            if matches!(input, PreviewInput::Pick { .. }) && s.frame.is_some() && s.frame_is_stale {
                return Err(InputRefusal::StaleFrame);
            }
        }
        self.post(Control::Input(input))
    }

    /// Répond à la navigation suspendue `id`. Rend l'ouverture externe à présenter, une fois.
    pub fn decide(&self, id: u64, decision: Decision) -> Result<Option<ExternalOpen>, InputRefusal> {
        let pending = self.snapshot.borrow().pending.clone();
        let Some(pending) = pending.filter(|p| p.id == id) else { return Err(InputRefusal::StaleDecision) };
        self.post(Control::Decide(id, decision))?;
        Ok((decision == Decision::OpenExternally).then_some(ExternalOpen { url: pending.url }))
    }

    /// Reprise explicite d'un onglet figé : ne vise que cet onglet.
    pub fn resume(&self) -> Result<(), InputRefusal> {
        if !matches!(self.snapshot.borrow().status, PreviewStatus::Frozen(_)) {
            return Err(InputRefusal::NotFrozen);
        }
        self.post(Control::Resume)
    }

    /// L'accord de l'utilisateur pour joindre d'autres hôtes que ce Mac, jusqu'à la fermeture de
    /// l'onglet. Le moteur est relancé sur la même page : sa portée se fixe au lancement.
    pub fn allow_outside(&self) -> Result<(), InputRefusal> {
        gate(&self.snapshot.borrow().status, &PreviewInput::Reload)?;
        self.post(Control::AllowOutside)
    }

    /// DEV-INS-307 : la main de l'agent sur cet onglet. La garder n'empêche pas de le fermer.
    pub fn agent_hand(&self) -> AgentHand {
        AgentHand { control: self.control.clone(), snapshot: self.snapshot.clone(), hold: self.hold.clone() }
    }

    /// DEV-INS-307 : l'utilisateur prend la main (`true`) ou la rend. Un geste demandé avant et pas encore
    /// parti est abandonné, où qu'il attende : rien à transmettre, donc rien qui puisse se perdre.
    pub fn user_has_hand(&self, user: bool) {
        let _ = self.hold.try_update(Ordering::SeqCst, Ordering::SeqCst, |now| ((now % 2 == 1) != user).then_some(now + 1));
    }

    /// Le serveur ne répond plus d'après la fiche (US22) : l'image est figée.
    pub fn server_lost(&self) -> Result<(), InputRefusal> {
        self.post(Control::ServerLost)
    }

    /// Ferme l'onglet et attend la libération du moteur et du profil (bornée).
    pub async fn close(mut self) {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.control.send(Control::Close)).await;
        if let Some(task) = self.task.take() {
            let abort = task.abort_handle();
            if tokio::time::timeout(CLOSE_TIMEOUT, task).await.is_err() {
                // Le processus détenu est tué à sa libération (`kill_on_drop`).
                abort.abort();
            }
        }
    }
}

impl Drop for PreviewTab {
    fn drop(&mut self) {
        if self.task.is_some() {
            // La tâche se ferme aussi quand la file est lâchée.
            let _ = self.control.try_send(Control::Close);
        }
    }
}

/// DEV-INS-307 : la main de l'agent sur l'onglet qui lui est réservé. Tout passe par la même file
/// que l'utilisateur ; l'onglet fermé, chaque geste est refusé.
#[derive(Clone)]
pub struct AgentHand {
    control: mpsc::Sender<Control>,
    snapshot: watch::Receiver<TabSnapshot>,
    hold: Arc<AtomicU64>,
}

impl AgentHand {
    fn post(&self, control: Control) -> Result<(), InputRefusal> {
        self.control.try_send(control).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => InputRefusal::Busy,
            mpsc::error::TrySendError::Closed(_) => InputRefusal::Closed,
        })
    }

    pub fn snapshot(&self) -> TabSnapshot {
        self.snapshot.borrow().clone()
    }

    /// Aller à une adresse du fil, ou recharger.
    pub fn go(&self, input: PreviewInput) -> Result<(), AgentError> {
        self.post(Control::Input(input)).map_err(|refusal| if refusal == InputRefusal::Busy { AgentError::Busy } else { AgentError::Closed })
    }

    /// Un geste, dans l'onglet réservé à l'agent. Jamais rejoué : si sa
    /// réponse se perd, [`AgentError::Uncertain`] le dit.
    pub async fn act(&self, op: AgentOp) -> Result<AgentReply, AgentError> {
        // Lire ne gêne personne ; agir demande la main, ici puis au départ du geste.
        let leave = if matches!(op, AgentOp::Read { .. }) { Leave::default() } else { Leave::of(&self.hold).ok_or(AgentError::UserHasControl)? };
        let (reply, answer) = oneshot::channel();
        self.post(Control::Agent(op, leave, reply)).map_err(|refusal| match refusal {
            InputRefusal::Busy => AgentError::Busy,
            _ => AgentError::Closed,
        })?;
        answer.await.unwrap_or(Err(AgentError::Closed))
    }

    /// Attend que la page réponde, sans la toucher, `limit` au plus.
    pub async fn settled(&self, limit: Duration) -> Result<TabSnapshot, AgentError> {
        let mut state = self.snapshot.clone();
        let wait = async {
            loop {
                let now = state.borrow_and_update().clone();
                match now.status {
                    PreviewStatus::Live => return Ok(now),
                    PreviewStatus::Frozen(_) => return Err(AgentError::Frozen),
                    PreviewStatus::Closed => return Err(AgentError::Closed),
                    PreviewStatus::Starting | PreviewStatus::Loading | PreviewStatus::Blocked => {}
                }
                if state.changed().await.is_err() {
                    return Err(AgentError::Closed);
                }
            }
        };
        tokio::time::timeout(limit, wait).await.unwrap_or(Err(AgentError::Loading))
    }

    /// Une image neuve et vérifiée, chaque champ et chaque cadre non lu noircis. Une
    /// image dont la couverture n'est pas établie n'est pas rendue.
    pub async fn capture(&self, id: u64) -> Result<(Vec<u8>, u32, u32), AgentError> {
        let mut state = self.snapshot.clone();
        self.post(Control::Input(PreviewInput::Capture { id })).map_err(|_| AgentError::Busy)?;
        let wait = async {
            loop {
                let still = state.borrow_and_update().still.clone().filter(|s| s.id == id);
                if let Some(still) = still {
                    return still.outcome.map_err(|_| AgentError::Loading);
                }
                if state.changed().await.is_err() {
                    return Err(AgentError::Closed);
                }
            }
        };
        let frame = tokio::time::timeout(super::agent::AGENT_TIMEOUT, wait).await.unwrap_or(Err(AgentError::Loading))?;
        let bounds = (frame.width, frame.height);
        let mut masks = frame.fields.pixel_masks(bounds);
        masks.extend(frame.fields.open_frames(bounds, &[], None));
        if frame.fields.block(bounds, &masks, None).is_some() {
            return Err(AgentError::Loading);
        }
        super::proof::render_still(&frame.png, &masks, &[], None).map_err(|_| AgentError::Loading)
    }
}

/// Les contrôles qui ne dépendent que de l'état publié.
fn gate(status: &PreviewStatus, input: &PreviewInput) -> Result<(), InputRefusal> {
    match status {
        PreviewStatus::Closed => Err(InputRefusal::Closed),
        _ if matches!(input, PreviewInput::Resize(_) | PreviewInput::Foreground(_)) => Ok(()),
        PreviewStatus::Starting => Err(InputRefusal::Starting),
        PreviewStatus::Frozen(super::FreezeReason::NoPage) if matches!(input, PreviewInput::Navigate(_)) => Ok(()),
        PreviewStatus::Frozen(_) => Err(InputRefusal::Frozen),
        PreviewStatus::Blocked => Err(InputRefusal::DecisionPending),
        PreviewStatus::Loading | PreviewStatus::Live => Ok(()),
    }
}

struct Task {
    engine: Arc<dyn RenderEngine>,
    state: TabState,
    spec: LaunchSpec,
    inbox: mpsc::Receiver<Control>,
    profile_lock: std::fs::File,
    publish: watch::Sender<TabSnapshot>,
    registry: Arc<Mutex<Registry>>,
    profiles: PathBuf,
    still_timeout: Duration,
    resize_retry: Duration,
}

async fn launch_into(engine: &dyn RenderEngine, spec: &LaunchSpec, state: &mut TabState) -> Option<Box<dyn RenderProcess>> {
    let mut spec = spec.clone();
    spec.viewport = state.snapshot().viewport;
    match engine.launch(spec).await {
        Ok(p) => Some(p),
        Err(e) => {
            state.event(EngineEvent::StartFailed(e));
            None
        }
    }
}

/// Remplace le processus de l'onglet ; l'ancien est arrêté d'abord.
async fn relaunch(t: &mut Task, process: &mut Option<Box<dyn RenderProcess>>) {
    if let Some(old) = process.take() {
        old.shutdown().await;
    }
    *process = launch_into(&*t.engine, &t.spec, &mut t.state).await;
}

async fn next_event(process: &mut Option<Box<dyn RenderProcess>>) -> Option<EngineEvent> {
    match process {
        Some(p) => p.next_event().await,
        None => std::future::pending().await,
    }
}

async fn deadline_passed(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

// Distinguer le refus de provenance d'une erreur de file du processus.
fn checked_live<T>(engine: &dyn RenderEngine, process: Option<&mut (dyn RenderProcess + 'static)>,
    send: impl FnOnce(&mut dyn RenderProcess) -> T) -> Result<T, String>
{
    let unknown = || tr("Cannot verify the running engine", "Impossible de vérifier le moteur actif").to_string();
    let process = process.ok_or_else(unknown)?;
    if let Some(source) = engine.source() {
        let running = process.executable().ok_or_else(unknown)?.clone();
        // La publication d'autres racines attend le dépôt de la commande, comme pour exec.
        source.checked_for(Some(&running), |_| send(process)).map_err(|e| e.text())
    } else {
        engine.check().map_err(|e| e.text())?;
        Ok(send(process))
    }
}

async fn run(mut t: Task) {
    let mut process = launch_into(&*t.engine, &t.spec, &mut t.state).await;
    // Le premier plan demandé peut avoir été refusé. Ne le rétablir qu'à la
    // reprise autorisée, sans redémarrer un flux déjà visible.
    let mut visible = false;
    let mut deadline = process.is_some().then(|| Instant::now() + START_TIMEOUT);
    // U79-B02 : la capture fixe attendue et la fin de son attente, comptée dès sa demande.
    let mut still: Option<(u64, Instant)> = None;
    // U23-A03 : une taille refusée par la file pleine du moteur : le prochain renvoi et la fin des
    // renvois. Seule la dernière taille demandée est renvoyée ; acceptée par la file (ordonnée et
    // sûre), elle sera appliquée par le moteur.
    let mut resize_retry: Option<(Instant, Instant)> = None;
    let mut asked: Option<Asked> = None;
    let mut next_asked = 0;
    t.publish.send_replace(t.state.snapshot());
    loop {
        let mut from_input = false;
        let mut main = false;
        let commands = tokio::select! {
            control = t.inbox.recv() => match control {
                None | Some(Control::Close) => break,
                Some(Control::Input(input)) => {
                    from_input = true;
                    t.state.prepare_input(input).unwrap_or_default()
                }
                Some(Control::Decide(id, decision)) => match t.state.prepare_decision(id, decision) {
                    Ok((commands, _)) => commands,
                    Err(refusal) => { t.state.note_refusal(refusal); vec![] }
                },
                Some(Control::ServerLost) => { t.state.server_lost(); vec![] }
                Some(Control::Agent(op, leave, reply)) => {
                    let refusal = match t.state.status {
                        _ if !t.state.kept_to_servers() => Some(AgentError::Closed),
                        _ if asked.is_some() => Some(AgentError::Busy),
                        PreviewStatus::Closed => Some(AgentError::Closed),
                        PreviewStatus::Frozen(_) => Some(AgentError::Frozen),
                        PreviewStatus::Starting | PreviewStatus::Blocked => Some(AgentError::Loading),
                        PreviewStatus::Loading | PreviewStatus::Live => None,
                    };
                    if let Some(refusal) = refusal {
                        let _ = reply.send(Err(refusal));
                        continue;
                    }
                    next_asked += 1;
                    asked = Some(Asked { id: next_asked, acts: op.acts(), until: Instant::now() + super::agent::AGENT_TIMEOUT, reply });
                    vec![EngineCommand::Agent { id: next_asked, op, leave }]
                }
                Some(Control::AllowOutside) => {
                    // Un second clic arrive pendant la relance du premier : rien à refaire.
                    if let Err(refusal) = gate(&t.state.status, &PreviewInput::Reload) {
                        t.state.note_refusal(refusal);
                    } else if !t.state.outside.allowed && !t.state.kept_to_servers() {
                        t.spec.reach = Reach::Anywhere;
                        t.state.allow_outside();
                        t.publish.send_replace(t.state.snapshot());
                        resize_retry = None;
                        visible = false;
                        relaunch(&mut t, &mut process).await;
                        deadline = process.is_some().then(|| Instant::now() + START_TIMEOUT);
                    }
                    vec![]
                }
                Some(Control::Resume) => {
                    if !matches!(t.state.status, PreviewStatus::Frozen(_)) {
                        t.state.note_refusal(InputRefusal::NotFrozen);
                        t.publish.send_replace(t.state.snapshot());
                        continue;
                    }
                    if t.state.engine_running() {
                        let result = checked_live(&*t.engine, process.as_deref_mut(), |p| {
                            if !visible && t.state.focus.foreground {
                                p.send(EngineCommand::Foreground(true))?;
                                visible = true;
                            }
                            p.send(EngineCommand::Navigate(t.state.resume_url.clone()))
                        }).flatten();
                        if let Err(reason) = result {
                            // Le refus ne doit ni perdre la preuve, ni transformer le prochain
                            // essai en relance d'un autre moteur.
                            t.state.status = PreviewStatus::Frozen(super::FreezeReason::ResumeRefused(reason));
                        } else {
                            t.state.begin_navigation();
                        }
                        t.publish.send_replace(t.state.snapshot());
                        continue;
                    }
                    if let Err(reason) = t.engine.check() {
                        t.state.event(EngineEvent::StartFailed(reason.text()));
                        t.publish.send_replace(t.state.snapshot());
                        continue;
                    }
                    match t.state.resume() {
                        Ok(Resume::Commands(commands)) => commands,
                        Ok(Resume::Relaunch) => {
                            // Le nouveau processus reçoit la taille courante à `Ready`.
                            resize_retry = None;
                            visible = false;
                            relaunch(&mut t, &mut process).await;
                            deadline = process.is_some().then(|| Instant::now() + START_TIMEOUT);
                            vec![]
                        }
                        Err(refusal) => { t.state.note_refusal(refusal); vec![] }
                    }
                },
            },
            event = next_event(&mut process) => match event {
                Some(EngineEvent::AgentDone { id, result }) => {
                    if let Some(asked) = asked.take_if(|a| a.id == id) {
                        let _ = asked.reply.send(result);
                    }
                    continue;
                }
                Some(event) => {
                    let commands = t.state.prepare_event(event, &mut main);
                    if t.state.snapshot().status != PreviewStatus::Starting {
                        deadline = None;
                    }
                    commands
                }
                None => {
                    if let Some(gone) = process.take() {
                        gone.shutdown().await;
                    }
                    t.state.engine_lost();
                    if let Some(asked) = asked.take() {
                        asked.lost();
                    }
                    deadline = None;
                    resize_retry = None;
                    vec![]
                }
            },
            () = deadline_passed(deadline) => {
                deadline = None;
                if t.state.snapshot().status == PreviewStatus::Starting {
                    t.state.event(EngineEvent::StartFailed(tr("no answer from the engine", "aucune réponse du moteur").into()));
                }
                vec![]
            }
            () = deadline_passed(asked.as_ref().map(|a| a.until)) => {
                if let Some(asked) = asked.take() {
                    asked.lost();
                }
                vec![]
            }
            () = deadline_passed(still.map(|(_, at)| at)) => {
                if let Some((id, _)) = still.take() {
                    t.state.expire_still(id);
                }
                vec![]
            }
            () = deadline_passed(resize_retry.map(|(next, _)| next)) => vec![EngineCommand::Resize(t.state.viewport)],
        };
        let capture = |c: &EngineCommand| match c {
            EngineCommand::Capture { id } => Some(*id),
            _ => None,
        };
        let mut pending = commands.into_iter();
        let mut size_refused = false;
        if let Some(p) = process.as_mut() {
            for command in pending.by_ref() {
                let id = capture(&command);
                let agent = match &command {
                    EngineCommand::Agent { id, .. } => Some(*id),
                    _ => None,
                };
                let resize = matches!(command, EngineCommand::Resize(_));
                let navigation = command.navigates();
                let foreground = match &command {
                    EngineCommand::Foreground(on) => Some(*on),
                    _ => None,
                };
                let result = if navigation || matches!(command, EngineCommand::Continue(_))
                    || (from_input && matches!(command, EngineCommand::Foreground(true)))
                {
                    let paused = match &command {
                        EngineCommand::Continue(request) => Some(request.clone()),
                        _ => None,
                    };
                    match checked_live(&*t.engine, Some(&mut **p), |p| {
                        if foreground == Some(true) && visible { Ok(()) } else { p.send(command) }
                    }) {
                        Ok(sent) => sent,
                        Err(reason) => {
                            t.state.status = PreviewStatus::Frozen(super::FreezeReason::ResumeRefused(reason));
                            // Une navigation interceptée doit aussi être libérée côté moteur.
                            if let Some(Err(e)) = paused.map(|request| p.send(EngineCommand::Fail(request))) {
                                t.state.event(EngineEvent::Protocol(e));
                            }
                            break;
                        }
                    }
                } else {
                    p.send(command)
                };
                if let Err(e) = result {
                    t.state.event(EngineEvent::Protocol(e));
                    // U79-B02 : une capture refusée à l'envoi (`engine busy`) ne reviendra pas.
                    if let Some(id) = id {
                        t.state.expire_still(id);
                    }
                    if let Some(asked) = asked.take_if(|a| agent == Some(a.id)) {
                        let _ = asked.reply.send(Err(AgentError::Busy));
                    }
                    size_refused |= resize;
                    break;
                }
                if let Some(on) = foreground {
                    visible = on;
                }
                if navigation || main {
                    deadline = None;
                    t.state.begin_navigation();
                }
                if resize {
                    resize_retry = None;
                }
            }
        }
        // Les commandes jamais envoyées : une capture parmi elles se termine aussitôt ; une taille
        // parmi elles est renvoyée (U23-A03).
        for command in pending {
            match command {
                EngineCommand::Capture { id } => t.state.expire_still(id),
                EngineCommand::Resize(_) => size_refused = true,
                // Jamais envoyé : rien n'a pu se produire.
                EngineCommand::Agent { id, .. } => if let Some(asked) = asked.take_if(|a| a.id == id) {
                    let _ = asked.reply.send(Err(AgentError::Frozen));
                }
                _ => {}
            }
        }
        // U23-A03 : une taille refusée est renvoyée jusqu'à ce que la file l'accepte, bornée dans le
        // temps depuis le premier refus ; au-delà, l'image reste périmée et l'erreur visible.
        if size_refused && process.is_some() {
            let now = Instant::now();
            let until = resize_retry.map_or(now + t.resize_retry, |(_, until)| until);
            resize_retry = (now < until).then_some((now + RESIZE_RETRY_EVERY, until));
        }
        still = match (t.state.still_pending(), still) {
            (Some(id), Some((was, at))) if id == was => Some((was, at)),
            (Some(id), _) => Some((id, Instant::now() + t.still_timeout)),
            (None, _) => None,
        };
        t.publish.send_replace(t.state.snapshot());
    }
    if let Some(p) = process.take() {
        p.shutdown().await;
    }
    // Le profil vierge de l'onglet disparaît avec lui ; un échec reste visible dans l'état final.
    drop(t.profile_lock);
    if let Err(e) = launch::remove_profile(&t.profiles, &t.spec.profile) {
        t.state.event(EngineEvent::Protocol(e.to_string()));
    }
    t.state.close();
    t.publish.send_replace(t.state.snapshot());
    release(&t.registry, &t.spec.session, t.spec.tab);
}
