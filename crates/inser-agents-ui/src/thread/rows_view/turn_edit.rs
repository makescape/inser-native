//! Annuler et rétablir le dernier tour dans le fil (US05, FR-005).
//!
//! Sur le dernier message de l'utilisateur, « Annuler le tour N » dit ce qui sera retiré (ce
//! message et sa réponse) et ce qui ne bouge pas (fichiers, brouillon). Sans exclusivité démontrée
//! par le harness, l'action devient « Récupérer le texte », qui ne change pas le fil.
//!
//! Le panneau ([`turn_edit_panel`]) montre l'effet : la consigne récupérée à côté du brouillon,
//! « Rétablir le tour N » tant que la suite reste valide, le motif d'une expiration, d'un refus ou
//! d'un doute (éditions suspendues jusqu'à confirmation). Chaque commande est un bouton nommé,
//! focalisable au clavier ; aucun texte n'est copié dans le presse-papiers.
//!
//! Raccord du coordinateur : le panneau se monte dans `timeline.rs`, sous la dernière ligne du fil
//! (voir le reçu I29-A01) ; la fixture des tests ci-dessous le rend seul.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::harness::Role;
use inser_agents::store::AgentsStore;
use inser_agents::store::history::{EditOp, EditPhase, TextReuse, TurnEditState, UndoOffer};
use inser_agents::thread::rows::UserRow;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _};

use super::{RowEnv, selectable};

/// Une commande du panneau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAction {
    Redo,
    AddToDraft,
    Acknowledge,
    RecoverText,
    Dismiss,
}

impl EditAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Redo => tr("Redo the turn", "Rétablir le tour"),
            Self::AddToDraft => tr("Add to my draft", "Ajouter à mon brouillon"),
            Self::Acknowledge => tr("I’ve checked the thread", "J’ai relu le fil"),
            Self::RecoverText => tr("Recover my last message", "Récupérer mon dernier message"),
            Self::Dismiss => tr("Dismiss", "Masquer"),
        }
    }

    /// Identifiant stable de l'élément (tests et captures).
    pub fn element_id(self) -> &'static str {
        match self {
            Self::Redo => "turn-edit-redo",
            Self::AddToDraft => "turn-edit-add",
            Self::Acknowledge => "turn-edit-ack",
            Self::RecoverText => "turn-edit-recover",
            Self::Dismiss => "turn-edit-dismiss",
        }
    }

    fn icon(self) -> Option<Lucide> {
        match self {
            Self::Redo => Some(Lucide::RefreshCw),
            Self::AddToDraft => Some(Lucide::CornerDownLeft),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTone {
    Neutral,
    Warning,
}

/// Ce que le panneau affiche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelModel {
    pub headline: String,
    pub detail: Option<String>,
    /// La consigne récupérée, sélectionnable.
    pub text: Option<String>,
    pub tone: PanelTone,
    pub actions: Vec<(EditAction, bool)>,
    /// Le tour à rétablir (libellé de « Rétablir le tour N »).
    pub redo_turn: Option<i64>,
}

/// Ce que le store dit de l'édition de la session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelInput {
    pub edit: Option<TurnEditStateView>,
    pub offer: UndoOffer,
}

/// La part de [`TurnEditState`] que le panneau lit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnEditStateView {
    pub phase: EditPhase,
    pub pending_turn: Option<i64>,
    pub rebuilding: bool,
    pub recovered: Option<(Option<i64>, String)>,
    pub redo_turn: Option<i64>,
    pub expired: Option<String>,
    pub doubt: Option<String>,
    pub refusal: Option<String>,
}

impl From<&TurnEditState> for TurnEditStateView {
    fn from(e: &TurnEditState) -> Self {
        Self {
            phase: e.phase,
            pending_turn: e.pending_turn(),
            rebuilding: e.rebuilding(),
            recovered: e.recovered.as_ref().map(|r| (r.turn, r.text.clone())),
            redo_turn: e.redo.as_ref().map(|r| r.turn),
            expired: e.expired.clone(),
            doubt: e.doubt.as_ref().map(|d| d.reason.clone()),
            refusal: e.refusal.clone(),
        }
    }
}

fn unchanged() -> &'static str {
    tr(
        "Your files and your draft are unchanged.",
        "Tes fichiers et ton brouillon sont inchangés.",
    )
}

