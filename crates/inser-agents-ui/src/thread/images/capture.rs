//! Capturer une fenêtre d'application native (US25, T125) : le dialogue de la prise.
//!
//! Le geste de l'utilisateur ([`WindowCapture::start`]) ouvre le sélecteur du système ; la
//! fenêtre choisie n'est capturée qu'à la confirmation. L'aperçu montre exactement l'image qui
//! sera jointe : recadrage et masques (glisser sur l'aperçu) sont déjà appliqués à ses pixels.
//! La destination (le fil) est rappelée ; si le fil change, elle doit être reconfirmée. Un
//! échec propose l'ajout manuel d'image ([`WindowCaptureManualAdd`]). L'ajout émet
//! [`WindowCaptureAttached`] : le compositeur joint ce seul fichier au brouillon désigné.
//!
//! Le sélecteur ([`set_window_picker`]) est fourni par l'application : celui du système, ou la
//! doublure synthétique en mode `automation` avec harness simulé. Sans lui, la capture est
//! indisponible et seul l'ajout manuel est proposé.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Global, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, anchored, canvas, deferred, div, point, px,
};
use inser_agents::compose::drafts::DraftFile;
use inser_agents::thread::images::capture::{CaptureFlow, Destination, PixelRect, Stage, encode_png};
use inser_core::backend::window_capture::{CaptureError, UserGesture, WindowPicker, capture_selected};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt as _;

use crate::theme::alpha;
use crate::widgets::painted::Still;
use crate::widgets::settings_ui::{Button, Tone};

/// Aperçu au plus de cette taille, en px de l'interface.
const PREVIEW_MAX: (f32, f32) = (560.0, 360.0);
/// Un glissement plus court est un clic : rien n'est recadré ni masqué.
const MIN_DRAG: f32 = 3.0;

struct PickerGlobal(Arc<dyn WindowPicker>);
impl Global for PickerGlobal {}

/// Installe (ou retire) le sélecteur de fenêtre de l'application.
pub fn set_window_picker(picker: Option<Arc<dyn WindowPicker>>, cx: &mut App) {
    match picker {
        Some(picker) => cx.set_global(PickerGlobal(picker)),
        None if cx.has_global::<PickerGlobal>() => drop(cx.remove_global::<PickerGlobal>()),
        None => {}
    }
}

/// Vrai si un sélecteur de fenêtre est installé.
pub fn window_capture_available(cx: &App) -> bool {
    cx.has_global::<PickerGlobal>()
}

/// L'image finale, confirmée pour le brouillon de `destination`.
pub struct WindowCaptureAttached {
    pub destination: Destination,
    pub file: DraftFile,
    /// Le numéro de la prise, croissant : un même numéro reçu deux fois est un doublon.
    pub take: u64,
}

/// L'utilisateur préfère ajouter une image du disque au fil `destination`.
pub struct WindowCaptureManualAdd {
    pub destination: Destination,
}

/// Ce que fait un glissement sur l'aperçu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Crop,
    Mask,
}

/// La taille d'affichage d'une image de `size` pixels dans l'aperçu.
pub fn display_size(size: (u32, u32)) -> (f32, f32) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (PREVIEW_MAX.0 / w).min(PREVIEW_MAX.1 / h);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// Le rectangle glissé de `from` à `to` (px de l'aperçu affiché en `display`), en pixels de
/// l'original : l'aperçu montre l'image recadrée de `size` pixels, à partir de `offset`.
pub fn drag_rect(from: (f32, f32), to: (f32, f32), display: (f32, f32), size: (u32, u32), offset: (u32, u32)) -> Option<PixelRect> {
    let (x0, x1) = (from.0.min(to.0), from.0.max(to.0));
    let (y0, y1) = (from.1.min(to.1), from.1.max(to.1));
    if x1 - x0 < MIN_DRAG || y1 - y0 < MIN_DRAG || display.0 <= 0.0 {
        return None;
    }
    let r = PixelRect::from_points(x0, y0, x1 - x0, y1 - y0, size.0 as f32 / display.0, size)?;
    Some(PixelRect { x: r.x + offset.0, y: r.y + offset.1, ..r })
}

