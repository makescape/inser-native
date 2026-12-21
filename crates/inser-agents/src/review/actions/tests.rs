//! `actions.test.ts` et la partie store de `deliver.test.ts`, sur le harness simulé instantané.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui_kit::{Entity, TestAppContext};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::*;
use crate::harness::mock::MockOptions;
use crate::harness::{Placement, TaskState};
use crate::review::test_env::*;

fn actions(cx: &mut TestAppContext) -> Entity<ReviewActions> {
    cx.update(ReviewActions::global)
}

fn slot(cx: &mut TestAppContext, id: &str) -> ActionSlot {
    let a = actions(cx);
    a.read_with(cx, |a, _| a.slot(id).clone())
}

fn open(cx: &mut TestAppContext, id: &str, ask: Ask) {
    let a = actions(cx);
    a.update(cx, |a, cx| a.open(id, ask, cx));
}

async fn confirm(cx: &mut TestAppContext, id: &str) {
    let a = actions(cx);
    let t = a.update(cx, |a, cx| a.confirm(id, cx));
    wait(t, cx).await;
}

async fn load(cx: &mut TestAppContext, id: &str) {
    let a = actions(cx);
    let t = a.update(cx, |a, cx| a.load(id, cx));
    wait(t, cx).await;
}

fn changes(store: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> crate::harness::Changes {
    read(store, cx, |s| s.changes[id].data().cloned()).expect("changements lus")
}

fn publish() -> Ask {
    Ask::Publish { branch: String::new(), message: String::new(), allow_tainted: false }
}

fn on_flags() -> MockOptions {
    MockOptions {
        flags_file: Some(BTreeMap::from([("changes.publish".into(), true), ("changes.rebase".into(), true)])),
        ..options()
    }
}

/// « appliquer : rien ne part avant la confirmation ; la réponse du harness est annoncée »
#[gpui_kit::test]
async fn appliquer(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    load(cx, &id).await;
    let sl = slot(cx, &id);
    assert_eq!((sl.workspace, sl.checkpoints.clone()), (Some(Workspace::Worktree), Some(vec![1])));
    let calls = wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r);
    open(cx, &id, Ask::Apply);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sl = slot(cx, &id);
    assert_eq!((sl.ask.clone(), sl.error.clone(), sl.acting), (None, None, false));
    let notice = sl.notice.unwrap();
    assert!(notice.ends_with(" to inser without committing.") && (notice.contains("files applied") || notice.contains("file applied")), "{notice}");
    let c = changes(&s, cx, &id);
    assert_eq!(c.applied, c.checkpoint);
}

/// « un refus est montré tel quel, la confirmation reste ouverte pour « Réessayer » »
#[gpui_kit::test]
async fn refus_tel_quel(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/notes", Placement::Folder).await;
    open(cx, &id, Ask::Apply);
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert_eq!(sl.ask, Some(Ask::Apply));
    assert_eq!(sl.error, Some(ActionError { text: "cette session travaille déjà dans son dossier".into(), lost: false }));
    assert_eq!(sl.notice, None);
}

/// « un tour fini depuis l'ouverture : rien ne part, ce qui est montré est relu, il faut reconfirmer »
#[gpui_kit::test]
async fn tour_fini_depuis_l_ouverture(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, Ask::Restore { turn: 0 });
    let t = act(&s, cx, |s, cx| s.send(&id, "Un autre tour.".into(), None, None, cx));
    wait(t, cx).await;
    let calls = wrap(&mock(cx), "harness_restore_checkpoint", |_| {}, |r| r);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(slot(cx, &id).error.unwrap().text.contains("A turn ended"));
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(slot(cx, &id).ask, None);
}