/// Le panneau, ou rien quand il n'y a rien à dire.
pub fn panel_model(input: &PanelInput) -> Option<PanelModel> {
    let edit = input.edit.as_ref()?;
    let text = edit.recovered.as_ref().map(|(_, t)| t.clone());
    let add = text.is_some();
    let turn_label = |turn: Option<i64>| match turn {
        Some(turn) => tr_format!("turn {turn}", "tour {turn}"),
        None => tr("the last turn", "dernier tour").to_string(),
    };
    if edit.phase != EditPhase::Ready || edit.rebuilding {
        let headline = match edit.phase {
            EditPhase::Pending(EditOp::Undo) => {
                tr_format!("Undoing {}…", "Annulation du {}…", turn_label(edit.pending_turn))
            }
            EditPhase::Pending(EditOp::Redo) => {
                tr_format!("Redoing {}…", "Rétablissement du {}…", turn_label(edit.pending_turn))
            }
            _ if edit.rebuilding => tr(
                "Rebuilding the thread after the connection closed…",
                "Reconstruction du fil après la coupure…",
            )
            .to_string(),
            _ => tr("Reading the thread again…", "Relecture du fil…").to_string(),
        };
        return Some(PanelModel {
            headline,
            detail: Some(
                tr(
                    "Messages wait until the thread is read again. Files and your draft don’t change.",
                    "Les messages attendent la relecture du fil. Les fichiers et ton brouillon ne changent pas.",
                )
                .into(),
            ),
            text,
            tone: PanelTone::Neutral,
            actions: vec![],
            redo_turn: None,
        });
    }
    let add_action = add.then_some((EditAction::AddToDraft, true));
    if let Some(reason) = &edit.doubt {
        return Some(PanelModel {
            headline: tr("Edits paused: check the thread", "Éditions suspendues : vérifie le fil").into(),
            detail: Some(reason.clone()),
            text,
            tone: PanelTone::Warning,
            actions: add_action
                .into_iter()
                .chain([(EditAction::Acknowledge, true)])
                .collect(),
            redo_turn: None,
        });
    }
    if let Some(turn) = edit.redo_turn {
        return Some(PanelModel {
            headline: tr_format!("Turn {turn} removed from the thread", "Tour {turn} retiré du fil"),
            detail: Some(tr_format!(
                "{} Its message is below, ready to reuse. You can redo turn {turn} until a new message is sent.",
                "{} Son message est ci-dessous, prêt à servir. Tu peux rétablir le tour {turn} tant qu’aucun nouveau message ne part.",
                unchanged()
            )),
            text,
            tone: PanelTone::Neutral,
            actions: [(EditAction::Redo, true)]
                .into_iter()
                .chain(add_action)
                .chain([(EditAction::Dismiss, true)])
                .collect(),
            redo_turn: Some(turn),
        });
    }
    if let Some(reason) = &edit.expired {
        return Some(PanelModel {
            headline: tr("Redo expired", "Rétablissement expiré").into(),
            detail: Some(reason.clone()),
            text,
            tone: PanelTone::Warning,
            actions: add_action.into_iter().chain([(EditAction::Dismiss, true)]).collect(),
            redo_turn: None,
        });
    }
    if let Some((turn, _)) = &edit.recovered {
        let headline = match turn {
            Some(turn) => tr_format!("Message from turn {turn}", "Message du tour {turn}"),
            None => tr("Recovered message", "Message récupéré").to_string(),
        };
        let detail = edit.refusal.clone().unwrap_or_else(|| {
            tr(
                "The thread wasn’t changed. Your draft is unchanged until you add this text.",
                "Le fil n’a pas changé. Ton brouillon reste tel quel tant que tu n’ajoutes pas ce texte.",
            )
            .into()
        });
        return Some(PanelModel {
            headline,
            detail: Some(detail),
            text,
            tone: if edit.refusal.is_some() {
                PanelTone::Warning
            } else {
                PanelTone::Neutral
            },
            actions: add_action.into_iter().chain([(EditAction::Dismiss, true)]).collect(),
            redo_turn: None,
        });
    }
    let refusal = edit.refusal.clone()?;
    let recover = matches!(input.offer, UndoOffer::Blocked { recover: true, .. });
    Some(PanelModel {
        headline: tr("Nothing was changed", "Rien n’a changé").into(),
        detail: Some(refusal),
        text: None,
        tone: PanelTone::Warning,
        actions: recover
            .then_some((EditAction::RecoverText, true))
            .into_iter()
            .chain([(EditAction::Dismiss, true)])
            .collect(),
        redo_turn: None,
    })
}

