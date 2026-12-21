//! Hôte des serveurs de langage (LSP).
//!
//! Un serveur par famille de langages, par racine et par machine, lancé par
//! le backend de cette machine (local ou SSH) avec `spawn_process`. Ce module lit et écrit les
//! trames, mène `initialize` / `initialized` / `shutdown` / `exit`, répond
//! lui-même aux requêtes de service du serveur (enregistrement de
//! capacités, configuration…) et relaie tout le reste au frontend, qui parle
//! le protocole des documents (ouverture, modifications, complétion…).
//!
//! Un serveur qui s'arrête tout seul est relancé, au plus `max_restarts`
//! fois dans `window`, avec un délai croissant ; au-delà il reste arrêté
//! jusqu'à ce que l'utilisateur le redémarre.

pub mod framing;
pub mod servers;
pub mod uri;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Notify};

use crate::i18n::tr;
use crate::tr_format;
use crate::backend::{Backend, BackendError, Process, ProcessRequest, ProcessSink};
use framing::{encode, Decoder};
use servers::Detection;

/// Événement d'un serveur, pour le frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LspEvent {
    /// Message JSON-RPC du serveur (notification, requête, réponse).
    Message { server: u32, generation: u32, message: Value },
    /// Le serveur a été relancé : les documents sont à rouvrir.
    Ready { server: u32, generation: u32, capabilities: Value },
    /// Arrêt inattendu ; `restarting` : une relance est prévue.
    Crashed { server: u32, message: String, restarting: bool },
}

pub trait LspSink: Send + Sync {
    fn event(&self, event: LspEvent);
}

/// Résultat d'un démarrage.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum StartOutcome {
    Ready {
        server: u32,
        generation: u32,
        /// Nom court du programme (`rust-analyzer`).
        name: String,
        capabilities: Value,
    },
    /// Aucun programme dans le PATH ; les noms cherchés.
    Missing { programs: Vec<String> },
    Failed { name: String, message: String },
    /// Famille inconnue.
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct RestartPolicy {
    pub max_restarts: usize,
    pub window: Duration,
    /// Délai avant la n-ième relance (le dernier sert au-delà).
    pub backoff: Vec<Duration>,
    pub init_timeout: Duration,
    /// Attente des réponses à `shutdown` puis de la fin du processus.
    pub stop_timeout: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 3,
            window: Duration::from_secs(180),
            backoff: vec![
                Duration::from_millis(500),
                Duration::from_secs(2),
                Duration::from_secs(5),
            ],
            init_timeout: Duration::from_secs(60),
            stop_timeout: Duration::from_secs(2),
        }
    }
}

/// Lignes d'erreur gardées pour expliquer un arrêt.
const STDERR_TAIL: usize = 2048;

enum Incoming {
    Message(Value),
    Exit(Option<i32>),
}

/// Reçoit les sorties du processus : trames décodées vers la tâche de relais.
struct Pipe {
    decoder: Mutex<Decoder>,
    stderr: Arc<Mutex<String>>,
    tx: mpsc::UnboundedSender<Incoming>,
}

impl ProcessSink for Pipe {
    fn stdout(&self, data: &[u8]) {
        let mut decoder = self.decoder.lock().unwrap();
        decoder.feed(data);
        while let Some(frame) = decoder.next_frame() {
            match frame.map_err(|e| e.to_string()).and_then(|body| {
                serde_json::from_slice::<Value>(&body).map_err(|e| e.to_string())
            }) {
                Ok(value) => {
                    let _ = self.tx.send(Incoming::Message(value));
                }
                Err(e) => eprintln!("{}", tr_format!("LSP: skipped frame ({e})", "LSP : trame ignorée ({e})")),
            }
        }
    }

    fn stderr(&self, data: &[u8]) {
        let mut tail = self.stderr.lock().unwrap();
        tail.push_str(&String::from_utf8_lossy(data));
        if tail.len() > STDERR_TAIL {
            let mut cut = tail.len() - STDERR_TAIL;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }

    fn exit(&self, code: Option<i32>) {
        let _ = self.tx.send(Incoming::Exit(code));
    }
}

/// État d'une génération partagé avec sa tâche de relais.
#[derive(Clone)]
struct Shared {
    generation: u32,
    /// Requêtes internes (`initialize`, `shutdown`) en attente de réponse.
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    stderr: Arc<Mutex<String>>,
    exited: Arc<Notify>,
    has_exited: Arc<AtomicBool>,
}

/// Une génération en cours d'exécution (une relance en crée une nouvelle).
/// Seul le serveur la possède : la lâcher tue le processus, même hors runtime.
struct Running {
    shared: Shared,
    process: Box<dyn Process>,
}

impl std::ops::Deref for Running {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.shared
    }
}

