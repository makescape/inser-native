//! Commandes LSP sur le fichier actif (lsp/session.ts) : définition, références,
//! renommage, mise en forme, redémarrage du serveur.

use std::rc::Rc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{EditorState, InputEvent, InputState, RopeExt};
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, ParentElement, px};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::actions::{OpenFile, ShowReferences};
use inser_ui::workspace::{FileKey, WorkspaceHandle};
use inser_ui::typography;
use serde_json::json;

use crate::client::{Conn, locations};
use crate::languages::lsp_language;
use crate::state::{ReferenceItem, ReferenceList};
use crate::store::LspStore;
use crate::text::{edits_to_editor, to_position};

/// Fichier actif avec son éditeur et le serveur prêt qui le connaît.
struct Active {
    store: Entity<LspStore>,
    file: FileKey,
    editor: Entity<EditorState>,
    window: AnyWindowHandle,
}

fn active_file(cx: &App) -> Option<FileKey> {
    cx.has_global::<WorkspaceHandle>().then(|| WorkspaceHandle::get(cx).read(cx).active_file.clone()).flatten()
}

fn active_now(cx: &App) -> Option<Active> {
    active(cx)
}

fn active(cx: &App) -> Option<Active> {
    let store = LspStore::global(cx)?;
    let file = active_file(cx)?;
    let (editor, window) = store.read(cx).primary_editor(&file)?;
    let file = store.read(cx).open_key_for(file);
    Some(Active { store, file, editor, window })
}

/// Le fichier actif relève-t-il d'un serveur de langage connu ?
pub fn active_has_language(cx: &App) -> bool {
    active_file(cx).is_some_and(|f| lsp_language(&f.path).is_some())
}

fn flash(store: &Entity<LspStore>, message: impl Into<String>, cx: &mut App) {
    let message = message.into();
    store.update(cx, |s, cx| s.flash(message, cx));
}

/// État du document actif chez le serveur (voir `LspStore::doc_stamp`).
type Stamp = Option<crate::store::Stamp>;

fn stamp_of(active: &Active, cx: &App) -> Stamp {
    active.store.read(cx).doc_stamp(&active.file)
}

/// Le document a-t-il changé (ou été fermé) depuis `stamp` ?
fn changed(active: &Active, stamp: Stamp, cx: &App) -> bool {
    stamp.is_none() || stamp_of(active, cx) != stamp
}

/// Contexte prêt pour une requête, sinon le message « aucun serveur ».
fn ready(cx: &mut App) -> Option<(Active, Rc<Conn>, String)> {
    let Some(active) = active(cx) else {
        if let Some(store) = LspStore::global(cx)
            && active_has_language(cx) {
                flash(&store, tr("No language server is ready for this file", "Aucun serveur de langage prêt pour ce fichier"), cx);
            }
        return None;
    };
    let file = active.file.clone();
    match active.store.update(cx, |s, _| s.context(&file)) {
        Some((conn, uri)) => Some((active, conn, uri)),
        None => {
            flash(&active.store, tr("No language server is ready for this file", "Aucun serveur de langage prêt pour ce fichier"), cx);
            None
        }
    }
}

