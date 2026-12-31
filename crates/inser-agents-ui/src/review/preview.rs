//! US23 · T117 : l'onglet « Aperçu » de la colonne de droite. Une surface GPUI interactive (sans
//! webview ni JavaScript) qui affiche les images PNG du moteur local et lui renvoie les gestes de
//! l'utilisateur, avec une barre de navigation compacte, l'état de l'onglet et le repli externe
//! identifié. Logique et cycle : `inser_agents::review::preview` ; contrat moteur :
//! `inser_core::backend::preview` ; assemblage : `docs/onglet-apercu.md`.
//!
//! - Barre : précédent, suivant, actualiser, adresse (Entrée charge, Échap rend la page et le
//!   focus à la surface), copie de l'adresse, ouverture dans le navigateur externe (geste explicite).
//! - Ligne d'état : état du moteur, origine admise, mode du lien (vérifié ou saisi), focus texte
//!   de la page, dernier refus.
//! - Surface : clic (gauche, milieu, droit, multiples), survol borné, molette, texte validé (via
//!   le gestionnaire de saisie, IME terminée) et touches ; coordonnées ramenées aux pixels CSS de la
//!   surface ; image dessinée à sa taille CSS en haut à gauche, ce qu'on voit est ce qu'on clique.
//!   Le contexte clavier [`KEY_CONTEXT`] neutralise les raccourcis du fil situés derrière
//!   (Tab, Échap, Entrée, flèches, Alt+PgPréc/PgSuiv, Ctrl/⌘+F, A, Z) ; Ctrl/⌘+L va à l'adresse.
//! - Taille : mesurée à chaque image, envoyée après un court anti-rebond ([`RESIZE_DEBOUNCE`]).
//! - États : ouverture, chargement, refus (avec repli externe seulement si le lien était admis),
//!   décision de navigation hors origine, image figée et reprise, onglet fermé et réouverture.
//! - US24 ([`proof`]) : un bouton de preuve dans la barre, des actions dépliées dessous, le mode
//!   sélection dans la surface et la relecture de la preuve par-dessus.
//!   U79-B02 : pendant la relecture, rien n'est transmis à la page (touches, texte) ; Tab et
//!   Maj+Tab parcourent ses boutons, Entrée et Espace les activent.

mod proof;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable as _,
    Global, Image, ImageFormat, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, NoAction, ParentElement, Pixels, Point, Render, RenderImage, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, UTF16Selection, Window, actions, canvas, div, img, px,
};
use inser_agents::review::preview::{PreviewEntry, PreviewPhase, PreviewTabs};
use inser_agents::review::preview::agent::{self, Hand};
use inser_agents::review::preview::settings::{PreviewSettings, Source};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_core::backend::preview::FreezeReason;
use inser_core::backend::preview::{
    Decision, ExternalOpen, Key, Modifiers, OpenRefusal, PointerButton, PreviewFrame, PreviewInput, PreviewStatus,
    RawFieldSurvey, TabSnapshot, UnavailableReason, Viewport,
};
use inser_core::session_panel::servers::LinkMode;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill};
use inser_ui::typography::{self, Typography as _};

use super::ui::spinning;
use crate::widgets::copy::{CopyState, copy_state};
use crate::widgets::painted;

/// Contexte clavier de la surface focalisée.
pub const KEY_CONTEXT: &str = "PreviewSurface";
/// Anti-rebond du changement de taille.
pub const RESIZE_DEBOUNCE: Duration = Duration::from_millis(120);
/// Hauteur de la barre de navigation (px).
pub const BAR_HEIGHT: f32 = 34.0;
/// Intervalle minimal entre deux survols transmis.
const MOVE_INTERVAL: Duration = Duration::from_millis(40);
/// Une ligne de molette, en pixels CSS.
const SCROLL_LINE: f32 = 40.0;

actions!(preview, [FocusPreviewAddress]);

/// Chaque fenêtre possède sa fiche. L'aperçu ne peut ramener que celle qui a
/// mesuré ce fil dans cette fenêtre, y compris dans une fenêtre détachée.
type ShowPanel = Rc<dyn Fn(&str, &mut Window, &mut App)>;

struct ServerPanel {
    owner: gpui_kit::EntityId,
    window: gpui_kit::AnyWindowHandle,
    panel: gpui_kit::WeakEntity<inser_agents::review::panel::SessionPanel>,
    show: ShowPanel,
}

#[derive(Default)]
struct ServerPanels(Vec<ServerPanel>);

impl Global for ServerPanels {}

pub fn bind_server_panel<T: 'static>(
    window: &Window,
    panel: &Entity<inser_agents::review::panel::SessionPanel>,
    cx: &mut Context<T>,
    show: impl Fn(&mut T, &str, &mut Window, &mut Context<T>) + 'static,
) {
    let owner = cx.entity_id();
    let view = cx.weak_entity();
    cx.default_global::<ServerPanels>().0.push(ServerPanel {
        owner,
        window: window.window_handle(),
        panel: panel.downgrade(),
        show: Rc::new(move |task, window, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |v, cx| show(v, task, window, cx));
            }
        }),
    });
    cx.on_release(move |_, cx| {
        cx.default_global::<ServerPanels>().0.retain(|p| p.owner != owner);
    }).detach();
}

fn server_card_button(task: &str, window: &Window, cx: &App) -> Option<AnyElement> {
    let target = cx.try_global::<ServerPanels>()?.0.iter().find(|p| {
        p.window == window.window_handle() && p.panel.upgrade().is_some_and(|p| p.read(cx).measured(task))
    })?;
    let (show, task) = (target.show.clone(), task.to_owned());
    Some(text_button("preview-server-card", tr("Show session card", "Voir la fiche"), true,
        move |_, window, cx| show(&task, window, cx), cx))
}

/// Même garde qu'à l'envoi au moteur. Une décision ou une action de reprise
/// utilise le clavier de l'application, même si la page conserve une image.
fn interactive_page(entry: &PreviewEntry) -> bool {
    *entry.phase() == PreviewPhase::Open
        && (entry.checking_server() || entry.server_notice().is_none())
        && entry.snapshot().is_some_and(|s| matches!(s.status, PreviewStatus::Loading | PreviewStatus::Live) && s.pending.is_none())
}

