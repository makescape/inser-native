//! US40 · « Règles programmées » : le nouveau contrat, distinct des planifications de l'ancien
//! écran. Le registre appartient au service ; la page le pilote par une [`Console`].
//!
//! - Recette visuelle (`automation`, `INSER_HARNESS=mock`, `INSER_MOCK_SCHEDULE=us40`) : console du
//!   double strict, horloge contrôlée et dossier temporaire neuf ; aucune exécution réelle.
//! - Sinon : aucune console. La page montre la capacité US39 et le refus d'admission, permet de
//!   rédiger et simuler hors ligne (brouillons gardés dans cette fenêtre seulement) et présente le
//!   bilan de migration des anciennes planifications, désactivé.
//!
//! Aucun appel aux anciennes méthodes : la page historique garde seule son transport.

use std::collections::HashSet;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::derive::repo_name;
use inser_agents::settings::schedules::rules::{
    CapabilityLines, PlannedLine, RuleDraft, Tone as LineTone, WEEKDAYS, calendar_text, capability_lines, civil_when, demo_legacy_entries,
    draft_of_rule, history_by_version, limits_text, migration_report, migration_summary, mode_text, new_draft, next_departure,
    next_occurrences, spec_of, state_tag, tick_text, weekday_name, window_capability,
};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, SelectOption, Tone, WithFocus, action_error, add_row, confirm, field, focusable, form_field, group, on_escape,
    pending, row, section, tag,
};
use inser_core::harness::schedule::{self as core, Console, Rule, RuleState, RunMode, Weekday, Zone};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::typography::{self, Typography as _};

use crate::controls::segmented;
use crate::roles;

const HOUR_MS: i64 = 3_600_000;

/// Ce qu'une confirmation attend.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Activate { id: String, revision: u32 },
    Archive { id: String },
}

/// Le formulaire d'une version.
struct RuleForm {
    /// `Some((id, révision vue))` : modification.
    editing: Option<(String, u32)>,
    draft: RuleDraft,
    name: Entity<InputState>,
    id: Entity<InputState>,
    times: Entity<InputState>,
    project: Entity<InputState>,
    prompt: Entity<InputState>,
    per_day: Entity<InputState>,
    failures: Entity<InputState>,
    minutes: Entity<InputState>,
    cost: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl RuleForm {
    /// Le brouillon tel que saisi.
    fn current(&self, cx: &App) -> RuleDraft {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        RuleDraft {
            name: value(&self.name),
            id: value(&self.id),
            times: value(&self.times),
            project: value(&self.project),
            prompt: value(&self.prompt),
            max_runs_per_day: value(&self.per_day),
            failure_threshold: value(&self.failures),
            max_minutes: value(&self.minutes),
            max_cost: value(&self.cost),
            ..self.draft.clone()
        }
    }
}

pub struct RulesPanel {
    store: Entity<AgentsStore>,
    console: Option<Box<dyn Console>>,
    /// La recette visuelle a été demandée.
    demo: bool,
    console_error: Option<String>,
    form: Option<RuleForm>,
    confirming: Option<Pending>,
    /// Fiches dont l'historique ou la simulation est ouvert.
    history: HashSet<String>,
    simulated: HashSet<String>,
    /// Brouillons rédigés hors ligne (sans console) : gardés dans cette fenêtre seulement.
    local: Vec<RuleDraft>,
    message: Option<String>,
    error: Option<String>,
    _observed: Subscription,
}

fn tone_color(tone: LineTone, cx: &App) -> Rgba {
    let t = cx.tokens();
    match tone {
        LineTone::Error => t.diag_error,
        LineTone::Warn => t.diag_warning,
        LineTone::Ok => t.fg_soft,
        LineTone::Muted => t.fg_muted,
    }
}

fn small(text: impl Into<SharedString>, color: Rgba, cx: &App) -> gpui_kit::Div {
    div().text_role(typography::DESCRIPTION, cx).text_color(color).child(text.into())
}

impl RulesPanel {
    pub fn new(store: Entity<AgentsStore>, cx: &mut Context<Self>) -> Self {
        let (console, console_error) = match core::demo_console() {
            Some(Ok(console)) => (Some(console), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        Self::build(store, console, console_error, core::demo_requested(), cx)
    }

    /// Essais : une console fournie (moteur sur hôte de test et dossier temporaire).
    #[cfg(test)]
    fn with_console(store: Entity<AgentsStore>, console: Box<dyn Console>, cx: &mut Context<Self>) -> Self {
        Self::build(store, Some(console), None, true, cx)
    }

    fn build(store: Entity<AgentsStore>, console: Option<Box<dyn Console>>, console_error: Option<String>, demo: bool, cx: &mut Context<Self>) -> Self {
        let observed = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            _observed: observed,
            store,
            console,
            demo,
            console_error,
            form: None,
            confirming: None,
            history: HashSet::new(),
            simulated: HashSet::new(),
            local: Vec::new(),
            message: None,
            error: None,
        }
    }

    /// La recette visuelle est-elle active ? Alors l'ancien transport n'est jamais sollicité.
    pub fn is_demo(&self) -> bool {
        self.demo
    }

    fn now_ms(&self) -> i64 {
        self.console.as_ref().map_or_else(inser_agents::now_ms, |c| c.now_ms())
    }

    fn capability(&self, cx: &App) -> CapabilityLines {
        match &self.console {
            Some(console) => {
                let cap = console.capability();
                capability_lines(&cap, &cap.profile.clone(), true)
            }
            None => {
                let cap = window_capability(self.store.read(cx).service_link.as_ref());
                capability_lines(&cap, &cap.profile.clone(), false)
            }
        }
    }

    fn act(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut dyn Console) -> Result<Rule, String>, done: String) {
        let Some(console) = self.console.as_mut() else {
            self.error = Some(core::no_upstream_guarantee());
            cx.notify();
            return;
        };
        match f(console.as_mut()) {
            Ok(_) => {
                self.error = None;
                self.message = Some(done);
            }
            Err(e) => self.error = Some(e),
        }
        self.confirming = None;
        cx.notify();
    }

