//! Vue Recherche du panneau latéral, aux mesures de VS Code : titre et actions, champ avec ses
//! bascules, résumé, arbre virtualisé des résultats groupés par racine.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, Render, SharedString, Size,
    ScrollStrategy, StatefulInteractiveElement, StyledText, Styled, Subscription, Window, actions, div, px, size,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_SANS;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::OpenFile;
use inser_ui::vscode::{self, Codicon};
use inser_ui::workspace::{FileKey, WorkspaceHandle};

use super::groups::{self, GroupStatus, NavKey, Row, SearchStatus, plural};
use super::{SearchHandle, SearchModel, SearchOption};
use crate::file_icon::file_icon;
use crate::paths::{join_path, split_relative};
use crate::ui::{chevron, field_frame, mono_message, pill_count, small_button};

actions!(
    workbench_search,
    [Submit, Escape, ToggleCase, ToggleWord, ToggleRegex, FocusResults, RowUp, RowDown, RowHome, RowEnd, RowCollapse, RowExpand, RowOpen]
);

const CONTEXT: &str = "InserSearch";
const RESULTS: &str = "InserSearchResults";
const GROUP_ROW: f32 = vscode::ROW;
const FILE_ROW: f32 = vscode::ROW;
const MATCH_ROW: f32 = vscode::ROW;

pub(crate) fn init(cx: &mut App) {
    let ctx = Some("InserSearch > Input");
    cx.bind_keys([
        KeyBinding::new("enter", Submit, ctx),
        KeyBinding::new("escape", Escape, ctx),
        KeyBinding::new("alt-c", ToggleCase, ctx),
        KeyBinding::new("alt-w", ToggleWord, ctx),
        KeyBinding::new("alt-r", ToggleRegex, ctx),
        KeyBinding::new("down", FocusResults, ctx),
    ]);
    // Liste des résultats (SearchView.tsx, `onKeyDown`) : flèches, Début, Fin, replier/déplier.
    let list = Some(RESULTS);
    cx.bind_keys([
        KeyBinding::new("up", RowUp, list),
        KeyBinding::new("down", RowDown, list),
        KeyBinding::new("home", RowHome, list),
        KeyBinding::new("end", RowEnd, list),
        KeyBinding::new("left", RowCollapse, list),
        KeyBinding::new("right", RowExpand, list),
        KeyBinding::new("enter", RowOpen, list),
        KeyBinding::new("space", RowOpen, list),
    ]);
}

pub struct Search {
    model: Entity<SearchModel>,
    input: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    focus: FocusHandle,
    /// Focus de la liste des résultats, et sa ligne courante.
    results_focus: FocusHandle,
    selected: usize,
    /// Lignes affichées au dernier rendu (navigation au clavier).
    rows: Rc<Vec<Row>>,
    _subscriptions: Vec<Subscription>,
}

