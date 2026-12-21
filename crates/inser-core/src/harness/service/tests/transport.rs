//! US65 · Du choix du daemon jusqu'à l'admission sur un service local.
use super::*;
use crate::harness::{self, HarnessState, package};

fn isolated() -> bool {
    if [package::PACKAGE_ENV, harness::KERNEL_DATA, harness::BASH_DATA, "TERMORCHARNESS_DATA"]
        .iter().all(|v| std::env::var_os(v).is_none())
    {
        return true;
    }
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env_remove(package::PACKAGE_ENV).env_remove(harness::KERNEL_DATA)
        .env_remove(harness::BASH_DATA).env_remove("TERMORCHARNESS_DATA")
        .output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && text.contains("1 passed"), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
    false
}

fn setup() -> Lab {
    let mut lab = lab();
    let root = lab.profile.parent().unwrap();
    lab.profile = root.join(harness::KERNEL_PROFILE);
    fs::create_dir(&lab.profile).unwrap();
    lab.dir = service_dir(&lab.profile);
    persistent(&lab);
    let root = lab.profile.parent().unwrap();
    let source = root.join("source");
    package::testing::orcharness_package(&source, "0.5.5+abcdef0", "kernel", None);
    package::install_third_party(&root.join("packages"), &source).unwrap();
    lab
}

fn client(lab: &Lab) -> Arc<HarnessState> {
    let packages = lab.profile.parent().unwrap().join("packages");
    Arc::new(HarnessState::with_source(Some(packages), package::testing::source(&Arc::default())))
}

fn run(lab: &Lab) -> Running<'_> {
    let mut config = launch(lab, limits());
    config.manifest = package::probe(&lab.profile.parent().unwrap().join("packages")).unwrap().manifest;
    let started = spawn_owner(&entry(), &lab.dir, &config, Duration::from_secs(30)).unwrap();
    let started_at = identity(started.pid).map(|(_, _, at)| at);
    Running { lab, pid: started.pid, started_at, kill: Box::new(sigkill) }
}

#[test]
fn gtr_reader_returns_first_after_failed_snapshot() {
    if !isolated() { return }
    let lab = setup();
    let owner = run(&lab);
    let (writer, reader) = (client(&lab), client(&lab));
    assert!(writer.daemon().unwrap().connection().unwrap().writer);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    fs::write(lab.profile.join("break-subscribe"), []).unwrap();
    let error = runtime.block_on(harness::harness_subscribe(&reader, Arc::new(|_| {}))).unwrap_err();
    assert!(error.contains("snapshot unavailable"), "{error}");
    assert!(!reader.service_connection().unwrap().writer);
    drop(owner);
    assert!(wait_until(Duration::from_secs(5), || reader.service_connection().is_none() && writer.service_connection().is_none()));
    fs::remove_file(lab.profile.join("break-subscribe")).unwrap();
    let _next = run(&lab);
    runtime.block_on(harness::harness_subscribe(&reader, Arc::new(|_| {}))).unwrap();
    assert!(!reader.service_connection().unwrap().writer);
    assert!(writer.daemon().unwrap().connection().unwrap().writer);
    reader.shutdown();
    writer.shutdown();
}

#[test]
fn gtr_package_inspection_leaves_the_writer_free() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let settings = client(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let view = runtime.block_on(harness::harness_package(&settings)).unwrap();
    assert!(!view.running && settings.service_connection().is_none());
    let writer = client(&lab);
    assert!(writer.daemon().unwrap().connection().unwrap().writer);
    settings.shutdown();
    writer.shutdown();
}

fn snapshot(runtime: &tokio::runtime::Runtime, state: &Arc<HarnessState>) -> Reading {
    let result = runtime.block_on(harness::harness_projection(state, None, Box::new(|_, _| {}))).unwrap();
    let Projection::Snapshot(value, reading) = result else { panic!("instantané du service attendu") };
    assert!(jobs_of(&value).is_some());
    reading
}

