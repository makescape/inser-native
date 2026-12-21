//! US20 · T101 et T103 : deux racines, une définition modifiée, un arrêt lent et un échec entre
//! préparation et lancement. L'enfant est ce binaire de test lui-même (`child::run_as_child`),
//! piloté par un fichier `inser-child.json` posé dans son dossier : ni shell, ni script, ni réseau.

use super::*;
use crate::i18n::{Language, with_language};
use std::sync::Mutex as StdMutex;
use std::time::Instant;
use serde_json::json;

/// Le test qui sert d'enfant déterministe, appelé par son chemin exact.
const CHILD_TEST: &str = "backend::local_process::project_actions::tests::child::run_as_child";

pub(super) mod child {
    use serde_json::Value;

    /// Sans `inser-child.json` dans le dossier courant (lancement normal des tests), ne fait rien.
    /// Sinon : note l'exécution dans `runs.log`, écrit dossier et noms des variables, puis suit
    /// le scénario (sortie volumineuse, attente, signal ignoré, code de fin).
    #[test]
    fn run_as_child() {
        let Ok(text) = std::fs::read_to_string("inser-child.json") else { return };
        let plan: Value = serde_json::from_str(&text).expect("scénario de l'enfant");
        use std::io::Write;
        let cwd = std::env::current_dir().expect("dossier courant");
        let mut log = std::fs::OpenOptions::new().create(true).append(true).open("runs.log").expect("runs.log");
        writeln!(log, "{}", std::process::id()).expect("runs.log");
        drop(log);
        let mut names: Vec<String> = std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        names.sort();
        println!("cwd={}", cwd.display());
        println!("env={}", names.join(","));
        if let Some(n) = plan["spam"].as_u64() {
            let line = "x".repeat(99);
            for _ in 0..n / 100 {
                println!("{line}");
            }
        }
        if let Some(out) = plan["out"].as_str() {
            println!("{out}");
        }
        if let Some(err) = plan["err"].as_str() {
            eprintln!("{err}");
        }
        #[cfg(target_os = "macos")]
        if plan["ignoreTerm"].as_bool() == Some(true) {
            // Arrêt lent : le signal poli est ignoré, seul l'arrêt forcé termine.
            unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        }
        println!("ready");
        let _ = std::io::stdout().flush();
        if let Some(ms) = plan["sleepMs"].as_u64() {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        std::process::exit(plan["code"].as_i64().unwrap_or(0) as i32);
    }
}

// --- Aides ------------------------------------------------------------------------------------

/// Une copie de projet jetable : l'enfant de test lié sous `bin/` et une définition.
struct Checkout {
    dir: tempfile::TempDir,
}

impl Checkout {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = std::env::current_exe().unwrap();
        let target = bin.join(format!("inser-child{}", std::env::consts::EXE_SUFFIX));
        if std::fs::hard_link(&exe, &target).is_err() {
            std::fs::copy(&exe, &target).unwrap();
        }
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        canonical_root(self.dir.path()).unwrap()
    }

    fn write_defs(&self, json: &Value) {
        let dir = self.dir.path().join(".inser");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("actions.json"), serde_json::to_vec_pretty(json).unwrap()).unwrap();
    }

    fn plan(&self, sub: &str, plan: Value) {
        let dir = self.dir.path().join(sub);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("inser-child.json"), plan.to_string()).unwrap();
    }

    fn runs(&self, sub: &str) -> usize {
        std::fs::read_to_string(self.dir.path().join(sub).join("runs.log")).map(|t| t.lines().count()).unwrap_or(0)
    }
}

