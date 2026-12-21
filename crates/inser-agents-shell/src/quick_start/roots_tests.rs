//! US19 · Quick Start avec des dossiers supplémentaires, sur le harness simulé et des dossiers
//! synthétiques : refus tant que la garde n'est pas levée (annonce absente, puis attribution
//! non prouvée), accès réel montré, retrait au clavier, doublon éliminé, mono-dépôt inchangé.
//! Ces tests ne valident pas le rendu : le coordinateur joue la fixture décrite dans
//! `docs/racines-session.md`.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::defaults::TASK_DEFAULTS_KEY;
use inser_agents::harness::mock::{MockHarness, MockOptions, Override};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::DraftSlot;
use inser_core::i18n::{Language, with_language};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("dossier temporaire");
        let root = tmp.path().canonicalize().unwrap();
        for repo in ["api", "client"] {
            std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
            std::fs::create_dir_all(root.join(repo).join("src")).unwrap();
            std::fs::write(root.join(repo).join("src/index.rs"), "pub fn version() -> u32 { 1 }\n").unwrap();
        }
        Self { _tmp: tmp, root }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

/// Le mode Agents sur le mock, puis un écran « nouvelle session » du second volet sur `project`.
fn open(cx: &mut TestAppContext, project: &str) -> (AnyWindowHandle, Entity<QuickStart>, MockHarness) {
    open_with(cx, project, false)
}

/// Comme [`open`] ; `compare` installe l'hôte de comparaison simulé (US30) qui propose l'entrée
/// « Comparer des moteurs ».
fn open_with(cx: &mut TestAppContext, project: &str, compare: bool) -> (AnyWindowHandle, Entity<QuickStart>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    let storage = Storage::memory();
    storage.set_json(TASK_DEFAULTS_KEY, &json!({ "engine": "claude" })).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, storage);
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        if compare {
            use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, install_double};
            install_double(cx, comparison::fixture_double(), Some(DOUBLE_TRIGGER_VALUE)).expect("hôte de comparaison simulé");
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
    });
    settle(cx, &mock);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(560.0)) })),
        ..Default::default()
    };
    let (window, quick) = cx.update(|cx| {
        AgentsStore::global(cx).update(cx, |s, cx| s.set_draft_project(DraftSlot::Second, Some(project.into()), cx));
        let (window, quick) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| QuickStart::new(DraftSlot::Second, w, cx))).unwrap();
        (window, quick)
    });
    settle(cx, &mock);
    (window, quick, mock)
}

fn label(w: &mut Window, id: &'static str) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

fn choose_extras(cx: &mut TestAppContext, quick: &Entity<QuickStart>, mock: &MockHarness, extras: Vec<String>) {
    quick.update(cx, |q, cx| {
        q.roots.extras = extras;
        q.read_roots(cx);
    });
    settle(cx, mock);
}

/// Tape `text` puis Entrée dans l'écran.
fn enter(cx: &mut TestAppContext, window: AnyWindowHandle, quick: &Entity<QuickStart>, mock: &MockHarness, text: &str) {
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.render_frame(cx);
        w.input(text, cx);
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, mock);
}

fn announce_extra_directories(mock: &MockHarness) {
    let f: Override = Arc::new(|params, m| {
        let real = m.real_call("harness_status", params);
        Box::pin(async move {
            let mut status = real.await?;
            status["rpcProtocol"] = json!(4);
            status["extraDirectoriesProtocol"] = json!(1);
            Ok(status)
        })
    });
    mock.set_override("harness_status", Some(f));
}

