//! US24 · T121 : la preuve web dans l'onglet « Aperçu ». Une entrée compacte dans la barre, puis
//! des actions progressives : choisir un élément, capturer la vue ou enregistrer (30 s au plus,
//! arrêt visible) ; ensuite une relecture sur l'image finale (zones et masques glissés sur l'image,
//! projection minimale), les erreurs cochées une à une, le choix explicite de ce qui part et le
//! texte exact de la fiche. L'ajout passe par le brouillon de la session
//! ([`crate::thread::attachments::attach_proof_files`]). Contrat : `docs/preuve-web.md`.
//!
//! US79 : les champs de saisie relevés sont masqués d'office dans l'image relue (comme dans
//! l'envoi), et la ligne `preview-proof-fields` le dit. Quand la couverture d'une pièce qui
//! partirait réellement est incertaine, elle devient une alerte et l'ajout est refusé
//! ([`WebProof::prepare_for_draft`]) : un cadre opaque situé, entouré sur l'image
//! (`preview-proof-opaque-<n>`), se lève par un masque à la main qui le couvre dans la zone
//! envoyée ; une incertitude non localisable, par le retrait de la pièce ou une autre capture.
//!
//! U79-B01 : chaque geste qui prend une image fixe (capture, sélection, enregistrement) demande
//! aussi une capture vérifiée ([`WebProof::request_still`]) ; l'ajout attend sa réponse, et
//! « Refaire la capture » (`preview-proof-recapture`) en redemande une quand l'image reste
//! retenue. Chaque cadre opaque entouré porte « Masquer ce cadre »
//! (`preview-proof-mask-frame-<n>`), qui pose exactement son rectangle ouvert.
//!
//! U79-B02 : ce bouton reste entier dans l'image et se nomme par son cadre (« Masquer le
//! cadre 2 », libellé visible « Masquer ») ; pendant la relecture, le clavier lui appartient
//! ([`PreviewPane::proof_reviewing`]).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, DispatchPhase, Entity, FocusHandle, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Toggled, Window, canvas, div, px,
};
use inser_agents::compose::attachments::web_proof::{ProofRefusal, next_proof_version, sheet_text};
use inser_agents::review::preview::proof::{ProofOffer, ProofStage, ProofTarget, SendChoice, StartRefusal, WebProof};
use inser_agents::review::preview::proof_offer;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::backend::preview::{InputRefusal, PreviewFrame, PreviewInput, RawFieldSurvey, TabSnapshot};
use inser_core::backend::preview::proof::{ClipEnd, CoverageGap, FieldBlock, PixelRect, render_still};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_bordered};
use inser_ui::typography;
use inser_ui::typography::Typography as _;

use super::{PreviewPane, shows_page};
use crate::thread::attachments::{attach_proof_files, draft_destination, draft_file_names, proof_media_support_for};
use crate::widgets::painted::Still;

/// Hauteur maximale de l'image relue (px).
pub const REVIEW_IMAGE_MAX_H: f32 = 260.0;
/// Glisser minimal pour une marque (px affichés).
const MIN_DRAG: f32 = 4.0;

/// L'outil du glisser sur l'image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Zone,
    Mask,
}

/// L'état de vue de la preuve d'un panneau (la preuve elle-même est dans `PreviewTabs`).
#[derive(Default)]
pub struct ProofUi {
    instruction: Option<InstructionEditor>,
    /// Les actions de preuve sont dépliées sous la barre.
    pub menu: bool,
    pub tool: Tool,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    image_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    panel_width: Rc<Cell<f32>>,
    /// U79-B03 : la taille mesurée du dernier bouton « Masquer » rendu (px affichés ; elle suit la langue).
    mask_button: Rc<Cell<Option<(f32, f32)>>>,
    /// L'image finale affichée : (clé, image, taille en pixels).
    pub(super) shown: Option<(u64, Entity<Still>, (u32, u32))>,
    start: Option<StartRefusal>,
    notice: Option<ProofRefusal>,
    attaching: bool,
    /// U23-A01 : le focus de « Ajouter au brouillon », où va le clavier quand le dernier
    /// « Masquer » disparaît.
    attach_focus: Option<FocusHandle>,
    /// U23-A02 : le focus des boutons « Masquer », par position : quand l'un disparaît, le
    /// clavier va à un bouton restant.
    mask_focus: Vec<FocusHandle>,
}

struct InstructionEditor {
    revision: u64,
    input: Entity<TextareaState>,
    _changed: Subscription,
}

impl ProofUi {
    /// La preuve peut être remplacée ou abandonnée dans une autre fenêtre, même si
    /// celle-ci est masquée. Libérer aussi le texte original et l'historique Annuler.
    pub(super) fn sync_instruction(&mut self, proof: Option<&WebProof>) {
        if self.instruction.as_ref().is_some_and(|e| Some(e.revision) != proof.map(WebProof::instruction_revision)) {
            self.instruction = None;
        }
    }
}

/// La taille d'affichage d'une image de `size` pixels pour une largeur disponible `width`.
pub fn fit(size: (u32, u32), width: f32) -> (f32, f32) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let width = if width.is_finite() && width > 40.0 { width } else { 360.0 };
    let scale = (width / w).min(REVIEW_IMAGE_MAX_H / h).min(1.0);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// Le rectangle glissé (px affichés en `display`) en pixels d'une image de `size` pixels.
pub fn drag_rect(from: (f32, f32), to: (f32, f32), display: (f32, f32), size: (u32, u32)) -> Option<PixelRect> {
    if (from.0 - to.0).abs() < MIN_DRAG || (from.1 - to.1).abs() < MIN_DRAG || display.0 <= 0.0 || display.1 <= 0.0 {
        return None;
    }
    let (kx, ky) = (size.0 as f32 / display.0, size.1 as f32 / display.1);
    PixelRect::between((from.0 * kx, from.1 * ky), (to.0 * kx, to.1 * ky), size)
}

/// Taille supposée du bouton « Masquer » avant sa première mesure (px affichés).
const MASK_BUTTON_GUESS: (f32, f32) = (90.0, 24.0);

/// U79-B03 : l'origine du bouton « Masquer » d'un cadre `(x0, y0, x1, y1)`, en points d'une image
/// affichée de `image` points, pour un bouton de `button` points. Ancré au coin du cadre qui
/// laisse le plus de place, puis borné à l'image sur les quatre bords. Une image plus étroite (ou
/// moins haute) que le bouton le garde contre son bord gauche (haut) : il déborde alors.
pub fn mask_button_origin(frame: (f32, f32, f32, f32), image: (f32, f32), button: (f32, f32)) -> (f32, f32) {
    let ((x0, y0, x1, y1), (w, h), (bw, bh)) = (frame, image, button);
    let x = if w - x0 >= x1 { x0 + 2.0 } else { x1 - 2.0 - bw };
    let y = if h - y0 >= y1 { y0 + 2.0 } else { y1 - 2.0 - bh };
    (x.min(w - bw).max(0.0), y.min(h - bh).max(0.0))
}

