//! US23 · Aperçu d'une page web locale rendue hors du processus d'inser (FR-023, T114, T116).
//!
//! Le contrat complet (API, prérequis, protocole, coût, cycle d'isolement, limites et tests) est
//! tenu dans `docs/apercu-session.md`. En bref :
//!
//! - l'aperçu ne s'ouvre que sur un [`VerifiedLink`] de la session (US22) ; son origine
//!   ([`VerifiedLink::origin`]) est la seule admise, revérifiée en boucle locale stricte ;
//! - un onglet = un processus de rendu et un profil vierge, propres à la session ;
//! - chaque navigation incrémente la [`Generation`] : les images d'avant sont écartées ;
//! - toute navigation hors de l'origine (saisie, lien, redirection, nouvelle fenêtre) reste
//!   suspendue jusqu'à une [`Decision`] explicite ; l'ouverture externe est identifiée ;
//! - la perte du moteur ou du serveur fige la dernière image, signalée, et une reprise explicite
//!   ([`PreviewTab::resume`]) ne vise que cet onglet ; le serveur n'est jamais touché ;
//! - rien ne bloque l'interface : entrées par file bornée, état par `watch`.
//!
//! [`TabState`] est la logique pure d'un onglet, testée sans moteur ; [`driver`] la relie à un
//! [`RenderEngine`] injectable ; [`launch`] et [`cdp`] fournissent le moteur réel du Mac
//! (`chrome-headless-shell` fourni par l'hôte, tubes privés, aucun port).
//!
//! US24 ([`proof`]) : la sélection d'un élément passe par une entrée dédiée née d'un geste de
//! l'utilisateur dans la surface ([`PreviewInput::Pick`]), qualifiée par la génération courante et
//! annoncée par [`EngineCapabilities::element_selection`]. Les erreurs de console et de réseau
//! ([`EngineCapabilities::diagnostics`]) sont filtrées et rattachées à leur navigation avant
//! d'être gardées. Le moteur réel du Mac les annonce avec
//! [`EngineCapabilities::proof_checked_at_launch`] : chaque processus les démontre par
//! [`EngineEvent::ProofCapabilities`] avant que l'onglet ne les ouvre ([`cdp`]).

pub mod agent;
pub mod cdp;
#[cfg(target_os = "macos")]
mod chrome;
pub mod driver;
pub mod launch;
pub mod proof;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_engine;
#[cfg(test)]
mod tests_proof_engine;
#[cfg(all(test, target_os = "macos"))]
mod recette;
#[cfg(all(test, target_os = "macos"))]
mod recette_densite;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::i18n::tr;
use crate::session_panel::servers::{parse_manual_url, LinkMode, VerifiedLink, SURVEY_FRESH_MS};
use crate::tr_format;

pub use agent::{AgentError, AgentOp, AgentPage, AgentReply, Leave};
pub use driver::{AgentHand, LaunchSpec, OpenRequest, PreviewHost, PreviewTab, Reach, RenderEngine, RenderProcess, RESIZE_RETRY_TIMEOUT};
pub use proof::{
    CaptureRefusal, CapturedStill, CoverageGap, Diagnostic, DiagnosticLevel, FieldBlock, FieldCover, PickOutcome, PickResult, RawElement, RawField, RawFieldSurvey,
    RawFrame, SurveyPage,
};

// ---------- limites ----------

/// Côté minimal et maximal d'une surface, en pixels CSS.
pub const MIN_SIDE: u32 = 64;
pub const MAX_SIDE: u32 = 4096;
/// Échelle de rendu maximale (pourcentage).
pub const MAX_SCALE_PERCENT: u16 = 300;
/// Taille maximale d'une image PNG reçue.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Texte inséré en une fois.
pub const MAX_TEXT_CHARS: usize = 2048;
/// Longueur d'une adresse.
pub const MAX_URL_LEN: usize = 2048;
/// Onglets ouverts par session et pour tout l'hôte.
pub const MAX_TABS_PER_SESSION: usize = 4;
pub const MAX_TABS: usize = 12;
/// Libellé de l'élément focalisé conservé.
const MAX_ELEMENT_CHARS: usize = 32;
/// DEV-INS-307 : le nom d'un fichier refusé.
const MAX_FILE_NAME_CHARS: usize = 80;
/// Message d'erreur du moteur conservé.
const MAX_ERROR_CHARS: usize = 300;
/// U79-B02 : attente maximale d'une capture fixe, comptée dès sa demande ([`PreviewInput::Capture`]),
/// file d'attente du moteur comprise. Plus longue que le délai propre d'une capture de Chromium
/// (5 s), dont le refus arrive donc d'abord quand rien ne la précède.
pub const STILL_TIMEOUT: Duration = Duration::from_secs(8);

// ---------- identités ----------

/// Un onglet d'aperçu, unique pour l'hôte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct TabId(pub u64);

/// La navigation courante d'un onglet, strictement croissante.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Generation(pub u64);

// ---------- origine ----------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    /// Le port par défaut du schéma est omis, comme dans [`VerifiedLink::origin`].
    fn text(&self) -> String {
        let default = if self.scheme == "https" { 443 } else { 80 };
        if self.port == default {
            format!("{}://{}", self.scheme, self.host)
        } else {
            format!("{}://{}:{}", self.scheme, self.host, self.port)
        }
    }
}

/// `schéma://hôte:port` d'une adresse HTTP(S), sans identifiants ni caractère ambigu.
fn parse_origin(url: &str) -> Option<Origin> {
    if url.len() > MAX_URL_LEN || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (address, after) = inner.split_once(']')?;
        let port = match after {
            "" => None,
            after => Some(after.strip_prefix(':')?),
        };
        (format!("[{}]", address.to_ascii_lowercase()), port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_ascii_lowercase(), Some(p)),
            None => (authority.to_ascii_lowercase(), None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port {
        None => default_port,
        Some(p) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => match p.parse::<u16>() {
            Ok(n) if n > 0 => n,
            _ => return None,
        },
        Some(_) => return None,
    };
    Some(Origin { scheme, host, port })
}

/// L'origine admise d'un onglet : celle du lien vérifié, en boucle locale stricte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewOrigin(Origin);

impl PreviewOrigin {
    /// Revérifie un lien d'US22 pour `session` à l'instant `now_ms` ; rend l'origine et l'adresse
    /// de départ normalisée.
    pub fn from_link(link: &VerifiedLink, session: &str, now_ms: i64) -> Result<(Self, String), OpenRefusal> {
        if link.task_id != session {
            return Err(OpenRefusal::OtherSession);
        }
        if now_ms.saturating_sub(link.checked_at_ms) > SURVEY_FRESH_MS || link.checked_at_ms > now_ms.saturating_add(SURVEY_FRESH_MS) {
            return Err(OpenRefusal::StaleLink);
        }
        let manual = parse_manual_url(&link.url).map_err(|_| OpenRefusal::NotLocal)?;
        let origin = parse_origin(&manual.url).ok_or(OpenRefusal::NotLocal)?;
        // L'origine déclarée par US22 doit désigner la même adresse.
        if parse_origin(&link.origin()) != Some(origin.clone()) {
            return Err(OpenRefusal::NotLocal);
        }
        Ok((Self(origin), manual.url))
    }

    /// `true` si `url` appartient exactement à cette origine.
    pub fn admits(&self, url: &str) -> bool {
        parse_origin(url).as_ref() == Some(&self.0)
    }

    pub fn text(&self) -> String {
        self.0.text()
    }

    pub fn host(&self) -> &str {
        &self.0.host
    }

    pub fn port(&self) -> u16 {
        self.0.port
    }

    /// DEV-INS-323 : `host` désigne ce Mac, comme la règle donnée au moteur (`launch.rs`).
    fn is_this_mac(&self, host: &str) -> bool {
        matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost") || host == self.0.host
    }
}

/// L'hôte et le port d'une requête de la page (`http`, `ws`…), tels que le moteur les écrit ;
/// `None` pour une adresse qui ne passe pas par le réseau (`data:`, `blob:`).
fn requested_host(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let default = match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let (host, port) = match authority.split_once(']') {
        Some((address, port)) => (format!("{address}]"), port.strip_prefix(':')),
        None => match authority.split_once(':') {
            Some((host, port)) => (host.to_string(), Some(port)),
            None => (authority.to_string(), None),
        },
    };
    let port = port.and_then(|p| p.parse().ok()).unwrap_or(default);
    (!host.is_empty()).then(|| (truncate(&host, 80), port))
}

/// Les accès de la page à d'autres hôtes que ce Mac.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct OutsideAccess {
    /// L'utilisateur les a autorisés pour cet onglet.
    pub allowed: bool,
    /// Les hôtes demandés et bloqués, dans l'ordre.
    pub blocked: Vec<String>,
}

