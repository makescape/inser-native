//! Les règles d'une organisation, simulées : lues au démarrage du double comme un moteur le ferait,
//! comparées au fichier à chaque question, et opposées aux tours. Le vrai contrôle est celui
//! d'Orcharness : ici se prouvent l'écran et les refus, pas l'application des règles.

use serde_json::{Value, json};

use super::state::{R, State, parse, to_value};
use crate::harness::policy::*;

pub(super) struct Policy {
    /// Ce que le moteur a lu à son démarrage.
    loaded: PolicyView,
    /// Le fichier d'un scénario est relu ; un essai pose ses règles une fois pour toutes.
    watched: bool,
}

impl Policy {
    /// `None` : le double se tait, comme un moteur d'avant les règles.
    pub(super) fn of(given: Option<PolicyView>, demo: bool) -> Option<Self> {
        match given {
            Some(loaded) => Some(Self { loaded, watched: false }),
            None => demo.then(|| Self { loaded: inser_core::policy::read(), watched: true }),
        }
    }

    fn view(&self) -> PolicyView {
        let mut view = self.loaded.clone();
        if self.watched && inser_core::policy::read() != self.loaded {
            view.state = PolicyState::Changed;
        }
        if view.rules.as_ref().is_some_and(|rules| rules.audit.is_some()) {
            view.audit = Some(AuditStatus { state: AuditState::Open, bytes: 3 << 20, limit_bytes: 1 << 30, reason: None });
        }
        view
    }
}

impl State {
    pub(super) fn policy_status(&self, status: &mut Value) {
        let Some(policy) = &self.policy else { return };
        let view = policy.view();
        status["rpcProtocol"] = json!(4);
        status["policyProtocol"] = json!(1);
        status["policyState"] = to_value(&view.state);
        if let Some(digest) = view.digest {
            status["policyDigest"] = json!(digest);
        }
        status["auditProtocol"] = json!(1);
    }

    pub(super) fn policy_view(&self) -> R<Value> {
        Ok(to_value(&self.policy.as_ref().ok_or("unknown method: harness_policy")?.view()))
    }

    /// Le refus d'un départ, dans les mots d'un moteur.
    pub(super) fn policy_admits(&self, engine: Option<&str>, mode: Option<&str>) -> R<()> {
        let Some(view) = self.policy.as_ref().map(Policy::view) else { return Ok(()) };
        match (view.state, view.rules, view.organization) {
            (PolicyState::None, ..) => Ok(()),
            (PolicyState::Changed, ..) => Err("policy:changed: the organization's rules changed since this engine started. Restart the engine.".into()),
            (PolicyState::Applied, Some(rules), Some(organization)) => {
                let refuse = |key: &str, value: &str| Err(format!("policy:{key}: {organization} does not allow {value}."));
                if let Some(engine) = engine.filter(|engine| !rules.may_run(engine)) {
                    return refuse("engines", engine);
                }
                let asked = mode.and_then(|mode| serde_json::from_value::<PolicyMode>(json!(mode)).ok());
                match asked.filter(|mode| !rules.allows_mode(*mode)) {
                    Some(mode) => refuse("maxMode", mode.name()),
                    None => Ok(()),
                }
            }
            (_, _, _) => {
                let key = view.problem.map_or_else(|| "file".into(), |problem| problem.key);
                Err(format!("policy:invalid: {key}: unusable. The organization's rules cannot be read, so no turn can start. Contact your administrator."))
            }
        }
    }

    pub(super) fn audit_note(&self, params: &Value) -> R<Value> {
        let _: AuditNote = parse(params)?;
        self.policy.as_ref().ok_or("unknown method: harness_audit_note")?;
        Ok(Value::Null)
    }

    /// Trois lignes, chaînées comme celles d'un moteur, sans aucun texte de session.
    pub(super) fn audit_page(&self, params: &Value) -> R<Value> {
        let query: AuditQuery = parse(params)?;
        // Sans la règle, ce moteur n'a rien noté.
        if self.policy.as_ref().and_then(|p| p.loaded.rules.as_ref()?.audit).is_none() {
            return Ok(to_value(&AuditPage::default()));
        }
        let events = [
            ("rules", json!({"state": "applied"})),
            ("turn.started", json!({"engine": "claude", "connection": "account", "mode": "auto"})),
            ("card.decided", json!({"kind": "net.connect", "host": "docs.exemple.org", "decision": "allow", "by": "user"})),
        ];
        let mut prev = "0".repeat(64);
        let mut lines = Vec::new();
        for (i, (event, detail)) in events.into_iter().enumerate() {
            let seq = i as u64 + 1;
            let hash = format!("{seq:064}");
            let session = (seq > 1).then_some("desk-1795932000000-a41c09");
            lines.push((seq, json!({
                "seq": seq, "tsMs": self.clock + i as i64 * 1000, "machine": "9f3c", "user": "demo", "actor": "user", "event": event, "session": session,
                "turn": session.map(|_| 1), "project": session.map(|_| "termorcharness"), "detail": detail, "policy": "0", "prev": prev, "hash": hash,
            }).to_string()));
            prev = hash;
        }
        lines.retain(|(seq, _)| query.before_seq.is_none_or(|before| *seq < before));
        Ok(to_value(&AuditPage { lines: lines.into_iter().map(|(_, line)| line).collect(), has_more: false }))
    }
}
