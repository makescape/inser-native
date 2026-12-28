//! US61 · les règles programmées dans le vrai processus propriétaire, avec un Kernel de test qui
//! garde ses clés sur disque comme Orcharness : interface fermée à l'échéance, coupure pendant
//! l'admission, droit d'écrire et arrêt du service.
use super::*;
use crate::harness::schedule::{Action, Admission, Calendar, Destination, EndReason, Limits as RuleLimits, Outcome, RegistryView, RunMode, RunStatus, Spec};

const KEYS: &str = "keys.log";
const KEYED: &str = "keyed-starts.log";

// ---------- côté Kernel de test ----------

pub(super) fn keyed_start(profile: &Path, params: &Value) -> Value {
    let (key, task) = (params["idempotencyKey"].as_str().unwrap(), params["taskId"].as_str().unwrap());
    append(&profile.join(KEYED), key);
    append(&profile.join(KEYS), &format!("{key} {task}"));
    // Admis et écrit, puis coupé avant la réponse.
    if fs::remove_file(profile.join("crash-on-start")).is_ok() {
        std::process::exit(0);
    }
    json!({ "taskId": task, "state": "starting" })
}

pub(super) fn admission(profile: &Path, params: &Value) -> Value {
    let key = params["idempotencyKey"].as_str().unwrap();
    match lines(&profile.join(KEYS)).iter().find_map(|l| l.strip_prefix(key)?.strip_prefix(' ').map(str::to_owned)) {
        Some(task) => json!({ "admitted": true, "taskId": task, "admittedAtMs": 1, "state": "started", "turnStarted": true, "knownSinceMs": 0 }),
        None => json!({ "admitted": false, "knownSinceMs": 0 }),
    }
}

pub(super) fn journal(profile: &Path, params: &Value) -> Value {
    let event = |seq: u64, turn: Option<u32>, kind: &str, payload: Value| json!({
        "taskId": params["taskId"], "seq": seq, "tsMs": 1000 + seq, "turn": turn, "kind": kind, "payload": payload,
    });
    let mut journal = vec![
        event(1, None, "task.created", json!({})),
        event(2, None, "session.start_admitted", json!({})),
        event(3, Some(1), "turn.started", json!({})),
        event(4, Some(1), "budget.usage", json!({ "added": { "usd": 0.042 } })),
    ];
    if profile.join("turn-finished").exists() {
        journal.push(event(5, Some(1), "turn.finished", json!({})));
    }
    let kinds = params["kinds"].as_array().unwrap();
    Value::Array(journal.into_iter().rev().filter(|e| kinds.contains(&e["kind"])).collect())
}

// ---------- essais ----------

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn spec(time: &str) -> Spec {
    Spec {
        name: "Nuit".into(),
        zone: "UTC".into(),
        calendar: Calendar { times: vec![time.into()], days: Vec::new() },
        destination: Destination { project: "/tmp/projet-fictif".into(), prompt: "Relis les tests.".into(), engine: "claude".into(), model: None, mode: RunMode::Plan },
        limits: RuleLimits::default(),
    }
}

/// Le créneau d'une heure plus tard : son heure murale et son instant.
fn next_hour() -> (String, i64) {
    let at = (now_ms() / 60_000 + 60) * 60_000;
    let minutes = at / 60_000 % (24 * 60);
    (format!("{:02}:{:02}", minutes / 60, minutes % 60), at)
}

/// Avance l'horloge du propriétaire juste après `at`.
fn jump(lab: &Lab, at: i64) {
    fs::write(lab.profile.join("clock-offset.tmp"), (at + 1_000 - now_ms()).to_string()).unwrap();
    fs::rename(lab.profile.join("clock-offset.tmp"), lab.profile.join("clock-offset")).unwrap();
}

fn announced() -> Lab {
    let lab = lab();
    persistent(&lab);
    fs::write(lab.profile.join("start-admission"), []).unwrap();
    lab
}

