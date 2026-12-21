//! Page « Archivées » des réglages (`settings/ArchivedPage.tsx`, lot 2, AC-2.3 ; codescape,
//! `screens/archived.rs`) : les sessions rangées, la plus récemment archivée d'abord. Rien n'y est
//! effacé : chacune se rouvre (elle reste archivée) ou se restaure dans la liste ; supprimer
//! reste la commande à part, avec sa confirmation. La recherche, sans accents ni casse, lit
//! titre, projet, dossier, identifiant et fil.
//!
//! Le dialogue de suppression d'origine (`DeleteDialog.tsx`) appartient à la coquille du mode
//! Agents (crate au-dessus) ; ici un encadré en ligne dit la même chose (`DeleteInfo`, partagé
//! via `inser_agents::session_list`) : ce que termorcharness efface, ce qui reste, « Impossible à
//! annuler. ». Fermé seulement sur la réponse : un refus du harness reste affiché, et le bouton
//! devient « Réessayer ».

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::compose::drafts::{DraftsStore, is_empty_draft};
use inser_agents::session_list::{DeleteInfo, delete_confirm_label};
use inser_agents::settings::page_models::{ArchivedRow, archived_all, archived_empty, archived_rows};
use inser_agents::settings::page_text::archived_help;
use inser_agents::store::AgentsStore;
use inser_agents::zone::{LocalZone, to_local};
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, group, on_escape, page_head, pending, row, row_icon_button, selectable};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};


/// Date locale complète de l’archivage, dans la langue choisie.
pub fn archived_on(at_ms: i64) -> String {
    tr_format!(" · archived on {}", " · archivée le {}", to_local(&LocalZone, at_ms).format(tr("%b %-d, %Y", "%d/%m/%Y")))
}

