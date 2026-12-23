//! U53-E01 · Les actions de projet sur la forme réelle des `task.created` des Kernel 0.6.1 et
//! 0.6.8 (relevé RC53C-A01, six sessions, chemins personnels remplacés) : `"worker": null` dans
//! chaque session ordinaire, `worktree` égal au dossier du projet et `inPlace: true` pour une
//! session sur place. Harness simulé accordé à cette forme, hôte d'actions double (aucun
//! processus, aucun dossier réel), stockage en mémoire.

use inser_core::i18n::{Language, with_language};
use serde_json::Value;

use super::*;

const TASK: &str = "desk-1797588387271-53c3f6";
const COPY: &str = "/profil/orcharness/worktrees/desk-1797588387271-53c3f6";
const FOLDER: &str = "/profil/dossier";
const NOTES: &str = "C:/Dossiers/notes";

fn created_event(task: &str, payload: Value) -> JournalEvent {
    JournalEvent { seq: 1, ts_ms: 0, task_id: task.into(), turn: None, kind: "task.created".into(), payload: payload.as_object().cloned().unwrap_or_default() }
}

/// Session ordinaire en worktree, telle que les deux Kernel l'écrivent.
fn real_worktree() -> Value {
    json!({ "repo": REPO, "branch": "main", "worktree": COPY, "inPlace": false, "worker": null })
}

/// Session sur place : `worktree` est le dossier du projet, sans `branch`.
fn real_in_place(folder: &str) -> Value {
    json!({ "repo": folder, "worktree": folder, "inPlace": true, "worker": null })
}

