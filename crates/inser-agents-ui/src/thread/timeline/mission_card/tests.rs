//! Raccord 2 de DEV-INS-8 (AC-5.3, AC-5.5, AC-5.8) : la révision de mission proposée dans le fil
//! du coordinateur. Le fil réel (`Timeline`) lit la mission une fois par lien, montre la carte,
//! puis approuve ou refuse par `Missions::decide` ; une vue périmée n'envoie rien ; un refus du
//! harness s'affiche tel quel. Harness simulé instantané et doubles sans coût, aucun service réel.
//!
//! Fixture de recette (coordinateur) : `revision_proposee_dans_le_fil_puis_decision_unique_fr_en`
//! (fenêtre 760×1400, forme listée) et `premiere_revision_du_kernel_dans_le_fil` (forme Kernel).

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::mission::kernel::KernelDouble;
use inser_agents::harness::mock::mission::operator::MissionDouble;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{Block, Entry, HarnessClient, Role, TaskView, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::missions::operator::{MISSION_DECIDE, MISSION_STATE, stale_view_text};
use inser_agents::review::missions::{AlertRoute, Missions};
use inser_agents::store::{HarnessLink, TaskLog};
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

use super::super::Timeline;
use super::*;

const COORD: &str = "desk-1795942800000-c0ffee";
/// Un travailleur du coordinateur (`{coordinateur}-w{n}`).
const WORKER: &str = "desk-1795942800000-c0ffee-w1";
const REFUSAL: &str = "stale decision: reject does not target the current revision or attempt";

fn task(id: &str) -> TaskView {
    serde_json::from_value(json!({ "taskId": id, "repo": "C:/Projets/inser", "engine": "codex", "state": "idle" })).unwrap()
}

/// Store prêt (lien établi, époque 1), fil chargé ; `announce` : l'inventaire cite les méthodes.
fn setup(cx: &mut TestAppContext, announce: bool, install: impl FnOnce(&MockHarness)) -> (Entity<AgentsStore>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    install(&mock);
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.epoch = 1;
            s.rpc_protocol = Some(4);
            let mut methods: HashSet<String> = HashSet::from(["harness_journal".to_string()]);
            if announce {
                methods.extend([MISSION_STATE.to_string(), MISSION_DECIDE.to_string()]);
            }
            s.harness_methods = Some(methods);
            // Le coordinateur a déjà parlé : sans message, le fil montre son état vide.
            let said = Entry { v: 1, seq: 1, ts_ms: 1, turn: Some(1), role: Role::User, message: None, content: vec![Block::text("Planifie l'export.")], origin: None };
            for id in [COORD, WORKER] {
                s.tasks.insert(id.into(), task(id));
                s.logs.insert(id.into(), TaskLog { entries: vec![said.clone()], delta: None, loaded: true });
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    (store, mock)
}

fn tall() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(760.), px(1400.)) })),
        ..Default::default()
    }
}

fn thread(cx: &mut TestAppContext, id: &'static str) -> AnyWindowHandle {
    let (window, _) = cx.update(|cx| gpui_kit::open_window(tall(), cx, |w, cx| cx.new(|cx| Timeline::new(id, w, cx))).unwrap());
    cx.run_until_parked();
    window
}

fn label(window: AnyWindowHandle, cx: &mut TestAppContext, id: impl Into<ElementId> + Clone) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id.clone()).and_then(|n| n.label().map(str::to_string))
    })
    .unwrap()
}

fn french(window: AnyWindowHandle, cx: &mut TestAppContext, id: impl Into<ElementId> + Clone) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            w.try_find(id.clone()).and_then(|n| n.label().map(str::to_string))
        })
    })
    .unwrap()
}

fn click(window: AnyWindowHandle, cx: &mut TestAppContext, id: impl Into<ElementId>) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Le tableau de `id` tel que `Missions` le tient.
fn cx_board(id: &'static str) -> impl Fn(&mut App) -> inser_agents::review::missions::MissionBoard {
    move |cx| Missions::global(cx).read(cx).board(id).cloned().unwrap_or_default()
}

