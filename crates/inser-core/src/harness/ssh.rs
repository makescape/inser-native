//! Un canal vers le serveur Orcharness d'un compte Linux déjà connu d'OpenSSH.
//! Il ne possède que son processus SSH. Ni client du service local, ni serveur de l'éditeur.

use super::{HarnessKind, package::ORCHARNESS_RPC};
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

mod channel;
pub(crate) mod program;
#[cfg(test)]
mod tests;

pub use channel::Failure;
use channel::Wire;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub destination: String,
    pub package: String,
    pub manifest_sha256: String,
    pub project: String,
    pub kind: HarnessKind,
    pub engine: String,
}

pub fn digest(text: &str) -> String {
    use ring::digest::{SHA256, digest};
    data_encoding::HEXLOWER.encode(digest(&SHA256, text.as_bytes()).as_ref())
}

fn name(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && !s.starts_with('-') && s.len() <= 255
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

fn path(s: &str) -> bool {
    s.len() <= 4096 && !s.chars().any(char::is_control)
        && s.strip_prefix('/').is_some_and(|p| p.split('/').all(|c| !matches!(c, "" | "." | "..")))
}

/// Un alias de la configuration OpenSSH, ou `compte@hôte`. Rien qu'OpenSSH lirait comme une option.
pub(crate) fn check_destination(destination: &str) -> Result<(), String> {
    let valid = match destination.split_once('@') {
        Some((user, host)) => name(user) && name(host),
        None => name(destination),
    };
    if valid {
        return Ok(());
    }
    Err(tr("Use an SSH alias or user@host.", "Utilise un alias SSH ou compte@hôte.").into())
}

impl Target {
    pub fn validate(&self) -> Result<(), String> {
        check_destination(&self.destination)?;
        if !path(&self.package) || !path(&self.project) {
            return Err(tr(
                "Enter absolute Linux paths without . or .. segments.",
                "Saisis les chemins absolus sur Linux, sans composant « . » ni « .. ».",
            ).into());
        }
        if self.manifest_sha256.len() != 64 || !self.manifest_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(tr(
                "Check the expected SHA-256 of harness.json.",
                "Vérifie l’empreinte SHA-256 attendue de harness.json.",
            ).into());
        }
        if !matches!(self.engine.as_str(), "codex" | "claude" | "opencode") {
            return Err(tr("Choose Codex, Claude Code or OpenCode.", "Choisis Codex, Claude Code ou OpenCode.").into());
        }
        Ok(())
    }

    /// Une mise à jour des binaires ne doit pas faire oublier un envoi incertain.
    pub fn slot(&self) -> String {
        digest(&json!([self.destination, self.kind, self.project, self.engine]).to_string())
    }

    fn provider(&self) -> &str {
        if self.engine == "codex" { "chatgpt" } else { &self.engine }
    }
}

/// Sans nom de machine ni chemin local ou distant dans le reçu de reprise.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seal {
    machine: String,
    profile: Option<[u64; 2]>,
}

impl Seal {
    pub fn complete(&self) -> bool {
        self.profile.is_some()
    }

    fn accepts(&self, next: &Self) -> bool {
        self.machine == next.machine && (self.profile.is_none() || self.profile == next.profile)
    }
}

#[derive(Deserialize)]
struct Report {
    user: String,
    name: String,
    identity: ((String, String), u64, [u64; 2], [u64; 2]),
    profile: Option<[u64; 2]>,
    data: String,
    project: String,
    version: String,
    build: String,
}

fn changed() -> String {
    tr(
        "The SSH machine, account, profile or project changed. Check the original destination.",
        "La machine SSH, le compte, le profil ou le projet a changé. Vérifie la destination d’origine.",
    ).into()
}

fn incompatible() -> String {
    tr(
        "The running server or RPC protocol differs from the verified package. No message sent.",
        "Le serveur actif ou le protocole RPC diffère du paquet vérifié. Aucun message envoyé.",
    ).into()
}

