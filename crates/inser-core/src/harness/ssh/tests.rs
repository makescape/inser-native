use super::*;

/// Recette manuelle hors interface. L'appel explicite ouvre le paquet distant
/// et lit sa disponibilité sans soumettre de message, et sans imprimer la cible.
#[cfg(unix)]
#[test]
#[ignore = "requires an explicitly provisioned Linux SSH account"]
fn manual_ssh_preflight() -> Result<(), String> {
    let variable = |field: &str| {
        std::env::var(format!("INSER_AGENTS_SSH_{field}"))
            .map_err(|_| format!("Missing INSER_AGENTS_SSH_{field}"))
    };
    let target = Target {
        destination: variable("DESTINATION")?,
        package: variable("PACKAGE")?,
        manifest_sha256: variable("MANIFEST_SHA256")?,
        project: variable("PROJECT")?,
        engine: variable("ENGINE")?,
        kind: match variable("KIND")?.as_str() {
            "kernel" => HarnessKind::Kernel,
            "bash" => HarnessKind::Bash,
            _ => return Err("INSER_AGENTS_SSH_KIND must be kernel or bash".into()),
        },
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()
        .map_err(|_| "Cannot prepare the SSH runtime")?;
    runtime.block_on(async {
        let mut connection = Connection::connect(&target, None).await?;
        let snapshot = connection.subscribe().await?;
        if !["tasks", "cards", "questions"].iter().all(|key| snapshot[*key].is_array()) {
            return Err(incompatible());
        }
        // Répéter le contrôle utilisé au clic, notamment si l'hôte a tout
        // juste créé son profil lors du premier rattachement.
        let second = Connection::connect(&target, Some(connection.seal())).await?;
        if !second.seal().complete() || second.account() != connection.account() {
            return Err(changed());
        }
        println!("{} SSH verified, remote account ready = {}", target.kind.name(), second.account().is_some());
        Ok(())
    })
}

pub(super) fn target() -> Target {
    Target {
        destination: "recette@linux-01".into(),
        package: "/opt/agents-v1".into(),
        project: "/home/recette/Verger d'été".into(),
        manifest_sha256: "ab".repeat(32),
        kind: HarnessKind::Kernel,
        engine: "opencode".into(),
    }
}

fn report(kind: HarnessKind) -> Report {
    let (version, folder) = match kind {
        HarnessKind::Kernel => ("orcharness-kernel-server 1.0+build", "data"),
        HarnessKind::Bash => ("orcharness-bash 1.0", "bash"),
    };
    Report {
        name: "test".into(), user: "recette".into(),
        identity: (("192.0.2.1".into(), "22".into()), 1000, [1,2], [1,3]),
        profile: Some([1,4]), data: format!("/home/recette/.orcharness/{folder}"),
        project: target().project, version: version.into(), build: "1.0+build".into(),
    }
}

#[test]
fn ssh_reopen_must_be_advertised_independently_of_send_and_stop() {
    assert!(supports_resume_after_turn(&json!({"resumeAfterTurnProtocol":1})));
    for bad in [Value::Null, json!(true), json!("1"), json!(0), json!(2), json!(1.0)] {
        assert!(!supports_resume_after_turn(&json!({
            "resumeAfterTurnProtocol":bad, "stopTurnProtocol":1, "idempotencyProtocol":1
        })));
    }
    assert!(!supports_resume_after_turn(&json!({"stopTurnProtocol":1})));
}

#[test]
fn ssh_stop_requires_the_exact_turn_and_session_instead_of_a_task_alone() {
    let task = "desk-ssh-recette";
    let guard = StopTurn {
        task_id: task.into(), expected_created: 10, expected_created_ms: 175,
        expected_turn: 1, expected_started_seq: 11,
    };
    let (method, params) = stop_request(true, &guard).unwrap();
    assert_eq!(method, "harness_stop_turn");
    assert_eq!(params, json!({
        "taskId":task, "expectedCreated":10, "expectedCreatedMs":175,
        "expectedTurn":1, "expectedStartedSeq":11,
    }));
    assert_eq!(stop_request(false, &guard), Err(Failure::Refused));
    for bad in [
        StopTurn { task_id: "other".into(), ..guard.clone() },
        StopTurn { expected_created: 0, ..guard.clone() },
        StopTurn { expected_created_ms: -1, ..guard.clone() },
        StopTurn { expected_turn: 0, ..guard.clone() },
        StopTurn { expected_started_seq: 0, ..guard.clone() },
        StopTurn { expected_started_seq: 10, ..guard.clone() },
    ] {
        assert_eq!(stop_request(true, &bad), Err(Failure::Refused));
    }
}

#[test]
fn an_ssh_destination_is_one_alias_and_an_optional_user() {
    let mut t = target();
    t.validate().unwrap();
    for host in ["", "-oOption", "a@b@c", "a@", "@b", "host command", "../linux", "a\nb", "."] {
        t.destination = host.into();
        assert!(t.validate().is_err());
    }
    for folder in ["", "/", "~", "src", "/folder/../repo", "/some//project", "/tmp/r\n"] {
        assert!(Target { project: folder.into(), ..target() }.validate().is_err());
    }
    assert!(Target { manifest_sha256: "a".repeat(63), ..target() }.validate().is_err());
}

#[test]
fn the_ssh_receipt_binds_the_machine_user_profile_and_project_even_at_the_same_path() {
    let t = target();
    let seal = report(t.kind).verify(&t, None).unwrap();
    for edit in [
        (|r: &mut Report| r.identity.0.0 = "192.0.2.2".into()) as fn(&mut Report),
        |r| r.identity.1 += 1,
        |r| r.identity.2[1] += 1,
        |r| r.identity.3[1] += 1,
        |r| r.user = "other".into(),
        |r| r.project = "/another".into(),
        |r| r.name = "another".into(),
        |r| r.profile = None,
        |r| r.profile = Some([1,5]),
    ] {
        let mut r = report(t.kind);
        edit(&mut r);
        assert!(r.verify(&t, Some(&seal)).is_err());
    }
    let mut first = report(t.kind);
    first.profile = None;
    let before = first.verify(&t, None).unwrap();
    assert!(!before.complete());
    assert!(report(t.kind).verify(&t, Some(&before)).unwrap().complete());
    let mut bash = t.clone();
    bash.kind = HarnessKind::Bash;
    assert_ne!(t.slot(), bash.slot());
    assert!(report(t.kind).verify(&bash, Some(&seal)).is_err());
    let upgraded = Target { package: "/new".into(), manifest_sha256: "cc".repeat(32), ..t.clone() };
    assert_eq!(t.slot(), upgraded.slot());
}

#[test]
fn ssh_rejects_a_stale_daemon_a_degraded_sandbox_and_a_different_profile() {
    for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
        let r = report(kind);
        let kernel = kind == HarnessKind::Kernel;
        let version = json!(if kernel { &r.build } else { &r.version });
        let mut healthy = json!({
            "rpcProtocol":4, "startAdmissionProtocol":1, "idempotencyProtocol":1,
            "dataDir": r.data, "available":true, "sandboxReason":null,
            "sandbox":if kernel {"landlock"} else {"bwrap"},
        });
        if kernel {
            healthy["engineSandbox"] = true.into();
            healthy["python"] = "/usr/bin/python3".into();
        } else {
            healthy["version"] = r.version.clone().into();
            healthy["buildId"] = r.build.clone().into();
        }
        r.check_status(kind, &healthy, &version).unwrap();
        assert!(!supports_stop_turn(&healthy));
        for protocol in [json!(false), json!("1"), json!(1.0), json!(2), json!(-1), Value::Null] {
            healthy["stopTurnProtocol"] = protocol;
            r.check_status(kind, &healthy, &version).unwrap();
            assert!(!supports_stop_turn(&healthy));
        }
        healthy["stopTurnProtocol"] = json!(1);
        assert!(supports_stop_turn(&healthy));
        assert!(r.check_status(kind, &healthy, &json!("stale")).is_err());
        for (key, wrong) in [
            ("rpcProtocol", json!(5)), ("startAdmissionProtocol", Value::Null),
            ("idempotencyProtocol", json!(0)), ("available", json!(false)),
            ("dataDir", json!("/elsewhere")), ("sandbox", json!("host")),
            ("sandboxReason", json!("partial")),
            (if kernel {"python"} else {"buildId"}, Value::Null),
            (if kernel {"engineSandbox"} else {"version"}, json!(false)),
        ] {
            let mut status = healthy.clone();
            status[key] = wrong;
            assert!(r.check_status(kind, &status, &version).is_err(), "{key}");
        }
    }
}
