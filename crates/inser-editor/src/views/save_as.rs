//! « Enregistrer le workspace sous… » (features/workspaces/SaveAsDialog.tsx) : saisie du nom.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{App, AppContext, Entity, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::typography;
use inser_ui::primitives::{Lucide, dialog_description, dialog_layout, dialog_title, style_kit_dialog};

use super::common::icon;
use crate::store::EditorHandle;

/// Valide le nom ; `busy` empêche un second envoi (Entrée puis clic) pendant le premier.
fn submit(input: &Entity<InputState>, busy: &Rc<Cell<bool>>, window: &mut Window, cx: &mut App) {
    let name = input.read(cx).value().to_string();
    if name.trim().is_empty() || busy.get() {
        return;
    }
    busy.set(true);
    let ok = EditorHandle::get(cx).update(cx, |s, cx| s.save_as(&name, cx));
    if ok {
        window.close_dialog(cx);
    } else {
        busy.set(false);
        window.refresh();
    }
}

/// Le champ du nom, dans le cadre de gpui-component.
fn name_field(input: &Entity<InputState>, cx: &App) -> Input {
    inser_ui::field::framed_input(input, typography::INPUT, cx)
}

/// Ouvre le dialogue dans la fenêtre active (workspace enregistré seulement).
pub fn open(cx: &mut App) {
    let Some(store) = EditorHandle::try_get(cx) else { return };
    if store.read(cx).info.as_ref().and_then(|i| i.id).is_none() {
        return;
    }
    let current = store.read(cx).info.as_ref().and_then(|i| i.name.clone()).unwrap_or_default();
    let Some(window) = cx.active_window() else { return };
    window
        .update(cx, |_, window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(current.clone()));
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            let enter = input.clone();
            let busy = Rc::new(Cell::new(false));
            let enter_busy = busy.clone();
            let sub = cx.subscribe(&input, move |_: Entity<InputState>, ev: &InputEvent, cx| {
                let Some(w) = cx.active_window() else { return };
                match ev {
                    InputEvent::PressEnter { .. } => {
                        let (enter, busy) = (enter.clone(), enter_busy.clone());
                        w.update(cx, |_, window, cx| submit(&enter, &busy, window, cx)).ok();
                    }
                    // Le bouton « Enregistrer » suit la saisie (désactivé si le nom est vide).
                    InputEvent::Change => {
                        w.update(cx, |_, window, _| window.refresh()).ok();
                    }
                    _ => {}
                }
            });
            window.open_dialog(cx, move |dialog, _, cx| {
                let _keep = &sub;
                let t = *cx.tokens();
                let (ok_input, ok_busy) = (input.clone(), busy.clone());
                let disabled = input.read(cx).value().trim().is_empty() || busy.get();
                let head = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    // La place de la croix du dialogue.
                    .pr(px(24.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(icon(Lucide::Save, 16.0, t.fg_muted))
                            .child(dialog_title(tr("Save workspace as", "Enregistrer le workspace sous"), cx)),
                    )
                    .child(dialog_description(tr("This name appears in the title and recent workspaces.", "Nom du workspace, affiché dans le titre et les récents."), cx));
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .p(px(16.0))
                    .child(name_field(&input, cx))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("save-as-cancel")
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(tr("Cancel", "Annuler"))
                                    .flex()
                                    .items_center()
                                    .h(px(32.0))
                                    .px(px(12.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .text_color(t.fg_muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                                    .child(tr("Cancel", "Annuler"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                div()
                                    .id("save-as-ok")
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(tr("Save", "Enregistrer"))
                                    .flex()
                                    .items_center()
                                    .h(px(32.0))
                                    .px(px(12.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .bg(t.panel_active)
                                    .text_color(if disabled { t.fg_faint } else { t.fg })
                                    .when(!disabled, |d| {
                                        d.cursor_pointer()
                                            .hover(move |s| s.bg(t.chrome_hover))
                                            .on_click(move |_, window, cx| submit(&ok_input, &ok_busy, window, cx))
                                    })
                                    .child(tr("Save", "Enregistrer")),
                            ),
                    );
                style_kit_dialog(dialog, cx).w(px(420.0)).child(dialog_layout(head, body, cx))
            });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::InputState;
    use gpui_kit::{AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, div};

    struct Field(Entity<InputState>);

    impl Render for Field {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().p(gpui_kit::px(16.0)).child(super::name_field(&self.0, cx))
        }
    }

    /// Le champ de gpui-component (filet `input`) garde sa bordure au focus.
    #[gpui_kit::test]
    fn le_champ_du_nom_garde_sa_bordure_au_focus(cx: &mut TestAppContext) {
        let (window, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            gpui_kit::open_window(Default::default(), cx, |w, cx| {
                let input = cx.new(|cx| InputState::new(w, cx).default_value("Mon espace"));
                input.update(cx, |s, cx| s.focus(w, cx));
                cx.new(|_| Field(input))
            })
            .unwrap()
        });
        cx.update_window(window, |_, w, cx| inser_ui::assert_focus_keeps_borders!("Enregistrer sous", w, cx)).unwrap();
    }
}
