//! Confirmation du premier objectif d'une session (`thread/GoalConfirm.tsx`, lot A, AC-1.2) :
//! l'objectif, les limites du harness (relances, durée) et le coût, chaque relance étant un tour
//! complet du moteur. US29 : condition de réussite et portée des contrôles, limites appliquées
//! distinguées des demandes, coût inconnu, motif d'arrêt et accord avant toute poursuite. Puis le refus d'un `/goal` au compositeur (AC-1.1) : sa raison, et « Ouvrir
//! Développement » quand le harness n'annonce pas les objectifs. Annuler a le focus : rien ne part
//! sur un Entrée de trop ; Échap ou un clic hors du dialogue annulent.

use std::rc::Rc;

use gpui_kit::base::{Button, FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ElementId, Entity, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};
use inser_agents::harness::GoalAction;
use inser_agents::thread::goals::{
    GOAL_DEFAULT_LIMITS, GoalFields, GoalLimitRow, GoalStop, LimitKind, control_scope, goal_checks_scope, goal_cost_note, limit_gaps,
    limit_label, limit_row_text, limits_text, stop_text,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, dialog, dialog_title, focus_ring_bordered, focus_ring_on_fill};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{InserTheme, TokensExt};

use super::queue_tray::th_text_button;
use crate::theme::ThreadTheme;

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Les champs du formulaire d'objectif (contrôles un par ligne, relances, durée en minutes,
/// jetons), tenus par la vue qui ouvre le dialogue. Ce qu'ils montrent au clic est exactement ce
/// qui est accordé ([`GoalFields::definition`]).
#[derive(Clone)]
pub struct GoalFieldInputs {
    pub checks: Entity<TextareaState>,
    pub continuations: Entity<InputState>,
    pub minutes: Entity<InputState>,
    pub tokens: Entity<InputState>,
}

impl GoalFieldInputs {
    /// Pré-remplis avec les limites du harness ([`GoalFields::initial`]).
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let initial = GoalFields::initial();
        let line = |value: String, placeholder: &'static str, window: &mut Window, cx: &mut App| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        Self {
            checks: cx.new(|cx| {
                TextareaState::new(window, cx).rows(2).placeholder(tr("One check per line, e.g. cargo test", "Un contrôle par ligne, ex. cargo test"))
            }),
            continuations: line(initial.continuations, tr("Harness default", "Défaut du harness"), window, cx),
            minutes: line(initial.minutes, tr("Harness default", "Défaut du harness"), window, cx),
            tokens: line(initial.tokens, tr("No token limit", "Aucune limite de jetons"), window, cx),
        }
    }

    /// Ce que montrent les champs.
    pub fn fields(&self, cx: &App) -> GoalFields {
        GoalFields {
            checks: self.checks.read(cx).value().to_string(),
            continuations: self.continuations.read(cx).value().to_string(),
            minutes: self.minutes.read(cx).value().to_string(),
            tokens: self.tokens.read(cx).value().to_string(),
        }
    }
}

/// Le dialogue de confirmation, posé au-dessus de la fenêtre.
///
/// US29 : la condition de réussite (contrôles proposés pour accord, que la fenêtre n'exécute
/// pas), les limites appliquées par le harness distinguées des demandes, le coût inconnu, et
/// pour une reprise le motif d'arrêt ; une borne atteinte retire la poursuite.
#[derive(IntoElement)]
pub struct GoalConfirm {
    id: ElementId,
    objective: SharedString,
    limits: (u32, u64),
    checks: Vec<String>,
    rows: Option<Vec<GoalLimitRow>>,
    stop: Option<GoalStop>,
    resuming: bool,
    /// Le formulaire des contrôles et limites (définition par `harness_goal_set`).
    fields: Option<GoalFieldInputs>,
    /// Le refus du formulaire ou du harness, montré dans le dialogue.
    error: Option<SharedString>,
    /// Une demande attend la réponse du harness : rien ne repart.
    busy: bool,
    on_confirm: Handler,
    on_cancel: Handler,
}

