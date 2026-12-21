//! US41 · « Déclencheurs d'événements » : panneau de simulation, pour la recette visuelle
//! seulement (`--features automation`, `INSER_HARNESS=mock`, `INSER_MOCK_SCHEDULE=us41`). Il
//! pilote la console du double déterministe (dossier temporaire neuf, horloge contrôlée) : sources
//! et garanties, règles (brouillon ou exécution bornée autorisée), choix d'une livraison
//! synthétique, aperçu expurgé et verdict sans écriture, livraison au double, coupure après
//! enregistrement puis reprise, révocation, journal des décisions.
//!
//! Hors de cette combinaison, la page ne crée pas le panneau. Aucun appel aux anciennes méthodes,
//! aucune connexion, aucun webhook réel, aucune publication vers une source.
//!
//! FR-041 : une action discrète (« Nouvelle règle événementielle », « Modifier ») ouvre l'éditeur
//! d'une version (événements, filtre, champs admis, destination, étapes, bornes). Au repos, les
//! règles restent lisibles ; fermer l'éditeur n'a aucun effet. L'enregistrement passe par le port
//! typé de la console (`create`, `edit` avec la version vue) et laisse la règle en brouillon ;
//! l'exécution bornée reste une autorisation distincte.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::settings::schedules::rules::{capability_lines, mode_text};
use inser_agents::settings::schedules::triggers::{
    FieldLine, Tone as LineTone, TriggerDraft, ack_text, allowed_events_text, allowed_fields_text, draft_of_trigger, examination_lines,
    field_preview, filter_text, history, new_trigger_draft, pause_text, recovery_text, revocation_text, sample_label, save_note,
    saved_text, source_line, state_tag, trigger_spec_of, when_text,
};
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, SelectOption, Tone, action_error, add_row, confirm, field, form_field, group, on_escape, pending, row, section, tag,
};
use inser_core::harness::schedule::RunMode;
use inser_core::harness::triggers::{self as core, Console, Examination, Sample, TriggerRule, TriggerState};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use crate::controls::segmented;
use crate::roles;

/// Lignes du journal des décisions montrées.
const HISTORY_LINES: usize = 12;

/// Ce qu'une confirmation attend.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    AllowRuns { id: String, revision: u32 },
    Revoke { source: String },
}

/// La simulation affichée : la livraison choisie, son examen sans écriture.
struct Preview {
    sample: Sample,
    exam: Examination,
}

