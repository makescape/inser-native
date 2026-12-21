//! U53-D01 · Un événement automatique en attente ne relance jamais une action lancée à la main
//! dans cette instance depuis cet événement, quelle qu'en soit l'issue (réussie, en échec,
//! arrêtée, en cours, non lancée). Les autres étapes, l'ordre, les portes et ce qu'ont fait les
//! autres instances ne changent pas. Hôte d'actions double : aucun processus, aucun dossier réel.

use super::*;

/// `prep` et `deps` (qui dépend de `prep`) à la création, `serve` à la main, `cleanup` à la
/// fermeture.
fn chain() -> Vec<ActionSpec> {
    vec![
        spec("prep", StepKind::Setup, StepTrigger::Create, &[], "f-prep"),
        spec("deps", StepKind::Setup, StepTrigger::Create, &["prep"], "f-deps"),
        spec("serve", StepKind::Run, StepTrigger::Manual, &[], "f-serve"),
        spec("cleanup", StepKind::Cleanup, StepTrigger::Close, &[], "f-clean"),
    ]
}

async fn store_with(copies: &[&str], cx: &mut TestAppContext) -> (FakeHost, Entity<ProjectActions>) {
    fresh_with(cx, options());
    let host = FakeHost::default();
    for copy in copies {
        host.0.borrow_mut().specs.insert(copy.to_string(), chain());
    }
    let pa = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    for (i, copy) in copies.iter().enumerate() {
        open(&pa, &format!("t{i}"), copy, cx).await;
    }
    (host, pa)
}

fn approve(pa: &Entity<ProjectActions>, task: &str, ids: &[&str], cx: &mut TestAppContext) {
    pa.update(cx, |p, cx| {
        for id in ids {
            p.approve(task, id, cx).unwrap();
        }
    });
}

/// Ce que rend l'événement quand seule `deps`, jamais approuvée, reste à faire.
fn only_deps_waits() -> Vec<(String, Result<String, Blocked>)> {
    vec![("deps".to_string(), Err(Blocked::NeedsApproval))]
}

fn created(task: &str) -> TriggerEvent {
    TriggerEvent::created(created_event_key(task))
}

fn trigger(pa: &Entity<ProjectActions>, task: &str, event: TriggerEvent, cx: &mut TestAppContext) -> Vec<(String, Result<String, Blocked>)> {
    let r = pa.update(cx, |p, cx| p.trigger(task, event, cx));
    settle(cx);
    r
}

fn run(pa: &Entity<ProjectActions>, task: &str, action: &str, cx: &mut TestAppContext) -> String {
    let r = pa.update(cx, |p, cx| p.run(task, action, cx)).unwrap();
    settle(cx);
    r
}

fn end(host: &FakeHost, run_id: &str, finish: Finish, cx: &mut TestAppContext) {
    host.finish(run_id, finish);
    settle(cx);
}

/// Déclencheurs des exécutions de `action` dans `copy`, dans l'ordre du journal.
fn triggers(pa: &Entity<ProjectActions>, task: &str, copy: &str, action: &str, cx: &mut TestAppContext) -> Vec<StepTrigger> {
    pa.read_with(cx, |p, _| p.copies[task].ledger.runs_of(copy).iter().filter(|r| r.action_id == action).map(|r| r.trigger).collect())
}

/// Le cas d'origine sur le store, avec compteur : approuvée après coup, lancée à la main, puis
/// sa fin fait avancer l'événement en attente. Un seul départ.
#[gpui_kit::test]
async fn project_actions_pending_create_skips_action_run_by_hand(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    let r = trigger(&pa, "t0", created("t0"), cx);
    assert!(r.iter().all(|(_, r)| r == &Err(Blocked::NeedsApproval)), "{r:?}");
    approve(&pa, "t0", &["prep"], cx);
    let manual = run(&pa, "t0", "prep", cx);
    end(&host, &manual, ok(), cx);
    assert_eq!(host.started_for(A, "prep"), [manual]);
    assert_eq!(triggers(&pa, "t0", A, "prep", cx), [StepTrigger::Manual]);
}

/// Deux actions dont l'une dépend de l'autre : la dépendance lancée à la main ne repart pas, et
/// sa réussite laisse partir la suivante par l'événement, comme avant, une fois.
#[gpui_kit::test]
async fn project_actions_pending_create_still_starts_the_next_step(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    // `deps` approuvée dès la création attend `prep` ; `prep` ne l'est qu'ensuite, et se lance à
    // la main.
    approve(&pa, "t0", &["deps"], cx);
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep"], cx);
    let manual = run(&pa, "t0", "prep", cx);
    end(&host, &manual, ok(), cx);
    assert_eq!(host.started_for(A, "prep").len(), 1);
    let deps = host.started_for(A, "deps");
    assert_eq!(deps.len(), 1, "la suivante part par l'événement");
    assert_eq!(triggers(&pa, "t0", A, "deps", cx), [StepTrigger::Create]);
    end(&host, &deps[0], ok(), cx);
    assert_eq!(trigger(&pa, "t0", created("t0"), cx), vec![], "événement répété : rien de neuf");
    assert_eq!(host.0.borrow().starts.len(), 2);
}

