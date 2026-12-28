//! Ce que dit le panneau Changements des bornes et des fichiers : bornes retenues, états explicites
//! (binaire, renommage, portion absente, non suivi), parties d'une portée locale. Pur.

use inser_agents::derive::Repository;
use inser_agents::harness::Changes;
use inser_agents::review::code_lines::{ChangeKind, Detail, DiffFile, Omission};
use inser_agents::review::files::compare::{DiffScope, ScopeState, TaskDiff, bound_text, is_commit_id, session_bounds};
use inser_core::git::compare::Part;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::Tokens;
use inser_ui::primitives::Lucide;

use crate::thread::timeline::mission_card::grouped;

/// Ce que le détail d'un fichier dit, quand ce ne sont pas (toutes) ses lignes.
pub fn detail_text(file: &DiffFile) -> Option<String> {
    let reason = |o: Omission| match o {
        Omission::Truncated => tr("the harness limited the diff", "le harness a limité le diff"),
        Omission::Limit => tr("the comparison limit was reached", "la limite de la comparaison est atteinte"),
        Omission::Unattributed => tr("the patch could not be matched to this file", "le patch n'a pas pu être rattaché à ce fichier"),
        Omission::TooLarge => tr("this new file is larger than 1 MiB", "ce nouveau fichier dépasse 1 Mio"),
        Omission::NotFile => tr("this is a link, a folder or a special file, never opened here", "c'est un lien, un dossier ou un fichier spécial, jamais ouvert ici"),
        Omission::Unreadable => tr("this new file could not be read", "ce nouveau fichier n'a pas pu être lu"),
        Omission::Remote => tr("this session's folder is on another machine", "le dossier de cette session est sur une autre machine"),
    };
    Some(match file.detail() {
        Detail::Lines => return None,
        Detail::Partial(Omission::Limit) if let Some(whole) = file.whole => {
            let (shown, all) = (grouped(file.rows.len() as u64), grouped(whole.lines as u64));
            tr_format!("First {shown} of {all} lines shown.", "Affichage coupé : {shown} des {all} lignes, depuis le début.")
        }
        Detail::Partial(o) => tr_format!("Partial diff: {}. Lines are missing.", "Diff partiel : {}. Des lignes manquent.", reason(o)),
        Detail::Omitted(o) => tr_format!("Lines not shown: {}.", "Lignes non affichées : {}.", reason(o)),
        Detail::Repository => match &file.repository {
            // Un sous-module avancé ou reculé : ses deux commits disent tout ce qui a changé.
            Some(Repository { old: Some(old), new: Some(new) }) => {
                let (old, new) = (short_oid(old), short_oid(new));
                tr_format!("Git repository, moved from commit {old} to {new}. Its files aren’t shown here.", "Dépôt Git, passé du commit {old} à {new}. Ses fichiers ne sont pas montrés ici.")
            }
            _ => tr("Git repository. Its files aren’t shown here.", "Dépôt Git. Ses fichiers ne sont pas montrés ici.").into(),
        },
        Detail::Binary => tr("Binary file: no text diff.", "Fichier binaire : pas de diff texte.").into(),
        Detail::Empty => tr("Empty file.", "Fichier vide.").into(),
        Detail::Conflicted => tr("Merge conflict: no diff shown.", "Conflit de fusion : aucun diff affiché.").into(),
        Detail::NoContentChange if matches!(file.change, ChangeKind::Renamed | ChangeKind::Copied) => {
            tr("Renamed without content change.", "Renommé sans changement de contenu.").into()
        }
        Detail::NoContentChange => tr("No line changed.", "Aucune ligne modifiée.").into(),
    })
}

/// Un commit, raccourci comme les bornes d'une portée.
fn short_oid(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

/// Ce qu'est un dépôt imbriqué ou un sous-module, à côté de son nom.
pub fn repository_text() -> &'static str {
    tr("Git repository", "Dépôt Git")
}

/// Un fichier dont toutes les lignes ne diffèrent que par leurs espaces, quand ils sont ignorés.
pub fn only_spaces_text() -> &'static str {
    tr("Only whitespace changed. Show whitespace changes to see it.", "Seuls des espaces ont changé. Montre les espaces pour les voir.")
}

/// Le nom d'un fichier dans la liste : les deux chemins d'un renommage quand l'ancien est connu.
pub fn file_title(file: &DiffFile) -> String {
    inser_agents::review::code_lines::display_path(&file.path, file.old_path.as_deref(), file.unknown_origin())
}

/// La partie d'une portée locale ; vide entre deux commits.
pub fn part_text(part: Option<Part>) -> &'static str {
    match part {
        Some(Part::Staged) => tr("Staged", "Indexé"),
        Some(Part::Unstaged) => tr("Modified", "Modifié"),
        Some(Part::Untracked) => tr("Untracked", "Non suivi"),
        Some(Part::Commits) | None => "",
    }
}

