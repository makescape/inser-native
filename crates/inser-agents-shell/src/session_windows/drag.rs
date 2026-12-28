//! AppKit remet le glisser à la fenêtre d'origine, y compris au-delà de ses bords.
//! Les fenêtres échangent un point du bureau, en points sur macOS et Linux,
//! en pixels physiques sous Windows pour tenir compte des différences de DPI.

use std::cell::Cell;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DispatchPhase, DisplayId, Div, Entity, Global, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString,
    Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, canvas, div, px, size,
};
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, floating};
use inser_ui::typography::{self, Typography as _};

/// Les brouillons restent dans la fenêtre principale et gardent leur clé de rédaction.
#[derive(Clone)]
pub(crate) enum Item {
    Task { id: SharedString, grip: Option<usize> },
    Draft { slot: inser_agents::store::DraftSlot, index: usize },
}

#[derive(Clone)]
struct Session {
    item: Item,
    preview_title: Option<SharedString>,
    source: AnyWindowHandle,
    inbox: Option<WeakEntity<crate::session_list::SessionList>>,
}

struct Ghost {
    session: Session,
    epoch: u64,
    grab: Point<Pixels>,
    last: Cell<Option<Point<Pixels>>>,
}

impl Render for Ghost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI partage le fantôme entre les fenêtres, chacune a son propre dernier pointeur.
        if window.window_handle() != self.session.source {
            return gpui_kit::Empty.into_any_element();
        }
        // Les poignées n’affichent que la cible de dépôt, même si le pointeur
        // bouge de quelques points pendant un clic.
        let Some(title) = &self.session.preview_title else {
            return gpui_kit::Empty.into_any_element();
        };
        let t = *cx.tokens();
        floating(cx)
            .relative()
            .left(self.grab.x + px(12.))
            .top(self.grab.y + px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .max_w(px(256.))
            .px(px(9.))
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::TAB, cx)
            .text_color(t.fg)
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::MessageCircle).with_size(px(14.))))
            .child(div().min_w_0().truncate().child(title.clone()))
            .into_any_element()
    }
}

/// Seul GPUI garde le fantôme en vie. Un autre glisser (éditeur, fichier…) ne doit
/// jamais hériter de la session précédente, même après une interruption extérieure.
struct Active(WeakEntity<Ghost>);
impl Global for Active {}

fn active(cx: &App) -> Option<Entity<Ghost>> {
    if !cx.has_active_drag() {
        return None;
    }
    cx.try_global::<Active>()?.0.upgrade()
}

pub(crate) fn source(el: Stateful<Div>, task: String, title: String, window: &Window) -> Stateful<Div> {
    draggable(el, Item::Task { id: task.into(), grip: None }, Some(title.into()), window)
}

pub(crate) fn draggable<E: StatefulInteractiveElement>(
    el: E, item: Item, preview_title: Option<SharedString>, window: &Window,
) -> E {
    start(el, Session { item, preview_title, source: window.window_handle(), inbox: None })
}

pub(crate) fn inbox_card(
    el: Stateful<Div>, task: String, title: SharedString, window: &Window, list: WeakEntity<crate::session_list::SessionList>,
) -> Stateful<Div> {
    start(el, Session {
        item: Item::Task { id: task.into(), grip: None },
        preview_title: Some(title), source: window.window_handle(), inbox: Some(list),
    })
}

fn start<E: StatefulInteractiveElement>(el: E, session: Session) -> E {
    el.on_drag(session, |item, grab, window, cx| {
        let epoch = inser_agents::store::AgentsStore::global(cx).read(cx).epoch;
        let ghost = cx.new(|cx| {
            let this = cx.weak_entity();
            cx.on_release(move |_, cx| {
                if cx.try_global::<Active>().is_some_and(|active| active.0 == this) {
                    cx.remove_global::<Active>();
                    super::cancel_drag(cx);
                }
            })
            .detach();
            Ghost { session: item.clone(), epoch, grab, last: Cell::new(None) }
        });
        cx.set_global(Active(ghost.downgrade()));
        track(&ghost, window, window.mouse_position(), false, cx);
        ghost
    })
}

