use std::collections::BTreeSet;

use super::*;
use crate::harness::attachment;
use crate::i18n::{Language, with_language};

const SHARE: &str = "s0123456789abcdef0123456789abcdef";
const TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

#[test]
fn guest_contract_checks_every_operation_against_right_expiry_and_revocation() {
    let comment = AccessState { right: Right::Comment, expires_ms: 1_000, revoked_ms: None };
    let read = AccessState { right: Right::Read, ..comment };
    for m in Method::ALL {
        assert_eq!(check(&comment, m, 999), Ok(()), "{m:?}");
    }
    assert_eq!(check(&read, Method::Open, 999), Ok(()));
    assert_eq!(check(&read, Method::Piece, 999), Ok(()));
    assert_eq!(check(&read, Method::Comment, 999), Err(Refusal::ReadOnly));
    // L'échéance est atteinte à l'instant indiqué ; elle vaut pour chaque opération.
    for m in Method::ALL {
        assert_eq!(check(&comment, m, 1_000), Err(Refusal::Expired));
    }
    // La révocation l'emporte, même avant l'échéance et même en lecture.
    let revoked = AccessState { revoked_ms: Some(10), ..comment };
    for m in Method::ALL {
        assert_eq!(check(&revoked, m, 0), Err(Refusal::Revoked));
        assert_eq!(check(&revoked, m, 5_000), Err(Refusal::Revoked));
    }
    assert_eq!(revoked.state(0), State::Revoked);
    assert_eq!(comment.state(999), State::Active);
    assert_eq!(comment.state(1_000), State::Expired);
}

#[test]
fn guest_access_is_distinct_from_an_attachment() {
    // Aucun nom de méthode invitée ne reprend une opération de rattachement ou un appel harness.
    let attach: BTreeSet<String> =
        attachment::Operation::ALL.iter().map(|o| serde_json::to_value(o).unwrap().as_str().unwrap().to_owned()).collect();
    for m in Method::ALL {
        assert!(m.name().starts_with("guest."), "{}", m.name());
        assert!(!attach.contains(m.name()));
        assert!(!m.name().contains("harness"));
    }
    assert_ne!(CONTRACT, attachment::CONTRACT);
    // Projet, fil, outils et toute autre version ne sont pas des méthodes servies.
    for ask in [Ask::Project, Ask::Thread, Ask::Tools, Ask::Version("v1".into())] {
        assert_eq!(ask.method(), None, "{ask:?}");
    }
    assert_eq!(Ask::Piece("a.md".into()).method(), Some(Method::Piece));
    // Une seule méthode écrit, et seulement un commentaire.
    assert_eq!(Method::ALL.iter().filter(|m| m.writes()).collect::<Vec<_>>(), [&Method::Comment]);
}

#[test]
fn guest_link_is_a_visible_simulation_and_hides_its_secret() {
    let link = GuestLink::new(SHARE, TOKEN).unwrap();
    let url = link.url();
    assert!(url.starts_with("inser-simulation://"), "{url}");
    assert_eq!(GuestLink::parse(&format!("  {url}\n")).unwrap(), link);
    assert!(!format!("{link:?}").contains(TOKEN));
    assert!(!link.masked().contains(TOKEN));
    assert!(link.masked().contains(SHARE));
    // Tout autre format n'ouvre rien : session, chemin, lien sans secret, secret tronqué, majuscules.
    for bad in [
        "",
        "/Users/x/projet",
        "inser://session/abc",
        &format!("https://example.invalid/{SHARE}#{TOKEN}"),
        &format!("{LINK_PREFIX}{SHARE}"),
        &format!("{LINK_PREFIX}{SHARE}#{}", &TOKEN[..10]),
        &format!("{LINK_PREFIX}{}#{TOKEN}", SHARE.to_uppercase()),
        &format!("{LINK_PREFIX}../{SHARE}#{TOKEN}"),
    ] {
        assert_eq!(GuestLink::parse(bad), Err(Refusal::NotFound), "{bad}");
    }
}

