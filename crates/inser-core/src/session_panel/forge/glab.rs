//! `glab`, le client officiel de GitLab : le seul chemin vers une instance (US106). Il garde le jeton,
//! qu'Inser ne lit jamais.
//!
//! `--hostname` ne suffit pas : `glab` envoie requête et jeton à `api_host`, lu dans ses variables puis dans
//! ses réglages (constaté sur 1.141.0). Chaque appel part donc d'un environnement vide où l'hôte est imposé,
//! et chaque série relit d'abord l'hôte que `glab` viserait. Un écart : rien ne part.
//!
//! Comme dans T3 Code, une connexion `glab auth login` suffit à reconnaître un hôte : [`signed_in`] le demande à
//! `glab`, qui répond sans rien envoyer à un hôte où il n'est pas connecté (constaté avec un serveur témoin, même
//! avec un jeton global dans ses réglages). gitlab.com fait exception : `glab` l'interroge, sans jeton.
//!
//! Il suit aussi une redirection vers un autre hôte en gardant le jeton : ne lui demander que des chemins que
//! l'instance sert elle-même, jamais le journal d'un job.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde_json::Value;

use super::valid_instance;
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::i18n::tr;
use crate::session_panel::pr_ci::Reply;
use crate::session_panel::pr_link::{ForgeRunner, ForgeTools};
use crate::tr_format;

const DEADLINE: Duration = crate::session_panel::GH_DEADLINE;
const MAX_BODY: usize = 8 * 1024 * 1024;
/// Quota épuisé sans date : attendre une minute.
const LIMIT_WAIT_MS: i64 = 60_000;
/// Variables gardées de l'environnement d'Inser : celles dont `glab` et le trousseau ont besoin, et
/// celles qui déplacent ses réglages. Où qu'ils soient, [`expected`] vérifie l'hôte qu'ils visent.
const KEPT: [&str; 6] = ["HOME", "USER", "TMPDIR", "LANG", "XDG_CONFIG_HOME", "GLAB_CONFIG_DIR"];

/// Les hôtes où `glab` est connecté, vus depuis le lancement, et ceux que l'utilisateur a éteints.
static SEEN: RwLock<Vec<String>> = RwLock::new(Vec::new());
static OFF: RwLock<Vec<String>> = RwLock::new(Vec::new());

fn read(list: &RwLock<Vec<String>>) -> Vec<String> {
    list.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Éteint ces hôtes, et eux seuls, pour tout le processus : rien n'y part.
pub fn turn_off(hosts: impl IntoIterator<Item = String>) {
    *OFF.write().unwrap_or_else(|e| e.into_inner()) = hosts.into_iter().filter(|h| valid_instance(h)).collect();
}

fn remember(host: &str) {
    let mut seen = SEEN.write().unwrap_or_else(|e| e.into_inner());
    if !seen.iter().any(|h| h == host) {
        seen.push(host.into());
    }
}

/// Le programme, les hôtes déjà reconnus et ceux qui sont éteints.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GlabTools {
    pub program: String,
    pub hosts: Vec<String>,
    pub off: Vec<String>,
}

impl GlabTools {
    pub fn local() -> Self {
        let program = path_dirs().into_iter().map(|dir| dir.join("glab")).find(|p| p.is_file());
        Self::of(program.map_or("glab".into(), |p| p.to_string_lossy().into_owned()))
    }

    pub fn of(program: String) -> Self {
        // Les essais partagent un processus : aucun ne part de ce qu'un autre a reconnu.
        let hosts = if cfg!(test) { Vec::new() } else { read(&SEEN) };
        Self { program, hosts, off: read(&OFF) }
    }

    fn admits(&self, host: &str) -> bool {
        valid_instance(host) && !self.off.iter().any(|h| h == host) && (self.hosts.iter().any(|h| h == host) || read(&SEEN).iter().any(|h| h == host))
    }
}

