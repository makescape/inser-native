use super::proof::{Admission, Birth, Delivery, End, Turn};
use super::*;
use crate::compose::references::sent::quote_key_digest;
use inser_core::harness::ssh::{Failure, Seal, StopTurn, digest};
use serde_json::{Value, json};

const TASK: &str = "desk-ssh-recette";
const START: Birth = Birth { seq: 10, ms: 175 };
const TURN: Turn = Turn { seq: 11, number: 1, end: None };

fn target(kind: HarnessKind) -> Target {
    Target {
        kind, destination: "agent@verger".into(), engine: "opencode".into(),
        package: "/opt/agents".into(), manifest_sha256: "ab".repeat(32),
        project: "/home/agent/été".into(),
    }
}

fn first(t: &Target) -> Receipt {
    let identity: Seal = serde_json::from_value(json!({
        "machine":"cd".repeat(32), "profile":[132, 57],
    })).unwrap();
    Receipt::first(t, &identity, &"ef".repeat(32), &receipt::new_key())
}

#[test]
fn ssh_task_id_survives_kernel_start_admission_redaction() {
    // Dans le reçu de départ, le Kernel masque « sk- » suivi d'au moins
    // 32 caractères de jeton, même en fin du mot « desk ».
    for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
        let t = target(kind);
        let r = first(&t);
        let storage = Storage::memory();
        assert!(inser_core::harness::is_task_id(&r.task));
        assert!(r.task.strip_prefix("desk-").unwrap().len() < 32);
        assert!(r.task.strip_prefix("desk-ssh-").unwrap().bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
        r.save(&storage, &t).unwrap();
        let stored = Receipt::load(&storage, &t).unwrap().unwrap();
        assert_eq!(stored.task, r.task);
        assert_eq!(stored.accepted(), None);
    }
}

#[test]
fn ssh_legacy_receipts_keep_the_original_task_and_require_a_matching_admission() {
    let t = target(HarnessKind::Kernel);
    let storage = Storage::memory();
    let mut r = first(&t);
    r.task = format!("desk-ssh-{}", "ab".repeat(16));
    r.save(&storage, &t).unwrap();
    let restored = Receipt::load(&storage, &t).unwrap().unwrap();
    assert_eq!(restored.task, r.task);
    assert_eq!(restored.key, r.key);
    let mut reply = json!({"admitted":true,"taskId":"de[secret expurgé]","state":"started","turnStarted":true});
    assert!(proof::admission(&reply, &restored.task).is_err());
    reply["taskId"] = r.task.clone().into();
    assert!(matches!(proof::admission(&reply, &restored.task), Ok(Admission::Started)));
    for suffix in ["a".repeat(26), "a".repeat(28), "z".repeat(32), "-".repeat(27)] {
        r.task = format!("desk-ssh-{suffix}");
        assert!(r.save(&storage, &t).is_err());
    }
}

