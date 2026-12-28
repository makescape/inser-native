//! Plateau de la file d'attente (`thread/QueueTray.tsx`, lot 3, AC-3.2 et AC-3.3), posé au-dessus
//! du compositeur : les messages écrits pendant un tour, dans leur ordre de départ, et ceux dont le
//! sort n'est pas sûr. Monter, modifier, envoyer maintenant, supprimer ; « Reprendre » quand la file
//! est suspendue (Stop, échec, archivage) ou la session fermée. Un message incertain n'est jamais
//! renvoyé seul : « Vérifier » lit le journal du harness, « Renvoyer » le renvoie sous la même clé.
//!
//! Un relais confirmé (US51) dit sa destination sur sa ligne, une adresse masquée comme dans
//! l'aperçu. Incertain, il n'offre que « Vérifier » et « Retirer » jusqu'à ce que le journal
//! établisse son absence ; chaque retour sur la session relance cette vérification. La pause d'un
//! relais se dit sans parler d'échec, même sur une file vide pendant un tour, avec « Reprendre ».

use std::cell::Cell;
use std::time::Duration;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_agents::compose::notes::sent::{SentNote, split_notes};
use inser_agents::compose::queue::{Hold, KEPT_PAUSE, QueueState, QueuedMessage, SessionQueue, held};
use inser_agents::harness::TaskState;
use inser_agents::review::actions::correction::{queue_review, queued_notice};
use inser_agents::store::{AgentsStore, QueuedSteer, mask_account};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_SANS;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _};

/// Guider le tour en cours (US01) : la barre posée en tête du plateau.
pub mod steer;
pub use steer::{ComposerActions, ComposerChoice};

const ROW_REM: f32 = 1.75;
const HEADER_REM: f32 = 1.5;

/// Libellé de l'état d'un message en file.
pub fn state_label(state: QueueState) -> &'static str {
    match state {
        QueueState::Waiting => tr("Waiting", "En attente"),
        QueueState::Flying => tr("Sending…", "Envoi…"),
        QueueState::Guiding { .. } => tr("Guidance", "Guidage"),
        QueueState::Uncertain => tr("Unconfirmed", "Incertain"),
        QueueState::Absent => tr("Not received", "Non reçu"),
    }
}

/// Aide (info-bulle) de l'état d'un message en file.
pub fn state_help(state: QueueState) -> &'static str {
    match state {
        QueueState::Waiting => tr("When the queue is active, messages are sent one per turn.", "Quand la file est active, les messages partent à raison d’un par tour."),
        QueueState::Flying => tr("Sent. Waiting for the harness to respond.", "Envoyé : en attente de la réponse du harness."),
        QueueState::Guiding { .. } => tr("Reserved for guidance. This message will not start a new turn.",
            "Réservé au guidage. Ce message ne lancera pas un nouveau tour."),
        QueueState::Uncertain => tr(
            "The harness response was lost. It may have received this message. It won’t be sent again automatically.",
            "La réponse du harness s'est perdue : il l'a peut-être reçu. Rien n'est renvoyé seul.",
        ),
        QueueState::Absent => tr("The harness log has no record of this message. Select “Resend” to send it again.", "Le journal du harness ne l'a pas : « Renvoyer » le renvoie."),
    }
}

/// Pourquoi la file ne part pas seule ; `None` : elle part seule.
pub fn queue_status(q: &SessionQueue, state: TaskState) -> Option<&'static str> {
    queue_status_for(q, state, false)
}

fn queue_status_for(q: &SessionQueue, state: TaskState, bash: bool) -> Option<&'static str> {
    if q.guiding() {
        return Some(tr("Queue paused for guidance", "File suspendue pendant le guidage"));
    }
    if let Some(notice) = q.items.iter().find_map(queued_notice) {
        return Some(notice);
    }
    let unconfirmed = q.items.iter().any(|m| matches!(m.state, QueueState::Uncertain | QueueState::Absent));
    if bash && unconfirmed {
        return Some(tr(
            "Bash didn’t confirm delivery. Check the thread. “Edit” moves the message to your draft.",
            "Envoi non confirmé par Bash. Vérifie le fil. « Modifier » remet le message dans le brouillon.",
        ));
    }
    match q.hold {
        Some(Hold::Stopped) => return Some(tr("Queue paused after a stop", "File suspendue après un arrêt")),
        Some(Hold::Failed) => return Some(tr("Queue paused after a failure", "File suspendue après un échec")),
        None => {}
    }
    if unconfirmed {
        return Some(tr("Queue paused until message delivery is confirmed", "Un message dont le sort n'est pas sûr retient la file"));
    }
    // Une pause encore détenue par un aperçu peut aussi être levée par « Annuler ».
    match q.relay_pause {
        Some(KEPT_PAUSE) => return Some(tr("Queue paused until “Resume”", "File en pause jusqu’à « Reprendre »")),
        Some(_) => return Some(tr("Queue paused", "File en pause")),
        None => {}
    }
    match state {
        TaskState::Closed => Some(tr("Session closed. Select “Resume” to reopen it.", "Session fermée : « Reprendre » la rouvre")),
        TaskState::Failed => Some(tr("Session failed. Select “Resume” to reopen it.", "Session en échec : « Reprendre » la rouvre")),
        _ => None,
    }
}

