//! L'onglet Mission (port de `review/missions.ts`, lot C, AC-3.3 et AC-3.4 ; Codescape
//! `thread/mission.rs`, `inspect_call`, `assemble`) : ce qu'il a lu du journal pour chaque appel de
//! mission, la tâche dont la fiche est ouverte, et l'assemblage du plan. La lecture se refait
//! toutes les 2 s ([`MISSION_EVERY_MS`]) tant que l'onglet est affiché ; la ligne du fil s'en sert
//! pour dire « a/n terminées ». L'assemblage n'est annoncé réussi que sur une réponse du harness :
//! une réponse perdue fait relire l'état (`plan.assembly_materialized` au journal, puis
//! `reconcile`) avant tout nouvel essai.
//!
//! Store : [`Missions`] (`useMissions`), global ; événement [`MissionsEvent`].
//!
//! Deux sources, distinctes : l'ancienne mission du panneau, rejouée depuis le journal
//! ([`MissionSlot`], par appel), et la mission pilotée par l'opérateur (DEV-INS-8), lue dans
//! l'instantané versionné du harness ([`MissionBoard`], par coordinateur ; [`operator`]). Sans la
//! capacité `missions` annoncée et lisible, seul le comportement historique reste.

use inser_core::i18n::tr;

pub mod alerts;
mod board;
pub mod kernel;
#[cfg(test)]
mod kernel_tests;
pub mod operator;
#[cfg(test)]
mod operator_tests;

pub use alerts::{AlertKind, AlertRoute, MissionAlert, MissionAlerts};
pub use board::{BoardCapability, MissionBoard, MissionRoute, PendingDecision, ShownView, mission_route};

use std::collections::{HashMap, HashSet};

use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};

use super::tabs::{ReviewTab, ReviewTabs};
use crate::harness::{AssemblyRecovery, JournalCall, PlanAction, PlanAssemblyProposalView, PlanControlState, TaskCall, harness_client};
use crate::store::{AgentsStore, HarnessLink};
use crate::thread::mission::{MISSION_EVENTS, MissionView, apply_worker_states, lost_answer, materialized_in, read_mission};
use crate::toasts::{ToastOptions, Tone};

/// US28 : départs d'un plan de travailleurs (droits, tableau, commandes, relecture).
pub mod departures;
pub use departures::{
    Attempt, CommandOutcome, DepartureRow, PlanRights, PlanTarget, Prerequisite, PrerequisiteState, SentCommand, SessionRead, StopScope,
    WaitCause,
};

/// US31 · T155 : preuves de chaque essai d'une comparaison, projetées par version (pur).
pub mod evidence;
/// US31 · T155 : le reçu des preuves dans le profil, la relecture de l'hôte et la vue ouverte.
pub mod proofs;
/// US32 · T159 : favori, aperçu figé et reçus d'application par essai (pur).
pub mod choice;

/// US33 : assemblage vérifié de contributions complémentaires (double d'hôte, mode manuel).
#[path = "assembly.rs"]
pub mod assembly;

/// La relecture du journal tant que l'onglet est affiché (MissionTab.tsx).
pub const MISSION_EVERY_MS: u64 = 2000;

/// L'assemblage d'un plan, retiré d'orcharness : appelé seulement sur annonce (AC-5.1).
const ASSEMBLY: &str = "harness_plan_assembly";

/// Le harness en service n'annonce pas l'assemblage : rien n'est demandé ni rejoué.
pub fn assembly_unavailable() -> &'static str {
    tr(
        "This harness does not offer plan assembly. Nothing was sent.",
        "Ce harness n’offre pas l’assemblage de plan : rien n’a été envoyé.",
    )
}

/// Ce qu'une action de l'assemblage fait : préparer le candidat, l'écrire, relire l'état.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssemblyStep {
    Propose,
    Materialize,
    Recover,
}

/// Ce que l'onglet sait d'un appel de mission.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MissionSlot {
    pub view: Option<MissionView>,
    /// Lecture du journal refusée, telle quelle.
    pub error: Option<String>,
    /// La liste des travailleurs peut échouer indépendamment du journal.
    pub workers_error: Option<String>,
    pub workers_enabled: Option<bool>,
    /// La tâche dont la fiche est ouverte.
    pub selected: Option<String>,
    /// Le candidat préparé (`propose`), à écrire tel quel.
    pub proposal: Option<PlanAssemblyProposalView>,
    pub acting: Option<AssemblyStep>,
    /// Refus ou échec de la dernière action, tel quel ; `retry` : ce que « Réessayer » relance.
    pub action_error: Option<String>,
    pub retry: Option<AssemblyStep>,
    /// La réponse de l'écriture s'est perdue : l'état se relit avant tout nouvel essai.
    pub lost: bool,
}

/// La pause concerne les prochains lancements du coordinateur, pour tous ses plans.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPlan {
    pub state: Option<PlanControlState>,
    pub error: Option<String>,
    pub acting: Option<PlanAction>,
    pub action_error: Option<String>,
}

static EMPTY: std::sync::LazyLock<MissionSlot> = std::sync::LazyLock::new(MissionSlot::default);

/// Clé d'un appel de mission d'une session.
pub fn mission_key(task_id: &str, call: &str) -> String {
    format!("{task_id}\u{0}{call}")
}

/// Identifiant local de la fiche. Le journal et les RPC gardent l'identifiant d'origine.
pub fn mission_scope(call: &str, turn: Option<i64>) -> String {
    match turn {
        Some(turn) => format!("{call}\0{turn}"),
        None => format!("{call}\0"),
    }
}

