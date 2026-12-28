//! US24 · T120 : preuve web tirée d'un onglet d'aperçu (FR-024). Contrat complet :
//! `docs/preuve-web.md`.
//!
//! Tout ce qui vient de la page est externe et ne donne aucun droit. Ce module filtre avant toute
//! conservation :
//!
//! - adresses : identifiants, fragment et valeurs de paramètres retirés ([`redact_url`]) ;
//! - textes de la page (console, nom d'élément) : caractères de contrôle retirés, adresses
//!   expurgées, longueur bornée ([`redact_text`]) ;
//! - requêtes : méthode, adresse expurgée, statut et motif d'échec. Le vocabulaire du moteur ne
//!   porte ni en-tête, ni cookie, ni corps : rien de tel ne peut être conservé ni transféré ;
//! - élément choisi : description minimale (balise, rôle, nom court, rectangle visible). Le nom
//!   d'un champ de saisie n'est jamais retenu, il pourrait être sa valeur ;
//! - images : décodées, masquées dans leurs pixels, annotées et recadrées avant tout encodage
//!   ([`compose`]) ; aucune autre copie ne sort de ce module ;
//! - prise animée : images de la seule navigation courante, 30 s au plus ([`ClipRecorder`]).
//!   Une navigation, un changement de taille, un arrêt du rendu ou la fermeture rendent la prise
//!   incomplète, jamais envoyée d'elle-même.
//!
//! Les diagnostics et la sélection sont qualifiés par la [`Generation`] de la navigation. Les
//! capacités correspondantes sont annoncées par le moteur ([`super::EngineCapabilities`]). Le
//! moteur réel du Mac les démontre à chaque lancement avant de les ouvrir ([`super::cdp`]).

use std::io::{Read as _, Write as _};
use std::sync::Arc;

use serde::Serialize;

use super::{Generation, PreviewFrame, PreviewStatus, TabId, TabSnapshot, Viewport, MAX_FRAME_BYTES};
use crate::i18n::tr;

// ---------- limites ----------

/// Durée maximale d'une prise animée.
pub const MAX_CLIP_MS: i64 = 30_000;
/// Écart minimal entre deux images retenues d'une prise.
pub const CLIP_FRAME_GAP_MS: i64 = 100;
/// Images d'une prise.
pub const MAX_CLIP_FRAMES: usize = 300;
/// Octets PNG reçus gardés pour une prise.
pub const MAX_CLIP_BYTES: usize = 24 * 1024 * 1024;
/// Diagnostics gardés par onglet (les plus anciens partent).
pub const MAX_DIAGNOSTICS: usize = 50;
/// Message d'un diagnostic.
pub const MAX_DIAGNOSTIC_CHARS: usize = 300;
/// Nom court d'un élément.
pub const MAX_ELEMENT_NAME: usize = 64;
/// Adresse retenue.
pub const MAX_REDACTED_URL: usize = 512;
/// Pixels d'une image décodée.
pub const MAX_DECODED_PIXELS: u64 = 4096 * 4096;
/// Remplace une valeur retirée.
pub const MASK: &str = "***";
/// Couleur du contour d'une zone annotée, dans l'image envoyée.
pub const ZONE_COLOR: [u8; 4] = [235, 64, 52, 255];
/// Épaisseur du contour d'une zone, en pixels.
pub const ZONE_STROKE: u32 = 3;
/// Couleur d'un masque : opaque, elle remplace les pixels.
pub const MASK_COLOR: [u8; 4] = [0, 0, 0, 255];

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

// ---------- expurgation ----------

/// Une adresse sans identifiants, sans fragment ni valeurs de paramètres ; les segments de
/// chemin qui ressemblent à des jetons sont masqués. Rend l'adresse et le nombre de retraits.
pub fn redact_url(url: &str) -> (String, usize) {
    let url: String = url.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect();
    let Some((scheme, rest)) = url.split_once("://").filter(|(s, _)| matches!(s.to_ascii_lowercase().as_str(), "http" | "https" | "ws" | "wss")) else {
        // data:, blob:, javascript:… : seul le schéma, jamais le contenu.
        let scheme = url.split(':').next().unwrap_or_default();
        let named = url.contains(':') && !scheme.is_empty() && scheme.len() <= 16 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        return if url == "about:blank" {
            (url, 0)
        } else if named {
            (format!("{}:{MASK}", scheme.to_ascii_lowercase()), 1)
        } else {
            (MASK.to_string(), usize::from(!url.is_empty()))
        };
    };
    let mut masked = 0;
    let (rest, fragment) = rest.split_once('#').map_or((rest, None), |(r, f)| (r, Some(f)));
    if fragment.is_some_and(|f| !f.is_empty()) {
        masked += 1;
    }
    let (before_query, query) = rest.split_once('?').map_or((rest, None), |(r, q)| (r, Some(q)));
    let (authority, path) = before_query.split_once('/').map_or((before_query, ""), |(a, p)| (a, p));
    let authority = match authority.rsplit_once('@') {
        Some((_, host)) => {
            masked += 1;
            host
        }
        None => authority,
    };
    let path: Vec<String> = path
        .split('/')
        .map(|segment| {
            let letters = segment.chars().any(|c| c.is_ascii_alphabetic());
            let digits = segment.chars().any(|c| c.is_ascii_digit());
            if segment.len() >= 20 && letters && digits {
                masked += 1;
                MASK.to_string()
            } else {
                truncate(segment, 80)
            }
        })
        .collect();
    let mut out = format!("{}://{}", scheme.to_ascii_lowercase(), authority.to_ascii_lowercase());
    if !before_query.contains('/') {
        // Pas de chemin.
    } else {
        out.push('/');
        out.push_str(&path.join("/"));
    }
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|pair| match pair.split_once('=') {
                Some((key, value)) if !value.is_empty() => {
                    masked += 1;
                    format!("{}={MASK}", truncate(key, 40))
                }
                Some((key, _)) => format!("{}=", truncate(key, 40)),
                None => truncate(pair, 40),
            })
            .collect();
        if !pairs.is_empty() {
            out.push('?');
            out.push_str(&pairs.join("&"));
        }
    }
    (truncate(&out, MAX_REDACTED_URL), masked)
}

/// Un texte de la page : contrôles retirés, adresses expurgées, `max` caractères au plus.
pub fn redact_text(text: &str, max: usize) -> (String, usize) {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut masked = 0;
    let words: Vec<String> = clean
        .split_whitespace()
        .map(|word| {
            let start = word.find("://").and_then(|at| word[..at].rfind(|c: char| !c.is_ascii_alphabetic()).map(|p| p + 1).or(Some(0)));
            match start {
                Some(start) if word.contains("://") => {
                    let end = word.rfind(|c: char| !matches!(c, ')' | ']' | '}' | '"' | '\'' | ',' | ';' | '.')).map_or(word.len(), |e| e + 1).max(start);
                    let (url, n) = redact_url(&word[start..end]);
                    masked += n;
                    format!("{}{url}{}", &word[..start], &word[end..])
                }
                _ => word.to_string(),
            }
        })
        .collect();
    let joined = words.join(" ");
    let trimmed = joined.trim();
    let out = if trimmed.chars().count() > max { format!("{}…", truncate(trimmed, max.saturating_sub(1))) } else { trimmed.to_string() };
    (out, masked)
}

// ---------- élément choisi ----------

/// Un rectangle en pixels CSS de la page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CssRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Ce que le moteur rapporte de l'élément sous le point choisi, avant tout filtrage.
#[derive(Clone, Debug, PartialEq)]
pub struct RawElement {
    pub tag: String,
    pub role: Option<String>,
    /// Nom accessible (jamais une valeur saisie).
    pub name: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// La description minimale retenue d'un élément.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PickedElement {
    pub tag: String,
    pub role: Option<String>,
    pub name: Option<String>,
    /// Partie visible, bornée à la page.
    pub rect: CssRect,
    /// Valeurs retirées du nom.
    pub masked: usize,
}

