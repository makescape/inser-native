//! US46 : versions immuables, droits relus à chaque opération, pannes et deux postes.

use super::*;
use tempfile::TempDir;

struct Lab {
    dir: TempDir,
    lib: Library,
    owner: ProfileId,
    project: ProjectId,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open(&dir.path().join("library")).unwrap();
    let owner = lib.local_profile().unwrap();
    let project = ProjectId::for_folder("/fictif/projet-a");
    lib.ensure_project(&owner, &project).unwrap();
    Lab { dir, lib, owner, project }
}

fn bytes(name: &str, text: &str) -> DraftPiece {
    DraftPiece { name: name.into(), media: "text/markdown".into(), source: Source::Bytes(text.as_bytes().to_vec()) }
}

fn draft(project: &ProjectId, doc: Option<&DocumentId>, parent: Option<&VersionId>, request: &str, pieces: Vec<DraftPiece>) -> Draft {
    Draft {
        project: project.clone(),
        document: doc.cloned(),
        parent: parent.cloned(),
        title: "Rapport hebdomadaire".into(),
        category: "rapports".into(),
        access: Access::Project,
        origin: Origin::Thread { task: "t-fictive".into(), message: request.into() },
        pieces,
        request: request.into(),
    }
}

fn sha(b: &[u8]) -> String {
    hex(ring::digest::digest(&SHA256, b).as_ref())
}

fn tmp_files(dir: &Path) -> usize {
    let mut n = 0;
    for folder in [dir.join("staging"), dir.to_owned()] {
        if let Ok(items) = fs::read_dir(folder) {
            n += items.flatten().filter(|i| i.path().extension().is_some_and(|e| e == "tmp")).count();
        }
    }
    n
}

#[test]
fn library_two_versions_then_restore_gives_three_retrievable_versions() {
    let l = lab();
    // Le fil fournit une réponse et une figure ; la figure est un fichier du dossier de travail.
    let work = l.dir.path().join("travail");
    fs::create_dir(&work).unwrap();
    let figure = work.join("figure.png");
    fs::write(&figure, b"png v1").unwrap();
    let v1 = l
        .lib
        .publish(
            &l.owner,
            draft(&l.project, None, None, "r1", vec![
                bytes("reply.md", "Rapport v1"),
                DraftPiece { name: "figure.png".into(), media: "image/png".into(), source: Source::File { path: figure.clone(), sha256: Some(sha(b"png v1")) } },
            ]),
        )
        .unwrap()
        .version;
    assert_eq!((v1.number, v1.parent.as_ref()), (1, None));
    let doc = v1.document.clone();
    let v2 = l.lib.publish(&l.owner, draft(&l.project, Some(&doc), Some(&v1.id), "r2", vec![bytes("reply.md", "Rapport v2")])).unwrap().version;
    assert_eq!((v2.number, v2.parent.as_ref()), (2, Some(&v1.id)));

    // La session est archivée : ses fichiers disparaissent.
    fs::remove_dir_all(&work).unwrap();

    let found = l.lib.search(&l.owner, &l.project, "rapport v1").unwrap();
    assert_eq!(found.iter().map(|e| e.version.id.clone()).collect::<Vec<_>>(), vec![v1.id.clone()]);
    let v3 = l.lib.restore(&l.owner, &l.project, &v1.id, &v2.id, "r3").unwrap().version;
    assert_eq!(v3.number, 3);
    assert_eq!(v3.parent.as_ref(), Some(&v2.id));
    assert_eq!(v3.origin, Origin::Restore { from: v1.id.clone(), number: 1 });
    assert_eq!(v3.access, Access::Private, "une restauration reste privée");
    assert_eq!(v3.author, l.owner);
    assert!(v3.created_ms >= v2.created_ms);

    let history = l.lib.history(&l.owner, &l.project, &doc).unwrap();
    assert_eq!(history.iter().map(|e| (e.version.number, e.complete)).collect::<Vec<_>>(), vec![(1, true), (2, true), (3, true)]);
    // Les originales restent lisibles ; la troisième a les empreintes de la première.
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v1.id, "reply.md").unwrap(), b"Rapport v1");
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v1.id, "figure.png").unwrap(), b"png v1");
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v2.id, "reply.md").unwrap(), b"Rapport v2");
    assert_eq!(v3.pieces, v1.pieces);
    assert_ne!(v2.pieces[0].sha256, v1.pieces[0].sha256);
    let diff = l.lib.compare(&l.owner, &l.project, &v1.id, &v2.id).unwrap();
    assert_eq!(diff.iter().map(|d| (d.name.as_str(), d.change)).collect::<Vec<_>>(), vec![("reply.md", PieceChange::Changed), ("figure.png", PieceChange::Removed)]);

    // SC-046 : l'export de la première garde son contenu après archivage.
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    let exported = l.lib.export(&l.owner, &l.project, &v1.id, &out).unwrap();
    assert_eq!(exported, out.join("Rapport-hebdomadaire-v1"));
    assert_eq!(sha(&fs::read(exported.join("reply.md")).unwrap()), v1.pieces[0].sha256);
    assert_eq!(fs::read(exported.join("figure.png")).unwrap(), b"png v1");
}

