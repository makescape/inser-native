//! T245 (US47) : type inconnu, source volumineuse, deux états de filtre, effet refusé, format
//! incompatible, reprise de l'état d'un lecteur. Bibliothèque jetable, contenu synthétique.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use inser_core::i18n::{Language, with_language};
use inser_core::store::library::{DraftPiece, Source, VersionAuthority};

use super::fixture::{self, Seeded};
use super::*;
use crate::review::tabs::document::{
    Body, Capabilities, Decision, Isolation, Mode, Outcome, Refusal, RequestKind, capabilities, export_view, filter_choices, parse, static_text,
};

struct Lab {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    s: Seeded,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    Lab { _dir: dir, root, s }
}

/// Chaque fichier de la bibliothèque et son contenu : la preuve qu'une opération n'écrit rien.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(p.strip_prefix(base).unwrap().display().to_string(), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn ready(o: Opening) -> (Revision, BTreeMap<String, ImageBytes>) {
    match o {
        Opening::Ready { revision, images } => (revision, images),
        Opening::Fallback(f) => panic!("repli inattendu : {f:?}"),
    }
}

fn fallback(o: Opening) -> Fallback {
    match o {
        Opening::Fallback(f) => f,
        Opening::Ready { .. } => panic!("rendu inattendu"),
    }
}

#[test]
fn us47_unknown_block_is_isolated_with_reason_and_the_rest_stays_readable() {
    let l = lab();
    let (rev, images) = ready(open_version(&l.s.owner, &l.s.report.id).unwrap());
    assert_eq!(rev.format(), 1);
    assert_eq!(rev.blocks().iter().map(|b| b.body.kind()).collect::<Vec<_>>(), ["text", "table", "series", "image", "form", "form", "map"]);
    assert_eq!(rev.isolated().collect::<Vec<_>>(), [("carte", Isolation::UnknownType)]);
    assert_eq!(images["courbe.png"].bytes.as_slice(), fixture::IMAGE);
    let en = with_language(Language::English, || static_text(&rev));
    assert!(en.contains("[Block carte (map) isolated: Unsupported block type]"), "{en}");
    assert!(en.contains("Site | Capteur | Statut | Valeur") && en.contains("Est | T6 | ok | 22"), "{en}");
    let fr = with_language(Language::French, || static_text(&rev));
    assert!(fr.contains("[Bloc carte (map) isolé : Type de bloc non pris en charge]"), "{fr}");
    assert!(fr.contains("Demande d’action : Utiliser l’outil mesure.relancer. Rien ne se fait sans ta décision."), "{fr}");

    // Code actif, adresse ou balisage : jamais interprétés, isolés.
    let hostile = r#"{"format":1,"blocks":[
        {"id":"s","type":"script","code":"alert(1)"},
        {"id":"h","type":"html","html":"<iframe src=x>"},
        {"id":"i","type":"image","piece":"https://exemple.invalid/x.png"},
        {"id":"i","type":"text","text":"doublon"},
        {"type":"text","text":"sans id"},
        {"id":"ok","type":"text","text":"lisible"}]}"#;
    let Parsed::Ready(rev) = parse(&Meta { version: "v", number: 1, title: "t" }, hostile.as_bytes()) else { panic!() };
    let reasons: Vec<_> = rev.isolated().map(|(_, r)| r).collect();
    assert_eq!(reasons, [Isolation::UnknownType, Isolation::UnknownType, Isolation::Invalid("piece"), Isolation::DuplicateId, Isolation::Invalid("id")]);
    assert_eq!(rev.block("ok").unwrap().body, Body::Text { text: "lisible".into() });
    assert_eq!(capabilities(&rev), Capabilities::NONE);
}