fn identifier(text: &str) -> Option<String> {
    let text = text.trim().to_ascii_lowercase();
    (!text.is_empty() && text.len() <= 32 && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(text)
}

impl PickedElement {
    /// Filtre un élément du moteur pour la page `viewport` ; `None` s'il n'est pas utilisable
    /// (balise invalide, rien de visible).
    pub fn filter(raw: &RawElement, viewport: Viewport) -> Option<Self> {
        let tag = identifier(&raw.tag)?;
        let role = raw.role.as_deref().and_then(identifier);
        let field = matches!(tag.as_str(), "input" | "textarea" | "select" | "option")
            || role.as_deref().is_some_and(|r| matches!(r, "textbox" | "searchbox" | "combobox" | "spinbutton"));
        let (name, masked) = match raw.name.as_deref().filter(|_| !field) {
            Some(name) => {
                let (name, masked) = redact_text(name, MAX_ELEMENT_NAME);
                (Some(name).filter(|n| !n.is_empty()), masked)
            }
            None => (None, 0),
        };
        let finite = [raw.x, raw.y, raw.width, raw.height].iter().all(|v| v.is_finite());
        if !finite || raw.width <= 0.0 || raw.height <= 0.0 {
            return None;
        }
        let x0 = raw.x.max(0.0).floor();
        let y0 = raw.y.max(0.0).floor();
        let x1 = (raw.x + raw.width).min(viewport.width as f32).ceil();
        let y1 = (raw.y + raw.height).min(viewport.height as f32).ceil();
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let rect = CssRect { x: x0 as u32, y: y0 as u32, width: (x1 - x0) as u32, height: (y1 - y0) as u32 };
        Some(Self { tag, role, name, rect, masked })
    }

    /// « button “Save” » : balise, rôle s'il diffère, nom court.
    pub fn label(&self) -> String {
        let mut out = self.tag.clone();
        if let Some(role) = self.role.as_ref().filter(|r| **r != self.tag) {
            out.push_str(&format!(" [{role}]"));
        }
        if let Some(name) = &self.name {
            out.push_str(&format!(" “{name}”"));
        }
        out
    }
}

/// Pourquoi une sélection n'a plus de cible valable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DriftCause {
    /// Une autre navigation a commencé entre le geste et la réponse.
    Navigated,
    /// La taille de la page a changé entre le geste et la réponse.
    Resized,
    /// Le rendu s'est arrêté avant la réponse.
    Stopped,
}

impl DriftCause {
    pub fn text(self) -> &'static str {
        match self {
            Self::Navigated => tr("The page changed during the selection.", "La page a changé pendant la sélection."),
            Self::Resized => tr("The page size changed during the selection.", "La taille de la page a changé pendant la sélection."),
            Self::Stopped => tr("The page stopped rendering during the selection.", "Le rendu de la page s’est arrêté pendant la sélection."),
        }
    }
}

/// Le résultat d'une sélection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum PickOutcome {
    Found(PickedElement),
    /// Rien d'utilisable sous le point (élément invisible, cadre étranger, refus du moteur).
    Inaccessible,
    Drifted(DriftCause),
}

/// Une sélection d'élément, qualifiée par la navigation et la taille du geste.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PickResult {
    pub id: u64,
    pub generation: Generation,
    pub viewport: Viewport,
    /// Le point choisi, en pixels CSS.
    pub point: (f32, f32),
    pub outcome: PickOutcome,
}

/// Une sélection demandée, en attente de la réponse du moteur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickRequest {
    pub id: u64,
    pub generation: Generation,
    pub viewport: Viewport,
    pub point: (f32, f32),
}

impl PickRequest {
    /// Le résultat de la réponse `element`, vérifié contre la navigation et la taille du moment.
    pub fn resolve(self, element: Option<&RawElement>, generation: Generation, viewport: Viewport, status: &PreviewStatus) -> PickResult {
        let outcome = if matches!(status, PreviewStatus::Frozen(_) | PreviewStatus::Closed) {
            PickOutcome::Drifted(DriftCause::Stopped)
        } else if generation != self.generation {
            PickOutcome::Drifted(DriftCause::Navigated)
        } else if viewport != self.viewport {
            PickOutcome::Drifted(DriftCause::Resized)
        } else {
            element.and_then(|e| PickedElement::filter(e, viewport)).map_or(PickOutcome::Inaccessible, PickOutcome::Found)
        };
        PickResult { id: self.id, generation: self.generation, viewport: self.viewport, point: self.point, outcome }
    }
}

// ---------- champs relevés (US79) ----------

/// Champs gardés pour une image ; au-delà, la couverture est incertaine.
pub const MAX_FIELDS: usize = 256;
/// Marge ajoutée autour d'un champ relevé (pixels CSS) : contour de focus, curseur, lissage.
pub const FIELD_MARGIN: u32 = 2;

/// Pourquoi les champs d'une image ne sont pas tous situés. Une image dont la couverture est
/// incertaine n'est jamais jointe telle quelle (`docs/preuve-web.md`) : seul un cadre opaque
/// situé peut être levé par un masque à la main qui le couvre ([`FieldCover::block`]) ; sinon la
/// pièce se retire ou la capture se refait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum CoverageGap {
    /// Le moteur n'annonce pas le relevé des champs.
    Unsupported,
    /// Aucun relevé n'accompagne cette image.
    Missing,
    /// Le relevé reçu est antérieur à cette image.
    Stale,
    /// Un cadre intégré visible (autre origine, isolé) ne peut pas être inspecté.
    OpaqueFrame,
    /// Le document entier est modifiable (`designMode`).
    EditableDocument,
    /// Trop de champs pour les relever tous.
    TooMany,
    /// U79-B01 : la position d'un champ ou d'un cadre n'a pas pu être établie.
    Unlocated,
    /// U79-B01 : les deux relevés qui encadrent l'image diffèrent (la page bougeait).
    Moving,
    /// U79-B01 : la capture de l'image fixe est en cours de vérification.
    Capturing,
    /// U23-A01 : la page relevée n'a pas la taille de la vue (taille pas encore appliquée par le
    /// moteur, ou restaurée par lui) ; le pilote la lui renvoie.
    Resized,
    /// Recette RC79B-A01 : une image du flux d'enregistrement non vérifiée.
    /// À 200 % elle peut n'être que le coin de la page, et ses masques tomber à côté.
    Recorded,
}

impl CoverageGap {
    pub fn text(self) -> &'static str {
        match self {
            Self::Unsupported => tr("This preview engine can’t locate input fields.", "Ce moteur d’aperçu ne sait pas situer les champs de saisie."),
            Self::Missing => tr("Input fields were not located for every image.", "Les champs de saisie n’ont pas été situés pour chaque image."),
            Self::Stale => tr("The field positions are older than an image.", "La position des champs est plus ancienne qu’une image."),
            Self::OpaqueFrame => tr("An embedded frame can’t be inspected for input fields.", "Un cadre intégré ne peut pas être inspecté pour ses champs de saisie."),
            Self::EditableDocument => tr("The whole page is editable.", "La page entière est modifiable."),
            Self::TooMany => tr("The page has too many input fields to locate them all.", "La page a trop de champs de saisie pour les situer tous."),
            Self::Unlocated => tr("The position of an input field or a frame couldn’t be established.", "La position d’un champ de saisie ou d’un cadre n’a pas pu être établie."),
            Self::Moving => tr("The page changed while the image was being taken.", "La page a changé pendant la prise de l’image."),
            Self::Capturing => tr("The capture is being checked.", "La capture est en cours de vérification."),
            Self::Resized => tr(
                "The page hasn’t taken the preview’s size yet. Capture again in a moment.",
                "La page n’a pas encore pris la taille de l’aperçu. Refais la capture dans un instant.",
            ),
            Self::Recorded => tr(
                "A recording image can be viewed but not added: its input fields can’t be checked.",
                "Une image d’enregistrement se regarde mais ne s’ajoute pas : ses champs de saisie ne peuvent pas être vérifiés.",
            ),
        }
    }
}

/// Un champ relevé par le moteur : identifiant opaque, stable dans un document, et rectangle en
/// pixels CSS de la vue. Jamais sa valeur ni son nom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawField {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// U79-A02 : la partie visible d'un cadre intégré que le relevé n'a pas pu inspecter, en pixels
/// CSS de la vue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// U79-B01 : la page au moment d'un relevé : document (son origine temporelle, propre à chaque
/// document), dimensions de la vue et défilement, en pixels CSS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurveyPage {
    pub document: f64,
    pub width: f64,
    pub height: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

/// Le relevé des champs d'une image, tel que le moteur le rapporte.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawFieldSurvey {
    pub fields: Vec<RawField>,
    /// Cadres intégrés visibles qui n'ont pas pu être inspectés.
    pub opaque_frames: u32,
    /// U79-A02 : leur partie visible ; ils ne sont situés que si chacun l'est.
    pub opaque: Vec<RawFrame>,
    /// Un document du relevé est entièrement modifiable.
    pub editable_document: bool,
    /// Le moteur a cessé de relever avant la fin.
    pub truncated: bool,
    /// Défilement du document principal entre l'image et le relevé (pixels CSS, relevé moins
    /// image), si le moteur le connaît : un champ qui défile avec la page était là, décalé
    /// d'autant, quand l'image a été rendue.
    pub scrolled: Option<(f32, f32)>,
    /// U79-B01 : document, dimensions et défilement au moment du relevé, si le moteur les donne.
    pub page: Option<SurveyPage>,
    /// U79-B01 : la géométrie d'un champ ou d'un cadre n'a pas pu être lue.
    pub unlocated: bool,
    /// U79-B01 : ce relevé diffère de celui qui précède l'image (autre document, autre taille,
    /// autre défilement ou autre géométrie) : rien ne dit lequel des deux l'image montre.
    pub moving: bool,
}

