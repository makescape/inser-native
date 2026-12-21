//! Onglet « Problèmes » (features/problems/ProblemsView.tsx) : diagnostics publiés par
//! les serveurs de langage, groupés par fichier, et par dossier quand ils viennent de
//! plusieurs racines.

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::OpenFile;
use inser_ui::primitives::Lucide;
use inser_ui::workspace::{Folder, FolderId, WorkspaceHandle};

use crate::paths::root_of;
use crate::state::{FileProblems, Problem, Severity, sort_problems};
use crate::store::LspStore;
use crate::views::{empty, file_header};

/// Lignes rendues au plus : au-delà, la liste est tronquée (les compteurs restent justes).
pub const MAX_ROWS: usize = 1000;

/// Icône d'une gravité, teintée `diag-*`.
pub fn severity_icon(severity: Severity, size: f32, cx: &App) -> Icon {
    let t = cx.tokens();
    let (icon, color) = match severity {
        Severity::Error => (Lucide::CircleX, t.diag_error),
        Severity::Warning => (Lucide::TriangleAlert, t.diag_warning),
        Severity::Info => (Lucide::Info, t.diag_info),
        Severity::Hint => (Lucide::Lightbulb, t.diag_hint),
    };
    Icon::new(icon).with_size(px(size)).text_color(color)
}

/// Problèmes groupés par racine, dans l'ordre des racines ; les fichiers hors racine à la fin.
pub fn by_folder<'a>(files: &[&'a FileProblems], folders: &[Folder]) -> Vec<(Option<FolderId>, Vec<&'a FileProblems>)> {
    let mut groups: Vec<(Option<FolderId>, Vec<&FileProblems>)> = Vec::new();
    let mut push = |id: Option<FolderId>, file: &'a FileProblems| match groups.iter_mut().find(|(g, _)| *g == id) {
        Some((_, list)) => list.push(file),
        None => groups.push((id, vec![file])),
    };
    for file in files {
        push(root_of(&file.file, folders).map(|f| f.id), file);
    }
    let rank = |id: &Option<FolderId>| match id {
        Some(id) => folders.iter().position(|f| f.id == *id).unwrap_or(usize::MAX - 1),
        None => usize::MAX,
    };
    groups.sort_by_key(|(id, _)| rank(id));
    groups
}

pub struct ProblemsView {
    _subscriptions: Vec<Subscription>,
}

impl ProblemsView {
    /// Libellé de l'onglet et son info-bulle (ViewTabs de TerminalPanel.tsx).
    pub fn tab_label() -> &'static str {
        tr("Problems", "Problèmes")
    }

    pub fn tab_tooltip() -> &'static str {
        tr("Problems (Ctrl+Shift+M)", "Problèmes (Ctrl+Maj+M)")
    }

    /// Compteurs (erreurs, avertissements) du badge de l'onglet et son libellé accessible
    /// (« 2 erreurs, 1 avertissement »).
    pub fn counts(cx: &App) -> (usize, usize) {
        LspStore::global(cx).map_or((0, 0), |s| {
            let s = &s.read(cx).state;
            (s.errors, s.warnings)
        })
    }

    pub fn new(_window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            let mut subscriptions = Vec::new();
            if let Some(store) = LspStore::global(cx) {
                subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));
            }
            if cx.has_global::<WorkspaceHandle>() {
                subscriptions.push(cx.observe(&WorkspaceHandle::get(cx), |_, _, cx| cx.notify()));
            }
            Self { _subscriptions: subscriptions }
        })
    }

    fn row(file: &FileProblems, problem: &Problem, ix: usize, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let first_line = problem.message.lines().next().unwrap_or("").to_string();
        let tip: SharedString = tr_format!("{}: {}", "{} : {}", problem.severity.label(), problem.message).into();
        let origin = match (&problem.source, &problem.code) {
            (None, None) => None,
            (source, code) => Some(format!(
                "{}{}",
                source.as_deref().unwrap_or(""),
                code.as_ref().map(|c| format!("({c})")).unwrap_or_default()
            )),
        };
        let action = OpenFile::at(file.file.clone(), Some(problem.line), Some(problem.col));
        let location = format!("Ln {}, Col {}", problem.line, problem.col);
        div()
            .id(ix)
            // Nom : le texte de la ligne (message, position) ; sévérité et message entier en description.
            // « Button » et non « ListBoxOption » : ce dernier est un texte statique pour macOS.
            .role(gpui_kit::Role::Button)
            .aria_label(format!("{first_line} {location}"))
            .aria_description(tip.clone())
            .mx(px(6.0))
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(28.0))
            .pr(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(t.panel_hover))
            .child(severity_icon(problem.severity, 14.0, cx).flex_none())
            .child(div().min_w_0().truncate().text_color(t.fg).child(SharedString::from(first_line)))
            .when_some(origin, |d, o| {
                d.child(div().flex_none().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(SharedString::from(o)))
            })
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .pl(px(8.0))
                    .text_role(typography::META.tabular(), cx)
                    .text_color(t.fg_faint)
                    .child(SharedString::from(location)),
            )
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
            .on_click(move |_, window, cx| window.dispatch_action(Box::new(action.clone()), cx))
            .into_any_element()
    }
}

