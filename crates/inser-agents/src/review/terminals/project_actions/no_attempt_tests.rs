//! US53 · AC-53.2 : « aucune tentative enregistrée pour cette copie », état lu à l'ouverture,
//! sans relecture ensuite. Au clic sur Lancer de cette seule ligne, le journal est lu sur le
//! disque sans rien adopter. Harness simulé, hôte d'actions double (aucun processus, aucun
//! dossier réel), stockage en mémoire partagé par deux instances d'Inser du même profil.

use futures::channel::oneshot;
use inser_core::i18n::{Language, with_language};

use super::*;

fn no_attempt(actions: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Vec<(String, bool)> {
    actions.read_with(cx, |a, _| a.steps(id).into_iter().map(|s| (s.spec.id, s.no_attempt)).collect())
}

fn flagged(actions: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Vec<String> {
    no_attempt(actions, id, cx).into_iter().filter(|(_, f)| *f).map(|(id, _)| id).collect()
}

fn bytes(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| storage(cx).try_get(&ledger_key(PROJECT)).unwrap())
}

fn notice(actions: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Option<String> {
    actions.read_with(cx, |a, _| a.copies[id].notice.clone())
}

/// Une instance d'Inser (propriétaire distinct), hors global.
fn instance(cx: &mut TestAppContext, host: &Host) -> Entity<ProjectActions> {
    cx.new(|_| ProjectActions::new(Rc::new(host.clone())))
}

async fn open(actions: &Entity<ProjectActions>, id: &str, cx: &mut TestAppContext) -> Result<(), String> {
    let t = actions.update(cx, |a, cx| a.open_session(id, cx));
    wait(t, cx).await
}

fn click(actions: &Entity<ProjectActions>, id: &str, action: &str, seen: Option<&str>, cx: &mut TestAppContext) -> Result<String, Blocked> {
    let result = actions.update(cx, |a, cx| a.run_unrecorded(id, action, seen, cx));
    settle(cx);
    result
}

/// Termine avec succès la dernière exécution partie chez l'hôte double.
fn finish(host: &Host, cx: &mut TestAppContext) {
    let tx = host.0.borrow_mut().senders.pop().expect("une exécution en cours");
    tx.unbounded_send(HostEvent::Finished(Finish::from_end(EndKind::Exited, Some(0), 10, "ok\n".into(), false))).unwrap();
    settle(cx);
}

/// Une session en worktree créée sans store d'actions : son déclencheur n'a pas pu partir, comme
/// si Inser s'était fermé entre la réponse de démarrage et le déclencheur.
async fn closed_before_trigger(cx: &mut TestAppContext) -> (Entity<AgentsStore>, String) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(cx.update(|cx| ProjectActions::try_global(cx)).is_none());
    (store, id)
}

/// Deux instances A (globale) et B du même profil, ouvertes sur la même copie, `setup` approuvée.
async fn two_instances(cx: &mut TestAppContext) -> (String, Host, Entity<ProjectActions>, Entity<ProjectActions>) {
    let (_store, id) = closed_before_trigger(cx).await;
    let host = Host::default();
    approve(cx, &["setup", "serve"]);
    let a = install_actions(cx, &host);
    let b = instance(cx, &host);
    open(&a, &id, cx).await.unwrap();
    open(&b, &id, cx).await.unwrap();
    assert_eq!(flagged(&a, &id, cx), ["setup"]);
    assert_eq!(flagged(&b, &id, cx), ["setup"]);
    (id, host, a, b)
}

/// Fermeture entre la réponse et le déclencheur, puis réouverture : seule l'action « à la
/// création » approuvée le dit. L'ouverture n'écrit rien et lit la définition une fois. Le clic,
/// journal vide sur le disque, lance une fois par le chemin ordinaire, et le signal part.
#[gpui_kit::test]
async fn project_actions_no_attempt_after_closing_between_response_and_trigger(cx: &mut TestAppContext) {
    let (_store, id) = closed_before_trigger(cx).await;
    let host = Host::default();
    approve(cx, &["setup", "serve"]);
    let before = bytes(cx);
    let actions = install_actions(cx, &host);
    open(&actions, &id, cx).await.unwrap();
    assert_eq!(no_attempt(&actions, &id, cx), [("setup".to_string(), true), ("lint".to_string(), false), ("serve".to_string(), false)]);
    assert_eq!(host.loads(), 1, "une lecture de la définition, à l'ouverture");
    assert_eq!(bytes(cx), before, "ouverture : journal inchangé à l'octet");
    assert!(host.starts().is_empty(), "rien ne part seul");

    let run = click(&actions, &id, "setup", None, cx).unwrap();
    assert_eq!(host.starts().len(), 1);
    assert_eq!(last(&actions, &id, "setup", cx).map(|r| (r.run_id, r.trigger)), Some((run, StepTrigger::Manual)));
    assert!(flagged(&actions, &id, cx).is_empty(), "une tentative est enregistrée");
    assert_eq!(host.loads(), 1, "rien n'est relu après l'ouverture");
}

/// Exclusions : session sur place, chat latéral, travailleur, définition refusée, et la même
/// copie tant que son événement de création reste en attente dans l'instance qui l'a créée.
#[gpui_kit::test]
async fn project_actions_no_attempt_excludes_in_place_side_chat_and_pending_create(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    approve(cx, &["setup"]);
    let in_place = session(&store, cx, "C:/Dossiers/notes", Placement::Folder).await;
    let main = session(&store, cx, REPO, Placement::Worktree).await;
    let t = act(&store, cx, |s, cx| s.start_task(NewTask { side_of: Some(main.clone()), ..new_task(Placement::Worktree) }, cx));
    let side = wait(t, cx).await.expect("chat latéral démarré");
    let host = Host::default();
    let actions = install_actions(cx, &host);
    let _ = open(&actions, &in_place, cx).await;
    assert!(flagged(&actions, &in_place, cx).is_empty(), "sur place");
    open(&actions, &side, cx).await.unwrap();
    assert_eq!(actions.read_with(cx, |a, _| a.panels.get(&side).cloned()), Some(PanelState::Ready));
    assert!(flagged(&actions, &side, cx).is_empty(), "chat latéral");
    open(&actions, &main, cx).await.unwrap();
    assert_eq!(flagged(&actions, &main, cx), ["setup"], "la copie de la session principale, elle, le dit");

    // Travailleur : sa copie appartient à son coordinateur.
    let event = |payload: serde_json::Value| JournalEvent {
        seq: 1,
        ts_ms: 0,
        task_id: "desk-a".into(),
        turn: None,
        kind: "task.created".into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    };
    assert!(created_copy("desk-a", REPO, Some(&event(json!({ "worktree": "/wt/desk-a" }))), false));
    assert!(!created_copy("desk-a", REPO, Some(&event(json!({ "worktree": "/wt/desk-a" }))), true), "chat latéral");
    assert!(!created_copy("desk-a", REPO, Some(&event(json!({ "worktree": "/wt/desk-a-w1", "worker": { "coordinator": "desk-a" } }))), false));
    assert!(!created_copy("desk-a", REPO, Some(&event(json!({ "inPlace": true }))), false));
    assert!(!created_copy("desk-a", REPO, Some(&event(json!({ "worktree": REPO, "inPlace": true }))), false), "sur place, dossier nommé");
    assert!(!created_copy("desk-a", REPO, None, false));

    // Créée dans cette instance sans accord : approuvée ensuite, `lint` ne part pas seule, et sa
    // ligne le dit ici…
    let created = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.starts().iter().filter(|s| s.copy.ends_with(&created)).count(), 1, "setup est parti, lint attend son accord");
    actions.update(cx, |a, cx| a.approve(&created, "lint", cx)).unwrap();
    assert_eq!(last(&actions, &created, "lint", cx), None);
    assert_eq!(flagged(&actions, &created, cx), ["lint"], "approuver n'est pas lancer");
    // … comme dans une instance rouverte.
    let reopened = instance(cx, &host);
    open(&reopened, &created, cx).await.unwrap();
    assert_eq!(flagged(&reopened, &created, cx), ["lint"]);

    // Définition refusée : rien ne peut partir, rien n'est signalé.
    actions.update(cx, |a, _| a.copies.get_mut(&main).unwrap().definition_error = Some("refusée".into()));
    assert!(flagged(&actions, &main, cx).is_empty(), "définition refusée");
}

