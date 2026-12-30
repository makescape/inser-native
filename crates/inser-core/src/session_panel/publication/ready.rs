//! DEV-INS-92 · Passer un brouillon en prête pour la revue, avec `gh`, sans le harness.
//!
//! GitHub ne le permet que par GraphQL. [`mark_ready`] relit le compte et la PR, n'envoie que la
//! mutation constante [`READY_MUTATION`] sur l'identifiant que GitHub vient de donner, puis relit
//! la PR. L'effet est idempotent : après une réponse perdue, la relecture dit ce qu'il en est et un
//! nouvel essai ne double rien. Aucune PR n'est fusionnée, fermée ni modifiée autrement.

use std::time::Duration;

use serde_json::Value;

use super::super::GH_DEADLINE;
use super::super::forge::ForgeKind;
use super::super::pr_link::{FORGE_HOST, ForgeRunner, ForgeTools, PrSnapshot};
use super::{Failure, Reader, reread, signed_out, signed_out_reason};
use crate::backend::{BackendError, ExecRequest};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

/// Rendre une PR prête pour la revue, et rien d'autre.
pub const READY_MUTATION: &str = "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{isDraft}}}";

/// GitHub peut mettre quelques secondes à montrer le nouvel état.
const SETTLE: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];

#[derive(Clone, Debug, PartialEq, Eq)]
// Valeur de passage, une par clic.
#[allow(clippy::large_enum_variant)]
pub enum ReadyOutcome {
    /// Prête pour la revue, relue sur GitHub.
    Ready(PrSnapshot),
    /// Rien n'a changé, avec la raison.
    Refused(String),
    /// GitHub n'a pas confirmé : relire la PR avant de recommencer.
    Uncertain(String),
}

fn reason(f: Failure) -> String {
    match f {
        Failure::Forbidden(e) | Failure::Unavailable(e) => e,
        Failure::NotFound => tr("GitHub did not find the pull request.", "GitHub ne trouve pas la pull request.").into(),
    }
}

/// Un identifiant GraphQL, tel que GitHub les donne.
fn valid_node(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '+' | '/'))
}

fn ready_request(tools: &ForgeTools, node: &str) -> ExecRequest {
    let mut request = ExecRequest::new(tools.gh.clone(), std::env::temp_dir()).args([
        "api",
        "graphql",
        "--hostname",
        FORGE_HOST,
        "-f",
        &format!("query={READY_MUTATION}"),
        "-f",
        &format!("id={node}"),
    ]);
    request.env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GH_NO_UPDATE_NOTIFIER".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ];
    request.timeout = Some(GH_DEADLINE);
    request
}

/// Passe `shown`, la PR telle que la fiche la montre, en prête pour la revue.
pub async fn mark_ready(runner: &dyn ForgeRunner, tools: &ForgeTools, shown: &PrSnapshot, now_ms: i64) -> ReadyOutcome {
    if shown.pr.kind() == ForgeKind::GitLab {
        return super::gitlab::mark_ready(runner, tools, shown, now_ms).await;
    }
    let reader = Reader { runner, tools, folder: None, lab: None };
    match reader.account().await {
        Ok(account) if account.eq_ignore_ascii_case(&shown.account) => {}
        Ok(account) => {
            return ReadyOutcome::Refused(tr_format!(
                "GitHub account changed ({} → {account}). Nothing was sent.",
                "Compte GitHub changé ({} → {account}). Rien n’est parti.",
                shown.account
            ));
        }
        Err(f) => return ReadyOutcome::Refused(reason(f)),
    }
    let read = || reread(runner, tools, &shown.pr, &shown.account, now_ms);
    match read().await {
        Ok(Some(s)) if s.state != "OPEN" => {
            return ReadyOutcome::Refused(tr("The pull request is no longer open.", "La pull request n’est plus ouverte.").into());
        }
        Ok(Some(s)) if !s.is_draft => return ReadyOutcome::Ready(s),
        Ok(Some(_)) => {}
        Ok(None) => return ReadyOutcome::Refused(reason(Failure::NotFound)),
        Err(f) => return ReadyOutcome::Refused(reason(f)),
    }
    let endpoint = format!("repos/{}/{}/pulls/{}", shown.pr.owner, shown.pr.repo, shown.pr.number);
    let node = match reader.get(&endpoint).await {
        Ok(v) => v["node_id"].as_str().filter(|id| valid_node(id)).map(str::to_string),
        Err(f) => return ReadyOutcome::Refused(reason(f)),
    };
    let Some(node) = node else {
        return ReadyOutcome::Refused(tr("gh: unreadable response", "gh : réponse illisible").into());
    };
    let (confirmed, refusal) = match runner.exec(&ready_request(tools, &node)).await {
        Ok(out) if out.success() && !out.timed_out => {
            let said = serde_json::from_slice::<Value>(&out.stdout).unwrap_or_default();
            (said["data"]["markPullRequestReadyForReview"]["pullRequest"]["isDraft"] == false, None)
        }
        Ok(out) if signed_out(&out) => (false, Some(signed_out_reason())),
        // GraphQL dit le refus sans code HTTP ; la sortie n'est jamais recopiée.
        Ok(out) if !out.timed_out && !out.cancelled && out.stderr_text().to_lowercase().contains("permission") => (
            false,
            Some(tr_format!(
                "GitHub does not let {} change this pull request.",
                "GitHub ne laisse pas {} modifier cette pull request.",
                shown.account
            )),
        ),
        Err(BackendError::ProgramNotFound(_)) => (false, Some(tr("gh was not found", "gh est introuvable").into())),
        _ => (false, None),
    };
    // L'état relu fait foi, quelle qu'ait été la réponse.
    let mut waits = SETTLE.iter();
    loop {
        match read().await {
            Ok(Some(s)) if !s.is_draft => return ReadyOutcome::Ready(s),
            // La réponse de GitHub l'a déjà dit : cette lecture est seulement en retard.
            Ok(Some(s)) if confirmed && waits.len() == 0 => return ReadyOutcome::Ready(PrSnapshot { is_draft: false, ..s }),
            Ok(_) if refusal.is_some() => return ReadyOutcome::Refused(refusal.unwrap_or_default()),
            _ => {}
        }
        match waits.next() {
            Some(wait) => tokio::time::sleep(*wait).await,
            None => {
                return ReadyOutcome::Uncertain(
                    tr(
                        "GitHub did not confirm the change. Refresh the pull request before trying again.",
                        "GitHub n’a pas confirmé le changement. Actualise la pull request avant de réessayer.",
                    )
                    .into(),
                );
            }
        }
    }
}
