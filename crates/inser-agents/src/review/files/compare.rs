//! Portée du diff de revue (US09, FR-009) : session (`harness_changes`, comme avant), dernier tour ou
//! un tour choisi, modifications locales, branche ou commit. La présentation est une préférence
//! ([`crate::review::diff_view`]).
//!
//! Sous Bash, les relevés en mémoire viennent du démon qui a observé le tour.
//! Les points d'un tour Kernel viennent du journal (`checkpoint.created`) de la session ; la
//! comparaison elle-même passe par une [`CompareSource`] qui résout les bornes dans le dossier
//! de la session, avec le backend qui le possède, hors du fil graphique. Sans source déclarée,
//! ou sans point prouvé, la portée est indisponible avec son motif : rien n'est deviné.
//!
//! Chaque demande ouvre une génération ([`Generations`]) : une réponse plus ancienne est
//! écartée, même si elle porte le même chemin, ainsi qu'une réponse d'un autre dossier. Quand le
//! dossier a changé, [`DiffCompare::follow`] relit la portée affichée, une fois à la fois, sans retirer
//! ce qu'elle montre.
//!
//! Store : [`DiffCompare`] (global) ; événement [`DiffCompareEvent`].

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use inser_core::git::compare::{Bound, Comparison, Generations, LocalSummary, Refs, Scope};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use crate::harness::{Changes, JournalCall, JournalEvent, harness_client};
use crate::review::code_lines::DiffFile;
use crate::review::folder::SessionCheckout;
use crate::store::AgentsStore;

mod location;
mod measurements;

/// La portée choisie.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum DiffScope {
    /// Base de session → dernier point (`harness_changes`).
    #[default]
    Session,
    /// Point avant → point après le dernier tour terminé.
    LastTurn,
    /// Point avant → point après ce tour.
    Turn(i64),
    /// Indexé, modifié et non suivi, séparément.
    Local,
    /// Ancêtre commun avec la branche → dossier courant, fichiers non suivis compris.
    BranchFolder(String),
    /// Ancêtre commun avec la branche → dernier point de la session ou HEAD.
    Branch(String),
    /// Premier parent → commit, ou arbre vide → commit initial.
    SingleCommit(String),
    /// Commit → dernier point de la session ou HEAD.
    Commit(String),
}

/// Le nom complet reste la clé de la portée, notamment dans les remarques.
pub fn branch_label(reference: &str) -> String {
    if let Some(name) = reference.strip_prefix("refs/remotes/") {
        tr_format!("{} · Remote", "{} · Distante", name)
    } else {
        reference.strip_prefix("refs/heads/").unwrap_or(reference).to_owned()
    }
}

impl DiffScope {
    pub fn label(&self) -> String {
        match self {
            DiffScope::Session => tr("Session", "Session").into(),
            DiffScope::LastTurn => tr("Latest turn", "Dernier tour").into(),
            DiffScope::Turn(n) => tr_format!("Turn {}", "Tour {}", n),
            DiffScope::Local => tr("Uncommitted", "Non commité").into(),
            DiffScope::BranchFolder(b) => tr_format!("Changes vs {}", "Changements vs {}", branch_label(b)),
            DiffScope::Branch(b) => tr_format!("History vs {}", "Historique vs {}", branch_label(b)),
            DiffScope::SingleCommit(c) => tr_format!("Single commit {}", "Commit seul {}", short(c)),
            DiffScope::Commit(c) => tr_format!("Since commit {}", "Depuis le commit {}", short(c)),
        }
    }

    /// La branche de référence a son propre bouton à côté. « Depuis » distingue
    /// le début d’un intervalle de la lecture du seul commit sélectionné.
    pub fn short_label(&self) -> String {
        match self {
            DiffScope::BranchFolder(_) => tr("Changes", "Changements").into(),
            DiffScope::Branch(_) => tr("History", "Historique").into(),
            DiffScope::SingleCommit(c) => tr_format!("Commit {}", "Commit {}", c.chars().take(7).collect::<String>()),
            DiffScope::Commit(c) => tr_format!("Since {}", "Depuis {}", c.chars().take(7).collect::<String>()),
            _ => self.label(),
        }
    }

    /// Même demande pour l’affichage et la relecture d’une remarque.
    /// Seules les deux portées historiques se terminent au point de session.
    fn project(&self, checkpoint: Option<&str>) -> Option<Scope> {
        Some(match self {
            Self::Local => Scope::Local,
            Self::BranchFolder(reference) => Scope::BranchFolder { reference: reference.clone() },
            Self::Branch(reference) => Scope::Branch { reference: reference.clone(), head: head_of(checkpoint) },
            Self::SingleCommit(id) => Scope::SingleCommit { id: id.clone() },
            Self::Commit(commit) => Scope::Commits { base: commit.clone(), head: head_of(checkpoint) },
            Self::Session | Self::LastTurn | Self::Turn(_) => return None,
        })
    }
}

/// La présentation : les deux consomment les mêmes lignes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Layout {
    #[default]
    Unified,
    Split,
}

/// Un identifiant de commit plausible (7 à 64 chiffres hexadécimaux).
pub fn is_commit_id(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn short(oid: &str) -> &str {
    let end = oid.char_indices().nth(10).map_or(oid.len(), |(i, _)| i);
    &oid[..end]
}

/// Les points d'un tour, ou pourquoi ils ne sont pas prouvés.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnPoints {
    Ready { turn: i64, before: String, after: String },
    Unavailable(String),
}

/// Le dernier tour qui a un point (`checkpoint.created`, le plus récent par `seq`) et le point
/// du tour précédent, ou la base de la session pour le premier tour.
pub fn last_turn_points(events: &[JournalEvent], base: &str) -> TurnPoints {
    // Un dernier point malformé ou une restauration ne désignent pas implicitement
    // le tour précédent. L'utilisateur doit d'abord pouvoir relire la nouvelle tête.
    let latest = events.iter().filter(|e| e.kind == "checkpoint.created").max_by_key(|e| e.seq);
    if latest.is_some_and(|e| e.turn.is_none_or(|t| t <= 0) || !e.payload.get("commit").and_then(Value::as_str).is_some_and(is_commit_id)) {
        return TurnPoints::Unavailable(tr("The latest checkpoint has no valid turn and revision.",
            "Le dernier point ne désigne pas un tour et une révision valides.").into());
    }
    let points = valid_points(events);
    let Some(&last) = points.iter().max_by_key(|p| p.0) else {
        return TurnPoints::Unavailable(tr("No finished turn has a recorded point yet.", "Aucun tour terminé n'a encore de point enregistré.").into());
    };
    points_around(&points, last, base)
}

/// Les points du tour `turn` : son point le plus récent et celui du tour précédent.
pub fn turn_points(events: &[JournalEvent], base: &str, turn: i64) -> TurnPoints {
    let points = valid_points(events);
    match points.iter().filter(|p| p.1 == turn).max_by_key(|p| p.0) {
        Some(&point) => points_around(&points, point, base),
        None => TurnPoints::Unavailable(tr_format!("Turn {} has no recorded point.", "Le tour {} n'a pas de point enregistré.", turn)),
    }
}

/// `(seq, tour, commit)` des points lisibles.
fn valid_points(events: &[JournalEvent]) -> Vec<(i64, i64, &str)> {
    events
        .iter()
        .filter(|e| e.kind == "checkpoint.created")
        .filter_map(|e| {
            let turn = e.turn.filter(|t| *t > 0)?;
            let commit = e.payload.get("commit").and_then(Value::as_str).filter(|c| is_commit_id(c))?;
            Some((e.seq, turn, commit))
        })
        .collect()
}

fn points_around(points: &[(i64, i64, &str)], (seq, turn, after): (i64, i64, &str), base: &str) -> TurnPoints {
    let before = if turn == 1 {
        is_commit_id(base).then_some(base)
    } else {
        points.iter().filter(|p| p.1 == turn - 1 && p.0 < seq).max_by_key(|p| p.0).map(|p| p.2)
    };
    match before {
        Some(before) => TurnPoints::Ready { turn, before: before.into(), after: after.into() },
        None => TurnPoints::Unavailable(tr_format!("The point before turn {} is unknown.", "Le point avant le tour {} est inconnu.", turn)),
    }
}

/// Les bornes de la portée Session, lues dans `harness_changes`.
pub fn session_bounds(data: &Changes) -> Result<(Bound, Bound), String> {
    if !is_commit_id(&data.base) {
        return Err(tr("The session base is unknown.", "La base de la session est inconnue.").into());
    }
    let base = Bound { label: tr("session base", "base de session").into(), oid: Some(data.base.clone()), ancestor_of: None };
    let head = match data.checkpoint.as_deref().filter(|c| is_commit_id(c)) {
        Some(point) => Bound { label: tr("last point", "dernier point").into(), oid: Some(point.into()), ancestor_of: None },
        None => return Err(tr("No point has been recorded since the base.", "Aucun point enregistré depuis la base.").into()),
    };
    Ok((base, head))
}

/// Une borne en clair : ce qui a été demandé et l'identifiant retenu.
pub fn bound_text(bound: &Bound) -> String {
    let label = match &bound.ancestor_of {
        Some(reference) => tr_format!("common ancestor with {} ({})", "ancêtre commun avec {} ({})", branch_label(&bound.label), short(reference)),
        None => bound.label.clone(),
    };
    match &bound.oid {
        Some(oid) if label != *oid && !oid.starts_with(label.as_str()) => format!("{label} · {}", short(oid)),
        Some(oid) => short(oid).to_string(),
        None => label,
    }
}

