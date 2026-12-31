//! Panneau de session dans le vrai corps Agents. La plateforme GPUI, le
//! harness et les brouillons restent en mémoire. La barre de titre garde sa place.

use super::{AgentsView, PANEL_MOTION};
use crate::session_panel::SESSION_PANEL_ID;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Context, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, SharedString, Styled,
    TestAppContext, Window, WindowBounds, WindowOptions, div, px, size,
};
use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    HarnessClient,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::panel::SessionPanel;
use inser_agents::store::{AgentsStore, Layout};
use inser_ui::metrics::{GAP, TITLE_BAR};
use inser_ui::tokens::Template;
use inser_core::i18n::{Language, with_language};

// Les deux sessions au repos des données de démonstration du harness.
pub(crate) const FIRST: &str = "desk-1795932000000-a41c09";
pub(crate) const SECOND: &str = "desk-1795933800000-7be2d1";
pub(crate) const RUNNING: &str = "desk-1795941000000-9a2c44";

#[gpui_kit::test]
fn dev_ins_224_revenir_au_fil_pour_la_recherche_et_les_decisions(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1376., 838.);
    app.context(cx);
    cx.update_window(app.window, |_, w, cx| w.click("agents-ctx-maximize", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.try_find("thread-timeline").is_none())).unwrap();
    touche(app.window, cx, "ctrl-f");
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("find-bar").is_some());
        assert!(w.try_find("agents-context-handle").is_some());
        assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
    }).unwrap();
    let pending = cx.read(|cx| {
        let s = app.store.read(cx);
        s.tasks.keys().find(|id| s.waiting(id)).unwrap().clone()
    });
    app.store.update(cx, |s, cx| s.open_session(&pending, false, cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click("agents-ctx-maximize", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.try_find("thread-timeline").is_none())).unwrap();
    touche(app.window, cx, "ctrl-shift-j");
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.try_find("thread-timeline").is_some())).unwrap();
    cx.read(|cx| assert!(app.store.read(cx).waiting(&pending)));
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_224_retablir_le_volet_actif_et_sa_fiche(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 2880., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| {
        s.set_context_width(392., cx);
        s.set_layout(Layout::Cols, cx);
        s.open_session(SECOND, true, cx);
    });
    app.context(cx);
    // La préférence de colonne persiste. Une fiche flottante se ferme si le fil disparaît.
    cx.update(|cx| assert!(SessionPanel::global(cx).read(cx).fits(SECOND)));
    let before = app.check(cx, &[FIRST, SECOND], true, true);
    cx.update_window(app.window, |_, w, cx| w.click("agents-ctx-maximize", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("thread-timeline").is_none());
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
    }).unwrap();
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    app.settle(cx);
    assert_eq!(app.check(cx, &[FIRST, SECOND], true, true), before);
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn dev_ins_224_changements_depuis_le_brouillon_garde_les_onglets(cx: &mut TestAppContext) {
    use inser_agents::review::files::compare::{DiffCompare, DiffScope};
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};

    let app = Fixture::new(cx, 1376., 838.);
    app.type_draft(cx, FIRST);
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| d.choose(FIRST, DiffScope::LastTurn, cx)).detach());
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.show(FIRST, ReviewTab::Files, cx)));
    app.context(cx);
    let key = inser_ui::keys::keystrokes_for("ctrl-d", cfg!(target_os = "macos"));
    app.press_in_composer(cx, &key);
    cx.update(|cx| {
        let set = ReviewTabs::global(cx).read(cx).tabs(FIRST);
        assert!(app.store.read(cx).context_open);
        assert_eq!(active_tab(&set), &ReviewTab::Changes);
        assert!(set.open.contains(&ReviewTab::Files));
        assert_eq!(DiffCompare::global(cx).read(cx).diff_of(FIRST).scope, DiffScope::LastTurn);
    });
    app.press_in_composer(cx, &key);
    cx.read(|cx| assert!(!app.store.read(cx).context_open));
    app.press_in_composer(cx, &key);
    cx.read(|cx| assert!(app.store.read(cx).context_open));
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn dev_ins_224_agrandir_puis_retablir_le_panneau_par_bouton(cx: &mut TestAppContext) {
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};

    let app = Fixture::new(cx, 1376., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.set_context_width(392., cx));
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.show(FIRST, ReviewTab::Files, cx)));
    if !cfg!(target_os = "macos") {
        cx.update_window(app.window, |_, w, cx| w.focus(&app.agents.0.read(cx).focus.clone(), cx)).unwrap();
    }
    touche(app.window, cx, "ctrl-alt-e");
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("composer-field").is_none());
        assert!(w.try_find("agents-context-handle").is_none());
        assert!(w.find("agents-context").bounds().size.width > px(900.));
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(FIRST)), &ReviewTab::Files);
        w.click("agents-ctx-maximize", cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("composer-field").is_some());
        assert!(w.try_find("agents-context-handle").is_some());
        assert_eq!(w.find("agents-context").bounds().size.width, px(392. + GAP));
    }).unwrap();
    app.check_draft(cx, FIRST);
}

/// SP-A03 : l'ordre dans lequel la barre et le corps passent à `prepaint` (ordre de l'arbre
/// d'accessibilité) et à `paint` (ordre d'insertion des arrêts de Tab), quand il est relevé.
type Probe = std::rc::Rc<std::cell::RefCell<Option<Vec<&'static str>>>>;

/// Une sonde sans taille : note son passage à `prepaint` et à `paint`.
fn probe(probe: &Probe, name: &'static str) -> impl IntoElement {
    let (early, late) = (probe.clone(), probe.clone());
    gpui_kit::canvas(
        move |_, _, _| {
            if let Some(log) = early.borrow_mut().as_mut() {
                log.push(if name == "bar" { "prepaint bar" } else { "prepaint body" });
            }
        },
        move |_, _, _, _| {
            if let Some(log) = late.borrow_mut().as_mut() {
                log.push(if name == "bar" { "paint bar" } else { "paint body" });
            }
        },
    )
    .absolute()
}

/// Seul le parcours depuis la détachée qui installe cette sonde reproduit Shell::set_mode.
struct SwitchProbe(bool);
impl gpui_kit::Global for SwitchProbe {}

/// La vue, la fin de barre de titre, la sonde, et un arrêt de Tab posé dans la barre.
struct Shell(Entity<AgentsView>, Option<Entity<crate::title_bar::TitleTrailing>>, Probe, FocusHandle);

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::prelude::FluentBuilder as _;
        // Comme la coquille : Studio laisse le corps monter jusqu'en haut quand sa barre flotte.
        let bar = if super::bar_floats(cx) { 0. } else { TITLE_BAR };
        let joined = super::bar_joined(self.0.read(cx).store().read(cx), window.viewport_size().width.into(), cx);
        match self.1.as_ref().filter(|_| !joined) {
            // La vraie fin de barre de titre, posée comme dans la coquille (`bar_over_body`) : le
            // corps est rendu avant elle.
            Some(trailing) => super::bar_over_body(
                div().relative().size_full().flex().flex_col(),
                div()
                    .flex()
                    .flex_none()
                    .h(px(TITLE_BAR))
                    .child(probe(&self.2, "bar"))
                    .child(div().id("sp-a03-bar-stop").track_focus(&self.3).size(px(1.)))
                    .child(trailing.clone())
                    .into_any_element(),
                div().relative().flex().flex_col().flex_1().min_h_0().child(probe(&self.2, "body")).child(self.0.clone()),
                cx,
            ),
            None => div().size_full().flex().flex_col().pt(px(bar)).child(self.0.clone()),
        }
        .when(cx.has_global::<SwitchProbe>(), |d| {
            d.on_action(cx.listener(|this, _: &inser_ui::actions::SwitchToAgents, w, cx| {
                use gpui_kit::Focusable as _;
                w.focus(&this.0.read(cx).focus_handle(cx), cx);
                cx.global_mut::<SwitchProbe>().0 = true;
            }))
        })
    }
}

pub(crate) struct Fixture {
    pub(crate) window: AnyWindowHandle,
    pub(crate) store: Entity<AgentsStore>,
    pub(crate) mock: MockHarness,
    probe: Probe,
    /// La vue des sessions et l'arrêt de Tab de la barre.
    agents: (Entity<AgentsView>, FocusHandle),
}

impl Fixture {
    pub(crate) fn new(cx: &mut TestAppContext, width: f32, height: f32) -> Self {
        Self::build(cx, width, height, false)
    }

    /// Avec la fin de la barre de titre et son bouton de fiche (`agents-tb-session-panel`).
    pub(crate) fn titled(cx: &mut TestAppContext, width: f32, height: f32) -> Self {
        Self::build(cx, width, height, true)
    }

    fn build(cx: &mut TestAppContext, width: f32, height: f32, titled: bool) -> Self {
        Self::with_mock(cx, width, height, titled, MockOptions::instant())
    }

    fn with_mock(cx: &mut TestAppContext, width: f32, height: f32, titled: bool, options: MockOptions) -> Self {
        let mock = MockHarness::new(MockOptions { fixtures: true, ..options });
        let (window, store, probe, agents) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(width), px(height)),
                })),
                ..Default::default()
            };
            let (window, shell) = gpui_kit::open_window(options, cx, |w, cx| {
                let view = cx.new(|cx| AgentsView::new(w, cx));
                let trailing = titled.then(|| cx.new(|cx| crate::title_bar::TitleTrailing::new(w, cx)));
                let stop = cx.focus_handle().tab_stop(true);
                cx.new(|_| Shell(view, trailing, Probe::default(), stop))
            })
            .unwrap();
            let shell = shell.read(cx);
            (window, shell.0.read(cx).store().clone(), shell.2.clone(), (shell.0.clone(), shell.3.clone()))
        });
        cx.run_until_parked();
        store.update(cx, |s, cx| {
            assert!(s.tasks.contains_key(FIRST) && s.tasks.contains_key(SECOND));
            s.set_layout(Layout::One, cx);
            s.set_context_open(false, cx);
            s.open_session(FIRST, false, cx);
        });
        let fixture = Self { window, store, mock, probe, agents };
        fixture.settle(cx);
        fixture
    }

    pub(crate) fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.executor().advance_clock(PANEL_MOTION);
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| w.render_frame(cx)).unwrap();
    }

    pub(crate) fn panel(&self, cx: &gpui_kit::App) -> Entity<crate::session_panel::SessionPanelView> {
        self.agents.0.read(cx).session_panel(cx)
    }

    /// Comme `AgentsWindow` (inser-app) : un clavier perdu se replie sur la vue entière.
    pub(crate) fn fall_back(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            self.agents.0.update(cx, |_, cx| {
                cx.on_focus_lost(window, |this, window, cx| {
                    if window.focused(cx).is_none_or(|focus| !focus.is_rendered(window)) {
                        window.focus(&this.focus, cx);
                    }
                })
                .detach();
            });
        })
        .unwrap();
    }

    fn toggle(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| super::toggle_session_panel(w, cx)).unwrap();
        self.settle(cx);
    }

    fn context(&self, cx: &mut TestAppContext) {
        self.store.update(cx, |s, cx| s.toggle_context(cx));
        self.settle(cx);
    }

    fn resize(&self, cx: &mut TestAppContext, width: f32, height: f32) {
        cx.simulate_window_resize(self.window, size(px(width), px(height)));
        self.settle(cx);
    }

    fn check(&self, cx: &mut TestAppContext, ids: &[&str], session: bool, context: bool) -> Pixels {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            let panel = w.try_find(SESSION_PANEL_ID).map(|p| p.bounds());
            let review = w.try_find("agents-context").map(|p| p.bounds());
            assert_eq!(panel.is_some(), session);
            assert_eq!(review.is_some(), context);
            if let Some(review) = review {
                assert!(review.size.width > px(0.) && review.right() <= w.viewport_size().width);
            }
            if let Some(panel) = panel {
                assert_eq!(panel.size.width, px(280.));
                assert!(panel.top() >= px(TITLE_BAR) && panel.bottom() <= w.viewport_size().height);
                assert!(panel.right() <= w.viewport_size().width);
                if let Some(review) = review {
                    assert!(
                        panel.right() <= review.left() || review.right() <= panel.left(),
                        "panel {panel:?}, context {review:?}"
                    );
                }
            }
            let right = review.map_or(w.viewport_size().width, |r| r.left());
            let timelines = w.find_all("thread-timeline");
            assert_eq!(timelines.len(), ids.len());
            for (id, timeline) in ids.iter().zip(&timelines) {
                let timeline = timeline.bounds();
                let composer = w.find(ElementId::Name(format!("composer-{id}").into())).bounds();
                assert!(timeline.size.height > px(0.) && composer.size.height > px(0.));
                assert!(timeline.bottom() <= composer.top() && composer.bottom() <= w.viewport_size().height);
                assert!(
                    timeline.left() <= composer.left() && composer.right() <= timeline.right(),
                    "thread {timeline:?}, composer {composer:?}"
                );
                assert!(
                    timeline.right() <= right && composer.right() <= right,
                    "thread {timeline:?}, composer {composer:?}, panel {panel:?}, context {review:?}"
                );
            }
            if let Some(panel) = panel {
                let active = super::panel_session(self.store.read(cx)).unwrap();
                let composer = w.find(ElementId::Name(format!("composer-{active}").into())).bounds();
                let timeline = timelines[ids.iter().position(|&id| id == active).unwrap()].bounds();
                assert_eq!(panel.right(), timeline.right() - px(12.));
                if SessionPanel::inline(active, cx) {
                    assert!(composer.right() + px(32.) <= panel.left(), "panel {panel:?}, composer {composer:?}");
                }
            }
            timelines[0].bounds().size.width
        })
        .unwrap()
    }

    pub(crate) fn type_draft(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.window, |_, w, cx| {
            assert_eq!(w.find("composer-field").label(), Some(inser_core::i18n::tr("Composer", "Compositeur")));
            w.click("composer-field", cx);
            w.input("Keep this draft", cx);
        })
        .unwrap();
        cx.run_until_parked();
        self.check_draft(cx, id);
    }

    fn press_in_composer(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, w, cx| {
            w.click("composer-field", cx);
            w.press(key, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    pub(crate) fn check_draft(&self, cx: &mut TestAppContext, id: &str) {
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(id).text, "Keep this draft"));
        assert!(self.mock.calls_to("harness_send").is_empty());
        assert!(self.mock.calls_to("harness_start").is_empty());
    }
}

fn set_template(app: &Fixture, cx: &mut TestAppContext, template: Template) {
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = template));
    // Les sessions du double ont plus d'une semaine : sans cela, Studio les classerait d'elle-même.
    app.store.update(cx, |s, cx| {
        let ids: Vec<String> = s.tasks.keys().cloned().collect();
        s.unsettle_sessions(&ids, cx);
    });
    app.settle(cx);
}

/// Aller et retour sans perdre le brouillon ni rien envoyer ; Classique retrouve sa mise en page
/// au pixel près.
#[gpui_kit::test]
fn switching_templates_keeps_the_draft_and_restores_classic_exactly(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    let measure = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, w, _| {
            [
                w.find("pane-0").bounds(),
                w.find("thread-timeline").bounds(),
                w.find(ElementId::Name(format!("composer-{FIRST}").into())).bounds(),
                w.find(SESSION_PANEL_ID).bounds(),
            ]
        })
        .unwrap()
    };
    let classic = measure(cx);
    set_template(&app, cx, Template::Studio);
    app.check_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        let pane = w.find("pane-0").bounds();
        let top = if inser_ui::window_chrome::NATIVE_CONTROLS { GAP } else { TITLE_BAR };
        assert_eq!(pane.top(), px(top));
        assert_eq!(pane.bottom(), w.viewport_size().height - px(GAP));
        assert_eq!(pane.right(), w.viewport_size().width - px(GAP));
        // Les commandes rangées dans « ⋯ » n'ont plus de bouton, et la fiche passe sous l'en-tête.
        assert!(w.try_find("pane-0-more").is_some());
        assert!(w.try_find("pane-0-add").is_none() && w.try_find("pane-0-close-task").is_none());
        assert!(w.find(SESSION_PANEL_ID).bounds().top() >= pane.top() + px(inser_ui::metrics::TITLE_BAR));
        assert_eq!(crate::view::bar_joined(app.store.read(cx), 1296., cx), inser_ui::window_chrome::NATIVE_CONTROLS);
    })
    .unwrap();
    set_template(&app, cx, Template::Classic);
    assert_eq!(measure(cx), classic);
    app.check_draft(cx, FIRST);
}

/// Le menu « ⋯ » s'ouvre sous son bouton dès le premier clic, puis agit sur son volet.
#[gpui_kit::test]
fn studio_pane_menu_opens_below_its_button_and_adds_a_pane(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| w.click("pane-0-more", cx)).unwrap();
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        let button = w.find("pane-0-more").bounds();
        let menu = w.find("menu").bounds();
        assert!(menu.top() >= button.bottom() && menu.top() <= button.bottom() + px(12.), "{menu:?} {button:?}");
        assert!((menu.left() - button.left()).abs() <= px(2.), "{menu:?} {button:?}");
        // La session d'abord, puis le volet : « Ajouter un volet », « Diviser », « Fermer la session ».
        for key in ["end", "up", "up", "enter"] {
            w.press(key, cx);
        }
    })
    .unwrap();
    app.settle(cx);
    cx.update(|cx| assert_eq!(app.store.read(cx).pane_count(), 2));
    app.check_draft(cx, FIRST);
}

/// Dans le vrai menu du volet, la raison d'une entrée grisée s'affiche au survol et y reste.
#[gpui_kit::test]
fn studio_pane_menu_explains_a_disabled_entry_on_hover(cx: &mut TestAppContext) {
    use inser_agents::harness::Placement;
    use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| {
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
        s.session_protocols.worktree_release_protocol = Some(inser_agents::review::actions::release::RELEASE_PROTOCOL);
        s.meta.entry(FIRST.into()).or_default().placement = Some(Placement::Worktree);
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Running;
        cx.notify();
    });
    app.settle(cx);
    let tip = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = tip.clone();
    let _observe = cx.update(|cx| {
        cx.observe_new::<gpui_kit::component::tooltip::Tooltip>(move |_, _, cx| *seen.borrow_mut() = Some(cx.weak_entity()))
    });
    click(&app, cx, "pane-0-more");
    let row = cx
        .update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            let entry = crate::session_menu::release::release_menu_item(app.store.read(cx), FIRST, |_, _| {}).expect("entrée");
            let inser_workbench::MenuItem::Action { label, disabled, .. } = entry else { panic!("action") };
            assert!(disabled);
            let row = (0..24).map(|i| format!("menu-top-{i}")).find(|id| w.try_find(id.clone()).is_some_and(|e| e.label() == Some(label.as_ref())));
            row.expect("l'entrée dans le menu")
        })
        .unwrap();
    cx.update_window(app.window, |_, w, cx| w.hover(row, cx)).unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    // Deux images plus tard, l'infobulle est encore tenue par l'entrée : elle est à l'écran.
    for _ in 0..2 {
        cx.update_window(app.window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    }
    assert!(tip.borrow().as_ref().is_some_and(|tip| tip.upgrade().is_some()), "infobulle affichée");
}

/// Le titre se renomme sur place, depuis son menu ; un premier message trop long s'y lit coupé.
#[gpui_kit::test]
fn studio_title_renames_in_place_and_stays_short(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    let long = "crée moi un dossier hono-api-ecommerce et crée moi derrière une api ecommerce de production";
    app.store.update(cx, |s, cx| {
        let entry = &mut s.logs.get_mut(FIRST).unwrap().entries;
        let first = entry.iter_mut().find(|e| e.role == inser_agents::harness::Role::User).unwrap();
        first.content = vec![inser_agents::harness::Block::text(long)];
        cx.notify();
    });
    app.settle(cx);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.title_of(FIRST), long);
        assert_eq!(s.short_title_of(FIRST), "crée moi un dossier hono-api-ecommerce et crée moi…");
    });
    click(&app, cx, "pane-0-more");
    // Lettre R du menu : « Renommer ».
    press(&app, cx, "r");
    assert!(here(&app, cx, "pane-0-rename") && !here(&app, cx, "pane-0-more"));
    cx.update_window(app.window, |_, w, cx| w.input("API Hono", cx)).unwrap();
    press(&app, cx, "enter");
    assert!(here(&app, cx, "pane-0-more") && !here(&app, cx, "pane-0-rename"));
    cx.read(|cx| assert_eq!(app.store.read(cx).short_title_of(FIRST), "API Hono"));
}

/// Au lancement et à la reconnexion : le squelette du fil et des compteurs, puis plus rien
/// n'attend quand le lien est perdu.
#[gpui_kit::test]
fn connecting_shows_skeletons_until_the_link_is_lost(cx: &mut TestAppContext) {
    use inser_agents::store::HarnessLink;
    let app = Fixture::new(cx, 1296., 838.);
    // Les compteurs sont au pied de Classique ; Studio les ouvre par « Usage ».
    set_template(&app, cx, Template::Classic);
    cx.read(|cx| assert!(!app.store.read(cx).meters_pending() && !app.store.read(cx).engines_pending()));
    assert!(!here(&app, cx, "usage-meter-loading-0"));
    app.store.update(cx, |s, cx| {
        s.link = HarnessLink::Connecting { attempt: 1 };
        s.engines.clear();
        s.meter_accounts.clear();
        s.usage.clear();
        cx.notify();
    });
    app.settle(cx);
    // Une session encore connue garde son fil ; son sélecteur attend les moteurs.
    assert!(here(&app, cx, "composer-model-loading") && here(&app, cx, "usage-meter-loading-0"));
    app.store.update(cx, |s, cx| {
        s.tasks.clear();
        cx.notify();
    });
    app.settle(cx);
    assert!(here(&app, cx, "agents-connecting"));
    app.store.update(cx, |s, cx| {
        s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None };
        cx.notify();
    });
    app.settle(cx);
    assert!(!here(&app, cx, "usage-meter-loading-0"));
}

/// L'accueil en attente du harness tient déjà la place de sa saisie : rien ne saute à la connexion.
#[gpui_kit::test]
fn connecting_holds_the_place_of_the_start_composer(cx: &mut TestAppContext) {
    use inser_agents::store::{EnginesRead, HarnessLink};
    for (template, height) in [(Template::Studio, 838.), (Template::Studio, 480.), (Template::Classic, 838.)] {
        let app = Fixture::new(cx, 1296., height);
        set_template(&app, cx, template);
        let place = |cx: &mut TestAppContext, id: &'static str| cx.update_window(app.window, |_, w, _| w.find(id).bounds()).unwrap();
        let ready = app.store.update(cx, |s, cx| {
            s.new_session_here(cx);
            s.tasks.clear();
            cx.notify();
            (std::mem::replace(&mut s.link, HarnessLink::Connecting { attempt: 1 }), std::mem::take(&mut s.engines))
        });
        app.settle(cx);
        let waiting = place(cx, "connecting-composer");
        let (link, engines) = ready;
        // Le lien d'abord, les moteurs ensuite. Le champ arrondit ses lignes : au pixel près.
        let same = |cx: &mut TestAppContext, step: &str| {
            let real = place(cx, "quick-start-surface");
            let gap = (waiting.top() - real.top()).abs().max((waiting.bottom() - real.bottom()).abs());
            assert!((waiting.left(), waiting.right()) == (real.left(), real.right()) && gap <= px(1.), "{template:?}, {height} px, {step} : {waiting:?} puis {real:?}");
        };
        app.store.update(cx, |s, cx| {
            s.link = link;
            s.engines_read = EnginesRead::Pending;
            cx.notify();
        });
        app.settle(cx);
        assert!(!here(&app, cx, "agents-connecting") && here(&app, cx, "quick-start-engines"));
        same(cx, "lien");
        app.store.update(cx, |s, cx| {
            s.engines = engines;
            s.engines_read = EnginesRead::Loaded;
            cx.notify();
        });
        app.settle(cx);
        same(cx, "moteurs");
    }
}

/// Les fonds qui ressortent en carré dans le coin d'un grand cadre arrondi : `overflow_hidden` ne rogne
/// qu'en rectangle, un enfant qui va jusqu'au bord doit donc être transparent ou arrondi lui aussi.
fn square_corners(app: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    cx.update_window(app.window, |_, w, _| {
        let k = w.scale_factor();
        let quads = w.painted_quads();
        let sides = |b: &Bounds<gpui_kit::ScaledPixels>| {
            let (x, y) = (b.origin.x.as_f32() / k, b.origin.y.as_f32() / k);
            (x, y, x + b.size.width.as_f32() / k, y + b.size.height.as_f32() / k)
        };
        let mut out = Vec::new();
        for (rank, frame) in quads.iter().enumerate() {
            let (l, t, r, b) = sides(&frame.bounds);
            let radius = frame.corner_radii.bottom_left.as_f32() / k;
            if radius < 8. || r - l < 200. || b - t < 200. || frame.background.is_transparent() {
                continue;
            }
            // Juste sous la bordure : hors de l'arrondi du cadre, dans le carré qui l'entoure.
            let corners = [("haut gauche", l + 1.5, t + 1.5), ("haut droit", r - 1.5, t + 1.5), ("bas gauche", l + 1.5, b - 1.5), ("bas droit", r - 1.5, b - 1.5)];
            // `order` est le même partout : la liste suit l'ordre de dessin.
            for child in quads[rank + 1..].iter().filter(|q| !q.background.is_transparent()) {
                let (cl, ct, cr, cb) = sides(&child.bounds);
                let (ml, mt, mr, mb) = sides(&child.content_mask.bounds);
                if cl < l - 0.5 || ct < t - 0.5 || cr > r + 0.5 || cb > b + 0.5 {
                    continue;
                }
                let radii = &child.corner_radii;
                for (name, x, y) in corners {
                    let covered = x >= cl.max(ml) && x <= cr.min(mr) && y >= ct.max(mt) && y <= cb.min(mb);
                    let (left, top) = (x - cl < cr - x, y - ct < cb - y);
                    let radius = match (left, top) {
                        (true, true) => radii.top_left,
                        (false, true) => radii.top_right,
                        (true, false) => radii.bottom_left,
                        (false, false) => radii.bottom_right,
                    }
                    .as_f32() / k;
                    let (dx, dy) = (radius - (x - cl).min(cr - x), radius - (y - ct).min(cb - y));
                    if covered && !(dx > 0. && dy > 0. && dx.hypot(dy) > radius) {
                        out.push(format!("{name} de {:.0}×{:.0} : {:.0}×{:.0}", r - l, b - t, cr - cl, cb - ct));
                    }
                }
            }
        }
        out
    })
    .unwrap()
}

