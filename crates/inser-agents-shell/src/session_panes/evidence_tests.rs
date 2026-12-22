//! US31 · T157 : la comparaison des preuves rendue sur le harness simulé et la fixture du
//! comparateur. Colonnes, états partiels, tri sans gagnant, accès au diff, au résultat et à
//! l'essai, ancienneté après modification, anglais et français.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, Window, WindowBounds, WindowOptions, px, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions, Override};
use inser_agents::harness::{HarnessClient, PermissionMode, set_harness_client};
use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, install_double};
use inser_agents::new_session::comparison::{ComparisonGroup, ComparisonRequest};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::missions::proofs::ComparisonProofs;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::store::AgentsStore;
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

use crate::quick_start::comparison::{candidates, fixture_double};

const PROJECT: &str = "C:/Projets/inser";
const CONSIGNE: &str = "Ajoute un test du filtre des sessions fermées.";

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..8 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, MockHarness, Entity<AgentsStore>) {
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
        install_double(cx, fixture_double(), Some(DOUBLE_TRIGGER_VALUE)).expect("fixture installée sur le harness simulé");
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1280.0), px(900.0)) })),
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

/// Trois essais lancés par US30 depuis le store (le parcours rendu d'US30 a ses propres tests).
async fn three(cx: &mut TestAppContext, mock: &MockHarness, store: &Entity<AgentsStore>) -> ComparisonGroup {
    let variants: Vec<_> = cx.update(|cx| candidates(store.read(cx)).into_iter().map(|c| c.choice).take(3).collect());
    assert_eq!(variants.len(), 3, "trois couples proposés par le harness simulé");
    let request = ComparisonRequest { repo: Some(PROJECT.into()), consigne: CONSIGNE.into(), pieces: vec![], variants, mode: PermissionMode::Auto };
    let prep = store.update(cx, |s, cx| s.prepare_comparison(request.clone(), "d31-vue", cx));
    settle(cx, mock);
    let prep = prep.await;
    assert!(prep.ready(), "{:?}", prep.blockers);
    let start = store.update(cx, |s, cx| s.start_comparison(prep, request, cx));
    settle(cx, mock);
    let group = start.await.expect("groupe démarré");
    settle(cx, mock);
    assert_eq!(group.started_tasks().len(), 3);
    group
}

fn label(w: &mut Window, id: impl Into<gpui_kit::ElementId>) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

fn effects(mock: &MockHarness) -> usize {
    ["harness_start", "harness_send", "harness_apply_changes", "harness_resume"].iter().map(|m| mock.calls_to(m).len()).sum()
}

/// Ouvre le comparateur sur le groupe enregistré, puis « Comparer les preuves ».
fn show_evidence(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-compare", cx);
        w.render_frame(cx);
        w.click("comparison-history", cx);
        w.render_frame(cx);
        w.click(("comparison-saved", 0usize), cx);
    })
    .unwrap();
    settle(cx, mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "comparison-evidence"), "Compare evidence");
        // Les deux clics ciblent le même point. Dès le premier clic le tableau
        // recouvre le comparateur et son bouton ne doit plus être accessible.
        w.click_with_options("comparison-evidence", gpui_kit::test::ClickOptions::new().with_count(2), cx);
        w.render_frame(cx);
        assert!(w.try_find("comparison-evidence").is_none());
        assert!(w.try_find("evidence-board").is_some());
    })
    .unwrap();
    settle(cx, mock);
}