/// E1 · `"worker": null` vaut absent : la copie est créée pour la session. Un objet reste un
/// travailleur ; toute autre valeur est un journal incertain : rien. Même règle dans une charge
/// coupée au-delà de 4 Kio ; coupée avant la clé, elle est incertaine (U53-E02).
#[test]
fn project_actions_worker_null_is_an_ordinary_session() {
    let ordinary = created_event(TASK, real_worktree());
    assert_eq!(created_roots(TASK, REPO, Some(&ordinary)), Ok(SessionRoots { project: REPO.into(), copy: COPY.into(), worktree: true }));
    assert!(created_copy(TASK, REPO, Some(&ordinary), false), "copie créée pour la session");
    assert!(!created_copy(TASK, REPO, Some(&ordinary), true), "jamais pour un chat latéral");

    let with = |worker: Value| {
        let mut payload = real_worktree();
        payload["worker"] = worker;
        created_event(TASK, payload)
    };
    let worker = with(json!({ "coordinator": "desk-a", "title": "Export", "plan": "p1", "node": "n1" }));
    assert_eq!(created_roots(TASK, REPO, Some(&worker)), Err("A worker’s copy belongs to its coordinator.".to_string()));
    assert!(!created_copy(TASK, REPO, Some(&worker), false));
    for odd in [json!(true), json!(false), json!("desk-a"), json!([]), json!(0)] {
        let event = with(odd.clone());
        assert_eq!(created_roots(TASK, REPO, Some(&event)), Err(uncertain_worker()), "{odd}");
        assert!(!created_copy(TASK, REPO, Some(&event), false), "{odd}");
    }

    let cut = |tail: &str| created_event(TASK, json!({ "truncated": format!(r#"{{"repo":"{REPO}","worktree":"{COPY}","inPlace":false,{tail}"#) }));
    assert!(created_roots(TASK, REPO, Some(&cut(r#""rules":[],"worker":null,"python":{"ver"#))).is_ok(), "coupée, worker null");
    assert!(created_roots(TASK, REPO, Some(&cut(r#""worker":{"coordinator":"desk-a","pl"#))).is_err(), "coupée, travailleur");
    assert_eq!(created_roots(TASK, REPO, Some(&cut(r#""worker":"desk-a","py"#))), Err(uncertain_worker()), "coupée, autre valeur");
    // Le texte d'une valeur qui cite `"worker":{…}` n'est pas la clé : U53-E02, la clé manque,
    // la charge est incertaine (avant : lue « sans travailleur »).
    assert_eq!(created_roots(TASK, REPO, Some(&cut(r#""consigne":"lis \"worker\":{\"x\"} puis"#))), Err(uncertain_worker()));

    assert_eq!(uncertain_worker(), "The session log does not say whether this session is a worker. Nothing starts on its own.");
    with_language(Language::French, || {
        assert_eq!(uncertain_worker(), "Le journal ne dit pas si cette session est un travailleur. Rien ne part seul.");
    });
}

/// E1 de bout en bout sur la forme réelle : le double écrit `"worker": null`. Seules les actions
/// « à la création » approuvées dont l'empreinte n'a pas changé partent, une fois, dans la copie
/// créée. Ni une reconnexion, ni la réouverture, ni une autre instance ne relancent rien.
#[gpui_kit::test]
async fn project_actions_real_shape_starts_only_unchanged_approvals_once(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    // `setup` approuvée pour une version précédente, `lint` approuvée telle quelle, `serve` (manuelle) aussi.
    cx.update(|cx| {
        let defs = definitions();
        let mut ledger = ActionLedger::open(storage(cx), PROJECT, "accord").unwrap();
        ledger.approve(&ActionSpec { fingerprint: "f-setup-ancienne".into(), ..defs[0].clone() }, 1).unwrap();
        ledger.approve(&defs[1], 1).unwrap();
        ledger.approve(&defs[2], 1).unwrap();
    });
    let id = session(&store, cx, REPO, Placement::Worktree).await;

    let journaled = mock(cx).real_call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": id })).await.unwrap();
    let payload = &journaled[0]["payload"];
    assert!(payload.get("worker").is_some_and(Value::is_null), "forme réelle : {payload}");
    assert_eq!((payload["inPlace"].as_bool(), payload["branch"].as_str()), (Some(false), Some("main")));

    let starts = host.starts();
    assert_eq!(starts.iter().map(|s| s.action_id.as_str()).collect::<Vec<_>>(), ["lint"], "seule l'approuvée inchangée part");
    assert!(starts[0].copy.ends_with(&id) && starts[0].copy != REPO, "dans la copie créée : {}", starts[0].copy);
    let run = last(&actions, &id, "lint", cx).expect("départ journalisé");
    assert_eq!((run.trigger, run.event), (StepTrigger::Create, created_event_key(&id)));
    let setup = actions.read_with(cx, |a, _| a.steps(&id).into_iter().find(|s| s.spec.id == "setup")).unwrap();
    assert_eq!((setup.approval, setup.last), (ApprovalState::Changed, None), "empreinte changée : rien ne part");
    assert_eq!(last(&actions, &id, "serve", cx), None, "manuelle : rien ne part");

    // Reconnexion et relecture, réouverture par une autre instance : rien de neuf.
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    let t = act(&store, cx, |s, cx| s.load_transcript(&id, true, cx));
    wait(t, cx).await;
    let reopened = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = reopened.update(cx, |a, cx| a.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    assert_eq!(host.starts().len(), 1, "aucun nouveau départ : {:?}", host.starts());
}

/// Après la mise à jour, une session existante jamais préparée (créée avant, sans déclencheur)
/// est rouverte sur la forme réelle : rien ne part, même approuvée. La ligne le dit.
#[gpui_kit::test]
async fn project_actions_existing_unprepared_session_starts_nothing_after_update(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let old = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(cx.update(|cx| ProjectActions::try_global(cx)).is_none());
    let host = Host::default();
    approve(cx, &["setup", "lint", "serve"]);
    let actions = install_actions(cx, &host);
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    let t = actions.update(cx, |a, cx| a.open_session(&old, cx));
    wait(t, cx).await.unwrap();
    assert!(host.starts().is_empty(), "{:?}", host.starts());
    let flagged: Vec<String> = actions.read_with(cx, |a, _| a.steps(&old).into_iter().filter(|s| s.no_attempt).map(|s| s.spec.id).collect());
    assert_eq!(flagged, ["setup", "lint"], "aucune tentative enregistrée, rien de lancé");
}

/// E2 · Session sur place (forme réelle) : sa racine est le dossier du projet, ses actions
/// manuelles sont disponibles, aucune action « à la création » ni « à la fermeture » ne part,
/// et elle ne dit jamais « aucune tentative enregistrée ».
#[gpui_kit::test]
async fn project_actions_in_place_session_has_the_project_folder_as_root(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);
    approve(cx, &["setup", "lint", "serve"]);
    // Un dossier sans dépôt, comme au relevé réel : le store aligne le placement sur le dossier.
    let id = session(&store, cx, NOTES, Placement::Folder).await;
    assert_eq!((host.loads(), host.starts().len()), (0, 0), "la création sur place ne lit ni ne lance rien");
    let journaled = mock(cx).real_call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": id })).await.unwrap();
    let payload = &journaled[0]["payload"];
    assert_eq!((payload["worktree"].as_str(), payload["inPlace"].as_bool()), (Some(NOTES), Some(true)), "forme réelle : {payload}");
    assert!(payload.get("worker").is_some_and(Value::is_null) && payload.get("branch").is_none(), "{payload}");

    let t = actions.update(cx, |a, cx| a.open_session(&id, cx));
    assert_eq!(wait(t, cx).await, Ok(()));
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Ready));
    assert_eq!(actions.read_with(cx, |a, _| (a.copies[&id].copy.clone(), a.copies[&id].worktree)), (PROJECT.to_string(), false));
    let steps = actions.read_with(cx, |a, _| a.steps(&id));
    assert!(steps.iter().all(|s| !s.no_attempt && s.approval == ApprovalState::Approved && s.gate.is_ok()), "{steps:?}");

    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    let created = actions.update(cx, |a, cx| a.trigger(&id, TriggerEvent::created(created_event_key(&id)), cx));
    let closed = actions.update(cx, |a, cx| a.trigger(&id, TriggerEvent::closed(close_event_key(&id)), cx));
    assert!(created.is_empty() && closed.is_empty(), "{created:?} {closed:?}");
    let t = actions.update(cx, |a, cx| a.prepare_release(&id, cx));
    let _ = wait(t, cx).await;
    assert!(host.starts().is_empty(), "rien d'automatique sur place : {:?}", host.starts());
    assert!(actions.read_with(cx, |a, _| a.steps(&id).iter().all(|s| !s.no_attempt)));

    // À la main : une fois, dans le dossier du projet.
    assert!(actions.update(cx, |a, cx| a.run(&id, "serve", cx)).is_ok());
    settle(cx);
    let starts = host.starts();
    assert_eq!(starts.iter().map(|s| (s.action_id.as_str(), s.copy.as_str())).collect::<Vec<_>>(), [("serve", PROJECT)]);
}

/// E2 · Refus lisibles : annoncée sur place mais `worktree` ailleurs, ou `inPlace` absent avec un
/// `worktree` qui est le dossier du projet. Rien n'est ouvert ; le motif est porté par l'état
/// du panneau ([`PanelState::Refused`]), que la vue montre.
#[gpui_kit::test]
async fn project_actions_in_place_contradiction_is_refused_with_its_reason(cx: &mut TestAppContext) {
    fresh_with(cx, options());
    let host = Host::default();
    let actions = install_actions(cx, &host);

    let mut elsewhere = real_in_place(REPO);
    elsewhere["worktree"] = json!(COPY);
    let roots = session_roots(REPO, Some(&created_event("t1", elsewhere))).unwrap();
    let t = actions.update(cx, |a, cx| a.open("t1", roots, cx));
    assert_eq!(wait(t, cx).await, Err(in_place_elsewhere()));
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get("t1").cloned()), Some(PanelState::Refused(in_place_elsewhere())));
    assert!(actions.read_with(cx, |a, _| !a.copies.contains_key("t1")));

    for payload in [json!({ "repo": REPO, "worktree": REPO, "worker": null }), json!({ "repo": REPO, "worktree": REPO, "inPlace": false, "worker": null })] {
        let roots = session_roots(REPO, Some(&created_event("t2", payload))).unwrap();
        let t = actions.update(cx, |a, cx| a.open("t2", roots, cx));
        assert_eq!(wait(t, cx).await, Err(worktree_is_project()));
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get("t2").cloned()), Some(PanelState::Refused(worktree_is_project())));
    }
    // Racines toujours incertaines (ni worktree ni `inPlace`) : refus discret, comme avant.
    assert!(session_roots(REPO, Some(&created_event("t3", json!({ "repo": REPO, "worker": null })))).is_err());
    assert!(host.starts().is_empty());

    assert_eq!(in_place_elsewhere(), "This session works in place, but its log names another folder. Project actions stay unavailable.");
    assert_eq!(worktree_is_project(), "This session’s worktree resolves to the main project folder. Project actions stay unavailable.");
    with_language(Language::French, || {
        assert_eq!(in_place_elsewhere(), "Cette session travaille sur place, mais son journal nomme un autre dossier. Les actions du projet restent indisponibles.");
        assert_eq!(worktree_is_project(), "Le worktree de cette session renvoie au dossier principal du projet. Les actions du projet restent indisponibles.");
    });
}

/// E2 · Racines d'une session sur place lues sur la forme réelle et sur l'ancienne (sans
/// `worktree`).
#[test]
fn project_actions_in_place_roots_on_the_real_shape() {
    for event in [created_event(TASK, real_in_place(FOLDER)), created_event(TASK, json!({ "repo": FOLDER, "inPlace": true }))] {
        assert_eq!(session_roots(FOLDER, Some(&event)), Ok(SessionRoots { project: FOLDER.into(), copy: FOLDER.into(), worktree: false }));
        assert!(created_roots(TASK, FOLDER, Some(&event)).is_err(), "aucune copie créée");
        assert!(!created_copy(TASK, FOLDER, Some(&event), false));
    }
}

/// E3 · Deux fenêtres : B ouvre la copie pendant qu'une action lancée par A tourne et la note
/// « retrouvée ». A, propriétaire vivant, enregistre quand même sa fin ; B ne peut pas l'écrire à
/// sa place.
#[gpui_kit::test]
async fn project_actions_end_is_recorded_after_another_window_opened_the_copy(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    host.0.borrow_mut().alive = true;
    approve(cx, &["serve"]);
    let a = install_actions(cx, &host);
    let t = a.update(cx, |a, cx| a.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    let run = a.update(cx, |a, cx| a.run(&id, "serve", cx)).unwrap();
    settle(cx);

    let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = b.update(cx, |b, cx| b.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    let on_disk = |cx: &mut TestAppContext| {
        cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "lecteur").unwrap().file().runs.iter().find(|r| r.run_id == run).cloned().unwrap())
    };
    assert_eq!(on_disk(cx).state, RunState::Found, "B l'a notée retrouvée");

    let tx = host.0.borrow().senders.last().cloned().unwrap();
    tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(0), 20_000, "fin\n".into(), false))).unwrap();
    settle(cx);
    let done = on_disk(cx);
    assert_eq!((done.state, done.code, done.duration_ms), (RunState::Succeeded, Some(0), Some(20_000)), "{done:?}");
    assert_eq!(last(&a, &id, "serve", cx).map(|r| r.state), Some(RunState::Succeeded));
}

/// E3 · Sur le journal : B note « retrouvée » l'exécution vivante de A, et « à vérifier » celle
/// dont le départ n'est pas encore confirmé. A, propriétaire, écrit chaque fin une fois ; B,
/// jamais. La reprise d'une exécution dont l'instance propriétaire est morte ne change pas : une
/// nouvelle instance la retrouve ou la marque à vérifier, sans pouvoir y écrire une fin.
#[test]
fn project_actions_owner_writes_its_end_whatever_another_window_noted() {
    let storage = Storage::memory();
    let defs = definitions();
    let mut a = ActionLedger::open(storage.clone(), PROJECT, "fenetre-a").unwrap();
    for s in &defs {
        a.approve(s, 1).unwrap();
    }
    let serve = a.begin(COPY, &defs[2], &defs, &TriggerEvent::manual("m1"), 1).unwrap();
    assert!(a.mark_running(&serve.run_id, Some(4242), Some(77)).unwrap());
    let setup = a.begin(COPY, &defs[0], &defs, &TriggerEvent::manual("m2"), 1).unwrap();

    let mut b = ActionLedger::open(storage.clone(), PROJECT, "fenetre-b").unwrap();
    assert_eq!(b.reconcile(&|_, _| ProbeState::Alive).unwrap(), 2);
    let state = |l: &ActionLedger, id: &str| l.file().runs.iter().find(|r| r.run_id == id).map(|r| (r.state, r.note.is_some())).unwrap();
    assert_eq!(state(&b, &serve.run_id), (RunState::Found, false));
    assert_eq!(state(&b, &setup.run_id), (RunState::ToVerify, true));
    let ok = || Finish::from_end(EndKind::Exited, Some(0), 20_000, "fin\n".into(), false);
    assert!(!b.finish(&serve.run_id, ok(), 3).unwrap(), "B n'écrit pas la fin d'une exécution de A");

    assert!(a.finish(&serve.run_id, ok(), 4).unwrap(), "A écrit sa fin malgré « retrouvée »");
    assert!(a.finish(&setup.run_id, Finish::from_end(EndKind::Exited, Some(2), 10, "erreur\n".into(), false), 5).unwrap(), "et malgré « à vérifier »");
    assert!(!a.finish(&serve.run_id, ok(), 6).unwrap(), "une seule fin");
    b.reload().unwrap();
    assert_eq!(state(&b, &serve.run_id), (RunState::Succeeded, false));
    assert_eq!(state(&b, &setup.run_id), (RunState::Failed, false), "la note de B ne reste pas sur une fin connue");

    // Propriétaire mort : une nouvelle instance la retrouve, puis la marque à vérifier quand le
    // processus a disparu ; aucune autre n'y écrit de fin. Tranchée par l'utilisateur, une fin
    // tardive ne la réécrit pas.
    let late = a.begin(COPY, &defs[2], &defs, &TriggerEvent::manual("m3"), 7).unwrap();
    assert!(a.mark_running(&late.run_id, Some(5151), Some(88)).unwrap());
    drop(a);
    let mut c = ActionLedger::open(storage.clone(), PROJECT, "apres-redemarrage").unwrap();
    c.reconcile(&|_, _| ProbeState::Alive).unwrap();
    assert_eq!(state(&c, &late.run_id).0, RunState::Found);
    let mut d = ActionLedger::open(storage.clone(), PROJECT, "encore-apres").unwrap();
    d.reconcile(&|_, _| ProbeState::Gone).unwrap();
    assert_eq!(state(&d, &late.run_id).0, RunState::ToVerify);
    assert!(!c.finish(&late.run_id, ok(), 8).unwrap() && !d.finish(&late.run_id, ok(), 8).unwrap());
    assert!(d.acknowledge(&late.run_id, 9).unwrap());
    let mut a_again = ActionLedger::open(storage, PROJECT, "fenetre-a").unwrap();
    assert!(!a_again.finish(&late.run_id, ok(), 10).unwrap(), "vérifiée par l'utilisateur : rien n'est réécrit");
    assert_eq!(state(&a_again, &late.run_id).0, RunState::Abandoned);
}

// --- U53-E02 · revue RU53E-R01 ---------------------------------------------------------------

/// `setup` puis `lint` (qui en dépend) à la création, `serve` à la main, `clean` à la fermeture.
fn chain() -> Vec<ActionSpec> {
    vec![
        spec("setup", StepKind::Setup, StepTrigger::Create),
        ActionSpec { depends_on: vec!["setup".into()], ..spec("lint", StepKind::Test, StepTrigger::Create) },
        spec("serve", StepKind::Run, StepTrigger::Manual),
        spec("clean", StepKind::Cleanup, StepTrigger::Close),
    ]
}

fn approve_chain(cx: &mut TestAppContext, ids: &[&str]) {
    cx.update(|cx| {
        let mut ledger = ActionLedger::open(storage(cx), PROJECT, "accord").unwrap();
        for s in chain().iter().filter(|s| ids.contains(&s.id.as_str())) {
            ledger.approve(s, 1).unwrap();
        }
    });
}

fn started(host: &Host, action: &str) -> usize {
    host.starts().iter().filter(|s| s.action_id == action).count()
}

/// Fin réussie de la dernière exécution lancée de `action`.
fn end(host: &Host, action: &str, cx: &mut TestAppContext) {
    let at = host.starts().iter().rposition(|s| s.action_id == action).expect("exécution lancée");
    let tx = host.0.borrow().senders[at].clone();
    tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(0), 10, "ok\n".into(), false))).unwrap();
    settle(cx);
}

fn step(actions: &Entity<ProjectActions>, id: &str, action: &str, cx: &mut TestAppContext) -> StepView {
    actions.read_with(cx, |a, _| a.steps(id).into_iter().find(|s| s.spec.id == action)).expect("étape connue")
}

/// U53-E02 · 1. Deux instances sur le même stockage. A crée la session sans accord pour `setup` :
/// sa création reste en attente. B approuve et lance `setup` à la main, qui réussit. Quand une
/// autre exécution de A se termine et fait avancer sa création, `setup` ne repart pas : le geste
/// de B a satisfait la création de cette session, pour toutes les instances.
#[gpui_kit::test]
async fn project_actions_manual_run_elsewhere_satisfies_this_creation(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let a = install_actions(cx, &host);
    approve(cx, &["serve"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(host.starts().is_empty(), "rien d'approuvé à la création : {:?}", host.starts());
    a.update(cx, |a, cx| a.run(&id, "serve", cx)).unwrap();
    settle(cx);

    let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = b.update(cx, |b, cx| b.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx);
    end(&host, "setup", cx);
    end(&host, "serve", cx);
    assert_eq!(started(&host, "setup"), 1, "une seule préparation, celle de B : {:?}", host.starts());
    let triggers: Vec<StepTrigger> = a.read_with(cx, |a, _| {
        let c = &a.copies[&id];
        c.ledger.runs_of(&c.copy).iter().filter(|r| r.action_id == "setup").map(|r| r.trigger).collect()
    });
    assert_eq!(triggers, [StepTrigger::Manual]);
    // La création signalée de nouveau, dans A comme dans B : rien de neuf pour `setup`.
    let generation = generation(&store, cx);
    for instance in [&a, &b] {
        let t = instance.update(cx, |p, cx| p.session_created(&id, generation, cx));
        let CreatedOutcome::Triggered(results) = wait(t, cx).await else { panic!("création relue") };
        assert!(results.iter().all(|(action, _)| action != "setup"), "{results:?}");
    }
    assert_eq!(started(&host, "setup"), 1);
}

/// U53-E02 · 1. Le départ manuel précède l'arrivée de l'événement de création dans A (A relit
/// encore le journal, par exemple) : B a lancé `setup` à la main, réussi. La création qui arrive
/// ensuite dans A ne la relance pas.
#[gpui_kit::test]
async fn project_actions_manual_run_before_the_creation_signal_satisfies_it(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(cx.update(|cx| ProjectActions::try_global(cx)).is_none(), "aucun déclencheur encore passé");
    let host = Host::default();
    approve(cx, &["setup"]);
    let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = b.update(cx, |b, cx| b.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx);
    end(&host, "setup", cx);

    let a = install_actions(cx, &host);
    let generation = generation(&store, cx);
    let t = a.update(cx, |a, cx| a.session_created(&id, generation, cx));
    let CreatedOutcome::Triggered(results) = wait(t, cx).await else { panic!("création reçue") };
    assert!(results.iter().all(|(action, _)| action != "setup"), "{results:?}");
    assert_eq!(started(&host, "setup"), 1, "{:?}", host.starts());
}

/// U53-E02 · 2. Une création en attente appartient à la connexion qui l'a reçue. Après une
/// reconnexion, la fin de sa première étape ne lance pas la suivante. L'écran le montre : la
/// suivante dit « aucune tentative enregistrée » et reste à lancer à la main.
#[gpui_kit::test]
async fn project_actions_creation_of_an_old_connection_is_dropped(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let actions = install_actions(cx, &host);
    approve_chain(cx, &["setup", "lint"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!((started(&host, "setup"), started(&host, "lint")), (1, 0));
    assert!(!step(&actions, &id, "lint", cx).no_attempt, "création en attente : pas encore de signal");

    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    end(&host, "setup", cx);
    assert_eq!(started(&host, "lint"), 0, "l'étape suivante d'une création d'une autre connexion ne part pas");
    let lint = step(&actions, &id, "lint", cx);
    assert!(lint.no_attempt && lint.last.is_none() && lint.gate.is_ok(), "{lint:?}");
    let setup = step(&actions, &id, "setup", cx);
    assert_eq!((setup.last.map(|r| r.state), setup.no_attempt), (Some(RunState::Succeeded), false));

    assert!(actions.update(cx, |a, cx| a.run(&id, "lint", cx)).is_ok());
    settle(cx);
    assert_eq!(started(&host, "lint"), 1, "à la main, elle part");
}

/// U53-E02 · 3. Deux sessions sur place dans le même dossier : même racine, même propriétaire.
/// B a son panneau ouvert, dans cette instance et dans une autre, pendant qu'une exécution de A
/// tourne. Fermer B (archiver, quitter) n'arrête rien ; fermer A arrête la sienne.
#[gpui_kit::test]
async fn project_actions_closing_an_in_place_session_stops_only_its_own_runs(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().alive = true;
    approve(cx, &["serve"]);
    let first = session(&store, cx, NOTES, Placement::Folder).await;
    let second = session(&store, cx, NOTES, Placement::Folder).await;
    let x = install_actions(cx, &host);
    let t = x.update(cx, |x, cx| x.open_session(&first, cx));
    wait(t, cx).await.unwrap();
    let run = x.update(cx, |x, cx| x.run(&first, "serve", cx)).unwrap();
    settle(cx);
    // B ouvre son panneau pendant l'exécution de A, ici et dans une autre instance.
    let y = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    for instance in [&x, &y] {
        let t = instance.update(cx, |p, cx| p.open_session(&second, cx));
        wait(t, cx).await.unwrap();
    }
    assert_eq!(x.read_with(cx, |x, _| (x.copies[&first].copy.clone(), x.copies[&second].copy.clone())), (PROJECT.to_string(), PROJECT.to_string()));

    for instance in [&x, &y] {
        let t = instance.update(cx, |p, cx| p.close(&second, 1_000, cx));
        let readiness = wait(t, cx).await.expect("session ouverte");
        assert!(host.0.borrow().stops.is_empty(), "rien d'arrêté depuis B : {:?} {readiness:?}", host.0.borrow().stops);
    }
    assert_eq!(last(&x, &first, "serve", cx).map(|r| r.state), Some(RunState::Running), "A continue");

    let t = x.update(cx, |x, cx| x.close(&first, 1_000, cx));
    wait(t, cx).await.expect("session ouverte");
    assert_eq!(host.0.borrow().stops, std::slice::from_ref(&run), "seule l'exécution de A, depuis A");
    assert_eq!(last(&x, &first, "serve", cx).map(|r| (r.run_id, r.state)), Some((run, RunState::Stopped)));
}

/// Le `task.created` de `task` manque aux `hidden` premières lectures (Kernel 0.6.8 : écrit
/// après la réponse de `harness_start`). Rend le compte des lectures de cet événement.
fn late_created(m: &crate::harness::mock::MockHarness, task: &str, hidden: usize) -> Arc<std::sync::atomic::AtomicUsize> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let reads = Arc::new(AtomicUsize::new(0));
    let (count, task) = (reads.clone(), task.to_string());
    m.set_override("harness_journal", Some(Arc::new(move |params: Value, m: &crate::harness::mock::MockHarness| {
        let mine = params["kind"] == "task.created" && params["taskId"] == task.as_str();
        if mine && count.fetch_add(1, Ordering::SeqCst) < hidden {
            return Box::pin(async { Ok(json!([])) });
        }
        m.real_call("harness_journal", params)
    })));
    reads
}

/// U53-E02 · 4. Le journal n'a pas encore la création quand la réponse arrive : quelques
/// relectures espacées, sur la même connexion, puis départ unique.
#[gpui_kit::test]
async fn project_actions_creation_waits_briefly_for_its_journal(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let reads = late_created(&mock(cx), &id, 2);
    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Triggered(_)));
    assert_eq!(reads.load(Ordering::SeqCst), 3, "deux lectures vides, puis la création");
    assert_eq!(host.starts().iter().map(|s| s.action_id.as_str()).collect::<Vec<_>>(), ["setup"]);
    assert!(CREATED_RETRY_MS.iter().sum::<u64>() <= 5_000, "5 s au plus au total");
}

/// U53-E02 · 4. Le journal ne répond pas dans le délai : rien ne part, les lectures sont
/// bornées. Le signal existant le montre : panneau en erreur tant que le journal ne dit rien,
/// puis « aucune tentative enregistrée » quand la création y apparaît.
#[gpui_kit::test]
async fn project_actions_creation_without_journal_starts_nothing_and_says_so(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let m = mock(cx);
    let reads = late_created(&m, &id, usize::MAX);
    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert_eq!(reads.load(Ordering::SeqCst), 1 + CREATED_RETRY_MS.len(), "lectures bornées");
    assert!(host.starts().is_empty());

    // U53-E03 : le motif se lit (état montré), pas une erreur masquée ; l'ouverture du panneau
    // ne le change pas tant que le journal ne dit rien.
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Silent), "le panneau dit pourquoi");
    let t = actions.update(cx, |a, cx| a.open_session(&id, cx));
    assert!(wait(t, cx).await.is_err());
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Silent), "le panneau dit pourquoi");
    m.set_override("harness_journal", None);
    // L'onglet réapparaît : seul un panneau muet relit le journal.
    assert!(actions.update(cx, |a, cx| a.reread_silent(&id, cx)));
    settle(cx);
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Ready));
    assert!(!actions.update(cx, |a, cx| a.reread_silent(&id, cx)), "prêt : rien à relire");
    assert!(step(&actions, &id, "setup", cx).no_attempt, "aucune tentative enregistrée");
    assert!(host.starts().is_empty());
}

/// U53-E02 · 4. L'attente s'arrête dès que la session est archivée ou que la connexion change :
/// plus de lecture, rien ne part.
#[gpui_kit::test]
async fn project_actions_creation_wait_stops_when_the_session_closes(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let store = fresh_with(cx, options());
    let archived = session(&store, cx, REPO, Placement::Worktree).await;
    let moved = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let m = mock(cx);

    let reads = late_created(&m, &archived, usize::MAX);
    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&archived, generation, cx));
    cx.run_until_parked();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert!(act(&store, cx, |s, cx| s.archive_session(&archived, cx)));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert_eq!(reads.load(Ordering::SeqCst), 1, "aucune relecture après l'archivage");

    let reads = late_created(&m, &moved, usize::MAX);
    let t = actions.update(cx, |a, cx| a.session_created(&moved, generation, cx));
    cx.run_until_parked();
    act(&store, cx, |s, cx| s.disconnect(cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert_eq!(reads.load(Ordering::SeqCst), 1, "aucune relecture sur une autre connexion");
    assert!(host.starts().is_empty(), "{:?}", host.starts());
}

/// U53-E02 · 5. Charge coupée avant la clé `worker` : on ne sait pas si c'est un travailleur,
/// rien ne part seul et la copie ne dit pas « aucune tentative ».
#[test]
fn project_actions_cut_before_worker_is_uncertain() {
    let cut = |text: String| created_event(TASK, json!({ "truncated": text }));
    // Ordre d'insertion : `worktree` lu, `worker` coupé.
    let inserted = cut(format!(r#"{{"repo":"{REPO}","worktree":"{COPY}","inPlace":false,"mcpServers":[{{"name":"docs","command":"/opt/do"#));
    // Ordre réel du Kernel (clés triées par serde_json) : `worker` et `worktree` viennent en
    // dernier, coupés ensemble.
    let sorted = cut(r#"{"account":"default","base":"abc","branch":"main","inPlace":false,"instance":"claude","mcpServers":[{"name":"docs","command":"/opt/do"#.to_string());
    for event in [inserted, sorted] {
        assert_eq!(created_roots(TASK, REPO, Some(&event)), Err(uncertain_worker()), "{:?}", event.payload);
        assert!(!created_copy(TASK, REPO, Some(&event), false));
    }
}

/// U53-E02 · 6. Le double écrit `forkedFrom` et jamais `branch` pour un fork, comme le Kernel
/// (`task.rs`, branche seulement hors travailleur et hors fork). La source garde la sienne.
#[gpui_kit::test]
async fn project_actions_fork_created_has_no_branch(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let m = mock(cx);
    let fork = "desk-fork-u53e02";
    m.real_call("harness_fork_task", json!({ "taskId": id, "checkpoint": "base", "forkId": fork })).await.unwrap();
    let created = |task: &str| m.real_call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": task }));
    let forked = created(fork).await.unwrap();
    let payload = &forked[0]["payload"];
    assert!(payload.get("branch").is_none(), "{payload}");
    assert_eq!(payload["forkedFrom"]["task"].as_str(), Some(id.as_str()), "{payload}");
    assert!(payload.get("worker").is_some_and(Value::is_null), "{payload}");
    let source = created(&id).await.unwrap();
    assert_eq!(source[0]["payload"]["branch"].as_str(), Some("main"));
}

/// U53-E02 · 6. Fermeture d'une session sur place avec un vrai nettoyage « à la fermeture »
/// approuvé : rien ne part. Témoin : le même nettoyage part à la fermeture d'une session en
/// worktree du même projet.
#[gpui_kit::test]
async fn project_actions_in_place_close_starts_no_approved_cleanup(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    approve_chain(cx, &["clean"]);
    let actions = install_actions(cx, &host);

    let witness = session(&store, cx, REPO, Placement::Worktree).await;
    let t = actions.update(cx, |a, cx| a.prepare_release(&witness, cx));
    let readiness = wait(t, cx).await.expect("actions connues");
    let cleans: Vec<String> = host.starts().iter().filter(|s| s.action_id == "clean").map(|s| s.copy.clone()).collect();
    assert_eq!(cleans.len(), 1, "témoin : le nettoyage approuvé part en worktree");
    assert!(cleans[0].ends_with(&witness), "{cleans:?}");
    assert!(readiness.keep_folder, "{readiness:?}");

    let in_place = session(&store, cx, NOTES, Placement::Folder).await;
    let t = actions.update(cx, |a, cx| a.open_session(&in_place, cx));
    wait(t, cx).await.unwrap();
    assert_eq!(step(&actions, &in_place, "clean", cx).approval, ApprovalState::Approved);
    let t = actions.update(cx, |a, cx| a.prepare_release(&in_place, cx));
    let readiness = wait(t, cx).await.expect("actions connues");
    let t = actions.update(cx, |a, cx| a.close(&in_place, 1_000, cx));
    wait(t, cx).await.expect("session ouverte");
    assert_eq!(started(&host, "clean"), 1, "rien sur place : {:?}", host.starts());
    assert!(step(&actions, &in_place, "clean", cx).last.is_none());
    assert!(readiness.active.is_empty() && readiness.cleanup_incomplete.is_empty(), "{readiness:?}");
}

// --- U53-E03 · revue RU53E-R02 ---------------------------------------------------------------

/// Reprise d'une session fermée : son prochain message la rouvre (`harness_resume`).
async fn resume(store: &Entity<AgentsStore>, id: &str, cx: &mut TestAppContext) {
    let sent = act(store, cx, |s, cx| s.send(id, "On reprend.".into(), None, None, cx));
    assert!(wait(sent, cx).await, "session reprise");
    assert_ne!(read(store, cx, |s| s.tasks[id].state), crate::harness::TaskState::Closed);
}

async fn close_task(store: &Entity<AgentsStore>, id: &str, cx: &mut TestAppContext) {
    let t = act(store, cx, |s, cx| s.close(id, cx));
    wait(t, cx).await;
    assert_eq!(read(store, cx, |s| s.tasks[id].state), crate::harness::TaskState::Closed);
}

/// U53-E03 · 1. « Fermer la session » pendant `setup` invalide pour de bon la création en attente :
/// la réussite de `setup` ne lance pas `lint`, que la reprise de la session vienne après cette fin
/// ou avant. La ligne le dit et `lint` reste lançable à la main.
#[gpui_kit::test]
async fn project_actions_closing_the_task_drops_its_creation_for_good(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let actions = install_actions(cx, &host);
    approve_chain(cx, &["setup", "lint"]);

    // Fermée, `setup` réussit, puis reprise.
    let first = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!((started(&host, "setup"), started(&host, "lint")), (1, 0));
    close_task(&store, &first, cx).await;
    end(&host, "setup", cx);
    resume(&store, &first, cx).await;
    settle(cx);
    assert_eq!(started(&host, "lint"), 0, "fermée pendant `setup` : `lint` ne part pas");

    // Fermée, reprise, puis `setup` réussit.
    let second = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!((started(&host, "setup"), started(&host, "lint")), (2, 0));
    close_task(&store, &second, cx).await;
    resume(&store, &second, cx).await;
    end(&host, "setup", cx);
    assert_eq!(started(&host, "lint"), 0, "même après la reprise, `lint` ne part pas seule");

    for id in [&first, &second] {
        let lint = step(&actions, id, "lint", cx);
        assert!(lint.no_attempt && lint.last.is_none() && lint.gate.is_ok(), "{lint:?}");
    }
    assert!(actions.update(cx, |a, cx| a.run(&second, "lint", cx)).is_ok());
    settle(cx);
    assert_eq!(started(&host, "lint"), 1, "à la main, elle part");
}

/// U53-E03 · 1. Archivée pendant la dernière lecture du journal : la création n'ouvre rien et ne
/// lance rien (contrôle juste avant le déclencheur).
#[gpui_kit::test]
async fn project_actions_archived_during_the_last_journal_read_starts_nothing(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let m = mock(cx);
    let (release, held) = futures::channel::oneshot::channel::<()>();
    let held = std::sync::Mutex::new(Some(held));
    let task = id.clone();
    m.set_override("harness_journal", Some(Arc::new(move |params: Value, m: &crate::harness::mock::MockHarness| {
        let mine = params["kind"] == "task.created" && params["taskId"] == task.as_str();
        let held = if mine { held.lock().unwrap().take() } else { None };
        let real = m.real_call("harness_journal", params);
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            real.await
        })
    })));
    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    cx.run_until_parked();
    assert!(act(&store, cx, |s, cx| s.archive_session(&id, cx)));
    release.send(()).unwrap();
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    assert!(host.starts().is_empty(), "{:?}", host.starts());
}

/// U53-E03 · 2. Accords figés à l'arrivée de la création. `lint` (sans dépendance, après `setup`
/// dans l'ordre) n'a pas d'accord à l'arrivée ; une autre instance l'approuve pendant le départ de
/// `setup`. Elle ne part ni dans ce même passage ni à la fin de `setup` : approuver n'est pas
/// lancer. Témoin : approuvée avant l'arrivée par l'autre instance, alors que la copie était
/// déjà ouverte ici, elle part.
#[gpui_kit::test]
async fn project_actions_approvals_are_frozen_when_the_creation_arrives(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    approve(cx, &["setup"]);
    host.0.borrow_mut().on_start = Some(Rc::new(|launch: &LaunchRequest, cx: &App| {
        if launch.action_id == "setup" {
            let mut other = ActionLedger::open(storage(cx), PROJECT, "autre-instance").unwrap();
            other.approve(&definitions()[1], 2).unwrap();
        }
    }));
    let actions = install_actions(cx, &host);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let starts = |host: &Host| host.starts().iter().map(|s| s.action_id.clone()).collect::<Vec<_>>();
    assert_eq!(starts(&host), ["setup"], "approuvée après l'arrivée : `lint` ne part pas");
    end(&host, "setup", cx);
    assert_eq!(starts(&host), ["setup"], "ni à la fin de `setup`");
    assert_eq!(step(&actions, &id, "lint", cx).approval, ApprovalState::Approved);

    // Témoin : copie ouverte ici avant l'accord donné ailleurs, création arrivée ensuite.
    host.0.borrow_mut().on_start = None;
    cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "autre-instance").unwrap().revoke("lint").unwrap());
    let later = session(&store, cx, REPO, Placement::Worktree).await;
    let known = host.starts().len();
    let fresh = install_actions(cx, &host);
    let t = fresh.update(cx, |a, cx| a.open_session(&later, cx));
    wait(t, cx).await.unwrap();
    assert_eq!(step(&fresh, &later, "lint", cx).approval, ApprovalState::Missing, "copie ouverte avant l'accord");
    cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "autre-instance").unwrap().approve(&definitions()[1], 3).unwrap());
    let generation = generation(&store, cx);
    let t = fresh.update(cx, |a, cx| a.session_created(&later, generation, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Triggered(_)));
    let lint: Vec<String> = host.starts()[known..].iter().filter(|s| s.action_id == "lint").map(|s| s.copy.clone()).collect();
    assert_eq!(lint.len(), 1, "approuvée avant l'arrivée : elle part, une fois");
    assert!(lint[0].ends_with(&later), "{lint:?}");
}

