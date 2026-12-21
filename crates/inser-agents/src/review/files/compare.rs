//! Portée et présentation du diff de revue (US09, FR-009) : session (`harness_changes`, comme
//! avant), dernier tour, modifications locales, branche ou commit, en vue unifiée ou côte à côte.
//!
//! Les points du dernier tour viennent du journal (`checkpoint.created`) de la session ; la
//! comparaison elle-même passe par une [`CompareSource`] qui résout les bornes dans le dossier
//! de la session, avec le backend qui le possède, hors du fil graphique. Sans source déclarée,
//! ou sans point prouvé, la portée est indisponible avec son motif : rien n'est deviné.
//!
//! Chaque demande ouvre une génération ([`Generations`]) : une réponse plus ancienne est
//! écartée, même si elle porte le même chemin, ainsi qu'une réponse d'un autre dossier.
//!
//! Store : [`DiffCompare`] (global) ; événement [`DiffCompareEvent`].

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use inser_core::git::compare::{Bound, Comparison, Generations, LocalSummary, Scope};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use crate::harness::{Changes, JournalCall, JournalEvent, harness_client};
use crate::review::code_lines::DiffFile;
use crate::store::AgentsStore;

/// La portée choisie.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum DiffScope {
    /// Base de session → dernier point (`harness_changes`).
    #[default]
    Session,
    /// Point avant → point après le dernier tour terminé.
    LastTurn,
    /// Indexé, modifié et non suivi, séparément.
    Local,
    /// Depuis l'ancêtre commun avec cette branche.
    Branch(String),
    /// Depuis ce commit.
    Commit(String),
}

impl DiffScope {
    pub fn label(&self) -> String {
        match self {
            DiffScope::Session => tr("Session", "Session").into(),
            DiffScope::LastTurn => tr("Last turn", "Dernier tour").into(),
            DiffScope::Local => tr("Local changes", "Modifications locales").into(),
            DiffScope::Branch(b) => tr_format!("Branch {}", "Branche {}", b),
            DiffScope::Commit(c) => tr_format!("Commit {}", "Commit {}", short(c)),
        }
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

/// Les points du dernier tour, ou pourquoi ils ne sont pas prouvés.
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
    let points: Vec<(i64, i64, &str)> = events
        .iter()
        .filter(|e| e.kind == "checkpoint.created")
        .filter_map(|e| {
            let turn = e.turn.filter(|t| *t > 0)?;
            let commit = e.payload.get("commit").and_then(Value::as_str).filter(|c| is_commit_id(c))?;
            Some((e.seq, turn, commit))
        })
        .collect();
    let Some(&(seq, turn, after)) = points.iter().max_by_key(|p| p.0) else {
        return TurnPoints::Unavailable(tr("No finished turn has a recorded point yet.", "Aucun tour terminé n'a encore de point enregistré.").into());
    };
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
        Some(reference) => tr_format!("common ancestor with {} ({})", "ancêtre commun avec {} ({})", bound.label, short(reference)),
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
    pub repo: String,
    pub base: Bound,
    pub head: Bound,
    pub files: Vec<DiffFile>,
    pub files_omitted: usize,
    pub local: LocalSummary,
    pub worktree_stamp: Option<u64>,
    /// Le tour comparé (portée Dernier tour).
    pub turn: Option<i64>,
}

impl ScopeView {
    fn of(scope: DiffScope, turn: Option<i64>, c: Comparison) -> Self {
        Self {
            scope,
            repo: c.repo,
            base: c.base,
            head: c.head,
            files: c.files.iter().map(DiffFile::from_git).collect(),
            files_omitted: c.files_omitted,
            local: c.local,
            worktree_stamp: c.worktree_stamp,
            turn,
        }
    }

    /// Les entrées d'un chemin (après ou avant renommage) ; en local, une par partie.
    pub fn files_for(&self, path: &str) -> Vec<&DiffFile> {
        self.files.iter().filter(|f| f.path == path || f.old_path.as_deref() == Some(path)).collect()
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
    pub layout: Layout,
    pub state: ScopeState,
}

/// Compare dans le dossier `repo` d'une session, sur le backend qui le possède.
pub trait CompareSource: 'static {
    fn compare(&self, repo: String, scope: Scope, generation: u64, cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>>;

    fn for_session(&self, _task: &str, repo: String, scope: Scope, generation: u64, cx: &App)
        -> LocalBoxFuture<'static, Result<Comparison, String>> {
        self.compare(repo, scope, generation, cx)
    }
}

/// Une machine d'inser-core (`"local"`, `"ssh:…"`) : la comparaison tourne sur le runtime de
/// `Core`, jamais sur le fil graphique.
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

