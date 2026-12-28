//! Lecteurs d'historiques sur des fichiers synthétiques écrits dans des dossiers temporaires neufs.

use super::*;
use crate::i18n::{Language, with_language};
use serde_json::json;

fn write(dir: &tempfile::TempDir, name: &str, text: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn jsonl(lines: &[serde_json::Value]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn codex_meta(id: &str) -> serde_json::Value {
    json!({"type": "session_meta", "payload": {"id": id, "cwd": "/fictif/app", "timestamp": "2026-12-01T10:00:00Z"}})
}

fn codex_user(text: &str) -> serde_json::Value {
    json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}})
}

#[test]
fn import_history_codex_accepte_session_id_et_prefere_l_id_explicite() {
    let dir = tempfile::tempdir().unwrap();
    for (payload, expected) in [
        (json!({"session_id":"cli-2"}), "cli-2"),
        (json!({"id":"cli-1", "session_id":"cli-2"}), "cli-1"),
    ] {
        let p = write(&dir, "alias.jsonl", &jsonl(&[json!({"type":"session_meta","payload":payload}), codex_user("Lu")]));
        assert_eq!(read_history(HistoryProvider::Codex, &p, &HistoryLimits::default()).unwrap().conversation_id, expected);
    }
    let p = write(&dir, "invalide.jsonl", &jsonl(&[
        json!({"type":"session_meta","payload":{"session_id":"../sortie"}}), codex_user("Ignoré"),
    ]));
    assert_eq!(read_history(HistoryProvider::Codex, &p, &HistoryLimits::default()), Err(HistoryReadError::InvalidId));
}