/// DEV-INS-307 : ce que les navigations de l'onglet ont donné. Aucun fichier n'est jamais enregistré.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Outcomes {
    /// Documents affichés depuis l'ouverture.
    pub pages: u64,
    /// Navigations finies sans nouvelle page (réponse sans contenu, fichier refusé).
    pub unopened: u64,
    /// La dernière avait une réponse du serveur ; sinon elle a été annulée avant.
    pub answered: bool,
    /// Téléchargements refusés.
    pub downloads: u64,
    /// Le nom du dernier, tant que sa page est là : écrit par la page, c'est une donnée.
    pub file: Option<String>,
}

/// Le nom qu'une page donne à son fichier, pour le montrer : une seule ligne, bornée, sans caractère
/// de contrôle, invisible ou qui retourne le sens du texte.
fn file_name(raw: &str) -> String {
    let unseen = |c: char| c.is_control() || matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    let clean: String = raw.chars().take(MAX_URL_LEN).map(|c| if unseen(c) { ' ' } else { c }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() > MAX_FILE_NAME_CHARS { truncate(&clean, MAX_FILE_NAME_CHARS - 1) + "…" } else { clean }
}

/// L'origine affichable d'une adresse étrangère (sinon l'adresse tronquée).
fn foreign_origin(url: &str) -> String {
    parse_origin(url).map(|o| o.text()).unwrap_or_else(|| truncate(url.split(['?', '#']).next().unwrap_or_default(), 80))
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

// ---------- surface et entrées ----------

/// Taille de la surface en pixels CSS et échelle de rendu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub scale_percent: u16,
}

impl Viewport {
    /// Ramène chaque valeur dans ses bornes.
    pub fn clamped(width: u32, height: u32, scale_percent: u16) -> Self {
        Self {
            width: width.clamp(MIN_SIDE, MAX_SIDE),
            height: height.clamp(MIN_SIDE, MAX_SIDE),
            scale_percent: scale_percent.clamp(100, MAX_SCALE_PERCENT),
        }
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        x.is_finite() && y.is_finite() && (0.0..=self.width as f32).contains(&x) && (0.0..=self.height as f32).contains(&y)
    }

    /// Le rendu peut fournir soit une image en pixels CSS (Chrome hors écran),
    /// soit une image physique déjà multipliée par l’échelle de la fenêtre.
    /// Les gestes restent exprimés dans le même repère que la page.
    pub fn display_size(self, width: u32, height: u32) -> (f32, f32) {
        if (width, height) == (self.width, self.height) || (width, height) == self.max_pixels() {
            return (self.width as f32, self.height as f32);
        }
        let scale = f32::from(self.scale_percent.max(100)) / 100.0;
        (width as f32 / scale, height as f32 / scale)
    }

    /// Côté maximal d'une image en pixels physiques.
    fn max_pixels(&self) -> (u32, u32) {
        let s = u32::from(self.scale_percent);
        (self.width * s / 100, self.height * s / 100)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

/// Touches transmises ; le texte passe par [`PreviewInput::Text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Key {
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    /// Un caractère avec modificateurs (raccourci de la page).
    Char(char),
}

/// Ce que l'utilisateur fait dans la surface. Coordonnées en pixels CSS de la surface.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewInput {
    Click { x: f32, y: f32, button: PointerButton, count: u8, modifiers: Modifiers },
    Move { x: f32, y: f32 },
    Scroll { x: f32, y: f32, dx: f32, dy: f32 },
    Text(String),
    Key { key: Key, modifiers: Modifiers },
    Resize(Viewport),
    /// L'onglet passe au premier plan (`true`) ou en arrière-plan.
    Foreground(bool),
    Navigate(String),
    Back,
    Forward,
    Reload,
    /// US24 : désigner l'élément sous ce point (geste explicite en mode sélection).
    Pick { x: f32, y: f32 },
    /// U79-B01 : une image fixe neuve, encadrée par deux relevés des champs (geste explicite de
    /// capture) ; `id` est choisi par le demandeur et revient dans [`TabSnapshot::still`].
    Capture { id: u64 },
}

/// Ce qu'un onglet demande au moteur.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    Navigate(String),
    Back,
    Forward,
    Reload,
    /// Laisser passer une requête de document suspendue.
    Continue(String),
    /// Abandonner une requête de document suspendue (la page courante reste).
    Fail(String),
    Resize(Viewport),
    Foreground(bool),
    Click { x: f32, y: f32, button: PointerButton, count: u8, modifiers: Modifiers },
    Move { x: f32, y: f32 },
    Scroll { x: f32, y: f32, dx: f32, dy: f32 },
    Text(String),
    Key { key: Key, modifiers: Modifiers },
    AckFrame(u32),
    QueryFocus,
    /// US24 : décrire l'élément sous ce point, sans rien changer à la page.
    Pick { id: u64, x: f32, y: f32 },
    /// U79-B01 : relevé, image neuve, relevé ; comparer ; une seconde tentative au plus.
    Capture { id: u64 },
    /// DEV-INS-307 : un geste de l'agent ; la réponse est [`EngineEvent::AgentDone`].
    Agent { id: u64, op: AgentOp, leave: Leave },
}

impl EngineCommand {
    fn navigates(&self) -> bool {
        matches!(self, Self::Navigate(_) | Self::Back | Self::Forward | Self::Reload)
    }
}

/// Ce que le moteur rapporte. La fin du processus est la fin du flux d'événements.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    /// Cible attachée, interception et taille réglées : l'onglet peut naviguer.
    Ready,
    /// Une requête de document suspendue avant tout changement.
    NavigationRequest { request: String, url: String, main_frame: bool, redirect: bool },
    /// Le cadre principal a changé de document.
    Committed { url: String },
    /// Changement d'adresse sans nouveau document (ancre, `history.pushState`).
    SameDocument { url: String },
    History { can_go_back: bool, can_go_forward: bool },
    Loaded,
    LoadFailed { url: String, error: String },
    /// DEV-INS-307 : la navigation finit sans document. `answered` : le serveur a répondu ; `kept` :
    /// un document précédent reste à l'écran.
    NoPage { answered: bool, kept: bool },
    /// DEV-INS-307 : le moteur confirme l'annulation d'un téléchargement. `name` vient de la page.
    DownloadRefused { name: String },
    /// DEV-INS-307 : des entrées retenues de l'utilisateur ont été abandonnées avant de partir.
    InputDropped(InputRefusal),
    Frame { png: Vec<u8>, ack: u32 },
    Focus { editable: bool, element: Option<String> },
    /// Une nouvelle fenêtre a été demandée ; le moteur l'a déjà fermée.
    Popup { url: String },
    RendererCrashed,
    StartFailed(String),
    Protocol(String),
    /// US24 : une erreur ou un avertissement de la console de la page.
    Console { level: DiagnosticLevel, text: String, at_ms: i64 },
    /// US24 : une requête en échec. Le vocabulaire ne porte ni en-tête, ni cookie, ni corps.
    RequestFailed { method: String, url: String, status: Option<u16>, failure: Option<String>, at_ms: i64 },
    /// US24 : la réponse à [`EngineCommand::Pick`] ; `None` : rien d'utilisable sous le point.
    Picked { id: u64, element: Option<RawElement> },
    /// US24 : capacités de preuve démontrées par ce processus (moteur
    /// [`EngineCapabilities::proof_checked_at_launch`]). Elles ne dépassent jamais l'annonce.
    ProofCapabilities { element_selection: bool, diagnostics: bool },
    /// US79 : le relevé des champs de l'image `ack`, envoyé juste avant elle
    /// ([`EngineEvent::Frame`] de même `ack`). Seuls des rectangles, jamais de valeur.
    Fields { ack: u32, survey: RawFieldSurvey },
    /// U79-B01 : la réponse à [`EngineCommand::Capture`].
    Captured { id: u64, outcome: Result<CapturedStill, CaptureRefusal> },
    /// U23-A02 : l'époque de la vue. Le moteur a pris en compte [`EngineCommand::Resize`] : les
    /// images qui suivent cet événement sont de cette vue, celles qui le précèdent d'une vue
    /// antérieure. Un moteur qui ne l'envoie jamais n'est pas jugé ainsi.
    Resized(Viewport),
    /// La dernière image transmise reste montrée, périmée, jusqu'à son remplacement.
    Outdated,
    /// DEV-INS-307 : la réponse à [`EngineCommand::Agent`].
    AgentDone { id: u64, result: Result<AgentReply, AgentError> },
    /// DEV-INS-323 : la page a demandé cet hôte (hors document) ; une fois par hôte.
    HostRequested(String, u16),
}

