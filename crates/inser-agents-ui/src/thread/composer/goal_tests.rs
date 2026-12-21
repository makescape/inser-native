//! US29 (I53-A02) : objectif borné défini depuis le compositeur (`harness_goal_set`, jamais
//! `/goal`), carte de l'objectif sans message posée au-dessus du compositeur, pause et reprise
//! confirmée sur l'état montré. Tout passe par le double `GoalHost` branché sur le harness
//! simulé : aucun harness réel, aucun fournisseur, aucune commande exécutée.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Focusable as _, SharedString, TestAppContext};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::goals::install_goal_host;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{GoalStatus, HarnessClient, PermissionMode, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, HarnessLink};
use serde_json::json;

use super::Composer;

const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

/// Un store connecté à un hôte qui annonce le contrat complet des objectifs, la session « a »
/// au repos en mode Auto, son journal lu (sans message `/goal`).
fn setup(cx: &mut TestAppContext, mock: &MockHarness, methods: &[&str]) -> Entity<AgentsStore> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.tasks.insert(
                "a".into(),
                serde_json::from_value(json!({ "taskId": "a", "repo": "/r", "engine": "codex", "state": "idle" })).unwrap(),
            );
            s.models.insert("codex".into(), vec![]);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.goal_protocol = Some(1);
            s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
            s.logs.entry("a".into()).or_default().loaded = true;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Composer>) {
    cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap())
}

/// Pastille Objectif allumée, l'objectif saisi, Entrée.
fn submit_goal(cx: &mut TestAppContext, store: &Entity<AgentsStore>, window: AnyWindowHandle, composer: &Entity<Composer>, objective: &str) {
    store.update(cx, |s, cx| s.arm_goal_draft("a", true, cx));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input(objective, cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Option<String> {
    let id = SharedString::from(id.to_string());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|e| e.label().map(String::from))
    })
    .unwrap()
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    let id = SharedString::from(id.to_string());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