#[gpui_kit::test]
async fn une_derniere_lecture_en_erreur_ou_en_cours_ne_permet_pas_d_appliquer(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let data = changes(&s, cx, &id);
    let calls = wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r);
    open(cx, &id, Ask::Apply);
    for stale in [
        ChangesSlot::Error { error: "lecture refusée".into(), data: Some(data.clone()) },
        ChangesSlot::Loading { data: Some(data.clone()) },
    ] {
        act(&s, cx, |s, _| { s.changes.insert(id.clone(), stale); });
        confirm(cx, &id).await;
        assert!(slot(cx, &id).error.unwrap().text.contains("Reload them"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    let reload = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    wait(reload, cx).await;
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn une_base_modifiee_hors_du_fil_demande_une_nouvelle_confirmation(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let calls = wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r);
    open(cx, &id, Ask::Apply);
    act(&s, cx, |s, _| {
        let Some(ChangesSlot::Ready { data }) = s.changes.get_mut(&id) else { panic!("diff attendu") };
        data.base = "autre".into();
    });
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(slot(cx, &id).error.unwrap().text.contains("before confirming"));
}

#[gpui_kit::test]
async fn un_diff_modifie_au_meme_checkpoint_exige_une_confirmation(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let calls = wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r);
    let before = read(&s, cx, |s| s.changes_revision(&id));
    open(cx, &id, Ask::Apply);
    wrap(&mock(cx), "harness_changes", |_| {}, |r| {
        let mut data = r?;
        data["files"][0]["path"] = json!("autre.rs");
        Ok(data)
    });
    let reload = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    wait(reload, cx).await;
    let after = read(&s, cx, |s| s.changes_revision(&id));
    assert_ne!(before, after);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(slot(cx, &id).error.unwrap().text.contains("before confirming"));
    // La relecture automatique a rendu exactement la même version.
    assert_eq!(read(&s, cx, |s| s.changes_revision(&id)), after);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn sans_lien_ou_sans_tache_la_restauration_ne_ferme_pas_les_terminaux(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let order = Rc::new(RefCell::new(Vec::new()));
    on_release(&s, cx, order.clone(), "terminaux fermés");
    open(cx, &id, Ask::Restore { turn: 0 });
    act(&s, cx, |s, _| s.link = HarnessLink::Lost { reason: "interrompu".into(), attempts: None });
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().text.contains("Reconnect"));
    act(&s, cx, |s, _| {
        s.link = HarnessLink::Ready;
        s.tasks.shift_remove(&id);
    });
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().text.contains("session"));
    assert!(order.borrow().is_empty());
    assert!(mock(cx).calls_to("harness_restore_checkpoint").is_empty());
}

#[gpui_kit::test]
async fn bash_bloque_les_ecritures_meme_si_la_confirmation_etait_deja_ouverte(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, Ask::Restore { turn: 0 });
    act(&s, cx, |s, _| {
        s.bash = true;
        s.rpc_protocol = Some(4);
    });
    let m = mock(cx);
    m.clear_calls();
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().text.contains("read-only"));
    let a = actions(cx);
    a.update(cx, |a, cx| a.cancel(&id, cx));
    open(cx, &id, Ask::Restore { turn: 0 });
    assert!(slot(cx, &id).ask.is_none());
    let read = a.update(cx, |a, cx| a.load(&id, cx));
    wait(read, cx).await;
    assert!(m.calls_to("harness_restore_checkpoint").is_empty());
    assert!(m.calls_to("harness_journal").is_empty());
}

#[gpui_kit::test]
async fn une_question_pendant_la_fermeture_des_terminaux_interrompt_la_restauration(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let (release, wait_for_release) = futures::channel::oneshot::channel::<()>();
    let wait_for_release = RefCell::new(Some(wait_for_release));
    let hook = act(&s, cx, |s, _| s.on_session_release(Rc::new(move |_, cx| {
        let pending = wait_for_release.borrow_mut().take().expect("une fermeture");
        cx.spawn(async move |_| pending.await.expect("terminaux fermés"))
    })));
    open(cx, &id, Ask::Restore { turn: 0 });
    let task = actions(cx).update(cx, |a, cx| a.confirm(&id, cx));
    cx.run_until_parked();
    assert!(slot(cx, &id).acting);
    act(&s, cx, |s, _| {
        s.questions.insert("q".into(), crate::harness::QuestionRequest {
            id: "q".into(), task_id: id.clone(), turn: 1, questions: vec![],
        });
        s.off_session_release(hook);
    });
    release.send(()).unwrap();
    wait(task, cx).await;
    assert!(mock(cx).calls_to("harness_restore_checkpoint").is_empty());
    let sl = slot(cx, &id);
    assert!(!sl.acting && sl.notice.is_none());
    assert!(sl.error.unwrap().text.contains("decision"));
    assert_eq!(sl.ask, Some(Ask::Restore { turn: 0 }));
    act(&s, cx, |s, _| s.questions.clear());
    confirm(cx, &id).await;
    assert_eq!(mock(cx).calls_to("harness_restore_checkpoint").len(), 1);
}