/// La destination confirmée d'un relais, telle que sa ligne la dit : chaque partie qui est une
/// adresse est masquée comme dans l'aperçu (un ancien fichier peut la garder en clair).
pub fn destination_label(m: &QueuedMessage) -> Option<String> {
    m.confirmed_to.as_ref().map(|to| {
        let label = to.label.split(" · ").map(mask_account).collect::<Vec<_>>().join(" · ");
        tr_format!("To {}", "Vers {}", label)
    })
}

/// L'aide d'une ligne : son état, le motif de son refus, puis ce que la vérification au journal
/// n'a pu trancher, chacun lisible.
pub fn row_help(m: &QueuedMessage, state: QueueState) -> String {
    [Some(state_help(state)), m.reason.as_deref(), m.check.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n")
}

/// Ce qu'une ligne montre : la première ligne du texte, sinon les noms des fichiers ; puis ses remarques de
/// revue, comme leurs puces dans le fil.
pub fn row_text(m: &QueuedMessage) -> String {
    let (text, notes) = split_notes(&m.text);
    let first = text.trim().split('\n').next().unwrap_or("").to_string();
    let first = if first.is_empty() { m.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ") } else { first };
    let notes = notes.iter().map(SentNote::label).collect::<Vec<_>>().join(", ");
    [first, notes].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Les actions d'une ligne, dans l'ordre (pur).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    MoveUp,
    Edit,
    Guide,
    SendNow,
    Check,
    Resend,
    Remove,
}

impl RowAction {
    pub fn label(self, state: QueueState, turning: bool) -> &'static str {
        match self {
            Self::MoveUp => tr("Move up", "Monter"),
            Self::Edit => tr("Edit in composer", "Modifier (revient dans le champ)"),
            Self::Guide => tr("Guide this turn", "Guider ce tour"),
            Self::SendNow if turning => tr("Send now and stop the current turn", "Envoyer maintenant : arrête le tour en cours"),
            Self::SendNow => tr("Send now", "Envoyer maintenant"),
            Self::Check => tr("Check harness log", "Vérifier au journal du harness"),
            Self::Resend => tr("Resend with the same key to prevent duplicates", "Renvoyer (même clé : jamais reçu deux fois)"),
            Self::Remove if state == QueueState::Uncertain => tr("Remove (may already have been received)", "Retirer (il a peut-être été reçu)"),
            Self::Remove => tr("Delete", "Supprimer"),
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Self::MoveUp => Lucide::ArrowUp,
            Self::Edit => Lucide::Pencil,
            Self::Guide => Lucide::CornerDownRight,
            Self::SendNow => Lucide::CornerDownLeft,
            Self::Check => Lucide::RefreshCw,
            Self::Resend => Lucide::RotateCcw,
            Self::Remove => Lucide::Trash,
        }
    }
}

/// Les actions offertes pour un message.
pub fn row_actions(state: QueueState, can_move_up: bool) -> Vec<RowAction> {
    row_actions_for(state, can_move_up, false, false)
}

/// `relay` : un relais confirmé pour une destination (`confirmedTo`).
fn row_actions_for(state: QueueState, can_move_up: bool, bash: bool, relay: bool) -> Vec<RowAction> {
    offered_actions(state, can_move_up, bash, relay, false)
}

fn offered_actions(state: QueueState, can_move_up: bool, bash: bool, relay: bool, guide: bool) -> Vec<RowAction> {
    if matches!(state, QueueState::Guiding { .. }) { return Vec::new() }
    if bash && matches!(state, QueueState::Uncertain | QueueState::Absent) {
        return vec![RowAction::Edit, RowAction::Remove];
    }
    // Peut-être reçu : le moteur du fil a peut-être changé. Relire avant tout nouvel essai.
    if relay && state == QueueState::Uncertain {
        return vec![RowAction::Check, RowAction::Remove];
    }
    let mut out = vec![];
    if can_move_up {
        out.push(RowAction::MoveUp);
    }
    if matches!(state, QueueState::Waiting | QueueState::Absent) {
        out.push(RowAction::Edit);
    }
    if state == QueueState::Waiting {
        if guide && !relay { out.push(RowAction::Guide); }
        out.push(RowAction::SendNow);
    }
    if state == QueueState::Uncertain {
        out.push(RowAction::Check);
    }
    if matches!(state, QueueState::Uncertain | QueueState::Absent) {
        out.push(RowAction::Resend);
    }
    if state != QueueState::Flying {
        out.push(RowAction::Remove);
    }
    out
}

/// Bouton icône du fil (« th-btn-icon-xs th-btn-ghost-muted ») : 24 px, gris, survol `th-accent`.
pub fn th_icon_button(id: impl Into<ElementId>, icon: Lucide, label: impl Into<SharedString>, th: &ThreadTheme) -> gpui_kit::Stateful<gpui_kit::Div> {
    let label: SharedString = label.into();
    let (hover, fg) = (th.accent, th.foreground);
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(th.rem(1.5))
        .rounded(px(8.0))
        .text_color(th.muted_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).text_color(fg))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        .child(Icon::new(icon).with_size(th.rem(0.875)))
}