fn small_button(id: &str, icon: Option<Lucide>, text: SharedString, enabled: bool, cx: &App) -> Button {
    let t = *cx.tokens();
    Button::new(SharedString::from(id.to_string()))
        .accessibility_label(text.clone())
        .disabled(!enabled)
        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(if enabled { t.fg } else { t.fg_faint })
        .when(!enabled, |d| d.opacity(0.6))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.panel_hover)))
        .when_some(icon, |d, icon| d.child(Icon::new(icon).with_size(px(13.0))))
        .child(text)
}

fn icon_button(id: &str, icon: Lucide, label: SharedString, cx: &App) -> Button {
    let t = *cx.tokens();
    let tip = label.clone();
    Button::new(SharedString::from(id.to_string()))
        .accessibility_label(label)
        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded(px(6.0))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
        .child(Icon::new(icon).with_size(px(14.0)))
}

/// Une case à cocher compacte (rôle CheckBox, état exposé).
fn check(id: &str, text: SharedString, on: bool, enabled: bool, cx: &App) -> Button {
    let t = *cx.tokens();
    let mark = div()
        .id(SharedString::from(format!("{id}-mark")))
        .test_support()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(13.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(if on { t.fg } else { t.fg_muted })
        .when(on, |d| d.bg(t.fg).text_color(t.panel).child(Icon::new(Lucide::Check).with_size(px(10.0))));
    Button::new(SharedString::from(id.to_string()))
        .role(gpui_kit::Role::CheckBox)
        .accessibility_label(text.clone())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .disabled(!enabled)
        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
        .flex()
        .min_w_0()
        .items_center()
        // US79 : étirée dans une colonne, la case reste au début de sa ligne, jamais centrée.
        .justify_start()
        .gap(px(6.0))
        .py(px(3.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .text_role(typography::BUTTON_SM, cx)
        .text_color(if enabled { t.fg } else { t.fg_faint })
        .when(!enabled, |d| d.opacity(0.6))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.panel_hover)))
        .child(mark)
        .child(div().min_w_0().truncate().child(text))
}

fn said(id: &str, text: impl Into<SharedString>, role: gpui_kit::Role) -> impl IntoElement + gpui_kit::Styled {
    let text: SharedString = text.into();
    div().id(SharedString::from(id.to_string())).role(role).aria_label(text.clone()).test_support().child(text)
}

fn kind_key(png: &Arc<[u8]>, marks: &[PixelRect], zones: &[PixelRect]) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (Arc::as_ptr(png) as *const u8 as usize).hash(&mut h);
    marks.hash(&mut h);
    0xA5u8.hash(&mut h);
    zones.hash(&mut h);
    h.finish()
}

/// À travers deux trames distinctes, exiger une suite ininterrompue de relevés complets
/// concordants, y compris les défilements et les identités des champs. Une image illisible,
/// une géométrie approximative ou un cadre opaque ne permet jamais ce raccourci.
fn same_view(frame: &PreviewFrame, geometry: &Arc<RawFieldSurvey>, s: &TabSnapshot) -> bool {
    let Some(next) = &s.frame else { return false };
    let size = (frame.width, frame.height);
    !s.frame_is_stale && shows_page(frame, s) && shows_page(next, s)
        && (next.width, next.height) == size
        && s.viewport.display_size(size.0, size.1) == (s.viewport.width as f32, s.viewport.height as f32)
        && s.pick_geometry.as_ref().is_some_and(|g| Arc::ptr_eq(g, geometry))
        && frame.fields.complete() && frame.fields.same_place(&next.fields) && frame.fields == next.fields
}

/// Comparer sans tolérance le point et son voisinage (libellé compris), dans le vrai
/// repère des pixels. Un changement ailleurs dans la page peut être une animation.
fn unchanged_at(a: &gpui_kit::RenderImage, b: &gpui_kit::RenderImage, frame: &PreviewFrame, x: f32, y: f32) -> bool {
    use inser_core::backend::preview::proof::CssRect;
    let Some((a, b)) = a.as_bytes(0).zip(b.as_bytes(0)) else { return false };
    let viewport = frame.fields.viewport;
    if !(0.0..viewport.width as f32).contains(&x) || !(0.0..viewport.height as f32).contains(&y) {
        return false;
    }
    let (x, y) = (x as u32, y as u32);
    let left = x.saturating_sub(80);
    let top = y.saturating_sub(14);
    let area = CssRect { x: left, y: top, width: x + 81 - left, height: y + 15 - top };
    let Some(r) = PixelRect::from_css(area, (viewport.width, viewport.height), (frame.width, frame.height)) else { return false };
    let stride = frame.width as usize * 4;
    let len = stride * frame.height as usize;
    a.len() == len && b.len() == len && (r.y..r.y + r.height).all(|row| {
        let start = row as usize * stride + r.x as usize * 4;
        let end = start + r.width as usize * 4;
        a[start..end] == b[start..end]
    })
}

impl PreviewPane {
    fn offer(&self, cx: &App) -> Option<ProofOffer> {
        let snapshot = self.store.read(cx).entry(self.id).and_then(|entry| entry.snapshot());
        proof_offer(cx).map(|offer| offer.for_tab(snapshot))
    }

