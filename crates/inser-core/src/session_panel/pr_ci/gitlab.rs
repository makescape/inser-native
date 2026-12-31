//! Les pipelines d'une merge request GitLab, rendus comme des contrôles (US106).
//!
//! Seul le dernier pipeline du commit courant compte : GitLab garde les anciens. Celui du résultat fusionné
//! porte un autre commit ; il est rangé à part, comme la fusion provisoire de GitHub.

use super::*;
use crate::session_panel::forge::glab::{Glab, Trouble, project};

/// Tâches lues par page, et pages au plus.
const PER_PAGE: usize = 100;
const JOB_PAGES: usize = 3;

fn failure(trouble: Trouble, host: &str) -> Failure {
    match trouble {
        Trouble::Limited(until) => Failure::Limited(Trouble::Limited(until).text(host), until),
        Trouble::NotFound => Failure::NotFound,
        Trouble::SignedOut | Trouble::Forbidden => Failure::Forbidden(trouble.text(host)),
        other => Failure::Unavailable(other.text(host)),
    }
}

fn unexpected() -> Failure {
    Failure::Unavailable(tr("glab: unexpected pipelines response", "glab : réponse inattendue pour les pipelines").into())
}

struct Lab<'a> {
    glab: Glab<'a>,
    target: &'a CiTarget,
}

/// La MR relue : sa tête, sa cible, et le pipeline que GitLab lui attache.
struct Head {
    sha: String,
    base_ref: String,
    base_sha: Option<String>,
    state: String,
    pipeline: Option<u64>,
}