/// Ouvre `file` à la position (lignes et colonnes à partir de 1).
pub fn open_at(file: FileKey, line: u32, col: u32, cx: &mut App) {
    let action = OpenFile::at(file, Some(line), Some(col));
    cx.defer(move |cx| cx.dispatch_action(&action));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Located {
    file: FileKey,
    line: u32,
    col: u32,
    end_line: u32,
    end_col: u32,
}

pub(crate) fn located(store: &LspStore, machine: &str, result: &serde_json::Value) -> Vec<Located> {
    locations(result)
        .into_iter()
        .filter_map(|l| {
            Some(Located {
                file: store.file_of_uri(machine, &l.uri)?,
                line: l.range.start.line + 1,
                col: l.range.start.character + 1,
                end_line: l.range.end.line + 1,
                end_col: l.range.end.character + 1,
            })
        })
        .collect()
}

/// Requête de position sur le curseur du fichier actif ; rien si elle échoue ou si le
/// document a changé pendant l'attente.
fn cursor_request(
    method: &'static str,
    extra: serde_json::Value,
    cx: &mut App,
    then: impl FnOnce(Active, Rc<Conn>, serde_json::Value, &mut App) + 'static,
) {
    let Some((active, conn, uri)) = ready(cx) else { return };
    let (text, offset) = {
        let state = active.editor.read(cx);
        (state.text().clone(), state.cursor())
    };
    let mut params = json!({ "textDocument": { "uri": uri }, "position": to_position(&text, offset) });
    if let (Some(p), Some(e)) = (params.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    let stamp = stamp_of(&active, cx);
    let request = conn.request(method, params, cx);
    cx.spawn(async move |cx| {
        let result = request.await;
        cx.update(|cx| {
            // Document modifié ou fermé pendant l'attente : la réponse ne vaut plus.
            if changed(&active, stamp, cx) {
                return;
            }
            match result {
                Ok(value) => then(active, conn, value, cx),
                Err(e) if !e.is_cancelled() => flash(&active.store, tr_format!("{}: {e}", "{} : {e}", conn.name), cx),
                Err(_) => {}
            }
        });
    })
    .detach();
}

/// Va à la définition sous le curseur du fichier actif.
pub fn go_to_definition(cx: &mut App) {
    cursor_request("textDocument/definition", json!({}), cx, |active, conn, value, cx| {
        let found = located(active.store.read(cx), &conn.machine, &value);
        match found.as_slice() {
            [] => flash(&active.store, tr("No definition found", "Aucune définition trouvée"), cx),
            [one] => open_at(one.file.clone(), one.line, one.col, cx),
            _ => show_locations(&active.store, tr("Definitions", "Définitions").into(), found, cx),
        }
    });
}

/// Rechercher toutes les références du symbole sous le curseur (Maj+F12).
pub fn find_references(cx: &mut App) {
    let name = active(cx)
        .map(|a| {
            let state = a.editor.read(cx);
            state.text().word_at(state.cursor())
        })
        .unwrap_or_default();
    cursor_request(
        "textDocument/references",
        json!({ "context": { "includeDeclaration": true } }),
        cx,
        move |active, conn, value, cx| {
            let found = located(active.store.read(cx), &conn.machine, &value);
            if found.is_empty() {
                flash(&active.store, tr("No references found", "Aucune référence trouvée"), cx);
                return;
            }
            let title = if name.is_empty() { crate::ReferencesView::tab_label().to_string() } else { tr_format!("References to “{name}”", "Références de « {name} »") };
            show_locations(&active.store, title, found, cx);
        },
    );
}

pub(crate) fn show_locations(store: &Entity<LspStore>, title: String, found: Vec<Located>, cx: &mut App) {
    let mut items: Vec<ReferenceItem> = found
        .into_iter()
        .map(|l| ReferenceItem {
            path: l.file.path.clone(),
            line: l.line,
            col: l.col,
            end_col: if l.end_line == l.line { l.end_col } else { l.col },
            file: l.file,
            preview: None,
        })
        .collect();
    items.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)).then(a.col.cmp(&b.col)));
    store.update(cx, |s, cx| {
        s.state.references = Some(ReferenceList { title, items, loading: true });
        s.load_previews(cx);
    });
    cx.defer(|cx| cx.dispatch_action(&ShowReferences));
}

