//! La mission pilotée dans l'onglet « Mission » (DEV-INS-8, AC-5.3 à AC-5.8) : l'instantané
//! versionné, la révision proposée avec ses différences, les actions de la mission et des
//! nœuds, les refus du harness tels quels. Montrée seulement si un instantané a été lu ; sinon
//! l'onglet garde son comportement historique. Logique : `inser_agents::review::missions`.

use gpui_kit::AppContext as _;
use gpui_kit::component::input::InputState;
use inser_agents::review::missions::operator::{
    ANSWER, DecisionScope, MissionSnapshot, PermittedAction, action_label, attempts_text, hold_reason_label, mission_state_label,
    node_state_label, refusal_text,
};
use inser_agents::review::missions::{MissionBoard, MissionRoute, ShownView, mission_route};
use inser_agents::review::tabs::ReviewTab;
use inser_agents::thread::mission::revision::{node_change_text, node_changes, plain, setting_changes};

use super::*;

/// Une ligne lisible, annoncée telle quelle.
fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
    let th = ThreadTheme::get(cx);
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .text_size(th.text(size::XS))
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

/// Une erreur ou un refus, avec son icône, annoncé tel quel.
fn error(id: &'static str, text: String, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let th = ThreadTheme::get(cx);
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap(px(6.0))
        .text_size(th.text(size::XS))
        .text_color(t.diag_error)
        .child(div().mt(px(2.0)).flex_none().child(Icon::new(Lucide::CircleAlert).with_size(px(13.0))))
        .child(div().min_w_0().child(text))
        .test_support()
        .into_any_element()
}

/// L'arrêt de la mission interrompt aussi le tour du coordinateur (AC-5.6).
pub fn stop_note() -> &'static str {
    tr(
        "Stopping pauses the mission and also interrupts the coordinator’s current turn.",
        "Arrêter met la mission en pause et interrompt aussi le tour en cours du coordinateur.",
    )
}

/// L'arrêt par la décision d'opérateur (Kernel 0.6.x) : il suspend le travail jusqu'à la reprise.
pub fn stop_decision_text() -> &'static str {
    tr(
        "Stopping halts the mission’s running work until you resume it.",
        "Arrêter suspend le travail en cours de la mission jusqu’à sa reprise.",
    )
}

/// L'état d'une mission : révision (abrégée), état, curseur du journal s'il est donné.
pub fn status_text(snap: &MissionSnapshot) -> String {
    let revision = short_id(&plain(&snap.revision));
    let state = mission_state_label(&snap.state);
    match snap.cursor {
        Some(cursor) => tr_format!("Revision {revision} · {state} · log cursor {cursor}", "Révision {revision} · {state} · curseur du journal {cursor}"),
        None => tr_format!("Revision {revision} · {state}", "Révision {revision} · {state}"),
    }
}

/// Le texte de la confirmation d'annulation.
pub fn cancel_text() -> &'static str {
    tr(
        "Cancelling is final. Workers receive the stop signal. Accepted work stays read-only and worktrees remain available.",
        "L’annulation est définitive : les travailleurs reçoivent l’arrêt. Le travail accepté reste en lecture seule et les worktrees restent consultables.",
    )
}

impl MissionTab {
    fn decide_button(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        scope: DecisionScope,
        action: &PermittedAction,
        shown: &ShownView,
        disabled: bool,
        cx: &App,
    ) -> AnyElement {
        let (missions, task, action_owned, shown) = (self.missions.clone(), self.task_id.to_string(), action.clone(), shown.clone());
        outline_button(id, action_label(&action.action), disabled, move |_, _, cx| {
            missions.update(cx, |m, cx| m.decide(&task, scope.clone(), action_owned.clone(), &shown, cx)).detach();
        }, cx)
    }

