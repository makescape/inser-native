//! Une référence GitHub ponctuelle. L'autorisation reste sur la tâche source.
//! Les projets, titres et contenus de l'autre profil ne rejoignent jamais le Board.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use inser_core::backend::tickets::{GithubIdentity, TicketPage};
use inser_core::harness::{HarnessKind, HarnessState};
use serde::de::IgnoredAny;

use super::*;
use crate::compose::excerpts::digest;
use crate::harness::{core::launched_harness, current_harness_client};
use crate::persist::storage;
use crate::store::HarnessLink;

const DAY: i64 = 24 * 60 * 60 * 1000;
const FRESH: i64 = 5 * 60 * 1000;
const MAX_FILE: u64 = 8 * 1024 * 1024;

fn recent(now: i64, since: i64, limit: i64) -> bool {
    since > 0 && now >= since && now - since < limit
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lookup {
    issue: String,
    project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<Grant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Grant {
    at: i64,
    // Au premier démarrage de l'autre hôte, son dossier peut ne pas encore exister.
    target: Option<String>,
    scope: String,
}

impl TicketFolder {
    fn stamp(&self) -> Option<String> {
        let born = self.created?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        #[cfg(unix)]
        let file = self.object;
        #[cfg(not(unix))]
        let file = ();
        Some(digest(&serde_json::to_string(&(self.canonical.to_str()?, file, born)).ok()?))
    }
}

impl TicketRead {
    pub fn bind_github(&mut self, page: &TicketPage) {
        self.github.clone_from(&page.github);
    }

    fn lookup(&self, ticket: &TicketSnapshot, now: i64) -> Option<Lookup> {
        let GithubIdentity { viewer, issue } = *self.github.get(&ticket.reference)?;
        let r = &ticket.reference;
        if viewer == 0 || issue == 0 || ticket.state != "open" || !recent(now, ticket.observed_at_ms, FRESH)
            || &TicketRef::github(&r.org, &r.scope, r.number)? != r
        {
            return None;
        }
        Some(Lookup {
            issue: digest(&format!("github.com/{viewer}/{issue}/{}", r.key())),
            project: self.folder.as_ref()?.stamp()?,
            grant: None,
        })
    }

    pub(crate) fn bind_task(&self, task: &mut BacklogTask, ticket: &TicketSnapshot, now: i64) {
        if let Origin::Ticket(origin) = &mut task.origin {
            origin.lookup = self.lookup(ticket, now);
        }
    }

    pub fn can_check(&self, ticket: &TicketSnapshot) -> bool {
        self.github.contains_key(&ticket.reference) && self.folder.is_some()
    }
}

impl BacklogTask {
    /// None pour les anciennes tâches et les autres fournisseurs.
    pub fn ticket_access(&self, now: i64) -> Option<bool> {
        let lookup = self.ticket()?.lookup.as_ref()?;
        Some(lookup.grant.as_ref().is_some_and(|g| recent(now, g.at, DAY)))
    }
}

fn other(kind: HarnessKind) -> HarnessKind {
    match kind {
        HarnessKind::Kernel => HarnessKind::Bash,
        HarnessKind::Bash => HarnessKind::Kernel,
    }
}

/// Le lien actif, saisi au rendu et revérifié au clic puis au retour.
#[derive(Clone)]
pub struct TicketHost {
    kind: HarnessKind,
    dir: String,
    generation: u64,
    epoch: u64,
    harness: Arc<HarnessState>,
}

impl TicketHost {
    pub fn current(store: &AgentsStore, cx: &App) -> Option<Self> {
        let launch = store.harness_launch.as_ref()?;
        let client = current_harness_client(cx)?;
        let core = &cx.try_global::<inser_ui::core::CoreHandle>()?.0;
        if !cfg!(unix) || !store.connected || store.link != HarnessLink::Ready || store.switching_harness()
            || store.service_link.is_some() || store.read_only_service().is_some()
            || !client.is_real() || !store.same_session_source(&client) || !launch.bash
            || store.is_bash() != (launch.kind == HarnessKind::Bash) || launched_harness(core).as_ref() != Some(launch)
        {
            return None;
        }
        Some(Self {
            kind: launch.kind, dir: store.connected_profile()?.into(),
            generation: store.connection_generation(), epoch: store.epoch,
            harness: core.harness.clone(),
        })
    }

    pub fn other_name(&self) -> &'static str {
        other(self.kind).name()
    }

    pub fn valid(&self, store: &AgentsStore, cx: &App) -> bool {
        Self::current(store, cx).is_some_and(|h| h.kind == self.kind && h.dir == self.dir
            && h.generation == self.generation && h.epoch == self.epoch && Arc::ptr_eq(&self.harness, &h.harness))
    }

    /// Vérifier seulement la ligne de la page autorisée, à la demande. Aucune
    /// relecture en ligne, même si les droits de la page ont expiré.
    pub fn check(&self, read: &TicketRead, ticket: &TicketSnapshot, cx: &App) -> Task<Option<TicketMatch>> {
        let Some(store) = AgentsStore::try_global(cx) else { return Task::ready(None) };
        let Some(backlog) = BacklogStore::try_global(cx) else { return Task::ready(None) };
        let b = backlog.read(cx);
        if !self.valid(store.read(cx), cx) || !read.current(store.read(cx), b)
            || b.cache.get(&ticket.account, &ticket.reference) != Some(ticket)
        {
            return Task::ready(None);
        }
        let Some(wanted) = read.lookup(ticket, crate::now_ms()) else { return Task::ready(None) };
        let (host, storage, project) = (self.clone(), storage(cx), read.project.clone());
        let (reference, observed) = (ticket.reference.clone(), ticket.observed_at_ms);
        cx.background_executor().spawn(async move {
            let source = host.source(false)?;
            let mut found = source.check(&storage, &project, &reference, &wanted, crate::now_ms())?;
            found.until_ms = found.until_ms.min(observed.checked_add(FRESH)?);
            (crate::now_ms() < found.until_ms && host.source(false)? == source).then_some(found)
        })
    }

    // Depuis un worker seulement. Le premier lancement de Bash peut encore être à venir.
    fn source(&self, granting: bool) -> Option<Source> {
        let (kernel, bash) = self.harness.ticket_profiles()?;
        Source::resolve(self.kind, Path::new(&self.dir), &kernel, &bash, granting)
    }
}

#[derive(PartialEq, Eq)]
struct Source {
    kind: HarnessKind,
    root: TicketFolder,
    target: PathBuf,
    target_id: Option<String>,
}

impl Source {
    fn resolve(kind: HarnessKind, dir: &Path, kernel: &Path, bash: &Path, granting: bool) -> Option<Self> {
        let (active, peer) = match kind {
            HarnessKind::Kernel => (kernel, bash),
            HarnessKind::Bash => (bash, kernel),
        };
        let here = TicketFolder::identify(active.to_str()?)?;
        if here.canonical != dir {
            return None;
        }
        let (kind, root, target, target_id) = if granting {
            match peer.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let path = peer.parent()?.canonicalize().ok()?.join(peer.file_name()?);
                    (kind, here, path, None)
                }
                _ => {
                    let there = TicketFolder::identify(peer.to_str()?)?;
                    let stamp = there.stamp()?;
                    (kind, here, there.canonical, Some(stamp))
                }
            }
        } else {
            let stamp = here.stamp()?;
            (other(kind), TicketFolder::identify(peer.to_str()?)?, here.canonical, Some(stamp))
        };
        (root.canonical != target).then_some(Source { kind, root, target, target_id })
    }

    fn profile(&self) -> Option<String> {
        Some(format!("{}-{}", self.kind.name().to_ascii_lowercase(), digest(self.root.canonical.to_str()?)))
    }

    fn grant(&self, lookup: &Lookup, id: &str, created: i64, at: i64, target: Option<String>) -> Option<Grant> {
        let bound = (&lookup.issue, &lookup.project, id, created, at, self.kind, self.root.stamp()?, self.target.to_str()?, &target);
        let scope = digest(&serde_json::to_string(&bound).ok()?);
        Some(Grant { at, scope, target })
    }
}

