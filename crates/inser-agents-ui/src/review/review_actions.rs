//! Actions de l'onglet Changements (`review/ReviewActions.tsx`, lot 4, AC-4.3, AC-4.5) : appliquer
//! au projet, revenir à un checkpoint (et annuler ce retour), bifurquer depuis un checkpoint ;
//! publier et rebaser quand leur drapeau est appliqué (V1), sinon une ligne qui le dit et mène à
//! la page « Drapeaux ». Chacune passe par une confirmation qui dit ce qui sera écrit ; refus du
//! harness tel quel et « Réessayer ». Logique : `inser_agents::review::{actions, copy}`.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::base::{Button as DialogButton, FocusTrapElement as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, anchored,
    deferred, div, point, px,
};
use inser_agents::harness::{Changes, TaskState};
use inser_agents::review::actions::{ActionSlot, ReviewActions, UndoOf, slot_of};
use inser_agents::review::copy::{
    Ask, AskContext, FlagState, Workspace, apply_refused, ask_copy_for_rpc, blocked_reason, delivery_note, flag_state, fork_refused, publish_prefix,
};
use inser_agents::review::terminals::TaskTerminals;
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, dialog, dialog_title, focus_ring_bordered, focus_ring_on_fill};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{Tokens, TokensExt};

use crate::widgets::copy::use_copy;
use crate::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone, row_icon_button};

/// US32 · T161 : choisir, relire puis appliquer localement le favori d'une comparaison.
pub mod choice;

/// Icône Lucide `history` (absente du jeu embarqué par gpui-kit) : `rotate-ccw` et ses aiguilles.
const HISTORY_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/></svg>"#;

/// Teinte d'un statut de fichier (`A`, `M`, `D`, `R`).
pub fn status_tone(status: &str, t: &Tokens) -> gpui_kit::Rgba {
    match status {
        "A" => t.git_added,
        "M" => t.git_modified,
        "D" => t.git_deleted,
        "R" => t.git_untracked,
        _ => t.fg_muted,
    }
}

/// L'état d'une tâche tel que `blocked_reason` l'attend (`running`, `starting`…).
pub fn state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Starting => "starting",
        TaskState::Running => "running",
        TaskState::Idle => "idle",
        TaskState::Failed => "failed",
        TaskState::Closed => "closed",
    }
}

/// Le checkpoint choisi : celui demandé s'il existe (0 : le départ), sinon le dernier.
pub fn chosen_turn(turn: Option<i64>, turns: &[i64]) -> i64 {
    match turn {
        Some(t) if t == 0 || turns.contains(&t) => t,
        _ => turns.last().copied().unwrap_or(0),
    }
}

fn extra_consent(ask: &Ask) -> bool {
    matches!(ask, Ask::Publish { allow_tainted: true, .. } | Ask::Rebase { with_conflicts: true })
}

/// Le libellé du bouton de la confirmation : en cours, relecture, « Réessayer » après un refus
/// (sauf s'il a été levé par un choix : publier quand même, poser les conflits), sinon l'action.
pub fn confirm_label(ask: &Ask, slot: &ActionSlot, confirm: &str, busy: &str) -> String {
    if slot.acting {
        busy.into()
    } else if slot.rereading {
        tr("Rechecking status…", "Relecture de l'état…").into()
    } else if slot.error.is_some() && !extra_consent(ask) {
        tr("Retry", "Réessayer").into()
    } else {
        confirm.into()
    }
}

/// « 3 fichiers : », « 1 fichier : », « Aucun fichier. ».
pub fn files_heading(n: usize) -> String {
    match n {
        0 => tr("No files.", "Aucun fichier.").into(),
        1 => tr("1 file:", "1 fichier :").into(),
        n => tr_format!("{n} files:", "{n} fichiers :"),
    }
}

pub struct ReviewActionsView {
    task_id: SharedString,
    store: Entity<AgentsStore>,
    actions: Entity<ReviewActions>,
    /// Le checkpoint choisi dans la liste (`None` : le dernier).
    turn: Option<i64>,
    /// Le dernier checkpoint vu : un nouveau relit la liste.
    seen_checkpoint: Option<Option<String>>,
    dialog: FocusHandle,
    /// « Annuler » : le focus y entre à l'ouverture (`autoFocus` de l'original).
    cancel: FocusHandle,
    branch: Entity<InputState>,
    message: Entity<InputState>,
    /// Une confirmation était ouverte au dernier rendu (le focus y entre à l'ouverture).
    asking: bool,
    extra_consent: bool,
    previous: Option<FocusHandle>,
    /// US32 : le groupe et la tentative de cette session si c'est un essai comparé (lu une fois).
    comparison: Option<Option<(String, String)>>,
    _subs: Vec<Subscription>,
}

