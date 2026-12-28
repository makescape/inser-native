//! Page « Planifications » (`settings/SchedulesPage.tsx` ; `harness_schedules`,
//! `harness_schedules_save`), derrière le drapeau `schedules`. Les tâches que l'hôte lance à
//! heure fixe (`schedules.json`) : une règle (heures `HH:MM` ou intervalle depuis minuit, jours de
//! la semaine), un projet, une consigne, un moteur et un mode (jamais Yolo). Le fichier se
//! remplace en entier : chaque action renvoie toute la liste.
//!
//! Modèle et effort : deux listes déroulantes du catalogue, comme l'original (pas le sélecteur
//! de modèle du fil).

use inser_ui::control::{Control, ControlStyle as _};
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::derive::{is_loose, repo_name};
use inser_agents::harness::{EngineDescriptor, ModuleFileState, PermissionMode, ScheduleEntry, ScheduleView};
use inser_agents::now_ms;
use inser_agents::settings::schedules::{
    DAYS, DraftDefaults, NextTone, RuleKind, RunTone, SCHEDULE_MODES, ScheduleDay, ScheduleDraft, Zone, describe_every, describe_rule,
    draft_of, entry_of, estimate_next_run, missing, next_run_line, run_line, short_prompt, suggest_id, with_enabled, with_schedule,
    without_schedule,
};
use inser_agents::store::{AgentsStore, catalog_key};
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, FlagNote, SelectOption, Tone, action_error, add_row, confirm, failed, field, form_field, group, inline_error,
    WithFocus, focusable, on_escape, page_head, pending, refused_file, row, row_icon_button, section, selectable, tag, toggle,
};
use inser_agents_ui::widgets::status::{mode_label, tick_every};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use crate::controls::segmented;
use crate::roles;

/// US40 : règles programmées du nouveau contrat, distinctes des planifications de l'ancien écran.
pub mod rules;
/// US41 : déclencheurs d'événements, panneau de simulation de la recette visuelle seulement.
pub mod triggers;

fn help() -> &'static str {
    tr(
        "The harness runs these sessions automatically at set times or regular intervals on selected days of the week.",
        "Des sessions que le harness lance seul, à heures fixes ou à intervalle régulier, certains jours de la semaine.",
    )
}

fn approved_hint() -> &'static str {
    tr(
        "An agent proposed this schedule and it was approved. You can only enable, pause or delete it.",
        "Proposée par un agent et approuvée : elle peut seulement être activée, suspendue ou supprimée.",
    )
}

/// Le libellé d'un mode (`plan` → « Plan ») ; inconnu : tel quel.
pub fn mode_text(mode: &str) -> String {
    PermissionMode::parse(mode).map_or(mode.to_string(), |m| mode_label(m).to_string())
}

