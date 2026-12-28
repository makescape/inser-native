//! US24 · T119 : une preuve web tirée d'un onglet d'aperçu, sans vue ni E/S. Contrat :
//! `docs/preuve-web.md`.
//!
//! Geste explicite dans l'onglet → sélection d'un élément, capture de la vue ou prise animée
//! (30 s au plus) → relecture : zones annotées et masques en pixels de l'image, projection
//! minimale, erreurs choisies une à une, choix explicite de ce qui part → pièces versionnées du
//! brouillon de la session (`compose::attachments::web_proof`).
//!
//! L'état est lié à l'onglet, à sa navigation ([`Generation`]) et à sa taille au moment de la prise,
//! ainsi qu'au brouillon et au profil du harness ([`Destination`]). Une page qui change entre la
//! sélection et la validation est signalée : la cible doit être reprise ou abandonnée, jamais
//! déduite. Rien n'est persisté ici : après une relance, seule la pièce déjà ajoutée subsiste.
//!
//! US79 : les champs de saisie relevés pour chaque image sont masqués d'office, dans l'image
//! fixe comme dans chaque image de la prise, chacune par son propre relevé. Quand leur couverture
//! est incertaine ([`CoverageGap`]), l'ajout de la pièce réellement jointe est bloqué
//! ([`WebProof::prepare_for_draft`]) : un cadre opaque situé se lève par un masque à la main qui
//! couvre toute sa partie envoyée ; une incertitude non localisable, seulement par le retrait de
//! la pièce ou une nouvelle capture. Dans le doute, rien ne part.
//!
//! U79-B01 : l'image fixe vient d'une capture vérifiée ([`WebProof::request_still`], puis
//! `PreviewInput::Capture`) : une image neuve que deux relevés concordants encadrent. Jusqu'à sa
//! réponse, l'image montrée reste retenue ([`CoverageGap::Capturing`]) ; un refus la retient pour
//! sa raison, et une autre capture peut être demandée. Pour une prise, le flux se regarde
//! seulement. Seules les captures vérifiées du même document et du même repère se joignent.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use inser_core::backend::preview::proof::{ClipEnd, ClipRecorder, ClipRefusal, CoverageGap, DriftCause, FieldBlock, ImageRefusal, PickedElement, PixelRect, MAX_CLIP_MS};
use inser_core::backend::preview::{
    CaptureRefusal, Diagnostic, EngineCapabilities, Generation, PickOutcome, PreviewFrame, PreviewStatus, StillCapture, TabId, TabSnapshot, Viewport,
};
use inser_core::i18n::tr;

use crate::compose::attachments::web_proof::{ClipInfo, Instruction, MediaSupport, ProofJob, ProofRefusal, ProofSheet};
use crate::thread::images::capture::Destination;

/// Marge autour des zones pour la projection minimale, en pixels de l'image.
pub const PROJECTION_MARGIN: u32 = 24;

/// Une capture demande deux relevés et une image. Le minuteur ne rattrape
/// jamais les échéances manquées quand le moteur est occupé.
const SAMPLE_INTERVAL_MS: i64 = 1_000;

/// Ce que le moteur de l'onglet permet de prouver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofOffer {
    /// Capture de la vue et prise animée (images PNG du moteur, toujours démontrées).
    pub capture: bool,
    pub element: bool,
    pub diagnostics: bool,
}

impl ProofOffer {
    pub fn of(caps: &EngineCapabilities) -> Self {
        Self { capture: caps.png_frames, element: caps.element_selection, diagnostics: caps.diagnostics }
    }

    /// Avant la fin des vérifications de cet onglet, seules les images sont disponibles.
    pub fn for_tab(mut self, snapshot: Option<&TabSnapshot>) -> Self {
        self.element &= snapshot.is_some_and(|s| s.element_selection);
        self.diagnostics &= snapshot.is_some_and(|s| s.diagnostics_available);
        self
    }

    /// Les capacités absentes de ce moteur, nommées.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.element {
            out.push(tr("element selection", "sélection d’élément"));
        }
        if !self.diagnostics {
            out.push(tr("console and network errors", "erreurs de console et de réseau"));
        }
        out
    }
}

/// Où en est la preuve.
#[derive(Clone, Debug, PartialEq)]
pub enum ProofStage {
    /// Le prochain clic dans la page désigne un élément ; `after` : dernière sélection déjà vue.
    Picking { after: Option<u64>, sent: bool },
    Recording,
    Review,
}

/// La cible de la preuve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofTarget {
    /// Capture seule.
    None,
    Element(PickedElement),
    /// Rien d'utilisable sous le point choisi.
    Inaccessible,
    /// La page a changé pendant la sélection : aucune cible.
    Drifted(DriftCause),
}

/// L'image prise et ce qui la qualifie.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub tab: TabId,
    pub generation: Generation,
    pub viewport: Viewport,
    /// Adresse brute de la page : expurgée avant tout envoi.
    pub url: String,
    pub at_ms: i64,
    pub frame: PreviewFrame,
    /// L'image vient d'une capture vérifiée, seule admise dans un envoi
    /// ([`WebProof::field_block`]). Faux pour toute image du flux.
    pub verified: bool,
}

