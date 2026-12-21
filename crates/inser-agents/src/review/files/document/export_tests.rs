//! US47 · « Enregistrer l'export… » côté logique : vue figée liée au lecteur, à la version et aux
//! filtres ; export versionné ; aucune donnée privée non sélectionnée ; dossier privé par profil ;
//! refus sans écriture. Bibliothèque jetable et dossiers temporaires neufs.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use inser_core::i18n::{Language, with_language};
use inser_core::store::document_export::{EXPORTS_DIR, ExportError};

use super::fixture::{self, Seeded};
use super::*;
use crate::review::tabs::document::{SaveRefusal, VIEW_EXPORT_FORMAT};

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
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

struct Lab {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    out: std::path::PathBuf,
    s: Seeded,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let out = dir.path().join("choisi");
    fs::create_dir(&out).unwrap();
    let s = fixture::seed(&root).unwrap();
    Lab { _dir: dir, root, out, s }
}

fn rev(o: &Opening) -> &Revision {
    o.revision().expect("rendu interactif attendu")
}

#[test]
fn us47_save_export_two_readers_write_their_own_versioned_view_and_the_source_is_unchanged() {
    let l = lab();
    let before = snapshot(&l.root);
    let (a, b) = (l.s.owner.who().as_str().to_owned(), l.s.reader.who().as_str().to_owned());
    let oa = open_version(&l.s.owner, &l.s.report.id).unwrap();
    let ob = open_version(&l.s.reader, &l.s.report.id).unwrap();
    let (mut sa, mut sb) = (ReaderState::default(), ReaderState::default());
    assert!(sa.toggle_filter(rev(&oa), "mesures", 0, "Nord"));
    assert!(sb.toggle_filter(rev(&ob), "mesures", 2, "alerte"));
    // Données privées non sélectionnées : un brouillon et une demande refusée.
    sa.set_field(rev(&oa), "relance", "note", "brouillon-privé-a").unwrap();
    let req = sa.request(rev(&oa), "relance").unwrap();
    sa.decide(rev(&oa), &req.id, model::Decision::Refused);

    let ra = with_language(Language::English, || prepare_save(&a, &oa, &sa));
    let rb = with_language(Language::French, || prepare_save(&b, &ob, &sb));
    assert_eq!((ra.reader.as_str(), ra.version.as_str()), (a.as_str(), l.s.report.id.as_str()));
    assert_eq!(ra.filters, ["Mesures : Site = Nord"]);
    assert_eq!(rb.filters, ["Mesures : Statut = alerte"]);

    let pa = write_export(&ra, &Destination::Chosen(l.out.join(&ra.export.file_name))).unwrap();
    let pb = write_export(&rb, &Destination::Chosen(l.out.join(&rb.export.file_name))).unwrap();
    assert_ne!(pa, pb);
    let (ta, tb) = (fs::read_to_string(&pa).unwrap(), fs::read_to_string(&pb).unwrap());
    assert_eq!(ta, ra.export.text, "les octets écrits sont ceux de la vue figée");
    for want in [
        format!("Inser view export · format {VIEW_EXPORT_FORMAT}"),
        "Version 1 · format 1".to_owned(),
        format!("Version identifier: {}", l.s.report.id.as_str()),
        "- Mesures : Site = Nord".to_owned(),
        "Nord | T1 | ok | 21.5".to_owned(),
    ] {
        assert!(ta.contains(&want), "{want} absent de\n{ta}");
    }
    for leak in ["Sud | T3", "Est | T5", "brouillon-privé-a", &a, &b] {
        assert!(!ta.contains(leak), "{leak} ne doit pas sortir\n{ta}");
    }
    assert!(tb.contains("Export de vue Inser · format 1") && tb.contains("- Mesures : Statut = alerte") && tb.contains("Est | T5 | alerte"), "{tb}");
    assert!(!tb.contains("Nord | T1") && !tb.contains(&a) && !tb.contains(&b), "{tb}");
    assert!(pb.file_name().unwrap().to_str().unwrap().ends_with("-v1-vue.md"));

    // Source, version et état de l'autre lecteur intacts.
    assert_eq!(snapshot(&l.root), before);
    assert_eq!(open_version(&l.s.owner, &l.s.report.id).unwrap(), oa);
    assert_eq!(sb.visible_rows(rev(&ob), "mesures"), [1, 4]);
}