/// Ce que lance une planification : dépôt · moteur · modèle · effort · mode · instance.
pub fn what_line(e: &ScheduleEntry, engines: &[EngineDescriptor]) -> String {
    let engine = engines.iter().find(|x| x.id == e.engine).map_or(e.engine.clone(), |x| x.name.clone());
    let mut parts = vec![repo_name(&e.project), engine];
    parts.extend(e.model.clone().filter(|m| !m.is_empty()));
    parts.extend(e.effort.as_deref().filter(|x| !x.is_empty()).map(|x| format!("effort {x}")));
    parts.push(format!("mode {}", mode_text(&e.mode)));
    parts.extend(e.instance.as_deref().filter(|x| !x.is_empty()).map(|x| format!("instance {x}")));
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Ajoute ou retire un jour, dans l'ordre de la semaine.
pub fn toggle_day(days: &[ScheduleDay], day: ScheduleDay) -> Vec<ScheduleDay> {
    if days.contains(&day) {
        days.iter().copied().filter(|d| *d != day).collect()
    } else {
        DAYS.into_iter().filter(|d| *d == day || days.contains(d)).collect()
    }
}

/// L'aperçu de la règle saisie (`None` tant qu'elle est incomplète).
pub fn preview(d: &ScheduleDraft) -> Option<String> {
    let rule = entry_of(d).rule;
    let filled = match d.kind {
        RuleKind::Times => rule.times.as_ref().is_some_and(|t| !t.is_empty()),
        RuleKind::Every => rule.every_minutes.is_some_and(|m| m > 0),
    };
    (filled && !d.days.is_empty()).then(|| describe_rule(&rule))
}

/// L'aide sous la règle.
pub fn rule_hint(d: &ScheduleDraft) -> String {
    let head = if d.kind == RuleKind::Times { tr("Enter up to 24 times in 24-hour HH:MM format. ", "HH:MM sur 24 heures, 24 heures au plus. ") } else { "" };
    match preview(d) {
        Some(p) => tr_format!("{head}{p}, local time on this machine.", "{head}{p}, heure locale de la machine."),
        None => tr_format!("{head}Local time on this machine.", "{head}Heure locale de la machine."),
    }
}

/// « min (15 à 720) · toutes les heures ».
pub fn every_hint(every: &str, min: u32, max: u32) -> String {
    let n = every.trim().parse::<u32>().ok().filter(|n| *n > 0 && every.trim().chars().all(|c| c.is_ascii_digit()));
    match n {
        Some(n) => tr_format!("min ({min} to {max}) · {}", "min ({min} à {max}) · {}", describe_every(n)),
        None => tr_format!("min ({min} to {max})", "min ({min} à {max})"),
    }
}

/// La session ouverte ou le projet du brouillon prime sur l'ordre d'arrivée des tâches.
fn default_project(s: &AgentsStore, cx: &App) -> String {
    let active = s.panes.get(s.active_pane()).and_then(|id| s.tasks.get(id));
    if let Some(task) = active {
        if !is_loose(&task.task_id, &task.repo) {
            return task.repo.clone();
        }
    } else if let Some(path) = s.draft_repo.as_ref().filter(|p| !p.trim().is_empty()) {
        return path.clone();
    }
    s.known_repos(cx).into_iter().next().map(|r| r.path).unwrap_or_default()
}

/// Le formulaire d'une planification : les champs de `ScheduleEntry`, rien de plus.
struct Form {
    /// `None` : nouvelle planification.
    previous: Option<String>,
    draft: ScheduleDraft,
    id_touched: bool,
    /// Pendant une écriture du programme dans un champ : son événement n'est pas une saisie.
    syncing: bool,
    prompt: Entity<TextareaState>,
    id: Entity<InputState>,
    times: Entity<InputState>,
    every: Entity<InputState>,
    project: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub struct SchedulesPage {
    store: Entity<AgentsStore>,
    /// L'id de la planification en édition, `""` pour une nouvelle.
    editing: Option<String>,
    form: Option<Form>,
    confirming: Option<String>,
    /// US40 : le nouveau contrat, au-dessus de la liste historique.
    rules: Entity<rules::RulesPanel>,
    /// US41 : seulement avec la recette visuelle demandée (`INSER_MOCK_SCHEDULE=us41`).
    triggers: Option<Entity<triggers::TriggersPanel>>,
    legacy: bool,
    _tick: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SchedulesPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_local(rules::LocalRules::default(), window, cx)
    }

    pub(crate) fn with_local(local: rules::LocalRules, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let rules = cx.new(|cx| rules::RulesPanel::with_local(store.clone(), local, window, cx));
        let triggers = inser_core::harness::triggers::demo_requested().then(|| cx.new(triggers::TriggersPanel::new));
        // Les recettes visuelles US40 et US41 ne sollicitent jamais l'ancien transport.
        let legacy = !rules.read(cx).is_demo() && triggers.is_none() && Self::has_legacy(store.read(cx));
        if legacy {
            store.update(cx, |s, cx| s.load_schedules(false, cx)).detach();
        }
        // La page accepte des brouillons hors ligne. Une reconnexion peut rétablir
        // la lecture de l’ancien format sans détruire le formulaire en cours.
        let subscriptions = vec![cx.observe(&store, |this, store, cx| {
            let available = !this.rules.read(cx).is_demo() && this.triggers.is_none() && Self::has_legacy(store.read(cx));
            if std::mem::replace(&mut this.legacy, available) != available && available {
                store.update(cx, |s, cx| s.load_schedules(false, cx)).detach();
            }
            cx.notify();
        })];
        // La prochaine exécution estimée suit l'heure, toutes les 30 s (le tour de l'hôte).
        let tick = tick_every(Duration::from_secs(30), cx);
        Self { store, editing: None, form: None, confirming: None, rules, triggers, legacy, _tick: tick, _subscriptions: subscriptions }
    }

    fn has_legacy(store: &AgentsStore) -> bool {
        !store.is_bash() && store.settings_method_offered("harness_schedules")
    }

    fn open_form(&mut self, schedule: Option<ScheduleEntry>, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let offered = offered_engines(&s.engines);
        let defaults = DraftDefaults {
            engine: offered.first().map(|e| e.id.clone()).unwrap_or_default(),
            project: default_project(s, cx),
            every: 60,
        };
        let draft = draft_of(schedule.as_ref(), &defaults);
        let is_new = schedule.is_none();
        self.editing = Some(schedule.as_ref().map(|e| e.id.clone()).unwrap_or_default());

        let input = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            let placeholder = placeholder.to_string();
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let prompt = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).auto_grow(3, 12);
            s.set_value(draft.prompt.clone(), window, cx);
            s
        });
        let id = input(&draft.id, "", window, cx);
        let times = input(&draft.times, "02:30, 14:00", window, cx);
        let every = input(&draft.every, "", window, cx);
        let project = input(&draft.project, "", window, cx);

        let subscriptions = vec![
            cx.subscribe_in(&prompt, window, |this, input, ev: &InputEvent, window, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let value = input.read(cx).value().to_string();
                let taken: Vec<String> =
                    this.store.read(cx).schedules.view.as_ref().map(|v| v.schedules.iter().map(|s| s.entry.id.clone()).collect()).unwrap_or_default();
                let Some(f) = this.form.as_mut() else { return };
                f.draft.prompt = value.clone();
                // L'identifiant est proposé depuis la consigne tant qu'il n'a pas été touché.
                if !f.id_touched {
                    let suggested = suggest_id(&value, &taken);
                    f.draft.id = suggested.clone();
                    f.syncing = true;
                    let id = f.id.clone();
                    id.update(cx, |s, cx| s.set_value(suggested, window, cx));
                    if let Some(f) = this.form.as_mut() {
                        f.syncing = false;
                    }
                }
                cx.notify();
            }),
            cx.subscribe(&id, |this, input, ev: &InputEvent, cx| {
                // Entrée dans un champ d'une ligne envoie le formulaire (`<form onSubmit>`).
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                    return;
                }
                if let (InputEvent::Change, Some(f)) = (ev, this.form.as_mut()) {
                    f.draft.id = input.read(cx).value().to_string();
                    if !f.syncing {
                        f.id_touched = true;
                    }
                    cx.notify();
                }
            }),
            cx.subscribe(&times, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                } else if let (InputEvent::Change, Some(f)) = (ev, this.form.as_mut()) {
                    f.draft.times = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&every, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                } else if let (InputEvent::Change, Some(f)) = (ev, this.form.as_mut()) {
                    f.draft.every = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&project, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                } else if let (InputEvent::Change, Some(f)) = (ev, this.form.as_mut()) {
                    f.draft.project = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        if is_new {
            window.focus(&prompt.focus_handle(cx), cx);
        }
        let engine = draft.engine.clone();
        self.form = Some(Form {
            previous: schedule.map(|e| e.id),
            draft,
            id_touched: !is_new,
            syncing: false,
            prompt,
            id,
            times,
            every,
            project,
            _subscriptions: subscriptions,
        });
        self.store.update(cx, |s, cx| {
            s.load_providers(false, cx).detach();
            if !engine.is_empty() {
                s.load_models(&engine, false, None, cx).detach();
            }
        });
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.form = None;
        cx.notify();
    }

    fn patch(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ScheduleDraft)) {
        if let Some(form) = self.form.as_mut() {
            f(&mut form.draft);
        }
        cx.notify();
    }

    fn set_engine(&mut self, engine: String, cx: &mut Context<Self>) {
        self.patch(cx, |d| {
            d.engine = engine.clone();
            d.instance.clear();
            d.model.clear();
            d.effort.clear();
        });
        if !engine.is_empty() {
            self.store.update(cx, |s, cx| s.load_models(&engine, false, None, cx)).detach();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else { return };
        if self.store.read(cx).schedules.op.is_some() {
            return;
        }
        if missing(&form.draft).is_some() {
            return;
        }
        let Some(view) = self.store.read(cx).schedules.view.clone() else { return };
        let entries: Vec<ScheduleEntry> = view.schedules.iter().map(|s| s.entry.clone()).collect();
        let next = with_schedule(&entries, entry_of(&form.draft), form.previous.as_deref());
        let id = form.previous.clone().unwrap_or_default();
        let task = self.store.update(cx, |s, cx| s.save_schedules(next, &id, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                this.update(cx, |this, cx| this.close_form(cx)).ok();
            }
        })
        .detach();
    }

    fn save(&mut self, entries: Vec<ScheduleEntry>, id: String, done: bool, cx: &mut Context<Self>) {
        let task = self.store.update(cx, |s, cx| s.save_schedules(entries, &id, cx));
        cx.spawn(async move |this, cx| {
            if task.await && done {
                this.update(cx, |this, cx| {
                    this.confirming = None;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Une planification : quand, quoi, ses exécutions ; activée, modifier, supprimer.
    fn schedule_row(&self, s: &ScheduleView, all: &[ScheduleEntry], max_failures: u32, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let e = s.entry.clone();
        let engines = self.store.read(cx).engines.clone();
        let run = run_line(s.run.as_ref(), max_failures, Zone::Local);
        let now = now_ms();
        let next = next_run_line(estimate_next_run(s, now, Zone::Local), now, Zone::Local);
        let what = what_line(&e, &engines);
        let project: SharedString = e.project.clone().into();
        let prompt: SharedString = e.prompt.clone().into();
        let id = e.id.clone();
        let run_color = match run.tone {
            RunTone::Error => t.diag_error,
            RunTone::Warn => t.diag_warning,
            RunTone::Muted => t.fg_faint,
        };
        let entries = all.to_vec();
        let this = cx.entity().downgrade();
        let toggle_entries = entries.clone();
        let toggle_id = id.clone();
        let edit_entry = e.clone();
        let ask_id = id.clone();
        let del_entries = entries;
        let del_id = id.clone();
        let cancel = cx.entity().downgrade();
        let approved = e.approval.is_some();
        div()
            .child(
                row()
                    .items_start()
                    .py(px(10.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_baseline()
                                    .gap_x(px(8.0))
                                    .gap_y(px(2.0))
                                    .child(div().text_color(if e.enabled { t.fg } else { t.fg_muted }).child(describe_rule(&e.rule)))
                                    .when(!e.enabled, |d| d.child(tag(tr("paused", "suspendue"), cx)))
                                    .when(approved, |d| {
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!("schedule-approved-{id}")))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_role(typography::DESCRIPTION, cx)
                                                .text_color(t.fg_muted)
                                                .tooltip(|w, cx| tooltip(approved_hint(), w, cx))
                                                .child(Icon::new(Lucide::BadgeCheck).with_size(px(12.0)))
                                                .child(tr("approved", "approuvée")),
                                        )
                                    })
                                    .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(id.clone())),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("schedule-what-{id}")))
                                    .mt(px(1.0))
                                    .text_role(typography::DESCRIPTION, cx)
                                    .text_color(t.fg_muted)
                                    .tooltip(move |w, cx| tooltip(project.clone(), w, cx))
                                    .child(what),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("schedule-prompt-{id}")))
                                    .mt(px(1.0))
                                    .text_role(typography::DESCRIPTION, cx)
                                    .text_color(t.fg_soft)
                                    .tooltip(move |w, cx| tooltip(prompt.clone(), w, cx))
                                    .child(tr_format!("“{}”", "« {} »", short_prompt(&e.prompt, 90))),
                            )
                            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(run_color).child(run.text))
                            .when_some(next, |d, line| {
                                let title: SharedString = line.title.into();
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("schedule-next-{id}")))
                                        .mt(px(1.0))
                                        .text_role(typography::DESCRIPTION, cx)
                                        .text_color(if line.tone == NextTone::Warn { t.diag_warning } else { t.fg_faint })
                                        .tooltip(move |w, cx| tooltip(title.clone(), w, cx))
                                        .child(line.text),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .child(toggle(
                                SharedString::from(format!("schedule-enabled-{id}")),
                                e.enabled,
                                false,
                                Some(tr("Enabled", "Activée").into()),
                                move |on, _, cx| {
                                    if busy {
                                        return;
                                    }
                                    let next = with_enabled(&toggle_entries, &toggle_id, on);
                                    let id = toggle_id.clone();
                                    this.update(cx, |this, cx| this.save(next, id, false, cx)).ok();
                                },
                                cx,
                            ))
                            .child(row_icon_button(
                                SharedString::from(format!("schedule-edit-{id}")),
                                Lucide::Pencil,
                                if approved { approved_hint().to_string() } else { tr_format!("Edit {id}", "Modifier {id}") },
                                busy || approved,
                                cx.listener(move |this, _, window, cx| this.open_form(Some(edit_entry.clone()), window, cx)),
                                cx,
                            ))
                            .child(row_icon_button(
                                SharedString::from(format!("schedule-delete-{id}")),
                                Lucide::Trash,
                                tr_format!("Delete {id}", "Supprimer {id}"),
                                busy,
                                cx.listener(move |this, _, _, cx| {
                                    this.confirming = Some(ask_id.clone());
                                    cx.notify();
                                }),
                                cx,
                            )),
                    ),
            )
            .when(self.confirming.as_deref() == Some(id.as_str()), |d| {
                d.child(confirm(
                    &format!("schedule-{id}"),
                    tr_format!(
                        "Removing {id} from schedules.json will stop future runs. Existing sessions will remain.",
                        "{id} est retirée de schedules.json : elle ne partira plus. Les sessions qu'elle a déjà lancées restent."),
                    tr("Delete", "Supprimer"),
                    busy,
                    None,
                    move |_, cx| {
                        cancel
                            .update(cx, |this, cx| {
                                this.confirming = None;
                                cx.notify();
                            })
                            .ok();
                    },
                    cx.listener(move |this, _, _, cx| {
                        let next = without_schedule(&del_entries, &del_id);
                        this.save(next, del_id.clone(), true, cx)
                    }),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn form_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(f) = self.form.as_ref() else { return div().into_any_element() };
        let s = self.store.read(cx);
        let view = s.schedules.view.clone();
        let busy = s.schedules.op.is_some();
        let refused = s.schedules.action_error.clone();
        let offered: Vec<(String, String)> = offered_engines(&s.engines).iter().map(|e| (e.id.clone(), e.name.clone())).collect();
        let repos = s.known_repos(cx);
        let catalog = s.models.get(&catalog_key(&f.draft.engine, None)).cloned().unwrap_or_default();
        let instances: Vec<_> = s.providers.instances.iter().flatten().filter(|v| v.driver == f.draft.engine).cloned().collect();
        let min = view.as_ref().map_or(15, |v| v.min_every_minutes);
        let max = view.as_ref().map_or(720, |v| v.max_every_minutes);
        let d = f.draft.clone();
        let is_new = f.previous.is_none();
        let lacking = missing(&d);
        let model = catalog.iter().find(|m| m.id == d.model).cloned();

        let small = |hint: &str| div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(hint.to_string()).into_any_element();
        let mono_field = |input: &Entity<InputState>, cx: &App| field(input, window, cx).text_role(roles::MONO, cx);

        // Consigne : zone de texte de 3 lignes au moins.
        let prompt = div()
            .min_h(px(64.0))
            .w_full()
            .rounded(px(6.0))
            .bg(t.fills().field)
            .px(px(10.0))
            .py(px(4.0))
            .text_role(typography::INPUT, cx)
            .text_color(t.fg)
            .child(inser_ui::field::flush_textarea(Textarea::new(&f.prompt).appearance(false), typography::INPUT, cx));

        let id_control: AnyElement = if is_new {
            mono_field(&f.id, cx).w_full().into_any_element()
        } else {
            div()
                .control(Control::LG, (30.0, 6.0), cx)
                .flex()
                .items_center()
                .bg(t.fills().field)
                .px(px(10.0))
                .text_role(roles::MONO, cx)
                .text_color(t.fg_muted)
                .child(d.id.clone())
                .into_any_element()
        };

        let this = cx.entity().downgrade();
        let kind = segmented(
            "schedule-form-when",
            &d.kind,
            vec![(RuleKind::Times, tr("Set times", "Heures fixes").into()), (RuleKind::Every, tr("Interval", "Intervalle").into())],
            move |kind, _, cx| {
                this.update(cx, |this, cx| this.patch(cx, |d| d.kind = kind)).ok();
            },
            cx,
        );
        let rule_input: AnyElement = match d.kind {
            RuleKind::Times => mono_field(&f.times, cx).w(px(200.0)).into_any_element(),
            RuleKind::Every => div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(mono_field(&f.every, cx).w(px(80.0)))
                .child(small(&every_hint(&d.every, min, max)))
                .into_any_element(),
        };
        let days = div().flex().items_center().gap(px(4.0)).children(DAYS.into_iter().map(|day| {
            let on = d.days.contains(&day);
            // Un bouton bascule (`aria-pressed`) : arrêt de Tab, Espace / Entrée.
            let toggle_day_click = cx.listener(move |this, _, _, cx| this.patch(cx, |d| d.days = toggle_day(&d.days, day)));
            let day_id = SharedString::from(format!("schedule-day-{}", day.as_str()));
            WithFocus::new(day_id.clone(), move |focus, _, cx| {
            focusable(div().id(day_id), &focus, true, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(day.name())
                .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                .flex()
                .control(Control::LG, (26.0, 6.0), cx)
                .w(px(32.0))
                .items_center()
                .justify_center()
                .text_role(typography::BUTTON_SM, cx)
                .cursor_pointer()
                .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                .when(!on, |d| d.bg(t.fills().field).text_color(t.fg_faint).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                .tooltip(move |w, cx| tooltip(day.name(), w, cx))
                .on_click(toggle_day_click)
                .child(day.short())
                .into_any_element()
            })
        }));
        let when = div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .child(div().w(px(140.0)).flex_none().pt(px(6.0)).text_role(typography::LABEL, cx).text_color(t.fg_soft).child(tr("When", "Quand")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap(px(6.0))
                    .child(div().flex().flex_wrap().items_center().gap(px(8.0)).child(kind).child(rule_input))
                    .child(days)
                    .child(small(&rule_hint(&d))),
            );

        // Projet : chemin saisi, et les dépôts connus en suggestions.
        let project_input = f.project.clone();
        let suggestions: Vec<SelectOption> =
            repos.iter().map(|r| SelectOption::new(r.path.clone(), format!("{} · {}", r.name, r.path))).collect();
        let project = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(mono_field(&f.project, cx).flex_1())
            .when(!suggestions.is_empty(), |d| {
                d.child(
                    FieldSelect::new("schedule-form-projects", suggestions, None, move |value, window, cx| {
                        let value = value.to_string();
                        project_input.update(cx, |s, cx| s.set_value(value, window, cx));
                    })
                    .placeholder(tr("Known repositories", "Dépôts connus"))
                    .width(px(150.0)),
                )
            });

        // Moteur et instance.
        let mut engine_options: Vec<SelectOption> = Vec::new();
        if !offered.iter().any(|(id, _)| *id == d.engine) {
            engine_options.push(SelectOption::new(d.engine.clone(), d.engine.clone()));
        }
        engine_options.extend(offered.iter().map(|(id, name)| SelectOption::new(id.clone(), name.clone())));
        let this = cx.entity().downgrade();
        let engine = FieldSelect::new("schedule-form-engine", engine_options, Some(d.engine.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.set_engine(value, cx)).ok();
        });
        let mut instance_options = vec![SelectOption::new("", tr("Default instance", "Instance par défaut"))];
        if !d.instance.is_empty() && !instances.iter().any(|v| v.id == d.instance) {
            instance_options.push(SelectOption::new(d.instance.clone(), d.instance.clone()));
        }
        instance_options.extend(instances.iter().map(|v| {
            SelectOption::new(v.id.clone(), v.label.as_ref().map_or(v.id.clone(), |l| format!("{l} ({})", v.id)))
        }));
        let this = cx.entity().downgrade();
        let instance =
            FieldSelect::new("schedule-form-instance", instance_options, Some(d.instance.clone().into()), move |value, _, cx| {
                let value = value.to_string();
                this.update(cx, |this, cx| this.patch(cx, |d| d.instance = value)).ok();
            })
            .width(px(260.0));

        // Modèle et effort (facultatifs).
        let mut model_options = vec![SelectOption::new("", tr("Default model", "Modèle par défaut"))];
        if !d.model.is_empty() && model.is_none() {
            model_options.push(SelectOption::new(d.model.clone(), d.model.clone()));
        }
        model_options.extend(catalog.iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone())));
        let this = cx.entity().downgrade();
        let model_select = FieldSelect::new("schedule-form-model", model_options, Some(d.model.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| {
                this.patch(cx, |d| {
                    d.model = value;
                    d.effort.clear();
                })
            })
            .ok();
        })
        .width(px(260.0));
        let efforts = model.as_ref().map(|m| m.efforts.clone()).unwrap_or_default();
        let mut effort_options = vec![SelectOption::new("", tr("Default effort", "Effort par défaut"))];
        if !d.effort.is_empty() && !efforts.contains(&d.effort) {
            effort_options.push(SelectOption::new(d.effort.clone(), d.effort.clone()));
        }
        effort_options.extend(efforts.iter().map(|e| SelectOption::new(e.clone(), e.clone())));
        let this = cx.entity().downgrade();
        let effort = FieldSelect::new("schedule-form-effort", effort_options, Some(d.effort.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.patch(cx, |d| d.effort = value)).ok();
        })
        .disabled(d.effort.is_empty() && efforts.is_empty());

        let this = cx.entity().downgrade();
        let mode = segmented(
            "schedule-form-mode",
            &d.mode,
            // Une planification écrite avec un mode retiré (`ask`) le montre et le garde tant qu'on
            // n'en choisit pas un autre.
            SCHEDULE_MODES
                .into_iter()
                .chain(Some(d.mode.as_str()).filter(|m| !SCHEDULE_MODES.contains(m)))
                .map(|m| (m.to_string(), SharedString::from(mode_text(m))))
                .collect(),
            move |mode, _, cx| {
                this.update(cx, |this, cx| this.patch(cx, |d| d.mode = mode)).ok();
            },
            cx,
        );
        let this = cx.entity().downgrade();
        let enabled = toggle(
            "schedule-form-enabled",
            d.enabled,
            false,
            None,
            move |on, _, cx| {
                this.update(cx, |this, cx| this.patch(cx, |d| d.enabled = on)).ok();
            },
            cx,
        );
        let inline = |label: &str, control: AnyElement, hint: &str, cx: &App| {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(div().w(px(140.0)).flex_none().text_role(typography::LABEL, cx).text_color(t.fg_soft).child(label.to_string()))
                .child(div().flex().items_center().gap(px(8.0)).child(control).child(small(hint)))
        };

        let dismiss = cx.listener(|this: &mut Self, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_schedules_error(cx)));
        let close = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| this.close_form(cx));
        let esc = cx.entity().downgrade();
        div()
            .id("schedule-form")
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| this.close_form(cx)).ok();
            }))
            .child(form_field(tr("Prompt", "Consigne"), Some(small(tr(
                "The session’s first message, as in a new session. Maximum 16 KiB.",
                "Le premier message de la session, comme dans une nouvelle session ; 16 Kio au plus.",
            ))), false, prompt, cx))
            .child(form_field(
                tr("ID", "Identifiant"),
                Some(small(if is_new {
                    tr(
                        "Start with a letter. Use a–z, 0–9 and hyphens, up to 40 characters. IDs must be unique. Sessions are named desk-sched-<id>-…",
                        "a-z, 0-9 et -, une lettre d'abord, 40 caractères au plus ; unique. Les sessions lancées s'appellent desk-sched-<identifiant>-…",
                    )
                } else {
                    tr(
                        "The ID is fixed. To change it, delete and recreate the schedule.",
                        "L'identifiant ne change pas : supprime et recrée pour en changer.",
                    )
                })),
                false,
                id_control,
                cx,
            ))
            .child(when)
            .child(form_field(
                tr("Project", "Projet"),
                Some(small(tr(
                    "Absolute folder path, checked on every run. If the folder is missing, the session fails to start.",
                    "Chemin absolu du dossier, vérifié à chaque exécution : un dossier absent est un démarrage échoué.",
                ))),
                false,
                project,
                cx,
            ))
            .child(form_field(tr("Engine", "Moteur"), None, false, div().flex().flex_wrap().items_center().gap(px(8.0)).child(engine).child(instance), cx))
            .child(form_field(
                tr("Model", "Modèle"),
                Some(small(tr("Optional. Leave blank to use engine defaults.", "Facultatifs : sans eux, ceux par défaut du moteur."))),
                false,
                div().flex().flex_wrap().items_center().gap(px(8.0)).child(model_select).child(effort),
                cx,
            ))
            .child(inline("Mode", mode, tr("Schedules can’t use Yolo mode.", "Yolo n'est pas permis à une planification."), cx))
            .child(inline(tr("Enabled", "Activée"), enabled, tr(
                "Paused schedules stay in the file and won’t run.",
                "Suspendue, elle reste dans le fichier et ne part pas.",
            ), cx))
            .children(inline_error("schedule-refused", refused.as_deref(), dismiss, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .when_some(lacking, |d, l| d.child(div().mr_auto().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr_format!(
                        "Missing {l}.",
                        "Il manque {l}."))))
                    .child(Button::new("schedule-form-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(close))
                    .child(
                        Button::new("schedule-form-save")
                            .tone(Tone::Raised)
                            .label(if busy {
                                tr("Saving…", "Enregistrement…")
                            } else if is_new {
                                tr("Add", "Ajouter")
                            } else {
                                tr("Save", "Enregistrer")
                            })
                            .disabled(busy || lacking.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }
}

/// « Réessayer » / « Relire les planifications ».
fn reload(cx: &mut Context<SchedulesPage>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(|this: &mut SchedulesPage, _, _, cx| this.store.update(cx, |s, cx| s.load_schedules(true, cx)).detach())
}

impl Render for SchedulesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.store.read(cx).schedules.clone();
        let busy = slot.op.is_some();

        let mut rows: Vec<AnyElement> = Vec::new();
        match &slot.view {
            None => rows.push(match &slot.error {
                Some(e) => failed("schedules-retry", tr("Schedules rejected", "Planifications refusées"), e, reload(cx), cx),
                None => pending(tr("Loading schedules…", "Lecture des planifications…"), cx),
            }),
            Some(view) => {
                if let Some(e) = &slot.error {
                    rows.push(failed("schedules-reread", tr("Refresh failed", "Relecture en échec"), e, reload(cx), cx));
                }
                if view.state == ModuleFileState::Refused {
                    rows.push(refused_file(view.reason.as_deref(), &view.file, cx));
                }
                if view.schedules.is_empty() && view.state != ModuleFileState::Refused {
                    rows.push(pending(tr("No schedules. Nothing runs automatically.", "Aucune planification : rien ne part tout seul."), cx));
                }
                let entries: Vec<ScheduleEntry> = view.schedules.iter().map(|s| s.entry.clone()).collect();
                for s in &view.schedules {
                    if self.editing.as_deref() == Some(s.entry.id.as_str()) {
                        rows.push(self.form_view(window, cx));
                    } else {
                        rows.push(self.schedule_row(s, &entries, view.max_failures, busy, cx));
                    }
                }
                if self.editing.as_deref() == Some("") {
                    rows.push(self.form_view(window, cx));
                } else {
                    rows.push(add_row(
                        "schedules-add",
                        tr("New schedule", "Nouvelle planification"),
                        busy || self.editing.is_some() || view.schedules.len() >= view.max_schedules as usize,
                        cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                        cx,
                    ));
                }
            }
        }

        let aside = slot
            .view
            .is_some()
            .then(|| row_icon_button("schedules-reload", Lucide::RefreshCw, tr("Refresh schedules", "Relire les planifications"), slot.loading || busy, reload(cx), cx));
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_schedules_error(cx)));
        let list_aside = slot.view.as_ref().map(|v| {
            div()
                .child(tr_format!(
                    "{} of {} · paused after {} consecutive failed starts",
                    "{} sur {} · arrêtée après {} démarrages échoués de suite",
                    v.schedules.len(),
                    v.max_schedules,
                    v.max_failures
                ))
                .into_any_element()
        });
        let file = slot.view.as_ref().map(|v| v.file.clone());
        let legacy = self.legacy;

        div()
            .child(page_head(
                tr("Schedules", "Planifications"),
                if legacy {
                    help()
                } else {
                    tr("Check the next runs and set limits for each rule.", "Vérifie les prochaines exécutions et fixe les limites de chaque règle.")
                },
                aside.filter(|_| legacy),
                cx,
            ))
            .when(legacy, |d| d.child(FlagNote::new("schedules", tr("Scheduled runs", "Le lancement planifié"))))
            .child(self.rules.clone())
            .when_some(self.triggers.clone(), |d, panel| d.child(panel))
            .when(legacy, |d| d.child(self.legacy_view(slot.clone(), list_aside, file, rows, dismiss, cx)))
    }
}

