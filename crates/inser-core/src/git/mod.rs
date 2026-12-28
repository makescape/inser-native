//! Git par la CLI `git`, lancée au travers de `Backend::exec`.
//!
//! Rien ici ne touche au système de fichiers directement : tout passe par le
//! backend, pour que le même code serve en local et sur une machine distante.
//! Aucun texte de l'utilisateur ne traverse un shell : les arguments sont des
//! vecteurs, les chemins suivent `--` sous `--literal-pathspecs`, le message de
//! commit passe par l'entrée standard.

pub mod compare;
pub mod deliver;
mod commit_check;
pub use commit_check::{CommitSnapshot, commit_guarded, status_for_commit};
pub mod porcelain;
pub mod read_lines;
pub(crate) mod seal;
pub mod trial;
pub mod worktrees;
#[cfg(test)]
pub(crate) mod fake;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::i18n::tr;
use crate::tr_format;
use crate::backend::{Backend, BackendError, CancelToken, ExecOutput, ExecRequest, Result};
use porcelain::{BranchInfo, StatusEntry};

const GIT: &str = "git";
const QUICK: Duration = Duration::from_secs(60);
const LONG: Duration = Duration::from_secs(15 * 60);
/// Contenu d'un fichier affichable dans un diff.
const MAX_SHOW_BYTES: usize = 20 * 1024 * 1024;
/// Longueur maximale des chemins passés en une fois (limite de ligne de
/// commande sous Windows : 32 767 caractères).
const MAX_ARGS_LEN: usize = 8_000;
/// Lectures git indépendantes lancées ensemble pour préparer ou relire un abandon : autant
/// que les commandes simultanées d'une machine SSH (`MAX_EXEC_CHANNELS` du backend SSH).
const PARALLEL_READS: usize = 4;
/// Profondeur de recherche des dépôts sous le dossier ouvert.
const DISCOVER_DEPTH: usize = 2;
const SKIPPED_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "vendor"];

/// Dépôt rattaché au dossier ouvert.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    /// Racine du dépôt, écrite comme les chemins de l'explorateur.
    pub root: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Discovery {
    /// `git` n'est pas installé (ou pas dans le PATH).
    Missing,
    /// Ni le dossier ni ses sous-dossiers proches ne sont des dépôts.
    NotRepo,
    Repos {
        repos: Vec<Repo>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStatus {
    #[serde(flatten)]
    pub entry: StatusEntry,
    /// Chemin absolu, écrit comme ceux de l'explorateur (sans `/` final).
    pub abs_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    pub repo: String,
    pub branch: BranchInfo,
    pub entries: Vec<FileStatus>,
}

/// Résultat d'une opération dont la sortie est montrée à l'utilisateur.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOutput {
    pub ok: bool,
    pub text: String,
}

/// Version d'un fichier à lire pour un diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Revision {
    Head,
    Index,
}

/// Une lecture : hors ligne, et sans le moniteur de fichiers, que lire l'index suffit à lancer. Un dépôt
/// peut dire qu'un objet est ailleurs et nommer le programme qui l'apporte. `GIT_NO_LAZY_FETCH` date de
/// git 2.45 ; avant, l'autre interdit suffit. Une lecture qui regarde les fichiers passe aussi par
/// [`seal::sealed`], qui remet le moniteur de l'utilisateur.
fn request(cwd: &Path, args: &[&str]) -> ExecRequest {
    let mut request = action(cwd, args);
    request.args.splice(0..0, ["-c", "core.fsmonitor=false"].map(String::from));
    request.env.push(("GIT_NO_LAZY_FETCH".into(), "1".into()));
    request.env.push(("GIT_ALLOW_PROTOCOL".into(), String::new()));
    request
}

/// Une commande demandée par l'utilisateur, qui écrit ou publie : ses hooks, ses filtres et le réseau
/// restent ceux de git.
fn action(cwd: &Path, args: &[&str]) -> ExecRequest {
    let mut request = ExecRequest::new(GIT, cwd).args([
        "-c",
        "core.quotepath=false",
        "-c",
        "color.ui=false",
        "--literal-pathspecs",
    ]);
    request.args.extend(args.iter().map(|a| a.to_string()));
    request.env = vec![
        // Jamais d'invite dans un terminal qui n'existe pas : échouer plutôt que bloquer.
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        // `:` est reconnu par git comme « pas d'éditeur ».
        ("GIT_EDITOR".into(), ":".into()),
        // `status` ne réécrit pas l'index : sinon la surveillance le relancerait sans fin.
        ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
    ];
    request.timeout = Some(QUICK);
    request
}

async fn run(backend: &dyn Backend, request: ExecRequest) -> Result<ExecOutput> {
    let output = backend.exec(&request, CancelToken::default()).await?;
    if output.timed_out {
        return Err(BackendError::Other(tr_format!("git {} timed out", "git {} : délai dépassé",
            request.args.get(subcommand_at(&request)).map(String::as_str).unwrap_or("")
        )));
    }
    Ok(output)
}

/// La place de la sous-commande, après les options globales et les réglages imposés.
fn subcommand_at(request: &ExecRequest) -> usize {
    let mut at = 0;
    while let Some(arg) = request.args.get(at).filter(|arg| arg.starts_with('-')) {
        at += if arg == "-c" || arg == "-C" { 2 } else { 1 };
    }
    at.min(request.args.len())
}

/// Message d'échec lisible : stderr, sinon stdout, sinon le code.
fn failure_text(output: &ExecOutput) -> String {
    let stderr = output.stderr_text();
    let text = if stderr.trim().is_empty() {
        output.stdout_text()
    } else {
        stderr
    };
    let text = text.trim();
    if text.is_empty() {
        tr_format!("Git failed (exit code {:?})", "git a échoué (code {:?})", output.code)
    } else {
        text.to_string()
    }
}

/// Lance git et exige un succès.
async fn run_ok(backend: &dyn Backend, request: ExecRequest) -> Result<ExecOutput> {
    let output = run(backend, request).await?;
    if output.success() {
        Ok(output)
    } else {
        Err(BackendError::Other(failure_text(&output)))
    }
}

/// Sortie combinée d'une opération longue (pull, push, commit).
fn report(output: ExecOutput) -> GitOutput {
    let mut text = output.stdout_text().trim().to_string();
    let stderr = output.stderr_text();
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(stderr.trim());
    }
    GitOutput {
        ok: output.success(),
        text,
    }
}

/// Chemin `/` relatif au dépôt → chemin absolu sous `repo`, avec le séparateur
/// de `repo` : `\` pour un dossier Windows local, `/` sinon (dépôt distant
/// POSIX). `PathBuf::push` mettrait des `\` dans un chemin distant.
fn absolute(repo: &Path, rel: &str) -> String {
    let base = repo.to_string_lossy();
    let sep = if base.contains('\\') { '\\' } else { '/' };
    let mut path = base.trim_end_matches(['/', '\\']).to_string();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        path.push(sep);
        path.push_str(part);
    }
    if path.is_empty() {
        path.push(sep);
    }
    path
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Messages de git en anglais, pour reconnaître « not a git repository ».
fn english(mut request: ExecRequest) -> ExecRequest {
    request.env.push(("LC_ALL".into(), "C".into()));
    request.env.push(("LANGUAGE".into(), "C".into()));
    request
}

/// Trouve le ou les dépôts du dossier ouvert : celui qui le contient (racine
/// au-dessus ou égale), sinon ceux de ses sous-dossiers proches.
pub async fn discover(backend: &dyn Backend, root: &Path) -> Discovery {
    let probe = english(request(root, &["rev-parse", "--show-prefix"]));
    let output = match run(backend, probe).await {
        Ok(output) => output,
        Err(BackendError::ProgramNotFound(_)) => return Discovery::Missing,
        Err(e) => {
            return Discovery::Error {
                message: e.to_string(),
            }
        }
    };
    if output.success() {
        // `sub/dir/` : le dossier ouvert est deux niveaux sous la racine. On
        // remonte depuis le chemin ouvert plutôt que de reprendre celui de git
        // (`C:/…`), pour que les chemins restent comparables à ceux de l'explorateur.
        let depth = output
            .stdout_text()
            .trim()
            .split('/')
            .filter(|p| !p.is_empty())
            .count();
        let mut repo = root.to_path_buf();
        for _ in 0..depth {
            if !repo.pop() {
                break;
            }
        }
        return Discovery::Repos {
            repos: vec![Repo {
                name: name_of(&repo),
                root: repo.to_string_lossy().into_owned(),
            }],
        };
    }
    let stderr = output.stderr_text();
    if !stderr.contains("not a git repository") {
        return Discovery::Error {
            message: failure_text(&output),
        };
    }

    let mut repos = Vec::new();
    let mut frontier = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = frontier.pop() {
        let Ok(entries) = backend.read_dir(&dir).await else {
            continue;
        };
        for entry in entries.into_iter().filter(|e| e.is_dir) {
            if entry.name.starts_with('.') || SKIPPED_DIRS.contains(&entry.name.as_str()) {
                continue;
            }
            let path = PathBuf::from(&entry.path);
            let is_repo = backend
                .read_dir(&path)
                .await
                .map(|children| children.iter().any(|c| c.name == ".git"))
                .unwrap_or(false);
            if is_repo {
                repos.push(Repo {
                    name: entry.name.clone(),
                    root: entry.path.clone(),
                });
            } else if depth + 1 < DISCOVER_DEPTH {
                frontier.push((path, depth + 1));
            }
        }
    }
    if repos.is_empty() {
        Discovery::NotRepo
    } else {
        repos.sort_by_key(|r| r.root.to_lowercase());
        Discovery::Repos { repos }
    }
}

pub async fn status(backend: &dyn Backend, repo: &Path) -> Result<GitStatus> {
    status_with_modes(backend, repo).await.map(|(status, _)| status)
}

/// `status`, avec les modes et l'objet d'index de chaque entrée, dans le même ordre.
async fn status_with_modes(backend: &dyn Backend, repo: &Path) -> Result<(GitStatus, Vec<Option<porcelain::Modes>>)> {
    let output = run_ok(backend, seal::sealed(backend, status_request(repo)).await?).await?;
    parse_status(repo, &output.stdout)
}

fn status_request(repo: &Path) -> ExecRequest {
    // Un sous-module à un autre commit se voit, quel que soit le réglage qui le masque ; git n'y entre pas.
    request(
        repo,
        &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--ignored=matching", "--ignore-submodules=dirty"],
    )
}

fn parse_status(repo: &Path, stdout: &[u8]) -> Result<(GitStatus, Vec<Option<porcelain::Modes>>)> {
    let (parsed, modes) = porcelain::parse_with_modes(stdout).map_err(|e| BackendError::Other(e.0))?;
    let entries = parsed
        .entries
        .into_iter()
        .map(|entry| FileStatus {
            abs_path: absolute(repo, &entry.path),
            entry,
        })
        .collect();
    let status = GitStatus {
        repo: repo.to_string_lossy().into_owned(),
        branch: parsed.branch,
        entries,
    };
    Ok((status, modes))
}

/// Paquets de `paths` dont la longueur cumulée reste sous `MAX_ARGS_LEN` (au moins un
/// chemin par paquet).
fn chunks(paths: &[String]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < paths.len() {
        let mut end = start;
        let mut len = 0;
        while end < paths.len() && (end == start || len + paths[end].len() < MAX_ARGS_LEN) {
            len += paths[end].len() + 1;
            end += 1;
        }
        ranges.push(start..end);
        start = end;
    }
    ranges
}

/// Lance `args… -- paths` par paquets, pour ne jamais dépasser la longueur
/// maximale d'une ligne de commande.
async fn for_paths(
    backend: &dyn Backend,
    repo: &Path,
    args: &[&str],
    paths: &[String],
) -> Result<()> {
    for_paths_guarded(backend, repo, args, paths, &unguarded).await
}

/// `for_paths`, avec `guard` consulté avant chaque paquet : une machine remplacée pendant
/// un paquet n'en reçoit aucun autre.
async fn for_paths_guarded(backend: &dyn Backend, repo: &Path, args: &[&str], paths: &[String], guard: Guard<'_>) -> Result<()> {
    for range in chunks(paths) {
        let mut full: Vec<&str> = args.to_vec();
        full.push("--");
        full.extend(paths[range].iter().map(String::as_str));
        guard()?;
        run_ok(backend, action(repo, &full)).await?;
    }
    Ok(())
}

async fn has_head(backend: &dyn Backend, repo: &Path) -> Result<bool> {
    let output = run(
        backend,
        request(repo, &["rev-parse", "--verify", "-q", "HEAD"]),
    )
    .await?;
    Ok(output.success())
}

pub async fn stage(backend: &dyn Backend, repo: &Path, paths: &[String]) -> Result<()> {
    // `-A` : une suppression s'indexe aussi.
    for_paths(backend, repo, &["add", "-A"], paths).await
}

pub async fn stage_all(backend: &dyn Backend, repo: &Path) -> Result<()> {
    // `add` relance git dans chaque sous-module, avec les réglages qui s'y trouvent, alors que le
    // dépôt n'en retient que le commit. S'il en déclare, seuls les chemins changés lui sont donnés :
    // un sous-module n'y est qu'à un autre commit. Le fichier de l'index fait foi, pas celui du dossier.
    if !run(backend, request(repo, &["cat-file", "-e", ":.gitmodules"])).await?.success() {
        return run_ok(backend, action(repo, &["add", "-A"])).await.map(drop);
    }
    // Les filtres sont ceux que `add` appliquera.
    let status = action(repo, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=dirty", "--no-renames"]);
    let changed = run_ok(backend, status).await?.stdout;
    let paths: Vec<&[u8]> = changed.split(|b| *b == 0).filter_map(|record| record.get(3..)).collect();
    if paths.is_empty() {
        return Ok(());
    }
    let mut add = action(repo, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"]);
    add.stdin = Some(paths.iter().flat_map(|path| path.iter().copied().chain([0])).collect());
    let output = run(backend, add).await?;
    if output.code == Some(129) {
        // Git d'avant 2.25 : par paquets.
        let paths: Vec<String> = paths.iter().map(|path| String::from_utf8_lossy(path).into_owned()).collect();
        return for_paths(backend, repo, &["add", "-A"], &paths).await;
    }
    if output.success() { Ok(()) } else { Err(BackendError::Other(failure_text(&output))) }
}

pub async fn unstage(backend: &dyn Backend, repo: &Path, paths: &[String]) -> Result<()> {
    if has_head(backend, repo).await? {
        for_paths(backend, repo, &["reset", "-q", "HEAD"], paths).await
    } else {
        // Avant le premier commit, il n'y a pas de HEAD vers qui revenir.
        for_paths(
            backend,
            repo,
            &["rm", "--cached", "-r", "-q", "--ignore-unmatch"],
            paths,
        )
        .await
    }
}

pub async fn unstage_all(backend: &dyn Backend, repo: &Path) -> Result<()> {
    if has_head(backend, repo).await? {
        run_ok(backend, action(repo, &["reset", "-q"]))
            .await
            .map(drop)
    } else {
        run_ok(
            backend,
            action(
                repo,
                &["rm", "--cached", "-r", "-q", "--ignore-unmatch", "."],
            ),
        )
        .await
        .map(drop)
    }
}

/// Contrôle consulté juste avant chaque commande qui modifie le dépôt ou un distant
/// (machine toujours la même, voir `commands::MachineLease`). Une erreur arrête tout.
pub type Guard<'a> = &'a (dyn Fn() -> Result<()> + Sync);

fn unguarded() -> Result<()> {
    Ok(())
}

/// Abandonne les modifications non indexées : les fichiers suivis reviennent à
/// leur version de l'index, les fichiers non suivis sont supprimés. Sans confirmation
/// préalable : l'état est celui lu maintenant (voir `discard_plan` sinon).
pub async fn discard(
    backend: &dyn Backend,
    repo: &Path,
    tracked: &[String],
    untracked: &[String],
) -> Result<()> {
    if tracked.is_empty() && untracked.is_empty() {
        return Ok(());
    }
    let current = status(backend, repo).await?;
    let pick = |path: &String, untracked: bool| {
        current
            .entries
            .iter()
            .map(|e| &e.entry)
            .find(|e| &e.path == path && discardable(e) == Some(untracked))
            .cloned()
            .ok_or_else(|| changed_error(path))
    };
    let mut entries = Vec::new();
    for path in tracked {
        entries.push(pick(path, false)?);
    }
    for path in untracked {
        entries.push(pick(path, true)?);
    }
    let plan = discard_plan(backend, repo, entries).await?;
    discard_guarded(backend, repo, &plan, &unguarded).await
}

/// Copie de travail d'un fichier à abandonner, lue sans suivre les liens symboliques.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Worktree {
    /// Supprimé de la copie de travail (`D`).
    Absent,
    /// Fichier ordinaire : mode (`100644`, `100755`) et empreinte du contenu
    /// (`hash-object`, sans filtre).
    File { mode: String, oid: String },
    /// Lien symbolique : empreinte de son texte, lu par `git diff` (jamais sa cible).
    Link(u64),
}

/// État retenu d'une entrée : version de l'index (mode, objet) d'un fichier suivi, que
/// `checkout` restaurera, et copie de travail.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    index: Option<(String, String)>,
    worktree: Worktree,
}

/// Entrée d'un abandon et son état retenu.
type Item = (StatusEntry, Snapshot);

/// Abandon préparé avant la confirmation : la racine du dépôt (empreinte), chaque entrée
/// telle qu'elle était alors, la version de l'index des fichiers suivis et la copie de
/// travail de chacun (contenu d'un fichier, texte d'un lien, ou absence). Seul ce module en
/// fabrique (`discard_plan`).
#[derive(Debug, Clone, PartialEq)]
pub struct DiscardPlan {
    root: u64,
    items: Vec<Item>,
}

impl DiscardPlan {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// `Some(non suivi ?)` si l'entrée peut être abandonnée : un fichier non suivi, ou un
/// fichier suivi modifié dans la copie de travail. Jamais un dossier (dépôt imbriqué,
/// `x/`), un conflit, un ignoré ni une modification seulement indexée.
fn discardable(entry: &StatusEntry) -> Option<bool> {
    use porcelain::EntryKind;
    if entry.path.is_empty() || entry.path.ends_with('/') {
        return None;
    }
    match entry.kind {
        EntryKind::Untracked => Some(true),
        EntryKind::Changed | EntryKind::Renamed | EntryKind::Copied if entry.worktree != '.' => Some(false),
        _ => None,
    }
}

fn changed_error(path: &str) -> BackendError {
    BackendError::Other(tr_format!(
        "“{path}” changed since you confirmed. Nothing was changed.",
        "« {path} » a changé depuis votre confirmation. Rien n'a été modifié."
    ))
}

/// Motif d'arrêt d'une préparation ou d'une relecture d'abandon, gardé typé pour dire, après
/// un premier paquet déjà exécuté, ce qui a changé sans prétendre que rien n'a été modifié.
#[derive(Debug)]
enum Refusal {
    /// L'entrée n'est plus exactement dans l'état confirmé.
    Changed(String),
    /// Dossier, conflit ou modification seulement indexée.
    NotDiscardable(String),
    /// Lien vers un dossier, sous-module, fichier spécial ou illisible.
    Unsupported(String),
    /// Le dossier ne mène plus au même dépôt (déplacé, remplacé).
    Root,
    /// Échec de git ou du backend.
    Failed(BackendError),
}

impl From<BackendError> for Refusal {
    fn from(e: BackendError) -> Self {
        Refusal::Failed(e)
    }
}

/// Message quand rien n'a encore été exécuté.
impl From<Refusal> for BackendError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Changed(path) => changed_error(&path),
            Refusal::NotDiscardable(path) => BackendError::Other(tr_format!(
                "“{path}” can't be discarded (folder, conflict or no unstaged change). Nothing was changed.",
                "« {path} » ne peut pas être abandonné (dossier, conflit ou aucune modification non indexée). Rien n'a été modifié."
            )),
            Refusal::Unsupported(path) => unsupported_error(&path),
            Refusal::Root => BackendError::Other(
                tr(
                    "The repository in this folder changed since you confirmed (moved or replaced). Nothing was changed.",
                    "Le dépôt de ce dossier a changé depuis votre confirmation (déplacé ou remplacé). Rien n'a été modifié.",
                )
                .into(),
            ),
            Refusal::Failed(e) => e,
        }
    }
}

/// Arrêt avant le paquet suivant : `done` fichiers sur `total` déjà abandonnés. Sans paquet
/// exécuté, le message habituel (« Rien n'a été modifié »).
fn stopped_error(done: usize, total: usize, refusal: Refusal) -> BackendError {
    if done == 0 {
        return refusal.into();
    }
    let cause = match refusal {
        Refusal::Changed(path) | Refusal::NotDiscardable(path) | Refusal::Unsupported(path) => tr_format!(
            "“{path}” changed after the first files were discarded (a Git hook or another program may have modified it).",
            "« {path} » a changé après l'abandon des premiers fichiers (un hook git ou un autre programme a pu le modifier)."
        ),
        Refusal::Root => tr(
            "The repository in this folder changed (moved or replaced).",
            "Le dépôt de ce dossier a changé (déplacé ou remplacé).",
        )
        .into(),
        Refusal::Failed(e) => e.to_string(),
    };
    BackendError::Other(tr_format!(
        "Discard stopped. Git processed {done} of {total} files. Inser skipped the remaining files. {cause}",
        "Abandon interrompu. Git a traité {done} des {total} fichiers. Inser a ignoré les suivants. {cause}"
    ))
}

/// Échec de git sur un paquet de `failed` fichiers après `done` déjà abandonnés : ce paquet a
/// pu l'être en partie, les suivants n'ont pas été lancés.
fn batch_failed_error(done: usize, total: usize, failed: usize, e: &BackendError) -> BackendError {
    if done == 0 {
        return BackendError::Other(tr_format!(
            "Discard failed. Files may already have changed. Check Git status before retrying. {e}",
            "Échec de l’abandon. Des fichiers ont pu changer. Vérifiez l’état Git avant de réessayer. {e}"
        ));
    }
    BackendError::Other(tr_format!(
        "Discard stopped. Git processed {done} of {total} files. The next batch ({failed}) may have changed too. Check Git status before retrying. {e}",
        "Abandon interrompu. Git a traité {done} des {total} fichiers. Le lot suivant ({failed}) a pu changer aussi. Vérifiez l’état Git avant de réessayer. {e}"
    ))
}

/// Chaque entrée voulue est-elle toujours exactement là (type, codes X et Y, chemin
/// d'origine), sans dossier apparu à sa place (`chemin/…` dans l'état) ?
fn check_entries<'a>(
    current: &GitStatus,
    wanted: impl IntoIterator<Item = &'a StatusEntry>,
) -> std::result::Result<(), Refusal> {
    for entry in wanted {
        if discardable(entry).is_none() {
            return Err(Refusal::NotDiscardable(entry.path.clone()));
        }
        let below = format!("{}/", entry.path);
        let same = current.entries.iter().any(|e| &e.entry == entry);
        let folder = current.entries.iter().any(|e| e.entry.path.starts_with(&below));
        if !same || folder {
            return Err(Refusal::Changed(entry.path.clone()));
        }
    }
    Ok(())
}

/// Empreinte des chemins de la racine et du dossier Git résolus depuis `repo`.
async fn root_stamp(backend: &dyn Backend, repo: &Path) -> Result<u64> {
    let out = run_ok(backend, request(repo, &["rev-parse", "--show-toplevel", "--absolute-git-dir"])).await?;
    Ok(fingerprint(&out.stdout))
}

