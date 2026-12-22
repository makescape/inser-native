//! US90 · formes JSON de l'origine d'un message (`messageOriginProtocol` 1), d'après le reçu
//! AM90-A01 : requêtes, annonce, `Entry.origin`, et la file persistée d'inser.

use serde_json::json;

use super::*;
use crate::compose::queue::QueuedMessage;

fn x() -> MessageOrigin {
    MessageOrigin::new("Claude Desktop", "r_7f3c").unwrap()
}

// Sans origine, chaque requête est, octet pour octet, celle d'avant US90 (même ordre de champs).
#[test]
fn sans_origine_les_requetes_sont_celles_d_avant() {
    let start = StartCall {
        consigne: "Bonjour".into(), attachments: vec![], model: None, effort: None, fast: None, task_id: "desk-1".into(),
        repo: "/r".into(), engine: "claude".into(), account: None, instance: None, placement: Placement::Worktree,
        permission_mode: PermissionMode::Auto, workers: None, system: None, system_digest: None, origin: None,
        attended: None,
    };
    assert_eq!(
        serde_json::to_string(&start).unwrap(),
        r#"{"consigne":"Bonjour","attachments":[],"taskId":"desk-1","repo":"/r","engine":"claude","placement":"worktree","permissionMode":"auto"}"#
    );
    let turn = TurnFields { consigne: "Suite".into(), ..TurnFields::default() };
    let send = SendCall { turn: turn.clone(), idempotency_key: Some("k".into()), task_id: "desk-1".into(), ..SendCall::default() };
    assert_eq!(serde_json::to_string(&send).unwrap(), r#"{"consigne":"Suite","attachments":[],"idempotencyKey":"k","taskId":"desk-1"}"#);
    let resume = ResumeCall { turn, task_id: "desk-1".into(), engine: "codex".into(), ..ResumeCall::default() };
    assert_eq!(serde_json::to_string(&resume).unwrap(), r#"{"consigne":"Suite","attachments":[],"taskId":"desk-1","engine":"codex"}"#);
    let steer = SteerTurn { task_id: "desk-1".into(), expected_turn: 3, text: "Garde".into(), origin: None };
    assert_eq!(serde_json::to_string(&steer).unwrap(), r#"{"taskId":"desk-1","expectedTurn":3,"text":"Garde"}"#);
}

// Avec origine : la forme exacte du candidat, `{ client, request }`, sur les quatre méthodes.
#[test]
fn avec_origine_la_forme_du_candidat() {
    let wire = json!({ "client": "Claude Desktop", "request": "r_7f3c" });
    let turn = TurnFields { consigne: "Suite".into(), origin: Some(x()), ..TurnFields::default() };
    let send = SendCall { turn: turn.clone(), task_id: "desk-1".into(), ..SendCall::default() };
    assert_eq!(serde_json::to_value(&send).unwrap()["origin"], wire);
    let resume = ResumeCall { turn, task_id: "desk-1".into(), engine: "codex".into(), ..ResumeCall::default() };
    assert_eq!(serde_json::to_value(&resume).unwrap()["origin"], wire);
    let steer = SteerTurn { task_id: "desk-1".into(), expected_turn: 3, text: "Garde".into(), origin: Some(x()) };
    assert_eq!(serde_json::to_value(&steer).unwrap(), json!({ "taskId": "desk-1", "expectedTurn": 3, "text": "Garde", "origin": wire }));
}

// `attended` (une personne répond aux cartes) ne part que s'il est dit, sur les trois méthodes
// de tour. Absent, chaque requête reste celle d'avant (test précédent). Un harness plus ancien
// l'ignore : Kernel 0.0.2 lit ces paramètres sans `deny_unknown_fields`, Bash champ par champ.
#[test]
fn attended_seulement_s_il_est_dit() {
    let turn = TurnFields { consigne: "Suite".into(), attended: Some(true), ..TurnFields::default() };
    let send = SendCall { turn: turn.clone(), task_id: "desk-1".into(), ..SendCall::default() };
    assert_eq!(serde_json::to_string(&send).unwrap(), r#"{"consigne":"Suite","attachments":[],"attended":true,"taskId":"desk-1"}"#);
    let resume = ResumeCall { turn, task_id: "desk-1".into(), engine: "codex".into(), ..ResumeCall::default() };
    assert_eq!(serde_json::to_value(&resume).unwrap()["attended"], json!(true));
    let start = StartCall {
        consigne: "Bonjour".into(), attachments: vec![], model: None, effort: None, fast: None, task_id: "desk-1".into(),
        repo: "/r".into(), engine: "claude".into(), account: None, instance: None, placement: Placement::Worktree,
        permission_mode: PermissionMode::Auto, workers: None, system: None, system_digest: None, origin: None,
        attended: Some(true),
    };
    assert_eq!(serde_json::to_value(&start).unwrap()["attended"], json!(true));
}

// Les bornes de l'hôte avant l'envoi : 1 à 64 caractères Unicode sans contrôle, rien de tronqué.
#[test]
fn une_origine_respecte_les_bornes_de_l_hote() {
    assert!(MessageOrigin::new(&"é".repeat(64), &"𝄞".repeat(64)).is_some());
    for (client, request) in [("", "r"), ("X", ""), (&*"é".repeat(65), "r"), ("a\nb", "r"), ("X", "r\u{0}")] {
        assert!(MessageOrigin::new(client, request).is_none(), "{client:?} {request:?}");
    }
}

// `Entry.origin` : lu en direct comme en relecture ; absent d'un hôte plus ancien, la ligne
// reste celle d'avant et se réécrit sans la clé.
#[test]
fn entry_lit_l_origine_et_tolere_son_absence() {
    let with: Entry = serde_json::from_value(json!({ "v": 1, "seq": 8, "tsMs": 1, "turn": 1, "role": "user",
        "content": [{ "type": "text", "text": "first message" }], "origin": { "client": "zzalpha", "request": "zzrequestalpha" } })).unwrap();
    assert_eq!(with.origin, MessageOrigin::new("zzalpha", "zzrequestalpha"));
    let raw = json!({ "v": 1, "seq": 9, "tsMs": 1, "turn": 1, "role": "user", "content": [{ "type": "text", "text": "plain" }] });
    let without: Entry = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(without.origin, None);
    assert_eq!(serde_json::to_value(&without).unwrap(), raw);
}

// L'annonce : seul l'entier 1 l'ouvre ; toute autre valeur vaut absence sans rendre le statut
// illisible ; Bash et un autre RPC ne l'ouvrent jamais.
#[test]
fn l_annonce_se_lit_avec_tolerance() {
    let status = |extra: serde_json::Value| -> HarnessStatus {
        let mut v = json!({ "available": true, "rpcProtocol": 4, "version": "orcharness-kernel 0.6.8" });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    };
    assert_eq!(SessionProtocols::from_status(&status(json!({ "messageOriginProtocol": 1 }))).message_origin_protocol, Some(1));
    for odd in [json!("1"), json!(true), json!(1.5), json!(-1), json!(null), json!({})] {
        assert_eq!(status(json!({ "messageOriginProtocol": odd.clone() })).session_protocols.message_origin_protocol, None, "{odd}");
    }
    assert_eq!(SessionProtocols::from_status(&status(json!({}))).message_origin_protocol, None);
    let bash = HarnessStatus { version: "orcharness-bash 0.5.0".into(), ..status(json!({ "messageOriginProtocol": 1 })) };
    assert_eq!(SessionProtocols::from_status(&bash).message_origin_protocol, None);
    let rpc3 = HarnessStatus { rpc_protocol: Some(3), ..status(json!({ "messageOriginProtocol": 1 })) };
    assert_eq!(SessionProtocols::from_status(&rpc3).message_origin_protocol, None);
}

// Le nom montré : texte brut où contrôles, marques de direction et de largeur nulle, blancs
// autres que l'espace et la barre oblique inverse sont échappés visiblement, jamais retirés.
// Deux noms différents ne se montrent jamais pareil.
#[test]
fn le_nom_montre_echappe_les_caracteres_ambigus() {
    let shown = |c: &str| MessageOrigin { client: c.into(), request: "r".into() }.shown_client();
    assert_eq!(shown("Claude Desktop").as_deref(), Some("Claude Desktop"));
    assert_eq!(shown("A\u{202E}B").as_deref(), Some("A\\u{202E}B"));
    assert_eq!(shown("abc\u{202E}gpj.exe\u{2069}").as_deref(), Some("abc\\u{202E}gpj.exe\\u{2069}"));
    assert_eq!(shown("a\u{200B}b\u{FEFF}c\u{00AD}d").as_deref(), Some("a\\u{200B}b\\u{FEFF}c\\u{AD}d"));
    assert_eq!(shown("Claude\nDesktop\t").as_deref(), Some("Claude\\u{A}Desktop\\u{9}"));
    assert_eq!(shown("A\u{00A0}B").as_deref(), Some("A\\u{A0}B"), "espace insécable");
    assert_eq!(shown(" A  B ").as_deref(), Some("\\u{20}A \\u{20}B\\u{20}"), "espaces de bord ou doublés");
    assert_eq!(shown("\u{202E}\u{2066}").as_deref(), Some("\\u{202E}\\u{2066}"), "rien n'est retiré");
    assert_eq!(shown(""), None);
    // Un nom qui écrit l'échappement à la main reste distinct de la marque elle-même.
    assert_eq!(shown("A\\u{202E}B").as_deref(), Some("A\\\\u{202E}B"));
    let names = ["AB", "A\u{202E}B", "A\\u{202E}B", "A\u{200B}B", "A B", "A\u{00A0}B", "A  B", "AB ", " AB", "A\nB"];
    let shown_all: std::collections::HashSet<String> = names.iter().map(|n| shown(n).unwrap()).collect();
    assert_eq!(shown_all.len(), names.len(), "{shown_all:?}");
    let long = shown(&"é".repeat(70)).unwrap();
    assert_eq!((long.chars().count(), long.ends_with('…')), (64, true));
    assert_eq!(shown(&"é".repeat(64)).unwrap(), "é".repeat(64));
    // La même fonction sert au journal des réglages.
    assert_eq!(escape_invisible("a\u{202E}b\\c\n"), "a\\u{202E}b\\c\\u{A}", "la barre oblique inverse reste");
}

// La file persistée : une file d'avant US90 se relit, un message sans origine s'écrit sans la
// clé (une version antérieure relit le même JSON), et un champ inconnu est ignoré.
#[test]
fn la_file_d_avant_se_relit_et_l_origine_reste_facultative() {
    let old = json!({ "id": "m1", "taskId": "desk-1", "text": "Bonjour", "at": 1.0, "state": "waiting" });
    let m: QueuedMessage = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(m.origin, None);
    let back = serde_json::to_value(&m).unwrap();
    assert!(back.get("origin").is_none(), "{back}");
    let with = QueuedMessage { origin: Some(x()), ..m };
    let raw = serde_json::to_value(&with).unwrap();
    assert_eq!(raw["origin"], json!({ "client": "Claude Desktop", "request": "r_7f3c" }));
    assert_eq!(serde_json::from_value::<QueuedMessage>(raw).unwrap().origin, Some(x()));
    let mut future = old;
    future["inconnu"] = json!({ "a": 1 });
    assert!(serde_json::from_value::<QueuedMessage>(future).is_ok(), "champ inconnu ignoré");
}

/// Recette RC90 : un message proposé garde sa mise en forme et ses émojis ; seul ce qui ne se
/// verrait pas est écrit.
#[test]
fn rc90_message_propose_lisible_et_sans_caractere_cache() {
    for kept in ["Ligne 1\n\tLigne 2", "12\u{A0}% « fini\u{202F}»", "❤\u{FE0F} 👩\u{200D}💻 ❤\u{FE0F}\u{200D}🔥 🐻\u{200D}❄\u{FE0F} 🏴\u{200D}☠\u{FE0F} 1\u{FE0F}\u{20E3} ©\u{FE0F}", "a\r\nb", r"C:\temp\new"] {
        assert_eq!(escape_invisible_message(kept), kept);
    }
    assert_eq!(escape_invisible_message("a\u{202E}b\u{200B}c\u{2028}d\re"), r"a\u{202E}b\u{200B}c\u{2028}d\u{D}e");
    // Recette RCSP : le braille vide s'affiche comme une espace.
    assert_eq!(escape_invisible_message("a\u{2800}b"), r"a\u{2800}b");
    assert_eq!(shown_label("a\u{2800}b").as_deref(), Some(r"a\u{2800}b"));
    assert_eq!(escape_invisible_message("mot\u{200D}mot\u{FE0F}"), r"mot\u{200D}mot\u{FE0F}");
    assert_eq!(escape_invisible_message("∞\u{200D}∞ 1\u{FE0F}"), r"∞\u{200D}∞ 1\u{FE0F}");
    // Écrit à la main, l'échappement ne se confond pas avec une vraie marque.
    assert_ne!(escape_invisible_message(r"a\u{202E}"), escape_invisible_message("a\u{202E}"));
}