#[gpui_kit::test]
fn us31_sans_groupe_affiche_aucun_tableau_n_apparait(cx: &mut TestAppContext) {
    let (window, _mock, _) = open(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("evidence-board").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn us31_vue_colonnes_etats_partiels_tri_acces_et_anciennete(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let started = effects(&mock);
    show_evidence(cx, window, &mock);
    let tasks = group.started_tasks();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "evidence-title"), "Compare evidence");
        assert!(label(w, "evidence-base").starts_with("Every column starts from 4f1c2a9"), "{}", label(w, "evidence-base"));
        assert_eq!(label(w, "evidence-command"), "Same test everywhere: cargo test -p demo · fixture, simulated");
        for i in 0..3usize {
            assert!(w.try_find(("evidence-column", i)).is_some(), "colonne {i}");
            assert!(label(w, ("evidence-diff", i)).starts_with("Open diff · "), "{}", label(w, ("evidence-diff", i)));
            assert!(label(w, ("evidence-diff", i)).contains("version "));
            assert_eq!(label(w, ("evidence-trial", i)), "Open trial");
            // Le modèle demandé n'est pas une preuve : le harness simulé ne le relève pas.
            assert!(label(w, ("evidence-model", i)).starts_with("Model used: not reported"), "{}", label(w, ("evidence-model", i)));
        }
        assert!(label(w, ("evidence-check", 0usize)).starts_with("Passed · Matches the current version"), "{}", label(w, ("evidence-check", 0usize)));
        assert!(label(w, ("evidence-check", 1usize)).starts_with("Failed"));
        // SC-031 : test non exécuté, tarif absent et (plus bas) résultat ancien : trois indications.
        assert_eq!(label(w, ("evidence-check", 2usize)), "Test not run · local simulation");
        assert_eq!(label(w, ("evidence-cost", 1usize)), "Price unknown");
        assert_eq!(label(w, ("evidence-cost", 0usize)), "$0.42");
        assert_eq!(label(w, ("evidence-cost", 2usize)), "≈ $0.30 (estimated)");
        assert!(label(w, "evidence-totals").contains("1 trial without a price"), "{}", label(w, "evidence-totals"));
        assert!(label(w, ("evidence-flags", 1usize)).contains("Price unknown"));
        assert!(label(w, ("evidence-flags", 2usize)).contains("Test not run"));
        // Ouvrir le résultat : commande, environnement, version et provenance.
        w.click(("evidence-check", 0usize), cx);
        w.render_frame(cx);
        let result = label(w, ("evidence-result", 0usize));
        assert!(result.contains("cargo test -p demo") && result.contains("local simulation") && result.contains("12 passed"), "{result}");
        // Tri par coût : le tarif absent n'est ni zéro ni classé.
        w.click(("evidence-sort", 1usize), cx);
        w.render_frame(cx);
        assert_eq!(w.find(("evidence-sort", 1usize)).selected(), Some(true));
        assert_eq!(label(w, "evidence-ranking"), "1 trial not ranked: Price unknown.");
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(label(w, "evidence-title"), "Comparer les preuves");
            assert_eq!(label(w, ("evidence-check", 2usize)), "Test non exécuté · simulation locale");
            assert_eq!(label(w, ("evidence-cost", 1usize)), "Tarif inconnu");
            assert_eq!(label(w, "evidence-ranking"), "1 essai non classé : Tarif inconnu.");
            assert_eq!(label(w, ("evidence-trial", 0usize)), "Ouvrir l’essai");
        });
    })
    .unwrap();
    assert_eq!(effects(&mock), started, "aucun tour ni test relancé");
    let proofs = cx.update(ComparisonProofs::global);
    let checks = cx.update(|cx| ComparisonProofs::board(&group.group_id, cx).unwrap().columns.iter().filter(|c| c.check.is_some()).count());
    assert_eq!(checks, 2, "double clic : rien n'est doublé");
    // A change après son test : « Relire » le marque ancien.
    let a = tasks[0].clone();
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        let mine = params["taskId"].as_str() == Some(a.as_str());
        let real = m.real_call("harness_changes", params);
        Box::pin(async move {
            let mut out = real.await?;
            if mine {
                out["checkpoint"] = json!("cp-apres-test");
            }
            Ok(out)
        })
    });
    mock.set_override("harness_changes", Some(f));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("evidence-refresh", cx);
    })
    .unwrap();
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, ("evidence-check", 0usize)).contains("Outdated"), "{}", label(w, ("evidence-check", 0usize)));
        assert!(label(w, ("evidence-flags", 0usize)).contains("Outdated result"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(label(w, ("evidence-flags", 0usize)).contains("Résultat ancien"));
        });
        w.render_frame(cx);
        // Accès direct au diff de B : sa session dans le volet, l'onglet Changements, le tableau se ferme.
        w.click(("evidence-diff", 1usize), cx);
    })
    .unwrap();
    settle(cx, &mock);
    let b = tasks[1].clone();
    cx.update(|cx| {
        assert!(store.read(cx).panes.contains(&b));
        let tabs = ReviewTabs::global(cx);
        assert_eq!(active_tab(&tabs.read(cx).tabs(&b)).clone(), ReviewTab::Changes);
        assert!(proofs.read(cx).shown().is_none());
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("evidence-board").is_none());
    })
    .unwrap();
    assert_eq!(effects(&mock), started);
}