    fn open_form(&mut self, rule: Option<&Rule>, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let engine = offered_engines(&s.engines).first().map(|e| e.id.clone()).unwrap_or_else(|| "claude".into());
        let project = s.known_repos(cx).into_iter().next().map(|r| r.path).unwrap_or_default();
        let draft = rule.map_or_else(|| new_draft(&engine, &project), draft_of_rule);
        let input = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let name = input(&draft.name, tr("Nightly check", "Vérification nocturne"), window, cx);
        let id = input(&draft.id, "verif-nocturne", window, cx);
        let times = input(&draft.times, "02:30, 14:00", window, cx);
        let project = input(&draft.project, "/chemin/du/projet", window, cx);
        let prompt = input(&draft.prompt, tr("What should the run do?", "Que doit faire l'exécution ?"), window, cx);
        let per_day = input(&draft.max_runs_per_day, "", window, cx);
        let failures = input(&draft.failure_threshold, "", window, cx);
        let minutes = input(&draft.max_minutes, "", window, cx);
        let cost = input(&draft.max_cost, tr("none", "aucun"), window, cx);
        let notify = |_: &mut Self, _: Entity<InputState>, ev: &InputEvent, cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        };
        let subscriptions = [&name, &id, &times, &project, &prompt, &per_day, &failures, &minutes, &cost]
            .into_iter()
            .map(|input| cx.subscribe(input, notify))
            .collect();
        self.form = Some(RuleForm {
            editing: rule.and_then(|r| Some((r.id.clone(), r.latest()?.revision))),
            draft,
            name,
            id,
            times,
            project,
            prompt,
            per_day,
            failures,
            minutes,
            cost,
            _subscriptions: subscriptions,
        });
        self.error = None;
        cx.notify();
    }