#[test]
fn import_history_identite_codex_isole_tout_le_segment_etranger() {
    let dir = tempfile::tempdir().unwrap();
    let source = jsonl(&[
        codex_meta("origine"),
        codex_user("Même consigne."),
        codex_meta("autre"),
        codex_user("Question étrangère."),
        json!({"type":"event_msg","payload":{"type":"agent_message","message":"Réponse étrangère."}}),
        json!({"type":"session_meta","payload":{"session_id":"origine","cwd":"/fictif/ailleurs"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Même consigne."}}),
    ]);
    let path = write(&dir, "deux-fils.jsonl", &source);
    let read = read_history(HistoryProvider::Codex, &path, &HistoryLimits::default()).unwrap();
    assert_eq!(read.conversation_id, "origine");
    assert_eq!(read.cwd.as_deref(), Some("/fictif/app"));
    assert_eq!(read.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Même consigne.", "Même consigne."]);
    assert_eq!(read.skipped, [3, 4, 5].map(|line| SkippedRecord { line, reason: SkipReason::OtherConversation }));
    assert_eq!(std::fs::read_to_string(path).unwrap(), source);
}

#[test]
fn import_history_identite_codex_suspend_les_messages_sans_en_tete_fiable() {
    let dir = tempfile::tempdir().unwrap();
    for header in [
        json!({"type":"session_meta"}),
        json!({"type":"session_meta","payload":false}),
        json!({"type":"session_meta","payload":{"cwd":"/fictif/ailleurs"}}),
        json!({"type":"session_meta","payload":{"id":17}}),
        codex_meta("../autre"),
        codex_meta(""),
    ] {
        let path = write(&dir, "ambigu.jsonl", &jsonl(&[
            codex_meta("origine"), codex_user("Avant"), header,
            json!({"type":"event_msg","payload":{"type":"user_message","message":"Sans attribution"}}),
            codex_user("Sans attribution"), codex_meta("origine"), codex_user("Après"),
        ]));
        let read = read_history(HistoryProvider::Codex, &path, &HistoryLimits::default()).unwrap();
        assert_eq!(read.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Avant", "Après"]);
        assert_eq!(read.skipped.iter().map(|entry| entry.line).collect::<Vec<_>>(), [3, 4, 5]);
    }
}

#[test]
fn import_history_identite_claude_ignore_metadonnees_et_sous_agents_avant_toute_attribution() {
    let dir = tempfile::tempdir().unwrap();
    for flag in ["isMeta", "isSidechain"] {
        let path = write(&dir, "principal.jsonl", &jsonl(&[
            json!({"type":"summary",(flag):true,"summary":"Titre étranger"}),
            json!({"type":"assistant",(flag):true,"sessionId":"interne","cwd":"/fictif/interne","message":{"content":"Contexte"}}),
            json!({"type":"user","sessionId":"fil","timestamp":"2026-12-01T10:00:00Z","message":{"content":"Consigne"}}),
            json!({"type":"user",(flag):true,"sessionId":"fil","cwd":"/fictif/interne","message":{"content":"Interne"}}),
            json!({"type":"assistant","sessionId":"fil","cwd":"/fictif/app","message":{"content":"Réponse"}}),
        ]));
        let read = read_history(HistoryProvider::Claude, &path, &HistoryLimits::default()).unwrap();
        assert_eq!(read.conversation_id, "fil");
        assert_eq!(read.cwd.as_deref(), Some("/fictif/app"));
        assert_eq!(read.started_at.as_deref(), Some("2026-12-01T10:00:00Z"));
        assert_eq!(read.title, "Consigne");
        assert_eq!(read.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Consigne", "Réponse"]);
        assert_eq!(read.skipped_total, 0);
        assert_eq!((read.ignored.context, read.ignored.other), if flag == "isMeta" { (3, 0) } else { (0, 3) });
    }
}

#[test]
fn import_history_codex_reunit_les_messages_mixtes_sans_perdre_une_repetition() {
    let dir = tempfile::tempdir().unwrap();
    let event = |kind: &str, text: &str| json!({"type":"event_msg","payload":{"type":kind,"message":text}});
    let user = |text| event("user_message", text);
    let answer = json!({"type":"response_item","payload":{"type":"message","role":"assistant",
        "content":[{"type":"output_text","text":"Fait."}]}});
    let text = jsonl(&[
        codex_meta("mixte"),
        user("Question sans copie."),
        answer.clone(),
        event("agent_message", "Fait."),
        user("Encore"), codex_user("Encore"),
        event("agent_message", "Même réponse."), answer,
        codex_user("Encore"), user(" Encore "),
        user("Encore"),
        json!({"type":"turn_context","payload":{"turn_id":"t2"}}),
        codex_user("Encore"),
        event("agent_message", "Terminé."),
    ]);
    let path = write(&dir, "mixte.jsonl", &text);
    let read = read_history(HistoryProvider::Codex, &path, &HistoryLimits::default()).unwrap();
    assert_eq!(read.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), [
        "Question sans copie.", "Fait.", "Encore", "Même réponse.", "Fait.", "Encore", "Encore", "Encore", "Terminé.",
    ]);
    assert_eq!(read, read_history(HistoryProvider::Codex, &path, &HistoryLimits::default()).unwrap());
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
}

#[test]
fn import_history_codex_masque_et_borne_apres_dedoublonnage() {
    let dir = tempfile::tempdir().unwrap();
    let event = |text: &str| json!({"type":"event_msg","payload":{"type":"user_message","message":text}});
    let secret = format!("ghp_{}", "z8".repeat(12));
    let p = write(&dir, "borne.jsonl", &jsonl(&[
        codex_meta("mixte"), event("<environment_context>masqué"), event(&secret),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_text","text":secret},{"type":"input_text","text":"<system-reminder>interne"},
        ]}}),
        event(&"é".repeat(30)), event("en trop"),
    ]));
    let limits = HistoryLimits { max_messages: 2, max_message_chars: 12, ..Default::default() };
    let read = read_history(HistoryProvider::Codex, &p, &limits).unwrap();
    assert_eq!((read.ignored.context, read.redacted, read.messages.len()), (2, 1, 2));
    assert_eq!(read.messages[0].text, REDACTED);
    assert_eq!(read.messages[1].text, format!("{}…", "é".repeat(12)));
    assert_eq!(read.skipped, [SkippedRecord { line: 6, reason: SkipReason::TooManyMessages }]);
}

#[test]
fn import_history_claude_ecarte_uniquement_les_metadonnees_explicites() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "meta.jsonl", &jsonl(&[
        json!({"type":"user","sessionId":"interne","isCompactSummary":true,"message":{"content":"Résumé interne"}}),
        json!({"type":"assistant","sessionId":"a","attachment":{"isMeta":true},"message":{"content":"Contexte injecté"}}),
        json!({"type":"user","sessionId":"a","isCompactSummary":false,"message":{"content":"Résumé demandé"}}),
        json!({"type":"assistant","sessionId":"a","attachment":{"isMeta":false},"message":{"content":"Réponse utile"}}),
        json!({"type":"user","sessionId":"a","message":{"content":"isCompactSummary et attachment.isMeta"}}),
    ]));
    let read = read_history(HistoryProvider::Claude, &p, &HistoryLimits::default()).unwrap();
    assert_eq!(read.conversation_id, "a");
    assert_eq!(read.title, "Résumé demandé");
    assert_eq!(read.ignored.context, 2);
    assert_eq!(read.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["Résumé demandé", "Réponse utile", "isCompactSummary et attachment.isMeta"]);
}

