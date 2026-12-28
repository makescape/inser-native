//! Aperçu local d’un nouveau brouillon. Une question et les réponses qui la suivent
//! restent ensemble, y compris au-delà de la dernière page visible dans l’archive.

use super::*;
use inser_agents::persist::imports::EXCERPT_MAX_CHARS;
use inser_core::backend::imports::HistoryRole;

const EXCHANGES: usize = 3;
const MESSAGES: usize = 6;

pub(super) enum Recent {
    Ready { first: usize, text: SharedString },
    Unavailable,
}

impl Recent {
    fn new(thread: &ArchivedThread) -> Self {
        let mut result = Self::Unavailable;
        let end = thread.messages.len();
        for (first, _) in thread.messages.iter().enumerate().rev()
            .take(MESSAGES)
            .filter(|(_, message)| message.role == HistoryRole::User)
            .take(EXCHANGES)
        {
            // Le plafond porte sur le texte réellement cité, avec rôles et sauts de ligne.
            // N'omettre ni la question la plus récente ni une partie de sa réponse.
            let Ok(text) = excerpt_text(thread, &(first..end).collect::<Vec<_>>()) else { break };
            result = Self::Ready { first, text: text.into() };
        }
        result
    }
}

impl ImportHistoryPanel {
    pub(super) fn show_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frozen(cx) || self.recent.is_some() {
            return;
        }
        if self.profile_changed(cx) {
            self.notice = Some(Notice::ProfileChanged);
            return cx.notify();
        }
        let Some(thread) = &self.open else { return };
        self.notice = None;
        self.recent = Some(Recent::new(thread));
        window.focus(&self.recent_focus, cx);
        cx.notify();
    }

    pub(super) fn recent_view(&self, recent: &Recent, thread: &ArchivedThread, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let limits = tr_format!(
            "Up to {EXCHANGES} exchanges, {MESSAGES} messages and {EXCERPT_MAX_CHARS} characters.",
            "Au plus {EXCHANGES} échanges, {MESSAGES} messages et {EXCERPT_MAX_CHARS} caractères."
        );
        let mut body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(8.))
            .child(text_line("import-recent-title", tr("Draft preview", "Aperçu du brouillon"), t.fg, cx))
            .child(text_line("import-recent-note", tr(
                "This starts a new draft for a new conversation. Nothing is sent.",
                "Seul un nouveau brouillon sera créé, pour une nouvelle conversation. Aucun envoi."
            ), t.fg_muted, cx))
            .child(text_line("import-recent-limits", limits, t.fg_muted, cx));
        let mut actions = line().child(
            Button::new("import-recent-cancel")
                .track_focus(&self.recent_focus)
                .label(tr("Cancel", "Annuler"))
                .on_click(cx.listener(|p, _, w, cx| { p.cancel_recent(w, cx); })),
        );
        if let Recent::Ready { first, text } = recent {
            let (start, end, len) = (first + 1, thread.messages.len(), text.chars().count());
            let range = tr_format!(
                "Messages {start}–{end} of {end} · {len}/{EXCERPT_MAX_CHARS} characters",
                "Messages {start}–{end} sur {end} · {len}/{EXCERPT_MAX_CHARS} caractères"
            );
            body = body.child(text_line("import-recent-count", range, t.fg, cx));
            let skipped = thread.skipped_total;
            if skipped > 0 {
                let warning = tr_format!(
                    "Skipped source records · {skipped}. This archive may be incomplete.",
                    "Lignes écartées à l’import · {skipped}. Cette archive peut être incomplète."
                );
                body = body.child(text_line("import-recent-omitted", warning, t.diag_warning, cx));
            }
            let shortened = thread.messages.iter().enumerate().skip(*first)
                .filter(|(_, m)| m.truncated)
                .map(|(i, _)| (i + 1).to_string())
                .collect::<Vec<_>>();
            if !shortened.is_empty() {
                let positions = shortened.join(", ");
                let warning = tr_format!("Shortened during import · {positions}", "Messages tronqués à l’import · {positions}");
                body = body.child(text_line("import-recent-truncated", warning, t.diag_warning, cx));
            }
            body = body.child(
                div()
                    .id("import-recent-preview")
                    .test_support()
                    .role(gpui_kit::Role::Label)
                    .aria_label(text.clone())
                    .min_w_0()
                    .flex_none()
                    .whitespace_normal()
                    .text_size(typography::scaled(typography::size::BODY, cx))
                    .text_color(t.fg)
                    .child(text.clone()),
            );
            actions = actions.child(
                Button::new("import-recent-confirm")
                    .tone(Tone::Raised)
                    .label(tr("Create draft", "Créer le brouillon"))
                    .on_click(cx.listener(|p, _, _, cx| {
                        if let Some(Recent::Ready { text, .. }) = &p.recent {
                            p.create_draft(text.to_string(), cx);
                        }
                    })),
            );
        } else {
            body = body.child(text_line("import-recent-unavailable", tr(
                "The last exchange cannot fit with its question. Choose individual messages instead.",
                "Le dernier échange ne tient pas avec sa question. Choisis les messages un par un."
            ), t.diag_warning, cx));
        }
        div()
            .id("import-recent-pane")
            .size_full()
            .flex()
            .flex_col()
            .px(px(20.))
            .py(px(16.))
            .gap(px(10.))
            .child(div().id("import-recent-content").min_h_0().min_w_0().flex_1().overflow_y_scroll().child(body))
            .when_some(self.notice(), |d, notice| d.child(text_line("import-notice", notice, t.diag_warning, cx)))
            .child(actions.flex_none())
            .into_any_element()
    }
}
