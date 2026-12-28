//! T049 et T050 (US10) : notes de revue dans le brouillon. Notes ordonnées et indépendantes avec
//! les extraits, refus d'une sélection sans toucher aux autres, relance, déplacement du diff et
//! rattachement explicite, envoi unique ; fiches versionnées, ancienne note en texte libre et lot
//! partiellement modifié relus sans écrasement.

use super::*;
use crate::compose::excerpts::{Capture, DraftScope, ExcerptRefusal, Origin, Piece, Saved};
use crate::compose::notes::{NoteSide, SelectionRefusal};
use crate::compose::storage::set_local_store;
use crate::harness::{Changes, DiffKind, DiffLine, FileChange, FileStatus};
use gpui_kit::TestAppContext;
use serde_json::json;

const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MOVED: &str = "2222222ccccccccccccccccccccccccccccccccc";
const OUTPUT: &str = "error[E0425]: cannot find value `x` in this scope\n  --> src/lib.rs:10:5";

fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, LocalStore) {
    let store = LocalStore::memory();
    let drafts = cx.update(|cx| {
        set_local_store(cx, store.clone());
        DraftsStore::global(cx)
    });
    drafts.update(cx, |d, _| d.save_delay = Duration::ZERO);
    (drafts, store)
}

fn restart(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>) {
    drafts.update(cx, |d, cx| {
        d.reset(cx);
        d.load(cx);
    });
}

fn scope(task: &str) -> DraftScope {
    DraftScope { profile: "kernel".into(), task: task.into() }
}

fn line(kind: DiffKind, a: Option<i64>, b: Option<i64>, text: &str) -> DiffLine {
    DiffLine { kind, a, b, text: text.into() }
}

/// `src/a.rs` : lignes 8 à 12 ajoutées (décalées de `shift`), entre deux contextes.
fn file_a(shift: i64) -> FileChange {
    let mut lines = vec![line(DiffKind::Context, Some(7), Some(7 + shift), "c7")];
    lines.extend((1..=5).map(|k| line(DiffKind::Add, None, Some(7 + k + shift), &format!("ajout {k}"))));
    lines.push(line(DiffKind::Context, Some(8), Some(13 + shift), "c8"));
    FileChange { old_path: None, path: "src/a.rs".into(), status: FileStatus::M, add: 5, del: 0, binary: false, lines }
}

/// `src/b.rs` : lignes 20 à 22 retirées (décalées de `shift`) ; un bloc omis avant la ligne 40.
fn file_b(shift: i64) -> FileChange {
    let mut lines = vec![line(DiffKind::Context, Some(19 + shift), Some(19), "c19")];
    lines.extend((1..=3).map(|k| line(DiffKind::Del, Some(19 + k + shift), None, &format!("retrait {k}"))));
    lines.push(line(DiffKind::Context, Some(23 + shift), Some(20), "c23"));
    lines.push(line(DiffKind::Add, None, Some(40), "loin"));
    FileChange { old_path: None, path: "src/b.rs".into(), status: FileStatus::M, add: 1, del: 3, binary: false, lines }
}

fn changes(head: &str, files: Vec<FileChange>) -> Changes {
    let mut data: Changes =
        serde_json::from_value(json!({"state": "ready", "repo": "/tmp/projet", "base": BASE, "checkpoint": head})).unwrap();
    data.files = files;
    data
}

fn term_capture() -> Capture {
    Capture {
        origin: Origin::Terminal { machine: "local".into(), root: None, cwd: None, title: None, command: Some("cargo test".into()) },
        first_line: 40,
        last_line: 41,
        columns: None,
        text: OUTPUT.into(),
    }
}

