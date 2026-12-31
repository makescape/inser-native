//! Provenance du moteur local. Les listes du harness ne donnent que des interdictions.
//! L'écran peut continuer à charger même si une de ces lectures reste en échec.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::AsyncApp;

use super::*;
use crate::review::folder::{local_folder_path, matches_creation};
use crate::review::terminals::project_actions::{CREATED_RETRY_MS, CREATED_WAIT_MS};
use crate::persist::preview::Index;
use crate::review::preview::settings::PreviewSettings;

#[derive(Clone, PartialEq, Eq)]
struct Profile {
    dir: String,
    version: String,
    rpc: Option<u32>,
    bash: bool,
}

impl Profile {
    fn of(status: &HarnessStatus, client: &HarnessClient) -> Option<Self> {
        let dir = status.data_dir.as_ref()?;
        if !status.available || status.version.trim().is_empty() || !valid_path(dir, client) {
            return None;
        }
        Some(Self { dir: dir.clone(), version: status.version.clone(), rpc: status.rpc_protocol, bash: status.is_bash() })
    }

    fn key(&self, source: &str) -> String {
        let family = if self.bash { "bash" } else if matches!(self.rpc, Some(1 | 2)) { "legacy" } else { "kernel" };
        format!("{source}-{}", crate::compose::excerpts::digest(&format!("{family}:{}", self.dir)))
    }

    async fn current(&self, client: &HarnessClient) -> bool {
        client.harness_status().await.is_ok_and(|s| Self::of(&s, client).as_ref() == Some(self))
    }

    async fn trust(&self, client: &HarnessClient) -> Option<Self> {
        if !self.bash {
            return Some(self.clone());
        }
        let raw = client.call(inser_methods::TRUST_STATUS, serde_json::Value::Null).await.ok()?;
        let status = serde_json::from_value(raw).ok()?;
        Self::of(&status, client).filter(|p| !p.bash && p.dir != self.dir)
    }
}

fn valid_path(path: &str, client: &HarnessClient) -> bool {
    !path.chars().any(char::is_control) && (Path::new(path).is_absolute()
        || (client.mock().is_some() && matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..])))
}

type Paths = BTreeSet<PathBuf>;

#[derive(Default)]
pub(crate) struct Inventory {
    profile: Option<Profile>,
    trusted_by: Option<Profile>,
    pub(super) trust_read: Option<futures::channel::oneshot::Receiver<()>>,
    trust_ticket: u64,
    trust_verified: bool,
    pub(super) trust_stale: bool,
    tasks_verified: bool,
    known: HashSet<String>,
    pub index: Option<Arc<Index>>,
    pub extra: HashMap<String, Paths>,
    snapshot: Paths,
    pending_snapshot: Option<String>,
    // Révisions prises avant les RPC. Les seuls ajouts de cette lecture
    // peuvent avancer sa propre révision, jamais celle d'une autre source.
    tasks_before: Option<Arc<Index>>,
    sessions_before: Option<Arc<Index>>,
    live_before: Option<Arc<Index>>,
    confirmed: Paths,
    start_write: Option<futures::channel::oneshot::Receiver<()>>,
    reading: bool,
    index_read: bool,
    interrupted: bool,
}

impl Inventory {
    pub fn ready(&self, store: &AgentsStore) -> bool {
        self.profile.is_some() && !self.interrupted && self.trust_verified && self.tasks_verified && !self.reading
            && self.extra.values().all(Paths::is_empty)
            && !matches!(store.trust.op, Some(TrustOp::Trust { .. }))
            && store.tasks.keys().all(|id| self.known.contains(id))
    }

    pub(super) fn begin(&mut self, cx: &App) {
        if PreviewSettings::get(cx).is_none() {
            return;
        }
        // Prendre la révision avant les RPC, y compris le premier journal.
        if let Ok(index) = Index::read(&persist::storage(cx))
            && self.index.as_ref().is_none_or(|old| index.as_ref().is_some_and(|new| new.covers(old)))
        {
            self.index = index.map(Arc::new);
            self.index_read = true;
            self.flush(cx);
            self.tasks_before = self.index.clone();
            self.sessions_before = self.index.clone();
            self.live_before = self.index.clone();
        }
    }

