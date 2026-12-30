//! US38 · Autorisation interactive d'un serveur MCP et ses prompts (Kernel 0.6.1).
//!
//! `harness_mcp_login` et `harness_mcp_logout` prennent `{name, taskId}` ou `{name, source}`,
//! jamais les deux ; `name` est le nom déclaré ou l'identifiant `mcp:` + 40 hexadécimaux.
//! `harness_mcp_login_status` et `_cancel` prennent `{login}` et rendent la même tentative ; une
//! annulation se lit `failed`. `harness_mcp_prompts` (`{taskId}`) liste les prompts des serveurs
//! connectés de la tâche ; `harness_mcp_prompt` (`{taskId, server, name, arguments}`) rend un
//! texte externe, jamais une commande.
//!
//! Ce qui ne sort jamais d'ici : l'URL de retour (`redirectUri`, ignorée à la lecture), une erreur
//! distante brute (classée en annulée, expirée ou refusée), et le lien d'autorisation hors de
//! [`AuthLink`], dont le `Debug` le masque. Une réponse de forme inattendue devient
//! [`MCP_PROTOCOL_ERROR`], sans recopier la valeur reçue.

use std::collections::BTreeMap;

use futures::FutureExt;
use inser_core::i18n::tr;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::mcp::{MCP_NAME_MAX, mcp_name_valid, safe_reason};
use super::{HarnessClient, HarnessFuture, encode, is_task_id};

/// Limite du contrat pour un nom, une clé ou une valeur d'argument d'un prompt : 64 Kio.
pub const MCP_PROMPT_FIELD_MAX: usize = 64 * 1024;
/// Texte rendu au-delà duquel rien n'est montré ni inséré (jamais coupé).
pub const MCP_PROMPT_TEXT_MAX: usize = 256 * 1024;
/// Longueur maximale d'un lien d'autorisation accepté.
const LINK_MAX: usize = 8 * 1024;

/// Réponse de forme inattendue : dite telle quelle, sans la valeur reçue.
pub const MCP_PROTOCOL_ERROR: &str = "mcp-protocol-error";

/// Un serveur visé par l'API d'autorisation : nom déclaré, ou `mcp:` suivi de 40 hexadécimaux.
pub fn mcp_server_ref_valid(name: &str) -> bool {
    let name = name.trim();
    match name.strip_prefix("mcp:") {
        Some(hex) => hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        None => mcp_name_valid(name),
    }
}

/// Un nom, une clé ou une valeur d'argument acceptable pour `harness_mcp_prompt`.
pub fn mcp_prompt_field_valid(text: &str) -> bool {
    text.len() <= MCP_PROMPT_FIELD_MAX && !text.contains('\0')
}

/// Où s'applique l'autorisation : une tâche ouverte, une source déclarée, ou le nom seul, qui suffit
/// pour le serveur d'une extension. Jamais une tâche et une source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAuthScope {
    Task(String),
    Source(String),
    Named,
}

impl McpAuthScope {
    fn valid(&self) -> bool {
        match self {
            Self::Task(t) => is_task_id(t),
            Self::Named => true,
            Self::Source(s) => !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthCall<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
}

impl<'a> AuthCall<'a> {
    fn new(name: &'a str, scope: &'a McpAuthScope) -> Self {
        match scope {
            McpAuthScope::Task(t) => Self { name, task_id: Some(t), source: None },
            McpAuthScope::Source(s) => Self { name, task_id: None, source: Some(s) },
            McpAuthScope::Named => Self { name, task_id: None, source: None },
        }
    }
}

#[derive(Serialize)]
struct LoginRef {
    login: u64,
}

/// Pourquoi une tentative s'est terminée sans autorisation. L'erreur distante n'est jamais
/// gardée : seule sa sorte l'est.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpLoginFailure {
    Cancelled,
    Expired,
    Refused,
}

impl McpLoginFailure {
    fn classify(error: Option<&str>) -> Self {
        let e = error.unwrap_or_default().to_lowercase();
        if e.contains("cancel") || e.contains("annul") {
            Self::Cancelled
        } else if e.contains("expire") || e.contains("timeout") || e.contains("timed out") || e.contains("délai") {
            Self::Expired
        } else {
            Self::Refused
        }
    }
}

/// L'état d'une tentative tel que l'hôte le rend. Un état inconnu n'est jamais « terminé ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpLoginState {
    Waiting,
    Done,
    Failed(McpLoginFailure),
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum StateWire {
    Waiting,
    Done,
    Failed {
        #[serde(default)]
        error: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginWire {
    login: u64,
    server: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    registration: String,
    state: StateWire,
    // `redirectUri` n'est pas lu : il ne doit ni s'afficher ni entrer dans un journal.
}

/// Le lien d'autorisation temporaire : en mémoire, ouvert seulement sur un geste volontaire.
/// Son `Debug` ne montre que l'hôte.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthLink {
    url: String,
    host: String,
}

impl std::fmt::Debug for AuthLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthLink").field("host", &self.host).field("url", &"***").finish()
    }
}