/// U53-E03 · 3. Étape prête mais muette. `lint` (approuvée) attend `setup` (sans accord à la
/// création, donc retenue). Une autre instance approuve et lance `setup`, qui réussit. Dès que A
/// relit le journal (un accord), `lint` est prête sans être partie ici : la ligne dit « aucune
/// tentative enregistrée ».
#[gpui_kit::test]
async fn project_actions_ready_step_satisfied_elsewhere_says_no_attempt(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let a = install_actions(cx, &host);
    approve_chain(cx, &["lint"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(host.starts().is_empty(), "{:?}", host.starts());
    assert!(!step(&a, &id, "lint", cx).no_attempt, "en attente de `setup`");

    let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = b.update(cx, |b, cx| b.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx);
    end(&host, "setup", cx);

    a.update(cx, |a, cx| a.approve(&id, "serve", cx)).unwrap();
    let lint = step(&a, &id, "lint", cx);
    assert!(lint.gate.is_ok() && lint.last.is_none(), "{lint:?}");
    assert!(lint.no_attempt, "prête, pas partie ici : le signal s'affiche");
    assert_eq!(started(&host, "lint"), 0);
}

/// U53-E03 · 3. Une création d'une ancienne connexion ne masque plus le signal : il s'affiche dès
/// le changement de connexion, sans attendre la fin de `setup`.
#[gpui_kit::test]
async fn project_actions_old_connection_creation_is_dropped_at_once(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let actions = install_actions(cx, &host);
    approve_chain(cx, &["setup", "lint"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(!step(&actions, &id, "lint", cx).no_attempt);
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    assert!(step(&actions, &id, "lint", cx).no_attempt, "signal dès le changement de connexion");
    assert_eq!(started(&host, "lint"), 0);
}

/// U53-E03 · 4. Échéance globale de 5 s, appels compris : une lecture du journal qui ne répond
/// pas n'allonge pas l'attente. Rien ne part.
#[gpui_kit::test]
async fn project_actions_creation_wait_has_one_deadline_calls_included(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let m = mock(cx);
    let (release, held) = futures::channel::oneshot::channel::<()>();
    let held = futures::future::FutureExt::shared(async move {
        let _ = held.await;
    });
    let task = id.clone();
    m.set_override("harness_journal", Some(Arc::new(move |params: Value, m: &crate::harness::mock::MockHarness| {
        let mine = params["kind"] == "task.created" && params["taskId"] == task.as_str();
        let (held, real) = (held.clone(), m.real_call("harness_journal", params));
        Box::pin(async move {
            if mine {
                held.await;
            }
            real.await
        })
    })));
    let generation = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, generation, cx));
    let done: Rc<RefCell<Option<CreatedOutcome>>> = Rc::default();
    let out = done.clone();
    cx.foreground_executor()
        .spawn(async move {
            *out.borrow_mut() = Some(t.await);
        })
        .detach();
    for _ in 0..52 {
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
    }
    let outcome = done.borrow_mut().take();
    assert!(matches!(outcome, Some(CreatedOutcome::Skipped(_))), "fini à l'échéance : {outcome:?}");
    assert!(host.starts().is_empty());
    let _ = release.send(());
    settle(cx);
}

// --- U53-E04 · revue RU53E-R03 ---------------------------------------------------------------

/// Les départs de `action` dans la copie de la session `id`.
fn started_in(host: &Host, id: &str, action: &str) -> usize {
    host.starts().iter().filter(|s| s.action_id == action && s.copy.ends_with(id)).count()
}

/// U53-E04 · 1. Une étape dont la ligne dit « aucune tentative enregistrée » ne part plus jamais
/// seule dans cette instance. `lint` (approuvée) attend `setup` (sans accord à la création,
/// retenue). A lance `serve` à la main. Une autre instance approuve et lance `setup`, qui réussit.
/// Relu par un accord dans A, le journal montre `lint` prête : la ligne le dit, et la fin de
/// `serve` dans A ne la lance pas. Sans relecture préalable, la fin de `serve` qui découvre cette
/// réussite ne la lance pas non plus. À la main, elle part.
#[gpui_kit::test]
async fn project_actions_no_attempt_step_never_starts_on_its_own(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let a = install_actions(cx, &host);
    approve_chain(cx, &["lint", "serve"]);
    let mut ids = vec![];
    for reread in [true, false] {
        cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "accord").unwrap().revoke("setup").unwrap());
        let id = session(&store, cx, REPO, Placement::Worktree).await;
        assert_eq!(started_in(&host, &id, "setup"), 0, "`setup` sans accord à la création");
        a.update(cx, |a, cx| a.run(&id, "serve", cx)).unwrap();
        settle(cx);

        let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
        let t = b.update(cx, |b, cx| b.open_session(&id, cx));
        wait(t, cx).await.unwrap();
        b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
        b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
        settle(cx);
        end(&host, "setup", cx);

        if reread {
            a.update(cx, |a, cx| a.approve(&id, "serve", cx)).unwrap();
            assert!(step(&a, &id, "lint", cx).no_attempt, "prête, pas partie ici : le signal s'affiche");
        }
        end(&host, "serve", cx);
        assert_eq!(started_in(&host, &id, "lint"), 0, "la fin de `serve` ne lance pas `lint` (relue avant : {reread})");
        let lint = step(&a, &id, "lint", cx);
        assert!(lint.no_attempt && lint.last.is_none() && lint.gate.is_ok(), "{lint:?}");
        ids.push(id);
    }
    assert!(a.update(cx, |a, cx| a.run(&ids[1], "lint", cx)).is_ok());
    settle(cx);
    assert_eq!(started_in(&host, &ids[1], "lint"), 1, "à la main, elle part");
}