/// Le fil, l'accueil, les réglages et le panneau de contexte gardent leurs quatre coins ronds, en un
/// volet comme en plusieurs, dans les deux présentations.
#[gpui_kit::test]
fn aucun_fond_ne_ressort_dans_les_coins_d_un_cadre(cx: &mut TestAppContext) {
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs};

    let app = Fixture::new(cx, 1680., 938.);
    cx.update(|cx| {
        inser_agents_settings::init(cx);
        crate::set_settings_factory(cx, |window, cx| crate::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(window, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(window, cx)).into()),
        });
    });
    let mut found = Vec::new();
    for template in [Template::Studio, Template::Classic] {
        set_template(&app, cx, template);
        let mut look = |cx: &mut TestAppContext, view: &str| {
            app.settle(cx);
            found.extend(square_corners(&app, cx).into_iter().map(|at| format!("{template:?}, {view} : {at}")));
        };
        app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
        look(cx, "fil");
        for layout in [Layout::Cols, Layout::Rows] {
            app.store.update(cx, |s, cx| s.set_layout(layout, cx));
            app.store.read_with(cx, |s, _| assert_eq!((s.layout, s.shown_panes().len()), (layout, 2)));
            look(cx, &format!("deux fils {layout:?}"));
        }
        app.store.update(cx, |s, cx| s.add_pane(cx));
        look(cx, "deux fils et un brouillon");
        app.store.update(cx, |s, cx| s.set_layout(Layout::One, cx));
        app.context(cx);
        for tab in [ReviewTab::Changes, ReviewTab::Files] {
            let name = format!("contexte {tab:?}");
            cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.show(FIRST, tab, cx)));
            look(cx, &name);
        }
        app.context(cx);
        app.store.update(cx, |s, cx| s.new_session(None, cx));
        look(cx, "accueil");
        app.store.update(cx, |s, cx| s.open_settings(None, cx));
        look(cx, "réglages");
        assert!(here(&app, cx, "settings-nav-defaults"), "{template:?} : la vraie page, pas son emplacement vide");
        app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    }
    assert_eq!(found, Vec::<String>::new());
}

/// L'infobulle d'un bouton se tait quand il est ouvert : elle recouvrirait ce qu'il ouvre.
#[gpui_kit::test]
fn an_open_button_keeps_its_tooltip_quiet(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    // Un titre coupé : son infobulle dit le titre entier.
    app.store.update(cx, |s, cx| {
        let first = s.logs.get_mut(FIRST).unwrap().entries.iter_mut().find(|e| e.role == inser_agents::harness::Role::User).unwrap();
        first.content = vec![inser_agents::harness::Block::text("crée moi un dossier hono-api-ecommerce et crée moi derrière une api ecommerce de production")];
        cx.notify();
    });
    // Les aplats de la couleur des surfaces posées : menus et infobulles.
    let raised = |cx: &mut TestAppContext, over: &str| {
        hover(&app, cx, "agents-search");
        hover(&app, cx, over);
        let count = |cx: &mut TestAppContext| {
            cx.update_window(app.window, |_, w, cx| {
                let raised: gpui_kit::Background = inser_ui::TokensExt::tokens(cx).raised.into();
                w.painted_quads().iter().filter(|q| q.background == raised).count()
            })
            .unwrap()
        };
        let before = count(cx);
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        app.settle(cx);
        (before, count(cx))
    };
    for (template, button) in [(Template::Studio, "agents-filter"), (Template::Studio, "pane-0-more"), (Template::Classic, "agents-filter")] {
        set_template(&app, cx, template);
        let (before, after) = raised(cx, button);
        assert!(after > before, "{button}, fermé : son infobulle");
        click(&app, cx, button);
        let (before, after) = raised(cx, button);
        assert_eq!(after, before, "{button}, ouvert : pas d'infobulle");
        click(&app, cx, button);
    }
}

/// Barre latérale repliée : la barre de titre reprend sa ligne, aucun volet ne passe dessous.
#[gpui_kit::test]
fn studio_gives_the_title_bar_its_row_back_when_the_sidebar_folds(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| s.toggle_nav(cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(!crate::view::bar_joined(app.store.read(cx), 1296., cx));
        let pane = w.find("pane-0").bounds();
        assert_eq!((pane.top(), pane.left()), (px(crate::view::bar_height(cx)), px(GAP)));
    })
    .unwrap();
}

/// Sous macOS, la barre de titre tient sur la ligne du titre du fil, et la recherche est à la hauteur
/// de celle de T3 Code.
#[gpui_kit::test]
fn studio_title_bar_and_pane_header_share_one_line(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    cx.update_window(app.window, |_, w, cx| {
        if crate::view::bar_floats(cx) {
            assert_eq!(w.find("pane-0-more").bounds().center().y, px(crate::view::bar_center(cx)));
            assert_eq!(w.find("agents-search").bounds().center().y, px(76.));
        }
    })
    .unwrap();
}

/// L'échelle des contrôles : recherche de 32 px, commandes d'en-tête de 24, même colonne à gauche et à
/// droite de la barre latérale, en-tête de volet à la hauteur des onglets voisins.
#[gpui_kit::test]
fn studio_controls_follow_one_scale(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    let card = gpui_kit::SharedString::from(format!("agents-session-card-{FIRST}"));
    let heights = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, w, _| (w.find(card.clone()).bounds().size.height, w.find("agents-search").bounds().size.height)).unwrap()
    };
    let classic = heights(cx);
    set_template(&app, cx, Template::Studio);
    cx.update_window(app.window, |_, w, _| {
        let (search, new, card) = (w.find("agents-search").bounds(), w.find("agents-nav-new").bounds(), w.find(card.clone()).bounds());
        // La recherche et « Nouvelle session » sur une ligne, comme T3 Code.
        assert_eq!((search.size.height, new.size), (px(32.), gpui_kit::size(px(28.), px(28.))));
        assert_eq!(search.center().y, new.center().y);
        assert_eq!(w.find("pane-0-more").bounds().size.height, px(24.));
        // Une carte de trois lignes, à 8 px des deux bords.
        assert_eq!((card.size.height, card.left(), card.right()), (px(78.), search.left(), new.right()));
        assert_eq!(card.left(), px(8.));
        // Le compositeur vide tient sur une ligne, ses commandes sur le cran des en-têtes.
        assert_eq!(w.find("composer-send").bounds().size, gpui_kit::size(px(24.), px(24.)));
        assert!(w.find("composer-field").bounds().size.height <= px(44.));
    })
    .unwrap();
    set_template(&app, cx, Template::Classic);
    assert_eq!(heights(cx), classic);
    assert_eq!(classic.1, px(30.));
}

/// BL-01 · En Studio la barre occupe 256 px, marge et poignée comprises. La fiche
/// reste automatique à 1 296 et 1 300 px, sans déplacer le seuil de Classique.
#[gpui_kit::test]
fn studio_sidebar_and_session_panel_follow_the_template_until_resized(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    let check = |cx: &mut TestAppContext, start: f32, threshold: f32| {
        for width in [1300., 1296., threshold - 1., threshold] {
            app.resize(cx, width, 838.);
            assert_eq!(app.check(cx, &[FIRST], width >= threshold, false), px(width - (threshold - 1012.)));
            cx.update_window(app.window, |_, w, _| {
                assert_eq!(w.find("pane-0").bounds().left(), px(start));
            }).unwrap();
        }
    };
    set_template(&app, cx, Template::Studio);
    check(cx, 256., 1276.);
    set_template(&app, cx, Template::Classic);
    check(cx, 242., 1268.);
    // Même la largeur de départ historique, choisie explicitement, reste une préférence.
    app.store.update(cx, |s, cx| s.set_nav_width(224., cx));
    set_template(&app, cx, Template::Studio);
    check(cx, 236., 1256.);
}

/// À la taille minimale, fil et colonne de revue tiennent entre les marges de 6 px.
#[gpui_kit::test]
fn studio_fits_the_smallest_window_with_the_context_panel(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 720., 480.);
    set_template(&app, cx, Template::Studio);
    app.type_draft(cx, FIRST);
    app.context(cx);
    app.check(cx, &[FIRST], false, true);
    cx.update_window(app.window, |_, w, _| {
        let (pane, review) = (w.find("pane-0").bounds(), w.find("agents-context").bounds());
        assert_eq!(review.right(), px(720. - GAP));
        assert_eq!(pane.left(), px(GAP));
        assert!(pane.right() <= review.left() + px(GAP) && pane.bottom() <= px(480. - GAP));
    })
    .unwrap();
    app.context(cx);
    app.check_draft(cx, FIRST);
}

/// Studio, rangé par projet.
fn set_tree(app: &Fixture, cx: &mut TestAppContext) {
    set_template(app, cx, Template::Studio);
    app.store.update(cx, |s, cx| s.set_session_grouping(inser_agents::session_list::Grouping::Project, cx));
    app.settle(cx);
}

/// Classer la session à l'écran passe à la suivante ; sa section, repliée, la cache et se souvient de
/// son pli ; une recherche la retrouve ; « Annuler » la rend.
#[gpui_kit::test]
fn studio_settles_the_open_session_and_moves_on(cx: &mut TestAppContext) {
    use inser_agents::inbox::{SHELVES_KEY, Shelf};
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    app.settle(cx);
    hover(&app, cx, card(FIRST));
    click(&app, cx, format!("agents-session-settle-{FIRST}"));
    assert!(!here(&app, cx, card(FIRST)), "rangée");
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert!(s.catalog[FIRST].settled.is_some());
        assert!(!s.shown_panes().iter().any(|id| id == FIRST), "le volet est passé à la suivante");
        assert!(s.undo.is_some());
    });
    click(&app, cx, "agents-shelf-settled");
    assert!(here(&app, cx, card(FIRST)));
    cx.update(|cx| {
        let kept: Vec<Shelf> = inser_agents::session_list::parse_kept(&inser_agents::persist::storage(cx).get_json(SHELVES_KEY));
        assert_eq!(kept, [Shelf::Settled]);
    });
    click(&app, cx, "agents-shelf-settled");
    assert!(!here(&app, cx, card(FIRST)));
    app.store.update(cx, |s, cx| s.set_session_query(s.title_of(FIRST), cx));
    app.settle(cx);
    assert!(here(&app, cx, card(FIRST)));
    app.store.update(cx, |s, cx| s.set_session_query(String::new(), cx));
    app.store.update(cx, |s, cx| assert!(s.undo_arrange(cx)));
    app.settle(cx);
    assert!(here(&app, cx, card(FIRST)));
    cx.update(|cx| assert!(app.store.read(cx).catalog.get(FIRST).is_none_or(|e| e.settled.is_none())));
}

/// Au survol, « Reporter » et « Classer » remplacent l'état ; une session qui attend une réponse n'a
/// ni l'un ni l'autre, une session qui travaille ne peut que se reporter.
#[gpui_kit::test]
fn studio_row_commands_follow_the_state(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    let (settle, snooze) = (|id: &str| format!("agents-session-settle-{id}"), |id: &str| format!("agents-session-snooze-{id}"));
    idle(&app, cx, &[FIRST, SECOND]);
    assert!(!here(&app, cx, settle(FIRST)), "sans le pointeur, rien");
    hover(&app, cx, card(FIRST));
    assert!(here(&app, cx, settle(FIRST)) && here(&app, cx, snooze(FIRST)));
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Running;
        s.open_session(FIRST, false, cx);
    });
    app.settle(cx);
    // Elle est passée dans « En cours », où la session ouverte reste visible.
    hover(&app, cx, card(FIRST));
    assert!(here(&app, cx, snooze(FIRST)) && !here(&app, cx, settle(FIRST)));
    click(&app, cx, snooze(FIRST));
    assert!(here(&app, cx, "menu"));
    press(&app, cx, "enter");
    cx.update(|cx| assert!(app.store.read(cx).catalog[FIRST].snoozed.is_some()));
}

fn drag_card_to(app: &Fixture, cx: &mut TestAppContext, id: &str, target: &str, edge: f32) {
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        let start = w.find(ElementId::Name(card(id).into())).bounds().center();
        let dest = w.find(ElementId::Name(target.to_owned().into())).bounds();
        let end = gpui_kit::point(dest.center().x, dest.top() + dest.size.height * edge);
        w.drag(start, end, cx);
    }).unwrap();
    app.settle(cx);
    cx.read(|cx| assert!(!cx.has_active_drag()));
}

#[gpui_kit::test]
fn studio_glisser_vers_classees_passe_a_la_suivante_et_s_annule(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    drag_card_to(&app, cx, FIRST, "agents-shelf-settled", 0.5);
    app.store.update(cx, |s, cx| {
        assert!(s.catalog.get(FIRST).is_some_and(|e| e.settled.is_some()), "dépôt sur Classées");
        assert!(!s.shown_panes().iter().any(|id| id == FIRST));
        assert!(s.undo_arrange(cx));
        assert!(s.catalog.get(FIRST).is_none_or(|e| e.settled.is_none()));
    });
    app.settle(cx);
    assert!(here(&app, cx, card(FIRST)));
}

#[gpui_kit::test]
fn studio_glisser_reordonne_les_cartes_sans_changer_le_volet(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    click(&app, cx, card(FIRST));
    let focus = cx.update_window(app.window, |_, w, cx| w.focused(cx).expect("la liste a le clavier")).unwrap();
    let first_above = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| {
        w.find(ElementId::Name(card(FIRST).into())).bounds().top() < w.find(ElementId::Name(card(SECOND).into())).bounds().top()
    }).unwrap();
    let before = first_above(cx);
    drag_card_to(&app, cx, FIRST, &card(SECOND), if before { 0.75 } else { 0.25 });
    assert_ne!(first_above(cx), before, "la carte doit changer de place");
    cx.update_window(app.window, |_, w, _| assert!(focus.is_focused(w), "le dépôt garde le focus")).unwrap();
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
}

#[gpui_kit::test]
fn studio_glisser_cree_la_premiere_epingle_et_retire_la_derniere(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| {
        for id in s.tasks.keys().filter(|id| id.as_str() != FIRST) {
            s.catalog = inser_agents::catalog::set_archived(&s.catalog, id, Some(inser_agents::now_ms()));
        }
        cx.notify();
    });
    idle(&app, cx, &[FIRST]);
    drag_card_to(&app, cx, FIRST, &card(FIRST), 0.05);
    cx.read(|cx| assert!(app.store.read(cx).catalog[FIRST].pinned));
    drag_card_to(&app, cx, FIRST, &card(FIRST), 0.95);
    cx.read(|cx| assert!(!app.store.read(cx).catalog[FIRST].pinned));
}

#[gpui_kit::test]
fn studio_glisser_montre_la_position_et_s_annule_au_changement_de_profil(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, VisualTestContext, point};
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    let mut scene = VisualTestContext::from_window(app.window, cx);
    let (from, to) = scene.update(|w, _| {
        let row = |id| w.find(ElementId::Name(card(id).into())).bounds();
        let (from, over) = (row(FIRST).center(), row(SECOND));
        let edge = if from.y < over.top() { 0.75 } else { 0.25 };
        (from, point(over.center().x, over.top() + over.size.height * edge))
    });
    scene.simulate_mouse_down(from, MouseButton::Left, Default::default());
    scene.simulate_mouse_move(to, MouseButton::Left, Default::default());
    scene.run_until_parked();
    scene.update(|w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("agents-inbox-insert").label(), Some("Move here"));
    });
    app.store.update(cx, |s, _| s.epoch += 1);
    scene.simulate_mouse_up(to, MouseButton::Left, Default::default());
    app.settle(cx);
    assert!(!here(&app, cx, "agents-inbox-insert"));
    cx.read(|cx| assert!(app.store.read(cx).catalog[FIRST].card_order.is_none()));
}

#[gpui_kit::test]
fn studio_glisser_epingle_reordonne_et_desepingle(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND, RUNNING]);
    app.store.update(cx, |s, cx| s.pin_session(SECOND, true, cx));
    app.settle(cx);
    drag_card_to(&app, cx, FIRST, &card(SECOND), 0.25);
    cx.read(|cx| assert!(app.store.read(cx).catalog[FIRST].pinned));
    drag_card_to(&app, cx, FIRST, &card(SECOND), 0.75);
    cx.update_window(app.window, |_, w, _| {
        let top = |id| w.find(ElementId::Name(card(id).into())).bounds().top();
        assert!(top(SECOND) < top(FIRST));
    }).unwrap();
    drag_card_to(&app, cx, FIRST, &card(RUNNING), 0.25);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert!(!s.catalog[FIRST].pinned);
        assert!(s.catalog[SECOND].pinned);
        assert_eq!(s.shown_panes(), [FIRST]);
    });
}

#[gpui_kit::test]
fn studio_glisser_refuse_de_classer_un_tour_en_cours(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Running;
        cx.notify();
    });
    app.settle(cx);
    drag_card_to(&app, cx, FIRST, "agents-shelf-settled", 0.5);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert!(s.catalog[FIRST].settled.is_none());
        assert!(s.undo.is_none());
        assert_eq!(s.shown_panes(), [FIRST]);
    });
}

#[gpui_kit::test]
fn studio_glisser_refuse_de_classer_une_demande_en_attente(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, RUNNING]);
    app.demande_en_attente(cx);
    drag_card_to(&app, cx, RUNNING, "agents-shelf-settled", 0.5);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert!(s.waiting(RUNNING));
        assert!(s.catalog[RUNNING].settled.is_none());
        assert!(s.undo.is_none());
    });
}

#[gpui_kit::test]
fn studio_glisser_une_carte_deja_classee_ne_la_classe_pas_deux_fois(cx: &mut TestAppContext) {
    use inser_agents::inbox::Shelf;
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    let before = app.store.update(cx, |s, cx| {
        s.settle_sessions(&[SECOND.into()], cx);
        if !s.open_shelves.contains(&Shelf::Settled) {
            s.toggle_shelf(Shelf::Settled, cx);
        }
        s.catalog[SECOND].settled.unwrap()
    });
    app.settle(cx);
    drag_card_to(&app, cx, SECOND, "agents-shelf-settled", 0.5);
    app.store.update(cx, |s, cx| {
        assert_eq!(s.catalog[SECOND].settled, Some(before));
        assert!(s.undo_arrange(cx));
        assert!(s.catalog[SECOND].settled.is_none());
    });
}

fn open_custom_snooze(app: &Fixture, cx: &mut TestAppContext, label: &str) {
    hover(app, cx, card(FIRST));
    open_custom_snooze_for(app, cx, FIRST, label);
}

fn open_custom_snooze_for(app: &Fixture, cx: &mut TestAppContext, id: &str, label: &str) {
    click(app, cx, format!("agents-session-snooze-{id}"));
    let choice = cx.update_window(app.window, |_, w, _| {
        (0..10).map(|i| format!("menu-top-{i}")).find(|id| w.try_find(id.clone()).is_some_and(|e| e.label() == Some(label)))
    }).unwrap().expect("report libre");
    click(app, cx, choice);
    assert!(here(app, cx, "agents-snooze-dialog"));
    assert!(!here(app, cx, "agents-snooze-error"));
}

fn clock_on_second(cx: &mut TestAppContext, select_all: bool) -> Fixture {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    click(&app, cx, card(FIRST));
    if select_all {
        press(&app, cx, "ctrl-a");
        cx.update_window(app.window, |_, w, _| {
            for id in [FIRST, SECOND] {
                assert_eq!(w.find(card(id)).selected(), Some(true), "sélection initiale de {id}");
            }
        }).unwrap();
    }
    hover(&app, cx, card(SECOND));
    cx.executor().advance_clock(std::time::Duration::from_millis(900));
    app.settle(cx);
    open_custom_snooze_for(&app, cx, SECOND, inser_core::i18n::tr("Custom…", "Personnaliser…"));
    click(&app, cx, "agents-snooze-calendar");
    assert!(here(&app, cx, "calendar-next"));
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "calendar-next"));
    assert!(here(&app, cx, "agents-snooze-dialog"));
    app
}

#[gpui_kit::test]
fn dev_ins_289_apres_le_calendrier_maj_f10_vise_la_carte_de_l_horloge(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let app = clock_on_second(cx, false);
        let original = cx.read(|cx| app.store.read(cx).title_of(FIRST));
        press(&app, cx, "escape");
        assert!(!here(&app, cx, "agents-snooze-dialog"));
        press(&app, cx, "shift-f10");
        let rename = cx.update_window(app.window, |_, w, _| {
            (0..20).map(|i| format!("menu-top-{i}"))
                .find(|id| w.try_find(id.clone()).is_some_and(|item| item.label() == Some("Renommer…")))
        }).unwrap().expect("menu de session");
        click(&app, cx, rename);
        cx.update_window(app.window, |_, w, cx| {
            let field = w.find("agents-session-rename").bounds();
            assert!(w.find(card(SECOND)).bounds().contains(&field.center()), "renommage sur la seconde carte");
            w.input("Verger du sud", cx);
        }).unwrap();
        press(&app, cx, "enter");
        cx.read(|cx| {
            let s = app.store.read(cx);
            assert_eq!(s.shown_panes(), [FIRST]);
            assert_eq!(s.title_of(FIRST), original);
            assert_eq!(s.title_of(SECOND), "Verger du sud");
            assert!(s.catalog[SECOND].snoozed.is_none());
        });
    });
}

#[gpui_kit::test]
fn dev_ins_289_f2_apres_l_horloge_garde_la_selection_et_le_fil_actif(cx: &mut TestAppContext) {
    let app = clock_on_second(cx, true);
    press(&app, cx, "escape");
    press(&app, cx, "f2");
    cx.update_window(app.window, |_, w, _| {
        let field = w.find("agents-session-rename").bounds();
        assert!(w.find(card(SECOND)).bounds().contains(&field.center()), "F2 sur la seconde carte");
        for id in [FIRST, SECOND] {
            assert_eq!(w.find(card(id)).selected(), Some(true), "sélection conservée de {id}");
        }
    }).unwrap();
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
}

#[gpui_kit::test]
fn dev_ins_289_la_carte_archivee_ne_reporte_pas_le_clavier_sur_le_fil_ouvert(cx: &mut TestAppContext) {
    let app = clock_on_second(cx, false);
    app.store.update(cx, |s, cx| {
        s.catalog = inser_agents::catalog::set_archived(&s.catalog, SECOND, Some(inser_agents::now_ms()));
        cx.notify();
    });
    app.settle(cx);
    assert!(!here(&app, cx, card(SECOND)));
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-snooze-dialog"));
    press(&app, cx, "shift-f10");
    assert!(!here(&app, cx, "menu"), "pas de menu sur une autre carte");
    press(&app, cx, "f2");
    assert!(!here(&app, cx, "agents-session-rename"));
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
}

#[gpui_kit::test]
fn studio_report_libre_valide_la_date_et_l_heure_au_clavier(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    app.settle(cx);
    open_custom_snooze(&app, cx, "Custom…");
    let replace = |cx: &mut TestAppContext, text: &str| {
        press(&app, cx, "ctrl-a");
        cx.update_window(app.window, |_, w, cx| w.input(text, cx)).unwrap();
        app.settle(cx);
    };
    replace(cx, "2096-02-31");
    press(&app, cx, "enter");
    assert!(here(&app, cx, "agents-snooze-error"));
    replace(cx, "2096-02-29");
    press(&app, cx, "tab");
    replace(cx, "25:00");
    press(&app, cx, "enter");
    assert!(here(&app, cx, "agents-snooze-error"));
    replace(cx, "13:47");
    press(&app, cx, "enter");
    assert!(!here(&app, cx, "agents-snooze-dialog"));
    let until = inser_agents::inbox::custom_snooze("2096-02-29", "13:47", inser_agents::now_ms()).unwrap();
    app.store.update(cx, |s, cx| {
        assert_eq!(s.catalog[FIRST].snoozed, Some(until));
        assert!(!s.shown_panes().iter().any(|id| id == FIRST));
        assert!(s.undo_arrange(cx));
        assert!(s.catalog.get(FIRST).is_none_or(|e| e.snoozed.is_none()));
    });
}

#[gpui_kit::test]
fn studio_report_par_duree_refuse_zero_et_change_d_unite(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    open_custom_snooze(&app, cx, "Custom…");
    click(&app, cx, "agents-snooze-mode-duration");
    assert!(here(&app, cx, "agents-snooze-amount"));
    press(&app, cx, "ctrl-a");
    cx.update_window(app.window, |_, w, cx| w.input("0", cx)).unwrap();
    press(&app, cx, "enter");
    assert!(here(&app, cx, "agents-snooze-error"));
    click(&app, cx, "agents-snooze-more");
    click(&app, cx, "agents-snooze-more");
    click(&app, cx, "agents-snooze-less");
    click(&app, cx, "agents-snooze-minutes");
    let before = inser_agents::now_ms();
    click(&app, cx, "agents-snooze-submit");
    assert!(!here(&app, cx, "agents-snooze-dialog"));
    let until = cx.read(|cx| app.store.read(cx).catalog[FIRST].snoozed.unwrap());
    assert!((before + 60_000..=inser_agents::now_ms() + 60_000).contains(&until));
}

#[gpui_kit::test]
fn studio_report_au_calendrier_en_francais(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let app = Fixture::new(cx, 1296., 838.);
        set_template(&app, cx, Template::Studio);
        idle(&app, cx, &[FIRST, SECOND]);
        open_custom_snooze(&app, cx, "Personnaliser…");
        press(&app, cx, "ctrl-a");
        cx.update_window(app.window, |_, w, cx| w.input("29/02/2096", cx)).unwrap();
        click(&app, cx, "agents-snooze-calendar");
        assert!(here(&app, cx, "calendar-next"));
        press(&app, cx, "escape");
        assert!(here(&app, cx, "agents-snooze-dialog"));
        assert!(!here(&app, cx, "calendar-next"));
        click(&app, cx, "agents-snooze-calendar");
        click(&app, cx, "calendar-next");
        let day = (0..6).map(|i| format!("calendar-2096-03-15-0-{i}"))
            .find(|key| here(&app, cx, key.clone())).expect("le mois suivant");
        click(&app, cx, day);
        assert!(!here(&app, cx, "calendar-next"));
        press(&app, cx, "ctrl-a");
        cx.update_window(app.window, |_, w, cx| w.input("16:14", cx)).unwrap();
        press(&app, cx, "enter");
        let until = inser_agents::inbox::custom_snooze("15/03/2096", "16:14", inser_agents::now_ms()).unwrap();
        cx.read(|cx| assert_eq!(app.store.read(cx).catalog[FIRST].snoozed, Some(until)));
    });
}

#[gpui_kit::test]
fn studio_report_libre_ne_concerne_pas_un_autre_profil_au_meme_identifiant(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    open_custom_snooze(&app, cx, "Custom…");
    app.store.update(cx, |s, cx| {
        s.epoch += 1;
        cx.notify();
    });
    app.settle(cx);
    press(&app, cx, "enter");
    cx.read(|cx| assert!(app.store.read(cx).catalog[FIRST].snoozed.is_none()));
    assert!(here(&app, cx, "agents-snooze-error"));
}

#[gpui_kit::test]
fn studio_report_libre_ne_deplace_pas_une_session_archivee_entre_temps(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    idle(&app, cx, &[FIRST, SECOND]);
    open_custom_snooze(&app, cx, "Custom…");
    app.store.update(cx, |s, cx| {
        s.catalog = inser_agents::catalog::set_archived(&s.catalog, FIRST, Some(inser_agents::now_ms()));
        cx.notify();
    });
    app.settle(cx);
    assert!(here(&app, cx, "agents-snooze-error"));
    press(&app, cx, "enter");
    assert!(here(&app, cx, "agents-snooze-dialog"));
    click(&app, cx, "agents-snooze-cancel");
    assert!(!here(&app, cx, "agents-snooze-dialog"));
    cx.update(|cx| assert!(app.store.read(cx).catalog[FIRST].snoozed.is_none()));
}

