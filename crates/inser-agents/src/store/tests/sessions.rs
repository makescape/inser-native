//! `store.test.ts` : démarrage (sans projet, placement annoncé), changements, rechargement,
//! suppression, duplication, usage des comptes et usage dans le temps — sur le MockHarness.

use std::sync::Arc;

use gpui_kit::{Entity, Task, TestAppContext};
use serde_json::{Value, json};

use super::common::*;
use crate::harness::mock::{MockHarness, MockOptions, Override};
use crate::harness::*;
use crate::store::*;
use crate::usage::{UsageTarget, meters_of, usage_key};

/// US30 (T149) : trois admissions dont une incertaine, HEAD qui avance, tentative répétée.
mod comparison;
/// US19 (T096) : deux chemins identiques, racine dupliquée, dossier direct, hôte incompatible.
mod roots;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connected(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
    // Les compteurs lus à la connexion, puis oubliés : chaque test d'usage part de zéro.
    act(store, cx, |s, _| s.usage.clear());
}

async fn run<T: 'static>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, task: Task<T>) -> T {
    settle(store, cx);
    let out = task.await;
    settle(store, cx);
    out
}

fn start(repo: Option<&str>, consigne: &str) -> NewTask {
    NewTask {
        repo: repo.map(str::to_string),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: consigne.into(),
        ..Default::default()
    }
}

async fn new_task(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    let t = act(store, cx, |s, cx| s.start_task(start(Some("C:/Projets/inser"), "Corrige le filtre des sessions fermées."), cx));
    run(store, cx, t).await.expect("démarrée")
}

/// Remplace une méthode du mock par un refus.
fn refuse(m: &MockHarness, method: &str, error: &str) {
    let error = error.to_string();
    let f: Override = Arc::new(move |_, _| {
        let e = error.clone();
        Box::pin(async move { Err(e) })
    });
    m.set_override(method, Some(f));
}

/// Une méthode du mock retenue jusqu'à `release` (une réponse par appel).
struct Held {
    waiting: Arc<parking_lot::Mutex<Vec<futures::channel::oneshot::Sender<()>>>>,
}

impl Held {
    fn on(m: &MockHarness, method: &'static str) -> Held {
        let waiting: Arc<parking_lot::Mutex<Vec<futures::channel::oneshot::Sender<()>>>> = Arc::default();
        let w = waiting.clone();
        let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
            let (tx, rx) = futures::channel::oneshot::channel();
            w.lock().push(tx);
            let real = m.real_call(method, params);
            Box::pin(async move {
                let _ = rx.await;
                real.await
            })
        });
        m.set_override(method, Some(f));
        Held { waiting }
    }
    fn release(&self) {
        for tx in self.waiting.lock().drain(..) {
            let _ = tx.send(());
        }
    }
}

// Le Kernel peut signaler l'échec du processus avant tout état running ou entrée du fil.
#[gpui_kit::test]
async fn echec_initial_sans_tour_rend_le_brouillon_une_seule_fois(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftFile, DraftsStore};

    let s = fresh(cx);
    connected(&s, cx).await;
    let drafts = cx.update(DraftsStore::global);
    let file = DraftFile { name: "notes.txt".into(), size: 5, content: "data:text/plain;base64,aGVsbG8=".into() };
    for text in ["Lis ceci", ""] {
        let mut task = start(None, text);
        task.attachments.push(AttachmentInput { name: file.name.clone(), content: file.content.clone() });
        let (id, _start) = act(&s, cx, |s, cx| s.begin_task(task, cx));
        drafts.update(cx, |d, cx| d.set_draft(&id, Draft::text("Suite"), cx));
        act(&s, cx, |s, cx| {
            assert!(s.echoes.contains_key(&id));
            for _ in 0..2 {
                s.on_update(Update::Status {
                    task_id: id.clone(), state: TaskState::Failed, error: Some("engine stopped".into()),
                }, cx);
            }
            assert_eq!(s.tasks[&id].state, TaskState::Failed);
            assert!(!s.echoes.contains_key(&id));
        });
        let draft = drafts.read_with(cx, |d, _| d.draft(&id));
        assert_eq!(draft.text, if text.is_empty() { "Suite" } else { "Lis ceci\n\nSuite" });
        assert_eq!(draft.files, std::slice::from_ref(&file));
    }
}

// Le Kernel ne peut pas rouvrir une session qui n'a jamais démarré.
#[gpui_kit::test]
async fn echec_initial_revient_au_projet_sans_ecraser_un_autre_brouillon(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftsStore};

    let s = fresh(cx);
    connected(&s, cx).await;
    let drafts = cx.update(DraftsStore::global);
    let slot = DraftSlot::Primary;
    for (project, occupied) in [(None, false), (Some("/projet"), false), (Some("/projet"), true)] {
        let mut task = start(project, "Réessayer");
        task.attachments.push(AttachmentInput { name: "test.txt".into(), content: "data:text/plain;base64,YQ==".into() });
        let (id, _start) = act(&s, cx, |s, cx| {
            s.new_session(project.map(str::to_owned), cx);
            let launch = s.begin_draft_start(task, slot, None, cx);
            s.set_draft_project(slot, None, cx);
            s.open_session(&launch.0, false, cx);
            s.rt.starting_drafts.remove(&launch.0);
            s.rt.starting.remove(&launch.0);
            launch
        });
        drafts.update(cx, |d, cx| d.set_draft(slot.key(), Draft::text(if occupied { "Suite" } else { "" }), cx));
        act(&s, cx, |s, cx| {
            if occupied {
                s.set_draft_project(slot, Some("/autre".into()), cx);
            }
            for _ in 0..2 {
                s.on_update(Update::Status {
                    task_id: id.clone(), state: TaskState::Failed, error: Some("engine stopped".into()),
                }, cx);
            }
            assert_eq!(s.draft_index(slot), (!occupied).then_some(0));
            assert_eq!(s.draft_project(slot).map(String::as_str), if occupied { Some("/autre") } else { project });
            assert_ne!(s.title_of(&id), id);
            assert!(!s.echoes.contains_key(&id));
        });
        let primary = drafts.read_with(cx, |d, _| d.draft(slot.key()));
        let thread = drafts.read_with(cx, |d, _| d.draft(&id));
        let restored = if occupied {
            assert_eq!(primary, Draft::text("Suite"));
            thread
        } else {
            assert!(thread.text.is_empty() && thread.files.is_empty());
            primary
        };
        assert_eq!(restored.text, "Réessayer");
        assert_eq!(restored.files.len(), 1);
        assert_eq!(restored.files[0].size, 1);
    }
}

