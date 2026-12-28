//! Arrêt du tour vu par le client. Le numéro affiché seul ne vaut pas une attestation.
use super::{AgentsStore, App, ControlMcp, ControlSnapshot, Global, is_archived, publish_profile};
use crate::harness::{HarnessClient, HarnessTransport, Isolation, JournalCall, JournalEvent, Role, current_harness_client};
use crate::store::AgentsEvent;
use gpui_kit::Entity;
use inser_core::control_mcp::ObservedTurn;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::Duration;

const MAX_READS: usize = 4;
const ENDS: [&str; 3] = ["turn.finished", "turn.failed", "turn.interrupted"];
const HISTORY: [&str; 6] = [
    "task.created", "session.start_admitted", "session.start_no_turn",
    "session.start_failed", "task.reopened", "task.workers",
];

/// Le premier événement visible du tour est stable pendant les deltas.
/// Sous Bash, son numéro est une position dans le fil, jamais une séquence du journal.
#[derive(Clone, PartialEq, Eq)]
struct Target {
    store: gpui_kit::EntityId,
    profile: String,
    generation: u64,
    epoch: u64,
    repo: String,
    turn: u32,
    first: (i64, i64),
    transcript: i64,
    revision: Option<u64>,
    bash: bool,
}

impl Target {
    fn current(s: &AgentsStore, id: &str, cx: &App) -> Option<Self> {
        let task = s.tasks.get(id)?;
        if task.task_id != id || !s.targeted_stop_offered() || is_archived(&s.catalog, id)
            || task.repo.trim().is_empty() || s.stopping_turn(id) || s.turn_edit_busy(id) || s.deleting.contains(id)
            || !matches!((s.is_bash(), task.isolation), (true, None | Some(Isolation::Bash)) | (false, Some(Isolation::Kernel)))
        {
            return None;
        }
        let turn = s.visible_turn(id)?;
        let first = s.logs.get(id)?.entries.iter().find(|e| {
            e.turn == Some(i64::from(turn)) && (!s.is_bash() || e.role == Role::User)
        })?;
        Some(Self {
            store: AgentsStore::try_global(cx)?.entity_id(),
            profile: s.draft_profile(),
            generation: s.connection_generation(),
            epoch: s.epoch,
            repo: task.repo.clone(),
            turn,
            first: (first.seq, first.ts_ms),
            transcript: s.transcript_revision(id),
            revision: s.conversation_revision(id),
            bash: s.is_bash(),
        })
    }

    fn reads_creation_history(&self) -> bool {
        !self.bash && self.turn == 1
    }

    /// Les deux lectures sont triées de la plus récente à la plus ancienne.
    /// La première ne garde aucun texte du message de départ.
    fn started(&self, id: &str, rows: &[JournalEvent]) -> Option<(i64, i64)> {
        let start = rows.first()?;
        if rows.len() > 2 || start.kind != "turn.started" || start.task_id != id
            || start.turn != Some(i64::from(self.turn)) || start.seq <= 0 || start.ts_ms <= 0
        {
            return None;
        }
        if let Some(prior) = rows.get(1)
            && (prior.task_id != id || prior.seq <= 0 || prior.seq >= start.seq
                || !ENDS.contains(&prior.kind.as_str()) && prior.kind != "turn.started"
                || prior.turn.is_none_or(|t| t <= 0 || t >= i64::from(self.turn)))
        {
            return None;
        }
        if self.bash {
            // Bash date lui-même le message, juste après avoir daté son événement.
            if self.first.0 <= 0 || self.first.1 < start.ts_ms {
                return None;
            }
        } else if self.first != (start.seq, start.ts_ms) {
            return None;
        }
        Some((start.seq, start.ts_ms))
    }