#[gpui_kit::test]
fn studio_report_libre_en_francais_annule_et_valide_le_choix_initial(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let app = Fixture::new(cx, 1296., 838.);
        set_template(&app, cx, Template::Studio);
        idle(&app, cx, &[FIRST, SECOND]);
        open_custom_snooze(&app, cx, "Personnaliser…");
        press(&app, cx, "escape");
        assert!(!here(&app, cx, "agents-snooze-dialog"));
        cx.update(|cx| assert!(app.store.read(cx).catalog.get(FIRST).is_none_or(|e| e.snoozed.is_none())));
        let expected = || {
            let (date, time) = inser_agents::inbox::snooze_default();
            inser_agents::inbox::custom_snooze(&date, &time, inser_agents::now_ms()).unwrap()
        };
        let before = expected();
        open_custom_snooze(&app, cx, "Personnaliser…");
        let after = expected();
        click(&app, cx, "agents-snooze-submit");
        let until = cx.read(|cx| app.store.read(cx).catalog[FIRST].snoozed.unwrap());
        assert!([before, after].contains(&until), "la minute peut changer à l’ouverture");
    });
}

/// La fiche au survol s'ouvre à droite de la ligne après un temps, et part avec le pointeur.
#[gpui_kit::test]
fn studio_hover_opens_the_details(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    hover(&app, cx, card(FIRST));
    cx.executor().advance_clock(std::time::Duration::from_millis(700));
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        let (row, details) = (w.find(ElementId::Name(card(FIRST).into())).bounds(), w.find("agents-session-details").bounds());
        assert_eq!((details.left(), details.top()), (row.right() + px(4.), row.top()));
    })
    .unwrap();
    hover(&app, cx, "agents-search");
    assert!(!here(&app, cx, "agents-session-details"));
}

/// Avant la réponse du harness, la liste vide ne dit rien ; ensuite, elle propose d'ajouter un projet.
#[gpui_kit::test]
fn studio_empty_list_waits_for_the_harness(cx: &mut TestAppContext) {
    use inser_agents::store::HarnessLink;
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    let ready = app.store.update(cx, |s, cx| {
        s.tasks.clear();
        s.projects.clear();
        cx.notify();
        std::mem::replace(&mut s.link, HarnessLink::Connecting { attempt: 1 })
    });
    app.settle(cx);
    assert!(!here(&app, cx, "agents-list-empty"));
    app.store.update(cx, |s, cx| {
        s.link = ready;
        cx.notify();
    });
    app.settle(cx);
    assert!(here(&app, cx, "agents-list-empty") && here(&app, cx, "agents-list-add-project"));
}

/// La recherche se fait au clavier sans quitter le champ : ↓ choisit, Entrée ouvre. Une conversation
/// qui en parle montre l'extrait ; vidée, la recherche revient dans l'historique, qu'un clic reprend.
#[gpui_kit::test]
fn studio_search_opens_from_the_keyboard_and_remembers(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| {
        for (id, title, text) in [(FIRST, "Papaye", "rien"), (SECOND, "Autre", "Il reste une papaye mûre")] {
            s.rename_session(id, Some(title), cx);
            s.logs.get_mut(id).unwrap().entries[0].content = vec![inser_agents::harness::Block::text(text)];
        }
    });
    app.settle(cx);
    click(&app, cx, "agents-search");
    cx.update_window(app.window, |_, w, cx| w.input("papaye", cx)).unwrap();
    app.settle(cx);
    assert!(here(&app, cx, card(FIRST)) && here(&app, cx, card(SECOND)));
    let top = |cx: &mut TestAppContext, id: &str| cx.update_window(app.window, |_, w, _| w.find(ElementId::Name(card(id).into())).bounds()).unwrap();
    let (named, told) = (top(cx, FIRST), top(cx, SECOND));
    assert!(named.top() < told.top() && named.size.height < told.size.height, "le titre d'abord, l'extrait dessous");
    press(&app, cx, "down");
    press(&app, cx, "enter");
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert!(s.shown_panes().iter().any(|id| id == SECOND));
        assert_eq!(s.recent_searches, ["papaye"]);
    });
    check_search_hit(app.window, cx, 1);
    click(&app, cx, "agents-search-clear");
    assert!(here(&app, cx, "agents-recent-search-0") && !here(&app, cx, card(FIRST)));
    click(&app, cx, "agents-recent-search-0");
    cx.update(|cx| assert_eq!(app.store.read(cx).session_query, "papaye"));
    click(&app, cx, "agents-search-clear");
    // Échap ferme l'historique et rend la liste ; revenir dans le champ le rouvre.
    press(&app, cx, "escape");
    assert!(!here(&app, cx, "agents-recent-search-0") && here(&app, cx, card(FIRST)));
    click(&app, cx, "agents-search");
    click(&app, cx, "agents-recent-clear");
    assert!(!here(&app, cx, "agents-recent-search-0") && here(&app, cx, card(FIRST)));
}

fn render_search_opening(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

fn check_search_hit(window: AnyWindowHandle, cx: &mut TestAppContext, count: usize) {
    render_search_opening(window, cx);
    cx.update_window(window, |_, w, _| {
        assert!(w.try_find("find-bar").is_some_and(|b| b.visible()), "la recherche du fil doit montrer le passage");
        assert_eq!(w.find("find-count").label(), Some(inser_agents::thread::find::counter(0, count).as_str()));
        assert!(w.context_stack().iter().any(|c| c.contains(inser_agents_ui::thread::find_bar::KEY_CONTEXT)));
    }).unwrap();
}

fn search_framboise(cx: &mut TestAppContext, palette: bool, mouse: bool) {
    use inser_agents::harness::{Block, Role};
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.fall_back(cx);
    app.store.update(cx, |s, cx| {
        s.rename_session(SECOND, Some("Fruits"), cx);
        let entries = &mut s.logs.get_mut(SECOND).unwrap().entries;
        let mut question = entries[0].clone();
        question.role = Role::User;
        question.content = vec![Block::text("Le mot est FRAMBOISE. Répète FRAMBOISE.")];
        let mut response = question.clone();
        response.role = Role::Assistant;
        response.seq += 1;
        response.content = vec![Block::text("FRAMBOISE")];
        *entries = vec![question, response];
        s.open_session(if mouse { SECOND } else { FIRST }, false, cx);
    });
    app.settle(cx);
    if palette {
        click(&app, cx, "composer-field");
        touche(app.window, cx, "ctrl-k");
        app.settle(cx);
        assert!(here(&app, cx, "agents-palette"));
    } else {
        click(&app, cx, "agents-search");
    }
    cx.update_window(app.window, |_, w, cx| w.input("framboise", cx)).unwrap();
    app.settle(cx);
    if palette {
        cx.update_window(app.window, |_, w, _| {
            let line = w.find(("agents-palette-excerpt", 0usize));
            assert!(line.visible() && line.label().is_some_and(|s| s.ends_with("FRAMBOISE")));
        }).unwrap();
    }
    if mouse && palette {
        cx.update_window(app.window, |_, w, cx| w.click(("agents-palette-row", 0usize), cx)).unwrap();
    } else if mouse {
        click(&app, cx, card(SECOND));
    } else {
        press(&app, cx, "enter");
    }
    render_search_opening(app.window, cx);
    cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("find-bar").is_some_and(|b| b.visible()), "le résultat de contenu a perdu sa recherche");
        assert_eq!(w.find("find-count").label(), Some(inser_agents::thread::find::counter(2, 3).as_str()), "viser la réponse affichée");
    }).unwrap();
    press(&app, cx, "enter");
    check_search_hit(app.window, cx, 3);
}

#[gpui_kit::test]
fn dev_ins_186_extrait_recent_par_entree(cx: &mut TestAppContext) {
    search_framboise(cx, false, false);
}

#[gpui_kit::test]
fn dev_ins_186_extrait_recent_par_clic(cx: &mut TestAppContext) {
    search_framboise(cx, false, true);
}

#[gpui_kit::test]
fn dev_ins_186_extrait_palette_par_entree(cx: &mut TestAppContext) {
    search_framboise(cx, true, false);
}

#[gpui_kit::test]
fn dev_ins_186_extrait_palette_par_clic(cx: &mut TestAppContext) {
    search_framboise(cx, true, true);
}

/// Un fil déjà au repos n'a pas d'animation à jouer. La recherche doit y arriver dès
/// l'ouverture, sans devoir simuler une autre image ou agir sur la fenêtre.
#[gpui_kit::test]
fn studio_search_on_an_idle_open_thread_needs_no_animation(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.fall_back(cx);
    app.store.update(cx, |s, cx| {
        s.rename_session(SECOND, Some("Fruits"), cx);
        s.logs.get_mut(SECOND).unwrap().entries[0].content = vec![inser_agents::harness::Block::text("MANGUE et mangue")];
        s.open_session(SECOND, false, cx);
    });
    app.settle(cx);
    click(&app, cx, "agents-search");
    cx.update_window(app.window, |_, w, cx| w.input("MANGUE", cx)).unwrap();
    app.settle(cx);
    press(&app, cx, "enter");
    for pass in 0..2 {
        if pass > 0 {
            press(&app, cx, "escape");
            click(&app, cx, card(SECOND));
        }
        assert!(here(&app, cx, "find-bar"));
        cx.update_window(app.window, |_, w, _| {
            assert_eq!(w.find("find-count").label(), Some(inser_agents::thread::find::counter(0, 2).as_str()));
            assert!(w.context_stack().iter().any(|c| c.contains(inser_agents_ui::thread::find_bar::KEY_CONTEXT)));
        }).unwrap();
    }
}

/// Le titre reste une simple ouverture. Un passage, même dans un autre onglet, donne le
/// clavier à la recherche de son fil et remplace le terme précédent de ce seul fil.
#[gpui_kit::test]
fn studio_search_click_targets_the_content_window(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| {
        s.rename_session(FIRST, Some("Papaye"), cx);
        s.rename_session(SECOND, Some("Autre"), cx);
        s.logs.get_mut(SECOND).unwrap().entries[0].content = vec![inser_agents::harness::Block::text("Papaye, papaye mûre")];
    });
    app.settle(cx);
    let other = detacher_en_petit(&app, cx, SECOND);
    click(&app, cx, "agents-search");
    cx.update_window(app.window, |_, w, cx| w.input("papaye", cx)).unwrap();
    app.settle(cx);
    click(&app, cx, card(FIRST));
    render_search_opening(app.window, cx);
    assert!(!here(&app, cx, "find-bar"));
    click(&app, cx, card(SECOND));
    check_search_hit(other, cx, 2);
    assert!(!here(&app, cx, "find-bar"));
    click(&app, cx, "agents-search-clear");
    cx.update_window(app.window, |_, w, cx| w.input("mure", cx)).unwrap();
    app.settle(cx);
    click(&app, cx, card(SECOND));
    check_search_hit(other, cx, 1);
    // Deux mots dans un autre ordre : garder le premier mot en gras de l'extrait.
    click(&app, cx, "agents-search-clear");
    cx.update_window(app.window, |_, w, cx| w.input("mure papaye", cx)).unwrap();
    app.settle(cx);
    click(&app, cx, card(SECOND));
    check_search_hit(other, cx, 2);
    assert!(!here(&app, cx, "find-bar"));
}

/// Une autre ouverture avant le dessin annule le saut, même si les deux volets restent visibles.
#[gpui_kit::test]
fn studio_search_does_not_follow_a_late_switch(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    app.store.update(cx, |s, cx| {
        s.rename_session(FIRST, Some("Papaye"), cx);
        s.rename_session(SECOND, Some("Autre"), cx);
        s.logs.get_mut(SECOND).unwrap().entries[0].content = vec![inser_agents::harness::Block::text("Papaye fraîche")];
        s.open_session(SECOND, true, cx);
    });
    app.settle(cx);
    click(&app, cx, "agents-search");
    cx.update_window(app.window, |_, w, cx| w.input("papaye", cx)).unwrap();
    app.settle(cx);
    // Changer de volet dans le même événement, avant le traitement différé de l'ouverture.
    cx.update(|cx| {
        app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
        let store = app.store.read(cx);
        let hit = inser_agents::search::ThreadVersion::read(store, SECOND).excerpt("papaye", SECOND, store.entries_of(SECOND)).unwrap();
        crate::session_windows::find_passage(SECOND, hit.passage, cx);
        app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    });
    render_search_opening(app.window, cx);
    assert!(!here(&app, cx, "find-bar"));
    click(&app, cx, card(SECOND));
    check_search_hit(app.window, cx, 1);
}

/// Le bouton des projets : un clic ne garde que ce projet, et le second clic sur le bouton referme.
#[gpui_kit::test]
fn studio_project_picker_keeps_one_project(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    let key = project_of(&app, cx, FIRST);
    click(&app, cx, "agents-filter");
    assert!(here(&app, cx, "agents-project-scope"));
    click(&app, cx, "agents-filter");
    assert!(!here(&app, cx, "agents-project-scope"));
    let row = cx.update(|cx| {
        let s = app.store.read(cx);
        let rows = crate::project_scope::scope_rows(&crate::sidebar::groups_of(s), &s.pinned_projects, "");
        rows.iter().position(|row| matches!(row, crate::project_scope::ScopeRow::Project { key: k, .. } if *k == key)).unwrap()
    });
    click(&app, cx, "agents-filter");
    click(&app, cx, format!("agents-scope-{row}"));
    assert!(!here(&app, cx, "agents-project-scope"));
    cx.update(|cx| assert_eq!(app.store.read(cx).project_filter, [key]));
    assert!(here(&app, cx, card(FIRST)) && !here(&app, cx, card(SECOND)));
}

/// Ces sessions sont au repos, sans demande en attente.
fn idle(app: &Fixture, cx: &mut TestAppContext, ids: &[&str]) {
    app.store.update(cx, |s, cx| {
        for id in ids {
            s.tasks.get_mut(*id).unwrap().state = inser_agents::harness::TaskState::Idle;
            s.cards.retain(|_, c| c.task_id != *id);
        }
        cx.notify();
    });
    app.settle(cx);
}

fn here(app: &Fixture, cx: &mut TestAppContext, id: impl Into<String>) -> bool {
    let id = ElementId::Name(id.into().into());
    cx.update_window(app.window, |_, w, _| w.try_find(id).is_some()).unwrap()
}

fn click(app: &Fixture, cx: &mut TestAppContext, id: impl Into<String>) {
    let id = ElementId::Name(id.into().into());
    cx.update_window(app.window, |_, w, cx| w.click(id, cx)).unwrap();
    app.settle(cx);
}

/// Les boutons d'une ligne n'apparaissent que sous le pointeur.
fn hover(app: &Fixture, cx: &mut TestAppContext, id: impl Into<String>) {
    let id = ElementId::Name(id.into().into());
    cx.update_window(app.window, |_, w, cx| w.hover(id, cx)).unwrap();
    app.settle(cx);
}

fn card(id: &str) -> String {
    format!("agents-session-card-{id}")
}

fn project_of(app: &Fixture, cx: &mut TestAppContext, id: &str) -> String {
    cx.update(|cx| inser_agents::search::project_key(id, &app.store.read(cx).tasks[id].repo))
}

/// L'arbre des projets : le pli cache toutes les sessions, « + » rédige dans le
/// projet, et le menu de la liste revient à la liste unique.
#[gpui_kit::test]
fn studio_project_tree_folds_and_starts_sessions(cx: &mut TestAppContext) {
    use inser_agents::session_list::{FOLDED_PROJECTS_KEY, Grouping, parse_kept};
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let key = project_of(&app, cx, FIRST);
    assert!(here(&app, cx, format!("agents-project-{key}")) && here(&app, cx, card(FIRST)));
    // Replié, un projet cache ses sessions, celle du volet comprise ; rouvert, il la rend.
    click(&app, cx, format!("agents-project-{key}"));
    assert!(!here(&app, cx, card(FIRST)));
    click(&app, cx, format!("agents-project-{key}"));
    assert!(here(&app, cx, card(FIRST)));
    let other = project_of(&app, cx, SECOND);
    assert_ne!(key, other);
    click(&app, cx, format!("agents-project-{key}"));
    click(&app, cx, format!("agents-project-{other}"));
    assert!(!here(&app, cx, card(FIRST)) && !here(&app, cx, card(SECOND)));
    // Une recherche ouvre tout, le temps de la recherche.
    app.store.update(cx, |s, cx| s.set_session_query(s.title_of(SECOND), cx));
    app.settle(cx);
    assert!(here(&app, cx, card(SECOND)));
    app.store.update(cx, |s, cx| s.set_session_query(String::new(), cx));
    app.settle(cx);
    assert!(!here(&app, cx, card(SECOND)));
    let folds = [key.clone(), other];
    cx.update(|cx| {
        assert_eq!(parse_kept::<Vec<String>>(&inser_agents::persist::storage(cx).get_json(FOLDED_PROJECTS_KEY)), folds);
    });
    // « + » : une session vierge, déjà dans ce projet, sans toucher au pli de la ligne.
    hover(&app, cx, format!("agents-project-{key}"));
    click(&app, cx, format!("agents-project-new-{key}"));
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.draft_repo.as_deref().map(|repo| inser_agents::search::project_key("brouillon", repo)), Some(key.clone()));
        assert_eq!(s.folded_projects, folds);
    });
    // Le menu de la liste ramène à la liste unique, après « Ajouter un projet » et « Grouper par projet ».
    click(&app, cx, "agents-filter");
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        for key in ["down", "down", "enter"] {
            w.press(key, cx);
        }
    })
    .unwrap();
    app.settle(cx);
    assert_eq!(cx.update(|cx| app.store.read(cx).session_grouping), Grouping::Inbox);
    assert!(here(&app, cx, "agents-shelf-settled") && !here(&app, cx, format!("agents-project-{key}")));
}

/// Le repli d'un projet glisse : à mi-course, ses sessions sont encore là, rognées ; à la fin, elles
/// sont parties. Le clavier, lui, les a déjà oubliées.
#[gpui_kit::test]
fn studio_project_slides_shut(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let (key, other) = (project_of(&app, cx, FIRST), project_of(&app, cx, SECOND));
    let top = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(app.window, |_, w, _| w.find(ElementId::Name(format!("agents-project-{key}").into())).bounds().top()).unwrap()
    };
    let (upper, lower) = if top(cx, &key) < top(cx, &other) { (key, other) } else { (other, key) };
    let open = top(cx, &lower);
    app.store.update(cx, |s, cx| s.toggle_project(&upper, cx));
    cx.run_until_parked();
    cx.update_window(app.window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.executor().advance_clock(PANEL_MOTION / 4);
    cx.run_until_parked();
    cx.update_window(app.window, |_, w, cx| w.render_frame(cx)).unwrap();
    let halfway = top(cx, &lower);
    app.settle(cx);
    let shut = top(cx, &lower);
    assert!(shut < halfway && halfway < open, "{shut:?} < {halfway:?} < {open:?}");
    // Replié, il ne reste que l'écart entre deux lignes.
    assert_eq!(shut - top(cx, &upper), px(30.));
    app.store.update(cx, |s, cx| s.toggle_project(&upper, cx));
    app.settle(cx);
    assert_eq!(top(cx, &lower), open);
}

/// Mouvement réduit : le projet se replie d'un coup, sans hauteur intermédiaire.
#[gpui_kit::test]
fn studio_project_folds_at_once_with_reduced_motion(cx: &mut TestAppContext) {
    use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    cx.update(|cx| set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx));
    app.settle(cx);
    let key = project_of(&app, cx, FIRST);
    app.store.update(cx, |s, cx| s.toggle_project(&key, cx));
    cx.run_until_parked();
    // Une seule image, sans avancer l'horloge.
    let left = cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(ElementId::Name(card(FIRST).into())).is_some()
    });
    assert!(!left.unwrap());
}

/// Une session épinglée passe au-dessus des projets sans quitter la liste, son projet garde sa
/// ligne ; une session sans projet se pose à la racine, sans dossier « Sans projet ».
#[gpui_kit::test]
fn studio_pinned_and_loose_sessions_sit_at_the_root(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let key = project_of(&app, cx, FIRST);
    let left = |cx: &mut TestAppContext, id: String| cx.update_window(app.window, |_, w, _| w.find(ElementId::Name(id.into())).bounds()).unwrap();
    assert!(!here(&app, cx, "agents-pinned-heading"));
    app.store.update(cx, |s, cx| s.pin_session(FIRST, true, cx));
    app.settle(cx);
    assert!(here(&app, cx, "agents-pinned-heading"));
    let (pinned, project) = (left(cx, card(FIRST)), left(cx, format!("agents-project-{key}")));
    assert!(pinned.bottom() < project.top());
    assert_eq!((pinned.left(), pinned.right()), (project.left(), project.right()));
    // Replier son projet ne la cache pas.
    click(&app, cx, format!("agents-project-{key}"));
    assert!(here(&app, cx, card(FIRST)));
    click(&app, cx, format!("agents-project-{key}"));
    app.store.update(cx, |s, cx| s.pin_session(FIRST, false, cx));
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().repo = String::new();
        cx.notify();
    });
    app.settle(cx);
    assert!(here(&app, cx, card(SECOND)) && !here(&app, cx, "agents-project-"));
    let (loose, project) = (left(cx, card(SECOND)), left(cx, format!("agents-project-{key}")));
    assert_eq!((loose.left(), loose.right()), (project.left(), project.right()));
}

/// Le fond de survol d'un compte tient dans la liste qui défile : ce qui en dépasse est rogné, coins
/// arrondis compris, et il ne reste qu'un rectangle.
#[gpui_kit::test]
fn usage_card_rows_stay_inside_their_list(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    hover(&app, cx, "usage-meter-chatgpt");
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        let list = w.find("usage-detail-accounts").bounds();
        let row = w.find(ElementId::NamedInteger("usage-detail-account".into(), 1)).bounds();
        assert!(row.left() >= list.left() && row.right() <= list.right(), "{row:?} dans {list:?}");
        // Le texte garde sa marge à l'intérieur du fond.
        let window = w.find_all(ElementId::NamedInteger("usage-window".into(), 0));
        assert!(window.iter().all(|line| line.bounds().left() > list.left()));
    })
    .unwrap();
}

/// L'icône de la PR suit la liaison gardée pour la session, dans la liste comme dans l'arbre ;
/// Classique reste sans elle.
#[gpui_kit::test]
fn studio_rows_show_the_known_pull_request(cx: &mut TestAppContext) {
    use inser_core::session_panel::pr_link::{LinkOrigin, PrRef, PrSnapshot};
    let app = Fixture::new(cx, 1296., 838.);
    let glyph = format!("agents-session-pr-{FIRST}");
    app.store.update(cx, |s, cx| {
        let pr = PrSnapshot {
            pr: PrRef::github("kev", "app", 148).unwrap(), title: "Barre latérale".into(), url: "https://github.com/kev/app/pull/148".into(),
            state: "OPEN".into(), is_draft: false, base_ref: "main".into(), base_sha: None, head_owner: Some("kev".into()), head_repo: Some("app".into()),
            head_ref: "feat/arbre".into(), head_sha: "a".repeat(40), observed_at_ms: 1, account: "kev".into(),
        };
        s.choose_pr(FIRST, &pr, LinkOrigin::Manual, cx).unwrap();
    });
    app.settle(cx);
    assert!(!here(&app, cx, glyph.clone()));
    set_template(&app, cx, Template::Studio);
    let label = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| w.find(ElementId::Name(glyph.clone().into())).label().map(|l| l.to_string())).unwrap();
    assert_eq!(label(cx).as_deref(), Some("PR #148 open"));
    app.store.update(cx, |s, cx| s.set_session_grouping(inser_agents::session_list::Grouping::Project, cx));
    app.settle(cx);
    assert_eq!(label(cx).as_deref(), Some("PR #148 open"));
}

/// Au démarrage, le harness rend toutes les sessions arrêtées : chacune reste sous son projet,
/// à la même place. (Elles en sortaient toutes, et le projet paraissait vide.)
#[gpui_kit::test]
fn studio_keeps_stopped_sessions_in_their_project(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let key = project_of(&app, cx, FIRST);
    let below = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, w, _| {
            let project = w.find(ElementId::Name(format!("agents-project-{key}").into())).bounds();
            w.find(ElementId::Name(card(FIRST).into())).bounds().top() - project.bottom()
        })
        .unwrap()
    };
    let before = below(cx);
    app.store.update(cx, |s, cx| {
        s.tasks.values_mut().for_each(|t| t.state = inser_agents::harness::TaskState::Closed);
        s.cards.clear();
        s.new_session(None, cx);
    });
    app.settle(cx);
    assert_eq!(below(cx), before);
    assert!(!here(&app, cx, format!("agents-project-first-{key}")));
}

/// Un projet vide garde sa place et propose sa première session ; l'épingler le met en tête, le
/// retirer l'enlève sans rien supprimer, et « Annuler » le rend.
#[gpui_kit::test]
fn studio_empty_project_starts_pins_and_leaves(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let path = "C:/Projets/tout-neuf";
    let key = inser_agents::search::path_key(path);
    app.store.update(cx, |s, cx| s.add_project(path, cx));
    app.settle(cx);
    let row = format!("agents-project-{key}");
    let top = |cx: &mut TestAppContext, id: String| cx.update_window(app.window, |_, w, _| w.find(ElementId::Name(id.into())).bounds().top()).unwrap();
    let first = format!("agents-project-{}", project_of(&app, cx, FIRST));
    assert!(top(cx, row.clone()) > top(cx, first.clone()));
    click(&app, cx, format!("agents-project-first-{key}"));
    assert_eq!(cx.update(|cx| app.store.read(cx).draft_repo.clone()).as_deref(), Some(path));
    app.store.update(cx, |s, cx| s.pin_project(&key, true, cx));
    app.settle(cx);
    assert!(top(cx, row.clone()) < top(cx, first));
    app.store.update(cx, |s, cx| s.remove_project(path, &[], cx));
    app.settle(cx);
    assert!(!here(&app, cx, row.clone()));
    assert!(cx.update(|cx| app.store.read(cx).pinned_projects.is_empty()));
}

/// Le menu d'un projet s'ouvre par « ⋯ » ; retirer un projet archive ses sessions et n'en supprime
/// aucune.
#[gpui_kit::test]
fn studio_project_menu_removes_without_deleting(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let key = project_of(&app, cx, FIRST);
    hover(&app, cx, format!("agents-project-{key}"));
    click(&app, cx, format!("agents-project-menu-{key}"));
    assert!(here(&app, cx, "menu"));
    cx.update_window(app.window, |_, w, cx| w.press("escape", cx)).unwrap();
    app.settle(cx);
    assert!(!here(&app, cx, "menu"));
    let (path, ids, total) = app.store.update(cx, |s, _| {
        s.cards.clear();
        s.tasks.values_mut().for_each(|t| t.state = inser_agents::harness::TaskState::Idle);
        let ids: Vec<String> = s.listed_tasks().into_iter().filter(|t| inser_agents::search::project_key(&t.task_id, &t.repo) == key).map(|t| t.task_id.clone()).collect();
        (s.tasks[FIRST].repo.clone(), ids, s.tasks.len())
    });
    app.store.update(cx, |s, cx| s.remove_project(&path, &ids, cx));
    app.settle(cx);
    assert!(!here(&app, cx, format!("agents-project-{key}")));
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.tasks.len(), total);
        assert!(ids.iter().all(|id| inser_agents::catalog::is_archived(&s.catalog, id)));
    });
    // « Annuler » de la notification.
    app.store.update(cx, |s, cx| ids.iter().for_each(|id| s.restore_session(id, cx)));
    app.settle(cx);
    assert!(here(&app, cx, format!("agents-project-{key}")));
}

