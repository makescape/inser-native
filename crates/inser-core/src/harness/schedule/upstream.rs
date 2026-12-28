//! L'hôte réel : le Kernel que tient le propriétaire du service (US61, `contracts/amont-orcharness.md#amont-5`).
//!
//! `harness_status.startAdmissionProtocol: 1` annonce qu'un `harness_start` accompagné d'une clé
//! n'est admis qu'une fois, et que `harness_start_admission` dit ensuite ce que la clé est devenue.
//! Le suivi exige aussi un reçu fidèle au premier message et un arrêt limité au tour observé.
//!
//! Une clé par créneau, dérivée de la réservation que le moteur écrit **avant** d'appeler
//! [`Host::admit`]. Un départ n'est jamais renvoyé, même après une erreur : seule la relecture de sa
//! clé dit s'il a eu lieu.
use super::{Admission, AdmissionRequest, AdmitError, Host, HostCapability, Lookup, RunMode, no_upstream_guarantee};
use crate::harness::service;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// La seule version de l'admission par clé qu'inser parle.
pub const START_ADMISSION_PROTOCOL: u64 = 1;

/// L'hôte annonce-t-il l'admission par clé, exactement dans la version connue ?
pub fn announces_start_admission(status: &Value) -> bool {
    status.get("startAdmissionProtocol").and_then(Value::as_u64) == Some(START_ADMISSION_PROTOCOL)
}

/// Un ancien reçu peut confondre un départ sans tour avec le prochain message manuel.
/// Le propriétaire exige les trois garanties avant la première réservation.
pub(crate) fn supports_scheduled_turns(status: &Value) -> bool {
    announces_start_admission(status)
        && status.get("stopTurnProtocol").and_then(Value::as_u64) == Some(1)
        && status.get("scheduledTurnProtocol").and_then(Value::as_u64) == Some(1)
}

/// Les appels au Kernel, faits par le seul propriétaire du service. `Err` : aucune réponse,
/// l'effet est inconnu. `Ok(Err)` : le Kernel a répondu par une erreur.
pub trait KernelCalls: Send + Sync {
    fn call(&self, method: &str, params: Value) -> Result<Result<Value, String>, String>;
}

/// L'hôte réel tel que le service US39 le décrit. Sans Kernel à appeler ([`Self::serving`]), il
/// décrit seulement la capacité : une fenêtre n'admet jamais rien elle-même.
#[derive(Clone)]
pub struct UpstreamHost {
    capability: HostCapability,
    kernel: Option<Arc<dyn KernelCalls>>,
    pub(super) scheduled_time_limit: bool,
}

impl UpstreamHost {
    /// D'après l'état du service (`service::inspect`) et la connexion de ce client. L'admission
    /// est indisponible tant que le Kernel ne l'a pas annoncée ([`Self::serving`]).
    pub fn from_service(profile: &Path, view: &service::ServiceView, connection: Option<&service::Connection>) -> Self {
        let mode = view.mode.clone().unwrap_or_default();
        let generation = match view.owner {
            service::Owner::Running { generation, .. } => Some(generation),
            _ => None,
        };
        let writer = connection.is_some_and(|c| c.writer && !c.interrupted && Some(c.generation) == generation);
        Self {
            capability: HostCapability {
                profile: std::path::absolute(profile).unwrap_or_else(|_| profile.to_path_buf()),
                mode,
                generation,
                writer,
                admission: Admission::Unavailable(no_upstream_guarantee()),
            },
            kernel: None,
            scheduled_time_limit: false,
        }
    }

    /// L'hôte du propriétaire : il tient le profil et appelle son Kernel. `status` est la réponse
    /// de `harness_status` de cette génération.
    pub fn serving(profile: &Path, generation: u64, status: &Value, kernel: Arc<dyn KernelCalls>) -> Self {
        let admission = if supports_scheduled_turns(status) { Admission::Guaranteed } else { Admission::Unavailable(no_upstream_guarantee()) };
        Self {
            capability: HostCapability {
                profile: std::path::absolute(profile).unwrap_or_else(|_| profile.to_path_buf()),
                mode: service::Mode::Persistent,
                generation: Some(generation),
                writer: true,
                admission,
            },
            kernel: Some(kernel),
            scheduled_time_limit: status.get("scheduledTimeLimitProtocol").and_then(Value::as_u64) == Some(1),
        }
    }

