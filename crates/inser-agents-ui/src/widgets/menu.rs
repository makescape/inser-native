//! Menu du fil (`thread/Menu.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié.
//! Apparence de ui/menu.tsx (MenuPopup « dropdown-glass », MenuItem), sans Base UI.
//!
//! Menu ancré au-dessus (ou au-dessous) de son déclencheur : Échap ou un clic dehors le ferment,
//! les flèches parcourent ses éléments (en boucle), Entrée choisit, le focus revient au
//! déclencheur. La vue propriétaire garde un [`MenuState`] et pose le [`MenuPopup`] dans un
//! conteneur qui enveloppe le déclencheur.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, BoxShadow, Bounds, ClickEvent, Context, Anchor as Corner, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseDownEvent, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div,
    ScrollHandle, point, px,
};

use inser_core::i18n::tr;
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Les bornes du déclencheur d'un menu, relevées à chaque peinture.
///
/// Un appui sur le déclencheur tombe hors du menu : le fermer là, c'est le voir rouvert par le
/// clic qui suit sur ce même déclencheur. Le « clic dehors » épargne donc le déclencheur, dont
/// le clic referme lui-même le menu (bascule).
pub(crate) type TriggerBounds = Rc<Cell<Bounds<Pixels>>>;

/// La couche, posée dans le conteneur qui enveloppe le déclencheur, qui en relève les bornes et
/// porte l'ancre du menu. Sans zone de frappe : la souris atteint le déclencheur dessous.
pub(crate) fn trigger_layer(bounds: TriggerBounds) -> gpui_kit::Div {
    div().absolute().inset_0().child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
}

/// Côté du menu par rapport au déclencheur.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuSide {
    #[default]
    Top,
    Bottom,
}

/// Alignement sur le déclencheur : son début ou sa fin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuAlign {
    Start,
    #[default]
    End,
}

/// Ce que fait une touche dans un menu ouvert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Close,
    Step(isize),
    Activate,
}

/// Clavier d'un menu : Échap ou Tab ferme, ↓/→ suivant, ↑/← précédent, Entrée ou Espace choisit.
pub fn menu_key(key: &str) -> Option<MenuKey> {
    match key {
        "escape" | "tab" => Some(MenuKey::Close),
        "down" | "right" => Some(MenuKey::Step(1)),
        "up" | "left" => Some(MenuKey::Step(-1)),
        "enter" | "space" => Some(MenuKey::Activate),
        _ => None,
    }
}

/// L'élément suivant (en boucle) parmi ceux qui ne sont pas désactivés.
pub fn step_index(enabled: &[bool], current: Option<usize>, step: isize) -> Option<usize> {
    let n = enabled.len() as isize;
    if n == 0 || !enabled.iter().any(|e| *e) {
        return None;
    }
    let mut at = match current {
        Some(i) => i as isize,
        None if step > 0 => -1,
        None => n,
    };
    for _ in 0..n {
        at = (at + step).rem_euclid(n);
        if enabled[at as usize] {
            return Some(at as usize);
        }
    }
    None
}

/// Le premier élément focalisé à l'ouverture : celui qui est coché, sinon le premier actif.
pub fn initial_index(enabled: &[bool], checked: Option<usize>) -> Option<usize> {
    checked.filter(|i| enabled.get(*i).copied().unwrap_or(false)).or_else(|| enabled.iter().position(|e| *e))
}

/// Les menus peuvent rester affichés après une demande de focus adressée au fil.
/// Ne retenir ni leur vue ni leur fenêtre. Le chemin de focus du dernier rendu
/// détermine à quel fil appartient le menu au moment de la touche.
#[derive(Default)]
struct OpenMenus(Vec<gpui_kit::WeakEntity<MenuState>>);

impl gpui_kit::Global for OpenMenus {}

/// L'état d'un menu dans sa vue : ouvert, élément en surbrillance, focus.
pub struct MenuState {
    pub open: bool,
    pub active: Option<usize>,
    pub focus: FocusHandle,
    previous: Option<FocusHandle>,
}

impl MenuState {
    pub fn new(cx: &mut App) -> Self {
        Self { open: false, active: None, focus: cx.focus_handle(), previous: None }
    }

    pub(crate) fn open_popup(&mut self, active: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(active, window, cx);
        let menu = cx.weak_entity();
        let menus = &mut cx.default_global::<OpenMenus>().0;
        menus.retain(|m| m.entity_id() != menu.entity_id() && m.upgrade().is_some());
        menus.push(menu);
        cx.notify();
    }