    pub(super) fn check_status(&mut self, status: Option<&HarnessStatus>, client: &HarnessClient, cx: &mut Context<AgentsStore>) {
        let Some(expected) = &self.profile else { return };
        let observed = status.and_then(|s| Profile::of(s, client));
        if observed.as_ref().is_some_and(|p| p != expected) {
            self.invalidate(cx);
            cx.notify();
        } else if self.interrupted != observed.is_none() {
            self.interrupted = observed.is_none();
            cx.notify();
        }
    }

    pub(super) fn snapshot(&mut self, tasks: &[TaskView], cx: &App) {
        self.snapshot = tasks.iter().map(|t| PathBuf::from(&t.repo)).filter(|p| p.is_absolute()).collect();
        if self.snapshot.is_empty() {
            return;
        }
        // Un statut peut rester muet jusqu'à la fermeture. Le jeton n'est
        // réutilisable ni par un autre abonnement ni après un redémarrage.
        let token = format!("pending-{}", crate::compose::excerpts::digest(&rand::random::<u128>().to_string()));
        if self.publish(self.index.clone().as_deref(), token.clone(), self.snapshot.clone(), false, cx) {
            self.pending_snapshot = Some(token);
        } else {
            self.extra.remove(&token);
        }
    }

    pub(crate) fn task_key(&self) -> String {
        self.profile.as_ref().map(|p| p.key("tasks")).unwrap_or_else(|| "tasks-unknown".into())
    }

    pub(super) fn live_key(&self) -> String {
        self.profile.as_ref().map(|p| p.key("live")).unwrap_or_else(|| "live-unknown".into())
    }

    pub(super) fn abandoned_snapshot(&mut self, tasks: &[TaskView], cx: &mut Context<AgentsStore>) {
        if PreviewSettings::get(cx).is_some() {
            let paths = tasks.iter().map(|t| PathBuf::from(&t.repo)).filter(|p| p.is_absolute()).collect();
            self.observe_paths("live-unknown".into(), paths, cx);
        }
    }

    pub(super) fn sessions_key(&self) -> String {
        self.profile.as_ref().map(|p| p.key("sessions")).unwrap_or_else(|| "sessions-unknown".into())
    }

    pub(super) fn identify(&mut self, status: Option<&HarnessStatus>, client: &HarnessClient, cx: &App) {
        self.profile = status.and_then(|s| Profile::of(s, client));
        if let Some(profile) = &self.profile {
            let key = profile.key("live");
            if Path::new(&profile.dir).is_absolute() {
                self.snapshot.insert(profile.dir.clone().into());
            }
            self.attribute_snapshot(key, cx);
        } else {
            self.attribute_snapshot("live-unknown".into(), cx);
        }
    }

    fn attribute_snapshot(&mut self, key: String, cx: &App) {
        if self.snapshot.is_empty() {
            return;
        }
        let before = self.live_before.clone();
        let Some(token) = self.pending_snapshot.take() else {
            if self.publish(before.as_deref(), key, self.snapshot.clone(), false, cx) {
                self.live_before = self.index.clone();
            }
            return;
        };
        match Index::writer(persist::storage(cx)).and_then(|writer| {
            writer.publish(self.index.as_deref(), before.as_deref(), key.clone(), self.snapshot.clone(), false, Some(&token))
        }) {
            Ok(saved) => {
                self.published(&key, saved.index);
                if !saved.conflict {
                    self.live_before = self.index.clone();
                }
            }
            Err(()) => {
                // Une déconnexion peut abandonner le jeton avant la réparation.
                self.extra.entry(key).or_default().extend(self.snapshot.iter().cloned());
                self.index_read = false;
                self.pending_snapshot = Some(token);
            }
        }
    }

    fn flush(&mut self, cx: &App) {
        for key in self.extra.keys().cloned().collect::<Vec<_>>() {
            self.publish(self.index.clone().as_deref(), key, Paths::new(), false, cx);
        }
    }

    pub(super) fn invalidate(&mut self, cx: &App) {
        if self.pending_snapshot.is_some() || self.profile.is_none() {
            self.attribute_snapshot(self.live_key(), cx);
        }
        self.pending_snapshot = None;
        self.snapshot.clear();
        self.tasks_before = None;
        self.sessions_before = None;
        self.live_before = None;
        self.confirmed.clear();
        self.start_write = None;
        self.flush(cx);
        self.profile = None;
        self.trusted_by = None;
        self.trust_read = None;
        self.trust_verified = false;
        self.trust_stale = false;
        self.tasks_verified = false;
        self.known.clear();
        self.reading = false;
        self.index_read = false;
        self.interrupted = false;
        self.trust_ticket += 1;
    }