impl ReviewActionsView {
    /// Les actions sur les changements de la session (lus dans `AgentsStore::changes`).
    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let store = AgentsStore::global(cx);
        let actions = ReviewActions::global(cx);
        let chosen = inser_agents::review::actions::comparison_apply::ComparisonApply::global(cx);
        // Les drapeaux de livraison, lus à l'ouverture de l'onglet.
        if !store.read(cx).is_bash() {
            store.update(cx, |s, cx| s.load_flags(false, cx)).detach();
        }
        let branch = cx.new(|cx| InputState::new(window, cx).placeholder(task_id.to_lowercase()));
        let message = cx.new(|cx| InputState::new(window, cx).placeholder(tr("The session title", "Le titre de la session")));
        let id = task_id.to_string();
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&actions, |_, _, cx| cx.notify()),
            cx.observe(&chosen, |_, _, cx| cx.notify()),
            cx.subscribe(&branch, {
                let id = id.clone();
                move |this: &mut Self, input, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        this.actions.update(cx, |a, cx| a.edit(&id, Some(value), None, cx));
                    }
                }
            }),
            cx.subscribe(&message, move |this: &mut Self, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.actions.update(cx, |a, cx| a.edit(&id, None, Some(value), cx));
                }
            }),
        ];
        Self {
            task_id,
            store,
            actions,
            turn: None,
            seen_checkpoint: None,
            dialog: cx.focus_handle(),
            cancel: cx.focus_handle(),
            branch,
            message,
            asking: false,
            extra_consent: false,
            previous: None,
            comparison: None,
            _subs: subs,
        }
    }

    fn confirm_dialog(&mut self, ask: &Ask, slot: &ActionSlot, changes: &Changes, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let task = self.task_id.to_string();
        let workspace = slot.workspace.unwrap_or(Workspace::Worktree);
        let writes = matches!(ask, Ask::Restore { .. } | Ask::Undo { .. } | Ask::Rebase { .. });
        let terminals = if writes { TaskTerminals::global(cx).read(cx).terminals_of(&task).len() } else { 0 };
        let rpc = self.store.read(cx).rpc_protocol;
        let copy = ask_copy_for_rpc(ask, AskContext { workspace, repo: &changes.repo, changes: Some(changes), terminals }, rpc);
        let busy = slot.acting || slot.rereading;
        let label = confirm_label(ask, slot, &copy.confirm, &copy.busy);
        let actions = self.actions.clone();
        let close = {
            let actions = actions.clone();
            let task = task.clone();
            move |cx: &mut App| {
                if !busy {
                    actions.update(cx, |a, cx| a.cancel(&task, cx));
                }
            }
        };
        let close_key = close.clone();
        let close_click = close.clone();
        let close_out = close;
        let viewport = window.viewport_size();
        let field_box = |input: &Entity<InputState>, mono: bool| {
            div()
                .control(Control::LG, (28.0, 6.0), cx)
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .border_1()
                .border_color(t.hairline)
                .bg(t.fills().field)
                .px(px(8.0))
                .text_role(if mono { typography::INPUT.mono() } else { typography::INPUT }, cx)
                .text_color(t.fg)
                .child(inser_ui::field::bare_input(input, if mono { typography::INPUT.mono() } else { typography::INPUT }, cx)
                    .aria_label(if mono { tr("Publish branch", "Branche de publication") } else { tr("Commit message", "Message du commit") })
                    .disabled(busy))
        };
        let head = dialog_title(copy.title.clone(), cx).id("review-confirm-title").role(gpui_kit::Role::Heading).aria_label(copy.title.clone());
        let body = div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("review-confirm-body")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .gap(px(8.0))
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_role(typography::DIALOG_DESCRIPTION, cx)
                    .text_color(t.fg_soft)
                    .child(copy.effect.clone())
                    .when(matches!(ask, Ask::Publish { .. }), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(div().w(px(64.0)).flex_none().text_color(t.fg_muted).child(tr("Branch", "Branche")))
                                        .child(
                                            div()
                                                .flex()
                                                .min_w_0()
                                                .flex_1()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_role(typography::INPUT.mono(), cx)
                                                .text_color(t.fg_faint)
                                                .child(publish_prefix(rpc))
                                                .child(field_box(&self.branch, true)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(div().w(px(64.0)).flex_none().text_color(t.fg_muted).child("Message"))
                                        .child(div().min_w_0().flex_1().child(field_box(&self.message, false))),
                                ),
                        )
                    })
                    .when_some(copy.files.clone(), |d, files| {
                        d.child(div().text_color(t.fg_muted).child(files_heading(files.len())))
                            .when(!files.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("review-confirm-files")
                                        .flex()
                                        .flex_col()
                                        .max_h(px(160.0))
                                        .overflow_y_scroll()
                                        .rounded(px(6.0))
                                        .bg(t.panel)
                                        .border_1()
                                        .border_color(t.hairline)
                                        .p(px(6.0))
                                        .text_role(typography::CODE_INLINE, cx)
                                        .children(files.into_iter().map(|f| {
                                            div()
                                                .flex()
                                                .gap(px(8.0))
                                                .child(div().flex_none().text_color(status_tone(&f.status, &t)).child(f.status.clone()))
                                                .child({
                                                    let path: SharedString = f.path.clone().into();
                                                    div()
                                                        .id(SharedString::from(format!("review-confirm-path-{}", f.path)))
                                                        .min_w_0()
                                                        .truncate()
                                                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(path.clone(), w, cx))
                                                        .child(f.path)
                                                })
                                        })),
                                )
                            })
                            .when(changes.truncated, |d| {
                                d.child(div().text_color(t.fg_faint).child(
                                    tr(
                                        "termorcharness truncated the diff. This file list may omit other files that will be written.",
                                        "Liste tirée du diff, tronqué par termorcharness : d'autres fichiers peuvent être écrits.",
                                    ),
                                ))
                            })
                    })
                    .child(div().flex().flex_col().pl(px(8.0)).text_color(t.fg_muted).children(copy.details.iter().map(|d| {
                        div().flex().gap(px(8.0)).child("•").child(div().min_w_0().child(d.clone()))
                    })))
                    .when_some(slot.error.clone(), |d, error| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .text_color(t.diag_error)
                                .child(div().mt(px(2.0)).flex_none().child(Icon::new(Lucide::CircleAlert).with_size(px(14.0))))
                                .child(div().id("review-confirm-error").role(gpui_kit::Role::Label).aria_label(error.text.clone()).min_w_0().child(error.text)),
                        )
                    }),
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
                        DialogButton::new("review-cancel")
                            .accessibility_label(tr("Cancel", "Annuler"))
                            .track_focus(&self.cancel)
                            .disabled(busy)
                            .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                            .control(Control::LG, (28.0, 6.0), cx)
                            .border_1()
                            .border_color(t.hairline)
                            .px(px(12.0))
                            .text_color(t.fg_soft)
                            .when(busy, |d| d.opacity(0.5))
                            .when(!busy, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                            .on_click(move |_, _, cx| close_click(cx))
                            .child(tr("Cancel", "Annuler")),
                    )
                    .child(
                        DialogButton::new("review-do")
                            .accessibility_label(label.clone())
                            .disabled(busy)
                            .focus_visible(move |d| d.shadow(focus_ring_on_fill(t.accent, t.chrome)))
                            .control(Control::LG, (28.0, 6.0), cx)
                            .bg(t.fg)
                            .px(px(12.0))
                            .font_weight(typography::BUTTON_PRIMARY.rendered_weight())
                            .text_color(t.chrome)
                            .when(busy, |d| d.opacity(0.6))
                            .when(!busy, |d| {
                                let (actions, task) = (actions.clone(), task.clone());
                                d.cursor_pointer().hover(move |s| s.bg(t.fg_soft)).on_click(move |_, _, cx| {
                                    actions.update(cx, |a, cx| a.confirm(&task, cx)).detach();
                                })
                            })
                            .child(label),
                    ),
            );
        let dialog = dialog(head, body, cx)
            .id("review-confirm")
            .role(gpui_kit::Role::Dialog)
            .aria_label(copy.title)
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .key_context("AgentsOverlay")
            .track_focus(&self.dialog)
            .tab_stop(false)
            .w(px(480.0_f32.min(f32::from(viewport.width) - 32.0)))
            .max_h(viewport.height - px(64.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                // AgentsOverlay bloque les raccourcis du fond. Les caractères doivent encore
                // atteindre les champs Branche et Message via la saisie de texte de GPUI.
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close_key(cx);
                }
            })
            .focus_trap("review-confirm-trap", &self.dialog);
        // Le voile : un clic dehors ferme (sauf pendant l'action).
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id("review-confirm-veil")
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        close_out(cx);
                    })
                    .child(dialog),
            ),
        )
        .with_priority(3)
        .into_any_element()
    }
}

