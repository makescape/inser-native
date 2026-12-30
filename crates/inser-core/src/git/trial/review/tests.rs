//! Une PR et son dépôt de base, entièrement fabriqués dans un dossier jetable.

use std::fs;
use std::process::Command;

use tempfile::TempDir;

use super::*;

struct Forge {
    _dir: TempDir,
    /// Le dépôt de l'utilisateur, un clone d'avant la PR.
    local: String,
    /// Le dépôt de base, avec `refs/pull/7/head`.
    url: String,
    base: String,
    head: String,
    copies: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false"])
        .args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn forge() -> Forge {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let origin = root.join("origin");
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    fs::write(origin.join("a.txt"), "un\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-qm", "base"]);
    let base = git(&origin, &["rev-parse", "HEAD"]);
    git(&root, &["clone", "-q", "origin", "local"]);
    // La PR part de la base, puis la cible avance.
    git(&origin, &["checkout", "-q", "-b", "pr"]);
    fs::write(origin.join("a.txt"), "deux\n").unwrap();
    git(&origin, &["commit", "-qam", "tête"]);
    let head = git(&origin, &["rev-parse", "HEAD"]);
    git(&origin, &["update-ref", "refs/pull/7/head", &head]);
    git(&origin, &["checkout", "-q", "main"]);
    git(&origin, &["branch", "-qD", "pr"]);
    fs::write(origin.join("b.txt"), "ailleurs\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-qm", "suite"]);
    let copies = root.join("copies");
    fs::create_dir(&copies).unwrap();
    let text = |path: PathBuf| path.to_str().unwrap().to_string();
    Forge { local: text(root.join("local")), url: format!("file://{}", origin.display()), base, head, copies, _dir: dir }
}

impl Forge {
    fn asked(&self) -> Asked<'_> {
        Asked { repo: &self.local, id: "r-1", url: &self.url, pull: "refs/pull/7/head", target: "main", head: &self.head }
    }

    async fn freeze(&self) -> Result<Frozen, FreezeError> {
        freeze_on(&LocalBackend, self.asked(), "file").await
    }

    fn refs(&self) -> String {
        git(Path::new(&self.local), &["for-each-ref", "--format=%(refname)"])
    }
}

#[tokio::test]
async fn la_pr_est_figee_sur_son_ancetre_commun_sans_toucher_au_depot() {
    let f = forge();
    let local = Path::new(&f.local);
    let before = (git(local, &["status", "--porcelain=v2", "--branch"]), git(local, &["branch", "-a"]));
    let frozen = f.freeze().await.unwrap();
    assert_eq!((frozen.head.as_str(), frozen.base.as_str()), (f.head.as_str(), f.base.as_str()));
    assert_ne!(frozen.target, f.base, "la cible a avancé");
    assert_eq!((frozen.files, frozen.bytes), (1, 3));
    assert_eq!((git(local, &["status", "--porcelain=v2", "--branch"]), git(local, &["branch", "-a"])), before);
    assert!(!local.join(".git/FETCH_HEAD").exists());
    assert_eq!(remotes(&f.local).await.unwrap().len(), 1);
    // Redemandée, la même relecture retrouve le même état.
    assert_eq!(f.freeze().await.unwrap(), frozen);
}

#[tokio::test]
async fn une_pr_qui_a_avance_est_refusee_et_ne_laisse_rien() {
    let f = forge();
    let shown = f.base.clone();
    let asked = Asked { head: &shown, ..f.asked() };
    let refused = freeze_on(&LocalBackend, asked, "file").await.unwrap_err();
    assert_eq!(refused, FreezeError::Moved { now: f.head.clone() });
    assert!(!f.refs().contains("refs/inser"));
}

