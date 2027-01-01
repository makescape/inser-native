//! US17 · Le transport GitHub de la fusion en squash ([`GhSquashForge`]).
//!
//! **Lectures** (garde [`read_allowed`], qui reprend [`read_only`] sans l'élargir) :
//! `gh api --method GET --hostname github.com --include` sur `user`, le dépôt (squash permis,
//! suppression de branche après fusion, droits du compte), la PR (tête, base, état, brouillon,
//! fusionnabilité, `mergeable_state`, fusion automatique, auteur, commits), la pointe de la base
//! et sa protection classique, les règles actives de la base (`rules/branches`), le caractère
//! strict des contrôles requis s'il est lisible, les runs GitHub Actions de la tête (un workflow invalide
//! échoue sans contrôle ni statut), le commit fusionné et la branche source ; une
//! seule requête GraphQL constante ([`MERGE_QUERY`]) pour la décision de revue, la file de
//! fusion, la capacité de contournement et les fils non résolus ; les contrôles requis de la tête
//! par la lecture US12 ([`crate::session_panel::pr_ci::read`]). La PR et la base sont relues en
//! fin de lecture : toute dérive pendant la lecture la rend inutilisable.
//!
//! **Écriture** (garde distincte [`merge_only`]) : un seul
//! `gh api --method PUT --hostname github.com --include repos/{o}/{r}/pulls/{n}/merge --input -`,
//! corps `{"sha", "merge_method": "squash", "commit_title", "commit_message"}` construit depuis
//! le consentement, rien d'autre : ni contournement, ni suppression de branche, ni autre méthode.
//! Elle n'est accessible que par [`SquashForge::merge_consented`], qui exige un profil réel, le
//! lien de la PR dans le profil ([`LinkedPr`]), un consentement intact pour cette portée, un seul
//! envoi à la fois et une garde relue juste avant. Une réponse 200 est rapprochée par relecture ;
//! 403, 404, 405, 409 et 422 sont des refus certains et distincts ; une interruption ou une
//! réponse illisible est « à vérifier » et l'empreinte ne peut plus repartir.
//!
//! **Sous-ensemble sûr** : voie directe seulement. La file de fusion n'est jamais utilisée (aucune
//! voie prouvée ne garantit squash et tête) ; une politique non prouvée ([`Unproven`]) donne un
//! refus motivé. Seule exception : GitHub répond, mot pour mot, que l'offre d'un dépôt privé n'a pas de
//! règles de branche. Aucune ne peut alors s'appliquer, et le récapitulatif le dit. Les contrôles doivent y
//! être verts, ou le dépôt prouvé sans aucune CI.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;

use super::{
    Allowance, Block, Capabilities, ChecksView, ForgeError, ForgeRefusal, ForgeView, Gate, HeadRead, HeadReadError, MergeReply, MergeRequest, Permission, QueueEntry,
    QueueReply, QueueRequest, RemoteState, Requirement, RulesView, STRATEGY, SquashConsent, SquashForge, SquashMessage, SquashPath,
    SquashScope, Unproven, admissibility, clean_text, drift, merge_request, message_configurable,
};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::forge::tr;
use crate::session_panel::pr_ci::{CiHistory, CiStatus, CiTarget, DEADLINE, MAX_BODY, Reply, encode_ref, full_sha, read_with_heads, valid_login};
use crate::session_panel::pr_discussions::Mergeability;
use crate::session_panel::forge::ForgeKind;
use crate::session_panel::pr_link::{ActiveLink, FORGE_HOST, ForgeObservation, ForgeRunner, ForgeTools, LocalForge, ObservedForge, PrRef, read_only, signed_out_reason};
use crate::forge_format as tr_format;

/// La seule requête GraphQL envoyée, en lecture : décision de revue, file de fusion, capacité de
/// contournement et fils non résolus de la PR.
pub const MERGE_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){viewer{login}repository(owner:$owner,name:$name){nameWithOwner pullRequest(number:$number){number headRefOid baseRefName reviewDecision isInMergeQueue isMergeQueueEnabled viewerCanMergeAsAdmin mergeQueueEntry{position headCommit{oid}}reviewThreads(first:100){totalCount nodes{isResolved}}}}}";

/// Ce que ce transport garantit : la tête conditionne la fusion (`sha`), le message se choisit ;
/// la base n'est pas figée et aucune file n'est prise en charge.
pub const CAPABILITIES: Capabilities = Capabilities { conditional_head: true, atomic_base: false, queue_squash_head: false, configurable_message: true };

/// Règles actives sans effet sur une fusion en squash relue par la forge.
const NEUTRAL_RULES: [&str; 5] = ["deletion", "non_fast_forward", "creation", "required_linear_history", "required_signatures"];

// ---------- profil et lien ----------

/// Le profil qui demanderait l'écriture : seul un profil réel peut écrire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeProfile {
    Real,
    /// Harness simulé ou doubles de forge : aucune écriture.
    Simulated,
}

impl ForgeProfile {
    /// Simulé si `INSER_HARNESS=mock` ou si les programmes ne sont pas ceux du PATH.
    pub fn detect_with(tools: &ForgeTools, harness: Option<&str>) -> Self {
        if harness == Some("mock") || (tools.gh.as_str(), tools.git.as_str()) != ("gh", "git") { Self::Simulated } else { Self::Real }
    }

    pub fn detect(tools: &ForgeTools) -> Self {
        Self::detect_with(tools, std::env::var("INSER_HARNESS").ok().as_deref())
    }
}

/// La PR liée dans le profil (US11, lecture fraîche) : la seule qu'une écriture peut viser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedPr {
    pub pr: PrRef,
    pub account: String,
    pub head_owner: Option<String>,
    pub head_ref: String,
}

impl LinkedPr {
    /// Le lien d'une fiche, seulement s'il vient de la lecture en cours.
    pub fn from_active(link: &ActiveLink) -> Option<Self> {
        let snapshot = link.snapshot.as_ref().filter(|_| link.fresh)?;
        if !snapshot.pr.same(&link.pr) || snapshot.head_ref.trim().is_empty() {
            return None;
        }
        Some(Self { pr: link.pr.clone(), account: snapshot.account.clone(), head_owner: snapshot.head_owner.clone(), head_ref: snapshot.head_ref.clone() })
    }
}

// ---------- motifs ----------

/// Rien n'est écrit sans lien de la PR dans le profil.
pub fn unlinked_refusal() -> String {
    tr(
        "This pull request is not linked to the profile for merging. Read it again from the session panel. Nothing was sent.",
        "Cette pull request n’est pas liée au profil pour une fusion. Relis-la depuis la fiche de session. Rien n’a été envoyé.",
    )
    .into()
}

pub fn simulated_refusal() -> String {
    tr("Simulated profile: nothing is sent to GitHub.", "Profil simulé : rien n’est envoyé à GitHub.").into()
}

fn link_mismatch() -> String {
    tr(
        "The pull request no longer matches the one linked in the profile (repository, account or source branch). Nothing was sent.",
        "La pull request ne correspond plus à celle liée dans le profil (dépôt, compte ou branche source). Rien n’a été envoyé.",
    )
    .into()
}

fn needs_consent() -> String {
    tr(
        "A merge needs the confirmed summary. Nothing was sent.",
        "Une fusion exige le récapitulatif confirmé. Rien n’a été envoyé.",
    )
    .into()
}

