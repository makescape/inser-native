//! Les vecteurs communs de `mobile/contract/v1/` rejoués sur le double de deux hôtes, puis lus
//! comme un client mobile les lirait. Aucun réseau, aucun fichier écrit.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::double::{Double, FIXTURES};
use super::*;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/v1/");
const CONTRACT_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/contract/v1/contract.json"
));
const CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/contract/v1/cases.json"
));
const TIMELINE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/contract/v1/timeline.json"
));
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/contract/README.md"
));
const VECTORS: [(&str, &str); 4] = [
    ("contract.json", CONTRACT_JSON),
    ("fixtures.json", FIXTURES),
    ("cases.json", CASES),
    ("timeline.json", TIMELINE),
];

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("JSON du contrat")
}

/// Les champs attendus doivent être égaux ; les tableaux sont comparés en entier.
fn subset(expected: &Value, actual: &Value, path: &str) -> Result<(), String> {
    match (expected, actual) {
        (Value::Object(want), Value::Object(got)) => want.iter().try_for_each(|(key, value)| {
            let next = format!("{path}.{key}");
            got.get(key)
                .ok_or(format!("{next} absent"))
                .and_then(|got| subset(value, got, &next))
        }),
        (Value::Array(want), Value::Array(got)) if want.len() == got.len() => want
            .iter()
            .zip(got)
            .enumerate()
            .try_for_each(|(i, (w, g))| subset(w, g, &format!("{path}[{i}]"))),
        _ if expected == actual => Ok(()),
        _ => Err(format!("{path} : attendu {expected}, obtenu {actual}")),
    }
}

/// Rejoue un cas sur un double neuf et rend chaque réponse vue par l'appareil.
fn replay(case: &Value) -> Vec<(String, Value)> {
    let mut double = Double::load();
    let id = case["id"].as_str().expect("id");
    let mut seen = Vec::new();
    for raw in case["steps"].as_array().expect("steps") {
        let host = raw["host"].as_str().expect("host");
        if let Some(action) = raw.get("hostAction") {
            double.host_action(host, action);
            continue;
        }
        let device = raw["device"].as_str().expect("device");
        let account = raw
            .get("account")
            .and_then(Value::as_str)
            .map_or_else(|| double.account_of(device), str::to_string);
        let contract = raw
            .get("contract")
            .and_then(Value::as_str)
            .unwrap_or(CONTRACT);
        let method = raw["method"].as_str().expect("method");
        let reply = double.call(host, device, &account, contract, method, &raw["params"]);
        let lost = raw.get("lose").and_then(Value::as_bool).unwrap_or(false);
        match raw.get("expect") {
            Some(expect) => {
                assert!(!lost, "{}: une réponse perdue n'a pas d'attendu", id);
                if let Err(e) = subset(expect, &reply, "") {
                    panic!(
                        "{} · {method} sur {host} par {device} : {e}\nréponse : {reply}",
                        id
                    );
                }
            }
            None => assert!(lost, "{} · {method} : attendu manquant", id),
        }
        if let Some(writes) = raw.get("writes").and_then(Value::as_u64) {
            assert_eq!(
                u64::from(double.writes(host)),
                writes,
                "{} · {method} : écritures sur {host}",
                id
            );
        }
        seen.push((host.to_string(), reply));
    }
    seen
}

#[test]
fn vectors_share_one_contract_version() {
    for (name, text) in VECTORS {
        assert_eq!(parse(text)["contract"], CONTRACT, "{name}");
    }
    assert_eq!(contract_major(CONTRACT), Some(1));
    assert_eq!(contract_major("inser.mobile/2"), Some(2));
    assert_eq!(contract_major("inser.mobile/x"), None);
    assert_eq!(contract_major("autre/1"), None);
    assert!(
        README.contains("inser.mobile/1"),
        "la documentation cite la version"
    );
    assert!(DIR.ends_with("mobile/contract/v1/"));
}

