//! DEV-INS-307 · Les outils qu'inser tient lui-même et prête à l'agent (son navigateur).
//!
//! Le Kernel les voit comme un serveur MCP de plus (`harness_mcp_serve`), pour ses fils et, par sa
//! passerelle, pour ceux de Bash. Chaque demande arrive en événement `mcpRequest` ; inser y répond
//! une fois (`harness_mcp_reply`). Rien n'est offert avec le service en arrière-plan : son
//! propriétaire n'est pas la fenêtre qui montre la page.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use serde_json::{json, Value};

use super::daemon::Daemon;
use super::lock;
use crate::i18n::tr;

/// Demandes tenues à la fois ; au-delà, la suivante est refusée sans être faite.
const MAX_RUNNING: usize = 16;

/// Ce que la fenêtre prête à l'agent.
pub trait ClientTools: Send + Sync + 'static {
    /// Les noms des serveurs offerts en ce moment ; vide : aucun.
    fn servers(&self) -> Vec<String>;

    /// Répond à `tools` ou `call` (`{op, session, server, tool, arguments}`). Appelée hors du fil
    /// de l'interface, elle peut attendre ; `cancelled` dit que plus personne n'attend.
    fn handle(&self, request: Value, cancelled: Arc<AtomicBool>) -> Result<Value, String>;
}

#[derive(Default)]
pub(super) struct Lender {
    tools: Mutex<Option<Arc<dyn ClientTools>>>,
    /// Le Kernel de ce lancement, s'il annonce `clientServersProtocol`.
    kernel: Mutex<Weak<Daemon>>,
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl Lender {
    pub(super) fn lend(&self, tools: Arc<dyn ClientTools>) {
        *lock(&self.tools) = Some(tools);
        self.offer();
    }

    /// Le Kernel de ce lancement. Un ancien Kernel n'annonce rien : rien ne lui est offert.
    pub(super) fn started(&self, kernel: &Arc<Daemon>, status: Option<&Value>) {
        let speaks = status.and_then(|s| s.get("clientServersProtocol")).and_then(Value::as_u64).unwrap_or(0) >= 1;
        *lock(&self.kernel) = if speaks { Arc::downgrade(kernel) } else { Weak::new() };
        if lock(&self.tools).is_some() {
            self.offer();
        }
    }

    /// Le Kernel en service prend ces outils.
    pub(super) fn heard(&self) -> bool {
        lock(&self.kernel).upgrade().is_some_and(|kernel| kernel.is_alive())
    }

    /// Dit au Kernel ce qui est offert maintenant ; une liste vide retire tout.
    pub(super) fn offer(&self) {
        let Some(kernel) = lock(&self.kernel).upgrade() else { return };
        let servers = lock(&self.tools).as_ref().map(|t| t.servers()).unwrap_or_default();
        if servers.is_empty() {
            self.cancel_all();
        }
        let _ = kernel.call("harness_mcp_serve", json!({ "servers": servers }));
    }

    fn cancel_all(&self) {
        for cancelled in lock(&self.running).values() {
            cancelled.store(true, Ordering::SeqCst);
        }
    }

    /// Une demande du Kernel. Rendue aussitôt : la réponse part d'un autre fil.
    pub(super) fn answer(self: &Arc<Self>, kernel: &Arc<Daemon>, event: Value) {
        let request = event.get("request").cloned().unwrap_or_default();
        let call = request["call"].as_str().unwrap_or_default().to_owned();
        if request["op"] == "cancel" {
            if let Some(cancelled) = lock(&self.running).get(&call) {
                cancelled.store(true, Ordering::SeqCst);
            }
            return;
        }
        let (lender, kernel) = (self.clone(), kernel.clone());
        std::thread::spawn(move || {
            let result = lender.handle(&call, request);
            let mut reply = json!({ "id": event["id"] });
            match result {
                Ok(value) => reply["result"] = value,
                Err(error) => reply["error"] = json!(error),
            }
            let _ = kernel.call("harness_mcp_reply", reply);
        });
    }

    fn handle(&self, call: &str, request: Value) -> Result<Value, String> {
        let tools = lock(&self.tools).clone().filter(|t| !t.servers().is_empty());
        let tools = tools.ok_or(tr("This tool was turned off in Inser.", "Cet outil a été éteint dans Inser."))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut running = lock(&self.running);
            if running.len() >= MAX_RUNNING {
                return Err(tr("Too many requests at once.", "Trop de demandes à la fois.").into());
            }
            running.insert(call.to_owned(), cancelled.clone());
        }
        let result = tools.handle(request, cancelled);
        lock(&self.running).remove(call);
        result
    }
}