#[test]
fn library_two_devices_on_same_parent_get_a_conflict_without_overwrite() {
    let l = lab();
    // Deuxième poste : même autorité, autre profil, droits donnés explicitement.
    let other = Library::open(&l.dir.path().join("library")).unwrap();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Writer).unwrap();

    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "a1", vec![bytes("reply.md", "base")])).unwrap().version;
    let doc = v1.document.clone();
    let mine = l.lib.publish(&l.owner, draft(&l.project, Some(&doc), Some(&v1.id), "a2", vec![bytes("reply.md", "édition A")])).unwrap().version;
    let err = other.publish(&colleague, draft(&l.project, Some(&doc), Some(&v1.id), "b2", vec![bytes("reply.md", "édition B")])).unwrap_err();
    let LibraryError::Conflict(conflict) = err else { panic!("collision attendue : {err:?}") };
    assert_eq!(conflict.head.as_ref().map(|v| &v.id), Some(&mine.id));
    assert_eq!(conflict.head_number, 2);
    // Comparaison des deux variantes, sans rien écrire.
    let diff = diff_pieces(&mine.pieces, &conflict.staged);
    assert_eq!(diff[0].change, PieceChange::Changed);
    assert_eq!(other.history(&colleague, &l.project, &doc).unwrap().len(), 2);
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &mine.id, "reply.md").unwrap(), "édition A".as_bytes());

    // Variante : un nouveau document qui garde sa base ; la version de A n'est pas touchée.
    let variant = other.publish(&colleague, conflict.as_variant("Rapport (variante)".into())).unwrap().version;
    assert_ne!(variant.document, doc);
    assert_eq!(variant.origin, Origin::Variant { of: doc.clone(), base: Some(v1.id.clone()) });
    assert_eq!(other.read_piece(&colleague, &l.project, &variant.id, "reply.md").unwrap(), "édition B".as_bytes());
    // Ou bien, après comparaison, sur la version courante.
    let on_head = other.publish(&colleague, Draft { request: "b3".into(), ..conflict.on_head().unwrap() }).unwrap().version;
    assert_eq!((on_head.number, on_head.parent.as_ref()), (3, Some(&mine.id)));
    // L'historique est le même vu des deux postes.
    let a: Vec<_> = l.lib.history(&l.owner, &l.project, &doc).unwrap().into_iter().map(|e| e.version.id).collect();
    let b: Vec<_> = other.history(&colleague, &l.project, &doc).unwrap().into_iter().map(|e| e.version.id).collect();
    assert_eq!(a, b);
    assert_eq!(a.len(), 3);
}

#[test]
fn library_conflict_on_a_private_head_shows_nothing_of_it() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Writer).unwrap();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "a1", vec![bytes("reply.md", "base")])).unwrap().version;
    let secret = Draft { access: Access::Private, ..draft(&l.project, Some(&v1.document), Some(&v1.id), "a2", vec![bytes("reply.md", "brouillon privé")]) };
    l.lib.publish(&l.owner, secret).unwrap();
    let err = l.lib.publish(&colleague, draft(&l.project, Some(&v1.document), Some(&v1.id), "b2", vec![bytes("reply.md", "B")])).unwrap_err();
    let LibraryError::Conflict(conflict) = err else { panic!("{err:?}") };
    assert!(conflict.head.is_none());
    assert!(conflict.on_head().is_none());
}

#[test]
fn library_missing_sources_are_all_reported_and_previous_version_stays_active() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "r1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let gone = l.dir.path().join("absent.png");
    let err = l
        .lib
        .publish(
            &l.owner,
            draft(&l.project, Some(&v1.document), Some(&v1.id), "r2", vec![
                bytes("reply.md", "v2"),
                DraftPiece { name: "absent.png".into(), media: "image/png".into(), source: Source::File { path: gone, sha256: None } },
                DraftPiece { name: "montree.png".into(), media: "image/png".into(), source: Source::Absent },
            ]),
        )
        .unwrap_err();
    assert_eq!(err, LibraryError::MissingSources(vec!["absent.png".into(), "montree.png".into()]));
    let history = l.lib.history(&l.owner, &l.project, &v1.document).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(l.lib.documents(&l.owner, &l.project).unwrap()[0].latest.id, v1.id);
}

#[test]
fn library_refuses_content_that_changed_since_it_was_shown() {
    let l = lab();
    let file = l.dir.path().join("figure.png");
    fs::write(&file, b"autre contenu").unwrap();
    let piece = DraftPiece { name: "figure.png".into(), media: "image/png".into(), source: Source::File { path: file, sha256: Some(sha(b"montre")) } };
    let err = l.lib.publish(&l.owner, draft(&l.project, None, None, "r1", vec![piece])).unwrap_err();
    assert_eq!(err, LibraryError::Mismatch(vec!["figure.png".into()]));
    assert!(l.lib.documents(&l.owner, &l.project).unwrap().is_empty());
    assert_eq!(tmp_files(&l.lib.project_dir(&l.project)), 0);
}

#[test]
fn library_storage_full_keeps_the_last_complete_version() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "r1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let next = |req: &str| draft(&l.project, Some(&v1.document), Some(&v1.id), req, vec![bytes("reply.md", &format!("contenu {req}"))]);
    for stage in [Stage::Piece, Stage::Manifest] {
        l.lib.inject(Some(Fault::StorageFull(stage)));
        assert_eq!(l.lib.publish(&l.owner, next("plein")).unwrap_err(), LibraryError::StorageFull, "{stage:?}");
        assert_eq!(l.lib.history(&l.owner, &l.project, &v1.document).unwrap().len(), 1, "{stage:?}");
        assert_eq!(tmp_files(&l.lib.project_dir(&l.project)), 0, "{stage:?}");
    }
    // Plein au moment de l'index : la version est publiée, l'index sera reconstruit.
    l.lib.inject(Some(Fault::StorageFull(Stage::Index)));
    let published = l.lib.publish(&l.owner, next("index")).unwrap();
    assert!(!published.index_current);
    let reopened = Library::open(l.lib.root()).unwrap();
    let found = reopened.search(&l.owner, &l.project, "rapport v2").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].version.id, published.version.id);
}

