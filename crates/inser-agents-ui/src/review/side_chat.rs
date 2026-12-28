//! Onglet « Chat latéral » de la colonne de droite (`review/SideChat.tsx`, lot 4, V3, AC-4.1) :
//! la conversation à côté du fil (`inser_agents::review::side`). En-tête de 40 px
//! (MessagesSquare, « Chat latéral », étiquette « Lecture seule », Nouveau chat latéral), fil,
//! puis le champ ; le coût en quota est dit à l'ouverture.
//!
//! Les demandes du chat latéral s'affichent comme dans le fil : `PendingApproval`, et `TrustDock`
//! pour la confiance du projet. [`side_card`] reste une version compacte (sans vue).

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::{Card, DeltaKind, RequestKind, TaskState};
use inser_agents::review::side::{SideChats, SideChatsEvent, shown_question};
use inser_agents::store::AgentsStore;
use inser_agents::thread::agents::{agent_name, batch_summary};
use inser_agents::thread::approval::{ApprovalTone, approval_text, card_options, card_presentation};
use inser_agents::thread::rows::{Row, WorkItem, build_rows};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::TokensExt;

use super::ui::spinning;
use crate::theme::ThreadTheme;
use crate::thread::rows_view::origin::origin_caption;
use crate::widgets::chat_markdown::ChatMarkdown;
use crate::widgets::settings_ui::row_icon_button;

/// Ce que dit la ligne d'un groupe d'outils : leurs noms, sinon « Réflexion ».
pub fn work_line(items: &[WorkItem]) -> String {
    let names: Vec<&str> = items
        .iter()
        .filter_map(|i| match i {
            WorkItem::Tool(t) => Some(t.title.as_deref().unwrap_or(&t.name)),
            WorkItem::Reasoning { .. } => None,
        })
        .collect();
    if names.is_empty() { tr("Thinking", "Réflexion").into() } else { names.join(", ") }
}

/// Une question part : jamais pendant une réponse, jamais vide.
pub fn can_send(busy: bool, text: &str) -> bool {
    !busy && !text.trim().is_empty()
}

/// Une demande du chat latéral, en carte compacte : son libellé, son texte (code ou résumé), puis
/// les réponses (« Refuser », « Approuver », et les portées plus larges d'une carte groupable).
pub fn side_card(card: &Card, store: &Entity<AgentsStore>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let th = ThreadTheme::get(cx);
    let presentation = card_presentation(card);
    let body = if card.kind == RequestKind::Trust { card.summary.clone() } else { approval_text(card) };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(th.border)
        .bg(th.card)
        .p(px(10.0))
        .child(div().text_size(typography::scaled(size::XS, cx)).text_color(t.fg).child(presentation.label))
        .when(!body.is_empty(), |d| {
            d.child(
                div()
                    .max_h(px(160.0))
                    .overflow_hidden()
                    .text_role(typography::CODE_BLOCK, cx)
                    .text_color(t.fg_soft)
                    .child(body),
            )
        })
        .child(div().flex().flex_wrap().gap(px(6.0)).children(card_options(card).into_iter().map(|option| {
            let (store, id) = (store.clone(), card.id.clone());
            let primary = option.tone == ApprovalTone::Default;
            div()
                .id(SharedString::from(format!("side-card-{}-{}", card.id, option.key)))
                .role(gpui_kit::Role::Button)
                .aria_label(option.label)
                .flex()
                .items_center()
                .control(Control::LG, (26.0, 6.0), cx)
                .px(px(10.0))
                .text_role(typography::BUTTON_SM, cx)
                .cursor_pointer()
                .when(primary, |d| d.bg(th.primary).text_color(th.primary_fg))
                .when(!primary, |d| d.border_1().border_color(th.border).text_color(t.fg_soft).hover(move |s| s.bg(th.accent).text_color(t.fg)))
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.answer(&id, option.decision, option.scope, cx)).detach();
                })
                .child(option.label)
        })))
        .into_any_element()
}