/// Touches de la surface : elles vont à la page, jamais aux raccourcis du fil derrière elle.
const TO_PAGE: &[&str] = &[
    "tab", "shift-tab", "escape", "shift-escape", "enter", "shift-enter", "up", "down", "left", "right", "home", "end", "pageup",
    "pagedown", "backspace", "delete", "space", "alt-pageup", "alt-pagedown",
];
/// Raccourcis de la page (Ctrl sous Windows, ⌘ sous macOS).
const TO_PAGE_SECONDARY: &[&str] = &["ctrl-f", "ctrl-a", "ctrl-z", "ctrl-shift-z"];

struct KeysBound;
impl Global for KeysBound {}

/// Lie une fois les touches de la surface (à la première vue montée).
pub fn bind_keys(cx: &mut App) {
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.set_global(KeysBound);
    let mut keys: Vec<KeyBinding> = TO_PAGE.iter().map(|k| KeyBinding::new(k, NoAction {}, Some(KEY_CONTEXT))).collect();
    keys.extend(TO_PAGE_SECONDARY.iter().map(|k| inser_ui::keys::binding(k, NoAction {}, Some(KEY_CONTEXT), cx)));
    keys.push(inser_ui::keys::binding("ctrl-l", FocusPreviewAddress, Some(KEY_CONTEXT), cx));
    cx.bind_keys(keys);
}

// ---------- conversions (pures) ----------

/// Le point `position` (fenêtre) en pixels CSS de la surface d'origine `origin`, s'il tombe dans
/// la page de taille `viewport`.
pub fn to_css(position: Point<Pixels>, origin: Point<Pixels>, viewport: Viewport) -> Option<(f32, f32)> {
    let x = f32::from(position.x - origin.x);
    let y = f32::from(position.y - origin.y);
    let inside = x.is_finite() && y.is_finite() && (0.0..=viewport.width as f32).contains(&x) && (0.0..=viewport.height as f32).contains(&y);
    inside.then_some((x, y))
}

/// La page pour une surface de `width` × `height` px à l'échelle `scale` de la fenêtre, bornée.
pub fn viewport_for(width: f32, height: f32, scale: f32) -> Viewport {
    let side = |v: f32| if v.is_finite() && v > 0.0 { v.round() as u32 } else { 0 };
    let scale = if scale.is_finite() && scale > 0.0 { (scale * 100.0).round().min(f32::from(u16::MAX)) as u16 } else { 100 };
    Viewport::clamped(side(width), side(height), scale)
}

/// Le défilement de la molette en pixels CSS pour la page (positif : vers le bas, comme le moteur).
pub fn scroll_delta(delta: ScrollDelta) -> (f32, f32) {
    match delta {
        ScrollDelta::Pixels(p) => (-f32::from(p.x), -f32::from(p.y)),
        ScrollDelta::Lines(l) => (-l.x * SCROLL_LINE, -l.y * SCROLL_LINE),
    }
}

pub fn modifiers(m: &gpui_kit::Modifiers) -> Modifiers {
    Modifiers { shift: m.shift, ctrl: m.control, alt: m.alt, meta: m.platform }
}

/// La touche à transmettre pour `k`. Le texte ordinaire (sans Ctrl ni ⌘) passe par le
/// gestionnaire de saisie, pas d'ici : `None`.
pub fn page_key(k: &Keystroke) -> Option<PreviewInput> {
    let named = match k.key.as_str() {
        "enter" => Some(Key::Enter),
        "tab" => Some(Key::Tab),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "escape" => Some(Key::Escape),
        "left" => Some(Key::ArrowLeft),
        "right" => Some(Key::ArrowRight),
        "up" => Some(Key::ArrowUp),
        "down" => Some(Key::ArrowDown),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" => Some(Key::PageUp),
        "pagedown" => Some(Key::PageDown),
        "space" if k.modifiers.control || k.modifiers.platform || k.modifiers.alt => Some(Key::Space),
        _ => None,
    };
    let modifiers = modifiers(&k.modifiers);
    if let Some(key) = named {
        return Some(PreviewInput::Key { key, modifiers });
    }
    let mut chars = k.key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if k.modifiers.control || k.modifiers.platform => Some(PreviewInput::Key { key: Key::Char(c), modifiers }),
        _ => None,
    }
}

// ---------- la vue ----------

/// Coin haut gauche et taille de la surface, et l'échelle de la fenêtre.
type Measure = (Bounds<Pixels>, f32);

/// Garder le PNG avec son repère distingue aussi deux trames de même taille après défilement.
type Decoded = (PreviewFrame, Arc<RenderImage>, Option<Arc<RawFieldSurvey>>);

fn shows_page(frame: &PreviewFrame, snapshot: &TabSnapshot) -> bool {
    frame.tab == snapshot.tab && frame.generation == snapshot.generation && frame.fields.viewport == snapshot.viewport
}

struct FrameView {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
    current: bool,
}

pub struct PreviewPane {
    id: u64,
    task_id: SharedString,
    store: Entity<PreviewTabs>,
    address: Entity<InputState>,
    /// L'adresse écrite en dernier dans le champ par la vue.
    shown_url: Option<String>,
    surface: FocusHandle,
    /// Coin haut gauche et taille de la surface au dernier dessin, et l'échelle de la fenêtre.
    measured: Rc<Cell<Option<Measure>>>,
    sent_viewport: Option<Viewport>,
    resize: Option<Task<()>>,
    /// Seul le rendu remplace la trame affichée. Un clic entre la fin du décodage et le
    /// dessin suivant doit encore viser la trame précédente.
    painted: Option<Decoded>,
    ready: Option<Decoded>,
    decoding: Option<Task<()>>,
    /// Vérification d'un seul clic de sélection pendant une animation.
    checking_pick: Option<Task<()>>,
    /// Ne pas relancer un PNG illisible à chaque dessin.
    unreadable: Option<Arc<[u8]>>,
    #[cfg(test)]
    trace: tests_ani::Trace,
    copy: Entity<CopyState>,
    last_move: Option<std::time::Instant>,
    /// US24 : l'état de vue de la preuve web.
    proof: proof::ProofUi,
    _subs: Vec<Subscription>,
}