/// Renommer le symbole sous le curseur (F2) : saisie du nouveau nom, puis `rename`.
pub fn rename_symbol(cx: &mut App) {
    let Some((active, _, _)) = ready(cx) else { return };
    let (text, offset) = {
        let state = active.editor.read(cx);
        (state.text().clone(), state.cursor())
    };
    let current = text.word_at(offset);
    let stamp = stamp_of(&active, cx);
    let window = active.window;
    let opened = window.update(cx, |_, window, cx| {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current.clone()));
        let input_view = input.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .title(tr("Rename symbol", "Renommer le symbole"))
                .w(px(360.0))
                .child(inser_ui::field::framed_input(&input_view, typography::INPUT, cx))
        });
        // Nom actuel sélectionné, comme le champ de l'original.
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        input
    });
    let Ok(input) = opened else { return };
    let subscription = cx.subscribe(&input, move |input, event: &InputEvent, cx| {
        if !matches!(event, InputEvent::PressEnter { .. }) {
            return;
        }
        let name = input.read(cx).value().trim().to_string();
        let _ = window.update(cx, |_, window, cx| window.close_dialog(cx));
        if name.is_empty() || name == current {
            return;
        }
        // Le texte a changé pendant la saisie : elle est abandonnée.
        if let Some(active) = active_now(cx)
            && changed(&active, stamp, cx)
        {
            return;
        }
        rename_to(name, offset, cx);
    });
    active.store.update(cx, |s, _| s.rename_subscription = Some(subscription));
}

/// Renomme le symbole à `offset` du fichier actif en `name`.
pub fn rename_to(name: String, offset: usize, cx: &mut App) {
    let Some((active, conn, uri)) = ready(cx) else { return };
    let text = active.editor.read(cx).text().clone();
    let stamp = stamp_of(&active, cx);
    // État de tous les documents ouverts : le renommage vaut pour eux tels qu'ils sont.
    let origin = active.store.read(cx).edit_origin(&active.file);
    let request = conn.request(
        "textDocument/rename",
        json!({ "textDocument": { "uri": uri }, "position": to_position(&text, offset), "newName": name }),
        cx,
    );
    let store = active.store.clone();
    cx.spawn(async move |cx| {
        let result = request.await;
        let apply = cx.update(|cx| match result {
            Err(e) => {
                flash(&store, tr_format!("Rename failed: {e}", "Renommage impossible : {e}"), cx);
                None
            }
            Ok(_) if changed(&active, stamp, cx) => {
                flash(&store, tr("Rename canceled because the file changed", "Renommage abandonné : le fichier a changé entre-temps"), cx);
                None
            }
            Ok(edit) if edit.is_null() => {
                flash(&store, tr("Nothing to rename here", "Rien à renommer ici"), cx);
                None
            }
            Ok(edit) => Some(store.update(cx, |s, cx| s.apply_workspace_edit(edit, &conn, Some(&origin), cx))),
        });
        let Some(apply) = apply else { return };
        let outcome = apply.await;
        cx.update(|cx| {
            let message = match outcome {
                Ok(files) => tr_format!(
                    "Renamed to “{name}” in {files} file{s}",
                    "« {name} » : {files} fichier{s} modifié{s}",
                    s = if files > 1 || (files == 0 && !is_fr()) { "s" } else { "" }
                ),
                // Tout ou rien : le message dit si quelque chose a été appliqué.
                Err(reason) => rename_failure(&reason),
            };
            flash(&store, message, cx);
        });
    })
    .detach();
}

/// Message d'un renommage refusé par le précontrôle (rien n'a changé).
pub fn rename_failure(reason: &str) -> String {
    tr_format!("Rename canceled: {reason}", "Renommage annulé : {reason}")
}

/// Message d'une mise en forme refusée : le serveur n'a pas le texte courant.
pub fn behind_message() -> &'static str {
    tr(
        "The language server has not received the latest changes to this file. Nothing was changed",
        "Le serveur de langage n'a pas reçu les dernières modifications de ce fichier. Rien n'a été modifié",
    )
}