    /// Le Kernel, seulement s'il garantit l'admission.
    pub(super) fn kernel(&self) -> Option<&Arc<dyn KernelCalls>> {
        self.kernel.as_ref().filter(|_| self.capability.admission == Admission::Guaranteed)
    }
}

/// La clé envoyée au Kernel pour un créneau ou une étape de déclencheur.
pub(super) fn wire_key(key: &str) -> String {
    format!("inser-rule:{key}")
}

/// L'identifiant de tâche d'une clé : toujours le même, neuf pour chaque créneau. Sa forme est
/// celle des sessions de la fenêtre (`desk-<ms>-<hex>`), qui en lisent la date de création.
pub(super) fn task_id(key: &str, at_ms: i64) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
    let hex: String = digest.as_ref()[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("desk-{}-{hex}", at_ms.max(0))
}

/// Ce qu'une réponse de `harness_start_admission` prouve. `since_ms` : l'instant avant lequel la
/// clé n'a pas pu être envoyée. L'hôte oublie les clés anciennes : « non admise » ne vaut preuve
/// que pour une clé envoyée après `knownSinceMs`.
pub(super) fn read_admission(answer: &Value, since_ms: i64) -> Lookup {
    match answer.get("admitted").and_then(Value::as_bool) {
        Some(true) => {
            let Some(task) = answer.get("taskId").and_then(Value::as_str).filter(|t| !t.is_empty()) else { return Lookup::Unknown };
            let state = answer.get("state").and_then(Value::as_str);
            match (answer.get("turnStarted").and_then(Value::as_bool), state) {
                (Some(true), _) | (Some(false), Some("starting")) => Lookup::Admitted(task.to_owned()),
                // Admise, mais la consigne n'a jamais atteint le moteur et ne l'atteindra plus.
                (Some(false), Some("failed" | "interrupted" | "deleted")) => Lookup::Absent,
                _ => Lookup::Unknown,
            }
        }
        Some(false) if answer.get("knownSinceMs").and_then(Value::as_i64).is_some_and(|known| since_ms >= known) => Lookup::Absent,
        _ => Lookup::Unknown,
    }
}

/// Le mode Plan ne modifie rien et lit le dossier du projet. Le mode Auto du Kernel écrit sans
/// demander, en l'absence de l'utilisateur : il lui faut une copie du dépôt, jamais le dossier que
/// l'utilisateur a sous la main. Sans copie possible, le départ est refusé.
fn placement(kernel: &dyn KernelCalls, request: &AdmissionRequest) -> Result<&'static str, String> {
    if request.destination.mode == RunMode::Plan {
        return Ok("folder");
    }
    let kind = kernel.call("harness_folder_kind", json!({ "folder": request.destination.project }))??;
    copy_refusal(&kind, &request.destination.project).map_or(Ok("worktree"), Err)
}

/// Le champ facultatif de `harness_folder_kind` par lequel le Kernel dit qu'une copie séparée est
/// accordée si on la demande, même d'un dossier où une session a travaillé sur place. Un Kernel plus
/// ancien ne l'envoie pas : le départ y est refusé.
pub(super) const COPY_ON_REQUEST: &str = "worktreeOnRequest";
/// Pourquoi, dans un tel dossier, la copie demandée serait refusée (mêmes mots que `reason`).
pub(super) const COPY_REFUSED: &str = "worktreeRefused";