    fn publish(&mut self, before: Option<&Index>, key: String, mut paths: Paths, replace: bool, cx: &App) -> bool {
        // Une page peut avoir trouvé le verrou occupé avant la panne de la suivante.
        if !replace && let Some(pending) = self.extra.get(&key) {
            paths.extend(pending.iter().cloned());
        }
        match Index::writer(persist::storage(cx)).and_then(|writer| {
            writer.publish(self.index.as_deref(), before, key.clone(), paths.clone(), replace, None)
        }) {
            Ok(saved) => {
                self.published(&key, saved.index);
                !saved.conflict
            }
            Err(()) => {
                if !paths.is_empty() {
                    self.extra.entry(key).or_default().extend(paths);
                }
                false
            }
        }
    }

    fn published(&mut self, key: &str, index: Index) {
        if let Some(pending) = self.extra.get_mut(key) {
            pending.retain(|p| !index.contains(key, p));
            if pending.is_empty() {
                self.extra.remove(key);
            }
        }
        self.index = Some(Arc::new(index));
    }

    pub(crate) fn remember_page(&mut self, key: String, events: &[JournalEvent], cx: &mut Context<AgentsStore>) -> Task<()> {
        if PreviewSettings::get(cx).is_none() {
            return Task::ready(());
        }
        self.remember_paths(key, Self::event_paths(events), None, cx)
    }

    pub(crate) fn flush_page(&mut self, key: String, cx: &mut Context<AgentsStore>) -> Task<()> {
        self.remember_paths(key, Paths::new(), None, cx)
    }

    pub(super) fn confirm_start(&mut self, key: String, repo: &str, generation: u64, current: u64, cx: &mut Context<AgentsStore>) -> Task<()> {
        if generation != current || self.live_before.is_none() || key != self.live_key() || !Path::new(repo).is_absolute() {
            return self.observe_root(key, repo, cx);
        }
        self.snapshot.insert(repo.into());
        self.remember_paths(key, [repo.into()].into(), Some(generation), cx)
    }

    /// L'hôte des actions relit la création après confirmation du démarrage.
    /// Seule la réponse de cette tâche sur la connexion initiale rejoint le bilan.
    pub(crate) fn confirm_creation(&mut self, key: String, id: &str, events: &[JournalEvent],
        generation: u64, current: u64, cx: &mut Context<AgentsStore>) -> Task<()>
    {
        if generation != current || self.live_before.is_none() || key != self.task_key()
            || !matches!(events, [event] if event.task_id == id && event.kind == "task.created")
        {
            return self.remember_page(key, events, cx);
        }
        let paths = Self::event_paths(events);
        self.confirmed.extend(paths.iter().cloned());
        self.remember_paths(key, paths, Some(generation), cx)
    }

    /// Réserver les racines avant de rendre la main. Le verrou non bloquant
    /// fixe la couverture, la relecture et l'écriture se font hors du fil graphique.
    fn remember_paths(&mut self, key: String, paths: Paths, start: Option<u64>, cx: &mut Context<AgentsStore>) -> Task<()> {
        if paths.is_empty() && !self.extra.contains_key(&key) {
            return Task::ready(());
        }
        let pending = self.extra.entry(key.clone()).or_default();
        pending.extend(paths);
        cx.notify();
        let Ok(writer) = Index::writer(persist::storage(cx)) else { return Task::ready(()) };
        let paths = pending.clone();
        let known = self.index.clone();
        let creation = start.is_some() && key == self.task_key();
        let before = if creation {
            self.tasks_before.clone()
        } else if start.is_some() {
            self.live_before.clone()
        } else {
            known.clone()
        };
        // Un ajout resté en attente pour la même clé peut venir d'une lecture
        // tardive. Le bilan ne doit pas obtenir le droit de le remplacer.
        let covered = if creation { paths.is_subset(&self.confirmed) } else { paths.is_subset(&self.snapshot) };
        let done = start.map(|_| {
            let (done, wait) = futures::channel::oneshot::channel();
            self.start_write = Some(wait);
            done
        });
        let source = key.clone();
        let write = cx.background_executor().spawn(async move {
            let saved = writer.publish(known.as_deref(), before.as_deref(), source, paths, false, None);
            (known, saved)
        });
        cx.spawn(async move |this, cx| {
            let _done = done;
            let (known, Ok(saved)) = write.await else { return };
            let _ = this.update(cx, |s, cx| {
                let preview = &mut s.preview;
                // Une reconnexion a pu relire l'index depuis la libération du verrou.
                if preview.index == known {
                    preview.published(&key, saved.index);
                    if start == Some(s.rt.generation) && covered && !saved.conflict {
                        if creation {
                            preview.tasks_before = preview.index.clone();
                        } else {
                            preview.live_before = preview.index.clone();
                        }
                    }
                }
                // Une autre réponse a pu trouver notre verrou occupé.
                preview.flush(cx);
                cx.notify();
            });
        })
    }