impl RawFieldSurvey {
    /// U79-B01 : deux relevés décrivent la même page : même document, mêmes dimensions, même
    /// défilement, mêmes champs aux mêmes places, mêmes cadres opaques. U79-B02 : sans page
    /// connue (document et dimensions), rien ne dit que c'est la même : ils ne concordent pas.
    pub fn concordant(&self, other: &Self) -> bool {
        self.page.is_some()
            && self.page == other.page
            && self.fields == other.fields
            && self.opaque_frames == other.opaque_frames
            && self.opaque == other.opaque
            && self.editable_document == other.editable_document
            && self.truncated == other.truncated
            && self.unlocated == other.unlocated
    }
}

/// La couverture des champs d'une image : rectangles masqués d'office (pixels CSS de la vue de
/// l'image), cadres opaques situés et, si elle est incomplète, pourquoi.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldCover {
    pub viewport: Viewport,
    pub rects: Arc<[CssRect]>,
    pub gap: Option<CoverageGap>,
    /// U79-A02 : la partie visible des cadres opaques de l'image, quand ils sont tous situés
    /// (vide sinon) : un masque à la main ne lève [`CoverageGap::OpaqueFrame`] que s'il les couvre.
    pub frames: Arc<[CssRect]>,
    /// U79-B01 : les deux relevés qui encadrent l'image diffèrent ([`RawFieldSurvey::moving`]) :
    /// l'image n'est ni retenue dans une prise ni envoyée comme image fixe.
    pub moving: bool,
    /// U79-B03 : la page que montre l'image (document, dimensions, défilement), quand ses relevés
    /// la situent sans doute : ni mouvement, ni défilement entre l'image et le relevé, valeurs
    /// finies. Elle seule permet de faire suivre les marques d'une image à l'autre.
    pub page: Option<SurveyPage>,
}

// U79-B03 : `page` ne retient que des valeurs finies (`FieldCover::from_survey`) : l'égalité est
// réflexive.
impl Eq for FieldCover {}

/// U79-A02 : ce qui retient encore une pièce de la preuve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldBlock {
    pub gap: CoverageGap,
    /// Un masque à la main qui couvre chaque cadre opaque situé, dans la zone envoyée, le lève.
    /// Faux pour une incertitude non localisable : la pièce se retire ou la capture se refait.
    pub maskable: bool,
}

/// U79-B01 : pourquoi une capture fixe vérifiée (deux relevés autour d'une image neuve) n'a pas
/// abouti. La pièce reste alors retenue ; une autre capture peut être demandée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum CaptureRefusal {
    /// Le moteur ne relève pas les champs (capacité non annoncée ou non démontrée).
    Unsupported,
    /// La page charge, ou son document ou sa taille ont changé pendant la capture.
    NotReady,
    /// Les deux relevés différaient, à chaque tentative.
    Moving,
    /// Un relevé ou l'image n'a pas pu être obtenu, ou pas à temps.
    Failed,
    /// U23-A01 : la page relevée n'a pas la taille de la vue annoncée.
    Resized,
}

impl CaptureRefusal {
    /// La raison affichée pour l'image retenue.
    pub fn gap(self) -> CoverageGap {
        match self {
            Self::Unsupported => CoverageGap::Unsupported,
            Self::NotReady | Self::Moving => CoverageGap::Moving,
            Self::Failed => CoverageGap::Missing,
            Self::Resized => CoverageGap::Resized,
        }
    }
}

/// U79-B01 : une image neuve du moteur (`Page.captureScreenshot`) et le relevé, identique avant
/// et après elle, qui la couvre.
#[derive(Clone, Debug, PartialEq)]
pub struct CapturedStill {
    pub png: Vec<u8>,
    pub survey: RawFieldSurvey,
}

/// Le rectangle CSS `(x, y, largeur, hauteur)` élargi de `margin`, coupé à la vue et arrondi
/// vers l'extérieur ; `None` s'il n'y est pas.
fn view_rect((x, y, width, height): (f32, f32, f32, f32), margin: f32, viewport: Viewport) -> Option<CssRect> {
    let x0 = (x - margin).max(0.0).floor();
    let y0 = (y - margin).max(0.0).floor();
    let x1 = (x + width + margin).min(viewport.width as f32).ceil();
    let y1 = (y + height + margin).min(viewport.height as f32).ceil();
    (width > 0.0 && height > 0.0 && x1 > x0 && y1 > y0).then_some(CssRect { x: x0 as u32, y: y0 as u32, width: (x1 - x0) as u32, height: (y1 - y0) as u32 })
}

fn finite(values: [f32; 4]) -> bool {
    values.iter().all(|v| v.is_finite())
}

impl FieldCover {
    /// Une image sans relevé utilisable.
    pub fn unsurveyed(viewport: Viewport, gap: CoverageGap) -> Self {
        Self { viewport, rects: Arc::from(Vec::new()), gap: Some(gap), frames: Arc::from(Vec::new()), moving: false, page: None }
    }

    /// U79-B01 : la même couverture, retenue pour `gap` (capture en cours ou refusée) : ses masques
    /// restent dessinés, aucun masque à la main ne la lève.
    pub fn withheld(&self, gap: CoverageGap) -> Self {
        Self { gap: Some(gap), frames: Arc::from(Vec::new()), moving: false, ..self.clone() }
    }

    /// La couverture d'une image d'après son relevé `raw`, pris juste après elle, et lui seul
    /// (U79-A02) : aucun rectangle ne vient du relevé d'une autre image.
    ///
    /// Les positions d'avant un défilement de la page principale entre l'image et le relevé
    /// (`raw.scrolled`) sont masquées en plus des positions relevées. Un cadre opaque situé l'est
    /// à ses deux positions de même. Une incertitude non localisable l'emporte sur un cadre opaque.
    pub fn from_survey(raw: &RawFieldSurvey, viewport: Viewport) -> Self {
        let fields: Vec<&RawField> = raw.fields.iter().take(MAX_FIELDS).collect();
        let illegible = fields.iter().any(|f| !finite([f.x, f.y, f.width, f.height]));
        let shift = raw.scrolled.filter(|(x, y)| x.is_finite() && y.is_finite() && (*x != 0.0 || *y != 0.0));
        // Chaque position relevée, puis, après un défilement, celle qu'il avait dans l'image.
        let positions = |(x, y, w, h): (f32, f32, f32, f32)| std::iter::once((x, y, w, h)).chain(shift.map(|(dx, dy)| (x + dx, y + dy, w, h)));
        let mut rects: Vec<CssRect> = Vec::new();
        for f in fields.iter().filter(|f| finite([f.x, f.y, f.width, f.height])) {
            rects.extend(positions((f.x, f.y, f.width, f.height)).filter_map(|p| view_rect(p, FIELD_MARGIN as f32, viewport)));
        }
        let located = raw.opaque.len() == raw.opaque_frames as usize && raw.opaque.iter().all(|r| finite([r.x, r.y, r.width, r.height]));
        let frames: Vec<CssRect> = if located {
            raw.opaque.iter().flat_map(|r| positions((r.x, r.y, r.width, r.height))).filter_map(|p| view_rect(p, 0.0, viewport)).collect()
        } else {
            Vec::new()
        };
        // Un cadre opaque situé mais hors de la vue n'est pas visible : il ne retient rien.
        let opaque = raw.opaque_frames > 0 && !(located && frames.is_empty());
        let gap = if raw.editable_document {
            Some(CoverageGap::EditableDocument)
        } else if raw.truncated || raw.fields.len() > MAX_FIELDS {
            Some(CoverageGap::TooMany)
        } else if illegible || raw.unlocated {
            // U79-B01 : une géométrie inconnue ne situe rien ; la pièce est retenue pour cela.
            Some(CoverageGap::Unlocated)
        } else if opaque {
            Some(CoverageGap::OpaqueFrame)
        } else {
            None
        };
        let frames = if gap == Some(CoverageGap::OpaqueFrame) { frames } else { Vec::new() };
        // U79-B02 : des dimensions relevées autres que celles de la vue qui convertit les masques
        // (autre écran, autre taille, réglages restaurés par le moteur) : la page a bougé.
        let resized = raw.page.is_some_and(|p| p.width != f64::from(viewport.width) || p.height != f64::from(viewport.height));
        let moving = raw.moving || resized;
        // U79-B03 : la page de l'image, seulement si rien ne dit qu'elle a bougé autour d'elle.
        let page = raw.page.filter(|p| !moving && shift.is_none() && [p.document, p.width, p.height, p.scroll_x, p.scroll_y].iter().all(|v| v.is_finite()));
        Self { viewport, rects: Arc::from(rects), gap, frames: Arc::from(frames), moving, page }
    }

