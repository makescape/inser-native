//! US23 · T113, T115 : les onglets d'aperçu d'une session, tenus par session sur le contrat natif
//! `inser_core::backend::preview` (moteur local hors processus, aucune webview). Contrat et
//! assemblage : `docs/apercu-session.md` (moteur) et `docs/onglet-apercu.md` (onglet et vue).
//!
//! - Hôte : un seul [`PreviewHost`], fourni par `inser-app` avec [`set_preview_host`]. Le
//!   remplacer ou le retirer (désactivation) ferme les onglets de l'ancien hôte : leurs moteurs et
//!   profils sont libérés, l'onglet reste dans la colonne, fermé, avec une réouverture explicite.
//! - Ouverture : [`open_verified`] depuis la fiche (US22), sur un [`VerifiedLink`] relu au clic.
//!   Le lien est revérifié ici (session, fraîcheur, boucle locale) avant tout lancement ; un lien
//!   refusé ne propose rien, pas même l'ouverture externe. Sans moteur utilisable, l'onglet montre
//!   le refus et propose l'ouverture externe identifiée, jamais automatique ([`PreviewTabs::open_external`]).
//! - Onglets : [`PreviewTabs`] associe chaque `ReviewTab::Preview { id }` à sa poignée
//!   [`PreviewTab`] et au dernier état publié. Fermer l'onglet ([`PreviewTabs::close`],
//!   [`PreviewTabs::reconcile`]) libère le moteur et le profil de cet onglet, jamais le serveur.
//!   Une réponse d'ouverture arrivée après une fermeture, un remplacement d'hôte ou une
//!   réouverture est libérée aussitôt (`attempt`, `epoch`).
//! - Premier plan : seul l'onglet montré par un panneau reçoit des images ([`PreviewTabs::show_in`]).
//! - Perte du serveur : le relevé US22 de la fiche ([`PreviewTabs::survey_seen`]) fige les
//!   aperçus vérifiés dont le processus a disparu ; une adresse manuelle (non attribuée) n'est
//!   jamais déduite d'un relevé.
//! - US24 ([`proof`]) : une preuve web par onglet ([`PreviewTabs::start_pick`],
//!   [`PreviewTabs::start_capture`], [`PreviewTabs::start_record`]), liée à la navigation et au
//!   brouillon de la session. [`element_selection_offered`] reste faux tant que le moteur ne
//!   l'annonce pas ; la capture et la prise animée n'utilisent que les images du moteur.

pub mod agent;
pub mod double;
pub mod proof;
pub mod settings;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use inser_core::backend::preview::{
    Decision, EngineCapabilities, ExternalOpen, FreezeReason, Generation, InputRefusal, OpenRefusal, OpenRequest, PreviewHost, PreviewInput, PreviewOrigin,
    PreviewStatus, PreviewTab, TabSnapshot, UnavailableReason, Viewport,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::session_panel::servers::{LinkMode, Ownership, Refusal, ServerTarget, Survey, SurveyRequest, VerifiedLink, confirm};
use crate::review::terminals::{TaskTerminals, servers::check_server};
use inser_ui::core::CoreHandle;

use crate::review::tabs::{ReviewTab, ReviewTabs};
use crate::store::AgentsStore;
use crate::thread::images::capture::Destination;
use proof::{ProofOffer, ProofStage, StartRefusal, WebProof};

/// US24 : intervalle de la minuterie d'un enregistrement (arrêt à 30 s, temps affiché).
pub const RECORDING_TICK: Duration = Duration::from_millis(250);

/// La taille demandée à l'ouverture, avant la première mesure de la vue.
pub const DEFAULT_VIEWPORT: Viewport = Viewport { width: 1024, height: 768, scale_percent: 100 };

// ---------- hôte injectable ----------

#[derive(Default)]
struct HostSlot {
    host: Option<Arc<PreviewHost>>,
    epoch: u64,
}

impl Global for HostSlot {}

/// Raccord d'`inser-app` : l'hôte des aperçus (`None` : aperçu intégré désactivé). Les onglets de
/// l'hôte précédent sont fermés et libérés ; ils restent réouvrables explicitement.
pub fn set_preview_host(cx: &mut App, host: Option<Arc<PreviewHost>>) {
    let slot = cx.default_global::<HostSlot>();
    slot.epoch += 1;
    slot.host = host;
    let epoch = slot.epoch;
    PreviewTabs::global(cx).update(cx, |p, cx| p.host_changed(epoch, cx));
}

fn host(cx: &App) -> (u64, Option<Arc<PreviewHost>>) {
    cx.try_global::<HostSlot>().map_or((0, None), |s| (s.epoch, s.host.clone()))
}

/// Le moteur et ses garanties, ou la raison du repli externe.
pub fn preview_availability(cx: &App) -> Result<EngineCapabilities, UnavailableReason> {
    if let Some(settings) = settings::PreviewSettings::get(cx) {
        settings.read(cx).status()?;
    }
    match host(cx).1 {
        Some(host) => host.availability(),
        None => Err(UnavailableReason::NotProvided),
    }
}

/// US24 : la sélection d'un élément peut être proposée (faux tant que le moteur ne l'annonce pas).
pub fn element_selection_offered(cx: &App) -> bool {
    preview_availability(cx).is_ok_and(|caps| caps.element_selection)
}

/// US24 : ce que le moteur courant permet de prouver ; `None` sans moteur utilisable.
pub fn proof_offer(cx: &App) -> Option<ProofOffer> {
    // Un changement de choix n'enlève aucune capacité au processus déjà ouvert.
    let host = host(cx).1?;
    let caps = if host.has_open_tabs() { host.availability() } else { preview_availability(cx) };
    caps.ok().map(|caps| ProofOffer::of(&caps))
}

/// Ce qui ouvre une adresse à la place du navigateur externe.
type Opener = Rc<dyn Fn(&str, &mut App)>;

/// Ouvre une adresse dans le navigateur externe (`cx.open_url`), sauf ouvreur injecté (essais).
#[derive(Clone)]
struct ExternalOpener(Opener);

impl Global for ExternalOpener {}

/// Remplace l'ouverture externe (essais : enregistrer au lieu d'ouvrir un navigateur).
pub fn set_external_opener(cx: &mut App, opener: Opener) {
    cx.set_global(ExternalOpener(opener));
}

fn open_external_url(url: &str, cx: &mut App) {
    match cx.try_global::<ExternalOpener>().cloned() {
        Some(opener) => (opener.0)(url, cx),
        None => cx.open_url(url),
    }
}

// ---------- point d'ouverture depuis la fiche ----------

/// Une cible vérifiée dans la fiche. Pour une reprise, le dossier, la session et
/// le terminal qui détenait l'écoute doivent toujours être les mêmes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ServerBinding {
    request: SurveyRequest,
    target: ServerTarget,
    store: gpui_kit::EntityId,
    epoch: u64,
}

