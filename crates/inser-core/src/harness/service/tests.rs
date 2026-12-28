//! T199 et T202 · US39 sur de vrais processus : le propriétaire et un Kernel de test sont ce même
//! binaire de test relancé (`owner_child`, `kernel_child`), sur des profils temporaires neufs à
//! chemin court. Le Kernel de test tient le verrou de son profil, compte ses départs et ses
//! décisions dans des fichiers et s'arrête quand son entrée se ferme. Seuls les processus lancés
//! ici sont arrêtés, et seulement tant que leur verrou prouve qu'ils tournent.
use super::*;
use serde_json::json;
use std::io::BufRead as _;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const KERNEL_ENTRY: &str = "harness::service::tests::kernel_child";
const OWNER_ENTRY: &str = "harness::service::tests::owner_child";
/// Le tour long déterministe : des étapes régulières, puis une permission qui attend.
const STEPS: u64 = 30;
const INTERVAL: Duration = Duration::from_millis(15);

fn entry_args(name: &str) -> Vec<String> {
    [name, "--exact", "--include-ignored", "--nocapture", "--test-threads=1", "-q"].map(String::from).to_vec()
}

/// Ce processus a été lancé pour jouer `name`, et non par une exécution ordinaire des tests.
fn launched_as(name: &str) -> bool {
    let args: Vec<String> = std::env::args().collect();
    args.iter().any(|a| a == name) && args.iter().any(|a| a == "--exact") && args.iter().any(|a| a == "--include-ignored")
}

#[test]
#[ignore = "processus propriétaire lancé par les tests du service"]
fn owner_child() {
    if !launched_as(OWNER_ENTRY) {
        return;
    }
    let dir = PathBuf::from(std::env::args().next_back().unwrap_or_default());
    let real = std::env::var_os(rules::REAL_KERNEL).map(PathBuf::from);
    std::process::exit(receive_owner(&dir, |launch| {
        (launch.program == std::env::current_exe().unwrap() && launch.args == entry_args(KERNEL_ENTRY)) || Some(&launch.program) == real.as_ref()
    }));
}

#[test]
#[ignore = "Kernel de test lancé par le propriétaire"]
fn kernel_child() {
    let Some(profile) = std::env::var_os(crate::harness::KERNEL_DATA).filter(|_| launched_as(KERNEL_ENTRY)) else { return };
    fake_kernel(Path::new(&profile));
    std::process::exit(0);
}

fn append(path: &Path, line: &str) {
    let mut file = OpenOptions::new().create(true).append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

#[derive(Default)]
struct Fake {
    tasks: std::collections::BTreeMap<String, &'static str>,
    cards: std::collections::BTreeMap<String, String>,
}

fn fake_kernel(profile: &Path) {
    let held = OpenOptions::new().create(true).write(true).truncate(false).open(profile.join(KERNEL_LOCK)).unwrap();
    if held.try_lock().is_err() {
        eprintln!("profil déjà verrouillé");
        std::process::exit(3);
    }
    let out = Arc::new(Mutex::new(io::stdout()));
    let send = {
        let out = Arc::clone(&out);
        move |value: Value| {
            let mut out = out.lock().unwrap();
            let _ = writeln!(out, "{value}");
            let _ = out.flush();
        }
    };
    let state = Arc::new(Mutex::new(Fake::default()));
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let id = message["id"].clone();
        let params = &message["params"];
        let reply: Result<Value, &str> = match message["method"].as_str().unwrap_or_default() {
            "harness_status" => {
                let mut status = json!({ "rpcProtocol": 4, "available": true, "version": "0.6.8+test", "dataDir": profile });
                if profile.join("start-admission").exists() {
                    status["startAdmissionProtocol"] = json!(1);
                    status["stopTurnProtocol"] = json!(1);
                    if !profile.join("old-first-run").exists() {
                        status["scheduledTurnProtocol"] = json!(1);
                    }
                }
                Ok(status)
            }
            "server_methods" => Ok(json!([
                { "name": "harness_start" }, { "name": "harness_answer" }, { "name": "harness_sessions" },
                { "name": "mobile_hello" }, { "name": "server_shutdown" },
            ])),
            "subscribe" if profile.join("delay-first").exists() && !profile.join("waiting").exists() => {
                fs::write(profile.join("waiting"), []).unwrap();
                let (send, profile) = (send.clone(), profile.to_path_buf());
                std::thread::spawn(move || {
                    if wait_until(Duration::from_secs(10), || profile.join("release").exists()) {
                        send(json!({ "id": id, "result": { "tasks": [], "cards": [], "questions": [] } }));
                    }
                });
                continue;
            }
            "subscribe" if profile.join("break-subscribe").exists() => Err("snapshot unavailable"),
            "subscribe" => {
                let fake = state.lock().unwrap();
                Ok(json!({
                    "tasks": fake.tasks.iter().map(|(id, s)| json!({ "taskId": id, "state": s })).collect::<Vec<_>>(),
                    "cards": fake.cards.iter().map(|(id, t)| json!({ "id": id, "taskId": t, "name": "run_code" })).collect::<Vec<_>>(),
                    "questions": [],
                }))
            }
            "harness_session_folder" => {
                append(&profile.join("folders.log"), params["taskId"].as_str().unwrap());
                Ok(json!(profile))
            }
            "harness_engines" => Ok(json!([{ "id": "claude", "isolation": "kernel" }])),
            "harness_journal" if params["kinds"].is_array() => Ok(rules::journal(profile, params)),
            "harness_start_admission" => Ok(rules::admission(profile, params)),
            "harness_stop" => Ok(json!(true)),
            "harness_start" if params["idempotencyKey"].is_string() => {
                let view = rules::keyed_start(profile, params);
                state.lock().unwrap().tasks.insert(params["taskId"].as_str().unwrap().to_owned(), "running");
                Ok(view)
            }
            "harness_journal" => {
                append(&profile.join("journal.log"), params["taskId"].as_str().unwrap());
                Ok(json!([]))
            }
            "harness_start" if params["write"] == true => {
                let card = json!({ "id": "w", "taskId": "t", "name": "fs.write", "input": { "path": "target" } });
                send(json!({ "event": { "type": "card", "card": card } }));
                Ok(json!({ "taskId": "t" }))
            }
            "harness_start" => {
                let task = params["taskId"].as_str().unwrap_or("t7").to_owned();
                append(&profile.join("starts.log"), &task);
                state.lock().unwrap().tasks.insert(task.clone(), "running");
                let (send, state, profile) = (send.clone(), Arc::clone(&state), profile.to_path_buf());
                let started = task.clone();
                std::thread::spawn(move || {
                    for step in 1..=STEPS {
                        std::thread::sleep(INTERVAL);
                        send(json!({ "event": { "type": "progress", "taskId": started, "step": step } }));
                    }
                    let card = format!("card-{started}");
                    state.lock().unwrap().cards.insert(card.clone(), started.clone());
                    send(json!({ "event": { "type": "card", "card": { "id": card, "taskId": started, "name": "run_code" } } }));
                    append(&profile.join("cards.log"), &card);
                });
                Ok(json!({ "taskId": task, "state": "running" }))
            }
            "harness_answer" => {
                let card = params["cardId"].as_str().unwrap_or_default();
                let mut fake = state.lock().unwrap();
                match fake.cards.remove(card) {
                    Some(task) => {
                        append(&profile.join("decisions.log"), &format!("{card} {}", params["decision"].as_str().unwrap_or_default()));
                        fake.tasks.insert(task.clone(), "idle");
                        send(json!({ "event": { "type": "cardClosed", "cardId": card } }));
                        send(json!({ "event": { "type": "task", "taskId": task, "state": "idle" } }));
                        Ok(json!({ "ok": true }))
                    }
                    None => Err("unknown card"),
                }
            }
            // Admise, répondue seulement quand le test pose `release` : le client part entre-temps.
            "harness_send" if params["hold"] == true => {
                append(&profile.join("held.log"), "admitted");
                let (send, profile, id) = (send.clone(), profile.to_path_buf(), id.clone());
                std::thread::spawn(move || {
                    while !profile.join("release").exists() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    send(json!({ "id": id, "result": { "ok": true } }));
                });
                continue;
            }
            // Admise, jamais répondue : la panne survient pendant l'effet.
            "harness_send" if params["slow"] == true => {
                append(&profile.join("slow.log"), "admitted");
                continue;
            }
            "harness_account" if params["provider"] == "test" => {
                append(&profile.join("checks.log"), "account");
                Ok(json!({"provider":"test","connected":true}))
            }
            "harness_send" if params["engine"] == "test" => {
                append(&profile.join("sent.log"), params["taskId"].as_str().unwrap());
                Ok(Value::Null)
            }
            "harness_exit" => std::process::exit(0),
            _ => Err("unknown method"),
        };
        send(match reply {
            Ok(result) => json!({ "id": id, "result": result }),
            Err(error) => json!({ "id": id, "error": error }),
        });
    }
}

pub(super) struct Lab {
    _root: tempfile::TempDir,
    pub(super) profile: PathBuf,
    pub(super) dir: PathBuf,
    log: PathBuf,
}

