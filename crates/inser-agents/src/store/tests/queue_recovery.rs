//! La file face à un stockage local incertain (refus, lecture seule, fichier corrompu, coupure
//! entre deux écritures) et aux réponses perdues : rien ne repart seul, rien ne se perd, l'erreur
//! est dite et la reprise reste à la main.

use std::sync::Arc;

use gpui_kit::{AppContext, Entity, TestAppContext};
use serde_json::{Value, json};

use super::common::*;
use crate::compose::drafts::DraftsStore;
use crate::compose::queue::{Hold, QueueState, QueuedMessage};
use crate::compose::storage::{LocalStore, StoreName, local_store, set_local_store};
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::store::*;

/// US01 · Guider le tour en cours : le guidage à côté de la file, sans la toucher.
mod steering;
mod edit;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn storage(cx: &mut TestAppContext) -> LocalStore {
    cx.update(local_store)
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    t.await;
    cx.run_until_parked();
}

/// Un harness simulé, une tâche libre après son premier tour.
async fn idle_task(cx: &mut TestAppContext) -> (Entity<AgentsStore>, String) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Premier tour.".into(),
        ..Default::default()
    };
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    settle(&s, cx);
    (s, id)
}

fn message(text: &str) -> ComposedMessage {
    ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }
}

/// Met `texts` en file pendant un tour (vu en mémoire seulement : le harness reste libre).
fn queue_during_turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, texts: &[&str]) -> Vec<String> {
    act(s, cx, |s, cx| {
        s.tasks.get_mut(id).unwrap().state = TaskState::Running;
        for t in texts {
            assert!(s.queue_message(id, message(t), cx));
        }
        s.queues[id].items.iter().map(|m| m.id.clone()).collect()
    })
}

/// Le tour finit : la file avance si elle le peut.
fn turn_ends(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    act(s, cx, |s, cx| {
        s.tasks.get_mut(id).unwrap().state = TaskState::Idle;
        s.advance_queue(id, cx).detach();
    });
    settle(s, cx);
}

fn sent_texts(cx: &mut TestAppContext) -> Vec<String> {
    mock(cx).calls_to("harness_send").iter().map(|p| p["consigne"].as_str().unwrap_or_default().to_string()).collect()
}

fn queued(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<QueuedMessage> {
    read(s, cx, |s| s.queues.get(id).map(|q| q.items.clone()).unwrap_or_default())
}

fn hold(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<Hold> {
    read(s, cx, |s| s.queues.get(id).and_then(|q| q.hold))
}

fn draft(cx: &mut TestAppContext, id: &str) -> String {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft(id).text)
}

/// La fenêtre redémarre : un store neuf sur le même stockage et le même harness (tâche libre).
async fn restart(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let m = mock(cx);
    act(s, cx, |s, cx| s.disconnect(cx));
    let s = cx.update(|cx| {
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    install(cx, m);
    connect(&s, cx).await;
    settle(&s, cx);
    s
}

// Scénario : « Modifier » recopie au brouillon, puis l'effacement de la file est refusé. Avant :
// le message disparaissait de l'écran, restait écrit sans suspension et repartait au redémarrage.
#[gpui_kit::test]
async fn modifier_dont_l_effacement_echoue_ne_repart_jamais_seul(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["À revoir.", "Ensuite."]);
    storage(cx).set_failing_deletes(StoreName::Queue, Some("lecture seule"));
    assert!(act(&s, cx, |s, cx| s.edit_queued(&id, &ids[0], cx)), "le brouillon est écrit");
    assert_eq!(draft(cx, &id), "À revoir.");
    // La copie en file reste visible, la file suspendue, la raison dite.
    let q = queued(&s, cx, &id);
    assert_eq!(q.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["À revoir.", "Ensuite."]);
    assert!(q[0].reason.as_deref().is_some_and(|r| r.contains("Already copied to the draft")));
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert!(errors(cx).iter().any(|e| e.contains("lecture seule") && e.contains("draft")));
    assert_eq!(table_hold(cx, &id), Some(json!("failed")), "la suspension est écrite avant l'effacement");
    // Fin du tour, puis reconnexion au harness libre : rien ne part.
    turn_ends(&s, cx, &id);
    mock(cx).lose_harness();
    settle(&s, cx);
    connect(&s, cx).await;
    settle(&s, cx);
    assert!(sent_texts(cx).is_empty());
    // Redémarrage : la file relue reste suspendue.
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(queued(&s, cx, &id).len(), 2);
    assert_eq!(draft(cx, &id), "À revoir.");
    // À la main : retirer la copie, puis reprendre.
    storage(cx).set_failing_deletes(StoreName::Queue, None);
    act(&s, cx, |s, cx| s.remove_queued(&id, &ids[0], cx));
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "le reste attend toujours « Reprendre »");
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["Ensuite."]);
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
    assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
}

fn table_hold(cx: &mut TestAppContext, id: &str) -> Option<Value> {
    storage(cx).all(StoreName::Holds).unwrap().into_iter().find(|(k, _)| k == id).map(|(_, v)| v)
}

// Stockage en lecture seule : « Modifier » et « Supprimer » ne changent rien d'écrit, le disent,
// et la file ne part plus seule.
#[gpui_kit::test]
async fn stockage_en_lecture_seule_rien_ne_se_perd_rien_ne_part(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    storage(cx).set_failing(Some("système de fichiers en lecture seule"));
    assert!(!act(&s, cx, |s, cx| s.edit_queued(&id, &ids[0], cx)));
    assert_eq!(draft(cx, &id), "");
    act(&s, cx, |s, cx| s.remove_queued(&id, &ids[1], cx));
    assert_eq!(queued(&s, cx, &id).len(), 2);
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert!(errors(cx).iter().filter(|e| e.contains("lecture seule")).count() >= 2);
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty());
    // Toujours écrits, sans suspension sur disque : le redémarrage les relit tels quels.
    assert_eq!(storage(cx).all(StoreName::Queue).unwrap().len(), 2);
    // Le stockage revient : la suspension en mémoire est réécrite au prochain changement.
    storage(cx).set_failing(None);
    act(&s, cx, |s, cx| s.move_queued(&id, &ids[1], cx));
    assert_eq!(table_hold(cx, &id), Some(json!("failed")));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
}

// Scénario : après un Stop, le fichier de suspension est corrompu ou porte une valeur inconnue.
// Avant : la suspension était ignorée et le message partait au redémarrage.
#[gpui_kit::test]
async fn suspension_illisible_apres_un_stop_retient_la_file(cx: &mut TestAppContext) {
    for variant in ["inconnue", "nombre", "corrompue"] {
        let (s, id) = idle_task(cx).await;
        queue_during_turn(&s, cx, &id, &["Après le Stop."]);
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        assert_eq!(table_hold(cx, &id), Some(json!("stopped")));
        let store = storage(cx);
        match variant {
            "inconnue" => store.put(StoreName::Holds, &id, &json!("paused")).unwrap(),
            "nombre" => store.put(StoreName::Holds, &id, &json!(42)).unwrap(),
            _ => {
                store.delete(StoreName::Holds, &id).unwrap();
                store.add_corrupt(StoreName::Holds, &id);
            }
        }
        act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
        let s = restart(&s, cx).await;
        assert!(sent_texts(cx).is_empty(), "{variant}");
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "{variant}");
        assert!(queued(&s, cx, &id)[0].reason.as_deref().is_some_and(|r| r.contains("unreadable")), "{variant}");
        assert!(errors(cx).iter().any(|e| e.contains("unreadable queue entries")), "{variant}");
        // Réparée : la suspension relue est réécrite, valide.
        assert_eq!(table_hold(cx, &id), Some(json!("failed")), "{variant}");
        assert!(storage(cx).read(StoreName::Holds).unwrap().broken.is_empty(), "{variant}");
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["Après le Stop."], "{variant}");
    }
}

// Le même scénario sur de vrais fichiers, dans un dossier temporaire.
#[gpui_kit::test]
async fn fichier_de_suspension_corrompu_sur_disque(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (s, id) = idle_task(cx).await;
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    queue_during_turn(&s, cx, &id, &["Après le Stop."]);
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    let file = storage(cx).file_of(StoreName::Holds, &id).unwrap();
    std::fs::write(&file, "\"stopp").unwrap();
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "\"failed\"");
}

// Un message illisible : sa session est inconnue, toutes les files attendent un choix ; le
// fichier n'est pas effacé.
#[gpui_kit::test]
async fn message_illisible_suspend_toutes_les_files(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    queue_during_turn(&s, cx, &id, &["Lisible."]);
    storage(cx).add_corrupt(StoreName::Queue, "msg-abime");
    // Une forme inconnue dont la session se lit : seule elle serait suspendue (ici la même).
    storage(cx).put(StoreName::Queue, "msg-forme", &json!({"id": "msg-forme", "taskId": id})).unwrap();
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert!(errors(cx).iter().any(|e| e.starts_with("2 unreadable queue entries")));
    assert!(storage(cx).read(StoreName::Queue).unwrap().broken.iter().any(|k| k == "msg-abime"));
    assert!(storage(cx).all(StoreName::Queue).unwrap().iter().any(|(k, _)| k == "msg-forme"));
}

// Un ancien profil (sans les champs récents) se relit sans suspension ni avertissement.
#[gpui_kit::test]
async fn profil_existant_relu_tel_quel(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Running);
    let old = json!({"id": "ancien", "taskId": id, "at": 1, "state": "waiting", "text": "Ancien.", "files": [], "mode": null, "model": null, "effort": null});
    storage(cx).put(StoreName::Queue, "ancien", &old).unwrap();
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    let _s = restart(&s, cx).await;
    assert_eq!(sent_texts(cx), ["Ancien."]);
    assert!(errors(cx).is_empty());
}

/// La fenêtre s'arrête après `budget` écritures de `op`, puis redémarre.
async fn crash_after(
    cx: &mut TestAppContext,
    budget: usize,
    op: impl FnOnce(&mut AgentsStore, &str, &[String], &mut gpui_kit::Context<AgentsStore>),
) -> (Entity<AgentsStore>, String) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Retiré.", "Gardé."]);
    storage(cx).set_write_budget(Some(budget));
    act(&s, cx, |s, cx| op(s, &id, &ids, cx));
    storage(cx).set_write_budget(None);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    let s = restart(&s, cx).await;
    (s, id)
}

