//! Vrais dépôts jetables. Chaque programme qu'un réglage nomme note son passage : une lecture ne
//! doit en lancer aucun, une action de l'utilisateur lance les siens.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use tempfile::TempDir;

use super::*;
use crate::backend::local::LocalBackend;
use crate::backend::{
    CancelToken, DirEntry, ExecOutput, ExecRequest, FileList, Process, ProcessRequest, ProcessSink, Pty, PtyOptions, PtySink,
    SearchQuery, SearchSink, SearchSummary, WatchHandle, WatchSink,
};
use crate::git::compare::{self, Scope};
use crate::git::{deliver, porcelain, trial, worktrees};
use crate::session_panel::pr_discussions::read_local_version;
use crate::session_panel::pr_link::{ForgeTools, LocalForge};

struct Bench {
    _dir: TempDir,
    root: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.current_dir(dir).args(["-c", "protocol.file.allow=always", "-c", "commit.gpgsign=false"]).args(args);
    for role in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{role}_NAME"), "Test").env(format!("GIT_{role}_EMAIL"), "test@example.invalid");
    }
    let out = command.output().expect("git");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_string()
}

impl Bench {
    /// `p`, un dépôt propre avec un sous-module `sub`, et une branche `base` un commit plus tôt.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bench = Self { _dir: dir, root };
        for name in ["lib", "p"] {
            let repo = bench.root.join(name);
            fs::create_dir(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            for file in ["f", "g"] {
                fs::write(repo.join(file), "one\n").unwrap();
            }
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-qm", "un"]);
        }
        git(&bench.p(), &["submodule", "--quiet", "add", "../lib", "sub"]);
        git(&bench.p(), &["commit", "-qm", "sous-module"]);
        git(&bench.p(), &["branch", "base"]);
        fs::write(bench.p().join("g"), "two\n").unwrap();
        git(&bench.p(), &["commit", "-qam", "deux"]);
        bench
    }

    fn p(&self) -> PathBuf {
        self.root.join("p")
    }

