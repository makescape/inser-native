//! Pile des notifications du mode Agents (`Toaster.tsx`, logique dans `inser_agents::toasts`), en
//! bas à droite : la plus récente en bas. Survol ou focus mettent les échéances en pause ; Échap
//! ferme celle qui a le focus (un clic ou Tab la lui donne). Le texte se sélectionne.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::toasts::{Tone, ToastsStore, activate_toast};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, floating, focus_ring_bordered};
use inser_ui::typography::{self, Typography as _};

/// L'icône et la teinte d'un ton.
pub fn tone_icon(tone: Tone, cx: &App) -> (Lucide, gpui_kit::Rgba) {
    let t = cx.tokens();
    match tone {
        Tone::Info => (Lucide::Info, t.diag_info),
        Tone::Success => (Lucide::CircleCheck, t.git_added),
        Tone::Warning => (Lucide::TriangleAlert, t.diag_warning),
        Tone::Error => (Lucide::CircleAlert, t.diag_error),
    }
}

/// La pile : à poser dans un conteneur `relative` (le corps du mode Agents).
pub struct Toaster {
    store: Entity<ToastsStore>,
    focus: FocusHandle,
    /// Le focus de chaque notification (par id) : Échap ferme celle qui l'a.
    items: Vec<(u64, FocusHandle)>,
    _observe: Subscription,
}

impl Toaster {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = ToastsStore::global(cx);
        let observe = cx.observe(&store, |this, store, cx| {
            // Une notification fermée part avec le pointeur qu'elle avait : la pause aussi.
            if store.read(cx).items().is_empty() && store.read(cx).hovered {
                this.store.update(cx, |s, cx| s.set_attention(Some(false), None, cx));
            }
            cx.notify();
        });
        Self { store, focus: cx.focus_handle(), items: Vec::new(), _observe: observe }
    }
}

impl Render for Toaster {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let items = self.store.read(cx).items().to_vec();
        let focused = self.focus.contains_focused(window, cx);
        if self.store.read(cx).focused != focused && !items.is_empty() {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |s, cx| s.set_attention(None, Some(focused), cx)));
        }
        if items.is_empty() {
            return div().id("agents-toaster").into_any_element();
        }
        let store = self.store.clone();
        // Un focus par notification, gardé tant qu'elle est là.
        self.items.retain(|(id, _)| items.iter().any(|t| t.id == *id));
        for toast in &items {
            if !self.items.iter().any(|(id, _)| *id == toast.id) {
                self.items.push((toast.id, cx.focus_handle().tab_stop(true)));
            }
        }
        let handles = self.items.clone();
        div()
            .id("agents-toaster")
            .track_focus(&self.focus)
            .absolute()
            .right(px(12.0))
            .bottom(px(12.0))
            // Une largeur donnée, pas un plafond : un bloc absolu plafonné garde la hauteur de
            // son texte mesuré sur toute la largeur de la fenêtre (une ligne), et un long
            // message, replié sur plusieurs lignes, débordait alors sous le bas de la fenêtre.
            .w(px(420.0))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(6.0))
            .on_hover(move |hovered, _, cx| {
                let hovered = *hovered;
                store.update(cx, |s, cx| s.set_attention(Some(hovered), None, cx));
            })
            .children(items.into_iter().map(|toast| {
                let (icon, color) = tone_icon(toast.tone, cx);
                let id = toast.id;
                let focus = handles.iter().find(|(i, _)| *i == id).map(|(_, f)| f.clone()).unwrap_or_else(|| cx.focus_handle());
                let store_keys = self.store.clone();
                let take = focus.clone();
                floating(cx)
                    .id(("toast", id))
                    .track_focus(&focus)
                    // Un clic sur la notification lui donne le focus (sa sélection, Échap).
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&take, cx))
                    .on_key_down(move |e: &KeyDownEvent, _, cx| {
                        if e.keystroke.key != "escape" {
                            return;
                        }
                        cx.stop_propagation();
                        store_keys.update(cx, |s, cx| s.dismiss(id, cx));
                    })
                    .flex()
                    .max_w_full()
                    .items_start()
                    .gap(px(8.0))
                    .py(px(6.0))
                    .pr(px(4.0))
                    .pl(px(10.0))
                    .child(div().mt(px(3.0)).flex_none().text_color(color).child(Icon::new(icon).with_size(px(14.0))))
                    .child(
                        div()
                            .id(("toast-message", id))
                            .test_support()
                            .role(gpui_kit::Role::Label)
                            .aria_label(toast.text.clone())
                            .min_w_0()
                            .py(px(1.0))
                            // Texte de la notification : corps 14 px sur 20 px.
                            .text_role(typography::ROW_TITLE, cx)
                            .text_color(t.fg)
                            .child(inser_ui::text::selectable_text(("toast-text", id), &toast.text)),
                    )
                    .when_some(toast.action.clone(), |d, action| {
                        d.child(
                            Button::new(("toast-action", id))
                                .accessibility_label(action.label.clone())
                                .h(px(24.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(t.hairline)
                                .px(px(8.0))
                                .text_role(typography::BUTTON_SM, cx)
                                .text_color(t.fg)
                                .cursor_pointer()
                                .focus_visible(move |s| s.shadow(vec![focus_ring_bordered(t.accent)]))
                                .hover(move |s| s.bg(t.chrome_hover))
                                .child(action.label.clone())
                                .on_click(move |_, _, cx| activate_toast(cx, id)),
                        )
                    })
                    .child(
                        inser_ui::primitives::IconButton::new(("toast-close", id), Lucide::X, tr("Dismiss notification", "Fermer la notification"))
                            .size(24.0)
                            .on_chrome()
                            .on_click({
                                let store = self.store.clone();
                                move |_, _, cx| store.update(cx, |s, cx| s.dismiss(id, cx))
                            }),
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, WindowOptions, test::TestWindowExt as _};
    use inser_agents::toasts::{ToastAction, ToastOptions, toast};
    use std::{cell::Cell, rc::Rc};

    #[gpui_kit::test]
    fn action_au_clavier_une_seule_fois(cx: &mut gpui_kit::TestAppContext) {
        let count = Rc::new(Cell::new(0));
        let (window, _toaster, id) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let (window, toaster) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                cx.new(|cx| Toaster::new(w, cx))
            }).unwrap();
            let calls = count.clone();
            let action = ToastAction::new("Copier", move |_| calls.set(calls.get() + 1));
            let id = toast(cx, "Commentaire annulé.", Tone::Warning, ToastOptions::action(action));
            (window, toaster, id)
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let button = ("toast-action", id);
            assert_eq!(w.find(button).label(), Some("Copier"));
            for _ in 0..4 {
                if w.find(button).focused() == Some(true) {
                    break;
                }
                w.press("tab", cx);
            }
            assert_eq!(w.find(button).focused(), Some(true));
            w.press("enter", cx);
            assert_eq!(count.get(), 1);
            assert!(w.try_find(button).is_none());
            activate_toast(cx, id);
            assert_eq!(count.get(), 1);
        }).unwrap();
    }
}
