//! Consultation explicite des copies déjà conservées dans ce projet. Aucun chemin
//! du relevé ne devient une entrée Git ou une autorisation de suppression.

use super::*;
use crate::kept_copies_dialog::KeptCopiesDialog;
use inser_agents::harness::KeptCopy;

pub(super) struct Inventory {
    connection: (u64, String),
    copies: Option<Result<Vec<KeptCopy>, String>>,
    // Revenir à la liste annule cette lecture, même si on en relance une aussitôt.
    _read: gpui_kit::Task<()>,
    _state: Subscription,
}

impl WorktreesDialog {
    pub(super) fn show_kept(&mut self, project: &str, connection: &(u64, String), window: &mut Window, cx: &mut Context<Self>) {
        if self.inventory.is_some() || self.removing.is_some() || self.unfinished.is_some()
            || !matches!(&self.read, Read::Ready(listing) if listing.root == project)
        {
            return;
        }
        let call = self.store.update(cx, |s, cx| {
            if s.worktrees.as_ref() != Some(&self.target) || s.kept_inventory_connection().as_ref() != Some(connection) {
                return None;
            }
            s.list_kept_copies(project.into(), cx)
        });
        let Some(call) = call else { return };
        let read = cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |this, cx| {
                let Some(view) = &mut this.inventory else { return };
                let store = this.store.read(cx);
                if store.worktrees.as_ref() == Some(&this.target)
                    && store.kept_inventory_connection().as_ref() == Some(&view.connection)
                {
                    view.copies = Some(result);
                    cx.notify();
                }
            });
        });
        let state = cx.observe(&self.store, |this, _, cx| {
            if let Some(view) = &mut this.inventory
                && this.store.read(cx).kept_inventory_connection().as_ref() != Some(&view.connection)
            {
                view.copies = None;
                cx.notify();
            }
        });
        self.inventory = Some(Inventory { connection: connection.clone(), copies: None, _read: read, _state: state });
        self.error = None;
        window.focus(&self.keep_focus, cx);
        cx.notify();
    }

    pub(super) fn kept_body(&self, inventory: &Inventory, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let current = self.store.read(cx).kept_inventory_connection().as_ref() == Some(&inventory.connection);
        let note = if !current {
            Some(tr("Connection changed. Open the list again.", "La connexion a changé. Rouvre la liste."))
        } else {
            match &inventory.copies {
                None => Some(tr("Reading kept copies…", "Lecture des copies conservées…")),
                Some(Ok(rows)) if rows.is_empty() => Some(tr(
                    "No copies kept for this project in this Bash profile.",
                    "Aucune copie conservée pour ce projet dans ce profil Bash.",
                )),
                Some(Err(_)) => Some(tr(
                    "Bash couldn’t read the list. Go back and try again.",
                    "Bash n’a pas pu lire la liste. Reviens en arrière et réessaie.",
                )),
                Some(Ok(_)) => None,
            }
        };
        let mut body = div().id("worktrees-kept-body").test_support().role(gpui_kit::Role::List)
            .aria_label(tr("Copies kept for this project", "Copies conservées pour ce projet"))
            .flex().flex_col().min_h_0().max_h(px(350.0)).overflow_y_scroll()
            .gap(px(8.0)).px(px(16.0)).py(px(12.0)).text_role(typography::ROW_TITLE, cx).text_color(t.fg_soft);
        if let Some(note) = note {
            body = body.child(div().id("worktrees-kept-note").test_support().role(gpui_kit::Role::Label).aria_label(note).child(note));
        } else if let Some(Ok(rows)) = &inventory.copies {
            body = body.children(rows.iter().enumerate().map(|(i, copy)| KeptCopiesDialog::copy_row(copy, i, false, cx)));
        }
        div().flex().flex_col().min_h_0().child(body)
            .child(div().flex().flex_none().justify_end().px(px(16.0)).py(px(10.0)).border_t_1().border_color(t.hairline)
                .child(Button::new("worktrees-kept-back")
                    .label(tr("Back to worktrees", "Retour aux worktrees"))
                    .track_focus(&self.keep_focus)
                    .on_click(cx.listener(|this, _, w, cx| this.back(w, cx)))))
            .into_any_element()
    }
}
