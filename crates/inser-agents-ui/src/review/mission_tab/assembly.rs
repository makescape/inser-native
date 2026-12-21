//! US33 · T166 : l'assemblage vérifié dans l'inspecteur de mission. Sur un hôte capable (à ce
//! jour, le seul double strict choisi par `INSER_MOCK_ASSEMBLY=us33`) : la proposition versionnée,
//! ses prérequis, chaque tentative (les précédentes restent lisibles), les plafonds, les
//! blocages, les contrôles et les preuves par contribution, puis les actions dans l'ordre
//! (valider, assembler, relire, contrôler, démarrer le dépendant). Sur un hôte réel : le mode
//! manuel, explicite, sans aucun appel. Tous les libellés viennent de
//! `inser_agents::review::missions::assembly::labels`.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::{AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, div, px};
use inser_agents::review::missions::assembly::labels::{
    admit_label, agree_label, assemble_label, attempt_label, blocker_label, check_label, checks_label, copy_label, dependent_label, heading,
    isolation_note, limit_label, manual_lines, manual_node_label, prerequisites_label, proof_label, proposal_label, reconcile_label, refresh_label,
    retry_label, status_label, superseded_label,
};
use inser_agents::review::missions::assembly::{Assemblies, AssemblyFlow, FlowStatus, assembly_mission};
use inser_agents::thread::mission::{MissionCall, MissionView};
use inser_ui::TokensExt;
use std::rc::Rc;
use inser_ui::typography::{self, size};

use super::MissionTab;
use crate::review::ui::outline_button;
use crate::theme::{ThreadTheme, ThreadTypography as _};

#[cfg(test)]
mod tests;

/// Une action sur le déroulé de la mission (son identité en deuxième argument).
type Run = Rc<dyn Fn(&mut Assemblies, &str, &mut Context<Assemblies>)>;

