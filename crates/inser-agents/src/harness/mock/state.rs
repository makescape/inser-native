//! L'état du harness simulé et ses tours (cœur de `mock.ts`) : tâches, transcripts, cartes,
//! minuteries, journal simulé. Un tour est une liste d'étapes jouées par minuteries (annulables) ;
//! chaque étape émet ce que le hub réel émettrait, dans le même ordre. Les méthodes du contrat
//! qui touchent aux tâches sont ici ; celles des réglages de la machine dans `machine.rs`.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::Instant;

use futures::channel::oneshot;
use indexmap::IndexMap;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::activity::{OpenCodeRecord, default_open_code};
use super::fixtures::*;
use super::flags::FLAG_SPECS;
use super::goals::{
    GoalMessage, GoalScenario, control_goal, define_goal, goal_message, goal_open, goal_scenario, goal_status_text, goal_turn_text,
    new_goal,
};
use super::mission::{LOST_ANSWER, MISSION, MockNode, PROTECTED_PATH, mission_nodes, solo};
use super::util::{Mulberry32, data_url_bytes, js_len, keyword, quoted, sha256_hex, short, summary_line};
use crate::harness::client::{JournalEvent, is_task_id};
use crate::harness::contract::*;

pub(super) type R<T> = Result<T, String>;

/// Une minuterie : ce qu'elle fait de l'état, et quand (`None` : harness instantané, ordre d'arrivée).
pub(super) struct Timer {
    pub due: Option<Instant>,
    pub job: Box<dyn FnOnce(&mut State) + Send>,
}

/// Une réponse : tout de suite, ou à la fin d'une minuterie (connexion, installation, test MCP).
pub(super) enum Reply {
    Now(Value),
    Later(oneshot::Receiver<R<Value>>),
}

/// Délais nominaux, en ms (divisés par `speed`, nuls en `instant`).
pub(super) const DELAY_CHUNK: i64 = 45;
pub(super) const DELAY_ENTRY: i64 = 300;
pub(super) const DELAY_CELL: i64 = 1200;
pub(super) const DELAY_START: i64 = 800;

/// Délais nominaux des réglages, en ms.
pub(super) const SETUP_URL: i64 = 600;
pub(super) const SETUP_BROWSER: i64 = 5000;
pub(super) const SETUP_INSTALL: i64 = 4000;
pub(super) const SETUP_UPDATE: i64 = 3000;
pub(super) const SETUP_PROBE: i64 = 1500;

/// L'erreur d'un tour arrêté par le Stop de l'utilisateur.
pub(super) const USER_STOP_ERROR: &str = "tour arrêté avant sa fin : arrêté par l’utilisateur";
/// Un tour natif OpenCode abandonné.
const INTERRUPTED_NATIVE: &str = "tour natif OpenCode interrompu";
/// Méthode hôte du courtier de secrets.
const SERVICE_METHOD: &str = "secret.call";
/// Pièces jointes de termorcharness : 20 fichiers et 64 Mio décodés par message.
const ATTACHMENTS_FILES: usize = 20;
const ATTACHMENTS_BYTES: usize = 64 * 1024 * 1024;

/// Un sous-agent simulé : un moteur nu ou un agent déclaré, sa consigne, ses cellules, son rapport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockSubAgent {
    pub engine: String,
    pub agent: Option<String>,
    pub title: String,
    pub prompt: String,
    pub cells: Vec<(String, String)>,
    pub message: Option<String>,
    pub report: String,
    pub ok: bool,
}

fn agent_block(agent_id: &str, step: &str) -> Block {
    Block::Agent { agent_id: agent_id.into(), step: step.into(), engine: None, agent: None, title: None, text: None, ok: None }
}

/// Les blocs `agent` d'un appel `delegate` : ids `<appel>-N`, tous les départs d'abord, puis
/// leurs étapes entremêlées, chacun jusqu'à `finished`.
pub fn delegate_blocks(call_id: &str, agents: &[MockSubAgent]) -> Vec<Block> {
    let lanes: Vec<Vec<Block>> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let id = format!("{call_id}-{}", i + 1);
            let mut steps = Vec::new();
            for (code, output) in &a.cells {
                let mut b = agent_block(&id, "cell");
                if let Block::Agent { text, .. } = &mut b {
                    *text = Some(code.clone());
                }
                steps.push(b);
                if !output.is_empty() {
                    let mut b = agent_block(&id, "output");
                    if let Block::Agent { text, .. } = &mut b {
                        *text = Some(output.clone());
                    }
                    steps.push(b);
                }
            }
            if let Some(m) = &a.message {
                let mut b = agent_block(&id, "message");
                if let Block::Agent { text, .. } = &mut b {
                    *text = Some(m.clone());
                }
                steps.push(b);
            }
            steps.push(Block::Agent {
                agent_id: id.clone(),
                step: "finished".into(),
                engine: Some(a.engine.clone()),
                agent: a.agent.clone(),
                title: Some(a.title.clone()),
                text: Some(a.report.clone()),
                ok: Some(a.ok),
            });
            steps
        })
        .collect();
    let mut out: Vec<Block> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| Block::Agent {
            agent_id: format!("{call_id}-{}", i + 1),
            step: "started".into(),
            engine: Some(a.engine.clone()),
            agent: a.agent.clone(),
            title: Some(a.title.clone()),
            text: Some(a.prompt.clone()),
            ok: None,
        })
        .collect();
    let longest = lanes.iter().map(Vec::len).max().unwrap_or(0);
    for k in 0..longest {
        for lane in &lanes {
            if let Some(b) = lane.get(k) {
                out.push(b.clone());
            }
        }
    }
    out
}

/// L'entrée d'un `delegate` : un agent déclaré par son nom, sinon un moteur nu.
fn delegate_input(agents: &[MockSubAgent]) -> Value {
    let list: Vec<Value> = agents
        .iter()
        .map(|a| {
            let mut o = Map::new();
            match &a.agent {
                Some(agent) => o.insert("agent".into(), json!(agent)),
                None => o.insert("engine".into(), json!(a.engine)),
            };
            o.insert("title".into(), json!(a.title));
            o.insert("prompt".into(), json!(a.prompt));
            Value::Object(o)
        })
        .collect();
    json!({ "agents": list })
}

