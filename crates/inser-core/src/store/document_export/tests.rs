//! US47 · Enregistrement d'un export de vue : nouveau fichier seulement, borné, nom sûr, aucun
//! écrasement ni traversée, interruption sans trace, dossiers privés distincts par profil.
//! Dossiers temporaires neufs uniquement.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::*;
use crate::i18n::{Language, with_language};

/// Chaque entrée (fichier, dossier, lien) d'un dossier et son contenu : la preuve qu'une
/// opération n'a rien écrit.
fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let key = p.strip_prefix(base).unwrap().display().to_string();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_dir() {
                out.insert(key + "/", None);
                walk(base, &p, out);
            } else if meta.file_type().is_symlink() {
                out.insert(key, Some(format!("-> {}", fs::read_link(&p).unwrap().display()).into_bytes()));
            } else {
                out.insert(key, Some(fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn profile(id: &str) -> ProfileId {
    ProfileId::parse(id).unwrap()
}

#[test]
fn document_export_writes_a_new_private_file_with_the_exact_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("rapport-v1-view.md");
    let bytes = "# Rapport\nFiltres : aucun\n".as_bytes();
    let saved = save_new(&target, bytes).unwrap();
    assert_eq!(saved, target);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Aucun temporaire ne reste à côté.
    assert_eq!(snapshot(dir.path()).len(), 1, "{:?}", snapshot(dir.path()).keys());
}

#[test]
fn document_export_never_overwrites_a_file_or_follows_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("vue.md");
    fs::write(&existing, b"contenu de l'utilisateur").unwrap();
    let before = snapshot(dir.path());
    let err = save_new(&existing, b"export").unwrap_err();
    assert_eq!(err, ExportError::Exists(existing.clone()));
    assert_eq!(err.kind(), "exists");
    assert_eq!(snapshot(dir.path()), before);

    #[cfg(unix)]
    {
        // Un lien pendant à la place du nom choisi : refusé, le lien et sa cible restent intacts.
        let outside = tempfile::tempdir().unwrap();
        let link = dir.path().join("lien.md");
        std::os::unix::fs::symlink(outside.path().join("cible.md"), &link).unwrap();
        let before = snapshot(dir.path());
        assert_eq!(save_new(&link, b"export").unwrap_err(), ExportError::Exists(link.clone()));
        assert_eq!(snapshot(dir.path()), before);
        assert!(snapshot(outside.path()).is_empty());
    }
}

#[test]
fn document_export_refuses_traversal_relative_paths_bad_names_and_missing_folders() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sous")).unwrap();
    let before = snapshot(dir.path());
    let cases = [
        (dir.path().join("sous").join("..").join("evade.md"), ExportError::InvalidFolder),
        (Path::new("relatif.md").to_path_buf(), ExportError::InvalidFolder),
        (dir.path().join("absent").join("vue.md"), ExportError::InvalidFolder),
        (dir.path().join(".cache.md"), ExportError::InvalidName),
        (dir.path().join("a\u{7}b.md"), ExportError::InvalidName),
        (dir.path().join(format!("{}.md", "x".repeat(MAX_NAME))), ExportError::InvalidName),
        (dir.path().to_path_buf(), ExportError::Exists(dir.path().to_path_buf())),
    ];
    for (target, want) in cases {
        assert_eq!(save_new(&target, b"export").unwrap_err(), want, "{}", target.display());
    }
    assert_eq!(snapshot(dir.path()), before, "aucun refus n'écrit");
}

#[test]
fn document_export_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let big = vec![b'a'; MAX_EXPORT_BYTES as usize + 1];
    let err = save_new(&dir.path().join("vue.md"), &big).unwrap_err();
    assert_eq!(err, ExportError::TooLarge { size: MAX_EXPORT_BYTES + 1 });
    assert!(snapshot(dir.path()).is_empty());
    // À la limite exacte : écrit.
    let ok = vec![b'a'; MAX_EXPORT_BYTES as usize];
    save_new(&dir.path().join("vue.md"), &ok).unwrap();
}