// sans projet : la tâche part dans le dossier de session du harness, sur place
#[gpui_kit::test]
async fn sans_projet_dossier_de_session(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.start_task(start(None, "Résume ce que tu sais faire."), cx));
    let id = run(&s, cx, t).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| s.tasks[&id].repo.clone()), format!(r"C:\termorcharness\sessions\{id}"));
    assert_eq!(read(&s, cx, |s| s.meta[&id].placement), Some(Placement::Folder));
    assert_ne!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Failed);
}

// AC-3.6 : la session ne démarre que là où l'écran l'a annoncé
#[gpui_kit::test]
async fn session_seulement_la_ou_annoncee(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let count = read(&s, cx, |s| s.tasks.len());
    let folder = FolderKind { kind: Placement::Folder, branch: None, reason: Some(FolderReason::NoRepository), worker_worktree: None, worktree_refused: None };
    let go = |s: &Entity<AgentsStore>, cx: &mut TestAppContext, announced: Option<FolderKind>, repo: &str| {
        let mut task = start(Some(repo), "x");
        task.announced = Some(announced);
        act(s, cx, |s, cx| s.start_task(task, cx))
    };
    let t = go(&s, cx, Some(folder.clone()), "C:/Projets/inser");
    assert_eq!(run(&s, cx, t).await, None);
    assert!(last_error(cx).unwrap().contains("Session did not start: The harness now proposes a worktree for this folder"));
    let t = go(&s, cx, None, "C:/Projets/inser");
    assert_eq!(run(&s, cx, t).await, None);
    assert!(last_error(cx).unwrap().contains("Wait for the details above your message"));
    let t = go(&s, cx, Some(folder), "C:/Projets/absent");
    assert_eq!(run(&s, cx, t).await, None);
    assert!(last_error(cx).unwrap().contains("is no longer available"));
    assert_eq!(read(&s, cx, |s| s.tasks.len()), count);
    let t = go(&s, cx, Some(FolderKind { kind: Placement::Worktree, branch: Some("main".into()), reason: None, worker_worktree: None, worktree_refused: None }), "C:/Projets/inser");
    let id = run(&s, cx, t).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| s.meta[&id].placement), Some(Placement::Worktree));
}

// un projet qui n'est pas un dépôt git part sur place, quel que soit le placement des réglages
#[gpui_kit::test]
async fn projet_sans_depot_sur_place(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.start_task(start(Some("D:/notes/brouillons"), "Range."), cx));
    let plain = run(&s, cx, t).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| s.meta[&plain].placement), Some(Placement::Folder));
    let t = act(&s, cx, |s, cx| s.start_task(start(Some("C:/Projets/inser"), "Corrige."), cx));
    let repo = run(&s, cx, t).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| s.meta[&repo].placement), Some(Placement::Worktree));
}

// Travailler sur place se demande et s'obtient, même dans un dépôt où le Kernel ferait une copie ;
// seuls les travailleurs demandent la sienne.
#[gpui_kit::test]
async fn depot_travaille_sur_place(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let repo = "C:/Projets/inser";
    let mut task = start(Some(repo), "Corrige.");
    task.placement = Some(Placement::Folder);
    let seen = FolderKind { kind: Placement::Worktree, branch: Some("main".into()), reason: None, worker_worktree: None, worktree_refused: None };
    task.announced = Some(Some(crate::new_session::planned(seen, Placement::Folder)));
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    let id = run(&s, cx, t).await.expect("démarrée");
    assert_eq!(read(&s, cx, |s| s.meta[&id].placement), Some(Placement::Folder));
    assert_eq!(mock(cx).calls_to("harness_start").last().unwrap()["placement"], "folder");

    let at = |s: &AgentsStore, mode, workers| s.start_placement("claude", Some(mode), workers);
    s.update(cx, |s, _| {
        // Un harness sans travailleurs ne fait pas de copie pour eux.
        assert_eq!(at(s, PermissionMode::Auto, true), Placement::Folder);
        s.workers_protocol = Some(1);
        assert_eq!(at(s, PermissionMode::Auto, false), Placement::Folder);
        assert_eq!(at(s, PermissionMode::Auto, true), Placement::Worktree);
        // Le mode Plan n'a pas de travailleurs, Bash non plus.
        assert_eq!(at(s, PermissionMode::Plan, true), Placement::Folder);
        s.bash = true;
        assert_eq!(at(s, PermissionMode::Auto, true), Placement::Folder);
    });
}

// send : un nouveau tour, avec le mode changé retenu par le store
#[gpui_kit::test]
async fn send_mode_change_retenu(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.send(&id, "Ajoute un test.".into(), Some(PermissionMode::Plan), None, cx));
    assert!(run(&s, cx, t).await);
    assert_eq!(read(&s, cx, |s| s.meta[&id].mode), Some(PermissionMode::Plan));
    let blocks: Vec<Block> = read(&s, cx, |s| s.logs[&id].entries.iter().flat_map(|e| e.content.clone()).collect());
    assert!(blocks.iter().any(|b| matches!(b, Block::Notice { kind, .. } if kind == "task.mode_changed")));
    assert_eq!(blocks.iter().filter(|b| matches!(b, Block::Text { text } if text == "Ajoute un test.")).count(), 1);
}

