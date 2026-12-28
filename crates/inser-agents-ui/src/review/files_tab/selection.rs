//! La citation de code est un instantané de la sélection du harness. Le dossier de l'éditeur
//! peut viser un autre dépôt : il ne doit ni compléter ce chemin, ni relire la source.
use gpui_kit::App;
use inser_agents::compose::excerpts::{Capture, Origin};
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_ui::actions::AddToMessage;
use inser_ui::workspace::LOCAL_MACHINE;

use super::*;
use crate::review::code_lines::Selection;
use crate::review::ui::outline_button;
use crate::thread::excerpt_inbox::ExcerptInbox;
use crate::thread::mentions::paths::safe_path;

impl FilesTab {
    fn selection(&self, cx: &mut App) -> Option<(u64, Selection)> {
        let selection = self.lines.as_ref()?.read(cx).selected_range()?;
        if !self.active_files(cx) || self.store.read(cx).bash_paths_remote() {
            return None;
        }
        let preview = self.files.read(cx).files_of(&self.task_id).preview.as_ref()?;
        self.displayed_text(preview)?;
        let (path, _, tick) = self.shown.as_ref()?;
        if preview.revision.is_some() || !safe_path(path) {
            return None;
        }
        Some((*tick, selection))
    }

    pub(super) fn quote_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.selection(cx)?;
        Some(outline_button("file-quote-selection", tr("Quote code", "Citer le code"), false,
            cx.listener(move |this, _, _, cx| this.quote(selected, cx)), cx))
    }

    pub(super) fn quote_shortcut(&mut self, _: &AddToMessage, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(selected) = self.selection(cx) {
            self.quote(selected, cx);
        }
    }

    fn quote(&mut self, selected: (u64, Selection), cx: &mut Context<Self>) {
        if self.selection(cx) != Some(selected) {
            toast(cx, tr("Select the code again.", "Sélectionne à nouveau le code."), Tone::Info, ToastOptions::default());
            return;
        }
        let inbox = ExcerptInbox::global(cx);
        if inbox.read(cx).pending.is_some() {
            toast(cx, tr("Finish or cancel the pending selection first.", "Termine ou annule la sélection en attente."), Tone::Info, ToastOptions::default());
            return;
        }
        let (Some(lines), Some(scope), Some((path, _, _))) = (&self.lines, &self.source, &self.shown) else { return };
        let Some(text) = lines.read(cx).selection_text() else { return };
        let (start, end) = selected.1.ordered();
        // Une sélection qui s'arrête en début de ligne ne cite pas cette ligne vide.
        let trailing = end.1 == 0 && end.0 > start.0;
        let capture = Capture {
            origin: Origin::File { machine: LOCAL_MACHINE.into(), root: None, path: path.clone(), unsaved: false },
            first_line: start.0 as u32 + 1,
            last_line: end.0 as u32 + u32::from(!trailing),
            columns: (!trailing).then_some((start.1 as u32, end.1 as u32)),
            text,
        };
        inbox.update(cx, |i, cx| i.propose_preview(scope.clone(), capture, cx));
        lines.update(cx, |l, cx| l.clear_selection(cx));
    }
}