/// Le rapport d'un `delegate` : un bloc par sous-agent ; `error` si tous ont échoué.
pub fn delegate_report(agents: &[MockSubAgent]) -> (String, String) {
    let output = agents
        .iter()
        .map(|a| {
            let who = a.agent.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| a.engine.clone());
            format!("=== {who} · {} ({}) ===\n{}", a.title, if a.ok { "report" } else { "FAILED" }, a.report)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let status = if agents.iter().all(|a| !a.ok) { "error" } else { "ok" };
    (status.into(), output)
}

/// `termorcharness.service(identité, url)` dans une cellule : un appel `secret.call`, toujours sur carte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServiceCall {
    pub identity: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CellStep {
    pub code: String,
    pub output: String,
    pub change: Option<FileChange>,
    pub service: Option<ServiceCall>,
    /// Une écriture d'un chemin protégé, sur carte dans tous les modes (`fs.write`).
    pub asks: Option<String>,
}

fn cell(code: impl Into<String>, output: impl Into<String>) -> CellStep {
    CellStep { code: code.into(), output: output.into(), change: None, service: None, asks: None }
}

/// Ce qu'une étape `goal` change à l'objectif.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct GoalChange {
    pub claim: Option<String>,
    pub status: Option<GoalStatus>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Step {
    Reasoning(String),
    Say { text: String, message: Option<MessageKind> },
    Question,
    Cell(CellStep),
    /// Un appel `delegate` : ses sous-agents travaillent en parallèle, puis leurs rapports lui répondent.
    Delegate(Vec<MockSubAgent>),
    /// Un appel `plan_tasks`, puis un `spawn_task`.
    Plan,
    Spawn,
    /// Le modèle déclare l'objectif atteint (`goal.claimed`) ou bloqué (`goal.status`).
    Goal { kind: &'static str, text: String, change: GoalChange },
}

fn say(text: impl Into<String>, message: Option<MessageKind>) -> Step {
    Step::Say { text: text.into(), message }
}

/// Un tour en cours : où il en est, et ce qu'il attend.
pub(super) struct Run {
    pub id: u64,
    pub steps: Vec<Step>,
    pub at: usize,
    pub timer: Option<u64>,
    /// Carte en attente ; `cell` : la cellule qu'elle garde, ou celle qui tourne encore.
    pub card: Option<Card>,
    pub question: Option<QuestionRequest>,
    pub cell: Option<CellStep>,
    /// `tool_use` émis sans `tool_result`.
    pub pending_tool: Option<String>,
    pub grant_turn: bool,
    /// La consigne parle d'approbation : en Auto aussi, chaque cellule en demande une.
    pub confirm: bool,
    /// La carte `secret.call` de la cellule en cours a été posée ; `Some(Some(x))` : sa réponse.
    pub service: Option<Option<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Checkpoint {
    pub turn: i64,
    pub commit: String,
    pub seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Admitted {
    pub seq: i64,
    pub key_digest: String,
    pub request: String,
    pub consigne: String,
    pub attachments: usize,
}

pub(super) struct GoalRec {
    pub state: GoalState,
    pub scenario: GoalScenario,
    pub wrap_up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkerLink {
    pub coordinator: String,
    pub title: String,
    pub plan: Option<String>,
    pub node: Option<String>,
    pub fail: Option<String>,
}

/// Le plan simulé d'un coordinateur, son journal et son assemblage.
pub(super) struct MissionRec {
    pub plan: String,
    pub automatic: bool,
    pub nodes: Vec<MockNode>,
    pub started: HashSet<String>,
    /// Le commit accepté de chaque tâche finie.
    pub accepted: HashMap<String, String>,
    pub events: Vec<JournalEvent>,
    pub proposed: Option<(Value, Vec<FileChange>)>,
    pub materialized: bool,
    pub lose: bool,
}

pub(super) struct TaskRecord {
    /// US90 · l'origine du message en cours d'admission, posée par la requête et prise par la
    /// ligne utilisateur qu'il produit (message, `/goal`), jamais par un tour automatique.
    pub said_origin: Option<MessageOrigin>,
    pub view: TaskView,
    pub repo: MockRepo,
    pub mode: PermissionMode,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub placement: Placement,
    pub turn: i64,
    pub transcript: Vec<Entry>,
    pub changes: Changes,
    pub run: Option<Run>,
    pub grant_task: bool,
    pub checkpoints: Vec<Checkpoint>,
    pub snapshots: IndexMap<String, Vec<FileChange>>,
    pub dirty: Option<String>,
    pub admitted: Vec<Admitted>,
    pub context: Vec<JournalEvent>,
    pub delivered: Vec<JournalEvent>,
    pub base_at: HashMap<String, String>,
    pub goal: Option<GoalRec>,
    pub workers: bool,
    pub worker: Option<WorkerLink>,
    pub spawned: u32,
    pub mission: Option<MissionRec>,
}

/// Une connexion en cours (`harness_login`), jusqu'à sa fin.
pub(super) struct LoginRec {
    pub id: u64,
    pub engine: String,
    pub account: String,
    pub url: Option<String>,
    pub email: Option<String>,
    pub tx: Option<oneshot::Sender<R<Value>>>,
}

pub(super) struct Installing {
    pub timer: u64,
    pub tx: Option<oneshot::Sender<R<Value>>>,
}

/// Ce que la fenêtre a changé d'une instance implicite ou d'un compte.
#[derive(Debug, Clone, Default)]
pub(super) struct InstanceOverride {
    pub label: Option<String>,
    pub enabled: Option<bool>,
}

/// Le budget partagé d'un coordinateur.
#[derive(Debug, Clone)]
pub(super) struct PoolRec {
    pub tokens: Option<u64>,
    pub usd: Option<f64>,
    pub known_tokens: u64,
    pub known_usd: f64,
    pub tokens_complete: bool,
    pub usd_complete: bool,
    pub early_stop: Option<String>,
    pub warned: Vec<&'static str>,
}

impl PoolRec {
    pub fn empty() -> Self {
        Self {
            tokens: None,
            usd: None,
            known_tokens: 0,
            known_usd: 0.0,
            tokens_complete: true,
            usd_complete: true,
            early_stop: None,
            warned: vec![],
        }
    }

    pub fn view(&self) -> PoolView {
        PoolView {
            tokens: self.tokens,
            usd: self.usd,
            known_tokens: self.known_tokens,
            known_usd: self.known_usd,
            tokens_complete: self.tokens_complete,
            usd_complete: self.usd_complete,
        }
    }
}

/// `Crossing::describe`, pour l'utilisateur.
fn describe_crossing(tokens: bool, used: f64, budget: f64) -> String {
    if tokens {
        format!("{} jetons utilisés pour un budget de {}", used.floor() as i64, budget.floor() as i64)
    } else {
        format!("{used:.2} $ (coût API équivalent) pour un budget de {budget:.2} $")
    }
}

/// Ce qui refuse un nouveau tour sous ce budget, ou `None`.
fn pool_refusal(pool: &PoolRec) -> Option<String> {
    if let Some(stop) = &pool.early_stop {
        return Some(stop.clone());
    }
    if let Some(t) = pool.tokens.filter(|t| pool.known_tokens >= *t) {
        return Some(format!("Shared budget: {}", describe_crossing(true, pool.known_tokens as f64, t as f64)));
    }
    if let Some(u) = pool.usd.filter(|u| pool.known_usd >= *u) {
        return Some(format!("Shared budget: {}", describe_crossing(false, pool.known_usd, u)));
    }
    if pool.tokens.is_some() && !pool.tokens_complete {
        return Some("Budget partagé : consommation de jetons incomplète".into());
    }
    if pool.usd.is_some() && !pool.usd_complete {
        return Some("Budget partagé : coût incomplet".into());
    }
    None
}

/// Part d'un plafond à laquelle le harness journalise un avertissement.
const WARNING_RATIO: f64 = 0.8;

/// Ce qu'une étape fait en fin de flux (`stream`).
#[derive(Clone)]
enum Then {
    Reasoning(String),
    Say(String, Option<MessageKind>),
}

/// Les champs d'un tour, lus d'un `harness_start`, `harness_send` ou `harness_resume`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Turn {
    #[serde(default)]
    pub consigne: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

pub(super) fn parse<T: DeserializeOwned>(v: &Value) -> R<T> {
    serde_json::from_value(v.clone()).map_err(|e| format!("paramètres invalides : {e}"))
}

pub(super) fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn to_map<T: serde::Serialize>(v: &T) -> Map<String, Value> {
    match to_value(v) {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// Le nom qu'écrit le harness (attachments.rs `safe_name`), approché.
fn safe_name(name: &str) -> String {
    let last = name.rsplit(['\\', '/']).next().unwrap_or_default();
    let replaced: String = last
        .chars()
        .map(|c| if (c as u32) < 0x20 || "<>:\"|?*~".contains(c) { '_' } else { c })
        .collect();
    let trimmed = replaced.trim_matches(|c| c == ' ' || c == '.');
    let units: Vec<u16> = trimmed.encode_utf16().collect();
    let kept = if units.len() > 120 { String::from_utf16_lossy(&units[units.len() - 120..]) } else { trimmed.to_string() };
    if kept.is_empty() { "fichier".into() } else { kept }
}

/// Lignes d'un hunk plausible selon le langage du fichier.
fn hunk_template(path: &str, kw: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if path.ends_with(".rs") {
        return (
            s(&["    pub fn send(&self, update: Update) {", "        let mut channel = lock(&self.channel);"]),
            s(&["        if let Some(open) = channel.as_ref() {"]),
            vec![
                tr_format!("        // {kw}: drop a closed channel on the first failure.", "        // {kw} : un canal fermé est oublié au premier échec."),
                "        if let Some(open) = channel.as_ref().filter(|_| !self.closed()) {".into(),
            ],
        );
    }
    if path.ends_with(".py") {
        return (
            s(&["@router.get(\"/factures/{facture_id}\")", "def lire_facture(facture_id: int, db: Session = Depends(get_db)):"]),
            s(&["    return db.query(Facture).get(facture_id)"]),
            vec![
                format!("    facture = db.get(Facture, facture_id)  # {kw}"),
                "    if facture is None:".into(),
                "        raise HTTPException(status_code=404, detail=\"facture introuvable\")".into(),
                "    return facture".into(),
            ],
        );
    }
    (
        s(&["export function visibleSessions(state: AgentsState) {", "  const { sessions, filter } = state;"]),
        s(&["  return sessions;"]),
        vec![
            tr_format!("  // {kw}: hide closed sessions.", "  // {kw} : on masque les sessions fermées."),
            "  return sessions.filter((s) => s.status !== \"closed\" && matches(s, filter));".into(),
        ],
    )
}

/// Un `FileChange` d'un hunk, à partir de la ligne `from`.
pub(super) fn make_change(path: &str, kw: &str, from: i64) -> FileChange {
    let (ctx, del, add) = hunk_template(path, kw);
    let mut lines = Vec::new();
    let (mut a, mut b) = (from, from);
    for text in ctx {
        lines.push(DiffLine { a: Some(a), b: Some(b), kind: DiffKind::Context, text });
        a += 1;
        b += 1;
    }
    for text in &del {
        lines.push(DiffLine { a: Some(a), b: None, kind: DiffKind::Del, text: text.clone() });
        a += 1;
    }
    for text in &add {
        lines.push(DiffLine { a: None, b: Some(b), kind: DiffKind::Add, text: text.clone() });
        b += 1;
    }
    lines.push(DiffLine { a: Some(a), b: Some(b), kind: DiffKind::Context, text: "}".into() });
    FileChange { old_path: None, path: path.into(), status: FileStatus::M, add: add.len() as u32, del: del.len() as u32, binary: false, lines }
}

/// L'état entier du harness simulé, sous un seul verrou.
pub(super) struct State {
    pub rng: Mulberry32,
    pub speed: f64,
    pub instant: bool,
    pub live: bool,
    /// Le prochain tour ouvert demande une approbation par cellule (voir `Run::confirm`).
    pub confirm_next: bool,
    pub tasks: IndexMap<String, TaskRecord>,
    pub timers: BTreeMap<u64, Timer>,
    next_timer: u64,
    next_id: u64,
    pub seq: i64,
    pub cards: u64,
    pub clock: i64,
    now: Option<fn() -> i64>,
    /// Le journal général simulé (`harness_journal` sans type, ou `permission.decided`).
    pub facts: VecDeque<JournalEvent>,
    fact_seq: i64,
    pub started: bool,
    pub books: IndexMap<String, Vec<AccountRec>>,
    pub programs: IndexMap<String, EngineMaintenance>,
    pub logins: HashMap<String, LoginRec>,
    pub installing: Option<Installing>,
    pub api_instances: Vec<ApiInstanceRec>,
    pub overrides: HashMap<String, InstanceOverride>,
    pub removed_instances: HashSet<String>,
    pub mcp_user: Vec<McpUserRec>,
    pub projects: Vec<ProjectRec>,
    pub memory: super::memory::Memory,
    pub extensions: super::extensions::Extensions,
    pub policy: Option<super::policy::Policy>,
    pub flags_file: BTreeMap<String, bool>,
    pub flags_env: BTreeMap<String, bool>,
    pub flags_applied: HashMap<String, (bool, FlagSource)>,
    pub on_flags_file: Option<super::FlagsFileHook>,
    pub pools: HashMap<String, PoolRec>,
    pub limits: HashMap<String, u32>,
    pub fallbacks_file: Option<BTreeMap<String, Vec<String>>>,
    pub schedules_file: Option<Vec<ScheduleEntry>>,
    pub schedule_runs: ScheduleRuns,
    pub identities_file: Option<Vec<SecretIdentityEntry>>,
    pub stored_secrets: HashSet<String>,
    pub unknown_methods: HashSet<String>,
    /// `engineSwitchProtocol` 1 : `harness_send` change le moteur d'une session ouverte.
    pub engine_switch: bool,
    /// Le `rpcProtocol` annoncé (voir [`super::MockOptions::rpc_protocol`]).
    pub rpc_protocol: Option<u32>,
    /// Le guidage annoncé (voir [`super::MockOptions::steering`]) ; `None` : ni annoncé ni servi.
    pub steering: Option<super::steering::MockSteering>,
    /// Les consignes de guidage reçues, dans l'ordre.
    pub steered: Vec<super::steering::Steered>,
    /// `planDecisionProtocol` 1 (voir [`super::MockOptions::plan_decision`]).
    pub plan_decision: bool,
    /// La réduction annoncée (voir [`super::MockOptions::compaction`]) ; `None` : ni annoncée ni servie.
    pub compaction: Option<super::compact::MockCompaction>,
    /// Les sessions réduites, dans l'ordre.
    pub compacted: Vec<String>,
    /// L'édition du sommet annoncée (voir [`super::MockOptions::turn_edit`]) ; `None` : ni annoncée ni servie.
    pub turn_edit: Option<super::history::MockTurnEdit>,
    /// `messageOriginProtocol` 1 (voir [`super::MockOptions::message_origin`]).
    pub message_origin: bool,
    /// Les tours retirés de chaque tâche, le dernier en fin de liste.
    pub undone: HashMap<String, Vec<super::history::Undone>>,
    /// Les effets d'édition produits, dans l'ordre.
    pub turn_edits: Vec<super::history::TurnEdited>,
    pub opencode: OpenCodeRecord,
    /// Les updates émises, livrées aux abonnés une fois le verrou rendu.
    pub outbox: Vec<Update>,
    pub disposed: bool,
}

/// `TERMORCHARNESS_FLAGS` : `nom=on`, `nom=off`, un nom seul vaut on, séparés par des virgules.
pub fn parse_flags_env(env: &str) -> R<BTreeMap<String, bool>> {
    parse_flags_for(env, None)
}

fn parse_flags_for(env: &str, rpc: Option<u32>) -> R<BTreeMap<String, bool>> {
    let variable = crate::settings::flags::flags_env(rpc);
    let mut out = BTreeMap::new();
    for item in env.split(',').filter(|s| !s.trim().is_empty()) {
        let (name, value) = match item.split_once('=') {
            Some((n, v)) => (n.trim(), v.trim()),
            None => (item.trim(), "on"),
        };
        if super::flags::flag_spec(name).is_none() {
            return Err(format!("{variable} : {}", unknown_flag(name)));
        }
        match value {
            "on" | "true" | "1" => out.insert(name.into(), true),
            "off" | "false" | "0" => out.insert(name.into(), false),
            _ => {
                return Err(format!("{variable} : flag {name} : valeur {value} invalide (on, off, true, false, 1, 0)"));
            }
        };
    }
    Ok(out)
}

pub(super) fn unknown_flag(name: &str) -> String {
    format!("flag inconnu : {name} (voir les drapeaux dans Réglages)")
}

/// `flags.json` : un nom inconnu est une erreur (flags.rs, `read_file`).
fn parse_flags_file(file: &BTreeMap<String, bool>) -> R<BTreeMap<String, bool>> {
    for name in file.keys() {
        if super::flags::flag_spec(name).is_none() {
            return Err(format!("{DATA_DIR}\\flags.json : {}", unknown_flag(name)));
        }
    }
    Ok(file.clone())
}

impl State {
    /// Le nom sous lequel le harness simulé écrit ses valeurs : orcharness à partir du protocole
    /// 4, termorcharness avant (protocole 2, ou rien d'annoncé).
    pub fn harness_name(&self) -> &'static str {
        if self.rpc_protocol.is_some_and(|p| p >= 4) { "orcharness" } else { "termorcharness" }
    }

    pub fn new(options: &super::MockOptions, now: Option<fn() -> i64>) -> R<Self> {
        let fixtures = options.fixtures;
        let epoch = now.map_or(EPOCH, |read| read());
        let flags_file = parse_flags_file(options.flags_file.as_ref().unwrap_or(&BTreeMap::new()))?;
        let flags_env = parse_flags_for(options.flags_env.as_deref().unwrap_or(""), options.rpc_protocol)?;
        let mut flags_applied = HashMap::new();
        for spec in FLAG_SPECS {
            let applied = match (flags_env.get(spec.name), flags_file.get(spec.name)) {
                (Some(on), _) => (*on, FlagSource::Env),
                (None, Some(on)) => (*on, FlagSource::File),
                (None, None) => (spec.default, FlagSource::Default),
            };
            flags_applied.insert(spec.name.to_string(), applied);
        }
        let mut state = State {
            rng: Mulberry32::new(options.seed.unwrap_or(42) as u32),
            speed: options.speed.max(0.01),
            instant: options.instant,
            live: options.live,
            confirm_next: false,
            tasks: IndexMap::new(),
            timers: BTreeMap::new(),
            next_timer: 0,
            next_id: 0,
            seq: 0,
            cards: 0,
            clock: epoch,
            now,
            facts: VecDeque::new(),
            fact_seq: 0,
            started: false,
            books: account_fixtures_for(epoch, options.accounts),
            programs: program_fixtures(),
            logins: HashMap::new(),
            installing: None,
            api_instances: if fixtures { api_instance_fixtures(epoch) } else { vec![] },
            overrides: HashMap::new(),
            removed_instances: HashSet::new(),
            mcp_user: if fixtures { mcp_user_fixtures() } else { vec![] },
            projects: if fixtures { project_fixtures(epoch) } else { vec![] },
            memory: Default::default(),
            extensions: Default::default(),
            policy: super::policy::Policy::of(options.policy.clone(), options.policy_file),
            flags_file,
            flags_env,
            flags_applied,
            on_flags_file: options.on_flags_file.clone(),
            pools: HashMap::new(),
            limits: HashMap::new(),
            fallbacks_file: None,
            schedules_file: None,
            schedule_runs: ScheduleRuns::new(),
            identities_file: None,
            stored_secrets: HashSet::new(),
            unknown_methods: options.unknown_methods.iter().cloned().collect(),
            engine_switch: !options.no_engine_switch,
            rpc_protocol: options.rpc_protocol,
            steering: options.steering.clone(),
            steered: vec![],
            plan_decision: options.plan_decision,
            compaction: options.compaction,
            compacted: vec![],
            turn_edit: options.turn_edit,
            message_origin: options.message_origin,
            undone: HashMap::new(),
            turn_edits: vec![],
            opencode: default_open_code(),
            outbox: vec![],
            disposed: false,
        };
        if fixtures {
            for (engine, limit) in LIMITS_FIXTURE {
                state.limits.insert(engine.into(), limit);
            }
            state.fallbacks_file = Some(fallbacks_fixture());
            let (entries, runs) = schedules_fixture(epoch);
            state.schedules_file = Some(entries);
            state.schedule_runs = runs;
            let (identities, stored) = identities_fixture();
            state.identities_file = Some(identities);
            state.stored_secrets.extend(stored);
            state.load_fixtures();
            if options.memory {
                state.memory_demo();
            }
            if options.extensions {
                state.extensions_on();
            }
        }
        Ok(state)
    }

    // ---------- minuteries ----------

    /// Un appel peut suivre plusieurs heures d'inactivité. En temps réel, deux délais en
    /// parallèle ne s'additionnent pas et une correction d'horloge ne réordonne pas le journal.
    pub fn advance_clock(&mut self, delay_ms: i64) {
        self.clock = match self.now {
            Some(read) => self.clock.max(read()),
            None => self.clock + delay_ms,
        };
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Programme `job` dans `ms` (virtuels) ; rend l'id de la minuterie.
    pub fn schedule(&mut self, ms: i64, job: impl FnOnce(&mut State, u64) + Send + 'static) -> u64 {
        self.next_timer += 1;
        let id = self.next_timer;
        let due = if self.instant {
            None
        } else {
            Some(Instant::now() + std::time::Duration::from_secs_f64((ms as f64 / self.speed).max(0.0) / 1000.0))
        };
        self.timers.insert(id, Timer { due, job: Box::new(move |s: &mut State| job(s, id)) });
        id
    }

    pub fn cancel(&mut self, timer: Option<u64>) {
        if let Some(t) = timer {
            self.timers.remove(&t);
        }
    }

    /// Une minuterie des réglages (hors tour).
    pub fn after(&mut self, ms: i64, job: impl FnOnce(&mut State) + Send + 'static) -> u64 {
        self.schedule(ms, move |s, _| {
            s.advance_clock(ms);
            job(s);
        })
    }

    /// Programme `job` pour le tour en cours de `id` ; rien ne part si le tour a été arrêté entre-temps.
    pub fn later(&mut self, id: &str, ms: i64, job: impl FnOnce(&mut State) + Send + 'static) {
        let Some(run_id) = self.tasks.get(id).and_then(|r| r.run.as_ref()).map(|r| r.id) else { return };
        let task = id.to_string();
        let timer = self.schedule(ms, move |s, timer| {
            let Some(run) = s.tasks.get_mut(&task).and_then(|r| r.run.as_mut()).filter(|r| r.id == run_id) else { return };
            if run.timer == Some(timer) {
                run.timer = None;
            }
            s.advance_clock(ms);
            job(s);
        });
        if let Some(run) = self.run_mut(id) {
            run.timer = Some(timer);
        }
    }

    pub fn run_mut(&mut self, id: &str) -> Option<&mut Run> {
        self.tasks.get_mut(id).and_then(|r| r.run.as_mut())
    }

    // ---------- aléa ----------

    pub fn hex(&mut self, n: usize) -> String {
        (0..n).map(|_| format!("{:x}", self.rng.below(16))).collect()
    }

    pub fn base36(&mut self, n: usize) -> String {
        const ABC: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        (0..n).map(|_| ABC[self.rng.below(36)] as char).collect()
    }

    pub fn base62(&mut self, n: usize) -> String {
        const ABC: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        (0..n).map(|_| ABC[self.rng.below(62)] as char).collect()
    }

    // ---------- émission ----------

    pub fn emit(&mut self, update: Update) {
        self.journal_of(&update);
        self.outbox.push(update);
    }

    /// Un événement du journal général simulé ; les plus anciens partent au-delà de 5000.
    pub fn fact(&mut self, task_id: &str, turn: Option<i64>, kind: &str, payload: Map<String, Value>) {
        self.fact_seq += 1;
        self.facts.push_back(JournalEvent {
            seq: self.fact_seq,
            ts_ms: self.clock,
            task_id: task_id.into(),
            turn,
            kind: kind.into(),
            payload,
        });
        if self.facts.len() > 5000 {
            self.facts.pop_front();
        }
    }

    /// Ce qu'une update émise aurait écrit au journal.
    fn journal_of(&mut self, u: &Update) {
        match u {
            Update::Card { card } => self.fact(&card.task_id, Some(card.turn), "permission.card", to_map(card)),
            Update::Question { question } => self.fact(&question.task_id, Some(i64::from(question.turn)), "question.asked", to_map(question)),
            Update::Status { task_id, state, error } => {
                let rec = self.tasks.get(task_id);
                let turn = rec.map(|r| r.turn).filter(|t| *t != 0);
                if *state == TaskState::Idle && error.is_none() {
                    let checkpoint = rec.map(|r| r.changes.checkpoint.clone().unwrap_or_else(|| r.repo.base.clone())).unwrap_or_default();
                    self.fact(task_id, turn, "turn.finished", to_map(&json!({ "checkpoint": checkpoint })));
                } else if matches!(state, TaskState::Idle | TaskState::Failed) && error.is_some() {
                    self.fact(task_id, turn, "turn.failed", to_map(&json!({ "error": error })));
                } else if *state == TaskState::Closed {
                    self.fact(task_id, turn, "task.closed", Map::new());
                }
            }
            Update::Entries { task_id, entries, .. } => {
                for entry in entries {
                    for block in &entry.content {
                        let turn = entry.turn;
                        match block {
                            Block::Text { text } => {
                                if entry.role == Role::User {
                                    self.fact(task_id, turn, "turn.started", to_map(&json!({ "consigne": text })));
                                } else {
                                    self.fact(task_id, turn, "engine.message", to_map(&json!({ "text": text })));
                                }
                            }
                            Block::ToolUse { name, input, .. } => {
                                self.fact(task_id, turn, "tool.requested", to_map(&json!({ "name": name, "input": input })))
                            }
                            Block::ToolResult { status, error, .. } => {
                                let mut p = Map::new();
                                p.insert("status".into(), json!(status));
                                if let Some(e) = error.as_ref().filter(|e| !e.is_empty()) {
                                    p.insert("error".into(), json!(e));
                                }
                                self.fact(task_id, turn, "kernel.result", p);
                            }
                            Block::Notice { kind, text } => {
                                let mut p = to_map(&json!({ "text": text }));
                                // Comme termorcharness : `task.mode_changed` porte le mode atteint (`to`).
                                if kind == "task.mode_changed"
                                    && let Some(to) = text.strip_prefix("permission mode: ").map(|t| t.split(',').next().unwrap_or(t))
                                {
                                    p.insert("to".into(), json!(to));
                                }
                                self.fact(task_id, turn, kind, p)
                            }
                            Block::Agent { agent_id, step, ok, .. } => {
                                let mut p = Map::new();
                                p.insert("agentId".into(), json!(agent_id));
                                if let Some(ok) = ok {
                                    p.insert("ok".into(), json!(ok));
                                }
                                self.fact(task_id, turn, &format!("agent.{step}"), p);
                            }
                            Block::Plan { text } => self.fact(task_id, turn, "engine.plan", to_map(&json!({ "text": text }))),
                            Block::Reasoning { .. } => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn status(&mut self, id: &str) {
        let Some(rec) = self.tasks.get(id) else { return };
        let update = Update::Status { task_id: id.into(), state: rec.view.state, error: rec.view.error.clone() };
        self.emit(update);
    }

    /// Un événement du journal : un `seq`, une ou plusieurs entrées, un update `entries`.
    pub fn event(&mut self, id: &str, parts: Vec<(Role, Vec<Block>, Option<MessageKind>)>, in_turn: bool) -> Vec<Entry> {
        self.event_from(id, parts, in_turn, None)
    }

    /// [`Self::event`] ; `origin` va sur ses lignes utilisateur seulement (US90).
    pub fn event_from(
        &mut self, id: &str, parts: Vec<(Role, Vec<Block>, Option<MessageKind>)>, in_turn: bool, origin: Option<MessageOrigin>,
    ) -> Vec<Entry> {
        self.seq += 1;
        let seq = self.seq;
        let clock = self.clock;
        let Some(rec) = self.tasks.get_mut(id) else { return vec![] };
        let turn = rec.turn;
        let entries: Vec<Entry> = parts
            .into_iter()
            .map(|(role, content, message)| Entry {
                v: 1,
                seq,
                ts_ms: clock,
                turn: (in_turn && turn > 0).then_some(turn),
                origin: origin.clone().filter(|_| role == Role::User),
                role,
                message,
                content,
            })
            .collect();
        rec.transcript.extend(entries.iter().cloned());
        self.emit(Update::Entries { task_id: id.into(), seq, entries: entries.clone() });
        entries
    }

    pub fn notice(&mut self, id: &str, kind: &str, text: &str, in_turn: bool) {
        self.event(id, vec![(Role::System, vec![Block::Notice { kind: kind.into(), text: text.into() }], None)], in_turn);
    }

    fn delta(&mut self, id: &str, kind: DeltaKind, text: String) {
        self.emit(Update::Delta { task_id: id.into(), kind, text });
    }

    // ---------- validation ----------

    pub fn task(&self, id: &str) -> R<&TaskRecord> {
        self.tasks.get(id).ok_or_else(|| format!("tâche {id} inconnue dans cette fenêtre de l'app"))
    }

    pub fn task_mut(&mut self, id: &str) -> R<&mut TaskRecord> {
        self.tasks.get_mut(id).ok_or_else(|| format!("tâche {id} inconnue dans cette fenêtre de l'app"))
    }

    /// Un moteur nommé par la fenêtre (`EngineChoice::parse`).
    pub fn driver(&self, id: &str) -> R<EngineDescriptor> {
        let engines = engines();
        engines.iter().find(|e| e.id == id).cloned().ok_or_else(|| {
            format!("moteur {id} non branché au harness ({})", engines.iter().map(|e| e.id.as_str()).collect::<Vec<_>>().join(" ou "))
        })
    }

    /// Le moteur qu'un appel nomme : le registre, plus le moteur déclaratif tant que son drapeau
    /// est allumé sur la machine (lu maintenant).
    pub fn named(&self, id: &str) -> R<EngineDescriptor> {
        if id == DECLARATIVE_DRIVER && self.flag_now("providers.declarative") {
            return Ok(declarative_engine());
        }
        self.driver(id)
    }

    /// Un drapeau tel que la machine le dit maintenant (`flags.json`, `TERMORCHARNESS_FLAGS`).
    pub fn flag_now(&self, name: &str) -> bool {
        if let Some(on) = self.flags_env.get(name) {
            return *on;
        }
        if let Some(on) = self.flags_file.get(name) {
            return *on;
        }
        super::flags::flag_spec(name).is_some_and(|s| s.default)
    }

    /// Un drapeau tel que le harness simulé l'a lu à son ouverture.
    pub fn flag_on(&self, name: &str) -> bool {
        self.flags_applied.get(name).is_some_and(|(on, _)| *on)
    }

    fn check_turn(turn: &Turn) -> R<()> {
        if turn.consigne.trim().is_empty() && turn.attachments.is_empty() {
            return Err("la consigne est vide".into());
        }
        if js_len(&turn.consigne) > 64 * 1024 {
            return Err("la consigne dépasse 64 Kio".into());
        }
        if turn.attachments.len() > ATTACHMENTS_FILES {
            return Err(format!("{ATTACHMENTS_FILES} pièces jointes au plus par message"));
        }
        let mut total = 0;
        for a in &turn.attachments {
            let bytes = data_url_bytes(&a.content).ok_or_else(|| format!("pièce jointe illisible : {}", a.name))?;
            total += bytes;
            if total > ATTACHMENTS_BYTES {
                return Err(format!("les pièces jointes dépassent {} Mio", ATTACHMENTS_BYTES / (1024 * 1024)));
            }
        }
        Ok(())
    }

    /// Un modèle hors du catalogue du moteur, ou un effort que le modèle ne propose pas, est refusé.
    pub(super) fn check_choice(&self, engine: &str, turn: &Turn, instance: Option<&str>) -> R<()> {
        let Some(model) = turn.model.as_deref().filter(|m| !m.is_empty()) else { return Ok(()) };
        let declared = if engine == DECLARATIVE_DRIVER {
            self.api_instances.iter().find(|r| Some(r.id.as_str()) == instance)
        } else {
            None
        };
        if engine == DECLARATIVE_DRIVER && declared.and_then(|d| d.models.as_ref()).is_none() {
            return Ok(());
        }
        let catalog = match declared {
            Some(d) => d.models.iter().flatten().map(|m| declared_model_info(&d.label, m)).collect(),
            None => models(engine).unwrap_or_default(),
        };
        let info = catalog.iter().find(|m| m.id == model).ok_or_else(|| format!("modèle inconnu pour {engine} : {model}"))?;
        if let Some(effort) = turn.effort.as_deref().filter(|e| !e.is_empty()) {
            if !info.efforts.iter().any(|e| e == effort) {
                return Err(format!("effort non proposé par {model} : {effort}"));
            }
        }
        Ok(())
    }

    /// Le dépôt fictif à ce chemin, ou un dépôt générique pour un autre dossier.
    fn repo_at(&mut self, path: &str) -> R<MockRepo> {
        if path.trim().is_empty() {
            return Err("le dossier doit être un chemin absolu : ".into());
        }
        let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
        if let Some(known) = mock_repos().into_iter().find(|r| norm(&r.path) == norm(path)) {
            return Ok(known);
        }
        let cleaned = path.replace('\\', "/");
        let name = cleaned.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("projet").to_string();
        Ok(MockRepo {
            path: path.into(),
            name,
            base: self.hex(12),
            files: vec!["src/index.ts".into(), "src/lib.ts".into()],
            test: "bun test".into(),
        })
    }

    // ---------- tâches ----------

    pub fn create(&mut self, task_id: &str, repo: MockRepo, engine_id: &str, mode: PermissionMode, placement: Placement) -> R<()> {
        let engine = self.named(engine_id)?;
        let view = TaskView {
            task_id: task_id.into(),
            repo: repo.path.clone(),
            engine: engine.id.clone(),
            account: (engine.id == "claude").then(|| "default".to_string()),
            instance: engine.id.clone(),
            isolation: Some(engine.isolation),
            state: TaskState::Idle,
            error: None,
        };
        let changes = Changes {
            roots: None,
            state: ChangesState::Ready,
            repo: repo.path.clone(),
            base: repo.base.clone(),
            checkpoint: None,
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: vec![],
            truncated: false,
        };
        let dirty = (repo.name == "atelier-api").then(|| "app/models.py".to_string());
        let payload = to_map(&json!({ "repo": repo.path, "base": repo.base, "inPlace": placement == Placement::Folder, "permissionMode": mode.as_str() }));
        self.tasks.insert(
            task_id.into(),
            TaskRecord {
                said_origin: None,
                view,
                repo,
                mode,
                model: None,
                effort: None,
                placement,
                turn: 0,
                transcript: vec![],
                changes,
                run: None,
                grant_task: false,
                checkpoints: vec![],
                snapshots: IndexMap::new(),
                dirty,
                admitted: vec![],
                context: vec![],
                delivered: vec![],
                base_at: HashMap::new(),
                goal: None,
                workers: false,
                worker: None,
                spawned: 0,
                mission: None,
            },
        );
        self.fact(task_id, None, "task.created", payload);
        Ok(())
    }

    fn new_run(&mut self, steps: Vec<Step>) -> Run {
        Run {
            id: self.new_id(),
            steps,
            at: 0,
            timer: None,
            card: None,
            question: None,
            cell: None,
            pending_tool: None,
            grant_turn: false,
            confirm: false,
            service: None,
        }
    }

    pub fn start(&mut self, params: &Value) -> R<Value> {
        let (origin, params) = self.take_origin(params)?;
        let params = &params;
        let call: StartCall = parse(params)?;
        let turn: Turn = parse(params)?;
        if !is_task_id(&call.task_id) {
            return Err(invalid_task_id(&call.task_id));
        }
        if self.tasks.contains_key(&call.task_id) {
            return Err(format!("la tâche {} existe déjà", call.task_id));
        }
        let declarative = self.named(&call.engine)?.id == DECLARATIVE_DRIVER;
        Self::check_turn(&turn)?;
        let instance_asked = call.instance.clone().filter(|i| !i.is_empty());
        if declarative && instance_asked.is_none() {
            return Err(format!("instance {DECLARATIVE_DRIVER} inconnue sur cette machine"));
        }
        let instance = match &instance_asked {
            Some(i) => Some(self.ready_instance(&call.engine, i)?),
            None => None,
        };
        if declarative {
            self.check_choice(&call.engine, &turn, instance.as_deref())?;
        }
        let account = call.account.clone().filter(|a| !a.is_empty() && a != "default" && instance_asked.is_none());
        if let Some(account) = &account {
            self.known_account(&self.named(&call.engine)?, account)?;
        }
        let repo = self.repo_at(&call.repo)?;
        let id = call.task_id.clone();
        self.create(&id, repo, &call.engine, call.permission_mode, call.placement)?;
        if let (Some(i), Ok(rec)) = (&instance, self.task_mut(&id)) {
            rec.view.instance = i.clone();
        }
        if let (Some(account), Ok(rec)) = (&account, self.task_mut(&id)) {
            rec.view.account = Some(account.clone());
            rec.view.instance = format!("{}-{account}", call.engine);
        }
        if !declarative {
            self.check_choice(&call.engine, &turn, None)?;
        }
        let rec = self.task_mut(&id)?;
        rec.model = call.model.clone();
        rec.effort = call.effort.clone();
        let engine = rec.view.engine.clone();
        // Comme termorcharness : le modèle que le moteur prend est au journal.
        if let Some(model) = &call.model {
            let payload = to_map(&json!({ "engine": engine, "model": model, "effort": call.effort, "fast": call.fast }));
            self.fact(&id, None, "task.model_selected", payload);
        }
        let rec = self.task_mut(&id)?;
        rec.workers = call.workers == Some(true) && rec.placement == Placement::Worktree;
        rec.view.state = TaskState::Starting;
        self.status(&id);
        if declarative && !self.flag_on("providers.declarative") {
            self.fail_at_start(
                &id,
                &turn.consigne,
                &format!(
                    "{} pour ce harness (activé depuis son ouverture ? relance termorcharness)",
                    super::machine::DECLARATIVE_OFF
                ),
            );
            return Ok(to_value(&self.task(&id)?.view));
        }
        let prompt = self.prompt(&turn);
        self.task_mut(&id)?.said_origin = origin;
        self.open_or_goal(&id, &turn.consigne, true, prompt);
        let mut view = to_value(&self.task(&id)?.view);
        // Comme un hôte à jour : la session hors ligne est confirmée.
        if params["offline"] == true {
            view["offline"] = json!(true);
        }
        Ok(view)
    }

    pub fn send(&mut self, params: &Value) -> R<Value> {
        let (origin, params) = self.take_origin(params)?;
        let params = &params;
        let call: SendCall = parse(params)?;
        let turn: Turn = parse(params)?;
        let id = call.task_id.clone();
        self.task(&id)?;
        let key = match &turn.idempotency_key {
            None => None,
            Some(_) => match self.keyed(&id, "harness_send", params, &turn)? {
                None => return Ok(Value::Null),
                Some(k) => Some(k),
            },
        };
        let rec = self.task(&id)?;
        if matches!(rec.view.state, TaskState::Closed | TaskState::Failed) {
            return Err(format!("tâche {id} fermée : rouvre-la avec harness_resume"));
        }
        // Un autre moteur nommé (`engineSwitchProtocol`) : vérifié avant tout, refusé sans rien admettre.
        let switch = self.send_engine(&id, params)?;
        let rec = self.task(&id)?;
        if rec.run.is_some() {
            return Err("la tâche travaille déjà".into());
        }
        Self::check_turn(&turn)?;
        match &switch {
            // Le modèle nommé est celui du nouveau moteur : il le vérifie en démarrant.
            Some((to, account)) => self.switch_engine(&id, to, account, &turn)?,
            None => {
                let rec = self.task(&id)?;
                let (engine, instance) = (rec.view.engine.clone(), rec.view.instance.clone());
                self.check_choice(&engine, &turn, Some(&instance))?;
            }
        }
        self.apply_choices(&id, &turn);
        if let Some(k) = key {
            self.admit(&id, k, &turn);
        }
        let prompt = self.prompt(&turn);
        self.task_mut(&id)?.said_origin = origin;
        self.open_or_goal(&id, &turn.consigne, false, prompt);
        Ok(Value::Null)
    }

    /// La clé d'idempotence d'un envoi : déjà admise pour la même demande, `None` (doublon) ; pour
    /// une autre, refusée. Sinon ses empreintes, à journaliser à l'admission.
    fn keyed(&self, id: &str, method: &str, params: &Value, turn: &Turn) -> R<Option<(String, String)>> {
        let key = turn.idempotency_key.clone().unwrap_or_default();
        if key.is_empty() || key.len() > 256 {
            return Err("clé d’idempotence invalide : 1 à 256 octets attendus".into());
        }
        let mut rest = params.as_object().cloned().unwrap_or_default();
        rest.remove("idempotencyKey");
        let request = format!("{method}\u{0}{}", serde_json::to_string(&rest).unwrap_or_default());
        let digest = sha256_hex(key.as_bytes());
        let rec = self.task(id)?;
        match rec.admitted.iter().find(|a| a.key_digest == digest) {
            None => Ok(Some((digest, request))),
            Some(found) if found.request != request => Err("la clé d’idempotence a déjà servi pour une autre demande".into()),
            Some(_) => Ok(None),
        }
    }

    /// `turn.queued_by_user` d'un envoi avec clé.
    fn admit(&mut self, id: &str, (key_digest, request): (String, String), turn: &Turn) {
        self.seq += 1;
        let seq = self.seq;
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.admitted.push(Admitted { seq, key_digest, request, consigne: turn.consigne.clone(), attachments: turn.attachments.len() });
        }
    }

    /// Ce que le journal garde du message : la consigne, puis les chemins des fichiers écrits.
    fn prompt(&mut self, turn: &Turn) -> String {
        if turn.attachments.is_empty() {
            return turn.consigne.clone();
        }
        self.seq += 1;
        let batch = format!("{}-{}", self.clock, self.seq);
        let mut taken: Vec<String> = Vec::new();
        let harness = self.harness_name();
        let list = turn
            .attachments
            .iter()
            .map(|a| {
                let name = safe_name(&a.name);
                let mut candidate = name.clone();
                let mut i = 2;
                while taken.contains(&candidate.to_lowercase()) {
                    candidate = format!("{i}-{name}");
                    i += 1;
                }
                taken.push(candidate.to_lowercase());
                format!("- .{harness}-attachments/{batch}/{candidate}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let consigne = turn.consigne.trim_end();
        if consigne.is_empty() {
            format!("Look at the files attached by the user, in the task folder:\n{list}")
        } else {
            format!("{consigne}\n\nFiles attached by the user, in the task folder:\n{list}")
        }
    }

    /// La consigne de démonstration `/question` permet d'essayer les deux modes de réponse
    /// sans lancer d'agent, quelles que soient ses autorisations.
    fn ask_question(&mut self, id: &str) {
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let Some(run) = rec.run.as_mut() else { return };
        let option = |label: &str, description: &str| QuestionOption { label: label.into(), description: description.into() };
        let question = QuestionRequest {
            id: format!("question-{}", run.id),
            task_id: id.into(),
            turn: u32::try_from(rec.turn).expect("tour simulé sur 32 bits"),
            questions: vec![
                Question {
                    id: "scope".into(),
                    header: tr("Scope", "Périmètre").into(),
                    question: tr("Which part would you like to check?", "Quelle partie veux-tu vérifier ?").into(),
                    multi_select: false,
                    options: vec![
                        option("Interface", tr("Screens and interactions", "Les écrans et les interactions")),
                        option(tr("Engine", "Moteur"), tr("Request handling", "Le traitement des demandes")),
                    ],
                },
                Question {
                    id: "checks".into(),
                    header: "Validation".into(),
                    question: tr("Which checks should run?", "Quels contrôles lancer ?").into(),
                    multi_select: true,
                    options: vec![
                        option(tr("Unit tests", "Tests unitaires"), ""),
                        option(tr("Integration", "Intégration"), ""),
                        option(tr("Visual check", "Vérification visuelle"), ""),
                    ],
                },
            ],
        };
        run.question = Some(question.clone());
        self.emit(Update::Question { question });
    }

    fn finish_question(&mut self, id: &str, answered: bool) {
        let Some(question) = self.run_mut(id).and_then(|run| run.question.take()) else { return };
        let kind = if answered { "question.answered" } else { "question.unanswered" };
        self.fact(id, Some(i64::from(question.turn)), kind, to_map(&json!({ "questionId": question.id })));
        self.emit(Update::QuestionClosed { task_id: id.into(), question_id: question.id });
    }

    pub fn answer_question(&mut self, params: &Value) -> R<Value> {
        let call: AnswerQuestion = parse(params)?;
        let question = self.tasks.values()
            .filter_map(|task| task.run.as_ref()?.question.as_ref())
            .find(|q| q.id == call.question_id)
            .ok_or("Question déjà traitée ou inconnue.")?;
        question.validate_answers(&call.answers)?;
        let id = question.task_id.clone();
        let answered = !call.answers.is_empty();
        self.finish_question(&id, answered);
        if let Some(run) = self.run_mut(&id) {
            let reply = if answered {
                tr("I’ve saved your choices for the next steps.", "J’ai noté tes choix pour la suite.")
            } else {
                tr("Question skipped. No checks were run.", "Question passée. Aucun contrôle lancé.")
            };
            run.steps.push(say(reply, Some(MessageKind::Final)));
        }
        self.next(&id);
        Ok(Value::Null)
    }

    /// La carte est la seule source de l'aperçu. Une fois tranchée, il n'est plus accessible.
    pub fn card_payload(&self, params: &Value) -> R<Value> {
        let id = params["cardId"].as_str().ok_or("carte invalide")?;
        let (card, cell) = self.tasks.values().filter_map(|task| {
            let run = task.run.as_ref()?;
            Some((run.card.as_ref()?, run.cell.as_ref()?))
        }).find(|(card, _)| card.id == id).ok_or("carte déjà traitée ou inconnue")?;
        let mut payload = json!({"payload":card.input.to_string(),"truncated":false});
        if card.name == "fs.write" {
            let diff = match cell.asks.as_deref() {
                Some("logo.png") => CardWriteDiff::Binary,
                Some("archives.csv") => CardWriteDiff::Unavailable { truncated: true },
                Some("indisponible.ts") => return Err("échec de lecture simulé".into()),
                Some(PROTECTED_PATH) => CardWriteDiff::Text {
                    diff: "--- before\n+++ after\n@@ -0,0 +1,1 @@\n+name: export\n".into(),
                    truncated: false,
                },
                _ => match &cell.change {
                    Some(file) => {
                        let before = file.lines.len() - file.add as usize;
                        let after = file.lines.len() - file.del as usize;
                        let mut diff = format!("--- before\n+++ after\n@@ -1,{before} +1,{after} @@\n");
                        let truncated = file.path == "extrait.ts";
                        let visible = file.lines.len().saturating_sub(usize::from(truncated));
                        for line in file.lines.iter().take(visible) {
                            diff.push(match line.kind { DiffKind::Add => '+', DiffKind::Del => '-', DiffKind::Context => ' ' });
                            diff.push_str(&line.text);
                            diff.push('\n');
                        }
                        CardWriteDiff::Text { diff, truncated }
                    }
                    None => CardWriteDiff::Unavailable { truncated: false },
                },
            };
            payload["writeDiff"] = to_value(&diff);
        }
        Ok(payload)
    }

    pub fn answer(&mut self, params: &Value) -> R<Value> {
        let card_id = params.get("cardId").and_then(Value::as_str).unwrap_or_default().to_string();
        let decision = params.get("decision").and_then(Value::as_str).unwrap_or_default().to_string();
        let scope = params.get("scope").and_then(Value::as_str).unwrap_or_default().to_string();
        let found = self
            .tasks
            .iter()
            .find(|(_, t)| t.run.as_ref().and_then(|r| r.card.as_ref()).is_some_and(|c| c.id == card_id) && t.run.as_ref().is_some_and(|r| r.cell.is_some()))
            .map(|(id, _)| id.clone());
        let Some(id) = found else { return Err(format!("carte {card_id} déjà traitée ou inconnue")) };
        if decision != "allow" && decision != "deny" {
            return Err(format!("décision inconnue : {decision}"));
        }
        if !params["note"].is_null() && (decision != "deny" || !params["note"].as_str().is_some_and(valid_denial_note)) {
            return Err("Un motif de refus doit contenir de 1 à 2 000 caractères.".into());
        }
        if !["once", "turn", "task"].contains(&scope.as_str()) {
            return Err(format!("portée inconnue : {scope}"));
        }
        let Some(run) = self.run_mut(&id) else { return Err(format!("carte {card_id} déjà traitée ou inconnue")) };
        let (Some(card), Some(cell)) = (run.card.take(), run.cell.take()) else {
            return Err(format!("carte {card_id} déjà traitée ou inconnue"));
        };
        let allowed = decision == "allow";
        let decided = if allowed { json!({ "decision": "allow" }) } else { json!({ "decision": "deny", "reason": "the user refused this request" }) };
        self.fact(
            &id,
            Some(card.turn),
            "permission.decided",
            to_map(&json!({ "cardId": card.id, "by": "human", "decision": decided, "scope": if allowed && card.groupable { scope.as_str() } else { "once" } })),
        );
        self.emit(Update::CardClosed { task_id: id.clone(), card_id: card.id.clone() });
        if card.name == SERVICE_METHOD {
            if let Some(run) = self.run_mut(&id) {
                run.service = Some(Some(allowed));
            }
            let task = id.clone();
            self.later(&id, DELAY_CELL, move |s| s.finish_cell(&task, cell));
            return Ok(Value::Null);
        }
        if allowed {
            if scope == "turn" {
                if let Some(run) = self.run_mut(&id) {
                    run.grant_turn = true;
                }
            }
            if scope == "task" {
                if let Some(rec) = self.tasks.get_mut(&id) {
                    rec.grant_task = true;
                }
            }
            let task = id.clone();
            self.later(&id, DELAY_CELL, move |s| s.finish_cell(&task, cell));
            return Ok(Value::Null);
        }
        // Refus : le résultat de l'outil le dit au modèle, qui conclut sans exécuter.
        self.deny_tool(&id, "the user refused this request");
        if let Some(run) = self.run_mut(&id) {
            run.steps.truncate(run.at);
            run.steps.push(say(
                tr(
                    "I won’t run that cell. Tell me how you’d like to proceed, or switch to Plan mode to review the steps first.",
                    "D'accord, je n'exécute pas cette cellule. Dis-moi comment tu préfères procéder, ou passe en mode Plan pour que je détaille d'abord ce que je ferais.",
                ),
                None,
            ));
        }
        let task = id.clone();
        self.later(&id, DELAY_ENTRY, move |s| s.advance(&task));
        Ok(Value::Null)
    }

    /// `harness_interrupt` : cartes refusées, cellule arrêtée, son résultat `interrupted` au
    /// modèle ; le tour continue. `true` si une cellule tournait.
    pub fn interrupt(&mut self, id: &str) -> R<bool> {
        let rec = self.task(id)?;
        if rec.run.as_ref().is_some_and(|run| run.question.is_some()) {
            self.finish_question(id, false);
            self.next(id);
            return Ok(true);
        }
        if rec.view.isolation == Some(Isolation::Native) {
            if rec.run.is_none() {
                return Ok(false);
            }
            return Ok(self.end_stopped(id, INTERRUPTED_NATIVE, "the user interrupted the task"));
        }
        if rec.run.as_ref().and_then(|r| r.pending_tool.as_ref()).is_none() {
            return Ok(false);
        }
        let timer = self.run_mut(id).and_then(|r| r.timer.take());
        self.cancel(timer);
        let (card, pending) = match self.run_mut(id) {
            Some(run) => {
                run.cell = None;
                run.service = None;
                (run.card.take(), run.pending_tool.clone())
            }
            None => (None, None),
        };
        if let Some(card) = card {
            self.emit(Update::CardClosed { task_id: id.into(), card_id: card.id });
            self.deny_tool(id, "the user interrupted the task");
        } else {
            let tool = pending.unwrap_or_default();
            self.event(
                id,
                vec![(Role::Tool, vec![Block::ToolResult { tool_use_id: tool, status: "interrupted".into(), output: None, error: None, images: None }], None)],
                true,
            );
            if let Some(run) = self.run_mut(id) {
                run.pending_tool = None;
            }
        }
        if let Some(run) = self.run_mut(id) {
            run.steps.truncate(run.at);
            run.steps.push(say(
                tr(
                    "The cell was interrupted. I won’t run it again. Tell me how you’d like to continue.",
                    "La cellule a été interrompue : je ne la relance pas. Dis-moi comment tu veux continuer.",
                ),
                Some(MessageKind::Final),
            ));
        }
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| s.advance(&task));
        Ok(true)
    }

    /// `harness_stop` : la fin du tour admis, puis l'interruption ; la session reste ouverte.
    pub fn stop(&mut self, id: &str) -> R<bool> {
        let rec = self.task(id)?;
        if rec.run.is_none() || rec.view.isolation == Some(Isolation::Native) {
            return self.interrupt(id);
        }
        Ok(self.end_stopped(id, USER_STOP_ERROR, "the user interrupted the task"))
    }

    pub fn close(&mut self, id: &str) -> R<()> {
        if self.task(id)?.view.state == TaskState::Closed {
            return Ok(());
        }
        self.abort_turn(id, "the task was closed");
        self.notice(id, "task.closed", "task closed", false);
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.view.state = TaskState::Closed;
        }
        self.status(id);
        Ok(())
    }

    /// `harness_delete` : le tour arrêté, puis la tâche oubliée ; une tâche inconnue ne change rien.
    pub fn delete(&mut self, id: &str) -> R<()> {
        if !is_task_id(id) {
            return Err(invalid_task_id(id));
        }
        if !self.tasks.contains_key(id) {
            return Ok(());
        }
        self.abort_turn(id, "the task was deleted");
        // workers.md : supprimer le coordinateur arrête ses travailleurs, sans les supprimer.
        let workers: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, w)| w.worker.as_ref().is_some_and(|l| l.coordinator == id) && w.view.state != TaskState::Closed)
            .map(|(k, _)| k.clone())
            .collect();
        for worker in workers {
            self.abort_turn(&worker, "the coordinator was deleted");
            if let Some(w) = self.tasks.get_mut(&worker) {
                w.view.state = TaskState::Closed;
            }
            self.status(&worker);
        }
        self.tasks.shift_remove(id);
        self.facts.retain(|f| f.task_id != id);
        Ok(())
    }

    pub fn resume(&mut self, params: &Value) -> R<Value> {
        let (origin, params) = self.take_origin(params)?;
        let params = &params;
        let call: ResumeCall = parse(params)?;
        let turn: Turn = parse(params)?;
        let id = call.task_id.clone();
        self.task(&id)?;
        let key = match &turn.idempotency_key {
            None => None,
            Some(_) => match self.keyed(&id, "harness_resume", params, &turn)? {
                None => return Ok(to_value(&self.task(&id)?.view)),
                Some(k) => Some(k),
            },
        };
        if !matches!(self.task(&id)?.view.state, TaskState::Closed | TaskState::Failed) {
            return Err(format!("tâche {id} déjà ouverte dans cette fenêtre"));
        }
        let engine = self.named(&call.engine)?;
        Self::check_turn(&turn)?;
        let asked = call.instance.clone().filter(|i| !i.is_empty());
        if engine.id == DECLARATIVE_DRIVER && asked.is_none() {
            return Err(format!("instance {DECLARATIVE_DRIVER} inconnue sur cette machine"));
        }
        let instance = match &asked {
            Some(i) if engine.id == DECLARATIVE_DRIVER => Some(self.ready_instance(&engine.id, i)?),
            other => other.clone(),
        };
        self.check_choice(&engine.id, &turn, instance.as_deref())?;
        let goal_on = self.flag_on("runtime.goal");
        let rec = self.task_mut(&id)?;
        rec.view.engine = engine.id.clone();
        rec.view.instance = instance.unwrap_or_else(|| engine.id.clone());
        rec.view.isolation = Some(engine.isolation);
        rec.view.account = (engine.id == "claude").then(|| call.account.clone().unwrap_or_else(|| "default".into()));
        rec.view.error = None;
        rec.view.state = TaskState::Starting;
        rec.workers = call.workers == Some(true) && rec.placement == Placement::Worktree && rec.worker.is_none();
        let active = rec.goal.as_ref().filter(|g| g.state.status == GoalStatus::Active).map(|g| g.state.clone());
        self.status(&id);
        self.apply_choices(&id, &turn);
        if let Some(k) = key {
            self.admit(&id, k, &turn);
        }
        // `goal_reopened` : un objectif actif attend l'utilisateur plutôt que de dépenser.
        if let Some(goal) = active.filter(|_| goal_on) {
            self.change_goal(
                &id,
                GoalState { status: GoalStatus::Paused, reason: Some("session rouverte : reprendre pour continuer".into()), ..goal },
                None,
            );
        }
        let prompt = self.prompt(&turn);
        self.task_mut(&id)?.said_origin = origin;
        self.open_or_goal(&id, &turn.consigne, true, prompt);
        Ok(to_value(&self.task(&id)?.view))
    }

    // ---------- objectifs ----------

    /// Un objectif actif dont la session est fermée ne lance rien : il se lit en pause.
    pub fn goal_get(&self, id: &str) -> Value {
        let Some(rec) = self.tasks.get(id) else { return Value::Null };
        let Some(mut goal) = rec.goal.as_ref().map(|g| g.state.clone()) else { return Value::Null };
        if goal.status == GoalStatus::Active && Self::closed(rec) {
            goal.status = GoalStatus::Paused;
            goal.reason = Some("session closed: resume to continue".into());
        }
        to_value(&goal)
    }

    fn closed(rec: &TaskRecord) -> bool {
        matches!(rec.view.state, TaskState::Closed | TaskState::Failed)
    }

    /// La session fermée se rouvre pour son objectif, comme pour un message. Rend si elle l'était.
    fn reopen_for_goal(&mut self, id: &str) -> R<bool> {
        let rec = self.task_mut(id)?;
        if !Self::closed(rec) {
            return Ok(false);
        }
        rec.view.error = None;
        rec.view.state = TaskState::Starting;
        self.status(id);
        Ok(true)
    }

    pub fn goal_control(&mut self, params: &Value) -> R<Value> {
        super::modules::check_fields(params, &["taskId", "action", "attended", "idempotencyKey"], &["taskId", "action"])?;
        let action = params["action"].as_str().unwrap_or_default();
        let action = match action {
            "pause" => GoalAction::Pause,
            "resume" => GoalAction::Resume,
            "clear" => GoalAction::Clear,
            other => return Err(format!("paramètres invalides : action inconnue {}", quoted(other))),
        };
        if !self.flag_on("runtime.goal") {
            return Err("la boucle d’objectif est désactivée (runtime.goal)".into());
        }
        let id = params["taskId"].as_str().unwrap_or_default().to_string();
        self.task(&id)?;
        let goal = self.control_goal_of(&id, action, None)?;
        let free = self.tasks.get(&id).is_some_and(|r| r.run.is_none());
        if action == GoalAction::Resume && free && goal.status == GoalStatus::Active {
            let reopened = self.reopen_for_goal(&id)?;
            self.goal_turn(&id, goal.continuations + 1, "resumed", reopened);
        }
        let now = self.tasks.get(&id).and_then(|r| r.goal.as_ref()).map(|g| g.state.clone()).unwrap_or(goal);
        Ok(to_value(&now))
    }

    /// `harness_goal_set` : l'objectif défini par ses champs publiés, sans message `/goal`. Une
    /// tâche libre part aussitôt pour son premier tour ; sinon la fin du tour en cours le relance.
    pub fn goal_set(&mut self, params: &Value) -> R<Value> {
        super::modules::check_fields(
            params,
            &["taskId", "objective", "checks", "limits", "attended", "idempotencyKey"],
            &["taskId", "objective"],
        )?;
        let call: GoalSet = parse(params)?;
        if !self.flag_on("runtime.goal") {
            return Err("la boucle d’objectif est désactivée (runtime.goal)".into());
        }
        let rec = self.task(&call.task_id)?;
        let (current, free) = (rec.goal.as_ref().map(|g| g.state.clone()), rec.run.is_none());
        let goal = define_goal(current.as_ref(), &call, &format!("g{}", self.seq + 1), crate::now_ms())?;
        let scenario = goal_scenario(&goal.objective);
        if let Some(rec) = self.tasks.get_mut(&call.task_id) {
            rec.goal = Some(GoalRec { state: goal.clone(), scenario, wrap_up: false });
        }
        if free {
            let reopened = self.reopen_for_goal(&call.task_id)?;
            self.open(&call.task_id, "", reopened, String::new(), Some((0, "started".into())));
        }
        Ok(to_value(&goal))
    }

    /// Un tour, ou un message `/goal …` que le harness lit lui-même quand `runtime.goal` était
    /// allumé à son ouverture.
    fn open_or_goal(&mut self, id: &str, consigne: &str, starting: bool, prompt: String) {
        let said = if self.flag_on("runtime.goal") { goal_message(consigne) } else { None };
        let Some(said) = said else { return self.open(id, consigne, starting, prompt, None) };
        let result: R<bool> = (|| match said {
            GoalMessage::Set { objective } => {
                if objective.is_empty() {
                    return Err("objectif vide".into());
                }
                let open = self.tasks.get(id).and_then(|r| r.goal.as_ref()).filter(|g| goal_open(g.state.status)).map(|g| g.state.status);
                if let Some(status) = open {
                    let word = serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                    return Err(format!("un objectif est déjà en cours ({word}) : l’effacer d’abord"));
                }
                let scenario = goal_scenario(&objective);
                let goal_id = format!("g{}", self.seq + 1);
                if let Some(rec) = self.tasks.get_mut(id) {
                    rec.goal = Some(GoalRec { state: new_goal(&goal_id, &objective, scenario, crate::now_ms()), scenario, wrap_up: false });
                }
                self.open(id, consigne, starting, format!("/goal {objective}"), Some((0, "started".into())));
                Ok(true)
            }
            GoalMessage::Control { action } => {
                let goal = self.control_goal_of(id, action, Some(consigne.trim()))?;
                if action == GoalAction::Resume && goal.status == GoalStatus::Active {
                    self.goal_turn(id, goal.continuations + 1, "resumed", starting);
                    return Ok(true);
                }
                Ok(false)
            }
        })();
        match result {
            Err(e) => self.goal_refused(id, &e),
            Ok(true) => {}
            Ok(false) => {
                // Sans changement, aucune ligne n'a pris l'origine : elle ne passe à rien d'autre.
                if let Some(rec) = self.tasks.get_mut(id) {
                    rec.said_origin = None;
                }
                // Appliquée sans tour : la tâche reste libre.
                if self.tasks.get(id).is_some_and(|r| r.view.state == TaskState::Starting) {
                    if let Some(rec) = self.tasks.get_mut(id) {
                        rec.view.state = TaskState::Idle;
                    }
                    self.status(id);
                }
            }
        }
    }

    /// `control_goal_said` : l'objectif changé, journalisé avec le message qui l'a demandé.
    fn control_goal_of(&mut self, id: &str, action: GoalAction, said: Option<&str>) -> R<GoalState> {
        let current = self.tasks.get(id).and_then(|r| r.goal.as_ref()).map(|g| g.state.clone());
        let (goal, changed) = control_goal(current.as_ref(), action, crate::now_ms())?;
        if changed {
            self.change_goal(id, goal.clone(), said);
        }
        Ok(goal)
    }

    /// L'objectif change d'état : `goal.status` au journal, avec le message de l'utilisateur.
    fn change_goal(&mut self, id: &str, goal: GoalState, said: Option<&str>) {
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let Some(g) = rec.goal.as_mut() else { return };
        let text = goal_status_text(goal.status, goal.reason.as_deref());
        g.state = goal;
        let in_turn = rec.run.is_some();
        // `goal.status` avec message : sa ligne porte l'origine du message ; la notice jamais.
        let origin = if said.is_some() { rec.said_origin.take() } else { None };
        let mut parts = Vec::new();
        if let Some(said) = said {
            parts.push((Role::User, vec![Block::text(said)], None));
        }
        parts.push((Role::System, vec![Block::Notice { kind: "goal.status".into(), text }], None));
        self.event_from(id, parts, in_turn, origin);
    }

    /// Un message `/goal …` refusé : le tour finit en échec avec sa raison, rien ne tourne.
    fn goal_refused(&mut self, id: &str, error: &str) {
        self.notice(id, "turn.failed", error, false);
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.said_origin = None;
            rec.view.state = TaskState::Idle;
            rec.view.error = Some(error.into());
        }
        self.status(id);
    }

    /// Une relance de l'objectif : un tour sans message de l'utilisateur.
    fn goal_turn(&mut self, id: &str, n: u32, reason: &str, starting: bool) {
        let Some(g) = self.tasks.get_mut(id).and_then(|r| r.goal.as_mut()) else { return };
        if reason != "wrap_up" {
            g.state.continuations = n;
        }
        self.open(id, "", starting, String::new(), Some((n, reason.into())));
    }

    /// Après chaque tour d'une tâche dont l'objectif est actif (`goal::next`).
    fn goal_next(&mut self, id: &str) {
        if !self.flag_on("runtime.goal") {
            return;
        }
        let Some(g) = self.tasks.get_mut(id).and_then(|r| r.goal.as_mut()) else { return };
        if g.state.status != GoalStatus::Active {
            return;
        }
        if g.state.claim.is_some() {
            let done = GoalState {
                status: GoalStatus::Completed,
                reason: Some("terminé, sans vérification déclarée".into()),
                claim: None,
                ..g.state.clone()
            };
            return self.change_goal(id, done, None);
        }
        if g.wrap_up {
            let limited = GoalState { status: GoalStatus::BudgetLimited, reason: Some("relances épuisées".into()), ..g.state.clone() };
            return self.change_goal(id, limited, None);
        }
        if g.state.continuations >= g.state.limits.continuations {
            g.wrap_up = true;
            let n = g.state.continuations;
            return self.goal_turn(id, n, "wrap_up", false);
        }
        let n = g.state.continuations + 1;
        self.goal_turn(id, n, "turn_ended", false);
    }

    /// Les étapes d'un tour d'objectif, selon son scénario.
    fn goal_script(&self, id: &str, n: u32, reason: &str) -> Vec<Step> {
        let Some(rec) = self.tasks.get(id) else { return vec![] };
        let goal = rec.goal.as_ref();
        let objective = short(goal.map(|g| g.state.objective.as_str()).unwrap_or_default(), 70);
        let mut steps = vec![
            Step::Reasoning(if n == 0 {
                tr_format!(
                    "Goal: “{objective}”. I’ll check the current state of {} and make one verifiable change.",
                    "Objectif : « {objective} ». Je regarde d'abord où en est {}, puis j'avance d'un pas vérifiable.",
                    rec.repo.name
                )
            } else {
                tr_format!(
                    "Continuation {n}. I’ll pick up where the previous turn ended and check each requirement.",
                    "Relance {n} : je reprends l'objectif là où le tour précédent l'a laissé, et je vérifie chaque exigence."
                )
            }),
            Step::Cell(cell(
                "import subprocess\nr = subprocess.run([\"git\", \"status\", \"--short\"], capture_output=True, text=True)\nprint(r.stdout or \"rien à signaler\")",
                "rien à signaler\n",
            )),
        ];
        if reason == "wrap_up" {
            steps.push(say(
                tr_format!(
                    "Limit reached. I checked the repository at each step. Remaining goal: “{objective}”. Set a more specific goal to continue.",
                    "Limite atteinte. Fait : l'état du dépôt relu à chaque relance. Reste : « {objective} ». Prochaine étape : un nouvel objectif plus précis."
                ),
                Some(MessageKind::Final),
            ));
            return steps;
        }
        match goal.map(|g| g.scenario) {
            Some(GoalScenario::Done) => {
                let summary = tr_format!(
                    "“{objective}” is complete and verified against the current repository.",
                    "« {objective} » : fait, et vérifié sur l'état actuel du dépôt."
                );
                steps.push(Step::Cell(cell(format!("termorcharness.goal.complete({})", quoted(&summary)), "")));
                steps.push(Step::Goal {
                    kind: "goal.claimed",
                    text: tr("The model marked the goal as reached.", "Objectif déclaré atteint par le modèle.").into(),
                    change: GoalChange { claim: Some(summary.clone()), ..GoalChange::default() },
                });
                steps.push(say(
                    tr_format!("Done. {summary} The harness will close the goal.", "C'est fait : {summary} Le harness clôt l'objectif."),
                    Some(MessageKind::Final),
                ));
            }
            Some(GoalScenario::Blocked) => {
                let why = tr(
                    "installing the requested dependency requires network access, which is unavailable in this mode",
                    "il me faut l'accès au réseau pour installer la dépendance demandée, fermé dans ce mode",
                );
                steps.push(Step::Cell(cell(format!("termorcharness.goal.block({})", quoted(why)), "")));
                steps.push(Step::Goal {
                    kind: "goal.status",
                    text: goal_status_text(GoalStatus::Blocked, Some(why)),
                    change: GoalChange { status: Some(GoalStatus::Blocked), reason: Some(why.into()), claim: None },
                });
                steps.push(say(
                    tr_format!(
                        "I stopped because {why}. Resolve this issue, then resume the goal.",
                        "Je m'arrête : {why}. Lève ce blocage, puis reprends l'objectif."
                    ),
                    Some(MessageKind::Final),
                ));
            }
            _ => steps.push(say(
                tr_format!(
                    "I made progress on “{objective}”. The next turn will continue the work.",
                    "Avancé d'un pas sur « {objective} » ; ce n'est pas fini, la relance suivante continue."
                ),
                Some(MessageKind::Final),
            )),
        }
        steps
    }

    // ---------- tours ----------

    /// Mode, modèle et effort envoyés avec le message : un changement de mode se journalise avant le tour.
    fn apply_choices(&mut self, id: &str, turn: &Turn) {
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let before = (rec.model.clone(), rec.effort.clone());
        if let Some(model) = turn.model.clone().filter(|m| !m.is_empty()) {
            if Some(&model) != rec.model.as_ref() {
                rec.effort = None;
            }
            rec.model = Some(model);
        }
        if let Some(effort) = turn.effort.clone().filter(|e| !e.is_empty()) {
            rec.effort = Some(effort);
        }
        if (rec.model.clone(), rec.effort.clone()) != before
            && let Some(model) = rec.model.clone()
        {
            let payload = to_map(&json!({ "engine": rec.view.engine, "model": model, "effort": rec.effort }));
            self.fact(id, None, "task.model_selected", payload);
        }
        let Some(rec) = self.tasks.get_mut(id) else { return };
        if let Some(mode) = turn.permission_mode.filter(|m| *m != rec.mode) {
            let restarted = [mode, rec.mode].iter().any(|m| matches!(m, PermissionMode::Plan | PermissionMode::Full));
            rec.mode = mode;
            rec.grant_task = false;
            let text = format!("permission mode: {}{}", mode.as_str(), if restarted { ", kernel restarted" } else { "" });
            self.notice(id, "task.mode_changed", &text, false);
        }
    }

    /// Ouvre un tour : `running`, la consigne, puis les étapes ; `starting` d'abord pour un démarrage.
    pub fn open(&mut self, id: &str, consigne: &str, starting: bool, prompt: String, goal: Option<(u32, String)>) {
        let Some(rec) = self.tasks.get_mut(id) else { return };
        rec.turn += 1;
        // Un nouveau tour : ce qui avait été annulé ne peut plus être rétabli.
        self.forget_redo(id);
        let steps = match &goal {
            Some((n, reason)) => self.goal_script(id, *n, reason),
            None => self.script(id, consigne),
        };
        let mut run = self.new_run(steps);
        run.confirm = std::mem::take(&mut self.confirm_next) || APPROVAL.is_match(consigne);
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.run = Some(run);
        }
        let task = id.to_string();
        if starting {
            self.later(id, DELAY_START, move |s| s.begin(&task, prompt, goal));
        } else {
            self.begin(&task, prompt, goal);
        }
    }

    fn begin(&mut self, id: &str, prompt: String, goal: Option<(u32, String)>) {
        let Some(rec) = self.tasks.get_mut(id) else { return };
        rec.view.state = TaskState::Running;
        rec.view.error = None;
        // Seule la ligne du message prend l'origine ; un tour automatique n'en a pas.
        let origin = rec.said_origin.take();
        self.status(id);
        if !prompt.is_empty() {
            self.event_from(id, vec![(Role::User, vec![Block::text(prompt)], None)], true, origin);
        }
        if let Some((n, reason)) = &goal {
            self.notice(id, "turn.started", &goal_turn_text(*n, reason), true);
        }
        // Budget partagé dépassé ou mesure incomplète sous un plafond : aucun tour n'est admis.
        let refused = if self.flag_on("orchestration.pool") { self.pools.get(id).and_then(pool_refusal) } else { None };
        if let Some(refused) = refused {
            self.notice(id, "turn.failed", &format!("budget épuisé : {refused}"), true);
            if let Some(rec) = self.tasks.get_mut(id) {
                rec.run = None;
                rec.view.state = TaskState::Idle;
            }
            self.status(id);
            return;
        }
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| s.advance(&task));
    }

    fn next(&mut self, id: &str) {
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| s.advance(&task));
    }

    /// Joue l'étape suivante, ou clôt le tour.
    pub fn advance(&mut self, id: &str) {
        let Some(run) = self.run_mut(id) else { return };
        let step = run.steps.get(run.at).cloned();
        run.at += 1;
        let Some(step) = step else { return self.finish(id) };
        match step {
            Step::Question => self.ask_question(id),
            Step::Reasoning(text) => self.stream(id, DeltaKind::Reasoning, &text.clone(), Then::Reasoning(text)),
            Step::Say { text, message } => self.stream(id, DeltaKind::Text, &text.clone(), Then::Say(text, message)),
            Step::Cell(step) => {
                self.use_tool(id, &step);
                let (mode, grant_task) = self.tasks.get(id).map(|r| (r.mode, r.grant_task)).unwrap_or((PermissionMode::Auto, false));
                let (grant_turn, confirm) = self.run_mut(id).map(|r| (r.grant_turn, r.confirm)).unwrap_or_default();
                let confirm = mode == PermissionMode::Ask || (confirm && mode == PermissionMode::Auto);
                if (confirm && !grant_turn && !grant_task) || step.asks.is_some() {
                    let card = match &step.asks {
                        Some(path) => self.write_card(id, path),
                        None => self.card(id, &step),
                    };
                    if let Some(run) = self.run_mut(id) {
                        run.cell = Some(step);
                        run.card = Some(card.clone());
                    }
                    self.emit(Update::Card { card });
                    return;
                }
                let task = id.to_string();
                self.later(id, DELAY_CELL, move |s| s.finish_cell(&task, step));
            }
            Step::Delegate(agents) => self.delegate(id, agents),
            Step::Plan => self.declare_plan(id),
            Step::Spawn => self.spawn_solo(id),
            Step::Goal { kind, text, change } => {
                if let Some(g) = self.tasks.get_mut(id).and_then(|r| r.goal.as_mut()) {
                    if let Some(claim) = change.claim {
                        g.state.claim = Some(claim);
                    }
                    if let Some(status) = change.status {
                        g.state.status = status;
                    }
                    if let Some(reason) = change.reason {
                        g.state.reason = Some(reason);
                    }
                }
                self.notice(id, kind, &text, true);
                self.next(id);
            }
        }
    }

    /// Un appel `delegate` : l'appel, les étapes de ses sous-agents une à une, puis son rapport.
    fn delegate(&mut self, id: &str, agents: Vec<MockSubAgent>) {
        if self.run_mut(id).is_none() {
            return;
        }
        let call = self.tool_use_id(id);
        self.event(
            id,
            vec![(
                Role::Assistant,
                vec![Block::ToolUse { id: call.clone(), name: "delegate".into(), input: delegate_input(&agents), executor: Executor::Harness }],
                None,
            )],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = Some(call.clone());
        }
        let blocks = delegate_blocks(&call, &agents);
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| s.delegate_tick(&task, call, blocks, 0, agents));
    }

    fn delegate_tick(&mut self, id: &str, call: String, blocks: Vec<Block>, i: usize, agents: Vec<MockSubAgent>) {
        if let Some(block) = blocks.get(i).cloned() {
            self.event(id, vec![(Role::System, vec![block], None)], true);
            let task = id.to_string();
            self.later(id, DELAY_CELL, move |s| s.delegate_tick(&task, call, blocks, i + 1, agents));
            return;
        }
        let (status, output) = delegate_report(&agents);
        self.event(
            id,
            vec![(Role::Tool, vec![Block::ToolResult { tool_use_id: call, status, output: Some(output), error: None, images: None }], None)],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = None;
        }
        self.next(id);
    }

    /// Le texte en petits morceaux (`delta`), puis `then`.
    fn stream(&mut self, id: &str, kind: DeltaKind, text: &str, then: Then) {
        let mut words: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut prev_space = false;
        for c in text.chars() {
            if prev_space && !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            current.push(c);
            prev_space = c.is_whitespace();
        }
        if !current.is_empty() || words.is_empty() {
            words.push(current);
        }
        let mut chunks = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let n = 1 + self.rng.below(4);
            chunks.push(words[i..(i + n).min(words.len())].concat());
            i += n;
        }
        self.stream_tick(id, kind, chunks, 0, then);
    }

    fn stream_tick(&mut self, id: &str, kind: DeltaKind, chunks: Vec<String>, i: usize, then: Then) {
        if i >= chunks.len() {
            match then {
                Then::Reasoning(text) => {
                    self.event(id, vec![(Role::Assistant, vec![Block::Reasoning { text }], None)], true);
                }
                Then::Say(text, message) => {
                    self.event(id, vec![(Role::Assistant, vec![Block::text(text)], message)], true);
                }
            }
            return self.next(id);
        }
        self.delta(id, kind, chunks[i].clone());
        let task = id.to_string();
        self.later(id, DELAY_CHUNK, move |s| s.stream_tick(&task, kind, chunks, i + 1, then));
    }

    /// Un id d'appel d'outil comme le moteur les écrit.
    fn tool_use_id(&mut self, id: &str) -> String {
        if self.tasks.get(id).is_some_and(|r| r.view.engine == "codex") {
            format!("call_{}", self.base62(24))
        } else {
            format!("toolu_{}", self.base62(22))
        }
    }

    fn use_tool(&mut self, id: &str, step: &CellStep) -> String {
        let tool = self.tool_use_id(id);
        self.event(
            id,
            vec![(
                Role::Assistant,
                vec![Block::ToolUse { id: tool.clone(), name: "run_code".into(), input: json!({ "code": step.code }), executor: Executor::Harness }],
                None,
            )],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = Some(tool.clone());
        }
        tool
    }

    fn card(&mut self, id: &str, step: &CellStep) -> Card {
        self.cards += 1;
        Card {
            root: None,
            id: format!("card-{}", self.cards),
            task_id: id.into(),
            turn: self.tasks.get(id).map_or(0, |r| r.turn),
            kind: RequestKind::Tool,
            name: "run_code".into(),
            summary: short(&summary_line(&step.code), 90),
            input: json!({ "code": step.code }),
            groupable: true,
            taint: None,
            secret_request: None,
        }
    }

    /// Carte d'une écriture d'un chemin protégé (`fs.write`, posée dans tous les modes).
    fn write_card(&mut self, id: &str, path: &str) -> Card {
        self.cards += 1;
        Card {
            root: None,
            id: format!("card-{}", self.cards),
            task_id: id.into(),
            turn: self.tasks.get(id).map_or(0, |r| r.turn),
            kind: RequestKind::HostCall,
            name: "fs.write".into(),
            summary: tr_format!("Write to {path} (protected path)", "Écrire {path} (chemin protégé)"),
            input: json!({ "path": path }),
            groupable: false,
            taint: None,
            secret_request: None,
        }
    }

    /// Carte d'un appel `secret.call` : `secretRequest` si l'identité n'a pas de valeur au coffre.
    fn service_card(&mut self, id: &str, call: &ServiceCall) -> Card {
        self.cards += 1;
        let identity = self.identities_file.iter().flatten().find(|i| i.name == call.identity).cloned();
        let secret_request = identity
            .filter(|i| !self.stored_secrets.contains(&i.name))
            .map(|i| SecretRequest { identity: i.name.clone(), hosts: i.hosts.clone() });
        Card {
            root: None,
            id: format!("card-{}", self.cards),
            task_id: id.into(),
            turn: self.tasks.get(id).map_or(0, |r| r.turn),
            kind: RequestKind::HostCall,
            name: SERVICE_METHOD.into(),
            summary: tr_format!("Call GET {} using identity {}", "Appeler GET {} sous l'identité {}", call.url, call.identity),
            input: json!({ "identity": call.identity, "url": call.url }),
            groupable: false,
            taint: None,
            secret_request,
        }
    }

    fn service_output(&self, call: &ServiceCall, allowed: bool) -> String {
        if !allowed {
            return "refused: the user refused this request\n".into();
        }
        if !self.stored_secrets.contains(&call.identity) {
            return format!(
                "refused: identity `{}` has no credential stored on this machine: the user stores it under secret-identity-{}\n",
                call.identity, call.identity
            );
        }
        "status 200\n".into()
    }

    /// Le résultat de la cellule, et son changement au checkpoint suivant.
    pub fn finish_cell(&mut self, id: &str, step: CellStep) {
        let Some(run) = self.run_mut(id) else { return };
        let Some(tool) = run.pending_tool.clone() else { return };
        if let Some(service) = step.service.clone().filter(|_| run.service.is_none()) {
            // L'appel de service : sa carte, posée dans tous les modes.
            let card = self.service_card(id, &service);
            if let Some(run) = self.run_mut(id) {
                run.service = Some(None);
                run.cell = Some(step);
                run.card = Some(card.clone());
            }
            self.emit(Update::Card { card });
            return;
        }
        let allowed = run.service == Some(Some(true));
        run.service = None;
        let output = match &step.service {
            Some(service) => self.service_output(service, allowed),
            None => step.output.clone(),
        };
        self.event(
            id,
            vec![(Role::Tool, vec![Block::ToolResult { tool_use_id: tool, status: "ok".into(), output: Some(output), error: None, images: None }], None)],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = None;
        }
        if let Some(change) = &step.change {
            self.apply_change(id, change);
        }
        self.next(id);
    }

    fn deny_tool(&mut self, id: &str, reason: &str) {
        let Some(tool) = self.run_mut(id).and_then(|r| r.pending_tool.clone()) else { return };
        self.event(
            id,
            vec![(
                Role::Tool,
                vec![Block::ToolResult { tool_use_id: tool, status: "denied".into(), output: None, error: Some(reason.into()), images: None }],
                None,
            )],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = None;
        }
    }

    pub fn apply_change(&mut self, id: &str, change: &FileChange) {
        let commit = self.hex(12);
        let Some(rec) = self.tasks.get_mut(id) else { return };
        match rec.changes.files.iter_mut().find(|f| f.path == change.path) {
            Some(known) => {
                known.lines.extend(change.lines.iter().cloned());
                known.add += change.add;
                known.del += change.del;
            }
            None => rec.changes.files.push(change.clone()),
        }
        rec.changes.checkpoint = Some(commit);
    }

    fn finish(&mut self, id: &str) {
        self.record_pool_usage(id);
        self.checkpoint(id);
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.run = None;
            rec.view.state = TaskState::Idle;
        }
        // Avec l'option seulement : `plan.proposed` précède le `turn.finished` de sa révision.
        self.propose_plan(id);
        self.status(id);
        if self.tasks.get(id).is_some_and(|r| r.worker.is_some()) {
            self.worker_settled(id);
        }
        self.goal_next(id);
    }

    /// Le tour arrêté par l'utilisateur : carte refusée, cellule close `interrupted` au journal,
    /// `turn.failed` avec `error` ; la session reste ouverte (`idle`).
    fn end_stopped(&mut self, id: &str, error: &str, card_reason: &str) -> bool {
        self.finish_question(id, false);
        let Some(run) = self.run_mut(id) else { return false };
        let timer = run.timer.take();
        let card = run.card.take();
        self.cancel(timer);
        if let Some(card) = card {
            self.emit(Update::CardClosed { task_id: id.into(), card_id: card.id });
            self.deny_tool(id, card_reason);
        }
        let mut parts = Vec::new();
        if let Some(tool) = self.run_mut(id).and_then(|r| r.pending_tool.clone()) {
            parts.push((Role::Tool, vec![Block::ToolResult { tool_use_id: tool, status: "interrupted".into(), output: None, error: None, images: None }], None));
        }
        parts.push((Role::System, vec![Block::Notice { kind: "turn.failed".into(), text: error.into() }], None));
        self.event(id, parts, true);
        let goal_on = self.flag_on("runtime.goal");
        let Some(rec) = self.tasks.get_mut(id) else { return true };
        rec.run = None;
        rec.view.state = TaskState::Idle;
        rec.view.error = Some(error.into());
        let active = rec.goal.as_ref().filter(|g| g.state.status == GoalStatus::Active).map(|g| g.state.clone());
        self.status(id);
        // Un tour arrêté par l'utilisateur met l'objectif en pause.
        if let Some(goal) = active.filter(|_| goal_on) {
            self.change_goal(id, GoalState { status: GoalStatus::Paused, reason: Some("tour interrompu".into()), ..goal }, None);
        }
        true
    }

    /// Arrête le tour (fermeture, confiance révoquée) : cartes refusées, outil sans résultat, notice, `idle`.
    pub fn abort_turn(&mut self, id: &str, reason: &str) -> bool {
        self.finish_question(id, false);
        let Some(run) = self.run_mut(id) else { return false };
        let timer = run.timer.take();
        let card = run.card.take();
        self.cancel(timer);
        if let Some(card) = card {
            self.emit(Update::CardClosed { task_id: id.into(), card_id: card.id });
            self.deny_tool(id, reason);
        }
        let mut parts = Vec::new();
        if let Some(tool) = self.run_mut(id).and_then(|r| r.pending_tool.clone()) {
            parts.push((Role::Tool, vec![Block::ToolResult { tool_use_id: tool, status: "no_result".into(), output: None, error: None, images: None }], None));
        }
        parts.push((
            Role::System,
            vec![Block::Notice { kind: "turn.interrupted".into(), text: format!("turn interrupted: {} stopped before it ended", self.harness_name()) }],
            None,
        ));
        if self.tasks.get(id).is_some_and(|r| r.view.state != TaskState::Starting) {
            self.event(id, parts, true);
        }
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.run = None;
            rec.view.state = TaskState::Idle;
        }
        self.status(id);
        true
    }

    /// Une tâche qui échoue au démarrage de son moteur : la consigne, `turn.failed`, puis `failed`.
    pub fn fail_at_start(&mut self, id: &str, consigne: &str, error: &str) {
        let run = self.new_run(vec![]);
        let Some(rec) = self.tasks.get_mut(id) else { return };
        rec.turn += 1;
        rec.run = Some(run);
        let (task, consigne, error) = (id.to_string(), consigne.to_string(), error.to_string());
        self.later(id, DELAY_START, move |s| {
            s.event(&task, vec![(Role::User, vec![Block::text(consigne)], None)], true);
            s.notice(&task, "turn.failed", &error, true);
            if let Some(rec) = s.tasks.get_mut(&task) {
                rec.run = None;
                rec.view.state = TaskState::Failed;
                rec.view.error = Some(error);
            }
            s.status(&task);
        });
    }

    /// Le checkpoint d'un tour fini, et le relevé du contexte que le moteur journalise.
    fn checkpoint(&mut self, id: &str) {
        let (seq, clock) = (self.seq, self.clock);
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let commit = rec.changes.checkpoint.clone().unwrap_or_else(|| rec.repo.base.clone());
        rec.checkpoints.push(Checkpoint { turn: rec.turn, commit: commit.clone(), seq });
        rec.snapshots.insert(commit, rec.changes.files.clone());
        // L'origine d'un message (US90) reste chez l'hôte, jamais transmise au moteur : hors mesure.
        let said: Vec<Entry> = rec.transcript.iter().map(|e| Entry { origin: None, ..e.clone() }).collect();
        let used = 12_000 + (serde_json::to_string(&said).map(|s| s.len()).unwrap_or(0) as f64 / 3.0).round() as u64;
        let engine = rec.view.engine.clone();
        let (kind, payload) = match engine.as_str() {
            "claude" => ("engine.claude.context".to_string(), json!({ "usedTokens": used, "totalTokens": used, "maxTokens": 200_000 })),
            "codex" => (
                "engine.codex.usage".to_string(),
                json!({ "tokenUsage": { "last": { "totalTokens": used }, "total": { "totalTokens": used * rec.turn.max(0) as u64 }, "modelContextWindow": 272_000 } }),
            ),
            other => (format!("engine.{other}.context"), json!({ "measured": true, "used": used, "size": 128_000 })),
        };
        rec.context.push(JournalEvent { seq, ts_ms: clock, task_id: id.into(), turn: Some(rec.turn), kind, payload: to_map(&payload) });
    }

    // ---------- budget ----------

    /// Le budget partagé d'une tâche coordinatrice : drapeau d'abord, puis la tâche.
    pub fn coordinator_pool(&mut self, id: &str) -> R<&mut PoolRec> {
        if !self.flag_on("orchestration.pool") {
            return Err("Le flag orchestration.pool est désactivé".into());
        }
        if !self.tasks.contains_key(id) {
            return Err(format!("Session inconnue « {id} »"));
        }
        Ok(self.pools.entry(id.into()).or_insert_with(PoolRec::empty))
    }

    pub fn pool_changed(&mut self, id: &str) {
        self.seq += 1;
        self.emit(Update::PoolChanged { task_id: id.into(), seq: self.seq });
    }

    /// Fin d'un tour sous `orchestration.pool` : sa consommation entre au budget du coordinateur.
    fn record_pool_usage(&mut self, id: &str) {
        if !self.flag_on("orchestration.pool") {
            return;
        }
        let turn = self.tasks.get(id).map_or(0, |r| r.turn);
        let seq = self.seq;
        let Ok(pool) = self.coordinator_pool(id) else { return };
        pool.known_tokens += 9_000 + ((turn * 2_741 + seq * 13) % 7_000) as u64;
        pool.usd_complete = false;
        for limit in ["tokens", "usd"] {
            let (budget, used) = if limit == "tokens" {
                (pool.tokens.map(|t| t as f64), pool.known_tokens as f64)
            } else {
                (pool.usd, pool.known_usd)
            };
            if let Some(b) = budget {
                if used >= b * WARNING_RATIO && !pool.warned.contains(&limit) {
                    pool.warned.push(limit);
                }
            }
        }
        self.pool_changed(id);
    }

    // ---------- scénarios ----------

    /// Le tour d'un agent : repérer, (modifier), conclure. En Plan, rien n'est écrit.
    fn script(&mut self, id: &str, consigne: &str) -> Vec<Step> {
        let Some(rec) = self.tasks.get(id) else { return vec![] };
        if consigne.trim() == "/question" {
            return vec![Step::Question];
        }
        if let Some(report) = crate::review::agent_review::demo::answer(consigne) {
            return vec![say(report, Some(MessageKind::Final))];
        }
        let preview = match consigne.trim() {
            "/diff" => Some("sessions.ts"),
            "/diff binaire" => Some("logo.png"),
            "/diff volumineux" => Some("archives.csv"),
            "/diff tronqué" => Some("extrait.ts"),
            "/diff erreur" => Some("indisponible.ts"),
            _ => None,
        };
        if let Some(path) = preview.filter(|_| rec.mode != PermissionMode::Plan) {
            let mut step = cell(format!("orcharness.write_file({}, contenu)", quoted(path)), tr_format!("wrote {path}\n", "écrit {path}\n"));
            step.asks = Some(path.into());
            if matches!(path, "sessions.ts" | "extrait.ts") {
                step.change = Some(make_change(path, tr("Filter", "Filtre"), 1));
            }
            return vec![Step::Cell(step), say(tr_format!("The edit to `{path}` is simulated.", "La modification de `{path}` est simulée."), Some(MessageKind::Final))];
        }
        if rec.worker.is_some() {
            return self.worker_script(id, consigne);
        }
        if MISSION.is_match(consigne) {
            return self.mission_script(id, consigne);
        }
        if DELEGATION.is_match(consigne) {
            return self.delegation(id, consigne);
        }
        let repo = rec.repo.clone();
        let mode = rec.mode;
        let kw = keyword(consigne);
        let file = repo.files[self.rng.below(repo.files.len())].clone();
        let dir = file.rsplit_once('/').map(|(d, _)| d.to_string()).filter(|d| !d.is_empty()).unwrap_or_else(|| ".".into());
        let line = 20 + self.rng.below(160) as i64;
        let hits = 1 + self.rng.below(3) as i64;
        let grep_out = (0..hits).map(|i| format!("{file}:{}:    {kw}", line + i * 37)).collect::<Vec<_>>().join("\n");
        let mut steps = vec![
            Step::Reasoning(tr_format!(
                "You asked: “{}”. I’ll locate the relevant code in {} first, then verify my changes with `{}`.",
                "La demande : « {} ». Je situe d'abord le code concerné dans {} avant de toucher quoi que ce soit, puis je vérifierai avec `{}`.",
                short(consigne, 70),
                repo.name,
                repo.test
            )),
            Step::Cell(cell(
                tr_format!(
                    "import subprocess\nr = subprocess.run([\"git\", \"grep\", \"-n\", \"{kw}\", \"--\", \"{dir}\"], capture_output=True, text=True)\nprint(r.stdout[:2000] or \"no matches\")",
                    "import subprocess\nr = subprocess.run([\"git\", \"grep\", \"-n\", \"{kw}\", \"--\", \"{dir}\"], capture_output=True, text=True)\nprint(r.stdout[:2000] or \"aucune occurrence\")"
                ),
                format!("{grep_out}\n"),
            )),
        ];
        // Une identité du courtier nommée dans la consigne (drapeau `secrets.broker`) : un appel de service.
        let identity = if self.flag_on("secrets.broker") {
            self.identities_file.iter().flatten().find(|i| names_identity(consigne, &i.name)).cloned()
        } else {
            None
        };
        if let Some(identity) = identity.filter(|_| mode != PermissionMode::Plan) {
            let url = format!("https://{}/", identity.hosts.first().cloned().unwrap_or_default());
            steps.push(Step::Cell(CellStep {
                code: format!(
                    "try:\n    r = termorcharness.service({}, {})\n    print(\"status\", r.status)\nexcept HostError as e:\n    print(\"refused:\", e)",
                    quoted(&identity.name),
                    quoted(&url)
                ),
                output: String::new(),
                change: None,
                service: Some(ServiceCall { identity: identity.name.clone(), url }),
                asks: None,
            }));
        }
        let signature = self.signature(id);
        if mode == PermissionMode::Plan {
            steps.push(say(
                tr_format!(
                    "Proposed plan:\n1. Update `{file}` around line {line} to handle “{kw}”.\n2. Add a test for this case.\n3. Run `{}`.\n\nPlan mode is read-only. Switch to Auto to apply these changes.{signature}",
                    "Plan proposé :\n1. Modifier `{file}` autour de la ligne {line} pour traiter « {kw} ».\n2. Ajouter un test qui couvre le cas.\n3. Lancer `{}`.\n\nRien n'est modifié en mode Plan : passe en Auto pour que je l'applique.{signature}",
                    repo.test
                ),
                Some(MessageKind::Final),
            ));
            return steps;
        }
        let change = make_change(&file, &kw, line);
        let passed = 8 + self.rng.below(40);
        let removed = change.lines.iter().find(|l| l.kind == DiffKind::Del).map(|l| l.text.clone()).unwrap_or_default();
        let added = change.lines.iter().filter(|l| l.kind == DiffKind::Add).map(|l| l.text.clone()).collect::<Vec<_>>().join("\n");
        steps.push(say(
            tr_format!(
                "The entry point is `{file}`. I’ll make the change and rerun the tests.",
                "Le point d'entrée est `{file}`. Je fais la modification puis je relance les tests."
            ),
            Some(MessageKind::Progress),
        ));
        steps.push(Step::Cell(CellStep {
            code: format!(
                "from pathlib import Path\nimport subprocess\np = Path(\"{file}\")\ns = p.read_text(encoding=\"utf-8\")\ntermorcharness.write_file(str(p), s.replace({}, {}, 1))\nprint(subprocess.run({}, shell=True, capture_output=True, text=True).stdout[-600:])",
                quoted(&removed),
                quoted(&added),
                quoted(&repo.test)
            ),
            output: tr_format!("wrote {file} (+{} −{})\n{passed} passed, 0 failed\n", "écrit {file} (+{} −{})\n{passed} passed, 0 failed\n", change.add, change.del),
            change: Some(change.clone()),
            service: None,
            asks: None,
        }));
        steps.push(say(
            tr_format!(
                "Updated `{file}` (+{} −{}). `{}` passed ({passed} tests).{signature}",
                "C'est fait : `{file}` est modifié (+{} −{}) et `{}` passe ({passed} tests).{signature}",
                change.add,
                change.del,
                repo.test
            ),
            Some(MessageKind::Final),
        ));
        steps
    }

    /// Le tour d'un agent qui délègue : un sous-agent seul, puis un lot de trois dont un échoue.
    fn delegation(&mut self, id: &str, consigne: &str) -> Vec<Step> {
        let Some(rec) = self.tasks.get(id) else { return vec![] };
        let repo = rec.repo.clone();
        let file = repo.files.first().cloned().unwrap_or_default();
        let other = repo.files.get(1).cloned().unwrap_or_else(|| file.clone());
        let review = MockSubAgent {
            engine: "codex".into(),
            agent: None,
            title: tr("Diff review", "Relecture du diff").into(),
            prompt: tr_format!(
                "Review the changes in {} against {}. Report regressions and missing tests. Leave the files unchanged.",
                "Relis les changements de {} par rapport à {} : signale ce qui casse ou manque d'un test. Rien à modifier.",
                repo.name,
                &repo.base[..7.min(repo.base.len())]
            ),
            cells: vec![
                (
                    "import subprocess\nprint(subprocess.run([\"git\", \"diff\", \"--stat\"], capture_output=True, text=True).stdout)".into(),
                    format!(" {file} | 4 ++--\n 1 file changed, 2 insertions(+), 2 deletions(-)\n"),
                ),
                (format!("print(open(\"{file}\", encoding=\"utf-8\").read()[:1500])"), format!("# {file}\n…\n")),
            ],
            message: Some(
                tr("I’m reviewing the changed file and its callers.", "Je relis le seul fichier modifié et ses appelants.").into(),
            ),
            report: tr_format!(
                "No blocking issues. `{file}` keeps the same contract. The empty case still needs a test.",
                "Rien de bloquant. `{file}` garde le même contrat ; il manque un test pour le cas vide."
            ),
            ok: true,
        };
        let collect = quoted(&format!("{} --collect-only", repo.test));
        let batch = vec![
            MockSubAgent {
                engine: "claude".into(),
                agent: None,
                title: tr("Test coverage", "Couverture des tests").into(),
                prompt: tr_format!(
                    "List the tests covering `{file}` and identify missing coverage.",
                    "Liste les tests qui couvrent `{file}` et dis ce qui n'est pas couvert."
                ),
                cells: vec![(
                    format!("import subprocess\nprint(subprocess.run({collect}, shell=True, capture_output=True, text=True).stdout[-800:])"),
                    "12 tests collected\n".into(),
                )],
                message: Some(tr("Twelve tests, none for empty input.", "Douze tests, aucun sur l'entrée vide.").into()),
                report: tr(
                    "**Coverage**: 12 tests, including 3 for this module.\n\n- Missing case: empty input.\n- Missing case: encoding error.",
                    "**Couverture** : 12 tests, dont 3 sur ce module.\n\n- Non couvert : l'entrée vide.\n- Non couvert : l'erreur d'encodage.",
                ).into(),
                ok: true,
            },
            MockSubAgent {
                engine: "codex".into(),
                agent: Some("reviewer".into()),
                title: tr("Security review", "Revue de sécurité").into(),
                prompt: tr_format!(
                    "Check `{other}` for unvalidated input or plaintext secrets.",
                    "Cherche dans `{other}` une entrée non validée ou un secret écrit en clair."
                ),
                cells: vec![(
                    format!("import subprocess\nprint(subprocess.run([\"git\", \"grep\", \"-n\", \"password\\\\\\\\|token\", \"--\", \"{other}\"], capture_output=True, text=True).stdout or \"aucune occurrence\")"),
                    tr("no matches\n", "aucune occurrence\n").into(),
                )],
                message: None,
                report: tr("No plaintext secrets. Inputs use the existing validation.", "Aucun secret en clair ; les entrées passent par la validation existante.").into(),
                ok: true,
            },
            MockSubAgent {
                engine: "claude".into(),
                agent: None,
                title: tr("Dependency audit", "Audit des dépendances").into(),
                prompt: tr(
                    "Check dependency versions and report any with known vulnerabilities.",
                    "Vérifie les versions des dépendances et signale celles qui ont une faille connue.",
                ).into(),
                cells: vec![
                    (
                        format!(
                            "print(open(\"{}\", encoding=\"utf-8\").read()[:2000])",
                            if repo.name == "inser" { "package.json" } else { "pyproject.toml" }
                        ),
                        "…\n".into(),
                    ),
                    (
                        "import subprocess\nprint(subprocess.run(['pip-audit'], capture_output=True, text=True).stderr)".into(),
                        "refused: network access is not allowed for a sub-agent\n".into(),
                    ),
                ],
                message: None,
                report: tr(
                    "The audit failed. Subagents have no network access, so the vulnerability database was unavailable.",
                    "Échec : l'audit demande le réseau, fermé aux sous-agents ; aucune base de failles n'a pu être lue.",
                ).into(),
                ok: false,
            },
        ];
        let signature = self.signature(id);
        vec![
            Step::Reasoning(tr_format!(
                "You asked: “{}”. I’ll assign one review to a subagent, then run three checks in parallel. They’ll read {} without making changes.",
                "La demande : « {} ». Je confie d'abord une relecture à un sous-agent, puis trois lectures en parallèle ; ils lisent {} sans rien modifier.",
                short(consigne, 70),
                repo.name
            )),
            Step::Delegate(vec![review]),
            say(
                tr(
                    "The first review is complete. I’m starting three parallel checks.",
                    "La relecture est faite. Je lance trois lectures en parallèle.",
                ),
                Some(MessageKind::Progress),
            ),
            Step::Delegate(batch),
            say(
                tr_format!(
                    "Two of three checks completed. The tests miss the empty case, and the security review found no issues. The dependency audit failed without network access.{signature}",
                    "Deux lectures sur trois ont abouti : les tests ne couvrent pas l'entrée vide, et la revue de sécurité ne relève rien. L'audit des dépendances a échoué faute d'accès au réseau.{signature}"
                ),
                Some(MessageKind::Final),
            ),
        ]
    }

    // ---------- mission ----------

    /// Le tour d'un coordinateur à qui l'on demande une mission.
    fn mission_script(&mut self, id: &str, consigne: &str) -> Vec<Step> {
        let Some(rec) = self.tasks.get(id) else { return vec![] };
        let reasoning = Step::Reasoning(tr_format!(
            "You asked: “{}”. I’ll split the work among workers, each in a separate worktree.",
            "La demande : « {} ». Je la découpe en tâches confiées à des travailleurs, chacun dans son worktree.",
            short(consigne, 70)
        ));
        if !rec.workers {
            return vec![
                reasoning,
                say(
                    tr(
                        "Workers require a worktree session started or resumed with Workers enabled in Settings → New sessions. I can do the work here if you prefer.",
                        "Je n'ai pas les outils des travailleurs dans cette session : il faut une session en worktree, démarrée ou reprise avec le réglage « Travailleurs » (Réglages → Nouvelles sessions). Je peux faire le travail moi-même si tu préfères.",
                    ),
                    Some(MessageKind::Final),
                ),
            ];
        }
        if rec.mode == PermissionMode::Plan {
            return vec![
                reasoning,
                say(
                    tr(
                        "Plan mode can’t start workers. Switch to Auto or Yolo to set up the plan.",
                        "En mode Plan, je ne peux pas lancer de travailleurs : passe en Auto ou Yolo pour que je déclare le plan.",
                    ),
                    Some(MessageKind::Final),
                ),
            ];
        }
        if let Some(m) = rec.mission.as_ref().filter(|m| m.nodes.iter().any(|n| !m.accepted.contains_key(&n.id))) {
            return vec![
                reasoning,
                say(
                    tr_format!(
                        "Plan {} is still in progress. A new plan can start when it finishes.",
                        "Le plan {} n'est pas fini : un nouveau plan sera possible après lui.",
                        m.plan
                    ),
                    Some(MessageKind::Final),
                ),
            ];
        }
        if rec.spawned + 4 > 8 {
            return vec![
                reasoning,
                say(
                    tr(
                        "This session has already started 8 workers. I’ll finish the remaining tasks myself.",
                        "Cette session a déjà lancé ses 8 travailleurs : je fais la suite moi-même.",
                    ),
                    Some(MessageKind::Final),
                ),
            ];
        }
        let lose = LOST_ANSWER.is_match(consigne);
        let advance = if self.flag_on("plan.auto-advance") {
            tr("The plan advances automatically as tasks finish", "Il avance de lui-même à mesure que les tâches finissent")
        } else {
            tr("The plan advances whenever I wait", "Il avance à chaque attente de ma part")
        };
        let signature = self.signature(id);
        vec![
            reasoning,
            Step::Plan,
            Step::Spawn,
            say(
                tr_format!(
                    "Plan created. “Data schema” comes first, then “Export route” and “Export tests”. {advance}. The performance audit runs in parallel.{}{signature}",
                    "Le plan est déclaré : « Schéma des données » d'abord, puis « Route d'export » et « Tests de l'export ». {advance} ; l'audit des performances part à côté.{}{signature}",
                    if lose {
                        tr(" (The first assembly response will be lost.)", " (Le premier assemblage perdra sa réponse.)")
                    } else {
                        ""
                    }
                ),
                Some(MessageKind::Final),
            ),
        ]
    }

    /// Un événement du journal du coordinateur (`plan.*`, `worker.*`).
    pub fn mission_event(&mut self, id: &str, kind: &str, payload: Value) {
        self.seq += 1;
        let (seq, clock) = (self.seq, self.clock);
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let turn = (rec.turn != 0).then_some(rec.turn);
        if let Some(m) = rec.mission.as_mut() {
            m.events.push(JournalEvent { seq, ts_ms: clock, task_id: id.into(), turn, kind: kind.into(), payload: to_map(&payload) });
        }
    }

    /// `plan_tasks` : l'appel, `plan.declared`, les tâches sans dépendance lancées, la réponse.
    fn declare_plan(&mut self, id: &str) {
        if self.run_mut(id).is_none() {
            return;
        }
        let call = self.tool_use_id(id);
        let Some(rec) = self.tasks.get(id) else { return };
        let nodes = mission_nodes(&rec.repo);
        let declared: Vec<Value> =
            nodes.iter().map(|n| json!({ "id": n.id, "title": n.title, "prompt": n.prompt, "after": n.after })).collect();
        let base = rec.repo.base.clone();
        let last_user = rec
            .transcript
            .iter()
            .rev()
            .find(|e| e.role == Role::User)
            .and_then(|e| e.content.iter().find_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None }))
            .unwrap_or_default();
        self.event(
            id,
            vec![(
                Role::Assistant,
                vec![Block::ToolUse { id: call.clone(), name: "plan_tasks".into(), input: json!({ "tasks": declared }), executor: Executor::Harness }],
                None,
            )],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = Some(call.clone());
        }
        let automatic = self.flag_on("plan.auto-advance");
        let Some(rec) = self.tasks.get_mut(id) else { return };
        let events = rec.mission.take().map(|m| m.events).unwrap_or_default();
        let plan = format!("p{}", events.iter().filter(|e| e.kind == "plan.declared").count() + 1);
        rec.mission = Some(MissionRec {
            plan: plan.clone(),
            automatic,
            nodes: nodes.clone(),
            started: HashSet::new(),
            accepted: HashMap::new(),
            events,
            proposed: None,
            materialized: false,
            lose: LOST_ANSWER.is_match(&last_user),
        });
        let mut payload = json!({ "toolId": call, "plan": plan, "nodes": declared });
        if automatic {
            payload["automatic"] = json!({ "base": base });
        }
        self.mission_event(id, "plan.declared", payload);
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| {
            for node in nodes.iter().filter(|n| n.after.is_empty()) {
                s.start_node(&task, node, Some(&call));
            }
            s.event(
                &task,
                vec![(
                    Role::Tool,
                    vec![Block::ToolResult {
                        tool_use_id: call.clone(),
                        status: "ok".into(),
                        output: Some(format!("plan {plan} declared: {} tasks", nodes.len())),
                        error: None,
                        images: None,
                    }],
                    None,
                )],
                true,
            );
            if let Some(run) = s.run_mut(&task) {
                run.pending_tool = None;
            }
            s.next(&task);
        });
    }

    /// `spawn_task` : un travailleur seul (`worker.spawned` sans plan), qui ne démarre pas.
    fn spawn_solo(&mut self, id: &str) {
        let worker_spec = solo();
        if self.run_mut(id).is_none() {
            return;
        }
        let call = self.tool_use_id(id);
        self.event(
            id,
            vec![(
                Role::Assistant,
                vec![Block::ToolUse {
                    id: call.clone(),
                    name: "spawn_task".into(),
                    input: json!({ "title": worker_spec.title, "prompt": worker_spec.prompt }),
                    executor: Executor::Harness,
                }],
                None,
            )],
            true,
        );
        if let Some(run) = self.run_mut(id) {
            run.pending_tool = Some(call.clone());
        }
        let task = id.to_string();
        self.later(id, DELAY_ENTRY, move |s| {
            let worker = s.spawn_worker(&task, worker_spec.title, worker_spec.prompt, None, Some(&call), Some(worker_spec.error));
            s.event(
                &task,
                vec![(
                    Role::Tool,
                    vec![Block::ToolResult {
                        tool_use_id: call.clone(),
                        status: "ok".into(),
                        output: Some(format!("worker {worker} started")),
                        error: None,
                        images: None,
                    }],
                    None,
                )],
                true,
            );
            if let Some(run) = s.run_mut(&task) {
                run.pending_tool = None;
            }
            s.next(&task);
        });
    }

    /// Une tâche du plan démarre : `plan.attempt_intent`, son travailleur, `plan.node` en cours.
    fn start_node(&mut self, id: &str, node: &MockNode, tool: Option<&str>) {
        let Some(m) = self.tasks.get_mut(id).and_then(|r| r.mission.as_mut()) else { return };
        if !m.started.insert(node.id.clone()) {
            return;
        }
        let plan = m.plan.clone();
        self.mission_event(id, "plan.attempt_intent", json!({ "plan": plan, "node": node.id, "attempt": 1 }));
        let worker = self.spawn_worker(id, &node.title, &node.prompt, Some((plan.clone(), node.id.clone())), tool, None);
        self.mission_event(id, "plan.node", json!({ "plan": plan, "node": node.id, "task": worker, "state": "working" }));
    }

    /// Un travailleur : une vraie tâche `<coordinateur>-w<n>`, annoncée chez le coordinateur, puis
    /// son premier tour. Rend son id.
    fn spawn_worker(
        &mut self,
        id: &str,
        title: &str,
        prompt: &str,
        slot: Option<(String, String)>,
        tool: Option<&str>,
        fail: Option<&str>,
    ) -> String {
        let Some(rec) = self.tasks.get_mut(id) else { return String::new() };
        rec.spawned += 1;
        let worker_id = format!("{id}-w{}", rec.spawned);
        let (repo, engine, mode, model, effort, in_run) =
            (rec.repo.clone(), rec.view.engine.clone(), rec.mode, rec.model.clone(), rec.effort.clone(), rec.run.is_some());
        if self.create(&worker_id, repo, &engine, mode, Placement::Worktree).is_err() {
            return worker_id;
        }
        if let Some(w) = self.tasks.get_mut(&worker_id) {
            w.model = model;
            w.effort = effort;
            w.worker = Some(WorkerLink {
                coordinator: id.into(),
                title: title.into(),
                plan: slot.as_ref().map(|s| s.0.clone()),
                node: slot.as_ref().map(|s| s.1.clone()),
                fail: fail.map(str::to_string),
            });
        }
        let worker_engine = self.tasks.get(&worker_id).map(|w| w.view.engine.clone()).unwrap_or_default();
        let mut payload = Map::new();
        if let Some(t) = tool {
            payload.insert("toolId".into(), json!(t));
        }
        payload.insert("task".into(), json!(worker_id));
        payload.insert("title".into(), json!(title));
        payload.insert("engine".into(), json!(worker_engine));
        payload.insert("prompt".into(), json!(prompt));
        payload.insert("mode".into(), json!(mode.as_str()));
        if let Some((plan, node)) = &slot {
            payload.insert("plan".into(), json!(plan));
            payload.insert("node".into(), json!(node));
        }
        self.mission_event_or_create(id, "worker.spawned", Value::Object(payload));
        self.notice(id, "worker.spawned", &format!("{worker_engine} · {title} · {worker_id}"), in_run);
        if let Some(w) = self.tasks.get_mut(&worker_id) {
            w.view.state = TaskState::Starting;
        }
        self.status(&worker_id);
        match fail {
            Some(error) => self.fail_at_start(&worker_id, prompt, error),
            None => self.open(&worker_id, prompt, true, prompt.to_string(), None),
        }
        worker_id
    }

    /// `worker.spawned` d'un travailleur seul arrive aussi au journal du coordinateur sans plan :
    /// le journal de mission est créé au besoin.
    fn mission_event_or_create(&mut self, id: &str, kind: &str, payload: Value) {
        if self.tasks.get(id).is_some_and(|r| r.mission.is_none()) {
            // Sans plan déclaré, `missionEvent` du TypeScript ne journalise rien.
            return;
        }
        self.mission_event(id, kind, payload);
    }

    /// Le tour d'un travailleur : repérer, écrire (le chemin protégé d'`export` sur carte), rendre compte.
    fn worker_script(&mut self, id: &str, consigne: &str) -> Vec<Step> {
        let Some(rec) = self.tasks.get(id) else { return vec![] };
        let link = rec.worker.clone();
        let node = link
            .as_ref()
            .and_then(|l| self.tasks.get(&l.coordinator))
            .and_then(|c| c.mission.as_ref())
            .and_then(|m| m.nodes.iter().find(|n| Some(&n.id) == link.as_ref().and_then(|l| l.node.as_ref())).cloned());
        let file = node.as_ref().map(|n| n.file.clone()).unwrap_or_else(|| rec.repo.files.first().cloned().unwrap_or_default());
        let change = make_change(&file, &keyword(consigne), 30 + 10 * rec.spawned as i64);
        let mut steps = vec![
            Step::Reasoning(tr_format!(
                "My task: “{}”. I’ll start in the coordinator’s folder and change only what the task requires.",
                "Ma tâche : « {} ». Je pars du dossier du coordinateur, je n'écris que ce qu'elle demande.",
                short(consigne, 70)
            )),
            Step::Cell(CellStep {
                code: format!("from pathlib import Path\np = Path(\"{file}\")\ntermorcharness.write_file(str(p), p.read_text(encoding=\"utf-8\"))\nprint(\"écrit\", p)"),
                output: tr_format!("wrote {file} (+{} −{})\n", "écrit {file} (+{} −{})\n", change.add, change.del),
                change: Some(change.clone()),
                service: None,
                asks: None,
            }),
        ];
        if node.as_ref().is_some_and(|n| n.asks) {
            steps.push(Step::Cell(CellStep {
                code: format!("termorcharness.write_file({}, \"name: export\\n\")", quoted(PROTECTED_PATH)),
                output: tr_format!("wrote {PROTECTED_PATH}\n", "écrit {PROTECTED_PATH}\n"),
                change: None,
                service: None,
                asks: Some(PROTECTED_PATH.into()),
            }));
        }
        steps.push(say(tr_format!("Updated `{file}` (+{} −{}).", "Fait : `{file}` est modifié (+{} −{}).", change.add, change.del), Some(MessageKind::Final)));
        steps
    }

    /// Un travailleur d'un plan a fini son tour : sa tâche acceptée, puis celles qui n'attendaient qu'elle.
    fn worker_settled(&mut self, id: &str) {
        let Some(rec) = self.tasks.get(id) else { return };
        let Some(link) = rec.worker.clone() else { return };
        let commit = rec.changes.checkpoint.clone().unwrap_or_else(|| rec.repo.base.clone());
        let (turn, base) = (rec.turn, rec.repo.base.clone());
        let Some(node) = link.node.clone() else { return };
        let Some(m) = self.tasks.get_mut(&link.coordinator).and_then(|c| c.mission.as_mut()) else { return };
        if link.plan.as_deref() != Some(m.plan.as_str()) || m.accepted.contains_key(&node) {
            return;
        }
        m.accepted.insert(node.clone(), commit.clone());
        let plan = m.plan.clone();
        let ready: Vec<MockNode> = m.nodes.iter().filter(|n| n.after.iter().all(|a| m.accepted.contains_key(a))).cloned().collect();
        self.mission_event(
            &link.coordinator,
            "plan.node",
            json!({
                "plan": plan, "node": node, "task": id, "state": "done",
                "accepted": { "attempt": 1, "turn": turn, "base": base, "commit": commit }
            }),
        );
        for n in ready {
            self.start_node(&link.coordinator, &n, None);
        }
    }

    /// Ligne de fin de tour : le modèle et l'effort qui ont servi (rien sans modèle connu).
    fn signature(&self, id: &str) -> String {
        let Some(rec) = self.tasks.get(id) else { return String::new() };
        let Some(model) = &rec.model else { return String::new() };
        let info = models(&rec.view.engine).unwrap_or_default().into_iter().find(|m| &m.id == model);
        let effort = rec.effort.clone().or_else(|| info.as_ref().and_then(|i| i.default_effort.clone()));
        let name = info.map(|i| i.name).unwrap_or_else(|| model.clone());
        format!("\n\n_{name}{}_", effort.map(|e| format!(" · effort {e}")).unwrap_or_default())
    }

    /// Rejoue `steps[0..up_to)` sans minuterie ni delta (données de démonstration).
    fn replay(&mut self, id: &str, consigne: &str, up_to: usize) -> Vec<Step> {
        let Some(rec) = self.tasks.get_mut(id) else { return vec![] };
        rec.turn += 1;
        let steps = self.script(id, consigne);
        let run = self.new_run(steps.clone());
        if let Some(rec) = self.tasks.get_mut(id) {
            rec.run = Some(run);
        }
        self.event(id, vec![(Role::User, vec![Block::text(consigne)], None)], true);
        let mut at = 0;
        while at < up_to.min(steps.len()) {
            if let Some(run) = self.run_mut(id) {
                run.at = at;
            }
            self.clock += DELAY_ENTRY * 4;
            match steps[at].clone() {
                Step::Reasoning(text) => {
                    self.event(id, vec![(Role::Assistant, vec![Block::Reasoning { text }], None)], true);
                }
                Step::Say { text, message } => {
                    self.event(id, vec![(Role::Assistant, vec![Block::text(text)], message)], true);
                }
                Step::Delegate(agents) => {
                    let call = self.tool_use_id(id);
                    self.event(
                        id,
                        vec![(
                            Role::Assistant,
                            vec![Block::ToolUse { id: call.clone(), name: "delegate".into(), input: delegate_input(&agents), executor: Executor::Harness }],
                            None,
                        )],
                        true,
                    );
                    for block in delegate_blocks(&call, &agents) {
                        self.clock += DELAY_CELL;
                        self.event(id, vec![(Role::System, vec![block], None)], true);
                    }
                    let (status, output) = delegate_report(&agents);
                    self.event(
                        id,
                        vec![(Role::Tool, vec![Block::ToolResult { tool_use_id: call, status, output: Some(output), error: None, images: None }], None)],
                        true,
                    );
                }
                Step::Goal { kind, text, change } => {
                    if let Some(g) = self.tasks.get_mut(id).and_then(|r| r.goal.as_mut()) {
                        if let Some(c) = change.claim {
                            g.state.claim = Some(c);
                        }
                        if let Some(st) = change.status {
                            g.state.status = st;
                        }
                        if let Some(r) = change.reason {
                            g.state.reason = Some(r);
                        }
                    }
                    self.notice(id, kind, &text, true);
                }
                Step::Plan | Step::Spawn | Step::Question => {}
                Step::Cell(step) => {
                    self.use_tool(id, &step);
                    self.clock += DELAY_CELL * 3;
                    let tool = self.run_mut(id).and_then(|r| r.pending_tool.clone()).unwrap_or_default();
                    self.event(
                        id,
                        vec![(Role::Tool, vec![Block::ToolResult { tool_use_id: tool, status: "ok".into(), output: Some(step.output.clone()), error: None, images: None }], None)],
                        true,
                    );
                    if let Some(run) = self.run_mut(id) {
                        run.pending_tool = None;
                    }
                    if let Some(change) = &step.change {
                        self.apply_change(id, change);
                    }
                }
            }
            at += 1;
        }
        if let Some(run) = self.run_mut(id) {
            run.at = at;
        }
        if at >= steps.len() {
            self.checkpoint(id);
            if let Some(rec) = self.tasks.get_mut(id) {
                rec.run = None;
            }
        }
        steps
    }

    fn load_fixtures(&mut self) {
        let repos = mock_repos();
        let (inser, harness, atelier) = (repos[0].clone(), repos[1].clone(), repos[2].clone());
        // Les dates restent relatives au lancement. Les identifiants sont stables pour
        // conserver les brouillons, la session sélectionnée et les tests de démonstration.
        let epoch = self.clock;
        self.clock = epoch - 3 * 3_600_000;
        // Dans l'app, les sessions de démonstration sont espacées d'une demi-heure comme
        // leurs identifiants. Les scénarios déterministes conservent leur pas de dix minutes.
        let spacing = if self.now.is_some() { 30 * 60_000 } else { 10 * 60_000 };
        let at = |s: &mut State, id: &str, state: TaskState| {
            if let Some(rec) = s.tasks.get_mut(id) {
                rec.view.state = state;
            }
            s.clock += spacing;
        };
        let model = |s: &mut State, id: &str, m: &str| {
            if let Some(rec) = s.tasks.get_mut(id) {
                rec.model = Some(m.into());
            }
        };

        // Idle après deux tours, en Auto.
        let idle = "desk-1795932000000-a41c09";
        let _ = self.create(idle, harness, "claude", PermissionMode::Auto, Placement::Worktree);
        model(self, idle, "claude-opus-5-5");
        self.replay(
            idle,
            tr(
                "The hub loses updates when the window reloads. Drop the closed channel cleanly.",
                "Le hub perd les updates quand la fenêtre se recharge : oublie le canal fermé proprement.",
            ),
            usize::MAX,
        );
        self.replay(idle, tr("Add a test for this case in hub.rs.", "Ajoute un test pour ce cas dans hub.rs."), usize::MAX);
        at(self, idle, TaskState::Idle);

        // Plan : un plan, rien d'écrit.
        let plan = "desk-1795933800000-7be2d1";
        let _ = self.create(plan, atelier.clone(), "claude", PermissionMode::Plan, Placement::Worktree);
        model(self, plan, "claude-sonnet-5");
        self.replay(plan, tr("Return a clear 404 when an invoice doesn’t exist.", "Renvoie une 404 propre quand une facture n'existe pas."), usize::MAX);
        at(self, plan, TaskState::Idle);

        // Échouée au démarrage.
        let failed = "desk-1795935600000-0c93fe";
        let _ = self.create(failed, atelier, "codex", PermissionMode::Auto, Placement::Folder);
        if let Some(rec) = self.tasks.get_mut(failed) {
            rec.turn = 1;
        }
        self.event(failed, vec![(Role::User, vec![Block::text(tr("Migrate the models to SQLAlchemy 2.", "Migre les modèles vers SQLAlchemy 2."))], None)], true);
        let error = tr("Codex has no connected account on this machine. Check Settings → Agents.", "codex : aucun compte connecté sur cette machine (Réglages → Comptes)");
        self.notice(failed, "turn.failed", error, true);
        if let Some(rec) = self.tasks.get_mut(failed) {
            rec.view.error = Some(error.into());
        }
        at(self, failed, TaskState::Failed);

        // Fermée après un tour complet.
        let closed = "desk-1795937400000-d2e8a7";
        let _ = self.create(closed, inser.clone(), "claude", PermissionMode::Auto, Placement::Worktree);
        model(self, closed, "claude-sonnet-5");
        self.replay(closed, tr("Hide closed sessions on the agents board.", "Le tableau des agents doit masquer les sessions fermées."), usize::MAX);
        // US15 en recette. Le push est déjà au journal, seule la PR a échoué.
        if std::env::var("INSER_MOCK_PUBLICATION").as_deref() == Ok("pushed")
            && let Some(rec) = self.tasks.get_mut(closed)
        {
            self.seq += 1;
            rec.delivered.push(JournalEvent {
                seq: self.seq,
                ts_ms: self.clock,
                task_id: closed.to_string(),
                turn: None,
                kind: "task.changes_published".into(),
                payload: json!({
                    "branch": "inser/task-b", "files": ["src/App.tsx"],
                    "commit": "3434bbb333333333333333333333333333333333", "base": "1212aaa222222222222222222222222222222222",
                    "checkpoint": "3434bbb333333333333333333333333333333333", "remote": "origin",
                    "pullRequest": null, "pullRequestError": "gh: HTTP 502",
                }).as_object().cloned().unwrap_or_default(),
            });
        }
        self.notice(closed, "task.closed", "task closed", false);
        at(self, closed, TaskState::Closed);

        // Carte en attente sur la cellule qui écrit.
        let asking = "desk-1795939200000-5f61b0";
        let _ = self.create(asking, inser.clone(), "codex", PermissionMode::Auto, Placement::Worktree);
        model(self, asking, "gpt-6.1-sol");
        let steps = self.replay(asking, tr("Alt+click should open the session in the other pane.", "Le raccourci Alt+clic doit ouvrir la session dans l'autre volet."), 3);
        if let Some(Step::Cell(write)) = steps.get(3).cloned() {
            if self.run_mut(asking).is_some() {
                if let Some(run) = self.run_mut(asking) {
                    run.at = 4;
                }
                self.use_tool(asking, &write);
                let card = self.card(asking, &write);
                if let Some(run) = self.run_mut(asking) {
                    run.cell = Some(write);
                    run.card = Some(card);
                }
            }
        }
        at(self, asking, TaskState::Running);

        // En cours : la première cellule tourne (reprise au premier abonnement si `live`).
        if self.now.is_some() {
            self.clock = epoch - 3_000;
        }
        let running = "desk-1795941000000-9a2c44";
        let _ = self.create(running, inser, "claude", PermissionMode::Full, Placement::Worktree);
        model(self, running, "claude-opus-5-5");
        let steps = self.replay(running, tr("Connect Agents mode to the termorcharness client.", "Branche le mode Agents sur le client termorcharness."), 1);
        if let Some(Step::Cell(first)) = steps.get(1).cloned() {
            if self.run_mut(running).is_some() {
                if let Some(run) = self.run_mut(running) {
                    run.at = 2;
                }
                self.use_tool(running, &first);
                if let Some(run) = self.run_mut(running) {
                    run.cell = Some(first);
                }
            }
        }
        at(self, running, TaskState::Running);

        self.clock = epoch;
    }

    // ---------- lectures ----------

    /// L'état courant, tel que `subscribe` le donnerait.
    pub fn snapshot(&self) -> Snapshot {
        let mut cards: Vec<Card> = self.tasks.values().filter_map(|t| t.run.as_ref().and_then(|r| r.card.clone())).collect();
        cards.sort_by(|a, b| a.id.cmp(&b.id));
        let questions = self.tasks.values().filter_map(|t| t.run.as_ref().and_then(|r| r.question.clone())).collect();
        Snapshot { tasks: self.tasks.values().map(|t| t.view.clone()).collect(), cards, questions }
    }

    /// Au premier abonnement (`live`) : une cellule en cours sans carte finit, et le tour reprend.
    pub fn go_live(&mut self) {
        if !self.live || self.started {
            return;
        }
        self.started = true;
        let ids: Vec<String> = self.tasks.keys().cloned().collect();
        for id in ids {
            let resume = self
                .run_mut(&id)
                .filter(|r| r.card.is_none() && r.timer.is_none() && r.cell.is_some())
                .and_then(|r| r.cell.take());
            if let Some(cell) = resume {
                let task = id.clone();
                self.later(&id, DELAY_CELL, move |s| s.finish_cell(&task, cell));
            }
        }
    }

    /// Où travaille la tâche simulée : son worktree dans les données du harness, ou le dossier lui-même.
    pub fn folder_of(rec: &TaskRecord) -> String {
        if rec.placement == Placement::Worktree {
            format!("{DATA_DIR}\\worktrees\\{}", rec.view.task_id)
        } else {
            rec.repo.path.clone()
        }
    }
}

