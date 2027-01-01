//! Corps du mode Agents (`AgentsView.tsx`) : barre latérale posée sur le châssis, puis le Board,
//! la page des réglages, ou les volets de session avec le panneau de contexte. Données : le client
//! termorcharness (`inser_agents::harness::harness_client` : le vrai daemon dans l'application, le mock
//! avec `INSER_HARNESS=mock`).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable, Global, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, px,
};
use inser_agents::review::missions::proofs::ComparisonProofs;
use inser_agents::review::panel::SessionPanel;
use inser_agents::store::{AgentsEvent, AgentsStore, CONTEXT_WIDTH, Layout, NAV_WIDTH, View};
use inser_agents::thread::nav::{ThreadNav, ThreadNavEvent};
use inser_agents_ui::widgets::modal_focus;
use inser_agents_ui::widgets::resize_handle::{ResizeHandle, Side};
use inser_agents_ui::thread::dictation::{self, DictationIndicator};
use inser_agents_ui::widgets::toaster::Toaster;
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::metrics::GAP;

use crate::add_project_dialog::AddProjectDialog;
use crate::board::Board;
use crate::context_panel::{ContextPanel, TabShortcut};
use crate::delete_dialog::DeleteDialog;
use crate::delete_sessions_dialog::DeleteSessionsDialog;
use crate::dialogs::{Dialog, Dialogs};
use crate::app_update::AppUpdateScreen;
use crate::harness_update::{UpdateScreen, screen_shown};
use crate::palette::AgentsPalette;
use crate::pane_layout::PaneLayout;
use crate::session_panes::SessionPanes;
use crate::sidebar::AgentsSidebar;
use crate::{
    FindInThread, KEY_CONTEXT, NewContextTab, NextContextTab, NextTurn, OpenAgentsPalette, PreviousContextTab, PreviousTurn,
    OpenNextDecision, SelectContextTab, ToggleContextPanel, ToggleSessionPanel, active_thread,
};

/// Ce que le fil garde au moins quand le panneau de contexte s'élargit (px).
pub const THREAD_MIN: f32 = 360.0;
pub(crate) const SPLIT_MIN_WIDTH: f32 = 336.0;
pub(crate) const SPLIT_MIN_HEIGHT: f32 = 300.0;

/// Ouverture et fermeture de la barre latérale et du panneau de contexte : leur largeur glisse
/// (ease-out cubique), leur contenu suit en fondu sans se recomposer.
const PANEL_MOTION: std::time::Duration = std::time::Duration::from_millis(220);

/// Où en est un panneau : `None` fermé (plus rendu), sinon sa part ouverte, de 0 à 1. L'app
/// coupe les animations de gpui-kit (`inser_ui::appearance`) mais garde le pliage des panneaux,
/// comme l'original : la transition garde son minutage.
pub(crate) fn panel_reveal(id: impl Into<gpui_kit::SharedString>, open: bool, window: &mut Window, cx: &mut App) -> Option<f32> {
    use gpui_kit::base::{ReducedMotion, Transition};
    reveal(id, open, Transition::new(PANEL_MOTION).reduced_motion(ReducedMotion::Continue), window, cx)
}

/// Le repli d'une liste, au même rythme, mais immédiat si le système réduit les animations.
pub(crate) fn fold_reveal(id: impl Into<gpui_kit::SharedString>, open: bool, window: &mut Window, cx: &mut App) -> Option<f32> {
    reveal(id, open, gpui_kit::base::Transition::new(PANEL_MOTION), window, cx)
}

fn reveal(id: impl Into<gpui_kit::SharedString>, open: bool, policy: gpui_kit::base::Transition, window: &mut Window, cx: &mut App) -> Option<f32> {
    use gpui_kit::base::transition_with_status;
    let shown = transition_with_status(id.into(), if open { 1.0_f32 } else { 0.0 }, policy, window, cx).value.clamp(0.0, 1.0);
    (open || shown > 0.0).then_some(shown)
}

/// Les vues des réglages : la page (à la place du Board ou des volets) et la navigation qui
/// remplace celle de la barre latérale (`settings/SettingsNav.tsx`, sans le pied).
pub struct SettingsViews {
    pub page: AnyView,
    pub nav: Option<AnyView>,
}

/// Fabrique des réglages, posée par `inser-app` (crate `inser-agents-settings`) : appelée une fois,
/// à la première ouverture des réglages. Sans elle, un écran d'attente.
#[derive(Clone)]
pub struct SettingsFactory(pub Rc<MakeSettings>);

/// Ce que la fabrique fait : créer les vues des réglages.
pub type MakeSettings = dyn Fn(&mut Window, &mut App) -> SettingsViews;

impl Global for SettingsFactory {}

/// Pose la fabrique des réglages du mode Agents.
pub fn set_settings_factory(cx: &mut App, f: impl Fn(&mut Window, &mut App) -> SettingsViews + 'static) {
    cx.set_global(SettingsFactory(Rc::new(f)));
}

/// Les largeurs du panneau de contexte pour une place donnée (px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextWidths {
    /// Celle à afficher.
    pub width: f32,
    /// La plus large : ce qui laisse au fil `THREAD_MIN`, jamais sous le minimum du panneau
    /// (une fenêtre trop étroite pour les deux minimums rogne le fil, pas le panneau).
    pub widest: f32,
    /// Le défaut proportionnel : la moitié de la place, poignée déduite, dans ces bornes.
    pub default: f32,
}

/// Largeur du panneau de contexte : la choisie (`None` : jamais choisie, le défaut proportionnel),
/// sans dépasser ce qui laisse au fil `THREAD_MIN`, jamais sous le minimum du panneau. Pas de
/// plafond fixe : une fenêtre plus large laisse le panneau s'élargir d'autant. La largeur gardée
/// n'est pas touchée quand la fenêtre rétrécit : seule celle affichée est bornée.
pub fn context_width(chosen: Option<f32>, room: f32) -> ContextWidths {
    context_width_for(chosen, room, THREAD_MIN)
}

fn context_width_for(chosen: Option<f32>, room: f32, threads: f32) -> ContextWidths {
    let min = CONTEXT_WIDTH.min as f32;
    let widest = (room - threads - GAP).max(min);
    let default = ((room - GAP) / 2.0).round().clamp(min, widest);
    let width = chosen.map_or(default, |w| w.clamp(min, widest));
    ContextWidths { width, widest, default }
}

/// Les marges de la coquille et du mode Agents sont réunies ici pour que les
/// calculs de largeur et les limites de redimensionnement utilisent le même cadre.
pub(crate) const OUTER: f32 = 2.0 * GAP;

/// Ce qu'une carte modale garde au moins de chaque côté.
const CARD_MARGIN: f32 = 16.0;