/// L'éditeur d'une version de règle. Rien n'est envoyé avant « Enregistrer ».
struct TriggerForm {
    /// `Some((id, révision vue))` : modification.
    editing: Option<(String, u32)>,
    /// Source et mode (hors champs texte).
    draft: TriggerDraft,
    name: Entity<InputState>,
    id: Entity<InputState>,
    events: Entity<InputState>,
    filter: Entity<InputState>,
    fields: Entity<InputState>,
    project: Entity<InputState>,
    prompt: Entity<InputState>,
    follow_up_1: Entity<InputState>,
    follow_up_2: Entity<InputState>,
    engine: Entity<InputState>,
    per_day: Entity<InputState>,
    minutes: Entity<InputState>,
    failures: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl TriggerForm {
    /// Le brouillon tel que saisi.
    fn current(&self, cx: &App) -> TriggerDraft {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        TriggerDraft {
            name: value(&self.name),
            id: value(&self.id),
            events: value(&self.events),
            filter: value(&self.filter),
            fields: value(&self.fields),
            project: value(&self.project),
            prompt: value(&self.prompt),
            follow_ups: [value(&self.follow_up_1), value(&self.follow_up_2)],
            engine: value(&self.engine),
            max_runs_per_day: value(&self.per_day),
            max_minutes: value(&self.minutes),
            failure_threshold: value(&self.failures),
            ..self.draft.clone()
        }
    }
}

pub struct TriggersPanel {
    console: Option<Box<dyn Console>>,
    console_error: Option<String>,
    sample: Sample,
    /// Numéro des événements frais (coupure) : chacun est un événement distinct.
    serial: u32,
    preview: Option<Preview>,
    confirming: Option<Pending>,
    message: Option<String>,
    simulation_feedback: bool,
    error: Option<String>,
    form: Option<TriggerForm>,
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

impl TriggersPanel {
    /// La console du double si la recette est demandée ; sinon aucune.
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let (console, console_error) = match core::demo_console() {
            Some(Ok(console)) => (Some(console), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        Self::build(console, console_error)
    }

    /// Essais : une console fournie (répartiteur sur doubles et dossier temporaire).
    #[cfg(test)]
    fn with_console(console: Box<dyn Console>) -> Self {
        Self::build(Some(console), None)
    }

    fn build(console: Option<Box<dyn Console>>, console_error: Option<String>) -> Self {
        Self {
            console,
            console_error,
            sample: Sample::GithubCiFailure,
            serial: 100,
            preview: None,
            confirming: None,
            message: None,
            simulation_feedback: false,
            error: None,
            form: None,
        }
    }

    /// Ouvre l'éditeur : une nouvelle règle sur la première source reliée, ou la dernière version
    /// de `rule`. N'écrit rien.
    fn open_form(&mut self, rule: Option<&TriggerRule>, window: &mut Window, cx: &mut Context<Self>) {
        let draft = match self.console.as_ref() {
            None => Err(core::no_upstream_connector()),
            Some(console) => match rule {
                Some(rule) => Ok(draft_of_trigger(rule)),
                None => {
                    let snap = console.snapshot();
                    let destination = snap.rules.iter().find_map(|r| r.latest()).map(|v| v.spec.destination.clone());
                    let (project, engine) = destination.map_or((String::new(), "claude".to_string()), |d| (d.project, d.engine));
                    snap.sources
                        .iter()
                        .find(|s| !s.revoked())
                        .map(|s| new_trigger_draft(s, &project, &engine))
                        .ok_or_else(|| tr("Link a source before creating a rule.", "Relie une source avant de créer une règle.").to_string())
                }
            },
        };
        let draft = match draft {
            Ok(draft) => draft,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let input = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(placeholder);
                s.set_value(value, window, cx);
                s
            })
        };
        let name = input(&draft.name, tr("CI failures on main", "Échecs de CI sur main"), window, cx);
        let id = input(&draft.id, "ci-main", window, cx);
        let events = input(&draft.events, "workflow_run.completed", window, cx);
        let filter = input(&draft.filter, "conclusion=failure; branch=release/*", window, cx);
        let fields = input(&draft.fields, "repository, workflow, branch", window, cx);
        let project = input(&draft.project, "/chemin/du/projet", window, cx);
        let prompt = input(&draft.prompt, tr("Analyse {workflow} on {branch}.", "Analyse {workflow} sur {branch}."), window, cx);
        let follow_up_1 = input(&draft.follow_ups[0], tr("optional", "facultative"), window, cx);
        let follow_up_2 = input(&draft.follow_ups[1], tr("optional", "facultative"), window, cx);
        let engine = input(&draft.engine, "claude", window, cx);
        let per_day = input(&draft.max_runs_per_day, "", window, cx);
        let minutes = input(&draft.max_minutes, "", window, cx);
        let failures = input(&draft.failure_threshold, "", window, cx);
        let notify = |_: &mut Self, _: Entity<InputState>, ev: &InputEvent, cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        };
        let subscriptions = [&name, &id, &events, &filter, &fields, &project, &prompt, &follow_up_1, &follow_up_2, &engine, &per_day, &minutes, &failures]
            .into_iter()
            .map(|input| cx.subscribe(input, notify))
            .collect();
        window.focus(&name.focus_handle(cx), cx);
        self.form = Some(TriggerForm {
            editing: rule.and_then(|r| Some((r.id.clone(), r.latest()?.revision))),
            draft,
            name,
            id,
            events,
            filter,
            fields,
            project,
            prompt,
            follow_up_1,
            follow_up_2,
            engine,
            per_day,
            minutes,
            failures,
            _subscriptions: subscriptions,
        });
        self.message = None;
        self.error = None;
        cx.notify();
    }