/// Ordre des résultats identique à celui des fichiers, même si les lectures se terminent
/// dans le désordre. Chaque dépôt SSH partage ses quatre canaux avec les autres commandes.
async fn bounded<F, T, E>(jobs: Vec<F>) -> std::result::Result<Vec<T>, E>
where
    F: Future<Output = std::result::Result<T, E>>,
{
    use futures::{StreamExt, TryStreamExt, stream};
    stream::iter(jobs).buffered(PARALLEL_READS).try_collect().await
}

fn unsupported_error(path: &str) -> BackendError {
    BackendError::Other(tr_format!(
        "“{path}” can't be discarded from Inser (it changed, or it is a symbolic link to a folder, a submodule or a special file). Nothing was changed.",
        "« {path} » ne peut pas être abandonné depuis Inser (il a changé, ou c'est un lien symbolique vers un dossier, un sous-module ou un fichier spécial). Rien n'a été modifié."
    ))
}

/// Empreinte d'une sortie de git, gardée en mémoire le temps de la confirmation.
fn fingerprint(bytes: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Empreintes du contenu de fichiers ordinaires (`git hash-object`, sans filtre), dans
/// l'ordre, par paquets.
async fn hash_files(backend: &dyn Backend, repo: &Path, paths: &[String]) -> Result<Vec<String>> {
    let mut hashes = Vec::with_capacity(paths.len());
    for range in chunks(paths) {
        let mut args = vec!["hash-object", "--no-filters", "--"];
        args.extend(paths[range.clone()].iter().map(String::as_str));
        let out = run_ok(backend, request(repo, &args)).await?.stdout_text();
        let lines: Vec<String> = out.lines().map(|l| l.trim().to_string()).collect();
        if lines.len() != range.len() || lines.iter().any(|l| l.is_empty()) {
            return Err(BackendError::Other(
                tr("Git returned an unexpected file fingerprint. Nothing was changed.", "Git a renvoyé une empreinte de fichier inattendue. Rien n'a été modifié.").into(),
            ));
        }
        hashes.extend(lines);
    }
    Ok(hashes)
}

/// Mode de la copie de travail d'un fichier non suivi (`100644`, `100755`, `120000`), lu
/// par `git diff --no-index`, qui ne suit pas un lien vers un fichier. Un lien vers un
/// dossier, un dossier ou un fichier disparu font échouer la lecture : refusé.
async fn untracked_mode(backend: &dyn Backend, repo: &Path, path: &str) -> std::result::Result<String, Refusal> {
    let out = run(backend, request(repo, &["diff", "--no-index", "--raw", "--no-abbrev", "--", "/dev/null", path])).await?;
    // Sortie 1 : les deux côtés diffèrent, `:000000 <mode> … A\t<chemin>`.
    let text = out.stdout_text();
    let mode = (out.code == Some(1))
        .then(|| text.lines().next())
        .flatten()
        .and_then(|l| l.strip_prefix(':'))
        .and_then(|l| l.split_whitespace().nth(1))
        .filter(|m| ["100644", "100755", "120000"].contains(m));
    mode.map(String::from).ok_or_else(|| Refusal::Unsupported(path.to_string()))
}

/// Texte d'un lien symbolique, par `git diff` (index → copie de travail pour un fichier
/// suivi, rien → copie pour un non suivi) : git lit le lien lui-même, jamais sa cible.
async fn link_stamp(backend: &dyn Backend, repo: &Path, path: &str, untracked: bool) -> std::result::Result<Worktree, Refusal> {
    let mut args = vec!["diff"];
    if untracked {
        args.push("--no-index");
    }
    args.extend(["--no-color", "--no-ext-diff", "--no-textconv", "--binary", "--"]);
    if untracked {
        args.push("/dev/null");
    }
    args.push(path);
    let out = run(backend, seal::sealed(backend, request(repo, &args)).await?).await?;
    let ok = out.success() || (untracked && out.code == Some(1));
    if !ok || out.stdout.is_empty() {
        return Err(Refusal::Unsupported(path.to_string()));
    }
    Ok(Worktree::Link(fingerprint(&out.stdout)))
}

/// État retenu de chaque entrée de `current` voulue (dans l'ordre) : version de l'index
/// des fichiers suivis (lue dans l'état même) et copie de travail sans suivre les liens.
/// Seuls ces fichiers sont lus, jamais tout le dépôt. Un sous-module ou un type que
/// `checkout` / `clean` ne traiteraient pas sûrement est refusé. Le mode d'un fichier non
/// suivi et le texte d'un lien demandent une commande par fichier (git n'a pas de lecture
/// groupée qui ne suive pas les liens) : elles partent par `PARALLEL_READS` ; le contenu des
/// fichiers ordinaires est lu par paquets.
async fn snapshots(
    backend: &dyn Backend,
    repo: &Path,
    current: &(GitStatus, Vec<Option<porcelain::Modes>>),
    entries: &[&StatusEntry],
) -> std::result::Result<Vec<Snapshot>, Refusal> {
    let (status, modes) = current;
    let untracked = entries.iter().copied().filter(|e| e.kind == porcelain::EntryKind::Untracked);
    let queries = untracked.map(|e| untracked_mode(backend, repo, &e.path)).collect();
    let mut untracked_modes = bounded(queries).await?.into_iter();
    let mut snaps = Vec::with_capacity(entries.len());
    let mut files: Vec<(usize, String)> = Vec::new();
    let mut links: Vec<(usize, &str, bool)> = Vec::new();
    for entry in entries {
        let path = &entry.path;
        let untracked = entry.kind == porcelain::EntryKind::Untracked;
        let (index, mode) = if untracked {
            let Some(mode) = untracked_modes.next() else { return Err(Refusal::Changed(path.clone())) };
            (None, mode)
        } else {
            let found = status.entries.iter().position(|e| &e.entry == *entry).and_then(|i| modes.get(i).cloned().flatten());
            let Some(m) = found else { return Err(Refusal::Changed(path.clone())) };
            if m.submodule || m.index_mode == "160000" || m.worktree_mode == "160000" {
                return Err(Refusal::Unsupported(path.clone()));
            }
            (Some((m.index_mode, m.index_oid)), m.worktree_mode)
        };
        let worktree = if entry.worktree == 'D' {
            Worktree::Absent
        } else if mode == "120000" {
            // Texte lu plus bas, avec les autres liens.
            links.push((snaps.len(), path.as_str(), untracked));
            Worktree::Link(0)
        } else if mode == "100644" || mode == "100755" {
            files.push((snaps.len(), path.clone()));
            Worktree::File { mode, oid: String::new() }
        } else {
            return Err(Refusal::Unsupported(path.clone()));
        };
        snaps.push(Snapshot { index, worktree });
    }
    let queries = links.iter().map(|&(_, path, untracked)| link_stamp(backend, repo, path, untracked)).collect();
    let stamps = bounded(queries).await?;
    for ((i, ..), stamp) in links.iter().zip(stamps) {
        snaps[*i].worktree = stamp;
    }
    let paths: Vec<String> = files.iter().map(|(_, p)| p.clone()).collect();
    let hashes = hash_files(backend, repo, &paths).await?;
    for ((i, _), hash) in files.iter().zip(hashes) {
        if let Worktree::File { oid, .. } = &mut snaps[*i].worktree {
            *oid = hash;
        }
    }
    Ok(snaps)
}

/// Prépare l'abandon de `entries` (l'état affiché), avant que la confirmation ne soit
/// proposée : l'état est relu, chaque entrée doit y être à l'identique, et la version de
/// l'index et la copie de travail de chaque fichier sont retenues. Rien n'est modifié.
pub async fn discard_plan(backend: &dyn Backend, repo: &Path, entries: Vec<StatusEntry>) -> Result<DiscardPlan> {
    if entries.is_empty() {
        return Ok(DiscardPlan { root: 0, items: Vec::new() });
    }
    let root = root_stamp(backend, repo).await?;
    let current = status_with_modes(backend, repo).await?;
    check_entries(&current.0, &entries)?;
    let refs: Vec<&StatusEntry> = entries.iter().collect();
    let snaps = snapshots(backend, repo, &current, &refs).await?;
    Ok(DiscardPlan { root, items: entries.into_iter().zip(snaps).collect() })
}

/// Relecture juste avant un paquet : même dépôt à la racine, chaque entrée de `remaining`
/// toujours exactement là, et l'index et la copie de travail de chaque entrée de `contents`
/// tels que retenus à la confirmation.
async fn verify(
    backend: &dyn Backend,
    repo: &Path,
    root: u64,
    remaining: &[&Item],
    contents: &[&Item],
) -> std::result::Result<(), Refusal> {
    if root_stamp(backend, repo).await? != root {
        return Err(Refusal::Root);
    }
    let current = status_with_modes(backend, repo).await?;
    check_entries(&current.0, remaining.iter().map(|(e, _)| e))?;
    let entries: Vec<&StatusEntry> = contents.iter().map(|(e, _)| e).collect();
    let now = snapshots(backend, repo, &current, &entries).await?;
    match contents.iter().zip(&now).find(|((_, then), now)| then != *now) {
        Some(((entry, _), _)) => Err(Refusal::Changed(entry.path.clone())),
        None => Ok(()),
    }
}

/// Exécute `plan`, confirmé, par paquets (fichiers suivis par `checkout`, puis non suivis par
/// `clean`), chacun relu juste avant de partir : même dépôt à la racine, chaque entrée
/// restante exactement dans son état d'alors (une suppression devenue modification, un
/// renommage, une indexation ou un dossier apparu l'annulent), et pour les fichiers du
/// paquet la même version dans l'index (des parties indexées autrement sous le même code
/// `MM` l'annulent) et la même copie de travail (contenu réécrit sous le même code, lien
/// redirigé, fichier devenu lien, mode changé). Avant le premier paquet tout est relu ;
/// un hook (`post-checkout`) ou un autre programme qui réécrit un fichier ensuite arrête
/// l'abandon avant lui. Une erreur dit alors combien de fichiers ont déjà été abandonnés ;
/// rien n'est fait si c'est avant le premier paquet. Les chemins sont littéraux
/// (`--literal-pathspecs`) : `[ab].txt` ou `*.rs` ne désignent qu'eux-mêmes. `guard` est
/// consulté après chaque relecture, juste avant chaque commande qui modifie.
pub async fn discard_guarded(backend: &dyn Backend, repo: &Path, plan: &DiscardPlan, guard: Guard<'_>) -> Result<()> {
    if plan.items.is_empty() {
        return Ok(());
    }
    let (untracked, tracked): (Vec<&Item>, Vec<&Item>) =
        plan.items.iter().partition(|(e, _)| e.kind == porcelain::EntryKind::Untracked);
    const CHECKOUT: &[&str] = &["checkout", "-q"];
    const CLEAN: &[&str] = &["clean", "-f", "-q"];
    // Paquets dans l'ordre d'exécution, sous la longueur maximale d'une ligne de commande.
    let mut batches: Vec<(&[&str], &[&Item])> = Vec::new();
    for (args, items) in [(CHECKOUT, &tracked), (CLEAN, &untracked)] {
        let paths: Vec<String> = items.iter().map(|(e, _)| e.path.clone()).collect();
        for range in chunks(&paths) {
            batches.push((args, &items[range]));
        }
    }
    let total = plan.items.len();
    let mut done = 0;
    for (i, &(args, batch)) in batches.iter().enumerate() {
        // L'état de tout ce qui reste ; le contenu de tout avant le premier paquet, puis
        // celui du paquet qui part (les suivants seront relus à leur tour).
        let remaining: Vec<&Item> = batches[i..].iter().flat_map(|(_, b)| b.iter().copied()).collect();
        let contents: &[&Item] = if i == 0 { &remaining } else { batch };
        if let Err(refusal) = verify(backend, repo, plan.root, &remaining, contents).await {
            return Err(stopped_error(done, total, refusal));
        }
        if let Err(e) = guard() {
            return Err(stopped_error(done, total, Refusal::Failed(e)));
        }
        let mut full: Vec<&str> = args.to_vec();
        full.push("--");
        full.extend(batch.iter().map(|(e, _)| e.path.as_str()));
        if let Err(e) = run_ok(backend, action(repo, &full)).await {
            return Err(batch_failed_error(done, total, batch.len(), &e));
        }
        done += batch.len();
    }
    Ok(())
}

pub async fn commit(backend: &dyn Backend, repo: &Path, message: &str) -> Result<GitOutput> {
    let mut request = action(repo, &["commit", "-F", "-"]);
    request.stdin = Some(message.as_bytes().to_vec());
    // Les hooks peuvent être longs.
    request.timeout = Some(LONG);
    Ok(report(run(backend, request).await?))
}

pub async fn pull(backend: &dyn Backend, repo: &Path) -> Result<GitOutput> {
    let mut request = action(repo, &["pull", "--no-edit"]);
    request.timeout = Some(LONG);
    Ok(report(run(backend, request).await?))
}

/// Destination d'un push : branche locale et son commit, distant et branche distante.
/// L'adresse de push du distant (son unique adresse effective, voir `push_url`) n'est
/// gardée que sous forme d'empreinte, jamais montrée : un changement d'adresse entre la
/// lecture et le push suffit à l'annuler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushTarget {
    pub branch: String,
    pub oid: String,
    pub remote: String,
    pub remote_ref: String,
    #[serde(skip)]
    url: u64,
}

/// Ce que permet la branche courante, lu juste avant de pousser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushProbe {
    /// La branche suit un amont : destination résolue par git (`pushRemote`, `push.default`).
    Upstream(PushTarget),
    /// Sans amont : une destination par distant, à choisir explicitement. `skipped` : les
    /// distants écartés parce qu'ils poussent vers plusieurs adresses ou ont des règles
    /// `remote.<nom>.push`.
    Publish { choices: Vec<PushTarget>, skipped: Vec<String> },
    /// Rien à pousser (HEAD détachée, aucun distant, branche sans commit…) : le motif.
    Blocked(String),
}

/// Champs lus de la branche courante, séparés par NUL. `push:remotename` suit
/// `branch.<b>.pushRemote` puis `remote.pushDefault` ; `push:remoteref` n'est rempli
/// que par une règle `remote.<nom>.push` dont la source est la référence complète de la
/// branche (vide pour `main:…` : la règle existe pourtant, voir `push_refspecs`).
const BRANCH_FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(upstream)%00%(upstream:remotename)\
%00%(upstream:remoteref)%00%(push:remotename)%00%(push:remoteref)";
const BRANCH_FIELDS: usize = 7;

/// Pourquoi la destination d'un `git push` nu ne peut pas être reprise par une seule
/// refspec explicite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoDestination {
    /// git refuserait, ou pousserait ailleurs que sur une branche (amont, `push.default`).
    Unknown,
    /// `push.default=matching` : git pousse toutes les branches présentes des deux côtés,
    /// et jamais n'en crée ; une refspec explicite pourrait en créer une.
    Matching,
    /// Règles `remote.<nom>.push` qu'une seule refspec explicite ne reproduit pas à coup sûr.
    Refspecs,
}

/// Branche distante d'un `git push` nu, comme git la choisit : règles `remote.<nom>.push`
/// (`refspecs`, lues à part, et `configured`, leur résolution par git) sinon `push.default`
/// (`simple` par défaut). Refusé dès que le sens n'est pas certain.
fn push_destination(
    push_default: &str,
    branch_ref: &str,
    upstream_remote: &str,
    upstream_ref: &str,
    remote: &str,
    configured: &str,
    refspecs: &[String],
) -> std::result::Result<String, NoDestination> {
    if !refspecs.is_empty() {
        // Une seule règle, de la référence complète de la branche vers une référence
        // complète, sans `+`, motif ni exclusion, et que git résout de même. Toute autre
        // forme (`main:…`, plusieurs règles, `HEAD:refs/for/…`) est refusée.
        return match refspecs {
            [spec] => match spec.split_once(':') {
                Some((src, dst)) if src == branch_ref && plain_ref(dst) && dst == configured => Ok(dst.to_string()),
                _ => Err(NoDestination::Refspecs),
            },
            _ => Err(NoDestination::Refspecs),
        };
    }
    if !configured.is_empty() {
        // Résolu par une règle que la configuration ne montre plus : rien de sûr.
        return Err(NoDestination::Refspecs);
    }
    let central = remote == upstream_remote;
    match push_default {
        "nothing" => Err(NoDestination::Unknown),
        "matching" => Err(NoDestination::Matching),
        "current" => Ok(branch_ref.to_string()),
        "upstream" | "tracking" => central.then(|| upstream_ref.to_string()).ok_or(NoDestination::Unknown),
        // `simple` : vers l'amont s'il porte le même nom, sinon vers le même nom ailleurs.
        "" | "simple" if central => (upstream_ref == branch_ref).then(|| branch_ref.to_string()).ok_or(NoDestination::Unknown),
        "" | "simple" => Ok(branch_ref.to_string()),
        // Valeur que git lui-même refuserait.
        _ => Err(NoDestination::Unknown),
    }
}

/// Règles `remote.<nom>.push` de `remote`, telles quelles (aucune : liste vide).
async fn push_refspecs(backend: &dyn Backend, repo: &Path, remote: &str) -> Result<Vec<String>> {
    if remote.is_empty() || remote.starts_with('-') {
        return Ok(Vec::new());
    }
    let key = format!("remote.{remote}.push");
    let out = run(backend, request(repo, &["config", "--get-all", &key])).await?;
    // Code 1 : clé absente.
    if out.code == Some(1) {
        return Ok(Vec::new());
    }
    if !out.success() {
        return Err(BackendError::Other(failure_text(&out)));
    }
    // Une valeur vide reste une règle : elle suffit à refuser.
    Ok(out.stdout_text().lines().map(|l| l.trim().to_string()).collect())
}

fn matching_text() -> String {
    tr(
        "push.default is “matching”: Git would push every branch that also exists on the remote. Inser only pushes the current branch: push from a terminal, or set push.default to “simple”. Nothing was pushed.",
        "push.default vaut « matching » : git pousserait toutes les branches qui existent aussi sur le distant. Inser ne pousse que la branche courante : poussez depuis un terminal, ou réglez push.default sur « simple ». Rien n'a été poussé.",
    )
    .into()
}

fn refspecs_text(remote: &str) -> String {
    tr_format!(
        "The remote “{remote}” has push rules (remote.{remote}.push) that Inser can't follow exactly. Push from a terminal. Nothing was pushed.",
        "Le distant « {remote} » a des règles de push (remote.{remote}.push) qu'Inser ne peut pas suivre exactement. Poussez depuis un terminal. Rien n'a été poussé."
    )
}

/// Adresses de push effectives d'un distant (`pushurl`, sinon `url`, réécrites par
/// `pushInsteadOf`), telles que `git push` les utiliserait toutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PushUrl {
    /// Distant inconnu, ou sans adresse.
    Missing,
    /// Une seule adresse : son empreinte.
    One(u64),
    /// Plusieurs adresses : un push les viserait toutes. Inser n'en pousse jamais une
    /// sans les autres ni toutes d'un coup : refusé, motif affiché.
    Many,
}

/// Lit toutes les adresses de push de `remote` (`--all`). La sortie (qui peut contenir
/// des identifiants) n'est ni gardée ni montrée : seule son empreinte sort d'ici.
/// L'empreinte porte sur les octets exacts : deux chemins locaux qui ne diffèrent que
/// par une espace en bordure, ou des octets non UTF-8, restent deux adresses distinctes.
async fn push_url(backend: &dyn Backend, repo: &Path, remote: &str) -> Result<PushUrl> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let output = run(backend, request(repo, &["remote", "get-url", "--push", "--all", remote])).await?;
    if !output.success() {
        return Ok(PushUrl::Missing);
    }
    // git termine chaque adresse par `\n` : seul ce dernier séparateur est retiré.
    let out = output.stdout.as_slice();
    let url = out.strip_suffix(b"\n").unwrap_or(out);
    if url.is_empty() {
        return Ok(PushUrl::Missing);
    }
    // Plusieurs lignes (plusieurs adresses, ou une adresse et une ligne vide) : on ne
    // sait pas laquelle git viserait, ni s'il les viserait toutes. Refusé.
    if url.contains(&b'\n') {
        return Ok(PushUrl::Many);
    }
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    Ok(PushUrl::One(hasher.finish()))
}

fn many_urls_text(remote: &str) -> String {
    tr_format!(
        "The remote “{remote}” pushes to several addresses. Inser only pushes to a single destination: push from a terminal. Nothing was pushed.",
        "Le distant « {remote} » pousse vers plusieurs adresses. Inser ne pousse que vers une seule destination : poussez depuis un terminal. Rien n'a été poussé."
    )
}

/// Branche distante utilisable dans une refspec explicite : une référence complète,
/// sans `:` ni caractère qui changerait le sens de la refspec.
fn plain_ref(name: &str) -> bool {
    name.starts_with("refs/") && !name.contains([':', '*', '^', '~', '?', '[', '\\', ' ']) && !name.ends_with('/')
}

fn is_oid(oid: &str) -> bool {
    oid.len() >= 4 && oid.chars().all(|c| c.is_ascii_hexdigit())
}

/// Valeurs de `key` dans la configuration, dans l'ordre (absente : liste vide).
async fn config_values(backend: &dyn Backend, repo: &Path, key: &str) -> Result<Vec<String>> {
    let out = run(backend, request(repo, &["config", "--get-all", key])).await?;
    // Code 1 : clé absente.
    if out.code == Some(1) {
        return Ok(Vec::new());
    }
    if !out.success() {
        return Err(BackendError::Other(failure_text(&out)));
    }
    Ok(out.stdout_text().lines().map(|l| l.trim().to_string()).collect())
}

/// Amont de la branche courante : distant et branche distante (`branch.<b>.remote` /
/// `.merge`), distant de push s'il diffère, et branche distante résolue par une règle
/// `remote.<nom>.push` (`push:remoteref`, vide sinon).
struct Upstream {
    remote: String,
    merge: String,
    push_remote: String,
    configured: String,
}

/// Amont résolu par git ou lu dans la configuration.
enum Configured {
    /// `branch.<b>.remote` ou `.merge` absent : pas d'amont pour git (une publication
    /// interrompue peut avoir laissé l'un sans l'autre ; elle se reprend).
    Unset,
    /// Amont résolu, ou les deux réglés hors des règles `remote.<nom>.fetch`.
    Set(Upstream),
    /// Plusieurs valeurs : git refuserait de pousser.
    Several,
}

/// Amont configuré de `branch`, sans passer par sa branche de suivi locale : git pousse
/// vers `branch.<b>.merge` même quand `remote.<nom>.fetch` ne la rapatrie pas. Le distant
/// de push suit `branch.<b>.pushRemote` puis `remote.pushDefault`, comme git. Aucune règle
/// `remote.<nom>.push` n'est résolue ici : `configured` reste vide (l'appelant y met
/// `push:remoteref`), et une règle que git n'a pas résolue fait refuser (`push_destination`).
async fn configured_upstream(backend: &dyn Backend, repo: &Path, branch: &str, resolved: Option<Upstream>) -> Result<Configured> {
    let remotes = config_values(backend, repo, &format!("branch.{branch}.remote")).await?;
    let merges = config_values(backend, repo, &format!("branch.{branch}.merge")).await?;
    if let Some(upstream) = resolved {
        // for-each-ref ne rend que le premier amont, même lorsque la branche
        // en suit plusieurs. Un push ciblé choisirait alors arbitrairement.
        if remotes.len() > 1 || merges.len() > 1 {
            return Ok(Configured::Several);
        }
        return Ok(Configured::Set(upstream));
    }
    let (remote, merge) = match (remotes.as_slice(), merges.as_slice()) {
        ([], _) | (_, []) => return Ok(Configured::Unset),
        ([remote], [merge]) => (remote.clone(), merge.clone()),
        _ => return Ok(Configured::Several),
    };
    let mut push_remote = String::new();
    for key in [format!("branch.{branch}.pushRemote"), "remote.pushDefault".to_string()] {
        // Dernière valeur : celle que git retient.
        if let Some(value) = config_values(backend, repo, &key).await?.pop() {
            push_remote = value;
            break;
        }
    }
    Ok(Configured::Set(Upstream { remote, merge, push_remote, configured: String::new() }))
}