impl ServerBinding {
    fn request(&self, cx: &mut App) -> Result<SurveyRequest, Refusal> {
        let agents = AgentsStore::try_global(cx).ok_or(Refusal::Gone)?;
        let task = &self.request.task_id;
        let s = agents.read(cx);
        if agents.entity_id() != self.store || s.epoch != self.epoch
            || s.bash_paths_remote() || s.released_copy(task).is_some()
        {
            return Err(Refusal::Replaced);
        }
        if !s.session_connected(task) {
            return Err(Refusal::Gone);
        }
        let owners = TaskTerminals::global(cx).read(cx).server_owners(task);
        if let Ownership::Terminal { owner } = self.target.ownership {
            let original = self.request.owners.iter().find(|t| t.key == owner).ok_or(Refusal::Replaced)?;
            if !owners.contains(original) {
                return Err(Refusal::Replaced);
            }
        }
        Ok(SurveyRequest { owners, ..self.request.clone() })
    }
}

/// Ouverture depuis une observation ou une adresse manuelle revérifiée par la fiche.
pub fn open_session_server(cx: &mut App, mut request: SurveyRequest, target: ServerTarget, mut link: VerifiedLink) {
    let Some(agents) = AgentsStore::try_global(cx) else { return };
    let task = request.task_id.clone();
    if task != link.task_id || link.process.is_some_and(|p| p != target.process) {
        return;
    }
    request.owners.retain(|t| target.ownership == Ownership::Terminal { owner: t.key });
    let server = ServerBinding { request, target, store: agents.entity_id(), epoch: agents.read(cx).epoch };
    if server.request(cx).is_err() {
        return;
    }
    link.process = Some(server.target.process);
    let id = PreviewTabs::global(cx).update(cx, |p, cx| p.open_bound(&task, link, Some(server), cx));
    show_tab(cx, &task, id);
}

enum ServerAction {
    Resume,
    Reopen,
    External(String),
    AllowOutside,
    Navigate(PreviewInput, Generation),
}

fn server_message(reason: &Refusal) -> String {
    match reason {
        Refusal::Replaced => tr(
            "The server or its terminal changed. Select the new server on the session card to open a fresh page.",
            "Le serveur ou son terminal a changé. Sélectionne le nouveau serveur dans la fiche de session pour ouvrir une nouvelle page.",
        ).into(),
        Refusal::Gone => tr(
            "Server unavailable. Resume when it returns or choose another server on the session card.",
            "Serveur indisponible. Attends son retour pour reprendre ou choisis un autre serveur dans la fiche de session.",
        ).into(),
        _ => reason.text(),
    }
}

/// Hôtes sans relevé de processus. La fiche de session passe toujours par
/// [`open_session_server`] pour que les reprises conservent leur vérification.
pub fn open_verified(cx: &mut App, task_id: &str, link: VerifiedLink) -> u64 {
    let id = PreviewTabs::global(cx).update(cx, |p, cx| p.open_link(task_id, link, cx));
    show_tab(cx, task_id, id);
    id
}

fn show_tab(cx: &mut App, task_id: &str, id: u64) {
    ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, ReviewTab::Preview { id }, cx));
    if let Some(store) = AgentsStore::try_global(cx)
        && store.read(cx).tasks.contains_key(task_id)
    {
        store.update(cx, |s, cx| s.set_session_context(task_id, true, cx));
    }
}

/// L'adresse à charger pour un texte saisi dans la barre : un chemin (`/…`) reste dans l'origine,
/// une adresse sans schéma reçoit `http://`. Le moteur décide ensuite (origine admise ou décision).
pub fn address_target(text: &str, origin: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        None
    } else if text.starts_with('/') {
        Some(format!("{origin}{text}"))
    } else if text.contains("://") {
        Some(text.to_string())
    } else {
        Some(format!("http://{text}"))
    }
}

/// L'origine `schéma://hôte:port` d'une adresse, comme [`VerifiedLink::origin`].
fn origin_of(url: &str) -> String {
    VerifiedLink { url: url.to_string(), mode: LinkMode::Manual, task_id: String::new(), process: None, checked_at_ms: 0 }.origin()
}

// ---------- onglets ----------

/// Pourquoi un onglet est fermé alors qu'il reste dans la colonne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// L'hôte a été remplacé ou l'aperçu intégré désactivé.
    HostChanged,
    /// Le moteur de l'onglet s'est fermé de lui-même.
    Ended,
}

impl CloseReason {
    pub fn text(self) -> &'static str {
        match self {
            Self::HostChanged => tr(
                "The preview engine changed or was turned off. Reopen to continue.",
                "Le moteur d’aperçu a changé ou a été désactivé. Rouvre l’aperçu pour continuer.",
            ),
            Self::Ended => tr("This preview was closed. Reopen to continue.", "Cet aperçu a été fermé. Rouvre-le pour continuer."),
        }
    }
}

/// Où en est un onglet d'aperçu.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewPhase {
    /// L'hôte prépare le profil et lance le moteur.
    Opening,
    /// La poignée vit ; l'état est dans [`PreviewEntry::snapshot`].
    Open,
    /// Rien n'a été lancé : lien refusé ou moteur indisponible.
    Refused(OpenRefusal),
    Closed(CloseReason),
}

