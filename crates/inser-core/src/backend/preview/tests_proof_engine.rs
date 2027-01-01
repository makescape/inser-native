//! US24 · T120 · Moteur réel sans l'exécuter : sélection d'un élément et diagnostics de console
//! et de réseau traduits depuis des messages du protocole inventés. Aucun navigateur, processus,
//! réseau ni script : seulement des paquets JSON synthétiques et un tube simulé en mémoire.

use super::cdp::{pump_with, CdpCodec, Framer, MAX_TRACKED_REQUESTS, PROOF_PROBES};
use super::proof::{RawField, RawFieldSurvey};
use super::proof::{PickOutcome, PickedElement};
use super::*;
use crate::session_panel::servers::VerifiedLink;

use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const NOW_S: f64 = 1_800_000_000.0;
const NOW_MS: i64 = 1_800_000_000_000;
const PAGE: &str = "http://127.0.0.1:3000/";
/// Ce qui ne doit jamais sortir du codec.
const SECRETS: [&str; 7] = ["topsecret", "sid=", "Bearer", "leak", "hunter2", "card-4111", "preview-secret"];

fn viewport() -> Viewport {
    Viewport::clamped(800, 600, 200)
}

fn bytes(v: Value) -> Vec<u8> {
    serde_json::to_vec(&v).unwrap()
}

fn methods(messages: &[Value]) -> Vec<&str> {
    messages.iter().map(|m| m["method"].as_str().unwrap()).collect()
}

fn assert_no_secret(what: &str, text: &str) {
    for s in SECRETS {
        assert!(!text.contains(s), "{what} contient {s} : {text}");
    }
}

/// Cible attachée, réglages acceptés, puis chaque sonde reçoit la réponse de `answer`.
/// Rend le codec, les événements produits et les sondes envoyées.
fn codec_with(answer: impl Fn(&str) -> Value) -> (CdpCodec, Vec<EngineEvent>, Vec<Value>) {
    let mut c = CdpCodec::new(viewport());
    let start = c.start();
    c.incoming(&bytes(json!({ "id": start[0]["id"], "result": {} })));
    let create = start.iter().find(|m| m["method"] == "Target.createTarget").unwrap()["id"].clone();
    let attach = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } }))).replies;
    let setup = c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies;
    let mut events = Vec::new();
    let mut probes = Vec::new();
    for m in &setup {
        let inc = c.incoming(&bytes(json!({ "id": m["id"], "result": {} })));
        events.extend(inc.events);
        probes.extend(inc.replies);
    }
    for m in &probes {
        let mut reply = answer(m["method"].as_str().unwrap());
        reply["id"] = m["id"].clone();
        events.extend(c.incoming(&bytes(reply)).events);
    }
    (c, events, probes)
}

fn accept_all() -> CdpCodec {
    codec_with(|_| json!({ "result": {} })).0
}

/// Le document principal validé et chargé.
fn loaded(c: &mut CdpCodec, loader: &str, url: &str) {
    page_event(c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": loader, "url": url } }));
    page_event(c, "Page.loadEventFired", json!({}));
}

fn page_event(c: &mut CdpCodec, method: &str, params: Value) -> cdp::Incoming {
    c.incoming(&bytes(json!({ "method": method, "sessionId": "S1", "params": params })))
}

fn main_context(c: &mut CdpCodec, id: i64) {
    page_event(c, "Runtime.executionContextCreated", json!({ "context": { "id": id, "origin": "http://127.0.0.1:3000", "auxData": { "frameId": "T1", "isDefault": true, "type": "default" } } }));
}

/// Un codec démontré, sur une page chargée avec son contexte principal 1.
fn live_codec() -> CdpCodec {
    let mut c = accept_all();
    loaded(&mut c, "L1", PAGE);
    main_context(&mut c, 1);
    c
}

fn answer(c: &mut CdpCodec, message: &Value, mut reply: Value) -> cdp::Incoming {
    reply["id"] = message["id"].clone();
    c.incoming(&bytes(reply))
}

/// Mène une sélection : chaque réponse répond au dernier message envoyé. Rend tous les messages
/// envoyés et tous les événements.
fn drive_pick(c: &mut CdpCodec, id: u64, point: (f32, f32), answers: &[Value]) -> (Vec<Value>, Vec<EngineEvent>) {
    let mut sent = c.command(&EngineCommand::Pick { id, x: point.0, y: point.1 });
    let mut events = c.take_events();
    let mut all = sent.clone();
    for a in answers {
        let Some(last) = sent.last().cloned() else { break };
        let inc = answer(c, &last, a.clone());
        events.extend(inc.events);
        sent = inc.replies;
        all.extend(sent.clone());
    }
    (all, events)
}

fn located(node: i64, frame: &str) -> Value {
    json!({ "result": { "backendNodeId": node, "frameId": frame, "nodeId": 0 } })
}

/// La réponse de `DOM.describeNode` : les attributs (dont des valeurs privées) sont présents dans
/// le paquet, ils ne doivent jamais en sortir.
fn described(tag: &str, node_type: i64) -> Value {
    json!({ "result": { "node": { "nodeId": 0, "backendNodeId": 42, "nodeType": node_type, "nodeName": tag.to_uppercase(), "localName": tag,
        "nodeValue": "", "attributes": ["class", "cta", "data-token", "preview-secret", "value", "hunter2"] } } })
}

fn ax(node: i64, role: &str, name: &str, properties: Value) -> Value {
    json!({ "result": { "nodes": [{ "nodeId": "9", "ignored": false, "backendDOMNodeId": node, "role": { "type": "role", "value": role },
        "name": { "type": "computedString", "value": name }, "properties": properties, "value": { "type": "string", "value": "hunter2" } }] } })
}

fn boxed(x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({ "result": { "model": { "border": [x, y, x + w, y, x + w, y + h, x, y + h], "content": [0, 0, 0, 0, 0, 0, 0, 0], "width": w, "height": h } } })
}

fn error(code: i64, message: &str) -> Value {
    json!({ "error": { "code": code, "message": message } })
}

fn picked(events: &[EngineEvent], id: u64) -> Option<Option<RawElement>> {
    events.iter().find_map(|e| match e {
        EngineEvent::Picked { id: i, element } if *i == id => Some(element.clone()),
        _ => None,
    })
}

const NO_NODE: i64 = -32000;

// ---------- capacités ----------

#[test]
fn us24_capacites_verifiees_apres_la_garde_puis_annoncees_une_fois() {
    let mut c = CdpCodec::new(viewport());
    let start = c.start();
    c.incoming(&bytes(json!({ "id": start[0]["id"], "result": {} })));
    let create = start[2]["id"].clone();
    let attach = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } }))).replies;
    let setup = c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies;
    assert!(!methods(&setup).iter().any(|m| PROOF_PROBES.contains(m)), "aucune sonde avant la garde");
    for m in &setup[..setup.len() - 1] {
        let inc = c.incoming(&bytes(json!({ "id": m["id"], "result": {} })));
        assert!(inc.replies.is_empty() && inc.events.is_empty());
    }
    let last = c.incoming(&bytes(json!({ "id": setup.last().unwrap()["id"], "result": {} })));
    assert_eq!(last.events, vec![EngineEvent::Ready]);
    assert_eq!(methods(&last.replies), PROOF_PROBES.to_vec());
    assert!(last.replies.iter().all(|m| m["sessionId"] == "S1"), "sondes limitées à la cible de l'onglet");
    assert_eq!(last.replies[5]["params"], json!({ "maxTotalBufferSize": 0, "maxResourceBufferSize": 0, "maxPostDataSize": 0 }));
    assert!(!methods(&last.replies).iter().any(|m| m.starts_with("Runtime.evaluate") || m.contains("callFunction")), "aucun script");

    // Avant la fin des sondes : rien n'est ouvert.
    loaded(&mut c, "L1", PAGE);
    assert!(c.command(&EngineCommand::Pick { id: 1, x: 10.0, y: 10.0 }).is_empty());
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 1, element: None }]);
    main_context(&mut c, 1);
    let early = page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "tôt" }] }));
    assert!(early.events.is_empty(), "diagnostic refusé avant démonstration");

    let mut announced = Vec::new();
    for m in &last.replies {
        // « Aucun nœud » prouve que la méthode existe.
        let r = if m["method"] == "Runtime.enable" || m["method"] == "Network.enable" { json!({ "result": {} }) } else { error(NO_NODE, "No node found") };
        announced.extend(answer(&mut c, m, r).events);
    }
    assert_eq!(announced, vec![EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true }]);
    // Une réponse répétée n'annonce rien de plus.
    assert!(answer(&mut c, &last.replies[0], json!({ "result": {} })).events.is_empty());
}

#[test]
fn us24_methode_absente_ou_domaine_refuse_garde_la_capacite_fermee() {
    let missing = |name: &'static str| move |m: &str| if m == name { error(-32601, &format!("'{m}' wasn't found")) } else { json!({ "result": {} }) };
    for method in ["DOM.getNodeForLocation", "DOM.describeNode", "DOM.getBoxModel"] {
        let (_, events, _) = codec_with(missing(method));
        assert!(events.contains(&EngineEvent::ProofCapabilities { element_selection: false, diagnostics: true }), "{method}");
    }
    for method in ["Runtime.enable", "Network.enable"] {
        let (mut c, events, _) = codec_with(|m| if m == method { error(NO_NODE, "refusé") } else { json!({ "result": {} }) });
        assert!(events.contains(&EngineEvent::ProofCapabilities { element_selection: true, diagnostics: false }), "{method}");
        // Aucun diagnostic ne sort d'un domaine non démontré.
        loaded(&mut c, "L1", PAGE);
        main_context(&mut c, 1);
        let console = page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] }));
        page_event(&mut c, "Network.requestWillBeSent", json!({ "requestId": "N1", "loaderId": "L1", "frameId": "T1", "type": "Fetch", "wallTime": NOW_S, "timestamp": 1.0, "request": { "method": "GET", "url": PAGE } }));
        let failed = page_event(&mut c, "Network.loadingFailed", json!({ "requestId": "N1", "timestamp": 1.1, "errorText": "net::ERR_FAILED", "canceled": false }));
        assert!(console.events.is_empty() && failed.events.is_empty(), "{method}");
    }
    // Sélection sans démonstration : aucune commande DOM envoyée.
    let (mut c, _, _) = codec_with(missing("DOM.describeNode"));
    loaded(&mut c, "L1", PAGE);
    assert!(c.command(&EngineCommand::Pick { id: 3, x: 10.0, y: 10.0 }).is_empty());
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 3, element: None }]);
}

// ---------- sélection ----------

#[test]
fn us24_selection_par_identifiant_de_noeud_sans_script_ni_attribut() {
    let mut c = live_codec();
    let baseline = c.pending_replies();
    let (sent, events) = drive_pick(
        &mut c,
        7,
        (50.4, 210.9),
        &[located(42, "T1"), described("button", 1), ax(42, "button", "Save", json!([{ "name": "focusable", "value": { "type": "booleanOrUndefined", "value": true } }])), boxed(40.0, 200.0, 120.0, 32.0)],
    );
    assert_eq!(methods(&sent), vec!["DOM.getNodeForLocation", "DOM.describeNode", "Accessibility.getPartialAXTree", "DOM.getBoxModel"]);
    assert_eq!(sent[0]["params"], json!({ "x": 50, "y": 210, "includeUserAgentShadowDOM": false, "ignorePointerEventsNone": false }));
    assert_eq!(sent[1]["params"], json!({ "backendNodeId": 42, "depth": 0 }));
    assert_eq!(sent[2]["params"], json!({ "backendNodeId": 42, "fetchRelatives": false }));
    assert_eq!(sent[3]["params"], json!({ "backendNodeId": 42 }));
    assert!(sent.iter().all(|m| m["sessionId"] == "S1"));
    let element = RawElement { tag: "button".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 200.0, width: 120.0, height: 32.0 };
    assert_eq!(events, vec![EngineEvent::Picked { id: 7, element: Some(element.clone()) }]);
    assert_no_secret("sélection", &format!("{events:?}"));
    assert_eq!(c.pending_replies(), baseline, "aucune réponse attendue après la sélection");
    assert_eq!(c.pick_in_flight(), None);
    // Filtrée par l'onglet : description minimale retenue.
    let found = PickedElement::filter(&element, Viewport::clamped(800, 600, 200)).unwrap();
    assert_eq!(found.label(), "button “Save”");
}

#[test]
fn us24_selection_sans_cible_si_cadre_etranger_noeud_disparu_racine_ou_deplace() {
    let cases: Vec<(&str, Vec<Value>)> = vec![
        ("sous-cadre", vec![located(42, "F9")]),
        ("aucun nœud", vec![error(NO_NODE, "No node found at given location")]),
        ("identifiant nul", vec![located(0, "T1")]),
        ("nœud disparu", vec![located(42, "T1"), error(NO_NODE, "No node with given id found")]),
        ("texte", vec![located(42, "T1"), described("#text", 3)]),
        ("cadre", vec![located(42, "T1"), described("iframe", 1)]),
        ("objet", vec![located(42, "T1"), described("embed", 1)]),
        ("corps", vec![located(42, "T1"), described("body", 1)]),
        ("balise invalide", vec![located(42, "T1"), described("x<y", 1)]),
        ("boîte disparue", vec![located(42, "T1"), described("button", 1), ax(42, "button", "Save", json!([])), error(NO_NODE, "Could not compute box model.")]),
        ("déplacé", vec![located(42, "T1"), described("button", 1), ax(42, "button", "Save", json!([])), boxed(400.0, 400.0, 50.0, 20.0)]),
        ("vide", vec![located(42, "T1"), described("button", 1), ax(42, "button", "Save", json!([])), boxed(40.0, 200.0, 0.0, 32.0)]),
        ("quad illisible", vec![located(42, "T1"), described("button", 1), ax(42, "button", "Save", json!([])), json!({ "result": { "model": { "border": [1, 2, 3] } } })]),
    ];
    for (what, answers) in cases {
        let mut c = live_codec();
        let baseline = c.pending_replies();
        let (_, events) = drive_pick(&mut c, 9, (50.0, 210.0), &answers);
        assert_eq!(events, vec![EngineEvent::Picked { id: 9, element: None }], "{what}");
        assert_eq!(c.pending_replies(), baseline, "{what} : étapes nettoyées");
    }
    // Pseudo-élément : jamais décrit.
    let mut c = live_codec();
    let pseudo = json!({ "result": { "node": { "nodeType": 1, "localName": "", "nodeName": "::before", "pseudoType": "before" } } });
    let (_, events) = drive_pick(&mut c, 10, (50.0, 210.0), &[located(42, "T1"), pseudo]);
    assert_eq!(picked(&events, 10), Some(None));
}

#[test]
fn us24_selection_interrompue_par_navigation_taille_document_ou_nouvelle_selection() {
    // Validation d'un autre document pendant la sélection : terminée sans cible, réponse tardive ignorée.
    let mut c = live_codec();
    let baseline = c.pending_replies();
    let sent = c.command(&EngineCommand::Pick { id: 1, x: 50.0, y: 210.0 });
    let nav = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": format!("{PAGE}b") } }));
    assert_eq!(picked(&nav.events, 1), Some(None));
    let late = answer(&mut c, &sent[0], located(42, "T1"));
    assert!(late.events.is_empty() && late.replies.is_empty(), "réponse tardive ignorée");
    assert_eq!(c.pending_replies(), baseline);

    // Changement de taille, ancre, navigation demandée, plantage : même règle.
    type Interruption = Box<dyn Fn(&mut CdpCodec) -> Vec<EngineEvent>>;
    let interruptions: Vec<(&str, Interruption)> = vec![
        ("taille", Box::new(|c| {
            c.command(&EngineCommand::Resize(Viewport::clamped(640, 600, 200)));
            c.take_events()
        })),
        ("ancre", Box::new(|c| page_event(c, "Page.navigatedWithinDocument", json!({ "frameId": "T1", "url": format!("{PAGE}#x") })).events)),
        ("rechargement", Box::new(|c| {
            c.command(&EngineCommand::Reload);
            c.take_events()
        })),
        ("garde", Box::new(|c| page_event(c, "Fetch.requestPaused", json!({ "requestId": "R1", "frameId": "T1", "request": { "url": PAGE } })).events)),
        ("plantage", Box::new(|c| page_event(c, "Inspector.targetCrashed", json!({})).events)),
    ];
    for (what, interrupt) in interruptions {
        let mut c = live_codec();
        let baseline = c.pending_replies();
        let sent = c.command(&EngineCommand::Pick { id: 2, x: 50.0, y: 210.0 });
        let first = answer(&mut c, &sent[0], located(42, "T1")).replies;
        assert_eq!(methods(&first), vec!["DOM.describeNode"], "{what}");
        let events = interrupt(&mut c);
        assert_eq!(picked(&events, 2), Some(None), "{what}");
        assert!(answer(&mut c, &first[0], described("button", 1)).replies.is_empty(), "{what} : rien ne repart");
        // Seules les réponses de la commande d'interruption (taille, rechargement) restent attendues.
        assert!(c.pending_replies() <= baseline + 1, "{what} : étapes de sélection nettoyées");
        assert_eq!(c.pick_in_flight(), None, "{what}");
    }

    // Une nouvelle sélection remplace la précédente, qui se termine sans cible.
    let mut c = live_codec();
    let old = c.command(&EngineCommand::Pick { id: 3, x: 50.0, y: 210.0 });
    let new = c.command(&EngineCommand::Pick { id: 4, x: 60.0, y: 220.0 });
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 3, element: None }]);
    assert_eq!(methods(&new), vec!["DOM.getNodeForLocation"]);
    assert!(answer(&mut c, &old[0], located(42, "T1")).replies.is_empty(), "l'ancienne ne continue pas");
    assert_eq!(c.pick_in_flight(), Some(4));
}

#[test]
fn us24_selection_refusee_pendant_un_chargement_hors_page_ou_apres_delai() {
    // Navigation demandée, pas encore validée : aucune cible ne peut lui être attribuée.
    let mut c = live_codec();
    c.command(&EngineCommand::Navigate(format!("{PAGE}b")));
    c.take_events();
    assert!(c.command(&EngineCommand::Pick { id: 1, x: 50.0, y: 210.0 }).is_empty());
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 1, element: None }]);
    // Validée mais pas chargée.
    page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": format!("{PAGE}b") } }));
    assert!(c.command(&EngineCommand::Pick { id: 2, x: 50.0, y: 210.0 }).is_empty());
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 2, element: None }]);
    // Chargée : point hors de la page ou non fini.
    page_event(&mut c, "Page.loadEventFired", json!({}));
    for (id, x, y) in [(3, 800.0, 10.0), (4, -1.0, 10.0), (5, f32::NAN, 10.0)] {
        assert!(c.command(&EngineCommand::Pick { id, x, y }).is_empty());
        assert_eq!(c.take_events(), vec![EngineEvent::Picked { id, element: None }]);
    }
    // Abandon guidé par la garde : la navigation suspendue est refusée, la page courante reste.
    page_event(&mut c, "Fetch.requestPaused", json!({ "requestId": "R7", "frameId": "T1", "request": { "url": "http://ailleurs.invalid/" } }));
    assert!(c.command(&EngineCommand::Pick { id: 6, x: 10.0, y: 10.0 }).is_empty(), "décision en attente");
    c.take_events();
    c.command(&EngineCommand::Fail("R7".into()));
    assert_eq!(methods(&c.command(&EngineCommand::Pick { id: 7, x: 10.0, y: 10.0 })), vec!["DOM.getNodeForLocation"], "page courante de nouveau désignable");

    // Délai : terminée une seule fois, réponse tardive ignorée.
    let mut c = live_codec();
    let baseline = c.pending_replies();
    let sent = c.command(&EngineCommand::Pick { id: 8, x: 50.0, y: 210.0 });
    assert!(!c.expire_pick(99), "autre sélection : rien");
    assert!(c.expire_pick(8));
    assert!(!c.expire_pick(8));
    assert_eq!(c.take_events(), vec![EngineEvent::Picked { id: 8, element: None }]);
    assert_eq!(c.pending_replies(), baseline);
    let late = answer(&mut c, &sent[0], located(42, "T1"));
    assert!(late.events.is_empty() && late.replies.is_empty());
}

#[test]
fn us24_nom_accessible_omis_pour_un_champ_une_valeur_douteuse_ou_sans_arbre() {
    let name_of = |ax_answer: Value| {
        let mut c = live_codec();
        let (_, events) = drive_pick(&mut c, 1, (50.0, 210.0), &[located(42, "T1"), described("div", 1), ax_answer, boxed(40.0, 200.0, 120.0, 32.0)]);
        picked(&events, 1).flatten().map(|e| (e.role, e.name))
    };
    let some = |role: &str| Some((Some(role.to_string()), None));
    assert_eq!(name_of(ax(42, "textbox", "card-4111 1111", json!([]))), some("textbox"), "champ");
    assert_eq!(name_of(ax(42, "generic", "hunter2 typed", json!([{ "name": "editable", "value": { "type": "token", "value": "richtext" } }]))), some("generic"), "modifiable");
    assert_eq!(name_of(ax(42, "button", "alice@example.test", json!([]))), some("button"), "adresse électronique");
    assert_eq!(name_of(ax(42, "button", "Code 4111111111111111", json!([]))), some("button"), "longue suite de chiffres");
    assert_eq!(name_of(ax(42, "link", "Reset a1b2c3d4e5f6a7b8c9d0e1f2", json!([]))), some("link"), "jeton");
    assert_eq!(name_of(json!({ "result": { "nodes": [{ "backendDOMNodeId": 42, "ignored": true, "role": { "value": "button" }, "name": { "value": "Save" } }] } })), Some((None, None)), "ignoré");
    assert_eq!(name_of(json!({ "result": { "nodes": [{ "backendDOMNodeId": 7, "role": { "value": "button" }, "name": { "value": "Autre" } }] } })), Some((None, None)), "autre nœud");
    assert_eq!(name_of(error(NO_NODE, "AX indisponible")), Some((None, None)), "sans arbre : balise et rectangle seulement");
    assert_eq!(name_of(ax(42, "button", "Save 2026", json!([]))), Some((Some("button".into()), Some("Save 2026".into()))));

    // Arbre d'accessibilité non démontré : aucune requête d'arbre, élément sans rôle ni nom.
    let (mut c, _, _) = codec_with(|m| if m == "Accessibility.getPartialAXTree" { error(-32601, "inconnue") } else { json!({ "result": {} }) });
    loaded(&mut c, "L1", PAGE);
    let (sent, events) = drive_pick(&mut c, 2, (50.0, 210.0), &[located(42, "T1"), described("button", 1), boxed(40.0, 200.0, 120.0, 32.0)]);
    assert_eq!(methods(&sent), vec!["DOM.getNodeForLocation", "DOM.describeNode", "DOM.getBoxModel"]);
    let e = picked(&events, 2).flatten().expect("élément trouvé");
    assert_eq!((e.tag.as_str(), e.role, e.name), ("button", None, None));
}

// ---------- diagnostics ----------