// AC-1.6 : une erreur du client est notifiée sans modifier l'état
#[gpui_kit::test]
async fn erreur_notifiee_sans_modifier_l_etat(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let mut task = start(Some("C:/Projets/inser"), "x");
    task.mode = Some(PermissionMode::Auto);
    mock(cx).confirm_next();
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    let id = run(&s, cx, t).await.expect("démarrée");
    let before = read(&s, cx, |s| s.tasks[&id].clone());
    let t = act(&s, cx, |s, cx| s.send(&id, "Encore ?".into(), None, None, cx));
    assert!(!run(&s, cx, t).await);
    assert!(last_error(cx).unwrap().contains("travaille déjà"));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].clone()), before);
    let t = act(&s, cx, |s, cx| s.answer("card-999", AnswerDecision::Allow, Scope::Once, cx));
    run(&s, cx, t).await;
    assert!(last_error(cx).unwrap().contains("card-999"));
    // Un démarrage refusé ne laisse pas de tâche provisoire.
    let count = read(&s, cx, |s| s.tasks.len());
    let mut bad = start(Some("C:/Projets/inser"), "x");
    bad.engine = "inconnu".into();
    let t = act(&s, cx, |s, cx| s.start_task(bad, cx));
    assert_eq!(run(&s, cx, t).await, None);
    assert_eq!(read(&s, cx, |s| s.tasks.len()), count);
}

// AC-1.8 : changements chargés à la demande, rechargés en fin de tour
#[gpui_kit::test]
async fn changements_a_la_demande(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let mut task = start(Some("C:/Projets/inser"), "Corrige le filtre des sessions fermées.");
    task.mode = Some(PermissionMode::Plan);
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    let id = run(&s, cx, t).await.expect("démarrée");
    let t = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, t).await;
    assert!(matches!(read(&s, cx, |s| s.changes[&id].clone()), ChangesSlot::Ready { data } if data.files.is_empty()));
    let t = act(&s, cx, |s, cx| s.send(&id, "Applique-le.".into(), Some(PermissionMode::Auto), None, cx));
    run(&s, cx, t).await;
    let ChangesSlot::Ready { data } = read(&s, cx, |s| s.changes[&id].clone()) else { panic!("prêts") };
    assert_eq!(data.files.len(), 1);
    assert!(!data.files[0].lines.is_empty());
}

#[gpui_kit::test]
async fn changements_sans_connexion_ne_relancent_pas_le_moteur_et_conservent_la_derniere_lecture(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let first = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, first).await;
    let m = mock(cx);
    let before = m.calls_to("harness_changes").len();
    assert!(read(&s, cx, |s| s.session_connected(&id)));
    let previous = read(&s, cx, |s| s.changes[&id].data().cloned()).expect("dernier diff");
    act(&s, cx, |s, cx| s.lose("déconnecté".into(), None, cx));
    assert!(!read(&s, cx, |s| s.session_connected(&id)));
    let retry = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, retry).await;
    assert_eq!(m.calls_to("harness_changes").len(), before);
    assert_eq!(read(&s, cx, |s| s.changes[&id].data().cloned()), Some(previous));
}

#[gpui_kit::test]
async fn changements_une_reponse_tardive_ne_masque_pas_un_echec_plus_recent(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let first = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, first).await;
    let previous = read(&s, cx, |s| s.changes[&id].data().cloned()).expect("premier diff");

    let m = mock(cx);
    let held = Held::on(&m, "harness_changes");
    let slow = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    settle(&s, cx);
    refuse(&m, "harness_changes", "lecture impossible");
    let recent = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, recent).await;
    held.release();
    run(&s, cx, slow).await;
    assert!(matches!(read(&s, cx, |s| s.changes[&id].clone()),
        ChangesSlot::Error { error, data: Some(data) } if error.contains("lecture impossible") && data == previous));

    m.set_override("harness_changes", None);
    let retry = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    run(&s, cx, retry).await;
    assert!(matches!(read(&s, cx, |s| s.changes[&id].clone()), ChangesSlot::Ready { .. }));
}

#[gpui_kit::test]
async fn changements_une_reponse_apres_suppression_ne_recree_pas_le_diff(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let held = Held::on(&mock(cx), "harness_changes");
    let slow = act(&s, cx, |s, cx| s.load_changes(&id, cx));
    settle(&s, cx);
    let remove = act(&s, cx, |s, cx| s.delete_session(&id, cx));
    assert_eq!(run(&s, cx, remove).await, None);
    held.release();
    run(&s, cx, slow).await;
    assert!(!read(&s, cx, |s| s.tasks.contains_key(&id) || s.changes.contains_key(&id)));
}

// AC-1.9 : après rechargement, le store se reconstruit sans doublon et la carte revient une fois
#[gpui_kit::test]
async fn rechargement_sans_doublon(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let mut task = start(Some("C:/Projets/inser"), "x");
    task.mode = Some(PermissionMode::Auto);
    mock(cx).confirm_next();
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    let id = run(&s, cx, t).await.expect("démarrée");
    let entries = read(&s, cx, |s| s.logs[&id].entries.len());
    // Rechargement : état perdu, réabonnement au même harness.
    let s2 = cx.update(|cx| {
        s.update(cx, |s, cx| s.disconnect(cx));
        let fresh = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, fresh.clone());
        fresh
    });
    connected(&s2, cx).await;
    assert_eq!(read(&s2, cx, |s| s.cards.len()), 1);
    assert_eq!(read(&s2, cx, |s| s.logs[&id].entries.len()), entries);
    assert_eq!(read(&s2, cx, |s| s.tasks[&id].state), TaskState::Running);
    let t = act(&s2, cx, |s, cx| s.load_transcript(&id, true, cx));
    run(&s2, cx, t).await;
    assert_eq!(read(&s2, cx, |s| s.logs[&id].entries.len()), entries);
}