struct Server {
    id: u32,
    key: String,
    root: String,
    /// Machine qui fait tourner le serveur (`local`, `ssh:…`).
    machine: String,
    name: String,
    program: String,
    args: Vec<String>,
    /// Variables de lancement trouvées avec le programme.
    env: Vec<(String, String)>,
    backend: Arc<dyn Backend>,
    /// Destinataire des événements : celui du dernier `start` qui l'a rendu.
    sink: Mutex<Arc<dyn LspSink>>,
    /// Démarrages réussis pas encore rendus par `release`. Ne change que sous
    /// le verrou `Inner::servers`.
    holders: AtomicU32,
    manager: Weak<Inner>,
    running: Mutex<Option<Arc<Running>>>,
    capabilities: Mutex<Value>,
    generation: AtomicU32,
    stopping: AtomicBool,
    crashes: Mutex<Vec<Instant>>,
}

type StartGate = Arc<tokio::sync::Mutex<()>>;

struct Inner {
    servers: Mutex<HashMap<u32, Arc<Server>>>,
    /// Un démarrage à la fois par (machine, famille, racine).
    starting: Mutex<HashMap<(String, String, String), StartGate>>,
    next_id: AtomicU32,
    policy: RestartPolicy,
    runtime: Mutex<Option<tokio::runtime::Handle>>,
}

/// Serveurs de langage de toutes les machines ouvertes.
pub struct LspManager {
    inner: Arc<Inner>,
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new(RestartPolicy::default())
    }
}

fn describe_exit(code: Option<i32>, stderr: &str) -> String {
    let head = match code {
        Some(code) => tr_format!("stopped (exit code {code})", "arrêté (code {code})"),
        None => tr("stopped", "arrêté").to_string(),
    };
    let tail = stderr.trim();
    if tail.is_empty() {
        head
    } else {
        let last: Vec<&str> = tail.lines().rev().take(6).collect();
        let last: Vec<&str> = last.into_iter().rev().collect();
        format!("{head} : {}", last.join("\n"))
    }
}

fn folder_name(root: &str) -> String {
    root.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(root)
        .to_string()
}

impl Server {
    fn current(&self) -> Option<Arc<Running>> {
        self.running.lock().unwrap().clone()
    }

    fn emit(&self, event: LspEvent) {
        let sink = self.sink.lock().unwrap().clone();
        sink.event(event);
    }

    fn initialize_params(&self) -> Value {
        let root_uri = uri::path_to_uri(&self.root);
        let process_id = if self.backend.is_remote() {
            Value::Null
        } else {
            json!(std::process::id())
        };
        let markup = json!(["markdown", "plaintext"]);
        json!({
            "processId": process_id,
            "clientInfo": {"name": "inser", "version": env!("CARGO_PKG_VERSION")},
            "locale": crate::i18n::current().code(),
            "rootPath": self.root,
            "rootUri": root_uri,
            "workspaceFolders": [{"uri": root_uri, "name": folder_name(&self.root)}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "workspace": {
                    "applyEdit": true,
                    "workspaceEdit": {"documentChanges": true},
                    "configuration": true,
                    "workspaceFolders": true,
                    "didChangeConfiguration": {"dynamicRegistration": false}
                },
                "textDocument": {
                    "synchronization": {"didSave": true, "willSave": false, "dynamicRegistration": false},
                    "completion": {
                        "contextSupport": true,
                        "completionItem": {
                            "snippetSupport": true,
                            "documentationFormat": markup,
                            "deprecatedSupport": true,
                            "labelDetailsSupport": true,
                            "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]},
                            "insertReplaceSupport": false
                        },
                        "completionItemKind": {"valueSet": (1..=25).collect::<Vec<u32>>()}
                    },
                    "hover": {"contentFormat": markup},
                    "signatureHelp": {
                        "signatureInformation": {
                            "documentationFormat": markup,
                            "parameterInformation": {"labelOffsetSupport": true},
                            "activeParameterSupport": true
                        },
                        "contextSupport": true
                    },
                    "definition": {"linkSupport": true},
                    "references": {},
                    "rename": {"prepareSupport": false},
                    "formatting": {},
                    "publishDiagnostics": {"relatedInformation": false, "versionSupport": true}
                },
                "window": {"workDoneProgress": false, "showMessage": {}}
            }
        })
    }