#[tokio::test]
async fn aucun_programme_nomme_par_le_depot_ne_part() {
    let f = forge();
    let local = Path::new(&f.local);
    let witness = f.copies.join("lance");
    let run = format!("touch {}", witness.display());
    for (key, value) in [
        ("core.sshCommand", run.as_str()), ("core.fsmonitor", run.as_str()), ("credential.helper", &format!("!{run}")),
        ("remote.origin.uploadpack", run.as_str()), ("core.hooksPath", f.copies.to_str().unwrap()),
        (&format!("url.ext::{run} .insteadOf"), &f.url),
    ] {
        git(local, &["config", key, value]);
    }
    let hook = f.copies.join("reference-transaction");
    fs::write(&hook, format!("#!/bin/sh\n{run}\n")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    f.freeze().await.unwrap();
    assert!(!witness.exists());
}

#[tokio::test]
async fn les_copies_partent_avec_les_references_sauf_celle_qui_a_change() {
    let f = forge();
    let frozen = f.freeze().await.unwrap();
    let mut copies = Vec::new();
    for (name, revision) in [("base", &frozen.base), ("tete", &frozen.head)] {
        copies.push(prepare_copy(&f.copies, &f.local, name, revision).await.unwrap());
    }
    fs::write(Path::new(&copies[1]).join("a.txt"), "changé\n").unwrap();
    let kept = retire_pr(&f.local, "r-1", &copies).await.unwrap();
    assert_eq!(kept.iter().map(|(path, _)| path).collect::<Vec<_>>(), [&copies[1]]);
    assert!(!Path::new(&copies[0]).exists() && Path::new(&copies[1]).join("a.txt").exists());
    assert!(!f.refs().contains("refs/inser"));
    // Une seconde fois, il ne reste que la copie gardée à redire.
    assert_eq!(retire_pr(&f.local, "r-1", &copies).await.unwrap().len(), 1);
}

#[tokio::test]
async fn les_entrees_douteuses_sont_refusees_avant_tout_reseau() {
    let f = forge();
    for (id, target, head) in [
        ("../x", "main", f.head.as_str()), ("r-1", "main:refs/heads/main", f.head.as_str()),
        ("r-1", "-x..y", f.head.as_str()), ("r-1", "main", "abc"),
    ] {
        let asked = Asked { id, target, head, ..f.asked() };
        assert!(freeze_on(&LocalBackend, asked, "file").await.is_err(), "{id} {target} {head}");
    }
    for url in ["file:///tmp/x", "ext::sh -c id", "http://github.com/a/b", "/tmp/x", "https://github.com/a/b c", ""] {
        assert!(freeze_pr(Asked { url, ..f.asked() }).await.is_err(), "{url}");
    }
    assert!(!f.refs().contains("refs/inser"));
}

#[test]
fn l_adresse_vient_du_distant_qui_designe_le_depot_de_base() {
    let pr = PrRef::github("equipe", "projet", 7).unwrap();
    let remotes = ["git@github.com:moi/projet.git", "git@github.com:Equipe/Projet.git"];
    assert_eq!(source_url(remotes, &pr), "git@github.com:Equipe/Projet.git");
    assert_eq!(source_url(["git@github.com:moi/projet.git"], &pr), "https://github.com/equipe/projet.git");
    assert_eq!(source_url(["http://github.com/equipe/projet"], &pr), "https://github.com/equipe/projet.git");

    let mr = PrRef::gitlab("gitlab.exemple.org", "equipe/outils/app", 7).unwrap();
    let remotes = ["git@gitlab.autre.org:equipe/outils/app.git", "git@gitlab.exemple.org:equipe/outils/app.git"];
    assert_eq!(source_url(remotes, &mr), "git@gitlab.exemple.org:equipe/outils/app.git");
    assert_eq!(source_url(["git@github.com:equipe/app.git"], &mr), "https://gitlab.exemple.org/equipe/outils/app.git");
    assert_eq!((pr.git_ref(), mr.git_ref()), ("refs/pull/7/head".into(), "refs/merge-requests/7/head".into()));
}

#[tokio::test]
async fn les_regles_viennent_de_la_cible_et_jamais_d_un_lien() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let commit = |name: &str| { git(&root, &["add", "-A"]); git(&root, &["commit", "-q", "--allow-empty", "-m", name]); git(&root, &["rev-parse", "HEAD"]) };
    let repo = root.to_str().unwrap();
    assert_eq!(rules(repo, &commit("sans")).await.unwrap(), None);
    fs::write(root.join("REVIEW.md"), "Cherche les fuites.\n").unwrap();
    let with = commit("avec");
    assert_eq!(rules(repo, &with).await.unwrap().as_deref(), Some("Cherche les fuites.\n"));
    // Un nom n'est jamais un motif, un dossier n'est jamais un texte.
    assert_eq!(text_at(repo, &with, "REVIEW.*").await.unwrap(), None);
    assert_eq!(text_at(repo, &with, "").await.map_err(drop).unwrap_or(None), None);
    fs::write(root.join("REVIEW.md"), "é".repeat(RULES_BYTES)).unwrap();
    assert_eq!(rules(repo, &commit("long")).await.unwrap().unwrap().len(), RULES_BYTES);
    #[cfg(unix)]
    {
        fs::remove_file(root.join("REVIEW.md")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("REVIEW.md")).unwrap();
        assert_eq!(rules(repo, &commit("lien")).await.unwrap(), None);
    }
}