/// Un onglet d'aperçu et sa poignée.
pub struct PreviewEntry {
    id: u64,
    task_id: String,
    link: VerifiedLink,
    server: Option<ServerBinding>,
    recheck: Option<Task<()>>,
    server_problem: Option<Refusal>,
    phase: PreviewPhase,
    snapshot: Option<TabSnapshot>,
    notice: Option<InputRefusal>,
    viewport: Viewport,
    foreground: bool,
    /// L'hôte de la poignée.
    epoch: u64,
    /// L'ouverture en cours ou retenue : une réponse d'une autre est libérée.
    attempt: u64,
    /// Navigations suspendues déjà décidées (aucun second effet).
    decided: HashSet<u64>,
    /// DEV-INS-323 : hôtes bloqués déjà vus par l'utilisateur ; un nouveau rouvre l'avis.
    outside_seen: usize,
    /// DEV-INS-307 : téléchargements refusés déjà vus ; un nouveau rouvre l'avis.
    downloads_seen: u64,
    /// DEV-INS-307 : le tour de l'agent court ; à sa fin, son serveur est relu.
    working: bool,
    after_turn: Option<Task<()>>,
    handle: Option<PreviewTab>,
    _watch: Option<Task<()>>,
    /// US24 : la preuve en préparation, libérée avec l'onglet.
    proof: Option<WebProof>,
    proof_timer: Option<Task<()>>,
    /// DEV-INS-307 : l'agent pilote cet onglet ; `None` : celui de l'utilisateur.
    driven: Option<agent::Driven>,
}

impl PreviewEntry {
    /// DEV-INS-307 : l'agent pilote cet onglet.
    pub fn driven(&self) -> Option<&agent::Driven> {
        self.driven.as_ref()
    }

    /// US24 : la preuve en préparation.
    pub fn proof(&self) -> Option<&WebProof> {
        self.proof.as_ref()
    }

    /// US24 : un enregistrement est en cours (la saisie au clavier est suspendue).
    pub fn recording(&self) -> bool {
        self.proof.as_ref().is_some_and(|p| *p.stage() == ProofStage::Recording)
    }