/// La marge autour des panneaux. Studio les rapproche du bord de la fenêtre.
pub(crate) fn outer(cx: &App) -> f32 {
    if inser_ui::appearance::studio(cx) { GAP } else { OUTER }
}

/// Studio place le premier volet à 256 px du bord, marge et poignée comprises.
fn default_nav_width(cx: &App) -> f32 {
    if inser_ui::appearance::studio(cx) { 256.0 - 2.0 * GAP } else { NAV_WIDTH.initial as f32 }
}

/// Studio, boutons de fenêtre à gauche : la coquille pose sa barre de titre par-dessus le corps,
/// qui part alors du haut de la fenêtre et garde lui-même la place de la barre.
pub fn bar_floats(cx: &App) -> bool {
    inser_ui::window_chrome::NATIVE_CONTROLS && inser_ui::appearance::studio(cx)
}

/// Hauteur de la barre de titre. Studio, barre flottante : ce qui la suit commence au même endroit
/// que dans T3 Code (le milieu de la recherche à 76 px).
pub fn bar_height(cx: &App) -> f32 {
    if bar_floats(cx) { 46.0 } else { inser_ui::metrics::TITLE_BAR }
}

/// Ordonnée du milieu des commandes de la barre de titre, et des feux de la fenêtre. Barre
/// flottante : la ligne du titre du fil, dont l'en-tête suit la marge et le filet du volet.
pub fn bar_center(cx: &App) -> f32 {
    use inser_ui::metrics::TITLE_BAR;
    if bar_floats(cx) { outer(cx) + 1.0 + TITLE_BAR / 2.0 } else { TITLE_BAR / 2.0 }
}

/// SP-A02 · Pose dans `frame` (une colonne `relative`) la barre de titre du mode Agents et le
/// corps qu'elle surmonte. Le corps est rendu, et la colonne de la fiche mesurée
/// (`SessionPanelView::place`), avant la barre : le bouton de la fiche de la barre décide dans la
/// même image que la fiche.
///
/// SP-A03 · En Classique, la barre reste à sa place au-dessus du corps et avant lui pour Tab et
/// pour la lecture accessible ([`BodyFirst`]). Studio, quand la barre flotte, la peint par-dessus
/// le corps monté jusqu'en haut : là, comme avant, Tab atteint le corps avant la barre.
pub fn bar_over_body<E>(frame: E, bar: AnyElement, body: impl IntoElement, cx: &App) -> E
where
    E: ParentElement + gpui_kit::prelude::FluentBuilder,
{
    if bar_floats(cx) {
        frame.child(body).child(div().absolute().top_0().left_0().w_full().flex().flex_col().child(bar))
    } else {
        frame.child(BodyFirst { bar, body: body.into_any_element(), style: Default::default() }.flex().flex_col().flex_1().min_h_0().w_full())
    }
}

/// SP-A03 · La barre au-dessus du corps, dans une colonne. Le corps est rendu le premier
/// (`request_layout`), puis la barre ; la barre passe ensuite la première à `prepaint`, dont
/// l'ordre fait celui de l'arbre d'accessibilité, et à `paint`, dont l'ordre fait celui des
/// arrêts de Tab. La mise en page est celle d'une colonne barre puis corps.
struct BodyFirst {
    bar: AnyElement,
    body: AnyElement,
    style: gpui_kit::StyleRefinement,
}

impl gpui_kit::Styled for BodyFirst {
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        &mut self.style
    }
}

impl gpui_kit::Element for BodyFirst {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui_kit::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui_kit::GlobalElementId>,
        _: Option<&gpui_kit::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui_kit::LayoutId, ()) {
        use gpui_kit::Refineable as _;
        // Le corps d'abord : la colonne de la fiche est mesurée avant que la barre ne la lise.
        let body = self.body.request_layout(window, cx);
        let bar = self.bar.request_layout(window, cx);
        let mut style = gpui_kit::Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [bar, body], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui_kit::GlobalElementId>,
        _: Option<&gpui_kit::InspectorElementId>,
        _: gpui_kit::Bounds<gpui_kit::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.bar.prepaint(window, cx);
        self.body.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&gpui_kit::GlobalElementId>,
        _: Option<&gpui_kit::InspectorElementId>,
        _: gpui_kit::Bounds<gpui_kit::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.bar.paint(window, cx);
        self.body.paint(window, cx);
    }
}

/// La barre de titre tient au-dessus de la barre latérale, et l'en-tête du volet prend le reste de
/// la ligne avec ses commandes. Barre latérale repliée, elle retrouve sa propre ligne.
pub fn bar_joined(s: &AgentsStore, viewport: f32, cx: &App) -> bool {
    bar_floats(cx) && nav_shown(s, viewport)
}

/// La largeur de la barre de titre rangée au-dessus de la barre latérale.
pub fn joined_bar_width(s: &AgentsStore, cx: &App) -> f32 {
    outer(cx) + s.nav_width as f32
}

/// Ce qui reste au-dessus des panneaux, selon l'ouverture de la barre latérale (0 à 1).
fn space_above(reveal: f32, cx: &App) -> f32 {
    let bar = bar_height(cx);
    if bar_floats(cx) { bar + (outer(cx) - bar) * reveal } else { bar }
}

pub(crate) fn panel_session(s: &AgentsStore) -> Option<&str> {
    if s.view != View::Sessions {
        return None;
    }
    s.panes.get(s.active_pane()).filter(|id| s.session_connected(id)).map(String::as_str)
}

pub(crate) fn session_shown(s: &AgentsStore, cx: &App) -> bool {
    panel_session(s).is_some_and(|id| SessionPanel::shown(id, cx))
}

/// Seul le fil actif effectivement affiché propose sa fiche.
pub(crate) fn session_available(s: &AgentsStore, cx: &App) -> bool {
    panel_session(s).is_some_and(|id| SessionPanel::available(id, cx))
}

/// Le bouton, la palette et Ctrl+Maj+B agissent sur la session du volet actif.
pub(crate) fn toggle_session_panel(_window: &mut Window, cx: &mut App) {
    let store = AgentsStore::global(cx);
    let Some(id) = panel_session(store.read(cx)).map(str::to_owned) else { return };
    SessionPanel::global(cx).update(cx, |p, cx| p.toggle_for(&id, cx));
}

/// La fiche de session s'adapte au fil restant après la navigation et la revue.
/// L'ouvrir ne change jamais la largeur ou la visibilité de ces deux panneaux.
fn nav_fits(s: &AgentsStore, viewport: f32) -> bool {
    !context_column_shown(s.view, s.context_open)
        || viewport >= 2.0 * OUTER + s.nav_width as f32 + GAP + THREAD_MIN + CONTEXT_WIDTH.min as f32 + GAP
}

