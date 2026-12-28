//! Les missions d'une session (port de `thread/mission.ts`) : ses appels `spawn_task` et
//! `plan_tasks`, et chaque plan reconstruit depuis le journal du coordinateur, comme Codescape
//! (`thread/mission.rs`). Formats du harness (tag `v0.2.4`) : `plan.declared`,
//! `plan.attempt_intent`, `worker.spawned`, `plan.node`, `plan.held`, `worker.stopped`,
//! `plan.revision_proposed` et `plan.revised`. Un travailleur est une vraie tâche, d'id
//! `<coordinateur>-w<n>`. Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

pub mod revision;

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::agents::{bounded, strip_ansi};
use crate::harness::{Block, Entry, JournalEvent, Role, TaskState, WorkerSessions};

/// Les types que l'inspecteur relit ; 16 au plus pour `harness_journal`.
pub const MISSION_EVENTS: [&str; 8] = [
    "plan.declared",
    "plan.attempt_intent",
    "plan.node",
    "plan.held",
    "worker.spawned",
    "worker.stopped",
    "plan.revision_proposed",
    "plan.revised",
];

/// Une tâche du plan, ou le travailleur d'un `spawn_task`, telle que le journal la dit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MissionNode {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub after: Vec<String>,
    /// Numéro fourni par le journal de l'hôte, jamais déduit du nombre de sessions.
    pub attempt: Option<u64>,
    /// La tâche du travailleur, une fois lancé.
    pub task: Option<String>,
    /// `working`, `waiting_for_user`, `done`, `failed`, `interrupted`, `uncertain`, ou vide (en attente).
    pub state: String,
    pub reason: Option<String>,
    /// Le commit accepté (`plan.node.accepted.commit`) : le nœud ne bouge plus.
    pub checkpoint: Option<String>,
}

/// Ce qu'un appel a lancé : son plan (`p<n>`), s'il est automatique, ses tâches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MissionView {
    pub plan: Option<String>,
    pub automatic: bool,
    pub nodes: Vec<MissionNode>,
}

static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

/// L'objet d'une valeur, sinon un objet vide.
pub(crate) fn obj(v: Option<&Value>) -> &Map<String, Value> {
    v.and_then(Value::as_object).unwrap_or(&EMPTY)
}

/// Une chaîne non vide du payload, sinon `None` (Codescape : `word`).
pub(crate) fn word(p: &Map<String, Value>, key: &str) -> Option<String> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Présent et non `null`.
fn present(v: Option<&Value>) -> bool {
    v.is_some_and(|v| !v.is_null())
}

/// Les tâches déclarées (`id` et `title` exigés) ; une seule illisible : aucune.
fn parse_nodes(raw: Option<&Value>) -> Vec<MissionNode> {
    let Some(list) = raw.and_then(Value::as_array) else { return vec![] };
    list.iter().map(|n| parse_node(Some(n))).collect::<Option<Vec<_>>>().unwrap_or_default()
}

fn parse_node(raw: Option<&Value>) -> Option<MissionNode> {
    let p = obj(raw);
    let id = p.get("id")?.as_str()?.to_string();
    let title = p.get("title")?.as_str()?.to_string();
    let prompt = match p.get("prompt") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    let after = match p.get("after") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(MissionNode { id, title, prompt, after, ..Default::default() })
}