    /// Les lectures du terminal ou du fil peuvent ajouter une interdiction,
    /// jamais remplacer l'inventaire. La connexion suivante relira cette source.
    pub(crate) fn remember(&mut self, key: String, events: &[JournalEvent], cx: &mut Context<AgentsStore>) {
        if PreviewSettings::get(cx).is_none() {
            return;
        }
        self.observe_paths(key, Self::event_paths(events), cx);
    }

    fn event_paths(events: &[JournalEvent]) -> Paths {
        let mut paths = Paths::new();
        for event in events.iter().filter(|e| e.kind == "task.created") {
            for field in ["repo", "worktree"] {
                if let Some(path) = crate::review::folder::text_field(&event.payload, field).map(PathBuf::from)
                    && path.is_absolute()
                {
                    paths.insert(path);
                }
            }
        }
        paths
    }

    pub(super) fn observe_paths(&mut self, key: String, paths: Paths, cx: &mut Context<AgentsStore>) {
        if paths.is_empty() {
            return;
        }
        self.publish(self.index.clone().as_deref(), key, paths, false, cx);
        cx.notify();
    }

    /// Les pages déjà reçues sont durables avant l'attente de la suivante.
    /// Une réponse d'une autre génération n'avance jamais la révision courante.
    pub(super) fn journal_page(&mut self, key: String, events: &[JournalEvent], current: bool, cx: &mut Context<AgentsStore>) {
        self.journal_paths(key, Self::event_paths(events), current, cx);
    }

    fn journal_paths(&mut self, key: String, paths: Paths, current: bool, cx: &mut Context<AgentsStore>) {
        if paths.is_empty() {
            return;
        }
        if !current || self.reading {
            self.observe_paths(key, paths, cx);
            return;
        }
        let before = self.tasks_before.clone();
        if self.publish(before.as_deref(), key, paths, false, cx) {
            self.tasks_before = self.index.clone();
        }
        cx.notify();
    }

    pub(super) fn trust_changing(&mut self) {
        self.trust_ticket += 1;
        self.trust_verified = false;
    }

    pub(super) fn needs_trust_identity(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.bash) && self.trusted_by.is_none()
    }

    pub(super) fn trust_key(&self) -> String {
        self.trusted_by.as_ref().or_else(|| self.profile.as_ref().filter(|p| !p.bash))
            .map(|p| p.key("trust")).unwrap_or_else(|| "trust-unknown".into())
    }

    pub(super) fn observe_root(&mut self, key: String, path: &str, cx: &mut Context<AgentsStore>) -> Task<()> {
        if PreviewSettings::get(cx).is_none() || !Path::new(path).is_absolute() {
            return Task::ready(());
        }
        self.remember_paths(key, [path.into()].into(), None, cx)
    }
}