fn track(ghost: &Entity<Ghost>, window: &Window, local: Point<Pixels>, finished: bool, cx: &mut App) {
    let position = screen_point(window, cx, local);
    let state = ghost.read(cx);
    // macOS répète les déplacements à l'arrêt pour le défilement automatique.
    if !finished && state.last.replace(Some(position)) == Some(position) {
        return;
    }
    let item = state.session.item.clone();
    let source = state.session.source;
    let inbox = state.session.inbox.clone();
    let epoch = state.epoch;
    let expected = ghost.downgrade();
    if finished {
        cx.remove_global::<Active>();
    }
    // La fenêtre qui traite l'événement est temporairement retirée de l'App.
    cx.defer(move |cx| {
        if finished || cx.try_global::<Active>().is_some_and(|active| active.0 == expected) {
            if epoch == inser_agents::store::AgentsStore::global(cx).read(cx).epoch {
                super::track_drag(&item, source, position, finished, inbox.and_then(|list| list.upgrade()), cx);
            } else {
                super::cancel_drag(cx);
            }
        }
    });
}

fn cancel(ghost: &Entity<Ghost>, window: &mut Window, cx: &mut App) {
    let source = ghost.read(cx).session.source;
    cx.remove_global::<Active>();
    cx.stop_active_drag(window);
    super::cancel_drag(cx);
    // GPUI ne rafraîchit que la fenêtre de l'événement. Le fantôme reste
    // peint dans la source si le nouvel appui a eu lieu dans une autre fenêtre.
    if source != window.window_handle() {
        cx.defer(move |cx| {
            let _ = source.update(cx, |_, window, _| window.refresh());
        });
    }
}

/// Monté en permanence : un premier mouvement puis le relâchement peuvent arriver
/// dans la même image. La capture n'exige aucun survol d'une zone de la fenêtre.
pub(crate) fn capture() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            // Un menu natif peut absorber le relâchement. Le prochain appui est
            // un nouveau geste, dont GPUI ne crée le fantôme qu'au mouvement.
            window.on_mouse_event(|e: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && e.button == MouseButton::Left
                    && let Some(ghost) = active(cx)
                {
                    cancel(&ghost, window, cx);
                }
            });
            window.on_mouse_event(|e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(ghost) = active(cx) else { return };
                match e.pressed_button {
                    Some(MouseButton::Left) => track(&ghost, window, e.position, false, cx),
                    // Une autre fenêtre peut simplement signaler un survol
                    // pendant que la source conserve la capture du glisser.
                    None if ghost.read(cx).session.source == window.window_handle() => cancel(&ghost, window, cx),
                    _ => {}
                }
            });
            window.on_mouse_event(|e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && e.button == MouseButton::Left
                    && let Some(ghost) = active(cx)
                {
                    track(&ghost, window, e.position, true, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

pub(crate) fn init(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key == "escape"
            && let Some(ghost) = active(cx)
        {
            cancel(&ghost, window, cx);
            cx.stop_propagation();
        }
    })
    .detach();
    cx.on_window_closed(|cx, closed| {
        if active(cx).is_some_and(|ghost| ghost.read(cx).session.source.window_id() == closed) {
            cx.remove_global::<Active>();
            // GPUI demande une fenêtre à rafraîchir pour terminer un glisser.
            if let Some(other) = cx.windows().into_iter().find(|w| w.window_id() != closed) {
                let _ = other.update(cx, |_, window, cx| cx.stop_active_drag(window));
            }
            super::cancel_drag(cx);
        }
    })
    .detach();
}

/// Le pilote macOS remet des coordonnées locales à l'écran pour les fenêtres
/// comme pour la zone utile. CoreGraphics conserve le décalage entre les écrans.
#[cfg(target_os = "macos")]
fn screen_offset(id: DisplayId) -> Point<Pixels> {
    #[repr(C)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayBounds(display: u32) -> Rect;
    }

    let Ok(display) = u32::try_from(u64::from(id)) else { return Point::default() };
    // SAFETY: GPUI emploie le CGDirectDisplayID de cet écran. Sur macOS 64 bits,
    // CGRect contient quatre CGFloat (f64) consécutifs, renvoyés par valeur.
    let rect = unsafe { CGDisplayBounds(display) };
    if rect.width > 0. && rect.height > 0. && rect.x.is_finite() && rect.y.is_finite() {
        Point::new(px(rect.x as f32), px(rect.y as f32))
    } else {
        Point::default()
    }
}