/// « restaurer ferme d'abord les terminaux, rend la sauvegarde ; « Annuler la restauration » la remet »
#[gpui_kit::test]
async fn restaurer_puis_annuler(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let before: Vec<String> = changes(&s, cx, &id).files.iter().map(|f| f.path.clone()).collect();
    let order = Rc::new(RefCell::new(Vec::new()));
    on_release(&s, cx, order.clone(), "terminaux fermés");
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    wrap(&mock(cx), "harness_restore_checkpoint", move |p| log.lock().push(format!("harness {}", p["checkpoint"].as_str().unwrap_or(""))), |r| r);
    open(cx, &id, Ask::Restore { turn: 0 });
    confirm(cx, &id).await;
    order.borrow_mut().extend(seen.lock().drain(..));
    assert_eq!(*order.borrow(), ["terminaux fermés", "harness base"]);
    assert!(slot(cx, &id).notice.unwrap().contains("Folder restored to its state at the start of the session"));
    assert!(changes(&s, cx, &id).files.is_empty());
    let backup = slot(cx, &id).undo.expect("sauvegarde");
    open(cx, &id, Ask::Undo { backup, rebase: false });
    confirm(cx, &id).await;
    assert_eq!(changes(&s, cx, &id).files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), before);
    let sl = slot(cx, &id);
    assert_eq!(sl.undo, None);
    assert!(sl.notice.unwrap().contains("Restore undone"));
}

/// « pendant un tour : refusé sans appel »
#[gpui_kit::test]
async fn pendant_un_tour(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, Ask::Apply);
    act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Running);
    confirm(cx, &id).await;
    assert_eq!(slot(cx, &id).error.unwrap().text, "The agent is working. Wait for the turn to finish.");
}

/// « réponse perdue : l'état est relu avant tout nouvel essai, rien n'est annoncé »
#[gpui_kit::test]
async fn reponse_perdue(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    // Le harness applique, mais la réponse n'arrive pas.
    wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r.and(Err("termorcharness n'a pas répondu à harness_apply_changes".into())));
    act(&s, cx, |s, _| {
        if let Some(crate::store::ChangesSlot::Ready { data }) = s.changes.get_mut(&id) {
            data.applied = None;
        }
    });
    open(cx, &id, Ask::Apply);
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert_eq!((sl.ask.clone(), sl.notice.clone(), sl.rereading), (Some(Ask::Apply), None, false));
    assert_eq!(
        sl.error,
        Some(ActionError {
            text: "Response lost (termorcharness n'a pas répondu à harness_apply_changes). The current state will be refreshed. Check it before trying again.".into(),
            lost: true
        })
    );
    let c = changes(&s, cx, &id);
    assert_eq!(c.applied, c.checkpoint);
}

#[gpui_kit::test]
async fn ouvrir_la_bifurcation_depuis_la_notification_du_fil_detache(cx: &mut TestAppContext) {
    use crate::store::AgentsEvent;
    use crate::toasts::{ToastsStore, activate_toast};

    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    assert!(act(&s, cx, |s, cx| s.detach_session(&id, cx)));
    open(cx, &id, Ask::Fork { turn: 1 });
    let fork = slot(cx, &id).fork_id.unwrap();
    confirm(cx, &id).await;
    let main = Rc::new(std::cell::Cell::new(0));
    let _events = cx.update(|cx| {
        let main = main.clone();
        cx.subscribe(&s, move |_, ev: &AgentsEvent, _| {
            if matches!(ev, AgentsEvent::FocusMain) {
                main.set(main.get() + 1);
            }
        })
    });
    cx.update(|cx| {
        let toast = ToastsStore::global(cx);
        let open = toast.read(cx).items().iter().rev().find(|t| t.action.is_some()).unwrap().id;
        activate_toast(cx, open);
    });
    assert_eq!(main.get(), 1);
    assert!(read(&s, cx, |s| s.is_detached(&id) && s.shown_panes() == [fork]));
}

