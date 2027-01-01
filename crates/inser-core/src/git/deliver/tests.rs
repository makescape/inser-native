//! Le vrai `git`, un projet jetable et un dépôt distant local (`git init --bare`). La
//! configuration Git de l'utilisateur n'est jamais lue.

use super::*;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::backend::local::LocalBackend;
use crate::backend::*;

const ISOLATED: [(&str, &str); 4] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_CEILING_DIRECTORIES", "/"),
];

type Meddle = Box<dyn Fn(&ExecRequest) -> Option<Loss> + Send + Sync>;

/// Ce qu'un essai fait d'une commande.
#[derive(Clone, Copy, PartialEq)]
enum Loss {
    /// Exécutée, réponse perdue.
    Answer,
    /// Jamais exécutée, délai dépassé.
    Command,
}

/// `git` de cette machine, sans la configuration de l'utilisateur.
#[derive(Default)]
struct Isolated {
    calls: Mutex<Vec<Vec<String>>>,
    meddle: Option<Meddle>,
}

impl Isolated {
    fn meddling(meddle: impl Fn(&ExecRequest) -> Option<Loss> + Send + Sync + 'static) -> Self {
        Self { calls: Mutex::default(), meddle: Some(Box::new(meddle)) }
    }

    fn count(&self, command: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.iter().any(|a| a == command)).count()
    }
}

/// Pour les essais de la PR, qui suivent un push.
pub(crate) fn isolated() -> impl Backend {
    Isolated::default()
}

fn lost() -> ExecOutput {
    ExecOutput { timed_out: true, ..Default::default() }
}

#[async_trait]
impl Backend for Isolated {
    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        self.calls.lock().unwrap().push(request.args.clone());
        let mut request = request.clone();
        request.env.extend(ISOLATED.map(|(k, v)| (k.into(), v.into())));
        match self.meddle.as_ref().and_then(|m| m(&request)) {
            Some(Loss::Command) => Ok(lost()),
            Some(Loss::Answer) => LocalBackend.exec(&request, cancel).await.map(|_| lost()),
            None => LocalBackend.exec(&request, cancel).await,
        }
    }
    async fn read_dir(&self, _: &Path) -> Result<Vec<DirEntry>> {
        unimplemented!()
    }
    async fn read_file(&self, _: &Path) -> Result<String> {
        unimplemented!()
    }
    async fn write_file(&self, _: &Path, _: &str) -> Result<()> {
        unimplemented!()
    }
    async fn list_files(&self, _: &Path, _: usize) -> Result<FileList> {
        unimplemented!()
    }
    async fn search(&self, _: &Path, _: &SearchQuery, _: Arc<dyn SearchSink>, _: CancelToken) -> Result<SearchSummary> {
        unimplemented!()
    }
    async fn spawn_pty(&self, _: &PtyOptions, _: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
        unimplemented!()
    }
    async fn spawn_process(&self, _: &ProcessRequest, _: Arc<dyn ProcessSink>) -> Result<Box<dyn Process>> {
        unimplemented!()
    }
    async fn which(&self, _: &str) -> Result<Option<String>> {
        unimplemented!()
    }
    async fn watch(&self, _: &Path, _: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
        unimplemented!()
    }
}

fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git").current_dir(dir).envs(ISOLATED).args(args).output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = try_git(dir, args);
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// Un projet cloné, un commit sur `main`, et son dépôt distant.
struct Lab {
    dir: tempfile::TempDir,
    app: PathBuf,
    remote: PathBuf,
}