impl PreviewPane {
    pub fn new(id: u64, task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        let store = PreviewTabs::global(cx);
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Address on this server", "Adresse sur ce serveur")));
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                // Une vue cachée peut ne plus être dessinée entre fermeture et réouverture.
                let entry = store.read(cx).entry(this.id);
                if entry.is_none_or(|entry| *entry.phase() != PreviewPhase::Open) {
                    this.forget_frames();
                }
                if !entry.is_some_and(|e| e.picking()) {
                    this.checking_pick = None;
                }
                // Une preuve interrompue reste relisible. Un abandon dans une autre fenêtre
                // libère aussi le décodage de cette vue, même masquée.
                this.proof.sync_instruction(entry.and_then(|e| e.proof()));
                match entry {
                    None => this.proof = proof::ProofUi::default(),
                    Some(entry) if entry.proof().is_none() => this.proof.shown = None,
                    _ => {}
                }
                cx.notify();
            }),
            cx.subscribe_in(&address, window, |this, _, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.submit_address(window, cx);
                }
            }),
        ];
        let surface = cx.focus_handle().tab_stop(true);
        Self {
            id,
            task_id: task_id.into(),
            store,
            address,
            shown_url: None,
            surface,
            measured: Rc::default(),
            sent_viewport: None,
            resize: None,
            painted: None,
            ready: None,
            decoding: None,
            checking_pick: None,
            unreadable: None,
            #[cfg(test)]
            trace: Default::default(),
            copy: copy_state(cx),
            last_move: None,
            proof: proof::ProofUi::default(),
            _subs: subs,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn surface_focus(&self) -> &FocusHandle {
        &self.surface
    }

    fn send(&mut self, input: PreviewInput, cx: &mut Context<Self>) {
        if self.store.read(cx).entry(self.id).is_none_or(|entry| {
            entry.server_replaced() || entry.snapshot().is_none_or(|s| matches!(s.status, PreviewStatus::Frozen(_) | PreviewStatus::Closed))
        }) {
            return;
        }
        if !matches!(input, PreviewInput::Move { .. }) {
            self.checking_pick = None;
        }
        let id = self.id;
        let _ = self.store.update(cx, |p, cx| p.send(id, input, cx));
    }

    fn snapshot(&self, cx: &App) -> Option<TabSnapshot> {
        self.store.read(cx).entry(self.id).and_then(|e| e.snapshot().cloned())
    }

    fn submit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.address.read(cx).value().to_string();
        let id = self.id;
        if self.store.update(cx, |p, cx| p.navigate(id, &text, cx)).is_ok() {
            // Retour clavier : la page reprend le focus, le champ suivra l'adresse publiée.
            self.shown_url = None;
            window.focus(&self.surface, cx);
        }
    }

    fn restore_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.snapshot(cx).map(|s| s.url).unwrap_or_default();
        self.address.update(cx, |i, cx| i.set_value(url.clone(), window, cx));
        self.shown_url = Some(url);
        window.focus(&self.surface, cx);
    }

    fn origin(&self) -> Option<Point<Pixels>> {
        self.measured.get().map(|(b, _)| b.origin)
    }

    fn viewport(&self, cx: &App) -> Viewport {
        self.snapshot(cx).map_or_else(|| self.store.read(cx).entry(self.id).map_or(inser_agents::review::preview::DEFAULT_VIEWPORT, |e| e.viewport()), |s| s.viewport)
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.surface, cx);
        cx.stop_propagation();
        let Some(origin) = self.origin() else { return };
        let Some((x, y)) = to_css(e.position, origin, self.viewport(cx)) else { return };
        // US24 : en mode sélection, le clic désigne un élément et n'atteint pas la page.
        if e.button == MouseButton::Left && self.proof_click(x, y, cx) {
            return;
        }
        let button = match e.button {
            MouseButton::Right => PointerButton::Right,
            MouseButton::Middle => PointerButton::Middle,
            _ => PointerButton::Left,
        };
        let count = e.click_count.clamp(1, 3) as u8;
        self.send(PreviewInput::Click { x, y, button, count, modifiers: modifiers(&e.modifiers) }, cx);
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        if self.last_move.is_some_and(|t| now.duration_since(t) < MOVE_INTERVAL) {
            return;
        }
        let Some(origin) = self.origin() else { return };
        if let Some((x, y)) = to_css(e.position, origin, self.viewport(cx)) {
            self.last_move = Some(now);
            self.send(PreviewInput::Move { x, y }, cx);
        }
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(origin) = self.origin() else { return };
        let Some((x, y)) = to_css(e.position, origin, self.viewport(cx)) else { return };
        let (dx, dy) = scroll_delta(e.delta);
        self.send(PreviewInput::Scroll { x, y, dx, dy }, cx);
    }

    fn page_has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.surface.is_focused(window) && !self.proof_reviewing(cx)
            && self.store.read(cx).entry(self.id).is_some_and(interactive_page)
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && self.proof_escape(cx) {
            cx.stop_propagation();
            return;
        }
        // Tab et Maj+Tab parcourent les actions de l'encart ou de la preuve.
        // Le bouton focalisé a déjà reçu Entrée ou Espace.
        if !self.page_has_keyboard(window, cx) {
            let m = e.keystroke.modifiers;
            if e.keystroke.key == "tab" && !(m.control || m.alt || m.platform || m.function) {
                if m.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
            } else if page_key(&e.keystroke).is_some() {
                cx.stop_propagation();
            }
            return;
        }
        if let Some(input) = page_key(&e.keystroke) {
            cx.stop_propagation();
            self.send(input, cx);
        }
    }

    /// La surface a changé de taille : la nouvelle page part après l'anti-rebond.
    fn measured_changed(&mut self, cx: &mut Context<Self>) {
        self.checking_pick = None;
        self.resize = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.apply_resize(cx));
        }));
    }

    fn apply_resize(&mut self, cx: &mut Context<Self>) {
        let Some((bounds, scale)) = self.measured.get() else { return };
        let viewport = viewport_for(f32::from(bounds.size.width), f32::from(bounds.size.height), scale);
        if self.sent_viewport == Some(viewport) {
            return;
        }
        self.sent_viewport = Some(viewport);
        let id = self.id;
        let _ = self.store.update(cx, |p, cx| p.resize(id, viewport, cx));
    }

    /// Une seule préparation. À chaque dessin, montrer le résultat prêt, puis ne demander
    /// que la trame la plus récente. La fin de la tâche provoque aussi le dernier dessin
    /// quand le moteur ne publie plus rien.
    fn frame_image(&mut self, snapshot: Option<&TabSnapshot>, cx: &mut Context<Self>) -> Option<FrameView> {
        let Some(snapshot) = snapshot else {
            self.forget_frames();
            return None;
        };
        let frame = snapshot.frame.as_ref()?;
        if let Some(next) = self.ready.take() {
            self.painted = Some(next);
        }
        // Une ancre peut requalifier le même PNG, même pendant son décodage. Le
        // repère publié fait foi après réception du résultat, sans changer de texture.
        if let Some((shown, _, _)) = self.painted.as_mut().filter(|(shown, _, _)| Arc::ptr_eq(&shown.png, &frame.png)) {
            shown.generation = frame.generation;
        } else if self.decoding.is_none() && !self.unreadable.as_ref().is_some_and(|png| Arc::ptr_eq(png, &frame.png)) {
            self.decode(frame.clone(), snapshot.pick_geometry.clone(), cx);
        }
        let (shown, image, _) = self.painted.as_ref()?;
        let (width, height) = shown.fields.viewport.display_size(shown.width, shown.height);
        Some(FrameView { image: image.clone(), width, height, current: shows_page(shown, snapshot) && self.unreadable.is_none() })
    }

    fn decode(&mut self, frame: PreviewFrame, geometry: Option<Arc<RawFieldSurvey>>, cx: &mut Context<Self>) {
        #[cfg(test)]
        let gate = self.trace.start(&frame);
        let (png, svg) = (frame.png.clone(), cx.svg_renderer());
        let decoding = cx.background_executor().spawn(async move {
            Image::from_bytes(ImageFormat::Png, png.to_vec()).to_image_data(svg)
        });
        self.decoding = Some(cx.spawn(async move |this, cx| {
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.await.expect("décodage libéré par le test");
            }
            let result = decoding.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(image) => {
                        #[cfg(test)]
                        this.trace.finish(&image);
                        this.unreadable = None;
                        this.ready = Some((frame, image, geometry));
                    }
                    Err(_) => this.unreadable = Some(frame.png),
                }
                this.decoding = None;
                cx.notify();
            });
        }));
    }

    fn forget_frames(&mut self) {
        self.checking_pick = None;
        self.decoding = None;
        self.ready = None;
        self.unreadable = None;
        self.painted = None;
    }

    fn act(&self, f: impl Fn(&mut PreviewTabs, u64, &mut Context<PreviewTabs>) + 'static) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let (store, id) = (self.store.clone(), self.id);
        move |_, _, cx| store.update(cx, |p, cx| f(p, id, cx))
    }

    /// Le bouton choisi va disparaître. Rendre le focus lors du geste, jamais
    /// en différé après vérification du serveur ou changement d'onglet.
    fn return_to_page(&self, f: impl Fn(&mut PreviewTabs, u64, &mut Context<PreviewTabs>) -> bool + 'static) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let (store, id, surface) = (self.store.clone(), self.id, self.surface.clone());
        move |_, window, cx| {
            if store.update(cx, |p, cx| f(p, id, cx)) {
                window.focus(&surface, cx);
            }
        }
    }
}

