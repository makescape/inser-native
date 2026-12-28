//! Sommaire de la fenêtre. Aucune lecture de fichier, demande de diff ou action de revue
//! ne part d'ici. Seul un choix explicite montre l'onglet du volet voulu.

use gpui_kit::{Role, ScrollStrategy, UniformListScrollHandle, uniform_list};
use inser_agents::derive::{file_summary, repository};
use inser_agents::harness::{Changes, ChangesState};
use inser_agents::review::code_lines::{ChangeKind, Detail, DiffFile};
use inser_agents::review::diff_list::{FileKey, is_test_path};
use inser_agents::review::diff_view::DiffView;
use inser_agents::review::files::compare::{DiffCompare, DiffScope, ScopeState, ScopeView};
use inser_agents::store::ChangesSlot;
use inser_agents_ui::review::diff_list::DiffList;
use inser_agents_ui::review::diff_list::texts::{change_icon, change_text, file_title, part_text, repository_text};

use super::*;

pub(super) struct Overview {
    pub(super) choices: Rc<Choices>,
    pub(super) focus: FocusHandle,
    scroll: UniformListScrollHandle,
    compare: Entity<DiffCompare>,
    prefs: Entity<DiffView>,
    _observe: [Subscription; 2],
    sources: Vec<Source>,
    rows: Rc<Vec<Row>>,
    generation: usize,
    selected: Option<usize>,
}

/// Une nouvelle lecture ou un changement de portée invalide les gestes sur l'ancien sommaire,
/// même si le nombre et le nom des fichiers sont restés les mêmes.
#[derive(PartialEq, Eq)]
struct Source {
    scope: DiffScope,
    revision: (u64, u64),
    files: (usize, usize),
    status: Option<&'static str>,
    hide_tests: bool,
}

enum Loaded<'a> {
    Session(&'a Changes),
    Other(&'a ScopeView),
}

fn loaded<'a>(task: &str, store: &'a AgentsStore, compare: &'a DiffCompare, cx: &App) -> Result<Loaded<'a>, &'static str> {
    let absent = tr("Not loaded", "Non chargé");
    let loading = tr("Loading…", "Chargement…");
    let unavailable = tr("Unavailable", "Indisponible");
    let data = match store.changes.get(task) {
        None => return Err(absent),
        Some(ChangesSlot::Loading { .. }) => return Err(loading),
        Some(ChangesSlot::Ready { data }) => data,
        _ => return Err(unavailable),
    };
    match data.state {
        ChangesState::Ready if data.repo.is_empty() => return Err(unavailable),
        ChangesState::Ready => {}
        ChangesState::Starting => return Err(loading),
        ChangesState::FolderMissing => return Err(tr("Folder missing", "Dossier introuvable")),
    }
    let diff = compare.diff_of(task);
    match &diff.state {
        ScopeState::Session if diff.scope == DiffScope::Session => Ok(Loaded::Session(data)),
        ScopeState::Loading { .. } => Err(loading),
        ScopeState::Ready(_) if diff.scope != DiffScope::Session => DiffList::current_comparison(task, store, compare, cx)
            .map(Loaded::Other).ok_or(unavailable),
        _ => Err(unavailable),
    }
}

struct Row {
    pane: usize,
    file: Option<(FileKey, ChangeKind)>,
    id: String,
    title: String,
    detail: String,
    count: String,
    label: String,
}

impl Overview {
    pub(super) fn new(choices: Rc<Choices>, cx: &mut Context<ContextPanel>) -> Self {
        let compare = DiffCompare::global(cx);
        let prefs = DiffView::global(cx);
        let observe = [
            cx.observe(&compare, |_, _, cx| cx.notify()),
            cx.observe(&prefs, |_, _, cx| cx.notify()),
        ];
        Self {
            choices, focus: cx.focus_handle().tab_stop(true), scroll: UniformListScrollHandle::new(),
            compare, prefs, _observe: observe, sources: Vec::new(), rows: Rc::default(), generation: 0, selected: None,
        }
    }

    fn sources(&self, store: &AgentsStore, cx: &App) -> Vec<Source> {
        let compare = self.compare.read(cx);
        let hide_tests = self.prefs.read(cx).prefs().hide_tests;
        self.choices.panes.iter().map(|p| {
            let id = &p.task;
            let (files, status) = match loaded(id, store, compare, cx) {
                Ok(Loaded::Session(data)) => ((data.files.as_ptr() as usize, data.files.len()), None),
                Ok(Loaded::Other(view)) => ((view.files.as_ptr() as usize, view.files.len()), None),
                Err(message) => ((0, 0), Some(message)),
            };
            Source {
                scope: compare.diff_of(id).scope.clone(),
                revision: (store.changes_revision(id), compare.revision(id)),
                files, status, hide_tests,
            }
        }).collect()
    }