fn identify(repo: &Path) {
    for (key, value) in [("user.name", "Essai"), ("user.email", "essai@example.invalid"), ("commit.gpgSign", "false")] {
        git(repo, &["config", key, value]);
    }
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (app, remote) = (base.join("app"), base.join("remote.git"));
        git(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        git(&base, &["init", "-q", "-b", "main", "app"]);
        identify(&app);
        fs::write(app.join("README.md"), "un\n").unwrap();
        fs::write(app.join("vieux.txt"), "à supprimer\n").unwrap();
        git(&app, &["add", "."]);
        git(&app, &["commit", "-qm", "Départ"]);
        git(&app, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&app, &["push", "-q", "-u", "origin", "main"]);
        git(&app, &["remote", "set-head", "origin", "main"]);
        Self { dir, app, remote }
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.app.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn hook(&self, name: &str, script: &str) {
        let file = self.app.join(".git/hooks").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn remote_tip(&self, branch: &str) -> Option<String> {
        let out = try_git(&self.remote, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")]);
        out.status.success().then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    }

    fn status(&self) -> String {
        git(&self.app, &["status", "--porcelain"])
    }

    async fn outline(&self) -> Outline {
        outline(&Isolated::default(), &self.app).await.unwrap()
    }
}

/// L'accord sur `paths`, tel que l'écran le compose.
fn order(folder: &Path, o: &Outline, paths: &[&str], new_branch: Option<&str>) -> Order {
    let changes: Vec<Change> = o.changes.iter().filter(|c| paths.contains(&c.path.as_str())).cloned().collect();
    assert_eq!(changes.len(), paths.len(), "{:?}", o.changes);
    Order {
        folder: folder.into(),
        branch: o.branch.clone(),
        head: o.head.clone(),
        new_branch: new_branch.map(String::from),
        changes,
        message: "Ajoute une ligne\n\n# détail gardé".into(),
        remote: o.remote.clone(),
        seen: o.seen.clone(),
    }
}

async fn go(backend: &Isolated, order: &Order) -> std::result::Result<Delivered, Stopped> {
    deliver(backend, order, &|_| {}).await
}

#[tokio::test]
async fn la_lecture_ne_coche_ni_n_ecrit_rien_et_signale_les_secrets() {
    let lab = Lab::new();
    lab.write("README.md", "un\ndeux\n");
    fs::remove_file(lab.app.join("vieux.txt")).unwrap();
    lab.write("web/é nouveau.txt", "n\n");
    lab.write(".env", "A=1\n");
    lab.write(".env.example", "A=\n");
    lab.write("notes.txt", &format!("jeton ghp_{}\n", "a".repeat(36)));
    let before = lab.status();
    let o = lab.outline().await;
    assert_eq!(lab.status(), before);
    let seen: Vec<_> = o.changes.iter().map(|c| (c.path.as_str(), c.kind, c.private)).collect();
    use ChangeKind::*;
    assert_eq!(
        seen,
        [
            (".env", Added, Some(Private::Name)),
            (".env.example", Added, None),
            ("README.md", Modified, None),
            ("notes.txt", Added, Some(Private::Content)),
            ("vieux.txt", Deleted, None),
            ("web/é nouveau.txt", Added, None),
        ]
    );
    assert_eq!((o.branch.as_deref(), o.default.as_deref(), o.remote.as_deref()), (Some("main"), Some("main"), Some("origin")));
    assert!(o.needs_branch() && o.ahead == 0 && o.published);
    // Une session ouverte sur un sous-dossier : le reste du dépôt est signalé hors d'elle.
    let web = outline(&Isolated::default(), &lab.app.join("web")).await.unwrap();
    assert_eq!(web.changes.iter().filter(|c| c.inside).map(|c| c.path.as_str()).collect::<Vec<_>>(), ["web/é nouveau.txt"]);
}

#[tokio::test]
async fn commit_et_push_des_seuls_fichiers_choisis_sur_une_nouvelle_branche() {
    let lab = Lab::new();
    lab.write("README.md", "un\ndeux\n");
    lab.write("neuf.txt", "neuf\n");
    lab.write("autre.txt", "autre\n");
    fs::remove_file(lab.app.join("vieux.txt")).unwrap();
    lab.write("indexe.txt", "indexé par l'utilisateur\n");
    git(&lab.app, &["add", "indexe.txt"]);
    let o = lab.outline().await;
    let backend = Isolated::default();
    let steps = Mutex::new(Vec::new());
    let accord = order(&lab.app, &o, &["README.md", "neuf.txt", "vieux.txt"], Some("inser/essai"));
    let done = deliver(&backend, &accord, &|s| steps.lock().unwrap().push(s)).await.unwrap();
    assert_eq!(*steps.lock().unwrap(), [Step::Checking, Step::Branch, Step::Commit, Step::Push]);
    assert!(done.committed);
    assert_eq!(done.pushed, Some(Pushed { remote: "origin".into(), default: Some("main".into()), already: false }));
    assert_eq!(lab.remote_tip("inser/essai").as_deref(), Some(done.commit.as_str()));
    // Un seul commit, les seuls fichiers choisis, le message entier.
    assert_eq!(git(&lab.app, &["log", "--format=%s", "origin/main..HEAD"]), "Ajoute une ligne");
    assert_eq!(git(&lab.app, &["log", "-1", "--format=%B"]).trim(), "Ajoute une ligne\n\n# détail gardé");
    assert_eq!(git(&lab.app, &["show", "--name-status", "--format=", "HEAD"]), "M\tREADME.md\nA\tneuf.txt\nD\tvieux.txt");
    // Le reste n'a pas bougé : l'index de l'utilisateur non plus.
    assert_eq!(lab.status(), "A  indexe.txt\n?? autre.txt");
    assert_eq!(git(&lab.app, &["rev-parse", "--abbrev-ref", "inser/essai@{upstream}"]), "origin/inser/essai");
    assert_eq!(lab.remote_tip("main"), Some(git(&lab.app, &["rev-parse", "main"])), "main n'a pas bougé");
    // Aucun push forcé.
    assert!(!backend.calls.lock().unwrap().iter().flatten().any(|a| a.contains("force") || a.starts_with('+')));
    // Le même accord ne refait rien.
    let again = go(&backend, &accord).await.unwrap_err();
    assert_eq!(again.refusal.cause, Cause::Changed);
    assert_eq!(git(&lab.app, &["rev-list", "--count", "origin/main..HEAD"]), "1");
    let glance = glance(&backend, &lab.app).await.unwrap().unwrap();
    assert!(!glance.pushable() && !glance.on_default && glance.published && glance.changed == 2, "{glance:?}");
}

/// Après une correction de CI : l'agent a commité, l'app pousse sans nouveau commit.
#[tokio::test]
async fn un_push_seul_envoie_les_commits_de_l_agent() {
    let lab = Lab::new();
    git(&lab.app, &["checkout", "-q", "-b", "correctif"]);
    lab.write("a.txt", "a\n");
    let o = lab.outline().await;
    go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], None)).await.unwrap();
    lab.write("a.txt", "corrigé\n");
    git(&lab.app, &["commit", "-qam", "Corrige la CI"]);
    let glance = glance(&Isolated::default(), &lab.app).await.unwrap().unwrap();
    assert!(glance.pushable() && glance.ahead == 1 && glance.changed == 0, "{glance:?}");
    let o = lab.outline().await;
    assert_eq!(o.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["Corrige la CI"]);
    let accord = Order { message: String::new(), ..order(&lab.app, &o, &[], None) };
    let done = go(&Isolated::default(), &accord).await.unwrap();
    assert!(!done.committed);
    assert_eq!(lab.remote_tip("correctif"), Some(done.commit));
    // Rejoué : la branche distante est déjà là, rien ne part.
    let backend = Isolated::default();
    assert!(go(&backend, &accord).await.unwrap().pushed.unwrap().already);
    assert_eq!(backend.count("push"), 0);
}

