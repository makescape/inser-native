//! Les merge requests GitLab rendues comme des PR (US106) : adresses, remotes, recherche par branche.
//! Un hôte non déclaré n'est jamais contacté ; il est seulement nommé.

use super::*;
use crate::session_panel::forge::glab::{self, Glab, project};

/// `https://{hôte}/{groupe…}/{projet}/-/merge_requests/{n}`, suivie au plus d'une page connue, d'une requête ou
/// d'une ancre. Ni identifiant, ni port, ni caractère encodé : l'hôte lu est celui qui sera joint.
pub fn mr_from_url(url: &str) -> Option<PrRef> {
    let rest = url.trim().strip_prefix("https://")?.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/')?;
    let (project, tail) = path.split_once("/-/merge_requests/")?;
    let mut tail = tail.trim_end_matches('/').split('/');
    let number = tail.next().filter(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))?;
    let known = matches!((tail.next(), tail.next()), (None | Some("diffs" | "commits" | "pipelines"), None));
    known.then(|| PrRef::gitlab(host, project, number.parse().ok()?)).flatten()
}

/// Hôte et chemin de projet d'un remote. Le port d'une adresse SSH ne sert pas à l'API : il est admis et oublié.
/// Celui d'une adresse Web désigne une autre instance : refusé.
pub fn remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if let Some(rest) = url.strip_prefix("https://") {
        let (authority, path) = rest.split_once('/')?;
        (authority.rsplit('@').next()?, path)
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        (host.split_once(':').filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h), path)
    } else if url.contains("://") {
        return None;
    } else {
        // `git@hôte:groupe/projet.git`
        let (authority, path) = url.split_once(':')?;
        (authority.rsplit_once('@')?.1, path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    // Le numéro n'est là que pour passer par le même contrôle que toute référence.
    PrRef::gitlab(host, path, 1).map(|mr| (mr.host.clone(), mr.path()))
}

/// Où chercher la demande d'un dossier, d'après ses remotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// GitHub, ou aucun hébergeur reconnu : le parcours d'avant.
    GitHub,
    GitLab(String),
    /// Un autre hébergeur, et pourquoi il n'a pas été lu.
    Unread(String, Trouble),
}

/// `origin` décide s'il est connu ; sinon GitHub, puis une instance où `glab` est connecté, puis le premier hôte
/// illisible. Un dépôt tout GitHub ne pose aucune question à `glab`.
pub(super) async fn place(runner: &dyn ForgeRunner, tools: &ForgeTools, lines: &[(String, String)]) -> Place {
    let github = |url: &str| github_repo_of_remote(url).is_some();
    let origin = lines.iter().find(|(name, _)| name == "origin").map(|(_, url)| url.as_str());
    let mut unread: Option<(String, Trouble)> = None;
    if let Some((host, _)) = origin.filter(|url| !github(url)).and_then(remote) {
        match glab::signed_in(runner, tools, &host).await {
            Ok(()) => return Place::GitLab(host),
            Err(why) => unread = Some((host, why)),
        }
    }
    if lines.iter().any(|(_, url)| github(url)) {
        return Place::GitHub;
    }
    let mut asked: Vec<String> = unread.iter().map(|(host, _)| host.clone()).collect();
    for (host, _) in lines.iter().filter_map(|(_, url)| remote(url)) {
        if asked.contains(&host) || asked.len() >= super::MAX_REPOS {
            continue;
        }
        match glab::signed_in(runner, tools, &host).await {
            Ok(()) => return Place::GitLab(host),
            Err(why) => {
                unread.get_or_insert((host.clone(), why));
            }
        }
        asked.push(host);
    }
    unread.map_or(Place::GitHub, |(host, why)| Place::Unread(host, why))
}

/// L'instance désignée, sinon ce que disent les remotes ; une PR GitHub déjà liée les emporte.
pub(super) async fn whose(forge: &Forge<'_>, named: Option<&str>, linked: bool, lines: &Option<Result<Vec<(String, String)>, Failure>>) -> Place {
    match named {
        Some(host) => Place::GitLab(host.into()),
        None if linked => Place::GitHub,
        None => place(forge.runner, forge.tools, super::read_lines(lines)).await,
    }
}

/// Les remotes de cette instance, comme ceux de GitHub.
fn remotes_of(lines: &[(String, String)], host: &str) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    for (name, url) in lines {
        if let Some((owner, repo)) = remote(url).filter(|(h, _)| h == host).and_then(|(_, path)| path.rsplit_once('/').map(|(o, r)| (o.to_string(), r.to_string()))) {
            if !out.iter().any(|r| r.name == *name) {
                out.push(Remote { name: name.clone(), owner, repo });
            }
        }
    }
    out
}