impl Report {
    fn verify(&self, target: &Target, expected: Option<&Seal>) -> Result<Seal, String> {
        let (peer, uid, home, project) = &self.identity;
        if !name(&self.user) || !name(&self.name) || *uid == 0 || !path(&self.data)
            || peer.0.is_empty() || peer.1.parse::<u16>().ok().is_none_or(|port| port == 0)
            || target.destination.split_once('@').is_some_and(|(user, _)| user != self.user)
            || self.project != target.project || self.build.is_empty()
        {
            return Err(changed());
        }
        let machine = digest(&json!([
            target.slot(), self.user, self.name, uid, peer, home, project, self.data,
        ]).to_string());
        let next = Seal { machine, profile: self.profile };
        if expected.is_some_and(|s| !s.accepts(&next)) {
            return Err(changed());
        }
        Ok(next)
    }

    fn check_status(&self, kind: HarnessKind, status: &Value, version: &Value) -> Result<(), String> {
        let kernel = kind == HarnessKind::Kernel;
        let correct_build = if kernel {
            version == &self.build && self.version == format!("orcharness-kernel-server {}", self.build)
        } else {
            version == &self.version && status["version"] == self.version && status["buildId"] == self.build
                && self.version.starts_with("orcharness-bash ")
        };
        if !correct_build || status["rpcProtocol"] != ORCHARNESS_RPC
            || status["startAdmissionProtocol"] != 1 || status["idempotencyProtocol"] != 1
        {
            return Err(incompatible());
        }
        if status["dataDir"] != self.data {
            return Err(changed());
        }
        if status["available"] != true || status.get("sandboxReason") != Some(&Value::Null)
            || status["sandbox"] != if kernel { "landlock" } else { "bwrap" }
            || (kernel && status["engineSandbox"] != true)
        {
            return Err(if kernel {
                tr(
                    "Kernel needs full Landlock isolation, user namespaces and engine sandboxing on Linux.",
                    "Kernel requiert Landlock complet, les espaces de noms utilisateur et le confinement du moteur sur Linux.",
                )
            } else {
                tr(
                    "Bash needs working Bubblewrap and user namespaces on Linux.",
                    "Bash requiert Bubblewrap et les espaces de noms utilisateur opérationnels sur Linux.",
                )
            }.into());
        }
        if kernel && status["python"].as_str().is_none_or(|s| s.is_empty()) {
            return Err(tr("Kernel could not find Python 3.", "Kernel n’a pas trouvé Python 3.").into());
        }
        Ok(())
    }
}

/// Identité physique vue au clic. L'ordre est refusé si l'hôte ne sait
/// pas la vérifier au même instant que l'interruption.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopTurn {
    pub task_id: String,
    pub expected_created: i64,
    pub expected_created_ms: i64,
    pub expected_turn: u32,
    pub expected_started_seq: i64,
}

/// Demande distincte. Un ancien serveur ne doit jamais rouvrir le fil en
/// ignorant la naissance ou la séquence de tête fournies par le client.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeAfterTurn {
    pub task_id: String,
    pub expected_created: i64,
    pub expected_created_ms: i64,
    pub expected_turn: u32,
    pub expected_started_seq: i64,
    pub expected_last_seq: i64,
    pub repo: String,
    pub engine: String,
    pub idempotency_key: String,
    pub consigne: String,
    pub attended: bool,
    pub permission_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_conversation_revision: Option<u32>,
}

fn turn_observed(turn: &StopTurn) -> bool {
    super::is_task_id(&turn.task_id) && turn.expected_created > 0
        && turn.expected_created_ms > 0 && turn.expected_turn > 0
        && turn.expected_started_seq > turn.expected_created
}

fn supports_resume_after_turn(status: &Value) -> bool {
    status["resumeAfterTurnProtocol"].as_u64() == Some(1)
}

fn supports_stop_turn(status: &Value) -> bool {
    status["stopTurnProtocol"].as_u64() == Some(1)
}

fn stop_request(supported: bool, turn: &StopTurn) -> Result<(&'static str, Value), Failure> {
    if !supported || !turn_observed(turn) {
        return Err(Failure::Refused);
    }
    Ok(("harness_stop_turn", json!(turn)))
}