#[tokio::test]
async fn la_branche_par_defaut_ne_part_jamais() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], None)).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::DefaultBranch);
    // Une branche par défaut au nom inhabituel, que la copie locale ne connaît pas.
    git(&lab.app, &["push", "-q", "origin", "main:develop"]);
    git(&lab.remote, &["symbolic-ref", "HEAD", "refs/heads/develop"]);
    git(&lab.app, &["remote", "set-head", "origin", "-d"]);
    git(&lab.app, &["checkout", "-q", "-b", "develop"]);
    let o = lab.outline().await;
    assert!(!o.needs_branch(), "rien ne le dit ici");
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], None)).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.commit), (Cause::DefaultBranch, None));
    assert_eq!(git(&lab.app, &["rev-list", "--count", "HEAD"]), "1", "rien n'est commité");
    // Un dépôt distant vide : le premier push ferait la branche par défaut.
    git(lab.dir.path(), &["init", "-q", "--bare", "vide.git"]);
    git(&lab.app, &["remote", "set-url", "origin", lab.dir.path().join("vide.git").to_str().unwrap()]);
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], Some("essai"))).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::DefaultBranch);
    assert_eq!(git(&lab.app, &["branch", "--list", "essai"]), "", "aucune branche créée");
}

#[tokio::test]
async fn un_push_dont_la_reponse_se_perd_se_relit() {
    let lab = Lab::new();
    lab.write("a.txt", "a\n");
    let o = lab.outline().await;
    let accord = order(&lab.app, &o, &["a.txt"], Some("essai"));
    // Arrivé, réponse perdue : la branche distante le prouve.
    let backend = Isolated::meddling(|r| r.args.iter().any(|a| a == "push").then_some(Loss::Answer));
    let done = go(&backend, &accord).await.unwrap();
    assert_eq!(lab.remote_tip("essai"), Some(done.commit));

    // Coupure complète pendant le push : incertain, le commit est gardé.
    lab.write("a.txt", "b\n");
    let o = lab.outline().await;
    let accord = order(&lab.app, &o, &["a.txt"], None);
    let reads = AtomicUsize::new(0);
    let backend = Isolated::meddling(move |r| {
        let read = r.args.iter().any(|a| a == "ls-remote") && reads.fetch_add(1, Ordering::SeqCst) >= 2;
        (read || r.args.iter().any(|a| a == "push")).then_some(Loss::Command)
    });
    let stopped = go(&backend, &accord).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Uncertain);
    let commit = stopped.commit.unwrap();
    assert_ne!(lab.remote_tip("essai").as_ref(), Some(&commit));
    // Réessai : un seul commit, un push.
    let o = lab.outline().await;
    assert!(o.changes.is_empty() && o.ahead == 1);
    let done = go(&Isolated::default(), &order(&lab.app, &o, &[], None)).await.unwrap();
    assert_eq!((done.commit.as_str(), done.committed), (commit.as_str(), false));
    assert_eq!(lab.remote_tip("essai"), Some(commit));
    assert_eq!(git(&lab.app, &["rev-list", "--count", "origin/main..HEAD"]), "2");
}

