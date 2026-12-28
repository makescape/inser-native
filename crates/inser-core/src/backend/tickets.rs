//! US35 · Lectures seules des tickets GitHub et Linear (T179).
//!
//! Le ticket reste la propriété de son fournisseur : rien ici n'écrit chez lui. GitHub passe
//! par `gh api --method GET --hostname github.com <chemin>` ([`github_read_only`] le vérifie
//! avant chaque lancement, quel que soit le lanceur). Linear passe par un transport
//! ([`LinearTransport`]) qui ne reçoit que des requêtes GraphQL constantes à variables typées
//! ([`LinearQuery`]) : aucune requête libre, aucun shell, aucune mutation possible.
//!
//! Aucun jeton n'est lu ni gardé : `gh` tient sa propre session, et le transport Linear
//! est désactivé sans en-tête autorisé explicitement fourni à curl (voir [`LinearHttp`]).
//! Une identité de ticket est qualifiée par fournisseur, organisation, portée et numéro
//! ([`TicketRef`]) : `acme/app#12` et `ENG-12` restent distincts. Le cache
//! ([`TicketCache`]) est lié au compte qui a lu : un autre compte ne voit rien de lui.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backend::local::LocalBackend;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest};
use crate::i18n::tr;
use crate::tr_format;

#[cfg(feature = "automation")]
mod fixture;
#[cfg(test)]
mod tests;
mod linear;
pub use linear::LinearHttp;

/// Le seul hôte GitHub interrogé.
pub const GITHUB_HOST: &str = "github.com";
/// Tickets demandés par page.
pub const PER_PAGE: u32 = 50;
/// Pages lues au plus par liste : au-delà, la liste est dite incomplète.
pub const MAX_PAGES: u32 = 4;
/// Délai de chaque lecture, réseau compris.
pub const DEADLINE: Duration = Duration::from_secs(15);
/// Version de l'identité qualifiée.
pub const TICKET_REF_VERSION: u32 = 1;

/// Le fournisseur d'un ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TicketProvider {
    Github,
    Linear,
}

impl TicketProvider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Linear => "Linear",
        }
    }
}

/// L'identité qualifiée d'un ticket : fournisseur, organisation (propriétaire GitHub, espace
/// Linear), portée (dépôt, équipe), numéro et identifiant du fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketRef {
    pub provider: TicketProvider,
    pub org: String,
    pub scope: String,
    pub number: u64,
    /// GitHub : `owner/repo#n` ; Linear : l'identifiant interne du ticket.
    pub external_id: String,
}

fn slug_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with(['-', '.'])
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl TicketRef {
    /// Une issue GitHub, si le propriétaire et le dépôt sont des noms valides.
    pub fn github(owner: &str, repo: &str, number: u64) -> Option<Self> {
        (slug_ok(owner) && slug_ok(repo) && number > 0).then(|| Self {
            provider: TicketProvider::Github,
            org: owner.to_string(),
            scope: repo.to_string(),
            number,
            external_id: format!("{owner}/{repo}#{number}"),
        })
    }

    /// Un ticket Linear de l'espace `org`, équipe `team`, identifiant interne `id`.
    pub fn linear(org: &str, team: &str, number: u64, id: &str) -> Option<Self> {
        let id_ok = !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        (slug_ok(org) && slug_ok(team) && number > 0 && id_ok).then(|| Self {
            provider: TicketProvider::Linear,
            org: org.to_string(),
            scope: team.to_string(),
            number,
            external_id: id.to_string(),
        })
    }

    /// La clé de déduplication : versionnée, jamais le seul numéro.
    pub fn key(&self) -> String {
        let provider = match self.provider {
            TicketProvider::Github => "github",
            TicketProvider::Linear => "linear",
        };
        format!("v{TICKET_REF_VERSION}:{provider}:{}/{}#{}", self.org.to_lowercase(), self.scope.to_lowercase(), self.number)
    }

    /// Le libellé lisible : `acme/app#12` ou `ENG-12`.
    pub fn label(&self) -> String {
        match self.provider {
            TicketProvider::Github => format!("{}/{}#{}", self.org, self.scope, self.number),
            TicketProvider::Linear => format!("{}-{}", self.scope, self.number),
        }
    }

    /// Une identité relue est la même si fournisseur, organisation, portée et numéro concordent.
    pub fn same(&self, other: &TicketRef) -> bool {
        self.key() == other.key()
    }
}