    /// U79-B03 : cette image et `other` montrent la même vue CSS du même document, aux mêmes
    /// dimensions et au même défilement, d'après leurs relevés. Sans page située pour l'une ou
    /// l'autre, rien ne le dit : non.
    pub fn same_place(&self, other: &Self) -> bool {
        self.viewport == other.viewport && self.page.is_some() && self.page == other.page
    }

    /// Tous les champs de l'image sont situés, d'après deux relevés concordants.
    pub fn complete(&self) -> bool {
        self.gap.is_none() && !self.moving
    }

    /// U79-B01 : la raison qui retient l'image, mouvement compris.
    pub fn reason(&self) -> Option<CoverageGap> {
        if self.moving { Some(CoverageGap::Moving) } else { self.gap }
    }

    /// Les masques d'office en pixels d'une image de `bounds` pixels qui montre cette vue.
    pub fn pixel_masks(&self, bounds: (u32, u32)) -> Vec<PixelRect> {
        let css = (self.viewport.width, self.viewport.height);
        self.rects.iter().filter_map(|r| PixelRect::from_css(*r, css, bounds)).collect()
    }

    /// U79-A02 : la partie envoyée (`sent`, ou l'image entière) de chaque cadre opaque situé que
    /// les masques à la main `manual` ne couvrent pas entièrement, en pixels d'une image de
    /// `bounds`. Un masque hors de la zone envoyée ne couvre rien d'envoyé.
    pub fn open_frames(&self, bounds: (u32, u32), manual: &[PixelRect], sent: Option<PixelRect>) -> Vec<PixelRect> {
        let css = (self.viewport.width, self.viewport.height);
        let area = sent.unwrap_or(PixelRect { x: 0, y: 0, width: bounds.0, height: bounds.1 });
        self.frames
            .iter()
            .filter_map(|r| PixelRect::from_css(*r, css, bounds))
            .filter_map(|r| r.intersect(area))
            .filter(|r| !r.covered_by(manual))
            .collect()
    }

    /// U79-A02 : ce qui retient encore cette image (pixels `bounds`) une fois posés les masques à
    /// la main `manual`, pour la zone envoyée `sent` ; `None` si elle peut partir.
    pub fn block(&self, bounds: (u32, u32), manual: &[PixelRect], sent: Option<PixelRect>) -> Option<FieldBlock> {
        if self.moving {
            return Some(FieldBlock { gap: CoverageGap::Moving, maskable: false });
        }
        let gap = self.gap?;
        if gap == CoverageGap::OpaqueFrame && !self.frames.is_empty() {
            return (!self.open_frames(bounds, manual, sent).is_empty()).then_some(FieldBlock { gap, maskable: true });
        }
        Some(FieldBlock { gap, maskable: false })
    }
}

// ---------- diagnostics ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DiagnosticLevel {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiagnosticKind {
    Console { level: DiagnosticLevel, message: String },
    /// Une requête en échec : jamais d'en-tête, de cookie ni de corps.
    Request { method: String, url: String, status: Option<u16>, failure: Option<String> },
}

/// Une erreur de la page, rattachée à sa navigation, déjà filtrée.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub id: u64,
    pub generation: Generation,
    /// Instant rapporté par le moteur (ms depuis l'époque Unix).
    pub at_ms: i64,
    pub kind: DiagnosticKind,
    /// Valeurs retirées.
    pub masked: usize,
}

impl Diagnostic {
    /// Une erreur de console filtrée.
    pub fn console(id: u64, generation: Generation, at_ms: i64, level: DiagnosticLevel, text: &str) -> Option<Self> {
        let (message, masked) = redact_text(text, MAX_DIAGNOSTIC_CHARS);
        (!message.is_empty()).then(|| Self { id, generation, at_ms: at_ms.max(0), kind: DiagnosticKind::Console { level, message }, masked })
    }

    /// Une requête en échec filtrée ; `None` si elle n'a pas échoué.
    pub fn request(id: u64, generation: Generation, at_ms: i64, method: &str, url: &str, status: Option<u16>, failure: Option<&str>) -> Option<Self> {
        let status = status.filter(|s| (100..=599).contains(s));
        let failure = failure.map(|f| redact_text(f, 120).0).filter(|f| !f.is_empty());
        if failure.is_none() && !status.is_some_and(|s| s >= 400) {
            return None;
        }
        let method = method.trim().to_ascii_uppercase();
        let method = if !method.is_empty() && method.len() <= 10 && method.chars().all(|c| c.is_ascii_uppercase()) { method } else { "?".into() };
        let (url, masked) = redact_url(url);
        Some(Self { id, generation, at_ms: at_ms.max(0), kind: DiagnosticKind::Request { method, url, status, failure }, masked })
    }

    /// Une ligne stable, en anglais (c'est le texte envoyé).
    pub fn line(&self) -> String {
        match &self.kind {
            DiagnosticKind::Console { level, message } => {
                let level = if *level == DiagnosticLevel::Error { "error" } else { "warning" };
                format!("console {level}: {message}")
            }
            DiagnosticKind::Request { method, url, status, failure } => {
                let result = match (status, failure) {
                    (Some(s), Some(f)) => format!("{s} ({f})"),
                    (Some(s), None) => s.to_string(),
                    (None, Some(f)) => f.clone(),
                    (None, None) => "failed".into(),
                };
                format!("request {method} {url} -> {result}")
            }
        }
    }

    pub fn is_request(&self) -> bool {
        matches!(self.kind, DiagnosticKind::Request { .. })
    }
}

// ---------- images ----------

/// Pourquoi une image ne peut pas être préparée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ImageRefusal {
    NotPng,
    Unsupported,
    TooLarge,
    Corrupt,
    Empty,
    /// US79 : des champs de saisie ne sont pas tous situés, sans qu'un masque puisse y suppléer.
    FieldsUncovered,
    /// La prise ne contient pas deux captures vérifiées dans un même repère.
    UnverifiedClip,
    /// U79-A02 : un cadre opaque situé est visible dans la zone envoyée sans être entièrement
    /// masqué à la main.
    FrameUnmasked,
}

impl ImageRefusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::NotPng => tr("This image is not a PNG.", "Cette image n’est pas un PNG."),
            Self::Unsupported => tr("This image format is not supported.", "Ce format d’image n’est pas pris en charge."),
            Self::TooLarge => tr("This image is too large.", "Cette image est trop grande."),
            Self::Corrupt => tr("This image is damaged.", "Cette image est endommagée."),
            Self::Empty => tr("There is no image to prepare.", "Aucune image à préparer."),
            Self::UnverifiedClip => tr(
                "The recording needs at least two checked captures of the same page at the same size. Record again or remove the recording.",
                "L’enregistrement nécessite au moins deux captures vérifiées de la même page à la même taille. Recommence ou retire l’enregistrement.",
            ),
            Self::FieldsUncovered => tr(
                "Input fields may be visible and could not all be located. Remove the image or the recording concerned, or capture again.",
                "Des champs de saisie peuvent être visibles et n’ont pas tous été situés. Retire l’image ou l’enregistrement concerné, ou refais la capture.",
            ),
            Self::FrameUnmasked => tr(
                "An embedded frame that can’t be inspected is visible in the sent area. Mask the whole outlined frame or remove the image or the recording concerned.",
                "Un cadre intégré qui ne peut pas être inspecté est visible dans la zone envoyée. Masque tout le cadre entouré ou retire l’image ou l’enregistrement concerné.",
            ),
        }
    }
}

/// Une image RGBA 8 bits, en mémoire seulement.
#[derive(Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for RgbaImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RgbaImage({}×{})", self.width, self.height)
    }
}

