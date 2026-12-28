//! Les worktrees d'un projet, pour la commande `/wt` : les lister, en créer un sur sa propre
//! branche, en retirer un sans perdre de travail.
//!
//! Un worktree est ici un dossier comme un autre : une session y travaille sur place, et la
//! supprimer n'y touche pas. Il vit à côté du projet, dans `<projet>.worktrees/<nom>`, sur la
//! branche `wt/<nom>`, au commit courant du dossier d'où part la demande.
//!
//! Git s'exécute sur cette machine, sans shell ni invite, hooks et moniteur de fichiers coupés.
//! Les filtres de contenu restent actifs à la création : c'est une vraie copie de travail. Lire et
//! retirer n'en lancent aucun que le dépôt nomme (`seal`).

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use super::{action, english, failure_text, request, seal, LONG, QUICK};
use crate::backend::local::LocalBackend;
use crate::backend::{Backend, CancelToken, ExecOutput, ExecRequest};
use crate::i18n::tr;
use crate::tr_format;

/// Ce qui suit le nom du projet dans le dossier voisin qui porte ses worktrees.
pub const SIBLING: &str = ".worktrees";
/// Les branches créées ici, pour les reconnaître et ne nettoyer qu'elles.
const BRANCH: &str = "wt/";
/// Fichier du dépôt qui nomme, comme un `.gitignore`, les fichiers ignorés à copier.
const INCLUDE: &str = ".worktreeinclude";
const NAME_MAX: usize = 60;
/// Essais de `nom`, `nom-2`… avant de demander un autre nom.
const TRIES: usize = 10;
/// Bornes de la copie des fichiers ignorés : des réglages locaux, pas des dépendances.
const COPY_FILES: usize = 500;
const COPY_BYTES: u64 = 50 * 1024 * 1024;
/// Au-delà, le Kernel refuse de travailler sur place : son historique privé copierait tout.
const IN_PLACE_FILES: usize = 20_000;
const IN_PLACE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Les dossiers que cet historique laisse de côté, même suivis (`GENERATED_FOLDERS` d'Orcharness).
const GENERATED: [&str; 11] =
    ["node_modules", ".pnpm-store", ".venv", "venv", "target", "dist", "build", ".next", ".turbo", "__pycache__", ".cache"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// La racine de la copie.
    pub path: String,
    /// Où travailler dans cette copie : le même sous-dossier que celui du projet, s'il existe.
    pub folder: String,
    /// `None` : HEAD détachée.
    pub branch: Option<String>,
    /// Le commit, abrégé.
    pub head: String,
    /// La copie principale, qu'on ne retire jamais.
    pub main: bool,
    /// Verrouillée par `git worktree lock`.
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// La racine de la copie principale.
    pub root: String,
    /// La racine de la copie qui contient le dossier demandé.
    pub current: String,
    /// La principale d'abord, puis les autres par nom.
    pub entries: Vec<Worktree>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub folder: String,
    pub branch: String,
    /// Fichiers ignorés copiés d'après `.worktreeinclude`.
    pub copied: usize,
    /// Ceux qui n'ont pas pu l'être ; le worktree, lui, est utilisable.
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// `kept` : sa branche reste, elle porte des commits qui ne sont pas fusionnés.
    Done { kept: Option<String> },
    /// Rien n'est retiré : ce travail serait perdu. `seen`, rendu à [`remove`], vaut accord pour
    /// ce travail-là seulement.
    Unfinished { files: Vec<String>, commits: usize, seen: String },
    /// Une session y travaille.
    InUse,
}

/// Minuscules ASCII, chiffres et tirets : un nom de dossier et de branche sûr partout. `None` : vide.
pub fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if out.len() >= NAME_MAX {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    (!out.is_empty()).then(|| out.to_owned())
}

/// Un nom de copie doit rester réservé même sur un volume insensible à la casse.
/// La casse exacte de l'identifiant reste obligatoire dans les appels au Kernel.
pub fn kernel_copy_name(name: &str) -> bool {
    let Some((prefix, task)) = name.split_at_checked("kernel-".len()) else { return false };
    prefix.eq_ignore_ascii_case("kernel-") && crate::harness::is_task_id(&task.to_ascii_lowercase())
}

/// Un dossier Bash appartient à son daemon, y compris si la fenêtre actuelle
/// utilise un autre profil. Une copie de sous-agent termine par son numéro.
pub fn bash_copy_name(name: &str) -> bool {
    let Some((prefix, suffix)) = name.split_at_checked(5) else { return false };
    if !prefix.eq_ignore_ascii_case("bash-") { return false; }
    let Some((id, rest)) = suffix.split_at_checked(36) else { return false };
    id.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_hexdigit(),
    }) && (rest.is_empty() || rest.strip_prefix('-').is_some_and(|number| {
        number.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == number)
    }))
}

pub fn reserved_copy_reason(name: &str) -> Option<&'static str> {
    if kernel_copy_name(name) {
        Some(tr("Kernel reserves this name. Choose another name.", "Kernel réserve ce nom. Choisis un autre nom."))
    } else if bash_copy_name(name) {
        Some(tr("Bash reserves this name. Choose another name.", "Bash réserve ce nom. Choisis un autre nom."))
    } else {
        None
    }
}

/// Les worktrees du dépôt qui contient `folder`. Les copies détachées que les harness et les
/// comparaisons gèrent ailleurs n'y sont pas : elles appartiennent à leurs sessions.
pub async fn list(folder: &str) -> Result<Listing, String> {
    let place = place(folder).await?;
    let entries = entries(&place).await?;
    let root = root_of(&entries)?;
    let siblings = sibling_dir(&root);
    let mut shown: Vec<Worktree> = entries
        .iter()
        .filter(|e| !e.bare && !e.gone && (e.main || e.branch.is_some() || e.path.starts_with(&siblings)))
        .map(|e| e.view(&place.prefix))
        .collect();
    shown.sort_by_key(|w| (!w.main, w.path.to_lowercase()));
    Ok(Listing { root: text(&root), current: text(&place.top), entries: shown })
}

