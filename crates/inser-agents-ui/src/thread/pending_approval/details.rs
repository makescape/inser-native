//! Aperçu en lecture seule et éditeur de motif de refus propres à cette fenêtre.

use inser_core::i18n::tr;
use inser_core::tr_format;
use super::*;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{AnyElement, Focusable as _, KeyDownEvent, Role, Task};
use inser_agents::harness::{CardWriteDiff, DENIAL_NOTE_LIMIT, harness_client, valid_denial_note};
use inser_agents::review::code_lines::{CodeRow, ROW_PX};

use crate::review::code_lines::{CodeLine, CodeLines, RowTone};

#[cfg(test)]
mod transfer_tests;

pub(super) fn write_summary(card: &Card) -> String {
    let path = card.input.get("path").and_then(|v| v.as_str()).unwrap_or_default();
    if !path.is_empty() && card.summary.strip_prefix("protected path: ") == Some(path) {
        return tr_format!("protected path: {path}", "Chemin protégé : {path}");
    }
    if path.is_empty() || card.summary.contains(path) {
        card.summary.clone()
    } else if card.summary.is_empty() {
        path.to_owned()
    } else {
        format!("{}\n{path}", card.summary)
    }
}

pub(super) struct RefusalEditor {
    input: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}

pub(super) enum Preview {
    Loading { _read: Task<()> },
    Message(&'static str),
    Failed,
    Lines { code: Entity<CodeLines>, truncated: bool },
}

fn rows(diff: &str) -> Vec<CodeLine> {
    diff.lines().enumerate().map(|(i, line)| {
        let tone = if i < 2 && (line.starts_with("--- ") || line.starts_with("+++ ")) {
            None
        } else if line.starts_with('+') {
            Some(RowTone::Inserted)
        } else if line.starts_with('-') {
            Some(RowTone::Deleted)
        } else {
            None
        };
        CodeLine {
            row: CodeRow { number: None, text: line.into(), prefix: None, tokens: None, separator: false },
            tone,
        }
    }).collect()
}

impl PendingApproval {
    pub(super) fn edit_refusal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_more(w, cx);
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if !self.can_respond(s, cx) || !s.denial_note_offered(&self.card) {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.note.get_or_insert_default();
            cx.notify();
        });
        let editor = RefusalEditor::new(&self.state, w, cx);
        w.focus(&editor.input.focus_handle(cx), cx);
        self.editor = Some(editor);
        cx.notify();
    }

    pub(super) fn restore_refusal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).note.is_none() {
            self.editor = None;
        } else if self.editor.is_none() {
            self.editor = Some(RefusalEditor::new(&self.state, w, cx));
        }
    }
}

impl RefusalEditor {
    fn new(state: &Entity<ApprovalState>, w: &mut Window, cx: &mut Context<PendingApproval>) -> Self {
        let input = cx.new(|cx| {
            let mut field = TextareaState::new(w, cx).auto_grow(1, 4)
                .submit_on_enter(true).placeholder(tr("Reason for denying…", "Motif du refus…"));
            field.set_value(state.read(cx).note.clone().unwrap_or_default(), w, cx);
            field
        });
        let sync = cx.observe_in(state, w, |this, state, w, cx| {
            if let Some(editor) = &this.editor
                && this.state == state
                && let Some(text) = state.read(cx).note.clone()
                && editor.input.read(cx).value() != text
            {
                editor.input.update(cx, |field, cx| field.set_value(text, w, cx));
            }
        });
        let subscription = cx.subscribe_in(&input, w, |this, input, event: &InputEvent, w, cx| {
            let Some(editor) = &this.editor else { return };
            let Some(note) = this.state.read(cx).note.clone() else { return };
            if editor.input != *input {
                return;
            }
            match event {
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    if text != note {
                        this.state.update(cx, |state, cx| {
                            state.note = Some(text);
                            cx.notify();
                        });
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => this.send_refusal(w, cx),
                _ => {}
            }
        });
        Self { input, _subscriptions: [subscription, sync] }
    }
}

impl PendingApproval {
    fn cancel_refusal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        self.state.update(cx, |state, cx| {
            state.note = None;
            cx.notify();
        });
        w.focus(&self.more_trigger, cx);
        cx.notify();
    }