#[test]
fn vectors_contain_no_url_path_or_secret() {
    for (name, text) in VECTORS {
        let lower = text.to_lowercase();
        for forbidden in [
            "://", "/users/", "/home/", "c:\\", "token", "secret", "password", "bearer", "apikey",
        ] {
            assert!(!lower.contains(forbidden), "{name} contient {forbidden}");
        }
        // Aucune adresse ; `@@` d'un en-tête de hunk reste admis.
        let chars: Vec<char> = lower.chars().collect();
        assert!(
            !chars
                .windows(3)
                .any(|w| w[1] == '@' && w[0].is_alphanumeric() && w[2].is_alphanumeric()),
            "{name} : adresse"
        );
    }
    // Les identifiants sont synthétiques et lisibles des deux clients.
    let fixtures = parse(FIXTURES);
    let ids = fixtures["devices"]
        .as_array()
        .expect("devices")
        .iter()
        .map(|d| d["id"].clone())
        .chain(
            fixtures["accounts"]
                .as_array()
                .expect("accounts")
                .iter()
                .cloned(),
        )
        .chain(
            fixtures["hosts"]
                .as_array()
                .expect("hosts")
                .iter()
                .map(|h| h["id"].clone()),
        );
    for id in ids {
        let id = id.as_str().expect("identifiant");
        assert!(
            id.len() <= 16
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "{id}"
        );
    }
}

#[test]
fn contract_json_matches_production() {
    let contract = parse(CONTRACT_JSON);
    assert_eq!(
        contract["limits"],
        serde_json::to_value(LIMITS).expect("limites")
    );
    assert_eq!(
        contract["capabilities"],
        serde_json::to_value(Capability::ALL).expect("capacités")
    );
    let methods = contract["methods"].as_object().expect("méthodes");
    assert_eq!(methods.len(), Method::ALL.len());
    for method in Method::ALL {
        assert_eq!(
            methods[method.name()],
            serde_json::to_value(method.needs()).expect("capacité"),
            "{}",
            method.name()
        );
        assert_eq!(Method::parse(method.name()), Some(method));
        assert!(
            method.name().starts_with("mobile_"),
            "aucun nom du contrat harness_* n'est repris"
        );
    }
    let writes: Vec<_> = Method::ALL
        .into_iter()
        .filter(|m| m.writes())
        .map(Method::name)
        .collect();
    assert_eq!(contract["writes"], json!(writes));
    let errors = contract["errors"].as_object().expect("erreurs");
    assert_eq!(errors.len(), ErrorCode::KNOWN.len());
    for code in ErrorCode::KNOWN {
        let name = serde_json::to_value(code).expect("code");
        let handling = serde_json::to_value(code.handling()).expect("traitement");
        assert_eq!(errors[name.as_str().expect("nom")], handling);
        assert_eq!(
            serde_json::from_value::<ErrorCode>(name).expect("relu"),
            code
        );
    }
    assert_eq!(
        contract["unknownError"],
        serde_json::to_value(ErrorCode::Unknown.handling()).expect("inconnu")
    );
    for code in errors.keys() {
        assert!(
            README.contains(&format!("`{code}`")),
            "README : {code} non documenté"
        );
    }
}

#[test]
fn cases_replay_on_two_host_double() {
    let cases = parse(CASES);
    let cases = cases["cases"].as_array().expect("cases");
    let mut covered = BTreeSet::new();
    let mut steps = 0;
    for case in cases {
        covered.extend(
            case["covers"]
                .as_array()
                .expect("covers")
                .iter()
                .map(|c| c.as_str().expect("critère").to_string()),
        );
        steps += replay(case).len();
    }
    assert_eq!(
        covered,
        ["MOB-01.1", "MOB-01.2", "MOB-01.3"]
            .map(String::from)
            .into()
    );
    assert!(
        cases.len() >= 15 && steps >= 50,
        "{} cas, {steps} étapes",
        cases.len()
    );
}