pub fn nav_shown(s: &AgentsStore, viewport: f32) -> bool {
    s.nav_open && nav_fits(s, viewport)
}

/// Le bouton « IDE » est-il dans la barre latérale : au pied dans Studio, sous Board en Classique ?
/// Repliée, ou sur la navigation des réglages, elle ne le montre pas.
pub fn sidebar_has_ide(s: &AgentsStore, viewport: f32) -> bool {
    nav_shown(s, viewport) && s.view != View::Settings
}

/// Les marges d'un voile pour centrer une carte de `card` px sur la zone de travail, à droite de la
/// barre latérale : au milieu de la fenêtre, elle serait décalée par rapport au contenu. Faute de
/// place, la carte empiète sur la barre plutôt que de rétrécir.
pub(crate) fn beside_nav<E: gpui_kit::Styled>(veil: E, card: f32, window: &Window, cx: &App) -> E {
    let edge = outer(cx);
    let viewport: f32 = window.viewport_size().width.into();
    let nav = AgentsStore::try_global(cx).map(|s| s.read(cx)).filter(|s| nav_shown(s, viewport)).map_or(0.0, |s| s.nav_width as f32 + GAP);
    let left = (edge + nav).min(viewport - edge - card - 2.0 * CARD_MARGIN).max(edge);
    veil.pl(px(left)).pr(px(edge))
}

pub(crate) fn toggle_nav(s: &mut AgentsStore, viewport: f32, cx: &mut Context<AgentsStore>) {
    if nav_fits(s, viewport) {
        s.toggle_nav(cx);
        return;
    }
    // La liste est repliée faute de place. Un clic explicite doit la montrer.
    if !s.nav_open {
        s.toggle_nav(cx);
    }
    s.set_context_open(false, cx);
}

/// Tenir compte de la largeur encore visible des panneaux en mouvement.
/// Préserver les deux colonnes lorsque le panneau de contexte le permet.
/// `height` : la hauteur des panneaux, barre de titre et marges déduites.
fn sessions_geometry(s: &AgentsStore, room: f32, height: f32, context_reveal: f32) -> (ContextWidths, PaneLayout) {
    let columns = 2.0 * SPLIT_MIN_WIDTH + GAP;
    let needs_columns = s.is_split() && (s.layout == Layout::Cols || s.pane_count() > 2);
    let fits = needs_columns && room >= columns + CONTEXT_WIDTH.min as f32 + GAP;
    let threads = if fits { columns } else { THREAD_MIN };
    let widths = context_width_for(s.context_width.map(|w| w as f32), room, threads);
    let width = (room - (widths.width + GAP) * context_reveal).max(0.);
    let layout = PaneLayout::new(s.layout, s.pane_count(), gpui_kit::size(px(width), px(height)))
        .with_left_ratio(s.pane_left_ratio);
    (widths, layout)
}

pub struct AgentsView {
    store: Entity<AgentsStore>,
    sidebar: Entity<AgentsSidebar>,
    board: Entity<Board>,
    panes: Entity<SessionPanes>,
    /// Plus petite largeur du fil rencontrée durant la transition en cours.
    narrowest: Option<f32>,
    context: Entity<ContextPanel>,
    /// U53-E04 · La colonne de contexte était rendue à la dernière image : à son retour (repli
    /// puis réouverture, autre vue, fenêtre élargie), le panneau relit ce qu'un onglet de nouveau
    /// montré relit.
    context_rendered: bool,
    /// Le plein cadre appartient au fil visible, indépendamment de la largeur enregistrée.
    zoomed: Option<String>,
    palette: Entity<AgentsPalette>,
    add_project: Entity<AddProjectDialog>,
    toaster: Entity<Toaster>,
    dictation: Entity<DictationIndicator>,
    /// L'écran de mise à jour du harness, à la place du panneau central pendant qu'il est montré.
    update_screen: Entity<UpdateScreen>,
    /// L'écran du redémarrage d'inser (mise à jour d'inser), avant celui du harness.
    app_update_screen: Entity<AppUpdateScreen>,
    settings: Option<SettingsViews>,
    /// Le dialogue ouvert (`Dialogs`), et sa vue.
    dialog: Option<(Dialog, AnyView)>,
    /// Ce qui tenait le clavier avant ce dialogue, et le retrouve à sa fermeture.
    dialog_from: Option<FocusHandle>,
    dialogs: Entity<Dialogs>,
    focus: FocusHandle,
    /// Rendre le focus à la vue si la navigation ou la poignée de la revue disparaît.
    nav_handle: FocusHandle,
    context_handle: FocusHandle,
    /// L'époque du lien dont les vues sont montées : une reconnexion au harness remonte tout
    /// (`key={epoch}` de l'original).
    epoch: u64,
    /// La largeur de contexte gardée au début d'un glissement de la poignée : un repli la remet
    /// (le glissement l'a ramenée au minimum avant de passer sous le seuil).
    context_drag_from: Rc<Cell<Option<f64>>>,
    _observe: [Subscription; 10],
}