    /// Pause, reprise ou arrêt, par la route que [`mission_route`] donne (AC-5.6).
    fn send_mission_action(&self, action: &PermittedAction, shown: &ShownView, plan_control: bool, snap: &MissionSnapshot) -> impl Fn(&mut App) + 'static {
        let route = mission_route(snap, &action.action, plan_control);
        let (missions, task, shown, action) = (self.missions.clone(), self.task_id.to_string(), shown.clone(), action.clone());
        move |cx: &mut App| match route {
            MissionRoute::PlanControl(control) => missions.update(cx, |m, cx| m.control_mission(&task, control, &shown, cx)).detach(),
            MissionRoute::Decision => missions.update(cx, |m, cx| m.decide(&task, DecisionScope::Mission, action.clone(), &shown, cx)).detach(),
        }
    }

    /// Un accord avant une action de la mission : texte, action, renoncer.
    fn confirmation(&self, id: &'static str, text: &'static str, yes: AnyElement, no: (&'static str, &'static str), cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let this = cx.entity().downgrade();
        let keep = outline_button(no.0, no.1, false, move |_, _, cx| {
            let _ = this.update(cx, |t, cx| {
                t.confirm_cancel = false;
                t.confirm_stop = false;
                cx.notify();
            });
        }, cx);
        div()
            .id(id)
            .role(gpui_kit::Role::Group)
            .aria_label(text)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.diag_warning)
            .p(px(10.0))
            .child(line(SharedString::from(format!("{id}-text")), text.into(), t.fg, cx))
            .child(div().flex().gap(px(8.0)).child(yes).child(keep))
            .test_support()
            .into_any_element()
    }

    fn mission_actions(&self, snap: &MissionSnapshot, shown: &ShownView, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let plan_control = self.store.read(cx).plan_control_offered();
        let mut row = div().flex().flex_wrap().gap(px(8.0));
        for (i, action) in snap.actions.iter().enumerate() {
            let button = match action.action.as_str() {
                // Pause et reprise : `harness_plan_control` s'il est annoncé, sinon la décision (AC-5.6).
                "pause" | "resume" => {
                    let send = self.send_mission_action(action, shown, plan_control, snap);
                    outline_button(("mission-action", i), action_label(&action.action), !enabled, move |_, _, cx| send(cx), cx)
                }
                // L'arrêt et l'annulation demandent un accord.
                name @ ("stop" | "cancel") => {
                    let this = cx.entity().downgrade();
                    let open = if name == "stop" { self.confirm_stop } else { self.confirm_cancel };
                    let stop = name == "stop";
                    outline_button(("mission-action", i), action_label(name), !enabled || open, move |_, _, cx| {
                        let _ = this.update(cx, |t, cx| {
                            t.confirm_stop = stop;
                            t.confirm_cancel = !stop;
                            cx.notify();
                        });
                    }, cx)
                }
                _ => self.decide_button(("mission-action", i), DecisionScope::Mission, action, shown, !enabled, cx),
            };
            row = row.child(button);
        }
        let t = *cx.tokens();
        let mut out = div().flex().flex_col().gap(px(6.0)).child(row);
        let stop = snap.actions.iter().find(|a| a.action == "stop").cloned();
        // L'arrêt par `harness_plan_control` interrompt aussi le tour du coordinateur : l'écran le dit.
        let stop_by_control = stop.as_ref().is_some_and(|a| matches!(mission_route(snap, &a.action, plan_control), MissionRoute::PlanControl(_)));
        if stop_by_control {
            out = out.child(line("mission-stop-note", stop_note().into(), t.fg_muted, cx));
        }
        if self.confirm_stop && let Some(stop) = stop {
            let send = self.send_mission_action(&stop, shown, plan_control, snap);
            let this = cx.entity().downgrade();
            let yes = outline_button("mission-stop-yes", action_label("stop"), !enabled, move |_, _, cx| {
                let _ = this.update(cx, |t, cx| {
                    t.confirm_stop = false;
                    cx.notify();
                });
                send(cx);
            }, cx);
            let text = if stop_by_control { stop_note() } else { stop_decision_text() };
            out = out.child(self.confirmation("mission-stop-confirm", text, yes, ("mission-stop-no", tr("Keep running", "Laisser continuer")), cx));
        }
        if self.confirm_cancel {
            let cancel = snap.actions.iter().find(|a| a.action == "cancel").cloned();
            let this = cx.entity().downgrade();
            let keep = outline_button("mission-cancel-no", tr("Keep mission", "Garder la mission"), false, move |_, _, cx| {
                let _ = this.update(cx, |t, cx| {
                    t.confirm_cancel = false;
                    cx.notify();
                });
            }, cx);
            let mut confirm = div()
                .id("mission-cancel-confirm")
                .role(gpui_kit::Role::Group)
                .aria_label(cancel_text())
                .flex()
                .flex_col()
                .gap(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.diag_warning)
                .p(px(10.0))
                .child(line("mission-cancel-text", cancel_text().into(), t.fg, cx));
            let mut buttons = div().flex().gap(px(8.0));
            if let Some(cancel) = cancel {
                let (missions, task, shown, this) = (self.missions.clone(), self.task_id.to_string(), shown.clone(), cx.entity().downgrade());
                buttons = buttons.child(outline_button("mission-cancel-yes", action_label("cancel"), !enabled, move |_, _, cx| {
                    let _ = this.update(cx, |t, cx| {
                        t.confirm_cancel = false;
                        cx.notify();
                    });
                    missions.update(cx, |m, cx| m.decide(&task, DecisionScope::Mission, cancel.clone(), &shown, cx)).detach();
                }, cx));
            }
            confirm = confirm.child(buttons.child(keep));
            out = out.child(confirm.test_support());
        }
        out.into_any_element()
    }

    fn proposal(&self, snap: &MissionSnapshot, shown: &ShownView, enabled: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = snap.proposal.as_ref()?;
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let title_of = |id: &str| {
            p.nodes.iter().find(|n| n.id == id).map(|n| n.title.clone())
                .or_else(|| snap.nodes.iter().find(|n| n.id == id).map(|n| n.title.clone()))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| id.to_string())
        };
        let title = tr_format!("Proposed revision {}", "Révision proposée {}", short_id(&plain(&p.revision)));
        let mut out = div()
            .id("mission-proposal")
            .flex()
            .flex_col()
            .gap(px(6.0))
            .border_t_1()
            .border_color(t.divider)
            .pt(px(10.0))
            .child(div().id("mission-proposal-title").role(gpui_kit::Role::Heading).aria_label(title.clone())
                .th_role(typography::LABEL, &th).text_color(t.fg).child(title).test_support());
        for (i, n) in p.nodes.iter().enumerate() {
            let mut parts = vec![if n.title.is_empty() { n.id.clone() } else { n.title.clone() }];
            if !n.after.is_empty() {
                parts.push(tr_format!("after {}", "après {}", n.after.join(", ")));
            }
            if let Some(engine) = &n.engine {
                parts.push(match &n.model { Some(model) => format!("{engine} · {model}"), None => engine.clone() });
            }
            match &n.touches {
                Some(paths) if paths.is_empty() => parts.push(tr("no paths", "aucun chemin").into()),
                Some(paths) => parts.push(tr_format!("paths {}", "chemins {}", paths.join(", "))),
                None => {}
            }
            if let Some(max) = n.max_attempts {
                parts.push(tr_format!("{max} attempts max", "{max} tentatives max"));
            }
            out = out.child(line(("mission-proposal-node", i), parts.join(" · "), t.fg, cx));
            if !n.prompt.is_empty() {
                out = out.child(line(("mission-proposal-prompt", i), bounded(&n.prompt, 1200).0, t.fg_soft, cx));
            }
            if let Some(done) = &n.done_when {
                out = out.child(line(("mission-proposal-done", i), tr_format!("Done when: {done}", "Fini quand : {done}"), t.fg_muted, cx));
            }
        }
        let before: Vec<_> = snap.nodes_before().iter().map(|n| n.def()).collect();
        let changes = node_changes(&before, &p.nodes);
        if changes.is_empty() {
            out = out.child(line("mission-proposal-unchanged", tr("No node changes.", "Aucun nœud modifié.").into(), t.fg_muted, cx));
        }
        for (i, change) in changes.iter().enumerate() {
            out = out.child(line(("mission-proposal-change", i), node_change_text(change, title_of), t.fg, cx));
        }
        for (i, s) in setting_changes(snap.settings_before(), &p.settings).iter().enumerate() {
            let none = || tr("none", "aucune").to_string();
            let text = format!("{} : {} → {}", s.name, s.before.clone().unwrap_or_else(none), s.after.clone().unwrap_or_else(none));
            out = out.child(line(("mission-proposal-setting", i), text, t.fg, cx));
        }
        let invalidates = match &p.invalidates {
            Some(list) if list.is_empty() => tr("Approving invalidates no node.", "L’approbation n’invalide aucun nœud.").to_string(),
            Some(list) => {
                let names = list.iter().map(|id| title_of(id)).collect::<Vec<_>>().join(", ");
                tr_format!("Approving invalidates: {names}", "L’approbation invalide : {names}")
            }
            None => tr("The harness did not say what this revision invalidates.", "Le harness n’indique pas ce que cette révision invalide.").to_string(),
        };
        out = out.child(line("mission-proposal-invalidates", invalidates, t.diag_warning, cx));
        let mut buttons = div().flex().flex_wrap().gap(px(8.0));
        for (i, action) in p.actions.iter().enumerate() {
            buttons = buttons.child(self.decide_button(("mission-proposal-action", i), DecisionScope::Proposal, action, shown, !enabled, cx));
        }
        Some(out.child(buttons).into_any_element())
    }

    /// Répondre à la question d'un nœud (AC-5.7) : un champ et l'action `answer` permise.
    fn answer_row(&self, i: usize, node: &str, action: &PermittedAction, shown: &ShownView, enabled: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.answer_input.clone()?;
        let t = *cx.tokens();
        let (missions, task, node, action, shown, field) = (self.missions.clone(), self.task_id.to_string(), node.to_string(), action.clone(), shown.clone(), input.clone());
        let send = outline_button(("mission-answer-send", i), action_label(ANSWER), !enabled, move |_, _, cx| {
            let text = field.read(cx).value().to_string();
            missions.update(cx, |m, cx| m.answer(&task, &node, action.clone(), &text, &shown, cx)).detach();
        }, cx);
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id(("mission-answer", i))
                    .flex_1()
                    .min_w_0()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(8.0))
                    .child(inser_ui::field::bare_input(&input, typography::INPUT, cx).aria_label(tr("Answer to the question", "Réponse à la question")).disabled(!enabled)),
            )
            .child(send)
            .into_any_element()
            .into()
    }

    fn board_nodes(&mut self, snap: &MissionSnapshot, shown: &ShownView, enabled: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // La proposition est la révision courante : ses nœuds sont montrés dans la proposition.
        if snap.proposal_is_current() {
            return Vec::new();
        }
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let known: Vec<bool> = snap.nodes.iter().map(|n| n.session.as_ref().is_some_and(|s| self.store.read(cx).tasks.contains_key(s))).collect();
        if snap.nodes.iter().any(|n| n.actions.iter().any(|a| a.action == ANSWER)) && self.answer_input.is_none() {
            self.answer_input = Some(cx.new(|cx| InputState::new(window, cx).placeholder(tr("Your answer", "Ta réponse"))));
        }
        let mut rows = Vec::new();
        for (i, n) in snap.nodes.iter().enumerate() {
            let title = if n.title.is_empty() { n.id.clone() } else { n.title.clone() };
            let mut parts = vec![title.clone()];
            parts.extend(Some(node_state_label(&n.state)).filter(|s| !s.is_empty()));
            parts.extend(attempts_text(n));
            parts.extend(n.hold_reason.as_deref().map(hold_reason_label));
            let label = parts.join(" · ");
            let color = match n.state.as_str() {
                "delivered" => t.git_added,
                "held" | "question" | "permission" => t.diag_warning,
                "cancelled" => t.fg_muted,
                _ => t.fg,
            };
            let mut row = div()
                .id(("mission-board-node", i))
                .role(gpui_kit::Role::Group)
                .aria_label(label.clone())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .border_l_2()
                .border_color(color)
                .pl(px(8.0))
                .child(div().th_role(typography::LABEL, &th).text_color(t.fg).child(title))
                .child(div().text_size(th.text(size::XS)).text_color(t.fg_soft).child(parts[1..].join(" · ")));
            if let Some(q) = &n.question {
                row = row.child(line(("mission-board-question", i), tr_format!("Question {q}", "Question {q}"), t.diag_warning, cx));
            }
            let answer = n.actions.iter().find(|a| a.action == ANSWER && a.targeted());
            if let Some(answer_row) = answer.and_then(|action| self.answer_row(i, &n.id, action, shown, enabled, cx)) {
                row = row.child(answer_row);
            }
            let mut buttons = div().flex().flex_wrap().gap(px(6.0));
            for (j, action) in n.actions.iter().enumerate().filter(|(_, a)| a.action != ANSWER) {
                // Une action sans cible fournie par le harness reste inactive.
                buttons = buttons.child(self.decide_button(
                    ("mission-node-action", i * 32 + j),
                    DecisionScope::Node(n.id.clone()),
                    action,
                    shown,
                    !enabled || !action.targeted(),
                    cx,
                ));
            }
            if known[i] && let Some(session) = n.session.clone() {
                let (store, from, target) = (self.store.clone(), self.task_id.to_string(), session.clone());
                // Sans action `answer` du harness, la question se lit dans la session du travailleur.
                let open = if n.question.is_some() && answer.is_none() {
                    tr("Answer in worker session", "Répondre dans la session du travailleur")
                } else {
                    tr("Open worker session", "Ouvrir la session du travailleur")
                };
                buttons = buttons.child(outline_button(("mission-node-session", i), open, false, move |_, _, cx| {
                    store.update(cx, |s, cx| s.open_related_session(&from, &target, cx));
                }, cx));
                if n.worktree.is_some() {
                    let (store, from) = (self.store.clone(), self.task_id.to_string());
                    buttons = buttons.child(outline_button(("mission-node-worktree", i), tr("Open worktree (read-only)", "Ouvrir le worktree (lecture)"), false, move |_, _, cx| {
                        store.update(cx, |s, cx| s.open_related_session(&from, &session, cx));
                        ReviewTabs::global(cx).update(cx, |t, cx| t.show(&session, ReviewTab::Files, cx));
                    }, cx));
                }
            }
            rows.push(row.child(buttons).test_support().into_any_element());
        }
        rows
    }

    /// La mission pilotée : vide si aucun instantané n'a été lu (comportement historique).
    pub(super) fn board_section(&mut self, board: &MissionBoard, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(snap) = board.snapshot.clone() else {
            self.confirm_cancel = false;
            self.confirm_stop = false;
            return div().into_any_element();
        };
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let epoch = self.store.read(cx).epoch;
        let enabled = board.actions_enabled(epoch);
        let shown = ShownView::of(&snap);
        if !snap.actions.iter().any(|a| a.action == "cancel") {
            self.confirm_cancel = false;
        }
        if !snap.actions.iter().any(|a| a.action == "stop") {
            self.confirm_stop = false;
        }
        let status = status_text(&snap);
        let mut out = div()
            .id("mission-board")
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().id("mission-board-state").role(gpui_kit::Role::Heading).aria_label(status.clone())
                .th_role(typography::LABEL, &th).text_color(t.fg).child(status).test_support());
        if let Some(reason) = &snap.reason {
            // La raison du harness, telle quelle, dans sa phrase localisée (comme un refus, AC-5.8).
            out = out.child(line("mission-board-reason", tr_format!("Harness reason: {reason}", "Raison du harness : {reason}"), t.diag_warning, cx));
        }
        if let Some(raw) = &board.refusal {
            out = out.child(error("mission-board-refusal", refusal_text(raw), cx));
        }
        if let Some(e) = &board.read_error {
            out = out.child(error("mission-board-read-error", tr_format!("Mission state unavailable. {e}", "État de la mission indisponible. {e}"), cx));
        }
        if let Some(notice) = &board.notice {
            out = out.child(line("mission-board-notice", notice.clone(), t.diag_warning, cx));
        }
        if board.acting.is_some() {
            out = out.child(line("mission-board-acting", tr("Waiting for the harness…", "En attente du harness…").into(), t.fg_muted, cx));
        } else if !enabled && board.uncertain.is_none() && board.read_error.is_none() {
            out = out.child(line("mission-board-stale", tr("Reading the mission again…", "Relecture de la mission…").into(), t.fg_muted, cx));
        }
        out = out.child(self.mission_actions(&snap, &shown, enabled, cx));
        if let Some(p) = self.proposal(&snap, &shown, enabled, cx) {
            out = out.child(p);
        }
        out.children(self.board_nodes(&snap, &shown, enabled, window, cx)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    //! Fixture de recette (coordinateur) : `mission_pilotee_fixture_fr_en` ouvre l'onglet Mission
    //! d'une session simulée, avec le double sans coût, une retenue « échec déclaré » et une
    //! consigne révisée proposée ; elle parcourt approuver, annuler (confirmation puis renoncer),
    //! puis un refus du harness affiché tel quel, en anglais et en français.

    use std::sync::Arc;

    use super::super::tests::{ID, mission_window};
    use super::*;
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::harness::mock::mission::operator::MissionDouble;
    use inser_agents::review::missions::operator::{MISSION_DECIDE, MISSION_STATE};
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    const WORKER: &str = "desk-exemple-w-schema-1";
    const REFUSAL: &str = "stale decision: cancel does not target the current revision or attempt";

    fn label(window: gpui_kit::AnyWindowHandle, cx: &mut gpui_kit::TestAppContext, id: impl Into<gpui_kit::ElementId> + Clone) -> Option<String> {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id.clone()).and_then(|n| n.label().map(str::to_string))
        })
        .unwrap()
    }

    fn click(window: gpui_kit::AnyWindowHandle, cx: &mut gpui_kit::TestAppContext, id: impl Into<gpui_kit::ElementId>) {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn mission_pilotee_fixture_fr_en(cx: &mut gpui_kit::TestAppContext) {
        let (window, mock, _) = mission_window(cx);
        let double = MissionDouble::new(ID);
        double.report_failed("schema");
        double.propose_prompt("schema", "Ajoute le champ d'export, sans migration.");
        double.install(&mock);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, cx| {
            s.harness_methods = Some(
                ["harness_journal", "harness_workers", "harness_plan_state", "harness_plan_control", MISSION_STATE, MISSION_DECIDE]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            );
            let mut worker = s.tasks[ID].clone();
            worker.task_id = WORKER.into();
            s.tasks.insert(WORKER.into(), worker);
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.resize(gpui_kit::size(px(740.0), px(1100.0)));
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Anglais : état, révision proposée, différences, ce qu'elle invalide, nœud retenu.
        assert_eq!(label(window, cx, "mission-board-state").as_deref(), Some("Revision 1 · Running · log cursor 12"));
        assert_eq!(label(window, cx, "mission-proposal-title").as_deref(), Some("Proposed revision 2"));
        assert_eq!(label(window, cx, ("mission-proposal-change", 0usize)).as_deref(), Some("Changed: Schéma des données (instructions)"));
        assert_eq!(label(window, cx, ("mission-proposal-setting", 0usize)).as_deref(), Some("deadline : 2026-12-20T18:00:00Z → 2026-12-21T18:00:00Z"));
        assert!(label(window, cx, "mission-proposal-invalidates").unwrap().starts_with("Approving invalidates: Schéma des données"));
        assert_eq!(
            label(window, cx, ("mission-board-node", 0usize)).as_deref(),
            Some("Schéma des données · On hold · attempt 1 · 1/2 counted · Failure declared")
        );
        assert_eq!(label(window, cx, ("mission-node-action", 0usize)).as_deref(), Some("Retry"));
        assert_eq!(label(window, cx, ("mission-node-session", 0usize)).as_deref(), Some("Open worker session"));
        assert_eq!(label(window, cx, ("mission-node-worktree", 0usize)).as_deref(), Some("Open worktree (read-only)"));
        assert_eq!(label(window, cx, "mission-stop-note").as_deref(), Some(stop_note()));
        // L'ancien contrôle du plan cède la place au tableau.
        assert!(label(window, cx, "mission-plan-control").is_none());

        // Français.
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("mission-board-state").label(), Some("Révision 1 · En cours · curseur du journal 12"));
                assert_eq!(w.find("mission-proposal-title").label(), Some("Révision proposée 2"));
                assert_eq!(w.find(("mission-proposal-change", 0usize)).label(), Some("Modifié : Schéma des données (consigne)"));
                assert_eq!(
                    w.find(("mission-board-node", 0usize)).label(),
                    Some("Schéma des données · Retenu · tentative 1 · 1/2 comptées · Échec déclaré")
                );
                assert_eq!(w.find(("mission-proposal-action", 0usize)).label(), Some("Approuver"));
            });
        })
        .unwrap();

        // Approuver : une décision, sur la révision proposée ; le tableau relu passe en révision 2.
        click(window, cx, ("mission-proposal-action", 0usize));
        let sent = mock.calls_to(MISSION_DECIDE);
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0]["decision"]["revision"].clone(), sent[0]["decision"]["action"].clone()), (json!(2), json!("approve")));
        assert!(label(window, cx, "mission-board-state").unwrap().starts_with("Revision 2"));
        assert!(label(window, cx, "mission-proposal-title").is_none());

        // Annuler demande confirmation ; renoncer n'envoie rien.
        click(window, cx, ("mission-action", 2usize));
        assert_eq!(label(window, cx, "mission-cancel-confirm").as_deref(), Some(cancel_text()));
        click(window, cx, "mission-cancel-no");
        assert!(label(window, cx, "mission-cancel-confirm").is_none());
        assert_eq!(mock.calls_to(MISSION_DECIDE).len(), 1);

        // Un refus du harness est montré tel quel, dans sa phrase localisée ; rien n'est dit réussi.
        mock.set_override(MISSION_DECIDE, Some(Arc::new(|_, _| Box::pin(futures::future::ready(Err(REFUSAL.to_string()))))));
        click(window, cx, ("mission-action", 2usize));
        click(window, cx, "mission-cancel-yes");
        assert_eq!(mock.calls_to(MISSION_DECIDE).len(), 2);
        assert_eq!(label(window, cx, "mission-board-refusal").as_deref(), Some(format!("The harness refused: {REFUSAL}").as_str()));
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("mission-board-refusal").label(), Some(format!("Le harness a refusé : {REFUSAL}").as_str()));
            });
        })
        .unwrap();
        assert!(label(window, cx, "mission-board-state").unwrap().contains("Running"));
    }

    /// Le double installé, l'inventaire complet, la fenêtre agrandie ; `kernel` : forme du Kernel.
    fn board_window(cx: &mut gpui_kit::TestAppContext, install: impl FnOnce(&inser_agents::harness::mock::MockHarness)) -> (gpui_kit::AnyWindowHandle, inser_agents::harness::mock::MockHarness, Entity<MissionTab>) {
        let (window, mock, tab) = mission_window(cx);
        install(&mock);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, cx| {
            s.harness_methods = Some(
                ["harness_journal", "harness_workers", "harness_plan_state", "harness_plan_control", MISSION_STATE, MISSION_DECIDE]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            );
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.resize(gpui_kit::size(px(740.0), px(1100.0)));
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        (window, mock, tab)
    }

    /// AC-5.6 : l'arrêt demande un accord qui dit qu'il interrompt le tour du coordinateur, puis
    /// part par `harness_plan_control` ; « Laisser continuer » n'envoie rien.
    #[gpui_kit::test]
    fn arret_avec_accord_par_plan_control(cx: &mut gpui_kit::TestAppContext) {
        let double = MissionDouble::new(ID);
        let (window, mock, _) = board_window(cx, |mock| double.install(mock));
        assert_eq!(label(window, cx, ("mission-action", 1usize)).as_deref(), Some("Stop"));
        click(window, cx, ("mission-action", 1usize));
        assert_eq!(label(window, cx, "mission-stop-confirm").as_deref(), Some(stop_note()));
        click(window, cx, "mission-stop-no");
        assert!(label(window, cx, "mission-stop-confirm").is_none());
        assert!(mock.calls_to("harness_plan_control").is_empty());
        click(window, cx, ("mission-action", 1usize));
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("mission-stop-yes").label(), Some("Arrêter"));
                assert_eq!(w.find("mission-stop-no").label(), Some("Laisser continuer"));
            });
        })
        .unwrap();
        click(window, cx, "mission-stop-yes");
        assert_eq!(mock.calls_to("harness_plan_control"), [json!({ "taskId": ID, "action": "stop" })]);
        assert!(double.with(|d| d.coordinator_interrupted));
        assert!(label(window, cx, "mission-board-state").unwrap().contains("Paused"));
        assert!(mock.calls_to(MISSION_DECIDE).is_empty());
    }

    /// AC-5.7 : la question d'un nœud se répond dans le tableau, par l'appel d'opérateur.
    #[gpui_kit::test]
    fn repondre_a_la_question_dans_le_tableau(cx: &mut gpui_kit::TestAppContext) {
        let double = MissionDouble::new(ID);
        double.ask("schema", "q1");
        let (window, mock, tab) = board_window(cx, |mock| double.install(mock));
        assert_eq!(label(window, cx, ("mission-board-question", 0usize)).as_deref(), Some("Question q1"));
        assert_eq!(label(window, cx, ("mission-answer-send", 0usize)).as_deref(), Some("Send answer"));
        cx.update_window(window, |_, w, cx| {
            tab.update(cx, |t, cx| t.answer_input.clone().unwrap().update(cx, |i, cx| i.set_value("Garde la colonne.", w, cx)));
        })
        .unwrap();
        click(window, cx, ("mission-answer-send", 0usize));
        let sent = mock.calls_to(MISSION_DECIDE);
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0]["decision"]["questionId"].clone(), sent[0]["decision"]["answer"].clone()), (json!("q1"), json!("Garde la colonne.")));
        assert!(label(window, cx, ("mission-answer-send", 0usize)).is_none(), "question close après relecture");
        assert_eq!(double.with(|d| d.applied.clone()), ["answer"]);
    }

    /// Fixture de recette Kernel 0.6.1 (coordinateur) : première révision à approuver, sans
    /// curseur ; approuvée sans exécuteur certifié, elle est retenue et la raison du harness
    /// s'affiche telle quelle ; l'annulation, confirmée, passe par la décision. EN puis FR.
    #[gpui_kit::test]
    fn mission_kernel_fixture_fr_en(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::harness::mock::mission::kernel::{KernelDouble, STOP_UNAVAILABLE};
        let double = KernelDouble::new(ID);
        let rev = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ d'export."), 86400));
        let (window, mock, tab) = board_window(cx, |mock| double.install(mock));
        let scroll = |cx: &mut gpui_kit::TestAppContext, y: f32| {
            tab.update(cx, |t, _| t.scroll.set_offset(gpui_kit::point(px(0.0), px(-y))));
        };
        let short: String = rev.chars().take(12).collect();
        assert_eq!(label(window, cx, "mission-board-state"), Some(format!("Revision {short} · Awaiting approval")));
        assert_eq!(label(window, cx, "mission-proposal-title"), Some(format!("Proposed revision {short}")));
        assert_eq!(label(window, cx, ("mission-proposal-change", 0usize)).as_deref(), Some("Added: Schéma des données"));
        assert_eq!(label(window, cx, ("mission-proposal-done", 0usize)).as_deref(), Some("Done when: Le schéma compile."));
        assert!(label(window, cx, ("mission-board-node", 0usize)).is_none(), "les nœuds sont ceux de la proposition");
        assert!(label(window, cx, "mission-stop-note").is_none());
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("mission-board-state").label(), Some(format!("Révision {short} · En attente d’approbation").as_str()));
                assert_eq!(w.find(("mission-proposal-action", 0usize)).label(), Some("Approuver"));
            });
        })
        .unwrap();
        // La première révision liste ses trois nœuds et ses réglages : approuver est plus bas.
        scroll(cx, 2000.0);
        click(window, cx, ("mission-proposal-action", 0usize));
        scroll(cx, 0.0);
        let sent = mock.calls_to(MISSION_DECIDE);
        assert_eq!(sent[0]["decision"].as_object().unwrap().keys().collect::<Vec<_>>(), ["operator", "idempotencyKey", "revision", "action"]);
        assert_eq!(label(window, cx, "mission-board-state"), Some(format!("Revision {short} · On hold")));
        assert_eq!(label(window, cx, "mission-board-reason"), Some(format!("Harness reason: {STOP_UNAVAILABLE}")));
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("mission-board-reason").label(), Some(format!("Raison du harness : {STOP_UNAVAILABLE}").as_str()));
            });
        })
        .unwrap();
        click(window, cx, ("mission-action", 0usize));
        assert_eq!(label(window, cx, "mission-cancel-confirm").as_deref(), Some(cancel_text()));
        click(window, cx, "mission-cancel-yes");
        assert_eq!(mock.calls_to(MISSION_DECIDE).last().unwrap()["decision"]["action"], "cancel");
        assert_eq!(label(window, cx, "mission-board-state"), Some(format!("Revision {short} · Cancelled")));
        assert!(mock.calls_to("harness_plan_control").is_empty());
    }

    /// AC-5.2 : inventaire sans les méthodes de mission, l'onglet reste celui d'avant, sans appel.
    #[gpui_kit::test]
    fn sans_capacite_l_onglet_reste_historique(cx: &mut gpui_kit::TestAppContext) {
        let (window, mock, _) = mission_window(cx);
        MissionDouble::new(ID).install(&mock);
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert!(label(window, cx, "mission-board").is_none() && label(window, cx, "mission-board-state").is_none());
        assert_eq!(label(window, cx, "mission-plan-control").as_deref(), Some("Pause"));
        assert!(mock.calls_to(MISSION_STATE).is_empty());
    }
}