/// « bifurquer : la copie arrive fermée ; réponse perdue : retrouvée au journal, jamais créée deux fois »
#[gpui_kit::test]
async fn bifurquer_reponse_perdue(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, Ask::Fork { turn: 1 });
    let fork_id = slot(cx, &id).fork_id.expect("id de la copie");
    let m = mock(cx);
    let expected = fork_id.clone();
    let calls = wrap(&m, "harness_fork_task", move |p| assert_eq!(p["forkId"], json!(expected)), |r| r.and(Err("termorcharness n'a pas répondu à harness_fork_task".into())));
    // Le journal du mock ne garde pas les tâches : celui du vrai harness, oui.
    let fid = fork_id.clone();
    m.set_override(
        "harness_journal",
        Some(Arc::new(move |params: Value, m: &crate::harness::mock::MockHarness| {
            if params["kind"] == json!("task.created") && params["taskId"] == json!(fid) {
                let event = json!([{"seq": 9, "tsMs": 0, "taskId": fid, "turn": null, "kind": "task.created", "payload": {"repo": "C:/Projets/inser", "inPlace": false}}]);
                return Box::pin(futures::future::ready(Ok(event)));
            }
            m.real_call("harness_journal", params)
        })),
    );
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let fork = read(&s, cx, |s| s.tasks.get(&fork_id).cloned()).expect("copie adoptée");
    assert_eq!((fork.state, fork.repo.as_str()), (TaskState::Closed, "C:/Projets/inser"));
    let sl = slot(cx, &id);
    assert_eq!((sl.ask, sl.error, sl.fork_id), (None, None, None));
    assert!(sl.notice.unwrap().contains("Session forked at turn 1"));
}

// ---------- deliver.test.ts (store) ----------

/// « publier : rien ne part avant la confirmation ; branche et pull request annoncées après la réponse »
#[gpui_kit::test]
async fn publier(cx: &mut TestAppContext) {
    publication_sur_branche(cx, 4, "orcharness/remise").await;
}

#[gpui_kit::test]
async fn publier_rpc2(cx: &mut TestAppContext) {
    publication_sur_branche(cx, 2, "termorcharness/remise").await;
}

async fn publication_sur_branche(cx: &mut TestAppContext, rpc: u32, branch: &str) {
    let s = fresh_with(cx, MockOptions { rpc_protocol: Some(rpc), ..on_flags() });
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let t = id.clone();
    let calls = wrap(
        &mock(cx),
        "harness_publish_changes",
        move |p| {
            assert_eq!(p["taskId"], json!(t));
            assert_eq!(p["branch"], json!("remise"));
            assert!(p.get("message").is_none_or(Value::is_null));
            assert_eq!(p["allowTainted"], json!(false));
        },
        |r| r,
    );
    open(cx, &id, publish());
    let a = actions(cx);
    a.update(cx, |a, cx| a.edit(&id, Some("remise".into()), None, cx));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sl = slot(cx, &id);
    assert_eq!((sl.ask.clone(), sl.error.clone()), (None, None));
    let notice = sl.notice.unwrap();
    assert!(notice.starts_with(&format!("Published to {branch}, ")) && notice.ends_with('.'), "{notice}");
    let url = sl.link.unwrap().1;
    assert!(url.starts_with("https://github.com/exemple/inser/pull/"), "{url}");
    assert_eq!(sl.published.unwrap().payload["branch"], json!(branch));
    // La même branche : US15, refusée avant tout appel (aucun second commit ni push), « Réessayer ».
    open(cx, &id, Ask::Publish { branch: "remise".into(), message: String::new(), allow_tainted: false });
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sl = slot(cx, &id);
    assert!(sl.error.unwrap().text.contains(&format!("already published {branch}")));
    assert!(matches!(sl.ask, Some(Ask::Publish { allow_tainted: false, .. })));
}

