//! T240 et T242 (US46) : la bibliothèque alimentée par un double du fil existant. Deux éditions
//! concurrentes, une source absente, la restauration additive, la lecture après archivage,
//! la vérification des contenus à l'entrée et à l'export, l'interruption et l'accès retiré.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use inser_core::i18n::{Language, with_language};
use inser_core::store::library::{Access, Fault, Library, LibraryError, Origin, PieceChange, ProfileId, Role, Stage};

use super::library::*;
use crate::harness::ImageRef;
use crate::thread::rows::{AssistantRow, Row, UserRow};

const TASK: &str = "t-fictive";
const FOLDER: &str = "/fictif/projet-bibliotheque";

/// Le double du fil : un tour, sa réponse et les images que l'agent s'est montrées.
fn thread(reply_id: &str, text: &str, shown: Vec<ImageRef>) -> Vec<Row> {
    vec![
        Row::User(UserRow { id: format!("u-{reply_id}"), ts: 1, text: "Fais le rapport".into(), quoted: None, origin: None }),
        Row::Assistant(AssistantRow { id: reply_id.into(), ts: 2, text: text.into(), progress: false, shown }),
    ]
}

fn reply(rows: &[Row]) -> &AssistantRow {
    rows.iter().rev().find_map(|r| if let Row::Assistant(a) = r { Some(a) } else { None }).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    inser_core::store::library::fingerprint(bytes)
}

fn image(path: Option<&Path>, bytes: &[u8]) -> ImageRef {
    ImageRef { sha256: sha(bytes), mime_type: "image/png".into(), width: 4, height: 3, label: None, path: path.map(|p| p.display().to_string()) }
}

struct Lab {
    dir: tempfile::TempDir,
    session: LibrarySession,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let lib = Arc::new(Library::open(&dir.path().join("library")).unwrap());
    let session = LibrarySession::open(lib, FOLDER).unwrap();
    Lab { dir, session }
}

fn choice(title: &str, target: Target) -> SaveChoice {
    SaveChoice { title: title.into(), category: "rapports".into(), access: Access::Project, target }
}

#[test]
fn library_two_versions_archive_then_restore_keeps_three_readable_versions() {
    let l = lab();
    let work = l.dir.path().join("session");
    fs::create_dir(&work).unwrap();
    let figure = work.join("courbe.png");
    fs::write(&figure, b"courbe v1").unwrap();
    let first = thread("m1", "# Rapport\nPremière version", vec![image(Some(&figure), b"courbe v1")]);
    assert_eq!(default_title(reply(&first)), "Rapport");
    let v1 = l.session.save_reply(TASK, reply(&first), &choice("Rapport", Target::NewDocument)).unwrap().version;
    assert_eq!(v1.pieces.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["reply.md", "courbe.png"]);
    assert_eq!(v1.origin, Origin::Thread { task: TASK.into(), message: "m1".into() });
    let second = thread("m2", "# Rapport\nDeuxième version\navec un ajout", vec![]);
    let target = Target::NewVersion { document: v1.document.clone(), parent: v1.id.clone() };
    let v2 = l.session.save_reply(TASK, reply(&second), &choice("Rapport", target)).unwrap().version;

    // Archivage : le fil et ses fichiers disparaissent.
    drop((first, second));
    fs::remove_dir_all(&work).unwrap();

    let found = l.session.search("rapport v1").unwrap();
    assert_eq!(found.len(), 1);
    let restored = l.session.restore(&found[0].version, &v2.id).unwrap();
    assert_eq!(with_language(Language::French, || notice_for_published(&restored).text), "Version 1 restaurée en version 3.");
    assert_eq!(with_language(Language::English, || notice_for_published(&restored).text), "Version 1 restored as version 3.");
    let v3 = restored.version;
    assert_eq!((v3.number, v3.parent.as_ref(), v3.access), (3, Some(&v2.id), Access::Private));
    // Un double clic sur la même base vue n'ajoute rien ; une base dépassée est une collision.
    assert!(l.session.restore(&v1, &v2.id).unwrap().deduplicated);
    assert_eq!(l.session.restore(&v2, &v2.id).unwrap_err().kind(), "conflict");
    let history = l.session.history(&v1.document).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(l.session.read_text(&v1.id, REPLY_PIECE).unwrap(), "# Rapport\nPremière version");
    assert_eq!(l.session.read_text(&v2.id, REPLY_PIECE).unwrap(), "# Rapport\nDeuxième version\navec un ajout");
    // Empreintes des trois contenus : la troisième reprend la première.
    assert_eq!(v3.pieces, v1.pieces);
    assert_ne!(v2.pieces[0].sha256, v1.pieces[0].sha256);

    let cmp = l.session.compare(&v1.id, &v2.id).unwrap();
    assert_eq!(cmp.text, vec![TextDelta { name: REPLY_PIECE.into(), added: 2, removed: 1 }]);
    assert_eq!(with_language(Language::French, || comparison_lines(&cmp)), ["reply.md · modifiée · +2 −1", "courbe.png · retirée"]);
    assert_eq!(with_language(Language::English, || comparison_lines(&cmp)), ["reply.md · changed · +2 −1", "courbe.png · removed"]);

    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    let exported = l.session.export(&v1.id, &out).unwrap();
    assert_eq!(fs::read(exported.join("courbe.png")).unwrap(), b"courbe v1");
    assert_eq!(sha(&fs::read(exported.join(REPLY_PIECE)).unwrap()), v1.pieces[0].sha256);
}