const TREE: &str = "5eed00000000000000000000000000000000cafe";

/// Le journal de l'hôte enrichi d'événements tels que le Kernel les enregistre (`goal.checked`
/// sans tour). Seul le relevé des contrôles les reçoit.
fn kernel_checks(mock: &MockHarness, events: Vec<Value>) {
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        let wanted = params["kinds"].as_array().is_some_and(|k| k.iter().any(|k| k == "goal.checked"));
        let task = params["taskId"].as_str().map(str::to_string);
        let extra: Vec<Value> = events.iter().filter(|e| wanted && task.as_deref() == e["taskId"].as_str()).cloned().collect();
        let real = m.real_call("harness_journal", params);
        Box::pin(async move {
            let mut out = real.await?;
            out.as_array_mut().expect("liste d'événements").extend(extra);
            Ok(out)
        })
    });
    mock.set_override("harness_journal", Some(f));
}

#[gpui_kit::test]
async fn us31_vue_controles_releves_par_l_hote_sur_leur_arbre_sans_sortie(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let started = effects(&mock);
    let tasks = group.started_tasks();
    let event = |task: &str, seq: i64, payload: Value| json!({"seq": seq, "tsMs": 1_900_000_000_000_i64 + seq, "taskId": task, "kind": "goal.checked", "payload": payload});
    kernel_checks(
        &mock,
        vec![
            event(&tasks[0], 9_001, json!({"id":"goal-a","ok":true,"tree":TREE,"results":[{"command":"bun test","status":"succeeded","exitCode":0,"durationMs":123,"output":""}]})),
            event(&tasks[1], 9_002, json!({"id":"goal-b","ok":false,"tree":TREE,"results":[
                {"command":"API_TOKEN=synthetique-0123456789abcdef bun test","status":"failed","exitCode":1,"durationMs":40,"output":"password=hunter2"}]})),
            event(&tasks[2], 9_003, json!({"id":"goal-c","ok":false,"skipped":true,"tree":TREE})),
        ],
    );
    show_evidence(cx, window, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        // Relevé de l'hôte : sur son arbre, jamais « sur la version actuelle » ; rien n'est simulé par-dessus.
        assert_eq!(label(w, ("evidence-check", 0usize)), "Host check: Passed · tree 5eed000, not linked to the diff");
        assert_eq!(label(w, ("evidence-check", 1usize)), "Host check: Failed · tree 5eed000, not linked to the diff");
        assert_eq!(label(w, ("evidence-check", 2usize)), "Test not run · reported by the host");
        assert_eq!(label(w, "evidence-command"), "No test result yet.");
        assert!(label(w, ("evidence-flags", 0usize)).contains("Check on its own tree, not linked to the diff"));
        // Le détail s'ouvre : commande expurgée, code, durée ; aucune sortie.
        w.click(("evidence-check", 1usize), cx);
        w.render_frame(cx);
        let detail = label(w, ("evidence-host-result", 1usize));
        assert!(detail.contains("bun test") && detail.contains("exit 1") && detail.contains("values masked") && detail.contains("Output not kept"), "{detail}");
        assert!(!detail.contains("synthetique-0123") && !detail.contains("hunter2"), "{detail}");
        // Tri par résultat : aucune observation classée.
        w.click(("evidence-sort", 3usize), cx);
        w.render_frame(cx);
        assert!(label(w, "evidence-ranking").starts_with("3 trials not ranked"), "{}", label(w, "evidence-ranking"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(label(w, ("evidence-check", 0usize)), "Contrôle de l’hôte : Réussi · arbre 5eed000, non relié au diff");
            assert_eq!(label(w, ("evidence-check", 2usize)), "Test non exécuté · relevé par l’hôte");
            assert!(label(w, ("evidence-host-result", 1usize)).contains("Sortie non conservée"));
        });
    })
    .unwrap();
    assert_eq!(effects(&mock), started, "aucun tour ni test relancé");
}

