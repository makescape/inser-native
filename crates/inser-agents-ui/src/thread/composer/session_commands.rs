//! Les commandes locales passent par les mêmes choix que les boutons du fil.
use inser_agents::harness::{Block, HarnessClient, MessageKind, Role, current_harness_client};
use inser_agents::store::history::RewindPhase;
use inser_agents::thread::rows::AssistantRow;

use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FreshState {
    Armed,
    Sending,
    Uncertain,
}

/// Une décision pour le prochain message seulement. Le bouton doit rester atteignable
/// même dans un volet étroit ou après une réponse perdue.
fn fresh_banner(
    state: FreshState, width: gpui_kit::Pixels, th: ThreadTheme, cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::AnyElement {
    let (info, action) = match state {
        FreshState::Armed => (tr(
            "The next message starts without earlier messages. Your thread and files stay in place.",
            "Le prochain message part sans les anciens messages. Le fil et les fichiers restent.",
        ), Some(tr("Keep context", "Garder le contexte"))),
        FreshState::Sending => (tr("Sending without earlier messages…", "Envoi sans les anciens messages…"), None),
        FreshState::Uncertain => (tr(
            "Delivery unconfirmed. Check the thread before retrying with the same message.",
            "Réception non confirmée. Vérifie le fil avant de réessayer avec le même message.",
        ), Some(tr("Stop retrying", "Renoncer à réessayer"))),
    };
    let narrow = width < th.rem(32.);
    div()
        .flex().min_w_0().flex_none().w_full().gap(px(6.)).mb(px(6.)).px(px(8.)).py(px(6.))
        .rounded(px(8.)).bg(th.card).border_1().border_color(th.border)
        .map(|d| if narrow { d.flex_col().items_start() } else { d.items_center() })
        .child(div().id("composer-fresh-context").role(gpui_kit::Role::Label).aria_label(info)
            .min_w_0().whitespace_normal().map(|d| if narrow { d.w_full() } else { d.flex_1() })
            .th_role(typography::QUEUE_ITEM, &th)
            .text_color(if state == FreshState::Uncertain { th.warning_fg } else { th.foreground })
            .child(info).test_support())
        .when_some(action, |d, label| d.child(
            gpui_kit::base::Button::new("composer-keep-context")
                .accessibility_label(label).focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(th.ring)]))
                .flex().flex_none().items_center().h(th.rem(1.5)).px(px(8.)).rounded(px(8.))
                .th_role(typography::BUTTON_SM, &th).bg(th.secondary).text_color(th.foreground)
                .whitespace_nowrap().cursor_pointer().hover(move |d| d.bg(th.accent))
                .child(label).on_click(move |_, w, cx| cancel(w, cx))
        ))
        .into_any_element()
}

fn fresh_text_only() -> &'static str {
    tr(
        "Use plain text without commands, attachments or goals. Check the draft before sending.",
        "Écris un texte sans commande, pièce jointe ni objectif. Relis le brouillon avant l’envoi.",
    )
}

/// Dernière parole du dernier tour. Les outils et notices qui suivent sont permis,
/// une interruption, une nouvelle question ou un point d'étape ne le sont pas.
fn latest_reply(store: &AgentsStore, id: &str) -> Option<AssistantRow> {
    let log = store.logs.get(id).filter(|log| log.loaded)?;
    for entry in log.entries.iter().rev() {
        if entry.is_turn_interruption() || entry.role == Role::User {
            return None;
        }
        if entry.role == Role::Assistant
            && let Some((block, text)) = entry.content.iter().enumerate().rev()
                .find_map(|(i, b)| Block::message_text(b).filter(|t| !t.trim().is_empty()).map(|text| (i, text)))
        {
            return (entry.message != Some(MessageKind::Progress)).then(|| AssistantRow {
                id: format!("{}:{block}", entry.seq), ts: entry.ts_ms, text: text.to_owned(),
                progress: false, shown: vec![],
            });
        }
    }
    None
}

/// Garde le destinataire de la frappe, même si une autre connexion montre depuis un
/// fil de même identifiant. Seul /fork garde aussi la réponse vue à cet instant.
pub(super) struct CommandTarget {
    client: HarnessClient,
    epoch: u64,
    profile: String,
    repo: String,
    instance: String,
    detached: bool,
    revision: i64,
    last: Option<(i64, Option<i64>)>,
    typed: Option<u64>,
    reply: Option<AssistantRow>,
}

fn active(s: &AgentsStore, id: &str) -> bool {
    s.is_detached(id) || s.shown_panes().get(s.active_pane()).is_some_and(|active| active == id)
}