#[test]
fn the_ssh_target_is_private_opt_in_and_independent_from_pending_receipts() {
    let home = tempfile::tempdir().unwrap();
    let storage = Storage::dir(home.path());
    let t = target(HarnessKind::Kernel);
    assert!(remembered(&storage).unwrap().is_none());
    remember(&storage, &t).unwrap();
    assert!(remembered(&storage).unwrap().as_ref() == Some(&t));
    let mut invalid = t.clone();
    invalid.destination = "bad option".into();
    assert!(remember(&storage, &invalid).is_err());
    assert!(remembered(&storage).unwrap().as_ref() == Some(&t));

    let record = first(&t);
    record.save(&storage, &t).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for entry in home.path().read_dir().unwrap().flatten() {
            if entry.path().extension().is_some_and(|s| s == "json") {
                assert_eq!(entry.metadata().unwrap().mode() & 0o777, 0o600);
            }
        }
    }
    forget(&storage).unwrap();
    assert!(remembered(&storage).unwrap().is_none());
    assert!(Receipt::load(&storage, &t).unwrap().is_some());
    assert!(Receipt::load(&storage, &target(HarnessKind::Bash)).unwrap().is_none());
    assert!(Receipt::load(&Storage::memory(), &t).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn ssh_preferences_are_not_read_through_a_link_or_from_a_shared_file() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::dir(dir.path());
    remember(&storage, &target(HarnessKind::Kernel)).unwrap();
    let path = storage.key_path("inser.agents.ssh.target").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(remembered(&storage).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(&path, &elsewhere).unwrap();
    symlink(elsewhere, path).unwrap();
    assert!(remembered(&storage).is_err());
}

#[test]
fn ssh_rejects_malformed_and_oversized_saved_targets() {
    let storage = Storage::memory();
    let t = target(HarnessKind::Bash);
    let mut value = serde_json::to_value(t).unwrap();
    value["secret"] = "stray field".into();
    for invalid in [value.to_string(), " ".repeat(32769), String::from("{")] {
        storage.set("inser.agents.ssh.target", &invalid).unwrap();
        assert!(remembered(&storage).is_err());
    }
}

#[test]
fn ssh_update_to_the_verified_package_does_not_forget_a_lost_ack_or_accept_a_different_host() {
    let t = target(HarnessKind::Kernel);
    let storage = Storage::memory();
    let mut record = first(&t);
    assert!(record.accepted().is_none());
    record.birth = Some(START);
    assert_eq!(record.accepted(), Some(digest(&record.key)));
    let next = receipt::new_key();
    record.follow(22, &next);
    assert!(record.accepted().is_none());
    record.save(&storage, &t).unwrap();
    let raw = storage.get(&Receipt::name(&t)).unwrap();
    assert!(!raw.contains(&t.project) && !raw.contains(&t.destination));
    let mut updated = t.clone();
    updated.manifest_sha256 = "11".repeat(32);
    updated.package = "/opt/new".into();
    let mut restored = Receipt::load(&storage, &updated).unwrap().unwrap();
    assert!(restored.accepted().is_none());
    assert_eq!(restored.pending.as_ref().unwrap().after, 22);
    restored.confirm_follow().unwrap();
    assert_eq!(restored.accepted(), Some(digest(&next)));
    restored.save(&storage, &updated).unwrap();
    assert_eq!(Receipt::load(&storage, &t).unwrap().unwrap().accepted(), Some(digest(&next)));
    for changed in [
        Target { destination: "agent@elsewhere".into(), ..t.clone() },
        Target { engine: "codex".into(), ..t.clone() },
        Target { project: "/other".into(), ..t.clone() },
        target(HarnessKind::Bash),
    ] {
        storage.set(&Receipt::name(&changed), &raw).unwrap();
        assert!(Receipt::load(&storage, &changed).is_err());
    }
    restored.follow(START.seq, &next);
    assert!(restored.save(&storage, &updated).is_err());
}

#[test]
fn ssh_stop_guard_binds_the_original_click_and_rejects_an_invalid_physical_turn() {
    for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
        let mut r = first(&target(kind));
        r.birth = Some(START);
        let observe = |turn, phase| operation::Seen::new(&r, phase, Some(turn), None);
        let clicked = observe(TURN, Phase::Running);
        let request = clicked.stop_guard().unwrap();
        assert_eq!(request, StopTurn {
            task_id: r.task.clone(), expected_created: START.seq, expected_created_ms: START.ms,
            expected_turn: 1, expected_started_seq: TURN.seq,
        });
        for count in [0, -1, i64::from(u32::MAX) + 1] {
            assert!(observe(Turn { number: count, ..TURN }, Phase::Running).stop_guard().is_err());
        }
        assert_eq!(observe(Turn { number: i64::from(u32::MAX), ..TURN }, Phase::Waiting)
            .stop_guard().unwrap().expected_turn, u32::MAX);
        assert!(observe(TURN, Phase::Idle).stop_guard().is_err());
        assert!(observe(Turn { end: Some(End::Finished), ..TURN }, Phase::Running).stop_guard().is_err());
        let next = observe(Turn { number: 2, seq: 14, end: Some(End::Interrupted) }, Phase::Idle);
        assert!(!clicked.same_turn(&next));
        assert!(clicked.needs_stop(&next).is_err());
        assert_eq!(clicked.stop_guard().unwrap(), request);
    }
}

