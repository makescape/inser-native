//! Diagnostic du harness (`HarnessDiagnostic.tsx`, AC-1.5) : à la place du board vide, du fil à
//! venir et de la page des agents quand le lien est perdu. Les étapes viennent de
//! `harness_diagnose` (paquet, daemon, lus sans rien relancer), puis l'abonnement ; « Réessayer »
//! repart du premier essai. L'état (échec, diagnostic lu, nouvel essai, réinstallation) est le
//! modèle partagé `HarnessDiagnosticModel` : une seule lecture pour tous les écrans.

use std::time::Duration;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use inser_agents::diagnostic::{diagnostic_steps, failed_excerpt};
use inser_agents::harness::DiagnosticStatus;
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{focusable, focusable_ring, keyed_focus};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{FocusRing, Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};


/// Phrase sous le titre : deux essais ratés, ou un arrêt après abonnement.
pub fn lost_sentence(attempts: Option<u32>) -> String {
    let head = if attempts.is_some_and(|a| a > 0) { tr("Two attempts failed.", "Deux essais ont échoué.") } else { tr("The harness stopped.", "Le harness s'est arrêté.") };
    tr_format!("{head} Reconnect and check the thread before resending.", "{head} Reconnecte-toi et vérifie le fil avant de renvoyer un message.")
}

/// Le diagnostic (vue) : lit le modèle partagé.
pub struct HarnessDiagnostic {
    model: Entity<HarnessDiagnosticModel>,
    excerpt: ScrollHandle,
    /// Le dernier `read_tick` vu : un nouveau diagnostic redescend l'extrait tout en bas.
    seen_tick: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

impl HarnessDiagnostic {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = HarnessDiagnosticModel::global(cx);
        let store = AgentsStore::global(cx);
        let subscriptions = vec![cx.observe(&model, |_, _, cx| cx.notify()), cx.observe(&store, |_, _, cx| cx.notify())];
        Self { model, excerpt: ScrollHandle::new(), seen_tick: None, _subscriptions: subscriptions }
    }
}

fn step_icon(status: DiagnosticStatus, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let (icon, color) = match status {
        DiagnosticStatus::Ok => (Lucide::Check, t.git_added),
        DiagnosticStatus::Failed => (Lucide::X, t.diag_error),
        DiagnosticStatus::Skipped => (Lucide::Minus, t.fg_faint),
    };
    Icon::new(icon).with_size(px(14.0)).text_color(color).flex_none().into_any_element()
}

/// Plusieurs contenus empilés, un seul visible : la place est celle du plus large (`Swap`).
fn swap(items: Vec<AnyElement>, shown: usize) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .children(items.into_iter().enumerate().map(|(i, item)| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .when(i != shown, |d| d.h(px(0.0)).overflow_hidden().invisible())
                .child(item)
        }))
        .into_any_element()
}

