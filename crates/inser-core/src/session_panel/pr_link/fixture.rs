//! Deux remotes du même dossier ont chacun une PR 12. Aucune commande réelle.
use super::{ExecOutput, ExecRequest};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

// Une lecture CI observe deux fois la PR. Le deuxième aperçu reçoit la nouvelle tête.
static CORRECTION_READS: AtomicUsize = AtomicUsize::new(0);

fn correction() -> Option<String> {
    std::env::var("INSER_MOCK_CORRECTION").ok().filter(|v| matches!(v.as_str(), "two" | "moved"))
}

mod gitlab;

fn demo_branch() -> &'static str {
    if super::super::pr_stack::mock_requested() { "stack/c" } else { "inser/task-a" }
}

/// La pile et la liaison doivent décrire exactement la même révision.
fn stack_tip(branch: &str) -> Option<String> {
    use super::super::pr_stack::{double::StackDouble, mock_requested};
    if !mock_requested() { return None }
    StackDouble::three("acme", "app", "synth-user", [14, 13, 12]).with(|w| w.tip(branch))
}

pub(in crate::session_panel) fn demo_full_head() -> String {
    stack_tip("stack/c").unwrap_or_else(|| format!("{}{}", demo_head(), "2".repeat(33)))
}

pub(super) fn read(request: &ExecRequest) -> ExecOutput {
    if request.program == "inser-test:glab" {
        return gitlab::read(request);
    }
    let args = request.args.iter().map(String::as_str).collect::<Vec<_>>();
    let result = match (request.program.as_str(),args.as_slice()) {
        ("inser-test:git", ["-C", _, "remote", "-v"]) if gitlab::requested() => Some(gitlab::REMOTES.into()),
        ("inser-test:git", ["-C", _, "remote", "-v"]) =>
            Some("origin\thttps://github.com/acme/app.git (fetch)\nfork\tgit@github.com:kev/app.git (fetch)\n".into()),
        ("inser-test:git", ["-C", _, "rev-parse","--abbrev-ref","HEAD"]) => Some(demo_branch().into()),
        ("inser-test:git", ["-C", _, "rev-parse","--abbrev-ref","--symbolic-full-name","@{upstream}"]) => Some(format!("origin/{}", demo_branch())),
        ("inser-test:gh", ["api","--method","GET","--hostname","github.com",endpoint]) => get(endpoint),
        ("inser-test:gh", ["api","--method","GET","--hostname","github.com","--include",endpoint]) => {
            if *endpoint == "repos/acme/app/pulls/12" && correction().as_deref() == Some("moved") {
                CORRECTION_READS.fetch_add(1, Ordering::SeqCst);
            }
            get(endpoint)
        },
        _=>None,
    };
    let (stdout, stderr, code) = match result {
        Some(text) => (text.into_bytes(), vec![], 0),
        None => (vec![], b"gh: Not Found (HTTP 404)".to_vec(), 1),
    };
    ExecOutput {
        stdout,
        stderr,
        code: Some(code),
        timed_out: false,
        cancelled: false,
    }
}

/// La même tête est observée par REST, les vérifications et les discussions GraphQL.
pub(in crate::session_panel) fn demo_head() -> &'static str {
    if correction().as_deref() == Some("moved") && CORRECTION_READS.load(Ordering::SeqCst) > 2 {
        "3434bbb"
    } else {
        "1212aaa"
    }
}

fn get(path: &str) -> Option<String> {
    if path == "user" {
        return Some(json!({"login":"synth-user"}).to_string());
    }
    for (owner, branch, sha) in [("acme", demo_branch(), demo_full_head()), ("kev", "inser/task-c", format!("1212ccc{}", "2".repeat(33)))] {
        let stack = branch == "stack/c";
        let base = if stack { "stack/b" } else { "main" };
        let base_sha = if stack { stack_tip(base)? } else { "b0b0b0b111111111111111111111111111111111".to_string() };
        let mode = correction();
        let start = format!("repos/{owner}/app/pulls");
        let repo = json!({"owner":{"login":owner},"name":"app"});
        let pr = json!({
            "number":12,"title":format!("Session {owner}"),"html_url":format!("https://github.com/{owner}/app/pull/12"),
            "state":"open","draft":false,"merged_at":null,
            "base":{"ref":base,"sha":base_sha,"repo":repo},
            "head":{"ref":branch,"sha":sha,"repo":repo}
        });
        let hash = &pr["head"]["sha"];
        let commit = format!("repos/{owner}/app/commits/{}", hash.as_str()?);
        if path == format!("{commit}/check-runs?filter=all&per_page=100&page=1") {
            return Some(json!({"total_count":2,"check_runs":[
                {"id":10,"name":"test","head_sha":hash,"status":"completed","conclusion":if stack { "success" } else { "failure" },"html_url":format!("https://github.com/{owner}/app/runs/10"),"app":{"id":15368,"slug":"github-actions"},"output":{"title":"test: 1 failure","summary":"assertion failed: left == right"}},
                {"id":11,"name":"lint","head_sha":hash,"status":"completed","conclusion":if mode.is_some() {"failure"} else {"success"},"html_url":format!("https://github.com/{owner}/app/runs/11"),"app":{"id":15368,"slug":"github-actions"},"output":{}}
            ]}).to_string());
        }
        if path == format!("{commit}/status?per_page=100&page=1") {
            return Some(json!({"sha":hash,"total_count":0,"statuses":[]}).to_string());
        }
        if path == format!("repos/{owner}/app/branches/{}", base.replace('/', "%2F")) {
            return Some(json!({"name":base,"protected":true,"protection":{"enabled":true,"required_status_checks":{"enforcement_level":"non_admins","contexts":["test"],"checks":[{"context":"test","app_id":15368}]}}}).to_string());
        }
        if path == format!("repos/{owner}/app/rules/branches/{}?per_page=100", base.replace('/', "%2F")) {
            return Some("[]".into());
        }
        if path == format!("{start}/12") {
            return Some(pr.to_string());
        }
        if path.starts_with(&format!("{start}?head=")) {
            // `%3A` : la forme émise (suggestion, publication, US75) ; `:` : la forme d'avant.
            let branch = branch.replace('/', "%2F");
            return Some(
                if path.contains(&format!("head={owner}%3A{branch}&")) || path.contains(&format!("head={owner}:{branch}&")) {
                    json!([pr]).to_string()
                } else {
                    "[]".into()
                },
            );
        }
    }
    None
}