#[test]
fn ssh_stop_refused_or_lost_never_implies_a_success_or_masks_a_verified_result() {
    let mut view = View { phase: Phase::Running, ..Default::default() };
    operation::stop_status(&mut view, Some(Ok(true)));
    let requested = view.detail.take();
    for answer in [Err(Failure::Refused), Err(Failure::Lost), Ok(false)] {
        for phase in [Phase::Running, Phase::Idle] {
            view.phase = phase;
            view.detail = None;
            operation::stop_status(&mut view, Some(answer));
            assert!(view.detail.is_some());
            assert_ne!(view.detail, requested);
            assert_ne!(view.detail, End::Interrupted.detail());
            for end in [End::Failed, End::Interrupted] {
                view.detail = end.detail();
                operation::stop_status(&mut view, Some(answer));
                assert_eq!(view.detail, end.detail());
            }
        }
    }
}

#[test]
fn ssh_stop_preflight_returns_the_finished_turn_without_sending_stop() {
    let mut r = first(&target(HarnessKind::Bash));
    r.birth = Some(START);
    let seen = |phase| operation::Seen::new(&r, phase, Some(TURN), None);
    for phase in [Phase::Running, Phase::Waiting] {
        assert_eq!(seen(phase).needs_stop(&seen(phase)), Ok(true));
        assert_eq!(seen(phase).needs_stop(&seen(Phase::Idle)), Ok(false));
        for end in [End::Finished, End::Interrupted, End::Failed] {
            let done = Turn { end: Some(end), ..TURN };
            for after in [phase, Phase::Idle] {
                assert_eq!(seen(phase).needs_stop(&operation::Seen::new(&r, after, Some(done), None)), Ok(false));
            }
        }
    }
}

#[test]
fn ssh_stop_status_needs_evidence_beyond_an_idle_and_an_ack() {
    let response = Message { user: false, text: "Abricot".to_string() };
    let mut view = View { phase: Phase::Idle, messages: vec![response.clone()], ..Default::default() };
    operation::stop_status(&mut view, None);
    let completed = view.detail.take();
    assert!(completed.is_some());
    assert_eq!(view.messages, [response]);
    for ack in [true, false] {
        operation::stop_status(&mut view, Some(Ok(ack)));
        assert!(view.detail.is_some());
        assert_ne!(view.detail, completed);
        assert_ne!(view.detail, End::Interrupted.detail());
        view.detail = End::Interrupted.detail();
        operation::stop_status(&mut view, Some(Ok(ack)));
        assert_eq!(view.detail.take(), End::Interrupted.detail());
    }
    view.phase = Phase::Running;
    operation::stop_status(&mut view, Some(Ok(true)));
    assert!(view.detail.is_some());
    assert_ne!(view.detail, End::Interrupted.detail());
    assert_ne!(view.detail, completed);
}

#[test]
fn ssh_stop_preflight_never_retargets_or_treats_an_unverified_turn_as_finished() {
    let t = target(HarnessKind::Kernel);
    let mut r = first(&t);
    r.birth = Some(START);
    let before = operation::Seen::new(&r, Phase::Running, Some(TURN), Some(1));
    for phase in [Phase::Running, Phase::Idle] {
        let changed = |record: &Receipt, turn, revision| {
            assert!(before.needs_stop(&operation::Seen::new(record, phase, turn, revision)).is_err());
        };
        changed(&r, None, Some(1));
        changed(&r, Some(Turn { number: 2, ..TURN }), Some(1));
        changed(&r, Some(Turn { seq: 12, ..TURN }), Some(1));
        changed(&r, Some(TURN), Some(2));
        changed(&r, Some(TURN), None);
        let mut other = first(&t);
        other.birth = r.birth;
        other.task.clone_from(&r.task);
        changed(&other, Some(TURN), Some(1));
        other.key.clone_from(&r.key);
        other.birth = Some(Birth { ms: START.ms + 1, ..START });
        changed(&other, Some(TURN), Some(1));
        other.birth = r.birth;
        other.follow(TURN.seq, &receipt::new_key());
        changed(&other, Some(TURN), Some(1));
    }
    for phase in [Phase::Starting, Phase::Waiting, Phase::Uncertain, Phase::Failed, Phase::Closed] {
        assert!(before.needs_stop(&operation::Seen::new(&r, phase, Some(TURN), Some(1))).is_err());
    }
    let ended = Turn { end: Some(End::Finished), ..TURN };
    let finalizing = operation::Seen::new(&r, Phase::Running, Some(ended), Some(1));
    assert!(finalizing.needs_stop(&operation::Seen::new(&r, Phase::Idle, Some(TURN), Some(1))).is_err());
}

