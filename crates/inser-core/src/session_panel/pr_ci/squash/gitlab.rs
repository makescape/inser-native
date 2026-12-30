//! La fusion en squash d'une merge request GitLab (US106), derrière les gardes de [`super::github::GhSquashForge`] :
//! PR liée, accord exact, relecture juste avant l'écriture, envoi unique.
//!
//! GitLab vérifie lui-même le commit relu (`sha`, refus 409). `should_remove_source_branch: false` l'emporte sur un
//! projet qui supprime la branche, et `auto_merge` n'est jamais envoyé : la garde les refuse.

use serde_json::{Value, json};

use super::{Allowance, ChecksView, ForgeError, ForgeRefusal, ForgeView, Gate, HeadRead, HeadReadError, LabMerge, MergeReply, MergeRequest, Permission, RemoteState, Requirement, RulesView, SquashMessage, SquashScope, Unproven};
use crate::i18n::tr;
use crate::session_panel::forge::glab::{Glab, Trouble, Write, project};
use crate::session_panel::forge::{ForgeKind, MergeReadiness, merge_status};
use crate::session_panel::pr_ci::{CheckOutcome, CiOutcome, CiTarget, Observation, Tested, full_sha, read_with_heads};
use crate::session_panel::pr_discussions::Mergeability;
use crate::session_panel::pr_link::{ForgeRunner, ForgeTools, PrRef, encode, gitlab::mr_from_url};
use crate::tr_format;

/// Commits lus par page, et pages au plus : l'accord annonce leur nombre exact.
const COMMITS_PER_PAGE: usize = 100;
const COMMIT_PAGES: usize = 10;

fn error(trouble: Trouble, host: &str) -> ForgeError {
    let text = trouble.text(host);
    match trouble {
        Trouble::SignedOut | Trouble::Forbidden => ForgeError::Forbidden(text),
        Trouble::Off | Trouble::Unknown | Trouble::Detoured => ForgeError::Unsupported(text),
        _ => ForgeError::Unavailable(text),
    }
}

fn unexpected() -> ForgeError {
    ForgeError::Unavailable(tr("glab: unexpected merge request response", "glab : réponse inattendue pour la merge request").into())
}

fn sha(v: &Value) -> Option<String> {
    v.as_str().filter(|s| full_sha(s)).map(str::to_ascii_lowercase)
}

struct Lab<'a> {
    glab: Glab<'a>,
    pr: &'a PrRef,
}

impl<'a> Lab<'a> {
    async fn open(runner: &'a dyn ForgeRunner, tools: &'a ForgeTools, pr: &'a PrRef, now_ms: i64) -> Result<Self, ForgeError> {
        Ok(Self { glab: Glab::open(runner, tools, &pr.host, now_ms).await.map_err(|t| error(t, &pr.host))?, pr })
    }

    async fn get(&mut self, path: &str) -> Result<Value, ForgeError> {
        self.glab.get(path).await.map(|(v, _)| v).map_err(|t| error(t, &self.pr.host))
    }

    fn project(&self) -> String {
        project(&self.pr.path())
    }

    async fn mr(&mut self) -> Result<Value, ForgeError> {
        let v = self.get(&format!("{}/merge_requests/{}", self.project(), self.pr.number)).await?;
        if v["web_url"].as_str().and_then(mr_from_url).is_some_and(|pr| pr.same(self.pr)) { Ok(v) } else { Err(unexpected()) }
    }

    /// La pointe d'une branche ; `None` : elle n'existe pas.
    async fn tip(&mut self, project: &str, branch: &str) -> Result<Option<String>, ForgeError> {
        match self.glab.get(&format!("{project}/repository/branches/{}", encode(branch))).await {
            Ok((v, _)) if v["name"].as_str() == Some(branch) => Ok(sha(&v["commit"]["id"])),
            Ok(_) => Err(unexpected()),
            Err(Trouble::NotFound) => Ok(None),
            Err(t) => Err(error(t, &self.pr.host)),
        }
    }
}

/// Ce qui ferait refuser un récapitulatif s'il changeait entre l'aperçu et l'accord.
fn revision(project: &Value) -> String {
    let fields = json!([
        project["squash_option"], project["merge_method"], project["merge_trains_enabled"], project["only_allow_merge_if_pipeline_succeeds"],
        project["only_allow_merge_if_all_discussions_are_resolved"], project["allow_merge_on_skipped_pipeline"],
    ]);
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, fields.to_string().as_bytes()).as_ref())
}

/// Les tâches de la tête et du résultat fusionné. Plus strict que GitLab : une tâche obligatoire rouge ou en cours
/// arrête, même si le projet l'accepte. Sans pipeline, il n'y a rien à attendre ; une liste incomplète ne le prouve pas.
fn gate(o: &Observation, head: &str) -> Gate {
    if o.head != head || o.revisions.iter().any(|r| r.tested == Tested::Head && r.sha != head) {
        return Gate::Unknown;
    }
    let wanted = || o.revisions.iter().flat_map(|r| &r.checks).filter(|c| c.required != Some(false));
    if wanted().any(|c| c.outcome == CheckOutcome::Failed) {
        Gate::Blocked
    } else if wanted().any(|c| c.outcome != CheckOutcome::Passed) {
        Gate::Pending
    } else if o.revisions.iter().all(|r| r.complete) {
        Gate::Satisfied
    } else {
        Gate::Unknown
    }
}

