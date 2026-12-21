use super::*;

fn scope(connection: u64, role: Role) -> Scope {
    Scope {
        profile: PathBuf::from("/profil"), generation: 1, incarnation: [1; 32],
        client: [2; 32], connection, role,
    }
}

fn snapshot(gate: &mut Barrier, cursor: u64) -> Receipt {
    let (sub, read) = gate.subscribe(cursor, None, []).unwrap();
    assert_eq!(read, Read::Snapshot);
    gate.delivered(&sub).unwrap()
}

fn ready(gate: &mut Barrier, cursor: u64) -> (Proof, Permit) {
    let receipt = snapshot(gate, cursor);
    let (proof, permit) = gate.applied(&receipt, cursor).unwrap();
    (proof, permit.unwrap())
}

#[test]
fn welcome_and_delivery_are_not_application() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (sub, read) = gate.subscribe(7, None, []).unwrap();
    assert_eq!(read, Read::Snapshot);
    let receipt = gate.delivered(&sub).unwrap();
    assert!(gate.delivered(&sub).is_none());
    assert!(gate.event(&sub, 8));
    assert!(gate.applied(&receipt, 7).is_none());
    assert!(gate.applied(&receipt, 9).is_none());
    let (_, permit) = gate.applied(&receipt, 8).unwrap();
    assert!(gate.allows(&permit.unwrap()));
    assert!(gate.applied(&receipt, 8).is_none());
}

#[test]
fn replacement_and_failure_revoke_even_with_identical_cursors() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (old, delayed) = ready(&mut gate, 3);
    let (slow, _) = gate.subscribe(3, None, []).unwrap();
    assert!(!gate.allows(&delayed));
    let failed = snapshot(&mut gate, 3);
    assert!(gate.delivered(&slow).is_none());
    assert!(!gate.event(&slow, 4));
    assert!(gate.revoke(&failed.subscription));
    assert!(gate.applied(&failed, 3).is_none());
    let (current, active) = ready(&mut gate, 3);
    assert!(!gate.revoke(&old.subscription));
    assert!(!gate.allows(&delayed));
    assert!(gate.allows(&active));
    assert!(gate.revoke(&current.subscription));
    assert!(!gate.allows(&active));
    assert!(gate.detach().is_none());
}

fn foreign_scopes() -> [Scope; 5] {
    let original = scope(1, Role::Writer);
    [
        Scope { profile: PathBuf::from("/autre"), ..original.clone() },
        Scope { generation: 2, ..original.clone() },
        Scope { incarnation: [3; 32], ..original.clone() },
        Scope { client: [4; 32], ..original },
        scope(1, Role::Reader),
    ]
}

#[test]
fn receipts_and_delayed_commands_belong_to_one_subscription() {
    let mut original = Barrier::new(scope(1, Role::Writer));
    let receipt = snapshot(&mut original, 0);
    let (_, permit) = original.applied(&receipt, 0).unwrap();
    for other in foreign_scopes().into_iter().chain([scope(2, Role::Writer)]) {
        let writer = other.role == Role::Writer;
        let mut gate = Barrier::new(other);
        let own = snapshot(&mut gate, 0);
        assert!(gate.applied(&receipt, 0).is_none());
        let (_, new) = gate.applied(&own, 0).unwrap();
        assert_eq!(new.is_some(), writer);
        assert!(!gate.allows(permit.as_ref().unwrap()));
    }
}

#[test]
fn promotion_is_explicit_exclusive_and_invalidates_the_read() {
    let mut writer = Some(1);
    let mut reader = Barrier::new(scope(2, Role::Reader));
    let mut other = Barrier::new(scope(3, Role::Reader));
    let receipt = snapshot(&mut reader, 5);
    let (proof, permit) = reader.applied(&receipt, 5).unwrap();
    assert!(permit.is_none());
    let waiting = snapshot(&mut other, 5);
    assert!(!reader.promote(&proof.subscription, &mut writer));
    assert_eq!(writer, Some(1));
    writer = None;
    assert!(!reader.promote(&waiting.subscription, &mut writer));
    assert!(reader.promote(&proof.subscription, &mut writer));
    assert!(!other.promote(&waiting.subscription, &mut writer));
    assert_eq!(writer, Some(2));
    assert!(reader.applied(&receipt, 5).is_none());
    let (_, permit) = ready(&mut reader, 5);
    assert!(reader.allows(&permit));
    assert!(!other.allows(&permit));
}

#[test]
fn only_the_last_applied_projection_can_cross_a_disconnect() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (base, old) = ready(&mut gate, 4);
    assert!(gate.event(&base.subscription, 5));
    assert!(gate.event(&base.subscription, 6));
    let proof = gate.advance(&base, 5).unwrap();
    assert!(gate.advance(&base, 6).is_none());
    assert!(gate.advance(&proof, 7).is_none());
    let detached = gate.detach().unwrap();
    let mut back = Barrier::new(scope(2, Role::Writer));
    let (sub, read) = back.subscribe(7, Some((detached, &proof)), [5, 6, 7]).unwrap();
    assert_eq!(read, Read::Replay { after: 5 });
    let receipt = back.delivered(&sub).unwrap();
    assert!(back.applied(&receipt, 6).is_none());
    let (_, current) = back.applied(&receipt, 7).unwrap();
    assert!(!back.allows(&old));
    assert!(back.allows(&current.unwrap()));
}