    /// Ferme l'éditeur sans rien envoyer.
    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    /// Nouvelle règle : une autre source (les événements reprennent le premier prévu).
    fn set_source(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.console.as_ref().and_then(|c| c.snapshot().sources.into_iter().find(|s| s.id == source)) else { return };
        let Some(form) = self.form.as_mut().filter(|f| f.editing.is_none()) else { return };
        form.draft.source = found.id.clone();
        let first = found.connector.events().first().map(|e| (*e).to_string()).unwrap_or_default();
        form.events.update(cx, |s, cx| s.set_value(first, window, cx));
        cx.notify();
    }

    fn set_mode(&mut self, mode: RunMode, cx: &mut Context<Self>) {
        if let Some(form) = self.form.as_mut() {
            form.draft.mode = mode;
        }
        cx.notify();
    }

    /// Enregistre la version saisie par le port typé de la console. Un refus garde l'éditeur
    /// ouvert et n'écrit rien ; la règle reste en brouillon, jamais activée ici.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else { return };
        let (draft, editing) = (form.current(cx), form.editing.clone());
        let result = match self.console.as_mut() {
            None => Err(core::no_upstream_connector()),
            Some(console) => console
                .snapshot()
                .sources
                .into_iter()
                .find(|s| s.id == draft.source)
                .ok_or_else(|| tr_format!("No source named {}.", "Aucune source nommée {}.", draft.source))
                .and_then(|source| trigger_spec_of(&draft, &source))
                .and_then(|spec| match &editing {
                    Some((id, revision)) => console.edit(id, *revision, spec).map(|r| saved_text(&r, false)),
                    None => console.create(draft.id.trim(), spec).map(|r| saved_text(&r, true)),
                }),
        };
        match result {
            Ok(message) => {
                self.form = None;
                self.error = None;
                self.message = Some(message);
            }
            Err(e) => {
                self.message = None;
                self.error = Some(e);
            }
        }
        self.preview = None;
        self.simulation_feedback = false;
        cx.notify();
    }

    fn done(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.preview = None;
        self.message = None;
        self.simulation_feedback = false;
        match result {
            Ok(message) => {
                self.message = Some(message);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.confirming = None;
        cx.notify();
    }

    fn console_mut(&mut self) -> Result<&mut Box<dyn Console>, String> {
        self.console.as_mut().ok_or_else(core::no_upstream_connector)
    }

    fn choose(&mut self, sample: Sample, cx: &mut Context<Self>) {
        self.sample = sample;
        self.message = None;
        self.error = None;
        self.preview = None;
        cx.notify();
    }

    /// Ce que le service ferait de la livraison choisie, sans rien écrire.
    fn simulate(&mut self, cx: &mut Context<Self>) {
        let sample = self.sample;
        let result = self.console_mut().and_then(|c| {
            let raw = c.sample(sample, 0).ok_or_else(core::no_upstream_connector)?;
            Ok(c.examine(&raw))
        });
        self.message = None;
        self.preview = None;
        match result {
            Ok(exam) => {
                self.preview = Some(Preview { sample, exam });
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// Livre au double la copie canonique de l'échantillon (ses répétitions sont identifiées).
    fn deliver(&mut self, cx: &mut Context<Self>) {
        let sample = self.sample;
        let result = self.console_mut().and_then(|c| {
            let raw = c.sample(sample, 0).ok_or_else(core::no_upstream_connector)?;
            c.receive(raw).map(|ack| ack_text(&ack))
        });
        self.preview = None;
        self.done(result, cx);
        self.simulation_feedback = true;
    }

    /// Un événement frais, coupé juste après son enregistrement, puis le service relancé.
    fn interrupt(&mut self, cx: &mut Context<Self>) {
        let (sample, serial) = (self.sample, self.serial);
        self.serial += 1;
        let result = self.console_mut().and_then(|c| {
            let raw = c.sample(sample, serial).ok_or_else(core::no_upstream_connector)?;
            match c.interrupt_and_restart(raw) {
                Some(r) => r.map(|recovery| recovery_text(&recovery)),
                None => Err(tr("Only the test double can simulate a restart.", "Seul le double de test peut simuler un redémarrage.").into()),
            }
        });
        self.preview = None;
        self.done(result, cx);
        self.simulation_feedback = true;
    }

    fn capability_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(console) = self.console.as_ref() else {
            return group([pending(core::no_upstream_connector(), cx)], cx).into_any_element();
        };
        let cap = console.capability();
        let lines = capability_lines(&cap, &cap.profile.clone(), true);
        let mut rows = vec![
            row().child(small(lines.host, t.fg_muted, cx)).into_any_element(),
            row().child(small(lines.admission, t.fg_muted, cx)).into_any_element(),
            row()
                .child(small(
                    tr_format!("Simulated clock (test double): {}, Europe/Paris", "Horloge simulée (double de test) : {}, Europe/Paris", when_text(console.now_ms())),
                    t.fg_faint,
                    cx,
                ))
                .into_any_element(),
        ];
        let busy = self.confirming.is_some();
        for source in console.snapshot().sources {
            let (tone, line) = source_line(&source, &console.guarantees(&source));
            let id = source.id.clone();
            rows.push(
                row()
                    .id(SharedString::from(format!("trigger-source-{id}")))
                    .child(div().min_w_0().flex_1().child(small(line, tone_color(tone, cx), cx)))
                    .child(
                        Button::new(SharedString::from(format!("trigger-revoke-{id}")))
                            .tone(Tone::Ghost)
                            .label(tr("Revoke…", "Révoquer…"))
                            .name(tr_format!("Revoke… {id}", "Révoquer… {id}"))
                            .disabled(busy || source.revoked())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirming = Some(Pending::Revoke { source: id.clone() });
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    fn rules_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(console) = self.console.as_ref() else { return div().into_any_element() };
        let busy = self.confirming.is_some();
        let editing = self.form.as_ref().and_then(|f| f.editing.as_ref()).map(|(id, _)| id.clone());
        let mut rows = Vec::new();
        for rule in console.snapshot().rules {
            let edit_rule = rule.clone();
            let archived = matches!(rule.state, TriggerState::Archived { .. });
            let Some(version) = rule.latest().cloned() else { continue };
            let spec = &version.spec;
            let (tone, state) = state_tag(&rule);
            let (id, revision) = (rule.id.clone(), version.revision);
            let running = matches!(rule.state, TriggerState::Runs { .. });
            let (allow_id, drafts_id) = (id.clone(), id.clone());
            let mut body = div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(8.0))
                        .child(div().text_color(t.fg).child(spec.name.clone()))
                        .child(tag(state, cx).text_color(tone_color(tone, cx)))
                        .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(format!("{id} · v{revision} · {}", spec.source))),
                )
                .child(small(format!("{} · {}", spec.events.join(", "), filter_text(&spec.filter)), t.fg_soft, cx))
                .child(small(tr_format!("Allowed fields: {}", "Champs admis : {}", spec.fields.join(", ")), t.fg_muted, cx))
                .child(small(
                    tr_format!("{} dependent step(s), each after the previous receipt", "{} étape(s) dépendante(s), chacune après le reçu précédent", spec.follow_ups.len()),
                    t.fg_faint,
                    cx,
                ));
            if let TriggerState::Paused { reason, .. } = rule.state {
                body = body.child(small(pause_text(reason), t.diag_warning, cx));
            }
            let actions = div()
                .flex()
                .flex_none()
                .gap(px(6.0))
                .when(!running, |d| {
                    d.child(
                        Button::new(SharedString::from(format!("trigger-runs-{id}")))
                            .tone(Tone::Raised)
                            .label(tr("Allow bounded runs…", "Autoriser l'exécution…"))
                            .name(tr_format!("Allow bounded runs… {id}", "Autoriser l'exécution… {id}"))
                            .disabled(busy || matches!(rule.state, TriggerState::Archived { .. }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirming = Some(Pending::AllowRuns { id: allow_id.clone(), revision });
                                cx.notify();
                            })),
                    )
                })
                .when(running, |d| {
                    d.child(
                        Button::new(SharedString::from(format!("trigger-drafts-{id}")))
                            .tone(Tone::Default)
                            .label(tr("Drafts only", "Brouillons seulement"))
                            .name(tr_format!("Drafts only {id}", "Brouillons seulement {id}"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = drafts_id.clone();
                                let result = this.console_mut().and_then(|c| c.drafts_only(&id)).map(|_| {
                                    tr_format!("{id}: drafts only from now on.", "{id} : brouillons seulement désormais.")
                                });
                                this.done(result, cx);
                            })),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("trigger-edit-{id}")))
                        .tone(Tone::Ghost)
                        .label(tr("Edit", "Modifier"))
                        .name(tr_format!("Edit {id}", "Modifier {id}"))
                        .disabled(busy || self.form.is_some() || archived)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_form(Some(&edit_rule), window, cx))),
                );
            rows.push(row().id(SharedString::from(format!("trigger-rule-{}", rule.id))).items_start().py(px(10.0)).child(body).child(actions).into_any_element());
            if editing.as_deref() == Some(rule.id.as_str()) {
                rows.push(self.form_view(window, cx));
            }
        }
        if self.form.as_ref().is_some_and(|f| f.editing.is_none()) {
            rows.push(self.form_view(window, cx));
        } else {
            rows.push(add_row(
                "triggers-add",
                tr("New event rule", "Nouvelle règle événementielle"),
                busy || self.form.is_some(),
                cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                cx,
            ));
        }
        group(rows, cx).into_any_element()
    }

    /// L'éditeur ouvert : chaque champ de FR-041, les champs autorisés de la source, la validation
    /// en direct (mêmes règles que le service) et ce que l'enregistrement fera de l'état.
    fn form_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (Some(f), Some(console)) = (self.form.as_ref(), self.console.as_ref()) else { return div().into_any_element() };
        let d = f.current(cx);
        let snap = console.snapshot();
        let source = snap.sources.iter().find(|s| s.id == d.source).cloned();
        let rule = f.editing.as_ref().and_then(|(id, _)| snap.rules.iter().find(|r| r.id == *id));
        let check = source
            .as_ref()
            .ok_or_else(|| tr_format!("No source named {}.", "Aucune source nommée {}.", d.source))
            .and_then(|s| trigger_spec_of(&d, s))
            .and_then(|spec| match rule.and_then(TriggerRule::latest) {
                Some(seen) if seen.spec == spec => Err(tr("Nothing changed yet.", "Rien n'a encore changé.").to_string()),
                _ => Ok(spec),
            });
        let is_new = f.editing.is_none();
        let input = |e: &Entity<InputState>, cx: &App| field(e, window, cx);
        let hint = |text: String| small(text, t.fg_faint, cx).into_any_element();
        let connector = source.as_ref().map(|s| s.connector);
        let source_control = if is_new {
            let options: Vec<SelectOption> = snap.sources.iter().filter(|s| !s.revoked()).map(|s| SelectOption::new(s.id.clone(), format!("{} · {}", s.connector.label(), s.label))).collect();
            let this = cx.entity().downgrade();
            FieldSelect::new("trigger-form-source", options, Some(d.source.clone().into()), move |value, window, cx| {
                let value = value.to_string();
                this.update(cx, |this, cx| this.set_source(&value, window, cx)).ok();
            })
            .name(tr("Source", "Source"))
            .width(px(320.0))
            .into_any_element()
        } else {
            div().text_role(roles::MONO, cx).text_color(t.fg_muted).child(d.source.clone()).into_any_element()
        };
        let this = cx.entity().downgrade();
        let mode = segmented(
            "trigger-form-mode",
            &d.mode,
            vec![(RunMode::Plan, tr("Plan", "Plan").into()), (RunMode::Auto, "Auto".into())],
            move |mode, _, cx| {
                this.update(cx, |this, cx| this.set_mode(mode, cx)).ok();
            },
            cx,
        );
        let verdict = match &check {
            Ok(_) => {
                let note = save_note(rule);
                small(note.clone(), t.fg_soft, cx)
                    .id("trigger-form-note")
                    .role(gpui_kit::Role::Status)
                    .aria_label(SharedString::from(note))
                    .into_any_element()
            }
            Err(e) => small(e.clone(), t.diag_warning, cx).id("trigger-form-invalid").role(gpui_kit::Role::Alert).aria_label(SharedString::from(e.clone())).into_any_element(),
        };
        let title = match &f.editing {
            Some((id, revision)) => tr_format!("Edit {id} · version {revision} reviewed", "Modifier {id} · version {revision} relue"),
            None => tr("New event rule · drafts only", "Nouvelle règle événementielle · brouillons seulement").to_string(),
        };
        let esc = cx.entity().downgrade();
        div()
            .id("trigger-form")
            .key_context("AgentsSettingsEditor")
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(title.clone()))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| this.close_form(cx)).ok();
            }))
            .child(div().text_color(t.fg).child(title))
            .child(form_field(tr("Name", "Nom"), None, false, input(&f.name, cx).w_full(), cx))
            .child(form_field(
                tr("ID", "Identifiant"),
                Some(hint(if is_new {
                    tr("a–z, 0–9 and hyphens, a letter first. It never changes.", "a-z, 0-9 et -, une lettre d'abord. Il ne change jamais.").into()
                } else {
                    tr("Fixed. Saving creates a new version.", "Fixe. Enregistrer crée une nouvelle version.").into()
                })),
                false,
                if is_new { input(&f.id, cx).w_full().into_any_element() } else { div().text_role(roles::MONO, cx).text_color(t.fg_muted).child(d.id.clone()).into_any_element() },
                cx,
            ))
            .child(form_field(
                tr("Source", "Source"),
                Some(hint(if is_new { tr("Only linked sources.", "Seulement les sources reliées.").into() } else { tr("Fixed for this rule.", "Fixe pour cette règle.").into() })),
                false,
                source_control,
                cx,
            ))
            .child(form_field(tr("Events", "Événements"), connector.map(|c| hint(allowed_events_text(c))), false, input(&f.events, cx).w_full(), cx))
            .child(form_field(
                tr("Filter", "Filtre"),
                Some(hint(tr("Separate field=value pairs with semicolons. Use * at the end of a prefix. Leave empty to include all listed events.", "Sépare les paires champ=valeur par des points-virgules. Termine un préfixe par *. Laisse vide pour inclure tous les événements indiqués.").into())),
                false,
                input(&f.filter, cx).w_full(),
                cx,
            ))
            .child(form_field(
                tr("Allowed fields", "Champs admis"),
                connector.map(|c| hint(format!("{} · {}", allowed_fields_text(c), tr("Only these are kept, shown and usable as {field}.", "Seuls ceux-ci sont gardés, montrés et insérables en {champ}.")))),
                false,
                input(&f.fields, cx).w_full(),
                cx,
            ))
            .child(form_field(tr("Project", "Projet"), Some(hint(tr("Absolute folder path.", "Chemin absolu du dossier.").into())), false, input(&f.project, cx).w_full(), cx))
            .child(form_field(tr("Prompt", "Consigne"), None, false, input(&f.prompt, cx).w_full(), cx))
            .child(form_field(
                tr("Dependent steps", "Étapes dépendantes"),
                Some(hint(tr("Each starts only after the previous step succeeded with a receipt.", "Chacune part seulement après la réussite avec reçu de la précédente.").into())),
                false,
                div().flex().flex_col().gap(px(6.0)).child(input(&f.follow_up_1, cx).w_full()).child(input(&f.follow_up_2, cx).w_full()),
                cx,
            ))
            .child(form_field(
                tr("Engine and rights", "Moteur et droits"),
                Some(hint(mode_text(d.mode).into())),
                false,
                div().flex().flex_wrap().gap(px(8.0)).child(input(&f.engine, cx).w(px(160.0))).child(mode),
                cx,
            ))
            .child(form_field(
                tr("Limits", "Bornes"),
                Some(hint(tr(
                    "Runs per day (1–24) · minutes per run (1–240) · failures before pause (1–10). Used only once bounded runs are allowed.",
                    "Exécutions par jour (1-24) · minutes par exécution (1-240) · échecs avant suspension (1-10). Utilisées seulement une fois l'exécution autorisée.",
                ).into())),
                false,
                div().flex().flex_wrap().gap(px(8.0)).child(input(&f.per_day, cx).w(px(64.0))).child(input(&f.minutes, cx).w(px(64.0))).child(input(&f.failures, cx).w(px(64.0))),
                cx,
            ))
            .child(verdict)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(Button::new("trigger-form-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| this.close_form(cx))))
                    .child(
                        Button::new("trigger-form-save")
                            .tone(Tone::Raised)
                            .label(if is_new { tr("Save as draft", "Enregistrer en brouillon") } else { tr("Save new version", "Enregistrer la version") })
                            .disabled(check.is_err())
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }

    fn field_view(line: &FieldLine, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let (color, note) = if line.allowed { (t.fg_soft, "") } else { (t.fg_faint, tr(" (not allowed, masked)", " (non admis, masqué)")) };
        let text = format!("{} = {}{note}", line.name, line.value);
        small(text.clone(), color, cx).id(SharedString::from(format!("trigger-field-{}", line.name))).role(gpui_kit::Role::Label).aria_label(text).into_any_element()
    }

    fn simulation_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let options: Vec<SelectOption> = Sample::ALL.iter().enumerate().map(|(i, s)| SelectOption::new(i.to_string(), sample_label(*s))).collect();
        let selected = Sample::ALL.iter().position(|s| *s == self.sample).map(|i| SharedString::from(i.to_string()));
        let this = cx.entity().downgrade();
        let chooser = FieldSelect::new("triggers-sample", options, selected, move |value, _, cx| {
            let Some(sample) = value.parse::<usize>().ok().and_then(|i| Sample::ALL.get(i).copied()) else { return };
            this.update(cx, |this, cx| this.choose(sample, cx)).ok();
        })
        .width(px(320.0));
        let disabled = self.console.is_none() || self.confirming.is_some();
        let controls = row()
            .flex_wrap()
            .child(chooser)
            .child(Button::new("triggers-simulate").tone(Tone::Ghost).label(tr("Simulate", "Simuler")).disabled(disabled).on_click(cx.listener(|this, _, _, cx| this.simulate(cx))))
            .child(Button::new("triggers-deliver").tone(Tone::Raised).label(tr("Deliver to the double", "Livrer au double")).disabled(disabled).on_click(cx.listener(|this, _, _, cx| this.deliver(cx))))
            .child(
                Button::new("triggers-interrupt")
                    .tone(Tone::Ghost)
                    .label(tr("Cut after recording, restart", "Couper après l'enregistrement, relancer"))
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.interrupt(cx))),
            );
        let mut rows = vec![controls.into_any_element()];
        if let Some(p) = &self.preview {
            let allowed: Vec<String> = self
                .console
                .as_ref()
                .and_then(|c| {
                    let snap = c.snapshot();
                    let rule = p.exam.rules.first().map(|(id, _)| id.clone())?;
                    snap.rules.into_iter().find(|r| r.id == rule)?.latest().map(|v| v.spec.fields.clone())
                })
                .unwrap_or_default();
            let decisions = examination_lines(&p.exam);
            let name = decisions.iter().map(|(_, _, text)| text.as_str()).collect::<Vec<_>>().join(" · ");
            let verdicts = decisions.into_iter().map(|(rule, tone, text)| {
                let text = match rule {
                    Some(rule) => format!("{rule} · {text}"),
                    None => text,
                };
                small(text, tone_color(tone, cx), cx)
            });
            let fields: Vec<AnyElement> = p.exam.event.as_ref().map(|e| field_preview(e, &allowed)).unwrap_or_default().iter().map(|l| Self::field_view(l, cx)).collect();
            rows.push(
                div()
                    .id("triggers-preview")
                    .aria_label(name)
                    .role(gpui_kit::Role::Status)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .child(small(tr_format!("Simulation, nothing written · {}", "Simulation, rien n'est écrit · {}", sample_label(p.sample)), t.fg, cx))
                    .children(verdicts)
                    .when(!fields.is_empty(), |d| d.child(small(tr("Redacted sample: only allowed fields are kept and shown.", "Échantillon expurgé : seuls les champs admis sont gardés et montrés."), t.fg_faint, cx)))
                    .children(fields)
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    fn history_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(console) = self.console.as_ref() else { return div().into_any_element() };
        let lines = history(&console.snapshot(), HISTORY_LINES);
        if lines.is_empty() {
            return group([pending(tr("No delivery yet.", "Aucune livraison pour l'instant."), cx)], cx).into_any_element();
        }
        let rows = lines.into_iter().enumerate().map(|(i, l)| {
            row()
                .id(SharedString::from(format!("triggers-history-{i}")))
                .role(gpui_kit::Role::Label)
                .aria_label(format!("{} · {} · {} · {}", l.title, l.tag, l.text, l.when))
                .items_start()
                .child(div().flex_none().w(px(132.0)).text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(l.when))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().flex().flex_wrap().gap_x(px(8.0)).child(div().text_color(t.fg_muted).child(l.title)).child(tag(l.tag, cx).text_color(tone_color(l.tone, cx))))
                        .child(small(l.text, tone_color(l.tone, cx), cx)),
                )
                .into_any_element()
        });
        group(rows, cx).into_any_element()
    }

    fn confirmation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.confirming.clone()?;
        let (message, action) = match &pending {
            Pending::AllowRuns { id, revision } => (
                tr_format!(
                    "Allow bounded runs for version {revision} of {id}? Each admitted event starts at most one run, step by step after each receipt. Events without a stable delivery ID stay drafts.",
                    "Autoriser l'exécution bornée de la version {revision} de {id} ? Chaque événement admis lance au plus une exécution, étape par étape après chaque reçu. Les événements sans identifiant de livraison stable restent des brouillons."
                ),
                tr("Allow runs", "Autoriser"),
            ),
            Pending::Revoke { source } => (
                tr_format!(
                    "Revoke {source}? Pending events are cancelled before any start and nothing new is received from it.",
                    "Révoquer {source} ? Les événements en attente sont annulés avant tout départ et plus rien n'en est reçu."
                ),
                tr("Revoke", "Révoquer"),
            ),
        };
        let cancel = cx.entity().downgrade();
        Some(confirm(
            "triggers-confirm",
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
            cx.listener(move |this, _, _, cx| this.confirm_pending(pending.clone(), cx)),
            cx,
        ))
    }

    fn confirm_pending(&mut self, pending: Pending, cx: &mut Context<Self>) {
        if self.confirming.as_ref() != Some(&pending) {
            return;
        }
        let result = match pending {
            Pending::AllowRuns { id, revision } => self.console_mut().and_then(|c| c.allow_runs(&id, revision)).map(|_| {
                tr_format!("{id}: bounded runs allowed from now on.", "{id} : exécution bornée autorisée désormais.")
            }),
            Pending::Revoke { source } => self.console_mut().and_then(|c| c.revoke(&source)).map(|r| revocation_text(&source, &r)),
        };
        self.done(result, cx);
    }
}