fn failure(trouble: &Trouble, host: &str) -> Failure {
    match trouble {
        Trouble::NotFound => Failure::NotFound,
        Trouble::SignedOut | Trouble::Unknown | Trouble::Forbidden => Failure::Forbidden(trouble.text(host)),
        other => Failure::Unavailable(other.text(host)),
    }
}

fn unexpected() -> Failure {
    Failure::Unavailable(tr("glab: unexpected merge request response", "glab : réponse inattendue pour la merge request").into())
}

/// Une instance ouverte et son compte.
struct Lab<'a> {
    glab: Glab<'a>,
    host: &'a str,
    account: String,
    now_ms: i64,
}

impl<'a> Lab<'a> {
    async fn open(runner: &'a dyn ForgeRunner, tools: &'a ForgeTools, host: &'a str, now_ms: i64) -> Result<Self, Failure> {
        let mut glab = Glab::open(runner, tools, host, now_ms).await.map_err(|t| failure(&t, host))?;
        let (user, _) = glab.get("user").await.map_err(|t| failure(&t, host))?;
        let account = user["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).ok_or_else(unexpected)?.to_string();
        runner.observed_account(&account);
        Ok(Self { glab, host, account, now_ms })
    }

    async fn get(&mut self, path: &str) -> Result<Value, Failure> {
        self.glab.get(path).await.map(|(v, _)| v).map_err(|t| failure(&t, self.host))
    }

    /// Le projet source d'une MR : le sien, ou un fork, relu par son numéro. `None` : supprimé ou caché.
    async fn source(&mut self, v: &Value, pr: &PrRef) -> Result<Option<(String, String)>, Failure> {
        match (v["source_project_id"].as_u64(), v["target_project_id"].as_u64()) {
            (Some(source), Some(target)) if source == target => Ok(Some((pr.owner.clone(), pr.repo.clone()))),
            (Some(source), Some(_)) => match self.get(&format!("projects/{source}")).await {
                Ok(p) => {
                    let path = p["path_with_namespace"].as_str().and_then(|path| PrRef::gitlab(self.host, path, 1)).ok_or_else(unexpected)?;
                    Ok(Some((path.owner, path.repo)))
                }
                Err(Failure::NotFound | Failure::Forbidden(_)) => Ok(None),
                Err(f) => Err(f),
            },
            _ => Ok(None),
        }
    }

    async fn snapshot(&mut self, v: &Value) -> Result<PrSnapshot, Failure> {
        let pr = v["web_url"].as_str().and_then(mr_from_url).filter(|pr| pr.host == self.host && v["iid"].as_u64() == Some(pr.number)).ok_or_else(unexpected)?;
        let sha = |v: &Value| v.as_str().filter(|s| super::super::pr_ci::full_sha(s)).map(str::to_ascii_lowercase);
        let state = match v["state"].as_str() {
            Some("opened") => "OPEN",
            Some("merged") => "MERGED",
            // `locked` : une fusion est en cours, plus rien n'est modifiable.
            Some("closed" | "locked") => "CLOSED",
            _ => return Err(unexpected()),
        };
        let branch = |v: &Value| v.as_str().filter(|b| !b.trim().is_empty()).map(str::to_string);
        let (Some(head_ref), Some(base_ref)) = (branch(&v["source_branch"]), branch(&v["target_branch"])) else { return Err(unexpected()) };
        // Juste après la création, GitLab n'a pas encore calculé le commit.
        let head_sha = sha(&v["sha"]).ok_or_else(|| Failure::Unavailable(tr("GitLab is still preparing this merge request. Read it again.", "GitLab prépare encore cette merge request. Relis-la.").into()))?;
        let source = self.source(v, &pr).await?;
        Ok(PrSnapshot {
            title: v["title"].as_str().unwrap_or_default().to_string(), url: pr.url(), state: state.into(), is_draft: v["draft"].as_bool().unwrap_or(false),
            base_ref, base_sha: sha(&v["diff_refs"]["start_sha"]), head_owner: source.as_ref().map(|s| s.0.clone()), head_repo: source.map(|s| s.1),
            head_ref, head_sha, observed_at_ms: self.now_ms, account: self.account.clone(), pr,
        })
    }

    async fn view(&mut self, runner: &dyn ForgeRunner, pr: &PrRef) -> Lookup {
        let read = match self.get(&format!("{}/merge_requests/{}", project(&pr.path()), pr.number)).await {
            Ok(v) => self.snapshot(&v).await,
            Err(f) => Err(f),
        };
        match read {
            Ok(s) if s.pr.same(pr) => {
                runner.observed_pr(&s);
                Lookup::Found(s)
            }
            // Un projet renommé répond encore à son ancien chemin : ne pas confondre les deux.
            Ok(_) => unexpected().into(),
            Err(f) => f.into(),
        }
    }

    /// Les MR de `base` dont la source est `branch` dans l'un des projets `sources`, et si la page est pleine.
    async fn search(&mut self, base: &Remote, sources: &[Remote], branch: &str) -> Result<(Vec<PrSnapshot>, bool), Failure> {
        let path = format!("{}/merge_requests?source_branch={}&state=all&per_page={PAGE_SIZE}", project(&format!("{}/{}", base.owner, base.repo)), encode(branch));
        let list = self.get(&path).await?;
        let list = list.as_array().ok_or_else(unexpected)?;
        let mut out = Vec::new();
        for v in list {
            let s = self.snapshot(v).await?;
            let known = |r: &Remote| s.head_owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&r.owner)) && s.head_repo.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&r.repo));
            if s.head_ref == branch && sources.iter().any(known) {
                out.push(s);
            }
        }
        Ok((out, list.len() >= PAGE_SIZE))
    }
}