fn folder(state: &Arc<HarnessState>, task: &str) -> impl std::future::Future<Output = Result<Value, String>> {
    harness::harness_call(state, "harness_session_folder".into(), json!({"taskId":task}))
}

fn relay(state: &Arc<HarnessState>, task: &str) -> impl std::future::Future<Output = Result<Value, String>> {
    let to = harness::RelayAccount { kind: harness::HarnessKind::Kernel, engine: "test".into(), provider: "test".into(), account: None };
    harness::harness_relay(state, "harness_send".into(), json!({"taskId":task,"engine":"test"}), to)
}

#[test]
fn gtr_writer_returns_first_and_pending_decisions_never_change_service() {
    if !isolated() { return }
    let lab = setup();
    let owner = run(&lab);
    let (writer, reader) = (client(&lab), client(&lab));
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let first = snapshot(&runtime, &writer);
    first.applied(first.cursor()).unwrap();
    let second = snapshot(&runtime, &reader);
    second.applied(second.cursor()).unwrap();
    let pending = folder(&writer, "ancien");
    let stale = harness::harness_flags_file_set(&writer, "runtime.goal".into(), Some(true));
    let delayed = relay(&writer, "ancien");
    drop(owner);
    assert!(wait_until(Duration::from_secs(5), || writer.service_connection().is_none() && reader.service_connection().is_none()));
    let missing = folder(&writer, "absent");
    let _next = run(&lab);
    let new = snapshot(&runtime, &writer);
    let premature = folder(&writer, "avant");
    new.applied(new.cursor()).unwrap();
    let read = snapshot(&runtime, &reader);
    read.applied(read.cursor()).unwrap();
    for (state, expected) in [(&writer, true), (&reader, false)] {
        let link = state.service_connection().unwrap();
        assert_eq!((link.generation, link.writer), (2, expected));
    }
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(first.revoke().is_err());
    assert!(runtime.block_on(pending).is_err());
    assert!(runtime.block_on(delayed).is_err());
    assert!(runtime.block_on(missing).is_err());
    assert!(runtime.block_on(premature).is_err());
    assert!(runtime.block_on(folder(&reader, "lecteur")).is_err());
    assert!(runtime.block_on(stale).is_err());
    assert!(runtime.block_on(harness::harness_flags_file_set(&reader, "runtime.goal".into(), Some(true))).is_err());
    let file = lab.profile.join("flags.json");
    let other = lab.profile.join("bash/flags.json").display().to_string();
    let wrong = harness::Commands::capture(&writer).flags_at("runtime.goal".into(), Some(true), Some(other));
    assert!(runtime.block_on(wrong).is_err());
    assert!(!file.exists());
    fs::write(&file, r#"{"other":true}"#).unwrap();
    for key in ["runtime.goal", "plan.auto-advance"] {
        let written = runtime.block_on(harness::harness_flags_file_set(&writer, key.into(), Some(true))).unwrap();
        assert!(written.changed);
        assert_eq!(written.file, file.display().to_string());
    }
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&file).unwrap()).unwrap(),
        json!({"runtime.goal": true, "plan.auto-advance": true, "other": true}));
    fs::write(&file, "illisible").unwrap();
    assert!(runtime.block_on(harness::harness_flags_file_set(&writer, "runtime.goal".into(), None)).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "illisible");
    assert_eq!(watch.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    runtime.block_on(folder(&writer, "actuel")).unwrap();
    runtime.block_on(relay(&writer, "actuel")).unwrap();
    assert_eq!(watch.status().unwrap().revision, 3);
    assert_eq!(lines(&lab.profile.join("folders.log")), ["actuel"]);
    assert_eq!(lines(&lab.profile.join("checks.log")), ["account"]);
    assert_eq!(lines(&lab.profile.join("sent.log")), ["actuel"]);
    reader.shutdown();
    writer.shutdown();
}

