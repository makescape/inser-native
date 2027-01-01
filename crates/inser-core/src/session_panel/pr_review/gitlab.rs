//! La revue publique sur GitLab (US106).
//!
//! GitLab n'a pas de revue en un seul envoi. L'approbation part d'abord : elle seule vérifie le commit relu.
//! Chaque note devient ensuite un brouillon, puis se publie seule : `bulk_publish` publierait aussi les
//! brouillons commencés sur le site. Une revue coupée ne termine que les brouillons dont elle a gardé l'identifiant ;
//! au moindre doute sur l'un d'eux, rien n'est publié et l'utilisateur tranche sur GitLab.

use sha1::{Digest as _, Sha1};

use super::*;
use crate::session_panel::forge::ForgeKind;
use crate::session_panel::forge::glab::{Glab, Trouble, Write, project};

const PER_PAGE: u32 = 100;
const MAX_PAGES: u32 = 10;

struct Lab<'a> {
    glab: Glab<'a>,
    pr: &'a PrRef,
}

/// Une note publiée, ou encore en brouillon.
struct Note {
    id: u64,
    body: String,
    position: Value,
    url: String,
}

fn username(v: &Value) -> Option<String> {
    v["username"].as_str().filter(|l| ForgeKind::GitLab.valid_login(l)).map(str::to_string)
}

fn unreadable() -> ReadError {
    tr("glab: unexpected response", "glab : réponse inattendue").into()
}

fn drafted(v: &Value) -> Result<Note, ReadError> {
    Ok(Note { id: v["id"].as_u64().ok_or_else(unreadable)?, body: v["note"].as_str().unwrap_or_default().into(), position: v["position"].clone(), url: String::new() })
}

impl<'a> Lab<'a> {
    async fn open(forge: &'a PublicForge<'_>, pr: &'a PrRef) -> Result<Self, ReadError> {
        Ok(Self { glab: Glab::open(forge.runner, &forge.tools, &pr.host, 0).await.map_err(|t| t.text(&pr.host))?, pr })
    }

    fn mr(&self, rest: &str) -> String {
        format!("{}/merge_requests/{}{rest}", project(&self.pr.path()), self.pr.number)
    }

    async fn get(&mut self, path: &str) -> Result<Value, ReadError> {
        self.glab.get(path).await.map(|(v, _)| v).map_err(|t| t.text(&self.pr.host))
    }

    async fn pages(&mut self, rest: &str) -> Result<Vec<Value>, ReadError> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = self.mr(&format!("{rest}?per_page={PER_PAGE}&page={page}"));
            let (list, more) = self.glab.get(&path).await.map_err(|t| t.text(&self.pr.host))?;
            out.extend(list.as_array().ok_or_else(unreadable)?.iter().cloned());
            if !more {
                return Ok(out);
            }
        }
        Err(tr("GitLab has too many items to decide", "GitLab a trop d’éléments pour décider").into())
    }

    async fn account(&mut self) -> Result<String, ReadError> {
        let user = self.get("user").await?;
        username(&user).ok_or_else(unreadable)
    }

    /// Notes publiées par `account`, sans celles du système.
    async fn published(&mut self, account: &str) -> Result<Vec<Note>, ReadError> {
        let url = self.pr.url();
        let list = self.pages("/discussions").await?;
        let notes = list.iter().flat_map(|d| d["notes"].as_array().into_iter().flatten()).filter(|n| n["system"] == false && username(&n["author"]).as_deref() == Some(account));
        notes.map(|n| {
            let id = n["id"].as_u64().ok_or_else(unreadable)?;
            Ok(Note { id, body: n["body"].as_str().unwrap_or_default().into(), position: n["position"].clone(), url: format!("{url}#note_{id}") })
        }).collect()
    }

    /// Brouillons du compte connecté : GitLab ne montre jamais ceux d'une autre personne.
    async fn drafts(&mut self) -> Result<Vec<Note>, ReadError> {
        self.pages("/draft_notes").await?.iter().map(drafted).collect()
    }

    /// Un brouillon, relu seul. `None` : publié ou supprimé entre-temps.
    async fn draft(&mut self, id: u64) -> Result<Option<Note>, ReadError> {
        let path = self.mr(&format!("/draft_notes/{id}"));
        match self.glab.get(&path).await {
            Ok((v, _)) => drafted(&v).map(Some),
            Err(Trouble::NotFound) => Ok(None),
            Err(t) => Err(t.text(&self.pr.host)),
        }
    }

    async fn send(&mut self, method: &'static str, rest: &str, body: Value) -> Result<Value, Trouble> {
        let path = self.mr(rest);
        self.glab.send(&Write { method, path, body }).await
    }
}