/// Ce qu'une lecture a donné d'un ticket, daté et rattaché au compte qui l'a lu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketSnapshot {
    pub reference: TicketRef,
    /// Compte qui a lu (login GitHub, identifiant d'utilisateur Linear). Jamais un jeton.
    pub account: String,
    pub title: String,
    pub body: String,
    pub url: String,
    pub state: String,
    /// Date de dernière modification annoncée par le fournisseur.
    pub updated_at: String,
    /// Empreinte du contenu lu : un changement de titre, texte, état ou date la change.
    pub revision: String,
    pub observed_at_ms: i64,
}

/// L'empreinte d'une version de ticket.
pub fn ticket_revision(updated_at: &str, state: &str, title: &str, body: &str) -> String {
    let mut text = String::new();
    for part in [updated_at, state, title, body] {
        text.push_str(part);
        text.push('\u{0}');
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    digest.as_ref()[..12].iter().map(|b| format!("{b:02x}")).collect()
}

/// Pourquoi une lecture n'a rien donné. Trois états distincts, jamais confondus avec un vide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketFailure {
    NotFound,
    Forbidden(String),
    Unavailable(String),
}

impl std::fmt::Display for TicketFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str(tr("Ticket not found or no longer readable", "Ticket introuvable ou devenu illisible")),
            Self::Forbidden(e) => f.write_str(&tr_format!("Access denied: {e}", "Accès refusé : {e}")),
            Self::Unavailable(e) => f.write_str(&tr_format!("Unavailable: {e}", "Indisponible : {e}")),
        }
    }
}

/// Une page de liste, avec son compte et son éventuelle troncature.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TicketPage {
    pub account: String,
    pub items: Vec<TicketSnapshot>,
    /// La borne de pages a été atteinte : d'autres tickets existent peut-être.
    pub truncated: bool,
    /// Seulement pour une lecture GitHub attestée. Ces identifiants ne font pas
    /// partie du texte délégable ni de la version enregistrée du ticket.
    pub github: HashMap<TicketRef, GithubIdentity>,
}

// ---------- GitHub (gh, lecture seule) ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GithubIdentity {
    pub viewer: u64,
    pub issue: u64,
}

/// Le programme `gh` du PATH, ou le double de recette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhTools {
    pub gh: String,
}

impl Default for GhTools {
    fn default() -> Self {
        Self { gh: "gh".into() }
    }
}

/// Déclencheur explicite des doubles de recette (avec `--features automation` et le harness simulé).
pub const MOCK_TICKETS_ENV: &str = "INSER_MOCK_TICKETS";
/// Valeur attendue du déclencheur.
pub const MOCK_TICKETS_VALUE: &str = "us35";

/// Les doubles de recette sont demandés explicitement et compilés.
pub fn demo_requested() -> bool {
    cfg!(feature = "automation") && std::env::var(MOCK_TICKETS_ENV).as_deref() == Ok(MOCK_TICKETS_VALUE)
}

impl GhTools {
    /// Harness simulé : le double `gh` de recette, seulement sous `automation` et déclencheur.
    pub fn demo() -> Option<Self> {
        demo_requested().then(|| Self { gh: "inser-test:gh-tickets".into() })
    }
}

fn github_endpoint_ok(endpoint: &str) -> bool {
    if endpoint == "user" {
        return true;
    }
    let Some(rest) = endpoint.strip_prefix("repos/") else { return false };
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let parts: Vec<&str> = path.split('/').collect();
    match (parts.as_slice(), query) {
        ([owner, repo, "issues", number], None) => {
            slug_ok(owner) && slug_ok(repo) && !number.is_empty() && number.len() <= 12 && number.chars().all(|c| c.is_ascii_digit())
        }
        ([owner, repo, "issues"], Some(query)) => {
            let fields: Vec<&str> = query.split('&').collect();
            let digits = |v: &str| !v.is_empty() && v.len() <= 4 && v.chars().all(|c| c.is_ascii_digit());
            slug_ok(owner)
                && slug_ok(repo)
                && matches!(fields.as_slice(), ["state=open", per, page]
                    if per.strip_prefix("per_page=").is_some_and(digits) && page.strip_prefix("page=").is_some_and(digits))
        }
        _ => false,
    }
}

