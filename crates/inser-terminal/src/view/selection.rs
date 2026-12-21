//! « Ajouter au message » depuis un terminal (US07) : la sélection rendue (le texte des cellules,
//! sans séquence de contrôle), ses lignes et la provenance du terminal deviennent une
//! [`AddSelectionToMessage`] d'inser-ui. Le reste de la sortie n'est jamais copié.

use gpui_kit::App;
use inser_ui::actions::{AddSelectionToMessage, SelectionSource};
use inser_ui::workspace::{Folder, FolderStatus, WorkspaceHandle};

use super::SpawnTarget;
use crate::emulator::Emulator;

/// La sélection du terminal : lignes incluses, comptées depuis la plus ancienne ligne gardée
/// (1), et texte rendu ; `None` : rien de sélectionné.
pub fn terminal_selection(emulator: &Emulator) -> Option<(u32, u32, String)> {
    let text = emulator.selection_text()?;
    let range = emulator.term().renderable_content().selection?;
    let history = i64::try_from(emulator.history_size()).unwrap_or(i64::MAX);
    let line = |l: i32| u32::try_from((i64::from(l) + history + 1).max(1)).unwrap_or(u32::MAX);
    // Une sélection de lignes entières finit par un saut : il n'est pas du texte choisi.
    let text = text.strip_suffix('\n').map(str::to_string).unwrap_or(text);
    if text.is_empty() {
        return None;
    }
    Some((line(range.start.line.0), line(range.end.line.0), text))
}

/// L'action émise pour la sélection de `emulator`, avec la racine montée du terminal.
pub fn selection_message(emulator: &Emulator, target: &SpawnTarget, cx: &App) -> Option<AddSelectionToMessage> {
    let folders = cx.try_global::<WorkspaceHandle>().map(|h| h.0.read(cx).folders.clone()).unwrap_or_default();
    message_for(emulator, target, &folders)
}

/// [`selection_message`] avec les dossiers du workspace donnés : seule une racine montée de la
/// même machine est retenue (une racine SSH reste identifiée par sa machine).
pub fn message_for(emulator: &Emulator, target: &SpawnTarget, folders: &[Folder]) -> Option<AddSelectionToMessage> {
    let (first_line, last_line, text) = terminal_selection(emulator)?;
    let folder = target.folder_id.and_then(|id| {
        folders.iter().find(|f| f.id == id && f.status == FolderStatus::Mounted && f.root.machine == target.machine).cloned()
    });
    Some(AddSelectionToMessage {
        source: SelectionSource::Terminal {
            machine: target.machine.clone(),
            root: folder.as_ref().map(|f| f.root.clone()),
            remote: folder.and_then(|f| f.remote),
            cwd: target.cwd.clone(),
            title: emulator.title().map(str::to_string),
            // Sans intégration du shell, la commande d'origine n'est pas connue.
            command: None,
        },
        first_line,
        last_line,
        columns: None,
        text,
        target: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::{SelectKind, ViewPoint};
    use alacritty_terminal::index::Side;
    use inser_ui::workspace::{FileKey, RemoteTag};

    fn output() -> Emulator {
        let mut e = Emulator::new(40, 6);
        e.feed("$ cargo test\r\n\x1b[1;31merror[E0425]\x1b[0m: valeur `é` absente\r\n  \x1b[34m-->\x1b[0m src/lib.rs:10:5\r\nnote: déjà vu\r\n".as_bytes());
        e
    }

    #[test]
    fn deux_lignes_rendues_sans_sequence_de_controle() {
        let mut e = output();
        e.start_selection(SelectKind::Line, ViewPoint { row: 1, col: 0 }, Side::Left);
        e.update_selection(ViewPoint { row: 2, col: 0 }, Side::Right);
        let (first, last, text) = terminal_selection(&e).unwrap();
        assert_eq!(text, "error[E0425]: valeur `é` absente\n  --> src/lib.rs:10:5");
        assert!(!text.contains('\u{1b}'));
        assert_eq!((first, last), (2, 3));
        assert!(!text.contains("cargo test") && !text.contains("déjà"), "rien hors de la sélection");
        e.clear_selection();
        assert_eq!(terminal_selection(&e), None);
    }

    #[test]
    fn lignes_comptees_depuis_l_historique() {
        let mut e = Emulator::new(20, 2);
        for i in 1..=6 {
            e.feed(format!("l{i}\r\n").as_bytes());
        }
        let history = e.history_size() as u32;
        e.start_selection(SelectKind::Line, ViewPoint { row: 0, col: 0 }, Side::Left);
        let (first, last, text) = terminal_selection(&e).unwrap();
        assert_eq!((first, last), (history + 1, history + 1));
        assert_eq!(text, e.visible_lines()[0]);
    }

    fn folder(id: u64, root: FileKey, status: FolderStatus, remote: Option<RemoteTag>) -> Folder {
        Folder { id, root, name: "projet".into(), status, remote, error: None }
    }

    #[test]
    fn provenance_du_terminal_et_de_sa_racine() {
        let mut e = output();
        e.start_selection(SelectKind::Line, ViewPoint { row: 1, col: 0 }, Side::Left);
        let target = SpawnTarget { machine: "local".into(), cwd: Some("/tmp/projet".into()), folder_id: Some(7) };
        let folders = [folder(7, FileKey::local("/tmp/projet"), FolderStatus::Mounted, None)];
        let message = message_for(&e, &target, &folders).unwrap();
        assert_eq!(
            message.source,
            SelectionSource::Terminal {
                machine: "local".into(),
                root: Some(FileKey::local("/tmp/projet")),
                remote: None,
                cwd: Some("/tmp/projet".into()),
                title: None,
                command: None,
            }
        );
        assert_eq!((message.first_line, message.last_line, message.columns), (2, 2, None));
        assert_eq!(message.text, "error[E0425]: valeur `é` absente");
        // SSH : la racine montée de la même machine, avec son hôte ; hors ligne, aucune racine.
        let machine = "ssh:moi@boite:22".to_string();
        let key = FileKey { machine: machine.clone(), path: "/srv/app".into() };
        let tag = RemoteTag { alias: "boite".into(), user: "moi".into(), host: "boite".into(), port: 22 };
        let remote = SpawnTarget { machine: machine.clone(), cwd: Some("/srv/app".into()), folder_id: Some(9) };
        let mounted = [folder(9, key.clone(), FolderStatus::Mounted, Some(tag.clone()))];
        let SelectionSource::Terminal { root, remote: host, .. } = message_for(&e, &remote, &mounted).unwrap().source else { panic!() };
        assert_eq!((root, host), (Some(key.clone()), Some(tag.clone())));
        let offline = [folder(9, key, FolderStatus::Offline, Some(tag))];
        let SelectionSource::Terminal { root, remote: host, .. } = message_for(&e, &remote, &offline).unwrap().source else { panic!() };
        assert_eq!((root, host), (None, None));
    }
}