    /// Réponse automatique aux requêtes de service du serveur ; `None` : à
    /// relayer au frontend.
    fn auto_answer(&self, method: &str, params: &Value) -> Option<Value> {
        match method {
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "workspace/codeLens/refresh"
            | "workspace/semanticTokens/refresh"
            | "workspace/inlayHint/refresh"
            | "workspace/diagnostic/refresh" => Some(Value::Null),
            "workspace/configuration" => {
                let count = params["items"].as_array().map_or(0, Vec::len);
                Some(Value::Array(vec![Value::Null; count]))
            }
            "workspace/workspaceFolders" => {
                Some(json!([{"uri": uri::path_to_uri(&self.root), "name": folder_name(&self.root)}]))
            }
            _ => None,
        }
    }

    async fn write_to(running: &Running, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        running
            .process
            .write(&encode(&body))
            .await
            .map_err(|e| e.to_string())
    }

    /// Requête interne : la réponse brute (avec `result` ou `error`), ou une
    /// erreur si le serveur s'arrête ou ne répond pas à temps.
    async fn internal_request(
        &self,
        running: &Running,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = format!("inser:{method}:{}", running.generation);
        let (tx, rx) = oneshot::channel();
        running.pending.lock().unwrap().insert(id.clone(), tx);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = Self::write_to(running, &message).await {
            running.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Err(tr("The server stopped", "le serveur s'est arrêté").into()),
            Err(_) => {
                running.pending.lock().unwrap().remove(&id);
                Err(tr_format!("No response to “{method}” after {} s", "pas de réponse à « {method} » après {} s", timeout.as_secs()))
            }
        }
    }

    /// Lance une nouvelle génération et mène l'initialisation.
    async fn launch(self: &Arc<Self>) -> Result<(u32, Value), String> {
        let policy = self.manager.upgrade().map(|m| m.policy.clone()).unwrap_or_default();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        let stderr = Arc::new(Mutex::new(String::new()));
        let pipe = Arc::new(Pipe {
            decoder: Mutex::new(Decoder::default()),
            stderr: stderr.clone(),
            tx,
        });
        let request = ProcessRequest {
            program: self.program.clone(),
            args: self.args.clone(),
            cwd: PathBuf::from(&self.root),
            env: self.env.clone(),
        };
        let process = match self.backend.spawn_process(&request, pipe).await {
            Ok(process) => process,
            Err(BackendError::ProgramNotFound(program)) => {
                return Err(tr_format!("Program not found: {program}", "programme introuvable : {program}"))
            }
            Err(e) => return Err(e.to_string()),
        };
        let shared = Shared {
            generation,
            pending: Arc::default(),
            stderr,
            exited: Arc::new(Notify::new()),
            has_exited: Arc::new(AtomicBool::new(false)),
        };
        // Tant que l'initialisation n'a pas abouti, seule cette fonction la
        // possède : un échec (retour anticipé) tue le processus.
        let running = Arc::new(Running { shared: shared.clone(), process });
        let probe = shared.clone();
        tokio::spawn(relay(self.clone(), Arc::downgrade(&running), shared, rx));

        let fail = |message: String| {
            // Attend un peu la fin du processus : son stderr explique souvent l'échec.
            let probe = probe.clone();
            async move {
                if !probe.has_exited.load(Ordering::SeqCst) {
                    let _ = tokio::time::timeout(Duration::from_millis(500), probe.exited.notified()).await;
                }
                let stderr = probe.stderr.lock().unwrap().clone();
                if probe.has_exited.load(Ordering::SeqCst) && !stderr.trim().is_empty() {
                    describe_exit(None, &stderr)
                } else {
                    message
                }
            }
        };
        let response = match self
            .internal_request(&running, "initialize", self.initialize_params(), policy.init_timeout)
            .await
        {
            Ok(response) => response,
            Err(e) => return Err(fail(e).await),
        };
        if let Some(error) = response.get("error") {
            let message = error["message"].as_str().unwrap_or(tr("error", "erreur")).to_string();
            return Err(tr_format!("Initialization rejected: {message}", "initialisation refusée : {message}"));
        }
        let capabilities = response["result"]["capabilities"].clone();
        let initialized = json!({"jsonrpc": "2.0", "method": "initialized", "params": {}});
        if let Err(e) = Self::write_to(&running, &initialized).await {
            return Err(fail(e).await);
        }
        if self.stopping.load(Ordering::SeqCst) {
            return Err(tr("stopped", "arrêté").into());
        }
        *self.capabilities.lock().unwrap() = capabilities.clone();
        // Sous le même verrou que `on_exit` : une fin survenue juste avant est
        // vue ici (échec), une fin juste après l'est par `on_exit`.
        let stored = {
            let mut current = self.running.lock().unwrap();
            let alive = !running.has_exited.load(Ordering::SeqCst);
            if alive {
                *current = Some(running);
            }
            alive
        };
        if !stored {
            return Err(fail(tr("The server stopped", "le serveur s'est arrêté").into()).await);
        }
        Ok((generation, capabilities))
    }

