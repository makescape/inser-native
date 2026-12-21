//! État Git de toutes les racines montées (features/git/store.ts) : découverte des
//! dépôts, état du dépôt sélectionné, opérations (indexer, valider, tirer, pousser…).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, Global, Task, Window};
use inser_core::i18n::tr;
use inser_core::commands::MachineLease;
use inser_core::git::{CommitSnapshot, DiscardPlan, Discovery, FileStatus, GitOutput, GitStatus, PushProbe};
use inser_ui::core::{CoreHandle, run};
use inser_ui::workspace::{FileKey, Folder, FolderId, FolderStatus, WorkspaceHandle};

use super::repos::{
    DiscardQueue, DiscoveryPhase, FolderDiscovery, GitPhase, GitRepo, Groups, PublishPrompt, RepoTarget, Tone,
    assign_generations, check_discard, check_probe_branch, check_selected, check_target, decorate, default_repo, groups_of,
    view_phase,
};

/// Ouvre la confirmation d'abandon `seq` (fournie par la vue), une fois le plan prêt.
pub type OpenDiscard = Box<dyn FnOnce(u64, &mut Window, &mut App)>;
use crate::paths::{is_inside, parent_path, root_depth};

pub(super) mod commit;
#[cfg(test)]
mod commit_panel_tests;

/// Dernier résultat à montrer (sortie de pull/push, erreur).
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub title: String,
    pub ok: bool,
    pub text: String,
}

#[derive(Default)]
pub struct GitModel {
    /// Phase de la vue : dépôt sélectionné, ou découverte des racines sans dépôt.
    pub phase: GitPhase,
    pub message: Option<String>,
    /// Découverte par racine montée.
    pub discoveries: HashMap<FolderId, FolderDiscovery>,
    /// Dépôts de toutes les racines, dans l'ordre des racines.
    pub repos: Vec<GitRepo>,
    /// Dépôt sélectionné (`GitRepo::key`).
    pub repo: Option<FileKey>,
    pub statuses: HashMap<FileKey, GitStatus>,
    pub errors: HashMap<FileKey, String>,
    /// État du dépôt sélectionné.
    pub status: Option<GitStatus>,
    pub groups: Groups,
    pub changed_count: usize,
    /// Teinte par fichier, tous dépôts confondus (fichiers et dossiers qui en contiennent).
    pub tones: HashMap<FileKey, Tone>,
    pub ignored_dirs: HashSet<FileKey>,
    /// Incrémenté à chaque nouvel état : les diffs ouverts se rechargent.
    pub version: u64,
    /// Opération longue en cours (Commit, Pull, Push).
    pub busy: Option<String>,
    pub output: Option<Output>,
    pub commit_message: String,
    /// Les brouillons et résultats des autres dépôts ne quittent pas la fenêtre.
    drafts: HashMap<FileKey, String>,
    commit_results: HashMap<FileKey, Output>,
    /// Le brouillon soumis n'est plus le même dès la première frappe, même si le texte redevient identique.
    submitted: Option<(FileKey, bool)>,
    snapshots: HashMap<FileKey, Arc<CommitSnapshot>>,
    index_writes: HashSet<FileKey>,
    /// Dernier diff ouvert depuis Git : fichier et côté (index si vrai). Sa ligne est
    /// surlignée tant que ce fichier est actif (GitView.tsx : onglet `diff:<côté>:<fichier>`).
    pub last_diff: Option<(FileKey, bool)>,
    /// Publication d'une branche sans amont en attente du choix du distant.
    pub publish: Option<PublishPrompt>,
    /// Abandon en préparation ou dont la confirmation est ouverte (un seul à la fois).
    discards: DiscardQueue<DiscardPlan>,
    /// Génération de chaque dépôt listé (machine, racine, racine montée) : nouvelle à
    /// chaque réapparition (voir `RepoTarget`).
    generations: HashMap<(FileKey, FolderId), u64>,
    next_generation: u64,
    /// Bail de la machine sous lequel chaque état de `statuses` a été lu : les actions
    /// décidées d'après cet état passent par lui (voir `RepoTarget::lease`).
    leases: HashMap<FileKey, MachineLease>,
    inflight: HashSet<FileKey>,
    again: HashSet<FileKey>,
    timers: HashMap<Option<FolderId>, Task<()>>,
    discover_seq: HashMap<FolderId, u64>,
}