/// « session contaminée : le refus devient « Publier quand même », un second clic l'envoie »
#[gpui_kit::test]
async fn session_contaminee(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/termorcharness", Placement::Worktree).await;
    open(cx, &id, publish());
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert!(matches!(sl.ask, Some(Ask::Publish { allow_tainted: true, .. })));
    assert!(sl.error.unwrap().text.ends_with("publish anyway. The log will record your decision."));
    assert_eq!(sl.notice, None);
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert_eq!(sl.ask, None);
    assert!(sl.notice.unwrap().contains("This session may have seen a secret. You chose to publish it."));
}

/// « drapeau éteint : le harness refuse, le refus est montré tel quel »
#[gpui_kit::test]
async fn drapeau_eteint(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { flags_file: Some(BTreeMap::new()), ..options() });
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, publish());
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().text.contains("active le flag changes.publish"));
}

/// « rebaser : terminaux fermés d'abord, puis la reprise et « Annuler le rebase » »
#[gpui_kit::test]
async fn rebaser(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let order = Rc::new(RefCell::new(Vec::new()));
    on_release(&s, cx, order.clone(), "fermés");
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    wrap(&mock(cx), "harness_rebase_task", move |_| log.lock().push("harness_rebase_task".into()), |r| r);
    open(cx, &id, Ask::Rebase { with_conflicts: false });
    confirm(cx, &id).await;
    order.borrow_mut().extend(seen.lock().drain(..));
    assert_eq!(*order.borrow(), ["fermés", "harness_rebase_task"]);
    let sl = slot(cx, &id);
    let notice = sl.notice.unwrap();
    assert!(notice.starts_with("Rebased onto b7e0d51, "), "{notice}");
    assert_eq!(sl.undo_of, UndoOf::Rebase);
    assert_eq!(changes(&s, cx, &id).base, "b7e0d51c94aa");
    // Déjà sur le commit du projet : rien à faire.
    open(cx, &id, Ask::Rebase { with_conflicts: false });
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().text.contains("rien à faire"));
    let a = actions(cx);
    a.update(cx, |a, cx| a.cancel(&id, cx));
    let backup = slot(cx, &id).undo.expect("sauvegarde");
    open(cx, &id, Ask::Undo { backup, rebase: true });
    confirm(cx, &id).await;
    assert!(slot(cx, &id).notice.unwrap().starts_with("Rebase undone"));
    assert_eq!(changes(&s, cx, &id).base, "4f1c2a90d3e7");
}

/// « conflits : rien ne change, puis « Poser les conflits dans la session » »
#[gpui_kit::test]
async fn conflits(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/atelier-api", Placement::Worktree).await;
    assert!(changes(&s, cx, &id).files.iter().any(|f| f.path == "app/routes/factures.py"));
    open(cx, &id, Ask::Rebase { with_conflicts: false });
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert_eq!(sl.ask, Some(Ask::Rebase { with_conflicts: true }));
    assert!(sl.error.unwrap().text.ends_with("Rien n'a changé."));
    confirm(cx, &id).await;
    assert!(slot(cx, &id).notice.unwrap().contains("conflicting file"));
}

/// « réponse perdue d'une publication : le journal relu montre la branche poussée, rien n'est renvoyé »
#[gpui_kit::test]
async fn publication_perdue_retrouvee(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let calls = wrap(&mock(cx), "harness_publish_changes", |_| {}, |r| r.and(Err("termorcharness n'a pas répondu à harness_publish_changes en 30 s".into())));
    open(cx, &id, publish());
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sl = slot(cx, &id);
    assert_eq!((sl.ask, sl.error, sl.rereading), (None, None, false));
    assert!(sl.notice.unwrap().starts_with("Published to orcharness/"));
}

