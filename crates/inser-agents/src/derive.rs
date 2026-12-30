//! Ce que le mode Agents montre en plus du contrat termorcharness, dérivé de son état (port de
//! `derive.ts`) : état d'affichage, colonne du Board, titre, dépôt, ancienneté, arbre des
//! changements. Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::cmp::Ordering;
use std::collections::HashSet;

use crate::catalog::folder_key;
use crate::compose::attachments::split_attachments;
use crate::harness::{Card, Changes, DiffLine, Entry, FileChange, Role, TaskState, TaskView, Block};

/// État d'affichage d'une tâche (première règle qui s'applique) : carte ouverte → `Needs` ;
/// `failed` → `Failed` ; `starting` / `running` → `Working` ; `idle` → `Idle` ; `closed` → `Closed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayState {
    Needs,
    Failed,
    Working,
    Idle,
    Closed,
}

impl DisplayState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Needs => "needs",
            Self::Failed => "failed",
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Closed => "closed",
        }
    }
}

pub fn display_state(state: TaskState, has_open_card: bool) -> DisplayState {
    if has_open_card && state != TaskState::Closed {
        return DisplayState::Needs;
    }
    match state {
        TaskState::Failed => DisplayState::Failed,
        TaskState::Starting | TaskState::Running => DisplayState::Working,
        TaskState::Idle => DisplayState::Idle,
        TaskState::Closed => DisplayState::Closed,
    }
}

/// Colonnes du Board, dans l'ordre : En cours, Attend ta réponse, Terminé, Échec (jamais `Closed`).
pub type Column = DisplayState;
pub const COLUMNS: [Column; 4] = [DisplayState::Working, DisplayState::Needs, DisplayState::Idle, DisplayState::Failed];

/// Colonne d'une tâche ; une tâche fermée n'est pas sur le Board (compteur en pied).
pub fn board_column(display: DisplayState) -> Option<Column> {
    (display != DisplayState::Closed).then_some(display)
}

/// Compare deux chaînes en lisant leurs nombres comme des nombres (`card-2` < `card-10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                let mut m = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let ord = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Comparaison de libellés à la manière de `localeCompare` : sans casse, puis à l'identique.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    crate::search::fold_chars(a).cmp(&crate::search::fold_chars(b)).then_with(|| a.cmp(b))
}

/// Cartes ouvertes d'une tâche, dans l'ordre de leur id (`card-N`).
pub fn cards_of<'a>(cards: impl IntoIterator<Item = &'a Card>, task_id: &str) -> Vec<Card> {
    let mut out: Vec<Card> = cards.into_iter().filter(|c| c.task_id == task_id).cloned().collect();
    out.sort_by(|a, b| natural_cmp(&a.id, &b.id));
    out
}

/// Formes réservées à l'affichage. Conserver les valeurs brutes pour la recherche,
/// le tri, la copie, l'édition et les échanges avec le harness.
pub use crate::harness::{escape_invisible_message as shown_title, escape_invisible_text as shown_project};

/// Titre : la première consigne de l'utilisateur (première ligne, sans la liste des fichiers
/// joints qu'y ajoute le harness ; un message de fichiers seuls : leurs noms), sinon l'identifiant.
/// Un objectif (`/goal …`) se titre par l'objectif lui-même.
pub fn task_title(task_id: &str, entries: Option<&[Entry]>) -> String {
    for entry in entries.unwrap_or_default() {
        if entry.role != Role::User {
            continue;
        }
        for block in &entry.content {
            let Block::Text { text } = block else { continue };
            if text.trim().is_empty() {
                continue;
            }
            let (text, files) = split_attachments(text);
            let line = text.trim().split('\n').next().unwrap_or("").to_string();
            if !line.is_empty() {
                let stripped = strip_goal(&line);
                return if stripped.is_empty() { line } else { stripped.to_string() };
            }
            if !files.is_empty() {
                return files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
            }
        }
    }
    task_id.to_string()
}

/// Un titre provisoire (le premier message) tient en 50 caractères, comme dans T3 Code.
pub const PROVISIONAL_TITLE_CHARS: usize = 50;

/// `title` coupé à [`PROVISIONAL_TITLE_CHARS`] caractères, suivi de « … » s'il l'est.
pub fn provisional_title(title: &str) -> String {
    match title.char_indices().nth(PROVISIONAL_TITLE_CHARS) {
        Some((end, _)) => format!("{}…", title[..end].trim_end()),
        None => title.to_owned(),
    }
}

/// `line` sans un `/goal` de tête (casse indifférente) suivi de blancs.
fn strip_goal(line: &str) -> &str {
    if let Some((prefix, rest)) = line.split_at_checked("/goal".len())
        && prefix.eq_ignore_ascii_case("/goal")
    {
        let trimmed = rest.trim_start();
        if trimmed.len() < rest.len() {
            return trimmed;
        }
    }
    line
}

