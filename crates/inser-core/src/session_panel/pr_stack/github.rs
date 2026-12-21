//! Lecture GitHub de la pile, en production. Chaque appel est
//! `gh api --method GET --hostname github.com --include <chemin>`, contrôlé par
//! [`read_only`] (US11) quel que soit le lanceur. Le verdict de chaque couche vient de la
//! lecture qualifiée des contrôles (US12, [`pr_ci::read`]). Les lectures sont bornées
//! ([`MAX_CALLS`], [`MAX_LIST_PAGES`], [`MAX_LAYERS`]) et aucune n'est répétée en boucle.
//! Aucune écriture : changement de cible et création enfant sont refusés
//! ([`super::production_refusal`]), car GitHub ne les conditionne ni par la tête ni par la base.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::super::pr_ci::{self, CiHistory, CiOutcome, CiTarget, Reply, full_sha};
use super::super::pr_link::{ForgeRunner, ForgeTools, LocalForge, ObservedForge, encode, read_only};
use super::*;
use crate::backend::{BackendError, ExecRequest};

/// Appels au plus par lecture de pile (contrôles des couches compris).
pub const MAX_CALLS: u32 = 96;
/// Taille maximale d'une réponse.
const MAX_BODY: usize = pr_ci::MAX_BODY;
/// Longueur maximale d'un titre gardé.
const TITLE_CHARS: usize = 200;

/// Le transport de production : lectures seulement.
pub struct GhStackForge {
    runner: Arc<dyn ForgeRunner>,
    tools: ForgeTools,
}

impl GhStackForge {
    pub fn local(tools: ForgeTools) -> Self {
        Self { runner: Arc::new(LocalForge), tools }
    }

    /// Un lanceur injecté (tests : double strict).
    pub fn with_runner(runner: Arc<dyn ForgeRunner>, tools: ForgeTools) -> Self {
        Self { runner, tools }
    }
}

#[derive(Debug)]
enum Failure {
    Limited(String),
    NotFound,
    Forbidden(String),
    Unavailable(String),
}

fn unexpected() -> Failure {
    Failure::Unavailable(tr("gh: unexpected stack response", "gh : réponse inattendue pour la pile").into())
}

struct Reader<'a> {
    runner: &'a dyn ForgeRunner,
    tools: &'a ForgeTools,
    now_ms: i64,
    calls: u32,
}

impl Reader<'_> {
    async fn get(&mut self, endpoint: &str) -> Result<(Value, bool), Failure> {
        if self.calls >= MAX_CALLS {
            return Err(Failure::Limited(tr("Stack reading limit reached", "Limite de lecture de la pile atteinte").into()));
        }
        self.calls += 1;
        let mut request = ExecRequest::new(self.tools.gh.clone(), std::env::temp_dir())
            .args(["api", "--method", "GET", "--hostname", FORGE_HOST, "--include", endpoint]);
        request.env = vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
        ];
        request.timeout = Some(super::super::GH_DEADLINE);
        read_only(self.tools, &request).map_err(Failure::Forbidden)?;
        let out = match self.runner.exec(&request).await {
            Ok(out) => out,
            Err(BackendError::ProgramNotFound(_)) => {
                return Err(Failure::Unavailable(
                    tr("gh not found. Install GitHub CLI (gh) to read the stack", "gh introuvable : installe GitHub CLI (gh) pour lire la pile").into(),
                ));
            }
            Err(_) => return Err(Failure::Unavailable(tr("gh could not start", "gh n’a pas pu démarrer").into())),
        };
        if out.stdout.len() > MAX_BODY {
            return Err(Failure::Unavailable(tr("GitHub response too large", "Réponse de GitHub trop grande").into()));
        }
        let reply = Reply::parse(&out.stdout);
        let ok = !out.timed_out && out.success() && reply.status.is_none_or(|s| (200..300).contains(&s));
        if !ok {
            let limited = reply.status == Some(429)
                || (matches!(reply.status, Some(403)) && reply.wait_until(self.now_ms).is_some())
                || out.stderr_text().to_ascii_lowercase().contains("rate limit");
            return Err(match reply.status {
                _ if limited => Failure::Limited(tr("GitHub read limit reached", "Limite de lecture GitHub atteinte").into()),
                _ if out.timed_out => Failure::Unavailable(tr("GitHub did not respond in time", "GitHub n’a pas répondu à temps").into()),
                Some(404 | 410) => Failure::NotFound,
                Some(401 | 403) => Failure::Forbidden(tr("GitHub refused to show this stack", "GitHub refuse de montrer cette pile").into()),
                Some(code) => Failure::Unavailable(tr_format!("gh: HTTP {code}", "gh : HTTP {code}")),
                None => Failure::Unavailable(tr("gh: no response", "gh : aucune réponse").into()),
            });
        }
        let value = serde_json::from_slice(&reply.body)
            .map_err(|_| Failure::Unavailable(tr("gh: could not read the response", "gh : réponse illisible").into()))?;
        let next = reply.header("link").is_some_and(|l| l.contains("rel=\"next\""));
        Ok((value, next))
    }

    async fn login(&mut self) -> Result<String, Failure> {
        let (user, _) = self.get("user").await?;
        let login = user["login"]
            .as_str()
            .filter(|l| login_ok(l))
            .map(str::to_string)
            .ok_or_else(|| Failure::Unavailable(tr("gh: could not read the account", "gh : compte illisible").into()))?;
        self.runner.observed_account(&login);
        Ok(login)
    }
}