#[cfg(unix)]
#[tokio::test]
async fn un_hook_en_echec_garde_le_travail_et_se_reessaie() {
    let lab = Lab::new();
    lab.hook("pre-commit", "echo '\u{1b}[31mlint : ligne trop longue\u{1b}[0m' >&2; exit 1");
    lab.write("neuf.txt", "neuf\n");
    lab.write("README.md", "indexé\n");
    git(&lab.app, &["add", "README.md"]);
    lab.write("README.md", "indexé puis modifié\n");
    let before = lab.status();
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md", "neuf.txt"], Some("essai"))).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Hook);
    assert_eq!(stopped.refusal.detail.as_deref(), Some("lint : ligne trop longue"));
    assert_eq!((stopped.branch.as_deref(), stopped.commit), (Some("essai"), None));
    assert_eq!(lab.status(), before, "index et fichiers intacts");
    assert_eq!(lab.remote_tip("essai"), None);
    fs::remove_file(lab.app.join(".git/hooks/pre-commit")).unwrap();
    // Un hook de push refuse à son tour : le commit reste, le réessai ne le refait pas.
    lab.hook("pre-push", "echo 'tests en échec' >&2; exit 1");
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md", "neuf.txt"], None)).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Hook);
    assert!(stopped.refusal.detail.unwrap().contains("tests en échec"));
    let commit = stopped.commit.unwrap();
    fs::remove_file(lab.app.join(".git/hooks/pre-push")).unwrap();
    let o = lab.outline().await;
    let done = go(&Isolated::default(), &order(&lab.app, &o, &[], None)).await.unwrap();
    assert_eq!(done.commit, commit);
    assert_eq!(lab.remote_tip("essai"), Some(commit));
}

/// Une clé protégée, sans agent : l'échec est immédiat, même lancé depuis un terminal.
#[cfg(unix)]
#[tokio::test]
async fn une_signature_a_phrase_secrete_echoue_sans_attendre() {
    let lab = Lab::new();
    let key = lab.dir.path().join("cle");
    let made = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "phrase", "-f"]).arg(&key).output();
    if !made.is_ok_and(|o| o.status.success()) {
        return;
    }
    for (k, v) in [("gpg.format", "ssh"), ("user.signingKey", key.to_str().unwrap()), ("commit.gpgSign", "true")] {
        git(&lab.app, &["config", k, v]);
    }
    lab.write("a.txt", "a\n");
    let o = lab.outline().await;
    let start = std::time::Instant::now();
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], Some("essai"))).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Signature, "{stopped:?}");
    assert!(start.elapsed() < Duration::from_secs(30));
    assert_eq!(lab.status(), "?? a.txt");
}

#[tokio::test]
async fn une_branche_distante_en_avance_n_est_ni_ecrasee_ni_poussee() {
    let lab = Lab::new();
    lab.write("a.txt", "a\n");
    let o = lab.outline().await;
    go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], Some("essai"))).await.unwrap();
    // Un autre clone pousse sur la même branche.
    git(lab.dir.path(), &["clone", "-q", "-b", "essai", lab.remote.to_str().unwrap(), "autre"]);
    let other = lab.dir.path().join("autre");
    identify(&other);
    fs::write(other.join("b.txt"), "b\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "Ailleurs"]);
    git(&other, &["push", "-q", "origin", "essai"]);
    let theirs = lab.remote_tip("essai");
    lab.write("a.txt", "encore\n");
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], None)).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.commit), (Cause::Diverged, None));
    assert_eq!(lab.remote_tip("essai"), theirs);
    assert_eq!(lab.status(), " M a.txt");
    // Un nom déjà pris sur le distant n'est pas réutilisé.
    git(&lab.app, &["checkout", "-q", "-f", "main"]);
    git(&lab.app, &["branch", "-qD", "essai"]);
    lab.write("a.txt", "a\n");
    assert_eq!(free_branch(&Isolated::default(), &lab.app, "essai").await.unwrap(), "essai-2");
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], Some("essai"))).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::BranchTaken);
}