#[test]
fn dev_ins_282_bash_reopens_only_after_a_durable_end_of_the_physical_turn() {
    let last = |rows| proof::last_start(rows, TASK, START, HarnessKind::Bash);
    let begin = json!({"taskId":TASK,"seq":49,"tsMs":176,"turn":3,"kind":"turn.started"});
    let mut end = json!({"taskId":TASK,"seq":51,"tsMs":177,"turn":3,
        "kind":"turn.interrupted","payload":{"startedSeq":49}});
    assert_eq!(last(json!([end,begin])), Ok(Turn { seq:49, number:3, end:Some(End::Interrupted) }));
    end["kind"] = "turn.finished".into();
    assert_eq!(last(json!([end,begin])).unwrap().end, Some(End::Finished));
    end["kind"] = "turn.failed".into();
    assert_eq!(last(json!([end,begin])).unwrap().end, Some(End::Failed));
    for wrong in [json!(46), json!("49"), Value::Null] {
        end["payload"]["startedSeq"] = wrong;
        assert!(last(json!([end,begin])).is_err());
    }
    end["payload"] = json!({});
    assert!(last(json!([end,begin])).is_err());
    assert!(last(json!([begin])).unwrap().end.is_none());
}

#[test]
fn dev_ins_282_kernel_reopens_only_a_delivered_and_accepted_interruption() {
    let finish = |rows, number, seq| proof::kernel_interruption(rows, TASK, START,
        Turn { seq, number, end: Some(End::Interrupted) });
    let event = |seq: i64, turn: Option<i64>, kind: &str, payload: Value| {
        json!({"taskId":TASK, "turn":turn, "seq":seq, "tsMs":176, "kind":kind, "payload":payload})
    };
    let stopped = |n| event(51, Some(n), "turn.failed", json!({"reason":"interrupted"}));
    let accepted = |n| event(49, Some(n), "turn.prompt_accepted", json!({}));
    let first = json!([stopped(1), accepted(1), event(43, Some(1), "turn.started", json!({})),
        event(41, None, "session.start_admitted", json!({}))]);
    assert!(finish(first.clone(), 1, 43));
    for field in ["admissionPending", "admissionId"] {
        let mut uncertain = first.clone();
        uncertain[2]["payload"][field] = Value::Null;
        assert!(!finish(uncertain, 1, 43));
    }
    let linked = json!({"admissionId":"a6"});
    let follow = json!([stopped(6), accepted(6), event(44, Some(6), "turn.admission_dispatched", linked.clone()),
        event(43, Some(6), "turn.started", json!({"admissionId":"a6","admissionPending":true})),
        event(42, None, "turn.queued_by_user", linked), event(40, Some(5), "turn.finished", json!({}))]);
    assert!(finish(follow.clone(), 6, 43));
    assert!(!finish(follow.clone(), 6, 44));
    for (index, key, wrong) in [
        (0,"kind", json!("turn.interrupted")), (0,"payload", json!({"reason":"failed"})),
        (1,"turn", json!(5)), (1,"seq", json!(44)), (1,"kind", json!("turn.admission_dispatched")),
        (2,"payload", json!({"admissionId":"a5"})), (2,"taskId", json!("other")),
        (3,"payload", json!({"admissionId":"a6"})), (4,"payload", json!({"truncated":true})),
        (5,"turn", json!(6)),
    ] {
        let mut invalid = follow.clone();
        invalid[index][key] = wrong;
        assert!(!finish(invalid, 6, 43), "{index} {key}");
    }
    for (rows, number) in [(first, 1), (follow, 6)] {
        for index in 0..rows.as_array().unwrap().len() {
            let mut short = rows.clone();
            short.as_array_mut().unwrap().remove(index);
            assert!(!finish(short, number, 43), "missing {index}");
        }
    }
}