/// « Archiver » au survol finit avec une session en un clic ; une session qui travaille ou qui
/// attend une réponse n'a pas ce bouton.
#[gpui_kit::test]
fn studio_row_archives_in_one_click(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_tree(&app, cx);
    let archive = |id: &str| format!("agents-session-archive-{id}");
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Running;
        s.tasks.get_mut(SECOND).unwrap().state = inser_agents::harness::TaskState::Idle;
        s.cards.retain(|_, c| c.task_id != SECOND);
        cx.notify();
    });
    app.settle(cx);
    assert!(!here(&app, cx, archive(FIRST)) && here(&app, cx, archive(SECOND)));
    hover(&app, cx, card(SECOND));
    click(&app, cx, archive(SECOND));
    assert!(!here(&app, cx, card(SECOND)));
    cx.update(|cx| assert!(inser_agents::catalog::is_archived(&app.store.read(cx).catalog, SECOND)));
}

/// Les branches : le trait s'arrête à la dernière famille, celui d'un coordinateur à son dernier
/// travailleur, et un travailleur sans coordinateur à l'écran se range comme les autres.
#[test]
fn branches_de_l_arbre() {
    let seen = |nested: &[bool]| crate::session_list::guides(nested).iter().map(|g| format!("{g:?}")).collect::<Vec<_>>();
    let guide = |last: bool, nested: Option<bool>, parent: bool| format!("Guide {{ last: {last}, nested: {nested:?}, parent: {parent} }}");
    assert_eq!(seen(&[false, false]), [guide(false, None, false), guide(true, None, false)]);
    assert_eq!(
        seen(&[false, true, true, false]),
        [guide(false, None, true), guide(false, Some(false), false), guide(false, Some(true), false), guide(true, None, false)]
    );
    assert_eq!(seen(&[false, true]), [guide(true, None, true), guide(true, Some(true), false)]);
    assert_eq!(seen(&[true]), [guide(true, None, false)]);
    assert!(seen(&[]).is_empty());
}

#[gpui_kit::test]
fn add_pane_with_only_one_session_keeps_both_drafts(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        s.tasks.retain(|id, _| id == FIRST);
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Closed;
        cx.notify();
    });
    app.settle(cx);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        let title = w.find("pane-0-title").bounds();
        let add = w.find("pane-0-add").bounds();
        let grip = w.find("pane-0-move").bounds();
        let thread = w.find("thread-timeline").bounds();
        assert_eq!(grip.left(), thread.left() + px(4.));
        assert_eq!(grip.size, size(px(28.), px(28.)));
        assert!(grip.right() <= title.left() && title.right() <= add.left());
        assert_eq!(add.right(), w.find(SESSION_PANEL_ID).bounds().left() - px(8.));
        crate::session_panel::close_panel(FIRST, cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        let add = w.find("pane-0-add").bounds();
        assert_eq!(add.right(), w.find("thread-timeline").bounds().right() - px(8.));
        w.click("pane-0-add", cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        let right = w.find("quick-start").bounds();
        assert!(w.find("thread-timeline").bounds().right() <= right.left());
        assert!(right.right() <= w.viewport_size().width);
        assert!(w.find("pane-1-add").bounds().left() >= w.find("pane-1-close").bounds().right());
        w.input("Right draft", cx);
    }).unwrap();
    app.settle(cx);
    app.check_draft(cx, FIRST);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Right draft"));
    cx.update_window(app.window, |_, w, cx| w.click("pane-1-close", cx)).unwrap();
    app.settle(cx);
    app.check_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("quick-start").is_none());
        w.click("pane-0-add", cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input(" à relire", cx)).unwrap();
    app.settle(cx);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Right draft à relire"));
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn compact_switch_mounts_the_other_thread_before_focusing_it(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 720., 480.);
    app.store.update(cx, |s, cx| s.new_session(None, cx));
    app.settle(cx);
    // Comme à la restauration d'une fenêtre étroite, le premier fil n'est pas encore monté.
    app.store.update(cx, |s, cx| {
        s.open_session(SECOND, false, cx);
        s.add_pane(cx);
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("thread-timeline").is_none());
        w.click(("compact-pane", 0usize), cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Keep this draft", cx)).unwrap();
    app.settle(cx);
    app.check_draft(cx, SECOND);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, ""));
}

#[gpui_kit::test]
fn narrow_draft_pane_follows_tab_focus_and_fills_from_the_sidebar(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| w.click("pane-0-add", cx)).unwrap();
    app.settle(cx);
    app.resize(cx, 720., 480.);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("thread-timeline").is_none());
        assert!(w.try_find("quick-start").is_some());
        assert_eq!(crate::active_thread(cx), None);
        w.click(("compact-pane", 0usize), cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("quick-start").is_none());
        assert_eq!(crate::active_thread(cx).as_deref(), Some(FIRST));
        w.input("Keep this draft", cx);
        w.click(("compact-pane", 1usize), cx);
    }).unwrap();
    app.settle(cx);
    app.check_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| w.input("To review", cx)).unwrap();
    app.settle(cx);
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    app.resize(cx, 1296., 838.);
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [FIRST, SECOND]);
        assert_eq!(s.active_pane(), 1);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "To review");
    });
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn queue_and_long_input_stay_inside_their_quarter_of_the_window(cx: &mut TestAppContext) {
    use inser_agents::harness::TaskState;
    use inser_agents::store::ComposedMessage;
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = TaskState::Running;
        for i in 1..=47 {
            assert!(s.queue_message(FIRST, ComposedMessage { text: format!("Later {i}"), ..Default::default() }, cx));
        }
        for _ in 0..3 {
            s.add_pane(cx);
        }
        s.focus_pane(0, cx);
    });
    app.settle(cx);
    let bounds = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| {
        let pane = w.find("pane-0").bounds();
        let timeline = w.find("thread-timeline").bounds();
        let queue = w.find(ElementId::Name(format!("queue-{FIRST}").into())).bounds();
        let field = w.find("composer-field").bounds();
        let stop = w.find("composer-stop").bounds();
        let mode = w.find("composer-mode").bounds();
        assert!(timeline.size.height > px(0.) && timeline.bottom() <= queue.top());
        assert!(queue.bottom() <= field.top() && field.bottom() <= stop.top());
        assert!(stop.bottom() <= mode.top() && mode.bottom() < pane.bottom(), "{pane:?}, {mode:?}");
        assert!(field.left() >= pane.left() && stop.right() <= pane.right());
        (timeline.size.height, field.size.height)
    }).unwrap();
    let (short_timeline, short_input) = bounds(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.click("composer-field", cx);
        w.input(&"A draft spanning several lines. ".repeat(12), cx);
    }).unwrap();
    app.settle(cx);
    let (occupied, grown) = bounds(cx);
    assert!(occupied <= short_timeline && grown > short_input);
    cx.update_window(app.window, |_, w, cx| w.click("queue-fold", cx)).unwrap();
    app.settle(cx);
    assert!(bounds(cx).0 > occupied);
    app.store.update(cx, |s, cx| s.set_layout(Layout::Cols, cx));
    app.settle(cx);
    let (tall, expanded) = bounds(cx);
    assert!(tall > short_timeline && expanded > grown);
    assert_eq!(app.store.read_with(cx, |s, _| s.queues[FIRST].items.len()), 47);
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn four_fresh_drafts_survive_swapping_folding_and_sending_only_one(cx: &mut TestAppContext) {
    use inser_agents::store::DraftSlot::{self, Fourth, Primary, Second, Third};
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| s.new_session(None, cx));
    app.settle(cx);
    for (i, slot) in DraftSlot::ALL.into_iter().enumerate() {
        if i > 0 {
            cx.update_window(app.window, |_, w, cx| {
                w.click(ElementId::Name(format!("pane-{}-add", i - 1).into()), cx);
            }).unwrap();
            app.settle(cx);
        }
        cx.update_window(app.window, |_, w, cx| {
            let s = app.store.read(cx);
            assert_eq!(s.pane_count(), i + 1);
            assert_eq!(s.draft_slot(s.active_pane()), Some(slot));
            w.input(slot.key(), cx);
        }).unwrap();
        app.settle(cx);
    }
    app.store.update(cx, |s, cx| {
        assert_eq!(s.layout, Layout::Grid);
        assert!(s.shown_panes().is_empty());
        s.move_pane(3, 0, Layout::Cols, cx);
        s.set_layout(Layout::One, cx);
        assert_eq!(s.draft_slot(0), Some(Fourth));
        assert_eq!(s.retained_pane_count(), 4);
    });
    app.settle(cx);
    app.store.update(cx, |s, cx| s.set_layout(Layout::Grid, cx));
    app.settle(cx);
    app.resize(cx, 720., 480.);
    cx.update_window(app.window, |_, w, cx| w.click(("compact-pane", 2usize), cx)).unwrap();
    app.settle(cx);
    app.resize(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| {
        let s = app.store.read(cx);
        assert_eq!(s.draft_slot(s.active_pane()), Some(Third));
        w.press("enter", cx);
    }).unwrap();
    app.settle(cx);
    let starts = app.mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["consigne"], Third.key());
    assert!(app.mock.calls_to("harness_send").is_empty());
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [starts[0]["taskId"].as_str().unwrap()]);
        assert_eq!(s.pane_order(), [1, 2, 0, 3]);
        assert_eq!(s.active_position(), 2);
        for (i, slot) in [Fourth, Second, Primary].into_iter().enumerate() {
            assert_eq!(s.draft_slot(i + 1), Some(slot));
            assert_eq!(drafts.read(cx).draft(slot.key()).text, slot.key());
        }
        assert_eq!(drafts.read(cx).draft(Third.key()).text, "");
    });
}

#[gpui_kit::test]
fn send_from_the_added_pane_only_starts_the_new_task(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| w.click("pane-0-add", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.input("Review the tests", cx);
        w.press("enter", cx);
    }).unwrap();
    app.settle(cx);
    let starts = app.mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["consigne"], "Review the tests");
    assert!(app.mock.calls_to("harness_send").is_empty());
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [FIRST, starts[0]["taskId"].as_str().unwrap()]);
        assert_eq!(s.active_pane(), 1);
        assert!(!s.has_draft_pane());
        let drafts = DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(FIRST).text, "Keep this draft");
        assert_eq!(drafts.read(cx).draft(NEW_DRAFT).text, "");
    });
}

#[gpui_kit::test]
fn two_bash_starts_refused_in_reverse_order_restore_their_own_moved_panes(cx: &mut TestAppContext) {
    use inser_agents::store::DraftSlot::{Primary, Second, Third};
    use std::sync::{Arc, Mutex};
    let app = Fixture::new(cx, 1296., 838.);
    let (a, first) = futures::channel::oneshot::channel::<()>();
    let (b, second) = futures::channel::oneshot::channel::<()>();
    let pending = Mutex::new(vec![second, first]);
    app.mock.set_override("harness_start", Some(Arc::new(move |_, _| {
        let response = pending.lock().unwrap().pop().expect("deux demandes seulement");
        Box::pin(async move {
            response.await.unwrap();
            Err("Bash worktree placement needs a Git repository".into())
        })
    })));
    app.store.update(cx, |s, cx| {
        s.bash = true;
        s.rpc_protocol = Some(4);
        for (slot, project) in [(Primary, "/home/dev/api"), (Second, "/home/dev/site")] {
            s.add_pane(cx);
            s.set_draft_project(slot, Some(project.into()), cx);
        }
    });
    app.settle(cx);
    for (slot, message) in [(Second, "Check the site"), (Primary, "Check the API")] {
        app.store.update(cx, |s, cx| s.focus_pane(s.draft_index(slot).unwrap(), cx));
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            w.input(message, cx);
            w.press("enter", cx);
        }).unwrap();
        app.settle(cx);
    }
    let starts = app.mock.calls_to("harness_start");
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["repo"], "/home/dev/site");
    assert_eq!(starts[1]["repo"], "/home/dev/api");
    app.store.update(cx, |s, cx| {
        s.add_pane(cx);
        assert_eq!(s.draft_slot(s.active_pane()), Some(Third));
        s.move_pane(2, 0, Layout::Cols, cx);
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Unrelated draft", cx)).unwrap();
    b.send(()).unwrap();
    app.settle(cx);
    a.send(()).unwrap();
    app.settle(cx);
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [FIRST]);
        assert_eq!(s.pane_order(), [1, 2, 0, 3]);
        assert_eq!(s.active_position(), 3);
        assert_eq!(s.draft_slot(1), Some(Second));
        assert_eq!(s.draft_slot(2), Some(Primary));
        assert_eq!(s.draft_project(Second).map(String::as_str), Some("/home/dev/site"));
        assert_eq!(s.draft_project(Primary).map(String::as_str), Some("/home/dev/api"));
        assert_eq!(drafts.read(cx).draft(Second.key()).text, "Check the site");
        assert_eq!(drafts.read(cx).draft(Primary.key()).text, "Check the API");
        assert_eq!(drafts.read(cx).draft(Third.key()).text, "Unrelated draft");
    });
}

#[gpui_kit::test]
fn bash_refusal_restores_just_the_added_pane_unless_it_was_closed(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| {
        s.bash = true;
        s.rpc_protocol = Some(4);
        s.add_pane(cx);
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.input("Check the project", cx);
        w.press("enter", cx);
    }).unwrap();
    app.settle(cx);
    app.check_draft(cx, FIRST);
    let project = "/home/dev/project";
    app.store.update(cx, |s, cx| s.set_draft_repo(Some(project.into()), cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.click("quick-start-mode", cx);
        w.click(("mode", 1usize), cx);
    }).unwrap();
    for close in [false, true] {
        app.store.update(cx, |s, cx| s.set_layout(Layout::One, cx));
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| w.click("pane-0-add", cx)).unwrap();
        app.settle(cx);
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        let waiting = Mutex::new(Some(rx));
        app.mock.set_override("harness_start", Some(Arc::new(move |_, _| {
            let response = waiting.lock().unwrap().take().expect("un seul envoi");
            Box::pin(async move {
                response.await.unwrap();
                Err("The project folder cannot be read".into())
            })
        })));
        cx.update_window(app.window, |_, w, cx| {
            assert_eq!(w.find("quick-start-mode").label(), Some("Plan"));
            w.press("enter", cx);
        }).unwrap();
        app.settle(cx);
        assert_eq!(app.store.read_with(cx, |s, _| s.shown_panes().len()), 2);
        if close {
            cx.update_window(app.window, |_, w, cx| w.click("pane-1-close", cx)).unwrap();
        } else {
            app.store.update(cx, |s, cx| {
                s.swap_panes(cx);
                s.set_layout(Layout::One, cx);
            });
        }
        app.settle(cx);
        tx.send(()).unwrap();
        app.settle(cx);
        assert_eq!(app.store.read_with(cx, |s, _| s.draft_repo.clone()).as_deref(), Some(project));
        if !close {
            app.store.update(cx, |s, cx| s.set_layout(Layout::Cols, cx));
            app.settle(cx);
        }
        cx.update_window(app.window, |_, w, cx| {
            let s = app.store.read(cx);
            assert_eq!(s.shown_panes(), [FIRST]);
            assert_eq!(s.has_draft_pane(), !close);
            assert_eq!(w.try_find("quick-start").is_some(), !close);
            if !close {
                assert_eq!(s.pane_order(), [1, 0]);
                assert_eq!(w.find("quick-start-mode").label(), Some("Plan"));
            }
            let drafts = DraftsStore::global(cx);
            assert_eq!(drafts.read(cx).draft(FIRST).text, "Keep this draft");
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT).text, "Check the project");
        }).unwrap();
    }
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn session_panel_reserves_its_column_and_keeps_the_draft(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    assert_eq!(app.check(cx, &[FIRST], true, false), px(1040.));
    cx.update_window(app.window, |_, w, _| {
        let panel = w.find(SESSION_PANEL_ID).bounds();
        let timeline = w.find("thread-timeline").bounds();
        let composer = w.find(ElementId::Name(format!("composer-{FIRST}").into())).bounds();
        assert_eq!(panel.top(), px(TITLE_BAR + 1. + 12.));
        assert_eq!(panel.right(), w.viewport_size().width - px(2. * GAP + 1. + 12.));
        assert!(panel.bottom() < w.viewport_size().height - px(2. * GAP + 12.), "{panel:?}");
        assert_eq!(composer.left(), timeline.left() + px(48.));
        assert_eq!(composer.size.width, px(668.));
        assert_eq!(composer.right() + px(32.), panel.left());
    }).unwrap();
    cx.update_window(app.window, |_, _, cx| crate::session_panel::close_panel(FIRST, cx)).unwrap();
    app.settle(cx);
    assert_eq!(app.check(cx, &[FIRST], false, false), px(1040.));
    cx.update_window(app.window, |_, w, _| {
        let timeline = w.find("thread-timeline").bounds();
        let composer = w.find(ElementId::Name(format!("composer-{FIRST}").into())).bounds();
        assert_eq!(composer.left(), timeline.left() + px(152.));
        assert_eq!(composer.size.width, px(736.));
    }).unwrap();
    app.press_in_composer(cx, &inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos")));
    app.check(cx, &[FIRST], true, false);
    app.check_draft(cx, FIRST);
}

/// Le fil du volet actif fait 256 px de moins que la fenêtre (navigation, marges) : la colonne
/// de la fiche tient à partir de 1 012 px de fil, soit 1 268 px de fenêtre.
const FITS: f32 = 1012. + 256.;

/// La fiche, et le libellé du bouton qui la commande s'il est rendu (barre de titre ou en-tête du volet).
fn panel_and_button(app: &Fixture, cx: &mut TestAppContext, language: Language) -> (bool, Option<String>) {
    cx.update_window(app.window, |_, w, cx| {
        with_language(language, || w.render_frame(cx));
        let buttons = w.find_all("agents-tb-session-panel");
        assert!(buttons.len() <= 1, "un seul bouton de fiche");
        (w.try_find(SESSION_PANEL_ID).is_some(), buttons.first().map(|b| b.label().unwrap_or_default().to_owned()))
    })
    .unwrap()
}

fn closed_panels(cx: &mut TestAppContext) -> serde_json::Value {
    cx.update(|cx| inser_agents::persist::storage(cx).get_json("inser.agents.closedSessionPanels"))
}

/// Le bouton reste présent, le redimensionnement seul ne fait jamais flotter la fiche.
#[gpui_kit::test]
fn flo_a01_le_bouton_reste_au_passage_du_seuil(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS, 838.);
    app.type_draft(cx, FIRST);
    for (language, label) in [(Language::English, "Session panel"), (Language::French, "Panneau de la session")] {
        for (width, fits) in [(FITS, true), (FITS - 1., false), (FITS - 300., false), (FITS, true), (FITS + 300., true)] {
            app.resize(cx, width, 838.);
            assert_eq!(panel_and_button(&app, cx, language), (fits, Some(label.to_owned())), "{width} {language:?}");
        }
    }
    // Pas à pas autour du seuil : aucune image ne montre la fiche sans sa colonne.
    for width in [FITS + 2., FITS + 1., FITS, FITS - 1., FITS - 2., FITS - 1., FITS, FITS + 1.] {
        cx.simulate_window_resize(app.window, size(px(width), px(838.)));
        cx.run_until_parked();
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.try_find(SESSION_PANEL_ID).is_some(), width >= FITS, "{width}");
        })
        .unwrap();
        app.settle(cx);
        assert_eq!(panel_and_button(&app, cx, Language::English), (width >= FITS, Some("Session panel".to_owned())), "{width}");
    }
    assert_eq!(closed_panels(cx), serde_json::Value::Null, "aucune préférence écrite par la largeur");
    app.check_draft(cx, FIRST);
}

/// L’ouverture temporaire ne modifie aucun des deux choix persistants.
#[gpui_kit::test]
fn flo_a01_raccourci_et_choix_de_colonne(cx: &mut TestAppContext) {
    let shortcut = inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos"));
    let app = Fixture::titled(cx, FITS, 838.);
    app.type_draft(cx, FIRST);
    assert!(panel_and_button(&app, cx, Language::English).0, "ouverte par défaut");
    // SP-A02 : la palette propose les commandes qu'un gestionnaire de sa fenêtre prend en charge.
    let offered = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            inser_ui::commands::Commands::is_enabled(cx, "agents.toggleSessionPanel") && w.is_action_available(&crate::ToggleSessionPanel, cx)
        })
        .unwrap()
    };
    assert!(offered(cx), "la palette propose la commande quand la colonne tient");
    app.resize(cx, FITS - 1., 838.);
    assert!(offered(cx), "la palette propose aussi la fiche flottante");
    app.press_in_composer(cx, &shortcut);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())));
    app.toggle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::French), (false, Some("Panneau de la session".into())));
    app.resize(cx, FITS, 838.);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())), "le choix « ouverte » revient");
    assert_eq!(closed_panels(cx), serde_json::Value::Null);
    cx.update_window(app.window, |_, w, cx| w.click("agents-tb-session-panel", cx)).unwrap();
    app.settle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::English), (false, Some("Session panel".into())));
    assert_eq!(closed_panels(cx), serde_json::json!([FIRST]));
    app.resize(cx, FITS - 1., 838.);
    app.press_in_composer(cx, &shortcut);
    app.toggle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::French), (false, Some("Panneau de la session".into())));
    app.resize(cx, FITS, 838.);
    assert_eq!(panel_and_button(&app, cx, Language::French), (false, Some("Panneau de la session".into())), "le choix « fermée » revient");
    assert_eq!(closed_panels(cx), serde_json::json!([FIRST]));
    app.press_in_composer(cx, &shortcut);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())), "avec la place, le raccourci rouvre");
    assert_eq!(closed_panels(cx), serde_json::json!([]));
    app.check_draft(cx, FIRST);
    assert!(app.mock.calls_to("harness_interrupt").is_empty());
}

/// SP-A01 · Le clavier dans la fiche (un de ses boutons) revient au compositeur quand la fiche
/// perd sa colonne : la frappe suivante va au brouillon.
#[gpui_kit::test]
fn sp_a01_focus_in_the_card_returns_to_the_composer_when_the_column_goes(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS, 838.);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("agents-sp-refresh", cx);
        w.render_frame(cx);
        assert!(w.focused(cx).is_some_and(|f| f.is_focused(w)), "le bouton de la fiche a le clavier");
        w.input("Lost", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(FIRST).text, "", "la frappe n'allait pas au compositeur"));
    app.resize(cx, FITS - 1., 838.);
    assert_eq!(panel_and_button(&app, cx, Language::English), (false, Some("Session panel".into())));
    cx.update_window(app.window, |_, w, cx| w.input("Keep this draft", cx)).unwrap();
    cx.run_until_parked();
    app.check_draft(cx, FIRST);
}

/// Revue ouverte, le bouton passe dans l'en-tête du volet, même sans colonne.
#[gpui_kit::test]
fn flo_a01_bouton_du_volet_a_cote_de_la_revue(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 2000., 900.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.set_context_width(400., cx));
    app.context(cx);
    for language in [Language::English, Language::French] {
        app.resize(cx, 2000., 900.);
        let (card, button) = panel_and_button(&app, cx, language);
        assert!(card && button.is_some(), "la colonne tient à côté de la revue");
        app.resize(cx, 1500., 900.);
        assert_eq!(panel_and_button(&app, cx, language), (false, button.clone()));
        app.press_in_composer(cx, &inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos")));
        assert_eq!(panel_and_button(&app, cx, language), (true, button));
        app.toggle(cx);
    }
    app.check(cx, &[FIRST], false, true);
    app.check_draft(cx, FIRST);
}

/// SP-A01 · L'ouverture de la navigation retire la colonne dès la première image de l'animation
/// (elle doit tenir aux deux extrémités) : aucune ouverture pendant la transition.
#[gpui_kit::test]
fn sp_a01_opening_the_sidebar_never_flashes_the_card(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS, 838.);
    app.store.update(cx, |s, cx| s.toggle_nav(cx));
    app.settle(cx);
    app.resize(cx, FITS - 100., 838.);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())), "sans navigation, la colonne tient");
    app.store.update(cx, |s, cx| s.toggle_nav(cx));
    for _ in 0..12 {
        cx.run_until_parked();
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(SESSION_PANEL_ID).is_none(), "aucune image de transition ne montre la fiche");
        })
        .unwrap();
        cx.executor().advance_clock(PANEL_MOTION / 8);
    }
    app.settle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::English), (false, Some("Session panel".into())));
    app.store.update(cx, |s, cx| s.toggle_nav(cx));
    app.settle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())), "la navigation repliée rend la colonne");
}

/// SP-A02 · Sans session (brouillon dans le volet), aucune fiche n'a de colonne : le bouton
/// n'est jamais rendu, ni grisé, que la fenêtre soit large ou étroite, revue ouverte ou non,
/// en anglais et en français. La session revenue, il revient avec sa colonne.
#[gpui_kit::test]
fn sp_a02_no_session_means_no_button_at_any_width(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS + 300., 838.);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())));
    app.store.update(cx, |s, cx| s.new_session(None, cx));
    app.settle(cx);
    for language in [Language::English, Language::French] {
        for width in [FITS + 300., FITS, FITS - 1., FITS - 300.] {
            app.resize(cx, width, 838.);
            assert_eq!(panel_and_button(&app, cx, language), (false, None), "{width} {language:?}");
        }
        app.resize(cx, FITS + 300., 838.);
        app.context(cx);
        assert_eq!(panel_and_button(&app, cx, language), (false, None), "revue ouverte, {language:?}");
        app.context(cx);
    }
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    app.settle(cx);
    assert_eq!(panel_and_button(&app, cx, Language::French), (true, Some("Panneau de la session".into())));
}

