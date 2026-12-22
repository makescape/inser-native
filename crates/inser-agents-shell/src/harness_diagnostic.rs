//! Diagnostic du harness (`HarnessDiagnostic.tsx`, AC-1.5) : à la place du board vide, du fil à
//! venir et de la page des agents quand le lien est perdu. Les étapes viennent de
//! `harness_diagnose` (paquet, daemon, lus sans rien relancer), puis l'abonnement ; « Réessayer »
//! repart du premier essai.

mod profile;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::diagnostic::{diagnostic_steps, failed_excerpt};
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;
use inser_agents::harness::source::{HarnessSourceModel, other_source, trouble_line};
use inser_agents::harness::{DiagnosticStatus, DiagnosticStep, HarnessDiagnosis};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{Tone, ToastOptions, toast};
use inser_agents_ui::widgets::no_harness::install_action;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// L'écran de diagnostic doit-il être montré (modèle partagé, voir
/// [`inser_agents::harness::diagnostic`]).
pub fn show_diagnostic(cx: &mut App) -> bool {
    HarnessDiagnosticModel::shown(cx)
}

/// La phrase sous le titre : deux essais ont échoué, ou le daemon s'est arrêté après l'abonnement.
pub fn lost_sentence(attempts: Option<u32>) -> String {
    let first = if attempts.is_some_and(|a| a > 0) { tr("Both attempts failed.", "Deux essais ont échoué.") } else { tr("The harness stopped.", "Le harness s'est arrêté.") };
    tr_format!("{first} Reconnect and check the thread before resending.", "{first} Reconnecte-toi et vérifie le fil avant de renvoyer un message.")
}

/// Le paquet est en échec et se réinstalle (hors paquet local, daemon réel seulement).
pub fn can_reinstall(diagnosis: Option<&HarnessDiagnosis>, real: bool) -> bool {
    let Some(d) = diagnosis else { return false };
    real && !d.local && d.steps.iter().any(|s| s.id == "package" && s.status == DiagnosticStatus::Failed)
}

/// Le diagnostic au centre d'un panneau (board vide, fil à venir).
pub fn diagnostic_panel(view: &Entity<HarnessDiagnostic>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .id("harness-diagnostic-panel")
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .justify_center()
        .overflow_y_scroll()
        .rounded(px(10.0))
        .border_1()
        .border_color(t.hairline)
        .bg(t.panel)
        .p(px(24.0))
        .child(view.clone())
        .into_any_element()
}

/// La vue du diagnostic ; l'état (lecture, essais) est celui du modèle partagé.
pub struct HarnessDiagnostic {
    model: Entity<HarnessDiagnosticModel>,
    excerpt: ScrollHandle,
    /// Le dernier diagnostic lu dont l'extrait a été descendu.
    scrolled_tick: u64,
    _observe: [Subscription; 2],
    deferred: Option<inser_core::harness::recovery::Offer>,
}

impl HarnessDiagnostic {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = HarnessDiagnosticModel::global(cx);
        let source = HarnessSourceModel::global(cx);
        let observe = [cx.observe(&model, |_, _, cx| cx.notify()), cx.observe(&source, |_, _, cx| cx.notify())];
        Self { model, excerpt: ScrollHandle::new(), scrolled_tick: 0, _observe: observe, deferred: None }
    }
}

fn step_icon(status: DiagnosticStatus, cx: &App) -> impl IntoElement {
    let t = cx.tokens();
    let (icon, color) = match status {
        DiagnosticStatus::Ok => (Lucide::Check, t.git_added),
        DiagnosticStatus::Failed => (Lucide::X, t.diag_error),
        DiagnosticStatus::Skipped => (Lucide::Minus, t.fg_faint),
    };
    div().mt(px(2.0)).flex_none().text_color(color).child(Icon::new(icon).with_size(px(14.0)))
}

fn step_row(index: usize, step: &DiagnosticStep, cx: &App) -> impl IntoElement {
    let t = cx.tokens();
    // L'état n'est montré que par une icône : le nom le dit en toutes lettres, avec le détail.
    let state = match step.status {
        DiagnosticStatus::Ok => "ok",
        DiagnosticStatus::Failed => tr("failed", "échec"),
        DiagnosticStatus::Skipped => tr("skipped", "sauté"),
    };
    let detail = step.detail.as_deref().filter(|d| !d.is_empty()).map(|d| format!(" ({d})")).unwrap_or_default();
    div()
        .id(("harness-diagnostic-step", index))
        .role(gpui_kit::Role::Label)
        .aria_label(tr_format!("{} · {state}{detail}", "{} : {state}{detail}", step.label))
        .flex()
        .min_w_0()
        .items_start()
        .gap(px(8.0))
        .text_size(typography::scaled(typography::size::CONTROL, cx))
        .line_height(typography::scaled(typography::leading::ROW_PX, cx))
        .child(step_icon(step.status, cx))
        .child(div().flex_none().text_color(t.fg_soft).child(step.label.clone()))
        // Un détail long passe à la ligne, aligné à droite : jamais coupé.
        .when_some(step.detail.clone(), |d, detail| {
            d.child(div().ml_auto().min_w_0().pl(px(12.0)).text_right().text_color(t.fg_muted).child(detail))
        })
}

