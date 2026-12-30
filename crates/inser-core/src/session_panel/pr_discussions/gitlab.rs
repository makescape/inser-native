//! Les fils, approbations et l'état de fusion d'une merge request GitLab (US106).

use super::*;
use crate::session_panel::forge::glab::{Glab, Trouble, project};
use crate::session_panel::forge::{MergeReadiness, merge_status};

const PER_PAGE: u32 = 100;

fn gap(trouble: Trouble, host: &str) -> Gap {
    let text = trouble.text(host);
    match trouble {
        Trouble::Limited(_) => Gap::Throttled(text),
        Trouble::SignedOut | Trouble::Forbidden => Gap::Forbidden(text),
        _ => Gap::Unavailable(text),
    }
}

fn unexpected() -> Gap {
    Gap::Unavailable(tr("glab: unexpected discussions response", "glab : réponse inattendue pour les discussions").into())
}

fn username(v: &Value) -> Option<String> {
    v["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).map(str::to_string)
}

struct Lab<'a> {
    glab: Glab<'a>,
    key: &'a DiscussionKey,
}

impl Lab<'_> {
    async fn get(&mut self, path: &str) -> Result<(Value, bool), Gap> {
        self.glab.get(path).await.map_err(|t| gap(t, &self.key.pr.host))
    }

    fn mr(&self, rest: &str) -> String {
        format!("{}/merge_requests/{}{rest}", project(&self.key.pr.path()), self.key.pr.number)
    }

    /// `glab` lit-il encore avec le compte de la fiche ?
    async fn account(&mut self) -> Result<(), Gap> {
        let (user, _) = self.get("user").await?;
        match username(&user) {
            Some(account) if account == self.key.account => Ok(()),
            Some(_) => Err(Gap::AccountChanged(tr("The GitLab account changed since this merge request was read", "Le compte GitLab a changé depuis la lecture de cette merge request").into())),
            None => Err(unexpected()),
        }
    }

    async fn merge(&mut self, observe: &mut (dyn FnMut(&str) + Send)) -> Result<MergeState, Gap> {
        let path = self.mr("");
        let (v, _) = self.get(&path).await?;
        let same = v["web_url"].as_str().and_then(crate::session_panel::pr_link::gitlab::mr_from_url).is_some_and(|pr| pr.same(&self.key.pr));
        let (Some(head_sha), Some(base_ref), true) = (sha_of(&v["sha"]), v["target_branch"].as_str().filter(|b| !b.trim().is_empty()), same) else { return Err(unexpected()) };
        observe(&head_sha);
        let detail = v["detailed_merge_status"].as_str().filter(|s| s.len() <= 60 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).map(str::to_string);
        let mergeable = match detail.as_deref().map(|s| (s, merge_status(s).0)) {
            Some((_, MergeReadiness::Ready)) => Mergeability::Mergeable,
            Some(("conflict", _)) => Mergeability::Conflicting,
            _ => Mergeability::Unknown,
        };
        Ok(MergeState { mergeable, detail, base_ref: base_ref.into(), head_sha })
    }

    /// Fils du diff et commentaires généraux : GitLab les rend dans la même liste.
    async fn discussions(&mut self, threads: &mut Source<ReviewThread>, general: &mut Source<GeneralComment>, diffs: &[(String, String, String)]) {
        let mut gap = Some(Gap::Truncated(MAX_PAGES));
        for page in 1..=MAX_PAGES {
            let path = self.mr(&format!("/discussions?per_page={PER_PAGE}&page={page}"));
            let read = self.get(&path).await.and_then(|(v, more)| v.as_array().map(|list| (list.clone(), more)).ok_or_else(unexpected));
            let (list, more) = match read {
                Ok(read) => read,
                Err(e) => {
                    gap = Some(e);
                    break;
                }
            };
            (threads.pages, general.pages) = (page, page);
            for v in &list {
                // Les notes du système (commit ajouté, branche changée) ne sont pas des retours.
                let notes: Vec<&Value> = v["notes"].as_array().map(|n| n.iter().filter(|n| n["system"].as_bool() == Some(false)).collect()).unwrap_or_default();
                let Some(first) = notes.first() else { continue };
                if first["resolvable"].as_bool() == Some(true) {
                    threads.items.extend(thread(v["id"].as_str().unwrap_or_default(), &notes, self.key, diffs));
                } else {
                    general.items.extend(notes.iter().filter_map(|n| comment(n, self.key)));
                }
            }
            if !more {
                gap = None;
                break;
            }
        }
        (threads.gap, general.gap) = (gap.clone(), gap);
    }

    /// Approbations et demandes de changements. GitLab ne dit pas quel commit a été approuvé, mais retire
    /// lui-même celles qui ne valent plus si le projet le demande.
    async fn verdicts(&mut self) -> Source<Verdict> {
        let mut out = Source { items: Vec::new(), pages: 1, gap: None };
        let (approvals, reviewers) = (self.mr("/approvals"), self.mr("/reviewers"));
        let url = self.key.pr.url();
        let verdict = |id: u64, author: Option<String>, state: VerdictState, at: Option<i64>| {
            Verdict { id, url: url.clone(), author, state, commit: None, submitted_at_ms: at, body: String::new(), superseded: false, on_head: true }
        };
        match self.get(&approvals).await {
            Ok((v, _)) => out.items.extend(v["approved_by"].as_array().into_iter().flatten().filter_map(|a| Some(verdict(a["user"]["id"].as_u64()?, username(&a["user"]), VerdictState::Approved, time_ms(&a["approved_at"]))))),
            Err(e) => out.gap = Some(e),
        }
        match self.get(&reviewers).await {
            Ok((v, _)) => out.items.extend(v.as_array().into_iter().flatten().filter(|r| r["state"] == "requested_changes").filter_map(|r| Some(verdict(r["user"]["id"].as_u64()?, username(&r["user"]), VerdictState::ChangesRequested, None)))),
            Err(e) => out.gap = out.gap.or(Some(e)),
        }
        out
    }

    /// Chemin d'avant, d'après et texte du diff de chaque fichier, pour citer les lignes d'un fil. Sans lui, un fil
    /// reste lisible : son échec ne compte pas.
    async fn diffs(&mut self) -> Vec<(String, String, String)> {
        let path = self.mr(&format!("/diffs?per_page={PER_PAGE}"));
        let list = self.get(&path).await.map(|(v, _)| v).unwrap_or_default();
        let text = |v: &Value| v.as_str().map(str::to_string);
        list.as_array().into_iter().flatten().filter_map(|v| Some((text(&v["old_path"])?, text(&v["new_path"])?, text(&v["diff"])?))).collect()
    }
}

