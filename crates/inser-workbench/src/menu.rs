//! Menu flottant (shell/Menu.tsx) : `raised`, `shadow-float`, éléments de 28 px, posé à côté
//! de son déclencheur ou au point d'un clic droit, gardé dans la fenêtre. Le focus va au menu ;
//! ↑↓ parcourent, → ouvre un sous-menu, ← le referme, une lettre choisit son élément, Entrée
//! valide, Échap ferme (`DismissEvent`) et rend le focus à ce qui l'avait (comme un élément
//! choisi), un clic ailleurs ferme.
//!
//! ```ignore
//! let menu = cx.new(|cx| Menu::new("Ajouter un dossier", items, window, cx));
//! cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| { this.menu = None; cx.notify() }).detach();
//! // dans render :
//! .children(self.menu.clone().map(|m| menu_popup(m, position, MenuPlacement::BelowEnd)))
//! ```

use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, Context, DismissEvent, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, px,
};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{Lucide, floating};

pub type MenuRun = Rc<dyn Fn(&mut Window, &mut App)>;

/// Un élément de menu.
#[derive(Clone)]
pub enum MenuItem {
    Action {
        label: SharedString,
        run: MenuRun,
        icon: Option<Lucide>,
        disabled: bool,
        title: Option<SharedString>,
        /// Lettre qui choisit l'élément menu ouvert, affichée à droite.
        shortcut: Option<char>,
        /// Ce que l'élément précise, affiché à droite (une heure).
        hint: Option<SharedString>,
        /// Action destructrice : en rouge.
        danger: bool,
    },
    /// Sous-menu : → ou le survol l'ouvre, ← ou Échap le referme.
    Submenu { label: SharedString, items: Vec<MenuItem>, icon: Option<Lucide>, disabled: bool, title: Option<SharedString> },
    Heading(SharedString),
    Separator,
}

impl MenuItem {
    pub fn action(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Action { label: label.into(), run: Rc::new(run), icon: None, disabled: false, title: None, shortcut: None, hint: None, danger: false }
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self::Submenu { label: label.into(), items, icon: None, disabled: false, title: None }
    }

    pub fn icon(mut self, lucide: Lucide) -> Self {
        match &mut self {
            Self::Action { icon, .. } | Self::Submenu { icon, .. } => *icon = Some(lucide),
            _ => {}
        }
        self
    }

    pub fn disabled(mut self, value: bool) -> Self {
        match &mut self {
            Self::Action { disabled, .. } | Self::Submenu { disabled, .. } => *disabled = value,
            _ => {}
        }
        self
    }

    pub fn shortcut(mut self, letter: char) -> Self {
        if let Self::Action { shortcut, .. } = &mut self {
            *shortcut = Some(letter.to_ascii_uppercase());
        }
        self
    }

