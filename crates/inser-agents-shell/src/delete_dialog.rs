//! Confirmation de « Supprimer… » d'une session (`DeleteDialog.tsx`, lot 2, AC-2.4) : ce que
//! `harness_delete` efface et ce qui reste (`inser_agents::session_list::deletion_notice`), puis
//! l'appel. Fermée seulement sur la réponse : un refus du harness s'affiche tel quel et
//! « Réessayer » relance. Posée par `AgentsView` (dialogue global `Dialog::Delete`).

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::compose::drafts::{DraftsStore, is_empty_draft};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title, focus_ring_bordered, focus_ring_on_fill_bordered};
use inser_ui::typography::{self, Typography as _};

use crate::dialogs::Dialogs;

// La logique pure vit dans `inser_agents::session_list` (la page « Archivées » des réglages,
// crate en dessous de celle-ci, s'en sert aussi).
pub use inser_agents::session_list::{DeleteInfo, delete_confirm_label as confirm_label};

pub struct DeleteDialog {
    pub task_id: String,
    store: Entity<AgentsStore>,
    drafts: Entity<DraftsStore>,
    error: Option<String>,
    keys: ModalFocus,
    /// Annuler (focalisé à l'ouverture), puis Supprimer.
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
    _observe: [Subscription; 2],
}