impl RgbaImage {
    /// Une image unie (essais, fixtures).
    pub fn filled(width: u32, height: u32, color: [u8; 4]) -> Self {
        Self { width, height, pixels: color.repeat(width as usize * height as usize) }
    }

    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        (x < self.width && y < self.height).then(|| {
            let at = (y as usize * self.width as usize + x as usize) * 4;
            [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2], self.pixels[at + 3]]
        })
    }

    pub fn fill(&mut self, rect: PixelRect, color: [u8; 4]) {
        let Some(r) = rect.within((self.width, self.height)) else { return };
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                let at = (y as usize * self.width as usize + x as usize) * 4;
                self.pixels[at..at + 4].copy_from_slice(&color);
            }
        }
    }
}

/// Un rectangle en pixels d'une image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    /// L'intersection avec une image de `bounds` pixels ; `None` si elle est vide.
    pub fn within(self, bounds: (u32, u32)) -> Option<Self> {
        let x1 = self.x.saturating_add(self.width).min(bounds.0);
        let y1 = self.y.saturating_add(self.height).min(bounds.1);
        (x1 > self.x && y1 > self.y).then(|| Self { x: self.x, y: self.y, width: x1 - self.x, height: y1 - self.y })
    }

    /// U79-A02 : l'intersection avec `other` ; `None` si elle est vide.
    pub fn intersect(self, other: PixelRect) -> Option<Self> {
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let x1 = self.x.saturating_add(self.width).min(other.x.saturating_add(other.width));
        let y1 = self.y.saturating_add(self.height).min(other.y.saturating_add(other.height));
        (x1 > x0 && y1 > y0).then(|| Self { x: x0, y: y0, width: x1 - x0, height: y1 - y0 })
    }

    /// U79-A02 : chaque pixel de ce rectangle est sous l'un des rectangles `cover`. Le rectangle
    /// est découpé selon les bords des rectangles qui le touchent ; chaque case doit être couverte.
    pub fn covered_by(self, cover: &[PixelRect]) -> bool {
        let parts: Vec<PixelRect> = cover.iter().filter_map(|c| c.intersect(self)).collect();
        let cuts = |start: u32, len: u32, edges: &dyn Fn(&PixelRect) -> [u32; 2]| {
            let mut v: Vec<u32> = parts.iter().flat_map(edges).chain([start, start.saturating_add(len)]).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let xs = cuts(self.x, self.width, &|r| [r.x, r.x + r.width]);
        let ys = cuts(self.y, self.height, &|r| [r.y, r.y + r.height]);
        xs.windows(2).all(|x| {
            ys.windows(2).all(|y| parts.iter().any(|r| r.x <= x[0] && x[1] <= r.x + r.width && r.y <= y[0] && y[1] <= r.y + r.height))
        })
    }

    /// Le rectangle entre deux points (pixels), coupé à `bounds`.
    pub fn between(a: (f32, f32), b: (f32, f32), bounds: (u32, u32)) -> Option<Self> {
        if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
            return None;
        }
        let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32);
        let (x0, x1) = (clamp(a.0.min(b.0), bounds.0).floor(), clamp(a.0.max(b.0), bounds.0).ceil());
        let (y0, y1) = (clamp(a.1.min(b.1), bounds.1).floor(), clamp(a.1.max(b.1), bounds.1).ceil());
        Self { x: x0 as u32, y: y0 as u32, width: (x1 - x0) as u32, height: (y1 - y0) as u32 }.within(bounds)
    }

    /// Un rectangle CSS en pixels d'une image `bounds` qui montre une vue de `css` pixels CSS.
    ///
    /// Le facteur vient du rapport réel entre l'image et la vue, axe par axe, et non de l'échelle
    /// annoncée : le moteur réel peut livrer une image à la taille CSS d'une vue à 200 %.
    pub fn from_css(rect: CssRect, css: (u32, u32), bounds: (u32, u32)) -> Option<Self> {
        if css.0 == 0 || css.1 == 0 {
            return None;
        }
        let scale = |v: u32, image: u32| u64::from(v) * u64::from(image);
        let down = |v: u64, view: u32| u32::try_from(v / u64::from(view)).unwrap_or(u32::MAX);
        let up = |v: u64, view: u32| u32::try_from(v.div_ceil(u64::from(view))).unwrap_or(u32::MAX);
        let x0 = down(scale(rect.x, bounds.0), css.0);
        let y0 = down(scale(rect.y, bounds.1), css.1);
        let x1 = up(scale(rect.x.saturating_add(rect.width), bounds.0), css.0);
        let y1 = up(scale(rect.y.saturating_add(rect.height), bounds.1), css.1);
        Self { x: x0, y: y0, width: x1.saturating_sub(x0), height: y1.saturating_sub(y0) }.within(bounds)
    }

    /// U79-B03 : ce rectangle d'une image de `from` pixels dans une image de `to` pixels qui montre
    /// la même vue, arrondi vers l'extérieur (un masque converti couvre au moins la même surface).
    pub fn rescaled(self, from: (u32, u32), to: (u32, u32)) -> Option<Self> {
        Self::from_css(CssRect { x: self.x, y: self.y, width: self.width, height: self.height }, from, to)
    }

    /// Le plus petit rectangle contenant `rects`, élargi de `margin` et coupé à `bounds`.
    pub fn around(rects: &[PixelRect], margin: u32, bounds: (u32, u32)) -> Option<Self> {
        let first = rects.first()?;
        let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x + first.width, first.y + first.height);
        for r in &rects[1..] {
            x0 = x0.min(r.x);
            y0 = y0.min(r.y);
            x1 = x1.max(r.x + r.width);
            y1 = y1.max(r.y + r.height);
        }
        let (x0, y0) = (x0.saturating_sub(margin), y0.saturating_sub(margin));
        let (x1, y1) = (x1.saturating_add(margin).min(bounds.0), y1.saturating_add(margin).min(bounds.1));
        Self { x: x0, y: y0, width: x1.saturating_sub(x0), height: y1.saturating_sub(y0) }.within(bounds)
    }
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn crc(kind: &[u8], data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(kind);
    c.update(data);
    c.sum()
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Décode un PNG 8 bits RVB ou RVBA non entrelacé (les images du moteur), signatures et sommes
/// de contrôle vérifiées, taille bornée.
pub fn decode_png(bytes: &[u8]) -> Result<RgbaImage, ImageRefusal> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(ImageRefusal::TooLarge);
    }
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err(ImageRefusal::NotPng);
    }
    let mut at = 8;
    let mut header: Option<(u32, u32, usize)> = None;
    let mut data = Vec::new();
    let mut ended = false;
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().map_err(|_| ImageRefusal::Corrupt)?) as usize;
        let kind = &bytes[at + 4..at + 8];
        let end = at.checked_add(12).and_then(|v| v.checked_add(len)).ok_or(ImageRefusal::Corrupt)?;
        if end > bytes.len() {
            return Err(ImageRefusal::Corrupt);
        }
        let body = &bytes[at + 8..at + 8 + len];
        let sum = u32::from_be_bytes(bytes[end - 4..end].try_into().map_err(|_| ImageRefusal::Corrupt)?);
        if crc(kind, body) != sum {
            return Err(ImageRefusal::Corrupt);
        }
        match kind {
            b"IHDR" => {
                if len != 13 || header.is_some() {
                    return Err(ImageRefusal::Corrupt);
                }
                let width = u32::from_be_bytes(body[0..4].try_into().map_err(|_| ImageRefusal::Corrupt)?);
                let height = u32::from_be_bytes(body[4..8].try_into().map_err(|_| ImageRefusal::Corrupt)?);
                let channels = match (body[8], body[9]) {
                    (8, 2) => 3,
                    (8, 6) => 4,
                    _ => return Err(ImageRefusal::Unsupported),
                };
                if body[10] != 0 || body[11] != 0 || body[12] != 0 {
                    return Err(ImageRefusal::Unsupported);
                }
                if width == 0 || height == 0 {
                    return Err(ImageRefusal::Corrupt);
                }
                if u64::from(width) * u64::from(height) > MAX_DECODED_PIXELS {
                    return Err(ImageRefusal::TooLarge);
                }
                header = Some((width, height, channels));
            }
            b"IDAT" => data.extend_from_slice(body),
            b"IEND" => {
                ended = true;
                break;
            }
            _ => {}
        }
        at = end;
    }
    let (width, height, channels) = header.ok_or(ImageRefusal::Corrupt)?;
    if !ended || data.is_empty() {
        return Err(ImageRefusal::Corrupt);
    }
    let stride = width as usize * channels;
    let expected = (stride + 1) * height as usize;
    let mut raw = Vec::with_capacity(expected);
    flate2::read::ZlibDecoder::new(&data[..]).take(expected as u64 + 1).read_to_end(&mut raw).map_err(|_| ImageRefusal::Corrupt)?;
    if raw.len() != expected {
        return Err(ImageRefusal::Corrupt);
    }
    let mut prev = vec![0u8; stride];
    let mut line = vec![0u8; stride];
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for row in raw.chunks_exact(stride + 1) {
        let (filter, src) = (row[0], &row[1..]);
        for i in 0..stride {
            let a = if i >= channels { line[i - channels] } else { 0 };
            let b = prev[i];
            let c = if i >= channels { prev[i - channels] } else { 0 };
            line[i] = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((u16::from(a) + u16::from(b)) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                _ => return Err(ImageRefusal::Corrupt),
            };
        }
        for px in line.chunks_exact(channels) {
            pixels.extend_from_slice(&px[..3]);
            pixels.push(if channels == 4 { px[3] } else { 255 });
        }
        std::mem::swap(&mut prev, &mut line);
    }
    Ok(RgbaImage { width, height, pixels })
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc(kind, data).to_be_bytes());
}

