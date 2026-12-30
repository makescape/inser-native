//! Double de `glab` (`INSER_MOCK_FORGE=gitlab`) : la merge request 2 de `equipe/outils/app`, avec un pipeline rouge, un
//! fil ouvert et un fil résolu. Réponses de la forme relevée sur GitLab 19.7.0. Aucune commande réelle.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::backend::{ExecOutput, ExecRequest};

const HOST: &str = "gitlab.exemple.org";

pub(super) const REMOTES: &str = "origin\tgit@gitlab.exemple.org:equipe/outils/app.git (fetch)\norigin\tgit@gitlab.exemple.org:equipe/outils/app.git (push)\n";

pub(super) fn requested() -> bool {
    std::env::var("INSER_MOCK_FORGE").as_deref() == Ok("gitlab")
}

fn head() -> String {
    format!("2121bbb{}", "1".repeat(33))
}

fn note(id: u64, body: &str, resolved: bool, line: u32) -> Value {
    json!({ "id": format!("{id:040}"), "notes": [{
        "id": id, "type": "DiffNote", "body": body, "author": { "username": "relecteur" }, "system": false, "created_at": "2026-12-30T13:16:37.728Z",
        "updated_at": "2026-12-30T13:16:37.728Z", "resolvable": true, "resolved": resolved,
        "position": { "head_sha": head(), "old_path": "src/mediane.py", "new_path": "src/mediane.py", "old_line": null, "new_line": line, "line_range": null },
    }] })
}

fn job(id: u64, name: &str, status: &str, optional: bool) -> Value {
    json!({ "id": id, "name": name, "status": status, "allow_failure": optional, "stage": "test", "failure_reason": (status == "failed").then_some("script_failure"),
        "web_url": format!("https://{HOST}/equipe/outils/app/-/jobs/{id}"), "finished_at": "2026-12-30T13:13:46.827Z" })
}

fn answer(path: &str) -> Option<Value> {
    Some(match path {
        "user" => json!({ "username": "synth-user" }),
        "version" => json!({ "version": "19.7.0" }),
        "graphql" => json!({ "data": { "project": { "job": { "trace": { "htmlSummary": "<span>$ python3 -m unittest</span><br/><span class=\"term-fg-l-red\">AssertionError: 3 != 2</span>" } } } } }),
        _ => match path.strip_prefix("projects/equipe%2Foutils%2Fapp")? {
            "" => json!({ "path_with_namespace": "equipe/outils/app", "squash_option": "default_off", "merge_method": "merge", "merge_trains_enabled": null }),
            "/merge_requests" => json!([mr()]),
            "/merge_requests/2" => mr(),
            "/merge_requests/2/pipelines" => json!([{ "id": 9, "sha": head(), "ref": "refs/merge-requests/2/head", "status": "failed" }]),
            "/pipelines/9/jobs" => json!([job(21, "tests", "failed", false), job(22, "style", "failed", true), job(23, "construction", "success", false)]),
            "/merge_requests/2/discussions" => json!([note(31, "Et si la liste est vide ?", false, 2), note(32, "Nom à revoir.", true, 1)]),
            "/merge_requests/2/approvals" => json!({ "approved_by": [], "user_has_approved": false, "user_can_approve": true }),
            "/merge_requests/2/diffs" => json!([{ "old_path": "src/mediane.py", "new_path": "src/mediane.py", "diff": "@@ -1,3 +1,3 @@\n def mediane(xs):\n-    ys = xs\n+    ys = sorted(xs)\n     return ys[len(ys) // 2]\n" }]),
            "/merge_requests/2/commits" => json!([{ "id": head() }]),
            "/repository/branches/main" => json!({ "name": "main", "commit": { "id": "b".repeat(40) } }),
            rest if rest.starts_with("/repository/branches/") => json!({ "name": "inser/task-a", "commit": { "id": head() } }),
            "/pipelines/9/bridges" | "/merge_requests/2/reviewers" => json!([]),
            rest if rest.ends_with("/statuses") => json!([]),
            _ => return None,
        },
    })
}

fn mr() -> Value {
    json!({
        "iid": 2, "title": "Ajoute la médiane", "description": "Une liste triée.", "state": "opened", "draft": false, "target_branch": "main", "source_branch": "inser/task-a",
        "source_project_id": 1, "target_project_id": 1, "sha": head(), "detailed_merge_status": "ci_must_pass", "user": { "can_merge": true }, "head_pipeline": { "id": 9 },
        "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/2"), "diff_refs": { "base_sha": "b".repeat(40), "start_sha": "b".repeat(40), "head_sha": head() },
    })
}

pub(super) fn read(request: &ExecRequest) -> ExecOutput {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let here = args.contains(&HOST);
    let status = |code, stderr: String| ExecOutput { stderr: stderr.into(), code: Some(code), ..Default::default() };
    // La première question tombe avant la connexion : l'utilisateur lance `glab auth login`, puis relit.
    static SIGNED_IN: AtomicBool = AtomicBool::new(false);
    let signed = format!("{HOST}\n  ✓ Logged in to {HOST} as synth-user (/maison/config.yml)\n");
    match args.as_slice() {
        ["auth", "status", "--hostname", host] if *host != HOST || !SIGNED_IN.swap(true, Ordering::SeqCst) => {
            return status(1, format!("ERROR\n\n  x {host} has not been authenticated with glab; run `glab auth login --hostname {host}` to\n  authenticate.\n"));
        }
        ["auth", "status", "--hostname", _] => return status(0, signed),
        ["auth", "status", ..] => return status(1, format!("gitlab.com\n  x gitlab.com: API call failed: 401\n  ! No token found\n{signed}")),
        _ => {}
    }
    let (code, stdout) = match args.as_slice() {
        ["config", "get", key, .., host] => (0, match *key { "api_host" => host, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.to_string()),
        // `glab` n'est connecté qu'à cette instance.
        _ if !here => (1, "HTTP/2.0 401 Unauthorized\n\n{\"message\":\"401 Unauthorized\"}".into()),
        [.., path] => match answer(path.split('?').next().unwrap_or(path)) {
            Some(body) => (0, format!("HTTP/2.0 200 OK\n\n{body}")),
            None => (1, "HTTP/2.0 404 Not Found\n\n{\"message\":\"404 Not found\"}".into()),
        },
        [] => (1, String::new()),
    };
    ExecOutput { stdout: stdout.into(), code: Some(code), ..Default::default() }
}