impl AuthLink {
    /// Un lien `https://` ou `http://` sans identifiants, espace ni caractère de contrôle.
    pub fn read(url: &str) -> Option<Self> {
        let url = url.trim();
        if url.is_empty() || url.len() > LINK_MAX || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let lower = url.to_ascii_lowercase();
        let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let host = authority.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(authority, |(h, _)| h);
        if host.is_empty() {
            return None;
        }
        Some(Self { url: url.to_string(), host: host.to_string() })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// Domaine réservé (`.invalid`, RFC 2606) : un lien de test, jamais ouvert.
    pub fn reserved_for_tests(&self) -> bool {
        self.host == "invalid" || self.host.ends_with(".invalid")
    }

    /// La cible, pour le seul geste volontaire « Ouvrir dans le navigateur ».
    pub fn target(&self) -> &str {
        &self.url
    }
}

/// Une tentative de connexion (`harness_mcp_login` et suivantes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpLogin {
    pub login: u64,
    /// Le nom affiché du serveur qui a répondu.
    pub server: String,
    /// `registered`, `dynamic`… ; vide si hors forme.
    pub registration: String,
    pub state: McpLoginState,
    /// `None` : lien absent ou refusé (forme inattendue).
    pub link: Option<AuthLink>,
}

fn label(text: &str, max: usize) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

impl McpLogin {
    fn from_wire(w: LoginWire) -> Self {
        let state = match w.state {
            StateWire::Waiting => McpLoginState::Waiting,
            StateWire::Done => McpLoginState::Done,
            StateWire::Failed { error } => McpLoginState::Failed(McpLoginFailure::classify(error.as_deref())),
            StateWire::Unknown => McpLoginState::Unknown,
        };
        let registration = if w.registration.len() <= 32 && w.registration.bytes().all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'-') {
            w.registration
        } else {
            String::new()
        };
        Self { login: w.login, server: label(&w.server, MCP_NAME_MAX), registration, state, link: AuthLink::read(&w.url) }
    }
}

/// Réponse de `harness_mcp_logout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct McpLogout {
    pub removed: bool,
}

/// Un argument déclaré d'un prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPromptArgument {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: Option<String>,
}

/// Un prompt d'un serveur connecté : serveur (nom affiché), nom et arguments déclarés. Ses
/// textes viennent du serveur : ils se lisent, ils ne s'exécutent pas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPrompt {
    pub server: String,
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub arguments: Vec<McpPromptArgument>,
}

impl McpPrompt {
    fn valid(&self) -> bool {
        mcp_name_valid(&self.server)
            && !self.name.trim().is_empty()
            && mcp_prompt_field_valid(&self.name)
            && self.arguments.iter().all(|a| !a.name.trim().is_empty() && mcp_prompt_field_valid(&a.name))
    }

    /// Les noms des arguments obligatoires.
    pub fn required(&self) -> impl Iterator<Item = &str> {
        self.arguments.iter().filter(|a| a.required).map(|a| a.name.as_str())
    }
}

#[derive(Deserialize)]
struct PromptText {
    text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PromptCall<'a> {
    task_id: &'a str,
    server: &'a str,
    name: &'a str,
    arguments: &'a BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskRef<'a> {
    task_id: &'a str,
}

fn refused<T: Send + 'static>(reason: &'static str) -> HarnessFuture<T> {
    futures::future::ready(Err(reason.to_string())).boxed()
}