/// SP-A02 · La barre de titre et le corps décident dans la même image : à chaque image d'un
/// redimensionnement qui traverse le seuil (l'image que dessine le redimensionnement), le bouton de la
/// barre reste accessible même quand la fiche perd sa colonne. La coquille de test pose la barre et
/// le corps avec la même fonction que la vraie coquille (`bar_over_body`).
#[gpui_kit::test]
fn sp_a02_title_bar_button_and_card_change_in_the_same_frame(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS, 838.);
    assert_eq!(panel_and_button(&app, cx, Language::English), (true, Some("Session panel".into())));
    for width in [FITS - 1., FITS, FITS - 40., FITS + 20., FITS - 1., FITS + 1., FITS - 300., FITS] {
        // Le redimensionnement dessine lui-même son image : elle est lue telle quelle.
        cx.simulate_window_resize(app.window, size(px(width), px(838.)));
        cx.update_window(app.window, |_, w, _| {
            let card = w.try_find(SESSION_PANEL_ID).is_some();
            let button = w.try_find("agents-tb-session-panel").is_some();
            assert_eq!(card, width >= FITS, "{width} : fiche");
            assert!(button, "{width} : bouton toujours présent");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn t3_measures_the_live_canvas_at_both_sides_of_each_breakpoint(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    for (width, left, content) in [
        (1500., 382., 736.),
        (1384., 324., 736.),
        (1200., 140., 736.),
        (1108., 48., 736.),
        (1028., 48., 656.),
        (1012., 48., 640.),
        (1011., 137.5, 736.),
        (1012., 48., 640.),
    ] {
        app.resize(cx, width + 256., 838.);
        assert_eq!(app.check(cx, &[FIRST], width >= 1012., false), px(width));
        cx.update_window(app.window, |_, w, _| {
            let timeline = w.find("thread-timeline").bounds();
            let composer = w.find(ElementId::Name(format!("composer-{FIRST}").into())).bounds();
            assert!((composer.left() - timeline.left() - px(left)).abs() <= px(0.5), "{width} {composer:?} {timeline:?}");
            assert_eq!(composer.size.width, px(content));
        }).unwrap();
    }
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn search_sits_above_the_card_and_escape_dismisses_only_search(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.press_in_composer(cx, &inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos")));
    cx.update_window(app.window, |_, w, cx| {
        let bottom = w.find("find-bar").bounds().bottom();
        assert_eq!(w.find(SESSION_PANEL_ID).bounds().top(), bottom + px(12.));
        w.press("escape",cx);
    }).unwrap();
    app.settle(cx);
    app.check(cx, &[FIRST], true, false);
    cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("find-bar").is_none());
        assert_eq!(w.find(SESSION_PANEL_ID).bounds().top(), px(TITLE_BAR + 1. + 12.));
    }).unwrap();
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn flo_a01_recherche_apres_fermeture_de_la_fiche(cx: &mut TestAppContext) {
    // Le second raccourci referme la fiche, puis la recherche rend le clavier au fil.
    let app = Fixture::new(cx, 720., 480.);
    cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let other = cx.windows().into_iter().find(|&w| w != app.window).unwrap();
    cx.simulate_window_resize(other, size(px(500.), px(420.)));
    let toggle = inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos"));
    let find = inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos"));
    for (window, task) in [(other, SECOND), (app.window, FIRST)] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("composer-field", cx);
            w.press(&toggle, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(SESSION_PANEL_ID).is_some());
            w.press(&toggle, cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.press(&find, cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let bar = w.find("find-bar").bounds();
            assert!(w.try_find(SESSION_PANEL_ID).is_none());
            assert_eq!(w.try_find("agents-window-panel").is_some(), window == other);
            if window == other {
                // La croix de 24 px est le dernier bouton de la barre.
                w.click_at("find-bar", gpui_kit::point(bar.size.width - px(17.), bar.size.height / 2.), cx);
            } else {
                w.press("escape", cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("find-bar").is_none());
            assert!(w.try_find(SESSION_PANEL_ID).is_none());
            w.input("Keep this draft", cx);
        })
        .unwrap();
        cx.run_until_parked();
        app.check_draft(cx, task);
    }
}

#[gpui_kit::test]
fn the_column_coming_back_preserves_find_focus(cx: &mut TestAppContext) {
    // La colonne revenue en agrandissant laisse la frappe dans la recherche.
    let app = Fixture::new(cx, 1200., 838.);
    app.type_draft(cx, FIRST);
    app.toggle(cx);
    app.check(cx, &[FIRST], true, false);
    cx.update_window(app.window, |_, w, cx| {
        assert!(!SessionPanel::inline(FIRST, cx));
        w.press(&inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos")), cx);
    }).unwrap();
    app.settle(cx);
    let focus = cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("find-bar").is_some());
        w.input("fi", cx);
        w.focused(cx).expect("search field")
    }).unwrap();
    app.resize(cx, 1296., 838.);
    app.check(cx, &[FIRST], true, false);
    cx.update_window(app.window, |_, w, cx| {
        assert!(SessionPanel::inline(FIRST, cx));
        let bottom = w.find("find-bar").bounds().bottom();
        assert_eq!(w.find(SESSION_PANEL_ID).bounds().top(), bottom + px(12.));
        assert!(focus.is_focused(w), "the column coming back must not interrupt typing in search");
        w.input("nd", cx);
        w.press("escape", cx);
    }).unwrap();
    app.settle(cx);
    app.check(cx, &[FIRST], true, false);
    cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("find-bar").is_none());
        assert_eq!(w.find(SESSION_PANEL_ID).bounds().top(), px(TITLE_BAR + 1. + 12.));
    }).unwrap();
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn switching_threads_keeps_their_own_visibility_and_draft(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.toggle(cx);
    for (id, open) in [(SECOND, true), (FIRST, false), (SECOND, true), (FIRST, false)] {
        app.store.update(cx, |s, cx| s.open_session(id, false, cx));
        app.settle(cx);
        app.check(cx, &[id], open, false);
    }
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn incomplete_and_stale_diffs_never_announce_a_total(cx: &mut TestAppContext) {
    use inser_agents::store::ChangesSlot;
    let app = Fixture::new(cx, 1296., 838.);
    let mut data = app.store.read_with(cx, |s, _| s.changes[FIRST].data().unwrap().clone());
    assert!(!data.files.is_empty());
    data.truncated = true;
    let partial = ChangesSlot::Ready { data: data.clone() };
    data.truncated = false;
    for (changes, label) in [
        (partial, "Partial preview"),
        (ChangesSlot::Loading { data: Some(data.clone()) }, "Refreshing…"),
        (ChangesSlot::Error { error: "Git unavailable".into(), data: Some(data.clone()) }, "Diff unavailable"),
    ] {
        app.store.update(cx, |s, cx| {
            s.changes.insert(FIRST.into(), changes);
            cx.notify();
        });
        app.settle(cx);
        cx.update_window(app.window, |_, w, _| {
            assert_eq!(w.find("agents-sp-changes").label(), Some(label));
        }).unwrap();
    }
    app.store.update(cx, |s, cx| {
        s.changes.insert(FIRST.into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert_eq!(w.find("agents-sp-changes").label(), Some("2 files"))).unwrap();
}

/// DEV-INS-96 : le nombre de fichiers et celui des lignes parlent des mêmes dossiers.
#[gpui_kit::test]
fn dev_ins_96_the_line_count_covers_the_extra_folders_too(cx: &mut TestAppContext) {
    use inser_agents::derive::totals;
    use inser_agents::store::ChangesSlot;
    let app = Fixture::new(cx, 1296., 838.);
    let mut data = app.store.read_with(cx, |s, _| s.changes[FIRST].data().unwrap().clone());
    let (add, del) = totals(&data.files);
    data.roots = Some(vec![serde_json::from_value(serde_json::json!({
        "root": {"rootId": "x-client", "path": "/w/client", "primary": false, "state": "present"},
        "files": [{"path": "src/index.rs", "status": "M", "add": 40, "del": 7, "binary": false, "lines": []}],
        "drifted": [], "truncated": false, "seq": 1, "restoring": false
    })).unwrap()]);
    let shown = |data: inser_agents::harness::Changes, cx: &mut TestAppContext| {
        app.store.update(cx, |s, cx| {
            s.changes.insert(FIRST.into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        app.settle(cx);
        cx.update_window(app.window, |_, w, _| {
            let label = |id: &'static str| w.try_find(id).map(|n| n.label().unwrap_or_default().to_string()).unwrap_or_default();
            (label("agents-sp-changes"), label("agents-sp-lines"))
        }).unwrap()
    };
    assert_eq!(shown(data.clone(), cx), ("3 files".into(), format!("+{} −{}", add + 40, del + 7)));
    // L'agent n'a écrit que dans le dossier supplémentaire.
    data.files.clear();
    assert_eq!(shown(data.clone(), cx), ("1 file".into(), "+40 −7".into()));
    // Le dossier n'est donné qu'en partie : ni nombre de fichiers ni lignes, comme pour le projet.
    data.roots.as_mut().unwrap()[0].truncated = true;
    assert_eq!(shown(data, cx), ("Partial preview".into(), String::new()));
}

#[gpui_kit::test]
fn bash_rpc4_opens_the_read_only_diff_and_preserves_the_draft(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        s.rpc_protocol = Some(4);
        s.bash = true;
        cx.notify();
    });
    app.settle(cx);
    app.check(cx, &[FIRST], true, false);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("agents-sp-files").is_none(), "les dossiers d'un hôte distant ne s'ouvrent pas ici");
        assert!(w.try_find("agents-sp-bash").is_none());
        assert!(w.try_find("agents-sp-folder").is_none());
        crate::session_panel::show_section(inser_agents::review::panel::Section::Session, cx);
        w.render_frame(cx);
        let bash = w.find("agents-sp-bash");
        assert!(bash.visible());
        assert_eq!(bash.label(), Some("Orcharness Bash"));
        for id in ["agents-sp-branch", "agents-sp-editor", "agents-sp-publish", "agents-sp-usage", "agents-sp-pr"] {
            assert!(w.try_find(id).is_none(), "{id}");
        }
        w.click("agents-sp-changes", cx);
    })
    .unwrap();
    app.settle(cx);
    app.check(cx, &[FIRST], false, true);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("agents-changes-read-only").is_none(), "le diff se commente : plus de cadenas");
        // Le menu « … » montre les actions que Bash n'a pas, sans les rendre possibles.
        w.click("diff-more", cx);
        w.render_frame(cx);
        let entries: Vec<_> = (0..12)
            .filter_map(|i| w.try_find(SharedString::from(format!("menu-top-{i}"))))
            .map(|e| (e.label().unwrap_or_default().to_string(), e.disabled() == Some(true)))
            .collect();
        assert!(entries.contains(&("Hide test files".to_string(), false)), "{entries:?}");
        let refused: Vec<&str> = entries.iter().filter(|(_, refused)| *refused).map(|(l, _)| l.as_str()).collect();
        assert_eq!(refused, ["Apply to project…", "Rebase…", "Restore to", "Fork from"]);
        w.press("escape", cx);
    })
    .unwrap();
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn hidden_sidebar_returns_the_keyboard_to_the_session(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1000., 838.);
    app.context(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.click("agents-search", cx);
        w.input("Keep filter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(app.store.read(cx).session_query, "Keep filter"));
    app.resize(cx, 900., 838.);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.try_find("agents-search").is_none());
        w.press(&inser_ui::keys::keystrokes_for("ctrl-k", cfg!(target_os = "macos")), cx);
        assert!(app.store.read(cx).palette_open);
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.press("escape", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(!app.store.read(cx).palette_open);
        w.press(&inser_ui::keys::keystrokes_for("ctrl-alt-b", cfg!(target_os = "macos")), cx);
        assert!(!app.store.read(cx).context_open);
        assert_eq!(app.store.read(cx).session_query, "Keep filter");
    })
    .unwrap();
}

#[gpui_kit::test]
fn compact_toggle_never_covers_the_review(cx: &mut TestAppContext) {
    // La fiche flotte sur le fil, la revue reste à sa place.
    let app = Fixture::new(cx, 720., 480.);
    app.type_draft(cx, FIRST);
    app.context(cx);
    let width = app.check(cx, &[FIRST], false, true);
    app.toggle(cx);
    assert_eq!(app.check(cx, &[FIRST], true, true), width);
    cx.update_window(app.window, |_, w, cx| w.press("escape", cx)).unwrap();
    app.settle(cx);
    assert_eq!(app.check(cx, &[FIRST], false, true), width);
    cx.update_window(app.window, |_, w, cx| w.click("agents-context", cx)).unwrap();
    app.settle(cx);
    app.check(cx, &[FIRST], false, true);
    app.check_draft(cx, FIRST);
    assert!(app.mock.calls_to("harness_interrupt").is_empty());
    assert!(app.mock.calls_to("harness_stop").is_empty());
}

#[gpui_kit::test]
fn the_card_returns_with_its_column_and_keeps_its_choice(cx: &mut TestAppContext) {
    // Même depuis une fiche flottante ouverte, la colonne reprend le choix enregistré.
    let app = Fixture::new(cx, 1296., 838.);
    app.toggle(cx);
    app.check(cx, &[FIRST], false, false);
    app.resize(cx, 1200., 838.);
    app.toggle(cx);
    app.check(cx, &[FIRST], true, false);
    app.resize(cx, 1296., 838.);
    app.check(cx, &[FIRST], false, false);
    app.toggle(cx);
    app.check(cx, &[FIRST], true, false);
    app.context(cx);
    app.check(cx, &[FIRST], false, true);
    app.context(cx);
    app.check(cx, &[FIRST], true, false);
    app.resize(cx, 1200., 838.);
    app.check(cx, &[FIRST], false, false);
    app.resize(cx, 1296., 838.);
    app.check(cx, &[FIRST], true, false);
}

#[gpui_kit::test]
fn escape_consumed_by_a_running_composer_leaves_the_panel_open(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| s.open_session(RUNNING, false, cx));
    app.settle(cx);
    let open = app.check(cx, &[RUNNING], true, false);
    app.press_in_composer(cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
    assert_eq!(app.check(cx, &[RUNNING], true, false), open);
}

#[gpui_kit::test]
fn two_threads_share_space_with_the_session_and_context_panels(cx: &mut TestAppContext) {
    // La fiche demandée reste dans le volet actif, à côté de la revue.
    let app = Fixture::new(cx, 1780., 838.);
    app.store.update(cx, |s, cx| {
        s.set_layout(Layout::Cols, cx);
        s.open_session(SECOND, true, cx);
    });
    app.context(cx);
    let before = app.check(cx, &[FIRST, SECOND], false, true);
    app.toggle(cx);
    assert_eq!(app.check(cx, &[FIRST, SECOND], true, true), before);
    app.toggle(cx);
    app.resize(cx, 720., 480.);
    let narrow = app.check(cx, &[SECOND], false, true);
    assert!(narrow + px(2.) >= px(super::THREAD_MIN));
    app.toggle(cx);
    app.check(cx, &[SECOND], true, true);
    app.toggle(cx);
    app.resize(cx, 1780., 838.);
    assert_eq!(app.check(cx, &[FIRST, SECOND], false, true), before);
}

#[gpui_kit::test]
fn narrow_split_keeps_the_active_composer_then_restores_both_threads(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        s.set_layout(Layout::Cols, cx);
        s.open_session(SECOND, true, cx);
    });
    app.settle(cx);
    let before = app.check(cx, &[FIRST, SECOND], false, false);
    app.toggle(cx);
    assert_eq!(app.check(cx, &[FIRST, SECOND], true, false), before);
    app.toggle(cx);
    app.resize(cx, 720., 480.);
    let narrow = app.check(cx, &[SECOND], false, false);
    assert!(narrow + px(2.) >= px(super::THREAD_MIN));
    app.type_draft(cx, SECOND);
    app.resize(cx, 1296., 838.);
    assert_eq!(app.check(cx, &[FIRST, SECOND], false, false), before);
    app.check_draft(cx, SECOND);
}

fn check_split_during_close(cx: &mut TestAppContext, context: bool) {
    let app = Fixture::new(cx, 720., 480.);
    app.store.update(cx, |s, cx| {
        s.nav_open = !context;
        s.set_context_open(context, cx);
        s.set_layout(Layout::Cols, cx);
        s.open_session(SECOND, true, cx);
    });
    app.settle(cx);
    app.check(cx, &[SECOND], false, context);
    app.store.update(cx, |s, cx| {
        if context {
            s.toggle_context(cx);
        } else {
            super::toggle_nav(s, 720., cx);
        }
    });

    // L'onglet peut céder sa place à deux colonnes dès qu'elles tiennent.
    // Mesurer le fil rendu, sans présumer du moment où le panneau disparaît.
    let mut frames = Vec::new();
    let mut elapsed = 0;
    for at in [0, 50, 220] {
        cx.executor().advance_clock(std::time::Duration::from_millis(at - elapsed));
        elapsed = at;
        cx.run_until_parked();
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(ElementId::Name(format!("composer-{SECOND}").into())).visible());
            let widths = w.find_all("thread-timeline").iter().map(|t| t.bounds().size.width).collect::<Vec<_>>();
            frames.push((at, widths));
        })
        .unwrap();
    }
    app.check(cx, &[FIRST, SECOND], false, false);
    assert!(
        frames.iter().all(|(_, widths)| (1..=2).contains(&widths.len()) && widths.iter().all(|w| *w >= px(336. - 2.))),
        "thread widths (ms, px) {frames:?}"
    );
}

#[gpui_kit::test]
fn closing_context_keeps_threads_wide_enough_during_the_transition(cx: &mut TestAppContext) {
    check_split_during_close(cx, true);
}

#[gpui_kit::test]
fn closing_navigation_keeps_threads_wide_enough_during_the_transition(cx: &mut TestAppContext) {
    check_split_during_close(cx, false);
}

/// « Nouvelle session » reste dans le projet de la session à l'écran, puis dans celui du fil en
/// rédaction ; depuis une session sans projet, elle n'en prend aucun.
#[gpui_kit::test]
fn studio_new_session_stays_in_the_current_project(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    set_template(&app, cx, Template::Studio);
    let repo = cx.update(|cx| app.store.read(cx).tasks[SECOND].repo.clone());
    let draft = |cx: &mut TestAppContext| cx.update(|cx| app.store.read(cx).draft_repo.clone());
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    app.settle(cx);
    click(&app, cx, "agents-nav-new");
    assert_eq!(draft(cx), Some(repo.clone()));
    click(&app, cx, "agents-nav-new");
    assert_eq!(draft(cx), Some(repo));
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().repo = format!("/donnees/sessions/{SECOND}");
        s.open_session(SECOND, false, cx);
    });
    app.settle(cx);
    click(&app, cx, "agents-nav-new");
    assert_eq!(draft(cx), None);
}

/// SP-A03 · Point 5. En Classique, la barre de titre reste avant le corps pour Tab et pour la
/// lecture accessible, alors que le corps est rendu avant elle (SP-A02). La vraie fin de barre
/// et la vraie vue, posées par `bar_over_body` comme dans la coquille : la barre passe à
/// `prepaint` (ordre de l'arbre d'accessibilité de gpui-fast) et à `paint` (ordre des arrêts de
/// Tab) avant le corps ; depuis aucun focus, Tab atteint un arrêt posé dans la barre avant tout
/// arrêt du corps. En anglais puis en français.
#[gpui_kit::test]
fn sp_a03_title_bar_comes_before_the_body_for_tab_and_reading(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, FITS + 300., 838.);
    assert!(!cx.update(|cx| super::bar_floats(cx)), "Classique : la barre ne flotte pas");
    for language in [Language::English, Language::French] {
        assert!(panel_and_button(&app, cx, language).0, "fiche et bouton ({language:?})");
        *app.probe.borrow_mut() = Some(Vec::new());
        cx.update_window(app.window, |_, w, cx| {
            w.refresh();
            with_language(language, || w.render_frame(cx));
        })
        .unwrap();
        let order = app.probe.borrow_mut().take().unwrap();
        assert_eq!(order, ["prepaint bar", "prepaint body", "paint bar", "paint body"], "{language:?}");
        // Depuis aucun focus, Tab atteint l'arrêt posé dans la barre avant tout arrêt du corps (la
        // vue des sessions, dont la racine suit son focus), avant le bouton de la fiche.
        let (agents, stop) = app.agents.clone();
        let (bar_first, body_first) = cx
            .update_window(app.window, |_, w, cx| {
                use gpui_kit::Focusable as _;
                w.blur(cx);
                with_language(language, || w.render_frame(cx));
                w.focus_next(cx);
                with_language(language, || w.render_frame(cx));
                let first = w.focused(cx);
                let body = first.as_ref().is_some_and(|f| agents.read(cx).focus_handle(cx).contains(f, w));
                (stop.is_focused(w), body)
            })
            .unwrap();
        assert!(bar_first && !body_first, "Tab : la barre avant le corps ({language:?})");
    }
}

#[gpui_kit::test]
async fn uix_a03_relais_dans_deux_volets_superposes(cx: &mut TestAppContext) {
    use inser_agents::harness::{PermissionMode, TaskState};
    use inser_agents::store::ComposedMessage;

    let app = Fixture::new(cx, 720., 720.);
    app.store.update(cx, |s, cx| {
        s.nav_open = false;
        s.set_layout(Layout::Rows, cx);
        s.open_session(SECOND, true, cx);
        s.focus_pane(0, cx);
        let source = s.tasks.get_mut(FIRST).unwrap();
        source.state = TaskState::Running;
        source.engine = "claude".into();
        s.meta.entry(FIRST.into()).or_default().mode = Some(PermissionMode::Auto);
        for text in ["B", "C"] {
            assert!(s.queue_message(FIRST, ComposedMessage { text: text.into(), ..Default::default() }, cx));
        }
        s.choose_engine(FIRST, "codex", None, Default::default(), cx);
        s.load_models("codex", false, None, cx)
    }).await;
    app.store.update(cx, |s, cx| {
        for model in s.models.get_mut("codex").unwrap() {
            model.modes = vec![PermissionMode::Plan];
        }
        cx.notify();
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click("composer-relay-preview", cx)).unwrap();
    for template in Template::ALL {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| {
            a.font_size = 17;
            a.template = template;
        }));
        let outer = cx.read(super::outer);
        app.resize(cx, 720., cx.read(super::bar_height) + 600. + GAP + outer);
        for language in [Language::French, Language::English] {
            cx.update_window(app.window, |_, w, cx| with_language(language, || {
                w.render_frame(cx);
                let top = w.find("pane-0").bounds();
                let bottom = w.find("pane-1").bounds();
                assert_eq!(top.size.height, px(300.), "{template:?} {top:?}");
                assert_eq!(bottom.size.height, px(300.));
                assert!(top.bottom() <= bottom.top());
                assert_eq!(w.find_all("thread-timeline").len(), 2);
                assert!(w.try_find("composer-mode-notice").is_some());
                let body = w.find("relay-preview-body").bounds();
                let confirm = w.find("relay-preview-confirm").bounds();
                assert!(body.top() >= top.top() && body.size.height >= px(48.) && body.bottom() <= confirm.top());
                assert!(confirm.bottom() <= top.bottom());
                w.hover("relay-preview-confirm", cx);
                assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
            })).unwrap();
        }
    }
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn flo_a01_bouton_clic_exterieur_echap_et_changement_de_session(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    let button = "agents-tb-session-panel";
    app.type_draft(cx, FIRST);
    for _ in 0..2 {
        click(&app, cx, button);
        app.check(cx, &[FIRST], true, false);
        click(&app, cx, button);
        app.check(cx, &[FIRST], false, false);
    }
    app.press_in_composer(cx, &inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos")));
    app.check(cx, &[FIRST], true, false);
    cx.update_window(app.window, |_, w, cx| w.press("escape", cx)).unwrap();
    app.settle(cx);
    app.check(cx, &[FIRST], false, false);
    app.check_draft(cx, FIRST);
    click(&app, cx, button);
    click(&app, cx, "agents-search");
    app.check(cx, &[FIRST], false, false);
    cx.update_window(app.window, |_, w, cx| w.input("Filtre", cx)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(app.store.read(cx).session_query, "Filtre"));
    click(&app, cx, button);
    for task in [SECOND, FIRST] {
        app.store.update(cx, |s, cx| s.open_session(task, false, cx));
        app.settle(cx);
        app.check(cx, &[task], false, false);
    }
    app.check_draft(cx, FIRST);
    assert_eq!(closed_panels(cx), serde_json::Value::Null);
    assert!(app.mock.calls_to("harness_interrupt").is_empty());
}

fn press(app: &Fixture, cx: &mut TestAppContext, key: &str) {
    let key = inser_ui::keys::keystrokes_for(key, cfg!(target_os = "macos"));
    cx.update_window(app.window, |_, w, cx| w.press(&key, cx)).unwrap();
    app.settle(cx);
}

fn tab_to(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        for _ in 0..64 {
            w.press("tab", cx);
            if w.find(id).focused() == Some(true) {
                return;
            }
        }
        panic!("Tab n'atteint pas {id}");
    }).unwrap();
}

fn tab_barre(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window, |_, w, cx| w.blur(cx)).unwrap();
    press(app, cx, "tab");
    cx.update_window(app.window, |_, w, _| assert!(app.agents.1.is_focused(w))).unwrap();
    press(app, cx, "tab");
    cx.update_window(app.window, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("AgentsTitleBar")))).unwrap();
}

#[gpui_kit::test]
fn flo_a02_tab_barre_classique_puis_retour_au_fil(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    set_template(&app, cx, Template::Classic);
    for (language, draft) in [(Language::English, "x"), (Language::French, "xx")] {
        with_language(language, || {
            tab_barre(&app, cx);
            press(&app, cx, "enter");
            cx.update_window(app.window, |_, w, _| assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true), "Entrée ouvre la fiche")).unwrap();
            press(&app, cx, "escape");
            app.check(cx, &[FIRST], false, false);
            press(&app, cx, "ctrl-shift-b");
            assert!(here(&app, cx, SESSION_PANEL_ID), "raccourci après Échap");
            press(&app, cx, "escape");
            press(&app, cx, "ctrl-f");
            cx.update_window(app.window, |_, w, _| assert!(w.find("find-bar").visible())).unwrap();
            press(&app, cx, "escape");
            cx.update_window(app.window, |_, w, cx| w.input("x", cx)).unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(FIRST).text, draft));
        });
    }
}

pub(crate) fn touche(window: AnyWindowHandle, cx: &mut TestAppContext, key: &str) {
    let key = inser_ui::keys::keystrokes_for(key, cfg!(target_os = "macos"));
    cx.update_window(window, |_, w, cx| w.press(&key, cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

fn detacher_en_petit(app: &Fixture, cx: &mut TestAppContext, task: &str) -> AnyWindowHandle {
    cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(task, w, cx)).unwrap();
    cx.run_until_parked();
    let other = cx.windows().into_iter().find(|&w| w != app.window).unwrap();
    cx.simulate_window_resize(other, size(px(720.), px(480.)));
    cx.run_until_parked();
    other
}

#[gpui_kit::test]
fn flo_a02_recherche_depuis_la_fiche_deux_echap(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    let other = detacher_en_petit(&app, cx, SECOND);
    for language in [Language::English, Language::French] {
        with_language(language, || {
            for window in [app.window, other] {
                cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
                touche(window, cx, "ctrl-shift-b");
                touche(window, cx, "ctrl-f");
                cx.update_window(window, |_, w, _| assert!(w.find("find-bar").visible())).unwrap();
                touche(window, cx, "escape");
                cx.update_window(window, |_, w, _| {
                    assert!(w.try_find("find-bar").is_none());
                    assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true));
                }).unwrap();
                touche(window, cx, "escape");
                cx.update_window(window, |_, w, cx| {
                    assert!(w.try_find(SESSION_PANEL_ID).is_none());
                    assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
                }).unwrap();
            }
        });
    }
}

fn press_outside(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window, |_, w, cx| {
        w.click_at("agents-search", gpui_kit::point(px(2.), px(2.)), cx);
    }).unwrap();
    app.settle(cx);
}

#[gpui_kit::test]
fn flo_a02_voile_des_palettes(cx: &mut TestAppContext) {
    cx.update(inser_workbench::init);
    let app = Fixture::titled(cx, 720., 480.);
    for language in [Language::English, Language::French] {
        with_language(language, || {
            click(&app, cx, "agents-tb-session-panel");
            for context in ["InserPalette", "AgentsPalette"] {
                if context == "InserPalette" {
                    cx.update_window(app.window, |_, w, cx| inser_workbench::palette::open(">", w, cx)).unwrap();
                    app.settle(cx);
                } else {
                    press(&app, cx, "ctrl-k");
                }
                cx.update_window(app.window, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains(context)), "{context}")).unwrap();
                press_outside(&app, cx);
                cx.update_window(app.window, |_, w, _| assert!(!w.context_stack().iter().any(|c| c.contains(context)))).unwrap();
                assert!(here(&app, cx, SESSION_PANEL_ID), "clic sur le voile de {context}");
            }
            press_outside(&app, cx);
            app.check(cx, &[FIRST], false, false);
        });
    }
}