#[test]
fn library_two_authors_on_same_base_get_compare_or_variant_without_overwrite() {
    let l = lab();
    let v1 = l.session.save_reply(TASK, reply(&thread("m1", "base", vec![])), &choice("Note", Target::NewDocument)).unwrap().version;
    // Second poste : même autorité, profil distinct, rôle accordé par le propriétaire.
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.session.library().grant(l.session.who(), l.session.project(), &colleague, Role::Writer).unwrap();
    let other_device = Arc::new(Library::open(l.session.library().root()).unwrap());
    let other = LibrarySession::with_profile(other_device, colleague, l.session.project().clone());

    let on_base = Target::NewVersion { document: v1.document.clone(), parent: v1.id.clone() };
    let mine = l.session.save_reply(TASK, reply(&thread("m2", "base\nédition A", vec![])), &choice("Note", on_base.clone())).unwrap().version;
    let err = other.save_reply("t-autre", reply(&thread("m3", "édition B", vec![])), &choice("Note", on_base)).unwrap_err();
    let notice = with_language(Language::French, || notice_for_error(&err));
    assert_eq!(notice.offers, [Offer::Compare, Offer::SaveOnHead, Offer::SaveVariant]);
    assert!(notice.text.contains("Compare, ou enregistre la tienne en variante"));
    assert_eq!(with_language(Language::English, || offer_label(Offer::SaveVariant)), "Save as variant");
    let LibraryError::Conflict(conflict) = err else { panic!() };
    assert_eq!(conflict.head.as_ref().unwrap().id, mine.id);
    let diff = inser_core::store::library::diff_pieces(&conflict.head.as_ref().unwrap().pieces, &conflict.staged);
    assert_eq!(diff[0].change, PieceChange::Changed);

    let variant = other.resolve(&conflict, Resolution::Variant).unwrap().version;
    assert_eq!(variant.title, "Note (variant)");
    assert_ne!(variant.document, v1.document);
    assert_eq!(other.read_text(&variant.id, REPLY_PIECE).unwrap(), "édition B");
    let on_head = other.resolve(&conflict, Resolution::OnHead).unwrap().version;
    assert_eq!((on_head.number, on_head.parent.as_ref()), (3, Some(&mine.id)));
    // Rejouée, la même reprise n'ajoute rien.
    assert!(other.resolve(&conflict, Resolution::OnHead).unwrap().deduplicated);
    assert_eq!(l.session.read_text(&mine.id, REPLY_PIECE).unwrap(), "base\nédition A");
    assert_eq!(l.session.history(&v1.document).unwrap().len(), 3);
}

#[test]
fn library_missing_shown_images_are_listed_and_nothing_is_published() {
    let l = lab();
    let v1 = l.session.save_reply(TASK, reply(&thread("m1", "v1", vec![])), &choice("Rapport", Target::NewDocument)).unwrap().version;
    let gone = l.dir.path().join("supprimee.png");
    let rows = thread("m2", "v2", vec![image(None, b"a"), image(Some(&gone), b"b")]);
    let pieces = reply_pieces(reply(&rows));
    assert_eq!(pieces.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["reply.md", "image-1.png", "supprimee.png"]);
    let target = Target::NewVersion { document: v1.document.clone(), parent: v1.id.clone() };
    let err = l.session.save_reply(TASK, reply(&rows), &choice("Rapport", target)).unwrap_err();
    assert_eq!(err, LibraryError::MissingSources(vec!["image-1.png".into(), "supprimee.png".into()]));
    assert_eq!(with_language(Language::French, || notice_for_error(&err).text), "Fichiers source manquants : image-1.png, supprimee.png");
    assert_eq!(with_language(Language::English, || notice_for_error(&err).text), "Missing source files: image-1.png, supprimee.png");
    assert_eq!(l.session.history(&v1.document).unwrap().len(), 1);
}