fn clean_title(text: &str) -> String {
    let line: String = text
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
        .take(TITLE_CHARS)
        .collect();
    line.trim().to_string()
}

fn sha(value: &Value) -> Option<String> {
    value.as_str().filter(|s| full_sha(s)).map(str::to_ascii_lowercase)
}

fn reference(value: &Value) -> Option<String> {
    value.as_str().filter(|r| !r.trim().is_empty() && pr_ci::encode_ref(r).is_some()).map(str::to_string)
}

/// Une PR de l'API REST ; `None` si un champ indispensable manque ou si elle sort du dépôt.
fn parse_pull(reader: &Reader<'_>, v: &Value, scope: &StackScope, active: bool) -> Option<LayerObs> {
    let base = &v["base"];
    let head = &v["head"];
    let pr = PrRef::github(base["repo"]["owner"]["login"].as_str()?, base["repo"]["name"].as_str()?, v["number"].as_u64()?)?;
    if !scope.same_repo(&pr) || active && !scope.pr.same(&pr) {
        return None;
    }
    // Une base illisible écarte la couche mais pas la tête déjà qualifiée.
    let head_sha = sha(&head["sha"])?;
    reader.runner.observed_head(&pr, &scope.account, &head_sha);
    let merged = v["merged_at"].is_string() || v["merged"].as_bool() == Some(true);
    let state = match (v["state"].as_str()?, merged) {
        (_, true) => LayerState::Merged { commit: sha(&v["merge_commit_sha"]) },
        ("open", _) => LayerState::Open,
        _ => LayerState::Closed,
    };
    Some(LayerObs {
        url: pr.url(),
        title: clean_title(v["title"].as_str().unwrap_or_default()),
        state,
        // Inconnu : tenu pour brouillon (bloquant).
        draft: v["draft"].as_bool().unwrap_or(true),
        base_ref: reference(&base["ref"])?,
        base_sha: sha(&base["sha"])?,
        head_ref: reference(&head["ref"])?,
        head_sha,
        head_owner: head["repo"]["owner"]["login"].as_str().map(str::to_string),
        head_repo: head["repo"]["name"].as_str().map(str::to_string),
        verdict: Verdict::Unknown,
        pr,
    })
}

fn push_unique(layers: &mut Vec<LayerObs>, layer: LayerObs) {
    if !layers.iter().any(|l| l.pr.same(&layer.pr)) {
        layers.push(layer);
    }
}

/// Les couches dont le verdict compte : ancêtres, PR active et descendants, par branches qualifiées.
fn relevant(layers: &[LayerObs], active: &PrRef, default_branch: &str) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let Some(start) = layers.iter().position(|l| l.pr.same(active)) else { return out };
    out.push(start);
    let mut current = start;
    while out.len() < MAX_LAYERS {
        let base = &layers[current].base_ref;
        let Some(parent) = layers.iter().position(|l| {
            l.same_repo_head() && l.head_ref == *base && (l.open() || base != default_branch && l.merged())
        }) else { break };
        if out.contains(&parent) {
            break;
        }
        out.push(parent);
        current = parent;
    }
    let mut frontier = vec![start];
    while let Some(at) = frontier.pop() {
        if !layers[at].same_repo_head() {
            continue;
        }
        for (i, child) in layers.iter().enumerate() {
            if out.len() >= MAX_LAYERS {
                return out;
            }
            if child.open() && child.base_ref == layers[at].head_ref && !out.contains(&i) {
                out.push(i);
                frontier.push(i);
            }
        }
    }
    out
}