/// Lancé depuis le Finder, Inser n'a que le PATH du système : ajouter les dossiers d'installation usuels.
fn path_dirs() -> Vec<PathBuf> {
    let inherited = std::env::var_os("PATH");
    let mut dirs: Vec<PathBuf> = inherited.iter().flat_map(std::env::split_paths).filter(|p| p.is_absolute()).collect();
    let user = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|home| home.join(".local/bin"));
    for dir in ["/usr/bin", "/bin", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from).into_iter().chain(user) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn imposed(host: &str) -> [(&'static str, String); 7] {
    [
        ("GITLAB_API_HOST", host.into()), ("GLAB_API_PROTOCOL", "https".into()), ("GLAB_SKIP_TLS_VERIFY", "false".into()),
        ("GLAB_NO_PROMPT", "true".into()), ("GLAB_SEND_TELEMETRY", "false".into()), ("GLAB_CHECK_UPDATE", "false".into()), ("NO_COLOR", "1".into()),
    ]
}

/// `None` : aucun hôte en vue, `glab` parle de ses propres connexions.
fn environment(host: Option<&str>) -> Vec<(String, String)> {
    environment_from(host, |name| std::env::var(name).ok())
}

fn environment_from(host: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let kept = KEPT.iter().filter_map(|name| Some((name.to_string(), var(name)?)));
    let path = std::env::join_paths(path_dirs()).ok().map(|p| ("PATH".to_string(), p.to_string_lossy().into_owned()));
    let imposed = imposed(host.unwrap_or_default()).into_iter().filter(|(name, _)| host.is_some() || *name != "GITLAB_API_HOST");
    kept.chain(path).chain(imposed.map(|(name, value)| (name.to_string(), value))).collect()
}

/// Ce que `glab` ferait réellement, et la seule valeur admise.
fn expected(host: &str) -> [(&'static str, String); 4] {
    [("api_host", host.into()), ("api_protocol", "https".into()), ("skip_tls_verify", "false".into()), ("subfolder", String::new())]
}

/// Pourquoi une instance n'a pas répondu comme il faut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Éteint par l'utilisateur : aucune requête.
    Off,
    /// `glab` n'a pas de connexion à cet hôte, qui n'est peut-être pas un GitLab : aucune requête.
    Unknown,
    /// `glab` viserait un autre hôte, en clair ou sans vérifier le certificat : aucune requête.
    Detoured,
    Missing,
    SignedOut,
    Certificate,
    Unreachable,
    NotFound,
    Forbidden,
    /// Quota, et quand relire.
    Limited(Option<i64>),
    /// Refus de la forge : statut et motif donné, borné et nettoyé.
    Refused(u16, String),
    /// Écriture peut-être passée, ou réponse illisible.
    Unclear(String),
}

impl Trouble {
    pub fn text(&self, host: &str) -> String {
        match self {
            Self::Off => tr_format!("{host} is turned off in Settings › Application. Nothing was read. You can still push.", "{host} est éteint dans Réglages › Application. Rien n’a été lu. Le push reste possible."),
            Self::Unknown if !looks_like_gitlab(host) => {
                tr_format!("{host} is neither github.com nor a GitLab where `glab` is signed in. You can still push.", "{host} n’est ni github.com ni un GitLab où `glab` est connecté. Le push reste possible.")
            }
            Self::Unknown => tr_format!("`glab` is not signed in to {host}. Nothing was read. You can still push.", "`glab` n’est pas connecté à {host}. Rien n’a été lu. Le push reste possible."),
            Self::Detoured => tr_format!("`glab` would target a host other than {host}. Nothing was sent.", "`glab` viserait un autre hôte que {host}. Rien n’est parti."),
            Self::Missing => tr("`glab` not found. Install GitLab CLI, then run `glab auth login`.", "`glab` introuvable. Installe GitLab CLI, puis lance `glab auth login`.").into(),
            Self::SignedOut => tr_format!("`glab` is not signed in to {host}.", "`glab` n’est pas connecté à {host}."),
            Self::Certificate => tr_format!("{host}’s certificate is not trusted. Add its authority to `glab` (`ca_cert`).", "Certificat de {host} non reconnu. Ajoute son autorité dans `glab` (`ca_cert`)."),
            Self::Unreachable => tr_format!("{host} did not respond.", "{host} n’a pas répondu."),
            Self::NotFound => tr_format!("{host} does not know this item, or hides it from your account.", "{host} ne connaît pas cet élément, ou le cache à ton compte."),
            Self::Forbidden => tr_format!("{host} refuses this to your token.", "{host} refuse cela à ton jeton."),
            Self::Limited(_) => tr_format!("{host} read limit reached.", "Limite de lecture de {host} atteinte."),
            Self::Refused(status, reason) if reason.is_empty() => format!("{host} : HTTP {status}"),
            Self::Refused(_, reason) => tr_format!("{host} refused: {reason}", "{host} a refusé : {reason}"),
            Self::Unclear(reason) => reason.clone(),
        }
    }
}

/// `user`, `version` ou un chemin de projet. `glab` remplace `:id`, `:repo`… : aucun `:` ne part.
fn path_allowed(path: &str) -> bool {
    (matches!(path, "user" | "version") || path.starts_with("projects/"))
        && path.len() <= 4096
        && path.chars().all(|c| c.is_ascii_graphic() && !matches!(c, ':' | '{' | '}' | '\\' | '#'))
        && !path.split(['/', '?']).any(|part| part == "." || part == "..")
}

/// La forme commune de tout appel : programme, hôte déclaré, environnement vide puis imposé, dossier vide.
fn sealed(tools: &ForgeTools, request: &ExecRequest, host: &str) -> bool {
    let value = |name: &str| request.env.iter().filter(|(n, _)| n == name).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
    let known = |name: &str| name == "PATH" || KEPT.contains(&name) || imposed(host).iter().any(|(n, _)| *n == name);
    request.program == tools.glab.program
        && !request.program.is_empty()
        && tools.glab.admits(host)
        && quiet(request)
        && request.env.iter().all(|(name, _)| known(name))
        && imposed(host).iter().all(|(name, wanted)| value(name) == [wanted.as_str()])
}

/// Environnement vide, dossier vide, délai.
fn quiet(request: &ExecRequest) -> bool {
    request.clear_env && request.timeout.is_some() && request.held.as_ref().is_some_and(|dir| dir.path() == request.cwd)
}

/// L'hôte d'un GitLab se reconnaît souvent à son nom, jamais à coup sûr.
pub fn looks_like_gitlab(host: &str) -> bool {
    host.split('.').any(|label| label.contains("gitlab"))
}

/// La commande qui connecte `glab` à cet hôte.
pub fn login_command(host: &str) -> String {
    format!("glab auth login --hostname {host}")
}

fn refused() -> String {
    tr("Refused: this call to GitLab is not one Inser makes", "Refusé : cet appel à GitLab n’est pas de ceux qu’Inser fait").into()
}

/// La fin du journal d'une tâche, rendue par l'instance : 100 lignes et 16 Kio au plus. GraphQL se lit par
/// `POST` ; la garde n'admet que cette requête, mot pour mot.
const TRACE: &str = "query($path:ID!,$job:JobID!){project(fullPath:$path){job(id:$job){trace{htmlSummary(lastLines:100)}}}}";
const JOB_GID: &str = "gid://gitlab/Ci::Build/";

fn trace_body(path: &str, job: u64) -> Value {
    serde_json::json!({ "query": TRACE, "variables": { "path": path, "job": format!("{JOB_GID}{job}") } })
}

fn is_trace(body: Option<&[u8]>) -> bool {
    let Some(v) = body.and_then(|b| serde_json::from_slice::<Value>(b).ok()) else { return false };
    let vars = &v["variables"];
    let job = vars["job"].as_str().and_then(|j| j.strip_prefix(JOB_GID)).and_then(|j| j.parse().ok());
    matches!((vars["path"].as_str(), job), (Some(path), Some(job)) if v == trace_body(path, job))
}

/// Seules ces lectures partent : les quatre réglages relus, `glab api --method GET`, et [`TRACE`].
pub fn read_only(tools: &ForgeTools, request: &ExecRequest) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    if let ["api", "--method", "POST", "--hostname", host, "--include", "--header", "Content-Type: application/json", "--input", "-", "graphql"] = args.as_slice() {
        return (is_trace(request.stdin.as_deref()) && sealed(tools, request, host)).then_some(()).ok_or_else(refused);
    }
    let allowed = match args.as_slice() {
        ["auth", "status", "--hostname", host] => valid_instance(host) && !tools.glab.off.iter().any(|h| h == host) && request.program == tools.glab.program && quiet(request),
        // Ses propres connexions, à la demande de l'utilisateur : aucun hôte ne vient d'un dépôt.
        ["auth", "status"] | ["auth", "status", "--all"] => request.program == tools.glab.program && quiet(request),
        ["config", "get", key, "--host", host] => expected(host).iter().any(|(k, _)| k == key) && sealed(tools, request, host),
        ["api", "--method", "GET", "--hostname", host, "--include", path] => path_allowed(path) && sealed(tools, request, host),
        _ => false,
    };
    (allowed && request.stdin.is_none()).then_some(()).ok_or_else(refused)
}