/// Un profil temporaire neuf, à chemin court pour le socket.
pub(super) fn lab() -> Lab {
    let base = std::env::temp_dir();
    let base = if base.as_os_str().len() > 48 { PathBuf::from("/tmp") } else { base };
    let root = tempfile::Builder::new().prefix("is").tempdir_in(base).unwrap();
    let real = root.path().canonicalize().unwrap();
    let profile = real.join("p");
    fs::create_dir(&profile).unwrap();
    Lab { dir: service_dir(&profile), profile, log: real.join("k.log"), _root: root }
}

pub(super) fn limits() -> Limits {
    Limits { probe: Duration::from_secs(20), call: Duration::from_secs(20), stop_grace: Duration::from_secs(5), ..Limits::default() }
}

fn entry() -> Entry {
    Entry { program: std::env::current_exe().unwrap(), args: entry_args(OWNER_ENTRY).into_iter().map(Into::into).collect() }
}

pub(super) fn launch(lab: &Lab, limits: Limits) -> Launch {
    Launch { manifest: "test".into(), profile: lab.profile.clone(), program: std::env::current_exe().unwrap(), args: entry_args(KERNEL_ENTRY), log: lab.log.clone(), limits }
}

/// Parent, groupe et date de départ (µs) d'un processus, lus sans rien lui envoyer.
fn identity(pid: u32) -> Option<(u32, u32, i64)> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY : tampon de la taille annoncée, rempli par le noyau.
    let read = unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (read == size).then(|| (info.pbi_ppid, info.pbi_pgid, (info.pbi_start_tvsec as i64).saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec as i64)))
}

fn sigkill(pid: u32) {
    // SAFETY : appelé seulement par `Running::drop`, après vérification de l'identité.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

/// Le propriétaire lancé par ce test, arrêté à la fin s'il tourne encore.
struct Running<'a> {
    lab: &'a Lab,
    pid: u32,
    /// Date de départ relevée au lancement, quand il était à coup sûr notre enfant vivant.
    started_at: Option<i64>,
    /// L'envoi de SIGKILL : un compteur pour les tests de cette garde.
    kill: Box<dyn Fn(u32) + 'a>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // Un verrou tenu ne prouve rien : une copie héritée peut le garder après la fin du
        // propriétaire. Sa poignée appartient au fil de `spawn_owner`, qui le récolte : le signal ne
        // part que vers notre enfant encore là (même parent, chef de son groupe, même date de départ).
        // Récolté, son PID peut nommer un autre processus, et l'identité ne correspond plus.
        let alive = identity(self.pid);
        if self.started_at.is_some() && alive == self.started_at.map(|at| (std::process::id(), self.pid, at)) {
            (self.kill)(self.pid);
        }
        wait_until(Duration::from_secs(10), || {
            probe(&self.lab.dir.join(LOCK_FILE)) == Held::Free && probe(&self.lab.profile.join(KERNEL_LOCK)) == Held::Free
        });
    }
}

fn start<'a>(lab: &'a Lab, limits: Limits) -> (Started, Running<'a>) {
    let started = spawn_owner(&entry(), &lab.dir, &launch(lab, limits), Duration::from_secs(30)).unwrap();
    let started_at = identity(started.pid).map(|(_, _, at)| at);
    (started, Running { lab, pid: started.pid, started_at, kill: Box::new(sigkill) })
}

/// I83-A03 · le propriétaire est fini et récolté (ici par ce test), mais une copie héritée tient
/// encore son verrou. La sonde `flock` dit « tenu » : ce n'est pas une preuve de vie, et son PID
/// peut déjà nommer un autre processus. Aucun SIGKILL ne part. Le compteur n'envoie rien.
#[test]
fn running_drop_never_signals_a_reaped_owner_whose_lock_is_still_held() {
    use std::os::unix::process::CommandExt as _;
    let lab = lab();
    persistent(&lab);
    let mut owner = std::process::Command::new("/bin/sleep").arg("30").process_group(0).spawn().unwrap();
    let pid = owner.id();
    let started_at = identity(pid).map(|(_, _, at)| at);
    assert_eq!(identity(pid).map(|(parent, group, _)| (parent, group)), Some((std::process::id(), pid)));
    // Ce test arrête et récolte lui-même son propre enfant, encore vivant.
    owner.kill().unwrap();
    owner.wait().unwrap();
    let held = OpenOptions::new().create(true).write(true).truncate(false).open(lab.dir.join(LOCK_FILE)).unwrap();
    held.try_lock().unwrap();
    assert_eq!(probe(&lab.dir.join(LOCK_FILE)), Held::Taken);
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        drop(held);
    });
    let sent = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&sent);
    drop(Running { lab: &lab, pid, started_at, kill: Box::new(move |pid| noted.lock().unwrap().push(pid)) });
    release.join().unwrap();
    assert_eq!(*sent.lock().unwrap(), Vec::<u32>::new(), "SIGKILL vers un propriétaire déjà récolté");
}

/// I83-A03 · un propriétaire vivant, lancé par ce test, est toujours arrêté à la fin : un seul
/// SIGKILL, à son PID, puis les deux verrous se libèrent.
#[test]
fn running_drop_still_stops_a_live_owner() {
    let lab = lab();
    persistent(&lab);
    let (started, mut running) = start(&lab, limits());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&sent);
    running.kill = Box::new(move |pid| {
        noted.lock().unwrap().push(pid);
        sigkill(pid);
    });
    drop(running);
    assert_eq!(*sent.lock().unwrap(), vec![started.pid]);
    assert!(wait_until(Duration::from_secs(15), || probe(&lab.dir.join(LOCK_FILE)) == Held::Free), "propriétaire encore actif");
    assert!(wait_until(Duration::from_secs(15), || probe(&lab.profile.join(KERNEL_LOCK)) == Held::Free), "Kernel encore actif");
}

pub(super) fn persistent(lab: &Lab) {
    write_mode(&lab.dir, &lab.profile, Mode::Persistent).unwrap();
}

pub(super) fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    done()
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).map(|s| s.lines().map(str::to_owned).collect()).unwrap_or_default()
}

fn project(client: &Attachment) -> (Delivery, Applied) {
    let (snapshot, delivery) = client.snapshot(Box::new(|_, _| {})).unwrap();
    assert!(jobs_of(&snapshot).is_some());
    let applied = client.applied(&delivery, delivery.cursor).unwrap();
    (delivery, applied)
}

fn decision(client: &Attachment) -> Decision {
    project(client).1.decision.unwrap()
}

fn sink(sent: mpsc::Sender<Value>) -> Subscriber {
    Box::new(move |event| {
        let _ = sent.send(event);
    })
}

fn steps(received: &mpsc::Receiver<Value>) -> (Vec<u64>, usize) {
    let mut steps = Vec::new();
    let mut cards = 0;
    while let Ok(event) = received.try_recv() {
        match event["type"].as_str() {
            Some("progress") => steps.push(event["step"].as_u64().unwrap()),
            Some("card") => cards += 1,
            _ => {}
        }
    }
    (steps, cards)
}

/// Attend la fin du propriétaire et du Kernel : verrous libres, socket et jeton retirés.
fn assert_released(lab: &Lab, state: RecordState) {
    assert!(wait_until(Duration::from_secs(15), || inspect(&lab.dir, &lab.profile).owner == Owner::Absent));
    assert!(wait_until(Duration::from_secs(15), || probe(&lab.profile.join(KERNEL_LOCK)) == Held::Free), "Kernel encore actif");
    assert_eq!(read_record(&lab.dir).unwrap().unwrap().state, state);
    assert!(!lab.dir.join(SOCKET_FILE).exists() && !lab.dir.join(TOKEN_FILE).exists());
}

/// L'arrêt demandé tient jusqu'au prochain choix du mode ; une coupure n'en est pas un.
#[test]
fn un_arret_demande_se_distingue_d_une_coupure() {
    let lab = lab();
    persistent(&lab);
    let stopped = || inspect(&lab.dir, &lab.profile).stopped;
    assert!(!stopped(), "jamais démarré");
    let (_, running) = start(&lab, limits());
    assert!(!stopped());
    drop(running);
    assert!(wait_until(Duration::from_secs(15), || inspect(&lab.dir, &lab.profile).owner == Owner::Absent));
    assert!(!stopped(), "tué : pas un arrêt demandé");
    let (_, _running) = start(&lab, limits());
    let window = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let status = window.status().unwrap();
    window.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
    assert!(stopped());
    // « Continuer » choisi de nouveau : le dernier mot de l'utilisateur.
    persistent(&lab);
    assert!(!stopped());
}

