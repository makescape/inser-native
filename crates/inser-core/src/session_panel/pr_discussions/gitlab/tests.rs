use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::session_panel::forge::glab::GlabTools;

const HOST: &str = "gitlab.exemple.org";

fn tools() -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: vec![HOST.into()], off: vec![] } }
}

fn head() -> String {
    "d".repeat(40)
}

fn key(host: &str, head: &str) -> DiscussionKey {
    DiscussionKey::new(PrRef::gitlab(host, "equipe/outils/app", 2).unwrap(), "dev.essai", head).unwrap()
}

/// Une note comme GitLab 19.7.0 la rend.
fn note(id: u64, author: &str, body: &str, resolved: Option<bool>, position: Value) -> Value {
    json!({
        "id": id, "type": if position.is_null() { Value::Null } else { json!("DiffNote") }, "body": body, "author": { "username": author }, "system": false,
        "created_at": "2026-12-30T13:16:37.728Z", "updated_at": "2026-12-30T13:16:37.728Z", "resolvable": resolved.is_some(), "resolved": resolved, "position": position,
    })
}

fn at(head: &str, old: Option<u32>, new: Option<u32>) -> Value {
    json!({ "head_sha": head, "old_path": "src/mediane.py", "new_path": "src/mediane.py", "old_line": old, "new_line": new, "line_range": null })
}

