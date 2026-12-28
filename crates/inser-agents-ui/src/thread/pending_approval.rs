//! Demande d'approbation en attente (`thread/PendingApproval.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié. Rendu de
//! chat/TimelinePendingApprovalRow.tsx, chat/ApprovalText.tsx et
//! chat/ComposerPendingApprovalActions.tsx (présentation « inline »).
//!
//! Au pied du fil, la demande se déplie avant de choisir la portée de l'autorisation.
//! Une carte `secret.call` dont l'identité n'a pas de valeur au coffre (`secret_request`)
//! demande aussi la valeur : saisie, elle part au coffre AVANT l'approbation, jamais par la carte.

mod details;
mod state;

use state::ApprovalState;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px, relative,
};
use inser_agents::derive::{repo_name, shown_project};
use inser_agents::harness::{AnswerDecision, Card};
use inser_agents::settings::secret_field::SecretField;
use inser_agents::store::AgentsStore;
use inser_agents::thread::approval::{
    ApprovalIcon, ApprovalOption, ApprovalPlacement, ApprovalTone, approval_text, approval_warning, card_options, card_presentation,
    option_help, vault_busy,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::{FONT_MONO, FONT_SANS};
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_bordered};
use inser_ui::typography::{self, leading, size};

use super::parts::{BlockLayout, WorkIcon, work_block, work_icon};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuState, step_index};

/// Ce qui est en cours : la valeur part au coffre, ou la réponse au harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Value,
    Answer,
}

/// Libellé du bouton d'une option, selon l'envoi en cours et la valeur saisie.
pub fn option_label(option: &ApprovalOption, busy: Option<Busy>, asked: bool, filled: bool) -> &'static str {
    if busy == Some(Busy::Value) && option.decision == AnswerDecision::Allow {
        tr("Sending to vault…", "Envoi au coffre…")
    } else if asked && option.decision == AnswerDecision::Allow && filled {
        tr("Approve with this value", "Approuver avec cette valeur")
    } else {
        option.label
    }
}

fn icon_of(icon: ApprovalIcon) -> WorkIcon {
    match icon {
        ApprovalIcon::Terminal => WorkIcon::Terminal,
        ApprovalIcon::SquarePen => WorkIcon::SquarePen,
        ApprovalIcon::Wrench => WorkIcon::Wrench,
        ApprovalIcon::Hammer => WorkIcon::Hammer,
    }
}

/// Borné aussi en colonnes, pour une commande ou un JSON entier sur une seule ligne.
/// L'original reste intact pour la consultation intégrale et la copie.
fn preview(text: &str, compact: bool) -> &str {
    let (mut rows, width) = if compact { (3, 40) } else { (7, 76) };
    let mut col = 0;
    for (offset, ch) in text.char_indices() {
        if ch == '\n' || col >= width {
            rows -= 1;
            if rows == 0 {
                return &text[..offset];
            }
            col = 0;
        }
        col += match ch {
            '\n' | '\r' => 0,
            '\t' => 4,
            _ => 1,
        };
    }
    text
}

pub struct PendingApproval {
    card: Card,
    /// Le travailleur dont c'est la demande, quand elle s'affiche chez son coordinateur.
    from: Option<SharedString>,
    state: Entity<ApprovalState>,
    secret: SecretField,
    value: Option<Entity<InputState>>,
    more: Entity<MenuState>,
    more_trigger: FocusHandle,
    focus: FocusHandle,
    expanded: bool,
    text_scroll: ScrollHandle,
    editor: Option<details::RefusalEditor>,
    diff: Option<details::Preview>,
    _subs: Vec<Subscription>,
}

