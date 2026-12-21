use super::*;
use inser_core::harness::recovery::{Decision, Offer};
use inser_ui::core::CoreHandle;

impl HarnessDiagnostic {
    pub(super) fn profile(&mut self, offer: Offer, error: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let working = self.model.read(cx).retrying;
        let deferred = !working && self.deferred.as_ref() == Some(&offer);
        let title = if working {
            tr("Verifying the profile…", "Vérification du profil…")
        } else if deferred {
            tr("Recovery postponed", "Reprise reportée")
        } else {
            tr("Keep your termorcharness sessions", "Retrouve tes sessions termorcharness")
        };
        let row = |id, text: String| {
            div()
                .id(id)
                .role(gpui_kit::Role::Label)
                .aria_label(text.clone())
                .min_w_0()
                .text_role(typography::DESCRIPTION, cx)
                .text_color(t.fg_muted)
                .child(text)
        };
        let mut panel = div()
            .id("harness-profile")
            .w_full().max_w(px(500.0)).flex().flex_col().gap(px(10.0))
            .child(div().id("profile-title").role(gpui_kit::Role::Heading).aria_label(title)
                .text_role(typography::EMPTY_TITLE, cx).text_color(t.fg).child(title))
            .child(row("profile-source", tr_format!("Original · {}", "Original · {}", offer.source.display())))
            .child(row("profile-destination", tr_format!("Kernel copy · {}", "Copie du Kernel · {}", offer.destination.display())));
        let mut buttons = div().flex().flex_wrap().gap(px(8.0));
        if working {
            buttons = buttons.child(outline("profile-cancel", tr("Cancel", "Annuler"), false, cx)
                .on_click(|_, _, cx| {
                    if let Some(core) = cx.try_global::<CoreHandle>() {
                        core.0.harness.cancel_recovery();
                    }
                }));
        } else if deferred {
            panel = panel.child(row("profile-unchanged", tr(
                "Nothing was copied. You can reopen this choice or use the original with its former package.",
                "Rien n'a été copié. Tu peux reprendre plus tard ou ouvrir l'original avec son ancien paquet.",
            ).into()));
            buttons = buttons
                .child(outline("profile-again", tr("Choose a profile", "Choisir un profil"), false, cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.deferred = None;
                        cx.notify();
                    })))
                .child(outline("profile-install", install_action(), false, cx)
                    .on_click(|_, _, cx| install_package_from_dialog(cx)));
        } else {
            panel = panel.child(row("profile-help", tr(
                "Close termorcharness first. The Kernel will verify a private copy before opening it. The original stays untouched. New turns stay with the Kernel, even if you switch back. Starting separately leaves the profiles independent and prevents a later merge.",
                "Ferme d'abord termorcharness. Le Kernel vérifiera une copie privée avant de l'ouvrir. L'original reste intact. Les nouveaux tours restent dans le Kernel, même en cas de retour. Un démarrage séparé crée un profil indépendant sans fusion ultérieure.",
            ).into()));
            if let Some(error) = error {
                panel = panel.child(div().id("profile-error").role(gpui_kit::Role::Label).aria_label(error.clone())
                    .text_role(typography::BODY, cx).text_color(t.diag_error).child(error));
            }
            for (id, label, choice) in [
                ("profile-copy", tr("Recover a copy", "Reprendre une copie"), Decision::Copy),
                ("profile-separate", tr("Start separately", "Démarrer séparément"), Decision::Separate),
            ] {
                let seen = offer.clone();
                buttons = buttons.child(outline(id, label, false, cx).on_click(move |_, _, cx| {
                    if !HarnessDiagnosticModel::global(cx).read(cx).retrying
                        && let Some(core) = cx.try_global::<CoreHandle>()
                        && core.0.harness.choose_recovery(&seen, choice)
                    {
                        HarnessDiagnosticModel::retry(cx);
                    }
                }));
            }
            buttons = buttons.child(outline("profile-later", tr("Later", "Plus tard"), false, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.deferred = Some(offer.clone());
                    cx.notify();
                })));
        }
        panel.child(buttons).into_any_element()
    }
}
