//! « Ajouter au message » depuis l'éditeur (US07) : la sélection du tampon courant, telle quelle,
//! avec sa provenance (fichier, racine montée, hôte SSH, état non sauvegardé), devient une
//! [`AddSelectionToMessage`] d'inser-ui. Rien hors de la sélection n'est copié.

use std::ops::Range;

use gpui_kit::App;
use inser_ui::actions::{AddSelectionToMessage, SelectionSource};
use inser_ui::workspace::{FileKey, FolderStatus, Workspace, WorkspaceHandle};

/// Une sélection prête à partir : lignes incluses (à partir de 1), colonnes en caractères
/// (début dans la première ligne, fin exclue dans la dernière) et texte exact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSpan {
    pub first_line: u32,
    pub last_line: u32,
    pub columns: (u32, u32),
    pub text: String,
}

fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |p| p + 1)
}

/// La sélection `sel` (octets UTF-8) de `text` ; `None` : vide ou hors du texte. Une sélection
/// qui finit au début d'une ligne ne prend ni cette ligne ni le saut qui la précède.
pub fn selection_span(text: &str, sel: &Range<usize>) -> Option<SelectionSpan> {
    if sel.start >= sel.end || sel.end > text.len() || !text.is_char_boundary(sel.start) || !text.is_char_boundary(sel.end) {
        return None;
    }
    let mut end = sel.end;
    if let Some(rest) = text[sel.start..end].strip_suffix('\n') {
        end = sel.start + rest.strip_suffix('\r').unwrap_or(rest).len();
    }
    if end <= sel.start {
        return None;
    }
    let count = |s: &str| u32::try_from(s.matches('\n').count()).unwrap_or(u32::MAX);
    let columns = |i: usize| u32::try_from(text[line_start(text, i)..i].chars().count()).unwrap_or(u32::MAX);
    Some(SelectionSpan {
        first_line: count(&text[..sel.start]).saturating_add(1),
        last_line: count(&text[..end]).saturating_add(1),
        columns: (columns(sel.start), columns(end)),
        text: text[sel.start..end].to_string(),
    })
}

/// La racine montée qui contient `file`, son hôte SSH, et l'état non sauvegardé du fichier.
fn provenance(workspace: Option<&Workspace>, file: &FileKey) -> (Option<FileKey>, Option<inser_ui::workspace::RemoteTag>, bool) {
    let Some(ws) = workspace else { return (None, None, false) };
    let folder = ws.folder_of(file).filter(|f| f.status == FolderStatus::Mounted);
    (folder.map(|f| f.root.clone()), folder.and_then(|f| f.remote.clone()), ws.dirty.contains(file))
}

/// L'action émise pour `span` du fichier `file` ; le fil cible est laissé au destinataire.
pub fn selection_message(file: &FileKey, span: SelectionSpan, cx: &App) -> AddSelectionToMessage {
    let workspace = cx.try_global::<WorkspaceHandle>().map(|h| h.0.read(cx));
    let (root, remote, unsaved) = provenance(workspace, file);
    AddSelectionToMessage {
        source: SelectionSource::File { file: file.clone(), root, remote, unsaved },
        first_line: span.first_line,
        last_line: span.last_line,
        columns: Some(span.columns),
        text: span.text,
        target: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use inser_ui::workspace::{Folder, RemoteTag};

    #[test]
    fn lignes_et_colonnes_d_une_selection_accentuee() {
        let text = "ligne un\nça éclaire\ndéjà là\nfin";
        let start = text.find("éclaire").unwrap();
        let end = text.find(" là").unwrap();
        let span = selection_span(text, &(start..end)).unwrap();
        assert_eq!(span, SelectionSpan { first_line: 2, last_line: 3, columns: (3, 4), text: "éclaire\ndéjà".into() });
        // Lignes entières jusqu'au début de la suivante : ni la ligne suivante, ni le saut.
        let whole = text.find("ça").unwrap()..text.find("fin").unwrap();
        let span = selection_span(text, &whole).unwrap();
        assert_eq!((span.first_line, span.last_line, span.columns, span.text.as_str()), (2, 3, (0, 7), "ça éclaire\ndéjà là"));
        // CRLF : le saut entier est laissé.
        let crlf = "a\r\nb\r\n";
        assert_eq!(selection_span(crlf, &(0..crlf.len())).unwrap().text, "a\r\nb");
    }

    #[test]
    fn rien_hors_de_la_selection() {
        let text = "un\ndeux";
        assert_eq!(selection_span(text, &(2..2)), None, "curseur seul");
        assert_eq!(selection_span(text, &(2..3)), None, "un saut de ligne seul");
        assert_eq!(selection_span(text, &(0..40)), None, "hors du texte");
        assert_eq!(selection_span("é", &(1..2)), None, "au milieu d'un caractère");
    }

    #[gpui_kit::test]
    fn provenance_racine_ssh_et_tampon_non_sauvegarde(cx: &mut TestAppContext) {
        let machine = "ssh:moi@boite:22".to_string();
        let key = |p: &str| FileKey { machine: machine.clone(), path: p.into() };
        let tag = RemoteTag { alias: "boite".into(), user: "moi".into(), host: "boite".into(), port: 22 };
        let file = key("/srv/app/src/a.rs");
        let span = SelectionSpan { first_line: 8, last_line: 12, columns: (0, 1), text: "x".into() };
        let message = cx.update(|cx| {
            WorkspaceHandle::init(cx);
            let ws = WorkspaceHandle::get(cx);
            ws.update(cx, |w, cx| {
                w.set_folders(
                    vec![Folder { id: 1, root: key("/srv/app"), name: "app".into(), status: inser_ui::workspace::FolderStatus::Mounted, remote: Some(tag.clone()), error: None }],
                    cx,
                );
                w.set_dirty(vec![file.clone()], cx);
            });
            selection_message(&file, span.clone(), cx)
        });
        assert_eq!(
            message.source,
            SelectionSource::File { file: file.clone(), root: Some(key("/srv/app")), remote: Some(tag), unsaved: true }
        );
        assert_eq!((message.first_line, message.last_line, message.columns, message.target), (8, 12, Some((0, 1)), None));
        // Dossier hors ligne : la racine n'est pas démontrée, le destinataire refusera.
        let offline = cx.update(|cx| {
            WorkspaceHandle::get(cx).update(cx, |w, cx| {
                let mut folders = w.folders.clone();
                folders[0].status = inser_ui::workspace::FolderStatus::Offline;
                w.set_folders(folders, cx);
                w.set_dirty(vec![], cx);
            });
            selection_message(&file, span, cx)
        });
        assert_eq!(offline.source, SelectionSource::File { file, root: None, remote: None, unsaved: false });
    }
}