impl BacklogTask {
    fn set_access(&mut self, source: Option<&Source>, now: i64) -> Option<()> {
        if self.status != Status::Open || state_of(self, false) != BacklogState::Open {
            return None;
        }
        let Origin::Ticket(origin) = &mut self.origin else { return None };
        let proof = origin.lookup.as_mut()?;
        proof.grant = if let Some(source) = source {
            if TicketFolder::identify(&self.project)?.stamp()? != proof.project {
                return None;
            }
            Some(source.grant(proof, &self.id, self.created_ms, now, source.target_id.clone())?)
        } else {
            // Le retrait doit rester possible même si le projet a été déplacé.
            None
        };
        self.updated_ms = now;
        Some(())
    }
}

impl AgentsStore {
    /// Le verrou du profil reste acquis de la relecture jusqu'à la publication
    /// locale, avec un contrôle du lien avant de valider l'écriture.
    pub fn set_ticket_access(
        &mut self, host: TicketHost, task: BacklogTask, allow: bool, cx: &mut Context<Self>,
    ) -> Task<bool> {
        let backlog = BacklogStore::global(cx);
        let profile = self.draft_profile();
        let b = backlog.read(cx);
        if !host.valid(self, cx) || b.profile() != Some(&profile) || b.task(&task.id) != Some(&task)
            || b.state_of(&task.id) != Some(BacklogState::Open) || task.ticket_access(crate::now_ms()) != Some(!allow)
        {
            return Task::ready(false);
        }
        let storage = storage(cx);
        let id = task.id.clone();
        let active = host.clone();
        let prepare = cx.background_executor().spawn(async move {
            let guard = storage.guard(&backlog_key(&profile)).ok()?;
            let mut file = read_backlog(&storage, &profile).ok()?;
            let saved = file.task_mut(&task.id).ok()?;
            if saved != &task {
                return None;
            }
            let source = if allow { Some(active.source(true)?) } else { None };
            saved.set_access(source.as_ref(), crate::now_ms())?;
            Some((storage, profile, file, guard))
        });
        cx.spawn(async move |this, cx| {
            let Some((storage, profile, file, guard)) = prepare.await else { return false };
            let ready = this.update(cx, |s, cx| {
                host.valid(s, cx) && backlog.read(cx).state_of(&id) == Some(BacklogState::Open)
            }).unwrap_or(false);
            if !ready {
                return false;
            }
            let written = cx.background_executor().spawn(async move {
                write_backlog(&storage, &profile, &file).ok()?;
                Some((profile, file, guard))
            }).await;
            let Some((profile, file, guard)) = written else { return false };
            let published = this.update(cx, |s, cx| {
                if !host.valid(s, cx) || backlog.read(cx).profile() != Some(&profile) {
                    return false;
                }
                backlog.update(cx, |b, cx| {
                    b.loaded(&profile, file);
                    cx.notify();
                });
                true
            }).unwrap_or(false);
            drop(guard);
            published
        })
    }
}