    fn prove(&self, id: &str, started: (i64, i64), history: &[JournalEvent]) -> Option<ObservedTurn> {
        let (created, rest) = history.split_last()?;
        if created.kind != "task.created" || created.turn.is_some()
            || created.payload.get("repo")?.as_str()? != self.repo
            || created.ts_ms <= 0 || created.ts_ms > started.1
            || history.len() > self.history_limit() as usize
            || history.windows(2).any(|p| p[0].seq <= p[1].seq)
            || history.iter().any(|e| e.task_id != id || e.seq <= 0 || e.seq >= started.0)
            || rest.iter().any(|e| !self.reads_creation_history() || !HISTORY[1..].contains(&e.kind.as_str()))
        {
            return None;
        }
        if !self.bash {
            let folder = created.payload.get("worktree")?.as_str()?;
            let in_place = created.payload.get("inPlace")?.as_bool()?;
            if folder.is_empty() || in_place != (folder == self.repo) {
                return None;
            }
            // Même domaine que targeted_stop_allowed du Kernel. Une projection
            // coupée peut conserver les chemins sans conserver le rôle.
            if !in_place {
                let mut admissions = rest.iter().filter(|e| e.kind == "session.start_admitted");
                if self.turn != 1 || created.payload.contains_key("truncated")
                    || created.payload.get("worker").is_some_and(|v| !v.is_null())
                    || admissions.next()?.turn.is_some() || admissions.next().is_some()
                    || rest.iter().any(|e| !matches!(e.kind.as_str(), "session.start_admitted" | "task.workers"))
                    || rest.iter().find(|e| e.kind == "task.workers")
                        .is_some_and(|e| e.payload.get("enabled").and_then(|v| v.as_bool()) != Some(false))
                {
                    return None;
                }
            }
        }
        Some(ObservedTurn {
            created_seq: created.seq, created_ms: created.ts_ms, turn: self.turn,
            started_seq: started.0, generation: self.generation,
        })
    }

    fn history_limit(&self) -> u32 {
        if self.reads_creation_history() { 8 } else { 2 }
    }

    async fn read(&self, id: &str, client: &HarnessClient, mut current: impl FnMut() -> bool) -> Option<ObservedTurn> {
        let read = |kinds: &[&str], limit| {
            let call = JournalCall {
                task_id: Some(id.to_owned()), limit,
                kinds: Some(kinds.iter().map(|name| (*name).into()).collect()),
                ..Default::default()
            };
            if self.bash { client.bash_journal(call) } else { client.journal(call) }
        };
        if !current() { return None }
        let started = self.started(id, &read(&["turn.started", ENDS[0], ENDS[1], ENDS[2]], 2).await.ok()?)?;
        if !current() { return None }
        let kinds = if self.reads_creation_history() { &HISTORY[..] } else { &HISTORY[..1] };
        self.prove(id, started, &read(kinds, self.history_limit()).await.ok()?)
    }
}

struct Slot {
    target: Rc<Target>,
    source: Source,
    proof: Option<ObservedTurn>,
}

enum Source {
    Session(Weak<dyn HarnessTransport>),
    #[cfg(test)]
    Test,
}

fn client_for(s: &AgentsStore, cx: &App) -> Option<HarnessClient> {
    let client = current_harness_client(cx)?;
    (s.targeted_stop_offered() && client.is_real() && s.same_session_source(&client)
        && (s.is_bash() || s.harness_announces("harness_journal"))).then_some(client)
}

impl Source {
    fn matches(&self, client: &HarnessClient) -> bool {
        match self {
            Self::Session(transport) => transport.ptr_eq(&Arc::downgrade(client.transport())),
            #[cfg(test)]
            Self::Test => false,
        }
    }
}

#[derive(Default)]
struct Observations {
    by_id: HashMap<String, Slot>,
    active: usize,
}
impl Global for Observations {}