/// Crée `<projet>.worktrees/<nom>` sur la branche `wt/<nom>`, au commit courant de `folder`. Un
/// nom déjà pris reçoit un numéro.
pub async fn create(folder: &str, name: &str) -> Result<Created, String> {
    let name = slug(name).ok_or_else(|| tr("Give the worktree a name with letters or digits.", "Donne au worktree un nom avec des lettres ou des chiffres.").to_string())?;
    if let Some(reason) = reserved_copy_reason(&name) {
        return Err(reason.into());
    }
    let place = place(folder).await?;
    let root = root_of(&entries(&place).await?)?;
    let head = exec(&place.top, &["rev-parse", "--verify", "-q", "HEAD^{commit}"], false).await?;
    if !head.success() {
        return Err(tr_format!(
            "{} has no commit yet. Make a first commit, then create the worktree.",
            "{} n'a pas encore de commit. Fais un premier commit, puis crée le worktree.",
            place.top.display()
        ));
    }
    let head = head.stdout_text().trim().to_owned();
    // Un dossier jamais commité manquerait à la copie, et la session travaillerait ailleurs.
    let inner = place.prefix.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    if !inner.is_empty() && exec(&place.top, &["cat-file", "-t", &format!("{head}:{inner}")], false).await?.stdout_text().trim() != "tree" {
        return Err(tr_format!(
            "{inner} isn’t committed, so a worktree would not contain it. Commit it, or start from the project’s root folder.",
            "{inner} n'est pas commité : un worktree ne le contiendrait pas. Commite-le, ou pars du dossier racine du projet."
        ));
    }
    let parent = sibling_dir(&root);
    tokio::fs::create_dir_all(&parent)
        .await
        .map_err(|e| tr_format!("Cannot create {}: {e}", "Impossible de créer {} : {e}", parent.display()))?;
    // Un lien enverrait la copie ailleurs, peut-être dans un autre projet.
    if !tokio::fs::symlink_metadata(&parent).await.is_ok_and(|m| m.is_dir()) {
        return Err(tr_format!("{} must be a real folder, not a link.", "{} doit être un vrai dossier, pas un lien.", parent.display()));
    }
    for n in 1..=TRIES {
        let name = if n == 1 { name.clone() } else { format!("{name}-{n}") };
        if let Some(reason) = reserved_copy_reason(&name) {
            return Err(reason.into());
        }
        let (path, branch) = (parent.join(&name), format!("{BRANCH}{name}"));
        let taken = exec(&root, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")], false).await?.success();
        if taken || tokio::fs::symlink_metadata(&path).await.is_ok() {
            continue;
        }
        let shown = text(&path);
        exec_ok(&place.top, &["worktree", "add", "--quiet", "-b", &branch, "--", &shown, &head], true).await?;
        let (copied, skipped) = include(&place.top, &path).await;
        return Ok(Created { folder: text(&inside(&path, &place.prefix)), branch, copied, skipped });
    }
    Err(tr_format!("Worktrees named {name} already exist. Choose another name.", "Des worktrees {name} existent déjà. Choisis un autre nom."))
}

/// Retire le worktree `path` du dépôt qui contient `folder`. Un travail qui n'est dans aucune
/// branche l'empêche, sauf s'il est encore celui que l'utilisateur a vu (`agreed`). Un des
/// dossiers `working`, où des sessions travaillent, aussi : leurs chemins sont résolus, un lien
/// mène au même dossier. Ses fichiers ignorés partent avec lui, comme avec git.
pub async fn remove(folder: &str, path: &str, agreed: Option<&str>, working: &[String]) -> Result<Removal, String> {
    let place = place(folder).await?;
    let entries = entries(&place).await?;
    let root = root_of(&entries)?;
    // Le dialogue a choisi ce chemin précis dans la liste. Une redirection
    // apparue depuis ne doit pas transformer un retrait en celui d'un voisin.
    let wanted = Path::new(path);
    let mut matching = entries.iter().filter(|e| !e.main && !e.bare && !e.gone && e.path == wanted);
    let Some(entry) = matching.next().filter(|_| matching.next().is_none()) else {
        return Err(tr_format!("{path} is not a worktree of this project.", "{path} n'est pas un worktree de ce projet."));
    };
    if entry.path.file_name().and_then(|n| n.to_str()).is_none_or(|name| kernel_copy_name(name) || bash_copy_name(name)) {
        return Err(tr("This copy cannot be removed manually.", "Cette copie ne peut pas être retirée manuellement.").into());
    }
    if entry.locked {
        return Err(tr("This worktree is locked (git worktree lock).", "Ce worktree est verrouillé (git worktree lock).").into());
    }
    for busy in working {
        if tokio::fs::canonicalize(busy).await.is_ok_and(|busy| busy.starts_with(&entry.path)) {
            return Ok(Removal::InUse);
        }
    }
    let mut force = false;
    if !entry.gone {
        let files = changed(&entry.path).await?;
        // Sur une branche, les commits restent dans le dépôt ; détachés, ils partiraient avec elle.
        let commits = if entry.branch.is_some() {
            0
        } else {
            let out = exec_ok(&entry.path, &["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"], false).await?;
            out.stdout_text().trim().parse().unwrap_or(1)
        };
        if !files.is_empty() || commits > 0 {
            let seen = format!("{commits} {:?} {}", entry.branch, seen(&entry.path, &files).await?);
            if agreed != Some(seen.as_str()) {
                return Ok(Removal::Unfinished { files, commits, seen });
            }
            force = true;
        }
    }
    let shown = text(&entry.path);
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", &shown]);
    if !tokio::fs::symlink_metadata(wanted).await.is_ok_and(|m| m.is_dir())
        || !tokio::fs::canonicalize(wanted).await.is_ok_and(|p| p == wanted)
    {
        return Err(tr("The folder changed. Reopen the list.", "Le dossier a changé. Rouvre la liste.").into());
    }
    // Depuis la copie principale : git ne retire pas le dossier d'où on l'appelle. Sans `--force`, il
    // relit lui-même l'état de la copie.
    sealed_ok(&root, &args, true).await?;
    // Ne réussit que vide.
    let _ = tokio::fs::remove_dir(sibling_dir(&root)).await;
    let kept = match &entry.branch {
        // Le dossier est déjà parti : une branche dont on ne sait rien reste, sans échec.
        Some(branch) if branch.starts_with(BRANCH) => (!delete_merged(&root, branch).await.unwrap_or(false)).then(|| branch.clone()),
        other => other.clone(),
    };
    Ok(Removal::Done { kept })
}

/// Efface `branch` si le projet a tous ses commits et qu'aucune copie ne l'a ouverte. Seulement
/// au commit vérifié : avancée ou déplacée entre-temps, elle reste. (`branch -d` regarderait la
/// branche qu'elle suit ; `branch -D` effacerait ce qu'elle est devenue.)
async fn delete_merged(root: &Path, branch: &str) -> Result<bool, String> {
    let name = format!("refs/heads/{branch}");
    let found = exec_ok(root, &["for-each-ref", "--format=%(objectname) %(worktreepath)", &name], false).await?;
    let found = found.stdout_text();
    let Some((tip, "")) = found.trim_end_matches(['\n', '\r']).split_once(' ') else { return Ok(false) };
    if !exec(root, &["merge-base", "--is-ancestor", tip, "HEAD"], false).await?.success() {
        return Ok(false);
    }
    let deleted = exec(root, &["update-ref", "-d", &name, tip], false).await?.success();
    if deleted {
        // Ce qu'elle suivait, s'il y a lieu.
        let _ = exec(root, &["config", "--remove-section", &format!("branch.{branch}")], false).await;
    }
    Ok(deleted)
}

/// Le même dossier d'un même dépôt, dans deux copies de travail, d'après les liens que git tient
/// sur le disque. Lu à l'instant, sans lancer git : un autre dépôt mis à la place d'une copie se
/// voit, et un nom de dossier ne prouve rien.
pub fn same_folder(a: &str, b: &str) -> bool {
    a == b || origin(Path::new(a)).zip(origin(Path::new(b))).is_some_and(|(a, b)| a == b)
}

/// Le `.git` commun aux copies du dépôt de `folder`, et la place de `folder` dans la sienne.
fn origin(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let folder = folder.canonicalize().ok()?;
    let top = folder.ancestors().find(|dir| dir.join(".git").symlink_metadata().is_ok())?;
    let inner = folder.strip_prefix(top).ok()?.to_path_buf();
    let link = top.join(".git").canonicalize().ok()?;
    if link.is_dir() {
        return Some((link, inner));
    }
    let read = |path: &Path| std::fs::read_to_string(path).ok().map(|text| text.trim_end().to_owned());
    let own = top.join(read(&link)?.strip_prefix("gitdir: ")?);
    // La copie principale d'un sous-module, ou d'un dépôt rangé à part (`--separate-git-dir`).
    if own.join("commondir").symlink_metadata().is_err() {
        return Some((own.canonicalize().ok()?, inner));
    }
    // Le dépôt nomme aussi cette copie : un lien recopié ailleurs ne suffit pas.
    if own.join(read(&own.join("gitdir"))?).canonicalize().ok()? != link {
        return None;
    }
    Some((own.join(read(&own.join("commondir"))?).canonicalize().ok()?, inner))
}

/// Le dossier dépasse ce que le Kernel accepte sur place. Compte comme son `check_size` : les
/// fichiers qu'aucun `.gitignore` n'écarte, liens non suivis, et s'arrête à la limite.
pub async fn too_big_in_place(folder: &str) -> bool {
    let folder = PathBuf::from(folder);
    tokio::task::spawn_blocking(move || {
        let (mut files, mut bytes) = (0, 0);
        let walk = ignore::WalkBuilder::new(&folder)
            .standard_filters(false)
            .git_ignore(true)
            .git_global(true)
            .require_git(false)
            .filter_entry(|entry| {
                let name = entry.file_name();
                let generated = entry.depth() > 0 && entry.file_type().is_some_and(|kind| kind.is_dir()) && GENERATED.iter().any(|g| name == *g);
                name != ".git" && !generated
            })
            .build();
        walk.flatten().filter(|entry| entry.file_type().is_some_and(|kind| !kind.is_dir())).any(|entry| {
            files += 1;
            bytes += entry.metadata().map_or(0, |found| found.len());
            files > IN_PLACE_FILES || bytes > IN_PLACE_BYTES
        })
    })
    .await
    .unwrap_or(false)
}

// ---------------------------------------------------------------- lecture

/// Le dossier demandé, dans sa copie de travail.
struct Place {
    top: PathBuf,
    /// Du dossier de la copie à celui demandé ; vide à la racine.
    prefix: PathBuf,
}

struct Entry {
    path: PathBuf,
    head: String,
    branch: Option<String>,
    main: bool,
    bare: bool,
    locked: bool,
    /// Son dossier n'existe plus ; git l'oubliera au prochain ménage.
    gone: bool,
}

impl Entry {
    fn view(&self, prefix: &Path) -> Worktree {
        Worktree {
            path: text(&self.path),
            folder: text(&inside(&self.path, prefix)),
            branch: self.branch.clone(),
            head: self.head.chars().take(7).collect(),
            main: self.main,
            locked: self.locked,
        }
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn inside(root: &Path, prefix: &Path) -> PathBuf {
    let folder = root.join(prefix);
    // `join` d'un chemin vide ajoute un séparateur final.
    if prefix.as_os_str().is_empty() || !folder.is_dir() { root.to_path_buf() } else { folder }
}

/// `<projet>.worktrees`, à côté du projet.
fn sibling_dir(root: &Path) -> PathBuf {
    let mut name: OsString = root.as_os_str().to_os_string();
    name.push(SIBLING);
    PathBuf::from(name)
}

async fn exec(cwd: &Path, args: &[&str], long: bool) -> Result<ExecOutput, String> {
    let all = quiet(args);
    let mut request = if long { action(cwd, &all) } else { request(cwd, &all) };
    request.timeout = Some(if long { LONG } else { QUICK });
    answered(request, args).await
}

fn quiet<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [&["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"], args].concat()
}

/// `exec_ok`, pour ce qui regarde les fichiers : aucun programme que le dépôt nomme.
async fn sealed_ok(cwd: &Path, args: &[&str], long: bool) -> Result<ExecOutput, String> {
    let mut request = seal::sealed(&LocalBackend, request(cwd, &quiet(args))).await.map_err(|e| e.to_string())?;
    request.timeout = Some(if long { LONG } else { QUICK });
    let out = answered(request, args).await?;
    if out.success() { Ok(out) } else { Err(failure_text(&out)) }
}

async fn answered(request: ExecRequest, args: &[&str]) -> Result<ExecOutput, String> {
    let request = english(request);
    let label = args.first().copied().unwrap_or_default();
    let out = LocalBackend.exec(&request, CancelToken::default()).await.map_err(|e| e.to_string())?;
    if out.timed_out {
        return Err(tr_format!("git {label} did not answer in time.", "git {label} n'a pas répondu à temps."));
    }
    Ok(out)
}

async fn exec_ok(cwd: &Path, args: &[&str], long: bool) -> Result<ExecOutput, String> {
    let out = exec(cwd, args, long).await?;
    if out.success() { Ok(out) } else { Err(failure_text(&out)) }
}

async fn place(folder: &str) -> Result<Place, String> {
    let asked = tokio::fs::canonicalize(folder)
        .await
        .map_err(|_| tr_format!("{folder} no longer exists.", "{folder} n'existe plus."))?;
    let out = exec(&asked, &["rev-parse", "--show-toplevel"], false).await?;
    if !out.success() {
        let why = failure_text(&out);
        return Err(if why.contains("not a git repository") {
            tr_format!(
                "{folder} is not in a Git repository. A worktree is a Git copy: run git init and make a first commit.",
                "{folder} n'est pas dans un dépôt Git. Un worktree est une copie Git : lance git init et fais un premier commit."
            )
        } else {
            why
        });
    }
    let top = PathBuf::from(out.stdout_text().trim_end_matches(['\n', '\r']));
    let top = tokio::fs::canonicalize(&top).await.unwrap_or(top);
    let prefix = asked.strip_prefix(&top).map(Path::to_path_buf).unwrap_or_default();
    Ok(Place { top, prefix })
}

async fn entries(place: &Place) -> Result<Vec<Entry>, String> {
    let out = exec_ok(&place.top, &["worktree", "list", "--porcelain", "-z"], false).await?;
    let mut all = parse(&out.stdout);
    for entry in &mut all {
        if !entry.main && !tokio::fs::symlink_metadata(&entry.path).await.is_ok_and(|m| m.is_dir()) {
            entry.gone = true;
            continue;
        }
        match tokio::fs::canonicalize(&entry.path).await {
            Ok(path) => entry.path = path,
            Err(_) => entry.gone = true,
        }
    }
    Ok(all)
}

/// `git worktree list --porcelain -z` : des champs finis par NUL, une copie par bloc, la principale d'abord.
fn parse(stdout: &[u8]) -> Vec<Entry> {
    let mut all: Vec<Entry> = Vec::new();
    for field in stdout.split(|b| *b == 0) {
        let field = String::from_utf8_lossy(field);
        let (key, value) = field.split_once(' ').unwrap_or((&field, ""));
        if key == "worktree" {
            let main = all.is_empty();
            all.push(Entry { path: value.into(), head: String::new(), branch: None, main, bare: false, locked: false, gone: false });
        }
        let Some(entry) = all.last_mut() else { continue };
        match key {
            "HEAD" => entry.head = value.into(),
            "branch" => entry.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).into()),
            "bare" => entry.bare = true,
            "locked" => entry.locked = true,
            "prunable" => entry.gone = true,
            _ => {}
        }
    }
    all
}