/// Hôte dont la première lecture attend un signal : la création reste en cours.
#[derive(Clone)]
struct Gated(Host, Rc<RefCell<Option<oneshot::Receiver<()>>>>);

impl ActionHost for Gated {
    fn load(&self, project: String, copy: String, cx: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let load = self.0.load(project, copy, cx);
        match self.1.borrow_mut().take() {
            Some(gate) => Box::pin(async move {
                let _ = gate.await;
                load.await
            }),
            None => load,
        }
    }
    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        self.0.start(launch, events, cx)
    }
    fn stop(&self, run_id: &str) -> bool {
        self.0.stop(run_id)
    }
    fn probe(&self, pid: u32, marker: i64) -> ProbeState {
        self.0.probe(pid, marker)
    }
    fn stop_found(&self, pid: u32, marker: i64) -> Result<(), String> {
        self.0.stop_found(pid, marker)
    }
}

/// Création en cours dans cette instance (le déclencheur attend la lecture de la copie) : le
/// panneau ouvert entre-temps ne dit rien ; le déclencheur part ensuite normalement.
#[gpui_kit::test]
async fn project_actions_no_attempt_waits_for_the_creation_in_progress(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let (release, gate) = oneshot::channel();
    let gated = Gated(host.clone(), Rc::new(RefCell::new(Some(gate))));
    let actions = cx.new(|_| ProjectActions::new(Rc::new(gated)));
    cx.update(|cx| ProjectActions::set_global(cx, actions.clone()));
    approve(cx, &["setup"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert!(host.starts().is_empty(), "le déclencheur attend la lecture de la copie");
    open(&actions, &id, cx).await.unwrap();
    assert_eq!(last(&actions, &id, "setup", cx), None);
    assert!(flagged(&actions, &id, cx).is_empty(), "création en cours : aucun signal");
    release.send(()).unwrap();
    settle(cx);
    assert_eq!(host.starts().len(), 1, "le déclencheur ordinaire est parti");
    assert_eq!(last(&actions, &id, "setup", cx).map(|r| r.trigger), Some(StepTrigger::Create));
    assert!(flagged(&actions, &id, cx).is_empty());
}

/// Dix-sept tentatives : l'élagage en garde dix, la ligne ne prétend jamais qu'aucune n'existe.
#[gpui_kit::test]
async fn project_actions_pruned_history_keeps_no_signal(cx: &mut TestAppContext) {
    let (_store, id) = closed_before_trigger(cx).await;
    let host = Host::default();
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    open(&actions, &id, cx).await.unwrap();
    for _ in 0..17 {
        click(&actions, &id, "setup", None, cx).unwrap();
        finish(&host, cx);
    }
    assert_eq!(host.starts().len(), 17);
    let kept = actions.read_with(cx, |a, _| a.copies[&id].ledger.file().runs.iter().filter(|r| r.action_id == "setup").count());
    assert_eq!(kept, HISTORY_PER_ACTION, "élagué");
    assert_eq!(last(&actions, &id, "setup", cx).map(|r| r.attempt), Some(17));
    assert!(flagged(&actions, &id, cx).is_empty());
    // Après réouverture aussi.
    let reopened = instance(cx, &host);
    open(&reopened, &id, cx).await.unwrap();
    assert!(flagged(&reopened, &id, cx).is_empty());
}

/// Programme introuvable : départ refusé (« non lancé »), motif visible, plus de signal ; une
/// nouvelle tentative reste possible.
#[gpui_kit::test]
async fn project_actions_refused_start_ends_the_signal_and_shows_why(cx: &mut TestAppContext) {
    let (_store, id) = closed_before_trigger(cx).await;
    let host = Host::default();
    host.0.borrow_mut().refuse = Some("Le programme « bin/outil » est introuvable dans la copie.".into());
    approve(cx, &["setup"]);
    let actions = install_actions(cx, &host);
    open(&actions, &id, cx).await.unwrap();
    assert_eq!(flagged(&actions, &id, cx), ["setup"]);
    click(&actions, &id, "setup", None, cx).unwrap();
    let run = last(&actions, &id, "setup", cx).expect("tentative journalisée");
    assert_eq!(run.state, RunState::Refused);
    assert!(notice(&actions, &id, cx).is_some_and(|n| n.contains("introuvable")));
    assert!(flagged(&actions, &id, cx).is_empty());
    let gate = actions.read_with(cx, |a, _| a.steps(&id).into_iter().find(|s| s.spec.id == "setup").map(|s| s.gate));
    assert_eq!(gate, Some(Ok(())), "nouvelle tentative possible");
}

/// Deux instances. A lance puis finit. B clique sur sa ligne qui montre encore le signal : rien
/// ne part, rien n'est adopté ni écrit, la notice le dit (anglais, français). B reclique en
/// donnant l'exécution vue : une seule exécution de plus, par le chemin ordinaire.
#[gpui_kit::test]
async fn project_actions_two_instances_click_after_a_finished_run(cx: &mut TestAppContext) {
    let (id, host, a, b) = two_instances(cx).await;
    let first = click(&a, &id, "setup", None, cx).unwrap();
    finish(&host, cx);
    assert_eq!(last(&a, &id, "setup", cx).map(|r| r.state), Some(RunState::Succeeded));
    let written = bytes(cx);

    let clicked = click(&b, &id, "setup", None, cx);
    assert_eq!(clicked, Err(Blocked::StartedElsewhere { run_id: first.clone() }));
    assert_eq!(host.starts().len(), 1, "rien ne part sur ce clic");
    assert_eq!(last(&b, &id, "setup", cx), None, "rien n'est adopté dans le modèle de B");
    assert_eq!(flagged(&b, &id, cx), ["setup"], "la ligne montre toujours l'état lu à l'ouverture");
    assert_eq!(bytes(cx), written, "lecture seule");
    assert_eq!(notice(&b, &id, cx), None, "la vue cliquée le dit elle-même");
    assert_eq!(Blocked::StartedElsewhere { run_id: first.clone() }.message(), "Another Inser window already recorded an attempt. Nothing was started now. Click Run again to start it anyway.");
    with_language(Language::French, || {
        assert_eq!(
            Blocked::StartedElsewhere { run_id: first.clone() }.message(),
            "Une autre fenêtre d’Inser a déjà enregistré une tentative. Rien n’est parti maintenant. Un nouveau clic sur Lancer la lance quand même."
        );
    });
    assert_eq!(host.loads(), 2, "aucune définition relue (une ouverture par instance)");

    let again = click(&b, &id, "setup", Some(&first), cx).unwrap();
    assert_eq!(host.starts().len(), 2, "une seule exécution de plus");
    let run = last(&b, &id, "setup", cx).unwrap();
    assert_eq!((run.run_id, run.attempt, run.trigger), (again, 2, StepTrigger::Manual), "le chemin ordinaire relit le journal sous verrou");
    assert!(flagged(&b, &id, cx).is_empty());
    assert_eq!(notice(&b, &id, cx), None);
}

/// Deux instances. A lance et tourne encore. B clique : rien ne part. B reclique : refus
/// ordinaire de `main` (« déjà en cours »), rien ne part. A relance après sa fin : une nouvelle
/// exécution, différente de celle vue, rien ne part non plus.
#[gpui_kit::test]
async fn project_actions_two_instances_click_while_the_other_runs(cx: &mut TestAppContext) {
    let (id, host, a, b) = two_instances(cx).await;
    let first = click(&a, &id, "setup", None, cx).unwrap();
    assert_eq!(click(&b, &id, "setup", None, cx), Err(Blocked::StartedElsewhere { run_id: first.clone() }));
    let refused = click(&b, &id, "setup", Some(&first), cx);
    assert_eq!(refused, Err(Blocked::AlreadyRunning { run_id: first.clone() }), "refus ordinaire");
    assert_eq!(notice(&b, &id, cx), Some(Blocked::AlreadyRunning { run_id: first.clone() }.message()));
    assert_eq!(host.starts().len(), 1, "rien ne part");
    assert_eq!(last(&b, &id, "setup", cx), None, "le refus n'adopte rien");
    // Le chemin ordinaire de `main` donne le même refus.
    assert_eq!(b.update(cx, |b, cx| b.run(&id, "setup", cx)), refused);

    finish(&host, cx);
    let second = a.update(cx, |a, cx| a.run(&id, "setup", cx)).unwrap();
    settle(cx);
    assert_ne!(second, first);
    assert_eq!(click(&b, &id, "setup", Some(&first), cx), Err(Blocked::StartedElsewhere { run_id: second }), "une autre exécution est la dernière");
    assert_eq!(host.starts().len(), 2, "seulement les deux de A");
}

/// Journal illisible au clic : chemin ordinaire de `main`, qui le refuse sans rien écrire.
#[gpui_kit::test]
async fn project_actions_click_on_an_unreadable_log_takes_the_ordinary_path(cx: &mut TestAppContext) {
    let (id, host, _a, b) = two_instances(cx).await;
    cx.update(|cx| storage(cx).set(&ledger_key(PROJECT), "{ abîmé").unwrap());
    let clicked = click(&b, &id, "setup", None, cx);
    assert!(matches!(&clicked, Err(Blocked::Storage(m)) if m.contains("damaged")), "{clicked:?}");
    assert_eq!(b.update(cx, |b, cx| b.run(&id, "setup", cx)), clicked, "même résultat que le chemin ordinaire");
    assert!(host.starts().is_empty());
    assert_eq!(bytes(cx).as_deref(), Some("{ abîmé"), "rien n'est écrasé");
}

/// Les lignes qui ne montrent pas le signal suivent le chemin ordinaire, même si une autre
/// instance a lancé l'action : ici `serve` (manuelle).
#[gpui_kit::test]
async fn project_actions_other_rows_keep_the_ordinary_path(cx: &mut TestAppContext) {
    let (id, host, a, b) = two_instances(cx).await;
    click(&a, &id, "serve", None, cx).unwrap();
    finish(&host, cx);
    let started = click(&b, &id, "serve", None, cx).unwrap();
    assert_eq!(host.starts().len(), 2, "aucune lecture préalable ne retient `serve`");
    assert_eq!(last(&b, &id, "serve", cx).map(|r| (r.run_id, r.attempt)), Some((started, 2)));
}

/// Hôte dont la définition gagne des actions après coup (fichier `.inser/actions.json` modifié).
#[derive(Clone)]
struct Grown(Host, Rc<RefCell<Vec<ActionSpec>>>);

impl ActionHost for Grown {
    fn load(&self, project: String, copy: String, cx: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let load = self.0.load(project, copy, cx);
        let extra = self.1.borrow().clone();
        Box::pin(async move {
            let mut loaded = load.await?;
            loaded.specs.extend(extra);
            Ok(loaded)
        })
    }
    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        self.0.start(launch, events, cx)
    }
    fn stop(&self, run_id: &str) -> bool {
        self.0.stop(run_id)
    }
    fn probe(&self, pid: u32, marker: i64) -> ProbeState {
        self.0.probe(pid, marker)
    }
    fn stop_found(&self, pid: u32, marker: i64) -> Result<(), String> {
        self.0.stop_found(pid, marker)
    }
}

/// Action `seed` « à la création » ajoutée puis approuvée après la création. L'instance qui a
/// créé la session (événement de création encore en attente) ne relit jamais la définition :
/// `seed` lui reste inconnue et aucune fin ne la fait partir. Une autre instance la montre avec le
/// signal ; son clic la lance une fois. `seed` ne part jamais deux fois.
#[gpui_kit::test]
async fn project_actions_action_added_after_creation_never_starts_twice(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let host = Host::default();
    let extra = Rc::new(RefCell::new(vec![]));
    let grown = Grown(host.clone(), extra.clone());
    let a = cx.new(|_| ProjectActions::new(Rc::new(grown.clone())));
    cx.update(|cx| ProjectActions::set_global(cx, a.clone()));
    approve(cx, &["setup"]);
    let id = session(&store, cx, REPO, Placement::Worktree).await;
    assert_eq!(host.starts().len(), 1, "setup part à la création ; lint attend son accord");
    // Sa fin fait avancer l'événement de création, qui reste en attente (lint sans accord).
    finish(&host, cx);
    let loads = host.loads();

    let seed = spec("seed", StepKind::Setup, StepTrigger::Create);
    extra.borrow_mut().push(seed.clone());
    assert!(a.read_with(cx, |a, _| a.steps(&id).iter().all(|s| s.spec.id != "seed")), "A ne relit pas la définition");
    assert_eq!(a.update(cx, |a, cx| a.approve(&id, "seed", cx)), Err(Blocked::UnknownAction.message()));

    let b = cx.new(|_| ProjectActions::new(Rc::new(grown)));
    open(&b, &id, cx).await.unwrap();
    assert_eq!(flagged(&b, &id, cx), Vec::<String>::new(), "pas encore approuvée");
    b.update(cx, |b, cx| b.approve(&id, "seed", cx)).unwrap();
    assert_eq!(flagged(&b, &id, cx), ["seed"]);
    click(&b, &id, "seed", None, cx).unwrap();
    finish(&host, cx);

    // Une fin dans A fait avancer son événement de création, avec ses définitions d'ouverture.
    a.update(cx, |a, cx| a.run(&id, "setup", cx)).unwrap();
    settle(cx);
    finish(&host, cx);
    assert_eq!(host.loads(), loads + 1, "seule l'ouverture de B a lu la définition");
    let seeds = host.starts().iter().filter(|s| s.action_id == "seed").count();
    assert_eq!(seeds, 1, "seed n'est lancée qu'une fois");
    assert_eq!(host.starts().len(), 3, "setup (création), seed (B), setup (A, manuel)");
}