fn child_args() -> Value {
    json!(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1", "-q"])
}

/// Le programme relatif se lit depuis la racine de la copie, quel que soit `cwd`.
fn action(id: &str, kind: &str, cwd: &str, deps: &[&str], trigger: &str) -> Value {
    json!({
        "id": id, "label": format!("Action {id}"), "kind": kind, "program": "bin/inser-child",
        "args": child_args(), "cwd": cwd, "timeoutSecs": 30, "dependsOn": deps, "trigger": trigger,
    })
}

fn defs(actions: Vec<Value>) -> Value {
    json!({ "version": 1, "actions": actions })
}

fn parse(json: Value) -> std::result::Result<Definitions, DefinitionError> {
    parse_definitions(json.to_string().as_bytes())
}

/// Borne du démarrage d'un enfant (ce binaire de test, lié sous un chemin neuf). Il répond en
/// moins d'une seconde au repos ; sous forte charge, un départ a dépassé 30 s (I83).
const READY_WAIT: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Sink {
    started: StdMutex<Option<(Option<u32>, Option<i64>)>>,
    live: StdMutex<Vec<u8>>,
    finished: StdMutex<Vec<ActionOutcome>>,
}

impl ActionSink for Sink {
    fn started(&self, pid: Option<u32>, marker: Option<i64>) {
        *self.started.lock().unwrap() = Some((pid, marker));
    }
    fn output(&self, _stream: Stream, data: &[u8]) {
        self.live.lock().unwrap().extend_from_slice(data);
    }
    fn finished(&self, outcome: ActionOutcome) {
        self.finished.lock().unwrap().push(outcome);
    }
}

impl Sink {
    fn live(&self) -> String {
        String::from_utf8_lossy(&self.live.lock().unwrap()).into_owned()
    }
    /// Attend `needle` dans la sortie, au plus [`READY_WAIT`]. Un enfant déjà fini ne l'écrira
    /// plus : réponse immédiate, sans attendre la borne.
    async fn wait_live(&self, needle: &str) -> bool {
        let start = Instant::now();
        while start.elapsed() < READY_WAIT {
            if self.live().contains(needle) {
                return true;
            }
            if !self.finished.lock().unwrap().is_empty() {
                return self.live().contains(needle);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// Ce que la vue verrait, pour expliquer un départ manqué.
    fn report(&self) -> String {
        format!("démarré {:?}, fin {:?}, sortie {:?}", self.started.lock().unwrap(), self.finished.lock().unwrap().first(), self.live())
    }
    async fn outcome(&self) -> ActionOutcome {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if let Some(o) = self.finished.lock().unwrap().first().cloned() {
                return o;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("aucune fin reçue ; sortie : {}", self.live());
    }
}

/// Tentatives au plus quand l'enfant est tué par SIGKILL avant d'avoir rien fait.
///
/// I50-A04 · cause de l'instabilité : sous forte charge, macOS tue parfois (SIGKILL) un enfant
/// au démarrage, avant toute sortie, sans que ni Inser ni ce test ne l'aient signalé. Reproduit
/// hors de la suite (16 boucles « lien physique neuf du binaire, lancement, suppression ») : 9
/// puis 4 SIGKILL sur 4 000 lancements, 0 sur 4 000 avec des liens fixes. Dans la suite, six
/// tests de ce module ont vu leur enfant mourir au démarrage (statut relevé : signal 9, sortie
/// vide). US50 · la garde, née dans `project_actions_child_reaped_elsewhere_ends_signaled_with_a_diagnostic`,
/// est commune à chaque test qui attend la fin d'un vrai enfant : [`retry_killed_at_start`].
const KILLED_AT_START_ATTEMPTS: usize = 5;

/// Ce qu'a donné une tentative d'un test qui lance un vrai enfant.
enum Attempt {
    /// Toutes les vérifications ont été faites et tenues.
    Done,
    /// L'enfant est mort au démarrage d'un SIGKILL que personne n'a envoyé ; ce qui l'établit.
    KilledAtStart(String),
}

/// Un enfant tué par le système au démarrage, et rien d'autre : fin `Signaled` (Inser n'a rien
/// demandé), SIGKILL, aucun octet écrit, aucune exécution notée par l'enfant. Un arrêt d'Inser
/// (`Stopped`, `TimedOut`), un autre signal ou un enfant qui a commencé son travail n'en sont pas.
fn killed_at_start(outcome: &ActionOutcome, runs: usize) -> bool {
    #[cfg(unix)]
    {
        outcome.ending == Ending::Signaled && outcome.signal == Some(libc::SIGKILL) && outcome.total_bytes == 0 && runs == 0
    }
    #[cfg(not(unix))]
    {
        let _ = (outcome, runs);
        false
    }
}

/// Joue `attempt` jusqu'à une tentative menée à son terme, au plus [`KILLED_AT_START_ATTEMPTS`]
/// fois. Seule une tentative qui prouve une mort au démarrage est écartée ; tout autre écart échoue
/// dans la tentative même, avec son diagnostic. Chaque tentative écartée s'écrit sur la vraie sortie
/// d'erreur, hors de la capture du banc, en une seule écriture : le décompte reste visible même quand
/// le test passe, et une ligne `US50 tentative écartée` ne se mêle à aucune autre.
async fn retry_killed_at_start<F, Fut>(test: &str, attempt: F)
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = Attempt>,
{
    retry_killed_at_start_reporting(test, attempt, |line| {
        use std::io::Write as _;
        let _ = std::io::stderr().lock().write_all(format!("{line}\n").as_bytes());
    })
    .await;
}

/// [`retry_killed_at_start`], chaque tentative écartée rendue à `report` (une ligne, sans fin de
/// ligne). Les tests de l'aide la gardent pour eux : leurs essais ne comptent pas dans SC-050.
async fn retry_killed_at_start_reporting<F, Fut>(test: &str, mut attempt: F, mut report: impl FnMut(String))
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = Attempt>,
{
    for n in 1..=KILLED_AT_START_ATTEMPTS {
        match attempt(n).await {
            Attempt::Done => return,
            Attempt::KilledAtStart(why) => {
                let why = why.replace(['\n', '\r'], " ");
                report(format!("US50 tentative écartée {n}/{KILLED_AT_START_ATTEMPTS} · {test} · enfant tué (SIGKILL) au démarrage, avant toute sortie · {why}"));
            }
        }
    }
    panic!("{test} : enfant tué (SIGKILL) au démarrage à chacune des {KILLED_AT_START_ATTEMPTS} tentatives");
}

fn outcome_of(ending: Ending, signal: Option<i32>, total_bytes: u64) -> ActionOutcome {
    ActionOutcome { ending, code: None, signal, wait_error: None, duration_ms: 1, output: String::new(), truncated: false, total_bytes }
}

/// US50 · seule la mort au démarrage est écartée : un arrêt d'Inser, un autre signal, un enfant qui
/// a écrit ou noté son exécution restent des écarts.
#[cfg(unix)]
#[test]
fn project_actions_killed_at_start_is_only_a_silent_sigkill() {
    assert!(killed_at_start(&outcome_of(Ending::Signaled, Some(libc::SIGKILL), 0), 0));
    assert!(!killed_at_start(&outcome_of(Ending::Stopped, Some(libc::SIGKILL), 0), 0), "arrêt forcé par Inser");
    assert!(!killed_at_start(&outcome_of(Ending::TimedOut, Some(libc::SIGKILL), 0), 0), "délai dépassé");
    assert!(!killed_at_start(&outcome_of(Ending::Signaled, Some(libc::SIGTERM), 0), 0), "autre signal");
    assert!(!killed_at_start(&outcome_of(Ending::Signaled, None, 0), 0), "attente en échec");
    assert!(!killed_at_start(&outcome_of(Ending::Signaled, Some(libc::SIGKILL), 1), 0), "sortie écrite");
    assert!(!killed_at_start(&outcome_of(Ending::Signaled, Some(libc::SIGKILL), 0), 1), "exécution notée");
}

/// US50 · une tentative écartée est rejouée et nommée sur une seule ligne ; la première menée à son
/// terme clôt le test. Les lignes de l'essai restent dans le test : la vraie sortie d'erreur ne
/// porte que les tentatives réellement écartées.
#[tokio::test]
async fn project_actions_retry_replays_only_killed_attempts() {
    let mut seen = Vec::new();
    let mut lines = Vec::new();
    retry_killed_at_start_reporting(
        "essai",
        |n| {
            seen.push(n);
            async move { if n < 3 { Attempt::KilledAtStart(format!("essai {n}\nsuite")) } else { Attempt::Done } }
        },
        |line| lines.push(line),
    )
    .await;
    assert_eq!(seen, [1, 2, 3]);
    assert_eq!(lines, [
        "US50 tentative écartée 1/5 · essai · enfant tué (SIGKILL) au démarrage, avant toute sortie · essai 1 suite",
        "US50 tentative écartée 2/5 · essai · enfant tué (SIGKILL) au démarrage, avant toute sortie · essai 2 suite",
    ]);
}

/// US50 · tout autre écart échoue dès la première tentative, avec son diagnostic, sans relance.
#[tokio::test]
#[should_panic(expected = "écart voulu à la tentative 1")]
async fn project_actions_retry_never_hides_another_failure() {
    retry_killed_at_start_reporting("essai", |n| async move { panic!("écart voulu à la tentative {n}") }, |line| panic!("rien d'écarté : {line}")).await;
}

/// US50 · des morts au démarrage à chaque tentative : échec borné, nommé.
#[tokio::test]
#[should_panic(expected = "à chacune des 5 tentatives")]
async fn project_actions_retry_is_bounded() {
    let mut lines = 0;
    retry_killed_at_start_reporting("essai", |n| async move { Attempt::KilledAtStart(format!("essai {n}")) }, |_| lines += 1).await;
    unreachable!("{lines} tentatives écartées sans échec");
}

fn launch(copy: &Checkout, id: &str) -> VerifiedLaunch {
    let defs = read_definitions(&copy.root()).unwrap().unwrap();
    let fingerprint = defs.get(id).unwrap().fingerprint();
    verify_launch(&copy.root(), id, &fingerprint).unwrap_or_else(|e| {
        // Ce que le disque montre, pour expliquer un refus inattendu.
        let program = copy.dir.path().join("bin/inser-child");
        panic!("{e:?} ; bin/inser-child : {:?} ; résolu : {:?}", std::fs::symlink_metadata(&program).map(|m| (m.is_file(), m.len())), std::fs::canonicalize(&program))
    })
}

// --- Définitions ------------------------------------------------------------------------------

#[test]
fn project_actions_parse_version_1_with_defaults() {
    let d = parse(json!({"version": 1, "actions": [
        {"id": "setup", "kind": "setup", "program": "cargo", "args": ["fetch"], "trigger": "create"},
        {"id": "test", "label": "Tests", "kind": "test", "program": "cargo", "args": ["test"], "dependsOn": ["setup"], "timeoutSecs": 900},
    ]}))
    .unwrap();
    assert_eq!(d.actions.len(), 2);
    let setup = d.get("setup").unwrap();
    assert_eq!((setup.label.as_str(), setup.cwd.as_str(), setup.timeout_secs), ("setup", ".", DEFAULT_TIMEOUT_SECS));
    assert_eq!((setup.kind, setup.trigger), (ActionKind::Setup, Trigger::Create));
    assert_eq!(setup.command_line(), ["cargo", "fetch"]);
    let test = d.get("test").unwrap();
    assert_eq!((test.trigger, test.depends_on.clone(), test.timeout_secs), (Trigger::Manual, vec!["setup".to_string()], 900));
    // Les quatre rôles sont reconnus.
    for kind in ["setup", "run", "test", "cleanup"] {
        assert!(parse(defs(vec![json!({"id": "a", "kind": kind, "program": "x"})])).is_ok(), "{kind}");
    }
}

#[test]
fn project_actions_refuse_unknown_critical_keys_but_ignore_annotations() {
    // Une annotation `x-…` ne change ni l'exécution ni l'empreinte.
    let plain = parse(defs(vec![json!({"id": "a", "kind": "run", "program": "x"})])).unwrap();
    let noted = parse(json!({"version": 1, "x-team": "web", "actions": [{"id": "a", "kind": "run", "program": "x", "x-note": "doc"}]})).unwrap();
    assert_eq!(plain.get("a").unwrap().fingerprint(), noted.get("a").unwrap().fingerprint());
    // Toute autre clé inconnue, en particulier une approbation venue du dépôt, est refusée.
    for bad in [
        json!({"version": 1, "approved": true, "actions": []}),
        json!({"version": 1, "actions": [{"id": "a", "kind": "run", "program": "x", "approved": ["a"]}]}),
        json!({"version": 1, "actions": [{"id": "a", "kind": "run", "program": "x", "env": {"A": "1"}}]}),
        json!({"version": 1, "actions": [{"id": "a", "kind": "run", "program": "x", "shell": true}]}),
    ] {
        assert!(matches!(parse(bad.clone()), Err(DefinitionError::UnknownKey { .. })), "{bad}");
    }
    let err = parse(json!({"version": 1, "actions": [{"id": "a", "kind": "run", "program": "x", "approved": 1}]})).unwrap_err();
    assert_eq!(err.to_string(), "Unknown key “approved” in action 1. Only “x-” annotations are ignored.");
    with_language(Language::French, || {
        assert_eq!(err.to_string(), "Clé inconnue « approved » dans action 1. Seules les annotations « x- » sont ignorées.");
    });
}

#[test]
fn project_actions_refuse_cycles_missing_dependencies_and_duplicates() {
    let a = |id: &str, deps: &[&str]| json!({"id": id, "kind": "run", "program": "x", "dependsOn": deps});
    assert!(matches!(parse(defs(vec![a("a", &["b"]), a("b", &["c"]), a("c", &["a"])])), Err(DefinitionError::Cycle(c)) if c.len() == 4));
    assert!(matches!(parse(defs(vec![a("a", &["a"])])), Err(DefinitionError::Cycle(_))));
    assert!(matches!(parse(defs(vec![a("a", &["zz"])])), Err(DefinitionError::UnknownDependency { .. })));
    assert!(matches!(parse(defs(vec![a("a", &[]), a("a", &[])])), Err(DefinitionError::Duplicate(_))));
    assert!(parse(defs(vec![a("a", &[]), a("b", &["a"]), a("c", &["a", "b"])])).is_ok());
}

#[test]
fn project_actions_refuse_paths_outside_root_and_implicit_shells() {
    let with = |key: &str, value: Value| {
        let mut a = json!({"id": "a", "kind": "run", "program": "x"});
        a[key] = value;
        parse(defs(vec![a]))
    };
    for cwd in ["/tmp", "..", "a/../../b", "C:/x", "a\\b", "~/x", ""] {
        assert!(matches!(with("cwd", json!(cwd)), Err(DefinitionError::Invalid { .. })), "cwd {cwd}");
    }
    for program in ["/bin/sh", "../x", "C:\\x.exe", "build.cmd", "setup.BAT", "npm run dev", "", "a\u{0}b"] {
        assert!(matches!(with("program", json!(program)), Err(DefinitionError::Invalid { .. })), "programme {program:?}");
    }
    assert!(with("cwd", json!("web/app")).is_ok());
    assert!(with("program", json!("./scripts/setup")).is_ok());
    assert!(matches!(with("args", json!(["a\u{0}"])), Err(DefinitionError::Invalid { .. })));
    assert!(matches!(with("args", json!(vec!["a"; MAX_ARGS + 1])), Err(DefinitionError::Invalid { .. })));
    assert!(matches!(with("args", json!("--all")), Err(DefinitionError::WrongType { .. })));
}

#[test]
fn project_actions_refuse_bad_versions_sizes_and_limits() {
    assert!(matches!(parse(json!({"version": 2, "actions": []})), Err(DefinitionError::Version(_))));
    assert!(matches!(parse(json!({"actions": []})), Err(DefinitionError::Missing { .. })));
    assert!(matches!(parse_definitions(b"{"), Err(DefinitionError::Syntax(_))));
    assert!(matches!(parse_definitions(&[0xff, 0xfe]), Err(DefinitionError::NotUtf8)));
    let big = vec![b' '; MAX_FILE_BYTES as usize + 1];
    assert!(matches!(parse_definitions(&big), Err(DefinitionError::TooLarge { .. })));
    let many: Vec<Value> = (0..=MAX_ACTIONS).map(|i| json!({"id": format!("a{i}"), "kind": "run", "program": "x"})).collect();
    assert!(matches!(parse(defs(many)), Err(DefinitionError::TooMany { .. })));
    for t in [0, MAX_TIMEOUT_SECS + 1] {
        assert!(matches!(parse(defs(vec![json!({"id": "a", "kind": "run", "program": "x", "timeoutSecs": t})])), Err(DefinitionError::Invalid { .. })));
    }
    for id in ["A", "-a", "a b", ""] {
        assert!(matches!(parse(defs(vec![json!({"id": id, "kind": "run", "program": "x"})])), Err(DefinitionError::Invalid { .. })), "{id}");
    }
    // Un nettoyage ne part qu'à la fermeture ou à la main ; la fermeture ne lance qu'un nettoyage.
    assert!(parse(defs(vec![json!({"id": "a", "kind": "cleanup", "program": "x", "trigger": "create"})])).is_err());
    assert!(parse(defs(vec![json!({"id": "a", "kind": "setup", "program": "x", "trigger": "close"})])).is_err());
    assert!(parse(defs(vec![json!({"id": "a", "kind": "cleanup", "program": "x", "trigger": "close"})])).is_ok());
}

#[test]
fn project_actions_fingerprint_follows_command_folder_and_trigger() {
    let base = json!({"id": "a", "label": "A", "kind": "setup", "program": "x", "args": ["1"], "cwd": ".", "trigger": "create"});
    let print = |change: &dyn Fn(&mut Value)| {
        let mut a = base.clone();
        change(&mut a);
        parse(defs(vec![a])).unwrap().get("a").unwrap().fingerprint()
    };
    let reference = print(&|_| {});
    assert_eq!(reference, print(&|_| {}), "stable");
    assert_eq!(reference.len(), 64);
    for (what, change) in [
        ("programme", Box::new(|a: &mut Value| a["program"] = json!("y")) as Box<dyn Fn(&mut Value)>),
        ("arguments", Box::new(|a: &mut Value| a["args"] = json!(["2"]))),
        ("dossier", Box::new(|a: &mut Value| a["cwd"] = json!("web"))),
        ("déclencheur", Box::new(|a: &mut Value| a["trigger"] = json!("manual"))),
        ("rôle", Box::new(|a: &mut Value| a["kind"] = json!("test"))),
        ("délai", Box::new(|a: &mut Value| a["timeoutSecs"] = json!(5))),
    ] {
        assert_ne!(reference, print(&*change), "{what}");
    }
}

#[cfg(unix)]
#[test]
fn project_actions_refuse_a_linked_definition_or_folder() {
    let copy = Checkout::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outside.path().join(".inser")).unwrap();
    std::fs::write(outside.path().join(".inser/actions.json"), defs(vec![]).to_string()).unwrap();
    std::os::unix::fs::symlink(outside.path().join(".inser"), copy.dir.path().join(".inser")).unwrap();
    assert!(matches!(read_definitions(&copy.root()), Err(ActionError::Definition(DefinitionError::Linked(_)))));
    std::fs::remove_file(copy.dir.path().join(".inser")).unwrap();
    std::fs::create_dir_all(copy.dir.path().join(".inser")).unwrap();
    std::os::unix::fs::symlink(outside.path().join(".inser/actions.json"), copy.dir.path().join(".inser/actions.json")).unwrap();
    assert!(matches!(read_definitions(&copy.root()), Err(ActionError::Definition(DefinitionError::Linked(_)))));
    // Sans fichier : rien à lire, pas d'erreur.
    let empty = tempfile::tempdir().unwrap();
    assert!(read_definitions(empty.path()).unwrap().is_none());
    assert!(matches!(read_definitions(&empty.path().join("absent")), Err(ActionError::Root(_))));
}

#[test]
fn project_actions_limited_environment_keeps_only_the_fixed_list() {
    let vars = [("PATH", "/bin"), ("HOME", "/h"), ("GITHUB_TOKEN", "ghp_x"), ("AWS_SECRET_ACCESS_KEY", "s"), ("LANG", "fr_FR.UTF-8"), ("SSH_AUTH_SOCK", "/s")]
        .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)));
    let env = limited_env(vars);
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["HOME", "LANG", "PATH"]);
}