#[test]
fn us24_console_et_exceptions_du_seul_cadre_principal_sans_apercu_d_objet() {
    let mut c = live_codec();
    // Un sous-cadre et un contexte isolé ne comptent pas.
    page_event(&mut c, "Runtime.executionContextCreated", json!({ "context": { "id": 2, "auxData": { "frameId": "F9", "isDefault": true } } }));
    page_event(&mut c, "Runtime.executionContextCreated", json!({ "context": { "id": 3, "auxData": { "frameId": "T1", "isDefault": false, "type": "isolated" } } }));
    let object = json!({ "type": "object", "className": "Object", "description": "Object", "preview": { "properties": [{ "name": "token", "value": "topsecret" }] } });
    let inc = page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64 + 0.7,
        "args": [{ "type": "string", "value": "Save failed\nsecond line hunter2" }, { "type": "number", "value": 500, "description": "500" }, object, { "type": "object", "subtype": "null", "value": null }, { "type": "function", "description": "function leak() {}" }] }));
    assert_eq!(inc.events, vec![EngineEvent::Console { level: DiagnosticLevel::Error, text: "Save failed 500 [object] null [function]".into(), at_ms: NOW_MS }]);
    let warn = page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "warning", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "object", "subtype": "error", "description": "Error: slow\n    at http://127.0.0.1:3000/app.js?k=leak:1:1" }] }));
    assert_eq!(warn.events, vec![EngineEvent::Console { level: DiagnosticLevel::Warning, text: "Error: slow".into(), at_ms: NOW_MS }]);
    for (what, params) in [
        ("journal", json!({ "type": "log", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })),
        ("sous-cadre", json!({ "type": "error", "executionContextId": 2, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })),
        ("isolé", json!({ "type": "error", "executionContextId": 3, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })),
        ("contexte inconnu", json!({ "type": "error", "executionContextId": 77, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })),
        ("instant douteux", json!({ "type": "error", "executionContextId": 1, "timestamp": -1, "args": [{ "type": "string", "value": "x" }] })),
        ("vide", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [] })),
    ] {
        assert!(page_event(&mut c, "Runtime.consoleAPICalled", params).events.is_empty(), "{what}");
    }
    // Autre session ou message du navigateur : jamais attribués à cet onglet.
    let error_call = json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] });
    assert!(c.incoming(&bytes(json!({ "method": "Runtime.consoleAPICalled", "sessionId": "AUTRE", "params": error_call.clone() }))).events.is_empty());
    assert!(c.incoming(&bytes(json!({ "method": "Runtime.consoleAPICalled", "params": error_call }))).events.is_empty());

    let thrown = page_event(&mut c, "Runtime.exceptionThrown", json!({ "timestamp": NOW_MS as f64, "exceptionDetails": { "exceptionId": 1, "text": "Uncaught", "executionContextId": 1, "url": "http://127.0.0.1:3000/app.js?v=leak", "lineNumber": 3,
        "exception": { "type": "object", "subtype": "error", "className": "TypeError", "description": "TypeError: x is not a function\n    at http://127.0.0.1:3000/app.js?v=leak:3:9" } } }));
    assert_eq!(thrown.events, vec![EngineEvent::Console { level: DiagnosticLevel::Error, text: "Uncaught TypeError: x is not a function".into(), at_ms: NOW_MS }]);
    let other = page_event(&mut c, "Runtime.exceptionThrown", json!({ "timestamp": NOW_MS as f64, "exceptionDetails": { "text": "Uncaught", "executionContextId": 2, "exception": { "type": "string", "value": "boom" } } }));
    assert!(other.events.is_empty(), "exception d'un sous-cadre");

    // Contexte détruit, puis tous effacés : plus rien n'est attribué.
    page_event(&mut c, "Runtime.executionContextDestroyed", json!({ "executionContextId": 1 }));
    assert!(page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })).events.is_empty());
    main_context(&mut c, 4);
    page_event(&mut c, "Runtime.executionContextsCleared", json!({}));
    assert!(page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 4, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "x" }] })).events.is_empty());
    // Texte borné avant l'onglet.
    main_context(&mut c, 5);
    let long = page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 5, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "y".repeat(10_000) }] }));
    assert!(matches!(&long.events[..], [EngineEvent::Console { text, .. }] if text.chars().count() <= 1024));
}

// Fabrique de test qui pose un à un les champs de l'événement CDP : ses appels se lisent en table, une structure les alourdirait.
#[allow(clippy::too_many_arguments)]
fn will_send(c: &mut CdpCodec, id: &str, loader: &str, frame: &str, kind: &str, method: &str, url: &str, t: f64) {
    page_event(c, "Network.requestWillBeSent", json!({ "requestId": id, "loaderId": loader, "frameId": frame, "type": kind, "wallTime": NOW_S + t, "timestamp": 100.0 + t,
        "request": { "method": method, "url": url, "headers": { "Cookie": "sid=topsecret", "Authorization": "Bearer abc" }, "hasPostData": true, "postData": "password=hunter2" } }));
}

fn responded(c: &mut CdpCodec, id: &str, status: u16, t: f64) -> cdp::Incoming {
    page_event(c, "Network.responseReceived", json!({ "requestId": id, "loaderId": "L1", "frameId": "T1", "type": "Fetch", "timestamp": 100.0 + t,
        "response": { "url": "ignored", "status": status, "statusText": "x", "headers": { "Set-Cookie": "sid=leak" }, "remoteIPAddress": "127.0.0.1" } }))
}

fn failed(c: &mut CdpCodec, id: &str, error: &str, canceled: bool, t: f64) -> cdp::Incoming {
    page_event(c, "Network.loadingFailed", json!({ "requestId": id, "timestamp": 100.0 + t, "type": "Fetch", "errorText": error, "canceled": canceled }))
}

#[test]
fn us24_requetes_en_echec_correlees_sans_en_tete_cookie_ni_corps() {
    let mut c = live_codec();
    will_send(&mut c, "N1", "L1", "T1", "Fetch", "GET", "http://127.0.0.1:3000/api/save?session=demo", 0.0);
    // Les événements « ExtraInfo » portent les en-têtes bruts : jamais lus.
    let extra = page_event(&mut c, "Network.requestWillBeSentExtraInfo", json!({ "requestId": "N1", "headers": { "Cookie": "sid=topsecret" }, "associatedCookies": [] }));
    let extra2 = page_event(&mut c, "Network.responseReceivedExtraInfo", json!({ "requestId": "N1", "statusCode": 500, "headers": { "set-cookie": "sid=leak" } }));
    assert!(extra.events.is_empty() && extra2.events.is_empty() && extra.replies.is_empty());
    let inc = responded(&mut c, "N1", 500, 0.25);
    assert_eq!(inc.events, vec![EngineEvent::RequestFailed { method: "GET".into(), url: "http://127.0.0.1:3000/api/save?session=demo".into(), status: Some(500), failure: None, at_ms: NOW_MS + 250 }]);
    assert!(inc.replies.is_empty(), "aucun corps ni en-tête demandé");
    assert_no_secret("requête", &format!("{:?}", inc.events));
    assert!(failed(&mut c, "N1", "net::ERR_FAILED", false, 0.3).events.is_empty(), "une seule issue par requête");

    // Échec de transport : motif court.
    will_send(&mut c, "N2", "L1", "T1", "XHR", "post", "http://127.0.0.1:3000/api/other", 1.0);
    let inc = failed(&mut c, "N2", "net::ERR_CONNECTION_REFUSED", false, 1.5);
    assert_eq!(inc.events, vec![EngineEvent::RequestFailed { method: "post".into(), url: "http://127.0.0.1:3000/api/other".into(), status: None, failure: Some("net::ERR_CONNECTION_REFUSED".into()), at_ms: NOW_MS + 1500 }]);
    // Réussite, annulation, abandon voulu, sous-cadre, requête inconnue : rien.
    will_send(&mut c, "N3", "L1", "T1", "Fetch", "GET", PAGE, 2.0);
    assert!(responded(&mut c, "N3", 200, 2.1).events.is_empty());
    page_event(&mut c, "Network.loadingFinished", json!({ "requestId": "N3", "timestamp": 102.2, "encodedDataLength": 10 }));
    assert!(failed(&mut c, "N3", "net::ERR_FAILED", false, 2.3).events.is_empty(), "terminée : plus suivie");
    will_send(&mut c, "N4", "L1", "T1", "Fetch", "GET", PAGE, 3.0);
    assert!(failed(&mut c, "N4", "net::ERR_FAILED", true, 3.1).events.is_empty(), "annulée");
    will_send(&mut c, "N5", "L1", "T1", "Fetch", "GET", PAGE, 3.0);
    assert!(failed(&mut c, "N5", "net::ERR_ABORTED", false, 3.1).events.is_empty(), "abandon voulu");
    will_send(&mut c, "N6", "L9", "F9", "Fetch", "GET", PAGE, 3.0);
    assert!(responded(&mut c, "N6", 500, 3.1).events.is_empty(), "sous-cadre");
    assert!(failed(&mut c, "N404", "net::ERR_FAILED", false, 3.1).events.is_empty(), "jamais attribuée au hasard");
    assert!(c.incoming(&bytes(json!({ "method": "Network.loadingFailed", "sessionId": "AUTRE", "params": { "requestId": "N2", "errorText": "net::ERR_FAILED" } }))).events.is_empty());
    // Redirection : la requête suivie prend la nouvelle adresse.
    will_send(&mut c, "N7", "L1", "T1", "Fetch", "GET", "http://127.0.0.1:3000/old", 4.0);
    will_send(&mut c, "N7", "L1", "T1", "Fetch", "GET", "http://127.0.0.1:3000/new", 4.1);
    assert!(matches!(&responded(&mut c, "N7", 404, 4.2).events[..], [EngineEvent::RequestFailed { url, status: Some(404), .. }] if url == "http://127.0.0.1:3000/new"));
    // Instant de départ seul si l'horloge du moteur est douteuse.
    will_send(&mut c, "N8", "L1", "T1", "Fetch", "GET", PAGE, 5.0);
    assert!(matches!(&failed(&mut c, "N8", "net::ERR_FAILED", false, -50.0).events[..], [EngineEvent::RequestFailed { at_ms, .. }] if *at_ms == NOW_MS + 5000));
    assert_eq!(c.tracked_requests(), 0, "aucune requête terminée ne reste suivie");
}

#[test]
fn us24_diagnostics_de_l_ancien_document_jamais_attribues_a_la_navigation_suivante() {
    let mut c = live_codec();
    will_send(&mut c, "OLD", "L1", "T1", "Fetch", "GET", "http://127.0.0.1:3000/api/slow", 0.0);
    c.command(&EngineCommand::Navigate(format!("{PAGE}b")));
    // L'ancien document parle encore : rien ne sort pendant la navigation.
    assert!(page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 1, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "old" }] })).events.is_empty());
    assert!(responded(&mut c, "OLD", 500, 0.5).events.is_empty());
    // Le document de la navigation elle-même est rattaché.
    page_event(&mut c, "Fetch.requestPaused", json!({ "requestId": "R1", "frameId": "T1", "request": { "url": format!("{PAGE}b") } }));
    c.command(&EngineCommand::Continue("R1".into()));
    will_send(&mut c, "DOC", "L2", "T1", "Document", "GET", &format!("{PAGE}b?token=x"), 1.0);
    will_send(&mut c, "OLD2", "L1", "T1", "Fetch", "GET", PAGE, 1.0);
    let doc = page_event(&mut c, "Network.responseReceived", json!({ "requestId": "DOC", "loaderId": "L2", "frameId": "T1", "type": "Document", "timestamp": 101.1, "response": { "status": 503 } }));
    assert!(matches!(&doc.events[..], [EngineEvent::RequestFailed { status: Some(503), .. }]), "{doc:?}");
    // Validation : les requêtes de l'ancien chargeur ne sont plus suivies.
    page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": format!("{PAGE}b") } }));
    assert!(failed(&mut c, "OLD2", "net::ERR_FAILED", false, 1.2).events.is_empty());
    assert_eq!(c.tracked_requests(), 0);
    page_event(&mut c, "Runtime.executionContextsCleared", json!({}));
    main_context(&mut c, 8);
    assert_eq!(page_event(&mut c, "Runtime.consoleAPICalled", json!({ "type": "error", "executionContextId": 8, "timestamp": NOW_MS as f64, "args": [{ "type": "string", "value": "new" }] })).events.len(), 1);
    will_send(&mut c, "NEW", "L2", "T1", "Fetch", "GET", PAGE, 2.0);
    assert_eq!(responded(&mut c, "NEW", 500, 2.1).events.len(), 1);

    // Une navigation refusée par la garde rend la parole au document courant.
    page_event(&mut c, "Fetch.requestPaused", json!({ "requestId": "R2", "frameId": "T1", "request": { "url": "http://ailleurs.invalid/" } }));
    will_send(&mut c, "MID", "L2", "T1", "Fetch", "GET", PAGE, 3.0);
    assert!(responded(&mut c, "MID", 500, 3.1).events.is_empty(), "décision en attente : rien n'est attribué");
    c.command(&EngineCommand::Fail("R2".into()));
    will_send(&mut c, "AFTER", "L2", "T1", "Fetch", "GET", PAGE, 4.0);
    assert_eq!(responded(&mut c, "AFTER", 500, 4.1).events.len(), 1);
    // Une navigation admise qui s'arrête sans nouveau document (réponse 204) aussi.
    c.command(&EngineCommand::Reload);
    page_event(&mut c, "Fetch.requestPaused", json!({ "requestId": "R3", "frameId": "T1", "request": { "url": PAGE } }));
    c.command(&EngineCommand::Continue("R3".into()));
    page_event(&mut c, "Page.frameStoppedLoading", json!({ "frameId": "T1" }));
    will_send(&mut c, "LAST", "L2", "T1", "Fetch", "GET", PAGE, 5.0);
    assert_eq!(responded(&mut c, "LAST", 500, 5.1).events.len(), 1);
}

#[test]
fn us24_requetes_suivies_bornees() {
    let mut c = live_codec();
    for i in 0..(MAX_TRACKED_REQUESTS + 40) {
        will_send(&mut c, &format!("N{i}"), "L1", "T1", "Fetch", "GET", &format!("{PAGE}{}", "a".repeat(5000)), 0.0);
    }
    assert_eq!(c.tracked_requests(), MAX_TRACKED_REQUESTS);
    // Une requête non suivie n'est jamais attribuée ; une suivie l'est, adresse bornée.
    assert!(responded(&mut c, &format!("N{}", MAX_TRACKED_REQUESTS + 10), 500, 0.1).events.is_empty());
    let first = responded(&mut c, "N0", 500, 0.1);
    assert!(matches!(&first.events[..], [EngineEvent::RequestFailed { url, .. }] if url.len() <= MAX_URL_LEN));
    assert_eq!(c.tracked_requests(), MAX_TRACKED_REQUESTS - 1);
}

// ---------- onglet et pilote ----------

fn tab_state() -> TabState {
    let link = VerifiedLink { url: PAGE.into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW_MS };
    let (origin, start) = PreviewOrigin::from_link(&link, "a", NOW_MS).unwrap();
    TabState::new("a".into(), TabId(1), origin, LinkMode::Verified, start, Viewport::clamped(800, 600, 200))
}

fn bring_live(tab: &mut TabState) {
    tab.event(EngineEvent::Ready);
    tab.event(EngineEvent::NavigationRequest { request: "r0".into(), url: PAGE.into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: PAGE.into() });
    tab.event(EngineEvent::Loaded);
}

fn console(text: &str) -> EngineEvent {
    EngineEvent::Console { level: DiagnosticLevel::Error, text: text.into(), at_ms: NOW_MS }
}

#[test]
fn us24_onglet_ouvre_les_capacites_apres_demonstration_et_les_referme_a_chaque_relance() {
    let mut tab = tab_state();
    tab.allow_proof(true, true);
    tab.require_proof_check();
    bring_live(&mut tab);
    let s = tab.snapshot();
    assert!(!s.element_selection && !s.diagnostics_available);
    assert_eq!(tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }), Err(InputRefusal::Unsupported));
    tab.event(console("avant"));
    assert!(tab.snapshot().diagnostics.is_empty(), "rien gardé avant démonstration");

    // Démonstration partielle : seule la sélection s'ouvre.
    tab.event(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: false });
    let s = tab.snapshot();
    assert!(s.element_selection && !s.diagnostics_available);
    tab.event(console("toujours fermé"));
    assert!(tab.snapshot().diagnostics.is_empty());
    let cmds = tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap();
    assert!(matches!(cmds[..], [EngineCommand::Pick { .. }]));
    tab.event(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true });
    tab.event(console("après"));
    assert_eq!(tab.snapshot().diagnostics.len(), 1);

    // Le processus disparaît : sélection terminée sans cible, capacités refermées.
    tab.engine_lost();
    let s = tab.snapshot();
    assert!(!s.picking && !s.element_selection && !s.diagnostics_available);
    assert!(matches!(s.pick.unwrap().outcome, PickOutcome::Drifted(_)));
    assert_eq!(tab.resume(), Ok(Resume::Relaunch));
    bring_live(&mut tab);
    assert_eq!(tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }), Err(InputRefusal::Unsupported), "le nouveau processus doit redémontrer");
    tab.event(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true });
    assert!(tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }).is_ok());

    // Un échec de démarrage referme aussi.
    tab.event(EngineEvent::StartFailed("x".into()));
    assert!(!tab.snapshot().element_selection);
}

#[test]
fn us24_un_moteur_ne_s_octroie_jamais_plus_que_son_annonce() {
    // Moteur sans annonce : la démonstration n'ouvre rien.
    let mut tab = tab_state();
    tab.allow_proof(false, false);
    tab.require_proof_check();
    bring_live(&mut tab);
    tab.event(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true });
    assert_eq!(tab.input(PreviewInput::Pick { x: 5.0, y: 5.0 }), Err(InputRefusal::Unsupported));
    tab.event(console("x"));
    assert!(tab.snapshot().diagnostics.is_empty());
    // Moteur sans démonstration au lancement (double) : l'événement est sans effet.
    let mut tab = tab_state();
    tab.allow_proof(true, false);
    bring_live(&mut tab);
    tab.event(EngineEvent::ProofCapabilities { element_selection: false, diagnostics: true });
    assert!(tab.snapshot().element_selection && !tab.snapshot().diagnostics_available);
    // Capacité perdue pendant une sélection : terminée sans cible, sans rien inventer.
    let mut tab = tab_state();
    tab.allow_proof(true, true);
    tab.require_proof_check();
    bring_live(&mut tab);
    tab.event(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true });
    let EngineCommand::Pick { id, .. } = tab.input(PreviewInput::Pick { x: 5.0, y: 5.0 }).unwrap()[0].clone() else { panic!() };
    tab.event(EngineEvent::ProofCapabilities { element_selection: false, diagnostics: true });
    let s = tab.snapshot();
    assert!(!s.picking);
    assert_eq!(s.pick.as_ref().map(|p| (p.id, p.outcome.clone())), Some((id, PickOutcome::Inaccessible)));
}

// Double de processus pour le pilote : rien n'est lancé.
struct Launch {
    events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<EngineEvent>>>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
}

struct Process {
    events: tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
}

#[async_trait::async_trait]
impl RenderProcess for Process {
    fn send(&mut self, command: EngineCommand) -> std::result::Result<(), String> {
        self.commands.lock().unwrap().push(command);
        Ok(())
    }
    async fn next_event(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }
    async fn shutdown(self: Box<Self>) {}
}

struct CheckedEngine {
    launches: Mutex<Vec<Arc<Launch>>>,
}

#[async_trait::async_trait]
impl RenderEngine for CheckedEngine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::full("double vérifié").with_proof(true, true).checked_at_launch()
    }
    async fn launch(&self, _spec: LaunchSpec) -> std::result::Result<Box<dyn RenderProcess>, String> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        self.launches.lock().unwrap().push(Arc::new(Launch { events: Mutex::new(Some(tx)), commands: commands.clone() }));
        Ok(Box::new(Process { events: rx, commands }))
    }
}

impl Launch {
    fn push(&self, event: EngineEvent) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send(event);
        }
    }
    fn picks(&self) -> usize {
        self.commands.lock().unwrap().iter().filter(|c| matches!(c, EngineCommand::Pick { .. })).count()
    }
}

async fn wait_for(tab: &PreviewTab, what: &str, pred: impl Fn(&TabSnapshot) -> bool) -> TabSnapshot {
    let mut rx = tab.subscribe();
    let r = tokio::time::timeout(crate::test_wait::PATIENCE, rx.wait_for(|s| pred(s))).await;
    #[allow(clippy::let_and_return)]
    let s = r.unwrap_or_else(|_| panic!("{what}")).expect("onglet vivant").clone();
    s
}

#[tokio::test]
async fn us24_pilote_n_ouvre_la_preuve_qu_apres_la_demonstration_du_processus_lance() {
    let base = tempfile::tempdir().unwrap();
    let engine = Arc::new(CheckedEngine { launches: Mutex::new(Vec::new()) });
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let link = VerifiedLink { url: PAGE.into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW_MS };
    let tab = host.open(OpenRequest { session: "a", link: &link, viewport: Viewport::clamped(800, 600, 100), now_ms: NOW_MS, servers: None }).await.unwrap();
    let launch = loop {
        if let Some(l) = engine.launches.lock().unwrap().first().cloned() {
            break l;
        }
        tokio::task::yield_now().await;
    };
    launch.push(EngineEvent::Ready);
    launch.push(EngineEvent::NavigationRequest { request: "r0".into(), url: PAGE.into(), main_frame: true, redirect: false });
    launch.push(EngineEvent::Committed { url: PAGE.into() });
    launch.push(EngineEvent::Loaded);
    let live = wait_for(&tab, "en direct", |s| s.status == PreviewStatus::Live).await;
    assert!(!live.element_selection && !live.diagnostics_available, "annoncé mais pas encore démontré");
    tab.send(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap();
    wait_for(&tab, "refus", |s| s.refusal == Some(InputRefusal::Unsupported)).await;
    assert_eq!(launch.picks(), 0, "aucune sélection demandée au moteur");

    launch.push(EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true });
    wait_for(&tab, "démontré", |s| s.element_selection && s.diagnostics_available).await;
    tab.send(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap();
    let s = wait_for(&tab, "sélection", |s| s.picking).await;
    assert_eq!(launch.picks(), 1);
    let _ = s;
    let id = launch.commands.lock().unwrap().iter().find_map(|c| if let EngineCommand::Pick { id, .. } = c { Some(*id) } else { None }).unwrap();
    launch.push(EngineEvent::Picked { id, element: Some(RawElement { tag: "button".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 200.0, width: 120.0, height: 32.0 }) });
    let s = wait_for(&tab, "cible", |s| s.pick.is_some()).await;
    assert!(matches!(s.pick.unwrap().outcome, PickOutcome::Found(ref e) if e.label() == "button “Save”"));
    launch.push(console("Save failed"));
    wait_for(&tab, "diagnostic", |s| s.diagnostics.len() == 1).await;

    // Le processus disparaît : figé, capacités refermées jusqu'à la prochaine démonstration.
    launch.events.lock().unwrap().take();
    let s = wait_for(&tab, "figé", |s| matches!(s.status, PreviewStatus::Frozen(_))).await;
    assert!(!s.element_selection && !s.diagnostics_available);
    tab.close().await;
}

// ---------- pompe ----------

async fn read_messages(read: &mut (impl tokio::io::AsyncRead + Unpin), framer: &mut Framer, buf: &mut [u8], count: usize) -> Vec<Value> {
    let mut out = Vec::new();
    while out.len() < count {
        let n = tokio::time::timeout(Duration::from_secs(2), read.read(buf)).await.expect("message attendu").unwrap();
        assert!(n > 0, "tube du moteur fermé avant le message attendu");
        out.extend(framer.push(&buf[..n]).unwrap().into_iter().map(|m| serde_json::from_slice::<Value>(&m).unwrap()));
    }
    out
}

async fn send(write: &mut (impl tokio::io::AsyncWrite + Unpin), v: Value) {
    let mut b = bytes(v);
    b.push(0);
    write.write_all(&b).await.unwrap();
}

#[tokio::test]
async fn us24_pompe_termine_une_selection_sans_reponse_apres_son_delai() {
    let (engine_side, inser_side) = tokio::io::duplex(1 << 20);
    let (reader, writer) = tokio::io::split(inser_side);
    let (mut er, mut ew) = tokio::io::split(engine_side);
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(32);
    let task = tokio::spawn(pump_with(reader, writer, CdpCodec::new(viewport()), cmd_rx, ev_tx, Duration::from_millis(80)));
    let mut framer = Framer::default();
    let mut buf = vec![0u8; 1 << 16];
    let start = read_messages(&mut er, &mut framer, &mut buf, 3).await;
    send(&mut ew, json!({ "id": start[0]["id"], "result": {} })).await;
    send(&mut ew, json!({ "id": start[2]["id"], "result": { "targetId": "T1" } })).await;
    let attach = read_messages(&mut er, &mut framer, &mut buf, 1).await;
    send(&mut ew, json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } })).await;
    let setup = read_messages(&mut er, &mut framer, &mut buf, 5).await;
    for m in &setup {
        send(&mut ew, json!({ "id": m["id"], "result": {} })).await;
    }
    let probes = read_messages(&mut er, &mut framer, &mut buf, PROOF_PROBES.len()).await;
    assert_eq!(methods(&probes), PROOF_PROBES.to_vec());
    for m in &probes {
        send(&mut ew, json!({ "id": m["id"], "result": {} })).await;
    }
    send(&mut ew, json!({ "method": "Page.frameNavigated", "sessionId": "S1", "params": { "frame": { "id": "T1", "loaderId": "L1", "url": PAGE } } })).await;
    send(&mut ew, json!({ "method": "Page.loadEventFired", "sessionId": "S1", "params": {} })).await;
    let mut seen = Vec::new();
    while !seen.contains(&EngineEvent::Loaded) {
        seen.push(tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap());
    }
    assert_eq!(seen[0], EngineEvent::Ready);
    assert!(seen.contains(&EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true }));
    // L'historique demandé au chargement reste sans réponse : sans effet sur la sélection.
    let _history = read_messages(&mut er, &mut framer, &mut buf, 1).await;

    // Sélection refusée sans attendre (hors de la page) : réponse immédiate.
    cmd_tx.send(EngineCommand::Pick { id: 1, x: 900.0, y: 10.0 }).await.unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap(), Some(EngineEvent::Picked { id: 1, element: None }));
    // Sélection sans réponse du moteur : terminée sans cible après le délai.
    cmd_tx.send(EngineCommand::Pick { id: 2, x: 50.0, y: 210.0 }).await.unwrap();
    let locate = read_messages(&mut er, &mut framer, &mut buf, 1).await;
    assert_eq!(locate[0]["method"], "DOM.getNodeForLocation");
    let expired = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap();
    assert_eq!(expired, Some(EngineEvent::Picked { id: 2, element: None }));
    // Réponse tardive : ni étape suivante, ni second résultat.
    send(&mut ew, json!({ "id": locate[0]["id"], "result": { "backendNodeId": 42, "frameId": "T1" } })).await;
    assert!(tokio::time::timeout(Duration::from_millis(200), ev_rx.recv()).await.is_err(), "aucun second résultat");
    drop(cmd_tx);
    assert_eq!(tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap(), Ok(()));
    let tail = read_messages(&mut er, &mut framer, &mut buf, 1).await;
    assert_eq!(methods(&tail), vec!["Browser.close"], "aucune étape après expiration");
}

