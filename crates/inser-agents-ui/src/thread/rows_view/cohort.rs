//! Lot 05 · les sous-agents d'un appel `delegate` dans le fil (logique :
//! `inser_agents::thread::agents::cohort`). Un seul enfant : sa ligne compacte (moteur, nom,
//! destination si une source fiable la donne, statut, durée, aperçu, accès à sa fiche). Plusieurs :
//! un groupe repliable avec les logos des moteurs distincts, les décomptes en cours, terminés, en
//! échec et interrompus, la durée du groupe, puis une ligne par enfant. Chaque ligne n'ouvre que
//! la fiche de son enfant (id et tour) ; un arrêt ciblé ne s'affiche que sur son enfant.

use super::*;

use inser_agents::thread::agents::{Cohort, CohortKey, CohortMember, CountTone, child_facts_source};

pub(super) fn cohort_group(row: &AgentsRow, env: &RowEnv, cx: &App) -> AnyElement {
    let th = env.th;
    let store = AgentsStore::try_global(cx);
    let facts = child_facts_source(cx);
    let key = CohortKey { task_id: env.task_id.to_string(), turn: row.turn, call_id: row.call_id.clone() };
    let cohort = Cohort::new(key, &row.agents, facts.as_ref(), |child| store.as_ref().is_some_and(|s| s.read(cx).child_interrupted(child)));
    // « Arrêt… » pendant l'envoi, « Interrompu » après confirmation : seulement pour cet enfant.
    let stop_label = |m: &CohortMember| m.identity.stop_key().and_then(|k| store.as_ref()?.read(cx).child_stop_label(&k));
    let (task, turn) = (env.task_id.clone(), row.turn);
    let open = Rc::new(move |agent: &SubAgent, cx: &mut App| open_agents_at(&task, Some(&agent.id), turn, cx));
    let member_row = |m: &CohortMember| {
        let open = open.clone();
        named_agent_row(&m.agent, (m.label.clone(), stop_label(m)), Some(m.meta()), env.now, &th, move |agent, cx| open(agent, cx), cx)
    };
    let frame = |d: gpui_kit::Div| d.rounded(px(8.0)).border_1().border_color(alpha(th.border, 0.7));
    if let [only] = cohort.members.as_slice() {
        return work_block(BlockLayout::Standalone, frame(div()).p(px(2.0)).child(member_row(only))).into_any_element();
    }
    let expanded = env.is_open(&row.id);
    let accent = cx.tokens().accent;
    let id = row.id.clone();
    let toggle = env.toggle.clone();
    let (start, end) = cohort.span(env.now);
    let timer = format_working_timer(start, end);
    let header = Button::new(ElementId::Name(format!("agents-{}", row.id).into()))
        .accessibility_label(cohort.summary())
        .aria_expanded(expanded)
        .focus_visible(move |d| d.shadow(vec![focus_ring(accent)]))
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
        .child(div().flex().flex_none().items_center().gap(px(2.0)).children(cohort.engines().into_iter().take(3).map(|e| provider_icon(e, 14.0, th.foreground, cx))))
        .child(div().min_w_0().flex_1().truncate().text_size(th.text(size::XS)).text_color(th.foreground).child(cohort.title()))
        .children(cohort.count_parts().into_iter().map(|(tone, text)| {
            let color = match tone {
                CountTone::Accent => accent,
                CountTone::Muted => th.muted_fg,
                CountTone::Danger => th.destructive,
            };
            div().flex_none().th_role(typography::CAPTION.tabular(), &th).text_color(color).child(text)
        }))
        .child(
            div()
                .id(SharedString::from(format!("agents-{}-duration", row.id)))
                .role(gpui_kit::Role::Label)
                .aria_label(tr_format!("Duration {timer}", "Durée {timer}"))
                .flex_none()
                .th_role(typography::CAPTION.tabular(), &th)
                .text_color(th.muted_fg)
                .child(timer.clone())
                .test_support(),
        )
        .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(th.rem(0.875))))
        .on_click(move |_, _, cx| toggle(&id, cx));
    work_block(
        BlockLayout::Standalone,
        frame(div()).child(div().p(px(2.0)).child(header)).when(expanded, |d| {
            d.child(div().flex().flex_col().border_t_1().border_color(alpha(th.border, 0.7)).p(px(2.0)).children(cohort.members.iter().map(member_row)))
        }),
    )
    .into_any_element()
}