/// Seules ces lectures peuvent partir : `gh api --method GET --hostname github.com` sur
/// `user`, `repos/<o>/<r>/issues?state=open&per_page=<n>&page=<p>` ou `repos/<o>/<r>/issues/<n>`.
pub fn github_read_only(tools: &GhTools, request: &ExecRequest) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let allowed = request.program == tools.gh
        && request.stdin.is_none()
        && matches!(args.as_slice(), ["api", "--method", "GET", "--hostname", host, endpoint]
            if *host == GITHUB_HOST && github_endpoint_ok(endpoint));
    if allowed {
        Ok(())
    } else {
        Err(tr("Refused: tickets are only read from GitHub", "Refusé : les tickets sont seulement lus sur GitHub").into())
    }
}

/// Lance une commande de lecture. Les tests fournissent des doubles synthétiques.
#[async_trait]
pub trait TicketRunner: Send + Sync {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError>;
}

/// Les programmes de la machine locale (et le double de recette sous `automation`).
pub struct LocalTicketRunner;

#[async_trait]
impl TicketRunner for LocalTicketRunner {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        #[cfg(feature = "automation")]
        if request.program.starts_with("inser-test:") {
            return Ok(fixture::gh(request));
        }
        LocalBackend.exec(request, CancelToken::default()).await
    }
}

/// La sortie d'erreur peut contenir une URL d'accès ou un identifiant : seul un motif court sort.
fn gh_said(out: &ExecOutput) -> String {
    let err = out.stderr_text().to_ascii_lowercase();
    if err.contains("rate limit") {
        return tr("GitHub read limit reached", "Limite de lecture GitHub atteinte").into();
    }
    if err.contains("gh auth login") {
        return tr("check your account with gh auth login", "vérifie ton compte avec gh auth login").into();
    }
    if err.contains("error connecting") {
        return tr("connection to api.github.com failed", "connexion à api.github.com impossible").into();
    }
    match out.code {
        Some(code) => tr_format!("exit code {code}", "code {code}"),
        None => tr("no response", "aucune réponse").into(),
    }
}

fn gh_classify(out: &ExecOutput) -> TicketFailure {
    if out.timed_out {
        return TicketFailure::Unavailable(tr_format!("GitHub did not respond within {} s", "GitHub n’a pas répondu en {} s", DEADLINE.as_secs()));
    }
    let all = out.stderr_text().to_lowercase();
    if all.contains("http 404") || all.contains("not found") || all.contains("http 410") {
        return TicketFailure::NotFound;
    }
    let denied = ["http 401", "http 403", "gh auth login", "bad credentials", "resource not accessible", "must authenticate", "saml"];
    if denied.iter().any(|k| all.contains(k)) && !all.contains("rate limit") {
        return TicketFailure::Forbidden(tr_format!("gh: {}", "gh : {}", gh_said(out)));
    }
    TicketFailure::Unavailable(tr_format!("gh: {}", "gh : {}", gh_said(out)))
}

async fn gh_get(runner: &dyn TicketRunner, tools: &GhTools, endpoint: &str) -> Result<Value, TicketFailure> {
    let mut request = ExecRequest::new(tools.gh.clone(), std::env::temp_dir())
        .args(["api", "--method", "GET", "--hostname", GITHUB_HOST, endpoint]);
    request.env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    request.timeout = Some(DEADLINE);
    // Le contrôle reste actif quel que soit le lanceur.
    github_read_only(tools, &request).map_err(TicketFailure::Forbidden)?;
    let out = match runner.exec(&request).await {
        Ok(out) => out,
        Err(BackendError::ProgramNotFound(_)) => {
            return Err(TicketFailure::Unavailable(
                tr("gh not found. Install GitHub CLI (gh) to read GitHub issues", "gh introuvable : installe GitHub CLI (gh) pour lire les issues GitHub").into(),
            ));
        }
        Err(e) => return Err(TicketFailure::Unavailable(e.to_string())),
    };
    if !out.success() || out.timed_out {
        return Err(gh_classify(&out));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| TicketFailure::Unavailable(tr_format!("gh: could not read the response ({e})", "gh : réponse illisible ({e})")))
}