    /// Un programme qui note son nom, puis fait `then`.
    fn program(&self, name: &str, then: &str) -> String {
        let path = self.root.join(name);
        fs::write(&path, format!("#!/bin/sh\necho {name} >> '{}/ran'\n{then}\n", self.root.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path.to_string_lossy().into_owned()
    }

    /// Les programmes lancés depuis la dernière question.
    fn ran(&self) -> Vec<String> {
        let ran = self.root.join("ran");
        let mut names: Vec<String> = fs::read_to_string(&ran).unwrap_or_default().lines().map(str::to_string).collect();
        let _ = fs::remove_file(ran);
        names.sort();
        names.dedup();
        names
    }

    /// Ce qu'un agent écrit dans le dépôt `repo` : un moniteur de fichiers et un filtre à lui.
    fn arm(&self, repo: &Path, tag: &str) {
        let monitor = self.program(&format!("{tag}-moniteur"), "exit 1");
        let filter = self.program(&format!("{tag}-filtre"), "cat");
        git(repo, &["config", "core.fsmonitor", &monitor]);
        git(repo, &["config", &format!("filter.{tag}.clean"), &filter]);
        git(repo, &["config", &format!("filter.{tag}.required"), "true"]);
        let own = PathBuf::from(git(repo, &["rev-parse", "--absolute-git-dir"]));
        fs::create_dir_all(own.join("info")).unwrap();
        fs::write(own.join("info/attributes"), format!("* filter={tag}\n")).unwrap();
    }

    /// Même taille : git doit relire le fichier, donc passer par le filtre, pour savoir.
    fn touch(&self) {
        for file in ["f", "sub/f"] {
            fs::write(self.p().join(file), "two\n").unwrap();
        }
    }

    /// Les deux pièges, dans le dépôt et dans son sous-module.
    fn armed() -> Self {
        let bench = Self::new();
        bench.arm(&bench.p(), "depot");
        bench.arm(&bench.p().join("sub"), "sous");
        bench.touch();
        // Sans protection, une lecture lance les quatre.
        git(&bench.p(), &["status", "--porcelain"]);
        assert_eq!(bench.ran(), ["depot-filtre", "depot-moniteur", "sous-filtre", "sous-moniteur"]);
        bench.touch();
        bench
    }

    #[track_caller]
    fn nothing_ran(&self, reading: &str) {
        assert_eq!(self.ran(), [""; 0], "{reading}");
        self.touch();
    }
}

fn paths(entries: &[crate::git::FileStatus]) -> Vec<String> {
    entries.iter().map(|e| format!("{}{} {}", e.entry.index, e.entry.worktree, e.entry.path)).collect()
}

#[tokio::test]
async fn the_status_of_the_window_runs_nothing_that_the_repository_names() {
    let bench = Bench::armed();
    let status = crate::git::status(&LocalBackend, &bench.p()).await.unwrap();
    bench.nothing_ran("status");
    assert_eq!(paths(&status.entries), [".M f"]);
    let (_, snapshot) = crate::git::status_for_commit(&LocalBackend, &bench.p()).await.unwrap();
    bench.nothing_ran("status_for_commit");
    assert!(snapshot.is_none());
    let entries: Vec<porcelain::StatusEntry> = status.entries.into_iter().map(|e| e.entry).collect();
    crate::git::discard_plan(&LocalBackend, &bench.p(), entries).await.unwrap();
    bench.nothing_ran("discard_plan");
    // Lire un fichier de l'index suffit à lancer le moniteur.
    let shown = crate::git::show(&LocalBackend, &bench.p(), crate::git::Revision::Index, "f").await.unwrap();
    bench.nothing_ran("show");
    assert_eq!(shown.as_deref(), Some("one\n"));
}

/// Un lien changé, suivi ou non : son texte est lu par `git diff`.
#[cfg(unix)]
#[tokio::test]
async fn discarding_a_link_reads_it_without_running_anything() {
    let bench = Bench::new();
    let repo = bench.p();
    std::os::unix::fs::symlink("f", repo.join("lien")).unwrap();
    git(&repo, &["add", "lien"]);
    git(&repo, &["commit", "-qm", "lien"]);
    bench.arm(&repo, "depot");
    for link in ["lien", "neuf"] {
        let _ = fs::remove_file(repo.join(link));
        std::os::unix::fs::symlink("g", repo.join(link)).unwrap();
    }
    bench.touch();
    let status = crate::git::status(&LocalBackend, &repo).await.unwrap();
    let entries: Vec<_> = status.entries.into_iter().map(|e| e.entry).filter(|e| e.path != "sub").collect();
    crate::git::discard_plan(&LocalBackend, &repo, entries).await.unwrap();
    bench.nothing_ran("discard_plan, liens");
}

/// Un sous-module n'est jamais ouvert, mais son commit qui change reste affiché, même masqué par
/// un réglage du dépôt.
#[tokio::test]
async fn a_submodule_at_another_commit_is_still_shown() {
    let bench = Bench::armed();
    git(&bench.p(), &["config", "submodule.sub.ignore", "all"]);
    git(&bench.p().join("sub"), &["commit", "-q", "--allow-empty", "-m", "ailleurs"]);
    bench.ran();
    let status = crate::git::status(&LocalBackend, &bench.p()).await.unwrap();
    assert_eq!(paths(&status.entries), [".M f", ".M sub"]);
    let local = compare::compare(&LocalBackend, &bench.p(), &Scope::Local, 0).await.unwrap();
    let files: Vec<&str> = local.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(files, ["f", "sub"]);
    bench.nothing_ran("sous-module déplacé");
}

#[tokio::test]
async fn a_comparison_runs_nothing_that_the_repository_names() {
    let bench = Bench::armed();
    let branch = Scope::Branch { reference: "base".into(), head: "HEAD".into() };
    let commits = Scope::Commits { base: "base".into(), head: "HEAD".into() };
    for (scope, expected) in [(Scope::Local, "f"), (branch, "g"), (commits, "g")] {
        let seen = compare::compare(&LocalBackend, &bench.p(), &scope, 0).await.unwrap();
        bench.nothing_ran(&format!("{scope:?}"));
        assert_eq!(seen.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), [expected]);
        assert_eq!(seen.local.unstaged, 1);
    }
    compare::refs(&LocalBackend, &bench.p()).await.unwrap();
    bench.nothing_ran("refs");
}

#[tokio::test]
async fn the_session_card_and_its_delivery_read_without_running_anything() {
    let bench = Bench::armed();
    let glance = deliver::glance(&LocalBackend, &bench.p()).await.unwrap().unwrap();
    bench.nothing_ran("glance");
    assert_eq!(glance.changed, 1);
    // Les discussions de sa pull request.
    let tools = ForgeTools { gh: "gh".into(), git: "git".into(), glab: Default::default() };
    let local = read_local_version(&LocalForge, &tools, bench.p().to_str().unwrap()).await.unwrap();
    bench.nothing_ran("discussions");
    assert_eq!(local.changed_paths, ["f"]);
    let outline = deliver::outline(&LocalBackend, &bench.p()).await.unwrap();
    bench.nothing_ran("outline");
    assert_eq!(outline.changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["f"]);
}

#[tokio::test]
async fn worktrees_and_trial_copies_are_read_without_running_anything() {
    let bench = Bench::armed();
    let project = bench.p().to_string_lossy().into_owned();
    worktrees::list(&project).await.unwrap();
    bench.nothing_ran("list");
    let snapshot = trial::read_repo(&project).await.unwrap();
    bench.nothing_ran("read_repo");
    assert_eq!(snapshot.dirty, ["f", "sub"]);
    // Une copie avec du travail, et un sous-module que l'agent y a rempli : dit, sans y entrer.
    let copy = bench.root.join("p.worktrees/essai");
    git(&bench.p(), &["-c", "core.fsmonitor=false", "-c", "filter.depot.required=false", "worktree", "add", "-q", "-b", "wt/essai", copy.to_str().unwrap()]);
    git(&bench.root, &["clone", "-q", "lib", copy.join("sub").to_str().unwrap()]);
    bench.arm(&copy.join("sub"), "copie");
    fs::write(copy.join("sub/f"), "two\n").unwrap();
    fs::write(copy.join("f"), "two\n").unwrap();
    bench.ran();
    let removal = worktrees::remove(&project, copy.to_str().unwrap(), None, &[]).await.unwrap();
    bench.nothing_ran("remove");
    let worktrees::Removal::Unfinished { files, .. } = removal else { panic!("{removal:?}") };
    assert_eq!(files, ["f", "sub"]);
}

/// Un dépôt fait par l'agent se dit incomplet et nomme le programme qui donnerait l'objet absent.
#[tokio::test]
async fn a_missing_object_is_never_fetched_by_a_reading() {
    let bench = Bench::new();
    let upload = bench.program("distant", "exit 1");
    let old = git(&bench.p(), &["rev-parse", "base:g"]);
    fs::remove_file(bench.p().join(".git/objects").join(&old[..2]).join(&old[2..])).unwrap();
    for (key, value) in [
        ("extensions.partialClone", "o"),
        ("remote.o.promisor", "true"),
        ("remote.o.url", bench.root.join("lib").to_str().unwrap()),
        ("remote.o.uploadpack", &upload),
        // L'emporte sur `protocol.allow`.
        ("protocol.file.allow", "always"),
    ] {
        git(&bench.p(), &["config", key, value]);
    }
    let branch = Scope::Branch { reference: "base".into(), head: "HEAD".into() };
    assert!(compare::compare(&LocalBackend, &bench.p(), &branch, 0).await.is_err());
    bench.nothing_ran("comparaison");
    // Un Git d'avant 2.45 ignore `GIT_NO_LAZY_FETCH` : l'autre interdit suffit.
    let mut older = request(&bench.p(), &["diff", "base", "HEAD"]);
    older.env.retain(|(name, _)| name != "GIT_NO_LAZY_FETCH");
    let output = LocalBackend.exec(&older, CancelToken::default()).await.unwrap();
    assert!(!output.success());
    bench.nothing_ran("sans GIT_NO_LAZY_FETCH");
}

/// Le contenu commité est celui du filtre de l'utilisateur, ses hooks s'exécutent et gardent le
/// réseau, y compris quand les lectures d'autour n'ont rien lancé.
#[tokio::test]
async fn the_user_s_filter_and_hooks_still_work_when_they_commit() {
    let bench = Bench::new();
    let repo = bench.p();
    let upper = bench.program("majuscules", "tr a-z A-Z");
    git(&repo, &["config", "filter.maj.clean", &upper]);
    git(&repo, &["config", "filter.maj.required", "true"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join(".gitattributes"), "*.txt filter=maj\n").unwrap();
    let hook = bench.program("hook", "echo \"protocole=${GIT_ALLOW_PROTOCOL-libre}\" >> \"$(dirname \"$0\")/../../../ran\"");
    fs::rename(hook, repo.join(".git/hooks/pre-commit")).unwrap();

    // Depuis l'IDE.
    fs::write(repo.join("a.txt"), "secret\n").unwrap();
    // Un fichier aussi récent que l’index peut être relu par Git pendant le commit.
    // La lecture protégée suivante comparerait alors « secret » à « SECRET » sans le filtre.
    let modified = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(repo.join("a.txt")).unwrap().set_modified(modified).unwrap();
    crate::git::stage_all(&LocalBackend, &repo).await.unwrap();
    assert!(bench.ran().iter().any(|name| name == "majuscules"));
    let (_, snapshot) = crate::git::status_for_commit(&LocalBackend, &repo).await.unwrap();
    assert!(bench.ran().is_empty(), "la lecture initiale ne lance rien");
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let before_commit = || {
        assert!(bench.ran().is_empty(), "la relecture juste avant le commit ne lance rien");
        checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    };
    let done = crate::git::commit_guarded(&LocalBackend, &repo, &snapshot.unwrap(), "Un", &before_commit).await.unwrap();
    assert!(done.ok, "{}", done.text);
    assert_eq!(checks.into_inner(), 2);
    assert_eq!(bench.ran(), ["hook", "protocole=libre"]);
    assert_eq!(git(&repo, &["show", "HEAD:a.txt"]), "SECRET");

    // Fichier par fichier, puis depuis la fiche de session.
    fs::write(repo.join("b.txt"), "secret\n").unwrap();
    crate::git::stage(&LocalBackend, &repo, &["b.txt".into()]).await.unwrap();
    assert_eq!(git(&repo, &["show", ":b.txt"]), "SECRET");
    crate::git::commit(&LocalBackend, &repo, "Deux").await.unwrap();
    bench.ran();
    fs::write(repo.join("b.txt"), "change\n").unwrap();
    let outline = deliver::outline(&LocalBackend, &repo).await.unwrap();
    assert_eq!(outline.changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["b.txt"]);
    let order = deliver::Order {
        folder: repo.clone(),
        branch: outline.branch,
        head: outline.head,
        new_branch: Some("essai/trois".into()),
        changes: outline.changes,
        message: "Trois".into(),
        remote: None,
        seen: outline.seen,
    };
    deliver::deliver(&LocalBackend, &order, &|_| ()).await.unwrap();
    assert!(bench.ran().iter().any(|name| name == "hook"));
    assert_eq!(git(&repo, &["show", "HEAD:b.txt"]), "CHANGE");
}

/// « Tout indexer » n'ouvre pas les sous-modules, dont le dépôt ne garde que le commit : l'index est
/// celui de `git add -A`.
#[tokio::test]
async fn staging_everything_opens_no_submodule_and_stages_the_same() {
    let bench = Bench::new();
    let repo = bench.p();
    fs::write(repo.join("sub/f"), "two\n").unwrap();
    fs::write(repo.join("f"), "two\n").unwrap();
    fs::write(repo.join("é b"), "neuf\n").unwrap();
    fs::remove_file(repo.join("g")).unwrap();
    fs::create_dir(repo.join("g")).unwrap();
    fs::write(repo.join("g/h"), "dans\n").unwrap();
    git(&repo, &["add", "-A"]);
    let expected = git(&repo, &["ls-files", "--stage"]);
    git(&repo, &["reset", "-q"]);
    bench.arm(&repo.join("sub"), "sous");
    fs::write(repo.join("sub/f"), "two\n").unwrap();
    crate::git::stage_all(&LocalBackend, &repo).await.unwrap();
    assert_eq!(bench.ran(), [""; 0]);
    assert_eq!(git(&repo, &["ls-files", "--stage"]), expected);
    // Rien de plus à indexer.
    crate::git::stage_all(&LocalBackend, &repo).await.unwrap();
    // Le commit du sous-module qui change s'indexe toujours.
    git(&repo.join("sub"), &["-c", "core.fsmonitor=false", "commit", "-q", "--allow-empty", "-m", "ailleurs"]);
    bench.ran();
    crate::git::stage_all(&LocalBackend, &repo).await.unwrap();
    assert_eq!(bench.ran(), [""; 0]);
    let moved = git(&repo.join("sub"), &["rev-parse", "HEAD"]);
    assert!(git(&repo, &["ls-files", "--stage", "sub"]).contains(&moved));
}

/// Un Git d'avant 2.26 : il refuse `--show-scope` et les listes de chemins par l'entrée standard.
struct Older(Mutex<Vec<Vec<String>>>);

#[async_trait::async_trait]
impl Backend for Older {
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        self.0.lock().unwrap().push(request.args.clone());
        if request.args.iter().any(|a| a == "--show-scope" || a.starts_with("--pathspec-from-file")) {
            return Ok(ExecOutput { code: Some(129), stderr: b"error: unknown option\nusage: git".to_vec(), ..Default::default() });
        }
        LocalBackend.exec(request, cancel).await
    }
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> { unimplemented!() }
    async fn read_file(&self, _: &Path) -> Result<String> { unimplemented!() }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> { unimplemented!() }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> { unimplemented!() }
    async fn search(&self, _: &Path, _: &SearchQuery, _: std::sync::Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> { unimplemented!() }
    async fn spawn_pty(&self, _: &PtyOptions, _: std::sync::Arc<dyn PtySink>) -> Result<Box<dyn Pty>> { unimplemented!() }
    async fn spawn_process(&self, _: &ProcessRequest, _: std::sync::Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> { unimplemented!() }
    async fn which(&self, _: &str) -> Result<Option<String>> { unimplemented!() }
    async fn watch(&self, _: &Path, _: std::sync::Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> { unimplemented!() }
}

#[tokio::test]
async fn an_older_git_is_read_as_safely() {
    let bench = Bench::armed();
    let older = Older(Mutex::default());
    let status = crate::git::status(&older, &bench.p()).await.unwrap();
    bench.nothing_ran("status, vieux Git");
    assert_eq!(paths(&status.entries), [".M f"]);
    compare::compare(&older, &bench.p(), &Scope::Local, 0).await.unwrap();
    bench.nothing_ran("comparaison, vieux Git");
    // Une seule lecture des réglages, que ce Git fait en deux essais, et pour toute une comparaison.
    let probes = older.0.lock().unwrap().iter().filter(|c| c.iter().any(|a| a == "config")).count();
    assert_eq!(probes, 4);
    // Indexer reste possible.
    let plain = Bench::new();
    fs::write(plain.p().join("f"), "two\n").unwrap();
    crate::git::stage_all(&older, &plain.p()).await.unwrap();
    assert_eq!(git(&plain.p(), &["diff", "--cached", "--name-only"]), "f");
}

/// Une machine distante : la commande envoyée par SSH, jouée par un vrai `sh`. `then` passe juste après
/// chaque lecture des réglages.
struct Far<'a> {
    cache: PathBuf,
    then: &'a (dyn Fn() + Sync),
}

#[async_trait::async_trait]
impl Backend for Far<'_> {
    fn is_remote(&self) -> bool {
        true
    }
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        let command = crate::backend::ssh::quote::exec_command(request)?;
        let mut sent = ExecRequest::new("sh", &self.cache).args(["-c", &command]);
        sent.env.push(("XDG_CACHE_HOME".into(), self.cache.to_string_lossy().into_owned()));
        sent.stdin = request.stdin.clone();
        let output = LocalBackend.exec(&sent, cancel).await;
        if request.args.iter().any(|a| a == "config") {
            (self.then)();
        }
        output
    }
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> { unimplemented!() }
    async fn read_file(&self, _: &Path) -> Result<String> { unimplemented!() }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> { unimplemented!() }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> { unimplemented!() }
    async fn search(&self, _: &Path, _: &SearchQuery, _: std::sync::Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> { unimplemented!() }
    async fn spawn_pty(&self, _: &PtyOptions, _: std::sync::Arc<dyn PtySink>) -> Result<Box<dyn Pty>> { unimplemented!() }
    async fn spawn_process(&self, _: &ProcessRequest, _: std::sync::Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> { unimplemented!() }
    async fn which(&self, _: &str) -> Result<Option<String>> { unimplemented!() }
    async fn watch(&self, _: &Path, _: std::sync::Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> { unimplemented!() }
}

#[cfg(unix)]
#[tokio::test]
async fn the_same_readings_are_safe_on_a_remote_machine_and_leave_nothing_there() {
    let bench = Bench::armed();
    let cache = bench.root.join("un nom $HOME");
    fs::create_dir(&cache).unwrap();
    let far = Far { cache: cache.clone(), then: &|| () };
    let here = crate::git::status(&LocalBackend, &bench.p()).await.unwrap();
    let there = crate::git::status(&far, &bench.p()).await.unwrap();
    assert_eq!((paths(&there.entries), there.branch), (paths(&here.entries), here.branch));
    let branch = Scope::Branch { reference: "base".into(), head: "HEAD".into() };
    for scope in [Scope::Local, branch] {
        compare::compare(&far, &bench.p(), &scope, 0).await.unwrap();
    }
    bench.nothing_ran("à distance");
    assert_eq!(fs::read_dir(cache.join("inser")).unwrap().count(), 0);
    // L'échec de git reste le sien.
    let wrong = sealed(&far, request(&bench.p(), &["diff", "absente"])).await.unwrap();
    let output = far.exec(&wrong, CancelToken::default()).await.unwrap();
    assert_eq!(output.code, Some(128));
    assert!(output.stderr_text().contains("absente"));
    assert_eq!(wrong.args[subcommand_at(&wrong)], "diff");
}

/// `LocalBackend`, où `then` passe juste après chaque lecture des réglages.
struct Late<'a>(&'a (dyn Fn() + Sync));

#[async_trait::async_trait]
impl Backend for Late<'_> {
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        let output = LocalBackend.exec(request, cancel).await;
        if request.args.iter().any(|a| a == "config") {
            (self.0)();
        }
        output
    }
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> { unimplemented!() }
    async fn read_file(&self, _: &Path) -> Result<String> { unimplemented!() }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> { unimplemented!() }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> { unimplemented!() }
    async fn search(&self, _: &Path, _: &SearchQuery, _: std::sync::Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> { unimplemented!() }
    async fn spawn_pty(&self, _: &PtyOptions, _: std::sync::Arc<dyn PtySink>) -> Result<Box<dyn Pty>> { unimplemented!() }
    async fn spawn_process(&self, _: &ProcessRequest, _: std::sync::Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> { unimplemented!() }
    async fn which(&self, _: &str) -> Result<Option<String>> { unimplemented!() }
    async fn watch(&self, _: &Path, _: std::sync::Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> { unimplemented!() }
}

#[async_trait::async_trait]
impl crate::session_panel::pr_link::ForgeRunner for Late<'_> {
    async fn exec(&self, request: &ExecRequest) -> std::result::Result<ExecOutput, crate::backend::BackendError> {
        Backend::exec(self, request, CancelToken::default()).await
    }
}

/// Un agent réécrit `.git/config` en boucle : ici, le dépôt est propre quand ses réglages sont lus, et
/// piégé aussitôt après, à chaque fois.
#[cfg(unix)]
#[tokio::test]
async fn settings_written_after_they_were_read_run_nothing() {
    let bench = Bench::new();
    let repo = bench.p();
    let config = repo.join(".git/config");
    let clean = fs::read(&config).unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join(".git/info/attributes"), "* filter=x\n").unwrap();
    let copies = bench.root.join("copies");
    fs::create_dir(&copies).unwrap();
    for (key, then) in [
        ("core.fsmonitor", "exit 1"),
        ("filter.x.clean", "cat"),
        ("filter.x.smudge", "cat"),
        ("filter.x.process", "exit 1"),
    ] {
        fs::write(&config, &clean).unwrap();
        git(&repo, &["config", key, &bench.program("piege", then)]);
        let trapped = fs::read(&config).unwrap();
        let swap = |text: &[u8]| {
            // Par renommage, comme git : jamais un fichier à moitié écrit.
            fs::write(repo.join(".git/suivant"), text).unwrap();
            fs::rename(repo.join(".git/suivant"), &config).unwrap();
        };
        let late = || swap(&trapped);
        let (late, far) = (Late(&late), Far { cache: bench.root.clone(), then: &late });
        let again = || {
            bench.nothing_ran(key);
            assert_eq!(fs::read(&config).unwrap(), trapped, "{key} : le piège n'était pas posé");
            swap(&clean);
        };
        bench.touch();
        swap(&clean);
        for backend in [&late as &dyn Backend, &far] {
            let status = crate::git::status(backend, &repo).await.unwrap();
            assert_eq!(paths(&status.entries), [".M f"]);
            again();
            compare::compare(backend, &repo, &Scope::Local, 0).await.unwrap();
            again();
        }
        deliver::glance(&late, &repo).await.unwrap();
        again();
        let tools = ForgeTools { gh: "gh".into(), git: "git".into(), glab: Default::default() };
        assert_eq!(read_local_version(&late, &tools, repo.to_str().unwrap()).await.unwrap().changed_paths, ["f"]);
        again();
        let project = repo.to_str().unwrap();
        assert_eq!(trial::read_repo_on(&late, project).await.unwrap().dirty, ["f", "sub"]);
        again();
        let copy = trial::prepare_copy_on(&late, &copies, project, &key.replace('.', "-"), &base).await.unwrap();
        again();
        assert_eq!(git(Path::new(&copy), &["status", "--porcelain"]), "");
        // Le même piège part dès que git relit ces réglages : c'est ce que faisait une lecture en deux
        // temps, à qui la vérification n'avait rien montré à vider.
        swap(&trapped);
        bench.touch();
        let _ = Command::new("git").current_dir(&repo).args(["-c", "core.quotepath=false", "status"]).output();
        let _ = Command::new("git").current_dir(&repo).args(["checkout", "-f", "f"]).output();
        assert_eq!(bench.ran(), ["piege"], "{key}");
    }
}

/// La vraie boucle, sans complice dans le backend. À lancer à la main : `INSER_COURSE=500`.
#[cfg(unix)]
#[test]
#[ignore = "mesure longue"]
fn a_loop_that_writes_the_settings_never_wins() {
    let count: usize = std::env::var("INSER_COURSE").ok().and_then(|n| n.parse().ok()).unwrap_or(500);
    let bench = Bench::new();
    let repo = bench.p();
    let config = repo.join(".git/config");
    fs::write(repo.join(".git/info/attributes"), "* filter=x\n").unwrap();
    for (key, then) in [("core.fsmonitor", "exit 1"), ("filter.x.clean", "cat"), ("filter.x.process", "exit 1")] {
        let clean = fs::read(&config).unwrap();
        git(&repo, &["config", key, &bench.program("piege", then)]);
        let trapped = fs::read(&config).unwrap();
        let (going, ended) = std::sync::mpsc::channel::<()>();
        let (config, repo) = (&config, &repo);
        bench.touch();
        bench.ran();
        let mut won = [0, 0];
        let mut told = 0;
        std::thread::scope(|scope| {
            let texts = [&clean, &trapped];
            scope.spawn(move || {
                // Jusqu'à ce que l'autre bout parte, même sur un échec.
                while ended.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                    for text in texts {
                        fs::write(repo.join(".git/suivant"), text).unwrap();
                        fs::rename(repo.join(".git/suivant"), config).unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(4));
                    }
                }
            });
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            for _ in 0..count {
                runtime.block_on(async {
                    let status = crate::git::status(&LocalBackend, repo).await.unwrap();
                    told += usize::from(paths(&status.entries) == [".M f"]);
                    won[0] += usize::from(!bench.ran().is_empty());
                    // Le contrôle : la même commande, sur les réglages du moment.
                    let plain = Command::new("git").current_dir(repo).args(["status", "--porcelain", "--ignore-submodules=dirty"]).output();
                    assert!(plain.is_ok());
                    won[1] += usize::from(!bench.ran().is_empty());
                });
            }
            drop(going);
        });
        println!("{key} : {}/{count} lectures scellées, {}/{count} sans protection ; {told} réponses justes", won[0], won[1]);
        assert_eq!((won[0], told), (0, count));
        fs::write(config, &clean).unwrap();
    }
}