#[test]
fn an_ordinary_profile_stays_bound_without_any_service_file() {
    let lab = lab();
    assert_eq!(read_mode(&lab.dir, &lab.profile), Ok(Mode::Bound));
    assert_eq!(bound_start_allowed(&lab.dir, &lab.profile), Ok(()));
    write_mode(&lab.dir, &lab.profile, Mode::Bound).unwrap();
    assert!(!lab.dir.exists(), "un profil ordinaire ne reçoit aucun dossier de service");
    let view = inspect(&lab.dir, &lab.profile);
    assert_eq!((view.owner, view.interrupted, view.uncertain.len(), view.incompatible), (Owner::Absent, None, 0, None));

    // Le choix explicite : dossier et fichier privés, et plus aucun démarrage lié sans service.
    persistent(&lab);
    assert_eq!(fs::metadata(&lab.dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(lab.dir.join(MODE_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    let refused = bound_start_allowed(&lab.dir, &lab.profile).unwrap_err();
    assert!(refused.contains("keep running in the background") && refused.contains("No second harness"), "{refused}");
    crate::i18n::with_language(crate::i18n::Language::French, || {
        assert!(bound_start_allowed(&lab.dir, &lab.profile).unwrap_err().contains("Aucun second harness"));
    });
    // Le choix vaut pour un seul profil.
    let other = lab.profile.with_file_name("q");
    assert!(read_mode(&lab.dir, &other).unwrap_err().contains("another profile"));
    // Sans propriétaire, le retour au mode lié est permis et rend le démarrage ordinaire.
    write_mode(&lab.dir, &lab.profile, Mode::Bound).unwrap();
    assert_eq!(bound_start_allowed(&lab.dir, &lab.profile), Ok(()));
    // Un fichier altéré ou d'un autre format : refus prudent, jamais lu comme « lié ».
    fs::write(lab.dir.join(MODE_FILE), b"{").unwrap();
    assert!(bound_start_allowed(&lab.dir, &lab.profile).is_err());
}

/// SC-039 · Deux fermetures et trois reconnexions : une exécution, une décision, rien de manqué
/// ni de doublé, et la permission jamais acceptée en l'absence du client.
#[test]
fn two_closes_and_three_attaches_keep_one_run_and_one_decision() {
    let lab = lab();
    persistent(&lab);
    let (started, _running) = start(&lab, limits());
    assert_eq!(started.generation, 1);
    assert!(matches!(inspect(&lab.dir, &lab.profile).owner, Owner::Running { generation: 1, .. }));
    // Aucune seconde copie liée pendant que le service tient le profil.
    assert!(bound_start_allowed(&lab.dir, &lab.profile).is_err());

    let (sent_a, received_a) = mpsc::channel();
    let identity = Identity::new().unwrap();
    let a = Attachment::attach_as(&lab.dir, &lab.profile, Role::Writer, limits(), &identity).unwrap();
    assert!(a.welcome().writer && !a.welcome().remote);
    let capabilities = a.capabilities().unwrap();
    assert!(capabilities.contains(&"harness_start".to_owned()));
    assert!(capabilities.iter().all(|m| !m.starts_with("mobile_") && m != "server_shutdown"), "{capabilities:?}");
    let (snapshot, delivery) = a.snapshot(Box::new(move |_, event| sent_a.send(event).unwrap())).unwrap();
    assert_eq!(snapshot["tasks"], json!([]));
    let applied = a.applied(&delivery, delivery.cursor).unwrap();
    let mut proof = applied.proof;
    a.decide(&applied.decision.unwrap(), "harness_start", json!({ "taskId": "t7" })).unwrap();
    let mut seen = Vec::new();
    assert!(wait_until(Duration::from_secs(10), || {
        seen.extend(steps(&received_a).0);
        seen.len() >= 3
    }));
    for seq in 1..=seen.len() as u64 {
        proof = a.advance(&delivery, &proof, seq).unwrap();
    }
    // Fermeture 1 : le client part pendant le tour, le Kernel continue.
    let after = proof.cursor();
    let delivered = a.detach();
    let (rest, cards) = steps(&received_a);
    assert_eq!(delivered - after, rest.len() as u64);
    assert_eq!(cards, 0);
    assert!(wait_until(Duration::from_secs(10), || !lines(&lab.profile.join("cards.log")).is_empty()));

    // Reconnexion 1 : les événements manqués, une fois et dans l'ordre.
    let (sent_b, received_b) = mpsc::channel();
    let b = Attachment::attach_as(&lab.dir, &lab.profile, Role::Writer, limits(), &identity).unwrap();
    assert!(b.welcome().writer);
    // cards.log atteste l'émission seule. Le lecteur du propriétaire traite la carte avant
    // la réponse à la sonde de statut, sur le même flux du Kernel.
    assert_eq!(b.status().unwrap().cursor, STEPS + 1);
    let (result, delivery) = b.replay(&proof, Box::new(move |_, event| sent_b.send(event).unwrap())).unwrap();
    let Resumed::Replayed { events, cursor } = result else { panic!("rattrapage attendu") };
    assert_eq!(events, cursor - after);
    let (missed, cards) = steps(&received_b);
    assert_eq!(cards, 1, "la permission manquée est remise une fois");
    let mut all = seen.clone();
    all.extend(&missed);
    assert_eq!(all, (1..=STEPS).collect::<Vec<_>>(), "ni trou ni doublon");
    assert!(b.applied(&delivery.unwrap(), cursor).unwrap().decision.is_some());
    assert!(lines(&lab.profile.join("decisions.log")).is_empty(), "aucune permission acceptée en l'absence du client");
    let status = b.status().unwrap();
    assert_eq!((status.active.clone(), status.blocking.clone()), (Some(vec!["t7".to_owned()]), Some(vec!["card-t7".to_owned()])));
    assert_eq!(status.clients, 1);
    // Fermeture 2.
    b.detach();

    // Reconnexions 2 et 3, simultanées : un seul écrivain.
    let attach = || {
        let (dir, profile) = (lab.dir.clone(), lab.profile.clone());
        std::thread::spawn(move || Attachment::attach(&dir, &profile, Role::Writer, limits()).unwrap())
    };
    let (c, d) = (attach(), attach());
    let (c, d) = (c.join().unwrap(), d.join().unwrap());
    assert_eq!(u8::from(c.welcome().writer) + u8::from(d.welcome().writer), 1, "un seul propriétaire écrit");
    let (writer, reader) = if c.welcome().writer { (c, d) } else { (d, c) };
    let answer = json!({ "taskId": "t7", "cardId": "card-t7", "decision": "allow" });
    let refused = reader.call("harness_answer", answer.clone()).unwrap_err();
    assert!(refused.contains("Read-only") && refused.contains("Nothing was sent"), "{refused}");
    let permit = decision(&writer);
    writer.decide(&permit, "harness_answer", answer.clone()).unwrap();
    assert!(writer.decide(&permit, "harness_answer", answer).is_err(), "la même décision n'est pas rejouée");
    assert_eq!(lines(&lab.profile.join("decisions.log")), vec!["card-t7 allow".to_owned()]);
    assert_eq!(lines(&lab.profile.join("starts.log")), vec!["t7".to_owned()], "une seule exécution");

    // Arrêt explicite, la décision portant sur ce qui est vu (plus rien d'actif).
    let status = reader.status().unwrap();
    assert_eq!((status.active.clone(), status.blocking.clone()), (Some(vec![]), Some(vec![])));
    reader.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
    assert!(wait_until(Duration::from_secs(5), || !writer.is_alive()));
    assert_eq!(writer.capabilities(), None, "capacités invalidées après la rupture");
    assert!(writer.call("harness_status", Value::Null).unwrap_err().contains("Nothing was sent"));
    // Retour au mode lié après l'arrêt attesté : le profil ordinaire redémarre comme avant.
    write_mode(&lab.dir, &lab.profile, Mode::Bound).unwrap();
    assert_eq!(bound_start_allowed(&lab.dir, &lab.profile), Ok(()));
}

/// AC-39.3 · Les travaux actifs exigent une décision ; un état illisible refuse l'arrêt.
#[test]
fn stop_requires_a_decision_on_active_work_and_refuses_an_unreadable_state() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    writer.decide(&decision(&writer), "harness_start", json!({ "taskId": "t7" })).unwrap();
    assert!(wait_until(Duration::from_secs(10), || !lines(&lab.profile.join("cards.log")).is_empty()));
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(!reader.welcome().writer);
    let status = reader.status().unwrap();
    let decision = StopDecision::of(&status).unwrap();
    assert_eq!(decision.active, vec!["t7".to_owned()]);

    let refused = reader.stop(&StopDecision::default()).unwrap_err();
    assert!(refused.contains("Nothing was stopped"), "{refused}");
    assert!(matches!(inspect(&lab.dir, &lab.profile).owner, Owner::Running { .. }));

    fs::write(lab.profile.join("break-subscribe"), b"").unwrap();
    assert_eq!(reader.status().unwrap().active, None, "état indéterminé");
    assert!(reader.stop(&decision).unwrap_err().contains("could not list its work"));
    assert!(matches!(inspect(&lab.dir, &lab.profile).owner, Owner::Running { .. }));
    fs::remove_file(lab.profile.join("break-subscribe")).unwrap();

    reader.stop(&decision).unwrap();
    assert_released(&lab, RecordState::Stopped);
    assert!(lines(&lab.profile.join("decisions.log")).is_empty(), "l'arrêt n'accepte aucune permission");
}

/// T202 · Un seul propriétaire : un second est refusé sans rien écrire, même quand un démarrage
/// échoue ; un état d'une autre version n'est jamais écrasé.
#[test]
fn a_second_owner_is_refused_and_writes_nothing() {
    let lab = lab();
    persistent(&lab);
    // Un Kernel tient déjà le profil : le démarrage échoue, sa raison est gardée, le verrou rendu.
    let kernel = OpenOptions::new().create(true).write(true).truncate(false).open(lab.profile.join(KERNEL_LOCK)).unwrap();
    kernel.lock().unwrap();
    // US50 · rendu explicitement ([`crate::file_lock`]) : fermé seulement, un enfant lancé au même
    // moment par un autre test le garderait, et le propriétaire suivant verrait encore un Kernel.
    let kernel = crate::file_lock::Locked::held(kernel);
    let refused = spawn_owner(&entry(), &lab.dir, &launch(&lab, limits()), Duration::from_secs(30)).unwrap_err();
    assert!(refused.contains("A Kernel is already running"), "{refused}");
    let view = inspect(&lab.dir, &lab.profile);
    assert_eq!(view.owner, Owner::Absent);
    assert!(view.last_failure.is_some_and(|r| r.contains("already running")));
    assert!(bound_start_allowed(&lab.dir, &lab.profile).is_err(), "l'échec n'ouvre pas la voie à une seconde copie");
    drop(kernel);

    let (started, _running) = start(&lab, limits());
    assert_eq!(started.generation, 2);
    let before = fs::read(lab.dir.join(RECORD_FILE)).unwrap();
    assert!(run_owner(&lab.dir, &launch(&lab, limits())).is_err());
    assert!(spawn_owner(&entry(), &lab.dir, &launch(&lab, limits()), Duration::from_secs(30)).unwrap_err().contains("already holds"));
    assert_eq!(fs::read(lab.dir.join(RECORD_FILE)).unwrap(), before, "le refusé n'écrit rien");
    assert!(write_mode(&lab.dir, &lab.profile, Mode::Bound).unwrap_err().contains("Stop it"));
    assert_eq!(read_mode(&lab.dir, &lab.profile), Ok(Mode::Persistent));

    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    reader.stop(&StopDecision::of(&reader.status().unwrap()).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);

    // Un état d'un autre format : rien ne démarre et il reste tel quel.
    let foreign = br#"{"format":99}"#;
    fs::write(lab.dir.join(RECORD_FILE), foreign).unwrap();
    assert!(spawn_owner(&entry(), &lab.dir, &launch(&lab, limits()), Duration::from_secs(30)).is_err());
    assert_eq!(fs::read(lab.dir.join(RECORD_FILE)).unwrap(), foreign);
    assert!(matches!(inspect(&lab.dir, &lab.profile).owner, Owner::Indeterminate(_)));
}

/// Version, jeton, profil, nombre de clients, taille et méthodes : tout est vérifié.
#[test]
fn attachments_are_checked_and_requests_are_bounded() {
    let lab = lab();
    persistent(&lab);
    let limits = Limits { clients: 2, request_bytes: 4096, ..limits() };
    let (_, _running) = start(&lab, limits);
    let token = fs::read_to_string(lab.dir.join(TOKEN_FILE)).unwrap();
    assert_eq!(fs::metadata(lab.dir.join(TOKEN_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    let hello = |hello: Value| {
        let stream = std::os::unix::net::UnixStream::connect(lab.dir.join(SOCKET_FILE)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        (&stream).write_all(format!("{}\n", json!({ "hello": hello })).as_bytes()).unwrap();
        let mut reader = io::BufReader::new(stream.try_clone().unwrap());
        let answer: Value = serde_json::from_slice(&owner::read_line(&mut reader, 1 << 20).unwrap().unwrap()).unwrap();
        (answer, stream, reader)
    };
    let profile = lab.profile.clone();
    let reason = |hello_value: Value| hello(hello_value).0["refused"]["reason"].as_str().map(str::to_owned);
    assert_eq!(reason(json!({ "serviceVersion": 1, "token": token, "profile": profile })).as_deref(), Some("version"));
    assert_eq!(reason(json!({ "serviceVersion": 99, "token": token, "profile": profile })).as_deref(), Some("version"));
    assert_eq!(reason(json!({ "serviceVersion": SERVICE_VERSION, "token": "0", "profile": profile })).as_deref(), Some("token"));
    assert_eq!(reason(json!({ "serviceVersion": SERVICE_VERSION, "token": token, "profile": lab.dir })).as_deref(), Some("profile"));

    // Une requête trop grande ferme la connexion de ce seul client.
    let (welcome, stream, mut reader) = hello(json!({ "serviceVersion": SERVICE_VERSION, "token": token, "profile": profile, "role": "reader", "client": random_key().unwrap() }));
    assert_eq!(welcome["welcome"]["remote"], false);
    (&stream).write_all(&vec![b'x'; 5000]).unwrap();
    (&stream).write_all(b"\n").unwrap();
    let mut ended = false;
    for _ in 0..3 {
        match owner::read_line(&mut reader, 1 << 20) {
            Ok(None) | Err(_) => {
                ended = true;
                break;
            }
            Ok(Some(_)) => {}
        }
    }
    assert!(ended, "connexion fermée après une requête trop grande");

    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits).unwrap();
    for refused in ["server_shutdown", "mobile_hello", "harness_mcp_gateway"] {
        assert!(writer.call(refused, Value::Null).unwrap_err().contains("refused"), "{refused}");
    }
    let methods = writer.call("server_methods", Value::Null).unwrap();
    let names: Vec<&str> = methods.as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names, vec!["harness_start", "harness_answer", "harness_sessions"]);
    let second = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits).unwrap();
    assert!(Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits).unwrap_err().contains("Too many clients"));
    second.stop(&StopDecision::of(&second.status().unwrap()).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

/// T199 · Panne du propriétaire après admission : l'effet reste incertain et signalé, rien n'est
/// renvoyé, le Kernel s'arrête avec son tube, et un seul propriétaire reprend le profil.
#[test]
fn a_crash_after_admission_is_reported_and_never_resent() {
    let lab = lab();
    persistent(&lab);
    let (started, running) = start(&lab, limits());
    let writer = Arc::new(Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap());
    let old = decision(&writer);
    let call = {
        let permit = old.clone();
        let writer = Arc::clone(&writer);
        std::thread::spawn(move || writer.decide(&permit, "harness_send", json!({ "taskId": "t7", "slow": true })))
    };
    assert!(wait_until(Duration::from_secs(10), || {
        !lines(&lab.profile.join("slow.log")).is_empty()
            && read_record(&lab.dir).ok().flatten().is_some_and(|r| r.inflight.len() == 1)
    }));
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(reader.stop(&StopDecision::default()).unwrap_err().contains("still waiting"));
    drop(reader);

    // SAFETY : le propriétaire lancé par ce test, qui tient encore son verrou.
    assert_eq!(probe(&lab.dir.join(LOCK_FILE)), Held::Taken);
    unsafe { libc::kill(started.pid as i32, libc::SIGKILL) };
    let error = call.join().unwrap().unwrap_err();
    assert!(error.contains("not resent") && error.contains("unknown"), "{error}");
    assert!(wait_until(Duration::from_secs(15), || probe(&lab.profile.join(KERNEL_LOCK)) == Held::Free), "le Kernel s'arrête avec son tube");
    drop(running);

    let view = inspect(&lab.dir, &lab.profile);
    assert_eq!((view.owner.clone(), view.interrupted), (Owner::Absent, Some(1)));
    assert_eq!(view.uncertain, vec![Uncertain { generation: 1, method: "harness_send".into(), task_id: Some("t7".into()), cause: Cause::HostInterrupted }]);
    assert!(bound_start_allowed(&lab.dir, &lab.profile).is_err(), "l'absence du service n'autorise pas une seconde copie");

    let (restarted, _running) = start(&lab, limits());
    assert_eq!(restarted.generation, 2);
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    assert_eq!((writer.welcome().interrupted, writer.welcome().uncertain), (Some(1), 1));
    assert_eq!(lines(&lab.profile.join("slow.log")).len(), 1, "jamais renvoyée");
    assert!(reader.acknowledge().is_err(), "seul l'écrivain reconnaît l'interruption");
    assert!(writer.acknowledge().is_err(), "accusé avant relecture après panne");
    let permit = decision(&writer);
    assert!(writer.acknowledge_with(&old).is_err());
    assert!(writer.decide(&old, "harness_send", json!({ "slow": true })).is_err());
    assert_eq!(writer.status().unwrap().uncertain.len(), 1);
    writer.acknowledge_with(&permit).unwrap();
    assert_eq!(lines(&lab.profile.join("slow.log")).len(), 1);
    let status = reader.status().unwrap();
    assert_eq!((status.interrupted, status.uncertain.len()), (None, 0));
    reader.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

/// I50-A03 · Codex P1 : la réponse d'une commande admise arrive après le départ de son client.
/// Mise en file, elle n'est jamais écrite sur le socket : la commande reste signalée
/// (`ClientLeft`) au client qui revient, au lieu d'être retirée comme remise.
#[test]
fn a_reply_never_written_to_a_departed_client_stays_reported() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let token = fs::read_to_string(lab.dir.join(TOKEN_FILE)).unwrap();
    let stream = std::os::unix::net::UnixStream::connect(lab.dir.join(SOCKET_FILE)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let hello = json!({ "hello": { "serviceVersion": SERVICE_VERSION, "token": token, "profile": lab.profile, "role": "writer", "client": random_key().unwrap() } });
    (&stream).write_all(format!("{hello}\n").as_bytes()).unwrap();
    let mut reader = io::BufReader::new(stream.try_clone().unwrap());
    let welcome: Value = serde_json::from_slice(&owner::read_line(&mut reader, 1 << 20).unwrap().unwrap()).unwrap();
    assert_eq!(welcome["welcome"]["writer"], true, "{welcome}");
    let mut read = || -> Value {
        serde_json::from_slice(&owner::read_line(&mut reader, 1 << 20).unwrap().unwrap()).unwrap()
    };
    writeln!(&stream, "{}", json!({ "id": 2, "method": "subscribe" })).unwrap();
    assert_eq!(read()["feed"], 2);
    let snapshot = read();
    assert_eq!(snapshot["result"]["tasks"], json!([]));
    writeln!(&stream, "{}", json!({ "id": 3, "service": "applied", "receipt": snapshot["receipt"], "cursor": 0 })).unwrap();
    let applied = read();
    assert!(applied["result"]["permit"].is_string());
    let proof = applied["result"]["proof"].as_str().unwrap();
    let permit = applied["result"]["permit"].as_str().unwrap();
    let receipt = snapshot["receipt"].as_str().unwrap();
    assert!(proof != permit && proof != receipt && receipt != permit);
    for key in [proof, receipt] {
        writeln!(&stream, "{}", json!({ "id": 4, "service": "acknowledge", "permit": key })).unwrap();
        let reply = read();
        assert!(reply["error"].is_string() && !reply.to_string().contains(key));
    }
    let request = json!({ "id": 1, "permit": applied["result"]["permit"], "method": "harness_send", "params": { "taskId": "t7", "hold": true } });
    (&stream).write_all(format!("{request}\n").as_bytes()).unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        !lines(&lab.profile.join("held.log")).is_empty() && read_record(&lab.dir).ok().flatten().is_some_and(|r| r.inflight.len() == 1)
    }));
    let traces = [
        fs::read_to_string(lab.dir.join(RECORD_FILE)).unwrap(),
        fs::read_to_string(lab.dir.join(MODE_FILE)).unwrap(),
        fs::read_to_string(&lab.log).unwrap(),
        fs::read_to_string(lab.profile.join("held.log")).unwrap(),
    ];
    for key in [proof, permit, receipt] {
        assert!(traces.iter().all(|trace| !trace.contains(key)));
    }
    // Le client part avant la réponse ; le propriétaire le détache.
    stream.shutdown(std::net::Shutdown::Both).unwrap();
    drop((reader, stream));
    let observer = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(wait_until(Duration::from_secs(10), || observer.status().is_ok_and(|s| s.clients == 1)), "client parti encore inscrit");
    fs::write(lab.profile.join("release"), b"").unwrap();
    assert!(wait_until(Duration::from_secs(10), || read_record(&lab.dir).ok().flatten().is_some_and(|r| r.inflight.is_empty())), "commande jamais réglée");
    assert_eq!(
        inspect(&lab.dir, &lab.profile).uncertain,
        vec![Uncertain { generation: 1, method: "harness_send".into(), task_id: Some("t7".into()), cause: Cause::ClientLeft }],
        "réponse jamais écrite : l'effet doit rester signalé"
    );
    let status = observer.status().unwrap();
    assert_eq!(status.uncertain.len(), 1);
    observer.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

/// Le Kernel qui s'arrête de lui-même termine le propriétaire : les clients l'apprennent, leurs
/// capacités tombent, la commande en cours reste incertaine.
#[test]
fn losing_the_kernel_ends_the_owner_and_invalidates_clients() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let (sent, received) = mpsc::channel();
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let (_, delivery) = writer.snapshot(Box::new(move |_, event| sent.send(event).unwrap())).unwrap();
    let permit = writer.applied(&delivery, delivery.cursor).unwrap().decision.unwrap();
    assert!(writer.decide(&permit, "harness_exit", Value::Null).is_err());
    let lost = received.recv_timeout(Duration::from_secs(15)).unwrap();
    assert_eq!(lost, json!({ "type": "harnessLost" }));
    assert_eq!(writer.capabilities(), None);
    assert_released(&lab, RecordState::Lost);
    let view = inspect(&lab.dir, &lab.profile);
    assert_eq!(view.interrupted, None);
    assert!(view.uncertain.iter().any(|u| u.method == "harness_exit" && u.cause == Cause::HostLost), "{:?}", view.uncertain);
}

/// Un client revenu trop tard, ou d'une autre génération, relit un instantané complet.
#[test]
fn a_late_client_reads_a_full_snapshot() {
    let lab = lab();
    persistent(&lab);
    let (started, _running) = start(&lab, Limits { backlog_events: 5, ..limits() });
    let id = Identity::new().unwrap();
    let writer = reconnect(&lab, &id, Role::Writer);
    let (_, applied) = project(&writer);
    writer.decide(&applied.decision.unwrap(), "harness_start", json!({ "taskId": "t7" })).unwrap();
    let after = writer.detach();
    assert!(wait_until(Duration::from_secs(10), || !lines(&lab.profile.join("cards.log")).is_empty()));
    let (sent, received) = mpsc::channel();
    let back = reconnect(&lab, &id, Role::Writer);
    assert_eq!(back.status().unwrap().cursor, STEPS + 1);
    let replayed = sent.clone();
    let (result, delivery) = back.replay(&applied.proof, Box::new(move |_, event| replayed.send(event).unwrap())).unwrap();
    assert!(matches!(result, Resumed::Resync { .. }) && delivery.is_none());
    assert!(matches!(back.resume(started.generation, after, sink(sent.clone())).unwrap(), Resumed::Resync { .. }));
    assert!(matches!(back.resume(started.generation + 1, back.cursor(), sink(sent.clone())).unwrap(), Resumed::Resync { .. }));
    assert_eq!(steps(&received), (vec![], 0), "aucun rattrapage partiel");
    let (snapshot, _) = back.subscribe(sink(sent)).unwrap();
    assert_eq!(snapshot["tasks"], json!([{ "taskId": "t7", "state": "running" }]));
    assert_eq!(snapshot["cards"][0]["id"], "card-t7");
    let status = back.status().unwrap();
    back.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

#[test]
fn jobs_are_read_from_the_snapshot_or_left_indeterminate() {
    let snapshot = json!({
        "tasks": [{ "taskId": "b", "state": "running" }, { "taskId": "a", "state": "starting" }, { "taskId": "c", "state": "idle" }],
        "cards": [{ "id": "k", "taskId": "a" }],
        "questions": [{ "id": "q", "taskId": "b" }],
    });
    assert_eq!(jobs_of(&snapshot), Some((vec!["a".into(), "b".into()], vec!["k".into(), "q".into()])));
    assert_eq!(jobs_of(&json!({ "tasks": [{ "taskId": "a" }] })), None);
    assert_eq!(jobs_of(&json!({})), None);
    assert!(is_mutation("harness_answer") && is_mutation("harness_start") && !is_mutation("subscribe"));
    assert!(!relayed("server_shutdown") && !relayed("mobile_hello") && relayed("harness_status"));
}

#[test]
fn the_owner_must_not_retain_a_launch_command_on_disk() {
    let lab = lab();
    persistent(&lab);
    let (_started, _running) = start(&lab, limits());
    assert!(!lab.dir.join("launch.json").exists(), "no executable command should be left to replay");
}

#[test]
fn a_previous_generation_cannot_stop_a_new_owner_even_if_both_are_idle() {
    let lab = lab();
    persistent(&lab);
    let stale = {
        let (_started, _running) = start(&lab, limits());
        let client = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
        let decision = StopDecision::of(&client.status().unwrap()).unwrap();
        client.stop(&decision).unwrap();
        assert_released(&lab, RecordState::Stopped);
        decision
    };
    let (_started, _running) = start(&lab, limits());
    let client = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(client.stop(&stale).is_err());
    let fresh = StopDecision::of(&client.status().unwrap()).unwrap();
    client.stop(&fresh).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

#[test]
fn a_partial_snapshot_never_means_an_empty_work_queue() {
    assert!(jobs_of(&json!({"tasks":[],"cards":[]})).is_none());
    assert!(jobs_of(&json!({"tasks":[{"state":"unknown","taskId":"t"}],"cards":[],"questions":[]})).is_none());
    assert!(jobs_of(&json!({"tasks":[{"state":"running","taskId":""}],"cards":[],"questions":[]})).is_none());
    assert!(jobs_of(&json!({"tasks":[],"cards":[{"id":"x"},{"id":"x"}],"questions":[]})).is_none());
}

#[test]
fn the_application_attaches_one_writer_and_never_relays_an_observer_command() {
    use crate::harness::daemon::Daemon;
    let lab = lab();
    persistent(&lab);
    let (_started, _running) = start(&lab, limits());
    let first = Daemon::attach_service(&Profiles::default(), &lab.dir, &lab.profile, "test").unwrap();
    let second = Daemon::attach_service(&Profiles::default(), &lab.dir, &lab.profile, "test").unwrap();
    assert!(first.connection().unwrap().writer);
    assert!(!second.connection().unwrap().writer);
    assert!(Daemon::attach_service(&Profiles::default(), &lab.dir, &lab.profile, "different").is_err());
    let methods = second.call("server_methods", Value::Null).unwrap();
    assert_eq!(methods, json!([{"name":"harness_sessions"}]));
    let (sent, received) = mpsc::channel();
    second.subscribe(sink(sent));
    assert_eq!(second.call("subscribe", Value::Null).unwrap()["tasks"], json!([]));
    let params = json!({"taskId":"t7"});
    assert!(second.call("harness_start", params.clone()).unwrap_err().contains("Read only"));
    // Cet appel direct ne porte aucune attestation.
    assert!(first.call("harness_start", params.clone()).unwrap_err().contains("Read and apply"));
    assert!(lines(&lab.profile.join("starts.log")).is_empty());
    let direct = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sub, _) = project(&direct);
    assert!(direct.promote(&sub).is_err());
    first.stop(Duration::from_secs(2));
    assert!(!first.is_alive());
    assert!(second.is_alive());
    // close ferme le socket local avant que le propriétaire ait forcément vu le départ.
    assert!(wait_until(Duration::from_secs(5), || !direct.status().unwrap().writer_attached));
    direct.promote(&sub).unwrap();
    direct.decide(&decision(&direct), "harness_start", params).unwrap();
    assert_eq!(lines(&lab.profile.join("starts.log")), ["t7"]);
    let mut seen = Vec::new();
    assert!(wait_until(Duration::from_secs(10), || {
        seen.extend(steps(&received).0);
        seen.len() >= 3
    }));
    assert!(second.connection().unwrap().cursor >= 3);
    second.stop(Duration::from_secs(2));
    assert!(matches!(inspect(&lab.dir, &lab.profile).owner, Owner::Running { .. }));
    let back = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    back.stop(&StopDecision::of(&back.status().unwrap()).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

#[test]
fn only_a_private_regular_file_can_confirm_persistence() {
    let lab = lab();
    persistent(&lab);
    let mode = lab.dir.join(MODE_FILE);
    let moved = lab.dir.join("previous");
    fs::rename(&mode, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &mode).unwrap();
    assert!(read_mode(&lab.dir, &lab.profile).is_err());
    fs::remove_file(&mode).unwrap();
    fs::rename(&moved, &mode).unwrap();
    fs::set_permissions(&mode, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_mode(&lab.dir, &lab.profile).is_err());
}

/// US50 · la sonde rend explicitement le verrou libre qu'elle vient de prendre
/// ([`crate::file_lock`]) : un enfant lancé par un autre fil pendant la sonde garde une copie du
/// descripteur jusqu'à son `exec`, et le propriétaire lancé juste après se croyait doublé
/// (« already holds »). Le refus reste entier tant qu'un détenteur tient vraiment le verrou.
#[test]
fn a_probe_leaves_the_owner_lock_free_even_if_a_child_keeps_a_copy() {
    use crate::file_lock::testing::ForkedChild;
    use std::os::unix::fs::OpenOptionsExt as _;
    let lab = lab();
    persistent(&lab);
    let lock = lab.dir.join(LOCK_FILE);
    OpenOptions::new().create(true).write(true).truncate(false).mode(0o600).open(&lock).unwrap();
    let mut child = None;
    let probed = probing(&lock, || child = Some(ForkedChild::hold()));
    let child = child.expect("enfant lancé pendant la sonde");
    let again = probe(&lock);
    // Une ouverture indépendante tient lieu de propriétaire : aucun processus lancé ni signalé.
    let holder = OpenOptions::new().write(true).open(&lock).unwrap();
    let taken = holder.try_lock().is_ok();
    let held = taken.then(|| crate::file_lock::Locked::held(holder));
    let refused = probe(&lock);
    child.release();
    assert_eq!(probed, Held::Free);
    assert_eq!(again, Held::Free, "verrou rendu par la sonde, copie héritée encore ouverte");
    assert!(taken, "verrou refusé à un nouveau détenteur après une sonde");
    assert_eq!(refused, Held::Taken, "détenteur en place : le verrou est de nouveau exclusif");
    drop(held);
    assert_eq!(probe(&lock), Held::Free, "verrou rendu par son détenteur");
}

#[test]
fn admission_session_folder_requires_the_writer_but_readers_can_watch_and_stop() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (_, cursor) = reader.subscribe(Box::new(|_| {})).unwrap();
    assert_eq!(reader.call("harness_status", Value::Null).unwrap()["available"], true);
    let params = json!({ "taskId": "t" });
    let before = reader.status().unwrap();
    assert!(reader.call("harness_session_folder", params.clone()).unwrap_err().contains("Read-only"));
    assert_eq!(reader.status().unwrap().revision, before.revision);
    assert!(!lab.profile.join("folders.log").try_exists().unwrap());
    assert_eq!(reader.detach(), cursor);

    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    assert_eq!(writer.status().unwrap().clients, 1);
    assert_eq!(writer.decide(&decision(&writer), "harness_session_folder", params).unwrap(), json!(lab.profile));
    assert_eq!(writer.status().unwrap().revision, before.revision + 1);
    assert_eq!(lines(&lab.profile.join("folders.log")), ["t"]);
    writer.detach();
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let status = reader.status().unwrap();
    assert_eq!(status.clients, 1);
    assert!(!status.writer_attached);
    reader.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
}

#[test]
fn admission_keeps_write_observation_and_reader_subscription() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sent, received) = mpsc::channel();
    reader.subscribe(sink(sent)).unwrap();
    let permit = decision(&writer);
    writer.decide(&permit, "harness_start", json!({ "write": true })).unwrap();
    let event = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(event["card"]["name"], "fs.write");
    let answer = json!({ "cardId": "w", "decision": "allow" });
    assert!(reader.call("harness_answer", answer.clone()).unwrap_err().contains("Read-only"));
    let refusal = writer.decide(&permit, "harness_answer", answer).unwrap_err();
    assert!(refusal.contains("Cannot verify the file"), "{refusal}");
    assert_eq!(lines(&lab.profile.join("journal.log")), ["t"]);
    assert!(!lab.profile.join("decisions.log").try_exists().unwrap());
    assert_eq!(reader.detach(), 1);
}

thread_local! {
    static FAULTS: std::cell::RefCell<std::collections::VecDeque<&'static str>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

pub(super) fn fail_at(steps: &[&'static str]) {
    FAULTS.with_borrow_mut(|faults| *faults = steps.iter().copied().collect());
}

pub(super) fn fault(name: &str, step: &str) -> io::Result<()> {
    FAULTS.with_borrow_mut(|faults| {
        let step = match (name, step) {
            (RECOVERY_FILE, "sync") => "backup",
            (RECOVERY_FILE, "rename") => "recreate",
            (RECORD_FILE, step) => step,
            _ => return Ok(()),
        };
        if faults.front() == Some(&step) {
            faults.pop_front();
            return Err(io::Error::other(format!("panne {step}")));
        }
        Ok(())
    })
}

#[test]
fn v2_writer_cannot_decide_on_delivery_or_welcome() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    assert!(writer.welcome().writer);
    let before = writer.status().unwrap().revision;
    assert!(writer.call("harness_start", Value::Null).is_err(), "départ dès l'accueil");
    writer.subscribe(Box::new(|_| {})).unwrap();
    assert!(writer.call("harness_start", Value::Null).is_err(), "départ dès livraison");
    assert_eq!(writer.status().unwrap().revision, before);
    assert!(lines(&lab.profile.join("starts.log")).is_empty());
}

#[test]
fn v2_empty_replay_requires_proof() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let result = reader.resume(reader.welcome().generation, reader.cursor(), Box::new(|_| {})).unwrap();
    assert!(matches!(result, Resumed::Resync { .. }));
}

#[test]
fn v2_concurrent_subscriptions_reject_the_late_result() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    fs::write(lab.profile.join("delay-first"), []).unwrap();
    let writer = Arc::new(Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap());
    let first = Arc::clone(&writer);
    let delayed = std::thread::spawn(move || first.subscribe(Box::new(|_| {})));
    assert!(wait_until(Duration::from_secs(5), || lab.profile.join("waiting").exists()));
    let current = decision(&writer);
    fs::write(lab.profile.join("release"), []).unwrap();
    assert!(delayed.join().unwrap().is_err(), "instantané remplacé accepté");
    writer.decide(&current, "harness_start", Value::Null).unwrap();
}

#[test]
fn v2_stale_decision_cannot_use_the_new_subscription() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let old = decision(&writer);
    let delayed = || writer.decide(&old, "harness_start", Value::Null);
    let current = decision(&writer);
    assert!(writer.acknowledge_with(&old).is_err());
    assert!(delayed().is_err(), "ancienne décision transmise");
    assert!(lines(&lab.profile.join("starts.log")).is_empty());
    writer.decide(&current, "harness_start", Value::Null).unwrap();
    assert_eq!(lines(&lab.profile.join("starts.log")), ["t7"]);
}

fn reconnect(lab: &Lab, identity: &Identity, role: Role) -> Attachment {
    Attachment::attach_as(&lab.dir, &lab.profile, role, limits(), identity).unwrap()
}

fn resync(client: &Attachment, proof: &ResumeProof) {
    let (result, delivery) = client.replay(proof, Box::new(|_, _| {})).unwrap();
    assert!(matches!(result, Resumed::Resync { .. }));
    assert!(delivery.is_none());
}

#[test]
fn v2_wrong_identity_consumes_both_detached_proofs() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let a = Identity::new().unwrap();
    let b = Identity::new().unwrap();
    let previous = |id| {
        let client = reconnect(&lab, id, Role::Reader);
        let proof = project(&client).1.proof;
        client.detach();
        proof
    };
    let original = previous(&a);
    let own = previous(&b);
    let client = reconnect(&lab, &b, Role::Reader);
    resync(&client, &original);
    client.detach();
    resync(&reconnect(&lab, &a, Role::Reader), &original);
    resync(&reconnect(&lab, &b, Role::Reader), &own);
}