fn kinds(drafts: &Entity<DraftsStore>, cx: &mut TestAppContext, key: &str) -> Vec<String> {
    drafts.read_with(cx, |d, _| {
        d.excerpt_set(key)
            .map(|s| {
                s.pieces
                    .iter()
                    .map(|p| match p {
                        Piece::Excerpt(e) => format!("extrait {}", e.origin.label()),
                        Piece::Reference(r) => format!("référence {}", r.id),
                        Piece::Note(n) => format!("{} {}", n.path, n.range_label()),
                        Piece::Other { kind, .. } => format!("autre {kind}"),
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn entry_puts(store: &LocalStore, key: &str) -> usize {
    let entry = format!("{key}#extraits");
    store.puts().iter().filter(|(_, k)| *k == entry).count()
}

fn stored(store: &LocalStore, key: &str) -> Option<Value> {
    store.all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn note_b_block(first: u32, last: u32, head: &str) -> String {
    format!(
        "Review note on src/b.rs, lines {first}-{last} (before side of the session diff 0000000aaa..{}):\n```\nretrait 1\nretrait 2\nretrait 3\n```\nPourquoi retirer ?",
        &head[..10]
    )
}

fn excerpt_block() -> String {
    format!("Terminal output of `cargo test`, lines 40-41:\n```\n{OUTPUT}\n```")
}

// AC-10.1 : deux fichiers du diff de session, lignes 8 à 12 ajoutées puis 22 à 20 retirées, puis
// une erreur de test : deux notes et un extrait distincts, dans l'ordre choisi, avec les bons
// côtés ; l'ordre se change pièce par pièce et survit à une relance ; rien dans le fil B.
#[gpui_kit::test]
fn deux_notes_et_un_extrait_dans_l_ordre_choisi(cx: &mut TestAppContext) {
    let (drafts, _store) = setup(cx);
    let diff = changes(HEAD, vec![file_a(0), file_b(0)]);
    let ids = drafts.update(cx, |d, cx| {
        let a = d.add_note(&scope("a"), 0, &diff, "src/a.rs", (1, 5), "Nommer mieux", cx).unwrap();
        let b = d.add_note(&scope("a"), 1, &diff, "src/b.rs", (3, 1), "Pourquoi retirer ?", cx).unwrap();
        let e = d.add_excerpt(&scope("a"), 2, term_capture(), None, cx).unwrap();
        assert_eq!((&a.1, &b.1, &e.1), (&Saved::Kept, &Saved::Kept, &Saved::Kept));
        [a.0, b.0, e.0]
    });
    assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3, "trois identifiants");
    assert_eq!(
        kinds(&drafts, cx, "a"),
        ["src/a.rs lines 8–12 (after)", "src/b.rs lines 20–22 (before)", "extrait Terminal · cargo test"]
    );
    let note = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().notes().nth(1).cloned().unwrap());
    assert_eq!((note.side, note.excerpt.as_str()), (NoteSide::Before, "retrait 1\nretrait 2\nretrait 3"));
    assert_eq!((note.repo.as_str(), note.base.as_str(), note.head.as_str()), ("/tmp/projet", BASE, HEAD));
    // L'extrait passe avant la seconde note, puis la première note descend en dernier.
    drafts.update(cx, |d, cx| {
        d.move_piece(&scope("a"), 3, &ids[2], -1, cx).unwrap();
        d.move_piece(&scope("a"), 4, &ids[0], 2, cx).unwrap();
        assert_eq!(d.move_piece(&scope("a"), 4, &ids[1], 1, cx), Err(ExcerptRefusal::StaleVersion { seen: 4, current: 5 }));
    });
    // L'extrait d'abord, puis la note sur les retraits, puis celle sur les ajouts.
    let expected = ["extrait Terminal · cargo test", "src/b.rs lines 20–22 (before)", "src/a.rs lines 8–12 (after)"];
    assert_eq!(kinds(&drafts, cx, "a"), expected);
    restart(cx, &drafts);
    assert_eq!(kinds(&drafts, cx, "a"), expected, "ordre relu à l'identique");
    drafts.update(cx, |d, cx| {
        d.check_notes("a", "kernel", Some(&diff), cx).unwrap();
        let sent = d.outgoing("a", "kernel", "Corrige", cx).unwrap();
        let first = "Review note on src/a.rs, lines 8-12 (after side of the session diff 0000000aaa..1111111bbb):\n```\najout 1\najout 2\najout 3\najout 4\najout 5\n```\nNommer mieux";
        assert_eq!(sent, format!("Corrige\n\n{}\n\n{}\n\n{first}", excerpt_block(), note_b_block(20, 22, HEAD)));
        assert!(d.excerpt_set("b").is_none(), "zéro pièce dans B");
        assert_eq!(d.outgoing("b", "kernel", "rien", cx).unwrap(), "rien");
    });
}

// AC-10.2 : une sélection à cheval sur deux côtés ou sur un bloc omis est refusée avec ses
// parties ; rien n'est écrit, la version ne bouge pas, les autres notes restent intactes.
#[gpui_kit::test]
fn selection_refusee_sans_toucher_les_autres_notes(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let mut mixed = file_a(0);
    mixed.lines.insert(1, line(DiffKind::Del, Some(8), None, "ancien"));
    let diff = changes(HEAD, vec![mixed, file_b(0)]);
    drafts.update(cx, |d, cx| d.add_note(&scope("a"), 0, &diff, "src/b.rs", (1, 3), "Garder", cx)).unwrap();
    let before = drafts.read_with(cx, |d, _| d.excerpt_set("a").cloned().unwrap());
    drafts.update(cx, |d, cx| {
        let crossing = d.add_note(&scope("a"), 1, &diff, "src/a.rs", (0, 3), "Deux côtés", cx);
        assert!(matches!(&crossing, Err(ExcerptRefusal::Selection(SelectionRefusal::TwoSides { parts })) if parts.len() == 2), "{crossing:?}");
        let gap = d.add_note(&scope("a"), 1, &diff, "src/b.rs", (4, 5), "Trou", cx);
        assert!(matches!(&gap, Err(ExcerptRefusal::Selection(SelectionRefusal::Gap { parts })) if parts.len() == 2), "{gap:?}");
        // Une partie proposée s'ajoute telle quelle.
        let Err(ExcerptRefusal::Selection(refusal)) = gap else { unreachable!() };
        let part = refusal.parts()[0];
        assert_eq!(d.excerpt_set("a").unwrap(), &before, "rien n'a changé");
        d.add_note(&scope("a"), 1, &diff, "src/b.rs", part.rows, "Trou", cx).unwrap();
    });
    assert_eq!(entry_puts(&store, "a"), 2, "seuls les deux ajouts acceptés");
    let notes: Vec<String> = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().notes().map(|n| n.comment.clone()).collect());
    assert_eq!(notes, ["Garder", "Trou"]);
}

#[gpui_kit::test]
fn dev_ins_88_contexte_ancien_a_bornes_et_chemins_identiques(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let data = changes(HEAD, vec![file_a(0)]);
    let old = json!({"format":1,"version":1,"profile":"kernel","task":"a","pieces":[{
        "type":"reviewNote","noteFormat":1,"id":"n1","repo":data.repo,"path":"src/a.rs","side":"after",
        "firstLine":7,"lastLine":7,"base":BASE,"head":HEAD,"excerpt":"c7","digest":crate::compose::excerpts::digest("c7"),
        "comment":"Garder la ligne","detached":false,"preview":"Une ancienne remarque"
    }]});
    store.put(StoreName::Drafts, "a#extraits", &old).unwrap();
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        d.check_notes("a", "kernel", Some(&data), cx).unwrap();
        let sent = d.outgoing("a", "kernel", "Relire", cx).unwrap();
        assert!(sent.contains("src/a.rs, line 7 (unchanged lines, after side of the session diff "), "{sent}");
        let version = d.excerpts_version("a");
        d.check_notes("a", "kernel", Some(&data), cx).unwrap();
        assert_eq!(d.excerpts_version("a"), version, "aucune écriture à la seconde vérification");
    });
}

#[gpui_kit::test]
fn dev_ins_88_contexte_de_la_note_ancienne_apres_rattachement(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let data = changes(HEAD, vec![FileChange {
        path: "tarifs printemps.py".into(), status: FileStatus::R, old_path: Some("calculs.py".into()),
        add: 1, del: 1, binary: false,
        lines: vec![
            line(DiffKind::Del, Some(3), None, "avant"),
            line(DiffKind::Add, None, Some(3), "après"),
            line(DiffKind::Context, Some(4), Some(4), "quatre"),
            line(DiffKind::Context, Some(5), Some(5), "cinq"),
        ],
    }]);
    let old = json!({"format":1,"version":1,"profile":"kernel","task":"a","pieces":[{
        "type":"reviewNote","noteFormat":1,"id":"n1","repo":data.repo,"path":"tarifs printemps.py","side":"after",
        "firstLine":5,"lastLine":5,"base":BASE,"head":HEAD,"excerpt":"cinq","digest":crate::compose::excerpts::digest("cinq"),
        "comment":"Garder la ligne","detached":false,"preview":"Une ancienne remarque"
    }]});
    store.put(StoreName::Drafts, "a#extraits", &old).unwrap();
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        assert_eq!(d.check_notes("a", "kernel", Some(&data), cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
        d.reattach_note(&scope("a"), d.excerpts_version("a"), "n1", &data, cx).unwrap();
    });
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        d.check_notes("a", "kernel", Some(&data), cx).unwrap();
        let sent = d.outgoing("a", "kernel", "Relire", cx).unwrap();
        assert_eq!(sent.matches("Review note on").count(), 1);
        assert!(sent.contains("calculs.py → tarifs printemps.py, line 5 (unchanged lines, after side of the session diff "), "{sent}");
        assert!(sent.ends_with("Garder la ligne"));
    });
}

// AC-10.3 et SC-010 : retrait de la première note, relance, puis le fichier restant a bougé. La
// note retirée ne revient pas ; l'autre est signalée et bloque l'envoi jusqu'au rattachement
// explicite ; un seul message contient la note et l'erreur, rien ne revient après l'envoi.
#[gpui_kit::test]
fn retrait_relance_deplacement_et_rattachement_explicite(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let diff = changes(HEAD, vec![file_a(0), file_b(0)]);
    let first = drafts.update(cx, |d, cx| {
        let first = d.add_note(&scope("a"), 0, &diff, "src/a.rs", (1, 5), "Nommer mieux", cx).unwrap().0;
        d.add_note(&scope("a"), 1, &diff, "src/b.rs", (3, 1), "Pourquoi retirer ?", cx).unwrap();
        d.add_excerpt(&scope("a"), 2, term_capture(), None, cx).unwrap();
        d.remove_excerpt(&scope("a"), 3, &first, cx).unwrap();
        first
    });
    restart(cx, &drafts);
    assert_eq!(kinds(&drafts, cx, "a"), ["src/b.rs lines 20–22 (before)", "extrait Terminal · cargo test"]);
    let moved = changes(MOVED, vec![file_a(0), file_b(10)]);
    drafts.update(cx, |d, cx| {
        assert_eq!(d.outgoing("a", "kernel", "Corrige", cx), Err(ExcerptRefusal::DiffUnavailable), "jamais sans contrôle");
        assert_eq!(d.check_notes("a", "kernel", None, cx), Err(ExcerptRefusal::DiffUnavailable));
        assert_eq!(d.check_notes("a", "kernel", Some(&moved), cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
        assert_eq!(d.outgoing("a", "kernel", "Corrige", cx), Err(ExcerptRefusal::DiffUnavailable));
    });
    // La divergence est gardée : une relance ne la fait pas oublier.
    restart(cx, &drafts);
    let version = drafts.update(cx, |d, cx| {
        assert_eq!(d.check_notes("a", "kernel", Some(&moved), cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
        assert!(d.excerpt_set("a").unwrap().notes().all(|n| n.detached && n.first_line == 20));
        d.excerpts_version("a")
    });
    let id = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().notes().next().unwrap().id.clone());
    assert_ne!(id, first);
    drafts.update(cx, |d, cx| {
        assert_eq!(d.reattach_note(&scope("a"), version - 1, &id, &moved, cx), Err(ExcerptRefusal::StaleVersion { seen: version - 1, current: version }));
        assert_eq!(d.reattach_note(&scope("a"), version, &first, &moved, cx), Err(ExcerptRefusal::Missing), "la note retirée ne revient pas");
        d.reattach_note(&scope("a"), version, &id, &moved, cx).unwrap();
        d.check_notes("a", "kernel", Some(&moved), cx).unwrap();
    });
    let sent = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "Corrige", cx)).unwrap();
    assert_eq!(sent, format!("Corrige\n\n{}\n\n{}", note_b_block(30, 32, MOVED), excerpt_block()));
    assert_eq!(sent.matches("Review note on").count(), 1, "exactement une note conservée");
    assert_eq!(sent.matches("Terminal output").count(), 1, "et un extrait");
    assert!(!sent.contains("Nommer mieux"));
    // Après l'envoi admis, les pièces partent ; elles ne reviennent pas à la relance.
    assert!(drafts.update(cx, |d, cx| d.clear_excerpts("a", cx)));
    restart(cx, &drafts);
    assert!(kinds(&drafts, cx, "a").is_empty());
    assert!(!store.has(StoreName::Drafts, "a#extraits"));
}

// Refus explicites : profil, version vue, autre fil, bornes inconnues, fichier binaire, doublon,
// commentaire vide ; un refus de stockage garde la note en mémoire sans promettre la reprise.
#[gpui_kit::test]
fn refus_profil_version_bornes_et_stockage(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let diff = changes(HEAD, vec![file_a(0), file_b(0)]);
    let id = drafts.update(cx, |d, cx| d.add_note(&scope("a"), 0, &diff, "src/a.rs", (1, 1), "Une", cx)).unwrap().0;
    let mut no_point = diff.clone();
    no_point.checkpoint = None;
    let mut binary = diff.clone();
    binary.files[0].binary = true;
    let bash = DraftScope { profile: "bash".into(), task: "a".into() };
    drafts.update(cx, |d, cx| {
        assert_eq!(d.add_note(&scope("a"), 1, &diff, "src/a.rs", (1, 1), " Une ", cx), Err(ExcerptRefusal::AlreadyAdded));
        assert_eq!(d.add_note(&scope("a"), 0, &diff, "src/a.rs", (2, 2), "x", cx), Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }));
        assert_eq!(
            d.add_note(&bash, 1, &diff, "src/a.rs", (2, 2), "x", cx),
            Err(ExcerptRefusal::OtherProfile { expected: "kernel".into(), found: "bash".into() })
        );
        assert_eq!(d.add_note(&scope("a"), 1, &no_point, "src/a.rs", (2, 2), "x", cx), Err(ExcerptRefusal::NoSessionBounds));
        assert_eq!(d.add_note(&scope("a"), 1, &binary, "src/a.rs", (2, 2), "x", cx), Err(ExcerptRefusal::NotText));
        assert_eq!(d.add_note(&scope("a"), 1, &diff, "src/a.rs", (2, 2), "  ", cx), Err(ExcerptRefusal::Empty));
        assert_eq!(d.edit_note(&scope("a"), 1, &id, "\n", cx), Err(ExcerptRefusal::Empty));
        assert_eq!(d.check_notes("a", "bash", Some(&diff), cx), Ok(()), "les notes correspondent au diff");
        assert_eq!(
            d.outgoing("a", "bash", "", cx),
            Err(ExcerptRefusal::OtherProfile { expected: "kernel".into(), found: "bash".into() }),
            "rien ne part sous un autre profil"
        );
        d.edit_note(&scope("a"), 1, &id, "  Une seule ligne  ", cx).unwrap();
        assert_eq!(d.excerpt_set("a").unwrap().notes().next().unwrap().comment, "Une seule ligne");
        assert_eq!(d.excerpts_version("a"), 2);
    });
    assert_eq!(entry_puts(&store, "a"), 2);
    store.set_failing(Some("disque plein"));
    let (_, saved) = drafts.update(cx, |d, cx| d.add_note(&scope("a"), 2, &diff, "src/b.rs", (1, 3), "Plus tard", cx)).unwrap();
    assert_eq!(saved, Saved::MemoryOnly("disque plein".into()));
    assert!(drafts.read_with(cx, |d, _| !d.excerpts_saved("a")));
    assert_eq!(kinds(&drafts, cx, "a").len(), 2, "gardée en mémoire");
    store.set_failing(None);
    cx.quit();
    assert_eq!(stored(&store, "a#extraits").unwrap()["pieces"].as_array().unwrap().len(), 2, "écrite à la fermeture");
}