/// Bouton cerclé `hairline` de 32 px.
fn outline(id: &'static str, label: impl Into<SharedString>, disabled: bool, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .h(px(32.0))
        .flex()
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(t.hairline)
        .px(px(12.0))
        .text_role(typography::BUTTON, cx)
        .text_color(if disabled { t.fg_faint } else { t.fg })
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)))
        .child(label)
}

impl Render for HarnessDiagnostic {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        if let Some((offer, error)) = inser_agents::harness::diagnostic::recovery_offer(cx) {
            return self.profile(offer, error, cx);
        }
        self.deferred = None;
        if let Some(missing) = inser_agents_ui::widgets::no_harness::missing(cx) {
            let install = |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| install_package_from_dialog(cx);
            return div()
                .id("harness-diagnostic")
                .w_full()
                .max_w(px(420.0))
                .child(inser_agents_ui::widgets::no_harness::no_harness(missing, install, cx))
                .into_any_element();
        }
        let m = self.model.read(cx);
        let (retrying, reinstalling, tick) = (m.retrying, m.reinstalling, m.read_tick);
        let diagnosis = m.diagnosis.clone();
        let (why, attempts) = m.lost.clone().unwrap_or_default();
        // L'erreur est à la fin de l'extrait (fin du journal) : il s'ouvre défilé tout en bas.
        if tick != self.scrolled_tick {
            self.scrolled_tick = tick;
            self.excerpt.scroll_to_bottom();
        }
        let steps = diagnostic_steps(diagnosis.as_ref(), &why);
        let technical = failed_excerpt(&steps).cloned();
        let real = AgentsStore::is_real_harness(cx);
        let reinstall = can_reinstall(diagnosis.as_ref(), real);
        let busy = retrying || reinstalling;
        let service = AgentsStore::global(cx).read(cx).link.service_stopped();
        let log_path = diagnosis.as_ref().and_then(|d| d.log_path.clone());
        // Build de développement : le harness de l'autre source est la sortie quand celui choisi ne
        // démarre pas (paquet Dev cassé, ou profil écrit par une version plus récente).
        let source = HarnessSourceModel::global(cx).read(cx);
        let other = source.status.as_ref().and_then(other_source);
        let trouble = source.status.as_ref().and_then(trouble_line);
        let (switching, switch_error) = (source.switching, source.error.clone());

        // Les deux libellés occupent la même place : le bouton ne change pas de largeur.
        let swap = |shown: usize, items: Vec<AnyElement>| {
            div().relative().flex().children(items.into_iter().enumerate().map(move |(i, item)| {
                let d = div().flex().items_center().justify_center().gap(px(6.0)).child(item);
                if i == 0 {
                    d.when(shown != 0, |d| d.invisible())
                } else {
                    d.absolute().inset_0().when(shown != i, |d| d.invisible())
                }
            }))
        };
        let lost = AgentsStore::global(cx).read(cx).service_review().unwrap_or_else(|| lost_sentence(attempts));
        let retry_label = swap(
            usize::from(retrying && !reinstalling),
            vec![
                div().flex().items_center().gap(px(6.0)).child(Icon::new(Lucide::RotateCw).with_size(px(14.0))).child(tr("Retry", "Réessayer")).into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(crate::ui::spinning("harness-diagnostic-spin", Lucide::LoaderCircle, 14.0))
                    .child(tr("Retrying…", "Nouvel essai…"))
                    .into_any_element(),
            ],
        );