#[test]
fn v2_witness_limit_and_empty_replay_after_socket_loss() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, Limits { clients: 2, ..limits() });
    let keep = || {
        let id = Identity::new().unwrap();
        let writer = reconnect(&lab, &id, Role::Writer);
        let (_, applied) = project(&writer);
        writer.detach();
        (id, applied)
    };
    let (first, evicted) = keep();
    let (second, retained) = keep();
    let (third, latest) = keep();
    let writer = reconnect(&lab, &first, Role::Writer);
    resync(&writer, &evicted.proof);
    writer.detach();
    let writer = reconnect(&lab, &second, Role::Writer);
    let (result, delivery) = writer.replay(&retained.proof, Box::new(|_, _| {})).unwrap();
    assert_eq!(result, Resumed::Replayed { events: 0, cursor: 0 });
    assert!(writer.call("harness_start", Value::Null).is_err());
    let applied = writer.applied(&delivery.unwrap(), 0).unwrap();
    assert!(writer.decide(&retained.decision.unwrap(), "harness_start", Value::Null).is_err());
    assert!(writer.acknowledge_with(&latest.decision.unwrap()).is_err());
    assert!(lines(&lab.profile.join("starts.log")).is_empty());
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    drop(writer);
    assert!(wait_until(Duration::from_secs(5), || reader.status().unwrap().clients == 1));
    let back = reconnect(&lab, &second, Role::Writer);
    let (result, delivery) = back.replay(&applied.proof, Box::new(|_, _| {})).unwrap();
    assert_eq!(result, Resumed::Replayed { events: 0, cursor: 0 });
    back.detach();
    let back = reconnect(&lab, &second, Role::Writer);
    resync(&back, &applied.proof);
    assert!(back.applied(&delivery.unwrap(), 0).is_err());
    back.detach();
    resync(&reconnect(&lab, &third, Role::Reader), &latest.proof);
}