impl AgentsStore {
    /// Le snapshot ne couvre pas les nouvelles tâches, forks ou travailleurs.
    /// Attendre la confirmation du démarrage avant de chercher leur création.
    pub(crate) fn check_new_tasks(&mut self, cx: &mut Context<Self>) {
        if !self.preview.tasks_verified || self.preview.reading {
            return;
        }
        let Some(profile) = self.preview.profile.clone() else { return };
        let missing: Vec<_> = self.tasks.keys()
            .filter(|id| !self.preview.known.contains(*id) && !self.rt.starting.contains(*id)).cloned().collect();
        if missing.is_empty() {
            return;
        }
        // Même si la création reste muette, le dépôt du snapshot est déjà connu.
        let repos: Paths = missing.iter().filter_map(|id| self.tasks.get(id))
            .map(|task| PathBuf::from(&task.repo)).filter(|p| p.is_absolute()).collect();
        self.preview.reading = true;
        self.preview.observe_paths(profile.key("live"), repos.clone(), cx);
        let generation = self.rt.generation;
        let client = Self::client(cx);
        cx.spawn(async move |this, cx| {
            let mut paths = Paths::new();
            let reader = TaskReader { store: &this, generation, client: &client, profile: &profile };
            let mut confirmed = Vec::new();
            for id in &missing {
                if !reader.read_creation(id, &mut paths, cx).await {
                    break;
                }
                confirmed.push(id.clone());
            }
            let complete = confirmed.len() == missing.len();
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !client.same(&Self::client(cx)) || s.preview.profile.as_ref() != Some(&profile) {
                    return;
                }
                let preview = &mut s.preview;
                preview.reading = false;
                let key = profile.key("tasks");
                paths.retain(|p| p.is_absolute());
                let mut saved = preview.publish(preview.index.clone().as_deref(), key, paths, false, cx);
                if !repos.is_empty() {
                    saved &= preview.publish(preview.index.clone().as_deref(), profile.key("live"), repos, false, cx);
                }
                preview.tasks_verified &= complete && saved;
                preview.known.extend(confirmed);
                cx.notify();
            });
        }).detach();
    }

    /// Lecture distincte du cache de la page Confiance. Les deux chemins partagent
    /// le ticket : une réponse plus ancienne ne peut pas écraser une décision.
    pub(super) fn read_trust(&mut self, page: bool, loading: bool, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.rt.generation;
        let client = Self::client(cx);
        let profile = self.preview.profile.clone();
        let mut before = self.preview.index.clone();
        self.preview.trust_changing();
        self.preview.trusted_by = None;
        let done = self.preview.needs_trust_identity().then(|| {
            let (done, wait) = futures::channel::oneshot::channel();
            self.preview.trust_read = Some(wait);
            done
        });
        let ticket = self.preview.trust_ticket;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _done = done;
            let owner = match &profile {
                Some(p) => p.trust(&client).await,
                None => None,
            };
            let result = client.trusted_projects().await;
            // Une liste positive interdit déjà, même si le contrôle final ne répond
            // pas. En revanche, elle n'autorise encore aucune suppression.
            let key = owner.as_ref().map(|p| p.key("trust")).unwrap_or_else(|| "trust-unknown".into());
            let mut paths = Paths::new();
            if let Ok(projects) = &result {
                paths.extend(projects.iter().map(|p| PathBuf::from(&p.project)).filter(|p| p.is_absolute()));
                if let Some(source) = &owner && Path::new(&source.dir).is_absolute() {
                    paths.insert(source.dir.clone().into());
                }
                let _ = this.update(cx, |s, cx| {
                    if PreviewSettings::get(cx).is_some() && !paths.is_empty() {
                        if s.preview.publish(before.as_deref(), key.clone(), paths.clone(), false, cx) {
                            before = s.preview.index.clone();
                        }
                        cx.notify();
                    }
                });
            }
            let verified = match (&profile, &owner) {
                (Some(p), Some(source)) => p.trust(&client).await.as_ref() == Some(source) && p.current(&client).await,
                _ => false,
            };
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                if loading {
                    s.trust.loading = false;
                }
                if ticket != s.preview.trust_ticket || !client.same(&Self::client(cx)) {
                    cx.notify();
                    return;
                }
                if verified {
                    s.preview.trusted_by = owner.clone();
                }
                if let (Some(_), Ok(projects)) = (owner, &result) {
                    let complete = verified && projects.iter().all(|p| valid_path(&p.project, &client));
                    let saved = s.preview.publish(before.as_deref(), key, paths, complete, cx);
                    s.preview.trust_verified = complete && saved;
                    s.preview.trust_stale = !s.preview.trust_verified;
                }
                if page {
                    match result {
                        Ok(projects) => {
                            s.trust.projects = Some(projects);
                            s.trust.error = None;
                        }
                        Err(e) => s.trust.error = Some(e),
                    }
                }
                s.changed(cx);
            });
        })
    }

    pub(super) fn verify_preview(&mut self, rows: &[SessionListing],
        recent: Option<Vec<JournalEvent>>, listed: bool, checks: Vec<HarnessFuture<HarnessStatus>>, cx: &mut Context<Self>) -> Task<()>
    {
        let client = Self::client(cx);
        if PreviewSettings::get(cx).is_none() {
            return Task::ready(());
        }
        let repos: Paths = rows.iter().filter_map(|r| r.repo.as_ref()).filter(|r| !r.is_empty()).map(PathBuf::from).collect();
        let valid_tasks = self.tasks.values().all(|t| t.repo.is_empty() || valid_path(&t.repo, &client));
        let key = self.preview.sessions_key();
        let local: Paths = repos.iter().filter(|p| p.is_absolute()).cloned().collect();
        if !local.is_empty() && self.preview.publish(self.preview.sessions_before.clone().as_deref(), key, local, false, cx) {
            self.preview.sessions_before = self.preview.index.clone();
        }
        if !self.preview.index_read || !self.rt.connected_to.as_ref().is_some_and(|c| c.same(&client))
            || (client.is_real() && self.harness_methods.is_none())
        {
            self.preview.flush(cx);
            return Task::ready(());
        }
        let Some(profile) = self.preview.profile.clone() else { return Task::ready(()) };
        let trust = if self.harness_offers("harness_trusted_projects") {
            self.read_trust(false, false, cx)
        } else {
            // Le relais autonome n'a pas de Kernel. Le paquet local, lui, tente
            // toujours de le lancer : une liste vide peut signaler son échec.
            self.preview.trust_verified = profile.bash && !client.is_real();
            Task::ready(())
        };
        if !self.harness_offers("harness_journal") {
            self.preview.flush(cx);
            return trust;
        }
        let generation = self.rt.generation;
        let tasks: HashSet<_> = self.tasks.keys().cloned().chain(rows.iter().map(|r| r.task_id.clone())).collect();
        // Sur le service, la liste annoncée vient déjà d’être lue avant Ready.
        let durable = self.harness_methods.as_ref().is_some_and(|m| m.contains("harness_sessions"));
        cx.spawn(async move |this, cx| {
            let mut paths = Paths::new();
            let mut verified = !checks.is_empty();
            for check in checks {
                verified &= check.await.is_ok_and(|s| Profile::of(&s, &client).as_ref() == Some(&profile));
            }
            let complete = verified && valid_tasks && listed && repos.iter().all(|p| p.to_str().is_some_and(|r| valid_path(r, &client)))
                && match recent {
                    Some(events) => {
                        let reader = TaskReader { store: &this, generation, client: &client, profile: &profile };
                        inventory(&reader, events, durable, &tasks, &mut paths, cx).await
                    }
                    None => false,
                };
            let complete = complete && profile.current(&client).await;
            // Une confirmation peut arriver pendant les RPC. Attendre sa publication
            // avant de remplacer live et tasks, sans emprunter la révision d'une autre fenêtre.
            while let Ok(Some(wait)) = this.update(cx, |s, _| {
                if generation == s.rt.generation { s.preview.start_write.take() } else { None }
            }) {
                let _ = wait.await;
            }
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !client.same(&Self::client(cx)) || s.preview.profile.as_ref() != Some(&profile) {
                    return;
                }
                let preview = &mut s.preview;
                paths.retain(|p| p.is_absolute());
                paths.append(&mut preview.confirmed);
                let mut saved = preview.publish(preview.tasks_before.clone().as_deref(), profile.key("tasks"), paths, complete, cx);
                if complete {
                    saved &= preview.publish(preview.live_before.clone().as_deref(), profile.key("live"), preview.snapshot.clone(), true, cx);
                    // Une ancienne entrée v1 peut encore réunir les trois sources.
                    if durable && saved {
                        let local = repos.into_iter().filter(|p| p.is_absolute()).collect();
                        saved &= preview.publish(preview.sessions_before.clone().as_deref(), profile.key("sessions"), local, true, cx);
                    }
                }
                preview.tasks_verified = complete && saved;
                preview.tasks_before = None;
                preview.live_before = None;
                preview.sessions_before = None;
                if complete {
                    s.preview.known = tasks;
                }
                cx.notify();
            });
            trust.await;
        })
    }
}

