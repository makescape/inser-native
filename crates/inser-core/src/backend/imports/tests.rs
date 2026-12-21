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
        codex_meta("s-2"),
        codex_user("un"),
        codex_user(&long),
        codex_user("trois"),
        json!([1, 2]),
        json!({"payload": {}}),
    ]));
    let limits = HistoryLimits { max_messages: 2, max_message_chars: 10, max_skipped_listed: 2, ..Default::default() };
    let r = read_history(HistoryProvider::Codex, &p, &limits).unwrap();
    assert_eq!(r.messages.len(), 2);
    assert!(r.messages[1].truncated && r.messages[1].text.chars().count() == 11);
    assert_eq!(r.skipped, vec![
        SkippedRecord { line: 2, reason: SkipReason::OtherConversation },
        SkippedRecord { line: 6, reason: SkipReason::UnexpectedShape },
    ]);
    // La limite de messages est atteinte à la ligne 5 et la ligne 7 n'a pas de type : comptées.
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
