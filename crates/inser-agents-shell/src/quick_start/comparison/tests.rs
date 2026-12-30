//! US30 · T153 : le parcours rendu sur le harness simulé et la fixture du coordinateur.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::NEW_DRAFT;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_core::i18n::{Language, with_language};

const PROJECT: &str = "C:/Projets/inser";
const CONSIGNE: &str = "Ajoute un test du filtre des sessions fermées.";

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..6 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

fn open(cx: &mut TestAppContext, fixture: bool) -> (AnyWindowHandle, MockHarness, Entity<AgentsStore>) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        // Sans le déclencheur, la fixture est refusée ; avec, seulement sur le harness simulé.
        assert!(install_fixture(cx).is_err());
        if fixture {
            let trigger = inser_agents::new_session::comparison::host::DOUBLE_TRIGGER_VALUE;
            install_double(cx, fixture_double(), Some(trigger)).expect("fixture installée sur le harness simulé");
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1100.0), px(900.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, &mock);
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.new_session(Some(PROJECT.into()), cx);
    });
    settle(cx, &mock);
    (window, mock, store)
}

fn label(w: &mut Window, id: impl Into<gpui_kit::ElementId>) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn us30_sans_hote_de_comparaison_la_nouvelle_session_ne_change_pas(cx: &mut TestAppContext) {
    let (window, mock, _) = open(cx, false);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start").is_some());
        assert!(w.try_find("quick-start-compare").is_none());
        assert!(w.try_find("comparison-sheet").is_none());
    })
    .unwrap();
    assert!(mock.calls_to("harness_start").is_empty());
}

/// DEV-INS-312 : ce que l'organisation refuse ne se propose pas à la comparaison, et le menu « Agent »
/// le dit avant le choix.
#[gpui_kit::test]
fn un_moteur_refuse_par_l_organisation_ne_se_compare_pas(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, true);
    let engines = |cx: &mut TestAppContext| cx.update(|cx| {
        candidates(store.read(cx)).into_iter().map(|c| c.choice.engine).collect::<std::collections::BTreeSet<_>>()
    });
    assert!(engines(cx).len() > 1);
    store.update(cx, |s, cx| {
        let rules = inser_agents::harness::PolicyRules { engines: Some(vec!["claude".into()]), ..Default::default() };
        s.impose_policy(Some("Exemple"), rules);
        cx.notify();
    });
    settle(cx, &mock);
    assert_eq!(engines(cx).into_iter().collect::<Vec<_>>(), ["claude"]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("engine-chip", cx);
        w.render_frame(cx);
        // Un moteur à plusieurs comptes a une ligne par compte.
        let lines = |w: &Window, engine: &str| {
            let ids = store.read(cx).session_accounts(engine).into_iter().map(|a| format!("engine-{engine}-{}", a.account.id));
            ids.chain([format!("engine-{engine}")]).filter_map(|id| w.try_find(gpui_kit::SharedString::from(id))).map(|line| line.label().unwrap_or_default().to_string()).collect::<Vec<_>>()
        };
        let (codex, claude) = (lines(w, "codex"), lines(w, "claude"));
        assert!(!codex.is_empty() && codex.iter().all(|line| line.ends_with(" · Not allowed")), "{codex:?}");
        assert!(!claude.is_empty() && claude.iter().all(|line| !line.contains("Not allowed")), "{claude:?}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn us30_parcours_rendu_selection_recapitulatif_groupe_et_volets(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, true);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input(CONSIGNE, cx);
    })
    .unwrap();
    settle(cx, &mock);
    let picks: Vec<usize> = cx.update(|cx| {
        let offered = candidates(store.read(cx));
        ["codex", "claude"].iter().filter_map(|e| offered.iter().position(|c| c.choice.engine == *e)).collect()
    });
    assert_eq!(picks.len(), 2, "codex et claude proposés");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-compare", cx);
        w.render_frame(cx);
        assert_eq!(label(w, "comparison-title"), "Compare engines");
        for &i in &picks {
            w.click(("comparison-variant", i), cx);
        }
        w.render_frame(cx);
        for &i in &picks {
            assert_eq!(w.find(("comparison-variant", i)).selected(), Some(true));
        }
        w.click("comparison-prepare", cx);
        w.click(("comparison-variant", picks[0]), cx);
        w.render_frame(cx);
        assert_eq!(w.find(("comparison-variant", picks[0])).selected(), Some(true));
    })
    .unwrap();
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "comparison-base"), "Base: commit 4f1c2a9 on main.");
        assert_eq!(label(w, "comparison-excluded"), "Not included in the copies: notes-locales.txt.");
        assert_eq!(label(w, "comparison-consigne"), CONSIGNE);
        assert_eq!(label(w, "comparison-pieces"), "No attachment.");
        assert!(label(w, "comparison-limits").contains("one worktree each"));
        assert!(w.try_find(("comparison-blocker", 0usize)).is_none());
        assert_eq!(label(w, "comparison-start"), "Start 2 trials");
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(label(w, "comparison-title"), "Comparer des moteurs");
            assert_eq!(label(w, "comparison-base"), "Base : commit 4f1c2a9 sur main.");
            assert_eq!(label(w, "comparison-start"), "Lancer 2 essais");
        });
        w.render_frame(cx);
        // Double clic : une seule confirmation part.
        w.click("comparison-start", cx);
        w.click("comparison-start", cx);
    })
    .unwrap();
    settle(cx, &mock);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 2);
    assert!(starts.iter().all(|s| s["repo"].as_str().unwrap().starts_with("/synthetic/inser-comparison/cmp-") && s["consigne"] == CONSIGNE));
    assert_ne!(starts[0]["repo"], starts[1]["repo"]);
    // Le brouillon et ses pièces restent : rien n'est vidé par la comparaison.
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, CONSIGNE));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, ("comparison-trial", 0usize)).ends_with("· Started"), "{}", label(w, ("comparison-trial", 0usize)));
        assert!(label(w, "comparison-group-base").starts_with("Every trial starts from 4f1c2a9"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(label(w, ("comparison-trial", 1usize)).ends_with("· Démarré"));
        });
        w.render_frame(cx);
        w.click("comparison-close", cx);
        w.render_frame(cx);
        assert!(w.try_find("comparison-sheet").is_none());
        w.click("quick-start-compare", cx);
        w.render_frame(cx);
        w.click("comparison-history", cx);
        w.render_frame(cx);
        assert!(label(w, ("comparison-saved", 0usize)).contains("4f1c2a9"));
        w.click(("comparison-saved", 0usize), cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(mock.calls_to("harness_start").len(), 2);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "comparison-original"), CONSIGNE);
        w.click("comparison-open", cx);
    })
    .unwrap();
    settle(cx, &mock);
    let tasks: Vec<String> = starts.iter().map(|s| s["taskId"].as_str().unwrap().to_string()).collect();
    cx.update(|cx| {
        let s = store.read(cx);
        assert_eq!(s.panes, tasks);
    });
}