// T050 : la fiche de note porte sa version. Une ancienne note en texte libre et un ancien lot
// d'extraits se relisent tels quels ; une fiche plus récente reste une pièce inconnue (aperçu,
// jamais envoyée) ; une fiche abîmée rend le lot illisible sans l'écraser ; un lot dont une seule
// note a divergé ne détache que celle-là.
#[gpui_kit::test]
fn fiches_versionnees_texte_libre_et_lot_partiellement_modifie(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let old_text = "À relire\n\nReview of src/a.rs:13 (after)\nVérifie ce cas";
    store.put(StoreName::Drafts, "a", &json!({"text": old_text, "files": []})).unwrap();
    let diff = changes(HEAD, vec![file_a(0), file_b(0)]);
    // Un lot écrit par cette version : extrait puis deux notes.
    drafts.update(cx, |d, cx| {
        d.add_excerpt(&scope("a"), 0, term_capture(), None, cx).unwrap();
        d.add_note(&scope("a"), 1, &diff, "src/a.rs", (1, 5), "Nommer mieux", cx).unwrap();
        d.add_note(&scope("a"), 2, &diff, "src/b.rs", (1, 3), "Pourquoi retirer ?", cx).unwrap();
    });
    let saved = stored(&store, "a#extraits").unwrap();
    assert_eq!(saved["format"], json!(1));
    assert_eq!(saved["pieces"][1]["type"], json!("reviewNote"));
    assert_eq!(saved["pieces"][1]["noteFormat"], json!(1));
    assert_eq!(saved["pieces"][1]["side"], json!("after"));
    assert!(saved["pieces"][1]["preview"].as_str().unwrap().starts_with("Review note on src/a.rs, lines 8-12"));
    restart(cx, &drafts);
    // L'ancienne note en texte libre reste lisible, sans réinterprétation ni doublon.
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a")), Draft::text(old_text));
    // Seul src/b.rs a bougé : une note sur deux est détachée.
    let partly = changes(MOVED, vec![file_a(0), file_b(10)]);
    drafts.update(cx, |d, cx| {
        // Les bornes ont changé pour tout le diff : la version diverge pour les deux notes.
        assert_eq!(d.check_notes("a", "kernel", Some(&partly), cx), Err(ExcerptRefusal::NoteDetached { count: 2 }));
        let v = d.excerpts_version("a");
        let ids: Vec<String> = d.excerpt_set("a").unwrap().notes().map(|n| n.id.clone()).collect();
        d.reattach_note(&scope("a"), v, &ids[0], &partly, cx).unwrap();
        assert_eq!(d.check_notes("a", "kernel", Some(&partly), cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
        let notes: Vec<(bool, u32)> = d.excerpt_set("a").unwrap().notes().map(|n| (n.detached, n.first_line)).collect();
        assert_eq!(notes, [(false, 8), (true, 20)], "la note intacte est rattachée à la même plage");
        d.remove_excerpt(&scope("a"), v + 1, &ids[1], cx).unwrap();
        d.check_notes("a", "kernel", Some(&partly), cx).unwrap();
        let sent = d.outgoing("a", "kernel", old_text, cx).unwrap();
        assert!(sent.starts_with(&format!("{old_text}\n\n{}\n\nReview note on src/a.rs", excerpt_block())), "{sent}");
    });

    // Fiches d'autres versions ou abîmées.
    let mut base = stored(&store, "a#extraits").unwrap();
    base["task"] = json!("b");
    let mut newer = base.clone();
    newer["pieces"][1]["noteFormat"] = json!(notes::NOTE_FORMAT + 1);
    newer["pieces"][1]["anchor"] = json!({"futur": true});
    store.put(StoreName::Drafts, "b#extraits", &newer).unwrap();
    let mut altered = base.clone();
    altered["task"] = json!("c");
    altered["pieces"][1]["excerpt"] = json!("retouché hors d'Inser");
    store.put(StoreName::Drafts, "c#extraits", &altered).unwrap();
    let mut legacy = base.clone();
    legacy["task"] = json!("d");
    legacy["pieces"][1] = json!({"type": "note", "id": "n1", "preview": "ancienne pièce"});
    store.put(StoreName::Drafts, "d#extraits", &legacy).unwrap();
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        let set = d.excerpt_set("b").unwrap();
        assert!(matches!(&set.pieces[1], Piece::Other { kind, preview: Some(p), .. } if kind == "reviewNote" && p.starts_with("Review note on")));
        assert_eq!(d.check_notes("b", "kernel", Some(&partly), cx), Ok(()), "aucune note lisible à vérifier");
        assert_eq!(d.outgoing("b", "kernel", "", cx), Err(ExcerptRefusal::UnknownPiece), "une pièce inconnue ne part pas");
        d.add_excerpt(&scope("b"), d.excerpts_version("b"), term_capture(), None, cx).unwrap();
        assert!(matches!(d.outgoing("c", "kernel", "", cx), Err(ExcerptRefusal::Unreadable { .. })));
        assert!(!d.clear_excerpts("c", cx));
        assert!(matches!(&d.excerpt_set("d").unwrap().pieces[1], Piece::Other { kind, .. } if kind == "note"));
        assert_eq!(d.outgoing("d", "kernel", "", cx), Err(ExcerptRefusal::UnknownPiece));
    });
    assert_eq!(stored(&store, "b#extraits").unwrap()["pieces"][1], newer["pieces"][1], "fiche plus récente gardée telle quelle");
    assert_eq!(stored(&store, "c#extraits").unwrap(), altered, "lot abîmé jamais écrasé");
}