#[test]
fn gtr_same_socket_new_subscription_and_failed_read_do_not_restore_old_calls() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let writer = client(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let old = snapshot(&runtime, &writer);
    old.applied(old.cursor()).unwrap();
    let pending = folder(&writer, "périmé");
    let flag = harness::harness_flags_file_set(&writer, "runtime.goal".into(), Some(true));
    let delayed = relay(&writer, "périmé");
    old.revoke().unwrap();
    assert!(runtime.block_on(folder(&writer, "révoqué")).is_err());
    let live = snapshot(&runtime, &writer);
    live.applied(live.cursor()).unwrap();
    assert!(runtime.block_on(flag).is_err());
    assert!(!lab.profile.join("flags.json").exists());
    assert!(runtime.block_on(pending).is_err());
    assert!(runtime.block_on(delayed).is_err());
    let stale = folder(&writer, "remplacé");
    fs::write(lab.profile.join("break-subscribe"), []).unwrap();
    assert!(runtime.block_on(harness::harness_subscribe(&writer, Arc::new(|_| {}))).is_err());
    assert!(runtime.block_on(folder(&writer, "échec")).is_err());
    fs::remove_file(lab.profile.join("break-subscribe")).unwrap();
    runtime.block_on(harness::harness_subscribe(&writer, Arc::new(|_| {}))).unwrap();
    assert!(runtime.block_on(folder(&writer, "sans attestation")).is_err());
    let recovered = snapshot(&runtime, &writer);
    recovered.applied(recovered.cursor()).unwrap();
    assert!(runtime.block_on(stale).is_err());
    assert!(live.revoke().is_err());
    assert_eq!(watch.status().unwrap().revision, 1);
    runtime.block_on(folder(&writer, "repris")).unwrap();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    assert!(lines(&lab.profile.join("sent.log")).is_empty());
    assert_eq!(lines(&lab.profile.join("folders.log")), ["repris"]);
    writer.shutdown();
}

#[test]
fn gtr_four_readers_compete_in_place_then_only_one_can_reread_as_writer() {
    if !isolated() { return }
    let lab = setup();
    let owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let original = client(&lab);
    let states: Vec<_> = (0..4).map(|_| client(&lab)).collect();
    original.daemon().unwrap();
    // Attribuer le rôle de lecteur à chacun sans dépasser deux places simultanées.
    for state in &states {
        let reading = snapshot(&runtime, state);
        assert!(reading.promote().is_err());
        assert!(!state.service_connection().unwrap().writer);
        state.stop().unwrap();
        assert!(wait_until(Duration::from_secs(5), || original.service_summary().unwrap().host.unwrap().is_ok_and(|s| s.clients == 1)));
    }
    original.shutdown();
    drop(owner);
    let owner = run(&lab);
    let readings: Vec<_> = states.iter().map(|state| {
        let reading = snapshot(&runtime, state);
        reading.applied(reading.cursor()).unwrap();
        assert_eq!(runtime.block_on(harness::harness_methods(state)).unwrap(), ["harness_sessions"]);
        (state.running().unwrap(), reading, folder(state, "avant"))
    }).collect();
    assert!(Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).is_err());
    let start = std::sync::Barrier::new(4);
    let winners = std::thread::scope(|scope| {
        let handles: Vec<_> = readings.iter().enumerate().map(|(i, (_, reading, _))| {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                reading.promote().ok().map(|()| i)
            })
        }).collect();
        handles.into_iter().filter_map(|h| h.join().unwrap()).collect::<Vec<_>>()
    });
    assert_eq!(winners.len(), 1);
    let winner = winners[0];
    assert!(Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).is_err());
    for (i, (daemon, _, pending)) in readings.into_iter().enumerate() {
        let state = &states[i];
        assert!(Arc::ptr_eq(&daemon, &state.running().unwrap()));
        assert_eq!(state.service_connection().unwrap().writer, i == winner);
        let methods = runtime.block_on(harness::harness_methods(state)).unwrap();
        assert_eq!(methods.iter().any(|name| name == "harness_start"), i == winner);
        assert!(runtime.block_on(folder(state, "sans relecture")).is_err());
        if i == winner {
            let reading = snapshot(&runtime, state);
            reading.applied(reading.cursor()).unwrap();
        }
        assert!(runtime.block_on(pending).is_err());
    }
    for (i, state) in states.iter().enumerate() {
        if i != winner { state.shutdown() }
    }
    let writer = &states[winner];
    assert!(wait_until(Duration::from_secs(5), || writer.service_summary().unwrap().host.unwrap().is_ok_and(|s| s.clients == 1)));
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert_eq!(watch.status().unwrap().revision, 1);
    runtime.block_on(folder(writer, "gagnant")).unwrap();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert_eq!(lines(&lab.profile.join("folders.log")), ["gagnant"]);
    drop(owner);
    assert!(wait_until(Duration::from_secs(5), || writer.service_connection().is_none()));
    let _next = run(&lab);
    assert!(writer.daemon().unwrap().connection().unwrap().writer);
    assert!(runtime.block_on(folder(writer, "sans lecture")).is_err());
    writer.shutdown();
}

