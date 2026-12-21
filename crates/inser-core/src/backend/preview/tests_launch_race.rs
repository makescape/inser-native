//! US50 · course entre la fermeture du dernier onglet d'aperçu d'une session, qui retire le
//! dossier de session vide (`remove_if_idle`), et l'ouverture d'un autre onglet de la même
//! session (`leased_profile`). Le retrait est placé exactement dans chaque fenêtre par le crochet
//! de test ; les refus d'un dossier non géré restent des refus.

use super::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn root() -> (tempfile::TempDir, PathBuf) {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("previews");
    (base, root)
}

/// Le témoin écrit à l'ouverture : seul ce contenu est reconnu à la fermeture.
fn assert_managed(profile: &Path) {
    let folder = profile.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let name = profile.file_name().unwrap().to_str().unwrap();
    let marker = std::fs::read_to_string(profile.join(PROFILE_MARKER)).unwrap();
    assert_eq!(marker, format!("{MARKER_PREFIX} {folder} {name}\n"));
    assert!(profile.join("tmp").is_dir());
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

/// Le retrait d'un dossier de session vide, comme à la fin de `remove_if_idle`.
fn close_last_tab(session: &Path) {
    std::fs::remove_dir(session).unwrap();
}

#[test]
fn la_session_retiree_avant_le_profil_est_recreee() {
    let (_base, root) = root();
    let session = root.join(session_folder("recette"));
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::SessionReady {
                seen.set(seen.get() + 1);
                if seen.get() == 1 {
                    close_last_tab(path);
                }
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    let (profile, lease) = opened.expect("l'ouverture survit au retrait du dossier de session");
    assert_eq!(calls.get(), 2, "un seul nouvel essai");
    assert_eq!(profile.parent(), Some(session.as_path()));
    assert_managed(&profile);
    #[cfg(unix)]
    {
        assert_eq!(mode(&session), 0o700, "dossier de session recréé privé");
        assert_eq!(mode(&profile), 0o700);
    }
    drop(lease);
    remove_profile(&root, &profile).unwrap();
    assert!(!session.exists());
}

#[test]
fn la_session_retiree_avant_le_temoin_est_recreee() {
    let (_base, root) = root();
    let session = root.join(session_folder("recette"));
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::ProfileReady {
                seen.set(seen.get() + 1);
                if seen.get() == 1 {
                    // Vu de l'ouverture, le profil créé dans un dossier aussitôt retiré.
                    std::fs::remove_dir(path).unwrap();
                    close_last_tab(path.parent().unwrap());
                }
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    let (profile, lease) = opened.expect("l'ouverture survit au retrait du dossier de session");
    assert_eq!(calls.get(), 2, "un seul nouvel essai");
    assert_eq!(profile.parent(), Some(session.as_path()));
    assert_managed(&profile);
    assert_eq!(std::fs::read_dir(&session).unwrap().count(), 1, "un seul profil, celui de l'onglet");
    drop(lease);
    remove_profile(&root, &profile).unwrap();
}

#[test]
fn la_session_retiree_entre_sa_decouverte_et_sa_verification_est_recreee() {
    let (_base, root) = root();
    let session = root.join(session_folder("recette"));
    // Un dossier de session vide, laissé par un onglet en train de se fermer.
    let (first, lease) = leased_profile(&root, "recette", TabId(1)).unwrap();
    drop(lease);
    std::fs::remove_dir_all(&first).unwrap();
    let target = session.clone();
    let removed = Rc::new(Cell::new(false));
    let done = removed.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::SessionFound && path == target && !done.get() {
                done.set(true);
                close_last_tab(path);
            }
        },
        || leased_profile(&root, "recette", TabId(2)),
    );
    assert!(removed.get());
    let (profile, lease) = opened.expect("l'ouverture survit au retrait du dossier de session");
    assert_managed(&profile);
    drop(lease);
    remove_profile(&root, &profile).unwrap();
}

#[test]
fn les_nouveaux_essais_sont_bornes_puis_l_erreur_d_origine_est_rendue() {
    let (_base, root) = root();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::SessionReady {
                seen.set(seen.get() + 1);
                close_last_tab(path);
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    let error = opened.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(error.raw_os_error().is_some(), "erreur du système, non enveloppée");
    assert_eq!(calls.get(), 4, "quatre essais au plus");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "rien ne reste");
}

/// Un lien posé à la place du dossier retiré : le nouvel essai refait les contrôles et refuse.
#[cfg(unix)]
#[test]
fn un_lien_pose_a_la_place_de_la_session_retiree_reste_refuse() {
    let (_base, root) = root();
    let outside = tempfile::tempdir().unwrap();
    let link = outside.path().to_path_buf();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::ProfileReady {
                seen.set(seen.get() + 1);
                std::fs::remove_dir(path).unwrap();
                let session = path.parent().unwrap();
                close_last_tab(session);
                std::os::unix::fs::symlink(&link, session).unwrap();
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::PermissionDenied, "dossier non géré");
    assert_eq!(calls.get(), 1);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "rien créé hors de la base");
    assert!(std::fs::symlink_metadata(root.join(session_folder("recette"))).unwrap().file_type().is_symlink());
}

