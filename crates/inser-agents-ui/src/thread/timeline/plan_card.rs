//! La proposition de plan d'une session (US02) : son texte, sa version, le mode où mène chaque
//! décision et la note de révision. Distincte des cartes d'autorisation et de la Mission. Toutes
//! les fenêtres de la session lisent la même proposition, la même note et le même verrou dans le
//! store ; seul le consentement au passage en Auto reste propre à la vue où il est donné.

use gpui_kit::base::Button;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::{PLAN_NOTE_LIMIT, PlanDecisionKind, PlanNote, ProposedPlan, TaskState};
use inser_agents::store::{AgentsStore, PlanPhase, PlanRecorded};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::copy::{CopyState, copy_state};

mod markdown;

/// Où en est la proposition montrée.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanStatus {
    /// Elle attend une décision ; `decidable` : ici et maintenant.
    Awaiting {
        decidable: bool,
    },
    Sending(PlanDecisionKind),
    /// Réponse vide : le tour suivant n'a pas encore commencé.
    Accepted(PlanDecisionKind),
    /// À vérifier au journal avant toute nouvelle décision.
    Unconfirmed,
    /// Le tour suivant a commencé : la décision relue au journal.
    Recorded(PlanRecorded),
    /// Remplacée ou périmée, avec l'explication du store.
    Stale,
}

/// Ce que la carte montre ; un changement la remesure dans la liste du fil.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanView {
    pub plan: ProposedPlan,
    pub status: PlanStatus,
    pub notice: Option<String>,
}

/// La carte de `task_id`, ou `None` quand aucune proposition n'est à montrer (pur).
pub fn plan_view(store: &AgentsStore, task_id: &str) -> Option<PlanView> {
    let slot = store.plan(task_id)?;
    let reading = slot.reading.as_ref()?;
    let plan = reading.latest.clone()?;
    let turning = store
        .tasks
        .get(task_id)
        .is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running));
    let status = match slot.attempt.as_ref().map(|a| (&a.phase, a.kind)) {
        Some((PlanPhase::Sending, kind)) => PlanStatus::Sending(kind),
        Some((PlanPhase::Accepted, kind)) => PlanStatus::Accepted(kind),
        Some((PlanPhase::Unconfirmed { checked: false }, _)) => PlanStatus::Unconfirmed,
        _ if reading.current().is_some() => PlanStatus::Awaiting {
            decidable: store.plan_decidable(task_id, &plan.plan_id),
        },
        _ => match reading.recorded.filter(|_| turning) {
            Some(recorded) => PlanStatus::Recorded(recorded),
            // Périmée sans tour suivant (remplacée, restaurée, mode changé) : l'explication reste.
            None if slot.notice.is_some() && reading.recorded.is_none() => PlanStatus::Stale,
            None => return None,
        },
    };
    // Une décision enregistrée dont la session démarre n'est pas restée sans suite.
    let starting = turning || matches!(status, PlanStatus::Sending(_) | PlanStatus::Accepted(_));
    Some(PlanView {
        plan,
        status,
        notice: if starting { slot.notice.clone() } else { slot.told() },
    })
}

/// Une version lisible : le début de l'identifiant opaque.
pub fn short_version(plan_id: &str) -> String {
    plan_id
        .strip_prefix("plan-")
        .unwrap_or(plan_id)
        .chars()
        .take(8)
        .collect()
}

/// L'état de la note saisie, en octets UTF-8 comme le Kernel la mesure.
pub fn note_state(note: &str) -> (String, Option<String>) {
    let count = tr_format!("{} / 4,096 bytes", "{} / 4 096 octets", note.len());
    debug_assert_eq!(PLAN_NOTE_LIMIT, 4_096);
    (count, PlanNote::parse(note).err())
}

/// La carte d'une session, avec une vue propre à chaque fenêtre.
pub(super) fn plan_card(task_id: &SharedString, window: &mut Window, cx: &mut App) -> AnyElement {
    let store = AgentsStore::global(cx);
    let key = ElementId::Name(format!("plan-card-{task_id}").into());
    let task = task_id.clone();
    window
        .use_keyed_state(key, cx, |window, cx| PlanCard::new(task, store, window, cx))
        .into_any_element()
}