#[test]
fn gtr_alias_reuses_the_reader_identity_and_another_profile_does_not() {
    let a = lab();
    let b = lab();
    persistent(&a);
    persistent(&b);
    let (_, _first) = start(&a, limits());
    let (_, _other) = start(&b, limits());
    let alias = a.profile.with_file_name("alias");
    std::os::unix::fs::symlink(&a.profile, &alias).unwrap();
    let writer = Attachment::attach(&a.dir, &a.profile, Role::Writer, limits()).unwrap();
    let profiles = Profiles::default();
    let reader = profiles.attach(&a.dir, &alias).unwrap();
    assert!(!reader.writer());
    let (_, applied) = project(&reader);
    Arc::try_unwrap(reader).unwrap().detach();
    writer.detach();
    let other = profiles.attach(&b.dir, &b.profile).unwrap();
    assert!(other.writer());
    let back = profiles.attach(&a.dir, &a.profile).unwrap();
    assert!(!back.writer());
    let (resumed, _) = back.replay(&applied.proof, Box::new(|_, _| {})).unwrap();
    assert_eq!(resumed, Resumed::Replayed { events: 0, cursor: 0 });
}

#[test]
fn gtr_replay_uses_the_same_identity_without_carrying_over_any_permission() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let writer = client(&lab);
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sent, received) = mpsc::channel();
    let result = runtime.block_on(harness::harness_projection(&writer, None, Box::new(move |seq, event| {
        let _ = sent.send((seq, event));
    }))).unwrap();
    let Projection::Snapshot(value, old) = result else { panic!("instantané attendu") };
    assert!(jobs_of(&value).is_some());
    let proof = old.applied(old.cursor()).unwrap();
    let delayed = harness::Commands::capture(&writer);
    runtime.block_on(harness::harness_stop(&writer)).unwrap();
    assert_eq!(watch.status().unwrap().clients, 1);
    assert!(matches!(received.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected)));
    let result = runtime.block_on(harness::harness_projection(&writer, Some(proof), Box::new(|_, _| {}))).unwrap();
    let Projection::Replayed { events: 0, reading } = result else { panic!("rattrapage vide attendu") };
    assert_eq!(writer.service_connection().unwrap().generation, 1);
    let early = relay(&writer, "trop tôt");
    let proof = reading.applied(reading.cursor()).unwrap();
    assert!(runtime.block_on(early).is_err());
    assert!(runtime.block_on(delayed.send("harness_session_folder".into(), json!({"taskId":"ancien"}), None)).is_err());
    assert!(reading.advance(&proof, proof.cursor() + 1).is_err());
    assert!(runtime.block_on(folder(&writer, "trou")).is_err());
    assert_eq!(watch.status().unwrap().revision, 1);
    let fresh = snapshot(&runtime, &writer);
    fresh.applied(fresh.cursor()).unwrap();
    runtime.block_on(folder(&writer, "appliqué")).unwrap();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert_eq!(lines(&lab.profile.join("folders.log")), ["appliqué"]);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    writer.shutdown();
}

