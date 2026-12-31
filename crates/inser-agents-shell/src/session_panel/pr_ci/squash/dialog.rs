//! Le récapitulatif est lié à une seule lecture et occupe la fenêtre du fil.
//!
//! Son consentement a une échéance, celle que le journal contrôle à l'envoi. « Expiré » n'est
//! écrit nulle part : chaque rendu le lit sur l'heure murale (veille comprise). Confirmation
//! désactivée, motif dit au-dessus des boutons, nouveau récapitulatif proposé. Un minuteur local
//! ne fait que redemander un rendu à l'échéance ; il ne lit rien, n'écrit rien et n'envoie
//! rien. La garde de l'envoi reste celle du journal.
//!
//! US66 · Tant qu'il est montré, le récapitulatif relit la tête de la PR au retour du focus de
//! la fenêtre et sur « Relire la tête », jamais sur minuteur ([`SessionPanelView::squash_check_head`]).
//! La ligne fixe, hors du corps défilant, dit l'état par priorité : expiré, périmé, non vérifié,
//! vérifié. Périmé désactive la confirmation et propose un nouveau récapitulatif, qui relit
//! d'abord la PR liée.
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::{MouseButton, anchored, deferred, point};

use super::*;

#[derive(Default)]
pub(in crate::session_panel) struct SquashDialog {
    pending: Option<Staged>,
    focus: Option<FocusHandle>,
    previous: Option<FocusHandle>,
    /// Le focus des gestes de relecture : « Relire la tête » et « Relire un nouveau
    /// récapitulatif » se remplacent à la même place. Sans lui, le bouton activé au clavier
    /// disparaîtrait avec le focus, et Tab sortirait du dialogue.
    pub(super) recheck: Option<FocusHandle>,
    /// La confirmation était refusée (expirée, périmée) à la dernière image.
    blocked: bool,
    shown: Option<Frame>,
    /// Le réveil à l'échéance du récapitulatif montré, et cette échéance ; le lâcher l'annule.
    expiry: Option<(i64, Task<()>)>,
    /// US66 · L'écoute du retour du focus de la fenêtre, tenue tant que le récapitulatif est
    /// montré ; la lâcher l'arrête.
    activation: Option<Subscription>,
    /// Les tests ouvrent la fusion sur le harness simulé ([`super::enabled`]).
    #[cfg(test)]
    pub(super) forced: bool,
    /// Le transport des cartes créées par les tests ; sans lui, elles liraient GitHub.
    #[cfg(test)]
    pub(super) forge: Option<Arc<dyn SquashForge>>,
    /// Décalage de l'heure murale lue par le dialogue : le temps qui passe, veille comprise.
    #[cfg(test)]
    pub(super) skew_ms: i64,
}

/// Un récapitulatif à montrer : rang, instant, consentement, heure de lecture, échéance, base
/// figée par GitHub.
struct Staged {
    index: usize,
    frame: Frame,
    consent: SquashConsent,
    read_at_ms: i64,
    expires_at_ms: i64,
    atomic_base: bool,
}

impl SquashDialog {
    pub(in crate::session_panel) fn clear(&mut self) {
        self.pending = None;
    }

    pub(in crate::session_panel) fn shown(&self) -> bool {
        self.shown.is_some()
    }

    pub(in crate::session_panel) fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.shown() && self.focus.as_ref().is_some_and(|f| f.contains_focused(window, cx))
    }

    pub(super) fn stage(&mut self, index: usize, frame: Frame, consent: SquashConsent, read_at_ms: i64, expires_at_ms: i64, atomic_base: bool) {
        if self.pending.is_none() {
            self.pending = Some(Staged { index, frame, consent, read_at_ms, expires_at_ms, atomic_base });
        }
    }

    /// La carte est retirée sans nouveau rendu du dialogue.
    pub(in crate::session_panel) fn release(&mut self) {
        *self = Self::default();
    }

    /// Le retour du focus de la fenêtre est écouté.
    #[cfg(test)]
    pub(super) fn listening(&self) -> bool {
        self.activation.is_some()
    }

    /// L'heure murale lue pour l'échéance, celle du journal.
    pub(super) fn now_ms(&self) -> i64 {
        let now = inser_agents::now_ms();
        #[cfg(test)]
        let now = now + self.skew_ms;
        now
    }

    /// Un réveil d'échéance est armé.
    #[cfg(test)]
    pub(super) fn armed(&self) -> bool {
        self.expiry.is_some()
    }

    /// Demande un rendu à l'échéance `expires_at_ms`, s'il existe encore une vue. Rien d'autre.
    fn arm(&mut self, expires_at_ms: i64, cx: &mut Context<SessionPanelView>) {
        let wait = Duration::from_millis(u64::try_from(expires_at_ms.saturating_sub(self.now_ms())).unwrap_or(0));
        self.expiry = Some((expires_at_ms, cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })));
    }
}