pub(super) struct PlanCard {
    task_id: SharedString,
    store: Entity<AgentsStore>,
    input: Entity<TextareaState>,
    input_text: SharedString,
    /// La version dont cette vue demande la confirmation du passage en Auto.
    confirming: Option<String>,
    copy: Entity<CopyState>,
    copied: Option<String>,
    expanded: Option<String>,
    saving: Option<String>,
    saved: Option<(String, Result<(), String>)>,
    _subs: Vec<Subscription>,
}

impl PlanCard {
    pub(super) fn new(
        task_id: SharedString,
        store: Entity<AgentsStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_text: SharedString = store.read(cx).plan_note(&task_id).to_string().into();
        let input = cx.new(|cx| {
            let mut field = TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .placeholder(tr(
                    "Revision note (optional)",
                    "Note de révision (facultative)",
                ));
            field.set_value(input_text.clone(), window, cx);
            field
        });
        let copy = copy_state(cx);
        let subs = vec![
            cx.observe(&copy, |_, _, cx| cx.notify()),
            cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                this.sync_input(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_input(cx);
                }
            }),
        ];
        Self {
            task_id,
            store,
            input,
            input_text,
            confirming: None,
            copy,
            copied: None,
            expanded: None,
            saving: None,
            saved: None,
            _subs: subs,
        }
    }

    /// La note du store (autre fenêtre, révision résolue) remplace le champ.
    fn sync_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.store.read(cx).plan_note(&self.task_id).to_string();
        if self.input_text.as_ref() != note {
            self.input_text = note.clone().into();
            if self.input.read(cx).value().as_ref() != note {
                self.input.update(cx, |field, cx| {
                    field.set_value(SharedString::from(note), window, cx)
                });
            }
        }
    }

    fn save_input(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        if text != self.input_text {
            self.input_text = text.clone();
            let task = self.task_id.clone();
            self.store
                .update(cx, |s, cx| s.set_plan_note(&task, text.to_string(), cx));
        }
    }

    fn keep_planning(&mut self, plan_id: String, cx: &mut Context<Self>) {
        self.confirming = None;
        self.save_input(cx);
        let task = self.task_id.clone();
        self.store
            .update(cx, |s, cx| s.keep_planning(&task, &plan_id, cx))
            .detach();
    }

    fn approve(&mut self, plan_id: String, cx: &mut Context<Self>) {
        // Le consentement vaut pour la version confirmée dans cette vue, et une seule fois.
        if self.confirming.take().as_deref() != Some(plan_id.as_str()) {
            return;
        }
        let task = self.task_id.clone();
        self.store
            .update(cx, |s, cx| s.approve_plan(&task, &plan_id, cx))
            .detach();
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        let task = self.task_id.clone();
        self.store
            .update(cx, |s, cx| s.refresh_plan(&task, cx))
            .detach();
    }
}

fn action(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
    disabled: bool,
    th: ThreadTheme,
) -> Button {
    let label = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .flex_none()
        .h(th.rem(1.75))
        .px(px(10.0))
        .rounded(px(7.0))
        .th_role(typography::BUTTON_SM, &th)
        .text_color(if primary {
            th.primary_fg
        } else {
            th.foreground
        })
        .when(primary, |b| b.bg(th.primary))
        .when(!primary, |b| b.bg(th.secondary))
        .when(disabled, |b| b.opacity(0.5))
        .when(!disabled, |b| b.cursor_pointer())
        .focus_visible(move |s| s.shadow(if primary { focus_ring_on_fill(th.ring, th.primary_fg) } else { vec![focus_ring(th.ring)] }))
        .hover(move |s| {
            if primary {
                s.bg(alpha(th.primary, 0.9))
            } else {
                s.bg(th.accent)
            }
        })
        .child(label)
}

/// Un texte de la carte, lu tel quel par les lecteurs d'écran et les tests.
fn label(
    id: &'static str,
    text: impl Into<SharedString>,
    color: impl Into<gpui_kit::Hsla>,
    style: impl FnOnce(gpui_kit::Stateful<gpui_kit::Div>) -> gpui_kit::Stateful<gpui_kit::Div>,
) -> impl IntoElement {
    let text = text.into();
    style(
        div()
            .id(id)
            .role(Role::Label)
            .aria_label(text.clone())
            .text_color(color)
            .child(text),
    )
    .test_support()
}