fn ihdr(width: u32, height: u32) -> Vec<u8> {
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    header
}

fn deflate_rows(image: &RgbaImage) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let row = image.width as usize * 4;
    for line in image.pixels.chunks_exact(row) {
        // Écrire dans un Vec ne peut pas échouer.
        let _ = encoder.write_all(&[0]);
        let _ = encoder.write_all(line);
    }
    encoder.finish().unwrap_or_default()
}

/// Encode en PNG RVBA 8 bits.
pub fn encode_png(image: &RgbaImage) -> Vec<u8> {
    let mut out = PNG_SIGNATURE.to_vec();
    chunk(&mut out, b"IHDR", &ihdr(image.width, image.height));
    chunk(&mut out, b"IDAT", &deflate_rows(image));
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Une image animée PNG (APNG), écrite image par image : une seule image décodée en mémoire.
/// Un lecteur sans animation montre la première image.
pub struct ApngWriter {
    width: u32,
    height: u32,
    count: u32,
    written: u32,
    sequence: u32,
    out: Vec<u8>,
}

impl ApngWriter {
    pub fn new(width: u32, height: u32, count: u32) -> Self {
        let mut out = PNG_SIGNATURE.to_vec();
        chunk(&mut out, b"IHDR", &ihdr(width, height));
        let mut actl = count.to_be_bytes().to_vec();
        actl.extend_from_slice(&0u32.to_be_bytes());
        chunk(&mut out, b"acTL", &actl);
        Self { width, height, count, written: 0, sequence: 0, out }
    }

    /// Ajoute une image affichée `delay_ms` ; refusée si sa taille diffère ou si le compte est atteint.
    pub fn push(&mut self, image: &RgbaImage, delay_ms: u32) -> bool {
        if image.width != self.width || image.height != self.height || self.written >= self.count {
            return false;
        }
        let mut fctl = self.sequence.to_be_bytes().to_vec();
        self.sequence += 1;
        for v in [self.width, self.height, 0, 0] {
            fctl.extend_from_slice(&v.to_be_bytes());
        }
        fctl.extend_from_slice(&(delay_ms.clamp(1, u32::from(u16::MAX)) as u16).to_be_bytes());
        fctl.extend_from_slice(&1000u16.to_be_bytes());
        fctl.extend_from_slice(&[0, 0]);
        chunk(&mut self.out, b"fcTL", &fctl);
        let data = deflate_rows(image);
        if self.written == 0 {
            chunk(&mut self.out, b"IDAT", &data);
        } else {
            let mut fdat = self.sequence.to_be_bytes().to_vec();
            self.sequence += 1;
            fdat.extend_from_slice(&data);
            chunk(&mut self.out, b"fdAT", &fdat);
        }
        self.written += 1;
        true
    }

    /// Le fichier, si toutes les images annoncées ont été écrites.
    pub fn finish(mut self) -> Option<Vec<u8>> {
        if self.written != self.count || self.count == 0 {
            return None;
        }
        chunk(&mut self.out, b"IEND", &[]);
        Some(self.out)
    }
}

/// Le nombre d'images annoncées par une APNG (`acTL`), `None` pour un PNG fixe.
pub fn apng_frames(bytes: &[u8]) -> Option<u32> {
    let mut at = 8;
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().ok()?) as usize;
        if &bytes[at + 4..at + 8] == b"acTL" && len >= 4 {
            return Some(u32::from_be_bytes(bytes[at + 8..at + 12].try_into().ok()?));
        }
        if &bytes[at + 4..at + 8] == b"IDAT" {
            return None;
        }
        at += 12 + len;
    }
    None
}

/// L'image `index` d'une APNG écrite par [`ApngWriter`], décodée (relecture image par image d'une
/// prise jointe) ; `None` si elle n'existe pas ou ne se lit pas.
pub fn apng_frame(bytes: &[u8], index: usize) -> Option<RgbaImage> {
    let (mut at, mut header, mut seen) = (8, None, 0);
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..at + 8 + len)?;
        let data = match &bytes[at + 4..at + 8] {
            b"IHDR" => {
                header = Some(body);
                None
            }
            b"IDAT" => Some(body),
            b"fdAT" => body.get(4..),
            _ => None,
        };
        if let Some(data) = data {
            if seen == index {
                let mut png = PNG_SIGNATURE.to_vec();
                chunk(&mut png, b"IHDR", header?);
                chunk(&mut png, b"IDAT", data);
                chunk(&mut png, b"IEND", &[]);
                return decode_png(&png).ok();
            }
            seen += 1;
        }
        at += 12 + len;
    }
    None
}

/// L'image telle qu'elle sera jointe : masques (pixels remplacés), contours des zones, puis
/// recadrage. Rien du rendu d'origine ne survit sous un masque.
pub fn compose(image: &RgbaImage, masks: &[PixelRect], zones: &[PixelRect], crop: Option<PixelRect>) -> RgbaImage {
    compose_owned(image.clone(), masks, zones, crop)
}

/// L'encodeur peut réutiliser les pixels qu'il vient de décoder, sans
/// conserver une deuxième image entière pendant la compression.
fn compose_owned(mut out: RgbaImage, masks: &[PixelRect], zones: &[PixelRect], crop: Option<PixelRect>) -> RgbaImage {
    for mask in masks {
        out.fill(*mask, MASK_COLOR);
    }
    let bounds = (out.width, out.height);
    for zone in zones.iter().filter_map(|z| z.within(bounds)) {
        let s = ZONE_STROKE.min(zone.width).min(zone.height).max(1);
        out.fill(PixelRect { x: zone.x, y: zone.y, width: zone.width, height: s }, ZONE_COLOR);
        out.fill(PixelRect { x: zone.x, y: zone.y + zone.height - s, width: zone.width, height: s }, ZONE_COLOR);
        out.fill(PixelRect { x: zone.x, y: zone.y, width: s, height: zone.height }, ZONE_COLOR);
        out.fill(PixelRect { x: zone.x + zone.width - s, y: zone.y, width: s, height: zone.height }, ZONE_COLOR);
    }
    match crop.and_then(|c| c.within(bounds)) {
        Some(c) if c != (PixelRect { x: 0, y: 0, width: bounds.0, height: bounds.1 }) => {
            let (stride, row) = (bounds.0 as usize * 4, c.width as usize * 4);
            let mut pixels = Vec::with_capacity(row * c.height as usize);
            for y in c.y..c.y + c.height {
                let start = y as usize * stride + c.x as usize * 4;
                pixels.extend_from_slice(&out.pixels[start..start + row]);
            }
            RgbaImage { width: c.width, height: c.height, pixels }
        }
        _ => out,
    }
}

/// Décode `png`, applique [`compose`] et rend le PNG final avec sa taille.
pub fn render_still(png: &[u8], masks: &[PixelRect], zones: &[PixelRect], crop: Option<PixelRect>) -> Result<(Vec<u8>, u32, u32), ImageRefusal> {
    let image = decode_png(png)?;
    if crop.is_some_and(|r| r.within((image.width, image.height)) != Some(r)) {
        return Err(ImageRefusal::Empty);
    }
    let image = compose_owned(image, masks, zones, crop);
    Ok((encode_png(&image), image.width, image.height))
}

// ---------- prise animée ----------

/// Comment une prise s'est terminée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ClipEnd {
    /// Arrêt demandé.
    Stopped,
    /// Durée, nombre d'images ou poids maximal atteint : la prise est finalisée à la limite.
    Limit,
    Navigated,
    Resized,
    RenderLost,
    Closed,
}