#[test]
fn import_history_codex_sans_response_item_se_rabat_sur_event_msg() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "e.jsonl", &jsonl(&[
        codex_meta("s-1"),
        json!({"type": "event_msg", "payload": {"type": "user_message", "message": "Question."}}),
        json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "Réponse."}}),
        json!({"type": "event_msg", "payload": {"type": "exec_command_begin", "command": ["ls"]}}),
    ]));
    let r = read_history(HistoryProvider::Codex, &p, &HistoryLimits::default()).unwrap();
    assert_eq!(r.messages.len(), 2);
    assert_eq!(r.messages[1].role, HistoryRole::Assistant);
    assert_eq!(r.ignored.tools, 1);
    assert_eq!(r.revision.len(), 64);
    assert_eq!(r.source_bytes, std::fs::metadata(&p).unwrap().len());
}

#[test]
fn import_history_isole_les_lignes_d_une_autre_conversation_et_borne_les_messages() {
    let dir = tempfile::tempdir().unwrap();
    let long = "é".repeat(50);
    let p = write(&dir, "m.jsonl", &jsonl(&[
        codex_meta("s-1"),
        codex_user("un"),
        codex_user(&long),
        codex_user("trois"),
        codex_meta("s-2"),
        json!([1, 2]),
        json!({"payload": {}}),
    ]));
    let limits = HistoryLimits { max_messages: 2, max_message_chars: 10, max_skipped_listed: 2, ..Default::default() };
    let r = read_history(HistoryProvider::Codex, &p, &limits).unwrap();
    assert_eq!(r.messages.len(), 2);
    assert!(r.messages[1].truncated && r.messages[1].text.chars().count() == 11);
    assert_eq!(r.skipped, vec![
        SkippedRecord { line: 5, reason: SkipReason::OtherConversation },
        SkippedRecord { line: 6, reason: SkipReason::UnexpectedShape },
    ]);
    // La limite de messages est atteinte à la ligne 4 et la ligne 7 n'a pas de type : comptées.
    assert_eq!(r.skipped_total, 4);
}

#[test]
fn import_history_ligne_trop_longue_ou_non_utf8_est_isolee() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = jsonl(&[codex_meta("s-1"), codex_user("ok")]).into_bytes();
    bytes.extend_from_slice(b"{\"type\":\"x\",\"v\":\"\xff\"}\n");
    bytes.extend_from_slice(format!("{}\n", codex_user(&"x".repeat(200))).as_bytes());
    let p = dir.path().join("b.jsonl");
    std::fs::write(&p, &bytes).unwrap();
    let r = read_history(HistoryProvider::Codex, &p, &HistoryLimits { max_line_bytes: 150, ..Default::default() }).unwrap();
    let reasons: Vec<SkipReason> = r.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, vec![SkipReason::NotUtf8, SkipReason::LineTooLong]);
    assert_eq!(r.messages.len(), 1);
}

