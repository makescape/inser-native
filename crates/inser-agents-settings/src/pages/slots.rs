//! Page « Suivi des sessions » (`settings/SlotsPage.tsx`, lot 5, AC-5.2) : les sessions de la
//! liste en quatre groupes : Attend ta réponse (une carte ou question, la leur ou celle d'un de leurs chats
//! latéraux), En file (le tour attend une place de son moteur, `harness_engine_places`), En cours,
//! Terminées. Les places se relisent toutes les 2 s tant que la page est affichée ; un clic ouvre
//! la session.

use std::time::Duration;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use inser_agents::derive::by_activity;
use inser_agents::harness::TaskView;
use inser_agents::search::project_name;
use inser_agents::settings::follow::{SlotGroups, SlotRow, clock, slot_groups_with_questions, unavailable};
use inser_agents::settings::session_link::{open_task, side_of};
use inser_agents::store::AgentsStore;
use inser_agents::now_ms;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, WithFocus, focusable, group, page_head, pending, section};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt as _};


/// Relecture des places des moteurs.
const REFRESH: Duration = Duration::from_secs(2);

/// L'aide chiffrée de la page.
pub fn slots_help(g: &SlotGroups) -> String {
    let total = g.waiting.len() + g.queued.len() + g.running.len() + g.finished.len();
    if total == 0 {
        return tr(
            "No sessions yet. Start one in any folder, with or without Git, or without a project.",
            "Aucune session pour l'instant. Démarre-en une sur un dossier, git ou non, ou sans projet.",
        ).into();
    }
    let failed = g.finished.iter().filter(|r| r.failed).count();
    let queued = if g.queued.is_empty() { String::new() } else { tr_format!(" · {} queued", " · {} en file", g.queued.len()) };
    let failed = if failed > 0 { tr_format!(", including {failed} failed", ", dont {failed} en échec") } else { String::new() };
    if !is_fr() {
        return format!(
            "{} in progress{queued} · {} waiting for your reply · {} completed or closed{failed}.",
            g.running.len(), g.waiting.len(), g.finished.len(),
        );
    }
    let s = |n: usize| if n > 1 { "s" } else { "" };
    format!(
        "{} en cours{queued} · {} {} ta réponse · {} terminée{} ou fermée{}{failed}.",
        g.running.len(),
        g.waiting.len(),
        if g.waiting.len() > 1 { "attendent" } else { "attend" },
        g.finished.len(),
        s(g.finished.len()),
        s(g.finished.len()),
    )
}

/// Ce que dit la page d'un refus de `harness_engine_places` : `(texte, harness sans la méthode)`.
pub fn places_note(error: &str) -> (String, bool) {
    if unavailable(error, "harness_engine_places") {
        (tr(
            "This harness version doesn’t support engine queues. “Queued” will stay empty.",
            "La file des moteurs n'est pas disponible avec cette version du harness : « En file » reste vide.",
        ).into(), true)
    } else {
        (tr_format!("Could not load engine slots: {error}", "Places des moteurs illisibles : {error}"), false)
    }
}

/// Les groupes de la page, lus dans le store (sessions de la liste, la plus active d'abord).
pub fn groups_of(store: &AgentsStore) -> SlotGroups {
    let listed: Vec<TaskView> = store.listed_tasks().into_iter().cloned().collect();
    let tasks = by_activity(&listed, |id| store.logs.get(id).map(|l| l.entries.as_slice()));
    let now = now_ms();
    slot_groups_with_questions(
        &tasks,
        store.cards.values(),
        store.questions.values(),
        side_of(store),
        store.places.view.as_ref(),
        |id| store.settings_engines().iter().find(|e| e.id == id).map(|e| e.name.clone()).unwrap_or_else(|| id.to_string()),
        |ms| clock(ms, now),
    )
}

#[derive(Clone, Copy)]
enum Slot {
    Waiting,
    Queued,
    Running,
    Finished,
}

/// Pastille de chaque groupe (tons du Board et de la liste) ; un échec en `diag-error`.
fn dot_color(slot: Slot, failed: bool, t: &Tokens) -> Rgba {
    if failed {
        return t.diag_error;
    }
    match slot {
        Slot::Waiting => t.danger,
        Slot::Queued => t.diag_warning,
        Slot::Running => t.diag_info,
        Slot::Finished => t.fg_faint,
    }
}

pub struct SlotsPage {
    store: Entity<AgentsStore>,
    _poll: Task<()>,
    _subscription: Subscription,
    _activation: Subscription,
}

impl SlotsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        // Relecture des places tant que la page vit (la vue est lâchée quand on change de page).
        // Seulement quand la fenêtre est au premier plan (`visibilityState === "visible"`).
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                let alive = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() && this.store.read(cx).connected {
                        this.store.update(cx, |s, cx| s.load_places(true, cx)).detach();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.store.read(cx).connected {
                this.store.update(cx, |s, cx| s.load_places(true, cx)).detach();
            }
        });
        Self { store, _poll: poll, _subscription: subscription, _activation: activation }
    }
}