impl Shot {
    fn from(s: &TabSnapshot, now_ms: i64) -> Option<Self> {
        let frame = s.frame.clone().filter(|f| !s.frame_is_stale && f.generation == s.generation)?;
        Some(Self { tab: s.tab, generation: s.generation, viewport: s.viewport, url: s.url.clone(), at_ms: now_ms, frame, verified: false })
    }
}

/// US79 : où en est le masquage des champs de saisie de la preuve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldStatus {
    /// Zones masquées d'office sur l'image fixe : une par position relevée d'un champ, si bien
    /// qu'un champ défilé entre l'image et son relevé en compte deux (U79-A03).
    pub masked: usize,
    /// Pourquoi les champs de l'image fixe ne sont pas tous situés.
    pub image_gap: Option<CoverageGap>,
    /// Pourquoi ceux d'une image au moins de la prise ne le sont pas.
    pub clip_gap: Option<CoverageGap>,
    /// Des masques posés à la main (ils couvrent aussi chaque image de la prise).
    pub manual: bool,
}

/// Ce que l'utilisateur choisit d'envoyer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendChoice {
    pub sheet: bool,
    pub image: bool,
    pub clip: bool,
}

/// U79-B03 : ce que la relecture doit dire après un changement de l'image fixe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageNote {
    /// Les marques posées à la main ont été retirées : la nouvelle image ne montre pas, sans
    /// doute possible, la même vue de la même page à la même position.
    MarksDropped,
    /// L'image choisie de la prise ne peut pas devenir l'image fixe.
    FrameRefused,
}

impl ImageNote {
    pub fn text(self) -> &'static str {
        match self {
            Self::MarksDropped => tr(
                "Your marks were removed: this image doesn’t show the page at the same place. Place them again.",
                "Tes marques ont été retirées : cette image ne montre pas la page au même endroit. Pose-les de nouveau.",
            ),
            Self::FrameRefused => tr("This recording frame can’t become the image.", "Cette image de l’enregistrement ne peut pas devenir l’image."),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Zone,
    Mask,
}

/// U79-B01 : identifiants des captures vérifiées demandées, uniques dans le processus.
static NEXT_STILL: AtomicU64 = AtomicU64::new(1);
/// Change aussi à la création d'une preuve, même vide, pour isoler les éditeurs de deux fenêtres.
static NEXT_INSTRUCTION: AtomicU64 = AtomicU64::new(1);

/// Une preuve en préparation pour un onglet d'aperçu.
#[derive(Clone, Debug)]
pub struct WebProof {
    instruction: Instruction,
    instruction_revision: u64,
    tab: TabId,
    origin: String,
    destination: Destination,
    confirmed: bool,
    stage: ProofStage,
    shot: Option<Shot>,
    target: ProofTarget,
    element_zone: bool,
    marks: Vec<(Mark, PixelRect)>,
    project: bool,
    available: Vec<Diagnostic>,
    chosen: BTreeSet<u64>,
    clip: Option<ClipRecorder>,
    sampling: Option<u64>,
    next_sample_ms: i64,
    clip_frame: usize,
    /// U23-A01 : l'image fixe est l'image `clip_frame` de la prise (et non une capture).
    clip_shown: bool,
    send: SendChoice,
    drift: Option<DriftCause>,
    drift_kept: bool,
    /// U79-B01 : la capture vérifiée attendue pour l'image fixe.
    awaiting: Option<u64>,
    /// U79-B01 : sa réponse, arrivée pendant une sélection, avant l'image qu'elle remplace.
    early: Option<StillCapture>,
    /// U79-B03 : l'avis du dernier changement de l'image fixe.
    note: Option<ImageNote>,
}

/// Pourquoi une preuve ne démarre pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRefusal {
    NotLive,
    NoFrame,
    Unsupported,
}

impl StartRefusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::NotLive => tr("A proof needs a live page.", "Une preuve demande une page en direct."),
            Self::NoFrame => tr("Wait for the page image first.", "Attends d’abord l’image de la page."),
            Self::Unsupported => tr("This preview engine can’t select an element.", "Ce moteur d’aperçu ne permet pas de choisir un élément."),
        }
    }
}

impl From<ClipRefusal> for StartRefusal {
    fn from(r: ClipRefusal) -> Self {
        match r {
            ClipRefusal::NotLive => Self::NotLive,
            ClipRefusal::NoFrame => Self::NoFrame,
        }
    }
}

impl WebProof {
    fn blank(s: &TabSnapshot, origin: &str, destination: Destination, stage: ProofStage) -> Self {
        Self {
            instruction: Instruction::default(),
            instruction_revision: NEXT_INSTRUCTION.fetch_add(1, Ordering::Relaxed),
            tab: s.tab,
            origin: origin.to_string(),
            destination,
            confirmed: true,
            stage,
            shot: None,
            target: ProofTarget::None,
            element_zone: false,
            marks: Vec::new(),
            project: true,
            available: Vec::new(),
            chosen: BTreeSet::new(),
            clip: None,
            sampling: None,
            next_sample_ms: 0,
            clip_frame: 0,
            clip_shown: false,
            send: SendChoice { sheet: true, image: true, clip: false },
            drift: None,
            drift_kept: false,
            awaiting: None,
            early: None,
            note: None,
        }
    }

    fn live(s: &TabSnapshot) -> Result<(), StartRefusal> {
        if s.status != PreviewStatus::Live {
            return Err(StartRefusal::NotLive);
        }
        Ok(())
    }