impl DeleteDialog {
    pub fn new(task_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        let observe = [cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&drafts, |_, _, cx| cx.notify())];
        let keys = ModalFocus::new(window, cx);
        let cancel_focus = keys.close().clone();
        window.focus(&cancel_focus, cx);
        Self { task_id, store, drafts, error: None, keys, cancel_focus, confirm_focus: cx.focus_handle().tab_stop(true), _observe: observe }
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).deleting.contains(&self.task_id)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.busy(cx) {
            self.close(cx);
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.error = None;
        let id = self.task_id.clone();
        let task = self.store.update(cx, |s, cx| s.delete_session(&id, cx));
        cx.spawn(async move |this, cx| {
            let refused = task.await;
            this.update(cx, |this, cx| match refused {
                None => this.close(cx),
                Some(e) => {
                    this.error = Some(e);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Rien ne sort du dialogue (ni la liste, ni le reste de la fenêtre).
        cx.stop_propagation();
        match e.keystroke.key.as_str() {
            "escape" => self.cancel(cx),
            "tab" => {
                let next = if self.cancel_focus.is_focused(window) { &self.confirm_focus } else { &self.cancel_focus };
                window.focus(next, cx);
            }
            "enter" | "space" => {
                if self.confirm_focus.is_focused(window) {
                    self.confirm(cx);
                } else {
                    self.cancel(cx);
                }
            }
            _ => {}
        }
    }
}

impl Render for DeleteDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let draft = !is_empty_draft(self.drafts.read(cx).drafts.get(&self.task_id));
        let Some(info) = DeleteInfo::read(self.store.read(cx), &self.task_id, draft) else {
            return div().into_any_element();
        };
        let busy = self.busy(cx);
        let error = self.error.clone();
        let bullets = |lines: Vec<String>, color| {
            div().flex().flex_col().pl(px(8.0)).text_color(color).children(lines.into_iter().map(|line| {
                div().flex().gap(px(8.0)).child(div().flex_none().child("•")).child(div().min_w_0().child(line))
            }))
        };
        crate::view::beside_nav(div(), 440.0, window, cx)
            .id("agents-delete-dialog")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.cancel(cx)))
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.diag_error).child(Icon::new(Lucide::Trash).with_size(px(15.0))))
                        .child(
                            dialog_title(info.heading.clone(), cx)
                                .id("agents-delete-title")
                                .role(gpui_kit::Role::Heading)
                                .aria_label(info.heading),
                        ),
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .text_role(typography::ROW_TITLE, cx)
                                .text_color(t.fg_soft)
                                .child(tr(
                                    "Inser stops the session if it’s running, then permanently deletes:",
                                    "Inser arrête la session si elle travaille, puis efface définitivement :",
                                ))
                                .child(bullets(info.goes, t.fg_soft))
                                .child(tr("What stays", "Restent :"))
                                .child(bullets(info.stays, t.fg_muted))
                                .when_some(error.clone(), |d, e| {
                                    d.child(div().id("agents-delete-error").test_support().role(gpui_kit::Role::Label).aria_label(e.clone()).text_color(t.diag_error).child(e))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0))
                                .px(px(16.0))
                                .py(px(10.0))
                                .border_t_1()
                                .border_color(t.hairline)
                                .child(div().mr_auto().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(tr(
                                    "This can’t be undone.",
                                    "Impossible à annuler.",
                                )))
                                .child(
                                    div()
                                        .id("agents-delete-cancel")
                                        .test_support()
                                        .role(gpui_kit::Role::Button)
                                        .aria_label(tr("Cancel", "Annuler"))
                                        .track_focus(&self.cancel_focus)
                                        .h(px(28.0))
                                        .px(px(12.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(t.hairline)
                                        // Au clavier seulement : le focus posé à l’ouverture ne se peint pas après un clic.
                                        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                                        .text_role(typography::BUTTON, cx)
                                        .text_color(t.fg_soft)
                                        .when(busy, |d| d.opacity(0.5))
                                        .when(!busy, |d| {
                                            d.cursor_pointer()
                                                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                        })
                                        .child(tr("Cancel", "Annuler")),
                                )
                                .child(
                                    div()
                                        .id("agents-delete-confirm")
                                        .test_support()
                                        .role(gpui_kit::Role::Button)
                                        .aria_label(confirm_label(busy, error.is_some()))
                                        .track_focus(&self.confirm_focus)
                                        .h(px(28.0))
                                        .px(px(12.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.0))
                                        .border_1()
                                        .border_color(t.danger)
                                        .focus_visible(move |d| d.shadow(focus_ring_on_fill_bordered(t.accent, t.on_danger)))
                                        .bg(t.danger)
                                        .text_color(t.on_danger)
                                        .text_role(typography::BUTTON_PRIMARY, cx)
                                        .when(busy, |d| d.opacity(0.6))
                                        .when(!busy, |d| {
                                            d.cursor_pointer()
                                                .hover(move |s| s.bg(t.danger_strong))
                                                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                                        })
                                        .child(SharedString::from(confirm_label(busy, error.is_some()))),
                                ),
                        ),
                    cx,
                )
                .id("agents-delete-card")
                .track_focus(self.keys.card())
                .test_support()
                .w(px(440.0))
                .max_w_full()
                .mx(px(16.0))
                .text_role(typography::BODY, cx)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(Self::on_key)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{Placement, TaskState, TaskView};
    use inser_agents::store::TaskMeta;

    const A: &str = "desk-1795940000000-aaaaaa";

    fn task(id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    #[test]
    fn le_bouton_dit_ou_en_est_la_suppression() {
        assert_eq!(confirm_label(false, false), "Delete");
        assert_eq!(confirm_label(true, true), "Deleting…");
        assert_eq!(confirm_label(false, true), "Retry");
    }

    // « D : le dialogue dit ce qui part et ce qui reste » (lu du store)
    #[test]
    fn le_dialogue_lit_la_session_dans_le_store() {
        let mut s = AgentsStore::empty();
        assert!(DeleteInfo::read(&s, A, false).is_none());
        s.tasks.insert(A.into(), task(A, "C:/Projets/inser"));
        s.meta.insert(A.into(), TaskMeta { placement: Some(Placement::Folder), ..Default::default() });
        let info = DeleteInfo::read(&s, A, true).expect("session connue");
        assert_eq!(info.heading, format!("Delete “{A}”?"));
        assert!(info.goes.iter().any(|item| item == "its draft"));
        assert!(!info.goes.join(",").contains("worktree"));
        assert!(info.stays.iter().any(|item| item == "the project folder and all files modified there"));
        // Jamais interrogé : l'usage conservé n'est pas promis.
        assert!(!info.stays.join(",").contains("Usage"));
    }
}