#[tokio::test]
async fn sans_distant_le_commit_reste_local_et_un_distant_absent_se_dit() {
    let lab = Lab::new();
    lab.write("a.txt", "a\n");
    git(&lab.app, &["remote", "set-url", "origin", lab.dir.path().join("parti.git").to_str().unwrap()]);
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], Some("essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::NotFound, None, None));
    git(&lab.app, &["remote", "remove", "origin"]);
    let o = lab.outline().await;
    assert_eq!((o.remote.as_deref(), o.ahead), (None, 0));
    let done = go(&Isolated::default(), &order(&lab.app, &o, &["a.txt"], None)).await.unwrap();
    assert!(done.committed && done.pushed.is_none() && done.branch == "main");
}

#[tokio::test]
async fn conflit_fusion_fork_et_absence_de_depot_se_disent_avant_tout() {
    let lab = Lab::new();
    git(&lab.app, &["checkout", "-q", "-b", "autre"]);
    lab.write("README.md", "autre\n");
    git(&lab.app, &["commit", "-qam", "Autre"]);
    git(&lab.app, &["checkout", "-q", "main"]);
    lab.write("README.md", "ici\n");
    git(&lab.app, &["commit", "-qam", "Ici"]);
    assert!(!try_git(&lab.app, &["merge", "autre"]).status.success());
    let refusal = outline(&Isolated::default(), &lab.app).await.unwrap_err();
    assert_eq!(refusal.cause, Cause::Conflict);
    assert!(refusal.text.contains("README.md"));
    git(&lab.app, &["add", "README.md"]);
    assert_eq!(outline(&Isolated::default(), &lab.app).await.unwrap_err().cause, Cause::InProgress);
    git(&lab.app, &["merge", "--abort"]);
    // La PR d'un fork, telle que `gh pr checkout` la suit.
    git(&lab.app, &["config", "branch.autre.remote", "https://github.com/ami/app.git"]);
    git(&lab.app, &["checkout", "-q", "autre"]);
    assert_eq!(outline(&Isolated::default(), &lab.app).await.unwrap_err().cause, Cause::Destination);
    let bare = lab.dir.path().join("rien");
    fs::create_dir(&bare).unwrap();
    assert_eq!(outline(&Isolated::default(), &bare).await.unwrap_err().cause, Cause::NoRepository);
    assert_eq!(glance(&Isolated::default(), &bare).await.unwrap(), None);
    git(&bare, &["init", "-q"]);
    assert_eq!(outline(&Isolated::default(), &bare).await.unwrap_err().cause, Cause::NoCommit);
}

/// `/wt` (branche `wt/…`) et une copie de Bash (détachée) partent comme le dossier du projet.
#[tokio::test]
async fn les_copies_de_travail_partent_sans_toucher_au_projet() {
    let lab = Lab::new();
    let wt = lab.dir.path().canonicalize().unwrap().join("app.worktrees");
    git(&lab.app, &["worktree", "add", "-q", "-b", "wt/essai", wt.join("essai").to_str().unwrap()]);
    git(&lab.app, &["worktree", "add", "-q", "--detach", wt.join("bash-1").to_str().unwrap()]);
    for (copy, new) in [("essai", None), ("bash-1", Some("inser/detachee"))] {
        let folder = wt.join(copy);
        fs::write(folder.join("a.txt"), copy).unwrap();
        let o = outline(&Isolated::default(), &folder).await.unwrap();
        assert_eq!(o.needs_branch(), new.is_some());
        let done = go(&Isolated::default(), &order(&folder, &o, &["a.txt"], new)).await.unwrap();
        assert_eq!(lab.remote_tip(&done.branch), Some(done.commit));
    }
    assert_eq!((lab.status().as_str(), git(&lab.app, &["branch", "--show-current"]).as_str()), ("", "main"));
}

#[tokio::test]
async fn un_fichier_modifie_depuis_la_relecture_arrete_tout() {
    let lab = Lab::new();
    lab.write("a.txt", "relu\n");
    let o = lab.outline().await;
    lab.write("a.txt", "relu, puis modifié\n");
    let accord = order(&lab.app, &o, &["a.txt"], Some("essai"));
    let stopped = go(&Isolated::default(), &accord).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Changed);
    assert!(stopped.refusal.text.contains("a.txt"));
    assert_eq!(git(&lab.app, &["branch", "--show-current"]), "main");
}