fn queue_refusal() -> String {
    tr(
        "Inser cannot ask GitHub’s merge queue to squash exactly this head. Use the queue on GitHub. Nothing was sent.",
        "Inser ne peut pas demander à la file de fusion de GitHub de squasher exactement cette tête. Utilise la file sur GitHub. Rien n’a été envoyé.",
    )
    .into()
}

fn unexpected() -> ForgeError {
    ForgeError::Unavailable(tr("gh: unexpected response for the merge", "gh : réponse inattendue pour la fusion").into())
}

fn other_pull() -> String {
    tr(
        "GitHub answered for another pull request than this summary",
        "GitHub a répondu pour une autre pull request que ce récapitulatif",
    )
    .into()
}

/// La forge a répondu : dire « illisible » ferait chercher une panne.
fn changed_during_read() -> ForgeError {
    ForgeError::Unsupported(tr(
        "The pull request changed while it was being read. Read it again.",
        "La pull request a changé pendant la lecture. Relis-la.",
    )
    .into())
}

fn gh_missing() -> String {
    tr(
        "gh not found. Install GitHub CLI (gh) to merge from Inser",
        "gh introuvable : installe GitHub CLI (gh) pour fusionner depuis Inser",
    )
    .into()
}

fn limit_reason() -> String {
    tr("GitHub limit reached. Nothing was merged.", "Limite GitHub atteinte. Rien n’a été fusionné.").into()
}

// ---------- gardes ----------

fn gh_request(tools: &ForgeTools, args: Vec<String>) -> ExecRequest {
    let mut request = ExecRequest::new(tools.gh.clone(), std::env::temp_dir()).args(args);
    request.env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    request.timeout = Some(DEADLINE);
    request
}

fn graphql_args(pr: &PrRef) -> Vec<String> {
    vec![
        "api".into(),
        "graphql".into(),
        "--hostname".into(),
        FORGE_HOST.into(),
        "--include".into(),
        "-f".into(),
        format!("query={MERGE_QUERY}"),
        "-f".into(),
        format!("owner={}", pr.owner),
        "-f".into(),
        format!("name={}", pr.repo),
        "-F".into(),
        format!("number={}", pr.number),
    ]
}

/// Les lectures de ce transport : celles de [`read_only`] par `gh`, plus la seule requête
/// GraphQL [`MERGE_QUERY`] aux variables validées ; jamais d'entrée standard.
pub fn read_allowed(tools: &ForgeTools, request: &ExecRequest) -> Result<(), String> {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let graphql = match args.as_slice() {
        ["api", "graphql", "--hostname", host, "--include", "-f", query, "-f", owner, "-f", name, "-F", number] => {
            let vars = match (owner.strip_prefix("owner="), name.strip_prefix("name="), number.strip_prefix("number=")) {
                (Some(o), Some(r), Some(n)) => n
                    .parse::<u64>()
                    .ok()
                    .and_then(|num| PrRef::github(o, r, num))
                    .is_some_and(|pr| pr.owner == o && pr.repo == r && pr.number.to_string() == n),
                _ => false,
            };
            *host == FORGE_HOST && query.strip_prefix("query=") == Some(MERGE_QUERY) && vars
        }
        _ => false,
    };
    let ok = request.program == tools.gh && request.stdin.is_none() && (graphql || read_only(tools, request).is_ok());
    if ok {
        Ok(())
    } else {
        Err(tr("Refused: this merge summary only reads from GitHub", "Refusé : ce récapitulatif de fusion ne fait que lire GitHub").into())
    }
}

/// Les arguments de l'unique écriture.
pub fn merge_args(pr: &PrRef) -> Vec<String> {
    vec![
        "api".into(),
        "--method".into(),
        "PUT".into(),
        "--hostname".into(),
        FORGE_HOST.into(),
        "--include".into(),
        format!("repos/{}/{}/pulls/{}/merge", pr.owner, pr.repo, pr.number),
        "--input".into(),
        "-".into(),
    ]
}

#[derive(Serialize)]
struct MergeBody<'a> {
    sha: &'a str,
    merge_method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_message: Option<&'a str>,
}

/// Le corps exact de l'écriture : tête relue, squash, message s'il est configurable. La base
/// attendue n'a pas de champ dans l'API de GitHub : elle est vérifiée par la garde relue.
pub fn merge_body(request: &MergeRequest) -> Vec<u8> {
    serde_json::to_vec(&MergeBody {
        sha: &request.expected_head_sha,
        merge_method: request.merge_method,
        commit_title: request.commit_title.as_deref(),
        commit_message: request.commit_message.as_deref(),
    })
    .unwrap_or_default()
}

/// La garde de l'écriture, distincte de celle des lectures : seule la fusion en squash de
/// `expected`, avec exactement ses arguments et son corps, peut partir.
pub fn merge_only(tools: &ForgeTools, request: &ExecRequest, expected: &MergeRequest) -> Result<(), String> {
    let pr = &expected.pr;
    let ok = request.program == tools.gh
        && pr.kind() == ForgeKind::GitHub
        && pr.is_valid()
        && expected.merge_method == STRATEGY
        && full_sha(&expected.expected_head_sha)
        && request.args == merge_args(pr)
        && request.stdin.as_deref() == Some(merge_body(expected).as_slice())
        && read_only(tools, request).is_err();
    if ok {
        Ok(())
    } else {
        Err(tr(
            "Refused: only the confirmed squash merge of this pull request can be sent",
            "Refusé : seule la fusion en squash confirmée de cette pull request peut partir",
        )
        .into())
    }
}

// ---------- lectures ----------

#[derive(Debug)]
enum Fail {
    NotFound,
    Forbidden(String),
    /// L'offre du dépôt n'a pas de règles de branche.
    Plan,
    Unavailable(String),
}

impl From<Fail> for ForgeError {
    fn from(f: Fail) -> Self {
        match f {
            Fail::NotFound => ForgeError::Unavailable(tr("GitHub did not find this pull request", "GitHub ne trouve pas cette pull request").into()),
            Fail::Forbidden(e) => ForgeError::Forbidden(e),
            Fail::Plan => ForgeError::Forbidden(read_refused()),
            Fail::Unavailable(e) => ForgeError::Unavailable(e),
        }
    }
}

fn http_status(out: &ExecOutput) -> Option<u16> {
    let err = out.stderr_text().to_ascii_lowercase();
    let at = err.find("(http ")? + 6;
    err.get(at..at + 3)?.parse().ok()
}

fn limited(reply: &Reply, status: Option<u16>, out: &ExecOutput) -> bool {
    status == Some(429)
        || (status == Some(403) && (reply.header("retry-after").is_some() || reply.header("x-ratelimit-remaining") == Some("0")))
        || out.stderr_text().to_ascii_lowercase().contains("rate limit")
}

/// US66 · L'attente après un refus de quota sans échéance : GitHub demande au moins une minute.
pub const LIMIT_WAIT_MS: u64 = 60_000;

fn get_args(endpoint: &str) -> Vec<String> {
    ["api", "--method", "GET", "--hostname", FORGE_HOST, "--include", endpoint].map(String::from).to_vec()
}

struct Gh<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
}