/// Le compte `gh` actif. Un compte absent est un refus, pas un vide.
pub async fn github_account(runner: &dyn TicketRunner, tools: &GhTools) -> Result<String, TicketFailure> {
    github_reader(runner, tools).await.map(|(login, _)| login)
}

async fn github_reader(runner: &dyn TicketRunner, tools: &GhTools) -> Result<(String, Option<u64>), TicketFailure> {
    match gh_get(runner, tools, "user").await {
        Ok(v) => match v["login"].as_str() {
            Some(login) if !login.is_empty() => Ok((login.to_string(), v["id"].as_u64().filter(|id| *id != 0))),
            _ => Err(TicketFailure::Unavailable(tr("gh: could not read the account", "gh : compte illisible").into())),
        },
        Err(TicketFailure::NotFound) => Err(TicketFailure::Forbidden(tr("gh: no GitHub account", "gh : aucun compte GitHub").into())),
        Err(e) => Err(e),
    }
}

/// Une issue REST GitHub (les pull requests de l'API des issues sont écartées).
fn github_snapshot(v: &Value, owner: &str, repo: &str, account: &str, now_ms: i64) -> Option<TicketSnapshot> {
    if v.get("pull_request").is_some_and(|p| !p.is_null()) {
        return None;
    }
    let number = v["number"].as_u64()?;
    let reference = TicketRef::github(owner, repo, number)?;
    let title = v["title"].as_str()?.to_string();
    let body = v["body"].as_str().unwrap_or_default().to_string();
    let state = v["state"].as_str().unwrap_or_default().to_string();
    let updated_at = v["updated_at"].as_str().unwrap_or_default().to_string();
    let url = format!("https://{GITHUB_HOST}/{owner}/{repo}/issues/{number}");
    // Une URL annoncée qui ne désigne pas cette issue n'est pas reprise.
    if !v["html_url"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(&url)) {
        return None;
    }
    Some(TicketSnapshot {
        revision: ticket_revision(&updated_at, &state, &title, &body),
        reference,
        account: account.to_string(),
        title,
        body,
        url,
        state,
        updated_at,
        observed_at_ms: now_ms,
    })
}

/// Les issues ouvertes de `owner/repo`, page par page jusqu'à [`MAX_PAGES`].
pub async fn list_github(runner: &dyn TicketRunner, tools: &GhTools, owner: &str, repo: &str, now_ms: i64) -> Result<TicketPage, TicketFailure> {
    if TicketRef::github(owner, repo, 1).is_none() {
        return Err(TicketFailure::Forbidden(tr("Invalid GitHub repository name", "Nom de dépôt GitHub invalide").into()));
    }
    let (account, viewer) = github_reader(runner, tools).await?;
    let mut page = TicketPage { account: account.clone(), ..TicketPage::default() };
    for n in 1..=MAX_PAGES {
        let endpoint = format!("repos/{owner}/{repo}/issues?state=open&per_page={PER_PAGE}&page={n}");
        let list = gh_get(runner, tools, &endpoint).await?;
        let Some(items) = list.as_array() else {
            return Err(TicketFailure::Unavailable(tr("gh: unexpected issue list", "gh : liste d’issues inattendue").into()));
        };
        for issue in items.iter().filter(|v| v["pull_request"].is_null()) {
            let item = github_snapshot(issue, owner, repo, &account, now_ms).ok_or_else(malformed)?;
            let identity = viewer.zip(issue["id"].as_u64()).filter(|(_, id)| *id > 0 && item.state == "open")
                .map(|(viewer, issue)| GithubIdentity { viewer, issue });
            if page.items.iter().any(|existing| existing.reference == item.reference) {
                if page.github.get(&item.reference) != identity.as_ref() {
                    return Err(malformed());
                }
                continue;
            }
            if let Some(identity) = identity {
                page.github.insert(item.reference.clone(), identity);
            }
            page.items.push(item);
        }
        if (items.len() as u32) < PER_PAGE {
            break;
        }
        page.truncated = n == MAX_PAGES;
    }
    if github_reader(runner, tools).await? != (account, viewer) {
        return Err(account_changed());
    }
    Ok(page)
}