/// MOB-01.1 : aucun texte témoin de A dans une réponse de B, ni l'inverse, ni le projet réservé.
#[test]
fn mob01_1_thread_of_b_never_shows_a() {
    let cases = parse(CASES);
    let mut replies = 0;
    for case in cases["cases"].as_array().expect("cases") {
        for (host, reply) in replay(case) {
            let text = reply.to_string();
            let (own, other) = if host == "host-a" {
                ("host-a", "host-b")
            } else {
                ("host-b", "host-a")
            };
            assert!(
                !text.contains(other),
                "{} : {other} dans une réponse de {own}",
                case["id"]
            );
            for witness in [
                "témoin-A",
                "témoin-B",
                "témoin-B2",
                "réservé",
                "proj-2",
                "ses-9",
                "req-9",
            ] {
                let allowed = (witness == "témoin-A" && host == "host-a")
                    || (witness == "témoin-B" && host == "host-b");
                assert!(
                    allowed || !text.contains(witness),
                    "{} : {witness} dans {text}",
                    case["id"]
                );
            }
            replies += 1;
        }
    }
    assert!(replies >= 50);
    // Mêmes identifiants de projet, session et demande sur les deux hôtes : seul l'hôte les distingue.
    let double = Double::load();
    let (a, b) = (double.source("host-a"), double.source("host-b"));
    assert_eq!(a.label, b.label);
    assert!(a.sessions.iter().any(|s| {
        b.sessions
            .iter()
            .any(|t| t.id == s.id && t.title == s.title)
    }));
    assert!(
        a.requests
            .iter()
            .any(|r| b.requests.iter().any(|q| q.id == r.id))
    );
}

/// MOB-01.2 : version incompatible, capacité absente, hors ligne ou appareil retiré. L'état
/// dégradé est rendu par la porte du client, avant tout appel d'écriture.
#[test]
fn mob01_2_degraded_gate_sends_no_write() {
    let mut double = Double::load();
    let mut hello = |host: &str, device: &str, contract: &str| {
        let account = double.account_of(device);
        double.call(host, device, &account, contract, "mobile_hello", &json!({}))
    };
    let gates = [
        (
            Gate::from_hello(&hello("host-b", "dev-phone", "inser.mobile/2")),
            Link::Online,
            Degraded::Incompatible,
        ),
        (
            Gate::from_hello(&hello("host-a", "dev-phone", CONTRACT)),
            Link::Online,
            Degraded::CapabilityMissing(Capability::DecisionOnce),
        ),
        (
            Gate::from_hello(&hello("host-b", "dev-tablet", CONTRACT)),
            Link::Online,
            Degraded::CapabilityMissing(Capability::DecisionOnce),
        ),
        (
            Gate::from_hello(&hello("host-b", "dev-lost", CONTRACT)),
            Link::Online,
            Degraded::Refused(ErrorCode::Revoked),
        ),
        (
            Gate::from_hello(&hello("host-b", "dev-old", CONTRACT)),
            Link::Online,
            Degraded::Refused(ErrorCode::GrantExpired),
        ),
        (
            Gate::from_hello(&hello("host-a", "dev-tablet", CONTRACT)),
            Link::Online,
            Degraded::Refused(ErrorCode::NotPaired),
        ),
        (
            Gate::from_hello(&hello("host-b", "dev-phone", CONTRACT)),
            Link::Offline,
            Degraded::Offline,
        ),
        (
            Gate::from_hello(&json!({"contract": "inser.mobile/9", "ok": {}})),
            Link::Online,
            Degraded::Incompatible,
        ),
        (
            Gate::from_hello(&json!("illisible")),
            Link::Online,
            Degraded::Incompatible,
        ),
    ];
    let mut sent = Vec::new();
    for (gate, link, expected) in &gates {
        let mut slot = DecisionSlot::default();
        let call = DecideCall {
            request_id: "req-1".into(),
            revision: 2,
            decision: Decision::Allow,
            scope: DecisionScope::Once,
            key: "key-g".into(),
        };
        match slot.prepare(gate, *link, "ses-1", 0, call) {
            Ok(call) => sent.push(call),
            Err(degraded) => assert_eq!(&degraded, expected),
        }
        assert_eq!(slot.slot(), &Slot::Idle, "aucune décision en vol");
    }
    assert!(sent.is_empty(), "aucune écriture ne part : {sent:?}");
    assert_eq!((double.writes("host-a"), double.writes("host-b")), (0, 0));

    // L'hôte A n'offre que la lecture : la lecture reste possible, l'action est dite indisponible.
    let account = double.account_of("dev-phone");
    let gate = Gate::from_hello(&double.call(
        "host-a",
        "dev-phone",
        &account,
        CONTRACT,
        "mobile_hello",
        &json!({}),
    ));
    assert_eq!(gate.check(Method::Snapshot, Link::Online), Ok(()));
    assert_eq!(
        gate.check(Method::Request, Link::Online),
        Err(Degraded::CapabilityMissing(Capability::DiffRead))
    );
    assert_eq!(
        gate.capabilities(),
        [Capability::SessionsRead, Capability::ThreadRead].into()
    );
    // L'hôte B accorde tout au téléphone : la porte laisse partir la décision.
    let gate = Gate::from_hello(&double.call(
        "host-b",
        "dev-phone",
        &account,
        CONTRACT,
        "mobile_hello",
        &json!({}),
    ));
    assert_eq!(gate.check(Method::Decide, Link::Online), Ok(()));
}

