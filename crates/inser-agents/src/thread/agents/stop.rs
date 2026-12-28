//! US27 · FR-027 : arrêter un seul enfant du tour (`harness_interrupt_agent`, `agentInterruptProtocol`
//! 1, Kernel et Bash RPC 4). La cible est la clé tâche + tour + id du même événement
//! `started`, jamais un titre ni une session de travailleur. Chaque confirmation est revalidée
//! sur le transcript, le tour visible, la capacité et le lien du moment ; une session n'a qu'un
//! arrêt en vol à la fois, dans le store commun aux fenêtres.
//!
//! `interrupted` confirme l'arrêt ; `not_running` fait relire la liste ; `unsupported` retire la
//! commande pour ce lien et cette session ; sous Bash, pour ce seul enfant, car le même tour mêle
//! ceux de `delegate`, qu'il arrête, et ceux que le moteur lance lui-même. Une réponse perdue ou un lien coupé rendent l'effet
//! inconnu : rien n'est rejoué, le journal du parent tranche après reprise. Aucun repli vers
//! `harness_interrupt`, `harness_stop` ni la fermeture du fil : ce module ne les appelle pas.

use std::collections::{BTreeMap, HashMap, HashSet};

use futures::FutureExt as _;
use gpui_kit::Context;
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::{AgentStatus, ChildKey, agent_name, own_call};
use crate::harness::{Block, HarnessClient, HarnessFuture, HarnessResult};
use crate::store::{AgentsStore, HarnessLink};

/// Taille maximale d'un id d'agent, en octets UTF-8 (`kernel/host/src/rpc.rs`).
pub const AGENT_ID_MAX: usize = 1024;

/// Paramètres de `harness_interrupt_agent`, exactement ceux du contrat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptAgent {
    pub task_id: String,
    pub expected_turn: u32,
    pub agent_id: String,
}

impl From<&ChildKey> for InterruptAgent {
    fn from(key: &ChildKey) -> Self {
        Self { task_id: key.task_id.clone(), expected_turn: key.turn, agent_id: key.agent_id.clone() }
    }
}

/// Ce que l'hôte dit d'un arrêt ciblé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInterruptStatus {
    Interrupted,
    NotRunning,
    Unsupported,
}

/// Réponse de `harness_interrupt_agent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInterruptResult {
    pub status: AgentInterruptStatus,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Pourquoi `call` sort du contrat ; `None` : tâche nommée, tour non nul, id de 1 à
/// [`AGENT_ID_MAX`] octets sans caractère nul.
pub fn interrupt_call_refusal(call: &InterruptAgent) -> Option<String> {
    if !crate::harness::is_task_id(&call.task_id) {
        return Some(tr("Unknown session.", "Session inconnue.").into());
    }
    if call.expected_turn == 0 {
        return Some(tr("Unknown turn: nothing was stopped.", "Tour inconnu : rien n’a été arrêté.").into());
    }
    if call.agent_id.is_empty() || call.agent_id.len() > AGENT_ID_MAX || call.agent_id.contains('\0') {
        return Some(tr("Invalid subagent identifier: nothing was stopped.", "Identifiant de sous-agent invalide : rien n’a été arrêté.").into());
    }
    None
}

impl HarnessClient {
    /// `harness_interrupt_agent` : arrête le seul enfant `agent_id` du tour `expected_turn`.
    /// Une identité hors contrat est refusée ici, sans appel. Un `Err` vaut sinon réponse
    /// perdue : l'effet reste à vérifier. Jamais de repli vers une interruption globale.
    pub fn interrupt_agent(&self, call: InterruptAgent) -> HarnessFuture<AgentInterruptResult> {
        if let Some(reason) = interrupt_call_refusal(&call) {
            return futures::future::ready(Err(reason)).boxed();
        }
        let params = match serde_json::to_value(&call) {
            Ok(params) => params,
            Err(e) => return futures::future::ready(Err(e.to_string())).boxed(),
        };
        self.call("harness_interrupt_agent", params)
            .map(|r| {
                r.and_then(|value| {
                    serde_json::from_value(value)
                        .map_err(|_| tr("Unreadable reply to the stop.", "Réponse illisible à l’arrêt.").to_string())
                })
            })
            .boxed()
    }
}