#[test]
fn ssh_kernel_attributes_only_the_same_turn_ending_from_the_journal() {
    let last = |rows| proof::last_start(rows, TASK, START, HarnessKind::Kernel);
    let started = json!({"taskId":TASK,"seq":11,"tsMs":176,"turn":1,"kind":"turn.started"});
    let mut end = json!({"taskId":TASK,"seq":12,"tsMs":177,"turn":1,"kind":"turn.failed",
        "payload":{"reason":"interrupted"}});
    assert_eq!(last(json!([end,started])).unwrap().end, Some(End::Interrupted));
    end["payload"] = json!({"error":"interrupted"});
    assert_eq!(last(json!([end,started])).unwrap().end, Some(End::Failed));
    end["kind"] = "turn.finished".into();
    assert_eq!(last(json!([end,started])).unwrap().end, Some(End::Finished));
    end["kind"] = "turn.interrupted".into();
    assert_eq!(last(json!([end,started])).unwrap().end, Some(End::Interrupted));
    let later = json!({"taskId":TASK,"seq":13,"tsMs":180,"turn":2,"kind":"turn.started"});
    assert_eq!(last(json!([later,end])), Ok(Turn { seq:13, number:2, end:None }));
    for rows in [json!([started,end]), json!([end]), json!([later,started,end])] {
        assert!(last(rows).is_err());
    }
    for (field, value) in [("turn",json!(2)), ("taskId",json!("desk-other")), ("seq",json!(11))] {
        let mut invalid = end.clone();
        invalid[field] = value;
        assert!(last(json!([invalid,started])).is_err());
    }
}

#[test]
fn ssh_bash_requires_the_structured_system_notice_even_after_an_idle_or_partial_answer() {
    let partial = json!({"role":"assistant","turn":1,"content":[{"type":"text","text":"turn.interrupted"}]});
    let stop = json!({"role":"system","turn":1,"content":[{"type":"notice","kind":"turn.interrupted"}]});
    let failed = json!({"role":"system","turn":1,"content":[{"type":"notice","kind":"turn.failed"}]});
    assert_eq!(proof::bash_end(&json!([partial]),1), Ok(None));
    assert_eq!(proof::bash_end(&json!([partial,stop]),1), Ok(Some(End::Interrupted)));
    assert_eq!(proof::bash_end(&json!([partial,stop]),2), Ok(None));
    assert_eq!(proof::bash_end(&json!([partial,failed]),1), Ok(Some(End::Failed)));
    assert!(proof::bash_end(&json!([failed,stop]),1).is_err());
    let mut other = stop;
    other["role"] = "assistant".into();
    assert_eq!(proof::bash_end(&json!([other]),1), Ok(None));
    other["turn"] = 2.into();
    assert!(proof::bash_end(&json!([other]),1).is_err());
}

#[test]
fn ssh_never_detaches_a_pending_message_or_another_session() {
    let t = target(HarnessKind::Kernel);
    let mut r = first(&t);
    r.birth = Some(START);
    for phase in [
        Phase::Empty, Phase::Starting, Phase::Running, Phase::Waiting,
        Phase::Idle, Phase::Closed, Phase::Failed, Phase::Uncertain, Phase::Resumable,
    ] {
        let seen = operation::Seen::new(&r, phase, Some(TURN), None);
        assert_eq!(seen.may_reset(&r), matches!(phase, Phase::Closed | Phase::Failed | Phase::Resumable));
        assert!(!seen.may_reset(&first(&t)));
        r.follow(12, &receipt::new_key());
        assert!(!seen.may_reset(&r));
        r.pending = None;
    }
}

#[test]
fn ssh_reloads_only_the_expected_folder_and_first_turn() {
    for kind in [HarnessKind::Bash, HarnessKind::Kernel] {
        let t = target(kind);
        let worktree = (kind == HarnessKind::Kernel).then_some(t.project.as_str());
        let row = json!({
            "taskId":TASK, "kind":"task.created", "seq":10, "tsMs":175,
            "payload":{"repo":t.project,"inPlace":true,"worktree":worktree,"engine":"opencode"},
        });
        assert!(proof::creation(json!([row]), &t, TASK).unwrap() == START);
        for (field, wrong) in [
            ("repo", json!("/moved")), ("inPlace", json!(false)),
            ("worktree", json!("/elsewhere")), ("engine", json!("codex")),
        ] {
            let mut changed = row.clone();
            changed["payload"][field] = wrong;
            assert!(proof::creation(json!([changed]), &t, TASK).is_err());
        }
        assert!(proof::creation(json!([row, row]), &t, TASK).is_err());
        assert!(proof::creation(json!([row]), &t, "desk-other").is_err());
        let mut abbreviated = row.clone();
        abbreviated["payload"].as_object_mut().unwrap().remove("worktree");
        assert!(proof::creation(json!([abbreviated]), &t, TASK).is_err());
        if kind == HarnessKind::Kernel {
            let mut projected = row.clone();
            projected["payload"]["truncated"] = "…".into();
            assert!(proof::creation(json!([projected]), &t, TASK).is_err());
            projected["payload"]["sessionPathsComplete"] = true.into();
            assert!(proof::creation(json!([projected]), &t, TASK).unwrap() == START);
        }
        let turn = json!({"taskId":TASK, "kind":"turn.started", "seq":11, "turn":1, "tsMs":176});
        assert_eq!(proof::last_start(json!([turn]), TASK, START, kind), Ok(TURN));
        assert!(proof::last_start(json!([turn]), TASK, Birth {seq:12,ms:175}, kind).is_err());
    }
}