    fn send_refusal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let note = editor.input.read(cx).value();
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if !valid_denial_note(&note) || self.state.read(cx).note.as_ref() != Some(&note)
            || !self.can_respond(s, cx) || !s.denial_note_offered(&self.card)
        {
            return;
        }
        self.cancel_refusal(w, cx);
        self.diff = None;
        self.take_value(w, cx);
        store.update(cx, |s, cx| s.deny_with_note(&self.card, note.to_string(), cx)).detach();
    }

    fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.diff.take().is_some_and(|p| !matches!(p, Preview::Failed)) {
            cx.notify();
            return;
        }
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if !s.card_write_diff_offered(&self.card) || s.answering_card(&self.card.id) {
            return;
        }
        let epoch = s.epoch;
        let read = harness_client(cx).card_write_diff(&self.card.id);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, w, cx| {
                let s = store.read(cx);
                if s.epoch != epoch || !s.card_write_diff_offered(&this.card) || s.answering_card(&this.card.id) {
                    this.diff = None;
                    cx.notify();
                    return;
                }
                this.diff = Some(match result {
                    Err(_) => Preview::Failed,
                    Ok(Some(CardWriteDiff::Binary)) => Preview::Message(tr("No text preview for binary files.", "Fichier binaire, sans aperçu textuel.")),
                    Ok(Some(CardWriteDiff::Unavailable { truncated: true })) => Preview::Message(tr("File too large to preview.", "Fichier trop volumineux pour un aperçu.")),
                    Ok(Some(CardWriteDiff::Unavailable { .. }) | None) => Preview::Message(tr(
                        "Preview unavailable for this change.",
                        "Aperçu indisponible pour cette modification.",
                    )),
                    Ok(Some(CardWriteDiff::Text { diff, truncated })) => {
                        if diff.is_empty() {
                            Preview::Message(tr("No visible differences.", "Aucune différence visible."))
                        } else {
                            let code = cx.new(|cx| CodeLines::new(rows(&diff), tr("Proposed change", "Modification proposée"), w, cx));
                            code.read(cx).reveal_first_change();
                            Preview::Lines { code, truncated }
                        }
                    }
                });
                cx.notify();
            });
        });
        self.diff = Some(Preview::Loading { _read: task });
        cx.notify();
    }

    pub(super) fn write_preview(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let th = ThreadTheme::get(cx);
        let (label, message) = match &self.diff {
            None => (tr("View change", "Voir la modification"), None),
            Some(Preview::Loading { .. }) => (tr("Hide preview", "Masquer l’aperçu"), Some(tr("Loading…", "Lecture en cours…"))),
            Some(Preview::Failed) => (tr("Retry preview", "Réessayer l’aperçu"), Some(tr("Unable to load the proposed change.", "Impossible de lire la modification proposée."))),
            Some(Preview::Message(text)) => (tr("Hide preview", "Masquer l’aperçu"), Some(*text)),
            Some(Preview::Lines { truncated, .. }) => (tr("Hide preview", "Masquer l’aperçu"), truncated.then_some(tr(
                "Partial preview. The engine limited the size of the diff.",
                "Aperçu partiel. Le moteur a limité le diff.",
            ))),
        };
        let open = self.diff.is_some();
        let mut content = div().flex().flex_col().items_start().min_w_0().gap(px(5.0)).child(
            Button::new("approval-preview").accessibility_label(label).aria_expanded(open)
                .px(px(6.0)).h(th.rem(1.6)).rounded(px(6.0)).gap(px(5.0)).text_color(th.muted_fg)
                .cursor_pointer().hover(move |d| d.bg(th.accent).text_color(th.foreground))
                .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_preview(w, cx)))
                .child(Icon::new(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(12.0)))
                .child(label),
        );
        if let Some(text) = message {
            content = content.child(div().id("approval-preview-info").role(Role::Label).aria_label(text)
                .text_color(th.warning_fg).child(text).test_support());
        }
        if let Some(Preview::Lines { code, .. }) = &self.diff {
            let count = code.read(cx).len().min(if compact { 4 } else { 9 });
            content = content.child(
                div().id("approval-preview-diff").role(Role::Group).aria_label(tr("Proposed change", "Modification proposée"))
                    .w_full().min_w_0().h(px(count as f32 * ROW_PX)).overflow_hidden()
                    .rounded(px(6.0)).bg(th.code_background).child(code.clone()).test_support(),
            );
        }
        content.into_any_element()
    }
}

