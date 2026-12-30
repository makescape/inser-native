//! DEV-INS-92 · La PR d'une branche que l'app vient de pousser, avec `gh`, sans le harness.
//!
//! [`read_forge`] dit avant tout envoi où irait la PR (dépôt, branche par défaut, visibilité,
//! compte) et si la branche en a déjà une. [`open_pull`] réutilise la création de la PR
//! ([`super::draft`]) : tout est relu, une intention durable précède l'unique requête, une
//! réponse perdue se cherche avant tout nouvel envoi et la PR n'est annoncée qu'une fois relue.
//! Une PR qui existe déjà est rendue telle quelle.

use std::path::PathBuf;
use std::time::Duration;

use super::super::forge::ForgeKind;
use super::super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, PrSnapshot, PublishedLink};
use super::draft::{DraftJournal, DraftOutcome, DraftRefusal, DraftRequest, create_draft, plan_draft};
use super::{Failure, PublishReceipt, Reader, encode, gitlab, kind_of, is_sha, reread, same_source, valid_branch};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// GitHub peut mettre quelques secondes à montrer une branche qu'il vient de recevoir.
const SETTLE: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];

/// Le dépôt visé, tel qu'il est montré avant l'accord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// `github.com`, ou l'instance GitLab.
    pub host: String,
    pub owner: String,
    pub repo: String,
    /// La cible de la PR.
    pub default: String,
    /// `public`, `private` ou `internal`.
    pub visibility: String,
    pub account: String,
}