/// Une adresse de cette instance et de ce projet, ou rien.
fn link(value: &Value, target: &CiTarget) -> Option<String> {
    let url = value.as_str()?;
    let prefix = format!("https://{}/{}/-/", target.pr.host, target.pr.path());
    let rest = url.strip_prefix(&prefix)?;
    (url.len() <= 2048 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_')) && !rest.split('/').any(str::is_empty)).then(|| url.to_string())
}

/// Ce que vaut une tâche. Une tâche manuelle facultative n'attend personne ; sinon elle bloque le pipeline.
fn outcome(status: &str, optional: bool) -> CheckOutcome {
    match status {
        "success" | "skipped" => CheckOutcome::Passed,
        "manual" if optional => CheckOutcome::Passed,
        "failed" | "canceled" => CheckOutcome::Failed,
        "created" | "waiting_for_resource" | "waiting_for_callback" | "preparing" | "pending" | "running" | "scheduled" | "manual" | "canceling" => CheckOutcome::Pending,
        _ => CheckOutcome::Unknown,
    }
}

fn check(v: &Value, target: &CiTarget, sha: &str, tested: Tested, source: CheckSource) -> Option<CiCheck> {
    let status = word(&v["status"])?;
    let optional = v["allow_failure"].as_bool().unwrap_or(false);
    Some(CiCheck {
        source, name: clean_line(v["name"].as_str()?, NAME_CHARS)?, app: v["stage"].as_str().and_then(|s| clean_line(s, NAME_CHARS)), app_id: None, id: v["id"].as_u64()?,
        attempt: 1, attempts: 1, outcome: outcome(&status, optional), conclusion: Some(status.clone()), status, required: Some(!optional), sha: sha.into(), tested,
        url: link(&v["web_url"], target).unwrap_or_else(|| target.checks_url()), excerpt: v["failure_reason"].as_str().and_then(|r| clean_line(r, NAME_CHARS)),
        completed_at: v["finished_at"].as_str().filter(|d| d.len() <= 40).map(str::to_string),
    })
}

/// Un pipeline sans aucune tâche, vu comme un contrôle obligatoire : un `.gitlab-ci.yml` invalide en laisse un en
/// échec, et GitLab répond quand même `mergeable` si le projet n'exige pas de pipeline réussi. `None` : état inconnu.
fn alone(pipeline: &Value, target: &CiTarget, sha: &str, tested: Tested) -> Option<CiCheck> {
    let named = serde_json::json!({ "id": pipeline["id"], "name": "pipeline", "status": pipeline["status"], "web_url": pipeline["web_url"] });
    let mut check = check(&named, target, sha, tested, CheckSource::Status).filter(|c| c.outcome != CheckOutcome::Unknown)?;
    if check.status == "failed" {
        check.excerpt = Some(tr("GitLab created no job. Check .gitlab-ci.yml.", "GitLab n’a créé aucune tâche. Vérifie .gitlab-ci.yml.").into());
    }
    Some(check)
}

impl Lab<'_> {
    async fn get(&mut self, path: &str) -> Result<(Value, bool), Failure> {
        self.glab.get(path).await.map_err(|t| failure(t, &self.target.pr.host))
    }

    fn project(&self) -> String {
        project(&self.target.pr.path())
    }

    /// `Some` : `glab` lit maintenant avec un autre compte.
    async fn account_change(&mut self) -> Result<Option<CiOutcome>, Failure> {
        let (user, _) = self.get("user").await?;
        let account = user["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).ok_or_else(unexpected)?;
        Ok((!account.eq_ignore_ascii_case(&self.target.account)).then(|| CiOutcome::AccountChanged(account.into())))
    }

    async fn head(&mut self) -> Result<Head, Failure> {
        let (v, _) = self.get(&format!("{}/merge_requests/{}", self.project(), self.target.pr.number)).await?;
        let sha = |v: &Value| v.as_str().filter(|s| full_sha(s)).map(str::to_ascii_lowercase);
        let same = v["web_url"].as_str().and_then(crate::session_panel::pr_link::gitlab::mr_from_url).is_some_and(|pr| pr.same(&self.target.pr));
        let state = match v["state"].as_str() {
            Some("opened") => "open",
            Some("merged") => "merged",
            _ => "closed",
        };
        let base_ref = v["target_branch"].as_str().filter(|b| !b.trim().is_empty());
        let (Some(head), Some(base_ref), true) = (sha(&v["sha"]), base_ref, same) else { return Err(unexpected()) };
        Ok(Head { sha: head, base_ref: base_ref.into(), base_sha: sha(&v["diff_refs"]["start_sha"]), state: state.into(), pipeline: v["head_pipeline"]["id"].as_u64() })
    }

    /// Les tâches d'un pipeline, ses déclencheurs, et les statuts posés par d'autres outils. Sans rien de tout cela,
    /// le pipeline lui-même ([`alone`]) : ce n'est pas une absence de pipeline.
    async fn revision(&mut self, pipeline: &Value, sha: &str, tested: Tested) -> Result<RevisionChecks, Failure> {
        let id = pipeline["id"].as_u64().ok_or_else(unexpected)?;
        let (mut checks, mut complete): (Vec<CiCheck>, bool) = (Vec::new(), true);
        for kind in ["jobs", "bridges"] {
            for page in 1..=JOB_PAGES {
                let (list, more) = self.get(&format!("{}/pipelines/{id}/{kind}?per_page={PER_PAGE}&page={page}", self.project())).await?;
                for v in list.as_array().ok_or_else(unexpected)? {
                    match check(v, self.target, sha, tested, CheckSource::Run) {
                        Some(c) => checks.push(c),
                        None => complete = false,
                    }
                }
                complete &= !(more && page == JOB_PAGES);
                if !more {
                    break;
                }
            }
        }
        let (list, more) = self.get(&format!("{}/repository/commits/{sha}/statuses?pipeline_id={id}&per_page={PER_PAGE}", self.project())).await?;
        complete &= !more;
        for v in list.as_array().ok_or_else(unexpected)? {
            // La même liste reprend les tâches déjà lues. Une entrée sans identifiant n'est pas un doublon : elle est illisible.
            if v["id"].as_u64().is_none_or(|id| checks.iter().all(|c| c.id != id)) {
                match check(v, self.target, sha, tested, CheckSource::Status) {
                    Some(c) => checks.push(c),
                    None => complete = false,
                }
            }
        }
        if checks.is_empty() && complete {
            checks.extend(alone(pipeline, self.target, sha, tested));
            complete = !checks.is_empty();
        }
        Ok(RevisionChecks { sha: sha.into(), tested, checks, complete })
    }

    async fn observe(&mut self, on_head: &(dyn Fn(&str) + Sync)) -> Result<CiOutcome, Failure> {
        if let Some(change) = self.account_change().await? {
            return Ok(change);
        }
        let head = self.head().await?;
        on_head(&head.sha);
        // Du plus récent au plus ancien.
        let (list, _) = self.get(&format!("{}/merge_requests/{}/pipelines?per_page=20", self.project(), self.target.pr.number)).await?;
        let list = list.as_array().ok_or_else(unexpected)?;
        let sha = |v: &Value| v["sha"].as_str().filter(|s| full_sha(s)).map(str::to_ascii_lowercase);
        let on_head_commit = |v: &&Value| sha(v).as_deref() == Some(head.sha.as_str());
        let own = list.iter().find(on_head_commit).filter(|v| v["id"].is_u64());
        // Un résultat fusionné n'est celui de la tête que si GitLab le rattache lui-même à la MR.
        let attached = list.iter().find(|v| head.pipeline.is_some() && v["id"].as_u64() == head.pipeline);
        let merged = attached.filter(|v| v["ref"].as_str().is_some_and(|r| r.starts_with("refs/merge-requests/") && r.ends_with("/merge"))).and_then(|v| Some((v, sha(v)?)));
        let mut revisions = vec![match own {
            Some(pipeline) => self.revision(pipeline, &head.sha, Tested::Head).await?,
            None => RevisionChecks { sha: head.sha.clone(), tested: Tested::Head, checks: Vec::new(), complete: true },
        }];
        // Un pipeline annoncé que rien ici ne lit n'est pas une absence de pipeline : la lecture est incomplète.
        revisions[0].complete &= head.pipeline.is_none() || merged.is_some() || attached.is_some_and(|v| on_head_commit(&v));
        if let Some((pipeline, sha)) = merged.filter(|(_, sha)| *sha != head.sha) {
            revisions.push(self.revision(pipeline, &sha, Tested::Merge).await?);
        }
        let again = self.head().await?;
        on_head(&again.sha);
        if let Some(change) = self.account_change().await? {
            return Ok(change);
        }
        if (&head.base_ref, &head.base_sha) != (&again.base_ref, &again.base_sha) {
            return Err(Failure::Unavailable(tr("Target branch changed during the check", "La branche cible a changé pendant la lecture").into()));
        }
        if again.state != "open" || head.state != "open" {
            return Err(Failure::Unavailable(tr("Merge request closed", "Merge request fermée").into()));
        }
        // Un commit arrivé change aussi le pipeline, et se dit déjà par la tête.
        if again.sha == head.sha && again.pipeline != head.pipeline {
            return Err(Failure::Unavailable(tr("The pipeline changed during the check. Read it again.", "Le pipeline a changé pendant la lecture. Relis-le.").into()));
        }
        let wanted = |c: &&CiCheck| c.required == Some(true);
        let required = revisions[0].checks.iter().filter(wanted).map(|c| RequiredCheck { context: c.name.clone(), app_id: None }).collect();
        Ok(CiOutcome::Observed(Observation { head: again.sha, base_ref: again.base_ref, state: again.state, revisions, required: Required::Known(required) }))
    }

    /// La fin du journal de chaque tâche rouge, servie par l'instance : `jobs/{id}/trace` pourrait rediriger
    /// vers un stockage, et `glab` y enverrait le jeton.
    async fn logs(&mut self, outcome: &mut CiOutcome) {
        let CiOutcome::Observed(o) = outcome else { return };
        let red = o.revisions.iter_mut().flat_map(|r| &mut r.checks).filter(|c| c.outcome == CheckOutcome::Failed && c.source == CheckSource::Run && c.url.contains("/-/jobs/"));
        for check in red.take(LOG_JOBS) {
            let pr = &self.target.pr;
            let key = format!("{}|{}|{}|{}", pr.host, self.target.account, pr.path(), check.id).to_ascii_lowercase();
            let kept = LOGS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key).map(|(_, text)| text.clone());
            let text = match kept {
                Some(text) => Some(text),
                None => match self.glab.trace(&pr.path(), check.id).await.ok().and_then(|html| tail(&html)) {
                    Some(text) => {
                        let mut logs = LOGS.lock().unwrap_or_else(|e| e.into_inner());
                        if logs.len() == LOGS_KEPT {
                            logs.remove(0);
                        }
                        logs.push((key, text.clone()));
                        Some(text)
                    }
                    None => None,
                },
            };
            if text.is_some() {
                check.excerpt = text;
            }
        }
    }
}