async fn checks(runner: &dyn ForgeRunner, tools: &ForgeTools, pr: &PrRef, account: &str, head: &str, now_ms: i64) -> ChecksView {
    let gate = match CiTarget::new(pr, account, head) {
        Err(_) => Gate::Unknown,
        Ok(target) => match read_with_heads(runner, tools, &target, 1, now_ms, &|sha| runner.observed_head(pr, account, sha)).await.outcome {
            CiOutcome::Observed(o) => gate(&o, head),
            _ => Gate::Unknown,
        },
    };
    ChecksView { gate, tested_sha: Some(head.into()) }
}

/// Une lecture complète et stable de la MR.
pub(super) async fn read_view(runner: &dyn ForgeRunner, tools: &ForgeTools, scope: &SquashScope, now_ms: i64) -> Result<ForgeView, ForgeError> {
    let pr = &scope.pr;
    let mut lab = Lab::open(runner, tools, pr, now_ms).await?;
    let user = lab.get("user").await?;
    let account = user["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).ok_or_else(unexpected)?.to_string();
    runner.observed_account(&account);
    let home = lab.project();
    let info = lab.get(&home).await?;
    let v = lab.mr().await?;
    let head_sha = sha(&v["sha"]).ok_or_else(unexpected)?;
    runner.observed_head(pr, &account, &head_sha);
    let branch = |v: &Value| v.as_str().filter(|b| !b.trim().is_empty()).map(str::to_string).ok_or_else(unexpected);
    let (base_ref, head_ref) = (branch(&v["target_branch"])?, branch(&v["source_branch"])?);
    let base_sha = lab.tip(&home, &base_ref).await?.ok_or_else(unexpected)?;
    let source = match (v["source_project_id"].as_u64(), v["target_project_id"].as_u64()) {
        (Some(a), Some(b)) if a == b => Some(home.clone()),
        (Some(a), _) => Some(format!("projects/{a}")),
        _ => None,
    };
    let source_exists = match source {
        Some(source) => lab.tip(&source, &head_ref).await?.is_some(),
        None => false,
    };
    let open = v["state"] == "opened";
    let mut commits = 0;
    for page in 1..=COMMIT_PAGES {
        let (list, more) = lab.glab.get(&format!("{home}/merge_requests/{}/commits?per_page={COMMITS_PER_PAGE}&page={page}", pr.number)).await.map_err(|t| error(t, &pr.host))?;
        commits += list.as_array().ok_or_else(unexpected)?.len();
        if !more {
            break;
        }
        // Déjà fusionnée ou fermée, la MR ne demande plus d'accord : son nombre de commits ne sert plus.
        if open && page == COMMIT_PAGES {
            let max = COMMIT_PAGES * COMMITS_PER_PAGE;
            return Err(ForgeError::Unsupported(tr_format!("This merge request has more than {max} commits. Use GitLab.", "Cette merge request a plus de {max} commits. Va sur GitLab.")));
        }
    }
    let adds_merge = matches!(info["merge_method"].as_str(), Some("merge" | "rebase_merge"));
    let mut lab_merge = LabMerge { adds_merge, merge_commit: None, squash_named: false };
    let state = match v["state"].as_str() {
        Some("opened") => RemoteState::Open,
        Some("merged") => {
            let (squash, merge) = (sha(&v["squash_commit_sha"]), sha(&v["merge_commit_sha"]));
            lab_merge.squash_named = squash.is_some();
            let commit = squash.or_else(|| merge.clone()).ok_or_else(unexpected)?;
            lab_merge.merge_commit = merge.filter(|m| *m != commit);
            let read = lab.get(&format!("{home}/repository/commits/{commit}")).await?;
            let parents = read["parent_ids"].as_array().ok_or_else(unexpected)?.iter().map(sha).collect::<Option<Vec<_>>>().ok_or_else(unexpected)?;
            RemoteState::Merged { commit, parents }
        }
        _ => RemoteState::Closed,
    };
    let checks = if open { checks(runner, tools, pr, &account, &head_sha, now_ms).await } else { ChecksView { gate: Gate::Unknown, tested_sha: None } };
    // Relue à la fin : rien de ce qui précède ne vaut si la tête, la cible, l'état ou le pipeline a bougé.
    let again = lab.mr().await?;
    let same = |k: &str| again[k] == v[k];
    let same_pipeline = !open || again["head_pipeline"]["id"] == v["head_pipeline"]["id"];
    if !["sha", "state", "target_branch", "source_branch"].into_iter().all(same) || !same_pipeline || lab.tip(&home, &base_ref).await?.as_deref() != Some(base_sha.as_str()) {
        return Err(ForgeError::Unsupported(tr("The merge request changed during the check. Read it again.", "La merge request a changé pendant la lecture. Relis-la.").into()));
    }
    let status = again["detailed_merge_status"].as_str().unwrap_or("unknown");
    let draft = again["draft"].as_bool().unwrap_or(true);
    let mut unknown = Vec::new();
    // Un seul motif : celui que GitLab donne. « Brouillon » a déjà le sien.
    if open && merge_status(status).0 != MergeReadiness::Ready && !(draft && status == "draft_status") {
        unknown.push(Unproven::MergeState(format!("gitlab:{status}")).marker());
    }
    if info["merge_trains_enabled"] == true {
        unknown.push(Unproven::MergeState("gitlab:train".into()).marker());
    }
    if again["merge_when_pipeline_succeeds"] == true {
        unknown.push(Unproven::AutoMerge.marker());
    }
    let title = again["title"].as_str().unwrap_or_default().trim().to_string();
    Ok(ForgeView {
        host: pr.host.clone(), account, pr: pr.clone(), state, draft, head_sha, head_ref, source_exists, base_ref, base_sha,
        commits: u32::try_from(commits).unwrap_or(u32::MAX), mergeable: Mergeability::Mergeable, reviews: Gate::Satisfied, threads: Gate::Satisfied, checks,
        rules: RulesView {
            revision: revision(&info),
            squash: match info["squash_option"].as_str() {
                Some("never") => Allowance::Forbidden,
                Some("always" | "default_on" | "default_off") => Allowance::Allowed,
                _ => Allowance::Unknown,
            },
            queue: Requirement::NotRequired, unknown,
        },
        permission: match again["user"]["can_merge"].as_bool() {
            Some(true) => Permission::Allowed,
            Some(false) => Permission::Denied,
            None => Permission::Unknown,
        },
        message: SquashMessage { title: format!("{title} (!{})", pr.number), body: again["description"].as_str().unwrap_or_default().to_string(), configurable: true },
        queue: None, lab: Some(lab_merge),
    })
}

/// L'unique écriture.
pub(super) fn merge(request: &MergeRequest) -> Write {
    let mut body = json!({ "sha": request.expected_head_sha, "squash": true, "should_remove_source_branch": false });
    if let Some(title) = &request.commit_title {
        let text = request.commit_message.as_deref().map(str::trim).filter(|m| !m.is_empty());
        body["squash_commit_message"] = json!(text.map_or_else(|| title.clone(), |text| format!("{title}\n\n{text}")));
    }
    Write { method: "PUT", path: format!("{}/merge_requests/{}/merge", project(&request.pr.path()), request.pr.number), body }
}

pub(super) async fn put_merge(runner: &dyn ForgeRunner, tools: &ForgeTools, request: &MergeRequest, now_ms: i64) -> Result<MergeReply, ForgeError> {
    let host = &request.pr.host;
    let mut glab = Glab::open(runner, tools, host, now_ms).await.map_err(|t| error(t, host))?;
    let refused = |r: ForgeRefusal| Ok(MergeReply::Refused(r));
    match glab.send(&merge(request)).await {
        Ok(v) if v["state"] == "merged" => match sha(&v["squash_commit_sha"]).or_else(|| sha(&v["merge_commit_sha"])) {
            Some(commit) => Ok(MergeReply::Merged { commit }),
            None => Ok(MergeReply::Accepted),
        },
        Ok(_) => Ok(MergeReply::Accepted),
        // 401 : le compte est connecté, mais ne peut pas fusionner cette MR.
        Err(Trouble::SignedOut | Trouble::Forbidden) => refused(ForgeRefusal::Forbidden),
        Err(Trouble::Refused(409, _)) => refused(ForgeRefusal::HeadMismatch),
        Err(Trouble::Refused(405 | 406, _)) => refused(ForgeRefusal::NotMergeable),
        Err(t @ (Trouble::Refused(..) | Trouble::NotFound | Trouble::Limited(_))) => refused(ForgeRefusal::Other(t.text(host))),
        // Délai ou 5xx : la fusion a pu passer.
        Err(t @ (Trouble::Unreachable | Trouble::Unclear(_))) => Err(ForgeError::Lost(t.text(host))),
        Err(t) => Err(error(t, host)),
    }
}

pub(super) async fn read_head(runner: &dyn ForgeRunner, tools: &ForgeTools, pr: &PrRef, now_ms: i64) -> Result<HeadRead, HeadReadError> {
    let mut lab = Lab::open(runner, tools, pr, now_ms).await?;
    let read = lab.mr().await;
    let wait_ms = lab.glab.not_before.map(|at| u64::try_from(at.saturating_sub(now_ms)).unwrap_or(0));
    let v = read.map_err(|error| HeadReadError { error, wait_ms })?;
    let text = |v: &Value| v.as_str().filter(|b| !b.trim().is_empty()).map(str::to_string);
    match (sha(&v["sha"]), text(&v["source_branch"]), text(&v["target_branch"])) {
        (Some(head_sha), Some(head_ref), Some(base_ref)) => Ok(HeadRead { head_sha, head_ref, base_ref, open: v["state"] == "opened", draft: v["draft"].as_bool().unwrap_or(true), wait_ms }),
        _ => Err(HeadReadError { error: unexpected(), wait_ms }),
    }
}

#[cfg(test)]
mod tests;
