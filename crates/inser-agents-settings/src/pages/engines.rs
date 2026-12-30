//! Page « Agents » (`settings/EnginesPage.tsx`) : les moteurs reçus du harness (`harness_engines`,
//! sans ceux à l'essai), une ligne cliquable par moteur vers sa page : version et statut lus dans
//! son programme (`harness_engine_maintenance`) et ses comptes (`harness_account`), « Installer »
//! quand termorcharness sait installer un moteur absent. Lien perdu : le diagnostic du harness.

mod preview;
pub(crate) use preview::focus_preview_path;

use inser_agents::review::preview::settings::PreviewSettings;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::harness::EngineDescriptor;
use inser_agents::settings::pages::{SettingsPage, engine_summary};
use inser_agents::settings::setup::{engine_status, installable, version_label};
use inser_agents::store::{AgentsStore, EngineOp, HarnessLink, link_waiting};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, WithFocus, clickable_row, engine_tile, focusable, group, page_head, progress};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::engine_setup::engine_status_line;
use crate::roles;
use crate::widgets::harness_diagnostic::HarnessDiagnostic;
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;

/// Même inventaire pour les lignes, la recherche et le parcours au clavier.
pub(crate) fn maintenance_engines(store: &AgentsStore) -> &[EngineDescriptor] {
    if store.harness_announces("harness_engine_maintenance") { store.settings_engines() } else { &[] }
}

/// Le lien peut avoir changé depuis le dessin du bouton.
pub(super) fn maintenance_action(cx: &mut gpui_kit::App, method: &str, action: impl FnOnce(&mut AgentsStore, &mut Context<AgentsStore>)) {
    AgentsStore::global(cx).update(cx, |s, cx| {
        if s.harness_announces("harness_engine_maintenance") && s.harness_announces(method) {
            action(s, cx);
        }
    });
}

/// Ce que dit la page sans moteur proposé (hors diagnostic).
pub fn empty_text(link: &HarnessLink) -> &'static str {
    if *link == HarnessLink::Ready { tr("The harness lists no agents.", "Aucun agent proposé par le harness.") } else { link_waiting(link) }
}

pub struct EnginesPage {
    store: Entity<AgentsStore>,
    diagnostic: Option<Entity<HarnessDiagnostic>>,
    preview: Option<Entity<preview::PreviewField>>,
    _subscriptions: Vec<Subscription>,
}

impl EnginesPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let diagnostic = HarnessDiagnosticModel::global(cx);
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&diagnostic, |_, _, cx| cx.notify())];
        let preview = PreviewSettings::get(cx).map(|s| cx.new(|cx| preview::PreviewField::new(s, window, cx)));
        Self { store, preview, diagnostic: None, _subscriptions: subscriptions }
    }

    fn engine_row(&self, e: &EngineDescriptor, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let models = s.models.get(&e.id).map(Vec::as_slice);
        let setup = s.setup.get(&e.id);
        // Une installation à la fois par machine.
        let busy_elsewhere = s.setup.iter().any(|(id, x)| *id != e.id && x.op == Some(EngineOp::Install));
        let status = engine_status(e.into(), setup, s.providers.instances.as_deref());
        let program = setup.and_then(|x| x.program.as_ref());
        let version = version_label(program.and_then(|p| p.version.as_deref()));
        let installing = setup.is_some_and(|x| x.op == Some(EngineOp::Install));
        let busy = setup.is_some_and(|x| x.op.is_some());
        let summary = engine_summary(e, models).join(" · ");
        let group_name: SharedString = format!("engine-row-{}", e.id).into();
        let open_id = e.id.clone();
        let install_id = e.id.clone();

        let action: Option<AnyElement> = if installing {
            Some(progress(SharedString::from(format!("install-{}", e.id)), cx))
        } else {
            (s.harness_announces("harness_engine_install") && installable(program)).then(|| {
                Button::new(SharedString::from(format!("install-btn-{}", e.id)))
                    .tone(Tone::Raised)
                    .icon(Lucide::Download)
                    .label(tr("Install", "Installer"))
                    .disabled(busy_elsewhere || busy)
                    .when(busy_elsewhere, |b| b.title(tr("Another installation is in progress", "Une autre installation est en cours")))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        maintenance_action(cx, "harness_engine_install", |s, cx| s.install_engine(&install_id, cx).detach());
                    })
                    .into_any_element()
            })
        };

        // La ligne entière ouvre la page ; c'est un bouton (Tab, Entrée).
        let row_id = SharedString::from(format!("engine-row-{}", e.id));
        let row_group = group_name.clone();
        // Toutes ses connexions refusées : la ligne s'ouvre encore, et dit pourquoi il ne démarre pas.
        let ruled = s.engine_lock(&e.id, None);
        let row_name: SharedString = ruled.as_ref().map_or_else(|| e.name.clone(), |why| format!("{} · {why}", e.name)).into();
        let content: Vec<AnyElement> = vec![
            engine_tile(&e.id, false, cx),
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(div().truncate().text_role(typography::ROW_TITLE.weight(FontWeight::MEDIUM), cx).text_color(t.fg).child(e.name.clone()))
                            .when_some(version, |d, v| {
                                d.child(div().whitespace_nowrap().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(v))
                            }),
                    )
                    .child(div().mt(px(2.0)).child(engine_status_line(SharedString::from(format!("engine-status-{}", e.id)), &status, format!(" · {summary}"), cx)))
                    .children(ruled.map(|why| div().mt(px(2.0)).child(super::providers::said(format!("engine-ruled-{}", e.id), why, t.fg_muted, cx))))
                    .into_any_element(),
        ];
        let chevron = div()
            .flex()
            .flex_none()
            .size(px(24.0))
            .items_center()
            .justify_center()
            .text_color(t.fg_faint)
            .group_hover(group_name, move |s| s.text_color(t.fg_muted))
            .child(Icon::new(Lucide::ChevronRight).with_size(px(14.0)))
            .into_any_element();
        WithFocus::new(row_id.clone(), move |focus, _, cx| {
            clickable_row(focusable(div().id(row_id).test_support(), &focus, true, cx), 60.0, 14.0, 10.0, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(row_name)
                .group(row_group)
                .flex()
                .items_center()
                .gap(px(12.0))
                .pr(px(6.0))
                .on_click(move |_, _, cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| s.show_settings_page(SettingsPage::Engine(open_id.clone()), cx));
                })
                .children(content)
                .children(action)
                .child(chevron)
                .into_any_element()
        })
        .into_any_element()
    }
}