#[test]
fn library_interrupted_save_keeps_last_complete_and_retry_has_no_double_effect() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "r1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let next = || draft(&l.project, Some(&v1.document), Some(&v1.id), "r2", vec![bytes("reply.md", "v2 interrompue")]);
    for stage in [Stage::Piece, Stage::Manifest] {
        l.lib.inject(Some(Fault::Interrupted(stage)));
        assert_eq!(l.lib.publish(&l.owner, next()).unwrap_err(), LibraryError::Interrupted);
        // Réouverture : la dernière version complète reste lisible ; le temporaire est retiré.
        let reopened = Library::open(l.lib.root()).unwrap();
        assert!(tmp_files(&l.lib.project_dir(&l.project)) >= 1, "{stage:?}");
        assert!(reopened.recover(&l.owner, &l.project).unwrap() >= 1);
        assert_eq!(tmp_files(&l.lib.project_dir(&l.project)), 0);
        assert_eq!(reopened.history(&l.owner, &l.project, &v1.document).unwrap().len(), 1);
        assert_eq!(reopened.read_piece(&l.owner, &l.project, &v1.id, "reply.md").unwrap(), b"v1");
    }
    // Coupure après le manifeste : l'effet est incertain pour l'appelant. La même demande
    // rejouée retrouve la version au lieu d'en créer une seconde.
    l.lib.inject(Some(Fault::Interrupted(Stage::Index)));
    assert_eq!(l.lib.publish(&l.owner, next()).unwrap_err(), LibraryError::Interrupted);
    let again = l.lib.publish(&l.owner, next()).unwrap();
    assert!(again.deduplicated);
    assert_eq!(l.lib.history(&l.owner, &l.project, &v1.document).unwrap().len(), 2);
    // SC-046 : l'export de la première est inchangé après l'enregistrement interrompu.
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    let exported = l.lib.export(&l.owner, &l.project, &v1.id, &out).unwrap();
    assert_eq!(fs::read(exported.join("reply.md")).unwrap(), b"v1");
}

#[test]
fn library_private_results_never_leak_and_revoked_members_lose_access() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Reader).unwrap();
    let shared = l.lib.publish(&l.owner, draft(&l.project, None, None, "p1", vec![bytes("reply.md", "public au projet")])).unwrap().version;
    let private = l
        .lib
        .publish(&l.owner, Draft { title: "Rapport confidentiel".into(), access: Access::Private, ..draft(&l.project, None, None, "p2", vec![bytes("reply.md", "secret")]) })
        .unwrap()
        .version;

    let seen = l.lib.search(&colleague, &l.project, "rapport").unwrap();
    assert_eq!(seen.iter().map(|e| &e.version.id).collect::<Vec<_>>(), vec![&shared.id]);
    assert!(l.lib.search(&colleague, &l.project, "confidentiel").unwrap().is_empty());
    assert_eq!(l.lib.documents(&colleague, &l.project).unwrap().len(), 1);
    assert_eq!(l.lib.read_piece(&colleague, &l.project, &private.id, "reply.md").unwrap_err(), LibraryError::NotFound);
    assert_eq!(l.lib.version(&colleague, &l.project, &private.id).unwrap_err(), LibraryError::NotFound);
    assert_eq!(l.lib.compare(&colleague, &l.project, &shared.id, &private.id).unwrap_err(), LibraryError::NotFound);
    assert_eq!(l.lib.history(&colleague, &l.project, &private.document).unwrap_err(), LibraryError::NotFound);
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    assert_eq!(l.lib.export(&colleague, &l.project, &private.id, &out).unwrap_err(), LibraryError::NotFound);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    // Un lecteur ne publie pas et ne restaure pas.
    assert_eq!(l.lib.restore(&colleague, &l.project, &shared.id, &shared.id, "c1").unwrap_err(), LibraryError::Denied(Denial::ReadOnly));
    // Une empreinte devinée ne donne pas accès au contenu privé.
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Writer).unwrap();
    let guess = DraftPiece { name: "copie.md".into(), media: "text/markdown".into(), source: Source::Stored { sha256: private.pieces[0].sha256.clone(), size: private.pieces[0].size } };
    assert_eq!(l.lib.publish(&colleague, draft(&l.project, None, None, "c2", vec![guess])).unwrap_err(), LibraryError::NotFound);

    // Accès retiré : refusé dès l'opération suivante, y compris la recherche.
    l.lib.revoke(&l.owner, &l.project, &colleague).unwrap();
    let denied = LibraryError::Denied(Denial::NotMember);
    assert_eq!(l.lib.search(&colleague, &l.project, "").unwrap_err(), denied);
    assert_eq!(l.lib.read_piece(&colleague, &l.project, &shared.id, "reply.md").unwrap_err(), denied);
    assert_eq!(l.lib.export(&colleague, &l.project, &shared.id, &out).unwrap_err(), denied);
    assert_eq!(l.lib.publish(&colleague, draft(&l.project, None, None, "c3", vec![bytes("a.md", "x")])).unwrap_err(), denied);
    // Les lecteurs autorisés gardent la dernière version complète.
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &shared.id, "reply.md").unwrap(), b"public au projet");
    assert_eq!(l.lib.search(&l.owner, &l.project, "rapport").unwrap().len(), 2);
}