impl Render for ReviewActionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let task = self.task_id.to_string();
        // US32 : un essai comparé s'applique depuis sa comparaison, jamais par `harness_apply_changes`.
        if self.comparison.is_none() && self.store.read(cx).tasks.contains_key(&task) {
            self.comparison = Some(self.store.read(cx).comparison_of_task(&task, cx));
        }
        let trial = self.comparison.clone().flatten();
        let trial_line = trial.as_ref().map(|(group, attempt)| choice::trial_line(group, attempt, cx));
        let store = self.store.read(cx);
        if store.is_bash() {
            return div().into_any_element();
        }
        let Some(changes) = store.changes.get(&task).and_then(|c| c.data()).map(inser_agents::derive::changes_summary) else {
            return div().into_any_element();
        };
        let state = store.tasks.get(&task).map(|v| state_name(v.state));
        let cards = store.pending_requests(&task);
        let flags = store.flags.flags.clone();
        let slot = slot_of(&self.actions.read(cx).slots, &task).clone();
        // Checkpoints relus quand le dernier change (fin de tour, retour, application).
        if self.seen_checkpoint.as_ref() != Some(&changes.checkpoint) {
            self.seen_checkpoint = Some(changes.checkpoint.clone());
            let task = task.clone();
            self.actions.update(cx, |a, cx| a.load(&task, cx)).detach();
        }
        // Confirmation ouverte : le focus y entre ; une publication reprend ses champs.
        let asking = slot.ask.is_some();
        if asking && !self.asking {
            self.previous = window.focused(cx);
            if let Some(Ask::Publish { branch, message, .. }) = &slot.ask {
                let (b, m) = (branch.clone(), message.clone());
                self.branch.update(cx, |i, cx| i.set_value(b, window, cx));
                self.message.update(cx, |i, cx| i.set_value(m, window, cx));
            }
        }
        // Après un refus demandant un nouveau consentement, une Entrée répétée ne
        // doit ni forcer une publication ni déposer des conflits dans le dossier.
        let extra = slot.ask.as_ref().is_some_and(extra_consent);
        if asking && (!self.asking || !self.dialog.is_rendered(window) || (extra && !self.extra_consent)) {
            window.focus(&self.cancel, cx);
        } else if !asking && self.asking {
            // Une réussite peut arriver après un changement de volet. Ne pas reprendre
            // le focus à la session que l'utilisateur consulte alors.
            if let Some(from) = self.previous.take()
                && self.dialog.contains_focused(window, cx)
                && from.is_rendered(window)
            {
                window.focus(&from, cx);
            }
        }
        self.asking = asking;
        self.extra_consent = extra;

        let publish = flag_state(flags.as_deref(), "changes.publish");
        let rebase = flag_state(flags.as_deref(), "changes.rebase");
        let blocked = blocked_reason(state, cards, slot.acting);
        let turns = slot.checkpoints.clone().unwrap_or_default();
        let chosen = chosen_turn(self.turn, &turns);
        let trial_refusal = trial.is_some().then(inser_agents::review::actions::comparison_trial_refusal);
        let no_apply = trial_refusal.or(apply_refused(slot.workspace)).map(str::to_string).or_else(|| {
            changes.checkpoint.is_none().then(|| tr(
                "Nothing to apply. The session hasn’t changed any files yet.",
                "Rien à appliquer : la session n'a encore rien changé.",
            ).to_string())
        });
        let no_fork = fork_refused(slot.workspace);
        // Publier et rebaser : une session en worktree seulement, et le drapeau appliqué.
        let delivery = slot.workspace == Some(Workspace::Worktree);
        let no_publish = (changes.checkpoint.is_none() || changes.files.is_empty()).then_some(tr(
            "Nothing to publish. The session hasn’t changed any files yet.",
            "Rien à publier : la session n'a encore rien changé.",
        ));
        let note = if delivery { delivery_note(publish, rebase) } else { None };
        let actions = self.actions.clone();
        let open = move |ask: Ask| {
            let (actions, task) = (actions.clone(), task.clone());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| actions.update(cx, |a, cx| a.open(&task, ask.clone(), cx))
        };
        let title = |reason: Option<&str>, default: &str| SharedString::from(reason.unwrap_or(default).to_string());
        let mut options = vec![SelectOption::new("0", tr("Start", "Départ"))];
        options.extend(turns.iter().rev().map(|t| SelectOption::new(t.to_string(), tr_format!("Turn {t}", "Tour {t}"))));

        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .when(!matches!(slot.workspace, Some(Workspace::Folder | Workspace::None)), |d| {
                d.child(
                    Button::new("review-apply")
                        .tone(Tone::Raised)
                        .icon(Lucide::FolderInput)
                        .label(tr("Apply to project…", "Appliquer au projet…"))
                        .disabled(blocked.is_some() || no_apply.is_some())
                        .title(title(blocked.or(no_apply.as_deref()), tr("Write changes to the project without committing", "Écrire les changements dans le projet, sans commit")))
                        .on_click(open(Ask::Apply)),
                )
            })
            .when(delivery && publish == FlagState::On, |d| {
                d.child(
                    Button::new("review-publish")
                        .icon(Lucide::CloudUpload)
                        .label(tr("Publish…", "Publier…"))
                        .disabled(blocked.is_some() || no_publish.is_some())
                        .title(title(blocked.or(no_publish), tr(
                            "Commit on a new branch, push it to origin, then open a draft pull request",
                            "Un commit sur une nouvelle branche poussée sur origin, puis une pull request en brouillon",
                        )))
                        .on_click(open(Ask::Publish { branch: String::new(), message: String::new(), allow_tainted: false })),
                )
            })
            .when(delivery && rebase == FlagState::On, |d| {
                d.child(
                    Button::new("review-rebase")
                        .icon(Lucide::GitMerge)
                        .label(tr("Rebase…", "Rebaser…"))
                        .disabled(blocked.is_some())
                        .title(title(blocked, tr("Replay changes on the project’s current commit", "Rejouer les changements sur le commit actuel du projet")))
                        .on_click(open(Ask::Rebase { with_conflicts: false })),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .text_color(t.fg_muted)
                    .child("Checkpoint")
                    .child(FieldSelect::new("review-checkpoint", options, Some(chosen.to_string().into()), cx.listener(|this, value: &SharedString, _, cx| {
                        this.turn = value.parse().ok();
                        cx.notify();
                    })).name("Checkpoint").width(px(110.0)).compact()),
            )
            .child(
                Button::new("review-restore")
                    .name(tr("Restore…", "Restaurer…"))
                    .child(Icon::default().data(HISTORY_SVG.as_bytes()).with_size(px(13.0)))
                    .child(tr("Restore…", "Restaurer…"))
                    .disabled(blocked.is_some())
                    .title(title(blocked, tr("Restore the session folder to this checkpoint", "Ramener le dossier de la session à ce checkpoint")))
                    .on_click(open(Ask::Restore { turn: chosen })),
            )
            .when(no_fork.is_none(), |d| {
                d.child(
                    Button::new("review-fork")
                        .icon(Lucide::GitFork)
                        .label(tr("Fork…", "Bifurquer…"))
                        .disabled(blocked.is_some())
                        .title(title(blocked, tr("Start a new session from this checkpoint", "Une nouvelle session depuis ce checkpoint")))
                        .on_click(open(Ask::Fork { turn: chosen })),
                )
            });

        let notice = slot.notice.clone().map(|notice| {
            let (actions, task) = (self.actions.clone(), self.task_id.to_string());
            let undo = slot.undo.clone();
            let rebase_undo = slot.undo_of == UndoOf::Rebase;
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(t.fg_soft)
                        .child(div().flex_none().text_color(t.git_added).child(Icon::new(Lucide::CircleCheck).with_size(px(13.0))))
                        .child(div().id("review-notice").role(gpui_kit::Role::Label).aria_label(notice.clone()).min_w_0().flex_1().child(notice))
                        .when_some(undo, |d, backup| {
                            d.child(
                                Button::new("review-undo")
                                    .label(if rebase_undo { tr("Undo rebase…", "Annuler le rebase…") } else { tr("Undo restore…", "Annuler la restauration…") })
                                    .disabled(blocked.is_some())
                                    .when_some(blocked, |b, r| b.title(r))
                                    .on_click(open(Ask::Undo { backup, rebase: rebase_undo })),
                            )
                        })
                        .child(row_icon_button("review-dismiss", Lucide::X, tr("Dismiss", "Masquer"), false, move |_, _, cx| {
                            actions.update(cx, |a, cx| a.dismiss_notice(&task, cx))
                        }, cx)),
                )
                .when_some(slot.link.clone(), |d, (label, url)| d.child(CopyLink { label: label.into(), url: url.into() }))
                .when_some(slot.warning.clone(), |d, warning| {
                    d.child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .text_color(t.diag_warning)
                            .child(div().mt(px(2.0)).flex_none().child(Icon::new(Lucide::TriangleAlert).with_size(px(13.0))))
                            .child(div().id("review-warning").role(gpui_kit::Role::Label).aria_label(warning.clone()).min_w_0().child(warning)),
                    )
                })
        });

        let dialog = slot.ask.clone().map(|ask| self.confirm_dialog(&ask, &slot, &changes, window, cx));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.0))
            .border_b_1()
            .border_color(t.divider)
            .px(px(12.0))
            .py(px(8.0))
            .text_size(typography::scaled(size::XS, cx))
            .child(row)
            .children(trial_line)
            .when_some(note, |d, note| {
                let task = self.task_id.clone();
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(t.fg_muted)
                        .child(div().id("review-note").role(gpui_kit::Role::Label).aria_label(note.clone()).min_w_0().flex_1().child(note))
                        .child(Button::new("review-flags").tone(Tone::Ghost).icon(Lucide::ArrowUpRight).label(tr("Flags", "Drapeaux")).on_click(move |_, _, cx| {
                            crate::open_development(Some(&task), cx);
                        })),
                )
            })
            .when_some(slot.checkpoints_error.clone(), |d, e| {
                let unreadable = tr_format!("Unable to read checkpoints · {e}", "Checkpoints illisibles : {e}");
                d.child(div().id("review-checkpoints-error").role(gpui_kit::Role::Label).aria_label(unreadable.clone()).text_color(t.diag_error).child(unreadable))
            })
            .children(notice)
            .children(dialog)
            .into_any_element()
    }
}