#[gpui_kit::test]
fn crv_a07_comparer_deja_ouvert(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, true);
    let drafts = cx.update(DraftsStore::global);
    let (owner, sheet) = cx.update_window(window, |_, w, cx| {
        let owner = cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx));
        let sheet = cx.new(|cx| ComparisonSheet::new(owner.downgrade(), DraftSlot::Primary, PermissionMode::Auto, cx));
        (owner, sheet)
    }).unwrap();
    let choices = store.read_with(cx, |s, _| candidates(s));
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, inser_agents::compose::drafts::Draft::text(CONSIGNE), cx));
    sheet.update(cx, |s, cx| {
        for engine in ["claude", "codex"] {
            s.toggle(choices.iter().find(|c| c.choice.engine == engine).unwrap().choice.clone(), cx);
        }
        s.prepare(cx);
    });
    settle(cx, &mock);
    assert!(sheet.read_with(cx, |s, _| s.preparation.as_ref().unwrap().ready()));
    // Même texte, mais la génération est désormais celle d’une correction.
    drafts.update(cx, |d, cx| {
        d.set_draft(NEW_DRAFT, Default::default(), cx);
        d.set_draft(NEW_DRAFT, inser_agents::compose::drafts::Draft::text(CONSIGNE), cx);
        d.mark_correction(NEW_DRAFT, "corr-test");
    });
    for lang in [Language::English, Language::French] {
        with_language(lang, || sheet.update(cx, |s, cx| {
            s.start(cx);
            s.prepare(cx);
            assert!(s.preparation.is_none() && !s.busy());
            assert_eq!(s.notice.as_deref(), comparison_refusal(s.slot, cx));
        }));
    }
    settle(cx, &mock);
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(store.read_with(cx, |s, cx| s.comparison_ids(cx)).is_empty());
    drop(owner);
}