/// Pourquoi une règle Auto ne peut pas travailler dans une copie de `project`, d'après la réponse de
/// `harness_folder_kind` ; `None` : une copie est possible. Le départ et l'avertissement donné
/// pendant la rédaction lisent la même réponse par ici.
pub fn copy_refusal(kind: &Value, project: &str) -> Option<String> {
    use crate::i18n::tr;
    let reason = [COPY_REFUSED, "reason"].into_iter().find_map(|field| kind.get(field).and_then(Value::as_str));
    if reason == Some("missing") {
        return Some(crate::tr_format!("The project folder is missing: {project}", "Le dossier du projet a disparu : {project}"));
    }
    if kind.get("kind").and_then(Value::as_str) == Some("worktree") || kind.get(COPY_ON_REQUEST) == Some(&Value::Bool(true)) {
        return None;
    }
    let (cause, remedy) = match reason {
        Some("no-repository") => (
            tr("This project is not a Git repository.", "Ce projet n'est pas un dépôt Git.").to_owned(),
            tr("Create a repository with a first commit, or use Plan.", "Crée un dépôt avec un premier commit, ou choisis Plan."),
        ),
        Some("no-commit") => (
            tr("This project's Git repository has no commit yet.", "Le dépôt Git de ce projet n'a encore aucun commit.").to_owned(),
            tr("Make a first commit, or use Plan.", "Fais un premier commit, ou choisis Plan."),
        ),
        Some("in-place") => (
            tr(
                "A session has already worked directly in this project's folder, and this Kernel then no longer makes a separate copy of it.",
                "Une session a déjà travaillé directement dans le dossier de ce projet, et ce Kernel n'en fait alors plus de copie séparée.",
            )
            .to_owned(),
            tr("Use Plan for this project.", "Choisis Plan pour ce projet."),
        ),
        other => (
            crate::tr_format!(
                "The Kernel does not offer a separate copy of this project ({}).",
                "Le Kernel ne propose pas de copie séparée de ce projet ({}).",
                other.unwrap_or(tr("no reason given", "sans raison donnée"))
            ),
            tr("Use Plan for this project.", "Choisis Plan pour ce projet."),
        ),
    };
    let rule = tr("Auto edits files without asking, so it only runs in a separate copy.", "Auto modifie des fichiers sans demander : il ne part que dans une copie séparée.");
    Some(format!("{cause} {rule} {remedy}"))
}

impl Host for UpstreamHost {
    fn capability(&self) -> HostCapability {
        self.capability.clone()
    }

    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        let Some(kernel) = self.kernel().cloned() else { return Err(AdmitError::Refused(no_upstream_guarantee())) };
        // Une lecture sans réponse n'a rien lancé : le refus est certain.
        let placement = placement(kernel.as_ref(), request).map_err(AdmitError::Refused)?;
        let d = &request.destination;
        // Un moteur natif n'offre pas l'arrêt ciblé. Vérifier la génération qui va
        // admettre le départ, y compris si la règle vient d'un autre catalogue.
        let engines = kernel.call("harness_engines", Value::Null).and_then(|r| r).map_err(AdmitError::Refused)?;
        let mut choices = engines.as_array().into_iter().flatten().filter(|e| e["id"] == d.engine);
        if !choices.next().is_some_and(|e| e["isolation"] == "kernel") || choices.next().is_some() {
            return Err(AdmitError::Refused(crate::i18n::tr(
                "Choose a Kernel-isolated engine so the service can stop just the scheduled turn.",
                "Choisis un moteur isolé par Kernel pour que le service puisse arrêter le seul tour programmé.",
            ).into()));
        }
        let task = task_id(&request.key, request.at_ms);
        let mut params = json!({
            "taskId": task,
            "idempotencyKey": wire_key(&request.key),
            "consigne": d.prompt,
            "attachments": [],
            "repo": d.project,
            "engine": d.engine,
            "placement": placement,
            "permissionMode": match d.mode { RunMode::Plan => "plan", RunMode::Auto => "auto" },
        });
        if let Some(model) = &d.model {
            params["model"] = json!(model);
        }
        let reason = match kernel.call("harness_start", params) {
            Ok(Ok(view)) if view.get("taskId").and_then(Value::as_str) == Some(task.as_str()) => return Ok(task),
            Ok(Ok(_)) => crate::i18n::tr("Unreadable answer to the start.", "Réponse illisible au départ.").to_owned(),
            Ok(Err(reason)) => {
                // Le Kernel a répondu : la clé dit si l'erreur est venue avant ou après l'admission.
                return match self.lookup(&request.key, request.at_ms) {
                    Lookup::Admitted(task) => Ok(task),
                    Lookup::Absent => Err(AdmitError::Refused(reason)),
                    Lookup::Unknown => Err(AdmitError::Uncertain(reason)),
                };
            }
            Err(reason) => reason,
        };
        // Sans réponse, le départ peut encore être en route : une clé absente ne prouve rien ici.
        match self.lookup(&request.key, request.at_ms) {
            Lookup::Admitted(task) => Ok(task),
            Lookup::Absent | Lookup::Unknown => Err(AdmitError::Uncertain(reason)),
        }
    }

    fn lookup(&mut self, key: &str, since_ms: i64) -> Lookup {
        let Some(kernel) = self.kernel() else { return Lookup::Unknown };
        match kernel.call("harness_start_admission", json!({ "idempotencyKey": wire_key(key) })) {
            Ok(Ok(answer)) => read_admission(&answer, since_ms),
            _ => Lookup::Unknown,
        }
    }
}