// Coupure entre deux écritures de « Supprimer » ou « Modifier » : le message retiré ne part
// jamais seul, et il reste soit en file, soit au brouillon. (Aucune écriture du tout : le disque
// est celui d'avant la demande, voir `stockage_en_lecture_seule_rien_ne_se_perd_rien_ne_part`.)
#[gpui_kit::test]
async fn coupure_entre_deux_ecritures_d_un_retrait(cx: &mut TestAppContext) {
    for budget in 1..4 {
        let (s, id) = crash_after(cx, budget, |s, id, ids, cx| s.remove_queued(id, &ids[0], cx)).await;
        assert!(!sent_texts(cx).iter().any(|t| t == "Retiré."), "suppression, {budget} écritures");
        let left = queued(&s, cx, &id);
        assert!(left.iter().any(|m| m.text == "Gardé.") || sent_texts(cx) == ["Gardé."], "suppression, {budget}");
    }
    for budget in 1..5 {
        let (s, id) = crash_after(cx, budget, |s, id, ids, cx| {
            s.edit_queued(id, &ids[0], cx);
        })
        .await;
        assert!(!sent_texts(cx).iter().any(|t| t == "Retiré."), "modification, {budget} écritures");
        let in_queue = queued(&s, cx, &id).iter().any(|m| m.text == "Retiré.");
        let in_draft = storage(cx).all(StoreName::Drafts).unwrap().iter().any(|(k, v)| *k == id && v["text"] == "Retiré.");
        assert!(in_queue || in_draft, "modification, {budget} écritures : perdu");
    }
}

// Réponse perdue sans admission et journal illisible : le message reste incertain, même après
// reconnexion ; il ne repart que sur « Renvoyer », sous la même clé.
#[gpui_kit::test]
async fn envoi_incertain_ne_repart_pas_a_la_reconnexion(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let m = mock(cx);
    let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_send".to_string()) }));
    m.set_override("harness_send", Some(lost));
    m.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal illisible".to_string()) }))));
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Une fois."), cx)));
    settle(&s, cx);
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Uncertain);
    m.lose_harness();
    settle(&s, cx);
    connect(&s, cx).await;
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_send").len(), 1);
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Uncertain);
    m.set_override("harness_send", None);
    m.set_override("harness_journal", None);
    let key = queued(&s, cx, &id)[0].id.clone();
    act(&s, cx, |s, cx| s.send_queued_now(&id, &key, cx));
    settle(&s, cx);
    let calls = m.calls_to("harness_send");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["idempotencyKey"], calls[0]["idempotencyKey"]);
}

// Démarrage sans réponse : la session a peut-être démarré, le dire au lieu d'inviter à renvoyer.
#[gpui_kit::test]
async fn demarrage_sans_reponse_le_dit(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".to_string()) }));
    mock(cx).set_override("harness_start", Some(lost));
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        consigne: "Démarre.".into(),
        ..Default::default()
    };
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    assert_eq!(t.await, None);
    assert!(last_error(cx).is_some_and(|e| e.contains("It may have started anyway")));
}

fn in_draft(cx: &mut TestAppContext, id: &str, text: &str) -> bool {
    storage(cx).all(StoreName::Drafts).unwrap().iter().any(|(k, v)| k == id && v["text"].as_str().is_some_and(|t| t.contains(text)))
}

// Revue : une suspension posée en mémoire après un premier refus n'était pas réécrite avant de
// recopier le message au brouillon. Stockage rétabli, coupure à chaque écriture de « Modifier »
// ou « Supprimer », puis redémarrage : le message n'est ni renvoyé ni perdu, la file attend.
#[gpui_kit::test]
async fn suspension_incertaine_reecrite_avant_le_retrait(cx: &mut TestAppContext) {
    for edit in [true, false] {
        for budget in 0..5 {
            let (s, id) = idle_task(cx).await;
            let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
            // Premier échec : la suspension n'existe qu'en mémoire.
            storage(cx).set_failing(Some("disque plein"));
            act(&s, cx, |s, cx| s.remove_queued(&id, &ids[1], cx));
            assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
            assert_eq!(table_hold(cx, &id), None);
            // Le stockage revient, puis s'arrête après `budget` écritures.
            storage(cx).set_failing(None);
            storage(cx).set_write_budget(Some(budget));
            act(&s, cx, |s, cx| {
                if edit {
                    s.edit_queued(&id, &ids[0], cx);
                } else {
                    s.remove_queued(&id, &ids[0], cx);
                }
            });
            storage(cx).set_write_budget(None);
            let copied = in_draft(cx, &id, "Un.");
            act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
            let s = restart(&s, cx).await;
            let label = format!("{}, {budget} écritures", if edit { "modification" } else { "suppression" });
            let left: Vec<String> = queued(&s, cx, &id).into_iter().map(|m| m.text).collect();
            if budget == 0 {
                // Aucune écriture possible : le disque est celui d'avant, rien n'est recopié.
                assert!(!copied, "{label}");
                continue;
            }
            assert!(sent_texts(cx).is_empty(), "{label} : rien ne repart seul");
            assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "{label}");
            assert!(left.iter().any(|t| t == "Deux."), "{label}");
            if edit {
                assert!(left.iter().any(|t| t == "Un.") || copied, "{label} : perdu");
            }
            // Reprise à la main, la copie déjà au brouillon retirée comme demandé : chaque
            // message part une seule fois.
            if copied && let Some(m) = queued(&s, cx, &id).into_iter().find(|m| m.text == "Un.") {
                act(&s, cx, |s, cx| s.remove_queued(&id, &m.id, cx));
            }
            act(&s, cx, |s, cx| s.resume_queue(&id, cx));
            settle(&s, cx);
            let sent = sent_texts(cx);
            assert!(sent.iter().filter(|t| *t == "Un.").count() <= 1, "{label}");
            assert!(!(copied && sent.iter().any(|t| t == "Un.")), "{label} : doublon du brouillon");
        }
    }
}

/// Un premier Stop sur file vide, puis un message écrit pendant sa réponse (exempté).
fn queued_after_first_stop(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> QueuedMessage {
    act(s, cx, |s, cx| {
        s.tasks.get_mut(id).unwrap().state = TaskState::Running;
        s.rt.user_stops.insert(id.to_string());
        assert!(s.queue_message(id, message("Après le Stop."), cx));
        s.queues[id].items[0].clone()
    })
}

// Revue : un deuxième Stop retire l'exemption `after_stop` d'un message écrit après un premier
// Stop sur file vide. Une coupure entre la suspension et la réécriture du message ne doit pas
// le laisser partir seul au redémarrage.
#[gpui_kit::test]
async fn deuxieme_stop_interrompu_ne_libere_pas_la_file(cx: &mut TestAppContext) {
    for budget in 0..4 {
        let (s, id) = idle_task(cx).await;
        let m = queued_after_first_stop(&s, cx, &id);
        assert!(m.after_stop);
        assert_eq!(table_hold(cx, &id), None);
        storage(cx).set_write_budget(Some(budget));
        act(&s, cx, |s, cx| s.wait_for_admission(&id, m.id.clone(), cx));
        storage(cx).set_write_budget(None);
        let label = format!("{budget} écritures");
        let exempt = storage(cx).all(StoreName::Queue).unwrap().iter().any(|(_, v)| v.get("afterStop") == Some(&json!(true)));
        // Jamais « arrêtée » sur disque avec un message encore exempté.
        assert!(!(exempt && table_hold(cx, &id) == Some(json!("stopped"))), "{label}");
        act(&s, cx, |s, _| {
            s.rt.user_stops.remove(&id);
            s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
        });
        let s = restart(&s, cx).await;
        if budget == 0 {
            // Stockage entièrement refusé : le disque d'avant le deuxième Stop, reprise normale.
            assert_eq!(sent_texts(cx), ["Après le Stop."], "{label}");
            continue;
        }
        assert_eq!(queued(&s, cx, &id).len(), 1, "{label} : perdu");
        assert!(sent_texts(cx).is_empty(), "{label} : parti seul");
        assert!(hold(&s, cx, &id).is_some(), "{label}");
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["Après le Stop."], "{label}");
    }
}

// Ordre d'écriture du deuxième Stop : suspension bloquante, message, puis le Stop.
#[gpui_kit::test]
async fn deuxieme_stop_ordre_des_ecritures(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let m = queued_after_first_stop(&s, cx, &id);
    let before = storage(cx).puts().len();
    act(&s, cx, |s, cx| s.wait_for_admission(&id, m.id.clone(), cx));
    let puts = storage(cx).puts()[before..].to_vec();
    assert_eq!(puts, vec![(StoreName::Holds, id.clone()), (StoreName::Queue, m.id.clone()), (StoreName::Holds, id.clone())]);
    assert_eq!(table_hold(cx, &id), Some(json!("stopped")));
}

// Revue : le message est effacé, seule la levée de sa suspension temporaire échoue. La
// notification ne dit plus qu'il reste en file ni qu'il faut en retirer une copie.
#[gpui_kit::test]
async fn levee_de_suspension_refusee_apres_effacement(cx: &mut TestAppContext) {
    for edit in [false, true] {
        let (s, id) = idle_task(cx).await;
        let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
        // Refuser précisément la levée, quel que soit le nombre d'écritures du brouillon.
        storage(cx).set_failing_deletes(StoreName::Holds, Some("suppression refusée"));
        act(&s, cx, |s, cx| {
            if edit {
                assert!(s.edit_queued(&id, &ids[0], cx));
            } else {
                s.remove_queued(&id, &ids[0], cx);
            }
        });
        storage(cx).set_failing_deletes(StoreName::Holds, None);
        let e = last_error(cx).unwrap_or_default();
        assert!(e.contains("was removed from the queue"), "{e}");
        assert!(!e.contains("stays in the queue") && !e.contains("remove the queued copy"), "{e}");
        assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Deux."]);
        assert!(!storage(cx).has(StoreName::Queue, &ids[0]));
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
        assert_eq!(table_hold(cx, &id), Some(json!("failed")));
        if edit {
            assert!(in_draft(cx, &id, "Un."));
        }
        // Stockage rétabli : rien ne part seul, puis « Reprendre » envoie le reste une fois.
        turn_ends(&s, cx, &id);
        assert!(sent_texts(cx).is_empty());
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["Deux."]);
        assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
    }
}

// Un fichier de message complet mais illisible, sur disque : gardé tel quel, la file attend ;
// un nom de fichier abîmé est signalé sans panique.
#[gpui_kit::test]
async fn message_illisible_sur_disque_garde_pour_recuperation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (s, id) = idle_task(cx).await;
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    let ids = queue_during_turn(&s, cx, &id, &["Lisible.", "Abîmé."]);
    let file = storage(cx).file_of(StoreName::Queue, &ids[1]).unwrap();
    let garbage: &[u8] = b"{\"id\": \"tronqu\xff\"}";
    std::fs::write(&file, garbage).unwrap();
    std::fs::write(file.parent().unwrap().join("\u{fffd}a.json"), "{}").unwrap();
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(std::fs::read(&file).unwrap(), garbage);
    assert!(errors(cx).iter().any(|e| e.starts_with("2 unreadable queue entries")));
}