/// `\` → `/`, sans séparateur final.
pub(crate) fn norm(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Les dépôts de démonstration du harness simulé (`MOCK_REPOS` de `harness/mock.ts`) : leur nom
/// et leur place en tête des dépôts proposés, comme dans l'original.
pub const MOCK_REPO_NAMES: [(&str, &str); 3] =
    [("C:/Projets/inser", "inser"), ("C:/Projets/termorcharness", "termorcharness"), ("C:/Projets/atelier-api", "atelier-api")];

/// Nom court d'un dépôt : le dernier segment du chemin, avec sa casse d'origine.
pub fn repo_name(path: &str) -> String {
    let normed = norm(path);
    match normed.rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_string(),
        _ => path.to_string(),
    }
}

/// Un dossier de `<projet>.worktrees/<nom>` : le chemin correspondant dans le projet, et `<nom>`.
/// La forme du chemin suffit (`inser_core::git::worktrees`) : aucune lecture, même à distance.
pub fn worktree_of(path: &str) -> Option<(String, String)> {
    let path = norm(path);
    let (project, rest) = path.split_once(&format!("{}/", inser_core::git::worktrees::SIBLING))?;
    if project.is_empty() || project.ends_with('/') {
        return None;
    }
    let (name, inside) = rest.split_once('/').unwrap_or((rest, ""));
    let folder = if inside.is_empty() { project.to_string() } else { format!("{project}/{inside}") };
    (!name.is_empty()).then(|| (folder, name.to_string()))
}

/// Une copie que le harness a faite pour une session (`<projet>.worktrees/kernel-<tâche>`,
/// `bash-<session>`) : le dossier du projet dont elle vient. Elle part avec sa session, donc n'est
/// jamais le projet d'une autre. Un worktree de `/wt` n'en est pas une, même nommé « kernel-… ».
pub fn harness_copy(path: &str) -> Option<String> {
    let (project, name) = worktree_of(path)?;
    let of_kernel = inser_core::git::worktrees::kernel_copy_name(&name);
    // Pour retrouver le projet, reconnaître aussi les anciens suffixes des sous-agents.
    let of_bash = name.get(.."bash-".len() + 36).is_some_and(inser_core::git::worktrees::bash_copy_name);
    (of_kernel || of_bash).then_some(project)
}

/// Le projet où une session de plus peut travailler : celui d'une copie faite par le harness, sinon
/// le dossier même, worktree de `/wt` compris.
pub fn session_project(path: String) -> String {
    harness_copy(&path).unwrap_or(path)
}

/// Comment nommer une copie faite par le harness ; son nom de dossier ne dit rien.
pub fn copy_label() -> &'static str {
    tr("project copy", "copie de projet")
}

/// Le projet d'un dossier de travail : lui-même, ou celui dont il est un worktree.
pub fn project_folder(path: &str) -> String {
    worktree_of(path).map_or_else(|| path.to_string(), |(project, _)| project)
}

/// Le même dossier d'un même projet, dans une copie de travail ou une autre.
pub fn same_project(a: &str, b: &str) -> bool {
    let key = |path: &str| crate::catalog::folder_key(&project_folder(path));
    key(a) == key(b)
}

/// Le nom d'un dossier de travail : son projet, suivi du worktree s'il en est un.
pub fn place_name(path: &str) -> String {
    match worktree_of(path) {
        Some((project, name)) => {
            let name = if harness_copy(path).is_some() { copy_label() } else { &name };
            format!("{} · {name}", shown_project(&repo_name(&project)))
        }
        None => shown_project(&repo_name(path)),
    }
}

/// Une tâche sans projet : son dossier est celui que le harness lui a créé (`sessions/<tâche>`).
pub fn is_loose(task_id: &str, repo: &str) -> bool {
    // Sans dossier encore (vue provisoire d'une session sans projet) : sans projet.
    repo.is_empty() || norm(repo).to_lowercase().ends_with(&format!("/sessions/{task_id}").to_lowercase()) || review_copy(repo)
}

/// La copie figée d'une PR relue par un agent (`agent-review/<profil>/r-…/base`) : jamais un projet.
fn review_copy(repo: &str) -> bool {
    let repo = norm(repo);
    let mut parts = repo.rsplit('/');
    parts.next() == Some("base") && parts.next().is_some_and(|id| id.starts_with("r-")) && parts.nth(1) == Some("agent-review")
}

/// Un dépôt proposé à la création.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownRepo {
    pub path: String,
    pub name: String,
}

/// Liste de démonstration historique. Dans l'application, utiliser [`crate::store::AgentsStore::known_repos`].
pub fn known_repos(tasks: &[TaskView], added: &[String]) -> Vec<KnownRepo> {
    project_repos(tasks, added, true)
}