        div()
            .id("harness-diagnostic")
            .w_full()
            .max_w(px(420.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("harness-diagnostic-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("The harness isn’t responding", "Le harness ne répond pas"))
                    .text_role(typography::DIALOG_TITLE, cx)
                    .text_color(t.fg)
                    .child(tr("The harness isn’t responding", "Le harness ne répond pas")),
            )
            .child(
                div()
                    .id("harness-diagnostic-sentence")
                    .role(gpui_kit::Role::Label)
                    .aria_label(lost.clone())
                    .mt(px(6.0))
                    .text_role(typography::DIALOG_DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(lost).test_support(),
            )
            .when_some(trouble, |d, trouble| {
                d.child(
                    div()
                        .id("harness-diagnostic-trouble")
                        .test_support()
                        .role(gpui_kit::Role::Label)
                        .aria_label(trouble.clone())
                        .mt(px(12.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_warning)
                        .child(trouble),
                )
            })
            .child(div().mt(px(16.0)).flex().flex_col().gap(px(8.0)).children(steps.iter().enumerate().map(|(i, s)| step_row(i, s, cx))))
            .when_some(technical.and_then(|s| s.excerpt), |d, excerpt| {
                d.child(
                    div()
                        .id("harness-diagnostic-excerpt")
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
                        // Sélectionnable : l'extrait se copie (Ctrl+C) en partie.
                        .child(inser_ui::text::selectable_text("harness-diagnostic-excerpt-text", &excerpt)),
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
                        div()
                            .id("harness-diagnostic-retry")
                            .test_support()
                            .role(gpui_kit::Role::Button)
                            // Le libellé montré : « Réessayer », ou « Nouvel essai… » pendant l'essai.
                            .aria_label(if retrying && !reinstalling { tr("Retrying…", "Nouvel essai…") } else { tr("Retry", "Réessayer") })
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .bg(t.raised)
                            .px(px(12.0))
                            .text_role(typography::BUTTON, cx)
                            .text_color(t.fg)
                            .when(!busy, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)))
                            .on_click(move |_, _, cx| {
                                if !busy {
                                    HarnessDiagnosticModel::retry(cx);
                                }
                            })
                            .child(retry_label),
                    )
                    // Service en arrière-plan arrêté : réessayer retrouve le même refus tant que
                    // rien n'a changé. Ce bouton mène où « Démarrer » existe, sans rien lancer.
                    .when(service, |d| {
                        d.child(outline("harness-diagnostic-service-settings", tr("Open service settings", "Ouvrir les réglages du service"), false, cx).test_support().on_click(|_, _, cx| {
                            AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
                        }))
                    })
                    .when_some(other, |d, other| {
                        let name = other.name();
                        let label = if switching { tr("Switching harness…", "Changement de harness…").into() } else { tr_format!("Use {name}", "Utiliser {name}") };
                        d.child(outline("harness-diagnostic-other-source", label, busy || switching, cx).test_support().on_click(move |_, _, cx| {
                            if !busy && !switching {
                                HarnessSourceModel::choose(other, cx);
                            }
                        }))
                    })
                    .children(inser_agents_ui::widgets::source_ready::confirmation(false, cx))
                    .when(reinstall, |d| {
                        let label = if reinstalling { tr("Reinstalling…", "Réinstallation…") } else { tr("Reinstall package", "Réinstaller le paquet") };
                        d.child(outline("harness-diagnostic-reinstall", label, busy, cx).on_click(move |_, _, cx| {
                            if !busy {
                                HarnessDiagnosticModel::reinstall(cx);
                            }
                        }))
                    })
                    // Sans paquet utilisable (aucun pour cette machine, catalogue injoignable), un
                    // paquet tiers choisi à la main fait repartir le harness.
                    .when(reinstall, |d| {
                        d.child(outline("harness-diagnostic-install", install_action(), busy, cx).on_click(move |_, _, cx| {
                            if !busy {
                                install_package_from_dialog(cx);
                            }
                        }))
                    })
                    .child(outline("harness-diagnostic-copy", tr("Copy diagnostics…", "Copier le diagnostic…"), false, cx).on_click(move |_, window, cx| {
                        inser_agents_ui::widgets::no_harness::preview_diagnostics(&steps, window, cx);
                    })),
            )
            .when_some(switch_error, |d, error| {
                d.child(
                    div()
                        .id("harness-diagnostic-switch-error")
                        .role(gpui_kit::Role::Label)
                        .aria_label(error.clone())
                        .mt(px(12.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_error)
                        .child(error),
                )
            })
            .when_some(log_path, |d, path| {
                let (name, tip) = inser_ui::primitives::log_link(&path);
                d.child(
                    div()
                        .id("harness-diagnostic-log")
                        .role(gpui_kit::Role::Link)
                        .aria_label(tr_format!("Daemon log · {name}", "Log du daemon : {name}"))
                        .mt(px(12.0))
                        .flex()
                        .min_w_0()
                        .gap(px(4.0))
                        .whitespace_nowrap()
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.fg_faint)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(t.fg_muted))
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                        .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&path)))
                        .child(div().flex_none().child(tr("Daemon log", "Log du daemon :")))
                        .child(div().min_w_0().truncate().font_family(inser_ui::appearance::FONT_MONO).underline().child(name)),
                )
            })
            .into_any_element()
    }
}