#[tokio::test]
async fn un_renommage_indexe_part_entier() {
    let lab = Lab::new();
    git(&lab.app, &["mv", "vieux.txt", "jeune.txt"]);
    let o = lab.outline().await;
    assert_eq!((o.changes[0].kind, o.changes[0].from.as_deref()), (ChangeKind::Renamed, Some("vieux.txt")));
    go(&Isolated::default(), &order(&lab.app, &o, &["jeune.txt"], Some("essai"))).await.unwrap();
    assert_eq!(git(&lab.app, &["show", "--name-status", "--format=", "HEAD"]), "R100\tvieux.txt\tjeune.txt");
    assert_eq!(lab.status(), "");
}

fn said(stderr: &str) -> ExecOutput {
    ExecOutput { stderr: stderr.into(), code: Some(128), ..Default::default() }
}

#[test]
fn les_refus_du_distant_disent_quoi_faire_sans_montrer_de_jeton() {
    for (text, cause) in [
        ("fatal: could not read Username for 'https://github.com': terminal prompts disabled", Cause::SignedOut),
        ("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.", Cause::SignedOut),
        ("Host key verification failed.\nfatal: Could not read from remote repository.", Cause::SignedOut),
        ("fatal: unable to access 'https://github.com/a/b.git/': Could not resolve host: github.com", Cause::Offline),
        ("ERROR: Repository not found.\nfatal: Could not read from remote repository.", Cause::NotFound),
        ("remote: Repository not found.\nfatal: repository 'https://github.com/a/b.git/' not found", Cause::NotFound),
        ("fatal: autre chose", Cause::Other),
    ] {
        assert_eq!(remote_refusal(&said(text)).cause, cause, "{text}");
    }
    let refused = push_refusal("essai", &said("! [remote rejected] x -> essai (protected branch hook declined)\nremote: error: GH006"));
    assert_eq!(refused.cause, Cause::Rejected);
    assert!(refused.detail.unwrap().contains("GH006"));
    assert_eq!(push_refusal("essai", &said("! [rejected] x -> essai (fetch first)")).cause, Cause::Diverged);
    let detail = remote_refusal(&said("fatal: unable to access 'https://kev:ghp_secret@github.com/a/b.git/': The requested URL returned error: 403"));
    assert_eq!(detail.cause, Cause::SignedOut);
    assert_eq!(detail.detail.unwrap(), "fatal: unable to access 'https://github.com/a/b.git/': The requested URL returned error: 403");
    assert_eq!(redact("https://a@b/c et ssh://u:p@h, ici://x"), "https://b/c et ssh://h, ici://x");
}

#[test]
fn noms_prives_et_noms_de_branche() {
    for name in [".env", "web/.env.local", "prod.env", ".envrc", "certs/serveur.PEM", "id_ed25519", ".ssh/config", "infra/x.tfvars", "service-account-1.json"] {
        assert!(private_name(name), "{name}");
    }
    for name in [".env.example", "src/environment.rs", "id_ed25519.pub", "clé.txt", "keys.rs", "README.md"] {
        assert!(!private_name(name), "{name}");
    }
    for name in ["inser/essai", "fix-1", "a.b_c"] {
        assert!(valid_branch_name(name), "{name}");
    }
    for name in ["", "-x", "a..b", "a b", "é", "x.lock", "a/.b", "a//b", "HEAD", "x/", "refs@{1}", "a.lock/b"] {
        assert!(!valid_branch_name(name), "{name}");
    }
}

/// DEV-INS-96 : le dossier laisse sa place à sa copie fidèle. Rend l'original.
#[cfg(unix)]
fn replace_by_a_copy(app: &Path) -> PathBuf {
    let original = app.with_file_name("original");
    move_and_copy(app, &original);
    original
}

#[cfg(unix)]
fn move_and_copy(folder: &Path, original: &Path) {
    fs::rename(folder, original).unwrap();
    assert!(std::process::Command::new("cp").arg("-Rp").args([original, folder]).status().unwrap().success());
}

/// Même commit, mêmes fichiers, mêmes dates : ni Git ni les dates ne voient la différence.
#[cfg(unix)]
#[tokio::test]
async fn dev_ins_96_une_copie_fidele_du_dossier_ne_part_pas() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let accord = order(&lab.app, &o, &["README.md"], Some("inser/essai"));
    let original = replace_by_a_copy(&lab.app);
    let copy = lab.outline().await;
    assert_eq!((&copy.head, &copy.branch, &copy.changes), (&o.head, &o.branch, &o.changes), "la copie se lit comme l'original");
    let stopped = go(&Isolated::default(), &accord).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::Changed, None, None));
    for folder in [&original, &lab.app] {
        assert_eq!(git(folder, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]), "main");
        assert_eq!(git(folder, &["rev-list", "--count", "HEAD"]), "1");
        assert_eq!(git(folder, &["status", "--porcelain"]), " M README.md");
    }
    assert_eq!(lab.remote_tip("inser/essai"), None);
    // Relue, la copie est un dossier comme un autre.
    go(&Isolated::default(), &order(&lab.app, &copy, &["README.md"], Some("inser/essai"))).await.unwrap();
}