/// Une ligne de texte annoncée telle quelle aux lecteurs d'écran.
fn said(id: &'static str, text: impl Into<SharedString>, color: gpui_kit::Rgba) -> impl IntoElement {
    let text: SharedString = text.into();
    div().id(id).role(gpui_kit::Role::Label).aria_label(text.clone()).min_w_0().text_color(color).child(text).test_support()
}

/// Le dialogue de la prise d'une fenêtre, pour un compositeur.
pub struct WindowCapture {
    flow: Option<CaptureFlow>,
    picker: Option<Arc<dyn WindowPicker>>,
    /// Le nom du fil de destination.
    label: SharedString,
    /// Le fil montré par le compositeur, son nom, et les tailles des pièces déjà jointes.
    current: Option<(Destination, SharedString, Vec<u64>)>,
    tool: Tool,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// L'image finale, et sa taille en pixels.
    shown: Option<(Entity<Still>, (u32, u32))>,
    notice: Option<SharedString>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    focus_pending: bool,
    /// Une réponse du sélecteur ou de la capture ne vaut que pour la prise qui l'a demandée.
    generation: u64,
}

impl EventEmitter<WindowCaptureAttached> for WindowCapture {}
impl EventEmitter<WindowCaptureManualAdd> for WindowCapture {}