/// `remote.<nom>.mirror` : git pousse alors en miroir et force, même avec une refspec
/// explicite. Valeur illisible : l'erreur de git.
async fn mirrors(backend: &dyn Backend, repo: &Path, remote: &str) -> Result<bool> {
    if remote.is_empty() || remote.starts_with('-') {
        return Ok(false);
    }
    let key = format!("remote.{remote}.mirror");
    let out = run(backend, request(repo, &["config", "--bool", "--get", &key])).await?;
    match out.code {
        Some(1) => Ok(false),
        Some(0) => Ok(out.stdout_text().trim() == "true"),
        _ => Err(BackendError::Other(failure_text(&out))),
    }
}

fn mirror_text(remote: &str) -> String {
    tr_format!(
        "The remote “{remote}” is a mirror (remote.{remote}.mirror): Git would force the push. Push from a terminal. Nothing was pushed.",
        "Le distant « {remote} » est un miroir (remote.{remote}.mirror) : git forcerait le push. Poussez depuis un terminal. Rien n'a été poussé."
    )
}

/// Réglage de git pour les sous-modules lors d'un push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recurse {
    Off,
    Check,
    OnDemand,
    Only,
}

/// Entier de la configuration, lu comme git (`git_parse_int`) : blancs de tête, signe,
/// base automatique (`0x` hexadécimal, `0` octal), suffixe `k`, `m` ou `g`, résultat dans
/// un `int` de git. `None` : illisible ou hors limites.
fn git_int(value: &str) -> Option<i32> {
    let text = value.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, text) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (radix, digits) = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        // `0x` sans chiffre : strtoimax lit `0` et s'arrête sur `x`, suffixe refusé.
        if hex.starts_with(|c: char| c.is_ascii_hexdigit()) { (16, hex) } else { (8, text) }
    } else if text.starts_with('0') {
        (8, text)
    } else {
        (10, text)
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let factor: i64 = match &digits[end..] {
        "" => 1,
        "k" | "K" => 1 << 10,
        "m" | "M" => 1 << 20,
        "g" | "G" => 1 << 30,
        _ => return None,
    };
    let magnitude = i64::from_str_radix(&digits[..end], radix).ok()?;
    let number = if negative { -magnitude } else { magnitude };
    i32::try_from(number.checked_mul(factor)?).ok()
}

/// Booléen de la configuration, lu comme git (`git_parse_maybe_bool`) : sans valeur, vrai ;
/// `true`/`yes`/`on`, `false`/`no`/`off` (toute casse), vide (faux) ou un entier. `None` :
/// valeur que git rejette.
fn git_bool(value: Option<&str>) -> Option<bool> {
    let Some(value) = value else { return Some(true) };
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Some(true),
        "" | "false" | "no" | "off" => Some(false),
        _ => git_int(value).map(|n| n != 0),
    }
}

/// `push.recurseSubmodules`, lu comme git : un booléen faux, ou `check`, `on-demand`, `only`
/// (casse exacte) ; un booléen vrai (dont la clé sans valeur) ou toute autre valeur fait
/// échouer git (`None`).
fn push_recurse(value: Option<&str>) -> Option<Recurse> {
    match git_bool(value) {
        Some(true) => None,
        Some(false) => Some(Recurse::Off),
        None => match value? {
            "check" => Some(Recurse::Check),
            "on-demand" => Some(Recurse::OnDemand),
            "only" => Some(Recurse::Only),
            _ => None,
        },
    }
}

/// Réglage lisible d'une entrée de configuration, pour les messages.
fn setting_text(key: &str, value: Option<&str>) -> String {
    match value {
        Some(value) => format!("{key}={value}"),
        None => key.to_string(),
    }
}

/// Clés des sous-modules lues par `git push`, en minuscules comme les rend `--get-regexp`.
const SUBMODULE_KEYS: &str = r"^(push\.recursesubmodules|submodule\.recurse)$";

/// Réglage effectif des sous-modules d'après les entrées de `git config --null
/// --get-regexp` (ordre de lecture de git), comme `git push` (`builtin/push.c`).
/// La dernière entrée lue l'emporte, même si les deux clés sont mêlées.
/// Une valeur que git rejetterait en lisant la configuration est refusée, même suivie d'une
/// autre. `Ok(None)` : aucune des deux clés. `Err(motif)` : valeur illisible.
fn effective_recurse(entries: &[(String, Option<String>)]) -> std::result::Result<Option<(Recurse, String)>, String> {
    let mut effective = None;
    for (key, value) in entries {
        let value = value.as_deref();
        if key == "push.recursesubmodules" {
            let setting = setting_text("push.recurseSubmodules", value);
            match push_recurse(value) {
                Some(mode) => effective = Some((mode, setting)),
                None => return Err(submodules_invalid_text(&setting)),
            }
        } else if key == "submodule.recurse" {
            let setting = setting_text("submodule.recurse", value);
            match git_bool(value) {
                Some(on) => effective = Some((if on { Recurse::OnDemand } else { Recurse::Off }, setting)),
                None => return Err(submodules_invalid_text(&setting)),
            }
        }
    }
    Ok(effective)
}

/// Entrées de `git config --null --get-regexp` : `clé\nvaleur\0`, ou `clé\0` pour une clé
/// sans valeur (`[submodule] recurse`).
fn config_entries(stdout: &[u8]) -> Vec<(String, Option<String>)> {
    let text = String::from_utf8_lossy(stdout);
    let mut entries = Vec::new();
    for record in text.split('\0') {
        if record.is_empty() {
            continue;
        }
        entries.push(match record.split_once('\n') {
            Some((key, value)) => (key.to_string(), Some(value.to_string())),
            None => (record.to_string(), None),
        });
    }
    entries
}

fn submodules_text(setting: &str) -> String {
    tr_format!(
        "Git is set to push only submodules ({setting}), not this branch. Inser never pushes submodules. Push from a terminal. Nothing was pushed.",
        "Git est réglé pour ne pousser que les sous-modules ({setting}), pas cette branche. Inser ne pousse jamais de sous-module. Poussez depuis un terminal. Rien n'a été poussé."
    )
}

fn submodules_invalid_text(setting: &str) -> String {
    tr_format!(
        "Git can't read the submodule push setting ({setting}). Fix it, then try again. Nothing was pushed.",
        "Git ne peut pas lire le réglage de push des sous-modules ({setting}). Corrigez-le, puis réessayez. Rien n'a été poussé."
    )
}

/// Option de `git push` pour les sous-modules. Inser ne pousse jamais de sous-module, mais
/// garde la garantie demandée : `check` et `on-demand` (`push.recurseSubmodules`, ou
/// `submodule.recurse=true`) deviennent `--recurse-submodules=check`, qui refuse le push si un
/// commit de sous-module référencé n'est sur aucun distant. `only` exclut la branche elle-même :
/// refus (`Err(motif)`) avant tout envoi, comme une valeur que git rejetterait.
/// Les deux clés sont lues d'une seule commande, dans l'ordre de git, qui retient la
/// dernière lue (`effective_recurse`).
async fn submodules_option(backend: &dyn Backend, repo: &Path) -> Result<std::result::Result<&'static str, String>> {
    let out = run(backend, request(repo, &["config", "--null", "--get-regexp", SUBMODULE_KEYS])).await?;
    let entries = match out.code {
        // Code 1 : aucune des deux clés.
        Some(1) => Vec::new(),
        Some(0) => config_entries(&out.stdout),
        // Configuration illisible : git push échouerait aussi.
        _ => return Ok(Err(submodules_invalid_text(&failure_text(&out)))),
    };
    Ok(match effective_recurse(&entries) {
        Err(text) => Err(text),
        Ok(Some((Recurse::Only, setting))) => Err(submodules_text(&setting)),
        Ok(Some((Recurse::Check | Recurse::OnDemand, _))) => Ok("--recurse-submodules=check"),
        Ok(Some((Recurse::Off, _)) | None) => Ok("--no-recurse-submodules"),
    })
}

/// Lit la branche courante et ses destinations possibles. Rien n'est poussé.
pub async fn push_probe(backend: &dyn Backend, repo: &Path) -> Result<PushProbe> {
    let detached = || {
        Ok(PushProbe::Blocked(
            tr("Detached HEAD. Switch to a branch to push.", "HEAD détachée : placez-vous sur une branche pour pousser.").into(),
        ))
    };
    let head = run(backend, request(repo, &["symbolic-ref", "-q", "HEAD"])).await?;
    if !head.success() {
        return detached();
    }
    let full = head.stdout_text().trim().to_string();
    let Some(branch) = full.strip_prefix("refs/heads/").filter(|b| !b.is_empty()).map(String::from) else {
        return detached();
    };
    let refs = run_ok(backend, request(repo, &["for-each-ref", BRANCH_FORMAT, &full])).await?.stdout_text();
    let fields = refs.lines().map(|l| l.split('\0').collect::<Vec<_>>()).find(|f| f.len() == BRANCH_FIELDS && f[0] == full);
    let Some(fields) = fields.filter(|f| !f[1].is_empty()) else {
        return Ok(PushProbe::Blocked(tr_format!(
            "The branch “{branch}” has no commits yet. Nothing to push.",
            "La branche « {branch} » n'a encore aucun commit. Rien à pousser."
        )));
    };
    let oid = fields[1].to_string();
    if !is_oid(&oid) {
        return Ok(PushProbe::Blocked(tr_format!(
            "Git returned an unexpected commit for “{branch}”. Nothing was pushed.",
            "Git a renvoyé un commit inattendu pour « {branch} ». Rien n'a été poussé."
        )));
    }
    // Réglage des sous-modules que le push ne peut pas respecter (`only`, valeur invalide) :
    // refusé avant tout choix de destination.
    if let Err(text) = submodules_option(backend, repo).await? {
        return Ok(PushProbe::Blocked(text));
    }
    // Amont : celui que git résout (`%(upstream)`), sinon celui de la configuration. Un amont
    // configuré que les règles `remote.<nom>.fetch` ne suivent pas (clone `--single-branch`)
    // laisse `%(upstream)` et `%(upstream:*)` vides : il est relu à part, jamais pris pour
    // une branche à publier. `push:remoteref` ne dépend pas de la branche de suivi : gardé.
    let resolved = (!fields[2].is_empty()).then(|| Upstream {
        remote: fields[3].to_string(),
        merge: fields[4].to_string(),
        push_remote: fields[5].to_string(),
        configured: String::new(),
    });
    let upstream = match configured_upstream(backend, repo, &branch, resolved).await? {
        Configured::Unset => None,
        Configured::Set(upstream) => Some(Upstream { configured: fields[6].to_string(), ..upstream }),
        Configured::Several => {
            return Ok(PushProbe::Blocked(tr_format!(
                "The branch “{branch}” has several upstreams configured (branch.{branch}.remote / branch.{branch}.merge). Push from a terminal. Nothing was pushed.",
                "La branche « {branch} » a plusieurs amonts configurés (branch.{branch}.remote / branch.{branch}.merge). Poussez depuis un terminal. Rien n'a été poussé."
            )));
        }
    };
    if let Some(upstream) = upstream {
        // Amont configuré : la destination est celle de git, jamais une autre à défaut.
        let push_default = run(backend, request(repo, &["config", "--get", "push.default"])).await?;
        let push_default = if push_default.success() { push_default.stdout_text() } else { String::new() };
        let remote = if upstream.push_remote.is_empty() { upstream.remote.as_str() } else { upstream.push_remote.as_str() };
        let refspecs = push_refspecs(backend, repo, remote).await?;
        let remote_ref =
            push_destination(push_default.trim(), &full, &upstream.remote, &upstream.merge, remote, &upstream.configured, &refspecs);
        match remote_ref {
            Err(NoDestination::Matching) => return Ok(PushProbe::Blocked(matching_text())),
            Err(NoDestination::Refspecs) => return Ok(PushProbe::Blocked(refspecs_text(remote))),
            _ => {}
        }
        if mirrors(backend, repo, remote).await? {
            return Ok(PushProbe::Blocked(mirror_text(remote)));
        }
        let url = match &remote_ref {
            Ok(r) if !remote.is_empty() && !remote.starts_with('-') && plain_ref(r) => {
                push_url(backend, repo, remote).await?
            }
            _ => PushUrl::Missing,
        };
        if url == PushUrl::Many {
            return Ok(PushProbe::Blocked(many_urls_text(remote)));
        }
        let (PushUrl::One(url), Ok(remote_ref)) = (url, remote_ref) else {
            return Ok(PushProbe::Blocked(tr_format!(
                "Git can't tell where to push “{branch}” (check its upstream and push.default). Nothing was pushed.",
                "Git ne sait pas où pousser « {branch} » (vérifiez son amont et push.default). Rien n'a été poussé."
            )));
        };
        return Ok(PushProbe::Upstream(PushTarget {
            branch,
            oid,
            remote: remote.into(),
            remote_ref,
            url,
        }));
    }
    if !plain_ref(&full) {
        return detached();
    }
    let remotes = run_ok(backend, request(repo, &["remote"])).await?.stdout_text();
    let mut targets = Vec::new();
    let mut skipped = Vec::new();
    // Motif du premier distant écarté, montré s'il n'en reste aucun.
    let mut reason: Option<String> = None;
    // Un nom lu comme une option de git est écarté.
    for remote in remotes.lines().map(str::trim).filter(|r| !r.is_empty() && !r.starts_with('-')) {
        // Règles de push configurées : la publication explicite vers `refs/heads/<b>` ne
        // les suivrait pas (Gerrit `HEAD:refs/for/…`, renommage) : distant écarté.
        if !push_refspecs(backend, repo, remote).await?.is_empty() {
            skipped.push(remote.to_string());
            reason.get_or_insert_with(|| refspecs_text(remote));
            continue;
        }
        // Distant en miroir : git forcerait la publication.
        if mirrors(backend, repo, remote).await? {
            skipped.push(remote.to_string());
            reason.get_or_insert_with(|| mirror_text(remote));
            continue;
        }
        match push_url(backend, repo, remote).await? {
            PushUrl::One(url) => targets.push(PushTarget {
                branch: branch.clone(),
                oid: oid.clone(),
                remote: remote.into(),
                remote_ref: full.clone(),
                url,
            }),
            PushUrl::Many => {
                skipped.push(remote.to_string());
                reason.get_or_insert_with(|| many_urls_text(remote));
            }
            PushUrl::Missing => {}
        }
    }
    if targets.is_empty() {
        return Ok(PushProbe::Blocked(
            reason.unwrap_or_else(|| tr("No remote repository configured.", "Aucun dépôt distant n'est configuré.").into()),
        ));
    }
    Ok(PushProbe::Publish { choices: targets, skipped })
}

/// Pousse exactement `target`, lu par `push_probe` et confirmé. Tout est relu avant :
/// si l'amont a disparu ou changé, si l'adresse du distant, la branche courante ou son
/// commit ont changé, rien ne part et l'erreur le dit (sans l'adresse). Le commit envoyé
/// est celui confirmé (`<oid>:<branche distante>`), jamais un commit arrivé sur la
/// branche entre la relecture et l'envoi. `publish` : première publication d'une branche
/// sans amont ; l'amont est ensuite réglé explicitement (`-u` ne le fait pas pour un
/// commit désigné par son oid).
pub async fn push_to(backend: &dyn Backend, repo: &Path, target: &PushTarget, publish: bool) -> Result<GitOutput> {
    push_to_guarded(backend, repo, target, publish, &unguarded).await
}

/// `push_to`, avec `guard` consulté juste avant chaque effet (push, réglage de l'amont).
pub async fn push_to_guarded(
    backend: &dyn Backend,
    repo: &Path,
    target: &PushTarget,
    publish: bool,
    guard: Guard<'_>,
) -> Result<GitOutput> {
    let same = match push_probe(backend, repo).await? {
        PushProbe::Upstream(now) => !publish && now == *target,
        PushProbe::Publish { choices, .. } => publish && choices.contains(target),
        PushProbe::Blocked(_) => false,
    };
    let valid = is_oid(&target.oid) && plain_ref(&target.remote_ref) && !target.remote.starts_with('-');
    if !same || !valid {
        return Err(BackendError::Other(
            tr(
                "The branch or its destination changed since you confirmed. Nothing was pushed.",
                "La branche ou sa destination a changé depuis votre confirmation. Rien n'a été poussé.",
            )
            .into(),
        ));
    }
    // Seule la branche confirmée part : ni étiquette (`push.followTags`), ni sous-module
    // (`push.recurseSubmodules`, `submodule.recurse`), quelle que soit la configuration ;
    // la vérification des commits de sous-modules demandée reste faite (`check`). Réglage
    // devenu incompatible depuis la lecture : refusé, rien ne part.
    let submodules = submodules_option(backend, repo).await?.map_err(BackendError::Other)?;
    guard()?;
    let refspec = format!("{}:{}", target.oid, target.remote_ref);
    let mut push = action(repo, &["push", "--no-follow-tags", submodules, target.remote.as_str(), refspec.as_str()]);
    push.timeout = Some(LONG);
    let mut out = report(run(backend, push).await?);
    if !publish || !out.ok {
        return Ok(out);
    }
    // Équivalent de `-u` : la branche suit désormais sa destination publiée. Rejouer la
    // publication après un échec ici est sans risque (même commit, déjà à jour) : seule la
    // moitié manquante du suivi est alors écrite. Le push a pu durer : la branche et son
    // suivi sont relus avant d'écrire. `.merge` est écrit avant `.remote` : seul, il est
    // ignoré par git, alors qu'un `.remote` seul changerait le distant d'un `git push` nu.
    // Un autre client peut changer le suivi ou réorienter le distant pendant le push ou
    // entre les deux écritures. Les relire avant de continuer. Ne jamais rejouer le push ici.
    let branch = &target.branch;
    let remote = &target.remote;
    let mut written = None;
    let tracking = async {
        let Some(missing) = tracking_to_complete(backend, repo, target).await? else {
            return Ok(Tracking::Unchanged);
        };
        if missing.is_empty() && push_url(backend, repo, remote).await? != PushUrl::One(target.url) {
            return Ok(Tracking::RemoteChanged);
        }
        for (key, value) in missing {
            if let Some(done) = written {
                match tracking_to_complete(backend, repo, target).await?.as_deref() {
                    Some([pair]) if *pair == (key, value) => {}
                    Some([]) if push_url(backend, repo, remote).await? == PushUrl::One(target.url) => return Ok(Tracking::Set),
                    _ => return Ok(Tracking::ChangedAfter { done }),
                }
            }
            // Adresse illisible, distant supprimé ou réorienté : rien de plus n'est écrit.
            if push_url(backend, repo, remote).await? != PushUrl::One(target.url) {
                return Ok(match written {
                    None => Tracking::RemoteChanged,
                    Some(done) => Tracking::Partial { done, skipped: key },
                });
            }
            guard()?;
            run_ok(backend, request(repo, &["config", &format!("branch.{branch}.{key}"), value])).await?;
            written = Some(key);
        }
        Ok::<Tracking, BackendError>(Tracking::Set)
    };
    let result = tracking.await;
    let note = match result {
        Ok(Tracking::Set) => tr_format!("Branch “{branch}” now tracks “{remote}”.", "La branche « {branch} » suit désormais « {remote} »."),
        Ok(Tracking::Unchanged) => tr_format!(
            "The upstream of “{branch}” was left unchanged: the branch or its tracking changed during the push.",
            "L'amont de « {branch} » n'a pas été modifié : la branche ou son suivi a changé pendant le push."
        ),
        Ok(Tracking::RemoteChanged) => tr_format!(
            "The upstream of “{branch}” was left unchanged: the remote “{remote}” was removed, became unreadable or now points elsewhere since the push.",
            "L'amont de « {branch} » n'a pas été modifié : le distant « {remote} » a été supprimé, est illisible ou pointe ailleurs depuis le push."
        ),
        Ok(Tracking::ChangedAfter { done }) => {
            out.ok = false;
            tr_format!(
                "Pushed. The branch or its upstream changed after Inser wrote branch.{branch}.{done}. Check the tracking settings before publishing again.",
                "Envoi réussi. La branche ou son amont a changé après l’écriture de branch.{branch}.{done} par Inser. Vérifiez le suivi avant de publier à nouveau."
            )
        }
        Ok(Tracking::Partial { done, skipped }) => {
            out.ok = false;
            tr_format!(
                "Pushed, but the upstream of “{branch}” is only partly set: branch.{branch}.{done} was written, branch.{branch}.{skipped} was not, because the remote “{remote}” was removed, became unreadable or now points elsewhere. Check the remote before publishing again.",
                "Poussé, mais l'amont de « {branch} » n'est que partiellement réglé : branch.{branch}.{done} a été écrit, branch.{branch}.{skipped} ne l'a pas été, car le distant « {remote} » a été supprimé, est illisible ou pointe ailleurs. Vérifiez le distant avant de publier à nouveau."
            )
        }
        Err(e) => {
            out.ok = false;
            match written {
                None => tr_format!(
                    "Pushed, but the upstream of “{branch}” could not be set: {e}. Publish again to retry.",
                    "Poussé, mais l'amont de « {branch} » n'a pas pu être réglé : {e}. Publiez à nouveau pour réessayer."
                ),
                Some(done) => tr_format!(
                    "Pushed, but the upstream of “{branch}” is only partly set (only branch.{branch}.{done} was written): {e}. Publish again to retry.",
                    "Poussé, mais l'amont de « {branch} » n'est que partiellement réglé (seul branch.{branch}.{done} a été écrit) : {e}. Publiez à nouveau pour réessayer."
                ),
            }
        }
    };
    if !out.text.is_empty() {
        out.text.push('\n');
    }
    out.text.push_str(&note);
    Ok(out)
}