    /// Fin d'une génération : rien si elle était attendue, sinon relance bornée.
    fn on_exit(self: &Arc<Self>, shared: &Shared, code: Option<i32>) {
        let is_current = {
            let mut current = self.running.lock().unwrap();
            let same = current.as_ref().is_some_and(|r| r.generation == shared.generation);
            if same {
                current.take();
            }
            same
        };
        // Arrêt voulu, ou échec pendant l'initialisation (géré par `launch`).
        if self.stopping.load(Ordering::SeqCst) || !is_current {
            return;
        }
        let message = describe_exit(code, &shared.stderr.lock().unwrap());
        let server = self.clone();
        tokio::spawn(async move { server.restart_loop(message).await });
    }

    async fn restart_loop(self: Arc<Self>, mut message: String) {
        let Some(manager) = self.manager.upgrade() else { return };
        let policy = manager.policy.clone();
        drop(manager);
        loop {
            let attempt = {
                let mut crashes = self.crashes.lock().unwrap();
                let now = Instant::now();
                crashes.retain(|t| now.duration_since(*t) < policy.window);
                if crashes.len() >= policy.max_restarts {
                    None
                } else {
                    crashes.push(now);
                    Some(crashes.len())
                }
            };
            let Some(attempt) = attempt else {
                self.emit(LspEvent::Crashed {
                    server: self.id,
                    message,
                    restarting: false,
                });
                if let Some(manager) = self.manager.upgrade() {
                    manager.servers.lock().unwrap().remove(&self.id);
                }
                return;
            };
            self.emit(LspEvent::Crashed {
                server: self.id,
                message: message.clone(),
                restarting: true,
            });
            let delay = policy
                .backoff
                .get(attempt - 1)
                .or(policy.backoff.last())
                .copied()
                .unwrap_or_default();
            tokio::time::sleep(delay).await;
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            match self.launch().await {
                Ok((generation, capabilities)) => {
                    self.emit(LspEvent::Ready {
                        server: self.id,
                        generation,
                        capabilities,
                    });
                    return;
                }
                Err(e) => {
                    if self.stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    message = e;
                }
            }
        }
    }

    /// Arrêt poli : `shutdown`, `exit`, fin de l'entrée, puis mise à mort.
    async fn stop_gracefully(self: Arc<Self>, timeout: Duration) {
        self.stopping.store(true, Ordering::SeqCst);
        let Some(running) = self.running.lock().unwrap().take() else { return };
        if !running.has_exited.load(Ordering::SeqCst) {
            let _ = self.internal_request(&running, "shutdown", Value::Null, timeout).await;
            let exit = json!({"jsonrpc": "2.0", "method": "exit"});
            let _ = Self::write_to(&running, &exit).await;
            let _ = running.process.close_stdin().await;
            if !running.has_exited.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(timeout, running.exited.notified()).await;
            }
        }
        let _ = running.process.kill().await;
    }
}