// connect s'abonne une seule fois et charge snapshot, cartes, transcripts et moteurs
#[gpui_kit::test]
async fn connect_une_seule_fois(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { fixtures: true, ..MockOptions::instant() });
    connected(&s, cx).await;
    let again = act(&s, cx, |s, cx| s.connect(cx));
    run(&s, cx, again).await;
    let snap = mock(cx).snapshot();
    let mut ids: Vec<String> = read(&s, cx, |s| s.tasks.keys().cloned().collect());
    ids.sort();
    let mut want: Vec<String> = snap.tasks.iter().map(|t| t.task_id.clone()).collect();
    want.sort();
    for w in &want {
        assert!(ids.contains(w), "{w} manque");
    }
    assert_eq!(read(&s, cx, |s| s.cards.keys().cloned().collect::<Vec<_>>()), snap.cards.iter().map(|c| c.id.clone()).collect::<Vec<_>>());
    assert!(read(&s, cx, |s| s.engines.iter().any(|e| e.id == "claude")));
    for t in &snap.tasks {
        assert!(read(&s, cx, |s| s.logs[&t.task_id].loaded));
    }
    // Une seule souscription : une update n'est appliquée qu'une fois.
    let asking = snap.cards[0].task_id.clone();
    let before = read(&s, cx, |s| s.logs[&asking].entries.len());
    let t = act(&s, cx, |s, cx| s.stop(&asking, cx));
    run(&s, cx, t).await;
    let after = read(&s, cx, |s| s.logs[&asking].entries.clone());
    assert!(after.len() > before);
    let failed = after.iter().filter(|e| e.content.iter().any(|b| matches!(b, Block::Notice { kind, .. } if kind == "turn.failed"))).count();
    assert_eq!(failed, 1);
}

#[gpui_kit::test]
async fn deplacer_le_fil_detache_partage_le_transcript_et_suit_la_suppression(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let held = Held::on(&m, "harness_transcript");
    act(&s, cx, |s, cx| {
        s.logs.remove(&id);
        assert!(s.detach_session(&id, cx));
        assert!(s.dock_session(&id, None, cx));
        assert!(s.detach_session(&id, cx));
    });
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_transcript").len(), 1);
    held.release();
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.logs[&id].loaded && s.is_detached(&id)));
    assert!(m.calls_to("harness_send").is_empty() && m.calls_to("harness_start").is_empty());
    let held = Held::on(&m, "harness_delete");
    let deletion = act(&s, cx, |s, cx| s.delete_session(&id, cx));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.is_detached(&id) && !s.can_move_session(&id)));
    held.release();
    assert_eq!(run(&s, cx, deletion).await, None);
    assert!(!read(&s, cx, |s| s.is_detached(&id)));
}

#[gpui_kit::test]
async fn le_fil_detache_retrouve_son_transcript_une_seule_fois_a_la_reconnexion(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftsStore};

    let s = fresh(cx);
    let subscriptions = failing_first(cx, 0);
    // Sans `rpcProtocol`, le simulateur reste identifié malgré son chemin Windows (`SessionSource`).
    mock(cx).set_rpc_protocol(None);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(&id, Draft::text("à garder"), cx));
    let epoch = act(&s, cx, |s, cx| {
        assert!(s.detach_session(&id, cx));
        s.lose(harness_stopped().into(), None, cx);
        assert!(s.is_detached(&id) && s.tasks.contains_key(&id));
        s.epoch
    });
    let (reconnect, again) = act(&s, cx, |s, cx| {
        let task = s.connect(cx);
        assert!(s.is_detached(&id));
        // Un ancien écran restauré ne peut pas reprendre le même fil.
        s.panes.push(id.clone());
        (task, s.connect(cx))
    });
    run(&s, cx, reconnect).await;
    run(&s, cx, again).await;
    read(&s, cx, |s| {
        assert!(s.epoch != epoch && s.is_detached(&id) && s.tasks.contains_key(&id));
        assert!(!s.panes.contains(&id));
        assert!(s.logs[&id].loaded && !s.logs[&id].entries.is_empty());
    });
    assert_eq!(subscriptions.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(m.calls_to("harness_transcript").len(), 1);
    assert!(m.calls_to("harness_start").is_empty() && m.calls_to("harness_resume").is_empty());
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(&id)), Draft::text("à garder"));
}

#[gpui_kit::test]
async fn le_fil_detache_exige_le_meme_daemon_et_le_meme_profil_identifie(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let m = mock(cx);
    let kernel = "orcharness-kernel 0.4.7";
    let bash = "orcharness-bash 0.1.5";
    let profile = |version: &str, dir: Option<&str>| {
        let status = json!({
            "available": true, "version": version, "rpcProtocol": 4,
            "dataDir": dir.map(|name| std::env::temp_dir().join(name)),
        });
        m.set_override("harness_status", Some(Arc::new(move |_, _| {
            let reply = status.clone();
            Box::pin(async move { Ok(reply) })
        })));
    };
    profile(kernel, Some("a"));
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    for (version, dir, keep) in [
        (kernel, Some("a"), true),
        (kernel, Some("b"), false),
        (bash, Some("b"), false),
        (bash, Some("b"), true),
        (bash, None, false),
        (bash, None, false),
        ("autre 0.1.5", Some("b"), false),
        ("autre 0.1.5", Some("b"), false),
    ] {
        act(&s, cx, |s, cx| {
            assert!(s.is_detached(&id) || s.detach_session(&id, cx));
            s.disconnect(cx);
        });
        profile(version, dir);
        connected(&s, cx).await;
        assert!(read(&s, cx, |s| s.tasks.contains_key(&id)));
        assert_eq!(read(&s, cx, |s| s.is_detached(&id)), keep, "{version} {dir:?}");
    }
}

#[gpui_kit::test]
async fn le_fil_detache_ne_revient_que_pour_la_meme_session_visible_du_meme_client(cx: &mut TestAppContext) {
    // Sans `rpcProtocol`, le simulateur reste identifié malgré son chemin Windows (`SessionSource`).
    let fixtures = || MockOptions { fixtures: true, rpc_protocol: None, ..MockOptions::instant() };
    let s = fresh_with(cx, fixtures());
    connected(&s, cx).await;
    let ids = read(&s, cx, |s| s.listed_tasks().iter().map(|t| t.task_id.clone()).collect::<Vec<_>>());
    let [same, moved, archived, ..] = ids.as_slice() else { panic!("trois sessions nécessaires") };
    act(&s, cx, |s, cx| {
        s.tasks.get_mut(moved).unwrap().repo.push_str("/ancien");
        s.tasks.insert(A.into(), view(A));
        s.logs.entry(A.into()).or_default().loaded = true;
        for id in [same.as_str(), moved, archived, A] {
            assert!(s.detach_session(id, cx));
        }
        s.disconnect(cx);
        s.catalog = crate::catalog::set_archived(&s.catalog, archived, Some(1));
    });
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert!(s.is_detached(same));
        assert!(!s.is_detached(moved) && !s.is_detached(archived) && !s.is_detached(A));
    });
    // Deux clients indépendants ont les mêmes identifiants et les mêmes dossiers de démonstration.
    install(cx, MockHarness::new(fixtures()));
    connected(&s, cx).await;
    assert!(read(&s, cx, |s| s.tasks.contains_key(same) && !s.is_detached(same)));
}

