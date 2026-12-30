//! Créer une merge request GitLab et la passer en prête (US106). Le journal d'intention, l'envoi unique et la
//! recherche après une réponse perdue sont ceux de [`super::draft`] ; seules les requêtes changent.

use serde_json::{Value, json};

use super::super::forge::ForgeKind;
use super::super::forge::glab::{Glab, Trouble, Write, project};
use super::super::pr_link::{ForgeRunner, ForgeTools, PrRef, PrSnapshot, encode, gitlab as link};
use super::app::Repository;
use super::draft::{DraftPlan, DraftRefusal, DraftRequest, Sent};
use super::ready::ReadyOutcome;
use super::{Failure, valid_branch};
use crate::i18n::tr;
use crate::tr_format;

type Couple = (String, String);

pub(super) fn failure(trouble: Trouble, host: &str) -> Failure {
    match trouble {
        Trouble::NotFound => Failure::NotFound,
        Trouble::SignedOut | Trouble::Unknown | Trouble::Forbidden => Failure::Forbidden(trouble.text(host)),
        other => Failure::Unavailable(other.text(host)),
    }
}

fn unreadable() -> Failure {
    Failure::Unavailable(tr("glab: could not read the response", "glab : réponse illisible").into())
}

/// L'hôte que vise ce remote (nom ou adresse), s'il ne vise pas GitHub. [`Lab::open`] dira s'il est joignable.
pub(super) fn instance(remote: &str, lines: &[(String, String)]) -> Option<String> {
    let url = lines.iter().find(|(name, _)| name == remote.trim()).map_or(remote, |(_, url)| url);
    if super::github_repo_of_remote(url).is_some() {
        return None;
    }
    link::remote(url).map(|(host, _)| host)
}

/// Une série de lectures de cette instance.
pub(super) struct Lab<'a> {
    glab: Glab<'a>,
    host: &'a str,
}

impl<'a> Lab<'a> {
    pub(super) async fn open(runner: &'a dyn ForgeRunner, tools: &'a ForgeTools, host: &'a str) -> Result<Self, Failure> {
        Ok(Self { glab: Glab::open(runner, tools, host, 0).await.map_err(|t| failure(t, host))?, host })
    }

    async fn get(&mut self, path: &str) -> Result<Value, Failure> {
        self.glab.get(path).await.map(|(v, _)| v).map_err(|t| failure(t, self.host))
    }