    /// US24 : le prochain clic dans la page désigne un élément.
    pub fn picking(&self) -> bool {
        self.proof.as_ref().is_some_and(|p| matches!(p.stage(), ProofStage::Picking { .. }))
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn link(&self) -> &VerifiedLink {
        &self.link
    }

    /// L'origine admise de l'onglet.
    pub fn origin(&self) -> String {
        self.link.origin()
    }

    pub fn phase(&self) -> &PreviewPhase {
        &self.phase
    }

    /// Le dernier état publié par le moteur (gardé après une fermeture, image signalée figée).
    pub fn snapshot(&self) -> Option<&TabSnapshot> {
        self.snapshot.as_ref()
    }

    /// Le dernier refus d'une action de la vue.
    pub fn notice(&self) -> Option<InputRefusal> {
        match self.notice {
            Some(InputRefusal::Frozen) if self.server_problem.is_some() || self.recheck.is_some() => None,
            // Une entrée acceptée, puis abandonnée avant d'atteindre la page.
            None => self.snapshot.as_ref().and_then(|s| s.refusal).filter(|r| matches!(r, InputRefusal::Moved | InputRefusal::Busy)),
            notice => notice,
        }
    }

    /// DEV-INS-323 : l'avis « page bloquée », tant qu'il n'est ni masqué ni levé par un accord.
    pub fn outside_notice(&self) -> Option<String> {
        let blocked = &self.snapshot.as_ref()?.outside.blocked;
        let first = blocked.get(self.outside_seen).or(blocked.first()).filter(|_| blocked.len() > self.outside_seen)?;
        Some(match blocked.len() - 1 {
            0 => tr_format!("Blocked: this page tried to reach {first}.", "Bloqué : cette page a voulu joindre {first}."),
            1 => tr_format!("Blocked: this page tried to reach {first} and 1 other site.", "Bloqué : cette page a voulu joindre {first} et 1 autre site."),
            n => tr_format!("Blocked: this page tried to reach {first} and {n} other sites.", "Bloqué : cette page a voulu joindre {first} et {n} autres sites."),
        })
    }

    /// DEV-INS-307 : l'avis « téléchargement refusé », tant qu'il n'est pas masqué et que sa page est là.
    pub fn download_notice(&self) -> Option<String> {
        let outcomes = &self.snapshot.as_ref()?.outcomes;
        let file = outcomes.file.as_deref().filter(|_| outcomes.downloads > self.downloads_seen)?;
        Some(if file.is_empty() {
            tr("Download blocked. The preview never saves files.", "Téléchargement bloqué. L’aperçu n’enregistre aucun fichier.").into()
        } else {
            tr_format!("Download blocked: {file}. The preview never saves files.", "Téléchargement bloqué : {file}. L’aperçu n’enregistre aucun fichier.")
        })
    }

    pub fn server_notice(&self) -> Option<String> {
        if self.recheck.is_some() {
            Some(tr("Checking the server…", "Vérification du serveur…").into())
        } else {
            self.server_problem.as_ref().map(server_message)
        }
    }

    pub fn server_replaced(&self) -> bool {
        self.server_problem == Some(Refusal::Replaced)
    }

    pub fn checking_server(&self) -> bool {
        self.recheck.is_some()
    }

    fn server_lost(&mut self, reason: Refusal) {
        self.recheck = None;
        // Une lecture vide après un remplacement n'autorise pas à nouveau l'ancienne URL.
        if !self.server_replaced() {
            self.server_problem = Some(reason);
        }
        self.notice = None;
        if let Some(handle) = &self.handle {
            let _ = handle.server_lost();
        }
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn foreground(&self) -> bool {
        self.foreground
    }

    /// L'ouverture externe proposée quand le moteur manque : seulement après un lien admis.
    pub fn external(&self) -> Option<&ExternalOpen> {
        match &self.phase {
            PreviewPhase::Refused(OpenRefusal::Unavailable { external, .. }) => Some(external),
            _ => None,
        }
    }

    /// L'adresse qu'ouvrirait le bouton « navigateur externe » : la page courante (toujours dans
    /// l'origine admise), l'adresse du repli quand le moteur manque ; rien pour un lien refusé.
    pub fn external_url(&self) -> Option<String> {
        if self.server_replaced() {
            return None;
        }
        match &self.phase {
            PreviewPhase::Refused(_) => self.external().map(|e| e.url.clone()),
            _ => {
                let url = self.snapshot.as_ref().map_or_else(|| self.link.url.clone(), |s| s.url.clone());
                (origin_of(&url) == self.origin()).then_some(url)
            }
        }
    }

    /// L'onglet peut être rouvert (fermé, refusé, ou moteur fermé).
    pub fn reopenable(&self) -> bool {
        match &self.phase {
            PreviewPhase::Closed(_) | PreviewPhase::Refused(_) => true,
            PreviewPhase::Open => self.snapshot.as_ref().is_some_and(|s| s.status == PreviewStatus::Closed),
            PreviewPhase::Opening => false,
        }
    }
}

/// Les onglets d'aperçu de toutes les sessions.
#[derive(Default)]
pub struct PreviewTabs {
    entries: BTreeMap<u64, PreviewEntry>,
    next: u64,
    /// Fermetures en cours sur le runtime de `Core`.
    closing: usize,
    /// Ce que montre chaque panneau ([`PreviewTabs::show_in`]).
    viewers: std::collections::HashMap<u64, (String, Option<u64>)>,
    /// US24 : horloge des preuves (ms Unix), injectable pour les essais.
    clock: Option<Rc<dyn Fn() -> i64>>,
    /// DEV-INS-307 : les gestes montrés, pour n'effacer que le sien.
    gestures: u64,
    /// DEV-INS-307 : le store dont les tours sont suivis.
    turns: Option<(gpui_kit::EntityId, gpui_kit::Subscription)>,
}

struct PreviewTabsGlobal(Entity<PreviewTabs>);
impl Global for PreviewTabsGlobal {}

impl PreviewTabs {
    /// Le store global (créé au besoin).
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<PreviewTabsGlobal>() {
            return g.0.clone();
        }
        let store = cx.new(|_| Self::default());
        cx.set_global(PreviewTabsGlobal(store.clone()));
        store
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<PreviewTabsGlobal>().map(|g| g.0.clone())
    }

    pub fn entry(&self, id: u64) -> Option<&PreviewEntry> {
        self.entries.get(&id)
    }

    /// Tous les onglets : (session, onglet).
    pub fn ids(&self) -> impl Iterator<Item = (&str, u64)> {
        self.entries.values().map(|e| (e.task_id.as_str(), e.id))
    }

    /// Les onglets d'aperçu de `task_id`.
    pub fn tabs_of(&self, task_id: &str) -> Vec<u64> {
        self.entries.values().filter(|e| e.task_id == task_id).map(|e| e.id).collect()
    }

    /// Fermetures de moteur pas encore terminées.
    pub fn closing(&self) -> usize {
        self.closing
    }

    /// Ouvre `link` pour `task_id` : l'onglet de la même origine déjà ouvert est montré, un onglet
    /// fermé ou refusé de cette origine est rouvert ; sinon un nouvel onglet.
    pub fn open_link(&mut self, task_id: &str, link: VerifiedLink, cx: &mut Context<Self>) -> u64 {
        self.open_bound(task_id, link, None, cx)
    }

    fn open_bound(&mut self, task_id: &str, link: VerifiedLink, server: Option<ServerBinding>, cx: &mut Context<Self>) -> u64 {
        let origin = link.origin();
        // L'onglet de l'agent reste à lui : l'utilisateur ouvre le sien, avec son propre profil.
        let same = self.entries.values().find(|e| e.driven.is_none() && e.task_id == task_id && link.task_id == task_id && e.origin() == origin).map(|e| e.id);
        if let Some(id) = same {
            let entry = self.entries.get_mut(&id).expect("onglet trouvé");
            if entry.server.is_some() && server.is_none() {
                return id;
            }
            // Le clic sur un nouveau serveur conserve l'onglet de la colonne mais
            // jamais l'ancienne page, son historique, ses paramètres ou son profil.
            let replaced = entry.link.process != link.process || entry.server != server;
            entry.link = link;
            entry.server = server;
            entry.recheck = None;
            entry.server_problem = None;
            if replaced || entry.reopenable() {
                self.start(id, cx);
            } else if entry.snapshot.as_ref().is_some_and(|s| matches!(s.status, PreviewStatus::Frozen(_))) {
                let _ = self.resume_checked(id, cx);
            } else if entry.foreground && let Some(handle) = &entry.handle {
                // Sans changement de volet, show_in ne redemanderait pas le premier plan.
                entry.notice = handle.send(PreviewInput::Foreground(true)).err();
                cx.notify();
            }
            return id;
        }
        let id = self.insert(task_id, link, server, None);
        self.start(id, cx);
        id
    }

    /// Un onglet neuf, pas encore lancé.
    fn insert(&mut self, task_id: &str, link: VerifiedLink, server: Option<ServerBinding>, driven: Option<agent::Driven>) -> u64 {
        self.next += 1;
        let id = self.next;
        self.entries.insert(id, PreviewEntry {
            id,
            task_id: task_id.to_string(),
            link,
            server,
            recheck: None,
            server_problem: None,
            phase: PreviewPhase::Opening,
            snapshot: None,
            notice: None,
            viewport: DEFAULT_VIEWPORT,
            foreground: true,
            epoch: 0,
            attempt: 0,
            decided: HashSet::new(),
            outside_seen: 0,
            downloads_seen: 0,
            working: false,
            after_turn: None,
            handle: None,
            _watch: None,
            proof: None,
            proof_timer: None,
            driven,
        });
        id
    }

    /// Réouverture explicite (fermé, refusé) ; `false` : rien à rouvrir.
    pub fn reopen(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        if !self.entries.get(&id).is_some_and(PreviewEntry::reopenable) {
            return false;
        }
        if !self.recheck(id, ServerAction::Reopen, cx) {
            self.start(id, cx);
        }
        true
    }

    /// Revérifie le lien, puis lance l'ouverture sur le runtime de `Core`.
    fn start(&mut self, id: u64, cx: &mut Context<Self>) {
        let (epoch, host) = host(cx);
        let host = host.filter(|_| cx.has_global::<CoreHandle>());
        let now_proof = self.now();
        let Some(entry) = self.entries.get_mut(&id) else { return };
        let old = entry.handle.take();
        entry.recheck = None;
        entry.server_problem = None;
        // US24 : un nouveau moteur est une autre page ; la preuve en cours ne la suit pas.
        Self::proof_tab_closed(entry, now_proof);
        entry.attempt += 1;
        entry._watch = None;
        entry.snapshot = None;
        entry.notice = None;
        entry.decided.clear();
        entry.outside_seen = 0;
        entry.downloads_seen = 0;
        entry.after_turn = None;
        let now = crate::now_ms();
        let refused = match (PreviewOrigin::from_link(&entry.link, &entry.task_id, now), &host) {
            (Err(refusal), _) => Some(refusal),
            (Ok((_, start)), None) => Some(OpenRefusal::Unavailable { reason: UnavailableReason::NotProvided, external: ExternalOpen { url: start } }),
            (Ok((_, start)), Some(host)) => {
                host.availability().err().map(|reason| OpenRefusal::Unavailable { reason, external: ExternalOpen { url: start } })
            }
        };
        let request = match (refused, host) {
            (Some(refusal), _) => {
                entry.phase = PreviewPhase::Refused(refusal);
                None
            }
            (None, Some(host)) => {
                entry.phase = PreviewPhase::Opening;
                entry.epoch = epoch;
                Some((host, entry.task_id.clone(), entry.link.clone(), entry.viewport, entry.attempt, entry.driven.as_ref().map(|d| d.ports.clone())))
            }
            (None, None) => None,
        };
        cx.notify();
        let Some((host, session, link, viewport, attempt, servers)) = request else {
            if let Some(old) = old {
                self.release(old, cx);
            }
            return;
        };
        let open = inser_ui::core::run(cx, move |_| async move {
            // Lors d'un remplacement, libérer la place de l'ancien moteur avant
            // de réserver celle du nouveau, même à la limite du nombre d'onglets.
            if let Some(old) = old {
                old.close().await;
            }
            host.open(OpenRequest { session: &session, link: &link, viewport, now_ms: crate::now_ms(), servers: servers.as_deref() }).await
        });
        cx.spawn(async move |this, cx| {
            let result = open.await;
            // Store disparu : la poignée lâchée ferme l'onglet.
            let _ = this.update(cx, |p, cx| p.opened(id, attempt, result, cx));
        })
        .detach();
    }

    fn opened(&mut self, id: u64, attempt: u64, result: Result<PreviewTab, OpenRefusal>, cx: &mut Context<Self>) {
        let epoch = host(cx).0;
        let current = self.entries.get(&id).is_some_and(|e| e.attempt == attempt && e.epoch == epoch && e.phase == PreviewPhase::Opening);
        match result {
            Ok(tab) if current => {
                let watch = Self::watch(id, attempt, &tab, cx);
                let entry = self.entries.get_mut(&id).expect("onglet courant");
                let snapshot = tab.snapshot();
                // Taille et premier plan demandés pendant l'ouverture.
                if snapshot.viewport != entry.viewport {
                    let _ = tab.send(PreviewInput::Resize(entry.viewport));
                }
                if !entry.foreground {
                    let _ = tab.send(PreviewInput::Foreground(false));
                }
                entry.snapshot = Some(snapshot);
                entry.phase = PreviewPhase::Open;
                // Rouvert pendant que l'utilisateur a la main, l'onglet la lui laisse.
                tab.user_has_hand(entry.driven.as_ref().is_some_and(|d| d.hand() == agent::Hand::User));
                entry.handle = Some(tab);
                entry._watch = Some(watch);
            }
            Ok(tab) => self.release(tab, cx),
            Err(refusal) if current => {
                if let Some(entry) = self.entries.get_mut(&id) {
                    entry.phase = PreviewPhase::Refused(refusal);
                }
            }
            Err(_) => {}
        }
        cx.notify();
    }

    /// Suit l'état publié de `tab` (aucune attente sur le fil de l'interface).
    fn watch(id: u64, attempt: u64, tab: &PreviewTab, cx: &mut Context<Self>) -> Task<()> {
        let mut rx = tab.subscribe();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snapshot = rx.borrow_and_update().clone();
                if this.update(cx, |p, cx| p.apply_snapshot(id, attempt, snapshot, cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn apply_snapshot(&mut self, id: u64, attempt: u64, snapshot: TabSnapshot, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get_mut(&id).filter(|e| e.attempt == attempt && e.handle.is_some()) else { return };
        if snapshot.status == PreviewStatus::Closed {
            entry.phase = PreviewPhase::Closed(CloseReason::Ended);
            entry.handle = None;
        }
        // US24 : la preuve suit la sélection, la prise et la navigation de cet onglet.
        let now = self.clock.as_ref().map_or_else(crate::now_ms, |c| c());
        if let Some(proof) = entry.proof.as_mut() {
            proof.observe(&snapshot, now);
            if *proof.stage() != ProofStage::Recording {
                entry.proof_timer = None;
            }
        }
        entry.snapshot = Some(snapshot);
        cx.notify();
    }

    /// Ferme la poignée sur le runtime de `Core` (bornée par le contrat) ; sans `Core`, la lâcher
    /// suffit (elle dépose la fermeture).
    fn release(&mut self, tab: PreviewTab, cx: &mut Context<Self>) {
        if !cx.has_global::<CoreHandle>() {
            drop(tab);
            return;
        }
        self.closing += 1;
        let done = inser_ui::core::run(cx, move |_| tab.close());
        cx.spawn(async move |this, cx| {
            done.await;
            let _ = this.update(cx, |p, cx| {
                p.closing = p.closing.saturating_sub(1);
                cx.notify();
            });
        })
        .detach();
    }

    fn host_changed(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let mut released = Vec::new();
        let now = self.now();
        for entry in self.entries.values_mut() {
            entry.recheck = None;
            if matches!(entry.phase, PreviewPhase::Opening | PreviewPhase::Open) && entry.epoch != epoch {
                Self::proof_tab_closed(entry, now);
                entry.attempt += 1;
                entry._watch = None;
                entry.phase = PreviewPhase::Closed(CloseReason::HostChanged);
                released.extend(entry.handle.take());
            }
        }
        for tab in released {
            self.release(tab, cx);
        }
        cx.notify();
    }

    /// Une entrée de la surface ou de la barre. Taille et premier plan sont gardés même sans
    /// moteur (appliqués à l'ouverture). Un refus reste affiché ([`PreviewEntry::notice`]).
    pub fn send(&mut self, id: u64, input: PreviewInput, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        if self.takes_hand(id, &input, cx) {
            return Ok(());
        }
        // La barre peut être utilisée après l'arrêt du serveur, avant le prochain
        // relevé périodique. Une ancienne URL ne doit pas partir vers son remplaçant.
        if matches!(input, PreviewInput::Reload | PreviewInput::Back | PreviewInput::Forward | PreviewInput::Navigate(_))
            && let Some(entry) = self.entries.get(&id).filter(|e| e.server.is_some())
            && let Some(snapshot) = entry.snapshot()
            && matches!(snapshot.status, PreviewStatus::Live | PreviewStatus::Loading | PreviewStatus::Frozen(FreezeReason::NoPage))
        {
            if entry.recheck.is_some() {
                return Err(InputRefusal::Busy);
            }
            self.recheck(id, ServerAction::Navigate(input, snapshot.generation), cx);
            return Ok(());
        }
        self.send_checked(id, input, cx)
    }

    fn send_checked(&mut self, id: u64, input: PreviewInput, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let Some(entry) = self.entries.get_mut(&id) else { return Err(InputRefusal::Closed) };
        // US24 : aucune saisie au clavier n'entre dans une prise.
        if entry.recording() && matches!(input, PreviewInput::Text(_) | PreviewInput::Key { .. }) {
            entry.notice = Some(InputRefusal::Recording);
            cx.notify();
            return Err(InputRefusal::Recording);
        }
        let kept = match &input {
            PreviewInput::Resize(v) => {
                entry.viewport = Viewport::clamped(v.width, v.height, v.scale_percent);
                true
            }
            PreviewInput::Foreground(f) => {
                entry.foreground = *f;
                true
            }
            _ => false,
        };
        let result = match (&entry.phase, &entry.handle) {
            (PreviewPhase::Open, Some(handle)) => handle.send(input),
            _ if kept => Ok(()),
            (PreviewPhase::Opening, _) => Err(InputRefusal::Starting),
            _ => Err(InputRefusal::Closed),
        };
        entry.notice = result.err();
        cx.notify();
        result
    }

    /// ANI-A01 : un geste refusé par la vue avant d'atteindre le moteur (sélection sur une image
    /// gardée qui n'est plus la page) ; le refus reste affiché comme les autres.
    pub fn refuse(&mut self, id: u64, refusal: InputRefusal, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.notice = Some(refusal);
            cx.notify();
        }
    }

    /// Le texte de la barre d'adresse (Entrée).
    pub fn navigate(&mut self, id: u64, text: &str, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let origin = self.entries.get(&id).map(PreviewEntry::origin).unwrap_or_default();
        match address_target(text, &origin) {
            Some(url) => self.send(id, PreviewInput::Navigate(url), cx),
            None => {
                if let Some(entry) = self.entries.get_mut(&id) {
                    entry.notice = Some(InputRefusal::InvalidText);
                    cx.notify();
                }
                Err(InputRefusal::InvalidText)
            }
        }
    }

    /// Nouvelle taille de la surface (pixels CSS, échelle de la fenêtre).
    pub fn resize(&mut self, id: u64, viewport: Viewport, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        self.send(id, PreviewInput::Resize(viewport), cx)
    }

    /// Répond à la navigation suspendue `pending`. L'ouverture externe choisie a lieu ici, une
    /// fois : une seconde décision sur la même navigation est refusée.
    pub fn decide(&mut self, id: u64, pending: u64, decision: Decision, cx: &mut Context<Self>) -> Result<Option<ExternalOpen>, InputRefusal> {
        let Some(entry) = self.entries.get_mut(&id) else { return Err(InputRefusal::Closed) };
        let result = if entry.decided.contains(&pending) {
            Err(InputRefusal::StaleDecision)
        } else {
            match &entry.handle {
                Some(handle) => handle.decide(pending, decision),
                None => Err(InputRefusal::Closed),
            }
        };
        if result.is_ok() {
            entry.decided.insert(pending);
        }
        entry.notice = result.as_ref().err().copied();
        if let Ok(Some(external)) = &result {
            open_external_url(&external.url, cx);
        }
        cx.notify();
        result
    }

    /// Geste explicite sur l'ouverture externe identifiée ([`PreviewEntry::external_url`]).
    pub fn open_external(&mut self, id: u64, cx: &mut Context<Self>) -> Option<String> {
        let url = self.entries.get(&id)?.external_url()?;
        if self.recheck(id, ServerAction::External(url.clone()), cx) {
            return None;
        }
        open_external_url(&url, cx);
        Some(url)
    }

    /// Un relevé frais au clic. Les ouvertures sans fiche (hôtes de test) n'ont
    /// pas de source système. Aucun relevé n'est déduit de l'URL de l'onglet.
    fn recheck(&mut self, id: u64, action: ServerAction, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.entries.get_mut(&id) else { return true };
        if entry.server_replaced() {
            return true;
        }
        let Some(server) = entry.server.clone() else { return false };
        if entry.recheck.is_some() {
            return true;
        }
        let request = match server.request(cx) {
            Ok(request) => request,
            Err(reason) => {
                self.after_check(id, action, Err(reason), cx);
                return true;
            }
        };
        entry.notice = None;
        let attempt = entry.attempt;
        let check = check_server(cx, request, server.target.clone());
        entry.recheck = Some(cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |tabs, cx| {
                let Some(entry) = tabs.entries.get_mut(&id) else { return };
                if entry.attempt != attempt || entry.server.as_ref() != Some(&server) || entry.recheck.take().is_none() {
                    return;
                }
                let result = server.request(cx).and(result);
                tabs.after_check(id, action, result, cx);
            });
        }));
        cx.notify();
        true
    }