fn reuse_panel(text: &TextReuse, blocked: Option<&str>) -> PanelModel {
    let n = text.turn;
    let mut detail = vec![tr(
        "Adds the text before your draft. Nothing is sent. The thread, context and files stay unchanged.",
        "Le texte s’ajoute avant ton brouillon. Rien n’est envoyé. Le fil, le contexte et les fichiers restent intacts.",
    )];
    if text.attachments {
        detail.push(tr("Attach the files again if needed.", "Joins à nouveau les fichiers si nécessaire."));
    }
    if text.masked {
        detail.push(tr("Sensitive values are masked.", "Les valeurs sensibles sont masquées."));
    }
    if text.review {
        detail.push(tr("Review the quotes and notes, which return as text.", "Relis les citations et les remarques, qui reviennent en texte."));
    }
    if let Some(reason) = blocked { detail.push(reason); }
    PanelModel {
        headline: tr_format!("Reuse the text of message {n}?", "Réutiliser le texte du message {n} ?"),
        detail: Some(detail.join(" ")),
        text: Some(text.text.clone()),
        tone: if blocked.is_some() { PanelTone::Warning } else { PanelTone::Neutral },
        actions: vec![(EditAction::AddToDraft, blocked.is_none()), (EditAction::Dismiss, true)],
        redo_turn: None,
    }
}

fn input_for(id: &str, cx: &mut App) -> PanelInput {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    PanelInput {
        edit: s.turn_edit(id).map(TurnEditStateView::from),
        offer: s.undo_offer(id, cx),
    }
}

fn act(id: &str, action: EditAction, cx: &mut App) {
    let store = AgentsStore::global(cx);
    store.update(cx, |s, cx| match action {
        EditAction::Redo => s.redo_turn(id, cx).detach(),
        EditAction::AddToDraft => {
            s.add_recovered_to_draft(id, cx);
        }
        EditAction::Acknowledge => {
            s.acknowledge_turn_edit(id, cx);
        }
        EditAction::RecoverText => {
            s.recover_last_prompt(id, cx);
        }
        EditAction::Dismiss => {
            s.dismiss_turn_edit(id, cx);
        }
    });
}