#[test]
fn library_rights_are_never_derived_from_a_name() {
    let l = lab();
    // Un profil qui porte le nom du propriétaire ou du projet n'obtient rien.
    for name in ["owner", l.project.as_str(), "admin"] {
        let intruder = ProfileId::parse(name).unwrap();
        assert_eq!(l.lib.ensure_project(&intruder, &l.project).unwrap_err(), LibraryError::Denied(Denial::NotMember));
        assert_eq!(l.lib.search(&intruder, &l.project, "").unwrap_err(), LibraryError::Denied(Denial::NotMember));
        assert_eq!(l.lib.grant(&intruder, &l.project, &intruder, Role::Owner).unwrap_err(), LibraryError::Denied(Denial::NotMember));
    }
    let writer = ProfileId::parse("u-redacteur").unwrap();
    l.lib.grant(&l.owner, &l.project, &writer, Role::Writer).unwrap();
    assert_eq!(l.lib.grant(&writer, &l.project, &writer, Role::Owner).unwrap_err(), LibraryError::Denied(Denial::NotOwner));
    assert!(ProfileId::parse("../owner").is_err());
    assert!(ProjectId::parse("a/b").is_err());
    assert!(DocumentId::parse("").is_err());
}

#[test]
fn library_rejects_bad_names_links_and_oversized_drafts() {
    let l = lab();
    for name in ["../evil", "a/b", ".cache", "con:", ""] {
        let err = l.lib.publish(&l.owner, draft(&l.project, None, None, "n1", vec![bytes(name, "x")])).unwrap_err();
        assert_eq!(err.kind(), "invalid", "{name}");
    }
    let dup = l.lib.publish(&l.owner, draft(&l.project, None, None, "n2", vec![bytes("A.md", "x"), bytes("a.md", "y")])).unwrap_err();
    assert_eq!(dup.kind(), "invalid");
    let many = (0..=MAX_PIECES).map(|i| bytes(&format!("p{i}.md"), "x")).collect();
    assert_eq!(l.lib.publish(&l.owner, draft(&l.project, None, None, "n3", many)).unwrap_err().kind(), "invalid");
    let blank = Draft { title: "  ".into(), ..draft(&l.project, None, None, "n4", vec![bytes("a.md", "x")]) };
    assert_eq!(l.lib.publish(&l.owner, blank).unwrap_err().kind(), "invalid");
    #[cfg(unix)]
    {
        let target = l.dir.path().join("cible.txt");
        fs::write(&target, b"hors projet").unwrap();
        let link = l.dir.path().join("lien.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let piece = DraftPiece { name: "lien.txt".into(), media: "text/plain".into(), source: Source::File { path: link.clone(), sha256: None } };
        assert_eq!(l.lib.publish(&l.owner, draft(&l.project, None, None, "n5", vec![piece])).unwrap_err(), LibraryError::MissingSources(vec!["lien.txt".into()]));
        // Une racine qui est un lien est refusée.
        let real = l.dir.path().join("vraie");
        fs::create_dir(&real).unwrap();
        let root_link = l.dir.path().join("racine-lien");
        std::os::unix::fs::symlink(&real, &root_link).unwrap();
        assert_eq!(Library::open(&root_link).unwrap_err().kind(), "invalid");
    }
    assert!(l.lib.documents(&l.owner, &l.project).unwrap().is_empty());
}

#[test]
fn library_export_never_overwrites_and_reports_damage() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "e1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let v2 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v1.id), "e2", vec![bytes("reply.md", "v2 plus longue")])).unwrap().version;
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    let first = l.lib.export(&l.owner, &l.project, &v1.id, &out).unwrap();
    fs::write(first.join("reply.md"), b"modifie par l'utilisateur").unwrap();
    assert_eq!(l.lib.export(&l.owner, &l.project, &v1.id, &out).unwrap_err(), LibraryError::Exists(first.clone()));
    assert_eq!(fs::read(first.join("reply.md")).unwrap(), b"modifie par l'utilisateur");

    // Une pièce de la v2 tronquée : signalée, l'export n'écrit rien, la v1 fait foi.
    let object = l.lib.object_path(&l.project, &v2.pieces[0].sha256);
    fs::write(&object, b"tronq").unwrap();
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v2.id, "reply.md").unwrap_err(), LibraryError::Damaged(vec!["reply.md".into()]));
    assert_eq!(l.lib.export(&l.owner, &l.project, &v2.id, &out).unwrap_err(), LibraryError::Damaged(vec!["reply.md".into()]));
    assert!(!out.join("Rapport-hebdomadaire-v2").exists());
    assert_eq!(l.lib.restore(&l.owner, &l.project, &v2.id, &v2.id, "e3").unwrap_err().kind(), "damaged");
    let docs = l.lib.documents(&l.owner, &l.project).unwrap();
    assert_eq!(docs[0].latest.id, v1.id, "la dernière version réellement complète");
    let history = l.lib.history(&l.owner, &l.project, &v1.document).unwrap();
    assert_eq!(history.iter().map(|e| e.complete).collect::<Vec<_>>(), vec![true, false]);
    // Republier le même contenu répare l'objet sans toucher aux manifestes.
    let fixed = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v2.id), "e4", vec![bytes("reply.md", "v2 plus longue")])).unwrap().version;
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v2.id, "reply.md").unwrap(), b"v2 plus longue");
    assert_eq!(fixed.number, 3);
}

#[test]
fn library_recover_never_removes_content_referenced_by_a_version() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "g1", vec![bytes("reply.md", "partagé")])).unwrap().version;
    // Même contenu dans une seconde version, puis une publication interrompue du même contenu.
    let v2 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v1.id), "g2", vec![bytes("reply.md", "partagé")])).unwrap().version;
    l.lib.inject(Some(Fault::Interrupted(Stage::Piece)));
    let _ = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v2.id), "g3", vec![bytes("reply.md", "partagé")]));
    assert!(l.lib.recover(&l.owner, &l.project).unwrap() >= 1);
    for v in [&v1, &v2] {
        assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v.id, "reply.md").unwrap(), "partagé".as_bytes());
    }
}