/// Les modifications locales hors des bornes, en clair ; vide : aucune.
pub fn local_text(local: &LocalSummary) -> Option<String> {
    (!local.is_empty()).then(|| {
        tr_format!(
            "Local changes not included: {} staged, {} modified, {} untracked",
            "Modifications locales non incluses : {} indexée(s), {} modifiée(s), {} non suivie(s)",
            local.staged,
            local.unstaged,
            local.untracked
        )
    })
}

/// Une comparaison prête à montrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeView {
    pub scope: DiffScope,
    /// Le dépôt de la session, distinct du dossier de la copie liée.
    pub repo: String,
    pub checkout: Option<Arc<SessionCheckout>>,
    pub base: Bound,
    pub head: Bound,
    pub files: Vec<DiffFile>,
    pub files_omitted: usize,
    pub local: LocalSummary,
    pub worktree_stamp: Option<u64>,
    /// Le tour comparé (portées Dernier tour et Tour).
    pub turn: Option<i64>,
    /// Les bornes sont des points gardés par le harness, absents du dépôt du dossier.
    pub private: bool,
}

impl ScopeView {
    fn of(scope: DiffScope, turn: Option<i64>, c: Comparison) -> Self {
        Self {
            scope,
            repo: c.repo,
            checkout: None,
            base: c.base,
            head: c.head,
            files: c.files.iter().map(DiffFile::from_git).collect(),
            files_omitted: c.files_omitted,
            local: c.local,
            worktree_stamp: c.worktree_stamp,
            turn,
            private: c.private,
        }
    }

    fn located(scope: DiffScope, turn: Option<i64>, read: Located<Comparison>) -> Self {
        let mut view = Self::of(scope, turn, read.value);
        if let Some(copy) = read.checkout {
            view.repo.clone_from(&copy.proof.origin);
            view.checkout = Some(copy);
        }
        view
    }

    pub fn current(&self, cx: &App) -> bool {
        self.checkout.as_ref().is_none_or(|copy| copy.current(cx))
    }

    /// La remarque peut être relue après relance. Aucun chemin d'administration
    /// ni identifiant de dossier ne doit accompagner son texte.
    pub fn checkout_id(&self) -> Option<String> {
        self.checkout.as_ref().map(|copy| {
            let p = &copy.proof;
            crate::compose::excerpts::digest(&format!("{}:{}:{}:{}:{}", p.task_id, p.created, p.created_ms, p.generation, p.identity))
        })
    }

    /// Les entrées d'un chemin (après ou avant renommage) ; en local, une par partie.
    pub fn files_for(&self, path: &str) -> Vec<&DiffFile> {
        self.files.iter().filter(|f| f.path == path || f.old_path.as_deref() == Some(path)).collect()
    }

    pub fn measured(&self) -> bool {
        self.private && self.turn.is_some() && self.base.oid.is_none() && self.head.oid.is_none()
            && matches!(self.scope, DiffScope::LastTurn | DiffScope::Turn(_))
    }
}

/// Où en est la portée d'une session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ScopeState {
    /// Le diff de session du store (`harness_changes`).
    #[default]
    Session,
    Loading { previous: Option<ScopeView> },
    Ready(ScopeView),
    /// Borne non prouvée ou accès absent : jamais un diff vide.
    Unavailable(String),
    Error { error: String, previous: Option<ScopeView> },
}

impl ScopeState {
    /// La dernière comparaison montrable (gardée pendant une relecture ou après un refus).
    pub fn view(&self) -> Option<&ScopeView> {
        match self {
            ScopeState::Ready(v) => Some(v),
            ScopeState::Loading { previous } | ScopeState::Error { previous, .. } => previous.as_ref(),
            _ => None,
        }
    }
}

/// Ce que la colonne montre du diff d'une session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskDiff {
    pub scope: DiffScope,
    pub state: ScopeState,
}

/// Une réponse et l'identité de la copie liée qui l'a produite, le cas échéant.
pub struct Located<T> {
    value: T,
    checkout: Option<Arc<SessionCheckout>>,
}

pub type LocatedRead<T> = LocalBoxFuture<'static, Result<Located<T>, String>>;

fn direct<T: 'static>(read: LocalBoxFuture<'static, Result<T, String>>) -> LocatedRead<T> {
    read.map(|result| result.map(|value| Located { value, checkout: None })).boxed_local()
}

impl Located<Comparison> {
    fn matches(&self, task: &str, repo: &str, cx: &App) -> bool {
        match &self.checkout {
            None => self.value.repo == repo,
            Some(copy) => copy.proof.task_id == task && copy.proof.origin == repo
                && self.value.repo == copy.folder() && copy.current(cx),
        }
    }
}

/// Compare dans le dossier `repo` d'une session, sur le backend qui le possède.
pub trait CompareSource: 'static {
    fn compare(&self, repo: String, scope: Scope, generation: u64, cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>>;

    fn for_session(&self, _task: &str, repo: String, scope: Scope, generation: u64, cx: &App) -> LocatedRead<Comparison> {
        direct(self.compare(repo, scope, generation, cx))
    }

    /// Les deux identifiants sont des points du journal, même si Git connaît
    /// aussi le premier dans le dépôt public de la session.
    fn for_turn(&self, task: &str, repo: String, scope: Scope, generation: u64, cx: &App) -> LocatedRead<Comparison> {
        self.for_session(task, repo, scope, generation, cx)
    }

    /// Les branches et les derniers commits du dossier, à proposer comme bornes.
    fn refs(&self, _repo: String, _cx: &App) -> LocalBoxFuture<'static, Result<Refs, String>> {
        futures::future::ready(Err(unavailable_text())).boxed_local()
    }

    fn refs_for_session(&self, _task: &str, repo: String, cx: &App) -> LocatedRead<Refs> {
        direct(self.refs(repo, cx))
    }
}

/// Une machine d'inser-core (`"local"`, `"ssh:…"`) : la comparaison tourne sur le runtime de
/// `Core`, jamais sur le fil graphique.
#[derive(Clone)]
pub struct CoreSource {
    pub machine: String,
}

impl CoreSource {
    /// La comparaison sur le backend de la machine, à lancer sur le runtime de `core`.
    pub async fn on_core(core: Arc<inser_core::Core>, machine: String, repo: String, scope: Scope, generation: u64) -> Result<Comparison, String> {
        let backend = core.app.backend_for(&machine).map_err(|e| e.to_string())?;
        inser_core::git::compare::compare(backend.as_ref(), Path::new(&repo), &scope, generation).await.map_err(|e| e.to_string())
    }
}

impl CompareSource for CoreSource {
    fn compare(&self, repo: String, scope: Scope, generation: u64, cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
        if !cx.has_global::<inser_ui::core::CoreHandle>() {
            return futures::future::ready(Err(unavailable_text())).boxed_local();
        }
        let machine = self.machine.clone();
        inser_ui::core::run(cx, move |core| Self::on_core(core, machine, repo, scope, generation)).boxed_local()
    }

    fn refs(&self, repo: String, cx: &App) -> LocalBoxFuture<'static, Result<Refs, String>> {
        // Les dossiers du harness simulé sont fictifs.
        let simulated = crate::harness::current_harness_client(cx).is_none_or(|c| c.mock().is_some());
        if simulated || !cx.has_global::<inser_ui::core::CoreHandle>() {
            return futures::future::ready(Err(unavailable_text())).boxed_local();
        }
        let machine = self.machine.clone();
        inser_ui::core::run(cx, move |core| async move {
            let backend = core.app.backend_for(&machine).map_err(|e| e.to_string())?;
            inser_core::git::compare::refs(backend.as_ref(), Path::new(&repo)).await.map_err(|e| e.to_string())
        })
        .boxed_local()
    }

    fn refs_for_session(&self, task: &str, repo: String, cx: &App) -> LocatedRead<Refs> {
        let source = self.clone();
        if self.local_bash(cx) {
            return direct(location::in_bash(task, repo, cx, move |folder, cx| source.refs(folder, cx)));
        }
        if self.machine != inser_core::commands::LOCAL {
            return futures::future::ready(Err(unavailable_text())).boxed_local();
        }
        location::in_kernel(task, repo.clone(), false, true, cx, move |_, copy, cx| {
            let Some(copy) = copy else { return source.refs(repo, cx) };
            inser_ui::core::run(cx, move |_| async move {
                inser_core::git::compare::linked_refs(Path::new(copy.folder()), Path::new(&copy.proof.admin_dir))
                    .await.map_err(|e| e.to_string())
            }).boxed_local()
        })
    }

    fn for_turn(&self, task: &str, repo: String, scope: Scope, generation: u64, cx: &App) -> LocatedRead<Comparison> {
        self.compare_journal(task, repo, scope, generation, true, cx)
    }

    fn for_session(&self, task: &str, repo: String, scope: Scope, generation: u64, cx: &App) -> LocatedRead<Comparison> {
        if self.local_bash(cx) {
            let source = self.clone();
            return direct(location::in_bash(task, repo, cx, move |folder, cx| source.compare(folder, scope, generation, cx)));
        }
        self.compare_journal(task, repo, scope, generation, false, cx)
    }
}

