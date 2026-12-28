//! Onglet « Agents » de la colonne de droite (`review/AgentsTab.tsx`, lot B, AC-2.2 ; Codescape
//! `agents_inspector`, `agent_inspector`) : les sous-agents de la session, « En cours » puis
//! « Agents précédents », les plus récents d'abord ; une ligne ouvre la fiche du sous-agent
//! (titre, « moteur · Lecture seule » sous le Kernel, « moteur » sous Bash, étapes Consigne, Code, Sortie, Activité, Résultat coupées
//! à 4000 caractères), qui revient à la liste par « Agents ». Le code et la sortie restent du
//! texte ; la consigne, l'activité et le résultat passent par le Markdown du fil (sans HTML actif).
//! Logique : `inser_agents::thread::agents`.
//!
//! US27 (FR-027) : les enfants du tour (tâche, tour, id) et les travailleurs qui ont leur propre
//! session forment deux catégories ; chaque enfant dit son tour, un travailleur ouvre sa session,
//! la session d'un travailleur nomme son coordinateur. La fiche d'un enfant actif propose de
//! l'arrêter seul (`stop_panel`), après confirmation avec son nom et son tour.

mod stop_panel;
// Lot 05 : fixture rendable et tests rendus des cohortes (moteurs différents, destination).
#[cfg(test)]
mod cohort_tests;
#[cfg(test)]
mod sheet_tests;

use inser_ui::control::{Control, ControlStyle as _};
use std::time::Duration;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Rgba, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px, relative,
};
use inser_agents::store::{AgentsStore, ChildLinks};
use inser_agents::thread::agents::{AgentStatus, ChildKey, SubAgent, TurnChild, activity_line, agent_name, child_facts_source, turn_agent_steps, child_roster, runner};
use inser_agents::thread::rows::format_working_timer;
use inser_agents::review::open::open_agents;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{Tokens, TokensExt};

use crate::theme::ThreadTheme;
use crate::widgets::chat_markdown::ChatMarkdown;
use crate::widgets::provider_icon::provider_icon;
use crate::widgets::status::tick_every;

/// Étapes dont le texte est du code ou une sortie de terminal : montrées telles quelles.
pub fn raw_step(step: &str) -> bool {
    matches!(step, "cell" | "output")
}

/// La teinte d'un statut (`STATUS_TONE`) : en cours `accent`, terminé gris, incident rouge.
pub fn status_tone(status: AgentStatus, t: &Tokens, th: &ThreadTheme) -> Rgba {
    match status {
        AgentStatus::Run => t.accent,
        AgentStatus::Done => th.muted_fg,
        AgentStatus::Err => th.destructive,
        AgentStatus::Stopped => t.fg_muted,
    }
}

/// Sa durée : figée une fois fini, qui défile tant qu'il travaille.
pub fn agent_duration(agent: &SubAgent, now: i64) -> String {
    format_working_timer(agent.started_at, agent.ended_at.unwrap_or(now))
}

/// Une ligne de sous-agent (`AgentRow` de `thread/SubAgents.tsx`) : logo, nom et dernière
/// activité, statut, durée, chevron. `on_open` : ouvre sa fiche.
pub fn agent_row(id: impl Into<gpui_kit::ElementId>, agent: &SubAgent, on_open: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    agent_button(id, agent, on_open, cx).into_any_element()
}