/// Une consigne qui demande des sous-agents : le scénario de délégation.
static APPROVAL: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)approbation|approval").expect("motif"));

static DELEGATION: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)sous-agents?|d[ée]l[ée]gu|delegate").expect("motif"));

/// La consigne nomme l'identité, comme un mot entier (`(^|[^\w-])nom($|[^\w-])`).
fn names_identity(consigne: &str, name: &str) -> bool {
    let pattern = format!(r"(?i)(^|[^\w-]){}($|[^\w-])", regex::escape(name));
    regex::Regex::new(&pattern).is_ok_and(|re| re.is_match(consigne))
}

/// Un modèle déclaré, tel que `harness_models` le rend : ni effort ni mode rapide, les quatre modes.
pub(super) fn declared_model_info(label: &str, m: &EndpointModel) -> ModelInfo {
    let name = m.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| m.id.clone());
    let context_window = m.context_tokens.filter(|c| *c > 0);
    let via = if label.trim().is_empty() {
        tr("the OpenAI-compatible endpoint", "le point d’accès compatible OpenAI")
    } else {
        label.trim()
    };
    ModelInfo {
        id: m.id.clone(),
        resolved_id: None,
        name,
        context_window,
        description: match context_window {
            Some(c) => tr_format!("Via {via} · {}K context", "Via {via} · contexte {} k", c / 1000),
            None => format!("Via {via}"),
        },
        efforts: vec![],
        default_effort: None,
        fast: None,
        modes: ALL_MODES.to_vec(),
    }
}
