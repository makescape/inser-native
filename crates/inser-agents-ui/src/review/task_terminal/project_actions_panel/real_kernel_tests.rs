//! U53-E01 · La vue sur la forme réelle des `task.created` (Kernel 0.6.1 et 0.6.8) : session sur
//! place (`worktree` égal au dossier du projet, `inPlace: true`, `"worker": null`) et refus lisible
//! d'une session sur place contradictoire. Vue réelle dans l'onglet Terminal (fenêtre de test),
//! harness simulé accordé à cette forme, hôte d'actions double (aucun processus), anglais puis
//! français.

use inser_agents::harness::JournalEvent;
use inser_agents::review::terminals::project_actions::session_roots;
use serde_json::json;

use super::*;

const REFUSED_EN: &str = "This session works in place, but its log names another folder. Project actions stay unavailable.";
const REFUSED_FR: &str = "Cette session travaille sur place, mais son journal nomme un autre dossier. Les actions du projet restent indisponibles.";

/// Une session sur place dans un dépôt : le panneau « Actions du projet » est là, sa copie est le
/// dossier du projet, rien n'est parti seul, aucune ligne ne dit « aucune tentative », et l'action
/// manuelle se lance une fois dans le dossier du projet.
#[gpui_kit::test]
async fn project_actions_panel_in_place_session_has_its_panel(cx: &mut TestAppContext) {
    let (store, mock, _worktree) = created_then_closed(cx).await;
    // Un dossier sans dépôt, comme au relevé réel : le store aligne le placement sur le dossier.
    let id = start_in(&store, &mock, cx, "C:/Dossiers/notes", Placement::Folder).await;
    let host = Host::new();
    approve(cx, &host);
    let actions = instance(cx, &host, true);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-actions-title").as_deref(), Some("Project actions"));
    assert_eq!(label(cx, window, "project-actions-copy").as_deref(), Some("Copy: /canonique/projet"));
    assert_eq!(label(cx, window, "project-actions-error"), None);
    assert_eq!(label(cx, window, "project-action-status-setup"), None, "sur place : jamais « aucune tentative »");
    assert_eq!(label(cx, window, "project-action-run-serve").as_deref(), Some("Run · Action serve"));
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("project-actions-title").label(), Some("Actions du projet"));
            assert_eq!(w.find("project-actions-copy").label(), Some("Copie : /canonique/projet"));
            assert_eq!(w.find("project-action-run-serve").label(), Some("Lancer · Action serve"));
            assert!(w.try_find("project-action-status-setup").is_none());
        });
    })
    .unwrap();
    assert_eq!(host.starts(), 0, "rien ne part seul sur place");

    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("project-action-run-serve", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert_eq!(host.starts(), 1);
    assert_eq!(host.0.borrow().starts[0].copy, PROJECT, "dans le dossier du projet");
    assert!(!actions.read_with(cx, |a, _| a.copies[&id].worktree), "sur place : pas un worktree");
}

/// Annoncée sur place, mais son journal nomme un autre dossier : refus, comme avant, et le motif
/// se lit dans le panneau, en anglais puis en français.
#[gpui_kit::test]
async fn project_actions_panel_in_place_contradiction_says_why(cx: &mut TestAppContext) {
    let (_store, mock, id) = created_then_closed(cx).await;
    let host = Host::new();
    let actions = instance(cx, &host, true);
    let created = JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: id.clone(),
        turn: None,
        kind: "task.created".into(),
        payload: json!({ "repo": REPO, "worktree": "/profil/orcharness/worktrees/ailleurs", "inPlace": true, "worker": null }).as_object().cloned().unwrap(),
    };
    let roots = session_roots(REPO, Some(&created)).unwrap();
    let opened = actions.update(cx, |a, cx| a.open(&id, roots, cx));
    settle(cx, &mock);
    assert_eq!(opened.await, Err(REFUSED_EN.to_string()));
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-actions-title").as_deref(), Some("Project actions"), "le panneau est monté");
    assert_eq!(label(cx, window, "project-actions-error").as_deref(), Some(REFUSED_EN));
    assert_eq!(label(cx, window, "project-actions-copy"), None, "aucune copie ouverte");
    // Le motif est composé au refus, dans la langue de l'application : en français, la même
    // ouverture le dit en français.
    with_language(Language::French, || {
        let roots = session_roots(REPO, Some(&created)).unwrap();
        actions.update(cx, |a, cx| a.open(&id, roots, cx)).detach();
        settle(cx, &mock);
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Refused(REFUSED_FR.into())));
        assert_eq!(label(cx, window, "project-actions-title").as_deref(), Some("Actions du projet"));
        assert_eq!(label(cx, window, "project-actions-error").as_deref(), Some(REFUSED_FR));
    });
    assert_eq!(host.starts(), 0);
}