impl CoreSource {
    fn local_bash(&self, cx: &App) -> bool {
        self.machine == inser_core::commands::LOCAL && AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash())
    }

    fn compare_journal(&self, task: &str, repo: String, scope: Scope, generation: u64, points: bool, cx: &App)
        -> LocatedRead<Comparison> {
        if self.machine != inser_core::commands::LOCAL {
            return futures::future::ready(Err(unavailable_text())).boxed_local();
        }
        if crate::harness::current_harness_client(cx).is_some_and(|c| c.mock().is_some()) {
            return direct(self.compare(repo, scope, generation, cx));
        }
        let profile = AgentsStore::try_global(cx).and_then(|s| s.read(cx).connected_profile().map(str::to_owned));
        let project = matches!(scope, Scope::Local | Scope::BranchFolder { .. } | Scope::SingleCommit { .. });
        location::in_kernel(task, repo.clone(), points, project, cx, move |history, copy, cx| {
            inser_ui::core::run(cx, move |core| async move {
                use inser_core::git::compare::{compare_folder, compare_in_place, compare_linked, compare_points};
                let root = Path::new(&repo);
                let result = if let Some(copy) = copy {
                    compare_linked(Path::new(copy.folder()), Path::new(&copy.proof.admin_dir), &scope, generation).await
                } else if let Some(history) = history {
                    let profile = profile.ok_or_else(unavailable_text)?;
                    let (profile, history) = (Path::new(&profile), Path::new(&history));
                    if points {
                        compare_folder(root, profile, history, &scope, generation).await
                    } else {
                        compare_in_place(root, profile, history, &scope, generation).await
                    }
                } else if points {
                    let Scope::Commits { base, head } = &scope else { return Err(unavailable_text()) };
                    compare_points(root, base, head, generation).await
                } else {
                    return Self::on_core(core, inser_core::commands::LOCAL.into(), repo, scope, generation).await;
                };
                result.map_err(|e| e.to_string())
            }).boxed_local()
        })
    }
}

/// La tête d'une branche ou d'un commit : le dernier point de la session, sinon HEAD du dossier.
fn head_of(checkpoint: Option<&str>) -> String {
    checkpoint.filter(|c| is_commit_id(c)).unwrap_or("HEAD").into()
}

fn unavailable_text() -> String {
    tr("Git comparison is unavailable for this session folder.", "Comparaison Git indisponible pour le dossier de cette session.").into()
}

/// La portée d'une session a changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffCompareEvent {
    Changed(String),
}

/// Le même chemin peut désigner un autre dossier à la connexion suivante.
struct CachedRefs {
    epoch: u64,
    connection: u64,
    checkout: Option<Arc<SessionCheckout>>,
    repo: String,
    result: Option<Result<Refs, String>>,
}

/// Le store des portées.
#[derive(Default)]
pub struct DiffCompare {
    pub tasks: HashMap<String, TaskDiff>,
    /// Par session : le dossier lu, puis ses branches et commits, ou le refus.
    refs: HashMap<String, CachedRefs>,
    /// La lecture de références et celle du diff peuvent avancer indépendamment.
    ref_generations: Generations<String>,
    generations: Generations<String>,
    /// Par session, la comparaison en cours : sa génération, et si une relecture a été demandée depuis.
    running: HashMap<String, (u64, bool)>,
    /// Par session, combien de fois ses portées ont montré autre chose.
    revisions: HashMap<String, u64>,
    /// L'accès Git du fil graphique (la comparaison elle-même tourne ailleurs).
    source: Option<Rc<dyn CompareSource>>,
}

impl EventEmitter<DiffCompareEvent> for DiffCompare {}

struct DiffCompareGlobal(Entity<DiffCompare>);
impl Global for DiffCompareGlobal {}

static EMPTY: std::sync::LazyLock<TaskDiff> = std::sync::LazyLock::new(TaskDiff::default);

impl DiffCompare {
    pub fn init(cx: &mut App) {
        if cx.try_global::<DiffCompareGlobal>().is_none() {
            let store = cx.new(|_| DiffCompare::default());
            cx.set_global(DiffCompareGlobal(store));
        }
    }

