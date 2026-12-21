//! Copies d'essai d'un même départ (US30, FR-030) : une copie Git liée par tentative, détachée
//! sur une révision complète figée, créée et vérifiée avant toute admission.
//!
//! Opérations locales uniquement : git par la CLI au travers du backend local, sans shell, non
//! interactif, borné dans le temps. Les chemins reçus de l'appelant sont contrôlés sur disque
//! (alias, liens) avant tout appel ; le dossier géré et la racine d'une copie doivent être
//! donnés sous leur forme canonique.
//!
//! Aucune commande n'exécute un programme du projet : hooks (`core.hooksPath`), moniteur de
//! fichiers (`core.fsmonitor`) et filtres de contenu (`filter.<nom>.*`, lus puis neutralisés)
//! sont désactivés commande par commande, et tout transport est interdit (`protocol.allow`,
//! `GIT_NO_LAZY_FETCH`) : une copie qui exigerait un objet absent échoue au lieu de télécharger.
//! Le contenu écrit est donc celui du commit, sans conversion par un filtre externe.
//!
//! Rien n'est jamais forcé, supprimé ni nettoyé : une copie présente est soit vérifiée et rendue,
//! soit refusée telle quelle. Un délai dépassé est signalé comme effet incertain, sans nouvel
//! essai ; l'appel suivant retrouve la copie par son identifiant et la vérifie.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::{failure_text, request, LONG, QUICK};
use crate::backend::local::LocalBackend;
use crate::backend::{Backend, CancelToken, ExecOutput, ExecRequest};
use crate::i18n::tr;
use crate::tr_format;

/// Longueur maximale d'un identifiant de tentative (nom du dossier de la copie).
pub const MAX_ATTEMPT_LEN: usize = 64;
/// Chemins nommés au plus dans un message d'erreur ; le reste est compté.
const LISTED: usize = 20;
/// Réglages imposés à chaque commande, avant la sous-commande.
const SAFE: &[&str] = &[
    // Aucun hook (post-checkout, reference-transaction…) : un dossier qui n'existe pas.
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    // Aucun transport, même local : rien ne part ni n'arrive d'un distant.
    "protocol.allow=never",
    "submodule.recurse=false",
    "gc.auto=0",
    "maintenance.auto=false",
];

/// État du dépôt source au moment de figer un départ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Identifiant complet du commit de `HEAD`.
    pub revision: String,
    /// Branche courante (`refs/heads/` retiré) ; `None` : HEAD détachée.
    pub branch: Option<String>,
    /// Chemins (relatifs, `/`) modifiés, indexés, supprimés, renommés (deux chemins) ou non
    /// suivis, hors ignorés : ils ne sont pas dans une copie. Liste complète, ordre de git.
    pub dirty: Vec<String>,
}

pub async fn read_repo(repo: &str) -> Result<Snapshot, String> {
    read_repo_on(&LocalBackend, repo).await
}

/// Crée la copie `parent/attempt`, détachée sur `revision`, et rend sa racine canonique après
/// vérification. Une copie déjà présente à cet emplacement est rendue si elle est vérifiée
/// (reprise après réponse perdue), refusée sans y toucher sinon.
pub async fn prepare_copy(parent: &Path, repo: &str, attempt: &str, revision: &str) -> Result<String, String> {
    prepare_copy_on(&LocalBackend, parent, repo, attempt, revision).await
}

/// Révision complète du `HEAD` d'une copie existante, sans autre exigence.
pub async fn copy_base(root: &str) -> Result<String, String> {
    copy_base_on(&LocalBackend, root).await
}

/// Contrôle avant démarrage : `root` est la racine canonique d'une copie liée au dépôt `repo`,
/// détachée sur `revision`, sans aucun changement, fichier ignoré ou entrée masquée.
pub async fn verify_copy(repo: &str, root: &str, revision: &str) -> Result<(), String> {
    verify_copy_on(&LocalBackend, repo, root, revision).await
}

// ---------------------------------------------------------------- contrôles des entrées

