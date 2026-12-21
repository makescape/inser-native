//! La mise à jour d'une build de développement par git : les sources d'où elle a été compilée
//! (la racine du workspace, déduite de `CARGO_MANIFEST_DIR` et vérifiée à l'exécution), leur
//! upstream (`@{u}` de la branche courante, jamais `main` en dur), puis `git pull --ff-only`.
//! `make dev` (watchexec) recompile et relance inser quand les sources changent : l'app ne se
//! redémarre pas elle-même.
//!
//! Chaque commande git a un délai et tourne hors du thread de la fenêtre ; un échec devient une
//! phrase qui dit quoi faire, jamais un blocage.

use crate::i18n::tr;
use crate::tr_format;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Le dossier du manifeste de `inser-core`, à la compilation : `<racine>/crates/inser-core`.
const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");
/// Les commandes locales (branche, upstream, comptes, état de l'arbre).
const LOCAL: Duration = Duration::from_secs(10);
/// `git fetch` : le réseau.
const FETCH: Duration = Duration::from_secs(30);
/// `git pull --ff-only` : un fetch, puis la mise à jour de l'arbre.
const PULL: Duration = Duration::from_secs(120);
/// Les sujets des commits à récupérer, comme les notes du catalogue.
pub const NOTES_LIMIT: usize = 20;
/// La sortie de git gardée dans un message d'erreur.
const OUTPUT_LIMIT: usize = 400;

/// Les sources d'une build de développement, telles que la fenêtre les montre.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceUpdate {
    /// La racine du dépôt des sources.
    pub root: String,
    /// La branche courante ; `None` avant la première recherche ou en HEAD détachée.
    #[serde(default)]
    pub branch: Option<String>,
    /// Son upstream (`origin/main`…), à la dernière recherche.
    #[serde(default)]
    pub upstream: Option<String>,
    /// Le commit des sources (sha court).
    #[serde(default)]
    pub head: Option<String>,
    /// Le commit de l'upstream (sha court).
    #[serde(default)]
    pub target: Option<String>,
    /// Les commits de l'upstream absents des sources.
    #[serde(default)]
    pub behind: u32,
    /// Les commits locaux absents de l'upstream.
    #[serde(default)]
    pub ahead: u32,
    /// Les sujets des commits à récupérer, du plus récent au plus ancien ([`NOTES_LIMIT`] au plus).
    #[serde(default)]
    pub notes: Vec<String>,
    /// Des fichiers suivis sont modifiés : `git pull` est refusé.
    #[serde(default)]
    pub dirty: bool,
    /// Le commit pris par le dernier `git pull` réussi (sha court), jusqu'à la relance d'inser.
    #[serde(default)]
    pub pulled: Option<String>,
}

/// La racine des sources : le premier dossier au-dessus de `manifest` qui porte un `.git`
/// (dossier, ou fichier d'un worktree). Absente (sources déplacées ou effacées) : `None`.
pub(crate) fn source_root(manifest: &Path) -> Option<PathBuf> {
    manifest.ancestors().find(|dir| dir.join(".git").exists()).map(Path::to_path_buf)
}

/// Les sources de cette build, si elles sont encore là.
pub(crate) fn detect() -> Option<PathBuf> {
    source_root(Path::new(MANIFEST_DIR))
}

/// Ce qu'a dit une commande git terminée.
#[derive(Debug)]
pub(crate) struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// La sortie utile d'un échec : stderr, sinon stdout, tronquée.
    fn said(&self) -> String {
        let text = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        match truncated(text.trim()) {
            text if text.is_empty() => tr("Git returned no output", "git n'a rien dit").to_owned(),
            text => text,
        }
    }
}

/// `text` limité à [`OUTPUT_LIMIT`] caractères, sur une seule ligne lisible.
pub(crate) fn truncated(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(OUTPUT_LIMIT) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    }
}

pub(crate) fn git_missing() -> &'static str {
    tr(
        "Git was not found. Install it (xcode-select --install), then check again.",
        "git est introuvable : installe-le (xcode-select --install), puis relance la recherche.",
    )
}