pub struct SideChat {
    main: SharedString,
    store: Entity<AgentsStore>,
    chats: Entity<SideChats>,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    /// Le chat latéral dont le transcript a été demandé.
    loaded: Option<String>,
    /// Le compte des lignes au dernier rendu : le fil suit sa fin quand il change.
    count: usize,
    /// État d'envoi au dernier rendu, pour restituer la saisie après un refus.
    sending: Option<bool>,
    /// Les demandes en attente (gardent leur saisie tant que leur carte est là).
    approvals: std::collections::HashMap<String, Entity<crate::thread::pending_approval::PendingApproval>>,
    _subs: Vec<Subscription>,
}

/// Une commande peut viser un onglet déjà monté, y compris un chat encore sans tâche.
/// Aucune question n'est conservée dans la demande de focus.
struct FocusDraft {
    main: String,
    window: gpui_kit::AnyWindowHandle,
}

impl gpui_kit::EventEmitter<FocusDraft> for SideChats {}

impl SideChat {
    pub(crate) fn open_draft(main: &str, question: &str, window: &Window, cx: &mut App) -> Result<(), &'static str> {
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs};

        if !ReviewTab::Side.offered(cx) {
            return Err(tr("Side chat is unavailable on this host.", "Cet hôte ne propose pas de chat latéral."));
        }
        let store = AgentsStore::global(cx);
        let chats = SideChats::global(cx);
        chats.update(cx, |c, cx| {
            let s = store.read(cx);
            if c.busy(main, c.current(main, s).as_deref(), s) {
                return Err(tr("Wait for the side chat to finish.", "Attends la fin du chat latéral."));
            }
            if !question.is_empty() && !c.draft(main).is_empty() {
                return Err(tr(
                    "There’s already a side draft. Open it with /side before adding a question.",
                    "Le chat latéral a déjà un brouillon. Ouvre-le avec /side avant d’ajouter une question.",
                ));
            }
            c.fresh(main, cx);
            if !question.is_empty() {
                c.set_draft(main, question.to_owned());
            }
            cx.emit(FocusDraft { main: main.to_owned(), window: window.window_handle() });
            Ok(())
        })?;
        ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show(main, ReviewTab::Side, cx));
        store.update(cx, |s, cx| s.set_session_context(main, true, cx));
        Ok(())
    }

    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let chats = SideChats::global(cx);
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 2).submit_on_enter(true).placeholder(tr("Ask a question on the side…", "Une question à côté du fil…")));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&chats, window, |this: &mut Self, _, request: &FocusDraft, w, cx| {
                if this.main.as_ref() == request.main && w.window_handle() == request.window && this.side(cx).is_none() {
                    this.sending = None;
                    this.input.update(cx, |input, cx| input.focus(w, cx));
                    cx.notify();
                }
            }),
            cx.subscribe(&chats, |this: &mut Self, _, SideChatsEvent::Changed(main), cx| {
                if this.main.as_ref() == main {
                    if this.loaded.as_deref().is_some_and(|id| this.store.read(cx).waiting(id)) {
                        this.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                InputEvent::Change => {
                    if this.sending != Some(true) {
                        let key = this.loaded.as_deref().unwrap_or(&this.main);
                        let text = this.input.read(cx).value().to_string();
                        this.chats.update(cx, |c, _| c.set_draft(key, text));
                    }
                    cx.notify();
                }
                _ => {}
            }),
        ];
        input.update(cx, |i, cx| i.focus(window, cx));
        Self { main: task_id.into(), store, chats, input, scroll: ScrollHandle::new(), loaded: None, count: 0, sending: None, approvals: Default::default(), _subs: subs }
    }

    /// Le chat latéral montré, y compris celui qu'une décision a rouvert.
    fn side(&self, cx: &App) -> Option<String> {
        let store = self.store.read(cx);
        self.chats.read(cx).current(&self.main, store)
    }

    fn busy(&self, side: Option<&str>, cx: &App) -> bool {
        self.chats.read(cx).busy(&self.main, side, self.store.read(cx))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side(cx);
        let question = self.input.read(cx).value().to_string();
        if side != self.loaded || !can_send(self.busy(side.as_deref(), cx), &question) {
            return;
        }
        // Le store finit l'envoi même si l'onglet est fermé pendant l'appel.
        self.chats.update(cx, |c, cx| c.ask(&self.main, &question, cx)).detach();
        if self.chats.read(cx).slot(&self.main).sending {
            self.sending = Some(true);
            self.input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        cx.notify();
    }
}