#[test]
fn gtr_revocation_drops_the_captured_permission_before_notifying_the_store() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let writer = client(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (sent, received) = mpsc::channel();
    let result = runtime.block_on(harness::harness_projection(&writer, None, Box::new(move |seq, event| {
        let _ = sent.send((seq, event));
    }))).unwrap();
    let Projection::Snapshot(value, old) = result else { panic!("instantané attendu") };
    assert!(jobs_of(&value).is_some());
    assert!(old.connection().unwrap().writer);
    let proof = old.applied(old.cursor()).unwrap();
    let pending = relay(&writer, "périmé");
    let other = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    resync(&other, &proof);
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), (None, json!({"type":"serviceRevoked"})));
    assert!(old.connection().is_err());
    let refused = relay(&writer, "révoqué");
    let fresh = snapshot(&runtime, &writer);
    fresh.applied(fresh.cursor()).unwrap();
    assert!(runtime.block_on(pending).is_err());
    assert!(runtime.block_on(refused).is_err());
    assert_eq!(other.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    runtime.block_on(relay(&writer, "courant")).unwrap();
    assert_eq!(other.status().unwrap().revision, 2);
    assert_eq!(lines(&lab.profile.join("checks.log")), ["account"]);
    assert_eq!(lines(&lab.profile.join("sent.log")), ["courant"]);
    writer.shutdown();
}

#[test]
fn gtr_handover_after_admission_rechecks_the_effect_on_application() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (a, b) = (client(&lab), client(&lab));
    let writer = snapshot(&runtime, &a);
    writer.applied(writer.cursor()).unwrap();
    let reader = snapshot(&runtime, &b);
    reader.applied(reader.cursor()).unwrap();
    let original = b.running().unwrap();
    assert!(writer.can_resume_queue() && !reader.can_resume_queue());
    let initial = reader.connection().unwrap();
    assert!(!initial.writer && initial.uncertain == 0);
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let c = client(&lab);
    let standby = snapshot(&runtime, &c);
    assert_eq!(standby.connection().unwrap(), initial);
    standby.applied(standby.cursor()).unwrap();
    let delayed = relay(&b, "unique");
    let send = harness::harness_call(&a, "harness_send".into(), json!({"taskId":"unique","hold":true}));
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| runtime.block_on(send));
        assert!(wait_until(Duration::from_secs(5), || !lines(&lab.profile.join("held.log")).is_empty()));
        a.shutdown();
        assert!(handle.join().unwrap().is_err());
    });
    assert!(wait_until(Duration::from_secs(5), || !watch.status().unwrap().writer_attached));
    reader.promote().unwrap();
    assert!(Arc::ptr_eq(&original, &b.running().unwrap()));
    assert!(reader.connection().is_err());
    let pending = snapshot(&runtime, &b);
    assert_eq!(pending.effects().unwrap().commands_in_progress, 1);
    pending.applied(pending.cursor()).unwrap();
    assert!(!pending.can_resume_queue());
    let promoted = snapshot(&runtime, &b);
    assert_eq!(promoted.effects().unwrap(), Effects { interrupted: false, uncertain: 0, commands_in_progress: 1 });
    let before = relay(&b, "unique");
    let status = watch.status().unwrap();
    assert_eq!((status.revision, status.commands_in_progress, status.uncertain.len()), (2, 1, 0));
    fs::write(lab.profile.join("release"), []).unwrap();
    assert!(wait_until(Duration::from_secs(5), || watch.status().unwrap().commands_in_progress == 0));
    let proof = promoted.applied(promoted.cursor()).unwrap();
    let status = watch.status().unwrap();
    assert_eq!(status.uncertain.len(), 1);
    assert_eq!(status.uncertain[0].cause, Cause::ClientLeft);
    let link = promoted.connection().unwrap();
    assert!(link.writer);
    assert_eq!(link.uncertain, status.uncertain.len());
    assert_eq!(promoted.effects().unwrap(), Effects { interrupted: false, uncertain: 1, commands_in_progress: 0 });
    assert!(!promoted.can_resume_queue());
    assert_eq!(b.service_connection(), Some(link));
    assert!(runtime.block_on(delayed).is_err());
    assert!(runtime.block_on(before).is_err());
    runtime.block_on(harness::harness_stop(&b)).unwrap();
    let result = runtime.block_on(harness::harness_projection(&b, Some(proof), Box::new(|_, _| {}))).unwrap();
    let Projection::Replayed { events: 0, reading } = result else { panic!("rattrapage attendu") };
    reading.applied(reading.cursor()).unwrap();
    assert_eq!(reading.connection().unwrap(), link);
    assert!(!reading.can_resume_queue());
    // L'autre lectrice ne prend la main qu'après la réponse tardive.
    runtime.block_on(harness::harness_stop(&b)).unwrap();
    standby.promote().unwrap();
    assert_eq!(c.service_connection(), Some(link));
    let last = snapshot(&runtime, &c);
    assert_eq!(last.connection().unwrap(), link);
    last.applied(last.cursor()).unwrap();
    assert!(!last.can_resume_queue());
    c.shutdown();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert_eq!(lines(&lab.profile.join("held.log")), ["admitted"]);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    assert!(lines(&lab.profile.join("sent.log")).is_empty());
    b.shutdown();
}