fn state(failure: Failure) -> ForgeState {
    match failure {
        Failure::Forbidden(e) => ForgeState::Forbidden(e),
        Failure::Unavailable(e) => ForgeState::Unavailable(e),
        Failure::NotFound => ForgeState::Unavailable(tr("glab: no GitLab account", "glab : aucun compte GitLab").into()),
    }
}

/// Le rapport d'une fiche dont la demande est sur GitLab. Un lien vers une autre forge garde son dernier état.
pub(super) async fn gather(forge: &Forge<'_>, host: &str, lines: &[(String, String)], request: &LinkRequest) -> (LinkReport, bool) {
    let mut report = LinkReport { host: Some(host.into()), unread: None, read_at_ms: forge.now_ms, forge: ForgeState::Unavailable(String::new()), remotes: remotes_of(lines, host), links: Vec::new(), published: None, suggestion: None };
    let mut lab = match Lab::open(forge.runner, forge.tools, host, forge.now_ms).await {
        Ok(lab) => lab,
        Err(f) => {
            report.forge = state(f);
            return (report, false);
        }
    };
    report.forge = ForgeState::Ready(lab.account.clone());
    for pr in request.links.iter().filter(|pr| pr.host == host) {
        let lookup = lab.view(forge.runner, pr).await;
        report.links.push((pr.clone(), lookup));
    }
    if !request.links.is_empty() {
        return (report, false);
    }
    if let Some((published, PublishedLink::Pull(pr))) = request.published.as_ref().map(|p| (p, &p.link)).filter(|(_, link)| matches!(link, PublishedLink::Pull(pr) if pr.host == host)) {
        let lookup = lab.view(forge.runner, pr).await;
        let verified = matches!(&lookup, Lookup::Found(s) if matches_published(published, s, &report.remotes));
        report.published = Some(lookup);
        if verified {
            return (report, false);
        }
    }
    if !request.suggest || report.remotes.is_empty() {
        return (report, false);
    }
    let branch = match forge.git(&["rev-parse", "--abbrev-ref", "HEAD"]).await {
        Ok(Some(b)) if !b.is_empty() && b != "HEAD" => b,
        Ok(head) => {
            report.suggestion = Some(Lookup::Empty);
            return (report, head.as_deref() == Some("HEAD"));
        }
        Err(f) => {
            report.suggestion = Some(f.into());
            return (report, false);
        }
    };
    let upstream = match forge.git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).await {
        Ok(upstream) => upstream,
        Err(f) => {
            report.suggestion = Some(f.into());
            return (report, false);
        }
    };
    // Avec un upstream connu, seule sa source compte.
    let source = upstream.and_then(|u| report.remotes.iter().find_map(|r| u.strip_prefix(&format!("{}/", r.name)).map(|b| (vec![r.clone()], b.to_string()))));
    let (sources, reference) = source.unwrap_or_else(|| (report.remotes.clone(), branch));
    let mut results = Vec::new();
    for base in distinct_repos(&report.remotes) {
        results.push(lab.search(&base, &sources, &reference).await.map(|(list, _)| list));
    }
    let mut found = combine(results, true);
    // La liste ne donne pas la base : relire la seule retenue.
    if let Lookup::Found(s) = &found {
        found = lab.view(forge.runner, &s.pr.clone()).await;
    }
    report.suggestion = Some(found);
    (report, false)
}