/// Une adresse donnée par le harness, en mono, copiée d'un clic (inser n'ouvre pas de navigateur).
#[derive(IntoElement)]
struct CopyLink {
    label: SharedString,
    url: SharedString,
}

impl gpui_kit::RenderOnce for CopyLink {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let copy = use_copy("review-link-copy", window, cx);
        let copied = copy.read(cx).copied();
        let url = self.url.clone();
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .pl(px(19.0))
            .child(
                div()
                    .id("review-link-url")
                    .role(gpui_kit::Role::Label)
                    .aria_label(self.url.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_role(typography::CODE_INLINE, cx)
                    .text_color(t.fg_muted)
                    .child(self.url.clone()),
            )
            .child(row_icon_button(
                "review-link",
                if copied { Lucide::Check } else { Lucide::Copy },
                if copied { SharedString::from(tr("Link copied", "Adresse copiée")) } else { self.label },
                false,
                move |_, _, cx| copy.update(cx, |c, cx| c.copy(&url, cx)),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AnyWindowHandle, Bounds, Focusable, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{ChangesSlot, HarnessLink};
    use serde_json::json;

    const ID: &str = "desk-revue";

    fn panel(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ReviewActionsView>, MockHarness) {
        let pair = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            let mock = MockHarness::new(MockOptions::instant());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.tasks.insert(ID.into(), serde_json::from_value(json!({
                    "taskId": ID, "repo": "/projet", "engine": "codex", "state": "idle"
                })).unwrap());
                let data = serde_json::from_value(json!({
                    "state": "ready", "repo": "/projet", "base": "origine", "checkpoint": "après"
                })).unwrap();
                s.changes.insert(ID.into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
                ..Default::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ReviewActionsView::new(ID, w, cx))).unwrap();
            (window, view, mock)
        });
        cx.run_until_parked();
        pair
    }