#[gpui_kit::test]
fn flo_a02_menu_du_volet_au_premier_plan(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    set_template(&app, cx, Template::Studio);
    for language in [Language::English, Language::French] {
        with_language(language, || {
            click(&app, cx, "agents-tb-session-panel");
            tab_to(app.window, cx, "pane-0-more");
            press(&app, cx, "enter");
            cx.update_window(app.window, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("InserMenu")))).unwrap();
            press(&app, cx, "ctrl-shift-b");
            assert!(here(&app, cx, SESSION_PANEL_ID), "raccourci sous le menu");
            press(&app, cx, "ctrl-f");
            app.check(cx, &[FIRST], true, false);
            cx.update_window(app.window, |_, w, _| {
                assert!(w.find("menu").visible());
                assert!(w.try_find("find-bar").is_none());
            }).unwrap();
            press_outside(&app, cx);
            assert!(!here(&app, cx, "menu"));
            app.check(cx, &[FIRST], true, false);
            press_outside(&app, cx);
            app.check(cx, &[FIRST], false, false);
        });
    }
}

#[gpui_kit::test]
fn flo_a02_recherche_apres_changement_de_largeur_ou_de_fil(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    for language in [Language::English, Language::French] {
        with_language(language, || {
            click(&app, cx, "composer-field");
            let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            press(&app, cx, "ctrl-shift-b");
            press(&app, cx, "ctrl-f");
            app.resize(cx, 1600., 700.);
            assert!(here(&app, cx, "find-bar"));
            press(&app, cx, "escape");
            app.check(cx, &[FIRST], true, false);
            cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w) && input.is_rendered(w))).unwrap();
            app.resize(cx, 720., 480.);
            app.check(cx, &[FIRST], false, false);

            press(&app, cx, "ctrl-shift-b");
            press(&app, cx, "ctrl-f");
            assert!(here(&app, cx, "find-bar") && here(&app, cx, SESSION_PANEL_ID));
            app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
            app.settle(cx);
            app.check(cx, &[SECOND], false, false);
            click(&app, cx, "composer-field");
            let other = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            press(&app, cx, "ctrl-f");
            press(&app, cx, "escape");
            cx.update_window(app.window, |_, w, _| assert!(other.is_focused(w) && other.is_rendered(w))).unwrap();
            app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
            app.settle(cx);
            app.check(cx, &[FIRST], false, false);
            click(&app, cx, "composer-field");
            press(&app, cx, "ctrl-f");
            press(&app, cx, "escape");
            app.check(cx, &[FIRST], false, false);
        });
    }
}

fn choisir_recherche(app: &Fixture, cx: &mut TestAppContext, source: AnyWindowHandle) {
    let title = inser_core::i18n::tr("Find in thread", "Rechercher dans le fil");
    touche(source, cx, "ctrl-k");
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.context_stack().iter().any(|c| c.contains("AgentsPalette")));
        w.input(&format!(">{title}"), cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| {
        let row = w.find(("agents-palette-row", 0usize));
        assert_eq!(row.label(), Some(title));
        assert_eq!(row.selected(), Some(true));
    }).unwrap();
}

pub(crate) fn deux_echap_sans_arret(app: &Fixture, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, _| {
        assert!(w.find(ElementId::Name(format!("composer-{RUNNING}").into())).visible());
        assert!(w.find("find-bar").visible());
        assert!(w.find(SESSION_PANEL_ID).visible());
    }).unwrap();
    touche(window, cx, "escape");
    sans_arret(app, cx);
    cx.update_window(window, |_, w, _| {
        assert!(w.try_find("find-bar").is_none());
        assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true));
    }).unwrap();
    touche(window, cx, "escape");
    sans_arret(app, cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
        assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
    }).unwrap();
}

fn recherches_locales(app: &Fixture, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(window, cx, "ctrl-shift-b");
    touche(window, cx, "ctrl-f");
    deux_echap_sans_arret(app, window, cx);
    touche(window, cx, "ctrl-shift-b");
    recherche_workbench(window, cx);
    deux_echap_sans_arret(app, window, cx);
}

fn recherche_workbench(window: AnyWindowHandle, cx: &mut TestAppContext) {
    let title = inser_core::i18n::tr("Agents: Find in thread", "Agents : rechercher dans le fil");
    cx.update_window(window, |_, w, cx| inser_workbench::palette::open(&format!(">{title}"), w, cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let row = w.find(ElementId::NamedInteger("palette-row".into(), 0));
        assert_eq!(row.label(), Some(title));
        assert_eq!(row.selected(), Some(true));
    }).unwrap();
    touche(window, cx, "enter");
}

fn flo_a03_palette_agents(cx: &mut TestAppContext, language: Language) {
    with_language(language, || {
        let app = tour_actif(cx);
        click(&app, cx, "composer-field");
        for clavier in [true, false] {
            press(&app, cx, "ctrl-shift-b");
            choisir_recherche(&app, cx, app.window);
            if clavier {
                press(&app, cx, "enter");
            } else {
                cx.update_window(app.window, |_, w, cx| w.click(("agents-palette-row", 0usize), cx)).unwrap();
                app.settle(cx);
            }
            deux_echap_sans_arret(&app, app.window, cx);
        }

        // La même session active, avant et après son transfert, avec les deux voies locales.
        recherches_locales(&app, app.window, cx);
        let other = detacher_en_petit(&app, cx, RUNNING);
        app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
        app.settle(cx);
        recherches_locales(&app, other, cx);
    });
}

#[gpui_kit::test]
fn flo_a03_palette_agents_fr(cx: &mut TestAppContext) {
    flo_a03_palette_agents(cx, Language::French);
}

#[gpui_kit::test]
fn flo_a03_palette_agents_en(cx: &mut TestAppContext) {
    flo_a03_palette_agents(cx, Language::English);
}

#[gpui_kit::test]
fn flo_a03_fermeture_colonne_depuis_la_barre(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 1600., 700.);
    set_template(&app, cx, Template::Classic);
    for language in [Language::French, Language::English] {
        with_language(language, || {
            app.check(cx, &[FIRST], true, false);
            click(&app, cx, "composer-field");
            let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            tab_barre(&app, cx);
            press(&app, cx, "enter");
            app.check(cx, &[FIRST], false, false);
            let restored = cx.update_window(app.window, |_, w, _| input.is_focused(w) && input.is_rendered(w)).unwrap();
            press(&app, cx, "ctrl-f");
            assert!(here(&app, cx, "find-bar"), "Ctrl+F après fermeture, focus compositeur : {restored}");
            assert!(restored);
            press(&app, cx, "escape");
            press(&app, cx, "ctrl-shift-b");
            app.check(cx, &[FIRST], true, false);
            click(&app, cx, "agents-search");
            let search = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            press(&app, cx, "ctrl-shift-b");
            app.check(cx, &[FIRST], false, false);
            cx.update_window(app.window, |_, w, _| assert!(search.is_focused(w))).unwrap();
            press(&app, cx, "ctrl-shift-b");
            press(&app, cx, "escape");
            cx.update_window(app.window, |_, w, _| assert!(search.is_focused(w))).unwrap();
            press(&app, cx, "ctrl-shift-b");
        });
    }
}

#[gpui_kit::test]
fn flo_a03_palette_apres_disparition_de_la_fiche(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    for (language, draft) in [(Language::French, "x"), (Language::English, "xx")] {
        with_language(language, || {
            click(&app, cx, "composer-field");
            let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            press(&app, cx, "ctrl-shift-b");
            choisir_recherche(&app, cx, app.window);
            app.resize(cx, 1600., 700.);
            app.resize(cx, 720., 480.);
            app.check(cx, &[FIRST], false, false);
            press(&app, cx, "escape");
            cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w) && input.is_rendered(w))).unwrap();

            press(&app, cx, "ctrl-shift-b");
            choisir_recherche(&app, cx, app.window);
            press(&app, cx, "enter");
            assert!(here(&app, cx, "find-bar"));
            app.resize(cx, 1600., 700.);
            press(&app, cx, "escape");
            cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w) && input.is_rendered(w))).unwrap();
            app.resize(cx, 720., 480.);
            app.check(cx, &[FIRST], false, false);

            press(&app, cx, "ctrl-shift-b");
            choisir_recherche(&app, cx, app.window);
            app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
            app.settle(cx);
            app.check(cx, &[SECOND], false, false);
            press(&app, cx, "enter");
            assert!(here(&app, cx, "find-bar"));
            press(&app, cx, "escape");
            app.check(cx, &[SECOND], false, false);
            cx.update_window(app.window, |_, w, cx| w.input("x", cx)).unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(SECOND).text, draft));
            app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
            app.settle(cx);
            app.check(cx, &[FIRST], false, false);
        });
    }
}

#[gpui_kit::test]
fn flo_a03_menu_et_palette_depuis_la_detachee(cx: &mut TestAppContext) {
    let app = Fixture::titled(cx, 720., 480.);
    let other = detacher_en_petit(&app, cx, SECOND);
    for language in [Language::French, Language::English] {
        with_language(language, || {
            click(&app, cx, "composer-field");
            press(&app, cx, "ctrl-shift-b");
            cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
            touche(other, cx, "ctrl-shift-b");
            tab_to(other, cx, "composer-mode");
            touche(other, cx, "enter");
            touche(other, cx, "ctrl-shift-b");
            touche(other, cx, "ctrl-f");
            cx.update_window(other, |_, w, _| {
                assert!(w.context_stack().iter().any(|c| c.contains("AgentsMenu")));
                assert!(w.try_find("find-bar").is_none());
                assert!(w.try_find(SESSION_PANEL_ID).is_none());
            }).unwrap();
            touche(other, cx, "escape");
            touche(other, cx, "ctrl-shift-b");
            // Ctrl+K depuis la détachée commande la principale, sans toucher à la fiche locale.
            choisir_recherche(&app, cx, other);
            press(&app, cx, "enter");
            assert!(here(&app, cx, "find-bar"));
            press(&app, cx, "escape");
            press(&app, cx, "escape");
            app.check(cx, &[FIRST], false, false);
            cx.update_window(other, |_, w, _| {
                assert!(w.try_find("find-bar").is_none());
                assert!(w.find(SESSION_PANEL_ID).visible());
            }).unwrap();
            // Le dernier arrêt de Tab de la principale peut aussi être hors d’Agents.
            tab_barre(&app, cx);
            choisir_recherche(&app, cx, other);
            press(&app, cx, "enter");
            assert!(here(&app, cx, "find-bar"), "la barre globale ne doit pas perdre la commande");
            press(&app, cx, "escape");
            touche(other, cx, "ctrl-shift-b");
        });
    }
}

pub(crate) fn tour_actif(cx: &mut TestAppContext) -> Fixture {
    cx.update(inser_workbench::init);
    let app = Fixture::titled(cx, 720., 480.);
    app.store.update(cx, |s, cx| s.open_session(RUNNING, false, cx));
    app.settle(cx);
    app
}

fn fermer_recherche_seule(app: &Fixture, window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, _| {
        assert!(w.find("find-bar").visible());
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
    }).unwrap();
    touche(window, cx, "escape");
    sans_arret(app, cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("find-bar").is_none());
        assert!(w.context_stack().iter().any(|c| c.contains("AgentsComposer")));
        assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
    }).unwrap();
}

fn tab_depuis_fiche(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(window, cx, "ctrl-shift-b");
    cx.update_window(window, |_, w, _| assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true))).unwrap();
    tab_to(window, cx, id);
    cx.update_window(window, |_, w, _| assert_eq!(w.find(id).focused(), Some(true))).unwrap();
}

fn tab_dans_fil(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    tab_depuis_fiche(window, cx, id);
    cx.update_window(window, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_none())).unwrap();
}

fn flo_a04_studio_tab_puis_palette_agents(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    set_template(&app, cx, Template::Studio);
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = 17));
    app.settle(cx);
    tab_depuis_fiche(app.window, cx, "pane-0-more");
    assert!(here(&app, cx, SESSION_PANEL_ID));
    choisir_recherche(&app, cx, app.window);
    press(&app, cx, "enter");
    deux_echap_sans_arret(&app, app.window, cx);
}

#[gpui_kit::test]
fn flo_a04_studio_tab_puis_palette_agents_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a04_studio_tab_puis_palette_agents(cx));
}

#[gpui_kit::test]
fn flo_a04_studio_tab_puis_palette_agents_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a04_studio_tab_puis_palette_agents(cx));
}

fn flo_a04_detachee_tab_puis_recherche(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.store.update(cx, |s, cx| s.choose_mode(RUNNING, inser_agents::harness::PermissionMode::Auto, cx));
    let other = detacher_en_petit(&app, cx, RUNNING);
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    app.settle(cx);
    touche(other, cx, "ctrl-alt-b");
    tab_dans_fil(other, cx, "composer-mode");
    cx.update_window(other, |_, w, cx| {
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
        assert_eq!(w.find("composer-mode").label(), Some("Auto"));
        assert!(w.find("agents-window-context-open").visible());
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(RUNNING)), &ReviewTab::Changes);
    }).unwrap();
    touche(other, cx, "ctrl-f");
    fermer_recherche_seule(&app, other, cx);
    tab_dans_fil(other, cx, "composer-mode");
    recherche_workbench(other, cx);
    fermer_recherche_seule(&app, other, cx);
    // Témoin positif sur le même tour, sans superposition.
    cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(other, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a04_detachee_tab_puis_recherche_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a04_detachee_tab_puis_recherche(cx));
}

#[gpui_kit::test]
fn flo_a04_detachee_tab_puis_recherche_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a04_detachee_tab_puis_recherche(cx));
}

fn flo_a04_palette_depuis_la_detachee_vers_le_tour_principal(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(SwitchProbe(false)));
    let app = tour_actif(cx);
    let other = detacher_en_petit(&app, cx, SECOND);
    click(&app, cx, "composer-field");
    press(&app, cx, "ctrl-shift-b");
    cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
    choisir_recherche(&app, cx, other);
    cx.read(|cx| assert!(cx.global::<SwitchProbe>().0));
    press(&app, cx, "enter");
    deux_echap_sans_arret(&app, app.window, cx);
}

#[gpui_kit::test]
fn flo_a04_palette_depuis_la_detachee_vers_le_tour_principal_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a04_palette_depuis_la_detachee_vers_le_tour_principal(cx));
}

#[gpui_kit::test]
fn flo_a04_palette_depuis_la_detachee_vers_le_tour_principal_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a04_palette_depuis_la_detachee_vers_le_tour_principal(cx));
}

fn flo_a04_principale_tab_recherche_et_retour_en_colonne(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    tab_dans_fil(app.window, cx, "composer-mode");
    recherche_workbench(app.window, cx);
    fermer_recherche_seule(&app, app.window, cx);
    tab_dans_fil(app.window, cx, "composer-mode");
    press(&app, cx, "ctrl-f");
    fermer_recherche_seule(&app, app.window, cx);
    click(&app, cx, "composer-field");
    let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    tab_dans_fil(app.window, cx, "composer-mode");
    press(&app, cx, "ctrl-shift-b");
    press(&app, cx, "ctrl-f");
    assert!(here(&app, cx, SESSION_PANEL_ID));
    app.resize(cx, 1600., 700.);
    assert!(here(&app, cx, "find-bar"));
    press(&app, cx, "escape");
    app.check(cx, &[RUNNING], true, false);
    cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w) && input.is_rendered(w))).unwrap();
    app.resize(cx, 720., 480.);
    app.check(cx, &[RUNNING], false, false);
    assert!(app.mock.calls_to("harness_stop").is_empty());
}

#[gpui_kit::test]
fn flo_a04_principale_tab_recherche_et_retour_en_colonne_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a04_principale_tab_recherche_et_retour_en_colonne(cx));
}

#[gpui_kit::test]
fn flo_a04_principale_tab_recherche_et_retour_en_colonne_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a04_principale_tab_recherche_et_retour_en_colonne(cx));
}

pub(crate) fn sans_arret(app: &Fixture, cx: &mut TestAppContext) {
    assert!(app.mock.calls_to("harness_stop").is_empty(), "arrêt involontaire");
    for method in ["harness_interrupt", "harness_send", "harness_steer", "harness_start"] {
        assert!(app.mock.calls_to(method).is_empty(), "{method}");
    }
    cx.read(|cx| assert!(app.store.read(cx).can_stop_turn(RUNNING)));
}

fn echap_sur_poignee(cx: &mut TestAppContext, template: Template, detached: bool) {
    let app = tour_actif(cx);
    set_template(&app, cx, template);
    let (window, handle) = if detached {
        (detacher_en_petit(&app, cx, RUNNING), "agents-window-context-handle")
    } else {
        (app.window, "agents-context-handle")
    };
    cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(window, cx, "ctrl-alt-b");
    app.settle(cx);
    for keys in [["ctrl-f", "ctrl-shift-b"], ["ctrl-shift-b", "ctrl-f"]] {
        for key in keys {
            touche(window, cx, key);
        }
        cx.update_window(window, |_, w, _| {
            assert!(w.find("find-bar").visible() && w.find(SESSION_PANEL_ID).visible());
        }).unwrap();
        tab_to(window, cx, handle);
        cx.update_window(window, |_, w, _| assert_eq!(w.find(handle).focused(), Some(true))).unwrap();
        fermer_recherche_seule(&app, window, cx);
        cx.update_window(window, |_, w, _| assert!(w.find(handle).visible())).unwrap();
    }
    touche(window, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a11_poignee_principale_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || echap_sur_poignee(cx, Template::Classic, false));
}

#[gpui_kit::test]
fn flo_a11_poignee_detachee_en(cx: &mut TestAppContext) {
    with_language(Language::English, || echap_sur_poignee(cx, Template::Studio, true));
}

fn flo_a05_inverse(cx: &mut TestAppContext, template: Template, detached: bool) {
    let app = tour_actif(cx);
    set_template(&app, cx, template);
    let (window, handle) = if detached {
        (detacher_en_petit(&app, cx, RUNNING), "agents-window-context-handle")
    } else {
        (app.window, "agents-context-handle")
    };
    cx.update_window(window, |_, w, cx| {
        w.click("composer-field", cx);
        w.input("Keep this draft", cx);
    }).unwrap();
    cx.run_until_parked();
    app.check_draft(cx, RUNNING);
    touche(window, cx, "ctrl-alt-b");
    app.settle(cx);
    for id in [handle, "composer-mode"] {
        touche(window, cx, "ctrl-f");
        touche(window, cx, "ctrl-shift-b");
        tab_to(window, cx, id);
        if id == handle {
            let grip = cx.update_window(window, |_, w, cx| {
                assert!(w.try_find(SESSION_PANEL_ID).is_none(), "Tab a traversé le fil");
                w.focused(cx).unwrap()
            }).unwrap();
            touche(window, cx, "left");
            touche(window, cx, "right");
            touche(window, cx, "ctrl-alt-b");
            app.settle(cx);
            fermer_recherche_seule(&app, window, cx);

            // Revenir directement à la poignée sans traverser le corps du fil.
            touche(window, cx, "ctrl-alt-b");
            app.settle(cx);
            touche(window, cx, "ctrl-f");
            touche(window, cx, "ctrl-shift-b");
            cx.update_window(window, |_, w, cx| {
                assert!(grip.is_rendered(w));
                w.focus(&grip, cx);
                w.render_frame(cx);
                assert_eq!(w.find(handle).focused(), Some(true));
                assert!(w.find(SESSION_PANEL_ID).visible());
            }).unwrap();
            touche(window, cx, "ctrl-alt-b");
            app.settle(cx);
            deux_echap_sans_arret(&app, window, cx);
        } else {
            fermer_recherche_seule(&app, window, cx);
        }
        app.check_draft(cx, RUNNING);
    }
    cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(window, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
    app.check_draft(cx, RUNNING);
}

#[gpui_kit::test]
fn flo_a05_detachee_classique_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a05_inverse(cx, Template::Classic, true));
}

#[gpui_kit::test]
fn flo_a05_detachee_studio_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a05_inverse(cx, Template::Studio, true));
}

#[gpui_kit::test]
fn flo_a05_principale_studio_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a05_inverse(cx, Template::Studio, false));
}

#[gpui_kit::test]
fn flo_a05_principale_classique_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a05_inverse(cx, Template::Classic, false));
}

#[gpui_kit::test]
fn flo_a05_detachee_classique_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a05_inverse(cx, Template::Classic, true));
}

#[gpui_kit::test]
fn flo_a05_detachee_studio_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a05_inverse(cx, Template::Studio, true));
}

#[gpui_kit::test]
fn flo_a05_principale_studio_en(cx: &mut TestAppContext) {
    with_language(Language::English, || flo_a05_inverse(cx, Template::Studio, false));
}

#[gpui_kit::test]
fn flo_a05_principale_classique_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || flo_a05_inverse(cx, Template::Classic, false));
}

#[gpui_kit::test]
fn flo_a05_menu_composition_et_bouton_arret(cx: &mut TestAppContext) {
    use gpui_kit::{EntityInputHandler as _, component::WindowExt as _};
    let app = tour_actif(cx);
    tab_dans_fil(app.window, cx, "composer-mode");
    press(&app, cx, "enter");
    cx.update_window(app.window, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("AgentsMenu")))).unwrap();
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    let input = cx.update_window(app.window, |_, w, cx| {
        for _ in 0..64 {
            if w.context_stack().iter().any(|c| c.contains("AgentsComposer")) && w.has_focused_input(cx) {
                break;
            }
            w.press("tab", cx);
        }
        let input = w.focused_input(cx).unwrap().as_textarea().unwrap().clone();
        input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "ni", Some(2..2), w, cx));
        input
    }).unwrap();
    app.settle(cx);
    cx.read(|cx| assert!(input.read(cx).is_composing()));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    cx.read(|cx| assert!(!input.read(cx).is_composing()));
    press(&app, cx, "ctrl-shift-b");
    assert!(here(&app, cx, SESSION_PANEL_ID));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    cx.read(|cx| assert_eq!(input.read(cx).value(), "ni"));
    // À 720 px la fiche recouvre le bouton. Le laisser accessible sous la recherche.
    press(&app, cx, "ctrl-f");
    assert!(here(&app, cx, "find-bar"));
    click(&app, cx, "composer-stop");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
    assert!(here(&app, cx, "find-bar"));
}

#[gpui_kit::test]
fn flo_a05_fenetre_et_session_entre_deux_echap(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    let other = detacher_en_petit(&app, cx, SECOND);
    for window in [app.window, other] {
        cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
        touche(window, cx, "ctrl-shift-b");
        touche(window, cx, "ctrl-f");
        touche(window, cx, "escape");
        sans_arret(&app, cx);
    }
    tab_to(other, cx, "composer-mode");
    touche(other, cx, "escape");
    sans_arret(&app, cx);
    cx.update_window(other, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_none())).unwrap();
    assert!(here(&app, cx, SESSION_PANEL_ID));
    for id in [FIRST, RUNNING] {
        app.store.update(cx, |s, cx| s.open_session(id, false, cx));
        app.settle(cx);
        assert!(!here(&app, cx, SESSION_PANEL_ID));
    }
    app.press_in_composer(cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a05_recherche_seule_et_fiche_seule(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    for key in ["ctrl-f", "ctrl-shift-b"] {
        press(&app, cx, key);
        cx.update_window(app.window, |_, w, cx| {
            for _ in 0..64 {
                w.press("tab", cx);
                if input.is_focused(w) { return; }
            }
            panic!("Tab n'atteint pas le compositeur");
        }).unwrap();
        if key == "ctrl-f" {
            assert!(here(&app, cx, "find-bar"));
        } else {
            assert!(!here(&app, cx, SESSION_PANEL_ID));
            press(&app, cx, "ctrl-shift-b");
            assert!(here(&app, cx, SESSION_PANEL_ID));
        }
        press(&app, cx, "escape");
        sans_arret(&app, cx);
        assert!(!here(&app, cx, "find-bar") && !here(&app, cx, SESSION_PANEL_ID));
        app.check_draft(cx, RUNNING);
    }
    press(&app, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a05_volet_actif_et_barre_globale(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    set_template(&app, cx, Template::Classic);
    app.resize(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        s.set_layout(Layout::Cols, cx);
        s.open_session(SECOND, true, cx);
    });
    app.settle(cx);
    app.check(cx, &[RUNNING, SECOND], false, false);
    app.toggle(cx);
    tab_barre(&app, cx);
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    app.check(cx, &[RUNNING, SECOND], false, false);
    app.toggle(cx);
    app.store.update(cx, |s, cx| s.focus_pane(0, cx));
    app.settle(cx);
    app.check(cx, &[RUNNING, SECOND], false, false);
    cx.read(|cx| assert_eq!(super::panel_session(app.store.read(cx)), Some(RUNNING)));
    app.toggle(cx);
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    app.check(cx, &[RUNNING, SECOND], false, false);
}

#[gpui_kit::test]
fn flo_a05_la_fiche_distante_ne_bloque_pas_l_arret_local(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    let other = detacher_en_petit(&app, cx, SECOND);
    app.type_draft(cx, RUNNING);
    press(&app, cx, "ctrl-shift-b");
    assert!(here(&app, cx, SESSION_PANEL_ID));
    cx.update_window(app.window, |_, w, cx| {
        // Le milieu du champ est sous la fiche. Cliquer sur son bord libre.
        let field = w.find("composer-field").bounds();
        assert!(field.left() + px(4.) < w.find(SESSION_PANEL_ID).bounds().left());
        w.click_at("composer-field", gpui_kit::point(px(4.), px(4.)), cx);
    }).unwrap();
    app.settle(cx);
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    sans_arret(&app, cx);
    app.check_draft(cx, RUNNING);
    cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
    touche(other, cx, "ctrl-shift-b");
    touche(other, cx, "ctrl-f");
    press(&app, cx, "escape");
    let stops = app.mock.calls_to("harness_stop");
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0]["taskId"], RUNNING);
    app.check_draft(cx, RUNNING);
    cx.update_window(other, |_, w, _| {
        assert!(w.find(SESSION_PANEL_ID).visible());
        assert!(w.find("find-bar").visible());
    }).unwrap();
}

fn renommer_depuis_menu(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window, |_, w, cx| w.right_click(format!("agents-session-card-{RUNNING}"), cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        let label = inser_core::i18n::tr("Rename…", "Renommer…");
        let row = (0..20).map(|i| format!("menu-top-{i}"))
            .find(|id| w.try_find(id.clone()).is_some_and(|r| r.label() == Some(label))).unwrap();
        w.click(row, cx);
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.find("agents-session-rename").visible());
        w.input("Titre provisoire", cx);
    }).unwrap();
    app.settle(cx);
}

