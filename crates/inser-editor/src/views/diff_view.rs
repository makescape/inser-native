//! Diff en lecture seule d'un onglet (editor/DiffView.tsx, `unifiedMergeView` de
//! CodeMirror) : le fichier entier, lignes supprimées intercalées, zones inchangées repliées
//! (« N lignes inchangées », un clic les déplie), recherche (Ctrl+F) et sélection de
//! l'éditeur ; relu quand l'état Git change.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::{
    Editor, EditorState, FoldRange, GutterDecoration, GutterDecorationCollection, LineDecoration,
    LineDecorationCollection, LineDecorationProvider,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography;
use inser_ui::core::CoreHandle;
use inser_ui::primitives::Lucide;

use super::common::{header_button, icon, small_icon_button};
use crate::model::{DiffSource, DiffSpec, GroupId, TabKey};
use crate::paths::relative_path;
use crate::store::{EditorHandle, EditorStore, StoreEvent, on_core};

/// Lignes inchangées gardées autour d'un changement (`collapseUnchanged.margin`).
pub const MARGIN: usize = 3;
/// Plus petite zone repliée (`collapseUnchanged.minSize`).
pub const MIN_COLLAPSED: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Same,
    Added,
    Deleted,
}

/// Le diff à afficher : texte des deux côtés entremêlés (version modifiée, lignes
/// supprimées insérées à leur place), nature de chaque ligne, zones repliées.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffDoc {
    pub text: String,
    pub rows: Vec<RowKind>,
    /// Zones inchangées repliées : lignes `start..end` (fin exclue) du texte entremêlé.
    pub collapsed: Vec<Range<usize>>,
}

/// Construit le diff unifié complet de `original` → `modified`.
pub fn diff_doc(original: &str, modified: &str) -> DiffDoc {
    let a = crate::store::normalize(original);
    let b = crate::store::normalize(modified);
    // Sur deux gros fichiers sans lignes communes, limiter la recherche du
    // découpage optimal. Les deux textes restent complets.
    let diff = similar::TextDiff::configure().timeout(std::time::Duration::from_secs(2)).diff_lines(&a, &b);
    let mut text = String::with_capacity(a.len().max(b.len()));
    let mut rows = Vec::new();
    for change in diff.iter_all_changes() {
        let kind = match change.tag() {
            similar::ChangeTag::Equal => RowKind::Same,
            similar::ChangeTag::Insert => RowKind::Added,
            similar::ChangeTag::Delete => RowKind::Deleted,
        };
        if !rows.is_empty() {
            text.push('\n');
        }
        text.push_str(change.value().strip_suffix('\n').unwrap_or(change.value()));
        rows.push(kind);
    }
    // Dernière ligne vide d'un fichier qui finit par un saut de ligne : comme l'éditeur.
    if b.ends_with('\n') && !rows.is_empty() {
        text.push('\n');
    }
    if b.ends_with('\n') || rows.is_empty() {
        rows.push(RowKind::Same);
    }
    let collapsed = collapsed_ranges(&rows, MARGIN, MIN_COLLAPSED);
    DiffDoc { text, rows, collapsed }
}

/// Zones inchangées à replier : chaque suite de lignes inchangées, moins `margin` lignes
/// du côté d'un changement, si elle en compte au moins `min`.
pub fn collapsed_ranges(rows: &[RowKind], margin: usize, min: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if rows[i] != RowKind::Same {
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() && rows[i] == RowKind::Same {
            i += 1;
        }
        let from = if start == 0 { 0 } else { start + margin };
        let to = if i == rows.len() { i } else { i.saturating_sub(margin) };
        if to > from && to - from >= min {
            out.push(from..to);
        }
    }
    out
}

/// Pli de l'éditeur qui cache exactement `range`, et le nombre de lignes cachées. Un pli
/// `a..=b` cache les lignes `a + 1` à `b - 1` : il part de la ligne d'avant (restée visible),
/// sauf en tête de fichier où la première ligne reste affichée.
pub fn fold_for(range: &Range<usize>) -> (FoldRange, usize) {
    if range.start == 0 {
        (FoldRange::new(0, range.end), range.end.saturating_sub(1))
    } else {
        (FoldRange::new(range.start - 1, range.end), range.end - range.start)
    }
}