/// Où en est l'arrêt d'un enfant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopPhase {
    /// Parti, réponse attendue.
    Sending,
    /// Confirmé par le moteur.
    Interrupted,
    /// Le moteur dit qu'il ne tournait plus : la liste est relue.
    NotRunning,
    /// Le moteur ne sait pas arrêter un seul enfant ici : commande retirée pour ce lien.
    Unsupported,
    /// Réponse perdue ou lien coupé : effet inconnu, à vérifier au journal du parent.
    Unknown,
    /// Refusé avant tout appel : la vue montrait un enfant fini, remplacé ou absent.
    Refused,
}

/// Pourquoi une vue ancienne n'a rien arrêté ; dit dans la langue du moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StaleReason {
    /// L'enfant n'est plus au journal de la session.
    Missing,
    /// Un autre tour a remplacé le sien.
    TurnReplaced { now: u32 },
    /// Plus aucun tour en cours.
    NoTurn,
    /// Il a déjà fini.
    Finished,
    /// Le moteur l'a déjà arrêté.
    AlreadyStopped,
}

/// Le texte d'un refus pour vue ancienne, avec le nom et le tour de la cible.
pub fn stale_text(reason: StaleReason, name: &str, turn: u32) -> String {
    match reason {
        StaleReason::Missing => tr(
            "This subagent is no longer in the session’s log. Nothing was stopped: the list was read again.",
            "Ce sous-agent n’est plus dans le journal de la session. Rien n’a été arrêté : la liste a été relue.",
        ).into(),
        StaleReason::TurnReplaced { now } => tr_format!(
            "Turn {turn} was replaced by turn {now}. Nothing was stopped: the list was read again.",
            "Le tour {now} a remplacé le tour {turn}. Rien n’a été arrêté : la liste a été relue."
        ),
        StaleReason::NoTurn => tr(
            "No turn is running in this session. Nothing was stopped: the list was read again.",
            "Aucun tour en cours dans cette session. Rien n’a été arrêté : la liste a été relue.",
        ).into(),
        StaleReason::Finished => tr_format!(
            "“{name}” (turn {turn}) has already finished. Nothing was stopped: the list was read again.",
            "« {name} » (tour {turn}) a déjà fini. Rien n’a été arrêté : la liste a été relue."
        ),
        StaleReason::AlreadyStopped => tr(
            "This subagent was already stopped. Nothing was sent again.",
            "Ce sous-agent est déjà arrêté. Rien n’est reparti.",
        ).into(),
    }
}

/// Le dernier arrêt demandé pour un enfant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStop {
    pub attempt: u64,
    pub key: ChildKey,
    /// Le nom affiché à la confirmation, pour le dire ; jamais une identité.
    pub name: String,
    pub phase: StopPhase,
    /// La raison donnée par le moteur, telle quelle.
    pub reason: Option<String>,
    /// Le refus local d'une vue ancienne (`StopPhase::Refused`).
    pub refused: Option<StaleReason>,
    /// Le lien (`AgentsStore::epoch`) sur lequel l'arrêt est parti.
    pub epoch: u64,
    pub at: i64,
}

/// Ce que la commande « Arrêter ce sous-agent » peut faire maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOffer {
    Ready,
    /// Un arrêt de cette session attend sa réponse : rien d'autre ne part.
    Pending,
    /// Le harness de ce lien n'offre pas l'arrêt ciblé (ou plus, après `unsupported`).
    Absent,
    /// Pourquoi cet enfant ne peut pas être arrêté.
    Unavailable(String),
}

/// Les arrêts ciblés, communs à toutes les fenêtres (un champ du store).
#[derive(Default)]
pub struct AgentStops {
    profile: Option<String>,
    records: BTreeMap<ChildKey, AgentStop>,
    /// Les arrêts en vol et le client qui les a envoyés.
    sending: HashMap<u64, HarnessClient>,
    /// `unsupported` reçu : (lien, session).
    unsupported: HashSet<(u64, String)>,
    next: u64,
}

/// Le refus d'un enfant que le moteur a lancé sans passer par `delegate`, sous Bash.
fn engine_runs_it() -> String {
    tr(
        "The engine runs this subagent itself: it can’t be stopped alone and ends with the turn. Nothing was stopped.",
        "Le moteur conduit lui-même ce sous-agent : il ne s’arrête pas seul et finit avec le tour. Rien n’a été arrêté.",
    )
    .into()
}

