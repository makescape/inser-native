//! « Projets » (Studio) : le sélecteur ouvert par le filtre de la barre latérale, comme dans T3 Code.
//! Un clic ne garde que ce projet, Maj+clic en ajoute ou en retire un, « Tous les projets » les
//! montre tous. Le clic droit ou « ⋯ » ouvre les actions du projet.

use gpui_kit::base::{ObservedElement, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use inser_agents::derive::shown_project;
use inser_agents::search::{ProjectGroup, fold};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use crate::session_list::monogram_tile;

/// Largeur du sélecteur, et hauteur d'une ligne.
pub(crate) const WIDTH: f32 = 288.0;
const ROW: f32 = 32.0;
const TILE: f32 = 16.0;

/// Une ligne du sélecteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScopeRow {
    Add,
    All,
    Project { key: String, name: String },
}

/// Les lignes pour `query` : une recherche ne garde que les projets dont le nom la contient.
pub(crate) fn scope_rows(groups: &[ProjectGroup], pinned: &[String], query: &str) -> Vec<ScopeRow> {
    let wanted = fold(query.trim());
    let mut groups: Vec<&ProjectGroup> = groups.iter().collect();
    groups.sort_by_key(|g| pinned.iter().position(|key| *key == g.key).unwrap_or(usize::MAX));
    let projects = groups
        .into_iter()
        .map(|g| ScopeRow::Project { key: g.key.clone(), name: shown_project(&g.name) })
        .filter(|row| wanted.is_empty() || matches!(row, ScopeRow::Project { name, .. } if fold(name).contains(&wanted)));
    let fixed = if wanted.is_empty() { vec![ScopeRow::Add, ScopeRow::All] } else { vec![] };
    fixed.into_iter().chain(projects).collect()
}

/// Ce que le sélecteur demande à la barre latérale.
pub(crate) enum ScopeEvent {
    /// Le menu d'un projet, au point donné.
    Actions { key: String, at: Point<Pixels> },
}

pub(crate) struct ProjectScope {
    store: Entity<AgentsStore>,
    search: Entity<InputState>,
    /// La ligne choisie au clavier ou survolée.
    at: usize,
    scroll: ScrollHandle,
    /// Le bouton qui l'ouvre : son clic le referme déjà.
    trigger: Bounds<Pixels>,
    _events: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for ProjectScope {}
impl EventEmitter<ScopeEvent> for ProjectScope {}

impl ProjectScope {
    pub fn new(trigger: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search projects…", "Rechercher un projet…")));
        search.update(cx, |search, cx| search.focus(window, cx));
        let events = [
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.at = 0;
                    cx.notify();
                }
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        // Le projet montré est sous la main ; sinon « Tous les projets ».
        let s = store.read(cx);
        let rows = scope_rows(&crate::sidebar::groups_of(s), &s.pinned_projects, "");
        let at = rows.iter().position(|row| matches!(row, ScopeRow::Project { key, .. } if s.project_filter.contains(key))).unwrap_or(1);
        Self { store, search, at, scroll: ScrollHandle::new(), trigger, _events: events }
    }

    fn rows(&self, cx: &App) -> Vec<ScopeRow> {
        let s = self.store.read(cx);
        scope_rows(&crate::sidebar::groups_of(s), &s.pinned_projects, &self.search.read(cx).value())
    }