fn check_attempt(attempt: &str) -> Result<(), String> {
    let ok = !attempt.is_empty()
        && attempt.len() <= MAX_ATTEMPT_LEN
        && attempt.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(tr_format!(
            "Invalid attempt identifier {attempt:?}: 1 to {MAX_ATTEMPT_LEN} characters among a-z, A-Z, 0-9, - and _",
            "identifiant de tentative invalide {attempt:?} : 1 à {MAX_ATTEMPT_LEN} caractères parmi a-z, A-Z, 0-9, - et _"
        ))
    }
}

fn is_full_oid(text: &str) -> bool {
    (text.len() == 40 || text.len() == 64) && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_revision(revision: &str) -> Result<(), String> {
    if is_full_oid(revision) {
        Ok(())
    } else {
        Err(tr_format!(
            "Invalid revision {revision:?}: a full commit identifier is required",
            "révision invalide {revision:?} : un identifiant de commit complet est exigé"
        ))
    }
}

/// Chemin absolu, non vide, sans caractère de contrôle ni composant `.` ou `..`.
fn absolute(text: &str, what: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(text);
    let plain = path.components().all(|c| !matches!(c, Component::CurDir | Component::ParentDir));
    if text.is_empty() || text.chars().any(char::is_control) || !path.is_absolute() || !plain {
        return Err(tr_format!(
            "{what}: an absolute path is required, got {text:?}",
            "{what} : un chemin absolu est exigé, reçu {text:?}"
        ));
    }
    Ok(path)
}

async fn canonical(path: &Path) -> Result<PathBuf, String> {
    tokio::fs::canonicalize(path).await.map_err(|e| {
        tr_format!("Cannot resolve {}: {e}", "impossible de résoudre {} : {e}", path.display())
    })
}

/// Dossier réel (pas un lien), déjà sous sa forme canonique.
async fn canonical_dir(path: &Path, what: &str) -> Result<(), String> {
    let meta = tokio::fs::symlink_metadata(path).await.map_err(|e| {
        tr_format!("{what} {}: {e}", "{what} {} : {e}", path.display())
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(tr_format!(
            "{what} {} must be a folder, not a link or a file",
            "{what} {} doit être un dossier, ni un lien ni un fichier",
            path.display()
        ));
    }
    if canonical(path).await? != path {
        return Err(tr_format!(
            "{what} {} must be given in its canonical form, without alias or link",
            "{what} {} doit être donné sous sa forme canonique, sans alias ni lien",
            path.display()
        ));
    }
    Ok(())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Chemins nommés (échappés, sans contenu), au plus `LISTED`, le reste compté explicitement.
fn listed(paths: &[String]) -> String {
    let mut text = paths.iter().take(LISTED).map(|p| format!("{p:?}")).collect::<Vec<_>>().join(", ");
    if paths.len() > LISTED {
        let more = paths.len() - LISTED;
        text.push_str(&tr_format!(" and {more} more", " et {more} autres"));
    }
    text
}

// ---------------------------------------------------------------- commandes git

fn command(cwd: &Path, filters: &[String], args: &[&str], timeout: Duration) -> ExecRequest {
    let mut all: Vec<&str> = Vec::with_capacity(2 * (SAFE.len() + filters.len()) + args.len());
    for setting in SAFE.iter().copied().chain(filters.iter().map(String::as_str)) {
        all.push("-c");
        all.push(setting);
    }
    all.extend_from_slice(args);
    let mut request = request(cwd, &all);
    request.env.push(("GIT_NO_LAZY_FETCH".into(), "1".into()));
    request.timeout = Some(timeout);
    request
}

async fn exec(backend: &dyn Backend, request: ExecRequest, label: &str) -> Result<ExecOutput, String> {
    let output = backend
        .exec(&request, CancelToken::default())
        .await
        .map_err(|e| tr_format!("git {label}: {e}", "git {label} : {e}"))?;
    if output.timed_out || output.cancelled {
        return Err(tr_format!(
            "git {label} did not answer in time; its effect is unknown, check before any new attempt",
            "git {label} n'a pas répondu à temps : effet incertain, à vérifier avant toute nouvelle tentative"
        ));
    }
    Ok(output)
}

async fn exec_ok(backend: &dyn Backend, request: ExecRequest, label: &str) -> Result<ExecOutput, String> {
    let output = exec(backend, request, label).await?;
    if output.success() {
        Ok(output)
    } else {
        Err(tr_format!("git {label}: {}", "git {label} : {}", failure_text(&output)))
    }
}

fn utf8(bytes: Vec<u8>, label: &str) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| {
        tr_format!("git {label}: output is not valid UTF-8", "git {label} : sortie non UTF-8")
    })
}

/// Neutralise chaque filtre de contenu configuré (`filter.<nom>.smudge`, `clean`, `process`,
/// `required`) : aucune commande lancée par la suite n'exécute un programme de filtre.
async fn filters(backend: &dyn Backend, cwd: &Path) -> Result<Vec<String>, String> {
    let output = exec(backend, command(cwd, &[], &["config", "-z", "--get-regexp", r"^filter\."], QUICK), "config").await?;
    match output.code {
        Some(0) => {}
        Some(1) => return Ok(Vec::new()),
        _ => return Err(tr_format!("git config: {}", "git config : {}", failure_text(&output))),
    }
    let mut names = BTreeSet::new();
    for record in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let key = record.split(|b| *b == b'\n').next().unwrap_or_default();
        let key = std::str::from_utf8(key).map_err(|_| {
            tr("A content filter name is not valid UTF-8", "un nom de filtre de contenu n'est pas UTF-8").to_string()
        })?;
        let Some(rest) = key.strip_prefix("filter.") else { continue };
        let Some((name, _)) = rest.rsplit_once('.') else { continue };
        if name.contains('=') || name.chars().any(char::is_control) {
            return Err(tr_format!(
                "Content filter {name:?} cannot be disabled safely",
                "le filtre de contenu {name:?} ne peut pas être désactivé sûrement"
            ));
        }
        names.insert(name.to_string());
    }
    Ok(names
        .iter()
        .flat_map(|n| {
            [format!("filter.{n}.smudge="), format!("filter.{n}.clean="), format!("filter.{n}.process="), format!("filter.{n}.required=false")]
        })
        .collect())
}