impl Render for TriggersPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| {
            this.error = None;
            cx.notify();
        });
        let mut feedback = Some(
            div()
                .children(action_error("agents-triggers-error", self.error.as_deref(), dismiss, cx))
                .when_some(self.message.clone(), |d, m| {
                    d.child(div().id("triggers-message").role(gpui_kit::Role::Status).aria_label(m.clone()).mt(px(8.0)).child(small(m, t.fg_muted, cx)))
                }),
        );
        let capability = self.capability_view(cx);
        let rules = self.rules_view(window, cx);
        let simulation = self.simulation_view(cx);
        let log = self.history_view(cx);
        let confirmation = self.confirmation(cx);
        div()
            .id("agents-triggers")
            .when_some(self.console_error.clone(), |d, e| {
                d.child(small(tr_format!("Test double unavailable: {e}", "Double de test indisponible : {e}"), t.diag_error, cx))
            })
            .child(section(
                "agents-triggers-sources",
                tr("Event triggers · sources", "Déclencheurs d'événements · sources"),
                Some(div().child(tr("test double", "double de test")).into_any_element()),
                true,
                capability,
                cx,
            ))
            .children(confirmation)
            .children(if self.simulation_feedback { None } else { feedback.take() })
            .child(section("agents-triggers-rules", tr("Event rules", "Règles événementielles"), None, false, rules, cx))
            .child(section("agents-triggers-simulation", tr("Simulate a delivery", "Simuler une livraison"), None, false, simulation, cx))
            .children(feedback)
            .child(section("agents-triggers-history", tr("Decision log", "Journal des décisions"), None, false, log, cx))
    }
}

#[cfg(test)]
mod tests;