/// Pourquoi un arrêt ne part pas.
enum Refusal {
    Absent(String),
    Pending(String),
    /// L'enfant, l'identité ou l'état déjà connu l'interdisent.
    Blocked(String),
    /// La vue était ancienne : refus gardé pour l'enfant visé, liste relue.
    Stale(StaleReason),
}

impl Refusal {
    fn text(&self, name: &str, turn: u32) -> String {
        match self {
            Self::Absent(t) | Self::Pending(t) | Self::Blocked(t) => t.clone(),
            Self::Stale(reason) => stale_text(*reason, name, turn),
        }
    }
}

impl AgentsStore {
    pub(crate) fn select_child_profile(&mut self) {
        let profile = self.draft_profile();
        let stops = &mut self.agent_stops;
        if stops.profile.as_ref().is_some_and(|p| p != &profile) {
            // Le compteur ne repart pas à zéro : un reçu du profil précédent peut encore arriver.
            stops.records.clear();
            stops.sending.clear();
            stops.unsupported.clear();
        }
        stops.profile = Some(profile);
    }

    fn stop_link_live(&self) -> bool {
        self.connected && matches!(self.link, HarnessLink::Ready)
    }

    /// Le dernier arrêt demandé pour `key`. Un arrêt parti sur un lien perdu ou remplacé est
    /// inconnu tant que sa réponse n'est pas arrivée.
    pub fn agent_stop(&self, key: &ChildKey) -> Option<AgentStop> {
        let mut record = self.agent_stops.records.get(key)?.clone();
        if record.phase == StopPhase::Sending && (!self.stop_link_live() || record.epoch != self.epoch) {
            record.phase = StopPhase::Unknown;
        }
        Some(record)
    }

    /// Ce que la commande peut faire pour `key` maintenant.
    pub fn agent_stop_offer(&self, key: &ChildKey) -> StopOffer {
        match self.stop_refusal(key) {
            None => StopOffer::Ready,
            Some(Refusal::Absent(_)) => StopOffer::Absent,
            Some(Refusal::Pending(_)) => StopOffer::Pending,
            Some(r) => StopOffer::Unavailable(r.text(&self.child_name(key), key.turn)),
        }
    }

    /// Le nom à dire pour `key` : celui de l'enfant au journal, sinon celui du dernier arrêt,
    /// sinon son id. Un nom ne sert jamais à retrouver l'enfant.
    fn child_name(&self, key: &ChildKey) -> String {
        self.turn_children_of(&key.task_id)
            .into_iter()
            .find(|c| c.turn == Some(key.turn) && c.agent.id == key.agent_id)
            .map(|c| agent_name(&c.agent))
            .or_else(|| self.agent_stops.records.get(key).map(|r| r.name.clone()))
            .unwrap_or_else(|| key.agent_id.clone())
    }

    /// Sous Bash, l'enfant que le moteur a lancé lui-même : son appel ne porte pas la liste d'agents
    /// que `delegate` reçoit. Bash n'a aucun moyen de l'arrêter seul. Appel introuvable : `false`,
    /// le daemon répondra.
    fn run_by_engine(&self, key: &ChildKey) -> bool {
        let Some(call) = own_call(&key.agent_id).filter(|_| self.is_bash()) else { return false };
        self.logs.get(&key.task_id).is_some_and(|log| {
            log.entries.iter().flat_map(|e| &e.content).any(|b| {
                matches!(b, Block::ToolUse { id, name, input, .. } if id == call && name == "delegate" && !input["agents"].is_array())
            })
        })
    }