/// La nature d'un changement, en toutes lettres.
pub fn change_text(change: ChangeKind) -> &'static str {
    match change {
        ChangeKind::Added => tr("added", "ajouté"),
        ChangeKind::Modified => tr("modified", "modifié"),
        ChangeKind::Deleted => tr("deleted", "supprimé"),
        ChangeKind::Renamed => tr("renamed", "renommé"),
        ChangeKind::Copied => tr("copied", "copié"),
        ChangeKind::TypeChanged => tr("type changed", "type changé"),
        ChangeKind::Conflicted => tr("conflicted", "en conflit"),
        ChangeKind::Untracked => tr("untracked", "non suivi"),
    }
}

/// L'icône et la teinte d'un changement.
pub fn change_icon(change: ChangeKind, t: &Tokens) -> (Lucide, gpui_kit::Rgba) {
    match change {
        ChangeKind::Added => (Lucide::SquarePlus, t.git_added),
        ChangeKind::Modified | ChangeKind::TypeChanged => (Lucide::SquareDot, t.git_modified),
        ChangeKind::Deleted => (Lucide::SquareMinus, t.git_deleted),
        ChangeKind::Renamed | ChangeKind::Copied => (Lucide::SquareArrowRight, t.git_untracked),
        ChangeKind::Conflicted => (Lucide::SquareDot, t.git_conflict),
        ChangeKind::Untracked => (Lucide::SquarePlus, t.git_untracked),
    }
}

/// La lettre d'un changement, pour l'arbre.
pub fn change_letter(change: ChangeKind) -> &'static str {
    match change {
        ChangeKind::Added => "A",
        ChangeKind::Modified => "M",
        ChangeKind::Deleted => "D",
        ChangeKind::Renamed => "R",
        ChangeKind::Copied => "C",
        ChangeKind::TypeChanged => "T",
        ChangeKind::Conflicted => "!",
        ChangeKind::Untracked => "U",
    }
}

/// Les bornes retenues, ou l'état de la portée. `session` : `harness_changes`. C'est l'infobulle de
/// la portée, et un bandeau quand elle est indisponible ou en échec. `head` : le dernier commit du
/// dossier, pour dire quand un diff de session part de là.
pub fn bounds_text(diff: &TaskDiff, session: Option<&Changes>, head: Option<&str>) -> String {
    let pair = |base: &str, head: &str| tr_format!("{} → {}", "{} → {}", base, head);
    let scope = diff.scope.label();
    match &diff.state {
        // Sans point enregistré, le diff de session finit aux fichiers tels qu'ils sont.
        ScopeState::Session if session.is_some_and(|s| s.checkpoint.is_none() && is_commit_id(&s.base)) => {
            let base = session.map(|s| s.base.as_str()).unwrap_or_default();
            let from = if head == Some(base) { tr("last commit", "dernier commit") } else { tr("session base", "base de session") };
            let commit: String = base.chars().take(10).collect();
            tr_format!(
                "{} · {} · {} → working tree. Includes changes already present when the session started.",
                "{} · {} · {} → copie de travail. Inclut les modifications déjà présentes au départ.",
                scope, from, commit
            )
        }
        ScopeState::Session => match session.map(session_bounds) {
            Some(Ok((base, head))) => tr_format!("{} · {}", "{} · {}", scope, pair(&bound_text(&base), &bound_text(&head))),
            Some(Err(reason)) => tr_format!("{} · bounds unavailable: {}", "{} · bornes indisponibles : {}", scope, reason),
            None => tr_format!("{} · bounds unavailable", "{} · bornes indisponibles", scope),
        },
        ScopeState::Ready(view) => {
            let bounds = pair(&bound_text(&view.base), &bound_text(&view.head));
            if matches!(diff.scope, DiffScope::BranchFolder(_)) {
                return tr_format!(
                    "{} · {}. Includes untracked files unless ignored.",
                    "{} · {}. Inclut les fichiers non suivis, sauf ceux ignorés.",
                    scope, bounds
                );
            }
            if view.measured() {
                return tr_format!(
                    "{} · {}. Includes other writes in the same folder. Unsaved measurements disappear when Bash closes.",
                    "{} · {}. Inclut les autres écritures dans ce dossier. Les relevés non conservés disparaissent à la fermeture de Bash.",
                    scope, bounds
                );
            }
            match view.turn {
                Some(turn) if diff.scope == DiffScope::LastTurn => tr_format!("{} {} · {}", "{} {} · {}", scope, turn, bounds),
                _ => tr_format!("{} · {}", "{} · {}", scope, bounds),
            }
        }
        ScopeState::Loading { .. } => tr_format!("{} · comparing…", "{} · comparaison…", scope),
        ScopeState::Unavailable(reason) => tr_format!("{} unavailable: {}", "{} indisponible : {}", scope, reason),
        ScopeState::Error { error, .. } => tr_format!("{} failed: {}", "{} en échec : {}", scope, error),
    }
}

/// Le texte d'un séparateur : « 13 lignes non modifiées », ou la suite du fichier.
pub fn gap_text(count: Option<u32>) -> String {
    match count {
        Some(1) => tr("1 unmodified line", "1 ligne non modifiée").into(),
        Some(n) => tr_format!("{n} unmodified lines", "{n} lignes non modifiées"),
        None => tr("More unchanged context may be available", "Suite du fichier, non modifiée").into(),
    }
}