impl GoalConfirm {
    pub fn new(
        id: impl Into<ElementId>,
        objective: impl Into<SharedString>,
        on_confirm: impl Fn(&mut Window, &mut App) + 'static,
        on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            objective: objective.into(),
            limits: (GOAL_DEFAULT_LIMITS.continuations, GOAL_DEFAULT_LIMITS.seconds),
            checks: Vec::new(),
            rows: None,
            stop: None,
            resuming: false,
            fields: None,
            error: None,
            busy: false,
            on_confirm: Rc::new(on_confirm),
            on_cancel: Rc::new(on_cancel),
        }
    }

    /// Les limites qu'appliquera le harness (relances, secondes) ; par défaut, les siennes.
    pub fn limits(mut self, continuations: u32, seconds: u64) -> Self {
        self.limits = (continuations, seconds);
        self
    }

    /// Les contrôles proposés comme condition de réussite, montrés tels quels pour accord.
    pub fn checks(mut self, checks: Vec<String>) -> Self {
        self.checks = checks;
        self
    }

    /// Les limites demandées, appliquées et consommées ([`goal_limit_rows`] ou
    /// `AgentsStore::goal_limit_rows_of`) ; remplacent les défauts du harness.
    ///
    /// [`goal_limit_rows`]: inser_agents::thread::goals::goal_limit_rows
    pub fn limit_rows(mut self, rows: Vec<GoalLimitRow>) -> Self {
        self.rows = Some(rows);
        self
    }

    /// Le motif d'arrêt (`AgentsStore::goal_stop_of`) : une borne atteinte retire la poursuite.
    pub fn stop(mut self, stop: Option<GoalStop>) -> Self {
        self.stop = stop;
        self
    }

    /// Une reprise plutôt qu'un départ.
    pub fn resuming(mut self, resuming: bool) -> Self {
        self.resuming = resuming;
        self
    }

    /// Le formulaire des contrôles et limites à la place de leur simple rappel.
    pub fn fields(mut self, fields: GoalFieldInputs) -> Self {
        self.fields = Some(fields);
        self
    }

    /// Le refus à montrer (formulaire invalide, harness qui refuse) ; le dialogue reste ouvert.
    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }

    /// Une demande est en vol : le bouton de départ se retire, rien ne part deux fois.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

/// Un champ du formulaire, avec son libellé.
fn form_field(id: &'static str, label: &'static str, input: AnyElement, t: inser_ui::Tokens) -> impl IntoElement {
    div()
        .id(id)
        .role(gpui_kit::Role::Group)
        .aria_label(label)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .min_w_0()
        .flex_1()
        .child(div().text_color(t.fg_muted).child(label))
        .child(div().rounded(px(6.0)).border_1().border_color(t.hairline).bg(t.panel).px(px(8.0)).py(px(2.0)).child(input))
        .test_support()
}

/// Le suffixe stable (indépendant de la langue) des sélecteurs d'une limite.
pub(super) fn limit_key(kind: LimitKind) -> &'static str {
    match kind {
        LimitKind::Continuations => "continuations",
        LimitKind::Duration => "duration",
        LimitKind::Tokens => "tokens",
        LimitKind::Cost => "cost",
    }
}

type Labelled = gpui_kit::Stateful<gpui_kit::Div>;

/// Un texte lisible et retrouvable par les lecteurs d'écran et les tests, mis en forme par `style`.
fn labelled(id: String, text: impl Into<SharedString>, style: impl FnOnce(Labelled) -> Labelled) -> impl IntoElement {
    let text = text.into();
    style(div().id(ElementId::Name(id.into())).role(gpui_kit::Role::Label).aria_label(text.clone()).child(text)).test_support()
}