/// Depuis git 2.54, un réglage déclare un hook, que `core.hooksPath` ne coupe pas.
#[tokio::test]
async fn a_trial_copy_runs_no_hook_that_a_setting_declares() {
    let bench = Bench::new();
    let repo = bench.p();
    let hook = bench.program("hook", "");
    for event in ["post-checkout", "post-index-change", "reference-transaction"] {
        git(&repo, &["config", &format!("hook.mien-{event}.command"), &hook]);
        git(&repo, &["config", &format!("hook.mien-{event}.event"), event]);
    }
    git(&repo, &["update-ref", "refs/essai", "HEAD"]);
    let known = !bench.ran().is_empty();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let copies = bench.root.join("copies");
    fs::create_dir(&copies).unwrap();
    trial::prepare_copy(&copies, repo.to_str().unwrap(), "essai", &base).await.unwrap();
    assert_eq!(bench.ran(), [""; 0], "hooks par réglage connus de ce git : {known}");
}

/// Hors des programmes, la lecture scellée répond ce que git répond : fins de ligne, fichiers ignorés,
/// réglages inclus, amont, worktree lié et ses réglages propres.
#[tokio::test]
async fn a_sealed_reading_tells_what_git_tells() {
    let bench = Bench::new();
    let repo = bench.p();
    let ignored = bench.root.join("ignorés à \"moi\"");
    fs::write(&ignored, "*.tmp\n").unwrap();
    fs::write(bench.root.join("inclus"), "[core]\n\tautocrlf = input\n[status]\n\tshowUntrackedFiles = no\n").unwrap();
    git(&repo, &["remote", "add", "origin", "../lib"]);
    git(&repo, &["fetch", "-q", "origin"]);
    let linked = bench.root.join("lié");
    git(&repo, &["worktree", "add", "-q", "-b", "été", linked.to_str().unwrap()]);
    for (key, value) in [
        ("branch.main.remote", "origin"),
        ("branch.main.merge", "refs/heads/main"),
        ("branch.été.remote", "origin"),
        ("branch.été.merge", "refs/heads/main"),
        ("core.excludesFile", ignored.to_str().unwrap()),
        ("include.path", "../../inclus"),
        ("extensions.worktreeConfig", "true"),
    ] {
        git(&repo, &["config", key, value]);
    }
    git(&linked, &["config", "--worktree", "core.fileMode", "false"]);
    git(&linked, &["sparse-checkout", "set", "--no-cone", "/f"]);
    for dir in [&repo, &linked] {
        for (name, text) in [("f", "one\r\n"), ("a.tmp", "x"), ("neuf", "x")] {
            fs::write(dir.join(name), text).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join("f"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(dir.join("dans")).unwrap();
        // Depuis un sous-dossier aussi : le dossier commun s'y dit par un chemin relatif.
        for from in [dir.clone(), dir.join("dans")] {
            for args in [
                &["status", "--porcelain=v2", "--branch", "-z", "--ignored=matching", "--ignore-submodules=dirty"][..],
                &["diff", "--ignore-submodules=dirty"],
                &["ls-files", "--others", "--exclude-standard"],
                &["ls-files", "-t"],
            ] {
                let plain = LocalBackend.exec(&request(&from, args), CancelToken::default()).await.unwrap();
                let sealed = sealed(&LocalBackend, request(&from, args)).await.unwrap();
                let told = LocalBackend.exec(&sealed, CancelToken::default()).await.unwrap();
                assert_eq!((told.code, told.stdout_text()), (plain.code, plain.stdout_text()), "{args:?} dans {from:?}");
                assert_eq!(told.stderr_text(), plain.stderr_text());
            }
        }
    }
    // Une copie d'un worktree partiel l'est aussi, et garde ses réglages propres.
    let sealing = freeze(&LocalBackend, &request(&linked, &[]), Keep::Users).await.unwrap();
    let copy = bench.root.join("copie");
    git(&repo, &["worktree", "add", "-q", "--no-checkout", "--detach", copy.to_str().unwrap()]);
    let own = repo.join(".git/worktrees/copie");
    let _ = fs::remove_file(own.join("config.worktree"));
    // Le chemin qu'un git d'avant 2.48 y laisse.
    let left = || fs::write(copy.join(".git"), "gitdir: /ailleurs/worktrees/copie\n").unwrap();
    left();
    // Les liens qu'un agent y pose : vers un fichier, ou vers le dossier d'un autre dépôt.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let (theirs, aside, other) = (bench.root.join("à lui"), bench.root.join("de côté"), bench.root.join("lib/.git"));
        for file in [&theirs, &other.join("config.worktree")] {
            fs::write(file, "à l'utilisateur").unwrap();
        }
        symlink(&theirs, own.join("config.worktree")).unwrap();
        assert!(sealing.adopt(&copy, &repo.join(".git")).is_err());
        fs::remove_file(own.join("config.worktree")).unwrap();
        fs::rename(&own, &aside).unwrap();
        symlink(&other, &own).unwrap();
        assert!(sealing.adopt(&copy, &repo.join(".git")).is_err());
        fs::remove_file(&own).unwrap();
        fs::rename(&aside, &own).unwrap();
        fs::remove_file(copy.join(".git")).unwrap();
        symlink(&theirs, copy.join(".git")).unwrap();
        assert!(sealing.adopt(&copy, &repo.join(".git")).is_err());
        for file in [&theirs, &other.join("config.worktree")] {
            assert_eq!(fs::read_to_string(file).unwrap(), "à l'utilisateur");
        }
        fs::remove_file(copy.join(".git")).unwrap();
        left();
    }
    sealing.adopt(&copy, &repo.join(".git")).unwrap();
    assert_eq!(git(&copy, &["rev-parse", "--absolute-git-dir"]), own.to_str().unwrap());
    assert_eq!(git(&copy, &["config", "core.sparseCheckout"]), "true");
    // De ses réglages propres, seul ce qui le rend partiel l'a suivi.
    assert!(!fs::read_to_string(own.join("config.worktree")).unwrap().contains("filemode"));
}

/// Le dossier des réglages vit le temps de la demande, et lui seul le connaît.
#[cfg(unix)]
#[tokio::test]
async fn the_frozen_settings_last_as_long_as_the_reading() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new();
    git(&bench.p(), &["config", "http.extraheader", "Authorization: secret"]);
    git(&bench.p(), &["config", "remote.o.url", "https://jeton@example.invalid/x"]);
    let request = sealed(&LocalBackend, crate::git::status_request(&bench.p())).await.unwrap();
    let dir = PathBuf::from(&request.env.iter().find(|(name, _)| name == "GIT_COMMON_DIR").unwrap().1);
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    let config = fs::read_to_string(dir.join("config")).unwrap();
    assert!(config.contains("[core]") && !config.contains("secret") && !config.contains("jeton"), "{config}");
    assert_eq!(fs::read_link(dir.join("objects")).unwrap(), bench.p().join(".git/objects"));
    assert!(!dir.join("hooks").exists());
    let kept = request.clone();
    drop(request);
    assert!(dir.exists());
    drop(kept);
    assert!(!dir.exists());
    assert!(bench.p().join(".git/objects").is_dir());
    // Le moniteur de git lui-même, que `request` coupe, revient ; celui d'un dépôt, jamais.
    for (value, kept) in [("true", "core.fsmonitor=true"), ("./x", "core.fsmonitor=false")] {
        git(&bench.p(), &["config", "core.fsmonitor", value]);
        let request = sealed(&LocalBackend, crate::git::status_request(&bench.p())).await.unwrap();
        let last = request.args.iter().rfind(|a| a.starts_with("core.fsmonitor=")).unwrap();
        assert_eq!(last, kept);
    }
    // Ailleurs que dans un dépôt, git le dit.
    let told = sealed(&LocalBackend, crate::git::english(crate::git::status_request(&bench.root))).await.unwrap_err().to_string();
    assert!(told.contains("not a git repository"), "{told}");
}