impl Gh<'_> {
    async fn call(&self, args: Vec<String>) -> Result<Value, Fail> {
        let (out, reply) = self.send(args).await?;
        judge(&out, &reply)
    }

    /// Une lecture partie et sa réponse découpée, pas encore jugée.
    async fn send(&self, args: Vec<String>) -> Result<(ExecOutput, Reply), Fail> {
        let request = gh_request(self.tools, args);
        // Le contrôle reste actif quel que soit le lanceur.
        read_allowed(self.tools, &request).map_err(Fail::Forbidden)?;
        let out = match self.runner.exec(&request).await {
            Ok(out) => out,
            Err(BackendError::ProgramNotFound(_)) => return Err(Fail::Unavailable(gh_missing())),
            Err(_) => return Err(Fail::Unavailable(tr("gh could not start", "gh n’a pas pu démarrer").into())),
        };
        if out.timed_out || out.cancelled {
            return Err(Fail::Unavailable(tr_format!("GitHub did not respond within {} s", "GitHub n’a pas répondu en {} s", DEADLINE.as_secs())));
        }
        if out.stdout.len() > MAX_BODY {
            return Err(Fail::Unavailable(tr("GitHub response too large", "Réponse de GitHub trop grande").into()));
        }
        let reply = Reply::parse(&out.stdout);
        Ok((out, reply))
    }

    async fn get(&self, endpoint: &str) -> Result<Value, Fail> {
        self.call(get_args(endpoint)).await
    }

    async fn graphql(&self, pr: &PrRef) -> Result<Value, Fail> {
        let v = self.call(graphql_args(pr)).await?;
        if v.get("errors").is_some_and(|e| !e.is_null()) || !v["data"].is_object() {
            return Err(Fail::Unavailable(tr("GitHub could not describe the merge requirements", "GitHub n’a pas pu décrire les exigences de fusion").into()));
        }
        Ok(v["data"].clone())
    }
}

fn read_refused() -> String {
    tr("GitHub refused this read to the account", "GitHub refuse cette lecture au compte").into()
}

/// Ce que GitHub répond, mot pour mot, à un dépôt privé sans offre payante. Tout autre 403 reste un refus.
const NO_PLAN: &str = "Upgrade to GitHub Pro or make this repository public to enable this feature.";

fn plan_without_rules(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).is_ok_and(|v| v["message"] == NO_PLAN)
}

/// Le jugement d'une réponse de lecture : quota, statut HTTP, code de sortie, puis le corps JSON.
fn judge(out: &ExecOutput, reply: &Reply) -> Result<Value, Fail> {
    let status = reply.status.or_else(|| http_status(out));
    if limited(reply, status, out) {
        return Err(Fail::Unavailable(tr("GitHub read limit reached", "Limite de lecture GitHub atteinte").into()));
    }
    match status {
        Some(404 | 410) => return Err(Fail::NotFound),
        Some(401) => return Err(Fail::Forbidden(signed_out_reason())),
        Some(403) if plan_without_rules(&reply.body) => return Err(Fail::Plan),
        Some(403) => return Err(Fail::Forbidden(read_refused())),
        Some(code) if !(200..300).contains(&code) => return Err(Fail::Unavailable(tr_format!("gh: HTTP {code}", "gh : HTTP {code}"))),
        _ => {}
    }
    if !out.success() {
        let err = out.stderr_text().to_ascii_lowercase();
        return Err(if err.contains("not found") {
            Fail::NotFound
        } else if err.contains("gh auth login") || err.contains("bad credentials") {
            Fail::Forbidden(signed_out_reason())
        } else if err.contains("error connecting") {
            Fail::Unavailable(tr("connection to api.github.com failed", "connexion à api.github.com impossible").into())
        } else {
            Fail::Unavailable(match out.code {
                Some(code) => tr_format!("gh: exit code {code}", "gh : code {code}"),
                None => tr("gh: no response", "gh : aucune réponse").into(),
            })
        });
    }
    serde_json::from_slice(&reply.body).map_err(|_| Fail::Unavailable(tr("gh: could not read the response", "gh : réponse illisible").into()))
}

/// Un compte GitHub (`kev`, `renovate[bot]`).
fn valid_author(login: &str) -> bool {
    valid_login(login.strip_suffix("[bot]").unwrap_or(login))
}

fn sha_of(v: &Value) -> Option<String> {
    v.as_str().filter(|s| full_sha(s)).map(str::to_ascii_lowercase)
}

/// Un mot d'état de GitHub (`clean`, `blocked`…).
fn word(v: &Value) -> Option<String> {
    v.as_str().filter(|w| !w.is_empty() && w.len() <= 32 && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).map(str::to_ascii_lowercase)
}

/// La PR relue.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pull {
    open: bool,
    merged: bool,
    merge_commit: Option<String>,
    draft: bool,
    head_sha: String,
    head_ref: String,
    /// Le dépôt de la source ; `None` : fork supprimé.
    head_repo: Option<(String, String)>,
    base_ref: String,
    commits: u32,
    mergeable: Mergeability,
    merge_state: Option<String>,
    auto_merge: bool,
    title: String,
    body: String,
}

fn parse_pull(v: &Value, pr: &PrRef) -> Option<Pull> {
    let base = &v["base"];
    let read = PrRef::github(base["repo"]["owner"]["login"].as_str()?, base["repo"]["name"].as_str()?, v["number"].as_u64()?)?;
    if !read.same(pr) {
        return None;
    }
    // L'auteur est relu et doit être un compte valide.
    v["user"]["login"].as_str().filter(|l| valid_author(l))?;
    let merged = v["merged"].as_bool() == Some(true) || v["merged_at"].is_string();
    let open = match (v["state"].as_str()?, merged) {
        ("open", false) => true,
        ("closed", _) => false,
        _ => return None,
    };
    let head_repo = match (v["head"]["repo"]["owner"]["login"].as_str(), v["head"]["repo"]["name"].as_str()) {
        (Some(o), Some(r)) if PrRef::github(o, r, 1).is_some() => Some((o.to_string(), r.to_string())),
        _ => None,
    };
    let text = |v: &Value| v.as_str().filter(|r| !r.trim().is_empty()).map(str::to_string);
    Some(Pull {
        open,
        merged,
        merge_commit: sha_of(&v["merge_commit_sha"]),
        draft: v["draft"].as_bool()?,
        head_sha: sha_of(&v["head"]["sha"])?,
        head_ref: text(&v["head"]["ref"])?,
        head_repo,
        base_ref: text(&base["ref"])?,
        commits: u32::try_from(v["commits"].as_u64()?).ok()?,
        mergeable: match &v["mergeable"] {
            Value::Bool(true) => Mergeability::Mergeable,
            Value::Bool(false) => Mergeability::Conflicting,
            _ => Mergeability::Unknown,
        },
        merge_state: word(&v["mergeable_state"]),
        auto_merge: !v["auto_merge"].is_null(),
        title: v["title"].as_str().unwrap_or_default().to_string(),
        body: v["body"].as_str().unwrap_or_default().to_string(),
    })
}

/// US66 · La relecture légère de la PR (`repos/{o}/{r}/pulls/{n}`) : son identité d'abord (dépôt
/// de la base et numéro), puis sa tête, ses branches et son état. Une autre PR est un refus
/// distinct d'une réponse incomplète.
fn parse_head(v: &Value, pr: &PrRef) -> Result<HeadRead, ForgeError> {
    let base = &v["base"];
    let read = match (base["repo"]["owner"]["login"].as_str(), base["repo"]["name"].as_str(), v["number"].as_u64()) {
        (Some(owner), Some(name), Some(number)) => PrRef::github(owner, name, number),
        _ => None,
    };
    if !read.is_some_and(|read| read.same(pr)) {
        return Err(ForgeError::Unavailable(other_pull()));
    }
    let text = |v: &Value| v.as_str().filter(|r| !r.trim().is_empty()).map(str::to_string);
    let merged = v["merged"].as_bool() == Some(true) || v["merged_at"].is_string();
    let open = match v["state"].as_str() {
        Some("open") => !merged,
        Some("closed") => false,
        _ => return Err(unexpected()),
    };
    Ok(HeadRead {
        head_sha: sha_of(&v["head"]["sha"]).ok_or_else(unexpected)?,
        head_ref: text(&v["head"]["ref"]).ok_or_else(unexpected)?,
        base_ref: text(&base["ref"]).ok_or_else(unexpected)?,
        open,
        draft: v["draft"].as_bool().ok_or_else(unexpected)?,
        wait_ms: None,
    })
}