#[test]
fn v2_refresh_errors_gaps_and_duplicate_connections_revoke_before_retry() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let id = Identity::new().unwrap();
    let client = reconnect(&lab, &id, Role::Writer);
    let old = decision(&client);
    assert!(Attachment::attach_as(&lab.dir, &lab.profile, Role::Writer, limits(), &id).is_err());
    let refused = |permit: &Decision| assert!(client.decide(permit, "harness_start", Value::Null).is_err());
    refused(&old);
    let old = decision(&client);
    fs::write(lab.profile.join("break-subscribe"), []).unwrap();
    assert!(client.subscribe(Box::new(|_| {})).unwrap_err().contains("snapshot unavailable"));
    refused(&old);
    fs::remove_file(lab.profile.join("break-subscribe")).unwrap();
    let (sub, applied) = project(&client);
    assert!(client.advance(&sub, &applied.proof, 1).is_err());
    refused(&applied.decision.unwrap());
    let (sub, applied) = project(&client);
    client.revoke(&sub).unwrap();
    refused(&applied.decision.unwrap());
    assert_eq!(client.status().unwrap().revision, 1);
    assert!(lines(&lab.profile.join("starts.log")).is_empty());
    client.decide(&decision(&client), "harness_start", Value::Null).unwrap();
    assert_eq!(lines(&lab.profile.join("starts.log")), ["t7"]);
}