    /// Recette visuelle : avance l'horloge contrôlée du double et montre le bilan des réveils.
    fn advance(&mut self, ms: i64, cx: &mut Context<Self>) {
        if let Some(tick) = self.console.as_mut().and_then(|c| c.advance(ms)) {
            self.message = Some(tick_text(&tick));
        }
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    fn patch(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut RuleDraft)) {
        if let Some(form) = self.form.as_mut() {
            f(&mut form.draft);
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else { return };
        let draft = form.current(cx);
        let spec = match spec_of(&draft) {
            Ok(spec) => spec,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let editing = form.editing.clone();
        if self.console.is_none() {
            // Sans service capable : brouillon gardé dans cette fenêtre, jamais envoyé.
            self.local.retain(|d| d.id != draft.id);
            self.local.push(draft);
            self.message = Some(
                tr(
                    "Draft kept in this window only. The service cannot store or run rules yet.",
                    "Brouillon gardé dans cette fenêtre seulement. Le service ne peut pas encore enregistrer ni lancer de règle.",
                )
                .into(),
            );
            self.form = None;
            cx.notify();
            return;
        }
        let id = draft.id.trim().to_string();
        let done = match &editing {
            Some(_) => tr_format!("{id}: new version saved. Its state is unchanged.", "{id} : nouvelle version enregistrée, état inchangé."),
            None => tr_format!("{id}: draft created. Nothing runs until you enable it.", "{id} : brouillon créé, rien ne part avant ton activation."),
        };
        self.act(cx, move |c| match editing {
            Some((id, revision)) => c.edit(&id, revision, spec),
            None => c.create(&id, spec),
        }, done);
        if self.error.is_none() {
            self.form = None;
        }
    }

    fn capability_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let lines = self.capability(cx);
        let mut rows = vec![
            row().child(div().flex().flex_col().gap(px(2.0)).child(div().text_color(t.fg).child(tr("Host", "Hôte"))).child(small(lines.host, t.fg_muted, cx))).into_any_element(),
            row()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_color(t.fg).child(tr("Admission guarantee", "Garantie d'admission")))
                        .child(small(lines.admission, if lines.block.is_some() { t.diag_warning } else { t.fg_muted }, cx)),
                )
                .into_any_element(),
        ];
        if let Some(block) = lines.block {
            rows.push(
                row()
                    .id("rules-blocked")
                    .role(gpui_kit::Role::Status)
                    .child(small(tr_format!("Nothing will start: {block}", "Rien ne partira : {block}"), t.diag_warning, cx))
                    .into_any_element(),
            );
        }
        rows.push(row().child(small(core::seasonal_rules(), t.fg_muted, cx).min_w_0().flex_1()).into_any_element());
        if self.demo {
            let now = self.now_ms();
            let zone = Zone::parse(inser_agents::settings::schedules::rules::DEFAULT_ZONE).ok();
            let clock = zone.map(|z| civil_when(&z.civil_of(now).format("%Y%m%dT%H%M").to_string())).unwrap_or_default();
            rows.push(
                row()
                    .child(small(tr_format!("Simulated clock (test double): {clock}, Europe/Paris", "Horloge simulée (double de test) : {clock}, Europe/Paris"), t.fg_muted, cx).flex_1())
                    .child(Button::new("rules-advance-hour").tone(Tone::Ghost).label(tr("+1 hour", "+1 heure")).on_click(cx.listener(|this, _, _, cx| this.advance(HOUR_MS, cx))))
                    .child(
                        Button::new("rules-advance-day").tone(Tone::Ghost).label(tr("+1 day", "+1 jour")).on_click(cx.listener(|this, _, _, cx| this.advance(24 * HOUR_MS, cx))),
                    )
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    fn occurrences_view(&self, id: &str, lines: &[PlannedLine], cx: &App) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id(SharedString::from(format!("rule-next-{id}")))
            .mt(px(4.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(small(tr("Next 3 occurrences (offline simulation)", "3 prochaines occurrences (simulation hors ligne)"), t.fg_soft, cx))
            .children(lines.iter().enumerate().map(|(index, l)| {
                let text = match &l.note {
                    Some(note) => format!("{} · {note}", l.when),
                    None => l.when.clone(),
                };
                div()
                    .id(SharedString::from(format!("rule-occurrence-{id}-{index}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(text.clone()))
                    .child(small(text, if l.note.is_some() { t.diag_warning } else { t.fg_muted }, cx))
            }))
            .into_any_element()
    }

    fn rule_view(&self, rule: &Rule, occurrences: &[core::Occurrence], cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(version) = rule.latest().cloned() else { return div().into_any_element() };
        let spec = &version.spec;
        let now = self.now_ms();
        let id = rule.id.clone();
        let (state_tone, state) = state_tag(rule);
        let departure = next_departure(rule, now);
        let applied = match rule.state {
            RuleState::Active { revision, .. } => rule.version(revision).map_or(spec.clone(), |v| v.spec.clone()),
            _ => spec.clone(),
        };
        let limits = self.console.as_ref().map_or(core::ServiceLimits::default(), |c| c.limits()).apply(&applied.limits);
        let archived = matches!(rule.state, RuleState::Archived { .. });
        let active = matches!(rule.state, RuleState::Active { .. });
        let engine = self.store.read(cx).engines.iter().find(|e| e.id == spec.destination.engine).map_or(spec.destination.engine.clone(), |e| e.name.clone());
        let what = format!("{} · {engine} · {}", repo_name(&spec.destination.project), mode_text(spec.destination.mode));
        let show_history = self.history.contains(&id);
        let show_simulation = self.simulated.contains(&id);
        let revision = version.revision;
        let (activate_id, pause_id, archive_id, history_id, simulate_id) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let edit_rule = rule.clone();
        let busy = self.confirming.is_some() || self.form.is_some();
        let mut body = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .child(div().text_color(if active { t.fg } else { t.fg_muted }).child(spec.name.clone()))
                    .child(tag(state, cx).text_color(tone_color(state_tone, cx)))
                    .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(format!("{id} · v{revision}"))),
            )
            .child(small(format!("{} · {}", calendar_text(&spec.calendar), spec.zone), t.fg_soft, cx))
            .child(small(what, t.fg_muted, cx))
            .child(small(tr_format!("“{}”", "« {} »", inser_agents::settings::schedules::short_prompt(&spec.destination.prompt, 90)), t.fg_soft, cx))
            .child(small(limits_text(&limits), t.fg_muted, cx))
            .child(
                div()
                    .id(SharedString::from(format!("rule-departure-{id}")))
                    .mt(px(4.0))
                    .role(gpui_kit::Role::Status)
                    .aria_label(SharedString::from(departure.text.clone()))
                    .child(small(departure.text, tone_color(departure.tone, cx), cx))
                    .children(departure.notes.into_iter().map(|n| small(n, t.fg_faint, cx))),
            );
        if show_simulation {
            body = match next_occurrences(spec, now, 3) {
                Ok(lines) => body.child(self.occurrences_view(&id, &lines, cx)),
                Err(error) => body.child(small(error, t.diag_error, cx)),
            };
        }
        if show_history {
            let history = history_by_version(rule, occurrences);
            body = body.child(div().id(SharedString::from(format!("rule-history-{id}"))).mt(px(6.0)).flex().flex_col().gap(px(4.0)).children(history.into_iter().enumerate().map(|(rev, v)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(small(format!("{} · {}", v.origin, v.calendar), t.fg_soft, cx))
                    .when(v.lines.is_empty(), |d| d.child(small(tr("No occurrence for this version.", "Aucune occurrence pour cette version."), t.fg_faint, cx)))
                    .children(v.lines.into_iter().take(20).enumerate().map(|(i, l)| {
                        let text = format!("{} · {}", l.when, l.text);
                        div()
                            .id(SharedString::from(format!("rule-log-{id}-{rev}-{i}")))
                            .role(gpui_kit::Role::Label)
                            .aria_label(SharedString::from(text.clone()))
                            .child(small(text, tone_color(l.tone, cx), cx))
                    }))
            })));
        }
        let actions = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                Button::new(SharedString::from(format!("rule-test-{id}")))
                    .tone(Tone::Ghost)
                    .label(if show_simulation { tr("Hide test", "Masquer l'essai") } else { tr("Test", "Tester") })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.simulated.remove(&simulate_id) {
                            this.simulated.insert(simulate_id.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(!archived && !active, |d| {
                d.child(Button::new(SharedString::from(format!("rule-enable-{id}"))).tone(Tone::Raised).label(tr("Enable…", "Activer…")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.confirming = Some(Pending::Activate { id: activate_id.clone(), revision });
                        cx.notify();
                    }),
                ))
            })
            .when(active, |d| {
                d.child(Button::new(SharedString::from(format!("rule-pause-{id}"))).tone(Tone::Default).label(tr("Pause", "Suspendre")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let id = pause_id.clone();
                        let done = tr_format!("{id} paused.", "{id} suspendue.");
                        this.act(cx, move |c| c.pause(&id), done);
                    }),
                ))
            })
            .when(!archived, |d| {
                d.child(Button::new(SharedString::from(format!("rule-edit-{id}"))).tone(Tone::Ghost).label(tr("Edit", "Modifier")).disabled(busy).on_click(
                    cx.listener(move |this, _, window, cx| this.open_form(Some(&edit_rule), window, cx)),
                ))
                .child(Button::new(SharedString::from(format!("rule-archive-{id}"))).tone(Tone::Ghost).label(tr("Archive…", "Archiver…")).disabled(busy).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.confirming = Some(Pending::Archive { id: archive_id.clone() });
                        cx.notify();
                    }),
                ))
            })
            .child(
                Button::new(SharedString::from(format!("rule-history-toggle-{id}")))
                    .tone(Tone::Ghost)
                    .label(if show_history { tr("Hide history", "Masquer l'historique") } else { tr("History", "Historique") })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.history.remove(&history_id) {
                            this.history.insert(history_id.clone());
                        }
                        cx.notify();
                    })),
            );
        let confirmation = self.confirming.clone().filter(|p| match p {
            Pending::Activate { id: p, .. } | Pending::Archive { id: p } => *p == id,
        });
        let cancel = cx.entity().downgrade();
        div()
            .child(div().px(px(14.0)).py(px(12.0)).flex().flex_col().gap(px(8.0)).child(body).child(actions))
            .when_some(confirmation, |d, pending| {
                let (message, action) = match &pending {
                    Pending::Activate { revision, .. } => (
                        tr_format!(
                            "Enable version {revision} of {id}? Only slots after now run; missed ones are never caught up. {}",
                            "Activer la version {revision} de {id} ? Seuls les créneaux à venir partent ; les manqués ne sont jamais rattrapés. {}",
                            core::seasonal_rules()
                        ),
                        tr("Enable", "Activer"),
                    ),
                    Pending::Archive { .. } => (
                        tr_format!(
                            "Archive {id}? It will never run again. Its versions and history are kept.",
                            "Archiver {id} ? Elle ne partira plus jamais. Ses versions et son historique sont gardés."
                        ),
                        tr("Archive", "Archiver"),
                    ),
                };
                d.child(confirm(
                    &format!("rule-{id}"),
                    message,
                    action,
                    false,
                    None,
                    move |_, cx| {
                        cancel
                            .update(cx, |this, cx| {
                                this.confirming = None;
                                cx.notify();
                            })
                            .ok();
                    },
                    cx.listener(move |this, _, _, cx| match pending.clone() {
                        Pending::Activate { id, revision } => {
                            let done = tr_format!("{id} enabled from now on.", "{id} activée à partir de maintenant.");
                            this.act(cx, move |c| c.activate(&id, revision), done);
                        }
                        Pending::Archive { id } => {
                            let done = tr_format!("{id} archived. History kept.", "{id} archivée, historique gardé.");
                            this.act(cx, move |c| c.archive(&id), done);
                        }
                    }),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn form_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(f) = self.form.as_ref() else { return div().into_any_element() };
        let d = f.current(cx);
        let is_new = f.editing.is_none();
        let preview = spec_of(&d).and_then(|spec| next_occurrences(&spec, self.now_ms(), 3));
        let input = |e: &Entity<InputState>, cx: &App| field(e, window, cx);
        let zones: Vec<SelectOption> = Zone::supported().map(|z| SelectOption::new(z, z)).collect();
        let this = cx.entity().downgrade();
        let zone = FieldSelect::new("rule-form-zone", zones, Some(d.zone.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.patch(cx, |d| d.zone = value)).ok();
        })
        .width(px(220.0));
        let offered: Vec<SelectOption> = offered_engines(&self.store.read(cx).engines).iter().map(|e| SelectOption::new(e.id.clone(), e.name.clone())).collect();
        let mut engines = offered;
        if !engines.iter().any(|o| o.value.as_ref() == d.engine) {
            engines.insert(0, SelectOption::new(d.engine.clone(), d.engine.clone()));
        }
        let this = cx.entity().downgrade();
        let engine = FieldSelect::new("rule-form-engine", engines, Some(d.engine.clone().into()), move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| this.patch(cx, |d| d.engine = value)).ok();
        })
        .width(px(220.0));
        let this = cx.entity().downgrade();
        let mode = segmented(
            "rule-form-mode",
            &d.mode,
            vec![(RunMode::Plan, tr("Plan", "Plan").into()), (RunMode::Auto, "Auto".into())],
            move |mode, _, cx| {
                this.update(cx, |this, cx| this.patch(cx, |d| d.mode = mode)).ok();
            },
            cx,
        );
        let days = div().flex().items_center().gap(px(4.0)).children(WEEKDAYS.into_iter().map(|day: Weekday| {
            let on = d.days.contains(&day);
            let click = cx.listener(move |this, _, _, cx| {
                this.patch(cx, |d| {
                    if d.days.contains(&day) {
                        d.days.retain(|x| *x != day);
                    } else {
                        d.days.push(day);
                        d.days.sort();
                    }
                })
            });
            let day_id = SharedString::from(format!("rule-day-{day:?}"));
            WithFocus::new(day_id.clone(), move |focus, _, cx| {
                focusable(div().id(day_id), &focus, true, cx)
                    .role(gpui_kit::Role::Button)
                    .aria_label(weekday_name(day))
                    .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .control(Control::LG, (26.0, 6.0), cx)
                    .px(px(6.0))
                    .items_center()
                    .justify_center()
                    .text_role(typography::BUTTON_SM, cx)
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!on, |d| d.bg(t.fills().field).text_color(t.fg_faint))
                    .on_click(click)
                    .child(weekday_name(day).chars().take(3).collect::<String>())
                    .into_any_element()
            })
        }));
        let preview_view = match &preview {
            Ok(lines) => self.occurrences_view("form", lines, cx),
            Err(e) => small(e.clone(), t.diag_warning, cx).id("rule-form-invalid").role(gpui_kit::Role::Alert).into_any_element(),
        };
        let hint = |text: &str| small(text.to_string(), t.fg_faint, cx).into_any_element();
        let esc = cx.entity().downgrade();
        div()
            .id("rule-form")
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| this.close_form(cx)).ok();
            }))
            .child(form_field(tr("Name", "Nom"), None, false, input(&f.name, cx).w_full(), cx))
            .child(form_field(
                tr("ID", "Identifiant"),
                Some(hint(if is_new {
                    tr("a–z, 0–9 and hyphens, a letter first. It never changes.", "a-z, 0-9 et -, une lettre d'abord. Il ne change jamais.")
                } else {
                    tr("Fixed. Editing creates a new version and keeps the state.", "Fixe. Modifier crée une nouvelle version et garde l'état.")
                })),
                false,
                if is_new { input(&f.id, cx).w_full().into_any_element() } else { div().text_role(roles::MONO, cx).text_color(t.fg_muted).child(d.id.clone()).into_any_element() },
                cx,
            ))
            .child(form_field(
                tr("Calendar", "Calendrier"),
                Some(hint(tr("HH:MM, 24-hour, in the chosen time zone. No day selected: every day.", "HH:MM sur 24 heures, dans le fuseau choisi. Aucun jour coché : tous les jours."))),
                false,
                div().flex().flex_col().gap(px(6.0)).child(div().flex().flex_wrap().gap(px(8.0)).child(input(&f.times, cx).w(px(200.0))).child(zone)).child(days),
                cx,
            ))
            .child(form_field(tr("Project", "Projet"), Some(hint(tr("Absolute folder path.", "Chemin absolu du dossier."))), false, input(&f.project, cx).w_full(), cx))
            .child(form_field(tr("Prompt", "Consigne"), None, false, input(&f.prompt, cx).w_full(), cx))
            .child(form_field(tr("Engine and rights", "Moteur et droits"), Some(hint(mode_text(d.mode))), false, div().flex().flex_wrap().gap(px(8.0)).child(engine).child(mode), cx))
            .child(form_field(
                tr("Limits", "Bornes"),
                Some(hint(tr(
                    "Runs per day · failures before pause (3 by default, stricter service limits apply) · minutes per run · cost cap in dollars.",
                    "Exécutions par jour · échecs avant suspension (3 par défaut, les bornes plus strictes du service s'appliquent) · minutes par exécution · plafond de coût en dollars.",
                ))),
                false,
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(input(&f.per_day, cx).w(px(64.0)))
                    .child(input(&f.failures, cx).w(px(64.0)))
                    .child(input(&f.minutes, cx).w(px(64.0)))
                    .child(input(&f.cost, cx).w(px(96.0))),
                cx,
            ))
            .child(preview_view)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(Button::new("rule-form-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| this.close_form(cx))))
                    .child(
                        Button::new("rule-form-save")
                            .tone(Tone::Raised)
                            .label(if is_new { tr("Save as draft", "Enregistrer en brouillon") } else { tr("Save new version", "Enregistrer la version") })
                            .disabled(preview.is_err())
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }

    fn migration_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let legacy = if self.demo {
            demo_legacy_entries()
        } else {
            self.store.read(cx).schedules.view.as_ref().map(|v| v.schedules.iter().map(|s| s.entry.clone()).collect())?
        };
        let taken: Vec<String> = self.console.as_ref().map(|c| c.snapshot().rules.into_iter().map(|r| r.id).collect()).unwrap_or_default();
        let report = migration_report(&legacy, inser_agents::settings::schedules::rules::DEFAULT_ZONE, &taken);
        let mut rows = vec![pending(migration_summary(&report), cx)];
        for line in report {
            let ok = line.spec.is_ok();
            let id = line.proposed_id.clone();
            let can = ok && self.console.is_some() && !taken.contains(&id);
            let (spec, legacy_id) = (line.spec.clone(), line.legacy_id.clone());
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg_muted).child(format!("{} → {}", line.legacy_id, line.proposed_id)))
                            .child(small(match &line.spec {
                                Ok(s) => tr_format!("Disabled · {}", "Désactivée · {}", calendar_text(&s.calendar)),
                                Err(e) => e.clone(),
                            }, if ok { t.fg_faint } else { t.diag_warning }, cx))
                            .children(line.notes.into_iter().map(|n| small(n, t.fg_faint, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rule-migrate-{id}")))
                            .tone(Tone::Ghost)
                            .label(tr("Take over paused", "Reprendre suspendue"))
                            .disabled(!can)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Ok(spec) = spec.clone() else { return };
                                let (id, legacy_id) = (id.clone(), legacy_id.clone());
                                let done = tr_format!("{id} taken over, paused. Review it before enabling.", "{id} reprise, suspendue. Relis-la avant de l'activer.");
                                this.act(cx, move |c| c.migrate(&id, spec, &legacy_id), done);
                            })),
                    )
                    .into_any_element(),
            );
        }
        Some(group(rows, cx).into_any_element())
    }
}