    fn for_session(&self, task: &str, repo: String, scope: Scope, generation: u64, cx: &App)
        -> LocalBoxFuture<'static, Result<Comparison, String>> {
        let Some(client) = crate::harness::current_harness_client(cx) else {
            return futures::future::ready(Err(unavailable_text())).boxed_local();
        };
        if self.machine != inser_core::commands::LOCAL || client.mock().is_some() || !cx.has_global::<inser_ui::core::CoreHandle>() {
            return self.compare(repo, scope, generation, cx);
        }
        use inser_ui::core::CoreHandle;
        let core = CoreHandle::get(cx);
        let task = task.to_string();
        let profile = AgentsStore::try_global(cx).and_then(|s| s.read(cx).connected_profile().map(str::to_owned));
        let created = client.journal(JournalCall {
            limit: 1, kind: Some("task.created".into()), task_id: Some(task.clone()), ..Default::default()
        });
        async move {
            let events = created.await.map_err(|err| err.to_string())?;
            let [event] = events.as_slice() else { return Err(unavailable_text()) };
            if event.task_id != task || event.kind != "task.created" || event.payload.get("repo").and_then(Value::as_str) != Some(repo.as_str()) {
                return Err(unavailable_text());
            }
            let history = match event.payload.get("gitDir") {
                Some(Value::String(value)) => Some(value.clone()),
                None | Some(Value::Null) => None,
                Some(_) => return Err(unavailable_text()),
            };
            let runtime = core.runtime().clone();
            runtime.spawn(async move {
                match history {
                    None => Self::on_core(core, inser_core::commands::LOCAL.into(), repo, scope, generation).await,
                    Some(history) => {
                        let profile = profile.ok_or_else(unavailable_text)?;
                        inser_core::git::compare::compare_folder(Path::new(&repo), Path::new(&profile), Path::new(&history), &scope, generation)
                            .await.map_err(|e| e.to_string())
                    }
                }
            }).await.map_err(|e| e.to_string())?
        }.boxed_local()
    }
}

fn unavailable_text() -> String {
    tr("Git comparison is unavailable for this session folder.", "Comparaison Git indisponible pour le dossier de cette session.").into()
}

/// La portée d'une session a changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffCompareEvent {
    Changed(String),
}

/// Le store des portées.
#[derive(Default)]
pub struct DiffCompare {
    pub tasks: HashMap<String, TaskDiff>,
    generations: Generations<String>,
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