fn exempt_on_disk(cx: &mut TestAppContext) -> bool {
    storage(cx).all(StoreName::Queue).unwrap().iter().any(|(_, v)| v.get("afterStop") == Some(&json!(true)))
}

// Revue : le deuxième Stop écrit la suspension bloquante, puis la réécriture du message (qui
// perd son exemption) échoue. Avant : le Stop suivant, stockage rétabli, comparait à la mémoire,
// ne réécrivait pas le message et posait « arrêtée » : au redémarrage, l'exemption restée sur
// disque laissait partir le message seul.
#[gpui_kit::test]
async fn exemption_restee_sur_disque_reecrite_avant_un_nouveau_stop(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let m = queued_after_first_stop(&s, cx, &id);
    storage(cx).set_write_budget(Some(1));
    act(&s, cx, |s, cx| s.wait_for_admission(&id, m.id.clone(), cx));
    storage(cx).set_write_budget(None);
    assert!(exempt_on_disk(cx), "la réécriture du message a échoué");
    assert_eq!(table_hold(cx, &id), Some(json!("failed")));
    // Stockage rétabli : un nouveau Stop, ou l'archivage, suspend la file.
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    assert!(!exempt_on_disk(cx), "le message est réconcilié avant la suspension « arrêtée »");
    assert_eq!(table_hold(cx, &id), Some(json!("stopped")));
    act(&s, cx, |s, _| {
        s.rt.user_stops.remove(&id);
        s.tasks.get_mut(&id).unwrap().state = TaskState::Idle;
    });
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty(), "parti seul au redémarrage");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Stopped));
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["Après le Stop."]);
}

// Revue : la session est archivée (ou arrêtée) pendant que la file gardée est illisible.
// `hold_queue` est ce qu'appellent l'archivage et le Stop. Avant : la suspension s'appliquait à
// une file vide, donc à rien ; la file relue ensuite partait seule depuis la session archivée.
// Dossier entier illisible : la suspension déjà écrite est inconnue (peut-être « échec »). Elle
// est écrite tout de suite, prudente (« échec »), et le reste à la relecture : jamais adoucie.
#[gpui_kit::test]
async fn suspension_demandee_pendant_une_file_illisible_tient_a_la_relecture(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    queue_during_turn(&s, cx, &id, &["En attente."]);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    storage(cx).set_failing_reads(Some("dossier illisible"));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert!(errors(cx).iter().any(|e| e.contains("dossier illisible")));
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    storage(cx).set_failing_reads(None);
    assert_eq!(table_hold(cx, &id), Some(json!("failed")), "écrite avant toute relecture");
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty(), "parti depuis une session archivée");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(table_hold(cx, &id), Some(json!("failed")));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
}

// Revue : « Modifier » écrit le texte au brouillon, puis échoue (table des fichiers), et le
// retour arrière du brouillon échoue aussi. Avant : la suspension temporaire était levée tout de
// suite ; le message repartait seul alors que son texte restait au brouillon sur disque.
#[gpui_kit::test]
async fn modifier_sans_retour_arriere_confirme_garde_la_file_suspendue(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["À revoir.", "Ensuite."]);
    storage(cx).set_failing_deletes(StoreName::Drafts, Some("disque instable"));
    assert!(!act(&s, cx, |s, cx| s.edit_queued(&id, &ids[0], cx)));
    assert!(in_draft(cx, &id, "À revoir."), "le texte est déjà sur disque");
    assert_eq!(queued(&s, cx, &id).len(), 2);
    assert_eq!(table_hold(cx, &id), Some(json!("failed")), "la suspension temporaire reste écrite");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert!(queued(&s, cx, &id)[0].reason.as_deref().is_some_and(|r| r.contains("draft may already contain")));
    assert!(errors(cx).iter().any(|e| e.contains("may already contain a copy") && e.contains("The queue is paused")));
    // Fin du tour, puis fermeture avant tout retour arrière : rien ne part seul.
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty());
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(queued(&s, cx, &id).len(), 2);
}

// Revue : l'effacement du message est refusé et son fichier est illisible. Avant : absent des
// entrées lisibles, il passait pour effacé ; sa copie lisible disparaissait de l'écran.
#[gpui_kit::test]
async fn effacement_refuse_d_un_message_illisible_le_garde(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (s, id) = idle_task(cx).await;
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    let ids = queue_during_turn(&s, cx, &id, &["Abîmé.", "Gardé."]);
    let file = storage(cx).file_of(StoreName::Queue, &ids[0]).unwrap();
    std::fs::write(&file, b"{pas du json").unwrap();
    storage(cx).set_failing_deletes(StoreName::Queue, Some("lecture seule"));
    act(&s, cx, |s, cx| s.remove_queued(&id, &ids[0], cx));
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Abîmé.", "Gardé."]);
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    let e = last_error(cx).unwrap_or_default();
    assert!(e.contains("Could not remove the message") && !e.contains("was removed"), "{e}");
    assert!(file.exists());
    // Stockage rétabli : « Supprimer » de nouveau retire le message, une seule fois.
    storage(cx).set_failing_deletes(StoreName::Queue, None);
    act(&s, cx, |s, cx| s.remove_queued(&id, &ids[0], cx));
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Gardé."]);
    assert!(!file.exists());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
}

// Revue : la levée de suspension du dernier message retiré est refusée, puis un nouveau message
// est écrit, le stockage refusant toujours d'effacer. Avant : le message était écrit, la levée
// de rattrapage échouait, et le compositeur le gardait aussi ; le renvoyer créait une deuxième
// clé, et les deux copies pouvaient partir. Le disque est maintenant réconcilié d'abord.
#[gpui_kit::test]
async fn ecriture_refusee_apres_une_levee_manquee_ne_laisse_pas_de_doublon(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Retiré."]);
    storage(cx).set_failing_deletes(StoreName::Holds, Some("suppression refusée"));
    act(&s, cx, |s, cx| s.remove_queued(&id, &ids[0], cx));
    assert!(queued(&s, cx, &id).is_empty());
    assert_eq!(table_hold(cx, &id), Some(json!("failed")), "la levée a échoué");
    // Toujours refusée : rien n'est écrit, le texte reste au compositeur.
    assert!(!act(&s, cx, |s, cx| s.queue_message(&id, message("Nouveau."), cx)));
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty(), "aucune copie écrite");
    assert!(queued(&s, cx, &id).is_empty());
    assert!(last_error(cx).is_some_and(|e| e.contains("suppression refusée") && e.contains("still in the input field")));
    // Le stockage revient : le même texte, renvoyé, n'est écrit et envoyé qu'une fois.
    storage(cx).set_failing_deletes(StoreName::Holds, None);
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Nouveau."), cx)));
    assert_eq!(storage(cx).all(StoreName::Queue).unwrap().len(), 1);
    assert_eq!(table_hold(cx, &id), None, "la suspension temporaire est levée");
    turn_ends(&s, cx, &id);
    assert_eq!(sent_texts(cx), ["Nouveau."]);
    let _s = restart(&s, cx).await;
    assert_eq!(sent_texts(cx), ["Nouveau."], "aucune copie ne repart au redémarrage");
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
}

// Revue : la file gardée est illisible à la connexion, puis relue plus tard par une autre
// session. Avant : seule celle-ci avançait ; les messages en attente des autres restaient là, et
// leurs messages incertains n'étaient pas vérifiés. Toutes reprennent désormais.
#[gpui_kit::test]
async fn relecture_tardive_reprend_toutes_les_files(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    queue_during_turn(&s, cx, &id, &["En attente."]);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    storage(cx).set_failing_reads(Some("dossier illisible"));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    storage(cx).set_failing_reads(None);
    // Une autre session relit la file (ici un simple examen de sa file, vide).
    act(&s, cx, |s, cx| s.advance_queue("desk-1795949999999-autre", cx).detach());
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
    // Relue une seule fois : rien ne repart.
    act(&s, cx, |s, cx| s.advance_queue(&id, cx).detach());
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
}

// Hors connexion, la relecture tardive ne fait rien partir : la reconnexion reprend les files.
#[gpui_kit::test]
async fn relecture_tardive_hors_connexion_attend_la_reconnexion(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    queue_during_turn(&s, cx, &id, &["En attente."]);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    storage(cx).set_failing_reads(Some("dossier illisible"));
    let s = restart(&s, cx).await;
    mock(cx).lose_harness();
    settle(&s, cx);
    storage(cx).set_failing_reads(None);
    act(&s, cx, |s, cx| s.advance_queue("desk-1795949999999-autre", cx).detach());
    settle(&s, cx);
    assert!(sent_texts(cx).is_empty());
    assert_eq!(queued(&s, cx, &id).len(), 1);
    connect(&s, cx).await;
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
}

/// [`restart`], le catalogue gardé (archivage compris) relu comme au lancement.
async fn restart_with_catalog(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let m = mock(cx);
    let catalog = read(s, cx, |s| s.catalog.clone());
    act(s, cx, |s, cx| s.disconnect(cx));
    let s = cx.update(|cx| {
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            s.liveness_ms = None;
            s.catalog = catalog;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    install(cx, m);
    connect(&s, cx).await;
    settle(&s, cx);
    s
}

/// Un message en attente, puis un redémarrage où la lecture stricte de la file échoue à cause
/// d'une entrée momentanément illisible d'une autre session (`table`, `key`).
async fn unread_after_restart(cx: &mut TestAppContext, table: StoreName, key: &str) -> (Entity<AgentsStore>, String) {
    let (s, id) = idle_task(cx).await;
    queue_during_turn(&s, cx, &id, &["En attente."]);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
    storage(cx).add_transient(table, Some(key), "fichier verrouillé");
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert!(read(&s, cx, |s| !s.rt.queue_loaded));
    (s, id)
}

// Revue P1 : la lecture stricte échoue à cause d'une entrée d'une autre session, puis un Stop
// (ou un Stop sans réponse) suspend la file. Avant : la suspension n'existait qu'en mémoire ;
// l'app fermée avant une relecture réussie, le message repartait seul au lancement suivant.
#[gpui_kit::test]
async fn suspension_pendant_une_lecture_refusee_survit_au_redemarrage(cx: &mut TestAppContext) {
    // (table de l'entrée illisible, Stop sans réponse, suspension écrite, suspension relue)
    let cases = [
        // Un message d'une autre session illisible : celui-ci est peut-être exempté, « échec ».
        (StoreName::Queue, false, "failed", Hold::Failed),
        (StoreName::Queue, true, "failed", Hold::Failed),
        // Seule la suspension d'une autre session est illisible : les messages sont connus.
        (StoreName::Holds, false, "stopped", Hold::Stopped),
        (StoreName::Holds, true, "failed", Hold::Failed),
    ];
    for (table, failed_stop, written, reread) in cases {
        let label = format!("{table:?}, Stop sans réponse : {failed_stop}");
        let (s, id) = unread_after_restart(cx, table, "msg-autre-session").await;
        act(&s, cx, |s, cx| if failed_stop { s.hold_failed_stop(&id, cx) } else { s.hold_queue(&id, cx) });
        assert_eq!(table_hold(cx, &id), Some(json!(written)), "{label} : écrite tout de suite");
        // Fermée avant toute relecture réussie ; l'entrée redevient lisible au lancement suivant.
        storage(cx).clear_transient();
        let s = restart(&s, cx).await;
        assert!(sent_texts(cx).is_empty(), "{label} : parti seul au redémarrage");
        assert_eq!(hold(&s, cx, &id), Some(reread), "{label}");
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["En attente."], "{label}");
        mock(cx).clear_calls();
    }
}

// Même lancement : la relecture réussie rend au Stop sa forme (« arrêtée »), l'« échec » écrit à
// titre provisoire ne reste pas. Un message écrit après ce Stop ne doit rien changer.
#[gpui_kit::test]
async fn suspension_provisoire_rendue_au_stop_a_la_relecture(cx: &mut TestAppContext) {
    let (s, id) = unread_after_restart(cx, StoreName::Queue, "msg-autre-session").await;
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    assert_eq!(table_hold(cx, &id), Some(json!("failed")));
    // Un deuxième Stop ne réécrit rien (idempotent).
    let puts = storage(cx).puts().len();
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    assert_eq!(storage(cx).puts().len(), puts);
    storage(cx).clear_transient();
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Stopped));
    assert_eq!(table_hold(cx, &id), Some(json!("stopped")));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Stopped));
}

