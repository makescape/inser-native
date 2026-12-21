//! US90 · origine d'un message (`messageOriginProtocol` 1), comme le Kernel candidat
//! (`amont/90-message-origin`) : annoncée par `harness_status`, acceptée sur `harness_start`,
//! `harness_send`, `harness_resume` et `harness_steer`, validée avant tout effet avec ses
//! messages exacts, rendue sur la ligne utilisateur de ce message (`Entry.origin`) et sur aucune
//! autre : un tour d'objectif, un réveil ou une notice n'en ont jamais. Hors empreinte
//! d'idempotence. Seulement avec [`super::MockOptions::message_origin`] ; sans elle, le double
//! est un hôte plus ancien qui ignore le champ sans rien dire.

use serde_json::Value;

use super::state::{R, State};
use crate::harness::contract::{MESSAGE_ORIGIN_MAX, MESSAGE_ORIGIN_PROTOCOL, MessageOrigin};

impl State {
    pub(super) fn message_origin_status(&self, status: &mut Value) {
        if self.message_origin {
            status["messageOriginProtocol"] = Value::from(MESSAGE_ORIGIN_PROTOCOL);
        }
    }

    /// L'`origin` d'une requête, et la requête sans lui (ce que le reste du double lit, empreinte
    /// d'idempotence comprise). `None` s'il est absent ou `null`, ou si le double ne l'annonce pas :
    /// il l'ignore alors, comme 0.6.8. Refusé avant tout effet sinon.
    pub(super) fn take_origin(&self, params: &Value) -> R<(Option<MessageOrigin>, Value)> {
        let origin = if self.message_origin {
            checked_origin(params.get("origin")).map_err(|e| format!("invalid parameters: {e}"))?
        } else {
            None
        };
        let mut rest = params.clone();
        if let Some(object) = rest.as_object_mut() {
            object.remove("origin");
        }
        Ok((origin, rest))
    }
}