#[test]
fn library_index_is_rebuilt_when_missing_stale_or_corrupt() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "i1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let index = l.lib.project_dir(&l.project).join("index.json");
    fs::write(&index, b"{pas du json").unwrap();
    assert_eq!(l.lib.search(&l.owner, &l.project, "rapport").unwrap()[0].version.id, v1.id);
    fs::remove_file(&index).unwrap();
    assert_eq!(l.lib.rebuild_index(&l.owner, &l.project).unwrap(), 1);
    // Un manifeste illisible n'est pas une version, et son numéro n'est jamais repris.
    let slot = l.lib.project_dir(&l.project).join("documents").join(v1.document.as_str()).join("000002.json");
    fs::write(&slot, b"partiel").unwrap();
    assert_eq!(l.lib.history(&l.owner, &l.project, &v1.document).unwrap().len(), 1);
    let v3 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v1.id), "i2", vec![bytes("reply.md", "v3")])).unwrap().version;
    assert_eq!(v3.number, 3);
    assert_eq!(fs::read(&slot).unwrap(), b"partiel", "aucun écrasement");
}

#[cfg(unix)]
#[test]
fn library_storage_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "m1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(l.lib.root()), 0o700);
    assert_eq!(mode(&l.lib.project_dir(&l.project)), 0o700);
    assert_eq!(mode(&l.lib.object_path(&l.project, &v1.pieces[0].sha256)), 0o600);
    assert_eq!(mode(&l.lib.project_dir(&l.project).join("members.json")), 0o600);
    assert_eq!(mode(&l.lib.root().join("profile.json")), 0o600);
}

#[test]
fn library_same_profile_is_kept_across_reopen() {
    let l = lab();
    let again = Library::open(l.lib.root()).unwrap();
    assert_eq!(again.local_profile().unwrap(), l.owner);
    assert_eq!(ProjectId::for_folder("/fictif/projet-a/"), l.project);
    assert_ne!(ProjectId::for_folder("/fictif/projet-b"), l.project);
}

// ---------- I70-A02 : reprise, index non autoritaire, registre, manifestes, demandes ----------

fn index_path(l: &Lab) -> PathBuf {
    l.lib.project_dir(&l.project).join("index.json")
}

/// Reconstruit l'index puis le modifie comme une copie désynchronisée (mêmes noms de slots).
fn forge_index(l: &Lab, f: impl FnOnce(&mut IndexFile)) -> Vec<String> {
    l.lib.rebuild_index(&l.owner, &l.project).unwrap();
    let mut index: IndexFile = serde_json::from_slice(&fs::read(index_path(l)).unwrap()).unwrap();
    let slots = index.slots.clone();
    f(&mut index);
    assert_eq!(index.slots, slots, "les noms de fichiers restent les mêmes");
    fs::write(index_path(l), serde_json::to_vec(&index).unwrap()).unwrap();
    slots
}

/// Les versions telles que les manifestes les décrivent, seule autorité.
fn manifests(l: &Lab) -> Vec<Version> {
    let slots = l.lib.slots(&l.project).unwrap();
    l.lib.read_manifests(&l.project, &slots)
}

fn stored_index(l: &Lab) -> IndexFile {
    serde_json::from_slice(&fs::read(index_path(l)).unwrap()).unwrap()
}

#[test]
fn library_index_with_valid_but_divergent_metadata_is_repaired_and_never_trusted() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Reader).unwrap();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "x1", vec![bytes("reply.md", "partagé v1")])).unwrap().version;
    let secret = Draft { title: "Rapport confidentiel".into(), access: Access::Private, ..draft(&l.project, Some(&v1.document), Some(&v1.id), "x2", vec![bytes("reply.md", "secret v2")]) };
    let v2 = l.lib.publish(&l.owner, secret).unwrap().version;
    let truth = manifests(&l);

    // Index désynchronisé mais valide : accès, titre, auteur et pièces changés, une version ôtée.
    let slots = forge_index(&l, |index| {
        for v in &mut index.versions {
            v.access = Access::Project;
            v.title = format!("{} forgé", v.title);
            v.author = colleague.clone();
            v.pieces = vec![Piece { name: "autre.md".into(), sha256: "0".repeat(64), size: 1, media: "text/plain".into() }];
        }
        index.versions.retain(|v| v.id != v1.id);
    });

    // Le lecteur ne voit que la version partagée, avec ses vraies métadonnées.
    let seen = l.lib.search(&colleague, &l.project, "").unwrap();
    assert_eq!(seen.iter().map(|e| e.version.clone()).collect::<Vec<_>>(), vec![v1.clone()]);
    assert!(seen[0].complete);
    assert_eq!(l.lib.version(&colleague, &l.project, &v2.id).unwrap_err(), LibraryError::NotFound);
    assert_eq!(l.lib.read_piece(&colleague, &l.project, &v2.id, "reply.md").unwrap_err(), LibraryError::NotFound);
    assert!(l.lib.search(&l.owner, &l.project, "forgé").unwrap().is_empty());
    assert_eq!(l.lib.version(&l.owner, &l.project, &v2.id).unwrap(), v2);
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v1.id, "reply.md").unwrap(), "partagé v1".as_bytes());
    // Une publication sur la tête réelle n'est pas faussée par l'index.
    let v3 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v2.id), "x3", vec![bytes("reply.md", "v3")])).unwrap().version;
    assert_eq!(v3.number, 3);

    // L'index a été réparé à partir des manifestes, aux mêmes noms de fichiers.
    let repaired = stored_index(&l);
    let mut expected_slots = slots.clone();
    expected_slots.push(Library::slot_key(&v1.document, 3));
    assert_eq!(repaired.slots, expected_slots);
    assert_eq!(&repaired.versions[..2], &truth[..]);
    assert_eq!(repaired.versions, manifests(&l));
}