// ---------- US79 : relevé des champs image par image ----------

fn screencast(c: &mut CdpCodec, ack: u32) -> cdp::Incoming {
    let data = data_encoding::BASE64.encode(&[0x89, b'P', b'N', b'G', ack as u8]);
    page_event(c, "Page.screencastFrame", json!({ "data": data, "sessionId": ack, "metadata": {} }))
}

fn png_of(ack: u32) -> Vec<u8> {
    vec![0x89, b'P', b'N', b'G', ack as u8]
}

/// La réponse du relevé : des nombres, plus des clés inattendues (dont une valeur privée) que le
/// codec ne doit jamais transmettre.
fn surveyed(fields: Value, opaque: u32) -> Value {
    json!({ "result": { "result": { "type": "object", "value": { "f": fields, "o": opaque, "e": false, "m": false, "value": "hunter2", "name": "card-4111" } } } })
}

#[test]
fn us79_image_retenue_jusqu_a_son_releve_dans_un_monde_isole() {
    let mut c = live_codec();
    // 1. L'image arrive : rien ne part avant le relevé ; un monde isolé est créé pour la page.
    let first = screencast(&mut c, 7);
    assert!(first.events.is_empty(), "image retenue : {:?}", first.events);
    assert_eq!(methods(&first.replies), vec!["Page.createIsolatedWorld"]);
    assert_eq!(first.replies[0]["params"], json!({ "frameId": "T1", "worldName": cdp::FIELDS_WORLD, "grantUniveralAccess": false }));
    assert_eq!(first.replies[0]["sessionId"], "S1");
    let evaluate = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 31 } }));
    assert!(evaluate.events.is_empty());
    assert_eq!(methods(&evaluate.replies), vec!["Runtime.evaluate"]);
    assert_eq!(evaluate.replies[0]["params"], json!({ "expression": cdp::FIELDS_EXPRESSION, "contextId": 31, "returnByValue": true, "silent": true }));
    // 2. Le relevé, puis l'image, avec le même `ack` ; aucune autre clé ne sort. U79-B01 : aucun
    // relevé ne précède cette première image, elle est `moving` et une capture vérifiée la suit.
    let done = answer(&mut c, &evaluate.replies[0], surveyed(json!([[1, 10.5, 20, 120, 24], [2, 300, 40, 80, 18]]), 0));
    let fields = RawFieldSurvey { fields: vec![RawField { id: 1, x: 10.5, y: 20.0, width: 120.0, height: 24.0 }, RawField { id: 2, x: 300.0, y: 40.0, width: 80.0, height: 18.0 }], moving: true, ..RawFieldSurvey::default() };
    assert_eq!(done.events, vec![EngineEvent::Fields { ack: 7, survey: fields }, EngineEvent::Frame { png: png_of(7), ack: 7 }]);
    assert_no_secret("relevé", &format!("{:?}", done.events));
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture vérifiée de la page arrêtée");
    // 3. Image suivante : le monde est réutilisé.
    let second = screencast(&mut c, 8);
    assert_eq!(methods(&second.replies), vec!["Runtime.evaluate"]);
    assert_eq!(second.replies[0]["params"]["contextId"], 31);
    let done = answer(&mut c, &second.replies[0], surveyed(json!([]), 1));
    assert_eq!(done.events, vec![EngineEvent::Fields { ack: 8, survey: RawFieldSurvey { opaque_frames: 1, moving: true, ..RawFieldSurvey::default() } }, EngineEvent::Frame { png: png_of(8), ack: 8 }]);
    // 4. Le script du relevé ne lit que la géométrie : ni valeur, ni attribut, ni texte.
    for absent in [".value", "getAttribute('value", "textContent", "innerText", "innerHTML", "outerHTML", "fetch(", "postMessage"] {
        assert!(!cdp::FIELDS_EXPRESSION.contains(absent), "{absent}");
    }
}

#[test]
fn us79_images_suivantes_relevees_apres_le_releve_en_cours() {
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    // Deux images arrivent pendant le relevé : retenues, sans message ; une troisième fait partir la
    // plus ancienne sans relevé.
    assert!(screencast(&mut c, 2).events.is_empty());
    assert!(screencast(&mut c, 3).events.is_empty());
    let overflow = screencast(&mut c, 4);
    assert_eq!(overflow.events, vec![EngineEvent::Frame { png: png_of(2), ack: 2 }]);
    // Fin du relevé de l'image 1 : elle part, puis le relevé de l'image 3 commence.
    let done = answer(&mut c, &eval.replies[0], surveyed(json!([[1, 0, 0, 10, 10]]), 0));
    assert!(matches!(&done.events[..], [EngineEvent::Fields { ack: 1, .. }, EngineEvent::Frame { ack: 1, .. }]), "{:?}", done.events);
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"]);
    let done = answer(&mut c, &done.replies[0], surveyed(json!([]), 0));
    assert!(matches!(&done.events[..], [EngineEvent::Fields { ack: 3, .. }, EngineEvent::Frame { ack: 3, .. }]), "{:?}", done.events);
    let done = answer(&mut c, &done.replies[0], surveyed(json!([]), 0));
    assert!(matches!(&done.events[..], [EngineEvent::Fields { ack: 4, .. }, EngineEvent::Frame { ack: 4, .. }]), "{:?}", done.events);
    assert_eq!(c.survey_in_flight(), None);
}

#[test]
fn us79_image_sans_releve_si_navigation_echec_delai_ou_reponse_illisible() {
    // Navigation pendant le relevé : le relevé tardif est écarté, le monde du nouveau document est
    // recréé. U23-A03 : l'image, de l'ancien document, est accusée et jamais transmise.
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    let navigated = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert_eq!(navigated.replies.iter().filter(|m| m["method"] == "Page.screencastFrameAck").map(|m| m["params"]["sessionId"].clone()).collect::<Vec<_>>(), vec![json!(1)]);
    let late = answer(&mut c, &eval.replies[0], surveyed(json!([[1, 0, 0, 10, 10]]), 0));
    assert_eq!(late.events, vec![], "image et relevé d'un autre document");
    // Document pas encore chargé : l'image part aussitôt, sans relevé.
    assert_eq!(screencast(&mut c, 2).events, vec![EngineEvent::Frame { png: png_of(2), ack: 2 }]);
    page_event(&mut c, "Page.loadEventFired", json!({}));
    assert_eq!(methods(&screencast(&mut c, 3).replies), vec!["Page.createIsolatedWorld"], "nouveau monde pour le nouveau document");

    // Taille changée pendant le relevé : U23-A02, l'image est de l'ancienne vue ; ni relevée ni
    // transmise, elle est accusée au moteur.
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    c.command(&EngineCommand::Resize(Viewport::clamped(700, 600, 200)));
    assert_eq!(c.take_events(), vec![], "U23-A03 : annoncée avec une image qui la prouve");
    let late = answer(&mut c, &eval.replies[0], surveyed(json!([]), 0));
    assert_eq!(late.events, vec![]);
    assert_eq!(late.replies.iter().filter(|m| m["method"] == "Page.screencastFrameAck").map(|m| m["params"]["sessionId"].clone()).collect::<Vec<_>>(), vec![json!(1)]);

    // Monde refusé, évaluation en erreur, exception ou réponse illisible : image seule.
    let failures = [
        json!({ "result": { "result": { "type": "object", "value": { "f": [[1, 0, 0]], "o": 0, "e": false, "m": false } } } }),
        json!({ "result": { "result": { "type": "object", "value": { "f": [["x", 0, 0, 1, 1]], "o": 0, "e": false, "m": false } } } }),
        json!({ "result": { "result": { "type": "object", "value": { "f": [], "e": false, "m": false } } } }),
        json!({ "result": { "result": { "type": "undefined" }, "exceptionDetails": { "text": "Uncaught" } } }),
        error(NO_NODE, "Cannot find context with specified id"),
    ];
    for failure in failures {
        let mut c = live_codec();
        let first = screencast(&mut c, 1);
        let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
        assert_eq!(answer(&mut c, &eval.replies[0], failure.clone()).events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }], "{failure}");
        // Le monde est recréé à l'image suivante.
        assert_eq!(methods(&screencast(&mut c, 2).replies), vec!["Page.createIsolatedWorld"], "{failure}");
    }
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    assert_eq!(answer(&mut c, &first.replies[0], error(NO_NODE, "refusé")).events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }]);

    // Délai dépassé : l'image part seule, la réponse tardive est ignorée.
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let seq = c.survey_in_flight().unwrap();
    assert!(c.expire_survey(seq + 1).is_empty(), "autre relevé");
    assert!(c.expire_survey(seq).is_empty());
    assert_eq!(c.take_events(), vec![EngineEvent::Frame { png: png_of(1), ack: 1 }]);
    let late = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    assert!(late.events.is_empty() && late.replies.is_empty(), "réponse tardive ignorée");
}

#[test]
fn us79_sans_monde_isole_les_images_partent_sans_releve() {
    let (mut c, events, _) = codec_with(|m| if m == "Page.createIsolatedWorld" { error(-32601, "'Page.createIsolatedWorld' wasn't found") } else { json!({ "result": {} }) });
    assert!(events.contains(&EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true }), "les autres capacités restent");
    loaded(&mut c, "L1", PAGE);
    let frame = screencast(&mut c, 1);
    assert_eq!(frame.events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }]);
    assert!(frame.replies.is_empty());
    // Avant la fin des sondes non plus.
    let mut c = CdpCodec::new(viewport());
    let start = c.start();
    c.incoming(&bytes(json!({ "id": start[0]["id"], "result": {} })));
    let create = start[2]["id"].clone();
    let attach = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } }))).replies;
    let setup = c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies;
    for m in &setup {
        c.incoming(&bytes(json!({ "id": m["id"], "result": {} })));
    }
    loaded(&mut c, "L1", PAGE);
    assert_eq!(screencast(&mut c, 1).events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }]);
}

#[test]
fn us79_defilement_de_l_image_et_du_releve_transmis() {
    let mut c = live_codec();
    let data = data_encoding::BASE64.encode(&png_of(1));
    let first = page_event(&mut c, "Page.screencastFrame", json!({ "data": data, "sessionId": 1, "metadata": { "scrollOffsetX": 0, "scrollOffsetY": 10.5, "pageScaleFactor": 1 } }));
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    let reply = json!({ "result": { "result": { "type": "object", "value": { "f": [[1, 0, 100, 10, 10]], "o": 0, "e": false, "m": false, "sx": 0, "sy": 60.5 } } } });
    let done = answer(&mut c, &eval.replies[0], reply);
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert_eq!(survey.scrolled, Some((0.0, 50.0)));
    assert!(survey.moving, "U79-B01 : image rendue avant son relevé");
    // Sans métadonnées de défilement : rien n'est déduit.
    let second = screencast(&mut c, 2);
    let reply = json!({ "result": { "result": { "type": "object", "value": { "f": [], "o": 0, "e": false, "m": false, "sx": 0, "sy": 60.5 } } } });
    let done = answer(&mut c, &second.replies[0], reply);
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert_eq!(survey.scrolled, None);
}

/// U79-A02 (revue RU79-R01, limite « septième sonde ») : un monde isolé sans réponse ne retarde ni
/// la sélection ni les diagnostics US24 ; tant qu'il n'est pas démontré, aucune image n'est
/// relevée (elles partent sans relevé, donc bloquées par la vue). Sa réponse tardive l'ouvre.
#[test]
fn us79_monde_isole_sans_reponse_ne_bloque_pas_les_capacites_us24() {
    let mut c = CdpCodec::new(viewport());
    let start = c.start();
    c.incoming(&bytes(json!({ "id": start[0]["id"], "result": {} })));
    let create = start[2]["id"].clone();
    let attach = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } }))).replies;
    let setup = c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies;
    let mut probes = Vec::new();
    for m in &setup {
        probes.extend(c.incoming(&bytes(json!({ "id": m["id"], "result": {} }))).replies);
    }
    assert_eq!(methods(&probes), PROOF_PROBES.to_vec());
    let mut announced = Vec::new();
    for m in probes.iter().filter(|m| m["method"] != "Page.createIsolatedWorld") {
        announced.extend(answer(&mut c, m, json!({ "result": {} })).events);
    }
    assert_eq!(announced, vec![EngineEvent::ProofCapabilities { element_selection: true, diagnostics: true }]);
    loaded(&mut c, "L1", PAGE);
    assert_eq!(screencast(&mut c, 1).events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }], "pas de relevé sans monde démontré");
    let world = probes.iter().find(|m| m["method"] == "Page.createIsolatedWorld").unwrap();
    assert!(answer(&mut c, world, json!({ "result": { "executionContextId": 3 } })).events.is_empty(), "aucune seconde annonce");
    assert_eq!(methods(&screencast(&mut c, 2).replies), vec!["Page.createIsolatedWorld"], "monde démontré : relevé");
}

/// U79-A02 : la partie visible des cadres opaques (`r`) est transmise ; sans elle, les cadres ne
/// sont pas situés ; illisible, toute l'image part sans relevé. Le script parcourt aussi les
/// documents accessibles d'un `<object>` ou d'un `<embed>` (`getSVGDocument`), plus seulement
/// ceux des `iframe` et `frame`.
#[test]
fn us79_cadres_opaques_situes_transmis_et_objets_parcourus() {
    use super::proof::RawFrame;
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    let reply = json!({ "result": { "result": { "type": "object", "value": { "f": [], "o": 1, "r": [[40, 60.5, 300, 120]], "e": false, "m": false } } } });
    let done = answer(&mut c, &eval.replies[0], reply);
    let survey = RawFieldSurvey { opaque_frames: 1, opaque: vec![RawFrame { x: 40.0, y: 60.5, width: 300.0, height: 120.0 }], moving: true, ..RawFieldSurvey::default() };
    assert_eq!(done.events, vec![EngineEvent::Fields { ack: 1, survey }, EngineEvent::Frame { png: png_of(1), ack: 1 }]);
    for illegible in [json!([[40, 60, 300]]), json!([["x", 0, 1, 1]]), json!(3)] {
        let mut c = live_codec();
        let first = screencast(&mut c, 1);
        let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
        let reply = json!({ "result": { "result": { "type": "object", "value": { "f": [], "o": 1, "r": illegible, "e": false, "m": false } } } });
        assert_eq!(answer(&mut c, &eval.replies[0], reply).events, vec![EngineEvent::Frame { png: png_of(1), ack: 1 }], "{illegible}");
    }
    assert!(cdp::FIELDS_EXPRESSION.contains("getSVGDocument"));
    assert!(!cdp::FIELDS_EXPRESSION.contains("(t === 'iframe' || t === 'frame')"), "objets et embeds parcourus comme les cadres");
}

// ---------- U79-B01 : capture vérifiée, deux relevés autour d'une image neuve ----------

/// Le relevé de la page `document`, défilée de `sy`, avec ses champs : la forme complète que rend
/// [`cdp::FIELDS_EXPRESSION`] (document, dimensions, défilement).
fn page_survey(fields: Value, document: f64, sy: f64) -> Value {
    json!({ "result": { "result": { "type": "object", "value": {
        "f": fields, "o": 0, "r": [], "e": false, "m": false, "u": false, "d": document, "w": 800, "h": 600, "sx": 0, "sy": sy,
        "value": "hunter2" } } } })
}

fn shot(n: u8) -> Value {
    json!({ "result": { "data": data_encoding::BASE64.encode(&[0x89, b'P', b'N', b'G', n]) } })
}

fn captured(events: &[EngineEvent], id: u64) -> Option<Result<proof::CapturedStill, proof::CaptureRefusal>> {
    events.iter().find_map(|e| match e {
        EngineEvent::Captured { id: i, outcome } if *i == id => Some(outcome.clone()),
        _ => None,
    })
}

/// Mène une capture : chaque réponse répond au dernier message envoyé. Rend tous les messages
/// envoyés et tous les événements.
fn drive_capture(c: &mut CdpCodec, id: u64, answers: &[Value]) -> (Vec<Value>, Vec<EngineEvent>) {
    let mut sent = c.command(&EngineCommand::Capture { id });
    let mut events = c.take_events();
    let mut all = sent.clone();
    for a in answers {
        let Some(last) = sent.last().cloned() else { break };
        let inc = answer(c, &last, a.clone());
        events.extend(inc.events);
        sent = inc.replies;
        all.extend(sent.clone());
    }
    (all, events)
}

fn world() -> Value {
    json!({ "result": { "executionContextId": 41 } })
}

/// Deux relevés concordants autour d'une image neuve : l'image part avec ce relevé. Une seule
/// commande par relevé, même avec 200 champs ; ni valeur ni clé inattendue ne sort.
#[test]
fn u79b_capture_verifiee_encadree_par_deux_releves_une_commande_chacun() {
    let mut c = live_codec();
    let many: Vec<Value> = (1..=200).map(|i| json!([i, 10, i * 3, 100, 2])).collect();
    let survey = page_survey(Value::Array(many), 1.5e12, 0.0);
    let (sent, events) = drive_capture(&mut c, 9, &[world(), survey.clone(), shot(9), survey]);
    assert_eq!(methods(&sent), vec!["Page.createIsolatedWorld", "Runtime.evaluate", "Page.captureScreenshot", "Runtime.evaluate"]);
    assert_eq!(sent[1]["params"]["expression"], cdp::FIELDS_EXPRESSION);
    assert_eq!(sent[1]["params"]["contextId"], 41);
    assert_eq!(sent[2]["params"], json!({ "format": "png", "fromSurface": true, "captureBeyondViewport": false }));
    let Some(Ok(still)) = captured(&events, 9) else { panic!("{events:?}") };
    assert_eq!(still.png, png_of(9));
    assert_eq!(still.survey.fields.len(), 200);
    assert!(!still.survey.moving && !still.survey.truncated);
    assert_eq!(still.survey.page, Some(proof::SurveyPage { document: 1.5e12, width: 800.0, height: 600.0, scroll_x: 0.0, scroll_y: 0.0 }));
    assert_no_secret("capture", &format!("{:?}", still.survey));
    assert_eq!(c.capture_in_flight(), None);
    // Capture suivante : le monde est réutilisé, trois commandes en tout.
    let survey = page_survey(json!([]), 1.5e12, 0.0);
    let (sent, events) = drive_capture(&mut c, 10, &[survey.clone(), shot(10), survey]);
    assert_eq!(methods(&sent), vec!["Runtime.evaluate", "Page.captureScreenshot", "Runtime.evaluate"]);
    assert!(matches!(captured(&events, 10), Some(Ok(_))));
}

/// La page bouge une fois puis se fige : la première tentative diffère, la seconde concorde et
/// rend la seconde image avec son relevé.
#[test]
fn u79b_page_qui_bouge_une_fois_puis_se_fige() {
    let mut c = live_codec();
    let before = page_survey(json!([[1, 10, 100, 120, 24]]), 1.5e12, 0.0);
    let moved = page_survey(json!([[1, 10, 160, 120, 24]]), 1.5e12, 0.0);
    let (sent, events) = drive_capture(&mut c, 3, &[world(), before, shot(1), moved.clone(), moved.clone(), shot(2), moved]);
    assert_eq!(
        methods(&sent),
        vec!["Page.createIsolatedWorld", "Runtime.evaluate", "Page.captureScreenshot", "Runtime.evaluate", "Runtime.evaluate", "Page.captureScreenshot", "Runtime.evaluate"]
    );
    let Some(Ok(still)) = captured(&events, 3) else { panic!("{events:?}") };
    assert_eq!(still.png, png_of(2), "l'image de la seconde tentative");
    assert_eq!(still.survey.fields, vec![RawField { id: 1, x: 10.0, y: 160.0, width: 120.0, height: 24.0 }]);
    // Défilement seul entre les deux relevés : c'est aussi un mouvement.
    let mut c = live_codec();
    let (_, events) = drive_capture(&mut c, 4, &[world(), page_survey(json!([]), 1.5e12, 0.0), shot(1), page_survey(json!([]), 1.5e12, 40.0)]);
    assert!(captured(&events, 4).is_none(), "seconde tentative en cours");
    assert!(c.capture_in_flight().is_some());
}

/// La page bouge toujours : deux tentatives, puis le refus motivé ; aucune troisième.
#[test]
fn u79b_page_qui_bouge_toujours_refusee() {
    let mut c = live_codec();
    let a = page_survey(json!([[1, 10, 100, 120, 24]]), 1.5e12, 0.0);
    let b = page_survey(json!([[1, 10, 101, 120, 24]]), 1.5e12, 0.0);
    let (sent, events) = drive_capture(&mut c, 5, &[world(), a.clone(), shot(1), b.clone(), a, shot(2), b]);
    assert_eq!(methods(&sent).iter().filter(|m| **m == "Page.captureScreenshot").count(), 2, "deux tentatives");
    assert_eq!(captured(&events, 5), Some(Err(proof::CaptureRefusal::Moving)));
    assert_eq!(c.capture_in_flight(), None);
    assert_eq!(proof::CaptureRefusal::Moving.gap().text(), "The page changed while the image was being taken.");
}

/// Le document remplacé entre les relevés : par une navigation (l'époque change, la page n'est
/// plus chargée : refus sans nouvelle tentative possible), ou sans navigation vue (son origine
/// temporelle diffère : mouvement).
#[test]
fn u79b_document_remplace_entre_les_releves() {
    let mut c = live_codec();
    let mut sent = c.command(&EngineCommand::Capture { id: 6 });
    sent = answer(&mut c, &sent[0], world()).replies;
    sent = answer(&mut c, &sent[0], page_survey(json!([[1, 10, 100, 120, 24]]), 1.5e12, 0.0)).replies;
    assert_eq!(methods(&sent), vec!["Page.captureScreenshot"]);
    page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    let late = answer(&mut c, &sent[0], shot(1));
    assert!(late.replies.is_empty(), "rien relevé sur un document qui charge : {:?}", late.replies);
    assert_eq!(captured(&late.events, 6), Some(Err(proof::CaptureRefusal::NotReady)));

    // Navigation déjà chargée pendant la tentative : la seconde se fait sur le nouveau document.
    let mut c = live_codec();
    let mut sent = c.command(&EngineCommand::Capture { id: 7 });
    sent = answer(&mut c, &sent[0], world()).replies;
    sent = answer(&mut c, &sent[0], page_survey(json!([]), 1.5e12, 0.0)).replies;
    loaded(&mut c, "L2", PAGE);
    let retry = answer(&mut c, &sent[0], shot(1));
    assert_eq!(methods(&retry.replies), vec!["Page.createIsolatedWorld"], "nouveau monde pour le nouveau document");
    let survey = page_survey(json!([]), 1.6e12, 0.0);
    let (_, events) = {
        let mut sent = retry.replies;
        let mut events = Vec::new();
        for a in [world(), survey.clone(), shot(2), survey] {
            let inc = answer(&mut c, &sent[0], a);
            events.extend(inc.events);
            sent = inc.replies;
        }
        (sent, events)
    };
    let Some(Ok(still)) = captured(&events, 7) else { panic!("{events:?}") };
    assert_eq!(still.png, png_of(2));

    // Document remplacé sans navigation vue : origines temporelles différentes, à chaque fois.
    let mut c = live_codec();
    let (_, events) = drive_capture(&mut c, 8, &[world(), page_survey(json!([]), 1.5e12, 0.0), shot(1), page_survey(json!([]), 1.7e12, 0.0), page_survey(json!([]), 1.7e12, 0.0), shot(2), page_survey(json!([]), 1.8e12, 0.0)]);
    assert_eq!(captured(&events, 8), Some(Err(proof::CaptureRefusal::Moving)));
}