/// Le sélecteur de fichiers du système (archive `.tar.gz` ou dossier de paquet), puis
/// l'installation du paquet tiers choisi ; le harness redémarre dessus. Un refus est dit.
pub(crate) fn install_package_from_dialog(cx: &mut App) {
    let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: true,
        directories: true,
        multiple: false,
        prompt: Some(tr("Install", "Installer").into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else { return };
        let Some(source) = paths.into_iter().next() else { return };
        let result = cx.update(|cx| AgentsStore::install_harness_package(source, cx)).await;
        cx.update(|cx| match result {
            Ok(package) => toast(cx, tr_format!("Installed {} {}", "{} {} installé", package.name, package.build), Tone::Success, ToastOptions::default()),
            Err(error) => toast(cx, tr_format!("Installation rejected · {error}", "Installation refusée : {error}"), Tone::Error, ToastOptions::default()),
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un paquet Dev qui ne démarre pas laisse une sortie dans l'écran même de l'échec.
    #[gpui_kit::test]
    fn un_harness_dev_en_echec_propose_derniere(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::core::{DevStatus, HarnessSource, Trouble};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::HarnessLink;

        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            AgentsStore::global(cx).update(cx, |s, _| {
                s.link = HarnessLink::Lost { reason: "The dev package cannot be used".into(), attempts: Some(2) };
            });
        });
        let (_, cx) = cx.add_window_view(HarnessDiagnostic::new);
        let offered = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.try_find("harness-diagnostic-other-source").map(|b| b.label().unwrap_or_default().to_owned())
            })
        };
        assert_eq!(offered(cx), None);
        let model = cx.update(|_, cx| HarnessSourceModel::global(cx));
        let status = |choice| DevStatus {
            choice, active: choice, build: None, linked: true, builder: None, running: None, waiting: None, trouble: None,
        };
        model.update(cx, |m, cx| m.on_status(status(HarnessSource::Dev), cx));
        assert_eq!(offered(cx).as_deref(), Some("Use Latest"));
        // En route, le choix déjà gardé pourrait faire nommer l'autre source : le libellé n'en nomme aucune.
        model.update(cx, |m, cx| {
            m.switching = true;
            m.on_status(status(HarnessSource::Latest), cx);
        });
        assert_eq!(offered(cx).as_deref(), Some("Switching harness…"));
        model.update(cx, |m, cx| {
            m.switching = false;
            cx.notify();
        });
        // L'inverse : Dernière refuse des sessions écrites par une version plus récente.
        let newer = Trouble::NewerProfile("journal schema 2 is newer than this version".into());
        let refused = DevStatus { trouble: Some((HarnessSource::Latest, newer)), ..status(HarnessSource::Latest) };
        model.update(cx, |m, cx| m.on_status(refused, cx));
        assert_eq!(offered(cx).as_deref(), Some("Use Dev"));
        let said = cx.update(|w, _| w.try_find("harness-diagnostic-trouble").map(|b| b.label().unwrap_or_default().to_owned()));
        assert!(said.is_some_and(|l| l.contains("They are unchanged. Choose Dev")));
        // Sans paquet Dev construit, il n'y a pas d'autre harness.
        model.update(cx, |m, cx| m.on_status(DevStatus { linked: false, ..status(HarnessSource::Latest) }, cx));
        assert_eq!(offered(cx), None);
    }

    #[test]
    fn la_phrase_dit_deux_essais_ou_un_arret() {
        assert!(lost_sentence(Some(2)).starts_with("Both attempts failed."));
        assert!(lost_sentence(None).starts_with("The harness stopped."));
        assert!(lost_sentence(None).ends_with("check the thread before resending."));
    }

    #[test]
    fn reinstaller_seulement_un_paquet_en_echec_non_local_du_vrai_daemon() {
        let step = |status| DiagnosticStep { id: "package".into(), label: "Paquet".into(), status, detail: None, excerpt: None };
        let failed = HarnessDiagnosis { steps: vec![step(DiagnosticStatus::Failed)], log_path: None, local: false };
        assert!(can_reinstall(Some(&failed), true));
        assert!(!can_reinstall(Some(&failed), false));
        let local = HarnessDiagnosis { local: true, ..failed.clone() };
        assert!(!can_reinstall(Some(&local), true));
        let ok = HarnessDiagnosis { steps: vec![step(DiagnosticStatus::Ok)], log_path: None, local: false };
        assert!(!can_reinstall(Some(&ok), true));
        assert!(!can_reinstall(None, true));
    }
}

#[cfg(test)]
mod service_tests;
