//! Les mentions désignent un chemin du dossier de la tâche. Aucune lecture de fichier.
use std::fmt::Write as _;

use gpui_kit::{App, Task};
use inser_agents::harness::{DirEntry, DirEntryKind, HarnessClient, current_harness_client};
use inser_agents::review::home::search_files;
use inser_agents::review::links::safe_repo_path;
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;

use super::MentionOption;

/// Une liste ouverte avant un changement de connexion ou de volet n'a plus de destination.
#[derive(Clone)]
pub(crate) struct PathScope {
    task: String,
    repo: String,
    epoch: u64,
    profile: String,
    detached: bool,
    client: HarnessClient,
}

impl PathScope {
    pub(crate) fn current(task: &str, cx: &App) -> Option<Self> {
        let agents = AgentsStore::try_global(cx)?;
        let store = agents.read(cx);
        let detached = store.is_detached(task);
        if !store.session_connected(task) || !store.can_move_session(task) || store.switching_harness()
            || store.copy_file_notice(task).is_some()
            || !(detached || store.shown_panes().get(store.active_pane()).is_some_and(|id| id == task))
            || !store.harness_offers("harness_list_dir") || !store.harness_offers("harness_read_file")
        {
            return None;
        }
        Some(Self {
            task: task.to_owned(),
            repo: store.tasks.get(task)?.repo.clone(),
            epoch: store.epoch,
            profile: store.draft_profile(),
            detached,
            client: current_harness_client(cx)?,
        })
    }

    pub(crate) fn valid(&self, cx: &App) -> bool {
        Self::current(&self.task, cx).is_some_and(|other| {
            self.epoch == other.epoch && self.detached == other.detached && self.repo == other.repo
                && self.profile == other.profile && self.client.same(&other.client)
        })
    }

    pub(crate) fn client(&self) -> HarnessClient {
        self.client.clone()
    }

    pub(crate) fn task(&self) -> &str {
        &self.task
    }
}

/// Une seule lecture pour une requête qui s'allonge. L'abandon du menu annule la tâche.
pub(crate) struct PathSearch {
    pub(crate) scope: PathScope,
    walk: Option<Task<()>>,
    entries: Vec<DirEntry>,
    status: Option<&'static str>,
    cut: bool,
    last_query: String,
    hits: Vec<MentionOption>,
}

impl PathSearch {
    pub(crate) fn new(scope: PathScope, walk: Task<()>) -> Self {
        Self {
            scope, walk: Some(walk), entries: vec![], cut: false, hits: vec![], last_query: String::new(),
            status: Some(tr("Searching files…", "Recherche de fichiers…")),
        }
    }

    pub(crate) fn finish(&mut self, result: Result<(Vec<DirEntry>, bool), String>) {
        match result {
            Ok((entries, cut)) => {
                self.entries = entries.into_iter().filter(mentionable).collect();
                self.cut = cut;
                self.status = None;
            }
            Err(_) => self.status = Some(tr("Session paths unavailable", "Chemins de la session indisponibles")),
        }
    }

    pub(crate) fn append(&mut self, options: &mut Vec<MentionOption>, query: &str, cx: &App) {
        if !self.scope.valid(cx) {
            self.walk = None;
            options.clear();
            options.push(MentionOption::PathStatus(tr("Session changed. Type @ again.", "La session a changé. Retape @.")));
            return;
        }
        if let Some(status) = self.status {
            if options.is_empty() {
                options.push(MentionOption::PathStatus(status));
            }
            return;
        }
        if self.last_query != query {
            self.last_query = query.to_string();
            let paths = self.entries.iter().map(|entry| &entry.path).collect::<Vec<_>>();
            self.hits = search_files(&paths, query).into_iter().take(6).filter_map(|path| {
                self.entries.iter().find(|e| e.path == path).cloned().map(MentionOption::Path)
            }).collect();
        }
        options.extend(self.hits.iter().cloned());
        if options.is_empty() && self.cut {
            options.push(MentionOption::PathStatus(tr("Search limited to part of the folder", "Recherche limitée à une partie du dossier")));
        }
    }
}

pub(crate) fn safe_path(path: &str) -> bool {
    safe_repo_path(path) && !path.split('/').any(|p| p.eq_ignore_ascii_case(".git"))
        && !path.starts_with("~/") && path != "~" && !path.contains(['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'])
}

pub(crate) fn mentionable(entry: &DirEntry) -> bool {
    entry.kind != DirEntryKind::Symlink && entry.path.rsplit('/').next() == Some(&entry.name) && safe_path(&entry.path)
}

/// L'intitulé reste lisible. Le lien doit retrouver le nom littéral, y compris « #L2 » et « % ».
pub(crate) fn path_mention(path: &str) -> Option<String> {
    if !safe_path(path) {
        return None;
    }
    let mut link = String::from("[");
    for c in path.rsplit('/').next()?.chars() {
        match c {
            '[' => link.push_str("&#91;"),
            ']' => link.push_str("&#93;"),
            '*' | '_' | '~' | '&' | '\u{60}' | '<' | '>' => { link.push('\\'); link.push(c); }
            _ => link.push(c),
        }
    }
    link.push_str("](");
    // Un nom nu sans extension ressemble à un identifiant. Le préfixe indique une cible relative.
    if !path.contains(['/', '.']) {
        link.push_str("./");
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            link.push(char::from(byte));
        } else {
            write!(link, "%{byte:02X}").ok()?;
        }
    }
    link.push(')');
    Some(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::review::links::file_link;

    #[test]
    fn le_lien_retrouve_le_nom_literal_sans_ancre_ni_destination_externe() {
        for path in ["src/écran [i](ok)%.rs#L2", "src/b_1?.py", "src/%2e%2e/test", "src/a&b*c"] {
            let link = path_mention(path).unwrap();
            let href = link.rsplit_once("](").unwrap().1.strip_suffix(')').unwrap();
            assert!(!href.contains(['#', '?', '(', ')', ' ']));
            let target = file_link(href).unwrap();
            assert_eq!(target.path, path);
            assert_eq!(target.line, None);
        }
        for path in ["", "~/c", ".git/config", "/tmp/file", "a/../b", "//host/x", "file:///a", "C:\\a", "a:\n7", "a\u{2067}b"] {
            assert!(path_mention(path).is_none(), "{path:?}");
        }
    }
}
