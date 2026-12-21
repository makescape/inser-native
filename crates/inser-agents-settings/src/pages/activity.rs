//! Page « Activité » (`settings/ActivityPage.tsx`, lot 5, AC-5.2) : les cinquante derniers faits
//! reçus du harness depuis l'ouverture de la fenêtre (le store les garde en mémoire, rien n'est
//! relu ni écrit), groupés : demandes, échecs, tours terminés, sessions fermées. Un clic ouvre la
//! session (la mère d'un chat latéral).

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::now_ms;
use inser_agents::settings::follow::{ACTIVITY_MAX, ActivityItem, ActivityKind, activity_sections, clock};
use inser_agents::settings::session_link::{open_task, task_info};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{WithFocus, focusable, group, page_head, pending, row, section};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};


/// L'aide de la page : le nombre de faits gardés, ou rien encore.
pub fn activity_help(n: usize) -> String {
    if n == 0 {
        return tr("No activity since you opened this window.", "Rien depuis l'ouverture de la fenêtre.").into();
    }
    tr_format!(
        "{n} event{} since you opened this window, newest first. Only the last {ACTIVITY_MAX} are kept in memory.",
        "{n} fait{} depuis l'ouverture de la fenêtre, le plus récent d'abord (les {ACTIVITY_MAX} derniers, en mémoire).",
        if n > 1 { "s" } else { "" }
    )
}

pub struct ActivityPage {
    store: Entity<AgentsStore>,
    _subscription: Subscription,
}

impl ActivityPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _subscription: subscription }
    }
}

/// Une ligne : titre de la session, fait et heure ; un bouton si la session est connue.
fn activity_row(item: &ActivityItem, store: &AgentsStore, now: i64, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let info = task_info(store, &item.task_id);
    let line = format!("{} · {}", item.text, clock(item.at, now));
    let (title_tip, line_tip): (SharedString, SharedString) = (info.title.clone().into(), line.clone().into());
    let body = div()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .id(SharedString::from(format!("activity-{}-title", item.id)))
                .tooltip(move |w, cx| tooltip(title_tip.clone(), w, cx))
                .truncate()
                .text_role(typography::ROW_TITLE, cx)
                .text_color(t.fg)
                .child(info.title.clone())
                .when(info.side, |d| d.child(div().text_color(t.fg_muted).child(tr(" · side chat", " · chat latéral")))),
        )
        .child(
            div()
                .id(SharedString::from(format!("activity-{}-line", item.id)))
                .tooltip(move |w, cx| tooltip(line_tip.clone(), w, cx))
                .truncate()
                .text_role(typography::DESCRIPTION, cx)
                .text_color(if item.kind == ActivityKind::Failed { t.diag_error } else { t.fg_muted })
                .child(line),
        );
    let id = SharedString::from(format!("activity-{}", item.id));
    if !info.known {
        return row()
            .id(id)
            .tooltip(|w, cx| tooltip(tr(
                "Session unavailable in this window. It may have been deleted or opened in another client.",
                "Session inconnue de la fenêtre (supprimée, ou d'un autre client)",
            ), w, cx))
            .child(body)
            .into_any_element();
    }
    let task = item.task_id.clone();
    // Nom accessible : la session et le fait (sans l'heure, qui change d'un rendu à l'autre).
    let name: SharedString = format!("{} · {}", info.title, item.text).into();
    // Un bouton : arrêt de Tab, Entrée / Espace ouvrent la session.
    let body = body.into_any_element();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        focusable(row().id(id), &focus, true, cx)
            .role(gpui_kit::Role::Button)
            .aria_label(name)
            .w_full()
            .cursor_pointer()
            .hover(move |s| s.bg(t.group_hover))
            .on_click(move |_, _, cx| open_task(&task, cx))
            .child(body)
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::ArrowUpRight).with_size(px(14.0))))
            .into_any_element()
    })
    .into_any_element()
}

impl Render for ActivityPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let n = store.activity.len();
        let now = now_ms();
        let mut sections: Vec<AnyElement> = Vec::new();
        for (kind, title) in activity_sections() {
            let rows: Vec<AnyElement> =
                store.activity.iter().filter(|a| a.kind == kind).map(|a| activity_row(a, store, now, cx)).collect();
            if rows.is_empty() {
                continue;
            }
            let count = rows.len().to_string();
            let first = sections.is_empty();
            sections.push(
                section(SharedString::from(format!("agents-activity-{}", kind.as_str())), title, Some(count.into_any_element()), first, group(rows, cx), cx)
                    .into_any_element(),
            );
        }
        div()
            .child(page_head(tr("Activity", "Activité"), activity_help(n), None, cx))
            .when(n == 0, |d| {
                d.child(group(
                    [pending(tr(
                        "Approval requests, completed turns and session failures will appear here.",
                        "Les demandes d'approbation, les fins de tour et les échecs des sessions apparaîtront ici.",
                    ), cx)],
                    cx,
                ))
            })
            .children(sections)
    }
}

#[cfg(test)]
mod tests {
    use super::activity_help;

    #[test]
    fn aide_de_la_page() {
        assert_eq!(activity_help(0), "No activity since you opened this window.");
        assert_eq!(
            activity_help(1),
            "1 event since you opened this window, newest first. Only the last 50 are kept in memory."
        );
        assert!(activity_help(3).starts_with("3 events since"));
    }
}
