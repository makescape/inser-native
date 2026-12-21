//! US37 · Double synthétique, hors ligne et en mémoire, des opérations MCP par tâche, posé sur le
//! harness simulé par remplacement de méthodes (`MockHarness::set_override`). Rien n'est lancé,
//! aucun réseau, aucun compte : il n'existe que si un test ou une démonstration l'installe.
//!
//! `harness_methods` annonce en plus `harness_mcp_statuses`, `_connect` et `_disconnect` quand le
//! simulateur sert un inventaire (option `plan_decision`, `steering` ou `compaction`, ou
//! `INSER_MOCK_PLAN_DECISION=1` au lancement) ; sinon rien n'est annoncé. Chaque
//! tâche garde ses propres statuts ; connecter ou déconnecter ne touche que la tâche visée et
//! jamais le fichier des serveurs (`harness_mcp_servers` reste celui du simulateur).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use serde_json::{Value, json};

use crate::harness::mock::MockHarness;
use crate::harness::{McpServerStatus, McpStatus};

use super::presence::{CONNECT, DISCONNECT, STATUSES};

/// Un serveur synthétique.
pub fn server(id: &str, status: McpStatus) -> McpServerStatus {
    McpServerStatus { id: id.into(), name: id.into(), status }
}

/// Les cinq réponses de statut, une par serveur ; `docs` attend d'être connecté.
pub fn five_states() -> Vec<McpServerStatus> {
    vec![
        server("docs", McpStatus::Pending),
        server("live", McpStatus::Connected),
        server("off", McpStatus::Disabled),
        server("broken", McpStatus::Failed { error: "The server exited.".into() }),
        server("locked", McpStatus::NeedsAuth { error: "Authorization required.".into() }),
    ]
}

type Statuses = Arc<Mutex<BTreeMap<String, Vec<McpServerStatus>>>>;

/// Le double installé : ses statuts par tâche restent lisibles et réglables.
#[derive(Clone)]
pub struct PresenceFixture {
    statuses: Statuses,
}

fn task_of(params: &Value) -> String {
    params.get("taskId").and_then(Value::as_str).unwrap_or_default().to_string()
}

impl PresenceFixture {
    /// Pose le double sur `mock` avec les serveurs de chaque tâche.
    pub fn install(mock: &MockHarness, tasks: &[(&str, Vec<McpServerStatus>)]) -> Self {
        let statuses: Statuses = Arc::new(Mutex::new(tasks.iter().map(|(t, s)| (t.to_string(), s.clone())).collect()));
        mock.set_override(
            "harness_methods",
            Some(Arc::new(|params, mock: &MockHarness| {
                // Sans inventaire du simulateur (aucune option qui l'active), rien n'est inventé :
                // l'erreur passe telle quelle et les opérations par tâche restent non annoncées.
                mock.real_call("harness_methods", params)
                    .map(|r| {
                        let mut methods: Vec<Value> = r?.as_array().cloned().ok_or("harness_methods: invalid inventory")?;
                        methods.extend([STATUSES, CONNECT, DISCONNECT].map(|m| json!(m)));
                        Ok(Value::Array(methods))
                    })
                    .boxed()
            })),
        );
        let read = statuses.clone();
        mock.set_override(
            STATUSES,
            Some(Arc::new(move |params, _| {
                let reply = read.lock().map_err(|e| e.to_string()).and_then(|m| match m.get(&task_of(&params)) {
                    Some(servers) => serde_json::to_value(servers).map_err(|e| e.to_string()),
                    None => Err("unknown task".into()),
                });
                futures::future::ready(reply).boxed()
            })),
        );
        for (method, to) in [(CONNECT, McpStatus::Connected), (DISCONNECT, McpStatus::Disabled)] {
            let write = statuses.clone();
            mock.set_override(
                method,
                Some(Arc::new(move |params, _| {
                    let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                    let reply = write.lock().map_err(|e| e.to_string()).and_then(|mut m| {
                        let server = m.get_mut(&task_of(&params)).and_then(|s| s.iter_mut().find(|s| s.id == name)).ok_or("unknown server")?;
                        server.status = to.clone();
                        Ok(Value::Null)
                    });
                    futures::future::ready(reply).boxed()
                })),
            );
        }
        Self { statuses }
    }

    /// Le statut d'un serveur d'une tâche change côté hôte (le serveur cesse de répondre…).
    pub fn set(&self, task: &str, id: &str, status: McpStatus) {
        if let Ok(mut m) = self.statuses.lock()
            && let Some(server) = m.get_mut(task).and_then(|s| s.iter_mut().find(|s| s.id == id))
        {
            server.status = status;
        }
    }

    /// US38 : un serveur de plus pour `task` (le double d'autorisation y pose le sien).
    pub fn add(&self, task: &str, server: McpServerStatus) {
        if let Ok(mut m) = self.statuses.lock() {
            let list = m.entry(task.to_string()).or_default();
            list.retain(|s| s.id != server.id);
            list.push(server);
        }
    }

    /// Ce que l'hôte rendrait maintenant pour `task`.
    pub fn statuses(&self, task: &str) -> Vec<McpServerStatus> {
        self.statuses.lock().map(|m| m.get(task).cloned().unwrap_or_default()).unwrap_or_default()
    }
}