/// Relais d'une génération : réponses internes, réponses automatiques, et le
/// reste vers le frontend.
async fn relay(
    server: Arc<Server>,
    running: Weak<Running>,
    shared: Shared,
    mut rx: mpsc::UnboundedReceiver<Incoming>,
) {
    while let Some(incoming) = rx.recv().await {
        match incoming {
            Incoming::Message(message) => {
                let method = message.get("method").and_then(Value::as_str);
                let id = message.get("id");
                match (method, id) {
                    // Réponse à une requête interne.
                    (None, Some(Value::String(id))) if id.starts_with("inser:") => {
                        if let Some(tx) = shared.pending.lock().unwrap().remove(id) {
                            let _ = tx.send(message);
                        }
                        continue;
                    }
                    (Some(method), Some(id)) => {
                        if let Some(result) = server.auto_answer(method, &message["params"]) {
                            let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                            if let Some(running) = running.upgrade() {
                                let _ = Server::write_to(&running, &reply).await;
                            }
                            continue;
                        }
                    }
                    _ => {}
                }
                server.emit(LspEvent::Message {
                    server: server.id,
                    generation: shared.generation,
                    message,
                });
            }
            Incoming::Exit(code) => {
                shared.has_exited.store(true, Ordering::SeqCst);
                shared.pending.lock().unwrap().clear();
                // Un seul attendant à la fois ; le jeton reste si personne n'attend encore.
                shared.exited.notify_one();
                server.on_exit(&shared, code);
                return;
            }
        }
    }
}

impl LspManager {
    pub fn new(policy: RestartPolicy) -> Self {
        Self {
            inner: Arc::new(Inner {
                servers: Mutex::default(),
                starting: Mutex::default(),
                next_id: AtomicU32::new(1),
                policy,
                runtime: Mutex::new(None),
            }),
        }
    }

    /// Démarre (ou retrouve) le serveur de la famille `key` pour `root` sur
    /// la machine `machine`, servie par `backend`.
    pub async fn start(
        &self,
        machine: &str,
        backend: Arc<dyn Backend>,
        root: &str,
        key: &str,
        sink: Arc<dyn LspSink>,
    ) -> StartOutcome {
        let inner = &self.inner;
        *inner.runtime.lock().unwrap() = Some(tokio::runtime::Handle::current());
        let Some(spec) = servers::spec(key) else {
            return StartOutcome::Unsupported;
        };
        let gate = inner
            .starting
            .lock()
            .unwrap()
            .entry((machine.to_string(), key.to_string(), root.to_string()))
            .or_default()
            .clone();
        let _guard = gate.lock().await;

        // Recherche et prise de référence sous le même verrou que `release` :
        // un serveur rendu ici ne peut pas s'arrêter entre-temps.
        let existing = {
            let servers = inner.servers.lock().unwrap();
            servers
                .values()
                .find(|s| s.key == key && s.root == root && s.machine == machine)
                .cloned()
                .map(|server| {
                    let running = server.current();
                    if running.is_some() {
                        server.holders.fetch_add(1, Ordering::SeqCst);
                        // Le dernier appelant est celui qui écoute encore.
                        *server.sink.lock().unwrap() = sink.clone();
                    }
                    (server, running)
                })
        };
        if let Some((server, running)) = existing {
            if let Some(running) = running {
                return StartOutcome::Ready {
                    server: server.id,
                    generation: running.generation,
                    name: server.name.clone(),
                    capabilities: server.capabilities.lock().unwrap().clone(),
                };
            }
            // En cours de relance (ou abandonné) : on repart de zéro.
            self.stop(server.id);
        }

        let which_backend = backend.clone();
        let detection = servers::detect(spec, |name| {
            let backend = which_backend.clone();
            async move { backend.locate(name).await.ok().flatten() }
        })
        .await;
        let (name, program, args, env) = match detection {
            Detection::Found { name, program, args, env } => (name, program, args, env),
            Detection::Missing { programs } => {
                return StartOutcome::Missing {
                    programs: programs.into_iter().map(String::from).collect(),
                }
            }
        };
        let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
        let server = Arc::new(Server {
            id,
            key: key.to_string(),
            root: root.to_string(),
            machine: machine.to_string(),
            name: name.to_string(),
            program,
            args,
            env,
            backend,
            sink: Mutex::new(sink),
            holders: AtomicU32::new(1),
            manager: Arc::downgrade(inner),
            running: Mutex::new(None),
            capabilities: Mutex::new(Value::Null),
            generation: AtomicU32::new(0),
            stopping: AtomicBool::new(false),
            crashes: Mutex::default(),
        });
        inner.servers.lock().unwrap().insert(id, server.clone());
        match server.launch().await {
            Ok((generation, capabilities)) => StartOutcome::Ready {
                server: id,
                generation,
                name: name.to_string(),
                capabilities,
            },
            Err(message) => {
                server.stopping.store(true, Ordering::SeqCst);
                inner.servers.lock().unwrap().remove(&id);
                drop(server.running.lock().unwrap().take());
                StartOutcome::Failed { name: name.to_string(), message }
            }
        }
    }

