//! Le gestionnaire face au faux serveur de l'exemple `fake_lsp`.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::*;
use crate::backend::local::LocalBackend;
use crate::backend::{
    CancelToken, DirEntry, ExecOutput, ExecRequest, FileList, PtyOptions, PtySink, Pty, Result,
    SearchQuery, SearchSink, SearchSummary, WatchHandle, WatchSink,
};

fn fake_lsp() -> std::path::PathBuf {
    crate::backend::fake_lsp_path()
}

/// Backend local dont le PATH ne contient que le faux serveur, présenté sous
/// le nom de `rust-analyzer`. Garde les codes de sortie des processus.
struct FakeBackend {
    inner: LocalBackend,
    extra_args: Vec<String>,
    present: bool,
    exits: Arc<Mutex<Vec<Option<i32>>>>,
}

impl FakeBackend {
    fn new(extra_args: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            inner: LocalBackend,
            extra_args: extra_args.iter().map(|a| a.to_string()).collect(),
            present: true,
            exits: Arc::default(),
        })
    }
}

struct RecordExit {
    inner: Arc<dyn ProcessSink>,
    exits: Arc<Mutex<Vec<Option<i32>>>>,
}

impl ProcessSink for RecordExit {
    fn stdout(&self, data: &[u8]) {
        self.inner.stdout(data);
    }
    fn stderr(&self, data: &[u8]) {
        self.inner.stderr(data);
    }
    fn exit(&self, code: Option<i32>) {
        self.exits.lock().unwrap().push(code);
        self.inner.exit(code);
    }
}

#[async_trait]
impl Backend for FakeBackend {
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> {
        unimplemented!()
    }
    async fn read_file(&self, _: &Path) -> Result<String> {
        unimplemented!()
    }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> {
        unimplemented!()
    }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> {
        unimplemented!()
    }
    async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> {
        unimplemented!()
    }
    async fn exec(&self, _: &ExecRequest, _: CancelToken) -> Result<ExecOutput> {
        unimplemented!()
    }
    async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
        unimplemented!()
    }
    async fn spawn_process(&self, request: &ProcessRequest, sink: Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> {
        let mut request = request.clone();
        request.args.extend(self.extra_args.iter().cloned());
        let sink = Arc::new(RecordExit { inner: sink, exits: self.exits.clone() });
        self.inner.spawn_process(&request, sink).await
    }
    async fn which(&self, program: &str) -> Result<Option<String>> {
        Ok((self.present && program == "rust-analyzer").then(|| fake_lsp().to_string_lossy().into_owned()))
    }
    async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
        unimplemented!()
    }
}

#[derive(Default)]
struct Events(Mutex<Vec<LspEvent>>);

impl LspSink for Events {
    fn event(&self, event: LspEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Events {
    async fn wait_for<T>(&self, what: &str, mut find: impl FnMut(&LspEvent) -> Option<T>) -> T {
        let mut found = None;
        crate::test_wait::until_async(Duration::from_millis(25), || {
            // Copie d'abord : `find` peut relire les événements.
            let snapshot = self.0.lock().unwrap().clone();
            found = snapshot.iter().find_map(&mut find);
            found.is_some()
        })
        .await;
        if let Some(found) = found {
            return found;
        }
        panic!("délai dépassé : {what} ; événements : {:#?}", self.0.lock().unwrap());
    }

    fn message(&self, method: &str) -> Option<Value> {
        self.0.lock().unwrap().iter().find_map(|e| match e {
            LspEvent::Message { message, .. } if message["method"] == method => Some(message.clone()),
            _ => None,
        })
    }
}

fn fast_policy() -> RestartPolicy {
    RestartPolicy {
        max_restarts: 2,
        window: Duration::from_secs(60),
        backoff: vec![Duration::from_millis(10)],
        init_timeout: Duration::from_secs(20),
        stop_timeout: Duration::from_secs(5),
    }
}

fn did_open(uri: &str, text: &str, version: i32) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {"uri": uri, "languageId": "rust", "version": version, "text": text}}
    })
}