    pub(super) async fn account(&mut self) -> Result<String, Failure> {
        let user = self.get("user").await?;
        user["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).map(str::to_string).ok_or_else(unreadable)
    }

    /// Les MR de `base` dont la source est exactement `branch` dans `head`.
    pub(super) async fn search(&mut self, base: &Couple, head: &Couple, branch: &str) -> Result<Vec<PrRef>, Failure> {
        let path = format!("{}/{}", base.0, base.1);
        let list = self.get(&format!("{}/merge_requests?source_branch={}&state=all&per_page=20", project(&path), encode(branch))).await?;
        let list = list.as_array().ok_or_else(unreadable)?;
        // Une liste pleine peut en cacher d'autres : elle ne prouve pas l'unicité.
        if list.len() >= 20 {
            return Err(Failure::Unavailable(tr("glab: too many merge requests to decide", "glab : trop de merge requests pour décider").into()));
        }
        let same = base.0.eq_ignore_ascii_case(&head.0) && base.1.eq_ignore_ascii_case(&head.1);
        let source = if same || list.is_empty() { None } else { self.get(&project(&format!("{}/{}", head.0, head.1))).await?["id"].as_u64() };
        let mut out = Vec::new();
        for v in list {
            let from = v["source_project_id"].as_u64();
            let ours = if same { from.is_some() && from == v["target_project_id"].as_u64() } else { from.is_some() && from == source };
            if ours && v["source_branch"].as_str() == Some(branch) {
                out.push(v["iid"].as_u64().and_then(|n| PrRef::gitlab(self.host, &path, n)).ok_or_else(unreadable)?);
            }
        }
        Ok(out)
    }

    /// Le projet visé, avec un droit d'écriture prouvé. `Err` : pourquoi rien ne peut y être ouvert.
    pub(super) async fn repository(&mut self, couple: &Couple, account: String) -> Result<Result<Repository, String>, Failure> {
        let path = format!("{}/{}", couple.0, couple.1);
        let info = self.get(&project(&path)).await?;
        if !info["path_with_namespace"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(&path)) {
            return Ok(Err(tr("This project moved on GitLab. Update the remote of this folder.", "Ce projet a changé d’adresse sur GitLab. Mets à jour le remote de ce dossier.").into()));
        }
        if info["archived"].as_bool() != Some(false) {
            return Ok(Err(tr("This GitLab project is archived.", "Ce projet GitLab est archivé.").into()));
        }
        // 30 : Developer, le premier rôle qui pousse une branche et ouvre une MR.
        let level = |kind: &str| info["permissions"][kind]["access_level"].as_u64().unwrap_or(0);
        if level("project_access").max(level("group_access")) < 30 {
            return Ok(Err(tr_format!("{account} cannot write to {path} on GitLab.", "{account} ne peut pas écrire dans {path} sur GitLab.")));
        }
        if !info["forked_from_project"].is_null() {
            return Ok(Err(tr(
                "This project is a fork. Inser can push the branch: open the merge request on GitLab.",
                "Ce projet est un fork. Inser peut pousser la branche : ouvre la merge request sur GitLab.",
            ).into()));
        }
        if info["merge_requests_access_level"] == "disabled" {
            return Ok(Err(tr("Merge requests are off in this project.", "Les merge requests sont désactivées dans ce projet.").into()));
        }
        let (Some(default), Some(visibility)) = (
            info["default_branch"].as_str().filter(|b| valid_branch(b)),
            info["visibility"].as_str().filter(|v| matches!(*v, "public" | "private" | "internal")),
        ) else {
            return Ok(Err(tr("The default branch or the visibility of this project is unknown.", "La branche par défaut ou la visibilité de ce projet est inconnue.").into()));
        };
        Ok(Ok(Repository { host: self.host.into(), owner: couple.0.clone(), repo: couple.1.clone(), default: default.into(), visibility: visibility.into(), account }))
    }

    /// L'ancêtre commun, selon GitLab. `None` : il ne connaît pas encore l'un des deux.
    pub(super) async fn merge_base(&mut self, couple: &Couple, base: &str, commit: &str) -> Result<Option<String>, Failure> {
        let path = format!("{}/repository/merge_base?refs%5B%5D={}&refs%5B%5D={commit}", project(&format!("{}/{}", couple.0, couple.1)), encode(base));
        match self.get(&path).await {
            Ok(v) => Ok(v["id"].as_str().map(str::to_ascii_lowercase)),
            Err(Failure::NotFound) => Ok(None),
            // Un commit inconnu est refusé, pas introuvable.
            Err(Failure::Unavailable(e)) if e.contains("Could not find ref") => Ok(None),
            Err(f) => Err(f),
        }
    }
}

fn unsafe_(en: &'static str, fr: &'static str) -> DraftRefusal {
    DraftRefusal::Unsafe(tr(en, fr).into())
}

/// Les mêmes preuves que pour GitHub : le bon compte, le projet poussé lui-même, la branche au commit du reçu, la
/// cible qui contient la base, aucune demande pour ce couple. `title` et `body` sont déjà contrôlés.
pub(super) async fn plan(runner: &dyn ForgeRunner, tools: &ForgeTools, request: &DraftRequest, host: &str, couple: Couple, title: String, body: String) -> Result<DraftPlan, DraftRefusal> {
    let receipt = &request.receipt;
    let mut lab = Lab::open(runner, tools, host).await?;
    let account = lab.account().await?;
    if account != request.account.trim() {
        return Err(DraftRefusal::AccountChanged { expected: request.account.trim().into(), actual: account });
    }
    let target = lab.repository(&couple, account).await?.map_err(DraftRefusal::Unsafe)?;
    if target.default == receipt.branch {
        return Err(unsafe_("The destination branch isn’t known.", "La branche de destination n’est pas connue."));
    }
    let project = project(&format!("{}/{}", couple.0, couple.1));
    let parents = lab.get(&format!("{project}/merge_requests?source_branch={}&state=opened&per_page=1", encode(&target.default))).await?;
    if !parents.as_array().is_some_and(Vec::is_empty) {
        return Err(unsafe_("The default branch is itself in a merge request. Open this one on GitLab.", "La branche par défaut est elle-même dans une merge request. Ouvre celle-ci sur GitLab."));
    }
    let branch = match lab.get(&format!("{project}/repository/branches/{}", encode(&receipt.branch))).await {
        Ok(v) => v,
        Err(Failure::NotFound) => return Err(unsafe_("The published branch isn’t on GitLab anymore.", "La branche publiée n’est plus sur GitLab.")),
        Err(f) => return Err(f.into()),
    };
    let head = branch["commit"]["id"].as_str().unwrap_or_default();
    if branch["name"].as_str() != Some(receipt.branch.as_str()) || !head.eq_ignore_ascii_case(&receipt.commit) {
        return Err(unsafe_(
            "The branch on GitLab isn’t at the published commit anymore. Nothing will be created or overwritten.",
            "La branche sur GitLab n’est plus au commit publié. Rien ne sera créé ni écrasé.",
        ));
    }
    let merge_base = lab.merge_base(&couple, &target.default, &receipt.commit).await?.unwrap_or_default();
    let compare = lab.get(&format!("{project}/repository/compare?from={}&to={}", encode(&target.default), receipt.commit)).await?;
    let ahead_by = compare["commits"].as_array().map_or(0, Vec::len) as u64;
    if !super::draft::same_sha(&merge_base, &receipt.base) || ahead_by == 0 {
        return Err(unsafe_(
            "The default branch doesn’t contain the session base: the destination isn’t known. Nothing will be created.",
            "La branche par défaut ne contient pas la base de la session : la destination n’est pas connue. Rien ne sera créé.",
        ));
    }
    let found = lab.search(&couple, &couple, &receipt.branch).await?;
    if !found.is_empty() {
        return Err(DraftRefusal::Exists(found.len()));
    }
    Ok(DraftPlan {
        host: host.into(), task_id: receipt.task_id.clone(), receipt_seq: receipt.seq, owner: couple.0, repo: couple.1, head: receipt.branch.clone(), base: target.default,
        commit: head.to_ascii_lowercase(), merge_base, ahead_by, files: receipt.files, title, body, ready: request.ready, account: target.account,
        visibility: target.visibility, tools: tools.clone(),
    })
}

/// L'unique requête de création. GitLab dit « brouillon » par le titre.
pub(super) fn creation(plan: &DraftPlan) -> Write {
    let title = if plan.ready { plan.title.clone() } else { format!("Draft: {}", plan.title) };
    Write {
        method: "POST", path: format!("{}/merge_requests", project(&format!("{}/{}", plan.owner, plan.repo))),
        body: json!({ "source_branch": plan.head, "target_branch": plan.base, "title": title, "description": plan.body }),
    }
}

/// Envoie la création. L'instance a été vérifiée avant que l'intention ne soit écrite.
pub(super) async fn create(lab: &mut Lab<'_>, plan: &DraftPlan) -> Sent {
    match lab.glab.send(&creation(plan)).await {
        Ok(v) => Sent::Answered(v["iid"].as_u64()),
        Err(Trouble::Unreachable | Trouble::Unclear(_)) => Sent::Ambiguous(Trouble::Unreachable.text(lab.host)),
        Err(refused) => Sent::Refused(refused.text(lab.host).trim_end_matches('.').to_string()),
    }
}

/// Le titre sans ses marques de brouillon : `Draft:`, `[Draft]`, `(Draft)`, dans toute casse, même répétées.
fn undrafted(title: &str) -> &str {
    let mut title = title.trim_start();
    loop {
        let mark = ["draft:", "[draft]", "(draft)"].into_iter().find(|mark| title.get(..mark.len()).is_some_and(|start| start.eq_ignore_ascii_case(mark)));
        match mark {
            Some(mark) => title = title[mark.len()..].trim_start(),
            None => return title,
        }
    }
}

/// Retire la marque de brouillon de `shown`, la MR telle que la fiche la montre.
pub(super) async fn mark_ready(runner: &dyn ForgeRunner, tools: &ForgeTools, shown: &PrSnapshot, now_ms: i64) -> ReadyOutcome {
    let host = &shown.pr.host;
    let refuse = |f: Failure| ReadyOutcome::Refused(match f {
        Failure::Forbidden(e) | Failure::Unavailable(e) => e,
        Failure::NotFound => Trouble::NotFound.text(host),
    });
    let mut lab = match Lab::open(runner, tools, host).await {
        Ok(lab) => lab,
        Err(f) => return refuse(f),
    };
    match lab.account().await {
        Ok(account) if account == shown.account => {}
        Ok(account) => return ReadyOutcome::Refused(tr_format!("GitLab account changed ({} → {account}). Nothing was sent.", "Compte GitLab changé ({} → {account}). Rien n’est parti.", shown.account)),
        Err(f) => return refuse(f),
    }
    let read = || super::reread(runner, tools, &shown.pr, &shown.account, now_ms);
    let fresh = match read().await {
        Ok(Some(s)) if s.state != "OPEN" => return ReadyOutcome::Refused(tr("The merge request is no longer open.", "La merge request n’est plus ouverte.").into()),
        Ok(Some(s)) if s.head_sha != shown.head_sha => return ReadyOutcome::Refused(tr("The merge request received a commit. Refresh it first.", "La merge request a reçu un commit. Actualise-la d’abord.").into()),
        Ok(Some(s)) if !s.is_draft => return ReadyOutcome::Ready(s),
        Ok(Some(s)) => s,
        Ok(None) => return refuse(Failure::NotFound),
        Err(f) => return refuse(f),
    };
    let title = undrafted(&fresh.title);
    if title.is_empty() {
        return ReadyOutcome::Refused(tr("Its title is only a draft mark. Change it on GitLab.", "Son titre n’est qu’une marque de brouillon. Change-le sur GitLab.").into());
    }
    let write = Write { method: "PUT", path: format!("{}/merge_requests/{}", project(&shown.pr.path()), shown.pr.number), body: json!({ "title": title }) };
    let sent = lab.glab.send(&write).await;
    // L'état relu fait foi, quelle qu'ait été la réponse.
    match (read().await, sent) {
        (Ok(Some(s)), _) if !s.is_draft => ReadyOutcome::Ready(s),
        (_, Err(refused)) if !matches!(refused, Trouble::Unreachable | Trouble::Unclear(_)) => ReadyOutcome::Refused(refused.text(host)),
        _ => ReadyOutcome::Uncertain(tr("GitLab did not confirm the change. Refresh the merge request before trying again.", "GitLab n’a pas confirmé le changement. Actualise la merge request avant de réessayer.").into()),
    }
}

#[cfg(test)]
mod tests;