// Une suspension plus forte déjà écrite (« échec »), ou illisible, n'est jamais adoucie par un
// Stop demandé pendant la lecture refusée, ni à l'écriture ni à la relecture.
#[gpui_kit::test]
async fn stop_pendant_une_lecture_refusee_garde_une_suspension_plus_forte(cx: &mut TestAppContext) {
    for corrupt in [false, true] {
        let (s, id) = idle_task(cx).await;
        queue_during_turn(&s, cx, &id, &["En attente."]);
        act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
        let store = storage(cx);
        if corrupt {
            store.add_corrupt(StoreName::Holds, &id);
        } else {
            store.put(StoreName::Holds, &id, &json!("failed")).unwrap();
        }
        store.add_transient(StoreName::Holds, Some("desk-autre"), "fichier verrouillé");
        let s = restart(&s, cx).await;
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        assert_eq!(table_hold(cx, &id), Some(json!("failed")), "illisible : {corrupt}");
        // Relue dans le même lancement : toujours « échec ».
        storage(cx).clear_transient();
        turn_ends(&s, cx, &id);
        assert!(sent_texts(cx).is_empty(), "illisible : {corrupt}");
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "illisible : {corrupt}");
        assert_eq!(table_hold(cx, &id), Some(json!("failed")), "illisible : {corrupt}");
    }
}

// Revue P1 : archivée pendant que la lecture est refusée, et l'écriture de la suspension refusée
// aussi. Avant : la reprise au lancement suivant ne regardait pas l'archivage et envoyait le
// message depuis la session archivée. L'échec d'écriture est dit.
#[gpui_kit::test]
async fn archivee_pendant_une_lecture_refusee_ne_part_pas_au_lancement(cx: &mut TestAppContext) {
    let (s, id) = unread_after_restart(cx, StoreName::Queue, "msg-autre-session").await;
    storage(cx).set_failing(Some("disque plein"));
    assert!(act(&s, cx, |s, cx| s.archive_session(&id, cx)));
    settle(&s, cx);
    assert!(errors(cx).iter().any(|e| e.contains("Could not save the pause") && e.contains("disque plein")));
    assert_eq!(table_hold(cx, &id), None, "rien n'a pu être écrit");
    storage(cx).set_failing(None);
    storage(cx).clear_transient();
    let s = restart_with_catalog(&s, cx).await;
    assert!(sent_texts(cx).is_empty(), "parti depuis une session archivée");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Stopped));
    assert_eq!(table_hold(cx, &id), Some(json!("stopped")), "la suspension relue est écrite");
    // Restaurée puis reprise à la main : le message part une fois.
    act(&s, cx, |s, cx| {
        s.restore_session(&id, cx);
        s.resume_queue(&id, cx);
    });
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
}

/// Le harness annonce la liste durable des sessions, `id` archivée ailleurs ou non.
fn durable_sessions(cx: &mut TestAppContext, id: &str, archived: bool) {
    let m = mock(cx);
    m.set_override(
        "harness_methods",
        Some(Arc::new(|params, m| {
            let real = m.real_call("harness_methods", params);
            Box::pin(async move {
                let mut names: Vec<String> = real.await.ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
                names.push("harness_sessions".into());
                Ok(json!(names))
            })
        })),
    );
    let rows = json!([{
        "taskId": id, "repo": "C:/Projets/inser", "engine": "claude", "instance": "claude", "account": null,
        "title": "Session", "archived": archived, "createdAtMs": 1, "updatedAtMs": 8
    }]);
    m.set_override("harness_sessions", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(rows.clone()))))));
}

/// Le lien tombe puis revient.
async fn reconnect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    mock(cx).lose_harness();
    settle(s, cx);
    connect(s, cx).await;
    settle(s, cx);
}

// Revue P1 : une autre fenêtre archive la session pendant la coupure ; la file, déjà relue,
// attend. Avant : l'archive importée à la reconnexion n'était pas appliquée à la file, et la
// reprise envoyait le message depuis la session archivée. Une suspension plus forte (Stop sans
// réponse) n'est pas adoucie ; « Reprendre » vaut ensuite, même après d'autres reconnexions.
#[gpui_kit::test]
async fn archivee_pendant_la_coupure_retenue_a_la_reconnexion(cx: &mut TestAppContext) {
    for failed_stop in [false, true] {
        let label = format!("Stop sans réponse : {failed_stop}");
        let (s, id) = idle_task(cx).await;
        queue_during_turn(&s, cx, &id, &["En attente."]);
        if failed_stop {
            act(&s, cx, |s, cx| s.hold_failed_stop(&id, cx));
        }
        assert!(read(&s, cx, |s| s.rt.queue_loaded));
        durable_sessions(cx, &id, true);
        reconnect(&s, cx).await;
        assert!(read(&s, cx, |s| crate::catalog::is_archived(&s.catalog, &id)), "{label}");
        assert!(sent_texts(cx).is_empty(), "{label} : parti depuis une session archivée");
        let expected = if failed_stop { Hold::Failed } else { Hold::Stopped };
        assert_eq!(hold(&s, cx, &id), Some(expected), "{label}");
        assert_eq!(table_hold(cx, &id), Some(serde_json::to_value(expected).unwrap()), "{label} : écrite");
        // Toujours archivée à la reconnexion suivante : rien ne part, rien n'est doublé.
        reconnect(&s, cx).await;
        assert!(sent_texts(cx).is_empty(), "{label}");
        assert_eq!(queued(&s, cx, &id).len(), 1, "{label}");
        // « Reprendre » pendant un tour : la reprise choisie tient à la reconnexion, le message
        // part une seule fois.
        act(&s, cx, |s, cx| {
            s.tasks.get_mut(&id).unwrap().state = TaskState::Running;
            s.resume_queue(&id, cx);
        });
        settle(&s, cx);
        assert!(sent_texts(cx).is_empty(), "{label} : tour en cours");
        assert_eq!(hold(&s, cx, &id), None, "{label}");
        reconnect(&s, cx).await;
        assert_eq!(sent_texts(cx), ["En attente."], "{label}");
        reconnect(&s, cx).await;
        let s = restart_with_catalog(&s, cx).await;
        assert_eq!(sent_texts(cx), ["En attente."], "{label} : doublon");
        assert!(queued(&s, cx, &id).is_empty(), "{label}");
        assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty(), "{label}");
        mock(cx).clear_calls();
        mock(cx).set_override("harness_methods", None);
        mock(cx).set_override("harness_sessions", None);
    }
}

// L'archive importée pendant que la file gardée est illisible : retenue au mieux sur disque, puis
// à la relecture ; un redémarrage avant celle-ci ne fait rien partir.
#[gpui_kit::test]
async fn archivee_pendant_la_coupure_avec_une_file_illisible(cx: &mut TestAppContext) {
    let (s, id) = unread_after_restart(cx, StoreName::Holds, "desk-autre").await;
    durable_sessions(cx, &id, true);
    reconnect(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(table_hold(cx, &id), Some(json!("stopped")), "écrite avant toute relecture");
    storage(cx).clear_transient();
    let s = restart_with_catalog(&s, cx).await;
    assert!(sent_texts(cx).is_empty(), "parti depuis une session archivée");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Stopped));
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["En attente."]);
}

// Revue P2 : la lecture reste refusée par une entrée d'une autre session ; l'écriture du premier
// Stop est refusée, puis le stockage revient. Avant : le Stop réitéré, déjà retenu en mémoire, ne
// retentait pas l'écriture ; l'app fermée avant la relecture, le message repartait seul.
#[gpui_kit::test]
async fn stop_reitere_retente_l_ecriture_pendant_une_lecture_refusee(cx: &mut TestAppContext) {
    // (table de l'entrée illisible, suspension écrite, suspension relue)
    let cases = [(StoreName::Queue, "failed", Hold::Failed), (StoreName::Holds, "stopped", Hold::Stopped)];
    for (table, written, reread) in cases {
        let label = format!("{table:?}");
        let (s, id) = unread_after_restart(cx, table, "msg-autre-session").await;
        storage(cx).set_failing(Some("disque plein"));
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        assert!(errors(cx).iter().any(|e| e.contains("Could not save the pause")), "{label}");
        assert_eq!(table_hold(cx, &id), None, "{label} : refusée");
        storage(cx).set_failing(None);
        // Toujours illisible : le Stop réitéré écrit la suspension retenue.
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        assert_eq!(table_hold(cx, &id), Some(json!(written)), "{label} : retentée");
        assert!(read(&s, cx, |s| !s.rt.queue_loaded), "{label}");
        // Puis idempotent : rien n'est réécrit.
        let puts = storage(cx).puts().len();
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        assert_eq!(storage(cx).puts().len(), puts, "{label}");
        assert!(sent_texts(cx).is_empty(), "{label}");
        // Fermée avant toute relecture réussie.
        storage(cx).clear_transient();
        let s = restart(&s, cx).await;
        assert!(sent_texts(cx).is_empty(), "{label} : parti seul au redémarrage");
        assert_eq!(hold(&s, cx, &id), Some(reread), "{label}");
        assert_eq!(queued(&s, cx, &id).len(), 1, "{label}");
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["En attente."], "{label}");
        mock(cx).clear_calls();
    }
}