#[test]
fn import_history_claude_garde_le_premier_dossier_et_refuse_un_identifiant_hostile() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "c.jsonl", &jsonl(&[
        json!({"type": "user", "sessionId": "c-1", "cwd": "relatif/ignoré", "message": {"role": "user", "content": "Salut."}}),
        json!({"type": "assistant", "sessionId": "c-1", "cwd": "C:\\fictif\\app", "message": {"role": "assistant", "content": [{"type": "text", "text": "Bonjour."}]}}),
        json!({"type": "user", "sessionId": "c-2", "message": {"role": "user", "content": "Autre fil."}}),
        json!({"type": "user", "message": {"role": "user", "content": "Sans session."}}),
    ]));
    let r = read_history(HistoryProvider::Claude, &p, &HistoryLimits::default()).unwrap();
    assert_eq!(r.cwd.as_deref(), Some("C:\\fictif\\app"));
    assert_eq!(r.title, "Salut.");
    assert_eq!(r.skipped.iter().map(|s| s.reason).collect::<Vec<_>>(), vec![SkipReason::OtherConversation, SkipReason::UnexpectedShape]);

    for hostile in ["../x", "", ".cache", "a/b", "a b"] {
        let p = write(&dir, "h.jsonl", &jsonl(&[json!({"type": "user", "sessionId": hostile, "message": {"role": "user", "content": "x"}})]));
        assert_eq!(read_history(HistoryProvider::Claude, &p, &HistoryLimits::default()).unwrap_err(), HistoryReadError::InvalidId, "{hostile:?}");
    }
    let empty = write(&dir, "vide.jsonl", "");
    assert_eq!(read_history(HistoryProvider::Claude, &empty, &HistoryLimits::default()).unwrap_err(), HistoryReadError::NoConversation);
    let only_tools = write(&dir, "outils.jsonl", &jsonl(&[codex_meta("s-1")]));
    assert_eq!(read_history(HistoryProvider::Codex, &only_tools, &HistoryLimits::default()).unwrap_err(), HistoryReadError::NoConversation);
}

#[test]
fn import_history_masque_les_secrets_sans_toucher_au_reste() {
    let key = format!("ghp_{}", "x1".repeat(12));
    let jwt = format!("eyJhbGciOi.{}.{}", "a".repeat(20), "b".repeat(10));
    let text = format!("Clé {key}, jeton {jwt}\n  password=\"hunter22\" ok  token=ab\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\nfin");
    let (out, n) = redact(&text);
    assert_eq!(n, 4, "{out}");
    assert_eq!(out, "Clé [REDACTED], jeton [REDACTED]\n  password=\"[REDACTED]\" ok  token=ab\n[REDACTED]\nfin");
    let (same, none) = redact("Rien de secret : sk-court, max_tokens=12, chemin /a/b.");
    assert_eq!((same.as_str(), none), ("Rien de secret : sk-court, max_tokens=12, chemin /a/b.", 0));
    let (public, n) = redact("-----BEGIN CERTIFICATE-----\nabc");
    assert_eq!((public.as_str(), n), ("-----BEGIN CERTIFICATE-----\nabc", 0));
}

#[test]
fn import_history_sonde_un_dossier_sans_le_parcourir() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(probe_folder(dir.path()), FolderProbe::Directory);
    assert_eq!(probe_folder(&dir.path().join("absent")), FolderProbe::Missing);
    assert_eq!(probe_folder(Path::new("relatif")), FolderProbe::Relative);
    let f = write(&dir, "f", "x");
    assert_eq!(probe_folder(&f), FolderProbe::NotADirectory);
    #[cfg(unix)]
    {
        let link = dir.path().join("lien");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        assert_eq!(probe_folder(&link), FolderProbe::Link);
    }
}

#[test]
fn import_history_erreurs_en_anglais_et_en_francais() {
    let e = HistoryReadError::WrongFormat(HistoryProvider::Claude);
    assert_eq!(e.to_string(), "This file is not a Claude history.");
    assert_eq!(HistoryReadError::TooLarge { size: 40 * 1024 * 1024, limit: 32 * 1024 * 1024 }.to_string(), "File too large (40 MB, limit 32 MB)");
    with_language(Language::French, || {
        assert_eq!(e.to_string(), "Ce fichier n’est pas un historique Claude.");
        assert_eq!(SkipReason::PartialLastLine.label(), "dernière ligne incomplète");
        assert_eq!(HistoryRole::User.label(), "Toi");
    });
    assert_eq!(e.code(), "wrong-format");
}
