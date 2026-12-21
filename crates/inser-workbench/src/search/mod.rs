//! Recherche dans les fichiers (features/search/store.ts) : une recherche par racine
//! montée, lancée en flux par `search_start`, regroupée par racine, annulée ensemble.

pub mod groups;
mod view;

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures::StreamExt;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use inser_core::i18n::tr;
use inser_core::backend::SearchQuery;
use inser_core::commands::SearchEvent;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::{Folder, FolderId, FolderStatus, WorkspaceHandle};

pub use groups::{GroupStatus, SearchGroup, SearchStatus};
pub use view::Search;
pub(crate) use view::init as view_init;

const DEBOUNCE: Duration = Duration::from_millis(180);

/// Identifiants côté backend : une plage propre à la recherche du workbench.
static NEXT_SEARCH_ID: AtomicU32 = AtomicU32::new(0x5345_0000);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchOption {
    CaseSensitive,
    WholeWord,
    Regex,
}

pub struct SearchModel {
    pub query: String,
    pub options: SearchOptions,
    pub status: SearchStatus,
    /// Une entrée par racine du workspace, dans l'ordre de l'explorateur.
    pub groups: Vec<SearchGroup>,
    pub file_count: usize,
    pub match_count: usize,
    pub truncated: bool,
    /// Message de regex invalide ou d'échec général.
    pub message: Option<String>,
    /// Lignes repliées (voir `file_row_key`, `group_row_key`).
    pub collapsed: HashSet<String>,
    /// Chaque lancement invalide les messages des recherches précédentes.
    sequence: u64,
    running: Vec<u32>,
    timer: Option<Task<()>>,
}

/// Le modèle de recherche de l'application.
pub struct SearchHandle(pub Entity<SearchModel>);

impl Global for SearchHandle {}

impl SearchHandle {
    pub fn get(cx: &mut App) -> Entity<SearchModel> {
        if !cx.has_global::<SearchHandle>() {
            let model = cx.new(|_| SearchModel::new());
            cx.set_global(SearchHandle(model));
        }
        cx.global::<SearchHandle>().0.clone()
    }
}

/// Pourquoi une racine n'est pas cherchée.
fn skip_reason(folder: &Folder) -> &'static str {
    match folder.status {
        FolderStatus::Offline => tr("Skipped while offline", "Hors ligne : non cherché"),
        FolderStatus::Missing => tr("Skipped because the folder was not found", "Introuvable : non cherché"),
        _ => tr("Skipped while connecting", "Connexion en cours : non cherché"),
    }
}

fn group_of(folder: &Folder) -> SearchGroup {
    let mounted = folder.status == FolderStatus::Mounted;
    SearchGroup {
        folder_id: folder.id,
        label: folder.name.clone(),
        machine: folder.root.machine.clone(),
        root: folder.root.path.clone(),
        status: if mounted { GroupStatus::Running } else { GroupStatus::Skipped },
        files: Vec::new(),
        line_count: 0,
        match_count: 0,
        truncated: false,
        message: (!mounted).then(|| skip_reason(folder).to_string()),
    }
}

impl SearchModel {
    fn new() -> Self {
        Self {
            query: String::new(),
            options: SearchOptions::default(),
            status: SearchStatus::Idle,
            groups: Vec::new(),
            file_count: 0,
            match_count: 0,
            truncated: false,
            message: None,
            collapsed: HashSet::new(),
            sequence: 0,
            running: Vec::new(),
            timer: None,
        }
    }

    fn reset(&mut self) {
        self.status = SearchStatus::Idle;
        self.groups.clear();
        self.file_count = 0;
        self.match_count = 0;
        self.truncated = false;
        self.message = None;
        self.collapsed.clear();
    }

