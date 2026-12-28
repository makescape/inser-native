//! Questions bloquantes du moteur. La réponse est distincte du brouillon de conversation et
//! des autorisations. Une seule question à la fois, puis un envoi pour toute la demande.

use std::collections::HashMap;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, BorrowAppContext as _, Context, Entity, FocusHandle, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Toggled, Window, div, px,
};
use inser_agents::harness::{QuestionRequest, TaskState};
use inser_agents::store::{AgentsStore, QuestionDraft as Draft};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Deux vues d'une même demande partagent immédiatement la frappe. Une reconnexion
/// recrée le brouillon depuis le stockage du profil qui a retrouvé la demande.
#[derive(Default)]
struct Drafts(HashMap<String, Entity<Draft>>);
impl Global for Drafts {}

fn draft_for(request: &QuestionRequest, store: &Entity<AgentsStore>, cx: &mut App) -> Entity<Draft> {
    if cx.try_global::<Drafts>().is_none() {
        cx.set_global(Drafts::default());
        cx.observe(store, |store, cx| {
            cx.update_global::<Drafts, _>(|drafts, cx| {
                drafts.0.retain(|_, draft| draft.read(cx).current(store.read(cx)));
            });
        }).detach();
    }
    if let Some(draft) = cx.global::<Drafts>().0.get(&request.id)
        && draft.read(cx).current(store.read(cx))
    {
        return draft.clone();
    }
    let draft = cx.new(|cx| Draft::open(request.clone(), store.read(cx), cx));
    cx.global_mut::<Drafts>().0.insert(request.id.clone(), draft.clone());
    draft
}

/// Les deux fils partagent la réponse, mais chacun garde son champ et son focus dans son volet.
pub(crate) fn question_card(
    request: &QuestionRequest,
    from: Option<String>,
    return_to: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let store = AgentsStore::global(cx);
    if store.read(cx).questions.get(&request.id) != Some(request) {
        return div().into_any_element();
    }
    let draft = draft_for(request, &store, cx);
    let view = window.use_keyed_state(("question-view", draft.entity_id()), cx, |window, cx| {
        PendingQuestion::new(draft, store, return_to, window, cx)
    });
    let th = ThreadTheme::get(cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .gap(px(4.0))
        .pb(px(8.0))
        .when_some(from, |d, name| {
            let label = tr_format!("Question from “{name}”", "Question de « {name} »");
            d.child(
                div()
                    .id("question-worker")
                    .role(Role::Label)
                    .aria_label(label.clone())
                    .truncate()
                    .th_role(typography::META, &th)
                    .text_color(th.muted_fg)
                    .child(label),
            )
        })
        .child(view)
        .into_any_element()
}

struct PendingQuestion {
    draft: Entity<Draft>,
    store: Entity<AgentsStore>,
    input: Entity<TextareaState>,
    input_page: usize,
    input_text: SharedString,
    focus: FocusHandle,
    first: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PendingQuestion {
    fn new(
        draft: Entity<Draft>,
        store: Entity<AgentsStore>,
        return_to: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let d = draft.read(cx);
        let input_page = d.page;
        let input_text = d.replies.get(input_page).map(|r| SharedString::from(r.other.clone())).unwrap_or_default();
        let input = cx.new(|cx| {
            let mut field = TextareaState::new(window, cx).auto_grow(1, 3).submit_on_enter(true).placeholder(tr("Your answer…", "Ta réponse…"));
            field.set_value(input_text.clone(), window, cx);
            field
        });
        let subs = vec![
            cx.observe_in(&store, window, move |this: &mut Self, store, window, cx| {
                if let Some(target) = &return_to
                    && !this.draft.read(cx).current(store.read(cx))
                    && this.focus.contains_focused(window, cx)
                {
                    window.focus(target, cx);
                }
                cx.notify();
            }),
            cx.observe_in(&draft, window, |this: &mut Self, _, window, cx| {
                this.sync_input(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if !this.editable(cx) {
                    return;
                }
                match event {
                    InputEvent::Change => { this.save_input(window, cx); }
                    InputEvent::PressEnter { shift: false, .. } => this.advance(this.input_page, false, window, cx),
                    _ => {}
                }
            }),
        ];
        Self { draft, store, input, input_page, input_text, first: cx.focus_handle(), focus: cx.focus_handle(), _subs: subs }
    }

    // Deux fenêtres peuvent garder le focus local. Une notification de choix sans changement
    // de texte ne doit pas écraser la première frappe qui suit le clic sur « Autre ».
    fn sync_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let d = self.draft.read(cx);
        let Some(reply) = d.replies.get(d.page) else { return false };
        if self.input_page == d.page && self.input_text.as_ref() == reply.other {
            return false;
        }
        self.input_page = d.page;
        self.input_text = reply.other.clone().into();
        if self.input.read(cx).value() != self.input_text {
            self.input.update(cx, |field, cx| field.set_value(self.input_text.clone(), window, cx));
        }
        true
    }

    fn save_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Un Change ou une validation retardés ne s'appliquent pas à une autre réponse.
        if self.sync_input(window, cx) {
            return false;
        }
        let text = self.input.read(cx).value();
        if text != self.input_text {
            self.input_text = text;
            self.draft.update(cx, |d, cx| {
                if let Some(reply) = d.replies.get_mut(self.input_page) {
                    reply.other = self.input_text.to_string();
                    d.save(self.store.read(cx), cx);
                    cx.notify();
                }
            });
        }
        true
    }

    fn editable(&self, cx: &App) -> bool {
        let draft = self.draft.read(cx);
        let s = self.store.read(cx);
        s.read_only_service().is_none() && draft.current(s) && !s.answering_question(&draft.request.id)
    }

    fn select(&mut self, page: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) || self.draft.read(cx).page != page {
            return;
        }
        let other = self.draft.update(cx, |d, cx| {
            let q = &d.request.questions[page];
            let reply = &mut d.replies[page];
            reply.choose(q, index);
            let other = index == q.options.len() && reply.choices.contains(&index);
            d.save(self.store.read(cx), cx);
            cx.notify();
            other
        });
        if other {
            self.sync_input(window, cx);
            self.input.update(cx, |field, cx| field.focus(window, cx));
        }
    }

    fn show(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editable(cx) && page < self.draft.read(cx).replies.len() && self.save_input(window, cx) {
            self.draft.update(cx, |d, cx| {
                d.page = page;
                d.save(self.store.read(cx), cx);
                cx.notify();
            });
            self.sync_input(window, cx);
            window.focus(&self.first, cx);
        }
    }

    fn advance(&mut self, page: usize, skip: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).read_only_service().is_some() || !self.editable(cx) || self.draft.read(cx).page != page || !self.save_input(window, cx) {
            return;
        }
        let d = self.draft.read(cx);
        let Ok(answers) = d.answers_through(page) else { return };
        if !skip && d.page + 1 < d.replies.len() {
            self.show(d.page + 1, window, cx);
            return;
        }
        // Une réponse vide n'est jamais implicite, notamment par un appui sur Entrée.
        if skip != (d.count() == 0) {
            return;
        }
        let id = d.request.id.clone();
        self.store.update(cx, |s, cx| s.answer_question(&id, answers, cx)).detach();
    }
}