#[cfg(not(target_os = "macos"))]
fn screen_offset(_: DisplayId) -> Point<Pixels> {
    Point::default()
}

// GPUI expose l'échelle de la fenêtre, mais pas celle d'un écran encore sans fenêtre.
// Employer le même DPI effectif que gpui-fast-windows pour ses rectangles logiques.
#[cfg(target_os = "windows")]
fn display_scale(id: DisplayId) -> Option<f32> {
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(monitor: *mut std::ffi::c_void, kind: i32, x: *mut u32, y: *mut u32) -> i32;
    }

    let monitor = u64::from(id) as *mut std::ffi::c_void;
    let (mut x, mut y) = (0, 0);
    // SAFETY: DisplayId contient le HMONITOR de GPUI. Les deux sorties de
    // MDT_EFFECTIVE_DPI (0) restent valides jusqu'au retour de l'appel.
    let result = unsafe { GetDpiForMonitor(monitor, 0, &mut x, &mut y) };
    (result >= 0 && x > 0 && x == y).then_some(x as f32 / 96.)
}

/// Sur Windows chaque pilote de fenêtre divise aussi l'origine par son propre
/// facteur DPI. Seuls les pixels physiques ont alors un repère commun au bureau.
/// Sur macOS les points restent logiques même entre écrans Retina et standard.
#[derive(Clone, Copy)]
struct Screen {
    offset: Point<Pixels>,
    scale: f32,
}

impl Screen {
    fn for_window(window: &Window, cx: &App) -> Self {
        let offset = if cfg!(target_os = "macos") {
            window.display(cx).map(|d| screen_offset(d.id())).unwrap_or_default()
        } else {
            Point::default()
        };
        let scale = if cfg!(target_os = "windows") { window.scale_factor() } else { 1. };
        Self { offset, scale }
    }

    fn desktop(self, point: Point<Pixels>) -> Point<Pixels> {
        self.offset + point * self.scale
    }

    fn logical(self, point: Point<Pixels>) -> Point<Pixels> {
        (point - self.offset) / self.scale
    }

    fn local(self, bounds: Bounds<Pixels>, point: Point<Pixels>) -> Option<Point<Pixels>> {
        let at = self.logical(point);
        bounds.contains(&at).then(|| at - bounds.origin)
    }
}

fn screen_point(window: &Window, cx: &App, local: Point<Pixels>) -> Point<Pixels> {
    Screen::for_window(window, cx).desktop(window.bounds().origin + local)
}

pub(super) fn local_point(window: &Window, cx: &App, point: Point<Pixels>) -> Option<Point<Pixels>> {
    Screen::for_window(window, cx).local(window.bounds(), point)
}

pub(crate) fn screen_bounds(window: &Window, cx: &App) -> Bounds<Pixels> {
    let screen = Screen::for_window(window, cx);
    window.bounds().map(|value| value * screen.scale) + screen.offset
}

fn place(at: Point<Pixels>, screen: Bounds<Pixels>, work: Bounds<Pixels>) -> Bounds<Pixels> {
    let dimensions = screen.size.map(|v| (v * 0.75).round()).max(&size(px(720.), px(480.))).min(&work.size);
    let origin = (at - dimensions.center()).map(|v| v.round());
    Bounds::new(origin.clamp(&work.origin, &(work.bottom_right() - Point::from(dimensions))), dimensions)
}