/// Dossiers des tâches puis projets ajoutés, même sans session. Seule la clé de dédoublonnage
/// est normalisée : le chemin retenu est celui de la machine.
pub(crate) fn project_repos<'a>(
    tasks: impl IntoIterator<Item = &'a TaskView>,
    added: &'a [String],
    demo: bool,
) -> Vec<KnownRepo> {
    let mut seen = HashSet::new();
    let sessions = tasks.into_iter().filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| t.repo.as_str());
    MOCK_REPO_NAMES.iter()
        .filter(|_| demo)
        .map(|(path, _)| *path)
        .chain(sessions)
        .chain(added.iter().map(String::as_str))
        .filter(|path| !path.trim().is_empty())
        // Un worktree n'est pas un projet de plus.
        .map(project_folder)
        .filter(|path| seen.insert(folder_key(path)))
        .map(|path| KnownRepo { name: repo_name(&path), path })
        .collect()
}

/// Création d'une tâche, lue dans son identifiant `desk-<ms>-…` ; `None` si absente.
pub fn created_at(task_id: &str) -> Option<i64> {
    let rest = task_id.strip_prefix("desk-")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 10 || !rest[digits.len()..].starts_with('-') {
        return None;
    }
    digits.parse().ok()
}

/// Ancienneté compacte : « maintenant », « 3m », « 2h », « 4j ».
pub fn ago(since: Option<i64>, now: i64) -> String {
    let Some(since) = since else { return String::new() };
    let min = (now - since).max(0) / 60_000;
    if min < 1 {
        return tr("now", "maintenant").into();
    }
    if min < 60 {
        return format!("{min}m");
    }
    let h = min / 60;
    if h < 24 { format!("{h}h") } else { tr_format!("{}d", "{}j", h / 24) }
}

/// Dernière activité d'une tâche : l'heure de sa dernière entrée, sinon sa création.
pub fn last_activity(task_id: &str, entries: Option<&[Entry]>) -> Option<i64> {
    let last = entries.and_then(|e| e.last()).map_or(0, |e| e.ts_ms);
    if last > 0 { Some(last) } else { created_at(task_id) }
}

/// Liste des sessions (AC-1.2) : la plus récemment active d'abord, stable sinon ; sans date, à la fin.
/// `entries_of` : le transcript connu d'une tâche.
pub fn by_activity<'a>(tasks: &[TaskView], entries_of: impl Fn(&str) -> Option<&'a [Entry]>) -> Vec<TaskView> {
    let mut keyed: Vec<(i64, TaskView)> =
        tasks.iter().map(|t| (last_activity(&t.task_id, entries_of(&t.task_id)).unwrap_or(i64::MIN), t.clone())).collect();
    keyed.sort_by_key(|k| std::cmp::Reverse(k.0));
    keyed.into_iter().map(|(_, t)| t).collect()
}

/// La plus récente d'abord (selon l'identifiant), stable sinon.
pub fn newest_first<'a>(tasks: impl IntoIterator<Item = &'a TaskView>) -> Vec<TaskView> {
    let mut out: Vec<TaskView> = tasks.into_iter().cloned().collect();
    out.sort_by_key(|t| std::cmp::Reverse(created_at(&t.task_id).unwrap_or(0)));
    out
}

/// Fusionne des entrées dans un transcript, en ignorant les `seq` déjà présents. Ordre final :
/// `seq` croissant. `None` : rien de nouveau (l'original rendait le même tableau).
pub fn merge_entries(existing: &[Entry], incoming: &[Entry]) -> Option<Vec<Entry>> {
    let mut out = existing.to_vec();
    out.sort_by_key(|e| e.seq);
    merge_entries_into(&mut out, incoming).then_some(out)
}

/// Le store garde ses entrées triées. Le cas courant est un lot plus récent : seuls ses blocs
/// sont copiés. Une lecture qui chevauche le flux conserve la première version de chaque séquence.
pub(crate) fn merge_entries_into(existing: &mut Vec<Entry>, incoming: &[Entry]) -> bool {
    let Some(first) = incoming.first() else { return false };
    if existing.last().is_none_or(|e| e.seq < first.seq) && incoming.windows(2).all(|pair| pair[0].seq < pair[1].seq) {
        existing.extend_from_slice(incoming);
        return true;
    }
    if incoming.len() == 1 {
        let Err(at) = existing.binary_search_by_key(&first.seq, |e| e.seq) else { return false };
        existing.insert(at, first.clone());
        return true;
    }
    let before = existing.len();
    let mut known: HashSet<_> = existing.iter().map(|e| e.seq).collect();
    existing.extend(incoming.iter().filter(|e| known.insert(e.seq)).cloned());
    if existing.len() == before {
        return false;
    }
    existing.sort_unstable_by_key(|e| e.seq);
    true
}