// --- U53-E03 · revue RU53E-R02 ---------------------------------------------------------------

const NO_ATTEMPT_EN: &str = "No attempt recorded for this copy";
const NO_ATTEMPT_FR: &str = "Aucune tentative enregistrée pour cette copie";
const SILENT_EN: &str =
    "The session log still does not say where this copy is, so nothing started on its own. Inser reads it again when this tab is shown again.";
const SILENT_FR: &str =
    "Le journal de la session ne dit toujours pas où se trouve cette copie : rien n’est parti seul. Inser le relit quand cet onglet est de nouveau affiché.";

/// Accords donnés auparavant pour ce projet, pour ces seules actions.
fn approve_only(cx: &mut TestAppContext, host: &Host, ids: &[&str]) {
    cx.update(|cx| {
        let mut ledger = ActionLedger::open(storage(cx), PROJECT, "accord").unwrap();
        for s in host.specs().iter().filter(|s| ids.contains(&s.id.as_str())) {
            ledger.approve(s, 1).unwrap();
        }
    });
}

fn french(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            w.try_find(id).and_then(|n| n.label().map(str::to_string))
        })
    })
    .unwrap()
}

/// U53-E03 · 3. Étape prête mais muette, dans la vue. A crée la session : `lint` (approuvée)
/// attend `setup` (sans accord, retenue). B, une autre instance, approuve et lance `setup`, qui
/// réussit. Un accord dans la vue de A relit le journal : `lint` est prête, pas partie ici, et sa
/// ligne le dit, en anglais puis en français. Rien ne part seul.
#[gpui_kit::test]
async fn project_actions_panel_ready_step_satisfied_elsewhere_says_no_attempt(cx: &mut TestAppContext) {
    let (store, mock, _first) = created_then_closed(cx).await;
    let host = Host::new();
    host.0.borrow_mut().chain = true;
    approve_only(cx, &host, &["lint"]);
    let a = instance(cx, &host, true);
    let id = start(&store, &mock, cx, Placement::Worktree).await;
    assert_eq!(host.starts(), 0);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-lint"), None, "en attente de `setup`");

    let b = instance(cx, &host, false);
    let opened = b.update(cx, |b, cx| b.open_session(&id, cx));
    settle(cx, &mock);
    opened.await.unwrap();
    b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx, &mock);
    host.finish();
    settle(cx, &mock);

    click(cx, &mock, window, "project-action-approve-serve");
    assert_eq!(label(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_EN));
    assert_eq!(label(cx, window, "project-action-run-lint").as_deref(), Some("Run · Action lint"));
    assert_eq!(french(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_FR));
    assert_eq!(host.starts(), 1, "seule la préparation de B");
    assert!(a.read_with(cx, |a, _| a.steps(&id).iter().any(|s| s.spec.id == "lint" && s.no_attempt)));
}

/// U53-E03 · 3. Une création d'une ancienne connexion ne masque plus le signal : dès la
/// reconnexion, avant la fin de `setup`, la ligne de `lint` dit « aucune tentative enregistrée »,
/// en anglais puis en français ; la fin de `setup` ne la lance pas.
#[gpui_kit::test]
async fn project_actions_panel_old_connection_shows_the_signal_at_once(cx: &mut TestAppContext) {
    let (store, mock, _first) = created_then_closed(cx).await;
    let host = Host::new();
    host.0.borrow_mut().chain = true;
    approve(cx, &host);
    let _a = instance(cx, &host, true);
    let id = start(&store, &mock, cx, Placement::Worktree).await;
    assert_eq!(host.starts(), 1, "`setup` part à la création");
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-lint"), None, "création en attente");

    store.update(cx, |s, cx| s.disconnect(cx));
    settle(cx, &mock);
    let connect = store.update(cx, |s, cx| s.connect(cx));
    settle(cx, &mock);
    connect.await;
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_EN), "signal dès la reconnexion");
    assert_eq!(french(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_FR));
    host.finish();
    settle(cx, &mock);
    assert_eq!(host.starts(), 1, "la fin de `setup` ne lance pas `lint`");
    assert_eq!(label(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_EN));
}