    /// Capture de la vue courante (geste explicite).
    pub fn capture(s: &TabSnapshot, origin: &str, destination: Destination, now_ms: i64) -> Result<Self, StartRefusal> {
        Self::live(s)?;
        let shot = Shot::from(s, now_ms).ok_or(StartRefusal::NoFrame)?;
        let mut proof = Self::blank(s, origin, destination, ProofStage::Review);
        proof.take(shot, s);
        Ok(proof)
    }

    /// Mode sélection : le prochain clic dans la page désigne un élément.
    pub fn pick(s: &TabSnapshot, origin: &str, destination: Destination, offer: ProofOffer) -> Result<Self, StartRefusal> {
        if !offer.for_tab(Some(s)).element {
            return Err(StartRefusal::Unsupported);
        }
        Self::live(s)?;
        Ok(Self::blank(s, origin, destination, ProofStage::Picking { after: s.pick.as_ref().map(|p| p.id), sent: false }))
    }

    /// Prise animée sur les images de la navigation courante, 30 s au plus.
    pub fn record(s: &TabSnapshot, origin: &str, destination: Destination, now_ms: i64) -> Result<Self, StartRefusal> {
        let recorder = ClipRecorder::start(s, now_ms)?;
        let shot = Shot::from(s, now_ms).ok_or(StartRefusal::NoFrame)?;
        let mut proof = Self::blank(s, origin, destination, ProofStage::Recording);
        proof.take(shot, s);
        proof.clip = Some(recorder);
        proof.next_sample_ms = now_ms.saturating_add(SAMPLE_INTERVAL_MS);
        Ok(proof)
    }

    fn take(&mut self, shot: Shot, s: &TabSnapshot) {
        // Les erreurs proposées sont celles de la même navigation, aucune n'est choisie d'office.
        self.available = s.diagnostics.iter().filter(|d| d.generation == shot.generation).cloned().collect();
        self.chosen.retain(|id| self.available.iter().any(|d| d.id == *id));
        let at_ms = shot.at_ms;
        self.shot = Some(shot);
        // U79-B01 : la capture vérifiée déjà revenue remplace l'image ; attendue, elle la retient.
        if let Some(still) = self.early.take() {
            self.apply_still(still, s, at_ms);
        } else if self.awaiting.is_some() {
            self.withhold(CoverageGap::Capturing);
        }
    }

    /// U79-B01 : demande une capture vérifiée de l'image fixe ; rend l'identifiant à transmettre
    /// avec `PreviewInput::Capture`. L'image montrée reste retenue jusqu'à la réponse.
    pub fn request_still(&mut self) -> u64 {
        let id = NEXT_STILL.fetch_add(1, Ordering::Relaxed);
        self.sampling = None;
        self.awaiting = Some(id);
        self.early = None;
        self.withhold(CoverageGap::Capturing);
        id
    }

    /// Après la capture initiale, au plus une demande en vol. L'image fixe
    /// conserve son propre relevé, même si une capture suivante échoue.
    pub fn request_clip_capture(&mut self, now_ms: i64) -> Option<u64> {
        let clip = self.clip.as_ref()?;
        if self.stage != ProofStage::Recording || self.awaiting.is_some() || self.sampling.is_some()
            || now_ms < self.next_sample_ms || !clip.can_sample() || clip.elapsed_ms(now_ms) >= MAX_CLIP_MS {
            return None;
        }
        let id = NEXT_STILL.fetch_add(1, Ordering::Relaxed);
        self.sampling = Some(id);
        self.next_sample_ms = now_ms.saturating_add(SAMPLE_INTERVAL_MS);
        Some(id)
    }

    /// U79-B01 : la demande `id` n'a pas pu partir vers le moteur.
    pub fn still_failed(&mut self, id: u64) {
        if self.sampling == Some(id) {
            self.sampling = None;
        }
        if self.awaiting == Some(id) {
            self.awaiting = None;
            self.withhold(CaptureRefusal::NotReady.gap());
        }
    }

    /// U79-B01 : une capture vérifiée est attendue.
    pub fn capturing(&self) -> bool {
        self.awaiting.is_some()
    }

    fn withhold(&mut self, gap: CoverageGap) {
        if let Some(shot) = self.shot.as_mut() {
            shot.frame.fields = shot.frame.fields.withheld(gap);
        }
    }

