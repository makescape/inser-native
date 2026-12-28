use super::*;
use crate::harness::release::{HostGuarantees, RecoveryPoint};
use serde_json::json;

const ID: &str = "desk-1795940000000-aaaaaa";
const SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const ORIGIN: &str = "/exemple/projet";
const PATH: &str = "/exemple/projet.worktrees/bash-usage";

fn request() -> ManagedWorktreeCheck {
    ManagedWorktreeCheck { task_id: ID.into(), expected_created: 5, expected_created_ms: 99 }
}

fn event(kind: &str, seq: i64, data: serde_json::Value) -> JournalEvent {
    JournalEvent {
        task_id: ID.into(), seq, ts_ms: 99, kind: kind.into(), turn: None,
        payload: serde_json::from_value(data).unwrap(),
    }
}

fn creation() -> JournalEvent {
    event("task.created", 5, json!({
        "repo":ORIGIN, "worktree":PATH, "inPlace":false, "managedWorktree":true, "base":SHA,
    }))
}

#[test]
fn dev_ins_256_la_reprise_admise_quitte_la_file_seulement_sur_preuve_complete() {
    use crate::compose::references::sent::quote_key_digest;
    let key = "msg-reprise";
    let transition = |kind, seq| event(kind, seq, json!({"checkpoint":SHA, "path":PATH}));
    let mut turn = event("turn.started", 14, json!({
        "idempotencyKeyDigest":quote_key_digest(true, key), "releaseReceipt":"release-7", "repo":PATH,
    }));
    turn.turn = Some(2);
    let rows = [
        turn, transition("task.worktree_recreated", 13), transition("task.worktree_released", 10),
        transition("task.worktree_release_started", 7), creation(),
    ];
    let admitted = |rows: &[JournalEvent]| resumed_admission(ID, ORIGIN, key, rows);
    assert!(admitted(&rows));
    assert!(!resumed_admission(ID, ORIGIN, "autre", &rows));
    assert!(!resumed_admission(ID, "/autre", key, &rows));
    let mut later = rows.to_vec();
    later.insert(0, JournalEvent { turn: Some(3), ..event("turn.started", 20, json!({"repo":PATH})) });
    assert!(admitted(&later));
    later[0].payload = rows[0].payload.clone();
    assert!(!admitted(&later));
    for n in 0..rows.len() {
        let mut partial = rows.to_vec();
        partial.remove(n);
        assert!(!admitted(&partial));
        let mut invalid = rows.clone();
        invalid[n].payload.insert("truncated".into(), json!("…"));
        assert!(!admitted(&invalid));
        invalid[n] = rows[n].clone();
        invalid[n].task_id = "desk-autre".into();
        assert!(!admitted(&invalid));
    }
    for (n, field, value) in [
        (0,"repo",json!(ORIGIN)), (0,"releaseReceipt",json!("release-8")),
        (1,"path",json!("/autre")), (1,"checkpoint",json!("b".repeat(40))),
        (2,"path",json!(ORIGIN)), (3,"checkpoint",json!("b".repeat(40))),
        (4,"managedWorktree",json!(false)),
    ] {
        let mut invalid = rows.clone();
        invalid[n].payload.insert(field.into(), value);
        assert!(!admitted(&invalid));
    }
    let mut cancelled = rows.to_vec();
    cancelled.insert(2, transition("task.worktree_release_cancelled", 11));
    assert!(!admitted(&cancelled));
}

fn binding() -> Binding {
    Binding::new(request(), ORIGIN, &creation()).unwrap()
}

fn inventory() -> ReleasePreview {
    ReleasePreview {
        task_id: ID.into(), managed: true, task_closed: false, branch: None, path: PATH.into(),
        head: Some(SHA.into()), tracked: vec![], untracked: vec![], ignored: vec![], ignored_files: 0,
        ignored_bytes: 0, ignored_groups: vec![], ignored_private: vec![], published: None, submodules: vec![],
        links: vec![], unrecoverable: vec![], recovery: vec![RecoveryPoint { name: SHA.into(), saved: true }],
        activities: vec![], shared_with: vec![], kept: vec![], released: None, preview_token: Some("preuve".into()),
        expires_at_ms: Some(50_000),
        guarantees: Some(HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: true }),
    }
}

