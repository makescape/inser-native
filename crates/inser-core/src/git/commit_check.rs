//! Une validation porte sur l'index affiché. Les modifications non indexées peuvent continuer
//! pendant la rédaction, y compris celles d'un fichier partiellement indexé.

use super::{
    Backend, BackendError, GitOutput, GitStatus, Guard, Path, Result, commit, is_oid, is_staged, parse_status,
    porcelain::{EntryKind, Modes},
    root_stamp, run_ok, status_request, tr, tr_format,
};

/// Objet suivi dans l'index, sans le mode ni le contenu de la copie de travail.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Staged {
    path: String,
    from: Option<String>,
    change: char,
    mode: String,
    oid: String,
}

/// État issu du même `status -z` que le panneau. Le client ne reconstruit pas les objets
/// de l'index à partir des noms de fichiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSnapshot {
    repo: String,
    root: u64,
    branch: String,
    head: Option<String>,
    staged: Vec<Staged>,
}

fn index(status: &GitStatus, modes: &[Option<Modes>], raw: &[u8]) -> Option<Vec<Staged>> {
    // Le parseur d'affichage remplace les octets non UTF-8. Refuser les chemins
    // ambigus dans l'index, sans bloquer les fichiers étrangers à la validation.
    let text = String::from_utf8_lossy(raw);
    let ambiguous = |s: &str| matches!(text, std::borrow::Cow::Owned(_)) && s.contains(char::REPLACEMENT_CHARACTER);
    let headers = text.split('\0').take_while(|r| r.starts_with("# "));
    let complete = |field: &str| headers.clone().filter(|r| r.starts_with(field)).count() == 1;
    let full_oid = |oid: &str| matches!(oid.len(), 40 | 64) && is_oid(oid);
    if !text.ends_with('\0')
        || !complete("# branch.head ")
        || !complete("# branch.oid ")
        || status.branch.head.as_deref().is_none_or(|head| head.is_empty() || ambiguous(head))
        || status.branch.oid.as_deref().is_some_and(|oid| !full_oid(oid))
        || status.entries.len() != modes.len()
    {
        return None;
    }
    let mut staged = Vec::new();
    for (file, mode) in status.entries.iter().zip(modes) {
        let entry = &file.entry;
        if entry.kind == EntryKind::Unmerged {
            return None;
        }
        if !is_staged(entry) {
            continue;
        }
        let mode = mode.as_ref()?;
        if entry.path.is_empty()
            || ambiguous(&entry.path)
            || entry.orig_path.as_deref().is_some_and(ambiguous)
            || entry.orig_path.as_deref() == Some("")
            || !matches!(entry.index, 'A' | 'M' | 'D' | 'R' | 'C' | 'T')
            || !matches!(mode.index_mode.as_str(), "000000" | "100644" | "100755" | "120000" | "160000")
            || !full_oid(&mode.index_oid)
            || (entry.index == 'D') != (mode.index_mode == "000000")
            || (entry.index == 'D') != mode.index_oid.bytes().all(|b| b == b'0')
        {
            return None;
        }
        staged.push(Staged {
            path: entry.path.clone(),
            from: entry.orig_path.clone(),
            change: entry.index,
            mode: mode.index_mode.clone(),
            oid: mode.index_oid.clone(),
        });
    }
    staged.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    if staged.is_empty() || staged.windows(2).any(|p| p[0].path == p[1].path) {
        return None;
    }
    Some(staged)
}

async fn read(backend: &dyn Backend, repo: &Path) -> Result<(GitStatus, Option<Vec<Staged>>)> {
    let mut request = status_request(repo);
    // Une configuration locale peut masquer un sous-module pourtant présent dans l'index.
    request.args.push("--ignore-submodules=none".into());
    let output = run_ok(backend, request).await?;
    let (status, modes) = parse_status(repo, &output.stdout)?;
    let staged = index(&status, &modes, &output.stdout);
    Ok((status, staged))
}

/// Un dépôt sans fichier indexé, en conflit ou sans branche reste consultable.
pub async fn status_for_commit(backend: &dyn Backend, repo: &Path) -> Result<(GitStatus, Option<CommitSnapshot>)> {
    let (status, staged) = read(backend, repo).await?;
    let snapshot = match (status.branch.head.as_ref(), staged) {
        (Some(branch), Some(staged)) => Some(CommitSnapshot {
            repo: status.repo.clone(),
            root: root_stamp(backend, repo).await?,
            branch: branch.clone(),
            head: status.branch.oid.clone(),
            staged,
        }),
        _ => None,
    };
    Ok((status, snapshot))
}