#[test]
fn ssh_a_follow_up_never_overrides_plan_or_an_unverified_mode() {
    let kernel = HarnessKind::Kernel;
    let bash = HarnessKind::Bash;
    let mut created = json!({"taskId":TASK,"seq":10,"tsMs":175,
        "kind":"task.created","payload":{"permissionMode":"auto"}});
    let mut changed = json!({"taskId":TASK,"seq":28,"tsMs":182,
        "kind":"task.mode_changed","payload":{"to":"auto"}});
    let verify = |row:&Value, kind| proof::auto_mode(json!([row]),kind,TASK,START);
    assert!(verify(&created,kernel).is_ok());
    assert!(verify(&created,bash).is_ok());
    assert!(verify(&changed,kernel).is_ok());
    assert!(verify(&changed,bash).is_err());
    for mode in [json!("plan"),json!("full"),Value::Null] {
        created["payload"]["permissionMode"] = mode.clone();
        changed["payload"]["to"] = mode;
        assert!(verify(&created,kernel).is_err());
        assert!(verify(&created,bash).is_err());
        assert!(verify(&changed,kernel).is_err());
    }
    changed["payload"]["to"] = "auto".into();
    changed["seq"] = 9.into();
    assert!(verify(&changed,kernel).is_err());
    changed["seq"] = 28.into();
    changed["taskId"] = "desk-other".into();
    assert!(verify(&changed,kernel).is_err());
    assert!(proof::auto_mode(json!([]),kernel,TASK,START).is_err());
}

#[test]
fn ssh_start_does_not_confuse_a_preparation_with_a_started_turn() {
    let mut answer = json!({"admitted":true, "taskId":TASK, "state":"starting", "turnStarted":false});
    assert!(matches!(proof::admission(&answer, TASK), Ok(Admission::Preparing)));
    answer["state"] = "started".into();
    assert!(proof::admission(&answer, TASK).is_err());
    answer["turnStarted"] = true.into();
    assert!(matches!(proof::admission(&answer, TASK), Ok(Admission::Started)));
    assert!(proof::admission(&answer, "desk-other").is_err());
    assert!(matches!(proof::admission(&json!({"admitted":false}), TASK), Ok(Admission::Unknown)));
    assert!(proof::admission(&Value::Null, TASK).is_err());
}

#[test]
fn kernel_ssh_matches_the_dispatch_to_the_exact_queued_admission_after_reconnect() {
    let key = receipt::new_key();
    let admission = json!({"taskId":TASK,"kind":"turn.queued_by_user","seq":22,"tsMs":180,
        "payload":{"idempotencyKeyDigest":quote_key_digest(false,&key),"admissionId":"abc"}});
    let sent = json!({"taskId":TASK,"kind":"turn.admission_dispatched","seq":24,"tsMs":182,
        "turn":2,"payload":{"admissionId":"abc"}});
    let failed = json!({"taskId":TASK,"kind":"turn.admission_failed","seq":25,"tsMs":183,
        "payload":{"admissionId":"abc"}});
    let verify = |rows| proof::acknowledged(rows, HarnessKind::Kernel, TASK, &key, 21);
    assert_eq!(verify(json!([admission])), Ok(Delivery::Queued));
    assert_eq!(verify(json!([sent])), Ok(Delivery::Unknown));
    assert_eq!(verify(json!([sent, admission])), Ok(Delivery::Dispatched));
    assert_eq!(verify(json!([failed, admission])), Ok(Delivery::Refused));
    assert!(verify(json!([failed, sent, admission])).is_err());
    assert!(verify(json!([sent, admission, admission])).is_err());
    let mut unrelated = sent;
    unrelated["payload"]["admissionId"] = "xyz".into();
    assert_eq!(verify(json!([unrelated, admission])), Ok(Delivery::Queued));
}

