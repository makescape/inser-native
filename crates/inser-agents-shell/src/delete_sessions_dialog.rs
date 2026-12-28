//! Supprimer plusieurs sessions (`DeleteSessionsDialog.tsx`, lot 2, AC-2.2 et AC-2.4) : une
//! sélection, ou toutes celles d'un projet. Le dialogue liste ce qui part (une session qui attend
//! une décision le dit) et ce qui reste ; un projet avec un dossier exige de retaper son nom. Les
//! sessions partent une à une (`delete_sessions`) : le premier refus arrête la suite et s'affiche
//! tel quel, « Réessayer » relance le reste. Le dossier du projet n'est jamais touché. Logique :
//! `inser_agents::sidebar::DeleteSessionsForm`.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::catalog::sides_of;
use inser_agents::compose::drafts::{DraftsStore, is_empty_draft};
use inser_agents::sidebar::{DeleteContext, DeleteEnd, DeleteSessionsForm, DeleteStep, ProjectTarget};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{Tone, ToastOptions, toast};
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{Lucide, dialog, dialog_title, focus_ring_on_fill};

use crate::dialogs::Dialogs;

/// Ce que le dialogue lit à l'ouverture : titres, sessions qui attendent ou archivées, et ce que la
/// fenêtre garde pour elles (messages en file, brouillons, chats latéraux).
pub fn delete_context(store: &AgentsStore, drafts: &DraftsStore, ids: &[String]) -> DeleteContext {
    DeleteContext {
        titles: ids.iter().map(|id| (id.clone(), store.title_of(id))).collect(),
        asking: ids.iter().filter(|id| store.waiting(id)).cloned().collect(),
        archived: ids.iter().filter(|id| store.catalog.get(*id).is_some_and(|e| e.archived.is_some())).cloned().collect(),
        queued: ids.iter().map(|id| store.queues.get(id).map_or(0, |q| q.items.len())).sum(),
        drafts: ids.iter().filter(|id| !is_empty_draft(drafts.drafts.get(*id))).count(),
        sides: ids.iter().map(|id| sides_of(&store.catalog, id).iter().filter(|s| store.tasks.contains_key(*s)).count()).sum(),
        usage_kept: store.usage_history.summary.is_some() && !store.usage_history.unsupported,
        bash: store.is_bash(),
        keeps_work: store.bash_keeps_work,
    }
}

