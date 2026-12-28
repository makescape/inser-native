//! Doubles de la démo (`INSER_MOCK_FORGE=review`) pour la PR acme/app#12 de la fixture US11 :
//! un fil ouvert et un fil résolu en page 1, un fil ancien sur un fichier renommé en page 2, un
//! commentaire général, une demande de changements, fusionnabilité encore inconnue. Aucune
//! commande réelle.
//!
//! Avec `INSER_MOCK_DISCUSSIONS=recette`, la première lecture de la page 2 échoue ; ensuite le fil
//! ouvert apparaît résolu par une autre personne (AC-13.3).
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{json, Value};

use super::{ExecOutput, ExecRequest};

/// La tête de la PR 12 de acme/app dans la fixture US11.
fn head() -> String {
    crate::session_panel::pr_link::fixture::demo_full_head()
}

fn old() -> String {
    format!("0b0b0b0{}", "0".repeat(33))
}

static PAGE_TWO_READS: AtomicU32 = AtomicU32::new(0);

fn recette() -> bool {
    std::env::var("INSER_MOCK_DISCUSSIONS").as_deref() == Ok("recette")
}

fn thread(
    n: u64,
    path: &str,
    line: Option<u32>,
    resolved: bool,
    outdated: bool,
    commit: &str,
) -> Value {
    let id = format!("PRRT_demo{n}");
    let resolved = super::super::pr_review::recette_thread_resolved(&id).unwrap_or(resolved);
    json!({
        "id": id,
        "isResolved": resolved,
        "isOutdated": outdated,
        "path": path,
        "line": line,
        "startLine": null,
        "originalLine": 7,
        "originalStartLine": null,
        "diffSide": "RIGHT",
        "startDiffSide": null,
        "subjectType": "LINE",
        "resolvedBy": if resolved { json!({"login": "synth-reviewer"}) } else { Value::Null },
        "comments": {"totalCount": 1, "nodes": [{
            "fullDatabaseId": 700 + n,
            "url": format!("https://github.com/acme/app/pull/12#discussion_r{}", 700 + n),
            "body": format!("Synthetic review request {n}"),
            "createdAt": "2026-12-01T10:00:00Z",
            "author": {"login": "synth-reviewer"},
            "commit": {"oid": commit},
            "originalCommit": {"oid": old()},
            "diffHunk": "@@ -5,3 +5,4 @@\n fn a() {}\n-let x = 1;\n+let x = 2;"
        }]},
        "latest": {"nodes": [{"createdAt": "2026-12-01T10:00:00Z", "updatedAt": "2026-12-01T10:00:00Z", "author": {"login": "synth-reviewer"}}]}
    })
}

fn threads(cursor: Option<&str>) -> Option<String> {
    let page = match cursor {
        None => {
            let resolved_later = recette() && PAGE_TWO_READS.load(Ordering::SeqCst) > 0;
            json!({"pageInfo": {"hasNextPage": true, "endCursor": "Y3Vyc29yOjI="}, "nodes": [
                thread(1, "src/App.tsx", Some(6), resolved_later, false, &head()),
                thread(2, "src-tauri/src/lib.rs", Some(3), true, false, &head()),
            ]})
        }
        Some("Y3Vyc29yOjI=") => {
            if recette() && PAGE_TWO_READS.fetch_add(1, Ordering::SeqCst) == 0 {
                return None;
            }
            json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": [
                thread(3, "src/old_name.rs", None, false, true, &old()),
            ]})
        }
        Some(_) => return None,
    };
    Some(json!({"data": {"viewer":{"login":"synth-user"},"repository": {"nameWithOwner":"acme/app","pullRequest": {"number":12,"headRefOid":head(),"reviewThreads": page}}}}).to_string())
}

fn get(endpoint: &str) -> Option<String> {
    let (path, query) = endpoint.split_once('?').unwrap_or((endpoint, ""));
    let first_page = query.split('&').any(|p| p == "page=1");
    let value = match path {
        "user" => json!({"login": "synth-user"}),
        "repos/acme/app/pulls/12" => json!({
            "number": 12,
            "html_url": "https://github.com/acme/app/pull/12",
            "mergeable": null,
            "mergeable_state": "unknown",
            "base": {"ref": "main", "repo": {"name": "app", "owner": {"login": "acme"}}},
            "head": {"sha": head()}
        }),
        "repos/acme/app/issues/12/comments" if first_page => json!([{
            "id": 1,
            "user": {"login": "synth-reader"},
            "body": "Synthetic general comment",
            "created_at": "2026-12-01T08:00:00Z",
            "updated_at": "2026-12-01T08:00:00Z",
            "html_url": "https://github.com/acme/app/pull/12#issuecomment-1"
        }]),
        "repos/acme/app/pulls/12/reviews" if first_page => json!([{
            "id": 1,
            "user": {"login": "synth-reviewer"},
            "state": "CHANGES_REQUESTED",
            "body": "Synthetic verdict",
            "commit_id": head(),
            "submitted_at": "2026-12-01T09:00:00Z",
            "html_url": "https://github.com/acme/app/pull/12#pullrequestreview-1"
        }]),
        "repos/acme/app/issues/12/comments" | "repos/acme/app/pulls/12/reviews" => json!([]),
        _ => return None,
    };
    Some(value.to_string())
}

pub(super) fn read(request: &ExecRequest) -> ExecOutput {
    let args = request.args.iter().map(String::as_str).collect::<Vec<_>>();
    let cursor = args.iter().find_map(|a| a.strip_prefix("cursor="));
    let result = match (request.program.as_str(), args.as_slice()) {
        (
            "inser-test:gh",
            ["api", "--method", "GET", "--hostname", "github.com", "--include", endpoint],
        ) => get(endpoint),
        ("inser-test:gh", ["api", "graphql", ..]) => threads(cursor),
        ("inser-test:git", ["-C", folder, "rev-parse", "--show-toplevel", "HEAD"]) => {
            Some(format!("{folder}\n{}\n", head()))
        }
        (
            "inser-test:git",
            ["-C", _, "--literal-pathspecs", "ls-tree", "-z", "--full-tree", sha, "--", path],
        ) if *sha == head() && matches!(*path, "src/App.tsx" | "src-tauri/src/lib.rs") => {
            Some(format!("100644 blob {}\t{}\0", old(), path))
        }
        ("inser-test:git", ["-C", _, "hash-object", "--no-filters", "--stdin"]) => Some(old()),
        ("inser-test:git", ["-C", _, "config", ..] | ["-C", _, .., "status", _, _, _, _]) => Some(String::new()),
        ("inser-test:git", ["-C", _, "rev-parse", "--git-common-dir"]) => Some(".git\n".into()),
        _ => None,
    };
    let (stdout, stderr, code) = match result {
        Some(text) => (text.into_bytes(), vec![], 0),
        None => (vec![], b"error connecting to api.github.com".to_vec(), 1),
    };
    ExecOutput {
        stdout,
        stderr,
        code: Some(code),
        timed_out: false,
        cancelled: false,
    }
}