/// Revue RU53E-R04 · Ce qui est retenu l'est pour de bon. `setup` a réussi dans B, la ligne de
/// `lint` dit « aucune tentative » dans A : relancer `setup` dans A ne fait pas partir `lint`, que
/// A ait relu le journal avant ou non.
#[gpui_kit::test]
async fn project_actions_rerunning_the_dependency_here_never_starts_a_held_step(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let a = install_actions(cx, &host);
    approve_chain(cx, &["lint", "serve"]);
    for reread in [true, false] {
        cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "accord").unwrap().revoke("setup").unwrap());
        let id = session(&store, cx, REPO, Placement::Worktree).await;
        let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
        let t = b.update(cx, |b, cx| b.open_session(&id, cx));
        wait(t, cx).await.unwrap();
        b.update(cx, |b, cx| b.approve(&id, "setup", cx)).unwrap();
        b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
        settle(cx);
        end(&host, "setup", cx);
        if reread {
            a.update(cx, |a, cx| a.approve(&id, "serve", cx)).unwrap();
            assert!(step(&a, &id, "lint", cx).no_attempt);
        }
        a.update(cx, |a, cx| a.run(&id, "setup", cx)).unwrap();
        settle(cx);
        end(&host, "setup", cx);
        assert_eq!(started_in(&host, &id, "setup"), 2);
        assert_eq!(started_in(&host, &id, "lint"), 0, "relue avant : {reread}");
        assert!(step(&a, &id, "lint", cx).no_attempt, "et la ligne le dit toujours");
    }
}