pub struct DeleteSessionsDialog {
    pub ids: Vec<String>,
    pub project: Option<ProjectTarget>,
    form: DeleteSessionsForm,
    store: Entity<AgentsStore>,
    /// Le nom à retaper (projet avec un dossier).
    input: Option<Entity<InputState>>,
    keys: ModalFocus,
    confirm_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DeleteSessionsDialog {
    pub fn new(ids: Vec<String>, project: Option<ProjectTarget>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        let batch = if project.as_ref().is_some_and(|p| p.path.is_some()) {
            store.read(cx).project_deletion_ids(&ids)
        } else {
            ids.clone()
        };
        let context = delete_context(store.read(cx), drafts.read(cx), &batch);
        let form = DeleteSessionsForm::new(batch, project.clone(), context);
        let mut subscriptions = vec![
            // Celles qui attendent ou sont archivées se relisent ; les titres restent ceux de l'ouverture.
            cx.observe(&store, |this, store, cx| {
                let s = store.read(cx);
                this.form.context.asking = this.form.all.iter().filter(|id| s.waiting(id)).cloned().collect();
                this.form.context.archived =
                    this.form.all.iter().filter(|id| s.catalog.get(*id).is_some_and(|e| e.archived.is_some())).cloned().collect();
                cx.notify();
            }),
        ];
        let keys = ModalFocus::new(window, cx);
        let input = form.word().is_some().then(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            subscriptions.push(cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.form.typed = input.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.confirm(window, cx),
                _ => {}
            }));
            let focus = input.focus_handle(cx);
            window.focus(&focus, cx);
            input
        });
        if input.is_none() {
            window.focus(keys.close(), cx);
        }
        Self { ids, project, form, store, input, keys, confirm_focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    /// Pure : la forme du dialogue (tests).
    pub fn form(&self) -> &DeleteSessionsForm {
        &self.form
    }

    fn confirm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let DeleteStep::Delete(rest) = self.form.confirm() else { return };
        cx.notify();
        let project = self.form.word().is_some();
        if project {
            let current = self.store.read(cx).project_deletion_ids(&self.ids);
            if current.iter().filter(|id| !self.form.deleted.contains(id)).ne(&rest) {
                self.form.busy = false;
                self.form.error = Some(tr(
                    "Side chats changed. Reopen this dialog to check the list.",
                    "Les chats latéraux ont changé. Rouvre ce dialogue pour vérifier la liste.",
                ).into());
                return;
            }
        }
        let task = self.store.update(cx, |s, cx| s.delete_sessions_in_project(rest, project, cx));
        cx.spawn(async move |this, cx| {
            let report = task.await;
            this.update(cx, |this, cx| {
                let end = this.form.finished(report.deleted, report.failed);
                cx.notify();
                if let Some(end) = end {
                    this.end(end, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(end) = self.form.cancel() {
            self.end(end, cx);
        }
    }

    /// La fin : le projet oublié, la notification, puis le dialogue fermé.
    fn end(&mut self, end: DeleteEnd, cx: &mut Context<Self>) {
        if let Some(path) = end.forget_project
            && let Err(error) = self.store.update(cx, |s, cx| s.try_forget_project(path.as_deref(), cx))
        {
            self.form.error = Some(error.into());
            cx.notify();
            return;
        }
        if let Some((text, success)) = end.toast {
            toast(cx, text, if success { Tone::Success } else { Tone::Warning }, ToastOptions::default());
        }
        Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }
}

impl Render for DeleteSessionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let form = &self.form;
        let n = form.all.len();
        let busy = form.busy;
        let ready = form.ready();
        let list = form.all.iter().enumerate().map(|(i, id)| {
            let gone = form.deleted.contains(id);
            div()
                .id(("delete-sessions-item", i))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .when(gone, |d| d.text_color(t.fg_faint).line_through())
                .child(div().min_w_0().flex_1().truncate().child(form.title(id)))
                .when(form.context.asking.contains(id), |d| {
                    d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.danger).child(tr("awaiting a decision", "attend une décision")))
                })
                .when(form.context.archived.contains(id), |d| {
                    d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(tr("archived", "archivée")))
                })
        });
        let bullets = |lines: Vec<String>, color| {
            div().flex().flex_col().pl(px(8.0)).text_color(color).children(
                lines.into_iter().map(|l| div().flex().gap(px(6.0)).child(div().flex_none().child("•")).child(div().min_w_0().child(l))),
            )
        };
        let body = div()
            .id("delete-sessions-body")
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(8.0))
            .overflow_y_scroll()
            .px(px(16.0))
            .py(px(12.0))
            .text_role(typography::ROW_TITLE, cx)
            .text_color(t.fg_soft)
            .child(form.intro())
            .when(n > 0, |d| {
                d.child(
                    div()
                        .id("delete-sessions-list")
                        .flex()
                        .flex_col()
                        .max_h(px(144.0))
                        .overflow_y_scroll()
                        .rounded(px(6.0))
                        .bg(t.panel)
                        .border_1()
                        .border_color(t.hairline)
                        .px(px(10.0))
                        .py(px(6.0))
                        .children(list),
                )
                .when_some(form.asking_text(), |d, text| d.child(div().text_color(t.danger).child(text)))
                .child(tr("Also deleted", "Partent aussi :"))
                .child(bullets(form.goes(), t.fg_soft))
            })
            .child(tr("What stays", "Restent :"))
            .child(bullets(form.stays(), t.fg_muted))
            .when_some(form.word().map(str::to_string).zip(self.input.clone()), |d, (word, input)| {
                d.child(
                    div()
                        .mt(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.0))
                                .text_color(t.fg)
                                .child(tr("Type", "Tape"))
                                .child(div().font_family(FONT_MONO).child(word))
                                .child(tr("to confirm", "pour confirmer")),
                        )
                        .child(
                            div()
                                .h(px(30.0))
                                .flex()
                                .items_center()
                                .rounded(px(6.0))
                                .bg(t.fills().field)
                                .px(px(10.0))
                                .text_role(typography::INPUT.mono(), cx)
                                .text_color(t.fg)
                                .border_1()
                                .border_color(t.hairline)
                                .child(inser_ui::field::bare_input(&input, typography::INPUT.mono(), cx).disabled(busy).w_full()),
                        ),
                )
            })
            .when_some(form.progress(), |d, p| {
                d.child(div().id("delete-sessions-progress").role(gpui_kit::Role::Label).aria_label(p.clone()).text_color(t.fg_muted).child(p))
            })
            .when_some(form.error_text(), |d, e| {
                d.child(div().id("delete-sessions-error").role(gpui_kit::Role::Label).aria_label(e.clone()).text_color(t.diag_error).child(e))
            });
        let confirm_label = form.confirm_label();
        self.keys.show(busy, window, cx);
        crate::view::beside_nav(div(), 480.0, window, cx)
            .id("delete-sessions-overlay")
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
                        .child(div().text_color(t.diag_error).child(Icon::new(Lucide::Trash).with_size(px(15.0))))
                        .child(
                            dialog_title(form.heading(), cx)
                                .id("delete-sessions-title")
                                .role(gpui_kit::Role::Heading)
                                .aria_label(form.heading()),
                        ),
                    div().flex().flex_col().min_h_0().child(body).child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .border_t_1()
                            .border_color(t.hairline)
                            .px(px(16.0))
                            .py(px(10.0))
                            .child(div().mr_auto().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(tr("This can’t be undone.", "Impossible à annuler.")))
                            .child(
                                div()
                                    .id("delete-sessions-cancel")
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(tr("Cancel", "Annuler"))
                                    .track_focus(self.keys.close())
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .px(px(12.0))
                                    .text_role(typography::BUTTON, cx)
                                    .text_color(t.fg_soft)
                                    .when(busy, |d| d.opacity(0.5))
                                    .when(!busy, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                                        if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                                            cx.stop_propagation();
                                            this.cancel(cx);
                                        }
                                    }))
                                    .child(tr("Cancel", "Annuler")),
                            )
                            .child(
                                div()
                                    .id("delete-sessions-confirm")
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(confirm_label)
                                    .track_focus(&self.confirm_focus.clone().tab_stop(ready))
                                    .focus_visible(move |d| d.shadow(focus_ring_on_fill(t.accent, t.on_danger)))
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.0))
                                    .px(px(12.0))
                                    .text_role(typography::BUTTON_PRIMARY, cx)
                                    .bg(t.danger)
                                    .text_color(t.on_danger)
                                    .when(!ready, |d| d.opacity(0.6))
                                    .when(ready, |d| d.cursor_pointer().hover(move |s| s.bg(t.danger_strong)))
                                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
                                    .child(confirm_label),
                            ),
                    ),
                    cx,
                )
                .id("delete-sessions-dialog")
                .track_focus(self.keys.card())
                .test_support()
                .w(px(480.0))
                .max_w(window.viewport_size().width - px(32.0))
                .max_h(window.viewport_size().height - px(32.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.keystroke.key == "escape" {
                        this.cancel(cx);
                    }
                })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    async fn us79_moteur_catalogue_suppression_chats_lateraux(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::catalog::PROJECTS_KEY;
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use std::sync::Arc;
        let profile = tempfile::tempdir().unwrap();
        let disk = Storage::dir(profile.path());
        let mock = MockHarness::new(MockOptions::instant());
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, disk.clone());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            AgentsStore::global(cx)
        });
        store.update(cx, |s, cx| s.connect(cx)).await;
        store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).unwrap();
        let main = "desk-1795940000000-aaaaaa";
        let sides = ["desk-1795941000000-bbbbbb", "desk-1795942000000-cccccc"];
        store.update(cx, |s, _| {
            s.tasks.insert(main.into(), view(main));
            for id in sides {
                s.tasks.insert(id.into(), view(id));
                s.catalog = inser_agents::catalog::set_side(&s.catalog, id, Some(main));
            }
        });
        let ids = vec![main.to_string()];
        let target = ProjectTarget { name: "atelier".into(), path: Some("/atelier".into()) };
        let (window, dialog) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| DeleteSessionsDialog::new(ids.clone(), Some(target), w, cx))
        }).unwrap());
        let confirm = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| dialog.update(cx, |d, cx| {
                d.form.typed = "atelier".into();
                d.confirm(w, cx);
            })).unwrap();
            cx.run_until_parked();
        };
        let (send, wait) = futures::channel::oneshot::channel();
        let pending = std::sync::Mutex::new(Some(wait));
        mock.set_override("harness_delete", Some(Arc::new(move |params, _| {
            if params["taskId"] == main {
                return Box::pin(async { Ok(serde_json::Value::Null) });
            }
            if let Some(wait) = pending.lock().unwrap().take() {
                return Box::pin(async move { wait.await.unwrap(); Ok(serde_json::Value::Null) });
            }
            Box::pin(async { Err("refus latéral".into()) })
        })));
        // Un chat apparu après ouverture n'a pas été présenté pour confirmation.
        let late = "desk-1795943000000-dddddd";
        store.update(cx, |s, _| {
            s.tasks.insert(late.into(), view(late));
            s.catalog = inser_agents::catalog::set_side(&s.catalog, late, Some(main));
        });
        confirm(cx);
        assert!(mock.calls_to("harness_delete").is_empty());
        assert!(dialog.read_with(cx, |d, _| d.form.ready() && d.form.error.is_some()));
        store.update(cx, |s, _| s.catalog = inser_agents::catalog::set_side(&s.catalog, late, None));
        confirm(cx);
        let early = mock.calls_to("harness_delete");
        assert_eq!(disk.get_json(PROJECTS_KEY), serde_json::json!(["/atelier"]));
        assert_eq!(early.len(), 2);
        assert!(dialog.read_with(cx, |d, _| d.form.busy));
        send.send(()).unwrap();
        cx.run_until_parked();
        let calls = mock.calls_to("harness_delete");
        assert_eq!(calls.len(), 3);
        assert_ne!(calls[1], calls[2]);
        dialog.read_with(cx, |d, _| {
            assert!(d.form.ready() && d.form.error.as_deref().unwrap().contains("refus latéral"));
            assert_eq!(d.form.deleted.len(), 2);
        });
        assert_eq!(disk.get_json(PROJECTS_KEY), serde_json::json!(["/atelier"]));
        mock.set_override("harness_delete", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
        confirm(cx);
        let retry = mock.calls_to("harness_delete");
        assert_eq!(retry.len(), 4);
        assert_eq!(retry[3], calls[2]);
        assert_eq!(disk.get_json(PROJECTS_KEY), serde_json::json!([]));
        assert!(store.read_with(cx, |s, _| sides.iter().all(|id| !s.tasks.contains_key(*id))));
    }

    #[gpui_kit::test]
    async fn us79_moteur_p06_catalogue_suppression(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::catalog::PROJECTS_KEY;
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use std::sync::Arc;
        let disk = Storage::memory();
        let mock = MockHarness::new(MockOptions::instant());
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, disk.clone());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            AgentsStore::global(cx)
        });
        store.update(cx, |s, cx| s.connect(cx)).await;
        store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).unwrap();
        let original = disk.get(PROJECTS_KEY).unwrap();
        let ids = vec!["desk-1795940000000-aaaaaa".to_string(), "desk-1795941000000-bbbbbb".to_string()];
        let target = ProjectTarget { name: "atelier".into(), path: Some("/atelier".into()) };
        let (window, dialog) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| DeleteSessionsDialog::new(ids.clone(), Some(target), w, cx))
        }).unwrap());
        let confirm = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| dialog.update(cx, |d, cx| {
                d.form.typed = "atelier".into();
                d.confirm(w, cx);
            })).unwrap();
            cx.run_until_parked();
        };
        let concurrent = disk.clone();
        mock.set_override("harness_delete", Some(Arc::new(move |_, _| {
            concurrent.set(PROJECTS_KEY, r#"["/autre"]"#).unwrap();
            Box::pin(async { Ok(serde_json::Value::Null) })
        })));
        disk.set(PROJECTS_KEY, "{").unwrap();
        confirm(cx);
        assert!(mock.calls_to("harness_delete").is_empty());
        assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some("{"));
        for n in 1..=2 {
            disk.set(PROJECTS_KEY, &original).unwrap();
            confirm(cx);
            assert_eq!(mock.calls_to("harness_delete").len(), n);
            dialog.read_with(cx, |d, _| {
                assert_eq!(d.form.deleted.len(), n);
                assert!(d.form.ready() && d.form.error.as_deref().unwrap().contains("another window"));
            });
            assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some(r#"["/autre"]"#));
        }
        disk.set(PROJECTS_KEY, &original).unwrap();
        confirm(cx);
        assert_eq!(disk.get_json(PROJECTS_KEY), serde_json::json!([]));
        assert_eq!(mock.calls_to("harness_delete").len(), 2);
        disk.set(PROJECTS_KEY, "{").unwrap();
        let report = store.update(cx, |s, cx| s.delete_sessions(vec!["desk-sans-projet".into()], cx)).await;
        assert_eq!(report.deleted.len(), 1);
    }
    use inser_agents::catalog::CatalogEntry;
    use inser_agents::harness::TaskView;

    fn view(id: &str) -> TaskView {
        serde_json::from_value(serde_json::json!({
            "taskId": id, "repo": "C:/Projets/inser", "engine": "claude", "instance": "claude", "state": "idle", "error": null
        }))
        .unwrap_or_else(|e| panic!("tâche : {e}"))
    }

    #[test]
    fn le_contexte_dit_les_archivees_et_les_titres() {
        const A: &str = "desk-1795940000000-aaaaaa";
        const B: &str = "desk-1795941000000-bbbbbb";
        let mut s = AgentsStore::empty();
        s.tasks.insert(A.into(), view(A));
        s.tasks.insert(B.into(), view(B));
        s.catalog.insert(B.into(), CatalogEntry { title: Some("Rangée".into()), archived: Some(5), ..Default::default() });
        let drafts = DraftsStore::default();
        let ids = vec![B.to_string(), A.to_string()];
        let c = delete_context(&s, &drafts, &ids);
        assert_eq!(c.archived, vec![B.to_string()]);
        assert!(c.asking.is_empty());
        assert_eq!(c.titles[0], (B.to_string(), "Rangée".to_string()));
        assert_eq!((c.queued, c.drafts, c.sides), (0, 0, 0));
        // Le formulaire en tire son intro (archivées comprises) et son titre.
        let form = DeleteSessionsForm::new(
            ids,
            Some(ProjectTarget { name: "inser".into(), path: Some("C:/Projets/inser".into()) }),
            c,
        );
        assert_eq!(form.heading(), "Delete project “inser”?");
        assert!(form.intro().contains(", including archived sessions,"));
        assert!(!form.ready());
    }
}