fn read<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|_| MCP_PROTOCOL_ERROR.to_string())
}

impl HarnessClient {
    /// Appel brut, erreur expurgée ; une réponse illisible devient [`MCP_PROTOCOL_ERROR`].
    fn mcp_read<T: DeserializeOwned + Send + 'static>(&self, method: &'static str, params: Value) -> HarnessFuture<T> {
        self.call(method, params).map(|r| r.map_err(super::super::bash::explain).map_err(|e| safe_reason(&e)).and_then(read::<T>)).boxed()
    }

    /// `harness_mcp_login` : démarre une tentative pour `name` dans `scope`.
    pub fn mcp_login(&self, name: &str, scope: &McpAuthScope) -> HarnessFuture<McpLogin> {
        if !mcp_server_ref_valid(name) {
            return refused(tr("Unknown MCP server.", "Serveur MCP inconnu."));
        }
        if !scope.valid() {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        let params = encode(&AuthCall::new(name.trim(), scope));
        self.mcp_read::<LoginWire>("harness_mcp_login", params).map(|r| r.map(McpLogin::from_wire)).boxed()
    }

    /// `harness_mcp_login_status` : relit la tentative `login`.
    pub fn mcp_login_status(&self, login: u64) -> HarnessFuture<McpLogin> {
        self.mcp_read::<LoginWire>("harness_mcp_login_status", encode(&LoginRef { login })).map(|r| r.map(McpLogin::from_wire)).boxed()
    }

    /// `harness_mcp_login_cancel` : abandonne la tentative `login` (rendue `failed`).
    pub fn mcp_login_cancel(&self, login: u64) -> HarnessFuture<McpLogin> {
        self.mcp_read::<LoginWire>("harness_mcp_login_cancel", encode(&LoginRef { login })).map(|r| r.map(McpLogin::from_wire)).boxed()
    }

    /// `harness_mcp_logout` : retire l'autorisation de `name` dans `scope`. Ce n'est pas la
    /// déconnexion d'une tâche (`harness_mcp_disconnect`).
    pub fn mcp_logout(&self, name: &str, scope: &McpAuthScope) -> HarnessFuture<McpLogout> {
        if !mcp_server_ref_valid(name) {
            return refused(tr("Unknown MCP server.", "Serveur MCP inconnu."));
        }
        if !scope.valid() {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        self.mcp_read::<McpLogout>("harness_mcp_logout", encode(&AuthCall::new(name.trim(), scope)))
    }

    /// `harness_mcp_prompts` : les prompts des serveurs connectés de la tâche. Une entrée hors
    /// forme (NUL, plus de 64 Kio, nom vide) est écartée.
    pub fn mcp_prompts(&self, task_id: &str) -> HarnessFuture<Vec<McpPrompt>> {
        if !is_task_id(task_id) {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        self.mcp_read::<Vec<McpPrompt>>("harness_mcp_prompts", encode(&TaskRef { task_id }))
            .map(|r| r.map(|list| list.into_iter().filter(McpPrompt::valid).collect()))
            .boxed()
    }

    /// `harness_mcp_prompt` : le texte du prompt `name` de `server` (nom affiché, pas l'identifiant)
    /// avec les seuls `arguments` fournis. Rien ne part hors limites.
    pub fn mcp_prompt(&self, task_id: &str, server: &str, name: &str, arguments: &BTreeMap<String, String>) -> HarnessFuture<String> {
        if !is_task_id(task_id) {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        if !mcp_name_valid(server) || name.trim().is_empty() || !mcp_prompt_field_valid(name) {
            return refused(tr("Unknown prompt.", "Prompt inconnu."));
        }
        if !arguments.iter().all(|(k, v)| !k.is_empty() && mcp_prompt_field_valid(k) && mcp_prompt_field_valid(v)) {
            return refused(tr(
                "An argument is too long or contains a forbidden character.",
                "Un argument est trop long ou contient un caractère interdit.",
            ));
        }
        let params = encode(&PromptCall { task_id, server: server.trim(), name, arguments });
        self.mcp_read::<PromptText>("harness_mcp_prompt", params)
            .map(|r| {
                r.and_then(|p| {
                    if p.text.contains('\0') || p.text.len() > MCP_PROMPT_TEXT_MAX {
                        Err(MCP_PROTOCOL_ERROR.to_string())
                    } else {
                        Ok(p.text)
                    }
                })
            })
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::harness::mock::{MockHarness, MockOptions};

    const TASK: &str = "desk-1795940000000-aaaaaa";
    const ID: &str = "mcp:0123456789abcdef0123456789abcdef01234567";

    fn reply(mock: &MockHarness, method: &'static str, value: Value) {
        mock.set_override(method, Some(Arc::new(move |_, _| {
            let v = value.clone();
            Box::pin(async move { Ok(v) })
        })));
    }

    fn login_json(state: Value) -> Value {
        json!({"login": 7, "server": "fixture", "url": "https://auth.fixture.invalid/authorize?state=s3cr3t-state",
               "redirectUri": "http://127.0.0.1:4242/callback?code=retour-prive", "registration": "registered", "state": state})
    }

    /// Les formes exactes du contrat : tâche OU source, jamais les deux ; `{login}` ; `{taskId}` ;
    /// les seuls arguments fournis.
    #[test]
    fn formes_des_appels_mcp_auth() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        reply(&mock, "harness_mcp_login", login_json(json!({"status": "waiting"})));
        reply(&mock, "harness_mcp_login_status", login_json(json!({"status": "done"})));
        reply(&mock, "harness_mcp_login_cancel", login_json(json!({"status": "failed", "error": "cancelled by user"})));
        reply(&mock, "harness_mcp_logout", json!({"removed": true}));
        reply(&mock, "harness_mcp_prompts", json!([{"server":"fixture","name":"hello","command":"fixture:hello","description":"Offline test",
            "arguments":[{"name":"topic","required":true,"description":null},{"name":"tone","required":false,"description":null}]}]));
        reply(&mock, "harness_mcp_prompt", json!({"text": "Read oranges locally."}));

        let task = McpAuthScope::Task(TASK.into());
        let login = MockHarness::block_on(client.mcp_login(ID, &task)).unwrap();
        assert_eq!((login.login, login.server.as_str(), login.registration.as_str(), login.state), (7, "fixture", "registered", McpLoginState::Waiting));
        assert_eq!(login.link.as_ref().map(AuthLink::host), Some("auth.fixture.invalid"));
        assert!(login.link.as_ref().unwrap().reserved_for_tests());
        let _ = MockHarness::block_on(client.mcp_login("fixture", &McpAuthScope::Source("/projets/a/.mcp.json".into()))).unwrap();
        assert_eq!(mock.calls_to("harness_mcp_login"), [json!({"name": ID, "taskId": TASK}), json!({"name": "fixture", "source": "/projets/a/.mcp.json"})]);

        assert_eq!(MockHarness::block_on(client.mcp_login_status(7)).unwrap().state, McpLoginState::Done);
        assert_eq!(MockHarness::block_on(client.mcp_login_cancel(7)).unwrap().state, McpLoginState::Failed(McpLoginFailure::Cancelled));
        assert_eq!(mock.calls_to("harness_mcp_login_status"), [json!({"login": 7})]);
        assert_eq!(mock.calls_to("harness_mcp_login_cancel"), [json!({"login": 7})]);

        assert_eq!(MockHarness::block_on(client.mcp_logout(ID, &task)).unwrap(), McpLogout { removed: true });
        assert_eq!(mock.calls_to("harness_mcp_logout"), [json!({"name": ID, "taskId": TASK})]);

        let prompts = MockHarness::block_on(client.mcp_prompts(TASK)).unwrap();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].required().collect::<Vec<_>>(), ["topic"]);
        assert_eq!(mock.calls_to("harness_mcp_prompts"), [json!({"taskId": TASK})]);

        let args = BTreeMap::from([("topic".to_string(), "oranges".to_string())]);
        assert_eq!(MockHarness::block_on(client.mcp_prompt(TASK, "fixture", "hello", &args)).unwrap(), "Read oranges locally.");
        assert_eq!(mock.calls_to("harness_mcp_prompt"), [json!({"taskId": TASK, "server": "fixture", "name": "hello", "arguments": {"topic": "oranges"}})]);
    }

    /// Ni le lien, ni l'URL de retour, ni l'erreur distante n'apparaissent dans un `Debug`.
    #[test]
    fn rien_de_prive_dans_le_debug() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        reply(&mock, "harness_mcp_login", login_json(json!({"status": "failed", "error": "token=abc refused by https://idp.example/x?code=zzz"})));
        let login = MockHarness::block_on(client.mcp_login(ID, &McpAuthScope::Task(TASK.into()))).unwrap();
        let shown = format!("{login:?}");
        for secret in ["s3cr3t-state", "retour-prive", "127.0.0.1", "abc", "zzz", "idp.example", "authorize"] {
            assert!(!shown.contains(secret), "{secret} dans {shown}");
        }
        assert_eq!(login.state, McpLoginState::Failed(McpLoginFailure::Refused));
        assert_eq!(McpLoginFailure::classify(Some("authorization timed out")), McpLoginFailure::Expired);
        assert_eq!(McpLoginFailure::classify(Some("login expired")), McpLoginFailure::Expired);
    }

    /// Refus sans appel : nom ou identifiant hors forme, tâche hors forme, argument trop long ou
    /// avec NUL. Une réponse de forme inattendue reste explicite, sans valeur recopiée.
    #[test]
    fn refus_et_defauts_de_protocole() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        let task = McpAuthScope::Task(TASK.into());
        for name in [" ", "mcp:abc", "mcp:0123456789abcdef0123456789abcdef0123456z", "a\nb"] {
            assert!(MockHarness::block_on(client.mcp_login(name, &task)).is_err(), "{name}");
            assert!(MockHarness::block_on(client.mcp_logout(name, &task)).is_err(), "{name}");
        }
        assert!(MockHarness::block_on(client.mcp_login(ID, &McpAuthScope::Task("desk-ab".into()))).is_err());
        assert!(MockHarness::block_on(client.mcp_login(ID, &McpAuthScope::Source(" ".into()))).is_err());
        assert!(MockHarness::block_on(client.mcp_prompts("pas-une-tache")).is_err());
        let too_long = BTreeMap::from([("topic".to_string(), "x".repeat(MCP_PROMPT_FIELD_MAX + 1))]);
        let nul = BTreeMap::from([("topic".to_string(), "a\0b".to_string())]);
        for args in [too_long, nul] {
            assert!(MockHarness::block_on(client.mcp_prompt(TASK, "fixture", "hello", &args)).is_err());
        }
        assert!(MockHarness::block_on(client.mcp_prompt(TASK, "fixture", &"n".repeat(MCP_PROMPT_FIELD_MAX + 1), &BTreeMap::new())).is_err());
        for m in ["harness_mcp_login", "harness_mcp_logout", "harness_mcp_prompts", "harness_mcp_prompt"] {
            assert!(mock.calls_to(m).is_empty(), "{m}");
        }
        reply(&mock, "harness_mcp_login", json!({"login": "sept", "url": "https://x.invalid/?state=fuite"}));
        let e = MockHarness::block_on(client.mcp_login(ID, &task)).unwrap_err();
        assert_eq!(e, MCP_PROTOCOL_ERROR);
        reply(&mock, "harness_mcp_prompt", json!({"text": "a\u{0}b"}));
        assert_eq!(MockHarness::block_on(client.mcp_prompt(TASK, "fixture", "hello", &BTreeMap::new())).unwrap_err(), MCP_PROTOCOL_ERROR);
        // Liste : une entrée hors forme est écartée, les autres gardées.
        reply(&mock, "harness_mcp_prompts", json!([{"server":"fixture","name":""},{"server":"fixture","name":"ok"}]));
        let list = MockHarness::block_on(client.mcp_prompts(TASK)).unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["ok"]);
    }

    /// Lien accepté : http(s), sans identifiants ni espace ; sinon aucun lien n'est proposé.
    #[test]
    fn liens_acceptes() {
        assert_eq!(AuthLink::read("https://auth.fixture.invalid:8443/a?b=c").map(|l| l.host().to_string()).as_deref(), Some("auth.fixture.invalid"));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "https://user:pw@h.invalid/", "https:// h.invalid", "", "https:///x"] {
            assert!(AuthLink::read(bad).is_none(), "{bad}");
        }
        assert!(!AuthLink::read("https://auth.example.com/").unwrap().reserved_for_tests());
    }
}