/// Une citation se relit avant envoi comme une note, même après relance. Lui ajouter une
/// remarque par le crayon la transforme en note de portée sans perdre le côté ni l'extrait.
#[gpui_kit::test]
fn citation_persistante_puis_commentee(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let diff = changes(HEAD, vec![file_b(0)]);
    let anchor = Anchor::of_session(&diff).unwrap();
    let scope = scope("a");
    let lines = &diff.files[0].lines;
    let id = drafts.update(cx, |d, cx| {
        let add = |d: &mut DraftsStore, seen, text, cx: &mut Context<DraftsStore>| {
            d.add_shown_note(&scope, seen, &anchor, "src/b.rs", None, lines, (1, 2), text, cx)
        };
        assert_eq!(add(d, 0, Some("  "), cx), Err(ExcerptRefusal::Empty));
        let (id, _) = add(d, 0, None, cx).unwrap();
        assert_eq!(add(d, 1, None, cx), Err(ExcerptRefusal::AlreadyAdded));
        id
    });
    assert_eq!(stored(&store, "a#extraits").unwrap()["pieces"][0]["noteFormat"], json!(3));
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        let (v, read) = d.shown_notes("a").unwrap();
        let n = &read[0];
        assert!(n.is_quote() && n.comment.is_empty() && n.valid());
        assert_eq!((n.side, n.first_line, n.last_line), (NoteSide::Before, 20, 21));
        assert_eq!(d.outgoing("a", "kernel", "", cx), Err(ExcerptRefusal::DiffUnavailable));
        let same = Found::Same { base: BASE.into(), head: HEAD.into() };
        d.apply_reading(&scope, v, vec![(id.clone(), Ok(same))], cx).unwrap();
        d.check_notes("a", "kernel", Some(&diff), cx).unwrap();
        let composed = d.outgoing("a", "kernel", "Relis", cx).unwrap();
        assert_eq!(composed, format!("Relis\n\n{}", notes::note_block(n)));
        assert_eq!(d.edit_note(&scope, v, &id, " ", cx), Err(ExcerptRefusal::Empty));
        d.edit_note(&scope, v, &id, "Pourquoi ?", cx).unwrap();
        assert_eq!(d.outgoing("a", "kernel", "", cx), Err(ExcerptRefusal::DiffUnavailable));
    });
    restart(cx, &drafts);
    drafts.read_with(cx, |d, _| {
        let (_, notes) = d.shown_notes("a").unwrap();
        let n = &notes[0];
        assert_eq!((n.note_format, n.side), (shown::SHOWN_FORMAT, NoteSide::Before));
        assert_eq!((n.comment.as_str(), n.excerpt.as_str()), ("Pourquoi ?", "retrait 1\nretrait 2"));
    });
}

