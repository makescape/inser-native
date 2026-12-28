//! Les commandes du dossier restent accessibles quand l’arbre est masqué.
use gpui_kit::ClipboardItem;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_ui::actions::QuickOpen;

use super::*;

impl FilesTab {
    pub(super) fn folder_controls(&self, state: &TaskFilesState, cx: &mut Context<Self>) -> gpui_kit::Div {
        let active = self.active_files(cx);
        let hidden = self.tree_hidden;
        let expanded = state.expanded.values().any(|open| *open);
        div().flex().flex_none().items_center().gap(px(4.0))
            .child(icon_button("files-search", Lucide::FileSearch,
                tr("Search session files", "Rechercher un fichier de la session"), !active,
                cx.listener(|this, _, w, cx| {
                    if this.active_files(cx) && !this.store.read(cx).deleting.contains(this.task_id.as_ref()) {
                        w.dispatch_action(Box::new(QuickOpen), cx);
                    }
                }), cx))
            .when(!hidden, |d| d.child(icon_button("files-collapse", Lucide::ChevronsDownUp,
                tr("Collapse all folders", "Replier tous les dossiers"), !expanded || !active,
                cx.listener(|this, _, w, cx| {
                    if !this.active_files(cx) || this.tree_hidden { return }
                    // Garder le dossier de premier niveau sous le curseur quand l’enfant disparaît.
                    this.focused = this.focused.as_deref().map(|path| path.split('/').next().unwrap_or(path).to_owned());
                    this.menu = None;
                    this.files.update(cx, |f, cx| f.collapse_all(&this.task_id, cx));
                    w.focus(&this.tree_focus, cx);
                    cx.notify();
                }), cx)))
            .when(state.preview.is_some(), |d| {
                let (icon, label) = if hidden {
                    (Lucide::FolderOpen, tr("Show file explorer", "Afficher l’explorateur de fichiers"))
                } else {
                    (Lucide::FolderClosed, tr("Hide file explorer", "Masquer l’explorateur de fichiers"))
                };
                d.child(icon_button("files-toggle", icon, label, false,
                    cx.listener(move |this, _, w, cx| {
                        if hidden != this.tree_hidden || this.files.read(cx).files_of(&this.task_id).preview.is_none() {
                            return;
                        }
                        this.tree_hidden = !hidden;
                        this.menu = None;
                        if hidden {
                            w.focus(&this.tree_focus, cx);
                        } else if let Some(lines) = &this.lines {
                            lines.update(cx, |l, cx| l.focus_document(w, cx));
                        }
                        cx.notify();
                    }), cx))
            })
    }

    /// Ne pas copier le texte gardé pendant une relecture ou celui d’un autre onglet.
    pub(super) fn displayed_text(&self, preview: &Preview) -> Option<&str> {
        let PreviewState::Ready { file } = &preview.state else { return None };
        let (path, text, tick) = self.shown.as_ref()?;
        (*tick == preview.tick && path == &file.path && text == &file.content
            && !file.binary && !file.truncated).then_some(text)
    }

    pub(super) fn copy_control(&self, preview: &Preview, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.displayed_text(preview)?;
        let tick = preview.tick;
        let revision = preview.revision.clone();
        let active = self.active_files(cx);
        Some(icon_button("preview-copy", Lucide::Copy, tr("Copy file contents", "Copier le contenu du fichier"), !active,
            cx.listener(move |this, _, _, cx| {
                if !this.active_files(cx) { return }
                let preview = this.files.read(cx).files_of(&this.task_id).preview.as_ref();
                let text = preview.filter(|p| p.tick == tick && p.revision == revision)
                    .and_then(|p| this.displayed_text(p));
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    toast(cx, tr("File contents copied.", "Contenu du fichier copié."), Tone::Success, ToastOptions::default());
                }
            }), cx))
    }

    pub(super) fn close_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.tree_hidden = false;
        self.files.update(cx, |f, cx| f.close_preview(&self.task_id, cx));
        w.focus(&self.tree_focus, cx);
        cx.notify();
    }
}
