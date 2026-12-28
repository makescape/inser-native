//! Une même géométrie pour l'aperçu et le dépôt, y compris pendant le redimensionnement.

use super::{drag, registry};
use crate::pane_layout::PaneLayout;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Bounds, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Styled,
    Window, canvas, div, px,
};
use inser_agents::store::{AgentsStore, Layout, MAX_PANES, SessionEdge, View};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::metrics::GAP;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
#[cfg(any(target_os = "windows", target_os = "macos", test))]
use std::num::NonZeroIsize;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Zone {
    Main,
    Inbox(crate::session_list::InboxDrop),
    Pane { from: Option<usize>, to: usize, edge: Option<SessionEdge>, rect: Bounds<Pixels> },
    Tab(Option<usize>),
    Outside,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Target {
    pub window: AnyWindowHandle,
    pub zone: Zone,
}

/// Aux coins, le bord le plus proche l'emporte. Ne pas annoncer une division
/// qui ne laisserait la place qu'à une seule session à la fois.
fn edge(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<SessionEdge> {
    let relative = at - bounds.origin;
    let x = f32::from(relative.x);
    let y = f32::from(relative.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let horizontal = w >= 2. * crate::view::SPLIT_MIN_WIDTH + GAP;
    let vertical = h >= 2. * crate::view::SPLIT_MIN_HEIGHT + GAP;
    [
        (x, horizontal, SessionEdge::Left),
        (w - x, horizontal, SessionEdge::Right),
        (y, vertical, SessionEdge::Top),
        (h - y, vertical, SessionEdge::Bottom),
    ]
    .into_iter()
    .filter(|(dist, fits, _)| *fits && *dist >= 0. && *dist <= 96.)
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .map(|(_, _, side)| side)
}

/// Les bords orientent la disposition. Au centre, la poignée échange uniquement
/// les deux volets visés. Le même rectangle sert ensuite à dessiner l’aperçu.
fn main_zone(item: &drag::Item, from_main: bool, bounds: Bounds<Pixels>, at: Point<Pixels>, cx: &mut App) -> Option<Zone> {
    if super::main_blocked(cx) {
        return None;
    }
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    if s.view != View::Sessions || !bounds.contains(&at) {
        return (!from_main).then_some(Zone::Main);
    }
    let (index, grip) = match item {
        drag::Item::Draft { index, .. } | drag::Item::Task { grip: Some(index), .. } => (Some(*index), true),
        drag::Item::Task { id, grip: None } => (s.shown_panes().iter().position(|task| task == id.as_str()), false),
    };
    let from = index.and_then(|i| s.pane_order().iter().position(|&slot| slot == i));
    let local = at - bounds.origin;
    let header = crate::session_panes::header(cx);
    let count = s.pane_count();
    let current = PaneLayout::new(s.layout, count, bounds.size).with_left_ratio(s.pane_left_ratio);
    let hit = if current.tabs() { Some(s.active_position()) } else { current.hit(local) };
    // Le clic avec quelques pixels de mouvement et le dépôt sur une autre
    // poignée ne doivent jamais changer l’orientation.
    let on_grip = grip && hit.is_some_and(|i| {
        let p = local - current.rect(i).origin;
        p.y < px(header) && p.x < px(40.)
    });
    let keep_header = grip && s.layout == Layout::Cols && local.y < px(header)
        && (at.x - bounds.center().x).abs() > bounds.size.width * 0.2;
    let next_count = count + usize::from(from.is_none());
    if !on_grip && !keep_header && next_count <= MAX_PANES && next_count > 1
        && let Some(side) = edge(bounds, at)
    {
        let layout = side.layout();
        let next = PaneLayout::new(layout, next_count, bounds.size).with_left_ratio(s.pane_left_ratio);
        if !next.tabs() && (from.is_none() || layout != s.layout || !grip) {
            let to = next.hit(local).unwrap_or_else(|| match side {
                SessionEdge::Left | SessionEdge::Top => 0,
                SessionEdge::Bottom | SessionEdge::Right => next_count - 1,
            });
            return Some(Zone::Pane { from, to, edge: Some(side), rect: next.rect(to) });
        }
    }
    let to = hit?;
    if from == Some(to) || (from.is_some() && current.tabs()) {
        return None;
    }
    Some(Zone::Pane { from, to, edge: None, rect: current.rect(to) })
}

/// Une pile vide indique le bureau. Si un cadre d'inser est présent mais que
/// sa fenêtre au premier plan n'est pas identifiable, le dépôt est annulé.
#[cfg(any(target_os = "windows", target_os = "macos", test))]
fn windows_stack<T>(
    candidates: impl Iterator<Item = (T, Option<NonZeroIsize>)>,
    front: impl FnOnce() -> Option<NonZeroIsize>,
) -> Option<Vec<T>> {
    let mut candidates = candidates.peekable();
    if candidates.peek().is_none() {
        return Some(Vec::new());
    }
    let hit = front()?;
    let mut matching = candidates.filter_map(|(window, id)| (id == Some(hit)).then_some(window));
    let window = matching.next()?;
    matching.next().is_none().then(|| vec![window])
}

// La pile AppKit fournie par GPUI ne comprend pas les autres applications.
// Sous Windows, GPUI ne fournit pas l'ordre de la pile. Les fenêtres des tests
// en mémoire n'ont ni NSView ni HWND.
#[cfg(all(any(target_os = "windows", target_os = "macos"), not(test)))]
fn windows_at(point: Point<Pixels>, cx: &mut App) -> Option<Vec<(AnyWindowHandle, Point<Pixels>)>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[cfg(target_os = "macos")]
    let mtm = objc2::MainThreadMarker::new()?;
    #[cfg(target_os = "macos")]
    let height = cx.primary_display().map(|d| d.bounds().size.height);
    let candidates = cx.windows().into_iter().filter_map(|window| {
        window
            .update(cx, |_, w, cx| {
                #[cfg(target_os = "windows")]
                if !w.is_visible() {
                    return None;
                }
                let at = drag::local_point(w, cx, point)?;
                let handle = HasWindowHandle::window_handle(w).ok();
                let id = match handle.as_ref().map(|h| h.as_raw()) {
                    #[cfg(target_os = "windows")]
                    Some(RawWindowHandle::Win32(handle)) => Some(handle.hwnd),
                    #[cfg(target_os = "macos")]
                    Some(RawWindowHandle::AppKit(raw)) => {
                        // SAFETY: GPUI prête sa NSView pour la durée du handle. Nous
                        // sommes sur le thread principal et ne conservons que le numéro.
                        let view = unsafe { raw.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
                        let native = view.window()?;
                        // GPUI signale aussi comme invisible une fenêtre entièrement
                        // recouverte. Son cadre ne doit pas devenir une zone de détachement.
                        if !native.isVisible() || native.isMiniaturized() || !native.isOnActiveSpace() {
                            return None;
                        }
                        window_number(native.windowNumber())
                    }
                    _ => None,
                };
                Some(((window, at), id))
            })
            .ok()
            .flatten()
    });
    windows_stack(candidates, || {
        #[cfg(target_os = "windows")]
        {
            front_hwnd(point)
        }
        #[cfg(target_os = "macos")]
        {
            let (x, y) = appkit_point(point, height?);
            let at = objc2_foundation::NSPoint::new(x, y);
            window_number(objc2_app_kit::NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(at, 0, mtm))
        }
    })
}

// Le bureau est déjà en points, y compris sur Retina. L'axe vertical d'AppKit
// part du bas de l'écran principal, même si le pointeur est sur un autre écran.
#[cfg(any(target_os = "macos", test))]
fn appkit_point(point: Point<Pixels>, primary_height: Pixels) -> (f64, f64) {
    (point.x.to_f64(), primary_height.to_f64() - point.y.to_f64())
}

#[cfg(any(target_os = "macos", test))]
fn window_number(number: isize) -> Option<NonZeroIsize> {
    NonZeroIsize::new(number).filter(|n| n.get() > 0)
}

#[cfg(all(target_os = "windows", not(test)))]
fn front_hwnd(point: Point<Pixels>) -> Option<NonZeroIsize> {
    use std::ffi::c_void;

    #[repr(C)]
    struct PhysicalPoint {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn WindowFromPhysicalPoint(point: PhysicalPoint) -> *mut c_void;
        fn GetAncestor(hwnd: *mut c_void, flags: u32) -> *mut c_void;
    }

    const GA_ROOT: u32 = 2;
    let at = PhysicalPoint { x: f32::from(point.x).round() as i32, y: f32::from(point.y).round() as i32 };
    // SAFETY: POINT contient deux LONG signés, exprimés ici en pixels physiques.
    // Le HWND est opaque et n'est transmis à GetAncestor que s'il est non nul.
    let child = unsafe { WindowFromPhysicalPoint(at) };
    if child.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(child, GA_ROOT) };
    NonZeroIsize::new(root as isize)
}

pub(super) fn target(
    item: &drag::Item, source: AnyWindowHandle, point: Point<Pixels>,
    inbox: Option<&gpui_kit::Entity<crate::session_list::SessionList>>, cx: &mut App,
) -> Option<Target> {
    let set = registry(cx)?;
    #[cfg(all(any(target_os = "windows", target_os = "macos"), not(test)))]
    let hit = windows_at(point, cx)?.into_iter().next();
    #[cfg(not(all(any(target_os = "windows", target_os = "macos"), not(test))))]
    let hit = cx
        .window_stack()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let mut order = cx.windows();
            order.sort_by_key(|h| *h != source);
            order
        })
        .into_iter()
        .find_map(|window| {
            // Wayland ne communique pas l'origine réelle des fenêtres déplacées.
            // Une ancienne position ne doit jamais valoir acceptation du dépôt.
            if window != source && cx.compositor_name() == "Wayland" {
                return None;
            }
            let at = window
                .update(cx, |_, w, cx| {
                    if !w.is_visible() {
                        return None;
                    }
                    drag::local_point(w, cx, point)
                })
                .ok()??;
            Some((window, at))
        });
    if matches!(item, drag::Item::Draft { .. }) && hit.is_none_or(|(w, _)| w != source) {
        return None;
    }
    let Some((window, at)) = hit else { return Some(Target { window: source, zone: Zone::Outside }) };
    let r = set.read(cx);
    let zone = if window == r.main {
        let bounds = r.main_bounds.get();
        if source == window && !super::main_blocked(cx)
            && let Some(list) = inbox
            && let drag::Item::Task { id, grip: None } = item
            && let Some(target) = list.read(cx).inbox_target(id, at, cx)
        {
            Zone::Inbox(target)
        } else {
            main_zone(item, source == window, bounds, at, cx)?
        }
    } else {
        let (_, view) = r.windows.iter().find(|(h, _)| *h == window)?;
        let slot = view.read(cx).slot(at);
        if slot.is_none() && (source == window || at.y < px(inser_ui::metrics::TITLE_BAR)) {
            return None;
        }
        Zone::Tab(slot)
    };
    Some(Target { window, zone })
}