#[derive(Debug, PartialEq)]
struct Seen {
    outcome: Applied,
    cursor: Option<Cursor>,
    seqs: Vec<u64>,
    active: Vec<ActiveRequest>,
}

/// MOB-01.3 : répétition, chevauchement, réponse tardive de A, trou puis nouvel instantané.
#[test]
fn mob01_3_timeline_vectors_dedupe_and_resnapshot() {
    let vector = parse(TIMELINE);
    let follow = &vector["follow"];
    let mut timeline = Timeline::new(
        follow["hostId"].as_str().expect("hôte"),
        follow["sessionId"].as_str().expect("session"),
    );
    assert_eq!(
        timeline
            .apply_page(&serde_json::from_value(vector["steps"][1]["page"].clone()).expect("page")),
        Applied::NeedSnapshot
    );
    let mut outcomes = Vec::new();
    for step in vector["steps"].as_array().expect("steps") {
        let outcome = if let Some(snapshot) = step.get("snapshot") {
            timeline.apply_snapshot(&serde_json::from_value(snapshot.clone()).expect("instantané"))
        } else {
            timeline.apply_page(&serde_json::from_value(step["page"].clone()).expect("page"))
        };
        let expect = &step["expect"];
        let seen = Seen {
            outcome: outcome.clone(),
            cursor: timeline.cursor().cloned(),
            seqs: timeline.events().iter().map(|e| e.seq).collect(),
            active: timeline.active().to_vec(),
        };
        let wanted = Seen {
            outcome: match expect["outcome"].as_str().expect("outcome") {
                "replaced" => Applied::Replaced,
                "applied" => Applied::Applied {
                    added: expect["added"].as_u64().expect("added") as usize,
                    duplicates: expect["duplicates"].as_u64().expect("duplicates") as usize,
                },
                "need_snapshot" => Applied::NeedSnapshot,
                "other_source" => Applied::OtherSource,
                other => panic!("issue inconnue {other}"),
            },
            cursor: Some(serde_json::from_value(expect["cursor"].clone()).expect("curseur")),
            seqs: serde_json::from_value(expect["seqs"].clone()).expect("seqs"),
            active: serde_json::from_value(expect["active"].clone()).expect("actives"),
        };
        assert_eq!(seen, wanted, "{}", step["id"]);
        // Une seule demande active par identifiant, jamais un doublon de ligne.
        let ids: BTreeSet<_> = seen.active.iter().map(|a| &a.request_id).collect();
        assert_eq!(ids.len(), seen.active.len(), "{}", step["id"]);
        assert!(seen.seqs.windows(2).all(|w| w[0] < w[1]), "{}", step["id"]);
        outcomes.push(outcome);
    }
    assert!(outcomes.contains(&Applied::OtherSource) && outcomes.contains(&Applied::NeedSnapshot));
    assert_eq!(timeline.active().len(), 1);
    assert!(
        timeline
            .events()
            .iter()
            .all(|e| e.text.as_deref() != Some("témoin-A : pomme"))
    );
}