/// Le motif d'un récapitulatif arrivé à échéance.
pub(super) fn expired_reason() -> &'static str {
    tr(
        "Summary expired · nothing was sent. Review a new summary before confirming.",
        "Récapitulatif expiré · rien n’est parti. Relis un nouveau récapitulatif avant de confirmer.",
    )
}

fn label(index: usize, key: &str, value: String) -> impl IntoElement + Styled {
    div()
        .id(SharedString::from(format!("agents-sp-squash-{index}-{key}")))
        .role(gpui_kit::Role::Label)
        .aria_label(SharedString::from(value.clone()))
        .test_support()
        .min_w_0()
        .child(value)
}

fn revision_row(index: usize, source: bool, branch: &str, hash: &str, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let (key, title) = if source {
        ("source", tr("Source", "Source"))
    } else {
        ("target", tr("Target", "Cible"))
    };
    div().flex().gap(px(12.0)).items_baseline()
        .child(div().w(px(66.0)).flex_none().text_color(t.fg_muted).child(title))
        .child(label(index, key, branch.to_owned()).flex_1().text_color(t.fg))
        .child(label(index, &format!("{key}-sha"), revision(hash).to_string()).flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_muted))
        .into_any_element()
}

impl SessionPanelView {
    pub(in crate::session_panel) fn close_squash_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(frame) = self.squash_dialog.shown.clone() else { return false };
        self.squash_action(&frame, Some(SquashUiAction::Cancel), cx);
        true
    }

    pub(in crate::session_panel) fn squash_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = &mut self.squash_dialog;
        let Some(Staged { index, frame, consent, read_at_ms, expires_at_ms, atomic_base }) = dialog.pending.take() else {
            // Fermé : le réveil et l'écoute du focus sont lâchés.
            dialog.expiry = None;
            dialog.activation = None;
            if dialog.shown() {
                let previous = dialog.previous.take();
                if dialog.holds_focus(window, cx) || window.focused(cx).is_none() {
                    let return_to = previous.filter(|f| f.is_rendered(window)).unwrap_or_else(|| self.focus.clone());
                    window.focus(&return_to, cx);
                }
                dialog.shown = None;
                dialog.blocked = false;
            }
            return None;
        };
        let focus = dialog.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let recheck = dialog.recheck.get_or_insert_with(|| cx.focus_handle()).clone();
        if dialog.shown.as_ref() != Some(&frame) {
            if dialog.shown.is_none() {
                dialog.previous = window.focused(cx);
            }
            dialog.shown = Some(frame.clone());
            window.focus(&focus, cx);
        }
        if dialog.activation.is_none() {
            // US66 : la fenêtre reprend le focus, la tête du récapitulatif montré est relue.
            dialog.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && let Some(frame) = this.squash_dialog.shown.clone() {
                    this.squash_check_head(&frame, HeadGesture::Focus, cx);
                }
            }));
        }
        // La borne de `SquashIntent::expired` et de `Journal::send`, lue sur l'heure de ce rendu.
        let expired = dialog.now_ms() >= expires_at_ms;
        if !expired && dialog.expiry.as_ref().is_none_or(|(at, _)| *at != expires_at_ms) {
            dialog.arm(expires_at_ms, cx);
        }
        // US66 : ce que la relecture de la tête a établi pour ce récapitulatif précis.
        let head = self
            .card
            .as_ref()
            .and_then(|card| card.squash.get(&frame.link.pr.key()))
            .and_then(|entry| entry.head_of(&frame))
            .map(HeadWatch::line);
        let stale = head.as_ref().is_some_and(|h| h.stale);
        let blocked = expired || stale;
        // La confirmation vient d'être refusée : le clavier passe au récapitulatif suivant.
        if std::mem::replace(&mut self.squash_dialog.blocked, blocked) != blocked && blocked {
            let (card, next) = (focus.clone(), recheck.clone());
            window.defer(cx, move |window, cx| {
                if card.contains_focused(window, cx) || window.focused(cx).is_none_or(|f| !f.is_rendered(window)) {
                    window.focus(&next, cx);
                }
            });
        }
        let check = frame.clone();
        let renew = frame.clone();
        let review = frame.clone();
        let cancel = frame.clone();
        let outside = frame.clone();
        let escape = frame.clone();
        let t = *cx.tokens();
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let top = (height * 0.18).clamp(16.0, 164.0);
        let scope = &consent.scope;
        let heading = tr("Review squash", "Vérifier le squash");
        let commit_summary = if consent.commits == 1 {
            tr("1 commit", "1 commit").to_owned()
        } else {
            tr_format!("{} commits become 1", "{} commits deviennent 1", consent.commits)
        };
        let frame_id = |k: &str| SharedString::from(format!("agents-sp-squash-{index}-{k}"));
        let rules = tr_format!(
            "{} · no administrator bypass · source branch kept",
            "{} · aucun contournement administrateur · branche source conservée",
            rules_read_label(&consent.base_ref, no_rules(&consent), read_at_ms, &LocalZone)
        );
        // La révision technique reste consultable au survol, hors du texte lu.
        let revision_tip = SharedString::from(tr_format!(
            "Rules revision {}",
            "Révision des règles {}",
            consent.rules_revision
        ));
        let msg_heading = if consent.message.configurable {
            tr("Commit message", "Message du commit")
        } else {
            tr("Message set by GitHub", "Message fixé par GitHub")
        };
        let account = tr_format!("{} on {}", "{} sur {}", scope.account, scope.pr.host);
        let surface = floating(cx)
            .id(frame_id("dialog"))
            .role(gpui_kit::Role::Dialog)
            .aria_label(heading)
            .a11y_synthetic_children(|b| b.parent_node().set_modal())
            .test_support()
            .key_context("AgentsOverlay")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.squash_action(&escape, Some(SquashUiAction::Cancel), cx);
                }
            }))
            .on_key_down(|_, _, cx| cx.stop_propagation())
            .w(px(560.0_f32.min((width - 32.0).max(0.0))))
            .max_h(px((height - top - 16.0).max(0.0)))
            .flex().flex_col().overflow_hidden().border_1().border_color(t.hairline)
            .rounded(px(inser_ui::metrics::PANEL_RADIUS))
            .text_role(typography::MENU_ITEM, cx).text_color(t.fg)
            .child(div().flex().items_center().flex_none().gap(px(10.0)).h(px(50.0)).px(px(16.0))
                .child(div().flex_none().text_role(typography::DIALOG_TITLE, cx).child(heading))
                .child(icon(Lucide::GitPullRequest, cx))
                .child(label(index, "pr", scope.pr.label()).truncate().text_role(typography::CAPTION, cx).text_color(t.fg_muted)))
            .child(div().id(frame_id("body")).test_support().min_h_0().overflow_y_scroll()
                .border_t_1().border_color(t.hairline).flex().flex_col().gap(px(12.0)).p(px(16.0))
                .child(div().flex_none().flex().flex_col().gap(px(6.0))
                    .child(revision_row(index, true, &consent.head_ref, &consent.head_sha, cx))
                    .child(revision_row(index, false, &consent.base_ref, &consent.base_sha, cx)))
                .child(div().flex_none().flex().flex_col().gap(px(5.0))
                    .child(div().flex().items_baseline().justify_between().gap(px(8.0))
                        .child(div().text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(msg_heading))
                        .child(label(index, "count", commit_summary).text_role(typography::CAPTION, cx).text_color(t.fg_soft)))
                    .child(div().rounded(px(7.0)).bg(t.fills().field).p(px(10.0))
                        .child(label(index, "message-title", consent.message.title.clone()).text_color(t.fg))
                        .when(!consent.message.body.is_empty(), |d| d.child(label(index, "message-body", consent.message.body.clone()).mt(px(6.0)).text_color(t.fg_soft)))))
                .child(div().flex_none().flex().flex_col().gap(px(4.0)).text_role(typography::CAPTION, cx).text_color(t.fg_muted)
                    .child(label(index, "path", if consent.adds_merge { two_commits() } else { path_label(consent.path) }.into()).text_color(t.fg_soft))
                    .child(div()
                        .id(frame_id("rules"))
                        .role(gpui_kit::Role::Label)
                        .aria_label(SharedString::from(rules.clone()))
                        .test_support()
                        .min_w_0()
                        .child(rules)
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(revision_tip.clone(), w, cx)))
                    .children(notice_labels(&consent).into_iter().map(|(key, text, warning)| label(index, key, text).text_color(if warning { t.diag_warning } else { t.fg_soft })))
                    .when(!atomic_base, |d| d.child(label(index, "base-warning", tr(
                        "GitHub locks the head. The target can advance after the last check.",
                        "GitHub verrouille la tête. La cible peut avancer après la dernière vérification.",
                    ).into()).text_color(t.diag_warning)))))
            // La zone fixe, jamais rognée : le corps défilant lui cède sa hauteur. À l'expiration
            // seulement, le motif et la relecture ont leur ligne au-dessus de la rangée des
            // boutons, qui garde sa composition (compte, abandon, confirmation désactivée).
            .child(div().flex_none().flex().flex_col().gap(px(8.0)).border_t_1().border_color(t.hairline).px(px(16.0)).py(px(12.0))
                .when(expired, |d| d.child(div().flex().items_center().gap(px(12.0))
                    .child(div()
                        .id(frame_id("expired"))
                        .role(gpui_kit::Role::Status)
                        .aria_label(SharedString::from(expired_reason()))
                        .test_support()
                        .flex_1().min_w_0().text_role(typography::CAPTION, cx).text_color(t.diag_warning)
                        .child(expired_reason()))
                    .child(gpui_kit::base::Button::new(frame_id("review"))
                        .track_focus(&recheck)
                        .accessibility_label(review_again())
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                        .flex_none().flex().items_center().h(px(30.0)).px(px(10.0)).rounded(px(6.0))
                        .text_role(typography::MENU_ITEM, cx).text_color(t.fg).cursor_pointer().hover(move |d| d.bg(t.chrome_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.squash_action(&review, Some(SquashUiAction::Review), cx)))
                        .child(review_again()))))
                // US66 : hors expiration, l'état de la tête et son geste, sur la même ligne fixe.
                .when_some(head.filter(|_| !expired), |d, head| {
                    let tone = if head.stale || head.unverified { t.diag_warning } else { t.fg_muted };
                    // Périmé : un nouveau récapitulatif, qui relit le lien ; sinon relire la tête.
                    let stale = head.stale;
                    let (id, name) = if stale {
                        ("head-review", review_again())
                    } else {
                        ("check-head", check_head_label())
                    };
                    d.child(div().flex().items_center().gap(px(12.0))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).text_role(typography::CAPTION, cx)
                            .child(div()
                                .id(frame_id("head"))
                                .role(gpui_kit::Role::Status)
                                .aria_label(SharedString::from(head.status.clone()))
                                .test_support()
                                .min_w_0().text_color(tone)
                                .child(head.status))
                            .when_some(head.notice, |d, notice| d.child(div()
                                .id(frame_id("head-wait"))
                                .role(gpui_kit::Role::Status)
                                .aria_label(SharedString::from(notice.clone()))
                                .test_support()
                                .min_w_0().text_color(t.fg_muted)
                                .child(notice))))
                        .child(gpui_kit::base::Button::new(frame_id(id))
                            .track_focus(&recheck)
                            .accessibility_label(name)
                            .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                            .flex_none().flex().items_center().h(px(30.0)).px(px(10.0)).rounded(px(6.0))
                            .text_role(typography::MENU_ITEM, cx).text_color(t.fg).cursor_pointer().hover(move |d| d.bg(t.chrome_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if stale {
                                    this.squash_action(&renew, Some(SquashUiAction::Review), cx);
                                } else {
                                    this.squash_check_head(&check, HeadGesture::Button, cx);
                                }
                            }))
                            .child(name)))
                })
                .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                    .child(label(index, "account", account).flex_1().text_role(typography::CAPTION, cx).text_color(t.fg_muted))
                    .child(gpui_kit::base::Button::new(frame_id("cancel"))
                        .accessibility_label(tr("Cancel · nothing is sent", "Abandonner · rien n’est envoyé"))
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.fg_soft)]))
                        .flex().items_center().h(px(30.0)).px(px(10.0)).rounded(px(6.0))
                        .text_role(typography::MENU_ITEM, cx).text_color(t.fg_soft).cursor_pointer().hover(move |d| d.bg(t.chrome_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.squash_action(&cancel, Some(SquashUiAction::Cancel), cx)))
                        .child(tr("Cancel", "Annuler")))
                    .child(gpui_kit::base::Button::new(frame_id("confirm"))
                        .accessibility_label(tr("Confirm squash on GitHub", "Confirmer le squash sur GitHub"))
                        .disabled(blocked)
                        .focus_visible(move |d| d.shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, t.raised)))
                        .flex().items_center().gap(px(6.0)).h(px(30.0)).px(px(12.0)).rounded(px(6.0))
                        .text_role(typography::BUTTON_PRIMARY, cx).bg(t.fg).text_color(t.raised)
                        .when(!blocked, |d| d.cursor_pointer().hover(|d| d.opacity(0.88)))
                        .when(blocked, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| this.squash_action(&frame, Some(SquashUiAction::Confirm), cx)))
                        .child(Icon::new(Lucide::GitMerge).with_size(px(14.0)))
                        .child(tr("Squash on GitHub", "Squash sur GitHub")))))
            .focus_trap("agents-sp-squash-focus", &focus);
        Some(deferred(anchored().position(point(px(0.0), px(0.0))).child(
            div().id(frame_id("backdrop")).occlude().w(viewport.width).h(viewport.height)
                .flex().items_start().justify_center().pt(px(top)).bg(t.thread.opacity(0.35))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.squash_action(&outside, Some(SquashUiAction::Cancel), cx);
                }))
                .child(surface),
        )).with_priority(2).into_any_element())
    }
}