/// Issue du réglage du suivi après une publication réussie.
enum Tracking {
    /// Les réglages manquants sont écrits : la branche suit la cible.
    Set,
    /// La branche ou son suivi a changé pendant le push : rien n'est écrit.
    Unchanged,
    /// Le distant a été supprimé, est illisible ou pointe ailleurs : rien n'est écrit.
    RemoteChanged,
    /// Intervention d'un autre client après la première écriture.
    ChangedAfter { done: &'static str },
    /// Même motif, découvert entre les deux écritures : `done` est écrit, `skipped` non.
    Partial { done: &'static str, skipped: &'static str },
}

/// Après la publication de `target` : réglages de suivi à écrire (`merge` puis `remote`),
/// ou `None` s'il ne faut rien toucher. La branche doit exister toujours, au commit poussé
/// ou à un descendant (commit ajouté pendant le push), et chacun de `branch.<b>.remote` et
/// `.merge` être absent ou valoir exactement la cible (une seule valeur) : une publication
/// interrompue entre les deux écritures se termine ainsi au réessai. Sinon (supprimée puis
/// recréée ailleurs, amont réglé autrement par un autre client ou par l'utilisateur), son
/// suivi n'est pas touché.
async fn tracking_to_complete<'a>(
    backend: &dyn Backend,
    repo: &Path,
    target: &'a PushTarget,
) -> Result<Option<Vec<(&'static str, &'a str)>>> {
    let full = format!("refs/heads/{}", target.branch);
    let refs = run_ok(backend, request(repo, &["for-each-ref", BRANCH_FORMAT, &full])).await?.stdout_text();
    let oid = refs.lines().map(|l| l.split('\0').collect::<Vec<_>>()).find(|f| f.len() == BRANCH_FIELDS && f[0] == full).map(|f| f[1].to_string());
    let Some(oid) = oid.filter(|o| is_oid(o)) else { return Ok(None) };
    if oid != target.oid {
        let out = run(backend, request(repo, &["merge-base", "--is-ancestor", &target.oid, &oid])).await?;
        match out.code {
            Some(0) => {}
            Some(1) => return Ok(None),
            _ => return Err(BackendError::Other(failure_text(&out))),
        }
    }
    let mut missing = Vec::new();
    for (key, wanted) in [("merge", target.remote_ref.as_str()), ("remote", target.remote.as_str())] {
        let values = config_values(backend, repo, &format!("branch.{}.{key}", target.branch)).await?;
        match values.as_slice() {
            [] => missing.push((key, wanted)),
            [value] if value == wanted => {}
            _ => return Ok(None),
        }
    }
    Ok(Some(missing))
}

/// Pousse la branche courante vers sa destination amont. Sans amont, rien ne part :
/// la publication demande de choisir le distant (`push_probe`, puis `push_to`).
pub async fn push(backend: &dyn Backend, repo: &Path) -> Result<GitOutput> {
    match push_probe(backend, repo).await? {
        PushProbe::Upstream(target) => push_to(backend, repo, &target, false).await,
        PushProbe::Publish { choices, .. } => {
            let branch = choices.first().map(|t| t.branch.as_str()).unwrap_or_default();
            Ok(GitOutput {
                ok: false,
                text: tr_format!(
                    "The branch “{branch}” has no upstream. Choose the remote to publish it on. Nothing was pushed.",
                    "La branche « {branch} » n'a pas d'amont. Choisissez le distant où la publier. Rien n'a été poussé."
                ),
            })
        }
        PushProbe::Blocked(text) => Ok(GitOutput { ok: false, text }),
    }
}

pub async fn init(backend: &dyn Backend, root: &Path) -> Result<()> {
    run_ok(backend, request(root, &["init", "-q"]))
        .await
        .map(drop)
}

/// Contenu de `path` (relatif au dépôt, `/`) dans HEAD ou l'index ; `None` si
/// le fichier n'y existe pas.
pub async fn show(
    backend: &dyn Backend,
    repo: &Path,
    revision: Revision,
    path: &str,
) -> Result<Option<String>> {
    let spec = match revision {
        Revision::Head => format!("HEAD:{path}"),
        Revision::Index => format!(":{path}"),
    };
    let exists = run(backend, request(repo, &["cat-file", "-e", &spec])).await?;
    if !exists.success() {
        return Ok(None);
    }
    let output = run_ok(backend, request(repo, &["cat-file", "blob", &spec])).await?;
    if output.stdout.len() > MAX_SHOW_BYTES {
        let mb = 1024 * 1024;
        return Err(BackendError::TooLarge(
            (output.stdout.len() / mb) as u64,
            (MAX_SHOW_BYTES / mb) as u64,
        ));
    }
    if output.stdout[..output.stdout.len().min(8000)].contains(&0) {
        return Err(BackendError::NotUtf8);
    }
    String::from_utf8(output.stdout)
        .map(Some)
        .map_err(|_| BackendError::NotUtf8)
}

/// Entrée qui a des modifications indexées.
fn is_staged(entry: &StatusEntry) -> bool {
    use porcelain::EntryKind;
    matches!(
        entry.kind,
        EntryKind::Changed | EntryKind::Renamed | EntryKind::Copied
    ) && entry.index != '.'
}

#[cfg(test)]
mod tests {
    use super::porcelain::EntryKind;
    use super::*;
    use crate::backend::local::LocalBackend;
    use std::fs;

    pub(super) async fn git_available() -> bool {
        let dir = tempfile::tempdir().unwrap();
        LocalBackend
            .exec(
                &ExecRequest::new(GIT, dir.path()).args(["--version"]),
                CancelToken::default(),
            )
            .await
            .is_ok()
    }

    /// Identité et signature fixées : la configuration globale de la machine
    /// ne doit pas faire échouer les commits des tests.
    async fn git(repo: &Path, args: &[&str]) {
        let mut full = vec!["-c", "commit.gpgsign=false"];
        full.extend_from_slice(args);
        let mut req = action(repo, &full);
        req.env.push(("GIT_AUTHOR_NAME".into(), "Test".into()));
        req.env
            .push(("GIT_AUTHOR_EMAIL".into(), "test@example.com".into()));
        req.env.push(("GIT_COMMITTER_NAME".into(), "Test".into()));
        req.env
            .push(("GIT_COMMITTER_EMAIL".into(), "test@example.com".into()));
        run_ok(&LocalBackend, req).await.unwrap();
    }