impl WindowCapture {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            flow: None,
            picker: None,
            label: SharedString::default(),
            current: None,
            tool: Tool::Crop,
            drag: None,
            shown: None,
            notice: None,
            bounds: Rc::default(),
            focus: cx.focus_handle(),
            focus_pending: false,
            generation: 0,
        }
    }

    pub fn stage(&self) -> Option<&Stage> {
        self.flow.as_ref().map(CaptureFlow::stage)
    }

    pub fn flow(&self) -> Option<&CaptureFlow> {
        self.flow.as_ref()
    }

    /// Une prise est montrée (sélection, capture, aperçu ou échec).
    pub fn is_open(&self) -> bool {
        self.flow.as_ref().is_some_and(|f| !matches!(f.stage(), Stage::Attached | Stage::Closed))
    }

    /// Le geste de l'utilisateur dans le compositeur du fil `destination` (nommé `label`).
    pub fn start(&mut self, destination: Destination, label: impl Into<SharedString>, gesture: UserGesture, cx: &mut Context<Self>) {
        if self.flow.as_ref().is_some_and(|f| !matches!(f.stage(), Stage::Failed(_) | Stage::Attached | Stage::Closed)) {
            return;
        }
        self.dismiss(cx);
        let label = label.into();
        let sizes = self.current.as_ref().filter(|c| c.0 == destination).map(|c| c.2.clone()).unwrap_or_default();
        self.current = Some((destination.clone(), label.clone(), sizes));
        self.label = label;
        self.tool = Tool::Crop;
        self.focus_pending = true;
        let mut flow = CaptureFlow::start(destination, &gesture);
        self.picker = cx.try_global::<PickerGlobal>().map(|p| p.0.clone());
        let Some(picker) = self.picker.clone() else {
            flow.picked(Err(CaptureError::Unavailable));
            self.flow = Some(flow);
            cx.notify();
            return;
        };
        self.flow = Some(flow);
        self.generation += 1;
        let generation = self.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let picked = picker.pick(gesture).await;
            let mut late = picked.as_ref().ok().cloned();
            let _ = this.update(cx, |this, cx| {
                // Fermé (ou relancé) pendant la sélection : elle est seulement libérée.
                if let Some(flow) = this.flow.as_mut().filter(|_| this.generation == generation) {
                    flow.picked(picked);
                    this.focus_pending = true;
                    late = None;
                }
                this.release();
                cx.notify();
            });
            // Vue fermée, prise abandonnée ou relancée : la sélection n'est gardée par personne.
            if let Some(selection) = late {
                picker.release(&selection);
            }
        })
        .detach();
    }

    /// Le fil montré change (ou ses pièces) : la destination devra être reconfirmée.
    pub fn set_current(&mut self, destination: Destination, label: impl Into<SharedString>, attached: Vec<u64>, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow.as_mut() {
            flow.session_changed(&destination);
        }
        self.current = Some((destination, label.into(), attached));
        cx.notify();
    }

    /// Capture maintenant la fenêtre choisie, et elle seule.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let (Some(flow), Some(picker)) = (self.flow.as_mut(), self.picker.clone()) else { return };
        let Some(selection) = flow.confirm_capture() else { return };
        // Le bouton qui possédait le focus disparaît pendant la prise.
        self.focus_pending = true;
        let generation = self.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let frame = capture_selected(picker.as_ref(), &selection).await;
            // Vue disparue entre-temps (fil ou fenêtre quittés) : `Drop` a libéré la sélection,
            // le cadre est lâché, donc effacé.
            let _ = this.update(cx, |this, cx| {
                // Un cadre arrivé après fermeture est lâché (donc effacé) sans aperçu ; la
                // fermeture a déjà libéré la sélection.
                if let Some(flow) = this.flow.as_mut().filter(|_| this.generation == generation) {
                    flow.captured(frame);
                    this.focus_pending = true;
                }
                this.release();
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        cx.notify();
    }

    /// Un rectangle en pixels de l'original : recadrer ou masquer, selon l'outil.
    pub fn apply(&mut self, rect: PixelRect, cx: &mut Context<Self>) {
        let Some(flow) = self.flow.as_mut() else { return };
        let done = match self.tool {
            Tool::Crop => flow.set_crop(Some(rect)),
            Tool::Mask => flow.add_mask(rect),
        };
        if done {
            self.refresh(cx);
            cx.notify();
        }
    }

    pub fn undo_mask(&mut self, cx: &mut Context<Self>) {
        if self.flow.as_mut().is_some_and(CaptureFlow::undo_mask) {
            self.refresh(cx);
            cx.notify();
        }
    }

    pub fn reset_crop(&mut self, cx: &mut Context<Self>) {
        if self.flow.as_mut().is_some_and(|f| f.set_crop(None)) {
            self.refresh(cx);
            cx.notify();
        }
    }

    /// Ajoute plutôt au fil montré maintenant.
    pub fn use_current_thread(&mut self, cx: &mut Context<Self>) {
        let (Some(flow), Some((destination, label, _))) = (self.flow.as_mut(), self.current.clone()) else { return };
        flow.confirm_destination(destination);
        self.label = label;
        self.notice = None;
        cx.notify();
    }

    /// Joint l'image finale au fil confirmé ; refusé si le fil a changé depuis.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        let (Some(flow), Some((destination, _, attached))) = (self.flow.as_mut(), self.current.as_ref()) else { return };
        match flow.attach(destination, attached) {
            Ok(added) => {
                cx.emit(WindowCaptureAttached { destination: added.destination, file: added.file, take: self.generation });
                self.dismiss(cx);
            }
            Err(refusal) => {
                self.notice = Some(refusal.message().into());
                cx.notify();
            }
        }
    }

    /// Ferme sans joindre : l'original est effacé, la sélection libérée.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow.as_mut() {
            flow.close();
        }
        self.release();
        self.flow = None;
        self.shown = None;
        self.notice = None;
        self.drag = None;
        cx.notify();
    }

    /// Ferme et demande l'ajout manuel d'image pour le même fil.
    pub fn manual_add(&mut self, cx: &mut Context<Self>) {
        let Some(destination) = self.flow.as_ref().map(|f| f.destination().clone()) else { return };
        self.dismiss(cx);
        cx.emit(WindowCaptureManualAdd { destination });
    }

    fn release(&mut self) {
        if let (Some(flow), Some(picker)) = (self.flow.as_mut(), self.picker.as_ref())
            && let Some(selection) = flow.take_release()
        {
            picker.release(&selection);
        }
    }

    fn refresh(&mut self, cx: &mut App) {
        self.shown = self.flow.as_ref().and_then(CaptureFlow::preview).map(|image| {
            let size = (image.width(), image.height());
            (Still::capture(move || Ok(encode_png(&image)), cx), size)
        });
    }

    fn local(&self, at: Point<Pixels>) -> (f32, f32) {
        let origin = self.bounds.get().origin;
        (f32::from(at.x - origin.x), f32::from(at.y - origin.y))
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let (Some((from, to)), Some((_, size))) = (self.drag.take(), self.shown.as_ref()) else { return };
        let offset = self.flow.as_ref().and_then(CaptureFlow::crop).map_or((0, 0), |c| (c.x, c.y));
        if let Some(rect) = drag_rect(self.local(from), self.local(to), display_size(*size), *size, offset) {
            self.apply(rect, cx);
        }
        cx.notify();
    }

    fn preview_area(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let t = *cx.tokens();
        let Some((image, size)) = self.shown.clone() else { return div().into_any_element() };
        let (w, h) = display_size(size);
        let bounds = self.bounds.clone();
        let selection = self.drag.map(|(from, to)| {
            let (a, b) = (self.local(from), self.local(to));
            (a.0.min(b.0).max(0.0), a.1.min(b.1).max(0.0), (a.0 - b.0).abs(), (a.1 - b.1).abs())
        });
        let label: SharedString = tr_format!(
            "Preview of the image to add, {} × {} pixels. Drag to crop or mask.",
            "Aperçu de l’image à ajouter, {} × {} pixels. Glisse pour recadrer ou masquer.",
            size.0,
            size.1
        )
        .into();
        div()
            .id("window-capture-preview")
            .role(gpui_kit::Role::Image)
            .aria_label(label)
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .border_1()
            .border_color(t.hairline)
            .cursor_crosshair()
            .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
            .child(image)
            .when_some(selection, |d, (x, y, sw, sh)| {
                let color = if self.tool == Tool::Mask { t.fg } else { t.accent };
                d.child(div().absolute().left(px(x)).top(px(y)).w(px(sw)).h(px(sh)).border_1().border_color(color).bg(alpha(color, 0.2)))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                this.drag = Some((e.position, e.position));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((_, to)) = this.drag.as_mut() {
                    *to = e.position;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)))
            .test_support()
            .into_any_element()
    }
}