fn mode_label(mode: LinkMode) -> &'static str {
    match mode {
        LinkMode::Verified => tr("verified link", "lien vérifié"),
        LinkMode::Manual => tr("address entered manually", "adresse saisie à la main"),
    }
}

/// Un texte sans interaction, repérable par les essais et le pilotage E2E (`test_support`).
fn label(id: &'static str, text: impl Into<SharedString>, role: gpui_kit::Role) -> impl IntoElement + Styled {
    let text = text.into();
    div().id(id).role(role).aria_label(text.clone()).test_support().child(text)
}

/// Un bouton à icône de la barre ; désactivé, il reste exposé (et repérable) comme tel.
fn nav_button(
    id: &'static str,
    icon: Lucide,
    label: &'static str,
    enabled: bool,
    on: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label)
        .disabled(!enabled)
        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.0))
        .rounded(px(6.0))
        .text_color(if enabled { t.fg_muted } else { t.fg_faint })
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
        .when(!enabled, |d| d.opacity(0.6))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.panel_hover).text_color(t.fg)).on_click(on))
        .child(Icon::new(icon).with_size(px(14.0)))
        .into_any_element()
}

/// Le choix du profil n'a aucun effet face à une option de lancement, même refusée.
fn empty_engine_profile(cx: &App) -> Option<gpui_kit::EntityId> {
    let settings = PreviewSettings::get(cx)?;
    let profile = settings.read(cx);
    (profile.source() == &Source::Profile && profile.status() == Err(UnavailableReason::NotProvided))
        .then(|| settings.entity_id())
}

/// Une demande de défilement ponctuelle, destinée au champ de ce profil uniquement.
struct RevealEngine(gpui_kit::EntityId);
impl Global for RevealEngine {}

pub fn take_engine_request(settings: &Entity<PreviewSettings>, cx: &mut App) -> bool {
    if cx.try_global::<RevealEngine>().is_none_or(|r| r.0 != settings.entity_id()) {
        return false;
    }
    cx.remove_global::<RevealEngine>();
    empty_engine_profile(cx) == Some(settings.entity_id())
}