// Session sans message : la suspension écrite au mieux (session inconnue) ne reste pas
// orpheline ; un message écrit ensuite part normalement, même après un redémarrage.
#[gpui_kit::test]
async fn suspension_ecrite_sans_message_ne_retient_pas_la_suite(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    storage(cx).add_transient(StoreName::Queue, Some("msg-autre-session"), "fichier verrouillé");
    let s = restart(&s, cx).await;
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    assert_eq!(table_hold(cx, &id), Some(json!("failed")), "ses messages sont peut-être illisibles");
    storage(cx).clear_transient();
    let s = restart(&s, cx).await;
    assert_eq!(table_hold(cx, &id), None, "orpheline effacée à la relecture");
    queue_during_turn(&s, cx, &id, &["Ensuite."]);
    turn_ends(&s, cx, &id);
    assert_eq!(sent_texts(cx), ["Ensuite."]);
}

// Revue : un appel préalable (dossier, placement) sans réponse n'a rien démarré ; seule la
// demande de démarrage elle-même rend la session incertaine.
#[gpui_kit::test]
async fn appel_prealable_sans_reponse_ne_dit_pas_demarre(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), ..MockOptions::instant() });
    connect(&s, cx).await;
    let lost: Override =
        Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_folder_kind".to_string()) }));
    mock(cx).set_override("harness_folder_kind", Some(lost));
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        consigne: "Démarre.".into(),
        ..Default::default()
    };
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    assert_eq!(t.await, None);
    assert!(mock(cx).calls_to("harness_start").is_empty());
    let e = last_error(cx).unwrap_or_default();
    assert!(e.contains("harness_folder_kind"), "{e}");
    assert!(!e.contains("may have started"), "{e}");
}

// Revue : le brouillon gardé de la session n'avait pu être relu ; il redevient lisible pendant
// « Modifier », puis l'écriture des fichiers joints du message échoue. Avant : le retour arrière
// réécrivait l'état d'avant la relecture (vide) et effaçait le brouillon récupéré du disque.
#[gpui_kit::test]
async fn modifier_ne_perd_pas_un_brouillon_garde_relu_pendant_l_edition(cx: &mut TestAppContext) {
    use crate::compose::drafts::DraftFile;
    let (s, id) = idle_task(cx).await;
    let joined = DraftFile { name: "note.txt".into(), size: 1, content: "data:,n".into() };
    let ids = act(&s, cx, |s, cx| {
        s.tasks.get_mut(&id).unwrap().state = TaskState::Running;
        let m = ComposedMessage { files: vec![joined.clone()], ..message("À revoir.") };
        assert!(s.queue_message(&id, m, cx));
        s.queues[&id].items.iter().map(|m| m.id.clone()).collect::<Vec<_>>()
    });
    let hold_before = hold(&s, cx, &id);
    storage(cx).put(StoreName::Drafts, &id, &json!({"text": "Gardé.", "files": []})).unwrap();
    storage(cx).add_transient(StoreName::Drafts, Some(&id), "occupé");
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.load(cx)));
    assert_eq!(draft(cx, &id), "", "illisible au chargement");
    storage(cx).clear_transient();
    storage(cx).set_failing_put(StoreName::Drafts, &format!("{id}#fichiers"), Some("disque plein"));
    assert!(!act(&s, cx, |s, cx| s.edit_queued(&id, &ids[0], cx)));
    storage(cx).set_failing_put(StoreName::Drafts, "", None);
    assert!(in_draft(cx, &id, "Gardé."), "le brouillon récupéré reste sur disque");
    assert!(!in_draft(cx, &id, "À revoir."), "retour arrière du seul message");
    assert_eq!(draft(cx, &id), "Gardé.");
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["À revoir."]);
    assert_eq!(hold(&s, cx, &id), hold_before);
    // Stockage rétabli : « Modifier » joint le message au brouillon récupéré.
    assert!(act(&s, cx, |s, cx| s.edit_queued(&id, &ids[0], cx)));
    assert!(in_draft(cx, &id, "À revoir.\n\nGardé."));
    assert!(queued(&s, cx, &id).is_empty());
}

/// Fait échouer la prochaine écriture de `key` dans `table`, une seule fois : un fichier
/// temporaire en lecture seule bloque la création, puis `put` l'efface. L'écriture suivante passe.
#[cfg(unix)]
fn fail_next_put(cx: &mut TestAppContext, table: StoreName, key: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let tmp = storage(cx).file_of(table, key).expect("stockage en fichiers").with_extension("json.tmp");
    std::fs::create_dir_all(tmp.parent().unwrap()).unwrap();
    std::fs::write(&tmp, "").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o444)).unwrap();
    tmp
}

fn stops(cx: &mut TestAppContext) -> usize {
    mock(cx).calls_to("harness_stop").len()
}

fn urgent(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<String> {
    read(s, cx, |s| s.queues.get(id).and_then(|q| q.urgent.clone()))
}

/// La file après un refus unique : suspendue sur échec en mémoire et sur disque, sans priorité,
/// tous ses messages encore écrits, l'erreur dite, et le refus consommé (l'écriture suivante passerait).
fn paused_after_refusal(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, texts: &[&str], tmp: Option<&std::path::Path>) {
    assert_eq!(hold(s, cx, id), Some(Hold::Failed));
    assert_eq!(urgent(s, cx, id), None, "la priorité est retirée");
    assert_eq!(table_hold(cx, id), Some(json!("failed")));
    let mut on_disk: Vec<String> = storage(cx)
        .all(StoreName::Queue)
        .unwrap()
        .into_iter()
        .filter_map(|(_, v)| v["text"].as_str().map(str::to_string))
        .collect();
    on_disk.sort();
    let mut expected: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
    expected.sort();
    assert_eq!(on_disk, expected, "rien ne se perd");
    assert!(errors(cx).iter().any(|e| e.contains("Could not save the queue")), "{:?}", errors(cx));
    if let Some(tmp) = tmp {
        assert!(!tmp.exists(), "le refus était unique");
    }
}

// Revue : « Envoyer maintenant » pendant un tour, l'écriture de la priorité refusée une seule
// fois. Avant : la file était suspendue, mais le tour en cours était quand même arrêté.
#[cfg(unix)]
#[gpui_kit::test]
async fn envoyer_maintenant_refuse_pendant_un_tour_n_arrete_rien(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (s, id) = idle_task(cx).await;
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    let stops_before = stops(cx);
    let tmp = fail_next_put(cx, StoreName::Queue, &ids[1]);
    act(&s, cx, |s, cx| s.send_queued_now(&id, &ids[1], cx));
    settle(&s, cx);
    assert_eq!(stops(cx), stops_before, "le tour en cours n'est pas arrêté");
    assert!(sent_texts(cx).is_empty());
    paused_after_refusal(&s, cx, &id, &["Un.", "Deux."], Some(&tmp));
    // Fin du tour : la suspension tient.
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty());
    // « Reprendre » : chaque message part une fois, rien ne reste écrit.
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    let mut sent = sent_texts(cx);
    sent.sort();
    assert_eq!(sent, ["Deux.", "Un."]);
    assert!(queued(&s, cx, &id).is_empty());
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
    assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
}

// Revue : « Envoyer maintenant » sur une file arrêtée, tâche libre, l'écriture refusée une seule
// fois. Avant : l'envoi demandé passait outre la suspension sur échec et partait dès l'écriture
// suivante.
#[cfg(unix)]
#[gpui_kit::test]
async fn envoyer_maintenant_refuse_au_repos_ne_part_pas(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (s, id) = idle_task(cx).await;
    cx.update(|cx| set_local_store(cx, LocalStore::dir(dir.path())));
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty(), "arrêtée, rien ne part seul");
    let tmp = fail_next_put(cx, StoreName::Queue, &ids[1]);
    act(&s, cx, |s, cx| s.send_queued_now(&id, &ids[1], cx));
    settle(&s, cx);
    assert!(sent_texts(cx).is_empty(), "rien ne part sur un échec");
    paused_after_refusal(&s, cx, &id, &["Un.", "Deux."], Some(&tmp));
    // Ni la vérification de la tâche, ni un redémarrage ne la font partir.
    turn_ends(&s, cx, &id);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(queued(&s, cx, &id).len(), 2);
    // Nouvel essai explicite : il part devant, une seule fois, puis la file reste suspendue.
    act(&s, cx, |s, cx| s.send_queued_now(&id, &ids[1], cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["Deux."]);
    assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Un."]);
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["Deux.", "Un."]);
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
    assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
}

// Revue : « Reprendre », la levée de la suspension refusée (les écritures suivantes passent).
// Avant : la file, suspendue sur échec par ce refus, partait quand même au repos.
#[gpui_kit::test]
async fn reprise_refusee_ne_fait_rien_partir(cx: &mut TestAppContext) {
    for running in [false, true] {
        let (s, id) = idle_task(cx).await;
        queue_during_turn(&s, cx, &id, &["Un."]);
        act(&s, cx, |s, cx| s.hold_queue(&id, cx));
        if !running {
            turn_ends(&s, cx, &id);
        }
        let stops_before = stops(cx);
        storage(cx).set_failing_deletes(StoreName::Holds, Some("disque plein"));
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert!(sent_texts(cx).is_empty(), "running: {running}");
        assert_eq!(stops(cx), stops_before);
        paused_after_refusal(&s, cx, &id, &["Un."], None);
        storage(cx).set_failing_deletes(StoreName::Holds, None);
        if running {
            turn_ends(&s, cx, &id);
            assert!(sent_texts(cx).is_empty(), "la fin du tour ne lève pas la suspension");
        }
        // Reprise explicite, stockage rétabli : il part une fois.
        act(&s, cx, |s, cx| s.resume_queue(&id, cx));
        settle(&s, cx);
        assert_eq!(sent_texts(cx), ["Un."], "running: {running}");
        assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
        assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
    }
}

/// Le message `key` de la file de `id` porte (en mémoire et sur disque) l'exemption `after_stop`.
fn exempt(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, key: &str) {
    let done = act(s, cx, |s, cx| {
        s.change_queue(id, cx, |q| {
            let mut q = q.clone();
            for m in q.items.iter_mut().filter(|m| m.id == key) {
                m.after_stop = true;
            }
            q
        })
    });
    assert!(done.is_ok());
    assert!(exempt_on_disk(cx));
}