async fn observe(reader: &mut Reader<'_>, scope: &StackScope) -> Result<StackOutcome, Failure> {
    let login = reader.login().await?;
    if !login.eq_ignore_ascii_case(&scope.account) {
        return Ok(StackOutcome::AccountChanged(login));
    }
    let repo = format!("repos/{}/{}", scope.pr.owner, scope.pr.repo);
    let (info, _) = reader.get(&repo).await?;
    let default_branch = reference(&info["default_branch"]).ok_or_else(unexpected)?;
    let (active, _) = reader.get(&format!("{repo}/pulls/{}", scope.pr.number)).await?;
    let active = parse_pull(reader, &active, scope, true).ok_or_else(unexpected)?;
    let mut complete = true;
    let mut notes = Vec::new();
    let mut layers = vec![active.clone()];
    let mut active_listed = false;

    for page in 1..=MAX_LIST_PAGES {
        let (list, next) = reader.get(&format!("{repo}/pulls?state=open&per_page={PER_PAGE}&page={page}")).await?;
        let items = list.as_array().ok_or_else(unexpected)?;
        if items.len() > PER_PAGE {
            complete = false;
        }
        for item in items {
            match parse_pull(reader, item, scope, false) {
                Some(layer) => {
                    if layer.pr.same(&active.pr) {
                        active_listed = true;
                    }
                    // Ne jamais assembler en silence deux lectures différentes d'une couche.
                    if let Some(previous) = layers.iter().find(|l| l.pr.same(&layer.pr)) {
                        complete &= previous == &layer;
                    } else {
                        layers.push(layer);
                    }
                }
                None => complete = false,
            }
        }
        if !next {
            break;
        }
        if page == MAX_LIST_PAGES || items.len() < PER_PAGE {
            complete = false;
            notes.push(tr("Too many open pull requests: the list is partial", "Trop de pull requests ouvertes : liste partielle").into());
            break;
        }
    }

    if active.open() && !active_listed {
        complete = false;
    }

    // Les ancêtres fermés ou fusionnés : par la branche qualifiée de la base, une à une.
    let mut current = active.clone();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while seen.len() < MAX_LAYERS && current.base_ref != default_branch && seen.insert(current.base_ref.clone()) {
        if let Some(open) = layers.iter().find(|l| l.open() && l.same_repo_head() && l.head_ref == current.base_ref) {
            current = open.clone();
            continue;
        }
        if pr_ci::encode_ref(&current.base_ref).is_none() {
            break;
        }
        // Valeur brute encodée une fois, `:` compris : `gh` remplacerait `:branch`, `:owner` ou `:repo` (US75).
        let head = encode(&format!("{}:{}", scope.pr.owner, current.base_ref));
        let (list, next) = reader.get(&format!("{repo}/pulls?state=closed&head={head}&per_page=10")).await?;
        let items = list.as_array().ok_or_else(unexpected)?;
        if next {
            complete = false;
        }
        let mut found = Vec::new();
        for item in items {
            match parse_pull(reader, item, scope, false) {
                Some(layer) if layer.same_repo_head() && layer.head_ref == current.base_ref => found.push(layer),
                Some(_) => {}
                None => complete = false,
            }
        }
        let merged: Vec<&LayerObs> = found.iter().filter(|l| l.merged()).collect();
        let next_layer = match merged.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        };
        for layer in found.iter().cloned() {
            push_unique(&mut layers, layer);
        }
        match next_layer {
            Some(layer) => current = layer,
            None => break,
        }
    }

    // Les verdicts des couches de la pile, par la lecture qualifiée d'US12.
    for index in relevant(&layers, &scope.pr, &default_branch) {
        if !layers[index].open() {
            continue;
        }
        let Ok(target) = CiTarget::new(&layers[index].pr, &scope.account, &layers[index].head_sha) else { continue };
        let remaining = MAX_CALLS.saturating_sub(reader.calls);
        if remaining < 12 {
            complete = false;
            break;
        }
        let runner = reader.runner;
        let reading = pr_ci::read_with_heads(runner, reader.tools, &target, 1, reader.now_ms, &|head| {
            runner.observed_head(&target.pr, &target.account, head);
        }).await;
        reader.calls += 8;
        match &reading.outcome {
            CiOutcome::AccountChanged(who) => {
                runner.observed_account(who);
                return Ok(StackOutcome::AccountChanged(who.clone()));
            }
            CiOutcome::Observed(obs) if obs.head.eq_ignore_ascii_case(&target.head_sha) => {
                let mut history = CiHistory::new(target);
                history.apply(&reading);
                layers[index].verdict = history.summary().verdict;
            }
            CiOutcome::Limited(_) => complete = false,
            _ => {}
        }
    }

    let again = reader.login().await?;
    if !again.eq_ignore_ascii_case(&scope.account) {
        return Ok(StackOutcome::AccountChanged(again));
    }
    Ok(StackOutcome::Read(StackReading {
        scope: scope.clone(),
        account: login,
        default_branch,
        layers,
        candidates: Vec::new(),
        complete,
        notes,
        read_at_ms: reader.now_ms,
    }))
}