fn action(id: &'static str, label: impl Into<SharedString>, primary: bool, disabled: bool, th: ThreadTheme) -> Button {
    let label = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .flex_none()
        .h(th.rem(1.75))
        .px(px(10.0))
        .rounded(px(7.0))
        .th_role(typography::BUTTON_SM, &th)
        .text_color(if primary { th.primary_fg } else { th.muted_fg })
        .when(primary, |b| b.bg(th.primary))
        .when(disabled, |b| b.opacity(0.5))
        .when(!disabled, |b| b.cursor_pointer())
        .focus_visible(move |s| s.shadow(if primary { focus_ring_on_fill(th.ring, th.primary_fg) } else { vec![focus_ring(th.ring)] }))
        .hover(move |s| if primary { s.bg(alpha(th.primary, 0.9)) } else { s.bg(th.accent).text_color(th.foreground) })
        .child(label)
}

impl Render for PendingQuestion {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let d = self.draft.read(cx);
        let page = d.page;
        let total = d.request.questions.len();
        let store = self.store.read(cx);
        let read_only = store.read_only_service();
        let busy = read_only.is_some() || store.answering_question(&d.request.id);
        let reopening = store.dormant_decisions_offered()
            && store.tasks.get(&d.request.task_id).is_some_and(|t| matches!(t.state, TaskState::Closed | TaskState::Failed));
        let refused = store.question_error(&d.request.id).map(str::to_string);
        let Some(q) = d.request.questions.get(page) else {
            return div().track_focus(&self.focus).text_color(th.error_fg)
                .child(refused.unwrap_or_else(|| tr("This request contains no questions.", "La demande ne contient aucune question.").into()))
                .child(action("question-skip", tr("Skip", "Passer"), false, busy, th)
                    .on_click(cx.listener(move |this, _, w, cx| this.advance(page, true, w, cx))))
                .into_any_element();
        };
        let reply = &d.replies[page];
        let answers = d.answers_through(page);
        let count = d.count();
        let last = page + 1 == total;
        let disabled = busy || answers.is_err();
        let multiple = q.multi_select;
        let heading = if q.header.trim().is_empty() { tr("Agent question", "Question de l’agent") } else { &q.header };
        let progress = format!("{} / {total}", page + 1);
        let choices = (0..=q.options.len()).map(|i| {
            let option = q.options.get(i);
            let name = option.map_or(tr("Other", "Autre"), |o| o.label.as_str()).to_string();
            let description = option.map(|o| o.description.clone()).filter(|s| !s.trim().is_empty());
            let checked = reply.choices.contains(&i);
            let mark = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(th.rem(0.875))
                .mt(th.rem(0.18))
                .border_1()
                .border_color(if checked { th.primary } else { th.muted_fg })
                .when(multiple, |b| b.rounded(px(4.0)))
                .when(!multiple, |b| b.rounded_full())
                .when(checked && multiple, |b| {
                    b.bg(th.primary).text_color(th.primary_fg).child(Icon::new(Lucide::Check).with_size(th.rem(0.75)))
                })
                .when(checked && !multiple, |b| b.child(div().size(th.rem(0.5)).rounded_full().bg(th.primary)));
            Button::new(("question-choice", i))
                .role(if multiple { Role::CheckBox } else { Role::RadioButton })
                .accessibility_label(name.clone())
                .aria_toggled(if checked { Toggled::True } else { Toggled::False })
                .when_some(description.clone(), |b, text| b.aria_description(text))
                .when(i == 0, |b| b.track_focus(&self.first))
                .disabled(busy)
                .w_full()
                .min_w_0()
                .items_start()
                .justify_start()
                .gap(px(9.0))
                .py(px(6.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .when(checked, |b| b.bg(alpha(th.primary, 0.1)))
                .when(!busy, |b| b.cursor_pointer())
                .focus_visible(move |s| s.shadow(vec![focus_ring(th.ring)]))
                .hover(move |s| s.bg(if checked { alpha(th.primary, 0.16) } else { th.accent }))
                .on_click(cx.listener(move |this, _, w, cx| this.select(page, i, w, cx)))
                .child(mark)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .th_role(typography::LABEL, &th)
                        .text_color(th.foreground)
                        .child(name)
                        .when_some(description, |b, text| {
                            b.child(div().th_role(typography::DESCRIPTION, &th).text_color(th.muted_fg).child(text))
                        }),
                )
        }).collect::<Vec<_>>();
        let submit_label = if read_only.is_some() {
            tr("Read only", "Consultation seule").to_owned()
        } else if busy {
            tr("Sending…", "Envoi…").to_string()
        } else if !last {
            tr("Next", "Suivante").to_string()
        } else if refused.is_some() && count > 0 {
            tr("Retry", "Réessayer").to_string()
        } else if total == 1 {
            tr("Answer", "Répondre").to_string()
        } else if count > 0 && count < total {
            tr_format!("Send {count} of {total}", "Envoyer {count} sur {total}")
        } else {
            tr("Send answers", "Envoyer les réponses").to_string()
        };
        let empty_free_text = reply.choices.contains(&q.options.len()) && reply.other.trim().is_empty();
        let error = answers.err().or(refused).or_else(|| d.warning().map(str::to_owned));
        div()
            .id("pending-question")
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(heading.to_string())
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w_0()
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
                    .child(div().flex_none().text_color(th.warning).child(Icon::new(Lucide::MessageCircle).with_size(th.rem(0.875))))
                    .child(div().min_w_0().flex_1().truncate().child(heading.to_string()))
                    .when(total > 1, |b| {
                        b.child(
                            div()
                                .id("question-progress")
                                .role(Role::Label)
                                .aria_label(tr_format!("Question {} of {total}", "Question {} sur {total}", page + 1))
                                .flex_none()
                                .th_role(typography::META.tabular(), &th)
                                .child(progress),
                        )
                    }),
            )
            .child(
                div()
                    .id("question-prompt")
                    .role(Role::Heading)
                    .aria_label(q.question.clone())
                    .th_role(typography::CHAT_H2, &th)
                    .text_color(th.foreground)
                    .child(q.question.clone()),
            )
            .when(multiple, |b| b.child(tr("Select all that apply", "Plusieurs choix possibles")))
            .child(
                div()
                    .id("question-options")
                    .role(if multiple { Role::Group } else { Role::RadioGroup })
                    .aria_label(if multiple { tr("Select all that apply", "Plusieurs choix possibles") } else { tr("Select one", "Un seul choix") })
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(choices),
            )
            .when(reply.choices.contains(&q.options.len()), |b| {
                b.child(
                    div()
                        .min_w_0()
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(th.input)
                        .bg(th.background)
                        .px(px(10.0))
                        .py(px(5.0))
                        .text_color(th.foreground)
                        .child(inser_ui::field::flush_textarea(
                            Textarea::new(&self.input).aria_label(tr("Free text", "Réponse libre")).appearance(false).disabled(busy),
                            typography::COMPOSER,
                            cx,
                        )),
                )
            })
            .when(reopening, |b| {
                let hint = tr(
                    "Answering reopens the session with its model and permission mode. Skip leaves it closed.",
                    "Répondre rouvre la session avec son modèle et son mode d’autorisation. Passer la laisse fermée.",
                );
                b.child(div().id("question-session-settings").role(Role::Label).aria_label(hint).child(hint).test_support())
            })
            .when_some(error, |b, text| {
                b.child(
                    div()
                        .id("question-error")
                        .role(Role::Label)
                        .aria_label(text.clone())
                        .text_color(if empty_free_text { th.muted_fg } else { th.error_fg })
                        .child(text),
                )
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
                    .when(count == 0, |b| {
                        let label = if total > 1 { tr("Skip all", "Tout passer") } else { tr("Skip", "Passer") };
                        b.child(action("question-skip", label, false, disabled, th)
                            .on_click(cx.listener(move |this, _, w, cx| this.advance(page, true, w, cx))))
                    })
                    .child(div().flex_1())
                    .when(page > 0, |b| {
                        b.child(action("question-prev", tr("Previous", "Précédente"), false, busy, th)
                            .on_click(cx.listener(move |this, _, w, cx| this.show(page - 1, w, cx))))
                    })
                    .child(
                        action("question-next", submit_label, true, disabled || (last && count == 0), th)
                            .on_click(cx.listener(move |this, _, w, cx| this.advance(page, false, w, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod transfer_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Focusable as _;
    use inser_agents::harness::{Question, QuestionOption};

    pub(super) fn request() -> QuestionRequest {
        let q = |id: &str, multi: bool| Question {
            id: id.into(),
            header: "Contrôles".into(),
            question: "Quels tests lancer ?".into(),
            multi_select: multi,
            options: ["Unitaires", "Intégration", "Visuels", "Manuels"]
                .into_iter()
                .map(|s| QuestionOption { label: s.into(), description: String::new() })
                .collect(),
        };
        QuestionRequest { id: "demande".into(), task_id: "session".into(), turn: 1, questions: vec![q("unique", false), q("multiple", true)] }
    }

    #[test]
    fn choix_simple_ou_libre_et_retour_au_brouillon() {
        let mut d = Draft::new(request());
        let q = &d.request.questions[0];
        let r = &mut d.replies[0];
        r.choose(q, 1);
        r.choose(q, 0);
        assert_eq!(r.values(q).unwrap(), ["Unitaires"]);
        r.choose(q, q.options.len());
        assert!(r.values(q).is_err());
        r.other = "  À préciser  ".into();
        assert_eq!(r.values(q).unwrap(), ["À préciser"]);
        r.choose(q, 2);
        assert_eq!(r.values(q).unwrap(), ["Visuels"]);
        r.choose(q, q.options.len());
        assert_eq!(r.values(q).unwrap(), ["À préciser"]);
    }

    #[test]
    fn reponses_partielles_et_choix_multiples_sans_doublons() {
        let mut d = Draft::new(request());
        assert!(d.answers_through(1).unwrap().is_empty());
        let q = &d.request.questions[1];
        for i in [3, 0, 3, 2, 4] {
            d.replies[1].choose(q, i);
        }
        d.replies[1].other = "Visuels".into();
        let answers = d.answers_through(1).unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers["multiple"], ["Unitaires", "Visuels"]);
        d.replies[1].other = "Parcours clavier".into();
        assert_eq!(d.answers_through(1).unwrap()["multiple"], ["Unitaires", "Visuels", "Parcours clavier"]);
    }

    #[test]
    fn limites_du_harness_sur_les_caracteres_et_les_choix() {
        let mut d = Draft::new(request());
        let q = &d.request.questions[1];
        d.replies[1].choose(q, 4);
        d.replies[1].other = "🥐".repeat(2_000);
        assert!(d.answers_through(1).is_ok());
        d.replies[1].other.push('x');
        assert!(d.answers_through(1).is_err());
        d.replies[1].other = "E2E".into();
        for i in 0..4 {
            d.replies[1].choose(q, i);
        }
        assert!(d.answers_through(1).is_err());
        d.replies[1].choose(q, 0);
        assert_eq!(d.answers_through(1).unwrap()["multiple"].len(), 4);
    }

    #[gpui_kit::test]
    fn reponse_dans_le_fil_et_refus_sans_perdre_la_saisie(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::store::TaskLog;
        use crate::thread::ThreadView;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};

        let (window, store, composer) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            // Le client reçoit une demande absente du mock. Son refus doit laisser réessayer.
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            let request = request();
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let view = serde_json::from_value(serde_json::json!({
                    "taskId": "session", "repo": "/r", "engine": "codex", "state": "running"
                })).expect("session");
                s.tasks.insert(request.task_id.clone(), view);
                s.logs.insert(request.task_id.clone(), TaskLog { loaded: true, ..Default::default() });
                s.questions.insert(request.id.clone(), request);
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(420.0), px(620.0)) })),
                ..Default::default()
            };
            let (window, thread) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| ThreadView::new("session", window, cx))).unwrap();
            (window, store, thread.read(cx).composer().focus_handle(cx))
        });
        let first = ("question-choice", 0usize);
        let other = ("question-choice", 4usize);
        store.update(cx, |s, cx| {
            s.connected = true;
            s.link = inser_agents::store::HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.session_protocols.dormant_decision_protocol = Some(1);
            s.harness_methods = Some(["harness_question_left".into()].into_iter().collect());
            s.tasks.get_mut("session").unwrap().state = inser_agents::harness::TaskState::Closed;
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let text = w.find("question-session-settings").label().unwrap().to_string();
            assert!(text.contains("model") && text.contains("permission") && text.contains("Skip"), "{text}");
        }).unwrap();
        store.update(cx, |s, cx| {
            s.connected = false;
            s.link = inser_agents::store::HarnessLink::Connecting { attempt: 1 };
            s.rpc_protocol = None;
            s.session_protocols.dormant_decision_protocol = None;
            s.harness_methods = None;
            s.tasks.get_mut("session").unwrap().state = inser_agents::harness::TaskState::Running;
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("question-session-settings").is_none());
            assert_eq!(w.find(first).role(), Some(Role::RadioButton));
            assert_eq!(w.find(first).label(), Some("Unitaires"));
            w.click(first, cx);
            assert_eq!(w.find(first).checked(), Some(true));
            w.click("question-next", cx);
            assert_eq!(w.find(first).role(), Some(Role::CheckBox));
            w.press("space", cx);
            assert_eq!(w.find(first).checked(), Some(true));
            w.click(other, cx);
            assert_eq!(w.find(other).checked(), Some(true));
            assert_eq!(w.find("question-next").disabled(), Some(true));
            w.click("question-prev", cx);
            assert_ne!(w.find("question-next").disabled(), Some(true));
            w.click("question-next", cx);
            assert_eq!(w.find(other).checked(), Some(true));
            w.click(other, cx);
            w.click(other, cx);
            w.input("Écran étroit", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let draft = cx.global::<Drafts>().0["demande"].read(cx);
            assert_eq!(draft.answers_through(1).unwrap()["multiple"], ["Unitaires", "Écran étroit"]);
            w.click("question-prev", cx);
            assert_eq!(w.find(first).checked(), Some(true));
            w.click("question-next", cx);
            assert_eq!(w.find(other).checked(), Some(true));
            w.click("question-next", cx);
            assert_eq!(w.find("question-next").disabled(), Some(true));
            assert!(store.read(cx).answering_question("demande"));
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(store.read(cx).question_error("demande").is_some());
            assert_eq!(w.find("question-next").label(), Some("Retry"));
            assert_eq!(w.find(other).checked(), Some(true));
            let draft = cx.global::<Drafts>().0["demande"].read(cx);
            assert_eq!(draft.replies[1].other, "Écran étroit");
            w.click(first, cx);
            store.update(cx, |s, cx| {
                s.questions.clear();
                cx.notify();
            });
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, _| assert!(composer.is_focused(w))).unwrap();
        cx.update(|cx| assert!(cx.global::<Drafts>().0.is_empty()));
    }
}