/// Exécution manuelle en échec : rien ne repart sans geste, la suivante reste bloquée par la
/// dépendance en échec ; la relance manuelle réussie laisse partir la suivante, une fois.
#[gpui_kit::test]
async fn project_actions_pending_create_after_failed_manual_run(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    // `deps` approuvée dès la création attend `prep` ; `prep` ne l'est qu'ensuite, et se lance à
    // la main.
    approve(&pa, "t0", &["deps"], cx);
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep"], cx);
    let first = run(&pa, "t0", "prep", cx);
    end(&host, &first, failed(2), cx);
    assert_eq!(host.started_for(A, "prep"), vec![first.clone()], "l'échec manuel ne relance rien");
    let r = trigger(&pa, "t0", created("t0"), cx);
    assert_eq!(r, vec![("deps".to_string(), Err(Blocked::Dependency { id: "prep".into(), reason: DepReason::Failed }))]);
    assert!(host.started_for(A, "deps").is_empty());

    let retry = run(&pa, "t0", "prep", cx);
    end(&host, &retry, ok(), cx);
    assert_eq!(host.started_for(A, "prep"), [first, retry]);
    assert_eq!(host.started_for(A, "deps").len(), 1);
    assert_eq!(triggers(&pa, "t0", A, "prep", cx), [StepTrigger::Manual, StepTrigger::Manual]);
}

/// Exécution manuelle arrêtée par l'utilisateur : elle ne repart pas.
#[gpui_kit::test]
async fn project_actions_pending_create_after_stopped_manual_run(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep"], cx);
    let manual = run(&pa, "t0", "prep", cx);
    pa.update(cx, |p, cx| p.stop("t0", &manual, cx)).unwrap();
    settle(cx);
    let last = pa.read_with(cx, |p, _| p.copies["t0"].ledger.last_run(A, "prep").map(|r| (r.run_id.clone(), r.state)));
    assert_eq!(last, Some((manual.clone(), RunState::Stopped)));
    assert_eq!(host.started_for(A, "prep"), [manual]);
}

/// Exécution manuelle en cours : ni une autre fin, ni l'événement répété, ni sa propre fin ne la
/// relancent.
#[gpui_kit::test]
async fn project_actions_pending_create_during_manual_run(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep", "serve"], cx);
    let manual = run(&pa, "t0", "prep", cx);
    let serve = run(&pa, "t0", "serve", cx);
    end(&host, &serve, ok(), cx);
    assert_eq!(trigger(&pa, "t0", created("t0"), cx), only_deps_waits());
    assert_eq!(host.started_for(A, "prep"), vec![manual.clone()]);
    end(&host, &manual, ok(), cx);
    assert_eq!(host.started_for(A, "prep"), [manual]);
}

/// Un départ manuel refusé juste avant le lancement compte comme une tentative : rien ne repart
/// sans geste, la relance reste à la main.
#[gpui_kit::test]
async fn project_actions_pending_create_after_refused_manual_start(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep", "serve"], cx);
    host.0.borrow_mut().refuse_next = Some("Programme introuvable.".into());
    run(&pa, "t0", "prep", cx);
    let serve = run(&pa, "t0", "serve", cx);
    end(&host, &serve, ok(), cx);
    assert_eq!(trigger(&pa, "t0", created("t0"), cx), only_deps_waits());
    assert!(host.started_for(A, "prep").is_empty());
    assert_eq!(pa.read_with(cx, |p, _| p.copies["t0"].ledger.last_run(A, "prep").map(|r| r.state)), Some(RunState::Refused));
}

/// Recette RC53D-A01 : approuver n'est pas lancer. Une action sans accord à la création, approuvée
/// ensuite, ne part pas quand une autre action se termine ; « Lancer » la démarre, une fois. Une
/// étape approuvée dès la création, elle, part à la fin de sa dépendance.
#[gpui_kit::test]
async fn project_actions_pending_create_never_starts_an_action_approved_later(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep", "serve"], cx);
    let serve = run(&pa, "t0", "serve", cx);
    end(&host, &serve, ok(), cx);
    assert!(host.started_for(A, "prep").is_empty(), "approuvée après coup : aucun départ seul");
    let prep = run(&pa, "t0", "prep", cx);
    end(&host, &prep, ok(), cx);
    assert_eq!(triggers(&pa, "t0", A, "prep", cx), [StepTrigger::Manual]);

    let (host, pa) = store_with(&[A], cx).await;
    approve(&pa, "t0", &["prep", "deps"], cx);
    trigger(&pa, "t0", created("t0"), cx);
    let prep = host.started_for(A, "prep");
    assert_eq!(prep.len(), 1);
    end(&host, &prep[0], ok(), cx);
    assert_eq!(host.started_for(A, "deps").len(), 1, "approuvée dès la création : part après sa dépendance");
}