/// Les anciens appelants ne donnent que l'identifiant de l'outil. Ils ne peuvent
/// retrouver sa fiche qu'en l'absence de toute ambiguïté entre deux tours.
fn slot_key(slots: &HashMap<String, MissionSlot>, task_id: &str, call: &str) -> String {
    let key = mission_key(task_id, call);
    if call.contains('\0') || slots.contains_key(&key) {
        return key;
    }
    let mut matching = slots.keys().filter(|k| k.strip_prefix(&key).is_some_and(|tail| tail.starts_with('\0')));
    match (matching.next(), matching.next()) {
        (Some(only), None) => only.clone(),
        _ => key,
    }
}

/// Ce que l'onglet sait de l'appel ; jamais lu : un état vide.
pub fn mission_of<'a>(slots: &'a HashMap<String, MissionSlot>, task_id: &str, call: &str) -> &'a MissionSlot {
    slots.get(&slot_key(slots, task_id, call)).unwrap_or(&EMPTY)
}

/// Le candidat d'une proposition (`AssemblyProposal.candidate`).
pub fn candidate_of(proposal: Option<&PlanAssemblyProposalView>) -> String {
    proposal.and_then(|p| p.proposal.get("candidate")).and_then(|c| c.as_str()).unwrap_or_default().to_string()
}

/// Un appel de mission a changé (`mission_key`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissionsEvent {
    Changed(String),
}

#[derive(Debug, Default)]
pub struct Missions {
    pub slots: HashMap<String, MissionSlot>,
    plans: HashMap<String, SessionPlan>,
    tickets: HashMap<String, u64>,
    epoch: u64,
    departures: departures::Departures,
    /// Missions pilotées, par coordinateur ; gardées d'un lien à l'autre, relues avant d'agir.
    boards: HashMap<String, MissionBoard>,
    board_tickets: HashMap<String, u64>,
    /// Épisodes déjà signalés : jamais oubliés à une reconnexion (AC-5.9).
    alerts: MissionAlerts,
    badges: HashSet<String>,
    system_alerts: Vec<MissionAlert>,
}

impl EventEmitter<MissionsEvent> for Missions {}

struct MissionsGlobal(Entity<Missions>);
impl Global for MissionsGlobal {}

impl Missions {
    pub fn init(cx: &mut App) {
        if cx.try_global::<MissionsGlobal>().is_none() {
            let missions = cx.new(|_| Missions::default());
            cx.set_global(MissionsGlobal(missions));
        }
    }

    pub fn global(cx: &mut App) -> Entity<Missions> {
        Self::init(cx);
        cx.global::<MissionsGlobal>().0.clone()
    }

    pub fn slot(&self, task_id: &str, call: &str) -> &MissionSlot {
        mission_of(&self.slots, task_id, call)
    }

    pub fn slot_at(&self, task_id: &str, call: &str, turn: Option<i64>, epoch: u64) -> &MissionSlot {
        if self.epoch != epoch {
            return &EMPTY;
        }
        self.slot(task_id, &mission_scope(call, turn))
    }

    pub fn session_plan(&self, task_id: &str, epoch: u64) -> Option<&SessionPlan> {
        self.plans.get(task_id).filter(|_| self.epoch == epoch)
    }

    fn ticket(&mut self, task_id: &str) -> u64 {
        let ticket = self.tickets.entry(task_id.into()).or_default();
        *ticket += 1;
        *ticket
    }

    fn patch(&mut self, key: &str, change: impl FnOnce(&mut MissionSlot), cx: &mut Context<Self>) {
        change(self.slots.entry(key.to_string()).or_default());
        cx.emit(MissionsEvent::Changed(key.to_string()));
        cx.notify();
    }

    /// Relit le journal du coordinateur et rejoue l'appel `call` du tour `turn`.
    pub fn read(&mut self, task_id: &str, call: &str, turn: Option<i64>, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if s.link != HarnessLink::Ready || !s.tasks.contains_key(task_id) {
            return Task::ready(());
        }
        let epoch = s.epoch;
        if self.epoch != epoch {
            self.epoch = epoch;
            self.plans.clear();
            self.slots.clear();
            self.tickets.clear();
            self.departures.new_epoch();
        }
        if self.plans.get(task_id).is_some_and(|p| p.acting.is_some()) {
            return Task::ready(());
        }
        let (workers_offered, state_offered) = (s.workers_offered(), s.plan_state_offered());
        let key = mission_key(task_id, &mission_scope(call, turn));
        let connection = s.connection_generation();
        let mine = self.ticket(task_id);
        let client = harness_client(cx);
        let read = client.journal(JournalCall {
            limit: 2000,
            task_id: Some(task_id.into()),
            kinds: Some(MISSION_EVENTS.iter().map(|k| k.to_string()).collect()),
            ..Default::default()
        });
        let workers = workers_offered.then(|| client.workers(TaskCall::new(task_id)));
        let (task_id, call) = (task_id.to_string(), call.to_string());
        cx.spawn(async move |this, cx| {
            let (events, workers) = futures::join!(read, async {
                match workers { Some(read) => Some(read.await), None => None }
            });
            let mut view = events.as_ref().map(|events| read_mission(events, &task_id, turn, &call)).ok();
            // US28 : le plan selon le journal seul et la liste brute de l'hôte, gardés à part.
            let journal = view.clone();
            let mut listed = None;
            let mut plan = None;
            let mut workers_error = None;
            let mut workers_enabled = None;
            match workers {
                Some(Ok(current)) => {
                    if let Some(view) = &mut view {
                        apply_worker_states(view, &current);
                    }
                    workers_enabled = Some(current.enabled);
                    plan = current.plan.clone().map(Ok);
                    listed = Some(current);
                }
                Some(Err(error)) => workers_error = Some(error),
                None => {}
            }
            // `harness_workers` contient déjà l'état du plan. Sur un serveur plus ancien,
            // ou si cette lecture échoue, l'appel dédié peut encore le donner.
            if plan.is_none() && state_offered && view.as_ref().is_some_and(|v| v.plan.is_some()) {
                plan = Some(client.plan_state(TaskCall::new(&task_id)).await);
            }
            let _ = this.update(cx, |m, cx| {
                let s = store.read(cx);
                if AgentsStore::try_global(cx).as_ref() != Some(&store)
                    || !crate::harness::current_harness_client(cx).is_some_and(|c| c.same(&client))
                    || m.epoch != epoch || s.epoch != epoch || s.connection_generation() != connection || s.link != HarnessLink::Ready
                    || !s.tasks.contains_key(&task_id) || m.tickets.get(&task_id) != Some(&mine)
                {
                    return;
                }
                let departed = m.departures.note_read(&key, journal, listed);
                let before = m.slots.get(&key).cloned().unwrap_or_default();
                let mut next = before.clone();
                if view.is_some() {
                    next.view = view;
                }
                next.error = events.err();
                next.workers_error = workers_error;
                next.workers_enabled = workers_enabled;
                let control = m.plans.entry(task_id).or_default();
                let (state, error) = match plan {
                    Some(Ok(state)) => (Some(state), None),
                    Some(Err(error)) => (None, Some(error)),
                    None => (None, None),
                };
                if next != before || control.state != state || control.error != error || departed {
                    control.state = state;
                    control.error = error;
                    m.patch(&key, |slot| *slot = next, cx);
                }
            });
        })
    }