/// Bouton texte du fil (« th-btn th-btn-xs »), secondaire ou discret.
pub fn th_text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, secondary: bool, th: &ThreadTheme) -> gpui_kit::Stateful<gpui_kit::Div> {
    let (hover, fg) = (th.accent, th.foreground);
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(th.rem(1.5))
        .px(px(7.0))
        .rounded(px(8.0))
        .th_role(typography::BUTTON_SM, th)
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|d| if secondary { d.bg(th.secondary).text_color(th.foreground) } else { d.text_color(th.muted_fg) })
        .hover(move |s| s.bg(hover).text_color(fg))
        .child(label)
}

/// Le plateau de la file de la session `task_id` (rien si la file est vide).
#[derive(IntoElement)]
pub struct QueueTray {
    task_id: SharedString,
    selected: Option<gpui_kit::Entity<Option<String>>>,
    navigating: bool,
    outer: Option<gpui_kit::ScrollHandle>,
    room: Option<gpui_kit::Size<gpui_kit::Pixels>>,
    composer: Option<ComposerActions>,
}

impl QueueTray {
    pub fn new(task_id: impl Into<SharedString>) -> Self {
        Self { task_id: task_id.into(), selected: None, navigating: false, outer: None, room: None, composer: None }
    }

    /// « Mettre en file » et « Envoyer maintenant et interrompre » de la barre de guidage, par les
    /// chemins du compositeur. Sans elles, la barre n'offre que le guidage et rappelle Entrée.
    pub fn composer_actions(mut self, actions: ComposerActions) -> Self {
        self.composer = Some(actions);
        self
    }

    pub(super) fn selection(
        mut self,
        selected: gpui_kit::Entity<Option<String>>,
        navigating: bool,
        outer: gpui_kit::ScrollHandle,
        room: gpui_kit::Size<gpui_kit::Pixels>,
    ) -> Self {
        self.outer = Some(outer);
        self.room = Some(room);
        self.selected = Some(selected);
        self.navigating = navigating;
        self
    }
}