// « contrat complet : formulaire des contrôles et limites, refus sans effet, saisie au clavier,
// refus du harness gardé, double clic sans second départ, définition sans /goal, carte de
// l'objectif sans message, pause puis reprise confirmée sur l'état montré »
#[gpui_kit::test]
fn objectif_borne_depuis_le_compositeur_puis_reprise_confirmee(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    let drafts = cx.update(DraftsStore::global);
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "Rends la CI verte");

    // Le formulaire s'ouvre ; rien n'est parti, Annuler a le focus.
    let inputs = composer.read_with(cx, |c, _| c.defining.as_ref().map(|f| f.inputs.clone())).expect("formulaire ouvert");
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert_eq!(label(cx, window, "goal-confirm-objective").as_deref(), Some("Rends la CI verte"));
    assert!(label(cx, window, "goal-confirm-cost").unwrap().contains("no spending cap"));
    assert!(label(cx, window, "goal-confirm-limits-note").unwrap().contains("requested"));
    assert!(label(cx, window, "goal-confirm-checks-scope").unwrap().contains("does not run"));
    assert_eq!(cx.read(|cx| inputs.fields(cx)).continuations, "40");
    cx.update_window(window, |_, w, _| assert_eq!(w.find("goal-cancel").focused(), Some(true))).unwrap();

    // Relances illisibles : refus montré, aucun appel.
    cx.update_window(window, |_, w, cx| {
        inputs.checks.update(cx, |s, cx| s.set_value("cargo test -p inser-agents", w, cx));
        inputs.continuations.update(cx, |s, cx| s.set_value("deux", w, cx));
        inputs.minutes.update(cx, |s, cx| s.set_value("30", w, cx));
    })
    .unwrap();
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").unwrap().starts_with("Continuations"));
    assert!(mock.calls_to("harness_goal_set").is_empty());

    // Le clavier agit dans les champs du dialogue (frappe, effacement).
    cx.update_window(window, |_, w, cx| {
        inputs.continuations.update(cx, |s, cx| s.set_value("2", w, cx));
        w.focus(&inputs.tokens.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("90000", cx);
        w.press("backspace", cx);
    })
    .unwrap();
    assert_eq!(inputs.tokens.read_with(cx, |s, _| s.value().to_string()), "9000");
    assert!(composer.read_with(cx, |c, _| c.defining.is_some()), "Entrée ou frappe dans un champ ne referment rien");

    // Refus du harness : montré dans le dialogue, brouillon et mode gardés, rien de réessayé.
    host.lock().refuse_next_set = Some("paramètres invalides : checks".into());
    click(cx, window, "goal-confirm-ok");
    assert_eq!(label(cx, window, "goal-confirm-error").as_deref(), Some("paramètres invalides : checks"));
    assert_eq!(mock.calls_to("harness_goal_set").len(), 1);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "Rends la CI verte");
    assert!(store.read_with(cx, |s, _| s.goals["a"].draft_armed));

    // Double confirmation : une seule demande part.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("goal-confirm-ok", cx);
        composer.update(cx, |c, cx| c.confirm_definition(cx));
    })
    .unwrap();
    cx.run_until_parked();
    let sets = mock.calls_to("harness_goal_set");
    assert_eq!(sets.len(), 2, "{sets:?}");
    assert_eq!(
        sets[1],
        json!({"taskId": "a", "objective": "Rends la CI verte", "checks": ["cargo test -p inser-agents"], "limits": {"continuations": 2, "seconds": 1800, "tokens": 9000}})
    );

    // Défini : dialogue fermé, aucun message `/goal`, brouillon vidé, mode Objectif éteint.
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
    assert!(mock.calls_to("harness_send").is_empty() && mock.calls_to("harness_start").is_empty());
    assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "");
    assert!(!store.read_with(cx, |s, _| s.goals["a"].draft_armed));

    // La carte de l'objectif défini par RPC se pose au-dessus du compositeur.
    let ts = store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.created_ms)).expect("objectif relu");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("composer-goal-dock").is_some());
    })
    .unwrap();
    assert_eq!(label(cx, window, &format!("goal-outcome-{ts}")).as_deref(), Some("In progress"));
    assert!(label(cx, window, &format!("goal-limit-continuations-{ts}")).unwrap().contains("0 of 2"));
    assert!(label(cx, window, &format!("goal-limit-tokens-{ts}")).unwrap().contains("of 9000"));
    let cost = label(cx, window, &format!("goal-limit-cost-{ts}")).unwrap();
    assert!(cost.contains("Unknown") && !cost.contains('$') && !cost.contains('€'), "{cost}");
    assert!(label(cx, window, &format!("goal-stop-{ts}")).is_none());

    // Pause : rien ne repart seul, le motif est dit.
    click(cx, window, "goal-Mettre en pause");
    assert_eq!(store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.status)), Some(GoalStatus::Paused));
    assert!(label(cx, window, &format!("goal-stop-{ts}")).unwrap().contains("Nothing restarts"));
    assert_eq!(host.lock().continuations("a"), 0);

    // Reprendre ouvre la confirmation sur l'état montré ; Annuler n'envoie rien.
    mock.clear_calls();
    click(cx, window, "goal-Reprendre");
    assert_eq!(label(cx, window, "goal-confirm-title").as_deref(), Some("Resume this goal?"));
    assert!(label(cx, window, "goal-confirm-stop").unwrap().contains("Nothing restarts"));
    assert!(label(cx, window, "goal-confirm-limit-continuations").unwrap().contains("0 of 2"));
    assert_eq!(label(cx, window, "goal-confirm-check-0").as_deref(), Some("cargo test -p inser-agents"));
    click(cx, window, "goal-cancel");
    assert!(label(cx, window, "goal-confirm-title").is_none());
    assert!(mock.calls().iter().all(|(m, _)| !m.starts_with("harness_goal")));

    // Accord donné : l'état est relu, puis une seule reprise part.
    click(cx, window, "goal-Reprendre");
    click(cx, window, "goal-confirm-ok");
    let order: Vec<String> = mock.calls().into_iter().map(|(m, _)| m).filter(|m| m.starts_with("harness_goal")).collect();
    assert_eq!(order.first().map(String::as_str), Some("harness_goal_get"), "{order:?}");
    assert_eq!(mock.calls_to("harness_goal_control").len(), 1);
    assert_eq!(store.read_with(cx, |s, _| s.goals["a"].goal.as_ref().map(|g| g.status)), Some(GoalStatus::Active));
    assert_eq!(host.lock().continuations("a"), 1);
    assert!(mock.calls_to("harness_send").is_empty());
}