/// La seule information qui revient de l'autre profil.
#[derive(Clone, Copy)]
pub struct TicketMatch {
    pub host: &'static str,
    pub until_ms: i64,
}

// Ignorer les titres, descriptions, comptes, conversations et échéances dès le décodage.
#[derive(Deserialize)]
struct Index {
    version: u32,
    tasks: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    created_ms: i64,
    status: Status,
    project: String,
    session: Option<IgnoredAny>,
    delegation: Option<Intent>,
    origin: RowOrigin,
}

#[derive(Deserialize)]
struct Intent {
    phase: Phase,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum RowOrigin {
    Local,
    Ticket { version: u32, reference: TicketRef, lookup: Option<Lookup> },
}

impl Source {
    fn check(&self, storage: &Storage, project: &str, reference: &TicketRef, wanted: &Lookup, now: i64) -> Option<TicketMatch> {
        let path = storage.key_path(&backlog_key(&self.profile()?))?;
        let before = revision(&path)?;
        let text = inser_core::backend::preview::launch::read_private(&path, MAX_FILE).ok()??;
        let index: Index = serde_json::from_str(&text).ok()?;
        if index.version != BACKLOG_VERSION || TicketFolder::identify(project)?.stamp()? != wanted.project {
            return None;
        }
        let mut ids = HashSet::new();
        let mut found = None;
        for row in &index.tasks {
            if row.id.is_empty() || !ids.insert(&row.id) {
                return None;
            }
            let RowOrigin::Ticket { version, reference: r, lookup } = &row.origin else { continue };
            if *version != ORIGIN_VERSION {
                return None;
            }
            let Some(proof) = lookup else { continue };
            let Some(grant) = &proof.grant else { continue };
            if row.status != Status::Open || row.session.is_some() || row.project != project
                || row.delegation.as_ref().is_some_and(|d| matches!(d.phase, Phase::Dispatched | Phase::Uncertain))
                || !r.same(reference) || proof.issue != wanted.issue || proof.project != wanted.project
                || !recent(now, grant.at, DAY) || (grant.target.is_some() && grant.target != self.target_id)
                || grant != &self.grant(proof, &row.id, row.created_ms, grant.at, grant.target.clone())?
            {
                continue;
            }
            found = Some(TicketMatch { host: self.kind.name(), until_ms: grant.at.checked_add(DAY)? });
        }
        found.filter(|_| revision(&path) == Some(before))
    }
}

// Une modification, notamment une révocation par une autre fenêtre, remplace
// le fichier par renommage. Ne pas publier la réponse de l'ancienne version.
#[cfg(unix)]
fn revision(path: &Path) -> Option<(u64, u64, std::time::SystemTime)> {
    use std::os::unix::fs::MetadataExt as _;
    let m = path.symlink_metadata().ok()?;
    if !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 || m.len() > MAX_FILE {
        return None;
    }
    Some((m.dev(), m.ino(), m.modified().ok()?))
}

#[cfg(not(unix))]
fn revision(_: &Path) -> Option<()> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    struct Pair {
        _dir: tempfile::TempDir,
        store: Storage,
        source: Source,
        read: TicketRead,
        ticket: TicketSnapshot,
        task: BacklogTask,
    }