impl ClipEnd {
    /// Une prise complète peut être revue et jointe ; une prise incomplète ne part jamais seule.
    pub fn complete(self) -> bool {
        matches!(self, Self::Stopped | Self::Limit)
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Stopped => tr("Recording stopped.", "Enregistrement arrêté."),
            Self::Limit => tr("Recording reached its limit and was finalized.", "L’enregistrement a atteint sa limite et a été finalisé."),
            Self::Navigated => tr("Incomplete take: the page changed during recording.", "Prise incomplète : la page a changé pendant l’enregistrement."),
            Self::Resized => tr("Incomplete take: the page size changed during recording.", "Prise incomplète : la taille de la page a changé pendant l’enregistrement."),
            Self::RenderLost => tr("Incomplete take: the page stopped rendering.", "Prise incomplète : le rendu de la page s’est arrêté."),
            Self::Closed => tr("Incomplete take: the preview was closed.", "Prise incomplète : l’aperçu a été fermé."),
        }
    }
}

/// Pourquoi une prise ne démarre pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ClipRefusal {
    NotLive,
    NoFrame,
}

impl ClipRefusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::NotLive => tr("Recording needs a live page.", "L’enregistrement demande une page en direct."),
            Self::NoFrame => tr("Wait for the page image before recording.", "Attends l’image de la page avant d’enregistrer."),
        }
    }
}

/// Une image retenue d'une prise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipFrame {
    /// Décalage depuis le début, en ms.
    pub at_ms: i64,
    pub width: u32,
    pub height: u32,
    pub png: Arc<[u8]>,
    /// US79 : les champs de cette image, relevés pour elle.
    pub fields: FieldCover,
    /// U79-B03 : l'adresse publiée avec cette image (une navigation interne la change sans
    /// changer de navigation).
    pub url: String,
}

/// Une prise animée faite des images de l'onglet, pour une seule navigation et une seule taille.
/// Aucune entrée de l'utilisateur n'y est enregistrée.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipRecorder {
    tab: TabId,
    session: String,
    origin: String,
    generation: Generation,
    viewport: Viewport,
    started_ms: i64,
    frames: Vec<ClipFrame>,
    /// La capture fixe initiale, partagée avec la preuve. Tant que la deuxième
    /// capture n'est pas arrivée, le flux reste disponible pour la relecture.
    first_capture: Option<ClipFrame>,
    last_capture_id: Option<u64>,
    /// Une fois le flux remplacé par les deux captures, aucune image du flux
    /// n'entre plus dans cette prise, même après un refus du moteur.
    captures_only: bool,
    bytes: usize,
    end: Option<(ClipEnd, i64)>,
}

impl ClipRecorder {
    /// Démarre sur l'image courante de `snapshot`.
    pub fn start(snapshot: &TabSnapshot, now_ms: i64) -> Result<Self, ClipRefusal> {
        if snapshot.status != PreviewStatus::Live {
            return Err(ClipRefusal::NotLive);
        }
        let frame = snapshot.frame.as_ref().filter(|f| !snapshot.frame_is_stale && f.generation == snapshot.generation).ok_or(ClipRefusal::NoFrame)?;
        Ok(Self {
            tab: snapshot.tab,
            session: snapshot.session.clone(),
            origin: snapshot.origin.clone(),
            generation: snapshot.generation,
            viewport: snapshot.viewport,
            started_ms: now_ms,
            bytes: frame.png.len(),
            frames: vec![ClipFrame { at_ms: 0, width: frame.width, height: frame.height, png: frame.png.clone(), fields: frame.fields.clone(), url: snapshot.url.clone() }],
            first_capture: None,
            last_capture_id: None,
            captures_only: false,
            end: None,
        })
    }

    pub fn tab(&self) -> TabId {
        self.tab
    }

    pub fn generation(&self) -> Generation {
        self.generation
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn frames(&self) -> &[ClipFrame] {
        &self.frames
    }

    /// Une capture initiale a donné un document et un repère vérifiables.
    pub fn can_sample(&self) -> bool {
        self.recording() && (self.first_capture.is_some() || self.captures_only)
    }

    /// La prise achevée ne contient que des captures contrôlées par le moteur.
    pub fn verified(&self) -> bool {
        self.complete() && self.captures_only
    }

    /// La relecture et la prise partagent le même document et les mêmes pixels
    /// de référence. Une capture refaite peut avoir une autre résolution.
    pub fn verified_for(&self, frame: &PreviewFrame, url: &str) -> bool {
        self.verified() && self.matches_capture(frame, url)
    }

    fn matches_capture(&self, frame: &PreviewFrame, url: &str) -> bool {
        let Some(first) = self.first_capture.as_ref().or_else(|| self.frames.first()) else { return false };
        frame.tab == self.tab && frame.generation == self.generation && frame.fields.viewport == self.viewport
            && url == first.url && (frame.width, frame.height) == (first.width, first.height)
            && first.fields.page.zip(frame.fields.page).is_some_and(|(a, b)| a.document == b.document)
    }

    /// Seule la réponse à une demande de capture encadrée de deux relevés peut
    /// fournir une image à joindre. Le flux, même accompagné d'un relevé, ne le peut pas.
    pub fn capture(&mut self, s: &TabSnapshot, requested: u64, now_ms: i64) {
        if !self.recording() || self.tick(now_ms) || s.status != PreviewStatus::Live
            || s.tab != self.tab || s.session != self.session || s.origin != self.origin
            || s.generation != self.generation || s.viewport != self.viewport
            || self.last_capture_id.is_some_and(|last| requested <= last) {
            return;
        }
        let Some(still) = s.still.as_ref().filter(|st| st.id == requested && st.generation == self.generation) else { return };
        let Ok(frame) = &still.outcome else { return };
        if frame.tab != self.tab || frame.generation != self.generation || frame.fields.viewport != self.viewport
            || frame.fields.page.is_none() || frame.fields.moving || frame.png.len() > MAX_FRAME_BYTES {
            return;
        }
        if !super::cdp::proportioned(&frame.png, self.viewport) {
            self.finish(ClipEnd::Resized, now_ms);
            return;
        }
        let initial = !self.can_sample();
        let at_ms = if initial { 0 } else { self.elapsed_ms(now_ms) };
        let next = ClipFrame {
            at_ms, width: frame.width, height: frame.height, png: frame.png.clone(), fields: frame.fields.clone(), url: s.url.clone(),
        };
        if initial {
            if self.frames.first().is_some_and(|f| f.url == s.url) {
                self.first_capture = Some(next);
                self.last_capture_id = Some(requested);
            }
            return;
        }
        if !self.matches_capture(frame, &s.url) {
            let resized = self.first_capture.as_ref().or_else(|| self.frames.first()).is_some_and(|f| (f.width, f.height) != (frame.width, frame.height));
            self.finish(if resized { ClipEnd::Resized } else { ClipEnd::Navigated }, now_ms);
            return;
        }
        let Some(last) = self.first_capture.as_ref().or_else(|| self.frames.last()) else { return };
        if at_ms - last.at_ms < CLIP_FRAME_GAP_MS || Arc::ptr_eq(&last.png, &frame.png) {
            return;
        }
        let bytes = self.first_capture.as_ref().map_or(self.bytes, |first| first.png.len());
        if bytes + next.png.len() > MAX_CLIP_BYTES || (self.captures_only && self.frames.len() >= MAX_CLIP_FRAMES) {
            self.finish(ClipEnd::Limit, now_ms);
            return;
        }
        if let Some(first) = self.first_capture.take() {
            self.frames.clear();
            self.frames.push(first);
            self.captures_only = true;
        }
        self.bytes = bytes + next.png.len();
        self.last_capture_id = Some(requested);
        self.frames.push(next);
    }

    /// U79-B03 : l'instant du début de la prise (ms) ; une image en est décalée de `at_ms`.
    pub fn started_ms(&self) -> i64 {
        self.started_ms
    }

    pub fn end(&self) -> Option<ClipEnd> {
        self.end.map(|(e, _)| e)
    }

    pub fn recording(&self) -> bool {
        self.end.is_none()
    }

    pub fn complete(&self) -> bool {
        self.end().is_some_and(ClipEnd::complete)
    }

    /// Temps écoulé (borné à la limite).
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        let until = self.end.map_or(now_ms, |(_, at)| at);
        until.saturating_sub(self.started_ms).clamp(0, MAX_CLIP_MS)
    }

    /// Durée de la prise terminée.
    pub fn duration_ms(&self) -> i64 {
        self.end.map_or(0, |(_, at)| at.saturating_sub(self.started_ms).clamp(0, MAX_CLIP_MS))
    }

