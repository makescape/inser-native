//! Livraisons synthétiques de la recette US41, signées avec le secret que le fournisseur de test
//! leur donne. Données artificielles seulement : aucun dépôt, ticket, canal ou compte réel.
use super::adapters::sign;
use super::{Connector, MARKER, RawDelivery};
use serde_json::json;

/// Le catalogue des livraisons de recette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sample {
    /// Échec de CI d'`acme/api` (identifiant de livraison fixe : ses copies sont des répétitions).
    GithubCiFailure,
    /// Réussite de CI : hors du filtre « échecs ».
    GithubCiSuccess,
    /// Ticket Linear étiqueté `bug`.
    LinearBug,
    /// Mention de l'application dans un canal Slack.
    SlackMention,
    /// Déploiement échoué, webhook générique avec identifiant.
    WebhookDeploy,
    /// Même événement sans identifiant de livraison : brouillon et revue manuelle seulement.
    WebhookNoId,
    /// Webhook signé il y a deux heures : périmé.
    WebhookStale,
    /// Webhook produit par Inser lui-même : boucle.
    WebhookLoop,
    /// Webhook signé avec une autre clé : non vérifiable.
    WebhookForged,
    /// Webhook au schéma invalide (valeur non textuelle).
    WebhookMalformed,
    /// Échec GitHub d'une installation jamais reliée.
    UnknownOrigin,
}

impl Sample {
    pub const ALL: [Sample; 11] = [
        Sample::GithubCiFailure,
        Sample::GithubCiSuccess,
        Sample::LinearBug,
        Sample::SlackMention,
        Sample::WebhookDeploy,
        Sample::WebhookNoId,
        Sample::WebhookStale,
        Sample::WebhookLoop,
        Sample::WebhookForged,
        Sample::WebhookMalformed,
        Sample::UnknownOrigin,
    ];

    pub fn connector(self) -> Connector {
        match self {
            Sample::GithubCiFailure | Sample::GithubCiSuccess | Sample::UnknownOrigin => Connector::Github,
            Sample::LinearBug => Connector::Linear,
            Sample::SlackMention => Connector::Slack,
            _ => Connector::Webhook,
        }
    }
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)).unwrap_or_default()
}