// Revue P1 : file démarrée puis suspendue sur échec ; le lien tombe, « Envoyer maintenant » est
// demandé hors connexion (rien ne part), une exemption `after_stop` est écrite, puis une autre
// fenêtre archive la session. Avant : `archived_hold` laissait telle quelle une file en échec, et
// la reprise de la reconnexion envoyait le message prioritaire depuis la session archivée.
// Maintenant : « échec » reste, priorité et exemption sont retirées (mémoire et disque) ; rien ne
// part avant « Reprendre », puis chaque message part une fois, sans doublon après redémarrage.
#[gpui_kit::test]
async fn archivee_pendant_la_coupure_retire_la_priorite_d_une_file_en_echec(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    act(&s, cx, |s, cx| s.hold_failed_stop(&id, cx));
    // « Envoyer maintenant » pendant le tour (il partirait à sa fin, devant l'échec), puis le lien
    // tombe avant cette fin ; la coupure dure (pas de relance automatique) jusqu'à la reconnexion.
    act(&s, cx, |s, cx| {
        s.send_queued_now(&id, &ids[1], cx);
        s.disconnect(cx);
    });
    settle(&s, cx);
    assert!(!read(&s, cx, |s| s.connected));
    exempt(&s, cx, &id, &ids[0]);
    assert!(sent_texts(cx).is_empty(), "hors connexion, rien ne part");
    assert_eq!(urgent(&s, cx, &id), Some(ids[1].clone()), "priorité gardée pendant la coupure : {:?}", errors(cx));
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    durable_sessions(cx, &id, true);
    connect(&s, cx).await;
    settle(&s, cx);
    assert!(read(&s, cx, |s| crate::catalog::is_archived(&s.catalog, &id)));
    assert!(sent_texts(cx).is_empty(), "parti depuis une session archivée");
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "l'échec n'est pas adouci");
    assert_eq!(table_hold(cx, &id), Some(json!("failed")));
    assert_eq!(urgent(&s, cx, &id), None, "la priorité est retirée");
    assert!(!queued(&s, cx, &id).iter().any(|m| m.after_stop), "l'exemption est retirée");
    assert!(!exempt_on_disk(cx), "l'exemption est retirée sur disque");
    // Toujours archivée à la reconnexion suivante : rien ne part.
    reconnect(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(queued(&s, cx, &id).len(), 2);
    // Reprise explicite : chaque message part une fois.
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    let mut sent = sent_texts(cx);
    sent.sort();
    assert_eq!(sent, ["Deux.", "Un."]);
    reconnect(&s, cx).await;
    let s = restart_with_catalog(&s, cx).await;
    assert_eq!(sent_texts(cx).len(), 2, "doublon");
    assert!(queued(&s, cx, &id).is_empty());
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
    assert!(storage(cx).all(StoreName::Holds).unwrap().is_empty());
}

// Revue P1, chemin en direct : l'archivage annoncé par le harness sur une file en échec qui porte
// une priorité. Rien ne part à la fin du tour ni à la reconnexion ; seule la reprise explicite
// envoie, une fois. (`hold_queue` pose « arrêtée », comme un Stop : aucune exemption ne reste.)
#[gpui_kit::test]
async fn archivee_en_direct_retire_la_priorite_d_une_file_en_echec(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let ids = queue_during_turn(&s, cx, &id, &["Un.", "Deux."]);
    act(&s, cx, |s, cx| s.hold_failed_stop(&id, cx));
    exempt(&s, cx, &id, &ids[0]);
    // La priorité de « Envoyer maintenant » (la file est en mémoire seulement).
    act(&s, cx, |s, _| s.queues.get_mut(&id).unwrap().urgent = Some(ids[1].clone()));
    act(&s, cx, |s, cx| {
        s.on_update(Update::SessionMetadataChanged { task_id: id.clone(), seq: 99, title: None, archived: Some(true) }, cx)
    });
    settle(&s, cx);
    assert!(read(&s, cx, |s| crate::catalog::is_archived(&s.catalog, &id)));
    assert_eq!(urgent(&s, cx, &id), None, "la priorité est retirée");
    assert!(hold(&s, cx, &id).is_some());
    assert!(!exempt_on_disk(cx));
    turn_ends(&s, cx, &id);
    assert!(sent_texts(cx).is_empty(), "parti depuis une session archivée");
    durable_sessions(cx, &id, true);
    reconnect(&s, cx).await;
    assert!(sent_texts(cx).is_empty(), "parti à la reconnexion");
    act(&s, cx, |s, cx| s.resume_queue(&id, cx));
    settle(&s, cx);
    let mut sent = sent_texts(cx);
    sent.sort();
    assert_eq!(sent, ["Deux.", "Un."]);
    assert!(storage(cx).all(StoreName::Queue).unwrap().is_empty());
}

// Une file dont le seul message est incertain, la session archivée pendant la coupure : il n'est
// ni renvoyé seul à la reconnexion ni effacé ; « Renvoyer » le fait partir sous la même clé, une fois.
#[gpui_kit::test]
async fn archivee_pendant_la_coupure_avec_un_message_incertain(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let m = mock(cx);
    let lost: Override = Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_send".to_string()) }));
    m.set_override("harness_send", Some(lost));
    m.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Err("journal illisible".to_string()) }))));
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Une fois."), cx)));
    settle(&s, cx);
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Uncertain);
    durable_sessions(cx, &id, true);
    reconnect(&s, cx).await;
    assert!(read(&s, cx, |s| crate::catalog::is_archived(&s.catalog, &id)));
    assert_eq!(m.calls_to("harness_send").len(), 1);
    assert_eq!(queued(&s, cx, &id)[0].state, QueueState::Uncertain);
    m.set_override("harness_send", None);
    m.set_override("harness_journal", None);
    let key = queued(&s, cx, &id)[0].id.clone();
    act(&s, cx, |s, cx| s.send_queued_now(&id, &key, cx));
    settle(&s, cx);
    let calls = m.calls_to("harness_send");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["idempotencyKey"], calls[0]["idempotencyKey"]);
    reconnect(&s, cx).await;
    assert_eq!(m.calls_to("harness_send").len(), 2, "doublon");
}