// supprimer : annoncé seulement après la réponse du harness ; la session quitte tout, catalogue compris
#[gpui_kit::test]
async fn supprimer_apres_la_reponse(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    act(&s, cx, |s, cx| {
        s.open_session(&id, false, cx);
        s.pin_session(&id, true, cx);
    });
    let held = Held::on(&mock(cx), "harness_delete");
    let pending = act(&s, cx, |s, cx| s.delete_session(&id, cx));
    settle(&s, cx);
    // Rien n'a bougé avant la réponse.
    assert!(read(&s, cx, |s| s.tasks.contains_key(&id) && s.deleting.contains(&id)));
    held.release();
    assert_eq!(run(&s, cx, pending).await, None);
    assert!(read(&s, cx, |s| !s.tasks.contains_key(&id) && !s.logs.contains_key(&id)));
    assert!(read(&s, cx, |s| !s.panes.contains(&id) && !s.catalog.contains_key(&id) && !s.deleting.contains(&id)));
    assert_eq!(last_toast(cx).unwrap().0, "Session deleted");
}

#[gpui_kit::test]
async fn supprimer_reponse_tardive_preserve_le_nouveau_brouillon_et_arrete_le_lot(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftsStore};

    // Deux harness indépendants avec les mêmes identifiants de démonstration.
    let fixtures = || MockOptions { fixtures: true, ..MockOptions::instant() };
    let s = fresh_with(cx, fixtures());
    connected(&s, cx).await;
    let ids = read(&s, cx, |s| {
        s.tasks.values().filter(|t| t.state == TaskState::Idle).take(2).map(|t| t.task_id.clone()).collect::<Vec<_>>()
    });
    assert_eq!(ids.len(), 2);
    let first = &ids[0];
    let old = mock(cx);
    let held = Held::on(&old, "harness_delete");
    let pending = act(&s, cx, |s, cx| s.delete_sessions(ids.clone(), cx));
    settle(&s, cx);
    assert_eq!(old.calls_to("harness_delete").len(), 1);
    assert!(!old.snapshot().tasks.iter().any(|t| t.task_id == *first));

    // Le premier a déjà exécuté la suppression, mais sa réponse est encore en transit.
    act(&s, cx, |s, cx| s.disconnect(cx));
    let current = MockHarness::new(fixtures());
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(current.clone()))));
    connected(&s, cx).await;
    assert!(read(&s, cx, |s| ids.iter().all(|id| s.tasks.contains_key(id))));
    let drafts = cx.update(DraftsStore::global);
    let draft = Draft::text("Consigne sur le nouveau lien");
    drafts.update(cx, |d, cx| {
        d.set_draft(first, draft.clone(), cx);
        assert!(d.flush(first, cx));
    });
    held.release();
    let report = run(&s, cx, pending).await;
    assert_eq!((drafts.read_with(cx, |d, _| d.draft(first)), current.calls_to("harness_delete").len()), (draft, 0));
    assert!(read(&s, cx, |s| ids.iter().all(|id| s.tasks.contains_key(id))));
    assert!(report.failed.is_some_and(|(id, reason)| id == *first && reason.contains("connection")));
}

#[gpui_kit::test]
async fn supprimer_un_lot_ne_demarre_pas_sur_une_autre_connexion(cx: &mut TestAppContext) {
    let fixtures = || MockOptions { fixtures: true, ..MockOptions::instant() };
    let s = fresh_with(cx, fixtures());
    connected(&s, cx).await;
    let id = read(&s, cx, |s| s.tasks.values().find(|t| t.state == TaskState::Idle).unwrap().task_id.clone());
    let current = MockHarness::new(fixtures());
    let (pending, connection) = act(&s, cx, |s, cx| {
        let pending = s.delete_sessions(vec![id.clone()], cx);
        // La confirmation a eu lieu sur l'ancien lien. Le lot attend son premier tour.
        s.disconnect(cx);
        set_harness_client(cx, Some(HarnessClient::new(current.clone())));
        (pending, s.connect(cx))
    });
    run(&s, cx, connection).await;
    let report = run(&s, cx, pending).await;
    assert!(current.calls_to("harness_delete").is_empty());
    assert!(read(&s, cx, |s| s.tasks.contains_key(&id)));
    assert!(report.failed.is_some_and(|(task, reason)| task == id && reason.contains("connection")));
}

// supprimer : un refus du harness est rendu tel quel, la session reste
#[gpui_kit::test]
async fn supprimer_refus_tel_quel(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let why = "application interrompue : réconcilier les fichiers avant de supprimer la tâche";
    refuse(&mock(cx), "harness_delete", why);
    let t = act(&s, cx, |s, cx| s.delete_session(&id, cx));
    assert_eq!(run(&s, cx, t).await.as_deref(), Some(why));
    assert!(read(&s, cx, |s| s.tasks.contains_key(&id) && !s.deleting.contains(&id)));
}

// AC-2.4 : supprimer plusieurs sessions, une à la fois ; arrêt au premier refus, le reste se relance
#[gpui_kit::test]
async fn supprimer_plusieurs(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let ids = vec![new_task(&s, cx).await, new_task(&s, cx).await, new_task(&s, cx).await];
    let m = mock(cx);
    let refused = ids[1].clone();
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        if params["taskId"] == json!(refused) {
            return Box::pin(async { Err("la session finit son tour".to_string()) });
        }
        m.real_call("harness_delete", params)
    });
    m.set_override("harness_delete", Some(f));
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.delete_sessions(ids.clone(), cx));
    let report = run(&s, cx, t).await;
    assert_eq!(report, DeleteReport { deleted: vec![ids[0].clone()], failed: Some((ids[1].clone(), "la session finit son tour".into())) });
    assert_eq!(m.calls_to("harness_delete").len(), 2);
    assert!(read(&s, cx, |s| !s.tasks.contains_key(&ids[0]) && s.tasks.contains_key(&ids[1])));
    m.set_override("harness_delete", None);
    let t = act(&s, cx, |s, cx| s.delete_sessions(ids[1..].to_vec(), cx));
    assert_eq!(run(&s, cx, t).await, DeleteReport { deleted: ids[1..].to_vec(), failed: None });
    assert!(read(&s, cx, |s| ids.iter().all(|id| !s.tasks.contains_key(id))));
}