#[test]
fn v2_four_readers_promote_one_in_place_and_require_refresh() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let clients: Vec<_> = (0..4).map(|_| {
        let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
        let (delivery, applied) = project(&reader);
        assert!(applied.decision.is_none());
        (reader, delivery)
    }).collect();
    let start = std::sync::Barrier::new(clients.len());
    let winners = std::thread::scope(|scope| {
        let handles: Vec<_> = clients.iter().enumerate().map(|(index, (client, delivery))| {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                client.promote(delivery).ok().map(|()| index)
            })
        }).collect();
        handles.into_iter().filter_map(|h| h.join().unwrap()).collect::<Vec<_>>()
    });
    assert_eq!(winners.len(), 1);
    let (writer, old) = &clients[winners[0]];
    assert!(writer.applied(old, 0).is_err());
    assert!(writer.call("harness_start", Value::Null).is_err());
    let permit = decision(writer);
    for (index, (client, sub)) in clients.iter().enumerate() {
        let status = client.status().unwrap();
        assert_eq!(status.clients, 4);
        assert!(status.writer_attached);
        if index != winners[0] {
            assert!(client.promote(sub).is_err());
            assert!(client.decide(&permit, "harness_start", Value::Null).is_err());
        }
    }
    writer.decide(&permit, "harness_start", Value::Null).unwrap();
    assert_eq!(lines(&lab.profile.join("starts.log")), ["t7"]);
}