fn annuler_titre(cx: &mut TestAppContext, template: Template) {
    let app = tour_actif(cx);
    set_template(&app, cx, template);
    // Épinglée, sa carte reste en haut de la liste quel que soit le template.
    app.store.update(cx, |s, cx| s.pin_session(RUNNING, true, cx));
    app.settle(cx);
    app.type_draft(cx, RUNNING);
    let initial = cx.read(|cx| app.store.read(cx).title_of(RUNNING));
    press(&app, cx, "ctrl-f");
    press(&app, cx, "ctrl-shift-b");
    renommer_depuis_menu(&app, cx);
    assert!(here(&app, cx, SESSION_PANEL_ID) && here(&app, cx, "find-bar"));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, "agents-session-rename"));
    deux_echap_sans_arret(&app, app.window, cx);
    click(&app, cx, "composer-field");
    app.check_draft(cx, RUNNING);
    cx.read(|cx| assert_eq!(app.store.read(cx).title_of(RUNNING), initial));
    renommer_depuis_menu(&app, cx);
    press(&app, cx, "enter");
    cx.read(|cx| assert_eq!(app.store.read(cx).title_of(RUNNING), "Titre provisoire"));
    sans_arret(&app, cx);
}

#[gpui_kit::test]
fn flo_a06_annulation_classique_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || annuler_titre(cx, Template::Classic));
}

#[gpui_kit::test]
fn flo_a06_annulation_studio_en(cx: &mut TestAppContext) {
    with_language(Language::English, || annuler_titre(cx, Template::Studio));
}

pub(crate) fn menu_visible(window: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
    cx.update_window(window, |_, w, _| w.try_find(("mode", 0usize)).is_some_and(|r| r.visible())).unwrap()
}

fn reactiver_menu(cx: &mut TestAppContext, template: Template) {
    let app = tour_actif(cx);
    set_template(&app, cx, template);
    // Épinglée, sa carte reste en haut de la liste quel que soit le template.
    app.store.update(cx, |s, cx| s.pin_session(RUNNING, true, cx));
    app.settle(cx);
    app.type_draft(cx, RUNNING);
    let other = detacher_en_petit(&app, cx, RUNNING);
    tab_dans_fil(other, cx, "composer-mode");
    touche(other, cx, "enter");
    assert!(menu_visible(other, cx));
    cx.update_window(app.window, |_, w, cx| w.click(format!("agents-session-card-{RUNNING}"), cx)).unwrap();
    app.settle(cx);
    cx.update_window(other, |_, w, cx| w.render_frame(cx)).unwrap();
    assert!(menu_visible(other, cx));
    cx.update_window(other, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("AgentsMenu")))).unwrap();
    touche(other, cx, "escape");
    sans_arret(&app, cx);
    assert!(!menu_visible(other, cx));
    cx.update_window(other, |_, w, _| {
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
        assert_eq!(w.find("composer-mode").focused(), Some(true));
    }).unwrap();
    touche(other, cx, "escape");
    sans_arret(&app, cx);
    touche(other, cx, "ctrl-shift-b");
    cx.update_window(other, |_, w, _| assert!(w.find(SESSION_PANEL_ID).visible())).unwrap();
    touche(other, cx, "escape");
    sans_arret(&app, cx);
    cx.update_window(other, |_, w, cx| {
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
        w.click("composer-field", cx);
    }).unwrap();
    touche(other, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
    app.check_draft(cx, RUNNING);
}

#[gpui_kit::test]
fn flo_a06_reactivation_classique_en(cx: &mut TestAppContext) {
    with_language(Language::English, || reactiver_menu(cx, Template::Classic));
}

#[gpui_kit::test]
fn flo_a06_reactivation_studio_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || reactiver_menu(cx, Template::Studio));
}

#[gpui_kit::test]
fn flo_a10_fermer_revue_detachee_sans_recherche(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    let other = detacher_en_petit(&app, cx, RUNNING);
    touche(other, cx, "ctrl-alt-b");
    tab_to(other, cx, "agents-window-context-handle");
    let grip = cx.update_window(other, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    touche(other, cx, "ctrl-shift-b");
    cx.update_window(other, |_, w, cx| {
        assert!(w.find(SESSION_PANEL_ID).visible());
        w.focus(&grip, cx);
        w.render_frame(cx);
    }).unwrap();
    touche(other, cx, "ctrl-alt-b");
    cx.update_window(other, |_, w, _| assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true))).unwrap();
    touche(other, cx, "escape");
    sans_arret(&app, cx);
    cx.update_window(other, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_none())).unwrap();
}

#[gpui_kit::test]
fn flo_a10_question_pendant_la_consultation(cx: &mut TestAppContext) {
    use inser_agents::harness::{Question, QuestionOption, QuestionRequest};
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    press(&app, cx, "ctrl-shift-b");
    app.store.update(cx, |s, cx| {
        let request = QuestionRequest {
            id: "demande".into(), task_id: RUNNING.into(), turn: 1,
            questions: vec![Question {
                id: "choix".into(), header: "Tests".into(), question: "Lesquels ?".into(), multi_select: false,
                options: vec![QuestionOption { label: "Unitaires".into(), description: String::new() }],
            }],
        };
        s.questions.insert(request.id.clone(), request);
        cx.notify();
    });
    app.settle(cx);
    assert!(here(&app, cx, SESSION_PANEL_ID));
    tab_to(app.window, cx, "question-skip");
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    cx.update_window(app.window, |_, w, _| {
        assert!(w.find("question-skip").visible());
        assert_eq!(w.find("question-skip").focused(), Some(true));
    }).unwrap();
    assert!(app.mock.calls_to("harness_answer_question").is_empty());
    app.check_draft(cx, RUNNING);
    sans_arret(&app, cx);
}

#[gpui_kit::test]
fn flo_a10_ouverture_avant_le_rendu_du_focus(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    tab_to(app.window, cx, "composer-mode");
    cx.update_window(app.window, |_, w, cx| {
        // Le retour au champ et la commande précèdent tous deux le prochain rendu.
        w.focus(&input, cx);
        super::toggle_session_panel(w, cx);
        w.render_frame(cx);
        assert!(w.find(SESSION_PANEL_ID).visible());
    }).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true))).unwrap();
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    app.check_draft(cx, RUNNING);
}

#[gpui_kit::test]
fn flo_a10_retour_programmatique_et_brouillon(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    press(&app, cx, "ctrl-shift-b");
    assert!(here(&app, cx, SESSION_PANEL_ID));
    retour_au_compositeur(&app, cx);
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    for width in [2000., 720.] {
        app.resize(cx, width, 480.);
        assert_eq!(here(&app, cx, SESSION_PANEL_ID), width == 2000.);
        cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w) && input.is_rendered(w))).unwrap();
        app.check_draft(cx, RUNNING);
        sans_arret(&app, cx);
    }
}

fn retour_au_compositeur(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window, |_, w, cx| {
        use inser_agents::thread::nav::ThreadNav;
        let from = w.focused(cx).unwrap();
        ThreadNav::global(cx).update(cx, |nav, cx| nav.request_composer(RUNNING, from, cx));
    }).unwrap();
    app.settle(cx);
}

#[gpui_kit::test]
fn flo_a06_menu_apres_changement_de_focus(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    let input = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    click(&app, cx, "composer-mode");
    assert!(menu_visible(app.window, cx));
    retour_au_compositeur(&app, cx);
    cx.update_window(app.window, |_, w, _| assert!(input.is_focused(w))).unwrap();
    assert!(menu_visible(app.window, cx));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!menu_visible(app.window, cx));
    app.check_draft(cx, RUNNING);
    press(&app, cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a06_filtre_local_puis_recherche_et_fiche(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    click(&app, cx, "agents-search");
    let search = cx.update_window(app.window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    click(&app, cx, "composer-field");
    press(&app, cx, "ctrl-shift-b");
    press(&app, cx, "ctrl-f");
    cx.update_window(app.window, |_, w, cx| {
        w.focus(&search, cx);
        w.render_frame(cx);
        w.input("test", cx);
    }).unwrap();
    app.settle(cx);
    cx.read(|cx| assert_eq!(app.store.read(cx).session_query, "test"));
    terminer_composition(&app, cx);
    cx.read(|cx| assert_eq!(app.store.read(cx).session_query, "testni"));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    cx.read(|cx| assert!(app.store.read(cx).session_query.is_empty()));
    cx.update_window(app.window, |_, w, _| assert!(search.is_focused(w))).unwrap();
    deux_echap_sans_arret(&app, app.window, cx);
}

fn terminer_composition(app: &Fixture, cx: &mut TestAppContext) {
    use gpui_kit::{EntityInputHandler as _, component::WindowExt as _};
    let input = cx.update_window(app.window, |_, w, cx| {
        let input = w.focused_input(cx).unwrap().as_input().unwrap().clone();
        input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "ni", Some(2..2), w, cx));
        input
    }).unwrap();
    app.settle(cx);
    let marked = cx.read(|cx| {
        assert!(input.read(cx).is_composing());
        input.read(cx).value()
    });
    press(app, cx, "escape");
    sans_arret(app, cx);
    cx.read(|cx| assert!(!input.read(cx).is_composing()));
    cx.read(|cx| assert_eq!(input.read(cx).value(), marked));
}

#[gpui_kit::test]
fn flo_a06_composition_puis_annulation_locale(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    let initial = cx.read(|cx| app.store.read(cx).title_of(RUNNING));
    click(&app, cx, "composer-field");
    press(&app, cx, "ctrl-shift-b");
    press(&app, cx, "ctrl-f");
    renommer_depuis_menu(&app, cx);
    assert!(here(&app, cx, SESSION_PANEL_ID) && here(&app, cx, "find-bar"));
    terminer_composition(&app, cx);
    assert!(here(&app, cx, "agents-session-rename"));
    assert!(here(&app, cx, SESSION_PANEL_ID) && here(&app, cx, "find-bar"));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, "agents-session-rename"));
    deux_echap_sans_arret(&app, app.window, cx);
    click(&app, cx, "composer-field");
    cx.read(|cx| assert_eq!(app.store.read(cx).title_of(RUNNING), initial));
}

#[gpui_kit::test]
fn flo_a06_menu_visible_devant_recherche_et_fiche(cx: &mut TestAppContext) {
    use inser_agents::thread::nav::ThreadNav;
    let app = tour_actif(cx);
    tab_dans_fil(app.window, cx, "composer-mode");
    press(&app, cx, "enter");
    // Réouvrir la fiche pendant que le menu est encore affiché.
    app.toggle(cx);
    assert!(here(&app, cx, SESSION_PANEL_ID));
    cx.update(|cx| ThreadNav::global(cx).update(cx, |nav, cx| nav.request_find(RUNNING, cx)));
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("AgentsFindBar")))).unwrap();
    assert!(menu_visible(app.window, cx));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!menu_visible(app.window, cx));
    deux_echap_sans_arret(&app, app.window, cx);
}

#[gpui_kit::test]
fn flo_a06_selection_de_liste_et_menu_contextuel(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    click(&app, cx, "composer-field");
    press(&app, cx, "ctrl-f");
    press(&app, cx, "ctrl-shift-b");
    cx.update_window(app.window, |_, w, cx| w.right_click(format!("agents-session-card-{RUNNING}"), cx)).unwrap();
    app.settle(cx);
    assert!(here(&app, cx, "menu"));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, "menu"));
    press(&app, cx, "ctrl-a");
    let selected = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| {
        w.find(format!("agents-session-card-{FIRST}")).selected()
    }).unwrap();
    assert_eq!(selected(cx), Some(true));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert_eq!(selected(cx), Some(false));
    deux_echap_sans_arret(&app, app.window, cx);
}

#[gpui_kit::test]
fn flo_a06_menu_temporaire_apres_retour_au_compositeur(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    click(&app, cx, "composer-attach");
    assert!(here(&app, cx, "attach-files"));
    retour_au_compositeur(&app, cx);
    assert!(here(&app, cx, "attach-files"));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, "attach-files"));
}

#[gpui_kit::test]
fn flo_a06_commande_locale_avant_la_recherche(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    click(&app, cx, "composer-field");
    press(&app, cx, "ctrl-f");
    press(&app, cx, "ctrl-shift-b");
    cx.update_window(app.window, |_, w, cx| {
        for _ in 0..64 {
            w.press("tab", cx);
            if w.context_stack().iter().any(|c| c.contains("AgentsComposer")) && w.context_stack().iter().any(|c| c.contains("Input")) {
                w.input("/mcp", cx);
                return;
            }
        }
        panic!("compositeur inaccessible");
    }).unwrap();
    app.settle(cx);
    let command = r#"Name("mentions")-c:mcp"#;
    assert!(here(&app, cx, command));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, command));
    fermer_recherche_seule(&app, app.window, cx);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(RUNNING).text, "/mcp"));
}

#[gpui_kit::test]
fn flo_a06_menu_de_l_autre_fenetre_sans_effet_local(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    let other = detacher_en_petit(&app, cx, SECOND);
    tab_dans_fil(other, cx, "composer-mode");
    touche(other, cx, "enter");
    assert!(menu_visible(other, cx));
    app.type_draft(cx, RUNNING);
    press(&app, cx, "ctrl-f");
    press(&app, cx, "ctrl-shift-b");
    deux_echap_sans_arret(&app, app.window, cx);
    assert!(menu_visible(other, cx));
    app.press_in_composer(cx, "escape");
    let stops = app.mock.calls_to("harness_stop");
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0]["taskId"], RUNNING);
    assert!(menu_visible(other, cx));
    touche(other, cx, "escape");
    assert!(!menu_visible(other, cx));
    cx.update_window(other, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_none())).unwrap();
    app.check_draft(cx, RUNNING);
}

impl Fixture {
    pub(crate) fn demande_en_attente(&self, cx: &mut TestAppContext) {
        self.store.update(cx, |s, cx| {
            s.cards.insert("demande".into(), serde_json::from_value(serde_json::json!({
                "id": "demande", "taskId": RUNNING, "turn": 1, "kind": "tool",
                "name": "fs.write", "summary": "test", "groupable": true
            })).unwrap());
            cx.notify();
        });
        self.settle(cx);
    }
}

fn choisir_citation(app: &Fixture, cx: &mut TestAppContext, clavier: bool) {
    use inser_agents_ui::thread::references::quotable_messages;
    click(app, cx, "composer-field");
    cx.update_window(app.window, |_, w, cx| w.input("Keep this draft @#hub", cx)).unwrap();
    app.settle(cx);
    let option = format!(r#"Name("mentions")-q:{FIRST}"#);
    assert!(here(app, cx, &option));
    if clavier {
        press(app, cx, "enter");
    } else {
        click(app, cx, option);
    }
    assert!(here(app, cx, "reference-panel"));
    let seq = cx.read(|cx| quotable_messages(app.store.read(cx), FIRST).unwrap()[0].0);
    click(app, cx, format!("reference-message-{seq}"));
    assert!(here(app, cx, "reference-field"));
}

fn citation_et_recherche(cx: &mut TestAppContext, template: Template, clavier: bool) {
    use gpui_kit::component::WindowExt as _;
    let app = tour_actif(cx);
    set_template(&app, cx, template);
    choisir_citation(&app, cx, clavier);
    press(&app, cx, "ctrl-f");
    assert!(here(&app, cx, "find-bar"));
    click(&app, cx, "reference-field");
    cx.update_window(app.window, |_, w, cx| {
        let field = w.focused_input(cx).unwrap().as_textarea().unwrap().clone();
        let source = inser_agents_ui::thread::references::quotable_messages(app.store.read(cx), FIRST).unwrap();
        assert_eq!(field.read(cx).value().as_ref(), source[0].2.as_str());
    }).unwrap();
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    assert!(!here(&app, cx, "find-bar"));
    assert!(here(&app, cx, "reference-field"));
    click(&app, cx, "reference-field");
    press(&app, cx, "ctrl-a");
    press(&app, cx, "shift-escape");
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    click(&app, cx, "reference-quote");
    cx.update(|cx| {
        use inser_agents_ui::thread::references::{Pick, QuoteDesk};
        let desk = QuoteDesk::global(cx);
        let choice = desk.read(cx).picking(RUNNING).unwrap();
        assert!(choice.previewing && choice.refusal.is_none());
        assert!(matches!(&choice.pick, Pick::Thread { range: Some(range), .. } if !range.is_empty()));
    });
    cx.update_window(app.window, |_, w, _| {
        let dock = w.find("thread-dock").bounds();
        for id in ["reference-cancel", "reference-preview-toggle"] {
            let button = w.find(id).bounds();
            assert!(dock.contains(&button.origin) && dock.contains(&button.bottom_right()), "{id} hors du volet : {button:?}, {dock:?}");
        }
    }).unwrap();
    click(&app, cx, "reference-cancel");
    assert!(!here(&app, cx, "reference-panel"));
    sans_arret(&app, cx);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(RUNNING).text, "Keep this draft "));
    app.press_in_composer(cx, "escape");
    assert_eq!(app.mock.calls_to("harness_stop").len(), 1);
}

#[gpui_kit::test]
fn flo_a07_citation_clavier_studio_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || citation_et_recherche(cx, Template::Studio, true));
}

#[gpui_kit::test]
fn flo_a07_citation_clic_classique_en(cx: &mut TestAppContext) {
    with_language(Language::English, || citation_et_recherche(cx, Template::Classic, false));
}

fn citation_et_fiche(cx: &mut TestAppContext, inverse: bool) {
    use gpui_kit::{EntityInputHandler as _, component::WindowExt as _};
    let app = tour_actif(cx);
    set_template(&app, cx, if inverse { Template::Classic } else { Template::Studio });
    app.resize(cx, 720., 820.);
    choisir_citation(&app, cx, inverse);
    click(&app, cx, "reference-field");
    let field = cx.update_window(app.window, |_, w, cx| w.focused_input(cx).unwrap().as_textarea().unwrap().clone()).unwrap();
    let mut keys = ["ctrl-shift-b", "ctrl-f"];
    if inverse {
        keys.reverse();
    }
    for key in keys {
        press(&app, cx, key);
    }
    cx.update_window(app.window, |_, w, cx| {
        for _ in 0..64 {
            w.press("tab", cx);
            if w.focused_input(cx).and_then(|i| i.as_textarea().cloned()) == Some(field.clone()) {
                field.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "ni", Some(2..2), w, cx));
                return;
            }
        }
        panic!("Tab n'atteint pas la citation");
    }).unwrap();
    app.settle(cx);
    cx.read(|cx| assert!(field.read(cx).is_composing()));
    press(&app, cx, "escape");
    sans_arret(&app, cx);
    cx.read(|cx| assert!(!field.read(cx).is_composing()));
    assert!(!here(&app, cx, SESSION_PANEL_ID));
    fermer_recherche_seule(&app, app.window, cx);
    assert!(here(&app, cx, "reference-field"));
}

#[gpui_kit::test]
fn flo_a07_citation_fiche_recherche_studio_en(cx: &mut TestAppContext) {
    with_language(Language::English, || citation_et_fiche(cx, false));
}

#[gpui_kit::test]
fn flo_a07_citation_recherche_fiche_classique_fr(cx: &mut TestAppContext) {
    with_language(Language::French, || citation_et_fiche(cx, true));
}

#[gpui_kit::test]
fn flo_a07_approbation_au_clavier_devant_recherche_et_fiche(cx: &mut TestAppContext) {
    use inser_agents::thread::nav::ThreadNav;
    with_language(Language::English, || {
        let app = tour_actif(cx);
        set_template(&app, cx, Template::Studio);
        app.type_draft(cx, RUNNING);
        app.demande_en_attente(cx);
        tab_dans_fil(app.window, cx, "approval-more-trigger");
        press(&app, cx, "enter");
        press(&app, cx, "down");
        // Réouvrir la fiche pendant que le menu est encore affiché.
        app.toggle(cx);
        assert!(here(&app, cx, SESSION_PANEL_ID));
        cx.update(|cx| ThreadNav::global(cx).update(cx, |nav, cx| nav.request_find(RUNNING, cx)));
        app.settle(cx);
        cx.update_window(app.window, |_, w, _| {
            assert!(w.find(("approval-more", 0usize)).visible());
            assert!(w.context_stack().iter().any(|c| c.contains("AgentsFindBar")));
        }).unwrap();
        press(&app, cx, "escape");
        sans_arret(&app, cx);
        cx.update_window(app.window, |_, w, _| {
            assert!(w.try_find(("approval-more", 0usize)).is_none());
            assert!(w.find("approval-more-trigger").visible());
        }).unwrap();
        deux_echap_sans_arret(&app, app.window, cx);
        assert!(app.mock.calls_to("harness_answer").is_empty());
        app.check_draft(cx, RUNNING);
    });
}

#[gpui_kit::test]
fn flo_a07_interruption_explicite_au_champ_principal(cx: &mut TestAppContext) {
    let app = tour_actif(cx);
    app.type_draft(cx, RUNNING);
    press(&app, cx, "shift-escape");
    let calls = app.mock.calls_to("harness_interrupt");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], RUNNING);
    assert!(app.mock.calls_to("harness_stop").is_empty());
    app.check_draft(cx, RUNNING);
}

mod flo_a09 {
    use super::*;
    use inser_agents::model_choice::ModelChoice;
    use inser_agents::store::ComposedMessage;

