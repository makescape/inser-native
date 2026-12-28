//! Ouverture rapide dans le dossier du fil actif. L’index est borné et vit le temps
//! de la recherche. Un changement de session ou de connexion invalide aussi les clics.

use gpui_kit::{App, Context, Task};
use inser_agents::harness::{HarnessClient, current_harness_client};
use inser_agents::palette::{PaletteAction, PaletteIcon, PalettePage, PaletteRow};
use inser_agents::review::files::TaskFiles;
use inser_agents::review::home::{HITS_MAX, walk_task_files};
use inser_workbench::palette::fuzzy::Fuzzy;
use inser_agents::search::{PaletteKind, matches};
use inser_agents::store::AgentsStore;
use inser_agents_ui::review::new_tab::WalkState;
use inser_core::i18n::tr;

use super::PaletteDialog;

pub(crate) fn files_task(s: &AgentsStore) -> Option<&str> {
    let task = crate::view::panel_session(s)?;
    can_search(s, task).then_some(task)
}

pub(crate) fn can_search(s: &AgentsStore, task: &str) -> bool {
    s.session_connected(task) && !s.deleting.contains(task) && s.copy_file_notice(task).is_none()
        && s.harness_offers("harness_list_dir") && s.harness_offers("harness_read_file")
}

pub(super) struct Files {
    task: String,
    detached: bool,
    repo: String,
    epoch: u64,
    client: HarnessClient,
    recent: Vec<String>,
    walked: WalkState,
    walk: Option<Task<()>>,
}

impl Files {
    pub(super) fn new(detached: Option<&str>, cx: &mut App) -> Option<Self> {
        let files = TaskFiles::global(cx);
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let task = match detached {
            Some(id) if s.is_detached(id) && can_search(s, id) => id,
            Some(_) => return None,
            None => files_task(s)?,
        };
        Some(Self {
            task: task.to_owned(),
            detached: detached.is_some(),
            repo: s.tasks.get(task)?.repo.clone(),
            epoch: s.epoch,
            client: current_harness_client(cx)?,
            recent: files.read(cx).files_of(task).recent.clone(),
            walked: WalkState::Idle,
            walk: None,
        })
    }

    pub(super) fn valid(&self, cx: &App) -> bool {
        let Some(store) = AgentsStore::try_global(cx) else { return false };
        let s = store.read(cx);
        let active = if self.detached { s.is_detached(&self.task) && can_search(s, &self.task) } else { files_task(s) == Some(self.task.as_str()) };
        self.epoch == s.epoch
            && active
            && s.tasks.get(&self.task).is_some_and(|t| t.repo == self.repo)
            && current_harness_client(cx).is_some_and(|client| self.client.same(&client))
    }

    pub(super) fn on_query(&mut self, query: &str, cx: &mut Context<PaletteDialog>) {
        if query.trim().is_empty() {
            self.walk = None;
            self.walked = WalkState::Idle;
        } else if matches!(self.walked, WalkState::Idle) && self.valid(cx) {
            self.walked = WalkState::Loading;
            let (client, task) = (self.client.clone(), self.task.clone());
            self.walk = Some(cx.spawn(async move |this, cx| {
                let result = walk_task_files(client, task).await;
                let _ = this.update(cx, |dialog, cx| {
                    let Some(files) = &mut dialog.files else { return };
                    if dialog.page != PalettePage::Files || !files.valid(cx) {
                        return;
                    }
                    files.walked = match result {
                        Ok(data) => WalkState::Ready(data),
                        Err(error) => WalkState::Error(error),
                    };
                    dialog.refresh_rows(cx);
                });
            }));
        }
    }

    pub(super) fn rows(&self, query: &str) -> Vec<PaletteRow> {
        let mut rows = Vec::new();
        let row = |path: &str, group| {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            PaletteRow {
                kind: PaletteKind::Action,
                group,
                label: name.to_owned(),
                key: format!("file:{path}"),
                icon: PaletteIcon::Lucide("File"),
                hint: (!parent.is_empty()).then(|| parent.to_owned()),
                texts: vec![],
                status: None,
                session: None,
                action: PaletteAction::OpenFile { task: self.task.clone(), path: path.to_owned() },
            }
        };
        let mut fuzzy = Fuzzy::new(query.trim(), true);
        for path in &self.recent {
            if matches(query, &[path]) || fuzzy.score(path).is_some() {
                rows.push(row(path, tr("Recently viewed", "Consultés récemment")));
            }
        }
        if let WalkState::Ready(data) = &self.walked {
            let paths = data.files.iter().filter(|path| !self.recent.contains(path));
            for hit in fuzzy.top(paths, HITS_MAX) {
                rows.push(row(&hit.target, tr("Session files", "Fichiers de la session")));
            }
        }
        rows
    }

    pub(super) fn notice(&self) -> Option<&str> {
        match &self.walked {
            WalkState::Loading => Some(tr("Searching session files…", "Recherche dans les fichiers de la session…")),
            WalkState::Error(error) => Some(error),
            WalkState::Ready(data) if data.cut => Some(tr("Partial file list", "Liste de fichiers partielle")),
            WalkState::Idle if self.recent.is_empty() => Some(tr("Type a file name or path.", "Saisissez un nom ou un chemin de fichier.")),
            _ => None,
        }
    }
}