// --- US32 · T161 : choisir, relire, appliquer localement ; deux fenêtres, reprise ---

use inser_agents::review::actions::apply_host::{DoubleApply, Fault, install_apply_double, kernel_apply_refusal};
use inser_agents::review::actions::comparison_apply::ComparisonApply;
use inser_agents_ui::review::review_actions::choice;

/// Une seconde fenêtre de l'application, sur le même store et le même profil.
fn second_window(cx: &mut TestAppContext, mock: &MockHarness) -> AnyWindowHandle {
    let window = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1280.0), px(900.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap().0
    });
    settle(cx, mock);
    window
}

fn apply_effects(mock: &MockHarness) -> usize {
    ["harness_apply_changes", "harness_publish_changes", "harness_rebase", "harness_restore_checkpoint"].iter().map(|m| mock.calls_to(m).len()).sum()
}

#[gpui_kit::test]
async fn us32_vue_favori_deux_fenetres_ancien_apercu_refuse_application_et_accuse_coupe(cx: &mut TestAppContext) {
    let (w1, mock, store) = open(cx);
    let apply = DoubleApply::seeded(std::rc::Rc::new(fixture_double()));
    cx.update(|cx| install_apply_double(cx, apply.clone(), Some(DOUBLE_TRIGGER_VALUE))).expect("double d'application sur la fixture");
    let group = three(cx, &mock, &store).await;
    let started = apply_effects(&mock);
    show_evidence(cx, w1, &mock);
    let w2 = second_window(cx, &mock);
    let labels: Vec<String> = group.variants.iter().map(|v| v.label.clone()).collect();

    // Fenêtre 1 : A retenu, sa revue figée ; le choix n'écrit rien.
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "choice-title"), "Choose and apply");
        assert!(label(w, "choice-favorite").starts_with("No favorite yet"));
        w.click(("evidence-favorite", 0usize), cx);
        w.render_frame(cx);
        assert_eq!(w.find(("evidence-favorite", 0usize)).selected(), Some(true));
        assert_eq!(label(w, ("evidence-favorite", 0usize)), "Favorite");
        w.click("choice-review", cx);
    })
    .unwrap();
    settle(cx, &mock);
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("choice-confirm").is_some(), "{}", label(w, "choice-notice"));
        assert_eq!(label(w, "choice-confirm"), format!("Apply {} locally", labels[0]));
    })
    .unwrap();
    let old_preview = cx.update(|cx| ComparisonApply::file(&group.group_id, cx)).unwrap().1.preview.expect("revue de A").preview_id;
    // Fenêtre 2 : elle voit A, puis retient B.
    cx.update_window(w2, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("evidence-board").is_some(), "le tableau est aussi affiché dans la seconde fenêtre");
        assert_eq!(w.find(("evidence-favorite", 0usize)).selected(), Some(true));
        w.click(("evidence-favorite", 1usize), cx);
        w.render_frame(cx);
        assert_eq!(w.find(("evidence-favorite", 1usize)).selected(), Some(true));
    })
    .unwrap();
    // Fenêtre 1 se redessine : B est le favori, l'ancienne revue de A a disparu.
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("evidence-favorite", 1usize)).selected(), Some(true));
        assert_eq!(w.find(("evidence-favorite", 0usize)).selected(), Some(false));
        assert!(w.try_find("choice-confirm").is_none() && w.try_find("choice-preview").is_none());
    })
    .unwrap();
    // Un clic resté sur l'ancien rendu (course avant le nouveau dessin) envoie l'ancien aperçu :
    // refusé, écarts montrés.
    let chosen = cx.update(ComparisonApply::global);
    let t = chosen.update(cx, |a, cx| a.confirm(&group.group_id, &old_preview, cx));
    settle(cx, &mock);
    assert_eq!(t.await, Ok(inser_agents::review::actions::comparison_apply::Confirmed::Drifted));
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "choice-notice").starts_with("This confirmation is no longer valid"), "{}", label(w, "choice-notice"));
        assert!(label(w, "choice-drifts").contains(&format!("The favorite is now {}.", labels[1])), "{}", label(w, "choice-drifts"));
        assert_eq!(w.find(("evidence-favorite", 1usize)).selected(), Some(true));
        assert!(w.try_find("choice-confirm").is_none(), "nouvelle revue exigée");
        w.click("choice-review", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(apply.calls(), 0, "ni le choix ni la revue n'écrivent");

    // Revue de B : copie, point, base, projet cible, test, autres essais.
    apply.fail_next(Fault::LoseAfterEffect);
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "choice-preview-copy").starts_with("Copy: /synthetic/inser-comparison/"), "{}", label(w, "choice-preview-copy"));
        assert!(label(w, "choice-preview-checkpoint").starts_with("Checkpoint "));
        assert!(label(w, "choice-preview-target").starts_with("Target project: C:/Projets/inser at 4f1c2a9"), "{}", label(w, "choice-preview-target"));
        assert_eq!(label(w, "choice-preview-check"), "Test: failed on this version. Review before applying.");
        let others = label(w, "choice-preview-others");
        assert!(others.contains(&labels[0]) && others.contains(&labels[2]), "{others}");
        // Double clic sur la seconde décision : un seul envoi ; l'accusé est coupé.
        w.click_with_options("choice-confirm", gpui_kit::test::ClickOptions::new().with_count(2), cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!((apply.calls(), apply.effects().len()), (1, 1));
    // Rouvrir le groupe : la vérification part seule, confronte reçu et fichiers, rien n'est renvoyé.
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        w.click("evidence-close", cx);
        w.render_frame(cx);
    })
    .unwrap();
    cx.update_window(w1, |_, w, cx| {
        assert!(w.try_find("evidence-board").is_none());
        ComparisonProofs::global(cx).update(cx, |p, cx| p.show(Some(group.group_id.clone()), cx));
        w.render_frame(cx);
    })
    .unwrap();
    settle(cx, &mock);
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "choice-notice").contains("receipt found"), "{}", label(w, "choice-notice"));
        assert!(label(w, "choice-receipt").contains("Applied to the project"), "{}", label(w, "choice-receipt"));
        assert_eq!(label(w, ("evidence-applied", 1usize)), "Applied to the project");
        assert!(w.try_find(("evidence-applied", 0usize)).is_none() && w.try_find(("evidence-applied", 2usize)).is_none());
        // A et C restent accessibles après le succès.
        assert_eq!(label(w, ("choice-other", 0usize)), format!("Open {}", labels[0]));
        assert_eq!(label(w, ("choice-other", 2usize)), format!("Open {}", labels[2]));
        assert!(label(w, ("evidence-diff", 0usize)).starts_with("Open diff · "));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(label(w, "choice-title"), "Choisir et appliquer");
            assert_eq!(label(w, ("evidence-favorite", 1usize)), "Favori");
            assert_eq!(label(w, ("evidence-applied", 1usize)), "Appliquée au projet");
            assert!(label(w, "choice-receipt").starts_with(&format!("Dernière application : {} · Appliquée au projet", labels[1])));
            assert_eq!(label(w, ("choice-other", 0usize)), format!("Ouvrir {}", labels[0]));
        });
        w.render_frame(cx);
    })
    .unwrap();
    assert_eq!(apply.receipt_calls(), 1);
    assert_eq!((apply.calls(), apply.effects().len()), (1, 1), "aucune répétition de l'effet incertain");
    let b = group.find(&group.attempt_refs()[1].attempt_id).unwrap().1.attempt_id.clone();
    assert!(apply.target_files(PROJECT).iter().filter(|(p, _)| p.as_str() != "notes-locales.txt").all(|(_, c)| c.starts_with(&format!("{b}@"))));
    assert_eq!(apply_effects(&mock), started, "ni harness_apply_changes ni publication");

    // « Ouvrir le diff » du favori : sa session dans le volet, sur l'onglet Changements.
    cx.update_window(w1, |_, w, cx| {
        w.render_frame(cx);
        w.click("choice-open-diff", cx);
    })
    .unwrap();
    settle(cx, &mock);
    let task_b = group.started_tasks()[1].clone();
    cx.update(|cx| {
        assert!(store.read(cx).panes.contains(&task_b));
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(&task_b)).clone(), ReviewTab::Changes);
        assert!(ComparisonProofs::global(cx).read(cx).shown().is_none());
    });
    assert_eq!(apply_effects(&mock), started);
}