/// Les seules écritures qu'Inser sait faire, chacune avec ses seules clés.
fn known_write(method: &str, path: &str, body: &Value) -> bool {
    let number = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    let hex = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    let keys = |allowed: &[&str]| body.as_object().is_some_and(|map| map.keys().all(|k| allowed.contains(&k.as_str())));
    let parts: Vec<&str> = path.split('/').collect();
    let ["projects", project, "merge_requests", rest @ ..] = parts.as_slice() else { return false };
    let known = match (method, rest) {
        ("POST", []) => keys(&["source_branch", "target_branch", "title", "description"]),
        ("PUT", [n]) => number(n) && keys(&["title"]),
        ("PUT", [n, "merge"]) => number(n) && keys(&["sha", "squash", "squash_commit_message", "should_remove_source_branch"]) && body["sha"].as_str().is_some_and(hex) && body["should_remove_source_branch"] == false,
        ("POST", [n, "approve"]) => number(n) && keys(&["sha"]) && body["sha"].as_str().is_some_and(hex),
        ("POST", [n, "draft_notes"]) => number(n) && keys(&["note", "position"]),
        ("PUT", [n, "draft_notes", id, "publish"]) | ("DELETE", [n, "draft_notes", id]) => number(n) && number(id) && keys(&[]),
        ("POST", [n, "discussions", id, "notes"]) => number(n) && hex(id) && keys(&["body"]),
        ("PUT", [n, "discussions", id]) => number(n) && hex(id) && keys(&["resolved"]),
        _ => false,
    };
    known && project.contains("%2F")
}