fn headers(pairs: &[(&str, String)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()
}

/// La livraison `sample` pour l'installation `installation`, signée par `secret` à `now_ms`.
/// `serial` distingue des événements différents du même type (0 : l'événement canonique, dont les
/// copies sont des répétitions).
pub fn build(sample: Sample, installation: &str, secret: &[u8], now_ms: i64, serial: u32) -> RawDelivery {
    let suffix = if serial == 0 { String::new() } else { format!("-{serial}") };
    match sample {
        Sample::GithubCiFailure | Sample::GithubCiSuccess | Sample::UnknownOrigin => {
            let failure = sample != Sample::GithubCiSuccess;
            let run = if failure { 128 } else { 500 } + serial;
            let body = json!({
                "action": "completed",
                "workflow_run": {
                    "id": 9_000_000 + run,
                    "name": "CI",
                    "run_number": run,
                    "head_branch": "main",
                    "head_sha": "0123456789abcdef0123456789abcdef01234567",
                    "conclusion": if failure { "failure" } else { "success" },
                    "display_title": "Corrige le calcul des remises",
                    "html_url": format!("https://github.example.invalid/acme/api/actions/runs/{run}"),
                    "updated_at": rfc3339(now_ms - 60_000),
                },
                "repository": { "full_name": "acme/api" },
                "sender": { "login": "dev-fictif" },
            })
            .to_string()
            .into_bytes();
            let installation = if sample == Sample::UnknownOrigin { "9999" } else { installation };
            RawDelivery {
                connector: Connector::Github,
                installation: installation.into(),
                headers: headers(&[
                    ("X-GitHub-Event", "workflow_run".into()),
                    ("X-GitHub-Delivery", format!("gh-livraison-{run}")),
                    ("X-Hub-Signature-256", format!("sha256={}", sign(secret, &body))),
                ]),
                body,
            }
        }
        Sample::LinearBug => {
            let body = json!({
                "action": "create",
                "type": "Issue",
                "webhookTimestamp": now_ms - 30_000,
                "url": "https://linear.example.invalid/atelier/issue/ATL-42",
                "actor": { "name": "Personne Fictive" },
                "data": {
                    "identifier": format!("ATL-{}", 42 + serial),
                    "title": "Le export CSV plante sur les accents",
                    "description": "Étapes : ouvrir le rapport, exporter.",
                    "team": { "key": "ATL" },
                    "state": { "name": "Triage" },
                    "priority": 2,
                    "labels": [{ "name": "bug" }, { "name": "export" }],
                },
            })
            .to_string()
            .into_bytes();
            RawDelivery {
                connector: Connector::Linear,
                installation: installation.into(),
                headers: headers(&[
                    ("Linear-Event", "Issue".into()),
                    ("Linear-Delivery", format!("lin-livraison-42{suffix}")),
                    ("Linear-Signature", sign(secret, &body)),
                ]),
                body,
            }
        }
        Sample::SlackMention => {
            let ts = (now_ms / 1000).to_string();
            let body = json!({
                "type": "event_callback",
                "team_id": "T0EQUIPE",
                "api_app_id": "A0INSER",
                "event_id": format!("Ev0SLACK7{suffix}"),
                "event_time": now_ms / 1000 - 20,
                "event": { "type": "app_mention", "channel": "C0OPS", "user": "U0FICTIF", "text": "<@A0INSER> la recette de ce matin a échoué, peux-tu regarder ?", "thread_ts": "1797411580.000100" },
            })
            .to_string()
            .into_bytes();
            let mut message = format!("v0:{ts}:").into_bytes();
            message.extend_from_slice(&body);
            RawDelivery {
                connector: Connector::Slack,
                installation: installation.into(),
                headers: headers(&[
                    ("X-Slack-Request-Timestamp", ts),
                    ("X-Slack-Signature", format!("v0={}", sign(secret, &message))),
                ]),
                body,
            }
        }
        Sample::WebhookDeploy
        | Sample::WebhookNoId
        | Sample::WebhookStale
        | Sample::WebhookLoop
        | Sample::WebhookForged
        | Sample::WebhookMalformed => {
            let signed_at = if sample == Sample::WebhookStale { now_ms - 2 * 3_600_000 } else { now_ms };
            let mut body = json!({
                "specversion": "1",
                "id": format!("deploiement-77{suffix}"),
                "type": "deploy.failed",
                "subject": "service-paiements",
                "time_ms": signed_at - 10_000,
                "data": { "environment": "production", "service": "paiements", "version": "2.4.1", "actor": "pipeline-fictif" },
            });
            match sample {
                Sample::WebhookNoId => {
                    if let Some(o) = body.as_object_mut() {
                        o.remove("id");
                    }
                }
                Sample::WebhookLoop => {
                    body["id"] = json!(format!("deploiement-78{suffix}"));
                    body["data"]["actor"] = json!("inser-bot");
                    body["data"]["note"] = json!(format!("Relance demandée par Inser ({MARKER}deploiements/0)"));
                }
                Sample::WebhookMalformed => {
                    body["data"]["version"] = json!({ "major": 2 });
                }
                _ => {}
            }
            let body = body.to_string().into_bytes();
            let ts = signed_at.to_string();
            let key: &[u8] = if sample == Sample::WebhookForged { b"cle-qui-n-est-pas-celle-de-la-source" } else { secret };
            let mut message = format!("{ts}.").into_bytes();
            message.extend_from_slice(&body);
            RawDelivery {
                connector: Connector::Webhook,
                installation: installation.into(),
                headers: headers(&[("X-Inser-Timestamp", ts), ("X-Inser-Signature", format!("sha256={}", sign(key, &message)))]),
                body,
            }
        }
    }
}