// ---------- état publié ----------

/// Pourquoi l'image est figée.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum FreezeReason {
    EngineStopped,
    RendererCrashed,
    ServerUnreachable(String),
    ResumeRefused(String),
    StartFailed(String),
    /// DEV-INS-307 : la première adresse n'a rendu aucune page. Rien n'est à l'écran.
    NoPage,
}

impl FreezeReason {
    pub fn text(&self) -> String {
        match self {
            Self::EngineStopped => tr("The preview engine stopped. The last image is frozen.", "Le moteur d’aperçu s’est arrêté. La dernière image est figée.").into(),
            Self::RendererCrashed => tr("The page stopped rendering. The last image is frozen.", "Le rendu de la page s’est arrêté. La dernière image est figée.").into(),
            Self::ServerUnreachable(e) => tr_format!("The server does not answer ({e}). The last image is frozen.", "Le serveur ne répond pas ({e}). La dernière image est figée."),
            Self::ResumeRefused(e) => tr_format!("The preview is still frozen. {e}", "L’aperçu reste figé. {e}"),
            Self::NoPage => tr(
                "This address returned no page. Check it, or resume to ask for it again.",
                "Cette adresse n’a rendu aucune page. Vérifie-la, ou reprends pour la redemander.",
            ).into(),
            Self::StartFailed(e) => tr_format!("The preview engine could not start: {e}", "Le moteur d’aperçu n’a pas pu démarrer : {e}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "reason", rename_all = "camelCase")]
pub enum PreviewStatus {
    Starting,
    Loading,
    Live,
    /// Une navigation attend une décision ([`TabSnapshot::pending`]).
    Blocked,
    Frozen(FreezeReason),
    Closed,
}

impl PreviewStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Starting => tr("Starting", "Démarrage").into(),
            Self::Loading => tr("Loading", "Chargement").into(),
            Self::Live => tr("Live", "En direct").into(),
            Self::Blocked => tr("Decision required", "Décision requise").into(),
            Self::Frozen(r) => r.text(),
            Self::Closed => tr("Closed", "Fermé").into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NavigationCause {
    Typed,
    Link,
    Redirect,
    NewWindow,
    /// Le moteur a validé un document étranger sans requête interceptée.
    Unexpected,
}

impl NavigationCause {
    pub fn text(self) -> &'static str {
        match self {
            Self::Typed => tr("The address you entered leaves the allowed origin", "L’adresse saisie quitte l’origine autorisée"),
            Self::Link => tr("The page wants to leave the allowed origin", "La page veut quitter l’origine autorisée"),
            Self::Redirect => tr("The server redirects outside the allowed origin", "Le serveur redirige hors de l’origine autorisée"),
            Self::NewWindow => tr("The page wants to open a new window", "La page veut ouvrir une nouvelle fenêtre"),
            Self::Unexpected => tr("The page left the allowed origin and was stopped", "La page a quitté l’origine autorisée et a été arrêtée"),
        }
    }
}

/// Une navigation suspendue en attente de décision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingNavigation {
    pub id: u64,
    pub url: String,
    pub origin: String,
    pub cause: NavigationCause,
}

/// Réponse de l'utilisateur à une navigation suspendue. Aucune ne fait entrer l'origine
/// étrangère dans l'onglet : une autre origine locale exige un nouveau lien vérifié.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Stay,
    OpenExternally,
}

/// L'ouverture dans le navigateur externe, toujours présentée comme telle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExternalOpen {
    pub url: String,
}

impl ExternalOpen {
    pub fn label() -> &'static str {
        tr("Open in external browser", "Ouvrir dans le navigateur externe")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusInfo {
    /// L'onglet est au premier plan dans inser.
    pub foreground: bool,
    /// L'élément focalisé de la page accepte la saisie.
    pub editable: bool,
    /// Nom court de l'élément focalisé (`input`, `textarea`…).
    pub element: Option<String>,
}

/// Une image du rendu, directement affichable (PNG).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFrame {
    pub tab: TabId,
    pub generation: Generation,
    pub width: u32,
    pub height: u32,
    pub png: Arc<[u8]>,
    /// US79 : les champs de saisie de cette image, masqués d'office, et la couverture du relevé.
    pub fields: FieldCover,
}

/// U79-B01 : le résultat d'une capture fixe demandée par [`PreviewInput::Capture`], qualifié par la
/// navigation de la demande.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StillCapture {
    pub id: u64,
    pub generation: Generation,
    pub outcome: Result<PreviewFrame, CaptureRefusal>,
}

/// Ce que la vue affiche d'un onglet.
#[derive(Clone, Debug, PartialEq)]
pub struct TabSnapshot {
    pub session: String,
    pub tab: TabId,
    pub generation: Generation,
    pub origin: String,
    pub link_mode: LinkMode,
    pub url: String,
    pub status: PreviewStatus,
    pub viewport: Viewport,
    pub focus: FocusInfo,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub pending: Option<PendingNavigation>,
    pub frame: Option<PreviewFrame>,
    /// Même référence tant que tous les relevés intermédiaires concordent, identités et
    /// positions exactes des champs comprises. Aucune valeur saisie ni aucun nom.
    pub pick_geometry: Option<Arc<RawFieldSurvey>>,
    /// L'image affichée n'est pas celle de la navigation courante ou le rendu est figé.
    pub frame_is_stale: bool,
    pub dropped_frames: u64,
    /// Dernier refus d'une entrée, pour l'afficher.
    pub refusal: Option<InputRefusal>,
    /// Dernière erreur du protocole, tronquée.
    pub engine_error: Option<String>,
    /// US24 : une sélection d'élément attend la réponse du moteur.
    pub picking: bool,
    /// US24 : la dernière sélection, qualifiée par sa navigation.
    pub pick: Option<PickResult>,
    /// US24 : erreurs de la navigation courante, déjà filtrées (les plus récentes à la fin).
    pub diagnostics: Arc<Vec<Diagnostic>>,
    /// US24 : diagnostics écartés au-delà de la limite.
    pub dropped_diagnostics: u64,
    /// US24 : la sélection est possible maintenant dans cet onglet (annoncée et, s'il le faut,
    /// démontrée par le processus courant).
    pub element_selection: bool,
    /// US24 : les diagnostics sont recueillis maintenant dans cet onglet.
    pub diagnostics_available: bool,
    /// U79-B01 : une capture fixe attend la réponse du moteur.
    pub capturing: bool,
    /// U79-B01 : la dernière capture fixe terminée.
    pub still: Option<StillCapture>,
    /// DEV-INS-323 : ce que la page a voulu joindre hors de ce Mac.
    pub outside: OutsideAccess,
    /// DEV-INS-307 : pages affichées, réponses sans page et téléchargements refusés.
    pub outcomes: Outcomes,
}

// ---------- refus ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InputRefusal {
    Starting,
    Frozen,
    DecisionPending,
    Closed,
    Busy,
    TooLong,
    InvalidText,
    OutOfBounds,
    NoHistory,
    NotFrozen,
    StaleDecision,
    /// US24 : le moteur n'annonce pas cette capacité.
    Unsupported,
    /// US24 : la page charge encore.
    Loading,
    /// US24 : pas de saisie au clavier pendant un enregistrement.
    Recording,
    /// U23-A02 : sélection sur une image qui n'est pas encore celle de la page à cette taille ;
    /// U23-A03 : ou que le moteur a dite périmée.
    StaleFrame,
    /// DEV-INS-307 : la page a changé avant que l'entrée retenue ne parte.
    Moved,
}

impl InputRefusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::Starting => tr("The preview is starting", "L’aperçu démarre"),
            Self::Frozen => tr("The preview is frozen: resume it first", "L’aperçu est figé : reprends-le d’abord"),
            Self::DecisionPending => tr("Choose what to do with the pending navigation", "Choisis quoi faire de la navigation en attente"),
            Self::Closed => tr("This preview tab is closed", "Cet onglet d’aperçu est fermé"),
            Self::Busy => tr("The preview is busy, try again", "L’aperçu est occupé, réessaie"),
            Self::TooLong => tr("Too long for the preview", "Trop long pour l’aperçu"),
            Self::InvalidText => tr("This text contains control characters", "Ce texte contient des caractères de contrôle"),
            Self::OutOfBounds => tr("Outside the preview surface", "Hors de la surface d’aperçu"),
            Self::NoHistory => tr("No page in that direction", "Aucune page dans cette direction"),
            Self::NotFrozen => tr("The preview is not frozen", "L’aperçu n’est pas figé"),
            Self::StaleDecision => tr("This decision no longer applies", "Cette décision ne s’applique plus"),
            Self::Unsupported => tr("This preview engine can’t do that", "Ce moteur d’aperçu ne le permet pas"),
            Self::Loading => tr("Wait for the page to finish loading", "Attends la fin du chargement de la page"),
            Self::Recording => tr("Typing is paused while recording", "La saisie est suspendue pendant l’enregistrement"),
            Self::Moved => tr("The page changed before your action reached it. Try again.", "La page a changé avant de recevoir ton geste. Recommence."),
            Self::StaleFrame => tr(
                "The image isn’t up to date yet. Wait for it to refresh, then click again.",
                "L’image n’est pas encore à jour. Attends qu’elle se rafraîchisse, puis clique à nouveau.",
            ),
        }
    }
}

