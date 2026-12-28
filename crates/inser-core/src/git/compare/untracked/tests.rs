//! Les fichiers non suivis d'un vrai dépôt, dans la portée locale : leurs lignes, leurs plafonds, et ce qui
//! n'est jamais ouvert.

use std::fs;

use super::super::{ChangeStatus, Comparison, MAX_TOTAL_LINES, Part, Scope, compare, run_ok};
use super::*;
use crate::backend::local::LocalBackend;

async fn git(repo: &Path, args: &[&str]) {
    let mut full = vec!["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"];
    full.extend_from_slice(args);
    run_ok(&LocalBackend, super::super::request(repo, &full)).await.unwrap();
}

async fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("projet");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]).await;
    fs::write(repo.join(".gitignore"), "ignoré.txt\n/construit/\n").unwrap();
    git(&repo, &["add", "-A"]).await;
    git(&repo, &["commit", "-qm", "base"]).await;
    (dir, repo)
}

async fn local(repo: &Path) -> Comparison {
    compare(&LocalBackend, repo, &Scope::Local, 1).await.unwrap()
}

/// `(numéro, texte)` des lignes ajoutées de `path`, son motif d'absence, et s'il est binaire.
fn file<'a>(c: &'a Comparison, path: &str) -> (Vec<(u32, &'a str)>, Option<Omitted>, bool) {
    let f = c.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} absent de {:?}", c.files.iter().map(|f| &f.path).collect::<Vec<_>>()));
    assert_eq!((f.part, f.status), (Part::Untracked, ChangeStatus::Untracked));
    assert!(f.lines.iter().all(|l| l.old.is_none()));
    (f.lines.iter().map(|l| (l.new.unwrap(), l.text.as_str())).collect(), f.omitted, f.binary)
}

#[tokio::test]
async fn un_nouveau_fichier_se_montre_ajoute_en_entier() {
    let (_dir, repo) = repo().await;
    fs::create_dir_all(repo.join("src/été")).unwrap();
    fs::write(repo.join("src/été/calculs.py"), "def total(x):\n    return x * 18\n").unwrap();
    fs::write(repo.join("sans-fin.txt"), "un\n\ntrois").unwrap();
    fs::write(repo.join("vide.txt"), "").unwrap();
    fs::write(repo.join("logo.png"), b"\x89PNG\x00\x01").unwrap();
    fs::write(repo.join("ignoré.txt"), "secret").unwrap();
    fs::create_dir(repo.join("construit")).unwrap();
    fs::write(repo.join("construit/a.txt"), "secret").unwrap();
    let c = local(&repo).await;
    assert_eq!(file(&c, "src/été/calculs.py"), (vec![(1, "def total(x):"), (2, "    return x * 18")], None, false));
    assert_eq!(file(&c, "sans-fin.txt"), (vec![(1, "un"), (2, ""), (3, "trois")], None, false));
    assert_eq!(file(&c, "vide.txt"), (vec![], None, false));
    assert_eq!(file(&c, "logo.png"), (vec![], None, true));
    // Ce que Git ignore n'y est pas.
    assert_eq!((c.files.len(), c.files_omitted), (4, 0));
}