/// Lecteur de sources US08 déterministe : le message cité, lisible ou devenu privé.
struct QuoteSource(std::cell::Cell<bool>);

impl SourceReader for QuoteSource {
    fn message(&self, task: &str, seq: i64) -> crate::compose::references::Access<crate::compose::references::MessageSnapshot> {
        use crate::compose::references::Access;
        if !self.0.get() {
            return Access::Private;
        }
        match (task, seq) {
            ("t-src", 7) => Access::Readable(quoted_message()),
            _ => Access::Missing,
        }
    }

    fn pull(&self, _: &crate::compose::references::PullKey) -> crate::compose::references::Access<crate::compose::references::PullSnapshot> {
        crate::compose::references::Access::Missing
    }
}

const PROJECT: &str = "/tmp/projet";

fn quoted_message() -> crate::compose::references::MessageSnapshot {
    crate::compose::references::MessageSnapshot {
        task: "t-src".into(),
        seq: 7,
        project: Some(PROJECT.into()),
        place: "projet".into(),
        origin: PROJECT.into(),
        title: "Décision".into(),
        author: "assistant".into(),
        text: "On garde le cache côté serveur.".into(),
        archived: false,
    }
}

// Fusion US08 + US10 : une note, une référence consultable et un extrait dans le même lot, dans
// l'ordre choisi. Relus après une relance avec leurs types ; l'envoi vérifié des références exige
// aussi le contrôle des notes ; une source devenue privée ou une note détachée bloquent l'envoi
// sans retirer ni réordonner aucune pièce.
#[gpui_kit::test]
fn notes_et_references_us08_dans_un_meme_lot(cx: &mut TestAppContext) {
    let (drafts, _store) = setup(cx);
    let diff = changes(HEAD, vec![file_a(0), file_b(0)]);
    let source = QuoteSource(std::cell::Cell::new(true));
    let reference = crate::compose::references::quote(&quoted_message(), None, "kernel", Some(PROJECT), false).unwrap();
    drafts.update(cx, |d, cx| {
        d.add_note(&scope("a"), 0, &diff, "src/b.rs", (3, 1), "Pourquoi retirer ?", cx).unwrap();
        d.add_reference(&scope("a"), 1, reference, Some(PROJECT), &source, cx).unwrap();
        d.add_excerpt(&scope("a"), 2, term_capture(), None, cx).unwrap();
    });
    restart(cx, &drafts);
    let shown = kinds(&drafts, cx, "a");
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0], "src/b.rs lines 20–22 (before)");
    assert!(shown[1].starts_with("référence r"), "{shown:?}");
    assert_eq!(shown[2], "extrait Terminal · cargo test");
    let send = |d: &mut DraftsStore, cx: &mut Context<DraftsStore>| d.outgoing_checked("a", "kernel", "Corrige", Some(PROJECT), &source, cx);
    drafts.update(cx, |d, cx| {
        assert_eq!(send(d, cx), Err(ExcerptRefusal::DiffUnavailable), "pas d'envoi de référence sans contrôle des notes");
        d.check_notes("a", "kernel", Some(&diff), cx).unwrap();
        let sent = send(d, cx).unwrap();
        let (note, quote, excerpt) = (
            sent.find("Review note on src/b.rs").unwrap(),
            sent.find("On garde le cache côté serveur.").unwrap(),
            sent.find("Terminal output of `cargo test`").unwrap(),
        );
        assert!(sent.starts_with("Corrige\n\n") && note < quote && quote < excerpt, "{sent}");
        assert_eq!(sent.matches("Review note on").count(), 1);
    });
    // Source devenue privée : rien ne part, les trois pièces restent dans le même ordre.
    source.0.set(false);
    let version = drafts.read_with(cx, |d, _| d.excerpts_version("a"));
    drafts.update(cx, |d, cx| assert!(matches!(send(d, cx), Err(ExcerptRefusal::Reference(_)))));
    assert_eq!(kinds(&drafts, cx, "a"), shown);
    assert_eq!(drafts.read_with(cx, |d, _| d.excerpts_version("a")), version, "aucune écriture");
    // Source rétablie, mais le diff a bougé : la note se détache, la référence n'est pas touchée.
    source.0.set(true);
    let moved = changes(MOVED, vec![file_a(0), file_b(10)]);
    drafts.update(cx, |d, cx| {
        assert_eq!(d.check_notes("a", "kernel", Some(&moved), cx), Err(ExcerptRefusal::NoteDetached { count: 1 }));
        assert_eq!(send(d, cx), Err(ExcerptRefusal::DiffUnavailable));
        let set = d.excerpt_set("a").unwrap();
        assert_eq!(set.references().count(), 1);
        assert!(d.reference_checks("a", "kernel", Some(PROJECT), &source).iter().all(|(_, r)| r.is_ok()));
    });
    assert_eq!(kinds(&drafts, cx, "a"), shown);
}