    #[gpui_kit::test]
    fn les_drapeaux_de_la_revue_detachee_s_ouvrent_dans_la_principale(cx: &mut TestAppContext) {
        use inser_agents::harness::{FlagSource, FlagStage, FlagView};
        use inser_agents::settings::pages::{NamedPage, SettingsPage};

        let (window, _, _) = panel(cx);
        let store = cx.update(AgentsStore::global);
        let (main, _events) = crate::main_activations(&store, cx);
        store.update(cx, |s, cx| {
            s.logs.entry(ID.into()).or_default().loaded = true;
            s.flags.flags = Some(vec![FlagView {
                name: "changes.publish".into(), summary: String::new(), stage: FlagStage::Experimental,
                source: FlagSource::Default, next: false, on: false, settable: true,
            }]);
            assert!(s.detach_session(ID, cx));
        });
        cx.update_window(window, |_, w, cx| {
            ReviewActions::global(cx).update(cx, |a, cx| {
                a.slots.entry(ID.into()).or_default().workspace = Some(Workspace::Worktree);
                cx.notify();
            });
            w.render_frame(cx);
            w.click("review-flags", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(main.get(), 1);
        assert!(store.read_with(cx, |s, _| s.is_detached(ID) && s.settings_page == SettingsPage::Named(NamedPage::Flags)));
    }

    #[gpui_kit::test]
    fn confirmation_au_clavier_et_retour_au_bouton_d_origine(cx: &mut TestAppContext) {
        let (window, _, mock) = panel(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("tab", cx);
            let from = w.focused(cx).expect("bouton Appliquer");
            w.press("enter", cx);
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            assert!(w.context_stack().iter().any(|c| c.contains("AgentsOverlay")));
            w.press("tab", cx);
            assert_eq!(w.find("review-do").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            w.press("shift-tab", cx);
            assert_eq!(w.find("review-do").focused(), Some(true));
            w.press("escape", cx);
            assert!(from.is_focused(w));
            assert!(w.try_find("review-do").is_none());
            assert!(!w.context_stack().iter().any(|c| c.contains("AgentsOverlay")));
            // Une deuxième Entrée après l'ouverture annule, même pour une restauration.
            w.click("review-restore", cx);
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            w.press("enter", cx);
            assert!(w.try_find("review-do").is_none());
        }).unwrap();
        cx.run_until_parked();
        assert!(mock.calls_to("harness_apply_changes").is_empty());
        assert!(mock.calls_to("harness_restore_checkpoint").is_empty());
    }

    #[gpui_kit::test]
    fn publication_tab_parcourt_les_champs_sans_quitter_la_confirmation(cx: &mut TestAppContext) {
        let (window, view, mock) = panel(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("tab", cx);
            let from = w.focused(cx).expect("bouton de départ");
            let actions = ReviewActions::global(cx);
            actions.update(cx, |a, cx| a.open(ID, Ask::Publish {
                branch: String::new(), message: String::new(), allow_tainted: false,
            }, cx));
            w.render_frame(cx);
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("review-do").focused(), Some(true));
            w.press("tab", cx);
            assert!(view.read(cx).branch.focus_handle(cx).is_focused(w));
            w.input("ma-branche", cx);
            w.press("tab", cx);
            assert!(view.read(cx).message.focus_handle(cx).is_focused(w));
            w.input("Ma modification", cx);
            assert_eq!(view.read(cx).branch.read(cx).value().as_ref(), "ma-branche");
            assert_eq!(view.read(cx).message.read(cx).value().as_ref(), "Ma modification");
            assert!(w.context_stack().iter().any(|c| c.contains("AgentsOverlay")));
            w.press("tab", cx);
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            w.press("escape", cx);
            assert!(from.is_focused(w));
        }).unwrap();
        cx.run_until_parked();
        assert!(mock.calls_to("harness_publish_changes").is_empty());
    }

    #[gpui_kit::test]
    fn poser_les_conflits_exige_un_second_choix_explicite(cx: &mut TestAppContext) {
        let (window, _, mock) = panel(cx);
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, _| s.rpc_protocol = Some(4)));
        mock.set_override("harness_rebase_task", Some(std::sync::Arc::new(|_, _| Box::pin(async {
            Err(format!("conflicts between the task and the project's commit 8fa61b2 in: src/a.rs. Nothing changed. \
                To put them in the task's folder and have a turn resolve them: orcharness-kernel task rebase {ID} --with-conflicts"))
        }))));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            ReviewActions::global(cx).update(cx, |a, cx| a.open(ID, Ask::Rebase { with_conflicts: false }, cx));
            w.render_frame(cx);
            w.press("tab", cx);
            assert_eq!(w.find("review-do").focused(), Some(true));
            w.press("enter", cx);
            assert_eq!(w.find("review-do").disabled(), Some(true));
            w.press("escape", cx);
            assert!(w.try_find("review-do").is_some());
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("review-do").label(), Some("Mark conflicts in the session"));
            assert_eq!(w.find("review-cancel").focused(), Some(true));
            w.press("enter", cx);
            assert!(w.try_find("review-do").is_none());
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_rebase_task").len(), 1);
    }

    #[test]
    fn checkpoint_choisi() {
        assert_eq!(chosen_turn(None, &[1, 2, 3]), 3);
        assert_eq!(chosen_turn(Some(2), &[1, 2, 3]), 2);
        assert_eq!(chosen_turn(Some(0), &[1, 2]), 0);
        assert_eq!(chosen_turn(Some(9), &[1, 2]), 2);
        assert_eq!(chosen_turn(None, &[]), 0);
    }

    #[test]
    fn libelle_de_confirmation() {
        let mut slot = ActionSlot::default();
        assert_eq!(confirm_label(&Ask::Apply, &slot, "Appliquer", "Application…"), "Appliquer");
        slot.error = Some(inser_agents::review::actions::ActionError { text: "non".into(), lost: false });
        assert_eq!(confirm_label(&Ask::Apply, &slot, "Appliquer", "Application…"), "Retry");
        // Refus levé par un choix : le bouton dit ce choix.
        let lifted = Ask::Publish { branch: String::new(), message: String::new(), allow_tainted: true };
        assert_eq!(confirm_label(&lifted, &slot, "Publier quand même", "…"), "Publier quand même");
        slot.rereading = true;
        assert_eq!(confirm_label(&Ask::Apply, &slot, "Appliquer", "…"), "Rechecking status…");
        slot.acting = true;
        assert_eq!(confirm_label(&Ask::Apply, &slot, "Appliquer", "Application…"), "Application…");
    }

    fn us32_settle(cx: &mut TestAppContext, mock: &MockHarness) {
        for _ in 0..12 {
            cx.run_until_parked();
            cx.executor().advance_clock(std::time::Duration::from_millis(5));
            mock.settle();
            cx.run_until_parked();
        }
    }

    /// US32 · T161 : l'onglet Changements d'un essai comparé dit son statut, mène à la
    /// comparaison et ne propose pas « Appliquer au projet » (`harness_apply_changes`).
    #[gpui_kit::test]
    async fn us32_essai_compare_statut_acces_a_la_comparaison_sans_appliquer(cx: &mut TestAppContext) {
        use inser_agents::harness::PermissionMode;
        use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, DoubleHost, install_double};
        use inser_agents::new_session::comparison::{ComparisonRequest, VariantChoice};
        use inser_agents::review::actions::comparison_apply::ComparisonApply;
        use inser_agents::review::missions::proofs::ComparisonProofs;
        use inser_core::i18n::{Language, with_language};

        let mock = MockHarness::new(MockOptions { seed: Some(7), ..MockOptions::instant() });
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            crate::init(cx);
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let d = DoubleHost::new("/synth/us32/copies");
            d.add_repo("/synth/us32/projet", "c0ffee1234567890", Some("main"), &[]);
            install_double(cx, d, Some(DOUBLE_TRIGGER_VALUE)).expect("double sur le harness simulé");
            store
        });
        let t = store.update(cx, |s, cx| s.connect(cx));
        us32_settle(cx, &mock);
        t.await;
        let choice = |e: &str, m: Option<&str>| VariantChoice { engine: e.into(), model: m.map(Into::into), ..Default::default() };
        let request = ComparisonRequest {
            repo: Some("/synth/us32/projet".into()),
            consigne: "Corrige le filtre des sessions fermées.".into(),
            pieces: vec![],
            variants: vec![choice("claude", Some("claude-opus-5-5")), choice("codex", None), choice("claude", Some("claude-sonnet-5"))],
            mode: PermissionMode::Auto,
        };
        let t = store.update(cx, |s, cx| s.prepare_comparison(request.clone(), "d32-ui", cx));
        us32_settle(cx, &mock);
        let shown = t.await;
        let t = store.update(cx, |s, cx| s.start_comparison(shown, request, cx));
        us32_settle(cx, &mock);
        let group = t.await.expect("groupe démarré");
        us32_settle(cx, &mock);
        let b = group.started_tasks()[1].clone();
        let t = store.update(cx, |s, cx| s.load_changes(&b, cx));
        us32_settle(cx, &mock);
        t.await;
        let attempt = group.attempt_of_task(&b).unwrap().attempt_id.clone();
        let chosen = cx.update(ComparisonApply::global);
        chosen.update(cx, |a, cx| a.select(&group.group_id, &attempt, 0, cx)).expect("favori");
        let window = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(480.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ReviewActionsView::new(b.clone(), w, cx))).unwrap().0
        });
        us32_settle(cx, &mock);
        let calls = mock.calls_to("harness_apply_changes").len();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let line = w.find("review-comparison").label().unwrap_or_default().to_string();
            assert!(line.starts_with("Trial of a comparison · favorite. Choose, review and apply it from the comparison"), "{line}");
            assert!(w.try_find("review-apply").is_none_or(|b| b.disabled() == Some(true)), "« Appliquer au projet » n'est pas proposé");
            w.click("review-comparison-open", cx);
            with_language(Language::French, || {
                w.render_frame(cx);
                let line = w.find("review-comparison").label().unwrap_or_default().to_string();
                assert!(line.starts_with("Essai d’une comparaison · favori."), "{line}");
                assert_eq!(w.find("review-comparison-open").label().unwrap_or_default().to_string(), "Ouvrir la comparaison");
            });
        })
        .unwrap();
        us32_settle(cx, &mock);
        cx.update(|cx| assert_eq!(ComparisonProofs::global(cx).read(cx).shown(), Some(group.group_id.as_str())));
        assert_eq!(mock.calls_to("harness_apply_changes").len(), calls);
    }

    #[test]
    fn etats_et_titres() {
        assert_eq!(state_name(TaskState::Running), "running");
        assert_eq!(blocked_reason(Some(state_name(TaskState::Starting)), 0, false), Some("The agent is working. Wait for the turn to finish."));
        assert_eq!(files_heading(0), "No files.");
        assert_eq!(files_heading(1), "1 file:");
        assert_eq!(files_heading(4), "4 files:");
    }
}