/// Les créations des deux Kernel contiennent le dépôt et la copie, même sur place.
/// Ne pas prendre une chaîne trouvée dans une charge tronquée pour une preuve.
fn creation(client: &HarnessClient, event: &JournalEvent, paths: &mut Paths, bash: bool) -> bool {
    if event.kind != "task.created" || event.task_id.trim().is_empty() {
        return false;
    }
    let field = |key| event.payload.get(key).and_then(serde_json::Value::as_str);
    let Some(repo) = field("repo") else { return false };
    if event.payload.contains_key("truncated") {
        // Le Kernel peut préserver les trois champs entiers hors du texte coupé.
        // Ne pas accepter les extraits seuls, une projection partielle ou celle d'un autre hôte.
        let Some(copy) = field("worktree") else { return false };
        if bash || field("truncated").is_none()
            || event.payload.get("sessionPathsComplete").and_then(serde_json::Value::as_bool) != Some(true)
            || event.payload.get("inPlace").and_then(serde_json::Value::as_bool) != Some(repo == copy)
            || !local_folder_path(repo) || !local_folder_path(copy)
        {
            return false;
        }
    }
    if !repo.is_empty() {
        if !valid_path(repo, client) {
            return false;
        }
        paths.insert(repo.into());
    }
    match field("worktree") {
        Some(copy) if valid_path(copy, client) => {
            paths.insert(copy.into());
            true
        }
        None if !event.payload.contains_key("worktree") => event.payload.get("inPlace") == Some(&serde_json::Value::Bool(true)) && !repo.is_empty(),
        _ => false,
    }
}