    fn web_proof<'a>(&self, cx: &'a App) -> Option<&'a WebProof> {
        self.store.read(cx).entry(self.id).and_then(|e| e.proof())
    }

    /// U79-B02 : la relecture d'une preuve couvre la surface ; le clavier est à elle.
    pub(super) fn proof_reviewing(&self, cx: &App) -> bool {
        self.web_proof(cx).is_some_and(|p| *p.stage() == ProofStage::Review)
    }

    /// Le clic du mode sélection ; `true` s'il a été pris par la preuve.
    pub(super) fn proof_click(&mut self, x: f32, y: f32, cx: &mut Context<Self>) -> bool {
        let Some(ProofStage::Picking { sent, .. }) = self.web_proof(cx).map(WebProof::stage) else { return false };
        if *sent || self.checking_pick.is_some() {
            return true;
        }
        if !self.try_pick(x, y, cx) {
            self.store.update(cx, |p, cx| p.refuse(self.id, InputRefusal::StaleFrame, cx));
        }
        true
    }

    fn try_pick(&mut self, x: f32, y: f32, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.snapshot(cx) else { return false };
        let Some((shown, image, geometry)) = &self.painted else { return false };
        let Some(latest) = &s.frame else { return false };
        if shown.fields.moving || s.frame_is_stale || !shows_page(shown, &s) || self.unreadable.is_some() {
            return false;
        }
        if Arc::ptr_eq(&shown.png, &latest.png) {
            self.submit_pick(x, y, cx);
            return true;
        }
        let Some(geometry) = geometry.clone().filter(|g| same_view(shown, g, &s)) else { return false };
        // Le décodage continu peut sauter la trame publiée au clic. Comparer celle-ci
        // une fois hors du fil de rendu, sans interrompre l'affichage du direct.
        let at = std::time::Instant::now();
        let (prior, frame, svg) = (image.clone(), latest.clone(), cx.svg_renderer());
        let compare = cx.background_executor().spawn(async move {
            gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, frame.png.to_vec()).to_image_data(svg)
                .is_ok_and(|new| unchanged_at(&prior, &new, &frame, x, y))
        });
        let (shown, image) = (shown.clone(), image.clone());
        self.checking_pick = Some(cx.spawn(async move |this, cx| {
            let unchanged = compare.await;
            let _ = this.update(cx, |this, cx| {
                this.checking_pick = None;
                if !matches!(this.web_proof(cx).map(WebProof::stage), Some(ProofStage::Picking { sent: false, .. })) {
                    return;
                }
                if unchanged && at.elapsed() < std::time::Duration::from_secs(1) && this.unreadable.is_none()
                    && this.snapshot(cx).is_some_and(|now| same_view(&shown, &geometry, &now))
                    && this.painted.as_ref().is_some_and(|(frame, current, g)| {
                        frame.tab == shown.tab && frame.generation == shown.generation
                            && (frame.width, frame.height) == (shown.width, shown.height)
                            && g.as_ref().is_some_and(|g| Arc::ptr_eq(g, &geometry))
                            && (Arc::ptr_eq(current, &image) || unchanged_at(&image, current, &shown, x, y))
                    })
                {
                    this.submit_pick(x, y, cx);
                } else {
                    this.store.update(cx, |p, cx| p.refuse(this.id, InputRefusal::StaleFrame, cx));
                }
            });
        }));
        true
    }

    fn submit_pick(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        // U79-B01 : l'image fixe de la sélection est une capture vérifiée.
        if self.store.update(cx, |p, cx| p.pick_at(self.id, x, y, cx)).is_ok() {
            self.proof_request_still(cx);
        }
    }

    /// U79-B01 : demande une capture vérifiée pour l'image fixe de la preuve ; si la demande ne
    /// peut pas partir, l'image reste retenue pour cette raison.
    fn proof_request_still(&mut self, cx: &mut Context<Self>) {
        let id = self.id;
        self.store.update(cx, |p, cx| {
            let Some(still) = p.update_proof(id, |proof| proof.request_still(), cx) else { return };
            if p.send(id, PreviewInput::Capture { id: still }, cx).is_err() {
                p.update_proof(id, |proof| proof.still_failed(still), cx);
            }
        });
    }

    /// Échap en mode sélection ; `true` si la touche a été prise.
    pub(super) fn proof_escape(&mut self, cx: &mut Context<Self>) -> bool {
        self.checking_pick = None;
        let picking = self.store.read(cx).entry(self.id).is_some_and(|e| e.picking());
        if picking {
            let id = self.id;
            self.store.update(cx, |p, cx| p.cancel_pick(id, cx));
        }
        picking
    }

    fn proof_start(&mut self, kind: Lucide, cx: &mut Context<Self>) {
        self.checking_pick = None;
        let (id, destination) = (self.id, draft_destination(&self.task_id, cx));
        let result = self.store.update(cx, |p, cx| match kind {
            Lucide::Crosshair => p.start_pick(id, destination, cx),
            Lucide::Video => p.start_record(id, destination, cx),
            _ => p.start_capture(id, destination, cx),
        });
        self.proof.start = result.err();
        self.proof.notice = None;
        if self.proof.start.is_none() {
            self.proof.menu = false;
            // U79-B01 : la sélection demande sa capture au clic ; capture et enregistrement, ici.
            if kind != Lucide::Crosshair {
                self.proof_request_still(cx);
            }
        }
        cx.notify();
    }

    fn proof_update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut WebProof)) {
        let id = self.id;
        self.store.update(cx, |p, cx| p.update_proof(id, f, cx));
        self.proof.notice = None;
        cx.notify();
    }

    fn proof_discard(&mut self, cx: &mut Context<Self>) {
        let id = self.id;
        self.store.update(cx, |p, cx| p.discard_proof(id, cx));
        self.proof.notice = None;
        self.proof.start = None;
        self.proof.drag = None;
        self.proof.shown = None;
        self.proof.instruction = None;
        cx.notify();
    }

    /// « Ajouter au brouillon » : vérifications, préparation hors du fil, ajout au brouillon exact.
    fn proof_attach(&mut self, cx: &mut Context<Self>) {
        if self.proof.attaching {
            return;
        }
        let destination = draft_destination(&self.task_id, cx);
        let support = proof_media_support_for(&self.task_id, cx);
        // Un changement de profil ou de capture entre le choix et l’ajout impose de
        // relire les pièces restantes. Ne pas ajouter silencieusement un lot incomplet.
        if self.web_proof(cx).is_some_and(|p| p.send().clip && (!support.clip || !p.clip_verified())) {
            self.proof_update(cx, |p| p.set_send(SendChoice { clip: false, ..p.send() }));
            self.proof.notice = Some(if support.clip {
                ProofRefusal::Image(inser_core::backend::preview::proof::ImageRefusal::UnverifiedClip)
            } else {
                ProofRefusal::ClipRefused
            });
            return;
        }
        // US79 : seul chemin d'ajout ; il refuse une pièce dont les champs ne sont pas tous situés.
        let job = match self.web_proof(cx).map(|p| p.prepare_for_draft(&destination, support)) {
            Some(Ok(job)) => job,
            Some(Err(refusal)) => {
                self.proof.notice = Some(refusal);
                cx.notify();
                return;
            }
            None => return,
        };
        let Some(proof) = self.web_proof(cx) else { return };
        let (revision, send) = (proof.instruction_revision(), proof.send());
        let names = draft_file_names(&self.task_id, cx);
        let version = next_proof_version(names.iter().map(String::as_str));
        self.proof.attaching = true;
        self.proof.notice = None;
        cx.notify();
        let task = self.task_id.to_string();
        cx.spawn(async move |this, cx| {
            let files = cx.background_executor().spawn(async move { job.run(version) }).await;
            let _ = this.update(cx, |this, cx| {
                this.proof.attaching = false;
                // Ne jamais joindre une fiche abandonnée ou remplacée pendant l'encodage.
                if this.web_proof(cx).is_none_or(|p| p.instruction_revision() != revision || p.send() != send || *p.stage() != ProofStage::Review) {
                    cx.notify();
                    return;
                }
                let result = files.and_then(|files| attach_proof_files(&task, &destination, files, cx));
                match result {
                    Ok(()) => {
                        this.proof_discard(cx);
                        toast(cx, tr("Proof added to the draft.", "Preuve ajoutée au brouillon."), Tone::Success, ToastOptions::default());
                    }
                    Err(refusal) => this.proof.notice = Some(refusal),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Le bouton d'entrée de la barre : un seul, il déplie les actions.
    pub(super) fn render_proof_button(&self, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let has_frame = self.snapshot(cx).is_some_and(|s| s.frame.is_some() && !s.frame_is_stale);
        let offered = self.offer(cx).is_some_and(|o| o.capture);
        let enabled = live && has_frame && offered;
        let open = self.proof.menu || self.web_proof(cx).is_some();
        let label = tr("Prepare a proof for the draft", "Préparer une preuve pour le brouillon");
        Button::new("preview-proof")
            .accessibility_label(label)
            .aria_expanded(open)
            .disabled(!enabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .rounded(px(6.0))
            .text_color(if enabled { if open { t.fg } else { t.fg_muted } } else { t.fg_faint })
            .when(open, |d| d.bg(t.panel_active))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
            .when(!enabled, |d| d.opacity(0.6))
            .when(enabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(t.panel_hover).text_color(t.fg)).on_click(cx.listener(|this, _, _, cx| {
                    if this.web_proof(cx).is_none() {
                        this.proof.menu = !this.proof.menu;
                        this.proof.start = None;
                        cx.notify();
                    }
                }))
            })
            .child(Icon::new(Lucide::Crosshair).with_size(px(14.0)))
            .into_any_element()
    }

    /// La bande sous la barre : actions de départ, mode sélection ou enregistrement en cours.
    pub(super) fn render_proof_tray(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let (stage, elapsed) = {
            let store = self.store.read(cx);
            let now = store.now();
            let entry = store.entry(self.id)?;
            let proof = entry.proof();
            (proof.map(|p| p.stage().clone()), proof.and_then(|p| p.clip()).map(|c| c.elapsed_ms(now)))
        };
        let bar = div()
            .id("preview-proof-tray")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Proof actions", "Actions de preuve"))
            .test_support()
            .absolute()
            .bottom(px(8.0))
            .left(px(8.0))
            .right(px(8.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(t.raised)
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::CAPTION, cx)
            .text_color(t.fg_muted)
            // Un clic sur la bande n'atteint jamais la page dessous.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let content = match stage {
            None if self.proof.menu => {
                let offer = self.offer(cx).unwrap_or(ProofOffer { capture: false, element: false, diagnostics: false });
                let mut row = bar
                    .when(offer.element, |d| {
                        d.child(small_button("preview-proof-pick", Some(Lucide::Crosshair), tr("Select an element", "Choisir un élément").into(), true, cx).on_click(
                            cx.listener(|this, _, _, cx| this.proof_start(Lucide::Crosshair, cx)),
                        ))
                    })
                    .child(small_button("preview-proof-capture", Some(Lucide::Camera), tr("Capture the view", "Capturer la vue").into(), offer.capture, cx).on_click(
                        cx.listener(|this, _, _, cx| this.proof_start(Lucide::Camera, cx)),
                    ))
                    .child(small_button("preview-proof-record", Some(Lucide::Video), tr("Record (30 s max)", "Enregistrer (30 s max)").into(), offer.capture, cx).on_click(
                        cx.listener(|this, _, _, cx| this.proof_start(Lucide::Video, cx)),
                    ));
                let missing = offer.missing();
                if !missing.is_empty() {
                    let text = tr_format!("Not available with this engine: {}", "Indisponible avec ce moteur : {}", missing.join(", "));
                    row = row.child(said("preview-proof-unavailable", text, gpui_kit::Role::Label).min_w_0().flex_1().truncate().text_color(t.fg_faint));
                } else {
                    row = row.child(div().flex_1());
                }
                if let Some(refusal) = self.proof.start {
                    row = row.child(said("preview-proof-start-refusal", refusal.text(), gpui_kit::Role::Alert).text_color(t.diag_warning));
                }
                row.child(icon_button("preview-proof-close", Lucide::X, tr("Close proof actions", "Fermer les actions de preuve").into(), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.proof.menu = false;
                        cx.notify();
                    },
                )))
            }
            Some(ProofStage::Picking { sent, .. }) => {
                let hint = if sent {
                    tr("Reading the element…", "Lecture de l’élément…")
                } else {
                    tr("Click an element in the page. Esc cancels.", "Clique sur un élément de la page. Échap annule.")
                };
                bar.child(div().flex_none().text_color(t.fg).child(Icon::new(Lucide::Crosshair).with_size(px(13.0))))
                    .child(said("preview-proof-hint", hint, gpui_kit::Role::Status).min_w_0().flex_1().truncate().text_color(t.fg))
                    .child(small_button("preview-proof-cancel-pick", None, tr("Cancel", "Annuler").into(), true, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.proof_escape(cx);
                    })))
            }
            Some(ProofStage::Recording) => {
                let secs = elapsed.unwrap_or(0) / 1000;
                let text = tr_format!("Recording · {secs} s of 30 s · typing paused", "Enregistrement · {secs} s sur 30 s · saisie suspendue");
                bar.child(div().flex_none().size(px(8.0)).rounded_full().bg(t.diag_error))
                    .child(said("preview-proof-recording", text, gpui_kit::Role::Status).min_w_0().flex_1().truncate().tabular_nums().text_color(t.fg))
                    .child(small_button("preview-proof-stop", Some(Lucide::CircleStop), tr("Stop", "Arrêter").into(), true, cx).on_click(cx.listener(|this, _, _, cx| {
                        let id = this.id;
                        this.store.update(cx, |p, cx| p.stop_recording(id, cx));
                    })))
            }
            _ => return None,
        };
        Some(content.into_any_element())
    }

    /// L'image finale à montrer : masques dans les pixels, contours des zones (comme l'envoi).
    fn proof_image(&mut self, proof: &WebProof, cx: &mut App) -> Option<(Entity<Still>, (u32, u32))> {
        let shot = proof.shot()?;
        // US79 : les champs relevés sont masqués à la relecture comme à l'envoi.
        let (masks, zones) = (proof.all_masks(), proof.zones());
        let key = kind_key(&shot.frame.png, &masks, &zones);
        if self.proof.shown.as_ref().map(|(k, _, _)| *k) != Some(key) {
            let png = shot.frame.png.clone();
            let size = (shot.frame.width, shot.frame.height);
            let shown = Still::capture(move || render_still(&png, &masks, &zones, None).map(|(bytes, _, _)| bytes), cx);
            self.proof.shown = Some((key, shown, size));
        }
        self.proof.shown.as_ref().map(|(_, image, size)| (image.clone(), *size))
    }

    /// Un point de la fenêtre en pixels affichés de l'image, borné à l'image (U79-A03 : un
    /// pointeur sorti de l'image vaut son bord le plus proche).
    fn local(&self, at: Point<Pixels>) -> (f32, f32) {
        let Some(b) = self.proof.image_bounds.get() else { return (0.0, 0.0) };
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        (f32::from(at.x - b.origin.x).clamp(0.0, w), f32::from(at.y - b.origin.y).clamp(0.0, h))
    }

    /// Fin du glissement au point de relâchement `at`, dans l'image ou dehors.
    fn end_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((from, _)) = self.proof.drag.take() else { return };
        let Some((_, _, size)) = self.proof.shown.clone() else { return };
        // U79-A03 (revue RU79-R02, constat 2) : origine et dimensions de la même boîte, celle où
        // l'image est dessinée, à l'intérieur de la bordure.
        let display = self.proof.image_bounds.get().map_or_else(|| fit(size, self.proof.panel_width.get()), |b| (f32::from(b.size.width), f32::from(b.size.height)));
        if let Some(rect) = drag_rect(self.local(from), self.local(at), display, size) {
            let tool = self.proof.tool;
            self.proof_update(cx, move |p| {
                if tool == Tool::Mask {
                    p.add_mask(rect);
                } else {
                    p.add_zone(rect);
                }
            });
        }
        cx.notify();
    }

    /// La relecture, par-dessus la surface : image et marques, cible, erreurs, choix, fiche.
    pub(super) fn render_proof_review(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let proof = self.web_proof(cx)?.clone();
        if *proof.stage() != ProofStage::Review {
            return None;
        }
        let offer = self.offer(cx).unwrap_or(ProofOffer { capture: false, element: false, diagnostics: false });
        let support = proof_media_support_for(&self.task_id, cx);
        let image = self.proof_image(&proof, cx);
        let shot = proof.shot().cloned();
        let instruction = shot.as_ref().map(|_| self.instruction_field(&proof, window, cx));
        let panel_width = self.proof.panel_width.clone();

        // ---- en-tête ----
        let meta = shot.as_ref().map(|s| {
            tr_format!(
                "{}×{} CSS px at {} % · image {}×{} px",
                "{}×{} px CSS à {} % · image {}×{} px",
                s.viewport.width,
                s.viewport.height,
                s.viewport.scale_percent,
                s.frame.width,
                s.frame.height
            )
        });
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(said("preview-proof-title", tr_format!("Proof · {}", "Preuve · {}", proof.origin()), gpui_kit::Role::Heading).text_role(typography::SECTION_HEADER, cx).text_color(t.fg))
            .children(meta.map(|m| said("preview-proof-meta", m, gpui_kit::Role::Label).min_w_0().flex_1().truncate().text_color(t.fg_muted)))
            .child(icon_button("preview-proof-discard", Lucide::X, tr("Discard this proof", "Abandonner cette preuve").into(), cx).on_click(cx.listener(|this, _, _, cx| this.proof_discard(cx))));

        // ---- cible et décalage ----
        let target_text: String = match proof.target() {
            ProofTarget::Element(e) => tr_format!(
                "Element: {} · {}×{} at {}, {} (CSS px)",
                "Élément : {} · {}×{} en {}, {} (px CSS)",
                e.label(),
                e.rect.width,
                e.rect.height,
                e.rect.x,
                e.rect.y
            ),
            ProofTarget::None => tr("No element: capture only", "Aucun élément : capture seule").into(),
            ProofTarget::Inaccessible => tr("The selected element is not accessible. No target is kept.", "L’élément choisi n’est pas accessible. Aucune cible n’est gardée.").into(),
            ProofTarget::Drifted(cause) => tr_format!("{} No target is kept.", "{} Aucune cible n’est gardée.", cause.text()),
        };
        let issue = matches!(proof.target(), ProofTarget::Inaccessible | ProofTarget::Drifted(_));
        let drift = proof.drift();
        let can_repick = offer.element && self.snapshot(cx).is_some_and(|s| s.status == inser_core::backend::preview::PreviewStatus::Live);
        let alert = drift.map(|c| c.text().to_string()).or_else(|| issue.then(|| target_text.clone()));
        let alert_row = alert.map(|text| {
            div()
                .id("preview-proof-drift")
                .role(gpui_kit::Role::Alert)
                .aria_label(SharedString::from(text.clone()))
                .test_support()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .p(px(6.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.diag_warning)
                .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(13.0))))
                .child(div().min_w_0().flex_1().text_color(t.fg).child(text))
                .when(can_repick, |d| {
                    d.child(small_button("preview-proof-repick", Some(Lucide::Crosshair), tr("Select again", "Refaire la sélection").into(), true, cx).on_click(cx.listener(|this, _, _, cx| {
                        let id = this.id;
                        let result = this.store.update(cx, |p, cx| p.repick(id, cx));
                        this.proof.start = result.err();
                        cx.notify();
                    })))
                })
                .when(matches!(proof.target(), ProofTarget::Element(_)) || issue, |d| {
                    d.child(small_button("preview-proof-keep-capture", None, tr("Keep only the capture", "Garder uniquement la capture").into(), true, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.proof_update(cx, |p| p.keep_capture_only());
                    })))
                })
        });

        // ---- outils ----
        let tool = self.proof.tool;
        let has_element = matches!(proof.target(), ProofTarget::Element(_));
        let tools = div()
            .id("preview-proof-tools")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Marks on the image", "Marques sur l’image"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(check("preview-proof-tool-zone", tr("Drag: annotate a zone", "Glisser : annoter une zone").into(), tool == Tool::Zone, true, cx).on_click(cx.listener(|this, _, _, cx| {
                this.proof.tool = Tool::Zone;
                cx.notify();
            })))
            .child(check("preview-proof-tool-mask", tr("Drag: mask an area", "Glisser : masquer une zone").into(), tool == Tool::Mask, true, cx).on_click(cx.listener(|this, _, _, cx| {
                this.proof.tool = Tool::Mask;
                cx.notify();
            })))
            .when(has_element, |d| {
                let on = proof.element_zone();
                d.child(check("preview-proof-element-zone", tr("Outline the element", "Entourer l’élément").into(), on, true, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof_update(cx, move |p| p.set_element_zone(!on));
                })))
            })
            .child({
                let on = proof.project();
                check("preview-proof-project", tr("Send only around the zones", "Envoyer seulement autour des zones").into(), on, !proof.zones().is_empty(), cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof_update(cx, move |p| p.set_project(!on));
                }))
            })
            .child(icon_button("preview-proof-undo", Lucide::Undo2, tr("Undo the last mark", "Annuler la dernière marque").into(), cx).on_click(cx.listener(|this, _, _, cx| {
                this.proof_update(cx, |p| {
                    p.undo();
                });
            })));

        // ---- image ----
        let picture = image.map(|(image, size)| {
            // U79-A03 : l'image occupe exactement `w` × `h` à l'intérieur de la bordure d'1 px.
            let (w, h) = fit(size, panel_width.get() - 2.0);
            let k = w / size.0.max(1) as f32;
            let bounds = self.proof.image_bounds.clone();
            // U79-A03 : pendant un glissement, le pointeur est suivi dans toute la fenêtre, y
            // compris hors de l'image (sa position est bornée à l'image par `local`).
            let track = self.proof.drag.is_some().then(|| {
                cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if let Some((_, to)) = this.proof.drag.as_mut() {
                        *to = e.position;
                        cx.notify();
                    }
                })
            });
            let selection = self.proof.drag.map(|(from, to)| {
                let (a, b) = (self.local(from), self.local(to));
                (a.0.min(b.0).max(0.0), a.1.min(b.1).max(0.0), (a.0 - b.0).abs(), (a.1 - b.1).abs())
            });
            let crop = proof.crop();
            let open_frames = proof.open_frames(support);
            let (mask_button, view) = (self.proof.mask_button.clone(), cx.entity_id());
            let attach_focus = self.proof.attach_focus.get_or_insert_with(|| cx.focus_handle()).clone();
            while self.proof.mask_focus.len() < open_frames.len() {
                self.proof.mask_focus.push(cx.focus_handle());
            }
            let mask_focus = self.proof.mask_focus.clone();
            let marks = match proof.zones().len() + proof.all_masks().len() {
                0 => tr("no marks", "aucune marque").into(),
                1 => tr("1 mark", "1 marque").into(),
                n => tr_format!("{} marks", "{} marques", n),
            };
            let label = tr_format!(
                "Final proof image, {} × {} pixels, {}. Drag to annotate or mask.",
                "Image finale de la preuve, {} × {} pixels, {}. Glisse pour annoter ou masquer.",
                size.0,
                size.1,
                marks
            );
            div()
                .id("preview-proof-image")
                .role(gpui_kit::Role::Image)
                .aria_label(SharedString::from(label))
                .test_support()
                .relative()
                .flex_none()
                .w(px(w + 2.0))
                .h(px(h + 2.0))
                .border_1()
                .border_color(t.hairline)
                .cursor_crosshair()
                .child(
                    canvas(
                        move |b, _, _| bounds.set(Some(b)),
                        move |_, _, window, _| {
                            if let Some(track) = track {
                                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Bubble {
                                        track(e, window, cx);
                                    }
                                });
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(image)
                .when_some(crop, |d, c| {
                    d.child(
                        div()
                            .id("preview-proof-crop")
                            .absolute()
                            .left(px(c.x as f32 * k))
                            .top(px(c.y as f32 * k))
                            .w(px(c.width as f32 * k))
                            .h(px(c.height as f32 * k))
                            .border_1()
                            .border_color(t.fg_muted),
                    )
                })
                // U79-A02 : chaque cadre opaque situé que les masques ne couvrent pas encore, dans la
                // zone envoyée : c'est lui, entier, qu'un masque à la main doit couvrir.
                .children(open_frames.iter().enumerate().map(|(i, r)| {
                    div()
                        .id(SharedString::from(format!("preview-proof-opaque-{i}")))
                        .role(gpui_kit::Role::Group)
                        .aria_label(tr_format!("Embedded frame {} to mask", "Cadre intégré {} à masquer", i + 1))
                        .test_support()
                        .absolute()
                        .left(px(r.x as f32 * k))
                        .top(px(r.y as f32 * k))
                        .w(px(r.width as f32 * k))
                        .h(px(r.height as f32 * k))
                        .border_2()
                        .border_color(t.diag_warning)
                }))
                // U79-B01 : « Masquer » pose exactement le rectangle ouvert, en pixels de l'image,
                // quelle que soit la réduction à l'écran. U79-B02 : ancré au coin du cadre qui
                // laisse le plus de place dans l'image (un cadre réduit à une bande au bord droit
                // ou inférieur garde son bouton entier dans l'image) ; nom accessible propre à
                // chaque cadre, libellé visible court ; atteint par Tab, activé par Entrée ou Espace.
                // U79-B03 : position bornée par la largeur réelle du bouton (mesurée au rendu,
                // nouveau rendu si elle change) et par les dimensions de l'image.
                .children(open_frames.iter().enumerate().map(|(i, r)| {
                    let rect = *r;
                    let (x0, y0, x1, y1) = (r.x as f32 * k, r.y as f32 * k, (r.x + r.width) as f32 * k, (r.y + r.height) as f32 * k);
                    let button = small_button(&format!("preview-proof-mask-frame-{i}"), Some(Lucide::EyeOff), tr("Mask", "Masquer").into(), true, cx)
                        .accessibility_label(SharedString::from(tr_format!("Mask frame {}", "Masquer le cadre {}", i + 1)))
                        .bg(t.raised)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .track_focus(&mask_focus[i])
                        .on_click({
                            // U23-A01, U23-A02 : le bouton disparaît avec son cadre. Le focus va au
                            // bouton restant qui prend sa place, sinon au précédent (les poignées
                            // suivent les positions) ; après le dernier, à « Ajouter au brouillon ».
                            // Toujours dans la relecture. U23-A03 : les boutons restants sont
                            // comptés après l'ajout, car le masque peut couvrir d'autres cadres.
                            let (mask_focus, attach_focus) = (mask_focus.clone(), attach_focus.clone());
                            cx.listener(move |this, _, window, cx| {
                                let mut left = 0;
                                this.proof_update(cx, |p| {
                                    p.add_mask(rect);
                                    left = p.open_frames(support).len();
                                });
                                let next = match left.checked_sub(1) {
                                    Some(last) => mask_focus.get(i.min(last)).unwrap_or(&attach_focus),
                                    None => &attach_focus,
                                };
                                window.focus(next, cx);
                            })
                        });
                    let measured = mask_button.clone();
                    let (left, top) = mask_button_origin((x0, y0, x1, y1), (w, h), mask_button.get().unwrap_or(MASK_BUTTON_GUESS));
                    div().absolute().left(px(left)).top(px(top)).child(button).child(
                        canvas(
                            move |b, _, cx| {
                                let size = (f32::from(b.size.width), f32::from(b.size.height));
                                if measured.get() != Some(size) {
                                    measured.set(Some(size));
                                    cx.notify(view);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                }))
                .when_some(selection, |d, (x, y, sw, sh)| {
                    let color = if tool == Tool::Mask { t.term.black } else { t.diag_error };
                    d.child(div().absolute().left(px(x)).top(px(y)).w(px(sw)).h(px(sh)).border_1().border_color(color))
                })
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.proof.drag = Some((e.position, e.position));
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.end_drag(e.position, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.end_drag(e.position, cx)))
                .into_any_element()
        });
        // U79-B03 : marques retirées ou image de la prise refusée, jamais en silence.
        let image_note = proof.note().map(|n| said("preview-proof-image-note", n.text(), gpui_kit::Role::Alert).text_color(t.diag_warning).into_any_element());
        let no_capture = shot.is_none().then(|| {
            said("preview-proof-no-capture", tr("No capture for this proof. Select again or capture the view.", "Aucune capture pour cette preuve. Refais la sélection ou capture la vue."), gpui_kit::Role::Alert)
                .text_color(t.diag_warning)
                .into_any_element()
        });

        // ---- champs de saisie (US79) ----
        // U79-A02 : seules les pièces qui partiraient réellement comptent (une prise refusée par
        // la destination est décochée et désactivée : elle ne bloque ni n'alerte).
        let fields = proof.fields();
        let sent = proof.sent(support);
        let blocked = proof.field_block(support);
        let sent_gap = fields.image_gap.filter(|_| sent.image).or(fields.clip_gap.filter(|_| sent.clip));
        let capturing = proof.capturing();
        let fields_row = shot.as_ref().map(|_| {
            let (text, role, color): (String, gpui_kit::Role, _) = match (blocked, sent_gap.or(fields.image_gap).or(fields.clip_gap)) {
                // U79-B01 : la capture vérifiée n'est pas encore revenue.
                (Some(FieldBlock { gap: CoverageGap::Capturing, .. }), _) => (
                    tr("Checking the capture and its input fields…", "Vérification de la capture et de ses champs de saisie…").into(),
                    gpui_kit::Role::Status,
                    t.fg_muted,
                ),
                (Some(FieldBlock { gap, maskable: true }), _) => (
                    tr_format!(
                        "{} Adding the image or the recording is blocked until you mask the whole outlined frame in the sent area, or remove them.",
                        "{} L’ajout de l’image ou de l’enregistrement est bloqué jusqu’à ce que tu masques tout le cadre entouré dans la zone envoyée, ou que tu les retires.",
                        gap.text()
                    ),
                    gpui_kit::Role::Alert,
                    t.diag_warning,
                ),
                (Some(FieldBlock { gap, .. }), _) => (
                    tr_format!(
                        "{} Adding the image or the recording is blocked: a mask can’t make up for it. Remove them or capture again.",
                        "{} L’ajout de l’image ou de l’enregistrement est bloqué : un masque n’y supplée pas. Retire-les ou refais la capture.",
                        gap.text()
                    ),
                    gpui_kit::Role::Alert,
                    t.diag_warning,
                ),
                (None, Some(gap)) if sent_gap.is_some() => (
                    tr_format!("{} It is masked or outside the sent area.", "{} Il est masqué ou hors de la zone envoyée.", gap.text()),
                    gpui_kit::Role::Status,
                    t.fg_muted,
                ),
                (None, Some(gap)) => (
                    tr_format!("{} The pieces concerned are not sent.", "{} Les pièces concernées ne partent pas.", gap.text()),
                    gpui_kit::Role::Status,
                    t.fg_muted,
                ),
                // U79-A03 (revue RU79-R02, constat 3) : des zones, pas des champs (un champ défilé
                // entre l'image et son relevé est masqué à ses deux positions).
                (None, None) if fields.masked == 1 => {
                    (tr("1 area is masked automatically on the image.", "1 zone est masquée d’office sur l’image.").into(), gpui_kit::Role::Status, t.fg_muted)
                }
                (None, None) if fields.masked > 1 => (
                    tr_format!("{} areas are masked automatically on the image.", "{} zones sont masquées d’office sur l’image.", fields.masked),
                    gpui_kit::Role::Status,
                    t.fg_muted,
                ),
                (None, None) => (tr("No input field found on the image.", "Aucun champ de saisie trouvé sur l’image.").into(), gpui_kit::Role::Status, t.fg_faint),
            };
            said("preview-proof-fields", text, role).text_color(color).into_any_element()
        });
        // U79-B01 : une image retenue sans remède par un masque peut être capturée à nouveau.
        let recapture = (shot.is_some() && !capturing && matches!(blocked, Some(FieldBlock { maskable: false, .. }))).then(|| {
            small_button("preview-proof-recapture", Some(Lucide::Camera), tr("Capture again", "Refaire la capture").into(), true, cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.proof.notice = None;
                    this.proof_request_still(cx);
                    cx.notify();
                }))
                .into_any_element()
        });

        // ---- prise animée ----
        let clip_block = proof.clip().map(|clip| {
            let end = clip.end();
            let complete = clip.complete();
            let frames = clip.frames().len();
            let status = tr_format!(
                "{} {} s · {} frames",
                "{} {} s · {} images",
                end.map_or("", ClipEnd::text),
                (clip.duration_ms() + 999) / 1000,
                frames
            );
            let at = proof.clip_frame();
            // U23-A01 : « Image 2 sur 6 » seulement quand l'image fixe en est une ; une capture
            // (avant tout choix, ou refaite) le dit.
            let shown_frame = match proof.shown_clip_frame() {
                Some(at) => tr_format!("Frame {} of {}", "Image {} sur {}", at + 1, frames),
                None => tr_format!("Capture · {} frames", "Capture · {} images", frames),
            };
            div()
                .id("preview-proof-clip")
                .role(gpui_kit::Role::Group)
                .aria_label(tr("Recording", "Enregistrement"))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    said("preview-proof-clip-status", status, if complete { gpui_kit::Role::Status } else { gpui_kit::Role::Alert })
                        .min_w_0()
                        .flex_1()
                        .text_color(if complete { t.fg_muted } else { t.diag_warning }),
                )
                .child(icon_button("preview-proof-clip-prev", Lucide::ChevronLeft, tr("Previous frame", "Image précédente").into(), cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof_update(cx, move |p| {
                        p.use_clip_frame(at.saturating_sub(1));
                    });
                })))
                .child(said("preview-proof-clip-frame", shown_frame, gpui_kit::Role::Status).tabular_nums())
                .child(icon_button("preview-proof-clip-next", Lucide::ChevronRight, tr("Next frame", "Image suivante").into(), cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof_update(cx, move |p| {
                        p.use_clip_frame(at + 1);
                    });
                })))
        });

        // ---- erreurs ----
        let available = proof.available().to_vec();
        let diagnostics = if !offer.diagnostics {
            Some(said("preview-proof-diag-unavailable", tr("Console and network errors aren’t available with this engine.", "Les erreurs de console et de réseau ne sont pas disponibles avec ce moteur."), gpui_kit::Role::Label).text_color(t.fg_faint).into_any_element())
        } else if available.is_empty() {
            Some(said("preview-proof-diag-none", tr("No console or network error on this page.", "Aucune erreur de console ou de réseau sur cette page."), gpui_kit::Role::Label).text_color(t.fg_faint).into_any_element())
        } else {
            Some(
                div()
                    .id("preview-proof-diagnostics")
                    .role(gpui_kit::Role::Group)
                    .aria_label(tr("Errors to include", "Erreurs à joindre"))
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(said("preview-proof-diag-title", tr("Errors to include", "Erreurs à joindre"), gpui_kit::Role::Heading).text_role(typography::SECTION_HEADER, cx).text_color(t.fg))
                    .children(available.iter().enumerate().map(|(i, d)| {
                        let (id, on) = (d.id, proof.chosen().contains(&d.id));
                        check(&format!("preview-proof-diag-{i}"), d.line().into(), on, true, cx)
                            .font_family(inser_ui::appearance::FONT_MONO)
                            // La case s'aligne sur le titre et la note, pas sur son retrait.
                            .ml(px(-4.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.proof_update(cx, move |p| {
                                    p.toggle_diagnostic(id);
                                });
                            }))
                    }))
                    .child(said("preview-proof-diag-note", tr("Never sent: request headers, cookies, request bodies.", "Jamais envoyés : en-têtes, cookies, corps de requête."), gpui_kit::Role::Label).text_color(t.fg_faint))
                    .into_any_element(),
            )
        };

        // ---- ce qui part ----
        let send = proof.send();
        let clip_state = proof.clip().map(|c| (c.complete(), c.end()));
        let clip_ok = matches!(clip_state, Some((true, _))) && support.clip && proof.clip_verified();
        let clip_note = match clip_state {
            Some((false, end)) => Some(tr_format!("{} It can be viewed, not added.", "{} Elle se regarde, elle ne s’ajoute pas.", end.map_or("", ClipEnd::text))),
            Some((true, _)) if !support.clip => Some(
                tr("This agent doesn’t accept recordings. Their images can be viewed, not added: only a checked capture is sent.", "Cet agent n’accepte pas les enregistrements. Leurs images se regardent, elles ne s’ajoutent pas : seule une capture vérifiée part.").into(),
            ),
            Some((true, _)) if !proof.clip_verified() => Some(
                tr("This recording can be reviewed here. Only verified captures may be attached.", "Tu peux relire cet enregistrement ici. Seules les captures vérifiées peuvent être jointes.").into(),
            ),
            Some((true, _)) => Some(
                tr("Animated PNG file. Some tools only show its first frame.", "Fichier PNG animé. Certains outils n’affichent que la première image.").into(),
            ),
            None => None,
        };
        let choice = div()
            .id("preview-proof-send")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("What goes to the draft", "Ce qui part dans le brouillon"))
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(div().text_role(typography::SECTION_HEADER, cx).text_color(t.fg).mr(px(4.0)).child(tr("To the draft:", "Dans le brouillon :")))
            .child(check("preview-proof-send-sheet", tr("Sheet", "Fiche").into(), send.sheet, true, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.proof_update(cx, move |p| p.set_send(SendChoice { sheet: !send.sheet, ..send }));
            })))
            .child(check("preview-proof-send-image", tr("Image", "Image").into(), send.image, shot.is_some(), cx).on_click(cx.listener(move |this, _, _, cx| {
                this.proof_update(cx, move |p| p.set_send(SendChoice { image: !send.image, ..send }));
            })))
            .when(clip_state.is_some(), |d| {
                d.child(check("preview-proof-send-clip", tr("Recording", "Enregistrement").into(), send.clip && clip_ok, clip_ok, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.proof_update(cx, move |p| p.set_send(SendChoice { clip: !send.clip, ..send }));
                })))
            })
            .when_some(clip_note, |d, note| d.child(said("preview-proof-clip-note", note, gpui_kit::Role::Label).w_full().text_color(t.fg_muted)));

        // ---- fiche exacte ----
        let version = next_proof_version(draft_file_names(&self.task_id, cx).iter().map(String::as_str));
        let issue = proof.instruction_refusal();
        let sheet = proof.sheet().filter(|_| send.sheet && issue.is_none()).map(|s| sheet_text(&s, version).0).map(|text| {
            div()
                .id("preview-proof-sheet")
                .role(gpui_kit::Role::Group)
                .aria_label(tr("Exact sheet to send", "Fiche exacte envoyée"))
                .test_support()
                .max_h(px(150.0))
                .overflow_y_scroll()
                .rounded(px(6.0))
                .bg(t.fills().field)
                .px(px(8.0))
                .py(px(6.0))
                .font_family(inser_ui::appearance::FONT_MONO)
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg)
                .children(text.lines().map(|line| div().min_h(px(14.0)).child(line.to_string())).collect::<Vec<_>>())
        });

        // ---- motif, destination, actions ----
        let confirm = proof.needs_confirmation() || self.proof.notice == Some(ProofRefusal::DestinationChanged);
        let notice = issue.as_ref().or(self.proof.notice.as_ref()).map(|r| said("preview-proof-notice", r.message(), gpui_kit::Role::Alert).text_color(t.diag_warning));
        let footer = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .when(confirm, |d| {
                d.child(small_button("preview-proof-confirm", None, tr("Add to this session’s current draft", "Ajouter au brouillon actuel de la session").into(), true, cx).on_click(cx.listener(|this, _, _, cx| {
                    let current = draft_destination(&this.task_id, cx);
                    this.proof_update(cx, move |p| p.confirm_destination(current));
                })))
            })
            .child(small_button("preview-proof-cancel", None, tr("Cancel", "Annuler").into(), true, cx).on_click(cx.listener(|this, _, _, cx| this.proof_discard(cx))))
            .child(
                small_button(
                    "preview-proof-attach",
                    Some(Lucide::Paperclip),
                    if self.proof.attaching { tr("Adding…", "Ajout…").into() } else { tr("Add to draft", "Ajouter au brouillon").into() },
                    // U79-B01 : rien ne s'ajoute avant la réponse de la capture vérifiée.
                    !self.proof.attaching && !capturing && issue.is_none(),
                    cx,
                )
                .track_focus(self.proof.attach_focus.get_or_insert_with(|| cx.focus_handle()))
                .on_click(cx.listener(|this, _, _, cx| this.proof_attach(cx))),
            );

        Some(
            div()
                .id("preview-proof-layer")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .bg(t.raised)
                // Clics et molette restent dans la relecture : la page dessous ne les reçoit pas.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("preview-proof-review")
                        .role(gpui_kit::Role::Dialog)
                        .aria_label(tr("Proof for the draft", "Preuve pour le brouillon"))
                        .test_support()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .text_role(typography::CAPTION, cx)
                        .text_color(t.fg)
                        // En-tête et actions restent visibles, seul le contenu défile.
                        .child(div().flex_none().px(px(10.0)).pt(px(8.0)).pb(px(6.0)).border_b_1().border_color(t.divider).child(header))
                        .child(
                            div()
                                .id("preview-proof-body")
                                .relative()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_h_0()
                                .gap(px(8.0))
                                .p(px(10.0))
                                .overflow_y_scroll()
                                .child(canvas(move |b, _, _| panel_width.set(f32::from(b.size.width) - 24.0), |_, _, _, _| {}).absolute().inset_0())
                                .children(alert_row)
                                .child(said("preview-proof-target", target_text, gpui_kit::Role::Label).text_color(t.fg_muted))
                                .when(shot.is_some(), |d| d.child(tools))
                                .children(picture)
                                .children(no_capture)
                                .children(clip_block)
                                .children(image_note)
                                .children(diagnostics)
                                .children(instruction)
                                // US79 : juste avant le choix des pièces, qu'elle peut bloquer.
                                .children(fields_row)
                                .children(recapture.map(|b| div().flex().child(b)))
                                .child(choice)
                                .children(sheet),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .border_t_1()
                                .border_color(t.divider)
                                .children(notice)
                                .child(footer),
                        ),
                )
                .into_any_element(),
        )
    }

    fn instruction_field(&mut self, proof: &WebProof, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.proof.sync_instruction(Some(proof));
        let editor = self.proof.instruction.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                let mut field = TextareaState::new(window, cx).auto_grow(1, 3).submit_on_enter(false)
                    .placeholder(tr("Describe the change… (optional)", "Décris la modification… (facultatif)"));
                if !proof.instruction().is_empty() {
                    field.set_value(proof.instruction().to_owned(), window, cx);
                }
                field
            });
            let changed = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) || this.proof.attaching {
                    return;
                }
                let Some(editor) = this.proof.instruction.as_mut().filter(|e| e.input == input) else { return };
                let text = input.read(cx).value();
                this.store.update(cx, |tabs, cx| tabs.update_proof(this.id, |proof| {
                    if proof.instruction_revision() == editor.revision && *proof.stage() == ProofStage::Review {
                        proof.set_instruction(&text);
                        editor.revision = proof.instruction_revision();
                    }
                }, cx));
                this.proof.notice = None;
                cx.notify();
            });
            InstructionEditor { revision: proof.instruction_revision(), input, _changed: changed }
        });
        div()
            .id("preview-proof-instruction")
            .test_support()
            .flex_none()
            .min_w_0()
            .child(Textarea::new(&editor.input)
                .small()
                .aria_label(tr("Instruction for the proof sheet (optional)", "Consigne pour la fiche de preuve (facultative)"))
                .accessibility_id("preview-proof-instruction")
                .disabled(self.proof.attaching))
    }
}

#[cfg(test)]
mod tests;