// « hôte qui change pendant la saisie : aucun repli vers /goal ; l'ancien transport seul offert
// garde la confirmation et le message /goal d'avant »
#[gpui_kit::test]
fn ancien_transport_garde_goal_et_aucun_repli_silencieux(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| s.rpc_protocol = Some(3));
    let (window, composer) = open(cx);
    submit_goal(cx, &store, window, &composer, "Rends la CI verte");
    assert!(composer.read_with(cx, |c, _| c.defining.is_some()));
    // L'hôte cesse d'annoncer la définition pendant la saisie : refus expliqué, rien ne part.
    store.update(cx, |s, _| s.harness_methods = Some(["harness_goal_get", "harness_goal_control"].map(String::from).into()));
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").unwrap().contains("harness_goal_set"));
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())));
    assert!(host.lock().get("a").unwrap().is_none());
    click(cx, window, "goal-cancel");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
    // Ancien transport seul offert : la confirmation d'avant, puis le message `/goal`.
    submit_goal(cx, &store, window, &composer, "");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none() && c.asked.is_some()));
    assert_eq!(label(cx, window, "goal-confirm-ok").as_deref(), Some("Start goal"));
    assert!(label(cx, window, "goal-field-checks").is_none(), "aucun champ de limite attribué à l'ancien transport");
    click(cx, window, "goal-confirm-ok");
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.text.clone()).collect()).unwrap_or_default());
    assert_eq!(sent, ["/goal Rends la CI verte"]);
    assert!(mock.calls_to("harness_goal_set").is_empty());
}

fn set_files(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>, files: Vec<inser_agents::compose::drafts::DraftFile>) {
    drafts.update(cx, |d, cx| {
        let mut draft = d.draft("a");
        draft.files = files;
        d.set_draft("a", draft, cx);
    });
}

// Revue INT-64 : `harness_goal_set` ne porte que l'objectif, ses contrôles et ses limites. Une
// pièce jointe du brouillon n'est jamais omise en silence : l'envoi est bloqué avec une
// explication, avant le formulaire comme à sa confirmation ; rien ne part, rien n'est vidé.
#[gpui_kit::test]
fn objectif_structure_refuse_les_pieces_du_brouillon(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let store = setup(cx, &mock, &GOAL_METHODS);
    let drafts = cx.update(DraftsStore::global);
    let (window, composer) = open(cx);
    let file = inser_agents::compose::drafts::DraftFile { name: "journal.txt".into(), size: 1, content: "data:,x".into() };
    set_files(cx, &drafts, vec![file.clone()]);
    // Saisie puis Entrée dans deux trames : la saisie n'efface pas le refus après coup.
    store.update(cx, |s, cx| s.arm_goal_draft("a", true, cx));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Rends la CI verte", cx);
    })
    .unwrap();
    cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
    cx.run_until_parked();
    let refusal = composer.read_with(cx, |c, _| c.refusal.clone().map(|r| r.0));
    assert!(refusal.as_deref().is_some_and(|r| r.contains("attachments")), "{refusal:?}");
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()), "aucun formulaire");
    assert!(mock.calls_to("harness_goal_set").is_empty() && mock.calls_to("harness_send").is_empty());
    let draft = drafts.read_with(cx, |d, _| d.draft("a"));
    assert_eq!((draft.text.as_str(), draft.files.len()), ("Rends la CI verte", 1), "brouillon intact");

    // Sans pièce, le formulaire s'ouvre ; une pièce jointe pendant la saisie bloque la confirmation.
    set_files(cx, &drafts, vec![]);
    submit_goal(cx, &store, window, &composer, "");
    let inputs = composer.read_with(cx, |c, _| c.defining.as_ref().map(|f| f.inputs.clone())).expect("formulaire ouvert");
    cx.update_window(window, |_, w, cx| {
        inputs.checks.update(cx, |s, cx| s.set_value("cargo test -p inser-agents", w, cx));
        inputs.continuations.update(cx, |s, cx| s.set_value("2", w, cx));
        inputs.minutes.update(cx, |s, cx| s.set_value("30", w, cx));
    })
    .unwrap();
    set_files(cx, &drafts, vec![file]);
    click(cx, window, "goal-confirm-ok");
    assert!(label(cx, window, "goal-confirm-error").is_some_and(|e| e.contains("attachments")));
    assert!(mock.calls_to("harness_goal_set").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").files.len()), 1);

    // Pièce retirée : la définition part, une seule fois.
    set_files(cx, &drafts, vec![]);
    click(cx, window, "goal-confirm-ok");
    assert_eq!(mock.calls_to("harness_goal_set").len(), 1);
    assert!(composer.read_with(cx, |c, _| c.defining.is_none()));
}