/// Surface de session seulement. Pas d'appel RPC arbitraire, de clé ni de fichier du poste.
pub struct Connection {
    wire: Wire,
    target: Target,
    seal: Seal,
    machine: String,
    build: String,
    account: Option<String>,
    stop_turn: bool,
    resume_after_turn: bool,
    host_identity_masked: Option<bool>,
}

impl Connection {
    pub async fn connect(target: &Target, expected: Option<&Seal>) -> Result<Self, String> {
        target.validate()?;
        let (mut wire, report) = Wire::begin(target).await?;
        let seal = report.verify(target, expected)?;
        wire.attach().await?;
        let status = wire.call("harness_status", Value::Null).await.map_err(Failure::explain)?;
        let version = wire.call("server_version", Value::Null).await.map_err(Failure::explain)?;
        report.check_status(target.kind, &status, &version)?;
        let provider = target.provider();
        let account = match wire.call("harness_account", json!({"provider":provider})).await {
            Ok(view) if view["provider"] == provider && view["connected"] == true => {
                // Ne conserver aucun détail du compte. Certaines versions de Bash ne
                // donnent que le fournisseur et le résultat de connexion du CLI.
                Some(digest(&json!([
                    provider, view["account"], view["email"], view["organization"],
                    view["connections"], view["configured"]["providers"],
                ]).to_string()))
            }
            Err(error @ Failure::Lost) => return Err(error.explain()),
            _ => None,
        };
        Ok(Self {
            wire, target: target.clone(), seal,
            machine: format!("{}@{}", report.user, report.name), build: report.build, account,
            stop_turn: supports_stop_turn(&status),
            resume_after_turn: supports_resume_after_turn(&status),
            host_identity_masked: status["hostIdentityMasked"].as_bool(),
        })
    }

    pub fn seal(&self) -> &Seal { &self.seal }
    pub fn machine(&self) -> &str { &self.machine }
    pub fn build(&self) -> &str { &self.build }
    pub fn account(&self) -> Option<&str> { self.account.as_deref() }
    pub fn can_stop_turn(&self) -> bool { self.stop_turn }
    pub fn can_resume_after_turn(&self) -> bool { self.resume_after_turn }
    pub fn host_identity_masked(&self) -> Option<bool> { self.host_identity_masked }

    pub async fn subscribe(&mut self) -> Result<Value, String> {
        self.wire.call("subscribe", json!({"includeArchived":true})).await.map_err(Failure::explain)
    }

    pub async fn admission(&mut self, key: &str) -> Result<Value, String> {
        self.wire.call("harness_start_admission", json!({"idempotencyKey":key})).await.map_err(Failure::explain)
    }

    pub async fn transcript(&mut self, id: &str) -> Result<Value, String> {
        self.wire.call("harness_transcript", json!({"taskId":id})).await.map_err(Failure::explain)
    }

    pub async fn journal(&mut self, id: &str, kind: &str, limit: u32) -> Result<Value, String> {
        self.wire.call("harness_journal", json!({"taskId":id,"kind":kind,"limit":limit}))
            .await.map_err(Failure::explain)
    }

    /// Les serveurs Bash antérieurs au protocole de reprise ne garantissent
    /// qu'un événement de départ. Le transcript peut porter un avis d'arrêt.
    pub async fn latest_turn(&mut self, id: &str) -> Result<Value, String> {
        if self.target.kind == HarnessKind::Bash && !self.can_resume_after_turn() {
            return self.journal(id, "turn.started", 1).await;
        }
        self.wire.call("harness_journal", json!({
            "taskId":id, "kinds":["turn.started","turn.finished","turn.failed","turn.interrupted"], "limit":2,
        })).await.map_err(Failure::explain)
    }