fn decisions(mock: &MockHarness) -> Vec<Value> {
    mock.calls_to(MISSION_DECIDE)
}

/// La mission pilotée du double : révision 1 en cours, consigne révisée proposée (révision 2).
fn proposed() -> MissionDouble {
    let double = MissionDouble::new(COORD);
    double.propose_prompt("schema", "Ajoute le champ d'export, sans migration.");
    double
}

/// « AC-5.3 : la révision proposée apparaît dans le fil du coordinateur, avec ses nœuds, ses
/// différences, ses réglages et ce qu'elle invalide ; Approuver part une seule fois » (EN puis FR)
#[gpui_kit::test]
fn revision_proposee_dans_le_fil_puis_decision_unique_fr_en(cx: &mut TestAppContext) {
    let double = proposed();
    let (_, mock) = setup(cx, true, |m| double.install(m));
    let window = thread(cx, COORD);

    assert_eq!(mock.calls_to(MISSION_STATE), [json!({ "taskId": COORD })], "le fil lit sa mission une fois");
    assert_eq!(label(window, cx, "mission-card").as_deref(), Some("Proposed mission revision 2"));
    assert_eq!(label(window, cx, "mission-card-title").as_deref(), Some("Proposed mission revision 2"));
    assert_eq!(label(window, cx, "mission-card-state").as_deref(), Some("Current revision 1 · Running"));
    assert_eq!(
        label(window, cx, ("mission-card-node", 1usize)).as_deref(),
        Some("Route d'export · after schema · 2 attempts max")
    );
    assert_eq!(label(window, cx, ("mission-card-prompt", 0usize)).as_deref(), Some("Ajoute le champ d'export, sans migration."));
    assert_eq!(label(window, cx, ("mission-card-change", 0usize)).as_deref(), Some("Changed: Schéma des données (instructions)"));
    assert_eq!(
        label(window, cx, ("mission-card-setting", 0usize)).as_deref(),
        Some("deadline : 2026-12-20T18:00:00Z → 2026-12-21T18:00:00Z")
    );
    assert_eq!(
        label(window, cx, "mission-card-invalidates").as_deref(),
        Some("Approving invalidates: Schéma des données, Route d'export, Tests de l'export")
    );
    assert_eq!(label(window, cx, ("mission-card-action", 0usize)).as_deref(), Some("Approve"));
    assert_eq!(label(window, cx, ("mission-card-action", 1usize)).as_deref(), Some("Reject"));

    assert_eq!(french(window, cx, "mission-card-title").as_deref(), Some("Révision de mission proposée 2"));
    assert_eq!(french(window, cx, "mission-card-state").as_deref(), Some("Révision en cours 1 · En cours"));
    assert_eq!(french(window, cx, ("mission-card-node", 1usize)).as_deref(), Some("Route d'export · après schema · 2 tentatives max"));
    assert_eq!(french(window, cx, ("mission-card-change", 0usize)).as_deref(), Some("Modifié : Schéma des données (consigne)"));
    assert_eq!(
        french(window, cx, "mission-card-invalidates").as_deref(),
        Some("L’approbation invalide : Schéma des données, Route d'export, Tests de l'export")
    );
    assert_eq!(french(window, cx, ("mission-card-action", 0usize)).as_deref(), Some("Approuver"));
    assert_eq!(french(window, cx, ("mission-card-action", 1usize)).as_deref(), Some("Refuser"));

    // Deux clics sur la même vue : une seule décision, sur la révision proposée.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(("mission-card-action", 0usize), cx);
        w.click(("mission-card-action", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let sent = decisions(&mock);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0]["taskId"].clone(), sent[0]["decision"]["revision"].clone(), sent[0]["decision"]["action"].clone()),
        (json!(COORD), json!(2), json!("approve"))
    );
    assert_eq!(double.with(|d| d.applied.clone()), ["approve"]);
    // Relue après la réponse : plus de proposition, la carte quitte le fil.
    assert!(label(window, cx, "mission-card").is_none());
    let board = cx.update(|cx| Missions::global(cx).read(cx).board(COORD).cloned()).unwrap();
    assert_eq!(board.snapshot.map(|s| s.revision), Some(json!(2)));
}

