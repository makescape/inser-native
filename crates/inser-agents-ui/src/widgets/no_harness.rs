//! Aucun paquet de harness installé (`HarnessLink::missing_package`) : à la place du diagnostic
//! d'une panne, un état. Le premier lancement installe le harness tout seul depuis le catalogue
//! signé (écran de mise à jour) ; cet état ne reste que si le catalogue est injoignable
//! (« Réessayer ») ou si le canal n'a aucune version pour cette machine (« Passer au canal
//! Dernière »). Installer un paquet à la main reste le recours.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, ClickEvent, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px};
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;
use inser_agents::harness::update::{Channel, HarnessUpdateModel, Missing};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// L'action de recours : installer un paquet construit ailleurs.
pub fn install_action() -> &'static str {
    tr("Install a package…", "Installer un paquet…")
}

/// Afficher exactement ce qui sera copié, sans extrait du journal ni donnée de session.
pub fn preview_diagnostics(steps: &[inser_agents::harness::DiagnosticStep], window: &mut Window, cx: &mut App) {
    use inser_agents::toasts::{Tone, ToastOptions, toast};
    let channel = HarnessUpdateModel::global(cx).read(cx).channel;
    let store = AgentsStore::global(cx);
    let store = store.read(cx);
    let kind = store.harness_launch.as_ref().map(|launch| launch.kind);
    let engine = store.panes.get(store.active_pane()).and_then(|id| store.shown_engine(id));
    let text = inser_agents::diagnostic::support_report(steps, channel, kind, engine.as_deref());
    let response = window.prompt(
        gpui_kit::PromptLevel::Info,
        tr("Copy this diagnostic summary?", "Copier ce résumé du diagnostic ?"),
        Some(&text),
        &[tr("Copy", "Copier"), tr("Cancel", "Annuler")],
        cx,
    );
    cx.spawn(async move |cx| {
        if matches!(response.await, Ok(0)) {
            cx.update(|cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                toast(cx, tr("Diagnostics copied", "Diagnostic copié"), Tone::Success, ToastOptions::default());
            });
        }
    }).detach();
}

/// La page de publication affiche les fichiers par cible ainsi que SHA256SUMS.
pub fn official_package_link(cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let t = *cx.tokens();
    let label = tr("Official Orcharness downloads", "Téléchargements officiels d’Orcharness");
    div()
        .id("harness-official-downloads")
        .role(gpui_kit::Role::Link)
        .aria_label(label)
        .mt(px(6.0))
        .text_role(typography::DESCRIPTION, cx)
        .text_color(t.fg_soft)
        .underline()
        .cursor_pointer()
        .hover(move |d| d.text_color(t.fg))
        .on_click(|_, _, cx| cx.open_url(inser_core::harness::KERNEL_RELEASE_URL))
        .child(label)
}

/// Ouvre la page qui installe un paquet.
pub fn open_install(cx: &mut App) {
    AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
}

/// L'état « aucun harness » du lien courant, d'après le canal choisi ; pendant un nouvel essai
/// lancé depuis lui, le dernier échec (il reste affiché, « Nouvel essai… » sur son bouton).
pub fn missing(cx: &mut App) -> Option<Missing> {
    let channel = HarnessUpdateModel::global(cx).read(cx).channel;
    let model = HarnessDiagnosticModel::global(cx).read(cx);
    let last = model.retrying.then(|| model.lost.clone()).flatten();
    let link = match (&AgentsStore::global(cx).read(cx).link, last) {
        (inser_agents::store::HarnessLink::Connecting { .. }, Some((reason, attempts))) => {
            inser_agents::store::HarnessLink::Lost { reason, attempts }
        }
        (link, _) => link.clone(),
    };
    Missing::of(&link, channel)
}

/// L'action principale : réessayer (relance l'abonnement, donc l'installation), ou passer au
/// canal Dernière puis réessayer.
pub fn run_primary(missing: Missing, cx: &mut App) {
    if missing == Missing::NoStable {
        HarnessUpdateModel::set_channel(Channel::Latest, cx);
    }
    HarnessDiagnosticModel::retry(cx);
}

/// Titre, phrase et boutons, alignés à gauche ; le parent les place. `on_install` : le
/// sélecteur de paquet, ou [`open_install`].
pub fn no_harness(
    missing: Missing,
    on_install: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &mut App,
) -> gpui_kit::Div {
    let t = *cx.tokens();
    let retrying = HarnessDiagnosticModel::global(cx).read(cx).retrying;
    let primary = if retrying { tr("Retrying…", "Nouvel essai…") } else { missing.action() };
    let icon = if missing == Missing::NoStable { Lucide::ArrowRightLeft } else { Lucide::RotateCw };
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .id("no-harness-title")
                .role(gpui_kit::Role::Heading)
                .aria_label(missing.title())
                .text_role(typography::EMPTY_TITLE, cx)
                .text_color(t.fg)
                .child(missing.title()),
        )
        .child(div().mt(px(6.0)).text_role(typography::BODY, cx).text_color(t.fg_muted).child(missing.sentence()))
        .child(official_package_link(cx))
        .child(
            div()
                .mt(px(16.0))
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .id("no-harness-primary")
                        .role(gpui_kit::Role::Button)
                        .aria_label(primary)
                        .h(px(32.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .rounded(px(8.0))
                        .bg(t.raised)
                        .px(px(12.0))
                        .text_role(typography::BUTTON, cx)
                        .text_color(t.fg)
                        .when(!retrying, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)))
                        .on_click(move |_, _, cx| {
                            if !retrying {
                                run_primary(missing, cx);
                            }
                        })
                        .child(Icon::new(icon).with_size(px(14.0)))
                        .child(primary),
                )
                .child(
                    div()
                        .id("no-harness-install")
                        .role(gpui_kit::Role::Button)
                        .aria_label(install_action())
                        .h(px(32.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(t.hairline)
                        .px(px(12.0))
                        .text_role(typography::BUTTON, cx)
                        .text_color(t.fg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.chrome_hover))
                        .on_click(on_install)
                        .child(Icon::new(Lucide::PackagePlus).with_size(px(14.0)))
                        .child(install_action()),
                ),
        )
}
