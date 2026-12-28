//! Page « Nouvel onglet » de la colonne de droite (port de `review/home.ts`, V4, AC-4.1), d'après
//! Codescape (`review/workspace.rs`, `home_view`) : une recherche dans les fichiers de la session
//! et les tuiles des outils. Les fichiers sont lus par termorcharness (`harness_list_dir`), dossier
//! par dossier, à chaque nouvelle recherche, avec des bornes : inser ne lit jamais le disque lui-même.

use inser_core::i18n::tr;

use std::future::Future;

use crate::harness::{DirEntry, DirEntryKind, HarnessClient, TaskDir, TaskPathCall};
use crate::search::fold;

/// Ce que la page ouvre : ses tuiles, dans leur ordre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Terminal,
    Files,
    Changes,
    Side,
    Agents,
    Mission,
}

pub const TOOLS: [Tool; 6] = [Tool::Terminal, Tool::Files, Tool::Changes, Tool::Side, Tool::Agents, Tool::Mission];

impl Tool {
    /// `TOOL_LABEL`.
    pub fn label(self) -> &'static str {
        match self {
            Tool::Terminal => "Terminal",
            Tool::Files => tr("Files", "Fichiers"),
            Tool::Changes => tr("Changes", "Changements"),
            Tool::Side => tr("Side chat", "Chat latéral"),
            Tool::Agents => "Agents",
            Tool::Mission => "Mission",
        }
    }

    /// L'outil crée quelque chose dans la session (un shell dans son dossier, un chat qui part de
    /// son fil) : sans session, sa tuile est grisée et inerte. Les autres montrent leur état vide.
    pub fn needs_session(self) -> bool {
        matches!(self, Tool::Terminal | Tool::Side)
    }
}

/// Bornes de la lecture : entrées lues, dossiers ouverts, profondeur.
pub struct Walk {
    pub entries: usize,
    pub dirs: usize,
    pub depth: usize,
}

pub const WALK: Walk = Walk { entries: 4000, dirs: 300, depth: 8 };

/// Les chemins des fichiers d'une session, et si la lecture s'est arrêtée à une borne.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Walked {
    pub files: Vec<String>,
    pub cut: bool,
}

/// Parcourt le dossier de la session en largeur (dossiers ignorés et liens sautés) : chaque
/// dossier est une lecture `list(chemin)` (`harness_list_dir`, voir [`walk_task_files`]). Un refus
/// du harness arrête le parcours et est rendu tel quel.
pub async fn walk_files<F, Fut>(list: F) -> Result<Walked, String>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<TaskDir, String>>,
{
    let mut files = vec![];
    let cut = walk_entries(list, |entry| {
        if entry.kind == DirEntryKind::File {
            files.push(entry.path);
        }
    }).await?;
    Ok(Walked { files, cut })
}