#[gpui_kit::test]
fn session_roots_quick_start_refuse_le_multi_depot_puis_repart_en_mono(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let panel = label(w, "quick-start-roots");
        assert!(!panel.is_empty());
        let refusal = label(w, "quick-start-roots-refusal");
        assert!(refusal.contains("doesn’t announce additional folders"), "{refusal}");
        assert!(w.try_find("quick-start-roots-keep-primary").is_some());
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "Aligne le client sur l'API.");
    assert!(mock.calls_to("harness_start").is_empty(), "aucun départ sans négociation");

    // L'hôte annonce `extraDirectoriesProtocol` 1, mais ne qualifie pas ses résultats par racine.
    announce_extra_directories(&mock);
    quick.update(cx, |q, cx| {
        q.roots = Default::default();
        q.roots.extras = vec![lab.path("client")];
        q.read_roots(cx);
    });
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let refusal = label(w, "quick-start-roots-refusal");
        assert!(refusal.contains("doesn’t identify each folder"), "{refusal}");
        assert!(w.try_find("quick-start-roots-allow-direct").is_none(), "aucun accord proposé avant la preuve");
    })
    .unwrap();
    // L'accès réel de chaque racine, en français.
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.refresh();
            w.render_frame(cx);
            let refusal = label(w, "quick-start-roots-refusal");
            assert!(refusal.contains("n’identifie pas chaque dossier"), "{refusal}");
        })
    })
    .unwrap();
    quick.update(cx, |q, cx| match q.roots_view(cx) {
        roots::RootsView::Ready { plan, .. } => {
            assert_eq!(plan.lines.len(), 2);
            assert!(plan.lines[1].access_text().contains("Direct access"), "{}", plan.lines[1].access_text());
        }
        _ => panic!("racines lues attendues"),
    });
    enter(cx, window, &quick, &mock, "");
    assert!(mock.calls_to("harness_start").is_empty(), "aucun départ sans attribution prouvée");

    // Retirer le dossier au clavier : la session redevient mono-dépôt et part comme avant.
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.press("ctrl-shift-backspace", cx);
    })
    .unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, _| assert!(q.roots.extras.is_empty()));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_none(), "mono-dépôt : aucun panneau");
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "le brouillon part une fois");
    assert!(starts[0].get("extraDirectories").is_none());
    assert_eq!(starts[0]["repo"], json!(lab.path("api")));
}

#[gpui_kit::test]
fn session_roots_quick_start_doublon_elimine_part_en_mono(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    choose_extras(cx, &quick, &mock, vec![format!("{}/", lab.path("api"))]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let mono = label(w, "quick-start-roots-mono");
        assert!(mono.contains("Only the primary project remains"), "{mono}");
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "Corrige la version.");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert!(starts[0].get("extraDirectories").is_none(), "le doublon n'est jamais envoyé");
}

/// La comparaison (US30) démarre ses sessions sur le seul projet principal : avec des dossiers
/// supplémentaires choisis, elle les perdrait sans le dire. Elle n'est donc pas proposée, un volet
/// déjà ouvert se ferme, et rien ne démarre ; retirer les dossiers la rend telle quelle.
#[gpui_kit::test]
fn session_roots_quick_start_comparaison_retiree_tant_que_des_dossiers_sont_choisis(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_with(cx, &lab.path("api"), true);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-compare").is_some(), "mono-dépôt : la comparaison reste proposée");
        w.click("quick-start-compare", cx);
        w.render_frame(cx);
        assert!(w.try_find("comparison-sheet").is_some(), "volet de comparaison ouvert");
    })
    .unwrap();
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    cx.update_window(window, |_, w, cx| {
        w.refresh();
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_some(), "les racines sont montrées");
        assert!(w.try_find("quick-start-compare").is_none(), "aucune comparaison avec des dossiers supplémentaires");
        assert!(w.try_find("comparison-sheet").is_none(), "le volet ouvert se ferme");
    })
    .unwrap();
    quick.update(cx, |q, _| assert!(q.comparison.is_none(), "aucun volet gardé en mémoire"));
    assert!(mock.calls_to("harness_start").is_empty(), "rien ne démarre");

    // Retirer le dossier : la comparaison revient, sans départ.
    quick.update(cx, |q, cx| q.keep_primary_only(cx));
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.refresh();
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_none());
        assert!(w.try_find("quick-start-compare").is_some(), "mono-dépôt retrouvé : comparaison proposée");
    })
    .unwrap();
    assert!(mock.calls_to("harness_start").is_empty());
}