/// Fonds des lignes ajoutées et supprimées, aux couleurs du thème courant.
struct RowBackgrounds(Rc<RefCell<Vec<RowKind>>>);

impl LineDecorationProvider for RowBackgrounds {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let t = cx.tokens();
        let kinds = self.0.borrow();
        rows.filter_map(|row| match kinds.get(row) {
            Some(RowKind::Added) => Some(LineDecoration::new(row).with_background(t.diff_inserted.into())),
            Some(RowKind::Deleted) => Some(LineDecoration::new(row).with_background(t.diff_deleted.into())),
            _ => None,
        })
        .collect()
    }
}

pub struct DiffView {
    group: GroupId,
    key: TabKey,
    spec: DiffSpec,
    /// Vue en lecture seule, créée au premier rendu (il faut la fenêtre).
    editor: Option<Entity<EditorState>>,
    focus: FocusHandle,
    /// Diff calculé, pas encore montré.
    pending: Option<DiffDoc>,
    rows: Rc<RefCell<Vec<RowKind>>>,
    /// Lignes repliées cachées, par ligne de départ du pli.
    hidden: Rc<RefCell<HashMap<usize, usize>>>,
    _backgrounds: Option<LineDecorationCollection>,
    gutter: Option<GutterDecorationCollection>,
    error: Option<String>,
    empty: bool,
    loaded: bool,
    _load: Task<()>,
    _sub: Subscription,
}

/// Lit un côté du diff qui ne vient pas de Git : vide, ou le fichier sur le disque.
async fn load_disk(core: &std::sync::Arc<inser_core::Core>, source: DiffSource, file: inser_ui::workspace::FileKey) -> Result<String, String> {
    let (m, p) = (file.machine.clone(), file.path.clone());
    match source {
        // Fichier supprimé entre-temps : côté vide.
        DiffSource::File => Ok(on_core(core, move |c| async move {
            inser_core::commands::fs_read_file(&c.app, m, PathBuf::from(p)).await.unwrap_or_default()
        })
        .await
        .unwrap_or_default()),
        _ => Ok(String::new()),
    }
}

impl DiffView {
    pub fn new(group: GroupId, key: TabKey, spec: DiffSpec, cx: &mut Context<Self>) -> Self {
        let store = EditorHandle::get(cx);
        let sub = cx.subscribe(&store, |this: &mut DiffView, _, ev: &StoreEvent, cx| {
            // Un nouvel état Git (indexation, commit, fichier enregistré…) relit les deux côtés ;
            // une capture de « Comparer » ne change pas avec Git.
            if matches!(ev, StoreEvent::GitChanged) && this.capture().is_none() {
                this.reload(cx);
            }
        });
        let mut this = Self {
            group,
            key,
            spec,
            editor: None,
            focus: cx.focus_handle(),
            pending: None,
            rows: Rc::new(RefCell::new(Vec::new())),
            hidden: Rc::new(RefCell::new(HashMap::new())),
            _backgrounds: None,
            gutter: None,
            error: None,
            empty: false,
            loaded: false,
            _load: Task::ready(()),
            _sub: sub,
        };
        this.reload(cx);
        this
    }

    /// La description du diff a changé (même onglet, autre état).
    pub fn set_spec(&mut self, spec: DiffSpec, cx: &mut Context<Self>) {
        if spec != self.spec {
            self.spec = spec;
            self.reload(cx);
        }
    }