/// « AC-5.5 : une vue périmée n'envoie rien, la mission est relue, puis la décision part sur la
/// vue à jour » (EN puis FR)
#[gpui_kit::test]
fn vue_perimee_refusee_sans_envoi_puis_relue(cx: &mut TestAppContext) {
    let double = proposed();
    let (_, mock) = setup(cx, true, |m| double.install(m));
    let window = thread(cx, COORD);
    assert_eq!(label(window, cx, ("mission-card-action", 0usize)).as_deref(), Some("Approve"));

    // La vue que montre la carte, et une carte gardée à part (une autre fenêtre pas encore
    // redessinée) : son bouton appelle `MissionCard::decide` avec cette vue.
    let board = || cx_board(COORD);
    let old = cx.update(|cx| ShownView::of(board()(cx).snapshot.as_ref().unwrap()));
    let (_, card) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|cx| MissionCard::new(COORD.into(), cx))).unwrap());
    // Le harness avance (une question arrive) et un autre écran relit la mission.
    double.ask("tests", "q1");
    let read = cx.update(|cx| Missions::global(cx).update(cx, |m, cx| m.read_board(COORD, AlertRoute::Foreground, cx)));
    cx.run_until_parked();
    drop(read);
    assert_ne!(cx.update(|cx| ShownView::of(board()(cx).snapshot.as_ref().unwrap())), old);
    card.update(cx, |c, cx| c.decide(PermittedAction::named("approve"), old.clone(), cx));
    cx.run_until_parked();
    assert!(decisions(&mock).is_empty(), "rien n'est envoyé sur une vue périmée");
    assert_eq!(label(window, cx, "mission-card-notice").as_deref(), Some(stale_view_text()));
    // La même vue périmée, en français : la notice est dite dans la langue de l'écran.
    with_language(Language::French, || card.update(cx, |c, cx| c.decide(PermittedAction::named("approve"), old.clone(), cx)));
    cx.run_until_parked();
    assert!(decisions(&mock).is_empty());
    assert_eq!(
        french(window, cx, "mission-card-notice").as_deref(),
        Some("Cette vue n’est plus à jour : rien n’a été envoyé. La mission est relue.")
    );

    // Redessinée, la vue est à jour : la décision part, une fois.
    click(window, cx, ("mission-card-action", 0usize));
    assert_eq!(decisions(&mock).len(), 1);
    assert_eq!(double.with(|d| d.applied.clone()), ["approve"]);
}

/// « AC-5.8 : le refus du harness est affiché tel quel, rien n'est annoncé réussi » (EN puis FR)
#[gpui_kit::test]
fn refus_du_harness_affiche_tel_quel(cx: &mut TestAppContext) {
    let double = proposed();
    let (_, mock) = setup(cx, true, |m| double.install(m));
    mock.set_override(MISSION_DECIDE, Some(Arc::new(|_, _| Box::pin(futures::future::ready(Err(REFUSAL.to_string()))))));
    let window = thread(cx, COORD);
    click(window, cx, ("mission-card-action", 1usize));
    assert_eq!(decisions(&mock).len(), 1);
    assert_eq!(decisions(&mock)[0]["decision"]["action"], "reject");
    assert_eq!(label(window, cx, "mission-card-refusal"), Some(format!("The harness refused: {REFUSAL}")));
    assert_eq!(french(window, cx, "mission-card-refusal"), Some(format!("Le harness a refusé : {REFUSAL}")));
    assert!(double.with(|d| d.applied.is_empty() && d.proposal.is_some()));
    assert_eq!(label(window, cx, "mission-card-title").as_deref(), Some("Proposed mission revision 2"), "la proposition reste");
}