/// Un lot de sous-agents part : le moteur a fini d'écrire leurs consignes. Le Kernel l'annonçait par un
/// aperçu de réflexion que rien d'autre ne remplace.
pub fn delegates(entries: &[Entry]) -> bool {
    entries.iter().flat_map(|e| &e.content).any(|b| match b {
        Block::ToolUse { name, .. } => name == "delegate",
        Block::Agent { step, .. } => step == "started",
        _ => false,
    })
}

/// Une entrée qui remplace l'aperçu `delta` en cours : texte, plan ou raisonnement définitif.
pub fn ends_delta(entries: &[Entry]) -> bool {
    entries.iter().any(|e| {
        e.role != Role::User && e.content.iter().any(|b| b.message_text().is_some() || matches!(b, Block::Reasoning { .. }))
    })
}

// ---------- changements ----------

/// Un dépôt Git imbriqué ou un sous-module, pas un fichier : seuls ses commits sont connus, et pas toujours.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repository {
    pub old: Option<String>,
    pub new: Option<String>,
}

impl Repository {
    /// Les lignes `Subproject commit <oid>` que git montre d'un tel dépôt : retirée, ajoutée, ou les deux.
    /// `None` : ce sont celles d'un fichier.
    pub fn read<'a>(lines: impl IntoIterator<Item = (Option<u32>, Option<u32>, &'a str)>) -> Option<Self> {
        let mut out = Self::default();
        for (old, new, text) in lines {
            let commit = text.strip_prefix("Subproject commit ")?;
            let commit = commit.strip_suffix("-dirty").unwrap_or(commit);
            let side = match (old, new) {
                (Some(1), None) => &mut out.old,
                (None, Some(1)) => &mut out.new,
                _ => return None,
            };
            if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) || side.replace(commit.into()).is_some() {
                return None;
            }
        }
        (out != Self::default()).then_some(out)
    }
}

/// Le dépôt que `file` désigne. Bash finit son chemin par `/` et n'en montre rien ; le Kernel, comme tous deux
/// pour un sous-module, en montre le commit à la place des lignes.
pub fn repository(file: &FileChange) -> Option<Repository> {
    if file.path.ends_with('/') {
        return Some(Repository::default());
    }
    let side = |n: Option<i64>| n.and_then(|n| u32::try_from(n).ok());
    Repository::read(file.lines.iter().map(|l| (side(l.a), side(l.b), l.text.as_str()))).filter(|_| !file.binary)
}

/// Le chemin d'un fichier changé, tel qu'on le montre et le copie : celui d'un dépôt imbriqué perd sa barre.
pub fn changed_path(path: &str) -> &str {
    path.strip_suffix('/').unwrap_or(path)
}

/// Les listes et confirmations n'ont pas besoin de dupliquer le contenu des diffs.
pub fn file_summary(file: &FileChange) -> FileChange {
    FileChange {
        old_path: file.old_path.clone(),
        path: file.path.clone(),
        status: file.status,
        add: file.add,
        del: file.del,
        binary: file.binary,
        lines: Vec::new(),
    }
}

pub fn changes_summary(data: &Changes) -> Changes {
    Changes {
        roots: None,
        state: data.state,
        repo: data.repo.clone(),
        base: data.base.clone(),
        checkpoint: data.checkpoint.clone(),
        applied: data.applied.clone(),
        apply_recovery: data.apply_recovery.clone(),
        assembly_recovery: data.assembly_recovery.clone(),
        files: data.files.iter().map(file_summary).collect(),
        truncated: data.truncated,
    }
}

/// Nœud de l'arbre des fichiers modifiés : un dossier a des `children`, un fichier un `file`.
#[derive(Debug, Clone, PartialEq)]
pub struct FileNode {
    pub id: String,
    pub name: String,
    pub file: Option<FileChange>,
    pub children: Option<Vec<FileNode>>,
}

impl FileNode {
    pub fn is_dir(&self) -> bool {
        self.children.is_some()
    }
}

/// Le checkpoint encore à relire (US36, « résultats à vérifier ») : des fichiers changés et un
/// checkpoint que le dépôt n'a pas encore appliqué. Sa valeur sert de révision à l'attention.
pub fn review_checkpoint(data: &Changes) -> Option<&str> {
    if data.state != crate::harness::ChangesState::Ready || data.files.is_empty() {
        return None;
    }
    data.checkpoint.as_deref().filter(|c| data.applied.as_deref() != Some(*c))
}