/// L'état rendu sur l'hôte réel : sans garantie, la raison et l'ouverture du diff, aucune application.
struct RealHostProbe {
    group: String,
}

impl gpui_kit::Render for RealHostProbe {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        use gpui_kit::ParentElement as _;
        let board = ComparisonProofs::board(&self.group, cx).expect("tableau");
        let view = choice::view_of(&self.group, cx).map(|mut v| {
            v.guarantee = inser_agents::review::actions::apply_host::ApplyGuarantee::Absent(kernel_apply_refusal());
            v
        });
        gpui_kit::div().child(choice::panel(&view, &board, cx))
    }
}

#[gpui_kit::test]
async fn us32_vue_hote_reel_raison_claire_et_diff_sans_application(cx: &mut TestAppContext) {
    let (_w1, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let first = group.attempt_refs()[1].attempt_id.clone();
    let chosen = cx.update(ComparisonApply::global);
    chosen.update(cx, |a, cx| a.select(&group.group_id, &first, 0, cx)).expect("favori");
    let t = chosen.update(cx, |a, cx| a.preview(&group.group_id, cx));
    settle(cx, &mock);
    t.await.expect("revue figée");
    let started = apply_effects(&mock);
    let probe = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1000.0), px(800.0)) })),
            ..Default::default()
        };
        let id = group.group_id.clone();
        gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| RealHostProbe { group: id })).unwrap().0
    });
    cx.update_window(probe, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "choice-guarantee"), kernel_apply_refusal());
        assert!(label(w, "choice-guarantee").contains("Open the diff"));
        assert_eq!(w.find("choice-confirm").disabled(), Some(true), "rien ne part sans garantie");
        assert!(label(w, "choice-open-diff").starts_with("Open "));
        w.click("choice-confirm", cx);
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(label(w, "choice-guarantee").starts_with("Ce harness ne peut pas appliquer un essai au projet relu"));
        });
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(apply_effects(&mock), started);
    let records = cx.update(|cx| ComparisonApply::file(&group.group_id, cx)).unwrap().1.applications.len();
    assert_eq!(records, 0, "aucune intention écrite");
}

