use super::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{HarnessLink, View};
use inser_core::i18n::{Language, with_language};

// Le stockage et son identité réelle sont testés dans review::tabs::layout.
// Ici on donne au premier chargement les seules places inertes issues de cette lecture.
struct SavedLayouts(RefCell<HashMap<String, TabSet>>);
impl gpui_kit::Global for SavedLayouts {}

pub(super) fn provide_layout(tabs: &Entity<ReviewTabs>, task: &str, cx: &mut App) {
    if let Some(set) = cx.try_global::<SavedLayouts>().and_then(|saved| saved.0.borrow_mut().remove(task)) {
        tabs.update(cx, |tabs, cx| {
            tabs.sets.insert(task.into(), set);
            cx.notify();
        });
    }
}

fn cold_shortcuts(cx: &mut TestAppContext, primary: (&str, usize), detached: (&str, usize)) {
    use crate::view::panel_tests::{FIRST, Fixture, SECOND, touche};
    use TabKind::{Files, Preview, Terminal};
    let app = Fixture::new(cx, 1320., 800.);
    cx.update_window(app.window, |_, w, cx| crate::session_windows::move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let other = cx.windows().into_iter().find(|&w| w != app.window).unwrap();
    cx.simulate_window_resize(other, size(px(720.), px(480.)));
    app.settle(cx);
    let layout = |tools: [TabKind; 3], active| TabSet {
        open: tools.into_iter().enumerate().map(|(slot, tool)| ReviewTab::Inactive { tool, slot }).collect(),
        active,
    };
    let mut first = layout([Preview, Terminal, Files], 2);
    let mut second = layout([Terminal, Files, Preview], 0);
    cx.update(|cx| {
        cx.set_global(SavedLayouts(RefCell::new(HashMap::from([
            (FIRST.into(), first.clone()), (SECOND.into(), second.clone()),
        ]))));
    });
    first.active = primary.1;
    second.active = detached.1;
    for (window, id, key, expected) in [(app.window, FIRST, primary.0, &first), (other, SECOND, detached.0, &second)] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(CONTEXT_PANEL_ID).is_none());
            assert!(!ReviewTabs::global(cx).read(cx).sets.contains_key(id));
            w.click("composer-field", cx);
        }).unwrap();
        touche(window, cx, key);
        app.settle(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(ReviewTabs::global(cx).read(cx).tabs(id), *expected, "{id} {key}");
            assert!(w.find("inactive-tab-title").visible());
            assert!(TaskTerminals::global(cx).read(cx).views.is_empty());
            assert_eq!(PreviewTabs::global(cx).read(cx).ids().count(), 0);
        }).unwrap();
        touche(window, cx, "ctrl-alt-b");
        app.settle(cx);
        cx.update_window(window, |_, w, cx| w.click("composer-field", cx)).unwrap();
        touche(window, cx, "ctrl-9");
        app.settle(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(CONTEXT_PANEL_ID).is_none(), "rang absent, panneau fermé");
        }).unwrap();
    }
    cx.update(|cx| {
        let tabs = ReviewTabs::global(cx);
        assert_eq!(tabs.read(cx).tabs(FIRST), first);
        assert_eq!(tabs.read(cx).tabs(SECOND), second);
    });
}

#[gpui_kit::test]
fn dev_ins_264_rang_avant_premier_affichage_des_deux_fenetres(cx: &mut TestAppContext) {
    cold_shortcuts(cx, ("ctrl-2", 1), ("ctrl-2", 1));
}

#[gpui_kit::test]
fn dev_ins_264_cycle_depuis_la_derniere_place_de_chaque_fil(cx: &mut TestAppContext) {
    cold_shortcuts(cx, ("ctrl-shift-]", 0), ("ctrl-shift-[", 2));
}

#[test]
fn dev_ins_264_les_places_arretees_sont_distinctes_des_outils_actifs() {
    let open = [
        ReviewTab::Inactive { tool: TabKind::Terminal, slot: 1 },
        ReviewTab::Terminal { id: 1 },
        ReviewTab::Inactive { tool: TabKind::Preview, slot: 2 },
    ];
    assert_eq!(tab_label(&open[0], &open), "Terminal 1 · stopped");
    assert_eq!(tab_label(&open[1], &open), "Terminal 2");
    assert_ne!(tab_key(&open[0]), tab_key(&open[1]));
    assert_eq!(tab_label(&open[2], &open), "Preview · closed");
    with_language(Language::French, || {
        assert_eq!(label_for(&open[0], &open, LocalTerminal::label()), "Terminal local 1 · arrêté");
        assert_eq!(tab_label(&open[2], &open), "Aperçu · fermé");
    });
}

/// Aucun service dans ce test. Les flèches et la souris parcourent de simples places
/// et ne montent ni terminal, ni navigateur, ni vue de fichiers.
#[gpui_kit::test]
fn dev_ins_264_parcourir_les_places_et_fermer_sans_lancer(cx: &mut TestAppContext) {
    let (window, panel, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.context_open = true;
            s.panes = vec!["verger".into()];
            for id in ["verger", "jardin"] {
                s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                    "taskId":id, "repo":format!("/test/{id}"), "engine":"codex", "state":"closed"
                })).unwrap());
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        ReviewTabs::global(cx).update(cx, |tabs, _| {
            let verger = TabSet {
                open: vec![
                    ReviewTab::Inactive { tool: TabKind::Preview, slot: 0 },
                    ReviewTab::Inactive { tool: TabKind::Terminal, slot: 1 },
                    ReviewTab::Inactive { tool: TabKind::Files, slot: 2 },
                ],
                active: 0,
            };
            tabs.sets.insert("verger".into(), verger);
            tabs.sets.insert("jardin".into(), TabSet {
                open: vec![ReviewTab::Inactive { tool: TabKind::Terminal, slot: 0 }], active: 0,
            });
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(320.), px(360.)) })),
            ..Default::default()
        };
        let (window, panel) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::new(w, cx))).unwrap();
        (window, panel, store)
    });
    let frame = |cx: &mut TestAppContext, title: &str, key: Option<&str>| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            let heading = w.try_find("inactive-tab-title").unwrap();
            assert_eq!(heading.label(), Some(title));
            assert!(heading.bounds().right() <= px(320.));
            assert!(w.try_find("activate-inactive-tab").is_none(), "pas de commande sans identité vérifiée");
            assert!(w.try_find_by_label("Terminal input").is_none());
            assert!(panel.read(cx).views.is_empty());
            assert!(TaskTerminals::global(cx).read(cx).views.is_empty());
            assert_eq!(PreviewTabs::global(cx).read(cx).ids().count(), 0);
            if let Some(key) = key {
                if key == "click" {
                    w.click("agents-ctx-tab-btn-inactive-preview-0", cx);
                } else {
                    assert!(panel.read(cx).tabs_focus().is_focused(w));
                    w.press(key, cx);
                }
            }
        }).unwrap();
    };
    frame(cx, "Preview · closed", Some("click"));
    frame(cx, "Preview · closed", Some("right"));
    frame(cx, "Terminal · stopped", Some("right"));
    frame(cx, "Files · inactive", Some("backspace"));
    frame(cx, "Terminal · stopped", None);
    store.update(cx, |s, cx| {
        s.bash = true;
        s.panes = vec!["jardin".into()];
        cx.notify();
    });
    frame(cx, "Local terminal · stopped", None);
}
