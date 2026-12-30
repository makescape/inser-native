//! Les réglages de la machine simulée (suite de `mock.ts`) : comptes, programmes, instances de
//! fournisseur, serveurs MCP, places, budget partagé, confiance des projets, drapeaux, modules
//! expérimentaux, journal, fichiers, usage et OpenCode.

use std::collections::BTreeMap;

use inser_core::i18n::tr;

use futures::channel::oneshot;
use serde_json::{Value, json};

use super::activity::{activity_from_usage, local_activity_fixture, open_code_view, save_open_code};
use super::files::{list_mock_dir, mock_folder, read_mock_file};
use super::fixtures::*;
use super::flags::FLAG_SPECS;
use super::modules::*;
use super::redact::{MACHINE_VARIABLES, mcp_name_ok, mcp_view, parse_mcp_entry, redact_url, references};
use super::state::*;
use super::usage::{USAGE_MAX_DAYS, USAGE_SLOT, usage_fixture};
use super::util::{has_c0, has_control, is_integer, js_number, parse_url, quoted};
use crate::harness::client::{HarnessDiagnosis, JournalEvent, LocalActivityCall, is_task_id};
use crate::harness::contract::*;

/// Messages du vrai harness (logins.rs, accounts.rs de chaque moteur, maintenance/).
const REFUSE_BORROWED: &str =
    "le compte du CLI appartient à son programme : termorcharness ne le connecte, ne le déconnecte ni ne le retire";
const INVALID_LABEL: &str = "nom de compte invalide : 1 à 60 caractères, sans retour à la ligne";
pub(super) const DECLARATIVE_OFF: &str = "instance déclarative : le drapeau providers.declarative est coupé sur cette machine";
/// Plafond de jetons le plus haut accepté : un entier sûr en JSON.
const MAX_POOL_TOKENS: u64 = (1 << 53) - 1;

/// Pourquoi l'abonnement échoue, comme le Rust d'inser le dit.
pub(super) fn down_reason(down: super::MockDown) -> &'static str {
    match down {
        super::MockDown::Daemon => tr("termorcharness stopped (see termorcharnessd.log)", "termorcharness s'est arrêté (voir termorcharnessd.log)"),
        super::MockDown::Package => tr(
            "No harness package is installed and the catalog is unreachable: curl: (6) Could not resolve host: github.com",
            "aucun paquet de harness n'est installé et le catalogue est injoignable : curl: (6) Could not resolve host: github.com",
        ),
    }
}

/// Le journal simulé d'un daemon qui quitte au démarrage.
const DOWN_LOG: &str = "2026-12-04T09:12:03.114Z INFO  termorcharnessd 0.2.4+cd73e55 --stdio\n2026-12-04T09:12:03.118Z INFO  données : C:/Users/dev/AppData/Local/termorcharness\n2026-12-04T09:12:03.162Z ERROR journal.sqlite : database is locked\nError: le dossier de données est tenu par un autre termorcharnessd (pid 18244)";

/// Le diagnostic du Rust d'inser, d'après la panne simulée ; sans panne, tout va.
pub(super) fn diagnose(down: Option<super::MockDown>) -> HarnessDiagnosis {
    let step = |id: &str, label: &str, status: &str, detail: Option<&str>, excerpt: Option<&str>| {
        serde_json::from_value(json!({ "id": id, "label": label, "status": status, "detail": detail, "excerpt": excerpt }))
            .unwrap_or_else(|_| crate::harness::client::DiagnosticStep {
                id: id.into(),
                label: label.into(),
                status: crate::harness::client::DiagnosticStatus::Skipped,
                detail: None,
                excerpt: None,
            })
    };
    let package = tr("Harness package", "Paquet du harness");
    let daemon = tr("Harness daemon", "Daemon du harness");
    let steps = match down {
        Some(super::MockDown::Package) => vec![
            step("package", package, "failed", Some(tr("unusable", "inutilisable")), Some(down_reason(super::MockDown::Package))),
            step("daemon", daemon, "skipped", None, None),
        ],
        _ => vec![
            step("package", package, "ok", Some(tr("0.2.4+cd73e55 · installed", "0.2.4+cd73e55 · installé")), None),
            if down == Some(super::MockDown::Daemon) {
                step("daemon", daemon, "failed", Some(tr("stopped, exit code 1", "arrêté, code de sortie 1")), Some(DOWN_LOG))
            } else {
                step("daemon", daemon, "ok", Some(tr("running", "en marche")), None)
            },
        ],
    };
    HarnessDiagnosis { steps, log_path: Some("C:/Users/dev/AppData/Local/inser/codeharness/termorcharnessd.log".into()), local: false }
}

fn str_of(params: &Value, key: &str) -> String {
    params.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn opt_str(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_string)
}

/// `InstanceId::parse` (providers/model.rs).
fn parse_instance_id(value: &str) -> R<String> {
    instance_id(value)
}

/// Une clé telle que tapée ou collée : rognée, sur une ligne, 512 octets au plus. L'erreur ne la contient jamais.
fn check_api_key(value: Option<&str>) -> R<()> {
    let key = value.unwrap_or_default().trim();
    if key.is_empty() {
        return Err("clé d’API absente".into());
    }
    if key.len() > 512 {
        return Err("clé d’API de plus de 512 octets".into());
    }
    if has_control(key) {
        return Err("la clé d’API contient un caractère de contrôle (retour à la ligne ?)".into());
    }
    Ok(())
}

/// L'adresse d'une instance déclarative : https, un hôte, ni identifiants, ni requête, ni fragment.
fn check_base_url(text: &str) -> R<()> {
    if text.chars().count() > 2048 || text.chars().any(|c| c.is_whitespace() || (c as u32) < 0x20 || c as u32 == 0x7f) {
        return Err("instance déclarative : baseUrl invalide".into());
    }
    let url = parse_url(text).ok_or("instance déclarative : baseUrl illisible (relative URL without a base)")?;
    if url.scheme != "https" {
        return Err(format!(
            "instance déclarative : baseUrl en {}:// refusée, termorcharness n’envoie une clé qu’en https://",
            url.scheme
        ));
    }
    if url.hostname.is_empty() {
        return Err("instance déclarative : baseUrl sans hôte".into());
    }
    if !url.username.is_empty() || !url.password.is_empty() {
        return Err("instance déclarative : baseUrl ne porte pas d’identifiants, la clé va dans le coffre".into());
    }
    if text.contains('?') || text.contains('#') {
        return Err("instance déclarative : baseUrl sans paramètres ni fragment".into());
    }
    Ok(())
}

/// Les modèles déclarés : 1 à 256, chacun un id sans espace.
fn check_endpoint_models(models: &Value) -> R<()> {
    let fail = |reason: &str| format!("instance déclarative : {reason}");
    let Some(list) = models.as_array() else { return Err(fail("models est une liste de modèles, ou \"discover\"")) };
    if list.is_empty() || list.len() > 256 {
        return Err(fail("de 1 à 256 modèles déclarés"));
    }
    for m in list {
        let Some(o) = m.as_object() else { return Err(fail("un modèle est un objet")) };
        if let Some(unknown) = o.keys().find(|k| !["id", "name", "contextTokens", "maxOutputTokens", "images"].contains(&k.as_str())) {
            return Err(fail(&format!("champ de modèle inconnu : {}", quoted(unknown))));
        }
        let Some(id) = o.get("id").and_then(Value::as_str) else { return Err(fail("modèle sans identifiant (id)")) };
        if id.is_empty() || id.chars().count() > 256 || id.chars().any(|c| c.is_whitespace() || (c as u32) < 0x20 || c as u32 == 0x7f) {
            return Err(fail(&format!("identifiant de modèle invalide : {}", quoted(id))));
        }
    }
    Ok(())
}

/// Un chemin de la machine, séparateurs `\`, sans barre finale ; comparé sans la casse.
fn machine_path(p: &str) -> String {
    let s = p.replace('/', "\\");
    let mut out = s.as_str();
    while out.len() > 1 && out.ends_with('\\') {
        out = &out[..out.len() - 1];
    }
    out.to_string()
}

fn same_path(a: &str, b: &str) -> bool {
    machine_path(a).to_lowercase() == machine_path(b).to_lowercase()
}

fn within(path: &str, project: &str) -> bool {
    let p = machine_path(path).to_lowercase();
    let root = machine_path(project).to_lowercase();
    p == root || p.starts_with(&format!("{root}\\"))
}

impl State {
    // ---------- journal, fichiers, lectures ----------