/// Le panneau de l'édition du tour de `id`, ou rien.
pub fn turn_edit_panel(id: &str, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if AgentsStore::global(cx).read(cx).rewind_offered_for(id) {
        return super::rewind::rewind_panel(id, window, cx);
    }
    // Le brouillon peut changer (« Ajouter à mon brouillon ») sans que le store le dise.
    let drafts = DraftsStore::global(cx);
    window.use_keyed_state(
        SharedString::from(format!("turn-edit-drafts-{id}")),
        cx,
        move |_, cx| cx.observe(&drafts, |_, _, cx| cx.notify()),
    );
    let displayed = input_for(id, cx);
    let store = AgentsStore::global(cx);
    let drafts = DraftsStore::global(cx);
    let s = store.read(cx);
    let reuse = s.text_reuse(id);
    let ticket = reuse.map(|r| r.ticket);
    let model = if let Some(text) = reuse {
        reuse_panel(text, s.text_reuse_warning(id, drafts.read(cx)))
    } else {
        panel_model(&displayed)?
    };
    let epoch = store.read(cx).epoch;
    let profile = store.read(cx).draft_profile();
    let reread = store.read(cx).turn_edit(id).is_some_and(|e| e.requires_reread());
    let th = ThreadTheme::get(cx);
    let tone = match model.tone {
        PanelTone::Neutral => th.muted_fg,
        PanelTone::Warning => th.warning_fg,
    };
    let buttons = model.actions.iter().map(|&(action, enabled)| {
        let id = id.to_string();
        let display = displayed.clone();
        let shown_profile = profile.clone();
        let (hover, fg) = (th.accent, th.foreground);
        let label: SharedString = match (action, model.redo_turn) {
            (EditAction::Acknowledge, _) if reread => tr("Read the thread again", "Relire le fil").into(),
            (EditAction::Redo, Some(turn)) => tr_format!("Redo turn {turn}", "Rétablir le tour {turn}").into(),
            _ => action.label().into(),
        };
        let primary = matches!(
            action,
            EditAction::Redo | EditAction::Acknowledge | EditAction::RecoverText
        );
        Button::new(action.element_id())
            .accessibility_label(label.clone())
            .when(action == EditAction::Redo, |b| {
                b.aria_description(SharedString::from(tr(
                    "Puts the message and its reply back in the thread. Files and your draft don’t change.",
                    "Remet le message et sa réponse dans le fil. Les fichiers et ton brouillon ne changent pas.",
                )))
            })
            .disabled(!enabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(px(6.0))
            .min_h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .map(|b| {
                if primary {
                    b.bg(th.secondary).text_color(th.foreground)
                } else {
                    b.text_color(th.muted_fg)
                }
            })
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| {
                b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg))
            })
            .when_some(action.icon(), |b, icon| {
                b.child(Icon::new(icon).with_size(th.rem(0.75)))
            })
            .child(div().min_w_0().child(label.clone()))
            .when(enabled, |b| {
                let shown_store = store.clone();
                b.on_click(move |_, _, cx| {
                    let current = AgentsStore::global(cx);
                    if current == shown_store && current.read(cx).epoch == epoch
                        && current.read(cx).draft_profile() == shown_profile
                        && current.read(cx).text_reuse(&id).map(|r| r.ticket) == ticket
                        && input_for(&id, cx) == display
                    {
                        if let Some(ticket) = ticket {
                            current.update(cx, |s, cx| s.finish_text_reuse(&id, ticket, action == EditAction::AddToDraft, cx));
                        } else {
                            act(&id, action, cx);
                        }
                    }
                })
            })
            .into_any_element()
    });
    Some(
        div()
            .id(SharedString::from(format!("turn-edit-{id}")))
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(model.headline.clone()))
            .mb(px(8.0))
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .max_w_full()
            .gap(px(4.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .px(px(8.0))
            .py(px(6.0))
            .th_role(typography::QUEUE_ITEM, &th)
            .when(ticket.is_some(), |d| d.child(
                div()
                    .id("turn-edit-headline")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(SharedString::from(model.headline.clone()))
                    .min_w_0()
                    .text_color(th.foreground)
                    .child(model.headline.clone())
                    .test_support(),
            ))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .when(ticket.is_none(), |d| d.child(
                        div()
                            .id("turn-edit-headline")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(SharedString::from(model.headline.clone()))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(th.foreground)
                            .child(model.headline.clone())
                            .test_support(),
                    ))
                    .children(buttons),
            )
            .when_some(model.detail.clone(), |d, detail| {
                d.child(
                    div()
                        .id("turn-edit-detail")
                        .role(gpui_kit::Role::Label)
                        .aria_label(SharedString::from(detail.clone()))
                        .text_color(tone)
                        .child(detail)
                        .test_support(),
                )
            })
            .when_some(model.text.clone(), |d, text| {
                d.child(
                    div()
                        .id("turn-edit-text")
                        .role(gpui_kit::Role::Group)
                        .aria_label(SharedString::from(tr_format!(
                            "Recovered message: {}",
                            "Message récupéré : {}",
                            text.trim()
                        )))
                        .max_h(th.rem(7.0))
                        .overflow_y_scroll()
                        .rounded(px(8.0))
                        .bg(th.message)
                        .text_color(th.message_fg)
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(selectable("turn-edit-text-body", text, &th))
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element(),
    )
}

/// Même position que le retour en place, mais une commande locale, sans RPC.
fn reuse_action(row: &UserRow, env: &RowEnv, cx: &mut App) -> Option<AnyElement> {
    let id = env.task_id.to_string();
    let store = AgentsStore::global(cx);
    let drafts = DraftsStore::global(cx);
    let s = store.read(cx);
    let turn = s.reusable_turn(&id, row)?;
    let blocked = s.text_reuse_blocker(&id, drafts.read(cx));
    let th = env.th;
    let (fg, hover) = (th.foreground, th.accent);
    let detail = blocked.unwrap_or_else(|| tr(
        "Review the text before adding it to your draft. Nothing is sent. The thread and its files stay unchanged.",
        "Relis le texte avant de l’ajouter à ton brouillon. Aucun envoi. Le fil et ses fichiers restent intacts.",
    ));
    let (epoch, revision, profile) = (s.epoch, s.transcript_revision(&id), s.draft_profile());
    Some(
        Button::new(SharedString::from(format!("turn-edit-reuse-{turn}")))
            .accessibility_label(tr_format!("Reuse the text of message {turn}", "Réutiliser le texte du message {turn}"))
            .aria_description(detail)
            .disabled(blocked.is_some())
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(px(6.))
            .min_h(th.rem(1.5))
            .px(px(8.))
            .rounded(px(8.))
            .th_role(typography::BUTTON_SM, &th)
            .text_color(th.muted_fg)
            .when(blocked.is_some(), |b| b.opacity(0.5))
            .tooltip(move |w, cx| tooltip(detail, w, cx))
            .child(Icon::new(Lucide::CornerDownLeft).with_size(th.rem(0.75)))
            .child(div().min_w_0().child(tr("Reuse text", "Réutiliser le texte")))
            .when(blocked.is_none(), |b| {
                let shown = row.clone();
                b.cursor_pointer().hover(move |d| d.bg(hover).text_color(fg)).on_click(move |_, _, cx| {
                    if AgentsStore::try_global(cx).as_ref() != Some(&store) { return }
                    store.update(cx, |s, cx| {
                        if s.epoch == epoch && s.transcript_revision(&id) == revision && s.draft_profile() == profile
                            && s.reusable_turn(&id, &shown) == Some(turn)
                        {
                            s.preview_text_reuse(&id, &shown, cx);
                        }
                    });
                })
            })
            .into_any_element(),
    )
}

/// Le dernier message de l'utilisateur au fil relu : `"{seq}:"`, le préfixe de sa ligne.
fn top_row_prefix(s: &AgentsStore, task_id: &str) -> Option<String> {
    let log = s.logs.get(task_id)?;
    let turn = log
        .entries
        .iter()
        .filter(|e| {
            e.role == Role::User
                && e.content
                    .iter()
                    .any(|b| b.message_text().is_some_and(|t| !t.trim().is_empty()))
        })
        .filter_map(|e| e.turn)
        .max()?;
    let entry = log.entries.iter().find(|e| {
        e.role == Role::User
            && e.turn == Some(turn)
            && e.content
                .iter()
                .any(|b| b.message_text().is_some_and(|t| !t.trim().is_empty()))
    })?;
    Some(format!("{}:", entry.seq))
}

/// « Annuler le tour N » (ou « Récupérer mon dernier message » sans exclusivité) sous le dernier
/// message de l'utilisateur ; rien sur les autres lignes ni quand le harness ne propose rien.
pub fn undo_action(row: &UserRow, env: &RowEnv, cx: &mut App) -> Option<AnyElement> {
    if AgentsStore::global(cx).read(cx).rewind_offered_for(&env.task_id) {
        return super::rewind::rewind_action(row, env, true, cx);
    }
    if AgentsStore::global(cx).read(cx).is_bash() {
        return reuse_action(row, env, cx);
    }
    let id = env.task_id.to_string();
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    if !top_row_prefix(s, &id).is_some_and(|p| row.id.starts_with(&p)) {
        return None;
    }
    let th = env.th;
    let (fg, hover) = (th.foreground, th.accent);
    let consequence = tr(
        "Removes this message and its reply from the thread. Your files and your draft stay as they are; the message stays recoverable.",
        "Retire ce message et sa réponse du fil. Tes fichiers et ton brouillon restent tels quels ; le message reste récupérable.",
    );
    let (element, label, detail, action): (&str, SharedString, SharedString, Option<bool>) = match s.undo_offer(&id, cx)
    {
        UndoOffer::Ready { turn, .. } => (
            "turn-edit-undo",
            tr_format!("Undo turn {turn}", "Annuler le tour {turn}").into(),
            consequence.into(),
            Some(true),
        ),
        UndoOffer::Blocked { reason, recover: true } => (
            "turn-edit-recover-row",
            EditAction::RecoverText.label().into(),
            reason.into(),
            Some(false),
        ),
        UndoOffer::Blocked { reason, recover: false } => {
            ("turn-edit-undo", tr("Undo", "Annuler").into(), reason.into(), None)
        }
        UndoOffer::Hidden => return None,
    };
    let tip = detail.clone();
    let epoch = s.epoch;
    let profile = s.draft_profile();
    let revision = s.transcript_revision(&id);
    let shown = row.id.clone();
    let order = s.thread_print(&id).order_digest();
    Some(
        Button::new(element)
            .accessibility_label(label.clone())
            .aria_description(detail)
            .disabled(action.is_none())
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
            .text_color(th.muted_fg)
            .when(action.is_none(), |b| b.opacity(0.5))
            .when(action.is_some(), |b| {
                b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg))
            })
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            .child(Icon::new(Lucide::CornerDownLeft).with_size(th.rem(0.75)))
            .child(label)
            .when_some(action, |b, undo| {
                b.on_click(move |_, _, cx| {
                    let store = AgentsStore::global(cx);
                    store.update(cx, |s, cx| {
                        if epoch != s.epoch
                            || profile != s.draft_profile()
                            || s.transcript_revision(&id) != revision
                            || !top_row_prefix(s, &id).is_some_and(|p| shown.starts_with(&p))
                            || order != s.thread_print(&id).order_digest()
                        {
                            return;
                        }
                        if undo {
                            s.undo_turn(&id, cx).detach()
                        } else {
                            s.recover_last_prompt(&id, cx);
                        }
                    });
                })
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