#[test]
fn library_partial_or_truncated_index_after_an_incident_is_completed() {
    let l = lab();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "y1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let v2 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v1.id), "y2", vec![bytes("reply.md", "v2")])).unwrap().version;
    // Index partiel : les deux noms de slots, une seule version.
    forge_index(&l, |index| index.versions.truncate(1));
    let found = l.lib.search(&l.owner, &l.project, "rapport").unwrap();
    assert_eq!(found.iter().map(|e| e.version.id.clone()).collect::<Vec<_>>(), vec![v1.id.clone(), v2.id.clone()]);
    assert_eq!(l.lib.documents(&l.owner, &l.project).unwrap()[0].latest.id, v2.id);
    assert_eq!(stored_index(&l).versions, manifests(&l));
    // Index tronqué au milieu d'une écriture : reconstruit.
    let text = fs::read(index_path(&l)).unwrap();
    fs::write(index_path(&l), &text[..text.len() / 2]).unwrap();
    assert_eq!(l.lib.history(&l.owner, &l.project, &v1.document).unwrap().len(), 2);
    assert_eq!(stored_index(&l).versions, manifests(&l));
    // Index plein au moment de la publication, puis réouverture.
    l.lib.inject(Some(Fault::StorageFull(Stage::Index)));
    let v3 = l.lib.publish(&l.owner, draft(&l.project, Some(&v1.document), Some(&v2.id), "y3", vec![bytes("reply.md", "v3")])).unwrap();
    assert!(!v3.index_current);
    let reopened = Library::open(l.lib.root()).unwrap();
    assert_eq!(reopened.documents(&l.owner, &l.project).unwrap()[0].latest.id, v3.version.id);
    assert_eq!(stored_index(&l).versions, manifests(&l));
}

#[test]
fn library_revoked_access_and_last_complete_version_ignore_a_stale_index() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Writer).unwrap();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "z1", vec![bytes("reply.md", "v1 complète")])).unwrap().version;
    let v2 = l.lib.publish(&colleague, draft(&l.project, Some(&v1.document), Some(&v1.id), "z2", vec![bytes("reply.md", "v2 du collègue")])).unwrap().version;
    // La pièce de la v2 est perdue ; un index ancien la décrit avec les pièces de la v1.
    fs::remove_file(l.lib.object_path(&l.project, &v2.pieces[0].sha256)).unwrap();
    forge_index(&l, |index| {
        let pieces = index.versions[0].pieces.clone();
        index.versions[1].pieces = pieces;
    });
    let docs = l.lib.documents(&l.owner, &l.project).unwrap();
    assert_eq!(docs[0].latest.id, v1.id, "la dernière version réellement complète");
    let history = l.lib.history(&l.owner, &l.project, &v1.document).unwrap();
    assert_eq!(history.iter().map(|e| (e.version.number, e.complete)).collect::<Vec<_>>(), vec![(1, true), (2, false)]);
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v2.id, "reply.md").unwrap_err(), LibraryError::Damaged(vec!["reply.md".into()]));
    // Retrait du collègue : l'index, qui le cite comme auteur, ne lui rend aucun accès.
    forge_index(&l, |_| {});
    l.lib.revoke(&l.owner, &l.project, &colleague).unwrap();
    let denied = LibraryError::Denied(Denial::NotMember);
    assert_eq!(l.lib.search(&colleague, &l.project, "").unwrap_err(), denied);
    assert_eq!(l.lib.documents(&colleague, &l.project).unwrap_err(), denied);
    assert_eq!(l.lib.version(&colleague, &l.project, &v2.id).unwrap_err(), denied);
    assert_eq!(l.lib.rebuild_index(&colleague, &l.project).unwrap_err(), denied);
    assert_eq!(l.lib.ensure_project(&colleague, &l.project).unwrap_err(), denied);
    // Le propriétaire garde la v1 lisible et exportable.
    let out = l.dir.path().join("export");
    fs::create_dir(&out).unwrap();
    let exported = l.lib.export(&l.owner, &l.project, &v1.id, &out).unwrap();
    assert_eq!(fs::read(exported.join("reply.md")).unwrap(), "v1 complète".as_bytes());
}

