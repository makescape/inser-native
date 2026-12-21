//! US27 · T140 : la fiche d'un enfant actif propose « Arrêter ce sous-agent », puis demande de
//! confirmer avec son nom et son tour. La confirmation envoie la clé vue (tâche, tour, id) au
//! store, qui la revalide : une vue ancienne ne vise jamais un autre enfant. Le résultat réel ou
//! inconnu reste affiché ; rien ne propose d'arrêter la session à la place. Les travailleurs, qui
//! ont leur propre session, s'ouvrent depuis leur ligne ; la session d'un travailleur nomme son
//! coordinateur.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled,
    div, px, relative,
};
use inser_agents::derive::display_state;
use inser_agents::thread::agents::{AgentStatus, ChildKey, StopOffer, StopPhase, TurnChild};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography::{self, Typography as _, size};

use super::AgentsTab;
use crate::review::ui::outline_button;
use crate::theme::ThreadTheme;
use crate::widgets::provider_icon::provider_icon;
use crate::widgets::status::status_label;

/// Une ligne d'état, lisible par le lecteur d'écran.
fn caption(id: &'static str, text: String, color: Rgba, cx: &App) -> AnyElement {
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .text_role(typography::CAPTION, cx)
        .line_height(relative(typography::leading::NORMAL))
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

impl AgentsTab {
    /// La commande d'arrêt d'un enfant, sa confirmation et son résultat ; `None` : rien à dire.
    pub(super) fn stop_panel(&self, child: &TurnChild, cx: &Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let running = child.agent.status == AgentStatus::Run;
        let Some(key) = child.key(&self.task_id) else {
            let unknown = tr("Turn unknown: this subagent can’t be stopped alone.", "Tour inconnu : ce sous-agent ne peut pas être arrêté seul.");
            return running.then(|| caption("agent-stop-unavailable", unknown.into(), t.fg_muted, cx));
        };
        let store = self.store.read(cx);
        let line = store.agent_stop_line(&key);
        let reason = store.agent_stop(&key).filter(|r| r.phase != StopPhase::Refused).and_then(|r| r.reason);
        let offer = store.agent_stop_offer(&key);
        // Le résultat gardé par le store prime : il se relit dans la langue du moment.
        let error = self.stop_error.as_ref().filter(|(k, _)| *k == key && line.is_none()).map(|(_, e)| e.clone());
        let confirming = self.confirm.as_ref().filter(|(k, _, epoch, profile)| {
            *k == key && *epoch == store.epoch && *profile == store.draft_profile()
        }).map(|(_, name, _, _)| name.clone());
        let mut parts: Vec<AnyElement> = vec![];
        if let Some(line) = &line {
            parts.push(caption("agent-stop-result", line.clone(), t.fg_soft, cx));
        }
        if let Some(reason) = reason {
            parts.push(caption("agent-stop-reason", tr_format!("Engine: {reason}", "Moteur : {reason}"), t.fg_muted, cx));
        }
        if let Some(error) = error {
            parts.push(caption("agent-stop-error", error, t.fg_soft, cx));
        }
        match offer {
            StopOffer::Ready if running => match confirming {
                Some(name) => parts.push(self.confirm_panel(key, name, cx)),
                None => {
                    let name = format!("{} · {}", inser_agents::thread::agents::agent_name(&child.agent), child.agent.id);
                    let epoch = store.epoch;
                    let profile = store.draft_profile();
                    let open = cx.listener(move |this: &mut AgentsTab, _, _, cx| {
                        this.confirm = Some((key.clone(), name.clone(), epoch, profile.clone()));
                        this.stop_error = None;
                        cx.notify();
                    });
                    parts.push(div().flex().child(outline_button("agent-stop-open", tr("Stop this subagent", "Arrêter ce sous-agent"), false, open, cx)).into_any_element());
                }
            },
            StopOffer::Pending if running => {
                let pending = tr(
                    "A stop is waiting for its answer in this session. Nothing else can be sent until then.",
                    "Un arrêt attend sa réponse dans cette session. Rien d’autre ne peut partir d’ici là.",
                );
                parts.push(caption("agent-stop-pending", pending.into(), t.fg_muted, cx));
            }
            StopOffer::Unavailable(reason) if running && line.is_none() => parts.push(caption("agent-stop-unavailable", reason, t.fg_muted, cx)),
            _ => {}
        }
        (!parts.is_empty()).then(|| div().id("agent-stop").flex().flex_col().gap(px(6.0)).children(parts).into_any_element())
    }

    /// « Arrêter « nom » (tour N) ? » : Annuler, ou Arrêter ce sous-agent. Échap annule.
    fn confirm_panel(&self, key: ChildKey, name: String, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let turn = key.turn;
        let question = tr_format!(
            "Stop “{name}” (turn {turn})? Only this subagent stops. The session, its other subagents and its workers continue.",
            "Arrêter « {name} » (tour {turn}) ? Seul ce sous-agent s’arrête. La session, ses autres sous-agents et ses travailleurs continuent."
        );
        let cancel = cx.listener(|this: &mut AgentsTab, _, _, cx| {
            this.confirm = None;
            cx.notify();
        });
        let stop = cx.listener(move |this: &mut AgentsTab, _, _, cx| {
            let Some((selected, _, epoch, profile)) = this.confirm.take() else { return };
            let current = this.store.read(cx);
            if selected != key || epoch != current.epoch || profile != current.draft_profile() {
                cx.notify();
                return;
            }
            // La clé vue à l'ouverture : le store la revalide (tour, id, capacité, lien).
            let sent = this.store.update(cx, |s, cx| s.stop_agent(&key, cx));
            this.stop_error = sent.err().map(|e| (key.clone(), e));
            cx.notify();
        });
        div()
            .id("agent-stop-confirm")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.raised)
            .p(px(10.0))
            .on_key_down(cx.listener(|this: &mut AgentsTab, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.confirm = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("agent-stop-question")
                    .role(gpui_kit::Role::Alert)
                    .aria_label(question.clone())
                    .text_size(typography::scaled(size::XS, cx))
                    .line_height(relative(typography::leading::NORMAL))
                    .text_color(t.fg_soft)
                    .child(question)
                    .test_support(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(outline_button("agent-stop-cancel", tr("Cancel", "Annuler"), false, cancel, cx))
                    .child(outline_button("agent-stop-do", tr("Stop this subagent", "Arrêter ce sous-agent"), false, stop, cx)),
            )
            .into_any_element()
    }

    /// Les travailleurs de cette session : chacun ouvre sa propre session (Alt : à côté).
    pub(super) fn worker_rows(&self, workers: &[String], cx: &App) -> Option<AnyElement> {
        if workers.is_empty() {
            return None;
        }
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let store = self.store.read(cx);
        let heading = tr("Workers · own session", "Travailleurs · session propre");
        let rows: Vec<AnyElement> = workers
            .iter()
            .map(|id| {
                let task = store.tasks.get(id);
                let title = store.title_of(id);
                let last = store.logs.get(id).and_then(|log| {
                    inser_agents::thread::mission::worker_messages(&log.entries, "", 8)
                        .into_iter().rev()
                        .find(|(role, _)| *role == inser_agents::harness::Role::Assistant)
                        .map(|(_, text)| text.chars().take(180).collect::<String>())
                });
                let engine = task.map(|t| t.engine.clone()).unwrap_or_default();
                let asking = store.cards.values().any(|c| c.task_id == *id) || store.questions.values().any(|q| q.task_id == *id);
                let state = task.map(|t| status_label(display_state(t.state, asking))).unwrap_or_default();
                let (handle, open) = (self.store.clone(), id.clone());
                Button::new(SharedString::from(format!("worker-{id}")))
                    .accessibility_label(tr_format!("{title} · own session", "{title} · session propre"))
                    .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                    .line_height(relative(typography::leading::NORMAL))
                    .flex()
                    .min_h(px(32.0))
                    .w_full()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(px(6.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(th.accent))
                    .on_click(move |e, _, cx| handle.update(cx, |s, cx| s.open_session(&open, e.modifiers().alt, cx)))
                    .child(provider_icon(&engine, 15.0, th.foreground, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().text_size(typography::scaled(size::XS, cx)).text_color(th.foreground).child(title))
                            .when_some(last, |d, text| d.child(div().truncate().text_role(typography::CAPTION, cx).text_color(th.muted_fg).child(text)))
                            .child(div().truncate().text_role(typography::CAPTION, cx).text_color(th.muted_fg).child(tr(
                                "Own session · opens its thread",
                                "Session propre · ouvre son fil",
                            ))),
                    )
                    .child(div().flex_none().text_role(typography::CAPTION, cx).text_color(th.muted_fg).child(state))
                    .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::ChevronRight).with_size(px(14.0))))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .id("Travailleurs")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(heading)
                        .px(px(10.0))
                        .text_role(typography::SECTION_HEADER, cx)
                        .text_color(th.muted_fg)
                        .child(heading),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// La session d'un travailleur nomme son coordinateur et l'ouvre.
    pub(super) fn parent_line(&self, parent: &str, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let title = self.store.read(cx).title_of(parent);
        let text = tr_format!("Worker of “{title}”, with its own session.", "Travailleur de « {title} », avec sa propre session.");
        let (handle, open) = (self.store.clone(), parent.to_string());
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .child(
                div()
                    .id("agents-parent")
                    .role(gpui_kit::Role::Label)
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_role(typography::META, cx)
                    .text_color(t.fg_muted)
                    .child(text)
                    .test_support(),
            )
            .child(outline_button(
                "agents-parent-open",
                tr("Open parent session", "Ouvrir la session parente"),
                false,
                move |e, _, cx| handle.update(cx, |s, cx| s.open_session(&open, e.modifiers().alt, cx)),
                cx,
            ))
            .into_any_element()
    }
}