    fn finish(&mut self, end: ClipEnd, at_ms: i64) -> bool {
        if self.end.is_some() {
            return false;
        }
        self.first_capture = None;
        self.end = Some((end, at_ms.clamp(self.started_ms, self.started_ms.saturating_add(MAX_CLIP_MS))));
        true
    }

    /// Arrêt demandé ; `false` si la prise était déjà terminée.
    pub fn stop(&mut self, now_ms: i64) -> bool {
        if self.tick(now_ms) {
            return true;
        }
        self.finish(ClipEnd::Stopped, now_ms)
    }

    /// L'onglet a été fermé ou remplacé : la prise est incomplète.
    pub fn interrupt(&mut self, now_ms: i64) -> bool {
        self.finish(ClipEnd::Closed, now_ms)
    }

    /// Termine à la limite de durée ; `true` si la prise vient de se terminer.
    pub fn tick(&mut self, now_ms: i64) -> bool {
        self.end.is_none() && now_ms.saturating_sub(self.started_ms) >= MAX_CLIP_MS && self.finish(ClipEnd::Limit, now_ms)
    }

    /// Un état publié de l'onglet ; `true` si la prise vient de se terminer.
    pub fn observe(&mut self, s: &TabSnapshot, now_ms: i64) -> bool {
        if self.end.is_some() {
            return false;
        }
        if self.tick(now_ms) {
            return true;
        }
        let end = if s.tab != self.tab || s.session != self.session || s.origin != self.origin || s.status == PreviewStatus::Closed {
            Some(ClipEnd::Closed)
        } else if matches!(s.status, PreviewStatus::Frozen(_)) {
            Some(ClipEnd::RenderLost)
        } else if s.generation != self.generation || (self.captures_only && self.frames.first().is_none_or(|f| s.url != f.url)) {
            Some(ClipEnd::Navigated)
        } else if s.viewport != self.viewport {
            Some(ClipEnd::Resized)
        } else {
            None
        };
        if let Some(end) = end {
            return self.finish(end, now_ms);
        }
        if self.captures_only {
            return false;
        }
        if self.first_capture.as_ref().is_some_and(|first| first.url != s.url) {
            self.first_capture = None;
        }
        let Some(frame) = s.frame.as_ref().filter(|f| !s.frame_is_stale && f.generation == self.generation) else { return false };
        let at = now_ms.saturating_sub(self.started_ms);
        let Some(last) = self.frames.last() else { return false };
        // U79-B01 : une image que deux relevés concordants n'encadrent pas n'est pas retenue ; la
        // suivante, ou la capture vérifiée que le moteur fait quand la page s'arrête, la remplace.
        if Arc::ptr_eq(&last.png, &frame.png) || frame.fields.moving {
            return false;
        }
        let next = ClipFrame { at_ms: at, width: frame.width, height: frame.height, png: frame.png.clone(), fields: frame.fields.clone(), url: s.url.clone() };
        if self.frames.len() > 1 && at - last.at_ms < CLIP_FRAME_GAP_MS {
            // Trop proche : la plus récente remplace la précédente.
            let old = self.frames.pop().map_or(0, |f| f.png.len());
            self.bytes = self.bytes.saturating_sub(old);
        }
        if self.frames.len() >= MAX_CLIP_FRAMES || self.bytes + next.png.len() > MAX_CLIP_BYTES {
            return self.finish(ClipEnd::Limit, now_ms);
        }
        self.bytes += next.png.len();
        self.frames.push(next);
        false
    }

    /// La durée d'affichage de chaque image, en ms.
    pub fn delays(&self) -> Vec<u32> {
        let end = self.duration_ms().max(1);
        self.frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                // Un arrêt juste après la dernière image lui réserve une
                // milliseconde sans prolonger la prise au-delà de sa durée.
                let next = self.frames.get(i + 1).map_or(end, |n| n.at_ms.min(end - 1));
                (next - f.at_ms.min(end - 1)).clamp(1, i64::from(u16::MAX)) as u32
            })
            .collect()
    }

    /// Les images gardées dans l'animation finale (celles de la taille de la première).
    fn kept(&self) -> Vec<(usize, &ClipFrame)> {
        let Some(first) = self.frames.first() else { return Vec::new() };
        let size = (first.width, first.height);
        self.frames.iter().enumerate().filter(|(_, f)| (f.width, f.height) == size).collect()
    }

    /// US79 : la première raison pour laquelle les champs d'une image gardée ne sont pas tous
    /// situés ; `None` si chaque image a un relevé complet.
    pub fn coverage_gap(&self) -> Option<CoverageGap> {
        self.kept().iter().find_map(|(_, f)| f.fields.reason())
    }

    /// U79-A02 : ce qui retient encore la prise une fois posés les masques à la main `manual`
    /// (pixels de l'image, valables pour chaque image) avec la projection `crop` ; une
    /// incertitude non localisable l'emporte sur un cadre opaque à masquer.
    pub fn block(&self, manual: &[PixelRect], crop: Option<PixelRect>) -> Option<FieldBlock> {
        let blocks: Vec<FieldBlock> = self.kept().iter().filter_map(|(_, f)| f.fields.block((f.width, f.height), manual, crop)).collect();
        blocks.iter().find(|b| !b.maskable).or(blocks.first()).copied()
    }

    /// U79-A02 : les cadres opaques situés encore ouverts dans la zone envoyée, toutes images
    /// gardées confondues (pixels de l'image), sans doublon.
    pub fn open_frames(&self, manual: &[PixelRect], crop: Option<PixelRect>) -> Vec<PixelRect> {
        let mut out: Vec<PixelRect> = Vec::new();
        for (_, f) in self.kept() {
            for r in f.fields.open_frames((f.width, f.height), manual, crop) {
                if !out.contains(&r) {
                    out.push(r);
                }
            }
        }
        out
    }

    /// Dernière barrière avant encodage d'une pièce du brouillon, y compris si
    /// l'appelant n'est pas passé par la relecture de la preuve.
    pub fn render_for_draft(&self, masks: &[PixelRect], zones: &[PixelRect], crop: Option<PixelRect>) -> Result<RenderedClip, ImageRefusal> {
        if !self.verified() {
            return Err(ImageRefusal::UnverifiedClip);
        }
        if let Some(block) = self.block(masks, crop) {
            return Err(if block.maskable { ImageRefusal::FrameUnmasked } else { ImageRefusal::FieldsUncovered });
        }
        self.render(masks, zones, crop)
    }

    /// Rendu local, chaque image décodée, masquée, annotée et recadrée comme l'image fixe.
    /// `masks` (posés à la main à la relecture, U79-A02 : jamais les champs relevés de l'image
    /// fixe) s'appliquent à toutes les images ; US79 : les champs relevés pour une image
    /// ([`ClipFrame::fields`]) ne masquent que celle-ci, là où ils sont.
    /// Une image d'une autre taille que la première est écartée.
    pub fn render(&self, masks: &[PixelRect], zones: &[PixelRect], crop: Option<PixelRect>) -> Result<RenderedClip, ImageRefusal> {
        let kept = self.kept();
        if kept.is_empty() {
            return Err(ImageRefusal::Empty);
        }
        let delays = self.delays();
        let mut writer: Option<ApngWriter> = None;
        for (i, frame) in &kept {
            let bounds = (frame.width, frame.height);
            if masks.iter().chain(zones).chain(crop.iter()).any(|r| r.within(bounds) != Some(*r)) {
                return Err(ImageRefusal::UnverifiedClip);
            }
            // US79 : les masques choisis, plus les champs relevés pour cette image-ci.
            let mut all = masks.to_vec();
            all.extend(frame.fields.pixel_masks(bounds));
            let source = decode_png(&frame.png)?;
            if (source.width, source.height) != bounds {
                return Err(ImageRefusal::Corrupt);
            }
            let image = compose_owned(source, &all, zones, crop);
            let w = writer.get_or_insert_with(|| ApngWriter::new(image.width, image.height, kept.len() as u32));
            if !w.push(&image, delays[*i]) {
                return Err(ImageRefusal::Corrupt);
            }
            // Le dernier bloc IEND occupe encore 12 octets.
            if w.out.len() + 12 > MAX_CLIP_BYTES {
                return Err(ImageRefusal::TooLarge);
            }
        }
        let writer = writer.ok_or(ImageRefusal::Empty)?;
        let (width, height) = (writer.width, writer.height);
        let png = writer.finish().ok_or(ImageRefusal::Corrupt)?;
        Ok(RenderedClip { png, width, height, frames: kept.len() as u32, duration_ms: self.duration_ms() })
    }
}

/// Une prise finale, prête à être jointe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedClip {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub duration_ms: i64,
}

#[cfg(test)]
mod tests;