    impl Pair {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            for name in ["kernel", "bash", "api", "client"] {
                std::fs::create_dir(root.join(name)).unwrap();
            }
            let kernel = root.join("kernel");
            let source = Source::resolve(HarnessKind::Kernel, &kernel, &kernel, &root.join("bash"), true).unwrap();
            let project = root.join("api").to_str().unwrap().to_string();
            let ticket = TicketSnapshot {
                reference: TicketRef::github("acme", "api", 12).unwrap(),
                account: "compte-prive".into(), title: "titre-prive".into(), body: "corps-prive".into(),
                state: "open".into(), revision: "r1".into(), observed_at_ms: NOW,
                url: "https://github.com/acme/api/issues/12".into(), updated_at: String::new(),
            };
            let read = TicketRead {
                profile: source.profile().unwrap(), project: project.clone(), generation: 1, epoch: 1, serial: 1,
                folder: TicketFolder::identify(&project),
                github: [(ticket.reference.clone(), GithubIdentity { viewer: 32, issue: 77 })].into(),
            };
            let mut task = BacklogTask::from_ticket(&project, &ticket, NOW);
            assert!(task.ticket_access(NOW).is_none());
            read.bind_task(&mut task, &ticket, NOW);
            Self { _dir: dir, store: Storage::dir(root.join("agents")), source, read, ticket, task }
        }

        fn save(&self) {
            let file = BacklogFile { tasks: vec![self.task.clone()], ..BacklogFile::default() };
            write_backlog(&self.store, &self.read.profile, &file).unwrap();
        }