// Kernel exige un bloc explicite de ces deux moteurs. Pour les autres, la dernière
// réponse peut tenir lieu de plan, même si elle signale simplement un échec.
fn requires_plan_block(engine: &str) -> bool {
    matches!(engine, "codex" | "claude")
}

fn proposal_heading(engine: &str) -> &'static str {
    if requires_plan_block(engine) {
        tr("Proposed plan", "Plan proposé")
    } else {
        tr("Plan mode reply", "Réponse en mode Plan")
    }
}

fn approval_question(engine: &str, note: &str) -> String {
    let question = if requires_plan_block(engine) {
        tr("Switch to Auto and run this version of the plan?", "Passer en Auto et exécuter cette version du plan ?")
    } else {
        tr("Use this reply as the plan and switch to Auto?", "Utiliser cette réponse comme plan et passer en Auto ?")
    };
    if note.trim().is_empty() {
        return question.to_owned();
    }
    let reminder = tr("Your note is not sent with an approval.", "Ta note n’est pas envoyée avec un accord.");
    format!("{question} {reminder}")
}

fn status_text(status: &PlanStatus) -> Option<String> {
    let text = match status {
        PlanStatus::Awaiting { .. } | PlanStatus::Stale => return None,
        PlanStatus::Sending(_) => tr("Sending the decision…", "Envoi de la décision…"),
        PlanStatus::Accepted(PlanDecisionKind::Approve) => tr(
            "Approval received. Execution appears once the next turn starts.",
            "Accord reçu. L’exécution s’affichera au départ du tour suivant.",
        ),
        PlanStatus::Accepted(PlanDecisionKind::KeepPlanning) => tr(
            "Revision received. It appears once the next turn starts.",
            "Révision reçue. Elle s’affichera au départ du tour suivant.",
        ),
        PlanStatus::Unconfirmed => tr(
            "Decision unconfirmed. Check the log before deciding again.",
            "Décision non confirmée. Vérifie le journal avant de décider de nouveau.",
        ),
        PlanStatus::Recorded(PlanRecorded::Approved) => {
            tr("Approved. Running in Auto.", "Approuvé. Exécution en Auto.")
        }
        PlanStatus::Recorded(PlanRecorded::KeptPlanning) => tr(
            "Revision requested. Still in Plan.",
            "Révision demandée. Toujours en Plan.",
        ),
        PlanStatus::Recorded(PlanRecorded::Other) => {
            tr("Another turn has started.", "Un autre tour a commencé.")
        }
    };
    Some(text.to_string())
}