#[test]
fn project_actions_redact_secrets_in_kept_output() {
    let text = "token=abc123 ok\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.x\nkey ghp_0123456789abcdefABCDEF0123\npassword: hunter2\nPATH=/bin";
    let out = redact(text);
    for secret in ["abc123", "eyJhbGciOiJIUzI1NiJ9", "ghp_0123456789", "hunter2"] {
        assert!(!out.contains(secret), "{secret} dans {out}");
    }
    assert!(out.contains("PATH=/bin") && out.contains(" ok"), "{out}");
}

// --- Exécutions -------------------------------------------------------------------------------

/// T101 · deux racines : chaque étape tourne dans sa copie, une fois par déclenchement, avec un
/// environnement réduit, son code de fin et sa durée.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_two_roots_run_once_each_in_their_own_folder() {
    let (a, b) = (Checkout::new(), Checkout::new());
    for copy in [&a, &b] {
        copy.write_defs(&defs(vec![action("setup", "setup", ".", &[], "create")]));
        copy.plan(".", json!({"out": "préparé", "code": 0}));
    }
    let (sa, sb) = (Arc::new(Sink::default()), Arc::new(Sink::default()));
    let (la, lb) = (launch(&a, "setup"), launch(&b, "setup"));
    assert_eq!((la.root.clone(), lb.root.clone()), (a.root(), b.root()));
    assert_eq!(la.fingerprint, lb.fingerprint, "même définition, même empreinte, deux racines");
    let ra = start(la, sa.clone()).unwrap();
    let rb = start(lb, sb.clone()).unwrap();
    assert_ne!(ra.pid(), rb.pid());
    let (oa, ob) = (sa.outcome().await, sb.outcome().await);
    for (copy, sink, outcome) in [(&a, &sa, &oa), (&b, &sb, &ob)] {
        assert!(outcome.success(), "{outcome:?}");
        assert_eq!((outcome.ending, outcome.code), (Ending::Exited, Some(0)));
        assert_eq!(outcome.wait_error, None, "attente lue normalement");
        assert!(outcome.output.contains(&format!("cwd={}", copy.root().display())), "{}", outcome.output);
        assert!(outcome.output.contains("préparé"));
        assert_eq!(copy.runs("."), 1, "une exécution par déclenchement");
        assert_eq!(sink.finished.lock().unwrap().len(), 1, "une seule fin");
        assert!(sink.started.lock().unwrap().is_some());
        let names = outcome.output.lines().find_map(|l| l.strip_prefix("env=")).unwrap_or_default().to_string();
        // macOS ajoute lui-même `__CF_USER_TEXT_ENCODING` à tout processus lancé.
        for name in names.split(',').filter(|n| !n.is_empty() && *n != "__CF_USER_TEXT_ENCODING") {
            assert!(ENV_ALLOWLIST.iter().any(|k| k.eq_ignore_ascii_case(name)), "variable transmise hors liste : {name}");
        }
    }
    assert!(ra.finished() && rb.finished());
}