/// Les réglages du dépôt et les droits du compte.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Repo {
    allow_squash: Option<bool>,
    delete_on_merge: Option<bool>,
    blank_message: bool,
    /// `(admin, maintain, push)` ; `None` : illisibles.
    perms: Option<(bool, bool, bool)>,
}

fn parse_repo(v: &Value, pr: &PrRef) -> Option<Repo> {
    if !v["full_name"].as_str()?.eq_ignore_ascii_case(&format!("{}/{}", pr.owner, pr.repo)) {
        return None;
    }
    let p = &v["permissions"];
    Some(Repo {
        allow_squash: v["allow_squash_merge"].as_bool(),
        delete_on_merge: v["delete_branch_on_merge"].as_bool(),
        blank_message: v["squash_merge_commit_message"].as_str() == Some("BLANK"),
        perms: match (p["admin"].as_bool(), p["push"].as_bool()) {
            (Some(admin), Some(push)) => Some((admin, p["maintain"].as_bool().unwrap_or(false), push)),
            _ => None,
        },
    })
}

/// La base : sa pointe et sa protection classique.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Branch {
    tip: String,
    protected: bool,
    /// Des contrôles requis classiques s'appliquent (leur caractère strict est à lire à part).
    checks_enforced: bool,
}

fn parse_branch(v: &Value, name: &str) -> Option<Branch> {
    if v["name"].as_str()? != name {
        return None;
    }
    let protected = v["protected"].as_bool()?;
    let protection = &v["protection"];
    let checks_enforced = protected
        && match &protection["required_status_checks"] {
            // Protection absente de la réponse : rien ne prouve l'absence de contrôles requis.
            Value::Null => !protection.is_object(),
            required => required["enforcement_level"].as_str() != Some("off"),
        };
    Some(Branch { tip: sha_of(&v["commit"]["sha"])?, protected, checks_enforced })
}

/// Ce que les règles actives de la base imposent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RulePolicy {
    squash_forbidden: bool,
    reviews: bool,
    threads: bool,
    strict: bool,
    strict_unknown: bool,
    queue: bool,
    unknown: Vec<String>,
}

fn rule_policy(rules: &[Value]) -> RulePolicy {
    let mut p = RulePolicy::default();
    let unknown = |p: &mut RulePolicy, name: &str| {
        if !p.unknown.iter().any(|u| u == name) {
            p.unknown.push(name.to_string());
        }
    };
    for rule in rules {
        let kind = rule["type"].as_str().filter(|t| !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        let Some(kind) = kind else {
            unknown(&mut p, "unreadable_rule");
            continue;
        };
        let params = &rule["parameters"];
        match kind {
            k if NEUTRAL_RULES.contains(&k) => {}
            "pull_request" => {
                match (
                    params["required_approving_review_count"].as_u64(),
                    params["require_code_owner_review"].as_bool(),
                    params["require_last_push_approval"].as_bool(),
                    params["required_review_thread_resolution"].as_bool(),
                ) {
                    (Some(count), Some(owners), Some(last), Some(threads)) => {
                        p.reviews |= count > 0 || owners || last;
                        p.threads |= threads;
                    }
                    _ => unknown(&mut p, kind),
                }
                match params.get("allowed_merge_methods") {
                    None | Some(Value::Null) => {}
                    Some(Value::Array(methods)) if methods.iter().all(Value::is_string) => {
                        p.squash_forbidden |= !methods.iter().any(|m| m.as_str() == Some(STRATEGY));
                    }
                    Some(_) => unknown(&mut p, kind),
                }
            }
            "required_status_checks" => match params["strict_required_status_checks_policy"].as_bool() {
                Some(strict) => p.strict |= strict,
                None => p.strict_unknown = true,
            },
            "merge_queue" => p.queue = true,
            other => unknown(&mut p, other),
        }
    }
    p
}

/// Ce que la requête GraphQL dit de la PR.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Gql {
    viewer: String,
    head: String,
    base_ref: String,
    /// `None` : aucune revue exigée selon GitHub.
    decision: Option<String>,
    queue_enabled: bool,
    entry: Option<QueueEntry>,
    admin_merge: bool,
    /// Fils non résolus ; `None` : liste incomplète.
    unresolved: Option<u64>,
}

fn parse_gql(d: &Value, pr: &PrRef) -> Option<Gql> {
    let repo = &d["repository"];
    if !repo["nameWithOwner"].as_str()?.eq_ignore_ascii_case(&format!("{}/{}", pr.owner, pr.repo)) {
        return None;
    }
    let p = &repo["pullRequest"];
    if p["number"].as_u64()? != pr.number {
        return None;
    }
    let in_queue = p["isInMergeQueue"].as_bool()?;
    let entry = &p["mergeQueueEntry"];
    let threads = &p["reviewThreads"];
    let total = threads["totalCount"].as_u64()?;
    let nodes = threads["nodes"].as_array()?;
    Some(Gql {
        viewer: d["viewer"]["login"].as_str().filter(|l| valid_login(l))?.to_string(),
        head: sha_of(&p["headRefOid"])?,
        base_ref: p["baseRefName"].as_str()?.to_string(),
        decision: match &p["reviewDecision"] {
            Value::Null => None,
            other => Some(word(other)?.to_ascii_uppercase()),
        },
        queue_enabled: p["isMergeQueueEnabled"].as_bool()?,
        entry: in_queue.then(|| QueueEntry {
            head_sha: sha_of(&entry["headCommit"]["oid"]).unwrap_or_default(),
            position: entry["position"].as_u64().and_then(|n| u32::try_from(n).ok()),
        }),
        admin_merge: p["viewerCanMergeAsAdmin"].as_bool()?,
        unresolved: (nodes.len() as u64 >= total).then(|| nodes.iter().filter(|n| n["isResolved"].as_bool() != Some(true)).count() as u64),
    })
}

/// Tout ce qu'une lecture a relu, avant agrégation.
struct Reads {
    account: String,
    repo: Repo,
    repo_raw: Value,
    pull: Pull,
    branch: Branch,
    branch_raw: Value,
    /// `None` : règles illisibles ou tronquées.
    rules: Option<Vec<Value>>,
    /// L'offre du dépôt n'a pas de règles, et sa protection classique lue dit la même chose.
    no_rules: bool,
    /// Caractère strict des contrôles requis classiques ; `None` : illisible.
    strict_detail: Option<bool>,
    /// Ce que disent les workflows GitHub Actions de la tête.
    workflows: Vec<Unproven>,
    gql: Gql,
}

fn review_gate(required: Requirement, decision: Option<&str>) -> Gate {
    match decision {
        Some("APPROVED") => Gate::Satisfied,
        Some("CHANGES_REQUESTED") => Gate::Blocked,
        Some("REVIEW_REQUIRED") => Gate::Pending,
        Some(_) => Gate::Unknown,
        None if required == Requirement::Required => Gate::Unknown,
        None => Gate::Satisfied,
    }
}