    /// U79-B01 : la réponse de la capture vérifiée. Une image de la navigation courante de
    /// l'onglet (`s`) remplace l'image fixe (marques effacées si sa taille diffère) ; sinon, ou en
    /// cas de refus, l'image fixe reste retenue pour cette raison.
    ///
    /// U79-B02 : après une navigation ou un changement de taille (« Refaire la capture »), l'image
    /// prend la navigation, l'adresse, la vue et l'instant de la nouvelle capture. Tout ce qui
    /// appartenait à l'ancienne page est retiré : marques, cible et sa zone, erreurs d'une autre
    /// navigation, prise. Jamais une marque d'une ancienne page sur une nouvelle image.
    ///
    /// U79-B03 : un changement d'adresse sans changement de navigation (`pushState`, ancre) compte
    /// aussi comme une autre page. Sur la même page, les marques suivent la nouvelle image dans
    /// son repère (une autre résolution de la même vue) si les deux montrent la même position ;
    /// sinon elles sont retirées ([`Self::follow_marks`]).
    fn apply_still(&mut self, still: StillCapture, s: &TabSnapshot, now_ms: i64) {
        let Some(shot) = self.shot.as_mut() else { return };
        match still.outcome {
            Ok(frame) if frame.generation == still.generation && still.generation == s.generation => {
                // Une autre navigation ou une autre vue termine la prise. Une adresse changée sans
                // navigation la garde : chaque image de la prise porte sa propre adresse.
                let other_take = shot.generation != still.generation || shot.viewport != frame.fields.viewport;
                let moved = other_take || shot.url != s.url;
                let (from, same) = ((shot.frame.width, shot.frame.height), !moved && shot.frame.fields.same_place(&frame.fields));
                let to = (frame.width, frame.height);
                if moved {
                    shot.generation = still.generation;
                    shot.viewport = frame.fields.viewport;
                    shot.url = s.url.clone();
                    shot.at_ms = now_ms;
                    if matches!(self.target, ProofTarget::Element(_)) {
                        self.target = ProofTarget::None;
                        self.drift_kept = true;
                    }
                    self.element_zone = false;
                    self.drift = None;
                    self.available = s.diagnostics.iter().filter(|d| d.generation == still.generation).cloned().collect();
                    self.chosen.retain(|id| self.available.iter().any(|d| d.id == *id));
                    if other_take {
                        self.clip = None;
                        self.clip_frame = 0;
                        self.clip_shown = false;
                        self.send.clip = false;
                        // Jamais d'enregistrement sans prise : « Arrêter » n'aurait plus d'effet.
                        if self.stage == ProofStage::Recording {
                            self.stage = ProofStage::Review;
                        }
                    }
                }
                shot.frame = frame;
                shot.verified = true;
                self.clip_shown = false;
                self.follow_marks(from, to, same);
            }
            Ok(_) => shot.frame.fields = shot.frame.fields.withheld(CaptureRefusal::NotReady.gap()),
            Err(refusal) => shot.frame.fields = shot.frame.fields.withheld(refusal.gap()),
        }
    }

    /// U79-B03 : l'image fixe passe d'une image de `from` pixels à une image de `to` pixels. Si
    /// les deux montrent sans doute la même vue de la même page à la même position (`same`), les
    /// marques à la main suivent dans le nouveau repère, arrondies au large ; sinon, ou si l'une
    /// ne se convertit pas, toutes sont retirées et la relecture le dit. Jamais un masque décalé.
    fn follow_marks(&mut self, from: (u32, u32), to: (u32, u32), same: bool) {
        self.note = None;
        if self.marks.is_empty() {
            return;
        }
        let moved: Option<Vec<(Mark, PixelRect)>> = if same { self.marks.iter().map(|(m, r)| r.rescaled(from, to).map(|r| (*m, r))).collect() } else { None };
        match moved {
            Some(marks) => self.marks = marks,
            None => {
                self.marks.clear();
                self.note = Some(ImageNote::MarksDropped);
            }
        }
    }

