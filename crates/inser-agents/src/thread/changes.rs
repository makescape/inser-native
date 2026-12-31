//! La carte des changements de la session (port de `thread/changes.ts`, AC-3.5), comme Codescape
//! (`thread/session_changes.rs`) : sous le dernier tour terminé, ni pendant un tour ni avec une
//! carte d'approbation ; huit fichiers au plus avec leurs +/−, puis « et N autres » ; le total
//! compte tous les fichiers. Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::derive::{changed_path, repo_name, repository, shown_project, totals};
use crate::harness::{Changes, ChangesState, FileChange};

/// US31 · T156 : versions des diffs et des contrôles, ancienneté et compatibilité.
pub mod versions;

pub const VISIBLE_FILES: usize = 8;

/// Un fichier de la carte. Un dépôt Git n'a pas de lignes à compter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardFile {
    /// Le chemin de destination pour ouvrir le fichier dans le bilan.
    pub path: String,
    /// Les deux chemins d'un renommage, uniquement pour l'affichage.
    pub label: String,
    pub add: u32,
    pub del: u32,
    pub repository: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangesCardView {
    pub heading: &'static str,
    pub title: String,
    pub files: Vec<CardFile>,
    pub more: usize,
    pub partial: bool,
    /// Session à droits par dossier : ce que la tâche a changé hors du projet.
    pub folders: Option<String>,
    pub add: u64,
    pub del: u64,
}

/// Le harness n'a pas pu donner tous les changements : le diff est trop gros, ou la session n'y est plus
/// isolable (Bash, après un `git pull`). Dit sous le fil et dans l'onglet Changements.
pub fn partial_text() -> &'static str {
    tr("Partial preview. The harness could not list every change.", "Aperçu incomplet. Le harness n'a pas pu donner tous les changements.")
}

/// Les fichiers changés dans les dossiers supplémentaires.
pub fn folder_files(changes: &Changes) -> usize {
    changes.roots.iter().flatten().map(|lane| lane.files.len()).sum()
}

/// Les lignes ajoutées et retirées, du projet et des dossiers supplémentaires : les mêmes fichiers que
/// le nombre affiché à côté.
pub fn all_lines(changes: &Changes) -> (u64, u64) {
    changes.roots.iter().flatten().map(|lane| totals(&lane.files)).fold(totals(&changes.files), |(a, d), (add, del)| (a + add, d + del))
}

/// L'hôte n'a pas tout donné, du projet ou d'un dossier supplémentaire : aucun total ne s'annonce.
pub fn incomplete(changes: &Changes) -> bool {
    changes.truncated || changes.roots.iter().flatten().any(|lane| lane.truncated)
}

/// Un fichier a bougé dans un dossier supplémentaire pendant un appel MCP, sans carte.
pub fn seen_during_mcp(changes: &Changes) -> bool {
    changes.roots.iter().flatten().any(|lane| !lane.observed.is_empty())
}

/// « client · 2 fichiers, docs · 1 fichier », ou « client · pendant un appel MCP ».
fn folders_text(changes: &Changes) -> Option<String> {
    let lanes = changes.roots.iter().flatten().filter(|lane| !lane.files.is_empty() || !lane.observed.is_empty());
    let lanes: Vec<_> = lanes.map(|lane| {
        let name = shown_project(&repo_name(&lane.root.path));
        match lane.files.len() {
            0 => tr_format!("{name} · during an MCP call", "{name} · pendant un appel MCP"),
            1 => tr_format!("{name} · 1 file", "{name} · 1 fichier"),
            n => tr_format!("{name} · {n} files", "{name} · {n} fichiers"),
        }
    }).collect();
    (!lanes.is_empty()).then(|| lanes.join(", "))
}

fn card_file(file: &FileChange) -> CardFile {
    let repository = repository(file).is_some();
    let (add, del) = if repository { (0, 0) } else { (file.add, file.del) };
    let path = changed_path(&file.path);
    let label = file.change_label();
    CardFile { path: path.into(), label, add, del, repository }
}