fn root_of(entries: &[Entry]) -> Result<PathBuf, String> {
    entries.first().map(|e| e.path.clone()).ok_or_else(|| tr("Git lists no worktree here.", "Git ne liste aucun worktree ici.").into())
}

/// L'empreinte d'un travail inachevé : le commit, ce que l'index en retient et chaque fichier tel
/// qu'il est. Un dossier de `files` est un autre dépôt, sous-module ou non : le sien y entre.
fn seen<'a>(dir: &'a Path, files: &'a [String]) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    Box::pin(async move {
        let mut hash = DefaultHasher::new();
        // Vide : un dépôt sans commit.
        exec(dir, &["rev-parse", "--verify", "-q", "HEAD"], false).await?.stdout.hash(&mut hash);
        exec_ok(dir, &["ls-files", "-s", "-z"], false).await?.stdout.hash(&mut hash);
        for file in files {
            let path = dir.join(file);
            let facts = std::fs::symlink_metadata(&path).ok();
            (file, facts.as_ref().map(|m| (m.len(), m.modified().ok(), m.created().ok()))).hash(&mut hash);
            let Some(facts) = facts else { continue };
            if facts.is_dir() {
                if path.join(".git").symlink_metadata().is_ok() {
                    let inner = changed(&path).await?;
                    // Ses branches et ses remisages (`git stash`) partent avec lui.
                    exec_ok(&path, &["for-each-ref"], false).await?.stdout.hash(&mut hash);
                    seen(&path, &inner).await?.hash(&mut hash);
                }
                continue;
            }
            // Un contenu remplacé peut garder sa taille et sa date, jamais celle de son changement.
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                (facts.ino(), facts.ctime(), facts.ctime_nsec()).hash(&mut hash);
            }
            // Ailleurs, rien ne date ce changement : le contenu lui-même.
            #[cfg(not(unix))]
            if let Ok(mut file) = std::fs::File::open(&path) {
                let mut part = vec![0; 1 << 16];
                while let Ok(n @ 1..) = std::io::Read::read(&mut file, &mut part) {
                    hash.write(&part[..n]);
                }
            }
        }
        Ok(format!("{:016x}", hash.finish()))
    })
}