    pub(crate) fn toggle_popup(&mut self, active: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(None, window, cx);
            cx.notify();
        } else {
            self.open_popup(active, window, cx);
        }
    }

    pub(crate) fn dismiss_in(owner: &FocusHandle, window: &mut Window, cx: &mut App) -> bool {
        let Some(menus) = cx.try_global::<OpenMenus>() else { return false };
        let Some(menu) = menus.0.iter().rev().filter_map(|m| m.upgrade()).find(|menu| {
            let state = menu.read(cx);
            state.open && owner.contains(&state.focus, window)
        }) else { return false };
        menu.update(cx, |m, cx| {
            m.close(None, window, cx);
            cx.notify();
        });
        true
    }

    /// Ouvre le menu sur `active` et lui donne le focus.
    pub fn open(&mut self, active: Option<usize>, window: &mut Window, cx: &mut App) {
        if !self.open {
            self.previous = window.focused(cx);
        }
        self.open = true;
        self.active = active;
        window.focus(&self.focus, cx);
    }

    /// Sans cible explicite, rend le clavier à son propriétaire initial sauf si un clic
    /// a déjà donné le focus à un autre champ.
    pub fn close(&mut self, refocus: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
        self.open = false;
        self.active = None;
        let previous = self.previous.take();
        if let Some(trigger) = refocus.or_else(|| previous.as_ref().filter(|_| self.focus.is_focused(window))) {
            window.focus(trigger, cx);
        }
    }

    pub fn toggle(&mut self, active: Option<usize>, window: &mut Window, cx: &mut App) {
        if self.open {
            self.close(None, window, cx);
        } else {
            self.open(active, window, cx);
        }
    }
}

type KeyHandler = Rc<dyn Fn(MenuKey, &mut Window, &mut App)>;

/// Le menu (« th-menu ») : verre du fil, filet `foreground` à 10 %, ombre douce. À poser comme
/// enfant d'un conteneur qui enveloppe le déclencheur (il s'ancre à ce conteneur).
#[derive(IntoElement)]
pub struct MenuPopup {
    id: ElementId,
    items_id: SharedString,
    label: SharedString,
    side: MenuSide,
    align: MenuAlign,
    width: Option<Pixels>,
    max_height: Option<Pixels>,
    active_index: Option<usize>,
    focus: Option<FocusHandle>,
    on_key: Option<KeyHandler>,
    on_close: Option<KeyHandler>,
    children: Vec<AnyElement>,
}

impl MenuPopup {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        Self {
            id: id.into(),
            items_id: format!("{label}-items").into(),
            label,
            side: MenuSide::Top,
            align: MenuAlign::End,
            width: None,
            max_height: None,
            active_index: None,
            focus: None,
            on_key: None,
            on_close: None,
            children: Vec::new(),
        }
    }

    /// La liste garde son identifiant historique dans les deux langues.
    pub fn localized(id: impl Into<ElementId>, english: &'static str, french: &'static str) -> Self {
        Self { label: tr(english, french).into(), ..Self::new(id, french) }
    }

    pub fn side(mut self, side: MenuSide) -> Self {
        self.side = side;
        self
    }

    pub fn align(mut self, align: MenuAlign) -> Self {
        self.align = align;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// La ligne choisie au clavier doit rester visible sans annuler le défilement à la souris.
    pub fn active_index(mut self, index: Option<usize>) -> Self {
        self.active_index = index;
        self
    }

    /// Le focus du menu (celui de son [`MenuState`]) : il reçoit le clavier.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Flèches, Entrée, Échap.
    pub fn on_key(mut self, f: impl Fn(MenuKey, &mut Window, &mut App) + 'static) -> Self {
        self.on_key = Some(Rc::new(f));
        self
    }

    /// Clic dehors (et Échap si `on_key` ne le traite pas).
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(move |_, w, cx| f(w, cx)));
        self
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }
}

impl ParentElement for MenuPopup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Le cadre « th-menu » : à réutiliser pour une liste flottante du fil (mentions).
pub fn menu_surface(th: &ThreadTheme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(8.0))
        .bg(gpui_kit::Rgba { a: 0.98, ..th.popover })
        .border_1()
        .border_color(alpha(th.foreground, 0.10))
        .text_color(th.foreground)
        .shadow(vec![BoxShadow {
            color: th.shadow.into(),
            offset: point(px(0.0), px(18.0)),
            blur_radius: px(44.0),
            spread_radius: px(-18.0),
            inset: false,
        }])
}

