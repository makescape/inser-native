//! US43 · demandes d'action d'un client MCP sur le Board. Une entrée compacte, absente tant
//! qu'aucune demande n'existe, compte ce qui attend ta décision ; ouverte, la surface dédiée
//! montre pour chaque demande l'origine (client), l'effet et la cible, le texte proposé et
//! l'échéance, avec « Approuver une fois » et « Refuser » ; puis son suivi (état, raison d'un
//! refus, ouverture de la session). Seule cette vue décide : aucun client ne le peut.

use std::sync::Arc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, div, px,
};
use inser_agents::harness::escape_invisible_message;
use inser_agents::settings::mcp::control::{
    effect_line, excerpt, install_external, origin_line, request_expiry, request_refusal_text, request_state_label, shown_client,
    shown_place,
};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};
use inser_core::control_mcp::{ControlMcp, DecideError, RequestId, RequestState, RequestView};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// Demandes montrées dans la surface, les plus récentes.
pub const SHOWN: usize = 20;
/// Une demande réglée reste dans l'entrée compacte une demi-heure.
pub const RECENT_MS: i64 = 30 * 60_000;
/// Longueur du texte proposé montré.
const EXCERPT: usize = 160;

pub struct ExternalRequests {
    server: Option<Arc<ControlMcp>>,
    open: bool,
    reviewing: Option<RequestId>,
    error: Option<String>,
    _watch: Task<()>,
}

/// Les demandes à montrer : celles qui attendent ou sont en cours, puis les réglées récentes ;
/// les plus récentes d'abord, bornées.
pub fn visible_requests(all: Vec<RequestView>, now_ms: i64) -> Vec<RequestView> {
    let mut out: Vec<RequestView> = all
        .into_iter()
        .rev()
        .filter(|r| {
            matches!(r.state, RequestState::Pending | RequestState::Approved | RequestState::Admitted)
                || now_ms - r.decided_at_ms.unwrap_or(r.created_at_ms).max(r.created_at_ms) < RECENT_MS
                || r.state == RequestState::Indeterminate
        })
        .collect();
    out.sort_by_key(|r| r.state != RequestState::Pending);
    // Les décisions encore possibles restent toutes accessibles, y compris si
    // plusieurs clients remplissent en même temps leur quota de propositions.
    let pending = out.iter().take_while(|r| r.state == RequestState::Pending).count();
    out.truncate(SHOWN.max(pending));
    out
}

/// « 2 à décider » ; « Rien à décider ».
pub fn entry_summary(pending: usize) -> String {
    match pending {
        0 => tr("Nothing to decide", "Rien à décider").into(),
        1 => tr("1 to decide", "1 à décider").into(),
        n => tr_format!("{n} to decide", "{n} à décider"),
    }
}