#[test]
fn dev_ins_249_une_relecture_de_recu_ne_retourne_ni_inventaire_ni_permis() {
    let b = binding();
    let mut previous = inventory();
    previous.task_closed = true;
    previous.head = None;
    previous.recovery.clear();
    previous.guarantees = None;
    previous.preview_token = None;
    previous.expires_at_ms = None;
    previous.released = Some(ReleaseReceipt { path: PATH.into(), checkpoint: Some(SHA.into()), receipt: "release-8".into() });
    assert!(b.inventory_matches(&previous));
    assert!(!b.can_send(&previous, 0));
    for mixed in [
        ReleasePreview { head: Some(SHA.into()), ..previous.clone() },
        ReleasePreview { recovery: inventory().recovery, ..previous.clone() },
        ReleasePreview { preview_token: Some("permis".into()), ..previous.clone() },
        ReleasePreview { guarantees: inventory().guarantees, ..previous.clone() },
        ReleasePreview { expires_at_ms: Some(50_000), ..previous.clone() },
        ReleasePreview { tracked: vec!["confidentiel.txt".into()], ..previous.clone() },
        ReleasePreview { task_closed: false, ..previous },
    ] {
        assert!(!b.inventory_matches(&mixed), "le reçu doit être la seule information");
        assert!(!b.can_send(&mixed, 0));
    }
}

#[test]
fn dev_ins_90_la_creation_doit_attester_cette_copie_et_son_origine() {
    let created = creation();
    let check = |row: &JournalEvent| Binding::new(request(), ORIGIN, row).is_some();
    assert!(check(&created));
    for (field, invalid) in [
        ("managedWorktree", json!(false)), ("managedWorktree", json!("true")),
        ("worktree", json!(ORIGIN)), ("worktree", json!("/a/../copie")),
        ("inPlace", json!(true)), ("base", json!("abc")), ("base", json!("main")),
        ("repo", json!("/autre")), ("gitDir", json!("/autre/.git")), ("truncated", json!("…")),
    ] {
        let mut row = created.clone();
        row.payload.insert(field.into(), invalid);
        assert!(!check(&row), "{field}");
    }
    for field in ["managedWorktree", "worktree", "inPlace", "base", "repo"] {
        let mut row = created.clone();
        row.payload.remove(field);
        assert!(!check(&row), "création ancienne ou copie PR, sans {field}");
    }
    for row in [
        JournalEvent { seq: 4, ..created.clone() }, JournalEvent { ts_ms: 100, ..created.clone() },
        JournalEvent { task_id: "autre".into(), ..created.clone() },
        JournalEvent { kind: "task.reopened".into(), ..created.clone() }, JournalEvent { turn: Some(1), ..created }
    ] {
        assert!(!check(&row));
    }
}

#[test]
fn dev_ins_90_une_copie_ne_peut_etre_liberee_avec_un_ecart_ou_un_jeton_perime() {
    let proof = binding();
    let p = inventory();
    assert!(proof.can_send(&p, 49_999));
    assert!(proof.can_send(&ReleasePreview { task_closed: true, ..p.clone() }, 49_999));
    assert!(!proof.can_send(&p, 50_000));
    for other in [
        ReleasePreview { task_id: "autre".into(), ..p.clone() },
        ReleasePreview { path: ORIGIN.into(), ..p.clone() },
        ReleasePreview { head: None, ..p.clone() },
        ReleasePreview { branch: Some("wip".into()), ..p.clone() },
        ReleasePreview { managed: false, ..p.clone() },
        ReleasePreview { ignored: vec!["cache".into()], ..p.clone() },
        ReleasePreview { ignored_bytes: 1, ..p.clone() },
        ReleasePreview { ignored_private: vec!["secret".into()], ..p.clone() },
        ReleasePreview { tracked: vec!["travail.txt".into()], ..p.clone() },
        ReleasePreview { untracked: vec!["nouveau.txt".into()], ..p.clone() },
        ReleasePreview { unrecoverable: vec!["index".into()], ..p.clone() },
        ReleasePreview { recovery: vec![RecoveryPoint { name: "autre".into(), saved: true }], ..p.clone() },
        ReleasePreview { guarantees: None, ..p.clone() },
        ReleasePreview { preview_token: None, ..p.clone() },
        ReleasePreview { expires_at_ms: None, ..p }
    ] {
        assert!(!proof.can_send(&other, 2));
    }
    for bad in ["", "/absolu", "../relatif", "s/s/../", "une\nligne", "d\\f"] {
        assert!(!displayable(bad));
    }
    assert!(displayable("texte/français.md"));
}