/// Une écriture n'est admise que si elle est exactement celle que l'appelant annonce, et de la liste fermée.
pub fn write_only(tools: &ForgeTools, request: &ExecRequest, wanted: &Write) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let allowed = match args.as_slice() {
        ["api", "--method", method, "--hostname", host, "--include", "--header", "Content-Type: application/json", "--input", "-", path] => {
            *method == wanted.method && *path == wanted.path && path_allowed(path) && known_write(method, path, &wanted.body) && sealed(tools, request, host)
        }
        _ => false,
    };
    let body = request.stdin.as_deref().and_then(|b| serde_json::from_slice::<Value>(b).ok());
    (allowed && body.as_ref() == Some(&wanted.body)).then_some(()).ok_or_else(refused)
}

/// Une écriture, entière.
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub method: &'static str,
    pub path: String,
    pub body: Value,
}

/// Une série d'appels vers une instance, ouverte après avoir vérifié où `glab` irait.
pub struct Glab<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    host: &'a str,
    now_ms: i64,
    dir: Arc<tempfile::TempDir>,
    /// La plus lointaine attente demandée pendant cette série.
    pub not_before: Option<i64>,
}

fn empty_dir() -> Result<Arc<tempfile::TempDir>, Trouble> {
    tempfile::tempdir().map(Arc::new).map_err(|e| Trouble::Unclear(e.to_string()))
}