    pub fn journal(&self, params: &Value) -> R<Value> {
        let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(1);
        let kind = opt_str(params, "kind");
        let task_id = opt_str(params, "taskId");
        let before = params.get("beforeSeq").and_then(Value::as_i64);
        let kinds: Option<Vec<String>> = params.get("kinds").and_then(|k| serde_json::from_value(k.clone()).ok());
        let take = |events: Vec<JournalEvent>, max: i64| -> Value {
            let n = limit.clamp(1, max.max(1)) as usize;
            to_value(&events.into_iter().rev().take(n).collect::<Vec<_>>())
        };
        if let (Some(task), Some(kinds)) = (&task_id, &kinds) {
            if kinds.is_empty() || kinds.len() > 16 {
                return Err("de 1 à 16 types d'événement".into());
            }
            if let Some(plans) = self.plan_journal(task, kinds, limit) {
                return Ok(plans);
            }
            let mut events: Vec<JournalEvent> = self
                .tasks
                .get(task)
                .map(|r| r.context.iter().chain(r.mission.iter().flat_map(|m| m.events.iter())).cloned().collect())
                .unwrap_or_default();
            // Le mode d'une tâche (sa création et ses changements) et ses consignes de guidage, tels
            // que le journal les garde.
            events.extend(
                self.facts.iter().filter(|e| &e.task_id == task && matches!(e.kind.as_str(), "task.created" | "task.mode_changed" | "task.model_selected" | "turn.steered" | "turn.steer_confirmed")).cloned(),
            );
            events.sort_by_key(|e| e.seq);
            events.retain(|e| kinds.contains(&e.kind));
            return Ok(take(events, 2000));
        }
        if kind.is_none() || kind.as_deref() == Some("permission.decided") {
            if self.unknown_methods.contains("harness_journal") {
                return Err("méthode inconnue : harness_journal".into());
            }
            let events: Vec<JournalEvent> = self
                .facts
                .iter()
                .filter(|e| before.is_none_or(|b| e.seq < b))
                .filter(|e| task_id.as_ref().is_none_or(|t| t.is_empty() || &e.task_id == t))
                .filter(|e| kind.as_ref().is_none_or(|k| k.is_empty() || &e.kind == k))
                .cloned()
                .collect();
            return Ok(take(events, 500));
        }
        let kind = kind.unwrap_or_default();
        let Some(task) = task_id.filter(|t| !t.is_empty()) else { return Ok(json!([])) };
        let rec = self.tasks.get(&task);
        let unbounded = i64::MAX;
        match kind.as_str() {
            "turn.queued_by_user" => {
                let events = rec
                    .map(|r| {
                        r.admitted
                            .iter()
                            .filter(|a| before.is_none_or(|b| a.seq < b))
                            .map(|a| JournalEvent {
                                seq: a.seq,
                                ts_ms: self.clock,
                                task_id: task.clone(),
                                turn: None,
                                kind: "turn.queued_by_user".into(),
                                payload: json!({
                                    "consigne": a.consigne, "attachments": a.attachments,
                                    "requestDigest": a.request, "idempotencyKeyDigest": a.key_digest
                                })
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(take(events, unbounded))
            }
            "task.changes_published" | "task.rebased" => {
                let events = rec.map(|r| r.delivered.iter().filter(|e| e.kind == kind).cloned().collect()).unwrap_or_default();
                Ok(take(events, unbounded))
            }
            "task.created" => {
                let Some(rec) = rec else { return Ok(json!([])) };
                // Forme des Kernel 0.6.1 et 0.6.8 réels : `worktree` toujours écrit (le dossier du
                // projet pour une session sur place), `worker` toujours écrit (`null` hors
                // travailleur), `branch` seulement pour le worktree d'une session ordinaire, ni
                // travailleur ni fork ; un fork dit d'où il vient (`forkedFrom`).
                let forked = self.facts.iter().rev().find(|f| f.task_id == task && f.kind == "task.created").and_then(|f| f.payload.get("forkedFrom").cloned());
                let mut payload = json!({
                    "repo": rec.repo.path, "base": rec.repo.base, "worktree": State::folder_of(rec),
                    "inPlace": rec.placement == Placement::Folder, "instance": rec.view.instance, "worker": null
                });
                if let Some(account) = &rec.view.account {
                    payload["account"] = json!(account);
                }
                if let Some(origin) = &forked {
                    payload["forkedFrom"] = origin.clone();
                }
                if let Some(w) = &rec.worker {
                    payload["worker"] = json!({ "coordinator": w.coordinator, "title": w.title, "plan": w.plan, "node": w.node });
                } else if forked.is_none()
                    && rec.placement == Placement::Worktree
                    && let Some(branch) = self.folder_kind(&rec.repo.path).get("branch").filter(|b| b.is_string())
                {
                    payload["branch"] = branch.clone();
                }
                let event = JournalEvent {
                    seq: rec.transcript.first().map_or(0, |e| e.seq),
                    ts_ms: self.clock,
                    task_id: task.clone(),
                    turn: None,
                    kind: "task.created".into(),
                    payload: payload.as_object().cloned().unwrap_or_default(),
                };
                Ok(to_value(&vec![event]))
            }
            "checkpoint.created" => {
                let events = rec
                    .map(|r| {
                        r.checkpoints
                            .iter()
                            .filter(|c| before.is_none_or(|b| c.seq < b))
                            .map(|c| JournalEvent {
                                seq: c.seq,
                                ts_ms: self.clock,
                                task_id: task.clone(),
                                turn: Some(c.turn),
                                kind: "checkpoint.created".into(),
                                payload: json!({ "commit": c.commit }).as_object().cloned().unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(take(events, unbounded))
            }
            _ => Ok(json!([])),
        }
    }

    pub fn fork_task(&mut self, params: &Value) -> R<Value> {
        let call: ForkCall = parse(params)?;
        let source = self.task(&call.task_id)?;
        if source.run.is_some() || matches!(source.view.state, TaskState::Starting | TaskState::Running) {
            return Err("l’agent travaille encore : attends la fin du tour pour forker cette session".into());
        }
        if !is_task_id(&call.fork_id) {
            return Err(invalid_task_id(&call.fork_id));
        }
        if self.tasks.contains_key(&call.fork_id) {
            return Err(format!("la tâche {} existe déjà", call.fork_id));
        }
        let mut known = vec![Checkpoint { turn: 0, commit: source.repo.base.clone(), seq: source.transcript.first().map_or(0, |e| e.seq) }];
        known.extend(source.checkpoints.iter().cloned());
        let name = call.checkpoint.trim();
        let turns = if source.checkpoints.is_empty() {
            "aucun tour n'en a encore".to_string()
        } else {
            source.checkpoints.iter().map(|c| c.turn.to_string()).collect::<Vec<_>>().join(", ")
        };
        let numeric = !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
        let found = if name == "base" {
            known.first().cloned()
        } else if numeric {
            known.iter().rev().find(|c| Some(c.turn) == name.parse::<i64>().ok()).cloned()
        } else if name.chars().count() >= 7 {
            known.iter().find(|c| c.commit.starts_with(&name.to_lowercase())).cloned()
        } else {
            None
        };
        let Some(found) = found else {
            if numeric {
                return Err(format!("le tour {name} n'a pas de checkpoint (tours qui en ont : {turns})"));
            }
            return Err(format!("checkpoint inconnu : {name}"));
        };
        let own = source.repo.path.replace('\\', "/").to_lowercase().ends_with(&format!("/sessions/{}", call.task_id).to_lowercase());
        let mut repo = source.repo.clone();
        if own {
            repo.path = format!("C:\\termorcharness\\sessions\\{}", call.fork_id);
            repo.name = call.fork_id.clone();
        }
        let (engine, mode, placement) = (source.view.engine.clone(), source.mode, source.placement);
        let (instance, account, model, effort) =
            (source.view.instance.clone(), source.view.account.clone(), source.model.clone(), source.effort.clone());
        let transcript: Vec<Entry> = source.transcript.iter().filter(|e| e.seq <= found.seq).cloned().collect();
        let mut changes = source.changes.clone();
        changes.checkpoint = (found.turn > 0).then(|| found.commit.clone());
        let checkpoints: Vec<Checkpoint> = source.checkpoints.iter().filter(|c| c.turn <= found.turn).cloned().collect();
        let repo_path = repo.path.clone();
        self.create(&call.fork_id, repo, &engine, mode, placement)?;
        // Comme le Kernel (`checkpoints/fork.rs`) : le `task.created` du fork dit d'où il vient.
        if let Some(fact) = self.facts.iter_mut().rev().find(|f| f.task_id == call.fork_id && f.kind == "task.created") {
            fact.payload.insert("forkedFrom".into(), json!({ "task": call.task_id, "checkpoint": found.commit, "turn": found.turn }));
        }
        let rec = self.task_mut(&call.fork_id)?;
        rec.view.instance = instance;
        if account.is_some() {
            rec.view.account = account;
        }
        rec.model = model;
        rec.effort = effort;
        rec.turn = found.turn;
        rec.transcript = transcript;
        rec.changes = changes;
        rec.checkpoints = checkpoints;
        rec.view.state = TaskState::Closed;
        Ok(to_value(&ForkView {
            task_id: call.fork_id.clone(),
            source: call.task_id.clone(),
            checkpoint: found.commit,
            turn: Some(found.turn),
            repo: repo_path,
            worktree: placement == Placement::Worktree,
        }))
    }

    fn require_free(&self, id: &str, message: &str) -> R<()> {
        let rec = self.task(id)?;
        if rec.run.is_some() || matches!(rec.view.state, TaskState::Starting | TaskState::Running) {
            return Err(message.into());
        }
        Ok(())
    }

    pub fn apply_changes(&mut self, id: &str) -> R<Value> {
        self.require_free(id, "l’agent travaille encore : attends la fin du tour")?;
        let rec = self.task_mut(id)?;
        if rec.placement == Placement::Folder {
            return Err("cette session travaille déjà dans son dossier".into());
        }
        let Some(commit) = rec.changes.checkpoint.clone() else {
            return Err("rien à appliquer : la tâche n’a pas encore de checkpoint".into());
        };
        let files: Vec<String> =
            if rec.changes.applied.as_ref() == Some(&commit) { vec![] } else { rec.changes.files.iter().map(|f| f.path.clone()).collect() };
        if let Some(dirty) = rec.dirty.as_ref().filter(|d| files.contains(d)) {
            return Err(format!(
                "{dirty} a des modifications non commitées dans le projet : commite-les ou mets-les de côté, puis réessaie"
            ));
        }
        rec.changes.applied = Some(commit.clone());
        Ok(to_value(&Applied { commit, files }))
    }

    pub fn restore_checkpoint(&mut self, params: &Value) -> R<Value> {
        let call: RestoreCall = parse(params)?;
        let id = call.task_id.clone();
        self.require_free(&id, "l’agent travaille encore : attends la fin du tour pour revenir à un checkpoint")?;
        let rec = self.task_mut(&id)?;
        let base = rec.repo.base.clone();
        rec.snapshots.insert(base.clone(), vec![]);
        let name = call.checkpoint.trim().to_lowercase();
        let turns = if rec.checkpoints.is_empty() {
            "aucun tour n'en a encore".to_string()
        } else {
            rec.checkpoints.iter().map(|c| c.turn.to_string()).collect::<Vec<_>>().join(", ")
        };
        let target: Option<(String, Option<i64>)> = if name == "base" {
            Some((base.clone(), Some(0)))
        } else if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
            let wanted: i64 = name.parse().unwrap_or(-1);
            match rec.checkpoints.iter().rev().find(|c| c.turn == wanted) {
                Some(c) => Some((c.commit.clone(), Some(c.turn))),
                None => return Err(format!("le tour {name} n'a pas de checkpoint (tours qui en ont : {turns})")),
            }
        } else if name.chars().count() >= 7 {
            rec.snapshots
                .keys()
                .find(|c| c.starts_with(&name))
                .cloned()
                .map(|commit| {
                    let turn = rec.checkpoints.iter().find(|c| c.commit == commit).map(|c| c.turn);
                    (commit, turn)
                })
        } else {
            None
        };
        let Some((target, turn)) = target else { return Err(format!("checkpoint inconnu : {}", call.checkpoint)) };
        let backup = self.hex(40);
        let commit = self.hex(40);
        let rec = self.task_mut(&id)?;
        let before = rec.changes.files.clone();
        rec.snapshots.insert(backup.clone(), before.clone());
        let after = rec.snapshots.get(&target).cloned().unwrap_or_else(|| before.clone());
        rec.snapshots.insert(commit.clone(), after.clone());
        let mut paths: Vec<String> = Vec::new();
        for f in before.iter().chain(after.iter()) {
            if !paths.contains(&f.path) {
                paths.push(f.path.clone());
            }
        }
        let files: Vec<CheckpointFile> = paths
            .into_iter()
            .filter(|p| before.iter().find(|f| &f.path == p) != after.iter().find(|f| &f.path == p))
            .map(|path| CheckpointFile { status: if after.iter().any(|f| f.path == path) { "M" } else { "D" }.into(), path })
            .collect();
        let new_base = rec.base_at.get(&target).cloned().unwrap_or_else(|| rec.changes.base.clone());
        rec.changes.base = new_base;
        rec.changes.checkpoint = (!after.is_empty()).then(|| commit.clone());
        rec.changes.files = after.clone();
        self.notice(&id, "checkpoint.restored", &format!("dossier revenu au checkpoint {}", &target[..7.min(target.len())]), false);
        Ok(to_value(&CheckpointRestored {
            target,
            turn,
            backup,
            commit,
            files,
            changes: after
                .iter()
                .map(|f| CheckpointFile { status: serde_json::to_value(f.status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), path: f.path.clone() })
                .collect(),
        }))
    }

    pub fn publish_changes(&mut self, params: &Value) -> R<Value> {
        if self.unknown_methods.contains("harness_publish_changes") {
            return Err("méthode inconnue : harness_publish_changes".into());
        }
        if !self.flag_on("changes.publish") {
            return Err("la publication est expérimentale et coupée sur cette machine : active le flag changes.publish dans Réglages, puis relance le harness".into());
        }
        let call: PublishCall = parse(params)?;
        let id = call.task_id.clone();
        self.require_free(&id, "l’agent travaille encore : attends la fin du tour")?;
        let rec = self.task(&id)?;
        if rec.placement == Placement::Folder {
            return Err("publication refusée : un dossier travaillé sur place n'a pas de branche à publier".into());
        }
        let Some(checkpoint) = rec.changes.checkpoint.clone().filter(|_| !rec.changes.files.is_empty()) else {
            return Err("rien à publier : le dernier checkpoint est identique à la base de la tâche".into());
        };
        let asked = call.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(str::to_string).unwrap_or_else(|| id.to_lowercase());
        let valid = asked.len() <= 64
            && !asked.is_empty()
            && asked.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !asked.contains("..")
            && !asked.starts_with(['.', '-'])
            && !asked.ends_with('.')
            && !asked.ends_with(".lock");
        if !valid {
            return Err(format!(
                "nom de branche refusé : {} (lettres, chiffres, . _ -, 64 au plus)",
                call.branch.as_deref().map(quoted).unwrap_or_else(|| "null".into())
            ));
        }
        let branch = format!("{}/{asked}", self.harness_name());
        let repo_path = rec.repo.path.clone();
        let taken = self.tasks.values().any(|t| {
            t.repo.path == repo_path
                && t.delivered.iter().any(|e| e.kind == "task.changes_published" && e.payload.get("branch").and_then(Value::as_str) == Some(&branch))
        });
        if taken {
            return Err(format!("publication refusée : la branche {branch} existe déjà dans le projet ; choisis un autre nom"));
        }
        let tainted = rec.repo.name == "termorcharness";
        if tainted && !call.allow_tainted {
            return Err("publication refusée : la tâche est contaminée (elle a peut-être vu un secret). Relis le diff ; si rien de secret n’y figure, publie avec --allow-tainted (termorcharness task publish) ou allow_tainted (hôte) : le journal le gardera.".into());
        }
        let files: Vec<String> = rec.changes.files.iter().filter(|f| f.status != FileStatus::D).map(|f| f.path.clone()).collect();
        let number = 40 + self.tasks.len();
        let (name, base) = (rec.repo.name.clone(), rec.changes.base.clone());
        let commit = self.hex(40);
        let published = Published {
            branch,
            commit,
            base,
            checkpoint,
            remote: format!("https://github.com/exemple/{name}.git"),
            files: files.clone(),
            pull_request: Some(PublishedPullRequest { kind: PullRequestKind::Draft, url: format!("https://github.com/exemple/{name}/pull/{number}") }),
            pull_request_error: None,
            tainted,
            allowed_tainted: tainted && call.allow_tainted,
            secret_scan: SecretScan {
                secret_files: 0,
                walk_cut: false,
                scanned_files: files.len() as u32,
                scanned_bytes: 2048 * files.len() as u64,
                unscanned: vec![],
                unscanned_count: 0,
                already_published: None,
                already_published_count: None,
            },
        };
        self.seq += 1;
        let (seq, clock) = (self.seq, self.clock);
        if let Some(rec) = self.tasks.get_mut(&id) {
            rec.delivered.push(JournalEvent {
                seq,
                ts_ms: clock,
                task_id: id.clone(),
                turn: None,
                kind: "task.changes_published".into(),
                payload: to_value(&published).as_object().cloned().unwrap_or_default(),
            });
        }
        Ok(to_value(&published))
    }

    pub fn rebase_task(&mut self, params: &Value) -> R<Value> {
        if self.unknown_methods.contains("harness_rebase_task") {
            return Err("méthode inconnue : harness_rebase_task".into());
        }
        if !self.flag_on("changes.rebase") {
            return Err(format!("la reprise sur le commit actuel du projet est expérimentale et coupée : active le flag changes.rebase (flags.json du dossier de données, {} ou --flag changes.rebase)", crate::settings::flags::flags_env(self.rpc_protocol)));
        }
        let call: RebaseCall = parse(params)?;
        let id = call.task_id.clone();
        self.require_free(&id, "l’agent travaille encore : attends la fin du tour pour rejouer ses changements")?;
        let rec = self.task(&id)?;
        if rec.placement == Placement::Folder {
            return Err(format!("{id} travaille sur place : pas de commit de projet sur lequel rejouer"));
        }
        let head = project_head(&rec.repo.name).map(str::to_string).unwrap_or_else(|| rec.repo.base.clone());
        if rec.changes.base == head {
            return Err(format!("rien à faire : la tâche part déjà du commit actuel du projet ({})", &head[..12.min(head.len())]));
        }
        let conflicts: Vec<String> = project_conflicts(&rec.repo.name)
            .iter()
            .filter(|p| rec.changes.files.iter().any(|f| f.path == **p))
            .map(|p| p.to_string())
            .collect();
        if !conflicts.is_empty() && !call.with_conflicts {
            return Err(format!(
                "conflits entre la tâche et le commit {} du projet dans : {}. Rien n'a changé. Pour les poser dans le dossier de la tâche et les faire résoudre par un tour : termorcharness task rebase {id} --with-conflicts",
                &head[..12.min(head.len())],
                conflicts.join(", ")
            ));
        }
        let dirty = rec.dirty.clone();
        let backup = self.hex(40);
        let commit = self.hex(40);
        let theirs = self.hex(40);
        let rec = self.task_mut(&id)?;
        let old_base = rec.changes.base.clone();
        rec.snapshots.insert(backup.clone(), rec.changes.files.clone());
        rec.snapshots.insert(commit.clone(), rec.changes.files.clone());
        rec.base_at.insert(backup.clone(), old_base.clone());
        rec.base_at.insert(commit.clone(), head.clone());
        rec.changes.base = head.clone();
        rec.changes.checkpoint = Some(commit.clone());
        let changes: Vec<CheckpointFile> = rec
            .changes
            .files
            .iter()
            .map(|f| CheckpointFile { status: serde_json::to_value(f.status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), path: f.path.clone() })
            .collect();
        let rebased = Rebased {
            old_base,
            new_base: head.clone(),
            backup,
            commit,
            theirs,
            files: conflicts.iter().map(|p| CheckpointFile { status: "M".into(), path: p.clone() }).collect(),
            changes,
            conflicts: conflicts.clone(),
            project_dirty: dirty.into_iter().collect(),
        };
        self.seq += 1;
        let (seq, clock) = (self.seq, self.clock);
        let mut payload = to_value(&rebased);
        payload["conflicted"] = json!(!conflicts.is_empty());
        if let Some(rec) = self.tasks.get_mut(&id) {
            rec.delivered.push(JournalEvent {
                seq,
                ts_ms: clock,
                task_id: id.clone(),
                turn: None,
                kind: "task.rebased".into(),
                payload: payload.as_object().cloned().unwrap_or_default(),
            });
        }
        self.notice(&id, "task.rebased", &format!("changements rejoués sur {}", &head[..7.min(head.len())]), false);
        Ok(to_value(&rebased))
    }

    pub fn plan_assembly(&mut self, params: &Value) -> R<Value> {
        let id = str_of(params, "taskId");
        self.require_free(&id, "l’agent travaille encore : attends la fin du tour avant l’assemblage")?;
        let action = str_of(params, "action");
        if action == "reconcile" {
            return Ok(json!("nothing_pending"));
        }
        let coordinator = id.clone();
        let rec = self.task(&id)?;
        let Some(mission) = rec.mission.as_ref() else { return Err("aucun plan automatique à assembler".into()) };
        if action == "propose" {
            if params.get("plan").and_then(Value::as_str) != Some(mission.plan.as_str()) {
                return Err("seul le dernier plan peut être assemblé".into());
            }
            if !mission.automatic {
                return Err("ce plan n’est pas automatique".into());
            }
            if mission.materialized || mission.nodes.iter().any(|n| !mission.accepted.contains_key(&n.id)) {
                return Err("aucun plan automatique à assembler".into());
            }
            let plan = mission.plan.clone();
            let files: Vec<FileChange> = self
                .tasks
                .values()
                .filter(|t| t.worker.as_ref().is_some_and(|w| w.coordinator == coordinator && w.plan.as_deref() == Some(plan.as_str())))
                .flat_map(|t| t.changes.files.clone())
                .collect();
            let before = rec.changes.checkpoint.clone().unwrap_or_else(|| rec.repo.base.clone());
            let declaration_seq = mission.events.iter().find(|e| e.kind == "plan.declared").map_or(0, |e| e.seq);
            let base = rec.repo.base.clone();
            let inputs: Vec<Value> = mission.nodes.iter().map(|n| json!({ "node": n.id, "commit": mission.accepted.get(&n.id) })).collect();
            let (commit, tree, candidate) = (self.hex(40), self.hex(40), self.hex(40));
            let proposal = json!({
                "assembly": {
                    "plan": plan, "declarationSeq": declaration_seq, "base": base, "commit": commit, "tree": tree,
                    "inputs": inputs, "merged": [], "taintedWorkers": []
                },
                "before": before,
                "candidate": candidate,
                "paths": files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
            });
            if let Some(m) = self.tasks.get_mut(&id).and_then(|r| r.mission.as_mut()) {
                m.proposed = Some((proposal.clone(), files.clone()));
            }
            self.mission_event(&id, "plan.assembly_proposed", proposal.clone());
            return Ok(to_value(&PlanAssemblyProposalView { proposal, files, truncated: false }));
        }
        let Some((proposal, files)) = mission.proposed.clone() else { return Err("proposition absente du journal".into()) };
        if params.get("proposal") != Some(&proposal) {
            return Err("proposition absente du journal".into());
        }
        if mission.materialized {
            return Err("la proposition d’assemblage est périmée".into());
        }
        for file in &files {
            self.apply_change(&id, file);
        }
        let candidate = proposal["candidate"].as_str().unwrap_or_default().to_string();
        self.seq += 1;
        let seq = self.seq;
        let rec = self.task_mut(&id)?;
        rec.changes.checkpoint = Some(candidate.clone());
        let turn = rec.turn;
        rec.checkpoints.push(Checkpoint { turn, commit: candidate.clone(), seq });
        rec.snapshots.insert(candidate.clone(), rec.changes.files.clone());
        let lose = rec.mission.as_mut().map(|m| {
            m.materialized = true;
            std::mem::take(&mut m.lose)
        });
        self.mission_event(&id, "plan.assembly_materialized", json!({ "intentSeq": seq, "proposal": proposal, "checkpoint": candidate }));
        let checkpoint = AssemblyCheckpoint {
            commit: candidate,
            parent: proposal["before"].as_str().unwrap_or_default().to_string(),
            unchanged: false,
            changes: files
                .iter()
                .map(|f| CheckpointFile { status: serde_json::to_value(f.status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), path: f.path.clone() })
                .collect(),
        };
        // Une réponse perdue après l'écriture : la fenêtre doit relire l'état avant tout nouvel essai.
        if lose == Some(true) {
            return Err("termorcharness n'a pas répondu à harness_plan_assembly".into());
        }
        Ok(to_value(&checkpoint))
    }

    pub fn folder_kind(&self, folder: &str) -> Value {
        let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
        let folder = norm(folder);
        if folder.split('/').any(|p| p == "absent") {
            return json!({ "kind": "folder", "branch": null, "reason": "missing" });
        }
        if mock_repos().iter().any(|r| norm(&r.path) == folder) {
            return json!({ "kind": "worktree", "branch": "main", "workerWorktree": true });
        }
        let in_place =
            folder.contains("/sessions/") || self.tasks.values().any(|t| t.placement == Placement::Folder && norm(&t.repo.path) == folder);
        json!({ "kind": "folder", "branch": null, "reason": if in_place { "in-place" } else { "no-repository" } })
    }

    pub fn harness_status(&self) -> Value {
        let mut status = json!({
            "available": true,
            "reason": null,
            "dataDir": DATA_DIR,
            "version": "0.0.0-simulé",
            "questionProtocol": 1,
            "dormantDecisionProtocol": 1,
            "cardPayloadProtocol": 1,
            "cardWriteDiffProtocol": 1,
            "denialNoteProtocol": 1,
            "sandbox": "appcontainer",
            "python": format!("{DATA_DIR}\\runtime\\python-env\\Scripts\\python.exe"),
            "engineSandbox": self.flag_on("engine.sandbox"),
            "engineSandboxSource": self.flags_applied.get("engine.sandbox").map(|(_, s)| to_value(s)),
        });
        if self.flag_on("runtime.goal") {
            status["goalProtocol"] = json!(2);
        }
        if self.engine_switch {
            status["engineSwitchProtocol"] = json!(1);
        }
        // Comme Kernel 0.6.1 et 0.6.8 : `harness_send` et `harness_resume` n'admettent qu'une
        // fois une clé (`State::keyed`), ce que le harness simulé fait déjà.
        status["idempotencyProtocol"] = json!(1);
        if let Some(protocol) = self.rpc_protocol {
            status["rpcProtocol"] = json!(protocol);
        }
        self.steering_status(&mut status);
        if self.plan_decision {
            status["planDecisionProtocol"] = json!(1);
        }
        self.compaction_status(&mut status);
        self.turn_edit_status(&mut status);
        self.message_origin_status(&mut status);
        self.policy_status(&mut status);
        if crate::review::agent_review::demo::asked() {
            for (field, version) in [("rpcProtocol", 4), ("extraDirectoriesProtocol", 1), ("rootAttributionProtocol", 1), ("offlineSessionProtocol", 1)] {
                status[field] = json!(version);
            }
        }
        status
    }

    /// Un programme tel que le harness simulé l'écrit : la copie gérée, la suite d'une mise à
    /// jour et le gestionnaire au nom de son protocole (`termorcharness` → `orcharness` en 4).
    fn program_on_wire(&self, program: &EngineMaintenance) -> Value {
        let mut value = to_value(program);
        let name = self.harness_name();
        let rename = |slot: Option<&mut Value>, old: &str, new: String| {
            if let Some(slot) = slot.filter(|v| v.as_str() == Some(old)) {
                *slot = Value::String(new);
            }
        };
        rename(value.get_mut("source"), "termorcharness", name.to_string());
        rename(value.pointer_mut("/update/target/afterwards"), "termorcharness_copy", format!("{name}_copy"));
        rename(value.pointer_mut("/update/owner/kind"), "termorcharness", name.to_string());
        value
    }

    pub fn kernels(&self) -> R<Value> {
        if self.unknown_methods.contains("harness_kernels") {
            return Err("méthode inconnue : harness_kernels".into());
        }
        let ids: Vec<&String> = self
            .tasks
            .values()
            .filter(|t| t.view.isolation == Some(Isolation::Kernel) && t.turn > 0 && !matches!(t.view.state, TaskState::Closed | TaskState::Failed))
            .map(|t| &t.view.task_id)
            .collect();
        Ok(to_value(&ids))
    }

    fn files_of(&self, id: &str) -> R<(indexmap::IndexMap<String, super::files::MockFile>, Vec<String>)> {
        let rec = self.task(id)?;
        Ok((mock_folder(&rec.repo.files, &rec.changes, &rec.repo.name), vec![State::folder_of(rec), rec.repo.path.clone()]))
    }

    pub fn list_dir(&self, params: &Value) -> R<Value> {
        let (files, roots) = self.files_of(&str_of(params, "taskId"))?;
        list_mock_dir(&files, &roots, &str_of(params, "path")).map(|d| to_value(&d))
    }

    pub fn read_file(&self, params: &Value) -> R<Value> {
        let path = str_of(params, "path");
        if path.is_empty() {
            return Err("chemin de fichier invalide".into());
        }
        let (files, roots) = self.files_of(&str_of(params, "taskId"))?;
        read_mock_file(&files, &roots, &path).map(|f| to_value(&f))
    }

    pub fn engines_list(&self) -> Value {
        let mut list = engines();
        if self.flag_now("providers.declarative") {
            list.push(declarative_engine());
        }
        to_value(&list)
    }

    pub fn models_of(&self, params: &Value) -> R<Value> {
        let engine_id = str_of(params, "engine");
        let engine = self.named(&engine_id)?;
        if engine.id != DECLARATIVE_DRIVER {
            return Ok(to_value(&models(&engine_id).unwrap_or_default()));
        }
        let Some(instance) = opt_str(params, "instance").filter(|i| !i.is_empty()) else {
            let account = opt_str(params, "account").unwrap_or_else(|| "default".into());
            return Err(format!("instance {} inconnue sur cette machine", parse_instance_id(&account)?));
        };
        let id = self.ready_instance(&engine.id, &instance)?;
        let rec = self.api_instances.iter().find(|r| r.id == id);
        match rec.and_then(|r| r.models.as_ref().map(|m| (r, m))) {
            Some((r, list)) => Ok(to_value(&list.iter().map(|m| declared_model_info(&r.label, m)).collect::<Vec<_>>())),
            None => Err(format!(
                "{} injoignable ou délai de réponse dépassé",
                rec.map(|r| r.label.clone()).unwrap_or_else(|| "le point d’accès compatible OpenAI".into())
            )),
        }
    }

    // ---------- comptes ----------

    fn book(&self, engine_id: &str) -> R<(EngineDescriptor, &Vec<AccountRec>)> {
        let engine = self.driver(engine_id)?;
        match self.books.get(&engine.id).filter(|_| engine.accounts) {
            Some(book) => Ok((engine, book)),
            None => Err(format!("{} n’a qu’un compte", engine.name)),
        }
    }

    fn unknown_account(engine: &EngineDescriptor, id: &str) -> String {
        format!(
            "le compte {} « {id} » n’existe pas sur cette machine : choisis un autre compte dans le sélecteur de modèle",
            engine.provider_name
        )
    }

    /// Refuse un compte que `engine` n'a pas sur cette machine.
    pub(super) fn known_account(&self, engine: &EngineDescriptor, id: &str) -> R<()> {
        let (_, book) = self.book(&engine.id)?;
        if id == "default" || book.iter().any(|r| r.account.id == id) { Ok(()) } else { Err(Self::unknown_account(engine, id)) }
    }

    fn account_rec(&mut self, engine_id: &str, id: &str) -> R<&mut AccountRec> {
        let (engine, _) = self.book(engine_id)?;
        let book = self.books.get_mut(&engine.id).ok_or_else(|| format!("{} n’a qu’un compte", engine.name))?;
        book.iter_mut().find(|r| r.account.id == id).ok_or_else(|| Self::unknown_account(&engine, id))
    }

    fn label(name: &str) -> R<String> {
        let label = name.trim();
        if label.is_empty() || label.chars().count() > 60 || has_c0(label) {
            return Err(INVALID_LABEL.into());
        }
        Ok(label.into())
    }

    fn engine_of(&self, provider: &str) -> R<EngineDescriptor> {
        engines().into_iter().find(|e| e.provider == provider).ok_or_else(|| format!("fournisseur inconnu : {provider}"))
    }

    pub fn engine_accounts(&self, params: &Value) -> R<Value> {
        let (_, book) = self.book(&str_of(params, "engine"))?;
        Ok(to_value(&book.iter().map(|r| &r.account).collect::<Vec<_>>()))
    }

    pub fn add_engine_account(&mut self, engine: &str, name: &str) -> R<EngineAccount> {
        let (engine, _) = self.book(engine)?;
        let label = Self::label(name)?;
        let id = format!("{}-{}", slug(&label), self.base36(6));
        let created = new_account(&id, Some(&label), Some(self.clock));
        if let Some(book) = self.books.get_mut(&engine.id) {
            book.push(AccountRec { account: created.clone(), connected: false, email: None, organization: None, plan: None, no_quotas: None });
        }
        Ok(created)
    }

    pub fn rename_engine_account(&mut self, engine: &str, account: &str, name: &str) -> R<EngineAccount> {
        let rec = self.account_rec(engine, account)?;
        if rec.account.borrowed {
            return Err(REFUSE_BORROWED.into());
        }
        rec.account.label = Some(Self::label(name)?);
        Ok(rec.account.clone())
    }

    /// Ordre du vrai harness : compte du CLI, sessions ouvertes, connexion en cours annulée, puis le dossier.
    pub fn remove_engine_account(&mut self, engine_id: &str, account: &str) -> R<()> {
        let engine = self.driver(engine_id)?;
        self.book(engine_id)?;
        if account == "cli" {
            return Err(REFUSE_BORROWED.into());
        }
        let users = self.open_tasks_on(&engine.id, account);
        if users > 0 {
            return Err(format!(
                "{users} session(s) travaille(nt) avec ce compte : ferme-les ou passe-les sur un autre compte avant de le retirer"
            ));
        }
        let key = format!("{}:{account}", engine.id);
        if let Some(id) = self.logins.get(&key).map(|l| l.id) {
            self.login_end(&key, id, Ok(LoginEnd::Cancelled));
        }
        let book = self.books.get_mut(&engine.id).ok_or_else(|| format!("{} n’a qu’un compte", engine.name))?;
        let Some(at) = book.iter().position(|r| r.account.id == account) else {
            return Err(Self::unknown_account(&engine, account));
        };
        if account == "default" {
            return Err(format!("le compte {} principal ne se retire pas : il peut seulement se déconnecter", engine.provider_name));
        }
        book.remove(at);
        Ok(())
    }

    fn open_tasks_on(&self, engine_id: &str, id: &str) -> usize {
        let instance = if id == "default" { engine_id.to_string() } else { format!("{engine_id}-{id}") };
        self.tasks
            .values()
            .filter(|t| t.view.engine == engine_id && t.view.instance == instance && !matches!(t.view.state, TaskState::Closed | TaskState::Failed))
            .count()
    }

    pub fn account(&self, params: &Value) -> R<Value> {
        let call: AccountCall = parse(params)?;
        let engine = self.engine_of(&call.provider)?;
        let program = self.programs.get(&engine.id);
        if !engine.accounts {
            return self.agent_account(&engine).map(|v| to_value(&v));
        }
        let id = match &call.instance {
            Some(i) if i == &engine.id => "default".to_string(),
            Some(i) => i.replacen(&format!("{}-", engine.id), "", 1),
            None => call.account.clone().unwrap_or_else(|| "default".into()),
        };
        let runtime = RuntimeView {
            state: match program {
                Some(p) if p.source == ProgramSource::Missing => {
                    if p.machine.is_some() { RuntimeState::Outdated } else { RuntimeState::Missing }
                }
                _ => RuntimeState::Ready,
            },
            found: program.and_then(|p| p.version.clone().or_else(|| p.machine.as_ref().and_then(|m| m.version.clone()))),
            expected: program.and_then(|p| p.compatibility.recommended_version.clone()).unwrap_or_default(),
            install_command: program
                .filter(|p| p.source == ProgramSource::Missing && !p.managed.available)
                .map(|_| "irm https://claude.ai/install.ps1 | iex".to_string()),
        };
        let mut view = AccountView {
            provider: engine.provider.clone(),
            account: Some(id.clone()),
            connected: false,
            email: None,
            organization: None,
            plan: None,
            windows: vec![],
            observed_at_ms: None,
            live: false,
            error: None,
            borrowed: false,
            runtime,
            connections: None,
            configured: None,
            note: None,
            sign_in_command: None,
        };
        if let Some(instance) = call.instance.as_ref().filter(|i| self.api_instances.iter().any(|r| &r.id == *i)) {
            view.account = Some(instance.clone());
            view.connected = true;
            view.plan = Some("Facturé à l’API, pas de quotas d’abonnement".into());
            return Ok(to_value(&view));
        }
        let Some(rec) = self.books.get(&engine.id).and_then(|b| b.iter().find(|r| r.account.id == id)) else {
            view.error = Some(Self::unknown_account(&engine, &id));
            return Ok(to_value(&view));
        };
        view.borrowed = rec.account.borrowed;
        if !rec.connected {
            return Ok(to_value(&view));
        }
        view.connected = true;
        view.email = rec.email.clone();
        view.organization = rec.organization.clone();
        view.plan = rec.plan.clone();
        view.live = true;
        view.observed_at_ms = Some(self.clock);
        match &rec.no_quotas {
            Some(reason) => view.error = Some(reason.clone()),
            None => view.windows = self.windows(&engine.id, &id),
        }
        Ok(to_value(&view))
    }

    fn agent_account(&self, engine: &EngineDescriptor) -> R<AccountView> {
        let program = self.program(&engine.id)?;
        if program.source == ProgramSource::Missing {
            return Err(format!("{} n’est pas installé sur cette machine", engine.name));
        }
        Ok(AccountView {
            provider: engine.provider.clone(),
            account: None,
            connected: true,
            email: None,
            organization: None,
            plan: None,
            windows: vec![],
            observed_at_ms: Some(self.clock),
            live: true,
            error: None,
            borrowed: false,
            runtime: RuntimeView { state: RuntimeState::Ready, found: program.version.clone(), expected: "2.x".into(), install_command: None },
            connections: Some(vec![]),
            configured: Some(ConfiguredView {
                providers: vec!["anthropic".into(), "openai".into()],
                file: "Configuration habituelle d’OpenCode sur cette machine".into(),
            }),
            note: None,
            sign_in_command: None,
        })
    }

    /// Les fenêtres d'un compte ; le login du CLI de Claude Code consomme moins que les autres.
    fn windows(&self, engine_id: &str, account: &str) -> Vec<UsageWindow> {
        let w = |id: &str, limit: &str, minutes: i64, used: f64, resets: i64| UsageWindow {
            id: id.into(),
            limit: limit.into(),
            minutes: Some(minutes),
            used: Some(used),
            resets_at_ms: Some(resets),
        };
        if engine_id == "claude" && account == "cli" {
            return vec![
                w("five_hour", "five_hour", 300, 8.0, self.clock + 2 * 3_600_000),
                w("seven_day", "seven_day", 10080, 21.0, self.clock + 4 * DAY),
            ];
        }
        if engine_id == "claude" {
            return vec![
                w("five_hour", "five_hour", 300, 34.0, self.clock + 2 * 3_600_000),
                w("seven_day", "seven_day", 10080, 12.0, self.clock + 4 * DAY),
                w("seven_day_opus", "seven_day_opus", 10080, 47.0, self.clock + 4 * DAY),
            ];
        }
        vec![
            w("codex-primary", "codex", 300, 34.0, self.clock + 2 * 3_600_000),
            w("codex-secondary", "codex", 10080, 12.0, self.clock + 4 * DAY),
        ]
    }

    /// Rendue une fois finie : le lien d'abord ; ChatGPT répond seul, Claude attend le code collé.
    pub fn login(&mut self, params: &Value) -> R<Reply> {
        let call: LoginCall = parse(params)?;
        if call.provider != "chatgpt" && call.provider != "claude" {
            return Err(format!("fournisseur inconnu : {}", call.provider));
        }
        let engine = self.engine_of(&call.provider)?;
        let id = call.account.clone().unwrap_or_else(|| "default".into());
        if id == "cli" {
            return Err(REFUSE_BORROWED.into());
        }
        let email = call.email.as_deref().map(str::trim).filter(|e| !e.is_empty()).map(str::to_string);
        if let Some(e) = &email {
            if !valid_email(e) {
                return Err(format!("adresse e-mail invalide : {e}"));
            }
        }
        self.account_rec(&engine.id, &id)?;
        let key = format!("{}:{id}", engine.id);
        if self.logins.contains_key(&key) {
            return Err("connexion déjà en cours".into());
        }
        let (tx, rx) = oneshot::channel();
        let login_id = self.seq_id();
        self.logins.insert(key.clone(), LoginRec { id: login_id, engine: engine.id.clone(), account: id.clone(), url: None, email, tx: Some(tx) });
        let engine_id = engine.id.clone();
        self.after(SETUP_URL, move |s| {
            if s.logins.get(&key).map(|l| l.id) != Some(login_id) {
                return;
            }
            let url = if engine_id == "claude" {
                format!("https://claude.ai/oauth/authorize?code=true&response_type=code&state={}", s.base62(32))
            } else {
                format!(
                    "https://auth.openai.com/oauth/authorize?response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state={}",
                    s.base62(32)
                )
            };
            if let Some(l) = s.logins.get_mut(&key) {
                l.url = Some(url);
            }
            // La page de Claude attend quelqu'un ([`State::browser_answers`]).
            if engine_id == "codex" {
                s.after(SETUP_BROWSER, move |s| s.login_end(&key, login_id, Ok(LoginEnd::Connected)));
            }
        });
        Ok(Reply::Later(rx))
    }

    fn seq_id(&mut self) -> u64 {
        self.seq += 1;
        self.seq as u64
    }

    /// La fin d'une connexion : `connected` connecte le compte.
    pub(super) fn login_end(&mut self, key: &str, id: u64, result: R<LoginEnd>) {
        if self.logins.get(key).map(|l| l.id) != Some(id) {
            return;
        }
        let Some(mut login) = self.logins.remove(key) else { return };
        if result == Ok(LoginEnd::Connected) {
            if let Ok(rec) = self.account_rec(&login.engine, &login.account) {
                rec.connected = true;
                rec.email = login.email.clone().or(rec.email.clone()).or_else(|| Some(format!("{}@exemple.fr", login.account)));
                if rec.plan.is_none() {
                    rec.plan = Some(if login.engine == "claude" { "pro" } else { "plus" }.into());
                }
            }
        }
        if let Some(tx) = login.tx.take() {
            let _ = tx.send(result.map(|r| to_value(&r)));
        }
    }

    fn login_key(&self, params: &Value) -> R<String> {
        let call: ProviderCall = parse(params)?;
        Ok(format!("{}:{}", self.engine_of(&call.provider)?.id, call.account.unwrap_or_else(|| "default".into())))
    }

    pub fn login_url(&self, params: &Value) -> R<Value> {
        let key = self.login_key(params)?;
        Ok(self.logins.get(&key).and_then(|l| l.url.clone()).map(Value::String).unwrap_or(Value::Null))
    }

    /// Quelqu'un termine la connexion en cours dans son navigateur.
    pub fn browser_answers(&mut self, key: &str) {
        if let Some(id) = self.logins.get(key).map(|l| l.id) {
            self.login_end(key, id, Ok(LoginEnd::Connected));
        }
    }

    pub fn login_cancel(&mut self, params: &Value) -> R<Value> {
        let key = self.login_key(params)?;
        let Some(id) = self.logins.get(&key).map(|l| l.id) else { return Err("aucune connexion en cours".into()) };
        self.login_end(&key, id, Ok(LoginEnd::Cancelled));
        Ok(Value::Null)
    }

    pub fn logout(&mut self, params: &Value) -> R<Value> {
        let call: ProviderCall = parse(params)?;
        if call.provider != "chatgpt" && call.provider != "claude" {
            return Err(format!("fournisseur inconnu : {}", call.provider));
        }
        let id = call.account.clone().unwrap_or_else(|| "default".into());
        if id == "cli" {
            return Err(REFUSE_BORROWED.into());
        }
        if self.logins.contains_key(&self.login_key(params)?) {
            return Err("une connexion à ce compte est en cours : annule-la d’abord".into());
        }
        let engine = self.engine_of(&call.provider)?;
        let rec = self.account_rec(&engine.id, &id)?;
        rec.connected = false;
        rec.email = None;
        rec.organization = None;
        rec.plan = None;
        Ok(Value::Null)
    }

    // ---------- programmes ----------

    fn program(&self, engine_id: &str) -> R<&EngineMaintenance> {
        let engine = self.driver(engine_id)?;
        self.programs.get(&engine.id).ok_or_else(|| format!("{} n’a pas de programme qu’termorcharness lise", engine.name))
    }

    pub fn engine_maintenance(&self, params: &Value) -> R<Value> {
        let call: MaintenanceCall = parse(params)?;
        let program = self.program(&call.engine)?;
        let mut view = program.clone();
        // Seule la relecture (`refresh`) porte `updating` au premier niveau.
        view.updating = call.refresh.map(|_| program.update.as_ref().is_some_and(|u| u.updating));
        Ok(self.program_on_wire(&view))
    }

    pub fn install_engine(&mut self, params: &Value) -> R<Reply> {
        let engine = self.driver(&str_of(params, "engine"))?;
        let program = self.program(&engine.id)?;
        if !program.managed.available {
            return Err(format!("{} ne s’installe pas depuis termorcharness", engine.name));
        }
        if self.installing.is_some() {
            return Err("installation déjà en cours".into());
        }
        let (tx, rx) = oneshot::channel();
        let id = engine.id.clone();
        let timer = self.after(SETUP_INSTALL, move |s| {
            let Some(mut installing) = s.installing.take() else { return };
            if let Some(p) = s.programs.get_mut(&id) {
                p.managed.installed = true;
                // La machine n'a rien qui tourne : la copie de termorcharness, version validée, est prise.
                if p.source == ProgramSource::Missing {
                    p.source = ProgramSource::Termorcharness;
                    p.path = p.managed.path.clone();
                    p.version = p.managed.version.clone();
                    p.compatibility = Compatibility {
                        status: CompatibilityStatus::Supported,
                        message: None,
                        recommended_version: p.managed.version.clone(),
                        recommended_range: p.managed.version.as_ref().map(|v| format!("={v}")),
                    };
                }
            }
            if let Some(tx) = installing.tx.take() {
                let _ = tx.send(Ok(Value::Null));
            }
        });
        self.installing = Some(Installing { timer, tx: Some(tx) });
        Ok(Reply::Later(rx))
    }

    pub fn cancel_install(&mut self) -> Value {
        if let Some(mut running) = self.installing.take() {
            self.cancel(Some(running.timer));
            if let Some(tx) = running.tx.take() {
                let _ = tx.send(Err("installation annulée".into()));
            }
        }
        Value::Null
    }

    pub fn update_engine(&mut self, params: &Value) -> R<Value> {
        let call: UpdateCall = parse(params)?;
        let engine = self.driver(&call.engine)?;
        let program = self.program(&engine.id)?;
        let Some(update) = program.update.as_ref().filter(|_| program.machine.is_some()) else {
            return Err(format!("{} n’est pas installé sur cette machine", engine.name));
        };
        if update.update_command.is_none() {
            return Err(format!("{} ne se met pas à jour depuis termorcharness", engine.name));
        }
        let working = self
            .tasks
            .values()
            .filter(|t| t.view.engine == engine.id && matches!(t.view.state, TaskState::Starting | TaskState::Running))
            .count();
        if working > 0 {
            return Err(format!("{working} session(s) de {} travaille(nt) sur cette machine : attends la fin de leur tour", engine.name));
        }
        if update.updating {
            return Err("une mise à jour par le même outil est déjà en cours".into());
        }
        if let Some(blocked) = &update.blocked {
            return Err(blocked.clone());
        }
        if update.target.confirm && !call.confirmed {
            return Err(update
                .target
                .note
                .clone()
                .unwrap_or_else(|| "cette mise à jour change le programme qu’termorcharness fait tourner : confirme-la".into()));
        }
        if let Some(u) = self.programs.get_mut(&engine.id).and_then(|p| p.update.as_mut()) {
            u.updating = true;
        }
        let name = engine.name.clone();
        let id = engine.id.clone();
        self.after(SETUP_UPDATE, move |s| s.finish_update(&id, &name));
        Ok(self.program_on_wire(self.program(&engine.id)?))
    }

    /// Fin d'une mise à jour : la version cible est installée, `last` dit ce qui s'est passé.
    fn finish_update(&mut self, engine_id: &str, name: &str) {
        let Some(program) = self.programs.get_mut(engine_id) else { return };
        let (Some(update), Some(machine)) = (program.update.as_mut(), program.machine.as_mut()) else { return };
        let before = machine.version.clone();
        let after = update.target.version.clone().or(before.clone());
        let recommended = machine.compatibility.recommended_version.clone().unwrap_or_default();
        machine.version = after.clone();
        if let Some(a) = after.as_ref().filter(|a| Some(*a) != before.as_ref()) {
            machine.compatibility.message = Some(unchecked(name, a, &recommended));
        }
        let machine = machine.clone();
        let owner_native = matches!(update.owner, Owner::Native { .. });
        let afterwards = update.target.afterwards;
        let latest = update.latest_version.clone();
        update.updating = false;
        if after == latest {
            update.status = UpdateAdvisory::Current;
        }
        update.target = UpdateTarget {
            version: latest.clone(),
            note: latest.as_ref().map(|l| taken_note(name, l)),
            confirm: false,
            afterwards: Afterwards::Taken,
            ..update.target.clone()
        };
        update.last = Some(UpdateOutcome {
            ok: true,
            before: before.clone(),
            after: after.clone(),
            output: if owner_native {
                format!("Successfully updated from {} to version {}", before.unwrap_or_default(), after.clone().unwrap_or_default())
            } else {
                "changed 1 package in 6s".into()
            },
            error: None,
        });
        match afterwards {
            Afterwards::Taken => {
                program.source = ProgramSource::Machine;
                program.path = Some(machine.path.clone());
                program.version = after;
                program.compatibility = machine.compatibility.clone();
            }
            Afterwards::TermorcharnessCopy => {
                program.source = ProgramSource::Termorcharness;
                program.path = program.managed.path.clone();
                program.version = program.managed.version.clone();
            }
            Afterwards::Nothing => {
                program.source = ProgramSource::Missing;
                program.path = None;
                program.version = None;
            }
            Afterwards::Unchanged => {}
        }
        program.machine = Some(machine);
    }

    // ---------- instances de fournisseur ----------

    /// Les instances de la machine, dans l'ordre de `harness_provider_instances`.
    pub fn instance_views(&self) -> Vec<InstanceView> {
        let mut views = Vec::new();
        let state = |id: &str| {
            if self.overrides.get(id).and_then(|o| o.enabled) == Some(false) { InstanceAvailability::Disabled } else { InstanceAvailability::Ready }
        };
        for engine in engines() {
            let Some((borrowed_login, auth)) = instance_spec(&engine.id) else { continue };
            let base = |id: String, label: Option<String>, borrowed: bool, default: bool| InstanceView {
                availability: state(&id),
                id,
                driver: engine.id.clone(),
                label,
                auth: auth[0],
                borrowed,
                default,
                created_at_ms: None,
                legacy_account: None,
                duplicate_of: None,
                endpoint: None,
                base_url: None,
            };
            if borrowed_login {
                let id = format!("{}-cli", engine.id);
                let label = self.overrides.get(&id).and_then(|o| o.label.clone());
                views.push(base(id, label, true, false));
            }
            let label = self.overrides.get(&engine.id).and_then(|o| o.label.clone());
            views.push(base(engine.id.clone(), label, false, true));
            let mut others: Vec<InstanceView> = Vec::new();
            if engine.accounts {
                for rec in self.books.get(&engine.id).into_iter().flatten() {
                    let account = &rec.account;
                    if account.id == "default" || account.id == "cli" {
                        continue;
                    }
                    let mut v = base(format!("{}-{}", engine.id, account.id), account.label.clone(), false, false);
                    v.created_at_ms = account.created_at_ms;
                    v.legacy_account = Some(account.id.clone());
                    others.push(v);
                }
            }
            for rec in self.api_instances.iter().filter(|r| r.driver == engine.id) {
                let endpoint = engine.api_endpoints.iter().find(|a| Some(a.id) == rec.endpoint);
                let availability = if !rec.key_in_vault {
                    InstanceAvailability::Unavailable(format!(
                        "{} : clé absente du coffre de la machine",
                        endpoint.map(|e| e.variable.as_str()).unwrap_or("clé")
                    ))
                } else if rec.enabled {
                    InstanceAvailability::Ready
                } else {
                    InstanceAvailability::Disabled
                };
                let mut v = base(rec.id.clone(), Some(rec.label.clone()), false, false);
                v.auth = AuthMethod::ApiKey;
                v.availability = availability;
                v.created_at_ms = Some(rec.created_at_ms);
                v.endpoint = rec.endpoint;
                others.push(v);
            }
            others.sort_by(|a, b| a.created_at_ms.unwrap_or(i64::MIN).cmp(&b.created_at_ms.unwrap_or(i64::MIN)).then_with(|| a.id.cmp(&b.id)));
            views.extend(others);
        }
        // Les instances déclaratives : après le registre, tant que le drapeau est allumé ; coupé, par id.
        let on = self.flag_now("providers.declarative");
        let mut declarative: Vec<&ApiInstanceRec> = self.api_instances.iter().filter(|r| r.driver == DECLARATIVE_DRIVER).collect();
        if on {
            declarative.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms).then_with(|| a.id.cmp(&b.id)));
        } else {
            declarative.sort_by(|a, b| a.id.cmp(&b.id));
        }
        for rec in declarative {
            let availability = if !on {
                InstanceAvailability::Unavailable(format!("moteur « {DECLARATIVE_DRIVER} » inconnu de cette version de termorcharness"))
            } else if !rec.key_in_vault {
                InstanceAvailability::Unavailable(format!("{DECLARATIVE_KEY_VAR} : clé absente du coffre de la machine"))
            } else if rec.enabled {
                InstanceAvailability::Ready
            } else {
                InstanceAvailability::Disabled
            };
            views.push(InstanceView {
                id: rec.id.clone(),
                driver: DECLARATIVE_DRIVER.into(),
                label: Some(rec.label.clone()),
                auth: AuthMethod::ApiKey,
                borrowed: false,
                default: false,
                availability,
                created_at_ms: Some(rec.created_at_ms),
                legacy_account: None,
                duplicate_of: None,
                endpoint: None,
                base_url: if on { rec.base_url.clone() } else { None },
            });
        }
        views
    }

    /// Une instance listée, ou le refus du vrai harness.
    fn instance_view(&self, id: &str) -> R<InstanceView> {
        self.instance_views().into_iter().find(|v| v.id == id).ok_or_else(|| {
            if self.removed_instances.contains(id) {
                format!("l’instance {id} a été retirée")
            } else {
                format!("instance {id} inconnue sur cette machine")
            }
        })
    }

    /// L'instance d'une session qui démarre : celle du moteur, prête.
    pub fn ready_instance(&self, engine: &str, id: &str) -> R<String> {
        let view = self.instance_view(&parse_instance_id(id)?)?;
        if view.driver != engine {
            return Err(format!("instance {id} inconnue sur cette machine"));
        }
        match view.availability {
            InstanceAvailability::Disabled => Err(format!("instance {id} désactivée")),
            InstanceAvailability::Unavailable(reason) => Err(format!("instance {id} indisponible : {reason}")),
            InstanceAvailability::Ready => Ok(id.into()),
        }
    }

    fn instance_label(value: &str) -> R<String> {
        let label = value.trim();
        if label.is_empty() || label.chars().count() > 64 || has_control(label) {
            return Err("nom d’instance invalide : de 1 à 64 caractères, sur une ligne".into());
        }
        Ok(label.into())
    }

    fn fresh_instance_id(&self, driver: &str, label: &str) -> R<String> {
        let base = format!("{driver}-{}", instance_slug(label));
        let taken: Vec<String> = self.instance_views().into_iter().map(|v| v.id).chain(self.removed_instances.iter().cloned()).collect();
        for n in 1..1000 {
            let candidate = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            if !taken.contains(&candidate) {
                return parse_instance_id(&candidate);
            }
        }
        Err("aucun identifiant libre pour cette instance".into())
    }

    pub fn add_provider_instance(&mut self, params: &Value) -> R<Value> {
        let driver = str_of(params, "driver");
        let engine = self.driver(&driver)?;
        let label = Self::instance_label(&str_of(params, "label"))?;
        let auth: AuthMethod = params.get("auth").cloned().and_then(|a| serde_json::from_value(a).ok()).ok_or_else(|| {
            format!("{} ne prend pas cette méthode de connexion en charge", engine.name)
        })?;
        let (_, methods) = instance_spec(&engine.id).unwrap_or((false, vec![]));
        if !methods.contains(&auth) {
            return Err(format!("{} ne prend pas cette méthode de connexion en charge", engine.name));
        }
        let api_key = opt_str(params, "apiKey");
        let endpoint = params.get("endpoint").filter(|e| !e.is_null()).cloned();
        match auth {
            AuthMethod::Subscription => {
                if api_key.is_some() || endpoint.is_some() {
                    return Err("une clé d’API ne va pas avec un abonnement".into());
                }
                let account = self.add_engine_account(&engine.id, &label)?;
                self.instance_views()
                    .into_iter()
                    .find(|v| v.driver == engine.id && v.legacy_account.as_deref() == Some(account.id.as_str()))
                    .map(|v| to_value(&v))
                    .ok_or_else(|| format!("compte {} créé, mais son instance est introuvable", account.id))
            }
            AuthMethod::ApiKey => {
                let chosen = match &endpoint {
                    None => engine.api_endpoints.first(),
                    Some(e) => engine.api_endpoints.iter().find(|a| Some(to_value(&a.id)) == Some(e.clone())),
                };
                let Some(chosen) = chosen else { return Err(format!("{} n’atteint pas ce point d’accès", engine.name)) };
                check_api_key(api_key.as_deref())?;
                let id = self.fresh_instance_id(&engine.id, &label)?;
                self.api_instances.push(ApiInstanceRec {
                    id: id.clone(),
                    driver: engine.id.clone(),
                    label,
                    endpoint: Some(chosen.id),
                    base_url: None,
                    models: None,
                    key_in_vault: true,
                    enabled: true,
                    created_at_ms: self.clock,
                });
                self.instance_view(&id).map(|v| to_value(&v))
            }
            AuthMethod::AgentProviders => Err(format!("les fournisseurs de {} se connectent dans son terminal", engine.name)),
        }
    }

    pub fn update_provider_instance(&mut self, params: &Value) -> R<Value> {
        let id = parse_instance_id(&str_of(params, "instance"))?;
        let label = match opt_str(params, "label") {
            Some(l) => Some(Self::instance_label(&l)?),
            None => None,
        };
        let api_key = opt_str(params, "apiKey");
        if api_key.is_some() {
            check_api_key(api_key.as_deref())?;
        }
        let view = self.instance_view(&id)?;
        if api_key.is_some() && view.auth != AuthMethod::ApiKey {
            return Err(format!("l’instance {id} n’a pas de clé d’API"));
        }
        let implicit = view.default || view.borrowed;
        if let (Some(l), Some(account)) = (&label, &view.legacy_account) {
            if !implicit {
                self.rename_engine_account(&view.driver, account, l)?;
            }
        }
        let enabled = params.get("enabled").and_then(Value::as_bool);
        let api = self.api_instances.iter_mut().find(|r| r.id == id);
        match api {
            Some(api) => {
                if api_key.is_some() {
                    api.key_in_vault = true;
                }
                if let Some(l) = &label {
                    api.label = l.clone();
                }
                if let Some(e) = enabled {
                    api.enabled = e;
                }
            }
            None => {
                if let Some(l) = label.filter(|_| implicit) {
                    self.overrides.entry(id.clone()).or_default().label = Some(l);
                }
                if let Some(e) = enabled {
                    self.overrides.entry(id.clone()).or_default().enabled = Some(e);
                }
            }
        }
        self.instance_view(&id).map(|v| to_value(&v))
    }

    pub fn remove_provider_instance(&mut self, params: &Value) -> R<Value> {
        let id = parse_instance_id(&str_of(params, "instance"))?;
        let view = self.instance_view(&id)?;
        if view.borrowed {
            return Err("le compte du CLI appartient à son programme : termorcharness ne le retire pas".into());
        }
        if view.default {
            return Err(format!("l’instance par défaut de {} ne se retire pas : désactive-la", self.driver(&view.driver)?.name));
        }
        if let Some(account) = &view.legacy_account {
            self.remove_engine_account(&view.driver, account)?;
            self.overrides.remove(&id);
            return Ok(Value::Null);
        }
        let users =
            self.tasks.values().filter(|t| t.view.instance == id && !matches!(t.view.state, TaskState::Closed | TaskState::Failed)).count();
        if users > 0 {
            return Err(format!(
                "{users} session(s) travaille(nt) avec cette instance : ferme-les ou passe-les sur une autre avant de la retirer"
            ));
        }
        self.api_instances.retain(|r| r.id != id);
        self.removed_instances.insert(id);
        Ok(Value::Null)
    }

    pub fn add_provider_endpoint(&mut self, params: &Value) -> R<Value> {
        if !self.flag_now("providers.declarative") {
            return Err(DECLARATIVE_OFF.into());
        }
        let label = Self::instance_label(&str_of(params, "label"))?;
        check_api_key(opt_str(params, "apiKey").as_deref())?;
        let models = params.get("models").filter(|m| !m.is_null());
        if let Some(m) = models {
            check_endpoint_models(m)?;
        }
        let base_url = str_of(params, "baseUrl").trim().to_string();
        check_base_url(&base_url)?;
        let id = self.fresh_instance_id(DECLARATIVE_DRIVER, &label)?;
        self.api_instances.push(ApiInstanceRec {
            id: id.clone(),
            driver: DECLARATIVE_DRIVER.into(),
            label,
            endpoint: None,
            base_url: Some(base_url),
            models: models.and_then(|m| serde_json::from_value(m.clone()).ok()),
            key_in_vault: true,
            enabled: true,
            created_at_ms: self.clock,
        });
        self.instance_view(&id).map(|v| to_value(&v))
    }

    // ---------- serveurs MCP ----------

    pub fn mcp_servers(&self, params: &Value) -> Value {
        let folders: Vec<String> = params
            .get("folders")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(Value::as_str).filter(|f| is_absolute_path(f)).take(64).map(str::to_string).collect())
            .unwrap_or_default();
        let mut listed: Vec<ProjectRec> = Vec::new();
        let named: Vec<ProjectRec> = folders.iter().filter_map(|f| self.project_of_folder(f).ok()).collect();
        for rec in named.into_iter().chain(self.decided_projects()) {
            if !listed.iter().any(|p| same_path(&p.project, &rec.project)) {
                listed.push(rec);
            }
        }
        let projects: Vec<ProjectMcpServers> = listed
            .iter()
            .filter_map(|rec| {
                let view = self.trust_view(rec);
                let servers: Vec<&DeclRec> =
                    if rec.present { rec.declared.iter().filter(|d| d.kind == DeclarationKind::Mcp).collect() } else { vec![] };
                if servers.is_empty() {
                    return None;
                }
                Some(ProjectMcpServers {
                    project: view.project.clone(),
                    state: view.state,
                    present: view.present,
                    servers: servers
                        .iter()
                        .map(|d| {
                            let decl = declaration(d);
                            ProjectMcpServer {
                                server: mcp_view(&d.name, &d.source, d.config.as_ref().unwrap_or(&Value::Null)),
                                trusted: view.trusted.iter().any(|t| same_declaration(t, &decl)),
                            }
                        })
                        .collect(),
                })
            })
            .collect();
        to_value(&McpSettings {
            file: format!("{DATA_DIR}\\mcp.json"),
            servers: self.mcp_user.iter().map(|s| mcp_view(&s.name, "user", &s.config)).collect(),
            error: None,
            projects,
        })
    }

    fn mcp_server_name(value: &str) -> R<String> {
        if !mcp_name_ok(value) {
            return Err(format!("nom de serveur invalide « {value} » : lettres, chiffres, - et _, 64 au plus"));
        }
        Ok(value.into())
    }

    pub fn add_mcp_server(&mut self, params: &Value) -> R<Value> {
        let name = Self::mcp_server_name(&str_of(params, "name"))?;
        let config = params.get("config").cloned().unwrap_or(Value::Null);
        if !config.is_object() || config.to_string().len() > 64 * 1024 {
            return Err("configuration de serveur invalide : un objet JSON est attendu".into());
        }
        // Protocole 4 : la syntaxe OpenCode (`McpAddCall::orcharness_params`), rangée sous la forme commune.
        let config = if self.rpc_protocol.is_some_and(|p| p >= 4) { common_mcp_entry(config) } else { config };
        parse_mcp_entry(&name, &config).map_err(|e| format!("serveurs MCP : {e}"))?;
        if self.mcp_user.iter().any(|s| s.name == name) {
            return Err(format!("serveurs MCP : un serveur {name} existe déjà"));
        }
        let mut kept = config;
        if let Some(o) = kept.as_object_mut() {
            o.remove("disabled");
        }
        self.mcp_user.push(McpUserRec { name, config: kept });
        self.mcp_user.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Value::Null)
    }

}

/// `{"type":"local","command":[programme, arguments…],"environment":{…}}` ou
/// `{"type":"remote","transport":…,"url":…,"headers":{…}}` (RPC 4) sous la forme commune de
/// `mcpServers` ; une autre forme reste telle quelle.
fn common_mcp_entry(config: Value) -> Value {
    let mut entry = serde_json::Map::new();
    match config.get("type").and_then(Value::as_str) {
        Some("local") => {
            let command = config.get("command").and_then(Value::as_array).cloned().unwrap_or_default();
            let Some((program, args)) = command.split_first() else { return config };
            entry.insert("command".into(), program.clone());
            if !args.is_empty() {
                entry.insert("args".into(), Value::Array(args.to_vec()));
            }
            if let Some(env) = config.get("environment") {
                entry.insert("env".into(), env.clone());
            }
        }
        Some("remote") => {
            entry.insert("type".into(), config.get("transport").cloned().unwrap_or_else(|| json!("http")));
            for key in ["url", "headers"] {
                if let Some(value) = config.get(key) {
                    entry.insert(key.into(), value.clone());
                }
            }
        }
        _ => return config,
    }
    Value::Object(entry)
}

impl State {
    pub fn remove_mcp_server(&mut self, params: &Value) -> R<Value> {
        let name = Self::mcp_server_name(&str_of(params, "name"))?;
        let Some(at) = self.mcp_user.iter().position(|s| s.name == name) else { return Err(format!("serveurs MCP : pas de serveur {name}")) };
        self.mcp_user.remove(at);
        Ok(Value::Null)
    }

    pub fn enable_mcp_server(&mut self, params: &Value) -> R<Value> {
        let name = Self::mcp_server_name(&str_of(params, "name"))?;
        let enabled = params.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let Some(server) = self.mcp_user.iter_mut().find(|s| s.name == name) else { return Err(format!("serveurs MCP : pas de serveur {name}")) };
        if let Some(o) = server.config.as_object_mut() {
            if enabled {
                o.remove("disabled");
            } else {
                o.insert("disabled".into(), json!(true));
            }
        }
        Ok(Value::Null)
    }

    pub fn probe_mcp_server(&mut self, params: &Value) -> R<Reply> {
        let name = Self::mcp_server_name(&str_of(params, "name"))?;
        let Some(server) = self.mcp_user.iter().find(|s| s.name == name) else { return Err(format!("serveurs MCP : pas de serveur {name}")) };
        let entry = parse_mcp_entry(&name, &server.config).map_err(|e| format!("serveurs MCP : {e}"))?;
        let failed = |error: String| to_value(&McpProbe { name: name.clone(), tools: vec![], error: Some(error) });
        if entry.disabled {
            return Ok(Reply::Now(failed("serveur coupé".into())));
        }
        let missing = entry
            .texts
            .iter()
            .flat_map(|t| references(t))
            .find(|r| r.fallback.is_none() && !MACHINE_VARIABLES.contains(&r.name.as_str()));
        if let Some(missing) = missing {
            return Ok(Reply::Now(failed(format!("{name} : variable {} absente sur cette machine", missing.name))));
        }
        let result = match mcp_tools(&name) {
            Some(tools) => to_value(&McpProbe { name: name.clone(), tools, error: None }),
            None => failed(if entry.transport == "stdio" {
                format!("{name} : {} introuvable dans le PATH de la machine", entry.command)
            } else {
                format!("{name} : {} injoignable (délai de 20 s dépassé)", redact_url(&entry.url))
            }),
        };
        let (tx, rx) = oneshot::channel();
        self.after(SETUP_PROBE, move |_| {
            let _ = tx.send(Ok(result));
        });
        Ok(Reply::Later(rx))
    }

    // ---------- places ----------

    pub fn places_view(&self) -> PlacesView {
        let running = |engine: &str| -> Vec<String> {
            self.tasks
                .values()
                .filter(|t| t.view.engine == engine && matches!(t.view.state, TaskState::Starting | TaskState::Running))
                .map(|t| t.view.task_id.clone())
                .collect()
        };
        let mut list: Vec<EnginePlaces> = engines()
            .iter()
            .map(|e| EnginePlaces { engine: e.id.clone(), limit: self.limits.get(&e.id).copied(), running: running(&e.id), queued: vec![] })
            .collect();
        let declarative = running(DECLARATIVE_DRIVER);
        if !declarative.is_empty() {
            list.push(EnginePlaces { engine: DECLARATIVE_DRIVER.into(), limit: None, running: declarative, queued: vec![] });
        }
        PlacesView { engines: list, error: None, file: format!("{DATA_DIR}\\engine-limits.json"), min_limit: MIN_LIMIT, max_limit: MAX_LIMIT }
    }

    pub fn set_engine_limit(&mut self, params: &Value) -> R<Value> {
        if let Some(unknown) = params.as_object().and_then(|o| o.keys().find(|k| *k != "engine" && *k != "limit")) {
            return Err(format!("unknown field `{unknown}`, expected `engine` or `limit`"));
        }
        let limit = params.get("limit").filter(|l| !l.is_null());
        if let Some(l) = limit {
            if !is_integer(l) {
                return Err(format!("invalid type: floating point `{}`, expected usize", js_number(l)));
            }
            if l.as_f64().is_some_and(|f| f < 0.0) {
                return Err(format!("invalid value: integer `{}`, expected usize", js_number(l)));
            }
        }
        let engine = self.driver(&str_of(params, "engine"))?;
        let limit = limit.and_then(Value::as_f64).map(|f| f as i64);
        if let Some(l) = limit.filter(|l| *l < MIN_LIMIT as i64 || *l > MAX_LIMIT as i64) {
            return Err(format!("une limite de places va de {MIN_LIMIT} à {MAX_LIMIT}, ou sans limite : pas {l}"));
        }
        match limit {
            None => self.limits.remove(&engine.id),
            Some(l) => self.limits.insert(engine.id.clone(), l as u32),
        };
        Ok(to_value(&self.places_view()))
    }

    // ---------- budget partagé ----------

    pub fn budget_pool(&mut self, params: &Value) -> R<Value> {
        let id = str_of(params, "taskId");
        if !is_task_id(&id) {
            return Err(invalid_task_id(&id));
        }
        Ok(to_value(&self.coordinator_pool(&id)?.view()))
    }

    pub fn set_budget(&mut self, params: &Value) -> R<Value> {
        let fields = ["taskId", "tokens", "usd", "shared"];
        if let Some(unknown) = params.as_object().and_then(|o| o.keys().find(|k| !fields.contains(&k.as_str()))) {
            return Err(format!(
                "paramètres invalides : unknown field `{unknown}`, expected one of {}",
                fields.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ")
            ));
        }
        let Some(shared) = params.get("shared").and_then(Value::as_bool) else {
            return Err("paramètres invalides : missing field `shared`".into());
        };
        let tokens = params.get("tokens").filter(|t| !t.is_null());
        if let Some(t) = tokens {
            if !is_integer(t) {
                return Err(format!("paramètres invalides : invalid type: floating point `{}`, expected u64", js_number(t)));
            }
            if t.as_f64().is_some_and(|f| f < 0.0) {
                return Err(format!("paramètres invalides : invalid value: integer `{}`, expected u64", js_number(t)));
            }
        }
        let tokens = tokens.and_then(Value::as_f64).map(|f| f as u64);
        let usd = params.get("usd").and_then(Value::as_f64);
        if !shared {
            return Err("Choisis le budget partagé du coordinateur".into());
        }
        let id = str_of(params, "taskId");
        if !is_task_id(&id) {
            return Err(invalid_task_id(&id));
        }
        self.coordinator_pool(&id)?;
        if tokens == Some(0) {
            return Err("budget en jetons : un entier positif".into());
        }
        if usd.is_some_and(|u| !u.is_finite() || u <= 0.0) {
            return Err("budget en dollars : un montant positif".into());
        }
        if tokens.is_some_and(|t| t > MAX_POOL_TOKENS) {
            return Err("Le plafond de jetons est trop élevé".into());
        }
        let pool = self.coordinator_pool(&id)?;
        let changed = tokens != pool.tokens || usd != pool.usd;
        if changed {
            pool.tokens = tokens;
            pool.usd = usd;
            pool.early_stop = None;
            pool.warned.clear();
        }
        let view = pool.view();
        if changed {
            self.pool_changed(&id);
        }
        Ok(to_value(&view))
    }

    // ---------- confiance des projets ----------

    fn decided_projects(&self) -> Vec<ProjectRec> {
        let mut list: Vec<ProjectRec> = self.projects.iter().filter(|p| p.trust.is_some()).cloned().collect();
        list.sort_by_key(|p| std::cmp::Reverse(p.trust.as_ref().map_or(0, |t| t.decided_at_ms)));
        list
    }

    fn found(rec: &ProjectRec) -> Vec<Declaration> {
        if rec.present { rec.declared.iter().map(declaration).collect() } else { vec![] }
    }

    fn trust_view(&self, rec: &ProjectRec) -> ProjectTrust {
        let found = Self::found(rec);
        let trusted = rec.trust.as_ref().map(|t| t.declarations.clone()).unwrap_or_default();
        let state = if found.is_empty() {
            TrustState::Nothing
        } else if rec.trust.is_none() {
            TrustState::Undecided
        } else if found.iter().all(|d| trusted.iter().any(|t| same_declaration(t, d))) {
            TrustState::Trusted
        } else {
            TrustState::Changed
        };
        ProjectTrust {
            project: rec.project.clone(),
            state,
            declarations: found,
            skipped: if rec.present { rec.skipped.clone() } else { vec![] },
            trusted,
            decided_at_ms: rec.trust.as_ref().map(|t| t.decided_at_ms),
            present: rec.present,
        }
    }

    /// Le projet d'un dossier : celui de la démo qui le contient, sinon le dossier lui-même.
    fn project_of_folder(&self, folder: &str) -> R<ProjectRec> {
        if !is_absolute_path(folder) {
            return Err(format!("le dossier doit être un chemin absolu : {folder}"));
        }
        match self.projects.iter().find(|p| within(folder, &p.project)) {
            Some(rec) if !rec.present => Err(format!("dossier {folder} : Le chemin d’accès spécifié est introuvable. (os error 3)")),
            Some(rec) => Ok(rec.clone()),
            None => Ok(ProjectRec { project: machine_path(folder), present: true, declared: vec![], skipped: vec![], trust: None }),
        }
    }

    pub fn trusted_projects(&self) -> Value {
        to_value(&self.decided_projects().iter().map(|p| self.trust_view(p)).collect::<Vec<_>>())
    }

    pub fn project_trust(&self, params: &Value) -> R<Value> {
        Ok(to_value(&self.trust_view(&self.project_of_folder(&str_of(params, "folder"))?)))
    }

    pub fn trust_project(&mut self, params: &Value) -> R<Value> {
        let digests: Vec<String> = params
            .get("digests")
            .and_then(Value::as_array)
            .map(|l| l.iter().map(|d| d.as_str().unwrap_or("x").to_string()).collect())
            .unwrap_or_default();
        let hex64 = |d: &str| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit());
        if digests.is_empty() || digests.len() > 1024 || !digests.iter().all(|d| hex64(d)) {
            return Err("empreintes de déclarations invalides".into());
        }
        let rec = self.project_of_folder(&str_of(params, "folder"))?;
        let found = Self::found(&rec);
        let mut read: Vec<String> = found.iter().map(|d| d.sha256.clone()).collect();
        read.sort();
        let mut seen = digests.clone();
        seen.sort();
        if found.is_empty() || read != seen {
            return Err("confiance du projet : les déclarations du projet ont changé depuis leur lecture : relis-les avant de décider".into());
        }
        let kept: Vec<Declaration> = rec
            .trust
            .as_ref()
            .map(|t| t.declarations.iter().filter(|old| !found.iter().any(|d| d.kind == old.kind && d.source == old.source && d.name == old.name)).cloned().collect())
            .unwrap_or_default();
        let trust = TrustRec { decided_at_ms: self.clock, declarations: found.into_iter().chain(kept).collect() };
        let project = rec.project.clone();
        match self.projects.iter_mut().find(|p| p.project == project) {
            Some(p) => p.trust = Some(trust),
            None => self.projects.push(ProjectRec { trust: Some(trust), ..rec }),
        }
        let rec = self.projects.iter().find(|p| p.project == project).cloned().ok_or("projet introuvable")?;
        Ok(to_value(&self.trust_view(&rec)))
    }

    pub fn distrust_project(&mut self, params: &Value) -> R<Value> {
        let value = str_of(params, "project");
        if value.chars().count() > 4096 || value.contains('\0') || !is_absolute_path(&value) {
            return Err(format!("chemin de projet invalide : {}", quoted(&value)));
        }
        let Some(rec) = self.projects.iter_mut().find(|p| same_path(&p.project, &value)) else { return Ok(json!(false)) };
        if rec.trust.is_none() {
            return Ok(json!(false));
        }
        rec.trust = None;
        let project = rec.project.clone();
        let ids: Vec<String> = self
            .tasks
            .values()
            .filter(|t| within(&t.view.repo, &project) && t.view.state != TaskState::Closed)
            .map(|t| t.view.task_id.clone())
            .collect();
        for id in ids {
            self.abort_turn(&id, "La confiance du projet a été révoquée.");
            self.close(&id)?;
        }
        Ok(json!(true))
    }

    // ---------- drapeaux ----------

    pub fn flags(&self) -> Vec<FlagView> {
        FLAG_SPECS
            .iter()
            .map(|spec| {
                let (on, source) = self.flags_applied.get(spec.name).copied().unwrap_or((spec.default, FlagSource::Default));
                FlagView {
                    name: spec.name.into(),
                    summary: match (spec.name, self.harness_name()) {
                        ("changes.publish", "orcharness") => super::flag_text::summary(spec).replace("termorcharness/", "orcharness/"),
                        _ => super::flag_text::summary(spec),
                    },
                    stage: spec.stage,
                    on,
                    source,
                    next: self.flag_now(spec.name),
                    settable: spec.settable,
                }
            })
            .collect()
    }

    fn flags_written(&self) {
        if let Some(hook) = &self.on_flags_file {
            hook(&self.flags_file);
        }
    }

    pub fn set_flag(&mut self, params: &Value) -> R<Value> {
        let name = str_of(params, "name");
        let Some(spec) = super::flags::flag_spec(&name) else { return Err(unknown_flag(&name)) };
        if !spec.settable {
            return Err(format!(
                "le flag {} ne se règle pas depuis la fenêtre : il se choisit sur la machine (flags.json, {} ou --flag)",
                spec.name, crate::settings::flags::flags_env(self.rpc_protocol)
            ));
        }
        match params.get("on").and_then(Value::as_bool) {
            None => self.flags_file.remove(&name),
            Some(on) => self.flags_file.insert(name, on),
        };
        self.flags_written();
        Ok(to_value(&self.flags()))
    }

    pub fn set_flag_file(&mut self, params: &Value) -> R<Value> {
        let name = str_of(params, "name");
        if name != "runtime.goal" && name != "plan.auto-advance" {
            return Err(format!("Inser n'écrit que runtime.goal et plan.auto-advance dans flags.json : {name} se règle ailleurs"));
        }
        let file = format!("{DATA_DIR}\\flags.json");
        if params.get("expectedFile").is_some_and(|path| path.as_str() != Some(&file)) {
            return Err("Le fichier des réglages du Kernel a changé.".into());
        }
        let on = params.get("on").and_then(Value::as_bool);
        if self.flags_file.get(&name).copied() == on {
            return Ok(to_value(&FlagFileWritten { file, backup: None, changed: false }));
        }
        let existed = !self.flags_file.is_empty();
        match on {
            None => self.flags_file.remove(&name),
            Some(on) => self.flags_file.insert(name, on),
        };
        self.flags_written();
        Ok(to_value(&FlagFileWritten { file, backup: existed.then(|| format!("{DATA_DIR}\\flags.json.bak")), changed: true }))
    }

    // ---------- modules expérimentaux ----------

    fn require_module(&self, flag: &str, what: &str) -> R<()> {
        if !self.flag_on(flag) {
            return Err(module_off(what, flag));
        }
        Ok(())
    }

    fn fallbacks_view(&self) -> QuotaFallbacks {
        QuotaFallbacks {
            file: format!("{DATA_DIR}\\engine-fallbacks.json"),
            state: if self.fallbacks_file.is_some() { ModuleFileState::Ready } else { ModuleFileState::Absent },
            reason: None,
            fallbacks: self.fallbacks_file.clone().unwrap_or_default(),
            max_fallbacks: MAX_FALLBACKS,
        }
    }

    pub fn quota_fallbacks(&self) -> R<Value> {
        self.require_module("quota.fallback", "relais de quota")?;
        Ok(to_value(&self.fallbacks_view()))
    }

    pub fn save_quota_fallbacks(&mut self, params: &Value) -> R<Value> {
        check_fields(params, &["fallbacks"], &["fallbacks"])?;
        self.require_module("quota.fallback", "relais de quota")?;
        self.fallbacks_file = Some(parse_fallbacks(&params["fallbacks"])?);
        Ok(to_value(&self.fallbacks_view()))
    }

    fn tick_schedules(&mut self) {
        for entry in self.schedules_file.clone().unwrap_or_default() {
            let digest = entry_digest(&entry);
            let kept = self.schedule_runs.get(&entry.id);
            if kept.is_some_and(|(d, _)| *d == digest) {
                continue;
            }
            let run = ScheduleRun {
                since_ms: self.clock,
                last_slot_ms: kept.and_then(|(_, r)| r.last_slot_ms),
                last_task: kept.and_then(|(_, r)| r.last_task.clone()),
                failures: 0,
                disabled: None,
                starting: None,
                start_reason: None,
            };
            self.schedule_runs.insert(entry.id.clone(), (digest, run));
        }
    }

    fn schedules_view(&self) -> Schedules {
        Schedules {
            file: format!("{DATA_DIR}\\schedules.json"),
            state: if self.schedules_file.is_some() { ModuleFileState::Ready } else { ModuleFileState::Absent },
            reason: None,
            schedules: self
                .schedules_file
                .iter()
                .flatten()
                .map(|entry| ScheduleView {
                    entry: entry.clone(),
                    run: self.schedule_runs.get(&entry.id).filter(|(d, _)| *d == entry_digest(entry)).map(|(_, r)| r.clone()),
                })
                .collect(),
            max_schedules: MAX_SCHEDULES,
            min_every_minutes: MIN_EVERY_MINUTES,
            max_every_minutes: MAX_EVERY_MINUTES,
            max_failures: MAX_FAILURES,
        }
    }

    pub fn schedules(&mut self) -> R<Value> {
        self.require_module("schedules", "planifications")?;
        self.tick_schedules();
        Ok(to_value(&self.schedules_view()))
    }

    pub fn save_schedules(&mut self, params: &Value) -> R<Value> {
        check_fields(params, &["schedules"], &["schedules"])?;
        check_schedule_fields(&params["schedules"])?;
        self.require_module("schedules", "planifications")?;
        let next: Vec<ScheduleEntry> = parse(&params["schedules"])?;
        // La fenêtre n'écrit jamais d'approbation (elle vient d'une proposition d'agent).
        for previous in self.schedules_file.iter().flatten().filter(|e| e.approval.is_some()) {
            if let Some(kept) = next.iter().find(|e| e.id == previous.id) {
                if entry_digest(&ScheduleEntry { enabled: kept.enabled, ..previous.clone() }) != entry_digest(kept) {
                    return Err(APPROVED_LOCKED.into());
                }
            }
        }
        let ids: Vec<String> = engines().into_iter().map(|e| e.id).collect();
        parse_schedules(&next, &ids.iter().map(String::as_str).collect::<Vec<_>>())?;
        self.schedule_runs.retain(|id, _| next.iter().any(|e| &e.id == id));
        self.schedules_file = Some(next);
        Ok(to_value(&self.schedules_view()))
    }

    fn secrets_view(&self) -> SecretIdentities {
        SecretIdentities {
            file: format!("{DATA_DIR}\\{IDENTITIES_FILE}"),
            state: if self.identities_file.is_some() { ModuleFileState::Ready } else { ModuleFileState::Absent },
            reason: None,
            identities: self
                .identities_file
                .iter()
                .flatten()
                .map(|entry| SecretIdentityView { entry: entry.clone(), stored: self.stored_secrets.contains(&entry.name), vault_error: None })
                .collect(),
            vault: Vault::File,
        }
    }

    pub fn secret_identities(&self) -> R<Value> {
        self.require_module("secrets.broker", "courtier de secrets")?;
        Ok(to_value(&self.secrets_view()))
    }

    pub fn save_secret_identities(&mut self, params: &Value) -> R<Value> {
        check_fields(params, &["identities"], &["identities"])?;
        let Some(list) = params["identities"].as_array() else {
            return Err("paramètres invalides : invalid type: expected a sequence".into());
        };
        for entry in list {
            check_fields(entry, &["name", "hosts", "header"], &["name", "hosts", "header"])?;
        }
        self.require_module("secrets.broker", "courtier de secrets")?;
        let identities: Vec<SecretIdentityEntry> = parse(&params["identities"])?;
        let declared = parse_identities(&identities)?;
        let before: Vec<String> = self.identities_file.iter().flatten().map(|i| i.name.clone()).collect();
        for name in before {
            if !declared.iter().any(|d| d.name == name) {
                self.stored_secrets.remove(&name);
            }
        }
        self.identities_file = Some(declared);
        Ok(to_value(&self.secrets_view()))
    }

    pub fn set_secret_value(&mut self, params: &Value) -> R<Value> {
        check_fields(params, &["name", "value"], &["name", "value"])?;
        self.require_module("secrets.broker", "courtier de secrets")?;
        let (name, value) = (str_of(params, "name"), str_of(params, "value"));
        let declared: Option<Vec<String>> = self.identities_file.as_ref().map(|l| l.iter().map(|i| i.name.clone()).collect());
        check_secret_value(&name, &value, declared.as_deref(), &format!("{DATA_DIR}\\{IDENTITIES_FILE}"))?;
        self.stored_secrets.insert(name);
        Ok(to_value(&self.secrets_view()))
    }

    pub fn remove_secret_value(&mut self, params: &Value) -> R<Value> {
        check_fields(params, &["name"], &["name"])?;
        self.require_module("secrets.broker", "courtier de secrets")?;
        let name = str_of(params, "name");
        check_reference(&name)?;
        self.stored_secrets.remove(&name);
        Ok(to_value(&self.secrets_view()))
    }

    /// Modifie le programme simulé d'un moteur (scénarios de test).
    pub fn patch_program(&mut self, engine: &str, patch: impl FnOnce(&mut EngineMaintenance)) {
        if let Some(p) = self.programs.get_mut(engine) {
            patch(p);
        }
    }

    // ---------- usage dans le temps, activité, OpenCode ----------

    pub fn usage_summary(&self, params: &Value) -> R<Value> {
        if self.unknown_methods.contains("harness_usage_summary") {
            return Err("méthode inconnue : harness_usage_summary".into());
        }
        let fields = ["sinceMs", "untilMs"];
        if let Some(unknown) = params.as_object().and_then(|o| o.keys().find(|k| !fields.contains(&k.as_str()))) {
            return Err(format!("paramètres invalides : unknown field `{unknown}`, expected `sinceMs` or `untilMs`"));
        }
        for name in fields {
            match params.get(name) {
                None => return Err(format!("paramètres invalides : missing field `{name}`")),
                Some(v) if !is_integer(v) => return Err(format!("paramètres invalides : invalid type: `{}`, expected i64", js_number(v))),
                _ => {}
            }
        }
        let since = params["sinceMs"].as_f64().unwrap_or(0.0) as i64;
        let until = params["untilMs"].as_f64().unwrap_or(0.0) as i64;
        if until <= since {
            return Err("période d'usage vide : untilMs doit suivre sinceMs".into());
        }
        if since % USAGE_SLOT != 0 || until % USAGE_SLOT != 0 {
            return Err("période d'usage invalide : ses bornes tombent sur un quart d'heure UTC".into());
        }
        if until - since > USAGE_MAX_DAYS * DAY {
            return Err(format!("période d'usage trop longue : {USAGE_MAX_DAYS} jours au plus"));
        }
        Ok(to_value(&usage_fixture(since, until, crate::now_ms())))
    }

    pub fn activity(&self, params: &Value) -> R<Value> {
        if self.unknown_methods.contains("harness_activity") {
            return Err("méthode inconnue : harness_activity".into());
        }
        for name in ["sinceMs", "utcOffsetMinutes"] {
            match params.get(name) {
                None => return Err(format!("paramètres invalides : missing field `{name}`")),
                Some(v) if !is_integer(v) => return Err(format!("paramètres invalides : invalid type: `{}`, expected i64", js_number(v))),
                _ => {}
            }
        }
        let since_ms = params["sinceMs"].as_f64().unwrap_or(0.0) as i64;
        let offset = params["utcOffsetMinutes"].as_f64().unwrap_or(0.0) as i32;
        let now = crate::now_ms();
        let since = since_ms.div_euclid(USAGE_SLOT) * USAGE_SLOT;
        let summary = usage_fixture(since, now.div_euclid(USAGE_SLOT) * USAGE_SLOT + USAGE_SLOT, now);
        Ok(to_value(&activity_from_usage(&summary, since_ms, offset)))
    }

    pub fn local_activity(&self, params: &Value) -> R<Value> {
        let call: LocalActivityCall = parse(params)?;
        Ok(to_value(&local_activity_fixture(call.since_ms, call.until_ms)))
    }

    pub fn opencode_settings(&self) -> R<Value> {
        if self.unknown_methods.contains("harness_opencode_settings") {
            return Err("méthode inconnue : harness_opencode_settings".into());
        }
        Ok(to_value(&open_code_view(&self.opencode)))
    }

    pub fn save_opencode_settings(&mut self, params: &Value) -> R<Value> {
        if self.unknown_methods.contains("harness_opencode_settings_save") {
            return Err("méthode inconnue : harness_opencode_settings_save".into());
        }
        if self.tasks.values().any(|t| t.view.engine == "opencode" && matches!(t.view.state, TaskState::Starting | TaskState::Running)) {
            return Err("attends la fin du tour OpenCode avant de modifier sa configuration".into());
        }
        self.opencode = save_open_code(&self.opencode, params)?;
        Ok(to_value(&open_code_view(&self.opencode)))
    }

    /// `harness_session_folder` : le dossier simulé d'une tâche sans projet.
    pub fn session_folder(&self, id: &str) -> R<Value> {
        if !is_task_id(id) {
            return Err(invalid_task_id(id));
        }
        Ok(json!(format!("C:\\termorcharness\\sessions\\{id}")))
    }

    pub fn flags_map(&self) -> BTreeMap<String, bool> {
        self.flags_file.clone()
    }
}

/// `^[^\s@-][^\s@]*@[^\s@.][^\s@]*\.[^\s@]+$`.
fn valid_email(e: &str) -> bool {
    let Some((local, domain)) = e.split_once('@') else { return false };
    let bad = |c: char| c.is_whitespace() || c == '@';
    if local.is_empty() || local.starts_with(['-']) || local.chars().any(bad) {
        return false;
    }
    if domain.is_empty() || domain.starts_with('.') || domain.chars().any(bad) {
        return false;
    }
    domain.rfind('.').is_some_and(|i| i > 0 && i + 1 < domain.len())
}