/// Ce que l'appel `call` du tour `turn` a lancé, rejoué depuis les événements du coordinateur
/// `task` (Codescape : `Work::read`). Un `plan_tasks` : son `plan.declared`, puis les tâches de ce
/// plan (révisions approuvées comprises) ; un `spawn_task` : son `worker.spawned` hors plan. Un
/// nœud accepté, ou suivi par un autre travailleur que le sien, ne bouge plus ; un travailleur
/// arrêté (`worker.stopped`) passe en « interrompu ».
pub fn read_mission(events: &[JournalEvent], task: &str, turn: Option<i64>, call: &str) -> MissionView {
    let mut rows: Vec<&JournalEvent> = events.iter().filter(|e| e.task_id == task).collect();
    rows.sort_by_key(|e| e.seq);
    let mut work = MissionView::default();
    let mut revisions: HashMap<String, MissionNode> = HashMap::new();
    for row in rows {
        let p = &row.payload;
        let belongs = row.turn == turn && p.get("toolId").and_then(Value::as_str) == Some(call);
        let plan = if row.kind == "plan.revision_proposed" {
            obj(obj(p.get("proposal")).get("revision")).get("plan")
        } else {
            p.get("plan")
        };
        let same_plan = work.plan.is_some() && plan.and_then(Value::as_str) == work.plan.as_deref();
        match row.kind.as_str() {
            "plan.declared" => {
                if belongs {
                    work.plan = word(p, "plan");
                    work.automatic = present(p.get("automatic"));
                    work.nodes = parse_nodes(p.get("nodes"));
                }
                continue;
            }
            "plan.revision_proposed" => {
                if same_plan {
                    let id = word(p, "proposalId");
                    let node = parse_node(obj(obj(p.get("proposal")).get("revision")).get("task"));
                    if let (Some(id), Some(node)) = (id, node) {
                        revisions.insert(id, node);
                    }
                }
                continue;
            }
            "plan.revised" => {
                if same_plan
                    && let Some(id) = p.get("proposalId").and_then(Value::as_str)
                    && let Some(node) = revisions.remove(id)
                {
                    work.nodes.push(node);
                }
                continue;
            }
            "worker.stopped" => {
                let stopped = p.get("task").and_then(Value::as_str);
                if let Some(node) = work
                    .nodes
                    .iter_mut()
                    .find(|n| n.task.is_some() && n.task.as_deref() == stopped && n.checkpoint.is_none()
                        && !matches!(n.state.as_str(), "done" | "failed"))
                {
                    node.state = "interrupted".into();
                    node.reason = word(p, "reason");
                }
                continue;
            }
            _ => {}
        }
        if row.kind == "worker.spawned" && belongs && work.plan.is_none() && !present(p.get("plan")) {
            if let Some(id) = word(p, "task") {
                work.nodes.push(MissionNode {
                    title: word(p, "title").unwrap_or_else(|| id.clone()),
                    prompt: word(p, "prompt").unwrap_or_default(),
                    task: Some(id.clone()),
                    state: "working".into(),
                    id,
                    ..Default::default()
                });
            }
            continue;
        }
        if !same_plan || !["plan.attempt_intent", "plan.node", "plan.held", "worker.spawned"].contains(&row.kind.as_str()) {
            continue;
        }
        let node_id = p.get("node").and_then(Value::as_str);
        let Some(node) = work.nodes.iter_mut().find(|n| Some(n.id.as_str()) == node_id) else { continue };
        let worker = word(p, "task");
        if node.checkpoint.is_some() || (node.task.is_some() && worker.is_some() && node.task != worker) {
            continue;
        }
        match row.kind.as_str() {
            "worker.spawned" => {
                node.task = worker;
                node.state = "working".into();
                node.reason = None;
            }
            "plan.attempt_intent" => {
                if node.task.is_none() {
                    node.attempt = p.get("attempt").and_then(Value::as_u64).filter(|n| *n > 0);
                    node.state = "uncertain".into();
                    node.reason = None;
                }
            }
            "plan.held" => node.reason = word(p, "reason"),
            _ => {
                if let Some(state) = word(p, "state") {
                    node.state = state;
                    node.reason = word(p, "error").or_else(|| word(p, "request"));
                    node.checkpoint = word(obj(p.get("accepted")), "commit");
                }
            }
        }
    }
    work
}

/// Le journal détermine quels travailleurs appartiennent à cet appel. La liste du
/// coordinateur précise leur état actuel sans mélanger les autres missions, ni confondre
/// le dernier checkpoint d'un travailleur avec un checkpoint accepté par le plan.
pub fn apply_worker_states(view: &mut MissionView, current: &WorkerSessions) {
    for node in &mut view.nodes {
        let Some(id) = &node.task else { continue };
        let Some(worker) = current.workers.iter().find(|worker| worker.task_id == *id) else { continue };
        if node.checkpoint.is_some() {
            continue;
        }
        match worker.state.as_str() {
            "starting" | "working" | "queued" | "waiting_for_user" | "done" | "failed" | "interrupted" => {
                if node.state != worker.state || worker.detail.is_some() {
                    node.reason = worker.detail.as_deref().map(strip_ansi);
                }
                node.state.clone_from(&worker.state);
            }
            _ => {}
        }
    }
}

/// Ce que la fenêtre sait de la session d'un travailleur ; `None` : inconnue ici.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerSession {
    pub state: TaskState,
    pub asking: bool,
}