/// Revue RU53E-R04 · L'accord de `lint` disparaît pendant `setup`, puis revient après sa réussite :
/// `lint` ne part pas seule et sa ligne dit « aucune tentative », jamais rien.
#[gpui_kit::test]
async fn project_actions_approval_lost_during_the_dependency_is_said_after_reapproval(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let a = install_actions(cx, &host);
    approve_chain(cx, &["setup", "lint"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(started_in(&host, &id, "setup"), 1);
    cx.update(|cx| ActionLedger::open(storage(cx), PROJECT, "ailleurs").unwrap().revoke("lint").unwrap());
    end(&host, "setup", cx);
    assert_eq!(started_in(&host, &id, "lint"), 0);
    a.update(cx, |a, cx| a.approve(&id, "lint", cx)).unwrap();
    settle(cx);
    assert_eq!(started_in(&host, &id, "lint"), 0, "approuver n'est pas lancer");
    assert!(step(&a, &id, "lint", cx).no_attempt);
    assert!(a.update(cx, |a, cx| a.run(&id, "lint", cx)).is_ok());
}

/// Revue RU53E-R05 · Un départ manuel refusé parce que B exécute déjà `setup` n'adopte pas cet état
/// dans A, qui ne verrait jamais sa fin : `setup` reste relançable ici ensuite.
#[gpui_kit::test]
async fn project_actions_refused_manual_start_adopts_nothing_while_a_creation_waits(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    host.0.borrow_mut().specs = Some(chain());
    let a = install_actions(cx, &host);
    approve_chain(cx, &["lint"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    a.update(cx, |a, cx| a.approve(&id, "setup", cx)).unwrap();
    let b = cx.new(|_| ProjectActions::new(Rc::new(host.clone())));
    let t = b.update(cx, |b, cx| b.open_session(&id, cx));
    wait(t, cx).await.unwrap();
    b.update(cx, |b, cx| b.run(&id, "setup", cx)).unwrap();
    settle(cx);
    assert!(matches!(a.update(cx, |a, cx| a.run(&id, "setup", cx)), Err(Blocked::AlreadyRunning { .. })));
    assert!(step(&a, &id, "setup", cx).last.is_none(), "rien d'adopté");
    end(&host, "setup", cx);
    assert!(a.update(cx, |a, cx| a.run(&id, "setup", cx)).is_ok(), "relançable ici");
    settle(cx);
    end(&host, "setup", cx);
    assert_eq!(started_in(&host, &id, "lint"), 0, "et l'étape retenue ne part pas seule");
}

/// U53-E04 · 2. Une création invalidée le reste, même signalée de nouveau. Connexion changée
/// pendant l'attente du journal : la même création signalée sur la nouvelle connexion ne lance
/// rien.
#[gpui_kit::test]
async fn project_actions_creation_invalidated_while_waiting_stays_invalid(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let m = mock(cx);
    approve(cx, &["setup"]);
    let waited = session(&store, cx, REPO, Placement::Worktree).await;
    let quiet = Host::default();
    let x = cx.new(|_| ProjectActions::new(Rc::new(quiet.clone())));
    late_created(&m, &waited, usize::MAX);
    let g = generation(&store, cx);
    let t = x.update(cx, |x, cx| x.session_created(&waited, g, cx));
    cx.run_until_parked();
    act(&store, cx, |s, cx| s.disconnect(cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)));
    connected(&store, cx).await;
    m.set_override("harness_journal", None);
    let t = act(&store, cx, |s, cx| s.load_transcript(&waited, true, cx));
    wait(t, cx).await;
    let g = generation(&store, cx);
    let t = x.update(cx, |x, cx| x.session_created(&waited, g, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)), "invalidée pendant l'attente");
    assert!(quiet.starts().is_empty(), "{:?}", quiet.starts());
}

/// U53-E04 · 2. Connexion changée après l'arrivée de la création (`lint` sans accord, retenue) :
/// une autre instance approuve `lint`, la même création est signalée de nouveau sur la nouvelle
/// connexion. Rien ne part, ni alors ni à la fin de `setup`.
#[gpui_kit::test]
async fn project_actions_creation_invalidated_after_arrival_stays_invalid(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    approve(cx, &["setup"]);
    let host = Host::default();
    let actions = install_actions(cx, &host);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!((started(&host, "setup"), started(&host, "lint")), (1, 0));
    act(&store, cx, |s, cx| s.disconnect(cx));
    connected(&store, cx).await;
    let t = act(&store, cx, |s, cx| s.load_transcript(&id, true, cx));
    wait(t, cx).await;
    approve(cx, &["lint"]);
    let g = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, g, cx));
    assert!(matches!(wait(t, cx).await, CreatedOutcome::Skipped(_)), "invalidée par la reconnexion");
    end(&host, "setup", cx);
    assert_eq!(started(&host, "lint"), 0, "approuvée après l'arrivée : ni signal répété ni fin de `setup` ne la lancent");
}