#[test]
fn library_missing_or_damaged_registry_never_elects_a_new_owner() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    let v1 = l.lib.publish(&l.owner, draft(&l.project, None, None, "m1", vec![bytes("reply.md", "v1")])).unwrap().version;
    let registry = l.lib.project_dir(&l.project).join("members.json");
    let original = fs::read(&registry).unwrap();
    let damaged = LibraryError::Damaged(vec!["members.json".into()]);

    // Registre disparu : personne n'est élu, ni un collègue, ni l'ancien propriétaire.
    fs::remove_file(&registry).unwrap();
    for who in [&colleague, &l.owner] {
        assert_eq!(l.lib.ensure_project(who, &l.project).unwrap_err(), damaged);
        assert!(!registry.exists(), "aucun registre recréé");
        assert_eq!(l.lib.search(who, &l.project, "").unwrap_err().kind(), "denied");
        assert_eq!(l.lib.publish(who, draft(&l.project, None, None, "m2", vec![bytes("a.md", "x")])).unwrap_err().kind(), "denied");
    }
    assert!(l.lib.project_dir(&l.project).join("documents").join(v1.document.as_str()).exists());

    // Registre illisible, sans propriétaire, en double ou d'un autre projet : endommagé.
    let other = ProjectId::for_folder("/fictif/autre");
    let member = |p: &ProfileId, role| Member { profile: p.clone(), role };
    let bad: Vec<Vec<u8>> = vec![
        b"{tronque".to_vec(),
        serde_json::to_vec(&Members { format: FORMAT, project: l.project.clone(), members: vec![member(&colleague, Role::Writer)] }).unwrap(),
        serde_json::to_vec(&Members {
            format: FORMAT,
            project: l.project.clone(),
            members: vec![member(&l.owner, Role::Owner), member(&colleague, Role::Owner), member(&colleague, Role::Reader)],
        })
        .unwrap(),
        serde_json::to_vec(&Members { format: FORMAT, project: other, members: vec![member(&l.owner, Role::Owner)] }).unwrap(),
    ];
    for text in bad {
        fs::write(&registry, &text).unwrap();
        assert_eq!(l.lib.ensure_project(&colleague, &l.project).unwrap_err(), damaged);
        assert_eq!(l.lib.search(&l.owner, &l.project, "").unwrap_err(), damaged);
        assert_eq!(fs::read(&registry).unwrap(), text, "rien n'est réécrit");
    }

    // Registre rétabli : l'ancien propriétaire retrouve sa bibliothèque intacte.
    fs::write(&registry, &original).unwrap();
    assert_eq!(l.lib.ensure_project(&l.owner, &l.project).unwrap().role_of(&l.owner), Some(Role::Owner));
    assert_eq!(l.lib.read_piece(&l.owner, &l.project, &v1.id, "reply.md").unwrap(), b"v1");

    // Un nouveau projet reste créable, même après la tentative d'un intrus sur lui.
    let fresh_project = ProjectId::for_folder("/fictif/nouveau");
    assert_eq!(l.lib.grant(&colleague, &fresh_project, &colleague, Role::Owner).unwrap_err().kind(), "denied");
    assert_eq!(l.lib.ensure_project(&l.owner, &fresh_project).unwrap().role_of(&l.owner), Some(Role::Owner));

    // Une identité locale illisible n'est pas remplacée par une nouvelle.
    let profile = l.lib.root().join("profile.json");
    fs::write(&profile, b"{abime").unwrap();
    assert_eq!(l.lib.local_profile().unwrap_err(), LibraryError::Damaged(vec!["profile.json".into()]));
    assert_eq!(fs::read(&profile).unwrap(), b"{abime");
}

#[test]
fn library_manifests_are_checked_for_identity_names_and_sizes() {
    let l = lab();
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Reader).unwrap();
    let private = Draft { access: Access::Private, ..draft(&l.project, None, None, "k1", vec![bytes("reply.md", "privé")]) };
    let secret = l.lib.publish(&l.owner, private).unwrap().version;
    let shared = l.lib.publish(&l.owner, draft(&l.project, None, None, "k2", vec![bytes("reply.md", "partagé")])).unwrap().version;
    let doc = shared.document.clone();
    let docs_dir = l.lib.project_dir(&l.project).join("documents").join(doc.as_str());
    let write = |name: &str, v: &Version| fs::write(docs_dir.join(name), serde_json::to_vec(v).unwrap()).unwrap();

    // Nom non canonique : pas une version, même avec un contenu cohérent.
    write("2.json", &Version { number: 2, id: VersionId::parse("v-nom").unwrap(), parent: Some(shared.id.clone()), ..shared.clone() });
    // Manifestes incohérents, chacun à un numéro canonique.
    type Tamper = Box<dyn Fn(&mut Version)>;
    let piece = shared.pieces[0].clone();
    let (sid, spieces, sdoc) = (secret.id.clone(), secret.pieces.clone(), secret.document.clone());
    let tampers: Vec<Tamper> = vec![
        // Collision d'identité : la version privée recopiée en accès projet.
        Box::new(move |v| {
            v.id = sid.clone();
            v.access = Access::Project;
            v.pieces = spieces.clone();
        }),
        Box::new(|v| v.pieces[0].size = MAX_PIECE_BYTES + 1),
        Box::new(|v| v.pieces[0].sha256 = "Z".repeat(64)),
        Box::new(|v| v.pieces[0].name = "../evil".into()),
        Box::new({
            let piece = piece.clone();
            move |v| v.pieces = (0..=MAX_PIECES).map(|i| Piece { name: format!("p{i}.md"), ..piece.clone() }).collect()
        }),
        Box::new({
            let piece = piece.clone();
            move |v| v.pieces = vec![piece.clone(), Piece { name: "REPLY.md".into(), ..piece.clone() }]
        }),
        Box::new(|v| v.pieces.clear()),
        Box::new(|v| v.title = " ".into()),
        Box::new(|v| v.parent = None),
        Box::new(|v| v.parent = Some(v.id.clone())),
        Box::new(move |v| v.document = sdoc.clone()),
        Box::new(|v| v.format = FORMAT + 1),
        Box::new(|v| v.request = "../r".into()),
    ];
    let mut n = 1;
    for tamper in &tampers {
        n += 1;
        let mut v = Version { number: n, id: VersionId::parse(&format!("v-forge{n}")).unwrap(), parent: Some(shared.id.clone()), ..shared.clone() };
        tamper(&mut v);
        write(&format!("{n:06}.json"), &v);
    }
    // Un manifeste démesuré.
    let last = n + 1;
    let huge = docs_dir.join(format!("{last:06}.json"));
    fs::write(&huge, vec![b' '; 2 * 1024 * 1024]).unwrap();

    // Aucune de ces copies n'est une version ; la collision rend l'identité introuvable.
    let history = l.lib.history(&l.owner, &l.project, &doc).unwrap();
    assert_eq!(history.iter().map(|e| e.version.id.clone()).collect::<Vec<_>>(), vec![shared.id.clone()]);
    assert_eq!(l.lib.version(&colleague, &l.project, &secret.id).unwrap_err(), LibraryError::NotFound);
    assert_eq!(l.lib.read_piece(&colleague, &l.project, &secret.id, "reply.md").unwrap_err(), LibraryError::NotFound);
    let seen: Vec<_> = l.lib.search(&colleague, &l.project, "").unwrap().into_iter().map(|e| e.version.id).collect();
    assert_eq!(seen, vec![shared.id.clone()]);
    // Les numéros occupés ne sont jamais repris ; rien n'est écrasé.
    let next = l.lib.publish(&l.owner, draft(&l.project, Some(&doc), Some(&shared.id), "k3", vec![bytes("reply.md", "suite")])).unwrap().version;
    assert_eq!(next.number, last + 1);
    assert_eq!(fs::metadata(&huge).unwrap().len(), 2 * 1024 * 1024);
    assert!(docs_dir.join("2.json").exists());
}