/// Une ligne lisible par le lecteur d'écran.
fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: Rgba, cx: &App) -> AnyElement {
    let th = ThreadTheme::get(cx);
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(SharedString::from(text.clone()))
        .min_w_0()
        .text_size(th.text(size::XS))
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

impl MissionTab {
    /// La section « Assemblage vérifié » d'un appel de plan.
    pub(super) fn assembly_panel(&mut self, call: &MissionCall, view: &MissionView, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mission = assembly_mission(&self.task_id, &call.call_id);
        let active = self.assemblies.read(cx).host_active();
        if active {
            self.assemblies.update(cx, |a, cx| a.ensure(&mission, cx));
        }
        let flow = self.assemblies.read(cx).flow(&mission).cloned();
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let mut out = vec![
            div()
                .id("assembly-verified")
                .role(gpui_kit::Role::Heading)
                .aria_label(heading())
                .border_t_1()
                .border_color(t.divider)
                .pt(px(12.0))
                .th_role(typography::LABEL, &th)
                .text_color(t.fg)
                .child(heading())
                .test_support()
                .into_any_element(),
        ];
        match flow {
            Some(flow) if !flow.is_manual() => out.extend(self.verified_rows(&mission, &flow, cx)),
            None if active => out.push(line("assembly-status", status_label(&FlowStatus::Loading), t.fg_muted, cx)),
            _ => out.extend(Self::manual_rows(view, cx)),
        }
        out
    }

    /// Hôte réel ou privé de la fonction : la marche à suivre et les contributions connues.
    fn manual_rows(view: &MissionView, cx: &App) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut out = vec![line("assembly-status", status_label(&FlowStatus::Manual), t.diag_warning, cx)];
        for (i, text) in manual_lines().into_iter().enumerate() {
            out.push(line(("assembly-manual-line", i), text.into(), if i == 0 { t.fg_soft } else { t.fg_muted }, cx));
        }
        let required: Vec<&str> = view.nodes.iter().flat_map(|n| n.after.iter().map(String::as_str)).collect();
        for (i, node) in view.nodes.iter().filter(|n| required.contains(&n.id.as_str())).enumerate() {
            out.push(line(("assembly-manual-node", i), manual_node_label(&node.title, node.checkpoint.as_deref()), t.fg_muted, cx));
        }
        out
    }

    fn verified_rows(&self, mission: &str, flow: &AssemblyFlow, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let status = flow.status();
        let tone = match status {
            FlowStatus::Blocked | FlowStatus::CheckFailed => t.diag_error,
            FlowStatus::Uncertain(_) => t.diag_warning,
            FlowStatus::Verified | FlowStatus::Admitted => t.git_added,
            _ => t.fg_soft,
        };
        let mut out = vec![line("assembly-status", status_label(&status), tone, cx)];
        if let Some(notice) = flow.notice() {
            out.push(line("assembly-notice", notice.to_string(), t.fg_soft, cx));
        }
        let Some(p) = flow.proposal() else {
            out.push(self.action_row(mission, flow, cx));
            return out;
        };
        let titles: Vec<(String, String)> = flow.snapshot().map(|s| s.nodes.iter().map(|n| (n.id.clone(), n.title.clone())).collect()).unwrap_or_default();
        let title = |id: &str| titles.iter().find(|(n, _)| n == id).map(|(_, t)| t.clone()).unwrap_or_else(|| id.to_string());
        out.push(line("assembly-proposal", proposal_label(p), t.fg, cx));
        for (i, old) in flow.history().iter().enumerate() {
            out.push(line(("assembly-history", i), superseded_label(old.proposal.version(), old.by), t.fg_muted, cx));
        }
        for i in 0..p.prerequisites().len() {
            if let Some(text) = prerequisites_label(p, i, &titles) {
                out.push(line(("assembly-prereq", i), text, t.fg_muted, cx));
            }
        }
        let mut n = 0usize;
        for r in p.retained() {
            for a in flow.attempts(&r.node) {
                let tone = if a.attempt == r.attempt { t.fg_soft } else { t.fg_muted };
                out.push(line(("assembly-attempt", n), attempt_label(&r.title, a, a.attempt == r.attempt), tone, cx));
                n += 1;
            }
        }
        for (i, l) in p.limits().iter().enumerate() {
            out.push(line(("assembly-limit", i), limit_label(l), t.fg_muted, cx));
        }
        // Blocages de la rédaction, puis ceux apparus depuis (échec ou borne d'une tentative retenue).
        for (i, b) in flow.blockers().iter().enumerate() {
            out.push(line(("assembly-blocker", i), blocker_label(b), t.diag_error, cx));
        }
        for (i, (spec, state)) in flow.checks().iter().enumerate() {
            out.push(line(("assembly-check", i), check_label(&spec.name, &spec.command, state), t.fg_muted, cx));
        }
        if let Some(copy) = flow.copy() {
            out.push(line("assembly-copy", copy_label(&copy.path, &copy.digest, flow.recovered()), t.fg_soft, cx));
            for (i, c) in copy.contributions.iter().enumerate() {
                out.push(line(("assembly-proof", i), proof_label(&title(&c.node), c.attempt, &c.checkpoint, &c.digest), t.fg_muted, cx));
            }
        }
        for (i, pre) in p.prerequisites().iter().enumerate() {
            let started = flow.admitted().get(&pre.dependent).map(String::as_str);
            let reason = flow.admission(&pre.dependent).first().map(|r| r.message());
            out.push(line(("assembly-dependent", i), dependent_label(&pre.title, started, reason), t.fg_soft, cx));
        }
        out.push(line("assembly-isolation", isolation_note().into(), t.fg_muted, cx));
        out.push(self.action_row(mission, flow, cx));
        out
    }

    /// Les actions possibles dans l'état courant, plus la relecture. Un bouton n'agit que sur
    /// la version qu'il montre : un clic sur une vue ancienne est refusé par le déroulé.
    fn action_row(&self, mission: &str, flow: &AssemblyFlow, cx: &mut Context<Self>) -> AnyElement {
        let mut row = div().flex().flex_wrap().gap(px(8.0));
        let assemblies = self.assemblies.clone();
        let act = |id: SharedString, label: String, run: Run, cx: &App| {
            let (assemblies, mission) = (assemblies.clone(), mission.to_string());
            outline_button(id, label, false, move |_, _, cx| {
                let run = run.clone();
                assemblies.update(cx, |a, cx| run(a, &mission, cx));
            }, cx)
        };
        let status = flow.status();
        if let Some(p) = flow.proposal() {
            let title = |id: &str| flow.snapshot().and_then(|s| s.nodes.iter().find(|n| n.id == id)).map(|n| n.title.clone()).unwrap_or_else(|| id.to_string());
            if !matches!(status, FlowStatus::Uncertain(_)) {
                for node in flow.retryable() {
                    let id = SharedString::from(format!("assembly-retry-{node}"));
                    row = row.child(act(id, retry_label(&title(&node)), Rc::new(move |a, m, cx| {
                        let _ = a.retry(m, &node, cx);
                    }), cx));
                }
            }
            match status {
                FlowStatus::AwaitingAgreement => {
                    let (version, digest) = (p.version(), p.digest().to_string());
                    row = row.child(act("assembly-agree".into(), agree_label(version), Rc::new(move |a, m, cx| {
                        let _ = a.agree(m, version, &digest, cx);
                    }), cx));
                }
                FlowStatus::Agreed => {
                    row = row.child(act("assembly-assemble".into(), assemble_label().into(), Rc::new(|a, m, cx| {
                        let _ = a.assemble(m, cx);
                    }), cx));
                }
                FlowStatus::Uncertain(_) => {
                    row = row.child(act("assembly-reconcile".into(), reconcile_label().into(), Rc::new(|a, m, cx| {
                        let _ = a.reconcile(m, cx);
                    }), cx));
                }
                FlowStatus::Copied => {
                    row = row.child(act("assembly-checks".into(), checks_label().into(), Rc::new(|a, m, cx| {
                        let _ = a.run_checks(m, cx);
                    }), cx));
                }
                FlowStatus::Verified => {
                    for (i, pre) in p.prerequisites().iter().enumerate().filter(|(_, pre)| !flow.admitted().contains_key(&pre.dependent)) {
                        let dependent = pre.dependent.clone();
                        let id = SharedString::from(format!("assembly-admit-{i}"));
                        row = row.child(act(id, admit_label(&pre.title), Rc::new(move |a, m, cx| {
                            let _ = a.admit(m, &dependent, cx);
                        }), cx));
                    }
                }
                _ => {}
            }
        }
        row = row.child(act("assembly-refresh".into(), refresh_label().into(), Rc::new(|a, m, cx| {
            let _ = a.refresh(m, cx);
        }), cx));
        row.into_any_element()
    }
}
