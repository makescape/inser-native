//! US28 · T144 : les départs du plan dans l'inspecteur de mission. Chaque étape montre ses
//! prérequis, sa tentative (reliée seulement sur preuve de l'hôte), l'état du plan et celui de la
//! session sur deux lignes distinctes, son worktree, son dernier point et sa cause d'attente ; une
//! donnée absente est dite absente. Les droits que l'hôte n'offre pas sont expliqués. La pause
//! (commande du plan, plus haut) ne retient que les nouveaux départs ; l'arrêt, qui peut
//! interrompre le tour du coordinateur et ses travailleurs, s'ouvre sur un accord distinct qui
//! détaille sa portée ; « Annuler » n'envoie rien, et la portée est revalidée à l'envoi.
//! Logique : `inser_agents::review::missions::departures`.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div, px};
use inser_agents::review::missions::departures::{
    attempt_label, outcome_line, plan_state_label, prerequisites_label, scope_lines, session_label, wait_label, worktree_label,
};
use inser_agents::review::missions::{DepartureRow, StopScope, WaitCause, mission_scope};
use inser_agents::thread::mission::{MissionCall, short_id};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::typography::{self, size};

use super::MissionTab;
use crate::review::ui::outline_button;
use crate::theme::{ThreadTheme, ThreadTypography as _};

#[cfg(test)]
#[path = "departures_tests.rs"]
mod tests;

/// Une ligne lisible par le lecteur d'écran.
fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: Rgba, mono: bool, cx: &App) -> AnyElement {
    let th = ThreadTheme::get(cx);
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(SharedString::from(text.clone()))
        .min_w_0()
        .text_size(th.text(size::XS))
        .text_color(color)
        .when(mono, |d| d.font_family(FONT_MONO))
        .child(text)
        .test_support()
        .into_any_element()
}

/// Le texte d'état d'une étape : sa cause d'attente, sinon l'état de sa session.
fn status_of(row: &DepartureRow) -> String {
    match &row.wait {
        Some(wait) => wait_label(wait),
        None => tr_format!("{} · {}", "{} · {}", plan_state_label(&row.plan_state), session_label(&row.session)),
    }
}