#[test]
fn gtr_immediate_reopen_in_both_orders_preserves_the_applied_proofs() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (a, b) = (client(&lab), client(&lab));
    for reader_first in [true, false] {
        let writer = snapshot(&runtime, &a);
        let reader = snapshot(&runtime, &b);
        let first = writer.applied(writer.cursor()).unwrap();
        let second = reader.applied(reader.cursor()).unwrap();
        let pending = relay(&a, "ancien");
        runtime.block_on(harness::harness_stop(&a)).unwrap();
        runtime.block_on(harness::harness_stop(&b)).unwrap();
        let mut order = [(&a, first, true), (&b, second, false)];
        if reader_first { order.reverse() }
        for (state, proof, expected) in order {
            let result = runtime.block_on(harness::harness_projection(state, Some(proof), Box::new(|_, _| {}))).unwrap();
            let Projection::Replayed { events: 0, reading } = result else { panic!("preuve perdue") };
            let link = reading.connection().unwrap();
            assert_eq!((link.generation, link.writer), (1, expected));
            assert!(runtime.block_on(relay(state, "prématuré")).is_err());
            assert!(!reading.can_resume_queue());
            reading.applied(reading.cursor()).unwrap();
            assert_eq!(reading.can_resume_queue(), expected);
        }
        assert!(runtime.block_on(pending).is_err());
    }
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert_eq!(watch.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    assert!(lines(&lab.profile.join("sent.log")).is_empty());
    a.shutdown();
    b.shutdown();
}