/// La carte, ou `None` : `done` (un tour est fini), `turning` (un tour tourne), `asking` (une carte attend).
pub fn changes_card(changes: Option<&Changes>, done: bool, turning: bool, asking: bool) -> Option<ChangesCardView> {
    let changes = changes?;
    if !done || turning || asking || changes.state != ChangesState::Ready {
        return None;
    }
    let folders = folders_text(changes);
    if changes.files.is_empty() && !changes.truncated && folders.is_none() {
        return None;
    }
    let count = changes.files.len();
    let (add, del) = totals(&changes.files);
    let title = match (changes.truncated, count) {
        (true, 0) => tr("Preview unavailable", "Aperçu indisponible").into(),
        (true, 1) => tr("1 file shown", "1 fichier affiché").into(),
        (true, _) => tr_format!("{count} files shown", "{count} fichiers affichés"),
        (false, 0) => tr("No file changed in the project", "Aucun fichier modifié dans le projet").into(),
        (false, 1) => tr("1 file changed", "1 fichier modifié").into(),
        (false, _) => tr_format!("{count} files changed", "{count} fichiers modifiés"),
    };
    Some(ChangesCardView {
        // Sans point enregistré, le dossier peut inclure des modifications antérieures au fil.
        heading: if changes.checkpoint.is_some() {
            tr("Session changes", "Changements de la session")
        } else if crate::review::files::compare::is_commit_id(&changes.base) {
            tr("Changes since the base commit", "Écarts avec le commit de base")
        } else {
            tr("Folder changes", "Changements du dossier")
        },
        title,
        files: changes.files.iter().take(VISIBLE_FILES).map(card_file).collect(),
        partial: changes.truncated,
        folders,
        more: count.saturating_sub(VISIBLE_FILES),
        add,
        del,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::FileStatus;

    fn changes(count: usize, state: ChangesState) -> Changes {
        Changes {
            roots: None,
            state,
            repo: "/depot".into(),
            base: "abc1234".into(),
            checkpoint: Some("def5678".into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: (0..count)
                .map(|i| FileChange { old_path: None, path: format!("src/{}.ts", i + 1), status: FileStatus::M, add: i as u32 + 1, del: 1, binary: false, lines: vec![] })
                .collect(),
            truncated: false,
        }
    }

    /// Un fichier accepté hors du projet n'est jamais dit « aucun changement ».
    #[test]
    fn dev_ins_96_les_dossiers_supplementaires_comptent_dans_la_session() {
        use inser_core::i18n::{Language, with_language};
        let mut data = changes(0, ChangesState::Ready);
        let lane = |name: &str, files: usize| serde_json::json!({
            "root": {"rootId": name, "path": format!("/w/{name}"), "primary": false, "state": "present"},
            "files": (0..files).map(|i| serde_json::json!({"path": format!("{i}.rs"), "status": "M", "add": 1, "del": 0, "binary": false, "lines": []})).collect::<Vec<_>>(),
            "drifted": [], "truncated": false, "seq": 1, "restoring": false
        });
        data.roots = serde_json::from_value(serde_json::json!([lane("client", 0), lane("docs", 0)])).unwrap();
        assert!(changes_card(Some(&data), true, false, false).is_none());
        data.roots = serde_json::from_value(serde_json::json!([lane("client", 1), lane("vide", 0), lane("docs", 2)])).unwrap();
        assert_eq!(folder_files(&data), 3);
        with_language(Language::French, || {
            let card = changes_card(Some(&data), true, false, false).unwrap();
            assert_eq!(card.title, "Aucun fichier modifié dans le projet");
            assert_eq!(card.folders.as_deref(), Some("client · 1 fichier, docs · 2 fichiers"));
        });
        // Écrit par un serveur MCP, sans carte : le fil le dit aussi.
        let mut seen = lane("client", 0);
        seen["observed"] = serde_json::json!([{"server": "s", "tool": "t", "files": ["a"], "partial": false}]);
        data.roots = serde_json::from_value(serde_json::json!([seen])).unwrap();
        assert!(seen_during_mcp(&data) && folder_files(&data) == 0);
        with_language(Language::French, || {
            let card = changes_card(Some(&data), true, false, false).unwrap();
            assert_eq!(card.folders.as_deref(), Some("client · pendant un appel MCP"));
        });
    }

    #[test]
    fn dev_ins_258_la_carte_preserve_le_chemin_et_echappe_son_libelle() {
        let mut data = changes(1, ChangesState::Ready);
        let file = &mut data.files[0];
        file.path = "première\nligne.txt".into();
        let card = card_file(file);
        assert_eq!(card.path, file.path);
        assert_eq!(card.label, r#""première\nligne.txt""#);
    }

    #[test]
    fn sans_point_la_carte_decrit_le_dossier_et_non_l_auteur_des_changements() {
        use inser_core::i18n::{Language, with_language};
        let heading = |data: &Changes| changes_card(Some(data), true, false, false).unwrap().heading;
        let mut data = changes(2, ChangesState::Ready);
        with_language(Language::French, || assert_eq!(heading(&data), "Changements de la session"));
        data.checkpoint = None;
        with_language(Language::English, || assert_eq!(heading(&data), "Changes since the base commit"));
        with_language(Language::French, || assert_eq!(heading(&data), "Écarts avec le commit de base"));
        data.base.clear();
        with_language(Language::French, || assert_eq!(heading(&data), "Changements du dossier"));
        data.base = "inconnue".into();
        with_language(Language::English, || assert_eq!(heading(&data), "Folder changes"));
    }

    /// « sous un tour terminé : le nombre de fichiers et le total »
    #[test]
    fn sous_un_tour_termine() {
        let card = changes_card(Some(&changes(1, ChangesState::Ready)), true, false, false).unwrap();
        assert_eq!(card.title, "1 file changed");
        assert_eq!((card.add, card.del, card.more, card.files.len()), (1, 1, 0, 1));
    }

    /// « huit fichiers au plus, mais le total les compte tous »
    #[test]
    fn huit_fichiers_au_plus() {
        let card = changes_card(Some(&changes(10, ChangesState::Ready)), true, false, false).unwrap();
        assert_eq!(card.title, "10 files changed");
        assert_eq!(card.files.last().unwrap().path, "src/8.ts");
        assert_eq!((card.add, card.del, card.more), (55, 10, 2));
    }

    /// « masquée pendant un tour, avec une carte d'approbation, sans tour fini, sans changement ou pas prêts »
    #[test]
    fn un_apercu_tronque_ne_vaut_pas_absence_de_changements() {
        let mut data = changes(0, ChangesState::Ready);
        data.truncated = true;
        let empty = changes_card(Some(&data), true, false, false).unwrap();
        assert!(empty.partial && empty.files.is_empty());
        assert_eq!(empty.title, "Preview unavailable");
        let mut data = changes(2, ChangesState::Ready);
        data.truncated = true;
        data.files[0].lines.push(crate::harness::DiffLine {
            a: None, b: Some(1), kind: crate::harness::DiffKind::Add, text: "une ligne".into(),
        });
        let card = changes_card(Some(&data), true, false, false).unwrap();
        assert_eq!(card.title, "2 files shown");
        assert!(card.partial && !card.files[0].repository);
    }

    #[test]
    fn un_depot_imbrique_n_ajoute_pas_de_ligne_a_la_carte() {
        let mut data = changes(2, ChangesState::Ready);
        let line = crate::harness::DiffLine {
            a: None, b: Some(1), kind: crate::harness::DiffKind::Add, text: format!("Subproject commit {}", "a".repeat(40)),
        };
        for (path, lines) in [("lib/module", vec![line]), ("lib/module/", vec![])] {
            data.files[0] = FileChange { old_path: None, path: path.into(), status: FileStatus::A, add: lines.len() as u32, del: 0, binary: false, lines };
            let card = changes_card(Some(&data), true, false, false).unwrap();
            assert_eq!(card.files[0], CardFile { path: "lib/module".into(), label: "lib/module".into(), add: 0, del: 0, repository: true });
            assert_eq!((card.files.len(), card.add, card.del), (2, 2, 1));
        }
    }

    #[test]
    fn masquee() {
        let two = changes(2, ChangesState::Ready);
        assert!(changes_card(Some(&two), true, true, false).is_none());
        assert!(changes_card(Some(&two), true, false, true).is_none());
        assert!(changes_card(Some(&two), false, false, false).is_none());
        assert!(changes_card(Some(&changes(0, ChangesState::Ready)), true, false, false).is_none());
        assert!(changes_card(Some(&changes(2, ChangesState::Starting)), true, false, false).is_none());
        assert!(changes_card(None, true, false, false).is_none());
    }
}