    fn file(cx: &mut TestAppContext, template: Template, detached: bool) -> (Fixture, AnyWindowHandle) {
        cx.update(inser_workbench::init);
        let options = MockOptions { steering: Some(Default::default()), ..MockOptions::instant() };
        let app = Fixture::with_mock(cx, 720., 480., true, options);
        app.store.update(cx, |s, cx| s.open_session(RUNNING, false, cx));
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = 17));
        set_template(&app, cx, template);
        let window = if detached { detacher_en_petit(&app, cx, RUNNING) } else { app.window };
        app.mock.set_override("harness_send", Some(std::sync::Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
        app.store.update(cx, |s, cx| {
            s.load_meters(true, cx).detach();
            s.choose_mode(RUNNING, inser_agents::harness::PermissionMode::Auto, cx);
            for text in ["B", "C"] {
                assert!(s.queue_message(RUNNING, ComposedMessage { text: text.into(), ..Default::default() }, cx));
            }
        });
        app.settle(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.viewport_size(), size(px(720.), px(480.)));
            w.click("composer-field", cx);
        }).unwrap();
        sans_arret(&app, cx);
        (app, window)
    }

    fn ouvrir(window: AnyWindowHandle, cx: &mut TestAppContext) {
        touche(window, cx, "ctrl-shift-b");
        cx.update_window(window, |_, w, _| assert_eq!(w.find(SESSION_PANEL_ID).focused(), Some(true))).unwrap();
    }

    fn atteindre(window: AnyWindowHandle, cx: &mut TestAppContext, key: &str, id: &'static str) {
        for _ in 0..80 {
            touche(window, cx, key);
            if cx.update_window(window, |_, w, _| w.find(id).focused() == Some(true)).unwrap() {
                return;
            }
        }
        panic!("{key} n’atteint pas {id}");
    }

    fn visible(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(window, |_, w, _| {
            let item = w.find(id);
            let b = item.bounds();
            assert_eq!(item.focused(), Some(true), "{id}");
            assert!(item.visible() && b.left() >= px(0.) && b.top() >= px(0.)
                && b.right() <= w.viewport_size().width && b.bottom() <= w.viewport_size().height, "{id} {b:?}");
            let panel = w.try_find(SESSION_PANEL_ID).map(|p| p.bounds());
            assert!(panel.is_none(), "fiche {panel:?} devant {id} {b:?}");
        }).unwrap();
    }

    fn verifier_file(app: &Fixture, cx: &mut TestAppContext, messages: &[&str], brouillon: &str) {
        app.store.read_with(cx, |s, _| {
            assert_eq!(s.queues[RUNNING].items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), messages);
        });
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(RUNNING).text, brouillon));
        sans_arret(app, cx);
        assert!(app.mock.calls_to("harness_resume").is_empty());
    }

    fn retour_fil(cx: &mut TestAppContext, template: Template, detached: bool, approbation: bool) {
        let (app, window) = file(cx, template, detached);
        touche(window, cx, "ctrl-alt-b");
        app.settle(cx);
        let input = cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let handle = if detached { "agents-window-context-handle" } else { "agents-context-handle" };
            assert!(w.find(handle).visible());
            w.click("composer-field", cx);
            w.focused(cx).unwrap()
        }).unwrap();
        let brouillon = if approbation { "Brouillon" } else { "" };
        if approbation {
            cx.update_window(window, |_, w, cx| w.input(brouillon, cx)).unwrap();
            app.demande_en_attente(cx);
            app.store.read_with(cx, |s, _| {
                assert!(!inser_agents::thread::approval::lifted_by(inser_agents::harness::PermissionMode::Auto, &s.cards["demande"]));
            });
        }
        let champ_visible = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, w, _| {
                assert!(input.is_focused(w) && input.is_rendered(w));
                let champ = w.find("composer-field");
                let b = champ.bounds();
                assert!(champ.visible() && b.left() >= px(0.) && b.top() >= px(0.)
                    && b.right() <= w.viewport_size().width && b.bottom() <= w.viewport_size().height, "{b:?}");
                assert!(w.try_find(SESSION_PANEL_ID).is_none(), "fiche devant le compositeur {b:?}");
            }).unwrap();
        };
        for key in ["tab", "shift-tab"] {
            ouvrir(window, cx);
            if approbation {
                atteindre(window, cx, key, "approve-allow");
                visible(window, cx, "approve-allow");
            } else {
                for _ in 0..80 {
                    touche(window, cx, key);
                    if cx.update_window(window, |_, w, _| input.is_focused(w)).unwrap() {
                        break;
                    }
                }
                champ_visible(cx);
            }
            verifier_file(&app, cx, &["B", "C"], brouillon);
            assert!(app.mock.calls_to("harness_answer").is_empty());
        }
        if approbation {
            // Deux retours directs, sans passer par une autre commande du fil.
            let bouton = cx.update_window(window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
            for cible in [&input, &bouton] {
                ouvrir(window, cx);
                cx.update_window(window, |_, w, cx| {
                    w.focus(cible, cx);
                    w.render_frame(cx);
                    assert!(cible.is_focused(w) && cible.is_rendered(w));
                }).unwrap();
                if cible == &input {
                    champ_visible(cx);
                    for width in [3200., 720.] {
                        cx.simulate_window_resize(window, size(px(width), px(480.)));
                        app.settle(cx);
                        cx.update_window(window, |_, w, cx| {
                            w.render_frame(cx);
                            assert!(input.is_focused(w) && input.is_rendered(w));
                            if width == 3200. {
                                assert!(w.find("composer-field").bounds().right() <= w.find(SESSION_PANEL_ID).bounds().left());
                            }
                        }).unwrap();
                        verifier_file(&app, cx, &["B", "C"], brouillon);
                    }
                    champ_visible(cx);
                    atteindre(window, cx, "shift-tab", "steer-queue");
                    visible(window, cx, "steer-queue");
                } else {
                    visible(window, cx, "approve-allow");
                }
                verifier_file(&app, cx, &["B", "C"], brouillon);
                assert!(app.mock.calls_to("harness_answer").is_empty());
            }
            touche(window, cx, "enter");
            let reponses = app.mock.calls_to("harness_answer");
            assert_eq!(reponses.len(), 1);
            assert_eq!(reponses[0], serde_json::json!({"cardId": "demande", "decision": "allow", "scope": "once"}));
            // La carte synthétique est inconnue du double. Son refus libère la commande.
            assert!(app.store.read_with(cx, |s, _| s.cards.contains_key("demande") && !s.answering_card("demande")));
            verifier_file(&app, cx, &["B", "C"], brouillon);
        } else {
            touche(window, cx, "up");
            touche(window, cx, "escape");
            champ_visible(cx);
            verifier_file(&app, cx, &["B", "C"], brouillon);
            touche(window, cx, "up");
            champ_visible(cx);
            verifier_file(&app, cx, &["B", "C"], brouillon);
            touche(window, cx, "right");
            champ_visible(cx);
            verifier_file(&app, cx, &["B"], "C");
            assert!(app.mock.calls_to("harness_answer").is_empty());
        }
    }

    #[gpui_kit::test]
    fn flo_a10_approbation_principale_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || retour_fil(cx, Template::Classic, false, true));
    }

    #[gpui_kit::test]
    fn flo_a10_approbation_detachee_en(cx: &mut TestAppContext) {
        with_language(Language::English, || retour_fil(cx, Template::Studio, true, true));
    }

    #[gpui_kit::test]
    fn flo_a10_compositeur_principale_en(cx: &mut TestAppContext) {
        with_language(Language::English, || retour_fil(cx, Template::Studio, false, false));
    }

    #[gpui_kit::test]
    fn flo_a10_compositeur_detachee_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || retour_fil(cx, Template::Classic, true, false));
    }

    fn edition_en_hauteur_reduite(cx: &mut TestAppContext, template: Template, detached: bool, relay: bool, detour: bool) {
        let (app, window) = file(cx, template, detached);
        let input = cx.update_window(window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
        if relay {
            app.store.update(cx, |s, cx| s.choose_engine(RUNNING, "codex", None, ModelChoice::default(), cx));
            app.settle(cx);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click("composer-relay-preview", cx);
                w.click("engine-chip", cx);
                w.click("engine-claude-default", cx);
            }).unwrap();
            app.settle(cx);
        }
        if !detached {
            app.store.update(cx, |s, cx| {
                s.nav_open = false;
                s.open_session(FIRST, false, cx);
                s.set_layout(Layout::Rows, cx);
                s.open_session(RUNNING, true, cx);
            });
        }
        let resize = |cx: &mut TestAppContext, height| {
            let h = if detached { TITLE_BAR + height } else { cx.read(super::super::bar_height) + 2. * height + GAP + cx.read(super::super::outer) };
            cx.simulate_window_resize(window, size(px(720.), px(h)));
            app.settle(cx);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                if !detached {
                    for id in ["pane-0", "pane-1"] {
                        assert_eq!(w.find(id).bounds().size.height, px(height));
                    }
                }
            }).unwrap();
        };
        resize(cx, 300.);
        ouvrir(window, cx);
        let retour = |cx: &mut TestAppContext, key| {
            for _ in 0..80 {
                touche(window, cx, key);
                if cx.update_window(window, |_, w, _| input.is_focused(w)).unwrap() { return; }
            }
            panic!("{key} n’atteint pas le champ");
        };
        retour(cx, "shift-tab");
        let check = |cx: &mut TestAppContext, selected: Option<&str>, edited: bool| {
            cx.update_window(window, |_, w, cx| {
                assert!(input.is_focused(w) && input.is_rendered(w));
                assert!(w.try_find(SESSION_PANEL_ID).is_none());
                assert_eq!(w.try_find("relay-tray").is_some(), relay);
                let dock = w.find_all("thread-dock").last().unwrap().bounds();
                let mut zones = vec![dock, Bounds { origin: Default::default(), size: w.viewport_size() }];
                if !detached { zones.push(w.find("pane-1").bounds()); }
                let item = if let Some(text) = selected {
                    zones.push(w.find("queue-items").bounds());
                    if relay { zones.push(w.find("relay-tray").bounds()); }
                    let message = app.store.read(cx).queues[RUNNING].items.iter().find(|m| m.text == text).unwrap();
                    w.find(format!("queued-{}", message.id))
                } else {
                    if relay { zones.push(w.find(format!("composer-{RUNNING}")).bounds()); }
                    w.find_all("composer-field").into_iter().last().unwrap()
                };
                let b = item.bounds();
                for zone in zones {
                    assert!(item.visible() && b.left() >= zone.left() && b.right() <= zone.right()
                        && b.top() >= zone.top() && b.bottom() <= zone.bottom(), "{selected:?} édité={edited} {b:?} hors de {zone:?}");
                }
            }).unwrap();
            if edited {
                verifier_file(&app, cx, &["B"], "C");
            } else {
                verifier_file(&app, cx, &["B", "C"], "");
            }
        };
        check(cx, None, false);
        touche(window, cx, "up");
        check(cx, Some("C"), false);
        if detour {
            let molette = |cx: &mut TestAppContext| {
                use gpui_kit::{ScrollDelta, point};
                cx.update_window(window, |_, w, cx| {
                    let delta = if relay { 600. } else { -600. };
                    let id = if relay { "relay-tray" } else { "thread-dock" };
                    w.scroll(id, ScrollDelta::Pixels(point(px(0.), px(delta))), cx);
                    w.render_frame(cx);
                }).unwrap();
            };
            for _ in 0..10 {
                touche(window, cx, "tab");
                if cx.update_window(window, |_, w, _| {
                    w.find_all("composer-mode").last().unwrap().focused() == Some(true)
                }).unwrap() { break; }
            }
            cx.update_window(window, |_, w, _| {
                let mode = w.find_all("composer-mode").into_iter().last().unwrap();
                assert!(mode.focused() == Some(true) && mode.visible());
                assert!(mode.bounds().bottom() <= w.find_all("thread-dock").last().unwrap().bounds().bottom());
            }).unwrap();
            if relay {
                // Tant que le mode garde le clavier, la molette reste libre.
                molette(cx);
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert!(w.find("queue-items").bounds().bottom() > w.find("relay-tray").bounds().bottom());
                }).unwrap();
            }
            verifier_file(&app, cx, &["B", "C"], "");
            retour(cx, "shift-tab");
            check(cx, Some("C"), false);
            if relay {
                atteindre(window, cx, "shift-tab", "relay-preview-cancel");
                resize(cx, 480.);
                resize(cx, 300.);
                visible(window, cx, "relay-preview-cancel");
                retour(cx, "tab");
                check(cx, Some("C"), false);
            } else if detached {
                // Le bouton Aperçu précède le mode sans ouvrir le relais.
                app.store.update(cx, |s, cx| s.choose_engine(RUNNING, "codex", None, ModelChoice::default(), cx));
                app.settle(cx);
                atteindre(window, cx, "tab", "composer-mode");
                touche(window, cx, "shift-tab");
                let apercu = cx.update_window(window, |_, w, cx| {
                    assert!(w.find("composer-relay-preview").visible());
                    assert!(!input.is_focused(w) && w.find("composer-mode").focused() == Some(false));
                    w.focused(cx).unwrap()
                }).unwrap();
                resize(cx, 480.);
                resize(cx, 300.);
                cx.update_window(window, |_, w, _| assert!(apercu.is_focused(w))).unwrap();
                touche(window, cx, "shift-tab");
                check(cx, Some("C"), false);
                app.store.update(cx, |s, cx| s.choose_engine(RUNNING, "claude", None, ModelChoice::default(), cx));
                app.settle(cx);
            }
            if relay || detached {
                molette(cx);
                check(cx, Some("C"), false);
            }
        } else {
            touche(window, cx, "up");
            check(cx, Some("B"), false);
            touche(window, cx, "down");
            check(cx, Some("C"), false);
            touche(window, cx, "escape");
            check(cx, None, false);
            resize(cx, 480.);
            touche(window, cx, "up");
            check(cx, Some("C"), false);
            resize(cx, 300.);
            check(cx, Some("C"), false);
            touche(window, cx, "escape");
            check(cx, None, false);

            // Le même champ reçoit directement ↑ puis → dans le volet de 300 px.
            touche(window, cx, "up");
            check(cx, Some("C"), false);
        }
        touche(window, cx, "right");
        check(cx, None, true);
        for height in [480., 300.] {
            resize(cx, height);
            check(cx, None, true);
        }
        if !relay {
            // Entrée remet C derrière B. Seule la fin de A libère B.
            touche(window, cx, "enter");
            verifier_file(&app, cx, &["B", "C"], "");
        }
        assert!(app.store.update(cx, |s, cx| s.simulate_turn_end(RUNNING, None, cx)));
        app.settle(cx);
        if relay {
            // De retour au moteur initial, seul Annuler lève la pause.
            atteindre(window, cx, "shift-tab", "relay-preview-cancel");
            visible(window, cx, "relay-preview-cancel");
            assert!(app.mock.calls_to("harness_send").is_empty());
            touche(window, cx, "enter");
        }
        let sent = app.mock.calls_to("harness_send");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["consigne"], "B");
        assert!(sent[0]["engine"].is_null());
        for method in ["harness_start", "harness_resume", "harness_stop", "harness_interrupt", "harness_steer"] {
            assert!(app.mock.calls_to(method).is_empty(), "{method}");
        }
        cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(RUNNING).text, if relay { "C" } else { "" }));
    }

    #[gpui_kit::test]
    fn flo_a11_volet_bas_en(cx: &mut TestAppContext) {
        with_language(Language::English, || edition_en_hauteur_reduite(cx, Template::Studio, false, false, false));
    }

    #[gpui_kit::test]
    fn flo_a11_volet_bas_relais_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || edition_en_hauteur_reduite(cx, Template::Classic, false, true, false));
    }

    #[gpui_kit::test]
    fn flo_a11_edition_detachee_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || edition_en_hauteur_reduite(cx, Template::Classic, true, false, false));
    }

    #[gpui_kit::test]
    fn flo_a11_edition_detachee_relais_en(cx: &mut TestAppContext) {
        with_language(Language::English, || edition_en_hauteur_reduite(cx, Template::Studio, true, true, false));
    }

    #[gpui_kit::test]
    fn flo_a12_mode_volet_bas_en(cx: &mut TestAppContext) {
        with_language(Language::English, || edition_en_hauteur_reduite(cx, Template::Studio, false, false, true));
    }

    #[gpui_kit::test]
    fn flo_a12_detour_volet_bas_relais_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || edition_en_hauteur_reduite(cx, Template::Classic, false, true, true));
    }

    #[gpui_kit::test]
    fn flo_a12_detour_detachee_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || edition_en_hauteur_reduite(cx, Template::Classic, true, false, true));
    }

    #[gpui_kit::test]
    fn flo_a12_detour_detachee_relais_en(cx: &mut TestAppContext) {
        with_language(Language::English, || edition_en_hauteur_reduite(cx, Template::Studio, true, true, true));
    }

    fn file_seule(cx: &mut TestAppContext, template: Template, detached: bool) {
        let (app, window) = file(cx, template, detached);
        for key in ["tab", "shift-tab"] {
            ouvrir(window, cx);
            atteindre(window, cx, key, "queue-fold");
            visible(window, cx, "queue-fold");
            verifier_file(&app, cx, &["B", "C"], "");
            touche(window, cx, "escape");
            sans_arret(&app, cx);
        }
    }

    #[gpui_kit::test]
    fn guidage_et_brouillon(cx: &mut TestAppContext) {
        with_language(Language::French, || {
            let (app, window) = file(cx, Template::Classic, false);
            app.type_draft(cx, RUNNING);
            ouvrir(window, cx);
            atteindre(window, cx, "tab", "steer-queue");
            visible(window, cx, "steer-queue");
            touche(window, cx, "tab");
            visible(window, cx, "steer-interrupt");
            verifier_file(&app, cx, &["B", "C"], "Keep this draft");
            touche(window, cx, "escape");
            app.check_draft(cx, RUNNING);
            sans_arret(&app, cx);
        });
    }

    #[gpui_kit::test]
    fn ouverture_au_clavier(cx: &mut TestAppContext) {
        with_language(Language::English, || {
            let (app, window) = file(cx, Template::Studio, true);
            app.store.update(cx, |s, cx| s.choose_engine(RUNNING, "codex", None, ModelChoice::default(), cx));
            ouvrir(window, cx);
            atteindre(window, cx, "shift-tab", "composer-mode");
            visible(window, cx, "composer-mode");
            touche(window, cx, "shift-tab");
            cx.update_window(window, |_, w, _| {
                assert!(w.find("composer-relay-preview").visible());
                assert!(w.try_find(SESSION_PANEL_ID).is_none());
            }).unwrap();
            touche(window, cx, "enter");
            visible(window, cx, "relay-preview-body");
            sans_arret(&app, cx);
        });
    }

    fn relais(cx: &mut TestAppContext, template: Template, detached: bool, retour: bool) {
        let (app, window) = file(cx, template, detached);
        let choisir = |cx: &mut TestAppContext, engine: &'static str| {
            cx.update_window(window, |_, w, cx| {
                w.click("engine-chip", cx);
                w.click(engine, cx);
            }).unwrap();
            app.settle(cx);
        };
        choisir(cx, "engine-codex-default");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("composer-relay-preview", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("relay-preview-confirm").disabled(), Some(true));
        }).unwrap();
        if retour {
            choisir(cx, "engine-claude-default");
            assert!(app.store.read_with(cx, |s, _| s.pending_engine(RUNNING).is_none()));
        }
        sans_arret(&app, cx);
        assert!(app.store.update(cx, |s, cx| s.simulate_turn_end(RUNNING, None, cx)));
        app.settle(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            if retour {
                assert!(w.try_find("relay-preview-confirm").is_none());
                assert!(w.try_find("relay-preview-gone").is_some());
            } else {
                assert_ne!(w.find("relay-preview-confirm").disabled(), Some(true));
            }
        }).unwrap();
        ouvrir(window, cx);
        atteindre(window, cx, "tab", "relay-preview-body");
        visible(window, cx, "relay-preview-body");
        if retour {
            touche(window, cx, "tab");
        } else {
            atteindre(window, cx, "tab", "relay-preview-cancel");
        }
        visible(window, cx, "relay-preview-cancel");
        ouvrir(window, cx);
        let action = if retour { "relay-preview-cancel" } else { "relay-preview-confirm" };
        atteindre(window, cx, "shift-tab", action);
        visible(window, cx, action);
        assert!(app.store.read_with(cx, |s, _| s.queues[RUNNING].relay_pause.is_some()));
        for width in [1400., 1564., 2000., 720.] {
            cx.simulate_window_resize(window, size(px(width), px(480.)));
            app.settle(cx);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                let b = w.find(action).bounds();
                assert_eq!(w.find(action).focused(), Some(true));
                assert!(w.find(action).visible());
                let panel = w.try_find(SESSION_PANEL_ID);
                if width == 2000. {
                    assert!(b.right() <= panel.expect("retour de la colonne").bounds().left());
                } else if let Some(panel) = panel {
                    assert!(b.right() <= panel.bounds().left(), "{action} recouvert à {width}");
                }
            }).unwrap();
        }
        visible(window, cx, action);
        for method in ["harness_send", "harness_start", "harness_resume", "harness_stop", "harness_interrupt", "harness_steer"] {
            assert!(app.mock.calls_to(method).is_empty(), "{method}");
        }
        touche(window, cx, "enter");
        let sent = app.mock.calls_to("harness_send");
        assert_eq!(sent.len(), 1);
        if retour {
            assert_eq!(sent[0]["consigne"], "B");
            assert!(sent[0]["engine"].is_null());
            // Le double accepte B sans publier de tour. Simuler sa lecture puis sa fin.
            app.store.update(cx, |s, cx| {
                s.echoes.remove(RUNNING);
                s.tasks.get_mut(RUNNING).unwrap().state = inser_agents::harness::TaskState::Running;
                assert!(s.simulate_turn_end(RUNNING, None, cx));
            });
            cx.run_until_parked();
            let sent = app.mock.calls_to("harness_send");
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[1]["consigne"], "C");
            assert!(sent[1]["engine"].is_null());
        } else {
            assert_eq!(sent[0]["engine"], "codex");
            app.store.read_with(cx, |s, _| {
                let queue = &s.queues[RUNNING];
                assert!(queue.relay_pause.is_some());
                assert_eq!(queue.items.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["B", "C"]);
            });
        }
        for method in ["harness_start", "harness_resume", "harness_stop", "harness_interrupt", "harness_steer"] {
            assert!(app.mock.calls_to(method).is_empty(), "{method}");
        }
    }

    #[gpui_kit::test]
    fn principale_retour_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || relais(cx, Template::Classic, false, true));
    }

    #[gpui_kit::test]
    fn detachee_retour_en(cx: &mut TestAppContext) {
        with_language(Language::English, || relais(cx, Template::Studio, true, true));
    }

    #[gpui_kit::test]
    fn principale_confirmation_en(cx: &mut TestAppContext) {
        with_language(Language::English, || relais(cx, Template::Studio, false, false));
    }

    #[gpui_kit::test]
    fn detachee_confirmation_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || relais(cx, Template::Classic, true, false));
    }

    #[gpui_kit::test]
    fn principale_file_en(cx: &mut TestAppContext) {
        with_language(Language::English, || file_seule(cx, Template::Studio, false));
    }

    #[gpui_kit::test]
    fn detachee_file_fr(cx: &mut TestAppContext) {
        with_language(Language::French, || file_seule(cx, Template::Classic, true));
    }
}

/// La fiche par défaut ne répète ni le fil ni le compositeur, et ne parle pas de Git sans dépôt.
#[gpui_kit::test]
fn the_default_card_keeps_to_the_folder_without_git(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    let with_git = cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        for id in ["agents-sp-editor", "agents-sp-files", "agents-sp-refresh", "agents-sp-customize"] {
            assert!(w.find(id).visible(), "{id}");
        }
        for id in ["agents-sp-state", "agents-sp-model", "agents-sp-folder", "agents-sp-step-0", "agents-sp-library-browse"] {
            assert!(w.try_find(id).is_none(), "{id}");
        }
        w.try_find("agents-sp-changes").is_some()
    }).unwrap();
    assert!(with_git, "la session de démonstration a un diff");
    app.store.update(cx, |s, cx| {
        let mut data = s.changes[FIRST].data().unwrap().clone();
        data.files.clear();
        data.base.clear();
        data.truncated = false;
        s.changes.insert(FIRST.into(), inser_agents::store::ChangesSlot::Ready { data });
        cx.notify();
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agents-sp-changes").is_none());
        crate::session_panel::show_section(inser_agents::review::panel::Section::Session, cx);
        w.render_frame(cx);
        assert!(w.find("agents-sp-state").visible() && w.find("agents-sp-folder").visible());
    }).unwrap();
}

/// Kernel et Bash lancés ici montrent la même fiche. Un Bash distant ne fait lire aucun dossier.
#[gpui_kit::test]
fn kernel_and_local_bash_show_the_same_card(cx: &mut TestAppContext) {
    use inser_agents::harness::core::{HarnessKind, Launched};
    let app = Fixture::new(cx, 1296., 838.);
    let rows = |cx: &mut TestAppContext| {
        app.settle(cx);
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            w.render_frame(cx);
            ["agents-sp-editor", "agents-sp-remote", "agents-sp-files", "agents-sp-branch", "agents-sp-changes", "agents-sp-publish",
             "agents-sp-server-manual-add", "agents-sp-pr-link"]
                .into_iter()
                .filter_map(|id| w.try_find(id).map(|n| (id, n.label().map(str::to_owned), n.bounds().top())))
                .collect::<Vec<_>>()
        })
        .unwrap()
    };
    let kernel = rows(cx);
    assert_eq!(kernel.iter().map(|r| r.0).collect::<Vec<_>>(), ["agents-sp-editor", "agents-sp-files", "agents-sp-branch", "agents-sp-changes"]);
    assert!(kernel.windows(2).all(|w| w[0].2 < w[1].2), "{kernel:?}");
    let bash = |launch: Option<Launched>, cx: &mut TestAppContext| {
        app.store.update(cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.harness_launch = launch;
            cx.notify();
        });
    };
    bash(Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None }), cx);
    assert_eq!(rows(cx), kernel);
    if !cfg!(target_os = "linux") {
        bash(None, cx);
        assert_eq!(rows(cx).iter().map(|r| r.0).collect::<Vec<_>>(), ["agents-sp-remote", "agents-sp-changes"]);
    }
}

/// Une carte modale se centre sur la zone de travail, comme le message derrière elle, et non sur
/// la fenêtre ; elle suit la barre latérale, et rentre toujours dans une petite fenêtre.
#[gpui_kit::test]
fn modals_center_on_the_workspace(cx: &mut TestAppContext) {
    use crate::dialogs::{Dialog, Dialogs};
    let app = Fixture::new(cx, 1296., 838.);
    for studio in [false, true] {
        if studio {
            cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = inser_ui::tokens::Template::Studio));
            app.resize(cx, 1296., 838.);
        }
        app.store.update(cx, |s, cx| s.new_session(Some("/dev/app".into()), cx));
        app.settle(cx);
        let bounds = |cx: &mut TestAppContext, id: &'static str| cx.update_window(app.window, |_, w, _| w.find(id).bounds()).unwrap();
        for nav in [true, false] {
            if app.store.read_with(cx, |s, _| s.nav_open) != nav {
                app.store.update(cx, |s, cx| s.toggle_nav(cx));
                app.settle(cx);
            }
            let middle = bounds(cx, "quick-start").center().x;
            let check = |cx: &mut TestAppContext, id: &'static str| {
                app.settle(cx);
                let gap = (bounds(cx, id).center().x - middle).abs();
                assert!(gap <= px(1.), "{id}, Studio {studio}, barre {nav} : décalée de {gap:?}");
            };
            let first = FIRST.to_string();
            for (dialog, card) in [
                (Dialog::Delete(first.clone()), "agents-delete-card"),
                (Dialog::DeleteSessions { ids: vec![first.clone()], project: None }, "delete-sessions-dialog"),
            ] {
                cx.update(|cx| Dialogs::global(cx).update(cx, |d, cx| d.show(dialog, cx)));
                check(cx, card);
                cx.update(|cx| Dialogs::global(cx).update(cx, |d, cx| d.close(cx)));
            }
            app.store.update(cx, |s, cx| s.open_worktrees("/dev/app".into(), None, cx));
            check(cx, "worktrees-card");
            app.store.update(cx, |s, cx| s.close_worktrees(cx));
            app.store.update(cx, |s, cx| s.set_adding_project(true, cx));
            app.settle(cx);
            // Le piège à focus masque la carte aux tests : sa croix est à 15 px du bord droit, sur 512.
            let gap = (bounds(cx, "add-project-close").right() + px(15. - 256.) - middle).abs();
            assert!(gap <= px(1.), "ajout de projet, Studio {studio}, barre {nav} : décalé de {gap:?}");
            app.store.update(cx, |s, cx| s.set_adding_project(false, cx));
            app.store.update(cx, |s, cx| s.set_palette_open(true, cx));
            check(cx, "agents-palette");
            app.store.update(cx, |s, cx| s.set_palette_open(false, cx));
            app.settle(cx);
        }
        app.store.update(cx, |s, cx| s.toggle_nav(cx));
        app.resize(cx, 640., 480.);
        app.store.update(cx, |s, cx| s.open_worktrees("/dev/app".into(), None, cx));
        app.settle(cx);
        let card = bounds(cx, "worktrees-card");
        assert!(card.left() >= px(0.) && card.right() <= px(640.) && card.size.width == px(520.), "{card:?}");
        app.store.update(cx, |s, cx| s.close_worktrees(cx));
    }
}

/// DEV-INS-309 : une dictée continue quand on quitte sa conversation. Elle se voit alors en haut de
/// la fenêtre, s'y arrête, et son texte rejoint le bon brouillon.
#[gpui_kit::test]
fn dev_ins_309_quitter_la_conversation_laisse_la_dictee_visible(cx: &mut TestAppContext) {
    use inser_agents_ui::thread::dictation::{self, Listener};
    use inser_voice::catalog::{DEFAULT, model};
    use inser_voice::protocol::{Command, Event, News};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Orders(RefCell<Vec<Command>>);
    impl Listener for Orders {
        fn send(&self, command: &Command) -> Result<(), String> {
            self.0.borrow_mut().push(command.clone());
            Ok(())
        }
        fn stop(&self) {}
    }

    let app = Fixture::new(cx, 1296., 838.);
    let (models, orders, (news, heard)) = (tempfile::tempdir().unwrap(), Rc::new(Orders::default()), futures::channel::mpsc::unbounded());
    std::fs::File::create(models.path().join(&model(DEFAULT).unwrap().filename)).unwrap().set_len(model(DEFAULT).unwrap().size).unwrap();
    cx.update(|cx| dictation::init(orders.clone(), heard, inser_voice::store::Store::new(models.path()), None, cx));
    let go = |cx: &mut TestAppContext, id: &str| {
        app.store.update(cx, |s, cx| s.open_session(id, false, cx));
        app.settle(cx);
    };
    let away = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| w.try_find("dictation-away").is_some()).unwrap();
    go(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| w.click("composer-dictate", cx)).unwrap();
    news.unbounded_send(News::Said(Event::Listening { id: 1 })).unwrap();
    go(cx, FIRST);
    assert!(!away(cx), "le champ dicté est à l'écran");
    go(cx, SECOND);
    assert!(away(cx), "le micro ouvert reste visible");
    cx.update_window(app.window, |_, w, cx| {
        assert_eq!(w.find("composer-dictate").label(), Some("Dictate"), "pas la dictée de cette conversation");
        w.click("dictation-back", cx);
    }).unwrap();
    app.settle(cx);
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
    go(cx, FIRST);
    assert!(!away(cx));
    cx.update_window(app.window, |_, w, _| assert_eq!(w.find("composer-dictate").label(), Some("Stop dictation"))).unwrap();
    // Arrêtée d'ailleurs, réglages compris.
    app.store.update(cx, |s, cx| s.open_settings(None, cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click("dictation-away-stop", cx)).unwrap();
    assert_eq!(orders.0.borrow().last(), Some(&Command::Stop { id: 1 }));
    news.unbounded_send(News::Said(Event::Text { id: 1, text: "Corrige le bug.".into() })).unwrap();
    app.settle(cx);
    assert!(!away(cx));
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx).read(cx);
        assert_eq!((drafts.draft(FIRST).text.as_str(), drafts.draft(SECOND).text.as_str()), ("Corrige le bug.", ""));
    });
    // Une réponse qui se lit suit la même règle : sa barre au-dessus de sa consigne, ou en haut.
    use inser_agents_ui::thread::reading::{self, Said, Speaker, SystemVoice};
    struct Quiet;
    impl Speaker for Quiet {
        fn voices(&self) -> Vec<SystemVoice> { Vec::new() }
        fn speak(&self, _: u64, _: &str, _: Option<&str>, _: u16) {}
        fn pause(&self) {}
        fn resume(&self) {}
        fn stop(&self) {}
    }
    let (said, rx) = futures::channel::mpsc::unbounded();
    cx.update(|cx| reading::init(Rc::new(Quiet), rx, cx));
    go(cx, FIRST);
    cx.update(|cx| reading::reading(cx).unwrap().update(cx, |r, cx| assert!(r.toggle(FIRST, "1", "Corrigé.", app.window, cx))));
    app.settle(cx);
    let bars = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| w.try_find("reading-bar").is_some()).unwrap();
    assert!(!away(cx) && bars(cx));
    go(cx, SECOND);
    assert!(away(cx) && bars(cx), "ce qui parle se voit et s'arrête de partout");
    said.unbounded_send(Said::Done { run: 1 }).unwrap();
    app.settle(cx);
    assert!(!away(cx) && !bars(cx));
}