/// Pourquoi le moteur n'est pas utilisable : seul le parcours externe reste proposé.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum UnavailableReason {
    NotProvided,
    NotTrusted(String),
    UnsupportedPlatform,
    Incompatible(String),
}

impl UnavailableReason {
    pub fn text(&self) -> String {
        match self {
            Self::NotProvided => tr("No preview engine is configured on this computer", "Aucun moteur d’aperçu n’est configuré sur cet ordinateur").into(),
            Self::NotTrusted(e) => tr_format!("The preview engine was refused: {e}", "Le moteur d’aperçu a été refusé : {e}"),
            Self::UnsupportedPlatform => tr("The integrated preview is not available on this system", "L’aperçu intégré n’est pas disponible sur ce système").into(),
            Self::Incompatible(e) => tr_format!("The preview engine lacks {e}", "Il manque au moteur d’aperçu : {e}"),
        }
    }
}

/// Pourquoi un onglet ne s'ouvre pas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenRefusal {
    Unavailable { reason: UnavailableReason, external: ExternalOpen },
    OtherSession,
    StaleLink,
    NotLocal,
    TooManyTabs,
    Profile(String),
}

impl OpenRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Unavailable { reason, .. } => reason.text(),
            Self::OtherSession => tr("This address belongs to another session", "Cette adresse appartient à une autre session").into(),
            Self::StaleLink => tr("Check the server again before opening the preview", "Revérifie le serveur avant d’ouvrir l’aperçu").into(),
            Self::NotLocal => tr("Only a local http:// or https:// address can be previewed", "Seule une adresse locale http:// ou https:// peut être prévisualisée").into(),
            Self::TooManyTabs => tr("Too many preview tabs are open", "Trop d’onglets d’aperçu sont ouverts").into(),
            Self::Profile(e) => tr_format!("Could not prepare a blank preview profile: {e}", "Impossible de préparer un profil d’aperçu vierge : {e}"),
        }
    }
}

/// Ce que demande la reprise d'un onglet figé.
#[derive(Clone, Debug, PartialEq)]
pub enum Resume {
    /// Relancer le processus détenu par l'onglet, avec le même profil.
    Relaunch,
    /// Le processus vit : envoyer ces commandes.
    Commands(Vec<EngineCommand>),
}

// ---------- capacités ----------

/// Ce qu'un moteur garantit. Sans profil isolé, clavier ou garde de navigation, l'aperçu
/// n'ouvre que le parcours externe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCapabilities {
    pub name: String,
    pub isolated_profile: bool,
    pub keyboard: bool,
    pub navigation_guard: bool,
    pub png_frames: bool,
    /// US24 : sélection d'un élément sur geste de l'utilisateur.
    pub element_selection: bool,
    /// US24 : erreurs de console et requêtes en échec, sans en-tête ni corps.
    pub diagnostics: bool,
    /// US24 : chaque lancement doit démontrer ces capacités
    /// ([`EngineEvent::ProofCapabilities`]) avant que l'onglet ne les ouvre.
    pub proof_checked_at_launch: bool,
    /// US79 : rectangles des champs de saisie relevés pour chaque image ([`EngineEvent::Fields`]).
    pub field_survey: bool,
}

impl EngineCapabilities {
    /// Toutes les garanties d'US23, sans US24.
    pub fn full(name: &str) -> Self {
        Self {
            name: name.into(),
            isolated_profile: true,
            keyboard: true,
            navigation_guard: true,
            png_frames: true,
            element_selection: false,
            diagnostics: false,
            proof_checked_at_launch: false,
            field_survey: false,
        }
    }

    /// US79 : le moteur relève les champs de chaque image.
    pub fn with_field_survey(mut self, on: bool) -> Self {
        self.field_survey = on;
        self
    }

    /// US24 : les capacités de preuve en plus (doubles de test, moteurs qui les démontrent).
    pub fn with_proof(mut self, element_selection: bool, diagnostics: bool) -> Self {
        self.element_selection = element_selection;
        self.diagnostics = diagnostics;
        self
    }

    /// US24 : les capacités annoncées ne s'ouvrent qu'une fois démontrées par le processus lancé.
    pub fn checked_at_launch(mut self) -> Self {
        self.proof_checked_at_launch = true;
        self
    }

    /// La première garantie manquante, nommée.
    pub fn missing(&self) -> Option<String> {
        let need = [
            (self.isolated_profile, tr("an isolated profile", "un profil isolé")),
            (self.keyboard, tr("keyboard input", "la saisie au clavier")),
            (self.navigation_guard, tr("a navigation guard", "une garde de navigation")),
            (self.png_frames, tr("PNG images", "des images PNG")),
        ];
        need.iter().find(|(ok, _)| !ok).map(|(_, name)| (*name).to_string())
    }
}

/// Largeur et hauteur d'une image PNG, d'après sa signature et son en-tête.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// Les dimensions d'une image du moteur, si elle est admise pour la taille courante.
fn frame_size(png: &[u8], viewport: Viewport) -> Option<(u32, u32)> {
    if png.len() > MAX_FRAME_BYTES {
        return None;
    }
    let (width, height) = png_dimensions(png)?;
    let limit = MAX_SIDE * u32::from(MAX_SCALE_PERCENT) / 100;
    let (max_w, max_h) = viewport.max_pixels();
    (width <= limit && height <= limit && width <= max_w.max(MIN_SIDE) * 2 && height <= max_h.max(MIN_SIDE) * 2).then_some((width, height))
}

// ---------- logique d'un onglet ----------

/// La logique d'un onglet, sans E/S : entrées et événements en commandes, état publié.
#[derive(Debug)]
pub struct TabState {
    session: String,
    tab: TabId,
    origin: PreviewOrigin,
    link_mode: LinkMode,
    generation: Generation,
    /// Dernier document réellement chargé, même si un autre est en attente.
    committed_generation: Generation,
    url: String,
    /// La dernière adresse admise validée : point de reprise.
    resume_url: String,
    status: PreviewStatus,
    viewport: Viewport,
    focus: FocusInfo,
    can_go_back: bool,
    can_go_forward: bool,
    /// Une navigation a commencé et n'est pas encore validée : ses images sont écartées.
    awaiting_commit: bool,
    pending: Option<(PendingNavigation, Option<String>)>,
    next_pending: u64,
    frame: Option<PreviewFrame>,
    dropped_frames: u64,
    refusal: Option<InputRefusal>,
    engine_error: Option<String>,
    /// US24 : capacités annoncées par le moteur de l'onglet.
    allow_pick: bool,
    allow_diagnostics: bool,
    /// US24 : le moteur doit démontrer ces capacités à chaque lancement.
    proof_check: bool,
    /// US24 : capacités démontrées par le processus courant.
    checked_pick: bool,
    checked_diagnostics: bool,
    next_pick: u64,
    picking: Option<proof::PickRequest>,
    pick: Option<PickResult>,
    next_diagnostic: u64,
    diagnostics: VecDeque<Diagnostic>,
    diagnostics_shared: Arc<Vec<Diagnostic>>,
    dropped_diagnostics: u64,
    /// US79 : le moteur annonce le relevé des champs.
    allow_fields: bool,
    /// US79 : le relevé reçu pour la prochaine image (`ack`).
    pending_fields: Option<(u32, RawFieldSurvey)>,
    pick_geometry: Option<Arc<RawFieldSurvey>>,
    /// U79-B01 : la capture fixe en cours, avec la navigation et la taille de sa demande.
    capturing: Option<(u64, Generation, Viewport)>,
    /// U23-A02 : la dernière vue annoncée par le moteur ([`EngineEvent::Resized`]) ; tant
    /// qu'elle n'est pas la vue demandée, ses images sont d'une vue antérieure.
    engine_view: Option<Viewport>,
    /// U23-A03 : le moteur a dit l'image affichée périmée ([`EngineEvent::Outdated`]) ; la
    /// prochaine image admise la remplace.
    outdated: bool,
    still: Option<StillCapture>,
    outside: OutsideAccess,
    outcomes: Outcomes,
    /// Les seuls ports de ce Mac que joint l'onglet de l'agent ([`Self::keep_to`]).
    servers: Option<Vec<u16>>,
}