// dupliquer : le dernier checkpoint lu au journal ; la copie arrive fermée, nommée, après la réponse du harness
#[gpui_kit::test]
async fn dupliquer_depuis_le_dernier_checkpoint(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let id = new_task(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.last_checkpoint(&id, cx));
    let checkpoint = run(&s, cx, t).await;
    assert_eq!(checkpoint.as_deref(), Some("1"));
    let t = act(&s, cx, |s, cx| s.fork_session(&id, "1", cx));
    let fork = run(&s, cx, t).await.expect("copie");
    let v = read(&s, cx, |s| s.tasks[&fork].clone());
    assert_eq!((v.repo.as_str(), v.engine.as_str(), v.state), ("C:/Projets/inser", "claude", TaskState::Closed));
    assert_eq!(read(&s, cx, |s| s.catalog[&fork].title.clone()).as_deref(), Some("Corrige le filtre des sessions fermées. (copy)"));
    assert_eq!(read(&s, cx, |s| s.meta[&fork].placement), Some(Placement::Worktree));
    assert!(read(&s, cx, |s| s.logs[&fork].loaded));
    assert_eq!(last_toast(cx).unwrap().0, "Session forked");
    // Refus du harness : tel quel, rien n'est ajouté.
    let before = read(&s, cx, |s| s.tasks.len());
    refuse(&mock(cx), "harness_fork_task", "le sandbox est indisponible");
    let t = act(&s, cx, |s, cx| s.fork_session(&id, "1", cx));
    assert_eq!(run(&s, cx, t).await, None);
    assert_eq!(last_error(cx).as_deref(), Some("le sandbox est indisponible"));
    assert_eq!(read(&s, cx, |s| s.tasks.len()), before);
    // Un journal illisible ne donne pas de checkpoint.
    refuse(&mock(cx), "harness_journal", "journal illisible");
    let t = act(&s, cx, |s, cx| s.last_checkpoint(&id, cx));
    assert_eq!(run(&s, cx, t).await, None);
}

const fn claude() -> UsageTarget {
    UsageTarget { provider: String::new(), account: None, instance: None }
}

fn claude_target() -> UsageTarget {
    UsageTarget { provider: "claude".into(), ..claude() }
}