/// Échec : code, durée et sortie conservée bornée (le flux vivant garde tout).
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_failure_keeps_code_duration_and_bounded_output() {
    retry_killed_at_start("project_actions_failure_keeps_code_duration_and_bounded_output", |_| async {
        let copy = Checkout::new();
        copy.write_defs(&defs(vec![action("setup", "setup", ".", &[], "create")]));
        copy.plan(".", json!({"spam": 3 * OUTPUT_LIMIT, "err": "échec voulu password=hunter2", "code": 3}));
        let sink = Arc::new(Sink::default());
        let _run = start(launch(&copy, "setup"), sink.clone()).unwrap();
        let outcome = sink.outcome().await;
        if killed_at_start(&outcome, copy.runs(".")) {
            return Attempt::KilledAtStart(sink.report());
        }
        assert!(!outcome.success());
        assert_eq!((outcome.ending, outcome.code), (Ending::Exited, Some(3)), "{}", sink.report());
        assert!(outcome.truncated && outcome.output.len() <= OUTPUT_LIMIT + 64, "{}", outcome.output.len());
        assert!(outcome.total_bytes as usize > 3 * OUTPUT_LIMIT - 1000);
        assert!(outcome.output.contains("échec voulu") && !outcome.output.contains("hunter2"));
        assert!(outcome.duration_ms < 30_000);
        Attempt::Done
    })
    .await;
}