    fn find<'a>(status: &'a GitStatus, path: &str) -> &'a FileStatus {
        status
            .entries
            .iter()
            .find(|e| e.entry.path == path)
            .unwrap_or_else(|| panic!("{path} absent de {:?}", status.entries))
    }

    #[test]
    fn absolute_paths_are_native() {
        let repo = Path::new("/w/repo");
        let abs = absolute(repo, "a b/c.txt");
        assert_eq!(PathBuf::from(&abs), repo.join("a b").join("c.txt"));
        assert_eq!(
            PathBuf::from(absolute(repo, "node_modules/")),
            repo.join("node_modules")
        );
        // Dépôt distant : séparateur POSIX quel que soit le système local.
        assert_eq!(absolute(Path::new("/home/u/repo"), "a b/c.txt"), "/home/u/repo/a b/c.txt");
        assert_eq!(absolute(Path::new("/"), "etc/x"), "/etc/x");
        // Dossier Windows local : séparateur natif.
        assert_eq!(absolute(Path::new(r"C:\w\repo"), "x/y.rs"), r"C:\w\repo\x\y.rs");
    }

    #[tokio::test]
    async fn not_a_repository_and_nested_repos() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Le dossier temporaire ne doit pas être dans un dépôt.
        let plain = dir.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert_eq!(discover(&LocalBackend, &plain).await, Discovery::NotRepo);

        // Dépôts sous le dossier ouvert.
        let below = dir.path().join("below");
        fs::create_dir_all(below.join("one")).unwrap();
        fs::create_dir_all(below.join("group").join("two")).unwrap();
        init(&LocalBackend, &below.join("one")).await.unwrap();
        init(&LocalBackend, &below.join("group").join("two"))
            .await
            .unwrap();
        let Discovery::Repos { repos } = discover(&LocalBackend, &below).await else {
            panic!("dépôts non trouvés");
        };
        let names: Vec<_> = repos.iter().map(|r| r.name.as_str()).collect();
        // Triés par chemin : below/group/two avant below/one.
        assert_eq!(names, vec!["two", "one"]);
        assert!(repos
            .iter()
            .any(|r| Path::new(&r.root) == below.join("group").join("two")));

        // Dossier ouvert sous la racine du dépôt.
        let deep = below.join("one").join("src").join("deep");
        fs::create_dir_all(&deep).unwrap();
        let Discovery::Repos { repos } = discover(&LocalBackend, &deep).await else {
            panic!("dépôt parent non trouvé");
        };
        assert_eq!(PathBuf::from(&repos[0].root), below.join("one"));
    }

    #[tokio::test]
    async fn status_stage_commit_round_trip() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        git(&repo, &["checkout", "-q", "-b", "main"]).await;

        fs::write(repo.join(".gitignore"), "ignored/\n*.log\n").unwrap();
        fs::write(repo.join("tracked.txt"), "one\n").unwrap();
        fs::write(repo.join("old name.txt"), "rename me\n").unwrap();
        // Avant le premier commit : branche connue, pas d'oid.
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(s.branch.head.as_deref(), Some("main"));
        assert_eq!(s.branch.oid, None);
        assert_eq!(find(&s, "tracked.txt").entry.kind, EntryKind::Untracked);

        // Indexer puis désindexer sans HEAD.
        stage(&LocalBackend, &repo, &["tracked.txt".into()])
            .await
            .unwrap();
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(find(&s, "tracked.txt").entry.index, 'A');
        unstage(&LocalBackend, &repo, &["tracked.txt".into()])
            .await
            .unwrap();
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(find(&s, "tracked.txt").entry.kind, EntryKind::Untracked);

        stage_all(&LocalBackend, &repo).await.unwrap();
        let mut req = request(&repo, &["-c", "commit.gpgsign=false", "commit", "-F", "-"]);
        req.stdin = Some("premier commit\n\navec « accents »".as_bytes().to_vec());
        req.env.push(("GIT_AUTHOR_NAME".into(), "Test".into()));
        req.env
            .push(("GIT_AUTHOR_EMAIL".into(), "test@example.com".into()));
        req.env.push(("GIT_COMMITTER_NAME".into(), "Test".into()));
        req.env
            .push(("GIT_COMMITTER_EMAIL".into(), "test@example.com".into()));
        assert!(report(run(&LocalBackend, req).await.unwrap()).ok);
        let log = run_ok(&LocalBackend, request(&repo, &["log", "-1", "--format=%B"]))
            .await
            .unwrap();
        assert!(log.stdout_text().contains("avec « accents »"));

        // Modifié, renommé, non suivi avec espaces et accents, ignoré.
        fs::write(repo.join("tracked.txt"), "one\ntwo\n").unwrap();
        git(&repo, &["mv", "old name.txt", "new name.txt"]).await;
        fs::create_dir_all(repo.join("dossier é")).unwrap();
        fs::write(repo.join("dossier é").join("fichier 😀.txt"), "x").unwrap();
        fs::create_dir_all(repo.join("ignored")).unwrap();
        fs::write(repo.join("ignored").join("big.bin"), "x").unwrap();
        fs::write(repo.join("debug.log"), "x").unwrap();

        let s = status(&LocalBackend, &repo).await.unwrap();
        assert!(s.branch.oid.is_some());
        let modified = find(&s, "tracked.txt");
        assert_eq!((modified.entry.index, modified.entry.worktree), ('.', 'M'));
        assert_eq!(PathBuf::from(&modified.abs_path), repo.join("tracked.txt"));
        let renamed = find(&s, "new name.txt");
        assert_eq!(renamed.entry.kind, EntryKind::Renamed);
        assert_eq!(renamed.entry.orig_path.as_deref(), Some("old name.txt"));
        assert!(is_staged(&renamed.entry));
        let untracked = find(&s, "dossier é/fichier 😀.txt");
        assert_eq!(untracked.entry.kind, EntryKind::Untracked);
        assert_eq!(
            PathBuf::from(&untracked.abs_path),
            repo.join("dossier é").join("fichier 😀.txt")
        );
        assert_eq!(find(&s, "ignored/").entry.kind, EntryKind::Ignored);
        assert_eq!(find(&s, "debug.log").entry.kind, EntryKind::Ignored);

        // Diff : HEAD, index, absent.
        assert_eq!(
            show(&LocalBackend, &repo, Revision::Head, "tracked.txt")
                .await
                .unwrap()
                .as_deref(),
            Some("one\n")
        );
        assert_eq!(
            show(&LocalBackend, &repo, Revision::Index, "new name.txt")
                .await
                .unwrap()
                .as_deref(),
            Some("rename me\n")
        );
        assert_eq!(
            show(&LocalBackend, &repo, Revision::Head, "new name.txt")
                .await
                .unwrap(),
            None
        );

        // Désindexer un renommage : les deux chemins.
        unstage(
            &LocalBackend,
            &repo,
            &["new name.txt".into(), "old name.txt".into()],
        )
        .await
        .unwrap();
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert!(
            s.entries.iter().all(|e| !is_staged(&e.entry)),
            "{:?}",
            s.entries
        );

        // Abandonner : le suivi revient, le non suivi disparaît.
        discard(
            &LocalBackend,
            &repo,
            &["tracked.txt".into()],
            &["dossier é/fichier 😀.txt".into()],
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt")).unwrap(),
            "one\n"
        );
        assert!(!repo.join("dossier é").join("fichier 😀.txt").exists());

        // Pousser sans dépôt distant : message clair, pas d'erreur.
        let out = push(&LocalBackend, &repo).await.unwrap();
        assert!(!out.ok);
        assert!(out.text.contains("No remote repository"));

        // HEAD détachée.
        git(&repo, &["checkout", "-q", "--detach"]).await;
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(s.branch.head, None);
    }

    /// Lecture des destinations par le vrai git (format de `for-each-ref`), puis pull.
    /// Aucun push : le distant est un clone nu local, obtenu sans publier.
    #[tokio::test]
    async fn push_probe_reads_git_and_pull_works() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("work");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["checkout", "-q", "-b", "main"]).await;
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "a"]).await;
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &remote.to_string_lossy()]).await;
        git(&repo, &["remote", "add", "upstream", &remote.to_string_lossy()]).await;
        git(&repo, &["remote", "add", "origin", &remote.to_string_lossy()]).await;
        let oid = run_ok(&LocalBackend, request(&repo, &["rev-parse", "HEAD"])).await.unwrap().stdout_text();

        // Sans amont : un choix par distant, rien d'office.
        let PushProbe::Publish { choices: targets, skipped } = push_probe(&LocalBackend, &repo).await.unwrap() else {
            panic!("publication attendue");
        };
        assert!(skipped.is_empty());
        let mut names: Vec<_> = targets.iter().map(|t| t.remote.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["origin", "upstream"]);
        assert!(targets.iter().all(|t| t.branch == "main" && t.remote_ref == "refs/heads/main" && t.oid == oid.trim()));
        let out = push(&LocalBackend, &repo).await.unwrap();
        assert!(!out.ok && out.text.contains("has no upstream"), "{}", out.text);

        // Branche et étiquette homonymes : la référence complète, jamais `heads/release`.
        // Étiquette légère, sans dépendre de la configuration globale (`tag.gpgSign`…).
        git(&repo, &["update-ref", "refs/tags/release", "HEAD"]).await;
        git(&repo, &["checkout", "-q", "-b", "release"]).await;
        let PushProbe::Publish { choices, .. } = push_probe(&LocalBackend, &repo).await.unwrap() else {
            panic!("publication attendue");
        };
        assert!(choices.iter().all(|t| t.branch == "release" && t.remote_ref == "refs/heads/release"), "{choices:?}");
        git(&repo, &["checkout", "-q", "main"]).await;

        // Distant à plusieurs adresses de push : écarté, et dit.
        let elsewhere = dir.path().join("autre.git");
        for url in [&remote, &elsewhere] {
            git(&repo, &["remote", "set-url", "--add", "--push", "upstream", &url.to_string_lossy()]).await;
        }
        let PushProbe::Publish { choices, skipped } = push_probe(&LocalBackend, &repo).await.unwrap() else {
            panic!("publication attendue");
        };
        assert_eq!(skipped, vec!["upstream".to_string()]);
        assert_eq!(choices.iter().map(|t| t.remote.as_str()).collect::<Vec<_>>(), vec!["origin"]);
        git(&repo, &["config", "--unset-all", "remote.upstream.pushurl"]).await;

        // Amont suivi : destination résolue par git.
        git(&repo, &["fetch", "-q", "upstream"]).await;
        git(&repo, &["branch", "-q", "--set-upstream-to=upstream/main"]).await;
        let probe = push_probe(&LocalBackend, &repo).await.unwrap();
        let PushProbe::Upstream(t) = probe.clone() else { panic!("amont attendu : {probe:?}") };
        assert_eq!((t.remote.as_str(), t.remote_ref.as_str()), ("upstream", "refs/heads/main"));
        // `pushRemote` l'emporte, comme pour un `git push` nu.
        git(&repo, &["config", "branch.main.pushRemote", "origin"]).await;
        let PushProbe::Upstream(p) = push_probe(&LocalBackend, &repo).await.unwrap() else { panic!("amont attendu") };
        assert_eq!(p.remote, "origin");
        // Adresse changée : même nom, autre destination.
        git(&repo, &["remote", "set-url", "origin", &dir.path().join("ailleurs.git").to_string_lossy()]).await;
        let PushProbe::Upstream(q) = push_probe(&LocalBackend, &repo).await.unwrap() else { panic!("amont attendu") };
        assert_ne!(p, q);
        // Plusieurs adresses de push sur la destination de l'amont : rien, motif sans adresse.
        git(&repo, &["remote", "set-url", "--add", "--push", "origin", &elsewhere.to_string_lossy()]).await;
        git(&repo, &["remote", "set-url", "--add", "--push", "origin", &remote.to_string_lossy()]).await;
        let PushProbe::Blocked(text) = push_probe(&LocalBackend, &repo).await.unwrap() else { panic!("refus attendu") };
        assert!(text.contains("several addresses") && !text.contains(".git"), "{text}");

        let out = pull(&LocalBackend, &repo).await.unwrap();
        assert!(out.ok, "{}", out.text);
    }

    /// Abandon par le vrai git : chemins littéraux, homonymes intacts, état relu.
    #[tokio::test]
    async fn discard_is_literal_and_rechecked() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        // Noms qui seraient des motifs sans `--literal-pathspecs`.
        let mut tracked = vec!["a.txt", "b.txt", "[ab].txt", "d1/x.txt", "d2/x.txt"];
        if cfg!(unix) {
            tracked.push("*.txt");
        }
        for name in &tracked {
            let path = repo.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "base\n").unwrap();
        }
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        for name in &tracked {
            fs::write(repo.join(name), "edit\n").unwrap();
        }
        for name in ["n[1].tmp", "n1.tmp", "e1/y.tmp", "e2/y.tmp"] {
            let path = repo.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "new\n").unwrap();
        }

        let mut chosen = vec!["[ab].txt".to_string(), "d1/x.txt".to_string()];
        if cfg!(unix) {
            chosen.push("*.txt".into());
        }
        discard(&LocalBackend, &repo, &chosen, &["n[1].tmp".into(), "e1/y.tmp".into()]).await.unwrap();
        for name in &chosen {
            assert_eq!(fs::read_to_string(repo.join(name)).unwrap(), "base\n", "{name}");
        }
        // Ni les fichiers que le motif aurait désignés, ni les homonymes d'un autre dossier.
        for name in ["a.txt", "b.txt", "d2/x.txt"] {
            assert_eq!(fs::read_to_string(repo.join(name)).unwrap(), "edit\n", "{name}");
        }
        assert!(!repo.join("n[1].tmp").exists() && !repo.join("e1/y.tmp").exists());
        assert!(repo.join("n1.tmp").exists() && repo.join("e2/y.tmp").exists());

        // Indexé entre la confirmation et l'abandon : rien n'est fait, le travail reste.
        stage(&LocalBackend, &repo, &["a.txt".into(), "n1.tmp".into()]).await.unwrap();
        for (tracked, untracked) in [(vec!["a.txt".to_string()], vec![]), (vec![], vec!["n1.tmp".to_string()])] {
            let err = discard(&LocalBackend, &repo, &tracked, &untracked).await.unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed"), "{err}");
        }
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "edit\n");
        assert!(repo.join("n1.tmp").exists());
    }

    /// Plan d'abandon pris à la confirmation, par le vrai git : toute modification
    /// survenue depuis (même code réécrit, suppression devenue modification, dossier à la
    /// place d'un fichier) l'annule sans rien toucher.
    #[tokio::test]
    async fn discard_plan_cancels_on_any_later_change() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        for name in ["same.txt", "gone.txt", "dir.txt", "ok.txt"] {
            fs::write(repo.join(name), "base\n").unwrap();
        }
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        fs::write(repo.join("same.txt"), "edit 1\n").unwrap();
        fs::write(repo.join("ok.txt"), "edit\n").unwrap();
        fs::remove_file(repo.join("gone.txt")).unwrap();
        fs::remove_file(repo.join("dir.txt")).unwrap();
        fs::write(repo.join("new.tmp"), "new 1\n").unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let entry = |path: &str| find(&shown, path).entry.clone();
        let plan_of = |paths: &[&str]| discard_plan(&LocalBackend, &repo, paths.iter().map(|p| entry(p)).collect());

        let same = plan_of(&["same.txt"]).await.unwrap();
        let gone = plan_of(&["gone.txt"]).await.unwrap();
        let folder = plan_of(&["dir.txt"]).await.unwrap();
        let untracked = plan_of(&["new.tmp"]).await.unwrap();
        // Réécrit sous le même code (`.M`), recréé (`D` → `M`), remplacé par un dossier non
        // suivi, non suivi réécrit.
        fs::write(repo.join("same.txt"), "edit 2\n").unwrap();
        fs::write(repo.join("gone.txt"), "recreated\n").unwrap();
        fs::create_dir_all(repo.join("dir.txt")).unwrap();
        fs::write(repo.join("dir.txt").join("keep.txt"), "precious\n").unwrap();
        fs::write(repo.join("new.tmp"), "new 2\n").unwrap();
        for plan in [&same, &gone, &folder, &untracked] {
            let err = discard_guarded(&LocalBackend, &repo, plan, &unguarded).await.unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed"), "{err}");
        }
        assert_eq!(fs::read_to_string(repo.join("same.txt")).unwrap(), "edit 2\n");
        assert_eq!(fs::read_to_string(repo.join("gone.txt")).unwrap(), "recreated\n");
        assert_eq!(fs::read_to_string(repo.join("dir.txt").join("keep.txt")).unwrap(), "precious\n");
        assert_eq!(fs::read_to_string(repo.join("new.tmp")).unwrap(), "new 2\n");

        // Rien n'a bougé : l'abandon a lieu, y compris d'une suppression.
        fs::remove_dir_all(repo.join("dir.txt")).unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let entries = ["ok.txt", "dir.txt"].map(|p| find(&shown, p).entry.clone()).to_vec();
        let plan = discard_plan(&LocalBackend, &repo, entries).await.unwrap();
        discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap();
        assert_eq!(fs::read_to_string(repo.join("ok.txt")).unwrap(), "base\n");
        assert_eq!(fs::read_to_string(repo.join("dir.txt")).unwrap(), "base\n");
    }

    // --- Faux git : push et abandon sans processus ni réseau -------------------------

    use fake::{FakeGit, FakeRepo, porcelain as fake_status};

    const CHANGED: &str = "The branch or its destination changed since you confirmed. Nothing was pushed.";

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        futures::executor::block_on(f)
    }

    fn probe_of(git: &FakeGit) -> PushProbe {
        block(push_probe(git, Path::new("/r"))).unwrap()
    }

    /// Push attendu : la refspec confirmée seule, sans étiquette ni sous-module.
    fn pushed(remote: &'static str, refspec: &'static str) -> Vec<&'static str> {
        vec!["push", "--no-follow-tags", "--no-recurse-submodules", remote, refspec]
    }

    #[test]
    fn push_with_upstream_goes_to_the_resolved_destination() {
        let git = FakeGit::new(FakeRepo::tracking());
        let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
        assert!(out.ok && out.text == "pushed", "{}", out.text);
        // Le commit lu, pas `refs/heads/main` : un commit arrivé ensuite ne part pas.
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")]);

        // Amont d'un autre nom sous `push.default=upstream` : celui de git, explicitement.
        let git = FakeGit::new(FakeRepo {
            upstream: Some(("origin".into(), "refs/heads/dev".into())),
            push_default: Some("upstream".into()),
            ..FakeRepo::tracking()
        });
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/dev")]);

        // `pushRemote` (flux triangulaire) : même nom sur le distant de push.
        let git = FakeGit::new(FakeRepo {
            push_remote: Some("fork".into()),
            remotes: vec![("origin".into(), "o".into()), ("fork".into(), "f".into())],
            ..FakeRepo::tracking()
        });
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed("fork", "c1c1c1c1:refs/heads/main")]);
    }

    #[test]
    fn push_sends_the_confirmed_commit_even_if_the_branch_moves() {
        // La branche avance juste après la relecture (dernière lecture avant l'envoi).
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        let mut reads = 0;
        git.on_call(move |args, repo| {
            if args[0] == "remote" && args.get(1).map(String::as_str) == Some("get-url") {
                reads += 1;
                if reads == 1 {
                    repo.oid = Some("d2d2d2d2".into());
                }
            }
        });
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")]);
    }

    #[test]
    fn several_push_addresses_are_refused_explicitly() {
        let many = "git@a.invalid:x.git\nhttps://user:secret@b.invalid/x.git";
        // Amont dont la destination a deux adresses : rien, motif sans adresse.
        let git = FakeGit::new(FakeRepo { remotes: vec![("origin".into(), many.into())], ..FakeRepo::tracking() });
        let PushProbe::Blocked(text) = probe_of(&git) else { panic!() };
        assert!(text.contains("“origin” pushes to several addresses"), "{text}");
        assert!(!text.contains("invalid") && !text.contains("secret"), "{text}");
        assert!(!block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert!(git.effects().is_empty());
        // Adresse ajoutée entre la confirmation et l'envoi : refusé.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().remotes[0].1 = many.into();
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
        // Publication : le distant multiple n'est pas proposé, et c'est dit.
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            remotes: vec![("origin".into(), many.into()), ("fork".into(), "f".into())],
            ..FakeRepo::tracking()
        });
        let PushProbe::Publish { choices, skipped } = probe_of(&git) else { panic!() };
        assert_eq!(choices.iter().map(|c| c.remote.as_str()).collect::<Vec<_>>(), vec!["fork"]);
        assert_eq!(skipped, vec!["origin".to_string()]);
        let git = FakeGit::new(FakeRepo { upstream: None, remotes: vec![("origin".into(), many.into())], ..FakeRepo::tracking() });
        assert!(matches!(probe_of(&git), PushProbe::Blocked(t) if t.contains("several addresses")));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert_eq!(
                many_urls_text("origin"),
                "Le distant « origin » pousse vers plusieurs adresses. Inser ne pousse que vers une seule destination : poussez depuis un terminal. Rien n'a été poussé."
            );
        });
    }

    /// Adresse lue d'une sortie exacte de `get-url`.
    fn url_of(raw: &[u8]) -> PushUrl {
        let git = FakeGit::new(FakeRepo { raw_urls: vec![("origin".into(), raw.to_vec())], ..FakeRepo::tracking() });
        block(push_url(git.as_ref(), Path::new("/r"), "origin")).unwrap()
    }

    #[test]
    fn push_address_is_compared_byte_for_byte() {
        // Chemins locaux qui ne diffèrent que par une espace en bordure, ou par des octets
        // non UTF-8 que la lecture en texte confondrait (tous deux deviennent U+FFFD).
        let distinct: [&[u8]; 5] = [b"/tmp/d\n", b" /tmp/d\n", b"/tmp/d \n", b"/tmp/\xff\n", b"/tmp/\xfe\n"];
        let urls: Vec<PushUrl> = distinct.iter().map(|raw| url_of(raw)).collect();
        for (i, url) in urls.iter().enumerate() {
            assert!(matches!(url, PushUrl::One(_)), "{:?}", distinct[i]);
            for (j, other) in urls.iter().enumerate().skip(i + 1) {
                assert_ne!(url, other, "{:?} / {:?}", distinct[i], distinct[j]);
            }
        }
        // Seul le séparateur final de git est retiré : un `\r` ou une tabulation restent.
        assert_eq!(url_of(b"/tmp/d"), url_of(b"/tmp/d\n"));
        assert_ne!(url_of(b"/tmp/d\r\n"), url_of(b"/tmp/d\n"));
        assert_ne!(url_of(b"/tmp/d\t\n"), url_of(b"/tmp/d\n"));
        // Plusieurs lignes, même vides : indécidable, refusé.
        for raw in [&b"a\nb\n"[..], b"a\n\n", b"\na\n", b"\n\n", b"a\n \n"] {
            assert_eq!(url_of(raw), PushUrl::Many, "{raw:?}");
        }
        // Aucune adresse : absente, comme un distant inconnu.
        assert_eq!(url_of(b""), PushUrl::Missing);
        assert_eq!(url_of(b"\n"), PushUrl::Missing);
        let git = FakeGit::new(FakeRepo::tracking());
        assert_eq!(block(push_url(git.as_ref(), Path::new("/r"), "inconnu")).unwrap(), PushUrl::Missing);

        // Une ligne vide en plus : distant non proposé à la publication, amont refusé.
        let git = FakeGit::new(FakeRepo { raw_urls: vec![("origin".into(), b"/tmp/d\n\n".to_vec())], ..FakeRepo::tracking() });
        assert!(matches!(probe_of(&git), PushProbe::Blocked(t) if t.contains("several addresses")));
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            raw_urls: vec![("origin".into(), b"/tmp/d\n\n".to_vec())],
            ..FakeRepo::tracking()
        });
        assert!(matches!(probe_of(&git), PushProbe::Blocked(t) if t.contains("several addresses")));
    }

    /// Adresse remplacée par une autre qui ne s'en distingue que par ses octets : juste
    /// avant l'envoi rien ne part ; pendant l'envoi le suivi n'est pas réglé.
    #[test]
    fn push_refuses_a_byte_level_address_change() {
        let changes: [(&[u8], &[u8]); 3] =
            [(b"/tmp/d\n", b"/tmp/d \n"), (b" /tmp/d\n", b"/tmp/d\n"), (b"/tmp/\xff\n", b"/tmp/\xfe\n")];
        let left = "pushed\nThe upstream of “main” was left unchanged: the remote “origin” was removed, became unreadable or now points elsewhere since the push.";
        for (before, after) in changes {
            let raw = |bytes: &[u8]| vec![("origin".to_string(), bytes.to_vec())];
            // Amont : changé après la confirmation, avant l'envoi.
            let git = FakeGit::new(FakeRepo { raw_urls: raw(before), ..FakeRepo::tracking() });
            let PushProbe::Upstream(t) = probe_of(&git) else { panic!("{before:?}") };
            git.repo.lock().unwrap().raw_urls = raw(after);
            assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
            assert!(git.effects().is_empty(), "{before:?}");

            // Publication : changé avant l'envoi.
            let git = FakeGit::new(FakeRepo { upstream: None, raw_urls: raw(before), ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{before:?}") };
            git.repo.lock().unwrap().raw_urls = raw(after);
            assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap_err().to_string(), CHANGED);
            assert!(git.effects().is_empty(), "{before:?}");

            // Publication : changé pendant l'envoi, avant l'écriture du suivi.
            let git = FakeGit::new(FakeRepo { upstream: None, raw_urls: raw(before), ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{before:?}") };
            let next = raw(after);
            git.on_call(move |args, repo| {
                if args[0] == "push" {
                    repo.raw_urls = next.clone();
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert_eq!(out.text, left, "{before:?}");
            assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")], "{before:?}");
            assert_eq!(git.repo.lock().unwrap().upstream, None, "{before:?}");

            // Même adresse, octet pour octet : publiée et suivie.
            let git = FakeGit::new(FakeRepo { upstream: None, raw_urls: raw(before), ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{before:?}") };
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(out.ok && out.text.ends_with("now tracks “origin”."), "{before:?} : {}", out.text);
            assert_eq!(git.repo.lock().unwrap().upstream, Some(("origin".into(), "refs/heads/main".into())));
        }
    }

    #[test]
    fn push_destination_follows_push_default() {
        use NoDestination::*;
        let main = "refs/heads/main";
        let dest = |default, up_ref, remote| push_destination(default, main, "origin", up_ref, remote, "", &[]);
        assert_eq!(dest("", main, "origin"), Ok(main.into()));
        // `simple` refuse un amont d'un autre nom, comme git.
        assert_eq!(dest("simple", "refs/heads/dev", "origin"), Err(Unknown));
        assert_eq!(dest("simple", "refs/heads/dev", "fork"), Ok(main.into()));
        assert_eq!(dest("upstream", "refs/heads/dev", "origin"), Ok("refs/heads/dev".into()));
        assert_eq!(dest("upstream", "refs/heads/dev", "fork"), Err(Unknown));
        assert_eq!(dest("current", "refs/heads/dev", "origin"), Ok(main.into()));
        assert_eq!(dest("nothing", main, "origin"), Err(Unknown));
        // `matching` ne crée jamais de branche distante : jamais traité comme `current`.
        assert_eq!(dest("matching", main, "origin"), Err(Matching));
        assert_eq!(dest("matching", main, "fork"), Err(Matching));
        // Valeur inconnue (git la refuserait) : rien.
        assert_eq!(dest("Simple", main, "origin"), Err(Unknown));
    }

    #[test]
    fn push_destination_respects_push_refspecs() {
        use NoDestination::*;
        let main = "refs/heads/main";
        let specs = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let dest = |configured, refspecs: &[String]| push_destination("nothing", main, "origin", main, "origin", configured, refspecs);
        // Règle complète que git résout : suivie, même sous `push.default=nothing`.
        assert_eq!(dest("refs/heads/preview", &specs(&["refs/heads/main:refs/heads/preview"])), Ok("refs/heads/preview".into()));
        // `main:…` : git laisse `push:remoteref` vide (vérifié avec git 2.50 et 2.54) ; jamais
        // de repli sur `push.default` ni sur `refs/heads/main`.
        assert_eq!(dest("", &specs(&["main:refs/heads/preview"])), Err(Refspecs));
        let simple = push_destination("simple", main, "origin", main, "origin", "", &specs(&["main:refs/heads/preview"]));
        assert_eq!(simple, Err(Refspecs));
        // Plusieurs règles, forçage, motif, Gerrit, source sans destination : refusés.
        for refused in [
            specs(&["refs/heads/main:refs/heads/preview", "refs/heads/dev:refs/heads/dev"]),
            specs(&["+refs/heads/main:refs/heads/preview"]),
            specs(&["refs/heads/*:refs/heads/x/*"]),
            specs(&["HEAD:refs/for/main"]),
            specs(&["refs/heads/main"]),
            specs(&[""]),
        ] {
            assert_eq!(dest("refs/heads/preview", &refused), Err(Refspecs), "{refused:?}");
        }
        // Résolution par git sans règle visible : incohérent, refusé.
        assert_eq!(dest("refs/heads/preview", &[]), Err(Refspecs));
        // Règle visible mais résolue autrement par git : refusé.
        assert_eq!(dest("refs/heads/other", &specs(&["refs/heads/main:refs/heads/preview"])), Err(Refspecs));
    }

    #[test]
    fn push_with_configured_refspecs_by_fake_git() {
        // `main:refs/heads/preview` : refus motivé, aucun push vers `refs/heads/main`.
        let git = FakeGit::new(FakeRepo {
            push_refspecs: vec![("origin".into(), "main:refs/heads/preview".into())],
            ..FakeRepo::tracking()
        });
        let PushProbe::Blocked(text) = probe_of(&git) else { panic!("refus attendu") };
        assert_eq!(text, refspecs_text("origin"));
        assert!(text.contains("remote.origin.push") && !text.contains("example.invalid"), "{text}");
        assert!(!block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert!(git.effects().is_empty());
        // Règle complète : la destination de git, explicitement.
        let git = FakeGit::new(FakeRepo {
            push_refspecs: vec![("origin".into(), "refs/heads/main:refs/heads/preview".into())],
            ..FakeRepo::tracking()
        });
        assert!(block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/preview")]);
        // Règle ajoutée entre la confirmation et l'envoi : refusé.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().push_refspecs.push(("origin".into(), "refs/heads/main:refs/heads/preview".into()));
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
        // Publication : le distant à règles n'est pas proposé, et c'est dit.
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            remotes: vec![("origin".into(), "o".into()), ("fork".into(), "f".into())],
            push_refspecs: vec![("origin".into(), "HEAD:refs/for/main".into())],
            ..FakeRepo::tracking()
        });
        let PushProbe::Publish { choices, skipped } = probe_of(&git) else { panic!() };
        assert_eq!(choices.iter().map(|c| c.remote.as_str()).collect::<Vec<_>>(), vec!["fork"]);
        assert_eq!(skipped, vec!["origin".to_string()]);
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            push_refspecs: vec![("origin".into(), "HEAD:refs/for/main".into())],
            ..FakeRepo::tracking()
        });
        assert_eq!(probe_of(&git), PushProbe::Blocked(refspecs_text("origin")));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert_eq!(
                refspecs_text("origin"),
                "Le distant « origin » a des règles de push (remote.origin.push) qu'Inser ne peut pas suivre exactement. Poussez depuis un terminal. Rien n'a été poussé."
            );
        });
    }

    #[test]
    fn push_default_matching_is_refused() {
        let git = FakeGit::new(FakeRepo { push_default: Some("matching".into()), ..FakeRepo::tracking() });
        assert_eq!(probe_of(&git), PushProbe::Blocked(matching_text()));
        let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
        assert!(!out.ok && out.text.contains("matching"), "{}", out.text);
        assert!(git.effects().is_empty());
        // Passé à `matching` après la confirmation : refusé aussi.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().push_default = Some("matching".into());
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
        // La publication (sans amont) ne dépend pas de `push.default` : intacte.
        let git = FakeGit::new(FakeRepo { upstream: None, push_default: Some("matching".into()), ..FakeRepo::tracking() });
        assert!(matches!(probe_of(&git), PushProbe::Publish { .. }));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert!(matching_text().starts_with("push.default vaut « matching »"));
        });
    }

    #[test]
    fn push_without_upstream_never_picks_a_remote() {
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            remotes: vec![("origin".into(), "o".into()), ("fork".into(), "f".into())],
            ..FakeRepo::tracking()
        });
        let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
        assert!(!out.ok);
        assert_eq!(out.text, "The branch “main” has no upstream. Choose the remote to publish it on. Nothing was pushed.");
        assert!(git.effects().is_empty());
        // Choix explicite : publié là (le commit confirmé), puis suivi explicitement.
        let PushProbe::Publish { choices: targets, .. } = probe_of(&git) else { panic!() };
        let fork = targets.iter().find(|t| t.remote == "fork").unwrap();
        let out = block(push_to(git.as_ref(), Path::new("/r"), fork, true)).unwrap();
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text, "pushed\nBranch “main” now tracks “fork”.");
        assert_eq!(
            git.effects(),
            vec![
                pushed("fork", "c1c1c1c1:refs/heads/main"),
                // `.merge` d'abord : seul, git l'ignore.
                vec!["config", "branch.main.merge", "refs/heads/main"],
                vec!["config", "branch.main.remote", "fork"],
            ]
        );
        assert_eq!(git.repo.lock().unwrap().upstream, Some(("fork".into(), "refs/heads/main".into())));
        // Suivie désormais : plus de publication, le push va vers son amont.
        assert!(matches!(probe_of(&git), PushProbe::Upstream(t) if t.remote == "fork"));
    }

    #[test]
    fn publish_reports_an_upstream_that_could_not_be_set() {
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        git.on_call(|args, repo| {
            if args[0] == "config" && args.len() == 3 && !args[1].starts_with('-') {
                // Réglage refusé (le faux git n'accepte que la branche courante).
                repo.head = Some("autre".into());
            }
        });
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert!(!out.ok);
        assert!(out.text.starts_with("pushed\nPushed, but the upstream of “main” could not be set"), "{}", out.text);
        assert!(out.text.ends_with("Publish again to retry."), "{}", out.text);
        // Le réglage s'arrête au premier échec ; le garde coupe aussi avant lui.
        assert_eq!(git.effects().len(), 2);
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let once = || if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 { Ok(()) } else { Err(BackendError::Other("closed".into())) };
        let out = block(push_to_guarded(git.as_ref(), Path::new("/r"), &choices[0], true, &once)).unwrap();
        assert!(!out.ok && out.text.contains("closed"), "{}", out.text);
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")]);
    }

    /// Publication longue : la branche et son suivi sont relus après le push, avant
    /// d'écrire l'amont.
    #[test]
    fn publish_revalidates_tracking_after_the_push() {
        type Change = fn(&mut FakeRepo);
        let left = "pushed\nThe upstream of “main” was left unchanged: the branch or its tracking changed during the push.";
        let changes: [(&str, Change); 3] = [
            // Un autre client a réglé un amont pendant le push.
            ("amont réglé ailleurs", |r| r.upstream = Some(("fork".into(), "refs/heads/main".into()))),
            // Branche supprimée puis recréée sur un commit sans rapport.
            ("recréée ailleurs", |r| r.oid = Some("e5e5e5e5".into())),
            // Branche supprimée.
            ("supprimée", |r| r.oid = None),
        ];
        for (what, change) in changes {
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
            git.on_call(move |args, repo| {
                if args[0] == "push" {
                    change(repo);
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            // Le push a réussi : c'est dit, et l'amont n'est pas touché.
            assert!(out.ok, "{what} : {}", out.text);
            assert_eq!(out.text, left, "{what}");
            assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")], "{what}");
        }
        // Commit ajouté pendant le push (descendant du commit poussé) : l'amont est réglé.
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            ancestors: vec![("c1c1c1c1".into(), "d4d4d4d4".into())],
            ..FakeRepo::tracking()
        });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        git.on_call(|args, repo| {
            if args[0] == "push" {
                repo.oid = Some("d4d4d4d4".into());
            }
        });
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert!(out.ok && out.text.ends_with("now tracks “origin”."), "{}", out.text);
        assert_eq!(git.effects().len(), 3);
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
            git.on_call(|args, repo| {
                if args[0] == "push" {
                    repo.upstream = Some(("origin".into(), "refs/heads/dev".into()));
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(out.text.ends_with("L'amont de « main » n'a pas été modifié : la branche ou son suivi a changé pendant le push."), "{}", out.text);
        });
    }

    /// Publication interrompue entre les deux réglages du suivi : le réessai pousse le même
    /// commit (sans effet sur le distant) puis n'écrit que la moitié manquante.
    #[test]
    fn interrupted_upstream_configuration_is_completed_on_retry() {
        let tracks = "pushed\nBranch “main” now tracks “origin”.";
        // Écriture de `.remote` refusée (configuration verrouillée).
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            fail_config: vec!["branch.main.remote".into()],
            ..FakeRepo::tracking()
        });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert!(!out.ok && out.text.ends_with("Publish again to retry."), "{}", out.text);
        assert!(out.text.contains("could not lock config file"), "{}", out.text);
        // Seul `.merge` est resté : git l'ignore, la branche reste à publier.
        assert_eq!(git.repo.lock().unwrap().upstream, Some((String::new(), "refs/heads/main".into())));
        let PushProbe::Publish { choices: again, .. } = probe_of(&git) else { panic!("publication attendue") };
        assert_eq!(again, choices);
        git.repo.lock().unwrap().fail_config.clear();
        git.calls.lock().unwrap().clear();
        let out = block(push_to(git.as_ref(), Path::new("/r"), &again[0], true)).unwrap();
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text, tracks);
        assert_eq!(
            git.effects(),
            vec![pushed("origin", "c1c1c1c1:refs/heads/main"), vec!["config", "branch.main.remote", "origin"]]
        );
        assert!(matches!(probe_of(&git), PushProbe::Upstream(t) if t.remote == "origin" && t.remote_ref == "refs/heads/main"));
        // Troisième publication : refusée, l'amont est réglé.
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &again[0], true)).is_err());

        // Garde refusé entre les deux écritures (machine fermée), puis réessai.
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let twice = || if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 { Ok(()) } else { Err(BackendError::Other("closed".into())) };
        let out = block(push_to_guarded(git.as_ref(), Path::new("/r"), &choices[0], true, &twice)).unwrap();
        assert!(!out.ok && out.text.contains("closed"), "{}", out.text);
        assert_eq!(
            git.effects(),
            vec![pushed("origin", "c1c1c1c1:refs/heads/main"), vec!["config", "branch.main.merge", "refs/heads/main"]]
        );
        git.calls.lock().unwrap().clear();
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert_eq!(out.text, tracks);
        assert_eq!(git.effects()[1..], [vec!["config", "branch.main.remote", "origin"]]);

        // `.remote` seul (laissé par une version précédente) vers le distant choisi : complété.
        let git = FakeGit::new(FakeRepo { upstream: Some(("origin".into(), String::new())), ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("publication attendue") };
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert_eq!(out.text, tracks);
        assert_eq!(
            git.effects(),
            vec![pushed("origin", "c1c1c1c1:refs/heads/main"), vec!["config", "branch.main.merge", "refs/heads/main"]]
        );
    }

    // Un autre client règle l'amont entre les deux écritures. La seconde ne doit pas
    // remplacer son distant ni l'associer à notre branche par erreur.
    #[test]
    fn publish_respects_tracking_changed_between_writes() {
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        let mut after_merge = false;
        git.on_call(move |args, repo| {
            if after_merge {
                repo.upstream = Some(("fork".into(), "refs/heads/dev".into()));
            }
            after_merge = args[0] == "config" && args.len() == 3 && args[1] == "branch.main.merge";
        });
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert_eq!(git.repo.lock().unwrap().upstream, Some(("fork".into(), "refs/heads/dev".into())));
        assert!(!out.ok && out.text.contains("Pushed") && out.text.contains("branch.main.merge"), "{}", out.text);
        assert_eq!(
            git.effects(),
            vec![pushed("origin", "c1c1c1c1:refs/heads/main"), vec!["config", "branch.main.merge", "refs/heads/main"]]
        );
    }

    // Un autre client a terminé le suivi. Aucune clé à réécrire, mais une adresse qui
    // a changé ne doit pas être présentée comme celle du dépôt qui vient de recevoir le push.
    #[test]
    fn publish_verifies_the_remote_even_when_tracking_was_completed_elsewhere() {
        for during_push in [false, true] {
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
            let mut after_merge = false;
            git.on_call(move |args, repo| {
                if during_push && args[0] == "push" {
                    repo.upstream = Some(("origin".into(), "refs/heads/main".into()));
                    repo.remotes.clear();
                } else if after_merge {
                    repo.upstream = Some(("origin".into(), "refs/heads/main".into()));
                }
                after_merge = args[0] == "config" && args.len() == 3 && args[1] == "branch.main.merge";
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(out.ok, "{}", out.text);
            assert_eq!(out.text.contains("now tracks"), !during_push);
            assert_eq!(out.text.contains("was removed"), during_push);
            assert_eq!(git.effects().len(), if during_push { 1 } else { 2 });
            assert_eq!(git.count(&["push"]), 1);
        }
    }

    /// Distant supprimé, réorienté ou illisible pendant la publication : l'adresse est
    /// relue avant chaque clé du suivi, qui n'est jamais réglé vers une autre destination.
    /// Le push n'est jamais rejoué.
    #[test]
    fn publish_revalidates_the_remote_before_each_tracking_key() {
        type Change = fn(&mut FakeRepo);
        let changes: [(&str, Change); 4] = [
            ("supprimé", |r| r.remotes.clear()),
            ("réorienté", |r| r.remotes = vec![("origin".into(), "git@example.invalid:autre/r.git".into())]),
            ("plusieurs adresses", |r| {
                r.remotes = vec![("origin".into(), "git@example.invalid:o/r.git\ngit@example.invalid:b/r.git".into())]
            }),
            ("illisible", |r| r.failing.push("get-url".into())),
        ];
        let left = "pushed\nThe upstream of “main” was left unchanged: the remote “origin” was removed, became unreadable or now points elsewhere since the push.";
        let partial = "pushed\nPushed, but the upstream of “main” is only partly set: branch.main.merge was written, branch.main.remote was not, because the remote “origin” was removed, became unreadable or now points elsewhere. Check the remote before publishing again.";
        for (what, change) in changes {
            // Pendant l'envoi : aucune clé écrite, l'envoi réussi est dit.
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{what}") };
            git.on_call(move |args, repo| {
                if args[0] == "push" {
                    change(repo);
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(out.ok, "{what} : {}", out.text);
            assert_eq!(out.text, left, "{what}");
            assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")], "{what}");
            assert_eq!(git.repo.lock().unwrap().upstream, None, "{what}");

            // Entre les deux clés : `.merge` seul (ignoré par git), état partiel signalé.
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{what}") };
            git.on_call(move |args, repo| {
                if args[0] == "config" && args.len() == 3 && args[1] == "branch.main.merge" {
                    change(repo);
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(!out.ok, "{what} : {}", out.text);
            assert_eq!(out.text, partial, "{what}");
            assert_eq!(
                git.effects(),
                vec![pushed("origin", "c1c1c1c1:refs/heads/main"), vec!["config", "branch.main.merge", "refs/heads/main"]],
                "{what}"
            );
            assert_eq!(git.count(&["push"]), 1, "{what}");
            assert_eq!(git.repo.lock().unwrap().upstream, Some((String::new(), "refs/heads/main".into())), "{what}");
        }
        // Adresse relue avant chacune des deux clés.
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        let before = git.count(&["remote", "get-url"]);
        let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
        assert!(out.ok && out.text.ends_with("now tracks “origin”."), "{}", out.text);
        // Une relecture avant l'envoi (`push_probe`), puis une par clé.
        assert_eq!(git.count(&["remote", "get-url"]) - before, 3);
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
            git.on_call(|args, repo| {
                if args[0] == "config" && args.len() == 3 && args[1] == "branch.main.merge" {
                    repo.remotes.clear();
                }
            });
            let out = block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap();
            assert!(
                out.text.ends_with("n'est que partiellement réglé : branch.main.merge a été écrit, branch.main.remote ne l'a pas été, car le distant « origin » a été supprimé, est illisible ou pointe ailleurs. Vérifiez le distant avant de publier à nouveau."),
                "{}",
                out.text
            );
        });
    }

    /// Un réglage de suivi partiel qui ne correspond pas à la cible confirmée (choix de
    /// l'utilisateur, autre client) n'est jamais complété ni écrasé.
    #[test]
    fn partial_tracking_for_another_target_is_preserved() {
        let left = "pushed\nThe upstream of “main” was left unchanged: the branch or its tracking changed during the push.";
        let two = vec![("origin".to_string(), "o".to_string()), ("fork".to_string(), "f".to_string())];
        let cases: [(&str, FakeRepo); 3] = [
            ("autre distant", FakeRepo { upstream: Some(("fork".into(), String::new())), remotes: two.clone(), ..FakeRepo::tracking() }),
            ("autre branche distante", FakeRepo { upstream: Some((String::new(), "refs/heads/dev".into())), ..FakeRepo::tracking() }),
            (
                "plusieurs valeurs",
                FakeRepo {
                    upstream: Some((String::new(), "refs/heads/main".into())),
                    config: vec![("branch.main.merge".into(), "refs/heads/main".into())],
                    ..FakeRepo::tracking()
                },
            ),
        ];
        for (what, repo) in cases {
            let before = (repo.upstream.clone(), repo.config.clone());
            let git = FakeGit::new(repo);
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{what}") };
            let origin = choices.iter().find(|c| c.remote == "origin").unwrap();
            let out = block(push_to(git.as_ref(), Path::new("/r"), origin, true)).unwrap();
            assert!(out.ok, "{what} : {}", out.text);
            assert_eq!(out.text, left, "{what}");
            assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")], "{what}");
            let repo = git.repo.lock().unwrap();
            assert_eq!((repo.upstream.clone(), repo.config.clone()), before, "{what}");
        }
    }

    /// Amont configuré hors des règles `remote.<nom>.fetch` (clone `--single-branch`) : git
    /// laisse `%(upstream)` vide, mais pousse vers `branch.<b>.merge`. Jamais pris pour une
    /// branche à publier.
    #[test]
    fn unmapped_upstream_is_not_offered_for_publication() {
        let git = FakeGit::new(FakeRepo { unmapped: true, ..FakeRepo::tracking() });
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!("amont attendu") };
        assert_eq!((t.remote.as_str(), t.remote_ref.as_str()), ("origin", "refs/heads/main"));
        // Ni publication ni réglage du suivi.
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, true)).is_err());
        assert!(git.effects().is_empty());
        let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
        assert!(out.ok && out.text == "pushed", "{}", out.text);
        assert_eq!(git.effects(), vec![pushed("origin", "c1c1c1c1:refs/heads/main")]);

        // Distant de push lu dans la configuration : `branch.<b>.pushRemote`, puis
        // `remote.pushDefault`.
        let two = vec![("origin".to_string(), "o".to_string()), ("fork".to_string(), "f".to_string())];
        let by_branch = FakeRepo { unmapped: true, push_remote: Some("fork".into()), remotes: two.clone(), ..FakeRepo::tracking() };
        let by_default = FakeRepo {
            unmapped: true,
            config: vec![("remote.pushDefault".into(), "fork".into())],
            remotes: two.clone(),
            ..FakeRepo::tracking()
        };
        for repo in [by_branch, by_default] {
            let git = FakeGit::new(repo);
            assert!(matches!(probe_of(&git), PushProbe::Upstream(t) if t.remote == "fork" && t.remote_ref == "refs/heads/main"));
        }
        // `push.default=upstream` : vers `.merge`, même d'un autre nom.
        let git = FakeGit::new(FakeRepo {
            unmapped: true,
            upstream: Some(("origin".into(), "refs/heads/dev".into())),
            push_default: Some("upstream".into()),
            ..FakeRepo::tracking()
        });
        assert!(matches!(probe_of(&git), PushProbe::Upstream(t) if t.remote_ref == "refs/heads/dev"));
        // Sous `simple`, un `.merge` d'un autre nom est refusé, comme par git.
        let git = FakeGit::new(FakeRepo {
            unmapped: true,
            upstream: Some(("origin".into(), "refs/heads/dev".into())),
            ..FakeRepo::tracking()
        });
        assert!(matches!(probe_of(&git), PushProbe::Blocked(t) if t.contains("can't tell where to push")));

        // Règle de push complète, résolue par git (`push:remoteref`) : suivie.
        let git = FakeGit::new(FakeRepo {
            unmapped: true,
            push_refspecs: vec![("origin".into(), "refs/heads/main:refs/heads/preview".into())],
            ..FakeRepo::tracking()
        });
        assert!(matches!(probe_of(&git), PushProbe::Upstream(t) if t.remote_ref == "refs/heads/preview"));

        // Refus motivés, sans effet : plusieurs amonts, règle de push que git ne résout
        // pas, distant disparu.
        let several = FakeRepo {
            unmapped: true,
            config: vec![("branch.main.merge".into(), "refs/heads/other".into())],
            ..FakeRepo::tracking()
        };
        let rules = FakeRepo {
            unmapped: true,
            push_refspecs: vec![("origin".into(), "main:refs/heads/preview".into())],
            ..FakeRepo::tracking()
        };
        let gone = FakeRepo { unmapped: true, upstream: Some(("parti".into(), "refs/heads/main".into())), ..FakeRepo::tracking() };
        let expected = [
            "The branch “main” has several upstreams configured (branch.main.remote / branch.main.merge). Push from a terminal. Nothing was pushed.".to_string(),
            refspecs_text("origin"),
            "Git can't tell where to push “main” (check its upstream and push.default). Nothing was pushed.".to_string(),
        ];
        for (repo, text) in [several, rules, gone].into_iter().zip(expected) {
            let git = FakeGit::new(repo);
            assert_eq!(probe_of(&git), PushProbe::Blocked(text.clone()));
            let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
            assert!(!out.ok && out.text == text, "{}", out.text);
            assert!(git.effects().is_empty());
        }
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(FakeRepo {
                unmapped: true,
                config: vec![("branch.main.merge".into(), "refs/heads/other".into())],
                ..FakeRepo::tracking()
            });
            assert_eq!(
                probe_of(&git),
                PushProbe::Blocked(
                    "La branche « main » a plusieurs amonts configurés (branch.main.remote / branch.main.merge). Poussez depuis un terminal. Rien n'a été poussé.".into()
                )
            );
        });

        // `.merge` changé entre la confirmation et l'envoi : refusé.
        let git = FakeGit::new(FakeRepo { unmapped: true, ..FakeRepo::tracking() });
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().upstream = Some(("origin".into(), "refs/heads/release".into()));
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
    }

    /// Push attendu avec la vérification des commits de sous-modules (`check`).
    fn pushed_checked(remote: &'static str, refspec: &'static str) -> Vec<&'static str> {
        vec!["push", "--no-follow-tags", "--recurse-submodules=check", remote, refspec]
    }

    /// Réglages des sous-modules : jamais de sous-module poussé, mais la garantie que les
    /// commits référencés sont publiés reste vérifiée ; `only` (la branche ne partirait pas)
    /// et les valeurs que git rejette sont refusés avant tout envoi.
    #[test]
    fn push_keeps_submodule_reachability_checks_and_refuses_only() {
        let conf = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let r = "c1c1c1c1:refs/heads/main";
        // (réglages, option attendue) : explicites, implicites, faux, et les deux clés mêlées
        // (la dernière lue l'emporte, comme chez git).
        type Config = Vec<(String, String)>;
        let cases: Vec<(Config, Vec<&str>)> = vec![
            (conf(&[]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "check")]), pushed_checked("origin", r)),
            (conf(&[("push.recurseSubmodules", "on-demand")]), pushed_checked("origin", r)),
            (conf(&[("push.recurseSubmodules", "no")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "False")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "0")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "0x0k")]), pushed("origin", r)),
            (conf(&[("submodule.recurse", "true")]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", "YES")]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", fake::NO_VALUE)]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", "2")]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", "false")]), pushed("origin", r)),
            (conf(&[("submodule.recurse", "")]), pushed("origin", r)),
            (conf(&[("submodule.recurse", "-0")]), pushed("origin", r)),
            // La dernière valeur valide d'une même clé l'emporte.
            (conf(&[("push.recurseSubmodules", "only"), ("push.recurseSubmodules", "no")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "no"), ("push.recurseSubmodules", "on-demand")]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", "true"), ("submodule.recurse", "false")]), pushed("origin", r)),
            // Les deux clés, dans les deux sens : la dernière lue l'emporte.
            (conf(&[("push.recurseSubmodules", "no"), ("submodule.recurse", "true")]), pushed_checked("origin", r)),
            (conf(&[("submodule.recurse", "true"), ("push.recurseSubmodules", "no")]), pushed("origin", r)),
            (conf(&[("submodule.recurse", "false"), ("push.recurseSubmodules", "check")]), pushed_checked("origin", r)),
            (conf(&[("push.recurseSubmodules", "check"), ("submodule.recurse", "false")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "only"), ("submodule.recurse", "false")]), pushed("origin", r)),
            (conf(&[("push.recurseSubmodules", "only"), ("submodule.recurse", "on")]), pushed_checked("origin", r)),
            // Deux occurrences séparées par une valeur de l'autre clé.
            (
                conf(&[("push.recurseSubmodules", "only"), ("submodule.recurse", "true"), ("push.recurseSubmodules", "no")]),
                pushed("origin", r),
            ),
            // Casse de la clé indifférente (`[PUSH] RecurseSubmodules`).
            (conf(&[("submodule.recurse", "true"), ("PUSH.RecurseSubmodules", "no")]), pushed("origin", r)),
        ];
        for (config, expected) in cases {
            let git = FakeGit::new(FakeRepo { config: config.clone(), ..FakeRepo::tracking() });
            let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
            assert!(out.ok, "{config:?} : {}", out.text);
            assert_eq!(git.effects(), vec![expected.clone()], "{config:?}");
            // Publication d'une branche sans amont : même option.
            let git = FakeGit::new(FakeRepo { upstream: None, config: config.clone(), ..FakeRepo::tracking() });
            let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!("{config:?}") };
            assert!(block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap().ok);
            assert_eq!(git.effects()[0], expected, "{config:?}");
        }

        // `only` : git ne pousserait que les sous-modules. Refusé, rien ne part.
        let only = submodules_text("push.recurseSubmodules=only");
        let invalid = submodules_invalid_text;
        let refused: Vec<(Config, String)> = vec![
            (conf(&[("push.recurseSubmodules", "only")]), only.clone()),
            (conf(&[("submodule.recurse", "false"), ("push.recurseSubmodules", "only")]), only.clone()),
            (conf(&[("submodule.recurse", "true"), ("push.recurseSubmodules", "only")]), only.clone()),
            (conf(&[("push.recurseSubmodules", "no"), ("push.recurseSubmodules", "only")]), only.clone()),
            // `push.recurseSubmodules` relu après `submodule.recurse` : sa dernière valeur.
            (
                conf(&[("push.recurseSubmodules", "only"), ("submodule.recurse", "false"), ("push.recurseSubmodules", "only")]),
                only.clone(),
            ),
            (
                conf(&[("push.recurseSubmodules", "no"), ("submodule.recurse", "false"), ("push.recurseSubmodules", "only")]),
                only.clone(),
            ),
            // Valeurs que git rejette : un vrai sans mode (dont la clé sans valeur), casse
            // inexacte, inconnue, booléen illisible même suivi d'une autre entrée.
            (conf(&[("push.recurseSubmodules", "true")]), invalid("push.recurseSubmodules=true")),
            (conf(&[("push.recurseSubmodules", "1")]), invalid("push.recurseSubmodules=1")),
            (conf(&[("push.recurseSubmodules", fake::NO_VALUE)]), invalid("push.recurseSubmodules")),
            (conf(&[("push.recurseSubmodules", "Only")]), invalid("push.recurseSubmodules=Only")),
            (conf(&[("push.recurseSubmodules", "always")]), invalid("push.recurseSubmodules=always")),
            (conf(&[("push.recurseSubmodules", "always"), ("push.recurseSubmodules", "no")]), invalid("push.recurseSubmodules=always")),
            (
                conf(&[("push.recurseSubmodules", "always"), ("submodule.recurse", "false")]),
                invalid("push.recurseSubmodules=always"),
            ),
            (
                conf(&[("submodule.recurse", "false"), ("push.recurseSubmodules", "no"), ("push.recurseSubmodules", "sometimes")]),
                invalid("push.recurseSubmodules=sometimes"),
            ),
            (conf(&[("submodule.recurse", "peut-être")]), invalid("submodule.recurse=peut-être")),
            (
                conf(&[("submodule.recurse", "peut-être"), ("push.recurseSubmodules", "no")]),
                invalid("submodule.recurse=peut-être"),
            ),
            (conf(&[("submodule.recurse", "99999999999")]), invalid("submodule.recurse=99999999999")),
        ];
        for (config, text) in refused {
            let git = FakeGit::new(FakeRepo { config: config.clone(), ..FakeRepo::tracking() });
            assert_eq!(probe_of(&git), PushProbe::Blocked(text.clone()), "{config:?}");
            let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
            assert!(!out.ok && out.text == text, "{config:?} : {}", out.text);
            let git = FakeGit::new(FakeRepo { upstream: None, config: config.clone(), ..FakeRepo::tracking() });
            assert_eq!(probe_of(&git), PushProbe::Blocked(text), "{config:?}");
            assert!(git.effects().is_empty(), "{config:?}");
        }

        // `only` réglé après la confirmation : refusé, rien ne part.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().config = conf(&[("push.recurseSubmodules", "only")]);
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
        // Réglé entre la relecture et l'envoi : refusé par la lecture de l'option, rien ne part.
        // Aussi lorsque seul l'ordre des deux clés change (`only` redevient la dernière lue),
        // ou que la configuration devient illisible.
        let switches: Vec<(Config, Config, String)> = vec![
            (conf(&[]), conf(&[("push.recurseSubmodules", "only")]), only.clone()),
            (
                conf(&[("push.recurseSubmodules", "only"), ("submodule.recurse", "false")]),
                conf(&[("submodule.recurse", "false"), ("push.recurseSubmodules", "only")]),
                only.clone(),
            ),
            (
                conf(&[("push.recurseSubmodules", "no")]),
                conf(&[("push.recurseSubmodules", "no"), ("submodule.recurse", "peut-être")]),
                invalid("submodule.recurse=peut-être"),
            ),
        ];
        for (before, after, text) in switches {
            let git = FakeGit::new(FakeRepo { config: before.clone(), ..FakeRepo::tracking() });
            let PushProbe::Upstream(t) = probe_of(&git) else { panic!("{before:?}") };
            let mut reads = 0;
            git.on_call(move |args, repo| {
                if args.iter().any(|a| a == "--get-regexp") {
                    reads += 1;
                    // Première lecture : celle de la relecture ; la seconde (option) voit le changement.
                    if reads == 2 {
                        repo.config = after.clone();
                    }
                }
            });
            let err = block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string();
            assert_eq!(err, text, "{before:?}");
            assert!(git.effects().is_empty(), "{before:?}");
        }
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        let mut reads = 0;
        git.on_call(move |args, repo| {
            if args.iter().any(|a| a == "--get-regexp") {
                reads += 1;
                if reads == 2 {
                    repo.failing = vec!["config".into()];
                }
            }
        });
        let err = block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string();
        assert_eq!(err, invalid("fatal: bad config line 3 in file .git/config"));
        assert!(git.effects().is_empty());
        // Ordre inversé juste avant l'envoi sans refus : l'option suit la dernière lecture.
        let git = FakeGit::new(FakeRepo {
            config: conf(&[("push.recurseSubmodules", "check"), ("submodule.recurse", "false")]),
            ..FakeRepo::tracking()
        });
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        let mut reads = 0;
        git.on_call(move |args, repo| {
            if args.iter().any(|a| a == "--get-regexp") {
                reads += 1;
                // L'ordre s'inverse : `check` redevient effectif, la vérification est gardée.
                if reads == 2 {
                    repo.config = vec![
                        ("submodule.recurse".into(), "false".into()),
                        ("push.recurseSubmodules".into(), "check".into()),
                    ];
                }
            }
        });
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed_checked("origin", r)]);
        // Une seule lecture des deux clés par décision : sonde, relecture, option.
        assert_eq!(git.count(&["config", "--null", "--get-regexp"]), 3);
        assert_eq!(git.count(&["config", "--bool", "--get", "submodule.recurse"]), 0);

        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert_eq!(
                submodules_text("push.recurseSubmodules=only"),
                "Git est réglé pour ne pousser que les sous-modules (push.recurseSubmodules=only), pas cette branche. Inser ne pousse jamais de sous-module. Poussez depuis un terminal. Rien n'a été poussé."
            );
        });
    }

    /// Booléens et entiers lus comme git (`git_parse_maybe_bool`, `git_parse_int`).
    #[test]
    fn submodule_settings_parse_like_git() {
        for (text, value) in [
            ("0", Some(0)),
            ("-0", Some(0)),
            ("+12", Some(12)),
            (" 7", Some(7)),
            ("010", Some(8)),
            ("0x1F", Some(31)),
            ("0X0", Some(0)),
            ("2k", Some(2048)),
            ("1M", Some(1 << 20)),
            ("1g", Some(1 << 30)),
            ("2g", None),
            ("2147483647", Some(i32::MAX)),
            ("2147483648", None),
            ("-2147483648", Some(i32::MIN)),
            ("-2147483649", None),
            ("-2g", Some(i32::MIN)),
            ("-158456325028528675187087900672g", None),
            ("08", None),
            ("0x", None),
            ("1kb", None),
            ("", None),
            ("-", None),
            ("1 ", None),
        ] {
            assert_eq!(git_int(text), value, "{text:?}");
        }
        assert_eq!(git_bool(None), Some(true));
        assert_eq!(git_bool(Some("On")), Some(true));
        assert_eq!(git_bool(Some("OFF")), Some(false));
        assert_eq!(git_bool(Some("")), Some(false));
        assert_eq!(git_bool(Some("0k")), Some(false));
        assert_eq!(git_bool(Some("-1")), Some(true));
        assert_eq!(git_bool(Some("vrai")), None);
        assert_eq!(push_recurse(Some("on-demand")), Some(Recurse::OnDemand));
        assert_eq!(push_recurse(Some("no")), Some(Recurse::Off));
        assert_eq!(push_recurse(Some("yes")), None);
        assert_eq!(push_recurse(None), None);
        assert_eq!(push_recurse(Some("CHECK")), None);

        // Sortie `--null --get-regexp` : `clé\nvaleur\0`, `clé\0` sans valeur, valeur vide ou
        // sur plusieurs lignes.
        let entries = config_entries(b"push.recursesubmodules\nonly\0submodule.recurse\0submodule.recurse\n\0push.recursesubmodules\na\nb\0");
        assert_eq!(
            entries,
            vec![
                ("push.recursesubmodules".to_string(), Some("only".to_string())),
                ("submodule.recurse".to_string(), None),
                ("submodule.recurse".to_string(), Some(String::new())),
                ("push.recursesubmodules".to_string(), Some("a\nb".to_string())),
            ]
        );
        assert_eq!(config_entries(b""), vec![]);
        // Dernière lue : `push.recurseSubmodules`, qui vaut sa dernière valeur, illisible ici.
        assert_eq!(effective_recurse(&entries), Err(submodules_invalid_text("push.recurseSubmodules=a\nb")));
        assert_eq!(effective_recurse(&entries[..3]), Ok(Some((Recurse::Off, "submodule.recurse=".to_string()))));
        assert_eq!(effective_recurse(&entries[..2]), Ok(Some((Recurse::OnDemand, "submodule.recurse".to_string()))));
        assert_eq!(effective_recurse(&entries[..1]), Ok(Some((Recurse::Only, "push.recurseSubmodules=only".to_string()))));
        assert_eq!(effective_recurse(&[]), Ok(None));
    }

    /// Le vrai git rend les deux clés dans son ordre de lecture, en minuscules, et la clé
    /// sans valeur ; la dernière lue décide. Configuration d'un dépôt jetable, aucun push.
    #[tokio::test]
    async fn submodule_settings_follow_real_git_order() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("work");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        let config = repo.join(".git").join("config");
        let base = fs::read_to_string(&config).unwrap();
        let write = |extra: &str| fs::write(&config, format!("{base}{extra}")).unwrap();
        // La configuration du dépôt est lue en dernier : ses entrées décident.
        write("[PUSH]\n\tRecurseSubmodules = only\n[submodule]\n\trecurse\n");
        assert_eq!(submodules_option(&LocalBackend, &repo).await.unwrap(), Ok("--recurse-submodules=check"));
        write("[submodule]\n\trecurse = false\n[push]\n\trecurseSubmodules = only\n");
        assert_eq!(
            submodules_option(&LocalBackend, &repo).await.unwrap(),
            Err(submodules_text("push.recurseSubmodules=only"))
        );
        write("[push]\n\trecurseSubmodules = only\n[submodule]\n\trecurse = false\n");
        assert_eq!(submodules_option(&LocalBackend, &repo).await.unwrap(), Ok("--no-recurse-submodules"));
        write("[push]\n\trecurseSubmodules = check\n\trecurseSubmodules = \"a\\nb\"\n");
        assert_eq!(
            submodules_option(&LocalBackend, &repo).await.unwrap(),
            Err(submodules_invalid_text("push.recurseSubmodules=a\nb"))
        );
        write("[submodule]\n\trecurse = peut-être\n[push]\n\trecurseSubmodules = no\n");
        assert_eq!(
            submodules_option(&LocalBackend, &repo).await.unwrap(),
            Err(submodules_invalid_text("submodule.recurse=peut-être"))
        );
        // Fichier illisible : refusé avec le message de git.
        write("[push\n");
        assert!(submodules_option(&LocalBackend, &repo).await.unwrap().is_err());
    }

    /// Seule la branche confirmée part : ni étiquette suivie (`push.followTags`), ni
    /// sous-module (`push.recurseSubmodules`, `submodule.recurse`), ni miroir forcé.
    /// La vérification des sous-modules demandée (`check`, `on-demand`) est gardée.
    #[test]
    fn push_never_sends_implicit_tags_submodules_or_mirrors() {
        let implicit = vec![
            ("push.followTags".to_string(), "true".to_string()),
            ("submodule.recurse".to_string(), "true".to_string()),
            ("push.recurseSubmodules".to_string(), "on-demand".to_string()),
        ];
        let git = FakeGit::new(FakeRepo { config: implicit.clone(), ..FakeRepo::tracking() });
        assert!(block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed_checked("origin", "c1c1c1c1:refs/heads/main")]);
        // Publication : de même.
        let git = FakeGit::new(FakeRepo { upstream: None, config: implicit, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices, .. } = probe_of(&git) else { panic!() };
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &choices[0], true)).unwrap().ok);
        assert_eq!(git.effects()[0], pushed_checked("origin", "c1c1c1c1:refs/heads/main"));
        // La vérification `check` choisie par l'utilisateur est gardée : elle ne pousse rien.
        let git = FakeGit::new(FakeRepo {
            config: vec![("push.recurseSubmodules".into(), "check".into())],
            ..FakeRepo::tracking()
        });
        assert!(block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert_eq!(git.effects(), vec![pushed_checked("origin", "c1c1c1c1:refs/heads/main")]);

        // Distant en miroir : git forcerait le push. Refusé, motif affiché.
        let mirror = || vec![("remote.origin.mirror".to_string(), "yes".to_string())];
        let git = FakeGit::new(FakeRepo { config: mirror(), ..FakeRepo::tracking() });
        assert_eq!(probe_of(&git), PushProbe::Blocked(mirror_text("origin")));
        assert!(!block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
        assert!(git.effects().is_empty());
        // Miroir réglé après la confirmation : refusé.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().config = mirror();
        assert_eq!(block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string(), CHANGED);
        assert!(git.effects().is_empty());
        // Publication : distant écarté, et c'est dit.
        let git = FakeGit::new(FakeRepo {
            upstream: None,
            remotes: vec![("origin".into(), "o".into()), ("fork".into(), "f".into())],
            config: mirror(),
            ..FakeRepo::tracking()
        });
        let PushProbe::Publish { choices, skipped } = probe_of(&git) else { panic!() };
        assert_eq!(choices.iter().map(|c| c.remote.as_str()).collect::<Vec<_>>(), vec!["fork"]);
        assert_eq!(skipped, vec!["origin".to_string()]);
        let git = FakeGit::new(FakeRepo { upstream: None, config: mirror(), ..FakeRepo::tracking() });
        assert_eq!(probe_of(&git), PushProbe::Blocked(mirror_text("origin")));
        // `false` : push ordinaire ; valeur illisible : l'erreur de git, rien ne part.
        let git = FakeGit::new(FakeRepo { config: vec![("remote.origin.mirror".into(), "false".into())], ..FakeRepo::tracking() });
        assert!(matches!(probe_of(&git), PushProbe::Upstream(_)));
        let git = FakeGit::new(FakeRepo { config: vec![("remote.origin.mirror".into(), "peut-être".into())], ..FakeRepo::tracking() });
        let err = block(push_probe(git.as_ref(), Path::new("/r"))).unwrap_err().to_string();
        assert!(err.contains("bad boolean config value"), "{err}");
        assert!(block(push(git.as_ref(), Path::new("/r"))).is_err());
        assert!(git.effects().is_empty());
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert_eq!(
                mirror_text("origin"),
                "Le distant « origin » est un miroir (remote.origin.mirror) : git forcerait le push. Poussez depuis un terminal. Rien n'a été poussé."
            );
        });
    }

    /// Le vrai git laisse `%(upstream)` vide pour un amont hors des règles de fetch, et pour
    /// un suivi partiel ; la sonde suit la configuration. Aucun push, aucun réseau.
    #[tokio::test]
    async fn push_probe_reads_configured_upstreams_with_real_git() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("work");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["checkout", "-q", "-b", "main"]).await;
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "a"]).await;
        // Adresse jamais contactée : rien n'est poussé ni récupéré.
        let remote = dir.path().join("absent.git");
        git(&repo, &["remote", "add", "origin", &remote.to_string_lossy()]).await;
        git(&repo, &["config", "--replace-all", "remote.origin.fetch", "+refs/heads/other:refs/remotes/origin/other"]).await;
        git(&repo, &["config", "branch.main.remote", "origin"]).await;
        git(&repo, &["config", "branch.main.merge", "refs/heads/main"]).await;
        // Indépendant d'un `push.default` global de la machine.
        git(&repo, &["config", "push.default", "simple"]).await;
        // Champs `%(upstream)`, `%(upstream:remotename)` et `%(upstream:remoteref)` de main.
        async fn upstream_fields(repo: &Path) -> Vec<String> {
            let refs = run_ok(&LocalBackend, request(repo, &["for-each-ref", BRANCH_FORMAT, "refs/heads/main"])).await.unwrap().stdout_text();
            let fields: Vec<String> = refs.trim_end().split('\0').map(String::from).collect();
            assert_eq!(fields.len(), BRANCH_FIELDS, "{refs:?}");
            fields[2..5].to_vec()
        }
        // Reproduction : `%(upstream)` et `%(upstream:*)` vides.
        assert!(upstream_fields(&repo).await.iter().all(String::is_empty));
        let PushProbe::Upstream(t) = push_probe(&LocalBackend, &repo).await.unwrap() else { panic!("amont attendu") };
        assert_eq!((t.remote.as_str(), t.remote_ref.as_str()), ("origin", "refs/heads/main"));
        // Miroir : refusé.
        git(&repo, &["config", "remote.origin.mirror", "true"]).await;
        assert_eq!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Blocked(mirror_text("origin")));
        git(&repo, &["config", "--unset", "remote.origin.mirror"]).await;
        // Plusieurs `.merge` : refusé.
        git(&repo, &["config", "--add", "branch.main.merge", "refs/heads/other"]).await;
        assert!(matches!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Blocked(t) if t.contains("several upstreams")));
        // Suivi partiel (`.remote` seul, puis `.merge` seul) : à publier, comme pour git.
        git(&repo, &["config", "--unset-all", "branch.main.merge"]).await;
        assert!(matches!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Publish { .. }));
        git(&repo, &["config", "--unset", "branch.main.remote"]).await;
        git(&repo, &["config", "branch.main.merge", "refs/heads/main"]).await;
        assert!(upstream_fields(&repo).await.iter().all(String::is_empty));
        assert!(matches!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Publish { .. }));
        // Règle de fetch rétablie : l'amont est de nouveau résolu par git.
        git(&repo, &["config", "branch.main.remote", "origin"]).await;
        git(&repo, &["config", "--replace-all", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"]).await;
        assert_eq!(upstream_fields(&repo).await[0], "refs/remotes/origin/main");
        assert!(matches!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Upstream(t) if t.remote_ref == "refs/heads/main"));
        git(&repo, &["config", "--add", "branch.main.merge", "refs/heads/another"]).await;
        // Git expose toujours le premier. Aucune destination n'est proposée.
        assert_eq!(upstream_fields(&repo).await[0], "refs/remotes/origin/main");
        assert!(matches!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Blocked(t) if t.contains("several upstreams")));
    }

    /// Le garde est consulté avant chaque paquet de chemins, pas une fois par groupe.
    #[test]
    fn discard_checks_the_guard_before_each_batch() {
        // Assez de chemins longs pour trois paquets de `checkout`.
        let long: Vec<String> = (0..3).map(|i| format!("{i}{}", "x".repeat(MAX_ARGS_LEN - 10))).collect();
        let tracked: Vec<(&str, &str)> = long.iter().map(|p| (".M", p.as_str())).collect();
        let git = FakeGit::new(FakeRepo { status: fake_status(&tracked, &["n.tmp"]), ..FakeRepo::tracking() });
        let mut paths: Vec<&str> = long.iter().map(String::as_str).collect();
        paths.push("n.tmp");
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &paths))).unwrap();
        assert_eq!(chunks(&long).len(), 3);
        // La machine est remplacée pendant le premier paquet.
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let guard = || {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(BackendError::Other("SSH connection reopened".into()))
            }
        };
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &guard)).unwrap_err().to_string();
        assert!(err.contains("reopened"), "{err}");
        let effects = git.effects();
        assert_eq!(effects.len(), 1, "un seul paquet parti");
        assert_eq!(effects[0][..3], ["checkout", "-q", "--"]);
        assert_eq!(effects[0][3], long[0]);
        // Sans incident : un garde par paquet (3 `checkout`, 1 `clean`).
        let git = FakeGit::new(FakeRepo { status: fake_status(&tracked, &["n.tmp"]), ..FakeRepo::tracking() });
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &paths))).unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let count = || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &count)).unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);
        assert_eq!(git.effects().len(), 4);
    }

    /// Version de l'index retenue : des parties indexées autrement sous le même code
    /// (`MM`), contenu de la copie identique, annulent l'abandon.
    #[test]
    fn discard_plan_compares_the_index_version() {
        let record = |index_oid: &str, index_mode: &str| {
            let mut status = b"# branch.oid c1\0# branch.head main\0".to_vec();
            status.extend(fake::tracked_record("MM", index_mode, "100644", index_oid, "a.txt").into_bytes());
            status
        };
        for (what, oid, mode) in [("autres parties indexées", "i2", "100644"), ("mode indexé changé", "i1", "100755")] {
            let git = FakeGit::new(FakeRepo { status: record("i1", "100644"), ..FakeRepo::tracking() });
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt"]))).unwrap();
            git.repo.lock().unwrap().status = record(oid, mode);
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed"), "{what} : {err}");
            assert!(git.effects().is_empty(), "{what}");
        }
        // Même version : abandonné (la copie revient à cette version de l'index).
        let git = FakeGit::new(FakeRepo { status: record("i1", "100644"), ..FakeRepo::tracking() });
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt"]))).unwrap();
        block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap();
        assert_eq!(git.effects(), vec![vec!["checkout", "-q", "--", "a.txt"]]);
    }

    /// Liens symboliques : leur texte est retenu, jamais leur cible ; un lien non suivi vers
    /// un dossier et un sous-module sont refusés, motif affiché.
    #[test]
    fn discard_fingerprints_symlinks_without_following_them() {
        let with_link = |text: &str| {
            let mut status = b"# branch.oid c1\0# branch.head main\0".to_vec();
            status.extend(fake::tracked_record(".M", "120000", "120000", "h2", "lien").into_bytes());
            status.extend(b"? nouveau-lien\0? casse\0");
            FakeRepo {
                status,
                links: vec![("lien".into(), text.into()), ("nouveau-lien".into(), "f".into()), ("casse".into(), "nulle-part".into())],
                ..FakeRepo::tracking()
            }
        };
        let all = ["lien", "nouveau-lien", "casse"];
        let git = FakeGit::new(with_link("dossier"));
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &all))).unwrap();
        // `hash-object` suivrait le lien (et échouerait sur le lien cassé) : jamais appelé.
        assert!(git.calls.lock().unwrap().iter().all(|c| c[0] != "hash-object"));
        block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap();
        assert_eq!(git.effects(), vec![vec!["checkout", "-q", "--", "lien"], vec!["clean", "-f", "-q", "--", "nouveau-lien", "casse"]]);
        // Lien redirigé (même contenu au bout, autre texte), ou fichier devenu lien : annulé.
        type Change = fn(&mut FakeRepo);
        let changes: [(&str, Change); 2] = [
            ("lien suivi redirigé", |r| r.links[0].1 = "autre-dossier".into()),
            ("lien non suivi redirigé", |r| r.links[1].1 = "g".into()),
        ];
        for (what, change) in changes {
            let git = FakeGit::new(with_link("dossier"));
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &all))).unwrap();
            change(&mut git.repo.lock().unwrap());
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed"), "{what} : {err}");
            assert!(git.effects().is_empty(), "{what}");
        }
        let git = FakeGit::new(FakeRepo { status: fake_status(&[], &["n.tmp"]), ..FakeRepo::tracking() });
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["n.tmp"]))).unwrap();
        git.repo.lock().unwrap().links.push(("n.tmp".into(), "v1".into()));
        assert!(block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).is_err());
        assert!(git.effects().is_empty());
        // Lien non suivi vers un dossier, sous-module : refus avant toute confirmation.
        let mut status = fake_status(&[], &["vers-dossier"]);
        status.extend(b"1 .M S.M. 160000 160000 160000 h1 h2 module\0");
        let git = FakeGit::new(FakeRepo { status, dir_links: vec!["vers-dossier".into()], ..FakeRepo::tracking() });
        for path in ["vers-dossier", "module"] {
            let err = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &[path]))).unwrap_err().to_string();
            assert!(err.contains("can't be discarded from Inser"), "{path} : {err}");
        }
        assert!(git.effects().is_empty());
        crate::i18n::with_language(crate::i18n::Language::French, || {
            assert_eq!(
                unsupported_error("x").to_string(),
                "« x » ne peut pas être abandonné depuis Inser (il a changé, ou c'est un lien symbolique vers un dossier, un sous-module ou un fichier spécial). Rien n'a été modifié."
            );
        });
    }

    /// Liens symboliques par le vrai git : un lien cassé ou vers un dossier s'abandonne,
    /// la cible n'est jamais touchée, un lien redirigé vers un contenu identique est vu.
    #[cfg(unix)]
    #[tokio::test]
    async fn discard_symlinks_with_real_git() {
        use std::os::unix::fs::symlink;
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join("dossier")).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        fs::write(repo.join("f"), "same\n").unwrap();
        fs::write(repo.join("g"), "same\n").unwrap();
        fs::write(repo.join("dossier").join("precieux"), "garder\n").unwrap();
        symlink("f", repo.join("lien")).unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        // Lien suivi redirigé vers un dossier, liens non suivis cassé et vers un fichier.
        fs::remove_file(repo.join("lien")).unwrap();
        symlink("dossier", repo.join("lien")).unwrap();
        symlink("nulle-part", repo.join("casse")).unwrap();
        symlink("f", repo.join("vers-f")).unwrap();
        symlink("dossier", repo.join("vers-dossier")).unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let entry = |p: &str| find(&shown, p).entry.clone();

        // Lien redirigé vers un fichier au contenu identique : vu, rien n'est supprimé.
        let plan = discard_plan(&LocalBackend, &repo, vec![entry("vers-f")]).await.unwrap();
        fs::remove_file(repo.join("vers-f")).unwrap();
        symlink("g", repo.join("vers-f")).unwrap();
        let err = discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap_err().to_string();
        assert!(err.contains("changed since you confirmed"), "{err}");
        assert_eq!(fs::read_link(repo.join("vers-f")).unwrap(), Path::new("g"));

        // Lien non suivi vers un dossier : refusé avant confirmation, dossier intact.
        let err = discard_plan(&LocalBackend, &repo, vec![entry("vers-dossier")]).await.unwrap_err().to_string();
        assert!(err.contains("can't be discarded from Inser"), "{err}");

        // Lien suivi vers un dossier et lien cassé : abandonnés, la cible reste.
        let plan = discard_plan(&LocalBackend, &repo, vec![entry("lien"), entry("casse")]).await.unwrap();
        discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap();
        assert_eq!(fs::read_link(repo.join("lien")).unwrap(), Path::new("f"));
        assert!(fs::symlink_metadata(repo.join("casse")).is_err());
        assert_eq!(fs::read_to_string(repo.join("dossier").join("precieux")).unwrap(), "garder\n");
        assert!(fs::symlink_metadata(repo.join("vers-dossier")).is_ok());
    }

    /// Index modifié par le vrai git entre la préparation et l'exécution, copie identique.
    #[tokio::test]
    async fn discard_index_version_with_real_git() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        fs::write(repo.join("a.txt"), "1\n2\n3\n").unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        // Partiellement indexé : `MM`.
        fs::write(repo.join("a.txt"), "1\n2 indexé\n3\n").unwrap();
        stage(&LocalBackend, &repo, &["a.txt".into()]).await.unwrap();
        fs::write(repo.join("a.txt"), "1\n2 indexé\n3 copie\n").unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let plan = discard_plan(&LocalBackend, &repo, vec![find(&shown, "a.txt").entry.clone()]).await.unwrap();
        // Un autre client indexe autre chose, puis remet la copie à l'identique : toujours `MM`.
        fs::write(repo.join("a.txt"), "1 autre\n2 indexé\n3\n").unwrap();
        stage(&LocalBackend, &repo, &["a.txt".into()]).await.unwrap();
        fs::write(repo.join("a.txt"), "1\n2 indexé\n3 copie\n").unwrap();
        let now = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(find(&now, "a.txt").entry, find(&shown, "a.txt").entry);
        let err = discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap_err().to_string();
        assert!(err.contains("changed since you confirmed"), "{err}");
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "1\n2 indexé\n3 copie\n");
    }

    /// `remote.<nom>.push` par le vrai git : `main:…` laisse `push:remoteref` vide ; la
    /// sonde refuse au lieu de pousser vers `refs/heads/main`. Aucun push.
    #[tokio::test]
    async fn push_probe_refuses_short_refspecs_with_real_git() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("work");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["checkout", "-q", "-b", "main"]).await;
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "a"]).await;
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &remote.to_string_lossy()]).await;
        git(&repo, &["remote", "add", "origin", &remote.to_string_lossy()]).await;
        git(&repo, &["fetch", "-q", "origin"]).await;
        git(&repo, &["branch", "-q", "--set-upstream-to=origin/main"]).await;
        git(&repo, &["config", "--add", "remote.origin.push", "main:refs/heads/preview"]).await;
        assert_eq!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Blocked(refspecs_text("origin")));
        // Règle complète : suivie.
        git(&repo, &["config", "--replace-all", "remote.origin.push", "refs/heads/main:refs/heads/preview"]).await;
        let PushProbe::Upstream(t) = push_probe(&LocalBackend, &repo).await.unwrap() else { panic!() };
        assert_eq!(t.remote_ref, "refs/heads/preview");
        // `matching` : refusé, même sans règle.
        git(&repo, &["config", "--unset-all", "remote.origin.push"]).await;
        git(&repo, &["config", "push.default", "matching"]).await;
        assert_eq!(push_probe(&LocalBackend, &repo).await.unwrap(), PushProbe::Blocked(matching_text()));
    }

    #[test]
    fn upstream_removed_before_the_call_does_not_fall_back() {
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        // Amont retiré entre la décision et l'appel : ni origin ni premier distant.
        git.repo.lock().unwrap().upstream = None;
        let err = block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string();
        assert_eq!(err, CHANGED);
        assert!(git.effects().is_empty());
        // Et l'appel historique non plus.
        let out = block(push(git.as_ref(), Path::new("/r"))).unwrap();
        assert!(!out.ok);
        assert!(git.effects().is_empty());
    }

    #[test]
    fn push_refused_when_anything_changed() {
        type Change = fn(&mut FakeRepo);
        let changes: [(&str, Change); 8] = [
            ("adresse du distant", |r| r.remotes[0].1 = "git@attaquant.invalid:x.git".into()),
            ("distant retiré", |r| r.remotes.clear()),
            ("pushRemote ajouté", |r| {
                r.push_remote = Some("fork".into());
                r.remotes.push(("fork".into(), "f".into()));
            }),
            ("amont sur un autre distant", |r| {
                r.upstream = Some(("fork".into(), "refs/heads/main".into()));
                r.remotes.push(("fork".into(), "f".into()));
            }),
            ("push.default nothing", |r| r.push_default = Some("nothing".into())),
            ("branche distante changée", |r| r.upstream = Some(("origin".into(), "refs/heads/release".into()))),
            ("branche déplacée", |r| r.oid = Some("c2c2c2c2".into())),
            ("autre branche", |r| r.head = Some("feature".into())),
        ];
        for (what, change) in changes {
            let git = FakeGit::new(FakeRepo::tracking());
            let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
            change(&mut git.repo.lock().unwrap());
            let err = block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string();
            assert_eq!(err, CHANGED, "{what}");
            // L'adresse n'apparaît jamais dans le message.
            assert!(!err.contains("invalid"), "{what}");
            assert!(git.effects().is_empty(), "{what}");
        }
        // Publication : même contrôle, et un amont apparu entre-temps l'annule aussi.
        let git = FakeGit::new(FakeRepo { upstream: None, ..FakeRepo::tracking() });
        let PushProbe::Publish { choices: targets, .. } = probe_of(&git) else { panic!() };
        git.repo.lock().unwrap().upstream = Some(("origin".into(), "refs/heads/main".into()));
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &targets[0], true)).is_err());
        // Une destination d'amont ne sert pas de publication, ni l'inverse.
        let git = FakeGit::new(FakeRepo::tracking());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        assert!(block(push_to(git.as_ref(), Path::new("/r"), &t, true)).is_err());
        assert!(git.effects().is_empty());
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(FakeRepo::tracking());
            let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
            git.repo.lock().unwrap().oid = Some("c3c3c3c3".into());
            let err = block(push_to(git.as_ref(), Path::new("/r"), &t, false)).unwrap_err().to_string();
            assert_eq!(err, "La branche ou sa destination a changé depuis votre confirmation. Rien n'a été poussé.");
        });
    }

    #[test]
    fn push_blocked_states() {
        let detached = FakeGit::new(FakeRepo { head: None, ..FakeRepo::tracking() });
        assert_eq!(probe_of(&detached), PushProbe::Blocked("Detached HEAD. Switch to a branch to push.".into()));
        let unborn = FakeGit::new(FakeRepo { oid: None, ..FakeRepo::tracking() });
        assert!(matches!(probe_of(&unborn), PushProbe::Blocked(t) if t.contains("no commits yet")));
        let none = FakeGit::new(FakeRepo { upstream: None, remotes: vec![], ..FakeRepo::tracking() });
        assert_eq!(probe_of(&none), PushProbe::Blocked("No remote repository configured.".into()));
        // Amont dont le distant n'existe plus : pas de repli sur un autre distant.
        let gone = FakeGit::new(FakeRepo {
            upstream: Some(("parti".into(), "refs/heads/main".into())),
            ..FakeRepo::tracking()
        });
        assert!(matches!(probe_of(&gone), PushProbe::Blocked(t) if t.contains("can't tell where to push")));
        // Nom de distant lu comme une option : écarté.
        let dash = FakeGit::new(FakeRepo {
            upstream: None,
            remotes: vec![("--mirror".into(), "m".into())],
            ..FakeRepo::tracking()
        });
        assert_eq!(probe_of(&dash), PushProbe::Blocked("No remote repository configured.".into()));
        for git in [detached, unborn, none, gone, dash] {
            assert!(!block(push(git.as_ref(), Path::new("/r"))).unwrap().ok);
            assert!(git.effects().is_empty());
        }
    }

    #[test]
    fn discard_rechecks_then_runs_literal_paths() {
        let paths = ["[ab].txt", "*.rs", "-n.txt", ":(glob)x"];
        let git = FakeGit::new(FakeRepo {
            status: fake_status(&paths.map(|p| (".M", p)), &["n[1].tmp"]),
            ..FakeRepo::tracking()
        });
        let tracked: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        block(discard(git.as_ref(), Path::new("/r"), &tracked, &["n[1].tmp".into()])).unwrap();
        // Après `--` (et `--literal-pathspecs`, vérifié par le faux git).
        let mut checkout = vec!["checkout", "-q", "--"];
        checkout.extend(paths);
        assert_eq!(git.effects(), vec![checkout, vec!["clean", "-f", "-q", "--", "n[1].tmp"]]);
    }

    #[test]
    fn discard_refused_when_a_file_changed() {
        let cases: [(&str, Vec<u8>); 4] = [
            ("indexé entre-temps", fake_status(&[("M.", "a.txt")], &["n.tmp"])),
            ("non suivi devenu suivi", fake_status(&[(".M", "a.txt"), ("A.", "n.tmp")], &[])),
            ("disparu", fake_status(&[], &["n.tmp"])),
            ("homonyme dans un autre dossier", fake_status(&[(".M", "sub/a.txt")], &["n.tmp"])),
        ];
        for (what, status) in cases {
            let git = FakeGit::new(FakeRepo { status, ..FakeRepo::tracking() });
            let err = block(discard(git.as_ref(), Path::new("/r"), &["a.txt".into()], &["n.tmp".into()]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("changed since you confirmed. Nothing was changed."), "{what} : {err}");
            assert!(git.effects().is_empty(), "{what}");
        }
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(FakeRepo { status: fake_status(&[], &[]), ..FakeRepo::tracking() });
            let err = block(discard(git.as_ref(), Path::new("/r"), &["a.txt".into()], &[])).unwrap_err().to_string();
            assert_eq!(err, "« a.txt » a changé depuis votre confirmation. Rien n'a été modifié.");
        });
    }

    /// Entrées de l'état actuel du faux dépôt, comme la vue les affiche.
    fn entries_of(git: &FakeGit, paths: &[&str]) -> Vec<StatusEntry> {
        let current = block(status(git, Path::new("/r"))).unwrap();
        paths
            .iter()
            .map(|p| current.entries.iter().find(|e| e.entry.path == *p).unwrap_or_else(|| panic!("{p}")).entry.clone())
            .collect()
    }

    /// Enregistrement de renommage (`2`) : `XY`, nouveau chemin, ancien chemin.
    fn renamed(xy: &str, path: &str, orig: &str) -> Vec<u8> {
        format!("2 {xy} N... 100644 100644 100644 h1 h2 R100 {path}\0{orig}\0").into_bytes()
    }

    #[test]
    fn discard_plan_compares_the_exact_entry_and_content() {
        type Change = fn(&mut FakeRepo);
        let base = || {
            let mut status = fake_status(&[(".M", "a.txt"), (".D", "gone.txt")], &["n.tmp"]);
            status.extend(renamed("RM", "new.txt", "old.txt"));
            FakeRepo { status, missing: vec!["gone.txt".into()], ..FakeRepo::tracking() }
        };
        let cases: [(&str, Change); 8] = [
            ("supprimé puis recréé (D → M)", |r| {
                r.status = fake_status(&[(".M", "a.txt"), (".M", "gone.txt")], &["n.tmp"]);
                r.status.extend(renamed("RM", "new.txt", "old.txt"));
                r.missing.clear();
            }),
            ("même code, contenu réécrit", |r| r.contents.push(("a.txt".into(), "v2".into()))),
            ("non suivi réécrit", |r| r.contents.push(("n.tmp".into(), "v2".into()))),
            ("renommé réécrit", |r| r.contents.push(("new.txt".into(), "v2".into()))),
            ("indexé en plus (.M → MM)", |r| {
                r.status = fake_status(&[("MM", "a.txt"), (".D", "gone.txt")], &["n.tmp"]);
                r.status.extend(renamed("RM", "new.txt", "old.txt"));
            }),
            ("autre origine de renommage", |r| {
                r.status = fake_status(&[(".M", "a.txt"), (".D", "gone.txt")], &["n.tmp"]);
                r.status.extend(renamed("RM", "new.txt", "autre.txt"));
            }),
            ("dossier à la place d'un fichier supprimé", |r| {
                r.status = fake_status(&[(".M", "a.txt"), (".D", "gone.txt")], &["n.tmp", "gone.txt/precieux"]);
                r.status.extend(renamed("RM", "new.txt", "old.txt"));
            }),
            ("dossier ignoré à la place", |r| {
                r.status.extend(b"! gone.txt/\0");
            }),
        ];
        let all = ["a.txt", "gone.txt", "n.tmp", "new.txt"];
        for (what, change) in cases {
            let git = FakeGit::new(base());
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &all))).unwrap();
            change(&mut git.repo.lock().unwrap());
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed. Nothing was changed."), "{what} : {err}");
            assert!(git.effects().is_empty(), "{what}");
        }
        // Sans changement : abandonné ; le fichier supprimé n'est jamais lu (`missing`).
        let git = FakeGit::new(base());
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &all))).unwrap();
        assert!(!plan.is_empty());
        block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap();
        assert_eq!(
            git.effects(),
            vec![vec!["checkout", "-q", "--", "a.txt", "gone.txt", "new.txt"], vec!["clean", "-f", "-q", "--", "n.tmp"]]
        );
    }

    /// Enregistrement de conflit (`u`).
    fn unmerged(path: &str) -> Vec<u8> {
        format!("u UU N... 100644 100644 100644 100644 h1 h2 h3 {path}\0").into_bytes()
    }

    #[test]
    fn discard_plan_refuses_folders_conflicts_and_staged_only() {
        let mut status = fake_status(&[("M.", "indexe.txt")], &["imbrique/"]);
        status.extend(unmerged("conflit.txt"));
        status.extend(b"! ignore.log\0");
        let git = FakeGit::new(FakeRepo { status, ..FakeRepo::tracking() });
        for path in ["imbrique/", "conflit.txt", "indexe.txt", "ignore.log"] {
            let err = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &[path]))).unwrap_err().to_string();
            assert!(err.contains("can't be discarded"), "{path} : {err}");
        }
        assert!(git.effects().is_empty());
        // Déjà changé à l'ouverture de la confirmation (état affiché périmé) : refusé aussi.
        let git = FakeGit::new(FakeRepo { status: fake_status(&[(".M", "a.txt")], &[]), ..FakeRepo::tracking() });
        let stale = StatusEntry { worktree: 'D', ..entries_of(&git, &["a.txt"]).remove(0) };
        assert!(block(discard_plan(git.as_ref(), Path::new("/r"), vec![stale])).is_err());
        // Empreinte illisible : refus visible, rien n'est fait.
        let git = FakeGit::new(FakeRepo {
            status: fake_status(&[(".M", "a.txt")], &[]),
            missing: vec!["a.txt".into()],
            ..FakeRepo::tracking()
        });
        assert!(block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt"]))).is_err());
        assert!(git.effects().is_empty());
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let mut status = fake_status(&[], &[]);
            status.extend(unmerged("c.txt"));
            let git = FakeGit::new(FakeRepo { status, ..FakeRepo::tracking() });
            let err = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["c.txt"]))).unwrap_err().to_string();
            assert_eq!(err, "« c.txt » ne peut pas être abandonné (dossier, conflit ou aucune modification non indexée). Rien n'a été modifié.");
        });
    }

    #[test]
    fn guard_failure_stops_before_any_effect() {
        let git = FakeGit::new(FakeRepo {
            status: fake_status(&[(".M", "a.txt")], &["n.tmp"]),
            ..FakeRepo::tracking()
        });
        let closed = || Err(BackendError::Other("SSH connection closed".into()));
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &closed));
        assert!(err.is_err());
        let PushProbe::Upstream(t) = probe_of(&git) else { panic!() };
        assert!(block(push_to_guarded(git.as_ref(), Path::new("/r"), &t, false, &closed)).is_err());
        assert!(git.effects().is_empty());
    }

    /// Un hook `post-checkout` (ou un autre programme) change un fichier restant après le
    /// `checkout` des fichiers suivis : le `clean` ne part pas, et l'erreur dit ce qui a déjà
    /// été abandonné.
    #[test]
    fn discard_revalidates_before_each_batch() {
        type Change = fn(&mut FakeRepo);
        let base = || FakeRepo { status: fake_status(&[(".M", "a.txt")], &["n.tmp"]), ..FakeRepo::tracking() };
        let changes: [(&str, Change, &str); 4] = [
            ("non suivi réécrit", |r| r.contents.push(("n.tmp".into(), "v2".into())), "“n.tmp” changed after the first files were discarded"),
            ("non suivi devenu exécutable", |r| r.executables.push("n.tmp".into()), "“n.tmp” changed after the first files were discarded"),
            ("non suivi indexé", |r| r.status = fake_status(&[(".M", "a.txt"), ("A.", "n.tmp")], &[]), "“n.tmp” changed after"),
            ("dépôt remplacé", |r| r.root = Some("/ailleurs".into()), "The repository in this folder changed (moved or replaced)."),
        ];
        for (what, change, cause) in changes {
            let git = FakeGit::new(base());
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
            git.on_call(move |args, repo| {
                if args[0] == "checkout" {
                    change(repo);
                }
            });
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert!(
                err.starts_with("Discard stopped. Git processed 1 of 2 files. Inser skipped the remaining files."),
                "{what} : {err}"
            );
            assert!(err.contains(cause) && !err.contains("Nothing was changed"), "{what} : {err}");
            assert_eq!(git.effects(), vec![vec!["checkout", "-q", "--", "a.txt"]], "{what}");
        }
        // Même changement avant le premier paquet : rien n'est fait, et c'est dit.
        let git = FakeGit::new(base());
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
        git.repo.lock().unwrap().root = Some("/ailleurs".into());
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
        assert_eq!(err, "The repository in this folder changed since you confirmed (moved or replaced). Nothing was changed.");
        assert!(git.effects().is_empty());

        // Git échoue sur le second paquet : le premier est dit, rien d'autre ne part.
        let git = FakeGit::new(FakeRepo { failing: vec!["clean".into()], ..base() });
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
        assert!(err.starts_with("Discard stopped. Git processed 1 of 2 files. The next batch (1) may have changed too."), "{err}");
        assert!(err.ends_with("fatal: simulated clean failure"), "{err}");
        // Git peut échouer après avoir déjà modifié les fichiers du premier paquet.
        let git = FakeGit::new(FakeRepo { failing: vec!["checkout".into()], ..base() });
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
        assert!(err.contains("may already have changed") && err.ends_with("fatal: simulated checkout failure"), "{err}");
        assert_eq!(git.effects(), vec![vec!["checkout", "-q", "--", "a.txt"]]);

        crate::i18n::with_language(crate::i18n::Language::French, || {
            let git = FakeGit::new(base());
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries_of(&git, &["a.txt", "n.tmp"]))).unwrap();
            git.on_call(|args, repo| {
                if args[0] == "checkout" {
                    repo.contents.push(("n.tmp".into(), "v2".into()));
                }
            });
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert_eq!(
                err,
                "Abandon interrompu. Git a traité 1 des 2 fichiers. Inser a ignoré les suivants. « n.tmp » a changé après l'abandon des premiers fichiers (un hook git ou un autre programme a pu le modifier)."
            );
            let err = stopped_error(0, 2, Refusal::Root).to_string();
            assert_eq!(err, "Le dépôt de ce dossier a changé depuis votre confirmation (déplacé ou remplacé). Rien n'a été modifié.");
            let err = batch_failed_error(1, 3, 2, &BackendError::Other("x".into())).to_string();
            assert!(err.starts_with("Abandon interrompu. Git a traité 1 des 3 fichiers. Le lot suivant (2) a pu changer"), "{err}");
        });
    }

    /// 1 000 fichiers non suivis : le mode de chacun (et le texte d'un lien) est lu par
    /// `PARALLEL_READS` commandes à la fois, jamais une par une ; le contenu par paquets. Un
    /// lien redirigé ou un mode changé reste vu, avant comme pendant l'abandon.
    #[test]
    fn discard_of_many_untracked_files_reads_in_parallel() {
        use std::sync::atomic::Ordering::SeqCst;
        let names: Vec<String> = (0..1000).map(|i| format!("d/f-{i:04}.tmp")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let repo = || FakeRepo {
            status: fake_status(&[], &refs),
            links: vec![(names[7].clone(), "cible".into())],
            ..FakeRepo::tracking()
        };
        let batches = chunks(&names);
        assert!(batches.len() >= 2);
        let files: Vec<String> = names.iter().filter(|n| **n != names[7]).cloned().collect();

        let git = FakeGit::new(repo());
        let entries = entries_of(&git, &refs);
        git.calls.lock().unwrap().clear();
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries.clone())).unwrap();
        // Un mode par fichier et le texte du lien, quatre commandes à la fois ; le contenu
        // des 999 fichiers ordinaires par paquets.
        assert_eq!(git.count(&["diff", "--no-index", "--raw"]), 1000);
        assert_eq!(git.count(&["diff", "--no-index", "--no-color"]), 1);
        assert_eq!(git.max_in_flight.load(SeqCst), PARALLEL_READS);
        assert_eq!(git.count(&["hash-object"]), chunks(&files).len());
        assert!(git.count(&["hash-object"]) <= 3);

        git.calls.lock().unwrap().clear();
        git.max_in_flight.store(0, SeqCst);
        block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap();
        let effects = git.effects();
        assert_eq!(effects.len(), batches.len());
        let mut cleaned: Vec<String> = Vec::new();
        for effect in &effects {
            assert_eq!(effect[..4], ["clean", "-f", "-q", "--"]);
            cleaned.extend(effect[4..].iter().cloned());
        }
        assert_eq!(cleaned, names);
        // Tout relu avant le premier paquet, puis chaque paquet suivant juste avant de partir.
        assert_eq!(git.count(&["diff", "--no-index", "--raw"]), 1000 + (1000 - batches[0].len()));
        assert_eq!(git.count(&["rev-parse", "--show-toplevel"]), batches.len());
        assert_eq!(git.count(&["status"]), batches.len());
        assert_eq!(git.max_in_flight.load(SeqCst), PARALLEL_READS);

        // Lien redirigé, ou fichier devenu exécutable, après la confirmation : rien n'est fait.
        type Change = fn(&mut FakeRepo);
        let changes: [(&str, Change); 2] = [
            ("lien redirigé", |r| r.links[0].1 = "autre".into()),
            ("mode changé", |r| r.executables.push("d/f-0500.tmp".into())),
        ];
        for (what, change) in changes {
            let git = FakeGit::new(repo());
            let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries.clone())).unwrap();
            change(&mut git.repo.lock().unwrap());
            let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
            assert!(err.contains("changed since you confirmed. Nothing was changed."), "{what} : {err}");
            assert!(git.effects().is_empty(), "{what}");
        }
        // Mode changé pendant l'abandon, sur un fichier du dernier paquet : arrêt avant lui.
        let git = FakeGit::new(repo());
        let plan = block(discard_plan(git.as_ref(), Path::new("/r"), entries.clone())).unwrap();
        git.on_call(|args, repo| {
            if args[0] == "clean" {
                repo.executables.push("d/f-0999.tmp".into());
            }
        });
        let err = block(discard_guarded(git.as_ref(), Path::new("/r"), &plan, &unguarded)).unwrap_err().to_string();
        let done = 1000 - batches.last().unwrap().len();
        assert!(err.starts_with(&format!("Discard stopped. Git processed {done} of 1000 files.")), "{err}");
        assert!(err.contains("“d/f-0999.tmp” changed after"), "{err}");
        assert_eq!(git.effects().len(), batches.len() - 1);
    }

    /// Lectures bornées : résultats dans l'ordre, première erreur rendue.
    #[test]
    fn bounded_reads_keep_order_and_stop_on_error() {
        let git = FakeGit::new(FakeRepo::tracking());
        let read = |n: usize| {
            let git = git.clone();
            async move {
                run_ok(git.as_ref(), request(Path::new("/r"), &["symbolic-ref", "-q", "HEAD"])).await?;
                if n == 6 {
                    return Err(BackendError::Other(format!("échec {n}")));
                }
                Ok::<usize, BackendError>(n)
            }
        };
        assert_eq!(block(bounded((0..6).map(read).collect())).unwrap(), (0..6).collect::<Vec<_>>());
        assert!(git.max_in_flight.load(std::sync::atomic::Ordering::SeqCst) <= PARALLEL_READS);
        let err = block(bounded((0..10).map(read).collect())).unwrap_err().to_string();
        assert_eq!(err, "échec 6");
        assert!(block(bounded(Vec::<std::future::Ready<Result<()>>>::new())).unwrap().is_empty());
    }

    /// Hook `post-checkout` réel qui réécrit un fichier non suivi après le `checkout` des
    /// fichiers suivis : le `clean` ne part pas, le contenu réécrit reste, l'erreur dit que le
    /// fichier suivi a déjà été abandonné. Un mode changé (`chmod +x`) est vu aussi. Dépôt
    /// temporaire, hooks de ce seul dépôt, aucun réseau.
    #[cfg(unix)]
    #[tokio::test]
    async fn discard_stops_after_a_post_checkout_hook_with_real_git() {
        use std::os::unix::fs::PermissionsExt;
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        // Hooks de ce seul dépôt, quel que soit `core.hooksPath` de la machine.
        let hooks = dir.path().join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        git(&repo, &["config", "core.hooksPath", &hooks.to_string_lossy()]).await;
        fs::write(repo.join("a.txt"), "base\n").unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        let hook = hooks.join("post-checkout");
        fs::write(&hook, "#!/bin/sh\nprintf 'rewritten by hook\\n' > n.tmp\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

        fs::write(repo.join("a.txt"), "edit\n").unwrap();
        fs::write(repo.join("n.tmp"), "draft\n").unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let entries = ["a.txt", "n.tmp"].map(|p| find(&shown, p).entry.clone()).to_vec();
        let plan = discard_plan(&LocalBackend, &repo, entries).await.unwrap();
        let err = discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap_err().to_string();
        assert!(err.starts_with("Discard stopped. Git processed 1 of 2 files."), "{err}");
        assert!(err.contains("“n.tmp” changed after the first files were discarded"), "{err}");
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "base\n");
        assert_eq!(fs::read_to_string(repo.join("n.tmp")).unwrap(), "rewritten by hook\n");

        // Le même checkout peut aussi rendre un échec après avoir restauré le fichier.
        fs::write(&hook, "#!/bin/sh\necho 'post-checkout failed' >&2\nexit 1\n").unwrap();
        fs::write(repo.join("a.txt"), "deuxième modification\n").unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let entries = ["a.txt", "n.tmp"].map(|p| find(&shown, p).entry.clone()).to_vec();
        let plan = discard_plan(&LocalBackend, &repo, entries).await.unwrap();
        let err = discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap_err().to_string();
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "base\n");
        assert_eq!(fs::read_to_string(repo.join("n.tmp")).unwrap(), "rewritten by hook\n");
        assert!(err.contains("may already have changed") && err.contains("post-checkout failed"), "{err}");

        // Sans hook : un non suivi rendu exécutable après la confirmation est vu.
        fs::remove_file(&hook).unwrap();
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let plan = discard_plan(&LocalBackend, &repo, vec![find(&shown, "n.tmp").entry.clone()]).await.unwrap();
        fs::set_permissions(repo.join("n.tmp"), fs::Permissions::from_mode(0o755)).unwrap();
        let err = discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap_err().to_string();
        assert!(err.contains("changed since you confirmed. Nothing was changed."), "{err}");
        assert_eq!(fs::read_to_string(repo.join("n.tmp")).unwrap(), "rewritten by hook\n");
        // Rien n'a bougé depuis : abandonné.
        let shown = status(&LocalBackend, &repo).await.unwrap();
        let plan = discard_plan(&LocalBackend, &repo, vec![find(&shown, "n.tmp").entry.clone()]).await.unwrap();
        discard_guarded(&LocalBackend, &repo, &plan, &unguarded).await.unwrap();
        assert!(!repo.join("n.tmp").exists());
    }

    #[tokio::test]
    async fn merge_conflict_is_reported() {
        if !git_available().await {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("conflict");
        fs::create_dir_all(&repo).unwrap();
        init(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).await;
        git(&repo, &["checkout", "-q", "-b", "main"]).await;
        fs::write(
            repo.join("f.txt"),
            "base
",
        )
        .unwrap();
        stage_all(&LocalBackend, &repo).await.unwrap();
        git(&repo, &["commit", "-q", "-m", "base"]).await;
        git(&repo, &["checkout", "-q", "-b", "other"]).await;
        fs::write(
            repo.join("f.txt"),
            "other
",
        )
        .unwrap();
        git(&repo, &["commit", "-q", "-am", "other"]).await;
        git(&repo, &["checkout", "-q", "main"]).await;
        fs::write(
            repo.join("f.txt"),
            "main
",
        )
        .unwrap();
        git(&repo, &["commit", "-q", "-am", "main"]).await;
        // La fusion échoue sur le conflit : on ne passe pas par `git()`.
        let merge = run(&LocalBackend, request(&repo, &["merge", "other"]))
            .await
            .unwrap();
        assert!(!merge.success());

        let s = status(&LocalBackend, &repo).await.unwrap();
        let entry = find(&s, "f.txt");
        assert_eq!(entry.entry.kind, EntryKind::Unmerged);
        assert_eq!((entry.entry.index, entry.entry.worktree), ('U', 'U'));
        assert!(!is_staged(&entry.entry));
        // Pas de version d'index (stade 0) pendant un conflit : HEAD sert de base.
        assert_eq!(
            show(&LocalBackend, &repo, Revision::Index, "f.txt")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            show(&LocalBackend, &repo, Revision::Head, "f.txt")
                .await
                .unwrap()
                .as_deref(),
            Some(
                "main
"
            )
        );
        // Indexer marque le conflit comme résolu.
        stage(&LocalBackend, &repo, &["f.txt".into()])
            .await
            .unwrap();
        let s = status(&LocalBackend, &repo).await.unwrap();
        assert_eq!(find(&s, "f.txt").entry.kind, EntryKind::Changed);
    }
}