fn agent_button(id: impl Into<gpui_kit::ElementId>, agent: &SubAgent, on_open: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> Button {
    child_button(id, agent, None, on_open, cx)
}

/// Ce qu'une ligne d'enfant du tour montre en plus : son tour, le nom accessible qui distingue
/// deux homonymes, et le statut d'un arrêt ciblé (« Interrompu » confirmé, « Arrêt… »).
struct ChildExtra {
    turn: Option<u32>,
    label: String,
    homonym: bool,
    stop: Option<&'static str>,
    /// Lot 05 : « modèle · destination » d'une source fiable, sinon rien.
    facts: Option<String>,
}

fn child_button(
    id: impl Into<gpui_kit::ElementId>,
    agent: &SubAgent,
    extra: Option<ChildExtra>,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let t = *cx.tokens();
    let th = ThreadTheme::get(cx);
    // Le nom accessible dit aussi un arrêt ciblé : le statut affiché seul ne s'entend pas.
    let name = match &extra {
        Some(extra) => std::iter::once(extra.label.clone()).chain(extra.facts.clone()).chain(extra.stop.map(str::to_string)).collect::<Vec<_>>().join(" · "),
        None => agent_name(agent),
    };
    let facts = extra.as_ref().and_then(|e| e.facts.clone());
    let shown = if extra.as_ref().is_some_and(|e| e.homonym) {
        format!("{} · {}", agent_name(agent), agent.id)
    } else {
        agent_name(agent)
    };
    let turn = extra.as_ref().and_then(|e| e.turn);
    let status = extra.as_ref().and_then(|e| e.stop).unwrap_or(agent.status.label());
    let tone = match extra.as_ref().and_then(|e| e.stop) {
        Some(_) => th.destructive,
        None => status_tone(agent.status, &t, &th),
    };
    let line = activity_line(agent);
    let title: Option<SharedString> = (!agent.title.trim().is_empty()).then(|| runner(agent).into());
    let code = agent.activity.as_ref().is_some_and(|a| a.code);
    Button::new(id)
        .accessibility_label(name.clone())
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
        .when_some(title, |d, title| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
        .on_click(move |_, w, cx| on_open(w, cx))
        .child(provider_icon(&agent.engine, 15.0, th.foreground, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(div().truncate().text_size(typography::scaled(size::XS, cx)).text_color(th.foreground).child(shown))
                .when_some(facts, |d, facts| d.child(div().truncate().text_role(typography::CAPTION, cx).text_color(th.muted_fg).child(facts)))
                .when(!line.is_empty(), |d| {
                    d.child(div().truncate().text_role(typography::CAPTION, cx).text_color(th.muted_fg).when(code, |d| d.font_family(FONT_MONO)).child(line))
                }),
        )
        .when_some(turn, |d, turn| {
            d.child(div().flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(th.muted_fg).child(tr_format!("Turn {turn}", "Tour {turn}")))
        })
        .child(div().flex_none().text_role(typography::CAPTION, cx).text_color(tone).child(status))
        .child(div().flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(th.muted_fg).child(agent_duration(agent, inser_agents::now_ms())))
        .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::ChevronRight).with_size(px(14.0))))
}

pub struct AgentsTab {
    task_id: SharedString,
    agent: Option<String>,
    // La ligne et le retour de sa fiche partagent le focus, sans le voler au fil.
    turn: Option<u32>,
    row_focus: std::collections::HashMap<(String, Option<u32>), gpui_kit::FocusHandle>,
    store: Entity<AgentsStore>,
    /// L'arrêt à confirmer : la clé et le nom vus quand la commande a été choisie. La
    /// confirmation revalide cette clé dans le store, jamais le nom.
    confirm: Option<(ChildKey, String, u64, String)>,
    /// Le refus local du dernier arrêt confirmé ici (rien n'est parti).
    stop_error: Option<(ChildKey, String)>,
    _tick: Task<()>,
    _subs: Vec<Subscription>,
}

impl AgentsTab {
    /// `agent` : le sous-agent dont la fiche est ouverte (son id), sinon la liste.
    pub fn new(task_id: impl Into<SharedString>, agent: Option<String>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let store = AgentsStore::global(cx);
        let id = task_id.to_string();
        store.update(cx, |s, cx| s.load_transcript(&id, false, cx)).detach();
        let subs = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        // Les durées en cours défilent.
        let tick = tick_every(Duration::from_secs(1), cx);
        Self { task_id, agent, turn: None, row_focus: Default::default(), store, confirm: None, stop_error: None, _tick: tick, _subs: subs }
    }

    /// Ouvre la fiche de `agent`, ou revient à la liste.
    pub fn set_agent(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        self.set_agent_at(agent, None, cx);
    }

    pub fn with_turn(mut self, turn: Option<u32>) -> Self {
        self.turn = turn;
        self
    }

    pub fn agent_turn(&self) -> Option<u32> {
        self.turn
    }