    /// Numéro de capture d'une comparaison « Comparer ».
    fn capture(&self) -> Option<u64> {
        match self.spec.original {
            DiffSource::Capture(id) => Some(id),
            _ => None,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        // Une capture réutilise les deux versions en mémoire sans accès au disque.
        let captured = self.capture().map(|id| {
            let store = EditorHandle::get(cx);
            store.read(cx).compares.capture(&self.spec.file, id).map(|c| (c.disk.clone(), c.mine.clone()))
        });
        if captured.is_some() {
            // Une autre capture peut encore être affichée avec l'ancien horodatage.
            self.loaded = false;
            self.pending = None;
            self.error = None;
        }
        let core = CoreHandle::get(cx);
        let spec = self.spec.clone();
        self._load = cx.spawn(async move |this, cx| {
            let side = |source: DiffSource| {
                let core = core.clone();
                let spec = spec.clone();
                let head = matches!(source, DiffSource::Head(_));
                async move {
                    match source {
                        DiffSource::Head(path) | DiffSource::Index(path) if !path.is_empty() => {
                            let rev = if head { inser_core::git::Revision::Head } else { inser_core::git::Revision::Index };
                            let (m, repo) = (spec.file.machine.clone(), spec.repo.clone());
                            on_core(&core, move |c| async move {
                                inser_core::commands::git_show(&c.app, m, PathBuf::from(repo), rev, path)
                                    .await
                                    .map(|t| t.unwrap_or_default())
                                    .map_err(|e| e.to_string())
                            })
                            .await
                            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()))
                        }
                        other => load_disk(&core, other, spec.file.clone()).await,
                    }
                }
            };
            let result = match captured {
                Some(Some((disk, mine))) => Ok(cx.background_executor().spawn(async move { diff_doc(&disk, &mine) }).await),
                Some(None) => Err(tr(
                    "this comparison is no longer available. Use Compare from the conflict alert again.",
                    "cette comparaison n'est plus disponible. Utilisez de nouveau Comparer depuis l'alerte de conflit.",
                ).into()),
                None => match (side(spec.original.clone()).await, side(spec.modified.clone()).await) {
                    (Ok(o), Ok(m)) => Ok(cx.background_executor().spawn(async move { diff_doc(&o, &m) }).await),
                    (Err(e), _) | (_, Err(e)) => Err(e),
                },
            };
            this.update(cx, |this, cx| {
                match result {
                    Ok(doc) => {
                        this.error = None;
                        this.empty = doc.rows.iter().all(|r| *r == RowKind::Same);
                        this.pending = Some(doc);
                    }
                    Err(e) => this.error = Some(e),
                }
                this.loaded = true;
                cx.notify();
            })
            .ok();
        });
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = EditorHandle::get(cx);
        let root = store.read(cx).folder_of(&self.spec.file).map(|f| f.path.clone());
        let rel = relative_path(root.as_deref(), &self.spec.file.path);
        let file_on_disk = self.spec.modified != DiffSource::Empty;
        let file = self.spec.file.clone();
        let (group, key) = (self.group, self.key.clone());
        let name = crate::paths::base_name(&self.spec.file.path).to_string();
        let captured = self.capture().is_some();
        let label: SharedString = self.spec.label.clone().into();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(inser_ui::metrics::BREADCRUMB))
            .pl(px(12.0))
            .pr(px(4.0))
            .border_b_1()
            .border_color(t.divider)
            .text_size(typography::scaled(typography::size::XS, cx))
            .child(icon(if captured { Lucide::FileDiff } else { Lucide::GitCompare }, 13.0, t.fg_muted))
            .child(div().min_w_0().truncate().text_color(t.fg).child(rel))
            // Capture : l'heure doit rester lisible même dans un groupe étroit (infobulle).
            .child(div().id("diff-label").text_color(t.fg_faint).when(!captured, |d| d.flex_none()).when(captured, |d| {
                let tip = label.clone();
                d.min_w_0().truncate().role(gpui_kit::Role::Label).aria_label(label.clone())
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
            }).child(label))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .when(captured, |d| {
                        // Nouvelle capture des deux versions (même vérifications que l'alerte).
                        let store = store.clone();
                        let file = file.clone();
                        d.child(small_icon_button(
                            "diff-compare-refresh",
                            Lucide::RefreshCw,
                            13.0,
                            24.0,
                            Some(tr("Capture again (disk version and unsaved edits)", "Capturer à nouveau (version du disque et modifications non enregistrées)").into()),
                            move |_, _, cx| {
                                let file = file.clone();
                                store.update(cx, |s, cx| s.compare_with_disk(file, cx));
                            },
                            cx,
                        ))
                    })
                    .when(file_on_disk, |d| {
                        let store = store.clone();
                        d.child(header_button(
                            "diff-open-file",
                            Lucide::FileText,
                            tr("Open file", "Ouvrir le fichier"),
                            move |_, _, cx| {
                                let file = file.clone();
                                store.update(cx, |s, cx| s.open_file(file, None, cx).detach());
                            },
                            cx,
                        ))
                    })
                    .child(small_icon_button(
                        "diff-close",
                        Lucide::X,
                        13.0,
                        24.0,
                        Some(SharedString::from(inser_ui::keys::in_text(&tr_format!("Close diff for {name} (Ctrl+W)", "Fermer le diff de {name} (Ctrl+W)")))),
                        move |_, _, cx| {
                            let key = key.clone();
                            store.update(cx, |s: &mut EditorStore, cx| s.close_tab(group, key, cx).detach());
                        },
                        cx,
                    )),
            )
    }
}