/// Délai dépassé : l'enfant est arrêté, la fin le dit.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_timeout_stops_the_owned_child() {
    retry_killed_at_start("project_actions_timeout_stops_the_owned_child", |_| async {
        let copy = Checkout::new();
        let mut a = action("run", "run", ".", &[], "manual");
        a["timeoutSecs"] = json!(1);
        copy.write_defs(&defs(vec![a]));
        copy.plan(".", json!({"sleepMs": 60_000}));
        let sink = Arc::new(Sink::default());
        let started = Instant::now();
        let _run = start(launch(&copy, "run"), sink.clone()).unwrap();
        let outcome = sink.outcome().await;
        if killed_at_start(&outcome, copy.runs(".")) {
            return Attempt::KilledAtStart(sink.report());
        }
        assert_eq!(outcome.ending, Ending::TimedOut, "{}", sink.report());
        assert!(!outcome.success());
        assert!(started.elapsed() < Duration::from_secs(20));
        // L'arrêt poli suffit : la fin nomme le signal envoyé par Inser.
        #[cfg(target_os = "macos")]
        assert_eq!((outcome.code, outcome.signal), (None, Some(libc::SIGTERM)), "{}", sink.report());
        Attempt::Done
    })
    .await;
}

/// T101 · arrêt lent : l'arrêt poli est ignoré, l'arrêt forcé suit après le délai de grâce et ne
/// touche que l'enfant détenu (B continue).
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_slow_stop_escalates_and_spares_the_other_copy() {
    let (a, b) = (Checkout::new(), Checkout::new());
    for copy in [&a, &b] {
        // Le délai maximal dépasse l'attente du départ et les deux grâces : un départ lent ne
        // change pas la fin attendue (arrêt demandé, jamais délai dépassé).
        let mut run = action("run", "run", ".", &[], "manual");
        run["timeoutSecs"] = json!(READY_WAIT.as_secs() + 60);
        copy.write_defs(&defs(vec![run]));
        copy.plan(".", json!({"sleepMs": 600_000, "ignoreTerm": true}));
    }
    let (sa, sb) = (Arc::new(Sink::default()), Arc::new(Sink::default()));
    let mut la = launch(&a, "run");
    la.stop_grace = Duration::from_millis(600);
    let ra = start(la, sa.clone()).unwrap();
    let rb = start(launch(&b, "run"), sb.clone()).unwrap();
    assert!(sa.wait_live("ready").await, "A pas prêt : {}", sa.report());
    assert!(sb.wait_live("ready").await, "B pas prêt : {}", sb.report());
    let (pid_b, marker_b) = (rb.pid().unwrap(), rb.marker().unwrap());
    let asked = Instant::now();
    ra.stop();
    let outcome = sa.outcome().await;
    assert_eq!(outcome.ending, Ending::Stopped);
    assert_eq!(outcome.signal, Some(libc::SIGKILL), "arrêt poli ignoré, arrêt forcé : {}", sa.report());
    assert!(asked.elapsed() >= Duration::from_millis(500), "arrêt forcé avant la grâce");
    assert!(sb.finished.lock().unwrap().is_empty(), "B ne doit pas être arrêté");
    assert_eq!(probe(pid_b, marker_b), Probe::Alive);
    drop(rb);
    let ob = sb.outcome().await;
    assert_eq!(ob.ending, Ending::Stopped);
}