/// SP-A01 · « Ouvrir le diff » d'un essai : son action principale (la session dans le volet,
/// l'onglet Changements, le tableau refermé) marche toujours. Fenêtre étroite : aucune fiche ne
/// s'ouvre par-dessus le fil, le bouton reste disponible. Fenêtre large : la fiche s'ouvre dans sa colonne.
#[gpui_kit::test]
async fn sp_a01_open_diff_opens_the_card_only_where_its_column_fits(cx: &mut TestAppContext) {
    use crate::session_panel::SESSION_PANEL_ID;
    let (window, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let started = effects(&mock);
    let tasks = group.started_tasks();
    // SP-A02 : « Ouvrir le diff » ouvre aussi la revue ; la colonne de la fiche doit tenir à côté
    // d'elle, d'où 2 400 px (au lieu de 1 280) pour le cas « colonne ».
    for (width, column, language) in [(900., false, Language::French), (2400., true, Language::English)] {
        store.update(cx, |s, cx| s.set_context_open(false, cx));
        cx.simulate_window_resize(window, size(px(width), px(900.)));
        // Les panneaux finissent leur animation : la colonne se mesure hors transition.
        for _ in 0..2 {
            settle(cx, &mock);
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.executor().advance_clock(std::time::Duration::from_millis(300));
        }
        settle(cx, &mock);
        let task = tasks[if column { 2 } else { 1 }].clone();
        if column {
            // La fiche de cette session a été fermée : seule la demande explicite la rouvre.
            store.update(cx, |s, cx| s.open_session(&task, false, cx));
            settle(cx, &mock);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                crate::session_panel::close_panel(&task, cx);
            })
            .unwrap();
            settle(cx, &mock);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find(SESSION_PANEL_ID).is_none(), "fiche fermée");
            })
            .unwrap();
            store.update(cx, |s, cx| s.new_session(Some(PROJECT.into()), cx));
            settle(cx, &mock);
        }
        show_evidence(cx, window, &mock);
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            w.click(("evidence-diff", if column { 2usize } else { 1usize }), cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update(|cx| {
            assert!(store.read(cx).panes.contains(&task), "{width}");
            let tabs = ReviewTabs::global(cx);
            assert_eq!(active_tab(&tabs.read(cx).tabs(&task)).clone(), ReviewTab::Changes, "{width}");
        });
        for _ in 0..3 {
            cx.update_window(window, |_, w, cx| {
                with_language(language, || w.render_frame(cx));
                assert!(w.try_find("evidence-board").is_none());
                assert_eq!(w.try_find(SESSION_PANEL_ID).is_some(), column, "{width} : fiche");
                if !column {
                    assert!(w.try_find("agents-tb-session-panel").is_some(), "{width} : bouton");
                }
            })
            .unwrap();
            settle(cx, &mock);
        }
    }
    assert_eq!(effects(&mock), started, "aucun tour relancé");
}

