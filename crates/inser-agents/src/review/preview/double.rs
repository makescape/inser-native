//! Double synthétique du moteur d'aperçu (US23), pour les essais des vues et de la fiche : aucun
//! processus, réseau, socket ni fichier. Il implémente le contrat natif
//! [`RenderEngine`] / [`RenderProcess`] d'`inser_core::backend::preview` comme un petit navigateur
//! en mémoire : historique, saisie par page, taille, premier plan, garde de navigation (chaque
//! document passe par une requête suspendue), images PNG valides de 1 × 1 suivies d'un repère
//! lisible (`|adresse|saisie|largeur×hauteur`) que les décodeurs ignorent.
//!
//! [`FakeControl`] pilote le double depuis un essai : arrêt brutal d'un processus, événement
//! arbitraire (redirection, nouvelle fenêtre, plantage du rendu), serveur arrêté, échec de
//! lancement ; et relit les lancements, commandes et arrêts.
//!
//! US79 : chaque image du double est précédée de son relevé des champs
//! ([`EngineEvent::Fields`], même `ack`), comme avec le pilote réel. Par défaut le relevé est
//! celui d'une page sans champ, ce que sont les images synthétiques du double, et le double
//! annonce alors la capacité. [`FakeControl::set_fields`] change ce relevé ou le supprime
//! (`None` : ni relevé ni annonce).
//!
//! U79-B01 : une capture vérifiée ([`EngineCommand::Capture`]) rend la dernière image envoyée à
//! l'onglet avec le relevé qui l'accompagnait ; sans relevé, ou si l'essai l'a programmé
//! ([`FakeControl::set_capture_refusal`]), un refus.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(test)]
use inser_core::backend::preview::launch::{EngineSource, TrustedExecutable};
use inser_core::backend::preview::agent::{AgentError, AgentOp, AgentPage, AgentReply};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use inser_core::backend::preview::{
    CaptureRefusal, CapturedStill, EngineCapabilities, EngineCommand, EngineEvent, Key, LaunchSpec, RawElement, RawFieldSurvey, RenderEngine, RenderProcess, TabId,
    Viewport,
};

/// Une image PNG valide de 1 × 1 (RGBA transparente).
pub const PNG_1X1: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00,
    0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
    0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// Le repère d'une image du double (`|adresse|saisie|largeur×hauteur`), `None` pour une autre image.
pub fn frame_marker(png: &[u8]) -> Option<String> {
    png.strip_prefix(&PNG_1X1[..]).and_then(|tail| String::from_utf8(tail.to_vec()).ok())
}

#[derive(Default)]
struct Shared {
    launches: Vec<LaunchSpec>,
    shutdowns: Vec<TabId>,
    commands: Vec<(TabId, EngineCommand)>,
    live: HashMap<TabId, UnboundedSender<Option<EngineEvent>>>,
    /// Origines dont le serveur est arrêté : leurs documents échouent.
    down: HashSet<String>,
    /// DEV-INS-307 : origines qui répondent sans page (204).
    blank: HashSet<String>,
    fail_launch: Option<String>,
    next_request: u64,
    /// US24 : l'élément rapporté à la prochaine sélection.
    element: Option<RawElement>,
    /// US79 : le relevé qui précède chaque image (`None` : aucun relevé).
    fields: Option<RawFieldSurvey>,
    /// U79-B01 : la dernière image envoyée à chaque onglet et son relevé.
    last_frame: HashMap<TabId, (Vec<u8>, Option<RawFieldSurvey>)>,
    /// U79-B01 : le refus rendu aux prochaines captures vérifiées.
    capture_refusal: Option<CaptureRefusal>,
    /// DEV-INS-307 : les réponses des prochains gestes de l'agent ; vide : une page d'essai et des
    /// gestes réussis. `None` : le moteur ne répond pas.
    agent: std::collections::VecDeque<Option<Result<AgentReply, AgentError>>>,
}

impl Shared {
    fn new() -> Self {
        Self { fields: Some(RawFieldSurvey::default()), ..Self::default() }
    }
}