/// Le modèle Git de l'application.
pub struct GitHandle(pub Entity<GitModel>);

impl Global for GitHandle {}

impl GitHandle {
    pub fn get(cx: &mut App) -> Entity<GitModel> {
        if !cx.has_global::<GitHandle>() {
            let model = cx.new(|_| GitModel::default());
            cx.set_global(GitHandle(model));
        }
        cx.global::<GitHandle>().0.clone()
    }

    pub fn try_get(cx: &App) -> Option<Entity<GitModel>> {
        cx.try_global::<GitHandle>().map(|h| h.0.clone())
    }
}

/// Racines montées, dans l'ordre de l'explorateur.
pub fn mounted_folders(cx: &App) -> Vec<Folder> {
    if !cx.has_global::<WorkspaceHandle>() {
        return Vec::new();
    }
    WorkspaceHandle::get(cx).read(cx).folders.iter().filter(|f| f.status == FolderStatus::Mounted).cloned().collect()
}

fn active_file(cx: &App) -> Option<FileKey> {
    cx.has_global::<WorkspaceHandle>().then(|| WorkspaceHandle::get(cx).read(cx).active_file.clone()).flatten()
}

/// Appel Git sur le runtime de `Core`, erreur en texte.
fn git_call<T, F, Fut>(cx: &App, f: F) -> impl Future<Output = Result<T, String>> + 'static
where
    T: Send + 'static,
    F: FnOnce(std::sync::Arc<inser_core::Core>) -> Fut,
    Fut: Future<Output = inser_core::backend::Result<T>> + Send + 'static,
{
    run(cx, move |c| {
        let inner = f(c);
        async move { inner.await.map_err(|e| e.to_string()) }
    })
}

impl GitModel {
    /// Dépôt sélectionné.
    pub fn selected(&self) -> Option<&GitRepo> {
        let key = self.repo.as_ref()?;
        self.repos.iter().find(|r| &r.key() == key)
    }

    /// Recalcule ce qui dérive des dépôts et de leurs états.
    fn derive(&mut self, cx: &mut Context<Self>) {
        let mounted = mounted_folders(cx);
        let order: Vec<&FolderDiscovery> = mounted.iter().filter_map(|f| self.discoveries.get(&f.id)).collect();
        let status = self.repo.as_ref().and_then(|k| self.statuses.get(k)).cloned();
        let selected = self.repo.as_ref().map(|k| (status.is_some(), self.errors.get(k).map(|s| s.as_str())));
        let (phase, message) = view_phase(&order, selected);
        self.phase = phase;
        self.message = message;
        self.groups = status.as_ref().map(|s| groups_of(&s.entries)).unwrap_or_default();
        self.changed_count = self.groups.changed_count();
        self.status = status;
        let pairs: Vec<(&GitRepo, &GitStatus)> =
            self.repos.iter().filter_map(|r| self.statuses.get(&r.key()).map(|s| (r, s))).collect();
        let (tones, ignored) = decorate(pairs);
        self.tones = tones;
        self.ignored_dirs = ignored;
        cx.notify();
    }