        fn check(&self, now: i64) -> Option<TicketMatch> {
            // Une nouvelle lecture du côté destinataire est requise dans chaque cas.
            let mut ticket = self.ticket.clone();
            ticket.observed_at_ms = now;
            let wanted = self.read.lookup(&ticket, now)?;
            self.source.check(&self.store, self.read.project(), &ticket.reference, &wanted, now)
        }
    }

    #[test]
    fn dev_ins_294_deux_sens_premier_demarrage_et_remplacement_de_la_destination() {
        for kind in [HarnessKind::Kernel, HarnessKind::Bash] {
            let mut pair = Pair::new();
            let root = pair.source.target.parent().unwrap().to_path_buf();
            let (kernel, bash) = (root.join("kernel"), root.join("bash"));
            let (here, there) = if kind == HarnessKind::Kernel { (&kernel, &bash) } else { (&bash, &kernel) };
            assert!(Source::resolve(kind, there, &kernel, &bash, true).is_none());
            assert!(Source::resolve(kind, here, here, here, true).is_none());
            std::fs::remove_dir(there).unwrap();
            pair.source = Source::resolve(kind, here, &kernel, &bash, true).unwrap();
            pair.read.profile = pair.source.profile().unwrap();
            pair.task.set_access(Some(&pair.source), NOW).unwrap();
            pair.save();
            assert!(!there.exists());
            std::fs::create_dir(there).unwrap();
            pair.source = Source::resolve(other(kind), there, &kernel, &bash, false).unwrap();
            assert_eq!(pair.check(NOW).unwrap().host, kind.name());
            pair.task.set_access(Some(&pair.source), NOW + 1).unwrap();
            pair.save();
            assert!(pair.check(NOW + 1).is_some());
            std::fs::rename(there, root.join("ancien")).unwrap();
            std::fs::create_dir(there).unwrap();
            pair.source = Source::resolve(other(kind), there, &kernel, &bash, false).unwrap();
            assert!(pair.check(NOW + 2).is_none());
        }
    }

    #[test]
    fn dev_ins_294_relecture_apres_relance_expiration_retrait_et_fermeture() {
        let mut pair = Pair::new();
        pair.save();
        assert!(pair.check(NOW).is_none());
        pair.task.set_access(Some(&pair.source), NOW).unwrap();
        pair.save();
        let file = read_backlog(&pair.store, &pair.read.profile).unwrap();
        let proof = file.tasks[0].ticket().unwrap().lookup.as_ref().unwrap();
        let saved = serde_json::to_string(proof).unwrap();
        assert!(!saved.contains("prive") && !saved.contains("acme") && !saved.contains(pair.read.project()));
        assert_eq!(pair.check(NOW).unwrap().host, "Kernel");
        assert_eq!(pair.check(NOW + DAY - 1).unwrap().until_ms, NOW + DAY);
        assert!(pair.check(NOW - 1).is_none() && pair.check(NOW + DAY).is_none());
        pair.task.set_access(None, NOW + 2).unwrap();
        pair.save();
        assert!(pair.check(NOW + 3).is_none());
        pair.task.set_access(Some(&pair.source), NOW + 4).unwrap();
        for state in [Status::Closed, Status::Done, Status::Delegated] {
            pair.task.status = state;
            pair.save();
            assert!(pair.check(NOW + 5).is_none());
        }
    }

    #[test]
    fn dev_ins_294_source_absente_inconnue_liee_ou_non_autorisee_reste_neutre() {
        let mut pair = Pair::new();
        pair.task.set_access(Some(&pair.source), NOW).unwrap();
        pair.save();
        let path = pair.store.key_path(&backlog_key(&pair.read.profile)).unwrap();
        assert!(pair.check(NOW).is_some());
        let old = path.with_extension("ancienne");
        std::fs::rename(&path, &old).unwrap();
        assert!(pair.check(NOW).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&old, &path).unwrap();
            assert!(pair.check(NOW).is_none());
            std::fs::remove_file(&path).unwrap();
        }
        pair.save();
        pair.task.id.push('x');
        pair.save();
        assert!(pair.check(NOW).is_none(), "autorisation recopiée vers une autre tâche");
        std::fs::write(&path, "{").unwrap();
        assert!(pair.check(NOW).is_none());
        pair.store.set_private_durable(&backlog_key(&pair.read.profile),
            &BacklogFile { tasks: vec![pair.task.clone()], version: BACKLOG_VERSION + 1 }).unwrap();
        assert!(pair.check(NOW).is_none());
    }

    #[test]
    fn dev_ins_294_refuse_autres_numeros_compte_depot_projets_et_profils() {
        let mut pair = Pair::new();
        pair.task.set_access(Some(&pair.source), NOW).unwrap();
        pair.save();
        assert!(pair.read.lookup(&pair.ticket, NOW + FRESH).is_none());
        let original = pair.ticket.reference.clone();
        let ids = pair.read.github[&original];
        for identity in [GithubIdentity { viewer: 99, ..ids }, GithubIdentity { issue: 99, ..ids }] {
            pair.read.github.insert(original.clone(), identity);
            assert!(pair.check(NOW).is_none());
        }
        for (org, project, number) in [("acme", "client", 12), ("other", "api", 12), ("acme", "api", 99)] {
            pair.ticket.reference = TicketRef::github(org, project, number).unwrap();
            pair.read.github.insert(pair.ticket.reference.clone(), ids);
            assert!(pair.check(NOW).is_none());
        }
        pair.ticket.reference = original.clone();
        pair.read.github.insert(original, ids);
        let root = pair.source.target.parent().unwrap().to_path_buf();
        pair.source.target = root.join("client");
        assert!(pair.check(NOW).is_none());
        pair.source.target = root.join("bash");
        assert!(pair.check(NOW).is_some());
        for name in ["api", "kernel"] {
            let path = root.join(name);
            let old = root.join("ancien");
            std::fs::rename(&path, &old).unwrap();
            std::fs::create_dir(&path).unwrap();
            pair.source.root = TicketFolder::identify(root.join("kernel").to_str().unwrap()).unwrap();
            assert!(pair.check(NOW).is_none());
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&old, &path).unwrap();
        }
    }
}