    fn after_check(&mut self, id: u64, action: ServerAction, result: Result<VerifiedLink, Refusal>, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        let result = result.and_then(|link| {
            if link.task_id != entry.task_id || link.process != entry.link.process
                || (entry.link.mode == LinkMode::Verified && link.origin() != entry.origin())
            {
                return Err(Refusal::Replaced);
            }
            if link.checked_at_ms < entry.link.checked_at_ms
                || PreviewOrigin::from_link(&link, &entry.task_id, crate::now_ms()).is_err()
            {
                return Err(Refusal::Unreadable(tr(
                    "the check is no longer valid. Try again.",
                    "le relevé n’est plus valide. Réessaie.",
                ).into()));
            }
            Ok(link.checked_at_ms)
        });
        cx.notify();
        match result {
            Err(reason) => entry.server_lost(reason),
            Ok(checked) => {
                entry.link.checked_at_ms = checked;
                entry.server_problem = None;
                match action {
                    ServerAction::Resume => { let _ = self.resume_checked(id, cx); }
                    ServerAction::Reopen if entry.reopenable() => self.start(id, cx),
                    ServerAction::Reopen => {}
                    ServerAction::AllowOutside => { let _ = self.allow_outside_checked(id, cx); }
                    ServerAction::External(url) => {
                        if entry.external_url().as_ref() == Some(&url) {
                            open_external_url(&url, cx);
                        }
                    }
                    ServerAction::Navigate(input, generation) => {
                        if entry.snapshot().is_some_and(|s| s.generation == generation) {
                            let _ = self.send_checked(id, input, cx);
                        } else {
                            entry.notice = Some(InputRefusal::StaleDecision);
                        }
                    }
                }
            }
        }
    }