/// Fichiers modifiés ou non suivis, hors ignorés.
async fn changed(dir: &Path) -> Result<Vec<String>, String> {
    let out = sealed_ok(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=dirty"], false).await?;
    let mut files: Vec<String> = out.stdout.split(|b| *b == 0).filter(|r| r.len() > 3).map(|r| String::from_utf8_lossy(&r[3..]).into_owned()).collect();
    for path in seal::busy_submodules(&LocalBackend, dir, &|dir, args| request(dir, &quiet(args))).await.map_err(|e| e.to_string())? {
        if !files.contains(&path) {
            files.push(path);
        }
    }
    Ok(files)
}

// ---------------------------------------------------------------- .worktreeinclude

/// Copie les fichiers que `.worktreeinclude` nomme et que git ignore (`.env`…). Un échec se dit
/// sans annuler le worktree. Rend le nombre de copies et les chemins laissés.
async fn include(from: &Path, to: &Path) -> (usize, Vec<String>) {
    if !tokio::fs::symlink_metadata(from.join(INCLUDE)).await.is_ok_and(|m| m.is_file()) {
        return (0, Vec::new());
    }
    let paths = match included(from).await {
        Ok(paths) => paths,
        Err(e) => return (0, vec![format!("{INCLUDE} ({e})")]),
    };
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || copy(&from, &to, paths)).await.unwrap_or_else(|e| (0, vec![e.to_string()]))
}