    /// Dépôts de toutes les racines, dans l'ordre des racines ; sélection gardée ou choisie.
    fn set_repos(&mut self, cx: &mut Context<Self>) {
        let mounted = mounted_folders(cx);
        self.repos =
            mounted.iter().flat_map(|f| self.discoveries.get(&f.id).map(|d| d.repos.clone()).unwrap_or_default()).collect();
        let keys: HashSet<FileKey> = self.repos.iter().map(|r| r.key()).collect();
        self.statuses.retain(|k, _| keys.contains(k));
        self.errors.retain(|k, _| keys.contains(k));
        self.leases.retain(|k, _| keys.contains(k));
        self.snapshots.retain(|k, _| keys.contains(k));
        // Un dépôt qui (ré)apparaît prend une nouvelle génération ; un dépôt parti perd la sienne.
        assign_generations(&mut self.generations, &mut self.next_generation, &self.repos);
        if self.publish.as_ref().is_some_and(|p| self.target_now(&p.target).as_ref() != Some(&p.target)) {
            self.publish = None;
        }
        let repo = default_repo(&self.repos, self.repo.as_ref(), active_file(cx).as_ref());
        self.switch_repo(repo);
        self.derive(cx);
    }

    /// Cherche les dépôts d'une racine (toutes les racines montées si `None`).
    pub fn discover(&mut self, folder_id: Option<FolderId>, cx: &mut Context<Self>) {
        let Some(folder_id) = folder_id else {
            for f in mounted_folders(cx) {
                self.discover(Some(f.id), cx);
            }
            return;
        };
        let Some(folder) = mounted_folders(cx).into_iter().find(|f| f.id == folder_id) else { return };
        let seq = self.discover_seq.get(&folder_id).copied().unwrap_or(0) + 1;
        self.discover_seq.insert(folder_id, seq);
        // Les dépôts déjà connus restent affichés pendant la relecture.
        let known = self.discoveries.get(&folder_id);
        let keep = known.is_some_and(|k| k.phase == DiscoveryPhase::Repos);
        let repos = known.map(|k| k.repos.clone()).unwrap_or_default();
        self.discoveries.insert(
            folder_id,
            FolderDiscovery { phase: if keep { DiscoveryPhase::Repos } else { DiscoveryPhase::Loading }, message: None, repos },
        );
        self.set_repos(cx);
        let machine = folder.root.machine.clone();
        let path = folder.root.path.clone();
        let m = machine.clone();
        let fut = git_call(cx, move |c| async move { inser_core::commands::git_discover(&c.app, m, path.into()).await });
        cx.spawn(async move |this, cx| {
            let found = fut.await;
            let _ = this.update(cx, |model, cx| {
                if model.discover_seq.get(&folder_id) != Some(&seq) {
                    return;
                }
                let discovery = match found {
                    Ok(Discovery::Repos { repos }) => FolderDiscovery {
                        phase: DiscoveryPhase::Repos,
                        message: None,
                        repos: repos
                            .into_iter()
                            .map(|r| GitRepo { root: r.root, name: r.name, machine: machine.clone(), folder_id })
                            .collect(),
                    },
                    Ok(Discovery::Error { message }) | Err(message) => {
                        FolderDiscovery { phase: DiscoveryPhase::Error, message: Some(message), repos: vec![] }
                    }
                    Ok(Discovery::Missing) => FolderDiscovery { phase: DiscoveryPhase::Missing, message: None, repos: vec![] },
                    Ok(Discovery::NotRepo) => FolderDiscovery { phase: DiscoveryPhase::NotRepo, message: None, repos: vec![] },
                };
                let keys: Vec<FileKey> = discovery.repos.iter().map(|r| r.key()).collect();
                model.discoveries.insert(folder_id, discovery);
                model.set_repos(cx);
                for k in keys {
                    model.refresh(Some(k), cx);
                }
            });
        })
        .detach();
    }

    pub fn select_repo(&mut self, key: FileKey, cx: &mut Context<Self>) {
        if Some(&key) == self.repo.as_ref() || !self.repos.iter().any(|r| r.key() == key) {
            return;
        }
        self.switch_repo(Some(key.clone()));
        self.derive(cx);
        self.refresh(Some(key), cx);
    }