/// L'état d'une tâche dit en français (Codescape : `Node::label`).
pub fn node_label(node: &MissionNode, worker: Option<WorkerSession>) -> &'static str {
    match node.state.as_str() {
        "done" if node.checkpoint.is_some() => tr("Accepted", "Accepté"),
        "done" => tr("Done", "Terminé"),
        "failed" => tr("Failed", "En échec"),
        "interrupted" => tr("Interrupted", "Interrompu"),
        "uncertain" => tr("Start unconfirmed", "Lancement à confirmer"),
        "starting" => tr("Starting", "Démarrage"),
        "queued" => tr("Queued", "En file"),
        "waiting_for_user" => tr("Waiting for an answer", "Attend une réponse"),
        "working" => {
            if worker.is_some_and(|w| w.asking) {
                return tr("Needs approval", "Attend une autorisation");
            }
            match worker.map(|w| w.state) {
                Some(TaskState::Idle) => tr("Waiting", "En attente"),
                Some(TaskState::Failed) => tr("Failed", "En échec"),
                Some(TaskState::Closed) => tr("Closed", "Fermé"),
                _ => tr("In progress", "En cours"),
            }
        }
        _ if node.reason.is_some() => tr("Blocked", "Bloqué"),
        _ => tr("Waiting", "En attente"),
    }
}

// ---------- appels du fil ----------

/// Le nom d'un outil sans le préfixe MCP du noyau (`mcp__kernel__spawn_task`).
pub fn bare_tool(name: &str) -> &str {
    name.strip_prefix("mcp__kernel__").unwrap_or(name)
}

/// Un appel qui lance du travail : un travailleur (`spawn_task`) ou un plan (`plan_tasks`).
pub fn is_mission_tool(name: &str) -> bool {
    matches!(bare_tool(name), "spawn_task" | "plan_tasks")
}

/// Le titre d'une ligne de mission : « Plan de la mission », ou le titre donné au travailleur.
pub fn call_title(plan: bool, input: &Value) -> String {
    if plan {
        return tr("Mission plan", "Plan de la mission").into();
    }
    match input.get("title").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => strip_ansi(t).trim().to_string(),
        _ => tr("Worker", "Travailleur").into(),
    }
}

/// Les tâches qu'un `plan_tasks` déclare (son entrée), avant toute lecture du journal.
pub fn planned_total(input: &Value) -> usize {
    input.get("tasks").and_then(Value::as_array).map_or(0, Vec::len)
}

/// Un appel de mission du fil : son id, le tour qui l'a fait, son titre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionCall {
    pub call_id: String,
    pub turn: Option<i64>,
    pub plan: bool,
    pub title: String,
    pub total: usize,
    pub ts: i64,
}

/// Les appels `spawn_task` et `plan_tasks` de la session, dans l'ordre du fil.
pub fn mission_calls(entries: &[Entry]) -> Vec<MissionCall> {
    let mut out = vec![];
    // L'identifiant d'un appel peut être réutilisé après la reprise du coordinateur.
    let mut seen = HashSet::new();
    for entry in entries {
        for b in &entry.content {
            if let Block::ToolUse { id, name, input, .. } = b
                && is_mission_tool(name)
                && seen.insert((entry.turn, id))
            {
                let plan = bare_tool(name) == "plan_tasks";
                out.push(MissionCall {
                    call_id: id.clone(),
                    turn: entry.turn,
                    plan,
                    title: call_title(plan, input),
                    total: if plan { planned_total(input) } else { 0 },
                    ts: entry.ts_ms,
                });
            }
        }
    }
    out
}

/// Où en est l'appel lui-même : il attend sa réponse, l'a eue, a échoué, ou a été coupé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Running,
    Done,
    Failed,
    Cut,
}

/// Teinte d'une ligne de mission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionTone {
    Accent,
    Danger,
    Muted,
}

/// Le statut d'une ligne de mission et sa teinte (Codescape : `mission_call`). `view` : ce que
/// l'onglet Mission a lu.
pub fn mission_status(
    plan: bool,
    total: usize,
    state: CallState,
    view: Option<&MissionView>,
    label_of: impl Fn(&MissionNode) -> String,
) -> (String, MissionTone) {
    let tone = match state {
        CallState::Failed | CallState::Cut => MissionTone::Danger,
        CallState::Running => MissionTone::Accent,
        CallState::Done => MissionTone::Muted,
    };
    let total = view.map_or(total, |v| v.nodes.len());
    let text = match (state, view) {
        (CallState::Failed, _) => tr("Failed", "En échec").into(),
        (CallState::Cut, _) => tr("Interrupted", "Interrompu").into(),
        (_, Some(v)) if plan && total > 0 => tr_format!("{}/{total} completed", "{}/{total} terminées", v.nodes.iter().filter(|n| n.state == "done").count()),
        (_, Some(v)) if !plan && !v.nodes.is_empty() => label_of(&v.nodes[0]),
        _ if plan && total == 1 => tr("1 task", "1 tâche").into(),
        _ if plan && total > 1 => tr_format!("{total} tasks", "{total} tâches"),
        (CallState::Running, _) => tr("Starting", "Démarrage").into(),
        _ => String::new(),
    };
    (text, tone)
}