    pub fn tab(&self) -> TabId {
        self.tab
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn stage(&self) -> &ProofStage {
        &self.stage
    }

    pub fn shot(&self) -> Option<&Shot> {
        self.shot.as_ref()
    }

    pub fn target(&self) -> &ProofTarget {
        &self.target
    }

    pub fn clip(&self) -> Option<&ClipRecorder> {
        self.clip.as_ref()
    }

    /// Le repère de l'image relue sert aux marques et au cadrage, y compris
    /// si la prise est la seule pièce demandée.
    pub fn clip_verified(&self) -> bool {
        self.clip.as_ref().zip(self.shot.as_ref()).is_some_and(|(clip, shot)| shot.verified && clip.verified_for(&shot.frame, &shot.url))
    }

    pub fn clip_frame(&self) -> usize {
        self.clip_frame
    }

    /// U23-A01 : l'image de la prise montrée comme image fixe ; `None` quand c'est une capture
    /// (avant tout choix, ou après « Refaire la capture »).
    pub fn shown_clip_frame(&self) -> Option<usize> {
        self.clip_shown.then_some(self.clip_frame)
    }

    /// U79-B03 : l'avis du dernier changement de l'image fixe (marques retirées, image refusée).
    pub fn note(&self) -> Option<ImageNote> {
        self.note
    }

    pub fn available(&self) -> &[Diagnostic] {
        &self.available
    }

    pub fn chosen(&self) -> &BTreeSet<u64> {
        &self.chosen
    }

    pub fn send(&self) -> SendChoice {
        self.send
    }

    pub fn project(&self) -> bool {
        self.project
    }

    pub fn drift(&self) -> Option<DriftCause> {
        self.drift.filter(|_| !self.drift_kept)
    }

    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    pub fn needs_confirmation(&self) -> bool {
        !self.confirmed
    }

    /// Une sélection a été envoyée au moteur pour cette preuve.
    pub fn mark_pick_sent(&mut self) {
        if let ProofStage::Picking { sent, .. } = &mut self.stage {
            *sent = true;
        }
    }

    /// L'état publié de l'onglet ; `true` si la preuve a changé.
    pub fn observe(&mut self, s: &TabSnapshot, now_ms: i64) -> bool {
        if s.tab != self.tab {
            return false;
        }
        if self.stage == ProofStage::Recording
            && let Some(id) = s.still.as_ref().map(|st| st.id)
            && (self.sampling == Some(id) || self.awaiting == Some(id))
            && let Some(clip) = self.clip.as_mut() {
            clip.capture(s, id, now_ms);
            if self.sampling == Some(id) {
                self.sampling = None;
                self.observe_stage(s, now_ms);
                return true;
            }
        }
        // U79-B01 : la capture vérifiée attendue ; pendant une sélection, gardée pour son image.
        let still = s.still.as_ref().filter(|st| Some(st.id) == self.awaiting).cloned();
        if let Some(still) = still {
            self.awaiting = None;
            if matches!(self.stage, ProofStage::Picking { .. }) {
                self.early = Some(still);
            } else {
                self.apply_still(still, s, now_ms);
            }
            self.observe_stage(s, now_ms);
            return true;
        }
        self.observe_stage(s, now_ms)
    }

    fn observe_stage(&mut self, s: &TabSnapshot, now_ms: i64) -> bool {
        match self.stage.clone() {
            ProofStage::Picking { after, .. } => {
                let Some(pick) = s.pick.as_ref().filter(|p| after.is_none_or(|a| p.id > a)) else { return false };
                self.target = match &pick.outcome {
                    PickOutcome::Found(e) => ProofTarget::Element(e.clone()),
                    PickOutcome::Inaccessible => ProofTarget::Inaccessible,
                    PickOutcome::Drifted(cause) => ProofTarget::Drifted(*cause),
                };
                self.element_zone = matches!(self.target, ProofTarget::Element(_));
                // L'image doit être celle de la navigation de la sélection ; sinon aucune capture.
                match Shot::from(s, now_ms).filter(|shot| shot.generation == pick.generation || !self.element_zone) {
                    Some(shot) => self.take(shot, s),
                    None => {
                        self.shot = None;
                        if self.element_zone {
                            self.target = ProofTarget::Drifted(DriftCause::Navigated);
                            self.element_zone = false;
                        }
                    }
                }
                self.stage = ProofStage::Review;
                self.drift = None;
                self.drift_kept = false;
                true
            }
            ProofStage::Recording => {
                let Some(clip) = self.clip.as_mut() else { return false };
                let ended = !clip.recording() || clip.observe(s, now_ms);
                if ended {
                    self.finish_recording();
                }
                ended
            }
            ProofStage::Review => {
                let Some(shot) = &self.shot else { return false };
                let drift = if s.generation != shot.generation {
                    Some(DriftCause::Navigated)
                } else if s.viewport != shot.viewport {
                    Some(DriftCause::Resized)
                } else {
                    None
                };
                let changed = drift != self.drift;
                self.drift = drift;
                changed
            }
        }
    }

    fn finish_recording(&mut self) {
        self.stage = ProofStage::Review;
        self.sampling = None;
        // Même une prise vérifiée demande un choix explicite après relecture.
        self.send.clip = false;
        self.clip_frame = 0;
        self.clip_shown = false;
    }

    /// Minuterie : termine une prise à 30 s même sans nouvelle image ; `true` si elle s'arrête.
    pub fn tick(&mut self, now_ms: i64) -> bool {
        let ended = self.stage == ProofStage::Recording && self.clip.as_mut().is_some_and(|c| c.tick(now_ms));
        if ended {
            self.finish_recording();
        }
        ended
    }

    /// Arrêt visible de l'enregistrement.
    pub fn stop(&mut self, now_ms: i64) -> bool {
        let stopped = self.stage == ProofStage::Recording && self.clip.as_mut().is_some_and(|c| c.stop(now_ms));
        if stopped {
            self.finish_recording();
        }
        stopped
    }

    /// Refaire la sélection sur la page actuelle : annotations et masques de l'ancienne image
    /// sont retirés, les erreurs choisies restent si elles sont encore proposées.
    pub fn repick(&mut self, s: &TabSnapshot, offer: ProofOffer) -> Result<(), StartRefusal> {
        if !offer.for_tab(Some(s)).element {
            return Err(StartRefusal::Unsupported);
        }
        Self::live(s)?;
        self.stage = ProofStage::Picking { after: s.pick.as_ref().map(|p| p.id), sent: false };
        self.target = ProofTarget::None;
        self.element_zone = false;
        self.marks.clear();
        self.drift = None;
        self.drift_kept = false;
        Ok(())
    }

    /// Garder uniquement la capture : la cible et sa géométrie sont retirées, rien n'est déduit.
    pub fn keep_capture_only(&mut self) {
        self.target = ProofTarget::None;
        self.element_zone = false;
        self.drift_kept = true;
    }

    /// L'onglet a perdu son moteur (réouverture, hôte remplacé) ; `false` : rien à garder.
    /// U79-B02 : la capture attendue ne reviendra pas (l'image reste retenue, pour cette raison) ;
    /// une réponse gardée pendant une sélection vient de l'ancien moteur : les deux sont oubliées.
    pub fn tab_closed(&mut self, now_ms: i64) -> bool {
        self.early = None;
        if self.awaiting.take().is_some() {
            self.withhold(CaptureRefusal::NotReady.gap());
        }
        match self.stage {
            ProofStage::Recording => {
                if let Some(clip) = self.clip.as_mut() {
                    clip.interrupt(now_ms);
                }
                self.finish_recording();
                true
            }
            ProofStage::Picking { .. } if self.shot.is_none() => false,
            ProofStage::Picking { .. } => {
                self.stage = ProofStage::Review;
                self.drift = Some(DriftCause::Stopped);
                true
            }
            ProofStage::Review => {
                self.drift = Some(DriftCause::Stopped);
                true
            }
        }
    }

    pub fn cancel_pick(&mut self) -> bool {
        matches!(self.stage, ProofStage::Picking { .. }) && {
            self.stage = ProofStage::Review;
            true
        }
    }

    /// Les dimensions de l'image prise (pixels).
    pub fn bounds(&self) -> Option<(u32, u32)> {
        self.shot.as_ref().map(|s| (s.frame.width, s.frame.height))
    }

    fn add(&mut self, mark: Mark, rect: PixelRect) -> bool {
        let Some(rect) = self.bounds().filter(|_| self.stage == ProofStage::Review).and_then(|b| rect.within(b)) else { return false };
        self.marks.push((mark, rect));
        self.note = None;
        true
    }

    /// Une zone annotée, en pixels de l'image.
    pub fn add_zone(&mut self, rect: PixelRect) -> bool {
        self.add(Mark::Zone, rect)
    }

    /// Un masque, en pixels de l'image : ses pixels sont remplacés avant tout encodage.
    pub fn add_mask(&mut self, rect: PixelRect) -> bool {
        self.add(Mark::Mask, rect)
    }

    pub fn undo(&mut self) -> bool {
        self.marks.pop().is_some()
    }

    /// Les masques posés à la main, en pixels de l'image prise.
    pub fn masks(&self) -> Vec<PixelRect> {
        self.marks.iter().filter(|(m, _)| *m == Mark::Mask).map(|(_, r)| *r).collect()
    }

    /// US79 : les champs de l'image fixe masqués d'office, en pixels de l'image prise.
    pub fn field_masks(&self) -> Vec<PixelRect> {
        self.shot.as_ref().map(|s| s.frame.fields.pixel_masks((s.frame.width, s.frame.height))).unwrap_or_default()
    }

    /// Tous les masques de l'image fixe : à la main, puis champs relevés.
    pub fn all_masks(&self) -> Vec<PixelRect> {
        let mut masks = self.masks();
        masks.extend(self.field_masks());
        masks
    }

    /// US79 : le masquage des champs de l'image fixe et de la prise.
    pub fn fields(&self) -> FieldStatus {
        FieldStatus {
            masked: self.field_masks().len(),
            image_gap: self.shot.as_ref().and_then(|s| s.frame.fields.reason()),
            clip_gap: self.clip.as_ref().and_then(ClipRecorder::coverage_gap),
            manual: !self.masks().is_empty(),
        }
    }

    /// U79-A02 : les pièces qui partiraient réellement vers une destination qui admet `support` :
    /// une image seulement s'il y a une capture, une prise seulement complète et admise. C'est ce
    /// que la vue affiche (case de la prise désactivée sinon) et ce que l'ajout joint.
    pub fn sent(&self, support: MediaSupport) -> SendChoice {
        let send = self.send;
        SendChoice {
            image: send.image && self.shot.is_some(),
            clip: send.clip && support.clip && self.clip.as_ref().is_some_and(ClipRecorder::complete),
            ..send
        }
    }

    /// U79-A02 : ce qui retient encore l'ajout des pièces réellement jointes ([`Self::sent`]),
    /// masques à la main et projection compris ; `None` : rien ne retient. Une incertitude non
    /// localisable l'emporte sur un cadre opaque à masquer. Une image fixe qui n'est pas une
    /// capture vérifiée est toujours retenue, quel que soit le chemin qui l'a amenée là.
    pub fn field_block(&self, support: MediaSupport) -> Option<FieldBlock> {
        let sent = self.sent(support);
        let (manual, crop) = (self.masks(), self.crop());
        let image = self.shot.as_ref().filter(|_| sent.image).and_then(|s| s.frame.fields.block((s.frame.width, s.frame.height), &manual, crop));
        let unverified = self.shot.as_ref().is_some_and(|s| sent.image && !s.verified);
        let image = if unverified { Some(image.filter(|b| !b.maskable).unwrap_or(FieldBlock { gap: CaptureRefusal::NotReady.gap(), maskable: false })) } else { image };
        let clip = self.clip.as_ref().filter(|_| sent.clip).and_then(|c| {
            let block = c.block(&manual, crop);
            if self.clip_verified() {
                block
            } else {
                Some(block.filter(|b| !b.maskable).unwrap_or(FieldBlock { gap: CoverageGap::Recorded, maskable: false }))
            }
        });
        [image, clip].into_iter().flatten().find(|b| !b.maskable).or(image).or(clip)
    }

    /// U79-A02 : les cadres opaques situés que les masques à la main ne couvrent pas encore, dans
    /// la zone envoyée des pièces réellement jointes (pixels de l'image), à entourer à la relecture.
    pub fn open_frames(&self, support: MediaSupport) -> Vec<PixelRect> {
        let sent = self.sent(support);
        let (manual, crop) = (self.masks(), self.crop());
        let mut out = self.shot.as_ref().filter(|_| sent.image).map(|s| s.frame.fields.open_frames((s.frame.width, s.frame.height), &manual, crop)).unwrap_or_default();
        for r in self.clip.as_ref().filter(|_| sent.clip).map(|c| c.open_frames(&manual, crop)).unwrap_or_default() {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }

    /// La zone de l'élément choisi, en pixels de l'image.
    pub fn element_rect(&self) -> Option<PixelRect> {
        let (ProofTarget::Element(e), Some(shot)) = (&self.target, &self.shot) else { return None };
        PixelRect::from_css(e.rect, (shot.viewport.width, shot.viewport.height), (shot.frame.width, shot.frame.height))
    }

    /// Les zones annotées (dont celle de l'élément s'il est retenu), en pixels de l'image prise.
    pub fn zones(&self) -> Vec<PixelRect> {
        let mut zones: Vec<PixelRect> = self.element_rect().filter(|_| self.element_zone).into_iter().collect();
        zones.extend(self.marks.iter().filter(|(m, _)| *m == Mark::Zone).map(|(_, r)| *r));
        zones
    }

    pub fn set_element_zone(&mut self, on: bool) {
        self.element_zone = on && matches!(self.target, ProofTarget::Element(_));
    }

    pub fn element_zone(&self) -> bool {
        self.element_zone
    }

    pub fn set_project(&mut self, on: bool) {
        self.project = on;
    }

    /// La projection envoyée : le plus petit cadre autour des zones, ou l'image entière.
    pub fn crop(&self) -> Option<PixelRect> {
        let zones = self.zones();
        let bounds = self.bounds()?;
        if !self.project || zones.is_empty() {
            return None;
        }
        PixelRect::around(&zones, PROJECTION_MARGIN, bounds)
    }

    pub fn toggle_diagnostic(&mut self, id: u64) -> bool {
        if !self.available.iter().any(|d| d.id == id) {
            return false;
        }
        if !self.chosen.remove(&id) {
            self.chosen.insert(id);
        }
        true
    }

    pub fn set_send(&mut self, choice: SendChoice) {
        self.send = choice;
    }

    pub fn instruction(&self) -> &str {
        self.instruction.text()
    }

    pub fn instruction_revision(&self) -> u64 {
        self.instruction_revision
    }

    /// La saisie personnelle reste dans l'éditeur de la fenêtre. La preuve ne garde
    /// que ce que l'on peut relire dans la fiche.
    pub fn set_instruction(&mut self, text: &str) {
        self.instruction = Instruction::new(text);
        self.instruction_revision = NEXT_INSTRUCTION.fetch_add(1, Ordering::Relaxed);
    }

    pub fn instruction_refusal(&self) -> Option<ProofRefusal> {
        if !self.send.sheet && !self.instruction().is_empty() {
            return Some(ProofRefusal::InstructionWithoutSheet);
        }
        let limit = crate::compose::excerpts::EXCERPT_MAX_BYTES;
        (self.instruction().len() > limit).then(|| ProofRefusal::Limit(inser_core::tr_format!(
            "Shorten the instruction to {} bytes or fewer after masking.",
            "Réduis la consigne à {} octets au maximum après masquage.",
            limit
        )))
    }

    /// Choisit l'image `index` de la prise comme image fixe (repli quand le clip n'est pas admis).
    ///
    /// U79-B03 : l'image peut avoir une autre résolution que l'image fixe (à 200 %, la capture
    /// vérifiée a deux fois celle du flux) : seule compte la vue. Les marques suivent si la page
    /// et la position sont les mêmes, sinon elles sont retirées ([`Self::follow_marks`]). Une
    /// image d'une autre adresse est une autre page : adresse, instant et cible suivent comme
    /// pour une capture refaite. Un refus est dit ([`ImageNote::FrameRefused`]).
    pub fn use_clip_frame(&mut self, index: usize) -> bool {
        let verified = self.clip.as_ref().is_some_and(ClipRecorder::verified);
        let found = self.clip.as_ref().and_then(|c| Some((c.frames().get(index).cloned()?, c.generation(), c.viewport(), c.started_ms())));
        let Some((frame, generation, viewport, started)) = found.filter(|f| self.shot.as_ref().is_some_and(|s| s.generation == f.1 && s.viewport == f.2)) else {
            self.note = Some(ImageNote::FrameRefused);
            return false;
        };
        let Some(shot) = self.shot.as_mut() else { return false };
        let moved = shot.url != frame.url;
        let (from, same) = ((shot.frame.width, shot.frame.height), !moved && frame.fields.viewport == viewport && shot.frame.fields.same_place(&frame.fields));
        if moved {
            shot.url = frame.url.clone();
            shot.at_ms = started.saturating_add(frame.at_ms);
            if matches!(self.target, ProofTarget::Element(_)) {
                self.target = ProofTarget::None;
                self.drift_kept = true;
            }
            self.element_zone = false;
        }
        // Recette RC79B-A01 : une image du flux n'est jamais vérifiée, elle a montré un champ en
        // clair, son masque posé à côté. Elle se regarde et ne part pas ; « Refaire la capture »
        // prend la page actuelle, vérifiée.
        let fields = if verified { frame.fields } else { frame.fields.withheld(CoverageGap::Recorded) };
        shot.frame = PreviewFrame { tab: shot.tab, generation, width: frame.width, height: frame.height, png: frame.png, fields };
        shot.verified = verified;
        self.follow_marks(from, (frame.width, frame.height), same);
        // U79-B01 : le choix de l'utilisateur l'emporte sur une capture encore attendue.
        self.awaiting = None;
        self.early = None;
        self.clip_frame = index;
        self.clip_shown = true;
        self.send.image = true;
        true
    }

    pub fn session_changed(&mut self, current: &Destination) {
        if *current != self.destination {
            self.confirmed = false;
        }
    }

    pub fn confirm_destination(&mut self, current: Destination) {
        self.destination = current;
        self.confirmed = true;
    }

    /// La fiche telle qu'elle sera envoyée (sans version : fixée à l'ajout).
    pub fn sheet(&self) -> Option<ProofSheet> {
        let shot = self.shot.as_ref()?;
        let crop = self.crop();
        let zones = self
            .zones()
            .into_iter()
            .filter_map(|z| match crop {
                Some(c) => {
                    let x1 = (z.x + z.width).min(c.x + c.width);
                    let y1 = (z.y + z.height).min(c.y + c.height);
                    let (x0, y0) = (z.x.max(c.x), z.y.max(c.y));
                    (x1 > x0 && y1 > y0).then(|| PixelRect { x: x0 - c.x, y: y0 - c.y, width: x1 - x0, height: y1 - y0 })
                }
                None => Some(z),
            })
            .collect();
        let element = match &self.target {
            ProofTarget::Element(e) => Some(e.clone()),
            _ => None,
        };
        let image = crop.map_or((shot.frame.width, shot.frame.height), |c| (c.width, c.height));
        Some(ProofSheet {
            instruction: self.instruction.clone(),
            origin: self.origin.clone(),
            url: shot.url.clone(),
            viewport: shot.viewport,
            capture: (shot.frame.width, shot.frame.height),
            image,
            crop,
            taken_at_ms: shot.at_ms,
            element,
            target_note: match &self.target {
                ProofTarget::Inaccessible => Some("the selected element was not accessible".into()),
                ProofTarget::Drifted(_) => Some("the page changed during the selection".into()),
                ProofTarget::None if self.drift_kept => Some("capture only, the target was dropped after the page changed".into()),
                _ => None,
            },
            zones,
            masks: self.all_masks().len(),
            diagnostics: self.available.iter().filter(|d| self.chosen.contains(&d.id)).cloned().collect(),
        })
    }

    /// Vérifie la preuve pour `current` et rend le travail de préparation des pièces (à faire
    /// hors du fil de l'interface). Rien n'est encodé ici. Les champs relevés sont masqués, mais
    /// leur couverture n'est pas vérifiée : l'ajout passe par [`Self::prepare_for_draft`].
    pub fn prepare(&self, current: &Destination, support: MediaSupport) -> Result<ProofJob, ProofRefusal> {
        if self.stage != ProofStage::Review {
            return Err(ProofRefusal::NotReady);
        }
        if !self.confirmed || *current != self.destination {
            return Err(ProofRefusal::DestinationChanged);
        }
        if let (Some(cause), ProofTarget::Element(_)) = (self.drift(), &self.target) {
            return Err(ProofRefusal::Drifted(cause));
        }
        if let Some(refusal) = self.instruction_refusal() {
            return Err(refusal);
        }
        let send = self.send;
        if !send.sheet && !send.image && !send.clip {
            return Err(ProofRefusal::NothingChosen);
        }
        let clip = match (&self.clip, send.clip) {
            (_, false) => None,
            (None, true) => return Err(ProofRefusal::NothingChosen),
            (Some(c), true) if !c.complete() => return Err(ProofRefusal::ClipIncomplete(c.end().unwrap_or(ClipEnd::Closed))),
            (Some(_), true) if !support.clip => return Err(ProofRefusal::ClipRefused),
            (Some(_), true) if !self.clip_verified() => return Err(ProofRefusal::Image(ImageRefusal::UnverifiedClip)),
            (Some(c), true) => Some(c.clone()),
        };
        let sheet = self.sheet().ok_or(ProofRefusal::NoCapture)?;
        let shot = self.shot.as_ref().ok_or(ProofRefusal::NoCapture)?;
        Ok(ProofJob {
            sheet: send.sheet.then_some(sheet),
            image: send.image.then(|| shot.frame.png.clone()),
            clip,
            clip_info: self.clip.as_ref().filter(|_| send.clip).map(|c| ClipInfo { duration_ms: c.duration_ms(), frames: c.frames().len() as u32 }),
            // U79-A02 : les masques à la main valent pour toute la preuve ; les champs relevés de
            // l'image fixe ne masquent qu'elle, ceux de chaque image de la prise viennent d'elle.
            masks: self.masks(),
            fields: self.field_masks(),
            zones: self.zones(),
            crop: self.crop(),
        })
    }

    /// L'ajout au brouillon : [`Self::prepare`], puis US79 le refus d'une pièce réellement jointe
    /// dont les champs ne sont pas tous situés ([`Self::field_block`]) : un cadre opaque situé
    /// tant qu'un masque à la main ne le couvre pas dans la zone envoyée, une incertitude non
    /// localisable tant que la pièce n'est pas retirée. C'est le seul chemin d'ajout de la vue.
    pub fn prepare_for_draft(&self, current: &Destination, support: MediaSupport) -> Result<ProofJob, ProofRefusal> {
        let job = self.prepare(current, support)?;
        match self.field_block(support) {
            Some(FieldBlock { maskable: true, .. }) => Err(ProofRefusal::Image(ImageRefusal::FrameUnmasked)),
            Some(_) => Err(ProofRefusal::Image(ImageRefusal::FieldsUncovered)),
            None => Ok(job),
        }
    }
}

#[cfg(test)]
mod tests;