impl CommandTarget {
    pub(super) fn read(id: &str, text: &str, cx: &App) -> Option<Self> {
        let tail = text.trim_start().strip_prefix('/')?;
        let word = tail.split_once(char::is_whitespace).map_or(tail, |(word, _)| word);
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let task = s.tasks.get(id)?;
        let detached = s.is_detached(id);
        if !s.connected || !s.session_connected(id) || !s.can_move_session(id) || s.switching_harness()
            || task.task_id != id || s.released_copy(id).is_some()
            || !active(s, id)
        {
            return None;
        }
        let fork = "fork".get(..word.len()).is_some_and(|prefix| word.eq_ignore_ascii_case(prefix));
        Some(Self {
            client: current_harness_client(cx)?, epoch: s.epoch, profile: s.draft_profile(), repo: task.repo.clone(),
            instance: task.instance.clone(), detached, revision: s.transcript_revision(id),
            last: s.logs.get(id).filter(|log| log.loaded).and_then(|log| log.entries.last()).map(|e| (e.seq, e.turn)),
            typed: None,
            reply: if fork { latest_reply(s, id) } else { None },
        })
    }

    /// Les restaurations de brouillon et les insertions d’outils initialisent le
    /// champ sans frappe. Aucune ne doit à elle seule pouvoir armer /clear.
    pub(super) fn typed(mut self, revision: u64) -> Self {
        self.typed = Some(revision);
        self
    }

    fn same(&self, now: &Self, command: CommandId) -> bool {
        self.client.same(&now.client) && self.epoch == now.epoch && self.profile == now.profile
            && self.repo == now.repo && self.instance == now.instance && self.detached == now.detached
            && (command != CommandId::Clear || self.revision == now.revision && self.last == now.last)
            && (command != CommandId::Fork || self.revision == now.revision && self.reply == now.reply)
    }
}