impl Render for PlanCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let Some(view) = plan_view(self.store.read(cx), &self.task_id) else {
            return div().into_any_element();
        };
        let plan_id = view.plan.plan_id.clone();
        let awaiting = matches!(view.status, PlanStatus::Awaiting { .. });
        let decidable = matches!(view.status, PlanStatus::Awaiting { decidable: true });
        if self
            .confirming
            .as_deref()
            .is_some_and(|id| id != plan_id || !decidable)
        {
            self.confirming = None;
        }
        let confirming = self.confirming.is_some();
        let store = self.store.read(cx);
        let session_model = decidable && (confirming
            || store.tasks.get(self.task_id.as_ref()).is_some_and(|t| matches!(t.state, TaskState::Closed | TaskState::Failed))
            || store.pending_engine(&self.task_id).is_some()
            || store.mode_choice.contains_key(self.task_id.as_ref()));
        let note = self.input_text.to_string();
        let (count, note_error) = note_state(&note);
        let heading = proposal_heading(&view.plan.engine);
        let version = tr_format!(
            "Version {} · {} · revision {}",
            "Version {} · {} · révision {}",
            short_version(&plan_id),
            view.plan.engine,
            view.plan.revision.chars().take(7).collect::<String>()
        );
        let keep_id = plan_id.clone();
        let ask_id = plan_id.clone();
        let approve_id = plan_id.clone();
        div()
            .id("plan-proposal")
            .role(Role::Group)
            .aria_label(heading)
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w_0()
            .mb(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .p(px(12.0))
            .gap(px(8.0))
            .th_role(typography::META, &th)
            .text_color(th.muted_fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_none().text_color(th.primary).child(Icon::new(Lucide::ListChecks).with_size(th.rem(0.875))))
                    .child(div().flex_none().text_color(th.foreground).child(heading))
                    .child(label("plan-version", version, th.muted_fg, |d| d.min_w_0().flex_1().truncate()))
                    .children(self.plan_actions(&view.plan, th, cx)),
            )
            .children(self.save_notice(&view.plan, th))
            .child(self.markdown(&view.plan, th, cx))
            .when(awaiting && !requires_plan_block(&view.plan.engine), |d| {
                let check = tr(
                    "Check that the reply contains the plan you want to run before approving it.",
                    "Avant d’approuver, vérifie que la réponse contient le plan que tu veux exécuter.",
                );
                d.child(label("plan-review-reply", check, th.warning, |d| d))
            })
            .when(awaiting, |d| {
                let approve = tr(
                    "Approval switches this session to Auto. The agent can then edit files and run commands without asking.",
                    "Si tu approuves, la session passe en Auto. L’agent pourra modifier des fichiers et lancer des commandes sans demander.",
                );
                let keep = tr(
                    "If you keep planning, the agent receives your note next turn and stays in read-only mode.",
                    "Si tu continues à planifier, l’agent reçoit ta note au tour suivant et reste en lecture seule.",
                );
                d.child(label("plan-effect", format!("{approve}\n{keep}"), th.muted_fg, |d| d))
                .when(session_model, |d| {
                    let hint = tr(
                        "This decision uses the session’s model. Your choices for the next message don’t apply.",
                        "Cette décision utilise le modèle de la session. Tes choix pour le prochain message ne s’appliquent pas.",
                    );
                    d.child(label("plan-session-model", hint, th.muted_fg, |d| d))
                })
                .child(
                    div()
                        .min_w_0()
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(if note_error.is_some() { th.error_fg } else { th.input })
                        .bg(th.background)
                        .px(px(10.0))
                        .py(px(5.0))
                        .text_color(th.foreground)
                        .child(inser_ui::field::flush_textarea(
                            Textarea::new(&self.input).aria_label(tr("Revision note", "Note de révision")).appearance(false).disabled(!decidable),
                            typography::COMPOSER,
                            cx,
                        )),
                )
                .when(!note.is_empty(), |d| {
                    d.child(label("plan-note-count", count, th.muted_fg, |d| d.flex().justify_end().th_role(typography::META.tabular(), &th)))
                })
            })
            .when_some(note_error.clone().filter(|_| awaiting), |d, text| d.child(label("plan-note-error", text, th.error_fg, |d| d)))
            .when_some(status_text(&view.status), |d, text| d.child(label("plan-status", text, th.foreground, |d| d)))
            .when_some(view.notice.clone(), |d, text| d.child(label("plan-notice", text, th.warning, |d| d)))
            .when(confirming, |d| {
                let warning = approval_question(&view.plan.engine, &note);
                d.child(label("plan-consent", warning, th.foreground, |d| d))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(th.border)
                    .when(matches!(view.status, PlanStatus::Unconfirmed), |d| {
                        d.child(action("plan-check", tr("Check the log", "Vérifier le journal"), false, false, th)
                            .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))))
                    })
                    .when(awaiting && !confirming, |d| {
                        d.child(
                            action("plan-keep", tr("Keep planning", "Continuer à planifier"), false, !decidable || note_error.is_some(), th)
                                .on_click(cx.listener(move |this, _, _, cx| this.keep_planning(keep_id.clone(), cx))),
                        )
                        .child(
                            action("plan-approve", tr("Approve and switch to Auto…", "Approuver et passer en Auto…"), true, !decidable, th)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirming = Some(ask_id.clone());
                                    cx.notify();
                                })),
                        )
                    })
                    .when(awaiting && confirming, |d| {
                        d.child(action("plan-cancel", tr("Cancel", "Annuler"), false, false, th)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirming = None;
                                cx.notify();
                            })))
                        .child(
                            action("plan-confirm", tr("Approve and switch to Auto", "Approuver et passer en Auto"), true, !decidable, th)
                                .on_click(cx.listener(move |this, _, _, cx| this.approve(approve_id.clone(), cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