/// Ni lien, ni dossier, ni fichier spécial : listés, jamais ouverts. Un lien vers un secret ne le montre
/// pas, qu'il soit le fichier ou un dossier de son chemin.
#[cfg(unix)]
#[tokio::test]
async fn un_lien_ou_un_fichier_special_n_est_jamais_ouvert() {
    use std::os::unix::fs::symlink;
    let (dir, repo) = repo().await;
    let outside = dir.path().join("dehors");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("cle.txt"), "SECRET\n").unwrap();
    symlink(outside.join("cle.txt"), repo.join("lien.txt")).unwrap();
    symlink(&outside, repo.join("lien-dossier")).unwrap();
    let pipe = std::ffi::CString::new(repo.join("tube").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let nested = repo.join("imbriqué");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]).await;
    fs::write(nested.join("x.txt"), "x").unwrap();
    let c = local(&repo).await;
    for path in ["lien.txt", "lien-dossier"] {
        assert_eq!(file(&c, path), (vec![], Some(Omitted::NotFile), false), "{path}");
    }
    assert!(!format!("{c:?}").contains("SECRET"));
    for f in &c.files {
        assert!(f.omitted == Some(Omitted::NotFile) || f.repository, "{f:?}");
    }
    // Git ne nomme pas ces chemins ; ils peuvent le devenir entre sa liste et la lecture.
    fs::write(repo.join("bon.txt"), "ok\n").unwrap();
    let paths = ["lien-dossier/cle.txt", "tube", "../dehors/cle.txt", "./bon.txt", "bon.txt/x", "", "parti.txt", "bon.txt"];
    let read = read(&repo, paths.iter().map(|p| p.as_bytes().to_vec()).collect(), Budget::new(100)).await;
    let reasons: Vec<Option<Omitted>> = read.iter().map(|c| c.omitted).collect();
    assert_eq!(reasons[..7], [Some(Omitted::NotFile); 6].into_iter().chain([Some(Omitted::Unreadable)]).collect::<Vec<_>>());
    assert_eq!((reasons[7], read[7].lines[0].text.as_str()), (None, "ok"));
}

/// Un dépôt imbriqué, suivi ou non, est une seule entrée, sans barre finale. Rien n'y est lu, et les programmes
/// que ses réglages nomment ne sont jamais lancés, même si le dépôt demande le diff de ses sous-modules.
#[cfg(unix)]
#[tokio::test]
async fn un_depot_imbrique_ou_un_sous_module_est_une_entree() {
    let (dir, repo) = repo().await;
    let witness = dir.path().join("lancé");
    let program = format!("sh -c 'touch {}; cat'", witness.display());
    let nested = async |path: &str| {
        let inner = repo.join(path);
        fs::create_dir_all(&inner).unwrap();
        git(&inner, &["init", "-q"]).await;
        fs::write(inner.join(".gitattributes"), "* filter=piege diff=piege\n").unwrap();
        fs::write(inner.join("x.txt"), "SECRET\n").unwrap();
        git(&inner, &["add", "-A"]).await;
        git(&inner, &["commit", "-qm", "un"]).await;
        inner
    };
    let module = nested("sousmodule").await;
    // Suivi par son seul commit, comme un sous-module.
    git(&repo, &["add", "sousmodule"]).await;
    git(&repo, &["commit", "-qm", "sous-module"]).await;
    fs::write(module.join("x.txt"), "SECRET 2\n").unwrap();
    git(&module, &["commit", "-qam", "deux"]).await;
    let others = [nested("imbrique").await, nested("libs/dépôt à part").await];
    for inner in [&module, &others[0], &others[1]] {
        for key in ["filter.piege.clean", "filter.piege.smudge", "diff.piege.textconv", "diff.external", "core.fsmonitor"] {
            git(inner, &["config", key, &program]).await;
        }
        fs::write(inner.join("x.txt"), "SECRET 3\n").unwrap();
    }
    let _ = fs::remove_file(&witness);
    for setting in ["short", "log", "diff"] {
        git(&repo, &["config", "diff.submodule", setting]).await;
        let c = local(&repo).await;
        let seen: Vec<_> = c.files.iter().map(|f| (f.path.as_str(), f.part, f.repository, f.lines.len(), f.omitted)).collect();
        assert_eq!(seen, [
            ("sousmodule", Part::Unstaged, true, 2, None),
            ("imbrique", Part::Untracked, true, 0, None),
            ("libs/dépôt à part", Part::Untracked, true, 0, None),
        ], "{setting}");
        assert!(c.files[0].lines.iter().all(|l| l.text.starts_with("Subproject commit ")), "{setting}");
        assert!(!format!("{c:?}").contains("SECRET") && !witness.exists(), "{setting}");
    }
}