/// US79 : l'événement, précédé du relevé des champs s'il s'agit d'une image.
fn with_fields(fields: &Option<RawFieldSurvey>, event: EngineEvent) -> Vec<EngineEvent> {
    match (&event, fields) {
        (EngineEvent::Frame { ack, .. }, Some(survey)) => vec![EngineEvent::Fields { ack: *ack, survey: survey.clone() }, event],
        _ => vec![event],
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// L'origine `schéma://hôte:port` d'une adresse du double.
fn origin_of(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or_default())
}

/// Le moteur double. Ses garanties sont celles qu'on lui donne.
pub struct FakeEngine {
    #[cfg(test)]
    pub(super) launch_identity: Option<(EngineSource, TrustedExecutable)>,
    caps: EngineCapabilities,
    shared: Arc<Mutex<Shared>>,
}

/// DEV-INS-307 : l'onglet que l'agent pilote, sans relevé des serveurs ni agent.
pub fn open_driven(cx: &mut gpui_kit::App, task: &str, link: inser_core::session_panel::servers::VerifiedLink, ports: &[u16]) -> u64 {
    super::PreviewTabs::global(cx).update(cx, |p, cx| p.open_driven(task, link, None, ports.to_vec(), cx).0)
}

/// La télécommande du double, partagée avec l'essai.
#[derive(Clone)]
pub struct FakeControl {
    shared: Arc<Mutex<Shared>>,
}

impl FakeEngine {
    pub fn new(caps: EngineCapabilities) -> (Self, FakeControl) {
        let shared = Arc::new(Mutex::new(Shared::new()));
        (Self {
            #[cfg(test)]
            launch_identity: None,
            caps, shared: shared.clone(),
        }, FakeControl { shared })
    }

    /// Toutes les garanties d'US23.
    pub fn full() -> (Self, FakeControl) {
        Self::new(EngineCapabilities::full("fake"))
    }
}

impl FakeControl {
    pub fn launches(&self) -> Vec<LaunchSpec> {
        lock(&self.shared).launches.clone()
    }

    pub fn launches_of(&self, tab: TabId) -> Vec<LaunchSpec> {
        self.launches().into_iter().filter(|l| l.tab == tab).collect()
    }

    pub fn shutdowns(&self) -> Vec<TabId> {
        lock(&self.shared).shutdowns.clone()
    }

    /// Les commandes reçues par l'onglet `tab`, dans l'ordre.
    pub fn commands(&self, tab: TabId) -> Vec<EngineCommand> {
        lock(&self.shared).commands.iter().filter(|(t, _)| *t == tab).map(|(_, c)| c.clone()).collect()
    }

    /// Les onglets dont le processus vit.
    pub fn live(&self) -> Vec<TabId> {
        let mut live: Vec<TabId> = lock(&self.shared).live.keys().copied().collect();
        live.sort();
        live
    }

    /// Arrêt brutal du processus de `tab` (fin du flux d'événements).
    pub fn kill(&self, tab: TabId) {
        if let Some(tx) = lock(&self.shared).live.remove(&tab) {
            let _ = tx.unbounded_send(None);
        }
    }

    /// Un événement arbitraire du processus de `tab` ; une image est précédée de son relevé.
    pub fn emit(&self, tab: TabId, event: EngineEvent) {
        let mut s = lock(&self.shared);
        if let EngineEvent::Frame { png, .. } = &event {
            let fields = s.fields.clone();
            s.last_frame.insert(tab, (png.clone(), fields));
        }
        if let Some(tx) = s.live.get(&tab) {
            for event in with_fields(&s.fields, event) {
                let _ = tx.unbounded_send(Some(event));
            }
        }
    }

    /// US79 : le relevé des champs envoyé avant chaque image (`None` : aucun relevé, et la
    /// capacité n'est plus annoncée aux onglets ouverts ensuite).
    pub fn set_fields(&self, fields: Option<RawFieldSurvey>) {
        lock(&self.shared).fields = fields;
    }

    /// U79-B01 : les prochaines captures vérifiées sont refusées pour `refusal` (`None` : rendues).
    pub fn set_capture_refusal(&self, refusal: Option<CaptureRefusal>) {
        lock(&self.shared).capture_refusal = refusal;
    }

    /// DEV-INS-307 : la réponse du prochain geste de l'agent (`None` : le moteur se tait).
    pub fn answer_agent(&self, reply: Option<Result<AgentReply, AgentError>>) {
        lock(&self.shared).agent.push_back(reply);
    }

    /// Le serveur de `origin` s'arrête (`true`) ou repart.
    pub fn set_down(&self, origin: &str, down: bool) {
        let mut s = lock(&self.shared);
        if down {
            s.down.insert(origin.to_string());
        } else {
            s.down.remove(origin);
        }
    }

    /// Le serveur de `origin` répond sans page (`true`), ou en rend de nouveau.
    pub fn set_blank(&self, origin: &str, blank: bool) {
        let mut s = lock(&self.shared);
        if blank {
            s.blank.insert(origin.to_string());
        } else {
            s.blank.remove(origin);
        }
    }

    /// Les prochains lancements échouent avec ce message (`None` : réussissent).
    pub fn fail_launch(&self, error: Option<&str>) {
        lock(&self.shared).fail_launch = error.map(str::to_string);
    }

    /// US24 : l'élément que rapportera la prochaine sélection (`None` : inaccessible).
    pub fn set_element(&self, element: Option<RawElement>) {
        lock(&self.shared).element = element;
    }
}

impl RenderEngine for FakeEngine {
    #[cfg(test)]
    fn source(&self) -> Option<&EngineSource> {
        self.launch_identity.as_ref().map(|(source, _)| source)
    }

    fn capabilities(&self) -> EngineCapabilities {
        // US79 : le double annonce le relevé des champs tant qu'il en envoie un.
        let surveyed = lock(&self.shared).fields.is_some();
        self.caps.clone().with_field_survey(self.caps.field_survey || surveyed)
    }

    fn launch<'life0, 'async_trait>(
        &'life0 self,
        spec: LaunchSpec,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn RenderProcess>, String>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let shared = self.shared.clone();
        Box::pin(async move {
            let mut s = lock(&shared);
            s.launches.push(spec.clone());
            if let Some(error) = s.fail_launch.clone() {
                return Err(error);
            }
            let (tx, rx) = unbounded();
            let _ = tx.unbounded_send(Some(EngineEvent::Ready));
            s.live.insert(spec.tab, tx.clone());
            drop(s);
            let process = FakeProcess {
                #[cfg(test)]
                executable: self.launch_identity.as_ref().map(|(_, exe)| exe.clone()),
                tab: spec.tab,
                tx,
                rx,
                shared: shared.clone(),
                history: Vec::new(),
                at: 0,
                pending: HashMap::new(),
                viewport: spec.viewport,
                foreground: true,
            };
            Ok(Box::new(process) as Box<dyn RenderProcess>)
        })
    }
}

struct Page {
    url: String,
    typed: String,
}

struct FakeProcess {
    #[cfg(test)]
    executable: Option<TrustedExecutable>,
    tab: TabId,
    tx: UnboundedSender<Option<EngineEvent>>,
    rx: UnboundedReceiver<Option<EngineEvent>>,
    shared: Arc<Mutex<Shared>>,
    history: Vec<Page>,
    at: usize,
    pending: HashMap<String, String>,
    viewport: Viewport,
    foreground: bool,
}

impl FakeProcess {
    fn emit(&self, event: EngineEvent) {
        let _ = self.tx.unbounded_send(Some(event));
    }

    fn frame(&self) {
        if !self.foreground {
            return;
        }
        let Some(page) = self.history.get(self.at) else { return };
        let mut png = PNG_1X1.to_vec();
        png.extend_from_slice(format!("|{}|{}|{}x{}", page.url, page.typed, self.viewport.width, self.viewport.height).as_bytes());
        let fields = {
            let mut s = lock(&self.shared);
            let fields = s.fields.clone();
            s.last_frame.insert(self.tab, (png.clone(), fields.clone()));
            fields
        };
        for event in with_fields(&fields, EngineEvent::Frame { png, ack: 1 }) {
            self.emit(event);
        }
    }

    fn show(&self) {
        let Some(page) = self.history.get(self.at) else { return };
        self.emit(EngineEvent::Committed { url: page.url.clone() });
        self.emit(EngineEvent::History { can_go_back: self.at > 0, can_go_forward: self.at + 1 < self.history.len() });
        self.emit(EngineEvent::Loaded);
        self.frame();
    }

    fn page(&mut self) -> Option<&mut Page> {
        self.history.get_mut(self.at)
    }
}

impl RenderProcess for FakeProcess {
    #[cfg(test)]
    fn executable(&self) -> Option<&TrustedExecutable> {
        self.executable.as_ref()
    }

    fn send(&mut self, command: EngineCommand) -> Result<(), String> {
        let down = {
            let mut s = lock(&self.shared);
            s.commands.push((self.tab, command.clone()));
            s.down.clone()
        };
        match command {
            EngineCommand::Navigate(url) => {
                let request = {
                    let mut s = lock(&self.shared);
                    s.next_request += 1;
                    format!("req-{}", s.next_request)
                };
                self.pending.insert(request.clone(), url.clone());
                self.emit(EngineEvent::NavigationRequest { request, url, main_frame: true, redirect: false });
            }
            EngineCommand::Continue(request) => {
                let Some(url) = self.pending.remove(&request) else { return Ok(()) };
                if down.contains(&origin_of(&url)) {
                    self.emit(EngineEvent::LoadFailed { url, error: "net::ERR_CONNECTION_REFUSED".into() });
                    return Ok(());
                }
                if lock(&self.shared).blank.contains(&origin_of(&url)) {
                    self.emit(EngineEvent::NoPage { answered: true, kept: !self.history.is_empty() });
                    return Ok(());
                }
                if !self.history.is_empty() {
                    self.history.truncate(self.at + 1);
                }
                self.history.push(Page { url, typed: String::new() });
                self.at = self.history.len() - 1;
                self.show();
            }
            EngineCommand::Fail(request) => {
                if let Some(url) = self.pending.remove(&request) {
                    self.emit(EngineEvent::LoadFailed { url, error: "net::ERR_ABORTED".into() });
                }
            }
            EngineCommand::Back | EngineCommand::Forward => {
                let back = command == EngineCommand::Back;
                if back && self.at > 0 {
                    self.at -= 1;
                } else if !back && self.at + 1 < self.history.len() {
                    self.at += 1;
                }
                self.show();
            }
            EngineCommand::Reload => {
                let url = self.history.get(self.at).map(|p| p.url.clone());
                if let Some(url) = url {
                    if down.contains(&origin_of(&url)) {
                        self.emit(EngineEvent::LoadFailed { url, error: "net::ERR_CONNECTION_REFUSED".into() });
                        return Ok(());
                    }
                    if let Some(page) = self.page() {
                        page.typed.clear();
                    }
                    self.show();
                }
            }
            EngineCommand::Text(text) => {
                if let Some(page) = self.page() {
                    page.typed.push_str(&text);
                }
                self.frame();
            }
            EngineCommand::Key { key: Key::Space, modifiers } if !(modifiers.ctrl || modifiers.alt || modifiers.meta) => {
                if let Some(page) = self.page() {
                    page.typed.push(' ');
                }
                self.frame();
            }
            EngineCommand::Key { key: Key::Backspace, .. } => {
                if let Some(page) = self.page() {
                    page.typed.pop();
                }
                self.frame();
            }
            EngineCommand::Resize(viewport) => {
                self.viewport = viewport;
                self.frame();
            }
            EngineCommand::Foreground(foreground) => {
                self.foreground = foreground;
                self.frame();
            }
            EngineCommand::QueryFocus => self.emit(EngineEvent::Focus { editable: true, element: Some("input".into()) }),
            // US24 : l'élément programmé par l'essai (`FakeControl::set_element`), sinon rien.
            EngineCommand::Pick { id, .. } => {
                let element = lock(&self.shared).element.clone();
                self.emit(EngineEvent::Picked { id, element });
            }
            // U79-B01 : la dernière image et son relevé, sans mouvement, ou le refus programmé.
            EngineCommand::Capture { id } => {
                let outcome = {
                    let s = lock(&self.shared);
                    match (s.capture_refusal, s.last_frame.get(&self.tab)) {
                        (Some(refusal), _) => Err(refusal),
                        (None, Some((png, Some(survey)))) => Ok(CapturedStill { png: png.clone(), survey: RawFieldSurvey { moving: false, scrolled: None, ..survey.clone() } }),
                        (None, _) => Err(CaptureRefusal::Unsupported),
                    }
                };
                self.emit(EngineEvent::Captured { id, outcome });
            }
            // DEV-INS-307 : la réponse programmée, sinon une page d'essai ou un geste réussi.
            EngineCommand::Agent { id, op, .. } => {
                let answer = lock(&self.shared).agent.pop_front().unwrap_or_else(|| {
                    Some(Ok(match op {
                        AgentOp::Read { .. } => AgentReply::Page(AgentPage {
                            title: "Page d’essai".into(),
                            text: "- heading \"Page d’essai\" level=1\n- textbox \"E-mail\" @1\n- button \"Valider\" @2\n".into(),
                            next: None,
                        }),
                        _ => AgentReply::Done { area: Some((24.0, 96.0, 120.0, 32.0)) },
                    }))
                });
                if let Some(result) = answer {
                    self.emit(EngineEvent::AgentDone { id, result });
                }
            }
            EngineCommand::Scroll { .. } => self.frame(),
            EngineCommand::Key { .. } | EngineCommand::Click { .. } | EngineCommand::Move { .. } | EngineCommand::AckFrame(_) => {}
        }
        Ok(())
    }

    fn next_event<'life0, 'async_trait>(&'life0 mut self) -> Pin<Box<dyn Future<Output = Option<EngineEvent>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            match self.rx.next().await {
                Some(Some(event)) => Some(event),
                _ => None,
            }
        })
    }

    fn shutdown<'async_trait>(self: Box<Self>) -> Pin<Box<dyn Future<Output = ()> + Send + 'async_trait>>
    where
        Self: 'async_trait,
    {
        Box::pin(async move {
            let mut s = lock(&self.shared);
            s.live.remove(&self.tab);
            s.shutdowns.push(self.tab);
        })
    }
}