impl PendingApproval {
    pub fn new(card: Card, from: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = ApprovalState::for_card(&card, cx);
        let more = cx.new(|cx| MenuState::new(cx));
        let mut subs = vec![cx.observe(&state, |_, _, cx| cx.notify()), cx.observe(&more, |_, _, cx| cx.notify())];
        let value = card.secret_request.as_ref().map(|asked| {
            let placeholder = tr_format!("Value for {}", "Valeur de {}", asked.identity);
            let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder));
            subs.push(cx.subscribe_in(&input, window, |this: &mut Self, input, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => {
                    this.secret.on_change(&input.read(cx).value());
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let allow = card_options(&this.card)
                        .into_iter()
                        .find(|o| o.placement == ApprovalPlacement::Primary && o.decision == AnswerDecision::Allow);
                    if let Some(option) = allow.filter(|_| this.secret.filled) {
                        this.respond(option, w, cx);
                    }
                }
                _ => {}
            }));
            input
        });
        Self {
            card, from, state, secret: SecretField::new(true), value, more,
            more_trigger: cx.focus_handle(), focus: cx.focus_handle(), expanded: false, text_scroll: ScrollHandle::new(),
            editor: None, diff: None, _subs: subs,
        }
    }

    fn close_more(&self, window: &mut Window, cx: &mut App) {
        self.more.update(cx, |m, cx| {
            m.close(None, window, cx);
            cx.notify();
        });
    }

    pub fn card(&self) -> &Card {
        &self.card
    }

    pub(super) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx) || self.more.read(cx).focus.is_focused(window)
    }

    /// Si le contenu d'une carte change, le prochain rendu la remonte avec des champs neufs.
    pub fn set_card(&mut self, card: Card, from: Option<SharedString>, cx: &mut Context<Self>) {
        if self.card != card {
            self.editor = None;
            self.value = None;
            self.diff = None;
            self.expanded = false;
            self.text_scroll.set_offset(Default::default());
        }
        self.card = card;
        self.from = from;
        cx.notify();
    }

    /// La valeur tapée (vidée du champ aussitôt).
    fn take_value(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let input = self.value.as_ref()?;
        let mut text = input.read(cx).value().to_string();
        input.update(cx, |i, cx| i.set_value("", window, cx));
        self.secret.take(&mut text)
    }

    fn can_respond(&self, s: &AgentsStore, cx: &App) -> bool {
        s.read_only_service().is_none() && self.state.read(cx).busy.is_none() && !s.answering_card(&self.card.id)
            && ApprovalState::current(&self.card, s, cx).as_ref() == Some(&self.state)
    }

    fn respond(&mut self, option: ApprovalOption, window: &mut Window, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if !self.can_respond(s, cx) || self.editor.is_some() || self.state.read(cx).note.is_some() {
            return;
        }
        self.diff = None;
        // Refuser : la valeur éventuellement tapée est jetée sans partir.
        let value = self.take_value(window, cx);
        let card = self.card.clone();
        let identity = self.card.secret_request.as_ref().map(|s| s.identity.clone());
        let store_value = match (value, identity) {
            (Some(v), Some(id)) if option.decision == AnswerDecision::Allow => Some((id, v)),
            _ => None,
        };
        let state = self.state.clone();
        let Some((identity, value)) = store_value else {
            if state.read(cx).refused.is_some() {
                state.update(cx, |state, cx| {
                    state.refused = None;
                    cx.notify();
                });
            }
            store.update(cx, |s, cx| s.answer(&card.id, option.decision, option.scope, cx)).detach();
            return;
        };
        if store.read(cx).secrets.op.is_some() {
            state.update(cx, |state, cx| {
                state.refused = Some(vault_busy().into());
                cx.notify();
            });
            return;
        }
        state.update(cx, |state, cx| {
            state.busy = Some(Busy::Value);
            state.refused = None;
            cx.notify();
        });
        // store::scrub ne remplace pas les chaînes de moins de quatre caractères.
        let scrubbed = value.trim().chars().count() >= 4;
        let stored = store.update(cx, |s, cx| s.set_secret_value(&identity, value, cx));
        cx.spawn(async move |_, cx| {
            let ok = stored.await;
            store.update(cx, |s, cx| {
                if ApprovalState::current(&card, s, cx).as_ref() != Some(&state) {
                    return;
                }
                state.update(cx, |state, cx| {
                    state.busy = None;
                    if !ok {
                        state.refused = Some(s.secrets.action_error.as_ref().filter(|_| scrubbed).cloned().unwrap_or_else(|| {
                            tr(
                                "The vault could not save the value. Check it and try again.",
                                "Le coffre n’a pas pu enregistrer la valeur. Vérifie-la et réessaie.",
                            ).into()
                        }));
                    }
                    cx.notify();
                });
                if !ok {
                    s.dismiss_secrets_error(cx);
                } else if !s.answering_card(&card.id) {
                    s.answer(&card.id, option.decision, option.scope, cx).detach();
                }
            });
        }).detach();
    }
}