/// Un fichier posé à la place du dossier retiré : ni nouvel essai ni retrait du fichier.
#[test]
fn un_fichier_pose_a_la_place_de_la_session_retiree_reste_refuse() {
    let (_base, root) = root();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, path| {
            if step == Step::ProfileReady {
                seen.set(seen.get() + 1);
                std::fs::remove_dir(path).unwrap();
                let session = path.parent().unwrap();
                close_last_tab(session);
                std::fs::write(session, "étranger").unwrap();
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    let error = opened.unwrap_err();
    assert_ne!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(calls.get(), 1, "aucun nouvel essai");
    assert_eq!(std::fs::read_to_string(root.join(session_folder("recette"))).unwrap(), "étranger");
}

/// Les refus d'avant, sans crochet : lien, fichier, base relative ou liée, droits refusés.
#[cfg(unix)]
#[test]
fn les_dossiers_non_geres_et_les_droits_refuses_restent_des_refus_sans_nouvel_essai() {
    use std::os::unix::fs::PermissionsExt;
    let (base, root) = root();
    let outside = tempfile::tempdir().unwrap();
    let session = root.join(session_folder("recette"));

    let relative = leased_profile(Path::new("relatif"), "recette", TabId(1)).unwrap_err();
    assert_eq!(relative.kind(), io::ErrorKind::InvalidInput);
    assert!(!Path::new("relatif").exists());

    let linked = base.path().join("lien");
    std::os::unix::fs::symlink(outside.path(), &linked).unwrap();
    assert_eq!(leased_profile(&linked, "recette", TabId(1)).unwrap_err().kind(), io::ErrorKind::PermissionDenied);

    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(outside.path(), &session).unwrap();
    assert_eq!(leased_profile(&root, "recette", TabId(1)).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    std::fs::remove_file(&session).unwrap();
    std::fs::write(&session, "étranger").unwrap();
    assert_eq!(leased_profile(&root, "recette", TabId(1)).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    std::fs::remove_file(&session).unwrap();
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);

    // Dossier de session en lecture seule : le refus de droits est rendu au premier essai.
    std::fs::create_dir(&session).unwrap();
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o500)).unwrap();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let refused = with_hook(
        move |step, _| {
            if step == Step::SessionReady {
                seen.set(seen.get() + 1);
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(calls.get(), 1, "aucun nouvel essai sur un refus de droits");
    assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);
}

/// Seuls le dossier introuvable et `EINVAL` (retrait croisé sous macOS) relancent un essai.
#[cfg(target_os = "macos")]
#[test]
fn seules_les_erreurs_d_un_dossier_retire_relancent_un_essai() {
    for errno in [libc::ENOENT, libc::EINVAL] {
        assert!(session_vanished(&io::Error::from_raw_os_error(errno)), "errno {errno}");
    }
    for errno in [libc::EACCES, libc::EPERM, libc::ENOSPC, libc::EDQUOT, libc::EROFS, libc::ENOTDIR, libc::EEXIST, libc::ELOOP, libc::EIO, libc::EMLINK] {
        assert!(!session_vanished(&io::Error::from_raw_os_error(errno)), "errno {errno}");
    }
    assert!(!session_vanished(&unmanaged()));
    assert!(!session_vanished(&io::Error::new(io::ErrorKind::InvalidInput, "profile base must be absolute")));
    assert!(!session_vanished(&io::Error::new(io::ErrorKind::NotFound, "synthétique")));
}

/// Deux instances (deux fils) ouvrent et ferment en boucle des onglets de la même session : aucune
/// ouverture refusée, aucun profil de l'autre retiré, durée bornée. À l'échéance, chaque fil
/// s'arrête de lui-même avant son tour suivant et le test échoue.
#[test]
fn deux_instances_ouvrent_et_ferment_la_meme_session_sans_refus() {
    const TURNS: usize = 2500;
    const LIMIT: Duration = Duration::from_secs(120);
    let (_base, root) = root();
    let start = Arc::new(std::sync::Barrier::new(2));
    let began = Instant::now();
    let deadline = began + LIMIT;
    let workers: Vec<_> = (1..=2u64)
        .map(|tab| {
            let (root, start) = (root.clone(), start.clone());
            std::thread::spawn(move || {
                let tries = Rc::new(Cell::new(0usize));
                let seen = tries.clone();
                let done = with_hook(
                    move |step, _| {
                        if step == Step::SessionReady {
                            seen.set(seen.get() + 1);
                        }
                    },
                    || {
                        start.wait();
                        for turn in 0..TURNS {
                            if Instant::now() >= deadline {
                                return Err(turn);
                            }
                            let (profile, lease) = leased_profile(&root, "recette", TabId(tab))
                                .unwrap_or_else(|e| panic!("onglet {tab}, tour {turn} : ouverture refusée : {e}"));
                            assert_managed(&profile);
                            drop(lease);
                            assert!(profile.is_dir(), "onglet {tab}, tour {turn} : profil retiré par l'autre instance");
                            remove_profile(&root, &profile).unwrap_or_else(|e| panic!("onglet {tab}, tour {turn} : fermeture : {e}"));
                        }
                        Ok(())
                    },
                );
                done.map(|()| tries.get() - TURNS)
            })
        })
        .collect();
    let ended: Vec<Result<usize, usize>> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let elapsed = began.elapsed();
    for (tab, end) in (1..=2u64).zip(&ended) {
        if let Err(turn) = end {
            panic!("échéance de {LIMIT:?} atteinte : onglet {tab} arrêté au tour {turn} sur {TURNS} ({elapsed:?})");
        }
    }
    let retried: Vec<usize> = ended.into_iter().flatten().collect();
    eprintln!("deux instances : {} tours, nouveaux essais après le dossier prêt {retried:?}, {elapsed:?}", 2 * TURNS);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "dossier de session retiré à la fin");
}

/// La base remplacée par un lien vers un dossier vide entre son contrôle et la création du
/// profil : le nouvel essai rejoue le contrôle de la base et refuse, sans rien créer dans la cible.
#[cfg(unix)]
#[test]
fn une_base_remplacee_par_un_lien_avant_un_nouvel_essai_reste_refusee() {
    let (base, root) = root();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().to_path_buf();
    let moved = base.path().join("ancienne-base");
    let (managed, link) = (root.clone(), moved.clone());
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let opened = with_hook(
        move |step, _| {
            if step == Step::SessionReady {
                seen.set(seen.get() + 1);
                if seen.get() == 1 {
                    std::fs::rename(&managed, &link).unwrap();
                    std::os::unix::fs::symlink(&target, &managed).unwrap();
                }
            }
        },
        || leased_profile(&root, "recette", TabId(1)),
    );
    assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::PermissionDenied, "base non gérée");
    assert_eq!(calls.get(), 1, "aucun essai sur une base non revalidée");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "rien créé dans la cible du lien");
    assert!(std::fs::symlink_metadata(&root).unwrap().file_type().is_symlink(), "lien laissé en place");
    // L'ancienne base garde son dossier de session vide, sans profil.
    let session = moved.join(session_folder("recette"));
    assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);
}