/// Mettre en forme le document (Maj+Alt+F).
pub fn format_document(cx: &mut App) {
    let Some((active, conn, uri)) = ready(cx) else { return };
    // Serveur sans synchronisation des modifications : il mettrait en forme un texte
    // plus ancien que celui de l'éditeur.
    if !active.store.read(cx).server_current(&active.file) {
        flash(&active.store, behind_message(), cx);
        return;
    }
    let (tab_size, insert_spaces) = indentation(&active.file.path, cx);
    let stamp = stamp_of(&active, cx);
    let request = conn.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": uri }, "options": { "tabSize": tab_size, "insertSpaces": insert_spaces } }),
        cx,
    );
    cx.spawn(async move |cx| {
        let result = request.await;
        cx.update(|cx| {
            let edits: Vec<lsp_types::TextEdit> = match result {
                Err(e) => return flash(&active.store, tr_format!("Formatting failed: {e}", "Mise en forme impossible : {e}"), cx),
                Ok(v) => serde_json::from_value(v).unwrap_or_default(),
            };
            if changed(&active, stamp, cx) {
                return;
            }
            let current = active.editor.read(cx).text().clone();
            if edits.is_empty() {
                return flash(&active.store, tr("Already formatted", "Déjà en forme"), cx);
            }
            let editor = active.editor.clone();
            let _ = active.window.update(cx, |_, window, cx| {
                editor.update(cx, |state, cx| state.apply_lsp_edits(&edits_to_editor(&current, &edits), window, cx))
            });
        });
    })
    .detach();
}

/// Indentation de l'éditeur pour `path` (`indentUnit` de l'original) : réglages
/// « Taille de tabulation » et « Insérer des espaces », tabulations dures pour un Makefile.
fn indentation(path: &str, cx: &App) -> (u32, bool) {
    let settings = cx
        .has_global::<inser_ui::settings::SettingsHandle>()
        .then(|| inser_ui::settings::SettingsHandle::current(cx));
    let (tab_size, insert_spaces) = settings.map_or((4, true), |s| (u32::from(s.tab_size), s.insert_spaces));
    format_options(path, tab_size, insert_spaces)
}

/// `(tabSize, insertSpaces)` de `textDocument/formatting`.
pub fn format_options(path: &str, tab_size: u32, insert_spaces: bool) -> (u32, bool) {
    let tab_size = tab_size.max(1);
    if is_makefile(path) { (tab_size, false) } else { (tab_size, insert_spaces) }
}

/// Makefile (mêmes noms que la grammaire de l'éditeur) : indentation par tabulations.
pub fn is_makefile(path: &str) -> bool {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    // `Makefile.md` reste du Markdown : l'extension connue l'emporte, comme dans l'éditeur.
    matches!(base, "GNUmakefile" | "Makefile" | "makefile")
        || base.ends_with(".mk")
        || ((base.starts_with("Makefile.") || base.starts_with("makefile.")) && lsp_language(path).is_none())
}

/// Redémarre le serveur du fichier actif (ou tous s'il n'en a pas).
pub fn restart_language_server(cx: &mut App) {
    let Some(store) = LspStore::global(cx) else { return };
    let key = active_file(cx).and_then(|f| store.read(cx).server_key_of(&f, cx));
    store.update(cx, |s, cx| s.restart_servers(key.map(|k| vec![k]), cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indentation_de_mise_en_forme() {
        assert_eq!(format_options("/p/src/main.rs", 2, true), (2, true));
        assert_eq!(format_options("/p/src/main.rs", 8, false), (8, false));
        assert_eq!(format_options("/p/Makefile", 4, true), (4, false));
        assert_eq!(format_options("C:\\p\\rules.mk", 2, true), (2, false));
        assert_eq!(format_options("/p/Makefile.md", 2, true), (2, true));
        assert_eq!(format_options("/p/Makefile.local", 2, true), (2, false));
        assert!(!is_makefile("/p/makefile_utils.rs"));
    }

    #[test]
    fn renommage_refuse_annonce_que_rien_n_a_change() {
        assert_eq!(rename_failure("x"), "Rename canceled: x");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(rename_failure("x"), "Renommage annulé : x");
        });
    }

    #[test]
    fn mise_en_forme_refusee_annonce_que_rien_n_a_change() {
        assert!(behind_message().ends_with("Nothing was changed"));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert!(behind_message().ends_with("Rien n'a été modifié"));
        });
    }
}