/// Forme du Kernel 0.6.1 : la première révision (rien d'approuvé) liste ses nœuds comme ajoutés,
/// avec leur critère de fin ; approuver envoie la décision à quatre clés.
#[gpui_kit::test]
fn premiere_revision_du_kernel_dans_le_fil(cx: &mut TestAppContext) {
    let double = KernelDouble::new(COORD);
    let rev = double.with(|d| {
        d.executor = true;
        d.propose(KernelDouble::tasks("Ajoute le champ d'export."), 86400)
    });
    let (_, mock) = setup(cx, true, |m| double.install(m));
    let window = thread(cx, COORD);
    let short: String = rev.chars().take(12).collect();
    assert_eq!(label(window, cx, "mission-card-title"), Some(format!("Proposed mission revision {short}")));
    assert_eq!(label(window, cx, "mission-card-state"), Some(format!("Current revision {short} · Awaiting approval")));
    assert_eq!(label(window, cx, ("mission-card-change", 0usize)).as_deref(), Some("Added: Schéma des données"));
    assert_eq!(label(window, cx, ("mission-card-done", 0usize)).as_deref(), Some("Done when: Le schéma compile."));
    assert_eq!(
        label(window, cx, ("mission-card-node", 0usize)).as_deref(),
        Some("Schéma des données · paths src/schema.rs · 2 attempts max")
    );
    assert_eq!(french(window, cx, ("mission-card-done", 0usize)).as_deref(), Some("Fini quand : Le schéma compile."));
    click(window, cx, ("mission-card-action", 0usize));
    let sent = decisions(&mock);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["decision"].as_object().unwrap().keys().collect::<Vec<_>>(), ["operator", "idempotencyKey", "revision", "action"]);
    assert_eq!(double.with(|d| d.view["state"].clone()), "running");
    assert!(label(window, cx, "mission-card").is_none());
}

