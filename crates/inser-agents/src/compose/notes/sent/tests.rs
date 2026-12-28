//! Ce qu'un message envoyé contient, au caractère près, et ce qu'on en relit.

use inser_core::i18n::{Language, with_language};

use super::*;
use crate::compose::excerpts::{Excerpt, Origin, Piece, compose_message, digest, prompt_block};
use crate::compose::notes::shown::SHOWN_FORMAT;

const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn note(path: &str, (first, last): (u32, u32), excerpt: &str, comment: &str) -> ReviewNote {
    ReviewNote {
        checkout: None,
        id: "n1".into(), note_format: SHOWN_FORMAT, repo: "/r".into(), path: path.into(), old_path: None, old_path_unknown: false, side: NoteSide::After, first_line: first,
        last_line: last, base: BASE.into(), head: HEAD.into(), excerpt: excerpt.into(), masked: 0, digest: digest(excerpt), comment: comment.into(),
        detached: false, compared: Some(Compared::Session), unchanged: false,
    }
}

fn terminal() -> Piece {
    Piece::Excerpt(Excerpt {
        id: "e1".into(), origin: Origin::Terminal { machine: "local".into(), root: None, cwd: None, title: None, command: Some("cargo test".into()) },
        first_line: 40, last_line: 41, columns: None, text: "erreur\n  ligne 2".into(), masked: 0, digest: digest("erreur\n  ligne 2"), captured_digest: digest("erreur\n  ligne 2"), edited: false,
    })
}

fn sent(text: &str, pieces: &[Piece]) -> String {
    compose_message(text, pieces).unwrap()
}

/// Ce que l'agent reçoit, écrit en toutes lettres : la puce n'en change pas un caractère.
#[test]
fn le_message_envoye_reste_le_meme() {
    let unstaged = ReviewNote { compared: Some(Compared::Unstaged), base: String::new(), head: String::new(), ..note("calculs.py", (21, 21), "    return x * 18", "Pourquoi 18 ?") };
    let unfolded = ReviewNote { unchanged: true, ..note("src/a.rs", (8, 9), "un\n``` deux", "Et ici ?\nSur deux lignes.") };
    let message = "Corrige.\n\nReview note on calculs.py, line 21 (after side of the unstaged changes index..working tree):\n```\n    return x * 18\n```\nPourquoi 18 ?\n\nTerminal output of `cargo test`, lines 40-41:\n```\nerreur\n  ligne 2\n```\n\nReview note on src/a.rs, lines 8-9 (unchanged lines, after side of the session diff 0000000aaa..1111111bbb):\n````\nun\n``` deux\n````\nEt ici ?\nSur deux lignes.";
    for language in Language::ALL {
        with_language(language, || assert_eq!(sent("Corrige.", &[Piece::Note(unstaged.clone()), terminal(), Piece::Note(unfolded.clone())]), message));
    }
    let (text, notes) = split_notes(message);
    let Piece::Excerpt(kept) = terminal() else { unreachable!() };
    assert_eq!(text, format!("Corrige.\n\n{}", prompt_block(&kept)), "l'autre pièce reste dans le texte");
    assert_eq!(notes.iter().map(SentNote::label).collect::<Vec<_>>(), ["calculs.py L21", "a.rs L8–9"]);
    assert_eq!((notes[1].excerpt.as_str(), notes[1].comment.as_str()), ("un\n``` deux", "Et ici ?\nSur deux lignes."));
    assert_eq!(notes[0].place(), "Uncommitted · line 21 (after)");
    with_language(Language::French, || assert_eq!(notes[0].place(), "Non commité · ligne 21 (après)"));
}

/// FS-07 : la puce et la recherche portent aussi sur le second paragraphe.
#[test]
fn commentaire_en_plusieurs_paragraphes() {
    let comment = "Vérifier le taux de « 0.80 ».\n\nAjouter un test.\n\n\n  Puis \"expliquer\".\t🦀";
    let n = note("remise.py", (2, 2), "    return prix * 0.80", comment);
    let block = note_block(&n);
    for language in Language::ALL {
        with_language(language, || {
            let message = sent("Corrige.", &[Piece::Note(n.clone())]);
            assert_eq!(message, format!("Corrige.\n\n{block}"));
            let (text, notes) = split_notes(&message);
            assert_eq!(notes.len(), 1, "{message}");
            assert_eq!(text, "Corrige.");
            assert_eq!(notes[0].label(), "remise.py L2");
            assert_eq!(notes[0].texts(), ["remise.py", comment, "    return prix * 0.80"]);
        });
    }
}