/// Les fichiers nommés par le fichier, restreints à ceux que git ignore déjà.
async fn included(from: &Path) -> Result<Vec<String>, String> {
    let named = exec_ok(from, &["ls-files", "-z", "--others", "--ignored", &format!("--exclude-from={INCLUDE}")], false).await?;
    if named.stdout.is_empty() {
        return Ok(Vec::new());
    }
    let ignored = exec_ok(from, &["ls-files", "-z", "--others", "--ignored", "--exclude-standard"], false).await?;
    let split = |bytes: &[u8]| bytes.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect::<Vec<_>>();
    let ignored: std::collections::HashSet<String> = split(&ignored.stdout).into_iter().collect();
    Ok(split(&named.stdout).into_iter().filter(|p| ignored.contains(p)).collect())
}

fn copy(from: &Path, to: &Path, paths: Vec<String>) -> (usize, Vec<String>) {
    let (mut copied, mut bytes, mut skipped) = (0, 0, Vec::new());
    for path in paths {
        let relative = Path::new(&path);
        let plain = relative.components().all(|c| matches!(c, Component::Normal(_)));
        let (source, target) = (from.join(relative), to.join(relative));
        let size = std::fs::symlink_metadata(&source).ok().filter(|m| m.is_file()).map(|m| m.len());
        let fits = size.is_some_and(|size| copied < COPY_FILES && bytes + size <= COPY_BYTES);
        // Jamais par-dessus un fichier de la copie, ni au travers d'un de ses liens.
        let free = std::fs::symlink_metadata(&target).is_err() && real_parents(to, relative);
        let done = plain
            && fits
            && free
            && target.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::copy(&source, &target).is_ok();
        if done {
            copied += 1;
            bytes += size.unwrap_or_default();
        } else {
            skipped.push(path);
        }
    }
    (copied, skipped)
}