impl Render for RulesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let snapshot = self.console.as_ref().map(|c| c.snapshot());
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(e) = &self.console_error {
            rows.push(small(tr_format!("Test double unavailable: {e}", "Double de test indisponible : {e}"), t.diag_error, cx).into_any_element());
        }
        match &snapshot {
            Some(snap) => {
                if !snap.unreadable.is_empty() {
                    rows.push(small(tr_format!("Unreadable entries left as is: {}", "Entrées illisibles laissées en l'état : {}", snap.unreadable.join(" · ")), t.diag_warning, cx).into_any_element());
                }
                if snap.rules.is_empty() {
                    rows.push(pending(tr("No scheduled rule yet.", "Aucune règle programmée."), cx));
                }
                for rule in &snap.rules {
                    if self.form.as_ref().and_then(|f| f.editing.as_ref()).is_some_and(|(id, _)| *id == rule.id) {
                        rows.push(self.form_view(window, cx));
                    } else {
                        rows.push(self.rule_view(rule, &snap.occurrences, cx));
                    }
                }
            }
            None => {
                rows.push(pending(
                    tr(
                        "Rules can be drafted and tested here. They are kept in this window until the service can store and run them.",
                        "Les règles se rédigent et se testent ici. Elles restent dans cette fenêtre tant que le service ne peut pas les enregistrer ni les lancer.",
                    ),
                    cx,
                ));
                for d in &self.local {
                    let line = match spec_of(d).and_then(|s| next_occurrences(&s, self.now_ms(), 3)) {
                        Ok(lines) => lines.iter().map(|l| l.when.clone()).collect::<Vec<_>>().join(" · "),
                        Err(e) => e,
                    };
                    rows.push(
                        row()
                            .child(div().min_w_0().flex_1().child(div().text_color(t.fg_muted).child(format!("{} · {}", d.name, d.id))).child(small(tr_format!("Local draft, not sent · next: {line}", "Brouillon local, non envoyé · prochaines : {line}"), t.fg_faint, cx)))
                            .into_any_element(),
                    );
                }
            }
        }
        if self.form.as_ref().is_some_and(|f| f.editing.is_none()) {
            rows.push(self.form_view(window, cx));
        } else {
            rows.push(add_row("rules-add", tr("New rule", "Nouvelle règle"), self.form.is_some() || self.confirming.is_some(), cx.listener(|this, _, window, cx| this.open_form(None, window, cx)), cx));
        }
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| {
            this.error = None;
            cx.notify();
        });
        let capability = self.capability_view(cx);
        let migration = self.migration_view(cx);
        div()
            .id("agents-rules")
            .child(section(
                "agents-rules-capability",
                tr("Background service", "Service en arrière-plan"),
                Some(div().child(if self.demo { tr("test double", "double de test") } else { tr("service", "service") }).into_any_element()),
                true,
                capability,
                cx,
            ))
            .children(action_error("agents-rules-error", self.error.as_deref(), dismiss, cx))
            .when_some(self.message.clone(), |d, m| d.child(div().id("agents-rules-message").role(gpui_kit::Role::Status).mt(px(8.0)).child(small(m, t.fg_muted, cx))))
            .child(section("agents-rules-list", tr("Rules", "Règles"), None, false, group(rows, cx), cx))
            .when_some(migration, |d, m| {
                d.child(section("agents-rules-migration", tr("Old schedules · migration disabled", "Anciennes planifications · migration désactivée"), None, false, m, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sans recette visuelle demandée, aucune console : la page ne pilote aucun registre.
    #[gpui_kit::test]
    fn sans_recette_aucune_console_ni_ancien_appel(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let panel = cx.new(|cx| RulesPanel::new(store.clone(), cx));
        panel.update(cx, |p, cx| {
            assert!(!p.is_demo());
            assert!(p.console.is_none());
            let lines = p.capability(cx);
            assert!(lines.block.is_some(), "refus affiché sans service capable");
            assert_eq!(lines.host, "Background service: bound to the window.");
        });
        assert!(store.read_with(cx, |s, _| s.schedules.view.is_none()), "aucune lecture de l'ancien transport");
    }

    /// Rédaction hors ligne : brouillon local, simulation, refus d'activation expliqué.
    #[gpui_kit::test]
    fn redaction_hors_ligne_et_refus(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::new(store.clone(), cx));
        panel.update_in(cx, |p, window, cx| {
            p.open_form(None, window, cx);
            let f = p.form.as_ref().unwrap();
            for (input, value) in [(&f.name, "Nuit"), (&f.id, "nuit"), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, "Relis les tests.")] {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
            p.submit(cx);
            assert!(p.form.is_none());
            assert_eq!(p.local.len(), 1);
            assert!(p.message.as_deref().is_some_and(|m| m.contains("this window only")));
            p.act(cx, |c| c.activate("nuit", 1), String::new());
            assert!(p.error.as_deref().is_some_and(|e| e.contains("no idempotent admission")));
        });
    }

    #[derive(Clone)]
    struct TestClock(std::rc::Rc<std::cell::Cell<i64>>);

    impl core::Clock for TestClock {
        fn now_ms(&self) -> i64 {
            self.0.get()
        }
    }

    /// Hôte de test strict : admet chaque clé une fois.
    struct TestHost(std::path::PathBuf, Vec<String>);

    impl core::Host for TestHost {
        fn capability(&self) -> core::HostCapability {
            core::HostCapability {
                profile: self.0.clone(),
                mode: inser_core::harness::service::Mode::Persistent,
                generation: Some(1),
                writer: true,
                admission: core::Admission::Guaranteed,
            }
        }
        fn admit(&mut self, request: &core::AdmissionRequest) -> Result<String, core::AdmitError> {
            assert!(!self.1.contains(&request.key), "seconde admission du même créneau");
            self.1.push(request.key.clone());
            Ok(format!("reçu-{}", self.1.len()))
        }
        fn lookup(&mut self, key: &str) -> core::Lookup {
            if self.1.iter().any(|k| k == key) { core::Lookup::Admitted("reçu".into()) } else { core::Lookup::Absent }
        }
    }

    /// Parcours rendu : rédiger, tester, activer après confirmation, suspendre, modifier (la pause
    /// reste), archiver, reprendre une ancienne planification suspendue ; FR et EN.
    #[gpui_kit::test]
    fn parcours_rendu_sur_console_de_test(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let tmp = tempfile::tempdir().unwrap();
        let profile = std::path::absolute(tmp.path().join("profil-fictif")).unwrap();
        let dir = tmp.path().join("profil-fictif.service").join("schedules");
        // Vendredi 26 mars 2027, 12:00 à Paris : l'omission du dimanche est parmi les prochaines.
        let clock = TestClock(std::rc::Rc::new(std::cell::Cell::new(1_806_058_800_000)));
        let scheduler = core::Scheduler::open(&dir, &profile, TestHost(profile.clone(), Vec::new()), clock.clone(), core::ServiceLimits::default()).unwrap();
        let (panel, cx) = cx.add_window_view(|_, cx| RulesPanel::with_console(store.clone(), Box::new(scheduler), cx));
        panel.update_in(cx, |p, window, cx| {
            assert!(p.capability(cx).block.is_none());
            p.open_form(None, window, cx);
            let f = p.form.as_ref().unwrap();
            for (input, value) in [(&f.name, "Nuit"), (&f.id, "nuit"), (&f.times, "02:30"), (&f.project, "/tmp/projet-fictif"), (&f.prompt, "Relis les tests.")] {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
            p.submit(cx);
            assert!(p.error.is_none(), "{:?}", p.error);
            p.simulated.insert("nuit".into());
            p.history.insert("nuit".into());
            p.confirming = Some(Pending::Activate { id: "nuit".into(), revision: 1 });
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, window, cx| {
            let rule = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            assert_eq!(rule.state, RuleState::Draft);
            let lines = next_occurrences(&rule.latest().unwrap().spec, p.now_ms(), 3).unwrap();
            assert!(lines[1].note.as_deref().is_some_and(|n| n.contains("spring change")), "{lines:?}");
            p.act(cx, |c| c.activate("nuit", 1), "ok".into());
            p.act(cx, |c| c.pause("nuit"), "ok".into());
            let paused = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            p.open_form(Some(&paused), window, cx);
            let f = p.form.as_ref().unwrap();
            f.times.update(cx, |s, cx| s.set_value("04:00".to_string(), window, cx));
            p.submit(cx);
            let edited = p.console.as_ref().unwrap().snapshot().rules.remove(0);
            assert_eq!(edited.versions.len(), 2);
            assert!(matches!(edited.state, RuleState::Paused { .. }), "l'édition ne lève pas la pause");
            assert!(p.message.as_deref().is_some_and(|m| m.contains("state is unchanged")));
            p.confirming = Some(Pending::Archive { id: "nuit".into() });
            cx.notify();
        });
        cx.run_until_parked();
        panel.update_in(cx, |p, _, cx| {
            p.act(cx, |c| c.archive("nuit"), "ok".into());
            let legacy = migration_report(&demo_legacy_entries(), "Europe/Paris", &[]);
            let spec = legacy[0].spec.clone().unwrap();
            p.act(cx, move |c| c.migrate("changelog-soir", spec, "changelog-soir"), "ok".into());
            let snap = p.console.as_ref().unwrap().snapshot();
            assert!(matches!(snap.rules[0].state, RuleState::Paused { reason: core::PauseReason::Migrated, .. }));
            assert!(matches!(snap.rules[1].state, RuleState::Archived { .. }));
            assert!(legacy[1].spec.is_err(), "le mode yolo n'est pas repris");
            cx.notify();
        });
        cx.run_until_parked();
        // Rendu en français : aucune panique, textes traduits.
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            panel.update(cx, |p, cx| {
                assert_eq!(p.capability(cx).admission, "Admission idempotente : fournie par le double de test seulement. Aucune exécution réelle ne part.");
                cx.notify();
            });
        });
        cx.run_until_parked();
        drop(tmp);
    }
}