    /// Déclare (ou retire) l'accès Git aux dossiers des sessions. Les réponses en vol sont
    /// écartées : elles venaient de l'ancien accès.
    pub fn set_source(&mut self, source: Option<Rc<dyn CompareSource>>, cx: &mut Context<Self>) {
        self.source = source;
        self.generations.clear();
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

    /// Change de présentation : mêmes lignes, aucune relecture.
    pub fn set_layout(&mut self, task_id: &str, layout: Layout, cx: &mut Context<Self>) {
        self.patch(task_id, |t| t.layout = layout, cx);
    }

    /// Choisit une portée ; seule la réponse de la dernière demande sera appliquée.
    pub fn choose(&mut self, task_id: &str, scope: DiffScope, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.generations.begin(task_id.to_string());
        let id = task_id.to_string();
        let previous = self.diff_of(task_id).state.view().cloned();
        if scope == DiffScope::Session {
            self.patch(&id, |t| (t.scope, t.state) = (DiffScope::Session, ScopeState::Session), cx);
            return Task::ready(());
        }
        let folder = AgentsStore::try_global(cx).and_then(|s| s.read(cx).changes.get(task_id).and_then(|c| c.data()).map(|d| (d.repo.clone(), d.base.clone(), d.checkpoint.clone())));
        let refusal = match (&folder, &self.source) {
            (None, _) => Some(tr("The session folder is not known yet.", "Le dossier de la session n'est pas encore connu.").to_string()),
            (Some((repo, ..)), _) if repo.is_empty() => Some(tr("The session folder is not known yet.", "Le dossier de la session n'est pas encore connu.").to_string()),
            (_, None) => Some(unavailable_text()),
            _ => None,
        };
        if let Some(reason) = refusal {
            self.patch(&id, |t| (t.scope, t.state) = (scope, ScopeState::Unavailable(reason)), cx);
            return Task::ready(());
        }
        let (repo, base, checkpoint) = folder.expect("dossier connu");
        let source = self.source.clone().expect("source déclarée");
        // La tête choisie : le dernier point de la session, sinon HEAD du dossier.
        let head = checkpoint.clone().filter(|c| is_commit_id(c)).unwrap_or_else(|| "HEAD".into());
        let chosen = scope.clone();
        self.patch(&id, |t| (t.scope, t.state) = (chosen, ScopeState::Loading { previous }), cx);
        let journal = (scope == DiffScope::LastTurn).then(|| {
            harness_client(cx).journal(JournalCall { limit: 200, kind: Some("checkpoint.created".into()), task_id: Some(id.clone()), ..Default::default() })
        });
        cx.spawn(async move |this, cx| {
            let (target, turn) = match (scope.clone(), journal) {
                (DiffScope::LastTurn, Some(read)) => {
                    let points = match read.await {
                        Ok(events) if events.iter().all(|e| e.task_id == id) => last_turn_points(&events, &base),
                        Ok(_) => TurnPoints::Unavailable(tr("The journal belongs to another session.",
                            "Ce journal contient un point d’une autre session.").into()),
                        Err(e) => TurnPoints::Unavailable(tr_format!("Turn points unreadable: {}", "Points de tour illisibles : {}", e)),
                    };
                    match points {
                        TurnPoints::Ready { turn, before, after } => (Scope::Commits { base: before, head: after }, Some(turn)),
                        TurnPoints::Unavailable(reason) => {
                            let _ = this.update(cx, |d, cx| {
                                if d.generations.is_current(&id, generation) {
                                    d.patch(&id, |t| t.state = ScopeState::Unavailable(reason), cx);
                                }
                            });
                            return;
                        }
                    }
                }
                (DiffScope::Local, _) => (Scope::Local, None),
                (DiffScope::Branch(reference), _) => (Scope::Branch { reference, head }, None),
                (DiffScope::Commit(commit), _) => (Scope::Commits { base: commit, head }, None),
                (DiffScope::Session | DiffScope::LastTurn, _) => return,
            };
            let Ok(answer) = this.update(cx, |d, cx| {
                d.generations.is_current(&id, generation).then(|| source.for_session(&id, repo.clone(), target, generation, cx))
            }) else {
                return;
            };
            let Some(answer) = answer else { return };
            let answer = answer.await;
            let _ = this.update(cx, |d, cx| {
                if !d.generations.is_current(&id, generation) {
                    return;
                }
                // Le dossier de la session a pu changer pendant la lecture.
                let current = AgentsStore::try_global(cx).is_some_and(|s| {
                    let s = s.read(cx);
                    s.changes.get(&id).and_then(|c| c.data()).is_some_and(|data|
                        data.repo == repo && data.base == base && data.checkpoint == checkpoint)
                });
                let state = match answer {
                    Ok(c) if c.generation != generation => return,
                    Ok(c) if !current || c.repo != repo => {
                        ScopeState::Unavailable(tr("The session folder or revision changed during the comparison.", "Le dossier ou la révision de la session a changé pendant la comparaison.").into())
                    }
                    Ok(c) => ScopeState::Ready(ScopeView::of(scope, turn, c)),
                    Err(error) => {
                        let previous = d.diff_of(&id).state.view().cloned();
                        ScopeState::Error { error, previous }
                    }
                };
                d.patch(&id, |t| t.state = state, cx);
            });
        })
    }

    /// Une autre connexion peut servir les mêmes identifiants dans un autre dossier : tout est
    /// oublié et les réponses en vol sont écartées (comme `TaskFiles::disconnect`).
    pub fn disconnect(cx: &mut App) {
        if let Some(store) = cx.try_global::<DiffCompareGlobal>().map(|g| g.0.clone()) {
            store.update(cx, |d, cx| {
                d.generations.clear();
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
        self.generations.forget(&task_id.to_string());
        if self.tasks.remove(task_id).is_some() {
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
    }

    /// Une source dont chaque réponse est donnée par le test, dans l'ordre voulu.
    #[derive(Clone, Default)]
    struct Held {
        calls: Rc<RefCell<Vec<Call>>>,
    }

    impl Held {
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
        fn compare(&self, repo: String, scope: Scope, generation: u64, _cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
            let (tx, rx) = oneshot::channel();
            self.calls.borrow_mut().push((repo, scope, generation, Some(tx)));
            rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
        }
    }

    fn changes(repo: &str) -> Changes {
        Changes {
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
            }],
            files_omitted: 0,
            local: LocalSummary { staged: 0, unstaged: 1, untracked: 0, conflicted: 0 },
            worktree_stamp: None,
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
    fn meme_dossier_mais_nouveau_point_ou_reponse_d_une_autre_racine(cx: &mut TestAppContext) {
        let held = Held::default();
        let (store, compare) = setup(cx, Some(held.clone()));
        for index in 0..2 {
            compare.update(cx, |d, cx| d.choose(ID, DiffScope::Local, cx)).detach();
            cx.run_until_parked();
            if index == 0 {
                let mut next = changes("/w/depot");
                next.checkpoint = Some("abcdef01234567".into());
                store.update(cx, |s, _| s.changes.insert(ID.into(), ChangesSlot::Ready { data: next }));
            }
            let generation = held.call(index).2;
            held.answer(index, Ok(comparison(if index == 0 { "/w/depot" } else { "/w/autre" }, generation, "écart")));
            cx.run_until_parked();
            assert!(matches!(diff(&compare, cx).state, ScopeState::Unavailable(_)));
        }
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
        // Changer de vue pendant le chargement : aucune relecture.
        compare.update(cx, |d, cx| d.set_layout(ID, Layout::Split, cx));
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
        assert_eq!((d.scope, d.layout), (DiffScope::Commit("2222222c".into()), Layout::Split));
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
        assert_eq!(view.files[1].detail(), Detail::Untracked);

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