impl RenderOnce for GoalConfirm {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let scale = InserTheme::get(cx).text_scale();
        let text = move |s: f32| px(s * scale);
        let (relaunches, time) = limits_text(self.limits.0, self.limits.1);
        // Seules la pause et le blocage se reprennent ; toute autre borne retire la poursuite.
        let can_go = !self.busy && self.stop.as_ref().is_none_or(|s| matches!(s, GoalStop::Paused | GoalStop::Blocked(_)));
        let title = if self.resuming {
            tr("Resume this goal?", "Reprendre cet objectif ?")
        } else {
            tr("Pursue this goal?", "Poursuivre cet objectif ?")
        };
        let go = if self.resuming { tr("Resume goal", "Reprendre l’objectif") } else { tr("Start goal", "Lancer l'objectif") };
        let condition = if self.checks.is_empty() {
            tr(
                "Success condition: none declared. A goal the harness reports as reached stays “To verify”.",
                "Condition de réussite : aucune déclarée. Un objectif que le harness dit atteint reste « À vérifier ».",
            )
        } else {
            tr(
                "Success condition: every check below passes on the current files.",
                "Condition de réussite : chaque contrôle ci-dessous passe sur les fichiers courants.",
            )
        };
        let checks = div().flex().flex_col().gap(px(4.0)).children(self.checks.iter().enumerate().map(|(i, check)| {
            labelled(format!("goal-confirm-check-{i}"), check.clone(), |d| {
                d.rounded(px(6.0))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(8.0))
                    .py(px(4.0))
                    .font_family("monospace")
                    .text_color(t.fg)
            })
        }));
        let limits = match &self.rows {
            Some(rows) => {
                let gaps = limit_gaps(rows);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .pl(px(8.0))
                    .children(rows.iter().map(|row| {
                        let (label, value) = limit_row_text(row);
                        let text = tr_format!("{label}: {value}", "{label} : {value}");
                        labelled(format!("goal-confirm-limit-{}", limit_key(row.kind)), text, |d| d)
                    }))
                    .when(!gaps.is_empty(), |d| {
                        let list = gaps.iter().map(|k| limit_label(*k)).collect::<Vec<_>>().join(", ");
                        d.child(labelled(
                            "goal-confirm-gap".into(),
                            tr_format!(
                                "The harness doesn’t apply these limits as requested: {list}. Only the applied limits stop the goal.",
                                "Le harness n’applique pas ces limites comme demandé : {list}. Seules les limites appliquées arrêtent l’objectif."
                            ),
                            |d| d.text_color(t.fg),
                        ))
                    })
            }
            None => div().pl(px(8.0)).child(format!("• {relaunches}")).child(format!("• {time}")),
        };
        // Le formulaire : ce qui est saisi est ce qui sera accordé, puis relu auprès du harness.
        let form = self.fields.clone().map(|f| {
            let line = |state: &Entity<InputState>| Input::new(state).appearance(false).px_0().into_any_element();
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(labelled(
                    "goal-confirm-condition".into(),
                    tr(
                        "Success condition: every check below passes on the current files. With no check, a goal the harness reports as reached stays “To verify”.",
                        "Condition de réussite : chaque contrôle ci-dessous passe sur les fichiers courants. Sans contrôle, un objectif que le harness dit atteint reste « À vérifier ».",
                    ),
                    |d| d.text_color(t.fg),
                ))
                .child(form_field(
                    "goal-field-checks",
                    tr("Checks", "Contrôles"),
                    Textarea::new(&f.checks).appearance(false).into_any_element(),
                    t,
                ))
                .child(labelled("goal-confirm-checks-scope".into(), goal_checks_scope(), |d| d.text_color(t.fg_muted)))
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(form_field("goal-field-continuations", tr("Continuations", "Relances"), line(&f.continuations), t))
                        .child(form_field("goal-field-minutes", tr("Duration (min)", "Durée (min)"), line(&f.minutes), t))
                        .child(form_field("goal-field-tokens", tr("Tokens", "Jetons"), line(&f.tokens), t)),
                )
                .child(labelled(
                    "goal-confirm-limits-note".into(),
                    tr(
                        "These limits are requested. Only the ones the harness confirms after the start stop the goal; its card shows them.",
                        "Ces limites sont demandées. Seules celles que le harness confirme après le départ arrêtent l’objectif ; sa carte les montre.",
                    ),
                    |d| d.text_color(t.fg_muted),
                ))
        });
        let editing = form.is_some();
        // Annuler prend le focus à l'ouverture.
        let focus = window.use_keyed_state(ElementId::Name(format!("{:?}-focus", self.id).into()), cx, |w, cx| {
            let cancel = cx.focus_handle();
            w.focus(&cancel, cx);
            (cx.focus_handle(), cancel)
        });
        let (dialog_focus, cancel_focus) = focus.read(cx).clone();
        let viewport = window.viewport_size();
        let (cancel_bg, cancel_key, cancel_btn) = (self.on_cancel.clone(), self.on_cancel.clone(), self.on_cancel.clone());
        let confirm = self.on_confirm.clone();
        let button = |id: &'static str, primary: bool| {
            Button::new(id)
                .focus_visible(move |d| d.shadow(if primary { focus_ring_on_fill(t.accent, t.chrome) } else { vec![focus_ring_bordered(t.accent)] }))
                .h(px(28.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .px(px(12.0))
                .cursor_pointer()
                .map(|d| {
                    if primary {
                        d.bg(t.fg).text_color(t.chrome).font_weight(typography::BUTTON_PRIMARY.rendered_weight()).hover(move |s| s.bg(t.fg_soft))
                    } else {
                        d.border_1().border_color(t.hairline).text_color(t.fg_soft).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    }
                })
        };
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id(self.id.clone())
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, w, cx| cancel_bg(w, cx))
                    .child(
                        dialog(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(div().text_color(t.accent).child(Icon::new(Lucide::Goal).with_size(px(15.0))))
                                .child(
                                    dialog_title(title, cx)
                                        .id("goal-confirm-title")
                                        .role(gpui_kit::Role::Heading)
                                        .aria_label(title)
                                        .test_support(),
                                ),
                            div()
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .child(
                                    div()
                                        .id("goal-confirm-body")
                                        .flex()
                                        .flex_col()
                                        .min_h_0()
                                        .gap(px(8.0))
                                        .overflow_y_scroll()
                                        .px(px(16.0))
                                        .py(px(12.0))
                                        .text_role(typography::DIALOG_DESCRIPTION, cx)
                                        .text_color(t.fg_soft)
                                        .child(
                                            div()
                                                .id("goal-confirm-objective")
                                                .role(gpui_kit::Role::Label)
                                                .aria_label(self.objective.clone())
                                                .rounded(px(6.0))
                                                .bg(t.panel)
                                                .border_1()
                                                .border_color(t.hairline)
                                                .px(px(10.0))
                                                .py(px(6.0))
                                                .text_color(t.fg)
                                                .child(self.objective.clone())
                                                .test_support(),
                                        )
                                        .child(tr(
                                            "The agent will keep working automatically until it reaches the goal, gets blocked, or hits these limits.",
                                            "L’agent reprend automatiquement le travail jusqu’à atteindre l’objectif, rencontrer un blocage ou épuiser ces limites.",
                                        ))
                                        .when_some(form, |d, form| d.child(form))
                                        .when(!editing, |d| {
                                            d.child(labelled("goal-confirm-condition".into(), condition, |d| d.text_color(t.fg)))
                                                .when(!self.checks.is_empty(), |d| {
                                                    d.child(checks).child(labelled("goal-confirm-checks-scope".into(), goal_checks_scope(), |d| {
                                                        d.text_color(t.fg_muted)
                                                    }))
                                                })
                                                .child(limits)
                                        })
                                        .child(labelled("goal-confirm-cost".into(), goal_cost_note(), |d| d.text_color(t.fg)))
                                        .when_some(self.error.clone(), |d, error| {
                                            d.child(labelled("goal-confirm-error".into(), error, |d| d.text_color(t.danger)))
                                        })
                                        .when_some(self.stop.clone(), |d, stop| {
                                            d.child(labelled("goal-confirm-stop".into(), stop_text(&stop), |d| {
                                                d.text_color(if can_go { t.fg } else { t.danger })
                                            }))
                                        })
                                        .when(self.resuming, |d| d.child(div().text_color(t.fg_muted).child(control_scope(GoalAction::Resume))))
                                        .child(div().text_color(t.fg).child(
                                            tr(
                                                "Each restart uses a full engine turn and counts toward your quota just like a message you send.",
                                                "Chaque relance est un tour complet du moteur : elle consomme du quota, comme un message que tu enverrais.",
                                            ),
                                        ))
                                        .child(div().text_color(t.fg_muted).child(
                                            tr(
                                                "Pause or clear the goal at any time from its card in the thread.",
                                                "Tu peux le mettre en pause ou l'effacer à tout moment depuis sa carte dans le fil.",
                                            ),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap(px(8.0))
                                        .border_t_1()
                                        .border_color(t.hairline)
                                        .px(px(16.0))
                                        .py(px(10.0))
                                        .text_role(typography::BUTTON, cx)
                                        .child(
                                            button("goal-cancel", false)
                                                .track_focus(&cancel_focus)
                                                .accessibility_label(tr("Cancel", "Annuler"))
                                                .child(tr("Cancel", "Annuler"))
                                                .on_click(move |_, w, cx| cancel_btn(w, cx)),
                                        )
                                        .when(can_go, |d| {
                                            d.child(
                                                button("goal-confirm-ok", true)
                                                    .accessibility_label(go)
                                                    .child(go)
                                                    .on_click(move |_, w, cx| confirm(w, cx)),
                                            )
                                        }),
                                ),
                            cx,
                        )
                        .id("goal-confirm")
                        .role(gpui_kit::Role::Dialog)
                        .aria_label(title)
                        .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                        .key_context("AgentsOverlay")
                        .track_focus(&dialog_focus)
                        .tab_stop(false)
                        .w(text(448.0).min(viewport.width - px(32.0)))
                        .max_h(viewport.height - px(64.0))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(move |e: &KeyDownEvent, w, cx| {
                            if e.keystroke.key == "escape" {
                                cx.stop_propagation();
                                cancel_key(w, cx);
                                return;
                            }
                            // Les champs du formulaire reçoivent leur saisie ; sans champ, aucune
                            // touche ne fuit derrière le dialogue (comportement d'avant).
                            if !editing {
                                cx.stop_propagation();
                            }
                        })
                        .focus_trap("goal-confirm-trap", &dialog_focus),
                    ),
            ),
        )
        .with_priority(3)
    }
}

