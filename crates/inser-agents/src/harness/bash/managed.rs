//! Copie locale de session Bash. Ni une branche /wt ni un placement de secours.
//! Aucun chemin de copie n’est fourni par le client, même pour le contrôle en lecture seule.

use super::*;
use serde::Serialize;
use serde_json::json;

mod resume;
pub use resume::ManagedRelease;
pub(crate) use resume::{managed_resume_refused, recheck};

#[cfg(test)]
mod tests;

pub(crate) const START: &str = "harness_start_managed_worktree";
pub(crate) const CHECK: &str = "harness_managed_worktree_check";
pub(crate) const RESUME: &str = "harness_resume_managed_worktree";
pub(crate) const METHODS: [&str; 2] = [START, CHECK];

pub(crate) fn explain_start(error: String) -> String {
    super::explain(error)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManagedWorktreeGuard {
    pub(crate) head: String,
    proof: String,
}

impl ManagedWorktreeGuard {
    pub(crate) fn valid(&self) -> bool {
        matches!(self.head.len(), 40 | 64) && self.head.bytes().all(|b| b.is_ascii_hexdigit())
            && !self.proof.is_empty() && self.proof.len() <= 512 && self.proof.bytes().all(|b| b.is_ascii_graphic())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManagedWorktreeCheck {
    pub(crate) task_id: String,
    pub(crate) expected_created: u64,
    pub(crate) expected_created_ms: u64,
}

impl ManagedWorktreeCheck {
    pub(crate) fn valid(&self) -> bool {
        crate::harness::desktop_task(&self.task_id) && self.expected_created > 0 && self.expected_created_ms > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagedReport {
    Verified { files: u64, bytes: u64 },
    Blocked(&'static str),
}

pub(crate) fn reason(code: &str) -> &'static str {
    match code {
        "noRepository" => tr("Choose a local Git repository.", "Choisis un dépôt Git local."),
        "noCommit" => tr("This branch has no commit yet.", "Cette branche n’a pas encore de commit."),
        "busy" => tr("The repository is busy. Check again in a moment.", "Le dépôt est occupé. Vérifie de nouveau dans un instant."),
        "shared" => tr("Another session uses this copy.", "Une autre session utilise cette copie."),
        "changed" => tr("The repository or the copy changed. Check again.", "Le dépôt ou la copie a changé. Vérifie de nouveau."),
        "notLocal" => tr("Choose a project on this computer.", "Choisis un projet sur cette machine."),
        "notManaged" => tr("Bash does not manage this copy.", "Bash ne gère pas cette copie."),
        "gitOperation" => tr("A Git operation is in progress.", "Une opération Git est en cours."),
        "transforms" => tr("Git attributes or filters prevent verification.", "Des attributs ou filtres Git empêchent la vérification."),
        "special" => tr("A link or a special file prevents verification.", "Un lien ou un fichier spécial empêche la vérification."),
        "untracked" => tr("The copy contains additional files or folders, possibly ignored by Git.", "La copie contient des fichiers ou dossiers en plus, même ignorés par Git."),
        "index" => tr("The Git index differs or cannot be verified.", "L’index Git a changé ou ne peut pas être vérifié."),
        "modified" => tr("A file was changed or removed.", "Un fichier a été modifié ou retiré."),
        "tooLarge" => tr("This repository exceeds the verification limits.", "Ce dépôt dépasse les limites de vérification."),
        _ => tr("Bash could not verify the session copy.", "Bash n’a pas pu vérifier la copie de session."),
    }
}

fn probe(raw: Value) -> Result<ManagedWorktreeGuard, String> {
    if raw["kind"] != "folder" || raw.get("managedWorktreeBlocked").is_some() {
        return Err(reason(raw["managedWorktreeBlocked"].as_str().unwrap_or_default()).into());
    }
    serde_json::from_value::<ManagedWorktreeGuard>(raw["managedWorktree"].clone())
        .ok().filter(ManagedWorktreeGuard::valid).ok_or_else(|| reason("unverified").to_string())
}

fn confirmed(raw: &Value, id: &str) -> bool {
    raw["taskId"].as_str() == Some(id) && raw["managedWorktree"] == true
}

fn creation(id: &str, rows: &[JournalEvent]) -> Option<ManagedWorktreeCheck> {
    let [row] = rows else { return None };
    (row.task_id == id && row.seq > 0 && row.ts_ms > 0 && row.kind == "task.created"
        && row.payload.get("managedWorktree") == Some(&Value::Bool(true))).then(|| ManagedWorktreeCheck {
            task_id: id.to_owned(), expected_created: row.seq as u64, expected_created_ms: row.ts_ms as u64,
        })
}

fn read_report(raw: Value, expected: &ManagedWorktreeCheck) -> Result<ManagedReport, String> {
    let invalid = || reason("unverified").to_string();
    if raw["taskId"].as_str() != Some(&expected.task_id)
        || raw["created"].as_u64() != Some(expected.expected_created)
        || raw["createdMs"].as_u64() != Some(expected.expected_created_ms)
        || !raw["paths"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(invalid());
    }
    let files = raw["files"].as_u64().ok_or_else(invalid)?;
    let bytes = raw["bytes"].as_u64().ok_or_else(invalid)?;
    match (raw["status"].as_str(), raw.get("reason")) {
        (Some("verified"), None) if files <= 2_000 && bytes <= 64 << 20 && (files > 0 || bytes == 0) => {
            Ok(ManagedReport::Verified { files, bytes })
        }
        (Some("blocked"), Some(Value::String(code))) if files == 0 && bytes == 0 && !code.is_empty() => {
            Ok(ManagedReport::Blocked(reason(code)))
        }
        _ => Err(invalid()),
    }
}

fn start_key(id: &str) -> String {
    format!("managed-start:{id}")
}

pub(crate) enum ManagedAdmission {
    Started,
    Absent,
    Uncertain,
}

impl HarnessClient {
    pub(crate) fn managed_probe(&self, folder: String) -> HarnessFuture<ManagedWorktreeGuard> {
        self.call("harness_folder_kind", json!({ "folder":folder, "managedWorktree":true }))
            .map(|r| r.map_err(|_| reason("unavailable").to_string()).and_then(probe)).boxed()
    }

    pub(crate) fn start_managed(
        &self, call: StartCall, guard: &ManagedWorktreeGuard, npm_registry: bool, measure: bool,
    ) -> HarnessFuture<(TaskView, Option<u64>)> {
        let mut args = measure_turn(bash_turn(json!(call), npm_registry), measure);
        args["managedWorktree"] = json!(guard);
        args["idempotencyKey"] = start_key(&call.task_id).into();
        self.call(START, args).map(move |answer| {
            let raw = answer?;
            if !confirmed(&raw, &call.task_id) {
                return Err(reason("unverified").into());
            }
            acknowledged(raw, call.task_id, call.repo, call.engine, call.account)
        }).boxed()
    }

    pub(crate) fn managed_creation(&self, id: String) -> HarnessFuture<ManagedWorktreeCheck> {
        self.bash_journal(JournalCall {
            limit: 2, kind: Some("task.created".into()), task_id: Some(id.clone()), ..Default::default()
        }).map(move |r| {
            r.ok().and_then(|rows| creation(&id, &rows)).ok_or_else(|| reason("notManaged").into())
        }).boxed()
    }

    /// Une réponse perdue ne provoque aucun second départ. Même une admission
    /// au bon identifiant doit correspondre à une création en copie gérée.
    pub(crate) fn managed_admission(&self, id: String) -> HarnessFuture<ManagedAdmission> {
        let answer = self.call("harness_start_admission", json!({ "idempotencyKey":start_key(&id) }));
        let client = self.clone();
        async move {
            if let Ok(row) = answer.await {
                if row["admitted"] == false && row.get("taskId").is_none() {
                    return Ok(ManagedAdmission::Absent);
                }
                if row["admitted"] == true && row["taskId"].as_str() == Some(&id)
                    && row["state"] == "started" && row["turnStarted"] == true
                    && client.managed_creation(id).await.is_ok()
                {
                    return Ok(ManagedAdmission::Started);
                }
            }
            Ok(ManagedAdmission::Uncertain)
        }.boxed()
    }

    pub(crate) fn managed_report(&self, check: ManagedWorktreeCheck) -> HarnessFuture<ManagedReport> {
        self.call(CHECK, json!(check)).map(move |r| {
            read_report(r.map_err(|_| reason("unavailable").to_string())?, &check)
        }).boxed()
    }
}