#[test]
fn replay_requires_continuity_and_the_same_live_client() {
    let resume = |next, events: &[u64], head| {
        let mut gate = Barrier::new(scope(1, Role::Writer));
        let (proof, _) = ready(&mut gate, 5);
        let mut back = Barrier::new(next);
        back.subscribe(head, Some((gate.detach().unwrap(), &proof)), events.iter().copied()).unwrap().1
    };
    for other in foreign_scopes() {
        assert_eq!(resume(Scope { connection: 2, ..other }, &[], 5), Read::Snapshot);
    }
    let next = scope(2, Role::Writer);
    assert_eq!(resume(next.clone(), &[], 5), Read::Replay { after: 5 });
    assert_eq!(resume(next.clone(), &[], 4), Read::Snapshot);
    for events in [&[][..], &[7], &[6], &[6, 6, 7], &[6, 8], &[6, 7, 8]] {
        assert_eq!(resume(next.clone(), events, 7), Read::Snapshot);
    }
}

#[test]
fn a_missing_or_stale_projection_cannot_buy_an_empty_replay() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (stale, _) = ready(&mut gate, 5);
    let (current, _) = ready(&mut gate, 5);
    let mut next = Barrier::new(scope(2, Role::Writer));
    let (sub, read) = next.subscribe(5, Some((gate.detach().unwrap(), &stale)), []).unwrap();
    assert_eq!(read, Read::Snapshot);
    assert!(next.delivered(&current.subscription).is_none());
    assert!(next.delivered(&sub).is_some());
    assert!(next.detach().is_none(), "seconde coupure avant application");
}

#[test]
fn live_gaps_and_overflow_fail_closed() {
    for (cursor, seq) in [(1, 1), (1, 3), (u64::MAX, 0)] {
        let mut gate = Barrier::new(scope(1, Role::Writer));
        let (proof, permit) = ready(&mut gate, cursor);
        assert!(!gate.event(&proof.subscription, seq));
        assert!(!gate.allows(&permit));
        assert!(gate.detach().is_none());
    }
    let mut gate = Barrier::new(scope(1, Role::Writer));
    gate.epoch = u64::MAX - 1;
    let (_, permit) = ready(&mut gate, 0);
    assert!(gate.subscribe(0, None, []).is_none());
    assert!(!gate.allows(&permit));
}

#[test]
fn identical_numbers_cannot_transfer_a_decision_or_a_projection() {
    // Même si une place est recréée avec les mêmes numéros, elle ne détient
    // aucune des poignées de l'ancienne.
    let mut previous = Barrier::new(scope(1, Role::Writer));
    let (foreign, delayed) = ready(&mut previous, 0);
    let mut replaced = Barrier::new(scope(1, Role::Writer));
    let (_, own) = ready(&mut replaced, 0);
    assert!(replaced.allows(&own));
    assert!(!replaced.allows(&delayed));
    let mut back = Barrier::new(scope(2, Role::Writer));
    let detached = replaced.detach().unwrap();
    let (_, read) = back.subscribe(0, Some((detached, &foreign)), []).unwrap();
    assert_eq!(read, Read::Snapshot);
}

#[test]
fn failed_refresh_requires_a_new_snapshot_and_a_new_decision() {
    let mut writer = Barrier::new(scope(1, Role::Writer));
    let (_, before) = ready(&mut writer, 12);
    let (refresh, _) = writer.subscribe(12, None, []).unwrap();
    assert!(writer.revoke(&refresh));
    assert!(!writer.allows(&before));
    assert!(writer.delivered(&refresh).is_none());
    let mut foreign = Barrier::new(scope(2, Role::Writer));
    let (proof, _) = ready(&mut foreign, 12);
    let (retry, read) = writer.subscribe(12, Some((foreign.detach().unwrap(), &proof)), []).unwrap();
    assert_eq!(read, Read::Snapshot);
    let receipt = writer.delivered(&retry).unwrap();
    let (_, after) = writer.applied(&receipt, 12).unwrap();
    assert!(writer.allows(&after.unwrap()));
    assert!(!writer.allows(&before));
}

#[test]
fn an_older_proof_of_the_same_subscription_cannot_resume() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (old, _) = ready(&mut gate, 4);
    assert!(gate.event(&old.subscription, 5));
    assert!(gate.advance(&old, 5).is_some());
    let mut back = Barrier::new(scope(2, Role::Writer));
    let (_, read) = back.subscribe(5, Some((gate.detach().unwrap(), &old)), [5]).unwrap();
    assert_eq!(read, Read::Snapshot);
}

#[test]
fn contiguous_application_cannot_pass_delivery() {
    let mut gate = Barrier::new(scope(1, Role::Writer));
    let (proof, _) = ready(&mut gate, 4);
    assert!(gate.advance(&proof, 5).is_none());
    assert!(gate.event(&proof.subscription, 5));
    assert!(gate.advance(&proof, 5).is_some());
}