fn closed_panels(cx: &mut TestAppContext) -> Value {
    cx.update(|cx| inser_agents::persist::storage(cx).get_json("inser.agents.closedSessionPanels"))
}

/// Les panneaux finissent leur animation à la largeur `width` : la colonne se mesure hors transition.
fn settle_at(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness, width: f32) {
    cx.simulate_window_resize(window, size(px(width), px(900.)));
    for _ in 0..2 {
        settle(cx, mock);
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_millis(300));
    }
    settle(cx, mock);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

/// SP-A02 · Le tableau des preuves couvre les volets : la colonne de la fiche n'est plus
/// mesurée. Ni le raccourci ni la commande ne changent alors la préférence enregistrée, et la
/// palette ne propose plus la commande. Le tableau refermé, la fiche revient telle qu'elle était.
#[gpui_kit::test]
async fn sp_a02_the_comparator_invalidates_the_card_measure(cx: &mut TestAppContext) {
    use crate::session_panel::SESSION_PANEL_ID;
    let shortcut = inser_ui::keys::keystrokes_for("ctrl-shift-b", cfg!(target_os = "macos"));
    let (window, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let task = group.started_tasks()[0].clone();
    store.update(cx, |s, cx| s.open_session(&task, false, cx));
    settle_at(cx, window, &mock, 1400.);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_some(), "la colonne tient");
    })
    .unwrap();
    assert!(cx.update(|cx| inser_ui::commands::Commands::is_enabled(cx, "agents.toggleSessionPanel")));
    let id = group.group_id.clone();
    cx.update(|cx| ComparisonProofs::global(cx).update(cx, |p, cx| p.show(Some(id), cx)));
    settle(cx, &mock);
    for language in [Language::English, Language::French] {
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            assert!(w.try_find("evidence-board").is_some());
            assert!(w.try_find(SESSION_PANEL_ID).is_none() && w.try_find("agents-tb-session-panel").is_none());
            w.press(&shortcut, cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| crate::view::toggle_session_panel(w, cx)).unwrap();
        settle(cx, &mock);
        assert!(!cx.update(|cx| inser_agents::review::panel::SessionPanel::inline(&task, cx)), "aucune colonne mesurée sous le tableau");
        assert_eq!(closed_panels(cx), Value::Null, "la préférence n'a pas bougé ({language:?})");
    }
    cx.update(|cx| ComparisonProofs::global(cx).update(cx, |p, cx| p.show(None, cx)));
    settle_at(cx, window, &mock, 1400.);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_some(), "la fiche revient ouverte");
    })
    .unwrap();
    assert_eq!(closed_panels(cx), Value::Null);
    // Board puis Réglages : le volet disparaît aussi, la mesure avec lui.
    for view in [inser_agents::store::View::Board, inser_agents::store::View::Settings] {
        store.update(cx, |s, cx| {
            s.view = view;
            cx.notify();
        });
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press(&shortcut, cx);
        })
        .unwrap();
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| crate::view::toggle_session_panel(w, cx)).unwrap();
        settle(cx, &mock);
        assert!(!cx.update(|cx| inser_agents::review::panel::SessionPanel::inline(&task, cx)), "{view:?}");
        assert_eq!(closed_panels(cx), Value::Null, "{view:?}");
        store.update(cx, |s, cx| {
            s.view = inser_agents::store::View::Sessions;
            cx.notify();
        });
        settle_at(cx, window, &mock, 1400.);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(SESSION_PANEL_ID).is_some(), "{view:?} : la fiche revient ouverte");
        })
        .unwrap();
    }
}