/// I83 · un enfant fini sans avoir écrit « ready » (ici sans scénario) est signalé dès sa fin,
/// avec elle, au lieu d'épuiser l'attente du départ : un départ manqué et un départ lent ne se
/// confondent plus.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_ready_wait_stops_at_a_finished_child() {
    retry_killed_at_start("project_actions_ready_wait_stops_at_a_finished_child", |_| async {
        let copy = Checkout::new();
        copy.write_defs(&defs(vec![action("run", "run", ".", &[], "manual")]));
        let sink = Arc::new(Sink::default());
        let asked = Instant::now();
        let _run = start(launch(&copy, "run"), sink.clone()).unwrap();
        assert!(!sink.wait_live("ready").await, "{}", sink.report());
        assert!(asked.elapsed() < READY_WAIT, "réponse avant la borne");
        let outcome = sink.outcome().await;
        if killed_at_start(&outcome, copy.runs(".")) {
            return Attempt::KilledAtStart(sink.report());
        }
        // I83-A02 · un échec dit quel signal a mis fin à l'enfant, sa durée et sa sortie : 9 vient
        // du système ou d'un arrêt forcé, 1 d'un terminal, 15 d'un arrêt poli, 6 d'un abandon.
        assert_eq!((outcome.ending, outcome.code, outcome.signal), (Ending::Exited, Some(0), None), "{}", sink.report());
        assert!(sink.report().contains("Exited"), "{}", sink.report());
        Attempt::Done
    })
    .await;
}

/// AC-20.3 · un processus connu se retrouve par PID et date de départ ; une date différente
/// (PID réattribué) ou un processus fini ne sont jamais pris pour lui.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_probe_finds_the_known_process_only() {
    retry_killed_at_start("project_actions_probe_finds_the_known_process_only", |_| async {
        let copy = Checkout::new();
        copy.write_defs(&defs(vec![action("run", "run", ".", &[], "manual")]));
        copy.plan(".", json!({"sleepMs": 60_000}));
        let sink = Arc::new(Sink::default());
        let run = start(launch(&copy, "run"), sink.clone()).unwrap();
        if !sink.wait_live("ready").await {
            // Fini sans « ready » : seule une mort au démarrage est écartée.
            let outcome = sink.outcome().await;
            if killed_at_start(&outcome, copy.runs(".")) {
                return Attempt::KilledAtStart(sink.report());
            }
            panic!("enfant jamais prêt : {}", sink.report());
        }
        let (pid, marker) = (run.pid().unwrap(), run.marker().unwrap());
        assert_eq!(probe(pid, marker), Probe::Alive);
        assert_eq!(probe(pid, marker + 1), Probe::Gone);
        assert!(stop_found(pid, marker + 1).is_err(), "identité différente : aucun signal");
        stop_found(pid, marker).unwrap();
        let outcome = sink.outcome().await;
        assert_eq!((outcome.ending, outcome.code, outcome.signal), (Ending::Signaled, None, Some(libc::SIGTERM)), "{}", sink.report());
        assert_eq!(probe(pid, marker), Probe::Gone);
        Attempt::Done
    })
    .await;
}

/// I83-A02 · hypothèse 1 : un processus vivant, à sa vraie date de départ, mais qui n'est pas chef
/// de son propre groupe n'est jamais pris pour une action, et aucun groupe n'est signalé.
#[cfg(target_os = "macos")]
#[test]
fn project_actions_probe_refuses_a_process_outside_its_own_group() {
    // Un enfant de ce test, resté dans le groupe du test : son PID ne nomme aucun groupe.
    let mut sleeper = std::process::Command::new("/bin/sleep").arg("30").stdin(Stdio::null()).spawn().unwrap();
    let pid = sleeper.id();
    let marker = process_start_marker(pid).expect("date de départ du témoin");
    assert_ne!(unsafe { libc::getpgid(pid as libc::pid_t) }, pid as libc::pid_t, "le témoin partage le groupe du test");
    assert_eq!(probe(pid, marker), Probe::Gone);
    assert!(matches!(stop_found(pid, marker), Err(ActionError::NotOwned)));
    assert_eq!(sleeper.try_wait().unwrap(), None, "le témoin n'a reçu aucun signal");
    // Ce test arrête lui-même son propre enfant, encore non récolté.
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
}