impl AgentsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.apply_nav_default(default_nav_width(cx).into(), cx));
        let observe_template = cx.observe_global::<inser_ui::appearance::InserTheme>(|this, cx| {
            this.store.update(cx, |s, cx| s.apply_nav_default(default_nav_width(cx).into(), cx));
        });
        crate::session_windows::init(window, cx);
        crate::session_windows::observe(cx);
        // Le modèle de la mise à jour d'abord : il pose le canal et suit la première installation.
        let update = inser_agents::harness::update::HarnessUpdateModel::global(cx);
        // Idempotent : un remontage ne réabonne pas (ni ne relit les brouillons).
        store.update(cx, |s, cx| s.connect(cx)).detach();
        let drafts = inser_agents::compose::drafts::DraftsStore::global(cx);
        if !drafts.read(cx).loaded {
            drafts.update(cx, |d, cx| d.load(cx));
        }
        // Les réglages se créent au rendu (il a la fenêtre).
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let panel = SessionPanel::global(cx);
        let observe_panel = cx.observe(&panel, |_, _, cx| cx.notify());
        let dialogs = Dialogs::global(cx);
        let observe_dialogs = cx.observe(&dialogs, |_, _, cx| cx.notify());
        let observe_update = cx.observe(&update, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        let panes = cx.new(|cx| SessionPanes::new(window, cx));
        crate::session_panel::review_forge::install(cx);
        let observe_reviews = crate::agent_review_dialog::announce(cx);
        // Une navigation peut partir de la barre latérale ou de la palette, y compris
        // vers le fil déjà actif. Le lecteur doit être visible quand il reçoit la cible.
        let observe_open = cx.subscribe(&store, |this, _, event, cx| {
            let id = match event {
                AgentsEvent::SessionOpened(id) | AgentsEvent::RevealDecision(id) => id,
                AgentsEvent::RevealRequest(key) => &key.thread,
                _ => return,
            };
            this.reveal_thread(id, cx);
        });
        let nav = ThreadNav::global(cx);
        let observe_nav = cx.subscribe(&nav, |this, _, event, cx| {
            let id = match event {
                ThreadNavEvent::Find(r) | ThreadNavEvent::Jump(r) => &r.task_id,
                ThreadNavEvent::Decision(id) => id,
                ThreadNavEvent::Request(key) => &key.thread,
                // Une remarque ajoutée depuis la revue peut y garder le clavier.
                ThreadNavEvent::Compose { .. } => return,
            };
            this.reveal_thread(id, cx);
        });
        let proofs = ComparisonProofs::global(cx);
        let observe_proofs = cx.observe(&proofs, |_, _, cx| cx.notify());
        // Le contrôle qui tenait le clavier a disparu (« Libérer » une fois la copie libérée) : la
        // fenêtre du dessus le reprend, avant le repli de l'application sur la vue entière.
        let lost = cx.on_focus_lost(window, |_, window, cx| {
            modal_focus::recover(window, cx);
        });
        let mut this = Self {
            sidebar: cx.new(|cx| AgentsSidebar::new(window, cx)),
            board: cx.new(|cx| Board::new(window, cx)),
            panes,
            narrowest: None,
            context: cx.new(|cx| ContextPanel::new(window, cx)),
            context_rendered: false,
            zoomed: None,
            palette: cx.new(|cx| AgentsPalette::in_view(window, focus.clone(), cx)),
            add_project: cx.new(|cx| AddProjectDialog::new(window, cx)),
            toaster: cx.new(|cx| Toaster::new(window, cx)),
            dictation: cx.new(|_| DictationIndicator::new(true)),
            update_screen: cx.new(|cx| UpdateScreen::new(window, cx)),
            app_update_screen: cx.new(|cx| AppUpdateScreen::new(window, cx)),
            settings: None,
            dialog: None,
            dialog_from: None,
            dialogs,
            focus,
            nav_handle: cx.focus_handle(),
            context_handle: cx.focus_handle(),
            epoch: store.read(cx).epoch,
            context_drag_from: Rc::default(),
            store,
            _observe: [observe, observe_dialogs, observe_update, observe_panel, lost, observe_template, observe_open, observe_nav, observe_proofs, observe_reviews],
        };
        if this.store.read(cx).view == View::Settings {
            this.ensure_settings(window, cx);
        }
        this
    }

    /// Reconnexion au harness (nouvelle époque du lien) : toutes les vues du corps sont recréées,
    /// comme le remontage `key={epoch}` de l'original (fils, onglets de contexte, palette, mesures
    /// d'usage, écran de nouvelle session, réglages).
    fn remount(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.store.read(cx).epoch;
        if epoch == self.epoch {
            return;
        }
        self.epoch = epoch;
        self.sidebar = cx.new(|cx| AgentsSidebar::new(window, cx));
        self.board = cx.new(|cx| Board::new(window, cx));
        self.panes = cx.new(|cx| SessionPanes::new(window, cx));
        self.narrowest = None;
        self.context = cx.new(|cx| ContextPanel::new(window, cx));
        self.zoomed = None;
        self.context_rendered = false;
        self.palette = cx.new(|cx| AgentsPalette::in_view(window, self.focus.clone(), cx));
        self.add_project = cx.new(|cx| AddProjectDialog::new(window, cx));
        self.toaster = cx.new(|cx| Toaster::new(window, cx));
        self.settings = None;
        self.dialog = None;
        if self.store.read(cx).view == View::Settings {
            self.ensure_settings(window, cx);
        }
    }

    /// Les réglages, créés à la première ouverture.
    fn ensure_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        let views = match cx.try_global::<SettingsFactory>().cloned() {
            Some(f) => (f.0)(window, cx),
            None => SettingsViews { page: crate::ui::placeholder(tr("Settings", "Réglages"), cx), nav: None },
        };
        let nav = views.nav.clone();
        self.sidebar.update(cx, |s, cx| s.set_settings_nav(nav, cx));
        self.settings = Some(views);
    }

    /// La vue du dialogue ouvert, recréée quand il change.
    fn sync_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let wanted = self.dialogs.read(cx).open.clone().or_else(|| s.worktrees.clone().map(Dialog::Worktrees)).or_else(|| s.delivery.clone().map(Dialog::Delivery))
            .or_else(|| (!s.kept_copies.is_empty()).then_some(Dialog::KeptCopies));
        // Un dialogue peut en suivre un autre : seul le dernier rend le clavier.
        match (&wanted, &self.dialog_from) {
            (Some(_), None) => self.dialog_from = window.focused(cx),
            (None, Some(from)) => {
                let from = from.clone();
                self.dialog_from = None;
                window.defer(cx, move |window, cx| modal_focus::give_back(&from, window, cx));
            }
            _ => {}
        }
        if self.dialog.as_ref().map(|(d, _)| d) == wanted.as_ref() {
            return;
        }
        self.dialog = wanted.map(|d| {
            let view: AnyView = match &d {
                Dialog::Delete(id) => cx.new(|cx| DeleteDialog::new(id.clone(), window, cx)).into(),
                Dialog::DeleteSessions { ids, project } => {
                    cx.new(|cx| DeleteSessionsDialog::new(ids.clone(), project.clone(), window, cx)).into()
                }
                Dialog::ReleaseWorktree(id) => cx.new(|cx| crate::session_menu::release::ReleaseDialog::new(id.clone(), window, cx)).into(),
                Dialog::Snooze { ids, list, epoch } => {
                    cx.new(|cx| crate::session_menu::snooze::SnoozeDialog::new(ids.clone(), list.clone(), *epoch, window, cx)).into()
                }
                Dialog::Worktrees(target) => cx.new(|cx| crate::worktrees_dialog::WorktreesDialog::new(target.clone(), window, cx)).into(),
                Dialog::AppUpdate => cx.new(|cx| crate::update_dialog::UpdateDialog::new(window, cx)).into(),
                Dialog::KeptCopies => cx.new(|cx| crate::kept_copies_dialog::KeptCopiesDialog::new(window, cx)).into(),
                Dialog::Delivery(source) => cx.new(|cx| crate::delivery_dialog::DeliveryDialog::new(source.clone(), window, cx)).into(),
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Dialog::ShareThread(id) => cx.new(|cx| crate::share_thread_dialog::ShareThreadDialog::new(id.clone(), window, cx)).into(),
                Dialog::AgentReview { main, pr } => {
                    cx.new(|cx| crate::agent_review_dialog::AgentReviewDialog::new(main.clone(), (**pr).clone(), window, cx)).into()
                }
            };
            (d, view)
        });
    }

    /// La fiche de session du volet actif.
    #[cfg(test)]
    pub(crate) fn session_panel(&self, cx: &App) -> Entity<crate::session_panel::SessionPanelView> {
        self.panes.read(cx).session_panel()
    }

    pub fn store(&self) -> &Entity<AgentsStore> {
        &self.store
    }

    fn on_context_tabs(&mut self, key: TabShortcut, cx: &mut Context<Self>) {
        if self.store.read(cx).view == View::Sessions
            && self.context.update(cx, |panel, cx| panel.shortcut(key, cx))
        {
            self.store.update(cx, |s, cx| s.set_context_open(true, cx));
        }
    }

    fn reveal_thread(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.zoomed.as_deref() == Some(id) {
            self.zoomed = None;
            cx.notify();
        }
    }

    fn panel_target(&self, cx: &App) -> Option<String> {
        let s = self.store.read(cx);
        if s.view != View::Sessions || s.palette_open || s.adding_project || self.dialog.is_some()
            || self.panes.read(cx).session_panel().read(cx).dialog_shown()
        {
            return None;
        }
        s.panes.get(s.active_pane()).filter(|id| s.tasks.contains_key(*id)).cloned()
    }

    fn sessions_body(&mut self, nav_space: f32, above: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let s = self.store.read(cx);
        let context_open = s.context_open;
        let task = s.panes.get(s.active_pane()).filter(|id| s.tasks.contains_key(*id));
        let proof = ComparisonProofs::try_global(cx).is_some_and(|p| p.read(cx).shown().is_some());
        let can_zoom = context_open && !proof && task.is_some();
        if !can_zoom || self.zoomed.as_ref() != task {
            self.zoomed = None;
        }
        let connected = task.is_some_and(|id| s.session_connected(id));
        let full = self.zoomed.is_some();
        self.context.update(cx, |c, cx| c.set_zoom(can_zoom.then_some(full), window, cx));
        if let Some(id) = &self.zoomed {
            let panel = self.panes.read(cx).session_panel();
            if connected {
                panel.update(cx, |p, cx| p.vacate(Some(id), Some(&self.context), cx));
            } else {
                panel.update(cx, |p, cx| p.suspend(cx));
            }
            if !self.context_rendered {
                self.context.update(cx, |c, _| c.column_shown());
            }
            self.context_rendered = true;
            self.narrowest = None;
            return div()
                .id("agents-context")
                .test_support()
                .relative().flex().flex_1().min_w_0().h_full()
                .child(self.context.clone())
                .when(connected, |d| d.child(panel))
                .child(crate::session_windows::drop_surface(window, cx))
                .into_any_element();
        }
        let reveal = panel_reveal("agents-context-reveal", context_open, window, cx);
        let s = self.store.read(cx);
        let chosen = s.context_width;
        let outer = outer(cx);
        let room = f32::from(viewport.width) - 2.0 * outer - nav_space;
        let height = (f32::from(viewport.height) - above - outer).max(0.);
        let reveal = reveal.filter(|_| room >= THREAD_MIN + GAP + CONTEXT_WIDTH.min as f32);
        let column_back = reveal.is_some() && !self.context_rendered;
        self.context_rendered = reveal.is_some();
        let fraction = reveal.unwrap_or_default();
        let (ContextWidths { width, widest, default }, geometry) = sessions_geometry(s, room, height, fraction);
        let active = s.active_position();
        let mut canvas = geometry.canvas(active);
        let target_nav = if nav_shown(s, viewport.width.into()) { s.nav_width as f32 + GAP } else { 0. };
        let target_fraction = if context_open { 1. } else { 0. };
        if nav_space != target_nav || fraction != target_fraction {
            // Dès la première image, ne montrer la fiche que si elle tient aux deux extrémités.
            let target_room = f32::from(viewport.width) - 2.0 * outer - target_nav;
            let (_, target) = sessions_geometry(s, target_room, height, target_fraction);
            let end = target.canvas(active);
            canvas.narrowest = self.narrowest.unwrap_or(canvas.width).min(canvas.width).min(end.width);
        }
        self.narrowest = Some(canvas.narrowest);
        self.panes.update(cx, |panes, cx| panes.set_geometry(geometry, canvas.narrowest, cx));
        if column_back {
            self.context.update(cx, |c, _| c.column_shown());
        }
        let (store, reset_store, collapse_store) = (self.store.clone(), self.store.clone(), self.store.clone());
        let (drag_from, collapse_from) = (self.context_drag_from.clone(), self.context_drag_from.clone());
        div()
            .flex()
            .min_w_0()
            .flex_1()
            .h_full()
            .child(
                div().relative().flex().flex_1().min_w_0().h_full()
                    .child(self.panes.clone())
                    .child(crate::session_windows::drop_surface(window, cx)),
            )
            .when_some(reveal, |d, p| {
                d.child(
                    // La colonne s'élargit de 0 à sa largeur ; le contenu, à sa largeur pleine,
                    // reste calé à gauche : il entre et sort par la droite.
                    div()
                        .id("agents-context")
                        .test_support()
                        .flex()
                        .flex_none()
                        .h_full()
                        .w(px((width + GAP) * p))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .h_full()
                                .w(px(width + GAP))
                                .opacity(p)
                                .child(
                                    ResizeHandle::new(
                                        "agents-context-handle",
                                        tr("Resize context panel", "Redimensionner le panneau de contexte"),
                                        Side::Right,
                                        width,
                                        CONTEXT_WIDTH.min as f32,
                                        widest,
                                        default,
                                        move |w, _, cx| store.update(cx, |s, cx| s.set_context_width(w as f64, cx)),
                                    )
                                    .track_focus(&self.context_handle)
                                    .on_reset(move |_, cx| reset_store.update(cx, |s, cx| s.reset_context_width(cx)))
                                    // Début d'un glissement, avant tout mouvement : la largeur à rendre au repli.
                                    .on_resizing(move |on, _, _| {
                                        if on {
                                            drag_from.set(chosen);
                                        }
                                    })
                                    .collapsible(move |_, cx| {
                                        let before = collapse_from.get();
                                        collapse_store.update(cx, |s, cx| s.collapse_context(before, cx));
                                    }),
                                )
                                .child(div().w(px(width)).flex_none().h_full().child(self.context.clone())),
                        ),
                )
            })
            .into_any_element()
    }
}