fn request<const N: usize>(tools: &ForgeTools, dir: &Arc<tempfile::TempDir>, host: Option<&str>, args: [&str; N]) -> ExecRequest {
    let mut request = ExecRequest::new(tools.glab.program.clone(), dir.path()).args(args);
    request.env = environment(host);
    request.clear_env = true;
    request.timeout = Some(DEADLINE);
    request.held = Some(dir.clone());
    request
}

async fn exec(runner: &dyn ForgeRunner, request: &ExecRequest) -> Result<ExecOutput, Trouble> {
    match runner.exec(request).await {
        Ok(out) => Ok(out),
        Err(BackendError::ProgramNotFound(_)) => Err(Trouble::Missing),
        Err(e) => Err(Trouble::Unclear(e.to_string())),
    }
}

/// `glab` est-il connecté à cet hôte ? Une fois oui, la réponse vaut jusqu'à la fin du processus : une connexion
/// perdue se voit à l'appel suivant.
pub async fn signed_in(runner: &dyn ForgeRunner, tools: &ForgeTools, host: &str) -> Result<(), Trouble> {
    if tools.glab.off.iter().any(|h| h == host) {
        return Err(Trouble::Off);
    }
    if tools.glab.admits(host) {
        return Ok(());
    }
    if !valid_instance(host) {
        return Err(Trouble::Unknown);
    }
    let asked = request(tools, &empty_dir()?, Some(host), ["auth", "status", "--hostname", host]);
    read_only(tools, &asked).map_err(Trouble::Unclear)?;
    let out = match exec(runner, &asked).await {
        // Rien à installer pour un hébergeur qui n'est sans doute pas un GitLab.
        Err(Trouble::Missing) if !looks_like_gitlab(host) => return Err(Trouble::Unknown),
        other => other?,
    };
    if out.timed_out {
        return Err(Trouble::Unreachable);
    }
    match logins(&out).into_iter().find(|l| l.host == host) {
        Some(Login { account: Ok(_), .. }) => {
            remember(host);
            Ok(())
        }
        Some(Login { account: Err(why), .. }) => Err(why),
        None => Err(Trouble::Unknown),
    }
}

/// Une connexion de `glab` : son compte, ou ce qui l'empêche de servir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub host: String,
    pub account: Result<String, Trouble>,
}

/// Les connexions que `glab auth status` décrit : une ligne d'hôte, puis ses lignes en retrait.
fn logins(out: &ExecOutput) -> Vec<Login> {
    let text = format!("{}\n{}", out.stdout_text(), out.stderr_text());
    let mut blocks: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) && valid_instance(line.trim()) {
            blocks.push((line.trim().into(), String::new()));
        } else if let Some((_, said)) = blocks.last_mut() {
            said.push_str(line);
            said.push('\n');
        }
    }
    blocks.into_iter().map(|(host, said)| {
        let account = said.split_once(&format!("Logged in to {host} as ")).and_then(|(_, rest)| rest.split([' ', '\n', '(']).next()).filter(|l| super::ForgeKind::GitLab.valid_login(l));
        let low = said.to_ascii_lowercase();
        let account = match account {
            Some(login) => Ok(login.to_string()),
            None if low.contains("x509") || low.contains("certificate") => Err(Trouble::Certificate),
            None if low.contains("no token") => Err(Trouble::Unknown),
            None if low.contains("401") => Err(Trouble::SignedOut),
            None => Err(Trouble::Unreachable),
        };
        Login { host, account }
    }).collect()
}

