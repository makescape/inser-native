//! US16 · T081 · Le rendu de « Préparer une revue », dans une surface centrée sur la fenêtre.
//!
//! Même gabarit que la correction d'US14 : étroite (600 px au plus, 16 px de marge dans une
//! fenêtre étroite), haut fixe, voile léger, le fil reste lisible derrière. Trois bandes :
//! - l'en-tête : ce que fait l'étape, la PR et la révision en discret, les outils ;
//! - le corps : à la préparation, les états, le verdict, le message, les notes cochées, puis les
//!   fils ; à la confirmation, la destination, le contenu exact et la limite de GitHub ;
//! - le pied : qui verra la publication (jamais l'agent), puis une seule action, à droite.
//!
//! Ce qui la distingue de la demande à l'agent : le globe de la destination publique, le compte
//! nommé au pied, et la confirmation séparée qui nomme GitHub dans son action. Un seul accent :
//! l'anneau de focus ; la coche et l'action principale sont des aplats neutres. La surface tient
//! le clavier (focus piégé, Échap et clic dehors reviennent d'une étape ou referment sans rien
//! perdre) et le rend à sa fermeture ; aucune touche n'atteint le fil derrière elle hors saisie.

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::{Focusable as _, MouseButton, anchored, deferred, point};

use super::*;

/// Largeur de la surface ; dans une fenêtre étroite, elle garde `EDGE` de chaque côté.
const WIDTH: f32 = 600.0;
const EDGE: f32 = 16.0;
/// Le haut de la surface reste fixe quand son contenu change de hauteur.
const TOP_RATIO: f32 = 0.18;
const TOP_MAX: f32 = 160.0;
/// Le fil reste lisible derrière la surface.
const VEIL: f32 = 0.35;

/// Ce que l'étape de préparation dessine, lu en une fois au bureau du profil.
struct Prepared {
    lines: Vec<(PublicLine, bool)>,
    selected: usize,
    notice: Option<String>,
}

impl SessionPanelView {
    /// La surface centrée sur la fenêtre, si une revue publique est ouverte ; sinon rend le
    /// clavier à qui l'avait. À appeler après le contenu de la fiche, dans le même rendu.
    pub(in crate::session_panel) fn public_review_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.check_public_surface(cx);
        self.sync_public_fields(window, cx);
        let token = self.public_token();
        let report = token.as_ref().and_then(|(_, key, _)| self.public_report(key).cloned());
        let panel_focus = self.focus.clone();
        let state = self.public_state_mut()?;
        let (Some((profile, key, step)), Some(report)) = (token, report) else {
            if std::mem::take(&mut state.shown) {
                let previous = state.previous.take();
                // Le clavier ne revient que s'il était resté dans la surface (ou nulle part).
                if state.focus.as_ref().is_some_and(|f| f.contains_focused(window, cx)) || window.focused(cx).is_none() {
                    match previous.filter(|p| p.is_rendered(window)) {
                        Some(previous) => window.focus(&previous, cx),
                        None => window.focus(&panel_focus, cx),
                    }
                }
            }
            return None;
        };
        let focus = state.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let refocus = std::mem::take(&mut state.refocus);
        if !state.shown {
            state.shown = true;
            state.previous = window.focused(cx);
            window.focus(&focus, cx);
        } else if refocus {
            window.focus(&focus, cx);
        }
        let message = state.message.clone();
        let replying = state.opened.as_ref().and_then(|o| o.replying.clone());
        let text_focus: Vec<FocusHandle> = state.fields.values().map(|f| f.input.focus_handle(cx)).collect();

        let reviews = PublicReviews::global(cx);
        let dk = draft_key(&key.pr, &key.account);
        let confirm = match &step {
            Step::Confirm(id) => {
                // L'accord du clic portera sur exactement ce qui est rendu ici, limite comprise.
                let shown = self.public_shown(cx);
                let s = reviews.read(cx);
                s.profile(&profile).and_then(|pd| {
                    let action = pd.desk.pending(id)?;
                    Some((confirm_model(id, action, &report, &pd.writes(), pd.launched(id)), shown?))
                })
            }
            Step::Prepare => None,
        };
        let t = *cx.tokens();
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let top = (height * TOP_RATIO).clamp(EDGE, TOP_MAX);