/// Double d'un enfant déjà récolté ailleurs : toute attente échoue (ECHILD). Il note chaque signal
/// qui partirait vers son PID, y compris celui de `kill_on_drop` : la poignée tokio, détruite sans
/// attente réussie, se croit encore propriétaire et envoie SIGKILL. Rien n'est réellement envoyé.
struct ReapedElsewhere {
    sent: Arc<StdMutex<Vec<&'static str>>>,
    /// La première attente ne finit jamais : seul l'arrêt demandé, ou le délai, l'emporte.
    first_wait_hangs: bool,
    waits: usize,
    abandoned: bool,
}

impl ReapedElsewhere {
    fn new(first_wait_hangs: bool) -> (Self, Arc<StdMutex<Vec<&'static str>>>) {
        let sent = Arc::new(StdMutex::new(Vec::new()));
        (Self { sent: sent.clone(), first_wait_hangs, waits: 0, abandoned: false }, sent)
    }

    fn gone() -> std::io::Error {
        std::io::Error::other("No child processes (os error 10)")
    }
}

impl Owned for ReapedElsewhere {
    fn id(&self) -> Option<u32> {
        Some(4_000_000)
    }

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        Err(Self::gone())
    }

    fn wait(&mut self) -> impl std::future::Future<Output = std::io::Result<ExitStatus>> + Send + '_ {
        self.waits += 1;
        let hang = self.first_wait_hangs && self.waits == 1;
        async move {
            if hang {
                std::future::pending::<()>().await;
            }
            Err(Self::gone())
        }
    }

    fn signal(&mut self, signal: Signal) -> bool {
        self.sent.lock().unwrap().push(match signal {
            Signal::Term => "TERM",
            Signal::Kill => "KILL",
        });
        true
    }

    fn start_kill(&mut self) -> std::io::Result<()> {
        self.sent.lock().unwrap().push("start_kill");
        Ok(())
    }

    fn abandon(mut self) {
        self.abandoned = true;
    }
}

impl Drop for ReapedElsewhere {
    fn drop(&mut self) {
        if !self.abandoned {
            self.sent.lock().unwrap().push("kill_on_drop");
        }
    }
}

/// I83-A03 · fin du programme sans attente lisible (enfant récolté ailleurs) : l'issue reste
/// `Signaled` côté appelant, mais aucun signal ne part vers ce PID, pas même `kill_on_drop`.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_failed_wait_sends_no_signal() {
    let (child, sent) = ReapedElsewhere::new(false);
    let (ending, status) = supervise(child, Duration::from_secs(30), Duration::from_millis(50), Arc::new(Notify::new())).await;
    assert_eq!(ending, Ending::Exited);
    assert!(status.is_err());
    assert_eq!(*sent.lock().unwrap(), Vec::<&str>::new(), "aucun signal vers un PID déjà récolté");
}

/// I83-A03 · arrêt demandé alors que l'enfant a déjà été récolté ailleurs : `try_wait` échoue,
/// ni l'arrêt poli, ni l'arrêt forcé, ni `kill_on_drop` ne partent.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_stop_after_a_failed_wait_sends_no_signal() {
    let (child, sent) = ReapedElsewhere::new(true);
    let stop = Arc::new(Notify::new());
    stop.notify_one();
    let (ending, status) = supervise(child, Duration::from_secs(30), Duration::from_millis(50), stop).await;
    assert_eq!(ending, Ending::Stopped);
    assert!(status.is_err());
    assert_eq!(*sent.lock().unwrap(), Vec::<&str>::new(), "aucun signal vers un PID déjà récolté");
}

/// Note le départ, puis récolte aussitôt l'enfant à la place d'Inser, comme le ferait un autre
/// code du processus : l'attente de tokio échoue ensuite (ECHILD). `reaped` garde ce que la
/// récolte a lu (statut brut, ou errno), pour prouver qu'elle a eu lieu et dire comment
/// l'enfant a fini.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct ReapingSink {
    sink: Sink,
    reaped: StdMutex<Option<Result<i32, i32>>>,
}

#[cfg(target_os = "macos")]
impl ActionSink for ReapingSink {
    fn started(&self, pid: Option<u32>, marker: Option<i64>) {
        self.sink.started(pid, marker);
        if let Some(pid) = pid {
            let mut status = 0;
            let read = loop {
                // SAFETY : attente bloquante de l'enfant que ce test vient de faire lancer.
                let got = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
                if got == pid as libc::pid_t {
                    break Ok(status);
                }
                let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                // Interrompue par un signal avant la fin de l'enfant : l'attente reprend.
                if got == -1 && errno == libc::EINTR {
                    continue;
                }
                break Err(errno);
            };
            *self.reaped.lock().unwrap() = Some(read);
        }
    }
    fn output(&self, stream: Stream, data: &[u8]) {
        self.sink.output(stream, data);
    }
    fn finished(&self, outcome: ActionOutcome) {
        self.sink.finished(outcome);
    }
}