/// Échecs : moteur sans monde isolé, page en chargement, image ou relevé illisibles, délai.
#[test]
fn u79b_capture_refusee_sans_moteur_pret_ou_sur_echec() {
    let (mut c, _, _) = codec_with(|m| if m == "Page.createIsolatedWorld" { error(-32601, "absent") } else { json!({ "result": {} }) });
    loaded(&mut c, "L1", PAGE);
    let (sent, events) = drive_capture(&mut c, 1, &[]);
    assert!(sent.is_empty());
    assert_eq!(captured(&events, 1), Some(Err(proof::CaptureRefusal::Unsupported)));

    let mut c = accept_all();
    page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L1", "url": PAGE } }));
    let (sent, events) = drive_capture(&mut c, 2, &[]);
    assert!(sent.is_empty());
    assert_eq!(captured(&events, 2), Some(Err(proof::CaptureRefusal::NotReady)), "page en chargement");

    // Image refusée deux fois : échec.
    let mut c = live_codec();
    let survey = page_survey(json!([]), 1.5e12, 0.0);
    let (_, events) = drive_capture(&mut c, 3, &[world(), survey.clone(), error(NO_NODE, "refusé"), survey, error(NO_NODE, "refusé")]);
    assert_eq!(captured(&events, 3), Some(Err(proof::CaptureRefusal::Failed)));
    // Relevé illisible deux fois : échec, le monde est recréé entre les deux.
    let mut c = live_codec();
    let bad = json!({ "result": { "result": { "type": "object", "value": { "f": [[1, 0]], "o": 0, "e": false, "m": false } } } });
    let (sent, events) = drive_capture(&mut c, 4, &[world(), bad.clone(), world(), bad]);
    assert_eq!(methods(&sent).iter().filter(|m| **m == "Page.createIsolatedWorld").count(), 2);
    assert_eq!(captured(&events, 4), Some(Err(proof::CaptureRefusal::Failed)));

    // Délai : la capture se termine en échec, la réponse tardive est ignorée.
    let mut c = live_codec();
    let sent = c.command(&EngineCommand::Capture { id: 5 });
    let seq = c.capture_in_flight().unwrap();
    assert!(c.expire_capture(seq + 1).is_empty(), "autre capture");
    assert!(c.expire_capture(seq).is_empty());
    assert_eq!(captured(&c.take_events(), 5), Some(Err(proof::CaptureRefusal::Failed)));
    let late = answer(&mut c, &sent[0], world());
    assert!(late.events.is_empty() && late.replies.is_empty());
    assert_eq!(cdp::CAPTURE_TIMEOUT, Duration::from_secs(5));
}

/// Une image du flux que deux relevés concordants n'encadrent pas est `moving` ; dès que le
/// pilote est libre, une capture vérifiée la suit dans le flux (accusé jamais transmis). Une image
/// suivante identique n'est plus `moving`. Une demande de capture arrivée pendant celle-ci attend.
#[test]
fn u79b_image_en_mouvement_suivie_d_une_capture_verifiee() {
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], world());
    let s0 = page_survey(json!([[1, 10, 100, 120, 24]]), 1.5e12, 0.0);
    let done = answer(&mut c, &eval.replies[0], s0.clone());
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert!(survey.moving, "aucun relevé ne précède la première image");
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture de relance");
    // Une demande de l'utilisateur pendant la relance : elle attend.
    assert!(c.command(&EngineCommand::Capture { id: 77 }).is_empty());
    let mut sent = done.replies;
    let mut events = Vec::new();
    for a in [s0.clone(), shot(5), s0.clone()] {
        let inc = answer(&mut c, &sent[0], a);
        events.extend(inc.events);
        sent = inc.replies;
    }
    assert!(matches!(&events[..], [EngineEvent::Fields { ack: cdp::STILL_ACK, survey }, EngineEvent::Frame { ack: cdp::STILL_ACK, .. }] if !survey.moving), "{events:?}");
    assert!(c.command(&EngineCommand::AckFrame(cdp::STILL_ACK)).is_empty(), "aucun accusé pour une capture");
    assert_eq!(methods(&sent), vec!["Runtime.evaluate"], "la demande en attente démarre");
    for a in [s0.clone(), shot(6)] {
        sent = answer(&mut c, &sent[0], a).replies;
    }
    assert!(matches!(captured(&answer(&mut c, &sent[0], s0.clone()).events, 77), Some(Ok(_))));
    // Image suivante, même page : encadrée par le relevé précédent, sans relance.
    let next = screencast(&mut c, 2);
    let done = answer(&mut c, &next.replies[0], s0);
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert!(!survey.moving);
    assert!(done.replies.is_empty());
}

/// Deux relevés concordants, mais le défilement que le moteur donne pour l'image diffère du leur :
/// l'image a été rendue avant le relevé précédent ; elle est `moving` (constat de la recette réelle
/// avec défilement).
#[test]
fn u79b_image_rendue_avant_le_releve_precedent() {
    let mut c = live_codec();
    let first = screencast(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], world());
    let s = page_survey(json!([[1, 10, 100, 120, 24]]), 1.5e12, 90.0);
    let done = answer(&mut c, &eval.replies[0], s.clone());
    let mut sent = done.replies;
    for a in [s.clone(), shot(5), s.clone()] {
        sent = answer(&mut c, &sent[0], a).replies;
    }
    let frame = |c: &mut CdpCodec, y: f64| {
        let data = data_encoding::BASE64.encode(&png_of(2));
        page_event(c, "Page.screencastFrame", json!({ "data": data, "sessionId": 2, "metadata": { "scrollOffsetX": 0, "scrollOffsetY": y } }))
    };
    let late = frame(&mut c, 45.0);
    let done = answer(&mut c, &late.replies[0], s.clone());
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert!(survey.moving, "rendue à 45 px, relevée à 90 px");
    let mut sent = done.replies;
    assert_eq!(methods(&sent), vec!["Runtime.evaluate"], "capture de relance");
    for a in [s.clone(), shot(6), s.clone()] {
        sent = answer(&mut c, &sent[0], a).replies;
    }
    let on_time = frame(&mut c, 90.0);
    let done = answer(&mut c, &on_time.replies[0], s);
    let EngineEvent::Fields { survey, .. } = &done.events[0] else { panic!("{:?}", done.events) };
    assert!(!survey.moving, "même défilement : encadrée");
}

// ---------- U79-B02 : aucune vérification sans fin ----------

/// Double de processus pour la capture vérifiée : il accepte tout et ne répond jamais à une
/// capture ; `busy`, il la refuse à l'envoi comme une file pleine (`engine busy`).
struct StillProcess {
    events: tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
    busy: bool,
}

#[async_trait::async_trait]
impl RenderProcess for StillProcess {
    fn send(&mut self, command: EngineCommand) -> std::result::Result<(), String> {
        if self.busy && matches!(command, EngineCommand::Capture { .. }) {
            return Err("engine busy".into());
        }
        self.commands.lock().unwrap().push(command);
        Ok(())
    }
    async fn next_event(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }
    async fn shutdown(self: Box<Self>) {}
}

struct StillEngine {
    busy: bool,
    launches: Mutex<Vec<Arc<Launch>>>,
}

#[async_trait::async_trait]
impl RenderEngine for StillEngine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::full("double de capture").with_field_survey(true)
    }
    async fn launch(&self, _spec: LaunchSpec) -> std::result::Result<Box<dyn RenderProcess>, String> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        self.launches.lock().unwrap().push(Arc::new(Launch { events: Mutex::new(Some(tx)), commands: commands.clone() }));
        Ok(Box::new(StillProcess { events: rx, commands, busy: self.busy }))
    }
}

/// Un onglet en direct sur [`StillEngine`], dont l'attente d'une capture est bornée à `bound` ;
/// l'hôte et le dossier vivent avec lui.
async fn still_tab(busy: bool, bound: Duration) -> (PreviewTab, Arc<Launch>, PreviewHost, tempfile::TempDir) {
    let base = tempfile::tempdir().unwrap();
    let engine = Arc::new(StillEngine { busy, launches: Mutex::new(Vec::new()) });
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf()).with_still_timeout(bound);
    let link = VerifiedLink { url: PAGE.into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW_MS };
    let tab = host.open(OpenRequest { session: "a", link: &link, viewport: Viewport::clamped(800, 600, 100), now_ms: NOW_MS, servers: None }).await.unwrap();
    let launch = loop {
        if let Some(l) = engine.launches.lock().unwrap().first().cloned() {
            break l;
        }
        tokio::task::yield_now().await;
    };
    launch.push(EngineEvent::Ready);
    launch.push(EngineEvent::NavigationRequest { request: "r0".into(), url: PAGE.into(), main_frame: true, redirect: false });
    launch.push(EngineEvent::Committed { url: PAGE.into() });
    launch.push(EngineEvent::Loaded);
    wait_for(&tab, "en direct", |s| s.status == PreviewStatus::Live).await;
    (tab, launch, host, base)
}

fn still_of(s: &TabSnapshot, id: u64) -> Option<Result<(), proof::CaptureRefusal>> {
    s.still.as_ref().filter(|c| c.id == id).map(|c| c.outcome.clone().map(|_| ()))
}

/// Revue RU79B-R01, blocage 2 : une capture que le processus refuse à l'envoi (`engine busy`)
/// n'atteint jamais la pompe, donc jamais son délai. Elle est résolue aussitôt, avec sa raison,
/// bien avant la borne de l'attente ([`STILL_TIMEOUT`], 8 s).
#[tokio::test]
async fn u79b2_capture_refusee_a_l_envoi_resolue_aussitot() {
    let (tab, launch, _host, _dir) = still_tab(true, STILL_TIMEOUT).await;
    let asked = tokio::time::Instant::now();
    tab.send(PreviewInput::Capture { id: 3 }).unwrap();
    let mut rx = tab.subscribe();
    let resolved = tokio::time::timeout(Duration::from_secs(3), rx.wait_for(|s| still_of(s, 3).is_some())).await;
    let s = resolved.expect("résolue avant la borne de l'attente").expect("onglet vivant").clone();
    assert_eq!(still_of(&s, 3), Some(Err(proof::CaptureRefusal::Failed)));
    assert!(!s.capturing);
    assert!(asked.elapsed() < STILL_TIMEOUT, "aussitôt, pas au délai : {:?}", asked.elapsed());
    assert!(!launch.commands.lock().unwrap().iter().any(|c| matches!(c, EngineCommand::Capture { .. })));
}

/// Revue RU79B-R01, blocage 2 : l'attente est bornée dès la demande, même si le moteur ne
/// répond jamais (ni la pompe ni son délai ne sont en cause). La réponse tardive est écartée.
/// Borne réduite à 300 ms pour le test ; en service, [`STILL_TIMEOUT`].
#[tokio::test]
async fn u79b2_attente_bornee_des_la_demande() {
    let bound = Duration::from_millis(300);
    let (tab, launch, _host, _dir) = still_tab(false, bound).await;
    let asked = tokio::time::Instant::now();
    tab.send(PreviewInput::Capture { id: 4 }).unwrap();
    wait_for(&tab, "capture en cours", |s| s.capturing).await;
    assert_eq!(launch.commands.lock().unwrap().iter().filter(|c| matches!(c, EngineCommand::Capture { id: 4 })).count(), 1);
    let s = wait_for(&tab, "délai de la demande", |s| still_of(s, 4).is_some()).await;
    assert_eq!(still_of(&s, 4), Some(Err(proof::CaptureRefusal::Failed)));
    let waited = asked.elapsed();
    assert!(waited >= bound && waited < bound + Duration::from_secs(5), "{waited:?}");
    launch.push(EngineEvent::Captured { id: 4, outcome: Ok(proof::CapturedStill { png: vec![1], survey: RawFieldSurvey::default() }) });
    launch.push(EngineEvent::History { can_go_back: true, can_go_forward: false });
    let s = wait_for(&tab, "événement suivant", |s| s.can_go_back).await;
    assert_eq!(still_of(&s, 4), Some(Err(proof::CaptureRefusal::Failed)), "réponse tardive écartée");
    // Une nouvelle demande a son propre délai, compté depuis elle.
    tab.send(PreviewInput::Capture { id: 5 }).unwrap();
    wait_for(&tab, "seconde demande", |s| s.capturing).await;
    let again = tokio::time::Instant::now();
    wait_for(&tab, "second délai", |s| still_of(s, 5).is_some()).await;
    assert!(again.elapsed() >= bound - Duration::from_millis(50), "{:?}", again.elapsed());
}

// ---------- U23-A01 : l'image montrée est celle de la vue annoncée ----------

/// L'en-tête d'un PNG de `width` × `height` : assez pour en lire les dimensions.
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    png
}

fn frame_with(c: &mut CdpCodec, ack: u32, png: &[u8], metadata: Value) -> cdp::Incoming {
    page_event(c, "Page.screencastFrame", json!({ "data": data_encoding::BASE64.encode(png), "sessionId": ack, "metadata": metadata }))
}

/// Les accusés des images transmises à l'onglet.
fn shown(events: &[EngineEvent]) -> Vec<u32> {
    events.iter().filter_map(|e| if let EngineEvent::Frame { ack, .. } = e { Some(*ack) } else { None }).collect()
}

/// Les images accusées directement au moteur, sans passer par l'onglet.
fn acked(replies: &[Value]) -> Vec<u64> {
    replies.iter().filter(|m| m["method"] == "Page.screencastFrameAck").filter_map(|m| m["params"]["sessionId"].as_u64()).collect()
}

/// Un relevé complet d'une page de `width` × `height` px CSS, sans champ.
fn sized_survey(width: u32, height: u32) -> Value {
    json!({ "result": { "result": { "type": "object", "value": {
        "f": [], "o": 0, "r": [], "e": false, "m": false, "u": false, "d": 1.5e12, "w": width, "h": height, "sx": 0, "sy": 0 } } } })
}

/// Une capture vérifiée menée jusqu'à son image : rend le message `Page.captureScreenshot`.
fn up_to_shot(c: &mut CdpCodec, id: u64) -> Value {
    let mut sent = c.command(&EngineCommand::Capture { id });
    sent = answer(c, &sent[0], world()).replies;
    sent = answer(c, &sent[0], page_survey(json!([]), 1.5e12, 0.0)).replies;
    assert_eq!(methods(&sent), vec!["Page.captureScreenshot"]);
    sent[0].clone()
}

/// Constat U23-A01 (vrai moteur, trace CDP) : Chrome restaure, à la fin de
/// `Page.captureScreenshot`, l'émulation qu'il avait au début. Une taille envoyée pendant la
/// capture était perdue : la page restait à 1024 × 768 à 100 % quand inser la croyait à
/// 556 × 797 à 200 %. La taille attend donc la réponse de la capture, puis part avec la relance de
/// la diffusion ; la tentative en cours, faite sur l'ancienne vue, est recommencée.
#[test]
fn u23a01_taille_retenue_pendant_une_capture_puis_envoyee() {
    let mut c = live_codec();
    assert_eq!(methods(&c.command(&EngineCommand::Foreground(true))), vec!["Page.startScreencast"]);
    let shot_msg = up_to_shot(&mut c, 1);
    let wanted = Viewport::clamped(556, 797, 200);
    assert_eq!(methods(&c.command(&EngineCommand::Resize(Viewport::clamped(500, 700, 200)))), Vec::<&str>::new(), "rien pendant la capture");
    assert_eq!(methods(&c.command(&EngineCommand::Resize(wanted))), Vec::<&str>::new());
    assert_eq!(methods(&c.command(&EngineCommand::Foreground(true))), Vec::<&str>::new(), "diffusion non relancée pendant la capture");
    let done = answer(&mut c, &shot_msg, shot(1));
    assert_eq!(
        methods(&done.replies),
        vec!["Emulation.setDeviceMetricsOverride", "Page.stopScreencast", "Page.startScreencast", "Runtime.evaluate"],
        "la dernière taille, la diffusion, puis une nouvelle tentative"
    );
    assert_eq!(done.replies[0]["params"], json!({ "width": 556, "height": 797, "deviceScaleFactor": 2.0, "mobile": false }));
    assert_eq!((done.replies[2]["params"]["maxWidth"].clone(), done.replies[2]["params"]["maxHeight"].clone()), (json!(1112), json!(1594)));
    // Hors capture, la taille part aussitôt, comme avant.
    let mut c = live_codec();
    assert_eq!(methods(&c.command(&EngineCommand::Resize(wanted))), vec!["Emulation.setDeviceMetricsOverride"]);
}

/// Constat U23-A01 (vrai moteur, recette US24) : sur une page immobile, le moteur peut ne jamais
/// répondre à l'image d'une capture. À l'expiration de la capture, ou quand un nouveau document
/// est validé, elle n'est plus attendue : la taille retenue part, et les images du flux sont de
/// nouveau montrées. Si le moteur répond plus tard en restaurant l'ancienne émulation, le relevé
/// suivant fait renvoyer la vue.
#[test]
fn u23a01_capture_sans_reponse_n_arrete_ni_la_taille_ni_le_flux() {
    let mut c = live_codec();
    let shot_msg = up_to_shot(&mut c, 2);
    assert!(c.command(&EngineCommand::Resize(Viewport::clamped(556, 797, 200))).is_empty());
    let seq = c.capture_in_flight().unwrap();
    let released = c.expire_capture(seq);
    assert_eq!(methods(&released), vec!["Emulation.setDeviceMetricsOverride"], "la taille retenue part");
    assert!(c.expire_capture(seq).is_empty(), "une seule fois");
    // U23-A03 : aucune image n'est montrée tant que la taille est en route ; elle est confirmée.
    answer(&mut c, &released[0], json!({ "result": {} }));
    let meta = json!({ "deviceWidth": 556, "deviceHeight": 797 });
    let flowing = frame_with(&mut c, 4, &png_header(556, 797), meta.clone());
    assert_eq!(methods(&flowing.replies), vec!["Runtime.evaluate"], "le flux est de nouveau relevé");
    // Réponse tardive : rien de plus ; le relevé montre l'émulation restaurée, la vue est renvoyée.
    let late = answer(&mut c, &shot_msg, shot(2));
    assert!(!methods(&late.replies).contains(&"Emulation.setDeviceMetricsOverride"));

    // Navigation pendant une capture sans réponse : le nouveau document s'affiche.
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    up_to_shot(&mut c, 3);
    assert!(c.command(&EngineCommand::Resize(Viewport::clamped(556, 797, 200))).is_empty());
    let navigated = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert_eq!(methods(&navigated.replies), vec!["Page.stopScreencast", "Emulation.setDeviceMetricsOverride"]);
    let load = page_event(&mut c, "Page.loadEventFired", json!({}));
    assert_eq!(methods(&load.replies), vec!["Page.startScreencast", "Page.getNavigationHistory"]);
    // U23-A03 : la taille confirmée, la diffusion repart à cette taille.
    let confirmed = answer(&mut c, &navigated.replies[1], json!({ "result": {} }));
    assert_eq!(methods(&confirmed.replies), vec!["Page.stopScreencast", "Page.startScreencast"]);
    let shown_again = frame_with(&mut c, 5, &png_header(556, 797), meta);
    assert!(acked(&shown_again.replies).is_empty(), "image du nouveau document gardée");
}

/// Constat U23-A01 : pendant une capture, Chrome change l'émulation et la diffusion peut livrer
/// le quart haut gauche de la page, agrandi deux fois (métadonnées `deviceWidth` 1112 pour une vue
/// de 556). Une image du flux reçue pendant une capture n'est ni relevée ni montrée ; elle est
/// accusée pour que la diffusion continue, et une capture vérifiée la remplace ensuite.
#[test]
fn u23a01_image_du_flux_pendant_une_capture_ni_montree_ni_relevee() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = up_to_shot(&mut c, 3);
    let meta = json!({ "deviceWidth": 800, "deviceHeight": 600, "pageScaleFactor": 1, "scrollOffsetX": 0, "scrollOffsetY": 0 });
    let during = frame_with(&mut c, 7, &png_header(800, 600), meta.clone());
    assert_eq!(shown(&during.events), Vec::<u32>::new(), "image écartée");
    assert_eq!(acked(&during.replies), vec![7], "accusée au moteur");
    assert!(!methods(&during.replies).contains(&"Runtime.evaluate"), "jamais relevée");
    let after = answer(&mut c, &shot_msg, shot(3));
    assert_eq!(methods(&after.replies), vec!["Runtime.evaluate"], "U23-A02 : la diffusion n'est pas relancée");
    let done = answer(&mut c, after.replies.last().unwrap(), page_survey(json!([]), 1.5e12, 0.0));
    assert!(matches!(captured(&done.events, 3), Some(Ok(_))), "{:?}", done.events);
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture vérifiée de relance pour l'image écartée");
    assert!(c.capture_in_flight().is_some());
}

/// Une image dont les métadonnées annoncent une autre vue, ou dont les proportions ne sont pas
/// celles de la vue (l'ancienne surface réduite après un changement de taille), n'est ni relevée
/// ni montrée. La vue annoncée, en pixels CSS ou physiques, passe comme avant.
#[test]
fn u23a01_image_d_une_autre_vue_ecartee_par_ses_metadonnees() {
    let meta = |w: u32, h: u32| json!({ "deviceWidth": w, "deviceHeight": h, "pageScaleFactor": 1, "scrollOffsetX": 0, "scrollOffsetY": 0 });
    let cases: [(&str, Vec<u8>, Value); 3] = [
        ("vue deux fois plus grande", png_header(800, 600), meta(1600, 1200)),
        ("ancienne vue", png_header(1024, 768), meta(1024, 768)),
        ("ancienne surface réduite", png_header(800, 450), meta(800, 600)),
    ];
    for (what, png, metadata) in cases {
        let mut c = live_codec();
        let inc = frame_with(&mut c, 5, &png, metadata);
        assert_eq!(shown(&inc.events), Vec::<u32>::new(), "{what}");
        assert_eq!(acked(&inc.replies), vec![5], "{what}");
        assert!(!methods(&inc.replies).contains(&"Page.createIsolatedWorld"), "{what} : jamais relevée");
    }
    for (what, png) in [("pixels CSS", png_header(800, 600)), ("pixels physiques", png_header(1600, 1200))] {
        let mut c = live_codec();
        let inc = frame_with(&mut c, 6, &png, meta(800, 600));
        assert_eq!(methods(&inc.replies), vec!["Page.createIsolatedWorld"], "{what} : relevée avant d'être montrée");
        assert!(acked(&inc.replies).is_empty(), "{what}");
    }
}

/// La page relevée à une autre taille que la vue, sans taille en attente ni capture chez le
/// moteur : la vue lui est renvoyée, avec la relance de la diffusion. Deux fois au plus de suite ;
/// jamais pendant qu'une taille attend sa réponse.
#[test]
fn u23a01_page_restee_a_une_autre_taille_reprend_la_vue() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let survey_of = |c: &mut CdpCodec, ack: u32, reply: Value| {
        let first = frame_with(c, ack, &png_header(800, 600), json!({ "deviceWidth": 800, "deviceHeight": 600 }));
        let eval = match methods(&first.replies).as_slice() {
            ["Page.createIsolatedWorld"] => answer(c, &first.replies[0], json!({ "result": { "executionContextId": 5 } })).replies,
            _ => first.replies,
        };
        answer(c, &eval[0], reply)
    };
    let repaired = survey_of(&mut c, 1, sized_survey(1024, 768));
    // U23-A03 : la diffusion repart à la confirmation de la taille renvoyée.
    assert_eq!(methods(&repaired.replies), vec!["Emulation.setDeviceMetricsOverride"]);
    assert_eq!(repaired.replies[0]["params"], json!({ "width": 800, "height": 600, "deviceScaleFactor": 2.0, "mobile": false }));
    let metrics = repaired.replies[0].clone();
    let waiting = frame_with(&mut c, 2, &png_header(800, 600), json!({ "deviceWidth": 800, "deviceHeight": 600 }));
    assert_eq!(methods(&waiting.replies), vec!["Page.screencastFrameAck"], "taille renvoyée en route : image écartée, rien de renvoyé");
    let confirmed = answer(&mut c, &metrics, json!({ "result": {} }));
    assert_eq!(methods(&confirmed.replies), vec!["Page.stopScreencast", "Page.startScreencast"]);
    let second = survey_of(&mut c, 3, sized_survey(1024, 768));
    assert_eq!(methods(&second.replies)[0], "Emulation.setDeviceMetricsOverride");
    answer(&mut c, &second.replies[0], json!({ "result": {} }));
    let third = survey_of(&mut c, 4, sized_survey(1024, 768));
    assert!(!methods(&third.replies).contains(&"Emulation.setDeviceMetricsOverride"), "deux fois au plus de suite");
    // La page reprend la vue : une nouvelle dérive peut de nouveau être réparée.
    survey_of(&mut c, 5, sized_survey(800, 600));
    assert_eq!(methods(&survey_of(&mut c, 6, sized_survey(1024, 768)).replies)[0], "Emulation.setDeviceMetricsOverride");
}

