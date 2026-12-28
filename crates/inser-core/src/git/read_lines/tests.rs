//! Dépôts Git synthétiques, créés dans un répertoire temporaire neuf par chaque test : aucun vrai
//! dépôt, aucun distant.

use super::*;
use crate::backend::local::LocalBackend;
use std::path::PathBuf;

/// `git` lancé directement pour préparer la recette, identité et signature fixées.
fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git doit être installé pour ces tests");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn numbered(prefix: &str, n: u32) -> String {
    (1..=n).map(|k| format!("{prefix} {k}\n")).collect()
}

/// Un dépôt à deux commits : `c1` (base) puis `c2` (lignes 5 et 25 de `src/b.rs` changées), et
/// une modification locale non commitée ensuite.
struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
    c1: String,
    c2: String,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("dépôt");
    std::fs::create_dir_all(root.join("src")).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(root.join("src/b.rs"), numbered("ligne", 30)).unwrap();
    std::fs::write(root.join("crlf.txt"), "un\r\ndeux\r\ntrois").unwrap();
    std::fs::write(root.join("logo.bin"), b"\x00\x01png\n").unwrap();
    std::fs::write(root.join("latin1.txt"), b"caf\xe9\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    let c1 = git(&root, &["rev-parse", "HEAD"]);
    let mut next = numbered("ligne", 30);
    next = next.replace("ligne 5\n", "LIGNE 5\n").replace("ligne 25\n", "LIGNE 25\n");
    std::fs::write(root.join("src/b.rs"), next).unwrap();
    git(&root, &["commit", "-qam", "tour"]);
    let c2 = git(&root, &["rev-parse", "HEAD"]);
    // Modification locale ultérieure : jamais lue, jamais touchée.
    std::fs::write(root.join("src/b.rs"), "local\n").unwrap();
    Lab { _dir: dir, root, c1, c2 }
}

fn untouched(lab: &Lab) {
    assert_eq!(git(&lab.root, &["rev-parse", "HEAD"]), lab.c2, "HEAD inchangé");
    assert_eq!(git(&lab.root, &["status", "--porcelain"]), "M src/b.rs", "seule la modification locale du test");
    assert_eq!(git(&lab.root, &["diff", "--cached", "--name-only"]), "", "index inchangé");
    assert_eq!(std::fs::read_to_string(lab.root.join("src/b.rs")).unwrap(), "local\n");
}

#[tokio::test]
async fn lignes_bornees_a_la_revision_demandee_des_deux_cotes() {
    let lab = lab();
    // Côté après : le commit du dernier point, pas l'arbre de travail.
    let after = read_lines(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 4, 6).await.unwrap();
    assert_eq!(after.commit.as_ref(), Some(&lab.c2));
    assert_eq!((after.path.as_str(), after.first, after.total), ("src/b.rs", 4, 30));
    assert_eq!(after.lines, ["ligne 4", "LIGNE 5", "ligne 6"]);
    // Côté avant : la base, même plage, autre texte. Identifiant abrégé accepté, rendu complet.
    let before = read_lines(&LocalBackend, &lab.root, &lab.c1[..12], "src/b.rs", 4, 6).await.unwrap();
    assert_eq!(before.commit.as_ref(), Some(&lab.c1));
    assert_eq!(before.lines, ["ligne 4", "ligne 5", "ligne 6"]);
    // Bornes incluses, une seule ligne, dernière ligne du fichier.
    let one = read_lines(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 30, 30).await.unwrap();
    assert_eq!(one.lines, ["ligne 30"]);
    let all = read_lines(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 1, 30).await.unwrap();
    assert_eq!(all.lines.len(), 30);
    // Fin de ligne Windows retirée ; dernière ligne sans fin de ligne comptée.
    let crlf = read_lines(&LocalBackend, &lab.root, &lab.c2, "crlf.txt", 1, 3).await.unwrap();
    assert_eq!((crlf.lines.as_slice(), crlf.total), (&["un".to_string(), "deux".into(), "trois".into()][..], 3));
    untouched(&lab);
}