/// Les identités présentes avant l'envoi, publiées ou en brouillon : jamais prises pour notre effet.
fn draft_id(id: u64) -> String {
    format!("draft:{id}")
}

// ---------- position dans le diff ----------

/// Une ligne du diff : ses numéros courants de chaque côté, et si elle y existe.
#[derive(Clone, Copy)]
struct Row {
    old: u32,
    new: u32,
    left: bool,
    right: bool,
}

fn rows(diff: &str) -> Vec<Row> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut out = Vec::new();
    for line in diff.lines() {
        if let Some(head) = line.strip_prefix("@@ -") {
            let start = |part: &str| part.split([',', ' ']).next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
            (old, new) = (start(head), head.split_once('+').map_or(0, |(_, rest)| start(rest)));
            continue;
        }
        if line.starts_with('\\') {
            continue;
        }
        let row = Row { old, new, left: !line.starts_with('+'), right: !line.starts_with('-') };
        out.push(row);
        old += u32::from(row.left);
        new += u32::from(row.right);
    }
    out
}

struct FileDiff {
    old_path: String,
    new_path: String,
    diff: String,
}

/// La position d'une note, telle que GitLab l'attend. Une ligne inchangée porte ses deux numéros. `None` : la
/// ligne n'est pas dans le diff ; GitLab l'accepterait sans rien dire, et la note se perdrait.
fn position(anchor: &NoteAnchor, files: &[FileDiff], refs: &Value) -> Option<Value> {
    let file = files.iter().find(|f| f.new_path == anchor.path || (anchor.side == NoteSide::Left && f.old_path == anchor.path))?;
    let rows = rows(&file.diff);
    let find = |line: u32| rows.iter().copied().find(|r| if anchor.side == NoteSide::Left { r.left && r.old == line } else { r.right && r.new == line });
    let numbers = |r: Row| (r.left.then_some(r.old), r.right.then_some(r.new));
    let end = find(anchor.line)?;
    let (old, new) = numbers(end);
    let mut out = json!({
        "position_type": "text", "old_path": file.old_path, "new_path": file.new_path,
        "base_sha": refs["base_sha"], "start_sha": refs["start_sha"], "head_sha": refs["head_sha"],
    });
    let map = out.as_object_mut()?;
    for (name, line) in [("old_line", old), ("new_line", new)] {
        if let Some(line) = line {
            map.insert(name.into(), json!(line));
        }
    }
    if let Some(start) = anchor.start_line {
        let digest: String = Sha1::digest(file.new_path.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let edge = |r: Row| json!({ "line_code": format!("{digest}_{}_{}", r.old, r.new), "type": if r.left && r.right { Value::Null } else if r.left { json!("old") } else { json!("new") } });
        map.insert("line_range".into(), json!({ "start": edge(find(start)?), "end": edge(end) }));
    }
    Some(out)
}

/// GitLab peut donner les numéros en clair ou dans `empreinte_ancien_nouveau`.
/// Si les deux sont présents, ils doivent s'accorder du côté confirmé.
fn edge_matches(edge: &Value, side: NoteSide, line: u32) -> bool {
    let (field, kind) = match side {
        NoteSide::Left => ("old_line", "old"),
        NoteSide::Right => ("new_line", "new"),
    };
    if !edge["type"].is_null() && edge["type"] != kind {
        return false;
    }
    let numbered = edge[field].as_u64() == Some(u64::from(line));
    if edge["line_code"].is_null() {
        return numbered;
    }
    let Some((_, numbers)) = edge["line_code"].as_str().and_then(|code| code.split_once('_')) else { return false };
    let Some((old, new)) = numbers.split_once('_') else { return false };
    let (Ok(old), Ok(new)) = (old.parse::<u32>(), new.parse::<u32>()) else { return false };
    let number = if side == NoteSide::Left { old } else { new };
    (edge[field].is_null() || numbered) && number == line
}

/// Sans identifiant, le texte et la ligne finale suffisent à laisser un doute, même si
/// la révision ou le début de la plage a changé.
fn resembles(note: &Note, wanted: &PublicNote) -> bool {
    let p = &note.position;
    let line = u64::from(wanted.anchor.line);
    let here = match wanted.anchor.side {
        NoteSide::Left => p["old_line"].as_u64() == Some(line) && (p["old_path"] == wanted.anchor.path || p["new_path"] == wanted.anchor.path),
        NoteSide::Right => p["new_line"].as_u64() == Some(line) && p["new_path"] == wanted.anchor.path,
    };
    here && !p["line_range"].is_null() == wanted.anchor.start_line.is_some() && same_text(&note.body, &wanted.body)
}

/// La même note, à la même révision et au même endroit, y compris les deux bornes de la plage.
fn is(note: &Note, wanted: &PublicNote, head: &str) -> bool {
    let range = &note.position["line_range"];
    resembles(note, wanted) && note.position["head_sha"] == head && wanted.anchor.start_line.is_none_or(|start| {
        edge_matches(&range["start"], wanted.anchor.side, start) && edge_matches(&range["end"], wanted.anchor.side, wanted.anchor.line)
    })
}

/// Une note sans ligne, avec ce texte. GitLab donne à un tel brouillon une position aux champs vides, et n'en donne
/// aucune à la note publiée (relevé sur GitLab 19.7.0). Une position qui désigne quelque chose, même mal, n'en est pas une.
fn is_summary(note: &Note, body: &str) -> bool {
    let nowhere = match &note.position {
        Value::Null => true,
        Value::Object(at) => ["old_path", "new_path", "old_line", "new_line", "line_range"].iter().all(|key| at.get(*key).is_none_or(Value::is_null)),
        _ => false,
    };
    nowhere && same_text(&note.body, body)
}

/// Le brouillon `i` de cette revue, tel que confirmé : les notes dans l'ordre d'envoi, puis le résumé.
fn is_item(draft: &Note, i: usize, preview: &ReviewPreview) -> bool {
    match preview.notes.get(i) {
        Some(note) => is(draft, note, &preview.scope.head_sha),
        None => !preview.body.trim().is_empty() && is_summary(draft, &preview.body),
    }
}

// ---------- relectures ----------

/// Ce que [`check_review`] demande, et les brouillons déjà là.
async fn observe(lab: &mut Lab<'_>, preview: &ReviewPreview) -> Seen {
    let mut seen = Seen::default();
    let scope = &preview.scope;
    let read = async {
        let account = lab.account().await?;
        seen.account = Some(account.clone());
        if account != scope.account {
            return Ok(());
        }
        let info = lab.get(&project(&scope.pr.path())).await?;
        let level = |kind: &str| info["permissions"][kind]["access_level"].as_u64().unwrap_or(0);
        let level = level("project_access").max(level("group_access"));
        seen.permissions = Some(Permissions { admin: level >= 50, maintain: level >= 40, push: level >= 30, triage: level >= 20, pull: true });
        let path = lab.mr("");
        let v = lab.get(&path).await?;
        // GitLab laisse un projet permettre à l'auteur d'approuver : c'est lui qui le dit.
        let approvals = if preview.event == ReviewEvent::Approve { let path = lab.mr("/approvals"); lab.get(&path).await? } else { Value::Null };
        let may_approve = approvals["user_can_approve"] == true;
        seen.pr = (|| {
            Some(PrState {
                owner: scope.pr.owner.clone(), repo: scope.pr.repo.clone(),
                number: v["web_url"].as_str().and_then(crate::session_panel::pr_link::gitlab::mr_from_url).filter(|pr| pr.same(&scope.pr))?.number,
                open: v["state"].as_str()? == "opened", head_sha: v["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase(),
                base_ref: v["target_branch"].as_str()?.into(), author: username(&v["author"]).filter(|_| !may_approve),
            })
        })();
        if !preview.notes.is_empty() {
            seen.diff = Some(DiffMap::from_files(files(lab).await?.into_iter().map(|f| (f.new_path, Some(f.diff)))));
        }
        let mut known: Vec<String> = lab.published(&account).await?.iter().map(|n| n.id.to_string()).collect();
        known.extend(lab.drafts().await?.iter().map(|n| draft_id(n.id)));
        if approvals["user_has_approved"] == true {
            known.push(APPROVED.into());
        }
        seen.reviews = Some(known);
        if lab.account().await? != account {
            seen.account = None;
        }
        Ok::<(), ReadError>(())
    }.await;
    seen.failure = read.err();
    seen
}

/// L'approbation du compte, dans la liste des identités.
const APPROVED: &str = "approved";

async fn files(lab: &mut Lab<'_>) -> Result<Vec<FileDiff>, ReadError> {
    let list = lab.pages("/diffs").await?;
    // Un fichier trop gros n'a pas de diff : ses lignes ne sont pas commentables.
    let text = |v: &Value| v.as_str().map(str::to_string);
    list.iter().map(|f| Ok(FileDiff { old_path: text(&f["old_path"]).ok_or_else(unreadable)?, new_path: text(&f["new_path"]).ok_or_else(unreadable)?, diff: text(&f["diff"]).unwrap_or_default() })).collect()
}

async fn thread(lab: &mut Lab<'_>, thread_id: &str) -> Result<ThreadSeen, Refusal> {
    if !full_sha(thread_id) {
        return Err(Refusal::ThreadNotFound);
    }
    let failed = Refusal::ReadFailed;
    let viewer = lab.account().await.map_err(failed)?;
    let (path, own) = (lab.mr(&format!("/discussions/{thread_id}")), lab.mr(""));
    let info = lab.get(&project(&lab.pr.path())).await.map_err(failed)?;
    let mr = lab.get(&own).await.map_err(failed)?;
    let v = match lab.glab.get(&path).await {
        Ok((v, _)) => v,
        Err(Trouble::NotFound) => return Err(Refusal::ThreadNotFound),
        Err(t) => return Err(failed(t.text(&lab.pr.host))),
    };
    let url = lab.pr.url();
    let level = |kind: &str| info["permissions"][kind]["access_level"].as_u64().unwrap_or(0);
    let may = level("project_access").max(level("group_access")) >= 30 || username(&mr["author"]).as_deref() == Some(&viewer);
    let parse = || -> Option<ThreadSeen> {
        let notes: Vec<&Value> = v["notes"].as_array()?.iter().filter(|n| n["system"] == false).collect();
        let comments = notes.iter().map(|n| {
            let id = n["id"].as_u64()?;
            Some(SeenComment { id, author: username(&n["author"]), body: n["body"].as_str().unwrap_or_default().into(), url: format!("{url}#note_{id}") })
        }).collect::<Option<Vec<_>>>()?;
        let resolvable: Vec<&&Value> = notes.iter().filter(|n| n["resolvable"] == true).collect();
        let head = mr["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase();
        let at = notes.first()?["position"]["head_sha"].as_str().map(str::to_ascii_lowercase);
        Some(ThreadSeen {
            viewer: Some(viewer), id: v["id"].as_str()?.into(), repo: lab.pr.path(), number: lab.pr.number, resolved: !resolvable.is_empty() && resolvable.iter().all(|n| n["resolved"] == true),
            outdated: at.is_some_and(|at| at != head), head_sha: head, can_resolve: may && !resolvable.is_empty(), can_unresolve: may && !resolvable.is_empty(),
            can_reply: mr["discussion_locked"] != true || may, first_comment: comments.first().map(|c| c.id), total: u32::try_from(comments.len()).ok()?, comments,
        })
    };
    parse().ok_or_else(|| failed(unreadable()))
}

pub(super) async fn verify(forge: &PublicForge<'_>, action: &PublicAction) -> Result<Vec<String>, (Vec<Refusal>, Vec<(String, Refusal)>)> {
    let stop = |r: Refusal| (vec![r], vec![]);
    if matches!(action, PublicAction::Review(p) if p.event == ReviewEvent::RequestChanges) {
        return Err(stop(Refusal::TransportRefused(tr("Request changes on GitLab: its API does not offer it", "Demande des changements sur GitLab : son API ne le permet pas").into())));
    }
    let mut lab = Lab::open(forge, &action.scope().pr).await.map_err(|e| stop(Refusal::ReadFailed(e)))?;
    if let PublicAction::Review(preview) = action {
        let seen = observe(&mut lab, preview).await;
        let check = check_review(preview, &seen);
        let known = seen.reviews.as_deref().unwrap_or_default();
        if check.ok() && preview.event == ReviewEvent::Approve && known.iter().any(|id| id == APPROVED) {
            return Err(stop(Refusal::TransportRefused(tr("You already approved this merge request", "Tu as déjà approuvé cette merge request").into())));
        }
        return if check.ok() { Ok(seen.reviews.unwrap_or_default()) } else { Err((check.blocking, check.notes)) };
    }
    let seen = thread(&mut lab, action.thread_id().unwrap_or_default()).await;
    let refusals = check_thread(action, seen.as_ref());
    if refusals.is_empty() { Ok(seen.map(|s| s.comments.iter().map(|c| c.id.to_string()).collect()).unwrap_or_default()) } else { Err((refusals, vec![])) }
}

// ---------- envoi ----------

fn sent(trouble: Trouble, host: &str) -> Sent {
    match trouble {
        Trouble::Unreachable | Trouble::Unclear(_) => Sent::Lost,
        refused => Sent::Rejected(refused.text(host)),
    }
}

pub(super) async fn send(forge: &PublicForge<'_>, action: &PublicAction, keep: Keep<'_>) -> Sent {
    let host = &action.scope().pr.host;
    let mut lab = match Lab::open(forge, &action.scope().pr).await {
        Ok(lab) => lab,
        Err(e) => return Sent::NotSent(e),
    };
    let answer = match action {
        PublicAction::Review(preview) => return review(&mut lab, preview, keep).await,
        PublicAction::Reply { thread_id, body, .. } => lab.send("POST", &format!("/discussions/{thread_id}/notes"), json!({ "body": body })).await,
        PublicAction::Resolve { thread_id, .. } => lab.send("PUT", &format!("/discussions/{thread_id}"), json!({ "resolved": true })).await,
        PublicAction::Reopen { thread_id, .. } => lab.send("PUT", &format!("/discussions/{thread_id}"), json!({ "resolved": false })).await,
    };
    answer.map_or_else(|t| sent(t, host), |_| Sent::Acked)
}

async fn review(lab: &mut Lab<'_>, preview: &ReviewPreview, keep: Keep<'_>) -> Sent {
    let host = &preview.scope.pr.host;
    // Tout se prépare avant le premier effet.
    let (files, refs) = match async {
        let files = if preview.notes.is_empty() { Vec::new() } else { files(lab).await? };
        let path = lab.mr("");
        let v = lab.get(&path).await?;
        Ok::<_, ReadError>((files, v["diff_refs"].clone()))
    }.await {
        Ok(read) => read,
        Err(e) => return Sent::NotSent(e),
    };
    if !preview.notes.is_empty() && refs["head_sha"].as_str() != Some(preview.scope.head_sha.as_str()) {
        return Sent::NotSent(tr("The merge request changed. Nothing was published.", "La merge request a changé. Rien n’a été publié.").into());
    }
    let mut bodies = Vec::new();
    for note in &preview.notes {
        let Some(position) = position(&note.anchor, &files, &refs) else { return Sent::NotSent(Refusal::LineNotCommentable.text()) };
        bodies.push(json!({ "note": note.body, "position": position }));
    }
    if !preview.body.trim().is_empty() {
        bodies.push(json!({ "note": preview.body }));
    }
    if preview.event == ReviewEvent::Approve {
        if let Err(t) = lab.send("POST", "/approve", json!({ "sha": preview.scope.head_sha })).await {
            // GitLab répond 401 à une approbation non permise, ou qui exige un mot de passe : le compte reste connecté.
            return if t == Trouble::SignedOut {
                Sent::Rejected(tr("GitLab refuses your approval, or asks for your password: approve there", "GitLab refuse ton approbation, ou demande ton mot de passe : approuve là-bas").into())
            } else {
                sent(t, host)
            };
        }
    }
    let mut drafts = Vec::new();
    for body in &bodies {
        let anchored = body.get("position").is_some();
        let made = lab.send("POST", "/draft_notes", body.clone()).await;
        let refused = match made {
            Ok(v) if !anchored || !v["line_code"].is_null() => {
                let Some(id) = v["id"].as_u64() else { return Sent::Lost };
                drafts.push(id);
                match keep(id) {
                    Ok(()) => continue,
                    Err(refusal) => refusal.text(),
                }
            }
            // Acceptée, mais posée nulle part : ne pas la publier.
            Ok(v) => {
                drafts.extend(v["id"].as_u64());
                Refusal::LineNotCommentable.text()
            }
            Err(t @ (Trouble::Unreachable | Trouble::Unclear(_))) => return sent(t, host),
            Err(t) => t.text(host),
        };
        // Rien n'est publié : retirer nos brouillons, et eux seuls.
        for id in drafts {
            let _ = lab.send("DELETE", &format!("/draft_notes/{id}"), json!({})).await;
        }
        return Sent::Rejected(refused);
    }
    for (i, id) in drafts.into_iter().enumerate() {
        // GitLab ne sait pas publier « cette version » d'un brouillon : le relire juste avant réduit le risque de
        // publier une retouche, sans l'ôter. Au moindre écart, la lecture de contrôle tranche.
        if !matches!(lab.draft(id).await, Ok(Some(draft)) if is_item(&draft, i, preview)) {
            return Sent::Lost;
        }
        if let Err(t) = lab.send("PUT", &format!("/draft_notes/{id}/publish"), json!({})).await {
            return sent(t, host);
        }
    }
    Sent::Acked
}

// ---------- lecture de contrôle ----------

pub(super) async fn reconcile(forge: &PublicForge<'_>, intent: &Intent, excluded: &HashSet<&str>, now_ms: i64) -> Found {
    let scope = intent.action.scope();
    let mut lab = match Lab::open(forge, &scope.pr).await {
        Ok(lab) => lab,
        Err(e) => return Found::Unknown(e),
    };
    if let PublicAction::Review(preview) = &intent.action {
        return reconcile_review(&mut lab, intent, preview, excluded, now_ms).await.unwrap_or_else(Found::Unknown);
    }
    let seen = thread(&mut lab, intent.action.thread_id().unwrap_or_default()).await;
    found_in_thread(&intent.action, seen, excluded, now_ms)
}

/// Un brouillon à ne pas publier sans demander : rien ne prouve qu'il vient de cette revue, ou il a été retouché sur
/// le site. Seul l'identifiant rendu à la création fait foi : deux textes égaux ne disent pas qui les a écrits.
fn doubtful(draft: &Note, intent: &Intent, preview: &ReviewPreview) -> bool {
    match intent.drafts.iter().position(|id| *id == draft.id) {
        Some(i) => !is_item(draft, i, preview),
        // Ce qui a déjà son identifiant n'est plus à retrouver : une copie faite sur le site reste au site.
        None => (intent.drafts.len()..=preview.notes.len()).any(|i| match preview.notes.get(i) {
            Some(note) => resembles(draft, note),
            None => is_item(draft, i, preview),
        }),
    }
}

async fn reconcile_review(lab: &mut Lab<'_>, intent: &Intent, preview: &ReviewPreview, excluded: &HashSet<&str>, now_ms: i64) -> Result<Found, ReadError> {
    let scope = &preview.scope;
    if lab.account().await? != scope.account {
        return Ok(Found::Unknown(Refusal::AccountChanged.text()));
    }
    let ask = || Ok(Found::Unknown(tr("Some notes are still drafts on GitLab: publish or delete them there", "Des notes sont encore en brouillon sur GitLab : publie-les ou supprime-les là-bas").into()));
    let ours = |d: &Note| intent.drafts.contains(&d.id);
    let drafts = lab.drafts().await?;
    if drafts.iter().filter(|d| !excluded.contains(draft_id(d.id).as_str())).any(|d| doubtful(d, intent, preview)) {
        return ask();
    }
    // Une revue coupée : finir de publier ce qui était confirmé, et rien d'autre.
    for draft in drafts.iter().filter(|d| ours(d)) {
        // Relu juste avant de partir, comme au premier envoi.
        match lab.draft(draft.id).await? {
            Some(now) if doubtful(&now, intent, preview) => return ask(),
            Some(_) => {}
            None => continue,
        }
        let _ = lab.send("PUT", &format!("/draft_notes/{}/publish", draft.id), json!({})).await;
    }
    if lab.drafts().await?.iter().any(ours) {
        return ask();
    }
    let published: Vec<Note> = lab.published(&scope.account).await?.into_iter().filter(|n| !excluded.contains(n.id.to_string().as_str())).collect();
    let (mut used, mut notes, mut missing) = (HashSet::new(), Vec::new(), Vec::new());
    for wanted in &preview.notes {
        match published.iter().find(|n| !used.contains(&n.id) && is(n, wanted, &scope.head_sha)) {
            Some(n) => {
                used.insert(n.id);
                notes.push((wanted.id.clone(), n.id));
            }
            None => missing.push(wanted.id.clone()),
        }
    }
    let summary = published.iter().find(|n| !used.contains(&n.id) && is_summary(n, &preview.body)).filter(|_| !preview.body.trim().is_empty());
    // GitLab ne donne qu'un oui ou un non, sans identifiant : seul l'état lu avant cet envoi le départage. Celui
    // d'une autre MR, ou d'un commit précédent de celle-ci, n'en dit rien.
    let already = intent.baseline.iter().any(|id| id == APPROVED);
    let approved = if preview.event == ReviewEvent::Approve {
        let path = lab.mr("/approvals");
        lab.get(&path).await?["user_has_approved"] == true && !already
    } else {
        false
    };
    if notes.is_empty() && summary.is_none() && !approved {
        return Ok(Found::Absent);
    }
    let first = summary.or_else(|| published.iter().find(|n| used.contains(&n.id)));
    let receipt = Receipt { remote_id: first.map_or_else(|| APPROVED.to_string(), |n| n.id.to_string()), url: first.map_or_else(|| scope.pr.url(), |n| n.url.clone()), notes, at_ms: now_ms };
    // Un résumé manquant n'a pas d'identifiant de note : le dire plutôt que d'annoncer une revue entière.
    if summary.is_none() && !preview.body.trim().is_empty() && missing.is_empty() {
        return Ok(Found::Unknown(tr("Your notes are published, not your summary: add it on GitLab", "Tes notes sont publiées, pas ton résumé : ajoute-le sur GitLab").into()));
    }
    if preview.event == ReviewEvent::Approve && !approved && !already {
        return Ok(Found::Unknown(tr("Your notes are published, not your approval: give it on GitLab", "Tes notes sont publiées, pas ton approbation : donne-la sur GitLab").into()));
    }
    Ok(if missing.is_empty() { Found::Confirmed(receipt) } else { Found::Partial(receipt, missing) })
}

/// La tête actuelle, si elle n'est plus celle du consentement.
pub(super) async fn head_after(forge: &PublicForge<'_>, scope: &Scope) -> Option<String> {
    let mut lab = Lab::open(forge, &scope.pr).await.ok()?;
    let path = lab.mr("");
    let v = lab.get(&path).await.ok()?;
    let head = v["sha"].as_str().filter(|s| full_sha(s))?.to_ascii_lowercase();
    (head != scope.head_sha).then_some(head)
}

#[cfg(test)]
mod tests;