/// La capture vérifiée d'une page restée à une autre taille : le pilote renvoie la vue, et la
/// capture est refusée avec son vrai motif, jamais « La page a changé ».
#[test]
fn u23a01_capture_d_une_page_a_une_autre_taille_reparee_et_motivee() {
    let mut c = live_codec();
    let mut sent = c.command(&EngineCommand::Capture { id: 8 });
    sent = answer(&mut c, &sent[0], world()).replies;
    sent = answer(&mut c, &sent[0], sized_survey(1024, 768)).replies;
    sent = answer(&mut c, &sent[0], shot(8)).replies;
    let done = answer(&mut c, &sent[0], sized_survey(1024, 768));
    assert!(matches!(captured(&done.events, 8), Some(Ok(_))), "le pilote rend l'image ; l'onglet juge sa taille");
    assert_eq!(methods(&done.replies), vec!["Emulation.setDeviceMetricsOverride"]);

    let mut tab = tab_state();
    tab.allow_fields(true);
    bring_live(&mut tab);
    tab.input(PreviewInput::Capture { id: 9 }).unwrap();
    let survey = RawFieldSurvey { page: Some(proof::SurveyPage { document: 1.5e12, width: 1024.0, height: 768.0, scroll_x: 0.0, scroll_y: 0.0 }), ..RawFieldSurvey::default() };
    tab.event(EngineEvent::Captured { id: 9, outcome: Ok(proof::CapturedStill { png: png_header(1024, 768), survey }) });
    let refusal = tab.snapshot().still.unwrap().outcome.unwrap_err();
    assert_eq!(refusal, proof::CaptureRefusal::Resized);
    assert_eq!(refusal.gap().text(), "The page hasn’t taken the preview’s size yet. Capture again in a moment.");
    crate::i18n::with_language(crate::i18n::Language::French, || {
        assert_eq!(refusal.gap().text(), "La page n’a pas encore pris la taille de l’aperçu. Refais la capture dans un instant.");
    });
}

/// U23-A01 (mesure sous charge) : la capture de relance prise juste avant que le moteur applique
/// la nouvelle taille a des relevés concordants, mais à l'ancienne taille. Elle n'est pas montrée
/// comme la page ; à la taille de la vue, elle l'est.
#[test]
fn u23a01_capture_de_relance_d_une_autre_taille_non_montree() {
    for (w, h, shown_still) in [(1024, 768, false), (800, 600, true)] {
        let mut c = live_codec();
        let first = frame_with(&mut c, 1, &png_header(800, 600), json!({ "deviceWidth": 800, "deviceHeight": 600 }));
        let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
        // Premier relevé : rien ne le précède, l'image est `moving` et appelle une capture de relance.
        let done = answer(&mut c, &eval.replies[0], sized_survey(800, 600));
        assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture de relance");
        let shot_msg = answer(&mut c, &done.replies[0], sized_survey(w, h)).replies;
        assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
        let after = answer(&mut c, &shot_msg[0], json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(w, h)) } })).replies;
        let end = answer(&mut c, &after[0], sized_survey(w, h));
        assert_eq!(shown(&end.events).contains(&cdp::STILL_ACK), shown_still, "{w}×{h}");
    }
}

// ---------- U23-A02 : constats de relecture RU23-R01 ----------

/// Les relances de la diffusion parmi des messages.
fn relaunches(replies: &[Value]) -> usize {
    replies.iter().filter(|m| m["method"] == "Page.startScreencast").count()
}

/// Une image de la vue 800 × 600 (métadonnées comprises).
fn view_frame(c: &mut CdpCodec, ack: u32) -> cdp::Incoming {
    frame_with(c, ack, &png_header(800, 600), json!({ "deviceWidth": 800, "deviceHeight": 600, "scrollOffsetX": 0, "scrollOffsetY": 0 }))
}

/// Une capture de relance lancée par une première image `moving`, menée jusqu'à son image :
/// rend le message `Page.captureScreenshot`.
fn follow_up_to_shot(c: &mut CdpCodec) -> Value {
    let first = view_frame(c, 1);
    let eval = answer(c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    let done = answer(c, &eval.replies[0], sized_survey(800, 600));
    assert_eq!(done.events.iter().filter(|e| matches!(e, EngineEvent::Frame { .. })).count(), 1);
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture de relance");
    let shot_msg = answer(c, &done.replies[0], sized_survey(800, 600)).replies;
    assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
    shot_msg[0].clone()
}

/// Constat 1 (bloquant) : une page qu'on fait défiler puis qui s'arrête. Une image du flux est
/// écartée pendant la capture de relance ; la capture échoue (page encore en mouvement, puis
/// expiration). L'image écartée reste à remplacer : une autre capture de relance suit, et encore
/// une si elle échoue, `MAX_RELAUNCHES` au plus de suite. La diffusion n'est jamais relancée pour
/// cela (sa première image, juste après une capture, peut être recadrée). La première image qui
/// part, du flux ou d'une capture de relance, clôt l'attente.
#[test]
fn u23a02_image_ecartee_remplacee_meme_si_la_capture_echoue_ou_expire() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = follow_up_to_shot(&mut c);
    let dropped = view_frame(&mut c, 2);
    assert_eq!((shown(&dropped.events), acked(&dropped.replies)), (vec![], vec![2]), "écartée pendant la capture");
    // Première tentative : image reçue, relevés discordants (la page défilait) ; seconde tentative.
    let after = answer(&mut c, &shot_msg, json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } }));
    assert_eq!(relaunches(&after.replies), 0, "{:?}", methods(&after.replies));
    let moved = json!({ "result": { "result": { "type": "object", "value": {
        "f": [], "o": 0, "r": [], "e": false, "m": false, "u": false, "d": 1.5e12, "w": 800, "h": 600, "sx": 0, "sy": 300 } } } });
    let retry = answer(&mut c, after.replies.last().unwrap(), moved);
    let second_shot = answer(&mut c, &retry.replies[0], sized_survey(800, 600)).replies;
    assert_eq!(methods(&second_shot), vec!["Page.captureScreenshot"]);
    // Seconde tentative sans réponse : la capture expire sans rien montrer. L'image n'est pas
    // remplacée : une capture de relance suit, puis une seconde, puis plus rien.
    for round in 1..=cdp::MAX_RELAUNCHES {
        let seq = c.capture_in_flight().unwrap();
        let expired = c.expire_capture(seq);
        assert!(shown(&c.take_events()).is_empty());
        assert_eq!(methods(&expired), vec!["Runtime.evaluate"], "capture de relance {round}");
        assert_ne!(c.capture_in_flight(), Some(seq));
        let shot_msg = answer(&mut c, &expired[0], sized_survey(800, 600)).replies;
        assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
    }
    let seq = c.capture_in_flight().unwrap();
    let expired = c.expire_capture(seq);
    assert!(expired.is_empty() && c.capture_in_flight().is_none(), "bornée : {:?}", methods(&expired));
    // Le moteur rend une image de la vue : elle part et clôt l'attente.
    let fresh = view_frame(&mut c, 9);
    assert!(acked(&fresh.replies).is_empty(), "image de la vue gardée");
    let done = answer(&mut c, &fresh.replies[0], sized_survey(800, 600));
    assert_eq!(shown(&done.events), vec![9]);

    // Remplacée par la capture de relance réussie : rien de plus.
    let mut c = live_codec();
    let shot_msg = up_to_shot(&mut c, 3);
    view_frame(&mut c, 2);
    let after = answer(&mut c, &shot_msg, shot(3));
    let done = answer(&mut c, after.replies.last().unwrap(), page_survey(json!([]), 1.5e12, 0.0));
    let done = finish_capture(&mut c, &done.replies[0]);
    assert_eq!(shown(&done.events), vec![cdp::STILL_ACK], "remplacée par la capture de relance");
    assert!(done.replies.is_empty() && c.capture_in_flight().is_none(), "{:?}", methods(&done.replies));
}

/// Constat 1 : une page animée. Pendant la capture, ses images sont écartées ; dès la réponse
/// de l'image de capture, l'image suivante du flux part et remplace : aucune capture de relance.
/// Rien n'est figé plus longtemps que l'image de capture elle-même, bornée par `CAPTURE_TIMEOUT`.
/// Une page immobile, elle, n'envoie plus d'image : la capture de relance la montre.
#[test]
fn u23a02_page_animee_reprend_des_la_fin_de_l_image_de_capture() {
    for animated in [true, false] {
        let mut c = live_codec();
        c.command(&EngineCommand::Foreground(true));
        let shot_msg = up_to_shot(&mut c, 5);
        for ack in 2..5 {
            assert_eq!(acked(&view_frame(&mut c, ack).replies), vec![u64::from(ack)]);
        }
        let after = answer(&mut c, &shot_msg, shot(5));
        assert_eq!(relaunches(&after.replies), 0);
        let next = animated.then(|| view_frame(&mut c, 6));
        if let Some(next) = &next {
            assert!(acked(&next.replies).is_empty() && !next.replies.is_empty(), "l'image suivante est relevée pour partir");
        }
        let done = answer(&mut c, &after.replies[0], page_survey(json!([]), 1.5e12, 0.0));
        assert!(matches!(captured(&done.events, 5), Some(Ok(_))));
        assert_eq!(c.capture_in_flight().is_some(), !animated, "capture de relance seulement pour la page immobile");
    }
}

/// Mène à son terme, page immobile, la capture vérifiée dont `first` est le premier relevé.
fn finish_capture(c: &mut CdpCodec, first: &Value) -> cdp::Incoming {
    let shot_msg = answer(c, first, sized_survey(800, 600)).replies;
    assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
    let after = answer(c, &shot_msg[0], json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } })).replies;
    answer(c, after.last().unwrap(), sized_survey(800, 600))
}

/// Constat 2 (bloquant) : l'époque de la vue. Une image retenue pour son relevé pendant le
/// changement n'est pas transmise, elle est accusée. U23-A03 : la taille n'est plus annoncée à la
/// commande, mais avec la première image qui la prouve (`u23a03_taille_annoncee_apres_confirmation_et_releve`).
#[test]
fn u23a02_epoque_de_la_vue_annoncee_et_images_retenues_accusees() {
    let mut c = live_codec();
    let wanted = Viewport::clamped(512, 384, 200);
    let first = view_frame(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } }));
    let held = view_frame(&mut c, 2);
    assert!(held.replies.is_empty(), "retenue pendant le relevé de la première");
    c.command(&EngineCommand::Resize(wanted));
    assert_eq!(c.take_events(), vec![], "annoncée plus tard, avec une image qui la prouve");
    let done = answer(&mut c, &eval.replies[0], sized_survey(800, 600));
    assert_eq!(shown(&done.events), Vec::<u32>::new(), "{:?}", done.events);
    assert_eq!(acked(&done.replies), vec![1, 2]);
    // Pendant une capture, la taille attend, et rien n'est annoncé.
    let mut c = live_codec();
    up_to_shot(&mut c, 6);
    assert!(c.command(&EngineCommand::Resize(wanted)).is_empty());
    assert_eq!(c.take_events(), vec![]);
}

/// Constat 3 : l'onglet est masqué pendant une capture, puis la page navigue avant la réponse.
/// L'arrêt de la diffusion, retenu pendant la capture, part avant d'être oublié ; le chargement
/// ne la relance pas.
#[test]
fn u23a02_masque_pendant_une_capture_puis_navigation_arret_envoye() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    up_to_shot(&mut c, 7);
    assert!(c.command(&EngineCommand::Foreground(false)).is_empty(), "retenu pendant la capture");
    let navigated = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert_eq!(methods(&navigated.replies), vec!["Page.stopScreencast"]);
    let load = page_event(&mut c, "Page.loadEventFired", json!({}));
    assert_eq!(relaunches(&load.replies), 0);
    // Au premier plan pendant la capture : le chargement relance la diffusion, comme avant.
    let mut c = live_codec();
    up_to_shot(&mut c, 8);
    assert!(c.command(&EngineCommand::Foreground(true)).is_empty());
    let navigated = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert_eq!(methods(&navigated.replies), vec!["Page.stopScreencast"]);
    assert_eq!(relaunches(&page_event(&mut c, "Page.loadEventFired", json!({})).replies), 1);
}

/// Constat 4 : restauration tardive de l'ancienne émulation, ou métadonnées absentes. Les images
/// de l'autre vue sont écartées avant tout relevé ; après `REJECTS_BEFORE_CHECK` rejets de suite,
/// hors capture et hors taille en attente, la page est relevée seule. À une autre taille, la vue
/// est renvoyée. `MAX_SIZE_REPAIRS` relevés au plus par série ; une image de la vue en ouvre une
/// nouvelle.
#[test]
fn u23a02_rejets_persistants_releve_independant_borne() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let old = |c: &mut CdpCodec, ack: u32| frame_with(c, ack, &png_header(1024, 768), json!({ "deviceWidth": 1024, "deviceHeight": 768 }));
    // Sans métadonnées, seules les proportions jugent : d'autres proportions, écartée aussi.
    let bare = |c: &mut CdpCodec, ack: u32| frame_with(c, ack, &png_header(1024, 640), json!({}));
    let check = |c: &mut CdpCodec, sent: Vec<Value>, survey: Value| {
        let eval = match methods(&sent).as_slice() {
            ["Page.screencastFrameAck", "Page.createIsolatedWorld"] => answer(c, &sent[1], json!({ "result": { "executionContextId": 5 } })).replies,
            ["Page.screencastFrameAck", "Runtime.evaluate"] => vec![sent[1].clone()],
            other => panic!("relevé attendu : {other:?}"),
        };
        answer(c, &eval[0], survey)
    };
    assert_eq!(methods(&old(&mut c, 1).replies), vec!["Page.screencastFrameAck"], "un rejet seul ne relève rien");
    let first = bare(&mut c, 2).replies;
    let repaired = check(&mut c, first, sized_survey(1024, 768));
    assert!(repaired.events.is_empty(), "rien n'est montré : {:?}", repaired.events);
    // U23-A03 : la diffusion repart à la confirmation.
    assert_eq!(methods(&repaired.replies), vec!["Emulation.setDeviceMetricsOverride"]);
    assert_eq!(repaired.replies[0]["params"], json!({ "width": 800, "height": 600, "deviceScaleFactor": 2.0, "mobile": false }));
    // Taille renvoyée en route : les rejets ne comptent pas.
    assert_eq!(methods(&old(&mut c, 3).replies), vec!["Page.screencastFrameAck"]);
    assert_eq!(methods(&old(&mut c, 4).replies), vec!["Page.screencastFrameAck"]);
    answer(&mut c, &repaired.replies[0], json!({ "result": {} }));
    old(&mut c, 5);
    let second = old(&mut c, 6).replies;
    let repaired = check(&mut c, second, sized_survey(1024, 768));
    assert_eq!(methods(&repaired.replies)[0], "Emulation.setDeviceMetricsOverride", "second relevé, seconde réparation");
    answer(&mut c, &repaired.replies[0], json!({ "result": {} }));
    for ack in 7..13 {
        assert_eq!(methods(&old(&mut c, ack).replies), vec!["Page.screencastFrameAck"], "borné ({ack})");
    }
    // Une image de la vue ouvre une nouvelle série.
    let good = view_frame(&mut c, 13);
    let surveyed = answer(&mut c, &good.replies[0], sized_survey(800, 600));
    assert_eq!(shown(&surveyed.events), vec![13]);
    // Premier relevé de cette taille : l'image est `moving`, sa capture de relance suit.
    let done = finish_capture(&mut c, &surveyed.replies[0]);
    assert_eq!(shown(&done.events), vec![cdp::STILL_ACK]);
    old(&mut c, 14);
    let again = old(&mut c, 15).replies;
    assert_eq!(methods(&again)[1], "Runtime.evaluate", "nouvelle série");
    // Relevé à la taille de la vue (métadonnées fausses, page juste) : rien n'est renvoyé.
    let fine = answer(&mut c, &again[1], sized_survey(800, 600));
    assert!(!methods(&fine.replies).contains(&"Emulation.setDeviceMetricsOverride"));
    // Pendant une capture, les rejets ne comptent pas (l'image de capture les explique).
    let mut c = live_codec();
    up_to_shot(&mut c, 9);
    for ack in 1..6 {
        assert_eq!(methods(&old(&mut c, ack).replies), vec!["Page.screencastFrameAck"]);
    }
}

/// Constat 2 : la sélection sur une image périmée est refusée dès l'envoi, d'après l'état
/// publié ; rien ne part vers le moteur, et la vue peut dire pourquoi. L'image de la nouvelle vue
/// arrivée, la sélection repart.
#[tokio::test]
async fn u23a02_selection_refusee_des_l_envoi_sur_une_image_perimee() {
    let base = tempfile::tempdir().unwrap();
    let engine = Arc::new(CheckedEngine { launches: Mutex::new(Vec::new()) });
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let link = VerifiedLink { url: PAGE.into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW_MS };
    let (opening, wanted) = (Viewport::clamped(1024, 768, 100), Viewport::clamped(512, 384, 200));
    let tab = host.open(OpenRequest { session: "a", link: &link, viewport: opening, now_ms: NOW_MS, servers: None }).await.unwrap();
    let launch = loop {
        if let Some(l) = engine.launches.lock().unwrap().first().cloned() {
            break l;
        }
        tokio::task::yield_now().await;
    };
    for event in [
        EngineEvent::Ready,
        EngineEvent::Resized(opening),
        EngineEvent::NavigationRequest { request: "r0".into(), url: PAGE.into(), main_frame: true, redirect: false },
        EngineEvent::Committed { url: PAGE.into() },
        EngineEvent::Loaded,
        EngineEvent::ProofCapabilities { element_selection: true, diagnostics: false },
        EngineEvent::Frame { png: png_header(1024, 768), ack: 1 },
    ] {
        launch.push(event);
    }
    wait_for(&tab, "en direct", |s| s.element_selection && s.frame.is_some() && !s.frame_is_stale).await;
    tab.send(PreviewInput::Resize(wanted)).unwrap();
    wait_for(&tab, "nouvelle vue", |s| s.viewport == wanted).await;
    launch.push(EngineEvent::Frame { png: png_header(1024, 768), ack: 2 });
    let s = wait_for(&tab, "image périmée", |s| s.dropped_frames == 1).await;
    assert!(s.frame_is_stale);
    assert_eq!(tab.send(PreviewInput::Pick { x: 100.0, y: 100.0 }), Err(InputRefusal::StaleFrame));
    launch.push(EngineEvent::Resized(wanted));
    launch.push(EngineEvent::Frame { png: png_header(1024, 768), ack: 3 });
    wait_for(&tab, "image de la vue", |s| s.frame.as_ref().is_some_and(|f| f.fields.viewport == wanted) && !s.frame_is_stale).await;
    assert_eq!(launch.picks(), 0, "rien n'est parti vers le moteur");
    tab.send(PreviewInput::Pick { x: 100.0, y: 100.0 }).unwrap();
    wait_for(&tab, "sélection", |s| s.picking).await;
    assert_eq!(launch.picks(), 1);
    tab.close().await;
}

// ---------- U23-A03 : constats de relecture RU23-R02 ----------

/// Mène le relevé dont `sent` contient le premier message (monde isolé d'abord s'il le faut) et
/// lui donne la réponse `survey`.
fn settle(c: &mut CdpCodec, sent: &[Value], survey: Value) -> cdp::Incoming {
    let first = sent.iter().find(|m| m["method"] == "Page.createIsolatedWorld" || m["method"] == "Runtime.evaluate").expect("relevé attendu").clone();
    let eval = if first["method"] == "Page.createIsolatedWorld" { answer(c, &first, json!({ "result": { "executionContextId": 5 } })).replies[0].clone() } else { first };
    answer(c, &eval, survey)
}

/// Fait échouer la capture en cours, ses deux tentatives comprises : chaque étape reçoit une
/// erreur. `first` est son message en attente. Rend ce que produit la dernière réponse.
fn fail_capture(c: &mut CdpCodec, first: &Value) -> cdp::Incoming {
    let seq = c.capture_in_flight().expect("capture en cours");
    let mut next = answer(c, first, error(NO_NODE, "refusé"));
    while c.capture_in_flight() == Some(seq) {
        let step = next.replies.last().expect("étape suivante").clone();
        next = answer(c, &step, error(NO_NODE, "refusé"));
    }
    next
}

/// Constat 1 (RU23-R02) : après les relances bornées, l'aperçu au premier plan ne reste jamais
/// figé. L'image est dite périmée (`Outdated`), puis une nouvelle capture de relance est due après
/// 5 s, 10 s, puis 30 s à chaque fois ; une seule à la fois. Une image de la vue qui passe, ou
/// l'onglet masqué, l'arrête.
#[test]
fn u23a03_relances_espacees_apres_les_relances_bornees() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = follow_up_to_shot(&mut c);
    assert_eq!(acked(&view_frame(&mut c, 2).replies), vec![2], "écartée pendant la capture");
    let mut done = fail_capture(&mut c, &shot_msg);
    // La première capture sans remplacement signale la péremption, une seule fois.
    for round in 1..=cdp::MAX_RELAUNCHES {
        assert!(c.capture_in_flight().is_some(), "relance {round}");
        assert_eq!(c.relaunch_due(), None, "pendant une capture, aucune autre");
        assert_eq!(done.events.contains(&EngineEvent::Outdated), round == 1, "relance {round}");
        let first = done.replies.last().unwrap().clone();
        done = fail_capture(&mut c, &first);
    }
    assert!(c.capture_in_flight().is_none() && done.replies.is_empty(), "plus rien aussitôt : {:?}", methods(&done.replies));
    assert_eq!(shown(&done.events), Vec::<u32>::new());
    assert!(!done.events.contains(&EngineEvent::Outdated), "déjà signalée");
    let mut waits = vec![];
    for _ in 0..4 {
        let (n, wait) = c.relaunch_due().expect("relance espacée due");
        waits.push(wait.as_secs());
        assert!(c.relaunch_missed(n + 1).is_empty(), "une autre relance : rien");
        let sent = c.relaunch_missed(n);
        assert_eq!(methods(&sent).len(), 1, "une capture de relance");
        assert_eq!(c.relaunch_due(), None, "une seule à la fois");
        assert!(c.relaunch_missed(n).is_empty(), "déjà lancée");
        done = fail_capture(&mut c, &sent[0]);
        assert_eq!(shown(&done.events), Vec::<u32>::new());
        assert!(!done.events.contains(&EngineEvent::Outdated), "déjà signalée");
    }
    assert_eq!(waits, vec![5, 10, 30, 30]);
    // Une image de la vue passe : plus rien n'est dû.
    let fresh = view_frame(&mut c, 9);
    assert_eq!(c.relaunch_due(), None);
    let done = settle(&mut c, &fresh.replies, sized_survey(800, 600));
    assert_eq!(shown(&done.events), vec![9]);

    // L'onglet masqué arrête tout ; revenu, rien n'est relancé (la diffusion reprend seule).
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = follow_up_to_shot(&mut c);
    view_frame(&mut c, 2);
    let mut done = fail_capture(&mut c, &shot_msg);
    while c.capture_in_flight().is_some() {
        let first = done.replies.last().unwrap().clone();
        done = fail_capture(&mut c, &first);
    }
    let (n, _) = c.relaunch_due().expect("relance espacée due");
    c.command(&EngineCommand::Foreground(false));
    assert_eq!(c.relaunch_due(), None, "masqué");
    assert!(c.relaunch_missed(n).is_empty());
    assert_eq!(methods(&c.command(&EngineCommand::Foreground(true))), vec!["Page.startScreencast"]);
    assert_eq!(c.relaunch_due(), None);
}

/// Constat 1 : l'onglet. Le pilote dit l'image périmée : elle l'est dans l'état publié (jamais
/// « En direct ») et une sélection y est refusée ; la prochaine image de la vue la remplace.
#[test]
fn u23a03_image_dite_perimee_par_le_pilote() {
    let mut tab = tab_state();
    tab.allow_proof(true, false);
    bring_live(&mut tab);
    tab.event(EngineEvent::Frame { png: png_header(800, 600), ack: 1 });
    assert!(!tab.snapshot().frame_is_stale);
    tab.event(EngineEvent::Outdated);
    let s = tab.snapshot();
    assert!(s.frame.is_some() && s.frame_is_stale, "image gardée, mais périmée");
    assert_eq!(tab.input(PreviewInput::Pick { x: 10.0, y: 10.0 }), Err(InputRefusal::StaleFrame));
    tab.event(EngineEvent::Frame { png: png_header(800, 600), ack: 2 });
    assert!(!tab.snapshot().frame_is_stale, "remplacée");
    assert!(matches!(tab.input(PreviewInput::Pick { x: 10.0, y: 10.0 }).as_deref(), Ok([EngineCommand::Pick { .. }])));
}

/// Lecture des messages du moteur simulé sans borne courte : sous temps suspendu, l'horloge
/// avance d'elle-même jusqu'au prochain délai de la pompe.
struct Wire<R, W> {
    read: R,
    write: W,
    framer: Framer,
    buf: Vec<u8>,
    queue: std::collections::VecDeque<Value>,
}