    /// Change la requête ; relance après un court délai (tout de suite si `immediate` ou vide).
    pub fn set_query(&mut self, query: String, immediate: bool, cx: &mut Context<Self>) {
        let same = query == self.query;
        self.query = query;
        if same && !immediate {
            return;
        }
        self.timer = None;
        if immediate || self.query.is_empty() {
            self.run(cx);
        } else {
            self.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let _ = this.update(cx, |m, cx| m.run(cx));
            }));
        }
        cx.notify();
    }

    pub fn toggle_option(&mut self, option: SearchOption, cx: &mut Context<Self>) {
        let o = &mut self.options;
        match option {
            SearchOption::CaseSensitive => o.case_sensitive = !o.case_sensitive,
            SearchOption::WholeWord => o.whole_word = !o.whole_word,
            SearchOption::Regex => o.regex = !o.regex,
        }
        self.timer = None;
        self.run(cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.query.clear();
        self.collapsed.clear();
        self.run(cx);
    }

    pub fn toggle_collapsed(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    fn cancel_running(&mut self, cx: &mut Context<Self>) {
        if self.running.is_empty() || !cx.has_global::<CoreHandle>() {
            self.running.clear();
            return;
        }
        let core = CoreHandle::get(cx);
        for id in self.running.drain(..) {
            inser_core::commands::search_cancel(&core.app, id);
        }
    }

    /// Modifie le groupe d'une racine et recalcule les totaux.
    fn update_group(&mut self, folder_id: FolderId, change: impl FnOnce(&mut SearchGroup)) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.folder_id == folder_id) {
            change(g);
        }
        let sum = groups::totals(&self.groups);
        self.status = groups::overall_status(&self.groups);
        self.file_count = sum.files;
        self.match_count = sum.matches;
        self.truncated = sum.truncated;
        self.message = if self.groups.iter().all(|g| matches!(g.status, GroupStatus::Error | GroupStatus::Skipped)) {
            self.groups.iter().find(|g| g.status == GroupStatus::Error).and_then(|g| g.message.clone())
        } else {
            None
        };
    }

    /// Relance la recherche courante (ou l'annule si la requête est vide).
    pub fn run(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.sequence += 1;
        let seq = self.sequence;
        self.cancel_running(cx);
        let folders = if cx.has_global::<WorkspaceHandle>() {
            WorkspaceHandle::get(cx).read(cx).folders.clone()
        } else {
            Vec::new()
        };
        self.reset();
        cx.notify();
        if self.query.is_empty() || folders.is_empty() || !cx.has_global::<CoreHandle>() {
            return;
        }
        self.groups = folders.iter().map(group_of).collect();
        self.status = groups::overall_status(&self.groups);
        for folder in folders.iter().filter(|f| f.status == FolderStatus::Mounted) {
            let id = NEXT_SEARCH_ID.fetch_add(1, Ordering::Relaxed);
            self.running.push(id);
            let query = SearchQuery {
                pattern: self.query.clone(),
                case_sensitive: self.options.case_sensitive,
                whole_word: self.options.whole_word,
                regex: self.options.regex,
                max_matches: None,
            };
            let (machine, root, folder_id) = (folder.root.machine.clone(), folder.root.path.clone(), folder.id);
            let (sink, mut rx) = inser_ui::core::sink_channel::<SearchEvent>();
            let done = inser_ui::core::run(cx, move |c| async move {
                inser_core::commands::search_start(&c.app, id, machine, root.into(), query, sink)
                    .await
                    .map_err(|e| e.to_string())
            });
            cx.spawn(async move |this, cx| {
                while let Some(event) = rx.next().await {
                    let live = this
                        .update(cx, |m, cx| {
                            if m.sequence != seq {
                                return false;
                            }
                            m.on_event(folder_id, id, event, cx);
                            true
                        })
                        .unwrap_or(false);
                    if !live {
                        return;
                    }
                }
                if let Err(message) = done.await {
                    let _ = this.update(cx, |m, cx| {
                        if m.sequence != seq {
                            return;
                        }
                        m.running.retain(|r| *r != id);
                        m.update_group(folder_id, |g| {
                            g.status = GroupStatus::Error;
                            g.message = Some(message);
                        });
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    fn on_event(&mut self, folder_id: FolderId, id: u32, event: SearchEvent, cx: &mut Context<Self>) {
        match event {
            SearchEvent::Matches { files } => {
                let mut lines = 0;
                let mut matches = 0;
                for f in &files {
                    lines += f.matches.len();
                    matches += f.matches.iter().map(|m| m.ranges.len().max(1)).sum::<usize>();
                }
                self.update_group(folder_id, |g| {
                    g.files.extend(files);
                    g.line_count += lines;
                    g.match_count += matches;
                });
            }
            SearchEvent::Done(summary) => {
                self.running.retain(|r| *r != id);
                self.update_group(folder_id, |g| {
                    g.status = GroupStatus::Done;
                    g.truncated = summary.truncated;
                    g.match_count = summary.matches;
                });
            }
            SearchEvent::InvalidPattern { message } => {
                // Expression invalide : même verdict pour toutes les racines.
                self.cancel_running(cx);
                self.reset();
                self.status = SearchStatus::Invalid;
                self.message = Some(message);
                self.sequence += 1;
            }
        }
        cx.notify();
    }

    /// Une racine montée, démontée ou retirée : la recherche en cours est relancée
    /// (regroupé : plusieurs racines changent souvent ensemble).
    pub fn folders_changed(&mut self, cx: &mut Context<Self>) {
        if self.query.is_empty() {
            if !self.groups.is_empty() {
                self.run(cx);
            }
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |m, cx| m.run(cx));
        }));
    }
}