#[test]
fn library_replayed_request_is_deduplicated_only_for_the_same_content() {
    let l = lab();
    let file = l.dir.path().join("figure.png");
    fs::write(&file, b"png").unwrap();
    let figure = |announced: Option<String>| DraftPiece { name: "figure.png".into(), media: "image/png".into(), source: Source::File { path: file.clone(), sha256: announced } };
    let first = || draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte"), figure(Some(sha(b"png")))]);
    let v1 = l.lib.publish(&l.owner, first()).unwrap();
    assert!(!v1.deduplicated);
    let objects = |l: &Lab| -> usize {
        let dir = l.lib.project_dir(&l.project).join("objects");
        fs::read_dir(dir).unwrap().flatten().map(|d| fs::read_dir(d.path()).unwrap().count()).sum()
    };
    let before = objects(&l);

    // Répétition normale : la même version, rien d'écrit.
    let again = l.lib.publish(&l.owner, first()).unwrap();
    assert!(again.deduplicated);
    assert_eq!(again.version, v1.version);

    // Répétitions divergentes sous la même clé : refusées, rien d'écrit.
    let reused = LibraryError::RequestReused;
    let divergent = vec![
        draft(&l.project, None, None, "q1", vec![bytes("reply.md", "autre texte"), figure(Some(sha(b"png")))]),
        draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte")]),
        draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte"), DraftPiece { media: "image/jpeg".into(), ..figure(Some(sha(b"png"))) }]),
        Draft { title: "Autre titre".into(), ..first() },
        Draft { category: "autre".into(), ..first() },
        Draft { access: Access::Private, ..first() },
        Draft { origin: Origin::Import, ..first() },
        Draft { document: Some(v1.version.document.clone()), parent: Some(v1.version.id.clone()), ..first() },
    ];
    for (i, d) in divergent.into_iter().enumerate() {
        assert_eq!(l.lib.publish(&l.owner, d).unwrap_err(), reused, "cas {i}");
    }
    assert_eq!(l.lib.history(&l.owner, &l.project, &v1.version.document).unwrap().len(), 1);
    assert_eq!(objects(&l), before, "aucun contenu divergent conservé");
    assert_eq!(reused.kind(), "requestReused");

    // Le fichier a changé depuis : sans empreinte annoncée, la répétition diverge.
    fs::write(&file, b"png modifie").unwrap();
    let changed = draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte"), figure(None)]);
    assert_eq!(l.lib.publish(&l.owner, changed).unwrap_err(), reused);
    // Le fichier a disparu (fil archivé) : l'empreinte annoncée suffit à reconnaître la demande.
    fs::remove_file(&file).unwrap();
    assert!(l.lib.publish(&l.owner, first()).unwrap().deduplicated);
    let unknown = draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte"), figure(None)]);
    assert_eq!(l.lib.publish(&l.owner, unknown).unwrap_err(), LibraryError::MissingSources(vec!["figure.png".into()]));

    // Restauration rejouée : même effet ; même clé pour une autre source : refusée.
    let doc = v1.version.document.clone();
    let v2 = l.lib.publish(&l.owner, draft(&l.project, Some(&doc), Some(&v1.version.id), "q2", vec![bytes("reply.md", "v2")])).unwrap().version;
    let r = l.lib.restore(&l.owner, &l.project, &v1.version.id, &v2.id, "q3").unwrap();
    assert!(!r.deduplicated);
    let r_again = l.lib.restore(&l.owner, &l.project, &v1.version.id, &v2.id, "q3").unwrap();
    assert!(r_again.deduplicated);
    assert_eq!(r_again.version.id, r.version.id);
    assert_eq!(l.lib.restore(&l.owner, &l.project, &v2.id, &v2.id, "q3").unwrap_err(), reused);
    assert_eq!(l.lib.history(&l.owner, &l.project, &doc).unwrap().len(), 3);
    // Une même clé chez un autre auteur ne retrouve pas la version d'autrui.
    let colleague = ProfileId::parse("u-collegue").unwrap();
    l.lib.grant(&l.owner, &l.project, &colleague, Role::Writer).unwrap();
    let theirs = l.lib.publish(&colleague, draft(&l.project, None, None, "q1", vec![bytes("reply.md", "texte")])).unwrap();
    assert!(!theirs.deduplicated);
    assert_eq!(theirs.version.author, colleague);
}