/// Une copie a déjà livré son chemin dans task.created. Pour les deux
/// formes explicites sans copie de Bash, il reste à vérifier le dossier.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BashFolder<'a> {
    Scratch,
    Project(&'a str),
}

fn bash_folder(event: &JournalEvent) -> Option<BashFolder<'_>> {
    let payload = &event.payload;
    if event.kind != "task.created" || !is_task_id(&event.task_id)
        || payload.contains_key("truncated") || payload.get("worktree") != Some(&serde_json::Value::Null)
    {
        return None;
    }
    match (payload.get("repo")?.as_str()?, payload.get("inPlace")?.as_bool()?) {
        ("", false) => Some(BashFolder::Scratch),
        (repo, true) if local_folder_path(repo) && payload.get("base")?.is_null() => Some(BashFolder::Project(repo)),
        _ => None,
    }
}

/// Bash connaît la session, mais son dossier n'est plus celui de sa création : déplacé, remplacé ou
/// supprimé (`orcharness/bash/src/daemon/files.rs`, `CHANGED`).
const FOLDER_CHANGED: &str = "The Bash session folder changed. Reload the session.";

struct TaskReader<'a> {
    store: &'a WeakEntity<AgentsStore>,
    generation: u64,
    client: &'a HarnessClient,
    profile: &'a Profile,
}

