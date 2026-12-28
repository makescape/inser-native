//! Disposition locale du panneau. Le stockage n'est jamais une source de droits : il ne
//! décrit que l'ordre des outils. Leurs cibles et toutes les vues actives restent en mémoire.

use gpui_kit::{App, Context, Entity};
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};

use super::{ReviewTab, ReviewTabs, ReviewTabsEvent, TabSet, active_tab, show_tab};
use crate::compose::excerpts::digest;
use crate::harness::{TaskState, core::{HarnessKind, launched_harness}, current_harness_client};
use crate::persist::{Storage, storage};
use crate::review::folder::local_folder_path;
use crate::store::AgentsStore;
use crate::toasts::{Tone, toast};

#[cfg(test)]
mod tests;

/// Un type d'outil, sans session, numéro d'exécution ou donnée de navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabKind {
    Home, Changes, Files, Terminal, Preview, Side, Agents, Mission, Devices,
}

impl ReviewTab {
    pub fn tool(&self) -> TabKind {
        match self {
            Self::Home => TabKind::Home,
            Self::Changes => TabKind::Changes,
            Self::Files => TabKind::Files,
            Self::Terminal { .. } => TabKind::Terminal,
            Self::Preview { .. } => TabKind::Preview,
            Self::Side => TabKind::Side,
            Self::Agents { .. } => TabKind::Agents,
            Self::Mission { .. } => TabKind::Mission,
            Self::Devices => TabKind::Devices,
            Self::Inactive { tool, .. } => *tool,
        }
    }
}

impl TabKind {
    /// Après un geste explicite, l'entrée de l'outil. Un terminal exige une nouvelle
    /// ouverture manuelle et un aperçu un lien vérifié : aucun des deux n'a de cible ici.
    pub fn entry(self) -> Option<ReviewTab> {
        Some(match self {
            Self::Home => ReviewTab::Home,
            Self::Changes => ReviewTab::Changes,
            Self::Files => ReviewTab::Files,
            Self::Side => ReviewTab::Side,
            Self::Agents => ReviewTab::Agents { agent: None, turn: None },
            Self::Mission => ReviewTab::Mission { call: None, turn: None },
            Self::Devices => ReviewTab::Devices,
            Self::Terminal | Self::Preview => return None,
        })
    }
}

/// Une ouverture explicite reprend la place de l'outil. S'il peut y en avoir plusieurs,
/// seule la place sélectionnée est visée. « + » reste libre d'en ouvrir un de plus.
pub(super) fn replacement(set: &TabSet, tab: &ReviewTab) -> Option<usize> {
    if matches!(tab, ReviewTab::Inactive { .. }) {
        return None;
    }
    set.open.iter().enumerate().find_map(|(i, item)| {
        (matches!(item, ReviewTab::Inactive { tool, .. } if *tool == tab.tool())
            && (i == set.active || tab.tool().entry().is_some())).then_some(i)
    })
}

const MAX_TABS: usize = 64;
const MAX_BYTES: u64 = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    version: u8,
    place: String,
    tabs: Vec<TabKind>,
    active: usize,
}

/// Destination opaque du bouton proposé sur un onglet inactif.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    key: String,
    place: String,
    epoch: u64,
}

fn key(profile: &str, task: &str) -> String {
    format!("inser.agents.tabs.{}", digest(&format!("{profile}\0{task}")))
}

impl Scope {
    fn new(profile: &str, task: &str, repo: &str, epoch: u64) -> Self {
        let key = key(profile, task);
        let place = digest(&format!("{key}\0{repo}"));
        Self { key, place, epoch }
    }

    pub(super) fn current(task: &str, cx: &App) -> Option<Self> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let view = s.tasks.get(task)?;
        if task.trim().is_empty() || view.task_id != task || view.state == TaskState::Starting
            || !s.connected || !s.session_connected(task)
            || !s.can_move_session(task) || s.switching_harness() || s.service_link.is_some()
            || !local_folder_path(&view.repo) || !s.connected_profile().is_some_and(local_folder_path)
        {
            return None;
        }
        let client = current_harness_client(cx)?;
        let launch = s.harness_launch.as_ref()?;
        let core = &cx.try_global::<inser_ui::core::CoreHandle>()?.0;
        (client.is_real() && s.same_session_source(&client) && s.is_bash() == (launch.kind == HarnessKind::Bash)
            && launched_harness(core).as_ref() == Some(launch))
            .then(|| Self::new(&s.draft_profile(), task, &view.repo, s.epoch))
    }

    fn load(&self, store: &Storage) -> Option<TabSet> {
        let raw = match store.key_path(&self.key) {
            Some(path) => inser_core::backend::preview::launch::read_private(&path, MAX_BYTES).ok()??,
            None => store.get(&self.key)?,
        };
        if raw.len() as u64 > MAX_BYTES {
            return None;
        }
        let data: Layout = serde_json::from_str(&raw).ok()?;
        if data.version != 1 || data.place != self.place || data.tabs.len() > MAX_TABS || data.active >= data.tabs.len() {
            return None;
        }
        let mut open = Vec::new();
        for (slot, &tool) in data.tabs.iter().enumerate() {
            if tool.entry().is_some() && data.tabs[..slot].contains(&tool) {
                return None;
            }
            open.push(match tool {
                TabKind::Home => ReviewTab::Home,
                TabKind::Changes => ReviewTab::Changes,
                _ => ReviewTab::Inactive { tool, slot },
            });
        }
        Some(TabSet { open, active: data.active })
    }

    fn save(&self, store: &Storage, set: &TabSet) -> Result<(), String> {
        if set.open.len() > MAX_TABS {
            // Une ancienne disposition partielle serait trompeuse.
            return store.remove(&self.key);
        }
        let data = Layout {
            version: 1,
            place: self.place.clone(),
            tabs: set.open.iter().map(ReviewTab::tool).collect(),
            active: set.active,
        };
        store.set_json(&self.key, &data)
    }
}