#[test]
fn us47_large_source_is_never_read_and_offers_a_static_preview() {
    let l = lab();
    let big = format!(r#"{{"format":1,"blocks":[{{"id":"t","type":"text","text":"{}"}}]}}"#, "x".repeat(super::model::MAX_SOURCE_BYTES as usize));
    let mut pieces = fixture::report_pieces(&big);
    pieces.push(DraftPiece { name: REPLY_PIECE.into(), media: "text/markdown".into(), source: Source::Bytes(b"# Rapport\nResume relisible".to_vec()) });
    let v = fixture::publish(&l.s.owner, "m-gros", "Gros rapport", None, pieces).unwrap();
    // Le contenu du document est abîmé sur le disque : s'il était lu, l'empreinte échouerait.
    let sha = &document_piece(&v).unwrap().sha256;
    let object = l.root.join("projects").join(l.s.owner.project().as_str()).join("objects").join(&sha[..2]).join(sha);
    fs::write(&object, b"abime").unwrap();
    let before = snapshot(&l.root);
    let f = fallback(open_version(&l.s.owner, &v.id).unwrap());
    assert!(matches!(f.diagnostic, Diagnostic::TooLarge { size } if size > super::model::MAX_SOURCE_BYTES));
    assert_eq!(f.preview.as_deref(), Some("# Rapport\nResume relisible"));
    let fr = with_language(Language::French, || super::model::fallback_text(&f));
    assert!(fr.contains("Le document est trop volumineux pour l’affichage") && fr.contains("Il n’a pas été lu."), "{fr}");
    assert_eq!(snapshot(&l.root), before);
    // Un tableau hors bornes est isolé, le reste se rend.
    let rows: Vec<String> = (0..=super::model::MAX_ROWS).map(|i| format!("[\"{i}\"]")).collect();
    let src = format!(r#"{{"format":1,"blocks":[{{"id":"t","type":"table","columns":["n"],"rows":[{}]}},{{"id":"x","type":"text","text":"ok"}}]}}"#, rows.join(","));
    let Parsed::Ready(rev) = parse(&Meta { version: "v", number: 1, title: "t" }, src.as_bytes()) else { panic!() };
    assert_eq!(rev.isolated().collect::<Vec<_>>(), [("t", Isolation::TooLarge("rows"))]);
}

#[test]
fn us47_two_readers_filter_differently_and_the_source_is_unchanged() {
    let l = lab();
    let before = snapshot(&l.root);
    let history = l.s.owner.history(&l.s.report.document).unwrap();
    let (rev_a, _) = ready(open_version(&l.s.owner, &l.s.report.id).unwrap());
    let (rev_b, _) = ready(open_version(&l.s.reader, &l.s.report.id).unwrap());
    assert_eq!(rev_a, rev_b);
    let mut book = ReaderBook::default();
    let (a, b) = (l.s.owner.who().as_str().to_owned(), l.s.reader.who().as_str().to_owned());
    let mut sa = book.get(&a, rev_a.version());
    assert_eq!(filter_choices(&rev_a, "mesures", 0).unwrap(), ["Est", "Nord", "Sud"]);
    assert!(sa.toggle_filter(&rev_a, "mesures", 0, "Nord"));
    // La saisie privée d'un formulaire n'apparaît dans aucun export.
    sa.set_field(&rev_a, "relance", "note", "brouillon-prive").unwrap();
    book.put(&a, rev_a.version(), sa);
    let mut sb = book.get(&b, rev_b.version());
    assert!(sb.toggle_filter(&rev_b, "mesures", 2, "alerte"));
    assert!(!sb.toggle_filter(&rev_b, "mesures", 2, "absent"));
    assert!(!sb.toggle_filter(&rev_b, "temperature", 0, "Lundi"));
    book.put(&b, rev_b.version(), sb);

    let (sa, sb) = (book.get(&a, rev_a.version()), book.get(&b, rev_b.version()));
    assert_eq!(sa.visible_rows(&rev_a, "mesures"), [0, 1]);
    assert_eq!(sb.visible_rows(&rev_b, "mesures"), [1, 4]);
    let ea = with_language(Language::French, || export_view(&rev_a, &sa));
    let eb = with_language(Language::English, || export_view(&rev_b, &sb));
    assert_eq!(ea.file_name, "Rapport-de-mesures-synthétique-v1-vue.md");
    assert_eq!(eb.file_name, "Rapport-de-mesures-synthétique-v1-view.md");
    let id = l.s.report.id.as_str();
    assert!(ea.text.contains("Version 1 · format 1") && ea.text.contains(&format!("Identifiant de version : {id}")), "{}", ea.text);
    assert!(ea.text.contains("- Mesures : Site = Nord") && ea.text.contains("Nord | T2 | alerte | 27"), "{}", ea.text);
    assert!(!ea.text.contains("T3") && !ea.text.contains("T5") && !ea.text.contains("brouillon-prive"), "{}", ea.text);
    assert!(eb.text.contains(&format!("Version identifier: {id}")) && eb.text.contains("- Mesures : Statut = alerte"), "{}", eb.text);
    assert!(eb.text.contains("Est | T5 | alerte | 29.5") && !eb.text.contains("T1 |"), "{}", eb.text);
    assert!(eb.text.contains("Exported view. The source document is unchanged."));

    // La source, l'historique et la révision relue sont intacts.
    assert_eq!(snapshot(&l.root), before);
    assert_eq!(l.s.owner.history(&l.s.report.document).unwrap(), history);
    let (again, _) = ready(open_version(&l.s.reader, &l.s.report.id).unwrap());
    assert_eq!(again, rev_a);
    assert_eq!(ReaderState::default().visible_rows(&again, "mesures").len(), 6);
}

#[test]
fn us47_refused_action_has_zero_effect_and_the_author_cannot_raise_rights() {
    let l = lab();
    let (rev, _) = ready(open_version(&l.s.reader, &l.s.report.id).unwrap());
    let before = snapshot(&l.root);
    let mut st = ReaderState::default();
    assert_eq!(st.set_field(&rev, "relance", "site", "Ouest"), Err(Refusal::NotAnOption("site".into())));
    assert_eq!(st.set_field(&rev, "relance", "note", &"x".repeat(121)), Err(Refusal::TooLong("note".into())));
    assert_eq!(st.set_field(&rev, "relance", "mode", "auto"), Err(Refusal::UnknownField("mode".into())));
    st.set_field(&rev, "relance", "site", "Sud").unwrap();
    // « approved: true » dans la source ne vaut rien : la demande attend une décision.
    let req = st.request(&rev, "relance").unwrap();
    assert_eq!(req.kind, RequestKind::Tool { name: "mesure.relancer".into() });
    assert_eq!(st.pending(), Some(&req));
    assert_eq!(st.decide(&rev, &req.id, Decision::Refused), Outcome::Refused);
    assert_eq!(st.pending(), None);
    assert_eq!(st.decide(&rev, &req.id, Decision::Forwarded), Outcome::AlreadyDecided(Decision::Refused));
    assert_eq!(st.request(&rev, "relance"), Err(Refusal::AlreadyDecided(Decision::Refused)));
    let refusal = with_language(Language::French, || Refusal::AlreadyDecided(Decision::Refused).label());
    assert_eq!(refusal, "Tu as déjà refusé cette demande.");
    assert_eq!(snapshot(&l.root), before, "un refus n'écrit rien");
    // Le contenu reste consultable, en mode statique aussi.
    st.mode = Mode::Static;
    assert!(static_text(&rev).contains("Relancer une mesure"));

    // Publication transmise une fois : un message ordinaire, sans droit, jamais deux fois.
    let publish = st.request(&rev, "publier").unwrap();
    assert_eq!(publish.kind, RequestKind::Publish { target: "espace partagé fictif".into() });
    let Outcome::Forward(h) = with_language(Language::French, || st.decide(&rev, &publish.id, Decision::Forwarded)) else { panic!() };
    assert!(h.prompt.starts_with("Le document « Rapport de mesures synthétique » (version 1) demande : Publier vers espace partagé fictif."), "{}", h.prompt);
    assert!(h.prompt.contains("Les autorisations habituelles s’appliquent."));
    assert_eq!(st.decide(&rev, &publish.id, Decision::Forwarded), Outcome::AlreadyDecided(Decision::Forwarded));
    assert_eq!(st.decide(&rev, "inconnue", Decision::Forwarded), Outcome::Unknown);
    assert_eq!(snapshot(&l.root), before, "transmettre ne publie rien");
    // Le lecteur ne gagne aucun droit d'écriture par le document.
    let denied = fixture::publish(&l.s.reader, "m-x", "Tentative", None, fixture::report_pieces(fixture::SOURCE)).unwrap_err();
    assert!(matches!(denied, LibraryError::Denied(_)), "{denied:?}");
    assert_eq!(capabilities(&rev), Capabilities::NONE);
}

#[test]
fn us47_incompatible_version_falls_back_and_previous_versions_and_notes_stay() {
    let l = lab();
    let (v1, _) = ready(open_version(&l.s.owner, &l.s.report.id).unwrap());
    let mut book = ReaderBook::default();
    let me = l.s.owner.who().as_str().to_owned();
    let mut st = book.get(&me, v1.version());
    st.toggle_filter(&v1, "mesures", 0, "Sud");
    st.focus = 3;
    book.put(&me, v1.version(), st.clone());

    let f = fallback(open_version(&l.s.owner, &l.s.incompatible.id).unwrap());
    assert_eq!(f.diagnostic, Diagnostic::Incompatible { found: 2 });
    assert_eq!(f.number, 2);
    assert!(f.preview.as_deref().unwrap().contains("Texte relisible du format 2."));
    let en = with_language(Language::English, || f.diagnostic.label());
    assert_eq!(en, "Document format 2 isn’t supported by this version of Inser (format 1). Static preview below.");
    // La version précédente, son état et l'historique restent.
    assert_eq!(book.get(&me, v1.version()), st);
    assert_eq!(book.get(&me, l.s.incompatible.id.as_str()), ReaderState::default());
    assert_eq!(l.s.owner.history(&l.s.report.document).unwrap().len(), 2);
    assert_eq!(ready(open_version(&l.s.owner, &l.s.report.id).unwrap()).0, v1);
    // Une réponse sans document : un aperçu de son texte.
    let plain = fallback(open_version(&l.s.owner, &l.s.reply_only.id).unwrap());
    assert_eq!((plain.diagnostic, plain.preview.as_deref()), (Diagnostic::NotADocument, Some("# Note\nPas de document.")));
    // Source abîmée : diagnostic, pas de plantage.
    let Parsed::Fallback(bad) = parse(&Meta { version: "v", number: 1, title: "t" }, b"{pas du json") else { panic!() };
    assert!(matches!(bad.diagnostic, Diagnostic::Unreadable(_)));
}

#[test]
fn us47_links_reach_the_origin_message_and_reader_state_resumes() {
    let l = lab();
    let links = links_for_thread(&l.s.reader, fixture::TASK).unwrap();
    assert_eq!(links.keys().collect::<Vec<_>>(), [fixture::MESSAGE]);
    assert_eq!(links[fixture::MESSAGE].iter().map(|k| k.number).collect::<Vec<_>>(), [1, 2]);
    assert!(links_for_thread(&l.s.reader, "autre-session").unwrap().is_empty());
    // Un accès retiré : plus aucun lien, plus aucune ouverture.
    l.s.owner.library().revoke(l.s.owner.who(), l.s.owner.project(), l.s.reader.who()).unwrap();
    assert!(matches!(links_for_thread(&l.s.reader, fixture::TASK), Err(LibraryError::Denied(_))));
    assert!(matches!(open_version(&l.s.reader, &l.s.report.id), Err(LibraryError::Denied(_))));

    // Reprise : l'état d'un lecteur revient tel quel, celui d'un autre reste séparé.
    let (rev, _) = ready(open_version(&l.s.owner, &l.s.report.id).unwrap());
    let mut book = ReaderBook::default();
    let mut st = book.get("a", rev.version());
    st.step_focus(&rev, 99);
    assert_eq!(st.focus, rev.blocks().len() - 1);
    st.step_focus(&rev, -2);
    let req = st.request(&rev, "relance").unwrap();
    book.put("a", rev.version(), st);
    let resumed = book.get("a", rev.version());
    assert_eq!(resumed.pending(), Some(&req), "une demande interrompue attend toujours, sans être envoyée");
    assert_eq!(resumed.focus, rev.blocks().len() - 3);
    assert_eq!(book.get("b", rev.version()), ReaderState::default());
    book.forget_reader("a");
    assert!(book.is_empty());
    // Une recette ne réutilise jamais un dossier existant.
    assert!(matches!(fixture::seed(&l.root), Err(LibraryError::Exists(_))));
    let _ = l.s.owner.library().version(l.s.owner.who(), l.s.owner.project(), &l.s.report.id).unwrap();
}