/// Une discussion : 40 chiffres hexadécimaux.
fn thread(id: &str, notes: &[&Value], key: &DiscussionKey, diffs: &[(String, String, String)]) -> Option<ReviewThread> {
    let (first, last) = (notes.first()?, notes.last()?);
    let id = sha_of(&Value::from(id))?;
    let position = &first["position"];
    let raw = position["new_path"].as_str().or(position["old_path"].as_str());
    let path = raw.map(|p| clean(p, 400));
    let anchor = |side: DiffSide, field: &str| line_of(&position[field]).map(|line| {
        let start = line_of(&position["line_range"]["start"][field]).filter(|start| *start < line);
        Anchor { start_line: start, line: Some(line), side, commit: sha_of(&position["head_sha"]) }
    });
    // Une ligne inchangée porte ses deux numéros : la tête l'emporte.
    let original = anchor(DiffSide::Right, "new_line").or_else(|| anchor(DiffSide::Left, "old_line"));
    let at_head = sha_of(&position["head_sha"]).as_deref() == Some(key.head_sha.as_str());
    let outdated = raw.is_some() && !at_head;
    let current = original.clone().filter(|_| at_head);
    let comment_id = first["id"].as_u64()?;
    Some(ReviewThread {
        id, comment_id: Some(comment_id), url: format!("{}#note_{comment_id}", key.pr.url()), author: username(&first["author"]),
        path_changed: path.as_deref() != raw || raw.is_none(), file_level: original.is_none(),
        excerpt: current.as_ref().and_then(|a| excerpt(diffs, raw?, a)).unwrap_or_default(),
        path: path.unwrap_or_else(|| tr("Whole merge request", "Toute la merge request").into()),
        resolved: notes.iter().filter(|n| n["resolvable"].as_bool() == Some(true)).all(|n| n["resolved"].as_bool() == Some(true)),
        outdated, resolved_by: username(&first["resolved_by"]), current, original, body: clean(first["body"].as_str().unwrap_or_default(), MAX_BODY),
        comments: u32::try_from(notes.len()).unwrap_or(u32::MAX), last_at_ms: time_ms(&last["updated_at"]), last_author: username(&last["author"]), carried: false,
    })
}