impl AgentsView {
    /// Quand un panneau disparaît avec le focus, le rendre à la vue pour que
    /// ses raccourcis restent disponibles sans clic.
    fn reclaim_focus(&self, nav_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let shown = context_column_shown(s.view, s.context_open);
        // `contains_focus` lit la dernière image rendue : vrai encore juste après la fermeture.
        let left_review = !shown && (self.context_handle.is_focused(window) || self.context.read(cx).contains_focus(window, cx));
        // Tant que le fil reste affiché, la fiche rend elle-même le clavier à sa cible.
        let session = session_available(s, cx);
        if left_review
            && let Some(target) = self.panes.read(cx).session_panel().read(cx).overlay_after_review(window, cx)
        {
            window.focus(&target, cx);
        } else if (!nav_open && self.nav_handle.contains_focused(window, cx))
            || left_review
            || (!session && self.panes.read(cx).panel_contains_focus(window, cx))
        {
            window.focus(&self.focus, cx);
        }
    }
}

/// La colonne de droite (panneau de contexte et sa poignée) est-elle rendue ?
fn context_column_shown(view: View, context_open: bool) -> bool {
    view == View::Sessions && context_open
}

impl Focusable for AgentsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AgentsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dictation::begin_image(window, cx);
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let viewport = window.viewport_size().width.into();
        let fits = nav_fits(s, viewport);
        let (view, nav_open, nav_width, epoch) = (s.view, s.nav_open && fits, s.nav_width as f32, s.epoch);
        let nav_reveal = panel_reveal("agents-nav-reveal", nav_open, window, cx).filter(|_| fits);
        let above = space_above(nav_reveal.unwrap_or_default(), cx);
        self.remount(window, cx);
        self.reclaim_focus(nav_open, window, cx);
        if view == View::Settings {
            self.ensure_settings(window, cx);
        }
        self.sync_dialog(window, cx);
        let dialog = self.dialog.as_ref().map(|(_, v)| v.clone());
        let store = self.store.clone();
        // U53-E04 : hors du corps des sessions, la colonne n'est pas rendue.
        let mut sessions = false;
        let body = match view {
            // Le redémarrage d'inser, puis la mise à jour du harness, prennent le panneau central.
            // Lancé depuis sa fenêtre, le redémarrage s'y lit : rien ne change derrière elle.
            _ if crate::app_update::screen_shown(cx) && !matches!(self.dialog, Some((Dialog::AppUpdate, _))) => self.app_update_screen.clone().into_any_element(),
            _ if screen_shown(cx) => self.update_screen.clone().into_any_element(),
            View::Board => self.board.clone().into_any_element(),
            View::Settings => match &self.settings {
                Some(s) => s.page.clone().into_any_element(),
                None => div().into_any_element(),
            },
            View::Sessions => {
                sessions = true;
                let nav_space = (nav_width + GAP) * nav_reveal.unwrap_or_default();
                self.sessions_body(nav_space, above, window, cx)
            }
        };
        if !sessions {
            self.context_rendered = false;
            self.zoomed = None;
        }
        let outer = outer(cx);
        let floats = bar_floats(cx);
        // Classique laisse la ligne du haut à la coquille : le corps garde son élément d'origine.
        let body = if floats {
            div().flex().flex_1().min_w_0().h_full().pt(px(above)).child(body).into_any_element()
        } else {
            body
        };
        div()
            .id(("agents-view", epoch as usize))
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .px(px(outer))
            .pb(px(outer))
            .text_color(t.fg)
            .on_action(cx.listener(|this, _: &inser_ui::actions::ToggleSidebar, window, cx| {
                if !window.context_stack().iter().any(|c| c.contains("AgentsOverlay") || c.contains("AgentsPalette")) {
                    this.store.update(cx, |s, cx| toggle_nav(s, window.viewport_size().width.into(), cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenAgentsPalette, _, cx| {
                this.store.update(cx, |s, cx| s.set_palette_open(true, cx));
            }))
            .on_action(cx.listener(|this, _: &crate::SwitchSession, _, cx| {
                this.store.update(cx, |s, cx| s.open_palette(inser_agents::palette::PalettePage::Sessions, cx));
            }))
            .on_action(cx.listener(|this, _: &crate::NewSessionHere, _, cx| {
                this.store.update(cx, |s, cx| s.new_session_here(cx));
            }))
            .on_action(cx.listener(|this, _: &inser_ui::actions::QuickOpen, window, cx| {
                // Ctrl+P est aussi une action globale de l’éditeur. Ne superposer ni deux
                // palettes ni une recherche de fichiers à un dialogue de confirmation.
                if window.context_stack().iter().any(|c| c.contains("AgentsOverlay")) {
                    return;
                }
                let s = this.store.read(cx);
                if crate::palette::files_task(s).is_some() {
                    this.store.update(cx, |s, cx| s.open_palette(inser_agents::palette::PalettePage::Files, cx));
                } else if !s.palette_open {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenNextDecision, window, cx| {
                crate::sidebar::open_next_decision(&this.store, window, cx);
            }))
            .on_action(cx.listener(|_, _: &crate::DetachSession, window, cx| {
                if let Some(task) = active_thread(cx) {
                    crate::session_windows::move_to_new_window(&task, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &FindInThread, _, cx| {
                let Some(id) = active_thread(cx) else { return };
                let nav = inser_agents::thread::nav::ThreadNav::global(cx);
                nav.update(cx, |n, cx| n.request_find(&id, cx));
            }))
            .on_action(cx.listener(|_, _: &PreviousTurn, _, cx| {
                let Some(id) = active_thread(cx) else { return };
                let nav = inser_agents::thread::nav::ThreadNav::global(cx);
                nav.update(cx, |n, cx| n.request_jump(&id, -1, cx));
            }))
            .on_action(cx.listener(|_, _: &NextTurn, _, cx| {
                let Some(id) = active_thread(cx) else { return };
                let nav = inser_agents::thread::nav::ThreadNav::global(cx);
                nav.update(cx, |n, cx| n.request_jump(&id, 1, cx));
            }))
            .on_action(cx.listener(|this, a: &SelectContextTab, _, cx| {
                this.on_context_tabs(TabShortcut::Select(a.n), cx);
            }))
            // La palette lit le gestionnaire de sa fenêtre, y compris en largeur réduite.
            .when(sessions && session_available(self.store.read(cx), cx), |d| {
                d.on_action(cx.listener(|_, _: &ToggleSessionPanel, window, cx| toggle_session_panel(window, cx)))
            })
            .when(sessions, |d| d
                .on_action(cx.listener(|this, _: &crate::ToggleChanges, _, cx| {
                    let Some(id) = this.panel_target(cx) else { return };
                    crate::context_panel::toggle_changes(&this.store, &id, this.store.read(cx).context_open, cx);
                }))
                .on_action(cx.listener(|this, _: &crate::ToggleContextZoom, window, cx| {
                    let Some(id) = this.panel_target(cx) else { return };
                    if ComparisonProofs::try_global(cx).is_some_and(|p| p.read(cx).shown().is_some()) {
                        return;
                    }
                    if this.zoomed.as_ref() == Some(&id) {
                        this.zoomed = None;
                    } else {
                        this.store.update(cx, |s, cx| s.set_session_context(&id, true, cx));
                        this.zoomed = Some(id);
                        if !this.context.read(cx).contains_focus(window, cx) {
                            this.context.update(cx, |c, cx| c.focus_tabs(window, cx));
                        }
                    }
                    cx.notify();
                }))
            )
            .on_action(cx.listener(|this, _: &ToggleContextPanel, _, cx| {
                // Le panneau n'existe que dans la vue des sessions (avec ou sans session).
                if this.store.read(cx).view == View::Sessions {
                    this.store.update(cx, |s, cx| s.toggle_context(cx));
                }
            }))
            // Ctrl+T, Ctrl+Maj+] / [ : comme Ctrl+1…9, sur la session active, panneau rouvert au besoin.
            .on_action(cx.listener(|this, _: &NewContextTab, _, cx| {
                this.on_context_tabs(TabShortcut::New, cx);
            }))
            .on_action(cx.listener(|this, _: &NextContextTab, _, cx| {
                this.on_context_tabs(TabShortcut::Cycle(1), cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousContextTab, _, cx| {
                this.on_context_tabs(TabShortcut::Cycle(-1), cx);
            }))
            .on_action(cx.listener(|this, _: &inser_ui::actions::OpenSettings, window, cx| {
                // Raccourci global de l'application, hors du prédicat des touches du mode.
                if window.context_stack().iter().any(|c| c.contains("AgentsOverlay") || c.contains("AgentsPalette")) {
                    return;
                }
                this.store.update(cx, |s, cx| s.open_settings(None, cx));
            }))
            // Repli de la barre latérale : toujours montée côté modèle, sa largeur + 6 px
            // d'interstice (la poignée), absente quand elle est fermée.
            .when_some(nav_reveal, |d, p| {
                let reset = self.store.clone();
                let default = default_nav_width(cx);
                d.child(
                    // La colonne s'élargit de 0 à sa largeur ; le contenu, à sa largeur pleine,
                    // reste calé à droite : il entre et sort par la gauche.
                    div()
                        .id("agents-nav")
                        .track_focus(&self.nav_handle)
                        .flex()
                        .flex_none()
                        .justify_end()
                        .h_full()
                        .when(floats, |d| d.pt(px(bar_height(cx))))
                        .w(px((nav_width + GAP) * p))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .h_full()
                                .w(px(nav_width + GAP))
                                .opacity(p)
                                .child(
                                    div()
                                        .w(px(nav_width))
                                        .flex_none()
                                        .h_full()
                                        .flex()
                                        .flex_col()
                                        .child(div().flex().flex_1().min_h_0().child(self.sidebar.clone())),
                                )
                                .child(
                                    ResizeHandle::new(
                                        "agents-nav-handle",
                                        tr("Resize sidebar", "Redimensionner la barre latérale"),
                                        Side::Left,
                                        nav_width,
                                        NAV_WIDTH.min as f32,
                                        NAV_WIDTH.max as f32,
                                        default,
                                        move |w, _, cx| store.update(cx, |s, cx| s.set_nav_width(w as f64, cx)),
                                    )
                                    .on_reset(move |_, cx| reset.update(cx, |s, cx| s.reset_nav_width(default.into(), cx))),
                                ),
                        ),
                )
            })
            .child(body)
            .when(view != View::Sessions, |d| d.child(crate::session_windows::drop_surface(window, cx)))
            .child(crate::session_windows::drag::capture())
            .child(self.dictation.clone())
            .child(self.toaster.clone())
            .child(self.palette.clone())
            .child(self.add_project.clone())
            .children(dialog)
    }
}

#[cfg(test)]
pub(crate) mod panel_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(s: &AgentsStore, width: f32, height: f32) -> (ContextWidths, bool) {
        let nav = if nav_shown(s, width) { s.nav_width as f32 + GAP } else { 0.0 };
        let height = (height - inser_ui::metrics::TITLE_BAR - OUTER).max(0.);
        let (widths, geometry) = sessions_geometry(s, width - 2.0 * OUTER - nav, height, if s.context_open { 1.0 } else { 0.0 });
        (widths, geometry.tabs())
    }

    #[test]
    fn la_revue_compacte_replie_la_liste_sans_ecraser_ses_dimensions() {
        let mut s = AgentsStore::empty();
        s.context_open = true;
        s.context_width = Some(585.0);
        let threshold = 2.0 * OUTER + 2.0 * GAP + s.nav_width as f32 + THREAD_MIN + CONTEXT_WIDTH.min as f32;
        assert!(nav_shown(&s, threshold));
        assert!(!nav_shown(&s, threshold - 1.0));
        let (context, tabs) = settled(&s, 720.0, 480.0);
        assert!(!tabs);
        assert_eq!(context.width, 720.0 - 2.0 * OUTER - GAP - THREAD_MIN);
        assert!(nav_shown(&s, 1420.0));
        assert_eq!(settled(&s, 1420.0, 800.0).0.width, 585.0);
        s.view = View::Board;
        assert!(nav_shown(&s, 720.0));
        s.view = View::Settings;
        assert!(nav_shown(&s, 720.0));
        s.view = View::Sessions;
        s.context_open = false;
        assert!(nav_shown(&s, 720.0));
        s.nav_open = false;
        assert!(!nav_shown(&s, 1420.0));
    }

    #[test]
    fn dev_ins_301_le_depot_et_la_fiche_suivent_les_largeurs_des_deux_fils() {
        let mut s = AgentsStore::empty();
        s.panes = vec!["a".into(), "b".into()];
        s.layout = Layout::Cols;
        s.pane_left_ratio = Some(0.6);
        let (_, layout) = sessions_geometry(&s, 1200.0 + GAP, 800.0, 0.0);
        assert_eq!(layout.column_widths(), Some((720.0, 1200.0)));
        assert_eq!(layout.hit(gpui_kit::point(px(650.0), px(100.0))), Some(0));
        assert_eq!(layout.rect(1).origin.x, px(720.0 + GAP));
        assert_eq!(layout.canvas(0).width, 718.0);
        assert_eq!(layout.canvas(1).width, 478.0);
    }

    #[test]
    fn le_second_fil_reste_accessible_si_les_deux_compositeurs_ne_tiennent_pas() {
        let mut s = AgentsStore::empty();
        s.panes = vec!["a".into(), "b".into()];
        s.layout = Layout::Cols;
        s.context_open = true;
        s.context_width = Some(1400.0);
        assert!(settled(&s, 720.0, 480.0).1);
        let (wide, tabs) = settled(&s, 1500.0, 800.0);
        assert!(!tabs);
        assert_eq!(wide.width, 1500.0 - s.nav_width as f32 - 2.0 * OUTER - 3.0 * GAP - 2.0 * SPLIT_MIN_WIDTH);
        s.context_open = false;
        s.nav_open = false;
        assert!(!settled(&s, 720.0, 480.0).1);
        s.layout = Layout::Rows;
        assert!(settled(&s, 1200.0, 480.0).1);
        assert!(!settled(&s, 720.0, 700.0).1);
        s.layout = Layout::One;
        assert!(!settled(&s, 720.0, 480.0).1);
    }

    #[test]
    fn le_panneau_de_contexte_laisse_sa_place_au_fil() {
        // Assez de place : la largeur choisie ; la plus large laisse 360 px au fil, sans plafond fixe.
        assert_eq!(context_width(Some(400.0), 2000.0), ContextWidths { width: 400.0, widest: 1634.0, default: 997.0 });
        assert_eq!(context_width(Some(1500.0), 2000.0).width, 1500.0);
        // Peu de place (fenêtre réduite après le choix, ou pendant un glissement) : bornée par ce
        // qui laisse 360 px au fil.
        let narrow = 1100.0 - 360.0 - 6.0;
        assert_eq!(context_width(Some(900.0), 1100.0), ContextWidths { width: narrow, widest: narrow, default: 547.0 });
        // Jamais sous le minimum du panneau, même quand le fil n'a plus ses 360 px.
        assert_eq!(context_width(Some(400.0), 500.0), ContextWidths { width: 320.0, widest: 320.0, default: 320.0 });
        assert_eq!(context_width(Some(100.0), 2000.0).width, 320.0);
    }

    #[test]
    fn defaut_proportionnel_tant_que_jamais_choisie() {
        // La moitié de la place, poignée déduite : panneau et fil à parts égales.
        assert_eq!(context_width(None, 1606.0).width, 800.0);
        assert_eq!(context_width(None, 1607.0).width, 801.0);
        // Borné par le minimum du panneau…
        assert_eq!(context_width(None, 600.0).width, 320.0);
        // … et par ce qui laisse au fil sa largeur minimale.
        for room in [500.0, 700.0, 1000.0, 3000.0] {
            let w = context_width(None, room);
            assert!(w.width >= 320.0 && w.width <= w.widest, "{room} : {w:?}");
        }
    }

    // la colonne de droite n'est rendue que dans la vue des sessions, panneau ouvert : ailleurs,
    // un focus resté dans le panneau ou sur sa poignée revient à la vue (`reclaim_focus`)
    #[test]
    fn colonne_de_droite_rendue() {
        assert!(context_column_shown(View::Sessions, true));
        assert!(!context_column_shown(View::Sessions, false));
        assert!(!context_column_shown(View::Board, true));
        assert!(!context_column_shown(View::Settings, true));
    }

    /// U53-E04 · 4. Masquer puis réafficher la colonne, avec le même onglet Terminal : le panneau
    /// des actions resté muet faute de journal relit le journal, comme au retour sur l'onglet.
    /// Vraie vue Agents, harness simulé (données de démonstration, `task.created` toujours vide),
    /// hôte d'actions indisponible (aucun processus) ; le motif se lit en anglais puis en français.
    #[gpui_kit::test]
    fn la_colonne_reaffichee_relit_un_panneau_d_actions_muet(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
        use inser_agents::review::terminals::project_actions::{PanelState, ProjectActions, UnavailableHost};
        use inser_core::i18n::{Language, with_language};

        const SILENT_EN: &str = "The session log still does not say where this copy is, so nothing started on its own. Inser reads it again when this tab is shown again.";
        const SILENT_FR: &str = "Le journal de la session ne dit toujours pas où se trouve cette copie : rien n’est parti seul. Inser le relit quand cet onglet est de nouveau affiché.";
        let f = panel_tests::Fixture::new(cx, 1400.0, 800.0);
        let id = panel_tests::FIRST;
        f.mock.set_override("harness_journal", Some(std::sync::Arc::new(|params: serde_json::Value, m: &inser_agents::harness::mock::MockHarness| {
            if params["kind"] == "task.created" {
                return Box::pin(async { Ok(serde_json::json!([])) });
            }
            m.real_call("harness_journal", params)
        })));
        let actions = cx.update(|cx| {
            let actions = cx.new(|_| ProjectActions::new(Rc::new(UnavailableHost)));
            actions.update(cx, |a, _| a.panels.insert(id.into(), PanelState::Silent));
            ProjectActions::set_global(cx, actions.clone());
            ReviewTabs::global(cx).update(cx, |t, cx| t.open_terminal(id, cx));
            actions
        });
        // Une relecture du panneau d'actions le fait passer par `Loading` (d'autres vues lisent
        // aussi `task.created` : le dossier du terminal, par exemple).
        let rereads = Rc::new(Cell::new(0_usize));
        let seen = rereads.clone();
        cx.update(|cx| {
            cx.observe(&actions, move |a, cx| {
                if matches!(a.read(cx).panels.get(id), Some(PanelState::Loading)) {
                    seen.set(seen.get() + 1);
                }
            })
            .detach()
        });
        let column = |cx: &mut gpui_kit::TestAppContext, open: bool| {
            f.store.update(cx, |s, cx| s.set_context_open(open, cx));
            f.settle(cx);
            f.settle(cx);
        };
        let reads = || rereads.get();
        let error = |cx: &mut gpui_kit::TestAppContext, language: Language| {
            cx.update_window(f.window, |_, w, cx| {
                with_language(language, || {
                    w.render_frame(cx);
                    w.try_find("project-actions-error").and_then(|n| n.label().map(str::to_string))
                })
            })
            .unwrap()
        };
        column(cx, true);
        let active = cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs(id).open[ReviewTabs::global(cx).read(cx).tabs(id).active].clone());
        assert!(matches!(active, ReviewTab::Terminal { .. }), "{active:?}");
        let first = reads();
        assert!(first >= 1, "la première vue relit le journal");
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get(id).cloned()), Some(PanelState::Silent));
        assert_eq!(error(cx, Language::English).as_deref(), Some(SILENT_EN));
        assert_eq!(error(cx, Language::French).as_deref(), Some(SILENT_FR));

        column(cx, false);
        assert!(cx.update_window(f.window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find("agents-context").is_none()
        })
        .unwrap(), "colonne masquée");
        assert_eq!(reads(), first, "colonne masquée : aucune lecture");

        column(cx, true);
        assert_eq!(reads(), first + 1, "colonne réaffichée, même onglet Terminal : le journal est relu");
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get(id).cloned()), Some(PanelState::Silent));
        assert_eq!(error(cx, Language::English).as_deref(), Some(SILENT_EN));
        assert_eq!(error(cx, Language::French).as_deref(), Some(SILENT_FR));
    }
}