/// U53-E04 · 3. L'échéance de 5 s l'emporte quand la réponse du journal et le minuteur sont prêts
/// au même instant : la réponse est écartée, rien ne part, et le panneau dit pourquoi.
#[gpui_kit::test]
async fn project_actions_creation_deadline_wins_over_a_simultaneous_answer(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    let m = mock(cx);
    // La première lecture répond exactement à l'échéance : son minuteur expire avec celui de
    // l'attente.
    let executor = cx.executor();
    let first = std::sync::atomic::AtomicBool::new(true);
    let task = id.clone();
    m.set_override("harness_journal", Some(Arc::new(move |params: Value, m: &crate::harness::mock::MockHarness| {
        let mine = params["kind"] == "task.created" && params["taskId"] == task.as_str();
        let held = (mine && first.swap(false, std::sync::atomic::Ordering::SeqCst)).then(|| executor.timer(std::time::Duration::from_millis(CREATED_WAIT_MS)));
        let real = m.real_call("harness_journal", params);
        Box::pin(async move {
            if let Some(held) = held {
                held.await;
            }
            real.await
        })
    })));
    let g = generation(&store, cx);
    let t = actions.update(cx, |a, cx| a.session_created(&id, g, cx));
    let done: Rc<RefCell<Option<CreatedOutcome>>> = Rc::default();
    let out = done.clone();
    cx.foreground_executor()
        .spawn(async move {
            *out.borrow_mut() = Some(t.await);
        })
        .detach();
    cx.executor().advance_clock(std::time::Duration::from_millis(CREATED_WAIT_MS));
    cx.run_until_parked();
    let outcome = done.borrow_mut().take();
    assert!(matches!(outcome, Some(CreatedOutcome::Skipped(_))), "l'échéance l'emporte : {outcome:?}");
    assert!(host.starts().is_empty(), "{:?}", host.starts());
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&id).cloned()), Some(PanelState::Silent));
}