#[test]
fn blancs_du_message_avant_les_pieces() {
    for body in ["Avant.\n", "Avant.\r\n", "Avant.\n\n\n", "Avant.  \n  "] {
        let message = sent(body, &[Piece::Note(note("a.rs", (1, 1), "x", "Pourquoi ?"))]);
        let (text, notes) = split_notes(&message);
        assert_eq!((text.as_str(), notes.len()), (body, 1));
    }
}

/// Même un autre bloc complet dans la remarque appartient à son texte.
#[test]
fn paragraphes_avec_citation_liens_et_autres_pieces() {
    let quote = ReviewNote { note_format: QUOTE_FORMAT, ..note("source.rs", (1, 1), "a", "") };
    let link = format!("{LINK}https://github.com/acme/app/pull/12");
    let nested = note("interieur.rs", (1, 1), "x", "Ne pas détacher.");
    let comment = format!("Pourquoi ?\n\n{link}\n\n{}\n\n{}\n\n~~~\n\n````\n~~~", note_block(&quote), note_block(&nested));
    let one = note("un, 1-byte comment.rs", (1, 1), "a ``` b", &comment);
    let two = note("deux.rs", (3, 3), "b", " \tAutre.\n\n  [Voir](https://example.test/)\t ");
    let Piece::Excerpt(other) = terminal() else { unreachable!() };
    let output = prompt_block(&other);
    let prompt = [note_block(&quote), note_block(&one), link.clone(), output.clone(), note_block(&two), note_block(&nested)].join("\n\n");
    let (text, notes) = split_notes(&prompt);
    assert_eq!(text, format!("{link}\n\n{output}"));
    assert_eq!(notes.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(), ["source.rs", "un, 1-byte comment.rs", "deux.rs", "interieur.rs"]);
    assert_eq!(notes.iter().map(|n| n.comment.as_str()).collect::<Vec<_>>(), ["", &comment, two.comment.trim(), "Ne pas détacher."]);
}

/// Une longueur en octets n'autorise ni coupure d'un caractère ni perte de texte.
#[test]
fn longueur_du_commentaire_verifiee_avant_de_masquer_le_bloc() {
    let comment = "é\n\n🦀";
    let block = note_block(&note("a.rs", (1, 1), "x", comment));
    assert!(block.contains(", 8-byte comment:\n"), "{block}");
    assert!(block.ends_with(comment));
    assert_eq!(split_notes(&block).1[0].comment, comment);
    for len in ["0", "1", "4", "5", "08", "9", "x", "-1", &usize::MAX.to_string()] {
        let bad = block.replace("8-byte", &format!("{len}-byte"));
        assert_eq!(split_notes(&bad), (bad, vec![]));
    }
    for bad in [block.strip_suffix('🦀').unwrap().to_string(), format!("{block}x"), format!("{block}\n\nPuis cette consigne.")] {
        assert_eq!(split_notes(&bad), (bad, vec![]));
    }
}