pub(crate) fn observed_turn(s: &AgentsStore, id: &str, cx: &App) -> Option<ObservedTurn> {
    let slot = cx.try_global::<Observations>()?.by_id.get(id)?;
    let proof = slot.proof?;
    let target = Target::current(s, id, cx)?;
    let same = match &slot.source {
        Source::Session(_) => slot.source.matches(&client_for(s, cx)?),
        #[cfg(test)]
        Source::Test => true,
    };
    if !same {
        return None;
    }
    (*slot.target == target && proof.generation == target.generation && proof.turn == target.turn).then_some(proof)
}

#[cfg(test)]
pub(crate) fn snapshot_with_observations(store: &AgentsStore, cx: &App) -> ControlSnapshot {
    let mut snapshot = super::snapshot_from_store(store);
    for session in &mut snapshot.sessions {
        session.stop_target = observed_turn(store, &session.key, cx);
    }
    snapshot
}

#[cfg(test)]
pub(crate) fn set_test_observation(s: &AgentsStore, id: &str, proof: ObservedTurn, cx: &mut App) {
    let Some(target) = Target::current(s, id, cx) else { return };
    cx.default_global::<Observations>().by_id.insert(id.into(), Slot {
        target: Rc::new(target), source: Source::Test, proof: Some(proof),
    });
}

pub(super) fn clear(cx: &mut App) {
    if cx.has_global::<Observations>() {
        cx.global_mut::<Observations>().by_id.clear();
    }
}

/// Une seule demande par tour visible, y compris si le journal n'a pas répondu.
/// Le pointeur de la demande interdit qu'une réponse retardée revive après une
/// disparition de la session, même si les mêmes identifiants sont réutilisés.
impl Observations {
    fn finish(&mut self, id: &str, target: &Rc<Target>, proof: Option<ObservedTurn>) {
        self.active -= 1;
        if let Some(slot) = self.by_id.get_mut(id)
            && Rc::ptr_eq(&slot.target, target)
        {
            slot.proof = proof;
        }
    }
}

fn launch(server: Arc<ControlMcp>, store: Entity<AgentsStore>, client: HarnessClient, id: String, target: Rc<Target>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let current = |cx: &App| {
            let s = store.read(cx);
            AgentsStore::try_global(cx).as_ref() == Some(&store)
                && cx.global::<Observations>().by_id.get(&id).is_some_and(|slot| Rc::ptr_eq(&slot.target, &target))
                && client_for(s, cx).is_some_and(|c| c.same(&client))
                && Target::current(s, &id, cx).as_ref() == Some(&*target)
                && server.stop_projects().contains(&super::control_project_key(&target.repo))
        };
        let timer = cx.background_executor().timer(Duration::from_secs(8));
        let read = target.read(&id, &client, || cx.update(|cx| current(cx)));
        let proof = match futures::future::select(Box::pin(read), Box::pin(timer)).await {
            futures::future::Either::Left((proof, _)) => proof,
            futures::future::Either::Right(_) => None,
        };
        cx.update(|cx| {
            let proof = proof.filter(|_| current(cx));
            cx.global_mut::<Observations>().finish(&id, &target, proof);
            if AgentsStore::try_global(cx).as_ref() == Some(&store) {
                publish_profile(&server, &store, false, cx);
            }
        });
    }).detach();
}

pub(super) fn complete(snapshot: &mut ControlSnapshot, server: &Arc<ControlMcp>, store: &Entity<AgentsStore>, cx: &mut App) {
    let projects = server.stop_projects();
    let Some(client) = (!projects.is_empty() && AgentsStore::try_global(cx).as_ref() == Some(store))
        .then(|| client_for(store.read(cx), cx)).flatten() else {
        clear(cx);
        return;
    };
    let cache = cx.default_global::<Observations>();
    let mut previous = std::mem::take(&mut cache.by_id);
    let mut free = MAX_READS.saturating_sub(cache.active);
    let mut next = HashMap::new();
    let mut reads = Vec::new();
    for session in &mut snapshot.sessions {
        if session.turn.is_none() || !projects.contains(&session.project) {
            continue;
        }
        let id = &session.key;
        let Some(target) = Target::current(store.read(cx), id, cx) else { continue };
        if let Some(slot) = previous.remove(id).filter(|slot| *slot.target == target && slot.source.matches(&client)) {
            session.stop_target = slot.proof;
            next.insert(id.clone(), slot);
        } else if free > 0 {
            free -= 1;
            let target = Rc::new(target);
            reads.push((id.clone(), target.clone()));
            let source = Source::Session(Arc::downgrade(client.transport()));
            next.insert(id.clone(), Slot { target, source, proof: None });
        }
    }
    let cache = cx.global_mut::<Observations>();
    cache.by_id = next;
    cache.active += reads.len();
    for (id, target) in reads {
        launch(server.clone(), store.clone(), client.clone(), id, target, cx);
    }
}