impl Search {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = SearchHandle::get(cx);
        let query = model.read(cx).query.clone();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(tr("Search", "Rechercher"));
            s.set_value(query, window, cx);
            s
        });
        let ws = WorkspaceHandle::get(cx);
        let subscriptions = vec![
            cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let value = input.read(cx).value().to_string();
                    this.model.update(cx, |m, cx| m.set_query(value, false, cx));
                }
            }),
            // La requête change ailleurs (Effacer, commande) : le champ suit.
            cx.observe_in(&model, window, |this, model, window, cx| {
                let query = model.read(cx).query.clone();
                if this.input.read(cx).value().as_ref() != query {
                    this.input.update(cx, |s, cx| s.set_value(query, window, cx));
                }
                cx.notify();
            }),
            cx.observe(&ws, |_, _, cx| cx.notify()),
        ];
        Self {
            model,
            input,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            results_focus: cx.focus_handle(),
            selected: 0,
            rows: Rc::new(Vec::new()),
            _subscriptions: subscriptions,
        }
    }

    /// Donne le focus au champ (Ctrl+Maj+F).
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Va à la ligne `ix` des résultats (focus de la liste, défilement si besoin).
    fn select_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        self.selected = ix.min(self.rows.len() - 1);
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
        self.results_focus.focus(window, cx);
        cx.notify();
    }

    fn step(&mut self, key: NavKey, window: &mut Window, cx: &mut Context<Self>) {
        match groups::step_row(self.selected, self.rows.len(), key) {
            Some(ix) => self.select_row(ix, window, cx),
            // Au-dessus de la première ligne : retour au champ.
            None => self.focus_input(window, cx),
        }
    }

    /// Gauche replie une ligne dépliée, droite déplie une ligne repliée.
    fn fold(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(self.selected).copied() else { return };
        let collapsed = match row {
            Row::Group { collapsed, .. } | Row::File { collapsed, .. } => collapsed,
            Row::Match { .. } => return,
        };
        if collapsed == expand
            && let Some(key) = groups::collapse_key(&self.model.read(cx).groups, row)
        {
            self.model.update(cx, |m, cx| m.toggle_collapsed(key, cx));
        }
    }

    fn toggle(&mut self, option: SearchOption, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| m.toggle_option(option, cx));
    }

    fn open(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        match row {
            Row::Match { group, file, line } => {
                let g = &m.groups[group];
                let f = &g.files[file];
                let hit = &f.matches[line];
                // L'occurrence est sélectionnée à l'ouverture (`endCol`), colonnes en caractères.
                let (col, end_col) = groups::char_columns(hit.col, hit.end_col, &hit.preview, &hit.ranges);
                let action = OpenFile {
                    file: FileKey { machine: g.machine.clone(), path: join_path(&g.root, &f.path) },
                    line: Some(hit.line as u32),
                    col: Some(col),
                    end_line: Some(hit.line as u32),
                    end_col: Some(end_col),
                };
                window.dispatch_action(Box::new(action), cx);
            }
            _ => {
                if let Some(key) = groups::collapse_key(&m.groups, row) {
                    self.model.update(cx, |m, cx| m.toggle_collapsed(key, cx));
                }
            }
        }
    }

    /// Le titre de la vue : relancer, effacer, replier les fichiers.
    fn title(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = self.model.read(cx);
        let has_query = !m.query.is_empty();
        let open: Vec<String> = self
            .rows
            .iter()
            .filter(|row| matches!(row, Row::File { collapsed: false, .. }))
            .filter_map(|row| groups::collapse_key(&m.groups, *row))
            .collect();
        vscode::view_title("search-title", tr("Search", "Recherche"), cx)
            .child(vscode::action("search-refresh", Codicon::Refresh, tr("Refresh", "Actualiser")).disabled(!has_query).on_click(cx.listener(|this, _, _, cx| {
                this.model.update(cx, |m, cx| {
                    let query = m.query.clone();
                    m.set_query(query, true, cx);
                });
            })))
            .child(
                vscode::action("search-clear", Codicon::ClearAll, tr("Clear search results (Esc)", "Effacer les résultats (Échap)"))
                    .disabled(!has_query)
                    .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.clear(cx)))),
            )
            .child(vscode::action("search-collapse", Codicon::CollapseAll, tr("Collapse all", "Tout replier")).disabled(open.is_empty()).on_click(cx.listener(
                move |this, _, _, cx| {
                    let open = open.clone();
                    this.model.update(cx, |m, cx| open.into_iter().for_each(|key| m.toggle_collapsed(key, cx)));
                },
            )))
            .into_any_element()
    }

    fn field(&self, has_folder: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let options = self.model.read(cx).options;
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let toggle = |id: &'static str, icon: Codicon, label: &'static str, key: &'static str, pressed: bool, option, cx: &mut Context<Self>| {
            let this = cx.entity();
            small_button(
                id,
                icon,
                format!("{label} (Alt+{key})"),
                pressed,
                true,
                move |_, _, cx| this.update(cx, |s, cx| s.toggle(option, cx)),
                cx,
            )
        };
        div()
            .flex_none()
            .px(px(12.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .child(
                field_frame(cx)
                    .h(px(26.0))
                    .gap(px(2.0))
                    .pr(px(2.0))
                    .when(focused, |d| d.border_color(t.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(6.0))
                            .child(inser_ui::field::bare_input(&self.input, typography::INPUT, cx).small().disabled(!has_folder)),
                    )
                    .child(toggle("search-case", Codicon::CaseSensitive, tr("Match case", "Respecter la casse"), "C", options.case_sensitive, SearchOption::CaseSensitive, cx))
                    .child(toggle("search-word", Codicon::WholeWord, tr("Whole word", "Mot entier"), "W", options.whole_word, SearchOption::WholeWord, cx))
                    .child(toggle("search-regex", Codicon::Regex, tr("Regular expression", "Expression régulière"), "R", options.regex, SearchOption::Regex, cx)),
            )
            .into_any_element()
    }

    fn summary(&self, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let m = self.model.read(cx);
        let p = |text: String| {
            div()
                .id("search-summary")
                .role(gpui_kit::Role::Label)
                .aria_label(text.clone())
                .px(px(12.0))
                .pt(px(4.0))
                .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                .text_color(t.fg_muted)
                .child(text)
                .into_any_element()
        };
        match m.status {
            SearchStatus::Idle => p(tr(
                "Type to search all files in the workspace.",
                "Saisissez un texte pour le chercher dans tous les fichiers du workspace.",
            ).into()),
            SearchStatus::Invalid | SearchStatus::Error => {
                let title = if m.status == SearchStatus::Invalid {
                    tr("Invalid regular expression", "Expression régulière invalide")
                } else {
                    tr("Search failed", "La recherche a échoué")
                };
                div()
                    .px(px(12.0))
                    .pt(px(4.0))
                    .child(
                        div()
                            .id("search-error")
                            .role(gpui_kit::Role::Label)
                            .aria_label(title)
                            .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                            .text_color(t.danger)
                            .child(title),
                    )
                    .when_some(m.message.clone(), |d, msg| {
                        let msg = msg.strip_prefix("Invalid regular expression: ")
                            .or_else(|| msg.strip_prefix("expression régulière invalide : "))
                            .unwrap_or(&msg)
                            .to_string();
                        d.child(mono_message(msg, cx).mt(px(6.0)))
                    })
                    .into_any_element()
            }
            SearchStatus::Done if m.file_count == 0 => p(tr_format!("No results for “{}”.", "Aucun résultat pour « {} ».", m.query)),
            _ => {
                let line = if m.status == SearchStatus::Running && m.file_count == 0 {
                    tr("Searching…", "Recherche…").to_string()
                } else {
                    tr_format!("{} in {}{}", "{} dans {}{}",
                        plural(m.match_count, tr("result", "résultat"), tr("results", "résultats")),
                        plural(m.file_count, tr("file", "fichier"), tr("files", "fichiers")),
                        if m.status == SearchStatus::Running { "…" } else { "" }
                    )
                };
                div()
                    .id("search-summary")
                    .role(gpui_kit::Role::Label)
                    .aria_label(line.clone())
                    .px(px(12.0))
                    .pb(px(6.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                    .text_color(t.fg_muted)
                    .child(line)
                    .when(m.truncated, |d| {
                        let message = tr("Results truncated. Refine your search to see all matches.", "Résultats tronqués : affinez la recherche pour tout voir.");
                        d.child(div().id("search-truncated").role(gpui_kit::Role::Label).aria_label(message).text_color(t.fg).child(message))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_rows(&mut self, range: Range<usize>, rows: &[Row], headers: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|ix| rows.get(ix).copied().map(|row| (ix, row))).map(|(ix, row)| {
                // Une colonne étire la ligne à toute la largeur, marges comprises.
                div().flex().flex_col().w_full().child(self.render_row(ix, row, headers, window, cx)).into_any_element()
            })
            .collect()
    }

    fn render_row(&self, ix: usize, row: Row, headers: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        // Ligne courante de la liste qui a le focus (`focus-visible` d'origine) : fond actif.
        let current = ix == self.selected && self.results_focus.is_focused(window);
        let m = self.model.read(cx);
        let base = |id: ElementId, h: f32| {
            div()
                .id(id)
                // « Button » et non « ListBoxOption » : ce dernier est un texte statique pour macOS.
                .role(gpui_kit::Role::Button)
                .aria_selected(current)
                .mx(px(4.0))
                .h(px(h))
                .flex()
                .items_center()
                .gap(px(6.0))
                .pr(px(4.0))
                .rounded(px(vscode::RADIUS_SMALL))
                .cursor_pointer()
                .hover(move |s| s.bg(t.panel_hover))
                .when(current, |d| d.bg(t.panel_active))
        };
        let el = match row {
            Row::Group { group, collapsed } => {
                let g = &m.groups[group];
                let note = match g.status {
                    GroupStatus::Skipped | GroupStatus::Error => g.message.clone().unwrap_or_default(),
                    _ => format!(
                        "{}{}",
                        plural(g.files.len(), tr("file", "fichier"), tr("files", "fichiers")),
                        if g.status == GroupStatus::Running { "…" } else { "" }
                    ),
                };
                let title: SharedString = match &g.message {
                    Some(msg) => format!("{} — {msg}", g.root).into(),
                    None => g.root.clone().into(),
                };
                base(ElementId::Name(groups::group_row_key(g.folder_id).into()), GROUP_ROW)
                    .aria_label(g.label.clone())
                    .aria_description(title.clone())
                    .aria_expanded(!collapsed)
                    .pl(px(4.0))
                    .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                    .text_color(if g.status == GroupStatus::Skipped { t.fg_faint } else { t.fg })
                    .child(chevron(!collapsed, !g.files.is_empty(), cx))
                    .child(Icon::from(Codicon::RootFolder).with_size(px(16.0)).text_color(t.fg_muted).flex_none())
                    .child(div().flex_none().truncate().child(g.label.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(if g.status == GroupStatus::Error { t.danger } else { t.fg_faint })
                            .child(note),
                    )
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            }
            Row::File { group, file, collapsed } => {
                let g = &m.groups[group];
                let f = &g.files[file];
                let (dir, name) = split_relative(&f.path);
                let path: SharedString = f.path.clone().into();
                base(ElementId::Name(groups::file_row_key(g.folder_id, &f.path).into()), FILE_ROW)
                    .aria_label(path.clone())
                    .aria_expanded(!collapsed)
                    .pl(px(if headers { 18.0 } else { 4.0 }))
                    .text_color(t.fg)
                    .child(chevron(!collapsed, true, cx))
                    .child(file_icon(name, 16.0, cx))
                    .child(div().flex_none().truncate().child(name.to_string()))
                    .child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(dir.to_string()))
                    .child(pill_count(f.matches.len(), cx))
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(path.clone(), window, cx))
            }
            Row::Match { group, file, line } => {
                let g = &m.groups[group];
                let f = &g.files[file];
                let hit = &f.matches[line];
                let (text, highlights) = preview_text(&hit.preview, &hit.ranges, &t);
                base(ElementId::Name(format!("m:{}:{}:{}", g.folder_id, f.path, hit.line).into()), MATCH_ROW)
                    // Nom : le texte de la ligne (numéro, extrait) ; le fichier en description.
                    .aria_label(format!("{} {}", hit.line, text.trim()))
                    .aria_description(f.path.clone())
                    .pl(px(if headers { 40.0 } else { 26.0 }))
                    .text_color(t.fg)
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(28.0))
                            .flex()
                            .justify_end()
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .tabular_nums()
                            .text_color(t.fg_faint)
                            .child(hit.line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_role(typography::CODE_INLINE, cx)
                            .child(StyledText::new(text).with_highlights(highlights)),
                    )
            }
        };
        el.on_click(cx.listener(move |this, _, window, cx| {
            this.selected = ix;
            this.open(row, window, cx)
        }))
        .into_any_element()
    }
}

/// Texte d'un extrait et ses surlignages (`selection` + `fg`), en plages d'octets.
fn preview_text(preview: &str, ranges: &[[u32; 2]], t: &inser_ui::Tokens) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (part, hit) in groups::preview_parts(preview, ranges) {
        let start = text.len();
        text.push_str(&part);
        if hit {
            highlights.push((
                start..text.len(),
                HighlightStyle { color: Some(t.fg.into()), background_color: Some(t.selection.into()), ..Default::default() },
            ));
        }
    }
    (text.into(), highlights)
}

impl Focusable for Search {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let has_folder = !WorkspaceHandle::get(cx).read(cx).folders.is_empty();
        let title = self.title(cx);
        let field = self.field(has_folder, window, cx);
        let root = div()
            .id("search-view")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .text_role(typography::BODY, cx)
            .on_action(cx.listener(|this, _: &Submit, _, cx| {
                let q = this.model.read(cx).query.clone();
                this.model.update(cx, |m, cx| m.set_query(q, true, cx));
            }))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.model.read(cx).query.is_empty() {
                    cx.propagate();
                } else {
                    this.model.update(cx, |m, cx| m.clear(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &FocusResults, window, cx| this.select_row(0, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleCase, _, cx| this.toggle(SearchOption::CaseSensitive, cx)))
            .on_action(cx.listener(|this, _: &ToggleWord, _, cx| this.toggle(SearchOption::WholeWord, cx)))
            .on_action(cx.listener(|this, _: &ToggleRegex, _, cx| this.toggle(SearchOption::Regex, cx)))
            .child(title)
            .child(field);
        if !has_folder {
            return root.child(
                div()
                    .id("search-empty")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr("Open a folder to search its files.", "Ouvrez un dossier pour rechercher dans ses fichiers."))
                    .px(px(12.0))
                    .pt(px(4.0))
                    .line_height(typography::scaled(typography::leading::ROW_PX, cx))
                    .text_color(t.fg_muted)
                    .child(tr("Open a folder to search its files.", "Ouvrez un dossier pour rechercher dans ses fichiers.")),
            );
        }

        let m = self.model.read(cx);
        // Plusieurs racines : résultats groupés par dossier, avec les dossiers non cherchés.
        let headers = m.groups.len() > 1 || m.groups.iter().any(|g| g.status == GroupStatus::Skipped);
        let rows: Rc<Vec<Row>> = Rc::new(groups::build_rows(&m.groups, &m.collapsed, headers));
        self.rows = rows.clone();
        if self.selected >= rows.len() {
            self.selected = rows.len().saturating_sub(1);
        }
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            rows.iter()
                .map(|r| {
                    let h = match r {
                        Row::Group { .. } => GROUP_ROW,
                        Row::File { .. } => FILE_ROW,
                        Row::Match { .. } => MATCH_ROW,
                    };
                    size(px(0.0), px(h))
                })
                .collect(),
        );
        let summary = self.summary(cx);
        let list_rows = rows.clone();
        root.child(summary).when(!rows.is_empty(), |d| {
            d.child(
                div()
                    .id("search-results-list")
                    .key_context(RESULTS)
                    .track_focus(&self.results_focus)
                    .flex_1()
                    .min_h_0()
                    .pb(px(8.0))
                    .on_action(cx.listener(|this, _: &RowUp, window, cx| this.step(NavKey::Up, window, cx)))
                    .on_action(cx.listener(|this, _: &RowDown, window, cx| this.step(NavKey::Down, window, cx)))
                    .on_action(cx.listener(|this, _: &RowHome, window, cx| this.step(NavKey::Home, window, cx)))
                    .on_action(cx.listener(|this, _: &RowEnd, window, cx| this.step(NavKey::End, window, cx)))
                    .on_action(cx.listener(|this, _: &RowCollapse, _, cx| this.fold(false, cx)))
                    .on_action(cx.listener(|this, _: &RowExpand, _, cx| this.fold(true, cx)))
                    .on_action(cx.listener(|this, _: &RowOpen, window, cx| {
                        if let Some(row) = this.rows.get(this.selected).copied() {
                            this.open(row, window, cx);
                        }
                    }))
                    .child(
                    v_virtual_list(cx.entity(), "search-results", sizes, move |this, range, window, cx| {
                        this.render_rows(range, &list_rows, headers, window, cx)
                    })
                    .track_scroll(&self.scroll)
                    .size_full(),
                ),
            )
        })
    }
}
