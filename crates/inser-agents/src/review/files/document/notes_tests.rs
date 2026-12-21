//! US47 · Annotations privées du lecteur (« filtres et annotations », AC-47.3 « les notes …
//! restent intactes ») : une note par bloc, bornée, propre au lecteur et à la version, jamais
//! écrite dans la bibliothèque ni dans un export. Bibliothèque jetable, contenu synthétique.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use inser_core::i18n::{Language, with_language};

use super::fixture;
use super::*;
use crate::review::tabs::document::{MAX_NOTE, Refusal, export_view};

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

#[test]
fn us47_reader_notes_are_private_bounded_never_exported_and_leave_the_source_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let before = snapshot(&root);
    let history = s.owner.history(&s.report.document).unwrap();
    let opening = open_version(&s.owner, &s.report.id).unwrap();
    let rev = opening.revision().unwrap().clone();
    let (a, b) = (s.owner.who().as_str().to_owned(), s.reader.who().as_str().to_owned());
    let mut book = ReaderBook::default();

    let mut sa = book.get(&a, rev.version());
    sa.toggle_filter(&rev, "mesures", 0, "Nord");
    let key = sa.view_key();
    let export_before = export_view(&rev, &sa);
    // Une note par bloc ; les caractères de contrôle sont retirés, le texte est gardé tel quel.
    sa.annotate(&rev, "mesures", "  T2 à revérifier\u{7}  ").unwrap();
    sa.annotate(&rev, "temperature", "pic mardi").unwrap();
    assert_eq!(sa.note("mesures"), Some("T2 à revérifier"));
    sa.annotate(&rev, "intro", "contexte").unwrap();
    assert_eq!(sa.notes_in(&rev).collect::<Vec<_>>(), [("intro", "contexte"), ("mesures", "T2 à revérifier"), ("temperature", "pic mardi")], "dans l'ordre des blocs");
    assert_eq!(sa.notes().count(), 3);
    sa.annotate(&rev, "intro", "").unwrap();
    // Bornes et refus : rien ne change.
    let snap = sa.clone();
    assert_eq!(sa.annotate(&rev, "absent", "x"), Err(Refusal::UnknownBlock("absent".into())));
    assert_eq!(sa.annotate(&rev, "mesures", &"x".repeat(MAX_NOTE + 1)), Err(Refusal::NoteTooLong));
    assert_eq!(sa, snap);
    let en = with_language(Language::English, || Refusal::NoteTooLong.label());
    let fr = with_language(Language::French, || Refusal::UnknownBlock("absent".into()).label());
    assert_eq!(en, format!("A note is limited to {MAX_NOTE} characters."));
    assert_eq!(fr, "Bloc inconnu : absent.");
    // Une note vide la retire.
    sa.annotate(&rev, "temperature", "   ").unwrap();
    assert_eq!(sa.note("temperature"), None);
    // Une note ne change ni la vue exportée ni sa clé : elle n'apparaît dans aucun export.
    assert_eq!(sa.view_key(), key);
    let export = export_view(&rev, &sa);
    assert_eq!(export, export_before);
    assert!(!export.text.contains("revérifier"), "{}", export.text);
    let save = prepare_save(&a, &opening, &sa);
    assert!(!String::from_utf8_lossy(save.bytes()).contains("revérifier"));
    book.put(&a, rev.version(), sa);

    // L'autre lecteur ne voit pas la note ; ses notes à lui restent séparées.
    let mut sb = book.get(&b, rev.version());
    assert_eq!(sb.note("mesures"), None);
    sb.annotate(&rev, "mesures", "note de la lectrice").unwrap();
    book.put(&b, rev.version(), sb);
    assert_eq!(book.get(&a, rev.version()).note("mesures"), Some("T2 à revérifier"));

    // Le contenu d'origine, l'historique et la révision relue sont intacts.
    assert_eq!(snapshot(&root), before, "une note n'écrit rien dans la bibliothèque");
    assert_eq!(s.owner.history(&s.report.document).unwrap(), history);
    assert_eq!(open_version(&s.reader, &s.report.id).unwrap().revision(), Some(&rev));
}

#[test]
fn us47_notes_of_previous_versions_stay_when_a_version_is_incompatible_or_fails() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let s = fixture::seed(&root).unwrap();
    let me = s.owner.who().as_str().to_owned();
    let v1 = open_version(&s.owner, &s.report.id).unwrap().revision().unwrap().clone();
    let mut book = ReaderBook::default();
    let mut st = book.get(&me, v1.version());
    st.annotate(&v1, "carte", "bloc inconnu : à signaler").unwrap();
    book.put(&me, v1.version(), st.clone());

    // La version 2 est incompatible : repli, et l'état de la v1 (notes comprises) reste intact.
    let v2 = open_version(&s.owner, &s.incompatible.id).unwrap();
    assert!(v2.revision().is_none());
    assert_eq!(book.get(&me, v2.version()).notes().count(), 0);
    assert_eq!(book.get(&me, v1.version()), st);
    // Une source abîmée (rendu impossible) : diagnostic, et rien de la v1 ne bouge.
    let Parsed::Fallback(_) = model::parse(&Meta { version: "v-abime", number: 3, title: "t" }, b"{abime") else { panic!() };
    assert_eq!(book.get(&me, v1.version()).note("carte"), Some("bloc inconnu : à signaler"));
    // Reprise : on revient au fil, on rouvre la v1 : la note est là, la version aussi.
    let again = open_version(&s.owner, &s.report.id).unwrap();
    assert_eq!(again.revision(), Some(&v1));
    assert_eq!(book.get(&me, again.version()).note("carte"), Some("bloc inconnu : à signaler"));
    assert_eq!(s.owner.history(&s.report.document).unwrap().len(), 2);
}
