//! Choix du bureau. Les données de travail peuvent seulement ajouter des interdictions.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Context, Entity, Global};
use inser_core::backend::preview::{UnavailableReason, launch::{EngineSelection, EngineSource, LaunchDirectory, TrustedExecutable}};
use inser_core::i18n::tr;
use inser_ui::workspace::WorkspaceHandle;

use crate::persist::{Storage, imports::all_adopted_paths, storage};
use crate::review::terminals::project_actions::ProjectActions;
use crate::store::{AgentsStore, DraftSlot};

const KEY: &str = "inser.agents.previewEngine";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Profile,
    Command(Result<PathBuf, UnavailableReason>),
    Fixture,
}

fn unreadable() -> UnavailableReason {
    UnavailableReason::NotTrusted(tr(
        "cannot read the saved choice. Check the profile in Settings › Agents",
        "choix enregistré illisible. Vérifie le profil dans Réglages › Agents",
    ).into())
}

fn conflict() -> UnavailableReason {
    UnavailableReason::NotTrusted(tr(
        "the profile changed in another window. Restart Inser before editing it",
        "le profil a changé dans une autre fenêtre. Relance Inser avant de le modifier",
    ).into())
}

fn read(storage: &Storage) -> Result<Option<String>, UnavailableReason> {
    match storage.key_path(KEY) {
        Some(path) => inser_core::backend::preview::launch::read_setting(&path).map_err(|_| unreadable()),
        None => storage.try_get(KEY).map_err(|_| unreadable()),
    }
}

