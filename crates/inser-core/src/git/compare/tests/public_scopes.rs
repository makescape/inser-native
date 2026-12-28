//! Portées de lecture du projet, indépendantes des points de tour du harness.

use super::*;

fn folder(reference: &str) -> Scope {
    Scope::BranchFolder { reference: reference.into() }
}

fn single(id: &str) -> Scope {
    Scope::SingleCommit { id: id.into() }
}

async fn commit(repo: &Path, path: &str, body: &str) -> String {
    fs::write(repo.join(path), body).unwrap();
    git(repo, &["add", "--", path]).await;
    git(repo, &["commit", "-qm", path]).await;
    git(repo, &["rev-parse", "HEAD"]).await
}

#[tokio::test]
async fn dev_ins_205_branche_jusqu_au_dossier_detache_et_non_suivi() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    let base = commit(repo, ".gitignore", "ignore.txt\n").await;
    git(repo, &["checkout", "--detach", "-q"]).await;
    fs::write(repo.join("sillon.txt"), "SEIGLE\n").unwrap();
    fs::write(repo.join("ignore.txt"), "omis\n").unwrap();
    let index = fs::read(repo.join(".git/index")).unwrap();
    let history = Scope::Branch { reference: "main".into(), head: "HEAD".into() };
    assert!(compare(&LocalBackend, repo, &history, 1).await.unwrap().files.is_empty());
    let result = compare(&LocalBackend, repo, &folder("main"), 2).await.unwrap();
    assert_eq!(result.files.len(), 1);
    let sillon = find(&result, Part::Untracked, "sillon.txt");
    assert_eq!(lines(sillon), [(None, Some(1), "SEIGLE")]);
    assert_eq!(result.base.oid.as_ref(), Some(&base));
    assert_eq!(result.base.ancestor_of.as_ref(), Some(&base));
    assert!(result.head.oid.is_none() && result.worktree_stamp.is_some());
    assert!(result.local.is_empty() && !result.private);
    assert_eq!(fs::read(repo.join(".git/index")).unwrap(), index);
}

#[tokio::test]
async fn dev_ins_205_ancetre_jusqu_au_texte_reel_sans_doubler_l_index() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    let base = commit(repo, "prix.txt", "avant\n").await;
    git(repo, &["branch", "sujet"]).await;
    let main = commit(repo, "hors-sujet.txt", "autre\n").await;
    git(repo, &["checkout", "-q", "sujet"]).await;
    commit(repo, "prix.txt", "commité\n").await;
    fs::write(repo.join("prix.txt"), "indexé\n").unwrap();
    git(repo, &["add", "prix.txt"]).await;
    fs::write(repo.join("prix.txt"), "dossier\n").unwrap();
    let result = compare(&LocalBackend, repo, &folder("main"), 3).await.unwrap();
    assert_eq!(result.base.oid.as_ref(), Some(&base));
    assert_eq!(result.base.ancestor_of.as_ref(), Some(&main));
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].path, "prix.txt");
    assert_eq!(lines(&result.files[0]), [(Some(1), None, "avant"), (None, Some(1), "dossier")]);
    assert_eq!(compare(&LocalBackend, repo, &Scope::Local, 4).await.unwrap().files.len(), 2);
}

#[tokio::test]
async fn dev_ins_205_un_commit_seul_et_sa_racine_sans_effets_ulterieurs() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    let first = commit(repo, "origine.txt", "AVANT\n").await;
    let selected = commit(repo, "sillon.txt", "SEIGLE\n").await;
    commit(repo, "suite.txt", &"ÉPI\n".repeat(81)).await;
    fs::write(repo.join("sillon.txt"), "local\n").unwrap();
    let since = Scope::Commits { base: selected.clone(), head: "HEAD".into() };
    let history = compare(&LocalBackend, repo, &since, 1).await.unwrap();
    assert_eq!(history.files[0].lines.len(), 81);
    let result = compare(&LocalBackend, repo, &single(&selected[..10]), 2).await.unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].path, "sillon.txt");
    assert_eq!(lines(&result.files[0]), [(None, Some(1), "SEIGLE")]);
    assert_eq!(result.base.oid.as_ref(), Some(&first));
    assert_eq!(result.head.oid.as_ref(), Some(&selected));
    assert!(result.worktree_stamp.is_none());
    let root = compare(&LocalBackend, repo, &single(&first), 3).await.unwrap();
    assert_eq!(root.files.len(), 1);
    assert_eq!(lines(&root.files[0]), [(None, Some(1), "AVANT")]);
    assert!(root.base.oid.is_none());
    assert_eq!(root.head.oid.as_ref(), Some(&first));
}

