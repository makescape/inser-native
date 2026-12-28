//! Page « Approbations » (`settings/ApprovalsPage.tsx`, lot 5, AC-5.2) : « En attente », les
//! cartes de toutes les sessions (celles des chats latéraux, cachés de la liste, rattachées à leur
//! session mère), une choisie avec sa requête, son dossier et sa session ; la réponse part par le
//! même chemin que le fil (`answer` du store, portées de `card_options`). Une demande de
//! confiance montre son détail avec `TrustDock` ; une carte qui attend la valeur d'un secret
//! renvoie à la session, seule à la prendre. « Historique » : les décisions lues au journal
//! (`permission.decided`).

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{AnswerDecision, Card, RequestKind};
use inser_agents::now_ms;
use inser_agents::settings::follow::{clock, decisions_of, pending_cards};
use inser_agents::settings::journal::{JournalFilter, JournalPages};
use inser_agents::settings::page_models::{approvals_help_of, decision_row, history_empty};
use inser_agents::settings::page_text::card_title;
use inser_agents::settings::session_link::{open_task, task_info};
use inser_agents::store::AgentsStore;
use inser_agents::thread::approval::{ApprovalOption, ApprovalTone, approval_text, approval_warning, bash_https, card_options, docker, kernel_connect, option_help};
use inser_agents_ui::thread::trust_dock::TrustDock;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, group, page_head, pending, row, selectable};

use super::providers::refresh_button;
use crate::roles;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography::{self, Typography as _, size};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Pending,
    History,
}

/// Un bouton du pied du détail, dans l'ordre d'affichage (`Spacer` : ce qui suit est à droite).
/// `help` : ce que couvre la réponse, comme dans le fil (`option_help`).
#[derive(Clone, Debug, PartialEq)]
pub enum DetailButton {
    Answer { option: ApprovalOption, tone: Tone, help: String },
    Open { label: &'static str, tone: Tone },
    Spacer,
}

/// Les boutons du détail d'une carte : refus (sauf confiance, que `TrustDock` tranche), « Ouvrir
/// la session » si la fenêtre la connaît, puis les autorisations ; une carte qui attend la valeur
/// d'un secret n'offre que le refus et « Saisir la valeur dans la session ».
pub fn detail_buttons(card: &Card, known: bool) -> Vec<DetailButton> {
    let trust = card.kind == RequestKind::Trust;
    let secret = card.secret_request.is_some();
    let options = card_options(card);
    let open = known.then_some(if secret {
        DetailButton::Open { label: tr("Enter value in session", "Saisir la valeur dans la session"), tone: Tone::Raised }
    } else {
        DetailButton::Open { label: tr("Open session", "Ouvrir la session"), tone: Tone::Ghost }
    });
    let mut out = Vec::new();
    if !trust && let Some(deny) = options.iter().find(|o| o.decision == AnswerDecision::Deny) {
        out.push(DetailButton::Answer { option: deny.clone(), tone: Tone::Danger, help: option_help(card, deny) });
    }
    if !secret {
        out.extend(open.clone());
    }
    out.push(DetailButton::Spacer);
    if secret {
        out.extend(open);
    } else if !trust {
        out.extend(options.into_iter().filter(|o| o.decision == AnswerDecision::Allow).map(|o| {
            // L'action principale du fil : « Approuver », ou « Autoriser pour ce tour » quand la carte l'annonce.
            let tone = if o.tone == ApprovalTone::Default { Tone::Raised } else { Tone::Default };
            DetailButton::Answer { help: option_help(card, &o), option: o, tone }
        }));
    }
    out
}

/// La carte choisie : celle demandée si elle attend encore, sinon la première.
pub fn selected_card<'a>(cards: &[&'a Card], chosen: Option<&str>) -> Option<&'a Card> {
    cards.iter().find(|c| Some(c.id.as_str()) == chosen).or(cards.first()).copied()
}