impl Render for HarnessDiagnostic {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        if let Some(missing) = inser_agents_ui::widgets::no_harness::missing(cx) {
            // Dans une page de réglages : une ligne comme les autres, ses actions à droite.
            use inser_agents_ui::widgets::no_harness::{install_action, open_install, run_primary};
            use inser_agents_ui::widgets::settings_ui::{Button, Tone, group, row};
            let retrying = HarnessDiagnosticModel::global(cx).read(cx).retrying;
            return group(
                [row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(t.fg).child(missing.title()))
                            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(missing.sentence())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("no-harness-primary")
                                    .tone(Tone::Raised)
                                    .disabled(retrying)
                                    .label(if retrying { tr("Retrying…", "Nouvel essai…") } else { missing.action() })
                                    .on_click(move |_, _, cx| run_primary(missing, cx)),
                            )
                            .child(
                                Button::new("no-harness-install")
                                    .child(Icon::new(Lucide::PackagePlus).with_size(px(12.0)))
                                    .name(install_action())
                                    .child(install_action())
                                    .on_click(|_, _, cx| open_install(cx)),
                            ),
                    )
                    .into_any_element()],
                cx,
            )
            .into_any_element();
        }
        let m = self.model.read(cx);
        let (retrying, reinstalling, read_tick) = (m.retrying, m.reinstalling, m.read_tick);
        let diagnosis = m.diagnosis.clone();
        let (why, attempts) = m.lost.clone().unwrap_or_default();
        let steps = diagnostic_steps(diagnosis.as_ref(), &why);
        let technical = failed_excerpt(&steps).cloned();
        let package_failed =
            diagnosis.as_ref().is_some_and(|d| d.steps.iter().any(|s| s.id == "package" && s.status == DiagnosticStatus::Failed));
        let local = diagnosis.as_ref().is_some_and(|d| d.local);
        let can_reinstall = package_failed && !local && AgentsStore::is_real_harness(cx);
        let busy = retrying || reinstalling;
        let log_path = diagnosis.as_ref().and_then(|d| d.log_path.clone());

        // L'erreur est à la fin de l'extrait (fin du journal) : chaque diagnostic lu le redescend tout en bas.
        if self.seen_tick != Some(read_tick) {
            self.seen_tick = Some(read_tick);
            let handle = self.excerpt.clone();
            window.on_next_frame(move |_, _| handle.scroll_to_bottom());
        }

        let icon = |i: Lucide| Icon::new(i).with_size(px(14.0)).into_any_element();
        let spinner = inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(px(14.0)), Duration::from_millis(1000)).into_any_element();
        // Des boutons : arrêt de Tab, Entrée / Espace (clic clavier), anneau au clavier.
        let f_retry = keyed_focus(&ElementId::from("diag-retry"), window, cx);
        let f_reinstall = keyed_focus(&ElementId::from("diag-reinstall"), window, cx);
        let f_copy = keyed_focus(&ElementId::from("diag-copy"), window, cx);
        let outline = |id: &'static str, focus: &FocusHandle, enabled: bool| {
            // Sous son filet : l'anneau bordé (libellé à 7 px du bord, 32 px et interligne 18).
            focusable_ring(div().id(id), focus, enabled, FocusRing::Bordered, cx)
                .role(gpui_kit::Role::Button)
                .flex()
                .h(px(32.0))
                .items_center()
                .rounded(px(8.0))
                .border_1()
                .border_color(t.hairline)
                .px(px(12.0))
                .text_role(typography::BUTTON, cx)
                .text_color(t.fg)
        };

        div()
            .w_full()
            .text_left()
            .child(
                div()
                    .id("diag-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("The harness isn’t responding", "Le harness ne répond pas"))
                    .text_role(typography::EMPTY_TITLE, cx)
                    .text_color(t.fg)
                    .child(tr("The harness isn’t responding", "Le harness ne répond pas")),
            )
            .child(
                div()
                    .id("diag-lost")
                    .role(gpui_kit::Role::Label)
                    .aria_label(lost_sentence(attempts))
                    .mt(px(6.0))
                    .text_role(typography::BODY, cx)
                    .text_color(t.fg_muted)
                    .child(lost_sentence(attempts)),
            )
            .child(div().mt(px(16.0)).flex().flex_col().gap(px(8.0)).children(steps.iter().map(|step| {
                div()
                    .flex()
                    .min_w_0()
                    .items_start()
                    .gap(px(8.0))
                    .text_role(typography::LABEL, cx)
                    .child(div().mt(px(2.0)).flex().flex_none().child(step_icon(step.status, cx)))
                    .child(div().flex_none().text_color(t.fg_soft).child(step.label.clone()))
                    .when_some(step.detail.clone().filter(|d| !d.is_empty()), |d, detail| {
                        // Un détail long passe à la ligne, aligné à droite : jamais coupé.
                        d.child(div().ml_auto().min_w_0().pl(px(12.0)).text_right().text_color(t.fg_muted).child(detail))
                    })
            })))
            .when_some(technical.and_then(|s| s.excerpt), |d, excerpt| {
                d.child(
                    div()
                        .id("diag-excerpt")
                        .mt(px(12.0))
                        .max_h(px(160.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.excerpt)
                        .rounded(px(6.0))
                        .bg(t.fills().field)
                        .px(px(10.0))
                        .py(px(8.0))
                        .text_role(typography::CODE_BLOCK, cx)
                        .text_color(t.fg_soft)
                        // Sélectionnable, comme le `<pre>` d'origine.
                        .child(inser_ui::text::selectable_text("diag-excerpt-text", &excerpt)),
                )
            })
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        focusable(div().id("diag-retry"), &f_retry, !busy, cx)
                            .role(gpui_kit::Role::Button)
                            .aria_label(if retrying && !reinstalling { tr("Retrying…", "Nouvel essai…") } else { tr("Retry", "Réessayer") })
                            .flex()
                            .h(px(32.0))
                            .items_center()
                            .rounded(px(8.0))
                            .bg(t.raised)
                            .px(px(12.0))
                            .text_role(typography::BUTTON, cx)
                            .text_color(t.fg)
                            .when(!busy, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(|_, _, cx| HarnessDiagnosticModel::retry(cx))
                            })
                            // Les deux libellés occupent la même place : le bouton ne change pas de largeur.
                            .child(swap(
                                vec![
                                    div().flex().items_center().gap(px(6.0)).child(icon(Lucide::RotateCw)).child(tr("Retry", "Réessayer")).into_any_element(),
                                    div().flex().items_center().gap(px(6.0)).child(spinner).child(tr("Retrying…", "Nouvel essai…")).into_any_element(),
                                ],
                                usize::from(retrying && !reinstalling),
                            )),
                    )
                    .when(can_reinstall, |d| {
                        d.child(
                            outline("diag-reinstall", &f_reinstall, !busy)
                                .aria_label(if reinstalling { tr("Reinstalling…", "Réinstallation…") } else { tr("Reinstall package", "Réinstaller le paquet") })
                                .when(busy, |d| d.text_color(t.fg_faint))
                                .when(!busy, |d| {
                                    d.cursor_pointer()
                                        .hover(move |s| s.bg(t.chrome_hover))
                                        .on_click(|_, _, cx| HarnessDiagnosticModel::reinstall(cx))
                                })
                                .child(swap(
                                    vec![
                                        div().child(tr("Reinstall package", "Réinstaller le paquet")).into_any_element(),
                                        div().child(tr("Reinstalling…", "Réinstallation…")).into_any_element(),
                                    ],
                                    usize::from(reinstalling),
                                )),
                        )
                    })
                    .child(outline("diag-copy", &f_copy, true).aria_label(tr("Copy diagnostics…", "Copier le diagnostic…")).cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).child(tr("Copy diagnostics…", "Copier le diagnostic…")).on_click(
                        move |_, window, cx| inser_agents_ui::widgets::no_harness::preview_diagnostics(&steps, window, cx),
                    )),
            )
            .when_some(log_path, |d, path| {
                let (name, tip) = inser_ui::primitives::log_link(&path);
                d.child(
                    div()
                        .id("diag-log")
                        .role(gpui_kit::Role::Link)
                        .aria_label(tr_format!("Daemon log: {name}", "Log du daemon : {name}"))
                        .mt(px(12.0))
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_faint)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(t.fg_muted))
                        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                        .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&path)))
                        .child(tr("Daemon log:\u{a0}", "Log du daemon :\u{a0}"))
                        .child(div().min_w_0().truncate().font_family(FONT_MONO).underline().child(name)),
                )
            })
            .into_any_element()
    }
}

/// Le diagnostic au centre d'un panneau (board vide, fil à venir : `HarnessDiagnosticPanel`).
pub struct HarnessDiagnosticPanel {
    inner: Entity<HarnessDiagnostic>,
}

impl HarnessDiagnosticPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { inner: cx.new(|cx| HarnessDiagnostic::new(window, cx)) }
    }
}

impl Render for HarnessDiagnosticPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens();
        div()
            .id("harness-diagnostic-panel")
            .flex()
            .min_w_0()
            .flex_1()
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .p(px(24.0))
            .child(div().w_full().max_w(px(420.0)).child(self.inner.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_de_perte() {
        assert!(lost_sentence(Some(2)).starts_with("Two attempts failed."));
        assert!(lost_sentence(None).starts_with("The harness stopped."));
        assert!(lost_sentence(None).ends_with("check the thread before resending."));
    }
}