#[tokio::test]
async fn refus_explicites_sans_ecriture() {
    let lab = lab();
    let read = |rev: String, path: &'static str, first: u32, last: u32| {
        let root = lab.root.clone();
        async move { read_lines(&LocalBackend, &root, &rev, path, first, last).await }
    };
    let c2 = lab.c2.clone();
    // Chemins hors dépôt ou ambigus.
    for path in ["../dépôt/src/b.rs", "src/../src/b.rs", "/etc/hosts", "", "src//b.rs", "./src/b.rs", "src\\b.rs", "C:/x", "src/b.rs\n"] {
        assert_eq!(read(c2.clone(), path, 1, 1).await, Err(ReadLinesError::Path), "{path:?}");
    }
    // Révisions qui ne sont pas des identifiants : jamais une option ni un nom.
    for rev in ["HEAD", "main", "-n", "abc", "c2^", "", "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0"] {
        assert_eq!(read(rev.to_string(), "src/b.rs", 1, 1).await, Err(ReadLinesError::Revision), "{rev:?}");
    }
    assert_eq!(read("0123456789abcdef0123456789abcdef01234567".into(), "src/b.rs", 1, 1).await, Err(ReadLinesError::UnknownRevision));
    // Plages.
    assert_eq!(read(c2.clone(), "src/b.rs", 0, 2).await, Err(ReadLinesError::Range));
    assert_eq!(read(c2.clone(), "src/b.rs", 6, 5).await, Err(ReadLinesError::Range));
    assert_eq!(read(c2.clone(), "src/b.rs", 1, MAX_LINES + 1).await, Err(ReadLinesError::TooManyLines { limit: MAX_LINES }));
    assert_eq!(read(c2.clone(), "src/b.rs", 29, 31).await, Err(ReadLinesError::OutOfRange { lines: 30 }));
    // Jusqu'à la fin du fichier : la plage s'y arrête, et dit où elle finit.
    let tail = read_lines_to_end(&LocalBackend, &lab.root, &c2, "src/b.rs", 29, 128).await.unwrap();
    assert_eq!((tail.first, tail.lines.len(), tail.total), (29, 2, 30));
    let past = read_lines_to_end(&LocalBackend, &lab.root, &c2, "src/b.rs", 31, 130).await.unwrap();
    assert_eq!((past.lines.len(), past.total), (0, 30));
    // Fichier absent à cette révision, dossier, binaire, encodage.
    assert_eq!(read(c2.clone(), "src/absent.rs", 1, 1).await, Err(ReadLinesError::Missing));
    assert_eq!(read(c2.clone(), "src", 1, 1).await, Err(ReadLinesError::NotFile));
    assert_eq!(read(c2.clone(), "logo.bin", 1, 1).await, Err(ReadLinesError::Binary));
    assert_eq!(read(c2.clone(), "latin1.txt", 1, 1).await, Err(ReadLinesError::NotUtf8));
    // Un fichier qui n'existait pas encore à la base.
    std::fs::write(lab.root.join("neuf.txt"), "x\n").unwrap();
    assert_eq!(read(lab.c1.clone(), "neuf.txt", 1, 1).await, Err(ReadLinesError::Missing), "non suivi : jamais lu sur le disque");
    std::fs::remove_file(lab.root.join("neuf.txt")).unwrap();
    untouched(&lab);
}

#[tokio::test]
async fn liens_sous_dossier_et_dossier_simple_refuses() {
    let lab = lab();
    let outside = lab._dir.path().join("dehors.txt");
    std::fs::write(&outside, "secret\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, lab.root.join("lien.txt")).unwrap();
        std::os::unix::fs::symlink(lab._dir.path(), lab.root.join("dossier-lien")).unwrap();
        git(&lab.root, &["add", "lien.txt", "dossier-lien"]);
        git(&lab.root, &["commit", "-qm", "liens", "--", "lien.txt", "dossier-lien"]);
        let c3 = git(&lab.root, &["rev-parse", "HEAD"]);
        // Le lien n'est jamais suivi, même vers un fichier lisible hors du dépôt.
        assert_eq!(read_lines(&LocalBackend, &lab.root, &c3, "lien.txt", 1, 1).await, Err(ReadLinesError::NotFile));
        assert_eq!(read_lines(&LocalBackend, &lab.root, &c3, "dossier-lien/dehors.txt", 1, 1).await, Err(ReadLinesError::Missing));
    }
    // Un sous-dossier du dépôt n'est pas sa racine ; un dossier simple n'est pas un dépôt.
    let c2 = lab.c2.clone();
    assert_eq!(read_lines(&LocalBackend, &lab.root.join("src"), &c2, "b.rs", 1, 1).await, Err(ReadLinesError::NotRepository));
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(read_lines(&LocalBackend, plain.path(), &c2, "src/b.rs", 1, 1).await, Err(ReadLinesError::NotRepository));
    assert_eq!(read_lines(&LocalBackend, &plain.path().join("absent"), &c2, "src/b.rs", 1, 1).await, Err(ReadLinesError::NotRepository));
    assert_eq!(read_lines(&LocalBackend, Path::new("relatif"), &c2, "src/b.rs", 1, 1).await, Err(ReadLinesError::NotRepository));
}