/// Toutes les connexions de `glab`, pour les réglages. gitlab.com y figure toujours : sans compte, il est tu.
pub async fn all_logins(runner: &dyn ForgeRunner, tools: &ForgeTools) -> Result<Vec<Login>, Trouble> {
    let dir = empty_dir()?;
    let mut found = Vec::new();
    // `--all` date de `glab` 1.79 ; avant, tout était montré d'office et l'option refusée.
    for asked in [request(tools, &dir, None, ["auth", "status", "--all"]), request(tools, &dir, None, ["auth", "status"])] {
        read_only(tools, &asked).map_err(Trouble::Unclear)?;
        let out = exec(runner, &asked).await?;
        if out.timed_out {
            return Err(Trouble::Unclear(tr("glab did not answer.", "glab n’a pas répondu.").into()));
        }
        found = logins(&out);
        if !found.is_empty() {
            break;
        }
    }
    found.retain(|l| l.account != Err(Trouble::Unknown));
    for login in found.iter().filter(|l| l.account.is_ok()) {
        remember(&login.host);
    }
    Ok(found)
}

impl<'a> Glab<'a> {
    pub async fn open(runner: &'a dyn ForgeRunner, tools: &'a ForgeTools, host: &'a str, now_ms: i64) -> Result<Self, Trouble> {
        signed_in(runner, tools, host).await?;
        let dir = empty_dir()?;
        let glab = Self { runner, tools, host, now_ms, dir, not_before: None };
        let read = expected(host).map(|(key, wanted)| {
            let glab = &glab;
            async move {
                let request = glab.request(["config", "get", key, "--host", host]);
                read_only(tools, &request).map_err(Trouble::Unclear)?;
                let out = glab.exec(&request).await?;
                if out.timed_out {
                    return Err(Trouble::Unreachable);
                }
                let value = out.stdout_text().trim().to_string();
                // Une clé inconnue d'un ancien `glab` ne donne rien : seules les vides y passent.
                if value == wanted { Ok(()) } else { Err(Trouble::Detoured) }
            }
        });
        futures::future::try_join_all(read).await?;
        Ok(glab)
    }

    fn request<const N: usize>(&self, args: [&str; N]) -> ExecRequest {
        request(self.tools, &self.dir, Some(self.host), args)
    }

    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, Trouble> {
        exec(self.runner, request).await
    }

    /// Une lecture : le corps JSON, et s'il reste une page.
    pub async fn get(&mut self, path: &str) -> Result<(Value, bool), Trouble> {
        if self.not_before.is_some_and(|at| at > self.now_ms) {
            return Err(Trouble::Limited(self.not_before));
        }
        let request = self.request(["api", "--method", "GET", "--hostname", self.host, "--include", path]);
        read_only(self.tools, &request).map_err(Trouble::Unclear)?;
        let out = self.exec(&request).await?;
        let reply = self.settle(&out)?;
        let more = reply.header("x-next-page").is_some_and(|page| !page.is_empty());
        serde_json::from_slice(&reply.body).map(|v| (v, more)).map_err(|_| unreadable())
    }

    /// La fin du journal de la tâche `job`, en HTML.
    pub async fn trace(&mut self, path: &str, job: u64) -> Result<String, Trouble> {
        if self.not_before.is_some_and(|at| at > self.now_ms) {
            return Err(Trouble::Limited(self.not_before));
        }
        let mut request = self.request(["api", "--method", "POST", "--hostname", self.host, "--include", "--header", "Content-Type: application/json", "--input", "-", "graphql"]);
        request.stdin = Some(trace_body(path, job).to_string().into_bytes());
        read_only(self.tools, &request).map_err(Trouble::Unclear)?;
        let out = self.exec(&request).await?;
        let reply = self.settle(&out)?;
        let v: Value = serde_json::from_slice(&reply.body).map_err(|_| unreadable())?;
        v["data"]["project"]["job"]["trace"]["htmlSummary"].as_str().map(str::to_string).ok_or(Trouble::NotFound)
    }