fn thread_gate(required: Requirement, unresolved: Option<u64>, server_ready: bool) -> Gate {
    match (required, unresolved) {
        (Requirement::NotRequired, _) | (_, Some(0)) => Gate::Satisfied,
        (Requirement::Required, Some(_)) => Gate::Blocked,
        (Requirement::Required, None) => Gate::Unknown,
        (Requirement::Unknown, _) if server_ready => Gate::Satisfied,
        (Requirement::Unknown, _) => Gate::Unknown,
    }
}

/// La révision des règles : empreinte des réglages, de la protection, des règles et de la file.
fn rules_revision(r: &Reads) -> String {
    let mut fields = serde_json::json!([
        r.repo_raw.get("allow_squash_merge"),
        r.repo_raw.get("delete_branch_on_merge"),
        r.repo_raw.get("squash_merge_commit_message"),
        r.branch_raw.get("protected"),
        r.branch_raw.get("protection"),
        r.strict_detail,
        r.rules,
        r.gql.queue_enabled,
    ]);
    if let Some(list) = fields.as_array_mut() {
        list.extend(r.no_rules.then(|| "no-rules".into()));
    }
    let bytes = serde_json::to_vec(&fields).unwrap_or_default();
    format!("gh:{}", data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref()))
}

/// La vue de la forge : chaque exigence prouvée, sinon inconnue ou non prouvée.
fn assemble(pr: &PrRef, r: &Reads, state: RemoteState, checks: ChecksView, source_exists: bool) -> ForgeView {
    let pull = &r.pull;
    let rp = r.rules.as_deref().map(rule_policy);
    let readable = rp.is_some();
    let rp = rp.unwrap_or_default();
    let hidden = r.branch.protected || !readable;
    let requirement = |ruled: bool| match (ruled, hidden) {
        (true, _) => Requirement::Required,
        (false, true) => Requirement::Unknown,
        (false, false) => Requirement::NotRequired,
    };
    let no_ci = r.workflows.contains(&Unproven::NoCi);
    // « unstable » : un contrôle facultatif n'est pas vert. Il y en a donc un.
    let server_ready = matches!((pull.merge_state.as_deref(), no_ci), (Some("clean"), _) | (Some("unstable"), false));
    let reviews = review_gate(requirement(rp.reviews), r.gql.decision.as_deref());
    let threads = thread_gate(requirement(rp.threads), r.gql.unresolved, server_ready);
    let squash = match r.repo.allow_squash {
        None => Allowance::Unknown,
        Some(false) => Allowance::Forbidden,
        Some(true) if rp.squash_forbidden => Allowance::Forbidden,
        Some(true) if !readable => Allowance::Unknown,
        Some(true) => Allowance::Allowed,
    };
    let queue = match (r.gql.queue_enabled, rp.queue || !readable) {
        (true, _) => Requirement::Required,
        (false, true) => Requirement::Unknown,
        (false, false) => Requirement::NotRequired,
    };
    let blocked = pull.merge_state.as_deref() == Some("blocked");
    let permission = match r.repo.perms {
        None => Permission::Unknown,
        Some((admin, maintain, push)) if admin || maintain || push => {
            if blocked && r.gql.admin_merge { Permission::BypassOnly } else { Permission::Allowed }
        }
        Some(_) => Permission::Denied,
    };
    let mut unknown = rp.unknown.clone();
    let mut mark = |u: Unproven| unknown.push(u.marker());
    if !readable {
        mark(Unproven::RulesUnreadable);
    }
    if r.no_rules {
        mark(Unproven::PlanWithoutRules);
    }
    r.workflows.iter().cloned().for_each(&mut mark);
    let classic_strict = if r.branch.checks_enforced { r.strict_detail } else { Some(false) };
    if rp.strict || classic_strict == Some(true) {
        mark(Unproven::BaseLock);
    } else if rp.strict_unknown || classic_strict.is_none() || !readable {
        mark(Unproven::BaseLockUnknown);
    }
    let same_repo = pull.head_repo.as_ref().is_some_and(|(o, n)| o.eq_ignore_ascii_case(&pr.owner) && n.eq_ignore_ascii_case(&pr.repo));
    if same_repo {
        match r.repo.delete_on_merge {
            Some(true) => mark(Unproven::SourceDeletion),
            None => mark(Unproven::SourceDeletionUnknown),
            Some(false) => {}
        }
    }
    if pull.auto_merge {
        mark(Unproven::AutoMerge);
    }
    // Une protection prouvée seulement : des règles illisibles bloquent déjà par `RulesUnreadable`,
    // sans supposer un contournement.
    let protected = r.branch.protected || r.rules.as_ref().is_some_and(|l| !l.is_empty());
    let admin = r.repo.perms.is_some_and(|(admin, ..)| admin);
    // GitHub calcule seul l'état de fusion : s'il n'est pas « prêt » alors que tout semble
    // satisfait ici, une exigence non vérifiable manque.
    let explained = reviews != Gate::Satisfied
        || threads != Gate::Satisfied
        || (checks.gate != Gate::Satisfied && !no_ci)
        || pull.mergeable != Mergeability::Mergeable
        || pull.draft
        || permission != Permission::Allowed;
    if pull.open && !server_ready && !explained {
        mark(Unproven::MergeState(pull.merge_state.clone().unwrap_or_else(|| "unknown".into())));
    }
    // GitHub fusionnerait pour un compte qui peut contourner les règles, même si elles ne sont pas
    // remplies. Il ne passe donc que si rien n'est à contourner : GitHub dit la PR prête (il répond
    // « blocked » à un administrateur aussi) et chaque exigence lue ici est remplie. La même
    // lecture est refaite juste avant l'écriture ([`SquashForge::merge_consented`]).
    let met = readable && server_ready && !explained;
    if (admin || r.gql.admin_merge) && protected && permission != Permission::BypassOnly && pull.open && !met {
        mark(Unproven::BypassPossible);
    }
    ForgeView {
        host: FORGE_HOST.into(),
        account: r.account.clone(),
        pr: pr.clone(),
        state,
        draft: pull.draft,
        head_sha: pull.head_sha.clone(),
        head_ref: pull.head_ref.clone(),
        source_exists,
        base_ref: pull.base_ref.clone(),
        base_sha: r.branch.tip.clone(),
        commits: pull.commits,
        mergeable: pull.mergeable,
        reviews,
        threads,
        checks,
        rules: RulesView { revision: rules_revision(r), squash, queue, unknown },
        permission,
        message: SquashMessage {
            title: format!("{} (#{})", pull.title.trim(), pr.number),
            body: if r.repo.blank_message { String::new() } else { pull.body.clone() },
            configurable: true,
        },
        queue: r.gql.entry.clone(),
        lab: None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Les contrôles requis de la tête, par la lecture US12 : verts seulement si la lecture est
/// fraîche, complète, aux règles connues et portant sur cette tête. `no_rules` : aucun ne peut être
/// requis, mais chaque contrôle présent garde son effet, un échec bloque et une attente retient. Rend aussi les
/// liens des contrôles lus, et s'il est prouvé qu'il n'y en a aucun.
async fn ci_checks(runner: &dyn ForgeRunner, tools: &ForgeTools, pr: &PrRef, account: &str, head: &str, no_rules: bool) -> (ChecksView, Vec<String>, bool) {
    let unknown = (ChecksView { gate: Gate::Unknown, tested_sha: None }, Vec::new(), false);
    let Ok(target) = CiTarget::new(pr, account, head) else {
        return unknown;
    };
    let reading = read_with_heads(runner, tools, &target, 1, now_ms(), &|sha| runner.observed_head(pr, account, sha)).await;
    if let crate::session_panel::pr_ci::CiOutcome::AccountChanged(who) = &reading.outcome {
        runner.observed_account(who);
    }
    let mut history = CiHistory::new(target);
    history.apply(&reading);
    let summary = history.summary();
    let whole = history.status == CiStatus::Fresh && summary.complete;
    let pending = summary.pending.iter().any(|c| c.required != Some(false)) || !summary.missing_required.is_empty();
    let gate = if !summary.blocking.is_empty() {
        Gate::Blocked
    } else if pending {
        Gate::Pending
    } else if summary.merge_ready || (no_rules && whole && !summary.passed.is_empty()) {
        Gate::Satisfied
    } else {
        Gate::Unknown
    };
    let links: Vec<String> = history.current().map(|r| r.checks.iter().map(|c| c.url.clone()).collect()).unwrap_or_default();
    let none = whole && links.is_empty();
    (ChecksView { gate, tested_sha: summary.head }, links, none)
}

/// Ce que disent les workflows GitHub Actions de cette tête. Un fichier invalide ou un démarrage en échec donne un run
/// sans tâche, donc sans contrôle ni statut, et GitHub dit la PR prête. Lu pour une fusion seulement, jamais au
/// relevé régulier. `links` : ceux des contrôles lus, un run cité a eu des tâches. `none` : la tête n'a ni contrôle
/// ni statut.
async fn workflows(gh: &Gh<'_>, repo_path: &str, head: &str, links: &[String], none: bool, no_rules: bool) -> Result<Vec<Unproven>, Fail> {
    let unread = if no_rules { Unproven::WorkflowsUnknown } else { Unproven::WorkflowsUnread };
    let v = match gh.get(&format!("{repo_path}/actions/runs?head_sha={head}&per_page=100")).await {
        Ok(v) => v,
        Err(Fail::NotFound | Fail::Forbidden(_) | Fail::Plan) => return Ok(vec![unread]),
        Err(f) => return Err(f),
    };
    let runs = v["workflow_runs"].as_array().ok_or_else(|| Fail::Unavailable(tr("gh: could not read the response", "gh : réponse illisible").into()))?;
    // Une seule page : au-delà, un workflow en panne pourrait manquer.
    let mut whole = v["total_count"].as_u64() == Some(runs.len() as u64);
    // Du plus récent au plus ancien : le dernier run de chaque fichier fait foi, pour chaque événement qui le lance.
    let mut last = BTreeMap::new();
    for run in runs {
        let here = run["head_sha"].as_str().is_some_and(|sha| sha.eq_ignore_ascii_case(head));
        let (Some(id), Some(path), true) = (run["id"].as_u64(), run["path"].as_str(), here) else {
            whole = false;
            continue;
        };
        // Tout autre état, connu ou non, attend encore. Un run à approuver se dit « completed » sans avoir rien lancé.
        let over = run["status"] == "completed" && run["conclusion"].as_str().is_some_and(|c| c != "action_required");
        // Deux fichiers peuvent donner le même nom à une tâche. Sans règles, seule la conclusion du run fait foi ; comme
        // pour un contrôle, un run ignoré par ses conditions ne retient rien.
        let broken = if no_rules {
            !matches!(run["conclusion"].as_str(), Some("success" | "neutral" | "skipped"))
        } else {
            matches!(run["conclusion"].as_str(), Some("failure" | "startup_failure"))
                && !links.iter().any(|link| link.contains(&format!("/actions/runs/{id}/")))
        };
        last.entry((path, run["event"].as_str())).or_insert((over, broken));
    }
    let mut out: Vec<Unproven> = last.into_iter().filter_map(|((path, _), (over, broken))| {
        let file = clean_text(path.rsplit('/').next().unwrap_or(path), 100, false);
        match (no_rules, over, broken) {
            (true, false, _) => Some(Unproven::PendingWorkflow(file)),
            (true, true, true) => Some(Unproven::BrokenWorkflow(file)),
            (false, _, true) => Some(Unproven::IdleWorkflow(file)),
            _ => None,
        }
    }).collect();
    out.dedup();
    if !whole {
        out.push(unread);
    } else if no_rules && runs.is_empty() && none {
        // Rien n'a tourné sur la tête : seul un dépôt sans aucun workflow n'a pas de CI.
        out.push(match gh.get(&format!("{repo_path}/actions/workflows?per_page=1")).await {
            Ok(v) => match (v["total_count"].as_u64(), v["workflows"].as_array()) {
                (Some(0), Some(list)) if list.is_empty() => Unproven::NoCi,
                (Some(_), Some(_)) => Unproven::WorkflowsNotRun,
                _ => unread,
            },
            Err(Fail::NotFound | Fail::Forbidden(_) | Fail::Plan) => unread,
            Err(f) => return Err(f),
        });
    }
    Ok(out)
}

// ---------- écriture ----------

/// Le statut d'une réponse d'écriture et son message nettoyé.
fn classify_merge(out: &ExecOutput) -> Result<MergeReply, ForgeError> {
    if out.timed_out || out.cancelled {
        return Err(ForgeError::Lost(tr_format!("no answer within {} s", "aucune réponse en {} s", DEADLINE.as_secs())));
    }
    let reply = Reply::parse(&out.stdout);
    let body: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    let message = body["message"].as_str().map(|m| clean_text(m, 200, false)).unwrap_or_default();
    let lower = message.to_ascii_lowercase();
    let status = reply.status.or_else(|| http_status(out));
    let refused = |r: ForgeRefusal| Ok(MergeReply::Refused(r));
    match status {
        Some(200) => match (body["merged"].as_bool(), sha_of(&body["sha"])) {
            (Some(true), Some(commit)) => Ok(MergeReply::Merged { commit }),
            _ => Err(ForgeError::Lost(tr("unexpected merge answer", "réponse de fusion inattendue").into())),
        },
        _ if limited(&reply, status, out) => refused(ForgeRefusal::Other(limit_reason())),
        Some(401) => Err(ForgeError::Forbidden(signed_out_reason())),
        Some(403) => refused(ForgeRefusal::Forbidden),
        Some(404) => refused(ForgeRefusal::Other(tr(
            "the pull request is not visible to this account",
            "la pull request n’est pas visible pour ce compte",
        )
        .into())),
        Some(405) if lower.contains("squash") => refused(ForgeRefusal::SquashNotAllowed),
        Some(405) if lower.contains("merge queue") => refused(ForgeRefusal::QueueRequired),
        Some(405) if lower.contains("base branch was modified") => refused(ForgeRefusal::BaseMismatch),
        Some(405) => refused(ForgeRefusal::NotMergeable),
        Some(409) => refused(ForgeRefusal::HeadMismatch),
        Some(422) => refused(ForgeRefusal::Other(tr_format!("invalid request ({message})", "demande invalide ({message})"))),
        // Une autre réponse, dont 2xx inattendu et 5xx : l'effet est incertain.
        Some(code) => Err(ForgeError::Lost(tr_format!("HTTP {code}", "HTTP {code}"))),
        None if out.stderr_text().to_ascii_lowercase().contains("error connecting") => {
            Err(ForgeError::Unavailable(tr("connection to api.github.com failed", "connexion à api.github.com impossible").into()))
        }
        None => Err(ForgeError::Lost(tr("no readable answer", "aucune réponse lisible").into())),
    }
}

/// Un envoi en cours pour une PR et un compte, retiré à la fin.
struct Flight<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.set.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
    }
}