    /// Reprise explicite d'un onglet figé : ne vise que lui, jamais le serveur.
    pub fn resume(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let entry = self.entries.get(&id).ok_or(InputRefusal::Closed)?;
        if entry.handle.is_none() {
            return Err(InputRefusal::Closed);
        }
        if !entry.snapshot().is_some_and(|s| matches!(s.status, PreviewStatus::Frozen(_))) {
            return Err(InputRefusal::NotFrozen);
        }
        if self.recheck(id, ServerAction::Resume, cx) {
            return Ok(());
        }
        self.resume_checked(id, cx)
    }

    /// DEV-INS-323 : laisse la page de cet onglet joindre d'autres sites, jusqu'à sa fermeture.
    pub fn allow_outside(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        // DEV-INS-307 : aucun accord n'élargit l'onglet que l'agent pilote.
        if self.entries.get(&id).is_some_and(|e| e.driven.is_some()) {
            return Err(InputRefusal::Closed);
        }
        // La relance recharge la page : le serveur doit toujours être celui du fil.
        if self.recheck(id, ServerAction::AllowOutside, cx) {
            return Ok(());
        }
        self.allow_outside_checked(id, cx)
    }

    fn allow_outside_checked(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let Some(entry) = self.entries.get_mut(&id) else { return Err(InputRefusal::Closed) };
        let result = entry.handle.as_ref().map_or(Err(InputRefusal::Closed), PreviewTab::allow_outside);
        entry.notice = result.err();
        cx.notify();
        result
    }

