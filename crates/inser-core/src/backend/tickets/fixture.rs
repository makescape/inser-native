//! Doubles de recette US35, compilés seulement sous `automation` et servis seulement avec
//! `INSER_MOCK_TICKETS=us35` : une issue GitHub `acme/app#12` et un ticket Linear `ENG-12` de
//! même numéro. Le ticket Linear change entre la liste et sa relecture (préparation modifiée).
//! Aucune commande réelle, aucun réseau, aucun compte réel.

use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{LinearQuery, LinearTransport, TicketFailure};
use crate::backend::{ExecOutput, ExecRequest};

fn issue(number: u64, title: &str, updated: &str) -> Value {
    json!({
        "number": number, "title": title, "body": format!("Synthetic issue {number}."),
        "state": "open", "updated_at": updated,
        "html_url": format!("https://github.com/acme/app/issues/{number}")
    })
}

fn get(endpoint: &str) -> Option<String> {
    match endpoint {
        "user" => Some(json!({"login": "synth-user"}).to_string()),
        "repos/acme/app/issues/12" => Some(issue(12, "Filter closed sessions", "2026-12-14T09:00:00Z").to_string()),
        e if e.starts_with("repos/acme/app/issues?state=open&") && e.ends_with("&page=1") => {
            let pr = json!({"number": 13, "title": "A pull request", "state": "open", "pull_request": {}});
            Some(json!([issue(12, "Filter closed sessions", "2026-12-14T09:00:00Z"), pr]).to_string())
        }
        e if e.starts_with("repos/acme/app/issues?state=open&") => Some("[]".into()),
        _ => None,
    }
}

pub(super) fn gh(request: &ExecRequest) -> ExecOutput {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let found = match (request.program.as_str(), args.as_slice()) {
        ("inser-test:gh-tickets", ["api", "--method", "GET", "--hostname", "github.com", endpoint]) => get(endpoint),
        _ => None,
    };
    let (stdout, stderr, code) = match found {
        Some(text) => (text.into_bytes(), vec![], 0),
        None => (vec![], b"gh: Not Found (HTTP 404)".to_vec(), 1),
    };
    ExecOutput { stdout, stderr, code: Some(code), timed_out: false, cancelled: false }
}

/// Linear de recette : la relecture d'`ENG-12` rend une version modifiée après la liste.
#[derive(Default)]
pub(super) struct FixtureLinear {
    reads: AtomicUsize,
}

fn eng12(changed: bool) -> Value {
    json!({
        "id": "lin-synth-eng-12", "identifier": "ENG-12", "number": 12,
        "title": if changed { "Filter closed sessions (scope changed)" } else { "Filter closed sessions" },
        "description": if changed { "Synthetic ticket, edited during preparation." } else { "Synthetic ticket." },
        "url": "https://linear.app/synth-org/issue/ENG-12",
        "updatedAt": if changed { "2026-12-15T10:00:00Z" } else { "2026-12-14T09:00:00Z" },
        "state": {"name": "Todo"}, "team": {"key": "ENG"}
    })
}

#[async_trait]
impl LinearTransport for FixtureLinear {
    async fn query(&self, query: &LinearQuery) -> Result<Value, TicketFailure> {
        Ok(match query {
            LinearQuery::Viewer => json!({"viewer": {"id": "synth-linear-user"}, "organization": {"urlKey": "synth-org"}}),
            LinearQuery::TeamIssues { team, .. } if team == "ENG" => {
                json!({"issues": {"nodes": [eng12(false)], "pageInfo": {"hasNextPage": false, "endCursor": null}}})
            }
            LinearQuery::TeamIssues { .. } => json!({"issues": {"nodes": [], "pageInfo": {"hasNextPage": false}}}),
            LinearQuery::Issue { id } if id == "lin-synth-eng-12" => {
                self.reads.fetch_add(1, Ordering::SeqCst);
                json!({"issue": eng12(true)})
            }
            LinearQuery::Issue { .. } => json!({"issue": null}),
        })
    }
}