impl TabState {
    pub fn new(session: String, tab: TabId, origin: PreviewOrigin, link_mode: LinkMode, start_url: String, viewport: Viewport) -> Self {
        Self {
            session,
            tab,
            origin,
            link_mode,
            generation: Generation(0),
            committed_generation: Generation(0),
            url: start_url.clone(),
            resume_url: start_url,
            status: PreviewStatus::Starting,
            viewport,
            focus: FocusInfo { foreground: true, ..FocusInfo::default() },
            can_go_back: false,
            can_go_forward: false,
            awaiting_commit: true,
            pending: None,
            next_pending: 1,
            frame: None,
            dropped_frames: 0,
            refusal: None,
            engine_error: None,
            allow_pick: false,
            allow_diagnostics: false,
            proof_check: false,
            checked_pick: false,
            checked_diagnostics: false,
            next_pick: 1,
            picking: None,
            pick: None,
            next_diagnostic: 1,
            diagnostics: VecDeque::new(),
            diagnostics_shared: Arc::default(),
            dropped_diagnostics: 0,
            allow_fields: false,
            pending_fields: None,
            pick_geometry: None,
            capturing: None,
            engine_view: None,
            outdated: false,
            still: None,
            outside: OutsideAccess::default(),
            outcomes: Outcomes::default(),
            servers: None,
        }
    }

    /// DEV-INS-307 : l'onglet que l'agent pilote ne joint que ces ports de ce Mac.
    pub fn keep_to(&mut self, ports: Vec<u16>) {
        self.servers = Some(ports);
    }

    pub fn kept_to_servers(&self) -> bool {
        self.servers.is_some()
    }

    /// US79 : le moteur de l'onglet relève les champs de chaque image (faux par défaut : sans
    /// annonce, aucun relevé n'est accepté et chaque image a une couverture incertaine).
    pub fn allow_fields(&mut self, on: bool) {
        self.allow_fields = on;
        if !on {
            self.pending_fields = None;
            self.pick_geometry = None;
        }
    }

    /// US24 : les capacités de preuve du moteur de l'onglet (fausses par défaut).
    pub fn allow_proof(&mut self, element_selection: bool, diagnostics: bool) {
        self.allow_pick = element_selection;
        self.allow_diagnostics = diagnostics;
    }

    /// US24 : les capacités annoncées restent fermées tant que le processus courant ne les a pas
    /// démontrées ([`EngineEvent::ProofCapabilities`]) ; chaque relance les referme.
    pub fn require_proof_check(&mut self) {
        self.proof_check = true;
        self.forget_proof_check();
    }

    fn forget_proof_check(&mut self) {
        self.checked_pick = false;
        self.checked_diagnostics = false;
    }

    fn can_pick(&self) -> bool {
        self.allow_pick && (!self.proof_check || self.checked_pick)
    }

    fn can_diagnose(&self) -> bool {
        self.allow_diagnostics && (!self.proof_check || self.checked_diagnostics)
    }

    fn diagnostics_changed(&mut self) {
        self.diagnostics_shared = Arc::new(self.diagnostics.iter().cloned().collect());
    }

    fn keep_diagnostic(&mut self, diagnostic: Option<Diagnostic>) {
        let Some(diagnostic) = diagnostic else { return };
        self.next_diagnostic += 1;
        if self.diagnostics.len() >= proof::MAX_DIAGNOSTICS {
            self.diagnostics.pop_front();
            self.dropped_diagnostics += 1;
        }
        self.diagnostics.push_back(diagnostic);
        self.diagnostics_changed();
    }

    /// U79-B01 : la capture fixe en cours se termine par `refusal`.
    fn resolve_still(&mut self, refusal: CaptureRefusal) {
        if let Some((id, generation, _)) = self.capturing.take() {
            self.still = Some(StillCapture { id, generation, outcome: Err(refusal) });
        }
    }

    /// U79-B01 : une demande de capture fixe ; elle se termine toujours dans
    /// [`TabSnapshot::still`], tout de suite si elle ne peut pas partir.
    fn request_still(&mut self, id: u64) -> Vec<EngineCommand> {
        // Une demande plus récente remplace la précédente, qui ne reviendra pas.
        self.resolve_still(CaptureRefusal::NotReady);
        self.capturing = Some((id, self.generation, self.viewport));
        let refusal = if !self.allow_fields {
            Some(CaptureRefusal::Unsupported)
        } else if self.status != PreviewStatus::Live || self.awaiting_commit || !self.engine_running() {
            Some(CaptureRefusal::NotReady)
        } else {
            None
        };
        match refusal {
            Some(refusal) => {
                self.resolve_still(refusal);
                vec![]
            }
            None => vec![EngineCommand::Capture { id }],
        }
    }

    /// U79-B01 : la réponse du moteur à la capture `id` ; écartée si une autre l'a remplacée.
    fn captured(&mut self, id: u64, outcome: Result<CapturedStill, CaptureRefusal>) {
        let Some((want, generation, viewport)) = self.capturing.filter(|c| c.0 == id) else { return };
        self.capturing = None;
        let outcome = match outcome {
            Err(refusal) => Err(refusal),
            // La page a changé de navigation ou de taille depuis la demande.
            Ok(_) if generation != self.generation || viewport != self.viewport || self.awaiting_commit => Err(CaptureRefusal::NotReady),
            // U23-A01 : relevée à d'autres dimensions que la vue des masques. Le moteur n'a pas
            // encore pris la taille, ou l'a perdue ; le pilote la lui renvoie. Ce n'est pas un
            // mouvement de la page.
            Ok(still) if still.survey.page.is_some_and(|p| p.width != f64::from(self.viewport.width) || p.height != f64::from(self.viewport.height)) => {
                Err(CaptureRefusal::Resized)
            }
            Ok(still) => match frame_size(&still.png, self.viewport) {
                Some((width, height)) => {
                    let fields = FieldCover::from_survey(&RawFieldSurvey { scrolled: None, moving: false, ..still.survey }, self.viewport);
                    if fields.moving {
                        Err(CaptureRefusal::Moving)
                    } else {
                        Ok(PreviewFrame { tab: self.tab, generation, width, height, png: still.png.into(), fields })
                    }
                }
                None => Err(CaptureRefusal::Failed),
            },
        };
        self.still = Some(StillCapture { id: want, generation, outcome });
    }

    /// U79-B02 : la capture fixe attendue, pour borner son attente dès la demande.
    pub fn still_pending(&self) -> Option<u64> {
        self.capturing.map(|(id, _, _)| id)
    }

    /// U79-B02 : la capture `id` attend depuis [`STILL_TIMEOUT`], ou n'a pas pu partir vers le
    /// processus (file pleine, moteur fermé) : elle échoue aussitôt, une réponse tardive est
    /// écartée.
    pub fn expire_still(&mut self, id: u64) {
        if self.still_pending() == Some(id) {
            self.resolve_still(CaptureRefusal::Failed);
        }
    }

    /// Une sélection en attente se termine sans réponse utilisable (moteur perdu, fermeture).
    fn abandon_pick(&mut self) {
        self.invalidate_pick(proof::DriftCause::Stopped);
        if let Some(request) = self.picking.take() {
            self.pick = Some(request.resolve(None, self.generation, self.viewport, &PreviewStatus::Closed));
        }
    }

    pub fn snapshot(&self) -> TabSnapshot {
        // Pendant une relance, l'image de l'ancien processus reste signalée comme figée.
        let frozen = matches!(self.status, PreviewStatus::Frozen(_) | PreviewStatus::Closed | PreviewStatus::Starting);
        TabSnapshot {
            session: self.session.clone(),
            tab: self.tab,
            generation: self.generation,
            origin: self.origin.text(),
            link_mode: self.link_mode,
            url: self.url.clone(),
            status: self.status.clone(),
            viewport: self.viewport,
            focus: self.focus.clone(),
            can_go_back: self.can_go_back,
            can_go_forward: self.can_go_forward,
            pending: self.pending.as_ref().map(|(p, _)| p.clone()),
            frame: self.frame.clone(),
            pick_geometry: self.pick_geometry.clone(),
            // U23-A01 : l'image d'une autre vue (avant un changement de taille) n'est plus la page.
            frame_is_stale: frozen || self.stale_frame().is_some(),
            dropped_frames: self.dropped_frames,
            refusal: self.refusal,
            engine_error: self.engine_error.clone(),
            picking: self.picking.is_some(),
            pick: self.pick.clone(),
            diagnostics: self.diagnostics_shared.clone(),
            dropped_diagnostics: self.dropped_diagnostics,
            element_selection: self.can_pick(),
            diagnostics_available: self.can_diagnose(),
            capturing: self.capturing.is_some(),
            still: self.still.clone(),
            outside: self.outside.clone(),
            outcomes: self.outcomes.clone(),
        }
    }