fn account_changed() -> TicketFailure {
    TicketFailure::Forbidden(tr(
        "The account changed during the read. Reload the tickets.",
        "Le compte a changé pendant la lecture. Recharge les tickets.",
    ).into())
}

fn malformed() -> TicketFailure {
    TicketFailure::Unavailable(tr("Incomplete or unexpected ticket response", "Réponse incomplète ou inattendue du service de tickets").into())
}

/// Relit une issue précise avec le compte actif.
pub async fn read_github(runner: &dyn TicketRunner, tools: &GhTools, reference: &TicketRef, now_ms: i64) -> Result<TicketSnapshot, TicketFailure> {
    if reference.provider != TicketProvider::Github || TicketRef::github(&reference.org, &reference.scope, reference.number).as_ref() != Some(reference) {
        return Err(TicketFailure::Forbidden(tr("Not a GitHub issue", "Pas une issue GitHub").into()));
    }
    let reader = github_reader(runner, tools).await?;
    let endpoint = format!("repos/{}/{}/issues/{}", reference.org, reference.scope, reference.number);
    let v = gh_get(runner, tools, &endpoint).await?;
    if github_reader(runner, tools).await? != reader {
        return Err(account_changed());
    }
    match github_snapshot(&v, &reference.org, &reference.scope, &reader.0, now_ms) {
        Some(s) if s.reference.same(reference) => Ok(s),
        // Devenue une pull request, ou une réponse qui ne désigne pas ce ticket.
        _ => Err(TicketFailure::NotFound),
    }
}

// ---------- Linear (GraphQL constant, lecture seule) ----------

const LINEAR_VIEWER: &str = "query InserViewer { viewer { id } organization { urlKey } }";
const LINEAR_TEAM_ISSUES: &str = "query InserTeamIssues($team: String!, $first: Int!, $after: String) { \
issues(first: $first, after: $after, filter: { team: { key: { eq: $team } }, state: { type: { nin: [\"completed\", \"canceled\"] } } }) { \
nodes { id identifier number title description url updatedAt state { name } team { key } } pageInfo { hasNextPage endCursor } } }";
const LINEAR_ISSUE: &str = "query InserIssue($id: String!) { \
issue(id: $id) { id identifier number title description url updatedAt state { name } team { key } } }";

/// Les seules opérations Linear : des lectures constantes, variables typées.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinearQuery {
    Viewer,
    TeamIssues { team: String, first: u32, after: Option<String> },
    Issue { id: String },
}

impl LinearQuery {
    /// Le document GraphQL, toujours une constante de lecture.
    pub fn document(&self) -> &'static str {
        match self {
            Self::Viewer => LINEAR_VIEWER,
            Self::TeamIssues { .. } => LINEAR_TEAM_ISSUES,
            Self::Issue { .. } => LINEAR_ISSUE,
        }
    }

    pub fn variables(&self) -> Value {
        match self {
            Self::Viewer => json!({}),
            Self::TeamIssues { team, first, after } => json!({ "team": team, "first": first, "after": after }),
            Self::Issue { id } => json!({ "id": id }),
        }
    }

    /// Le corps de requête complet, à poster tel quel par un transport.
    pub fn body(&self) -> Value {
        json!({ "query": self.document(), "variables": self.variables() })
    }
}

/// Le transport Linear : il reçoit une opération constante et rend la réponse `data`. Un
/// transport réel tient l'autorisation hors d'inser ; il ne doit jamais rendre ni journaliser
/// de jeton.
#[async_trait]
pub trait LinearTransport: Send + Sync {
    async fn query(&self, query: &LinearQuery) -> Result<Value, TicketFailure>;
}

/// Aucun accès Linear autorisé : chaque lecture dit l'indisponibilité et le raccord attendu.
pub struct NoLinearAccess;

/// Le message d'indisponibilité Linear, avec le point de raccord.
pub fn linear_unavailable() -> String {
    tr(
        "Linear is not connected. Configure a private file of read-only headers via INSER_LINEAR_READ_HEADERS.",
        "Linear n’est pas connecté. Configure un fichier privé d’en-têtes de lecture via INSER_LINEAR_READ_HEADERS.",
    )
    .into()
}