/// SC-053 · Deux sessions créées en même temps, l'action approuvée après coup : lancée à la main
/// dans l'une, par l'événement répété dans l'autre. Exactement deux préparations, une par copie,
/// même après les fins et d'autres répétitions.
#[gpui_kit::test]
async fn project_actions_pending_create_two_sessions_exactly_two_preparations(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A, B], cx).await;
    trigger(&pa, "t0", created("t0"), cx);
    approve(&pa, "t0", &["prep"], cx);
    let manual = run(&pa, "t0", "prep", cx);
    let r = trigger(&pa, "t1", created("t1"), cx);
    assert!(matches!(r.as_slice(), [(id, Ok(_)), ..] if id == "prep"), "{r:?}");
    let event = host.started_for(B, "prep")[0].clone();
    end(&host, &manual, ok(), cx);
    end(&host, &event, ok(), cx);
    for task in ["t0", "t1", "t0"] {
        trigger(&pa, task, created(task), cx);
    }
    assert_eq!(host.started_for(A, "prep"), [manual]);
    assert_eq!(host.started_for(B, "prep"), [event]);
    assert_eq!(host.0.borrow().starts.len(), 2, "exactement deux préparations");
    assert_eq!(triggers(&pa, "t0", A, "prep", cx), [StepTrigger::Manual]);
    assert_eq!(triggers(&pa, "t1", B, "prep", cx), [StepTrigger::Create]);
}

/// Revue RU53D-R01 : B lance à la main un nettoyage avant la fermeture demandée dans A, dont le
/// journal connu est plus ancien. La fermeture de A lance quand même ses nettoyages, tous : ce
/// geste a été fait ailleurs et avant l'événement.
#[gpui_kit::test]
async fn project_actions_pending_close_ignores_a_cleanup_run_elsewhere_before_it(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    approve(&pa, "t0", &["cleanup"], cx);
    let other = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    open(&other, "t0", A, cx).await;
    let elsewhere = run(&other, "t0", "cleanup", cx);
    end(&host, &elsewhere, ok(), cx);
    let r = trigger(&pa, "t0", TriggerEvent::closed(close_event_key("t0")), cx);
    assert!(matches!(r.as_slice(), [(id, Ok(_))] if id == "cleanup"), "{r:?}");
    assert_eq!(host.started_for(A, "cleanup").len(), 2);
}

/// Une exécution antérieure à l'événement, dans une autre session de la même copie, ne le
/// satisfait pas : une copie qui reprend le chemin d'une ancienne copie prépare encore à sa
/// création, comme avant. U53-E02 : l'exécution antérieure vient désormais d'une autre session
/// (`ancienne`) ; un départ manuel dans cette session, lui, satisfait sa création (test suivant).
#[gpui_kit::test]
async fn project_actions_pending_create_ignores_runs_before_the_event(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    open(&pa, "ancienne", A, cx).await;
    approve(&pa, "t0", &["prep"], cx);
    let before = run(&pa, "ancienne", "prep", cx);
    end(&host, &before, ok(), cx);
    let r = trigger(&pa, "t0", created("t0"), cx);
    assert!(matches!(r.as_slice(), [(id, Ok(_)), ..] if id == "prep"), "{r:?}");
    assert_eq!(host.started_for(A, "prep").len(), 2);
    assert_eq!(triggers(&pa, "t0", A, "prep", cx), [StepTrigger::Manual, StepTrigger::Create]);
}

/// U53-E02 · Un départ manuel dans cette session, même avant l'arrivée de l'événement de
/// création, le satisfait : la création qui arrive ensuite ne relance pas l'action, quelle
/// qu'ait été son issue. Le journal le garde sous la clé de l'événement.
#[gpui_kit::test]
async fn project_actions_pending_create_manual_run_before_the_event_satisfies_it(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    approve(&pa, "t0", &["prep"], cx);
    let before = run(&pa, "t0", "prep", cx);
    end(&host, &before, failed(1), cx);
    let r = trigger(&pa, "t0", created("t0"), cx);
    assert_eq!(r, only_deps_waits());
    assert_eq!(host.started_for(A, "prep"), [before]);
    let handled = pa.read_with(cx, |p, _| p.copies["t0"].ledger.file().handled.clone());
    assert!(handled.contains(&handled_key(A, "prep", &created("t0"))), "{handled:?}");
}

/// Même règle pour l'événement de fermeture : un nettoyage approuvé après coup puis lancé à la
/// main ne repart pas à sa fin.
#[gpui_kit::test]
async fn project_actions_pending_close_skips_cleanup_run_by_hand(cx: &mut TestAppContext) {
    let (host, pa) = store_with(&[A], cx).await;
    let r = trigger(&pa, "t0", TriggerEvent::closed(close_event_key("t0")), cx);
    assert_eq!(r, vec![("cleanup".to_string(), Err(Blocked::NeedsApproval))]);
    approve(&pa, "t0", &["cleanup"], cx);
    let manual = run(&pa, "t0", "cleanup", cx);
    end(&host, &manual, ok(), cx);
    assert_eq!(host.started_for(A, "cleanup"), [manual]);
}