pub struct ArchivedPage {
    store: Entity<AgentsStore>,
    drafts: Entity<DraftsStore>,
    search: Entity<InputState>,
    query: String,
    deleting: Option<String>,
    /// Le refus du harness pour la suppression ouverte, tel quel.
    error: Option<String>,
    /// Annuler (focalisé à l'ouverture), puis Supprimer ; et ce qui avait le focus avant.
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
    focus_from: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl ArchivedPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search sessions or projects", "Rechercher une session ou un projet")));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&drafts, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            drafts,
            search,
            query: String::new(),
            deleting: None,
            error: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
            confirm_focus: cx.focus_handle().tab_stop(true),
            focus_from: None,
            _subscriptions: subscriptions,
        }
    }

    fn busy(&self, cx: &gpui_kit::App) -> bool {
        self.deleting.as_ref().is_some_and(|id| self.store.read(cx).deleting.contains(id))
    }

    /// Ouvre la confirmation d'une session ; le focus va à Annuler.
    fn ask(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.store.read(cx).harness_offers("harness_delete") {
            return;
        }
        self.focus_from = window.focused(cx);
        self.deleting = Some(id);
        self.error = None;
        let focus = self.cancel_focus.clone();
        window.defer(cx, move |w, cx| focus.focus(w, cx));
        cx.notify();
    }

    /// Annuler / Échap : fermée, le focus revient à « Supprimer » de la ligne. Rien pendant l'appel.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.deleting = None;
        self.error = None;
        if let Some(from) = self.focus_from.take() {
            from.focus(window, cx);
        }
        cx.notify();
    }

    /// Fermée seulement sur la réponse : un refus reste affiché, à réessayer.
    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.error = None;
        let task = self.store.update(cx, |s, cx| s.delete_session(&id, cx));
        cx.spawn(async move |this, cx| {
            let refused = task.await;
            let _ = this.update(cx, |this, cx| {
                match refused {
                    None => {
                        this.deleting = None;
                        this.focus_from = None;
                    }
                    Some(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// L'encadré de suppression (`DeleteDialog.tsx`) : ce qui part, ce qui reste, le refus.
    fn delete_panel(&self, info: DeleteInfo, id: String, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let busy = self.busy(cx);
        let error = self.error.clone();
        let bullets = |lines: Vec<String>, color: Rgba| {
            div().flex().flex_col().pl(px(8.0)).text_color(color).children(lines.into_iter().map(|line| {
                div().flex().gap(px(8.0)).child(div().flex_none().child("•")).child(div().min_w_0().child(line))
            }))
        };
        let pid = id.clone();
        div()
            .id(SharedString::from(format!("archived-delete-{id}-panel")))
            .mx(px(14.0))
            .mb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(8.0))
            .bg(t.panel)
            .px(px(12.0))
            .py(px(10.0))
            .text_role(typography::LABEL, cx)
            .on_key_down(on_escape({
                let weak = cx.entity().downgrade();
                move |w, cx| {
                    let _ = weak.update(cx, |this, cx| this.cancel(w, cx));
                }
            }))
            .child(
                div()
                    .id(SharedString::from(format!("archived-delete-{id}-heading")))
                    .role(gpui_kit::Role::Heading)
                    .aria_label(info.heading.clone())
                    .text_color(t.fg)
                    .text_role(typography::LABEL.weight(gpui_kit::FontWeight::MEDIUM), cx)
                    .child(info.heading),
            )
            .child(div().text_color(t.fg_soft).child(tr(
                "The harness stops the session if it is running, then permanently deletes the following",
                "Le harness arrête la session si elle travaille, puis efface définitivement :",
            )))
            .child(bullets(info.goes, t.fg_soft))
            .child(div().text_color(t.fg_soft).child(tr("What stays", "Restent :")))
            .child(bullets(info.stays, t.fg_muted))
            .when_some(error.clone(), |d, e| {
                d.child(div().text_color(t.diag_error).child(selectable(SharedString::from(format!("archived-delete-{id}-error")), &e, cx)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().mr_auto().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr("This cannot be undone.", "Impossible à annuler.")))
                    .child(
                        Button::new(SharedString::from(format!("archived-delete-{id}-cancel")))
                            .tone(Tone::Ghost)
                            .label(tr("Cancel", "Annuler"))
                            .disabled(busy)
                            .track_focus(&self.cancel_focus)
                            .on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("archived-delete-{id}-do")))
                            .tone(Tone::Danger)
                            .icon(Lucide::Trash)
                            .label(delete_confirm_label(busy, error.is_some()))
                            .disabled(busy)
                            .track_focus(&self.confirm_focus)
                            .on_click(cx.listener(move |this, _, _, cx| this.delete(pid.clone(), cx))),
                    ),
            )
            .into_any_element()
    }

    fn session_row(&self, r: &ArchivedRow, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.clone();
        let (open_id, restore_id, del_id) = (r.id.clone(), r.id.clone(), r.id.clone());
        let restore_store = store.clone();
        // Un élément de la liste, nommé par sa session (pilotage, lecteurs d'écran).
        let line = row()
            .id(SharedString::from(format!("archived-row-{}", r.id)))
            .role(gpui_kit::Role::ListItem)
            .aria_label(format!("{} · {}", r.title, r.project))
            .child(div().flex_none().child(provider_icon(&r.engine, 15.0, t.fg_muted, cx)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child({
                        let title: SharedString = r.title.clone().into();
                        div()
                            .id(SharedString::from(format!("archived-title-{}", r.id)))
                            .truncate()
                            .text_role(typography::ROW_TITLE, cx)
                            .text_color(t.fg)
                            .child(title.clone())
                            .tooltip(move |w, cx| tooltip(title.clone(), w, cx))
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("archived-repo-{}", r.id)))
                            .tooltip({
                                let repo: SharedString = r.repo.clone().into();
                                move |w, cx| tooltip(repo.clone(), w, cx)
                            })
                            .truncate()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(format!("{}{}", r.project, r.archived_at.map(archived_on).unwrap_or_default())),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("archived-open-{}", r.id)))
                    .tone(Tone::Ghost)
                    .label(tr("Reopen", "Rouvrir"))
                    .title(tr_format!("Reopen {}", "Rouvrir {}", r.title))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.open_session(&open_id, false, cx))),
            )
            .child(
                Button::new(SharedString::from(format!("archived-restore-{}", r.id)))
                    .icon(Lucide::ArchiveRestore)
                    .label(tr("Restore", "Restaurer"))
                    .title(tr_format!("Restore {}", "Restaurer {}", r.title))
                    .on_click(move |_, _, cx| restore_store.update(cx, |s, cx| s.restore_session(&restore_id, cx))),
            )
            .when(self.store.read(cx).harness_offers("harness_delete"), |d| d.child(row_icon_button(
                SharedString::from(format!("archived-delete-{}", r.id)),
                Lucide::Trash,
                tr_format!("Delete {}", "Supprimer {}", r.title),
                false,
                cx.listener(move |this, _, w, cx| this.ask(del_id.clone(), w, cx)),
                cx,
            )));
        if self.deleting.as_deref() != Some(r.id.as_str()) {
            return line.into_any_element();
        }
        let draft = !is_empty_draft(self.drafts.read(cx).drafts.get(&r.id));
        let Some(info) = DeleteInfo::read(self.store.read(cx), &r.id, draft) else {
            return line.into_any_element();
        };
        div().child(line).child(self.delete_panel(info, r.id.clone(), cx)).into_any_element()
    }
}