/// Chaque portée, chaque côté, un renommage, un chemin et une branche pénibles : relus sans perte.
#[test]
fn chaque_forme_envoyee_se_relit() {
    let scopes = [
        (Compared::Session, BASE, HEAD), (Compared::Session, BASE, ""), (Compared::Turn { turn: 12 }, BASE, HEAD), (Compared::Staged, BASE, ""),
        (Compared::Turn { turn: 12 }, "", ""),
        (Compared::Staged, "", ""), (Compared::Unstaged, "", ""), (Compared::Branch { name: "main".into() }, BASE, HEAD),
        (Compared::Branch { name: "sujet/(l'été),x".into() }, BASE, ""), (Compared::Branch { name: "commit".into() }, BASE, HEAD),
        (Compared::Commit { id: "abcdef0123".into() }, BASE, HEAD),
    ];
    for (compared, base, head) in scopes {
        for side in [NoteSide::Before, NoteSide::After] {
            for unchanged in [false, true] {
                for (path, old) in [
                    ("a.rs", None), ("dossier (1), line 3 (x)/é a.rs", None), ("neuf/b.rs", Some("vieux/a.rs")),
                    ("un → deux.rs", None), ("neuf → b.rs", Some("dossier/prix été → a.rs")),
                ] {
                    let n = ReviewNote {
                        compared: Some(compared.clone()), base: base.into(), head: head.into(), side, unchanged, old_path: old.map(str::to_string),
                        ..note(path, (4, 5), "a\n\nReview note on b.rs, line 1 (x):", "Pourquoi ?")
                    };
                    let n = ReviewNote { last_line: 6, ..n };
                    let message = sent("Bonjour", &[Piece::Note(n.clone())]);
                    let (text, notes) = split_notes(&message);
                    assert_eq!((text.as_str(), notes.len()), ("Bonjour", 1), "{message}");
                    let s = &notes[0];
                    assert_eq!((s.path.as_str(), s.old_path.as_deref(), s.side, s.first, s.last, s.unchanged, &s.compared), (path, old, side, 4, 6, unchanged, &compared));
                    assert_eq!((&s.excerpt, &s.comment), (&n.excerpt, &n.comment));
                }
            }
        }
    }
    // Une remarque de format 1, telle qu'envoyée par la 0.1.5 : sans autre texte, l'en-tête ouvre le message.
    let old = "Review note on src/a.rs, lines 8-9 (before side of the session diff 0000000aaa..1111111bbb):\n```\nretrait 1\nretrait 2\n```\nNommer mieux";
    let (text, notes) = split_notes(old);
    assert_eq!((text.as_str(), notes[0].label().as_str()), ("", "a.rs L8–9 (before)"));
    with_language(Language::French, || assert_eq!(notes[0].label(), "a.rs L8–9 (avant)"));
    // Une valeur sensible de plusieurs lignes, masquée, en laisse moins que la plage.
    let masked = sent("", &[Piece::Note(note("cle.pem", (1, 9), "-----BEGIN PRIVATE KEY-----***-----END PRIVATE KEY-----", "Retire-la"))]);
    assert_eq!(split_notes(&masked).1.len(), 1);
}

/// Ce qui n'est pas exactement ce qu'Inser écrit reste dans le texte, en entier.
#[test]
fn tout_ce_qui_ressemble_seulement_reste_en_texte() {
    let block = "Review note on a.rs, line 8 (after side of the session diff 0000000aaa..1111111bbb):\n```\nun\n```\nPourquoi ?";
    assert_eq!(split_notes(block).1.len(), 1);
    let raw = [
        // Écrit à la main, ou une autre forme.
        "Review note on a.rs, line 8: pourquoi ?".to_string(),
        "Voici : Review note on a.rs".into(),
        block.replace("line 8", "lines 8-8"),
        block.replace("line 8", "line 08"),
        block.replace("line 8", "line 0"),
        block.replace("line 8", "lines 9-8"),
        block.replace("line 8", "lines 8-9"),
        block.replace("a.rs", "/etc/a.rs"),
        block.replace("a.rs", "../a.rs"),
        block.replace("after side", "other side"),
        block.replace("the session diff", "my diff"),
        block.replace("0000000aaa..", "quelque chose.."),
        block.replace("```", "````"),
        block.replace("\nun\n", "\n\n"),
        // Coupé.
        block.strip_suffix("\nPourquoi ?").unwrap().into(),
        block.strip_suffix("Pourquoi ?").unwrap().into(),
        block.strip_suffix("\n```\nPourquoi ?").unwrap().into(),
        block[..40].into(),
        // Un paragraphe suit : du commentaire ou du message, rien ne le dit.
        format!("{block}\n\nEt ajoute un test."),
        format!("Corrige.\n\n{block}\n\nEt ajoute un test."),
        format!("Corrige.\n{block}"),
        // Cité dans un bloc de code, ouvert avant lui.
        format!("Journal :\n```text\nxx\n\n{block}"),
        format!("Journal :\n~~~\n\n{block}\n~~~"),
    ];
    for message in raw {
        assert_eq!(split_notes(&message), (message.clone(), vec![]), "{message}");
    }
    // Un bloc de code fermé avant lui ne le cite pas.
    let (text, notes) = split_notes(&format!("Voir :\n```\nx\n```\n\n{block}"));
    assert_eq!((text.as_str(), notes.len()), ("Voir :\n```\nx\n```", 1));
    // Le bloc douteux reste en texte, le suivant est une puce.
    let (text, notes) = split_notes(&format!("{block}\n\nSuite.\n\n{block}"));
    assert_eq!((text, notes.len()), (format!("{block}\n\nSuite."), 1));
}