impl ExternalRequests {
    /// Le serveur d'Inser (`Core::control_mcp`) ; sans `Core`, l'entrée n'apparaît jamais.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let server = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.control_mcp.clone());
        if let Some(s) = &server {
            install_external(s.clone(), cx);
        }
        Self::with_server(server, cx)
    }

    /// Une surface branchée sur `server` (fixture : données et horloge synthétiques).
    pub fn with_server(server: Option<Arc<ControlMcp>>, cx: &mut Context<Self>) -> Self {
        let watch = match &server {
            Some(s) => {
                let mut changes = s.watch_requests();
                cx.spawn(async move |this, cx| {
                    while changes.changed().await.is_ok() {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                })
            }
            None => Task::ready(()),
        };
        Self { server, open: false, reviewing: None, error: None, _watch: watch }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        self.reviewing = None;
        self.error = None;
        cx.notify();
    }

    /// « via Assistant A » : la session a été créée à la demande de ce client, après accord.
    pub fn origin(&self, task_id: &str) -> Option<String> {
        let name = self.server.as_ref()?.origin_of(task_id)?;
        let name = shown_client(&name);
        Some(tr_format!("via {name}", "via {name}"))
    }

    pub fn requests(&self) -> Vec<RequestView> {
        match &self.server {
            Some(s) => visible_requests(s.requests(), s.now_ms()),
            None => Vec::new(),
        }
    }

    fn review(&mut self, id: Option<RequestId>, cx: &mut Context<Self>) {
        self.reviewing = id;
        self.error = None;
        cx.notify();
    }

    /// La décision, une fois. Approuvée : admise aussitôt par le chemin local du store.
    pub fn decide(&mut self, id: &RequestId, approve: bool, cx: &mut Context<Self>) {
        let Some(server) = self.server.clone() else { return };
        if approve && self.reviewing.as_ref() != Some(id) {
            self.error = Some(tr("Review this request before approving it.", "Relis cette demande avant de l’approuver.").into());
            cx.notify();
            return;
        }
        self.reviewing = None;
        self.error = match server.decide(id, approve) {
            Ok(_) => {
                if approve && let Some(store) = AgentsStore::try_global(cx) {
                    install_external(server.clone(), cx);
                    store.update(cx, |s, cx| s.admit_external(&server, cx)).detach();
                }
                None
            }
            Err(DecideError::Refused(reason)) => Some(request_refusal_text(reason).into()),
            Err(_) => Some(tr("This request was already decided, withdrawn or expired.", "Cette demande est déjà décidée, retirée ou expirée.").into()),
        };
        cx.notify();
    }

    fn project_label(&self, key: &str) -> String {
        self.server
            .as_ref()
            .and_then(|s| s.projects().into_iter().find(|p| p.key == key))
            .map(|p| p.label)
            .unwrap_or_else(|| tr("removed project", "projet retiré").into())
    }

    fn request_row(&self, r: &RequestView, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = r.id.as_str().to_string();
        let store = AgentsStore::try_global(cx);
        let target = r.session.clone().or_else(|| r.result_session.clone());
        let title = target.as_ref().and_then(|id| store.as_ref().filter(|s| s.read(cx).tasks.contains_key(id)).map(|s| s.read(cx).title_of(id)));
        let effect = effect_line(r, &self.project_label(&r.project), title.as_deref());
        let detail = match r.state {
            RequestState::Pending => format!("{} · {}", origin_line(r), request_expiry(r, now)),
            RequestState::Refused(reason) => format!("{} · {}", origin_line(r), request_refusal_text(reason)),
            _ => origin_line(r),
        };
        let pending = r.state == RequestState::Pending;
        let reviewing = pending && self.reviewing.as_ref() == Some(&r.id);
        let review_id = r.id.clone();
        let project = shown_place(&r.project);
        let destination = target.as_ref().map_or_else(|| project.clone(), |id| format!("{project} · {}", shown_place(id)));
        let (approve_id, deny_id) = (r.id.clone(), r.id.clone());
        let follow = target.filter(|id| store.as_ref().is_some_and(|s| s.read(cx).tasks.contains_key(id)));
        let status_color = match r.state {
            RequestState::Pending | RequestState::Indeterminate => t.diag_warning,
            RequestState::Refused(_) => t.diag_error,
            _ => t.fg_muted,
        };
        div()
            .id(SharedString::from(format!("board-external-{key}")))
            .role(gpui_kit::Role::Group)
            .aria_label(effect.clone())
            .aria_description(detail.clone())
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(t.divider)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(div().min_w_0().flex_1().truncate().font_weight(FontWeight::SEMIBOLD).text_color(t.fg).child(effect))
                    .child(div().flex_none().text_role(typography::CAPTION_SM, cx).text_color(status_color).child(request_state_label(r.state))),
            )
            .child(div().text_role(typography::CAPTION_SM, cx).text_color(t.fg_muted).child(detail))
            .when(reviewing, |d| {
                d.child(div().text_role(typography::CAPTION_SM, cx).text_color(t.fg_soft).child(destination))
                    .when(!r.text.is_empty(), |d| {
                        // Le texte entier, tel qu'il partira ; ce qui ne se verrait pas est écrit.
                        let text = escape_invisible_message(&r.text);
                        d.child(
                            div()
                                .id(SharedString::from(format!("board-external-{key}-text")))
                                .role(gpui_kit::Role::Label)
                                .aria_label(text.clone())
                                .min_w_0()
                                .py(px(8.0))
                                .text_color(t.fg)
                                .child(text),
                        )
                    })
            })
            .when(!reviewing && !r.text.trim().is_empty(), |d| {
                d.child(
                    div()
                        .text_role(typography::CAPTION_SM, cx)
                        .text_color(t.fg_soft)
                        .line_clamp(2)
                        .child(excerpt(&r.text, EXCERPT)),
                )
            })
            .when(pending || follow.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(pending, |d| {
                            d.child(
                                Button::new(SharedString::from(format!("board-external-{key}-review")))
                                    .tone(Tone::Ghost)
                                    .label(if reviewing { tr("Back", "Retour") } else { tr("Review request", "Relire la demande") })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.review((!reviewing).then(|| review_id.clone()), cx);
                                    })),
                            )
                        })
                        .when(reviewing, |d| {
                            d.child(
                                Button::new(SharedString::from(format!("board-external-{key}-approve")))
                                    .tone(Tone::Raised)
                                    .icon(Lucide::Check)
                                    .label(tr("Approve once", "Approuver une fois"))
                                    .title(tr("Approve this specific request after a final check", "Approuver uniquement cette demande après une dernière vérification"))
                                    .on_click(cx.listener(move |this, _, _, cx| this.decide(&approve_id, true, cx))),
                            )
                        })
                        .when(pending, |d| {
                            d.child(
                                Button::new(SharedString::from(format!("board-external-{key}-deny")))
                                    .tone(Tone::Ghost)
                                    .icon(Lucide::X)
                                    .label(tr("Deny", "Refuser"))
                                    .on_click(cx.listener(move |this, _, _, cx| this.decide(&deny_id, false, cx))),
                            )
                        })
                        .when_some(follow, |d, id| {
                            d.child(
                                Button::new(SharedString::from(format!("board-external-{key}-open")))
                                    .tone(Tone::Ghost)
                                    .icon(Lucide::ExternalLink)
                                    .label(tr("Open session", "Ouvrir la session"))
                                    .on_click(move |_, _, cx: &mut App| {
                                        if let Some(store) = AgentsStore::try_global(cx) {
                                            store.update(cx, |s, cx| s.open_session(&id, false, cx));
                                        }
                                    }),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for ExternalRequests {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let requests = self.requests();
        if requests.is_empty() {
            return div().into_any_element();
        }
        let t = *cx.tokens();
        let now = self.server.as_ref().map_or(0, |s| s.now_ms());
        let pending = requests.iter().filter(|r| r.state == RequestState::Pending).count();
        let summary = entry_summary(pending);
        let selected = self.reviewing.as_ref().and_then(|id| requests.iter().find(|r| &r.id == id && r.state == RequestState::Pending));
        let rows: Vec<AnyElement> = if !self.open {
            Vec::new()
        } else if let Some(r) = selected {
            vec![self.request_row(r, now, cx)]
        } else {
            requests.iter().map(|r| self.request_row(r, now, cx)).collect()
        };
        div()
            .id("board-external-panel")
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(t.divider)
            .child(
                div()
                    .id("board-external")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("External requests", "Demandes externes"))
                    .aria_description(summary.clone())
                    .aria_expanded(self.open)
                    .control(Control::LG, (30.0, 6.0), cx)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                    .child(Icon::new(Lucide::Plug).with_size(px(13.0)))
                    .child(tr("External requests", "Demandes externes"))
                    .child(div().tabular_nums().text_color(if pending > 0 { t.diag_warning } else { t.fg_muted }).child(summary))
                    .child(div().flex_1())
                    .child(Icon::new(if self.open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(13.0))),
            )
            .when_some(self.error.clone().filter(|_| self.open), |d, e| {
                d.child(div().px(px(12.0)).pb(px(6.0)).text_role(typography::CAPTION_SM, cx).text_color(t.diag_error).child(e))
            })
            .when(self.open, |d| d.child(div().id(if selected.is_some() { "board-external-review" } else { "board-external-list" }).flex().flex_col().max_h(px(320.0)).overflow_y_scroll().children(rows)))
            .into_any_element()
    }
}

/// Fixture de recette (coordinateur) : un serveur allumé à horloge fixe, un projet « alpha »,
/// une session qui travaille au tour 4 ; « Assistant A » peut proposer créations et guidages.
/// Trois demandes : une création en attente, un guidage en attente, une création refusée.
/// Aucun store requis : sans session locale, « Ouvrir la session » n'apparaît pas.
pub fn fixture_server() -> Arc<ControlMcp> {
    use inser_core::control_mcp::{
        ActionKind, ActivitySummary, Category, Clock, ControlSnapshot, GrantDuration, GrantRequest, ProjectRecord, SessionRecord, SessionState,
    };
    struct Fixed;
    impl Clock for Fixed {
        fn now_ms(&self) -> i64 {
            1_800_000_000_000
        }
    }
    let server = Arc::new(ControlMcp::with_clock(Arc::new(Fixed), [5u8; 32]));
    server.publish(ControlSnapshot {
        projects: vec![ProjectRecord { key: "/fixture/alpha".into(), label: "/fixture/alpha".into() }],
        sessions: vec![SessionRecord {
            key: "f-1".into(),
            project: "/fixture/alpha".into(),
            state: SessionState::Running,
            updated_at_ms: Some(1_800_000_000_000 - 60_000),
            activity: ActivitySummary::default(),
            turn: Some(4),
            stop_target: None,
            steerable: true,
        }],
        complete: true,
        profile: Some("fixture".into()),
    });
    server.set_enabled(true);
    let a = server
        .grant(GrantRequest {
            name: "Assistant A".into(),
            projects: ["/fixture/alpha".to_string()].into(),
            categories: [Category::Projects, Category::Sessions].into(),
            duration: GrantDuration::Minutes(60),
        })
        .expect("fixture");
    server.set_action_right(&a, "/fixture/alpha", ActionKind::CreateSession, Some(3)).expect("fixture");
    server.set_action_right(&a, "/fixture/alpha", ActionKind::GuideTurn, Some(1)).expect("fixture");
    let mut ch = server.channel(&a);
    let _ = ch.handle_line(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}"#);
    let list = ch.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_projects","arguments":{}}}"#).unwrap_or_default();
    let project = serde_json::from_str::<serde_json::Value>(&list).ok().and_then(|v| v["result"]["structuredContent"]["projects"][0]["id"].as_str().map(String::from)).unwrap_or_default();
    let sessions = ch.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_sessions","arguments":{}}}"#).unwrap_or_default();
    let session = serde_json::from_str::<serde_json::Value>(&sessions).ok().and_then(|v| v["result"]["structuredContent"]["sessions"][0]["id"].as_str().map(String::from)).unwrap_or_default();
    let call = |ch: &mut inser_core::control_mcp::Channel, name: &str, args: serde_json::Value| {
        let line = serde_json::json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": args } });
        let _ = ch.handle_line(&line.to_string());
    };
    call(&mut ch, "create_session", serde_json::json!({ "requestKey": "fx-1", "project": project, "prompt": "Ajoute un test de non-régression pour l’export CSV." }));
    call(&mut ch, "guide_turn", serde_json::json!({ "requestKey": "fx-2", "session": session, "turn": 4, "text": "Garde l’API publique inchangée." }));
    call(&mut ch, "create_session", serde_json::json!({ "requestKey": "fx-3", "project": project, "prompt": "Supprime le dossier docs." }));
    if let Some(denied) = server.requests().into_iter().find(|r| r.text.starts_with("Supprime")) {
        let _ = server.decide(&denied.id, false);
    }
    server
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;
    use inser_core::i18n::{Language, with_language};

    /// Fumée de rendu (pas une validation visuelle) : entrée compacte puis surface ouverte, en
    /// anglais et en français ; refuser une demande, approuver la création une seule fois.
    #[gpui_kit::test]
    fn entree_compacte_puis_surface_decision_unique(cx: &mut gpui_kit::TestAppContext) {
        let server = fixture_server();
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            inser_agents_ui::init(cx);
            let s = server.clone();
            gpui_kit::open_window(Default::default(), cx, move |_, cx| cx.new(|cx| ExternalRequests::with_server(Some(s), cx))).unwrap()
        });
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| {
                for lang in Language::ALL {
                    with_language(lang, || w.render_frame(cx));
                }
            })
            .unwrap();
        };
        render(cx);
        let shown = view.read_with(cx, |v, _| v.requests());
        assert_eq!(shown.len(), 3);
        assert_eq!(shown.iter().filter(|r| r.state == RequestState::Pending).count(), 2, "en attente d'abord");
        assert!(shown[..2].iter().all(|r| r.state == RequestState::Pending));
        view.update(cx, |v, cx| v.toggle(cx));
        render(cx);
        assert!(view.read_with(cx, |v, _| v.is_open()));

        let create = shown.iter().find(|r| r.text.starts_with("Ajoute")).unwrap().id.clone();
        let guide = shown.iter().find(|r| r.text.starts_with("Garde")).unwrap().id.clone();
        view.update(cx, |v, cx| v.decide(&create, true, cx));
        assert_eq!(server.pending_count(), 2, "le résumé seul ne donne pas accès à l’approbation");
        view.update(cx, |v, cx| v.decide(&guide, false, cx));
        view.update(cx, |v, cx| v.review(Some(create.clone()), cx));
        render(cx);
        assert!(view.read_with(cx, |v, _| v.reviewing.as_ref() == Some(&create)));
        view.update(cx, |v, cx| v.decide(&create, true, cx));
        view.update(cx, |v, cx| v.decide(&create, true, cx));
        assert_eq!(view.read_with(cx, |v, _| v.error().map(String::from)).as_deref(), Some("Review this request before approving it."));
        render(cx);
        let states: Vec<(String, RequestState)> = server.requests().into_iter().map(|r| (r.text, r.state)).collect();
        assert!(states.contains(&("Ajoute un test de non-régression pour l’export CSV.".into(), RequestState::Approved)), "{states:?}");
        assert!(states.iter().any(|(t, s)| t.starts_with("Garde") && *s == RequestState::Refused(inser_core::control_mcp::RequestRefusal::Denied)));
        assert_eq!(server.clients()[0].rights.iter().map(|r| r.used).sum::<u32>(), 1, "une seule place réservée");
    }

    #[test]
    fn toutes_les_demandes_en_attente_restent_accessibles() {
        let server = fixture_server();
        let pending = server.requests().into_iter().find(|r| r.state == RequestState::Pending).unwrap();
        let all: Vec<_> = (0..SHOWN + 3).map(|id| {
            let mut r = pending.clone();
            r.id = RequestId::from_raw(&format!("r_{id}"));
            r
        }).collect();
        assert_eq!(visible_requests(all, server.now_ms()).len(), SHOWN + 3);
    }

    #[test]
    fn textes_de_l_entree_fr_en() {
        assert_eq!(entry_summary(0), "Nothing to decide");
        assert_eq!(entry_summary(2), "2 to decide");
        with_language(Language::French, || {
            assert_eq!(entry_summary(1), "1 à décider");
            assert_eq!(entry_summary(3), "3 à décider");
        });
    }

    /// Sans serveur, rien ne s'affiche et rien ne se décide.
    #[gpui_kit::test]
    fn sans_serveur_aucune_entree(cx: &mut gpui_kit::TestAppContext) {
        let (_, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|cx| ExternalRequests::with_server(None, cx))).unwrap()
        });
        assert!(view.read_with(cx, |v, _| v.requests().is_empty()));
        view.update(cx, |v, cx| v.decide(&RequestId::from_raw("r_x"), true, cx));
        assert!(view.read_with(cx, |v, _| v.error().is_none()));
    }
}