    /// `more` (Maj) : ajoute ou retire le projet, le sélecteur reste ouvert.
    fn choose(&mut self, row: &ScopeRow, more: bool, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| match row {
            ScopeRow::Add => s.set_adding_project(true, cx),
            ScopeRow::All => s.set_project_filter(vec![], cx),
            ScopeRow::Project { key, .. } if more => s.toggle_project_filter(Some(key), cx),
            ScopeRow::Project { key, .. } => s.set_project_filter(vec![key.clone()], cx),
        });
        if !more || !matches!(row, ScopeRow::Project { .. }) {
            cx.emit(DismissEvent);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        match e.keystroke.key.as_str() {
            "escape" => cx.emit(DismissEvent),
            "down" if !rows.is_empty() => self.at = (self.at + 1) % rows.len(),
            "up" if !rows.is_empty() => self.at = (self.at + rows.len() - 1) % rows.len(),
            "enter" if !self.search.read(cx).is_composing() => {
                if let Some(row) = rows.get(self.at) {
                    self.choose(&row.clone(), e.keystroke.modifiers.shift, cx);
                }
            }
            _ => return,
        }
        self.scroll.scroll_to_item(self.at);
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, i: usize, row: &ScopeRow, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let (label, picked): (SharedString, bool) = match row {
            ScopeRow::Add => (tr("Add project", "Ajouter un projet").into(), false),
            ScopeRow::All => (tr("All projects", "Tous les projets").into(), s.project_filter.is_empty()),
            ScopeRow::Project { key, name } => (name.clone().into(), s.project_filter.contains(key)),
        };
        let icon = match row {
            ScopeRow::Add => Icon::new(Lucide::FolderPlus).with_size(px(TILE)).text_color(t.fg_muted).into_any_element(),
            ScopeRow::All => Icon::new(Lucide::Folder).with_size(px(TILE)).text_color(t.fg_muted).into_any_element(),
            ScopeRow::Project { name, .. } => monogram_tile(name, TILE, cx),
        };
        let current = self.at == i;
        let group = SharedString::from(format!("agents-scope-{i}"));
        let project = match row {
            ScopeRow::Project { key, name } => Some((key.clone(), name.clone(), s.pinned_projects.contains(key))),
            _ => None,
        };
        let chosen = row.clone();
        div()
            .id(group.clone())
            .test_support()
            .role(gpui_kit::Role::ListBoxOption)
            .aria_label(label.clone())
            .aria_selected(picked)
            .group(group.clone())
            .h(px(ROW))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .when(current, |d| d.bg(t.veil(0.09)))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on && this.at != i {
                    this.at = i;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| this.choose(&chosen, e.modifiers().shift, cx)))
            .when_some(project.clone(), |d, (key, ..)| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ScopeEvent::Actions { key: key.clone(), at: e.position });
                    }),
                )
            })
            .child(
                div().relative().flex_none().child(icon).when(picked, |d| {
                    // La pastille mord sur l'icône, avec le liseré du fond.
                    d.child(
                        div().absolute().left(px(7.0)).top(px(7.0)).size(px(14.0)).rounded_full().bg(t.raised).flex().items_center().justify_center().child(
                            div()
                                .size(px(12.0))
                                .rounded_full()
                                .bg(gpui_kit::rgb(0x346bf1))
                                .text_color(gpui_kit::white())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(Lucide::Check).with_size(px(8.0))),
                        ),
                    )
                }),
            )
            .child(div().min_w_0().flex_1().truncate().text_role(typography::THREAD_TITLE.weight(gpui_kit::FontWeight::NORMAL), cx).text_color(t.fg).child(label))
            .when_some(project, |d, (key, name, pinned)| {
                let (pin_key, more_key) = (key.clone(), key);
                let pin_label = if pinned { tr_format!("Unpin {name}", "Désépingler {name}") } else { tr_format!("Pin {name}", "Épingler {name}") };
                d.child(
                    action(format!("agents-scope-pin-{i}"), if pinned { Lucide::PinOff } else { Lucide::Pin }, pin_label, cx)
                        .when(!pinned, |b| b.opacity(0.0).group_hover(group.clone(), |b| b.opacity(1.0)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.pin_project(&pin_key, !pinned, cx));
                        })),
                )
                .child(
                    action(format!("agents-scope-more-{i}"), Lucide::Ellipsis, tr_format!("Actions for {name}", "Actions de {name}"), cx)
                        .opacity(0.0)
                        .group_hover(group, |b| b.opacity(1.0))
                        .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ScopeEvent::Actions { key: more_key.clone(), at: e.position() });
                        })),
                )
            })
            .into_any_element()
    }
}

/// Un bouton de 24 px au bout d'une ligne.
fn action(id: String, icon: Lucide, label: String, cx: &App) -> ObservedElement<gpui_kit::Stateful<gpui_kit::Div>> {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .size(px(24.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .text_color(t.fg_muted)
        .hover(move |d| d.bg(t.veil(0.08)).text_color(t.fg))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        .child(Icon::new(icon).with_size(px(14.0)))
}

impl Focusable for ProjectScope {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for ProjectScope {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let rows = self.rows(cx);
        self.at = self.at.min(rows.len().saturating_sub(1));
        let focused = self.search.focus_handle(cx).is_focused(window);
        inser_ui::primitives::floating(cx)
            .id("agents-project-scope")
            .test_support()
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr("Projects", "Projets"))
            .key_context("AgentsOverlay")
            .occlude()
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if !this.trigger.contains(&e.position) {
                    cx.emit(DismissEvent);
                }
            }))
            .child(
                div()
                    .mx(px(12.0))
                    .h(px(42.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(if focused { gpui_kit::rgb(0x346bf1) } else { t.hairline })
                    .text_color(t.fg)
                    .child(Icon::new(Lucide::Search).with_size(px(16.0)).text_color(t.fg_faint))
                    .child(div().min_w_0().flex_1().child(inser_ui::field::bare_input(&self.search, typography::THREAD_TITLE.weight(gpui_kit::FontWeight::NORMAL), cx).small())),
            )
            .child(
                div()
                    .id("agents-project-scope-rows")
                    .role(gpui_kit::Role::ListBox)
                    .max_h(px(10.0 * ROW))
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(rows.is_empty(), |d| {
                        let none = tr("No matching projects.", "Aucun projet ne correspond.");
                        d.child(div().py(px(16.0)).text_center().text_role(typography::THREAD_META, cx).text_color(t.fg_muted).child(none))
                    })
                    .children(rows.iter().enumerate().map(|(i, row)| self.row(i, row, cx)).collect::<Vec<_>>()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_projets_epingles_passent_devant_et_la_recherche_ignore_les_accents() {
        let group = |key: &str, name: &str| ProjectGroup { key: key.into(), name: name.into(), path: None, listed: vec![], all: vec![] };
        let groups = [group("/a", "atelier"), group("/b", "Barre"), group("/e", "Éditeur")];
        let names = |pinned: &[&str], query: &str| -> Vec<String> {
            let pinned: Vec<String> = pinned.iter().map(|p| p.to_string()).collect();
            scope_rows(&groups, &pinned, query)
                .into_iter()
                .map(|row| match row {
                    ScopeRow::Add => "+".into(),
                    ScopeRow::All => "*".into(),
                    ScopeRow::Project { name, .. } => name,
                })
                .collect()
        };
        assert_eq!(names(&[], ""), ["+", "*", "atelier", "Barre", "Éditeur"]);
        assert_eq!(names(&["/e"], ""), ["+", "*", "Éditeur", "atelier", "Barre"]);
        assert_eq!(names(&[], " edi "), ["Éditeur"]);
        assert!(names(&[], "zzz").is_empty());
    }
}
