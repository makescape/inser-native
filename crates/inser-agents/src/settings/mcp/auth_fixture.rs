//! US38 · Double synthétique, hors ligne et en mémoire, de l'autorisation interactive et des
//! prompts MCP, posé sur le harness simulé par remplacement de méthodes. Aucun réseau, aucun
//! navigateur, aucun compte : les liens sont sous `.invalid` (RFC 2606), jamais résolus.
//!
//! Il complète [`PresenceFixture`] : le serveur `fixture` (identifiant [`FIXTURE_ID`]) est ajouté
//! aux tâches choisies, « autorisation requise ». `harness_mcp_login` ouvre une tentative en
//! attente ; le test la termine ([`AuthFixture::complete`]) ou, pour une démonstration, elle se
//! termine d'elle-même après quelques relectures ([`AuthFixture::complete_after`]). Une fois
//! autorisé et connecté, le serveur offre le prompt `hello` (argument `topic` requis, `tone`
//! facultatif), qui rend `Read <topic> locally.`. Après `harness_mcp_logout`, la liste est vide.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use serde_json::{Value, json};

use crate::harness::mock::MockHarness;
use crate::harness::{McpServerStatus, McpStatus};

use super::auth::{LOGIN, LOGIN_CANCEL, LOGIN_STATUS, LOGOUT, PROMPT, PROMPTS};
use super::fixture::PresenceFixture;
use super::presence::{CONNECT, DISCONNECT, STATUSES};

/// Identifiant de gestion du serveur synthétique (`mcp:` + 40 hexadécimaux).
pub const FIXTURE_ID: &str = "mcp:0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c";
/// Son nom affiché, celui que `harness_mcp_prompt` attend.
pub const FIXTURE_NAME: &str = "fixture";

/// Le serveur synthétique, en attente d'autorisation.
pub fn auth_server() -> McpServerStatus {
    McpServerStatus { id: FIXTURE_ID.into(), name: FIXTURE_NAME.into(), status: McpStatus::NeedsAuth { error: "Authorization required.".into() } }
}

#[derive(Debug, Clone)]
enum LoginState {
    Waiting,
    Done,
    Failed(String),
}

#[derive(Debug, Clone)]
struct Login {
    task: String,
    shown: String,
    state: LoginState,
    polls: u32,
}

#[derive(Default)]
struct State {
    next: u64,
    logins: BTreeMap<u64, Login>,
    answer_as: Option<String>,
    complete_after: Option<u32>,
    authorized: BTreeSet<String>,
}

/// Le double installé.
#[derive(Clone)]
pub struct AuthFixture {
    state: Arc<Mutex<State>>,
    presence: PresenceFixture,
}

fn str_of<'a>(params: &'a Value, key: &str) -> &'a str {
    params.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn wire(login: u64, l: &Login) -> Value {
    let state = match &l.state {
        LoginState::Waiting => json!({"status": "waiting"}),
        LoginState::Done => json!({"status": "done"}),
        LoginState::Failed(e) => json!({"status": "failed", "error": e}),
    };
    json!({
        "login": login,
        "server": l.shown,
        "url": format!("https://auth.fixture.invalid/authorize?state=fixture-{login}"),
        "redirectUri": "http://callback.fixture.invalid/oauth",
        "registration": "registered",
        "state": state,
    })
}

fn hello() -> Value {
    json!([{
        "server": FIXTURE_NAME,
        "name": "hello",
        "command": "fixture:hello",
        "description": "Offline test",
        "arguments": [
            {"name": "topic", "required": true, "description": null},
            {"name": "tone", "required": false, "description": null},
        ],
    }])
}

type Reply = futures::future::BoxFuture<'static, Result<Value, String>>;
/// Une méthode simulée du double.
type Handler = fn(&AuthFixture, &Value) -> Result<Value, String>;

impl AuthFixture {
    /// Pose le double sur `mock`, au-dessus de `presence`, pour les tâches `tasks`.
    pub fn install(mock: &MockHarness, presence: &PresenceFixture, tasks: &[&str]) -> Self {
        for task in tasks {
            presence.add(task, auth_server());
        }
        let this = Self { state: Arc::default(), presence: presence.clone() };
        mock.set_override(
            "harness_methods",
            Some(Arc::new(|params, mock: &MockHarness| {
                mock.real_call("harness_methods", params)
                    .map(|r| {
                        let mut methods: Vec<Value> = r?.as_array().cloned().ok_or("harness_methods: invalid inventory")?;
                        methods.extend([STATUSES, CONNECT, DISCONNECT, LOGIN, LOGIN_STATUS, LOGIN_CANCEL, LOGOUT, PROMPTS, PROMPT].map(|m| json!(m)));
                        Ok(Value::Array(methods))
                    })
                    .boxed()
            })),
        );
        let handlers: [(&str, Handler); 6] = [
            (LOGIN, Self::on_login),
            (LOGIN_STATUS, Self::on_status),
            (LOGIN_CANCEL, Self::on_cancel),
            (LOGOUT, Self::on_logout),
            (PROMPTS, Self::on_prompts),
            (PROMPT, Self::on_prompt),
        ];
        for (method, handler) in handlers {
            let me = this.clone();
            mock.set_override(method, Some(Arc::new(move |params, _| -> Reply { futures::future::ready(handler(&me, &params)).boxed() })));
        }
        this
    }