    fn stop_refusal(&self, key: &ChildKey) -> Option<Refusal> {
        if !self.agent_interrupt_offered() {
            return Some(Refusal::Absent(tr(
                "This harness can’t stop a single subagent. Nothing was stopped.",
                "Ce harness ne peut pas arrêter un seul sous-agent. Rien n’a été arrêté.",
            ).into()));
        }
        if self.agent_stops.unsupported.contains(&(self.epoch, key.task_id.clone())) {
            return Some(Refusal::Absent(tr(
                "This engine can’t stop a single subagent in this session. Nothing was stopped.",
                "Ce moteur ne peut pas arrêter un seul sous-agent dans cette session. Rien n’a été arrêté.",
            ).into()));
        }
        if let Some(reason) = interrupt_call_refusal(&InterruptAgent::from(key)) {
            return Some(Refusal::Blocked(reason));
        }
        if !self.tasks.contains_key(&key.task_id) {
            return Some(Refusal::Blocked(tr("Unknown session.", "Session inconnue.").into()));
        }
        // Les sessions aux outils natifs ne délèguent pas l’arrêt au Kernel. Bash, lui, répond enfant
        // par enfant.
        if !self.is_bash() && self.tasks.get(&key.task_id).and_then(|task| task.isolation) != Some(crate::harness::Isolation::Kernel) {
            return Some(Refusal::Absent(tr(
                "This session does not delegate its subagents to the Kernel. Nothing was stopped.",
                "Cette session ne confie pas ses sous-agents au Kernel. Rien n’a été arrêté.",
            ).into()));
        }
        if self.tasks.contains_key(&key.agent_id) {
            return Some(Refusal::Blocked(tr(
                "A worker has its own session: this command only stops a subagent of the turn. Nothing was stopped.",
                "Un travailleur a sa propre session : cette commande n’arrête qu’un sous-agent du tour. Rien n’a été arrêté.",
            ).into()));
        }
        let in_flight = self.agent_stops.records.keys().filter(|k| k.task_id == key.task_id)
            .any(|k| self.agent_stop(k).is_some_and(|r| r.phase == StopPhase::Sending));
        if in_flight {
            return Some(Refusal::Pending(tr(
                "A stop is waiting for its answer in this session. Nothing else was sent.",
                "Un arrêt attend sa réponse dans cette session. Rien d’autre n’est parti.",
            ).into()));
        }
        match self.agent_stop(key) {
            // Une vue ancienne le montre encore en cours : relue, sans double effet.
            Some(r) if self.is_bash() && r.epoch == self.epoch && r.phase == StopPhase::Unsupported => return Some(Refusal::Blocked(engine_runs_it())),
            Some(r) if r.phase == StopPhase::Interrupted => return Some(Refusal::Stale(StaleReason::AlreadyStopped)),
            Some(r) if r.epoch == self.epoch && matches!(r.phase, StopPhase::Unknown | StopPhase::NotRunning) => {
                return Some(Refusal::Blocked(tr(
                    "The previous stop of this subagent is still to be checked in the parent’s log. Nothing was sent again.",
                    "L’arrêt précédent de ce sous-agent reste à vérifier dans le journal du parent. Rien n’est reparti.",
                ).into()));
            }
            _ => {}
        }
        let children = self.turn_children_of(&key.task_id);
        let Some(child) = children.iter().find(|c| c.turn == Some(key.turn) && c.agent.id == key.agent_id) else {
            return Some(Refusal::Stale(StaleReason::Missing));
        };
        match self.visible_turn(&key.task_id) {
            Some(now) if now == key.turn => {}
            Some(now) => return Some(Refusal::Stale(StaleReason::TurnReplaced { now })),
            None => return Some(Refusal::Stale(StaleReason::NoTurn)),
        }
        if child.agent.status != AgentStatus::Run {
            return Some(Refusal::Stale(StaleReason::Finished));
        }
        self.run_by_engine(key).then(|| Refusal::Blocked(engine_runs_it()))
    }