/// Le texte de l'étape du script dans un journal rendu en HTML par GitLab, ses dernières lignes. La préparation
/// de la machine et le ménage partent.
fn tail(html: &str) -> Option<String> {
    let (mut step, mut other) = (String::new(), String::new());
    let mut section = "";
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('<') {
            let Some((tag, after)) = after.split_once('>') else { break };
            if tag.starts_with("br") {
                for text in [&mut step, &mut other] {
                    text.push('\n');
                }
            } else if !tag.starts_with('/') {
                section = tag.split_once("js-s-").map(|(_, s)| s.split(['"', ' ']).next().unwrap_or_default()).unwrap_or_default();
            }
            rest = after;
            continue;
        }
        let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        match section {
            "step-script" | "build-script" => step.push_str(text),
            "" => other.push_str(text),
            _ => {}
        }
        // Une commande est un bloc à elle seule, sans fin de ligne.
        if text.starts_with("$ ") {
            step.push('\n');
        }
        rest = after;
    }
    let text = if step.trim().is_empty() { other } else { step };
    let decoded = text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    let lines: Vec<String> = decoded.lines().map(|l| plain(l).trim_end().chars().take(LOG_LINE_CHARS).collect::<String>()).filter(|l| !l.trim().is_empty()).collect();
    let mut from = lines.len();
    let mut chars = 0;
    while from > 0 && lines.len() - from < LOG_LINES - 1 {
        chars += lines[from - 1].chars().count() + 1;
        if chars > LOG_CHARS && from < lines.len() {
            break;
        }
        from -= 1;
    }
    let cut = (from > 0).then(|| tr_format!("[{from} earlier lines not shown]", "[{from} lignes précédentes non montrées]"));
    let kept: Vec<String> = cut.into_iter().chain(lines.into_iter().skip(from)).collect();
    (!kept.is_empty()).then(|| kept.join("\n"))
}