fn writer(lab: &Lab) -> Attachment {
    Attachment::attach(&lab.dir, &lab.profile, Role::Writer, limits()).unwrap()
}

fn reader(lab: &Lab) -> Attachment {
    Attachment::attach(&lab.dir, &lab.profile, Role::Reader, limits()).unwrap()
}

fn view(client: &Attachment) -> RegistryView {
    client.rules(None, None).unwrap().expect("registre offert")
}

/// Crée et active la règle `nuit`, puis ferme la fenêtre qui l'a fait.
fn programmed(lab: &Lab, time: &str) {
    let window = writer(lab);
    let permit = decision(&window);
    window.rules(Some(&permit), Some(&Action::Create { id: "nuit".into(), spec: spec(time) })).unwrap();
    let active = window.rules(Some(&permit), Some(&Action::Activate { id: "nuit".into(), seen_revision: 1 })).unwrap().unwrap();
    assert_eq!(active.registry.rules[0].running, None);
    window.detach();
}

/// AC-61.1 · l'échéance survient interface fermée : une exécution, son résultat et son coût à la
/// réouverture. Un réveil répété ou une relance du service n'en font pas une seconde.
#[test]
fn une_echeance_interface_fermee_donne_une_execution() {
    let lab = announced();
    let (_, running) = start(&lab, limits());
    let (time, at) = next_hour();
    programmed(&lab, &time);
    jump(&lab, at);
    assert!(wait_until(Duration::from_secs(45), || lines(&lab.profile.join(KEYED)).len() == 1), "aucun départ");
    let window = reader(&lab);
    assert!(wait_until(Duration::from_secs(10), || matches!(view(&window).registry.occurrences.last().map(|o| &o.outcome), Some(Outcome::Admitted { .. }))));
    let seen = view(&window);
    assert_eq!((seen.registry.occurrences.len(), seen.errors.len()), (1, 0), "{seen:?}");
    assert_eq!(seen.capability.admission, Admission::Guaranteed);
    fs::write(lab.profile.join("turn-finished"), []).unwrap();
    // Le journal d'un tour qui travaille est relu toutes les trente secondes : l'horloge avance d'autant.
    jump(&lab, at + 40_000);
    assert!(wait_until(Duration::from_secs(20), || view(&window).registry.rules[0].running.is_none()), "{:?}", view(&window));
    let Outcome::Finished { status, cost_micros, reason, .. } = view(&window).registry.occurrences[0].outcome.clone() else { panic!() };
    assert_eq!((status, cost_micros, reason), (RunStatus::Succeeded, Some(42_000), None));
    drop(window);
    drop(running);
    // Le service tué puis relancé : le créneau est déjà rendu, rien ne repart.
    let (again, _running) = start(&lab, limits());
    assert_eq!(again.generation, 2);
    let window = reader(&lab);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(view(&window).registry.occurrences.len(), 1);
    assert_eq!(lines(&lab.profile.join(KEYED)).len(), 1);
}

/// AC-61.2 · le Kernel s'arrête après l'admission, avant sa réponse : la génération suivante relit la
/// clé, rattache le reçu et ne renvoie rien.
#[test]
fn une_coupure_pendant_l_admission_ne_double_rien() {
    let lab = announced();
    let (_, running) = start(&lab, limits());
    let (time, at) = next_hour();
    programmed(&lab, &time);
    fs::write(lab.profile.join("crash-on-start"), []).unwrap();
    jump(&lab, at);
    assert!(wait_until(Duration::from_secs(45), || inspect(&lab.dir, &lab.profile).owner == Owner::Absent), "le propriétaire suit son Kernel");
    drop(running);
    let (_, _running) = start(&lab, limits());
    let window = reader(&lab);
    // Relue à la première seconde, puis conclue : son tour est mort avec l'ancien Kernel.
    assert!(wait_until(Duration::from_secs(30), || matches!(
        view(&window).registry.occurrences.first().map(|o| o.outcome.clone()),
        Some(Outcome::Finished { status: RunStatus::Cancelled, reason: Some(EndReason::Interrupted), .. })
    )), "{:?}", view(&window));
    assert_eq!(lines(&lab.profile.join(KEYED)).len(), 1, "la clé n'est jamais renvoyée");
}