pub(crate) fn detached_bounds(at: Point<Pixels>, cx: &App) -> (Option<DisplayId>, Bounds<Pixels>) {
    let mut nearest = None;
    let mut distance = f64::INFINITY;
    for display in cx.displays() {
        let screen = display.bounds();
        if screen.is_empty() {
            continue;
        }
        // En cas de débranchement entre l'énumération et la lecture du DPI,
        // chercher l'écran restant le plus proche dans le repère du bureau.
        #[cfg(target_os = "windows")]
        let Some(scale) = display_scale(display.id()) else { continue };
        #[cfg(not(target_os = "windows"))]
        let scale = 1.;
        let coordinates = Screen { offset: screen_offset(display.id()), scale };
        let local = coordinates.logical(at);
        let work = display.visible_bounds();
        let work = if work.is_empty() { screen } else { work };
        let result = (Some(display.id()), place(local, screen, work));
        if screen.contains(&local) {
            return result;
        }
        // Un écran retiré en cours de glisser peut laisser le point hors du bureau.
        let closest = local.clamp(&screen.origin, &screen.bottom_right());
        let delta = (at - coordinates.desktop(closest)).magnitude();
        if delta < distance {
            nearest = Some(result);
            distance = delta;
        }
    }
    nearest.unwrap_or_else(|| (None, Bounds::centered(None, size(px(1280.), px(800.)), cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{InteractiveElement as _, TestAppContext, point};

    #[test]
    fn glisser_entre_fenetres_a_100_et_200_pour_cent_dans_les_deux_sens() {
        let left = Screen { offset: Point::default(), scale: 1. };
        let right = Screen { offset: Point::default(), scale: 2. };
        let a = Bounds::new(point(px(320.), px(160.)), size(px(1200.), px(720.)));
        let b = Bounds::new(point(px(1150.), px(100.)), size(px(800.), px(640.)));
        // Les cadres logiques se croisent, les fenêtres physiques sont disjointes.
        let at = left.desktop(a.origin + point(px(2280.), px(500.)));
        assert_eq!(left.local(a, at), None);
        assert_eq!(right.local(b, at), Some(point(px(150.), px(230.))));
        let back = right.desktop(b.origin + point(px(-510.), px(30.)));
        assert_eq!(right.local(b, back), None);
        assert_eq!(left.local(a, back), Some(point(px(960.), px(100.))));
    }

    #[test]
    fn placement_sur_ecran_a_150_pour_cent_a_gauche_du_bureau() {
        let source = Screen { offset: Point::default(), scale: 1.25 };
        let target = Screen { offset: Point::default(), scale: 1.5 };
        let screen = Bounds::new(point(px(-1600.), px(-200.)), size(px(1600.), px(1000.)));
        let at = source.desktop(point(px(-960.), px(360.)));
        let local = target.logical(at);
        assert_eq!(local, screen.center());
        let frame = place(local, screen, screen);
        assert_eq!(frame.size, size(px(1200.), px(750.)));
        assert_eq!(target.desktop(frame.center()), at);
        assert_eq!(target.local(screen, point(px(0.), px(100.))), None);
    }

    #[test]
    fn les_ecrans_mac_restent_en_points_avec_leur_decalage() {
        let display = Screen { offset: point(px(-1920.), px(-240.)), scale: 1. };
        let frame = Bounds::new(point(px(100.), px(60.)), size(px(1200.), px(720.)));
        let at = point(px(-1800.), px(-160.));
        assert_eq!(display.local(frame, at), Some(point(px(20.), px(20.))));
        assert_eq!(display.desktop(display.logical(at)), at);
    }

    #[test]
    fn detachement_en_points_logiques_sans_recouvrir_le_dock() {
        let screen = Bounds::new(Point::default(), size(px(1728.), px(1117.)));
        let work = Bounds::new(point(px(0.), px(32.)), size(px(1728.), px(1016.)));
        let at = point(px(864.), px(540.));
        let detached = place(at, screen, work);
        assert_eq!(detached.size, size(px(1296.), px(838.)));
        assert_eq!(detached.center(), at);
        assert_eq!(place(screen.origin, screen, work).origin, work.origin);
        assert_eq!(place(screen.bottom_right(), screen, work).bottom_right(), work.bottom_right());
    }

    #[test]
    fn petit_ecran_decale_et_point_hors_du_bureau() {
        let screen = Bounds::new(point(px(-700.), px(-100.)), size(px(700.), px(500.)));
        let work = Bounds::new(point(px(-670.), px(-80.)), size(px(670.), px(460.)));
        assert_eq!(place(point(px(2048.), px(1024.)), screen, work), work);
    }

    struct Sources;

    impl Render for Sources {
        fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .child(source(div().id("session").size(px(80.)), "s".into(), "Session".into(), w))
                .child(div().id("other").size(px(80.)).on_drag((), |_, _, _, cx| cx.new(|_| gpui_kit::Empty)))
                .child(capture())
        }
    }

    fn setup(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            init(cx);
        });
    }

    #[gpui_kit::test]
    fn seul_le_survol_sans_bouton_de_la_source_annule_un_glisser_de_session(cx: &mut TestAppContext) {
        setup(cx);
        let a = cx.add_window(|_, _| Sources);
        let b = cx.add_window(|_, _| Sources);
        let mut source = gpui_kit::VisualTestContext::from_window(a.into(), cx);
        let mut other = gpui_kit::VisualTestContext::from_window(b.into(), cx);
        cx.run_until_parked();

        for (x, session) in [(20., true), (100., false)] {
            let start = point(px(x), px(20.));
            let moved = start + point(px(16.), px(0.));
            source.simulate_mouse_down(start, MouseButton::Left, Default::default());
            source.simulate_mouse_move(moved, MouseButton::Left, Default::default());
            other.simulate_mouse_move(start, None, Default::default());
            cx.read(|cx| {
                assert!(cx.has_active_drag());
                assert_eq!(active(cx).is_some(), session);
            });
            source.simulate_mouse_move(moved, None, Default::default());
            cx.read(|cx| {
                assert_eq!(cx.has_active_drag(), !session);
                assert!(!cx.has_global::<Active>());
            });
            source.simulate_mouse_up(moved, MouseButton::Left, Default::default());
        }
    }

    #[gpui_kit::test]
    fn un_nouvel_appui_dans_une_autre_fenetre_remplace_le_glisser_orphelin(cx: &mut TestAppContext) {
        setup(cx);
        let a = cx.add_window(|_, _| Sources);
        let b = cx.add_window(|_, _| Sources);
        let mut source = gpui_kit::VisualTestContext::from_window(a.into(), cx);
        let mut other = gpui_kit::VisualTestContext::from_window(b.into(), cx);
        cx.run_until_parked();

        let start = point(px(20.), px(20.));
        let moved = point(px(40.), px(20.));
        let base = source.update(|w, _| w.painted_quads().len());
        source.simulate_mouse_down(start, MouseButton::Left, Default::default());
        source.simulate_mouse_move(moved, MouseButton::Left, Default::default());
        source.update(|w, _| assert!(w.painted_quads().len() > base));
        other.simulate_mouse_down(start, MouseButton::Left, Default::default());
        source.update(|w, cx| {
            assert!(!cx.has_active_drag());
            assert_eq!(w.painted_quads().len(), base);
        });
        other.simulate_mouse_move(moved, MouseButton::Left, Default::default());
        other.update(|w, cx| assert_eq!(active(cx).unwrap().read(cx).session.source, w.window_handle()));
        other.simulate_mouse_up(moved, MouseButton::Left, Default::default());
    }

    #[gpui_kit::test]
    fn fermer_la_source_libere_le_glisser_dans_les_autres_fenetres(cx: &mut TestAppContext) {
        setup(cx);
        let _other = cx.add_window(|_, _| gpui_kit::Empty);
        let (_, source) = cx.add_window_view(|_, _| Sources);
        source.run_until_parked();
        source.simulate_mouse_down(point(px(20.), px(20.)), MouseButton::Left, Default::default());
        source.simulate_mouse_move(point(px(40.), px(20.)), MouseButton::Left, Default::default());
        source.update(|w, cx| {
            assert!(active(cx).is_some());
            w.remove_window();
        });
        cx.read(|cx| {
            assert!(!cx.has_active_drag());
            assert!(!cx.has_global::<Active>());
        });
    }

    #[gpui_kit::test]
    fn echap_annule_uniquement_le_glisser_de_session(cx: &mut TestAppContext) {
        setup(cx);
        let (_, cx) = cx.add_window_view(|_, _| Sources);
        cx.run_until_parked();
        for (x, session) in [(20., true), (100., false)] {
            let start = point(px(x), px(20.));
            let end = point(px(-50.), px(20.));
            cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
            cx.simulate_mouse_move(start + point(px(16.), px(0.)), MouseButton::Left, Default::default());
            cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
            cx.update(|_, cx| {
                assert!(cx.has_active_drag());
                assert_eq!(active(cx).is_some(), session);
            });
            cx.simulate_keystrokes("escape");
            cx.update(|_, cx| assert_eq!(cx.has_active_drag(), !session));
            cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
            cx.update(|_, cx| assert!(!cx.has_global::<Active>()));
        }
    }
}