    /// U23-A01, U23-A02 : l'image affichée n'est pas la page de la navigation ou de la vue
    /// courante ; U23-A03 : ou le moteur l'a dite périmée (son rendu ne la remplace plus). Rend la
    /// cause.
    fn stale_frame(&self) -> Option<proof::DriftCause> {
        let frame = self.frame.as_ref()?;
        if frame.generation != self.generation {
            Some(proof::DriftCause::Navigated)
        } else if frame.fields.viewport != self.viewport {
            Some(proof::DriftCause::Resized)
        } else if self.outdated {
            Some(proof::DriftCause::Stopped)
        } else {
            None
        }
    }

    // Le consommateur peut manquer un état intermédiaire. Conserver l’identité de
    // la réponse à son clic, tout en retirant l’élément dès que sa géométrie est périmée.
    fn invalidate_pick(&mut self, cause: proof::DriftCause) {
        self.pick_geometry = None;
        if let Some(pick) = self.pick.as_mut().filter(|p| matches!(p.outcome, PickOutcome::Found(_))) {
            pick.outcome = PickOutcome::Drifted(cause);
        }
    }

    fn begin_navigation(&mut self) {
        self.invalidate_pick(proof::DriftCause::Navigated);
        self.resolve_still(CaptureRefusal::NotReady);
        self.focus.editable = false;
        self.focus.element = None;
        self.generation.0 += 1;
        self.awaiting_commit = true;
        self.status = PreviewStatus::Loading;
    }

    // Une navigation annulée avant validation laisse le même document au
    // premier plan. Une image antérieure à ce document reste périmée.
    fn keep_document(&mut self) {
        self.awaiting_commit = false;
        if let Some(frame) = self.frame.as_mut().filter(|f| f.generation == self.committed_generation) {
            frame.generation = self.generation;
        }
        self.committed_generation = self.generation;
    }

    /// L'adresse est celle de l'onglet ou, pour l'onglet de l'agent, d'un autre serveur du fil.
    fn admits(&self, url: &str) -> bool {
        self.origin.admits(url)
            || self.servers.as_ref().is_some_and(|ports| parse_origin(url).is_some_and(|o| ports.contains(&o.port) && self.origin.is_this_mac(&o.host)))
    }

    /// Une adresse refusée : l'utilisateur en décide, sauf dans l'onglet de l'agent, où elle est
    /// abandonnée et nommée ; la page courante reste.
    fn turn_away(&mut self, url: &str, cause: NavigationCause, request: Option<String>) -> Vec<EngineCommand> {
        if self.servers.is_none() {
            self.block(url, cause, request);
            return vec![];
        }
        let origin = foreign_origin(url);
        if !self.outside.blocked.contains(&origin) {
            self.outside.blocked.push(origin);
        }
        match request {
            Some(request) => {
                self.keep_document();
                vec![EngineCommand::Fail(request)]
            }
            None if cause == NavigationCause::Unexpected => vec![EngineCommand::Navigate(self.resume_url.clone())],
            None => vec![],
        }
    }

    fn block(&mut self, url: &str, cause: NavigationCause, request: Option<String>) {
        let id = self.next_pending;
        self.next_pending += 1;
        let pending = PendingNavigation { id, url: truncate(url, MAX_URL_LEN), origin: foreign_origin(url), cause };
        self.pending = Some((pending, request));
        self.status = PreviewStatus::Blocked;
    }

    /// Une entrée de l'utilisateur. Un refus est aussi gardé dans l'état publié.
    pub fn input(&mut self, input: PreviewInput) -> Result<Vec<EngineCommand>, InputRefusal> {
        let commands = self.prepare_input(input)?;
        if commands.iter().any(EngineCommand::navigates) {
            self.begin_navigation();
        }
        Ok(commands)
    }

    // Le pilote diffère le changement de génération jusqu’au contrôle du
    // processus et au dépôt de la commande. Un refus garde le document intact.
    fn prepare_input(&mut self, input: PreviewInput) -> Result<Vec<EngineCommand>, InputRefusal> {
        let result = self.apply_input(input);
        self.refusal = result.as_ref().err().copied();
        result
    }

    /// Les bornes qui ne dépendent pas de l'état (vérifiables avant la file).
    pub fn validate(input: &PreviewInput, viewport: &Viewport) -> Result<(), InputRefusal> {
        match input {
            PreviewInput::Click { x, y, .. } | PreviewInput::Move { x, y } | PreviewInput::Pick { x, y } => {
                viewport.contains(*x, *y).then_some(()).ok_or(InputRefusal::OutOfBounds)
            }
            PreviewInput::Scroll { x, y, dx, dy } => {
                (viewport.contains(*x, *y) && dx.is_finite() && dy.is_finite()).then_some(()).ok_or(InputRefusal::OutOfBounds)
            }
            PreviewInput::Text(t) if t.is_empty() || t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') => Err(InputRefusal::InvalidText),
            PreviewInput::Text(t) if t.chars().count() > MAX_TEXT_CHARS => Err(InputRefusal::TooLong),
            PreviewInput::Navigate(u) if u.len() > MAX_URL_LEN => Err(InputRefusal::TooLong),
            _ => Ok(()),
        }
    }

    fn apply_input(&mut self, input: PreviewInput) -> Result<Vec<EngineCommand>, InputRefusal> {
        // Taille et premier plan restent réglables sans moteur : appliqués au démarrage.
        match input {
            PreviewInput::Resize(v) => {
                let v = Viewport::clamped(v.width, v.height, v.scale_percent);
                if v != self.viewport {
                    self.invalidate_pick(proof::DriftCause::Resized);
                    self.resolve_still(CaptureRefusal::NotReady);
                }
                self.viewport = v;
                return Ok(if self.engine_running() { vec![EngineCommand::Resize(v)] } else { vec![] });
            }
            PreviewInput::Foreground(f) => {
                if !f {
                    self.pick_geometry = None;
                }
                self.focus.foreground = f;
                return Ok(if self.engine_running() { vec![EngineCommand::Foreground(f)] } else { vec![] });
            }
            // U79-B01 : jamais refusée comme entrée ; son issue est publiée dans `still`.
            PreviewInput::Capture { id } => return Ok(self.request_still(id)),
            _ => {}
        }
        if matches!(input, PreviewInput::Pick { .. }) && !self.can_pick() {
            return Err(InputRefusal::Unsupported);
        }
        Self::validate(&input, &self.viewport)?;
        match self.status {
            PreviewStatus::Starting => return Err(InputRefusal::Starting),
            // Aucun document à protéger : une autre adresse du même serveur remplace la première.
            PreviewStatus::Frozen(FreezeReason::NoPage) if matches!(&input, PreviewInput::Navigate(url) if self.admits(url)) => {
                if let PreviewInput::Navigate(url) = &input {
                    self.url = url.clone();
                    self.resume_url = url.clone();
                }
            }
            PreviewStatus::Frozen(_) => return Err(InputRefusal::Frozen),
            PreviewStatus::Blocked => return Err(InputRefusal::DecisionPending),
            PreviewStatus::Closed => return Err(InputRefusal::Closed),
            PreviewStatus::Loading | PreviewStatus::Live => {}
        }
        Ok(match input {
            PreviewInput::Click { x, y, button, count, modifiers } => {
                vec![EngineCommand::Click { x, y, button, count: count.clamp(1, 3), modifiers }, EngineCommand::QueryFocus]
            }
            PreviewInput::Move { x, y } => vec![EngineCommand::Move { x, y }],
            PreviewInput::Scroll { x, y, dx, dy } => {
                self.pick_geometry = None;
                vec![EngineCommand::Scroll { x, y, dx, dy }]
            }
            PreviewInput::Text(t) => vec![EngineCommand::Text(t)],
            PreviewInput::Key { key, modifiers } => {
                let mut cmds = vec![EngineCommand::Key { key, modifiers }];
                if key == Key::Tab {
                    cmds.push(EngineCommand::QueryFocus);
                }
                cmds
            }
            PreviewInput::Navigate(url) => {
                if self.admits(&url) {
                    vec![EngineCommand::Navigate(url)]
                } else {
                    self.turn_away(&url, NavigationCause::Typed, None)
                }
            }
            PreviewInput::Back if !self.can_go_back => return Err(InputRefusal::NoHistory),
            PreviewInput::Forward if !self.can_go_forward => return Err(InputRefusal::NoHistory),
            PreviewInput::Back => vec![EngineCommand::Back],
            PreviewInput::Forward => vec![EngineCommand::Forward],
            PreviewInput::Reload => vec![EngineCommand::Reload],
            PreviewInput::Pick { x, y } => {
                if self.status != PreviewStatus::Live || self.awaiting_commit {
                    return Err(InputRefusal::Loading);
                }
                let id = self.next_pick;
                self.next_pick += 1;
                let request = proof::PickRequest { id, generation: self.generation, viewport: self.viewport, point: (x, y) };
                // U23-A02 : le point vise l'image affichée ; d'une autre vue ou d'une autre page,
                // elle ne montre pas ce qui est sous ce point. Refusée ; la sélection en attente se
                // termine sur la cause, pour ne pas attendre une réponse qui ne viendra pas.
                if let Some(cause) = self.stale_frame() {
                    self.pick = Some(proof::PickResult { id, generation: request.generation, viewport: request.viewport, point: request.point, outcome: PickOutcome::Drifted(cause) });
                    return Err(InputRefusal::StaleFrame);
                }
                self.picking = Some(request);
                vec![EngineCommand::Pick { id, x, y }]
            }
            PreviewInput::Resize(_) | PreviewInput::Foreground(_) | PreviewInput::Capture { .. } => vec![],
        })
    }