impl RenderOnce for MenuPopup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let viewport = window.viewport_size();
        let max_height = viewport.height - px(24.0);
        let state = window.use_keyed_state(SharedString::from(format!("{:?}-scroll", self.id)), cx, |_, _| {
            (ScrollHandle::new(), Cell::new(None))
        });
        let (scroll, previous) = state.read(cx);
        if previous.replace(self.active_index) != self.active_index {
            scroll.scroll_to_item(self.active_index.unwrap_or(0));
        }
        let corner = match (self.side, self.align) {
            (MenuSide::Top, MenuAlign::Start) => Corner::BottomLeft,
            (MenuSide::Top, MenuAlign::End) => Corner::BottomRight,
            (MenuSide::Bottom, MenuAlign::Start) => Corner::TopLeft,
            (MenuSide::Bottom, MenuAlign::End) => Corner::TopRight,
        };
        let gap = px(4.0);
        let offset = match self.side {
            MenuSide::Top => point(px(0.0), -gap),
            MenuSide::Bottom => point(px(0.0), gap),
        };
        let on_key = self.on_key.clone();
        let on_close_key = self.on_close.clone();
        let on_close_out = self.on_close.clone();
        let trigger = TriggerBounds::default();
        let over_trigger = trigger.clone();
        let popup = menu_surface(&th)
            .id(self.id)
            .role(gpui_kit::Role::Menu)
            .aria_label(self.label)
            .when_some(self.width, |d, w| d.w(w.min(viewport.width - px(16.0))))
            .when_some(self.focus.as_ref(), |d, f| d.key_context("AgentsOverlay AgentsMenu").track_focus(f))
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                let Some(key) = menu_key(&e.keystroke.key) else { return };
                cx.stop_propagation();
                if let Some(f) = &on_key {
                    f(key, window, cx);
                } else if key == MenuKey::Close
                    && let Some(f) = &on_close_key
                {
                    f(key, window, cx);
                }
            })
            .on_mouse_down_out(move |e: &MouseDownEvent, window, cx| {
                if over_trigger.get().contains(&e.position) {
                    return;
                }
                if let Some(f) = &on_close_out {
                    f(MenuKey::Close, window, cx);
                }
            })
            .child(
                div()
                    .id(self.items_id)
                    .w_full()
                    .p(px(4.0))
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .max_h(self.max_height.unwrap_or(max_height).min(max_height))
                    .children(self.children),
            );
        // Le point d'ancrage : le coin du conteneur du déclencheur.
        let anchor = div().absolute().size_0().map(|d| match self.side {
            MenuSide::Top => d.top_0(),
            MenuSide::Bottom => d.bottom_0(),
        });
        let anchor = match self.align {
            MenuAlign::Start => anchor.left_0(),
            MenuAlign::End => anchor.right_0(),
        };
        trigger_layer(trigger)
            .child(anchor.child(deferred(anchored().anchor(corner).offset(offset).snap_to_window_with_margin(px(8.0)).child(popup)).with_priority(2)))
    }
}

type OnSelect = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Élément d'un menu du fil (« th-menu-item ») : 28 px au moins, survol `th-accent`.
#[derive(IntoElement)]
pub struct MenuItem {
    id: ElementId,
    active: bool,
    checked: bool,
    disabled: bool,
    title: Option<SharedString>,
    name: Option<SharedString>,
    on_select: Option<OnSelect>,
    children: Vec<AnyElement>,
}

impl MenuItem {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), active: false, checked: false, disabled: false, title: None, name: None, on_select: None, children: Vec::new() }
    }

    /// Nom accessible : le contenu est fait d'enfants libres, que l'arbre d'accessibilité ne
    /// lit pas. Sans lui, l'élément n'a pour nom que son info-bulle, s'il en a une.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// En surbrillance (clavier).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Option choisie (`bg-th-accent` permanent).
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn on_select(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Box::new(f));
        self
    }
}

impl ParentElement for MenuItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for MenuItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let hover = th.accent;
        div()
            .id(self.id)
            .role(gpui_kit::Role::MenuItem)
            // Le menu de mentions dépend du focus du champ jusqu'au clic complet.
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default())
            .aria_selected(self.checked)
            .when_some(self.name.or_else(|| self.title.clone()), |d, name| d.aria_label(name))
            .flex()
            .w_full()
            .min_h(th.rem(1.75))
            .items_center()
            .gap(px(8.0))
            .rounded(px(2.0))
            .px(px(8.0))
            .py(px(4.0))
            .th_role(typography::MENU_ITEM, &th)
            .text_color(th.foreground)
            .when(self.checked || self.active, |d| d.bg(hover))
            .when(self.disabled, |d| d.opacity(0.5).a11y_synthetic_children(|builder| builder.parent_node().set_disabled()))
            .when(!self.disabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .when_some(self.title, |d, title| {
                d.tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            })
            .when_some(self.on_select.filter(|_| !self.disabled), |d, f| d.on_click(f))
            .children(self.children)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleches_en_boucle_sans_les_desactives() {
        let enabled = [true, false, true, true];
        assert_eq!(step_index(&enabled, None, 1), Some(0));
        assert_eq!(step_index(&enabled, None, -1), Some(3));
        assert_eq!(step_index(&enabled, Some(0), 1), Some(2));
        assert_eq!(step_index(&enabled, Some(3), 1), Some(0));
        assert_eq!(step_index(&enabled, Some(2), -1), Some(0));
        assert_eq!(step_index(&[false, false], None, 1), None);
        assert_eq!(step_index(&[], None, 1), None);
    }

    #[test]
    fn ouverture_sur_l_element_coche() {
        assert_eq!(initial_index(&[true, true, true], Some(2)), Some(2));
        assert_eq!(initial_index(&[false, true], None), Some(1));
        assert_eq!(initial_index(&[true, false], Some(1)), Some(0));
    }

    #[test]
    fn touches() {
        assert_eq!(menu_key("escape"), Some(MenuKey::Close));
        assert_eq!(menu_key("right"), Some(MenuKey::Step(1)));
        assert_eq!(menu_key("up"), Some(MenuKey::Step(-1)));
        assert_eq!(menu_key("enter"), Some(MenuKey::Activate));
        assert_eq!(menu_key("a"), None);
    }
}