// ---------- travailleurs ----------

/// `<coordinateur>-w<n>` (spawn.rs `free_worker_id`) : le coordinateur et le rang.
pub(super) fn worker_parts(id: &str) -> Option<(&str, u64)> {
    let at = id.rfind("-w")?;
    let (head, rest) = (&id[..at], &id[at + 2..]);
    if head.is_empty() || rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((head, rest.parse().ok()?))
}

/// Ancien journal ou charge coupée. Cet indice ne peut que retenir la demande
/// de nouveaux travailleurs, jamais attribuer un titre ou rouvrir le coordinateur.
pub(crate) fn worker_id_shape(id: &str) -> bool {
    worker_parts(id).is_some_and(|(head, n)| {
        n > 0 && !id[head.len() + 2..].starts_with('0') && crate::harness::desktop_task(head)
    })
}

/// Le coordinateur de `id` s'il est l'un des travailleurs d'une session connue, sinon `None`.
pub fn coordinator_of(id: &str, known: impl Fn(&str) -> bool) -> Option<String> {
    worker_parts(id).filter(|(c, _)| known(c)).map(|(c, _)| c.to_string())
}

/// Le rang d'un travailleur (`-w3` : 3), 0 pour une autre session.
fn rank(id: &str) -> u64 {
    worker_parts(id).map_or(0, |(_, n)| n)
}

/// La liste avec chaque travailleur juste sous son coordinateur, dans l'ordre de leur lancement ;
/// un travailleur dont le coordinateur n'est pas dans la liste garde sa place.
pub fn nest_workers(ids: &[String], parent_of: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut children: HashMap<String, Vec<&String>> = HashMap::new();
    let mut nested: HashSet<&str> = HashSet::new();
    for id in ids {
        if let Some(parent) = parent_of(id)
            && parent != *id
            && shown.contains(parent.as_str())
        {
            children.entry(parent).or_default().push(id);
            nested.insert(id);
        }
    }
    let mut out = vec![];
    for id in ids {
        if nested.contains(id.as_str()) {
            continue;
        }
        out.push(id.clone());
        if let Some(kids) = children.get(id) {
            let mut kids = kids.clone();
            kids.sort_by_key(|k| rank(k));
            out.extend(kids.into_iter().cloned());
        }
    }
    out
}

/// Le titre peut lui-même contenir le séparateur. L'identifiant final reste dans la source
/// pour rattacher le travailleur à son titre, même quand le fil ne l'affiche pas.
pub(super) fn worker_launch(text: &str) -> Option<(&str, String, &str)> {
    let (engine, rest) = text.split_once(" · ")?;
    let (title, task) = rest.rsplit_once(" · ")?;
    let title = strip_ansi(title).trim().to_string();
    let task = task.trim();
    (!task.is_empty() && !title.is_empty()).then_some((engine.trim(), title, task))
}

/// Le titre de chaque travailleur que le coordinateur a lancé, lu de ses notices
/// `worker.spawned` (`moteur · titre · tâche`), dans l'ordre du fil.
pub fn worker_titles(entries: &[Entry]) -> indexmap::IndexMap<String, String> {
    let mut out = indexmap::IndexMap::new();
    for entry in entries {
        for b in &entry.content {
            let Block::Notice { kind, text } = b else { continue };
            if kind != "worker.spawned" {
                continue;
            }
            if let Some((_, title, task)) = worker_launch(text) {
                out.insert(task.to_string(), title);
            }
        }
    }
    out
}

/// Les `n` derniers textes d'un travailleur (consignes et réponses), coupés à 4000 caractères
/// (l'original : `n = 6` par défaut).
pub fn last_texts(entries: &[Entry], n: usize) -> Vec<String> {
    worker_messages(entries, "", n).into_iter().map(|(_, text)| text).collect()
}