/// Même geste depuis un serveur vérifié de la fiche ou l'onglet qui n'a pas pu s'ouvrir.
pub fn configure_engine_button(id: &'static str, task: &str, cx: &App) -> Option<AnyElement> {
    let profile = empty_engine_profile(cx)?;
    let task = task.to_string();
    let label = tr("Configure engine…", "Configurer le moteur…");
    let t = *cx.tokens();
    Some(Button::new(id)
        .accessibility_label(label)
        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
        .flex_none().px(px(10.0)).py(px(4.0)).rounded(px(6.0))
        .cursor_pointer().bg(t.fills().field).text_color(t.fg)
        .hover(move |d| d.bg(t.panel_hover))
        .child(div().text_role(typography::CAPTION, cx).child(label))
        .on_click(move |_, _, cx| {
            if empty_engine_profile(cx) != Some(profile) {
                return;
            }
            cx.set_global(RevealEngine(profile));
            crate::main_command(Some(&task), cx, |s, cx| {
                s.open_settings(Some(SettingsPage::Named(NamedPage::Engines)), cx);
                // La page peut déjà être ouverte dans la fenêtre principale.
                cx.notify();
            });
        })
        .into_any_element())
}

fn text_button(id: &'static str, text: &'static str, primary: bool, on: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(text)
        .focus_visible(move |d| d.shadow(if primary { focus_ring_on_fill(t.accent, t.on_accent) } else { vec![focus_ring(t.accent)] }))
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .text_role(typography::CAPTION, cx)
        .when(primary, |d| d.bg(t.accent).text_color(t.on_accent))
        .when(!primary, |d| d.bg(t.fills().field).text_color(t.fg).hover(move |s| s.bg(t.panel_hover)))
        .on_click(on)
        .child(text)
        .into_any_element()
}

/// Un encart centré sur la surface (refus, fermeture, décision).
fn card(id: &'static str, role: gpui_kit::Role, aria: SharedString, children: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(
            div()
                .id(id)
                .role(role)
                .aria_label(aria)
                .test_support()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .max_w(px(420.0))
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(t.raised)
                .border_1()
                .border_color(t.hairline)
                .text_role(typography::BODY, cx)
                .text_color(t.fg)
                .children(children),
        )
        .into_any_element()
}

