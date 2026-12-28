//! Lot 05 · les sous-agents d'un appel `delegate` dans le fil (logique :
//! `inser_agents::thread::agents::cohort`), dessinés comme T3 Code (`SubagentTimelineLink`) : une
//! ligne du journal par enfant (logo du moteur, nom, dernière activité ou rapport, durée, état),
//! visible d'emblée. Au-delà de trois, « Afficher N de plus » ; un échec ou un arrêt reste
//! toujours visible. Chaque ligne n'ouvre que la fiche de son enfant (id et tour) ; un arrêt
//! ciblé ne s'affiche que sur son enfant.

use super::*;

use inser_agents::thread::agents::{Cohort, CohortKey, CohortMember, child_facts_source};
use inser_agents::thread::rows::thought_preview;

/// Lignes montrées avant « Afficher N de plus » (T3 : `INLINE_AGENT_LIMIT`).
const INLINE: usize = 3;
/// Caractères lus de l'activité pour son aperçu d'une ligne.
const DETAIL: usize = 512;

/// Les enfants repliés : ceux qui travaillent passent avant ceux qui ont fini.
fn folded(members: &[CohortMember]) -> Vec<usize> {
    let of = |status: AgentStatus| members.iter().enumerate().filter(move |(_, m)| !m.interrupted && m.agent.status == status).map(|(i, _)| i);
    of(AgentStatus::Run).chain(of(AgentStatus::Done)).skip(INLINE).collect()
}