// ---------- transport ----------

/// Le transport GitHub : lectures typées, une seule écriture gardée.
pub struct GhSquashForge {
    runner: Arc<dyn ForgeRunner>,
    tools: ForgeTools,
    profile: ForgeProfile,
    link: Option<LinkedPr>,
    inflight: Mutex<HashSet<String>>,
    /// Empreintes dont l'écriture est partie avec un effet possible : jamais renvoyées.
    spent: Mutex<HashSet<String>>,
}

impl GhSquashForge {
    pub fn new(runner: Arc<dyn ForgeRunner>, tools: ForgeTools, profile: ForgeProfile, link: Option<LinkedPr>) -> Self {
        Self { runner, tools, profile, link, inflight: Mutex::default(), spent: Mutex::default() }
    }

    /// Les programmes de la machine (ou les doubles de la démo), profil détecté.
    pub fn local(link: Option<LinkedPr>) -> Self {
        let tools = ForgeTools::demo().unwrap_or_default();
        let profile = ForgeProfile::detect(&tools);
        Self::new(Arc::new(LocalForge), tools, profile, link)
    }

    pub fn profile(&self) -> ForgeProfile {
        self.profile
    }

    pub fn link(&self) -> Option<&LinkedPr> {
        self.link.as_ref()
    }