/// Lance `git -C root <args>` avec un délai ; au-delà, git (et ses enfants : ssh, transport
/// https) est arrêté. Rend sa sortie, ou pourquoi il n'a pas abouti.
pub(crate) fn git(root: &Path, args: &[&str], limit: Duration) -> Result<Ran, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "color.ui=false", "-c", "core.quotepath=false", "-c", "log.showSignature=false"])
        .args(args)
        // Jamais d'invite dans un terminal qui n'existe pas : échouer plutôt qu'attendre.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", ":")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let name = args.first().copied().unwrap_or("git");
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => git_missing().to_owned(),
        _ => tr_format!("Could not start git {name}: {e}", "git {name} ne se lance pas : {e}"),
    })?;
    // Les deux tubes se lisent à part : une sortie longue ne bloque pas git.
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        rx
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            Ok(None) => {
                stop(&mut child);
                return Err(tr_format!("git {name} did not respond within {} s", "git {name} n'a pas répondu en {} s", limit.as_secs()));
            }
            Err(e) => {
                stop(&mut child);
                return Err(tr_format!("git {name}: {e}", "git {name} : {e}"));
            }
        }
    };
    // Un enfant resté en vie (un ssh maître…) peut garder les tubes ouverts : on n'attend pas
    // sa fin pour rendre la main.
    let grace = Duration::from_secs(2);
    Ok(Ran {
        ok: status.success(),
        stdout: stdout.recv_timeout(grace).unwrap_or_default(),
        stderr: stderr.recv_timeout(grace).unwrap_or_default(),
    })
}

/// Arrête git et ses enfants (son groupe de processus, sous macOS).
fn stop(child: &mut std::process::Child) {
    #[cfg(target_os = "macos")]
    // SAFETY : un signal envoyé au groupe que `process_group(0)` a créé pour cet enfant.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// `git rev-list --left-right --count HEAD...@{u}` : `(en avance, en retard)`.
pub(crate) fn parse_counts(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split_whitespace();
    let ahead = parts.next()?.parse().ok()?;
    let behind = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((ahead, behind))
}

/// Les sujets de `git log --format=%s`, vides retirés, [`NOTES_LIMIT`] au plus.
pub(crate) fn parse_subjects(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|s| !s.is_empty()).take(NOTES_LIMIT).map(str::to_owned).collect()
}

/// `git status --porcelain --untracked-files=no` : un fichier suivi au moins est modifié.
pub(crate) fn parse_dirty(text: &str) -> bool {
    text.lines().any(|line| !line.trim().is_empty())
}

/// Où en sont les sources face à leur upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    UpToDate,
    Behind,
    Diverged,
}

pub(crate) fn verdict(ahead: u32, behind: u32) -> Verdict {
    match (ahead, behind) {
        (_, 0) => Verdict::UpToDate,
        (0, _) => Verdict::Behind,
        _ => Verdict::Diverged,
    }
}

// ---------- les phrases ----------

pub(crate) fn detached_sentence(root: &str) -> String {
    tr_format!(
        "The Inser source checkout ({root}) has a detached HEAD. Switch to a branch (git switch main), then check again.",
        "Les sources d'Inser ({root}) sont en HEAD détachée : reviens sur une branche (git switch main), puis relance la recherche."
    )
}

pub(crate) fn no_upstream_sentence(branch: &str) -> String {
    tr_format!(
            "Branch {branch} has no upstream. Set one (git branch --set-upstream-to=origin/{branch}), then check again.",
            "La branche {branch} n'a pas d'upstream : lie-la à sa branche distante (git branch --set-upstream-to=origin/{branch}), puis relance la recherche."
    )
}

pub(crate) fn diverged_sentence(branch: &str, upstream: &str, ahead: u32, behind: u32) -> String {
    tr_format!(
            "Branch {branch} has diverged from {upstream} ({} ahead, {} behind). Reconcile the branches manually (git pull --rebase or git merge), then check again.",
            "La branche {branch} a divergé de {upstream} ({} en avance, {} en retard) : réconcilie-la à la main (git pull --rebase ou git merge), puis relance la recherche.",
        commits(ahead),
        commits(behind)
    )
}

pub(crate) fn fetch_sentence(upstream: &str, said: &str) -> String {
    tr_format!(
        "git fetch from {upstream} failed ({said}). Check your connection and repository access. Retry now or wait an hour for the next check.",
        "git fetch de {upstream} a échoué ({said}) : vérifie le réseau et l'accès au dépôt ; nouvel essai dans une heure, ou relance la recherche."
    )
}

pub(crate) fn dirty_sentence(root: &str) -> String {
    tr_format!(
        "Tracked files changed in {root}. Commit or stash them (git stash), then retry the update.",
        "Des fichiers suivis sont modifiés dans {root} : commite-les ou mets-les de côté (git stash), puis relance la mise à jour."
    )
}

pub(crate) fn pull_failed_sentence(said: &str) -> String {
    tr_format!("git pull --ff-only failed: {said}", "git pull --ff-only a échoué : {said}")
}