/// Arbre des chemins modifiés : dossiers d'abord, puis fichiers, par ordre alphabétique.
pub fn file_tree(files: &[FileChange]) -> Vec<FileNode> {
    let mut root: Vec<FileNode> = Vec::new();
    for file in files {
        let parts: Vec<&str> = changed_path(&file.path).split('/').collect();
        let mut level = &mut root;
        for (i, name) in parts.iter().enumerate() {
            let id = parts[..=i].join("/");
            let last = i == parts.len() - 1;
            let at = match level.iter().position(|c| c.id == id && c.is_dir() == !last) {
                Some(at) => at,
                None => {
                    level.push(FileNode {
                        id,
                        name: name.to_string(),
                        file: last.then(|| file.clone()),
                        children: (!last).then(Vec::new),
                    });
                    level.len() - 1
                }
            };
            match level[at].children.as_mut() {
                Some(children) => level = children,
                None => break,
            }
        }
    }
    fn sort(list: &mut [FileNode]) {
        for n in list.iter_mut() {
            if let Some(children) = n.children.as_mut() {
                sort(children);
            }
        }
        list.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then_with(|| locale_cmp(&a.name, &b.name)));
    }
    sort(&mut root);
    root
}

/// Identifiants de tous les dossiers d'un arbre (pour tout déplier).
pub fn folder_ids(nodes: &[FileNode]) -> Vec<String> {
    nodes
        .iter()
        .flat_map(|n| match &n.children {
            Some(children) => std::iter::once(n.id.clone()).chain(folder_ids(children)).collect(),
            None => Vec::new(),
        })
        .collect()
}

/// Une ligne de diff ouvre un nouveau hunk : saut de numérotation par rapport à la précédente.
pub fn hunk_start(lines: &[DiffLine], i: usize) -> bool {
    if i == 0 || i >= lines.len() {
        return false;
    }
    let cur = &lines[i];
    let last = |a_side: bool| lines[..i].iter().rev().find_map(|l| if a_side { l.a } else { l.b });
    let jump = |p: Option<i64>, c: Option<i64>| matches!((p, c), (Some(p), Some(c)) if c != p + 1);
    jump(last(true), cur.a) || jump(last(false), cur.b)
}