/// « réponse perdue sans trace au journal : l'erreur le dit, la confirmation reste pour réessayer »
#[gpui_kit::test]
async fn publication_perdue_sans_trace(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    mock(cx).set_override(
        "harness_publish_changes",
        Some(Arc::new(|_, _| Box::pin(futures::future::ready(Err("termorcharness injoignable".to_string()))))),
    );
    open(cx, &id, publish());
    confirm(cx, &id).await;
    let sl = slot(cx, &id);
    assert!(matches!(sl.ask, Some(Ask::Publish { .. })));
    let error = sl.error.unwrap();
    assert!(error.lost);
    assert!(error.text.contains("The harness log will be checked again"));
    assert_eq!(sl.notice, None);
}

// ---------- US15 · publier un brouillon et compléter la PR (T074) ----------

fn publish_on(branch: &str) -> Ask {
    Ask::Publish { branch: branch.into(), message: String::new(), allow_tainted: false }
}

/// AC-15.3 · Une branche déjà poussée : un correctif ultérieur, même sous un autre nom, ne
/// crée ni second commit ni second push. Seule l'étape manquante se reprend, depuis la fiche.
#[gpui_kit::test]
async fn une_branche_deja_publiee_n_est_ni_recommitee_ni_repoussee(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let calls = wrap(&mock(cx), "harness_publish_changes", |_| {}, |r| r);
    open(cx, &id, publish());
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let first = slot(cx, &id).published.expect("reçu au journal");
    open(cx, &id, publish_on("correctif"));
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "aucun second commit ni push");
    let sl = slot(cx, &id);
    let error = sl.error.expect("refus explicite");
    assert!(!error.lost && error.text.contains("already published"), "{}", error.text);
    assert!(error.text.contains(first.payload["branch"].as_str().unwrap()), "{}", error.text);
    assert_eq!(sl.notice, None);
}

/// Concurrence : une autre fenêtre a publié, ce slot ne le sait pas encore. Le journal est relu
/// au clic, avant tout effet.
#[gpui_kit::test]
async fn une_publication_d_une_autre_fenetre_est_relue_au_clic(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let calls = wrap(&mock(cx), "harness_publish_changes", |_| {}, |r| r);
    open(cx, &id, publish());
    confirm(cx, &id).await;
    let a = actions(cx);
    a.update(cx, |a, _| a.slots.get_mut(&id).unwrap().published = None);
    open(cx, &id, publish_on("autre-fenetre"));
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sl = slot(cx, &id);
    assert!(sl.error.unwrap().text.contains("already published"));
    assert!(sl.published.is_some(), "le reçu relu est gardé");
}

/// Capacité : un drapeau `changes.publish` connu comme coupé refuse sans appel au harness.
#[gpui_kit::test]
async fn un_drapeau_coupe_connu_refuse_sans_appel(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { flags_file: Some(BTreeMap::new()), ..options() });
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let t = act(&s, cx, |s, cx| s.load_flags(true, cx));
    wait(t, cx).await;
    open(cx, &id, publish());
    confirm(cx, &id).await;
    assert!(mock(cx).calls_to("harness_publish_changes").is_empty());
    let error = slot(cx, &id).error.unwrap().text;
    assert!(error.contains("changes.publish"), "{error}");
}

/// Réponse perdue sans trace : rejouer ne peut viser que la même branche et le même message,
/// que le harness refusera s'ils sont déjà poussés.
#[gpui_kit::test]
async fn apres_une_reponse_perdue_branche_et_message_restent_figes(cx: &mut TestAppContext) {
    let s = fresh_with(cx, on_flags());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    mock(cx).set_override(
        "harness_publish_changes",
        Some(Arc::new(|_, _| Box::pin(futures::future::ready(Err("termorcharness injoignable".to_string()))))),
    );
    open(cx, &id, publish_on("remise"));
    confirm(cx, &id).await;
    assert!(slot(cx, &id).error.unwrap().lost);
    let a = actions(cx);
    a.update(cx, |a, cx| a.edit(&id, Some("autre".into()), Some("autre message".into()), cx));
    assert_eq!(slot(cx, &id).ask, Some(publish_on("remise")));
}

// --- US32 · T160 : l'application d'un essai comparé ne passe jamais par `harness_apply_changes` ---