impl Repository {
    pub fn label(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// Ce que GitHub permet pour cette branche.
#[derive(Clone, Debug, PartialEq, Eq)]
// Valeur de passage, une par ouverture : la mettre en boîte n'y gagnerait rien.
#[allow(clippy::large_enum_variant)]
pub enum Forge {
    /// `pr` : la PR de la branche, ouverte de préférence.
    Ready { repository: Repository, pr: Option<PrSnapshot> },
    /// Aucune PR possible d'ici, avec la raison. Commit et push restent permis.
    Unavailable(String),
}

fn reason(f: Failure) -> String {
    match f {
        Failure::Forbidden(e) | Failure::Unavailable(e) => e,
        Failure::NotFound => tr(
            "GitHub does not show this repository to the account gh uses.",
            "GitHub ne montre pas ce dépôt au compte utilisé par gh.",
        )
        .into(),
    }
}

/// Lit où irait la PR de `branch` poussée sur `remote`. Lecture seule.
pub async fn read_forge(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    folder: PathBuf,
    remote: &str,
    branch: Option<&str>,
    now_ms: i64,
) -> Forge {
    let mut reader = Reader { runner, tools, folder: Some(folder), lab: None };
    match read_ready(&mut reader, remote, branch, now_ms).await {
        Ok(ready) => ready,
        Err(why) => Forge::Unavailable(kind_of(reader.lab.as_ref()).words(why)),
    }
}

async fn read_ready(reader: &mut Reader<'_>, remote: &str, branch: Option<&str>, now_ms: i64) -> Result<Forge, String> {
    let remotes = reader.remotes(remote).await.map_err(reason)?;
    let Some((_, owner, repo)) = remotes.iter().find(|(name, _, _)| name == remote).cloned() else {
        return Err(tr_format!(
            "The remote {remote} is not a github.com repository: Inser can push the branch, not open a pull request.",
            "Le distant {remote} n’est pas un dépôt github.com : Inser peut pousser la branche, pas ouvrir de pull request."
        ));
    };
    if remotes.iter().any(|(_, o, r)| !o.eq_ignore_ascii_case(&owner) || !r.eq_ignore_ascii_case(&repo)) {
        return Err(tr(
            "This folder has several GitHub repositories. Inser can push the branch: open the pull request on GitHub.",
            "Ce dossier a plusieurs dépôts GitHub. Inser peut pousser la branche : ouvre la pull request sur GitHub.",
        )
        .into());
    }
    if let Some(host) = reader.lab.clone() {
        let couple = (owner, repo);
        let mut lab = gitlab::Lab::open(reader.runner, reader.tools, &host).await.map_err(reason)?;
        let account = lab.account().await.map_err(reason)?;
        let repository = lab.repository(&couple, account).await.map_err(reason)??;
        let pr = match branch.filter(|b| valid_branch(b) && *b != repository.default) {
            Some(b) => existing(reader, &couple, b, &repository.account, now_ms).await.map_err(reason)?.into_iter().next(),
            None => None,
        };
        return Ok(Forge::Ready { repository, pr });
    }
    let account = reader.account().await.map_err(reason)?;
    let info = reader.get(&format!("repos/{owner}/{repo}")).await.map_err(reason)?;
    if info["archived"].as_bool() == Some(true) {
        return Err(tr("This GitHub repository is archived.", "Ce dépôt GitHub est archivé.").into());
    }
    if info["permissions"]["push"].as_bool() != Some(true) {
        return Err(tr_format!(
            "{account} cannot write to {owner}/{repo} on GitHub.",
            "{account} ne peut pas écrire dans {owner}/{repo} sur GitHub."
        ));
    }
    if info["fork"].as_bool() != Some(false) {
        return Err(tr(
            "This repository is a fork. Inser can push the branch: open the pull request on GitHub.",
            "Ce dépôt est un fork. Inser peut pousser la branche : ouvre la pull request sur GitHub.",
        )
        .into());
    }
    let visibility = match (info["visibility"].as_str(), info["private"].as_bool()) {
        (Some(v @ ("public" | "private" | "internal")), _) => v,
        (None, Some(true)) => "private",
        (None, Some(false)) => "public",
        _ => return Err(tr("GitHub did not say who can see this repository.", "GitHub n’a pas dit qui voit ce dépôt.").into()),
    };
    let default = info["default_branch"].as_str().filter(|b| valid_branch(b)).ok_or_else(|| {
        tr("The default branch of this repository is unknown.", "La branche par défaut de ce dépôt est inconnue.").to_string()
    })?;
    let pr = match branch.filter(|b| valid_branch(b) && *b != default) {
        Some(b) => existing(reader, &(owner.clone(), repo.clone()), b, &account, now_ms).await.map_err(reason)?.into_iter().next(),
        None => None,
    };
    Ok(Forge::Ready { repository: Repository { host: FORGE_HOST.into(), default: default.into(), visibility: visibility.into(), owner, repo, account }, pr })
}

/// Les PR de la branche, relues : les ouvertes d'abord, puis les plus récentes.
async fn existing(
    reader: &Reader<'_>,
    couple: &(String, String),
    branch: &str,
    account: &str,
    now_ms: i64,
) -> Result<Vec<PrSnapshot>, Failure> {
    let mut found = Vec::new();
    for pr in reader.search(couple, couple, branch).await? {
        if let Some(s) = reread(reader.runner, reader.tools, &pr, account, now_ms).await?.filter(|s| same_source(s, couple, branch)) {
            found.push(s);
        }
    }
    found.sort_by_key(|s| (s.state != "OPEN", std::cmp::Reverse(s.pr.number)));
    Ok(found)
}

/// La PR à ouvrir pour une branche déjà poussée, telle qu'elle a été relue et confirmée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub task_id: String,
    pub folder: PathBuf,
    pub remote: String,
    pub branch: String,
    /// Le commit poussé, complet.
    pub commit: String,
    pub files: usize,
    /// Le dépôt montré : un autre arrête tout.
    pub repository: Repository,
    pub title: String,
    pub body: String,
    /// Prête pour la revue, et non en brouillon.
    pub ready: bool,
}

/// Ouvre la PR confirmée, ou rend celle que la branche a déjà.
pub async fn open_pull(
    runner: &dyn ForgeRunner,
    tools: &ForgeTools,
    journal: &dyn DraftJournal,
    wanted: &Wanted,
    now_ms: i64,
) -> DraftOutcome {
    let kind = ForgeKind::of_host(&wanted.repository.host);
    open(runner, tools, journal, wanted, now_ms).await.spoken(kind)
}

async fn open(runner: &dyn ForgeRunner, tools: &ForgeTools, journal: &dyn DraftJournal, wanted: &Wanted, now_ms: i64) -> DraftOutcome {
    let shown = &wanted.repository;
    let lab = (ForgeKind::of_host(&shown.host) == ForgeKind::GitLab).then(|| shown.host.clone());
    let reader = Reader { runner, tools, folder: Some(wanted.folder.clone()), lab };
    // L'ancêtre commun vient de GitHub : la copie locale de la cible peut être ancienne.
    let endpoint = format!(
        "repos/{}/{}/compare/{}...{}",
        shown.owner,
        shown.repo,
        encode(&shown.default).replace("%2F", "/"),
        wanted.commit
    );
    let couple = (shown.owner.clone(), shown.repo.clone());
    let common = || async {
        match &reader.lab {
            None => reader.get(&endpoint).await.map(|v| v["merge_base_commit"]["sha"].as_str().map(str::to_string)),
            Some(host) => {
                let found = gitlab::Lab::open(runner, tools, host).await?.merge_base(&couple, &shown.default, &wanted.commit).await?;
                found.map(Some).ok_or(Failure::NotFound)
            }
        }
    };
    let mut waits = SETTLE.iter();
    let compare = loop {
        match common().await {
            Ok(v) => break v,
            Err(Failure::NotFound) => match waits.next() {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => {
                    return DraftOutcome::Refused(
                        tr(
                            "GitHub does not show the pushed commit yet. Try again in a moment.",
                            "GitHub ne montre pas encore le commit poussé. Réessaie dans un instant.",
                        )
                        .into(),
                    );
                }
            },
            Err(f) => return DraftOutcome::Refused(reason(f)),
        }
    };
    let base = compare.filter(|s| is_sha(s)).unwrap_or_default();
    let request = DraftRequest {
        folder: Some(wanted.folder.clone()),
        receipt: PublishReceipt {
            seq: 0,
            ts_ms: now_ms,
            task_id: wanted.task_id.clone(),
            branch: wanted.branch.clone(),
            commit: wanted.commit.clone(),
            base,
            checkpoint: String::new(),
            remote: wanted.remote.clone(),
            files: wanted.files,
            link: PublishedLink::Missing,
        },
        account: shown.account.clone(),
        title: wanted.title.clone(),
        body: wanted.body.clone(),
        ready: wanted.ready,
    };
    let mut waits = SETTLE.iter().take(2);
    let plan = loop {
        match plan_draft(runner, tools, &request).await {
            Ok(plan) => break plan,
            Err(DraftRefusal::Exists(_)) => {
                let couple = (shown.owner.clone(), shown.repo.clone());
                return match existing(&reader, &couple, &wanted.branch, &shown.account, now_ms).await {
                    Ok(mut list) => match list.iter().filter(|s| s.state == "OPEN").count() {
                        0 | 1 if !list.is_empty() => DraftOutcome::Found(list.remove(0)),
                        0 => DraftOutcome::Refused(DraftRefusal::Exists(1).text()),
                        _ => DraftOutcome::Several(list),
                    },
                    Err(f) => DraftOutcome::Uncertain(reason(f)),
                };
            }
            // La branche vient d'arriver : GitHub peut encore répondre avec son état d'avant.
            Err(refusal @ DraftRefusal::Unsafe(_)) => match waits.next() {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return DraftOutcome::Refused(refusal.text()),
            },
            Err(refusal) => return DraftOutcome::Refused(refusal.text()),
        }
    };
    let same = plan.host == shown.host
        && plan.owner.eq_ignore_ascii_case(&shown.owner)
        && plan.repo.eq_ignore_ascii_case(&shown.repo)
        && plan.base == shown.default
        && plan.visibility == shown.visibility
        && plan.commit.eq_ignore_ascii_case(&wanted.commit);
    if !same {
        return DraftOutcome::Changed(
            tr(
                "The repository changed on GitHub since you reviewed it. The branch is pushed, no pull request was opened: review it again.",
                "Le dépôt a changé sur GitHub depuis ta relecture. La branche est poussée, aucune pull request n’est ouverte : relis avant de confirmer.",
            )
            .into(),
        );
    }
    create_draft(runner, tools, journal, &request, &plan, now_ms).await
}

/// Titre et description tels que git et GitHub les acceptent : un titre sur une ligne, aucune
/// tabulation ni caractère de commande.
pub fn clean_message(title: &str, body: &str) -> (String, String) {
    let title: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let body: String = body.replace("\r\n", "\n").replace('\t', "    ").chars().filter(|c| !c.is_control() || *c == '\n').collect();
    (title, body.trim().to_string())
}

#[cfg(test)]
mod tests;