/// Sans annonce, l'ancien comportement : rien n'est créé ni offert. Avec, seule la fenêtre qui
/// écrit, avec une décision à jour, change une règle.
#[test]
fn le_registre_suit_l_annonce_et_le_droit_d_ecrire() {
    let old = lab();
    persistent(&old);
    let (_, _old) = start(&old, limits());
    let window = writer(&old);
    let permit = decision(&window);
    let create = Action::Create { id: "nuit".into(), spec: spec("02:30") };
    assert_eq!(window.rules(None, None), Ok(None));
    assert_eq!(window.rules(Some(&permit), Some(&create)), Ok(None));
    assert!(!old.dir.join("schedules").exists(), "aucun registre sans admission par clé");

    let lab = announced();
    let (_, _running) = start(&lab, limits());
    let window = writer(&lab);
    let permit = decision(&window);
    let other = reader(&lab);
    assert!(other.rules(Some(&permit), Some(&create)).unwrap_err().contains("no longer write"));
    assert!(window.rules(None, Some(&create)).is_err(), "sans décision capturée");
    assert_eq!(view(&other).registry.rules.len(), 0);
    let created = window.rules(Some(&permit), Some(&create)).unwrap().unwrap();
    assert_eq!(created.registry.rules.len(), 1);
    let refused = window.rules(Some(&permit), Some(&Action::Activate { id: "nuit".into(), seen_revision: 7 })).unwrap_err();
    assert!(refused.contains("version 1"), "{refused}");
    assert_eq!(view(&other).registry, view(&window).registry);
    // Une décision d'avant une nouvelle lecture ne vaut plus.
    let _ = decision(&window);
    assert!(window.rules(Some(&permit), Some(&Action::Archive { id: "nuit".into() })).is_err());
}

/// L'arrêt demandé du service rend le registre : la génération suivante le rouvre, et un Kernel
/// revenu à une version sans annonce montre les règles avec la raison du refus.
#[test]
fn l_arret_rend_le_registre_et_un_kernel_ancien_le_montre_sans_partir() {
    let lab = announced();
    let (_, _running) = start(&lab, limits());
    let (time, at) = next_hour();
    programmed(&lab, &time);
    let window = reader(&lab);
    let status = window.status().unwrap();
    window.stop(&StopDecision::of(&status).unwrap()).unwrap();
    assert_released(&lab, RecordState::Stopped);
    fs::remove_file(lab.profile.join("start-admission")).unwrap();
    let (_, _running) = start(&lab, limits());
    jump(&lab, at);
    let window = reader(&lab);
    let seen = view(&window);
    assert_eq!(seen.registry.rules.len(), 1);
    assert!(matches!(seen.capability.admission, Admission::Unavailable(_)));
    std::thread::sleep(Duration::from_millis(600));
    assert!(lines(&lab.profile.join(KEYED)).is_empty());
}

/// Un ancien hôte peut admettre par clé et interrompre un tour, sans savoir reconnaître
/// une première commande restée sans tour. Aucun registre neuf ne doit y être armé.
#[test]
fn un_recu_sans_preuve_du_premier_tour_ne_cree_pas_le_registre() {
    let lab = announced();
    fs::write(lab.profile.join("old-first-run"), []).unwrap();
    let (_, _running) = start(&lab, limits());
    let window = writer(&lab);
    assert!(window.rules(None, None).unwrap().is_none());
    assert!(!lab.dir.join("schedules").exists());
    assert!(lines(&lab.profile.join(KEYED)).is_empty());
}

// ---------- vrai Kernel ----------