impl MissionTab {
    /// Les départs de l'appel `call` ; vide tant que son plan n'est pas lu.
    pub(super) fn departures_panel(&mut self, call: &MissionCall, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let task = self.task_id.to_string();
        let (rows, missing, scope, outcome, open) = {
            let store = self.store.read(cx);
            let missions = self.missions.read(cx);
            let scope = mission_scope(&call.call_id, call.turn);
            let Some(rows) = missions.departures(store, &task, &scope) else {
                self.stop_confirm = None;
                return vec![];
            };
            let open: Vec<bool> = rows.iter().map(|r| r.worker().is_some_and(|w| store.session_connected(w))).collect();
            (
                rows,
                store.plan_rights(&task).missing(),
                missions.stop_scope(store, &task, &scope),
                missions.last_command(&task).and_then(|c| outcome_line(c, store.epoch)),
                open,
            )
        };
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let mut out: Vec<AnyElement> = vec![];
        let heading = tr("Departures", "Départs");
        out.push(
            div()
                .id("mission-departures")
                .role(gpui_kit::Role::Heading)
                .aria_label(heading)
                .th_role(typography::LABEL, &th)
                .text_color(t.fg)
                .child(heading)
                .into_any_element(),
        );
        out.extend(self.stop_control(scope, cx));
        if let Some(outcome) = outcome {
            let missions = self.missions.clone();
            let task = task.clone();
            out.push(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.0))
                    .child(line("mission-command-outcome", outcome, t.fg_soft, false, cx))
                    .child(outline_button("mission-command-dismiss", tr("Dismiss", "Masquer"), false, move |_, _, cx| {
                        missions.update(cx, |m, cx| m.dismiss_command(&task, cx));
                    }, cx))
                    .into_any_element(),
            );
        }
        for (i, text) in missing.into_iter().enumerate() {
            out.push(line(("mission-right", i), text, t.fg_muted, false, cx));
        }
        for (i, row) in rows.iter().enumerate() {
            out.push(self.departure_row(i, row, open[i], cx));
        }
        out
    }

    fn departure_row(&self, i: usize, row: &DepartureRow, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let status = status_of(row);
        let tone = match &row.wait {
            Some(WaitCause::PrerequisiteFailed(_)) => t.diag_error,
            Some(WaitCause::Paused | WaitCause::Held(_) | WaitCause::Unconfirmed | WaitCause::PlanUnknown) => t.diag_warning,
            Some(WaitCause::Eligible) => t.fg_soft,
            _ => t.fg_muted,
        };
        let last_point = match (row.last_point(), row.worker()) {
            (Some(point), _) => Some(tr_format!("Worker’s last point {}", "Dernier point du travailleur {}", short_id(point))),
            (None, Some(_)) => Some(tr("No last point reported by the host", "Aucun dernier point communiqué par l’hôte").to_string()),
            (None, None) => None,
        };
        let hold = row.hold.as_ref().filter(|_| !matches!(row.wait, Some(WaitCause::Held(_)))).map(|h| {
            tr_format!("Host: {}", "Hôte : {}", h.reason)
        });
        let mut block = div()
            .id(("mission-departure", i))
            .role(gpui_kit::Role::Label)
            .aria_label(SharedString::from(format!("{} · {status}", row.title)))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .border_l_2()
            .border_color(tone)
            .pl(px(8.0))
            .child(div().text_color(t.fg).th_role(typography::LABEL, &th).child(row.title.clone()))
            .child(line(("mission-departure-wait", i), status, tone, false, cx))
            .child(line(("mission-departure-after", i), prerequisites_label(&row.after), t.fg_muted, false, cx))
            .child(line(("mission-departure-attempt", i), attempt_label(&row.attempt), t.fg_muted, false, cx))
            .child(line(("mission-departure-plan", i), tr_format!("Plan: {}", "Plan : {}", plan_state_label(&row.plan_state)), t.fg_muted, false, cx))
            .child(line(("mission-departure-session", i), tr_format!("Session: {}", "Session : {}", session_label(&row.session)), t.fg_muted, false, cx))
            .child(line(("mission-departure-worktree", i), worktree_label(row), t.fg_muted, row.worktree().is_some(), cx));
        if let Some(text) = last_point {
            block = block.child(line(("mission-departure-point", i), text, t.fg_muted, false, cx));
        }
        if let Some(commit) = &row.accepted {
            block = block.child(line(("mission-departure-accepted", i), tr_format!("Accepted checkpoint {}", "Checkpoint accepté {}", short_id(commit)), t.fg_muted, false, cx));
        }
        if let Some(text) = hold {
            block = block.child(line(("mission-departure-hold", i), text, t.fg_soft, false, cx));
        }
        if open && let Some(worker) = row.worker() {
            let (store, from, target) = (self.store.clone(), self.task_id.to_string(), worker.to_string());
            block = block.child(div().flex().pt(px(2.0)).child(outline_button(("mission-departure-open", i), tr("Open worker session", "Ouvrir la session du travailleur"), false, move |_, _, cx| {
                store.update(cx, |s, cx| s.open_related_session(&from, &target, cx));
            }, cx)));
        }
        block.test_support().into_any_element()
    }

    /// « Arrêter le plan… » puis l'accord distinct, avec la portée vue à l'ouverture.
    fn stop_control(&mut self, scope: Option<StopScope>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let Some(seen) = self.stop_confirm.clone() else {
            let Some(scope) = scope else { return vec![] };
            let open = cx.listener(move |this: &mut MissionTab, _, window: &mut Window, cx| {
                this.stop_confirm = Some(scope.clone());
                window.focus(&this.stop_focus, cx);
                cx.notify();
            });
            return vec![
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().flex().child(outline_button("mission-plan-stop", tr("Stop plan…", "Arrêter le plan…"), false, open, cx)))
                    .child(line(
                        "mission-plan-stop-note",
                        tr(
                            "Pause only holds new departures. Stop can also interrupt the coordinator’s turn and its workers, after a separate confirmation.",
                            "La pause retient seulement les nouveaux départs. L’arrêt peut aussi interrompre le tour du coordinateur et ses travailleurs, après un accord distinct.",
                        ).into(),
                        t.fg_muted,
                        false,
                        cx,
                    ))
                    .into_any_element(),
            ];
        };
        let changed = scope.as_ref() != Some(&seen);
        let cancel = cx.listener(|this: &mut MissionTab, _, _, cx| {
            this.stop_confirm = None;
            cx.notify();
        });
        let missions = self.missions.clone();
        let agreed = seen.clone();
        let confirm = cx.listener(move |this: &mut MissionTab, _, _, cx| {
            this.stop_confirm = None;
            missions.update(cx, |m, cx| m.stop_plan(&agreed, cx)).detach();
            cx.notify();
        });
        let title = tr_format!("Stop plan {}?", "Arrêter le plan {} ?", seen.target.plan);
        let mut panel = div()
            .id("mission-stop-confirm")
            .track_focus(&self.stop_focus)
            .tab_stop(false)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.stop_confirm = None;
                    window.focus(&this.rendered, cx);
                    cx.notify();
                }
            }))
            .role(gpui_kit::Role::Alert)
            .aria_label(SharedString::from(title.clone()))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.diag_warning)
            .p(px(10.0))
            .child(div().th_role(typography::LABEL, &th).text_color(t.fg).child(title));
        for (i, text) in scope_lines(&seen).into_iter().enumerate() {
            panel = panel.child(line(("mission-stop-scope", i), text, t.fg_soft, false, cx));
        }
        if changed {
            panel = panel.child(line(
                "mission-stop-changed",
                tr("What the stop would interrupt has changed. Cancel and review it again.", "Ce que l’arrêt interromprait a changé : annule et relis la portée.").into(),
                t.diag_warning,
                false,
                cx,
            ));
        }
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(outline_button("mission-stop-cancel", tr("Cancel", "Annuler"), false, cancel, cx))
                .child(outline_button("mission-stop-confirm-button", tr("Stop plan and workers", "Arrêter le plan et ses travailleurs"), changed, confirm, cx)),
        );
        vec![panel.test_support().into_any_element()]
    }
}