#[test]
fn us47_save_export_decision_is_bound_to_the_reader_the_version_and_this_instant_of_the_view() {
    let l = lab();
    let a = l.s.owner.who().as_str().to_owned();
    let b = l.s.reader.who().as_str().to_owned();
    let o = open_version(&l.s.owner, &l.s.report.id).unwrap();
    let v2 = open_version(&l.s.owner, &l.s.incompatible.id).unwrap();
    let mut st = ReaderState::default();
    st.toggle_filter(rev(&o), "mesures", 0, "Nord");
    let r = prepare_save(&a, &o, &st);
    assert_eq!(confirm_save(&r, &a, &o, &st), Ok(()));
    assert_eq!(confirm_save(&r, &b, &o, &st), Err(SaveRefusal::OtherReader));
    assert_eq!(confirm_save(&r, &a, &v2, &ReaderState::default()), Err(SaveRefusal::OtherVersion));
    // La vue change pendant le choix de l'emplacement : la décision ne vaut plus.
    st.toggle_filter(rev(&o), "mesures", 0, "Sud");
    assert_eq!(confirm_save(&r, &a, &o, &st), Err(SaveRefusal::ViewChanged));
    // Le mode, le bloc courant ou une décision ne changent pas la vue exportée.
    st.toggle_filter(rev(&o), "mesures", 0, "Sud");
    st.focus = 3;
    st.mode = model::Mode::Static;
    assert_eq!(confirm_save(&r, &a, &o, &st), Ok(()));
    // Changer la langue de l'interface ne change pas la vue : la décision vaut, les octets
    // restent ceux figés à la demande.
    assert_eq!(with_language(Language::French, || confirm_save(&r, &a, &o, &st)), Ok(()));
    assert!(r.export.text.contains("Inser view export · format 1"));
    // Des octets altérés après coup ne passent pas.
    let mut tampered = r.clone();
    tampered.export.text.push_str("Sud | T3 | ok | 19\n");
    assert_eq!(confirm_save(&tampered, &a, &o, &st), Err(SaveRefusal::ViewChanged));
    assert!(snapshot(&l.out).is_empty(), "confirmer ou refuser la décision n'écrit rien");
    assert_eq!(with_language(Language::French, || SaveRefusal::ViewChanged.label()), "La vue a changé depuis la demande. Rien n’a été écrit ; enregistre à nouveau.");
}

#[test]
fn us47_save_export_never_overwrites_and_an_explicit_new_save_resumes() {
    let l = lab();
    let a = l.s.owner.who().as_str().to_owned();
    let o = open_version(&l.s.owner, &l.s.report.id).unwrap();
    let r = prepare_save(&a, &o, &ReaderState::default());
    let target = l.out.join(&r.export.file_name);
    fs::write(&target, b"fichier existant de l'utilisateur").unwrap();
    let err = write_export(&r, &Destination::Chosen(target.clone())).unwrap_err();
    assert_eq!(err, ExportError::Exists(target.clone()));
    assert_eq!(fs::read(&target).unwrap(), b"fichier existant de l'utilisateur");
    // Reprise : l'utilisateur choisit un autre nom, une seule écriture.
    let other = l.out.join("autre.md");
    write_export(&r, &Destination::Chosen(other.clone())).unwrap();
    assert_eq!(fs::read_to_string(&other).unwrap(), r.export.text);
    assert_eq!(snapshot(&l.out).len(), 2);
}

#[test]
fn us47_save_export_private_folder_is_resolved_per_profile_announced_and_isolated() {
    let l = lab();
    let data = tempfile::tempdir().unwrap();
    let exports = data.path().join(EXPORTS_DIR);
    let (a, b) = (l.s.owner.who().as_str().to_owned(), l.s.reader.who().as_str().to_owned());
    let o = open_version(&l.s.owner, &l.s.report.id).unwrap();
    let ra = prepare_save(&a, &o, &ReaderState::default());
    let rb = prepare_save(&b, &open_version(&l.s.reader, &l.s.report.id).unwrap(), &ReaderState::default());
    let da = private_destination(&exports, &ra).unwrap();
    let db = private_destination(&exports, &rb).unwrap();
    assert_ne!(da.path().parent(), db.path().parent());
    assert!(da.path().starts_with(exports.join(&a)) && db.path().starts_with(exports.join(&b)));
    assert_eq!(da.path().file_name().unwrap().to_str().unwrap(), ra.export.file_name);
    assert!(snapshot(data.path()).is_empty(), "annoncer n'écrit rien ; annuler ensuite non plus");

    // Le dossier de B ne reçoit jamais la vue de A.
    assert_eq!(write_export(&ra, &db).unwrap_err(), ExportError::InvalidFolder);
    assert!(snapshot(data.path()).is_empty());
    let saved = write_export(&ra, &da).unwrap();
    assert_eq!(fs::read_to_string(&saved).unwrap(), ra.export.text);
    assert!(!exports.join(&b).exists());
    // Une nouvelle annonce ne reprend pas le nom pris.
    assert_ne!(private_destination(&exports, &ra).unwrap().path(), saved.as_path());
    // Un lecteur inconnu ou forgé n'obtient pas de dossier.
    let mut forged = ra.clone();
    forged.reader = "../evade".into();
    assert_eq!(private_destination(&exports, &forged).unwrap_err(), ExportError::InvalidFolder);
}

#[test]
fn us47_save_export_of_a_fallback_names_the_version_and_no_filter() {
    let l = lab();
    let a = l.s.owner.who().as_str().to_owned();
    let o = open_version(&l.s.owner, &l.s.incompatible.id).unwrap();
    let r = prepare_save(&a, &o, &ReaderState::default());
    assert!(r.filters.is_empty());
    for want in ["# Rapport de mesures synthétique", "Version 2", "Inser view export · format 1", "Filters: none", "Texte relisible du format 2."] {
        assert!(r.export.text.contains(want), "{want} absent de\n{}", r.export.text);
    }
    assert!(r.export.text.contains(&format!("Version identifier: {}", l.s.incompatible.id.as_str())));
    assert_eq!(r.export.file_name, "Rapport-de-mesures-synthétique-v2-view.md");
    let saved = write_export(&r, &Destination::Chosen(l.out.join(&r.export.file_name))).unwrap();
    assert_eq!(fs::read_to_string(saved).unwrap(), r.export.text);
}