#[async_trait]
impl LinearTransport for NoLinearAccess {
    async fn query(&self, _: &LinearQuery) -> Result<Value, TicketFailure> {
        Err(TicketFailure::Unavailable(linear_unavailable()))
    }
}

/// Le transport de recette, seulement sous `automation` et déclencheur explicite.
pub fn linear_demo() -> Option<Box<dyn LinearTransport>> {
    #[cfg(feature = "automation")]
    if demo_requested() {
        return Some(Box::new(fixture::FixtureLinear::default()));
    }
    None
}

/// Le compte et l'espace Linear du transport.
pub async fn linear_account(transport: &dyn LinearTransport) -> Result<(String, String), TicketFailure> {
    let data = transport.query(&LinearQuery::Viewer).await?;
    let account = data["viewer"]["id"].as_str().filter(|s| !s.is_empty());
    let org = data["organization"]["urlKey"].as_str().filter(|s| slug_ok(s));
    match (account, org) {
        (Some(a), Some(o)) => Ok((a.to_string(), o.to_string())),
        _ => Err(TicketFailure::Unavailable(tr("Linear: could not read the account", "Linear : compte illisible").into())),
    }
}

fn linear_snapshot(v: &Value, org: &str, account: &str, now_ms: i64) -> Option<TicketSnapshot> {
    let team = v["team"]["key"].as_str()?;
    let number = v["number"].as_u64()?;
    let reference = TicketRef::linear(org, team, number, v["id"].as_str()?)?;
    if v["identifier"].as_str().is_some_and(|i| i != reference.label()) {
        return None;
    }
    let title = v["title"].as_str()?.to_string();
    let body = v["description"].as_str().unwrap_or_default().to_string();
    let state = v["state"]["name"].as_str().unwrap_or_default().to_string();
    let updated_at = v["updatedAt"].as_str().unwrap_or_default().to_string();
    let url = v["url"].as_str().filter(|u| u.starts_with("https://linear.app/")).unwrap_or_default().to_string();
    Some(TicketSnapshot {
        revision: ticket_revision(&updated_at, &state, &title, &body),
        reference,
        account: account.to_string(),
        title,
        body,
        url,
        state,
        updated_at,
        observed_at_ms: now_ms,
    })
}

/// Les tickets ouverts de l'équipe `team`, page par page jusqu'à [`MAX_PAGES`].
pub async fn list_linear(transport: &dyn LinearTransport, team: &str, now_ms: i64) -> Result<TicketPage, TicketFailure> {
    if !slug_ok(team) {
        return Err(TicketFailure::Forbidden(tr("Invalid Linear team key", "Clé d’équipe Linear invalide").into()));
    }
    let (account, org) = linear_account(transport).await?;
    let mut page = TicketPage { account: account.clone(), ..TicketPage::default() };
    let mut after: Option<String> = None;
    for n in 1..=MAX_PAGES {
        let data = transport.query(&LinearQuery::TeamIssues { team: team.to_string(), first: PER_PAGE, after: after.clone() }).await?;
        let issues = &data["issues"];
        let Some(nodes) = issues["nodes"].as_array() else {
            return Err(TicketFailure::Unavailable(tr("Linear: unexpected issue list", "Linear : liste de tickets inattendue").into()));
        };
        for node in nodes {
            let item = linear_snapshot(node, &org, &account, now_ms).ok_or_else(malformed)?;
            if !item.reference.scope.eq_ignore_ascii_case(team) {
                return Err(malformed());
            }
            if !page.items.iter().any(|existing| existing.reference == item.reference) {
                page.items.push(item);
            }
        }
        let info = &issues["pageInfo"];
        if !info["hasNextPage"].as_bool().ok_or_else(malformed)? {
            break;
        }
        let cursor = info["endCursor"].as_str().filter(|c| !c.is_empty() && c.len() <= 4096).ok_or_else(malformed)?;
        if Some(cursor) == after.as_deref() {
            return Err(malformed());
        }
        after = Some(cursor.to_owned());
        page.truncated = n == MAX_PAGES;
    }
    if linear_account(transport).await? != (account, org) {
        return Err(account_changed());
    }
    Ok(page)
}