    /// Une écriture, envoyée une seule fois. [`Trouble::Unclear`] et [`Trouble::Unreachable`] : elle a pu passer.
    pub async fn send(&mut self, write: &Write) -> Result<Value, Trouble> {
        let mut request = self.request([
            "api", "--method", write.method, "--hostname", self.host, "--include", "--header", "Content-Type: application/json", "--input", "-", write.path.as_str(),
        ]);
        request.stdin = Some(serde_json::to_vec(&write.body).map_err(|e| Trouble::Refused(0, e.to_string()))?);
        write_only(self.tools, &request, write).map_err(|e| Trouble::Refused(0, e))?;
        let out = self.exec(&request).await?;
        let reply = self.settle(&out)?;
        if reply.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply.body).map_err(|_| unreadable())
    }

    fn settle(&mut self, out: &ExecOutput) -> Result<Reply, Trouble> {
        if out.stdout.len() > MAX_BODY {
            return Err(Trouble::Unclear(tr("GitLab response too large", "Réponse de GitLab trop grande").into()));
        }
        let reply = Reply::parse(&out.stdout);
        let until = wait_until(&reply, self.now_ms);
        self.not_before = self.not_before.max(until);
        if !out.timed_out && out.success() && reply.status.is_some_and(|s| (200..300).contains(&s)) {
            return Ok(reply);
        }
        Err(trouble(out, &reply, until))
    }
}

fn unreadable() -> Trouble {
    Trouble::Unclear(tr("glab: could not read the response", "glab : réponse illisible").into())
}

/// `Retry-After`, ou la remise à zéro d'un quota épuisé (`RateLimit-*`, sans `X-`).
fn wait_until(reply: &Reply, now_ms: i64) -> Option<i64> {
    let number = |name: &str| reply.header(name).and_then(|v| v.parse::<i64>().ok());
    let retry = number("retry-after").filter(|s| (0..=86_400).contains(s)).map(|s| now_ms + s * 1000);
    let spent = number("ratelimit-remaining") == Some(0) || reply.status == Some(429);
    let reset = number("ratelimit-reset").filter(|_| spent).map(|s| s.saturating_mul(1000)).filter(|at| *at > now_ms);
    retry.max(reset).or_else(|| spent.then_some(now_ms + LIMIT_WAIT_MS))
}

fn trouble(out: &ExecOutput, reply: &Reply, until: Option<i64>) -> Trouble {
    if out.timed_out {
        return Trouble::Unreachable;
    }
    match reply.status {
        Some(401) => Trouble::SignedOut,
        Some(403) if until.is_some() => Trouble::Limited(until),
        Some(403) => Trouble::Forbidden,
        Some(404) => Trouble::NotFound,
        Some(429) => Trouble::Limited(until),
        Some(status @ 400..500) => Trouble::Refused(status, reason(&reply.body)),
        Some(status) => Trouble::Unclear(format!("GitLab : HTTP {status}")),
        // Sans statut, rien n'est venu de l'instance : seul le message de `glab` dit pourquoi.
        None => {
            let said = out.stderr_text().to_ascii_lowercase();
            if said.contains("x509") || said.contains("certificate") {
                Trouble::Certificate
            } else if ["401", "auth login", "no token", "not authenticated"].iter().any(|k| said.contains(k)) {
                Trouble::SignedOut
            } else {
                Trouble::Unreachable
            }
        }
    }
}

/// Le motif d'un refus : `message` ou `error`, texte ou liste, sur une ligne courte.
fn reason(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return String::new() };
    let said = [&v["message"], &v["error_description"], &v["error"]].into_iter().find(|v| !v.is_null());
    let text = match said {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        Some(Value::Object(map)) => map.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    };
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// La version de l'instance.
pub async fn version(runner: &dyn ForgeRunner, tools: &ForgeTools, host: &str, now_ms: i64) -> Result<String, Trouble> {
    let (v, _) = Glab::open(runner, tools, host, now_ms).await?.get("version").await?;
    v["version"].as_str().filter(|v| v.len() <= 40 && v.chars().all(|c| c.is_ascii_graphic())).map(str::to_string).ok_or_else(unreadable)
}

/// Le chemin d'un projet dans une adresse d'API.
pub fn project(path: &str) -> String {
    format!("projects/{}", crate::session_panel::pr_link::encode(path))
}

/// Un dossier sans rien à lire, pour les essais.
#[cfg(test)]
pub(crate) fn is_empty(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

#[cfg(test)]
mod tests;