#[tokio::test]
async fn dev_ins_205_un_commit_de_fusion_decrit_son_premier_parent() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    commit(repo, "racine", "origine\n").await;
    git(repo, &["checkout", "-qb", "sujet"]).await;
    commit(repo, "sujet", "apport\n").await;
    git(repo, &["checkout", "-q", "main"]).await;
    let parent = commit(repo, "projet", "déjà là\n").await;
    git(repo, &["merge", "-q", "--no-ff", "-m", "fusion", "sujet"]).await;
    let merge = git(repo, &["rev-parse", "HEAD"]).await;
    let result = compare(&LocalBackend, repo, &single(&merge), 1).await.unwrap();
    assert_eq!(result.base.oid.as_ref(), Some(&parent));
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].path, "sujet");
    assert_eq!(lines(&result.files[0]), [(None, Some(1), "apport")]);
}

#[tokio::test]
async fn dev_ins_205_parent_absent_ne_se_confond_pas_avec_une_racine() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    commit(repo, "prix.txt", "pas une racine\n").await;
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]).await;
    let absent = "a".repeat(tree.len());
    let who = "Test <test@example.com> 1000000000 +0000";
    let raw = format!("tree {tree}\nparent {absent}\nauthor {who}\ncommitter {who}\n\ntour\n");
    fs::write(repo.join("objet"), raw).unwrap();
    let shallow = git(repo, &["hash-object", "-t", "commit", "-w", "objet"]).await;
    fs::write(repo.join(".git/shallow"), format!("{shallow}\n")).unwrap();
    let err = compare(&LocalBackend, repo, &single(&shallow), 2).await.unwrap_err();
    assert!(err.to_string().contains("parent"), "{err}");
    for bad in ["main", "HEAD", "--help", "abcd", &absent] {
        assert!(compare(&LocalBackend, repo, &single(bad), 3).await.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn dev_ins_205_le_dossier_ne_cumule_pas_suppression_et_recreation() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    commit(repo, "prix.txt", "avant\n").await;
    git(repo, &["rm", "--cached", "-q", "prix.txt"]).await;
    fs::write(repo.join("prix.txt"), "après\n").unwrap();
    let net = compare(&LocalBackend, repo, &folder("main"), 1).await.unwrap();
    assert!(net.files.is_empty());
    assert_eq!(net.files_omitted, 1);
    let local = compare(&LocalBackend, repo, &Scope::Local, 2).await.unwrap();
    assert_eq!(local.files.len(), 2);
    assert_eq!(find(&local, Part::Staged, "prix.txt").status, ChangeStatus::Deleted);
    assert_eq!(lines(find(&local, Part::Untracked, "prix.txt")), [(None, Some(1), "après")]);
}

#[tokio::test]
async fn dev_ins_205_non_suivis_bornes_et_depot_imbrique_unique() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"]).await;
    commit(repo, "origine", "base\n").await;
    let nested = repo.join("dépôt");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]).await;
    fs::write(nested.join("intérieur"), "ne pas ouvrir\n").unwrap();
    fs::write(repo.join("long.txt"), "ligne\n".repeat(6_000)).unwrap();
    let scope = folder("main");
    let result = compare(&LocalBackend, repo, &scope, 1).await.unwrap();
    assert_eq!(result.files.len(), 2);
    let entry = find(&result, Part::Untracked, "dépôt");
    assert!(entry.repository && entry.lines.is_empty() && entry.omitted.is_none());
    let long = find(&result, Part::Untracked, "long.txt");
    assert_eq!(long.lines.len(), MAX_FILE_LINES);
    assert_eq!(long.omitted, Some(Omitted::FileLimit));
    assert_eq!(long.whole, Some(Whole { added: 6_000, removed: 0, lines: 6_000 }));
    fs::write(repo.join("long.txt"), "autre\n".repeat(6_000)).unwrap();
    let again = compare(&LocalBackend, repo, &scope, 2).await.unwrap();
    assert_ne!(again.worktree_stamp, result.worktree_stamp);
}

#[tokio::test]
async fn dev_ins_205_pas_de_repli_sur_un_historique_prive() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("dossier");
    let private = dir.path().join("repos/folder-0123456789abcdef");
    fs::create_dir(&repo).unwrap();
    fs::create_dir_all(&private).unwrap();
    let args = [format!("--git-dir={}", private.display()), format!("--work-tree={}", repo.display())];
    let (history, folder_arg) = (args[0].as_str(), args[1].as_str());
    git(&repo, &[history, folder_arg, "init", "-q"]).await;
    git(&repo, &[history, folder_arg, "commit", "--allow-empty", "-qm", "point"]).await;
    let point = git(&repo, &[history, folder_arg, "rev-parse", "HEAD"]).await;
    for scope in [folder("main"), single(&point)] {
        assert!(compare_in_place(&repo, dir.path(), &private, &scope, 3).await.is_err());
        assert!(compare_folder(&repo, dir.path(), &private, &scope, 4).await.is_err());
    }
    assert!(compare_folder(&repo, dir.path(), &private, &Scope::Local, 5).await.unwrap().private);
}