impl Render for ArchivedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let n = archived_all(s).len();
        let shown = archived_rows(s, &self.query);
        // Une session supprimée ou restaurée, ou un changement de harness, ferme la confirmation.
        if self.deleting.as_ref().is_some_and(|d| !s.harness_offers("harness_delete") || !shown.iter().any(|r| &r.id == d)) {
            self.deleting = None;
            self.focus_from = None;
            self.error = None;
        }
        let focused = self.search.focus_handle(cx).is_focused(window);
        let search = (n > 0).then(|| {
            div()
                .mb(px(12.0))
                .flex()
                .control(Control::LG, (30.0, 6.0), cx)
                .items_center()
                .gap(px(8.0))
                .bg(t.fills().field)
                .px(px(10.0))
                .text_role(typography::INPUT, cx)
                .when(!focused, |d| d.hover(move |s| s.bg(t.chrome_hover)))
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" && !this.query.is_empty() {
                        cx.stop_propagation();
                        this.query.clear();
                        this.search.update(cx, |s, cx| s.set_value("", w, cx));
                        cx.notify();
                    }
                }))
                .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Search).with_size(px(14.0))))
                .child(div().min_w_0().flex_1().child(inser_ui::field::bare_input(&self.search, typography::INPUT, cx).small()))
        });
        let rows: Vec<AnyElement> = if n == 0 || shown.is_empty() {
            vec![pending(archived_empty(n), cx)]
        } else {
            shown.iter().map(|r| self.session_row(r, cx)).collect()
        };
        let list = group(rows, cx).id("archived-list").role(gpui_kit::Role::List).aria_label(tr("Archived sessions", "Sessions archivées"));
        div().child(page_head(tr("Archived", "Archivées"), archived_help(n), None, cx)).children(search).child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    async fn bash_ferme_la_suppression_et_permet_de_restaurer(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{WindowOptions, test::TestWindowExt as _};
        const ID: &str = "desk-1795940000000-aaaaaa";
        let store = crate::test_support::fresh(cx);
        let (window, page) = cx.update(|cx| {
            store.update(cx, |s, cx| {
                s.tasks.insert(ID.into(), serde_json::from_value(serde_json::json!({
                    "taskId": ID, "repo": "/distant/projet", "engine": "codex", "state": "idle"
                })).unwrap());
                assert!(s.archive_session(ID, cx));
            });
            gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| ArchivedPage::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            page.update(cx, |p, cx| p.ask(ID.into(), w, cx));
            w.render_frame(cx);
            assert_eq!(page.read(cx).deleting.as_deref(), Some(ID));
            store.update(cx, |s, cx| {
                s.rpc_protocol = Some(4);
                s.bash = true;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(page.read(cx).deleting.is_none());
            page.update(cx, |p, cx| p.ask(ID.into(), w, cx));
            assert!(page.read(cx).deleting.is_none());
            assert_eq!(archived_all(store.read(cx)), vec![ID]);
            store.update(cx, |s, cx| s.restore_session(ID, cx));
            assert!(archived_all(store.read(cx)).is_empty());
            assert!(store.read(cx).tasks.contains_key(ID));
        }).unwrap();
    }

    #[test]
    fn date_d_archivage() {
        use inser_core::i18n::{Language, with_language};
        let ms = 1_795_940_000_000;
        let s = archived_on(ms);
        assert!(s.starts_with(" · archived on Nov ") && s.ends_with(", 2026"), "{s}");
        with_language(Language::French, || {
            let s = archived_on(ms);
            assert!(s.starts_with(" · archivée le "), "{s}");
            let date = s.trim_start_matches(" · archivée le ");
            assert_eq!(date.len(), 10);
            assert!(date.ends_with("/11/2026"), "{date}");
        });
    }

    #[test]
    fn libelle_du_bouton_de_suppression() {
        assert_eq!(delete_confirm_label(false, false), "Delete");
        assert_eq!(delete_confirm_label(true, true), "Deleting…");
        assert_eq!(delete_confirm_label(false, true), "Retry");
    }

    #[test]
    fn textes_de_la_page() {
        assert_eq!(archived_empty(0), "No archived sessions.");
        assert_eq!(archived_empty(3), "No archived sessions match your search.");
        assert!(archived_help(2).starts_with("2 archived sessions"));
        assert!(archived_help(1).starts_with("1 archived session"));
    }
}