impl Render for SideChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let side = self.side(cx);
        let slot = self.chats.read(cx).slot(&self.main).clone();
        if side != self.loaded || self.sending != Some(slot.sending) {
            self.sending = Some(slot.sending);
            let key = side.as_deref().unwrap_or(&self.main);
            let draft = if slot.sending { "" } else { self.chats.read(cx).draft(key) };
            if self.input.read(cx).value().as_ref() != draft {
                let draft = draft.to_string();
                let end = draft.len();
                self.input.update(cx, |i, cx| {
                    i.set_value(draft, window, cx);
                    i.set_selected_range(end..end, cx);
                });
            }
        }
        if side != self.loaded {
            self.loaded = side.clone();
            self.count = 0;
            self.scroll.scroll_to_bottom();
            if let Some(id) = side.clone() {
                self.store.update(cx, |s, cx| s.load_transcript(&id, false, cx)).detach();
            }
        }
        let busy = self.busy(side.as_deref(), cx);
        let store = self.store.read(cx);
        let previous = self.chats.read(cx).previous(&self.main, store).is_some();
        let engine = store
            .tasks
            .get(self.main.as_ref())
            .map(|task| store.engines.iter().find(|e| e.id == task.engine).map(|e| e.name.clone()).unwrap_or_else(|| task.engine.clone()))
            .unwrap_or_else(|| tr("the engine", "le moteur").into());
        let log = side.as_ref().and_then(|s| store.logs.get(s));
        let rows = build_rows(log.map(|l| l.entries.as_slice()).unwrap_or(&[]), busy);
        let delta = log.and_then(|l| l.delta.clone());
        let task = side.as_ref().and_then(|s| store.tasks.get(s));
        let failure = task.filter(|t| t.state == TaskState::Failed).and_then(|t| t.error.clone());
        let cards: Vec<Card> = side.as_ref().map(|s| store.cards.values().filter(|c| &c.task_id == s).cloned().collect()).unwrap_or_default();
        let questions: Vec<_> = store.questions.values().filter(|q| Some(&q.task_id) == side.as_ref()).cloned().collect();
        let awaiting = !cards.is_empty() || !questions.is_empty();
        // Le fil suit sa fin à mesure que les réponses arrivent.
        let count = rows.len() + cards.len() + questions.len() + slot.starting.is_some() as usize + delta.as_ref().map_or(0, |d| d.text.len());
        if count != self.count {
            self.count = count;
            self.scroll.scroll_to_bottom();
        }
        // Un chat démarré, même sans message encore (il attend la confiance du projet), n'est plus vide.
        let empty = side.is_none() && rows.is_empty() && slot.starting.is_none();
        let question = self.input.read(cx).value().to_string();
        let sendable = can_send(busy, &question);
        let chats = self.chats.clone();
        let main = self.main.to_string();
        // Chaque message est un nœud nommé de l'arbre d'accessibilité : son texte est son nom.
        let bubble = |id: SharedString, text: String| {
            div().flex().justify_end().child(
                div()
                    .id(id)
                    .role(gpui_kit::Role::Label)
                    .aria_label(text.clone())
                    .max_w(gpui_kit::relative(0.85))
                    .rounded(px(12.0))
                    .bg(t.panel_active)
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_color(t.fg)
                    .child(text),
            )
        };
        let th = ThreadTheme::get(cx);
        let mut log_children: Vec<AnyElement> = vec![];
        for row in &rows {
            match row {
                Row::User(r) => {
                    log_children.push(bubble(format!("side-user-{}", r.id).into(), shown_question(&r.text).to_string()).into_any_element());
                    // US90 · la légende du fil, par le même composant.
                    log_children.extend(origin_caption(r.origin.as_ref(), format!("side-user-origin-{}", r.id).into(), &th, cx));
                }
                Row::Assistant(r) if !r.progress => log_children.push(
                    div()
                        .id(SharedString::from(format!("side-msg-{}", r.id)))
                        .role(gpui_kit::Role::Label)
                        .aria_label(r.text.clone())
                        .text_color(t.fg_soft)
                        .child(ChatMarkdown::new(SharedString::from(format!("side-{}", r.id)), r.text.clone()).task(side.clone()))
                        .into_any_element(),
                ),
                Row::Work(r) => log_children.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(typography::scaled(size::XS, cx))
                        .text_color(t.fg_muted)
                        .child(div().flex_none().child(Icon::new(Lucide::Wrench).with_size(px(12.0))))
                        .child(div().truncate().child(work_line(&r.items)))
                        .into_any_element(),
                ),
                Row::Agents(r) => log_children.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(typography::scaled(size::XS, cx))
                        .text_color(t.fg_muted)
                        .child(div().flex_none().child(Icon::new(Lucide::Bot).with_size(px(12.0))))
                        .child(div().truncate().child(if r.agents.len() > 1 {
                            batch_summary(&r.agents).title
                        } else {
                            r.agents.first().map(agent_name).unwrap_or_default()
                        }))
                        .into_any_element(),
                ),
                Row::Notice(r) if r.failed => {
                    log_children.push(
                        div()
                            .id(SharedString::from(format!("side-notice-{}", r.id)))
                            .role(gpui_kit::Role::Label)
                            .aria_label(r.text.clone())
                            .text_size(typography::scaled(size::XS, cx))
                            .text_color(t.diag_error)
                            .child(r.text.clone())
                            .into_any_element(),
                    )
                }
                // Un chat latéral ne lance pas de travailleurs : rien à montrer d'un appel de mission.
                _ => {}
            }
        }
        if let Some(starting) = &slot.starting {
            log_children.push(bubble("side-starting".into(), starting.clone()).into_any_element());
        }
        if busy
            && let Some(d) = delta.as_ref().filter(|d| d.kind == DeltaKind::Text && !d.text.is_empty())
        {
            log_children.push(
                div()
                    .text_color(t.fg_soft)
                    .child(ChatMarkdown::new("side-delta", d.text.clone()).streaming(true).task(side.clone()))
                    .into_any_element(),
            );
        }
        if busy && !awaiting {
            log_children.push(
                div()
                    .id("side-working")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr("Thinking…", "Réflexion…"))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.fg_muted)
                    .child(spinning("side-thinking", Lucide::LoaderCircle, 12.0))
                    .child(tr("Thinking…", "Réflexion…"))
                    .into_any_element(),
            );
        }
        if let Some(failure) = failure {
            log_children.push(
                div()
                    .id("side-failure")
                    .role(gpui_kit::Role::Label)
                    .aria_label(failure.clone())
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.diag_error)
                    .child(failure)
                    .into_any_element(),
            );
        }
        // La confiance du projet montre ce qu'elle autorise (`TrustDock`), comme au-dessus du champ du fil.
        self.approvals.retain(|id, _| cards.iter().any(|c| &c.id == id));
        for card in &cards {
            if card.kind == RequestKind::Trust {
                log_children.push(crate::thread::trust_dock::TrustDock::new(card.clone()).into_any_element());
                continue;
            }
            let view = match self.approvals.get(&card.id) {
                Some(view) => view.clone(),
                None => {
                    let c = card.clone();
                    let view = cx.new(|cx| crate::thread::pending_approval::PendingApproval::new(c, None, window, cx));
                    self.approvals.insert(card.id.clone(), view.clone());
                    view
                }
            };
            log_children.push(view.into_any_element());
        }
        for request in &questions {
            log_children.push(crate::thread::pending_question::question_card(request, None, Some(self.input.focus_handle(cx)), window, cx));
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                div()
                    .flex()
                    .h(px(40.0))
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(t.divider)
                    .px(px(14.0))
                    .child(div().text_color(t.fg_soft).child(Icon::new(Lucide::MessagesSquare).with_size(px(14.0))))
                    .child(div().id("side-title").role(gpui_kit::Role::Heading).aria_label(tr("Side chat", "Chat latéral")).min_w_0().truncate().text_size(typography::scaled(size::CONTROL, cx)).text_color(t.fg).child(tr("Side chat", "Chat latéral")))
                    .child(
                        div()
                            .id("side-readonly")
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr("Read only", "Lecture seule"))
                            .rounded(px(5.0))
                            .bg(t.fills().field)
                            .px(px(6.0))
                            .text_role(typography::BADGE, cx)
                            .text_color(t.fg_muted)
                            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr(
                                "Plan mode · The agent can read the project without making changes",
                                "Mode Plan : l'agent lit, il ne modifie rien",
                            ), w, cx))
                            .child(tr("Read only", "Lecture seule")),
                    )
                    .when(busy && !awaiting, |d| d.child(div().text_color(t.fg_muted).child(spinning("side-busy", Lucide::LoaderCircle, 12.0))))
                    .child(div().flex_1())
                    .when(previous, |d| d.child(row_icon_button("side-back", Lucide::ArrowLeft, tr("Back to previous chat", "Revenir au chat précédent"), busy, {
                        let (chats, main) = (chats.clone(), main.clone());
                        move |_, _, cx| chats.update(cx, |c, cx| c.back(&main, cx))
                    }, cx)))
                    .when(side.is_some() || !previous, |d| d.child(row_icon_button("side-fresh", Lucide::MessageSquarePlus, tr("New side chat", "Nouveau chat latéral"), busy || side.is_none(), {
                        let (chats, main) = (chats.clone(), main.clone());
                        move |_, _, cx| chats.update(cx, |c, cx| c.fresh(&main, cx))
                    }, cx))),
            )
            .child(
                div()
                    .id("side-log")
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(12.0))
                    .overflow_y_scroll()
                    .bg(t.panel)
                    .px(px(16.0))
                    .py(px(14.0))
                    .text_role(typography::CHAT_MESSAGE, cx)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.0))
                                .pt(px(64.0))
                                .text_center()
                                .child(div().text_color(t.fg_muted).child(Icon::new(Lucide::MessagesSquare).with_size(px(22.0))))
                                .child(
                                    div()
                                        .id("side-empty")
                                        .role(gpui_kit::Role::Label)
                                        .aria_label(tr("Ask a question on the side", "Pose une question à côté du fil"))
                                        .text_role(typography::EMPTY_TITLE, cx)
                                        .text_color(t.fg)
                                        .child(tr("Ask a question on the side", "Pose une question à côté du fil")),
                                )
                                .child(div().max_w(px(320.0)).text_role(typography::BODY, cx).text_color(t.fg_muted).child(
                                    tr(
                                        "The agent can see recent messages and read the project. It leaves the files and main thread unchanged.",
                                        "L'agent connaît la fin de la session, lit le projet et ne modifie rien. Le fil principal ne bouge pas.",
                                    ),
                                ))
                                .child(div().max_w(px(320.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.diag_warning).child(tr_format!(
                                    "Each question uses one {engine} turn and counts toward your quota, just like a session message.",
                                    "Chaque question est un tour de {engine} : elle consomme du quota, comme un message de la session."
                                ))),
                        )
                    })
                    .children(log_children),
            )
            .child(
                div()
                    .flex_none()
                    .p(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .rounded(px(12.0))
                            .border_1()
                            .border_color(t.hairline)
                            .bg(t.fills().field)
                            .px(px(10.0))
                            .pt(px(8.0))
                            .pb(px(6.0))
                            .child(div().text_role(typography::COMPOSER, cx).text_color(t.fg).child(inser_ui::field::flush_textarea(
                                Textarea::new(&self.input).appearance(false).disabled(slot.sending).aria_label(tr("Side chat question", "Question du chat latéral")),
                                typography::COMPOSER, cx,
                            )))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_role(typography::CAPTION, cx)
                                            .text_color(t.fg_faint)
                                            .child(tr(
                                                "Enter to send · Shift+Enter for a new line · uses quota",
                                                "Entrée pour envoyer · Maj+Entrée pour un saut de ligne · consomme du quota",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id("side-send")
                                            .role(gpui_kit::Role::Button)
                                            .aria_label(if busy { tr("The agent is still responding", "L'agent répond encore") } else { tr("Send", "Envoyer") })
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .justify_center()
                                            .size(px(28.0))
                                            .rounded_full()
                                            .bg(t.raised)
                                            .text_color(t.fg_soft)
                                            .tooltip(move |w, cx| {
                                                inser_ui::primitives::tooltip(if busy { tr("The agent is still responding", "L'agent répond encore") } else { tr("Send", "Envoyer") }, w, cx)
                                            })
                                            .when(!sendable, |d| d.opacity(0.5))
                                            .when(sendable, |d| {
                                                d.cursor_pointer()
                                                    .hover(move |s| s.text_color(t.fg))
                                                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                                            })
                                            .child(Icon::new(Lucide::ArrowUp).with_size(px(14.0))),
                                    ),
                            ),
                    )
                    .when_some(slot.error.clone(), |d, error| {
                        d.child(
                            div()
                                .mt(px(6.0))
                                .flex()
                                .items_start()
                                .gap(px(6.0))
                                .text_size(typography::scaled(size::XS, cx))
                                .text_color(t.diag_error)
                                .child(div().mt(px(2.0)).flex_none().child(Icon::new(Lucide::CircleAlert).with_size(px(13.0))))
                                .child(div().id("side-error").role(gpui_kit::Role::Label).aria_label(error.clone()).min_w_0().flex_1().child(error))
                                .child(row_icon_button("side-dismiss", Lucide::X, tr("Dismiss", "Masquer"), false, move |_, _, cx| {
                                    chats.update(cx, |c, cx| c.dismiss_error(&main, cx))
                                }, cx)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::thread::rows::ToolItem;

    #[test]
    fn ligne_d_outils() {
        let tool = |name: &str| WorkItem::Tool(ToolItem { id: name.into(), ts: 0, name: name.into(), title: None, engine: false, code: String::new(), result: None });
        assert_eq!(work_line(&[tool("read"), tool("grep")]), "read, grep");
        assert_eq!(work_line(&[WorkItem::Reasoning { id: "r".into(), ts: 0, text: "…".into() }]), "Thinking");
    }

    #[test]
    fn envoi() {
        assert!(can_send(false, "Pourquoi ?"));
        assert!(!can_send(true, "Pourquoi ?"));
        assert!(!can_send(false, "  \n"));
    }

    #[gpui_kit::test]
    fn fermer_l_onglet_avant_et_pendant_l_envoi_conserve_la_question_refusee(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::{Arc, Mutex};
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::HarnessLink;

        struct Tab(Option<Entity<SideChat>>);
        impl Render for Tab {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().children(self.0.clone())
            }
        }

        let (release, rx) = futures::channel::oneshot::channel::<()>();
        let pending = Mutex::new(Some(rx));
        let (window, tab, chats) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let mock = MockHarness::new(MockOptions::instant());
            // L'onglet vérifie aussi la création de la session dans le journal.
            let parent = MockHarness::block_on(mock.real_call("harness_start", serde_json::json!({
                "taskId":"desk-session", "repo":"/projet", "engine":"codex", "permissionMode":"auto",
                "placement":"folder", "attachments":[], "consigne":"Lire le projet"
            }))).unwrap();
            mock.settle();
            mock.set_override("harness_start", Some(Arc::new(move |_, _| {
                let rx = pending.lock().unwrap().take().expect("un seul envoi");
                Box::pin(async move {
                    rx.await.unwrap();
                    Err("quota épuisé".into())
                })
            })));
            set_harness_client(cx, Some(HarnessClient::new(mock)));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.tasks.insert("desk-session".into(), serde_json::from_value(parent.clone()).unwrap());
                s
            });
            AgentsStore::set_global(cx, store);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(340.0), px(520.0)) })),
                ..Default::default()
            };
            let (window, tab) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Tab(None))).unwrap();
            (window, tab, SideChats::global(cx))
        });
        let show = |cx: &mut gpui_kit::TestAppContext, open: bool| {
            cx.update_window(window, |_, w, cx| {
                tab.update(cx, |tab, cx| {
                    tab.0 = open.then(|| cx.new(|cx| SideChat::new("desk-session", w, cx)));
                    cx.notify();
                });
                w.render_frame(cx);
            }).unwrap();
            cx.run_until_parked();
        };
        let text = |cx: &mut gpui_kit::TestAppContext| tab.read_with(cx, |tab, cx| {
            tab.0.as_ref().unwrap().read(cx).input.read(cx).value().to_string()
        });
        show(cx, true);
        cx.update_window(window, |_, w, cx| w.input("Et les tests ?", cx)).unwrap();
        cx.run_until_parked();
        show(cx, false);
        show(cx, true);
        assert_eq!(text(cx), "Et les tests ?");
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        assert!(chats.read_with(cx, |c, _| c.slot("desk-session").sending));
        show(cx, false);
        release.send(()).unwrap();
        cx.run_until_parked();
        show(cx, true);
        assert_eq!(text(cx), "Et les tests ?");
        chats.read_with(cx, |c, _| {
            assert!(!c.slot("desk-session").sending);
            assert_eq!(c.slot("desk-session").error.as_deref(), Some("quota épuisé"));
        });
    }

    // US90 · point 3 : une question qu'un client MCP a posée dans le chat latéral porte la même
    // légende que le fil, par le même composant (texte, nom accessible), FR et EN ; une question
    // de l'utilisateur n'en porte aucune ; sans annonce de l'hôte, aucune non plus.
    #[gpui_kit::test]
    fn la_bulle_du_chat_lateral_porte_la_legende_du_fil(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::{TestQueryExt as _, TestWindowExt as _}};
        use inser_agents::catalog::CatalogEntry;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{Block, Entry, HarnessClient, MESSAGE_ORIGIN_PROTOCOL, MessageOrigin, Role, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::HarnessLink;
        use inser_core::i18n::{Language, with_language};
        use crate::thread::rows_view::origin::origin_texts;

        let x = MessageOrigin { client: "A\u{202E}B".into(), request: "r_0123456789abcdef01234567".into() };
        let line = |seq: i64, text: &str, origin: Option<MessageOrigin>| Entry {
            v: 1, seq, ts_ms: seq, turn: Some(1), role: Role::User, message: None, content: vec![Block::text(text)], origin,
        };
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            let entries = vec![line(1, "Pourquoi ?", Some(x.clone())), line(2, "Et ici ?", None)];
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.rpc_protocol = Some(4);
                for id in ["session", "side"] {
                    s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                        "taskId": id, "repo": "/projet", "engine": "codex", "state": "idle"
                    })).unwrap());
                }
                s.catalog.insert("side".into(), CatalogEntry { side: Some("session".into()), ..Default::default() });
                let log = s.logs.entry("side".into()).or_default();
                log.loaded = true;
                log.entries = entries;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(340.0), px(520.0)) })),
                ..Default::default()
            };
            let (window, _) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| SideChat::new("session", w, cx))).unwrap();
            (window, store)
        });
        let labels = |cx: &mut gpui_kit::TestAppContext, french: bool| {
            let read = |w: &mut Window, cx: &mut App| {
                w.render_frame(cx);
                w.find_all_by_role(gpui_kit::Role::Label)
                    .into_iter()
                    .filter_map(|n| n.label().map(str::to_string))
                    .filter(|l| l.starts_with("Sent by") || l.starts_with("Envoyé par"))
                    .collect::<Vec<_>>()
            };
            cx.update_window(window, |_, w, cx| if french { with_language(Language::French, || read(w, cx)) } else { read(w, cx) }).unwrap()
        };
        cx.run_until_parked();
        assert!(labels(cx, false).is_empty(), "sans annonce, rien");
        store.update(cx, |s, cx| {
            s.session_protocols.message_origin_protocol = Some(MESSAGE_ORIGIN_PROTOCOL);
            s.note_message_origin(true);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(labels(cx, false), ["Sent by A\\u{202E}B, request r_0123456789abcdef01234567"]);
        assert_eq!(labels(cx, true), ["Envoyé par A\\u{202E}B, demande r_0123456789abcdef01234567"]);
        // Le composant du fil, tel quel.
        assert_eq!(labels(cx, false), [origin_texts(&x).label]);
        assert_eq!(labels(cx, true), [with_language(Language::French, || origin_texts(&x).label)]);
    }
}
