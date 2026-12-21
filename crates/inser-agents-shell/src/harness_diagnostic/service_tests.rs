//! U65 : service en arrière-plan arrêté. Le diagnostic ajoute un bouton vers Réglages ›
//! Application ; « Relancer », « Réessayer » et la notification gardent leur effet. Vraie vue
//! (mode Agents, barre de titre), harness simulé dont l'abonnement rend, à la demande, le refus
//! du vrai cœur pour un profil persistant sans service.

use super::*;
use crate::title_bar::AgentsTitleBar;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, ElementId, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::store::{HarnessLink, View};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockDown, MockHarness, MockOptions};
use inser_agents::harness::{EventSink, HarnessClient, HarnessFuture, HarnessTransport, Subscription, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::toasts::ToastsStore;
use inser_core::i18n::{Language, with_language};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Le harness simulé, dont l'abonnement peut rendre le refus du cœur (profil persistant, aucun
/// service) ; chaque abonnement demandé est compté.
struct ServiceDouble {
    mock: MockHarness,
    refusal: Arc<std::sync::Mutex<Option<String>>>,
    subscribes: Arc<AtomicUsize>,
}

impl HarnessTransport for ServiceDouble {
    fn call(&self, method: &str, params: serde_json::Value) -> HarnessFuture<serde_json::Value> {
        self.mock.call(method, params)
    }

    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        self.subscribes.fetch_add(1, Ordering::SeqCst);
        match self.refusal.lock().unwrap().clone() {
            Some(reason) => Box::pin(futures::future::ready(Err(reason))),
            None => self.mock.subscribe(sink),
        }
    }

    fn as_mock(&self) -> Option<&MockHarness> {
        Some(&self.mock)
    }
}

/// Le refus du vrai cœur pour un profil persistant sans service, dans la langue demandée.
fn core_refusal(language: Language) -> String {
    use inser_core::harness::service;
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("orcharness");
    let dir = service::service_dir(&profile);
    service::write_mode(&dir, &profile, service::Mode::Persistent).unwrap();
    with_language(language, || service::bound_start_allowed(&dir, &profile).unwrap_err())
}

/// La barre de titre de l'application à sa largeur minimale (720 px, macOS) : marge des feux,
/// moitié gauche, commandes d'historique (2 × 28 px), puis la moitié droite
/// dans la zone de déplacement ; le mode Agents dessous.
struct Shell {
    title: AgentsTitleBar,
    agents: Entity<crate::AgentsView>,
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .id("test-title-bar")
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(inser_ui::metrics::TITLE_BAR))
                    .gap(px(4.0))
                    .pl(px(80.0))
                    .pr(px(6.0))
                    .child(div().flex_none().h_full().child(self.title.leading.clone()))
                    .child(div().id("test-history").flex_none().w(px(56.0)).h(px(28.0)))
                    .child(div().id("test-drag").test_support().flex().flex_1().min_w(px(48.0)).h_full().child(self.title.trailing.clone())),
            )
            .child(div().flex().flex_1().min_h_0().child(self.agents.clone()))
    }
}

struct Fixture {
    window: AnyWindowHandle,
    store: Entity<AgentsStore>,
    mock: MockHarness,
    refusal: Arc<std::sync::Mutex<Option<String>>>,
    subscribes: Arc<AtomicUsize>,
}

impl Fixture {
    fn open(cx: &mut TestAppContext, refusal: Option<String>, down: Option<MockDown>, height: f32) -> Self {
        // Sans sessions : le diagnostic se montre à la place du volet vide.
        let mock = MockHarness::new(MockOptions { fixtures: false, ..MockOptions::instant() });
        mock.set_down(down);
        let refusal = Arc::new(std::sync::Mutex::new(refusal));
        let subscribes = Arc::new(AtomicUsize::new(0));
        let double = ServiceDouble { mock: mock.clone(), refusal: refusal.clone(), subscribes: subscribes.clone() };
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(double)));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(height)) })),
                ..Default::default()
            };
            let (window, _) = gpui_kit::open_window(options, cx, |w, cx| {
                let title = AgentsTitleBar::new(w, cx);
                let agents = cx.new(|cx| crate::AgentsView::new(w, cx));
                cx.new(|_| Shell { title, agents })
            })
            .unwrap();
            (window, store)
        });
        let fixture = Self { window, store, mock, refusal, subscribes };
        fixture.settle(cx);
        fixture
    }

    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            self.mock.settle();
        }
        cx.run_until_parked();
    }

    fn link(&self, cx: &mut TestAppContext) -> HarnessLink {
        self.store.read_with(cx, |s, _| s.link.clone())
    }

    fn page(&self, cx: &mut TestAppContext) -> (View, SettingsPage) {
        self.store.read_with(cx, |s, _| (s.view, s.settings_page.clone()))
    }

    fn back(&self, cx: &mut TestAppContext) {
        self.store.update(cx, |s, cx| s.close_settings(cx));
        self.settle(cx);
    }

    fn with<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap()
    }

    fn find(&self, cx: &mut TestAppContext, id: &'static str) -> Option<gpui_kit::test::ElementSnapshot> {
        self.with(cx, |w, _| w.try_find(id))
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        self.with(cx, |w, cx| w.click(id, cx));
        self.settle(cx);
    }

    /// La notification d'action affichée, s'il y en a une : (id, libellé).
    fn toast(&self, cx: &mut TestAppContext) -> Option<(u64, String)> {
        cx.update(|cx| {
            ToastsStore::global(cx).read(cx).items().last().and_then(|t| t.action.as_ref().map(|a| (t.id, a.label.clone())))
        })
    }

    fn retrying(&self, cx: &mut TestAppContext) -> bool {
        cx.update(|cx| inser_agents::harness::diagnostic::HarnessDiagnosticModel::global(cx).read(cx).retrying)
    }
}