// usage : lu une fois, frais pendant une minute, relu à la demande
#[gpui_kit::test]
async fn usage_lu_une_fois(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.load_usage(claude_target(), false, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_account"), vec![json!({"provider": "claude"})]);
    let slot = read(&s, cx, |s| s.usage[&usage_key(&claude_target())].clone());
    assert!(!slot.loading && slot.error.is_none());
    let limits: Vec<String> = slot.view.unwrap().windows.iter().map(|w| w.limit.clone()).collect();
    assert_eq!(limits, vec!["five_hour", "seven_day", "seven_day_opus"]);
    let t = act(&s, cx, |s, cx| s.load_usage(claude_target(), false, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_account").len(), 1);
    let t = act(&s, cx, |s, cx| s.load_usage(claude_target(), true, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_account").len(), 2);
}

// AC-1.3 : à la connexion, les comptes des moteurs à comptes sont listés puis lus, un compteur chacun
#[gpui_kit::test]
async fn compteurs_un_par_compte(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let mut engines: Vec<String> = read(&s, cx, |s| s.meter_accounts.keys().cloned().collect());
    engines.sort();
    assert_eq!(engines, vec!["claude", "codex"]);
    let m = mock(cx);
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.load_meters(false, cx));
    run(&s, cx, t).await;
    let meters = read(&s, cx, |s| meters_of(&s.engines, &s.meter_accounts));
    assert!(!meters.is_empty());
    assert_eq!(m.calls_to("harness_account").len(), meters.len());
    for meter in &meters {
        assert!(read(&s, cx, |s| s.usage[&meter.key].view.is_some()));
    }
    let t = act(&s, cx, |s, cx| s.load_meters(false, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_account").len(), meters.len());
    let t = act(&s, cx, |s, cx| s.load_meters(true, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_account").len(), 2 * meters.len());
}

// usage : jamais deux lectures du même compte ; une demande pendant la lecture la relance après
#[gpui_kit::test]
async fn usage_jamais_deux_lectures(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let held = Held::on(&m, "harness_account");
    let first = act(&s, cx, |s, cx| s.load_usage(claude_target(), true, cx));
    settle(&s, cx);
    act(&s, cx, |s, cx| {
        s.load_usage(claude_target(), true, cx).detach();
        s.load_usage(claude_target(), true, cx).detach();
    });
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_account").len(), 1);
    assert!(read(&s, cx, |s| s.usage[&usage_key(&claude_target())].loading));
    held.release();
    settle(&s, cx);
    first.await;
    settle(&s, cx);
    // Une seule relecture pour les deux demandes, la vue précédente gardée pendant ce temps.
    assert_eq!(m.calls_to("harness_account").len(), 2);
    assert!(read(&s, cx, |s| s.usage[&usage_key(&claude_target())].loading));
    assert!(read(&s, cx, |s| s.usage[&usage_key(&claude_target())].view.is_some()));
    held.release();
    settle(&s, cx);
    assert!(!read(&s, cx, |s| s.usage[&usage_key(&claude_target())].loading));
}

// usage : une réponse d'une connexion abandonnée est ignorée ; un refus est gardé tel quel
#[gpui_kit::test]
async fn usage_connexion_abandonnee_ignoree(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let held = Held::on(&mock(cx), "harness_account");
    act(&s, cx, |s, cx| s.load_usage(claude_target(), true, cx).detach());
    settle(&s, cx);
    act(&s, cx, |s, cx| s.disconnect(cx));
    held.release();
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.usage.is_empty()));
    install(cx, MockHarness::new(MockOptions::instant()));
    connected(&s, cx).await;
    refuse(&mock(cx), "harness_account", "harness injoignable");
    let t = act(&s, cx, |s, cx| s.load_usage(claude_target(), true, cx));
    run(&s, cx, t).await;
    let slot = read(&s, cx, |s| s.usage[&usage_key(&claude_target())].clone());
    assert_eq!((slot.view.is_none(), slot.error.as_deref(), slot.loading), (true, Some("harness injoignable"), false));
}

// usage : la fin d'un tour relit le compteur du compte de la tâche, pas les autres
#[gpui_kit::test]
async fn usage_fin_de_tour_relit_le_compteur(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    let id = new_task(&s, cx).await;
    assert_eq!(m.calls_to("harness_account"), vec![json!({"provider": "claude"})]);
    // Sans compteur pour ce compte (comptes pas encore listés) : rien à relire.
    act(&s, cx, |s, _| s.meter_accounts.clear());
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.send(&id, "Encore une passe.".into(), None, None, cx));
    run(&s, cx, t).await;
    assert!(m.calls_to("harness_account").is_empty());
}

// usage : lecture de la période choisie, bornes de 15 minutes, gardée fraîche
#[gpui_kit::test]
async fn usage_periode_choisie(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.load_usage_summary(false, cx));
    run(&s, cx, t).await;
    let h = read(&s, cx, |s| s.usage_history.clone());
    let summary = h.summary.clone().expect("lu");
    assert!(!summary.buckets.is_empty());
    assert_eq!(summary.since_ms % (15 * 60_000), 0);
    assert!(summary.until_ms > crate::now_ms());
    assert!(h.error.is_none() && !h.loading && !h.unsupported);
    let m = mock(cx);
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.load_usage_summary(false, cx));
    run(&s, cx, t).await;
    assert!(m.calls_to("harness_usage_summary").is_empty());
    let t = act(&s, cx, |s, cx| s.load_usage_summary(true, cx));
    run(&s, cx, t).await;
    assert_eq!(m.calls_to("harness_usage_summary").len(), 1);
}

// usage : les anciens chiffres restent pendant l'actualisation et après un refus
#[gpui_kit::test]
async fn usage_anciens_chiffres_gardes(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.load_usage_summary(false, cx));
    run(&s, cx, t).await;
    let before = read(&s, cx, |s| s.usage_history.summary.clone());
    let held = Held::on(&mock(cx), "harness_usage_summary");
    let reading = act(&s, cx, |s, cx| s.load_usage_summary(true, cx));
    settle(&s, cx);
    assert!(read(&s, cx, |s| s.usage_history.loading));
    assert_eq!(read(&s, cx, |s| s.usage_history.summary.clone()), before);
    held.release();
    run(&s, cx, reading).await;
    assert!(!read(&s, cx, |s| s.usage_history.loading));
    refuse(&mock(cx), "harness_usage_summary", "le harness n'est pas prêt");
    let t = act(&s, cx, |s, cx| s.load_usage_summary(true, cx));
    run(&s, cx, t).await;
    let h = read(&s, cx, |s| s.usage_history.clone());
    assert_eq!(h.error.as_deref(), Some("le harness n'est pas prêt"));
    assert!(!h.loading && !h.unsupported && h.summary.is_some());
    mock(cx).set_override("harness_usage_summary", None);
    let t = act(&s, cx, |s, cx| s.load_usage_summary(true, cx));
    run(&s, cx, t).await;
    assert!(read(&s, cx, |s| s.usage_history.error.is_none()));
}

// usage : harness d'avant harness_usage_summary → unsupported, pas d'erreur, pas relu sans force
#[gpui_kit::test]
async fn usage_harness_ancien_unsupported(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { unknown_methods: vec!["harness_usage_summary".into()], ..MockOptions::instant() });
    connected(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.load_usage_summary(false, cx));
    run(&s, cx, t).await;
    let h = read(&s, cx, |s| s.usage_history.clone());
    assert!(h.unsupported && h.error.is_none() && h.summary.is_none() && !h.loading);
    assert_eq!(last_error(cx), None);
    let m = mock(cx);
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.load_usage_summary(false, cx));
    run(&s, cx, t).await;
    assert!(m.calls_to("harness_usage_summary").is_empty());
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert!(!read(&s, cx, |s| s.usage_history.unsupported));
}

// usage : préférences revalidées, gardées dans le stockage
#[gpui_kit::test]
fn usage_preferences_revalidees(cx: &mut TestAppContext) {
    let s = fresh(cx);
    act(&s, cx, |s, cx| {
        s.set_usage_prefs(|p| p.local = true, cx);
    });
    let stored = cx.update(|cx| crate::persist::storage(cx).get_json(crate::usage_summary::USAGE_PREFS_KEY));
    assert_eq!(stored["local"], json!(true));
    let again = AgentsStore::from_storage(&cx.update(|cx| crate::persist::storage(cx)));
    assert!(again.usage_prefs.local);
}