    /// Une seule mutation par coordinateur. Un refus ou une perte de réponse exige
    /// de relire l'état avant de proposer une nouvelle action, jamais de rejeu automatique.
    /// `stop` ne passe jamais par ici : il exige l'accord d'une portée relue (`stop_plan`, US28).
    /// Une issue incertaine fait relire le plan et les travailleurs (`departures`).
    pub fn control_plan(&mut self, task_id: &str, call: &str, action: PlanAction, cx: &mut Context<Self>) -> Task<()> {
        if action == PlanAction::Stop || !self.control_open(task_id, call, cx) {
            return Task::ready(());
        }
        // Mission pilotée (AC-5.5) : pas de commande tant que l'instantané n'est pas relu sur ce lien.
        let epoch = AgentsStore::global(cx).read(cx).epoch;
        if self.boards.get(task_id).is_some_and(|b| b.live() && !b.actions_enabled(epoch)) {
            return Task::ready(());
        }
        let paused = action.leaves_paused();
        if self.plans.get(task_id).and_then(|c| c.state.as_ref()).is_none_or(|state| state.paused == paused) {
            return Task::ready(());
        }
        let sent = self.send_control(task_id, call, action, cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            sent.await;
            // La mission pilotée se relit après la commande, quelle qu'en soit l'issue.
            let reread = this.update(cx, |m, cx| {
                m.boards.get(&task_id).is_some_and(MissionBoard::live).then(|| m.read_board(&task_id, AlertRoute::Foreground, cx))
            });
            if let Ok(Some(read)) = reread {
                read.await;
            }
        })
    }

    pub fn select(&mut self, task_id: &str, call: &str, node: Option<String>, cx: &mut Context<Self>) {
        self.patch(&slot_key(&self.slots, task_id, call), |s| s.selected = node, cx);
    }

    /// Refuse sans appel quand le harness n'annonce pas `harness_plan_assembly` (AC-5.1) :
    /// vérifié à chaque action, sur le lien en service. Ce qui était préparé reste.
    fn assembly_refused(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if AgentsStore::global(cx).read(cx).harness_announces(ASSEMBLY) {
            return false;
        }
        self.patch(key, |s| s.action_error = Some(assembly_unavailable().into()), cx);
        true
    }

    /// « Prévisualiser l'assemblage » : un candidat du plan `plan`.
    pub fn propose(&mut self, task_id: &str, call: &str, plan: &str, cx: &mut Context<Self>) -> Task<()> {
        let key = slot_key(&self.slots, task_id, call);
        if self.slot(task_id, call).acting.is_some() || self.assembly_refused(&key, cx) {
            return Task::ready(());
        }
        self.patch(
            &key,
            |s| {
                s.acting = Some(AssemblyStep::Propose);
                s.action_error = None;
                s.retry = None;
            },
            cx,
        );
        let ask = harness_client(cx).plan_assembly_propose(task_id.to_string(), plan.to_string());
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            let _ = this.update(cx, |m, cx| {
                m.patch(
                    &key,
                    |s| {
                        s.acting = None;
                        match result {
                            Ok(proposal) => s.proposal = Some(proposal),
                            // Préparer n'écrit rien dans le worktree : une réponse perdue se retente telle quelle.
                            Err(e) => {
                                s.action_error = Some(e);
                                s.retry = Some(AssemblyStep::Propose);
                            }
                        }
                    },
                    cx,
                )
            });
        })
    }

    /// Assemblage écrit, sur une réponse : l'onglet Changements s'ouvre sur le worktree relu.
    fn written(&mut self, task_id: &str, key: &str, cx: &mut Context<Self>) {
        self.patch(
            key,
            |s| {
                s.proposal = None;
                s.acting = None;
                s.action_error = None;
                s.retry = None;
                s.lost = false;
            },
            cx,
        );
        crate::toasts::toast(
            cx,
            tr("Assembly written to the session worktree", "Assemblage écrit dans le worktree de la session"),
            Tone::Success,
            ToastOptions::default(),
        );
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_changes(task_id, cx)).detach();
        ReviewTabs::global(cx).update(cx, |t, cx| t.show(task_id, ReviewTab::Changes, cx));
    }

    /// « Assembler dans le worktree », confirmé : la proposition rendue, telle quelle.
    pub fn materialize(&mut self, task_id: &str, call: &str, cx: &mut Context<Self>) -> Task<()> {
        let key = slot_key(&self.slots, task_id, call);
        let slot = self.slot(task_id, call);
        let Some(proposal) = slot.proposal.clone() else { return Task::ready(()) };
        if slot.acting.is_some() || slot.lost || self.assembly_refused(&key, cx) {
            return Task::ready(());
        }
        self.patch(
            &key,
            |s| {
                s.acting = Some(AssemblyStep::Materialize);
                s.action_error = None;
                s.retry = None;
            },
            cx,
        );
        let write = harness_client(cx).plan_assembly_materialize(task_id.to_string(), proposal.proposal);
        let (task_id, call) = (task_id.to_string(), call.to_string());
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let recover = this.update(cx, |m, cx| match result {
                Ok(_) => {
                    m.written(&task_id, &key, cx);
                    None
                }
                Err(error) if !lost_answer(&error) => {
                    // Une écriture interrompue que le harness dit « à réconcilier » : « Réessayer » la réconcilie d'abord.
                    let retry = if error.contains("réconcili") { AssemblyStep::Recover } else { AssemblyStep::Materialize };
                    m.patch(
                        &key,
                        |s| {
                            s.acting = None;
                            s.action_error = Some(error);
                            s.retry = Some(retry);
                        },
                        cx,
                    );
                    None
                }
                Err(error) => {
                    // Le harness a peut-être écrit : rien n'est retenté avant d'avoir relu l'état.
                    m.patch(
                        &key,
                        |s| {
                            s.acting = None;
                            s.action_error = Some(error);
                            s.retry = Some(AssemblyStep::Recover);
                            s.lost = true;
                        },
                        cx,
                    );
                    Some(m.recover(&task_id, &call, cx))
                }
            });
            if let Ok(Some(recover)) = recover {
                recover.await;
            }
        })
    }

    /// Après une réponse perdue : le journal, puis `reconcile`, disent si l'écriture a eu lieu.
    /// Le journal se relit toujours ; `reconcile` seulement si le harness annonce l'assemblage
    /// au moment de l'appel. Sinon l'état reste à relire, sans nouvel essai.
    pub fn recover(&mut self, task_id: &str, call: &str, cx: &mut Context<Self>) -> Task<()> {
        let key = slot_key(&self.slots, task_id, call);
        let slot = self.slot(task_id, call);
        if slot.acting.is_some() {
            return Task::ready(());
        }
        let candidate = candidate_of(slot.proposal.as_ref());
        self.patch(&key, |s| s.acting = Some(AssemblyStep::Recover), cx);
        let client = harness_client(cx);
        let store = AgentsStore::global(cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let journal = client
                .journal(JournalCall { limit: 50, task_id: Some(task_id.clone()), kinds: Some(vec!["plan.assembly_materialized".into()]), ..Default::default() })
                .await;
            let outcome = match journal {
                Err(e) => Err(e),
                Ok(events) if materialized_in(&events, &candidate) => Ok(true),
                Ok(_) if !store.read_with(cx, |s, _| s.harness_announces(ASSEMBLY)) => Err(assembly_unavailable().into()),
                Ok(_) => client.plan_assembly_reconcile(task_id.clone()).await.map(|r| r == AssemblyRecovery::Completed),
            };
            let _ = this.update(cx, |m, cx| match outcome {
                Ok(true) => m.written(&task_id, &key, cx),
                // Rien d'écrit (ou une écriture jamais commencée) : un nouvel essai est sûr.
                Ok(false) => m.patch(
                    &key,
                    |s| {
                        s.acting = None;
                        s.lost = false;
                        s.action_error = Some(
                            tr(
                                "The response was lost, but no files were written to the worktree. You can try again.",
                                "La réponse s'était perdue, mais rien n'a été écrit dans le worktree : tu peux réessayer.",
                            )
                            .into(),
                        );
                        s.retry = Some(AssemblyStep::Materialize);
                    },
                    cx,
                ),
                Err(e) => m.patch(
                    &key,
                    |s| {
                        s.acting = None;
                        s.action_error = Some(e);
                        s.retry = Some(AssemblyStep::Recover);
                    },
                    cx,
                ),
            });
        })
    }

    /// « Réessayer » : l'action refusée, ou la relecture si la réponse s'est perdue.
    pub fn retry(&mut self, task_id: &str, call: &str, plan: &str, cx: &mut Context<Self>) -> Task<()> {
        let slot = self.slot(task_id, call);
        if slot.lost || slot.retry == Some(AssemblyStep::Recover) {
            return self.recover(task_id, call, cx);
        }
        if slot.retry == Some(AssemblyStep::Materialize) {
            return self.materialize(task_id, call, cx);
        }
        self.propose(task_id, call, plan, cx)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use gpui_kit::TestAppContext;
    use parking_lot::Mutex;
    use serde_json::json;

    use super::*;
    use crate::defaults::TaskDefaultsStore;
    use crate::harness::mock::MockOptions;
    use crate::harness::{AnswerDecision, PermissionMode, Placement, Scope};
    use crate::review::tabs::active_tab;
    use crate::review::test_env::*;
    use crate::store::NewTask;
    use crate::thread::mission::mission_calls;

    fn missions(cx: &mut TestAppContext) -> Entity<Missions> {
        cx.update(Missions::global)
    }

    fn slot(cx: &mut TestAppContext, id: &str, call: &str) -> MissionSlot {
        missions(cx).read_with(cx, |m, _| m.slot(id, call).clone())
    }

    /// Une mission lancée avec des travailleurs ; `answered` : la demande du travailleur approuvée.
    async fn mission(cx: &mut TestAppContext, flags: BTreeMap<String, bool>, answered: bool) -> (Entity<AgentsStore>, String, String, Option<i64>) {
        // Les travailleurs simulés sont ceux d'un harness d'avant l'annonce de `rpcProtocol`.
        let s = fresh_with(cx, MockOptions { seed: Some(5), flags_file: Some(flags), rpc_protocol: None, ..MockOptions::instant() });
        connected(&s, cx).await;
        let defaults = cx.update(TaskDefaultsStore::global);
        defaults.update(cx, |d, cx| d.set_workers(true, cx));
        let t = act(&s, cx, |s, cx| {
            s.start_task(
                NewTask {
                    repo: Some("C:/Projets/inser".into()),
                    engine: "claude".into(),
                    placement: Some(Placement::Worktree),
                    mode: Some(PermissionMode::Auto),
                    consigne: "Lance une mission".into(),
                    ..Default::default()
                },
                cx,
            )
        });
        let id = wait(t, cx).await.expect("démarrée");
        if answered {
            let card = read(&s, cx, |s| s.cards.values().find(|c| s.coordinator_in(&c.task_id).as_deref() == Some(id.as_str())).cloned()).expect("carte d'un travailleur");
            let t = act(&s, cx, |s, cx| s.answer(&card.id, AnswerDecision::Allow, Scope::Once, cx));
            wait(t, cx).await;
        }
        let plan = read(&s, cx, |s| mission_calls(&s.logs[&id].entries).into_iter().find(|c| c.plan)).expect("plan");
        (s, id, plan.call_id, plan.turn)
    }

    fn auto() -> BTreeMap<String, bool> {
        BTreeMap::from([("plan.auto-advance".into(), true)])
    }

    #[gpui_kit::test]
    async fn dev_ins_222_un_cache_par_tour_meme_quand_l_identifiant_est_repris(cx: &mut TestAppContext) {
        let (store, id, _, _) = mission(cx, BTreeMap::default(), false).await;
        let m = missions(cx);
        let journal = json!([
            {"taskId":id,"turn":4,"seq":490,"tsMs":490,"kind":"worker.spawned","payload":{"toolId":"commun","task":"w3","title":"Portion"}},
            {"taskId":id,"turn":3,"seq":342,"tsMs":342,"kind":"worker.spawned","payload":{"toolId":"commun","task":"w1","title":"Calcul"}}
        ]);
        mock(cx).set_override("harness_journal", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(journal.clone()))))));
        for turn in [3, 4] {
            wait(m.update(cx, |m, cx| m.read(&id, "commun", Some(turn), cx)), cx).await;
        }
        let mut workers = m.read_with(cx, |m, _| {
            m.slots.values().filter_map(|s| s.view.as_ref()?.nodes.first()?.task.clone()).collect::<Vec<_>>()
        });
        workers.sort();
        assert_eq!(workers, ["w1", "w3"]);
        let epoch = read(&store, cx, |s| s.epoch);
        m.update(cx, |m, cx| m.select(&id, &mission_scope("commun", Some(3)), Some("w1".into()), cx));
        m.read_with(cx, |m, _| {
            assert_eq!(m.slot_at(&id, "commun", Some(3), epoch).selected.as_deref(), Some("w1"));
            assert!(m.slot_at(&id, "commun", Some(4), epoch).selected.is_none());
            assert!(m.slot_at(&id, "commun", Some(4), epoch + 1).view.is_none());
            assert!(m.slot(&id, "commun").view.is_none(), "sans tour, une clé ambiguë doit rester vide");
        });
    }

    #[gpui_kit::test]
    async fn dev_ins_222_ne_pas_reprendre_la_lecture_apres_un_autre_choix(cx: &mut TestAppContext) {
        let (store, id, _, _) = mission(cx, BTreeMap::default(), false).await;
        let epoch = read(&store, cx, |s| s.epoch);
        let m = missions(cx);
        let (tx, rx) = futures::channel::oneshot::channel();
        let rx = Mutex::new(Some(rx));
        mock(cx).set_override("harness_journal", Some(Arc::new(move |_, _| {
            let rx = rx.lock().take().unwrap();
            Box::pin(async move { rx.await.unwrap() })
        })));
        let late = m.update(cx, |m, cx| m.read(&id, "commun", Some(4), cx));
        cx.run_until_parked();
        let picked = json!([{"taskId":id,"turn":3,"seq":342,"tsMs":342,"kind":"worker.spawned",
            "payload":{"toolId":"commun","task":"w1","title":"Calcul"}}]);
        mock(cx).set_override("harness_journal", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(picked.clone()))))));
        wait(m.update(cx, |m, cx| m.read(&id, "commun", Some(3), cx)), cx).await;
        tx.send(Ok(json!([{"taskId":id,"turn":4,"seq":490,"tsMs":490,"kind":"worker.spawned",
            "payload":{"toolId":"commun","task":"w3","title":"Portion"}}]))).unwrap();
        wait(late, cx).await;
        m.read_with(cx, |m, _| {
            let shown = m.slot_at(&id, "commun", Some(3), epoch).view.as_ref().unwrap();
            assert_eq!(shown.nodes[0].task.as_deref(), Some("w1"));
            assert!(m.slot_at(&id, "commun", Some(4), epoch).view.is_none());
        });
    }

    #[gpui_kit::test]
    async fn mission_rpc4_etat_reel_controle_unique_et_relecture_tardive(cx: &mut TestAppContext) {
        let (s, id, call, turn) = mission(cx, BTreeMap::default(), false).await;
        let m = missions(cx);
        let (epoch, worker) = act(&s, cx, |s, _| {
            s.workers_protocol = Some(1);
            s.plan_control_protocol = Some(1);
            let worker = s.cards.values().find(|c| s.coordinator_in(&c.task_id).as_deref() == Some(&id)).unwrap();
            (s.epoch, worker.task_id.clone())
        });
        let mock = mock(cx);
        let workers = json!({
            "enabled":true, "workers":[
                {"taskId":worker,"title":"Tests","engine":"codex","state":"queued","detail":"codex","checkpoint":"indépendant"},
                {"taskId":"autre","title":"Hors mission","engine":"codex","state":"failed"}
            ],
            "plan":{"paused":false, "holds":[{"plan":"p1","node":"tests","state":"held","reason":"Blocage","action":"Corriger"}]}
        });
        mock.set_override("harness_workers", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(workers.clone()))))));
        wait(m.update(cx, |m, cx| m.read(&id, &call, turn, cx)), cx).await;
        assert_eq!(mock.calls_to("harness_workers"), [json!({"taskId":id})]);
        assert!(mock.calls_to("harness_plan_state").is_empty());
        let view = slot(cx, &id, &call).view.unwrap();
        let node = view.nodes.iter().find(|n| n.task.as_deref() == Some(&worker)).unwrap();
        assert_eq!(node.state, "queued");
        assert_eq!(node.reason.as_deref(), Some("codex"));
        assert!(node.checkpoint.is_none());
        assert_eq!(view.nodes.len(), 3);
        assert_eq!(m.read_with(cx, |m, _| m.session_plan(&id, epoch).unwrap().state.as_ref().unwrap().holds.len()), 1);
        let (tx, rx) = futures::channel::oneshot::channel();
        let rx = Mutex::new(Some(rx));
        mock.set_override("harness_workers", Some(Arc::new(move |_, _| {
            let receive = rx.lock().take().expect("ancienne lecture");
            Box::pin(async move { receive.await.unwrap() })
        })));
        let previous = m.update(cx, |m, cx| m.read(&id, &call, turn, cx));
        cx.run_until_parked();
        mock.set_override("harness_plan_control", Some(Arc::new(|params, _| {
            Box::pin(async move { Ok(json!({"paused":params["action"] == "pause"})) })
        })));
        m.update(cx, |m, cx| {
            m.control_plan(&id, &call, PlanAction::Pause, cx).detach();
            m.control_plan(&id, &call, PlanAction::Pause, cx).detach();
            m.read(&id, &call, turn, cx).detach();
        });
        cx.run_until_parked();
        assert_eq!(mock.calls_to("harness_plan_control"), [json!({"taskId":id,"action":"pause"})]);
        tx.send(Ok(json!({"enabled":true,"workers":[],"plan":{"paused":false}}))).unwrap();
        wait(previous, cx).await;
        assert!(m.read_with(cx, |m, _| m.session_plan(&id, epoch).unwrap().state.as_ref().unwrap().paused));
        wait(m.update(cx, |m, cx| m.control_plan(&id, &call, PlanAction::Resume, cx)), cx).await;
        assert_eq!(mock.calls_to("harness_plan_control")[1], json!({"taskId":id,"action":"resume"}));
        assert!(!m.read_with(cx, |m, _| m.session_plan(&id, epoch).unwrap().state.as_ref().unwrap().paused));
    }

    #[gpui_kit::test]
    async fn mission_rpc4_panne_partielle_et_refus_exigent_un_etat_confirme(cx: &mut TestAppContext) {
        let (s, id, call, turn) = mission(cx, BTreeMap::default(), false).await;
        let m = missions(cx);
        let mock = mock(cx);
        let epoch = act(&s, cx, |s, _| {
            s.workers_protocol = Some(1);
            s.plan_control_protocol = Some(1);
            s.epoch
        });
        mock.set_override("harness_workers", Some(Arc::new(|_, _| Box::pin(async { Err("Liste indisponible".into()) }))));
        mock.set_override("harness_plan_state", Some(Arc::new(|_, _| Box::pin(async { Ok(json!({"paused":true})) }))));
        mock.set_override("harness_plan_control", Some(Arc::new(|_, _| Box::pin(async { Err("Plan retiré".into()) }))));
        wait(m.update(cx, |m, cx| m.read(&id, &call, turn, cx)), cx).await;
        assert_eq!(slot(cx, &id, &call).workers_error.as_deref(), Some("Liste indisponible"));
        assert!(slot(cx, &id, &call).view.is_some());
        assert_eq!(mock.calls_to("harness_plan_state").len(), 1);
        wait(m.update(cx, |m, cx| m.control_plan(&id, &call, PlanAction::Resume, cx)), cx).await;
        let failed = m.read_with(cx, |m, _| m.session_plan(&id, epoch).cloned()).unwrap();
        assert_eq!(failed.action_error.as_deref(), Some("Plan retiré"));
        assert!(failed.state.is_none());
        wait(m.update(cx, |m, cx| m.control_plan(&id, &call, PlanAction::Resume, cx)), cx).await;
        assert_eq!(mock.calls_to("harness_plan_control").len(), 1);
        mock.set_override("harness_plan_state", Some(Arc::new(|_, _| Box::pin(async { Err("Plan illisible".into()) }))));
        wait(m.update(cx, |m, cx| m.read(&id, &call, turn, cx)), cx).await;
        assert_eq!(m.read_with(cx, |m, _| m.session_plan(&id, epoch).unwrap().error.clone()).as_deref(), Some("Plan illisible"));
        assert_eq!(mock.calls_to("harness_plan_control").len(), 1);
    }

    /// « AC-3.3, AC-3.4 : l'onglet lit le plan, le prévisualise, puis l'assemble et ouvre Changements »
    #[gpui_kit::test]
    async fn lit_previsualise_assemble(cx: &mut TestAppContext) {
        let (s, id, call, turn) = mission(cx, auto(), true).await;
        announce(&s, cx, announced());
        let m = missions(cx);
        let t = m.update(cx, |m, cx| m.read(&id, &call, turn, cx));
        wait(t, cx).await;
        assert!(mock(cx).calls_to("harness_workers").is_empty());
        assert!(mock(cx).calls_to("harness_plan_state").is_empty());
        let states: Vec<String> = slot(cx, &id, &call).view.unwrap().nodes.iter().map(|n| n.state.clone()).collect();
        assert_eq!(states, ["done", "done", "done"]);
        let t = m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx));
        wait(t, cx).await;
        assert_eq!(slot(cx, &id, &call).proposal.map(|p| p.files.len()), Some(3));
        let t = m.update(cx, |m, cx| m.materialize(&id, &call, cx));
        wait(t, cx).await;
        let sl = slot(cx, &id, &call);
        assert_eq!((sl.proposal, sl.action_error, sl.lost), (None, None, false));
        let tabs = cx.update(ReviewTabs::global);
        assert_eq!(tabs.read_with(cx, |t, _| active_tab(&t.tabs(&id)).clone()), ReviewTab::Changes);
        assert!(read(&s, cx, |s| matches!(s.changes.get(&id), Some(crate::store::ChangesSlot::Ready { .. }))));
        assert_eq!(last_toast(cx).map(|t| t.0).as_deref(), Some("Assembly written to the session worktree"));
    }

    /// « AC-3.4 : une réponse perdue fait relire l'état ; écrit, l'assemblage est dit réussi sans nouvel essai »
    #[gpui_kit::test]
    async fn reponse_perdue_relue(cx: &mut TestAppContext) {
        let (s, id, call, _) = mission(cx, auto(), true).await;
        announce(&s, cx, announced());
        let m = missions(cx);
        let t = m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx));
        wait(t, cx).await;
        let actions: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = actions.clone();
        wrap(&mock(cx), "harness_plan_assembly", move |p| log.lock().push(p["action"].as_str().unwrap_or("").to_string()), |r| r);
        let t = m.update(cx, |m, cx| m.materialize(&id, &call, cx));
        wait(t, cx).await;
        assert_eq!(*actions.lock(), ["materialize"]);
        let sl = slot(cx, &id, &call);
        assert_eq!((sl.lost, sl.action_error, sl.proposal), (false, None, None));
    }

    /// « AC-3.4 : un refus du harness est montré tel quel, « Réessayer » relance la même action »
    #[gpui_kit::test]
    async fn refus_puis_reessayer(cx: &mut TestAppContext) {
        let (s, id, call, _) = mission(cx, BTreeMap::new(), false).await;
        announce(&s, cx, announced());
        let m = missions(cx);
        let t = m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx));
        wait(t, cx).await;
        let sl = slot(cx, &id, &call);
        assert_eq!((sl.action_error.as_deref(), sl.retry), (Some("ce plan n’est pas automatique"), Some(AssemblyStep::Propose)));
        let t = m.update(cx, |m, cx| m.retry(&id, &call, "p1", cx));
        wait(t, cx).await;
        assert_eq!(slot(cx, &id, &call).action_error.as_deref(), Some("ce plan n’est pas automatique"));
    }

    // ---------- AC-5.1 : l'assemblage n'est appelé que si le harness l'annonce ----------

    const ASSEMBLY: &str = "harness_plan_assembly";

    /// Ce que ces parcours appellent, assemblage compris : un inventaire explicite.
    fn announced() -> Option<std::collections::HashSet<String>> {
        Some(["harness_journal", "harness_changes", "harness_transcript", ASSEMBLY].into_iter().map(String::from).collect())
    }

    fn announce(s: &Entity<AgentsStore>, cx: &mut TestAppContext, methods: Option<std::collections::HashSet<String>>) {
        act(s, cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.harness_methods = methods;
        });
    }

    fn actions(cx: &mut TestAppContext) -> Vec<String> {
        mock(cx).calls_to(ASSEMBLY).iter().map(|p| p["action"].as_str().unwrap_or("").to_string()).collect()
    }

    /// « AC-5.1 : sans inventaire (RPC absent, 2 ou 4) ou hors inventaire, rien n'est demandé au harness »
    #[gpui_kit::test]
    async fn ac_5_1_assemblage_jamais_appele_sans_annonce(cx: &mut TestAppContext) {
        let (s, id, call, _) = mission(cx, auto(), true).await;
        let m = missions(cx);
        let journal_only = Some(["harness_journal".to_string()].into_iter().collect());
        for (rpc, methods) in [(None, None), (Some(2), None), (Some(4), None), (Some(2), journal_only.clone()), (Some(4), journal_only)] {
            announce(&s, cx, methods);
            act(&s, cx, |s, _| s.rpc_protocol = rpc);
            wait(m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx)), cx).await;
            let sl = slot(cx, &id, &call);
            assert!(sl.proposal.is_none() && sl.acting.is_none(), "RPC {rpc:?} : {sl:?}");
            assert!(sl.action_error.is_some(), "le refus se dit (RPC {rpc:?})");
        }
        assert!(actions(cx).is_empty(), "{:?}", actions(cx));
    }

    /// « AC-5.1 : le lien tombe entre l'aperçu et l'assemblage ; la reconnexion sans annonce n'écrit rien »
    #[gpui_kit::test]
    async fn ac_5_1_lien_perdu_entre_apercu_et_assemblage(cx: &mut TestAppContext) {
        let (s, id, call, _) = mission(cx, auto(), true).await;
        let m = missions(cx);
        announce(&s, cx, announced());
        wait(m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx)), cx).await;
        assert!(slot(cx, &id, &call).proposal.is_some());
        act(&s, cx, |s, cx| s.lose("harness injoignable".into(), None, cx));
        wait(m.update(cx, |m, cx| m.materialize(&id, &call, cx)), cx).await;
        // Reconnecté, découverte sans réponse : toujours rien.
        announce(&s, cx, None);
        act(&s, cx, |s, _| s.rpc_protocol = Some(2));
        wait(m.update(cx, |m, cx| m.materialize(&id, &call, cx)), cx).await;
        assert_eq!(actions(cx), ["propose"]);
        let sl = slot(cx, &id, &call);
        assert!(sl.proposal.is_some() && sl.acting.is_none() && !sl.lost, "l'aperçu reste : {sl:?}");
        assert!(sl.action_error.is_some());
        // Annoncé de nouveau : l'assemblage part une fois.
        announce(&s, cx, announced());
        wait(m.update(cx, |m, cx| m.materialize(&id, &call, cx)), cx).await;
        assert_eq!(actions(cx), ["propose", "materialize"]);
        let sl = slot(cx, &id, &call);
        assert_eq!((sl.proposal, sl.action_error, sl.lost), (None, None, false));
    }

    /// Réponse de l'écriture perdue ; `write` : le harness a-t-il écrit. La première relecture
    /// du journal échoue, l'état reste à relire.
    async fn lost_write(cx: &mut TestAppContext, write: bool) -> (Entity<AgentsStore>, String, String) {
        let (s, id, call, _) = mission(cx, auto(), true).await;
        let m = missions(cx);
        announce(&s, cx, announced());
        wait(m.update(cx, |m, cx| m.propose(&id, &call, "p1", cx)), cx).await;
        let mock = mock(cx);
        mock.set_override(ASSEMBLY, Some(Arc::new(move |params: serde_json::Value, h: &crate::harness::mock::MockHarness| {
            if params["action"] != "materialize" {
                return h.real_call(ASSEMBLY, params);
            }
            let done = write.then(|| h.real_call(ASSEMBLY, params));
            Box::pin(async move {
                if let Some(done) = done {
                    done.await.expect("écrit");
                }
                Err("termorcharness n'a pas répondu à harness_plan_assembly".into())
            })
        })));
        let failures = Arc::new(Mutex::new(1));
        mock.set_override("harness_journal", Some(Arc::new(move |params: serde_json::Value, h: &crate::harness::mock::MockHarness| {
            let mut left = failures.lock();
            if *left > 0 {
                *left -= 1;
                return Box::pin(futures::future::ready(Err("journal injoignable".into())));
            }
            h.real_call("harness_journal", params)
        })));
        wait(m.update(cx, |m, cx| m.materialize(&id, &call, cx)), cx).await;
        let sl = slot(cx, &id, &call);
        assert!(sl.lost && sl.retry == Some(AssemblyStep::Recover), "{sl:?}");
        (s, id, call)
    }

    /// « AC-5.1 : réponse perdue puis reconnexion sans annonce : le journal persistant prouve l'écriture »
    #[gpui_kit::test]
    async fn ac_5_1_reponse_perdue_le_journal_prouve_l_ecriture_sans_reconcile(cx: &mut TestAppContext) {
        let (s, id, call) = lost_write(cx, true).await;
        let m = missions(cx);
        announce(&s, cx, None);
        wait(m.update(cx, |m, cx| m.retry(&id, &call, "p1", cx)), cx).await;
        assert_eq!(actions(cx), ["propose", "materialize"], "aucun reconcile");
        let sl = slot(cx, &id, &call);
        assert_eq!((sl.lost, sl.action_error, sl.proposal), (false, None, None));
        assert_eq!(last_toast(cx).map(|t| t.0).as_deref(), Some("Assembly written to the session worktree"));
    }

    /// « AC-5.1 : réponse perdue, rien au journal, assemblage non annoncé : aucun reconcile ni rejeu »
    #[gpui_kit::test]
    async fn ac_5_1_reponse_perdue_sans_annonce_reste_a_relire(cx: &mut TestAppContext) {
        let (s, id, call) = lost_write(cx, false).await;
        let m = missions(cx);
        for methods in [None, Some(["harness_journal".to_string()].into_iter().collect())] {
            announce(&s, cx, methods);
            wait(m.update(cx, |m, cx| m.retry(&id, &call, "p1", cx)), cx).await;
            wait(m.update(cx, |m, cx| m.materialize(&id, &call, cx)), cx).await;
        }
        assert_eq!(actions(cx), ["propose", "materialize"], "ni reconcile ni rejeu");
        let sl = slot(cx, &id, &call);
        assert!(sl.lost && sl.retry == Some(AssemblyStep::Recover) && sl.proposal.is_some(), "{sl:?}");
        assert!(sl.action_error.is_some());
        // Annoncé : la relecture réconcilie, puis un nouvel essai est permis.
        announce(&s, cx, announced());
        wait(m.update(cx, |m, cx| m.retry(&id, &call, "p1", cx)), cx).await;
        assert_eq!(actions(cx), ["propose", "materialize", "reconcile"]);
        let sl = slot(cx, &id, &call);
        assert!(!sl.lost && sl.retry == Some(AssemblyStep::Materialize), "{sl:?}");
    }
}