impl Render for PendingApproval {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let Some(card) = s.cards.get(&self.card.id).filter(|card| card.task_id == self.card.task_id) else {
            self.editor = None;
            self.value = None;
            return div();
        };
        if ApprovalState::current(card, s, cx).as_ref() != Some(&self.state) {
            *self = Self::new(card.clone(), self.from.clone(), window, cx);
        }
        let th = ThreadTheme::get(cx);
        let presentation = card_presentation(&self.card);
        let options = card_options(&self.card);
        let primary: Vec<ApprovalOption> = options.iter().filter(|o| o.placement == ApprovalPlacement::Primary).cloned().collect();
        let more: Vec<ApprovalOption> = options.iter().filter(|o| o.placement == ApprovalPlacement::More).cloned().collect();
        let s = store.read(cx);
        let busy = self.state.read(cx).busy.or_else(|| s.answering_card(&self.card.id).then_some(Busy::Answer));
        let read_only = s.read_only_service();
        let note_offered = read_only.is_none() && s.denial_note_offered(&self.card);
        let diff_offered = s.card_write_diff_offered(&self.card);
        if busy.is_some() || !diff_offered {
            self.diff = None;
        }
        if busy.is_some() || !note_offered {
            self.editor = None;
        } else {
            self.restore_refusal(window, cx);
        }
        let text = if diff_offered { details::write_summary(&self.card) } else { approval_text(&self.card) };
        let text = if text.is_empty() { presentation.label.to_string() } else { text };
        let asked = self.card.secret_request.clone().filter(|_| read_only.is_none());
        let filled = self.secret.filled;
        let compact = window.viewport_size().height < th.rem(40.0);
        // À hauteur réduite le diff remplace le résumé. Sa cible doit rester
        // identifiable sans remonter le fil pour retrouver le chemin.
        let diff_path = self.card.input.get("path").and_then(|v| v.as_str()).filter(|path| {
            !path.is_empty() && compact && matches!(self.diff, Some(details::Preview::Lines { .. })) && self.editor.is_none()
        });
        let short = preview(&text, compact);
        let clipped = diff_path.is_none() && short.len() < text.len();
        let shown: SharedString = if clipped && !self.expanded {
            format!("{}…", short.trim_end()).into()
        } else {
            text.into()
        };
        let header = div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(6.0))
            .child(work_icon(icon_of(presentation.icon), th.warning))
            .child(
                div()
                    .id("approval-status")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr("Awaiting approval", "En attente d'approbation"))
                    .aria_description(diff_path.unwrap_or(presentation.label).to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                    .text_color(th.warning_fg)
                    .child(diff_path.unwrap_or(presentation.label).to_owned())
                    .when_some(diff_path, |d, path| {
                        let path = path.to_owned();
                        d.tooltip(move |w, cx| inser_ui::primitives::tooltip(path.clone(), w, cx))
                    }),
            )
            .when(clipped, |d| {
                let label = if self.expanded { tr("Show less", "Réduire") } else { tr("Show all", "Afficher tout") };
                d.child(
                    Button::new("approval-expand")
                        .accessibility_label(label)
                        .aria_expanded(self.expanded)
                        .flex_none()
                        .h(th.rem(1.5))
                        .px(px(6.0))
                        .gap(px(3.0))
                        .rounded(px(if th.studio { 6.0 } else { 5.0 }))
                        .text_color(th.muted_fg)
                        .cursor_pointer()
                        .hover(move |d| d.bg(th.accent).text_color(th.foreground))
                        .focus_visible(move |d| d.shadow(vec![focus_ring(th.ring)]))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.expanded = !this.expanded;
                            this.text_scroll.set_offset(Default::default());
                            cx.notify();
                        }))
                        .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
                            if !this.expanded {
                                return;
                            }
                            let page = this.text_scroll.bounds().size.height;
                            let mut offset = this.text_scroll.offset();
                            offset.y += match e.keystroke.key.as_str() {
                                "down" => -px(20.0),
                                "up" => px(20.0),
                                "pagedown" => -page,
                                "pageup" => page,
                                _ => return,
                            };
                            this.text_scroll.set_offset(offset);
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(label)
                        .child(Icon::new(if self.expanded { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(12.0))),
                )
            });

        let mut details = div()
            .id(SharedString::from(format!("approval-{}", self.card.id)))
            .track_focus(&self.focus)
            .role(gpui_kit::Role::Group)
            .aria_label(presentation.label)
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .p(px(if compact { 8.0 } else { 12.0 }))
            .gap(px(if compact { 5.0 } else { 8.0 }))
            .text_size(th.text(size::XS))
            .child(header)
            .when_some(self.from.clone(), |d, from| {
                d.child(div().truncate().text_color(th.muted_fg).child(tr_format!("Worker “{from}”", "Travailleur « {from} »")))
            })
            // Session à plusieurs dossiers : où cette demande écrit. L'accord ne vaut que là.
            .when_some(self.card.root.clone(), |d, root| {
                let name = shown_project(&repo_name(&root.path));
                let role = if root.primary { tr("Project", "Projet") } else { tr("Additional folder", "Dossier supplémentaire") };
                let path = root.path.clone();
                let label = format!("{role}, {name}, {path}");
                d.child(
                    div().id("approval-folder").role(gpui_kit::Role::Label).aria_label(label)
                        .flex().items_center().min_w_0().gap(px(6.0)).text_color(th.muted_fg)
                        .child(Icon::new(Lucide::Folder).with_size(px(12.0)).flex_none())
                        .child(div().flex_none().text_color(th.foreground).child(format!("{role} · {name}")))
                        .child(div().flex_1().min_w_0().truncate().text_ellipsis_start().child(path.clone()))
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(path.clone(), w, cx))
                        .test_support(),
                )
            })
            // L'avertissement du harness (Docker), en entier : jamais coupé ni en infobulle.
            .when_some(approval_warning(&self.card), |d, warning| d.child(
                div()
                    .id("approval-warning")
                    .role(gpui_kit::Role::Label)
                    .aria_label(warning.clone())
                    .w_full()
                    .min_w_0()
                    .text_color(th.warning_fg)
                    .child(super::rows_view::selectable(SharedString::from(format!("approval-warning-{}", self.card.id)), warning, &th))
                    .test_support(),
            ))
            .when(diff_path.is_none(), |d| d.child(
                div()
                    .id("approval-text")
                    .role(gpui_kit::Role::Label)
                    .aria_label(shown.clone())
                    .w_full()
                    .min_w_0()
                    .when(clipped && self.expanded, |d| {
                        // Le texte long défile entre les commandes, même à 720 × 480.
                        let height = (window.viewport_size().height - th.rem(24.0)).clamp(px(84.0), px(420.0));
                        d.max_h(height).overflow_y_scroll().track_scroll(&self.text_scroll)
                    })
                    .rounded(px(7.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(th.code_background)
                    .th_role(typography::CODE_BLOCK, &th)
                    .text_color(th.foreground)
                    .child(super::rows_view::selectable(SharedString::from(format!("approval-text-{}", self.card.id)), shown, &th))
                    .test_support(),
            ));
        if let (Some(asked), Some(input)) = (asked.as_ref(), self.value.as_ref()) && self.editor.is_none() {
            details = details.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_color(th.muted_fg)
                            .child(tr("No value in the vault for identity ", "Aucune valeur au coffre pour l'identité "))
                            .child(div().font_family(FONT_MONO).text_color(th.foreground).child(asked.identity.clone()))
                            .child(tr_format!(
                                ", which is sent to {}. Enter a value to continue.",
                                ", envoyée à {}. Saisis-la pour que l'appel parte :", asked.hosts.join(", "))),
                    )
                    .child(
                        div()
                            .h(px(28.0))
                            .w_full()
                            .max_w(px(320.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(th.border)
                            .px(px(8.0))
                            .th_role(typography::CODE_INLINE, &th)
                            .child(inser_ui::field::bare_input(input, typography::CODE_INLINE, cx).disabled(busy.is_some())),
                    )
                    .child(div().text_color(th.muted_fg).child(
                        tr(
                            "Use at least 8 characters with no leading or trailing spaces. The value goes to this machine’s vault, never to the agent, and won’t be shown again. Without a value, the call will be denied.",
                            "8 caractères au moins, sans espace autour. Elle part au coffre de la machine, jamais à l'agent, et n'est plus affichée. Sans valeur, l'appel est refusé à l'agent.",
                        ),
                    ))
                    .when_some(self.state.read(cx).refused.clone(), |d, why| {
                        d.child(div().id("approval-refused").role(gpui_kit::Role::Label).aria_label(why.clone())
                            .text_color(th.destructive).child(why).test_support())
                    }),
            );
        }
        if let Some(taint) = self.card.taint.clone() {
            details = details.child(div().text_color(th.muted_fg).child(super::rows_view::selectable(SharedString::from(format!("approval-taint-{}", self.card.id)), taint, &th)));
        }
        if diff_offered && busy.is_none() {
            details = details.child(self.write_preview(compact, cx));
        }
        if let Some(editor) = &self.editor {
            // La confirmation dit ce que couvre le refus, comme « Refuser » (un tour, parfois).
            let deny_help = options.iter().find(|o| o.decision == AnswerDecision::Deny)
                .map(|o| SharedString::from(option_help(&self.card, o))).unwrap_or_default();
            return work_block(
                BlockLayout::Standalone,
                details.child(editor.render(deny_help, window, cx)).line_height(relative(leading::NORMAL)).text_color(th.foreground),
            );
        }
        let inline = |id: SharedString, text: &'static str, tone: ApprovalTone| {
            let color = match tone {
                ApprovalTone::Default => th.foreground,
                ApprovalTone::Muted => th.muted_fg,
            };
            Button::new(id)
                .accessibility_label(text)
                .disabled(busy.is_some())
                .flex_none()
                .min_h(th.rem(1.75))
                .px(px(10.0))
                .rounded(px(if th.studio { 8.0 } else { 7.0 }))
                .gap(px(4.0))
                .when(tone == ApprovalTone::Default, |d| d.bg(th.accent).border_1().border_color(th.border))
                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                .text_color(color)
                .when(busy.is_some(), |d| d.opacity(0.64))
                .when(busy.is_none(), |d| d.cursor_pointer().hover(move |s| s.bg(alpha(th.foreground, 0.12)).text_color(th.foreground)))
                .focus_visible(move |d| d.shadow(vec![if tone == ApprovalTone::Default { focus_ring_bordered(th.ring) } else { focus_ring(th.ring) }]))
                .child(text)
        };
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(6.0));
        for option in primary {
            let label = option_label(&option, busy, asked.is_some(), filled);
            let help = SharedString::from(option_help(&self.card, &option));
            let o = option.clone();
            actions = actions.child(
                inline(format!("approve-{}", option.key).into(), label, option.tone)
                    .aria_description(help.clone())
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(help.clone(), w, cx))
                    .when(busy.is_none(), |d| d.on_click(cx.listener(move |this, _, window, cx| this.respond(o.clone(), window, cx)))),
            );
        }
        if !more.is_empty() || note_offered {
            let enabled = vec![true; more.len() + usize::from(note_offered)];
            let menu = self.more.read(cx);
            let open = menu.open;
            let active = menu.active;
            let menu_focus = menu.focus.clone();
            let mut items: Vec<_> = more
                .iter()
                .enumerate()
                .map(|(i, option)| {
                    let o = option.clone();
                    MenuItem::new(("approval-more", i)).name(option.label).active(active == Some(i)).child(option.label).on_select(cx.listener(move |this, _, window, cx| {
                        this.close_more(window, cx);
                        this.respond(o.clone(), window, cx);
                    }))
                })
                .collect();
            if note_offered {
                let label = tr("Deny with a reason…", "Refuser avec un motif…");
                items.push(
                    MenuItem::new("approval-with-note").name(label).active(active == Some(more.len())).child(label)
                        .on_select(cx.listener(|this, _, window, cx| this.edit_refusal(window, cx))),
                );
            }
            let more_options = more.clone();
            actions = actions.child(
                div()
                    .relative()
                    .child(
                        inline("approval-more-trigger".into(), tr("More", "Plus"), ApprovalTone::Muted)
                            .track_focus(&self.more_trigger)
                            .aria_expanded(open)
                            .aria_description(if note_offered { tr(
                                "More options, including denying with a reason",
                                "Autres options, dont le refus avec un motif",
                            ) } else { tr(
                                "Permissions for this turn or session",
                                "Autorisations pour le tour ou la session",
                            ) })
                            .child(Icon::new(Lucide::ChevronDown).with_size(px(12.0)))
                            .when(busy.is_none(), |d| d.on_click(cx.listener(|this, _, window, cx| {
                                this.more.update(cx, |m, cx| m.toggle_popup(Some(0), window, cx));
                            }))),
                    )
                    .when(open, |d| {
                        d.child(
                            MenuPopup::localized("approval-more-menu", "More approval options", "Plus d'options d'approbation")
                                .align(MenuAlign::End)
                                .active_index(active)
                                .track_focus(&menu_focus)
                                .on_key({
                                    let this = cx.entity().downgrade();
                                    move |key, window, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            match key {
                                                MenuKey::Close => this.close_more(window, cx),
                                                MenuKey::Step(s) => this.more.update(cx, |m, cx| {
                                                    m.active = step_index(&enabled, m.active, s);
                                                    cx.notify();
                                                }),
                                                MenuKey::Activate => {
                                                    let active = this.more.read(cx).active;
                                                    if let Some(o) = active.and_then(|i| more_options.get(i)).cloned() {
                                                        this.close_more(window, cx);
                                                        this.respond(o, window, cx);
                                                    } else if note_offered && active == Some(more_options.len()) {
                                                        this.edit_refusal(window, cx);
                                                    }
                                                }
                                            }
                                        });
                                    }
                                })
                                .on_close({
                                    let this = cx.weak_entity();
                                    move |window, cx| {
                                        let _ = this.update(cx, |this, cx| this.close_more(window, cx));
                                    }
                                })
                                .children(items),
                        )
                    }),
            );
        }
        if let Some(reason) = read_only {
            actions = div().text_color(th.muted_fg).child(reason);
        }
        work_block(
            BlockLayout::Standalone,
            details
                .child(actions)
                .line_height(relative(leading::NORMAL))
                .text_color(th.foreground),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::Scope;

    #[test]
    fn apercu_de_la_demande_sans_coupure_utf8() {
        assert_eq!(preview("un\ndeux\ntrois", true), "un\ndeux\ntrois");
        assert_eq!(preview("un\ndeux\ntrois\nquatre", true), "un\ndeux\ntrois");
        let text = "é".repeat(121);
        assert_eq!(preview(&text, true), "é".repeat(120));
        assert_eq!(preview(&text, false), text);
        assert_eq!(preview(&"😀".repeat(534), false).chars().count(), 532);
    }

    #[test]
    fn libelles_des_boutons() {
        let options = inser_agents::thread::approval::approval_options(false);
        let allow = options.iter().find(|o| o.decision == AnswerDecision::Allow).cloned().unwrap_or_else(|| panic!("allow"));
        let deny = options.iter().find(|o| o.decision == AnswerDecision::Deny).cloned().unwrap_or_else(|| panic!("deny"));
        assert_eq!(option_label(&allow, None, false, false), "Approve");
        assert_eq!(option_label(&allow, None, true, true), "Approve with this value");
        assert_eq!(option_label(&allow, Some(Busy::Value), true, true), "Sending to vault…");
        assert_eq!(option_label(&deny, Some(Busy::Value), true, true), "Deny");
        assert_eq!(allow.scope, Scope::Once);
    }
}