/// Pourquoi les lignes masquées d'un ancien tour ne se déplient pas.
pub fn past_text() -> &'static str {
    tr(
        "This scope ends at an earlier point of the session. Its unmodified lines can’t be shown here.",
        "Cette portée finit à un ancien point de la session. Ses lignes non modifiées ne peuvent pas être montrées ici.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{ChangesState, FileChange, FileStatus};
    use inser_core::git::compare::{ChangeStatus, ComparedFile, ComparedLine, Omitted, Whole};
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn dev_ins_88_ancien_chemin_recu_ou_inconnu() {
        with_language(Language::French, || {
            let file = |old: Option<&str>| {
                let change: FileChange = serde_json::from_value(serde_json::json!({
                    "path":"tarifs printemps.py", "oldPath":old, "status":"R", "add":1, "del":1, "binary":false
                })).unwrap();
                file_title(&DiffFile::from_harness(&change))
            };
            assert_eq!(file(Some("calculs.py")), "calculs.py → tarifs printemps.py");
            assert_eq!(file(None), "ancien chemin inconnu → tarifs printemps.py");
            assert_eq!(file(Some("../privé.py")), file(None));
        });
    }

    #[test]
    fn etats_explicites_et_chemins() {
        with_language(Language::French, || {
            let mut cut = FileChange { old_path: None, path: "src/écran.rs".into(), status: FileStatus::M, add: 2, del: 1, binary: false, lines: vec![] };
            assert_eq!(detail_text(&DiffFile::from_harness(&cut)).unwrap(), "Lignes non affichées : le harness a limité le diff.");
            cut.binary = true;
            assert_eq!(detail_text(&DiffFile::from_harness(&cut)).unwrap(), "Fichier binaire : pas de diff texte.");
            let moved = ComparedFile {
                part: Part::Commits,
                status: ChangeStatus::Renamed(100),
                path: "nouveau nom.rs".into(),
                old_path: Some("ancien\nnom.rs".into()),
                binary: false,
                lines: vec![],
                omitted: None,
                whole: None,
                repository: false,
            };
            let file = DiffFile::from_git(&moved);
            assert_eq!(file_title(&file), "ancien\nnom.rs → nouveau nom.rs");
            assert_eq!(detail_text(&file).unwrap(), "Renommé sans changement de contenu.");
            let partial = ComparedFile {
                status: ChangeStatus::Modified,
                lines: vec![ComparedLine { old: None, new: Some(1), text: "a".into() }],
                omitted: Some(Omitted::FileLimit),
                ..moved
            };
            assert_eq!(
                detail_text(&DiffFile::from_git(&partial)).unwrap(),
                "Diff partiel : la limite de la comparaison est atteinte. Des lignes manquent."
            );
            let counted = ComparedFile { whole: Some(Whole { lines: 6_000, added: 6_000, removed: 0 }), ..partial };
            assert_eq!(detail_text(&DiffFile::from_git(&counted)).unwrap(), "Affichage coupé : 1 des 6\u{202f}000 lignes, depuis le début.");
        });
    }

    #[test]
    fn bornes_de_la_portee() {
        let data = Changes {
            roots: None,
            state: ChangesState::Ready,
            repo: "/w/depot".into(),
            base: "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            checkpoint: Some("1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: vec![],
            truncated: false,
        };
        with_language(Language::English, || {
            assert_eq!(bounds_text(&TaskDiff::default(), Some(&data), None), "Session · session base · 0000000aaa → last point · 1111111bbb");
            let unknown = Changes { base: String::new(), ..data.clone() };
            assert_eq!(bounds_text(&TaskDiff::default(), Some(&unknown), None), "Session · bounds unavailable: The session base is unknown.");
            let diff = TaskDiff { scope: DiffScope::LastTurn, state: ScopeState::Unavailable("The point before turn 3 is unknown.".into()) };
            assert_eq!(bounds_text(&diff, Some(&data), None), "Latest turn unavailable: The point before turn 3 is unknown.");
        });
        // Sans point : jusqu'aux fichiers tels qu'ils sont, depuis le dernier commit ou un plus ancien.
        let open = Changes { checkpoint: None, ..data.clone() };
        with_language(Language::English, || {
            let note = "Includes changes already present when the session started.";
            assert_eq!(bounds_text(&TaskDiff::default(), Some(&open), Some(&open.base)), format!("Session · last commit · 0000000aaa → working tree. {note}"));
            assert_eq!(bounds_text(&TaskDiff::default(), Some(&open), Some("fffffff")), format!("Session · session base · 0000000aaa → working tree. {note}"));
        });
        with_language(Language::French, || {
            assert_eq!(
                bounds_text(&TaskDiff::default(), Some(&open), Some(&open.base)),
                "Session · dernier commit · 0000000aaa → copie de travail. Inclut les modifications déjà présentes au départ."
            );
            assert_eq!(bounds_text(&TaskDiff::default(), Some(&data), None), "Session · base de session · 0000000aaa → dernier point · 1111111bbb");
        });
    }
}