    fn engine_running(&self) -> bool {
        !matches!(self.status, PreviewStatus::Starting | PreviewStatus::Closed | PreviewStatus::Frozen(FreezeReason::EngineStopped | FreezeReason::StartFailed(_)))
    }

    /// Un événement du moteur.
    pub fn event(&mut self, event: EngineEvent) -> Vec<EngineCommand> {
        let mut main = false;
        let commands = self.prepare_event(event, &mut main);
        if main || commands.iter().any(EngineCommand::navigates) {
            self.begin_navigation();
        }
        commands
    }

    // Le pilote attend l'envoi réussi. Seule la continuation du document
    // principal change la génération, jamais celle d'un cadre secondaire.
    fn prepare_event(&mut self, event: EngineEvent, main: &mut bool) -> Vec<EngineCommand> {
        if self.status == PreviewStatus::Closed {
            return vec![];
        }
        match event {
            EngineEvent::Ready => {
                if self.status != PreviewStatus::Starting {
                    return vec![];
                }
                vec![EngineCommand::Resize(self.viewport), EngineCommand::Foreground(self.focus.foreground), EngineCommand::Navigate(self.resume_url.clone())]
            }
            EngineEvent::NavigationRequest { request, url, main_frame, redirect } => {
                let admitted = self.admits(&url);
                if !main_frame {
                    return vec![if admitted { EngineCommand::Continue(request) } else { EngineCommand::Fail(request) }];
                }
                if self.pending.is_some() || matches!(self.status, PreviewStatus::Frozen(_)) {
                    return vec![EngineCommand::Fail(request)];
                }
                if admitted {
                    *main = true;
                    vec![EngineCommand::Continue(request)]
                } else {
                    let cause = if redirect { NavigationCause::Redirect } else { NavigationCause::Link };
                    self.turn_away(&url, cause, Some(request))
                }
            }
            EngineEvent::Committed { url } => {
                if self.admits(&url) {
                    self.url = truncate(&url, MAX_URL_LEN);
                    self.resume_url = self.url.clone();
                    self.awaiting_commit = false;
                    self.committed_generation = self.generation;
                    self.outcomes.pages += 1;
                    self.outcomes.file = None;
                    // Les erreurs des navigations antérieures ne concernent plus ce document.
                    let generation = self.generation;
                    if self.diagnostics.iter().any(|d| d.generation != generation) {
                        self.diagnostics.retain(|d| d.generation == generation);
                        self.diagnostics_changed();
                    }
                    if self.status == PreviewStatus::Starting {
                        self.status = PreviewStatus::Loading;
                    }
                } else if url == "about:blank" {
                    // La page vide de départ du moteur.
                } else if url.starts_with("chrome-error:") {
                    self.status = PreviewStatus::Frozen(FreezeReason::ServerUnreachable(tr("error page", "page d’erreur").into()));
                } else {
                    // Validation étrangère sans requête interceptée : rien de ce document n'est montré.
                    self.invalidate_pick(proof::DriftCause::Navigated);
                    self.generation.0 += 1;
                    self.awaiting_commit = true;
                    let stale = self.pending.take().and_then(|(_, request)| request);
                    let next = self.turn_away(&url, NavigationCause::Unexpected, None);
                    return stale.map(EngineCommand::Fail).into_iter().chain(next).collect();
                }
                vec![]
            }
            EngineEvent::SameDocument { url } => {
                if self.admits(&url) && matches!(self.status, PreviewStatus::Live | PreviewStatus::Loading) {
                    self.url = truncate(&url, MAX_URL_LEN);
                    self.resume_url = self.url.clone();
                    // Une ancre ou un retour dans ce document ne produit pas de
                    // nouveau chargement. Les pixels restent ceux du même document.
                    if self.awaiting_commit {
                        self.keep_document();
                        self.status = PreviewStatus::Live;
                        return vec![EngineCommand::QueryFocus];
                    }
                }
                vec![]
            }
            EngineEvent::History { can_go_back, can_go_forward } => {
                self.can_go_back = can_go_back;
                self.can_go_forward = can_go_forward;
                vec![]
            }
            EngineEvent::Loaded => {
                if self.status == PreviewStatus::Loading && !self.awaiting_commit {
                    self.status = PreviewStatus::Live;
                }
                vec![EngineCommand::QueryFocus]
            }
            EngineEvent::LoadFailed { error, .. } => {
                if error.contains("ERR_ABORTED") {
                    // Abandon voulu (décision, nouvelle navigation) : la page courante reste.
                    if self.awaiting_commit {
                        self.keep_document();
                    }
                    if self.status == PreviewStatus::Loading {
                        self.status = PreviewStatus::Live;
                    }
                } else if !matches!(self.status, PreviewStatus::Frozen(_)) {
                    self.status = PreviewStatus::Frozen(FreezeReason::ServerUnreachable(truncate(&error, MAX_ERROR_CHARS)));
                }
                vec![]
            }
            EngineEvent::InputDropped(refusal) => {
                self.refusal = Some(refusal);
                vec![]
            }
            EngineEvent::NoPage { answered, kept } => {
                self.outcomes.unopened += 1;
                self.outcomes.answered = answered;
                if !kept {
                    // Aucun document à garder : une surface vide ne se dit pas « En direct ».
                    if matches!(self.status, PreviewStatus::Loading | PreviewStatus::Live) {
                        self.status = PreviewStatus::Frozen(FreezeReason::NoPage);
                    }
                    return vec![];
                }
                if self.awaiting_commit && self.status == PreviewStatus::Loading {
                    self.keep_document();
                    self.status = PreviewStatus::Live;
                    return vec![EngineCommand::QueryFocus];
                }
                vec![]
            }
            EngineEvent::DownloadRefused { name } => {
                self.outcomes.downloads += 1;
                self.outcomes.file = Some(file_name(&name));
                vec![]
            }
            EngineEvent::Frame { png, ack } => {
                if !self.accept_frame(png, ack) {
                    self.pick_geometry = None;
                    self.dropped_frames += 1;
                }
                vec![EngineCommand::AckFrame(ack)]
            }
            EngineEvent::Focus { editable, element } => {
                self.focus.editable = editable;
                self.focus.element = element.map(|e| truncate(&e, MAX_ELEMENT_CHARS));
                vec![]
            }
            EngineEvent::Popup { url } => {
                if self.pending.is_none() && !matches!(self.status, PreviewStatus::Frozen(_)) {
                    return self.turn_away(&url, NavigationCause::NewWindow, None);
                }
                vec![]
            }
            EngineEvent::RendererCrashed => {
                self.status = PreviewStatus::Frozen(FreezeReason::RendererCrashed);
                vec![]
            }
            EngineEvent::StartFailed(e) => {
                self.status = PreviewStatus::Frozen(FreezeReason::StartFailed(truncate(&e, MAX_ERROR_CHARS)));
                self.forget_proof_check();
                vec![]
            }
            EngineEvent::Protocol(e) => {
                self.engine_error = Some(truncate(&e, MAX_ERROR_CHARS));
                vec![]
            }
            EngineEvent::Console { level, text, at_ms } => {
                if self.can_diagnose() {
                    let d = Diagnostic::console(self.next_diagnostic, self.generation, at_ms, level, &text);
                    self.keep_diagnostic(d);
                }
                vec![]
            }
            EngineEvent::RequestFailed { method, url, status, failure, at_ms } => {
                if self.can_diagnose() {
                    let d = Diagnostic::request(self.next_diagnostic, self.generation, at_ms, &method, &url, status, failure.as_deref());
                    self.keep_diagnostic(d);
                }
                vec![]
            }
            EngineEvent::Picked { id, element } => {
                if let Some(request) = self.picking.take_if(|r| r.id == id) {
                    self.pick = Some(request.resolve(element.as_ref(), self.generation, self.viewport, &self.status));
                }
                vec![]
            }
            EngineEvent::Fields { ack, survey } => {
                // Sans annonce, un relevé ne rend jamais une couverture complète.
                self.pending_fields = self.allow_fields.then_some((ack, survey));
                vec![]
            }
            EngineEvent::Captured { id, outcome } => {
                self.captured(id, outcome);
                vec![]
            }
            EngineEvent::Resized(v) => {
                self.engine_view = Some(v);
                vec![]
            }
            EngineEvent::HostRequested(host, port) => {
                let blocked = match (&self.servers, self.origin.is_this_mac(&host)) {
                    (_, false) => Some(host),
                    // L'onglet de l'agent ne joint que les serveurs du fil : dire lequel a manqué.
                    (Some(ports), true) if !ports.contains(&port) => Some(format!("{host}:{port}")),
                    _ => None,
                };
                if let Some(blocked) = blocked.filter(|b| !self.outside.allowed && !self.outside.blocked.contains(b)) {
                    self.outside.blocked.push(blocked);
                }
                vec![]
            }
            // Reçue par la boucle de l'onglet, jamais par son état.
            EngineEvent::AgentDone { .. } => vec![],
            EngineEvent::Outdated => {
                self.pick_geometry = None;
                self.outdated = true;
                vec![]
            }
            EngineEvent::ProofCapabilities { element_selection, diagnostics } => {
                if self.proof_check {
                    self.checked_pick = element_selection;
                    self.checked_diagnostics = diagnostics;
                    // Une sélection ne survit pas à la perte de sa capacité : aucune cible inventée.
                    if !self.can_pick() {
                        if let Some(request) = self.picking.take() {
                            self.pick = Some(request.resolve(None, self.generation, self.viewport, &self.status));
                        }
                    }
                }
                vec![]
            }
        }
    }