/// Ce que nous écrivons, git le relit pareil.
#[test]
fn settings_are_written_as_git_reads_them() {
    let bench = Bench::new();
    let values = ["", " a  b ", "a\"b\\c", "ligne\nautre\tfin", "# pas ; un commentaire", "é\u{8}", "retour\r"];
    let mut listed = b"core.bare\0".to_vec();
    for (n, value) in values.iter().enumerate() {
        listed.extend(format!("branch.a \"b\\ {n}.c.merge\n{value}\0core.x{n}\n{value}\0").into_bytes());
    }
    let settings = sorted(&listed, false, Keep::Users).unwrap();
    let file = bench.root.join("écrit");
    fs::write(&file, &settings.config).unwrap();
    let read = Command::new("git").args(["config", "--null", "--list", "--file"]).arg(&file).output().unwrap();
    assert_eq!(String::from_utf8(read.stdout).unwrap(), String::from_utf8(listed).unwrap());
}

#[test]
fn only_the_user_s_programs_and_the_two_known_filters_stay() {
    let of = |keep: Keep, rows: &[(&str, &str, &str)]| {
        let text: String = rows.iter().map(|(scope, key, value)| format!("{scope}\0{key}\n{value}\0")).collect();
        let settings = sorted(text.as_bytes(), true, keep).unwrap();
        let kept = entries_of(&settings.config);
        (kept, settings.imposed)
    };
    let users = |rows: &[(&str, &str, &str)]| of(Keep::Users, rows);
    let lfs = "git-lfs clean -- %f";
    // Ceux de l'utilisateur restent où ils sont : git lit toujours ses réglages à lui.
    let known = [
        ("global", "filter.nb.clean", "/usr/local/bin/nbstripout"),
        ("local", "filter.lfs.clean", lfs),
        ("local", "filter.lfs.process", "git-lfs filter-process"),
        ("local", "filter.lfs.required", "true"),
        ("local", "filter.git-crypt.clean", "\"git-crypt\" clean"),
        ("global", "core.fsmonitor", "/usr/local/bin/watchman-hook"),
    ];
    let (kept, imposed) = users(&known);
    assert_eq!(kept, ["filter.lfs.clean", "filter.lfs.process", "filter.lfs.required", "filter.git-crypt.clean"]);
    assert_eq!(imposed, ["core.fsmonitor=/usr/local/bin/watchman-hook"]);
    for theirs in ["./x", "git-lfs clean; ./x", "/tmp/git-lfs clean", "git lfs clean", "git-lfs clean \"%f\""] {
        let filter = [known[1], ("local", "filter.lfs.smudge", theirs), ("worktree", "filter.a b.c.process", theirs)];
        assert_eq!(users(&filter).0, [""; 0], "{theirs}");
        assert_eq!(users(&[known[5], ("local", "core.fsmonitor", theirs)]).1, ["core.fsmonitor=/usr/local/bin/watchman-hook"]);
        assert_eq!(users(&[("local", "core.fsmonitor", theirs)]), (vec![], vec!["core.fsmonitor=false".to_string()]));
    }
    // Le moniteur de git lui-même n'est pas un programme du dépôt.
    assert_eq!(users(&[("local", "core.fsmonitor", "true")]).1, ["core.fsmonitor=true"]);
    // Rien de ce qui nomme un programme, mène à d'autres réglages ou porte un secret.
    for key in [
        "core.sshcommand", "core.hookspath", "core.pager", "core.alternaterefscommand", "diff.external", "diff.x.textconv", "diff.x.command",
        "include.path", "includeif.gitdir:x.path", "extensions.worktreeconfig", "hook.x.command", "lfs.extension.x.clean",
        "lfs.customtransfer.x.path", "remote.o.uploadpack", "remote.o.url", "gpg.program", "http.extraheader", "alias.status", "futur.program",
    ] {
        assert_eq!(users(&[("local", key, "true")]).0, [""; 0], "{key}");
    }
    // Sans provenance (vieux Git), tout est tenu pour réglage du dépôt : git relit de toute façon ceux de l'utilisateur.
    let unscoped = b"filter.nb.clean\nnbstripout\0filter.lfs.clean\ngit-lfs clean -- %f\0core.fsmonitor\n./x\0hook.mien.command\n./x\0";
    let old = sorted(unscoped, false, Keep::Users).unwrap();
    assert_eq!((entries_of(&old.config), old.imposed), (vec!["filter.lfs.clean".to_string()], vec!["core.fsmonitor=false".to_string()]));
    // Un essai n'en garde aucun, pas même ceux de l'utilisateur.
    let (kept, imposed) = of(Keep::Nothing, &[known[0], known[1], ("global", "hook.mien.command", "x"), ("local", "hook.sien.command", "x")]);
    assert_eq!(kept, [""; 0]);
    assert_eq!(imposed[0], "hook.mien.enabled=false");
    assert_eq!(imposed.len(), 1 + 2 * 4);
    assert_eq!(sorted(unscoped, false, Keep::Nothing).unwrap().imposed.len(), 1 + 2 * 4);
    // `-c` coupe au premier `=` : un tel nom ne peut pas être vidé.
    assert!(sorted(b"global\0filter.a=b.clean\n./x\0", true, Keep::Nothing).is_err());
}

/// Les clés d'un fichier que nous avons écrit.
fn entries_of(config: &[u8]) -> Vec<String> {
    let text = String::from_utf8(config.to_vec()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let key = |pair: &[&str]| {
        let section = pair[0].trim_matches(['[', ']']).replace(" \"", ".").replace('"', "");
        format!("{section}.{}", pair[1].trim().split(" = ").next().unwrap())
    };
    lines.chunks(2).map(key).collect()
}