fn slot_item(row: &SlotRow, slot: Slot, store: &AgentsStore, cx: &App) -> Option<AnyElement> {
    let t = *cx.tokens();
    let task = store.tasks.get(&row.task_id)?;
    let title = store.title_of(&row.task_id);
    let engine = store.engines.iter().find(|e| e.id == task.engine).map(|e| e.name.clone()).unwrap_or_else(|| task.engine.clone());
    let id = row.task_id.clone();
    let row_id = SharedString::from(format!("slot-{}", row.task_id));
    let row_name: SharedString = if matches!(slot, Slot::Waiting) { format!("{title} · {}", row.detail) } else { title.clone() }.into();
    let content: Vec<AnyElement> = vec![
        div().mt(px(7.0)).flex_none().size(px(6.0)).rounded_full().bg(dot_color(slot, row.failed, &t)).into_any_element(),
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(title))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(provider_icon(&task.engine, 12.0, t.fg_muted, cx))
                            .child(div().truncate().child(format!("{} · {engine}", project_name(&task.task_id, &task.repo)))),
                    )
                    .child(
                        div()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(if row.failed { t.diag_error } else { t.fg_soft })
                            .child(row.detail.clone()),
                    )
                    .into_any_element(),
        div().mt(px(2.0)).flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::ArrowUpRight).with_size(px(14.0))).into_any_element(),
    ];
    // Un bouton : Tab, Entrée ouvrent la session.
    Some(
        WithFocus::new(row_id.clone(), move |focus, _, cx| {
            focusable(div().id(row_id), &focus, true, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(row_name)
                .flex()
                .min_h(px(48.0))
                .w_full()
                .items_start()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(t.group_hover))
                .on_click(move |_, _, cx| {
                    let store = AgentsStore::global(cx);
                    let s = store.read(cx);
                    // La première question est celle dont le texte apparaît sous le titre.
                    // Un chat latéral s'ouvre dans son panneau, sans créer de seconde session.
                    let question = s.questions.values().find(|q| q.task_id == id || side_of(s)(&q.task_id).as_ref() == Some(&id));
                    let target = question.map(|q| q.task_id.clone()).unwrap_or_else(|| id.clone());
                    open_task(&target, cx);
                })
                .children(content)
                .into_any_element()
        })
        .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn slot_group(id: &str, title: &'static str, rows: &[SlotRow], empty: &'static str, slot: Slot, first: bool, store: &AgentsStore, cx: &App) -> AnyElement {
    let items: Vec<AnyElement> = if rows.is_empty() {
        vec![pending(empty, cx)]
    } else {
        rows.iter().filter_map(|r| slot_item(r, slot, store, cx)).collect()
    };
    section(SharedString::from(format!("agents-slots-{id}")), title, Some(rows.len().to_string().into_any_element()), first, group(items, cx), cx)
        .into_any_element()
}

impl Render for SlotsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let groups = groups_of(store);
        let note = store.places.error.as_deref().map(places_note);
        let new_session = Button::new("slots-new-session")
            .tone(Tone::Raised)
            .icon(Lucide::SquarePen)
            .label(tr("New session", "Nouvelle session"))
            .on_click(|_, _, cx| AgentsStore::global(cx).update(cx, |s, cx| s.new_session(None, cx)));
        div()
            .child(page_head(tr("Session monitor", "Suivi des sessions"), slots_help(&groups), Some(new_session.into_any_element()), cx))
            .when_some(note, |d, (note, missing)| {
                d.child(
                    div()
                        .id("slots-places-note")
                        .role(gpui_kit::Role::Label)
                        .aria_label(note.clone())
                        .mb(px(16.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(if missing { t.fg_muted } else { t.diag_warning })
                        .child(note),
                )
            })
            .child(slot_group("waiting", tr("Waiting for your reply", "Attend ta réponse"), &groups.waiting, tr("No replies needed right now.", "Aucune réponse attendue pour le moment."), Slot::Waiting, true, store, cx))
            .when(!groups.queued.is_empty(), |d| d.child(slot_group("queued", tr("Queued", "En file"), &groups.queued, "", Slot::Queued, false, store, cx)))
            .child(slot_group("running", tr("In progress", "En cours"), &groups.running, tr("No agents are working right now.", "Aucun agent ne travaille en ce moment."), Slot::Running, false, store, cx))
            .child(slot_group("finished", tr("Completed or closed", "Terminées ou fermées"), &groups.finished, tr("No completed sessions.", "Aucune session terminée."), Slot::Finished, false, store, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize, failed: usize) -> Vec<SlotRow> {
        (0..n).map(|i| SlotRow { task_id: format!("t{i}"), detail: String::new(), failed: i < failed }).collect()
    }

    #[test]
    fn aide_chiffree() {
        assert_eq!(
            slots_help(&SlotGroups::default()),
            "No sessions yet. Start one in any folder, with or without Git, or without a project."
        );
        let g = SlotGroups { waiting: rows(1, 0), queued: vec![], running: rows(2, 0), finished: rows(1, 0) };
        assert_eq!(slots_help(&g), "2 in progress · 1 waiting for your reply · 1 completed or closed.");
        let g = SlotGroups { waiting: rows(2, 0), queued: rows(1, 0), running: rows(0, 0), finished: rows(3, 1) };
        assert_eq!(slots_help(&g), "0 in progress · 1 queued · 2 waiting for your reply · 3 completed or closed, including 1 failed.");
    }

    #[test]
    fn places_illisibles() {
        let (text, missing) = places_note("méthode inconnue : harness_engine_places");
        assert!(missing);
        assert!(text.contains("“Queued” will stay empty"));
        assert_eq!(places_note("délai dépassé"), ("Could not load engine slots: délai dépassé".into(), false));
    }
}