impl RenderOnce for QueueTray {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.task_id.to_string();
        let steer = steer::steer_bar(&id, self.composer.clone(), window, cx);
        let edit = super::rows_view::turn_edit::turn_edit_panel(&id, window, cx);
        // La variante depuis un message choisi (US06) : sa comparaison au-dessus des autres panneaux.
        let edit = match (super::rows_view::variant::variant_panel(&id, window, cx), edit) {
            (Some(variant), Some(panel)) => Some(div().flex().flex_col().child(variant).child(panel).into_any_element()),
            (variant, panel) => variant.or(panel),
        };
        let steer = match (edit, steer) {
            (Some(panel), Some(bar)) => Some(div().flex().flex_col().child(panel).child(bar).into_any_element()),
            (panel, bar) => panel.or(bar),
        };
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let (Some(mut queue), Some(task)) = (s.queues.get(&id).cloned(), s.tasks.get(&id).cloned()) else {
            return steer.unwrap_or_else(|| div().into_any_element());
        };
        // Le message qui part est déjà dans le fil (son écho) : pas une seconde fois ici.
        if let Some(echo) = s.echoes.get(&id) {
            queue.items.retain(|m| m.id != echo.id);
        }
        // La pause d'un relais se montre, avec « Reprendre », même sur une file vide (US51).
        if queue.items.is_empty() && queue.relay_pause.is_none() {
            return steer.unwrap_or_else(|| div().into_any_element());
        }
        let th = ThreadTheme::get(cx);
        let bash = s.is_bash();
        let needs_edit = s.queued_copy_requires_edit(&id);
        // Retour sur la session : un relais confirmé resté incertain est relu au journal, une fois
        // par apparition du plateau (la vérification existante, sans aucun envoi).
        let unsure: Vec<String> = queue
            .items
            .iter()
            .filter(|m| !bash && m.confirmed_to.is_some() && m.state == QueueState::Uncertain)
            .map(|m| m.id.clone())
            .collect();
        let checked = window.use_keyed_state(SharedString::from(format!("queue-relay-checked-{id}")), cx, |_, _| Vec::<String>::new());
        let fresh: Vec<String> = unsure.into_iter().filter(|m| !checked.read(cx).contains(m)).collect();
        if !fresh.is_empty() {
            checked.update(cx, |c, _| c.extend(fresh.iter().cloned()));
            let (store, task) = (store.clone(), id.clone());
            cx.defer(move |cx| {
                store.update(cx, |s, cx| {
                    for m in &fresh {
                        s.check_queued(&task, m, cx).detach();
                    }
                })
            });
        }
        let waiting = queue.items.iter().any(|m| m.state == QueueState::Waiting);
        let first_waiting = queue.items.iter().position(|m| m.state == QueueState::Waiting);
        let reason = if let Some(m) = queue.items.iter().find(|m| queued_notice(m).is_some()) {
            m.reason.clone().filter(|r| r != queue_review())
        } else if needs_edit || queue.hold == Some(Hold::Failed) {
            queue.items.iter().find(|m| m.state == QueueState::Waiting && m.reason.is_some()).and_then(|m| m.reason.clone())
        } else {
            None
        };
        let turning = matches!(task.state, TaskState::Starting | TaskState::Running);
        let guiding = queue.guiding();
        let resumable = !guiding && !needs_edit
            && ((waiting && (held(&queue) || matches!(task.state, TaskState::Closed | TaskState::Failed))) || queue.relay_pause.is_some());
        let count = queue.items.len();
        let folding = window.use_keyed_state(SharedString::from(format!("queue-folded-{id}")), cx, |_, _| false);
        let selection = self.selected;
        let active = selection.as_ref().and_then(|sel| sel.read(cx).as_deref())
            .and_then(|mid| queue.items.iter().position(|m| m.id == mid && m.state == QueueState::Waiting));
        let folded = *folding.read(cx) && active.is_none();
        let scroll_state = window.use_keyed_state(SharedString::from(format!("queue-scroll-{id}")), cx, |_, _| {
            (gpui_kit::ScrollHandle::new(), Cell::new(None))
        });
        let (scroll, saved) = scroll_state.read(cx);
        // Tab conserve la sélection et les positions initiales. Seul le champ
        // qui reçoit les flèches peut ramener la ligne dans les deux défilements.
        let target = active.filter(|_| self.navigating);
        if let Some(index) = target {
            if let Some(outer) = &self.outer && saved.get().is_none() {
                saved.set(Some((outer.offset(), scroll.offset())));
            }
            scroll.scroll_to_item(index);
        } else if active.is_none() && let (Some(outer), Some((tray, list))) = (&self.outer, saved.take()) {
            outer.set_offset(tray);
            scroll.set_offset(list);
        }
        let compact = self.room.is_some_and(|room| room.height < th.rem(38.0)) || window.viewport_size().height < th.rem(38.0);
        let height = th.rem(ROW_REM * if compact { 2.0 } else { 3.0 });
        // Sous cette hauteur, c'est le bloc bas qui défile. L'en-tête et au moins un
        // message gardent leur place, même avec une alerte ou une pièce jointe.
        let minimum = th.rem(HEADER_REM + if folded { 0.0 } else { ROW_REM }) + px(2.0 * (6.0 + 1.0));
        let fold_label = if folded { tr("Expand queue", "Déplier la file d’attente") } else { tr("Collapse queue", "Replier la file d’attente") };
        let status_text = if needs_edit && waiting && queue.items.iter().all(|m| m.state == QueueState::Waiting && m.correction.is_none()) {
            Some(reason.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| tr(
                "Choose “Edit” to put the message back in the input field before sending it again.",
                "Utilise « Modifier » pour remettre le message dans le champ avant de le renvoyer.",
            ).to_owned()))
        } else {
            queue_status_for(&queue, task.state, bash).map(|st| match &reason {
                Some(r) => tr_format!("{st}: {r}", "{st} : {r}"),
                None => st.to_string(),
            })
        };
        let tray = div()
            // Le conteneur extérieur peut avoir défilé à index et taille inchangés.
            .when_some(self.outer.zip(target), |d, (outer, index)| {
                let inner = scroll.clone();
                d.on_children_prepainted(move |_, window, _| {
                    let Some(mut row) = inner.bounds_for_item(index) else { return };
                    row.origin.y += inner.offset().y;
                    super::reveal_y(&outer, row, window);
                })
            })
            .id(SharedString::from(format!("queue-{id}")))
            .mb(px(8.0))
            .flex()
            .flex_col()
            .min_h(minimum)
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .px(px(8.0))
            .py(px(6.0))
            .th_role(typography::QUEUE_ITEM, &th)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .min_h(th.rem(HEADER_REM))
                    .items_center()
                    .gap(px(8.0))
                    .px(px(4.0))
                    .child(
                        div()
                            .id("queue-title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(tr_format!("Queue · {count}", "File d'attente · {count}"))
                            .flex()
                            // Le nom peut se tronquer. Garder la place du compteur
                            // et des commandes quand l'état est long.
                            .min_w(th.rem(3.0))
                            .items_center()
                            .gap(px(6.0))
                            .whitespace_nowrap()
                            .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                            .text_color(th.foreground)
                            .child(div().min_w_0().truncate().child(tr("Queue", "File d'attente")))
                            .child(div().flex_none().text_color(th.muted_fg).child(count.to_string()))
                            .test_support(),
                    )
                    .when_some(status_text, |d, text| {
                        let tip: SharedString = text.into();
                        d.child(
                            div()
                                .id("queue-status")
                                .role(gpui_kit::Role::Label)
                                .aria_label(tip.clone())
                                .min_w_0()
                                .truncate()
                                .text_color(th.warning_fg)
                                .child(crate::widgets::overflow_text("queue-status-text", tip))
                                .test_support(),
                        )
                    })
                    .when(resumable, |d| {
                        let store = store.clone();
                        let id = id.clone();
                        d.child(
                            th_text_button("queue-resume", tr("Resume", "Reprendre"), true, &th)
                                .child(Icon::new(Lucide::Play).with_size(th.rem(0.75)))
                                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.resume_queue(&id, cx)))
                                .test_support(),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("queue-fold")
                            .accessibility_label(fold_label)
                            .focus_visible(move |d| d.shadow(vec![focus_ring(th.foreground)]))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(th.rem(HEADER_REM))
                            .rounded(px(6.0))
                            .text_color(th.muted_fg)
                            .cursor_pointer()
                            .hover(move |d| d.bg(th.accent).text_color(th.foreground))
                            .tooltip(move |w, cx| inser_ui::primitives::tooltip(fold_label, w, cx))
                            .on_click(move |_, _, cx| {
                                if let Some(sel) = &selection {
                                    sel.update(cx, |s, cx| { *s = None; cx.notify(); });
                                }
                                folding.update(cx, |f, cx| { *f = !folded; cx.notify(); });
                            })
                            .child(Icon::new(if folded { Lucide::ChevronRight } else { Lucide::ChevronDown }).with_size(th.rem(0.875))),
                    ),
            )
            .when(!folded, |d| d.child(
                div()
                    .id("queue-items")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(height)
                    .track_scroll(scroll)
                    .overflow_y_scroll()
                    .children(queue.items.iter().enumerate().map(|(i, m)| {
                        let can_move_up = m.state == QueueState::Waiting && first_waiting.is_some_and(|f| i > f);
                        let guide = store.read(cx).queued_steer(&id, m);
                        queue_row(&store, &id, m, can_move_up, turning, bash, active == Some(i), guide, guiding, needs_edit, &th)
                    }))
                    .test_support(),
            ))
            .test_support()
            .into_any_element();
        // Sans barre de guidage, le plateau reste tel quel.
        match steer {
            Some(bar) => div().flex().flex_col().child(bar).child(tray).into_any_element(),
            None => tray,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn queue_row(
    store: &gpui_kit::Entity<AgentsStore>, task_id: &str, m: &QueuedMessage, can_move_up: bool, turning: bool,
    bash: bool, selected: bool, guide: Option<QueuedSteer>, guiding: bool, needs_edit: bool, th: &ThreadTheme,
) -> AnyElement {
    let tone = if matches!(m.state, QueueState::Uncertain | QueueState::Absent) { th.warning_fg } else { th.muted_fg };
    let state = if bash && m.state == QueueState::Absent { QueueState::Uncertain } else { m.state };
    let help: SharedString = row_help(m, state).into();
    let line: SharedString = row_text(m).into();
    let full = if m.text.trim().is_empty() { line.clone() } else { SharedString::from(m.text.trim().to_owned()) };
    let hover = th.accent;
    let icon = match m.state {
        QueueState::Flying => Some(
            inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(th.rem(0.75)), Duration::from_secs(1)).into_any_element(),
        ),
        QueueState::Uncertain => Some(Icon::new(Lucide::CircleQuestionMark).with_size(th.rem(0.75)).into_any_element()),
        _ => None,
    };
    let files = m.files.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join("\n");
    div()
        .id(SharedString::from(format!("queued-{}", m.id)))
        .group("queue-row")
        .when(selected, |d| d.bg(th.accent).child(Icon::new(Lucide::ChevronRight).with_size(th.rem(0.875))))
        .flex()
        .min_h(th.rem(ROW_REM))
        .items_center()
        .gap(px(8.0))
        .rounded(px(6.0))
        .px(px(4.0))
        .hover(move |s| s.bg(hover))
        // « En attente » est l'état ordinaire d'un message en file : seuls les autres se disent.
        .when(m.state != QueueState::Waiting, |d| {
            d.child(
                div()
                    .id("state")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .text_color(tone)
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(help.clone(), w, cx))
                    .children(icon)
                    .child(state_label(state)),
            )
        })
        .child(
            div()
                .id("text")
                .role(gpui_kit::Role::Label)
                .aria_label(full.clone())
                .when(state == QueueState::Waiting && m.correction.is_none(), |d| {
                    let store = store.clone();
                    let (task, mid) = (task_id.to_string(), m.id.clone());
                    d.on_click(move |event, _, cx| {
                        if event.click_count() == 2 {
                            store.update(cx, |s, cx| s.edit_queued(&task, &mid, cx));
                        }
                    })
                })
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(th.foreground)
                .map(|d| {
                    if full == line {
                        d.child(crate::widgets::overflow_text("queue-preview", line))
                    } else {
                        d.tooltip(move |w, cx| inser_ui::primitives::tooltip(full.clone(), w, cx)).child(line)
                    }
                }),
        )
        .when_some(destination_label(m), |d, to| {
            let to: SharedString = to.into();
            d.child(
                div()
                    .id("destination")
                    .role(gpui_kit::Role::Label)
                    .aria_label(to.clone())
                    .flex_none()
                    .max_w(th.rem(12.0))
                    .truncate()
                    .text_color(th.muted_fg)
                    .child(to)
                    .test_support(),
            )
        })
        .when(!m.files.is_empty(), |d| {
            let tip: SharedString = files.into();
            d.child(
                div()
                    .id("files")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .text_color(th.muted_fg)
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .child(Icon::new(Lucide::Paperclip).with_size(th.rem(0.75)))
                    .child(m.files.len().to_string()),
            )
        })
        .when(m.correction.as_ref().is_some_and(|c| !c.revising) && state == QueueState::Waiting, |d| {
            let store = store.clone();
            let (task, mid) = (task_id.to_string(), m.id.clone());
            d.child(th_text_button("queue-revise", tr("Prepare again", "Préparer de nouveau"), true, th)
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.revise_correction(&task, &mid, cx)))
                .test_support())
        })
        .child(div().flex().flex_none().items_center().gap(px(2.0))
            .when(!needs_edit && !selected && state == QueueState::Waiting && guide.is_none(), |d| d.opacity(0.0).group_hover("queue-row", |s| s.opacity(1.0)))
            // La référence d'une correction se cherche dans le fil, sous Bash aussi.
            .children(offered_actions(state, can_move_up, bash && m.correction.is_none(), m.confirmed_to.is_some(), guide.is_some()).into_iter()
                .filter(|action| !(guiding || needs_edit) || matches!(action, RowAction::Edit | RowAction::Remove | RowAction::Check))
                .filter(|action| m.correction.is_none() || match action {
                    RowAction::Check | RowAction::MoveUp => true,
                    RowAction::Remove => bash || state != QueueState::Uncertain,
                    RowAction::SendNow => m.reason.is_none() && !m.correction.as_ref().is_some_and(|c| c.revising),
                    RowAction::Resend | RowAction::Edit | RowAction::Guide => false,
                }).map(|action| {
            let store = store.clone();
            let (task, mid) = (task_id.to_string(), m.id.clone());
            if action == RowAction::Guide && let Some(target) = guide.clone() {
                let turn = target.turn;
                let label: SharedString = tr_format!("Guide turn {turn} with this queued message", "Guider le tour {turn} avec ce message en file").into();
                let fg = th.foreground;
                return Button::new("queue-guide")
                    .accessibility_label(label.clone())
                    .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
                    .flex().flex_none().items_center().justify_center().size(th.rem(1.5))
                    .rounded(px(8.0)).text_color(th.muted_fg).cursor_pointer()
                    .hover(move |d| d.bg(hover).text_color(fg))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
                    .child(Icon::new(action.icon()).with_size(th.rem(0.875)))
                    .on_click(move |_, _, cx| {
                        if let Err(e) = store.update(cx, |s, cx| s.steer_queued(&target, cx)) {
                            inser_agents::toasts::toast(cx, e, inser_agents::toasts::Tone::Warning, Default::default());
                        }
                    })
                    .into_any_element();
            }
            let button = if needs_edit && action == RowAction::Edit && state == QueueState::Waiting {
                th_text_button("Edit", tr("Edit", "Modifier"), true, th)
            } else {
                th_icon_button(SharedString::from(format!("{action:?}")), action.icon(), action.label(state, turning), th)
            };
            button.on_click(move |_, _, cx| {
                store.update(cx, |s, cx| match action {
                    RowAction::Guide => {}
                    RowAction::MoveUp => s.move_queued(&task, &mid, cx),
                    RowAction::Edit => {
                        s.edit_queued(&task, &mid, cx);
                    }
                    RowAction::SendNow | RowAction::Resend => s.send_queued_now(&task, &mid, cx),
                    RowAction::Check => s.check_queued(&task, &mid, cx).detach(),
                    RowAction::Remove => s.remove_queued(&task, &mid, cx),
                })
            })
            .test_support()
            .into_any_element()
        })))
        .test_support()
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_219_guider_depuis_la_ligne_ne_remplace_pas_interrompre() {
        let actions = offered_actions(QueueState::Waiting, false, false, false, true);
        let labels = actions.iter().map(|action| action.label(QueueState::Waiting, true)).collect::<Vec<_>>();
        assert!(labels.contains(&"Guide this turn"), "{labels:?}");
        assert!(labels.contains(&"Send now and stop the current turn"));
        assert!(!offered_actions(QueueState::Waiting, false, false, false, false).contains(&RowAction::Guide));
        assert!(!offered_actions(QueueState::Waiting, false, false, true, true).contains(&RowAction::Guide));
        assert!(offered_actions(QueueState::Guiding { turn: 7, attempt: 9 }, false, false, false, true).is_empty());
    }

    #[test]
    fn bash_evite_toute_promesse_de_renvoi_unique() {
        use RowAction::*;
        assert_eq!(row_actions_for(QueueState::Uncertain, false, true, false), [Edit, Remove]);
        assert_eq!(row_actions_for(QueueState::Absent, false, true, false), [Edit, Remove]);
        assert_eq!(row_actions_for(QueueState::Waiting, false, true, false), [Edit, SendNow, Remove]);
    }

    // US51 (AC-51.3) : un relais confirmé incertain se vérifie ou se retire, jamais ne se renvoie ;
    // son absence établie rend le renvoi (même clé). Sa ligne dit sa destination, en deux langues.
    #[test]
    fn un_relais_incertain_se_verifie_ou_se_retire() {
        use RowAction::*;
        use inser_core::i18n::{Language, with_language};
        assert_eq!(row_actions_for(QueueState::Uncertain, false, false, true), [Check, Remove]);
        assert_eq!(row_actions_for(QueueState::Absent, false, false, true), [Edit, Resend, Remove]);
        assert_eq!(row_actions_for(QueueState::Waiting, false, false, true), [Edit, SendNow, Remove]);
        let to = inser_agents::compose::queue::Destination { engine: "codex".into(), account: Some("default".into()), label: "Codex · Main".into() };
        let m = QueuedMessage { confirmed_to: Some(to), ..message(QueueState::Uncertain) };
        assert_eq!(destination_label(&m).as_deref(), Some("To Codex · Main"));
        with_language(Language::French, || assert_eq!(destination_label(&m).as_deref(), Some("Vers Codex · Main")));
        assert_eq!(destination_label(&message(QueueState::Waiting)), None);
    }

    // US51 : la pause d'un relais se dit sans échec, sauf un vrai refus ou un arrêt ; une adresse
    // gardée en clair par un ancien fichier est masquée ; le motif d'un refus et le diagnostic de
    // la vérification se lisent tous deux.
    #[test]
    fn pause_d_un_relais_adresse_masquee_et_refus_lisible() {
        use inser_core::i18n::{Language, with_language};
        let paused = |items: Vec<QueuedMessage>, hold: Option<Hold>| SessionQueue { relay_pause: Some(1), ..queue(items, hold) };
        let q = paused(vec![message(QueueState::Waiting)], None);
        assert_eq!(queue_status(&q, TaskState::Idle), Some("Queue paused"));
        with_language(Language::French, || assert_eq!(queue_status(&q, TaskState::Idle), Some("File en pause")));
        assert_eq!(queue_status(&paused(vec![], None), TaskState::Running), Some("Queue paused"));
        assert_eq!(state_help(QueueState::Waiting), "When the queue is active, messages are sent one per turn.");
        with_language(Language::French, || {
            assert_eq!(state_help(QueueState::Waiting), "Quand la file est active, les messages partent à raison d’un par tour.");
        });
        let refused = QueuedMessage { reason: Some("refus".into()), ..message(QueueState::Waiting) };
        assert_eq!(queue_status(&paused(vec![refused], Some(Hold::Failed)), TaskState::Idle), Some("Queue paused after a failure"));
        assert_eq!(queue_status(&paused(vec![message(QueueState::Waiting)], Some(Hold::Stopped)), TaskState::Idle), Some("Queue paused after a stop"));
        let to = inser_agents::compose::queue::Destination { engine: "codex".into(), account: Some("w".into()), label: "Codex · jane.doe@example.org".into() };
        let m = QueuedMessage { confirmed_to: Some(to), ..message(QueueState::Uncertain) };
        assert_eq!(destination_label(&m).as_deref(), Some("To Codex · j•••@example.org"));
        let unsure = QueuedMessage { reason: Some("refus du moteur".into()), check: Some("journal tronqué".into()), ..m };
        let help = row_help(&unsure, QueueState::Uncertain);
        assert!(help.contains("refus du moteur") && help.ends_with("journal tronqué"), "{help}");
    }

    #[test]
    fn bash_oriente_vers_modifier_meme_si_la_suite_de_la_file_peut_reprendre() {
        use inser_core::i18n::{Language, with_language};
        for state in [QueueState::Uncertain, QueueState::Absent] {
            let next = QueuedMessage { id: "m2".into(), ..message(QueueState::Waiting) };
            let q = queue(vec![message(state), next], Some(Hold::Stopped));
            let status = || queue_status_for(&q, TaskState::Idle, true).unwrap();
            assert_eq!(status(), "Bash didn’t confirm delivery. Check the thread. “Edit” moves the message to your draft.");
            with_language(Language::French, || {
                assert_eq!(status(), "Envoi non confirmé par Bash. Vérifie le fil. « Modifier » remet le message dans le brouillon.");
            });
            assert_eq!(queue_status(&q, TaskState::Idle), Some("Queue paused after a stop"));
        }
    }

    #[gpui_kit::test]
    fn dev_ins_249_une_copie_bash_liberee_ne_propose_que_la_reprise_en_brouillon(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, Context, Render, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::ChangesSlot;
        struct Tray;
        impl Render for Tray {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(QueueTray::new("t1"))
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::dir(temp.path()));
            set_local_store(cx, LocalStore::dir(temp.path()));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s.tasks.insert("t1".into(), serde_json::from_value(serde_json::json!({
                    "taskId":"t1", "engine":"codex", "repo":"/exemple", "isolation":"bash", "state":"closed"
                })).unwrap());
                s.changes.insert("t1".into(), ChangesSlot::Released {
                    origin: "/exemple".into(), path: "/exemple.worktrees/copied".into(), remade: true, managed: None,
                });
                let m = QueuedMessage { bash: true, attended: true, reason: Some("Occupied".into()), ..message(QueueState::Waiting) };
                s.queues.insert("t1".into(), queue(vec![m], Some(Hold::Failed)));
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let (w, _) = gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Tray)).unwrap();
            (w, store)
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("queue-resume").is_none());
            assert!(w.try_find("SendNow").is_none());
            assert_eq!(w.find("Edit").label(), Some("Edit"));
            assert!(w.try_find("Remove").is_some());
            let status = w.find("queue-status").label().unwrap().to_string();
            assert_eq!(status, "Occupied");
            store.update(cx, |s, cx| {
                let before = s.queues["t1"].clone();
                s.resume_queue("t1", cx);
                s.send_queued_now("t1", "m1", cx);
                assert_eq!(s.queues["t1"], before, "un ancien clic ne doit pas lever la suspension");
                s.changes.remove("t1");
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.try_find("queue-resume").is_some() && w.try_find("SendNow").is_some());
        }).unwrap();
    }

    fn message(state: QueueState) -> QueuedMessage {
        QueuedMessage {
            draft: None,
            correction: None,
            correction_intro: Vec::new(),
            bash: false,
            conversation_revision: None,
            confirmed_to: None,
            id: "m1".into(),
            task_id: "t1".into(),
            text: "  première\nseconde".into(),
            files: vec![],
            mode: None,
            model: None,
            effort: None,
            fast: None,
            engine: None,
            at: 1.0,
            state,
            sent_at: None,
            reason: None,
            check: None,
            after_stop: false,
            origin: None,
            attended: false,
        }
    }

    fn queue(items: Vec<QueuedMessage>, hold: Option<Hold>) -> SessionQueue {
        SessionQueue { items, hold, ..Default::default() }
    }

    #[test]
    fn la_langue_de_la_file_ne_change_pas_le_message() {
        use inser_core::i18n::{Language, with_language};
        let mut m = message(QueueState::Uncertain);
        m.text = "Envoyer maintenant".into();
        assert_eq!(row_text(&m), "Envoyer maintenant");
        assert_eq!(state_label(m.state), "Unconfirmed");
        assert_eq!(RowAction::SendNow.label(QueueState::Waiting, false), "Send now");
        with_language(Language::French, || {
            assert_eq!(row_text(&m), "Envoyer maintenant");
            assert_eq!(state_label(m.state), "Incertain");
            assert_eq!(RowAction::SendNow.label(QueueState::Waiting, false), "Envoyer maintenant");
            assert!(state_help(m.state).contains("Rien n'est renvoyé seul."));
            assert_eq!(queue_status(&queue(vec![m], None), TaskState::Idle), Some("Un message dont le sort n'est pas sûr retient la file"));
        });
    }

    /// « dit pourquoi la file ne part pas seule »
    #[test]
    fn statut_de_la_file() {
        let q = queue(vec![message(QueueState::Waiting)], None);
        assert_eq!(queue_status(&q, TaskState::Running), None);
        assert_eq!(queue_status(&queue(vec![], Some(Hold::Stopped)), TaskState::Idle), Some("Queue paused after a stop"));
        assert_eq!(queue_status(&queue(vec![], Some(Hold::Failed)), TaskState::Idle), Some("Queue paused after a failure"));
        let unsure = queue(vec![message(QueueState::Uncertain)], None);
        assert_eq!(queue_status(&unsure, TaskState::Idle), Some("Queue paused until message delivery is confirmed"));
        assert_eq!(queue_status(&q, TaskState::Closed), Some("Session closed. Select “Resume” to reopen it."));
        assert_eq!(queue_status(&q, TaskState::Failed), Some("Session failed. Select “Resume” to reopen it."));
    }

    /// « actions d'une ligne selon son état »
    #[test]
    fn actions_par_etat() {
        use RowAction::*;
        assert_eq!(row_actions(QueueState::Waiting, true), vec![MoveUp, Edit, SendNow, Remove]);
        assert_eq!(row_actions(QueueState::Flying, false), Vec::<RowAction>::new());
        assert_eq!(row_actions(QueueState::Uncertain, false), vec![Check, Resend, Remove]);
        assert_eq!(row_actions(QueueState::Absent, false), vec![Edit, Resend, Remove]);
        assert_eq!(Remove.label(QueueState::Uncertain, false), "Remove (may already have been received)");
        assert_eq!(SendNow.label(QueueState::Waiting, true), "Send now and stop the current turn");
    }

    #[test]
    fn texte_d_une_ligne() {
        assert_eq!(row_text(&message(QueueState::Waiting)), "première");
        let mut m = message(QueueState::Waiting);
        m.text = " ".into();
        m.files = vec![
            inser_agents::compose::drafts::DraftFile { name: "a.png".into(), size: 1, content: String::new() },
            inser_agents::compose::drafts::DraftFile { name: "b.txt".into(), size: 1, content: String::new() },
        ];
        assert_eq!(row_text(&m), "a.png, b.txt");
        // Une remarque de revue s'y nomme comme dans le fil ; le texte gardé, rendu par « Modifier », est entier.
        let note = "Review note on src/calculs.py, line 21 (after side of the session diff 0000000aaa..working tree):\n```\nx\n```\nPourquoi ?";
        m.files.clear();
        m.text = format!("Corrige.\nVite.\n\n{note}");
        assert_eq!(row_text(&m), "Corrige. · calculs.py L21");
        m.text = note.into();
        assert_eq!(row_text(&m), "calculs.py L21");
    }
}