        let close = self.pub_click(Some(PubAction::Close), cx);
        let (title, back, body, foot) = match confirm {
            Some((model, shown)) => {
                let back = self.pub_tool("agents-sp-pub-back", Lucide::ArrowLeft, 14.0, tr("Back to the preparation (Esc)", "Revenir à la préparation (Échap)"), PubAction::Back, cx);
                let title = model.title.clone();
                let body = self.confirm_body(&model, message, cx);
                let foot = self.confirm_foot(&model, shown, cx);
                (title, Some(back), body, foot)
            }
            None => {
                let prepared = {
                    let s = reviews.read(cx);
                    let pd = s.profile(&profile);
                    let empty = Desk::default();
                    let desk = pd.map_or(&empty, |p| &p.desk);
                    let writes = pd.map_or_else(|| Err(no_profile()), |p| p.writes());
                    let lines = public_lines(&PublicView { desk, key: &key, report: &report, writes: &writes });
                    Prepared {
                        lines: lines
                            .into_iter()
                            .map(|l| {
                                let running = matches!(&l, PublicLine::Outcome { intent_id, .. } if pd.is_some_and(|p| p.running(intent_id)));
                                (l, running)
                            })
                            .collect(),
                        selected: desk.draft(&dk).map_or(0, |d| d.notes.iter().filter(|n| n.selected).count()),
                        notice: pd.and_then(|p| p.notice(&dk)).map(str::to_string),
                    }
                };
                let (body, ready) = self.prepare_body(prepared.lines, prepared.notice, message, replying, cx);
                let foot = self.prepare_foot(&key, ready, prepared.selected, cx);
                (tr("Prepare a review", "Préparer une revue").to_string(), None, body, foot)
            }
        };
        let close_tool = self.pub_tool("agents-sp-pub-close", Lucide::X, 13.0, tr("Close (Esc)", "Fermer (Échap)"), PubAction::Close, cx);
        let name: SharedString = title.clone().into();
        let header = pub_header(title, &key, back, 8.0 + 26.0, cx);