#[test]
fn bash_ssh_only_accepts_one_matching_physical_start() {
    let key = receipt::new_key();
    let row = json!({"taskId":TASK, "kind":"turn.started", "seq":20,"turn":2, "tsMs":177,
        "payload":{"idempotencyKeyDigest":quote_key_digest(true,&key)}});
    let verify = |rows, after| proof::acknowledged(rows, HarnessKind::Bash, TASK, &key, after);
    assert_eq!(verify(json!([row]), 11), Ok(Delivery::Dispatched));
    assert!(verify(json!([row]), 20).is_err());
    assert!(verify(json!([row, row]), 11).is_err());
    let mut other = row;
    other["taskId"] = "desk-other".into();
    assert!(verify(json!([other]), 11).is_err());
}

#[test]
fn dev_ins_282_ssh_missing_from_live_kernel_needs_one_matching_non_archived_listing() {
    let k = target(HarnessKind::Kernel);
    let b = target(HarnessKind::Bash);
    let mut snapshot = json!({"tasks":[],"questions":[],"cards":[]});
    assert!(proof::state(&snapshot,&k,TASK).unwrap().resume_candidate);
    assert!(!proof::state(&snapshot,&b,TASK).unwrap().resume_candidate);
    snapshot["cards"] = json!([{"taskId":TASK}]);
    assert!(!proof::state(&snapshot,&k,TASK).unwrap().resume_candidate);
    let entry = json!({"taskId":TASK,"engine":"opencode","instance":"opencode","account":null,
        "createdAtMs":175,"repo":k.project,"archived":false});
    let valid = |entries| proof::kernel_listing(&entries, &k, TASK, START).unwrap();
    assert!(valid(json!([entry])));
    assert!(!valid(json!([])));
    assert!(!valid(json!([entry,entry])));
    for (field, wrong) in [
        ("engine", json!("codex")), ("instance", json!("other")), ("repo", json!("/moved")),
        ("taskId", json!("another")), ("createdAtMs", json!(177)), ("account", json!("other")),
        ("archived", json!(true)), ("archived", Value::Null),
    ] {
        let mut bad = entry.clone();
        bad[field] = wrong;
        assert!(!valid(json!([bad])), "{field}");
        let mut partial = entry.clone();
        partial.as_object_mut().unwrap().remove(field);
        assert!(!valid(json!([partial])), "missing {field}");
    }
}

#[test]
fn dev_ins_282_ssh_reopen_requires_both_incarnation_and_last_sequence() {
    let b = target(HarnessKind::Bash);
    let closed = json!({"taskId":TASK,"engine":"opencode","instance":"opencode","repo":b.project,"state":"closed"});
    let mut snapshot = json!({"tasks":[closed],"questions":[],"cards":[]});
    let candidate = |snap: &Value| proof::state(snap,&b,TASK).unwrap().resume_candidate;
    assert!(candidate(&snapshot));
    snapshot["questions"] = json!([{"taskId":TASK}]);
    assert!(!candidate(&snapshot));
    snapshot["questions"] = json!([]);
    for flag in [json!(true), json!("false"), Value::Null] {
        snapshot["tasks"][0]["archived"] = flag;
        assert!(!candidate(&snapshot));
    }
    let mut record = first(&b);
    record.birth = Some(START);
    let done = Turn { end:Some(End::Finished), ..TURN };
    let head = json!({"taskId":TASK,"turn":1,"seq":13,"tsMs":178,"kind":"task.engine_exited"});
    assert_eq!(proof::head(json!([head]), TASK, done), Ok(13));
    assert!(proof::head(json!([head]), TASK, TURN).is_err());
    assert!(proof::head(json!([head]), "other", done).is_err());
    assert!(proof::head(json!([head,head]), TASK, done).is_err());
    let mut observed = operation::Seen::new(&record,Phase::Resumable,Some(done),Some(2));
    assert!(observed.resume_guard().is_err());
    observed.resume_head = Some(13);
    let (guard, last) = observed.resume_guard().unwrap();
    assert_eq!((guard.task_id,guard.expected_created,guard.expected_created_ms,
        guard.expected_turn,guard.expected_started_seq,last),
        (record.task.clone(),10,175,1,11,13));
    assert!(observed.stop_guard().is_err());
    let mut changed = observed.clone();
    changed.resume_head = Some(14);
    assert!(observed != changed);
    record.follow(11, &receipt::new_key());
    let mut pending = operation::Seen::new(&record,Phase::Resumable,Some(done),Some(2));
    pending.resume_head = Some(13);
    assert!(pending.resume_guard().is_err());
}