    /// La réparation d’un journal incomplet peut également produire un avis
    /// d’arrêt. Seule l’interruption d’une consigne acceptée peut être reprise.
    pub async fn kernel_interruption(&mut self, id: &str) -> Result<Value, String> {
        self.wire.call("harness_journal", json!({
            "taskId":id, "limit":6, "kinds":[
                "session.start_admitted", "session.start_no_turn", "turn.started",
                "turn.prompt_accepted", "turn.admission_dispatched", "turn.admission_failed",
                "turn.queued_by_user", "turn.finished", "turn.failed", "turn.interrupted",
            ],
        })).await.map_err(Failure::explain)
    }

    pub async fn admissions(&mut self, id: &str) -> Result<Value, String> {
        let kinds: &[&str] = match self.target.kind {
            HarnessKind::Kernel => &["turn.queued_by_user", "turn.admission_dispatched", "turn.admission_failed"],
            HarnessKind::Bash => &["turn.started"],
        };
        self.wire.call("harness_journal", json!({"taskId":id,"kinds":kinds,"limit":48}))
            .await.map_err(Failure::explain)
    }

    pub async fn permissions(&mut self, id: &str) -> Result<Value, String> {
        self.wire.call("harness_journal", json!({
            "taskId":id, "kinds":["task.created", "task.mode_changed"], "limit":1,
        })).await.map_err(Failure::explain)
    }

    /// L'accusé vaut pour la demande. Seul l'historique atteste une interruption.
    pub async fn stop_turn(&mut self, turn: &StopTurn) -> Result<bool, Failure> {
        let allowed = self.can_stop_turn() && self.seal.complete() && self.account.is_some();
        let (method, params) = stop_request(allowed, turn)?;
        self.wire.call(method, params).await?.as_bool().ok_or(Failure::Lost)
    }

    pub async fn session_list(&mut self) -> Result<Value, String> {
        if self.target.kind != HarnessKind::Kernel || !self.can_resume_after_turn() {
            return Err(Failure::Refused.explain());
        }
        self.wire.call("harness_sessions", json!({"includeArchived":true})).await.map_err(Failure::explain)
    }

    pub async fn journal_head(&mut self, task: &str) -> Result<Value, String> {
        self.wire.call("harness_journal", json!({"taskId":task,"limit":1})).await.map_err(Failure::explain)
    }

    pub async fn resume_after_turn(
        &mut self, turn: &StopTurn, last: i64, key: String, text: String, revision: Option<u32>,
    ) -> Result<Value, Failure> {
        if !self.can_resume_after_turn() || !self.seal.complete() || self.account.is_none()
            || !turn_observed(turn) || last <= turn.expected_started_seq
            || self.target.kind == HarnessKind::Kernel && revision.is_some()
            || key.trim().is_empty() || key.len() > 256 || key.contains('\0')
            || text.trim().is_empty() || text.len() > 65_536 || text.contains('\0')
        {
            return Err(Failure::Refused);
        }
        let call = ResumeAfterTurn {
            task_id: turn.task_id.clone(), expected_created: turn.expected_created,
            expected_created_ms: turn.expected_created_ms, expected_turn: turn.expected_turn,
            expected_started_seq: turn.expected_started_seq, expected_last_seq: last,
            repo: self.target.project.clone(), engine: self.target.engine.clone(),
            idempotency_key: key, consigne: text, attended: true, permission_mode: "auto".into(),
            expected_conversation_revision: revision,
        };
        self.wire.call("harness_resume_after_turn", json!(call)).await
    }

    pub async fn submit(
        &mut self, id: &str, key: &str, text: &str, first: bool, revision: Option<u32>,
    ) -> Result<Value, Failure> {
        if !self.seal.complete() || self.account.is_none() || !super::is_task_id(id) {
            return Err(Failure::Refused);
        }
        let mut params = json!({
            "taskId": id, "consigne": text, "attachments": [], "attended": true,
            "engine": self.target.engine, "permissionMode": "auto", "idempotencyKey": key,
        });
        let method = if first {
            params["placement"] = "folder".into();
            params["repo"] = self.target.project.clone().into();
            "harness_start"
        } else {
            if let Some(revision) = revision {
                params["expectedConversationRevision"] = revision.into();
            }
            "harness_send"
        };
        self.wire.call(method, params).await
    }
}