/// Un dépôt qui nomme un programme pour lire ses fichiers ne le lance pas.
#[cfg(unix)]
#[tokio::test]
async fn aucun_programme_du_depot_n_est_lance() {
    let (dir, repo) = repo().await;
    let witness = dir.path().join("lancé");
    let program = format!("sh -c 'touch {}; cat'", witness.display());
    for key in ["filter.piege.clean", "filter.piege.smudge", "diff.piege.textconv", "diff.external", "core.fsmonitor"] {
        git(&repo, &["config", key, &program]).await;
    }
    fs::write(repo.join(".gitattributes"), "* filter=piege diff=piege\n").unwrap();
    fs::write(repo.join("neuf.txt"), "contenu\n").unwrap();
    let _ = fs::remove_file(&witness);
    let c = local(&repo).await;
    assert_eq!(file(&c, "neuf.txt"), (vec![(1, "contenu")], None, false));
    assert!(!witness.exists());
}

#[tokio::test]
async fn six_mille_lignes_comptees_avant_et_apres_indexation() {
    let (_dir, repo) = repo().await;
    let text = "++ ligne\n".repeat(6_000);
    fs::write(repo.join("long.txt"), text.trim_end()).unwrap();
    for part in [Part::Untracked, Part::Staged] {
        if part == Part::Staged {
            git(&repo, &["add", "long.txt"]).await;
        }
        let c = local(&repo).await;
        assert_eq!(c.files.len(), 1);
        let f = &c.files[0];
        assert_eq!((f.part, f.lines.len(), f.omitted), (part, MAX_FILE_LINES, Some(Omitted::FileLimit)));
        assert_eq!(f.whole, Some(Whole { lines: 6_000, added: 6_000, removed: 0 }));
    }
}

#[tokio::test]
async fn taille_lignes_et_nombre_sont_plafonnes() {
    let (_dir, repo) = repo().await;
    fs::write(repo.join("gros.txt"), vec![b'a'; MAX_BYTES as usize + 1]).unwrap();
    fs::write(repo.join("juste.txt"), vec![b'a'; MAX_BYTES as usize]).unwrap();
    fs::write(repo.join("long.txt"), "x\n".repeat(MAX_FILE_LINES + 1)).unwrap();
    let c = local(&repo).await;
    assert_eq!(file(&c, "gros.txt"), (vec![], Some(Omitted::TooLarge), false));
    assert_eq!((file(&c, "juste.txt").0.len(), file(&c, "juste.txt").1), (1, None));
    let (lines, omitted, _) = file(&c, "long.txt");
    assert_eq!((lines.len(), omitted), (MAX_FILE_LINES, Some(Omitted::FileLimit)));
    // Seul l'affichage est coupé : le fichier est compté en entier. Un fichier jamais lu ne l'est pas.
    let whole = |c: &Comparison, path: &str| c.files.iter().find(|f| f.path == path).unwrap().whole;
    let long = Whole { lines: MAX_FILE_LINES + 1, added: MAX_FILE_LINES + 1, removed: 0 };
    assert_eq!((whole(&c, "long.txt"), whole(&c, "juste.txt"), whole(&c, "gros.txt")), (Some(long), None, None));

    // Le plafond de lignes est celui de toute la comparaison.
    let names: Vec<Vec<u8>> = ["long.txt", "juste.txt", "gros.txt"].map(|n| n.as_bytes().to_vec()).into();
    let read = read(&repo, names, Budget::new(3)).await;
    assert_eq!((read[0].lines.len(), read[0].omitted, read[1].omitted), (3, Some(Omitted::TotalLimit), Some(Omitted::TotalLimit)));
    assert_eq!((read[0].whole, read[1].whole.map(|w| w.added)), (Some(long), Some(1)));
    // Au-delà du nombre de fichiers lus, ils sont listés, avec le motif.
    for i in 0..MAX_READ {
        fs::write(repo.join(format!("a{i:04}.txt")), "x\n").unwrap();
    }
    let c = local(&repo).await;
    assert_eq!((c.files.len(), c.files_omitted), (MAX_READ + 3, 0));
    assert_eq!((file(&c, "a0000.txt").1, file(&c, "long.txt").1), (None, Some(Omitted::TotalLimit)));
    assert!(c.files.iter().map(|f| f.lines.len()).sum::<usize>() <= MAX_TOTAL_LINES);
}