impl<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin> Wire<R, W> {
    async fn next(&mut self, patience: Duration) -> Option<Value> {
        while self.queue.is_empty() {
            let n = tokio::time::timeout(patience, self.read.read(&mut self.buf)).await.ok()?.unwrap();
            assert!(n > 0, "tube fermé");
            self.queue.extend(self.framer.push(&self.buf[..n]).unwrap().into_iter().map(|m| serde_json::from_slice::<Value>(&m).unwrap()));
        }
        self.queue.pop_front()
    }
    async fn expect(&mut self, method: &str) -> Value {
        loop {
            let m = self.next(Duration::from_secs(600)).await.expect("message attendu");
            if m["method"] == method {
                return m;
            }
        }
    }
    async fn send(&mut self, v: Value) {
        send(&mut self.write, v).await;
    }
}

/// Constat 1, la pompe : les relances espacées partent d'elles-mêmes après leur attente, comptée
/// depuis la fin de la précédente, sans rien demander à l'onglet ; masqué, plus rien ne part.
/// Attentes réduites à 50, 100 puis 300 ms pour le test (en service : 5 s, 10 s, 30 s).
#[tokio::test]
async fn u23a03_pompe_relance_espacee_puis_arret_quand_masque() {
    let delays = [Duration::from_millis(50), Duration::from_millis(100), Duration::from_millis(300)];
    let (mut wire, cmd_tx, mut ev_rx, task) = live_pump(CdpCodec::new(viewport()).with_relaunch_delays(delays)).await;
    let frame = |ack: u32| json!({ "method": "Page.screencastFrame", "sessionId": "S1", "params": {
        "data": data_encoding::BASE64.encode(&png_header(800, 600)), "sessionId": ack, "metadata": { "deviceWidth": 800, "deviceHeight": 600 } } });
    // Première image : relevée, puis montrée ; `moving`, elle appelle une capture de relance.
    wire.send(frame(1)).await;
    let world = wire.expect("Page.createIsolatedWorld").await;
    wire.send(json!({ "id": world["id"], "result": { "executionContextId": 5 } })).await;
    let eval = wire.expect("Runtime.evaluate").await;
    let mut survey = sized_survey(800, 600);
    survey["id"] = eval["id"].clone();
    wire.send(survey.clone()).await;
    let before = wire.expect("Runtime.evaluate").await;
    survey["id"] = before["id"].clone();
    wire.send(survey).await;
    let shot_msg = wire.expect("Page.captureScreenshot").await;
    // Une image écartée pendant la capture ; puis l'image de capture échoue.
    wire.send(frame(2)).await;
    wire.send(json!({ "id": shot_msg["id"], "error": { "code": NO_NODE, "message": "refusé" } })).await;
    // Chaque étape reçoit une erreur ; on note quand chacune part. La seconde tentative de la
    // capture (1 étape), les deux relances bornées (2 étapes chacune), puis trois espacées.
    let mut at = vec![];
    while at.len() < 1 + 2 * (usize::from(cdp::MAX_RELAUNCHES) + 3) {
        let m = wire.next(Duration::from_secs(10)).await.expect("capture de relance");
        if m["method"] == "Runtime.evaluate" || m["method"] == "Page.createIsolatedWorld" {
            at.push(tokio::time::Instant::now());
            wire.send(json!({ "id": m["id"], "error": { "code": NO_NODE, "message": "refusé" } })).await;
        }
    }
    let gap = |i: usize| at[i] - at[i - 1];
    for (i, delay) in [(5, delays[0]), (7, delays[1]), (9, delays[2])] {
        assert!(gap(i) >= delay && gap(i) < delay + Duration::from_secs(5), "attente {i} : {:?} pour {delay:?}", gap(i));
    }
    let mut outdated = 0;
    while let Ok(event) = ev_rx.try_recv() {
        assert!(!matches!(event, EngineEvent::Frame { ack: 2, .. }), "l'image écartée n'est jamais montrée");
        outdated += usize::from(event == EngineEvent::Outdated);
    }
    assert!(outdated >= 1, "l'image est dite périmée");
    // Masqué : plus aucune capture, bien au-delà de la plus longue attente.
    cmd_tx.send(EngineCommand::Foreground(false)).await.unwrap();
    let mut late = vec![];
    while let Some(m) = wire.next(Duration::from_secs(1)).await {
        late.push(m["method"].as_str().unwrap_or_default().to_string());
    }
    assert!(late.iter().all(|m| m == "Page.stopScreencast"), "{late:?}");
    drop(cmd_tx);
    assert_eq!(task.await.unwrap(), Ok(()));
}

/// Constat 2 (RU23-R02) : une ancienne surface de mêmes proportions, sans métadonnées. La
/// nouvelle taille n'est annoncée qu'avec la première image reçue après sa confirmation par le
/// moteur et relevée à cette taille (ou dont les métadonnées la prouvent) ; avant, les images sont
/// accusées et rien ne part.
#[test]
fn u23a03_taille_annoncee_apres_confirmation_et_releve() {
    let wanted = Viewport::clamped(400, 300, 200);
    // Même proportions que la vue d'avant (800 × 600) comme que la nouvelle ; aucune métadonnée.
    let bare = |c: &mut CdpCodec, ack: u32| frame_with(c, ack, &png_header(800, 600), json!({}));
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let sent = c.command(&EngineCommand::Resize(wanted));
    assert_eq!(methods(&sent), vec!["Emulation.setDeviceMetricsOverride"], "la diffusion attend la confirmation");
    assert_eq!(c.take_events(), vec![], "pas encore annoncée");
    let early = bare(&mut c, 1);
    assert_eq!((methods(&early.replies), early.events.len()), (vec!["Page.screencastFrameAck"], 0), "avant la confirmation");
    let confirmed = answer(&mut c, &sent[0], json!({ "result": {} }));
    assert!(confirmed.events.is_empty(), "la confirmation seule n'annonce rien");
    assert_eq!(methods(&confirmed.replies), vec!["Page.stopScreencast", "Page.startScreencast"], "la diffusion repart à la confirmation");
    // Relevée à l'ancienne taille : ni annoncée ni montrée ; la vue est renvoyée.
    let old = bare(&mut c, 2);
    assert!(acked(&old.replies).is_empty(), "relevée");
    let done = settle(&mut c, &old.replies, sized_survey(800, 600));
    assert!(done.events.is_empty(), "{:?}", done.events);
    assert_eq!(acked(&done.replies), vec![2]);
    let resent = done.replies.iter().find(|m| m["method"] == "Emulation.setDeviceMetricsOverride").expect("vue renvoyée").clone();
    answer(&mut c, &resent, json!({ "result": {} }));
    // Relevée à la nouvelle taille : annoncée, puis son relevé et l'image.
    let good = bare(&mut c, 3);
    let done = settle(&mut c, &good.replies, sized_survey(400, 300));
    assert!(matches!(&done.events[..], [EngineEvent::Resized(v), EngineEvent::Fields { ack: 3, .. }, EngineEvent::Frame { ack: 3, .. }] if *v == wanted), "{:?}", done.events);
    // Relevé impossible, mais métadonnées de la nouvelle vue : elles la prouvent.
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let sent = c.command(&EngineCommand::Resize(wanted));
    answer(&mut c, &sent[0], json!({ "result": {} }));
    let meta = frame_with(&mut c, 4, &png_header(800, 600), json!({ "deviceWidth": 400, "deviceHeight": 300 }));
    let done = settle(&mut c, &meta.replies, error(NO_NODE, "refusé"));
    assert_eq!(done.events, vec![EngineEvent::Resized(wanted), EngineEvent::Frame { png: png_header(800, 600), ack: 4 }]);
    // Sans métadonnées et sans relevé : rien ne la prouve, rien ne part.
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let sent = c.command(&EngineCommand::Resize(wanted));
    answer(&mut c, &sent[0], json!({ "result": {} }));
    let unproven = bare(&mut c, 5);
    let done = settle(&mut c, &unproven.replies, error(NO_NODE, "refusé"));
    assert_eq!((done.events.len(), acked(&done.replies)), (0, vec![5]));
    // Taille retenue pendant une capture : annoncée seulement après sa confirmation.
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = up_to_shot(&mut c, 6);
    assert!(c.command(&EngineCommand::Resize(wanted)).is_empty());
    assert_eq!(c.take_events(), vec![]);
    let after = answer(&mut c, &shot_msg, shot(6));
    let metrics = after.replies.iter().find(|m| m["method"] == "Emulation.setDeviceMetricsOverride").expect("taille envoyée").clone();
    assert!(!after.events.iter().any(|e| matches!(e, EngineEvent::Resized(_))));
    answer(&mut c, &metrics, json!({ "result": {} }));
    let good = frame_with(&mut c, 7, &png_header(800, 600), json!({ "deviceWidth": 400, "deviceHeight": 300 }));
    let done = settle(&mut c, &good.replies, sized_survey(400, 300));
    assert!(matches!(done.events.first(), Some(EngineEvent::Resized(v)) if *v == wanted), "{:?}", done.events);
}

/// Constat 2 : une capture de relance n'annonce la nouvelle vue que si son image a été demandée
/// après la confirmation de la taille (et relevée à cette taille). Une confirmation reçue pendant
/// l'image de capture ne relance pas la diffusion : elle repart à la réponse de l'image.
#[test]
fn u23a03_capture_de_relance_annonce_la_vue_seulement_apres_confirmation() {
    let wanted = Viewport::clamped(400, 300, 200);
    for confirmed_first in [false, true] {
        let mut c = live_codec();
        c.command(&EngineCommand::Foreground(true));
        // Première image : `moving`, sa capture de relance commence.
        let first = view_frame(&mut c, 1);
        let done = settle(&mut c, &first.replies, sized_survey(800, 600));
        assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "capture de relance");
        let metrics = c.command(&EngineCommand::Resize(wanted));
        assert_eq!(methods(&metrics), vec!["Emulation.setDeviceMetricsOverride"]);
        if confirmed_first {
            assert_eq!(methods(&answer(&mut c, &metrics[0], json!({ "result": {} })).replies), vec!["Page.stopScreencast", "Page.startScreencast"]);
        }
        // La tentative en cours, d'avant la taille, est recommencée.
        let retry = answer(&mut c, &done.replies[0], sized_survey(800, 600)).replies;
        assert_eq!(methods(&retry), vec!["Runtime.evaluate"]);
        let shot_msg = answer(&mut c, &retry[0], sized_survey(400, 300)).replies;
        assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
        if !confirmed_first {
            let late = answer(&mut c, &metrics[0], json!({ "result": {} }));
            assert!(late.replies.is_empty(), "pas pendant l'image de capture : {:?}", methods(&late.replies));
        }
        let after = answer(&mut c, &shot_msg[0], json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } })).replies;
        let restarted = methods(&after).contains(&"Page.startScreencast");
        assert_eq!(restarted, !confirmed_first, "relancée à la réponse de l'image si elle a été retenue");
        let end = answer(&mut c, after.last().unwrap(), sized_survey(400, 300));
        if confirmed_first {
            assert!(matches!(&end.events[..], [EngineEvent::Resized(v), EngineEvent::Fields { ack: cdp::STILL_ACK, .. }, EngineEvent::Frame { ack: cdp::STILL_ACK, .. }] if *v == wanted), "{:?}", end.events);
        } else {
            assert!(end.events.is_empty(), "image demandée avant la confirmation : {:?}", end.events);
        }
    }
}

/// Constat 4 (RU23-R02) : les rejets atteignent le seuil pendant que le pilote est occupé (fin
/// d'une capture). La demande de relevé reste due et part dès que le pilote est libre ; seuls les
/// relevés lancés comptent pour la borne.
#[test]
fn u23a03_releve_du_aux_rejets_garde_quand_le_pilote_est_occupe() {
    let old = |c: &mut CdpCodec, ack: u32| frame_with(c, ack, &png_header(1024, 768), json!({ "deviceWidth": 1024, "deviceHeight": 768 }));
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = up_to_shot(&mut c, 1);
    let after = answer(&mut c, &shot_msg, shot(1)).replies;
    assert_eq!(methods(&after), vec!["Runtime.evaluate"], "second relevé de la capture");
    // Image de capture répondue : les rejets comptent, mais le pilote est occupé.
    for ack in 2..7 {
        assert_eq!(methods(&old(&mut c, ack).replies), vec!["Page.screencastFrameAck"], "occupé ({ack})");
    }
    let done = answer(&mut c, &after[0], page_survey(json!([]), 1.5e12, 0.0));
    assert!(matches!(captured(&done.events, 1), Some(Ok(_))));
    assert_eq!(methods(&done.replies), vec!["Runtime.evaluate"], "le relevé dû part dès la fin de la capture");
    let repaired = answer(&mut c, &done.replies[0], sized_survey(1024, 768));
    let metrics = repaired.replies.iter().find(|m| m["method"] == "Emulation.setDeviceMetricsOverride").expect("vue renvoyée").clone();
    answer(&mut c, &metrics, json!({ "result": {} }));
    // Second relevé de la série, puis plus aucun : la borne compte les relevés lancés.
    old(&mut c, 7);
    let second = old(&mut c, 8).replies;
    assert_eq!(methods(&second), vec!["Page.screencastFrameAck", "Runtime.evaluate"]);
    let repaired = answer(&mut c, &second[1], sized_survey(1024, 768));
    let metrics = repaired.replies.iter().find(|m| m["method"] == "Emulation.setDeviceMetricsOverride").expect("vue renvoyée").clone();
    answer(&mut c, &metrics, json!({ "result": {} }));
    for ack in 9..15 {
        assert_eq!(methods(&old(&mut c, ack).replies), vec!["Page.screencastFrameAck"], "borné ({ack})");
    }
}

/// Époque (RU23-R02) : un nouveau document est validé pendant qu'une image attend son relevé et
/// qu'une autre attend son tour. Aucune des deux n'est transmise, même si le relevé répond après
/// le chargement du nouveau document : elles sont accusées au moteur.
#[test]
fn u23a03_image_d_un_document_revolu_jamais_transmise() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let first = view_frame(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], json!({ "result": { "executionContextId": 5 } })).replies;
    assert!(view_frame(&mut c, 2).replies.is_empty(), "retenue");
    let navigated = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    let mut acks = acked(&navigated.replies);
    acks.sort_unstable();
    assert_eq!(acks, vec![1, 2]);
    assert!(page_event(&mut c, "Page.loadEventFired", json!({})).events.contains(&EngineEvent::Loaded));
    let late = answer(&mut c, &eval[0], sized_survey(800, 600));
    assert_eq!(shown(&late.events), Vec::<u32>::new(), "{:?}", late.events);
    assert!(acked(&late.replies).is_empty(), "déjà accusées");
    // L'image du nouveau document part.
    let fresh = view_frame(&mut c, 3);
    let done = settle(&mut c, &fresh.replies, sized_survey(800, 600));
    assert_eq!(shown(&done.events), vec![3]);
}

// ---------- U23-A03 : taille refusée parce que la file du moteur est pleine ----------

/// Double de processus dont la file refuse les tailles (`engine busy`) tant que `busy` > 0 ; il
/// compte les refus.
struct BusyProcess {
    events: tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
    busy: Arc<std::sync::atomic::AtomicUsize>,
    refused: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl RenderProcess for BusyProcess {
    fn send(&mut self, command: EngineCommand) -> std::result::Result<(), String> {
        use std::sync::atomic::Ordering;
        if matches!(command, EngineCommand::Resize(_)) && self.busy.load(Ordering::SeqCst) > 0 {
            self.busy.fetch_sub(1, Ordering::SeqCst);
            self.refused.fetch_add(1, Ordering::SeqCst);
            return Err("engine busy".into());
        }
        self.commands.lock().unwrap().push(command);
        Ok(())
    }
    async fn next_event(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }
    async fn shutdown(self: Box<Self>) {}
}

struct BusyEngine {
    launches: Mutex<Vec<Arc<Launch>>>,
    busy: Arc<std::sync::atomic::AtomicUsize>,
    refused: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl RenderEngine for BusyEngine {
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::full("double à file pleine")
    }
    async fn launch(&self, _spec: LaunchSpec) -> std::result::Result<Box<dyn RenderProcess>, String> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        self.launches.lock().unwrap().push(Arc::new(Launch { events: Mutex::new(Some(tx)), commands: commands.clone() }));
        Ok(Box::new(BusyProcess { events: rx, commands, busy: self.busy.clone(), refused: self.refused.clone() }))
    }
}

/// Constat « noir durable » (RU23-R02) : une taille refusée parce que la file du moteur est
/// pleine est renvoyée, la dernière seulement, jusqu'à ce que la file l'accepte (la file est
/// ordonnée et sûre : acceptée, elle sera appliquée) ; au-delà du délai, plus rien, et l'image
/// reste périmée. Délai réduit à 600 ms pour le test (en service : `RESIZE_RETRY_TIMEOUT`).
#[tokio::test]
async fn u23a03_taille_refusee_file_pleine_renvoyee_puis_bornee() {
    let bound = Duration::from_millis(600);
    use std::sync::atomic::{AtomicUsize, Ordering};
    let base = tempfile::tempdir().unwrap();
    let engine = Arc::new(BusyEngine { launches: Mutex::new(Vec::new()), busy: Arc::new(AtomicUsize::new(0)), refused: Arc::new(AtomicUsize::new(0)) });
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf()).with_resize_retry(bound);
    let link = VerifiedLink { url: PAGE.into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW_MS };
    let tab = host.open(OpenRequest { session: "a", link: &link, viewport: Viewport::clamped(800, 600, 100), now_ms: NOW_MS, servers: None }).await.unwrap();
    let launch = loop {
        if let Some(l) = engine.launches.lock().unwrap().first().cloned() {
            break l;
        }
        tokio::task::yield_now().await;
    };
    for event in [
        EngineEvent::Ready,
        EngineEvent::NavigationRequest { request: "r0".into(), url: PAGE.into(), main_frame: true, redirect: false },
        EngineEvent::Committed { url: PAGE.into() },
        EngineEvent::Loaded,
        EngineEvent::Frame { png: png_header(800, 600), ack: 1 },
    ] {
        launch.push(event);
    }
    wait_for(&tab, "en direct", |s| s.status == PreviewStatus::Live && s.frame.is_some()).await;
    let sizes = || launch.commands.lock().unwrap().iter().filter_map(|c| if let EngineCommand::Resize(v) = c { Some(*v) } else { None }).collect::<Vec<_>>();
    assert_eq!(sizes(), vec![Viewport::clamped(800, 600, 100)], "taille d'ouverture");
    // Deux tailles refusées, puis la file se libère : seule la dernière part, une fois.
    let (a, b) = (Viewport::clamped(700, 500, 100), Viewport::clamped(640, 480, 100));
    engine.busy.store(4, Ordering::SeqCst);
    tab.send(PreviewInput::Resize(a)).unwrap();
    tab.send(PreviewInput::Resize(b)).unwrap();
    let asked = tokio::time::Instant::now();
    wait_for(&tab, "taille b", |s| s.viewport == b).await;
    while sizes().len() < 2 {
        assert!(asked.elapsed() < crate::test_wait::PATIENCE, "renvoyée : {:?}", sizes());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(sizes(), vec![Viewport::clamped(800, 600, 100), b], "la dernière seulement");
    assert_eq!(engine.refused.load(Ordering::SeqCst), 4);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(sizes().len(), 2, "plus rien une fois acceptée");
    // File pleine pour de bon : renvois bornés dans le temps, puis plus rien.
    engine.busy.store(usize::MAX / 2, Ordering::SeqCst);
    tab.send(PreviewInput::Resize(a)).unwrap();
    tokio::time::sleep(bound + Duration::from_millis(400)).await;
    let refused = engine.refused.load(Ordering::SeqCst);
    assert!(refused > 4 + 1, "renvoyée : {refused}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(engine.refused.load(Ordering::SeqCst), refused, "bornée");
    let s = tab.snapshot();
    assert!(s.frame_is_stale && s.engine_error.is_some(), "l'image reste périmée, l'erreur visible");
    assert_eq!(sizes().len(), 2);
    tab.close().await;
}

// ---------- U23-A04 : constats de relecture RU23-R03 ----------

/// Une pompe sur un moteur simulé, au premier plan sur une page chargée (contexte 5 non encore
/// créé) : rend le tube côté moteur, les commandes, les événements et la tâche.
async fn live_pump(codec: CdpCodec) -> (
    Wire<tokio::io::ReadHalf<tokio::io::DuplexStream>, tokio::io::WriteHalf<tokio::io::DuplexStream>>,
    tokio::sync::mpsc::Sender<EngineCommand>,
    tokio::sync::mpsc::Receiver<EngineEvent>,
    tokio::task::JoinHandle<Result<(), String>>,
) {
    let (engine_side, inser_side) = tokio::io::duplex(1 << 20);
    let (reader, writer) = tokio::io::split(inser_side);
    let (er, ew) = tokio::io::split(engine_side);
    let mut wire = Wire { read: er, write: ew, framer: Framer::default(), buf: vec![0u8; 1 << 16], queue: Default::default() };
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
    let (ev_tx, ev_rx) = tokio::sync::mpsc::channel(256);
    let task = tokio::spawn(pump_with(reader, writer, codec, cmd_rx, ev_tx, Duration::from_secs(3)));
    let deny = wire.expect("Browser.setDownloadBehavior").await;
    wire.send(json!({ "id": deny["id"], "result": {} })).await;
    let create = wire.expect("Target.createTarget").await;
    wire.send(json!({ "id": create["id"], "result": { "targetId": "T1" } })).await;
    let attach = wire.expect("Target.attachToTarget").await;
    wire.send(json!({ "id": attach["id"], "result": { "sessionId": "S1" } })).await;
    for _ in 0..5 + PROOF_PROBES.len() {
        let m = wire.next(Duration::from_secs(5)).await.expect("réglage ou sonde");
        wire.send(json!({ "id": m["id"], "result": {} })).await;
    }
    wire.send(json!({ "method": "Page.frameNavigated", "sessionId": "S1", "params": { "frame": { "id": "T1", "loaderId": "L1", "url": PAGE } } })).await;
    wire.send(json!({ "method": "Page.loadEventFired", "sessionId": "S1", "params": {} })).await;
    cmd_tx.send(EngineCommand::Foreground(true)).await.unwrap();
    wire.expect("Page.startScreencast").await;
    (wire, cmd_tx, ev_rx, task)
}

/// Une image du flux de `width` × `height` px CSS, métadonnées comprises.
fn wire_frame(ack: u32, width: u32, height: u32) -> Value {
    json!({ "method": "Page.screencastFrame", "sessionId": "S1", "params": {
        "data": data_encoding::BASE64.encode(&png_header(width, height)), "sessionId": ack,
        "metadata": { "deviceWidth": width, "deviceHeight": height, "scrollOffsetX": 0, "scrollOffsetY": 0 } } })
}

/// La réponse `reply` au message `m`.
fn reply_to(m: &Value, mut reply: Value) -> Value {
    reply["id"] = m["id"].clone();
    reply
}

/// Attend l'événement `wanted` au plus `patience` ; rend le moment où il arrive.
async fn wait_event(events: &mut tokio::sync::mpsc::Receiver<EngineEvent>, patience: Duration, wanted: impl Fn(&EngineEvent) -> bool) -> Option<tokio::time::Instant> {
    let until = tokio::time::Instant::now() + patience;
    loop {
        let event = tokio::time::timeout_at(until, events.recv()).await.ok()??;
        if wanted(&event) {
            return Some(tokio::time::Instant::now());
        }
    }
}

/// Point 1 (RU23-R03), la pompe. Page immobile : une image écartée pendant une capture que rien
/// ne remplace ; l'image montrée est dite périmée une seconde plus tard, sans attendre la fin de la
/// capture (jusqu'à 5 s), ni celle des relances. Page animée : l'image écartée est remplacée juste
/// après l'image de capture ; rien n'est dit périmé.
#[tokio::test]
async fn u23a04_image_ecartee_dite_perimee_apres_une_seconde_page_animee_jamais() {
    let (mut wire, cmd_tx, mut events, task) = live_pump(CdpCodec::new(viewport())).await;
    // Première image : relevée, montrée ; `moving`, sa capture de relance commence.
    wire.send(wire_frame(1, 800, 600)).await;
    let world = wire.expect("Page.createIsolatedWorld").await;
    wire.send(reply_to(&world, json!({ "result": { "executionContextId": 5 } }))).await;
    let eval = wire.expect("Runtime.evaluate").await;
    wire.send(reply_to(&eval, sized_survey(800, 600))).await;
    let before = wire.expect("Runtime.evaluate").await;
    wire.send(reply_to(&before, sized_survey(800, 600))).await;
    let shot_msg = wire.expect("Page.captureScreenshot").await;
    // Page animée : une image écartée pendant l'image de capture, puis remplacée aussitôt après.
    wire.send(wire_frame(2, 800, 600)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    wire.send(reply_to(&shot_msg, json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } }))).await;
    let after = wire.expect("Runtime.evaluate").await;
    wire.send(wire_frame(3, 800, 600)).await;
    let survey3 = wire.expect("Runtime.evaluate").await;
    wire.send(reply_to(&after, sized_survey(800, 600))).await;
    wire.send(reply_to(&survey3, sized_survey(800, 600))).await;
    assert!(wait_event(&mut events, Duration::from_millis(1500), |e| *e == EngineEvent::Outdated).await.is_none(), "page animée : jamais périmée");
    // Page immobile : une capture demandée, une image écartée, l'image de capture ne répond pas.
    cmd_tx.send(EngineCommand::Capture { id: 9 }).await.unwrap();
    let before = wire.expect("Runtime.evaluate").await;
    wire.send(reply_to(&before, sized_survey(800, 600))).await;
    wire.expect("Page.captureScreenshot").await;
    let dropped = tokio::time::Instant::now();
    wire.send(wire_frame(4, 800, 600)).await;
    let said = wait_event(&mut events, Duration::from_secs(3), |e| *e == EngineEvent::Outdated).await.expect("dite périmée avant 3 s");
    assert!(said - dropped >= Duration::from_secs(1), "pas avant une seconde : {:?}", said - dropped);
    drop(cmd_tx);
    assert_eq!(task.await.unwrap(), Ok(()));
}

