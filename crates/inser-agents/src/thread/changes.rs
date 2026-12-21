//! La carte des changements de la session (port de `thread/changes.ts`, AC-3.5), comme Codescape
//! (`thread/session_changes.rs`) : sous le dernier tour terminé, ni pendant un tour ni avec une
//! carte d'approbation ; huit fichiers au plus avec leurs +/−, puis « et N autres » ; le total
//! compte tous les fichiers. Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::derive::{file_summary, totals};
use crate::harness::{Changes, ChangesState, FileChange};

/// US31 · T156 : versions des diffs et des contrôles, ancienneté et compatibilité.
pub mod versions;

pub const VISIBLE_FILES: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct ChangesCardView {
    pub title: String,
    pub files: Vec<FileChange>,
    pub more: usize,
    pub partial: bool,
    pub add: u64,
    pub del: u64,
}

/// La carte, ou `None` : `done` (un tour est fini), `turning` (un tour tourne), `asking` (une carte attend).
pub fn changes_card(changes: Option<&Changes>, done: bool, turning: bool, asking: bool) -> Option<ChangesCardView> {
    let changes = changes?;
    if !done || turning || asking || changes.state != ChangesState::Ready || (changes.files.is_empty() && !changes.truncated) {
        return None;
    }
    let count = changes.files.len();
    let (add, del) = totals(&changes.files);
    let title = match (changes.truncated, count) {
        (true, 0) => tr("Preview unavailable", "Aperçu indisponible").into(),
        (true, 1) => tr("1 file shown", "1 fichier affiché").into(),
        (true, _) => tr_format!("{count} files shown", "{count} fichiers affichés"),
        (false, 1) => tr("1 file changed", "1 fichier modifié").into(),
        (false, _) => tr_format!("{count} files changed", "{count} fichiers modifiés"),
    };
    Some(ChangesCardView {
        title,
        files: changes.files.iter().take(VISIBLE_FILES).map(file_summary).collect(),
        partial: changes.truncated,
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
            state,
            repo: "/depot".into(),
            base: "abc1234".into(),
            checkpoint: Some("def5678".into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: (0..count)
                .map(|i| FileChange { path: format!("src/{}.ts", i + 1), status: FileStatus::M, add: i as u32 + 1, del: 1, binary: false, lines: vec![] })
                .collect(),
            truncated: false,
        }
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
        assert!(card.partial && card.files[0].lines.is_empty());
        assert_eq!(data.files[0].lines.len(), 1);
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