/// La validation du candidat (`rpc/src/session.rs`, `checked_origin`) : objet, puis `client`,
/// puis `request`, puis aucune autre propriété. L'erreur nomme la propriété, jamais la valeur.
fn checked_origin(raw: Option<&Value>) -> Result<Option<MessageOrigin>, String> {
    let mut object = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(object)) => object.clone(),
        Some(_) => return Err("origin: an object { client, request } is expected".into()),
    };
    let mut text = |property: &str| match object.remove(property).as_ref().and_then(Value::as_str) {
        Some(t) if (1..=MESSAGE_ORIGIN_MAX).contains(&t.chars().count()) && !t.chars().any(char::is_control) => Ok(t.to_owned()),
        Some(_) => Err(format!("origin.{property}: 1 to {MESSAGE_ORIGIN_MAX} Unicode characters without control characters are expected")),
        None => Err(format!("origin.{property}: a string is expected")),
    };
    let origin = MessageOrigin { client: text("client")?, request: text("request")? };
    if !object.is_empty() {
        return Err("origin: only client and request are accepted".into());
    }
    Ok(Some(origin))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::harness::contract::{Entry, Role, Update};
    use crate::harness::mock::tests::{Fixture, flags};
    use crate::harness::mock::{MockOptions, MockSteering};

    const ID: &str = "desk-1795942800000-orig01";

    fn fixture(origin: bool, goal: bool) -> Fixture {
        let f = Fixture::new(MockOptions {
            message_origin: origin,
            steering: Some(MockSteering::default()),
            flags_file: flags(&[("runtime.goal", goal)]),
            seed: Some(7),
            ..MockOptions::instant()
        });
        f.subscribe();
        f
    }

    fn o(client: &str, request: &str) -> MessageOrigin {
        MessageOrigin::new(client, request).unwrap()
    }

    fn start(f: &Fixture, consigne: &str, origin: Value) -> Result<Value, String> {
        let mut p = json!({ "taskId": ID, "repo": "C:/Projets/inser", "engine": "codex", "placement": "worktree",
            "permissionMode": "auto", "consigne": consigne, "attachments": [] });
        if !origin.is_null() {
            p["origin"] = origin;
        }
        f.call("harness_start", p)
    }

    fn with(mut p: Value, origin: &MessageOrigin) -> Value {
        p["origin"] = serde_json::to_value(origin).unwrap();
        p
    }

    fn line(e: &Entry) -> (String, Option<MessageOrigin>) {
        (e.content.iter().filter_map(|b| b.message_text()).collect(), e.origin.clone())
    }

    /// Les lignes utilisateur relues (`harness_transcript`).
    fn replay(f: &Fixture) -> Vec<(String, Option<MessageOrigin>)> {
        let entries: Vec<Entry> = serde_json::from_value(f.call("harness_transcript", json!({ "taskId": ID })).unwrap()).unwrap();
        entries.iter().filter(|e| e.role == Role::User).map(line).collect()
    }

    /// Les lignes utilisateur reçues en direct (`entries`).
    fn live(f: &Fixture) -> Vec<(String, Option<MessageOrigin>)> {
        f.updates()
            .iter()
            .flat_map(|u| match u {
                Update::Entries { entries, .. } => entries.iter().filter(|e| e.role == Role::User).map(line).collect(),
                _ => vec![],
            })
            .collect()
    }

    /// Le dernier tour vu au transcript.
    fn turn(f: &Fixture) -> i64 {
        let entries: Vec<Entry> = serde_json::from_value(f.call("harness_transcript", json!({ "taskId": ID })).unwrap()).unwrap();
        entries.iter().filter_map(|e| e.turn).max().unwrap_or(0)
    }

    // Les refus exacts du candidat, avant tout effet ; `null` et l'absence ne sont rien.
    #[test]
    fn valide_comme_le_candidat_avant_tout_effet() {
        let f = fixture(true, false);
        let shape = "invalid parameters: origin: an object { client, request } is expected";
        let bounds = |p: &str| format!("invalid parameters: origin.{p}: 1 to 64 Unicode characters without control characters are expected");
        let cases = [
            (json!("x"), shape.to_string()),
            (json!(7), shape.to_string()),
            (json!([]), shape.to_string()),
            (json!({ "client": "X" }), "invalid parameters: origin.request: a string is expected".into()),
            (json!({ "client": 3, "request": "r" }), "invalid parameters: origin.client: a string is expected".into()),
            (json!({ "client": "", "request": "r" }), bounds("client")),
            (json!({ "client": "a\nb", "request": "r" }), bounds("client")),
            (json!({ "client": "X", "request": "é".repeat(65) }), bounds("request")),
            (json!({ "client": "X", "request": "r", "requestKey": "k" }), "invalid parameters: origin: only client and request are accepted".into()),
        ];
        for (origin, refused) in cases {
            assert_eq!(start(&f, "Bonjour.", origin.clone()).unwrap_err(), refused, "{origin}");
            assert!(f.call("harness_transcript", json!({ "taskId": ID })).is_err(), "aucune tâche créée");
        }
        start(&f, "Bonjour.", json!({ "client": "é".repeat(64), "request": "𝄞".repeat(64) })).expect("64 caractères acceptés");
        assert_eq!(f.call("harness_status", Value::Null).unwrap()["messageOriginProtocol"], 1);
    }

    // Sans l'option : ni annonce ni étiquette ; le champ, même invalide, est ignoré comme par 0.6.8.
    #[test]
    fn sans_option_l_hote_ignore_le_champ() {
        let f = fixture(false, false);
        assert!(f.call("harness_status", Value::Null).unwrap().get("messageOriginProtocol").is_none());
        start(&f, "Bonjour.", json!("pas un objet")).expect("ignoré");
        f.settle();
        assert_eq!(replay(&f), [("Bonjour.".to_string(), None)]);
        assert!(!f.call("harness_transcript", json!({ "taskId": ID })).unwrap().to_string().contains("\"origin\""));
    }

    // Départ, envoi, guidage et reprise : chaque ligne a la sienne, en direct comme en relecture ;
    // un message sans origine n'a pas de clé `origin`.
    #[test]
    fn chaque_ligne_porte_l_origine_de_son_message() {
        let f = fixture(true, false);
        let (a, b, c, d) = (o("A", "r_a"), o("B", "r_b"), o("C", "r_c"), o("D", "r_d"));
        start(&f, "Départ.", serde_json::to_value(&a).unwrap()).unwrap();
        f.step_until(|f| turn(f) == 1);
        let guide = json!({ "taskId": ID, "expectedTurn": 1, "text": "Garde l’API." });
        assert_eq!(f.call("harness_steer", with(guide, &b)).unwrap(), json!({ "status": "steered" }));
        f.settle();
        f.send(ID, "Local.").unwrap();
        f.settle();
        f.call("harness_send", with(json!({ "taskId": ID, "consigne": "Envoi.", "attachments": [] }), &c)).unwrap();
        f.settle();
        f.call("harness_close", json!({ "taskId": ID })).unwrap();
        let resume = json!({ "taskId": ID, "engine": "codex", "consigne": "Reprise.", "attachments": [] });
        f.call("harness_resume", with(resume, &d)).unwrap();
        f.settle();
        let expected = vec![
            ("Départ.".to_string(), Some(a)),
            ("Garde l’API.".to_string(), Some(b)),
            ("Local.".to_string(), None),
            ("Envoi.".to_string(), Some(c)),
            ("Reprise.".to_string(), Some(d)),
        ];
        assert_eq!(replay(&f), expected);
        assert_eq!(live(&f), expected);
        let raw = f.call("harness_transcript", json!({ "taskId": ID })).unwrap();
        let local = raw.as_array().unwrap().iter().find(|e| e["content"][0]["text"] == "Local.").unwrap();
        assert!(local.get("origin").is_none(), "{local}");
    }

    // `/goal` : la ligne de la commande porte l'origine, les tours d'objectif et les notices jamais.
    #[test]
    fn goal_et_tours_automatiques_sans_etiquette() {
        let f = fixture(true, true);
        let (a, b) = (o("A", "r_a"), o("B", "r_b"));
        start(&f, "/goal Un objectif bloqué", serde_json::to_value(&a).unwrap()).unwrap();
        f.settle();
        f.call("harness_send", with(json!({ "taskId": ID, "consigne": "/goal resume", "attachments": [] }), &b)).unwrap();
        f.settle();
        assert_eq!(replay(&f), [("/goal Un objectif bloqué".to_string(), Some(a)), ("/goal resume".to_string(), Some(b))]);
        let raw = f.call("harness_transcript", json!({ "taskId": ID })).unwrap();
        let entries = raw.as_array().unwrap();
        let goal_turns = entries.iter().filter(|e| e["content"][0]["kind"] == "turn.started").count();
        assert!(goal_turns >= 2, "au moins deux tours d'objectif : {raw}");
        let labelled = entries.iter().filter(|e| e.get("origin").is_some()).count();
        assert_eq!(labelled, 2, "seules les deux lignes de commande : {raw}");
    }

    // Même clé, autre origine : la même demande (hors empreinte), un seul message, la première.
    #[test]
    fn l_origine_ne_compte_pas_dans_l_idempotence() {
        let f = fixture(true, false);
        start(&f, "Départ.", Value::Null).unwrap();
        f.settle();
        let send = json!({ "taskId": ID, "consigne": "Une fois.", "attachments": [], "idempotencyKey": "k-1" });
        f.call("harness_send", with(send.clone(), &o("A", "r_a"))).unwrap();
        f.settle();
        assert_eq!(f.call("harness_send", with(send, &o("B", "r_b"))).unwrap(), Value::Null);
        f.settle();
        assert_eq!(replay(&f)[1..], [("Une fois.".to_string(), Some(o("A", "r_a")))]);
    }

    // Le relevé de contexte que le double journalise en fin de tour ne compte pas l'origine :
    // le même tour, avec ou sans elle, mesure pareil.
    #[test]
    fn l_origine_ne_compte_pas_dans_le_contexte_estime() {
        let used = |origin: Value| {
            let f = fixture(true, false);
            start(&f, "Départ.", origin).unwrap();
            f.settle();
            let events = f.call("harness_journal", json!({ "taskId": ID, "kinds": ["engine.codex.usage"], "limit": 10 })).unwrap();
            events[0]["payload"]["tokenUsage"]["last"]["totalTokens"].as_u64().unwrap_or_else(|| panic!("un relevé : {events}"))
        };
        let wide = serde_json::to_value(o(&"X".repeat(64), &"r".repeat(64))).unwrap();
        assert_eq!(used(wide), used(Value::Null));
    }
}