/// US43 · T219 : demandes d'action d'un client MCP fictif, en mémoire, sur harness simulé et
/// horloge simulée. Demande dupliquée ou modifiée, décision expirée, tour attendu différent du
/// tour réel, révocation avant l'arrêt, accusé perdu : un effet au plus, jamais de bascule vers
/// une autre action, jamais de renvoi seul.
mod external_requests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use inser_core::control_mcp::{
        ActionKind, Category, Channel, ClientId, Clock, ControlMcp, DecideError, GrantDuration, GrantRequest, ObservedTurn, RequestId, RequestRefusal,
        RequestState, UNAUTHORIZED,
    };

    use super::*;
    use crate::harness::mock::{MockSteering, SteerReply};
    use crate::settings::mcp::control::{set_test_observation, snapshot_with_observations};

    /// US90 · l'origine d'une demande approuvée voyage avec son message jusqu'au fil.
    mod origin;

    const REPO: &str = "C:/Projets/inser";
    const T0: i64 = 1_800_000_000_000;
    const GUIDE: &str = "garde l’API publique";

    struct Manual(AtomicI64);

    impl Clock for Manual {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn publish(server: &ControlMcp, s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
        let snap = s.read_with(cx, snapshot_with_observations);
        server.publish(snap);
    }

    fn call(ch: &mut Channel, method: &str, params: Value) -> Value {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        serde_json::from_str(&ch.handle_line(&line).expect("réponse")).unwrap()
    }

    fn tool(ch: &mut Channel, name: &str, args: Value) -> Value {
        call(ch, "tools/call", json!({ "name": name, "arguments": args }))
    }

    fn receipt(r: &Value) -> Value {
        assert_eq!(r["result"]["isError"], json!(false), "{r}");
        r["result"]["structuredContent"].clone()
    }

    fn refusal(r: &Value) -> String {
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        r["result"]["structuredContent"]["error"].as_str().unwrap().to_string()
    }

    fn request_id(r: &Value) -> RequestId {
        RequestId::from_raw(receipt(r)["request"].as_str().expect("reçu"))
    }

    fn status(ch: &mut Channel, id: &RequestId) -> Value {
        receipt(&tool(ch, "get_request_status", json!({ "request": id.as_str() })))
    }

    /// Le serveur d'Inser, allumé sur l'état du store, et un client « X » qui lit le projet et
    /// peut proposer `rights` (plafond 3 chacun).
    fn server_with(s: &Entity<AgentsStore>, cx: &mut TestAppContext, rights: &[ActionKind]) -> (Arc<ControlMcp>, Arc<Manual>, ClientId, Channel) {
        let clock = Arc::new(Manual(AtomicI64::new(T0)));
        let server = Arc::new(ControlMcp::with_clock(clock.clone(), [9u8; 32]));
        publish(&server, s, cx);
        server.set_enabled(true);
        let project = crate::catalog::folder_key(REPO);
        let x = server
            .grant(GrantRequest {
                name: "X".into(),
                projects: [project.clone()].into(),
                categories: [Category::Projects, Category::Sessions].into(),
                duration: GrantDuration::UntilClose,
            })
            .expect("autorisé");
        for r in rights {
            server.set_action_right(&x, &project, *r, Some(3)).expect("droit");
        }
        let mut ch = server.channel(&x);
        assert!(call(&mut ch, "initialize", json!({}))["result"].is_object());
        (server, clock, x, ch)
    }

    fn project_id(ch: &mut Channel) -> String {
        receipt(&tool(ch, "list_projects", json!({})))["projects"][0]["id"].as_str().unwrap().to_string()
    }

    fn session_id(ch: &mut Channel, state: &str) -> String {
        let page = receipt(&tool(ch, "list_sessions", json!({})));
        page["sessions"].as_array().unwrap().iter().find(|s| s["state"] == state).expect("session")["id"].as_str().unwrap().to_string()
    }

    fn stop_args(ch: &mut Channel, session: &str, key: &str) -> Value {
        let status = receipt(&tool(ch, "get_session_status", json!({ "session": session })));
        assert_eq!(status["turn"], 2);
        assert!(status["stopTarget"].as_str().is_some_and(|s| !s.is_empty()), "{status}");
        json!({ "requestKey": key, "session": session, "turn": 2, "stopTarget": status["stopTarget"] })
    }

    fn targeted_call(id: &str) -> Value {
        json!({ "taskId": id, "expectedCreated": 10, "expectedCreatedMs": T0, "expectedTurn": 2, "expectedStartedSeq": 23 })
    }

    #[test]
    fn us90_arret_seule_l_annonce_exacte_de_l_hote_ecrivain_compte() {
        for bash in [false, true] {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.bash = bash;
            let version = if bash { "orcharness-bash" } else { "orcharness-kernel" };
            for protocol in [Value::Null, json!(true), json!("1"), json!(1.0), json!(2), json!(1)] {
                let status: HarnessStatus = serde_json::from_value(json!({
                    "available":true, "version":version, "rpcProtocol":4, "stopTurnProtocol":protocol
                })).unwrap();
                s.session_protocols = SessionProtocols::from_status(&status);
                s.harness_methods = None;
                let offered = protocol.as_u64() == Some(1);
                assert_eq!(s.targeted_stop_offered(), bash && offered);
                s.harness_methods = Some(["harness_stop".into()].into());
                assert_eq!(s.targeted_stop_offered(), bash && offered);
                s.harness_methods.as_mut().unwrap().insert("harness_stop_turn".into());
                assert_eq!(s.targeted_stop_offered(), offered);
                assert_eq!(s.harness_offers("harness_stop_turn"), offered);
            }
            s.service_link = Some(inser_core::harness::service::Connection {
                generation: 1, cursor: 3, writer: false, interrupted: false, uncertain: 0,
            });
            assert!(!s.targeted_stop_offered());
            s.service_link = None;
            s.rpc_protocol = Some(2);
            assert!(!s.targeted_stop_offered());
            s.rpc_protocol = Some(4);
            s.rt.switching = true;
            assert!(!s.targeted_stop_offered());
            s.rt.switching = false;
            s.connected = false;
            assert!(!s.targeted_stop_offered());
        }
    }

    /// Admet ce qui est approuvé, sans faire finir le tour simulé.
    async fn admit(server: &Arc<ControlMcp>, s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
        let t = act(s, cx, |s, cx| s.admit_external(server, cx));
        cx.run_until_parked();
        t.await;
        cx.run_until_parked();
    }

    /// Créations, envois, guidages et arrêts reçus par le harness simulé.
    fn effects(cx: &mut TestAppContext) -> (usize, usize, usize, usize) {
        let m = mock(cx);
        let stops = m.calls_to("harness_stop").len() + m.calls_to("harness_interrupt").len() + m.calls_to("harness_stop_turn").len();
        (m.calls_to("harness_start").len(), m.calls_to("harness_send").len(), m.calls_to("harness_steer").len(), stops)
    }

    /// Une session Codex dont le tour 2 travaille ; guidage simulé selon `reply`.
    async fn running_turn(cx: &mut TestAppContext, reply: SteerReply) -> (Entity<AgentsStore>, String) {
        let s = fresh_with(cx, MockOptions { seed: Some(7), steering: Some(MockSteering { reply, ..MockSteering::default() }), ..MockOptions::instant() });
        connect(&s, cx).await;
        let task = NewTask {
            repo: Some(REPO.into()),
            engine: "codex".into(),
            placement: Some(Placement::Folder),
            mode: Some(PermissionMode::Auto),
            consigne: "Tour 1.".into(),
            ..Default::default()
        };
        let t = act(&s, cx, |s, cx| s.start_task(task, cx));
        cx.run_until_parked();
        let id = t.await.expect("démarrée");
        settle(&s, cx);
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Tour 2."), cx)));
        cx.run_until_parked();
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(2), "le tour 2 travaille");
        act(&s, cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.session_protocols.stop_turn_protocol = Some(1);
            s.harness_methods.get_or_insert_with(Default::default).insert("harness_stop_turn".into());
            s.tasks.get_mut(&id).unwrap().isolation = Some(Isolation::Kernel);
            let proof = ObservedTurn { created_seq: 10, created_ms: T0, turn: 2, started_seq: 23, generation: s.connection_generation() };
            set_test_observation(s, &id, proof, cx);
        });
        (s, id)
    }

    // SC-043 et AC-43.1 : trois créations identiques, une version modifiée refusée, une seule
    // décision locale, un seul départ, la provenance connue ; répétée après l'effet, la demande
    // rend le reçu connu sans rien relancer.
    #[gpui_kit::test]
    async fn sc_043_trois_creations_identiques_un_seul_depart(cx: &mut TestAppContext) {
        let (s, _) = idle_task(cx).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::CreateSession]);
        let project = project_id(&mut ch);
        mock(cx).clear_calls();
        let args = json!({ "requestKey": "k-1", "project": project, "prompt": "Crée le test synthétique." });
        let ids: Vec<RequestId> = (0..3).map(|_| request_id(&tool(&mut ch, "create_session", args.clone()))).collect();
        assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
        let changed = tool(&mut ch, "create_session", json!({ "requestKey": "k-1", "project": project, "prompt": "Autre." }));
        assert_eq!(refusal(&changed), "key_conflict");
        admit(&server, &s, cx).await;
        assert_eq!(effects(cx), (0, 0, 0, 0), "rien sans décision locale");

        // L'utilisateur travaille en accès complet : une session proposée de l'extérieur n'en hérite pas.
        cx.update(|cx| crate::defaults::TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_mode(PermissionMode::Full, cx)));
        server.decide(&ids[0], true).expect("approuvée une fois");
        admit(&server, &s, cx).await;
        assert_eq!(effects(cx).0, 1, "un seul départ");
        assert_eq!(mock(cx).calls_to("harness_start")[0]["permissionMode"], "auto", "jamais en accès complet");
        let done = status(&mut ch, &ids[0]);
        assert_eq!(done["status"], "done", "{done}");
        let created = server.requests()[0].result_session.clone().expect("session créée");
        assert!(read(&s, cx, |s| s.tasks.contains_key(&created)));
        assert_eq!(server.origin_of(&created).as_deref(), Some("X"), "provenance");
        assert_eq!(read(&s, cx, |s| s.tasks[&created].repo.clone()), REPO);

        for _ in 0..3 {
            assert_eq!(receipt(&tool(&mut ch, "create_session", args.clone()))["status"], "done");
        }
        admit(&server, &s, cx).await;
        assert_eq!(effects(cx), (1, 0, 0, 0), "aucun second départ");
        assert_eq!(server.requests().len(), 1);
    }

    // SC-043 : un client de lecture seule ne crée, n'envoie, ne guide ni n'arrête rien.
    #[gpui_kit::test]
    async fn sc_043_lecture_seule_sans_aucun_effet(cx: &mut TestAppContext) {
        let (s, _) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[]);
        let project = project_id(&mut ch);
        let session = session_id(&mut ch, "running");
        mock(cx).clear_calls();
        for (name, args) in [
            ("create_session", json!({ "requestKey": "k", "project": project, "prompt": "x" })),
            ("send_message", json!({ "requestKey": "k", "session": session, "text": "x" })),
            ("guide_turn", json!({ "requestKey": "k", "session": session, "turn": 2, "text": GUIDE })),
            ("stop_turn", json!({ "requestKey": "k", "session": session, "turn": 2 })),
        ] {
            let r = tool(&mut ch, name, args);
            assert_eq!(r["error"]["data"]["reason"], "read_only", "{name} {r}");
        }
        admit(&server, &s, cx).await;
        assert_eq!(effects(cx), (0, 0, 0, 0));
        assert!(server.requests().is_empty());
    }

    // AC-43.1 : le guidage approuvé vise le seul tour observé, par « Guider ce tour » ; réglé
    // à l'accusé ; répété, il n'injecte rien de plus.
    #[gpui_kit::test]
    async fn ac_43_1_guidage_du_tour_observe_apres_accord(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::GuideTurn]);
        let session = session_id(&mut ch, "running");
        assert_eq!(receipt(&tool(&mut ch, "get_session_status", json!({ "session": session })))["turn"], 2);
        let args = json!({ "requestKey": "g-2", "session": session, "turn": 2, "text": GUIDE });
        let rid = request_id(&tool(&mut ch, "guide_turn", args.clone()));
        mock(cx).clear_calls();
        server.decide(&rid, true).unwrap();
        admit(&server, &s, cx).await;
        assert_eq!(mock(cx).calls_to("harness_steer"), [json!({ "taskId": id, "expectedTurn": 2, "text": GUIDE })]);
        act(&s, cx, |s, cx| s.reconcile_external(&server, cx));
        assert_eq!(status(&mut ch, &rid)["status"], "done");
        assert_eq!(effects(cx), (0, 0, 1, 0), "une consigne, aucun arrêt ni envoi");
        assert_eq!(receipt(&tool(&mut ch, "guide_turn", args))["status"], "done");
        admit(&server, &s, cx).await;
        assert_eq!(mock(cx).steered().len(), 1, "aucune seconde injection");
    }

    // AC-43.2 / T219 : le tour attendu n'est plus le tour réel au moment de l'effet (fini après
    // l'accord) : refus précis, rien n'est guidé, arrêté ni envoyé à la place.
    #[gpui_kit::test]
    async fn ac_43_2_tour_fini_apres_accord_refuse_sans_bascule(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::GuideTurn, ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let mut args = stop_args(&mut ch, &session, "s-1");
        args["turn"] = json!(1);
        let wrong = tool(&mut ch, "stop_turn", args);
        assert_eq!(refusal(&wrong), "turn_changed", "le tour 1 n'est plus celui qui travaille");
        let rid = request_id(&tool(&mut ch, "guide_turn", json!({ "requestKey": "g-2", "session": session, "turn": 2, "text": GUIDE })));
        server.decide(&rid, true).unwrap();
        // Le tour 2 finit entre l'accord et l'effet (l'instantané n'est pas encore republié).
        act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Idle);
        mock(cx).clear_calls();
        admit(&server, &s, cx).await;
        let st = status(&mut ch, &rid);
        assert_eq!((st["status"].as_str(), st["reason"].as_str()), (Some("refused"), Some("turn_changed")), "{st}");
        assert_eq!(effects(cx), (0, 0, 0, 0), "aucune bascule vers une autre action");
        assert_eq!(server.clients()[0].rights.iter().map(|r| r.used).sum::<u32>(), 0, "la place revient : rien n'a eu lieu");
    }

    // AC-43.3 : révoquer avant l'arrêt : la demande approuvée et celle en attente expirent,
    // rien n'est arrêté ni guidé, le reçu reste lisible au bureau, plus rien côté client.
    #[gpui_kit::test]
    async fn ac_43_3_revocation_avant_l_arret(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, x, mut ch) = server_with(&s, cx, &[ActionKind::GuideTurn, ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &session, "s-2");
        let stop = request_id(&tool(&mut ch, "stop_turn", args));
        let guide = request_id(&tool(&mut ch, "guide_turn", json!({ "requestKey": "g-2", "session": session, "turn": 2, "text": GUIDE })));
        server.decide(&stop, true).unwrap();
        mock(cx).clear_calls();
        assert!(server.revoke(&x));
        admit(&server, &s, cx).await;
        assert_eq!(effects(cx), (0, 0, 0, 0));
        let states: Vec<RequestState> = server.requests().iter().map(|r| r.state).collect();
        assert_eq!(states, [RequestState::Refused(RequestRefusal::Revoked); 2]);
        assert!(matches!(server.decide(&guide, true), Err(DecideError::NotPending(_))));
        let r = tool(&mut ch, "get_request_status", json!({ "request": stop.as_str() }));
        assert_eq!(r["error"]["code"], UNAUTHORIZED);
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(2), "le tour continue");
    }

    // T219 : une décision trop tardive : la demande a expiré (horloge simulée), rien n'est
    // envoyé ; une nouvelle demande approuvée passe par la file locale, une fois.
    #[gpui_kit::test]
    async fn decision_expiree_puis_envoi_par_la_file(cx: &mut TestAppContext) {
        let (s, id) = idle_task(cx).await;
        let (server, clock, _, mut ch) = server_with(&s, cx, &[ActionKind::SendMessage]);
        let session = session_id(&mut ch, "idle");
        let late = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "m-1", "session": session, "text": "Trop tard." })));
        clock.0.fetch_add(inser_core::control_mcp::REQUEST_TTL_MS, Ordering::SeqCst);
        assert_eq!(server.decide(&late, true).unwrap_err(), DecideError::NotPending(RequestState::Refused(RequestRefusal::Expired)));
        mock(cx).clear_calls();
        admit(&server, &s, cx).await;
        assert!(sent_texts(cx).is_empty());
        assert_eq!(status(&mut ch, &late)["reason"], "expired");

        let ok = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "m-2", "session": session, "text": "À temps." })));
        server.decide(&ok, true).unwrap();
        admit(&server, &s, cx).await;
        assert_eq!(sent_texts(cx), ["À temps."]);
        assert_eq!(status(&mut ch, &ok)["status"], "done");
        assert!(queued(&s, cx, &id).is_empty());
    }

    // AC-43.3 : accusé perdu (le harness ne confirme pas la consigne) : la demande reste
    // « indéterminée », la même demande rend ce reçu, rien n'est renvoyé.
    #[gpui_kit::test]
    async fn ac_43_3_accuse_perdu_jamais_renvoye(cx: &mut TestAppContext) {
        let (s, _) = running_turn(cx, SteerReply::Status(SteerStatus::Uncertain)).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::GuideTurn]);
        let session = session_id(&mut ch, "running");
        let args = json!({ "requestKey": "g-2", "session": session, "turn": 2, "text": GUIDE });
        let rid = request_id(&tool(&mut ch, "guide_turn", args.clone()));
        server.decide(&rid, true).unwrap();
        mock(cx).clear_calls();
        admit(&server, &s, cx).await;
        act(&s, cx, |s, cx| s.reconcile_external(&server, cx));
        assert_eq!(status(&mut ch, &rid)["status"], "indeterminate");
        for _ in 0..2 {
            assert_eq!(receipt(&tool(&mut ch, "guide_turn", args.clone()))["status"], "indeterminate");
            admit(&server, &s, cx).await;
        }
        assert_eq!(effects(cx), (0, 0, 1, 0), "une seule tentative, jamais rejouée");
    }

    #[gpui_kit::test]
    async fn us43_arret_sans_reponse_ne_confirme_pas_un_effet(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &session, "stop-unanswered");
        let rid = request_id(&tool(&mut ch, "stop_turn", args.clone()));
        server.decide(&rid, true).unwrap();
        let m = mock(cx);
        m.clear_calls();
        m.set_override("harness_stop_turn", Some(Arc::new(|_, _| Box::pin(async { Err("réponse perdue".into()) }))));
        admit(&server, &s, cx).await;
        assert_eq!(receipt(&tool(&mut ch, "stop_turn", args))["status"], "indeterminate");
        admit(&server, &s, cx).await;
        assert_eq!(m.calls_to("harness_stop_turn"), [targeted_call(&id)]);
        assert!(m.calls_to("harness_stop").is_empty());
        assert!(m.calls_to("harness_interrupt").is_empty());
    }

    #[gpui_kit::test]
    async fn us43_arret_refuse_n_interrompt_pas_une_autre_operation(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &session, "stop-incapable");
        let rid = request_id(&tool(&mut ch, "stop_turn", args.clone()));
        server.decide(&rid, true).unwrap();
        let m = mock(cx);
        m.clear_calls();
        m.set_override("harness_stop_turn", Some(Arc::new(|_, _| Box::pin(async { Err("unknown method: harness_stop_turn".into()) }))));
        admit(&server, &s, cx).await;
        let refused = receipt(&tool(&mut ch, "stop_turn", args));
        assert_eq!(refused["status"], "refused");
        assert_eq!(refused["reason"], "not_supported");
        assert_eq!(m.calls_to("harness_stop_turn"), [targeted_call(&id)]);
        assert!(m.calls_to("harness_stop").is_empty());
        assert!(m.calls_to("harness_interrupt").is_empty());
    }

    #[gpui_kit::test]
    async fn us43_arret_confirme_par_le_moteur_une_fois(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &session, "stop-once");
        let rid = request_id(&tool(&mut ch, "stop_turn", args.clone()));
        server.decide(&rid, true).unwrap();
        let m = mock(cx);
        m.clear_calls();
        // Le prochain tour peut démarrer avant que la réponse du précédent arrive.
        // L'accord du client ne met en pause ni cet envoi ni sa file.
        let (release, response) = futures::channel::oneshot::channel();
        let response = std::sync::Mutex::new(Some(response));
        m.set_override("harness_stop_turn", Some(Arc::new(move |_, _| {
            let reply = response.lock().unwrap().take().expect("un seul arrêt");
            Box::pin(async move { reply.await.unwrap(); Ok(json!(true)) })
        })));
        let pending = act(&s, cx, |s, cx| s.admit_external(&server, cx));
        cx.run_until_parked();
        assert_eq!(m.calls_to("harness_stop_turn"), [targeted_call(&id)]);
        m.settle();
        cx.run_until_parked();
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Tour 3."), cx)));
        cx.run_until_parked();
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(3));
        queue_during_turn(&s, cx, &id, &["Après le tour 3."]);
        let before = read(&s, cx, |s| s.queues[&id].clone());
        let held = table_hold(cx, &id);
        release.send(()).unwrap();
        cx.run_until_parked();
        pending.await;
        assert_eq!(receipt(&tool(&mut ch, "stop_turn", args))["status"], "done");
        admit(&server, &s, cx).await;
        assert_eq!(m.calls_to("harness_stop_turn"), [targeted_call(&id)]);
        assert!(m.calls_to("harness_stop").is_empty());
        assert!(m.calls_to("harness_interrupt").is_empty());
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(3));
        assert_eq!(read(&s, cx, |s| s.queues[&id].clone()), before);
        assert_eq!(table_hold(cx, &id), held);
        assert_eq!(m.calls_to("harness_send").len(), 1);
    }

    #[gpui_kit::test]
    async fn us90_arret_bash_tour_deja_remplace_file_inchangee(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        queue_during_turn(&s, cx, &id, &["À garder."]);
        let before = read(&s, cx, |s| s.queues[&id].clone());
        let held = table_hold(cx, &id);
        act(&s, cx, |s, cx| {
            s.bash = true;
            s.harness_methods = None;
            s.tasks.get_mut(&id).unwrap().isolation = None;
            let proof = ObservedTurn { created_seq: 10, created_ms: T0, turn: 2, started_seq: 23, generation: s.connection_generation() };
            set_test_observation(s, &id, proof, cx);
        });
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &session, "stop-race");
        let rid = request_id(&tool(&mut ch, "stop_turn", args.clone()));
        server.decide(&rid, true).unwrap();
        let m = mock(cx);
        m.clear_calls();
        m.set_override("harness_stop_turn", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(false)) }))));
        admit(&server, &s, cx).await;
        let refused = receipt(&tool(&mut ch, "stop_turn", args));
        assert_eq!(refused["status"], "refused");
        assert_eq!(refused["reason"], "turn_changed");
        assert_eq!(server.clients()[0].rights[0].used, 0);
        assert_eq!(m.calls_to("harness_stop_turn"), [targeted_call(&id)]);
        assert_eq!(effects(cx), (0, 0, 0, 1));
        assert_eq!(read(&s, cx, |s| s.queues[&id].clone()), before);
        assert_eq!(table_hold(cx, &id), held);
        assert!(!read(&s, cx, |s| s.stopping_turn(&id)));
    }

    #[gpui_kit::test]
    async fn us90_arret_refuse_si_la_preuve_ou_l_offre_a_change_apres_accord(cx: &mut TestAppContext) {
        let (s, id) = running_turn(cx, SteerReply::Natural).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::StopTurn]);
        let session = session_id(&mut ch, "running");
        for (i, reason) in ["turn_changed", "not_supported", "turn_changed"].into_iter().enumerate() {
            let args = stop_args(&mut ch, &session, &format!("stale-{i}"));
            let rid = request_id(&tool(&mut ch, "stop_turn", args));
            server.decide(&rid, true).unwrap();
            act(&s, cx, |s, cx| {
                match i {
                    0 => {
                        let proof = ObservedTurn { created_seq: 11, created_ms: T0, turn: 2, started_seq: 24, generation: s.connection_generation() };
                        set_test_observation(s, &id, proof, cx);
                    }
                    1 => s.session_protocols.stop_turn_protocol = None,
                    _ => s.rt.generation += 1,
                }
            });
            mock(cx).clear_calls();
            admit(&server, &s, cx).await;
            let outcome = status(&mut ch, &rid);
            assert_eq!(outcome["status"], "refused");
            assert_eq!(outcome["reason"], reason);
            assert_eq!(effects(cx), (0, 0, 0, 0));
            assert_eq!(server.clients()[0].rights[0].used, 0);
            act(&s, cx, |s, _| s.session_protocols.stop_turn_protocol = Some(1));
        }
    }

    #[gpui_kit::test]
    async fn us43_changement_de_profil_meme_dossier_aucun_recu_ou_texte_partage(cx: &mut TestAppContext) {
        use crate::settings::mcp::control::install_publisher;
        let (s, _) = idle_task(cx).await;
        let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::CreateSession]);
        cx.update(|cx| {
            AgentsStore::set_global(cx, s.clone());
            install_publisher(server.clone(), cx);
        });
        let project = project_id(&mut ch);
        let args = json!({ "requestKey": "profil-a", "project": project, "prompt": "demande réservée à A" });
        let rid = request_id(&tool(&mut ch, "create_session", args));
        assert_eq!(server.requests().len(), 1);
        act(&s, cx, |s, cx| {
            s.rpc_protocol = Some(if s.rpc_protocol == Some(1) { 3 } else { 1 });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!server.enabled());
        assert!(server.clients().is_empty());
        assert!(server.requests().is_empty(), "les demandes et leur texte restent propres au profil");
        assert!(server.decide(&rid, true).is_err());
        server.set_enabled(true);
        assert!(server.enabled() && server.requests().is_empty());
    }
}