    /// US79 : la couverture des champs de l'image `ack` : son propre relevé, reçu juste avant elle,
    /// et lui seul (U79-A02) ; sinon une couverture incertaine (aucun relevé, ou celui d'une autre
    /// image), sans aucun rectangle hérité.
    fn frame_fields(&mut self, ack: u32) -> FieldCover {
        let pending = self.pending_fields.take();
        let last = self.pick_geometry.take();
        if !self.allow_fields {
            return FieldCover::unsurveyed(self.viewport, CoverageGap::Unsupported);
        }
        match pending {
            Some((surveyed, survey)) if surveyed == ack => {
                let fields = FieldCover::from_survey(&survey, self.viewport);
                // Le masque agrandi et arrondi ne distingue ni un champ remplacé au même
                // endroit ni son déplacement d'une fraction de pixel. Garder le relevé exact.
                if fields.complete() && fields.page.is_some() {
                    self.pick_geometry = Some(last.filter(|raw| raw.concordant(&survey)).unwrap_or_else(|| Arc::new(survey)));
                }
                fields
            }
            Some(_) => FieldCover::unsurveyed(self.viewport, CoverageGap::Stale),
            None => FieldCover::unsurveyed(self.viewport, CoverageGap::Missing),
        }
    }

    fn accept_frame(&mut self, png: Vec<u8>, ack: u32) -> bool {
        let fields = self.frame_fields(ack);
        if self.awaiting_commit || matches!(self.status, PreviewStatus::Frozen(_) | PreviewStatus::Starting | PreviewStatus::Loading) {
            return false;
        }
        let Some((width, height)) = frame_size(&png, self.viewport) else { return false };
        // U23-A02 : partie du moteur avant qu'il prenne la vue demandée, elle est d'une autre vue,
        // même de mêmes proportions (1024 × 768 à 100 %, puis 512 × 384 à 200 %).
        if self.engine_view.is_some_and(|v| v != self.viewport) {
            return false;
        }
        self.frame = Some(PreviewFrame { tab: self.tab, generation: self.generation, width, height, png: png.into(), fields });
        self.outdated = false;
        true
    }

    /// Réponse à une navigation suspendue ; rend l'ouverture externe choisie.
    pub fn decide(&mut self, id: u64, decision: Decision) -> Result<(Vec<EngineCommand>, Option<ExternalOpen>), InputRefusal> {
        let result = self.prepare_decision(id, decision)?;
        if result.0.iter().any(EngineCommand::navigates) {
            self.begin_navigation();
        }
        Ok(result)
    }

    fn prepare_decision(&mut self, id: u64, decision: Decision) -> Result<(Vec<EngineCommand>, Option<ExternalOpen>), InputRefusal> {
        let Some((pending, request)) = self.pending.take_if(|(p, _)| p.id == id) else { return Err(InputRefusal::StaleDecision) };
        let external = (decision == Decision::OpenExternally).then(|| ExternalOpen { url: pending.url.clone() });
        let mut cmds = Vec::new();
        if let Some(request) = request {
            cmds.push(EngineCommand::Fail(request));
            if !matches!(self.status, PreviewStatus::Frozen(_)) {
                self.keep_document();
            }
        }
        if matches!(self.status, PreviewStatus::Frozen(_)) {
            return Ok((cmds, external));
        }
        if pending.cause == NavigationCause::Unexpected {
            cmds.push(EngineCommand::Navigate(self.resume_url.clone()));
        } else {
            self.status = if self.awaiting_commit { PreviewStatus::Loading } else { PreviewStatus::Live };
        }
        Ok((cmds, external))
    }

    /// Le serveur ne répond plus (relevé US22 ou signal de la vue).
    pub fn server_lost(&mut self) {
        if !matches!(self.status, PreviewStatus::Frozen(_) | PreviewStatus::Closed) {
            self.status = PreviewStatus::Frozen(FreezeReason::ServerUnreachable(tr("server stopped", "serveur arrêté").into()));
        }
    }

    /// Le processus de rendu a disparu.
    pub fn engine_lost(&mut self) {
        if self.status != PreviewStatus::Closed && !matches!(self.status, PreviewStatus::Frozen(FreezeReason::StartFailed(_))) {
            self.status = PreviewStatus::Frozen(FreezeReason::EngineStopped);
        }
        self.abandon_pick();
        self.resolve_still(CaptureRefusal::NotReady);
        // US24 : le prochain processus devra redémontrer ses capacités.
        self.forget_proof_check();
        // Les requêtes suspendues sont mortes avec lui.
        if let Some((_, Some(_))) = &self.pending {
            self.pending = None;
        }
    }

    /// DEV-INS-323 : l'accord est donné ; l'onglet attend un moteur neuf, sur la même page.
    fn allow_outside(&mut self) {
        self.outside = OutsideAccess { allowed: true, blocked: vec![] };
        self.engine_lost();
        self.status = PreviewStatus::Starting;
        self.pending = None;
    }

    /// Reprise explicite d'un onglet figé ; une seconde demande est refusée.
    pub fn resume(&mut self) -> Result<Resume, InputRefusal> {
        let PreviewStatus::Frozen(reason) = &self.status else { return Err(InputRefusal::NotFrozen) };
        Ok(match reason {
            FreezeReason::EngineStopped | FreezeReason::StartFailed(_) => {
                self.status = PreviewStatus::Starting;
                self.pending = None;
                self.forget_proof_check();
                Resume::Relaunch
            }
            FreezeReason::RendererCrashed | FreezeReason::ServerUnreachable(_) | FreezeReason::ResumeRefused(_) | FreezeReason::NoPage => {
                self.begin_navigation();
                Resume::Commands(vec![EngineCommand::Navigate(self.resume_url.clone())])
            }
        })
    }

    /// Un refus constaté hors d'une entrée (décision périmée, reprise inutile).
    pub fn note_refusal(&mut self, refusal: InputRefusal) {
        self.refusal = Some(refusal);
    }

    pub fn close(&mut self) {
        self.status = PreviewStatus::Closed;
        self.pending = None;
        self.abandon_pick();
        self.resolve_still(CaptureRefusal::NotReady);
    }
}