async fn walk_entries<F, Fut>(mut list: F, mut visit: impl FnMut(DirEntry)) -> Result<bool, String>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<TaskDir, String>>,
{
    let mut queue = vec![String::new()];
    let (mut seen, mut opened, mut cut) = (0, 0, false);
    let mut depth = 0;
    while !queue.is_empty() && depth <= WALK.depth {
        let mut next = vec![];
        for dir in &queue {
            if opened >= WALK.dirs || seen >= WALK.entries {
                cut = true;
                break;
            }
            opened += 1;
            let listing = list(dir.clone()).await?;
            if listing.truncated {
                cut = true;
            }
            for entry in listing.entries {
                if seen == WALK.entries {
                    cut = true;
                    break;
                }
                seen += 1;
                if entry.kind == DirEntryKind::Symlink {
                    continue;
                }
                if entry.kind == DirEntryKind::Dir && !entry.ignored {
                    let (parent, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
                    if parent != dir || name != entry.name || name.eq_ignore_ascii_case(".git")
                        || !super::links::safe_repo_path(&entry.path)
                    {
                        continue;
                    }
                    next.push(entry.path.clone());
                }
                visit(entry);
            }
        }
        if cut {
            break;
        }
        if depth == WALK.depth && !next.is_empty() {
            cut = true;
        }
        queue = next;
        depth += 1;
    }
    Ok(cut)
}

/// [`walk_files`] par le harness : `harness_list_dir` de la tâche `task_id`.
pub async fn walk_task_files(client: HarnessClient, task_id: String) -> Result<Walked, String> {
    walk_files(|path| client.list_dir_for_index(TaskPathCall { task_id: task_id.clone(), path })).await
}

/// Même parcours borné que l'ouverture rapide, dossiers compris, sans chemins ignorés.
pub async fn walk_task_mentions(client: HarnessClient, task_id: String) -> Result<(Vec<DirEntry>, bool), String> {
    let mut entries = Vec::new();
    let cut = walk_entries(
        |path| client.list_dir_for_index(TaskPathCall { task_id: task_id.clone(), path }),
        |entry| if !entry.ignored { entries.push(entry) },
    ).await?;
    Ok((entries, cut))
}

/// Résultats d'une recherche, au plus.
pub const HITS_MAX: usize = 50;

/// Les fichiers dont le chemin contient chaque mot de la recherche (sans accents ni casse) : ceux
/// dont le nom contient le premier mot d'abord, puis les plus courts.
pub fn search_files<S: AsRef<str>>(files: &[S], query: &str) -> Vec<String> {
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let Some(first) = words.first() else { return vec![] };
    let name = |path: &str| fold(&path[path.rfind('/').map_or(0, |i| i + 1)..]);
    let mut hits: Vec<&str> = files.iter().map(AsRef::as_ref).filter(|p| {
        let text = fold(p);
        words.iter().all(|w| text.contains(w.as_str()))
    }).collect();
    hits.sort_by(|a, b| {
        (!name(a).contains(first.as_str()))
            .cmp(&!name(b).contains(first.as_str()))
            .then(a.chars().count().cmp(&b.chars().count()))
            .then(a.cmp(b))
    });
    hits.into_iter().take(HITS_MAX).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::DirEntry;
    use std::collections::HashMap;

    fn entry(path: &str, kind: DirEntryKind, ignored: bool) -> DirEntry {
        DirEntry { name: path.rsplit('/').next().unwrap_or(path).into(), path: path.into(), kind, ignored }
    }
    fn dir(entries: Vec<DirEntry>, truncated: bool) -> TaskDir {
        TaskDir { path: String::new(), entries, truncated }
    }

    /// « parcours en largeur : dossiers ignorés et liens sautés, chaque dossier lu une fois »
    #[test]
    fn parcours_en_largeur() {
        use DirEntryKind::*;
        let tree: HashMap<&str, Vec<DirEntry>> = HashMap::from([
            ("", vec![entry("src", Dir, false), entry("node_modules", Dir, true), entry("lien", Symlink, false), entry("README.md", File, false)]),
            ("src", vec![entry("src/app", Dir, false), entry("src/main.ts", File, false)]),
            ("src/app", vec![entry("src/app/cart.ts", File, false)]),
        ]);
        let mut asked = vec![];
        let walked = futures::executor::block_on(walk_files(|path| {
            asked.push(path.clone());
            let d = dir(tree.get(path.as_str()).cloned().unwrap_or_default(), false);
            async move { Ok(d) }
        }))
        .unwrap();
        assert_eq!(asked, ["", "src", "src/app"]);
        assert_eq!(walked, Walked { files: vec!["README.md".into(), "src/main.ts".into(), "src/app/cart.ts".into()], cut: false });
    }

    /// « parcours borné : il s'arrête et le dit »
    #[test]
    fn parcours_borne() {
        let huge = dir((0..=WALK.entries).map(|i| entry(&format!("{i}.txt"), DirEntryKind::File, false)).collect(), false);
        let walked = futures::executor::block_on(walk_files(|_| std::future::ready(Ok(huge.clone())))).unwrap();
        assert_eq!(walked.files.len(), WALK.entries);
        assert!(walked.cut);

        let mut n = 0;
        let walked = futures::executor::block_on(walk_files(|path| {
            n += 1;
            let p = |s: String| s.trim_start_matches('/').to_string();
            let d = dir(vec![entry(&p(format!("{path}/d{n}")), DirEntryKind::Dir, false), entry(&p(format!("{path}/d{n}b")), DirEntryKind::Dir, false)], false);
            async move { Ok(d) }
        }))
        .unwrap();
        assert!(walked.cut);
        assert!(n <= WALK.dirs);
        let truncated = futures::executor::block_on(walk_files(|_| async { Ok(dir(vec![entry("a.ts", DirEntryKind::File, false)], true)) })).unwrap();
        assert_eq!(truncated, Walked { files: vec!["a.ts".into()], cut: true });
    }

    /// « sans session : le terminal et le chat latéral ne s'ouvrent pas ; les autres montrent leur état vide »
    #[test]
    fn outils_sans_session() {
        let need: Vec<Tool> = TOOLS.iter().copied().filter(|t| t.needs_session()).collect();
        assert_eq!(need, [Tool::Terminal, Tool::Side]);
    }

    /// « recherche : chaque mot, sans accents ni casse ; le nom d'abord, puis les plus courts »
    #[test]
    fn recherche() {
        let files = ["src/app/cart.ts", "docs/Panier-Écran.md", "src/cart/index.ts", "src/app/checkout/cart-total.ts", "README.md"];
        assert!(search_files(&files, "").is_empty());
        assert_eq!(search_files(&files, "cart"), ["src/app/cart.ts", "src/app/checkout/cart-total.ts", "src/cart/index.ts"]);
        assert_eq!(search_files(&files, "ecran PANIER"), ["docs/Panier-Écran.md"]);
        assert_eq!(search_files(&files, "app total"), ["src/app/checkout/cart-total.ts"]);
    }
}