/// Les clics se font dans une fenêtre haute : à 720 px, la notification de la perte recouvre le
/// bas du diagnostic (comme sur `main`).
const TALL: f32 = 960.0;
const DIAGNOSTIC_SETTINGS: &str = "harness-diagnostic-service-settings";

/// Service arrêté (le vrai refus du cœur, par l'abonnement) : le diagnostic offre, en plus de
/// « Réessayer », un bouton qui ouvre Réglages › Application sans reconnexion ni démarrage. Les autres gestes sont ceux de `main`, et rattachent dès que l'état a changé
/// ailleurs (service démarré ou mode lié choisi dans une autre fenêtre).
#[gpui_kit::test]
fn service_arrete_le_diagnostic_mene_aux_reglages(cx: &mut TestAppContext) {
    for (language, full, retry, restart) in [
        (Language::English, "Open service settings", "Retry", "Restart"),
        (Language::French, "Ouvrir les réglages du service", "Réessayer", "Relancer"),
    ] {
        with_language(language, || {
            let reason = core_refusal(language);
            let f = Fixture::open(cx, Some(reason.clone()), None, TALL);
            let lost = HarnessLink::Lost { reason, attempts: Some(2) };
            assert_eq!(f.link(cx), lost, "deux essais refusés par le cœur");
            assert_eq!(f.find(cx, DIAGNOSTIC_SETTINGS).expect("bouton du diagnostic").label(), Some(full));
            let before = f.subscribes.load(Ordering::SeqCst);
            f.mock.clear_calls();
            f.click(cx, DIAGNOSTIC_SETTINGS);
            assert_eq!(f.subscribes.load(Ordering::SeqCst), before, "aucune reconnexion");
            // Ouvrir les réglages relit les modèles, comme par tout autre chemin ; rien d'autre.
            assert!(f.mock.calls().iter().all(|(method, _)| method == "harness_models"), "{:?}", f.mock.calls());
            assert!(!f.retrying(cx), "aucun nouvel essai");
            assert_eq!(f.page(cx), (View::Settings, SettingsPage::Named(NamedPage::Harness)));
            assert_eq!(f.link(cx), lost);
            assert!(f.mock.calls_to("harness_start").is_empty());
            f.back(cx);

            // Les gestes de `main` restent là.
            assert_eq!(f.toast(cx).expect("notification de la perte").1, restart);
            assert_eq!(f.find(cx, "harness-diagnostic-retry").expect("Réessayer").label(), Some(retry));

            // La même panne de relecture reste visible dans deux vues du diagnostic.
            let notice = tr("Service restarted. Review required.", "Service relancé. À relire.");
            f.store.update(cx, |s, cx| {
                s.service_link = Some(inser_core::harness::service::Connection {
                    writer: false, generation: 2, cursor: 0, interrupted: false, uncertain: 0,
                });
                s.service_restarted = true;
                cx.notify();
            });
            let other = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                cx.new(|cx| HarnessDiagnostic::new(w, cx))
            }).unwrap().0);
            for window in [f.window, other] {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let sentence = w.try_find("harness-diagnostic-sentence").unwrap();
                    assert!(sentence.label().unwrap().starts_with(notice));
                    assert_eq!(w.try_find(DIAGNOSTIC_SETTINGS).unwrap().label(), Some(full));
                }).unwrap();
            }
            // L'état a changé ailleurs : « Réessayer » rattache, et le bouton part avec le refus.
            *f.refusal.lock().unwrap() = None;
            f.click(cx, "harness-diagnostic-retry");
            assert_eq!(f.link(cx), HarnessLink::Ready);
            assert!(f.find(cx, DIAGNOSTIC_SETTINGS).is_none());
            assert!(f.toast(cx).is_none(), "la notification de la perte part au rattachement");
        });
    }
}

/// Toute autre perte : aucun bouton de plus.
#[gpui_kit::test]
fn autre_perte_aucun_bouton_de_plus(cx: &mut TestAppContext) {
    for language in Language::ALL {
        with_language(language, || {
            let f = Fixture::open(cx, None, Some(MockDown::Daemon), TALL);
            assert!(matches!(f.link(cx), HarnessLink::Lost { attempts: Some(2), .. }));
            assert!(f.find(cx, "harness-diagnostic-retry").is_some());
            assert!(f.find(cx, DIAGNOSTIC_SETTINGS).is_none());
        });
    }
}
