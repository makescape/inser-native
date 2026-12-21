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
use inser_agents::store::history::{EditOp, EditPhase, TurnEditState, UndoOffer};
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
    // Le brouillon peut changer (« Ajouter à mon brouillon ») sans que le store le dise.
    let drafts = DraftsStore::global(cx);
    window.use_keyed_state(
        SharedString::from(format!("turn-edit-drafts-{id}")),
        cx,
        move |_, cx| cx.observe(&drafts, |_, _, cx| cx.notify()),
    );
    let displayed = input_for(id, cx);
    let model = panel_model(&displayed)?;
    let store = AgentsStore::global(cx);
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
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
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
            .child(label.clone())
            .when(enabled, |b| {
                b.on_click(move |_, _, cx| {
                    let current = AgentsStore::global(cx);
                    if current.read(cx).epoch == epoch
                        && current.read(cx).draft_profile() == shown_profile
                        && input_for(&id, cx) == display
                    {
                        act(&id, action, cx)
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
            .gap(px(4.0))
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
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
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
                    )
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