/// Aucun dossier déjà présent sur le chemin n'est un lien.
fn real_parents(root: &Path, relative: &Path) -> bool {
    let mut dir = root.to_path_buf();
    relative.parent().into_iter().flat_map(Path::components).all(|part| {
        dir.push(part);
        std::fs::symlink_metadata(&dir).map_or(true, |m| m.is_dir())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Un projet avec un commit, dans un dossier à lui : ses worktrees se posent à côté.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        std::fs::create_dir_all(repo.join("web")).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("web/a.txt"), "un\n").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env*\nnode_modules/\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "un"]);
        (dir, repo)
    }

    #[test]
    fn un_nom_devient_un_dossier_et_une_branche() {
        assert_eq!(slug("  Ma  Refonte / v2 ! ").as_deref(), Some("ma-refonte-v2"));
        assert_eq!(slug("--- ??"), None);
        assert_eq!(slug("../../etc").as_deref(), Some("etc"));
        assert!(slug(&"a-".repeat(80)).unwrap().len() <= NAME_MAX);
    }

    #[tokio::test]
    async fn dev_ins_243_les_noms_du_kernel_sont_reserves_meme_apres_numerotation() {
        let (_dir, repo) = project();
        for typed in ["kernel-desk-abc", "KERNEL-DESK-1798224300000-A1F073", "Kernel Desk cli demo"] {
            assert!(create(&text(&repo), typed).await.is_err(), "{typed}");
        }
        assert!(!sibling_dir(&repo).exists());
        assert!(create(&text(&repo), "kernel-doc").await.is_ok());
        assert!(create(&text(&repo), "kernel-desk-a").await.is_ok());
        assert!(create(&text(&repo), "kernel-desk-a").await.is_err(), "le suffixe -2 formerait un nom réservé");
        assert_eq!(list(&text(&repo)).await.unwrap().entries.len(), 3);
    }

    #[tokio::test]
    async fn dev_ins_243_un_retrait_manuel_ne_touche_pas_une_copie_kernel() {
        let (_dir, repo) = project();
        for name in ["kernel-desk-1798224300000-169797603a7c", "Kernel-DESK-CLI-f_1"] {
            let copy = sibling_dir(&repo).join(name);
            git(&repo, &["worktree", "add", "--detach", "--quiet", &text(&copy)]);
            assert!(remove(&text(&repo), &text(&copy), None, &[]).await.is_err());
            assert_eq!(std::fs::read_to_string(copy.join("web/a.txt")).unwrap(), "un\n");
        }
    }

    #[tokio::test]
    async fn dev_ins_243_une_copie_manuelle_ne_prend_pas_un_nom_de_session_bash() {
        let (_dir, repo) = project();
        let name = "bash-0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34";
        for typed in [name.to_owned(), format!("{name}-18"), name.to_uppercase()] {
            assert!(create(&text(&repo), &typed).await.is_err(), "{typed}");
        }
        assert_eq!(list(&text(&repo)).await.unwrap().entries.len(), 1);
        assert!(!sibling_dir(&repo).exists());
        assert!(create(&text(&repo), "bash-atelier").await.is_ok());
    }

    #[tokio::test]
    async fn dev_ins_243_un_retrait_manuel_ne_touche_pas_une_copie_bash() {
        let (_dir, repo) = project();
        let name = "bash-0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34";
        for copy in [sibling_dir(&repo).join(name), sibling_dir(&repo).join(format!("{name}-1"))] {
            git(&repo, &["worktree", "add", "--detach", "--quiet", &text(&copy)]);
            assert!(remove(&text(&repo), &text(&copy), None, &[]).await.is_err());
            assert_eq!(std::fs::read_to_string(copy.join("web/a.txt")).unwrap(), "un\n");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dev_ins_243_un_lien_remplacant_la_copie_ne_designe_pas_un_autre_retrait() {
        let (_dir, repo) = project();
        let first = create(&text(&repo), "premier").await.unwrap();
        let second = create(&text(&repo), "second").await.unwrap();
        std::fs::rename(&first.folder, sibling_dir(&repo).join("deplace")).unwrap();
        std::os::unix::fs::symlink(&second.folder, &first.folder).unwrap();
        assert!(remove(&text(&repo), &first.folder, None, &[]).await.is_err());
        assert!(Path::new(&second.folder).join("web/a.txt").is_file());
    }

    #[tokio::test]
    async fn creer_lister_puis_retirer() {
        let (_dir, repo) = project();
        std::fs::write(repo.join("web/a.txt"), "en cours\n").unwrap();
        let made = create(&text(&repo), "Mon essai").await.unwrap();
        let path = repo.with_file_name("app.worktrees").join("mon-essai");
        assert_eq!((made.folder.as_str(), made.branch.as_str()), (text(&path).as_str(), "wt/mon-essai"));
        // Le commit courant, sans les modifications en cours du projet, qui restent chez lui.
        assert_eq!(std::fs::read_to_string(path.join("web/a.txt")).unwrap(), "un\n");
        assert_eq!(std::fs::read_to_string(repo.join("web/a.txt")).unwrap(), "en cours\n");

        let listing = list(&text(&path)).await.unwrap();
        assert_eq!((listing.root.as_str(), listing.current.as_str()), (text(&repo).as_str(), text(&path).as_str()));
        let seen: Vec<_> = listing.entries.iter().map(|w| (w.main, w.branch.as_deref())).collect();
        assert_eq!(seen, [(true, Some("main")), (false, Some("wt/mon-essai"))]);

        // Le même nom reçoit un numéro.
        assert_eq!(create(&text(&repo), "mon essai").await.unwrap().branch, "wt/mon-essai-2");
        assert_eq!(remove(&text(&repo), &text(&path), None, &[]).await.unwrap(), Removal::Done { kept: None });
        assert!(!path.exists());
        assert!(git(&repo, &["branch", "--list", "wt/mon-essai"]).is_empty());
        remove(&text(&repo), &text(&path.with_file_name("mon-essai-2")), None, &[]).await.unwrap();
        assert!(!repo.with_file_name("app.worktrees").exists(), "le dossier vide part aussi");
    }

    #[tokio::test]
    async fn un_travail_inacheve_n_est_jamais_retire_sans_accord() {
        let (_dir, repo) = project();
        let made = create(&text(&repo), "essai").await.unwrap();
        let path = PathBuf::from(&made.folder);
        std::fs::write(path.join("web/a.txt"), "changé\n").unwrap();
        std::fs::write(path.join("neuf é.txt"), "neuf\n").unwrap();
        let refused = async |agreed: Option<&str>| match remove(&text(&repo), &made.folder, agreed, &[]).await.unwrap() {
            Removal::Unfinished { files, commits, seen } => (files, commits, seen),
            other => panic!("{other:?}"),
        };
        let (files, commits, seen) = refused(None).await;
        assert_eq!((files, commits), (vec!["web/a.txt".to_string(), "neuf é.txt".into()], 0));
        // L'accord vaut pour ce qui a été montré : un fichier de plus, ou réécrit, le redemande.
        std::fs::write(path.join("plus.txt"), "plus\n").unwrap();
        let (files, _, more) = refused(Some(&seen)).await;
        assert_eq!(files.len(), 3);
        std::fs::write(path.join("plus.txt"), "plus long\n").unwrap();
        let mut again = refused(Some(&more)).await.2;
        assert_ne!(again, more);
        // Même remplacé par un contenu de même taille, à la même date.
        let plus = path.join("plus.txt");
        let date = std::fs::metadata(&plus).unwrap().modified().unwrap();
        std::fs::write(&plus, "PLUS LONG\n").unwrap();
        std::fs::File::options().write(true).open(&plus).unwrap().set_modified(date).unwrap();
        let swapped = refused(Some(&again)).await.2;
        assert_ne!(swapped, again);
        again = swapped;
        // Même un changement que seul l'index retient.
        git(&path, &["add", "web/a.txt"]);
        assert_ne!(refused(Some(&again)).await.2, again);
        git(&path, &["reset", "-q"]);

        // Un autre dépôt dans la copie : git n'en nomme que le dossier, que rien ne date.
        let nested = path.join("module");
        std::fs::create_dir(&nested).unwrap();
        git(&nested, &["init", "-q"]);
        std::fs::write(nested.join("b.txt"), "un\n").unwrap();
        git(&nested, &["add", "."]);
        git(&nested, &["commit", "-qm", "un"]);
        std::fs::write(nested.join("b.txt"), "deux\n").unwrap();
        let (files, _, with) = refused(None).await;
        assert!(files.iter().any(|file| file == "module/"), "{files:?}");
        assert_eq!(refused(Some("autre")).await.2, with, "rien n'a changé");
        std::fs::write(nested.join("b.txt"), "trois\n").unwrap();
        assert_ne!(refused(Some(&with)).await.2, with);
        // Remisé, le travail n'est plus dans aucun fichier, et partirait pourtant avec le dossier.
        git(&nested, &["checkout", "-q", "b.txt"]);
        let clean = refused(None).await.2;
        std::fs::write(nested.join("b.txt"), "quatre\n").unwrap();
        git(&nested, &["stash", "-q"]);
        assert_ne!(refused(Some(&clean)).await.2, clean);
        std::fs::remove_dir_all(&nested).unwrap();
        assert!(path.join("neuf é.txt").exists() && path.join("plus.txt").exists());

        // Des commits sur sa branche survivent au dossier.
        git(&path, &["add", "."]);
        git(&path, &["commit", "-qm", "deux"]);
        assert_eq!(remove(&text(&repo), &made.folder, None, &[]).await.unwrap(), Removal::Done { kept: Some("wt/essai".into()) });
        assert_eq!(git(&repo, &["log", "-1", "--format=%s", "wt/essai"]), "deux");

        // Détachés, ils partiraient : même refus, puis l'accord.
        let made = create(&text(&repo), "detache").await.unwrap();
        let path = PathBuf::from(&made.folder);
        git(&path, &["checkout", "-q", "--detach"]);
        std::fs::write(path.join("web/a.txt"), "perdu\n").unwrap();
        git(&path, &["commit", "-qam", "trois"]);
        let Removal::Unfinished { files, commits: 1, seen } = remove(&text(&repo), &made.folder, None, &[]).await.unwrap() else { panic!() };
        assert!(files.is_empty());
        assert_eq!(remove(&text(&repo), &made.folder, Some(&seen), &[]).await.unwrap(), Removal::Done { kept: None });
    }

    /// Publiée mais pas fusionnée, la branche porte encore du travail que le projet n'a pas.
    #[tokio::test]
    async fn une_branche_publiee_reste_tant_que_le_projet_ne_l_a_pas() {
        let (dir, repo) = project();
        let remote = dir.path().join("distant.git");
        git(&repo, &["init", "-q", "--bare", &text(&remote)]);
        git(&repo, &["remote", "add", "origin", &text(&remote)]);
        let made = create(&text(&repo), "publiee").await.unwrap();
        let path = PathBuf::from(&made.folder);
        std::fs::write(path.join("web/a.txt"), "publié\n").unwrap();
        git(&path, &["commit", "-qam", "deux"]);
        git(&path, &["push", "-q", "-u", "origin", "wt/publiee"]);
        assert_eq!(remove(&text(&repo), &made.folder, None, &[]).await.unwrap(), Removal::Done { kept: Some("wt/publiee".into()) });
        assert_eq!(git(&repo, &["log", "-1", "--format=%s", "wt/publiee"]), "deux");
        // Fusionnée dans le projet, elle n'a plus rien à garder, publiée ou non.
        git(&repo, &["merge", "-q", "--ff-only", "wt/publiee"]);
        assert!(delete_merged(&repo, "wt/publiee").await.unwrap());
        assert!(git(&repo, &["branch", "--list", "wt/publiee"]).is_empty());
        // Ouverte dans la copie principale, elle reste, et suit toujours sa version publiée.
        git(&repo, &["switch", "-q", "-c", "wt/ouverte"]);
        git(&repo, &["push", "-q", "-u", "origin", "wt/ouverte"]);
        assert!(!delete_merged(&repo, "wt/ouverte").await.unwrap() && !delete_merged(&repo, "wt/absente").await.unwrap());
        assert_eq!(git(&repo, &["rev-parse", "--abbrev-ref", "wt/ouverte@{upstream}"]), "origin/wt/ouverte");
    }

    /// Seuls les liens de git disent que deux dossiers sont le même projet, à l'instant demandé.
    #[tokio::test]
    async fn git_seul_prouve_que_deux_dossiers_sont_le_meme_projet() {
        let (_dir, repo) = project();
        let (a, b) = (create(&text(&repo), "a").await.unwrap().folder, create(&text(&repo), "b").await.unwrap().folder);
        let main = text(&repo);
        for (x, y) in [(&main, &a), (&a, &main), (&a, &b)] {
            assert!(same_folder(x, y), "{x} {y}");
        }
        // Le même sous-dossier, et lui seul.
        assert!(same_folder(&text(&repo.join("web")), &format!("{a}/web")));
        assert!(!same_folder(&main, &format!("{a}/web")) && !same_folder(&main, "/nulle/part"));

        // Un autre dépôt au même nom, puis un lien recopié, à la place d'une copie disparue.
        let link = std::fs::read_to_string(Path::new(&b).join(".git")).unwrap();
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::create_dir(&a).unwrap();
        git(Path::new(&a), &["init", "-q"]);
        assert!(!same_folder(&main, &a) && same_folder(&main, &b));
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::create_dir(&a).unwrap();
        std::fs::write(Path::new(&a).join(".git"), link).unwrap();
        assert!(!same_folder(&main, &a));

        // Un dépôt rangé à part, comme celui d'un sous-module : `.git` y est aussi un fichier.
        let apart = repo.with_file_name("module");
        git(repo.parent().unwrap(), &["init", "-q", "--separate-git-dir", &text(&repo.with_file_name("range")), &text(&apart)]);
        git(&apart, &["commit", "-q", "--allow-empty", "-m", "un"]);
        let copy = create(&text(&apart), "c").await.unwrap().folder;
        assert!(same_folder(&text(&apart), &copy) && !same_folder(&main, &copy));
    }

    /// Une session ouverte par un lien travaille dans le même dossier.
    #[cfg(unix)]
    #[tokio::test]
    async fn un_lien_vers_le_worktree_compte_comme_lui() {
        let (dir, repo) = project();
        let made = create(&text(&repo), "active").await.unwrap();
        let link = dir.path().join("raccourci");
        std::os::unix::fs::symlink(&made.folder, &link).unwrap();
        for working in [text(&link), text(&link.join("web"))] {
            assert_eq!(remove(&text(&repo), &made.folder, None, &[working]).await.unwrap(), Removal::InUse);
        }
        assert!(Path::new(&made.folder).exists());
        let elsewhere = [text(&repo), text(&dir.path().join("absent"))];
        assert_eq!(remove(&text(&repo), &made.folder, None, &elsewhere).await.unwrap(), Removal::Done { kept: None });
    }

    #[tokio::test]
    async fn refus_clairs_et_copies_a_ne_pas_toucher() {
        let (dir, repo) = project();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert!(list(&text(&plain)).await.unwrap_err().contains("is not in a Git repository"));
        git(&plain, &["init", "-q"]);
        assert!(create(&text(&plain), "x").await.unwrap_err().contains("has no commit yet"));
        assert!(list("/nulle/part").await.unwrap_err().contains("no longer exists"));

        // La copie principale et un dossier étranger ne se retirent pas, même forcés.
        assert!(remove(&text(&repo), &text(&repo), None, &[]).await.is_err());
        assert!(remove(&text(&repo), &text(&plain), None, &[]).await.is_err());
        assert!(repo.join("web/a.txt").exists() && plain.exists());

        // La copie détachée d'un harness reste à sa session ; celle de l'utilisateur est montrée.
        let (theirs, mine) = (dir.path().join("data/worktrees/desk-1"), dir.path().join("ailleurs"));
        git(&repo, &["worktree", "add", "-q", "--detach", &text(&theirs)]);
        git(&repo, &["worktree", "add", "-q", "-b", "perso", &text(&mine)]);
        let shown: Vec<_> = list(&text(&repo)).await.unwrap().entries.into_iter().map(|w| w.branch).collect();
        assert_eq!(shown, [Some("main".to_string()), Some("perso".to_string())]);

        let made = create(&text(&repo), "fige").await.unwrap();
        git(&repo, &["worktree", "lock", &made.folder]);
        assert!(remove(&text(&repo), &made.folder, None, &[]).await.unwrap_err().contains("locked"));
    }

    #[tokio::test]
    async fn un_sous_dossier_reste_le_dossier_de_travail() {
        let (_dir, repo) = project();
        let made = create(&text(&repo.join("web")), "front").await.unwrap();
        assert!(made.folder.ends_with("app.worktrees/front/web"), "{}", made.folder);
        let listing = list(&made.folder).await.unwrap();
        assert!(listing.entries.iter().all(|w| w.folder.ends_with("/web")));
        // Jamais commité, il manquerait à la copie : rien n'est créé.
        std::fs::create_dir(repo.join("neuf")).unwrap();
        std::fs::write(repo.join("neuf/b.txt"), "b\n").unwrap();
        assert!(create(&text(&repo.join("neuf")), "perdu").await.unwrap_err().contains("neuf isn’t committed"));
        assert!(!repo.with_file_name("app.worktrees").join("perdu").exists());
    }

    /// Les mêmes limites que le Kernel, sur les mêmes fichiers.
    #[tokio::test]
    async fn un_projet_trop_gros_se_voit_a_son_poids_ou_a_son_nombre() {
        let (_dir, repo) = project();
        let folder = text(&repo);
        assert!(!too_big_in_place(&folder).await);
        // Un fichier creux : son poids est annoncé, le disque n'en garde rien.
        let heavy = |path: &str| {
            let path = repo.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::File::create(&path).unwrap().set_len(IN_PLACE_BYTES).unwrap();
        };
        // Ignoré, ou dans un dossier de build : l'historique du Kernel ne le prend pas.
        heavy(".env.gros");
        heavy("web/target/image");
        assert!(!too_big_in_place(&folder).await);
        heavy("données.bin");
        assert!(too_big_in_place(&folder).await);
        assert!(!too_big_in_place(&text(&repo.join("web"))).await, "un sous-dossier se mesure seul");

        std::fs::remove_file(repo.join("données.bin")).unwrap();
        std::fs::create_dir(repo.join("lot")).unwrap();
        for n in 0..=IN_PLACE_FILES {
            std::fs::File::create(repo.join("lot").join(n.to_string())).unwrap();
        }
        assert!(too_big_in_place(&folder).await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn worktreeinclude_copie_les_reglages_ignores() {
        let (dir, repo) = project();
        std::fs::write(repo.join(".env"), "A=1\n").unwrap();
        std::fs::write(repo.join("web/.env.local"), "B=2\n").unwrap();
        std::fs::create_dir(repo.join("node_modules")).unwrap();
        std::fs::write(repo.join("node_modules/gros.js"), "x\n").unwrap();
        std::fs::write(repo.join("brouillon.txt"), "pas ignoré\n").unwrap();
        assert_eq!(create(&text(&repo), "sans").await.unwrap().copied, 0);

        // Seuls les fichiers nommés et ignorés partent ; un lien n'est pas suivi.
        std::os::unix::fs::symlink(dir.path(), repo.join(".env.lien")).unwrap();
        std::fs::write(repo.join(INCLUDE), ".env*\nbrouillon.txt\n").unwrap();
        let made = create(&text(&repo), "avec").await.unwrap();
        let path = Path::new(&made.folder);
        assert_eq!((made.copied, made.skipped), (2, vec![".env.lien".to_string()]));
        assert_eq!(std::fs::read_to_string(path.join("web/.env.local")).unwrap(), "B=2\n");
        assert!(!path.join("node_modules").exists() && !path.join("brouillon.txt").exists());
        // Copiés mais ignorés : la copie reste propre et se retire sans accord.
        assert_eq!(remove(&text(&repo), &made.folder, None, &[]).await.unwrap(), Removal::Done { kept: None });
    }
}