/// Un daemon Bash qui sert les cinq moteurs (Claude Code, Codex, Grok, OpenCode, OpenRouter) :
/// un moteur sans modèle ou en erreur ne casse ni la connexion, ni les autres catalogues.
#[gpui_kit::test]
async fn bash_sert_cinq_moteurs_meme_sans_modele_ou_en_erreur(cx: &mut TestAppContext) {
    let s = fresh(cx);
    let m = mock(cx);
    let reply = |value: Value| -> Option<Override> {
        Some(Arc::new(move |_, _| {
            let value = value.clone();
            Box::pin(async move { Ok(value) })
        }))
    };
    m.set_override("harness_status", reply(json!({"available": true, "version": "orcharness-bash 0.2.0", "rpcProtocol": 4, "engineSwitchProtocol": 1})));
    m.set_override("harness_engines", reply(json!([
        {"id":"claude-bash","name":"Claude Code (Bash)","provider":"claude","enabled":true,"accounts":true,"logo":"claude"},
        {"id":"codex","name":"Codex (Bash)","provider":"chatgpt","enabled":true,"accounts":true,"logo":"codex"},
        {"id":"grok","name":"Grok (Bash)","provider":"grok","enabled":true,"accounts":true,"logo":"grok"},
        {"id":"opencode","name":"OpenCode (Bash)","provider":"opencode","enabled":true,"accounts":true,"logo":"opencode"},
        {"id":"openrouter","name":"OpenRouter (Bash)","provider":"openrouter","enabled":true,"accounts":true,"logo":"openrouter"},
    ])));
    m.set_override("harness_models", Some(Arc::new(|params: Value, _: &MockHarness| {
        let engine = params["engine"].as_str().unwrap_or_default().to_owned();
        Box::pin(async move {
            match engine.as_str() {
                "opencode" => Ok(json!([])),
                "openrouter" => Err("OpenRouter has no API key".to_owned()),
                _ => Ok(json!([{"id": "opus", "name": "Claude Opus"}])),
            }
        })
    })));
    connected(&s, cx).await;
    read(&s, cx, |s| {
        assert!(s.is_bash() && s.link == HarnessLink::Ready);
        let ids: Vec<&str> = s.engines.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["claude-bash", "codex", "grok", "opencode", "openrouter"]);
        // Sous le harness simulé, rien n'a été lancé par inser : les chemins restent ceux d'un
        // hôte distant hors Linux, comme avec un relais.
        assert_eq!(s.bash_paths_remote(), !cfg!(target_os = "linux"));
    });
    for engine in ["opencode", "openrouter", "claude-bash"] {
        let load = act(&s, cx, |s, cx| s.load_models(engine, false, None, cx));
        run(&s, cx, load).await;
    }
    read(&s, cx, |s| {
        assert!(s.models["opencode"].is_empty() && !s.model_errors.contains_key("opencode"));
        assert!(s.models["openrouter"].is_empty());
        assert_eq!(s.model_errors.get("openrouter").map(String::as_str), Some("OpenRouter has no API key"));
        assert_eq!(s.models["claude-bash"].len(), 1);
        assert!(s.connected && s.link == HarnessLink::Ready);
        // Les pages de comptes et de fournisseurs restent masquées sous Bash.
        assert!(!s.harness_offers("harness_provider_instances") && !s.harness_offers("harness_account"));
    });
    // Lancé par inser lui-même depuis le paquet : les dossiers sont ceux de cette machine.
    act(&s, cx, |s, _| {
        s.harness_launch = Some(crate::harness::core::Launched {
            kind: crate::harness::core::HarnessKind::Bash, version: Some("orcharness-bash 0.2.0".into()), bash: true, notice: None,
        });
        assert!(!s.bash_paths_remote());
    });
}

/// Rouverte après un redémarrage, une session Bash reprend le mode et le modèle que le harness a
/// gardés (`composerProtocol`) ; un Bash qui ne les garde pas laisse le choix à l'utilisateur.
#[gpui_kit::test]
async fn bash_rouvert_reprend_le_mode_et_le_modele_gardes(cx: &mut TestAppContext) {
    const ID: &str = "desk-rouverte";
    for (protocol, kept) in [(1, true), (0, false)] {
        let s = fresh(cx);
        let m = mock(cx);
        let reply = |value: Value| -> Option<Override> {
            Some(Arc::new(move |_, _| {
                let value = value.clone();
                Box::pin(async move { Ok(value) })
            }))
        };
        m.set_override("harness_status", reply(json!({"available": true, "version": "orcharness-bash 0.5.0", "rpcProtocol": 4, "engineSwitchProtocol": 1, "composerProtocol": protocol})));
        m.set_override("harness_engines", reply(json!([{"id":"claude-bash","name":"Claude Code (Bash)","provider":"claude","enabled":true,"logo":"claude"}])));
        m.set_override("harness_transcript", reply(json!([{"role":"user","turn":1,"content":[{"type":"text","text":"ok ?"}]}])));
        m.set_override("harness_journal", reply(json!([
            {"taskId": ID, "kind": "task.model_selected", "seq": 2, "tsMs": 2, "payload": {"engine": "claude-bash", "model": "haiku", "effort": "low", "fast": null}},
            {"taskId": ID, "kind": "task.created", "seq": 1, "tsMs": 1, "payload": {"engine": "claude-bash", "instance": "claude-bash", "repo": "", "inPlace": false, "permissionMode": "plan", "account": "cli"}},
        ])));
        connected(&s, cx).await;
        act(&s, cx, |s, _| {
            let view = json!({"taskId": ID, "repo": "", "engine": "claude-bash", "instance": "claude-bash", "account": "cli", "state": "closed"});
            s.tasks.insert(ID.into(), serde_json::from_value(view).unwrap());
        });
        let load = act(&s, cx, |s, cx| s.load_transcript(ID, false, cx));
        run(&s, cx, load).await;
        cx.run_until_parked();
        let meta = read(&s, cx, |s| s.meta.get(ID).cloned().unwrap_or_default());
        let found = (meta.mode, meta.model.as_deref(), meta.effort.as_deref());
        let wanted = if kept { (Some(PermissionMode::Plan), Some("haiku"), Some("low")) } else { (None, None, None) };
        assert_eq!(found, wanted, "composerProtocol {protocol}");
    }
}

/// Le harness simulé n'a qu'un harness : changer est refusé, rien n'est gardé ni redémarré.
#[gpui_kit::test]
async fn changer_de_harness_sous_le_simulateur_est_refuse_sans_rien_garder(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let epoch = read(&s, cx, |s| s.epoch);
    let switch = cx.update(|cx| AgentsStore::switch_harness_kind(crate::harness::core::HarnessKind::Bash, cx));
    assert!(run(&s, cx, switch).await.unwrap_err().contains("Mock harness"));
    let kept = cx.update(|cx| crate::harness::update::stored_kind(&crate::persist::storage(cx)));
    assert_eq!(kept, crate::harness::core::HarnessKind::Kernel);
    read(&s, cx, |s| assert!(s.epoch == epoch && s.link == HarnessLink::Ready));
}

/// US34 : import d’historiques CLI choisis explicitement.
mod imports;
/// US08 : rouvrir une citation montre le message cité, une seule fois, dans sa seule session.
mod reveal;