#[test]
fn gtr_unconfirmed_departure_is_bounded_and_allows_a_fresh_snapshot() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let a = client(&lab);
    let writer = snapshot(&runtime, &a);
    writer.applied(writer.cursor()).unwrap();
    let old = relay(&a, "ancien");
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    fs::write(lab.profile.join("hold-leave"), []).unwrap();
    let start = Instant::now();
    let result = runtime.block_on(harness::harness_stop(&a));
    let elapsed = start.elapsed();
    assert!(wait_until(Duration::from_secs(5), || lab.profile.join("leaving").exists()));
    assert!(watch.status().unwrap().writer_attached);
    fs::remove_file(lab.profile.join("hold-leave")).unwrap();
    assert!(result.is_err(), "départ annoncé avant le retrait de la place");
    assert!(elapsed < Limits::default().hello + Duration::from_secs(3));
    assert!(a.service_connection().is_none() && writer.connection().is_err());
    assert!(wait_until(Duration::from_secs(5), || !watch.status().unwrap().writer_attached));
    let fresh = snapshot(&runtime, &a);
    assert!(fresh.connection().unwrap().writer);
    fresh.applied(fresh.cursor()).unwrap();
    assert!(runtime.block_on(old).is_err());
    assert_eq!(watch.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    assert!(lines(&lab.profile.join("sent.log")).is_empty());
    runtime.block_on(folder(&a, "nouveau")).unwrap();
    assert_eq!(watch.status().unwrap().revision, 2);
    assert_eq!(lines(&lab.profile.join("folders.log")), ["nouveau"]);
    a.shutdown();
}

#[test]
fn gtr_delayed_departure_releases_the_seat_before_returning() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let a = client(&lab);
    let old = snapshot(&runtime, &a);
    let proof = old.applied(old.cursor()).unwrap();
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    fs::write(lab.profile.join("hold-leave"), []).unwrap();
    std::thread::scope(|scope| {
        let stop = scope.spawn(|| runtime.block_on(harness::harness_stop(&a)));
        assert!(wait_until(Duration::from_secs(5), || lab.profile.join("leaving").exists()));
        assert!(watch.status().unwrap().writer_attached);
        assert!(old.connection().is_err() && !old.can_resume_queue());
        assert!(!stop.is_finished());
        fs::remove_file(lab.profile.join("hold-leave")).unwrap();
        stop.join().unwrap().unwrap();
    });
    let result = runtime.block_on(harness::harness_projection(&a, Some(proof), Box::new(|_, _| {}))).unwrap();
    let Projection::Replayed { events: 0, reading } = result else { panic!("preuve perdue") };
    assert!(!reading.can_resume_queue());
    reading.applied(reading.cursor()).unwrap();
    assert!(reading.can_resume_queue());
    assert_eq!(watch.status().unwrap().revision, 1);
    a.shutdown();
}

#[test]
fn gtr_unexpected_socket_loss_keeps_the_proof_but_not_the_decision() {
    if !isolated() { return }
    let lab = setup();
    let _owner = run(&lab);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let a = client(&lab);
    let watch = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sent, received) = mpsc::channel();
    let result = runtime.block_on(harness::harness_projection(&a, None, Box::new(move |seq, event| {
        sent.send((seq, event)).unwrap();
    }))).unwrap();
    let Projection::Snapshot(_, old) = result else { panic!("instantané attendu") };
    let proof = old.applied(old.cursor()).unwrap();
    let delayed = relay(&a, "ancien");
    old.cut_socket();
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), (None, json!({"type":"harnessLost"})));
    assert!(old.effects().is_err() && !old.can_resume_queue());
    assert!(wait_until(Duration::from_secs(5), || !watch.status().unwrap().writer_attached));
    let result = runtime.block_on(harness::harness_projection(&a, Some(proof), Box::new(|_, _| {}))).unwrap();
    let Projection::Replayed { events: 0, reading } = result else { panic!("preuve perdue") };
    assert_eq!(reading.connection().unwrap().generation, 1);
    reading.applied(reading.cursor()).unwrap();
    assert!(reading.can_resume_queue());
    assert!(runtime.block_on(delayed).is_err());
    assert_eq!(watch.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("checks.log")).is_empty());
    assert!(lines(&lab.profile.join("sent.log")).is_empty());
    a.shutdown();
}