    /// Démonstration : une tentative se termine d'elle-même à la `n`-ième relecture, comme si
    /// l'utilisateur avait fini dans son navigateur. Aucun navigateur n'est ouvert.
    pub fn complete_after(self, polls: u32) -> Self {
        if let Ok(mut s) = self.state.lock() {
            s.complete_after = Some(polls.max(1));
        }
        self
    }

    /// La prochaine tentative est rendue au nom d'un autre serveur.
    pub fn answer_as(&self, shown: &str) {
        if let Ok(mut s) = self.state.lock() {
            s.answer_as = Some(shown.into());
        }
    }

    /// L'utilisateur termine la tentative `login` : autorisé, le serveur se connecte à sa tâche.
    pub fn complete(&self, login: u64) {
        let task = self.state.lock().ok().and_then(|mut s| {
            let l = s.logins.get_mut(&login)?;
            if !matches!(l.state, LoginState::Waiting) {
                return None;
            }
            l.state = LoginState::Done;
            let task = l.task.clone();
            s.authorized.insert(task.clone());
            Some(task)
        });
        if let Some(task) = task {
            self.presence.set(&task, FIXTURE_ID, McpStatus::Connected);
        }
    }

    /// La tentative `login` échoue côté hôte avec `error` (brut, jamais montré par inser).
    pub fn fail(&self, login: u64, error: &str) {
        if let Ok(mut s) = self.state.lock()
            && let Some(l) = s.logins.get_mut(&login)
        {
            l.state = LoginState::Failed(error.into());
        }
    }

    /// Les tentatives ouvertes jusqu'ici, dans l'ordre.
    pub fn logins(&self) -> Vec<u64> {
        self.state.lock().map(|s| s.logins.keys().copied().collect()).unwrap_or_default()
    }

    fn connected(&self, task: &str) -> bool {
        self.presence.statuses(task).iter().any(|s| s.id == FIXTURE_ID && s.status == McpStatus::Connected)
    }

    fn on_login(&self, params: &Value) -> Result<Value, String> {
        let (name, task) = (str_of(params, "name"), str_of(params, "taskId"));
        if task.is_empty() || params.get("source").is_some() {
            return Err("fixture: a task is required".into());
        }
        let server = self.presence.statuses(task).into_iter().find(|s| s.id == name || s.name == name).ok_or("unknown server")?;
        let mut s = self.state.lock().map_err(|e| e.to_string())?;
        s.next += 1;
        let login = s.next;
        let shown = s.answer_as.take().unwrap_or(server.name);
        let l = Login { task: task.into(), shown, state: LoginState::Waiting, polls: 0 };
        let reply = wire(login, &l);
        s.logins.insert(login, l);
        Ok(reply)
    }

    fn on_status(&self, params: &Value) -> Result<Value, String> {
        let login = params.get("login").and_then(Value::as_u64).ok_or("login required")?;
        let finish = {
            let mut s = self.state.lock().map_err(|e| e.to_string())?;
            let after = s.complete_after;
            let l = s.logins.get_mut(&login).ok_or("unknown login")?;
            l.polls += 1;
            matches!(l.state, LoginState::Waiting) && after.is_some_and(|n| l.polls >= n)
        };
        if finish {
            self.complete(login);
        }
        let s = self.state.lock().map_err(|e| e.to_string())?;
        Ok(wire(login, s.logins.get(&login).ok_or("unknown login")?))
    }

    fn on_cancel(&self, params: &Value) -> Result<Value, String> {
        let login = params.get("login").and_then(Value::as_u64).ok_or("login required")?;
        let mut s = self.state.lock().map_err(|e| e.to_string())?;
        let l = s.logins.get_mut(&login).ok_or("unknown login")?;
        if matches!(l.state, LoginState::Waiting) {
            l.state = LoginState::Failed("cancelled".into());
        }
        Ok(wire(login, l))
    }

    fn on_logout(&self, params: &Value) -> Result<Value, String> {
        let (name, task) = (str_of(params, "name"), str_of(params, "taskId"));
        if name != FIXTURE_ID && name != FIXTURE_NAME {
            return Ok(json!({"removed": false}));
        }
        let removed = self.state.lock().map_err(|e| e.to_string())?.authorized.remove(task);
        if removed {
            self.presence.set(task, FIXTURE_ID, auth_server().status);
        }
        Ok(json!({"removed": removed}))
    }

    fn on_prompts(&self, params: &Value) -> Result<Value, String> {
        Ok(if self.connected(str_of(params, "taskId")) { hello() } else { json!([]) })
    }

    fn on_prompt(&self, params: &Value) -> Result<Value, String> {
        let task = str_of(params, "taskId");
        if str_of(params, "server") != FIXTURE_NAME || !self.connected(task) {
            return Err("server not connected".into());
        }
        if str_of(params, "name") != "hello" {
            return Err("unknown prompt".into());
        }
        let args = params.get("arguments").cloned().unwrap_or(Value::Null);
        let topic = args.get("topic").and_then(Value::as_str).ok_or("missing required argument: topic")?;
        let text = match args.get("tone").and_then(Value::as_str) {
            Some(tone) => format!("Read {topic} locally. Tone: {tone}."),
            None => format!("Read {topic} locally."),
        };
        Ok(json!({"text": text}))
    }
}