struct Ids {
    top: PathBuf,
    git_dir: PathBuf,
    common: PathBuf,
}

/// Racine de travail, dossier git et dossier commun, canoniques. Refuse un dépôt nu.
async fn ids(backend: &dyn Backend, dir: &Path) -> Result<Ids, String> {
    let args = ["rev-parse", "--is-bare-repository", "--show-toplevel", "--absolute-git-dir", "--git-common-dir"];
    let output = exec_ok(backend, command(dir, &[], &args, QUICK), "rev-parse").await?;
    let text = utf8(output.stdout, "rev-parse")?;
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
    let [bare, top, git_dir, common] = lines[..] else {
        return Err(tr_format!("Unexpected answer from git rev-parse in {}", "réponse inattendue de git rev-parse dans {}", dir.display()));
    };
    if bare != "false" {
        return Err(tr_format!("{} is not a working tree", "{} n'est pas une copie de travail", dir.display()));
    }
    let common = Path::new(common);
    let common = if common.is_absolute() { common.to_path_buf() } else { dir.join(common) };
    Ok(Ids {
        top: canonical(Path::new(top)).await?,
        git_dir: canonical(Path::new(git_dir)).await?,
        common: canonical(&common).await?,
    })
}

struct Source {
    top: PathBuf,
    common: PathBuf,
}

/// Le dépôt source : `repo` doit désigner la racine d'une copie de travail (alias admis,
/// comparé sous forme canonique).
async fn source(backend: &dyn Backend, repo: &str) -> Result<Source, String> {
    let path = absolute(repo, tr("Repository", "dépôt"))?;
    let path = canonical(&path).await?;
    let ids = ids(backend, &path).await?;
    if ids.top != path {
        return Err(tr_format!(
            "{} is not the root of a Git repository",
            "{} n'est pas la racine d'un dépôt Git",
            path.display()
        ));
    }
    Ok(Source { top: ids.top, common: ids.common })
}