pub(super) fn current(window: &Window, cx: &App) -> Option<Zone> {
    registry(cx)?.read(cx).preview.filter(|t| t.window == window.window_handle()).map(|t| t.zone)
}

fn cue(zone: Zone, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let (icon, label) = match zone {
        Zone::Pane { from: Some(_), edge: Some(side), .. } => match side {
            SessionEdge::Left => (Lucide::Columns2, tr("Move left", "Déplacer à gauche")),
            SessionEdge::Right => (Lucide::Columns2, tr("Move right", "Déplacer à droite")),
            SessionEdge::Top => (Lucide::Rows2, tr("Move above", "Déplacer en haut")),
            SessionEdge::Bottom => (Lucide::Rows2, tr("Move below", "Déplacer en bas")),
        },
        Zone::Pane { edge: Some(SessionEdge::Left), .. } => (Lucide::Columns2, tr("Split left", "Diviser à gauche")),
        Zone::Pane { edge: Some(SessionEdge::Right), .. } => (Lucide::Columns2, tr("Split right", "Diviser à droite")),
        Zone::Pane { edge: Some(SessionEdge::Top), .. } => (Lucide::Rows2, tr("Split above", "Diviser en haut")),
        Zone::Pane { edge: Some(SessionEdge::Bottom), .. } => (Lucide::Rows2, tr("Split below", "Diviser en bas")),
        Zone::Pane { from: Some(_), .. } => {
            let stacked = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).layout == Layout::Rows);
            let icon = if stacked { Lucide::ArrowUpDown } else { Lucide::ArrowLeftRight };
            (icon, tr("Swap panes", "Échanger les volets"))
        }
        Zone::Main | Zone::Pane { .. } => (Lucide::PanelLeftOpen, tr("Open here", "Ouvrir ici")),
        Zone::Tab(None) => (Lucide::Plus, tr("Add as tab", "Ajouter comme onglet")),
        Zone::Inbox(_) | Zone::Tab(Some(_)) | Zone::Outside => return gpui_kit::Empty.into_any_element(),
    };
    div()
        .absolute()
        .map(|d| match zone {
            Zone::Pane { rect, .. } => d.left(rect.origin.x).top(rect.origin.y).w(rect.size.width).h(rect.size.height),
            _ => d.inset_0(),
        })
        .flex()
        .p(px(5.))
        .child(
            div()
                .id("agents-session-drop-preview")
                .test_support()
                .size_full()
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center()
                .bg(t.accent.opacity(0.10))
                .border_1()
                .border_color(t.accent.opacity(0.8))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(32.))
                        .px(px(12.))
                        .rounded_full()
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.accent_line)
                        .text_role(typography::TAB, cx)
                        .text_color(t.fg)
                        .child(Icon::new(icon).with_size(px(14.)))
                        .child(label),
                ),
        )
        .into_any_element()
}

