//! Double déterministe de deux hôtes pour le contrat mobile. Compilé pour les tests seulement :
//! il tient lui-même les associations, les reçus et les décisions, ce que la production ne simule
//! jamais. Les données viennent de `mobile/contract/v1/fixtures.json`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Access, CONTRACT, Capability, Cursor, DecideCall, ErrorCode, Event, HostSource, Method,
    Outcome, Receipt, Refusal, Resolution, ResolvedBy, bound_diff, ok, refused,
};

pub const FIXTURES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/contract/v1/fixtures.json"
));

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    device: String,
    account: String,
    grant_version: u32,
    projects: Vec<String>,
    capabilities: Vec<Capability>,
    expires_at_ms: i64,
    revoked: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct Alert {
    id: String,
    device: String,
    request: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Seed {
    grants: Vec<Grant>,
    alerts: Vec<Alert>,
}

struct Host {
    source: HostSource,
    seed: Seed,
    /// Reçus par (appareil, clé) : la clé d'idempotence n'est jamais partagée entre appareils.
    receipts: BTreeMap<(String, String), Receipt>,
    /// Décisions admises depuis un appareil : la seule écriture du contrat.
    writes: u32,
}

pub struct Double {
    hosts: Vec<Host>,
    pub now_ms: i64,
    accounts: BTreeMap<String, String>,
}

fn value<T: serde::Serialize>(v: Result<T, Refusal>) -> Result<Value, Refusal> {
    v.map(|v| serde_json::to_value(v).expect("sérialisation"))
}

/// `diffRepeat` n'existe que dans les données sources : il évite d'écrire 250 lignes à la main.
fn expand(mut host: Value) -> Value {
    if let Some(requests) = host.get_mut("requests").and_then(Value::as_array_mut) {
        for request in requests {
            let Some(repeat) = request.as_object_mut().and_then(|r| r.remove("diffRepeat")) else {
                continue;
            };
            let line = repeat["line"]
                .as_str()
                .expect("diffRepeat.line")
                .to_string();
            let times = repeat["times"].as_u64().expect("diffRepeat.times");
            let diff = request["diff"].as_array_mut().expect("diff");
            diff.extend((0..times).map(|_| Value::String(line.clone())));
        }
    }
    host
}

impl Double {
    pub fn load() -> Self {
        let fixtures: Value = serde_json::from_str(FIXTURES).expect("fixtures.json");
        assert_eq!(fixtures["contract"], CONTRACT);
        let hosts = fixtures["hosts"]
            .as_array()
            .expect("hosts")
            .iter()
            .map(|raw| {
                let raw = expand(raw.clone());
                Host {
                    source: serde_json::from_value(raw.clone()).expect("hôte source"),
                    seed: serde_json::from_value(raw).expect("associations du double"),
                    receipts: BTreeMap::new(),
                    writes: 0,
                }
            })
            .collect();
        let accounts = fixtures["devices"]
            .as_array()
            .expect("devices")
            .iter()
            .map(|d| {
                (
                    d["id"].as_str().expect("id").to_string(),
                    d["account"].as_str().expect("account").to_string(),
                )
            })
            .collect();
        Self {
            hosts,
            now_ms: fixtures["nowMs"].as_i64().expect("nowMs"),
            accounts,
        }
    }

    pub fn account_of(&self, device: &str) -> String {
        self.accounts.get(device).cloned().unwrap_or_default()
    }

    fn host(&mut self, id: &str) -> &mut Host {
        self.hosts
            .iter_mut()
            .find(|h| h.source.id == id)
            .expect("hôte du double")
    }

    pub fn source(&self, id: &str) -> &HostSource {
        &self
            .hosts
            .iter()
            .find(|h| h.source.id == id)
            .expect("hôte du double")
            .source
    }

    pub fn writes(&self, id: &str) -> u32 {
        self.hosts
            .iter()
            .find(|h| h.source.id == id)
            .map_or(0, |h| h.writes)
    }

    /// Une action faite sur le poste, hors du client mobile.
    pub fn host_action(&mut self, host: &str, action: &Value) {
        let now = self.now_ms;
        let source = &mut self.host(host).source;
        if let Some(id) = action.get("revise").and_then(Value::as_str) {
            let request = source
                .requests
                .iter_mut()
                .find(|r| r.id == id)
                .expect("demande");
            request.revision += 1;
            let event = Event::request("request.revised", request.turn, id, Some(request.revision));
            let session = request.session.clone();
            source.append(&session, event);
        } else if let Some(id) = action.get("resolve").and_then(Value::as_str) {
            let decision = serde_json::from_value(action["decision"].clone()).expect("décision");
            let request = source
                .requests
                .iter_mut()
                .find(|r| r.id == id)
                .expect("demande");
            request.resolution = Some(Resolution {
                decision,
                revision: request.revision,
                at_ms: now,
                by: ResolvedBy::Host,
            });
            let event =
                Event::request("request.resolved", request.turn, id, Some(request.revision));
            let session = request.session.clone();
            source.append(&session, event);
        } else {
            panic!("action d'hôte inconnue : {action}");
        }
    }

    /// Un appel du client mobile. L'enveloppe rendue est celle que verrait l'appareil.
    pub fn call(
        &mut self,
        host: &str,
        device: &str,
        account: &str,
        contract: &str,
        method: &str,
        params: &Value,
    ) -> Value {
        match self.answer(host, device, account, contract, method, params) {
            Ok(value) => ok(value),
            Err(refusal) => refused(&refusal),
        }
    }

    fn answer(
        &mut self,
        host_id: &str,
        device: &str,
        account: &str,
        contract: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, Refusal> {
        let now = self.now_ms;
        if contract != CONTRACT {
            return Err(Refusal::incompatible());
        }
        let Some(method) = Method::parse(method) else {
            return Err(Refusal::incompatible());
        };
        let host = self.host(host_id);
        let grant = host
            .seed
            .grants
            .iter()
            .find(|g| g.device == device && g.account == account)
            .ok_or(Refusal::new(ErrorCode::NotPaired))?
            .clone();
        if grant.revoked {
            return Err(Refusal::new(ErrorCode::Revoked));
        }
        if now >= grant.expires_at_ms {
            return Err(Refusal::new(ErrorCode::GrantExpired));
        }
        let access = Access::new(&host.source.offered, &grant.capabilities, &grant.projects);
        if let Some(needed) = method.needs() {
            if !access.capabilities.contains(&needed) {
                return Err(Refusal::missing(needed));
            }
        }
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .ok_or(Refusal::new(ErrorCode::InvalidParams))
        };
        match method {
            Method::Hello => Ok(json!({
                "host": host.source.host(),
                "device": grant.device,
                "account": grant.account,
                "grantVersion": grant.grant_version,
                "projects": grant.projects.iter().collect::<BTreeSet<_>>(),
                "offered": host.source.offered,
                "capabilities": access.capabilities,
                "expiresAtMs": grant.expires_at_ms,
                "limits": super::LIMITS,
            })),
            Method::Sessions => value(host.source.sessions(&access, now)),
            Method::Snapshot => value(host.source.snapshot(&access, text("sessionId")?, now)),
            Method::Events => {
                let after: Cursor =
                    serde_json::from_value(params.get("after").cloned().unwrap_or_default())
                        .map_err(|_| Refusal::new(ErrorCode::InvalidParams))?;
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .ok_or(Refusal::new(ErrorCode::InvalidParams))?;
                value(host.source.page(&access, text("sessionId")?, &after, limit))
            }
            Method::Request => value(
                host.source
                    .request(&access, text("requestId")?, now)
                    .map(|request| json!({"request": request})),
            ),
            Method::AlertOpen => {
                let id = text("alert")?;
                let alert = host
                    .seed
                    .alerts
                    .iter()
                    .find(|a| a.id == id && a.device == device)
                    .ok_or(Refusal::new(ErrorCode::NotFound))?;
                value(host.source.alert_target(&access, &alert.request))
            }
            Method::Receipt => {
                let key = (device.to_string(), text("key")?.to_string());
                host.receipts
                    .get(&key)
                    .map(|r| json!({"receipt": r}))
                    .ok_or(Refusal::new(ErrorCode::ReceiptUnknown))
            }
            Method::Decide => {
                Self::decide(host, &access, device, params, now).map(|r| json!({"receipt": r}))
            }
        }
    }

    /// L'autorité simulée : idempotence par clé, puis état, échéance, révision et diff complet.
    fn decide(
        host: &mut Host,
        access: &Access,
        device: &str,
        params: &Value,
        now: i64,
    ) -> Result<Receipt, Refusal> {
        let call: DecideCall = serde_json::from_value(params.clone())
            .map_err(|_| Refusal::new(ErrorCode::InvalidParams))?;
        if call.key.trim().is_empty() {
            return Err(Refusal::new(ErrorCode::InvalidParams));
        }
        let key = (device.to_string(), call.key.clone());
        if let Some(receipt) = host.receipts.get(&key) {
            let same = receipt.request_id == call.request_id
                && receipt.revision == call.revision
                && receipt.decision == call.decision;
            return if same {
                Ok(receipt.clone())
            } else {
                Err(Refusal::new(ErrorCode::KeyConflict))
            };
        }
        let view = host.source.request(access, &call.request_id, now)?;
        let request = host
            .source
            .requests
            .iter_mut()
            .find(|r| r.id == call.request_id)
            .ok_or(Refusal::new(ErrorCode::NotFound))?;
        if let Some(resolution) = &request.resolution {
            return Err(Refusal {
                resolution: Some(resolution.clone()),
                ..Refusal::new(ErrorCode::RequestResolved)
            });
        }
        if now >= request.expires_at_ms {
            return Err(Refusal::new(ErrorCode::RequestExpired));
        }
        if request.revision != call.revision {
            return Err(Refusal {
                revision: Some(request.revision),
                ..Refusal::new(ErrorCode::RevisionChanged)
            });
        }
        if request.sensitive && bound_diff(&request.diff).truncated {
            return Err(Refusal::new(ErrorCode::DiffIncomplete));
        }
        request.resolution = Some(Resolution {
            decision: call.decision,
            revision: call.revision,
            at_ms: now,
            by: ResolvedBy::Device,
        });
        let event = Event::request(
            "request.resolved",
            request.turn,
            &request.id,
            Some(request.revision),
        );
        let receipt = Receipt {
            key: call.key,
            host_id: view.host_id,
            session_id: view.session_id,
            request_id: view.request_id,
            revision: call.revision,
            decision: call.decision,
            scope: call.scope,
            outcome: Outcome::Applied,
            device: device.to_string(),
            at_ms: now,
        };
        host.source.append(&receipt.session_id, event);
        host.receipts.insert(key, receipt.clone());
        host.writes += 1;
        Ok(receipt)
    }
}
