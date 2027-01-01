//! « Mise à jour prête » : la confirmation du bouton bleu du pied, sur le parcours de Grok Bot
//! 1.17.0. Un titre, une phrase, « Pas maintenant » et « Mettre à jour » (déjà choisi, sauf
//! si un agent travaille) ; puis « Redémarrage… » jusqu'à la fermeture d'Inser. Un refus s'affiche ici, et le même
//! bouton réessaie. En plus de Grok Bot : les agents que le redémarrage arrête, et les nouveautés.

use gpui_kit::base::{FocusTrapElement as _, TestSupportExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::app_update::{AppUpdateModel, Phase};
use inser_agents::harness::update::running_sentence;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{dialog_surface, dialog_title, focus_ring_bordered};
use inser_ui::typography::{self, Typography as _};

use crate::dialogs::Dialogs;

const WIDTH: f32 = 380.0;
/// La page publique d'une version : ses nouveautés.
const RELEASES: &str = "https://github.com/makescape/inser-native/releases/tag/v";

/// Où en est la fenêtre, lu du modèle.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Ready,
    Restarting,
    Refused(String),
}

/// « Mettre à jour », selon l'étape.
fn confirm_label(step: &Step) -> &'static str {
    match step {
        Step::Ready => tr("Update", "Mettre à jour"),
        Step::Restarting => tr("Restarting…", "Redémarrage…"),
        Step::Refused(_) => tr("Retry", "Réessayer"),
    }
}

fn sentence(version: &str) -> String {
    tr_format!(
        "Restart to finish installing Inser {version}. Your sessions and work will be right where you left them.",
        "Redémarre pour finir d'installer Inser {version}. Tes sessions et ton travail seront là où tu les as laissés."
    )
}

pub struct UpdateDialog {
    model: Entity<AppUpdateModel>,
    store: Entity<AgentsStore>,
    /// Le redémarrage est parti d'ici : la fenêtre se ferme quand il s'arrête sans refus.
    started: bool,
    keys: ModalFocus,
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
    _observe: [Subscription; 2],
}

impl UpdateDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (model, store) = (AppUpdateModel::global(cx), AgentsStore::global(cx));
        let observe = [cx.observe(&model, |this, _, cx| this.follow(cx)), cx.observe(&store, |_, _, cx| cx.notify())];
        let keys = ModalFocus::new(window, cx);
        let cancel_focus = keys.close().clone();
        let confirm_focus = cx.focus_handle().tab_stop(true);
        // Un agent travaille : une Entrée de trop ne doit pas l'arrêter.
        window.focus(if store.read(cx).running_turns() > 0 { &cancel_focus } else { &confirm_focus }, cx);
        Self { model, store, started: false, keys, cancel_focus, confirm_focus, _observe: observe }
    }

    fn step(&self, cx: &gpui_kit::App) -> Step {
        match &self.model.read(cx).screen {
            None => Step::Ready,
            Some(screen) => screen.error.clone().map_or(Step::Restarting, Step::Refused),
        }
    }

    /// La version peut avoir été retirée ou remplacée pendant que la fenêtre est ouverte.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let over = m.screen.is_none() && (self.started || m.status.phase != Phase::Ready);
        if over {
            Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        match self.step(cx) {
            Step::Restarting => return,
            Step::Refused(_) => AppUpdateModel::close(cx),
            Step::Ready => {}
        }
        Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.step(cx) != Step::Restarting {
            self.started = true;
            AppUpdateModel::start(cx);
            cx.notify();
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "tab" {
            return;
        }
        cx.stop_propagation();
        match e.keystroke.key.as_str() {
            "escape" => self.cancel(cx),
            "enter" | "space" if self.cancel_focus.is_focused(window) => self.cancel(cx),
            "enter" | "space" if self.confirm_focus.is_focused(window) => self.confirm(cx),
            _ => {}
        }
    }
}

impl Render for UpdateDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let step = self.step(cx);
        let busy = step == Step::Restarting;
        let version = self.model.read(cx).status.release.as_ref().map(|r| r.version.clone()).unwrap_or_default();
        let running = running_sentence(self.store.read(cx).running_turns());
        let (title, text) = (tr("Update ready", "Mise à jour prête"), sentence(&version));
        let button = |id: &'static str, label: &'static str, focus: &FocusHandle| {
            div()
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .track_focus(focus)
                .h(px(32.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                .text_role(typography::BUTTON, cx)
                .when(busy, |d| d.opacity(0.6))
                .when(!busy, |d| d.cursor_pointer())
                .child(label)
        };
        crate::view::beside_nav(div(), WIDTH, window, cx)
            .id("app-update-dialog")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.cancel(cx)))
            .child(
                dialog_surface(cx)
                    .id("app-update-card")
                    .role(Role::AlertDialog)
                    .aria_label(title)
                    .track_focus(self.keys.card())
                    .test_support()
                    .w(px(WIDTH))
                    .max_w_full()
                    .mx(px(16.0))
                    .p(px(20.0))
                    .gap(px(8.0))
                    .text_role(typography::BODY, cx)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(Self::on_key))
                    .child(dialog_title(title, cx).id("app-update-dialog-title").role(Role::Heading).aria_label(title))
                    .child(div().id("app-update-dialog-text").role(Role::Label).aria_label(text.clone()).text_color(t.fg_muted).child(text))
                    .when_some(running.filter(|_| !busy), |d, running| {
                        d.child(div().id("app-update-dialog-running").role(Role::Label).aria_label(running.clone()).text_color(t.fg).child(running))
                    })
                    .when_some(if let Step::Refused(why) = &step { Some(why.clone()) } else { None }, |d, why| {
                        d.child(
                            div().id("app-update-dialog-error").test_support().role(Role::Label).aria_label(why.clone()).text_color(t.diag_error).child(why),
                        )
                    })
                    .child(
                        div()
                            .mt(px(12.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .when(!version.is_empty(), |d| {
                                let url = format!("{RELEASES}{version}");
                                d.child(
                                    div()
                                        .id("app-update-dialog-news")
                                        .role(Role::Link)
                                        .aria_label(tr("What’s new", "Nouveautés"))
                                        .mr_auto()
                                        .text_role(typography::DESCRIPTION, cx)
                                        .text_color(t.fg_muted)
                                        .cursor_pointer()
                                        .hover(move |d| d.text_color(t.fg).underline())
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                        .child(tr("What’s new", "Nouveautés")),
                                )
                            })
                            .child(
                                button("app-update-dialog-cancel", tr("Not now", "Pas maintenant"), &self.cancel_focus)
                                    .border_color(gpui_kit::transparent_black())
                                    .bg(t.veil(0.08))
                                    .text_color(t.fg)
                                    .when(!busy, |d| {
                                        d.hover(move |s| s.bg(t.veil(0.14))).on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                    }),
                            )
                            .child(
                                button("app-update-dialog-confirm", confirm_label(&step), &self.confirm_focus)
                                    .border_color(t.fg)
                                    .bg(t.fg)
                                    .text_color(t.panel)
                                    .when(!busy, |d| d.hover(|s| s.opacity(0.9)).on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))),
                            ),
                    )
                    .focus_trap("app-update-card", self.keys.card()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_bouton_dit_ou_en_est_le_redemarrage() {
        assert_eq!(confirm_label(&Step::Ready), "Update");
        assert_eq!(confirm_label(&Step::Restarting), "Restarting…");
        assert_eq!(confirm_label(&Step::Refused("x".into())), "Retry");
        assert!(sentence("0.1.7").starts_with("Restart to finish installing Inser 0.1.7."));
    }
}