fn parsed(raw: &Result<Option<String>, UnavailableReason>) -> Result<EngineSelection, UnavailableReason> {
    match raw {
        Ok(Some(text)) => serde_json::from_str(text).map_err(|_| unreadable()),
        Ok(None) => Err(UnavailableReason::NotProvided),
        Err(e) => Err(e.clone()),
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Roots {
    paths: BTreeSet<PathBuf>,
    workspace: BTreeSet<PathBuf>,
    uncertain: bool,
    index: Option<std::sync::Arc<crate::persist::preview::Index>>,
    profile_dirs: BTreeSet<PathBuf>,
}

fn incomplete_profile() -> UnavailableReason {
    UnavailableReason::NotTrusted(tr(
        "cannot verify the profile’s projects and sessions. Reconnect the harness and try again",
        "vérification des projets et sessions du profil impossible. Reconnecte le harness et réessaie",
    ).into())
}

impl Roots {
    fn collect(cx: &App) -> Self {
        let mut roots = Self::default();
        let paths = &mut roots.paths;
        if let Some(store) = AgentsStore::try_global(cx) {
            let s = store.read(cx);
            roots.uncertain = !s.preview.ready(s);
            roots.index = s.preview.index.clone();
            paths.extend(s.preview.extra.values().flatten().cloned());
            paths.extend(s.projects.iter().map(PathBuf::from));
            paths.extend(DraftSlot::ALL.into_iter().filter_map(|slot| s.draft_project(slot)).map(PathBuf::from));
            paths.extend(s.tasks.values().map(|t| PathBuf::from(&t.repo)));
            if !roots.uncertain && let Some(dir) = s.connected_profile().map(PathBuf::from) {
                if dir.is_absolute() {
                    roots.profile_dirs.insert(dir);
                } else {
                    paths.insert(dir);
                }
            }
        }
        if let Some(actions) = ProjectActions::try_global(cx) {
            for copy in actions.read(cx).copies.values() {
                paths.insert(PathBuf::from(&copy.project));
                paths.insert(PathBuf::from(&copy.copy));
            }
        }
        if let Some(workspace) = cx.try_global::<WorkspaceHandle>() {
            roots.workspace.extend(workspace.0.read(cx).folders.iter().filter(|f| f.root.is_local()).map(|f| PathBuf::from(&f.root.path)));
        }
        // Un chemin de machine Windows du banc n'est pas une racine locale sur Mac.
        paths.retain(|p| !p.as_os_str().is_empty() && !p.to_str().is_some_and(|s| {
            matches!(s.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..]) && !p.is_absolute()
        }));
        roots
    }

    fn all(&self, storage: &Storage, launch: &LaunchDirectory, execute: bool) -> Result<Vec<PathBuf>, UnavailableReason> {
        let mut paths: Vec<_> = self.paths.iter().cloned().collect();
        paths.extend(self.profile_dirs.iter().cloned());
        for path in &self.workspace {
            paths.push(launch.workspace_root(path)?);
        }
        let projects = storage.projects().map_err(|_| UnavailableReason::NotTrusted(tr(
            "cannot read the project list. Repair the list in the local profile and try again",
            "liste des projets illisible. Répare la liste du profil local et réessaie",
        ).into()))?;
        paths.extend(projects.into_iter().flatten().map(PathBuf::from).filter(|p| p.is_absolute()));
        let index = crate::persist::preview::Index::read(storage).map_err(|_| incomplete_profile())?;
        if let Some(old) = &self.index {
            if !index.as_ref().is_some_and(|new| new.covers(old)) {
                return Err(incomplete_profile());
            }
            paths.extend(old.paths().cloned());
        }
        if let Some(index) = index {
            paths.extend(index.paths().cloned());
        }
        if execute && self.uncertain {
            return Err(incomplete_profile());
        }
        paths.extend(all_adopted_paths(storage).map_err(|_| UnavailableReason::NotTrusted(tr(
            "cannot check adopted worktrees. Check the import indexes and try again",
            "impossible de vérifier les copies adoptées. Vérifie les index des imports et réessaie",
        ).into()))?);
        Ok(paths)
    }
}

struct Installed(Entity<PreviewSettings>);
impl Global for Installed {}

pub struct PreviewSettings {
    storage: Storage,
    source: Source,
    raw: Result<Option<String>, UnavailableReason>,
    saved: Result<EngineSelection, UnavailableReason>,
    command: Option<Result<EngineSelection, UnavailableReason>>,
    fixed: BTreeSet<PathBuf>,
    roots: Roots,
    launch: LaunchDirectory,
    engine: EngineSource,
    status: Result<(), UnavailableReason>,
}

pub fn install(cx: &mut App, source: Source, fixed: Vec<PathBuf>) -> Entity<PreviewSettings> {
    let store = AgentsStore::global(cx);
    let actions = ProjectActions::global(cx);
    let storage = storage(cx);
    let raw = read(&storage);
    let entity = cx.new(|cx: &mut Context<PreviewSettings>| {
        let mut settings = PreviewSettings {
            storage, source, saved: parsed(&raw), raw, command: None, fixed: fixed.into_iter().collect(),
            launch: LaunchDirectory::capture(), roots: Roots::collect(cx), engine: EngineSource::new(|| Err(UnavailableReason::NotProvided)), status: Ok(()),
        };
        settings.roots.paths.extend(settings.fixed.iter().cloned());
        if let Source::Command(path) = &settings.source {
            settings.command = Some(path.clone().and_then(|p| {
                TrustedExecutable::validate(&p, &settings.fixed.iter().cloned().collect::<Vec<_>>()).map(|exe| exe.selection())
            }));
        }
        settings.publish();
        cx.observe(&store, |s, store, cx| {
            s.refresh(cx);
            if s.roots.uncertain {
                store.update(cx, |store, cx| store.check_new_tasks(cx));
            }
        }).detach();
        cx.observe(&actions, |s, _, cx| s.refresh(cx)).detach();
        if cx.has_global::<WorkspaceHandle>() {
            cx.observe(&WorkspaceHandle::get(cx), |s, _, cx| s.refresh(cx)).detach();
        }
        settings
    });
    cx.set_global(Installed(entity.clone()));
    entity
}

impl PreviewSettings {
    pub fn get(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Installed>().map(|g| g.0.clone())
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn engine_source(&self) -> EngineSource {
        self.engine.clone()
    }

    pub fn status(&self) -> Result<(), UnavailableReason> {
        self.status.clone()
    }

    pub fn awaiting_profile(&self) -> bool {
        self.source == Source::Profile && self.saved.is_ok() && self.roots.uncertain && self.status == Err(incomplete_profile())
    }

    pub fn selection(&self) -> Option<&EngineSelection> {
        self.saved.as_ref().ok()
    }

    pub fn path(&self) -> Option<&Path> {
        self.selection().map(EngineSelection::path)
    }

    pub fn can_clear(&self) -> bool {
        matches!(self.raw, Ok(Some(_)))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut roots = Roots::collect(cx);
        // Les onglets de plusieurs profils peuvent encore vivre.
        roots.profile_dirs.extend(self.roots.profile_dirs.iter().cloned());
        roots.paths.extend(self.fixed.iter().cloned());
        if self.roots != roots {
            self.roots = roots;
            self.publish();
            cx.notify();
        }
    }

    fn publish(&mut self) {
        let storage = self.storage.clone();
        let roots = self.roots.clone();
        let choice = self.command.clone().unwrap_or_else(|| self.saved.clone());
        let profile = self.command.is_none();
        let launch = self.launch.clone();
        self.engine.replace_for_process(move |running| {
            if let Some(selection) = running {
                return selection.validate(&roots.all(&storage, &launch, true)?);
            }
            let selection = choice.as_ref().map_err(Clone::clone)?;
            if profile && parsed(&read(&storage))? != *selection {
                return Err(conflict());
            }
            selection.validate(&roots.all(&storage, &launch, true)?)
        });
        self.status = if self.source == Source::Fixture { Ok(()) } else { self.engine.check() };
    }

    pub fn save(&mut self, path: Option<&Path>, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(reason) = AgentsStore::global(cx).read(cx).read_only_service() {
            return Err(reason.into());
        }
        let write_error = || tr(
            "Could not save the preview engine. Check the profile permissions and try again.",
            "Impossible d’enregistrer le moteur d’aperçu. Vérifie les droits du profil et réessaie.",
        ).to_string();
        let _guard = self.storage.guard(KEY).map_err(|_| write_error())?;
        let current = read(&self.storage).map_err(|e| e.text())?;
        if self.raw.as_ref() != Ok(&current) {
            return Err(conflict().text());
        }
        let next = if let Some(path) = path {
            let roots = self.roots.all(&self.storage, &self.launch, false).map_err(|e| e.text())?;
            let selection = TrustedExecutable::validate(path, &roots).map_err(|e| e.text())?.selection();
            self.storage.set_private_durable(KEY, &selection).map_err(|_| write_error())?;
            Ok(selection)
        } else {
            self.storage.remove(KEY).map_err(|_| write_error())?;
            Err(UnavailableReason::NotProvided)
        };
        let raw = read(&self.storage);
        if parsed(&raw) != next {
            return Err(conflict().text());
        }
        self.raw = raw;
        self.saved = next;
        self.publish();
        cx.notify();
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "settings_tests.rs"]
mod tests;