fn comment(v: &Value, key: &DiscussionKey) -> Option<GeneralComment> {
    let id = v["id"].as_u64()?;
    Some(GeneralComment {
        id, url: format!("{}#note_{id}", key.pr.url()), author: username(&v["author"]), body: clean(v["body"].as_str().unwrap_or_default(), MAX_BODY),
        created_at_ms: time_ms(&v["created_at"]), updated_at_ms: time_ms(&v["updated_at"]),
    })
}

/// Les dernières lignes du diff jusqu'à celle du fil.
fn excerpt(diffs: &[(String, String, String)], path: &str, anchor: &Anchor) -> Option<String> {
    let (_, _, diff) = diffs.iter().find(|(old, new, _)| if anchor.side == DiffSide::Right { new == path } else { old == path || new == path })?;
    let (mut old, mut new) = (0u32, 0u32);
    let mut said: Vec<&str> = Vec::new();
    for line in diff.lines() {
        if let Some(head) = line.strip_prefix("@@ -") {
            let start = |part: &str| part.split([',', ' ']).next().and_then(|n| n.parse::<u32>().ok());
            (old, new) = (start(head)?.max(1), head.split_once('+').and_then(|(_, rest)| start(rest))?.max(1));
            said.clear();
            continue;
        }
        said.push(line);
        let (is_old, is_new) = (!line.starts_with('+'), !line.starts_with('-'));
        let here = if anchor.side == DiffSide::Right { is_new.then_some(new) } else { is_old.then_some(old) };
        if here == anchor.line {
            let kept = &said[said.len().saturating_sub(MAX_EXCERPT_LINES)..];
            return Some(clean(&kept.join("\n"), MAX_BODY));
        }
        old += u32::from(is_old);
        new += u32::from(is_new);
    }
    None
}

pub(super) async fn read(runner: &dyn ForgeRunner, tools: &ForgeTools, request: &DiscussionRequest, now_ms: i64, on_head: &(dyn Fn(&str) + Sync)) -> DiscussionReport {
    let key = &request.key;
    let mut report = DiscussionReport::unread(key.clone(), now_ms);
    let glab = match Glab::open(runner, tools, &key.pr.host, now_ms).await {
        Ok(glab) => glab,
        Err(trouble) => {
            fail_all(&mut report, gap(trouble, &key.pr.host));
            return report;
        }
    };
    let mut lab = Lab { glab, key };
    let mut moved = None;
    let mut observe = |head: &str| {
        on_head(head);
        if head != key.head_sha {
            moved = Some(head.to_string());
        }
    };
    let mut refused = lab.account().await.err();
    if refused.is_none() {
        report.merge = lab.merge(&mut observe).await;
        let diffs = lab.diffs().await;
        let (mut threads, mut general) = (Source::default(), Source::default());
        lab.discussions(&mut threads, &mut general, &diffs).await;
        (report.threads, report.general) = (threads, general);
        report.verdicts = lab.verdicts().await;
        // La tête et le compte relus : ne jamais attribuer ces textes à un autre lecteur ni à un autre commit.
        report.merge = lab.merge(&mut observe).await;
        refused = lab.account().await.err().or_else(|| report.gaps().into_iter().map(|(_, g)| g).find(|g| matches!(g, Gap::Throttled(_) | Gap::Forbidden(_))).cloned());
    }
    if let Some(gap) = refused {
        report = DiscussionReport::unread(key.clone(), now_ms);
        report.head_moved_unverified = moved.is_some();
        fail_all(&mut report, gap);
        report.retry_after_ms = lab.glab.not_before;
        return report;
    }
    report.head_moved = moved;
    report.local = match request.folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        Some(folder) => read_local_version(runner, tools, folder).await,
        None => Err(tr("No session folder", "Aucun dossier de session").into()),
    };
    report
}

#[cfg(test)]
mod tests;