/// Un `/goal` que le compositeur n'envoie pas, ou que le harness a refusé : la raison telle
/// quelle ; « Ouvrir Développement » quand les objectifs ne sont pas annoncés.
#[derive(IntoElement)]
pub struct GoalRefusal {
    message: SharedString,
    unavailable: bool,
    on_dismiss: Handler,
    task_id: Option<String>,
}

impl GoalRefusal {
    pub fn new(message: impl Into<SharedString>, unavailable: bool, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { message: message.into(), unavailable, on_dismiss: Rc::new(on_dismiss), task_id: None }
    }

    pub(super) fn for_task(mut self, task_id: String) -> Self {
        self.task_id = Some(task_id);
        self
    }
}

impl RenderOnce for GoalRefusal {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let dismiss = self.on_dismiss.clone();
        div()
            .mb(px(6.0))
            .flex()
            .min_w_0()
            .items_start()
            .gap(px(6.0))
            .px(px(4.0))
            .text_size(th.text(size::XS))
            .text_color(th.destructive)
            .child(div().mt(px(1.0)).flex_none().child(Icon::new(Lucide::CircleAlert).with_size(th.rem(0.875))))
            .child(div().id("goal-refusal").role(gpui_kit::Role::Label).aria_label(self.message.clone()).min_w_0().flex_1().child(self.message).test_support())
            .when(self.unavailable, |d| {
                d.child(th_text_button("goal-open-flags", tr("Open Development", "Ouvrir Développement"), false, &th).on_click(move |_, _, cx| {
                    crate::open_development(self.task_id.as_deref(), cx);
                }).test_support())
            })
            .child(th_text_button("goal-refusal-ok", "OK", false, &th).on_click(move |_, w, cx| dismiss(w, cx)))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window,
        WindowBounds, WindowOptions, div, px, size,
    };
    use inser_agents::harness::{GoalLimits, GoalState, GoalStateLimits, GoalStatus};
    use inser_agents::thread::goals::{GoalStop, goal_limit_rows};
    use inser_core::i18n::{Language, with_language};

    use super::GoalConfirm;

    /// Ce que le dialogue reçoit : une poursuite bornée, ou une reprise arrêtée par la borne.
    #[derive(Clone)]
    struct Fixture {
        stop: Option<GoalStop>,
        resuming: bool,
        checks: Vec<String>,
        confirmed: Rc<Cell<u32>>,
    }

    struct Root(Fixture);

    fn goal() -> GoalState {
        GoalState {
            id: "g1".into(),
            objective: "Rends la CI verte".into(),
            checks: vec!["cargo test -p inser-agents".into()],
            limits: GoalStateLimits { continuations: 40, seconds: 1_800, tokens: None },
            status: GoalStatus::Paused,
            reason: None,
            continuations: 1,
            created_ms: 0,
            tokens_used: 1_200,
            claim: None,
        }
    }

    impl Render for Root {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let f = self.0.clone();
            let asked = GoalLimits { continuations: Some(2), seconds: Some(1_800), tokens: None };
            let confirmed = f.confirmed.clone();
            div().size_full().child(
                GoalConfirm::new("goal-confirm-dialog", "Rends la CI verte", move |_, _| confirmed.set(confirmed.get() + 1), |_, _| {})
                    .checks(f.checks.clone())
                    .limit_rows(goal_limit_rows(Some(&asked), Some(&goal()), 600_000))
                    .stop(f.stop.clone())
                    .resuming(f.resuming),
            )
        }
    }

    fn rendered(cx: &mut TestAppContext, fixture: Fixture) -> AnyWindowHandle {
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            crate::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(720.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Root(fixture))).unwrap().0
        })
    }

    fn fixture() -> Fixture {
        Fixture { stop: None, resuming: false, checks: vec!["cargo test -p inser-agents".into()], confirmed: Rc::default() }
    }

    // T148 : condition, portée des contrôles, limites admises et écart, coût inconnu, accord.
    #[gpui_kit::test]
    fn rendu_condition_limites_et_cout_inconnu(cx: &mut TestAppContext) {
        let f = fixture();
        let confirmed = f.confirmed.clone();
        let window = rendered(cx, f);
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("goal-confirm-check-0").label(), Some("cargo test -p inser-agents"));
            assert!(w.find("goal-confirm-checks-scope").label().unwrap().contains("does not run"));
            let continuations = w.find("goal-confirm-limit-continuations").label().unwrap().to_string();
            assert!(continuations.contains("1 of 40") && continuations.contains("2 requested"), "{continuations}");
            assert!(w.find("goal-confirm-gap").label().unwrap().contains("Continuations"));
            assert!(w.find("goal-confirm-limit-tokens").label().unwrap().contains("No limit announced"));
            let cost = w.find("goal-confirm-limit-cost").label().unwrap().to_string();
            assert!(cost.contains("Unknown") && !cost.contains('$'), "{cost}");
            assert!(w.find("goal-confirm-cost").label().unwrap().contains("no spending cap"));
            assert!(w.try_find("goal-confirm-stop").is_none());
            assert_eq!(w.find("goal-confirm-ok").label(), Some("Start goal"));
            assert_eq!(w.find("goal-cancel").focused(), Some(true));
            w.click("goal-confirm-ok", cx);
        })
        .unwrap();
        assert_eq!(confirmed.get(), 1);
    }

    // T148 : sans contrôle déclaré, l'atteinte restera « à vérifier » ; reprise permise, en français.
    #[gpui_kit::test]
    fn rendu_reprise_en_francais_sans_controle(cx: &mut TestAppContext) {
        let f = Fixture { resuming: true, checks: vec![], ..fixture() };
        let window = rendered(cx, f);
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || w.render_frame(cx));
            assert_eq!(w.find("goal-confirm-title").label(), Some("Reprendre cet objectif ?"));
            assert!(w.find("goal-confirm-condition").label().unwrap().contains("À vérifier"));
            assert!(w.try_find("goal-confirm-check-0").is_none());
            assert!(w.find("goal-confirm-limit-cost").label().unwrap().contains("Inconnu"));
            assert!(w.find("goal-confirm-cost").label().unwrap().contains("aucun plafond"));
            assert_eq!(w.find("goal-confirm-ok").label(), Some("Reprendre l’objectif"));
        })
        .unwrap();
    }

    // T148 : borne atteinte, le motif d'arrêt est dit et aucune poursuite n'est proposée.
    #[gpui_kit::test]
    fn rendu_motif_d_arret_sans_poursuite(cx: &mut TestAppContext) {
        let f = Fixture { resuming: true, stop: Some(GoalStop::ContinuationsSpent), ..fixture() };
        let confirmed = f.confirmed.clone();
        let window = rendered(cx, f);
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("goal-confirm-stop").label().unwrap().contains("continuation"));
            assert!(w.try_find("goal-confirm-ok").is_none());
            w.press("enter", cx);
        })
        .unwrap();
        assert_eq!(confirmed.get(), 0);
    }
}