    /// Masque l'avis ; les sites restent bloqués.
    pub fn dismiss_outside(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.outside_seen = entry.snapshot.as_ref().map_or(0, |s| s.outside.blocked.len());
            cx.notify();
        }
    }

    /// Masque l'avis de téléchargement ; le suivant se dira.
    pub fn dismiss_download(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.downloads_seen = entry.snapshot.as_ref().map_or(0, |s| s.outcomes.downloads);
            cx.notify();
        }
    }

    fn resume_checked(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let Some(entry) = self.entries.get_mut(&id) else { return Err(InputRefusal::Closed) };
        let result = match &entry.handle {
            Some(handle) => handle.resume(),
            None => Err(InputRefusal::Closed),
        };
        if result.is_ok() {
            entry.server_problem = None;
        }
        entry.notice = result.err();
        cx.notify();
        result
    }

    /// Le serveur des aperçus de `task_id` ne répond plus : leurs images se figent.
    pub fn server_lost(&mut self, task_id: &str, cx: &mut Context<Self>) {
        for entry in self.entries.values().filter(|e| e.task_id == task_id) {
            if let Some(handle) = &entry.handle {
                let _ = handle.server_lost();
            }
        }
        cx.notify();
    }

    /// Le relevé doit être au moins aussi récent que la dernière revérification.
    /// Une adresse saisie n'est suivie que par son écoute attribuée dans la fiche.
    pub fn survey_seen(&mut self, survey: &Survey, cx: &mut Context<Self>) {
        let mut changed = false;
        // La fiche ne voit pas les serveurs détachés de l'agent : son relevé ne dit rien de leur onglet.
        for entry in self.entries.values_mut().filter(|e| e.task_id == survey.task_id && e.driven.is_none()) {
            if survey.taken_at_ms < entry.link.checked_at_ms {
                continue;
            }
            let lost = if let Some(server) = &entry.server {
                confirm(survey, &server.target).err()
            } else {
                let Some(process) = entry.link.process.filter(|_| entry.link.mode == LinkMode::Verified) else { continue };
                let origin = entry.origin();
                match survey.servers.iter().find(|o| o.url.as_deref().is_some_and(|u| origin_of(u) == origin)) {
                    Some(o) if o.process == process => None,
                    Some(_) => Some(Refusal::Replaced),
                    None => Some(Refusal::Gone),
                }
            };
            if let Some(reason) = lost {
                entry.server_lost(reason);
                changed = true;
            }
        }
        // Un relevé fidèle ne change rien aux images ni aux autres sessions.
        if changed {
            cx.notify();
        }
    }

    /// Ce que montre le panneau `viewer` (une fenêtre) : la session et son onglet d'aperçu affiché,
    /// ou rien (`None` : panneau fermé ou sans session). Un aperçu reçoit des images tant qu'un
    /// panneau au moins le montre ; les sessions qu'aucun panneau ne regarde ne changent pas.
    pub fn show_in(&mut self, viewer: u64, shown: Option<(String, Option<u64>)>, cx: &mut Context<Self>) {
        let old = match shown.clone() {
            Some(s) => self.viewers.insert(viewer, s),
            None => self.viewers.remove(&viewer),
        };
        let affected: HashSet<String> = old.into_iter().chain(shown).map(|(task, _)| task).collect();
        let viewers = &self.viewers;
        for entry in self.entries.values_mut().filter(|e| affected.contains(&e.task_id)) {
            let want = viewers.values().any(|(task, id)| *task == entry.task_id && *id == Some(entry.id));
            if entry.foreground != want {
                entry.foreground = want;
                if let Some(handle) = &entry.handle {
                    let _ = handle.send(PreviewInput::Foreground(want));
                }
            }
        }
        cx.notify();
    }

    /// Ferme l'onglet `id` : son moteur et son profil sont libérés, jamais le serveur.
    pub fn close(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(mut entry) = self.entries.remove(&id) else { return };
        entry._watch = None;
        if let Some(tab) = entry.handle.take() {
            self.release(tab, cx);
        }
        cx.notify();
    }

    /// Ferme les onglets que `keep(session, id)` ne garde pas (onglet fermé ailleurs, session
    /// supprimée ou remplacée).
    pub fn reconcile(&mut self, keep: impl Fn(&str, u64) -> bool, cx: &mut Context<Self>) {
        let gone: Vec<u64> = self.entries.values().filter(|e| !keep(&e.task_id, e.id)).map(|e| e.id).collect();
        for id in gone {
            self.close(id, cx);
        }
    }

    // ---------- US24 : preuve web ----------

    /// Horloge des preuves (ms Unix) ; `None` : l'horloge du système. Pour les essais.
    pub fn set_clock(&mut self, clock: Option<Rc<dyn Fn() -> i64>>) {
        self.clock = clock;
    }

    /// L'instant des preuves (horloge injectée ou système), en ms Unix.
    pub fn now(&self) -> i64 {
        self.clock.as_ref().map_or_else(crate::now_ms, |c| c())
    }

    /// L'onglet perd son moteur (réouverture, hôte remplacé) : une prise en cours devient
    /// incomplète, une sélection sans image est abandonnée, une relecture signale le décalage.
    fn proof_tab_closed(entry: &mut PreviewEntry, now: i64) {
        if let Some(proof) = entry.proof.as_mut()
            && !proof.tab_closed(now)
        {
            entry.proof = None;
        }
        entry.proof_timer = None;
    }

    fn live_snapshot(&self, id: u64) -> Result<TabSnapshot, StartRefusal> {
        let entry = self.entries.get(&id).ok_or(StartRefusal::NotLive)?;
        if entry.phase != PreviewPhase::Open || entry.handle.is_none() {
            return Err(StartRefusal::NotLive);
        }
        entry.snapshot.clone().ok_or(StartRefusal::NotLive)
    }

    fn set_proof(&mut self, id: u64, proof: WebProof, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.proof = Some(proof);
            entry.proof_timer = None;
            entry.notice = None;
        }
        cx.notify();
    }

    /// Mode sélection (geste explicite) : le prochain clic dans la page désigne un élément.
    pub fn start_pick(&mut self, id: u64, destination: Destination, cx: &mut Context<Self>) -> Result<(), StartRefusal> {
        let offer = proof_offer(cx).ok_or(StartRefusal::Unsupported)?;
        let snapshot = self.live_snapshot(id)?;
        let origin = self.entries.get(&id).map(PreviewEntry::origin).unwrap_or_default();
        let proof = WebProof::pick(&snapshot, &origin, destination, offer)?;
        self.set_proof(id, proof, cx);
        Ok(())
    }

    /// Capture de la vue courante (geste explicite).
    pub fn start_capture(&mut self, id: u64, destination: Destination, cx: &mut Context<Self>) -> Result<(), StartRefusal> {
        proof_offer(cx).filter(|o| o.capture).ok_or(StartRefusal::Unsupported)?;
        let snapshot = self.live_snapshot(id)?;
        let origin = self.entries.get(&id).map(PreviewEntry::origin).unwrap_or_default();
        let proof = WebProof::capture(&snapshot, &origin, destination, self.now())?;
        self.set_proof(id, proof, cx);
        Ok(())
    }

    /// Prise animée (geste explicite), arrêtée à 30 s même sans nouvelle image.
    pub fn start_record(&mut self, id: u64, destination: Destination, cx: &mut Context<Self>) -> Result<(), StartRefusal> {
        proof_offer(cx).filter(|o| o.capture).ok_or(StartRefusal::Unsupported)?;
        let snapshot = self.live_snapshot(id)?;
        let origin = self.entries.get(&id).map(PreviewEntry::origin).unwrap_or_default();
        let proof = WebProof::record(&snapshot, &origin, destination, self.now())?;
        self.set_proof(id, proof, cx);
        let timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECORDING_TICK).await;
                match this.update(cx, |p, cx| p.proof_tick(id, cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        });
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.proof_timer = Some(timer);
        }
        Ok(())
    }

    /// La minuterie ; `true` tant que l'enregistrement continue.
    fn proof_tick(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let now = self.now();
        let Some(proof) = self.entries.get_mut(&id).and_then(|e| e.proof.as_mut()) else { return false };
        proof.tick(now);
        let recording = *proof.stage() == ProofStage::Recording;
        if let Some(still) = proof.request_clip_capture(now)
            && self.send(id, PreviewInput::Capture { id: still }, cx).is_err() {
            self.update_proof(id, |proof| proof.still_failed(still), cx);
        }
        cx.notify();
        recording
    }

    /// Arrêt visible de l'enregistrement ; `false` s'il n'y en avait pas.
    pub fn stop_recording(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let now = self.now();
        let Some(entry) = self.entries.get_mut(&id) else { return false };
        let stopped = entry.proof.as_mut().is_some_and(|p| p.stop(now));
        if stopped {
            entry.proof_timer = None;
        }
        cx.notify();
        stopped
    }

    /// Le clic du mode sélection, en pixels CSS : une seule sélection par geste.
    pub fn pick_at(&mut self, id: u64, x: f32, y: f32, cx: &mut Context<Self>) -> Result<(), InputRefusal> {
        let waiting = self.entries.get(&id).and_then(|e| e.proof.as_ref()).is_some_and(|p| matches!(p.stage(), ProofStage::Picking { sent: false, .. }));
        if !waiting {
            return Err(InputRefusal::Busy);
        }
        self.send(id, PreviewInput::Pick { x, y }, cx)?;
        if let Some(proof) = self.entries.get_mut(&id).and_then(|e| e.proof.as_mut()) {
            proof.mark_pick_sent();
        }
        cx.notify();
        Ok(())
    }

    /// Refaire la sélection sur la page actuelle.
    pub fn repick(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), StartRefusal> {
        let offer = proof_offer(cx).ok_or(StartRefusal::Unsupported)?;
        let snapshot = self.live_snapshot(id)?;
        let proof = self.entries.get_mut(&id).and_then(|e| e.proof.as_mut()).ok_or(StartRefusal::NotLive)?;
        proof.repick(&snapshot, offer)?;
        cx.notify();
        Ok(())
    }

    /// Modifie la preuve de l'onglet `id` (annotations, choix, destination).
    pub fn update_proof<R>(&mut self, id: u64, f: impl FnOnce(&mut WebProof) -> R, cx: &mut Context<Self>) -> Option<R> {
        let result = self.entries.get_mut(&id).and_then(|e| e.proof.as_mut()).map(f);
        cx.notify();
        result
    }

    /// Échap en mode sélection : retour à la relecture, ou abandon s'il n'y a pas encore d'image.
    pub fn cancel_pick(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if entry.proof.as_ref().is_some_and(|p| matches!(p.stage(), ProofStage::Picking { .. }) && p.shot().is_none()) {
            entry.proof = None;
        } else if let Some(proof) = entry.proof.as_mut() {
            proof.cancel_pick();
        }
        cx.notify();
    }

    /// Abandonne la preuve : images et prise sont libérées, rien n'est ajouté.
    pub fn discard_proof(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.proof = None;
            entry.proof_timer = None;
        }
        cx.notify();
    }
}