    fn gh(&self) -> Gh<'_> {
        Gh { runner: self.runner.as_ref(), tools: &self.tools }
    }

    /// La source de la PR est celle du lien du profil.
    fn check_source(&self, pull: &Pull) -> Result<(), ForgeError> {
        let Some(link) = &self.link else { return Ok(()) };
        let owner_ok = match (&link.head_owner, &pull.head_repo) {
            (None, _) => true,
            (Some(expected), Some((owner, _))) => expected.eq_ignore_ascii_case(owner),
            (Some(_), None) => false,
        };
        if owner_ok && link.head_ref == pull.head_ref { Ok(()) } else { Err(ForgeError::Unsupported(link_mismatch())) }
    }

    /// Une lecture complète et stable de la PR pour `scope`.
    async fn read_view(&self, scope: &SquashScope, runner: &dyn ForgeRunner) -> Result<ForgeView, ForgeError> {
        let pr = &scope.pr;
        if !pr.is_valid() {
            return Err(ForgeError::Unsupported(Block::Host.text()));
        }
        if self.link.as_ref().is_some_and(|l| !l.pr.same(pr)) {
            return Err(ForgeError::Unsupported(pr.kind().words(link_mismatch())));
        }
        if pr.kind() == ForgeKind::GitLab {
            let view = super::gitlab::read_view(runner, &self.tools, scope, now_ms()).await?;
            let same = self.link.as_ref().is_none_or(|link| link.head_ref == view.head_ref);
            return if same { Ok(view) } else { Err(ForgeError::Unsupported(pr.kind().words(link_mismatch()))) };
        }
        let gh = Gh { runner, tools: &self.tools };
        let user = gh.get("user").await?;
        let account = user["login"].as_str().filter(|l| valid_login(l)).ok_or_else(unexpected)?.to_string();
        runner.observed_account(&account);
        let repo_path = format!("repos/{}/{}", pr.owner, pr.repo);
        let repo_raw = gh.get(&repo_path).await?;
        let repo = parse_repo(&repo_raw, pr).ok_or_else(unexpected)?;
        let pull_path = format!("{repo_path}/pulls/{}", pr.number);
        let pull = parse_pull(&gh.get(&pull_path).await?, pr).ok_or_else(unexpected)?;
        runner.observed_head(pr, &account, &pull.head_sha);
        self.check_source(&pull)?;
        let base = encode_ref(&pull.base_ref).ok_or_else(unexpected)?;
        let branch_path = format!("{repo_path}/branches/{base}");
        let branch_raw = gh.get(&branch_path).await?;
        let branch = parse_branch(&branch_raw, &pull.base_ref).ok_or_else(unexpected)?;
        let mut no_rules = false;
        let rules = match gh.get(&format!("{repo_path}/rules/branches/{base}?per_page=100")).await {
            Ok(Value::Array(list)) if list.len() < 100 => Some(list),
            // Une base protégée dit le contraire : dans le doute, les règles restent illisibles.
            Err(Fail::Plan) if repo_raw["private"] == true && !branch.protected => {
                no_rules = true;
                Some(Vec::new())
            }
            Ok(_) | Err(Fail::NotFound | Fail::Forbidden(_) | Fail::Plan) => None,
            Err(f) => return Err(f.into()),
        };
        let strict_detail = if branch.checks_enforced {
            match gh.get(&format!("{branch_path}/protection/required_status_checks")).await {
                Ok(v) => v["strict"].as_bool(),
                Err(Fail::NotFound | Fail::Forbidden(_) | Fail::Plan) => None,
                Err(f) => return Err(f.into()),
            }
        } else {
            Some(false)
        };
        let gql = parse_gql(&gh.graphql(pr).await?, pr).ok_or_else(unexpected)?;
        runner.observed_account(&gql.viewer);
        runner.observed_head(pr, &gql.viewer, &gql.head);
        let state = if pull.merged {
            let commit = pull.merge_commit.clone().ok_or_else(unexpected)?;
            let v = gh.get(&format!("{repo_path}/commits/{commit}")).await?;
            let parents = v["parents"].as_array().ok_or_else(unexpected)?.iter().map(|p| sha_of(&p["sha"])).collect::<Option<Vec<_>>>();
            match (sha_of(&v["sha"]), parents) {
                (Some(sha), Some(parents)) if sha == commit => RemoteState::Merged { commit, parents },
                _ => return Err(unexpected()),
            }
        } else if pull.open {
            RemoteState::Open
        } else {
            RemoteState::Closed
        };
        let (checks, workflows) = if pull.open {
            let (checks, links, none) = ci_checks(runner, &self.tools, pr, &account, &pull.head_sha, no_rules).await;
            (checks, workflows(&gh, &repo_path, &pull.head_sha, &links, none, no_rules).await?)
        } else {
            (ChecksView { gate: Gate::Unknown, tested_sha: None }, Vec::new())
        };
        let source_exists = match (&pull.head_repo, encode_ref(&pull.head_ref)) {
            (Some((owner, name)), Some(source)) => match gh.get(&format!("repos/{owner}/{name}/branches/{source}")).await {
                Ok(v) => v["name"].as_str() == Some(pull.head_ref.as_str()),
                Err(Fail::NotFound) => false,
                Err(f) => return Err(f.into()),
            },
            _ => false,
        };
        // Relue en fin de lecture : une tête, une base ou un état qui bouge rend tout inutilisable.
        let again = parse_pull(&gh.get(&pull_path).await?, pr).ok_or_else(unexpected)?;
        runner.observed_head(pr, &account, &again.head_sha);
        let branch_again = parse_branch(&gh.get(&branch_path).await?, &pull.base_ref).ok_or_else(unexpected)?;
        let stable = again.head_sha == pull.head_sha
            && again.head_ref == pull.head_ref
            && again.head_repo == pull.head_repo
            && again.commits == pull.commits
            && again.base_ref == pull.base_ref
            && again.open == pull.open
            && again.merged == pull.merged
            && branch_again.tip == branch.tip
            && gql.head == pull.head_sha
            && gql.base_ref == pull.base_ref
            && gql.viewer.eq_ignore_ascii_case(&account);
        if !stable {
            return Err(changed_during_read());
        }
        let reads = Reads { account, repo, repo_raw, pull, branch, branch_raw, rules, no_rules, strict_detail, workflows, gql };
        Ok(assemble(pr, &reads, state, checks, source_exists))
    }

    /// Profil, lien, accord et voie : avant toute lecture ou écriture.
    fn may_write(&self, scope: &SquashScope, consent: &SquashConsent, path: SquashPath) -> Result<(), ForgeError> {
        if self.profile == ForgeProfile::Simulated {
            return Err(ForgeError::Unsupported(simulated_refusal()));
        }
        let Some(link) = &self.link else {
            return Err(ForgeError::Unsupported(unlinked_refusal()));
        };
        if !consent.intact() || consent.strategy != STRATEGY {
            return Err(ForgeError::Unsupported(Block::FingerprintMismatch.text()));
        }
        if consent.scope != *scope {
            return Err(ForgeError::Unsupported(Block::ScopeChanged.text()));
        }
        if !link.pr.same(&scope.pr) || !link.account.eq_ignore_ascii_case(&scope.account) || link.head_ref != consent.head_ref {
            return Err(ForgeError::Unsupported(link_mismatch()));
        }
        if consent.path != path {
            return Err(ForgeError::Unsupported(Block::PathChanged.text()));
        }
        Ok(())
    }

    fn take_flight(&self, key: &str) -> Result<Flight<'_>, ForgeError> {
        if !self.inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string()) {
            return Err(ForgeError::Unsupported(Block::Busy.text()));
        }
        Ok(Flight { set: &self.inflight, key: key.to_string() })
    }

    fn spent(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.spent.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// L'unique écriture, gardée.
    async fn put_merge(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError> {
        if request.pr.kind() == ForgeKind::GitLab {
            return super::gitlab::put_merge(self.runner.as_ref(), &self.tools, request, now_ms()).await;
        }
        let mut exec = gh_request(&self.tools, merge_args(&request.pr));
        exec.stdin = Some(merge_body(request));
        merge_only(&self.tools, &exec, request).map_err(ForgeError::Unsupported)?;
        match self.runner.exec(&exec).await {
            Ok(out) => classify_merge(&out),
            Err(BackendError::ProgramNotFound(_)) => Err(ForgeError::Unavailable(gh_missing())),
            Err(_) => Err(ForgeError::Lost(tr("gh stopped while sending", "gh s’est arrêté pendant l’envoi").into())),
        }
    }
}

/// Plusieurs motifs en une ligne.
fn refusal(blocks: &[Block]) -> String {
    let all = blocks.iter().map(Block::text).collect::<Vec<_>>().join(" · ");
    tr_format!("Nothing was sent: {all}", "Rien n’a été envoyé : {all}")
}

#[async_trait]
impl SquashForge for GhSquashForge {
    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }

    async fn observe(&self, scope: &SquashScope) -> Result<ForgeView, ForgeError> {
        self.read_view(scope, self.runner.as_ref()).await
    }

    async fn observe_with(&self, scope: &SquashScope, observations: crate::Sink<ForgeObservation>) -> Result<ForgeView, ForgeError> {
        let runner = ObservedForge { runner: self.runner.clone(), observations };
        self.read_view(scope, &runner).await
    }

    /// Sans le consentement, rien ne part : [`SquashForge::merge_consented`] seule écrit.
    async fn merge_squash(&self, _: &MergeRequest) -> Result<MergeReply, ForgeError> {
        Err(ForgeError::Unsupported(needs_consent()))
    }

    async fn enqueue_squash(&self, _: &QueueRequest) -> Result<QueueReply, ForgeError> {
        Err(ForgeError::Unsupported(queue_refusal()))
    }

    async fn merge_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<MergeReply, ForgeError> {
        self.may_write(scope, consent, SquashPath::Direct)?;
        let _flight = self.take_flight(&scope.key())?;
        if self.spent().contains(&consent.fingerprint) {
            return Err(ForgeError::Unsupported(Block::MustReconcile.text()));
        }
        // La garde fraîche : relue ici, juste avant l'écriture, quel que soit l'appelant.
        let view = match self.read_view(scope, self.runner.as_ref()).await {
            Ok(view) => view.checked().map_err(|b| ForgeError::Unsupported(b.text()))?,
            Err(ForgeError::Lost(why)) => return Err(ForgeError::Unavailable(why)),
            Err(other) => return Err(other),
        };
        let caps = self.capabilities();
        let mut blocks = drift(consent, scope, &view, &caps);
        for block in admissibility(&view, &caps) {
            if !blocks.contains(&block) {
                blocks.push(block);
            }
        }
        if consent.message.configurable && !message_configurable(&view, &caps) {
            blocks.push(Block::MessageNotConfigurable);
        }
        if !blocks.is_empty() {
            return Err(ForgeError::Unsupported(refusal(&blocks)));
        }
        let request = merge_request(consent);
        self.spent().insert(consent.fingerprint.clone());
        let result = self.put_merge(&request).await;
        // Un refus certain n'a rien fait : un nouvel aperçu pourra repartir.
        let certain = matches!(&result, Ok(MergeReply::Refused(_)) | Err(ForgeError::Unavailable(_) | ForgeError::Forbidden(_) | ForgeError::Unsupported(_)));
        if certain {
            self.spent().remove(&consent.fingerprint);
        }
        result
    }

    async fn enqueue_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<QueueReply, ForgeError> {
        let _ = (scope, consent);
        Err(ForgeError::Unsupported(queue_refusal()))
    }

    /// US66 · Une seule lecture, `GET repos/{o}/{r}/pulls/{n}`, par la même garde que les
    /// autres lectures ; ni compte, ni règles, ni contrôles. L'attente demandée par GitHub
    /// (`Retry-After`, ou remise à zéro d'un quota épuisé, dernier crédit compris) est rendue
    /// comptée à la réception ; un refus de quota sans échéance attend une minute.
    async fn read_head(&self, scope: &SquashScope) -> Result<HeadRead, HeadReadError> {
        let pr = &scope.pr;
        if !pr.is_valid() {
            return Err(ForgeError::Unsupported(Block::Host.text()).into());
        }
        if self.link.as_ref().is_some_and(|l| !l.pr.same(pr)) {
            return Err(ForgeError::Unsupported(pr.kind().words(link_mismatch())).into());
        }
        if pr.kind() == ForgeKind::GitLab {
            return super::gitlab::read_head(self.runner.as_ref(), &self.tools, pr, now_ms()).await;
        }
        let endpoint = format!("repos/{}/{}/pulls/{}", pr.owner, pr.repo, pr.number);
        let (out, reply) = self.gh().send(get_args(&endpoint)).await.map_err(|f| HeadReadError::from(ForgeError::from(f)))?;
        let received = now_ms();
        let status = reply.status.or_else(|| http_status(&out));
        let wait_ms = reply
            .wait_until(received)
            .map(|at| u64::try_from(at.saturating_sub(received)).unwrap_or(0))
            .or_else(|| limited(&reply, status, &out).then_some(LIMIT_WAIT_MS));
        let read = judge(&out, &reply)
            .map_err(ForgeError::from)
            .and_then(|v| parse_head(&v, pr));
        match read {
            Ok(head) => Ok(HeadRead { wait_ms, ..head }),
            Err(error) => Err(HeadReadError { error, wait_ms }),
        }
    }
}

#[cfg(test)]
mod tests;