async fn wait_exits(backend: &FakeBackend, count: usize) -> Vec<Option<i32>> {
    crate::test_wait::until_async(Duration::from_millis(25), || backend.exits.lock().unwrap().len() >= count).await;
    backend.exits.lock().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn initialize_open_diagnostics_completion_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let backend = FakeBackend::new(&[]);
    let manager = LspManager::new(fast_policy());
    let events = Arc::new(Events::default());

    let outcome = manager.start("local", backend.clone(), &root, "rust", events.clone()).await;
    let StartOutcome::Ready { server, generation, name, capabilities } = outcome else {
        panic!("démarrage attendu : {outcome:?}");
    };
    assert_eq!(name, "rust-analyzer");
    assert_eq!(generation, 1);
    assert!(capabilities["completionProvider"].is_object());
    // Ce que le client a annoncé, renvoyé par le faux serveur.
    assert_eq!(capabilities["experimental"]["rootUri"], json!(uri::path_to_uri(&root)));
    assert_eq!(capabilities["experimental"]["positionEncodings"], json!(["utf-16"]));

    // `client/registerCapability` : répondu par l'hôte, le serveur le confirme.
    events
        .wait_for("logMessage", |e| match e {
            LspEvent::Message { message, .. } if message["params"]["message"] == "registered ok" => Some(()),
            _ => None,
        })
        .await;
    assert!(events.message("client/registerCapability").is_none(), "requête de service relayée à tort");

    // Un second démarrage retrouve le même serveur.
    match manager.start("local", backend.clone(), &root, "rust", events.clone()).await {
        StartOutcome::Ready { server: again, .. } => assert_eq!(again, server),
        other => panic!("{other:?}"),
    }

    let uri = uri::path_to_uri(&format!("{root}{}main.rs", std::path::MAIN_SEPARATOR));
    manager
        .send(server, generation, &[did_open(&uri, "fn main() {\n  é error here\n}\n", 1)])
        .await
        .unwrap();
    let diagnostics = events
        .wait_for("publishDiagnostics", |e| match e {
            LspEvent::Message { message, .. } if message["method"] == "textDocument/publishDiagnostics" => {
                Some(message["params"].clone())
            }
            _ => None,
        })
        .await;
    assert_eq!(diagnostics["uri"], json!(uri));
    assert_eq!(diagnostics["version"], json!(1));
    assert_eq!(diagnostics["diagnostics"][0]["range"]["start"], json!({"line": 1, "character": 4}));

    let completion = json!({
        "jsonrpc": "2.0", "id": 7, "method": "textDocument/completion",
        "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 3}}
    });
    // Mauvaise génération : ignoré sans erreur.
    manager.send(server, generation + 1, std::slice::from_ref(&completion)).await.unwrap();
    manager.send(server, generation, &[completion]).await.unwrap();
    let items = events
        .wait_for("réponse de complétion", |e| match e {
            LspEvent::Message { message, .. } if message["id"] == 7 => Some(message["result"]["items"].clone()),
            _ => None,
        })
        .await;
    let labels: Vec<&str> = items.as_array().unwrap().iter().filter_map(|i| i["label"].as_str()).collect();
    assert_eq!(labels, vec!["alpha", "beta", "gamma_import"]);
    // Une seule réponse : la requête de mauvaise génération n'est pas partie.
    let responses = events
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, LspEvent::Message { message, .. } if message["id"] == 7))
        .count();
    assert_eq!(responses, 1);

    // Arrêt poli : `shutdown` puis `exit`, le serveur sort avec 0.
    manager.stop(server);
    assert_eq!(wait_exits(&backend, 1).await, vec![Some(0)]);
    assert_eq!(manager.count(), 0);
    assert!(!events.0.lock().unwrap().iter().any(|e| matches!(e, LspEvent::Crashed { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_restarts_then_gives_up() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let backend = FakeBackend::new(&[]);
    let manager = LspManager::new(fast_policy());
    let events = Arc::new(Events::default());
    let StartOutcome::Ready { server, generation, .. } =
        manager.start("local", backend.clone(), &root, "rust", events.clone()).await
    else {
        panic!("démarrage attendu");
    };
    let uri = uri::path_to_uri(&format!("{root}/crash.rs"));

    // Deux relances permises : générations 2 et 3, puis abandon.
    let mut current = generation;
    for attempt in 1..=3 {
        manager.send(server, current, &[did_open(&uri, "crash", 1)]).await.unwrap();
        let crashes = events
            .wait_for("arrêt", |_| {
                let n = events_count(&events, |e| matches!(e, LspEvent::Crashed { .. }));
                (n >= attempt).then_some(n)
            })
            .await;
        assert_eq!(crashes, attempt);
        let last = last_crash(&events);
        assert!(last.0.contains("crash demandé"), "message : {}", last.0);
        assert!(last.0.contains("code 3"), "message : {}", last.0);
        if attempt < 3 {
            assert!(last.1, "relance attendue");
            current = events
                .wait_for("relance", |e| match e {
                    LspEvent::Ready { generation, .. } if *generation > current => Some(*generation),
                    _ => None,
                })
                .await;
            assert_eq!(current, generation + attempt as u32);
            assert!(manager.is_running(server));
        } else {
            assert!(!last.1, "plus de relance après la limite");
        }
    }
    // Abandonné : retiré (attendu, autre tâche), et aucune relance de plus (fenêtre d'absence).
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(crate::test_wait::until_async(Duration::from_millis(10), || manager.count() == 0).await, "serveur abandonné jamais retiré");
    assert_eq!(events_count(&events, |e| matches!(e, LspEvent::Ready { .. })), 2);
    assert_eq!(wait_exits(&backend, 3).await, vec![Some(3), Some(3), Some(3)]);

    // Un nouveau démarrage (commande « Redémarrer ») repart de zéro.
    match manager.start("local", backend.clone(), &root, "rust", events.clone()).await {
        StartOutcome::Ready { server: again, .. } => assert_ne!(again, server),
        other => panic!("{other:?}"),
    }
    manager.kill_all();
    assert_eq!(wait_exits(&backend, 4).await.len(), 4);
}

fn events_count(events: &Events, pred: impl Fn(&LspEvent) -> bool) -> usize {
    events.0.lock().unwrap().iter().filter(|e| pred(e)).count()
}

fn last_crash(events: &Events) -> (String, bool) {
    events
        .0
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|e| match e {
            LspEvent::Crashed { message, restarting, .. } => Some((message.clone(), *restarting)),
            _ => None,
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_failed_and_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let manager = LspManager::new(fast_policy());
    let events = Arc::new(Events::default());

    let missing = Arc::new(FakeBackend {
        inner: LocalBackend,
        extra_args: Vec::new(),
        present: false,
        exits: Arc::default(),
    });
    match manager.start("local", missing, &root, "rust", events.clone()).await {
        StartOutcome::Missing { programs } => assert_eq!(programs, vec!["rust-analyzer".to_string()]),
        other => panic!("{other:?}"),
    }

    // Le programme sort tout de suite : échec expliqué par son stderr.
    let failing = FakeBackend::new(&["--fail-init"]);
    match manager.start("local", failing.clone(), &root, "rust", events.clone()).await {
        StartOutcome::Failed { name, message } => {
            assert_eq!(name, "rust-analyzer");
            assert!(message.contains("boom"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(manager.count(), 0);
    assert!(events.0.lock().unwrap().is_empty(), "un échec au démarrage ne relance rien");

    assert!(matches!(
        manager.start("local", FakeBackend::new(&[]), &root, "cobol", events.clone()).await,
        StartOutcome::Unsupported
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_all_and_kill_all_end_processes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let other = dir.path().join("autre");
    std::fs::create_dir_all(&other).unwrap();
    let backend = FakeBackend::new(&[]);
    let manager = LspManager::new(fast_policy());
    let events = Arc::new(Events::default());
    for root in [root.clone(), other.to_string_lossy().into_owned()] {
        assert!(matches!(
            manager.start("local", backend.clone(), &root, "rust", events.clone()).await,
            StartOutcome::Ready { .. }
        ));
    }
    assert_eq!(manager.count(), 2);
    manager.stop_all();
    assert_eq!(wait_exits(&backend, 2).await, vec![Some(0), Some(0)]);

    let StartOutcome::Ready { .. } = manager.start("local", backend.clone(), &root, "rust", events.clone()).await else {
        panic!()
    };
    // Fermeture de l'application : tué sans attendre.
    manager.kill_all();
    assert_eq!(manager.count(), 0);
    let exits = wait_exits(&backend, 3).await;
    assert_eq!(exits.len(), 3);
    assert!(!events.0.lock().unwrap().iter().any(|e| matches!(e, LspEvent::Crashed { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn servers_are_per_machine_and_stop_machine_spares_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let local = FakeBackend::new(&[]);
    let remote = FakeBackend::new(&[]);
    let manager = LspManager::new(fast_policy());
    let events = Arc::new(Events::default());

    // Même famille, même racine, deux machines : deux serveurs.
    let StartOutcome::Ready { server: on_local, .. } =
        manager.start("local", local.clone(), &root, "rust", events.clone()).await
    else {
        panic!()
    };
    let StartOutcome::Ready { server: on_remote, .. } =
        manager.start("ssh:u@h:22", remote.clone(), &root, "rust", events.clone()).await
    else {
        panic!()
    };
    assert_ne!(on_local, on_remote);
    // Même machine : le serveur existant est rendu, même par un autre backend.
    let StartOutcome::Ready { server: again, .. } =
        manager.start("ssh:u@h:22", FakeBackend::new(&[]), &root, "rust", events.clone()).await
    else {
        panic!()
    };
    assert_eq!(again, on_remote);
    assert_eq!(manager.count(), 2);

    manager.stop_machine("ssh:u@h:22");
    assert_eq!(wait_exits(&remote, 1).await, vec![Some(0)]);
    assert_eq!(manager.count(), 1);
    assert!(manager.is_running(on_local));
    assert!(local.exits.lock().unwrap().is_empty());
    manager.kill_all();
}

#[tokio::test(flavor = "multi_thread")]
async fn detect_all_reports_every_family_without_launching() {
    let backend = FakeBackend::new(&[]);
    let report = servers::detect_all(backend.clone(), Duration::from_secs(5)).await;
    let keys: Vec<_> = report.iter().map(|d| d.key.as_str()).collect();
    let expected: Vec<_> = servers::SERVERS.iter().map(|s| s.key).collect();
    assert_eq!(keys, expected);
    for family in &report {
        if family.key == "rust" {
            let found = family.found.as_ref().expect("rust-analyzer");
            assert_eq!(found.name, "rust-analyzer");
            assert_eq!(found.program, fake_lsp().to_string_lossy());
        } else {
            assert!(family.found.is_none(), "{family:?}");
        }
    }
    let python = report.iter().find(|d| d.key == "python").unwrap();
    assert_eq!(python.searched, vec!["pyright-langserver", "pylsp"]);
    // Rien n'a été lancé.
    assert!(backend.exits.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_server_stops_only_when_every_holder_released_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let backend = FakeBackend::new(&[]);
    let manager = LspManager::new(fast_policy());
    // Démarrage abandonné par le frontend (ancien workspace), puis le nouveau
    // workspace retrouve le même serveur.
    let old = Arc::new(Events::default());
    let new = Arc::new(Events::default());
    let StartOutcome::Ready { server, generation, .. } =
        manager.start("local", backend.clone(), &root, "rust", old.clone()).await
    else {
        panic!()
    };
    let StartOutcome::Ready { server: again, .. } =
        manager.start("local", backend.clone(), &root, "rust", new.clone()).await
    else {
        panic!()
    };
    assert_eq!(again, server);

    // L'abandon rend sa référence : le serveur partagé continue.
    manager.release(server);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(manager.is_running(server));
    assert!(backend.exits.lock().unwrap().is_empty());

    // Ses messages vont au dernier appelant.
    let uri = uri::path_to_uri(&format!("{root}{}main.rs", std::path::MAIN_SEPARATOR));
    manager
        .send(server, generation, &[did_open(&uri, "fn main() {\n  error\n}\n", 1)])
        .await
        .unwrap();
    new.wait_for("publishDiagnostics", |e| match e {
        LspEvent::Message { message, .. } if message["method"] == "textDocument/publishDiagnostics" => Some(()),
        _ => None,
    })
    .await;

    // Dernière référence rendue : arrêt poli. Une de trop : sans effet.
    manager.release(server);
    assert_eq!(wait_exits(&backend, 1).await, vec![Some(0)]);
    assert_eq!(manager.count(), 0);
    manager.release(server);

    // `stop_all` arrête quel que soit le nombre de références.
    let StartOutcome::Ready { server, .. } = manager.start("local", backend.clone(), &root, "rust", new.clone()).await else {
        panic!()
    };
    let _ = manager.start("local", backend.clone(), &root, "rust", new.clone()).await;
    manager.stop_all();
    assert_eq!(wait_exits(&backend, 2).await.len(), 2);
    assert!(!manager.is_running(server));
}