/// « Plus ancien » sous une liste lue par pages, ou l'échec de la page suivante.
pub fn older_button(journal: &Entity<JournalPages>, cx: &App) -> Option<AnyElement> {
    let j = journal.read(cx);
    if !j.shows_older() {
        return None;
    }
    let t = cx.tokens();
    let journal = journal.clone();
    Some(
        div()
            .mt(px(12.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                Button::new("journal-older")
                    .label(if j.older { tr("Loading…", "Lecture…") } else { tr("Load older entries", "Plus ancien") })
                    // Inactif pendant toute lecture (relecture comprise) : deux lectures ne se croisent pas.
                    .disabled(j.reading())
                    .on_click(move |_, _, cx| journal.update(cx, |j, cx| j.load_older(cx)).detach()),
            )
            .when_some(j.older_error.clone(), |d, e| {
                d.child(div().min_w_0().flex_1().text_role(typography::DESCRIPTION, cx).text_color(t.diag_error).child(selectable("journal-older-error", &e, cx)))
            })
            .into_any_element(),
    )
}

/// Corps d'une liste lue au journal quand elle n'a rien à montrer : absent, refus, lecture. `None`
/// quand des événements sont là.
pub(crate) fn journal_state(journal: &Entity<JournalPages>, cx: &App) -> Option<AnyElement> {
    let j = journal.read(cx);
    if j.missing {
        return Some(pending(tr("Unavailable with this version of the harness.", "Non disponible avec cette version du harness."), cx));
    }
    if let Some(error) = j.error.clone() {
        let t = cx.tokens();
        let journal = journal.clone();
        return Some(
            row()
                .child(div().min_w_0().flex_1().text_color(t.diag_error).child(selectable("journal-error", &tr_format!(
                    "Could not read the log. {error}",
                    "Journal illisible : {error}"), cx)))
                .child(Button::new("journal-retry").label(tr("Retry", "Réessayer")).on_click(move |_, _, cx| journal.update(cx, |j, cx| j.reload(cx)).detach()))
                .into_any_element(),
        );
    }
    if j.events.is_none() {
        return Some(pending(tr("Loading log…", "Lecture du journal…"), cx));
    }
    None
}

/// Bouton « Relire le journal » (24 px), grisé pendant une lecture.
pub(crate) fn reload_button(id: &'static str, journal: &Entity<JournalPages>, cx: &App) -> AnyElement {
    let loading = journal.read(cx).loading;
    let journal = journal.clone();
    // L'icône tourne pendant la lecture (`animate-spin`).
    refresh_button(id, tr("Refresh log", "Relire le journal"), loading, loading, move |_, _, cx| journal.update(cx, |j, cx| j.reload(cx)).detach(), cx)
}

pub struct ApprovalsPage {
    store: Entity<AgentsStore>,
    tab: Tab,
    chosen: Option<String>,
    /// La carte dont la réponse est en vol.
    busy: Option<String>,
    /// L'historique, lu à chaque passage sur l'onglet.
    history: Option<Entity<JournalPages>>,
    tabs_focus: FocusHandle,
    list_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ApprovalsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self {
            store,
            tab: Tab::Pending,
            chosen: None,
            busy: None,
            history: None,
            tabs_focus: cx.focus_handle().tab_stop(true),
            list_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab || (tab == Tab::History && self.store.read(cx).is_bash()) {
            return;
        }
        self.tab = tab;
        self.history = match tab {
            Tab::History => {
                let journal = cx.new(|cx| JournalPages::new(JournalFilter::kind("permission.decided"), cx));
                self._subscriptions.push(cx.observe(&journal, |_, _, cx| cx.notify()));
                Some(journal)
            }
            Tab::Pending => None,
        };
        cx.notify();
    }

    fn respond(&mut self, card_id: String, option: ApprovalOption, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(card_id.clone());
        cx.notify();
        // Un refus du harness est notifié par le store ; la carte reste là, ici et dans la session.
        let task = self.store.update(cx, |s, cx| s.answer(&card_id, option.decision, option.scope, cx));
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn on_list_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let down = match e.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        cx.stop_propagation();
        let store = self.store.read(cx);
        let cards = pending_cards(store.cards.values());
        let Some(selected) = selected_card(&cards, self.chosen.as_deref()) else { return };
        let at = cards.iter().position(|c| c.id == selected.id).unwrap_or(0);
        let next = if down { (at + 1).min(cards.len() - 1) } else { at.saturating_sub(1) };
        self.chosen = cards.get(next).map(|c| c.id.clone());
        cx.notify();
    }

    fn tab_button(&self, tab: Tab, label: &'static str, count: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let on = self.tab == tab;
        div()
            .id(SharedString::from(format!("agents-approvals-tab-{tab:?}")))
            .role(gpui_kit::Role::Tab)
            .aria_label(label)
            .aria_selected(on)
            .flex()
            .control(Control::LG, (26.0, 6.0), cx)
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .text_role(typography::TAB, cx)
            .cursor_pointer()
            .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
            .when(!on, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
            .on_click(cx.listener(move |this, _, w, cx| {
                w.focus(&this.tabs_focus, cx);
                this.set_tab(tab, cx);
            }))
            .child(label)
            .when_some(count, |d, n| d.child(div().text_size(typography::scaled(size::XS, cx)).tabular_nums().text_color(t.fg_faint).child(n.to_string())))
            .into_any_element()
    }

    fn card_item(&self, card: &Card, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let info = task_info(self.store.read(cx), &card.task_id);
        let what = if bash_https(card) || kernel_connect(card) || docker(card) {
            approval_text(card).lines().next().unwrap_or(card_title(card)).to_owned()
        } else if card.summary.is_empty() { card_title(card).to_string() } else { card.summary.clone() };
        let id = card.id.clone();
        let title: SharedString = info.title.clone().into();
        let name: SharedString = format!("{title} · {what}").into();
        div()
            .id(SharedString::from(format!("approval-card-{}", card.id)))
            // La carte choisie montre son détail à côté : un onglet (vertical), dont l'état
            // sélectionné est lisible (celui d'un bouton ne l'est pas sur macOS).
            .role(gpui_kit::Role::Tab)
            .aria_label(name)
            .aria_selected(on)
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(8.0))
            .px(px(10.0))
            .py(px(8.0))
            .when(on, |d| d.bg(t.fills().selected))
            .when(!on, |d| d.hover(move |s| s.bg(t.group_hover)))
            .on_click(cx.listener(move |this, _, w, cx| {
                w.focus(&this.list_focus, cx);
                this.chosen = Some(id.clone());
                cx.notify();
            }))
            .child(
                div()
                    .id(SharedString::from(format!("approval-card-title-{}", card.id)))
                    .truncate()
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg)
                    .tooltip(move |w, cx| tooltip(title.clone(), w, cx))
                    .child(info.title.clone()),
            )
            .child(div().truncate().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr_format!(
                "{}{} · turn {}",
                "{}{} · tour {}",
                if info.side { tr("side chat · ", "chat latéral · ") } else { "" },
                info.project.clone().unwrap_or_else(|| tr("session unavailable in this window", "session inconnue de la fenêtre").into()),
                card.turn
            )))
            .child(div().truncate().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(what))
            .into_any_element()
    }

    fn detail(&self, card: &Card, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let info = task_info(self.store.read(cx), &card.task_id);
        let trust = card.kind == RequestKind::Trust;
        let busy = self.busy.as_deref() == Some(card.id.as_str());
        let text_of = approval_text(card);
        let label = |l: &'static str| div().text_color(t.fg_muted).w(px(88.0)).flex_none().child(l);
        let mono = |v: String| div().min_w_0().flex_1().truncate().text_role(roles::MONO, cx).text_color(t.fg_soft).child(v);
        let dl = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .px(px(14.0))
            .pt(px(10.0))
            .text_role(typography::LABEL, cx)
            .child(
                div().flex().gap(px(12.0)).child(label("Session")).child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(t.fg)
                        .child(info.title.clone())
                        .when(info.side, |d| d.child(div().text_color(t.fg_muted).child(tr(" · side chat", " · chat latéral")))),
                ),
            )
            .when_some(info.repo.clone(), |d, repo| d.child(div().flex().gap(px(12.0)).child(label(tr("Folder", "Dossier"))).child(mono(repo))))
            .child(div().flex().gap(px(12.0)).child(label("Session")).child(mono(card.task_id.clone())));

        let mut body = div().flex().flex_col().gap(px(10.0)).px(px(14.0)).pt(px(12.0)).pb(px(14.0));
        if let Some(taint) = &card.taint {
            body = body.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(selectable("approval-taint", taint, cx)));
        }
        if let Some(secret) = &card.secret_request {
            body = body.child(
                div()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_soft)
                    .child(tr("The identity ", "L'identité "))
                    .child(div().font_family(FONT_MONO).text_color(t.fg).child(secret.identity.clone()))
                    .child(tr_format!(
                        " has no value yet. Enter it in the session. It will only be sent to {}.",
                        " n'a pas encore de valeur : elle se saisit dans la session, jamais ici. Elle ne sera envoyée qu'à {}.",
                        secret.hosts.join(", ")
                    )),
            );
        }
        if trust {
            // Le détail de la confiance tel que la session le montre : ses déclarations et ses deux réponses.
            body = body.child(div().rounded(px(12.0)).child(TrustDock::new(card.clone())));
        } else {
            // L'avertissement remplace le résumé du harness, qui le répète avec la commande.
            if let Some(warning) = approval_warning(card) {
                body = body.child(div().text_role(typography::LABEL, cx).text_color(t.diag_warning).child(selectable("approval-warning", &warning, cx)));
            } else if !bash_https(card) && !kernel_connect(card) && !card.summary.is_empty() && card.summary != text_of {
                body = body.child(div().text_role(typography::LABEL, cx).text_color(t.fg_soft).child(selectable("approval-summary", &card.summary, cx)));
            }
            body = body.child(
                div()
                    .id("approval-request")
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .rounded(px(8.0))
                    .bg(t.panel)
                    .p(px(10.0))
                    .text_role(typography::CODE_BLOCK, cx)
                    .text_color(t.fg)
                    // Sélectionnable et copiable (`select-text`) ; affiché comme texte, jamais interprété.
                    .child(selectable(SharedString::from(format!("approval-request-{}", card.id)), &text_of, cx)),
            );
        }
        let mut buttons = div().flex().flex_wrap().items_center().gap(px(8.0));
        for (i, b) in detail_buttons(card, info.known).into_iter().enumerate() {
            buttons = match b {
                DetailButton::Spacer => buttons.child(div().flex_1()),
                DetailButton::Open { label, tone } => {
                    let task = card.task_id.clone();
                    buttons.child(
                        Button::new(("approval-open", i))
                            .tone(tone)
                            .icon(Lucide::ArrowUpRight)
                            .label(label)
                            .on_click(move |_, _, cx| open_task(&task, cx)),
                    )
                }
                DetailButton::Answer { option, tone, help } => {
                    let id = card.id.clone();
                    let label = option.label;
                    buttons.child(
                        Button::new(("approval-answer", i))
                            .tone(tone)
                            .label(label)
                            .title(help.clone())
                            .description(help)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.respond(id.clone(), option.clone(), cx))),
                    )
                }
            };
        }
        body = body.child(buttons);

        div()
            .min_w_0()
            .when(!compact, |d| d.flex_1())
            .when(compact, |d| d.w_full().flex_none())
            .overflow_hidden()
            .rounded(px(12.0))
            .bg(t.group)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(t.group_line)
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(div().flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::Shield).with_size(px(14.0))))
                    .child(
                        div()
                            .id("approval-detail-title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(card_title(card))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_role(typography::ROW_TITLE.weight(FontWeight::SEMIBOLD), cx)
                            .text_color(t.fg)
                            .child(card_title(card)),
                    )
                    .child(div().flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(tr_format!("Turn {}", "Tour {}", card.turn))),
            )
            .child(dl)
            .child(body)
            .into_any_element()
    }

    fn pending_list(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let cards: Vec<Card> = pending_cards(self.store.read(cx).cards.values()).into_iter().cloned().collect();
        let refs: Vec<&Card> = cards.iter().collect();
        let Some(selected) = selected_card(&refs, self.chosen.as_deref()).cloned() else {
            let message = if self.store.read(cx).is_bash() {
                tr(
                    "No pending requests. A request that needs your answer appears here and in its session, and its card says what an approval covers. In Auto, Claude Code may run Docker without a card during a turn sent from this window.",
                    "Aucune demande en attente. Une demande qui attend ta réponse apparaît ici et dans sa session, et sa carte dit ce que couvre un accord. En Auto, Claude Code peut lancer Docker sans carte pendant un tour envoyé depuis cette fenêtre.",
                )
            } else {
                tr(
                    "No pending decisions. Permission requests appear here and in their sessions.",
                    "Rien à décider. Les demandes d’autorisation apparaissent ici et dans leur session.",
                )
            };
            return group([pending(message, cx)], cx).into_any_element();
        };
        let t = *cx.tokens();
        let items: Vec<AnyElement> = cards.iter().map(|c| self.card_item(c, c.id == selected.id, cx)).collect();
        div()
            .flex()
            .items_start()
            .when(compact, |d| d.flex_col())
            .gap(px(16.0))
            .child(
                div()
                    .id("agents-approvals-list")
                    .role(gpui_kit::Role::TabList)
                    .track_focus(&self.list_focus)
                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.on_list_key(e, cx)))
                    .flex()
                    .flex_col()
                    .when(!compact, |d| d.w(px(232.0)))
                    .when(compact, |d| d.w_full())
                    .flex_none()
                    .gap(px(1.0))
                    .overflow_hidden()
                    .rounded(px(12.0))
                    .bg(t.group)
                    .p(px(4.0))
                    .children(items),
            )
            .child(self.detail(&selected, compact, cx))
            .into_any_element()
    }

    fn history(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(journal) = self.history.clone() else { return div().into_any_element() };
        let t = *cx.tokens();
        let now = now_ms();
        let (events, more) = {
            let j = journal.read(cx);
            (j.events.clone(), j.more)
        };
        let shown: Vec<_> = events.as_deref().map(decisions_of).unwrap_or_default().into_iter().cloned().collect();
        let body: Vec<AnyElement> = match journal_state(&journal, cx) {
            Some(state) => vec![state],
            None if shown.is_empty() => vec![pending(history_empty(more), cx)],
            None => {
                let store = self.store.read(cx);
                shown
                    .iter()
                    .map(|e| {
                        let d = decision_row(store, e);
                        let task = d.task_id.clone();
                        row()
                            .items_start()
                            .py(px(10.0))
                            .child(
                                div()
                                    .w(px(68.0))
                                    .flex_none()
                                    .text_role(typography::LABEL.weight(FontWeight::MEDIUM), cx)
                                    .text_color(if d.allowed { t.git_added } else { t.diag_error })
                                    .child(if d.allowed { tr("Allowed", "Autorisé") } else { tr("Denied", "Refusé") }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_role(typography::ROW_TITLE, cx)
                                            .text_color(t.fg)
                                            .child(d.title.clone())
                                            .when(d.side, |x| x.child(div().text_color(t.fg_muted).child(tr(" · side chat", " · chat latéral")))),
                                    )
                                    .child(div().truncate().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(d.meta.clone()))
                                    .when_some(d.reason.clone(), |x, r| {
                                        x.child(
                                            div()
                                                .text_role(typography::DESCRIPTION, cx)
                                                .text_color(t.fg_soft)
                                                .child(selectable(SharedString::from(format!("decision-reason-{}", e.seq)), &r, cx)),
                                        )
                                    }),
                            )
                            .child(div().flex_none().pt(px(1.0)).text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(clock(e.ts_ms, now)))
                            .when(d.known, |x| {
                                x.child(
                                    Button::new(SharedString::from(format!("decision-open-{}", e.seq)))
                                        .tone(Tone::Ghost)
                                        .label(tr("Open", "Ouvrir"))
                                        .on_click(move |_, _, cx| open_task(&task, cx)),
                                )
                            })
                            .into_any_element()
                    })
                    .collect()
            }
        };
        div()
            .child(
                div()
                    .mx(px(2.0))
                    .mb(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .id("approvals-history-title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(tr("Logged decisions", "Décisions du journal"))
                            .text_role(typography::SECTION_HEADER, cx)
                            .text_color(t.fg)
                            .child(tr("Logged decisions", "Décisions du journal")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(events.is_some(), |d| d.child(div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(shown.len().to_string())))
                            .child(reload_button("approvals-reload", &journal, cx)),
                    ),
            )
            .child(group(body, cx))
            .children(older_button(&journal, cx))
            .into_any_element()
    }
}

impl Render for ApprovalsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let help = approvals_help_of(store);
        let n = pending_cards(store.cards.values()).len();
        let compact = window.viewport_size().width < window.rem_size() * 64.0;
        if store.is_bash() {
            // Le journal Bash 0.1.5 n'émet pas les événements permission.decided.
            let help = if n == 0 && store.link == inser_agents::store::HarnessLink::Ready {
                tr(
                    "What an approval covers depends on its card: this request, the turn or the session. Bash does not provide a decision history.",
                    "Ce que couvre un accord dépend de sa carte : cette demande, le tour ou la session. Bash ne fournit pas d’historique des décisions.",
                ).into()
            } else { help };
            return div().child(page_head(tr("Approvals", "Approbations"), help, None, cx)).child(self.pending_list(compact, cx));
        }
        let tabs = div()
            .id("agents-approvals-tabs")
            .role(gpui_kit::Role::TabList)
            .track_focus(&self.tabs_focus)
            .focus_visible({
                let accent = cx.tokens().accent;
                move |s| s.rounded(px(6.0)).shadow(vec![focus_ring(accent)])
            })
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "left" | "right") {
                    cx.stop_propagation();
                    let next = if this.tab == Tab::Pending { Tab::History } else { Tab::Pending };
                    this.set_tab(next, cx);
                }
            }))
            // Les onglets touchent le bord du groupe : 2 px de marge pour l'anneau intérieur,
            // rendus par des marges négatives (16 px dessous comme avant, rien ne bouge).
            .p(px(2.0))
            .mx(px(-2.0))
            .mt(px(-2.0))
            .mb(px(14.0))
            .flex()
            .gap(px(4.0))
            .child(self.tab_button(Tab::Pending, tr("Pending", "En attente"), Some(n), cx))
            .child(self.tab_button(Tab::History, tr("History", "Historique"), None, cx));
        let panel = match self.tab {
            Tab::Pending => self.pending_list(compact, cx),
            Tab::History => self.history(cx),
        };
        div().child(page_head(tr("Approvals", "Approbations"), help, None, cx)).child(tabs).child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{Scope, SecretRequest};
    use serde_json::json;

    fn card(id: &str, kind: RequestKind, groupable: bool) -> Card {
        Card {
            root: None,
            id: id.into(),
            task_id: "desk-1795940000000-aaaaaa".into(),
            turn: 3,
            kind,
            name: "run_code".into(),
            summary: "ls -la".into(),
            input: json!({ "code": "ls -la" }),
            groupable,
            taint: None,
            secret_request: None,
        }
    }

    fn labels(buttons: &[DetailButton]) -> Vec<&'static str> {
        buttons
            .iter()
            .map(|b| match b {
                DetailButton::Answer { option, .. } => option.label,
                DetailButton::Open { label, .. } => label,
                DetailButton::Spacer => "|",
            })
            .collect()
    }

    #[test]
    fn bash_https_ne_propose_que_la_connexion_en_cours() {
        use inser_core::i18n::{Language, with_language};
        let mut c = card("https", RequestKind::HostCall, true);
        c.name = "bash.https".into();
        c.input = json!({"host":"example.invalid", "port":443});
        let buttons = detail_buttons(&c, true);
        assert_eq!(labels(&buttons), ["Deny", "Open session", "|", "Allow once"]);
        with_language(Language::French, || {
            assert_eq!(labels(&detail_buttons(&c, true)), ["Refuser", "Ouvrir la session", "|", "Autoriser une fois"]);
        });
        assert!(approval_text(&c).contains("example.invalid:443"));
        assert!(buttons.iter().all(|b| !matches!(b, DetailButton::Answer { option, .. } if option.scope != Scope::Once)));
    }

    /// Docker du Kernel (groupable) et HTTPS de Bash annoncent le tour : même réponse que le fil,
    /// le tour en action principale, jamais la tâche.
    #[test]
    fn carte_pour_le_tour_comme_dans_le_fil() {
        let mut docker = card("docker", RequestKind::HostCall, true);
        docker.name = "command.docker".into();
        docker.input = json!({"argv":["docker","ps"], "cwd":"/p", "warning":"Docker has your rights.", "allowForTurn":true});
        let mut https = card("https", RequestKind::HostCall, false);
        https.name = "bash.https".into();
        https.input = json!({"host":"api.stripe.com", "port":443, "allowForTurn":true});
        for c in [docker, https] {
            let buttons = detail_buttons(&c, true);
            assert_eq!(labels(&buttons), ["Deny", "Open session", "|", "Allow once", "Allow for this turn"]);
            let answers: Vec<_> = buttons.iter().filter_map(|b| match b {
                DetailButton::Answer { option, tone, .. } if option.decision == AnswerDecision::Allow => Some((option.scope, *tone)),
                _ => None,
            }).collect();
            assert_eq!(answers, [(Scope::Once, Tone::Default), (Scope::Turn, Tone::Raised)]);
        }
    }

    /// Les réponses de la page disent ce qu'elles couvrent, comme dans le fil : la connexion du
    /// Kernel « une fois » vaut pour la cellule ou la commande en arrière-plan qui l'a demandée.
    #[test]
    fn les_reponses_disent_ce_qu_elles_couvrent() {
        let mut c = card("connect", RequestKind::HostCall, true);
        c.name = "net.connect".into();
        c.input = json!({"host":"api.stripe.com", "port":443, "allowForTurn":true});
        // La requête du détail (`approval_text`) garde ce que le Kernel dit de Docker.
        let mut docker_k = card("docker-k", RequestKind::HostCall, true);
        docker_k.name = "command.docker".into();
        docker_k.input = json!({"argv":["docker","ps"], "cwd":"/p", "program":"/usr/bin/docker", "reason":"état", "timeout":60, "allowForTurn":true});
        assert_eq!(approval_text(&docker_k), "docker ps\nin /p\nprogram: /usr/bin/docker\nreason: état\ntimeout: 60 s");
        let helps: Vec<_> = detail_buttons(&c, true).into_iter().filter_map(|b| match b {
            DetailButton::Answer { option, help, .. } => Some((option.key, help)),
            _ => None,
        }).collect();
        assert_eq!(helps, [
            ("deny", "Refuses api.stripe.com:443 until this turn ends".to_string()),
            ("allow", "Connections to api.stripe.com:443 from the cell or background command that asked".to_string()),
            ("allow-turn", "All connections to api.stripe.com:443 until this turn ends, unless a secret file met since then requires approval again".to_string()),
        ]);
        // Un outil MCP de Bash (groupable) : le tour et la tâche, jamais « cette demande ».
        let mut mcp = card("mcp", RequestKind::HostCall, true);
        mcp.name = "bash.mcp".into();
        mcp.input = json!({"server":"notion", "tool":"create-page"});
        let wider: Vec<_> = detail_buttons(&mcp, true).into_iter().filter_map(|b| match b {
            DetailButton::Answer { option, help, .. } if option.scope != Scope::Once => Some(help),
            _ => None,
        }).collect();
        assert_eq!(wider, ["Requests like this one until this turn ends", "Requests like this one for the rest of this session"]);
        let mut docker = card("docker", RequestKind::HostCall, false);
        docker.name = "bash.docker".into();
        docker.input = json!({"command":"docker ps", "folder":"/p", "allowForTurn":true});
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let deny = detail_buttons(&docker, true).into_iter().find_map(|b| match b {
                DetailButton::Answer { option, help, .. } if option.decision == AnswerDecision::Deny => Some(help),
                _ => None,
            });
            assert_eq!(deny.as_deref(), Some("Refuse Docker pour le reste du tour"));
        });
    }

    #[test]
    fn reponse_avec_les_portees_du_fil() {
        let c = card("card-1", RequestKind::Tool, true);
        let b = detail_buttons(&c, true);
        assert_eq!(labels(&b)[..4], ["Deny", "Open session", "|", "Approve"]);
        assert!(labels(&b).contains(&"Allow for this turn"));
        let turn = b.iter().find_map(|b| match b {
            DetailButton::Answer { option, .. } if option.label == "Allow for this turn" => Some(option.clone()),
            _ => None,
        });
        assert_eq!(turn.map(|o| (o.decision, o.scope)), Some((AnswerDecision::Allow, Scope::Turn)));
        // Session inconnue : pas d'« Ouvrir ».
        assert!(!labels(&detail_buttons(&c, false)).contains(&"Open session"));
    }

    #[test]
    fn un_secret_renvoie_a_la_session() {
        let mut c = card("card-3", RequestKind::HostCall, false);
        c.secret_request = Some(SecretRequest { identity: "gh".into(), hosts: vec!["api.github.com".into()] });
        assert_eq!(labels(&detail_buttons(&c, true)), ["Deny", "|", "Enter value in session"]);
    }

    #[test]
    fn la_confiance_se_tranche_dans_son_detail() {
        let c = card("card-4", RequestKind::Trust, false);
        assert_eq!(labels(&detail_buttons(&c, true)), ["Open session", "|"]);
    }

    #[test]
    fn carte_choisie() {
        let a = card("card-1", RequestKind::Tool, true);
        let b = card("card-2", RequestKind::Tool, true);
        let cards = vec![&a, &b];
        assert_eq!(selected_card(&cards, Some("card-2")).map(|c| c.id.as_str()), Some("card-2"));
        // Une carte tranchée entre-temps : la première.
        assert_eq!(selected_card(&cards, Some("card-9")).map(|c| c.id.as_str()), Some("card-1"));
        assert_eq!(selected_card(&[], None), None);
    }
}