impl Render for ProblemsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(store) = LspStore::global(cx) else {
            return empty(tr("No problems found in open files.", "Aucun problème détecté dans les fichiers ouverts."), cx);
        };
        let state = &store.read(cx).state;
        if state.problems.is_empty() {
            return empty(tr("No problems found in open files.", "Aucun problème détecté dans les fichiers ouverts."), cx);
        }
        let t = *cx.tokens();
        let folders = if cx.has_global::<WorkspaceHandle>() {
            WorkspaceHandle::get(cx).read(cx).folders.clone()
        } else {
            vec![]
        };
        let files = state.sorted_files();
        let groups = by_folder(&files, &folders);
        let several = groups.len() > 1;
        let mut budget = MAX_ROWS;
        let mut ix = 0;
        let mut children: Vec<AnyElement> = Vec::new();
        for (group, (folder, members)) in groups.iter().enumerate() {
            if several && budget > 0 {
                let folder = folder.and_then(|id| folders.iter().find(|f| f.id == id));
                let label = folder.map_or(tr("Outside the workspace", "Hors du workspace").to_string(), |f| f.name.clone());
                children.push(
                    div()
                        .id(("lsp-problems-folder", group))
                        .role(gpui_kit::Role::Heading)
                        .aria_label(label.clone())
                        .flex()
                        .items_center()
                        .h(px(26.0))
                        .px(px(12.0))
                        .gap(px(6.0))
                        .text_role(typography::SECTION_HEADER, cx)
                        .text_color(t.fg_muted)
                        .child(Icon::new(Lucide::Folder).with_size(px(13.0)).text_color(t.fg_faint).flex_none())
                        .child(div().truncate().child(SharedString::from(label)))
                        .into_any_element(),
                );
            }
            for file in members {
                if budget == 0 {
                    break;
                }
                let mut list = file.problems.clone();
                sort_problems(&mut list);
                list.truncate(budget);
                budget -= list.len();
                children.push(file_header(&file.file, file.problems.len(), cx));
                for problem in &list {
                    children.push(Self::row(file, problem, ix, cx));
                    ix += 1;
                }
            }
        }
        if budget == 0 {
            let message = SharedString::from(tr_format!("Showing the first {MAX_ROWS} problems.", "Liste tronquée à {MAX_ROWS} problèmes."));
            children.push(
                div()
                    .id("lsp-problems-truncated")
                    .role(gpui_kit::Role::Label)
                    .aria_label(message.clone())
                    .px(px(12.0))
                    .py(px(4.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_faint)
                    .child(message)
                    .into_any_element(),
            );
        }
        div()
            .id("lsp-problems")
            .size_full()
            .overflow_y_scroll()
            .py(px(4.0))
            .text_role(typography::SIDEBAR_ROW, cx)
            .children(children)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_ui::workspace::{FileKey, FolderStatus};

    fn folder(id: FolderId, path: &str) -> Folder {
        Folder {
            id,
            root: FileKey::local(path),
            name: path.into(),
            status: FolderStatus::Mounted,
            remote: None,
            error: None,
        }
    }

    fn file(path: &str) -> FileProblems {
        FileProblems { file: FileKey::local(path), path: path.into(), key: "rust@1".into(), problems: vec![] }
    }

    #[test]
    fn groupes_dans_l_ordre_des_racines_hors_racine_a_la_fin() {
        let folders = vec![folder(2, "C:\\b"), folder(1, "C:\\a")];
        let (a, b, x) = (file("C:\\a\\1.rs"), file("C:\\b\\2.rs"), file("D:\\x.rs"));
        let groups = by_folder(&[&x, &a, &b], &folders);
        let ids: Vec<Option<FolderId>> = groups.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![Some(2), Some(1), None]);
    }
}