pub(super) fn cohort_group(row: &AgentsRow, env: &RowEnv, cx: &App) -> AnyElement {
    let th = env.th;
    let store = AgentsStore::try_global(cx);
    let facts = child_facts_source(cx);
    let key = CohortKey { task_id: env.task_id.to_string(), turn: row.turn, call_id: row.call_id.clone() };
    let cohort = Cohort::of_row(key, &row.agents, facts.as_ref(), |child| store.as_ref().is_some_and(|s| s.read(cx).child_interrupted(child)));
    // « Arrêt… » pendant l'envoi, « Interrompu » après confirmation : seulement pour cet enfant.
    let stop_label = |m: &CohortMember| m.identity.stop_key().and_then(|k| store.as_ref()?.read(cx).child_stop_label(&k));
    let hidden = folded(&cohort.members);
    let open = env.is_open(&row.id);
    let rows = cohort.members.iter().enumerate().filter(|(i, _)| open || !hidden.contains(i)).map(|(_, m)| {
        let (task, turn, id) = (env.task_id.clone(), row.turn, m.agent.id.clone());
        child_row(m, stop_label(m), env, move |cx| open_agents_at(&task, Some(&id), turn, cx), cx)
    });
    let more = (!hidden.is_empty()).then(|| {
        let label = if open { tr("Show less", "Afficher moins").to_string() } else { tr_format!("Show {} more", "Afficher {} de plus", hidden.len()) };
        let (id, toggle, accent) = (row.id.clone(), env.toggle.clone(), cx.tokens().accent);
        div().flex().pl(px(28.0)).child(
            Button::new(ElementId::Name(format!("agents-{}", row.id).into()))
                .accessibility_label(format!("{label} · {}", cohort.summary()))
                .aria_expanded(open)
                .focus_visible(move |d| d.shadow(vec![focus_ring(accent)]))
                .flex()
                .min_h(px(24.0))
                .items_center()
                .gap(px(4.0))
                .rounded(px(6.0))
                .px(px(4.0))
                .cursor_pointer()
                .text_size(th.text(size::XS))
                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                .text_color(th.muted_fg)
                .hover(move |s| s.text_color(th.foreground))
                .child(label)
                .child(Icon::new(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(th.rem(0.875)))
                .on_click(move |_, _, cx| toggle(&id, cx)),
        )
    });
    work_block(BlockLayout::Standalone, div().flex().flex_col().children(rows).children(more)).into_any_element()
}

/// Une ligne du journal pour un enfant ; un clic ouvre sa fiche.
fn child_row(m: &CohortMember, stop: Option<&'static str>, env: &RowEnv, on_open: impl Fn(&mut App) + 'static, cx: &App) -> AnyElement {
    let (th, agent) = (env.th, &m.agent);
    let failed = !m.interrupted && agent.status == AgentStatus::Err;
    let detail = match &agent.activity {
        Some(a) if a.code || matches!(agent.status, AgentStatus::Stopped | AgentStatus::Err) => activity_line(agent),
        Some(a) => thought_preview(&a.text, DETAIL),
        None => String::new(),
    };
    let meta = m.meta();
    let state = stop.unwrap_or(agent.status.label());
    let spoken = std::iter::once(m.label.clone()).chain((!meta.is_empty()).then(|| meta.clone())).chain(stop.map(str::to_string)).collect::<Vec<_>>().join(" · ");
    let tip: SharedString = [m.label.clone(), meta, state.to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into();
    let mark = |icon: Lucide, color: gpui_kit::Rgba| div().flex_none().text_color(color).child(Icon::new(icon).with_size(px(14.0))).into_any_element();
    let mark = match (m.interrupted, agent.status) {
        (true, _) | (_, AgentStatus::Stopped) => mark(Lucide::CircleStop, th.muted_fg),
        (_, AgentStatus::Done) => mark(Lucide::Check, cx.tokens().git_added),
        (_, AgentStatus::Err) => mark(Lucide::X, th.destructive),
        (_, AgentStatus::Run) => {
            let spin = crate::review::ui::spinning(ElementId::Name(format!("agent-{}-spin", agent.id).into()), Lucide::LoaderCircle, 14.0);
            div().flex_none().text_color(th.muted_fg).child(spin).into_any_element()
        }
    };
    let accent = cx.tokens().accent;
    Button::new(ElementId::Name(format!("agent-{}", agent.id).into()))
        .accessibility_label(spoken)
        .aria_description(state)
        .focus_visible(move |d| d.shadow(vec![focus_ring(accent)]))
        .w_full()
        .min_w_0()
        .rounded(px(6.0))
        .px(px(2.0))
        .py(px(2.0))
        .cursor_pointer()
        .child(
            work_line(
                &th,
                Some(provider_icon(&agent.engine, 16.0, th.foreground, cx)),
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.6))
                            .flex_shrink_0()
                            .truncate()
                            .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                            .text_color(th.foreground)
                            .child(m.label.clone()),
                    )
                    .when(!detail.is_empty() && detail != m.label, |d| {
                        d.child(div().min_w_0().flex_1().truncate().when(failed, |d| d.text_color(th.destructive)).child(detail))
                    })
                    .into_any_element(),
                vec![
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.muted_fg)
                        .child(div().th_role(typography::CAPTION.tabular(), &th).child(agent_duration(agent, env.now)))
                        .child(mark)
                        .into_any_element(),
                ],
                false,
            )
            .w_full(),
        )
        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
        .on_click(move |_, _, cx| on_open(cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: usize, status: AgentStatus, interrupted: bool) -> CohortMember {
        let agent = SubAgent {
            id: format!("d-{id}"),
            engine: "codex".into(),
            engine_reported: true,
            requested: None,
            agent: String::new(),
            title: format!("Agent {id}"),
            status,
            started_at: 0,
            ended_at: None,
            activity: None,
        };
        let key = CohortKey { task_id: "t".into(), turn: Some(1), call_id: "d".into() };
        let mut cohort = Cohort::new(key, &[agent], &inser_agents::thread::agents::FactsTable::default(), |_| interrupted);
        cohort.members.remove(0)
    }

    /// Dix agents : trois lignes, d'abord ceux qui travaillent ; un échec ou un arrêt se voit toujours.
    #[test]
    fn trois_lignes_puis_le_reste() {
        use AgentStatus::{Done, Err, Run};
        let of = |list: &[(AgentStatus, bool)]| -> Vec<usize> {
            let members: Vec<_> = list.iter().enumerate().map(|(i, (status, stop))| member(i, *status, *stop)).collect();
            folded(&members)
        };
        assert_eq!(of(&[(Run, false); 3]), Vec::<usize>::new());
        assert_eq!(of(&[(Run, false); 10]), (3..10).collect::<Vec<_>>());
        assert_eq!(of(&[(Done, false), (Done, false), (Run, false), (Run, false), (Run, false)]), [0, 1]);
        assert_eq!(of(&[(Done, false), (Done, false), (Done, false), (Err, false), (Done, true)]), Vec::<usize>::new());
    }
}