/// Le rect mesuré exclut la liste des sessions et le panneau de contexte.
pub(crate) fn drop_surface(window: &Window, cx: &App) -> impl IntoElement {
    let primary = registry(cx).is_some_and(|set| set.read(cx).main == window.window_handle());
    div()
        .absolute()
        .inset_0()
        .when(primary, |d| {
            d.child(
                canvas(
                    |bounds, _, cx| {
                        if let Some(set) = registry(cx) {
                            set.read(cx).main_bounds.set(bounds);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        })
        .when_some(current(window, cx), |d, zone| d.child(cue(zone, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_garde_les_points_retina_et_le_decalage_des_ecrans() {
        let convert = |x, y| appkit_point(Point::new(px(x), px(y)), px(1117.));
        assert_eq!(convert(0., 0.), (0., 1117.));
        assert_eq!(convert(-123.5, -250.), (-123.5, 1367.));
        assert_eq!(convert(1840., 1300.5), (1840., -183.5));
    }

    #[test]
    fn appkit_annule_sous_une_autre_application_et_detache_hors_des_cadres() {
        let target = [("onglets", window_number(17))];
        let hit = |number| windows_stack(target.into_iter(), || window_number(number));
        assert_eq!(hit(17), Some(vec!["onglets"]));
        assert_eq!(hit(42), None);
        assert_eq!(hit(0), None);
        assert_eq!(hit(-1), None);
        assert_eq!(windows_stack::<&str>(std::iter::empty(), || window_number(42)), Some(vec![]));
    }

    #[test]
    fn windows_choisit_la_fenetre_au_pointeur_independamment_de_l_ordre_de_creation() {
        let a = ("a", NonZeroIsize::new(1));
        let b = ("b", NonZeroIsize::new(2));
        for hits in [[a, b], [b, a]] {
            assert_eq!(windows_stack(hits.into_iter(), || b.1), Some(vec!["b"]));
            assert_eq!(windows_stack(hits.into_iter(), || a.1), Some(vec!["a"]));
        }
    }

    #[test]
    fn windows_distingue_le_bureau_d_un_depot_ambigu_ou_masque() {
        let a = ("a", NonZeroIsize::new(1));
        assert_eq!(windows_stack([a].into_iter(), || None), None);
        assert_eq!(windows_stack([a].into_iter(), || NonZeroIsize::new(2)), None);
        assert_eq!(windows_stack([("inconnue", None)].into_iter(), || a.1), None);
        assert_eq!(windows_stack([a, ("b", a.1)].into_iter(), || a.1), None);
        assert_eq!(windows_stack::<&str>(std::iter::empty(), || unreachable!()), Some(vec![]));
    }
}