/// Branche (`None` : détachée) et révision complète de `HEAD`.
async fn head(backend: &dyn Backend, dir: &Path) -> Result<(Option<String>, String), String> {
    let output = exec(backend, command(dir, &[], &["symbolic-ref", "-q", "HEAD"], QUICK), "symbolic-ref").await?;
    let branch = match output.code {
        Some(0) => {
            let name = utf8(output.stdout, "symbolic-ref")?;
            let name = name.trim_end_matches('\n');
            Some(name.strip_prefix("refs/heads/").unwrap_or(name).to_string())
        }
        Some(1) => None,
        _ => return Err(tr_format!("git symbolic-ref: {}", "git symbolic-ref : {}", failure_text(&output))),
    };
    let output = exec(backend, command(dir, &[], &["rev-parse", "--verify", "-q", "HEAD^{commit}"], QUICK), "rev-parse").await?;
    let revision = utf8(output.stdout.clone(), "rev-parse")?.trim_end_matches('\n').to_string();
    if !output.success() || !is_full_oid(&revision) {
        return Err(tr_format!("{} has no commit at HEAD", "{} n'a pas de commit à HEAD", dir.display()));
    }
    Ok((branch, revision))
}

/// Chemins d'un `status --porcelain=v2 -z`, sans perte : un nom non UTF-8 ou un enregistrement
/// incomplet est refusé plutôt qu'altéré.
fn parse_status(output: &[u8]) -> Result<Vec<String>, String> {
    let malformed = || tr("Unexpected answer from git status", "réponse inattendue de git status").to_string();
    let path = |bytes: &[u8]| {
        String::from_utf8(bytes.to_vec()).map_err(|_| {
            tr_format!(
                "A local path is not valid UTF-8 and cannot be listed faithfully: {:?}",
                "un chemin local n'est pas UTF-8 et ne peut pas être indiqué fidèlement : {:?}",
                String::from_utf8_lossy(bytes)
            )
        })
    };
    let mut paths = Vec::new();
    let mut records = output.split(|b| *b == 0);
    if output.last().is_some_and(|b| *b != 0) {
        return Err(malformed());
    }
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let fields = match record[0] {
            b'1' => 9,
            b'2' => 10,
            b'u' => 11,
            b'?' | b'!' => 2,
            _ => return Err(malformed()),
        };
        let parts: Vec<&[u8]> = record.splitn(fields, |b| *b == b' ').collect();
        if parts.len() != fields || parts[0].len() != 1 || parts[fields - 1].is_empty() {
            return Err(malformed());
        }
        paths.push(path(parts[fields - 1])?);
        if record[0] == b'2' {
            match records.next() {
                Some(orig) if !orig.is_empty() => paths.push(path(orig)?),
                _ => return Err(malformed()),
            }
        }
    }
    Ok(paths)
}

async fn status(backend: &dyn Backend, dir: &Path, filters: &[String], ignored: bool) -> Result<Vec<String>, String> {
    // Sans détection de renommage, un renommage indexé apparaît par ses deux chemins.
    let mut args = vec!["status", "--porcelain=v2", "-z", "--untracked-files=all", "--ignore-submodules=none", "--no-renames"];
    if ignored {
        args.push("--ignored");
    }
    let output = exec_ok(backend, command(dir, filters, &args, QUICK), "status").await?;
    parse_status(&output.stdout)
}