/// « AC-5.2 : sans les méthodes annoncées, aucun appel et pas de carte ; un travailleur ne lit
/// pas de mission ; une seule lecture par lien »
#[gpui_kit::test]
fn lecture_une_fois_par_lien_sans_capacite_ni_travailleur(cx: &mut TestAppContext) {
    let double = proposed();
    let (store, mock) = setup(cx, false, |m| double.install(m));
    let window = thread(cx, COORD);
    assert!(label(window, cx, "mission-card").is_none());
    assert!(mock.calls_to(MISSION_STATE).is_empty(), "méthodes non annoncées : aucun appel");

    // Un travailleur rattaché au coordinateur n'est pas un coordinateur : pas de lecture.
    store.update(cx, |s, cx| {
        s.harness_methods.get_or_insert_default().extend([MISSION_STATE.to_string(), MISSION_DECIDE.to_string()]);
        s.epoch = 2;
        cx.notify();
    });
    assert!(!cx.update(|cx| ensure_read(WORKER, cx)));
    // Le coordinateur : une lecture à cette époque, pas deux.
    cx.run_until_parked();
    assert!(!cx.update(|cx| ensure_read(COORD, cx)), "déjà lu à cette époque");
    assert_eq!(mock.calls_to(MISSION_STATE), [json!({ "taskId": COORD })]);
    assert_eq!(label(window, cx, "mission-card-title").as_deref(), Some("Proposed mission revision 2"));
    // Une reconnexion (autre époque) relit une fois.
    store.update(cx, |s, cx| {
        s.epoch = 3;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(mock.calls_to(MISSION_STATE).len(), 2);
}

#[test]
fn la_carte_suit_le_plan_et_precede_les_changements() {
    let changes = Item::Changes { done: true, turning: false, asking: false };
    let mut items = vec![Item::Header, changes.clone(), Item::Footer];
    let snapshot = inser_agents::review::missions::operator::decode_snapshot(json!({
        "cursor": 1, "revision": 1, "state": "running",
        "proposal": { "revision": 2, "nodes": [], "actions": ["approve", "reject"] }
    }))
    .unwrap()
    .unwrap();
    let view = MissionCardView { snapshot, enabled: true, acting: false, refusal: None, notice: None };
    with_mission(&mut items, Some(view.clone()));
    assert_eq!(items[1], Item::Mission(Box::new(view)));
    assert_eq!(items[2], changes);
    let before = items.clone();
    with_mission(&mut items, None);
    assert_eq!(items, before);
}

fn settings(window: AnyWindowHandle, cx: &mut TestAppContext, language: Language) -> Vec<String> {
    (0usize..)
        .map_while(|i| match language {
            Language::French => french(window, cx, ("mission-card-setting", i)),
            _ => label(window, cx, ("mission-card-setting", i)),
        })
        .collect()
}

/// Recette I28-A04 : les réglages du Kernel se lisent (montant, nombres groupés, durée, liste,
/// oui/non, vide « — »), en anglais et en français, sans JSON brut.
#[gpui_kit::test]
fn reglages_du_kernel_lisibles_fr_en(cx: &mut TestAppContext) {
    let double = KernelDouble::new(COORD);
    double.with(|d| {
        d.executor = true;
        d.propose(KernelDouble::tasks("Ajoute le champ d'export."), 86400)
    });
    let (_, _mock) = setup(cx, true, |m| double.install(m));
    let window = thread(cx, COORD);
    let english = settings(window, cx, Language::English);
    for line in [
        "Budget: — → $5 · 400,000 tokens · 40 turns",
        "Deadline: — → 1 day",
        "Final checks: — → unit",
        "Note: — → —",
        "Unattended: — → no",
    ] {
        assert!(english.iter().any(|l| l == line), "{line} absent de {english:?}");
    }
    assert!(english.iter().all(|l| !l.contains('{') && !l.contains('[')), "{english:?}");
    let french = settings(window, cx, Language::French);
    for line in [
        "Budget : — → 5 $ · 400\u{202f}000 jetons · 40 tours",
        "Échéance : — → 1 jour",
        "Vérifications finales : — → unit",
        "Note : — → —",
        "Sans surveillance : — → non",
    ] {
        assert!(french.iter().any(|l| l == line), "{line} absent de {french:?}");
    }
}

#[test]
fn reglages_formates_et_repli_brut() {
    let line = |name: &str, before: Option<Value>, after: Option<Value>| setting_line(name, before.as_ref(), after.as_ref());
    with_language(Language::English, || {
        assert_eq!(line("deadlineSecs", Some(json!(86400)), Some(json!(172800))), "Deadline: 1 day → 2 days");
        assert_eq!(line("deadlineSecs", None, Some(json!(7200))), "Deadline: — → 2 hours");
        assert_eq!(line("deadlineSecs", None, Some(json!(90))), "Deadline: — → 90 seconds");
        assert_eq!(line("budget", None, Some(json!({"costUsd": 2.5, "tokens": 1234567}))), "Budget: — → $2.50 · 1,234,567 tokens");
        assert_eq!(line("limits", None, Some(json!({"maxNodes": 8}))), "Limits: — → 8 nodes max");
        assert_eq!(line("unattended", Some(json!(false)), Some(json!(true))), "Unattended: no → yes");
        assert_eq!(line("finalChecks", Some(json!(["unit", "lint"])), Some(json!([]))), "Final checks: unit, lint → —");
        assert_eq!(line("note", None, Some(json!("Sans migration."))), "Note: — → Sans migration.");
        // Repli brut : clé inconnue ou valeur d'un type inattendu.
        assert_eq!(line("maxWorkers", Some(json!(3)), None), "maxWorkers : 3 → none");
        assert_eq!(line("budget", None, Some(json!("illimité"))), "Budget: — → illimité");
        assert_eq!(line("budget", None, Some(json!({"gpu": 2}))), "Budget: — → gpu: 2");
    });
    with_language(Language::French, || {
        assert_eq!(line("deadlineSecs", Some(json!(3600)), Some(json!(1800))), "Échéance : 1 heure → 30 minutes");
        assert_eq!(line("budget", None, Some(json!({"costUsd": 2.5, "turns": 1}))), "Budget : — → 2,50 $ · 1 tour");
        assert_eq!(line("limits", None, Some(json!({"maxNodes": 1}))), "Limites : — → 1 nœud max");
        assert_eq!(line("unattended", None, Some(json!(true))), "Sans surveillance : — → oui");
        assert_eq!(line("maxWorkers", None, Some(json!(3))), "maxWorkers : aucune → 3");
    });
}