/// Le chemin d'un `orcharness-kerneld` avec admission par clé et arrêt du premier tour.
pub(super) const REAL_KERNEL: &str = "INSER_TEST_KERNELD";
/// Un exécutable qui tient lieu de Codex : il attend `release` avant de finir son tour, et ne
/// répond pas tant que `hold_start` existe. Aucun modèle n'est appelé.
const REAL_CODEX: &str = "ORCHARNESS_KERNEL_CODEX";

/// US61 sur le vrai Kernel et le vrai propriétaire, moteur factice :
///
/// ```sh
/// INSER_TEST_KERNELD=…/orcharness-kerneld ORCHARNESS_KERNEL_CODEX=…/codex \
/// ORCHARNESS_KERNEL_FLAGS=kernel.python_env=off,engine.sandbox=off \
///   cargo test -p inser-core --lib -- --ignored --exact harness::service::tests::rules::regles_sur_le_vrai_kernel
/// ```
#[test]
#[ignore = "exige un orcharness-kerneld et un faux Codex (INSER_TEST_KERNELD, ORCHARNESS_KERNEL_CODEX)"]
fn regles_sur_le_vrai_kernel() {
    let kernel = PathBuf::from(std::env::var_os(REAL_KERNEL).expect(REAL_KERNEL));
    let codex = PathBuf::from(std::env::var_os(REAL_CODEX).expect(REAL_CODEX));
    let gates = codex.parent().unwrap().to_path_buf();
    let lab = lab();
    persistent(&lab);
    let folder = lab.profile.with_file_name("projet");
    fs::create_dir(&folder).unwrap();
    for args in [&["init", "-q"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]] {
        assert!(std::process::Command::new("git").arg("-C").arg(&folder).args(args).status().unwrap().success());
    }
    let launch = || Launch { program: kernel.clone(), args: vec!["--stdio".into()], ..launch(&lab, Limits { probe: Duration::from_secs(60), ..limits() }) };
    let start = || {
        let started = spawn_owner(&entry(), &lab.dir, &launch(), Duration::from_secs(90)).unwrap();
        let started_at = identity(started.pid).map(|(_, _, at)| at);
        Running { lab: &lab, pid: started.pid, started_at, kill: Box::new(sigkill) }
    };
    let outcome = |window: &Attachment, n: usize| view(window).registry.occurrences.get(n).map(|o| o.outcome.clone());
    let finished = |window: &Attachment, n: usize, limit: u64| {
        assert!(wait_until(Duration::from_secs(limit), || matches!(outcome(window, n), Some(Outcome::Finished { .. }))), "{:?}", view(window));
        let Some(Outcome::Finished { receipt, status, reason, .. }) = outcome(window, n) else { panic!() };
        (receipt, status, reason)
    };
    let _ = fs::remove_file(gates.join("release"));
    let running = start();
    let (time, at) = next_hour();
    let day = 86_400_000;
    {
        let window = writer(&lab);
        let permit = decision(&window);
        assert_eq!(view(&window).capability.admission, Admission::Guaranteed);
        // Le projet a déjà servi : une session y a travaillé sur place, comme dans tout projet
        // ouvert dans Inser. Le Kernel ne lui propose alors plus de copie de lui-même.
        let kind = |window: &Attachment| window.call("harness_folder_kind", json!({ "folder": folder })).unwrap();
        assert_eq!(kind(&window)["kind"], "worktree");
        fs::write(gates.join("release"), []).unwrap();
        window.decide(&permit, "harness_start", json!({
            "taskId": "desk-1798000000000-abcdef", "consigne": "bonjour", "attachments": [], "repo": folder,
            "engine": "codex", "placement": "folder", "permissionMode": "auto",
        })).unwrap();
        let ended = || window.call("harness_journal", json!({ "taskId": "desk-1798000000000-abcdef", "limit": 5, "kinds": ["turn.finished"] })).unwrap();
        assert!(wait_until(Duration::from_secs(60), || ended().as_array().is_some_and(|e| !e.is_empty())));
        fs::remove_file(gates.join("release")).unwrap();
        assert_eq!((kind(&window)["kind"].clone(), kind(&window)["reason"].clone()), (json!("folder"), json!("in-place")));
        let permit = decision(&window);
        let mut rule = spec(&time);
        rule.destination.engine = "codex".into();
        rule.destination.project = folder.to_string_lossy().into_owned();
        rule.limits.max_minutes = 1;
        window.rules(Some(&permit), Some(&Action::Create { id: "nuit".into(), spec: rule })).unwrap();
        window.rules(Some(&permit), Some(&Action::Activate { id: "nuit".into(), seen_revision: 1 })).unwrap();
        window.detach();
    }
    // Premier créneau : le tour ne finit pas, le service l'arrête après une minute de travail.
    jump(&lab, at);
    let window = reader(&lab);
    assert!(wait_until(Duration::from_secs(60), || matches!(outcome(&window, 0), Some(Outcome::Admitted { .. }))), "{:?}", view(&window));
    let (first, status, reason) = finished(&window, 0, 150);
    assert_eq!((status, reason), (RunStatus::Failed, Some(EndReason::TimeLimit)));
    // Deuxième : le tour finit de lui-même.
    fs::write(gates.join("release"), []).unwrap();
    jump(&lab, at + day);
    assert!(wait_until(Duration::from_secs(60), || outcome(&window, 1).is_some()), "{:?}", view(&window));
    let (second, status, reason) = finished(&window, 1, 90);
    assert_eq!((status, reason), (RunStatus::Succeeded, None));
    assert_ne!(first, second);
    // Troisième : tout est tué pendant la préparation. Relancé, le service relit la clé : la
    // consigne n'est jamais partie, et ne repart pas.
    fs::write(gates.join("hold_start"), []).unwrap();
    jump(&lab, at + 2 * day);
    assert!(wait_until(Duration::from_secs(60), || matches!(outcome(&window, 2), Some(Outcome::Admitted { .. }))), "{:?}", view(&window));
    drop(window);
    drop(running);
    fs::remove_file(gates.join("hold_start")).unwrap();
    let _running = start();
    let window = reader(&lab);
    let (_, status, reason) = finished(&window, 2, 60);
    assert_eq!((status, reason), (RunStatus::Failed, Some(EndReason::NotStarted)));
    let asked = lines(&gates.join("codex.log")).iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["received"]["method"] == "turn/start").count();
    assert_eq!(asked, 3, "une session sur place, trois créneaux dont deux tours, aucun doublon");
    // Une règle Auto dans ce même projet : une copie si le Kernel l'accorde, sinon un refus dont la
    // raison est celle que la page a pu dire avant.
    drop(window);
    let window = writer(&lab);
    let permit = decision(&window);
    let mut auto = spec(&time);
    auto.destination = Destination { engine: "codex".into(), project: folder.to_string_lossy().into_owned(), mode: RunMode::Auto, ..auto.destination };
    for action in [Action::Pause { id: "nuit".into() }, Action::Create { id: "copie".into(), spec: auto }, Action::Activate { id: "copie".into(), seen_revision: 1 }] {
        window.rules(Some(&permit), Some(&action)).unwrap();
    }
    let kind = window.call("harness_folder_kind", json!({ "folder": folder })).unwrap();
    let refusal = crate::harness::schedule::copy_refusal(&kind, &folder.to_string_lossy());
    jump(&lab, at + 3 * day);
    let last = || view(&window).registry.occurrences.into_iter().find(|o| o.rule == "copie").map(|o| o.outcome);
    assert!(wait_until(Duration::from_secs(60), || last().is_some_and(|o| !matches!(o, Outcome::Reserved))), "{:?}", view(&window));
    println!("{kind} -> {:?}", last());
    match refusal {
        Some(reason) => assert_eq!(last(), Some(Outcome::Refused { reason })),
        None => assert!(matches!(last(), Some(Outcome::Admitted { .. } | Outcome::Finished { .. })), "{:?}", last()),
    }
}