impl SchedulesPage {
    /// La liste historique (`schedules.json`, anciennes méthodes), inchangée.
    fn legacy_view(
        &self,
        slot: inser_agents::store::SchedulesSlot,
        list_aside: Option<AnyElement>,
        file: Option<String>,
        rows: Vec<AnyElement>,
        dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        div()
            .when(self.editing.is_none(), |d| d.children(action_error("schedules-action-error", slot.action_error.as_deref(), dismiss, cx)))
            .child(section(
                "agents-schedules-list",
                tr("Schedules · old screen", "Planifications · ancien écran"),
                list_aside,
                false,
                div().child(group(rows, cx)).when_some(file, |d, file| {
                    d.child(
                        div()
                            .mx(px(2.0))
                            .mt(px(8.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_faint)
                            .child(tr(
                                "Editing a schedule resets its failure count. Missed runs won’t start. File: ",
                                "Modifier une planification la fait repartir de zéro : échecs oubliés, aucun créneau passé ne part. Fichier : ",
                            ))
                            .child(div().font_family(FONT_MONO).child(selectable("agents-schedules-file", &file, cx))),
                    )
                }),
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::ScheduleRule;

    fn entry() -> ScheduleEntry {
        ScheduleEntry {
            id: "nuit".into(),
            enabled: true,
            rule: ScheduleRule { times: Some(vec!["02:30".into()]), every_minutes: None, days: None },
            project: "C:\\dev\\inser".into(),
            prompt: "Relis les tests".into(),
            engine: "claude".into(),
            instance: None,
            mode: "plan".into(),
            model: Some("opus".into()),
            effort: Some("high".into()),
            approval: None,
        }
    }

    #[gpui_kit::test]
    fn projet_ajoute_sans_session_et_planification_existante(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let project = "/Users/dev/Été en ville";
        store.update(cx, |s, cx| {
            s.add_project(project, cx);
            s.new_session(Some(project.into()), cx);
        });
        let (page, cx) = cx.add_window_view(SchedulesPage::new);
        page.update_in(cx, |p, w, cx| {
            p.open_form(None, w, cx);
            let form = p.form.as_ref().expect("nouvelle planification");
            assert_eq!(form.project.read(cx).value().as_str(), project);
            assert_eq!(entry_of(&form.draft).project, project);
            p.close_form(cx);
            p.open_form(Some(entry()), w, cx);
            let form = p.form.as_ref().expect("planification existante");
            assert_eq!(form.draft.project, entry().project);
        });
    }

    #[test]
    fn ligne_quoi() {
        let line = what_line(&entry(), &[]);
        assert!(line.ends_with("claude · opus · effort high · mode Plan"), "{line}");
        let line = what_line(&ScheduleEntry { model: None, effort: None, instance: Some("cle".into()), ..entry() }, &[]);
        assert!(line.ends_with("claude · mode Plan · instance cle"), "{line}");
    }

    #[test]
    fn jours_dans_l_ordre() {
        use ScheduleDay::*;
        assert_eq!(toggle_day(&[Fri, Mon], Wed), [Mon, Wed, Fri]);
        assert_eq!(toggle_day(&[Mon, Wed], Mon), [Wed]);
    }

    #[test]
    fn apercu_et_aides() {
        let defaults = DraftDefaults { engine: "claude".into(), project: "C:\\dev".into(), every: 60 };
        let mut d = draft_of(None, &defaults);
        assert_eq!(preview(&d), None);
        assert_eq!(rule_hint(&d), "Enter up to 24 times in 24-hour HH:MM format. Local time on this machine.");
        d.times = "02:30".into();
        assert!(preview(&d).is_some_and(|p| p.contains("02:30")));
        d.days.clear();
        assert_eq!(preview(&d), None);
        assert_eq!(every_hint("60", 15, 720), "min (15 to 720) · every hour");
        assert_eq!(every_hint("abc", 15, 720), "min (15 to 720)");
        assert_eq!(every_hint("0", 15, 720), "min (15 to 720)");
    }
}