/// Dans le fichier du dossier : les lignes visibles du diff doivent y être, aux mêmes numéros.
#[tokio::test]
async fn lignes_du_dossier_si_le_diff_y_est_encore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("dossier");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/b.rs"), numbered("ligne", 30).replace("ligne 5\n", "LIGNE 5\r\n")).unwrap();
    let seen = [(4, "ligne 4".to_string()), (5, "LIGNE 5".to_string()), (26, "ligne 26".to_string())];
    let read = async |path: &str, first, last, to_end, seen: &[(u32, String)]| read_folder_lines(&root, path, first, last, to_end, seen).await;
    let block = read("src/b.rs", 5, 7, false, &seen).await.unwrap();
    assert_eq!((block.commit, block.lines, block.total), (None, vec!["LIGNE 5".to_string(), "ligne 6".into(), "ligne 7".into()], 30));
    // Jusqu'à la fin ; puis rien après elle.
    assert_eq!(read("src/b.rs", 27, 126, true, &seen).await.unwrap().lines.len(), 4);
    let end = read("src/b.rs", 31, 130, true, &seen).await.unwrap();
    assert_eq!((end.lines.len(), end.total), (0, 30));
    assert_eq!(read("src/b.rs", 27, 40, false, &seen).await, Err(ReadLinesError::OutOfRange { lines: 30 }));
    // Une ligne ajoutée plus haut décale tout ; un fichier raccourci ou parti n'est plus celui du diff.
    std::fs::write(root.join("src/b.rs"), format!("neuve\n{}", numbered("ligne", 30))).unwrap();
    assert_eq!(read("src/b.rs", 6, 7, false, &seen).await, Err(ReadLinesError::FileChanged));
    std::fs::write(root.join("src/b.rs"), "ligne 1\n").unwrap();
    assert_eq!(read("src/b.rs", 1, 1, false, &seen).await, Err(ReadLinesError::FileChanged));
    for gone in ["src/parti.rs", "src/b.rs/dedans"] {
        assert_eq!(read(gone, 1, 1, false, &[]).await, Err(ReadLinesError::FileChanged), "{gone}");
    }
    for path in ["../hors.rs", "/etc/hosts", "src//b.rs", ""] {
        assert_eq!(read(path, 1, 1, false, &[]).await, Err(ReadLinesError::Path), "{path:?}");
    }
    assert_eq!(read("src", 1, 1, false, &[]).await, Err(ReadLinesError::NotFile));
    std::fs::write(root.join("logo.bin"), b"\x00\x01").unwrap();
    assert_eq!(read("logo.bin", 1, 1, false, &[]).await, Err(ReadLinesError::Binary));
    // Aucun lien n'est suivi, ni le fichier ni un dossier sur son chemin.
    #[cfg(unix)]
    {
        std::fs::write(dir.path().join("secret.txt"), "hors du dossier\n").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("lien.txt")).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("sortie")).unwrap();
        for path in ["lien.txt", "sortie/secret.txt"] {
            assert_eq!(read(path, 1, 1, false, &[]).await, Err(ReadLinesError::NotFile), "{path}");
        }
    }
}

#[tokio::test]
async fn plafonds_de_taille_et_de_texte() {
    let lab = lab();
    let small = Limits { lines: 3, file_bytes: 64, bytes: 20 };
    assert_eq!(
        read_lines_with(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 1, 4, small).await,
        Err(ReadLinesError::TooManyLines { limit: 3 })
    );
    let size = git(&lab.root, &["cat-file", "-s", &format!("{}:src/b.rs", lab.c2)]).parse::<u64>().unwrap();
    assert_eq!(
        read_lines_with(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 1, 1, small).await,
        Err(ReadLinesError::TooLarge { bytes: size, limit: 64 })
    );
    let wide = Limits { lines: 3, file_bytes: MAX_FILE_BYTES, bytes: 20 };
    assert_eq!(read_lines_with(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 1, 2, wide).await.map(|b| b.lines.len()), Ok(2));
    assert!(matches!(
        read_lines_with(&LocalBackend, &lab.root, &lab.c2, "src/b.rs", 1, 3, wide).await,
        Err(ReadLinesError::TooLarge { limit: 20, .. })
    ));
    untouched(&lab);
}

#[test]
fn messages_en_deux_langues() {
    use crate::i18n::{Language, with_language};
    assert_eq!(ReadLinesError::UnknownRevision.message(), "This revision is not in the repository.");
    assert_eq!(ReadLinesError::OutOfRange { lines: 30 }.to_string(), "These lines are past the end of the file (30 lines at this revision).");
    assert_eq!(ReadLinesError::FileChanged.message(), "The file changed since this diff. Reload the changes.");
    with_language(Language::French, || {
        assert_eq!(ReadLinesError::FileChanged.message(), "Le fichier a changé depuis ce diff. Recharge les changements.");
        assert_eq!(ReadLinesError::UnknownRevision.message(), "Cette révision est absente du dépôt.");
        assert_eq!(ReadLinesError::NotFile.message(), "À cette révision, ce chemin est un lien, un sous-module ou un dossier, pas un fichier.");
        assert_eq!(ReadLinesError::NotRepository.message(), "Ce dossier n’est pas la racine d’un dépôt Git local.");
    });
}