    pub fn set_agent_at(&mut self, agent: Option<String>, turn: Option<u32>, cx: &mut Context<Self>) {
        if self.agent != agent || self.turn != turn {
            self.turn = turn;
            self.agent = agent;
            // Une confirmation ne survit pas au changement de fiche.
            self.confirm = None;
            self.stop_error = None;
            cx.notify();
        }
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// La liste : la session parente d'un travailleur, les enfants du tour (en cours, précédents),
    /// puis les travailleurs qui ont leur propre session.
    fn roster(&self, children: &[TurnChild], workers: &[String], parent: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let th = ThreadTheme::get(cx);
        let (active, previous) = child_roster(children);
        let task = self.task_id.to_string();
        // Le dernier départ de chaque id garde `agent-<id>` ; un ancien homonyme prend son tour.
        let mut latest: std::collections::HashMap<&str, Option<u32>> = Default::default();
        for c in children {
            latest.insert(c.agent.id.as_str(), c.turn);
        }
        let names: Vec<String> = children.iter().map(|c| agent_name(&c.agent)).collect();
        let store = self.store.read(cx);
        // Lot 05 : les faits d'une source fiable, par identité exacte (session, tour, appel, id).
        let calls = store.child_calls_of(&task);
        let source = child_facts_source(cx);
        let rows: Vec<(&'static str, &'static str, Vec<AnyElement>)> = [("In progress", "En cours", active), ("Previous agents", "Agents précédents", previous)]
            .into_iter()
            .map(|(english, french, list)| {
                let rows = list
                    .into_iter()
                    .map(|c| {
                        let name = agent_name(&c.agent);
                        let homonyms = names.iter().filter(|n| **n == name).count() > 1;
                        let label = match c.turn {
                            Some(turn) if homonyms => {
                                let id = &c.agent.id;
                                tr_format!("{name} · turn {turn} · {id}", "{name} · tour {turn} · {id}")
                            }
                            _ => name,
                        };
                        let stop = c.key(&task).and_then(|k| store.child_stop_label(&k));
                        let facts = c.agent.facts(source.as_ref(), &c.identity(&task, &calls)).map(|f| f.short());
                        let element = match latest.get(c.agent.id.as_str()) {
                            Some(turn) if *turn == c.turn => format!("agent-{}", c.agent.id),
                            _ => format!("agent-{}-t{}", c.agent.id, c.turn.unwrap_or(0)),
                        };
                        let (task, id, turn) = (task.clone(), c.agent.id.clone(), c.turn);
                        child_button(SharedString::from(element), &c.agent, Some(ChildExtra { turn: c.turn, label, homonym: homonyms, stop, facts }), move |_, cx| inser_agents::review::open::open_agents_at(&task, Some(&id), turn, cx), cx)
                            .when_some(self.row_focus.get(&(c.agent.id.clone(), turn)), |b, f| b.track_focus(f))
                            .into_any_element()
                    })
                    .collect();
                (english, french, rows)
            })
            .collect();
        let workers = self.worker_rows(workers, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .when_some(parent, |d, parent| d.child(self.parent_line(&parent, cx)))
            .children(rows.into_iter().filter(|(_, _, l)| !l.is_empty()).map(|(english, french, list)| {
                let heading = tr(english, french);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().id(french).role(gpui_kit::Role::Heading).aria_label(heading).px(px(10.0)).text_role(typography::SECTION_HEADER, cx).text_color(th.muted_fg).child(heading))
                    .children(list)
            }))
            .when_some(workers, |d, w| d.child(w))
            .into_any_element()
    }

    fn sheet_links(&self, links: ChildLinks, cx: &Context<Self>) -> AnyElement {
        let button = |id: &'static str, text: String, show: fn(&mut AgentsStore, &ChildLinks, &mut Context<AgentsStore>)| {
            let target = links.clone();
            let (selected, turn) = (self.agent.clone(), self.turn);
            let click = cx.listener(move |tab: &mut Self, _, _, cx| {
                if tab.agent == selected && tab.turn == turn {
                    tab.store.update(cx, |s, cx| show(s, &target, cx));
                }
            });
            super::ui::outline_button(id, text, false, click, cx)
        };
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .gap(px(6.0))
            .when_some(links.parent_turn(), |d, turn| {
                d.child(button("agent-sheet-show-turn", tr_format!("Show turn {turn}", "Voir le tour {turn}"), AgentsStore::show_child_turn))
            })
            .when_some(links.settings_engine(), |d, engine| {
                let name = inser_agents::thread::notices::engine_name(engine);
                d.child(button("agent-sheet-settings", tr_format!("{name} settings", "Réglages de {name}"), AgentsStore::show_child_settings))
            })
            .into_any_element()
    }