#[test]
fn v2_preserves_existing_records_and_refuses_an_older_welcome() {
    use std::os::unix::net::UnixListener;
    let lab = lab();
    persistent(&lab);
    let mut previous = Record::next(None, &lab.profile);
    previous.service_version = 1;
    previous.state = RecordState::Running;
    previous.inflight.push(Inflight { id: 1, method: "harness_send".into(), task_id: None });
    write_record(&lab.dir, &previous).unwrap();
    assert_eq!(read_record(&lab.dir).unwrap().unwrap(), previous);
    write_private(&lab.dir, TOKEN_FILE, b"test").unwrap();
    let socket = lab.dir.join(SOCKET_FILE);
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        for answer in [json!({ "welcome": { "serviceVersion": 1 } }), json!({ "refused": { "reason": "version" } })] {
            let (stream, _) = listener.accept().unwrap();
            let line = owner::read_line(&mut io::BufReader::new(&stream), 4096).unwrap().unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&line).unwrap()["hello"]["serviceVersion"], 2);
            writeln!(&stream, "{answer}").unwrap();
        }
    });
    let attempt = || Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap_err();
    assert!(attempt().contains("restart"));
    assert!(crate::i18n::with_language(crate::i18n::Language::French, attempt).contains("redémarre"));
    peer.join().unwrap();
    assert!(bound_start_allowed(&lab.dir, &lab.profile).is_err());
    assert_eq!(read_record(&lab.dir).unwrap().unwrap(), previous);
    fs::remove_file(socket).unwrap();
    let (started, _running) = start(&lab, limits());
    assert_eq!(started.generation, 2);
    let view = inspect(&lab.dir, &lab.profile);
    assert_eq!(view.interrupted, Some(1));
    assert_eq!(view.uncertain.len(), 1);
}

#[test]
fn v2_foreign_replay_also_invalidates_a_still_connected_proof() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let id = Identity::new().unwrap();
    let writer = reconnect(&lab, &id, Role::Writer);
    let (_, applied) = project(&writer);
    let stranger = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    resync(&stranger, &applied.proof);
    writer.detach();
    let back = reconnect(&lab, &id, Role::Writer);
    resync(&back, &applied.proof);
}

#[test]
fn v2_impossible_application_needs_a_new_read() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let (_, delivery) = writer.snapshot(Box::new(|_, _| {})).unwrap();
    assert!(writer.applied(&delivery, delivery.cursor + 1).is_err());
    assert!(writer.applied(&delivery, delivery.cursor).is_err());
    let permit = decision(&writer);
    writer.decide(&permit, "harness_start", Value::Null).unwrap();
}