    /// Relit l'état d'un dépôt (le sélectionné par défaut). Une lecture à la fois par
    /// dépôt ; une relecture demandée pendant la lecture est rejouée après.
    pub fn refresh(&mut self, key: Option<FileKey>, cx: &mut Context<Self>) {
        let Some(key) = key.or_else(|| self.repo.clone()) else { return };
        let Some(repo) = self.repos.iter().find(|r| r.key() == key).cloned() else { return };
        if self.inflight.contains(&key) {
            self.again.insert(key);
            return;
        }
        self.inflight.insert(key.clone());
        let identity = (key.clone(), repo.folder_id);
        let generation = self.generations.get(&identity).copied();
        if self.repo.as_ref() == Some(&key) {
            cx.notify();
        }
        let (machine, root) = (repo.machine.clone(), repo.root.clone());
        let fut =
            git_call(cx, move |c| async move { inser_core::commands::git_status_for_commit(&c.app, machine, root.into()).await });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                model.inflight.remove(&key);
                if generation.is_some() && model.generations.get(&identity).copied() == generation {
                    model.snapshots.remove(&key);
                    match result {
                        Ok((lease, status, snapshot)) => {
                            if let Some(snapshot) = snapshot {
                                model.snapshots.insert(key.clone(), Arc::new(snapshot));
                            }
                            model.errors.remove(&key);
                            model.leases.insert(key.clone(), lease);
                            model.statuses.insert(key.clone(), status);
                            model.version += 1;
                        }
                        Err(e) => {
                            model.errors.insert(key.clone(), e);
                        }
                    }
                    model.derive(cx);
                }
                if model.again.remove(&key) {
                    model.refresh(Some(key), cx);
                }
            });
        })
        .detach();
    }

    /// Relit après un court délai (événements du disque en rafale) les dépôts d'une racine,
    /// ou de toutes.
    pub fn schedule_refresh(&mut self, folder_id: Option<FolderId>, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = this.update(cx, |model, cx| {
                model.timers.remove(&folder_id);
                let keys: Vec<FileKey> = model
                    .repos
                    .iter()
                    .filter(|r| folder_id.is_none_or(|f| r.folder_id == f))
                    .map(|r| r.key())
                    .collect();
                for k in keys {
                    model.refresh(Some(k), cx);
                }
            });
        });
        self.timers.insert(folder_id, task);
    }

    pub fn set_commit_message(&mut self, message: String, cx: &mut Context<Self>) {
        if self.edit_draft(message) {
            cx.notify();
        }
    }

    fn show(&mut self, title: &str, ok: bool, text: String) {
        self.output = Some(Output { title: title.into(), ok, text });
    }

    /// Opération courte sur le dépôt sélectionné : erreur montrée, état relu.
    fn short_op<F, Fut>(&mut self, title: &'static str, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(std::sync::Arc<inser_core::Core>, String, String) -> Fut,
        Fut: Future<Output = inser_core::backend::Result<()>> + Send + 'static,
    {
        let Some(repo) = self.selected().cloned() else { return };
        let key = repo.key();
        if !self.start_index_write(&key) {
            return;
        }
        cx.notify();
        let fut = git_call(cx, move |c| f(c, repo.machine, repo.root));
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                model.index_writes.remove(&key);
                if let Err(e) = result {
                    model.show(title, false, e);
                }
                model.refresh(Some(key), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Opération longue : une seule à la fois, bouton occupé pendant ce temps.
    fn long_op_on<F, Fut>(&mut self, target: RepoTarget, name: &'static str, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(std::sync::Arc<inser_core::Core>, String, String) -> Fut,
        Fut: Future<Output = inser_core::backend::Result<GitOutput>> + Send + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(name.into());
        self.output = None;
        cx.notify();
        let key = target.key();
        let fut = git_call(cx, move |c| f(c, target.machine, target.root));
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                model.output = Some(Output::from_git(name, result));
                model.busy = None;
                model.refresh(Some(key), cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn stage(&mut self, entries: Vec<FileStatus>, cx: &mut Context<Self>) {
        let paths: Vec<String> = entries.iter().map(|e| e.entry.path.clone()).collect();
        self.short_op(tr("Stage", "Indexer"), cx, move |c, machine, root| async move {
            inser_core::commands::git_stage(&c.app, machine, root.into(), paths).await
        });
    }

    pub fn unstage(&mut self, entries: Vec<FileStatus>, cx: &mut Context<Self>) {
        // Un renommage indexé se défait des deux côtés.
        let paths: Vec<String> = entries
            .iter()
            .flat_map(|e| std::iter::once(e.entry.path.clone()).chain(e.entry.orig_path.clone()))
            .collect();
        self.short_op(tr("Unstage", "Désindexer"), cx, move |c, machine, root| async move {
            inser_core::commands::git_unstage(&c.app, machine, root.into(), paths).await
        });
    }

    /// Identité d'un dépôt listé, telle qu'une confirmation la retient.
    fn target_of(&self, repo: &GitRepo) -> Option<RepoTarget> {
        let generation = *self.generations.get(&(repo.key(), repo.folder_id))?;
        let lease = self.leases.get(&repo.key()).cloned();
        Some(RepoTarget { machine: repo.machine.clone(), root: repo.root.clone(), folder_id: repo.folder_id, generation, lease })
    }

    /// Action confirmée sur `target` encore valable : même dépôt (génération et bail), et
    /// l'utilisateur toujours dessus.
    fn check_decision(&self, target: &RepoTarget) -> Result<(), String> {
        check_target(target, self.target_now(target).as_ref())?;
        check_selected(target, self.repo.as_ref())
    }

    /// Dépôt sélectionné, à retenir avant une confirmation.
    pub fn selected_target(&self) -> Option<RepoTarget> {
        self.selected().and_then(|r| self.target_of(r))
    }

    /// Identité actuelle du dépôt de même machine, racine et racine montée que `target`.
    fn target_now(&self, target: &RepoTarget) -> Option<RepoTarget> {
        let repo = self.repos.iter().find(|r| r.machine == target.machine && r.root == target.root && r.folder_id == target.folder_id)?;
        self.target_of(repo)
    }

    /// Une préparation d'abandon est-elle en cours (fichiers en lecture) ?
    pub fn discard_preparing(&self) -> bool {
        self.discards.preparing()
    }

    /// Clic sur « Abandonner » pour `entries` (l'état affiché) dans `target` : inser-core
    /// prépare d'abord le plan (état relu, version de l'index et copie de travail de chaque
    /// fichier retenues), sans bloquer l'interface ; la confirmation n'est proposée
    /// (`open`) qu'une fois ce plan prêt. Ce que l'utilisateur confirme est donc déjà
    /// retenu : un fichier changé ensuite, même réécrit sous le même code, annule
    /// l'abandon. Un clic pendant une préparation est ignoré ; un refus est affiché.
    pub fn prepare_discard(
        &mut self,
        target: RepoTarget,
        entries: Vec<FileStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: OpenDiscard,
    ) {
        if !self.can_edit_index() {
            return;
        }
        let title = tr("Discard", "Abandonner");
        let key = target.key();
        let now = self.target_now(&target);
        let checked = check_discard(&target, now.as_ref(), self.statuses.get(&key), &entries)
            .and_then(|()| check_selected(&target, self.repo.as_ref()));
        // `check_discard` refuse déjà un état lu sans bail.
        let (Ok(()), Some(lease)) = (&checked, target.lease.clone()) else {
            self.show(title, false, checked.err().unwrap_or_default());
            cx.notify();
            return;
        };
        let Some(seq) = self.discards.begin(target.clone(), entries.clone()) else { return };
        cx.notify();
        let root = target.root.clone();
        let wanted = entries.iter().map(|e| e.entry.clone()).collect();
        let fut = git_call(cx, move |c| async move {
            inser_core::commands::git_discard_plan(&c.app, &lease, root.into(), wanted).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let plan = fut.await;
            let _ = this.update_in(cx, |model, window, cx| {
                // Dépôt quitté, rouvert ou disparu pendant la lecture : pas de confirmation.
                match (plan, model.check_decision(&target)) {
                    (Ok(plan), Ok(())) => {
                        if model.discards.ready(seq, plan) {
                            open(seq, window, cx);
                        }
                    }
                    (Err(reason), _) | (_, Err(reason)) => {
                        if model.discards.abort(seq) {
                            model.show(title, false, reason);
                            model.refresh(Some(key), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Confirmation `seq` fermée sans abandonner.
    pub fn cancel_discard(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.discards.cancel(seq);
        cx.notify();
    }

    /// Abandonne (réponse à la confirmation `seq`) selon le plan préparé avant elle, dans
    /// le dépôt retenu au clic, sous le bail de l'état alors affiché : si ce dépôt a
    /// disparu, a été rouvert (même sous la même clé), si l'utilisateur l'a quitté ou si
    /// un fichier a changé (état exact, index ou copie de travail), rien n'est fait et le
    /// motif est affiché. inser-core relit l'état, les fichiers et le bail juste avant
    /// d'agir.
    pub fn discard(&mut self, seq: u64, cx: &mut Context<Self>) {
        let title = tr("Discard", "Abandonner");
        let (target, entries, plan) = match self.discards.confirm(seq) {
            Ok(confirmed) => confirmed,
            Err(reason) => {
                self.show(title, false, reason);
                cx.notify();
                return;
            }
        };
        cx.notify();
        if entries.is_empty() {
            return;
        }
        let key = target.key();
        let now = self.target_now(&target);
        let checked = check_discard(&target, now.as_ref(), self.statuses.get(&key), &entries)
            .and_then(|()| check_selected(&target, self.repo.as_ref()))
            .map(|()| plan);
        // `check_discard` refuse déjà un état lu sans bail.
        let (Ok(plan), Some(lease)) = (checked.clone(), target.lease.clone()) else {
            self.show(title, false, checked.err().unwrap_or_default());
            cx.notify();
            if now.is_some() {
                self.refresh(Some(key), cx);
            }
            return;
        };
        if !self.start_index_write(&key) {
            return;
        }
        let root = target.root.clone();
        let fut = git_call(cx, move |c| async move {
            inser_core::commands::git_discard_leased(&c.app, &lease, root.into(), plan).await
        });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                model.index_writes.remove(&key);
                if let Err(e) = result {
                    model.show(title, false, e);
                    cx.notify();
                }
                model.refresh(Some(key), cx);
            });
        })
        .detach();
    }

    pub fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.short_op(tr("Stage all", "Tout indexer"), cx, |c, machine, root| async move {
            inser_core::commands::git_stage_all(&c.app, machine, root.into()).await
        });
    }

    pub fn unstage_all(&mut self, cx: &mut Context<Self>) {
        self.short_op(tr("Unstage all", "Tout désindexer"), cx, |c, machine, root| async move {
            inser_core::commands::git_unstage_all(&c.app, machine, root.into()).await
        });
    }

    pub fn pull(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_target() else { return };
        self.long_op_on(target, "Pull", cx, |c, machine, root| async move {
            inser_core::commands::git_pull(&c.app, machine, root.into()).await
        });
    }

    /// Pousse. La destination est lue par inser-core sous le bail de l'état affiché : une
    /// branche suivie part vers la destination de git, explicitement, et rien ne part si
    /// elle a changé entre-temps (amont retiré, adresse, branche) ; sans amont, rien ne
    /// part tant que l'utilisateur n'a pas choisi le distant (`publish`) — jamais le
    /// premier distant d'office. La branche et le commit affichés au clic sont retenus :
    /// une extraction ou un commit faits ailleurs avant la lecture annulent le push.
    pub fn push(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_target() else { return };
        if self.busy.is_some() {
            return;
        }
        let key = target.key();
        let shown = self.statuses.get(&key).map(|s| s.branch.clone());
        let Some(lease) = target.lease.clone() else {
            let name = crate::paths::base_name(&target.root).to_string();
            self.show(
                "Push",
                false,
                inser_core::tr_format!(
                    "The state of “{name}” is not known yet. Nothing was pushed.",
                    "L'état de « {name} » n'est pas encore connu. Rien n'a été poussé."
                ),
            );
            cx.notify();
            self.refresh(Some(key), cx);
            return;
        };
        self.busy = Some("Push".into());
        self.output = None;
        self.publish = None;
        cx.notify();
        let root = target.root.clone();
        let probe_lease = lease.clone();
        let probe = git_call(cx, move |c| async move {
            inser_core::commands::git_push_probe(&c.app, &probe_lease, root.into()).await
        });
        cx.spawn(async move |this, cx| {
            let probe = probe.await;
            let _ = this.update(cx, |model, cx| {
                model.busy = None;
                if let Err(reason) = model.check_decision(&target) {
                    model.show("Push", false, reason);
                    cx.notify();
                    return;
                }
                if let Ok(probe) = &probe
                    && let Err(reason) = check_probe_branch(shown.as_ref(), probe)
                {
                    model.show("Push", false, reason);
                    // Le panneau montre ensuite la branche et le commit actuels.
                    model.refresh(Some(key), cx);
                    cx.notify();
                    return;
                }
                match probe {
                    Ok(PushProbe::Upstream(dest)) => model.long_op_on(target, "Push", cx, move |c, _, root| async move {
                        inser_core::commands::git_push_to(&c.app, &lease, root.into(), dest, false).await
                    }),
                    Ok(PushProbe::Publish { choices, skipped }) => model.publish = Some(PublishPrompt { target, choices, skipped }),
                    Ok(PushProbe::Blocked(text)) => model.show("Push", false, text),
                    Err(e) => {
                        model.show("Push", false, e);
                        // Bail périmé (connexion rouverte) : l'état est relu pour réessayer.
                        model.refresh(Some(key), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Publie la branche de l'invite sur `remote`, choisi par l'utilisateur, sous le bail
    /// de l'invite. Tout est vérifié avant : même dépôt, toujours sélectionné ; puis relu
    /// par inser-core : même machine, même branche et commit, toujours sans amont, même
    /// adresse de distant.
    pub fn publish(&mut self, remote: String, cx: &mut Context<Self>) {
        let Some(prompt) = self.publish.clone() else { return };
        if self.busy.is_some() {
            return;
        }
        self.publish = None;
        let checked = self.check_decision(&prompt.target);
        let (Ok(()), Some(lease), Some(dest)) = (&checked, prompt.target.lease.clone(), prompt.choice(&remote).cloned())
        else {
            let reason = checked.err().unwrap_or_else(|| {
                tr(
                    "The branch or its destination changed since you confirmed. Nothing was pushed.",
                    "La branche ou sa destination a changé depuis votre confirmation. Rien n'a été poussé.",
                )
                .into()
            });
            self.show("Push", false, reason);
            cx.notify();
            return;
        };
        self.long_op_on(prompt.target, "Push", cx, move |c, _, root| async move {
            inser_core::commands::git_push_to(&c.app, &lease, root.into(), dest, true).await
        });
    }

    /// L'invite de publication est fermée sans rien pousser.
    pub fn cancel_publish(&mut self, cx: &mut Context<Self>) {
        if self.publish.take().is_some() {
            cx.notify();
        }
    }

    /// Racines montées dont la découverte n'a trouvé aucun dépôt.
    pub fn folders_without_repo(&self, cx: &App) -> Vec<Folder> {
        mounted_folders(cx)
            .into_iter()
            .filter(|f| self.discoveries.get(&f.id).is_some_and(|d| d.phase == DiscoveryPhase::NotRepo))
            .collect()
    }

    /// Racine où initialiser un dépôt sans demander : celle du fichier actif si elle n'a
    /// pas de dépôt, sinon la seule racine sans dépôt ; `None` s'il faut choisir.
    pub fn init_target(&self, cx: &App) -> Option<FolderId> {
        let candidates = self.folders_without_repo(cx);
        if let Some(active) = active_file(cx) {
            let owner = mounted_folders(cx)
                .into_iter()
                .filter(|f| f.root.machine == active.machine && is_inside(&f.root.path, &active.path))
                .max_by_key(|f| root_depth(&f.root.path));
            if let Some(o) = owner
                && candidates.iter().any(|c| c.id == o.id)
            {
                return Some(o.id);
            }
        }
        (candidates.len() == 1).then(|| candidates[0].id)
    }

    /// Initialise un dépôt dans une racine (celle de `init_target` si absente) ; faux s'il
    /// faut choisir la racine.
    pub fn init_repo(&mut self, folder_id: Option<FolderId>, cx: &mut Context<Self>) -> bool {
        let Some(target) = folder_id.or_else(|| self.init_target(cx)) else { return false };
        let Some(folder) = mounted_folders(cx).into_iter().find(|f| f.id == target) else { return false };
        let (machine, path) = (folder.root.machine.clone(), folder.root.path.clone());
        let fut = git_call(cx, move |c| async move { inser_core::commands::git_init(&c.app, machine, path.into()).await });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                if let Err(e) = result {
                    model.show(tr("Initialize", "Initialiser"), false, e);
                }
                model.discover(Some(target), cx);
            });
        })
        .detach();
        true
    }

    /// Racine démontée ou retirée : ses dépôts sont oubliés.
    pub fn forget_folder(&mut self, folder_id: FolderId, cx: &mut Context<Self>) {
        *self.discover_seq.entry(folder_id).or_insert(0) += 1;
        self.timers.remove(&Some(folder_id));
        if self.discoveries.remove(&folder_id).is_some() {
            self.set_repos(cx);
        }
    }

    pub fn dismiss_output(&mut self, cx: &mut Context<Self>) {
        self.output = None;
        cx.notify();
    }

    /// Fichier actif changé : sans sélection valable, le dépôt suit le fichier.
    pub fn active_file_changed(&mut self, cx: &mut Context<Self>) {
        if self.repo.is_none() {
            self.set_repos(cx);
        }
    }

    /// Fichier d'une entrée (chemin absolu sur la machine du dépôt sélectionné).
    pub fn entry_key(&self, entry: &FileStatus) -> Option<FileKey> {
        self.selected().map(|r| FileKey { machine: r.machine.clone(), path: entry.abs_path.clone() })
    }

    /// Ouvre le diff d'une entrée (git/store.ts : `openDiff`) et retient sa ligne active.
    pub fn open_diff(&mut self, entry: &FileStatus, section: super::Section, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let Some(action) = self.diff_action(entry, section) else { return };
        self.last_diff = Some((action.file.clone(), action.staged));
        cx.notify();
        window.dispatch_action(Box::new(action), cx);
    }

    /// La ligne de `file` dans `section` est-elle celle du diff actif ?
    pub fn is_active_diff(&self, file: &FileKey, section: super::Section, active: Option<&FileKey>) -> bool {
        active == Some(file)
            && self.last_diff.as_ref().is_some_and(|(f, staged)| f == file && *staged == (section == super::Section::Staged))
    }

    /// Diff d'une entrée d'une section, dans le dépôt sélectionné.
    pub fn diff_action(&self, entry: &FileStatus, section: super::Section) -> Option<inser_ui::actions::OpenDiff> {
        let repo = self.selected()?;
        let file = FileKey { machine: repo.machine.clone(), path: entry.abs_path.clone() };
        Some(super::repos::diff_action(file, &repo.root, &entry.entry, section))
    }

    /// Teinte d'un fichier de l'explorateur, héritée d'un dossier ignoré au besoin.
    pub fn tone_for(&self, key: &FileKey) -> Option<Tone> {
        if let Some(t) = self.tones.get(key) {
            return Some(*t);
        }
        if self.ignored_dirs.is_empty() {
            return None;
        }
        let mut dir = parent_path(&key.path);
        loop {
            if self.ignored_dirs.contains(&FileKey { machine: key.machine.clone(), path: dir.to_string() }) {
                return Some(Tone::Ignored);
            }
            let next = parent_path(dir);
            if next == dir {
                return None;
            }
            dir = next;
        }
    }
}

/// Le backend est-il là ? (exemples, tests sans `Core`).
pub fn has_core(cx: &App) -> bool {
    cx.has_global::<CoreHandle>()
}