    fn sheet(&self, id: &str, children: &[TurnChild], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let th = ThreadTheme::get(cx);
        let store = self.store.read(cx);
        let entries = store.logs.get(self.task_id.as_ref()).map(|l| l.entries.as_slice()).unwrap_or(&[]);
        let mut matches = children.iter().filter(|c| c.agent.id == id && self.turn.is_none_or(|t| c.turn == Some(t)));
        let first = matches.next();
        // Sans tour et avec deux départs du même id, aucune cible implicite.
        let child = first.filter(|_| matches.next().is_none()).cloned();
        let turn = child.as_ref().and_then(|c| c.turn);
        let steps = child.as_ref().map(|_| turn_agent_steps(entries, id, turn)).unwrap_or_default();
        let agent = child.as_ref().map(|c| &c.agent);
        // Le Kernel lance chaque sous-agent en lecture seule sur le worktree, quel que soit le mode ;
        // sous Bash, il a les droits de sa session.
        let bash = self.store.read(cx).is_bash();
        let who = agent.map(|a| if bash { runner(a) } else { tr_format!("{} · Read only", "{} · Lecture seule", runner(a)) }).unwrap_or_default();
        let stop_label = child.as_ref().and_then(|c| c.key(&self.task_id)).and_then(|k| store.child_stop_label(&k));
        let links = child.as_ref().and_then(|c| c.key(&self.task_id)).and_then(|k| store.child_links(&k));
        let facts = child.as_ref().and_then(|c| c.agent.facts(child_facts_source(cx).as_ref(), &c.identity(&self.task_id, &store.child_calls_of(&self.task_id)))).map(|f| f.line());
        let task = self.task_id.to_string();
        let back = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                Button::new("agents-back")
                    .when_some(self.row_focus.get(&(id.to_owned(), turn)), |b, f| b.track_focus(f))
                    .accessibility_label("Agents")
                    .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                    .flex()
                    .control(Control::LG, (28.0, 6.0), cx)
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(th.accent).text_color(t.fg))
                    .on_click(move |_, _, cx| open_agents(&task, None, cx))
                    .child(Icon::new(Lucide::ArrowLeft).with_size(px(13.0)))
                    .child("Agents"),
            )
            .child(div().text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child("/"))
            .child(div().text_size(typography::scaled(size::XS, cx)).text_color(t.fg).child(tr("Subagent", "Sous-agent")));
        let title = |agent: &SubAgent| {
            let name = agent_name(agent);
            if children.iter().any(|c| (c.agent.id != id || c.turn != turn) && agent_name(&c.agent) == name) {
                format!("{name} · {id}")
            } else {
                name
            }
        };
        let header = match agent {
            Some(a) => div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .id("agent-sheet-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(title(a))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.0))
                        .text_role(typography::DIALOG_TITLE, cx)
                        .text_color(t.fg)
                        .child(provider_icon(&a.engine, 16.0, t.fg, cx))
                        .child(div().min_w_0().child(title(a))),
                )
                .child(
                    div()
                        .id("agent-sheet-runner")
                        .role(gpui_kit::Role::Label)
                        .aria_label(format!("{who} · {}", stop_label.unwrap_or_else(|| a.status.label())))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(8.0))
                        .text_role(typography::META.tabular(), cx)
                        .text_color(t.fg_muted)
                        .child(who.clone())
                        .child(match stop_label {
                            Some(label) => div().text_color(th.destructive).child(label),
                            None => div().text_color(status_tone(a.status, &t, &th)).child(a.status.label()),
                        })
                        .child(agent_duration(a, inser_agents::now_ms()))
                        .test_support(),
                )
                // Lot 05 : modèle et destination, seulement d'une source fiable.
                .when_some(facts, |d, facts| {
                    d.child(
                        div()
                            .id("agent-sheet-facts")
                            .role(gpui_kit::Role::Label)
                            .aria_label(facts.clone())
                            .text_role(typography::META.tabular(), cx)
                            .text_color(t.fg_muted)
                            .child(facts)
                            .test_support(),
                    )
                })
                // Son parent : cette session, au tour de son départ.
                .child({
                    let parent = match child.as_ref().and_then(|c| c.turn) {
                        Some(turn) => tr_format!("Subagent of this session · turn {turn}", "Sous-agent de cette session · tour {turn}"),
                        None => tr("Subagent of this session · turn unknown", "Sous-agent de cette session · tour inconnu").to_string(),
                    };
                    div()
                        .id("agent-sheet-parent")
                        .role(gpui_kit::Role::Label)
                        .aria_label(parent.clone())
                        .text_role(typography::META.tabular(), cx)
                        .text_color(t.fg_muted)
                        .child(parent)
                        .test_support()
                })
                .when_some(links, |d, links| d.child(self.sheet_links(links, cx)))
                .into_any_element(),
            None => {
                let missing = tr("This subagent is no longer in the session transcript.", "Ce sous-agent n'est plus dans le transcript de la session.");
                div()
                    .id("agent-sheet-missing")
                    .role(gpui_kit::Role::Label)
                    .aria_label(missing)
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.fg_muted)
                    .child(missing)
                    .into_any_element()
            }
        };
        let task = self.task_id.clone();
        let stop = child.as_ref().and_then(|c| self.stop_panel(c, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(back)
            .child(header)
            .when_some(stop, |d, stop| d.child(stop))
            .when(agent.is_some() && steps.is_empty(), |d| {
                let idle = tr("No activity yet.", "Aucune activité pour l'instant.");
                d.child(div().id("agent-sheet-idle").role(gpui_kit::Role::Label).aria_label(idle).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_muted).child(idle))
            })
            .children(steps.into_iter().map(|s| {
                let body: AnyElement = if raw_step(&s.step) {
                    div()
                        .id(SharedString::from(format!("step-{}", s.key)))
                        .max_h(px(320.0))
                        .overflow_y_scroll()
                        .rounded(px(6.0))
                        .bg(th.card)
                        .px(px(10.0))
                        .py(px(8.0))
                        .text_role(typography::CODE_BLOCK, cx)
                        .text_color(t.fg_soft)
                        .child(s.text.clone())
                        .into_any_element()
                } else {
                    div()
                        .text_color(t.fg_soft)
                        .child(ChatMarkdown::new(SharedString::from(format!("agent-step-{}", s.key)), s.text.clone()).task(Some(task.clone())))
                        .into_any_element()
                };
                div()
                    .id(SharedString::from(format!("agent-sheet-step-{}", s.key)))
                    .role(gpui_kit::Role::Group)
                    .aria_label(format!("{} · {}", s.label, s.text))
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .text_role(typography::CAPTION, cx)
                            .text_color(t.fg_muted)
                            .child(s.label)
                            .when(s.cut, |d| d.child(div().text_color(t.fg_faint).child(tr(" · truncated at 4,000 characters", " · coupé à 4000 caractères")))),
                    )
                    .child(body)
                    .test_support()
            }))
            .into_any_element()
    }
}