/// La fiche affiche déjà la consigne du plan. Seul son écho initial est omis, jamais
/// une relance ni une réponse qui la reprend. On ne parcourt que la fin des longs fils.
pub fn worker_messages(entries: &[Entry], prompt: &str, n: usize) -> Vec<(Role, String)> {
    let mut messages: Vec<_> = entries
        .iter()
        .rev()
        .flat_map(|entry| entry.content.iter().rev().filter_map(Block::message_text).map(move |text| (entry.role, text)))
        .filter(|(_, text)| !text.trim().is_empty())
        .take(n.saturating_add(1))
        .collect();
    if messages.len() > n || matches!(messages.last(), Some((Role::User, text)) if text.trim() == prompt.trim()) {
        messages.pop();
    }
    messages.into_iter().rev().map(|(role, text)| (role, bounded(text, 4000).0)).collect()
}

// ---------- assemblage (C3) ----------

/// Les 12 premiers caractères d'un commit (Codescape : `short_id`).
pub fn short_id(id: &str) -> String {
    id.chars().take(12).collect()
}

/// L'assemblage se prévisualise : plan automatique, chaque tâche acceptée.
pub fn assembly_ready(view: &MissionView) -> bool {
    view.automatic && view.plan.is_some() && !view.nodes.is_empty() && view.nodes.iter().all(|n| n.checkpoint.is_some())
}

/// La réponse s'est perdue en chemin (daemon arrêté, délai dépassé) : le harness a peut-être
/// écrit. Tout autre refus vient du harness, tel quel.
pub fn lost_answer(error: &str) -> bool {
    ["did not respond to", "harness stopped", "unreachable", "n'a pas répondu à", "s'est arrêté", "injoignable"].iter().any(|s| error.contains(s))
}