#[test]
fn dev_ins_90_seuls_les_apercus_admissibles_exigent_un_head_git() {
    let b = binding();
    let mut previous = inventory();
    previous.task_closed = true;
    previous.head = None;
    previous.recovery.clear();
    previous.guarantees = None;
    previous.preview_token = None;
    previous.expires_at_ms = None;
    let mut blocked = previous.clone();
    blocked.tracked.push("fruits.txt".into());
    assert!(b.inventory_matches(&blocked), "un écart n'a pas de HEAD validé");
    assert!(!b.can_send(&blocked, 0));
    previous.released = Some(ReleaseReceipt { path: PATH.into(), checkpoint: Some(SHA.into()), receipt: "release-8".into() });
    assert!(b.inventory_matches(&previous), "une copie libérée n'a plus de HEAD local");
    assert!(!b.can_send(&previous, 0));
    let mut changed = previous.clone();
    changed.released.as_mut().unwrap().checkpoint = Some("autre".into());
    assert!(!b.inventory_matches(&changed));
    assert!(!b.can_send(&ReleasePreview { head: None, ..inventory() }, 0));
}

#[test]
fn dev_ins_90_le_recu_doit_correspondre_au_dernier_cycle_au_chemin_et_au_commit() {
    let proof = binding();
    let receipt = ReleaseReceipt { receipt: "release-8".into(), path: PATH.into(), checkpoint: Some(SHA.into()) };
    let confirmed = proof.linked(receipt.clone());
    assert_eq!(confirmed.managed, Some(request()));
    assert_eq!(confirmed.origin, ORIGIN);
    assert!(proof.receipt_matches(&receipt));
    for other in [
        ReleaseReceipt { path: ORIGIN.into(), ..receipt.clone() },
        ReleaseReceipt { receipt: " ".into(), ..receipt.clone() },
        ReleaseReceipt { checkpoint: Some("autre".into()), ..receipt.clone() },
        ReleaseReceipt { checkpoint: None, ..receipt.clone() }
    ] {
        assert!(!proof.receipt_matches(&other));
    }
    let payload = json!({"path":PATH, "checkpoint":SHA});
    let done = event("task.worktree_released", 10, payload.clone());
    let start = event("task.worktree_release_started", 8, payload.clone());
    assert!(proof.transition_matches(&[done.clone(), start.clone()]));
    let pair = [done.clone(), start.clone()];
    assert!(proof.confirms(&pair, &receipt));
    for other in ["release-08", "release-9", "release-5"] {
        assert!(!proof.confirms(&pair, &ReleaseReceipt { receipt: other.into(), ..receipt.clone() }));
    }
    assert!(!proof.transition_matches(&[done.clone(), JournalEvent { seq: 5, ..start.clone() }]));
    for field in ["checkpoint", "path"] {
        let mut events = [done.clone(), start.clone()];
        for e in &mut events { e.payload.insert(field.into(), json!("/autre")); }
        assert!(!proof.transition_matches(&events));
    }
    for kind in ["task.worktree_recreated", "task.worktree_release_cancelled", "task.reopened", "task.deleted"] {
        assert!(!proof.transition_matches(&[event(kind, 11, payload.clone()), done.clone()]));
    }
}