/// Le store peut lui-même demander l'ouverture d'un onglet. Attendre la fin de sa
/// mutation avant de relire la destination et oublier les événements d'un ancien hôte.
pub(super) fn watch(tabs: &Entity<ReviewTabs>, current: fn(&str, &App) -> Option<Scope>, cx: &mut App) {
    cx.subscribe(tabs, move |tabs, ReviewTabsEvent::Changed(task), cx| {
        let tabs = tabs.read(cx);
        let (Some(scope), Some(set)) = (tabs.layouts.get(task), tabs.sets.get(task)) else { return };
        if current(task, cx).as_ref() == Some(scope) && scope.save(&storage(cx), set).is_err() {
            warn(cx);
        }
    }).detach();
}

fn warn(cx: &mut App) {
    toast(cx, tr(
        "Could not save this session’s tab layout.",
        "Impossible d’enregistrer la disposition des onglets de cette session.",
    ), Tone::Warning, Default::default());
}

impl ReviewTabs {
    /// Attache la disposition au premier affichage de la session sur ce lien. S'il s'agit
    /// d'une autre destination, l'appelant libère les vues de l'ancienne.
    pub fn bind_session(&mut self, task: &str, cx: &mut Context<Self>) -> Option<TabSet> {
        if let Some(scope) = Scope::current(task, cx) {
            return self.bind(task, scope, cx);
        }
        let old = self.layouts.get(task)?;
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        if s.session_connected(task) && old.epoch != s.epoch {
            self.layouts.remove(task);
            return Some(self.sets.remove(task).unwrap_or_else(super::default_tabs));
        }
        None
    }

    fn bind(&mut self, task: &str, scope: Scope, cx: &mut Context<Self>) -> Option<TabSet> {
        if self.layouts.get(task) == Some(&scope) {
            return None;
        }
        let mut stored = scope.load(&storage(cx));
        let replacing = self.layouts.insert(task.to_owned(), scope).is_some();
        let retired = replacing.then(|| self.sets.remove(task).unwrap_or_else(super::default_tabs));
        // Une ouverture explicite (carte de diff, fichier, serveur) peut précéder le
        // premier rendu de la colonne. Elle prime sur l'onglet précédemment sélectionné.
        let pending = self.sets.get(task);
        if let Some(request) = pending && let Some(set) = &mut stored {
            for tab in request.open.iter().filter(|tab| **tab != ReviewTab::Changes) {
                *set = show_tab(set, tab.clone());
            }
            *set = show_tab(set, active_tab(request).clone());
        }
        if pending.is_some() {
            cx.emit(ReviewTabsEvent::Changed(task.to_owned()));
        }
        if let Some(set) = stored {
            self.sets.insert(task.to_owned(), set);
            cx.notify();
        }
        retired
    }

    /// Une place restaurée ne confère pas d'autorisation à la commande affichée.
    pub fn inactive_target(&self, task: &str, tab: &ReviewTab, cx: &App) -> Option<Scope> {
        let scope = self.layouts.get(task)?;
        (matches!(tab, ReviewTab::Inactive { .. })
            && self.sets.get(task).is_some_and(|set| active_tab(set) == tab)
            && Scope::current(task, cx).as_ref() == Some(scope))
            .then(|| scope.clone())
    }

    /// La suppression peut précéder la première ouverture du panneau depuis la relance.
    pub(crate) fn forget_session(&mut self, task: &str, profile: Option<&str>, cx: &mut Context<Self>) {
        if let Some(profile) = profile && storage(cx).remove(&key(profile, task)).is_err() {
            warn(cx);
        }
        self.forget(task, cx);
    }
}