        let surface = floating(cx)
            .id("agents-sp-pub-surface")
            .role(gpui_kit::Role::Dialog)
            .aria_label(name)
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .test_support()
            // Les raccourcis du mode Agents ne s'appliquent pas sous une superposition.
            .key_context("AgentsOverlay")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.close_public_review(cx);
                }
            }))
            // GPUI ne remet les caractères au champ qu'après la propagation de la touche : hors
            // saisie, rien n'atteint la fiche ni le fil.
            .on_key_down(move |_, window, cx| {
                if !text_focus.iter().any(|f| f.is_focused(window)) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .w(px(WIDTH.min((width - 2.0 * EDGE).max(0.0))))
            .max_h(px((height - top - EDGE).max(0.0)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(t.hairline)
            .rounded(px(inser_ui::metrics::PANEL_RADIUS))
            .text_role(typography::MENU_ITEM, cx)
            .text_color(t.fg)
            .child(header)
            .child(
                div()
                    .id("agents-sp-pub-body")
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(t.hairline)
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .py(px(8.0))
                    .children(body),
            )
            .child(foot)
            // L'outil de fermeture vient en dernier dans l'ordre du clavier.
            .child(div().absolute().top(px(12.0)).right(px(12.0)).flex().items_center().gap(px(2.0)).child(close_tool))
            .focus_trap("agents-sp-pub-trap", &focus);

        Some(
            deferred(
                anchored().position(point(px(0.0), px(0.0))).child(
                    div()
                        .id("agents-sp-pub-backdrop")
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .flex()
                        .items_start()
                        .justify_center()
                        .pt(px(top))
                        .bg(t.thread.opacity(VEIL))
                        // Le clic dehors est absorbé : il revient d'une étape ou referme, sans
                        // rien perdre, et n'atteint ni le fil ni la fiche.
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            close(cx);
                        })
                        .child(surface),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Un outil de l'en-tête : icône, nom accessible, infobulle ; vérifié au clic.
    fn pub_tool(&mut self, id: &'static str, lucide: Lucide, size: f32, label: &'static str, action: PubAction, cx: &mut Context<Self>) -> AnyElement {
        let click = self.pub_click(Some(action), cx);
        small(id.into(), lucide, size, label.into(), move |_, cx| click(cx), cx)
    }

    /// La préparation : motifs, états, verdict, message, notes, puis les fils. Rend aussi si
    /// « Continuer » est possible et pourquoi pas.
    fn prepare_body(
        &mut self,
        lines: Vec<(PublicLine, bool)>,
        notice: Option<String>,
        message: Option<(String, bool)>,
        replying: Option<String>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, bool) {
        let t = *cx.tokens();
        let mut out = Vec::new();
        let (mut ready, mut threads) = (false, false);
        if let Some((text, alarming)) = message {
            out.push(pub_text("agents-sp-pub-message".into(), text, if alarming { t.danger } else { t.fg_muted }, true, cx));
        }
        if let Some(text) = notice {
            out.push(pub_text("agents-sp-pub-notice".into(), text, t.danger, true, cx));
        }
        for (i, (line, running)) in lines.into_iter().enumerate() {
            match line {
                PublicLine::Heading(_) | PublicLine::Destination(_) | PublicLine::Preview { .. } => {}
                PublicLine::Notice { text, alarming } => {
                    out.push(pub_text(format!("agents-sp-pub-n{i}"), text, if alarming { t.diag_warning } else { t.fg_muted }, alarming, cx));
                }
                PublicLine::Outcome { intent_id, text, alarming, url, recheck, dismiss } => {
                    out.push(self.pub_outcome(intent_id, text, alarming, url, recheck && !running, dismiss && !running, cx));
                }
                PublicLine::Verdicts(chips) => out.push(self.pub_verdicts(chips, cx)),
                PublicLine::Body(_) => out.extend(self.pub_field("body", tr("Review message", "Message de la revue"), cx)),
                PublicLine::Note { id, label, body, selected, reason, published } => {
                    out.push(self.pub_note(id, label, body, selected, reason, published, cx));
                }
                PublicLine::PreviewButton { enabled, reason } => {
                    ready = enabled;
                    if let Some(why) = reason {
                        out.push(pub_text("agents-sp-pub-why".into(), why, t.fg_muted, false, cx));
                    }
                }
                PublicLine::Thread { id, label, comment_id, resolved, anchor, .. } => {
                    if !threads {
                        threads = true;
                        out.push(div().flex_none().h(px(1.0)).mx(px(8.0)).my(px(8.0)).bg(t.divider).into_any_element());
                    }
                    let open = replying.as_deref() == Some(id.as_str());
                    out.push(self.pub_thread(id.clone(), label, comment_id, resolved, anchor, open, cx));
                    if open && let Some(comment) = comment_id {
                        out.extend(self.pub_field(&format!("reply:{id}"), tr("Public reply", "Réponse publique"), cx));
                        let continue_reply = self.pub_chip(
                            format!("agents-sp-pub-reply-continue-{id}"),
                            tr("Continue with this reply", "Continuer avec cette réponse").into(),
                            Some(tr("Shows exactly what will be published, before any sending", "Montre exactement ce qui sera publié, avant tout envoi")),
                            PubAction::Thread(id.clone(), ThreadOp::Reply(comment)),
                            cx,
                        );
                        out.push(div().flex_none().flex().justify_end().px(px(8.0)).pb(px(6.0)).child(continue_reply).into_any_element());
                    }
                }
            }
        }
        (out, ready)
    }

    /// Le pied de la préparation : la destination publique, puis « Continuer » et le nombre de
    /// notes retenues.
    fn prepare_foot(&mut self, key: &DiscussionKey, ready: bool, selected: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let lead: SharedString = foot_label(key).into();
        let primary = self.pub_primary(
            "agents-sp-pub-continue",
            tr("Continue", "Continuer").into(),
            (selected > 0).then(|| selected.to_string()),
            ready.then_some(PubAction::Continue),
            cx,
        );
        pub_foot(
            div()
                .id("agents-sp-pub-destination")
                .role(gpui_kit::Role::Label)
                .test_support()
                .aria_label(lead.clone())
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg_muted)
                .child(div().flex_none().child(Icon::new(Lucide::Globe).with_size(px(12.0))))
                .child(div().min_w_0().child(lead))
                .into_any_element(),
            vec![primary],
            cx,
        )
    }

    /// La confirmation : la destination, le contenu exact, la limite de GitHub, et pourquoi
    /// l'action ne répond pas s'il y a lieu.
    fn confirm_body(&mut self, model: &ConfirmModel, message: Option<(String, bool)>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut out = Vec::new();
        if let Some((text, alarming)) = message {
            out.push(pub_text("agents-sp-pub-message".into(), text, if alarming { t.danger } else { t.fg_muted }, true, cx));
        }
        let destination: SharedString = model.destination.clone().into();
        out.push(
            div()
                .id("agents-sp-pub-confirm-destination")
                .role(gpui_kit::Role::Label)
                .test_support()
                .aria_label(destination.clone())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .pt(px(4.0))
                .pb(px(8.0))
                .text_role(typography::META, cx)
                .text_color(t.fg_soft)
                .child(div().flex_none().text_color(t.fg).child(Icon::new(Lucide::Globe).with_size(px(13.0))))
                .child(div().min_w_0().child(destination))
                .into_any_element(),
        );
        let rows: Vec<AnyElement> = model
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                div()
                    .id(("agents-sp-pub-line", i))
                    .role(gpui_kit::Role::Label)
                    .test_support()
                    .aria_label(row.clone())
                    .flex_none()
                    .when(i == 0, |d| d.text_role(typography::BUTTON_PRIMARY, cx).text_color(t.fg).pb(px(3.0)))
                    .when(i > 0, |d| d.text_color(t.fg_soft))
                    .child(SharedString::from(row.clone()))
                    .into_any_element()
            })
            .collect();
        out.push(
            div()
                .id("agents-sp-pub-content")
                .role(gpui_kit::Role::Group)
                .test_support()
                .aria_label(tr("Content to publish", "Contenu à publier"))
                .flex_none()
                .mx(px(8.0))
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(t.fills().field)
                .max_h(px(260.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .min_w_0()
                .text_role(typography::META, cx)
                .children(rows)
                .into_any_element(),
        );
        out.push(pub_text("agents-sp-pub-limits".into(), model.limits.clone(), t.fg_muted, false, cx));
        if let Some(reason) = &model.reason {
            out.push(pub_text("agents-sp-pub-unavailable".into(), reason.clone(), t.danger, true, cx));
        }
        out
    }

    /// Le pied de la confirmation : ce que fait l'action, l'abandon, puis l'action qui nomme
    /// GitHub. L'accord porte sur l'avis rendu ici (`shown`).
    fn confirm_foot(&mut self, model: &ConfirmModel, shown: Shown, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let lead: SharedString = model.foot.clone().into();
        let quiet = self.pub_quiet("agents-sp-pub-cancel", tr("Edit", "Modifier"), PubAction::Back, cx);
        let primary = self.pub_primary("agents-sp-pub-publish", model.primary.clone().into(), None, model.publishable.then_some(PubAction::Publish(shown)), cx);
        pub_foot(
            div()
                .id("agents-sp-pub-foot")
                .role(gpui_kit::Role::Label)
                .test_support()
                .aria_label(lead.clone())
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg_muted)
                .child(lead)
                .into_any_element(),
            vec![quiet, primary],
            cx,
        )
    }

    /// Les trois verdicts : un petit sélecteur à trois segments, un seul choisi (un second clic
    /// le retire).
    fn pub_verdicts(&mut self, chips: Vec<(ReviewEvent, &'static str, bool)>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let caption = tr("Verdict", "Verdict");
        let segments: Vec<AnyElement> = chips
            .into_iter()
            .map(|(event, label, on)| {
                let help: SharedString = event_help(event).into();
                let click = self.pub_click(Some(PubAction::Verdict(if on { None } else { Some(event) })), cx);
                let id = match event {
                    ReviewEvent::Comment => "agents-sp-pub-verdict-comment",
                    ReviewEvent::Approve => "agents-sp-pub-verdict-approve",
                    ReviewEvent::RequestChanges => "agents-sp-pub-verdict-request-changes",
                };
                gpui_kit::base::Button::new(id)
                    .accessibility_label(SharedString::from(label))
                    .aria_description(help.clone())
                    .role(gpui_kit::Role::RadioButton)
                    .aria_toggled(if on { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(help.clone(), w, cx))
                    .flex_none()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!on, |d| d.text_color(t.fg_muted).hover(move |d| d.text_color(t.fg)))
                    .on_click(move |_, _, cx| click(cx))
                    .child(label)
                    .into_any_element()
            })
            .collect();
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(6.0))
            .child(div().flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(caption))
            .child(
                div()
                    .id("agents-sp-pub-verdicts")
                    .role(gpui_kit::Role::RadioGroup)
                    .aria_label(caption)
                    .flex_none()
                    .flex()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(t.fills().field)
                    .children(segments),
            )
            .into_any_element()
    }

    /// Un champ de saisie de la surface ; absent tant qu'il n'est pas créé.
    fn pub_field(&mut self, name: &str, label: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let input = self.public_field(name)?;
        Some(
            div()
                .id(SharedString::from(format!("agents-sp-pub-field-{name}")))
                .flex_none()
                .mx(px(8.0))
                .my(px(4.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(t.fills().field)
                .border_1()
                .border_color(t.hairline)
                .text_color(t.fg)
                .child(inser_ui::field::flush_textarea(Textarea::new(&input).appearance(false).aria_label(SharedString::from(label)), typography::INPUT, cx))
                .into_any_element(),
        )
    }

    /// Une note pour GitHub : la coche (incluse ou non dans l'aperçu), son emplacement, son
    /// texte, le retrait ; son motif si elle est bloquée.
    #[allow(clippy::too_many_arguments)]
    fn pub_note(&mut self, id: String, label: String, _body: String, selected: bool, reason: Option<String>, published: Option<u64>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name: SharedString = if selected {
            tr_format!("Included in the review · {label}", "Incluse dans la revue · {label}")
        } else {
            tr_format!("Left out of the review · {label}", "Hors de la revue · {label}")
        }
        .into();
        let click = self.pub_click(Some(PubAction::ToggleNote(id.clone(), !selected)), cx);
        let choice = gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-pub-note-{id}")))
            .accessibility_label(name)
            .role(gpui_kit::Role::CheckBox)
            .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
            .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
            .flex_1()
            .min_w(px(146.0))
            .min_h(px(32.0))
            .flex()
            .items_center()
            .gap(px(9.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover))
            .on_click(move |_, _, cx| click(cx))
            .child(pub_mark(selected, cx))
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::MessageCircle).with_size(px(14.0))))
            .child(div().min_w_0().flex_1().truncate().text_role(typography::CAPTION.tabular(), cx).text_color(if selected { t.fg } else { t.fg_soft }).child(label));
        let remove = self.pub_tool_owned(format!("agents-sp-pub-note-remove-{id}"), Lucide::X, 12.0, tr("Remove this note", "Retirer cette note"), PubAction::RemoveNote(id.clone()), cx);
        let field = self.pub_field(&format!("note:{id}"), tr("Note for GitHub", "Note pour GitHub"), cx);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(div().flex().items_center().gap(px(4.0)).pr(px(4.0)).child(choice).child(remove))
            .children(field)
            .children(published.map(|cid| {
                pub_text(
                    format!("agents-sp-pub-note-published-{id}"),
                    tr_format!("A version is already published ({cid}); this edit stays local", "Une version est déjà publiée ({cid}) ; cette édition reste locale"),
                    t.fg_muted,
                    false,
                    cx,
                )
            }))
            .children(reason.map(|r| pub_text(format!("agents-sp-pub-note-why-{id}"), r, t.danger, true, cx)))
            .into_any_element()
    }

    fn pub_tool_owned(&mut self, id: String, lucide: Lucide, size: f32, label: &'static str, action: PubAction, cx: &mut Context<Self>) -> AnyElement {
        let click = self.pub_click(Some(action), cx);
        small(id.into(), lucide, size, label.into(), move |_, cx| click(cx), cx)
    }

    /// Un fil : son emplacement et son état, puis ses actions publiques, chacune séparée.
    #[allow(clippy::too_many_arguments)]
    fn pub_thread(&mut self, id: String, label: String, comment_id: Option<u64>, resolved: bool, anchor: Option<NoteAnchor>, replying: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let text: SharedString = label.into();
        let mut actions = Vec::new();
        if let Some(anchor) = anchor {
            actions.push(self.pub_chip(format!("agents-sp-pub-addnote-{id}"), tr("Add a note", "Ajouter une note").into(), Some(tr("Adds a note for GitHub on this line", "Ajoute une note pour GitHub sur cette ligne")), PubAction::AddNote(anchor), cx));
        }
        if comment_id.is_some() {
            let label = if replying { tr("Hide reply", "Masquer la réponse") } else { tr("Reply…", "Répondre…") };
            actions.push(self.pub_chip(format!("agents-sp-pub-reply-{id}"), label.into(), Some(tr("Write a public reply to this discussion only", "Écrire une réponse publique à cette seule discussion")), PubAction::Reply(id.clone()), cx));
        }
        actions.push(if resolved {
            self.pub_chip(format!("agents-sp-pub-reopen-{id}"), tr("Reopen…", "Rouvrir…").into(), Some(tr("Preview reopening this discussion only", "Aperçu de la réouverture de cette seule discussion")), PubAction::Thread(id.clone(), ThreadOp::Reopen), cx)
        } else {
            self.pub_chip(format!("agents-sp-pub-resolve-{id}"), tr("Resolve…", "Résoudre…").into(), Some(tr("Preview resolving this discussion only", "Aperçu de la résolution de cette seule discussion")), PubAction::Thread(id.clone(), ThreadOp::Resolve), cx)
        });
        div()
            .id(SharedString::from(format!("agents-sp-pub-thread-{id}")))
            .role(gpui_kit::Role::Group)
            .aria_label(text.clone())
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_x(px(4.0))
            .gap_y(px(4.0))
            .min_h(px(32.0))
            .px(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(div().flex_none().text_color(if resolved { t.fg_faint } else { t.fg_muted }).child(Icon::new(Lucide::MessagesSquare).with_size(px(14.0))))
                    .child(div().min_w_0().truncate().text_role(typography::CAPTION, cx).text_color(if resolved { t.fg_muted } else { t.fg_soft }).child(text)),
            )
            .children(actions)
            .into_any_element()
    }

    /// L'état d'une action publique : son motif, « Revérifier » (relecture seule), « Non
    /// publiée » quand le journal le permet, et le lien vers GitHub.
    #[allow(clippy::too_many_arguments)]
    fn pub_outcome(&mut self, intent_id: String, text: String, alarming: bool, url: String, recheck: bool, dismiss: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let label: SharedString = text.into();
        let mut actions = Vec::new();
        if recheck {
            actions.push(self.pub_chip(format!("agents-sp-pub-recheck-{intent_id}"), tr("Check again", "Revérifier").into(), Some(tr("Read GitHub again without sending anything", "Relire GitHub sans rien envoyer")), PubAction::Recheck(intent_id.clone()), cx));
        }
        if dismiss {
            actions.push(self.pub_chip(
                format!("agents-sp-pub-release-{intent_id}"),
                tr("Not published", "Non publiée").into(),
                Some(tr("After checking on GitHub: keep the draft and allow a new preview", "Après vérification sur GitHub : garder le brouillon et permettre un nouvel aperçu")),
                PubAction::Release(intent_id.clone()),
                cx,
            ));
        }
        let copy = self.copy_button(&format!("pub-o{intent_id}"), url, tr("Copy the GitHub link", "Copier le lien GitHub"), cx);
        div()
            .id(SharedString::from(format!("agents-sp-pub-outcome-{intent_id}")))
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(2.0))
            .child(
                div()
                    .id(SharedString::from(format!("agents-sp-pub-outcome-text-{intent_id}")))
                    .role(gpui_kit::Role::Status)
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_role(typography::CAPTION, cx)
                    .text_color(if alarming { t.diag_warning } else { t.fg_soft })
                    .child(div().flex_none().child(Icon::new(if alarming { Lucide::TriangleAlert } else { Lucide::BadgeCheck }).with_size(px(13.0))))
                    .child(div().min_w_0().child(label)),
            )
            .children(actions)
            .child(copy)
            .into_any_element()
    }

    /// Une petite action en texte, cerclée d'un filet.
    fn pub_chip(&mut self, id: String, label: SharedString, help: Option<&'static str>, action: PubAction, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let click = self.pub_click(Some(action), cx);
        gpui_kit::base::Button::new(SharedString::from(id))
            .accessibility_label(label.clone())
            .when_some(help, |b, help| b.aria_description(SharedString::from(help)).tooltip(move |w, cx| inser_ui::primitives::tooltip(SharedString::from(help), w, cx)))
            .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring_bordered(t.accent)]))
            .flex_none()
            .h(px(22.0))
            .flex()
            .items_center()
            .px(px(7.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::CAPTION, cx)
            .text_color(t.fg_soft)
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .on_click(move |_, _, cx| click(cx))
            .child(label)
            .into_any_element()
    }

    /// L'action de l'étape : courte, à droite, en aplat neutre (jamais la couleur d'accent).
    /// Sans action, elle reste lisible et ne répond pas.
    fn pub_primary(&mut self, id: &'static str, label: SharedString, count: Option<String>, action: Option<PubAction>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let enabled = action.is_some();
        let click = self.pub_click(action, cx);
        gpui_kit::base::Button::new(id)
            .disabled(!enabled)
            .tab_stop(enabled)
            .focusable(enabled)
            .accessibility_label(label.clone())
            .focus_visible(move |d| d.bg(t.fg).shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, t.raised)))
            .flex_none()
            .h(px(30.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .rounded(px(6.0))
            .text_role(typography::BUTTON_PRIMARY, cx)
            .when(enabled, |d| d.bg(t.fg).text_color(t.raised).cursor_pointer().hover(move |d| d.opacity(0.88)))
            .when(!enabled, |d| d.bg(t.fills().field).text_color(t.fg_muted))
            .on_click(move |_, _, cx| click(cx))
            .child(label)
            .children(count.map(|count| div().text_role(typography::BUTTON_SM.tabular(), cx).opacity(0.8).child(format!("({count})"))))
            .into_any_element()
    }

    /// Une action secondaire du pied, en texte.
    fn pub_quiet(&mut self, id: &'static str, label: &'static str, action: PubAction, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let click = self.pub_click(Some(action), cx);
        gpui_kit::base::Button::new(id)
            .accessibility_label(SharedString::from(label))
            .focus_visible(move |d| d.bg(t.raised).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
            .flex_none()
            .h(px(28.0))
            .flex()
            .items_center()
            .px(px(10.0))
            .rounded(px(6.0))
            .text_role(typography::BUTTON, cx)
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .on_click(move |_, _, cx| click(cx))
            .child(label)
            .into_any_element()
    }
}

/// Le pied : ce qu'il faut savoir à gauche, les actions à droite. Étroit, les actions passent à
/// la ligne et restent à droite.
fn pub_foot(lead: AnyElement, actions: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .flex_none()
        .border_t_1()
        .border_color(t.hairline)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_x(px(12.0))
        .gap_y(px(8.0))
        .px(px(16.0))
        .py(px(12.0))
        .child(div().flex_1().min_w(px(200.0)).child(lead))
        .child(div().flex_none().flex().items_center().gap(px(4.0)).children(actions))
        .into_any_element()
}

/// La coche d'une note : 14 px, aplat neutre.
fn pub_mark(on: bool, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .size(px(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .when(!on, |d| d.border_color(t.fg_faint))
        .when(on, |d| d.bg(t.fg).border_color(t.fg).text_color(t.raised).child(Icon::new(Lucide::Check).with_size(px(11.0))))
        .into_any_element()
}

/// L'en-tête : le retour s'il y en a un, ce que fait l'étape, puis la PR et la révision en
/// discret. `tools_width` : la place de l'outil posé par-dessus, à droite.
fn pub_header(title: String, key: &DiscussionKey, back: Option<AnyElement>, tools_width: f32, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let name: SharedString = title.into();
    let pr: SharedString = key.pr.label().into();
    let head: SharedString = key.short_sha().to_string().into();
    let lead = if back.is_some() { 8.0 } else { 16.0 };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(50.0))
        .pl(px(lead))
        .pr(px(tools_width + 8.0))
        .children(back)
        .child(
            div()
                .id("agents-sp-pub-title")
                .role(gpui_kit::Role::Heading)
                .test_support()
                .aria_label(name.clone())
                .flex_none()
                .text_role(typography::DIALOG_TITLE, cx)
                .text_color(t.fg)
                .child(name),
        )
        .child(
            div()
                .id("agents-sp-pub-pr")
                .role(gpui_kit::Role::Label)
                .test_support()
                .aria_label(SharedString::from(format!("{pr} {head}")))
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pt(px(1.0))
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg_muted)
                .child(div().flex_none().child(Icon::new(Lucide::GitPullRequest).with_size(px(12.0))))
                .child(div().min_w_0().truncate().child(pr))
                .child(div().flex_none().text_role(typography::CAPTION.tabular(), cx).child(head)),
        )
        .into_any_element()
}

/// Un texte du corps : discret, en rouge ou en jaune s'il bloque ; annoncé s'il change.
fn pub_text(id: String, text: String, color: gpui_kit::Rgba, status: bool, cx: &App) -> AnyElement {
    let label: SharedString = text.into();
    div()
        .id(SharedString::from(id))
        .role(if status { gpui_kit::Role::Status } else { gpui_kit::Role::Label })
        .test_support()
        .aria_label(label.clone())
        .flex_none()
        .min_w_0()
        .px(px(12.0))
        .py(px(4.0))
        .text_role(typography::CAPTION, cx)
        .text_color(color)
        .child(label)
        .into_any_element()
}