/// La lecture du distant peut durer 45 s : le dossier se vérifie encore juste avant d'écrire.
#[cfg(unix)]
#[tokio::test]
async fn dev_ins_96_un_dossier_remplace_pendant_la_lecture_du_distant_ne_part_pas() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let app = lab.app.clone();
    let once = AtomicUsize::new(0);
    let backend = Isolated::meddling(move |r| {
        if r.args.iter().any(|a| a == "ls-remote") && once.fetch_add(1, Ordering::SeqCst) == 0 {
            replace_by_a_copy(&app);
        }
        None
    });
    let stopped = go(&backend, &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::Changed, None, None));
    assert_eq!((backend.count("commit"), backend.count("push"), lab.remote_tip("inser/essai")), (0, 0, None));
}

/// Le nom du distant reste, son adresse change : rien ne part, et l'adresse, qui peut porter un
/// jeton, ne se lit nulle part.
#[tokio::test]
async fn dev_ins_96_une_adresse_de_push_changee_arrete_tout_sans_se_montrer() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let elsewhere = elsewhere(&lab);
    git(&lab.app, &["remote", "set-url", "--push", "origin", elsewhere.to_str().unwrap()]);
    let accord = order(&lab.app, &o, &["README.md"], Some("inser/essai"));
    let stopped = go(&Isolated::default(), &accord).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, &stopped.branch, &stopped.commit), (Cause::Changed, &None, &None));
    assert_eq!(git(&elsewhere, &["for-each-ref"]), "");
    assert_eq!((lab.remote_tip("inser/essai"), git(&lab.app, &["rev-list", "--count", "HEAD"])), (None, "1".into()));
    let shown = format!("{o:?}{accord:?}{stopped:?}");
    assert!(shown.contains("Address") && !shown.contains("remote.git") && !shown.contains("ailleurs.git"), "{shown}");
}

/// La session travaille dans un sous-dossier : c'est lui qui est remplacé, le dépôt reste le même.
#[cfg(unix)]
#[tokio::test]
async fn dev_ins_96_un_sous_dossier_remplace_par_sa_copie_ne_part_pas() {
    let lab = Lab::new();
    lab.write("web/page.txt", "page\n");
    let web = lab.app.join("web");
    let o = outline(&Isolated::default(), &web).await.unwrap();
    move_and_copy(&web, &lab.dir.path().join("web d'avant"));
    let accord = order(&web, &o, &["web/page.txt"], Some("inser/essai"));
    let stopped = go(&Isolated::default(), &accord).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::Changed, None, None));
    assert_eq!((lab.remote_tip("inser/essai"), git(&lab.app, &["rev-list", "--all", "--count"])), (None, "1".into()));
    // Le même sous-dossier, ouvert par un lien : le dossier derrière lui compte, pas le lien.
    let link = lab.dir.path().join("lien");
    std::os::unix::fs::symlink(&web, &link).unwrap();
    let o = outline(&Isolated::default(), &link).await.unwrap();
    move_and_copy(&web, &lab.dir.path().join("web d'avant, encore"));
    let stopped = go(&Isolated::default(), &order(&link, &o, &["web/page.txt"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.commit), (Cause::Changed, None));
}

/// La copie prend la place pendant la lecture : ses fichiers viendraient de l'un, son identité de l'autre.
#[cfg(unix)]
#[tokio::test]
async fn dev_ins_96_une_lecture_a_cheval_sur_deux_dossiers_est_refusee() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let app = lab.app.clone();
    let once = AtomicUsize::new(0);
    let backend = Isolated::meddling(move |r| {
        // Les fichiers sont déjà lus ; la suite de la lecture commence.
        if r.args.iter().any(|a| a == "rev-list") && once.fetch_add(1, Ordering::SeqCst) == 0 {
            replace_by_a_copy(&app);
        }
        None
    });
    assert_eq!(outline(&backend, &lab.app).await.unwrap_err().cause, Cause::Changed);
    assert!(outline(&backend, &lab.app).await.is_ok(), "relue d'un bloc, elle se publie");
}