impl Render for PreviewPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let Some(entry) = store.entry(self.id) else {
            self.forget_frames();
            let gone = tr("This preview is closed.", "Cet aperçu est fermé.");
            return div().id("preview").size_full().flex().items_center().justify_center().child(label("preview-gone", gone, gpui_kit::Role::Label)).into_any_element();
        };
        let phase = entry.phase().clone();
        let snapshot = entry.snapshot().cloned();
        let notice = entry.notice();
        // Un fichier demandé comme première adresse n'a pas de page derrière lui : l'avis reste.
        let blank = snapshot.as_ref().is_some_and(|s| s.status == PreviewStatus::Frozen(FreezeReason::NoPage));
        let download_notice = entry.download_notice().filter(|_| blank || interactive_page(entry));
        let outside_notice = entry.outside_notice().filter(|_| interactive_page(entry));
        let driven = entry.driven().map(|d| (d.hand(), d.gesture()));
        let server_notice = entry.server_notice();
        let replaced = entry.server_replaced();
        let checking = entry.checking_server();
        let frozen = snapshot.as_ref().is_some_and(|s| matches!(s.status, PreviewStatus::Frozen(_)));
        let origin = entry.origin();
        let mode = entry.link().mode;
        let external_url = entry.external_url();
        let live = phase == PreviewPhase::Open && snapshot.as_ref().is_some_and(|s| s.status != PreviewStatus::Closed);
        let interactive = interactive_page(entry);
        // Sans page, il n'y a rien à toucher, mais une autre adresse se saisit.
        let addressable = blank && *entry.phase() == PreviewPhase::Open && server_notice.is_none();
        let url = snapshot.as_ref().map_or_else(|| entry.link().url.clone(), |s| s.url.clone());

        // Le champ suit l'adresse publiée, sauf pendant la saisie.
        let editing = self.address.focus_handle(cx).is_focused(window);
        if !editing && self.shown_url.as_deref() != Some(url.as_str()) {
            self.address.update(cx, |i, cx| i.set_value(url.clone(), window, cx));
            self.shown_url = Some(url.clone());
        }
        let surface_focused = self.surface.is_focused(window);

        // ---- barre de navigation ----
        let can_back = interactive && snapshot.as_ref().is_some_and(|s| s.can_go_back);
        let can_forward = interactive && snapshot.as_ref().is_some_and(|s| s.can_go_forward);
        let copied = self.copy.read(cx).copied();
        let copy_url = (live || matches!(phase, PreviewPhase::Closed(_))).then(|| url.clone()).filter(|_| external_url.is_some());
        let copy = self.copy.clone();
        let bar = div()
            .id("preview-bar")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Preview navigation", "Navigation de l’aperçu"))
            .test_support()
            .flex()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .items_center()
            .gap(px(2.0))
            .px(px(6.0))
            .border_b_1()
            .border_color(t.divider)
            .child(nav_button("preview-back", Lucide::ArrowLeft, tr("Back", "Précédent"), can_back, self.act(|p, id, cx| {
                let _ = p.send(id, PreviewInput::Back, cx);
            }), cx))
            .child(nav_button("preview-forward", Lucide::ArrowRight, tr("Forward", "Suivant"), can_forward, self.act(|p, id, cx| {
                let _ = p.send(id, PreviewInput::Forward, cx);
            }), cx))
            .child(nav_button("preview-reload", Lucide::RotateCw, tr("Reload", "Actualiser"), interactive, self.act(|p, id, cx| {
                let _ = p.send(id, PreviewInput::Reload, cx);
            }), cx))
            .child(
                div()
                    .id("preview-address")
                    .role(gpui_kit::Role::Group)
                    .aria_label(tr_format!("Address: {url}", "Adresse : {url}"))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .mx(px(4.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(t.fills().field)
                    .border_1()
                    .border_color(t.hairline)
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.restore_address(window, cx);
                        }
                    }))
                    .child(inser_ui::field::bare_input(&self.address, typography::INPUT.mono(), cx).disabled(!interactive && !addressable)),
            )
            .child(self.render_proof_button(interactive, cx))
            .child(nav_button(
                "preview-copy",
                if copied { Lucide::Check } else { Lucide::Copy },
                if copied { tr("Address copied", "Adresse copiée") } else { tr("Copy address", "Copier l’adresse") },
                copy_url.is_some(),
                move |_, _, cx| {
                    if let Some(url) = &copy_url {
                        copy.update(cx, |c, cx| c.copy(url, cx));
                    }
                },
                cx,
            ))
            .child(nav_button("preview-external", Lucide::ExternalLink, ExternalOpen::label(), external_url.is_some(), self.act(|p, id, cx| {
                let _ = p.open_external(id, cx);
            }), cx));

        let image = self.frame_image(snapshot.as_ref().filter(|_| live), cx);
        let stale = snapshot.as_ref().is_some_and(|s| s.frame_is_stale) || image.as_ref().is_some_and(|f| !f.current);

        // ---- ligne d'état ----
        let status_text: String = match (&phase, &snapshot) {
            (PreviewPhase::Opening, _) => tr("Opening the preview…", "Ouverture de l’aperçu…").into(),
            (PreviewPhase::Refused(_), _) => tr("Not opened", "Non ouvert").into(),
            (PreviewPhase::Closed(_), _) => PreviewStatus::Closed.label(),
            (PreviewPhase::Open, Some(s)) => match &s.status {
                PreviewStatus::Frozen(FreezeReason::NoPage) => tr("No page", "Aucune page").into(),
                PreviewStatus::Frozen(_) => tr("Frozen image", "Image figée").into(),
                _ if server_notice.is_some() && !checking => tr("Frozen image", "Image figée").into(),
                PreviewStatus::Live if self.unreadable.is_some() => tr("Unreadable image", "Image illisible").into(),
                // U23-A03 : une image périmée (autre vue, autre page, ou dite périmée par le
                // moteur) n'est jamais présentée « En direct ».
                PreviewStatus::Live if s.frame.is_some() && s.frame_is_stale => tr("Outdated image", "Image périmée").into(),
                // La vue précédente reste signalée et protégée jusqu'à ce que le
                // décodage de la nouvelle soit terminé. Le moteur, lui, tourne.
                PreviewStatus::Live if stale && self.decoding.is_some() => tr("Updating image…", "Mise à jour de l’image…").into(),
                PreviewStatus::Live if stale => tr("Frozen image", "Image figée").into(),
                status => status.label(),
            },
            (PreviewPhase::Open, None) => PreviewStatus::Starting.label(),
        };
        let focus_text = snapshot.as_ref().filter(|s| {
            interactive && !stale && s.status == PreviewStatus::Live && s.focus.editable && surface_focused
        }).map(|s| {
            let element = s.focus.element.clone().unwrap_or_else(|| tr("field", "champ").into());
            tr_format!("typing in {element}", "saisie dans {element}")
        });
        let link_state = if replaced {
            tr("invalid link", "lien invalide")
        } else if checking {
            tr("checking link…", "vérification du lien…")
        } else if (frozen && !blank) || server_notice.is_some() {
            tr("link needs checking", "lien à revérifier")
        } else {
            mode_label(mode)
        };
        let outside = snapshot.as_ref().is_some_and(|s| live && s.outside.allowed)
            .then(|| tr("other sites allowed", "autres sites autorisés").to_string());
        let line = [Some(status_text.clone()), Some(origin.clone()), Some(link_state.to_string()), outside, focus_text].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let status_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(3.0))
            .border_b_1()
            .border_color(t.divider)
            .text_role(typography::CAPTION, cx)
            .text_color(t.fg_muted)
            .child(label("preview-status", line, gpui_kit::Role::Status).min_w_0().flex_1().truncate())
            .when_some(notice, |d, n| d.child(label("preview-notice", n.text(), gpui_kit::Role::Alert).flex_none().text_color(t.diag_warning)));

        // DEV-INS-307 : qui agit dans la page. Le bandeau reste tant que l'onglet est à l'agent.
        let agent_bar = driven.filter(|_| live || phase == PreviewPhase::Opening).map(|(hand, _)| {
            let (id, action, to) = match hand {
                Hand::Agent => ("preview-agent-take", tr("Take control", "Prendre la main"), Hand::User),
                Hand::User => ("preview-agent-return", tr("Hand back", "Rendre la main"), Hand::Agent),
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(t.divider)
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg)
                .child(div().flex_none().text_color(if hand == Hand::Agent { t.accent } else { t.fg_muted }).child(Icon::new(Lucide::MousePointerClick).with_size(px(14.0))))
                .child(label("preview-agent", agent::hand_text(hand), gpui_kit::Role::Status).min_w_0().flex_1())
                .child(text_button(id, action, hand == Hand::User, self.return_to_page(move |p, id, cx| {
                    p.pass_hand(id, to, cx) && to == Hand::User
                }), cx))
                .child(text_button("preview-agent-stop", tr("Stop", "Arrêter"), false, {
                    let id = self.id;
                    move |_, _, cx| agent::stop(id, cx)
                }, cx))
        });

        // DEV-INS-323 : hors de la surface, pour ne rien cacher de la page.
        let outside_bar = outside_notice.map(|text| {
            div()
                .id("preview-outside")
                .role(gpui_kit::Role::Alert)
                .aria_label(text.clone())
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(t.divider)
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg)
                .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
                .child(div().min_w_0().flex_1().child(text))
                // DEV-INS-307 : l'onglet de l'agent ne s'élargit pas.
                .when(driven.is_none(), |d| d.child(text_button("preview-outside-allow", tr("Allow for this tab", "Autoriser pour cet onglet"), false, self.return_to_page(|p, id, cx| {
                    p.allow_outside(id, cx).is_ok()
                }), cx)))
                .child(nav_button("preview-outside-dismiss", Lucide::X, tr("Hide and keep blocking", "Masquer et garder bloqué"), true, self.return_to_page(|p, id, cx| {
                    p.dismiss_outside(id, cx);
                    true
                }), cx))
        });

        // DEV-INS-307 : la page a proposé un fichier. Son nom est une donnée, montrée telle quelle.
        let download_bar = download_notice.map(|text| {
            div()
                .id("preview-download")
                .role(gpui_kit::Role::Alert)
                .aria_label(text.clone())
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(t.divider)
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg)
                .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
                .child(div().min_w_0().flex_1().child(text))
                .child(nav_button("preview-download-dismiss", Lucide::X, tr("Hide", "Masquer"), true, self.return_to_page(|p, id, cx| {
                    p.dismiss_download(id, cx);
                    true
                }), cx))
        });

        // ---- surface ----
        let mut overlays: Vec<AnyElement> = Vec::new();
        match &phase {
            _ if replaced && !(phase == PreviewPhase::Open && frozen) => {
                let message = server_notice.unwrap_or_else(|| link_state.into());
                let mut children = vec![label("preview-server-notice", message.clone(), gpui_kit::Role::Label).into_any_element()];
                children.extend(server_card_button(&self.task_id, window, cx));
                overlays.push(card("preview-replaced", gpui_kit::Role::Alert, message.into(), children, cx));
            }
            PreviewPhase::Opening => overlays.push(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .text_color(t.fg_muted)
                    .child(spinning("preview-spin", Lucide::LoaderCircle, 16.0))
                    .child(label("preview-loading", status_text.clone(), gpui_kit::Role::Status))
                    .into_any_element(),
            ),
            PreviewPhase::Refused(refusal) => {
                let mut children = vec![label("preview-refused-text", refusal.text(), gpui_kit::Role::Label).into_any_element()];
                if let Some(message) = &server_notice {
                    children.push(label("preview-server-notice", message.clone(), gpui_kit::Role::Alert).into_any_element());
                }
                match refusal {
                    OpenRefusal::Unavailable { reason, .. } => {
                        children.push(
                            label(
                                "preview-external-note",
                                tr(
                                    "The integrated preview is not available. You can open this page in your external browser, with its own data, outside Inser.",
                                    "L’aperçu intégré n’est pas disponible. Tu peux ouvrir cette page dans ton navigateur externe, avec ses propres données, hors d’Inser.",
                                ),
                                gpui_kit::Role::Label,
                            )
                            .text_role(typography::CAPTION, cx)
                            .text_color(t.fg_muted)
                            .into_any_element(),
                        );
                        children.push(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0))
                                .when(*reason == UnavailableReason::NotProvided, |d| {
                                    d.children(configure_engine_button("preview-configure-engine", &self.task_id, cx))
                                })
                                .child(text_button("preview-external-fallback", ExternalOpen::label(), true, self.act(|p, id, cx| {
                                    let _ = p.open_external(id, cx);
                                }), cx))
                                .child(text_button("preview-reopen", tr("Try again", "Réessayer"), false, self.return_to_page(PreviewTabs::reopen), cx))
                                .into_any_element(),
                        );
                    }
                    _ => children.push(
                        label("preview-refused-hint", tr("Open it again from the session card after checking the server. The card needs a wide enough window.", "Rouvre-le depuis la fiche de la session après avoir revérifié le serveur. La fiche demande une fenêtre assez large."), gpui_kit::Role::Label)
                            .text_role(typography::CAPTION, cx)
                            .text_color(t.fg_muted)
                            .into_any_element(),
                    ),
                }
                overlays.push(card("preview-refused", gpui_kit::Role::Alert, refusal.text().into(), children, cx));
            }
            PreviewPhase::Closed(reason) => overlays.push(card(
                "preview-closed",
                gpui_kit::Role::Alert,
                server_notice.clone().unwrap_or_else(|| reason.text().into()).into(),
                vec![
                    label("preview-closed-text", server_notice.unwrap_or_else(|| reason.text().into()), gpui_kit::Role::Label).into_any_element(),
                    div().flex().child(text_button("preview-reopen", tr("Reopen", "Rouvrir"), true, self.return_to_page(PreviewTabs::reopen), cx)).into_any_element(),
                ],
                cx,
            )),
            PreviewPhase::Open => {
                let status = snapshot.as_ref().map(|s| s.status.clone()).unwrap_or(PreviewStatus::Starting);
                match &status {
                    PreviewStatus::Frozen(reason) => overlays.push(
                        div()
                            .id("preview-frozen")
                            .role(gpui_kit::Role::Alert)
                            .aria_label(server_notice.clone().unwrap_or_else(|| reason.text()))
                            .test_support()
                            .absolute()
                            .top(px(8.0))
                            .left(px(8.0))
                            .right(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .p(px(8.0))
                            .rounded(px(8.0))
                            .bg(t.raised)
                            .border_1()
                            .border_color(t.diag_warning)
                            .text_role(typography::CAPTION, cx)
                            .text_color(t.fg)
                            .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(14.0))))
                            .child(div().min_w_0().flex_1().child(server_notice.unwrap_or_else(|| reason.text())))
                            .children(if replaced {
                                server_card_button(&self.task_id, window, cx)
                            } else if checking {
                                None
                            } else {
                                Some(text_button("preview-resume", tr("Resume", "Reprendre"), true, self.return_to_page(|p, id, cx| {
                                    p.resume(id, cx).is_ok()
                                }), cx))
                            })
                            .into_any_element(),
                    ),
                    PreviewStatus::Closed => overlays.push(card(
                        "preview-closed",
                        gpui_kit::Role::Alert,
                        PreviewStatus::Closed.label().into(),
                        vec![
                            label("preview-closed-text", tr("This preview was closed. Reopen to continue.", "Cet aperçu a été fermé. Rouvre-le pour continuer."), gpui_kit::Role::Label).into_any_element(),
                            div().flex().child(text_button("preview-reopen", tr("Reopen", "Rouvrir"), true, self.return_to_page(PreviewTabs::reopen), cx)).into_any_element(),
                        ],
                        cx,
                    )),
                    PreviewStatus::Starting | PreviewStatus::Loading if image.is_none() => overlays.push(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .text_color(t.fg_muted)
                            .child(spinning("preview-spin", Lucide::LoaderCircle, 16.0))
                            .child(label("preview-loading", status.label(), gpui_kit::Role::Status))
                            .into_any_element(),
                    ),
                    _ => {}
                }
                if let Some(pending) = snapshot.as_ref().and_then(|s| s.pending.clone()) {
                    let (stay, away) = (pending.id, pending.id);
                    overlays.push(card(
                        "preview-decision",
                        gpui_kit::Role::Dialog,
                        pending.cause.text().into(),
                        vec![
                            label("preview-decision-cause", pending.cause.text(), gpui_kit::Role::Heading).text_role(typography::BODY, cx).into_any_element(),
                            label("preview-decision-origin", pending.origin.clone(), gpui_kit::Role::Label)
                                .font_family(inser_ui::appearance::FONT_MONO)
                                .text_role(typography::CAPTION, cx)
                                .text_color(t.fg_muted)
                                .truncate()
                                .into_any_element(),
                            label(
                                "preview-decision-note",
                                tr(
                                    "It never opens inside Inser. The external browser uses its own data.",
                                    "Elle ne s’ouvre jamais dans Inser. Le navigateur externe utilise ses propres données.",
                                ),
                                gpui_kit::Role::Label,
                            )
                            .text_role(typography::CAPTION, cx)
                            .text_color(t.fg_muted)
                            .into_any_element(),
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(text_button("preview-stay", tr("Stay on this page", "Rester sur cette page"), true, self.return_to_page(move |p, id, cx| {
                                    p.decide(id, stay, Decision::Stay, cx).is_ok()
                                }), cx))
                                .child(text_button("preview-open-external", ExternalOpen::label(), false, self.return_to_page(move |p, id, cx| {
                                    p.decide(id, away, Decision::OpenExternally, cx).is_ok()
                                }), cx))
                                .into_any_element(),
                        ],
                        cx,
                    ));
                }
            }
        }

        // US24 : bande flottante (la taille de la page ne change pas), puis la relecture par-dessus.
        if let Some(tray) = self.render_proof_tray(cx) {
            overlays.push(tray);
        }
        if let Some(review) = self.render_proof_review(window, cx) {
            overlays.push(review);
        }

        let measured = self.measured.clone();
        let view = cx.entity();
        let input_view = cx.entity();
        let focus = self.surface.clone();
        let frame_label: SharedString = if stale { tr("Frozen image of the page", "Image figée de la page").into() } else { tr("Page image", "Image de la page").into() };
        let surface = div()
            .id("preview-surface")
            .role(gpui_kit::Role::Group)
            .aria_label(tr_format!("Page preview of {origin}", "Aperçu de la page de {origin}"))
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.surface)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(t.panel)
            .border_1()
            .border_color(if surface_focused { t.accent } else { t.panel })
            .when(interactive || addressable, |surface| surface.on_action(cx.listener(|this, _: &FocusPreviewAddress, window, cx| {
                this.address.update(cx, |i, cx| i.focus(window, cx));
            })))
            .when(interactive, |surface| surface
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_scroll(cx.listener(Self::on_scroll)))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let scale = window.scale_factor();
                        let changed = measured.get().is_none_or(|(b, s)| b.size != bounds.size || s != scale);
                        measured.set(Some((bounds, scale)));
                        if changed {
                            view.update(cx, |this, cx| this.measured_changed(cx));
                        }
                    },
                    move |bounds, _, window, cx| {
                        if interactive {
                            window.handle_input(&focus, ElementInputHandler::new(bounds, input_view), cx);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when_some(image, |d, FrameView { image, width: w, height: h, .. }| {
                d.child(
                    div()
                        .id("preview-frame")
                        .role(gpui_kit::Role::Image)
                        .aria_label(frame_label.clone())
                        .test_support()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(w))
                        .h(px(h))
                        .when(stale, |d| d.opacity(0.55))
                        .child(img(painted::frame(image, window, cx)).size_full()),
                )
            })
            // DEV-INS-307 : l'élément que l'agent vient de toucher.
            .when_some(driven.and_then(|(_, gesture)| gesture).filter(|_| !stale), |d, gesture| {
                let (x, y, w, h) = gesture.area;
                d.child(
                    div()
                        .id("preview-agent-gesture")
                        .role(gpui_kit::Role::Image)
                        .aria_label(tr("Element touched by the agent", "Élément touché par l’agent"))
                        .test_support()
                        .absolute()
                        .left(px(x - 3.0))
                        .top(px(y - 3.0))
                        .w(px(w + 6.0))
                        .h(px(h + 6.0))
                        .rounded(px(6.0))
                        .border_2()
                        .border_color(t.accent),
                )
            })
            .children(overlays);

        div()
            .id("preview")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(bar)
            .child(status_bar)
            .children(agent_bar)
            .children(outside_bar)
            .children(download_bar)
            .child(surface)
            .into_any_element()
    }
}

impl EntityInputHandler for PreviewPane {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Texte validé (frappe, IME terminée) : à la page, jamais pendant la relecture d'une preuve.
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.page_has_keyboard(window, cx) {
            return;
        }
        // DEV-INS-307 : une espace part comme une touche. Un champ la reçoit pareil, un bouton ou une
        // case y répond, ce qu'un texte inséré ne fait pas. Prise ici et non à la frappe : une touche
        // morte ou une composition a déjà eu son mot à dire.
        self.send(if text == " " {
            PreviewInput::Key { key: Key::Space, modifiers: Modifiers { shift: window.modifiers().shift, ..Modifiers::default() } }
        } else {
            PreviewInput::Text(text.to_string())
        }, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, _: &str, _: Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) {
        // Composition IME en cours : le texte arrive à la validation.
    }

    fn bounds_for_range(&mut self, _: Range<usize>, element: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(element)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ani;