#[test]
fn dev_ins_282_ssh_claude_bash_checks_its_canonical_engine_on_reconnect() {
    let mut t = target(HarnessKind::Bash);
    t.engine = "claude".into();
    let mut snapshot = json!({"tasks":[{
        "taskId":TASK, "engine":"claude-bash", "instance":"claude-bash", "account":"cli",
        "repo":t.project, "state":"closed", "conversationHistoryRevision":3,
    }],"cards":[],"questions":[]});
    let view = proof::state(&snapshot, &t, TASK).expect("native Claude Code on Bash");
    assert!(view.resume_candidate && view.revision == Some(3));
    let created = json!({"taskId":TASK,"kind":"task.created","seq":10,"tsMs":175,
        "payload":{"repo":t.project,"inPlace":true,"worktree":null,"engine":"claude-bash"}});
    assert!(proof::creation(json!([created]), &t, TASK).is_ok());
    snapshot["tasks"][0]["instance"] = "custom".into();
    assert!(proof::state(&snapshot, &t, TASK).is_err());
    let mut k = target(HarnessKind::Kernel);
    k.engine = "claude".into();
    snapshot["tasks"][0]["instance"] = "claude-bash".into();
    snapshot["tasks"][0]["isolation"] = "kernel".into();
    snapshot["tasks"][0]["account"] = "default".into();
    snapshot["tasks"][0].as_object_mut().unwrap().remove("conversationHistoryRevision");
    assert!(proof::state(&snapshot, &k, TASK).is_err());
}

#[test]
fn ssh_state_is_scoped_to_the_task_engine_account_and_pending_cards() {
    for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
        let t = target(kind);
        let mut snapshot = json!({"tasks":[{
            "taskId":TASK,"engine":"opencode","instance":"opencode","state":"idle",
            "isolation":"kernel","repo":t.project,
        }],"cards":[{"taskId":"desk-another"}],"questions":[]});
        let phase = |s: &Value| proof::state(s,&t,TASK).map(|v| v.phase);
        assert_eq!(phase(&snapshot), Ok(Phase::Idle));
        snapshot["questions"] = json!([{"taskId":TASK}]);
        assert_eq!(phase(&snapshot), Ok(Phase::Waiting));
        snapshot["questions"] = json!([]);
        for (field, changed) in [
            ("repo",json!("/other")),("engine",json!("codex")),("account",json!("other")),
            ("state",json!("unexpected")),("instance",json!("custom")),
            ("conversationHistoryRevision",json!(u64::MAX)),
        ] {
            let mut wrong = snapshot.clone();
            wrong["tasks"][0][field] = changed;
            assert!(phase(&wrong).is_err());
        }
        snapshot["tasks"] = json!([]);
        assert_eq!(phase(&snapshot), Ok(Phase::Closed));
    }
}

#[test]
fn ssh_only_projects_visible_user_and_assistant_blocks() {
    let rows = json!([
        {"role":"user","content":[{"type":"text","text":"Abricot"}]},
        {"role":"assistant","content":[{"type":"thinking","text":"privé"},{"type":"plan","text":"Été"}]},
        {"role":"system","content":[{"type":"notice","text":"privé"}]},
        {"role":"assistant","content":[{"type":"tool_use","text":"privé"}]},
    ]);
    assert_eq!(proof::messages(&rows).unwrap(), vec![
        Message { user:true, text:"Abricot".into() }, Message { user:false, text:"Été".into() },
    ]);
}