fn forge_error(failure: Failure) -> StackForgeError {
    match failure {
        Failure::Forbidden(why) => StackForgeError::Forbidden(why),
        Failure::Limited(why) | Failure::Unavailable(why) => StackForgeError::Unavailable(why),
        Failure::NotFound => StackForgeError::Unavailable(tr("GitHub did not find this comparison", "GitHub ne trouve pas cette comparaison").into()),
    }
}

#[async_trait]
impl StackForge for GhStackForge {
    async fn read_observed(&self, scope: &StackScope, now_ms: i64, observations: crate::Sink<ForgeObservation>) -> StackOutcome {
        let runner = ObservedForge { runner: self.runner.clone(), observations };
        Self::with_runner(Arc::new(runner), self.tools.clone()).read(scope, now_ms).await
    }

    fn capabilities(&self) -> StackCapabilities {
        StackCapabilities { conditional_retarget: false, create_child: false }
    }

    async fn read(&self, scope: &StackScope, now_ms: i64) -> StackOutcome {
        let mut reader = Reader { runner: &*self.runner, tools: &self.tools, now_ms, calls: 0 };
        match observe(&mut reader, scope).await {
            Ok(outcome) => outcome,
            Err(Failure::Limited(why)) => StackOutcome::Limited(why),
            Err(Failure::NotFound) => StackOutcome::Unavailable(
                tr("GitHub did not find this pull request", "GitHub ne trouve pas cette pull request").into(),
            ),
            Err(Failure::Forbidden(why)) => StackOutcome::Forbidden(why),
            Err(Failure::Unavailable(why)) => StackOutcome::Unavailable(why),
        }
    }

    async fn compare(&self, scope: &StackScope, base: &str, head_sha: &str) -> Result<Comparison, StackForgeError> {
        let (Some(encoded), true) = (pr_ci::encode_ref(base), full_sha(head_sha)) else {
            return Err(StackForgeError::Unsupported(tr("Invalid comparison", "Comparaison invalide").into()));
        };
        let mut reader = Reader { runner: &*self.runner, tools: &self.tools, now_ms: 0, calls: 0 };
        let endpoint = format!("repos/{}/{}/compare/{encoded}...{}?per_page=100&page=1", scope.pr.owner, scope.pr.repo, head_sha.to_ascii_lowercase());
        let (v, next) = reader.get(&endpoint).await.map_err(forge_error)?;
        let (Some(ahead_by), Some(behind_by)) = (v["ahead_by"].as_u64(), v["behind_by"].as_u64()) else {
            return Err(forge_error(unexpected()));
        };
        let raw_commits = v["commits"].as_array().cloned().unwrap_or_default();
        let commits: Vec<String> = raw_commits.iter().filter_map(|c| sha(&c["sha"])).collect();
        let raw_files = v["files"].as_array().cloned().unwrap_or_default();
        let mut files: Vec<String> = raw_files.iter().filter_map(|f| f["filename"].as_str().map(str::to_string)).take(MAX_FILES).collect();
        files.sort();
        files.dedup();
        let total = v["total_commits"].as_u64();
        let last_is_head = ahead_by == 0 || commits.last().is_some_and(|c| c.eq_ignore_ascii_case(head_sha));
        let complete = !next
            && commits.len() == raw_commits.len()
            && total == Some(commits.len() as u64)
            && raw_files.len() < MAX_FILES
            && files.len() == raw_files.len()
            && last_is_head;
        Ok(Comparison { base: base.into(), head_sha: head_sha.to_ascii_lowercase(), ahead_by, behind_by, commits, files, complete })
    }

    async fn retarget(&self, _request: &RetargetRequest) -> Result<RetargetReply, StackForgeError> {
        Err(StackForgeError::Unsupported(production_refusal()))
    }

    async fn create_child(&self, _request: &ChildRequest) -> Result<ChildReply, StackForgeError> {
        Err(StackForgeError::Unsupported(production_refusal()))
    }
}