/// Le compositeur quitté (fil changé, volet fermé, session détachée dans une autre fenêtre) :
/// l'original est effacé et la sélection système libérée, rien n'est joint.
impl Drop for WindowCapture {
    fn drop(&mut self) {
        if let Some(flow) = self.flow.as_mut() {
            flow.close();
        }
        self.release();
    }
}

impl Render for WindowCapture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.flow.as_ref().map(|f| (f.stage().clone(), f.needs_confirmation(), !f.masks().is_empty(), f.crop().is_some()));
        let Some((stage, needs_confirmation, has_masks, cropped)) = state else { return div().into_any_element() };
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let preview = (stage == Stage::Preview).then(|| self.preview_area(cx));
        let t = *cx.tokens();
        let title: &str = match &stage {
            Stage::Preview => tr("Review the image", "Vérifier l’image"),
            Stage::Failed(_) => tr("Window not captured", "Fenêtre non capturée"),
            _ => tr("Capture a window", "Capturer une fenêtre"),
        };
        let destination = tr_format!("Will be added to {}", "Destination · {}", self.label);
        let text = |s: SharedString| div().text_role(typography::DIALOG_DESCRIPTION, cx).text_color(t.fg_soft).child(s);
        let mut body = div().id("window-capture-body").flex().flex_col().gap(px(10.0)).px(px(16.0)).py(px(12.0));
        let mut notes = div().flex().flex_none().flex_col().gap(px(6.0)).px(px(16.0)).pb(px(8.0)).text_role(typography::DIALOG_DESCRIPTION, cx);
        let mut buttons = div().flex_none().flex().items_center().justify_end().gap(px(8.0)).border_t_1().border_color(t.hairline).px(px(16.0)).py(px(10.0));
        let cancel = Button::new("window-capture-cancel").label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)));
        match &stage {
            Stage::Picking => {
                body = body.child(text(
                    tr("Choose a window in the system picker. Only that window will be captured.", "Choisis une fenêtre dans le sélecteur du système. Seule cette fenêtre sera capturée.").into(),
                ));
                buttons = buttons.child(cancel);
            }
            Stage::Selected(selection) => {
                let name: SharedString = if selection.title.trim().is_empty() {
                    tr("The chosen window", "La fenêtre choisie").into()
                } else {
                    tr_format!("Window “{}”", "Fenêtre « {} »", selection.title).into()
                };
                body = body.child(said("window-capture-target", name, t.fg)).child(text(destination.clone().into())).child(text(
                    tr("Nothing is captured until you confirm.", "Rien n’est capturé avant ta confirmation.").into(),
                ));
                buttons = buttons.child(cancel).child(
                    Button::new("window-capture-confirm").tone(Tone::Raised).label(tr("Capture this window", "Capturer cette fenêtre")).on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                );
            }
            Stage::Capturing => {
                body = body.child(text(tr("Capturing the chosen window…", "Capture de la fenêtre choisie…").into()));
                buttons = buttons.child(cancel);
            }
            Stage::Preview => {
                let tool = |id: &'static str, label: &'static str, which: Tool| {
                    let on = self.tool == which;
                    Button::new(id)
                        .tone(if on { Tone::Raised } else { Tone::Ghost })
                        .label(label)
                        .name(if on { tr_format!("{label}, selected", "{label}, choisi") } else { label.to_string() })
                        .on_click(cx.listener(move |this, _, _, cx| this.set_tool(which, cx)))
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(tool("window-capture-tool-crop", tr("Crop", "Recadrer"), Tool::Crop))
                            .child(tool("window-capture-tool-mask", tr("Mask", "Masquer"), Tool::Mask))
                            .child(Button::new("window-capture-undo-mask").tone(Tone::Ghost).label(tr("Undo mask", "Annuler le masque")).disabled(!has_masks).on_click(cx.listener(|this, _, _, cx| this.undo_mask(cx))))
                            .child(Button::new("window-capture-reset-crop").tone(Tone::Ghost).label(tr("Whole window", "Fenêtre entière")).disabled(!cropped).on_click(cx.listener(|this, _, _, cx| this.reset_crop(cx)))),
                    )
                    .children(preview)
                    .child(text(tr("Masked areas are replaced in the image itself. The original isn’t kept.", "Les zones masquées sont remplacées dans l’image même. L’original n’est pas gardé.").into()));
                // Hors du défilement : la destination reste visible à côté de l'ajout.
                notes = notes.child(said("window-capture-destination", destination, t.fg));
                if needs_confirmation {
                    let current = self.current.as_ref().map(|c| c.1.clone()).unwrap_or_default();
                    let warning: SharedString = tr_format!("The thread changed. Add this image to {} instead?", "Le fil a changé. Ajouter plutôt cette image à {} ?", current).into();
                    notes = notes.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().min_w_0().flex_1().child(said("window-capture-changed", warning, t.diag_warning)))
                            .child(Button::new("window-capture-use-thread").tone(Tone::Warn).label(tr("Use this thread", "Utiliser ce fil")).on_click(cx.listener(|this, _, _, cx| this.use_current_thread(cx)))),
                    );
                }
                buttons = buttons.child(cancel).child(
                    Button::new("window-capture-attach")
                        .tone(Tone::Raised)
                        .label(tr("Add to thread", "Ajouter au fil"))
                        .disabled(needs_confirmation)
                        .on_click(cx.listener(|this, _, _, cx| this.attach(cx))),
                );
            }
            Stage::Failed(error) => {
                let message: SharedString = error.message().into();
                body = body.child(said("window-capture-error", message, t.diag_error));
                buttons = buttons
                    .child(Button::new("window-capture-close").label(tr("Close", "Fermer")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))))
                    .child(
                        Button::new("window-capture-manual")
                            .tone(Tone::Raised)
                            .label(tr("Add an image manually…", "Ajouter une image manuellement…"))
                            .on_click(cx.listener(|this, _, _, cx| this.manual_add(cx))),
                    );
            }
            Stage::Attached | Stage::Closed => return div().into_any_element(),
        }
        if let Some(notice) = self.notice.clone() {
            notes = notes.child(said("window-capture-notice", notice, t.diag_warning));
        }
        let viewport = window.viewport_size();
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div().id("window-capture-scrim").occlude().w(viewport.width).h(viewport.height).flex().items_center().justify_center().child(
                    dialog(
                        dialog_title(title, cx).id("window-capture-title").role(gpui_kit::Role::Heading).aria_label(title),
                        div().flex().flex_col().min_h_0().child(body.min_h_0().overflow_y_scroll()).child(notes).child(buttons),
                        cx,
                    )
                    .id("window-capture")
                    .role(gpui_kit::Role::Dialog)
                    .aria_label(title)
                    .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                    .key_context("AgentsOverlay")
                    .track_focus(&self.focus)
                    .tab_stop(false)
                    .max_w(viewport.width - px(32.0))
                    .max_h(viewport.height - px(32.0))
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            this.dismiss(cx);
                        }
                    }))
                    .on_key_down(|_, _, cx| cx.stop_propagation())
                    .test_support(),
                ),
            ),
        )
        .with_priority(3)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod composer_tests;