#[test]
fn guest_real_service_is_refused_without_a_configured_service() {
    assert_eq!(endpoint(Endpoint::Simulation), Ok(()));
    assert_eq!(endpoint(Endpoint::Service), Err(Refusal::NoService));
    assert_eq!(valid_duration(0), Err(Refusal::Invalid));
    assert_eq!(valid_duration(SHARE_MAX_MS + 1), Err(Refusal::Invalid));
    for d in DURATIONS_MS {
        assert_eq!(valid_duration(d), Ok(()));
    }
    assert_eq!(valid_label("  Relectrice  ").unwrap(), "Relectrice");
    assert_eq!(valid_label(" "), Err(Refusal::Invalid));
    assert_eq!(valid_label(&"x".repeat(MAX_LABEL_CHARS + 1)), Err(Refusal::Invalid));
    assert_eq!(valid_comment(" Ligne 1\nLigne 2 ").unwrap(), "Ligne 1\nLigne 2");
    assert_eq!(valid_comment("\u{7}"), Err(Refusal::Invalid));
    assert_eq!(valid_comment(&"é".repeat(MAX_COMMENT_CHARS + 1)), Err(Refusal::Invalid));
}

#[test]
fn guest_redaction_removes_private_paths_and_identifiers() {
    let text = "Voir /Users/alice/projet/src/main.rs et `~/notes.md`, session t-4f2a, file:///home/bob/x.txt.\nLe dossier /Volumes/projet-secret reste cité.";
    let (out, n) = redact_text(text, &["t-4f2a", "/Volumes/projet-secret", "ab"]);
    assert!(!out.contains("alice") && !out.contains("bob") && !out.contains("notes.md"), "{out}");
    assert!(!out.contains("t-4f2a") && !out.contains("projet-secret"), "{out}");
    assert_eq!(n, 5, "{out}");
    // Les mots ordinaires et les valeurs trop courtes restent.
    assert_eq!(out, "Voir […] et `[…]`, session […], […]\nLe dossier […] reste cité.");
    assert_eq!(redact_text("a/Users/b", &[]), ("a/Users/b".into(), 0));
    assert_eq!(redact_text("", &["/x/y/z"]), (String::new(), 0));
}

// Un code de couleur du terminal ne cache pas un jeton ; un texte sans lui garde ses fins de ligne.
#[test]
fn expurgation_sees_through_terminal_colours_and_counts_apart() {
    let token = format!("ghp_{}", "Ab1".repeat(12));
    let coloured = format!("jeton \u{1b}[1m{}\u{1b}[0m{} lu", &token[..12], &token[12..]);
    let texts = [coloured.as_str(), "a\r\nb **/Users/alice/x** et le tableau |~/notes|", "password=faux-Secret-42 dans /home/bob/.env"];
    let clean = expurgate(&texts, &[]);
    assert_eq!(clean[0], Expurgated { text: "jeton […] lu".into(), secrets: 1, passages: 0 });
    assert_eq!((clean[1].text.starts_with("a\r\nb **[…]"), clean[1].secrets, clean[1].passages), (true, 0, 2));
    assert_eq!(clean[2], Expurgated { text: "password=[…] dans […]".into(), secrets: 1, passages: 1 });
}

#[test]
fn guest_refusals_have_stable_codes_and_reveal_nothing() {
    let codes: BTreeSet<&str> = Refusal::ALL.iter().map(|r| r.code()).collect();
    assert_eq!(codes.len(), Refusal::ALL.len());
    for lang in [Language::English, Language::French] {
        with_language(lang, || {
            for r in Refusal::ALL {
                let text = r.to_string();
                assert!(!text.is_empty() && !text.contains('{') && !text.contains('/'), "{text}");
            }
            assert!(!Right::Read.label().is_empty() && !State::Revoked.label().is_empty());
        });
    }
    assert_eq!(with_language(Language::French, || Refusal::Revoked.to_string()), "Ce lien a été révoqué. Plus rien n’est accepté.");
    assert_eq!(with_language(Language::English, || Refusal::ReadOnly.to_string()), "This link is read-only. Comments are not accepted.");
}