pub(super) fn watch(server: &Arc<ControlMcp>, store: &Entity<AgentsStore>, cx: &mut App) {
    // Deux statuts peuvent arriver avant la même notification du store.
    cx.subscribe(store, |_, event, cx| {
        let AgentsEvent::Update(update) = event else { return };
        let id = match update {
            crate::harness::Update::Status { task_id, state, .. } if *state != crate::harness::TaskState::Running => task_id,
            crate::harness::Update::TranscriptChanged { task_id, .. } => task_id,
            _ => return,
        };
        if cx.has_global::<Observations>() {
            cx.global_mut::<Observations>().by_id.remove(id);
        }
    }).detach();
    // Un droit peut être ajouté pendant que le moteur ne produit aucun delta.
    let mut changes = server.watch_requests();
    let server = Arc::downgrade(server);
    let store = store.downgrade();
    cx.spawn(async move |cx| {
        while changes.changed().await.is_ok() {
            let (Some(server), Some(store)) = (server.upgrade(), store.upgrade()) else { break };
            cx.update(|cx| publish_profile(&server, &store, false, cx));
        }
    }).detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{Entry, Isolation, TaskState, TaskView};
    use crate::settings::mcp::control::install_publisher;
    use crate::store::HarnessLink;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use inser_core::control_mcp::ControlMcp;
    use serde_json::json;
    use std::sync::Arc;

    const ID: &str = "desk-turn";
    const REPO: &str = "/synthetic/project";

    fn store(cx: &mut TestAppContext) -> Entity<AgentsStore> {
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.rpc_protocol = Some(4);
                s.session_protocols.stop_turn_protocol = Some(1);
                s.harness_methods = Some(["harness_stop_turn".into(), "harness_journal".into()].into());
                s.tasks.insert(ID.into(), TaskView {
                    task_id: ID.into(), repo: REPO.into(), engine: "codex".into(), account: None,
                    instance: "codex".into(), isolation: Some(Isolation::Kernel), state: TaskState::Running, error: None,
                });
                let entry: Entry = serde_json::from_value(json!({
                    "seq": 71, "tsMs": 2300, "turn": 2, "role": "user", "content": []
                })).unwrap();
                s.logs.entry(ID.into()).or_default().entries.push(entry);
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        })
    }

    fn proof(generation: u64) -> ObservedTurn {
        ObservedTurn { created_seq: 42, created_ms: 2000, turn: 2, started_seq: 71, generation }
    }

    fn creation() -> JournalEvent {
        serde_json::from_value(json!({
            "taskId": ID, "seq": 42, "tsMs": 2000, "kind": "task.created",
            "payload": {"repo": REPO, "worktree": REPO, "inPlace": true}
        })).unwrap()
    }

    fn start(turn: u32) -> JournalEvent {
        serde_json::from_value(json!({
            "taskId": ID, "turn": turn, "seq": 71, "tsMs": 2300, "kind": "turn.started",
            "payload": {"consigne":"texte du fil"}
        })).unwrap()
    }

    #[gpui_kit::test]
    fn us90_depart_atteste_par_un_evenement_et_non_par_la_position_du_message(cx: &mut TestAppContext) {
        let s = store(cx);
        let kernel = s.read_with(cx, |s, cx| Target::current(s, ID, cx).unwrap());
        let mut previous = start(1);
        previous.kind = "turn.finished".into();
        previous.seq = 68;
        previous.ts_ms = 2200;
        let rows = [start(2), previous];
        let began = kernel.started(ID, &rows).unwrap();
        assert_eq!(kernel.prove(ID, began, &[creation()]), Some(proof(kernel.generation)));
        let bash = s.update(cx, |s, cx| {
            s.bash = true;
            s.tasks.get_mut(ID).unwrap().isolation = None;
            let entry = &mut s.logs.get_mut(ID).unwrap().entries[0];
            entry.seq = 4;
            entry.ts_ms = 2301;
            Target::current(s, ID, cx).unwrap()
        });
        let mut made = creation();
        made.payload.insert("worktree".into(), json!(null));
        let began = bash.started(ID, &rows).unwrap();
        assert_eq!(bash.prove(ID, began, &[made]), Some(proof(bash.generation)));
        assert_eq!(began.0, 71);
        assert!(Target { first: bash.first, ..kernel.clone() }.started(ID, &rows).is_none());
        assert!(Target { first: (4, 2299), ..bash.clone() }.started(ID, &rows).is_none());
        for target in [kernel, bash] {
            assert!(target.started(ID, &[]).is_none());
            assert!(target.started(ID, &[start(2), start(2)]).is_none());
            assert!(target.started(ID, &[start(1)]).is_none());
            assert!(target.started(ID, &[start(3)]).is_none());
            assert!(target.started("other", &rows).is_none());
            for kind in ENDS {
                let mut ended = start(2);
                ended.seq += 1;
                ended.kind = kind.into();
                assert!(target.started(ID, &[ended, start(2)]).is_none());
            }
            assert!(target.prove(ID, began, &[]).is_none());
            assert!(target.prove("other", began, &[creation()]).is_none());
            assert!(target.prove(ID, began, &[creation(), creation()]).is_none());
            for invalid in [
                JournalEvent { seq: 0, ..creation() }, JournalEvent { seq: 72, ..creation() },
                JournalEvent { ts_ms: 0, ..creation() }, JournalEvent { ts_ms: 2301, ..creation() },
                JournalEvent { turn: Some(1), ..creation() }, JournalEvent { payload: Default::default(), ..creation() },
            ] {
                assert!(target.prove(ID, began, &[invalid]).is_none());
            }
            assert!(Target { repo: "/synthetic/other".into(), ..target }.prove(ID, began, &[creation()]).is_none());
        }
    }

    #[gpui_kit::test]
    fn us90_copie_kernel_premier_tour_admis_sans_travailleur(cx: &mut TestAppContext) {
        let s = store(cx);
        let mut target = s.read_with(cx, |s, cx| Target::current(s, ID, cx).unwrap());
        let mut worktree = creation();
        worktree.payload.insert("inPlace".into(), json!(false));
        worktree.payload.insert("worktree".into(), json!("/synthetic/checkout"));
        let admitted = JournalEvent { kind: "session.start_admitted".into(), seq: 50, payload: Default::default(), ..creation() };
        let started = (71, 2300);
        let valid = [admitted.clone(), worktree.clone()];
        assert!(target.prove(ID, started, &valid).is_none());
        target.turn = 1;
        assert!(target.prove(ID, started, &valid).is_some());
        assert!(target.prove(ID, started, std::slice::from_ref(&worktree)).is_none());
        for kind in ["task.workers", "task.reopened", "session.start_failed", "session.start_no_turn", "session.start_admitted"] {
            let extra = JournalEvent { kind: kind.into(), seq: 64, ..admitted.clone() };
            assert!(target.prove(ID, started, &[extra, admitted.clone(), worktree.clone()]).is_none());
        }
        let mut workers = JournalEvent { kind: "task.workers".into(), seq: 64, ..admitted.clone() };
        workers.payload.insert("enabled".into(), json!(false));
        assert!(target.prove(ID, started, &[workers.clone(), admitted.clone(), worktree.clone()]).is_some());
        workers.payload.insert("enabled".into(), json!(true));
        assert!(target.prove(ID, started, &[workers, admitted.clone(), worktree.clone()]).is_none());
        for key in ["worker", "truncated"] {
            let mut hidden = worktree.clone();
            hidden.payload.insert(key.into(), json!("x"));
            assert!(target.prove(ID, started, &[admitted.clone(), hidden]).is_none());
        }
    }

    #[gpui_kit::test]
    fn us90_reponse_tardive_et_ancien_protocole(cx: &mut TestAppContext) {
        let s = store(cx);
        s.update(cx, |s, cx| {
            let first = Rc::new(Target::current(s, ID, cx).unwrap());
            let second = Rc::new((*first).clone());
            let proof = proof(s.connection_generation());
            let cache = cx.default_global::<Observations>();
            cache.by_id.insert(ID.into(), Slot { target: second.clone(), source: Source::Test, proof: None });
            cache.active = 2;
            cache.finish(ID, &first, Some(proof));
            assert_eq!(observed_turn(s, ID, cx), None);
            cx.global_mut::<Observations>().finish(ID, &second, Some(proof));
            assert_eq!(observed_turn(s, ID, cx), Some(proof));
            let next = Entry { seq: 75, ts_ms: 2400, ..s.logs[ID].entries[0].clone() };
            s.logs.get_mut(ID).unwrap().entries.push(next);
            assert_eq!(snapshot_with_observations(s, cx).sessions[0].stop_target, Some(proof));
            s.logs.get_mut(ID).unwrap().entries[0].seq = 70;
            assert_eq!(observed_turn(s, ID, cx), None);
            s.logs.get_mut(ID).unwrap().entries[0].seq = 71;
            s.epoch += 1;
            assert_eq!(observed_turn(s, ID, cx), None);
            set_test_observation(s, ID, ObservedTurn { generation: proof.generation + 1, ..proof }, cx);
            assert_eq!(observed_turn(s, ID, cx), None);
            set_test_observation(s, ID, proof, cx);
            assert_eq!(observed_turn(s, ID, cx), Some(proof));
            s.session_protocols.stop_turn_protocol = None;
            assert_eq!(observed_turn(s, ID, cx), None);
            assert_eq!(snapshot_with_observations(s, cx).sessions[0].turn, Some(2));
        });
    }

    #[gpui_kit::test]
    fn us90_un_numero_de_tour_reutilise_ne_recupere_pas_la_preuve(cx: &mut TestAppContext) {
        let s = store(cx);
        let server = Arc::new(ControlMcp::new());
        server.set_enabled(true);
        cx.update(|cx| install_publisher(server.clone(), cx));
        let unseen = server.published().sessions[0].clone();
        assert_eq!((unseen.turn, unseen.stop_target), (Some(2), None));
        let old = s.update(cx, |s, cx| {
            let proof = proof(s.connection_generation());
            set_test_observation(s, ID, proof, cx);
            assert_eq!(observed_turn(s, ID, cx), Some(proof));
            proof
        });
        for state in [TaskState::Closed, TaskState::Running] {
            s.update(cx, |s, cx| {
                s.tasks.get_mut(ID).unwrap().state = state;
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(server.published().sessions[0].stop_target, None, "{state:?}");
        }
        assert_ne!(s.read_with(cx, |s, cx| observed_turn(s, ID, cx)), Some(old));
    }

    #[gpui_kit::test]
    fn us90_pas_d_observation_si_le_kernel_n_atteste_pas_l_isolation(cx: &mut TestAppContext) {
        let s = store(cx);
        s.update(cx, |s, cx| {
            s.tasks.get_mut(ID).unwrap().isolation = None;
            assert!(Target::current(s, ID, cx).is_none());
        });
    }
}