/// U53-E03 · 5. Journal toujours muet après l'attente de la création : le panneau est monté et
/// dit pourquoi, en anglais puis en français, au lieu de rester masqué. Quand l'onglet réapparaît,
/// le journal est relu : la copie s'ouvre, et la ligne dit « aucune tentative enregistrée ». Rien
/// ne part seul.
#[gpui_kit::test]
async fn project_actions_panel_silent_journal_says_why_and_rereads_when_shown(cx: &mut TestAppContext) {
    let (store, mock, _first) = created_then_closed(cx).await;
    let host = Host::new();
    approve(cx, &host);
    let _a = instance(cx, &host, true);
    mock.set_override("harness_journal", Some(std::sync::Arc::new(|params: serde_json::Value, m: &MockHarness| {
        if params["kind"] == "task.created" {
            return Box::pin(async { Ok(json!([])) });
        }
        m.real_call("harness_journal", params)
    })));
    let id = start(&store, &mock, cx, Placement::Worktree).await;
    for _ in 0..60 {
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
    }
    settle(cx, &mock);
    assert_eq!(host.starts(), 0);
    let (window, terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-actions-title").as_deref(), Some("Project actions"), "le panneau est monté");
    assert_eq!(label(cx, window, "project-actions-error").as_deref(), Some(SILENT_EN));
    assert_eq!(french(cx, window, "project-actions-error").as_deref(), Some(SILENT_FR));
    assert_eq!(french(cx, window, "project-actions-title").as_deref(), Some("Actions du projet"));

    mock.set_override("harness_journal", None);
    terminal.update(cx, |t, cx| t.shown(cx));
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-actions-error"), None);
    assert_eq!(label(cx, window, "project-action-status-setup").as_deref(), Some(NO_ATTEMPT_EN));
    assert_eq!(french(cx, window, "project-action-status-setup").as_deref(), Some(NO_ATTEMPT_FR));
    assert_eq!(host.starts(), 0, "rien ne part seul");
}

// --- U53-E04 · revue RU53E-R03 ---------------------------------------------------------------

/// U53-E04 · 1. Une ligne qui dit « aucune tentative enregistrée » ne part jamais seule. A crée la
/// session : `lint` (approuvée) attend `setup` (sans accord, retenue). A lance `serve` d'un clic.
/// B, une autre instance, approuve et lance `setup`, qui réussit. Un accord relit le journal de A :
/// la ligne de `lint` dit « aucune tentative enregistrée », en anglais puis en français. La fin de
/// `serve` dans A ne lance pas `lint`, et la ligne le dit toujours. Un clic sur Lancer, si.
#[gpui_kit::test]
async fn project_actions_panel_no_attempt_line_never_starts_on_its_own(cx: &mut TestAppContext) {
    let (store, mock, _first) = created_then_closed(cx).await;
    let host = Host::new();
    host.0.borrow_mut().chain = true;
    approve_only(cx, &host, &["lint", "serve"]);
    let a = instance(cx, &host, true);
    let id = start(&store, &mock, cx, Placement::Worktree).await;
    assert_eq!(host.starts(), 0);
    let (window, _terminal) = window_of(cx, id.clone());
    settle(cx, &mock);
    click(cx, &mock, window, "project-action-run-serve");
    assert_eq!(host.starts(), 1, "`serve` part d'un clic");

    let b = instance(cx, &host, false);
    let opened = b.update(cx, |b, cx| b.open_session(&id, cx));
    settle(cx, &mock);
    opened.await.unwrap();
    b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx, &mock);
    host.finish();
    settle(cx, &mock);

    a.update(cx, |a, cx| a.approve(&id, "serve", cx)).unwrap();
    settle(cx, &mock);
    assert_eq!(label(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_EN));
    assert_eq!(french(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_FR));

    // Fin de `serve`, lancée dans A.
    host.finish();
    settle(cx, &mock);
    assert_eq!(host.starts(), 2, "la fin de `serve` ne lance pas `lint`");
    assert_eq!(label(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_EN));
    assert_eq!(french(cx, window, "project-action-status-lint").as_deref(), Some(NO_ATTEMPT_FR));

    click(cx, &mock, window, "project-action-run-lint");
    assert_eq!(host.starts(), 3, "à la main, elle part");
    assert_eq!(host.0.borrow().starts[2].action_id, "lint");
}