/// La phrase d'un `git pull` réussi : watchexec (make dev) prend la suite.
pub fn pulled_sentence(sha: &str) -> String {
    tr_format!(
        "Sources up to date ({sha}). With make dev, Inser rebuilds and restarts automatically. Otherwise, restart Inser.",
        "Sources à jour ({sha}) : make dev recompile et relance Inser ; sans make dev, relance-le."
    )
}

/// « 1 commit », « 3 commits ».
pub fn commits(count: u32) -> String {
    if count == 1 { "1 commit".to_owned() } else { format!("{count} commits") }
}

// ---------- les opérations ----------

/// Ce qu'une recherche a lu : l'état des sources, et l'empêchement s'il y en a un.
pub(crate) struct Checked {
    pub sources: SourceUpdate,
    /// La phrase de ce qui empêche la mise à jour (détachée, sans upstream, fetch, divergence).
    pub blocked: Option<String>,
}

fn local(root: &Path, args: &[&str]) -> Result<Ran, String> {
    git(root, args, LOCAL)
}

/// Une ligne de sortie d'une commande locale qui doit réussir.
fn line(root: &Path, args: &[&str]) -> Result<String, String> {
    let ran = local(root, args)?;
    if !ran.ok {
        return Err(tr_format!("git {} failed: {}", "git {} a échoué : {}", args.join(" "), ran.said()));
    }
    Ok(ran.stdout.trim().to_owned())
}

/// La recherche : branche, upstream, `git fetch`, comptes, sujets, état de l'arbre. `before` :
/// l'état précédent (le dernier `git pull` réussi y reste jusqu'à la relance d'inser).
pub(crate) fn check(root: &Path, before: &SourceUpdate) -> Result<Checked, String> {
    let shown = root.display().to_string();
    let mut sources = SourceUpdate { root: shown.clone(), pulled: before.pulled.clone(), ..SourceUpdate::default() };
    let blocked = |sources: SourceUpdate, sentence: String| Ok(Checked { sources, blocked: Some(sentence) });
    let branch = local(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    if !branch.ok {
        return blocked(sources, detached_sentence(&shown));
    }
    let branch = branch.stdout.trim().to_owned();
    sources.branch = Some(branch.clone());
    let upstream = local(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])?;
    if !upstream.ok || upstream.stdout.trim().is_empty() {
        return blocked(sources, no_upstream_sentence(&branch));
    }
    let upstream = upstream.stdout.trim().to_owned();
    sources.upstream = Some(upstream.clone());
    // `git fetch` sans argument lit le dépôt distant de la branche (`branch.<nom>.remote`).
    let fetched = git(root, &["fetch", "--quiet"], FETCH).and_then(|ran| if ran.ok { Ok(()) } else { Err(ran.said()) });
    if let Err(said) = fetched {
        return blocked(sources, fetch_sentence(&upstream, &said));
    }
    let counts = line(root, &["rev-list", "--left-right", "--count", "HEAD...@{u}"])?;
    let (ahead, behind) = parse_counts(&counts).ok_or_else(|| tr_format!(
        "git rev-list: unreadable output ({counts})",
        "git rev-list : sortie illisible ({counts})"
    ))?;
    sources.ahead = ahead;
    sources.behind = behind;
    sources.head = Some(line(root, &["rev-parse", "--short", "HEAD"])?);
    sources.target = Some(line(root, &["rev-parse", "--short", "@{u}"])?);
    if behind > 0 {
        let limit = format!("-n{NOTES_LIMIT}");
        sources.notes = parse_subjects(&line(root, &["log", "--format=%s", &limit, "HEAD..@{u}"])?);
    }
    sources.dirty = parse_dirty(&line(root, &["status", "--porcelain", "--untracked-files=no"])?);
    if verdict(ahead, behind) == Verdict::Diverged {
        return blocked(sources, diverged_sentence(&branch, &upstream, ahead, behind));
    }
    Ok(Checked { sources, blocked: None })
}

/// `git pull --ff-only`, refusé si des fichiers suivis sont modifiés. Rend le sha court pris.
pub(crate) fn pull(root: &Path) -> Result<String, Refusal> {
    let status = line(root, &["status", "--porcelain", "--untracked-files=no"]).map_err(Refusal::Failed)?;
    if parse_dirty(&status) {
        return Err(Refusal::Dirty(dirty_sentence(&root.display().to_string())));
    }
    let ran = git(root, &["pull", "--ff-only", "--quiet"], PULL).map_err(|e| Refusal::Failed(pull_failed_sentence(&e)))?;
    if !ran.ok {
        return Err(Refusal::Failed(pull_failed_sentence(&ran.said())));
    }
    line(root, &["rev-parse", "--short", "HEAD"]).map_err(Refusal::Failed)
}