/// I83-A03 · un vrai enfant récolté ailleurs : la fin est `Signaled`, sans code ni signal, avec
/// un diagnostic ; la poignée est lâchée sans `kill_on_drop` (prouvé par le double ci-dessus).
///
/// Ce test récolte lui-même l'enfant : l'issue d'Inser n'a pas de signal, la mort au démarrage se
/// lit dans le statut récolté (SIGKILL, aucun octet écrit, aucune exécution notée). Inser ne peut
/// pas en être l'auteur, puisqu'il ne reprend la main qu'après la récolte. Toutes les vérifications
/// sur Inser restent faites à chaque tentative, y compris celle qui est écartée.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_child_reaped_elsewhere_ends_signaled_with_a_diagnostic() {
    retry_killed_at_start("project_actions_child_reaped_elsewhere_ends_signaled_with_a_diagnostic", |attempt| async move {
        let copy = Checkout::new();
        copy.write_defs(&defs(vec![action("run", "run", ".", &[], "manual")]));
        copy.plan(".", json!({"code": 0}));
        let sink = Arc::new(ReapingSink::default());
        let _run = start(launch(&copy, "run"), sink.clone()).unwrap();
        // La récolte par le test a bien eu lieu avant qu'Inser n'attende.
        let reaped = *sink.reaped.lock().unwrap();
        let status = reaped.expect("récolte notée au départ").unwrap_or_else(|errno| panic!("récolte par le test en échec (errno {errno})"));
        let outcome = sink.sink.outcome().await;
        assert_eq!((outcome.ending, outcome.code, outcome.signal), (Ending::Signaled, None, None), "{}", sink.sink.report());
        let diagnostic = outcome.wait_error.clone().expect("diagnostic de l'attente en échec");
        assert!(diagnostic.contains("could not read how the process ended") && diagnostic.contains("No signal was sent"), "{diagnostic}");
        assert_eq!(sink.sink.finished.lock().unwrap().len(), 1, "une seule fin");
        if libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGKILL && outcome.total_bytes == 0 && copy.runs(".") == 0 {
            return Attempt::KilledAtStart(format!("statut brut {status:#x} ; {}", sink.sink.report()));
        }
        // L'enfant a fait tout son travail (code 0), une seule fois : la fin rapportée vient de
        // l'attente en échec, pas d'un enfant tué.
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "enfant fini autrement (statut brut {status:#x}, tentative {attempt}) ; {}", sink.sink.report());
        assert_eq!(copy.runs("."), 1);
        Attempt::Done
    })
    .await;
}

/// T101 · définition modifiée après accord : rien ne part, l'ancienne empreinte est refusée.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_modified_definition_is_refused_before_start() {
    let copy = Checkout::new();
    copy.write_defs(&defs(vec![action("setup", "setup", ".", &[], "create")]));
    copy.plan(".", json!({"code": 0}));
    let approved = read_definitions(&copy.root()).unwrap().unwrap().get("setup").unwrap().fingerprint();
    let mut changed = action("setup", "setup", ".", &[], "create");
    changed["args"] = json!(["--exact", CHILD_TEST, "--nocapture", "--ignored"]);
    copy.write_defs(&defs(vec![changed]));
    let err = verify_launch(&copy.root(), "setup", &approved).unwrap_err();
    assert!(matches!(err, ActionError::Changed { .. }), "{err:?}");
    assert!(err.to_string().contains("changed since it was approved"), "{err}");
    assert!(matches!(verify_launch(&copy.root(), "absent", &approved), Err(ActionError::UnknownAction(_))));
    std::fs::remove_file(copy.dir.path().join(".inser/actions.json")).unwrap();
    assert!(matches!(verify_launch(&copy.root(), "setup", &approved), Err(ActionError::Missing)));
    assert_eq!(copy.runs("."), 0, "aucune exécution");
}

/// T101 · échec entre préparation et lancement : la préparation réussit, puis le dossier du
/// lancement disparaît ou sort de la racine par un lien ; le lancement est refusé sans départ.
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_failure_between_setup_and_launch_starts_nothing() {
    retry_killed_at_start("project_actions_failure_between_setup_and_launch_starts_nothing", |_| async {
        let copy = Checkout::new();
        copy.write_defs(&defs(vec![action("setup", "setup", ".", &[], "create"), action("run", "run", "web", &["setup"], "manual")]));
        copy.plan(".", json!({"code": 0}));
        copy.plan("web", json!({"code": 0}));
        let sink = Arc::new(Sink::default());
        let _setup = start(launch(&copy, "setup"), sink.clone()).unwrap();
        let outcome = sink.outcome().await;
        if killed_at_start(&outcome, copy.runs(".")) {
            return Attempt::KilledAtStart(sink.report());
        }
        assert!(outcome.success(), "{}", sink.report());
        let fp = read_definitions(&copy.root()).unwrap().unwrap().get("run").unwrap().fingerprint();
        // Le dossier du lancement disparaît entre les deux étapes : refus, aucun autre dossier.
        std::fs::remove_dir_all(copy.dir.path().join("web")).unwrap();
        assert!(matches!(verify_launch(&copy.root(), "run", &fp), Err(ActionError::Folder(_))));
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), copy.dir.path().join("web")).unwrap();
            assert!(matches!(verify_launch(&copy.root(), "run", &fp), Err(ActionError::OutsideRoot(_))));
        }
        // Programme introuvable au moment du départ : refus explicite.
        let mut run = action("run", "run", ".", &["setup"], "manual");
        run["program"] = json!("inser-child-absent-42");
        copy.write_defs(&defs(vec![action("setup", "setup", ".", &[], "create"), run]));
        let fp = read_definitions(&copy.root()).unwrap().unwrap().get("run").unwrap().fingerprint();
        assert!(matches!(verify_launch(&copy.root(), "run", &fp), Err(ActionError::Program(_))));
        // `..` dans un programme est refusé dès la lecture.
        let mut run = action("run", "run", ".", &[], "manual");
        run["program"] = json!("../bin/inser-child");
        copy.write_defs(&defs(vec![run]));
        assert!(matches!(read_definitions(&copy.root()), Err(ActionError::Definition(DefinitionError::Invalid { .. }))));
        assert_eq!(copy.runs("."), 1);
        assert_eq!(copy.runs("web"), 0, "le lancement n'est jamais parti");
        Attempt::Done
    })
    .await;
}

/// Un programme relatif qui pointe hors de la racine par un lien est refusé.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn project_actions_program_link_outside_root_is_refused() {
    let copy = Checkout::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::copy(copy.dir.path().join("bin/inser-child"), outside.path().join("child")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("child"), copy.dir.path().join("bin/linked")).unwrap();
    let mut a = action("run", "run", ".", &[], "manual");
    a["program"] = json!("bin/linked");
    copy.write_defs(&defs(vec![a]));
    let fp = read_definitions(&copy.root()).unwrap().unwrap().get("run").unwrap().fingerprint();
    assert!(matches!(verify_launch(&copy.root(), "run", &fp), Err(ActionError::OutsideRoot(_))));
}