/// Vérifie le bail avant les lectures et juste avant la commande. Le dernier `status` ne
/// verrouille pas le dépôt. Git garde ses verrous et ses hooks habituels pendant le commit.
pub async fn commit_guarded(
    backend: &dyn Backend,
    repo: &Path,
    expected: &CommitSnapshot,
    message: &str,
    guard: Guard<'_>,
) -> Result<GitOutput> {
    guard()?;
    if message.trim().is_empty() || message.contains('\0') {
        return Err(BackendError::Other(
            tr("Enter a valid commit message.", "Saisissez un message de commit valide.").into(),
        ));
    }
    if repo.to_str() != Some(&expected.repo) || root_stamp(backend, repo).await? != expected.root {
        return Err(BackendError::Other(
            tr(
                "The repository changed. Refresh Git and check the repository before committing.",
                "Le dépôt a changé. Actualisez Git et vérifiez le dépôt avant de valider.",
            )
            .into(),
        ));
    }
    let (status, staged) = read(backend, repo).await?;
    if status.branch.head.as_ref() != Some(&expected.branch) || status.branch.oid != expected.head {
        return Err(BackendError::Other(
            tr(
                "The branch or its last commit changed. Review the branch and commit again.",
                "La branche ou son dernier commit a changé. Vérifiez la branche avant de valider à nouveau.",
            )
            .into(),
        ));
    }
    if staged.as_ref() != Some(&expected.staged) {
        return Err(BackendError::Other(
            tr(
                "The index changed. Review the staged files before committing.",
                "Le contenu de l’index a changé. Vérifiez les modifications indexées avant de valider.",
            )
            .into(),
        ));
    }
    guard()?;
    // Aucun ajout implicite ni nouvelle tentative. Un hook peut encore être actif après
    // une coupure SSH, ou le commit avoir réussi avant la perte de sa réponse.
    commit(backend, repo, message).await.map_err(|error| {
        BackendError::Other(tr_format!(
            "Git did not confirm the commit. Check the log before trying again.\n{error}",
            "Git n’a pas confirmé le commit. Vérifiez le journal avant de réessayer.\n{error}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendError, local::LocalBackend};
    use crate::git::{
        fake::{FakeGit, FakeRepo},
        request, run_ok, stage, unguarded,
    };
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const HEAD: &str = "1111111111111111111111111111111111111111";
    const BLOB: &str = "2222222222222222222222222222222222222222";
    const MESSAGE: &str = "Résumé du travail\n\nDétail libre.\n--amend";

    fn shown() -> String {
        format!("# branch.oid {HEAD}\0# branch.head main\x001 MM N... 100644 100644 100644 {HEAD} {BLOB} a.txt\0")
    }

    fn repo() -> &'static Path {
        Path::new("/r")
    }

    #[tokio::test]
    async fn refuse_le_changement_de_branche_de_commit_ou_d_objet_sous_le_meme_nom() {
        let git = FakeGit::new(FakeRepo { status: shown().into_bytes(), ..Default::default() });
        let (_, snapshot) = status_for_commit(git.as_ref(), repo()).await.unwrap();
        let snapshot = snapshot.unwrap();
        for changed in [
            shown().replace("main", "next"),
            shown().replace(HEAD, BLOB),
            shown().replace(BLOB, HEAD),
            shown().replace("100644 100644 100644", "100644 100755 100644"),
            shown().replace("a.txt", "b.txt"),
            shown().replace("1 MM", "1 .M"),
            format!("{}1 M. N... 100644 100644 100644 {HEAD} {BLOB} b.txt\0", shown()),
            format!("{}u UU N... 100644 100644 100644 100644 {HEAD} {HEAD} {HEAD} conflit\0", shown()),
        ] {
            git.repo.lock().unwrap().status = changed.into_bytes();
            assert!(commit_guarded(git.as_ref(), repo(), &snapshot, MESSAGE, &unguarded).await.is_err());
        }
        git.repo.lock().unwrap().status = shown().into_bytes();
        for message in ["", " \n  ", "titre\0corps"] {
            assert!(commit_guarded(git.as_ref(), repo(), &snapshot, message, &unguarded).await.is_err());
        }
        assert!(commit_guarded(git.as_ref(), Path::new("/autre"), &snapshot, MESSAGE, &unguarded).await.is_err());
        git.repo.lock().unwrap().root = Some("/autre".into());
        assert!(commit_guarded(git.as_ref(), repo(), &snapshot, MESSAGE, &unguarded).await.is_err());
        assert!(git.effects().is_empty());
    }

    #[tokio::test]
    async fn refus_des_etats_detaches_tronques_ou_ambigus() {
        for raw in [
            shown().replace("main", "(detached)").into_bytes(),
            shown().replace(&format!("# branch.oid {HEAD}\0"), "").into_bytes(),
            shown().replace(BLOB, "ab").into_bytes(),
            shown().trim_end_matches('\0').as_bytes().to_vec(),
            shown().trim_end_matches('\0').bytes().chain([0xff, 0]).collect(),
        ] {
            let git = FakeGit::new(FakeRepo { status: raw, ..Default::default() });
            assert!(status_for_commit(git.as_ref(), repo()).await.unwrap().1.is_none());
            assert!(git.effects().is_empty());
        }
        let unrelated = shown().bytes().chain([b'?', b' ', 0xff, 0]).collect();
        let git = FakeGit::new(FakeRepo { status: unrelated, ..Default::default() });
        assert!(status_for_commit(git.as_ref(), repo()).await.unwrap().1.is_some());
    }

    #[tokio::test]
    async fn la_derniere_verification_du_bail_precede_le_commit_et_les_hooks_restent_actifs() {
        let git = FakeGit::new(FakeRepo { status: shown().into_bytes(), ..Default::default() });
        let (_, snapshot) = status_for_commit(git.as_ref(), repo()).await.unwrap();
        let snapshot = snapshot.unwrap();
        let calls = AtomicUsize::new(0);
        let guard = || {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 { Ok(()) } else { Err(BackendError::Other("closed".into())) }
        };
        assert!(commit_guarded(git.as_ref(), repo(), &snapshot, MESSAGE, &guard).await.is_err());
        assert!(git.effects().is_empty());
        let modified = format!(
            "{}? untracked.tmp\0",
            shown().replace("1 MM", "1 MD").replace("100644 100644 100644", "100644 100644 000000")
        );
        git.repo.lock().unwrap().status = modified.into_bytes();
        git.repo.lock().unwrap().failing.push("commit".into());
        let out = commit_guarded(git.as_ref(), repo(), &snapshot, MESSAGE, &unguarded).await.unwrap();
        assert!(!out.ok);
        assert!(out.text.contains("pre-commit refused"));
        assert_eq!(git.effects(), [vec!["commit", "-F", "-"]]);
        assert_eq!(git.count(&["add"]), 0);
        assert_eq!(git.count(&["push"]), 0);
    }

    #[tokio::test]
    async fn premier_commit_dans_un_depot_temporaire_ne_prend_que_l_index() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        let backend = &LocalBackend;
        if !super::super::tests::git_available().await {
            return;
        }
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.hooksPath", ".git/test-hooks"],
        ] {
            run_ok(backend, request(path, args)).await.unwrap();
        }
        fs::write(path.join("index.txt"), "staged\n").unwrap();
        stage(backend, path, &["index.txt".into()]).await.unwrap();
        let (status, snapshot) = status_for_commit(backend, path).await.unwrap();
        assert!(status.branch.oid.is_none());
        let snapshot = snapshot.unwrap();
        fs::write(path.join("index.txt"), "unstaged\n").unwrap();
        fs::write(path.join("autre.txt"), "other\n").unwrap();
        let out = commit_guarded(backend, path, &snapshot, MESSAGE, &unguarded).await.unwrap();
        assert!(out.ok, "{}", out.text);
        let show = run_ok(backend, request(path, &["show", "HEAD:index.txt"])).await.unwrap();
        assert_eq!(show.stdout, b"staged\n");
        let files = run_ok(backend, request(path, &["ls-tree", "--name-only", "HEAD"])).await.unwrap();
        assert_eq!(files.stdout_text().trim(), "index.txt");
        let log = run_ok(backend, request(path, &["log", "-1", "--format=%B"])).await.unwrap();
        assert_eq!(log.stdout_text().trim(), MESSAGE);
        assert!(commit_guarded(backend, path, &snapshot, MESSAGE, &unguarded).await.is_err());
    }
}
