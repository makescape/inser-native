//! Port de `harness/mockReview.test.ts` : appliquer et restaurer sur le mock.

use serde_json::json;

use super::*;

const TASK: &str = "desk-1795942800000-abc123";

fn task(placement: &str) -> Fixture {
    let f = fresh(7);
    f.start_with(json!({ "consigne": "Corrige le filtre.", "taskId": TASK, "placement": placement })).unwrap();
    f.settle();
    f
}

fn restore(f: &Fixture, checkpoint: &str) -> Result<CheckpointRestored, String> {
    b(f.client.restore_checkpoint(RestoreCall { task_id: TASK.into(), checkpoint: checkpoint.into() }))
}

// « appliquer : les fichiers changés, puis rien de nouveau ; refus sur place et projet modifié »
#[test]
fn appliquer_les_fichiers_changes() {
    let f = task("worktree");
    let changes = b(f.client.changes(TaskCall::new(TASK))).unwrap();
    let applied = b(f.client.apply_changes(TaskCall::new(TASK))).unwrap();
    assert_eq!(applied, Applied { commit: changes.checkpoint.clone().unwrap(), files: changes.files.iter().map(|f| f.path.clone()).collect() });
    assert_eq!(b(f.client.changes(TaskCall::new(TASK))).unwrap().applied, changes.checkpoint);
    assert!(b(f.client.apply_changes(TaskCall::new(TASK))).unwrap().files.is_empty());
    let f = task("folder");
    assert_eq!(err(f.client.apply_changes(TaskCall::new(TASK))), "cette session travaille déjà dans son dossier");
}

// « restaurer : au départ, sauvegarde rendue ; la sauvegarde restaurée annule le retour »
#[test]
fn restaurer_au_depart_puis_annuler() {
    let f = task("worktree");
    let before = b(f.client.changes(TaskCall::new(TASK))).unwrap();
    assert!(!before.files.is_empty());
    let back = restore(&f, "base").unwrap();
    assert_eq!(back.turn, Some(0));
    assert_eq!(back.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), before.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert!(b(f.client.changes(TaskCall::new(TASK))).unwrap().files.is_empty());
    let undo = restore(&f, &back.backup).unwrap();
    assert_eq!(undo.turn, None);
    assert_eq!(b(f.client.changes(TaskCall::new(TASK))).unwrap().files, before.files);
    assert_eq!(restore(&f, "9").unwrap_err(), "le tour 9 n'a pas de checkpoint (tours qui en ont : 1)");
}