/// [`super::search_branch`] pour un dossier dont les remotes sont sur cette instance.
pub(super) async fn search_branch(forge: &Forge<'_>, host: &str, lines: &[(String, String)], branch: &str) -> BranchSearch {
    let remotes = remotes_of(lines, host);
    let repos = distinct_repos(&remotes);
    let mut out = BranchSearch { lookup: Lookup::Empty, refused: None, bounded: distinct_repos_count(&remotes) > repos.len(), account: None };
    let mut lab = match Lab::open(forge.runner, forge.tools, host, forge.now_ms).await {
        Ok(lab) => lab,
        Err(f) => {
            out.lookup = f.into();
            return out;
        }
    };
    out.account = Some(lab.account.clone());
    let mut results = Vec::new();
    for base in &repos {
        results.push(match lab.search(base, &repos, branch).await {
            Ok((list, full)) => {
                out.bounded |= full;
                Ok(list)
            }
            // Une 404 cache aussi un projet privé : ce n'est pas une absence de MR.
            Err(Failure::NotFound) => {
                let e = repo_not_accessible(base);
                out.refused.get_or_insert_with(|| e.clone());
                Err(Failure::Forbidden(e))
            }
            Err(Failure::Forbidden(e)) => {
                out.refused.get_or_insert_with(|| e.clone());
                Err(Failure::Forbidden(e))
            }
            Err(f) => Err(f),
        });
    }
    out.lookup = combine(results, false);
    if matches!(out.lookup, Lookup::Forbidden(_)) {
        out.refused = None;
    }
    out
}

/// Une MR désignée par son adresse.
pub(in crate::session_panel) async fn view(runner: &dyn ForgeRunner, tools: &ForgeTools, pr: &PrRef, now_ms: i64) -> Lookup {
    match Lab::open(runner, tools, &pr.host, now_ms).await {
        Ok(mut lab) => lab.view(runner, pr).await,
        Err(f) => f.into(),
    }
}

/// Un numéro seul, cherché dans les projets du dossier : toujours des candidates à choisir.
pub(super) async fn numbered(forge: &Forge<'_>, host: &str, lines: &[(String, String)], number: u64) -> Lookup {
    let mut lab = match Lab::open(forge.runner, forge.tools, host, forge.now_ms).await {
        Ok(lab) => lab,
        Err(f) => return f.into(),
    };
    let mut results = Vec::new();
    for base in distinct_repos(&remotes_of(lines, host)) {
        let Some(pr) = PrRef::gitlab(host, &format!("{}/{}", base.owner, base.repo), number) else { continue };
        results.push(match lab.view(forge.runner, &pr).await {
            Lookup::Found(s) => Ok(vec![s]),
            Lookup::Candidates(list) => Ok(list),
            Lookup::Empty => Err(Failure::NotFound),
            Lookup::Forbidden(e) => Err(Failure::Forbidden(e)),
            Lookup::Unavailable(e) => Err(Failure::Unavailable(e)),
        });
    }
    combine(results, false)
}

/// Une saisie qui vise GitLab. `None` : elle ne le vise pas.
pub(super) fn input(text: &str, hosts: &[String]) -> Option<Result<PrInput, InputRefusal>> {
    if let Some(number) = text.strip_prefix('!') {
        let number = number.parse().ok().filter(|n| *n > 0);
        return Some(number.map(PrInput::Number).ok_or(InputRefusal::Unreadable));
    }
    if text.starts_with("https://") {
        let mr = mr_from_url(text)?;
        // Lue ensuite par `glab`, qui n'envoie rien à un hôte où il n'est pas connecté.
        return Some(Ok(PrInput::Qualified(mr)));
    }
    // `groupe/projet!12` ne nomme pas l'hôte : il faut qu'un seul soit possible.
    let (path, number) = text.rsplit_once('!')?;
    let [host] = hosts else { return Some(Err(InputRefusal::Unreadable)) };
    Some(number.parse().ok().and_then(|n| PrRef::gitlab(host, path, n)).map(PrInput::Qualified).ok_or(InputRefusal::Unreadable))
}

#[cfg(test)]
mod tests;