impl TaskReader<'_> {
    // Mémoriser les restrictions avant d'attendre l'identité, même si le
    // changement de profil annule la tâche pendant ce dernier appel.
    fn observe(&self, events: &[JournalEvent], cx: &mut AsyncApp) -> bool {
        self.store.update(cx, |s, cx| {
            let current = self.generation == s.rt.generation && self.client.same(&AgentsStore::client(cx))
                && s.preview.profile.as_ref() == Some(self.profile);
            if !events.is_empty() {
                s.preview.journal_page(self.profile.key("tasks"), events, current, cx);
            }
            current
        }).unwrap_or(false)
    }

    async fn creation(&self, event: &JournalEvent, paths: &mut Paths, cx: &mut AsyncApp) -> bool {
        if creation(self.client, event, paths, self.profile.bash) {
            return true;
        }
        let Some(location) = bash_folder(event) else { return false };
        if !self.profile.bash || !self.observe(&[], cx) {
            return false;
        }
        let supported = self.store.read_with(cx, |s, _| {
            s.harness_announces("harness_session_folder") && match location {
                BashFolder::Scratch => true,
                BashFolder::Project(_) => self.profile.rpc == Some(4) && s.service_link.is_none()
                    && s.session_protocols.verified_session_folder_protocol == Some(1)
                    && s.harness_launch.as_ref().is_some_and(|l| l.bash && l.kind == crate::harness::core::HarnessKind::Bash),
            }
        });
        if !supported.unwrap_or(false) {
            return false;
        }
        let timeout = cx.background_executor().timer(Duration::from_millis(CREATED_WAIT_MS));
        let verify = async {
            let folder = match location {
                BashFolder::Scratch => {
                    let Ok(folder) = self.client.session_folder(TaskCall::new(&event.task_id)).await else { return false };
                    folder
                }
                BashFolder::Project(repo) => {
                    let proof = serde_json::json!({ "taskId": event.task_id, "verified": true });
                    // Le refus se compare tel que Bash l'écrit, avant sa traduction.
                    let reply = match self.client.call("harness_session_folder", proof).await {
                        Ok(reply) => serde_json::from_value::<crate::harness::VerifiedSessionFolder>(reply).ok(),
                        Err(why) if why == FOLDER_CHANGED => {
                            // Un projet déplacé ne coupe pas les autres. Son chemin d'origine reste
                            // interdit, si c'est bien celui que Bash garde pour cette session.
                            let kept = self.client.session_folder(TaskCall::new(&event.task_id)).await;
                            if kept.as_deref() != Ok(repo) {
                                return false;
                            }
                            return self.keep_folder(repo.into(), paths, cx).await;
                        }
                        Err(_) => None,
                    };
                    let Some(reply) = reply else { return false };
                    if !matches_creation(&event.task_id, repo, event, &reply) {
                        return false;
                    }
                    reply.folder
                }
            };
            self.keep_folder(folder, paths, cx).await
        };
        matches!(futures::future::select(Box::pin(verify), timeout).await, futures::future::Either::Left((true, _)))
    }

    /// Interdit `folder` au moteur, et l'enregistre. `false` : chemin illisible, ou profil changé.
    async fn keep_folder(&self, folder: String, paths: &mut Paths, cx: &mut AsyncApp) -> bool {
        if !Path::new(&folder).is_absolute() || !valid_path(&folder, self.client) {
            return false;
        }
        let folder = PathBuf::from(folder);
        paths.insert(folder.clone());
        let _ = self.store.update(cx, |s, cx| {
            let current = self.generation == s.rt.generation && self.client.same(&AgentsStore::client(cx))
                && s.preview.profile.as_ref() == Some(self.profile);
            s.preview.journal_paths(self.profile.key("tasks"), [folder].into(), current, cx);
        });
        self.observe(&[], cx) && self.profile.current(self.client).await
    }

    /// Une échéance par création, pauses et RPC comprises. Seule une réponse
    /// vide du même profil peut correspondre à un démarrage encore en cours.
    async fn read_creation(&self, id: &str, paths: &mut Paths, cx: &mut AsyncApp) -> bool {
        let executor = cx.background_executor().clone();
        let wait = Duration::from_millis(CREATED_WAIT_MS);
        let deadline = executor.now() + wait;
        let check = async {
            let mut pauses = CREATED_RETRY_MS.into_iter();
            loop {
                if executor.now() >= deadline || !self.observe(&[], cx) {
                    return false;
                }
                let Ok(events) = self.client.journal(JournalCall {
                    task_id: Some(id.to_string()), kind: Some("task.created".into()), limit: 1, ..Default::default()
                }).await else { return false };
                if !self.observe(&events, cx) || !self.profile.current(self.client).await || executor.now() >= deadline {
                    return false;
                }
                if !events.is_empty() {
                    return matches!(events.as_slice(), [event] if event.task_id == id && self.creation(event, paths, cx).await);
                }
                let Some(ms) = pauses.next() else { return false };
                executor.timer(Duration::from_millis(ms)).await;
            }
        };
        matches!(futures::future::select(Box::pin(check), executor.timer(wait)).await, futures::future::Either::Left((true, _)))
    }
}

async fn inventory(reader: &TaskReader<'_>, mut events: Vec<JournalEvent>, durable: bool,
    tasks: &HashSet<String>, paths: &mut Paths, cx: &mut AsyncApp) -> bool
{
    let (client, profile) = (reader.client, reader.profile);
    if events.len() > 500 || events.windows(2).any(|p| p[0].seq < p[1].seq) {
        return false;
    }
    // Sans liste durable, sonder aussi les pages courtes. Bash peut répéter un seq.
    if !durable {
        use crate::settings::journal::{cursor_of, merge_older};
        while let Some(cursor) = cursor_of(&events) {
            if events.len() > 100_000 {
                return false;
            }
            let Some(before) = cursor.seq.checked_add(i64::from(profile.bash)) else { return false };
            let Ok(page) = client.journal(JournalCall {
                kind: Some("task.created".into()), before_seq: Some(before), limit: 500, ..Default::default()
            }).await else { return false };
            if !reader.observe(&page, cx) || page.len() > 500 || !profile.current(client).await {
                return false;
            }
            if page.is_empty() {
                break;
            }
            if page.iter().any(|e| e.seq >= before) || page.windows(2).any(|p| p[0].seq < p[1].seq) {
                return false;
            }
            let short = page.len() < 500;
            if merge_older(&mut events, page, cursor) == 0 {
                if !profile.bash || !short { return false; }
                break;
            }
        }
    }
    let mut seen = HashSet::new();
    for event in &events {
        if !seen.insert(&event.task_id) || !reader.creation(event, paths, cx).await {
            return false;
        }
    }
    for id in tasks {
        if id.trim().is_empty() || (!seen.contains(id) && !reader.read_creation(id, paths, cx).await) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests;