impl Composer {
    pub(super) fn fresh_state(&self, cx: &App) -> Option<FreshState> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let id = &self.task_id;
        if s.fresh_context_sending(id) {
            Some(FreshState::Sending)
        } else if s.fresh_context_uncertain(id) {
            Some(FreshState::Uncertain)
        } else {
            s.fresh_context_armed(id).then_some(FreshState::Armed)
        }
    }

    pub(super) fn fresh_notice(
        &self, width: gpui_kit::Pixels, th: ThreadTheme, cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let state = self.fresh_state(cx)?;
        let me = cx.entity();
        let epoch = self.epoch;
        let task = self.task_id.clone();
        Some(fresh_banner(state, width, th, move |w, cx| {
            me.update(cx, |c, cx| {
                let store = AgentsStore::global(cx);
                let s = store.read(cx);
                if epoch != s.epoch || c.task_id != task || c.fresh_state(cx) != Some(state)
                    || state == FreshState::Sending || !active(s, &task)
                {
                    return;
                }
                store.update(cx, |s, cx| s.cancel_fresh_context(&task, cx));
                c.refusal = None;
                c.focus(w, cx);
                cx.notify();
            });
        }))
    }

    fn plain_draft(&self, text: &str, cx: &mut App) -> bool {
        let id = &self.task_id;
        let drafts = self.drafts.read(cx);
        !drafts.excerpts_hidden(id) && !drafts.reading_attachments(id) && drafts.correction_id(id).is_none()
            && drafts.drafts.get(id).is_some_and(|d| d.text == text && d.files.is_empty())
            && !self.capture.read(cx).is_open() && !self.input.read(cx).is_composing()
            && !self.saved.open && !self.asking
            && QuoteDesk::global(cx).read(cx).picking(id).is_none()
            && ExcerptInbox::global(cx).read(cx).pending_for(id).is_none()
            && inser_agents::compose::prompts::PromptInserts::global(cx).read(cx).pending(id, text).is_none()
    }

    pub(super) fn refuse_fresh(&mut self, cx: &mut Context<Self>) {
        self.refusal = Some((fresh_text_only().into(), false));
        cx.notify();
    }

    /// Ce chemin ne rejoint jamais la file, même si le fil a changé ou si la réponse
    /// se perd. Le store reste responsable du brouillon après fermeture de la vue.
    pub(super) fn send_fresh(&mut self, text: String, cx: &mut Context<Self>) {
        if self.fresh_state(cx) == Some(FreshState::Sending) || text.trim().is_empty() || self.held_for_review(cx) {
            return;
        }
        let id = self.task_id.clone();
        if text.trim_start().starts_with(['/', '!']) || !self.plain_draft(&text, cx) || !self.command_alone(cx) {
            return self.refuse_fresh(cx);
        }
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if self.epoch != s.epoch || !active(s, &id) || !s.session_connected(&id) || s.switching_harness() {
            self.refusal = Some((tr(
                "The session changed. Check the thread before sending.",
                "La session a changé. Vérifie le fil avant l’envoi.",
            ).into(), false));
            cx.notify();
            return;
        }
        let (choice, fast) = self.choice(cx);
        let mode = session_mode(store.read(cx), &id, &choice);
        if mode.mode.is_none() && mode.notice.is_some() {
            cx.notify();
            return;
        }
        let message = ComposedMessage {
            text, files: vec![], mode: mode.mode,
            choice: TurnChoice { model: choice.model, effort: choice.effort, fast: Some(fast) },
        };
        let epoch = self.epoch;
        self.refusal = None;
        let result = store.update(cx, |s, cx| s.send_fresh_checked_draft(&id, message, cx));
        cx.spawn(async move |this, cx| {
            if let Err(why) = result.await {
                let _ = this.update(cx, |c, cx| {
                    if c.task_id == id && store.read(cx).epoch == epoch {
                        c.refusal = Some((why, false));
                        cx.notify();
                    }
                });
            }
        }).detach();
        cx.notify();
    }

    fn command_alone(&self, cx: &mut App) -> bool {
        !self.goal_mode(cx) && self.asked.is_none() && self.defining.is_none() && self.editing.is_none()
            && self.reading.is_none() && !self.busy(cx) && !self.reviewing_relay() && !self.attach.read(cx).reading()
            && self.attach.read(cx).files(cx).is_empty() && self.excerpt_count(cx) == 0
    }

    pub(super) fn session_command(&mut self, command: CommandId, argument: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.held_for_review(cx) {
            return;
        }
        match self.try_session_command(command, argument, w, cx) {
            Ok(()) => {
                self.set_text("", Some(0), w, cx);
                if command == CommandId::Clear {
                    self.focus(w, cx);
                }
            }
            Err(reason) => {
                self.refusal = Some((reason, false));
                cx.notify();
            }
        }
    }

    fn try_session_command(&self, command: CommandId, argument: &str, w: &Window, cx: &mut App) -> Result<(), String> {
        let id = &self.task_id;
        let text = self.text(cx);
        let changed = tr(
            "The session, reply or draft changed. Review the thread and type the command again.",
            "La session, la réponse ou le brouillon a changé. Relis le fil et retape la commande.",
        );
        let current = CommandTarget::read(id, &text, cx).ok_or_else(|| tr(
            "Open the session on its connected host to use this command.",
            "Ouvre la session sur son hôte connecté pour utiliser cette commande.",
        ))?;
        if self.epoch != current.epoch || !self.command_target.as_ref().is_some_and(|seen| seen.same(&current, command))
            || self.drafts.read(cx).drafts.get(id).is_none_or(|draft| draft.text != text)
        {
            return Err(changed.into());
        }
        if self.fresh_state(cx).is_some() {
            return Err(fresh_text_only().into());
        }
        if !self.command_alone(cx) {
            return Err(tr(
                "Use this command on its own, without attachments, goal mode or an operation in progress.",
                "Utilise cette commande seule, sans pièce jointe, mode objectif ni opération en cours.",
            ).into());
        }
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if let Some(reason) = s.read_only_service() {
            return Err(reason.into());
        }
        if matches!(command, CommandId::Side | CommandId::Btw) {
            return crate::review::SideChat::open_draft(id, argument, w, cx).map_err(str::to_owned);
        }
        if command == CommandId::Clear {
            if !argument.is_empty() {
                return Err(tr(
                    "/clear takes no arguments. Use it alone, then write your next message.",
                    "/clear n’accepte pas d’argument. Utilise-la seule, puis écris ton prochain message.",
                ).into());
            }
            if self.command_target.as_ref().and_then(|seen| seen.typed) != Some(self.drafts.read(cx).edit_revision(id)) {
                return Err(changed.into());
            }
            if !self.plain_draft(&text, cx) {
                return Err(fresh_text_only().into());
            }
            return store.update(cx, |s, cx| s.arm_fresh_context(id, cx));
        }
        if !argument.is_empty() {
            return Err(tr(
                "/fork takes no arguments. Use it alone to start from the last reply.",
                "/fork n’accepte pas d’argument. Utilise-la seule pour partir de la dernière réponse.",
            ).into());
        }
        if let Some(blocker) = s.rewind_blocker(id) {
            return Err(blocker.into());
        }
        if s.rewind(id).is_some_and(|state| state.phase != RewindPhase::Settled) {
            return Err(tr("Finish the current history action first.", "Termine d’abord l’action en cours sur l’historique.").into());
        }
        let Some(row) = current.reply else {
            return Err(tr("Wait for a final reply before using /fork.", "Attends une réponse finale avant d’utiliser /fork.").into());
        };
        if !s.response_host(cx) || s.response_turn(id, &row).is_none() {
            return Err(tr(
                "This session cannot fork from the last reply on this host.",
                "Cet hôte ne permet pas de partir de la dernière réponse dans cette session.",
            ).into());
        }
        store.update(cx, |s, cx| s.open_response_fork(id, &row, cx)).detach();
        Ok(())
    }
}