/// Relit un ticket Linear précis. Un autre espace que celui gardé est un refus.
pub async fn read_linear(transport: &dyn LinearTransport, reference: &TicketRef, now_ms: i64) -> Result<TicketSnapshot, TicketFailure> {
    if reference.provider != TicketProvider::Linear {
        return Err(TicketFailure::Forbidden(tr("Not a Linear ticket", "Pas un ticket Linear").into()));
    }
    let (account, org) = linear_account(transport).await?;
    if !org.eq_ignore_ascii_case(&reference.org) {
        return Err(TicketFailure::Forbidden(tr_format!(
            "This Linear account belongs to {org}, not {}",
            "Ce compte Linear appartient à {org}, pas à {}",
            reference.org
        )));
    }
    let data = transport.query(&LinearQuery::Issue { id: reference.external_id.clone() }).await?;
    if linear_account(transport).await? != (account.clone(), org.clone()) {
        return Err(account_changed());
    }
    if data["issue"].is_null() {
        return Err(TicketFailure::NotFound);
    }
    match linear_snapshot(&data["issue"], &org, &account, now_ms) {
        Some(s) if s.reference.same(reference) => Ok(s),
        _ => Err(TicketFailure::NotFound),
    }
}

/// Relit un ticket chez son fournisseur.
pub async fn read_ticket(
    runner: &dyn TicketRunner,
    tools: Option<&GhTools>,
    linear: &dyn LinearTransport,
    reference: &TicketRef,
    now_ms: i64,
) -> Result<TicketSnapshot, TicketFailure> {
    match reference.provider {
        TicketProvider::Github => match tools {
            Some(tools) => read_github(runner, tools, reference, now_ms).await,
            None => Err(TicketFailure::Unavailable(tr("GitHub reading is not available here", "Lecture GitHub indisponible ici").into())),
        },
        TicketProvider::Linear => read_linear(linear, reference, now_ms).await,
    }
}

// ---------- cache lié au compte ----------

/// Les derniers états lus, par fournisseur, strictement liés au compte qui a lu. Une lecture
/// par un autre compte vide tout ce que le précédent avait gardé pour ce fournisseur.
#[derive(Debug, Clone, Default)]
pub struct TicketCache {
    by_provider: HashMap<TicketProvider, (String, HashMap<String, TicketSnapshot>)>,
}

impl TicketCache {
    /// Garde ce que `account` vient de lire.
    pub fn observe(&mut self, provider: TicketProvider, account: &str, items: &[TicketSnapshot]) {
        let slot = self.by_provider.entry(provider).or_insert_with(|| (account.to_string(), HashMap::new()));
        if slot.0 != account {
            *slot = (account.to_string(), HashMap::new());
        }
        for item in items.iter().filter(|i| i.account == account && i.reference.provider == provider) {
            slot.1.insert(item.reference.key(), item.clone());
        }
    }

    /// Ce que `account` a lu pour ce ticket ; rien pour un autre compte.
    pub fn get(&self, account: &str, reference: &TicketRef) -> Option<&TicketSnapshot> {
        self.by_provider.get(&reference.provider).filter(|(a, _)| a == account).and_then(|(_, m)| m.get(&reference.key()))
    }

    /// Les tickets gardés pour le compte, triés par libellé.
    pub fn listed(&self, provider: TicketProvider, account: &str) -> Vec<&TicketSnapshot> {
        let mut out: Vec<&TicketSnapshot> =
            self.by_provider.get(&provider).filter(|(a, _)| a == account).map(|(_, m)| m.values().collect()).unwrap_or_default();
        out.sort_by_key(|s| (s.reference.org.clone(), s.reference.scope.clone(), s.reference.number));
        out
    }

    /// L'accès a changé (refus, déconnexion) : rien ne reste pour ce fournisseur.
    pub fn forget(&mut self, provider: TicketProvider) {
        self.by_provider.remove(&provider);
    }

    /// Le compte dont le cache garde les lectures.
    pub fn account(&self, provider: TicketProvider) -> Option<&str> {
        self.by_provider.get(&provider).map(|(a, _)| a.as_str())
    }
}