impl Render for EnginesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let link = s.link.clone();
        let maintenance = s.harness_announces("harness_engine_maintenance");
        let offered: Vec<EngineDescriptor> = offered_engines(maintenance_engines(s)).into_iter().cloned().collect();
        let show = HarnessDiagnosticModel::shown(cx);
        let head = page_head("Agents", tr(
            "Inser runs sessions using the engines listed by the harness.",
            "Les moteurs déclarés par le harness, qu'Inser lance pour les sessions.",
        ), None, cx);

        let body: AnyElement = if offered.is_empty() && show {
            let diag = match &self.diagnostic {
                Some(d) => d.clone(),
                None => {
                    let d = cx.new(|cx| HarnessDiagnostic::new(window, cx));
                    self.diagnostic = Some(d.clone());
                    d
                }
            };
            div().py(px(12.0)).child(diag).into_any_element()
        } else if !maintenance && link == HarnessLink::Ready {
            div().py(px(12.0)).text_color(t.fg_muted).child(tr(
                "Agent maintenance is unavailable with this harness.",
                "La maintenance des agents est indisponible avec ce harness.",
            )).into_any_element()
        } else if offered.is_empty() {
            div()
                .id("agents-engines-empty")
                .role(gpui_kit::Role::Label)
                .aria_label(empty_text(&link))
                .py(px(12.0))
                .text_color(t.fg_muted)
                .child(empty_text(&link))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = offered.iter().map(|e| self.engine_row(e, cx)).collect();
            group(rows, cx).into_any_element()
        };
        let page = div().text_role(typography::BODY, cx).child(head);
        if offered.is_empty() {
            page.children(self.preview.clone()).child(body)
        } else {
            page.child(body).children(self.preview.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_sans_moteur() {
        assert_eq!(empty_text(&HarnessLink::Ready), "The harness lists no agents.");
        assert_eq!(empty_text(&HarnessLink::Connecting { attempt: 1 }), "Connecting to the harness…");
        assert_eq!(empty_text(&HarnessLink::Connecting { attempt: 2 }), "Retrying…");
    }

    #[gpui_kit::test]
    fn us79_moteur_rendu_sans_harness_en_largeur_reduite(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_core::i18n::{Language, with_language};
        let _store = crate::test_support::fresh(cx);
        cx.update(|cx| inser_agents::review::preview::settings::install(cx, inser_agents::review::preview::settings::Source::Profile, vec![]));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(320.), px(600.)) })),
            ..Default::default()
        };
        let (window, _) = cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| EnginesPage::new(w, cx))).unwrap());
        cx.update_window(window, |_, w, cx| {
            for lang in Language::ALL {
                with_language(lang, || {
                    w.render_frame(cx);
                    assert_eq!(w.find("preview-engine-path").label(), Some(tr("Preview engine", "Moteur d’aperçu")));
                    for id in ["preview-engine-path", "preview-engine-save", "preview-engine-clear"] {
                        let bounds = w.find(id).bounds();
                        assert!(bounds.size.width > px(0.) && bounds.right() <= px(320.), "{id}: {bounds:?}");
                    }
                });
            }
        }).unwrap();
    }
}