/// Trois essais démarrés par US30 sur le double de copie, chacun dans sa copie (`inPlace`).
async fn us32_three_trials(cx: &mut TestAppContext) -> (Entity<AgentsStore>, crate::new_session::comparison::ComparisonGroup) {
    use crate::harness::PermissionMode;
    use crate::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, DoubleHost, install_double};
    use crate::new_session::comparison::{ComparisonRequest, VariantChoice};
    let s = fresh_with(cx, options());
    connected(&s, cx).await;
    let d = DoubleHost::new("/synth/us32/copies");
    d.add_repo("/synth/us32/projet", "c0ffee1234567890", Some("main"), &[]);
    cx.update(|cx| install_double(cx, d, Some(DOUBLE_TRIGGER_VALUE))).expect("double installé");
    let choice = |e: &str, m: Option<&str>| VariantChoice { engine: e.into(), model: m.map(Into::into), ..Default::default() };
    let request = ComparisonRequest {
        repo: Some("/synth/us32/projet".into()),
        consigne: "Corrige le filtre des sessions fermées.".into(),
        pieces: vec![],
        variants: vec![choice("claude", Some("claude-opus-5-5")), choice("codex", None), choice("claude", Some("claude-sonnet-5"))],
        mode: PermissionMode::Auto,
    };
    let t = act(&s, cx, |s, cx| s.prepare_comparison(request.clone(), "d32-actions", cx));
    let shown = wait(t, cx).await;
    let t = act(&s, cx, |s, cx| s.start_comparison(shown, request, cx));
    let g = wait(t, cx).await.expect("groupe démarré");
    assert_eq!(g.started_tasks().len(), 3);
    (s, g)
}

/// Le Kernel refuse `harness_apply_changes` sur une session travaillée dans son dossier et ne
/// connaît ni la cible relue ni la version : l'action « Appliquer au projet » d'un essai comparé
/// est bloquée avant tout appel, même avant que le dossier de la session soit relu.
#[gpui_kit::test]
async fn us32_comparison_appliquer_un_essai_ne_part_jamais_par_harness_apply_changes(cx: &mut TestAppContext) {
    let (s, g) = us32_three_trials(cx).await;
    let b = g.started_tasks()[1].clone();
    let t = act(&s, cx, |s, cx| s.load_changes(&b, cx));
    wait(t, cx).await;
    let calls = wrap(&mock(cx), "harness_apply_changes", |_| {}, |r| r);
    // Le dossier n'est pas encore relu (`workspace` inconnu) : le bouton peut encore être montré.
    assert_eq!(slot(cx, &b).workspace, None);
    open(cx, &b, Ask::Apply);
    confirm(cx, &b).await;
    confirm(cx, &b).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0, "aucun appel à harness_apply_changes pour un essai comparé");
    let sl = slot(cx, &b);
    let error = sl.error.expect("refus montré");
    assert!(!error.lost);
    assert!(error.text.contains("comparison"), "{}", error.text);
    assert_eq!(sl.notice, None);
    // Une session ordinaire garde son chemin d'application inchangé.
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    open(cx, &id, Ask::Apply);
    confirm(cx, &id).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn crs_a03_ordre_des_recus(cx: &mut TestAppContext) {
    let store = fresh_with(cx, options());
    let id = session(&store, cx, "/synth/inser", Placement::Worktree).await;
    let m = mock(cx);
    for seq in [42, 41, 42, 43] {
        let task = id.clone();
        m.set_override("harness_journal", Some(Arc::new(move |params, mock| {
            if params["kind"] == "task.changes_published" {
                return Box::pin(futures::future::ready(Ok(json!([{
                    "seq":seq, "tsMs":1234, "taskId":task, "turn":null, "kind":"task.changes_published",
                    "payload":{"branch":"branche","commit":"1212aaa","remote":"origin","files":["a.rs"],
                        "pullRequest":{"kind":"draft","url":format!("https://github.com/kev/app/pull/{seq}")}}
                }]))));
            }
            mock.real_call("harness_journal", params)
        })));
        load(cx, &id).await;
        assert_eq!(slot(cx, &id).published.unwrap().seq, seq.max(42));
    }
}