#[test]
fn v2_concurrent_event_can_be_applied_before_attesting() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sent, received) = mpsc::channel();
    let (_, delivery) = reader.snapshot(Box::new(move |seq, event| {
        let _ = sent.send((seq, event));
    })).unwrap();
    writer.decide(&decision(&writer), "harness_start", json!({ "write": true })).unwrap();
    let (seq, event) = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(seq, Some(delivery.cursor + 1));
    assert_eq!(event["card"]["name"], "fs.write");
    let Err(reason) = reader.applied(&delivery, delivery.cursor) else { panic!("retard accepté") };
    assert!(reason.contains("remaining events"));
    let applied = reader.applied(&delivery, seq.unwrap()).unwrap();
    assert!(applied.decision.is_none());
    assert_eq!(applied.proof.cursor(), 1);
}

fn after_revocation(check: impl FnOnce(Attachment, mpsc::Receiver<Value>, Running<'_>)) {
    let lab = lab();
    persistent(&lab);
    let (_, running) = start(&lab, limits());
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let (sent, received) = mpsc::channel();
    let (_, delivery) = reader.snapshot(Box::new(move |seq, event| {
        assert_eq!(seq, None);
        sent.send(event).unwrap();
    })).unwrap();
    let applied = reader.applied(&delivery, delivery.cursor).unwrap();
    let stranger = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    resync(&stranger, &applied.proof);
    stranger.decide(&decision(&stranger), "harness_start", json!({ "write": true })).unwrap();
    assert_eq!(reader.status().unwrap().cursor, 1);
    assert_eq!(received.try_recv().unwrap(), json!({ "type": "serviceRevoked" }));
    assert_eq!(reader.cursor(), 0);
    assert!(reader.capabilities().is_some());
    assert!(reader.applied(&delivery, delivery.cursor).is_err());
    stranger.detach();
    check(reader, received, running);
}

fn expect_loss(reader: Attachment, received: mpsc::Receiver<Value>, running: Running<'_>) {
    drop(running);
    assert_eq!(received.recv_timeout(Duration::from_secs(5)), Ok(json!({ "type": "harnessLost" })));
    assert_eq!(reader.capabilities(), None);
    assert!(!reader.is_alive());
    reader.detach(); // Attend la fin du lecteur avant de compter les annonces.
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn v2_revoked_then_lost_notifies_once() {
    after_revocation(expect_loss);
}

#[test]
fn v2_revoked_then_replaced_only_notifies_successor() {
    after_revocation(|reader, old, running| {
        let (sent, received) = mpsc::channel();
        reader.subscribe(sink(sent)).unwrap();
        assert_eq!(old.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
        expect_loss(reader, received, running);
    });
}

#[test]
fn v2_revoked_then_detached_stays_silent() {
    after_revocation(|reader, received, _running| {
        reader.detach();
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    });
}

fn revoked_subscription(duplicate: bool) {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let id = Identity::new().unwrap();
    let writer = reconnect(&lab, &id, Role::Writer);
    let (sent, received) = mpsc::channel();
    let (_, delivery) = writer.snapshot(Box::new(move |seq, event| { let _ = sent.send((seq, event)); })).unwrap();
    let applied = writer.applied(&delivery, delivery.cursor).unwrap();
    let other = Identity::new().unwrap();
    let reader = reconnect(&lab, &other, Role::Writer);
    assert!(!reader.welcome().writer);
    let (events, seen) = mpsc::channel();
    let (_, sub) = reader.snapshot(Box::new(move |seq, _| { let _ = events.send(seq); })).unwrap();
    let witness = reader.applied(&sub, sub.cursor).unwrap();
    assert!(witness.decision.is_none());
    if duplicate {
        assert!(Attachment::attach_as(&lab.dir, &lab.profile, Role::Reader, limits(), &id).is_err());
    } else {
        let stranger = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
        resync(&stranger, &applied.proof);
        stranger.detach();
    }
    // La réponse de statut sur le même flux suit nécessairement la révocation.
    assert_eq!(writer.status().unwrap().revision, 1);
    let (seq, notice) = received.try_recv().expect("le titulaire doit apprendre la révocation");
    assert_eq!((seq, notice["type"].as_str()), (None, Some("serviceRevoked")));
    assert!(writer.decide(&applied.decision.unwrap(), "harness_start", Value::Null).is_err());
    assert!(writer.applied(&delivery, delivery.cursor).is_err());
    assert_eq!(writer.status().unwrap().revision, 1);
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(seen.try_recv(), Err(mpsc::TryRecvError::Empty));
    let new = decision(&writer);
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    writer.decide(&new, "harness_start", json!({ "taskId": "unique" })).unwrap();
    assert_eq!(seen.recv_timeout(Duration::from_secs(5)).unwrap(), Some(1));
    let proof = reader.advance(&sub, &witness.proof, 1).unwrap();
    reader.detach();
    assert!(wait_until(Duration::from_secs(5), || !lines(&lab.profile.join("cards.log")).is_empty()));
    assert_eq!(writer.status().unwrap().cursor, STEPS + 1);
    let back = reconnect(&lab, &other, Role::Reader);
    let (events, seen) = mpsc::channel();
    let (result, delivery) = back.replay(&proof, Box::new(move |seq, _| { let _ = events.send(seq); })).unwrap();
    assert_eq!(result, Resumed::Replayed { events: STEPS, cursor: STEPS + 1 });
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), (2..=STEPS + 1).map(Some).collect::<Vec<_>>());
    assert!(back.applied(&delivery.unwrap(), STEPS + 1).unwrap().decision.is_none());
    assert_eq!(lines(&lab.profile.join("starts.log")), ["unique"]);
    let status = writer.status().unwrap();
    assert_eq!(status.commands_in_progress, 0);
    assert!(status.uncertain.is_empty());
}

#[test]
fn v2_duplicate_notifies_only_the_revoked_subscription() {
    revoked_subscription(true);
}

#[test]
fn v2_foreign_proof_notifies_only_the_revoked_subscription() {
    revoked_subscription(false);
}

#[test]
fn v2_reply_rejected_by_the_reader_survives_reattachment() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let id = Identity::new().unwrap();
    let small = Limits { reply_bytes: 1024, ..limits() };
    let writer = Attachment::attach_as(&lab.dir, &lab.profile, Role::Writer, small, &id).unwrap();
    let (_, applied) = project(&writer);
    // L'identifiant renvoyé par le Kernel dépasse la borne de ce seul lecteur.
    let task = "t".repeat(2048);
    assert!(writer.decide(&applied.decision.unwrap(), "harness_start", json!({ "taskId": task })).is_err());
    assert!(!writer.is_alive());
    let observer = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    assert!(wait_until(Duration::from_secs(5), || observer.status().unwrap().clients == 1));
    let saved = read_record(&lab.dir).unwrap().unwrap();
    assert!(saved.inflight.is_empty());
    assert_eq!(saved.uncertain.len(), 1);
    assert_eq!(saved.uncertain[0].cause, Cause::ClientLeft);
    assert_eq!(saved.uncertain[0].task_id.as_ref(), Some(&task));
    let back = reconnect(&lab, &id, Role::Writer);
    assert_eq!(back.welcome().uncertain, 1);
    assert!(wait_until(Duration::from_secs(5), || !lines(&lab.profile.join("cards.log")).is_empty()));
    assert_eq!(back.status().unwrap().cursor, STEPS + 1);
    let (sent, received) = mpsc::channel();
    let (result, delivery) = back.replay(&applied.proof, Box::new(move |seq, _| { let _ = sent.send(seq); })).unwrap();
    assert_eq!(result, Resumed::Replayed { events: STEPS + 1, cursor: STEPS + 1 });
    assert_eq!(received.try_iter().collect::<Vec<_>>(), (1..=STEPS + 1).map(Some).collect::<Vec<_>>());
    assert!(back.applied(&delivery.unwrap(), STEPS + 1).unwrap().decision.is_some());
    assert_eq!(back.status().unwrap().uncertain, saved.uncertain);
    assert_eq!(lines(&lab.profile.join("starts.log")), [task]);
}

#[test]
fn v2_foreign_advance_revokes_only_the_matching_epoch() {
    let lab = lab();
    persistent(&lab);
    let (_, _running) = start(&lab, limits());
    let writer = Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap();
    let reader = Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap();
    let watch = || {
        let (sent, received) = mpsc::channel();
        let (_, delivery) = writer.snapshot(Box::new(move |_, event| { let _ = sent.send(event); })).unwrap();
        (writer.applied(&delivery, delivery.cursor).unwrap(), received)
    };
    let (old, notices) = watch();
    let (foreign, _) = project(&reader);
    assert!(reader.advance(&foreign, &old.proof, 1).is_err());
    assert_eq!(writer.status().unwrap().revision, 1);
    assert_eq!(notices.try_recv().unwrap()["type"], "serviceRevoked");
    assert!(writer.decide(&old.decision.unwrap(), "harness_start", Value::Null).is_err());
    let (fresh, notices) = watch();
    resync(&reader, &old.proof);
    assert_eq!(writer.status().unwrap().revision, 1);
    assert_eq!(notices.try_recv(), Err(mpsc::TryRecvError::Empty));
    writer.decide(&fresh.decision.unwrap(), "harness_start", Value::Null).unwrap();
    assert_eq!(lines(&lab.profile.join("starts.log")), ["t7"]);
}

mod rules;
mod transport;