pub(super) async fn read(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, seq: u64, now_ms: i64, logs: bool, on_head: &(dyn Fn(&str) + Sync)) -> CiReading {
    let mut wait = None;
    let result = match Glab::open(runner, tools, &target.pr.host, now_ms).await {
        Ok(glab) => {
            let mut lab = Lab { glab, target };
            let mut result = lab.observe(on_head).await;
            wait = lab.glab.not_before;
            if let (Ok(outcome), true, None) = (&mut result, logs, wait) {
                lab.logs(outcome).await;
                wait = lab.glab.not_before;
            }
            result
        }
        Err(trouble) => Err(failure(trouble, &target.pr.host)),
    };
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(Failure::Limited(reason, until)) => {
            wait = wait.max(until).or(Some(now_ms + LIMIT_WAIT_MS as i64));
            CiOutcome::Limited(reason)
        }
        Err(Failure::NotFound) => CiOutcome::Unavailable(Trouble::NotFound.text(&target.pr.host)),
        Err(Failure::Forbidden(e)) => CiOutcome::Forbidden(e),
        Err(Failure::Unavailable(e)) => CiOutcome::Unavailable(e),
    };
    CiReading { target: target.clone(), seq, read_at_ms: now_ms, outcome, not_before_ms: wait }
}

pub(super) async fn read_head(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, now_ms: i64) -> HeadProbe {
    let Ok(glab) = Glab::open(runner, tools, &target.pr.host, now_ms).await else { return HeadProbe::default() };
    let mut lab = Lab { glab, target };
    let head = lab.head().await.ok();
    HeadProbe { open: head.as_ref().is_some_and(|h| h.state == "open"), head: head.map(|h| h.sha), not_before_ms: lab.glab.not_before }
}

/// La taille de la MR et la présence de règles. GitLab ne compte pas les lignes : elles se lisent dans le diff.
pub(super) async fn read_size(runner: &dyn ForgeRunner, tools: &ForgeTools, target: &CiTarget, now_ms: i64) -> Option<PrSize> {
    let mut lab = Lab { glab: Glab::open(runner, tools, &target.pr.host, now_ms).await.ok()?, target };
    let home = format!("{}/merge_requests/{}", lab.project(), target.pr.number);
    let base = lab.head().await.ok()?.base_ref;
    let mut size = PrSize::default();
    for page in 1..=JOB_PAGES {
        let (list, more) = lab.get(&format!("{home}/diffs?per_page={PER_PAGE}&page={page}")).await.ok()?;
        for file in list.as_array()? {
            size.files += 1;
            // Un fichier trop gros n'a pas de diff : ses lignes ne sont pas comptées.
            for line in file["diff"].as_str().unwrap_or_default().lines() {
                size.added += u64::from(line.starts_with('+'));
                size.removed += u64::from(line.starts_with('-'));
            }
        }
        if !more {
            let path = format!("{}/repository/files/REVIEW.md?ref={}", lab.project(), crate::session_panel::pr_link::encode(&base));
            size.rules = lab.get(&path).await.is_ok();
            return Some(size);
        }
    }
    None
}

#[cfg(test)]
mod tests;