/// Le journal dit l'assemblage du candidat `candidate` écrit (`plan.assembly_materialized`,
/// charge éventuellement coupée sous `truncated`).
pub fn materialized_in(events: &[JournalEvent], candidate: &str) -> bool {
    events.iter().any(|e| {
        if e.kind != "plan.assembly_materialized" {
            return false;
        }
        if let Some(cut) = e.payload.get("truncated").and_then(Value::as_str) {
            return cut.contains(candidate);
        }
        obj(e.payload.get("proposal")).get("candidate").and_then(Value::as_str) == Some(candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Executor;
    use serde_json::json;

    fn event(seq: i64, task_id: &str, kind: &str, payload: Value, turn: Option<i64>) -> JournalEvent {
        JournalEvent {
            seq,
            ts_ms: 0,
            task_id: task_id.into(),
            turn,
            kind: kind.into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }

    /// « une mission ne rejoue que son appel et garde les checkpoints acceptés (Codescape) »
    #[test]
    fn mission_ne_rejoue_que_son_appel() {
        let parent = "coordinator";
        let t = Some(1);
        let events = vec![
            event(7, parent, "worker.stopped", json!({"task": "worker-a"}), t),
            event(1, parent, "plan.declared", json!({"plan": "p1", "toolId": "call", "automatic": {}, "nodes": [{"id": "a", "title": "Export"}, {"id": "b", "title": "Tests", "after": ["a"]}]}), t),
            event(2, parent, "plan.attempt_intent", json!({"plan": "p1", "node": "a"}), t),
            event(3, parent, "worker.spawned", json!({"plan": "p1", "node": "a", "task": "worker-a"}), t),
            event(4, parent, "plan.node", json!({"plan": "p1", "node": "a", "task": "worker-a", "state": "done", "accepted": {"commit": "abc123"}}), t),
            event(5, parent, "plan.attempt_intent", json!({"plan": "p1", "node": "b"}), t),
            event(6, "other", "worker.spawned", json!({"plan": "p1", "node": "b", "task": "other-worker"}), t),
            event(8, parent, "plan.declared", json!({"plan": "p2", "toolId": "other-call", "nodes": [{"id": "c", "title": "Unrelated"}]}), t),
            event(9, parent, "plan.revision_proposed", json!({"proposalId": "r1", "proposal": {"revision": {"plan": "p1", "task": {"id": "d", "title": "Compatibility", "after": ["b"]}}}}), t),
            event(10, parent, "plan.revised", json!({"plan": "p1", "proposalId": "r1"}), t),
        ];
        let work = read_mission(&events, parent, Some(1), "call");
        assert!(work.automatic);
        assert_eq!(work.plan.as_deref(), Some("p1"));
        assert_eq!(work.nodes.len(), 3);
        assert_eq!(work.nodes[0].checkpoint.as_deref(), Some("abc123"));
        assert_eq!(work.nodes[0].state, "done");
        assert_eq!(work.nodes[1].state, "uncertain");
        assert_eq!(work.nodes[1].task, None);
        assert_eq!(work.nodes[1].after, ["a"]);
        assert_eq!(work.nodes[2].id, "d");
        assert!(read_mission(&events, parent, Some(2), "call").nodes.is_empty());
    }

    /// « un travailleur seul garde sa tâche et la raison de son arrêt (Codescape) »
    #[test]
    fn travailleur_seul() {
        let p = "coordinator";
        let work = read_mission(
            &[
                event(1, p, "worker.spawned", json!({"toolId": "call", "task": "w1", "title": "Export", "prompt": "Écris l'export"}), Some(1)),
                event(2, p, "worker.spawned", json!({"toolId": "different", "task": "w2", "title": "Tests"}), Some(1)),
                event(3, p, "worker.stopped", json!({"task": "w1", "reason": "stop"}), Some(1)),
            ],
            p,
            Some(1),
            "call",
        );
        assert_eq!(work.plan, None);
        assert!(!work.automatic);
        assert_eq!(work.nodes.len(), 1);
        let n = &work.nodes[0];
        assert_eq!((n.task.as_deref(), n.title.as_str(), n.prompt.as_str()), (Some("w1"), "Export", "Écris l'export"));
        assert_eq!((n.state.as_str(), n.reason.as_deref()), ("interrupted", Some("stop")));
    }

    /// « un plan sans `automatic` n'est pas automatique ; un nœud en attente d'une réponse garde sa demande ; un échec sa raison »
    #[test]
    fn plan_sans_automatic() {
        let p = "co";
        let work = read_mission(
            &[
                event(1, p, "plan.declared", json!({"plan": "p1", "toolId": "t", "nodes": [{"id": "a", "title": "A", "prompt": "fais a"}, {"id": "b", "title": "B"}]}), Some(1)),
                event(2, p, "worker.spawned", json!({"plan": "p1", "node": "a", "task": "co-w1", "toolId": "wait-1"}), Some(2)),
                event(3, p, "plan.node", json!({"plan": "p1", "node": "a", "task": "co-w1", "state": "waiting_for_user", "request": "run_code"}), Some(2)),
                event(4, p, "worker.spawned", json!({"plan": "p1", "node": "b", "task": "co-w2"}), Some(2)),
                event(5, p, "plan.node", json!({"plan": "p1", "node": "b", "task": "co-w2", "state": "failed", "error": "moteur indisponible"}), Some(2)),
                event(6, p, "plan.held", json!({"plan": "p1", "node": "a", "reason": "budget atteint"}), Some(2)),
                // L'arrêt global publie aussi la fermeture du travailleur déjà en échec.
                event(7, p, "worker.stopped", json!({"task":"co-w2","reason":"interrupted"}), Some(2)),
            ],
            p,
            Some(1),
            "t",
        );
        assert!(!work.automatic);
        let a = &work.nodes[0];
        assert_eq!(
            (a.task.as_deref(), a.state.as_str(), a.reason.as_deref(), a.prompt.as_str()),
            (Some("co-w1"), "waiting_for_user", Some("budget atteint"), "fais a")
        );
        let b = &work.nodes[1];
        assert_eq!((b.state.as_str(), b.reason.as_deref(), b.checkpoint.as_deref()), ("failed", Some("moteur indisponible"), None));
    }

    /// « des tâches déclarées illisibles ne donnent aucune tâche ; un journal vide, rien »
    #[test]
    fn taches_illisibles() {
        let bad = event(1, "co", "plan.declared", json!({"plan": "p1", "toolId": "t", "nodes": [{"id": "a"}]}), Some(1));
        assert!(read_mission(&[bad], "co", Some(1), "t").nodes.is_empty());
        assert_eq!(read_mission(&[], "co", None, "t"), MissionView::default());
        let e = event(1, "co", "plan.declared", json!({"plan": "p1", "toolId": "t", "nodes": []}), None);
        assert_eq!(read_mission(&[e], "co", None, "t").plan.as_deref(), Some("p1"));
    }

    fn node(state: &str) -> MissionNode {
        MissionNode { id: "a".into(), title: "A".into(), state: state.into(), ..Default::default() }
    }

    /// « libellés des états (Codescape : Node::label) »
    #[test]
    fn libelles_des_etats() {
        let w = |state, asking| Some(WorkerSession { state, asking });
        assert_eq!(node_label(&MissionNode { checkpoint: Some("c".into()), ..node("done") }, None), "Accepted");
        assert_eq!(node_label(&node("done"), None), "Done");
        assert_eq!(node_label(&node("failed"), None), "Failed");
        assert_eq!(node_label(&node("interrupted"), None), "Interrupted");
        assert_eq!(node_label(&node("uncertain"), None), "Start unconfirmed");
        assert_eq!(node_label(&node("waiting_for_user"), None), "Waiting for an answer");
        assert_eq!(node_label(&node("working"), w(TaskState::Running, true)), "Needs approval");
        assert_eq!(node_label(&node("working"), w(TaskState::Idle, false)), "Waiting");
        assert_eq!(node_label(&node("working"), w(TaskState::Failed, false)), "Failed");
        assert_eq!(node_label(&node("working"), w(TaskState::Closed, false)), "Closed");
        assert_eq!(node_label(&node("working"), w(TaskState::Running, false)), "In progress");
        assert_eq!(node_label(&node("working"), None), "In progress");
        assert_eq!(node_label(&MissionNode { reason: Some("budget".into()), ..node("") }, None), "Blocked");
        assert_eq!(node_label(&node(""), None), "Waiting");
    }

    fn entry(seq: i64, content: Vec<Block>, turn: Option<i64>, role: Role) -> Entry {
        Entry { v: 1, seq, ts_ms: seq * 10, turn, role, message: None, content, origin: None }
    }

    fn tool(id: &str, name: &str, input: Value) -> Block {
        Block::ToolUse { id: id.into(), name: name.into(), input, executor: Executor::Engine }
    }

    /// « les appels de mission du fil : plan ou travailleur, préfixe MCP compris, titre et nombre de tâches »
    #[test]
    fn appels_de_mission() {
        let entries = vec![
            entry(1, vec![tool("p", "plan_tasks", json!({"tasks": [{"id": "a"}, {"id": "b"}]}))], Some(2), Role::Assistant),
            entry(2, vec![tool("w", "mcp__kernel__spawn_task", json!({"title": "  Export CSV "}))], Some(2), Role::Assistant),
            entry(3, vec![tool("x", "run_code", json!({"code": "1"}))], Some(2), Role::Assistant),
        ];
        assert_eq!(
            mission_calls(&entries),
            vec![
                MissionCall { call_id: "p".into(), turn: Some(2), plan: true, title: "Mission plan".into(), total: 2, ts: 10 },
                MissionCall { call_id: "w".into(), turn: Some(2), plan: false, title: "Export CSV".into(), total: 0, ts: 20 },
            ]
        );
        assert!(!is_mission_tool("wait"));
        assert_eq!(call_title(false, &json!({})), "Worker");
    }

    #[test]
    fn dev_ins_222_un_appel_par_identifiant_et_par_tour() {
        let spawn = |seq, turn, id, title| entry(seq, vec![tool(id, "spawn_task", json!({"title":title}))], turn, Role::Assistant);
        let entries = [
            spawn(337, Some(3), "commun", "Calcul"),
            spawn(349, Some(3), "autre", "Cumul"),
            spawn(485, Some(4), "commun", "Portion"),
            spawn(486, Some(4), "commun", "Portion"),
            spawn(487, None, "commun", "Ancien"),
        ];
        let calls = mission_calls(&entries);
        let shown: Vec<_> = calls.iter().map(|c| (c.turn, c.title.as_str())).collect();
        assert_eq!(shown, [(Some(3), "Calcul"), (Some(3), "Cumul"), (Some(4), "Portion"), (None, "Ancien")]);
    }

    /// « statut d'une ligne : échec et coupure d'abord, puis l'avancement lu, sinon le nombre de tâches ou Démarrage »
    #[test]
    fn statut_d_une_ligne() {
        let label = |_: &MissionNode| "In progress".to_string();
        let view = MissionView { plan: Some("p1".into()), automatic: true, nodes: vec![node("done"), node("working"), node("")] };
        assert_eq!(mission_status(true, 3, CallState::Failed, Some(&view), label), ("Failed".into(), MissionTone::Danger));
        assert_eq!(mission_status(true, 3, CallState::Cut, None, label), ("Interrupted".into(), MissionTone::Danger));
        assert_eq!(mission_status(true, 3, CallState::Done, Some(&view), label), ("1/3 completed".into(), MissionTone::Muted));
        let single = MissionView { plan: None, automatic: false, nodes: vec![node("working")] };
        assert_eq!(mission_status(false, 0, CallState::Done, Some(&single), label).0, "In progress");
        assert_eq!(mission_status(true, 1, CallState::Running, None, label), ("1 task".into(), MissionTone::Accent));
        assert_eq!(mission_status(true, 4, CallState::Done, None, label).0, "4 tasks");
        assert_eq!(mission_status(false, 0, CallState::Running, None, label).0, "Starting");
        assert_eq!(mission_status(false, 0, CallState::Done, None, label).0, "");
    }

    /// « un travailleur se rattache à son coordinateur par son id, et se range juste sous lui »
    #[test]
    fn travailleur_sous_son_coordinateur() {
        let known = |id: &str| id == "desk-1-a" || id == "desk-2-b";
        assert_eq!(coordinator_of("desk-1-a-w2", known).as_deref(), Some("desk-1-a"));
        assert_eq!(coordinator_of("desk-9-z-w1", known), None);
        assert_eq!(coordinator_of("desk-1-a", known), None);
        let parent = |id: &str| coordinator_of(id, known);
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            nest_workers(&ids(&["desk-1-a-w10", "desk-2-b", "desk-1-a-w2", "desk-1-a", "desk-9-z-w1"]), parent),
            ids(&["desk-2-b", "desk-1-a", "desk-1-a-w2", "desk-1-a-w10", "desk-9-z-w1"])
        );
        assert_eq!(nest_workers(&ids(&["desk-1-a-w1", "desk-2-b"]), parent), ids(&["desk-1-a-w1", "desk-2-b"]));
    }

    /// « titres des travailleurs lus des notices du coordinateur ; derniers textes d'un travailleur »
    #[test]
    fn titres_et_derniers_textes() {
        let notice = |t: &str| Block::Notice { kind: "worker.spawned".into(), text: t.into() };
        let entries = vec![
            entry(1, vec![notice("claude · Schéma · factures · desk-1-a-w1")], Some(1), Role::System),
            entry(2, vec![notice("illisible")], Some(1), Role::System),
        ];
        let titles: Vec<(String, String)> = worker_titles(&entries).into_iter().collect();
        assert_eq!(titles, vec![("desk-1-a-w1".to_string(), "Schéma · factures".to_string())]);
        let texts: Vec<Entry> =
            (0..8).map(|i| entry(i + 1, vec![Block::text(format!("t{i}")), Block::text(" ")], None, Role::Assistant)).collect();
        assert_eq!(last_texts(&texts, 6), ["t2", "t3", "t4", "t5", "t6", "t7"]);
    }

    #[test]
    fn fiche_sans_doublon_de_consigne_conserve_les_relances_et_le_plan() {
        let entries = [
            entry(1, vec![Block::text(" Consigne\n")], Some(1), Role::User),
            entry(2, vec![Block::text("Consigne"), Block::Plan { text: "**Plan**".into() }], Some(1), Role::Assistant),
            entry(3, vec![Block::text("Consigne")], Some(2), Role::User),
            entry(4, vec![Block::text("Suite")], Some(2), Role::Assistant),
        ];
        let messages = worker_messages(&entries, "Consigne", 6);
        assert_eq!(messages, [
            (Role::Assistant, "Consigne".into()), (Role::Assistant, "**Plan**".into()),
            (Role::User, "Consigne".into()), (Role::Assistant, "Suite".into()),
        ]);
        assert_eq!(worker_messages(&entries, "Consigne", 2), messages[2..]);
        assert!(worker_messages(&entries, "Consigne", 0).is_empty());
        assert_eq!(worker_messages(&entries[..1], "Autre", 6).len(), 1);
    }

    /// « assemblage : prêt quand chaque tâche d'un plan automatique est acceptée ; réponse perdue ; reçu au journal »
    #[test]
    fn assemblage() {
        let accepted = MissionNode { checkpoint: Some("c".into()), ..node("done") };
        let v = |automatic, nodes| MissionView { plan: Some("p1".into()), automatic, nodes };
        assert!(assembly_ready(&v(true, vec![accepted.clone(), accepted.clone()])));
        assert!(!assembly_ready(&v(false, vec![accepted.clone()])));
        assert!(!assembly_ready(&v(true, vec![accepted, node("done")])));
        assert!(!assembly_ready(&v(true, vec![])));
        assert!(lost_answer("termorcharness n'a pas répondu à harness_plan_assembly"));
        assert!(lost_answer("termorcharness s'est arrêté (voir termorcharnessd.log)"));
        assert!(!lost_answer("la proposition d’assemblage est périmée"));
        let done = |p: Value| vec![event(1, "co", "plan.assembly_materialized", p, Some(1))];
        assert!(materialized_in(&done(json!({"proposal": {"candidate": "abc"}, "checkpoint": "abc"})), "abc"));
        assert!(materialized_in(&done(json!({"truncated": "{\"proposal\":{\"candidate\":\"abc\""})), "abc"));
        assert!(!materialized_in(&done(json!({"proposal": {"candidate": "def"}})), "abc"));
    }
}