/// La nouvelle image peut encore attendre son relevé quand la capture vérifiée la remplace.
#[test]
fn u23a04_page_animee_sans_clignotement_pendant_le_releve() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot_msg = up_to_shot(&mut c, 7);
    view_frame(&mut c, 2);
    let after = answer(&mut c, &shot_msg, json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } })).replies;
    let fresh = view_frame(&mut c, 3);
    let end = answer(&mut c, after.last().unwrap(), sized_survey(800, 600));
    let shown3 = settle(&mut c, &fresh.replies, sized_survey(800, 600));
    assert!(!end.events.contains(&EngineEvent::Outdated) && !shown3.events.contains(&EngineEvent::Outdated));
    assert_eq!(shown(&shown3.events), vec![3]);
    assert_eq!(c.missed_deadline(), None, "remplacée");
}

/// Point 2 (RU23-R03) : une taille confirmée plus récente vide l'attente des précédentes ; la
/// diffusion repart et l'image de la nouvelle vue est montrée, même si la première taille n'est
/// jamais confirmée.
#[test]
fn u23a04_taille_confirmee_plus_recente_vide_les_precedentes() {
    let (a, b) = (Viewport::clamped(700, 500, 200), Viewport::clamped(400, 300, 200));
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let first = c.command(&EngineCommand::Resize(a));
    let second = c.command(&EngineCommand::Resize(b));
    assert_eq!(methods(&first), vec!["Emulation.setDeviceMetricsOverride"]);
    let confirmed = answer(&mut c, &second[0], json!({ "result": {} }));
    assert_eq!(methods(&confirmed.replies), vec!["Page.stopScreencast", "Page.startScreencast"], "la diffusion repart");
    let good = frame_with(&mut c, 3, &png_header(400, 300), json!({ "deviceWidth": 400, "deviceHeight": 300 }));
    let done = settle(&mut c, &good.replies, sized_survey(400, 300));
    assert!(matches!(done.events.first(), Some(EngineEvent::Resized(v)) if *v == b), "{:?}", done.events);
    assert_eq!(shown(&done.events), vec![3]);
    // La réponse tardive de la première ne change rien.
    let late = answer(&mut c, &first[0], json!({ "result": {} }));
    assert!(late.replies.is_empty() && late.events.is_empty(), "{late:?}");
}

/// Point 2 (RU23-R03), le pilote : une taille sans confirmation est renvoyée une fois, comme une
/// nouvelle demande ; sans confirmation de nouveau, elle n'est plus attendue et la diffusion
/// repart. Un délai d'une demande déjà remplacée ne fait rien.
#[test]
fn u23a04_taille_sans_confirmation_renvoyee_une_fois() {
    let wanted = Viewport::clamped(400, 300, 200);
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let sent = c.command(&EngineCommand::Resize(wanted));
    let first = sent[0]["id"].as_u64().unwrap();
    assert_eq!(c.size_unconfirmed(), Some(first));
    let resent = c.expire_size(first);
    assert_eq!(methods(&resent), vec!["Emulation.setDeviceMetricsOverride"], "renvoyée");
    let second = resent[0]["id"].as_u64().unwrap();
    assert_ne!(second, first, "nouvelle demande");
    assert_eq!(c.size_unconfirmed(), Some(second));
    assert!(c.expire_size(first).is_empty(), "délai d'une demande remplacée");
    let early = frame_with(&mut c, 2, &png_header(400, 300), json!({ "deviceWidth": 400, "deviceHeight": 300 }));
    assert_eq!(acked(&early.replies), vec![2], "toujours en attente");
    let given_up = c.expire_size(second);
    assert_eq!(methods(&given_up), vec!["Page.stopScreencast", "Page.startScreencast"], "plus attendue : la diffusion repart");
    assert_eq!(c.size_unconfirmed(), None);
    let good = frame_with(&mut c, 3, &png_header(400, 300), json!({ "deviceWidth": 400, "deviceHeight": 300 }));
    let done = settle(&mut c, &good.replies, sized_survey(400, 300));
    assert!(matches!(done.events.first(), Some(EngineEvent::Resized(v)) if *v == wanted), "{:?}", done.events);
    assert_eq!(shown(&done.events), vec![3]);
}

/// Point 2 (RU23-R03), la pompe : le délai de confirmation (5 s) est compté par la pompe ; la
/// taille est renvoyée une seule fois, puis la diffusion repart et l'image de la vue est montrée.
#[tokio::test]
async fn u23a04_pompe_taille_jamais_confirmee_renvoyee_puis_plus_attendue() {
    let wanted = Viewport::clamped(400, 300, 200);
    let (mut wire, cmd_tx, mut events, task) = live_pump(CdpCodec::new(viewport())).await;
    cmd_tx.send(EngineCommand::Resize(wanted)).await.unwrap();
    let asked = tokio::time::Instant::now();
    wire.expect("Emulation.setDeviceMetricsOverride").await;
    let again = wire.next(Duration::from_secs(8)).await.expect("renvoyée");
    assert_eq!(again["method"], "Emulation.setDeviceMetricsOverride");
    assert!(asked.elapsed() >= cdp::SIZE_CONFIRM_TIMEOUT, "pas avant le délai : {:?}", asked.elapsed());
    let stop = wire.next(Duration::from_secs(8)).await.expect("arrêt de la diffusion");
    assert_eq!(stop["method"], "Page.stopScreencast", "aucun autre renvoi");
    let start = wire.next(Duration::from_secs(8)).await.expect("la diffusion repart");
    assert_eq!(start["method"], "Page.startScreencast");
    assert!(asked.elapsed() >= cdp::SIZE_CONFIRM_TIMEOUT * 2);
    wire.send(wire_frame(1, 400, 300)).await;
    let world = wire.expect("Page.createIsolatedWorld").await;
    wire.send(reply_to(&world, json!({ "result": { "executionContextId": 5 } }))).await;
    let eval = wire.expect("Runtime.evaluate").await;
    wire.send(reply_to(&eval, sized_survey(400, 300))).await;
    assert!(wait_event(&mut events, Duration::from_secs(5), |e| *e == EngineEvent::Resized(wanted)).await.is_some(), "vue annoncée");
    assert!(wait_event(&mut events, Duration::from_secs(5), |e| matches!(e, EngineEvent::Frame { ack: 1, .. })).await.is_some(), "image montrée");
    drop(cmd_tx);
    assert_eq!(task.await.unwrap(), Ok(()));
}

/// Point 3 (RU23-R03) : page immobile, une seule image après la nouvelle taille, sans
/// métadonnées ; son relevé est refusé, ou expire. Rien ne la prouve : elle compte comme écartée,
/// et la récupération existante prend le relais (capture de relance, qui prouve la vue et la
/// montre).
#[test]
fn u23a04_image_unique_sans_preuve_comptee_comme_ecartee() {
    let wanted = Viewport::clamped(400, 300, 200);
    for expired in [false, true] {
        let mut c = live_codec();
        c.command(&EngineCommand::Foreground(true));
        let sent = c.command(&EngineCommand::Resize(wanted));
        answer(&mut c, &sent[0], json!({ "result": {} }));
        let bare = frame_with(&mut c, 5, &png_header(800, 600), json!({}));
        let done = if expired {
            let world = bare.replies.iter().find(|m| m["method"] == "Page.createIsolatedWorld").unwrap().clone();
            answer(&mut c, &world, json!({ "result": { "executionContextId": 5 } }));
            let seq = c.survey_in_flight().expect("relevé en cours");
            let replies = c.expire_survey(seq);
            cdp::Incoming { events: c.take_events(), replies, fatal: None }
        } else {
            settle(&mut c, &bare.replies, error(NO_NODE, "refusé"))
        };
        assert_eq!((shown(&done.events), acked(&done.replies)), (vec![], vec![5]), "expirée : {expired}");
        assert!(c.missed_deadline().is_some(), "comptée comme écartée (expirée : {expired})");
        assert!(c.capture_in_flight().is_some(), "capture de relance (expirée : {expired}) : {:?}", methods(&done.replies));
        // Le monde isolé a pu disparaître avec le relevé refusé : il est recréé d'abord.
        let mut first = done.replies.last().unwrap().clone();
        if first["method"] == "Page.createIsolatedWorld" {
            first = answer(&mut c, &first, json!({ "result": { "executionContextId": 6 } })).replies[0].clone();
        }
        let shot_msg = answer(&mut c, &first, sized_survey(400, 300)).replies;
        assert_eq!(methods(&shot_msg), vec!["Page.captureScreenshot"]);
        let png = png_header(800, 600);
        let after = answer(&mut c, &shot_msg[0], json!({ "result": { "data": data_encoding::BASE64.encode(&png) } })).replies;
        let end = answer(&mut c, after.last().unwrap(), sized_survey(400, 300));
        assert!(
            matches!(&end.events[..], [EngineEvent::Resized(v), EngineEvent::Fields { ack: cdp::STILL_ACK, .. }, EngineEvent::Frame { ack: cdp::STILL_ACK, png: p }] if *v == wanted && *p == png),
            "{:?}",
            end.events
        );
        assert_eq!(c.missed_deadline(), None, "remplacée par l'image vraiment montrée");
    }
}

/// Point 4 (RU23-R03) : le rendu plante, le canal reste ouvert. Les relances s'arrêtent, comme à
/// la mort du moteur : ni capture de relance, ni image dite périmée, ni relance espacée due.
#[test]
fn u23a04_rendu_plante_les_relances_s_arretent() {
    for (name, method, params) in [("cible", "Target.targetCrashed", json!({ "targetId": "T1" })), ("inspecteur", "Inspector.targetCrashed", json!({}))] {
        let mut c = live_codec();
        c.command(&EngineCommand::Foreground(true));
        let shot_msg = follow_up_to_shot(&mut c);
        view_frame(&mut c, 2);
        let crash = if method == "Target.targetCrashed" { c.incoming(&bytes(json!({ "method": method, "params": params }))) } else { page_event(&mut c, method, params) };
        assert!(crash.events.contains(&EngineEvent::RendererCrashed), "{name}");
        let done = fail_capture(&mut c, &shot_msg);
        assert!(c.capture_in_flight().is_none(), "{name} : aucune relance : {:?}", methods(&done.replies));
        assert!(done.replies.is_empty() && !done.events.contains(&EngineEvent::Outdated), "{name} : {done:?}");
        assert_eq!((c.relaunch_due(), c.missed_deadline()), (None, None), "{name}");
        // Une image en vol après le plantage ne relance rien non plus.
        let late = view_frame(&mut c, 3);
        assert!(c.capture_in_flight().is_none() && c.relaunch_due().is_none(), "{name} : {:?}", methods(&late.replies));
    }
}

/// Dès la fin de la capture qui a écarté l'image, le clic ne doit plus viser l'ancienne page.
#[test]
fn u23a05_premiere_capture_sans_remplacement() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot = follow_up_to_shot(&mut c);
    view_frame(&mut c, 2);
    let done = fail_capture(&mut c, &shot);
    assert!(done.events.contains(&EngineEvent::Outdated), "dès cette capture : {:?}", done.events);
    assert!(c.capture_in_flight().is_some(), "la récupération continue");
}

/// Une réponse d'une ancienne taille ne doit plus pouvoir figer l'onglet.
#[test]
fn u23a05_erreur_tardive_de_taille_remplacee() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let first = c.command(&EngineCommand::Resize(Viewport::clamped(700, 500, 200)));
    let second = c.command(&EngineCommand::Resize(Viewport::clamped(400, 300, 200)));
    answer(&mut c, &second[0], json!({ "result": {} }));
    let late = answer(&mut c, &first[0], error(NO_NODE, "trop tard"));
    assert!(late.events.is_empty() && late.replies.is_empty(), "{late:?}");
}

/// Le canal reste ouvert et livre encore le chargement et l'image en vol du rendu planté.
#[test]
fn u23a05_plantage_puis_reponses_en_vol() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot = follow_up_to_shot(&mut c);
    view_frame(&mut c, 2);
    assert!(c.command(&EngineCommand::Resize(viewport())).is_empty(), "taille retenue");
    page_event(&mut c, "Inspector.targetCrashed", json!({}));
    let late_load = page_event(&mut c, "Page.loadEventFired", json!({}));
    assert!(late_load.replies.is_empty() && late_load.events.is_empty(), "{late_load:?}");
    let late = view_frame(&mut c, 3);
    assert_eq!(acked(&late.replies), vec![3]);
    let done = answer(&mut c, &shot, error(NO_NODE, "trop tard"));
    assert!(done.replies.is_empty() && c.capture_in_flight().is_none(), "{done:?}");
    assert!(c.relaunch_due().is_none());
    let committed = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert_eq!(methods(&committed.replies), vec!["Emulation.setDeviceMetricsOverride"]);
    answer(&mut c, &committed.replies[0], json!({ "result": {} }));
    page_event(&mut c, "Page.loadEventFired", json!({}));
    let next = view_frame(&mut c, 4);
    let done = settle(&mut c, &next.replies, sized_survey(800, 600));
    assert_eq!(shown(&done.events), vec![4], "le nouveau document reprend");
}

/// Une image en cours de relevé peut encore être écartée. Elle ne solde rien à sa réception.
#[test]
fn u23a05_image_retenue_ne_remplace_pas_encore() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot = follow_up_to_shot(&mut c);
    view_frame(&mut c, 2);
    let after = answer(&mut c, &shot, error(NO_NODE, "refusé"));
    let invalid = frame_with(&mut c, 8, &png_header(16000, 12000), json!({}));
    settle(&mut c, &invalid.replies, sized_survey(800, 600));
    assert!(c.missed_deadline().is_some(), "l'onglet refuse cette image trop grande");
    let fresh = view_frame(&mut c, 3);
    assert!(c.missed_deadline().is_some(), "toujours en attente pendant le relevé");
    let done = settle(&mut c, &fresh.replies, sized_survey(800, 600));
    assert_eq!(shown(&done.events), vec![3]);
    assert!(c.missed_deadline().is_none());
    let done = fail_capture(&mut c, &after.replies[0]);
    assert!(!done.events.contains(&EngineEvent::Outdated));
}

/// La capture demandée, vérifiée et à la bonne taille, peut remplacer l'image sans clignotement.
#[test]
fn u23a05_capture_verifiee_remplace_sans_clignoter() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let shot = up_to_shot(&mut c, 7);
    view_frame(&mut c, 2);
    let after = answer(&mut c, &shot, json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } }));
    let done = answer(&mut c, &after.replies[0], sized_survey(800, 600));
    assert!(matches!(captured(&done.events, 7), Some(Ok(_))));
    assert_eq!(shown(&done.events), vec![cdp::STILL_ACK]);
    assert!(!done.events.contains(&EngineEvent::Outdated));
    assert!(c.capture_in_flight().is_none() && c.missed_deadline().is_none());
}

/// Le renvoi attend la fin de l'image de capture. Une nouvelle taille retenue le remplace
/// et a droit à son propre renvoi.
#[test]
fn u23a05_renvoi_de_taille_pendant_une_capture() {
    for changed in [false, true] {
        let mut c = live_codec();
        c.command(&EngineCommand::Foreground(true));
        let sent = c.command(&EngineCommand::Resize(viewport()));
        let shot = up_to_shot(&mut c, 7);
        let id = sent[0]["id"].as_u64().unwrap();
        assert!(c.expire_size(id).is_empty());
        assert!(answer(&mut c, &sent[0], error(NO_NODE, "trop tard")).events.is_empty());
        let wanted = if changed { Viewport::clamped(400, 300, 200) } else { viewport() };
        if changed {
            assert!(c.command(&EngineCommand::Resize(wanted)).is_empty());
        }
        let release = answer(&mut c, &shot, error(NO_NODE, "refusé"));
        let size = &release.replies[0];
        assert_eq!(size["method"], "Emulation.setDeviceMetricsOverride");
        assert_eq!(size["params"]["width"], wanted.width);
        let expired = c.expire_size(size["id"].as_u64().unwrap());
        if changed {
            assert_eq!(methods(&expired), vec!["Emulation.setDeviceMetricsOverride"]);
            let confirmed = answer(&mut c, &expired[0], json!({ "result": {} }));
            assert_eq!(relaunches(&confirmed.replies), 1);
        } else {
            assert_eq!(methods(&expired), vec!["Page.stopScreencast", "Page.startScreencast"]);
        }
        assert_eq!(c.size_unconfirmed(), None);
    }
}

// ---------- U23-A06 : récupération de la dernière image du document ----------

fn selectable_tab() -> TabState {
    let mut tab = tab_state();
    tab.allow_proof(true, false);
    bring_live(&mut tab);
    tab.event(EngineEvent::Frame { png: png_header(800, 600), ack: 1 });
    assert!(!tab.snapshot().frame_is_stale);
    tab
}

/// A et la suivante sont retenues avant la perte de B. Même un relevé valide de A arrive trop tard.
#[test]
fn u23a06_releve_anterieur_a_la_perte_puis_echec_de_la_capture() {
    let mut c = live_codec();
    let mut tab = selectable_tab();
    c.command(&EngineCommand::Foreground(true));
    let a = view_frame(&mut c, 2);
    assert!(view_frame(&mut c, 3).replies.is_empty());
    let shot = up_to_shot(&mut c, 7);
    let b = view_frame(&mut c, 4);
    let late = settle(&mut c, &a.replies, sized_survey(800, 600));
    let done = fail_capture(&mut c, &shot);
    assert!(matches!(captured(&done.events, 7), Some(Err(_))));
    for event in late.events.iter().chain(&done.events) {
        tab.event(event.clone());
    }
    assert_eq!(tab.input(PreviewInput::Pick { x: 10.0, y: 10.0 }), Err(InputRefusal::StaleFrame));
    assert!(late.events.is_empty() && done.events.contains(&EngineEvent::Outdated));
    let mut acks = acked(&b.replies);
    acks.extend(acked(&late.replies));
    acks.sort_unstable();
    assert_eq!(acks, vec![2, 3, 4]);
    assert!(c.capture_in_flight().is_some());
    let fresh = answer(&mut c, &done.replies[0], world());
    let end = finish_capture(&mut c, &fresh.replies[0]);
    for event in end.events {
        tab.event(event);
    }
    assert!(!tab.snapshot().frame_is_stale);
}

/// La notification doit déjà être partie quand l'attente est annulée, même si l'onglet
/// ne redevient visible qu'après l'échéance initiale.
#[tokio::test]
async fn u23a06_masquage_avant_le_delai_retour_apres() {
    let mut c = live_codec();
    let mut tab = selectable_tab();
    c.command(&EngineCommand::Foreground(true));
    let shot = follow_up_to_shot(&mut c);
    view_frame(&mut c, 2);
    let deadline = c.missed_deadline().unwrap();
    c.command(&EngineCommand::Foreground(false));
    let hidden = c.take_events();
    assert_eq!(c.missed_deadline(), None);
    let done = fail_capture(&mut c, &shot);
    assert!(c.capture_in_flight().is_none() && c.relaunch_due().is_none());
    assert!(!done.events.contains(&EngineEvent::Outdated));
    tokio::time::sleep_until(deadline).await;
    assert_eq!(methods(&c.command(&EngineCommand::Foreground(true))), vec!["Page.startScreencast"]);
    for event in &hidden {
        tab.event(event.clone());
    }
    assert_eq!(tab.input(PreviewInput::Pick { x: 10.0, y: 10.0 }), Err(InputRefusal::StaleFrame));
    assert_eq!(hidden, vec![EngineEvent::Outdated]);
    let first = view_frame(&mut c, 3);
    for event in settle(&mut c, &first.replies, sized_survey(800, 600)).events {
        tab.event(event);
    }
    assert!(!tab.snapshot().frame_is_stale);
}

#[test]
fn u23a06_taille_retenue_au_plantage_reappliquee_a_la_reprise() {
    let wanted = Viewport::clamped(556, 797, 200);
    for late in [true, false] {
        let mut c = live_codec();
        let mut tab = selectable_tab();
        c.command(&EngineCommand::Foreground(true));
        let shot = follow_up_to_shot(&mut c);
        let resize = tab.input(PreviewInput::Resize(wanted)).unwrap();
        assert!(c.command(&resize[0]).is_empty());
        for event in page_event(&mut c, "Inspector.targetCrashed", json!({})).events {
            tab.event(event);
        }
        if late {
            assert!(answer(&mut c, &shot, error(NO_NODE, "trop tard")).replies.is_empty());
        }
        let Resume::Commands(commands) = tab.resume().unwrap() else { panic!("canal encore ouvert") };
        let mut sent: Vec<_> = commands.iter().flat_map(|cmd| c.command(cmd)).collect();
        assert!(methods(&sent).contains(&"Page.navigate"));
        let committed = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
        sent.extend(committed.replies);
        for event in committed.events {
            tab.event(event);
        }
        let sizes: Vec<_> = sent.iter().filter(|m| m["method"] == "Emulation.setDeviceMetricsOverride").collect();
        assert_eq!(sizes.len(), 1, "taille à la reprise, réponse tardive : {late}");
        assert_eq!(sizes[0]["params"], json!({ "width": 556, "height": 797, "deviceScaleFactor": 2.0, "mobile": false }));
        assert!(answer(&mut c, sizes[0], json!({ "result": {} })).events.is_empty());
        for event in page_event(&mut c, "Page.loadEventFired", json!({})).events {
            tab.event(event);
        }
        assert!(tab.snapshot().frame_is_stale);
        let only = frame_with(&mut c, 5, &png_header(1112, 1594), json!({}));
        let done = settle(&mut c, &only.replies, sized_survey(556, 797));
        assert_eq!(done.events.first(), Some(&EngineEvent::Resized(wanted)));
        for event in done.events {
            tab.event(event);
        }
        assert!(!tab.snapshot().frame_is_stale);
        assert_eq!(tab.snapshot().frame.unwrap().width, 1112);
    }
}

#[test]
fn u23a06_rester_apres_la_seule_image_sans_releve() {
    let mut c = live_codec();
    let mut tab = selectable_tab();
    c.command(&EngineCommand::Foreground(true));
    let wanted = Viewport::clamped(400, 300, 200);
    let resize = tab.input(PreviewInput::Resize(wanted)).unwrap();
    let sent = c.command(&resize[0]);
    answer(&mut c, &sent[0], json!({ "result": {} }));
    let pause = page_event(&mut c, "Fetch.requestPaused", json!({
        "frameId": "T1", "requestId": "r", "request": { "url": "https://exemple.invalid/" }
    }));
    for event in pause.events {
        assert!(tab.event(event).is_empty());
    }
    let only = frame_with(&mut c, 5, &png_header(800, 600), json!({}));
    assert!(only.events.is_empty() && acked(&only.replies) == vec![5]);
    assert!(c.survey_in_flight().is_none() && c.capture_in_flight().is_none());
    assert_eq!(methods(&c.command(&EngineCommand::Fail("autre".into()))), vec!["Fetch.failRequest"]);
    let pending = tab.snapshot().pending.unwrap();
    let (commands, external) = tab.decide(pending.id, Decision::Stay).unwrap();
    assert!(external.is_none());
    let sent = c.command(&commands[0]);
    assert_eq!(methods(&sent), vec!["Fetch.failRequest", "Page.createIsolatedWorld"]);
    assert_eq!(sent[0]["params"]["requestId"], "r");
    assert!(tab.snapshot().frame_is_stale);
    let shot = settle(&mut c, &sent, sized_survey(400, 300));
    assert_eq!(methods(&shot.replies), vec!["Page.captureScreenshot"]);
    let after = answer(&mut c, &shot.replies[0], json!({ "result": { "data": data_encoding::BASE64.encode(&png_header(800, 600)) } }));
    let end = answer(&mut c, &after.replies[0], sized_survey(400, 300));
    assert_eq!(shown(&end.events), vec![cdp::STILL_ACK]);
    for event in end.events {
        tab.event(event);
    }
    assert!(!tab.snapshot().frame_is_stale);
    assert!(c.missed_deadline().is_none() && c.capture_in_flight().is_none());
}