/// Pourquoi un `git pull` n'a pas eu lieu.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Des fichiers suivis sont modifiés : rien n'a été tenté.
    Dirty(String),
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sources_are_the_first_folder_above_the_manifest_with_a_git_entry() {
        let work = tempfile::tempdir().unwrap();
        let manifest = work.path().join("inser/crates/inser-core");
        std::fs::create_dir_all(&manifest).unwrap();
        if !work.path().ancestors().any(|dir| dir.join(".git").exists()) {
            assert_eq!(source_root(&manifest), None);
        }
        // Un worktree : `.git` est un fichier.
        std::fs::write(work.path().join("inser/.git"), "gitdir: /ailleurs\n").unwrap();
        assert_eq!(source_root(&manifest), Some(work.path().join("inser")));
        // Les sources de cette build : le dépôt d'inser, au-dessus de `crates/inser-core`.
        let here = detect().expect("les sources de cette build sont là pendant les tests");
        assert!(Path::new(MANIFEST_DIR).starts_with(&here));
        assert!(here.join("Cargo.toml").is_file());
    }

    #[test]
    fn git_outputs_are_read_strictly() {
        assert_eq!(parse_counts("2\t3\n"), Some((2, 3)));
        assert_eq!(parse_counts("0\t0"), Some((0, 0)));
        for bad in ["", "2", "a\t1", "1\t2\t3", "-1\t2"] {
            assert_eq!(parse_counts(bad), None, "{bad:?}");
        }
        let many: String = (0..30).map(|i| format!("sujet {i}\n\n")).collect();
        let subjects = parse_subjects(&many);
        assert_eq!(subjects.len(), NOTES_LIMIT);
        assert_eq!(subjects[0], "sujet 0");
        assert!(!parse_dirty(""));
        assert!(!parse_dirty("\n  \n"));
        assert!(parse_dirty(" M crates/inser-core/src/lib.rs\n"));
    }

    #[test]
    fn behind_ahead_or_both_decide_the_state() {
        assert_eq!(verdict(0, 0), Verdict::UpToDate);
        assert_eq!(verdict(3, 0), Verdict::UpToDate);
        assert_eq!(verdict(0, 2), Verdict::Behind);
        assert_eq!(verdict(1, 2), Verdict::Diverged);
    }

    #[test]
    fn a_long_git_output_is_cut_on_one_line() {
        assert_eq!(truncated("fatal: x\n  y\n"), "fatal: x y");
        let long = "é".repeat(OUTPUT_LIMIT + 50);
        let cut = truncated(&long);
        assert_eq!(cut.chars().count(), OUTPUT_LIMIT + 1);
        assert!(cut.ends_with('…'));
        let ran = Ran { ok: false, stdout: "sortie".into(), stderr: " \n".into() };
        assert_eq!(ran.said(), "sortie");
        let ran = Ran { ok: false, stdout: String::new(), stderr: String::new() };
        assert_eq!(ran.said(), "Git returned no output");
    }

    #[test]
    fn each_refusal_says_what_to_do() {
        assert_eq!(commits(1), "1 commit");
        assert_eq!(commits(4), "4 commits");
        assert!(detached_sentence("/src/inser").contains("git switch main"));
        assert!(no_upstream_sentence("essai").contains("git branch --set-upstream-to=origin/essai"));
        let diverged = diverged_sentence("main", "origin/main", 1, 2);
        assert!(diverged.contains("(1 commit ahead, 2 commits behind)"), "{diverged}");
        assert!(fetch_sentence("origin/main", "hors ligne").contains("wait an hour"));
        assert!(dirty_sentence("/src/inser").contains("git stash"));
        assert_eq!(
            pulled_sentence("abc1234"),
            "Sources up to date (abc1234). With make dev, Inser rebuilds and restarts automatically. Otherwise, restart Inser."
        );
    }

    #[test]
    fn a_git_that_does_not_answer_is_stopped() {
        let work = tempfile::tempdir().unwrap();
        // Un alias qui ne rend pas la main : git est arrêté au délai, ses enfants avec lui.
        let started = Instant::now();
        let error = git(work.path(), &["-c", "alias.attends=!sleep 5", "attends"], Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("did not respond"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    }
}