/// Copies de travail enregistrées du dépôt (racines canoniques quand elles existent).
async fn worktrees(backend: &dyn Backend, top: &Path) -> Result<Vec<PathBuf>, String> {
    let output = exec_ok(backend, command(top, &[], &["worktree", "list", "--porcelain", "-z"], QUICK), "worktree list").await?;
    let mut out = Vec::new();
    for field in output.stdout.split(|b| *b == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            let path = PathBuf::from(utf8(path.to_vec(), "worktree list")?);
            out.push(tokio::fs::canonicalize(&path).await.unwrap_or(path));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- opérations

async fn read_repo_on(backend: &dyn Backend, repo: &str) -> Result<Snapshot, String> {
    let src = source(backend, repo).await?;
    let filters = filters(backend, &src.top).await?;
    let before = head(backend, &src.top).await?;
    let dirty = status(backend, &src.top, &filters, false).await?;
    let after = head(backend, &src.top).await?;
    if before != after {
        return Err(tr_format!(
            "HEAD of {} changed during the reading ({} then {}); read again before deciding",
            "HEAD de {} a changé pendant la lecture ({} puis {}) : relire avant de décider",
            src.top.display(),
            before.1,
            after.1
        ));
    }
    let (branch, revision) = after;
    Ok(Snapshot { revision, branch, dirty })
}

async fn check_outside(backend: &dyn Backend, parent: &Path, src: &Source, what: &str) -> Result<(), String> {
    let outside = !overlaps(parent, &src.top) && !overlaps(parent, &src.common);
    let nested = worktrees(backend, &src.top).await?.into_iter().any(|w| parent.starts_with(&w));
    if !outside || nested {
        return Err(tr_format!(
            "{what} {} must be outside the repository, its Git folder and its working copies",
            "{what} {} doit être hors du dépôt, de son dossier Git et de ses copies de travail",
            parent.display()
        ));
    }
    Ok(())
}

/// Les profils ne créent leur dossier de travail qu’après accord. Contrôler son
/// emplacement avant la création, y compris les ancêtres encore absents.
pub async fn copies_dir(parent: &Path, repo: &str) -> Result<PathBuf, String> {
    let what = tr("Copies folder", "dossier des copies");
    let parent = absolute(parent.to_str().unwrap_or_default(), what)?;
    let mut existing = parent.as_path();
    loop {
        match tokio::fs::symlink_metadata(existing).await {
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                existing = existing.parent().ok_or_else(|| e.to_string())?;
            }
            Err(e) => return Err(tr_format!("Cannot inspect {what}: {e}", "Impossible de lire le {what}. {e}")),
        }
    }
    canonical_dir(existing, what).await?;
    let src = source(&LocalBackend, repo).await?;
    check_outside(&LocalBackend, &parent, &src, what).await?;
    let mut builder = tokio::fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(&parent).await.map_err(|e| tr_format!(
        "Cannot create {what}: {e}", "Impossible de créer le {what}. {e}"
    ))?;
    canonical_dir(&parent, what).await?;
    Ok(parent)
}

async fn prepare_copy_on(backend: &dyn Backend, parent: &Path, repo: &str, attempt: &str, revision: &str) -> Result<String, String> {
    check_attempt(attempt)?;
    check_revision(revision)?;
    let what = tr("Copies folder", "dossier des copies");
    let parent = absolute(parent.to_str().ok_or_else(|| tr_format!("{what}: path is not valid UTF-8", "{what} : chemin non UTF-8"))?, what)?;
    canonical_dir(&parent, what).await?;
    let src = source(backend, repo).await?;
    check_outside(backend, &parent, &src, what).await?;
    let output = exec(backend, command(&src.top, &[], &["rev-parse", "--verify", "-q", &format!("{revision}^{{commit}}")], QUICK), "rev-parse").await?;
    if !output.success() || utf8(output.stdout, "rev-parse")?.trim_end_matches('\n') != revision {
        return Err(tr_format!(
            "Commit {revision} is not available in {}",
            "le commit {revision} n'est pas disponible dans {}",
            src.top.display()
        ));
    }

    let target = parent.join(attempt);
    let shown = target.to_str().unwrap_or_default().to_string();
    match tokio::fs::symlink_metadata(&target).await {
        Ok(_) => {
            return match verify_on(backend, &src, &target, revision).await {
                Ok(()) => Ok(shown),
                Err(e) => Err(tr_format!(
                    "A copy already exists at {shown} and cannot be verified; it was left untouched: {e}",
                    "une copie existe déjà à {shown} et ne peut pas être vérifiée ; elle est laissée intacte : {e}"
                )),
            };
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(tr_format!("Cannot inspect {shown}: {e}", "impossible d'examiner {shown} : {e}")),
    }

    let filters = filters(backend, &src.top).await?;
    let add = ["worktree", "add", "--detach", "-q", "--", shown.as_str(), revision];
    if let Err(e) = exec_ok(backend, command(&src.top, &filters, &add, LONG), "worktree add").await {
        return Err(tr_format!(
            "Copy {shown} was not confirmed; nothing was removed: {e}",
            "la copie {shown} n'est pas confirmée ; rien n'a été supprimé : {e}"
        ));
    }
    match verify_on(backend, &src, &target, revision).await {
        Ok(()) => Ok(shown),
        Err(e) => Err(tr_format!(
            "Copy {shown} was created but cannot be verified; it was kept for inspection: {e}",
            "la copie {shown} a été créée mais ne peut pas être vérifiée ; elle est conservée pour examen : {e}"
        )),
    }
}

async fn copy_base_on(backend: &dyn Backend, root: &str) -> Result<String, String> {
    let what = tr("Copy", "copie");
    let root = absolute(root, what)?;
    canonical_dir(&root, what).await?;
    if ids(backend, &root).await?.top != root {
        return Err(tr_format!("{} is not the root of a copy", "{} n'est pas la racine d'une copie", root.display()));
    }
    Ok(head(backend, &root).await?.1)
}

async fn verify_copy_on(backend: &dyn Backend, repo: &str, root: &str, revision: &str) -> Result<(), String> {
    check_revision(revision)?;
    let root = absolute(root, tr("Copy", "copie"))?;
    let src = source(backend, repo).await?;
    verify_on(backend, &src, &root, revision).await
}

async fn verify_on(backend: &dyn Backend, src: &Source, root: &Path, revision: &str) -> Result<(), String> {
    canonical_dir(root, tr("Copy", "copie")).await?;
    let shown = root.display();
    if overlaps(root, &src.top) || overlaps(root, &src.common) {
        return Err(tr_format!(
            "{shown} overlaps the repository or its Git folder",
            "{shown} recouvre le dépôt ou son dossier Git"
        ));
    }
    // Copie liée : `.git` est un fichier qui renvoie au dossier d'administration du dépôt.
    let dot_git = root.join(".git");
    let linked = tokio::fs::symlink_metadata(&dot_git).await.is_ok_and(|m| m.file_type().is_file());
    let ids = ids(backend, root).await?;
    let admin = src.common.join("worktrees");
    if !linked || ids.top != root || ids.common != src.common || ids.git_dir.parent() != Some(admin.as_path()) {
        return Err(tr_format!(
            "{shown} is not a working copy linked to {}",
            "{shown} n'est pas une copie liée à {}",
            src.top.display()
        ));
    }
    let backlink = tokio::fs::read_to_string(ids.git_dir.join("gitdir")).await.unwrap_or_default();
    let backlink = Path::new(backlink.trim_end_matches(['\n', '\r']));
    let backlink = if backlink.is_absolute() { backlink.to_path_buf() } else { ids.git_dir.join(backlink) };
    if backlink.as_os_str().is_empty() || tokio::fs::canonicalize(&backlink).await.ok() != Some(root.join(".git")) {
        return Err(tr_format!(
            "The Git link of {shown} does not point back to this copy",
            "le lien Git de {shown} ne renvoie pas à cette copie"
        ));
    }
    let (branch, current) = head(backend, root).await?;
    if let Some(branch) = branch {
        return Err(tr_format!(
            "{shown} is on branch {branch:?} instead of a detached revision",
            "{shown} est sur la branche {branch:?} au lieu d'une révision détachée"
        ));
    }
    if current != revision {
        return Err(tr_format!(
            "{shown} is at {current} instead of {revision}",
            "{shown} est à {current} au lieu de {revision}"
        ));
    }
    let filters = filters(backend, root).await?;
    // Entrées que git status ne contrôle plus (assume-unchanged, skip-worktree…).
    let output = exec_ok(backend, command(root, &filters, &["ls-files", "-v", "-z"], QUICK), "ls-files").await?;
    let mut hidden = Vec::new();
    for record in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        match record.split_first() {
            Some((b'H', rest)) if rest.first() == Some(&b' ') => {}
            _ => hidden.push(String::from_utf8_lossy(record.get(2..).unwrap_or(record)).into_owned()),
        }
    }
    if !hidden.is_empty() {
        return Err(tr_format!(
            "{shown} has entries hidden from Git status: {}",
            "{shown} a des entrées masquées à git status : {}",
            listed(&hidden)
        ));
    }
    let changed = status(backend, root, &filters, true).await?;
    if !changed.is_empty() {
        return Err(tr_format!(
            "{shown} is not clean ({} paths): {}",
            "{shown} n'est pas propre ({} chemins) : {}",
            changed.len(),
            listed(&changed)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