struct Double(BTreeMap<&'static str, Value>);

impl Double {
    fn new(status: &str, discussions: Vec<Value>) -> Self {
        let mr = json!({ "sha": head(), "target_branch": "main", "detailed_merge_status": status, "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/2") });
        Self(BTreeMap::from([
            ("user", json!({ "username": "dev.essai" })), ("", mr), ("/discussions", Value::Array(discussions)), ("/approvals", json!({ "approved_by": [] })), ("/reviewers", json!([])),
            ("/diffs", json!([{ "old_path": "src/mediane.py", "new_path": "src/mediane.py", "diff": "@@ -1,3 +1,3 @@\n def mediane(xs):\n-    ys = xs\n+    ys = sorted(xs)\n     return ys[len(ys) // 2]\n" }])),
        ]))
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        if args[0] == "config" {
            let value = match args[2] { "api_host" => HOST, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" };
            return Ok(ExecOutput { stdout: value.into(), code: Some(0), ..Default::default() });
        }
        let path = args.last().unwrap().split('?').next().unwrap();
        let body = self.0.get(path.strip_prefix("projects/equipe%2Foutils%2Fapp/merge_requests/2").unwrap_or(path));
        let (code, stdout) = body.map_or((1, "HTTP/2.0 404 Not Found\n\n{}".to_string()), |b| (0, format!("HTTP/2.0 200 OK\n\n{b}")));
        Ok(ExecOutput { stdout: stdout.into(), code: Some(code), ..Default::default() })
    }
}

async fn report(double: &Double) -> DiscussionReport {
    read_discussions(double, &tools(), &DiscussionRequest::new(key(HOST, &head()), None), 5).await
}

#[tokio::test]
async fn un_fil_resolu_n_est_plus_une_demande() {
    let id = |c: &str| c.repeat(40);
    let double = Double::new("mergeable", vec![
        json!({ "id": id("1"), "notes": [note(3, "relecteur", "Et si la liste est vide ?", Some(false), at(&head(), None, Some(2))), note(4, "dev.essai", "Bien vu.", Some(false), at(&head(), None, Some(2)))] }),
        json!({ "id": id("2"), "notes": [note(5, "relecteur", "Nom à revoir.", Some(true), at(&head(), Some(1), Some(1)))] }),
        json!({ "id": id("3"), "notes": [note(6, "relecteur", "Avant.", Some(false), at(&"a".repeat(40), Some(2), None))] }),
        json!({ "id": id("4"), "notes": [note(7, "relecteur", "Merci \u{202e}pour la MR.", None, Value::Null)] }),
        json!({ "id": id("5"), "notes": [note(8, "relecteur", "À discuter.", Some(false), Value::Null)] }),
        json!({ "id": id("6"), "notes": [{ "id": 9, "system": true, "body": "added 1 commit", "resolvable": false }] }),
    ]);
    let r = report(&double).await;
    assert!(r.complete(), "{:?}", r.gaps());
    let status: Vec<_> = r.threads.items.iter().map(|t| (t.comment_id.unwrap(), t.status(), t.comments, t.file_level)).collect();
    assert_eq!(status, [(3, ThreadStatus::Open, 2, false), (5, ThreadStatus::Resolved, 1, false), (6, ThreadStatus::Outdated, 1, false), (8, ThreadStatus::Open, 1, true)]);
    let first = &r.threads.items[0];
    assert_eq!(first.excerpt, "def mediane(xs):\n-    ys = xs\n+    ys = sorted(xs)");
    assert_eq!((first.url.as_str(), first.last_author.as_deref()), ("https://gitlab.exemple.org/equipe/outils/app/-/merge_requests/2#note_3", Some("dev.essai")));
    let old = &r.threads.items[2];
    assert_eq!((old.current.clone(), old.original.as_ref().map(|a| (a.side, a.line)), old.excerpt.as_str()), (None, Some((DiffSide::Left, Some(2))), ""));
    assert_eq!(r.general.items.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Merci pour la MR."], "ni note du système, ni caractère trompeur");
}

#[tokio::test]
async fn une_approbation_et_une_demande_de_changements_se_lisent() {
    let mut double = Double::new("not_approved", vec![]);
    double.0.insert("/approvals", json!({ "approved_by": [{ "user": { "id": 3, "username": "relecteur" }, "approved_at": "2026-12-30T13:16:38.173Z" }] }));
    double.0.insert("/reviewers", json!([{ "user": { "id": 3, "username": "relecteur" }, "state": "approved" }, { "user": { "id": 4, "username": "autre" }, "state": "requested_changes" }]));
    let r = report(&double).await;
    assert_eq!(r.verdicts.items.iter().map(|v| (v.author.as_deref().unwrap(), v.state)).collect::<Vec<_>>(), [("relecteur", VerdictState::Approved), ("autre", VerdictState::ChangesRequested)]);
    assert_eq!(r.blocking_verdicts(), 1);
}

#[tokio::test]
async fn un_statut_inconnu_bloque() {
    for (status, wanted) in [("mergeable", Mergeability::Mergeable), ("conflict", Mergeability::Conflicting), ("checking", Mergeability::Unknown), ("un_statut_futur", Mergeability::Unknown), ("ci_must_pass", Mergeability::Unknown)] {
        let merge = report(&Double::new(status, vec![])).await.merge.unwrap();
        assert_eq!((merge.mergeable, merge.detail.as_deref()), (wanted, Some(status)));
    }
}

#[tokio::test]
async fn un_autre_compte_ne_laisse_aucun_texte() {
    let mut double = Double::new("mergeable", vec![json!({ "id": "1".repeat(40), "notes": [note(3, "relecteur", "secret", Some(false), Value::Null)] })]);
    double.0.insert("user", json!({ "username": "autre" }));
    let r = report(&double).await;
    assert!(r.threads.items.is_empty() && r.account_change().is_some());
}

#[tokio::test]
async fn une_tete_deplacee_est_signalee() {
    let r = read_discussions(&Double::new("mergeable", vec![]), &tools(), &DiscussionRequest::new(key(HOST, &"a".repeat(40)), None), 5).await;
    assert_eq!(r.head_moved, Some(head()));
    assert!(!r.complete());
}

/// Contre une vraie instance : les fils de la MR 2 de `equipe/outils/app`.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn de_vrais_fils_se_lisent() {
    let host = std::env::var("INSER_GITLAB_HOST").expect("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools() };
    let first = read_discussions(&LocalForge, &tools, &DiscussionRequest::new(key(&host, &head()), None), 0).await;
    let real = first.head_moved.expect("la vraie tête");
    let r = read_discussions(&LocalForge, &tools, &DiscussionRequest::new(key(&host, &real), None), 0).await;
    println!("complet {} manques {:?}\nfusion {:?}", r.complete(), r.gaps(), r.merge);
    for t in &r.threads.items {
        println!("{:?} {} {:?} {} rép. {} | {}\n{}", t.status(), t.path, t.current.as_ref().and_then(|a| a.line), t.comments, t.url, t.body, t.excerpt);
    }
    println!("généraux {:?}\nverdicts {:?}", r.general.items.iter().map(|c| &c.body).collect::<Vec<_>>(), r.verdicts.items.iter().map(|v| (&v.author, v.state)).collect::<Vec<_>>());
}