/// SP-A02 · « Ouvrir le diff » d'un essai ouvre toujours la revue sur l'onglet Changements,
/// fenêtre étroite (sans fiche) comme large (la fiche dans sa colonne à côté de la revue), en
/// français et en anglais.
#[gpui_kit::test]
async fn sp_a02_open_diff_always_opens_the_review_on_changes(cx: &mut TestAppContext) {
    use crate::session_panel::SESSION_PANEL_ID;
    let (window, mock, store) = open(cx);
    let group = three(cx, &mock, &store).await;
    let tasks = group.started_tasks();
    for (index, width, column, language) in [(1usize, 900., false, Language::French), (2usize, 2400., true, Language::English)] {
        settle_at(cx, window, &mock, width);
        store.update(cx, |s, cx| {
            s.set_context_open(false, cx);
            s.new_session(Some(PROJECT.into()), cx);
        });
        settle(cx, &mock);
        show_evidence(cx, window, &mock);
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            w.click(("evidence-diff", index), cx);
        })
        .unwrap();
        settle_at(cx, window, &mock, width);
        let task = tasks[index].clone();
        cx.update(|cx| {
            let s = store.read(cx);
            assert!(s.panes.contains(&task) && s.context_open, "{width} : la revue est ouverte");
            assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(&task)).clone(), ReviewTab::Changes, "{width}");
        });
        cx.update_window(window, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            assert!(w.try_find("evidence-board").is_none());
            assert!(w.try_find("agents-context").is_some(), "{width} : revue rendue");
            assert_eq!(w.try_find(SESSION_PANEL_ID).is_some(), column, "{width} : fiche");
        })
        .unwrap();
    }
}