impl DiffView {
    /// Montre le diff calculé : texte, fonds, marques de la gouttière ; les plis sont posés à
    /// l'image suivante (l'éditeur calcule d'abord ses plis de syntaxe, que ceux-ci remplacent).
    fn apply_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.pending.take() else { return };
        let grammar = crate::languages::grammar_of(&self.spec.file.path);
        let editor = match &self.editor {
            Some(e) => e.clone(),
            None => {
                let settings = inser_ui::settings::SettingsHandle::current(cx);
                let e = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language(grammar)
                        .line_number(false)
                        .indent_guides(true)
                        .folding(true)
                        .soft_wrap(settings.word_wrap)
                });
                e.update(cx, |s, cx| s.set_readonly(true, cx));
                let provider = Rc::new(RowBackgrounds(self.rows.clone()));
                self._backgrounds = Some(e.update(cx, |s, cx| s.create_line_decorations_collection(provider, cx)));
                self.gutter = Some(e.update(cx, |s, cx| s.create_gutter_decorations_collection(Vec::new(), cx)));
                self.editor = Some(e.clone());
                e
            }
        };
        let t = *cx.tokens();
        // Marques de la gouttière : une barre par suite de lignes ajoutées ou supprimées.
        let mut marks = Vec::new();
        let mut offset = 0;
        for (line, kind) in doc.text.split('\n').zip(doc.rows.iter()) {
            let end = offset + line.len();
            let color = match kind {
                RowKind::Added => Some(t.git_added),
                RowKind::Deleted => Some(t.git_deleted),
                RowKind::Same => None,
            };
            if let Some(c) = color {
                marks.push(GutterDecoration::new(offset..end.max(offset)).with_color(c.into()));
            }
            offset = end + 1;
        }
        *self.rows.borrow_mut() = doc.rows.clone();
        let mut hidden = HashMap::new();
        let folds: Vec<(FoldRange, usize)> = doc.collapsed.iter().map(fold_for).collect();
        for (f, n) in &folds {
            hidden.insert(f.start_line, *n);
        }
        *self.hidden.borrow_mut() = hidden;
        let label_color = t.fg_muted;
        let (chip_bg, chip_line) = (t.panel_hover, t.hairline);
        let hidden = self.hidden.clone();
        let text = doc.text.clone();
        editor.update(cx, |state, cx| {
            let scroll = state.scroll_offset();
            let keep = !state.text().to_string().is_empty();
            state.set_value(text, window, cx);
            if keep {
                state.set_scroll_offset(scroll, cx);
            }
            state.set_fold_placeholder_renderer(
                Some(Rc::new(move |line| {
                    let n = hidden.borrow().get(&line).copied().unwrap_or(0);
                    div()
                        .ml(px(8.0))
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(chip_line)
                        .bg(chip_bg)
                        .text_color(label_color)
                        .child(if n == 1 {
                            tr("1 unchanged line", "1 ligne inchangée").to_string()
                        } else {
                            tr_format!("{n} unchanged lines", "{n} lignes inchangées")
                        })
                        .into_any_element()
                })),
                cx,
            );
        });
        if let Some(g) = &self.gutter {
            g.set(marks, cx);
        }
        cx.on_next_frame(window, move |this: &mut DiffView, _, cx| {
            let Some(editor) = this.editor.clone() else { return };
            editor.update(cx, |state, cx| {
                state.apply_highlighter_fold_candidates(folds.iter().map(|(f, _)| *f).collect(), cx);
                for (f, _) in &folds {
                    state.set_folded(f.start_line, true, cx);
                }
            });
        });
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, cx: &gpui_kit::App) -> FocusHandle {
        match &self.editor {
            Some(e) => e.read(cx).focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending.is_some() {
            self.apply_pending(window, cx);
        }
        let t = *cx.tokens();
        // Taille et interligne de l'éditeur de code (réglages de l'éditeur) : sans interligne
        // propre, le diff prendrait celui des racines (1,5), pas le réglage.
        let (size, line) = super::code_editor::font_metrics(cx);
        let name = crate::paths::base_name(&self.spec.file.path).to_string();
        let label = SharedString::from(tr_format!("Diff for {name}, {}", "Diff de {name}, {}", self.spec.label));
        let no_changes = if self.capture().is_some() {
            tr("Same text. Line endings are ignored.", "Texte identique. Les fins de ligne sont ignorées.")
        } else {
            tr("No differences.", "Aucune différence.")
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.header(cx))
            .when_some(self.error.clone(), |d, e| {
                let message = SharedString::from(tr_format!("Diff unavailable: {e}", "Diff indisponible : {e}"));
                d.child(
                    div()
                        .id("diff-error")
                        .role(gpui_kit::Role::Label)
                        .aria_label(message.clone())
                        .px(px(16.0))
                        .pt(px(12.0))
                        .text_color(t.fg_muted)
                        .child(message),
                )
            })
            .when(self.error.is_none() && self.loaded && self.empty, |d| {
                d.child(
                    div()
                        .id("diff-empty")
                        .role(gpui_kit::Role::Label)
                        .aria_label(no_changes)
                        .flex_none()
                        .px(px(16.0))
                        .pt(px(8.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.fg_muted)
                        .child(no_changes),
                )
            })
            .when(!self.loaded, |d| {
                d.child(div().px(px(16.0)).pt(px(12.0)).text_color(t.fg_muted).child(tr("Comparing…", "Comparaison…")))
            })
            .when(self.error.is_none() && self.loaded, |d| {
                d.child(div().id("diff-view").flex_1().min_h_0().track_focus(&self.focus).when_some(self.editor.clone(), |d, e| {
                    d.child(
                        Editor::new(&e)
                            .readonly(true)
                            .bordered(false)
                            .appearance(false)
                            .aria_label(label)
                            .text_size(px(size))
                            .line_height(px(line))
                            .size_full(),
                    )
                }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lignes_vides_et_saut_final() {
        for text in ["", "\n", "\n\n", "a", "a\n", "a\n\nb", "a\n\n"] {
            let d = diff_doc(text, text);
            assert_eq!(d.text, text);
            assert_eq!(d.rows, vec![RowKind::Same; text.split('\n').count()]);
        }
        let final_newline = diff_doc("a", "a\n");
        assert!(final_newline.rows.contains(&RowKind::Added));
        assert!(final_newline.rows.contains(&RowKind::Deleted));
        assert_eq!(diff_doc("a\r\n", "a\n").rows, [RowKind::Same; 2]);
    }

    #[test]
    fn diff_complet_entremele() {
        let d = diff_doc("un\ndeux\ntrois\n", "un\r\nDEUX\r\ntrois\r\n");
        assert_eq!(d.text, "un\ndeux\nDEUX\ntrois\n");
        assert_eq!(d.rows, vec![RowKind::Same, RowKind::Deleted, RowKind::Added, RowKind::Same, RowKind::Same]);
        assert!(d.collapsed.is_empty());
    }

    #[test]
    fn zones_inchangees_repliees() {
        use RowKind::*;
        let mut rows = vec![Same; 20];
        rows.push(Added);
        rows.extend(vec![Same; 20]);
        // Début : tout jusqu'à 3 lignes du changement ; fin : depuis 3 lignes après.
        assert_eq!(collapsed_ranges(&rows, 3, 8), vec![0..17, 24..41]);
        // Trop courte pour être repliée.
        let short: Vec<RowKind> = [vec![Added], vec![Same; 10], vec![Added]].concat();
        assert!(collapsed_ranges(&short, 3, 8).is_empty());
        // Aucune différence : tout le fichier replié.
        assert_eq!(collapsed_ranges(&[Same; 9], 3, 8), vec![0..9]);
        assert_eq!(fold_for(&(0..17)), (FoldRange::new(0, 17), 16));
        assert_eq!(fold_for(&(24..41)), (FoldRange::new(23, 41), 17));
    }
}