/// Un éditeur enregistre un fichier choisi pendant la lecture du distant : son nouveau contenu n'a pas
/// été relu, il ne part pas.
#[tokio::test]
async fn dev_ins_96_un_fichier_modifie_pendant_la_lecture_du_distant_ne_part_pas() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let file = lab.app.join("README.md");
    let backend = Isolated::meddling(move |r| {
        if r.args.iter().any(|a| a == "ls-remote") {
            fs::write(&file, "jamais relu\n").unwrap();
        }
        None
    });
    let stopped = go(&backend, &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::Changed, None, None));
    assert!(stopped.refusal.text.starts_with("README.md changed"), "{}", stopped.refusal.text);
    assert_eq!((backend.count("commit"), backend.count("push"), lab.remote_tip("inser/essai")), (0, 0, None));
}

#[tokio::test]
async fn dev_ins_96_une_adresse_changee_pendant_la_lecture_du_distant_arrete_tout() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let (app, to) = (lab.app.clone(), elsewhere(&lab));
    let backend = Isolated::meddling(move |r| {
        if r.args.iter().any(|a| a == "ls-remote") {
            git(&app, &["remote", "set-url", "--push", "origin", to.to_str().unwrap()]);
        }
        None
    });
    let stopped = go(&backend, &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.branch, stopped.commit), (Cause::Changed, None, None));
    assert_eq!((backend.count("checkout"), backend.count("commit"), backend.count("push")), (0, 0, 0));
}

/// Un hook de commit change la destination, après toutes les vérifications : le commit reste ici.
#[cfg(unix)]
#[tokio::test]
async fn dev_ins_96_une_adresse_changee_pendant_le_commit_ne_recoit_rien() {
    let lab = Lab::new();
    let elsewhere = elsewhere(&lab);
    lab.write("README.md", "deux\n");
    lab.hook("post-commit", &format!("git remote set-url --push origin '{}'", elsewhere.display()));
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!(stopped.refusal.cause, Cause::Changed);
    assert_eq!(stopped.commit, Some(git(&lab.app, &["rev-parse", "HEAD"])), "le commit est gardé, et dit");
    assert_eq!((git(&elsewhere, &["for-each-ref"]), lab.remote_tip("inser/essai")), (String::new(), None));
    // Une règle de push posée au même moment arrête aussi : elle enverrait plus que la branche.
    fs::remove_file(lab.app.join(".git/hooks/post-commit")).unwrap();
    git(&lab.app, &["config", "--unset", "remote.origin.pushurl"]);
    lab.hook("post-commit", "git config remote.origin.mirror true");
    lab.write("README.md", "trois\n");
    let o = lab.outline().await;
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], None)).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, lab.remote_tip("inser/essai")), (Cause::Destination, None));
}

/// À l'instant même où Git lit sa configuration : aucun contrôle ne peut plus l'arrêter, mais Inser ne
/// l'annonce pas comme un succès.
#[tokio::test]
async fn dev_ins_96_un_push_parti_ailleurs_n_est_pas_un_succes() {
    let lab = Lab::new();
    let elsewhere = elsewhere(&lab);
    lab.write("README.md", "deux\n");
    let o = lab.outline().await;
    let (app, to) = (lab.app.clone(), elsewhere.clone());
    let backend = Isolated::meddling(move |r| {
        if r.args.iter().any(|a| a == "push") {
            git(&app, &["remote", "set-url", "--push", "origin", to.to_str().unwrap()]);
        }
        None
    });
    let stopped = go(&backend, &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, lab.remote_tip("inser/essai")), (Cause::Destination, None));
    assert!(stopped.commit.is_some() && !stopped.refusal.text.contains("ailleurs.git"), "{}", stopped.refusal.text);
}

/// L'adresse n'a pas répondu à l'ouverture, elle répond au clic : elle n'a pas changé, elle n'a pas été relue.
#[tokio::test]
async fn dev_ins_96_une_adresse_illisible_a_l_ouverture_se_dit_comme_telle() {
    let lab = Lab::new();
    lab.write("README.md", "deux\n");
    let silent = Isolated::meddling(|r| r.args.iter().any(|a| a == "get-url").then_some(Loss::Command));
    let o = outline(&silent, &lab.app).await.unwrap();
    let stopped = go(&Isolated::default(), &order(&lab.app, &o, &["README.md"], Some("inser/essai"))).await.unwrap_err();
    assert_eq!((stopped.refusal.cause, stopped.commit), (Cause::Changed, None));
    assert!(stopped.refusal.text.starts_with("The push address could not be read when"), "{}", stopped.refusal.text);
}

/// Un second dépôt distant, où rien ne doit arriver.
fn elsewhere(lab: &Lab) -> PathBuf {
    git(lab.dir.path(), &["init", "-q", "--bare", "-b", "main", "ailleurs.git"]);
    lab.remote.with_file_name("ailleurs.git")
}