    pub fn global(cx: &mut App) -> Entity<DiffCompare> {
        Self::init(cx);
        cx.global::<DiffCompareGlobal>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<DiffCompare>> {
        cx.try_global::<DiffCompareGlobal>().map(|g| g.0.clone())
    }

    /// Déclare (ou retire) l'accès Git aux dossiers des sessions. Les réponses en vol sont
    /// écartées : elles venaient de l'ancien accès.
    pub fn set_source(&mut self, source: Option<Rc<dyn CompareSource>>, cx: &mut Context<Self>) {
        self.source = source;
        self.refs.clear();
        self.ref_generations.clear();
        self.generations.clear();
        self.running.clear();
        let ids: Vec<String> = self.tasks.keys().cloned().collect();
        for id in ids {
            self.tasks.insert(id.clone(), TaskDiff::default());
            cx.emit(DiffCompareEvent::Changed(id));
        }
        cx.notify();
    }

    pub fn has_source(&self) -> bool {
        self.source.is_some()
    }

    pub fn diff_of(&self, task_id: &str) -> &TaskDiff {
        self.tasks.get(task_id).unwrap_or(&EMPTY)
    }

    fn patch(&mut self, task_id: &str, change: impl FnOnce(&mut TaskDiff), cx: &mut Context<Self>) {
        change(self.tasks.entry(task_id.to_string()).or_default());
        cx.emit(DiffCompareEvent::Changed(task_id.to_string()));
        cx.notify();
    }

    /// Les branches et commits proposés pour la session ; `None` : pas encore lus.
    pub fn refs_of(&self, task_id: &str) -> Option<&Result<Refs, String>> {
        self.refs.get(task_id).and_then(|read| read.result.as_ref())
    }

    pub fn current_refs(&self, task_id: &str, cx: &App) -> Option<&Result<Refs, String>> {
        let cached = self.refs.get(task_id)?;
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        if cached.epoch != s.epoch || cached.connection != s.connection_generation()
            || s.changes.get(task_id)?.data()?.repo != cached.repo
            || cached.checkout.as_ref().is_some_and(|copy| !copy.current(cx))
        {
            return None;
        }
        self.refs_of(task_id)
    }

    /// Les dossiers d'un Bash distant ne sont pas sur cette machine, même si un chemin y existe aussi.
    fn elsewhere(cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).bash_paths_remote())
    }

    /// Lit les branches et les commits du dossier de la session ; `again` : même s'ils sont connus.
    pub fn load_refs(&mut self, task_id: &str, again: bool, cx: &mut Context<Self>) -> Task<()> {
        let location = AgentsStore::try_global(cx).and_then(|s| {
            let s = s.read(cx);
            let data = s.changes.get(task_id)?.data()?;
            (!data.repo.is_empty()).then(|| (s.epoch, s.connection_generation(), data.repo.clone()))
        });
        let (Some((epoch, connection, repo)), Some(source)) = (location, self.source.clone()) else {
            if self.refs.remove(task_id).is_some() {
                self.ref_generations.forget(&task_id.to_string());
                cx.emit(DiffCompareEvent::Changed(task_id.to_string()));
                cx.notify();
            }
            return Task::ready(());
        };
        if Self::elsewhere(cx) {
            self.ref_generations.forget(&task_id.to_string());
            self.refs.insert(task_id.to_string(), CachedRefs { epoch, connection, checkout: None, repo, result: Some(Err(unavailable_text())) });
            return Task::ready(());
        }
        let same = |read: &CachedRefs| read.epoch == epoch && read.connection == connection && read.repo == repo
            && read.checkout.as_ref().is_none_or(|copy| copy.current(cx));
        if !again && self.refs.get(task_id).is_some_and(same) {
            return Task::ready(());
        }
        // Une relecture garde ce qui est déjà proposé, sauf dans un autre dossier.
        let result = self.refs.remove(task_id).filter(same).filter(|r| r.checkout.is_none()).and_then(|read| read.result);
        self.refs.insert(task_id.to_string(), CachedRefs { epoch, connection, checkout: None, repo: repo.clone(), result });
        let read = source.refs_for_session(task_id, repo.clone(), cx);
        let id = task_id.to_string();
        let generation = self.ref_generations.begin(id.clone());
        cx.spawn(async move |this, cx| {
            let answer = read.await;
            let _ = this.update(cx, |d, cx| {
                // Même chemin après une reconnexion ou deux lectures du même dossier.
                if !d.ref_generations.is_current(&id, generation) {
                    return;
                }
                let current = AgentsStore::try_global(cx).is_some_and(|s| {
                    let s = s.read(cx);
                    s.epoch == epoch && s.connection_generation() == connection
                        && s.changes.get(&id).and_then(|c| c.data()).is_some_and(|data| data.repo == repo)
                });
                if !current {
                    d.refs.remove(&id);
                    cx.emit(DiffCompareEvent::Changed(id));
                    cx.notify();
                    return;
                }
                if let Some(read) = d.refs.get_mut(&id).filter(|read| read.epoch == epoch && read.repo == repo) {
                    read.checkout = answer.as_ref().ok().and_then(|a| a.checkout.clone());
                    read.result = Some(answer.map(|a| a.value));
                    cx.emit(DiffCompareEvent::Changed(id));
                    cx.notify();
                }
            });
        })
    }

    /// Relit la comparaison de `scope` (relevé, locale, branche ou commit) sans toucher à ce qui est affiché :
    /// de quoi vérifier une remarque prise dessus.
    pub fn read_again(&self, task_id: &str, scope: &DiffScope, cx: &App) -> LocalBoxFuture<'static, Result<ScopeView, String>> {
        let current = |id: &str, cx: &App| {
            let store = AgentsStore::try_global(cx)?;
            let s = store.read(cx);
            let data = s.changes.get(id)?.data()?;
            Some((s.epoch, s.connection_generation(), data.repo.clone(), data.base.clone(), data.checkpoint.clone()))
        };
        let refused = |reason: String| futures::future::ready(Err(reason)).boxed_local();
        let (Some(before), Some(source)) = (current(task_id, cx), self.source.clone()) else { return refused(unavailable_text()) };
        let (_, _, repo, _, checkpoint) = &before;
        if repo.is_empty() || Self::elsewhere(cx) {
            return refused(unavailable_text());
        }
        if matches!(scope, DiffScope::Turn(_)) && AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash()) {
            return measurements::read(task_id.into(), scope.clone(), repo.clone(), cx);
        }
        let Some(target) = scope.project(checkpoint.as_deref()) else { return refused(unavailable_text()) };
        let read = source.for_session(task_id, repo.clone(), target, 0, cx);
        let (task, scope, later) = (task_id.to_string(), scope.clone(), cx.to_async());
        async move {
            let answer = read.await?;
            // Une remarque peut venir d'une portée que le panneau a quittée.
            // Vérifier la session et ses points, sans imposer la portée affichée.
            if !later.update(|cx| answer.matches(&task, &before.2, cx) && current(&task, cx).as_ref() == Some(&before)) {
                return Err(unavailable_text());
            }
            Ok(ScopeView::located(scope, None, answer))
        }.boxed_local()
    }

    /// Combien de fois les portées de la session ont montré autre chose : un nombre inchangé dit que rien
    /// n'a été relu autrement depuis.
    pub fn revision(&self, task_id: &str) -> u64 {
        self.revisions.get(task_id).copied().unwrap_or_default()
    }

    /// Choisit une portée ; seule la réponse de la dernière demande sera appliquée.
    pub fn choose(&mut self, task_id: &str, scope: DiffScope, cx: &mut Context<Self>) -> Task<()> {
        self.compare(task_id, scope, false, cx)
    }

    /// Relit la portée affichée dans le dossier d'à présent. Ce qu'elle montre reste en place jusqu'à la
    /// réponse, et après elle si rien n'a changé. Une seule relecture à la fois : demandée pendant une
    /// comparaison, elle la suit et sa réponse seule est montrée.
    pub fn follow(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if let Some((_, again)) = self.running.get_mut(task_id) {
            *again = true;
            return Task::ready(());
        }
        match self.diff_of(task_id).scope.clone() {
            DiffScope::Session => Task::ready(()),
            scope => self.compare(task_id, scope, true, cx),
        }
    }

    /// Montre `state`, si ce n'est pas déjà ce qui est montré.
    fn show(&mut self, id: &str, state: ScopeState, cx: &mut Context<Self>) {
        let diff = self.diff_of(id);
        if diff.state == state {
            return;
        }
        if diff.state.view() != state.view() {
            *self.revisions.entry(id.to_string()).or_default() += 1;
        }
        // Une libération et une reprise gardent parfois le même chemin
        // pendant toute la durée de vie du panneau.
        let refresh_refs = self.refs.get(id).is_some_and(|cached| match &state {
            ScopeState::Ready(v) if v.checkout.is_some() => cached.result.is_some() && cached.checkout != v.checkout,
            ScopeState::Unavailable(_) | ScopeState::Error { .. } => cached.checkout.is_some(),
            _ => false,
        });
        self.patch(id, |t| t.state = state, cx);
        if refresh_refs {
            self.load_refs(id, true, cx).detach();
        }
    }

    /// La portée `view` vient d'être relue ailleurs (vérification d'une remarque) : si c'est celle qui est
    /// affichée, elle la montre aussi, sans la recomparer. Une comparaison en cours répondra elle-même.
    pub fn seen(&mut self, task_id: &str, view: &ScopeView, cx: &mut Context<Self>) {
        let same_folder = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).changes.get(task_id).and_then(|c| c.data()).is_some_and(|d| d.repo == view.repo));
        if same_folder && view.current(cx) && self.diff_of(task_id).scope == view.scope && !self.running.contains_key(task_id) {
            self.show(task_id, ScopeState::Ready(view.clone()), cx);
        }
    }

    /// La comparaison `generation` est finie. Une relecture demandée entre-temps, ou un dossier qui a changé
    /// pendant qu'elle le lisait (`None`), la recommence au lieu de montrer sa réponse.
    fn answered(&mut self, id: &str, generation: u64, state: Option<ScopeState>, cx: &mut Context<Self>) {
        if !self.generations.is_current(&id.to_string(), generation) {
            return;
        }
        let again = self.running.remove(id).is_some_and(|(_, again)| again);
        match state {
            Some(state) if !again => self.show(id, state, cx),
            _ => {
                let scope = self.diff_of(id).scope.clone();
                self.compare(id, scope, true, cx).detach();
            }
        }
    }

    /// Compare la portée `scope`. `quiet` : c'est celle qui est affichée, rien n'y change avant la réponse.
    fn compare(&mut self, task_id: &str, scope: DiffScope, quiet: bool, cx: &mut Context<Self>) -> Task<()> {
        self.running.remove(task_id);
        let generation = self.generations.begin(task_id.to_string());
        let id = task_id.to_string();
        if scope == DiffScope::Session {
            self.patch(&id, |t| (t.scope, t.state) = (DiffScope::Session, ScopeState::Session), cx);
            return Task::ready(());
        }
        let folder = AgentsStore::try_global(cx).and_then(|s| s.read(cx).changes.get(task_id).and_then(|c| c.data()).map(|d| (d.repo.clone(), d.base.clone(), d.checkpoint.clone())));
        let refusal = match (&folder, &self.source) {
            (None, _) => Some(tr("The session folder is not known yet.", "Le dossier de la session n'est pas encore connu.").to_string()),
            (Some((repo, ..)), _) if repo.is_empty() => Some(tr("The session folder is not known yet.", "Le dossier de la session n'est pas encore connu.").to_string()),
            (_, None) => Some(unavailable_text()),
            _ if Self::elsewhere(cx) => Some(unavailable_text()),
            _ => None,
        };
        if let Some(reason) = refusal {
            if quiet {
                self.show(&id, ScopeState::Unavailable(reason), cx);
            } else {
                self.patch(&id, |t| (t.scope, t.state) = (scope, ScopeState::Unavailable(reason)), cx);
            }
            return Task::ready(());
        }
        let (repo, base, checkpoint) = folder.expect("dossier connu");
        if matches!(scope, DiffScope::LastTurn | DiffScope::Turn(_))
            && AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash())
        {
            // Une conversation éditée peut masquer l'ancien tour sans changer le dossier.
            if !quiet {
                self.patch(&id, |t| (t.scope, t.state) = (scope.clone(), ScopeState::Loading { previous: None }), cx);
            }
            self.running.insert(id.clone(), (generation, false));
            return self.read_measurement(id, scope, repo, generation, cx);
        }
        let source = self.source.clone().expect("source déclarée");
        if !quiet {
            let chosen = scope.clone();
            let previous = self.diff_of(task_id).state.view().filter(|v| v.scope == scope && v.repo == repo).cloned();
            self.patch(&id, |t| (t.scope, t.state) = (chosen, ScopeState::Loading { previous }), cx);
        }
        self.running.insert(id.clone(), (generation, false));
        let journal = matches!(scope, DiffScope::LastTurn | DiffScope::Turn(_)).then(|| {
            harness_client(cx).journal(JournalCall { limit: 200, kind: Some("checkpoint.created".into()), task_id: Some(id.clone()), ..Default::default() })
        });
        cx.spawn(async move |this, cx| {
            let (target, turn) = match (scope.clone(), journal) {
                (DiffScope::LastTurn | DiffScope::Turn(_), Some(read)) => {
                    let points = match read.await {
                        Ok(events) if events.iter().all(|e| e.task_id == id) => match scope {
                            DiffScope::Turn(turn) => turn_points(&events, &base, turn),
                            _ => last_turn_points(&events, &base),
                        },
                        Ok(_) => TurnPoints::Unavailable(tr("The journal belongs to another session.",
                            "Ce journal contient un point d’une autre session.").into()),
                        Err(e) => TurnPoints::Unavailable(tr_format!("Turn points unreadable: {}", "Points de tour illisibles : {}", e)),
                    };
                    match points {
                        TurnPoints::Ready { turn, before, after } => (Scope::Commits { base: before, head: after }, Some(turn)),
                        TurnPoints::Unavailable(reason) => {
                            let _ = this.update(cx, |d, cx| d.answered(&id, generation, Some(ScopeState::Unavailable(reason)), cx));
                            return;
                        }
                    }
                }
                _ => match scope.project(checkpoint.as_deref()) {
                    Some(target) => (target, None),
                    None => return,
                },
            };
            let Ok(answer) = this.update(cx, |d, cx| {
                d.generations.is_current(&id, generation).then(|| {
                    if turn.is_some() {
                        source.for_turn(&id, repo.clone(), target, generation, cx)
                    } else {
                        source.for_session(&id, repo.clone(), target, generation, cx)
                    }
                })
            }) else {
                return;
            };
            let Some(answer) = answer else { return };
            let answer = answer.await;
            let _ = this.update(cx, |d, cx| {
                if !d.generations.is_current(&id, generation) {
                    return;
                }
                // Le dossier de la session a pu changer pendant la lecture, ou seulement ses points.
                let now = AgentsStore::try_global(cx).and_then(|s| {
                    s.read(cx).changes.get(&id).and_then(|c| c.data()).map(|data| (data.repo == repo, data.base == base && data.checkpoint == checkpoint))
                });
                let state = match answer {
                    Ok(c) if c.value.generation != generation => {
                        d.running.remove(&id);
                        return;
                    }
                    _ if now.is_none_or(|(same_repo, _)| !same_repo) || answer.as_ref().is_ok_and(|c| !c.matches(&id, &repo, cx)) => {
                        Some(ScopeState::Unavailable(tr("The session folder changed during the comparison.", "Le dossier de la session a changé pendant la comparaison.").into()))
                    }
                    Ok(_) if now.is_some_and(|(_, same_points)| !same_points) => None,
                    Ok(c) => Some(ScopeState::Ready(ScopeView::located(scope, turn, c))),
                    Err(error) => {
                        // Une copie Bash recréée au même chemin peut avoir
                        // perdu sa preuve d'identité pendant la relecture.
                        let bash = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash());
                        let previous = d.diff_of(&id).state.view()
                            .filter(|v| !bash && v.checkout.is_none() && v.scope == scope && v.repo == repo).cloned();
                        Some(ScopeState::Error { error, previous })
                    }
                };
                d.answered(&id, generation, state, cx);
            });
        })
    }

    /// Une autre connexion peut servir les mêmes identifiants dans un autre dossier : tout est
    /// oublié et les réponses en vol sont écartées (comme `TaskFiles::disconnect`).
    pub fn disconnect(cx: &mut App) {
        if let Some(store) = cx.try_global::<DiffCompareGlobal>().map(|g| g.0.clone()) {
            store.update(cx, |d, cx| {
                d.generations.clear();
                d.running.clear();
                d.revisions.clear();
                d.ref_generations.clear();
                d.refs.clear();
                let ids: Vec<String> = d.tasks.drain().map(|(id, _)| id).collect();
                for id in ids {
                    cx.emit(DiffCompareEvent::Changed(id));
                }
                cx.notify();
            });
        }
    }

    /// Oublie une session : toute réponse en vol est écartée.
    pub fn forget(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.ref_generations.forget(&task_id.to_string());
        self.generations.forget(&task_id.to_string());
        self.running.remove(task_id);
        self.revisions.remove(task_id);
        let refs = self.refs.remove(task_id);
        if self.tasks.remove(task_id).is_some() || refs.is_some() {
            cx.emit(DiffCompareEvent::Changed(task_id.to_string()));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ChangesState, mock::MockHarness};
    use crate::review::code_lines::{Detail, changed_split, changed_unified, split_rows};
    use crate::review::test_env::{fresh_with, options};
    use crate::store::ChangesSlot;
    use futures::channel::oneshot;
    use gpui_kit::TestAppContext;
    use inser_core::git::compare::{ChangeStatus, ComparedFile, ComparedLine, Part};
    use std::path::Path;
    use parking_lot::Mutex;
    use serde_json::json;
    use std::cell::RefCell;

    const ID: &str = "desk-1795942800000-abc123";

    type Call = (String, Scope, u64, Option<oneshot::Sender<Result<Comparison, String>>>);
    const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn point(seq: i64, turn: Option<i64>, commit: &str) -> JournalEvent {
        JournalEvent {
            seq,
            ts_ms: 0,
            task_id: ID.into(),
            turn,
            kind: "checkpoint.created".into(),
            payload: json!({ "commit": commit }).as_object().cloned().unwrap_or_default(),
        }
    }

    /// « le dernier tour : ses deux points, ou le motif qui les rend indisponibles »
    #[test]
    fn points_du_dernier_tour() {
        let c = |n: u8| format!("{n:0>7}abcdef");
        // Trois tours ; le journal arrive du plus récent au plus ancien.
        let events = [point(30, Some(3), &c(3)), point(20, Some(2), &c(2)), point(10, Some(1), &c(1))];
        assert_eq!(last_turn_points(&events, BASE), TurnPoints::Ready { turn: 3, before: c(2), after: c(3) });
        // Premier tour : depuis la base de la session.
        assert_eq!(last_turn_points(&events[2..], BASE), TurnPoints::Ready { turn: 1, before: BASE.into(), after: c(1) });
        // Le point du tour précédent manque : indisponible, jamais remplacé par la base.
        assert!(matches!(last_turn_points(&events[..1], BASE), TurnPoints::Unavailable(r) if r.contains('3')));
        // Un sommet illisible ou sans tour bloque la comparaison.
        let odd = [point(40, None, &c(9)), point(35, Some(4), "pas-un-commit"), point(30, Some(3), &c(3)), point(20, Some(2), &c(2))];
        assert!(matches!(last_turn_points(&odd, BASE), TurnPoints::Unavailable(_)));
        assert!(matches!(last_turn_points(&odd[1..], BASE), TurnPoints::Unavailable(_)));
        assert!(matches!(last_turn_points(&[], BASE), TurnPoints::Unavailable(_)));
        assert!(matches!(last_turn_points(&events[2..], "base?"), TurnPoints::Unavailable(_)));
        // Un tour choisi : ses propres points, jamais ceux d'un voisin.
        assert_eq!(turn_points(&events, BASE, 2), TurnPoints::Ready { turn: 2, before: c(1), after: c(2) });
        assert_eq!(turn_points(&events, BASE, 1), TurnPoints::Ready { turn: 1, before: BASE.into(), after: c(1) });
        assert!(matches!(turn_points(&events[..1], BASE, 3), TurnPoints::Unavailable(r) if r.contains('3')));
        assert!(matches!(turn_points(&events, BASE, 7), TurnPoints::Unavailable(r) if r.contains('7')));
    }

    /// La branche et le commit ont chacun deux bornes finales possibles.
    #[test]
    fn libelles_des_portees() {
        use inser_core::i18n::{Language, with_language};
        let commit = DiffScope::Commit("0123456789abcdef".into());
        with_language(Language::English, || {
            let labels = [DiffScope::Session, DiffScope::LastTurn, DiffScope::Turn(3), DiffScope::Local,
                DiffScope::BranchFolder("main".into()), DiffScope::Branch("main".into()), DiffScope::SingleCommit("0123456789abcdef".into()), commit.clone()];
            assert_eq!(labels.map(|s| s.label()), ["Session", "Latest turn", "Turn 3", "Uncommitted", "Changes vs main", "History vs main",
                "Single commit 0123456789", "Since commit 0123456789"]);
            assert_eq!(DiffScope::BranchFolder("main".into()).short_label(), "Changes");
            assert_eq!(DiffScope::Branch("main".into()).short_label(), "History");
            assert_eq!(commit.short_label(), "Since 0123456");
        });
        with_language(Language::French, || {
            assert_eq!(commit.label(), "Depuis le commit 0123456789");
            assert_eq!(DiffScope::SingleCommit("0123456789abcdef".into()).label(), "Commit seul 0123456789");
            assert_eq!(DiffScope::Branch("main".into()).label(), "Historique vs main");
            assert_eq!(DiffScope::BranchFolder("main".into()).label(), "Changements vs main");
            assert_eq!(DiffScope::Local.label(), "Non commité");
        });
    }

    /// Une source dont chaque réponse est donnée par le test, dans l'ordre voulu.
    #[derive(Clone, Default)]
    struct Held {
        calls: Rc<RefCell<Vec<Call>>>,
        readings: Rc<RefCell<std::collections::VecDeque<oneshot::Receiver<Refs>>>>,
    }

    impl Held {
        fn delay_refs(&self) -> oneshot::Sender<Refs> {
            let (tx, rx) = oneshot::channel();
            self.readings.borrow_mut().push_back(rx);
            tx
        }

        fn answer(&self, index: usize, answer: Result<Comparison, String>) {
            let tx = self.calls.borrow_mut()[index].3.take();
            if let Some(tx) = tx {
                let _ = tx.send(answer);
            }
        }
        fn call(&self, index: usize) -> (String, Scope, u64) {
            let c = &self.calls.borrow()[index];
            (c.0.clone(), c.1.clone(), c.2)
        }
        fn count(&self) -> usize {
            self.calls.borrow().len()
        }
    }

    impl CompareSource for Held {
        fn refs(&self, repo: String, _cx: &App) -> LocalBoxFuture<'static, Result<Refs, String>> {
            if let Some(rx) = self.readings.borrow_mut().pop_front() {
                return rx.map(|r| r.map_err(|e| e.to_string())).boxed_local();
            }
            let refs = Refs { current: Some("feature".into()), default: Some("refs/heads/main".into()), branches: vec![repo], ..Refs::default() };
            futures::future::ready(Ok(refs)).boxed_local()
        }

        fn compare(&self, repo: String, scope: Scope, generation: u64, _cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
            let (tx, rx) = oneshot::channel();
            self.calls.borrow_mut().push((repo, scope, generation, Some(tx)));
            rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
        }
    }

    fn changes(repo: &str) -> Changes {
        Changes {
            roots: None,
            state: ChangesState::Ready,
            repo: repo.into(),
            base: BASE.into(),
            checkpoint: Some("1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: vec![],
            truncated: false,
        }
    }

    fn line(old: Option<u32>, new: Option<u32>, text: &str) -> ComparedLine {
        ComparedLine { old, new, text: text.into() }
    }

    /// Une comparaison connue : `garde.txt` modifié, `marque` dans le texte pour reconnaître la réponse.
    fn comparison(repo: &str, generation: u64, marque: &str) -> Comparison {
        Comparison {
            repo: repo.into(),
            scope: Scope::Local,
            generation,
            base: Bound { label: "main".into(), oid: Some(BASE.into()), ancestor_of: Some("2222222cccccccccccccccccccccccccccccccccc".into()) },
            head: Bound { label: "HEAD".into(), oid: Some("3333333ddddddddddddddddddddddddddddddddd".into()), ancestor_of: None },
            files: vec![ComparedFile {
                part: Part::Commits,
                status: ChangeStatus::Modified,
                path: "garde.txt".into(),
                old_path: None,
                binary: false,
                lines: vec![line(Some(1), Some(1), "a"), line(Some(2), None, "b"), line(None, Some(2), marque), line(Some(3), Some(3), "c")],
                omitted: None,
                whole: None,
                repository: false,
            }],
            files_omitted: 0,
            local: LocalSummary { staged: 0, unstaged: 1, untracked: 0, conflicted: 0 },
            worktree_stamp: None,
            private: false,
        }
    }

    fn setup(cx: &mut TestAppContext, source: Option<Held>) -> (Entity<AgentsStore>, Entity<DiffCompare>) {
        let store = fresh_with(cx, options());
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/depot") }));
        let compare = cx.update(DiffCompare::global);
        compare.update(cx, |d, cx| d.set_source(source.map(|s| Rc::new(s) as Rc<dyn CompareSource>), cx));
        (store, compare)
    }

    fn diff(compare: &Entity<DiffCompare>, cx: &mut TestAppContext) -> TaskDiff {
        compare.read_with(cx, |d, _| d.diff_of(ID).clone())
    }

    fn marque(state: &ScopeState) -> Option<String> {
        state.view().map(|v| v.files[0].rows[2].text.clone())
    }

    #[gpui_kit::test]
    fn dev_ins_199_un_refus_apres_changement_de_dossier_retire_les_anciennes_lignes(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        held.answer(0, Ok(comparison("/w/depot", held.call(0).2, "ancienne racine")));
        cx.run_until_parked();
        assert!(diff(&compare, cx).state.view().is_some());
        compare.update(cx, |d, cx| d.follow(ID, cx)).detach();
        cx.run_until_parked();
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/copie") }));
        held.answer(1, Err("dossier introuvable".into()));
        cx.run_until_parked();
        assert!(diff(&compare, cx).state.view().is_none());
    }

    #[gpui_kit::test]
    async fn dev_ins_205_relecture_aux_memes_bornes_sans_emprunter_le_point_de_session(cx: &mut TestAppContext) {
        let held = Held::default();
        let (_store, compare) = setup(cx, Some(held.clone()));
        for (i, (scope, expected)) in [
            (DiffScope::BranchFolder("main".into()), Scope::BranchFolder { reference: "main".into() }),
            (DiffScope::BranchFolder("refs/remotes/origin/verger".into()), Scope::BranchFolder { reference: "refs/remotes/origin/verger".into() }),
            (DiffScope::BranchFolder("refs/heads/origin/verger".into()), Scope::BranchFolder { reference: "refs/heads/origin/verger".into() }),
            (DiffScope::SingleCommit(BASE.into()), Scope::SingleCommit { id: BASE.into() }),
        ].into_iter().enumerate() {
            let read = compare.read_with(cx, |d, cx| d.read_again(ID, &scope, cx));
            assert_eq!(held.call(i), ("/w/depot".into(), expected.clone(), 0));
            let mut answer = comparison("/w/depot", 0, "SEIGLE");
            answer.scope = expected;
            answer.head.oid = matches!(scope, DiffScope::SingleCommit(_)).then(|| BASE.into());
            answer.base.oid = matches!(scope, DiffScope::BranchFolder(_)).then(|| BASE.into());
            held.answer(i, Ok(answer));
            assert_eq!(read.await.unwrap().scope, scope);
            assert_eq!(diff(&compare, cx).scope, DiffScope::Session);
        }
    }

    #[gpui_kit::test]
    async fn dev_ins_199_une_remarque_se_relit_dans_la_copie_tant_qu_elle_est_actuelle(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        let read = |cx: &mut TestAppContext| compare.read_with(cx, |d, cx| d.read_again(ID, &DiffScope::Local, cx));
        let first = read(cx);
        assert_eq!(held.call(0).0, "/w/depot");
        held.answer(0, Ok(comparison("/w/depot", 0, "dans la copie")));
        let view = first.await.unwrap();
        compare.update(cx, |d, cx| d.seen(ID, &view, cx));
        assert_eq!(diff(&compare, cx).scope, DiffScope::Session);
        let second = read(cx);
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/autre") }));
        held.answer(1, Ok(comparison("/w/depot", 0, "ancien dossier")));
        assert!(second.await.is_err());
        let third = read(cx);
        held.answer(2, Ok(comparison("/w/depot", 0, "réponse du mauvais dossier")));
        assert!(third.await.is_err());
    }

    #[gpui_kit::test]
    fn dev_ins_199_les_refs_arrivees_trop_tard_ne_sont_pas_proposees(cx: &mut TestAppContext) {
        let held = Held::default();
        let tx = held.delay_refs();
        let (store, compare) = setup(cx, Some(held));
        compare.update(cx, |d, cx| d.load_refs(ID, false, cx)).detach();
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/autre") }));
        tx.send(Refs { branches: vec!["ancienne".into()], ..Refs::default() }).unwrap();
        cx.run_until_parked();
        assert!(compare.read_with(cx, |d, _| d.refs_of(ID).is_none()));
    }

    /// Un point enregistré pendant une comparaison la recommence, au nouveau point ; la réponse d'un autre
    /// dossier n'est jamais montrée.
    #[gpui_kit::test]
    fn meme_dossier_mais_nouveau_point_ou_reponse_d_une_autre_racine(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("2222222c".into()), cx)).detach();
        cx.run_until_parked();
        let mut next = changes("/w/depot");
        next.checkpoint = Some("abcdef01234567".into());
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: next }));
        held.answer(0, Ok(comparison("/w/depot", held.call(0).2, "ancien point")));
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Loading { previous: None }));
        let (_, scope, generation) = held.call(1);
        assert_eq!(scope, Scope::Commits { base: "2222222c".into(), head: "abcdef01234567".into() });
        held.answer(1, Ok(comparison("/w/depot", generation, "nouveau point")));
        cx.run_until_parked();
        assert_eq!(marque(&diff(&compare, cx).state).as_deref(), Some("nouveau point"));

        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        held.answer(2, Ok(comparison("/w/autre", held.call(2).2, "écart")));
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(_)));
        assert_eq!(held.count(), 3);
    }

    /// La portée affichée se relit sans rien retirer : l'ancien diff reste jusqu'à la réponse, une réponse
    /// identique ne bouge rien, une seule comparaison tourne et la dernière demandée gagne.
    #[gpui_kit::test]
    fn une_relecture_discrete_une_seule_a_la_fois(cx: &mut TestAppContext) {
        let held = Held::default();
        let (_, compare) = setup(cx, Some(held.clone()));
        let follow = |cx: &mut TestAppContext| {
            compare.update(cx, |d, cx| d.follow(ID, cx)).detach();
            cx.run_until_parked();
        };
        // Le diff de session n'est pas une comparaison de ce store.
        follow(cx);
        assert_eq!(held.count(), 0);
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        held.answer(0, Ok(comparison("/w/depot", held.call(0).2, "un")));
        cx.run_until_parked();
        let first = compare.read_with(cx, |d, _| d.revision(ID));
        let heard = Rc::new(std::cell::Cell::new(0));
        let count = heard.clone();
        let _watch = cx.update(|cx| cx.observe(&compare, move |_, _| count.set(count.get() + 1)));

        // Rien n'a changé : personne n'est prévenu, ni pendant ni après.
        follow(cx);
        assert!(matches!(diff(&compare, cx).state, ScopeState::Ready(_)), "l'ancien diff reste affiché");
        held.answer(1, Ok(comparison("/w/depot", held.call(1).2, "un")));
        cx.run_until_parked();
        assert_eq!((heard.get(), compare.read_with(cx, |d, _| d.revision(ID))), (0, first));

        // Trois demandes : une comparaison, puis une seule autre, dont la réponse seule est montrée.
        for _ in 0..3 {
            follow(cx);
        }
        assert_eq!(held.count(), 3);
        held.answer(2, Ok(comparison("/w/depot", held.call(2).2, "dépassé")));
        cx.run_until_parked();
        assert_eq!((held.count(), heard.get()), (4, 0));
        assert_eq!(marque(&diff(&compare, cx).state).as_deref(), Some("un"));
        held.answer(3, Ok(comparison("/w/depot", held.call(3).2, "deux")));
        cx.run_until_parked();
        assert_eq!(marque(&diff(&compare, cx).state).as_deref(), Some("deux"));
        assert_eq!((held.count(), heard.get(), compare.read_with(cx, |d, _| d.revision(ID))), (4, 1, first + 1));

        // Un échec garde l'ancien diff et dit son motif.
        follow(cx);
        held.answer(4, Err("git absent".into()));
        cx.run_until_parked();
        let state = diff(&compare, cx).state;
        assert!(matches!(&state, ScopeState::Error { error, previous: Some(_) } if error == "git absent"), "{state:?}");
        // Une portée choisie pendant une relecture la remplace.
        follow(cx);
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Branch("main".into()), cx)).detach();
        cx.run_until_parked();
        held.answer(5, Ok(comparison("/w/depot", held.call(5).2, "trop tard")));
        held.answer(6, Ok(comparison("/w/depot", held.call(6).2, "branche")));
        cx.run_until_parked();
        assert_eq!(marque(&diff(&compare, cx).state).as_deref(), Some("branche"));
        assert_eq!(held.count(), 7);
    }

    /// « je change la base pendant un chargement lent : la première réponse arrive en dernier »
    #[gpui_kit::test]
    fn reponses_hors_ordre(cx: &mut TestAppContext) {
        let held = Held::default();
        let (_, compare) = setup(cx, Some(held.clone()));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Branch("main".into()), cx)).detach();
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Loading { previous: None }));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("2222222c".into()), cx)).detach();
        cx.run_until_parked();
        assert_eq!(held.count(), 2);
        let (repo, scope, g1) = held.call(0);
        assert_eq!((repo.as_str(), scope), ("/w/depot", Scope::Branch { reference: "main".into(), head: "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into() }));
        let (_, scope, g2) = held.call(1);
        assert_eq!(scope, Scope::Commits { base: "2222222c".into(), head: "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into() });
        held.answer(1, Ok(comparison("/w/depot", g2, "récent")));
        held.answer(0, Ok(comparison("/w/depot", g1, "ancien")));
        cx.run_until_parked();
        let d = diff(&compare, cx);
        assert_eq!(d.scope, DiffScope::Commit("2222222c".into()));
        assert_eq!(marque(&d.state).as_deref(), Some("récent"));
        let ScopeState::Ready(view) = &d.state else { panic!("prêt attendu : {:?}", d.state) };
        assert_eq!(bound_text(&view.base), "ancêtre commun avec main (2222222ccc) · 0000000aaa".replace("ancêtre commun avec", tr("common ancestor with", "ancêtre commun avec")));
        assert!(local_text(&view.local).is_some());
        // Les deux présentations retrouvent les mêmes lignes modifiées.
        let rows = &view.files[0].rows;
        assert_eq!(changed_unified(rows), changed_split(rows, &split_rows(rows)));

        // Même portée redemandée (même chemin affiché) : la réponse de la première est écartée.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        let (g3, g4) = (held.call(2).2, held.call(3).2);
        held.answer(3, Ok(comparison("/w/depot", g4, "dernier")));
        held.answer(2, Ok(comparison("/w/depot", g3, "obsolète")));
        cx.run_until_parked();
        assert_eq!(marque(&diff(&compare, cx).state).as_deref(), Some("dernier"));
        // Une demande remplacée avant son départ n'appelle jamais la source.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("abcdef1".into()), cx)).detach();
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Branch("main".into()), cx)).detach();
        cx.run_until_parked();
        assert_eq!(held.count(), 5);
        assert!(matches!(held.call(4).1, Scope::Branch { .. }));
        // Revenir à la session ne relit rien et ignore la réponse encore en vol.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Session, cx)).detach();
        cx.run_until_parked();
        let g5 = held.call(4).2;
        held.answer(4, Ok(comparison("/w/depot", g5, "trop tard")));
        cx.run_until_parked();
        assert_eq!(diff(&compare, cx).state, ScopeState::Session);
        assert_eq!(held.count(), 5);
    }

    /// « les branches proposées viennent du dossier de la session, et le suivent »
    #[gpui_kit::test]
    fn branches_proposees_du_bon_dossier(cx: &mut TestAppContext) {
        let (store, compare) = setup(cx, Some(Held::default()));
        let listed = |cx: &mut TestAppContext| compare.read_with(cx, |d, _| d.refs_of(ID).cloned().map(|r| r.unwrap().branches));
        compare.update(cx, |d, cx| d.load_refs(ID, false, cx)).detach();
        assert_eq!(listed(cx), None);
        cx.run_until_parked();
        assert_eq!(listed(cx), Some(vec!["/w/depot".to_string()]));
        // Le dossier change pendant une lecture : sa réponse est écartée.
        compare.update(cx, |d, cx| d.load_refs(ID, true, cx)).detach();
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/autre") }));
        compare.update(cx, |d, cx| d.load_refs(ID, false, cx)).detach();
        assert_eq!(listed(cx), None);
        cx.run_until_parked();
        assert_eq!(listed(cx), Some(vec!["/w/autre".to_string()]));
        // Sans accès déclaré, rien n'est proposé.
        compare.update(cx, |d, cx| d.set_source(None, cx));
        compare.update(cx, |d, cx| d.load_refs(ID, true, cx)).detach();
        cx.run_until_parked();
        assert_eq!(listed(cx), None);
    }

    #[gpui_kit::test]
    fn dev_ins_170_nouvelle_connexion_meme_chemin(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        compare.update(cx, |d, cx| d.load_refs(ID, false, cx)).detach();
        cx.run_until_parked();
        assert!(compare.read_with(cx, |d, _| d.refs_of(ID).is_some()));
        store.update(cx, |s, _| s.epoch += 1);
        let new = held.delay_refs();
        compare.update(cx, |d, cx| d.load_refs(ID, false, cx)).detach();
        assert!(compare.read_with(cx, |d, _| d.refs_of(ID).is_none()), "ancien cache après reconnexion");
        new.send(Refs { branches: vec!["autre".into()], ..Refs::default() }).unwrap();
        cx.run_until_parked();
        compare.read_with(cx, |d, _| assert_eq!(d.refs_of(ID).unwrap().as_ref().unwrap().branches, ["autre"]));
    }

    #[gpui_kit::test]
    fn dev_ins_170_dernier_releve_du_meme_dossier(cx: &mut TestAppContext) {
        let held = Held::default();
        let (_store, compare) = setup(cx, Some(held.clone()));
        for reset in ["rafraîchir", "oublier", "remplacer", "déconnecter"] {
            let old = held.delay_refs();
            let new = held.delay_refs();
            compare.update(cx, |d, cx| d.load_refs(ID, true, cx)).detach();
            match reset {
                "oublier" => compare.update(cx, |d, cx| d.forget(ID, cx)),
                "remplacer" => compare.update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx)),
                "déconnecter" => cx.update(DiffCompare::disconnect),
                _ => {}
            }
            compare.update(cx, |d, cx| d.load_refs(ID, true, cx)).detach();
            new.send(Refs { branches: vec!["actuelle".into()], ..Refs::default() }).unwrap();
            cx.run_until_parked();
            let _ = old.send(Refs { branches: vec!["périmée".into()], ..Refs::default() });
            cx.run_until_parked();
            compare.read_with(cx, |d, _| {
                assert_eq!(d.refs_of(ID).unwrap().as_ref().unwrap().branches, ["actuelle"], "{reset}");
            });
        }
    }

    /// « sans accès Git ou sans point prouvé, la portée est indisponible, avec son motif »
    #[gpui_kit::test]
    fn indisponible_sans_borne_prouvee(cx: &mut TestAppContext) {
        let (store, compare) = setup(cx, None);
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(ref r) if r == &unavailable_text()));

        // Avec un accès, un dernier tour sans point avant reste indisponible, sans comparaison.
        let held = Held::default();
        compare.update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx));
        let mock: MockHarness = cx.update(crate::harness::harness_client).mock().cloned().expect("mock");
        mock.set_override(
            "harness_journal",
            Some(Arc::new(|_, _| Box::pin(async { Ok(json!([{"seq": 3, "tsMs": 0, "taskId": ID, "turn": 3, "kind": "checkpoint.created", "payload": {"commit": "3333333ddd"}}])) }))),
        );
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::LastTurn, cx)).detach();
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(ref r) if r.contains('3')));
        assert_eq!(held.count(), 0);

        // Dossier inconnu : indisponible.
        store.update(cx, |s, _| s.changes.remove(ID));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("abcdef1".into()), cx)).detach();
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(_)));
        assert_eq!(held.count(), 0);
    }

    /// « les points du tour sont comparés dans le dossier de la session ; un autre dossier est écarté »
    #[gpui_kit::test]
    fn dernier_tour_dans_le_bon_dossier(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        let mock: MockHarness = cx.update(crate::harness::harness_client).mock().cloned().expect("mock");
        let asked = Arc::new(Mutex::new(None::<Value>));
        let seen = asked.clone();
        mock.set_override(
            "harness_journal",
            Some(Arc::new(move |params: Value, _| {
                *seen.lock() = Some(params);
                Box::pin(async {
                    Ok(json!([
                        {"seq": 30, "tsMs": 0, "taskId": ID, "turn": 3, "kind": "checkpoint.created", "payload": {"commit": "3333333ddd"}},
                        {"seq": 20, "tsMs": 0, "taskId": ID, "turn": 2, "kind": "checkpoint.created", "payload": {"commit": "2222222ccc"}},
                    ]))
                })
            })),
        );
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::LastTurn, cx)).detach();
        cx.run_until_parked();
        let params = asked.lock().clone().expect("journal lu");
        assert_eq!((params["kind"].as_str(), params["taskId"].as_str()), (Some("checkpoint.created"), Some(ID)));
        let (repo, scope, g) = held.call(0);
        assert_eq!((repo.as_str(), scope), ("/w/depot", Scope::Commits { base: "2222222ccc".into(), head: "3333333ddd".into() }));
        held.answer(0, Ok(comparison("/w/depot", g, "tour")));
        cx.run_until_parked();
        let d = diff(&compare, cx);
        assert_eq!(d.state.view().and_then(|v| v.turn), Some(3));

        // Le dossier change pendant la lecture : la réponse de l'ancien dossier n'est pas montrée.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: changes("/w/autre") }));
        let g = held.call(1).2;
        held.answer(1, Ok(comparison("/w/depot", g, "autre dossier")));
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(_)));

        // Refus de la source : motif explicite, la dernière comparaison reste lisible.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("0123456789".into()), cx)).detach();
        cx.run_until_parked();
        held.answer(2, Err("Révision introuvable : 0123456789".into()));
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Error { ref error, .. } if error.contains("0123456789")));
        // Oublier la session écarte toute réponse en vol.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        compare.update(cx, |d, cx| d.forget(ID, cx));
        let g = held.call(3).2;
        held.answer(3, Ok(comparison("/w/autre", g, "après oubli")));
        cx.run_until_parked();
        assert_eq!(diff(&compare, cx), TaskDiff::default());
        // Déconnexion : même effet, la réponse tardive ne revient pas.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        assert!(matches!(diff(&compare, cx).state, ScopeState::Loading { .. }));
        cx.update(DiffCompare::disconnect);
        let g = held.call(4).2;
        held.answer(4, Ok(comparison("/w/autre", g, "après déconnexion")));
        cx.run_until_parked();
        assert_eq!(diff(&compare, cx), TaskDiff::default());
    }

    /// Dépôt de recette (répertoire temporaire neuf) : `git` lancé directement, identité fixée.
    fn git(repo: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// `CoreSource` attendue sur place : le planificateur de test refuse un réveil venu d'un fil
    /// tokio. Même chemin que l'application (`CoreSource::on_core`, runtime et backend de `Core`).
    struct BlockingCore(Arc<inser_core::Core>);

    impl CompareSource for BlockingCore {
        fn compare(&self, repo: String, scope: Scope, generation: u64, _cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
            let run = CoreSource::on_core(self.0.clone(), inser_core::commands::LOCAL.into(), repo, scope, generation);
            futures::future::ready(self.0.runtime().block_on(run)).boxed_local()
        }
    }

    fn wait_ready(compare: &Entity<DiffCompare>, cx: &mut TestAppContext) -> ScopeView {
        cx.run_until_parked();
        match compare.read_with(cx, |d, _| d.diff_of(ID).state.clone()) {
            ScopeState::Ready(view) => view,
            other => panic!("comparaison attendue : {other:?}"),
        }
    }

    fn changed_of(view: &ScopeView, path: &str) -> (Vec<u32>, Vec<u32>) {
        let file = view.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} absent"));
        let unified = changed_unified(&file.rows);
        // SC-009 : les deux présentations retrouvent exactement les mêmes lignes modifiées.
        assert_eq!(unified, changed_split(&file.rows, &split_rows(&file.rows)), "{path}");
        (unified.removed.into_iter().collect(), unified.added.into_iter().collect())
    }

    /// SC-009 de bout en bout : la vraie source (`CoreSource`, runtime de `Core`, backend local)
    /// sur quatre couples de révisions et un état local connus, depuis le dossier de la session.
    #[gpui_kit::test]
    fn sc009_quatre_couples_et_local_sur_un_vrai_depot(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("dépôt");
        std::fs::create_dir(&repo).unwrap();
        let write = |name: &str, text: &[u8]| std::fs::write(repo.join(name), text).unwrap();
        git(&repo, &["init", "-q"]);
        write("garde.txt", b"a\nb\nc\nd\n");
        write("ancien nom.txt", b"1\n2\n3\n4\n5\n6\n7\n8\n");
        write("parti.txt", b"x\n");
        write("logo.bin", b"\x00\x01png");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "base"]);
        let c0 = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-qb", "autre"]);
        write("garde.txt", b"a\nb\nc\nd\ne\n");
        git(&repo, &["commit", "-qam", "autre"]);
        git(&repo, &["checkout", "-q", "main"]);
        // Trois tours.
        write("garde.txt", b"a\nB\nc\nd\n");
        git(&repo, &["commit", "-qam", "tour 1"]);
        let c1 = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["mv", "ancien nom.txt", "nouveau nom.txt"]);
        write("nouveau nom.txt", b"1\n2\n3\n4\n5\n6\n7\nhuit\n");
        git(&repo, &["rm", "-q", "parti.txt"]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "tour 2"]);
        let c2 = git(&repo, &["rev-parse", "HEAD"]);
        write("logo.bin", b"\x00\x02png");
        write("garde.txt", b"a\nB\nc\nD\n");
        git(&repo, &["commit", "-qam", "tour 3"]);
        let c3 = git(&repo, &["rev-parse", "HEAD"]);
        // Modification locale ultérieure, et un fichier non suivi.
        write("garde.txt", b"a\nB\nC\nD\n");
        write("brouillon.txt", b"neuf\n");

        let core = Arc::new(inser_core::Core::new(inser_core::Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap());
        let store = fresh_with(cx, options());
        let mut data = changes(&repo.to_string_lossy());
        data.base = c0.clone();
        data.checkpoint = Some(c3.clone());
        store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data }));
        let compare = cx.update(DiffCompare::global);
        // Sans `CoreHandle`, la vraie `CoreSource` se déclare indisponible au lieu d'échouer.
        compare.update(cx, |d, cx| d.set_source(Some(Rc::new(CoreSource { machine: inser_core::commands::LOCAL.into() })), cx));
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        cx.run_until_parked();
        assert!(matches!(compare.read_with(cx, |d, _| d.diff_of(ID).state.clone()), ScopeState::Error { ref error, .. } if error == &unavailable_text()));
        compare.update(cx, |d, cx| d.set_source(Some(Rc::new(BlockingCore(core.clone()))), cx));
        let mock: MockHarness = cx.update(crate::harness::harness_client).mock().cloned().expect("mock");
        let journal = json!([
            {"seq": 30, "tsMs": 0, "taskId": ID, "turn": 3, "kind": "checkpoint.created", "payload": {"commit": c3}},
            {"seq": 20, "tsMs": 0, "taskId": ID, "turn": 2, "kind": "checkpoint.created", "payload": {"commit": c2}},
            {"seq": 10, "tsMs": 0, "taskId": ID, "turn": 1, "kind": "checkpoint.created", "payload": {"commit": c1}},
        ]);
        mock.set_override("harness_journal", Some(Arc::new(move |_, _| {
            let journal = journal.clone();
            Box::pin(async move { Ok(journal) })
        })));

        // 1. Dernier tour : point du tour 2 → point du tour 3.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::LastTurn, cx)).detach();
        let view = wait_ready(&compare, cx);
        assert_eq!((view.turn, view.base.oid.as_deref(), view.head.oid.as_deref()), (Some(3), Some(c2.as_str()), Some(c3.as_str())));
        assert_eq!(changed_of(&view, "garde.txt"), (vec![4], vec![4]));
        assert_eq!(view.files.iter().find(|f| f.path == "logo.bin").map(|f| f.detail()), Some(Detail::Binary));
        // La modification locale ultérieure reste distincte, hors des bornes.
        assert_eq!((view.local.unstaged, view.local.untracked), (1, 1));

        // 2. Branche de référence : depuis l'ancêtre commun, jusqu'au dernier point de la session.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Branch("autre".into()), cx)).detach();
        let view = wait_ready(&compare, cx);
        assert_eq!((view.base.oid.as_deref(), view.head.oid.as_deref()), (Some(c0.as_str()), Some(c3.as_str())));
        assert_eq!(changed_of(&view, "garde.txt"), (vec![2, 4], vec![2, 4]));
        let moved = view.files.iter().find(|f| f.path == "nouveau nom.txt").expect("renommage");
        assert_eq!(moved.old_path.as_deref(), Some("ancien nom.txt"));
        assert_eq!(changed_of(&view, "nouveau nom.txt"), (vec![8], vec![8]));
        assert_eq!(changed_of(&view, "parti.txt"), (vec![1], vec![]));

        // 3. Commit explicite (abrégé) → tête choisie.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit(c1[..9].to_string()), cx)).detach();
        let view = wait_ready(&compare, cx);
        assert_eq!(view.base.oid.as_deref(), Some(c1.as_str()));
        assert_eq!(changed_of(&view, "garde.txt"), (vec![4], vec![4]));

        // 4. La branche divergente comme commit de départ : ses propres lignes apparaissent retirées.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("autre".into()), cx)).detach();
        let view = wait_ready(&compare, cx);
        assert_eq!(changed_of(&view, "garde.txt"), (vec![2, 4, 5], vec![2, 4]));

        // État local : modifié et non suivi, séparés, base HEAD.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
        let view = wait_ready(&compare, cx);
        assert_eq!(view.base.oid.as_deref(), Some(c3.as_str()));
        let parts: Vec<(Option<Part>, &str)> = view.files.iter().map(|f| (f.part, f.path.as_str())).collect();
        assert_eq!(parts, [(Some(Part::Unstaged), "garde.txt"), (Some(Part::Untracked), "brouillon.txt")]);
        assert_eq!(changed_of(&view, "garde.txt"), (vec![3], vec![3]));
        assert_eq!((view.files[1].detail(), changed_of(&view, "brouillon.txt")), (Detail::Lines, (vec![], vec![1])));

        // Révision absente : refus explicite de la vraie source.
        compare.update(cx, |d, cx| d.choose(ID, DiffScope::Commit("0123456789abcdef".into()), cx)).detach();
        cx.run_until_parked();
        let state = compare.read_with(cx, |d, _| d.diff_of(ID).state.clone());
        assert!(matches!(&state, ScopeState::Error { error, .. } if error.contains("0123456789abcdef")), "{state:?}");
        // Lecture seule : rien n'a bougé dans le dépôt.
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), c3);
        // (la sortie est rognée : « M » est en seconde colonne, modification non indexée).
        assert_eq!(git(&repo, &["status", "--porcelain"]), "M garde.txt\n?? brouillon.txt");
        assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
    }

    /// « une portion absente ou un binaire restent explicites dans la vue chargée »
    #[test]
    fn etats_explicites_apres_chargement() {
        let mut c = comparison("/w/depot", 1, "x");
        c.files[0].lines.clear();
        c.files[0].omitted = Some(inser_core::git::compare::Omitted::TotalLimit);
        let view = ScopeView::of(DiffScope::Local, None, c);
        assert!(matches!(view.files[0].detail(), Detail::Omitted(_)));
        assert_eq!(view.files_for("garde.txt").len(), 1);
    }
}
