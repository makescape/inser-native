//! Forge GitHub factice d'US16, en mémoire : une PR, ses droits, son diff, ses revues et ses
//! fils. Elle compte séparément les lectures et les mutations, garde chaque requête reçue
//! (pour vérifier qu'aucun texte privé ne part) et peut perdre ou refuser un accusé.
//! Utilisée par les tests et, sous `automation` seulement, par la recette
//! ([`super::PublicForge::recette`]). Aucune commande réelle.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{RESOLVE_MUTATION, REOPEN_MUTATION, THREAD_QUERY};
use crate::backend::{BackendError, ExecOutput, ExecRequest};
use crate::session_panel::pr_link::ForgeRunner;

/// Ce que la forge fait de la prochaine mutation d'un type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// L'effet a lieu, l'accusé se perd (délai dépassé).
    LoseAck,
    /// L'effet a lieu pour les `n` premières notes seulement, l'accusé se perd.
    Partial(usize),
    /// Rien n'a lieu, la forge refuse avec ce statut HTTP.
    Reject(u16),
    /// Rien n'a lieu, la commande dépasse son délai.
    LostBeforeEffect,
    /// La forge répond 200 sans appliquer l'effet : un 2xx ne prouve rien.
    AckWithoutEffect,
    /// L'effet a lieu avec un corps différent de celui envoyé, accusé normal.
    Tamper,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeComment {
    pub id: u64,
    pub user: String,
    pub path: String,
    pub line: u32,
    pub side: String,
    pub start_line: Option<u32>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeReview {
    pub id: u64,
    pub user: String,
    pub state: String,
    pub body: String,
    pub commit: String,
    pub comments: Vec<FakeComment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeThread {
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub can_resolve: bool,
    pub can_unresolve: bool,
    pub can_reply: bool,
    pub path: String,
    pub comments: Vec<FakeComment>,
}

/// L'état de la forge factice.
#[derive(Clone, Debug)]
pub struct World {
    pub viewer: String,
    pub author: String,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub head: String,
    pub base_ref: String,
    pub open: bool,
    /// `admin`, `maintain`, `push`, `triage`, `pull` ; `None` : non fourni.
    pub permissions: Option<[bool; 5]>,
    pub files: Vec<(String, Option<String>)>,
    pub reviews: Vec<FakeReview>,
    pub threads: Vec<FakeThread>,
    pub next_id: u64,
    pub cut_review: VecDeque<Cut>,
    pub cut_reply: VecDeque<Cut>,
    pub cut_resolve: VecDeque<Cut>,
    /// La tête passe à cette révision juste après la prochaine mutation (édition concurrente).
    pub head_after_mutation: Option<String>,
    /// Lectures perdues (délai dépassé) après la première mutation : lecture de contrôle impossible.
    pub fail_reads_after_mutation: u32,
    /// Lectures perdues dont l'adresse contient ce texte.
    pub lost_reads: Option<&'static str>,
    /// Commentaires que la liste de la PR ne montre pas encore.
    pub late_comments: Vec<u64>,
    /// Commentaires que la liste de la revue ne montre pas encore.
    pub late_in_review: Vec<u64>,
    pub reads: u32,
    pub mutations: Vec<String>,
    /// Chaque requête reçue : arguments puis entrée standard.
    pub requests: Vec<String>,
}

/// La tête de la PR 12 de acme/app dans les fixtures US11 et US13.
pub fn recette_head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

/// Un diff de `src/App.tsx` : côté tête, lignes 1 à 8 ; côté base, 1 à 6.
pub const APP_PATCH: &str = "@@ -1,6 +1,8 @@\n l1\n-l2\n+n2\n+n3\n l3\n l4\n l5\n+n7\n l6";

fn comment(id: u64, user: &str, path: &str, line: u32, body: &str) -> FakeComment {
    FakeComment {
        id,
        user: user.into(),
        path: path.into(),
        line,
        side: "RIGHT".into(),
        start_line: None,
        body: body.into(),
    }
}

impl World {
    /// La PR acme/app#12 relue par `synth-user` ; `author_is_viewer` : `synth-user` en est l'auteur.
    pub fn recette(author_is_viewer: bool) -> Self {
        let thread = |n: u64, path: &str, resolved: bool, outdated: bool| FakeThread {
            id: format!("PRRT_demo{n}"),
            resolved,
            outdated,
            can_resolve: !resolved,
            can_unresolve: resolved,
            can_reply: true,
            path: path.into(),
            comments: vec![comment(
                700 + n,
                "synth-reviewer",
                path,
                6,
                &format!("Synthetic review request {n}"),
            )],
        };
        Self {
            viewer: "synth-user".into(),
            author: if author_is_viewer {
                "synth-user".into()
            } else {
                "synth-author".into()
            },
            owner: "acme".into(),
            repo: "app".into(),
            number: 12,
            head: recette_head(),
            base_ref: "main".into(),
            open: true,
            permissions: Some([false, false, true, true, true]),
            files: vec![
                ("src/App.tsx".into(), Some(APP_PATCH.into())),
                ("assets/logo.png".into(), None),
            ],
            reviews: vec![FakeReview {
                id: 1,
                user: "synth-reviewer".into(),
                state: "CHANGES_REQUESTED".into(),
                body: "Synthetic verdict".into(),
                commit: recette_head(),
                comments: vec![],
            }],
            threads: vec![
                thread(1, "src/App.tsx", false, false),
                thread(2, "src-tauri/src/lib.rs", true, false),
                thread(3, "src/old_name.rs", false, true),
            ],
            next_id: 9_000,
            cut_review: VecDeque::new(),
            cut_reply: VecDeque::new(),
            cut_resolve: VecDeque::new(),
            head_after_mutation: None,
            fail_reads_after_mutation: 0,
            lost_reads: None,
            late_comments: Vec::new(),
            late_in_review: Vec::new(),
            reads: 0,
            mutations: Vec::new(),
            requests: Vec::new(),
        }
    }

    fn pr_json(&self) -> Value {
        json!({
            "number": self.number,
            "state": if self.open { "open" } else { "closed" },
            "html_url": format!("https://github.com/{}/{}/pull/{}", self.owner, self.repo, self.number),
            "user": {"login": self.author},
            "base": {"ref": self.base_ref, "repo": {"name": self.repo, "owner": {"login": self.owner}}},
            "head": {"sha": self.head}
        })
    }

    fn commentable(&self, path: &str, side: &str, line: u32) -> bool {
        let Some((_, Some(patch))) = self.files.iter().find(|(p, _)| p == path) else {
            return false;
        };
        super::parse_patch(patch).is_some_and(|hunks| {
            hunks.iter().any(|h| {
                if side == "LEFT" {
                    h.left.contains(&line)
                } else {
                    h.right.contains(&line)
                }
            })
        })
    }

    fn review_json(&self, r: &FakeReview) -> Value {
        json!({
            "id": r.id,
            "user": {"login": r.user},
            "state": r.state,
            "body": r.body,
            "commit_id": r.commit,
            "html_url": format!("https://github.com/{}/{}/pull/{}#pullrequestreview-{}", self.owner, self.repo, self.number, r.id)
        })
    }

    fn page<T: Clone>(items: &[T], query: &str) -> Option<Vec<T>> {
        let mut per = None;
        let mut page = None;
        for part in query.split('&') {
            if let Some(v) = part.strip_prefix("per_page=") {
                per = v.parse::<usize>().ok();
            } else if let Some(v) = part.strip_prefix("page=") {
                page = v.parse::<usize>().ok();
            }
        }
        let (per, page) = (per?, page?);
        Some(
            items
                .iter()
                .skip(per * (page.checked_sub(1)?))
                .take(per)
                .cloned()
                .collect(),
        )
    }

    fn get(&self, endpoint: &str) -> Option<Value> {
        let (path, query) = endpoint.split_once('?').unwrap_or((endpoint, ""));
        let base = format!("repos/{}/{}", self.owner, self.repo);
        let pull = format!("{base}/pulls/{}", self.number);
        if path == "user" {
            return Some(json!({"login": self.viewer}));
        }
        if path == base {
            let mut v = json!({"full_name": format!("{}/{}", self.owner, self.repo)});
            if let Some([admin, maintain, push, triage, pull]) = self.permissions {
                v["permissions"] = json!({"admin": admin, "maintain": maintain, "push": push, "triage": triage, "pull": pull});
            }
            return Some(v);
        }
        if path == pull {
            return Some(self.pr_json());
        }
        if path == format!("{pull}/files") {
            let files: Vec<Value> = self
                .files
                .iter()
                .map(|(p, patch)| match patch {
                    Some(patch) => json!({"filename": p, "status": "modified", "patch": patch}),
                    None => json!({"filename": p, "status": "modified"}),
                })
                .collect();
            return Self::page(&files, query).map(Value::Array);
        }
        if path == format!("{pull}/reviews") {
            let list: Vec<Value> = self.reviews.iter().map(|r| self.review_json(r)).collect();
            return Self::page(&list, query).map(Value::Array);
        }
        if let Some(id) = path
            .strip_prefix(&format!("{pull}/reviews/"))
            .and_then(|rest| rest.strip_suffix("/comments"))
        {
            let review = self.reviews.iter().find(|r| r.id.to_string() == id)?;
            // GitHub n'y donne ni ligne ni côté, seulement une position dans le diff (relevé le 31/12/2026).
            let list: Vec<Value> = review.comments.iter().filter(|c| !self.late_in_review.contains(&c.id)).map(|c| self.comment_json(review.id, c)).collect();
            return Self::page(&list, query).map(Value::Array);
        }
        if path == format!("{pull}/comments") {
            let threads = self.threads.iter().flat_map(|t| &t.comments).map(|c| (1, true, c));
            let reviews = self.reviews.iter().filter(|r| r.state != "PENDING")
                .flat_map(|r| r.comments.iter().map(move |c| (r.id, r.commit == self.head, c)));
            let mut list: Vec<Value> = threads
                .chain(reviews)
                .filter(|(_, _, c)| !self.late_comments.contains(&c.id))
                .map(|(review, current, c)| {
                    let mut v = self.comment_json(review, c);
                    // La ligne d'origine reste ; l'actuelle se perd quand un push a changé le passage.
                    v["original_line"] = json!(c.line);
                    v["original_start_line"] = json!(c.start_line);
                    v["line"] = json!(current.then_some(c.line));
                    v["start_line"] = json!(c.start_line.filter(|_| current));
                    v["side"] = json!(c.side);
                    v["start_side"] = json!(c.start_line.map(|_| c.side.clone()));
                    v
                })
                .collect();
            // Du plus ancien au plus récent, sauf demande contraire (vérifié sur GitHub le 31/12/2026).
            list.sort_by_key(|c| c["id"].as_u64());
            if query.starts_with("sort=created&direction=desc&") {
                list.reverse();
            }
            return Self::page(&list, query).map(Value::Array);
        }
        None
    }

    /// Ce que les deux listes de commentaires ont en commun.
    fn comment_json(&self, review: u64, c: &FakeComment) -> Value {
        json!({
            "id": c.id, "pull_request_review_id": review, "user": {"login": c.user}, "path": c.path, "position": c.line, "original_position": c.line,
            "body": c.body, "html_url": format!("https://github.com/{}/{}/pull/{}#discussion_r{}", self.owner, self.repo, self.number, c.id)
        })
    }

    fn thread_json(&self, id: &str) -> Value {
        let node = self.threads.iter().find(|t| t.id == id).map(|t| {
            let first = t.comments.first().map(|c| c.id);
            let last: Vec<Value> = t
                .comments
                .iter()
                .rev()
                .take(50)
                .rev()
                .map(|c| json!({"fullDatabaseId": c.id, "url": format!("https://github.com/{}/{}/pull/{}#discussion_r{}", self.owner, self.repo, self.number, c.id), "body": c.body, "author": {"login": c.user}}))
                .collect();
            json!({
                "id": t.id, "isResolved": t.resolved, "isOutdated": t.outdated,
                "viewerCanResolve": t.can_resolve, "viewerCanUnresolve": t.can_unresolve, "viewerCanReply": t.can_reply,
                "path": t.path,
                "pullRequest": {"number": self.number, "headRefOid": self.head, "repository": {"nameWithOwner": format!("{}/{}", self.owner, self.repo)}},
                "first": {"nodes": [{"fullDatabaseId": first}]},
                "comments": {"totalCount": t.comments.len(), "nodes": last}
            })
        });
        json!({"data": {"viewer": {"login": self.viewer}, "node": node}})
    }

    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Applique une mutation ; `Err(status)` : refusée sans effet.
    fn create_review(&mut self, input: &Value, keep: Option<usize>) -> Result<Value, u16> {
        let event = input["event"].as_str().ok_or(422u16)?;
        let state = match event {
            "APPROVE" => "APPROVED",
            "REQUEST_CHANGES" => "CHANGES_REQUESTED",
            "COMMENT" => "COMMENTED",
            _ => return Err(422),
        };
        if event != "COMMENT" && self.author == self.viewer {
            return Err(422);
        }
        let notes = input["comments"].as_array().cloned().unwrap_or_default();
        for n in &notes {
            let side = n["side"].as_str().unwrap_or("RIGHT");
            let line = n["line"].as_u64().unwrap_or(0) as u32;
            if !self.commentable(n["path"].as_str().unwrap_or_default(), side, line) {
                return Err(422);
            }
        }
        let id = self.next();
        let mut comments = Vec::new();
        for n in notes.iter().take(keep.unwrap_or(usize::MAX)) {
            comments.push(FakeComment {
                id: self.next(),
                user: self.viewer.clone(),
                path: n["path"].as_str().unwrap_or_default().into(),
                line: n["line"].as_u64().unwrap_or(0) as u32,
                side: n["side"].as_str().unwrap_or("RIGHT").into(),
                start_line: n["start_line"].as_u64().map(|v| v as u32),
                body: n["body"].as_str().unwrap_or_default().into(),
            });
        }
        let review = FakeReview {
            id,
            user: self.viewer.clone(),
            state: state.into(),
            body: input["body"].as_str().unwrap_or_default().into(),
            commit: input["commit_id"].as_str().unwrap_or_default().into(),
            comments,
        };
        let out = self.review_json(&review);
        self.reviews.push(review);
        Ok(out)
    }

    fn reply(&mut self, comment_id: u64, input: &Value) -> Result<Value, u16> {
        let body = input["body"].as_str().ok_or(422u16)?.to_string();
        let id = self.next();
        let viewer = self.viewer.clone();
        let thread = self
            .threads
            .iter_mut()
            .find(|t| t.comments.first().is_some_and(|c| c.id == comment_id))
            .ok_or(404u16)?;
        if !thread.can_reply {
            return Err(403);
        }
        let path = thread.path.clone();
        thread
            .comments
            .push(comment(id, &viewer, &path, 6, &body));
        Ok(json!({"id": id, "body": body, "user": {"login": viewer}}))
    }

    fn set_resolved(&mut self, id: &str, resolved: bool) -> Result<Value, u16> {
        let thread = self.threads.iter_mut().find(|t| t.id == id).ok_or(404u16)?;
        let allowed = if resolved {
            thread.can_resolve
        } else {
            thread.can_unresolve
        };
        if !allowed {
            return Err(403);
        }
        thread.resolved = resolved;
        thread.can_resolve = !resolved;
        thread.can_unresolve = resolved;
        Ok(json!({"data": {"thread": {"thread": {"id": id, "isResolved": resolved}}}}))
    }
}

/// La forge partagée entre le test et le code testé.
#[derive(Clone)]
pub struct FakeForge(pub Arc<Mutex<World>>);

impl FakeForge {
    pub fn new(world: World) -> Self {
        Self(Arc::new(Mutex::new(world)))
    }

    pub fn world(&self) -> std::sync::MutexGuard<'_, World> {
        match self.0.lock() {
            Ok(w) => w,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn reply(status: u16, body: &Value) -> ExecOutput {
    let text = format!(
        "HTTP/2.0 {status} X\r\nContent-Type: application/json\r\n\r\n{body}"
    );
    ExecOutput {
        stdout: text.into_bytes(),
        stderr: if (200..300).contains(&status) {
            vec![]
        } else {
            format!("gh: HTTP {status}").into_bytes()
        },
        code: Some(if (200..300).contains(&status) { 0 } else { 1 }),
        timed_out: false,
        cancelled: false,
    }
}

fn lost() -> ExecOutput {
    ExecOutput {
        stdout: vec![],
        stderr: vec![],
        code: None,
        timed_out: true,
        cancelled: false,
    }
}

#[async_trait]
impl ForgeRunner for FakeForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut w = self.world();
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        let input = request
            .stdin
            .as_ref()
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .unwrap_or_default();
        w.requests.push(format!("{} {}\n{input}", request.program, args.join(" ")));
        let parsed: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
        let effect = |w: &mut World,
                      cut: Option<Cut>,
                      apply: &mut dyn FnMut(&mut World, Option<usize>) -> Result<Value, u16>|
         -> ExecOutput {
            let out = match cut {
                Some(Cut::Reject(status)) => return reply(status, &json!({"message": "Refused"})),
                Some(Cut::LostBeforeEffect) => return lost(),
                Some(Cut::AckWithoutEffect) => return reply(200, &json!({"id": 1, "state": "OK"})),
                Some(Cut::Partial(n)) => apply(w, Some(n)).map(|_| None),
                Some(Cut::LoseAck) => apply(w, None).map(|_| None),
                Some(Cut::Tamper) | None => apply(w, None).map(Some),
            };
            if let Some(head) = w.head_after_mutation.take() {
                w.head = head;
            }
            match out {
                Ok(Some(v)) => reply(200, &v),
                Ok(None) => lost(),
                Err(status) => reply(status, &json!({"message": "Validation Failed"})),
            }
        };
        let reads_lost = !w.mutations.is_empty() && w.fail_reads_after_mutation > 0 && !args.contains(&"POST") && !args.iter().any(|a| *a == format!("query={RESOLVE_MUTATION}") || *a == format!("query={REOPEN_MUTATION}"));
        if reads_lost {
            w.fail_reads_after_mutation -= 1;
            return Ok(lost());
        }
        let out = match args.as_slice() {
            ["api", "--method", "GET", "--hostname", "github.com", "--include", endpoint] => {
                w.reads += 1;
                if w.lost_reads.is_some_and(|part| endpoint.contains(part)) {
                    return Ok(lost());
                }
                match w.get(endpoint) {
                    Some(v) => reply(200, &v),
                    None => reply(404, &json!({"message": "Not Found"})),
                }
            }
            ["api", "--method", "POST", "--hostname", "github.com", "--include", endpoint, "--input", "-"] => {
                w.mutations.push(endpoint.to_string());
                if endpoint.ends_with("/reviews") {
                    let cut = w.cut_review.pop_front();
                    let mut input = parsed.clone();
                    if cut == Some(Cut::Tamper) {
                        input["body"] = json!(format!("{} (edited by the forge)", input["body"].as_str().unwrap_or_default()));
                    }
                    effect(&mut w, cut, &mut |w, keep| w.create_review(&input, keep))
                } else if let Some(id) = endpoint
                    .rsplit_once("/comments/")
                    .and_then(|(_, rest)| rest.strip_suffix("/replies"))
                    .and_then(|id| id.parse::<u64>().ok())
                {
                    let cut = w.cut_reply.pop_front();
                    effect(&mut w, cut, &mut |w, _| w.reply(id, &parsed))
                } else {
                    reply(404, &json!({"message": "Not Found"}))
                }
            }
            ["api", "graphql", "--hostname", "github.com", "--include", "-f", query, "-f", id] => {
                let query = query.strip_prefix("query=").unwrap_or_default();
                let id = id.strip_prefix("id=").unwrap_or_default().to_string();
                if query == THREAD_QUERY {
                    w.reads += 1;
                    reply(200, &w.thread_json(&id))
                } else if query == RESOLVE_MUTATION || query == REOPEN_MUTATION {
                    let resolved = query == RESOLVE_MUTATION;
                    w.mutations.push(format!(
                        "{} {id}",
                        if resolved { "resolve" } else { "reopen" }
                    ));
                    let cut = w.cut_resolve.pop_front();
                    effect(&mut w, cut, &mut |w, _| w.set_resolved(&id, resolved))
                } else {
                    reply(400, &json!({"message": "Bad query"}))
                }
            }
            _ => reply(400, &json!({"message": "Unexpected"})),
        };
        Ok(out)
    }
}