    /// Arrête le seul enfant `key`, après revalidation. `Err` : rien n'est parti, avec la raison.
    pub fn stop_agent(&mut self, key: &ChildKey, cx: &mut Context<Self>) -> Result<(), String> {
        let name = self.child_name(key);
        if let Some(refusal) = self.stop_refusal(key) {
            let text = refusal.text(&name, key.turn);
            if let Refusal::Stale(reason) = refusal {
                // Un résultat du moteur reste la preuve : un refus local ne le remplace pas.
                if self.agent_stops.records.get(key).is_none_or(|r| r.phase == StopPhase::Refused) {
                    let record = self.new_stop(key, name, StopPhase::Refused, Some(reason));
                    self.agent_stops.records.insert(key.clone(), record);
                }
                self.load_transcript(&key.task_id, true, cx).detach();
                self.changed_volatile(cx);
            }
            return Err(text);
        }
        let record = self.new_stop(key, name, StopPhase::Sending, None);
        let attempt = record.attempt;
        let client = Self::client(cx);
        self.agent_stops.sending.insert(attempt, client.clone());
        self.agent_stops.records.insert(key.clone(), record);
        self.changed_volatile(cx);
        let read = client.interrupt_agent(InterruptAgent::from(key));
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| s.agent_stop_answered(&key, attempt, result, cx));
        })
        .detach();
        Ok(())
    }

    fn new_stop(&mut self, key: &ChildKey, name: String, phase: StopPhase, refused: Option<StaleReason>) -> AgentStop {
        self.agent_stops.next += 1;
        AgentStop { attempt: self.agent_stops.next, key: key.clone(), name, phase, reason: None, refused, epoch: self.epoch, at: crate::now_ms() }
    }

    /// La réponse d'un arrêt, même tardive : elle ne vaut que pour son propre envoi.
    fn agent_stop_answered(&mut self, key: &ChildKey, attempt: u64, result: HarnessResult<AgentInterruptResult>, cx: &mut Context<Self>) {
        let client = self.agent_stops.sending.remove(&attempt);
        let current = Self::client(cx);
        let live = self.stop_link_live();
        let epoch = self.epoch;
        let bash = self.is_bash();
        let Some(record) = self.agent_stops.records.get_mut(key).filter(|r| r.attempt == attempt && r.phase == StopPhase::Sending) else {
            return;
        };
        let same_link = live && record.epoch == epoch && client.is_some_and(|c| c.same(&current));
        match result {
            Ok(AgentInterruptResult { status, reason }) => {
                record.reason = reason.filter(|r| !r.trim().is_empty());
                record.phase = match status {
                    AgentInterruptStatus::Interrupted => StopPhase::Interrupted,
                    AgentInterruptStatus::NotRunning => StopPhase::NotRunning,
                    AgentInterruptStatus::Unsupported => StopPhase::Unsupported,
                };
                if status == AgentInterruptStatus::Unsupported && !bash {
                    let link = record.epoch;
                    self.agent_stops.unsupported.insert((link, key.task_id.clone()));
                }
            }
            // L'effet est inconnu : rien n'est rejoué, le journal du parent tranchera.
            Err(_) => {
                record.phase = StopPhase::Unknown;
                record.reason = None;
            }
        }
        let phase = record.phase;
        if same_link && phase != StopPhase::Unsupported {
            self.load_transcript(&key.task_id, true, cx).detach();
        }
        self.changed_volatile(cx);
    }

    /// Le résultat d'un arrêt de `key`, dit avec le nom et le tour de la cible.
    pub fn agent_stop_line(&self, key: &ChildKey) -> Option<String> {
        let record = self.agent_stop(key)?;
        let (name, turn) = (record.name.as_str(), key.turn);
        Some(match record.phase {
            StopPhase::Sending => tr_format!(
                "Stopping “{name}” (turn {turn})… The session and the other subagents continue.",
                "Arrêt de « {name} » (tour {turn}) en cours… La session et les autres sous-agents continuent."
            ),
            StopPhase::Interrupted => tr_format!(
                "You stopped “{name}” (turn {turn}). The session and the other subagents continue.",
                "Tu as arrêté « {name} » (tour {turn}). La session et les autres sous-agents continuent."
            ),
            StopPhase::NotRunning => tr_format!(
                "“{name}” (turn {turn}) was no longer running: nothing was stopped. The list was read again.",
                "« {name} » (tour {turn}) ne tournait plus : rien n’a été arrêté. La liste a été relue."
            ),
            StopPhase::Unsupported => tr_format!(
                "This engine can’t stop “{name}” (turn {turn}) alone: nothing was stopped and the session continues.",
                "Ce moteur ne peut pas arrêter « {name} » (tour {turn}) seul : rien n’a été arrêté et la session continue."
            ),
            StopPhase::Unknown if record.epoch != self.epoch && self.stop_link_live() => {
                let child = self.turn_children_of(&key.task_id).into_iter().find(|c| c.turn == Some(turn) && c.agent.id == key.agent_id);
                match child.map(|c| c.agent.status) {
                    Some(AgentStatus::Run) => tr_format!(
                        "The stop of “{name}” (turn {turn}) is unconfirmed: the link dropped. The log read again shows it still running; nothing else was stopped.",
                        "L’arrêt de « {name} » (tour {turn}) n’est pas confirmé : le lien s’est coupé. Le journal relu le montre encore en cours ; rien d’autre n’a été arrêté."
                    ),
                    Some(status) => tr_format!(
                        "The stop of “{name}” (turn {turn}) is unconfirmed: the link dropped. The log read again shows it ended ({}).",
                        "L’arrêt de « {name} » (tour {turn}) n’est pas confirmé : le lien s’est coupé. Le journal relu le montre fini ({})."
                        , status.label()
                    ),
                    None => tr_format!(
                        "The stop of “{name}” (turn {turn}) is unconfirmed: the link dropped, and it is no longer in the log.",
                        "L’arrêt de « {name} » (tour {turn}) n’est pas confirmé : le lien s’est coupé, et il n’est plus dans le journal."
                    ),
                }
            }
            StopPhase::Unknown => tr_format!(
                "The stop of “{name}” (turn {turn}) is unconfirmed: the reply was lost or the link dropped. Result unknown; nothing else was stopped. Waiting for the parent’s log.",
                "L’arrêt de « {name} » (tour {turn}) n’est pas confirmé : la réponse s’est perdue ou le lien s’est coupé. Résultat inconnu ; rien d’autre n’a été arrêté. En attente du journal du parent."
            ),
            StopPhase::Refused => stale_text(record.refused.unwrap_or(StaleReason::Missing), name, turn),
        })
    }

    /// Le statut à montrer pour un enfant à la place du sien : interrompu après confirmation du
    /// moteur, en cours d'arrêt pendant l'envoi.
    pub fn child_stop_label(&self, key: &ChildKey) -> Option<&'static str> {
        match self.agent_stop(key)?.phase {
            StopPhase::Interrupted => Some(tr("Interrupted", "Interrompu")),
            StopPhase::Sending => Some(tr("Stopping…", "Arrêt…")),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// « les paramètres exacts du contrat, et les trois réponses ; un statut inconnu est illisible »
    #[test]
    fn contrat_de_l_arret_cible() {
        let key = ChildKey { task_id: "t".into(), turn: 4, agent_id: "d4-1".into() };
        assert_eq!(serde_json::to_value(InterruptAgent::from(&key)).unwrap(), json!({"taskId":"t","expectedTurn":4,"agentId":"d4-1"}));
        for (status, expected) in [
            ("interrupted", AgentInterruptStatus::Interrupted),
            ("not_running", AgentInterruptStatus::NotRunning),
            ("unsupported", AgentInterruptStatus::Unsupported),
        ] {
            let read: AgentInterruptResult = serde_json::from_value(json!({"status":status,"reason":null})).unwrap();
            assert_eq!(read, AgentInterruptResult { status: expected, reason: None });
        }
        let read: AgentInterruptResult = serde_json::from_value(json!({"status":"unsupported","reason":"native"})).unwrap();
        assert_eq!(read.reason.as_deref(), Some("native"));
        assert!(serde_json::from_value::<AgentInterruptResult>(json!({"status":"stopped","reason":null})).is_err());
        assert!(serde_json::from_value::<AgentInterruptResult>(json!({"reason":null})).is_err());
    }

    /// « tour nul, id vide, de plus de 1024 octets ou avec un caractère nul : hors contrat »
    #[test]
    fn identites_hors_contrat() {
        let call = |task: &str, turn: u32, id: &str| InterruptAgent { task_id: task.into(), expected_turn: turn, agent_id: id.into() };
        assert_eq!(interrupt_call_refusal(&call("desk-test", 4, "a")), None);
        assert_eq!(interrupt_call_refusal(&call("desk-test", 4, &"a".repeat(AGENT_ID_MAX))), None);
        for bad in [call("", 4, "a"), call("inconnue", 4, "a"), call("desk-test", 0, "a"), call("desk-test", 4, ""), call("desk-test", 4, &"a".repeat(AGENT_ID_MAX + 1)), call("desk-test", 4, "a\0b")] {
            assert!(interrupt_call_refusal(&bad).is_some(), "{bad:?}");
        }
        // Les octets comptent, pas les caractères.
        assert!(interrupt_call_refusal(&call("desk-test", 4, &"é".repeat(513))).is_some());
    }
}