/// L'instantané du vecteur client est exactement celui que sert l'hôte B simulé.
#[test]
fn timeline_fresh_snapshot_matches_host_double() {
    let vector = parse(TIMELINE);
    let step = vector["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .find(|s| s.get("snapshotFromHost").is_some())
        .expect("étape");
    let from = &step["snapshotFromHost"];
    let mut double = Double::load();
    let device = from["device"].as_str().expect("appareil");
    let account = double.account_of(device);
    let reply = double.call(
        from["host"].as_str().expect("hôte"),
        device,
        &account,
        CONTRACT,
        "mobile_snapshot",
        &json!({"sessionId": from["sessionId"]}),
    );
    assert_eq!(reply, json!({"contract": CONTRACT, "ok": step["snapshot"]}));
    let decoded: Snapshot = decode(&reply).expect("instantané décodé");
    assert_eq!(
        serde_json::to_value(&decoded).expect("réencodé"),
        step["snapshot"],
        "décodage stable, sans perte"
    );
}

/// Interruption : la réponse d'une décision admise se perd. La reprise lit le reçu, ne renvoie
/// rien à l'aveugle, et une seule écriture existe sur l'hôte.
#[test]
fn lost_decision_reads_receipt_before_any_retry() {
    let mut double = Double::load();
    let account = double.account_of("dev-phone");
    let call = |double: &mut Double, method: &str, params: Value| {
        double.call("host-b", "dev-phone", &account, CONTRACT, method, &params)
    };
    let gate = Gate::from_hello(&call(&mut double, "mobile_hello", json!({})));
    let request: Value = decode(&call(
        &mut double,
        "mobile_request",
        json!({"requestId": "req-1"}),
    ))
    .expect("demande");
    let request: RequestView = serde_json::from_value(request["request"].clone()).expect("vue");
    assert_eq!(
        (request.state, request.revision, request.diff.truncated),
        (RequestState::Open, 2, false)
    );

    let mut slot = DecisionSlot::default();
    let decide = DecideCall {
        request_id: request.request_id.clone(),
        revision: request.revision,
        decision: Decision::Allow,
        scope: DecisionScope::Once,
        key: "key-r1".into(),
    };
    let sent = slot
        .prepare(&gate, Link::Online, "ses-1", 0, decide.clone())
        .expect("envoi autorisé");
    let _lost = call(
        &mut double,
        "mobile_decide",
        serde_json::to_value(&sent).expect("appel"),
    );
    slot.answered(None);
    assert_eq!(slot.slot(), &Slot::Uncertain(decide.clone()));
    assert_eq!(double.writes("host-b"), 1);

    // Pendant l'incertitude, aucune nouvelle décision ne part, même sur une autre clé.
    let other = DecideCall {
        key: "key-r2".into(),
        ..decide.clone()
    };
    assert_eq!(
        slot.prepare(&gate, Link::Online, "ses-1", 0, other),
        Err(Degraded::Uncertain)
    );
    assert_eq!(slot.receipt_key(), Some("key-r1"));
    // Hors ligne, le reçu ne peut pas être lu : l'état reste incertain.
    slot.reconcile(None);
    assert_eq!(slot.slot(), &Slot::Uncertain(decide.clone()));

    let receipt = call(&mut double, "mobile_receipt", json!({"key": "key-r1"}));
    slot.reconcile(Some(&receipt));
    let Slot::Settled(settled) = slot.slot() else {
        panic!("reçu attendu : {:?}", slot.slot())
    };
    assert_eq!(
        (settled.outcome, settled.revision, settled.host_id.as_str()),
        (Outcome::Applied, 2, "host-b")
    );
    assert_eq!(double.writes("host-b"), 1, "une seule écriture");

    // Une demande déjà tranchée : le client relit l'état sans réécrire.
    let mut again = DecisionSlot::default();
    let fresh = DecideCall {
        key: "key-r3".into(),
        ..decide
    };
    let sent = again
        .prepare(&gate, Link::Online, "ses-1", 0, fresh)
        .expect("porte ouverte");
    let reply = call(
        &mut double,
        "mobile_decide",
        serde_json::to_value(&sent).expect("appel"),
    );
    again.answered(Some(&reply));
    let Slot::Refused(refusal) = again.slot() else {
        panic!("refus attendu")
    };
    assert_eq!(refusal.code, ErrorCode::RequestResolved);
    assert_eq!(refusal.code.handling(), Handling::Reread);
    assert_eq!(double.writes("host-b"), 1);

    // Reçu inconnu : la décision n'a pas été admise ; relire la demande avant un nouvel essai.
    let mut unknown = DecisionSlot::default();
    let never = DecideCall {
        request_id: "req-3".into(),
        revision: 1,
        decision: Decision::Deny,
        scope: DecisionScope::Once,
        key: "key-r4".into(),
    };
    unknown
        .prepare(&gate, Link::Online, "ses-1", 0, never)
        .expect("porte ouverte");
    unknown.answered(None);
    unknown.reconcile(Some(&call(
        &mut double,
        "mobile_receipt",
        json!({"key": "key-r4"}),
    )));
    assert_eq!(unknown.slot(), &Slot::Idle);
    assert_eq!(double.writes("host-b"), 1);
}

/// Un résultat inconnu, illisible ou d'une autre version n'est jamais pris pour un succès.
#[test]
fn unknown_result_stays_uncertain() {
    let gate = Gate::from_hello(&json!({"contract": CONTRACT, "ok": {
        "host": {"id": "host-b", "label": "Atelier"}, "device": "dev-phone", "account": "acct-alpha", "grantVersion": 3,
        "projects": ["proj-1"], "offered": Capability::ALL, "capabilities": Capability::ALL, "expiresAtMs": 1,
        "limits": LIMITS,
    }}));
    let call = DecideCall {
        request_id: "req-1".into(),
        revision: 2,
        decision: Decision::Allow,
        scope: DecisionScope::Once,
        key: "key-u".into(),
    };
    for reply in [
        json!({"contract": CONTRACT, "error": {"code": "quota_hit"}}),
        json!({"contract": CONTRACT, "ok": {"receipt": {"key": "key-u"}}}),
        json!({"contract": CONTRACT, "ok": {"receipt": {
            "key": "key-u", "hostId": "host-b", "sessionId": "ses-1", "requestId": "req-1", "revision": 2,
            "decision": "allow", "scope": "once", "outcome": "queued", "device": "dev-phone", "atMs": 1}}}),
        json!({"contract": CONTRACT, "ok": {"receipt": {
            "key": "autre", "hostId": "host-b", "sessionId": "ses-1", "requestId": "req-1", "revision": 2,
            "decision": "allow", "scope": "once", "outcome": "applied", "device": "dev-phone", "atMs": 1}}}),
        json!({"contract": "inser.mobile/2", "ok": {}}),
        json!(null),
    ] {
        let mut slot = DecisionSlot::default();
        slot.prepare(&gate, Link::Online, "ses-1", 0, call.clone())
            .expect("porte ouverte");
        slot.answered(Some(&reply));
        assert_eq!(slot.slot(), &Slot::Uncertain(call.clone()), "{reply}");
    }
    let code: ErrorCode = serde_json::from_value(json!("quota_hit")).expect("code futur");
    assert_eq!(
        (code, code.handling()),
        (ErrorCode::Unknown, Handling::Receipt)
    );
}

#[test]
fn alert_payload_is_opaque() {
    let alert: AlertPayload =
        serde_json::from_value(json!({"contract": CONTRACT, "alert": "alr-b-7d1"}))
            .expect("alerte");
    assert_eq!(alert.alert, "alr-b-7d1");
    for leaky in [
        json!({"contract": CONTRACT, "alert": "alr-b-7d1", "title": "demo"}),
        json!({"contract": CONTRACT, "alert": "alr-b-7d1", "requestId": "req-1"}),
        json!({"contract": CONTRACT, "alert": "alr-b-7d1", "hostId": "host-b"}),
    ] {
        assert!(
            serde_json::from_value::<AlertPayload>(leaky.clone()).is_err(),
            "{leaky}"
        );
    }
    let contract = parse(CONTRACT_JSON);
    assert_eq!(contract["alert"], json!(["contract", "alert"]));
}

#[test]
fn diff_preview_is_bounded_by_lines_and_bytes() {
    let short: Vec<String> = ["-a", "+b"].map(String::from).into();
    assert_eq!(
        bound_diff(&short),
        DiffPreview {
            lines: short.clone(),
            total_lines: 2,
            truncated: false
        }
    );
    let many: Vec<String> = (0..250).map(|i| format!("+{i}")).collect();
    let preview = bound_diff(&many);
    assert_eq!(
        (preview.lines.len(), preview.total_lines, preview.truncated),
        (200, 250, true)
    );
    // Une ligne trop longue est coupée sur une frontière de caractère, sans dépasser le budget.
    let wide = vec!["é".repeat(10_000)];
    let preview = bound_diff(&wide);
    assert!(preview.truncated);
    assert!(preview.lines.iter().map(String::len).sum::<usize>() <= LIMITS.diff_bytes as usize);
    assert!(preview.lines[0].chars().all(|c| c == 'é'));
    assert_eq!(
        bound_diff(&[]),
        DiffPreview {
            lines: vec![],
            total_lines: 0,
            truncated: false
        }
    );
}

/// Un brouillon ou une décision ne part jamais hors connexion, même en lecture seule. Une page de
/// lecture répétée hors connexion n'altère pas l'état suivi.
#[test]
fn offline_queues_nothing() {
    let mut double = Double::load();
    let account = double.account_of("dev-phone");
    let gate = Gate::from_hello(&double.call(
        "host-b",
        "dev-phone",
        &account,
        CONTRACT,
        "mobile_hello",
        &json!({}),
    ));
    for method in Method::ALL {
        assert_eq!(
            gate.check(method, Link::Offline),
            Err(Degraded::Offline),
            "{}",
            method.name()
        );
    }
    let mut slot = DecisionSlot::default();
    let call = DecideCall {
        request_id: "req-1".into(),
        revision: 2,
        decision: Decision::Allow,
        scope: DecisionScope::Once,
        key: "key-o".into(),
    };
    assert_eq!(
        slot.prepare(&gate, Link::Offline, "ses-1", 0, call),
        Err(Degraded::Offline)
    );
    assert_eq!(slot.slot(), &Slot::Idle, "rien n'est mis en file");
    assert_eq!(double.writes("host-b"), 0);
}

#[test]
fn same_receipt_key_on_another_device_or_host_does_not_confirm_a_decision() {
    let mut double = Double::load();
    let hello = double.call(
        "host-b",
        "dev-phone",
        "acct-alpha",
        CONTRACT,
        "mobile_hello",
        &json!({}),
    );
    let gate = Gate::from_hello(&hello);
    let params = json!({"requestId": "req-1", "revision": 2, "decision": "allow", "scope": "once", "key": "same"});
    let call: DecideCall = serde_json::from_value(params.clone()).unwrap();
    let mut slot = DecisionSlot::default();
    let expiry = gate.hello.as_ref().unwrap().expires_at_ms;
    assert_eq!(
        slot.prepare(&gate, Link::Online, "ses-1", expiry, call.clone()),
        Err(Degraded::Refused(ErrorCode::GrantExpired))
    );
    assert_eq!(slot.slot(), &Slot::Idle);
    let answer = double.call(
        "host-b",
        "dev-phone",
        "acct-alpha",
        CONTRACT,
        "mobile_decide",
        &params,
    );
    for field in ["hostId", "sessionId", "device"] {
        let mut changed = answer.clone();
        changed["ok"]["receipt"][field] = json!("other");
        let mut trial = DecisionSlot::default();
        trial
            .prepare(&gate, Link::Online, "ses-1", double.now_ms, call.clone())
            .unwrap();
        trial.answered(Some(&changed));
        assert_eq!(trial.receipt_key(), Some("same"));
        trial.reconcile(Some(&changed));
        assert_eq!(trial.receipt_key(), Some("same"));
        trial.reconcile(Some(&answer));
        assert!(matches!(trial.slot(), Slot::Settled(_)));
    }
}

#[test]
fn rejected_page_never_advances_cursor_or_changes_active_requests() {
    let vectors: Value = serde_json::from_str(TIMELINE).unwrap();
    let first = serde_json::from_value(vectors["steps"][0]["snapshot"].clone()).unwrap();
    let mut thread = Timeline::new("host-b", "ses-1");
    assert_eq!(thread.apply_snapshot(&first), Applied::Replaced);
    let page: Page = serde_json::from_value(vectors["steps"][1]["page"].clone()).unwrap();
    for field in ["limit", "next", "revision"] {
        let mut altered = page.clone();
        match field {
            "limit" => altered.limit = 1,
            "next" => altered.next.seq = u64::MAX,
            _ => altered.events[0].revision = None,
        }
        assert_eq!(thread.apply_page(&altered), Applied::NeedSnapshot);
        assert_eq!(thread.cursor(), Some(&first.cursor));
        assert!(thread.active().is_empty());
    }
    assert!(matches!(thread.apply_page(&page), Applied::Applied { .. }));
    assert_eq!(thread.apply_snapshot(&first), Applied::NeedSnapshot);
    assert_eq!(thread.cursor(), Some(&page.next));
}

#[test]
fn sessions_also_checks_capability_when_project_matches() {
    let source = Double::load();
    let access = Access::new(
        &Capability::ALL,
        &[Capability::ThreadRead],
        &["proj-1".into()],
    );
    let error = source
        .source("host-a")
        .sessions(&access, 1800000000000)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CapabilityMissing);
    assert_eq!(error.capability, Some(Capability::SessionsRead));
}
