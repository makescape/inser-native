//! Emplacements des fonctionnalités dans la fenêtre de l'éditeur : chaque crate de fonctionnalité
//! fournit sa vue, créée avec la fenêtre et gardée montée.

use gpui_kit::{AnyView, App, AppContext, Entity, Window};

/// Vues du panneau latéral (mode Editor).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidebarView {
    Files,
    Search,
    Git,
    Remote,
}

impl SidebarView {
    /// Nom gardé dans la session (sessionState.ts).
    pub fn key(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Search => "search",
            Self::Git => "git",
            Self::Remote => "remote",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "files" => Self::Files,
            "search" => Self::Search,
            "git" => Self::Git,
            "remote" => Self::Remote,
            _ => return None,
        })
    }
}

/// Vues du panneau du bas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BottomView {
    Terminal,
    Problems,
    References,
}

impl BottomView {
    pub fn key(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Problems => "problems",
            Self::References => "references",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "terminal" => Self::Terminal,
            "problems" => Self::Problems,
            "references" => Self::References,
            _ => return None,
        })
    }
}

/// Les vues des fonctionnalités, gardées montées tant que la fenêtre est ouverte.
pub struct Slots {
    pub explorer: Entity<inser_editor::Explorer>,
    pub search: Entity<inser_workbench::Search>,
    pub git: Entity<inser_workbench::GitPanel>,
    pub remote: Entity<inser_remote::RemoteView>,
    pub editor: AnyView,
    pub terminal: Entity<inser_terminal::TerminalPanel>,
    pub terminal_tabs: Entity<inser_terminal::TerminalTabs>,
    pub problems: AnyView,
    pub references: AnyView,
    pub settings: Entity<inser_workbench::EditorSettings>,
    // Barre d'état et bandeaux
    pub machine_status: AnyView,
    pub problem_counts: AnyView,
    pub lsp_status: AnyView,
    pub lsp_notice: AnyView,
    pub connection_banner: AnyView,
}

impl Slots {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let terminal = cx.new(|cx| inser_terminal::TerminalPanel::new(window, cx));
        let terminal_tabs = {
            let panel = terminal.clone();
            cx.new(|cx| inser_terminal::TerminalTabs::new(panel, cx))
        };
        Self {
            explorer: cx.new(|cx| inser_editor::Explorer::new(window, cx)),
            search: cx.new(|cx| inser_workbench::Search::new(window, cx)),
            git: cx.new(|cx| inser_workbench::GitPanel::new(window, cx)),
            remote: cx.new(|cx| inser_remote::RemoteView::new(window, cx)),
            editor: cx.new(|cx| inser_editor::EditorArea::new(window, cx)).into(),
            terminal,
            terminal_tabs,
            problems: inser_lsp::ProblemsView::new(window, cx).into(),
            references: inser_lsp::ReferencesView::new(window, cx).into(),
            settings: cx.new(|cx| inser_workbench::EditorSettings::new(window, cx)),
            machine_status: cx.new(|cx| inser_remote::MachineStatus::new(window, cx)).into(),
            problem_counts: inser_lsp::ProblemCounts::new(window, cx).into(),
            lsp_status: inser_lsp::LspStatus::new(window, cx).into(),
            lsp_notice: inser_lsp::LspNotice::new(window, cx).into(),
            connection_banner: cx.new(|cx| inser_remote::ConnectionBanner::new(window, cx)).into(),
        }
    }

    pub fn sidebar(&self, view: SidebarView) -> AnyView {
        match view {
            SidebarView::Files => self.explorer.clone().into(),
            SidebarView::Search => self.search.clone().into(),
            SidebarView::Git => self.git.clone().into(),
            SidebarView::Remote => self.remote.clone().into(),
        }
    }

    pub fn bottom(&self, view: BottomView) -> AnyView {
        match view {
            BottomView::Terminal => self.terminal.clone().into(),
            BottomView::Problems => self.problems.clone(),
            BottomView::References => self.references.clone(),
        }
    }
}