impl RefusalEditor {
    /// `help` : ce que couvre le refus, comme sur « Refuser » (`option_help`).
    pub(super) fn render(&self, help: SharedString, _w: &mut Window, cx: &mut Context<PendingApproval>) -> AnyElement {
        let th = ThreadTheme::get(cx);
        let text = self.input.read(cx).value();
        let count = text.chars().count();
        let valid = valid_denial_note(&text);
        let label = tr("Reason for denying", "Motif du refus");
        div().id("approval-note").role(Role::Group).aria_label(label).flex().flex_col().min_w_0().gap(px(6.0))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    this.cancel_refusal(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(div().text_color(th.muted_fg).child(tr(
                "The agent will receive this reason and it may appear in logs. Keep secrets out.",
                "Ce motif sera envoyé à l’agent et peut figurer au journal. N’y mets aucun secret.",
            )))
            .child(div().rounded(px(7.0)).border_1().border_color(th.border)
                .px(px(9.0)).py(px(6.0)).child(inser_ui::field::flush_textarea(
                    Textarea::new(&self.input).aria_label(label).appearance(false), typography::COMPOSER, cx,
                )))
            .child(div().flex().flex_wrap().items_center().justify_end().gap(px(6.0))
                .child(div().text_color(if count > DENIAL_NOTE_LIMIT { th.destructive } else { th.muted_fg }).child(tr_format!("{count} / 2,000", "{count} / 2 000")))
                .child(Button::new("approval-note-cancel").accessibility_label(tr("Cancel reason", "Annuler le motif")).cursor_pointer()
                    .h(th.rem(1.75)).px(px(9.0)).rounded(px(6.0)).text_color(th.muted_fg)
                    .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
                    .hover(move |d| d.bg(th.accent).text_color(th.foreground))
                    .on_click(cx.listener(|this, _, w, cx| this.cancel_refusal(w, cx))).child(tr("Cancel", "Annuler")))
                .child(Button::new("approval-note-send").accessibility_label(tr("Deny and send reason", "Refuser et envoyer le motif"))
                    .aria_description(help.clone())
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(help.clone(), w, cx))
                    .disabled(!valid).h(th.rem(1.75)).px(px(9.0)).rounded(px(6.0)).bg(th.accent).text_color(th.foreground)
                    .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
                    .when(!valid, |d| d.opacity(0.55))
                    .when(valid, |d| d.cursor_pointer().hover(move |s| s.bg(alpha(th.foreground, 0.12)))
                        .on_click(cx.listener(|this, _, w, cx| this.send_refusal(w, cx))))
                    .child(tr("Deny and send", "Refuser et envoyer"))))
            .test_support().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::HarnessLink;
    use serde_json::json;
    use super::*;

    #[test]
    fn chemin_protege_traduit_sans_modifier_le_chemin_ni_les_autres_avertissements() {
        let mut card: Card = serde_json::from_value(json!({
            "id":"card-1","taskId":"session","turn":1,"kind":"host_call","name":"fs.write",
            "groupable":false,"summary":"protected path: dir/.env","input":{"path":"dir/.env"}
        })).unwrap();
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(write_summary(&card), "Chemin protégé : dir/.env");
            card.summary.push_str(" (read only)");
            assert_eq!(write_summary(&card), card.summary);
        });
    }

    #[test]
    fn lignes_du_diff_les_signes_dans_le_contenu_restent_visibles() {
        let rows = rows("--- before\n+++ after\n@@ -1 +1 @@\n--- variable\n+++ variable\n");
        assert_eq!(rows.iter().map(|l| l.tone).collect::<Vec<_>>(), [None, None, None, Some(RowTone::Deleted), Some(RowTone::Inserted)]);
        assert_eq!(rows[4].row.text, "+++ variable");
    }

    /// « Refuser avec un motif » sur Docker du Kernel : la confirmation dit, comme « Refuser »,
    /// que le refus vaut pour le reste du tour.
    #[gpui_kit::test]
    fn la_confirmation_du_motif_dit_ce_que_couvre_le_refus(cx: &mut gpui_kit::TestAppContext) {
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            let card: Card = serde_json::from_value(json!({
                "id":"card-d","taskId":"session","turn":1,"kind":"host_call","name":"command.docker","groupable":true,
                "summary":"Docker","input":{"argv":["docker","ps"],"cwd":"/p","warning":"w","allowForTurn":true}
            })).unwrap();
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.denial_note_protocol = Some(1);
                s.cards.insert(card.id.clone(), card.clone());
                s
            });
            AgentsStore::set_global(cx, store);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.0), px(560.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| PendingApproval::new(card, None, w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("approve-deny").description(), Some("Refuses Docker for the rest of this turn"));
            w.click("approval-more-trigger", cx);
            w.click("approval-with-note", cx);
            assert!(view.read(cx).editor.is_some());
            w.render_frame(cx);
            assert_eq!(w.find("approval-note-send").description(), Some("Refuses Docker for the rest of this turn"));
        }).unwrap();
    }

    #[gpui_kit::test]
    fn apercu_et_motif_restent_locaux_jusqu_a_la_confirmation(cx: &mut gpui_kit::TestAppContext) {
        let mock = MockHarness::new(MockOptions::instant());
        let preview = "harness_card_payload";
        mock.set_override(preview, Some(Arc::new(|_, _| Box::pin(async { Err("charge brute".into()) }))));
        let (window, view, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let card: Card = serde_json::from_value(json!({
                "id":"card-1","taskId":"session","turn":1,"kind":"host_call","name":"fs.write",
                "groupable":false,"summary":"Écriture proposée","input":{"path":"menu.ts","text":"entrée brute"}
            })).unwrap();
            assert_eq!(write_summary(&card), "Écriture proposée\nmenu.ts");
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.denial_note_protocol = Some(1);
                s.card_payload_protocol = Some(1);
                s.card_write_diff_protocol = Some(1);
                s.cards.insert(card.id.clone(), card.clone());
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(360.0), px(560.0)) })),
                ..Default::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| PendingApproval::new(card, None, w, cx))).unwrap();
            (window, view, store)
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(mock.calls_to(preview).is_empty());
            assert_eq!(w.find("approval-preview").label(), Some("View change"));
            w.click("approval-preview", cx);
        }).unwrap();
        cx.run_until_parked();
        mock.set_override(preview, Some(Arc::new(|params, _| {
            assert_eq!(params, json!({"cardId":"card-1"}));
            Box::pin(async {
                Ok(json!({"payload":"charge brute","truncated":false,
                    "writeDiff":{"status":"text","diff":"--- before\n+++ after\n@@ -1 +1 @@\n-a\n+b\n","truncated":true}}))
            })
        })));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("approval-preview-info").label(), Some("Unable to load the proposed change."));
            w.click("approval-preview", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("approval-preview-info").label().unwrap().contains("Partial"));
            assert!(w.try_find("approval-preview-diff").is_some());
            w.click("approval-preview", cx);
            assert!(view.read(cx).diff.is_none());
            w.click("approval-more-trigger", cx);
            w.click("approval-with-note", cx);
            assert_eq!(w.find("approval-note-send").disabled(), Some(true));
            w.input("Sans suite", cx);
            w.press("escape", cx);
            assert!(view.read(cx).editor.is_none());
            assert!(view.read(cx).more_trigger.is_focused(w));
            w.click("approval-more-trigger", cx);
            w.press("enter", cx);
            assert_eq!(w.find("approval-note-send").disabled(), Some(true));
            w.input("Vérifie le chemin.", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to(preview).len(), 2);
        assert!(mock.calls_to("harness_answer").is_empty());
        mock.set_override("harness_answer", Some(Arc::new(|params, _| {
            assert_eq!(params, json!({"cardId":"card-1","decision":"deny","scope":"once","note":"Vérifie le chemin."}));
            Box::pin(async { Err("Vérifie le chemin.".into()) })
        })));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("approval-note-send", cx);
            assert!(view.read(cx).editor.is_none());
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_answer").len(), 1);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(!store.read(cx).answering_card("card-1"));
            assert!(w.try_find("approval-note").is_none());
            assert!(w.try_find("approve-deny").is_some());
            store.update(cx, |s, _| {
                s.denial_note_protocol = None;
                s.card_write_diff_protocol = None;
            });
            view.update(cx, |_, cx| cx.notify());
            w.render_frame(cx);
            assert!(w.try_find("approval-more-trigger").is_none());
            assert!(w.try_find("approval-preview").is_none());
        }).unwrap();
    }
}