/// Totaux `+add −del` d'un ensemble de fichiers ; le commit d'un dépôt Git n'est pas une ligne.
pub fn totals(files: &[FileChange]) -> (u64, u64) {
    files.iter().filter(|f| repository(f).is_none()).fold((0, 0), |(a, d), f| (a + u64::from(f.add), d + u64::from(f.del)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{DiffKind, FileStatus, RequestKind};

    /// Un worktree appartient à son projet, sous-dossier compris ; le reste ne change pas.
    #[test]
    fn un_worktree_se_range_sous_son_projet() {
        let of = |path: &str| worktree_of(path);
        assert_eq!(of("/dev/app.worktrees/essai"), Some(("/dev/app".into(), "essai".into())));
        assert_eq!(of("C:\\dev\\app.worktrees\\essai\\web\\"), Some(("C:/dev/app/web".into(), "essai".into())));
        for path in ["/dev/app", "/dev/app.worktrees", "/dev/app.worktrees/", "/dev/.worktrees/essai", "/dev/worktrees/essai", ""] {
            assert_eq!(of(path), None, "{path}");
            assert_eq!(project_folder(path), path);
        }
        assert_eq!((place_name("/dev/app.worktrees/essai"), place_name("/dev/app")), ("app · essai".into(), "app".into()));
        // Une copie du harness n'est pas un worktree de `/wt` : elle n'est le projet de personne.
        let kernel = "/dev/app.worktrees/kernel-desk-1798224300000-169797603a7c";
        let bash = "/dev/app.worktrees/bash-0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34";
        for copy in [kernel, bash, &format!("{bash}-agents-1"), &kernel.replace("kernel-desk-", "KERNEL-DESK-"), &bash.replace("bash-", "BASH-")] {
            assert_eq!(harness_copy(copy).as_deref(), Some("/dev/app"), "{copy}");
            assert_eq!(session_project(copy.into()), "/dev/app");
            assert_eq!(place_name(copy), "app · project copy");
        }
        assert_eq!(harness_copy(&format!("{kernel}/web")).as_deref(), Some("/dev/app/web"));
        for mine in ["/dev/app.worktrees/essai", "/dev/app.worktrees/kernel-fix", "/dev/app.worktrees/bash-essai", "/dev/app"] {
            assert_eq!(harness_copy(mine), None, "{mine}");
            assert_eq!(session_project(mine.into()), mine);
        }
        let tasks = [view("a", "/dev/app.worktrees/essai"), view("b", "/dev/app")];
        let repos: Vec<String> = project_repos(&tasks, &[], false).into_iter().map(|r| r.path).collect();
        assert_eq!(repos, ["/dev/app"]);
        assert_eq!(crate::search::project_key("a", &tasks[0].repo), crate::search::project_key("b", &tasks[1].repo));
        let groups = crate::search::project_groups(&tasks, &crate::catalog::Catalog::default(), &[]);
        assert_eq!((groups.len(), groups[0].path.as_deref(), groups[0].listed.len()), (1, Some("/dev/app"), 2));
    }

    fn view(task_id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: task_id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    fn text_entry(seq: i64, ts_ms: i64, role: Role, text: &str) -> Entry {
        Entry { v: 1, seq, ts_ms, turn: None, role, message: None, content: vec![Block::text(text)], origin: None }
    }

    // « état d'affichage : carte > échec > en cours > idle > fermée »
    #[test]
    fn un_titre_provisoire_tient_en_cinquante_caracteres() {
        assert_eq!(provisional_title("hello"), "hello");
        let exact = "é".repeat(PROVISIONAL_TITLE_CHARS);
        assert_eq!(provisional_title(&exact), exact);
        assert_eq!(
            provisional_title("crée moi un dossier hono-api-ecommerce et crée moi derrière une api"),
            "crée moi un dossier hono-api-ecommerce et crée moi…"
        );
    }

    #[test]
    fn display_state_order() {
        use DisplayState::*;
        assert_eq!(display_state(TaskState::Running, true), Needs);
        assert_eq!(display_state(TaskState::Failed, true), Needs);
        assert_eq!(display_state(TaskState::Failed, false), Failed);
        assert_eq!(display_state(TaskState::Starting, false), Working);
        assert_eq!(display_state(TaskState::Running, false), Working);
        assert_eq!(display_state(TaskState::Idle, false), Idle);
        assert_eq!(display_state(TaskState::Closed, false), Closed);
        assert_eq!(display_state(TaskState::Closed, true), Closed);
    }

    // « colonnes du Board : quatre, une tâche fermée hors Board »
    #[test]
    fn board_columns() {
        use DisplayState::*;
        assert_eq!(COLUMNS, [Working, Needs, Idle, Failed]);
        for c in COLUMNS {
            assert_eq!(board_column(c), Some(c));
        }
        assert_eq!(board_column(Closed), None);
    }

    // « titre : première consigne de l'utilisateur, sinon l'identifiant » (partie sans mock)
    #[test]
    fn title_from_first_instruction() {
        assert_eq!(task_title("desk-1-abc", Some(&[])), "desk-1-abc");
        let goal = [text_entry(1, 0, Role::User, "/goal Crée NOTES.md")];
        assert_eq!(task_title("desk-2-abc", Some(&goal)), "Crée NOTES.md");
        assert_eq!(task_title("desk-1-abc", None), "desk-1-abc");
        let multi = [text_entry(1, 0, Role::User, "  Ligne un\nLigne deux")];
        assert_eq!(task_title("x", Some(&multi)), "Ligne un");
    }

    #[test]
    fn titre_utf8_et_prefixe_objectif() {
        for (message, title) in [
            ("Gardé pour demain", "Gardé pour demain"),
            ("中文测试", "中文测试"),
            ("Test🚀", "Test🚀"),
            ("/GoAl  Écrire un test", "Écrire un test"),
            ("/goalé", "/goalé"),
        ] {
            let entries = [text_entry(1, 0, Role::User, message)];
            assert_eq!(task_title("x", Some(&entries)), title);
        }
    }

    fn demo() -> crate::harness::mock::MockHarness {
        use crate::harness::mock::{MockHarness, MockOptions};
        MockHarness::new(MockOptions { instant: true, live: false, ..MockOptions::default() })
    }

    // « les tâches de démonstration du mock tombent chacune dans une seule colonne (AC-1.7) »
    #[test]
    fn demo_tasks_one_column_each() {
        let snapshot = demo().snapshot();
        let asking: Vec<&str> = snapshot.cards.iter().map(|c| c.task_id.as_str()).collect();
        let columns: Vec<Option<Column>> = snapshot
            .tasks
            .iter()
            .map(|t| board_column(display_state(t.state, asking.contains(&t.task_id.as_str()))))
            .collect();
        let count = |c: Option<Column>| columns.iter().filter(|x| **x == c).count();
        assert_eq!(count(Some(DisplayState::Needs)), 1);
        assert_eq!(count(Some(DisplayState::Failed)), 1);
        assert_eq!(count(Some(DisplayState::Working)), 1);
        assert_eq!(count(Some(DisplayState::Idle)), 2);
        assert_eq!(count(None), 1);
    }

    // « titre : première consigne de l'utilisateur » (partie sur le transcript du mock)
    #[test]
    fn title_from_demo_transcript() {
        use crate::harness::{HarnessClient, TaskCall};
        let title = || {
            let mock = demo();
            let first = mock.snapshot().tasks[0].task_id.clone();
            let client = HarnessClient::new(mock);
            let entries = crate::harness::mock::MockHarness::block_on(client.transcript(TaskCall::new(first.clone()))).unwrap();
            task_title(&first, Some(&entries))
        };
        assert_eq!(title(), "The hub loses updates when the window reloads. Drop the closed channel cleanly.");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(title(), "Le hub perd les updates quand la fenêtre se recharge : oublie le canal fermé proprement.");
        });
    }

    // « dépôts : libellé du mock, sinon dernier segment »
    #[test]
    fn repos_names() {
        assert_eq!(repo_name("C:\\Projets\\termorcharness\\"), "termorcharness");
        assert_eq!(repo_name("D:/code/mon-projet"), "mon-projet");
        let names = |r: Vec<KnownRepo>| r.into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names(known_repos(&[view("x", "D:/code/autre")], &[])), ["inser", "termorcharness", "atelier-api", "autre"]);
        assert_eq!(
            names(known_repos(&[view("x", "D:/code/autre")], &["E:/neuf".into(), "d:\\code\\AUTRE".into()])),
            ["inser", "termorcharness", "atelier-api", "autre", "neuf"]
        );
    }

    #[test]
    fn projets_reels_sans_dossiers_fictifs() {
        assert!(project_repos([], &[], false).is_empty());
        let tasks = [view("a", "/Users/dev/Été"), view("b", "/data/sessions/b"), view("c", "")];
        let added = ["/Users/dev/Été/".into(), "/Users/dev/inser".into(), "C:\\Projets\\INSER".into()];
        let repos = project_repos(&tasks, &added, false);
        assert_eq!(
            repos.iter().map(|r| (r.path.as_str(), r.name.as_str())).collect::<Vec<_>>(),
            [("/Users/dev/Été", "Été"), ("/Users/dev/inser", "inser"), ("C:\\Projets\\INSER", "INSER")]
        );
    }

    // « ancienneté depuis l'identifiant de tâche »
    #[test]
    fn age_from_task_id() {
        assert_eq!(created_at("desk-1795942800000-abc123"), Some(1795942800000));
        assert_eq!(created_at("autre"), None);
        let t = 1795942800000;
        assert_eq!(ago(Some(t), t + 20_000), "now");
        assert_eq!(ago(Some(t), t + 5 * 60_000), "5m");
        assert_eq!(ago(Some(t), t + 3 * 3_600_000), "3h");
        assert_eq!(ago(Some(t), t + 50 * 3_600_000), "2d");
        assert_eq!(ago(None, t), "");
    }

    // « cartes d'une tâche, dans l'ordre numérique »
    #[test]
    fn cards_in_numeric_order() {
        let card = |id: &str, task: &str| Card {
            root: None,
            id: id.into(),
            task_id: task.into(),
            turn: 1,
            kind: RequestKind::Tool,
            name: "run_code".into(),
            summary: String::new(),
            input: serde_json::json!({}),
            groupable: true,
            taint: None,
            secret_request: None,
        };
        let cards = [card("card-10", "t1"), card("card-2", "t1"), card("card-3", "t2")];
        assert_eq!(cards_of(&cards, "t1").iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["card-2", "card-10"]);
    }

    // « fusion des entrées : seq déjà connus ignorés, ordre croissant »
    #[test]
    fn merge_ignores_known_seq() {
        let e = |seq, t: &str| text_entry(seq, 0, Role::Assistant, t);
        let base = vec![e(1, "a"), e(3, "c")];
        assert_eq!(merge_entries(&base, &[e(3, "c")]), None);
        let merged = merge_entries(&base, &[e(2, "b"), e(3, "c"), e(4, "d")]).unwrap();
        assert_eq!(merged.iter().map(|x| x.seq).collect::<Vec<_>>(), [1, 2, 3, 4]);
    }

    #[test]
    fn fusion_en_place_sans_doublon_dans_un_lot_ni_perte_du_flux() {
        let e = |seq, t: &str| text_entry(seq, 0, Role::Assistant, t);
        let mut entries = vec![e(4, "reçu pendant la lecture")];
        let original = entries[0].content.as_ptr();
        let lot = [e(3, "c"), e(1, "a"), e(3, "doublon"), e(4, "ancien")];
        assert!(merge_entries_into(&mut entries, &lot));
        assert!(!merge_entries_into(&mut entries, &lot));
        assert!(merge_entries_into(&mut entries, &[e(2, "b")]));
        assert!(merge_entries_into(&mut entries, &[e(5, "e"), e(6, "f")]));
        assert!(!merge_entries_into(&mut entries, &[]));
        assert_eq!(entries, [e(1, "a"), e(2, "b"), e(3, "c"), e(4, "reçu pendant la lecture"), e(5, "e"), e(6, "f")]);
        assert_eq!(entries[3].content.as_ptr(), original);
    }

    // « arbre des changements, totaux et hunks »
    #[test]
    fn tree_totals_hunks() {
        let f = |path: &str, add, del| FileChange { old_path: None, path: path.into(), status: FileStatus::M, add, del, binary: false, lines: vec![] };
        let tree = file_tree(&[f("src/b.ts", 1, 0), f("src/ui/a.tsx", 2, 1), f("README.md", 0, 3)]);
        assert_eq!(tree.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["src", "README.md"]);
        let src = tree[0].children.as_ref().unwrap();
        assert_eq!(src.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["ui", "b.ts"]);
        assert_eq!(folder_ids(&tree), ["src", "src/ui"]);
        assert_eq!(totals(&[f("a", 1, 2), f("b", 3, 4)]), (4, 6));
        // Un dépôt imbriqué est une feuille, que son chemin finisse par `/` ou non.
        for path in ["imbrique", "imbrique/", "libs/dépôt à part/"] {
            let tree = file_tree(&[f(path, 0, 0)]);
            let leaf = tree[0].children.as_ref().map_or(&tree[0], |c| &c[0]);
            assert_eq!((leaf.id.as_str(), leaf.is_dir()), (changed_path(path), false));
            assert!(!leaf.name.is_empty() && changed_path(path).ends_with(&leaf.name));
        }
        assert_eq!(totals(&[f("a", u32::MAX, 2), f("b", 1, 4)]), (u64::from(u32::MAX) + 1, 6));
        let l = |a, b, kind| DiffLine { a, b, kind, text: String::new() };
        let lines = [
            l(Some(10), Some(10), DiffKind::Context),
            l(Some(11), None, DiffKind::Del),
            l(None, Some(11), DiffKind::Add),
            l(Some(12), Some(12), DiffKind::Context),
            l(Some(40), Some(40), DiffKind::Context),
        ];
        assert_eq!((0..lines.len()).map(|i| hunk_start(&lines, i)).collect::<Vec<_>>(), [false, false, false, false, true]);
    }

    // « une session sans projet se reconnaît à son dossier de session, et n'est pas proposée comme projet »
    #[test]
    fn loose_session_is_recognized() {
        let loose = view("desk-1796040608651-294467", r"C:\termorcharness\sessions\desk-1796040608651-294467");
        let project = view("desk-1796040608652-aaaaaa", "C:/Projets/inser");
        assert!(is_loose(&loose.task_id, &loose.repo));
        assert!(!is_loose(&project.task_id, &project.repo));
        assert!(!is_loose("desk-1796040608651-ffffff", &loose.repo));
        let copy = "/Users/moi/Library/Application Support/inser/agent-review/kernel-ab/r-1796040608651-9ff37a/base";
        assert!(is_loose("desk-1796040608653-bbbbbb", copy) && !is_loose("desk-1796040608653-bbbbbb", "/dev/r-1/base"));
        let repos = known_repos(&[loose.clone(), project.clone()], &[]);
        assert!(!repos.iter().any(|r| r.path == loose.repo));
        assert!(repos.iter().any(|r| r.path == project.repo));
    }

    // « liste des sessions : la plus récemment active d'abord (dernière entrée, sinon création) »
    #[test]
    fn sessions_by_activity() {
        let (a, b, c) = ("desk-1795930000000-aaaaaa", "desk-1795931000000-bbbbbb", "desk-1795932000000-cccccc");
        let la = vec![text_entry(1, 1795930000500, Role::User, "x"), text_entry(2, 1795940000000, Role::User, "x")];
        assert_eq!(last_activity(a, Some(&la)), Some(1795940000000));
        assert_eq!(last_activity(b, Some(&[])), Some(1795931000000));
        assert_eq!(last_activity("autre", None), None);
        let empty: Vec<Entry> = vec![];
        let sorted = by_activity(&[view(b, "r"), view("autre", "r"), view(c, "r"), view(a, "r")], |id| {
            if id == a { Some(&la[..]) } else if id == b { Some(&empty[..]) } else { None }
        });
        assert_eq!(sorted.iter().map(|t| t.task_id.as_str()).collect::<Vec<_>>(), [a, c, b, "autre"]);
    }

    // « titre : sans la liste des fichiers joints ajoutée par le harness »
    #[test]
    fn title_without_attachment_list() {
        let list = "Files attached by the user, in the task folder:\n- .termorcharness-attachments/b/notes.txt";
        let e = [text_entry(1, 0, Role::User, &format!("Lis ceci\n\n{list}"))];
        assert_eq!(task_title("t", Some(&e)), "Lis ceci");
        let e = [text_entry(1, 0, Role::User, "Look at the files attached by the user, in the task folder:\n- .termorcharness-attachments/b/a.png")];
        assert_eq!(task_title("t", Some(&e)), "a.png");
    }
}