#[test]
fn library_checks_contents_on_entry_and_on_export() {
    let l = lab();
    let file = l.dir.path().join("figure.png");
    fs::write(&file, b"remplacee apres affichage").unwrap();
    let rows = thread("m1", "texte", vec![image(Some(&file), b"montree")]);
    let err = l.session.save_reply(TASK, reply(&rows), &choice("Figure", Target::NewDocument)).unwrap_err();
    assert_eq!(err, LibraryError::Mismatch(vec!["figure.png".into()]));
    assert!(l.session.documents().unwrap().is_empty());

    fs::write(&file, b"montree").unwrap();
    let v1 = l.session.save_reply(TASK, reply(&rows), &choice("Figure", Target::NewDocument)).unwrap().version;
    // Le contenu stocké est altéré : l'export refuse et ne crée rien.
    let object = l.session.library().root().join("projects").join(l.session.project().as_str()).join("objects").join(&v1.pieces[1].sha256[..2]).join(&v1.pieces[1].sha256);
    fs::write(&object, b"altere").unwrap();
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    assert_eq!(l.session.export(&v1.id, &out).unwrap_err(), LibraryError::Damaged(vec!["figure.png".into()]));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}

#[test]
fn library_interrupted_save_or_lost_access_keeps_last_complete_and_private_results_hidden() {
    let l = lab();
    let v1 = l.session.save_reply(TASK, reply(&thread("m1", "v1 partagée", vec![])), &choice("Rapport", Target::NewDocument)).unwrap().version;
    let private = SaveChoice { access: Access::Private, ..choice("Rapport confidentiel", Target::NewDocument) };
    l.session.save_reply(TASK, reply(&thread("m9", "secret", vec![])), &private).unwrap();

    // Coupure pendant l'enregistrement de la v2 : réouverture, la v1 reste la dernière complète.
    l.session.library().inject(Some(Fault::Interrupted(Stage::Manifest)));
    let rows = thread("m2", "v2 interrompue", vec![]);
    let target = Target::NewVersion { document: v1.document.clone(), parent: v1.id.clone() };
    assert_eq!(l.session.save_reply(TASK, reply(&rows), &choice("Rapport", target.clone())).unwrap_err(), LibraryError::Interrupted);
    let reopened = LibrarySession::open(Arc::new(Library::open(l.session.library().root()).unwrap()), FOLDER).unwrap();
    let docs = reopened.documents().unwrap();
    assert_eq!(docs.iter().find(|d| d.document == v1.document).unwrap().latest.id, v1.id);
    // Rejouer l'enregistrement interrompu publie une seule fois.
    let v2 = reopened.save_reply(TASK, reply(&rows), &choice("Rapport", target.clone())).unwrap();
    assert!(!v2.deduplicated);
    assert!(reopened.save_reply(TASK, reply(&rows), &choice("Rapport", target)).unwrap().deduplicated);

    // Un collègue lecteur ne voit pas le résultat privé ; retiré, il ne voit plus rien.
    let colleague = ProfileId::parse("u-collegue").unwrap();
    reopened.library().grant(reopened.who(), reopened.project(), &colleague, Role::Reader).unwrap();
    let other = LibrarySession::with_profile(Arc::new(Library::open(reopened.library().root()).unwrap()), colleague.clone(), reopened.project().clone());
    assert_eq!(other.search("rapport").unwrap().iter().filter(|e| e.version.title.contains("confidentiel")).count(), 0);
    assert_eq!(other.search("confidentiel").unwrap().len(), 0);
    assert_eq!(other.search("rapport").unwrap().len(), 2);
    reopened.library().revoke(reopened.who(), reopened.project(), &colleague).unwrap();
    let err = other.search("rapport").unwrap_err();
    assert_eq!(with_language(Language::French, || notice_for_error(&err).text), "Tu n’as plus accès à la bibliothèque de ce projet.");
    assert_eq!(with_language(Language::English, || notice_for_error(&err).text), "You no longer have access to this project’s library.");
    assert_eq!(reopened.read_text(&v1.id, REPLY_PIECE).unwrap(), "v1 partagée");
}

#[test]
fn library_presentation_shows_author_origin_access_and_date_in_both_languages() {
    let l = lab();
    let v1 = l.session.save_reply(TASK, reply(&thread("m1", "x", vec![])), &choice("Rapport", Target::NewDocument)).unwrap().version;
    let fr = with_language(Language::French, || version_caption(&v1, l.session.who()));
    assert!(fr.starts_with("v1 · Toi · ") && fr.ends_with(" · Membres du projet"), "{fr}");
    let en = with_language(Language::English, || version_caption(&v1, &ProfileId::parse("u-autre").unwrap()));
    assert!(en.contains(" · Member u") && en.ends_with(" · Project members"), "{en}");
    assert_eq!(date_label(v1.created_ms).len(), 16);
    assert_eq!(with_language(Language::French, || origin_label(&v1.origin)), "Depuis une réponse de session");
    assert_eq!(with_language(Language::French, || variant_title("Note")), "Note (variante)");
    assert_eq!(default_title(reply(&thread("m", "\n\n", vec![]))), "Session result");
    assert_eq!(line_delta("a\nb\nc", "a\nc\nd"), (1, 1));
}