impl Render for AgentsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let children = store.turn_children_of(self.task_id.as_ref());
        let workers = store.workers_of(self.task_id.as_ref());
        let parent = store.coordinator_in(self.task_id.as_ref());
        for child in &children {
            self.row_focus.entry((child.agent.id.clone(), child.turn)).or_insert_with(|| cx.focus_handle());
        }
        let body = match self.agent.clone() {
            Some(id) => self.sheet(&id, &children, cx),
            None if children.is_empty() && workers.is_empty() && parent.is_none() => {
                let empty = tr(
                    "No subagents in this session. They’ll appear here when the agent delegates work.",
                    "Aucun sous-agent dans cette session. Ils apparaissent ici quand l'agent délègue une partie du travail.",
                );
                div()
                    .id("agents-empty")
                    .role(gpui_kit::Role::Label)
                    .aria_label(empty)
                    .m_auto()
                    .max_w(px(320.0))
                    .text_center()
                    .text_role(typography::BODY, cx)
                    .text_color(t.fg_muted)
                    .child(empty)
                    .into_any_element()
            }
            None => self.roster(&children, &workers, parent, cx),
        };
        div()
            .id("agents-tab")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_y_scroll()
            .px(px(12.0))
            .py(px(12.0))
            .text_role(typography::BODY, cx)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn tab_et_entree_du_fil_aux_fiches_et_aux_missions(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{Block, Entry, Executor, HarnessClient, Role, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
        use inser_agents::store::TaskLog;
        use serde_json::json;

        const ID: &str = "desk-clavier";
        let window = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert(ID.into(), serde_json::from_value(json!({
                    "taskId":ID, "repo":"/projet", "engine":"codex", "state":"running", "isolation":"kernel"
                })).unwrap());
                s.models.insert("codex".into(), vec![]);
                let entry = |seq, role, block| Entry {
                    v: 1, seq, ts_ms: seq, turn: Some(1), role, message: None, content: vec![block],
                    origin: None,
                };
                let launch = |id: &str, title: &str| Block::Agent {
                    agent_id: id.into(), step: "started".into(), engine: Some("codex".into()),
                    agent: None, title: Some(title.into()), text: None, ok: None,
                };
                let call = |name: &str| Block::ToolUse {
                    id: name.into(), name: name.into(), executor: Executor::Harness, input: json!({"title":"Relecture"}),
                };
                s.logs.insert(ID.into(), TaskLog { loaded: true, entries: vec![
                    entry(1, Role::User, Block::text("Vérifie le projet.")),
                    entry(2, Role::Assistant, call("delegate")),
                    entry(3, Role::System, launch("a", "Audit")),
                    entry(4, Role::System, launch("b", "Tests")),
                    entry(5, Role::Assistant, call("plan_tasks")),
                    entry(6, Role::Assistant, call("spawn_task")),
                ], ..Default::default() });
                s
            });
            AgentsStore::set_global(cx, store);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(720.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::thread::ThreadView::new(ID, w, cx))).unwrap().0
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let tabs = ReviewTabs::global(cx);
            let active = |cx: &App| active_tab(&tabs.read(cx).tabs(ID)).clone();
            let focus = |id: &'static str, w: &mut Window, cx: &mut App| {
                for _ in 0..12 {
                    w.press("tab", cx);
                    if w.find(id).focused() == Some(true) { return }
                }
                panic!("Tab n'atteint pas {id}");
            };
            // Chaque enfant a sa ligne d'emblée, sans groupe à déplier.
            assert!(w.try_find("agents-2:0").is_none());
            focus("agent-a", w, cx);
            assert_eq!(w.find("agent-a").label(), Some("Audit · Codex"));
            w.press("enter", cx);
            assert_eq!(active(cx), ReviewTab::Agents { agent: Some("a".into()), turn: Some(1) });
            for (id, call) in [("mission-5:0", "plan_tasks"), ("mission-6:0", "spawn_task")] {
                focus(id, w, cx);
                w.press("enter", cx);
                assert_eq!(active(cx), ReviewTab::Mission { call: Some(call.into()), turn: Some(1) });
            }
            let tab = cx.new(|cx| AgentsTab::new(ID, None, w, cx));
            w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(tab.clone(), w, cx));
            w.blur(cx);
            w.render_frame(cx);
            focus("agent-b", w, cx);
            w.press("enter", cx);
            assert_eq!(active(cx), ReviewTab::Agents { agent: Some("b".into()), turn: Some(1) });
            tab.update(cx, |tab, cx| tab.set_agent(Some("b".into()), cx));
            w.render_frame(cx);
            assert_eq!(w.find("agents-back").focused(), Some(true));
            w.press("enter", cx);
            assert_eq!(active(cx), ReviewTab::Agents { agent: None, turn: None });
            tab.update(cx, |tab, cx| tab.set_agent(None, cx));
            w.render_frame(cx);
            assert_eq!(w.find("agent-b").focused(), Some(true));
        }).unwrap();
    }

    /// US27 · fixture rendable sans fournisseur : un harness de test local qui note chaque appel,
    /// sert le transcript du parent et confirme l'arrêt ciblé (`interrupted`).
    mod us27 {
        use std::sync::{Arc, Mutex};

        use futures::FutureExt as _;
        use inser_agents::harness::{Block, Entry, EventSink, Executor, HarnessFuture, HarnessTransport, Role, Subscription};
        use serde_json::{Value, json};

        pub const P: &str = "desk-1795940000000-parent";
        pub const W: &str = "desk-1795940000000-parent-w1";

        #[derive(Clone, Default)]
        pub struct Double {
            pub calls: Arc<Mutex<Vec<(String, Value)>>>,
            pub transcript: Arc<Mutex<Vec<Entry>>>,
        }

        impl Double {
            pub fn calls_to(&self, method: &str) -> Vec<Value> {
                self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
            }
        }

        impl HarnessTransport for Double {
            fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
                let parent = params["taskId"] == P;
                self.calls.lock().unwrap().push((method.to_string(), params));
                let reply = match method {
                    "harness_interrupt_agent" => Ok(json!({"status":"interrupted","reason":null})),
                    "harness_transcript" if parent => Ok(serde_json::to_value(self.transcript.lock().unwrap().clone()).unwrap()),
                    "harness_transcript" => Ok(json!([])),
                    _ => Err(format!("méthode inattendue : {method}")),
                };
                futures::future::ready(reply).boxed()
            }
            fn subscribe(&self, _sink: EventSink) -> HarnessFuture<Subscription> {
                futures::future::ready(Err("aucun abonnement".into())).boxed()
            }
        }

        pub fn entry(seq: i64, role: Role, block: Block) -> Entry {
            Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(4), role, message: None, content: vec![block], origin: None }
        }

        pub fn child_step(seq: i64, id: &str, step: &str, title: Option<&str>, ok: Option<bool>) -> Entry {
            let block = Block::Agent {
                agent_id: id.into(),
                step: step.into(),
                engine: Some("codex".into()),
                agent: None,
                title: title.map(Into::into),
                text: Some("Je cherche.".into()),
                ok,
            };
            entry(seq, Role::System, block)
        }

        /// Tour 4 : deux enfants homonymes « Recherche », `d4-1` et `d4-2`.
        pub fn turn_4() -> Vec<Entry> {
            vec![
                entry(1, Role::User, Block::text("Compare les deux pistes.")),
                entry(2, Role::Assistant, Block::ToolUse { id: "d4".into(), name: "delegate".into(), input: json!({}), executor: Executor::Harness }),
                child_step(3, "d4-1", "started", Some("Recherche"), None),
                child_step(4, "d4-2", "started", Some("Recherche"), None),
            ]
        }
    }

    /// AC-27.1 à .3 dans la vue : deux catégories, confirmation avec nom et tour (anglais et
    /// français), annulation sans appel, arrêt du seul enfant visé, vue ancienne sans effet.
    #[gpui_kit::test]
    fn us27_arreter_un_seul_enfant_depuis_sa_fiche(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, TaskView, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, TaskLog};
        use inser_core::i18n::{Language, with_language};
        use serde_json::json;
        use us27::*;

        let double = Double::default();
        *double.transcript.lock().unwrap() = turn_4();
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(double.clone())));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.epoch = 1;
                s.rpc_protocol = Some(4);
                s.session_protocols.agent_interrupt_protocol = Some(1);
                s.harness_methods = Some(["harness_interrupt_agent".to_string()].into_iter().collect());
                for id in [P, W] {
                    let task: TaskView = serde_json::from_value(json!({"taskId":id, "repo":"/projet", "engine":"codex", "state":"running", "isolation":"kernel"})).unwrap();
                    s.tasks.insert(id.into(), task);
                }
                s.logs.insert(P.into(), TaskLog { loaded: true, entries: turn_4(), ..Default::default() });
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(420.0), px(720.0)) })),
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| AgentsTab::new(P, None, w, cx))).unwrap().0;
            (window, store)
        });
        let tab = cx
            .update_window(window, |_, w, cx| {
                let tab = cx.new(|cx| AgentsTab::new(P, None, w, cx));
                w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(tab.clone(), w, cx));
                w.render_frame(cx);
                // Deux catégories : enfants du tour (homonymes distingués par leur tour) et travailleur.
                assert_eq!(w.find("agent-d4-1").label(), Some("Recherche · turn 4 · d4-1"));
                assert_eq!(w.find("agent-d4-2").label(), Some("Recherche · turn 4 · d4-2"));
                let worker = w.find(SharedString::from(format!("worker-{W}"))).label().map(str::to_string).expect("travailleur");
                assert!(worker.ends_with("· own session"), "{worker}");
                with_language(Language::French, || w.render_frame(cx));
                assert_eq!(w.find("agent-d4-2").label(), Some("Recherche · tour 4 · d4-2"));
                w.render_frame(cx);
                // Je sélectionne B, puis je demande l'arrêt : la confirmation nomme sa cible et son tour.
                tab.update(cx, |tab, cx| tab.set_agent(Some("d4-2".into()), cx));
                w.render_frame(cx);
                assert_eq!(w.find("agent-sheet-parent").label(), Some("Subagent of this session · turn 4"));
                w.click("agent-stop-open", cx);
                w.render_frame(cx);
                assert_eq!(
                    w.find("agent-stop-question").label(),
                    Some("Stop “Recherche · d4-2” (turn 4)? Only this subagent stops. The session, its other subagents and its workers continue.")
                );
                assert_eq!(w.find("agent-stop-do").label(), Some("Stop this subagent"));
                with_language(Language::French, || w.render_frame(cx));
                assert_eq!(
                    w.find("agent-stop-question").label(),
                    Some("Arrêter « Recherche · d4-2 » (tour 4) ? Seul ce sous-agent s’arrête. La session, ses autres sous-agents et ses travailleurs continuent.")
                );
                assert_eq!(w.find("agent-stop-do").label(), Some("Arrêter ce sous-agent"));
                assert_eq!(w.find("agent-stop-cancel").label(), Some("Annuler"));
                w.render_frame(cx);
                // Annuler : rien ne part.
                w.click("agent-stop-cancel", cx);
                w.render_frame(cx);
                assert!(w.try_find("agent-stop-question").is_none() && w.try_find("agent-stop-do").is_none());
                assert!(double.calls_to("harness_interrupt_agent").is_empty());
                w.click("agent-stop-open", cx);
                w.render_frame(cx);
                w.click("agent-stop-do", cx);
                tab
            })
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(double.calls_to("harness_interrupt_agent"), [json!({"taskId":P,"expectedTurn":4,"agentId":"d4-2"})]);
            for method in ["harness_interrupt", "harness_stop", "harness_close"] {
                assert!(double.calls_to(method).is_empty(), "{method}");
            }
            assert_eq!(
                w.find("agent-stop-result").label(),
                Some("You stopped “Recherche” (turn 4). The session and the other subagents continue.")
            );
            assert!(w.find_all("agent-stop-open").is_empty(), "pas de second arrêt");
            // La liste : seul B est interrompu ; A et le travailleur continuent.
            tab.update(cx, |tab, cx| tab.set_agent(None, cx));
            w.render_frame(cx);
            assert_eq!(w.find("agent-d4-2").label(), Some("Recherche · turn 4 · d4-2 · Interrupted"));
            assert_eq!(w.find("agent-d4-1").label(), Some("Recherche · turn 4 · d4-1"));
            // Vue ancienne : la fiche de A propose l'arrêt, puis A finit avant la confirmation. La
            // vue relue retire la confirmation ; une autre fenêtre restée sur l'ancienne vue
            // confirme quand même par le store commun : refus visible, aucun appel.
            tab.update(cx, |tab, cx| tab.set_agent(Some("d4-1".into()), cx));
            w.render_frame(cx);
            w.click("agent-stop-open", cx);
            w.render_frame(cx);
            assert!(w.try_find("agent-stop-do").is_some());
            let mut log = turn_4();
            log.push(child_step(5, "d4-1", "finished", None, Some(true)));
            *double.transcript.lock().unwrap() = log.clone();
            store.update(cx, |s, cx| {
                s.logs.get_mut(P).unwrap().entries = log;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("agent-stop-do").is_none() && w.try_find("agent-stop-open").is_none());
            let stale = inser_agents::thread::agents::ChildKey { task_id: P.into(), turn: 4, agent_id: "d4-1".into() };
            assert!(store.update(cx, |s, cx| s.stop_agent(&stale, cx)).is_err());
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1, "aucun autre enfant visé");
            let line = w.find("agent-stop-result").label().map(str::to_string).expect("refus visible");
            assert!(line.contains("already finished") && line.contains("Nothing was stopped"), "{line}");
            assert!(w.find_all("agent-stop-open").is_empty());
            with_language(Language::French, || w.render_frame(cx));
            let ligne = w.find("agent-stop-result").label().map(str::to_string).unwrap();
            assert!(ligne.contains("a déjà fini") && ligne.contains("Rien n’a été arrêté"), "{ligne}");
        })
        .unwrap();
    }

    fn agent(started: i64, ended: Option<i64>) -> SubAgent {
        SubAgent {
            id: "a".into(),
            engine: "codex".into(),
            engine_reported: true,
            requested: None,
            agent: String::new(),
            title: String::new(),
            status: if ended.is_some() { AgentStatus::Done } else { AgentStatus::Run },
            started_at: started,
            ended_at: ended,
            activity: None,
        }
    }

    #[test]
    fn duree_figee_ou_qui_defile() {
        assert_eq!(agent_duration(&agent(0, Some(42_000)), 999_000), "42s");
        assert_eq!(agent_duration(&agent(0, None), 5_000), "5s");
    }

    #[test]
    fn etapes_brutes() {
        assert!(raw_step("cell"));
        assert!(raw_step("output"));
        assert!(!raw_step("message"));
    }
}