    /// Envoie des messages du frontend à la génération `generation` du
    /// serveur, dans l'ordre. Ignoré si le serveur est arrêté ou a été relancé
    /// entre-temps (le frontend resynchronise ses documents sur `Ready`).
    pub async fn send(&self, server: u32, generation: u32, messages: &[Value]) -> Result<(), String> {
        let Some(server) = self.inner.servers.lock().unwrap().get(&server).cloned() else {
            return Ok(());
        };
        let Some(running) = server.current().filter(|r| r.generation == generation) else {
            return Ok(());
        };
        for message in messages {
            Server::write_to(&running, message).await?;
        }
        Ok(())
    }

    /// Rend une référence obtenue par `start` : le serveur s'arrête poliment
    /// quand plus personne ne le tient. Un démarrage abandonné par le frontend
    /// n'arrête donc pas le serveur qu'un autre a retrouvé entre-temps.
    pub fn release(&self, server: u32) {
        let last = {
            let mut servers = self.inner.servers.lock().unwrap();
            let Some(found) = servers.get(&server) else { return };
            let left = found.holders.load(Ordering::SeqCst).saturating_sub(1);
            found.holders.store(left, Ordering::SeqCst);
            if left > 0 {
                return;
            }
            servers.remove(&server)
        };
        if let Some(server) = last {
            self.shut(server);
        }
    }

    /// Arrêt poli en arrière-plan, quels que soient ceux qui le tiennent.
    pub fn stop(&self, server: u32) {
        let removed = self.inner.servers.lock().unwrap().remove(&server);
        if let Some(server) = removed {
            self.shut(server);
        }
    }

    fn shut(&self, server: Arc<Server>) {
        server.stopping.store(true, Ordering::SeqCst);
        let timeout = self.inner.policy.stop_timeout;
        let runtime = self.inner.runtime.lock().unwrap().clone();
        match runtime {
            Some(runtime) => {
                runtime.spawn(server.stop_gracefully(timeout));
            }
            // Jamais démarré dans un runtime : lâcher suffit à tuer.
            None => drop(server.running.lock().unwrap().take()),
        }
    }

    /// Changement de workspace : tous les serveurs s'arrêtent poliment.
    pub fn stop_all(&self) {
        let ids: Vec<u32> = self.inner.servers.lock().unwrap().keys().copied().collect();
        for id in ids {
            self.stop(id);
        }
    }

    /// Machine fermée ou perdue : ses serveurs (et seulement eux) s'arrêtent
    /// poliment.
    pub fn stop_machine(&self, machine: &str) {
        let ids: Vec<u32> = self
            .inner
            .servers
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.machine == machine)
            .map(|s| s.id)
            .collect();
        for id in ids {
            self.stop(id);
        }
    }

    /// Fermeture de l'application : tout est tué sur-le-champ.
    pub fn kill_all(&self) {
        let servers: Vec<Arc<Server>> = self.inner.servers.lock().unwrap().drain().map(|(_, s)| s).collect();
        for server in servers {
            server.stopping.store(true, Ordering::SeqCst);
            drop(server.running.lock().unwrap().take());
        }
    }

    #[cfg(test)]
    fn is_running(&self, server: u32) -> bool {
        self.inner
            .servers
            .lock()
            .unwrap()
            .get(&server)
            .is_some_and(|s| s.current().is_some())
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.inner.servers.lock().unwrap().len()
    }
}