/// Pendant la suspension aussi, le relevé d'une image antérieure ne solde pas une perte.
#[test]
fn u23a06_image_retenue_avant_la_navigation_suspendue() {
    let mut c = live_codec();
    c.command(&EngineCommand::Foreground(true));
    let sent = c.command(&EngineCommand::Resize(viewport()));
    answer(&mut c, &sent[0], json!({ "result": {} }));
    let first = view_frame(&mut c, 1);
    let eval = answer(&mut c, &first.replies[0], world());
    page_event(&mut c, "Fetch.requestPaused", json!({
        "frameId": "T1", "requestId": "r", "request": { "url": "https://exemple.invalid/" }
    }));
    let last = frame_with(&mut c, 2, &png_header(800, 600), json!({}));
    let late = answer(&mut c, &eval.replies[0], sized_survey(800, 600));
    assert!(late.events.is_empty(), "{:?}", late.events);
    let mut acks = acked(&last.replies);
    acks.extend(acked(&late.replies));
    acks.sort_unstable();
    assert_eq!(acks, vec![1, 2]);
    assert_eq!(methods(&c.command(&EngineCommand::Fail("r".into()))), vec!["Fetch.failRequest", "Runtime.evaluate"]);
}

// ---------- DEV-INS-307 ----------

fn read_page(c: &mut CdpCodec, id: u64) -> (Vec<Value>, Vec<EngineEvent>) {
    let sent = c.command(&EngineCommand::Agent { id, op: agent::AgentOp::Read { from: 0 }, leave: Leave::default() });
    (sent, c.take_events())
}

/// Trace du vrai moteur : un lien `download` ne dit sa fin que par `Page.downloadWillBegin` ; une
/// réponse 204, que par l'abandon de sa requête. Sans les lire, l'onglet restait en « Chargement ».
#[test]
fn dev_ins_307_une_navigation_sans_page_se_termine() {
    let mut c = live_codec();
    let follow = |c: &mut CdpCodec, request: &str, network: &str| {
        page_event(c, "Fetch.requestPaused", json!({ "requestId": request, "frameId": "T1", "request": { "url": PAGE } }));
        c.command(&EngineCommand::Continue(request.into()));
        page_event(c, "Network.requestWillBeSent", json!({ "requestId": network, "loaderId": network, "frameId": "T1", "type": "Document",
            "wallTime": NOW_S, "timestamp": 1.0, "request": { "url": PAGE, "method": "GET" } }));
    };
    let answered = |c: &mut CdpCodec, network: &str, status: u16| {
        page_event(c, "Network.responseReceived", json!({ "requestId": network, "timestamp": 1.0, "response": { "status": status } }));
    };
    let no_page = |answered: bool| EngineEvent::NoPage { answered, kept: true };
    let dropped = |c: &mut CdpCodec, network: &str| {
        page_event(c, "Network.loadingFailed", json!({ "requestId": network, "timestamp": 1.1, "errorText": "net::ERR_ABORTED", "canceled": true })).events
    };
    let refused = || EngineEvent::DownloadRefused { name: "rapport.csv".into() };
    let download = |c: &mut CdpCodec, frame: &str, url: &str| {
        let mut events = page_event(c, "Page.downloadWillBegin", json!({ "frameId": frame, "guid": "g", "url": url, "suggestedFilename": "rapport.csv" })).events;
        assert!(!events.contains(&refused()), "annoncé avant que le moteur ne l'annule");
        events.extend(page_event(c, "Page.downloadProgress", json!({ "guid": "g", "state": "inProgress" })).events);
        events.extend(page_event(c, "Page.downloadProgress", json!({ "guid": "g", "state": "canceled" })).events);
        events
    };

    follow(&mut c, "R1", "N1");
    assert_eq!(read_page(&mut c, 1).1, [EngineEvent::AgentDone { id: 1, result: Err(agent::AgentError::Loading) }]);
    answered(&mut c, "N1", 200);
    assert_eq!(download(&mut c, "T1", "https://exemple.test/autre.csv"), [refused()]);
    assert_eq!(download(&mut c, "T1", PAGE), [no_page(true), refused()]);
    assert_eq!(methods(&read_page(&mut c, 2).0), ["Accessibility.getFullAXTree"], "la page répond de nouveau");
    assert!(dropped(&mut c, "N1").is_empty(), "une fin, dite une fois");

    // Une redirection garde l'identifiant mais change l'adresse et attend sa propre réponse.
    follow(&mut c, "R7", "N7");
    answered(&mut c, "N7", 302);
    let redirected = format!("{PAGE}rapport.csv");
    will_send(&mut c, "N7", "N7", "T1", "Document", "GET", &redirected, 2.0);
    assert_eq!(download(&mut c, "T1", &redirected), [refused()]);
    answered(&mut c, "N7", 200);
    assert_eq!(download(&mut c, "T1", PAGE), [refused()]);
    assert_eq!(download(&mut c, "F9", &redirected), [refused()]);
    assert_eq!(download(&mut c, "T1", &format!("{redirected}?v=2#section")), [refused()]);
    assert_eq!(download(&mut c, "T1", &format!("{redirected}#section")), [no_page(true), refused()]);
    assert!(dropped(&mut c, "N7").is_empty());

    // Un cadre propose un fichier : la page, elle, ne naviguait pas.
    assert_eq!(download(&mut c, "F9", PAGE), [refused()]);

    follow(&mut c, "R2", "N2");
    assert_eq!(download(&mut c, "T1", PAGE), [refused()], "ancien téléchargement avant la nouvelle réponse");
    assert!(dropped(&mut c, "N1").is_empty(), "une autre requête");
    answered(&mut c, "N2", 204);
    assert_eq!(dropped(&mut c, "N2"), [no_page(true)]);
    // Annulée sans réponse : le serveur n'a rien dit, et l'agent ne l'entendra pas dire.
    follow(&mut c, "R5", "N5");
    answered(&mut c, "N1", 200);
    assert_eq!(dropped(&mut c, "N5"), [no_page(false)]);

    // Remplacée par une adresse demandée ici : c'est elle qu'on attend.
    follow(&mut c, "R3", "N3");
    let go = c.command(&EngineCommand::Navigate(PAGE.into()));
    assert!(dropped(&mut c, "N3").is_empty() && download(&mut c, "T1", PAGE) == [refused()]);
    // Et si elle ne rend aucune page, la réponse du moteur suffit.
    follow(&mut c, "R4", "N4");
    let aborted = |loader: &str| json!({ "result": { "frameId": "T1", "loaderId": loader, "errorText": "net::ERR_ABORTED" } });
    assert!(answer(&mut c, &go[0], aborted("N3")).events.is_empty(), "la réponse d'une navigation remplacée ne termine pas la suivante");
    assert_eq!(read_page(&mut c, 3).1, [EngineEvent::AgentDone { id: 3, result: Err(agent::AgentError::Loading) }], "elle court encore");
    let (old, new) = (c.command(&EngineCommand::Navigate(PAGE.into())), c.command(&EngineCommand::Navigate(PAGE.into())));
    follow(&mut c, "R6", "N4");
    assert!(answer(&mut c, &old[0], aborted("N4")).events.is_empty(), "ni celle d'une commande plus ancienne");
    let ended = answer(&mut c, &new[0], aborted("N4")).events;
    assert_eq!(ended.first(), Some(&no_page(false)));
    assert!(dropped(&mut c, "N4").is_empty());

    // La limite des diagnostics ne doit pas faire perdre la navigation ni son adresse.
    for i in 0..MAX_TRACKED_REQUESTS {
        will_send(&mut c, &format!("F{i}"), "L1", "T1", "Fetch", "GET", PAGE, 1.0);
    }
    assert_eq!(c.tracked_requests(), MAX_TRACKED_REQUESTS);
    follow(&mut c, "R8", "N8");
    answered(&mut c, "N8", 200);
    assert_eq!(download(&mut c, "T1", &redirected), [refused()]);
    assert_eq!(download(&mut c, "T1", PAGE), [no_page(true), refused()]);
    assert_eq!(c.tracked_requests(), MAX_TRACKED_REQUESTS);

    // Sans le domaine Network, le téléchargement seul dit la fin de la navigation admise.
    let (mut c, _, _) = codec_with(|m| if m == "Network.enable" { error(NO_NODE, "refusé") } else { json!({ "result": {} }) });
    loaded(&mut c, "L1", PAGE);
    page_event(&mut c, "Fetch.requestPaused", json!({ "requestId": "R9", "frameId": "T1", "request": { "url": PAGE } }));
    assert_eq!(download(&mut c, "T1", PAGE), [refused()]);
    c.command(&EngineCommand::Continue("R9".into()));
    assert_eq!(download(&mut c, "F9", PAGE), [refused()]);
    assert_eq!(download(&mut c, "T1", PAGE), [no_page(false), refused()]);
    assert_eq!(download(&mut c, "T1", PAGE), [refused()]);
}

/// Les évènements de pointeur par leur genre, les autres messages par leur méthode.
fn gestures(messages: &[Value]) -> Vec<&str> {
    messages.iter().map(|m| if m["method"] == "Input.dispatchMouseEvent" { m["params"]["type"].as_str().unwrap() } else { m["method"].as_str().unwrap() }).collect()
}

fn press_at(x: f32, y: f32) -> EngineCommand {
    EngineCommand::Click { x, y, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }
}

/// Vrai moteur, échelle 2 : un clic en (286, 16) pendant `Page.captureScreenshot` arrivait en
/// (143, 8), sur un autre élément. Les entrées attendent la fin de l'image, dans leur ordre.
#[test]
fn dev_ins_307_un_geste_attend_la_fin_de_l_image() {
    let mut c = live_codec();
    let image = up_to_shot(&mut c, 1);
    let scroll = EngineCommand::Agent { id: 4, op: agent::AgentOp::Scroll { dy: 10.0 }, leave: Leave::default() };
    for command in [
        EngineCommand::Move { x: 1.0, y: 1.0 }, EngineCommand::Move { x: 2.0, y: 2.0 }, press_at(286.0, 16.0), EngineCommand::QueryFocus,
        EngineCommand::Text("a".into()), scroll,
    ] {
        assert!(c.command(&command).is_empty(), "{command:?} n'attend pas l'image");
    }
    let sent = answer(&mut c, &image, shot(1)).replies;
    assert_eq!(gestures(&sent), ["Runtime.evaluate", "mouseMoved", "mousePressed", "mouseReleased", "Input.insertText", "mouseWheel"]);
    assert_eq!(sent[1]["params"]["x"], 2.0, "seul le dernier survol compte");
    // Sans image, tout part aussitôt, et une frappe n'attend jamais une image pour rien.
    assert_eq!(gestures(&c.command(&press_at(1.0, 1.0))), ["mousePressed", "mouseReleased"]);
    let mut c = live_codec();
    up_to_shot(&mut c, 1);
    assert_eq!(gestures(&c.command(&EngineCommand::Text("a".into()))), ["Input.insertText"]);
}

/// L'inverse : une molette encore en route quand l'image commençait se trompait aussi de zone.
#[test]
fn dev_ins_307_une_image_attend_la_livraison_des_gestes() {
    let mut c = live_codec();
    let wheel = c.command(&EngineCommand::Scroll { x: 286.0, y: 300.0, dx: 0.0, dy: 100.0 });
    let world_asked = c.command(&EngineCommand::Capture { id: 1 });
    let before = answer(&mut c, &world_asked[0], world()).replies;
    assert!(answer(&mut c, &before[0], page_survey(json!([]), 1.5e12, 0.0)).replies.is_empty(), "la molette n'est pas livrée");
    // Un clic de plus ne repousse pas l'image : il passe après elle.
    assert!(c.command(&press_at(1.0, 1.0)).is_empty());
    let image = answer(&mut c, &wheel[0], json!({ "result": {} })).replies;
    assert_eq!(gestures(&image), ["Page.captureScreenshot"]);
    assert_eq!(gestures(&answer(&mut c, &image[0], shot(1)).replies), ["Runtime.evaluate", "mousePressed", "mouseReleased"]);

    // L'agent cherche son point : l'image attend aussi.
    let mut c = live_codec();
    let (tree, _) = read_page(&mut c, 1);
    answer(&mut c, &tree[0], json!({ "result": { "nodes": [
        { "nodeId": "1", "role": { "value": "RootWebArea" }, "name": { "value": "" }, "backendDOMNodeId": 1, "childIds": ["2"] },
        { "nodeId": "2", "role": { "value": "button" }, "name": { "value": "Valider" }, "backendDOMNodeId": 13, "childIds": [] }] } }));
    let aim = c.command(&EngineCommand::Agent { id: 2, op: agent::AgentOp::Click { target: 1 }, leave: Leave::default() });
    let resolve = answer(&mut c, &aim[0], world()).replies;
    let before = c.command(&EngineCommand::Capture { id: 2 });
    assert!(answer(&mut c, &before[0], page_survey(json!([]), 1.5e12, 0.0)).replies.is_empty());
    let locate = answer(&mut c, &resolve[0], json!({ "result": { "object": { "objectId": "o" } } })).replies;
    let click = answer(&mut c, &locate[0], json!({ "result": { "result": { "type": "object", "value": { "x": 286.0, "y": 16.5, "area": [242, 8, 86, 17] } } } })).replies;
    assert_eq!(gestures(&click), ["mouseMoved", "mousePressed", "mouseReleased"]);
    let last = click.iter().map(|m| answer(&mut c, m, json!({ "result": {} }))).last().unwrap();
    assert!(gestures(&last.replies).contains(&"Page.captureScreenshot"));
    assert!(matches!(last.events[..], [EngineEvent::AgentDone { id: 2, result: Ok(_) }]), "{:?}", last.events);
}

/// Une image que le moteur ne rend jamais garde son agrandissement : il est retiré avant le geste.
/// Un document neuf, lui, ne reçoit rien de ce qui visait l'ancien.
#[test]
fn dev_ins_307_un_geste_retenu_ne_se_trompe_ni_de_taille_ni_de_page() {
    let mut c = live_codec();
    up_to_shot(&mut c, 1);
    c.command(&press_at(286.0, 16.0));
    let seq = c.capture_in_flight().unwrap();
    let sent = c.expire_capture(seq);
    assert_eq!(gestures(&sent), ["Emulation.clearDeviceMetricsOverride", "Emulation.setDeviceMetricsOverride", "mousePressed", "mouseReleased"]);
    assert_eq!(sent[1]["params"], json!({ "width": 800, "height": 600, "deviceScaleFactor": 2.0, "mobile": false }));
    assert_eq!(gestures(&c.command(&press_at(1.0, 1.0))), ["mousePressed", "mouseReleased"], "une fois");

    let mut c = live_codec();
    up_to_shot(&mut c, 1);
    c.command(&press_at(286.0, 16.0));
    assert!(c.command(&EngineCommand::Agent { id: 3, op: agent::AgentOp::Scroll { dy: 10.0 }, leave: Leave::default() }).is_empty());
    let next = page_event(&mut c, "Page.frameNavigated", json!({ "frame": { "id": "T1", "loaderId": "L2", "url": PAGE } }));
    assert!(next.events.contains(&EngineEvent::AgentDone { id: 3, result: Err(agent::AgentError::Moved) }), "{:?}", next.events);
    assert!(!gestures(&next.replies).iter().any(|g| g.starts_with("mouse")), "{:?}", next.replies);
}

/// L'utilisateur prend la main, même un instant : aucun geste de l'agent demandé avant ne part.
#[test]
fn dev_ins_307_aucun_geste_de_l_agent_ne_part_apres_la_reprise_en_main() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let refused = |id: u64| EngineEvent::AgentDone { id, result: Err(agent::AgentError::UserHasControl) };
    let hold = Arc::new(AtomicU64::new(0));
    let ask = |id: u64, op: agent::AgentOp| EngineCommand::Agent { id, op, leave: Leave::of(&hold).unwrap() };
    let take_and_return = || {
        hold.fetch_add(1, Ordering::SeqCst);
        assert!(Leave::of(&hold).is_none(), "pas de geste neuf pendant ce temps");
        hold.fetch_add(1, Ordering::SeqCst);
    };

    // Retenu par une image. Le clic de l'utilisateur, derrière, part.
    let mut c = live_codec();
    let image = up_to_shot(&mut c, 1);
    c.command(&ask(1, agent::AgentOp::Scroll { dy: 10.0 }));
    c.command(&press_at(5.0, 5.0));
    take_and_return();
    let done = answer(&mut c, &image, shot(1));
    assert_eq!(gestures(&done.replies), ["Runtime.evaluate", "mousePressed", "mouseReleased"]);
    assert_eq!(done.events, [refused(1)]);

    // En train de viser : ni la recherche suivante, ni le clic, ni la frappe.
    let found = |c: &mut CdpCodec, id: u64, op: agent::AgentOp| {
        let (tree, _) = read_page(c, 90);
        answer(c, &tree[0], json!({ "result": { "nodes": [
            { "nodeId": "1", "role": { "value": "RootWebArea" }, "name": { "value": "" }, "backendDOMNodeId": 1, "childIds": ["2"] },
            { "nodeId": "2", "role": { "value": "button" }, "name": { "value": "Valider" }, "backendDOMNodeId": 13, "childIds": [] }] } }));
        let aim = c.command(&ask(id, op));
        let resolve = answer(c, &aim[0], world()).replies;
        answer(c, &resolve[0], json!({ "result": { "object": { "objectId": "o" } } })).replies
    };
    let value = |value: Value| json!({ "result": { "result": { "type": "object", "value": value } } });
    let point = || value(json!({ "x": 28.0, "y": 16.5, "area": [24, 8, 86, 17] }));
    let typed = || agent::AgentOp::Type { target: 1, text: "Belgique".into() };
    let mut c = live_codec();
    let locate = found(&mut c, 2, agent::AgentOp::Click { target: 1 });
    take_and_return();
    let done = answer(&mut c, &locate[0], point());
    assert_eq!((gestures(&done.replies), &done.events[..]), (vec![], &[refused(2)][..]));
    let mut c = live_codec();
    let locate = found(&mut c, 3, typed());
    take_and_return();
    let done = answer(&mut c, &locate[0], value(json!({ "ready": true, "area": [24, 8, 86, 17] })));
    assert_eq!((gestures(&done.replies), &done.events[..]), (vec![], &[refused(3)][..]));
    // Une option de liste est choisie par la recherche même : c'est fait, et c'est dit.
    let mut c = live_codec();
    let locate = found(&mut c, 4, typed());
    take_and_return();
    let done = answer(&mut c, &locate[0], value(json!({ "chosen": true, "area": [24, 8, 86, 17] })));
    assert!(matches!(done.events[..], [EngineEvent::AgentDone { id: 4, result: Ok(_) }]), "{:?}", done.events);
}

/// La taille ou l'adresse change sous un geste retenu : ses coordonnées ne valent plus rien. Il est
/// abandonné, avec les frappes qui le suivaient, et c'est dit. Le geste d'après, lui, part.
#[test]
fn dev_ins_307_un_geste_retenu_est_abandonne_si_la_page_change_sous_lui() {
    let moved = |id: u64| EngineEvent::AgentDone { id, result: Err(agent::AgentError::Moved) };
    let dropped = EngineEvent::InputDropped(InputRefusal::Moved);
    let resize = EngineCommand::Resize(Viewport::clamped(500, 700, 200));
    let hold = |c: &mut CdpCodec| {
        let image = up_to_shot(c, 1);
        for command in [press_at(286.0, 16.0), EngineCommand::QueryFocus, EngineCommand::Text("a".into()), EngineCommand::Agent { id: 7, op: agent::AgentOp::Scroll { dy: 1.0 }, leave: Leave::default() }] {
            assert!(c.command(&command).is_empty());
        }
        image
    };
    let mut c = live_codec();
    let image = hold(&mut c);
    c.command(&resize);
    assert_eq!(c.take_events(), [moved(7), dropped.clone()], "dit une fois, tout de suite");
    assert!(c.command(&press_at(10.0, 10.0)).is_empty(), "visé sur la nouvelle taille, il attend");
    let sent = answer(&mut c, &image, shot(1)).replies;
    let sent = gestures(&sent);
    assert_eq!(sent.iter().filter(|g| g.starts_with("mouse") || **g == "Input.insertText").count(), 2, "{sent:?}");
    assert!(sent.iter().position(|g| *g == "Emulation.setDeviceMetricsOverride") < sent.iter().position(|g| *g == "mousePressed"), "{sent:?}");

    let mut c = live_codec();
    hold(&mut c);
    let next = page_event(&mut c, "Page.navigatedWithinDocument", json!({ "frameId": "T1", "url": format!("{PAGE}#b") }));
    assert!(next.events.contains(&moved(7)) && next.events.contains(&dropped), "{:?}", next.events);
    // Un survol seul n'avait aucun effet : rien à dire.
    let mut c = live_codec();
    up_to_shot(&mut c, 1);
    c.command(&EngineCommand::Move { x: 1.0, y: 1.0 });
    c.command(&resize);
    assert!(c.take_events().is_empty());

    // Le point que l'agent vient de mesurer ne vaut plus à la nouvelle taille.
    let mut c = live_codec();
    let (tree, _) = read_page(&mut c, 1);
    answer(&mut c, &tree[0], json!({ "result": { "nodes": [
        { "nodeId": "1", "role": { "value": "RootWebArea" }, "name": { "value": "" }, "backendDOMNodeId": 1, "childIds": ["2"] },
        { "nodeId": "2", "role": { "value": "button" }, "name": { "value": "Valider" }, "backendDOMNodeId": 13, "childIds": [] }] } }));
    let aim = c.command(&EngineCommand::Agent { id: 8, op: agent::AgentOp::Click { target: 1 }, leave: Leave::default() });
    let resolve = answer(&mut c, &aim[0], world()).replies;
    let locate = answer(&mut c, &resolve[0], json!({ "result": { "object": { "objectId": "o" } } })).replies;
    c.command(&resize);
    let done = answer(&mut c, &locate[0], json!({ "result": { "result": { "type": "object", "value": { "x": 28.0, "y": 16.5, "area": [24, 8, 86, 17] } } } }));
    assert_eq!((gestures(&done.replies), &done.events[..]), (vec![], &[moved(8)][..]));
}

/// L'expiration d'une image n'acquitte pas la molette encore en vol : l'image suivante l'attend aussi.
#[test]
fn dev_ins_307_l_expiration_d_une_image_n_acquitte_aucun_geste() {
    let mut c = live_codec();
    let wheel = c.command(&EngineCommand::Scroll { x: 286.0, y: 300.0, dx: 0.0, dy: 100.0 });
    let asked = c.command(&EngineCommand::Capture { id: 1 });
    let before = answer(&mut c, &asked[0], world()).replies;
    assert!(answer(&mut c, &before[0], page_survey(json!([]), 1.5e12, 0.0)).replies.is_empty());
    let seq = c.capture_in_flight().unwrap();
    c.expire_capture(seq);
    let asked = c.command(&EngineCommand::Capture { id: 2 });
    let second = answer(&mut c, &asked[0], page_survey(json!([]), 1.5e12, 0.0)).replies;
    assert!(second.is_empty(), "la molette n'est toujours pas livrée : {:?}", methods(&second));
    assert_eq!(gestures(&answer(&mut c, &wheel[0], json!({ "result": {} })).replies), ["Page.captureScreenshot"]);
}

/// Une rafale pendant une image lente ne noie pas le moteur. Un défilement au même endroit s'ajoute au
/// précédent ; au-delà de la file, la suite est refusée et c'est dit.
#[test]
fn dev_ins_307_une_rafale_retenue_reste_bornee() {
    let scroll = |x: f32| EngineCommand::Scroll { x, y: 300.0, dx: 0.0, dy: 2.0 };
    let mut c = live_codec();
    let image = up_to_shot(&mut c, 1);
    for _ in 0..600 {
        assert!(c.command(&scroll(5.0)).is_empty());
    }
    let sent = answer(&mut c, &image, shot(1));
    let wheels: Vec<&Value> = sent.replies.iter().filter(|m| m["params"]["type"] == "mouseWheel").collect();
    assert_eq!((wheels.len(), wheels[0]["params"]["deltaY"].as_f64()), (1, Some(1200.0)));

    let mut c = live_codec();
    let image = up_to_shot(&mut c, 1);
    for n in 0..600 {
        c.command(&scroll(n as f32));
    }
    assert!(c.command(&EngineCommand::Text("a".into())).is_empty());
    assert!(c.take_events().iter().all(|e| *e == EngineEvent::InputDropped(InputRefusal::Busy)));
    let sent = answer(&mut c, &image, shot(1));
    assert!(sent.fatal.is_none(), "{:?}", sent.fatal);
    assert!(sent.replies.len() < 100 && !gestures(&sent.replies).contains(&"Input.insertText"), "{}", sent.replies.len());
}