#[test]
fn document_export_interrupted_leaves_nothing_and_an_explicit_new_save_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("vue.md");
    for fault in [Fault::AfterTemp, Fault::AfterLink] {
        let err = save_new_with(&target, b"export", Some(fault)).unwrap_err();
        assert_eq!(err, ExportError::Interrupted, "{fault:?}");
        assert!(snapshot(dir.path()).is_empty(), "{fault:?} : ni fichier partiel ni temporaire");
    }
    // Reprise : une nouvelle demande explicite écrit une seule fois.
    save_new(&target, b"export").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"export");
    assert_eq!(snapshot(dir.path()).len(), 1);
    // Rejouée, elle ne double pas l'effet et n'écrase rien.
    assert_eq!(save_new(&target, b"autre").unwrap_err(), ExportError::Exists(target.clone()));
    assert_eq!(fs::read(&target).unwrap(), b"export");
}

#[test]
fn document_export_safe_file_name_never_carries_a_path() {
    assert_eq!(safe_file_name("Rapport-de-mesures-synthétique-v1-view.md"), "Rapport-de-mesures-synthétique-v1-view.md");
    assert_eq!(safe_file_name("../../etc/passwd"), "etc-passwd.md");
    assert_eq!(safe_file_name("C:\\Windows\\vue"), "C-Windows-vue.md");
    assert_eq!(safe_file_name("..."), "document-view.md");
    assert_eq!(safe_file_name(""), "document-view.md");
    assert_eq!(safe_file_name(".bashrc"), "bashrc.md");
    assert_eq!(safe_file_name("a\nb\u{0}c.md"), "a-b-c.md");
    let long = safe_file_name(&"é".repeat(400));
    assert!(long.len() <= MAX_NAME && long.ends_with(".md"), "{long}");
    for name in ["etc-passwd.md", long.as_str()] {
        assert!(crate::store::library::valid_piece_name(name));
    }
}

#[test]
fn document_export_private_folders_are_per_profile_and_announced_without_writing() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join(EXPORTS_DIR);
    let (a, b) = (profile_exports_dir(&root, &profile("u-lecteur-a")), profile_exports_dir(&root, &profile("u-lecteur-b")));
    assert_ne!(a, b);
    assert!(a.starts_with(&root) && b.starts_with(&root));

    // Annonce : un chemin dans le dossier du profil, rien n'est créé.
    let announced = propose_in(&a, "../rapport-v1-view.md").unwrap();
    assert_eq!(announced, a.join("rapport-v1-view.md"));
    assert!(snapshot(data.path()).is_empty(), "annoncer n'écrit rien");

    // Confirmé : dossier privé créé, fichier écrit ; l'autre profil n'a rien.
    save_private(&a, &announced, b"vue de A").unwrap();
    assert_eq!(fs::read(&announced).unwrap(), b"vue de A");
    assert!(!b.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
    }

    // Une nouvelle annonce ne reprend jamais un nom pris.
    assert_eq!(propose_in(&a, "rapport-v1-view.md").unwrap(), a.join("rapport-v1-view-2.md"));
    // Une cible hors du dossier annoncé est refusée sans rien écrire.
    let before = snapshot(data.path());
    assert_eq!(save_private(&a, &b.join("x.md"), b"x").unwrap_err(), ExportError::InvalidFolder);
    assert_eq!(save_private(&a, &a.join("..").join("x.md"), b"x").unwrap_err(), ExportError::InvalidFolder);
    assert_eq!(snapshot(data.path()), before);

    #[cfg(unix)]
    {
        // Un dossier de profil remplacé par un lien est refusé : rien n'est écrit au-delà.
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), &b).unwrap();
        assert_eq!(propose_in(&b, "vue.md").unwrap_err(), ExportError::InvalidFolder);
        assert_eq!(save_private(&b, &b.join("vue.md"), b"x").unwrap_err(), ExportError::InvalidFolder);
        assert!(snapshot(elsewhere.path()).is_empty());
    }
}

#[test]
fn document_export_errors_are_labelled_in_english_and_french() {
    let e = ExportError::Exists("/tmp/vue.md".into());
    assert_eq!(with_language(Language::English, || e.to_string()), "Already exists, nothing was overwritten: /tmp/vue.md");
    assert_eq!(with_language(Language::French, || e.to_string()), "Existe déjà, rien n’a été écrasé : /tmp/vue.md");
    let i = ExportError::Interrupted;
    assert_eq!(with_language(Language::French, || i.to_string()), "L’enregistrement de l’export a été interrompu. Rien n’a été écrit.");
}