    fn refresh(&mut self, store: &AgentsStore, cx: &App) {
        let next = self.sources(store, cx);
        if self.sources == next {
            return;
        }
        let mut rows = Vec::new();
        for (pane, source) in next.iter().enumerate() {
            let p = &self.choices.panes[pane];
            let title = tr_format!("Pane {}", "Volet {}", p.label);
            let mut scope = source.scope.label();
            let files = loaded(&p.task, store, self.compare.read(cx), cx);
            let mut partial = false;
            if let Ok(Loaded::Session(data)) = &files {
                if data.checkpoint.is_none() {
                    scope.push_str(tr(" · working tree", " · dossier actuel"));
                }
                partial = data.truncated;
            } else if let Ok(Loaded::Other(view)) = &files {
                if source.scope == DiffScope::LastTurn && let Some(n) = view.turn {
                    scope.push_str(&format!(" {n}"));
                }
                partial = view.files_omitted > 0;
            }
            let start = rows.len();
            rows.push(Row {
                pane, id: format!("diff-all-pane-{pane}"), file: None, title: title.clone(),
                detail: String::new(), count: String::new(), label: String::new(),
            });
            let mut hidden = false;
            let mut append = |index: usize, file: &DiffFile, (add, del): (usize, usize)| {
                if source.hide_tests && file.repository.is_none() && is_test_path(&file.path) {
                    hidden = true;
                    return;
                }
                let name = file_title(file);
                let part = part_text(file.part);
                let detail = if part.is_empty() { change_text(file.change) } else { part };
                let count = if file.repository.is_some() {
                    repository_text().to_owned()
                } else if file.binary {
                    tr("Binary", "Binaire").to_owned()
                } else if file.uncounted() {
                    tr("Incomplete", "Incomplet").to_owned()
                } else if (add, del) == (0, 0) && file.detail() != Detail::NoContentChange {
                    String::new()
                } else {
                    format!("+{add} −{del}")
                };
                // Le numéro garde le volet identifiable quand son titre a défilé.
                let number = p.number;
                let mut label = format!("{title}, {scope}, {name}, {detail}");
                if !count.is_empty() {
                    label.push_str(&format!(", {count}"));
                }
                let detail = tr_format!("Pane {number} · {detail}", "Volet {number} · {detail}");
                rows.push(Row {
                    pane, id: format!("diff-all-file-{pane}-{index}"), file: Some((FileKey::of(file), file.change)),
                    title: name, detail, count, label,
                });
            };
            match files {
                Ok(Loaded::Session(data)) => {
                    for (i, file) in data.files.iter().enumerate() {
                        let mut summary = DiffFile::from_harness(&file_summary(file));
                        summary.repository = repository(file);
                        append(i, &summary, (file.add as usize, file.del as usize));
                    }
                }
                Ok(Loaded::Other(view)) => {
                    for (i, file) in view.files.iter().enumerate() {
                        append(i, file, file.changed());
                    }
                }
                Err(_) => {}
            }
            let n = rows.len() - start - 1;
            let heading = &mut rows[start];
            let mut labels: Vec<_> = source.status.into_iter().collect();
            if partial {
                labels.push(tr("Partial", "Partiel"));
            }
            if hidden {
                labels.push(tr("Tests hidden", "Tests masqués"));
            }
            if n == 0 && labels.is_empty() {
                labels.push(tr("No changes", "Aucun changement"));
            }
            labels.push(&scope);
            heading.detail = labels.join(" · ");
            heading.label = format!("{title}, {}", heading.detail);
            if n > 0 {
                heading.count = n.to_string();
                heading.label.push_str(&format!(", {n}"));
            }
        }
        // Un emplacement peut désormais correspondre à un autre fichier. Une flèche est
        // requise avant une nouvelle activation au clavier après actualisation.
        self.selected = self.sources.is_empty().then_some(0);
        self.sources = next;
        self.rows = Rc::new(rows);
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Selector {
    pub(in crate::context_panel) fn leave_overview(&mut self) {
        self.overview = None;
        self.cached = None;
    }
}

impl ContextPanel {
    fn open_from_overview(&mut self, rows: &Rc<Vec<Row>>, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(all) = &self.change_panes.overview else { return };
        let Some(row) = rows.get(index) else { return };
        if !Rc::ptr_eq(&all.rows, rows) || !Choices::read(self, window, cx).is_some_and(|now| all.choices.same(&now))
            || all.sources != all.sources(self.store.read(cx), cx)
        {
            cx.notify();
            return;
        }
        let task = all.choices.panes[row.pane].task.clone();
        let same = row.pane == all.choices.active;
        if let Some((key, _)) = &row.file
            && !self.changes_tab(&task, window, cx).update(cx, |tab, cx| tab.show_cached_file(key, cx))
        {
            return;
        }
        self.change_panes.overview = None;
        self.store.update(cx, |s, cx| {
            // Le chemin seul ferait revenir à la portée Session. La partie locale vient
            // déjà d'être révélée par sa clé complète dans la bonne liste.
            s.show_changes(&task, None, cx);
            if same && row.file.is_none() && !matches!(s.changes.get(&task), Some(ChangesSlot::Ready { .. } | ChangesSlot::Loading { .. })) {
                s.load_changes(&task, cx).detach();
            }
        });
        if row.file.is_some() {
            self.change_panes.cached = self.store.read(cx).changes_focus.as_ref().map(|f| (task, f.tick));
        }
        window.focus(&self.change_panes.focus, cx);
        cx.notify();
    }

    fn overview_key(&mut self, e: &KeyDownEvent, rows: &Rc<Vec<Row>>, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let Some(all) = &mut self.change_panes.overview else { return };
        if m.control || m.alt || m.platform || !Rc::ptr_eq(&all.rows, rows) {
            return;
        }
        let last = rows.len().saturating_sub(1);
        let next = match e.keystroke.key.as_str() {
            "home" => 0,
            "end" => last,
            "down" => all.selected.map_or(0, |i| (i + 1).min(last)),
            "up" => all.selected.map_or(last, |i| i.saturating_sub(1)),
            "enter" | "space" => {
                cx.stop_propagation();
                if let Some(i) = all.selected {
                    self.open_from_overview(rows, i, window, cx);
                }
                return;
            }
            "escape" => {
                cx.stop_propagation();
                self.change_panes.leave_overview();
                window.focus(&self.change_panes.focus, cx);
                cx.notify();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        all.selected = Some(next);
        all.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(in crate::context_panel) fn change_overview(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let all = self.change_panes.overview.as_mut()?;
        all.refresh(self.store.read(cx), cx);
        let selected = all.selected;
        let focused = all.focus.is_focused(window);
        let keyed = all.rows.clone();
        let rows = keyed.clone();
        let this = cx.weak_entity();
        let t = *cx.tokens();
        let intro = tr("Read only · raw counts", "Lecture seule · totaux bruts");
        let detail = tr(
            "Loaded changes only. Read only. Line counts include whitespace.",
            "Changements déjà chargés, en lecture seule. Les totaux incluent les changements d’espaces.",
        );
        // GPUI rattache un relâchement à l'id de l'appui. Une nouvelle génération
        // sépare deux lignes de même rang lorsque le diff a changé entre les deux.
        let list = uniform_list(("diff-all-list", all.generation), rows.len(), move |range, _, cx| {
            range.map(|index| {
                let row = &rows[index];
                let selected = selected == Some(index);
                let label = row.label.clone();
                let open = rows.clone();
                let this = this.clone();
                let (icon, tone) = row.file.as_ref().map_or((Lucide::Folder, t.fg), |(_, kind)| change_icon(*kind, &t));
                div()
                    .id(SharedString::from(row.id.clone()))
                    .role(Role::Button)
                    .aria_label(row.label.clone())
                    .aria_selected(selected)
                    .flex().min_w_0().h(px(46.)).w_full().gap(px(6.)).items_center().px(px(8.))
                    .rounded(px(6.)).cursor_pointer()
                    .when(row.file.is_none(), |d| d.bg(t.fills().button))
                    .when(selected, |d| d.bg(t.panel_active))
                    .when(focused && selected, |d| d.shadow(vec![focus_ring(t.accent)]))
                    .hover(move |d| d.bg(t.panel_hover))
                    .tooltip(move |window, cx| tooltip(label.clone(), window, cx))
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |panel, cx| panel.open_from_overview(&open, index, window, cx));
                    })
                    .child(Icon::new(icon).with_size(px(14.)).text_color(tone).flex_none())
                    .child(div().flex().flex_col().min_w_0().flex_1()
                        .child(div().w_full().truncate().when(row.file.is_some(), |d| d.text_ellipsis_start())
                            .text_role(typography::THREAD_META, cx).text_color(t.fg).child(row.title.clone()))
                        .child(div().flex().min_w_0().items_center().gap(px(4.)).text_role(typography::META, cx).text_color(t.fg_muted)
                            .child(div().flex_1().min_w_0().truncate().child(row.detail.clone()))
                            .child(div().flex_none().child(row.count.clone()))))
                    .test_support()
            }).collect()
        }).track_scroll(&all.scroll).size_full();
        Some(div()
            .id("diff-all-panes")
            .role(Role::List)
            .aria_label(detail)
            .track_focus(&all.focus)
            .on_key_down(cx.listener(move |panel, e: &KeyDownEvent, window, cx| panel.overview_key(e, &keyed, window, cx)))
            .flex().flex_col().flex_1().min_h_0().min_w_0().px(px(6.))
            .child(div().id("diff-all-caption").flex_none().mx(px(4.)).my(px(6.)).truncate()
                .text_role(typography::META, cx).text_color(t.fg_muted).child(intro)
                .tooltip(move |window, cx| tooltip(detail, window, cx)))
            .child(div().flex_1().min_h_0().child(list))
            .test_support()
            .into_any_element())
    }
}