    /// Une précision à droite du libellé ; vide, rien.
    pub fn hint(mut self, text: impl Into<SharedString>) -> Self {
        if let Self::Action { hint, .. } = &mut self {
            *hint = Some(text.into()).filter(|text| !text.is_empty());
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let Self::Action { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn title(mut self, text: impl Into<SharedString>) -> Self {
        if let Self::Action { title, .. } | Self::Submenu { title, .. } = &mut self {
            *title = Some(text.into());
        }
        self
    }

    fn is_entry(&self) -> bool {
        matches!(self, Self::Action { disabled: false, .. } | Self::Submenu { disabled: false, .. })
    }
}

/// Indices des éléments actifs (ni titre, ni filet, ni désactivé).
pub fn entries(items: &[MenuItem]) -> Vec<usize> {
    items.iter().enumerate().filter(|(_, i)| i.is_entry()).map(|(ix, _)| ix).collect()
}

/// Élément suivant (`step` = ±1) dans la liste des éléments actifs, en boucle.
pub fn step_entry(items: &[MenuItem], current: Option<usize>, step: isize) -> Option<usize> {
    let list = entries(items);
    if list.is_empty() {
        return None;
    }
    let pos = current.and_then(|c| list.iter().position(|i| *i == c));
    let n = list.len() as isize;
    let next = match pos {
        Some(p) => (p as isize + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    Some(list[next as usize])
}

/// Élément actif dont la lettre est `key`.
pub fn entry_for_letter(items: &[MenuItem], key: char) -> Option<usize> {
    let key = key.to_ascii_uppercase();
    entries(items).into_iter().find(|ix| matches!(&items[*ix], MenuItem::Action { shortcut: Some(s), .. } if *s == key))
}

pub struct Menu {
    label: SharedString,
    items: Vec<MenuItem>,
    highlighted: Option<usize>,
    /// Sous-menu ouvert, et son élément en surbrillance.
    sub: Option<(usize, Option<usize>)>,
    focus: FocusHandle,
    /// Focus d'avant l'ouverture : Échap ou un élément choisi l'y rendent.
    previous: Option<FocusHandle>,
}

impl EventEmitter<DismissEvent> for Menu {}

impl Menu {
    pub fn new(label: impl Into<SharedString>, items: Vec<MenuItem>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let previous = window.focused(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let highlighted = step_entry(&items, None, 1);
        Self { label: label.into(), items, highlighted, sub: None, focus, previous }
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Fermé, le focus rendu à ce qui l'avait avant l'ouverture.
    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        if let Some(prev) = self.previous.take() {
            window.focus(&prev, cx);
        }
    }

    fn pick(&mut self, run: MenuRun, window: &mut Window, cx: &mut Context<Self>) {
        self.done(window, cx);
        run(window, cx);
    }

    fn activate(&mut self, ix: usize, nested: bool, window: &mut Window, cx: &mut Context<Self>) {
        let item = if nested {
            let Some((sub, _)) = self.sub else { return };
            match &self.items[sub] {
                MenuItem::Submenu { items, .. } => items.get(ix).cloned(),
                _ => None,
            }
        } else {
            self.items.get(ix).cloned()
        };
        match item {
            Some(MenuItem::Action { run, disabled: false, .. }) => self.pick(run, window, cx),
            Some(MenuItem::Submenu { items, disabled: false, .. }) if !nested => {
                let open = self.sub.is_some_and(|(s, _)| s == ix);
                self.sub = if open { None } else { Some((ix, step_entry(&items, None, 1))) };
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let m = &e.keystroke.modifiers;
        let sub_items: Option<Vec<MenuItem>> = self.sub.and_then(|(s, _)| match &self.items[s] {
            MenuItem::Submenu { items, .. } => Some(items.clone()),
            _ => None,
        });
        match key {
            "escape" => {
                if self.sub.is_some() {
                    self.sub = None;
                } else {
                    self.done(window, cx);
                }
            }
            "down" | "up" => {
                let step = if key == "down" { 1 } else { -1 };
                match (&mut self.sub, &sub_items) {
                    (Some((_, h)), Some(items)) => *h = step_entry(items, *h, step),
                    _ => self.highlighted = step_entry(&self.items, self.highlighted, step),
                }
            }
            "home" | "end" => {
                let pick = |list: Vec<usize>| if key == "home" { list.first().copied() } else { list.last().copied() };
                match (&mut self.sub, &sub_items) {
                    (Some((_, h)), Some(items)) => *h = pick(entries(items)),
                    _ => self.highlighted = pick(entries(&self.items)),
                }
            }
            "right" => {
                if let Some(ix) = self.highlighted
                    && let MenuItem::Submenu { items, disabled: false, .. } = &self.items[ix]
                {
                    self.sub = Some((ix, step_entry(items, None, 1)));
                }
            }
            "left" => self.sub = None,
            "enter" => match self.sub {
                Some((_, Some(h))) => return self.activate(h, true, window, cx),
                _ => {
                    if let Some(h) = self.highlighted {
                        return self.activate(h, false, window, cx);
                    }
                }
            },
            "tab" => self.close(cx),
            k if k.chars().count() == 1 && !m.control && !m.alt && !m.platform => {
                let c = k.chars().next().unwrap_or(' ');
                let (items, nested) = match &sub_items {
                    Some(items) => (items.as_slice(), true),
                    None => (self.items.as_slice(), false),
                };
                if let Some(ix) = entry_for_letter(items, c) {
                    return self.activate(ix, nested, window, cx);
                }
                return;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_items(&self, items: &[MenuItem], nested: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let highlighted = if nested { self.sub.and_then(|(_, h)| h) } else { self.highlighted };
        items
            .iter()
            .enumerate()
            .map(|(ix, item)| match item {
                MenuItem::Separator => div().mx(px(8.0)).my(px(4.0)).h(px(1.0)).bg(t.hairline).into_any_element(),
                MenuItem::Heading(text) => div()
                    .mx(px(4.0))
                    .h(px(24.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .truncate()
                    .text_role(typography::MENU_GROUP_LABEL, cx)
                    .text_color(t.fg_faint)
                    .child(text.clone())
                    .into_any_element(),
                MenuItem::Action { label, icon, disabled, title, shortcut, hint, danger, .. } => {
                    let row = self.row(ix, nested, label, *icon, *disabled, highlighted == Some(ix), cx)
                        .when(*danger && !*disabled, |d| d.text_color(t.diag_error))
                        .when_some(hint.clone(), |d, hint| d.child(div().flex_none().pl(px(16.0)).tabular_nums().text_color(t.fg_muted).child(hint)))
                        .when_some(*shortcut, |d, s| {
                            d.child(div().flex_none().pl(px(16.0)).text_role(typography::KBD, cx).text_color(t.fg_faint).child(s.to_string()))
                        })
                        .when_some(title.clone(), |d, title| d.tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx)));
                    row.test_support().into_any_element()
                }
                MenuItem::Submenu { label, icon, disabled, items, title } => {
                    let open = !nested && self.sub.is_some_and(|(s, _)| s == ix) && !*disabled;
                    let row = self
                        .row(ix, nested, label, *icon, *disabled, highlighted == Some(ix) || open, cx)
                        .aria_expanded(open)
                        .child(Icon::new(Lucide::ChevronRight).with_size(px(13.0)).text_color(t.fg_muted).flex_none())
                        .when_some(title.clone(), |d, title| d.tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx)));
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .child(row.test_support())
                        .when(open, |d| {
                            d.child(
                                div().absolute().top(px(-4.0)).left_full().ml(px(4.0)).child(
                                    floating(cx)
                                        .min_w(px(176.0))
                                        .max_w(px(320.0))
                                        .py(px(4.0))
                                        .flex()
                                        .flex_col()
                                        .children(self.render_items(items, true, cx)),
                                ),
                            )
                        })
                        .into_any_element()
                }
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        ix: usize,
        nested: bool,
        label: &SharedString,
        icon: Option<Lucide>,
        disabled: bool,
        highlighted: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let t = *cx.tokens();
        div()
            .id(ElementId::Name(format!("menu-{}-{ix}", if nested { "sub" } else { "top" }).into()))
            .role(gpui_kit::Role::MenuItem)
            .aria_label(label.clone())
            .mx(px(4.0))
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .text_role(typography::MENU_ITEM, cx)
            .when(disabled, |d| d.text_color(t.fg_faint))
            .when(!disabled, |d| {
                d.text_color(t.fg)
                    .cursor_pointer()
                    .when(highlighted, |d| d.bg(t.chrome_hover))
                    .hover(move |s| s.bg(t.chrome_hover))
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, nested, window, cx)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if !*hovered {
                            return;
                        }
                        if nested {
                            if let Some((_, h)) = &mut this.sub {
                                *h = Some(ix);
                            }
                        } else {
                            this.highlighted = Some(ix);
                            // Au premier niveau, le survol ouvre le sous-menu de l'élément et ferme celui d'un autre.
                            this.sub = match &this.items[ix] {
                                MenuItem::Submenu { items, disabled: false, .. } => Some((ix, step_entry(items, None, 1))),
                                _ => None,
                            };
                        }
                        cx.notify();
                    }))
            })
            .when_some(icon, |d, i| d.child(Icon::new(i).with_size(px(14.0)).flex_none()))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
    }
}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.items.clone();
        floating(cx)
            .id("menu")
            .test_support()
            .role(gpui_kit::Role::Menu)
            .key_context("InserMenu")
            .track_focus(&self.focus)
            .occlude()
            .max_w(px(320.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .text_role(typography::BODY, cx)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(self.render_items(&items, false, cx))
    }
}

/// Où poser le menu par rapport à `position` (coordonnées de la fenêtre).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuPlacement {
    /// Au-dessus, aligné à gauche (barre d'état) : `position` = coin haut gauche du déclencheur.
    AboveStart,
    /// En dessous, aligné à droite (en-tête de panneau) : `position` = coin bas droit du déclencheur.
    BelowEnd,
    /// Au point d'un clic droit.
    At,
}

/// Le menu posé dans la fenêtre, au-dessus de tout, à 8 px des bords au plus près.
pub fn menu_popup(menu: Entity<Menu>, position: Point<Pixels>, placement: MenuPlacement) -> impl IntoElement {
    let (corner, offset) = match placement {
        MenuPlacement::AboveStart => (Anchor::BottomLeft, gpui_kit::point(px(0.0), px(-6.0))),
        MenuPlacement::BelowEnd => (Anchor::TopRight, gpui_kit::point(px(0.0), px(4.0))),
        MenuPlacement::At => (Anchor::TopLeft, gpui_kit::point(px(0.0), px(0.0))),
    };
    // Largeur minimale de Menu.tsx : `min-w-60` au-dessus, `min-w-44` en dessous (panneau
    // latéral, plus étroit), `min-w-56` au point.
    let min_w = match placement {
        MenuPlacement::AboveStart => 240.0,
        MenuPlacement::BelowEnd => 176.0,
        MenuPlacement::At => 224.0,
    };
    let body = div().flex().flex_col().min_w(px(min_w)).max_w(px(320.0)).child(menu);
    deferred(anchored().position(position).offset(offset).anchor(corner).snap_to_window_with_margin(px(8.0)).child(body))
        .with_priority(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<MenuItem> {
        vec![
            MenuItem::Heading("Titre".into()),
            MenuItem::action("Ouvrir", |_, _| {}).shortcut('o'),
            MenuItem::Separator,
            MenuItem::action("Désactivé", |_, _| {}).disabled(true),
            MenuItem::submenu("Plus", vec![MenuItem::action("A", |_, _| {})]),
            MenuItem::action("Supprimer", |_, _| {}).danger().shortcut('S'),
        ]
    }

    #[test]
    fn parcours_des_elements_actifs_en_boucle() {
        let it = items();
        assert_eq!(entries(&it), [1, 4, 5]);
        assert_eq!(step_entry(&it, None, 1), Some(1));
        assert_eq!(step_entry(&it, None, -1), Some(5));
        assert_eq!(step_entry(&it, Some(1), 1), Some(4));
        assert_eq!(step_entry(&it, Some(5), 1), Some(1));
        assert_eq!(step_entry(&it, Some(1), -1), Some(5));
        assert_eq!(step_entry(&[MenuItem::Separator], None, 1), None);
    }

    #[test]
    fn lettre_choisit_son_element() {
        let it = items();
        assert_eq!(entry_for_letter(&it, 'o'), Some(1));
        assert_eq!(entry_for_letter(&it, 's'), Some(5));
        assert_eq!(entry_for_letter(&it, 'x'), None);
    }
}
