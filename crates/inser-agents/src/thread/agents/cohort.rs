//! Lot 05 · plusieurs sous-agents d'un même fil, de moteurs différents. Une cohorte réunit les
//! enfants d'un même appel `delegate` d'un même tour. Chaque enfant a une identité complète
//! (session parente, tour, appel, id d'agent), des statuts indépendants et un nom distinct même
//! quand deux titres sont identiques.
//!
//! Le moteur vient du journal de l’hôte. Un modèle demandé est identifiable dans certains
//! appels structurés de délégation. Seule une source typée peut attester le modèle exécuté
//! et la destination. L’application ne déduit rien d’un titre ou d’une consigne.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::{App, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{AgentStatus, ChildKey, SubAgent, TurnChild, agent_name, own_call, runner, strip_ansi, turn_delegate_groups, turn_of_raw};
use crate::harness::{Entry, TaskState};
use crate::store::AgentsStore;

#[cfg(test)]
mod tests;

/// L'identité d'un enfant : session parente, tour de son départ, appel `delegate` qui l'a lancé
/// (`None` : aucun appel connu au journal) et id d'agent. Jamais un titre.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChildIdentity {
    pub task_id: String,
    pub turn: Option<u32>,
    pub call_id: Option<String>,
    pub agent_id: String,
}

impl ChildIdentity {
    /// La clé de l'arrêt ciblé (US27) ; `None` sans tour connu.
    pub fn stop_key(&self) -> Option<ChildKey> {
        Some(ChildKey { task_id: self.task_id.clone(), turn: self.turn?, agent_id: self.agent_id.clone() })
    }
}

/// Une cohorte : les enfants d'un appel `delegate` d'un tour d'une session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CohortKey {
    pub task_id: String,
    pub turn: Option<u32>,
    pub call_id: String,
}

impl CohortKey {
    pub fn child(&self, agent_id: &str) -> ChildIdentity {
        ChildIdentity { task_id: self.task_id.clone(), turn: self.turn, call_id: Some(self.call_id.clone()), agent_id: agent_id.to_string() }
    }
}

/// D'où vient un fait sur un enfant. Seuls les champs structurés sont retenus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactOrigin {
    /// Un champ typé du journal de l'hôte qui exécute la session parente.
    HostLog,
    /// Le modèle demandé lors de la délégation. Son exécution reste à confirmer.
    Requested,
    /// Le rattachement d'un hôte distant (`inser.attach/1`, US44), qualifié par son `hostId`.
    Attachment,
}

/// L'hôte où travaille un enfant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChildDestination {
    /// Déclaré sur l'hôte de la session parente.
    SessionHost,
    /// Déclaré sur un autre hôte : son identifiant stable et son libellé.
    Host { host_id: String, label: String },
}

/// Au plus 64 caractères affichés pour un fait.
const FACT_MAX: usize = 64;

/// Un fait lisible sur une ligne : sans ANSI ni caractère de contrôle, espaces resserrés, coupé à
/// [`FACT_MAX`] caractères ; `None` s'il ne reste rien.
fn clean_fact(text: &str) -> Option<String> {
    let clean = strip_ansi(text);
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let line: String = line.chars().filter(|c| !c.is_control()).collect();
    if line.is_empty() {
        return None;
    }
    Some(if line.chars().count() > FACT_MAX { format!("{}…", line.chars().take(FACT_MAX).collect::<String>()) } else { line })
}

impl ChildDestination {
    /// Un autre hôte ; `None` sans identifiant utilisable (vide, espaces, contrôle, > 256 octets).
    /// Un libellé vide prend l'identifiant.
    pub fn host(host_id: &str, label: &str) -> Option<Self> {
        let valid = !host_id.is_empty() && host_id.len() <= 256 && !host_id.chars().any(|c| c.is_whitespace() || c.is_control());
        valid.then(|| Self::Host { host_id: host_id.to_string(), label: clean_fact(label).unwrap_or_else(|| host_id.to_string()) })
    }

    /// « sur l'hôte de la session », « sur Studio ».
    pub fn text(&self) -> String {
        match self {
            Self::SessionHost => tr("on the session’s host", "sur l’hôte de la session").into(),
            Self::Host { label, .. } => tr_format!("on {label}", "sur {label}"),
        }
    }
}

/// Modèle demandé ou confirmé et éventuelle destination connue. Construits par [`ChildFacts::checked`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildFacts {
    model: Option<String>,
    destination: Option<ChildDestination>,
    origin: FactOrigin,
}

impl ChildFacts {
    /// `None` si rien d'affichable ne reste. Un modèle vide ou fait d'espaces est ignoré.
    pub fn checked(origin: FactOrigin, model: Option<&str>, destination: Option<ChildDestination>) -> Option<Self> {
        let model = model.and_then(clean_fact);
        let destination = (origin != FactOrigin::Requested).then_some(destination).flatten();
        (model.is_some() || destination.is_some()).then_some(Self { model, destination, origin })
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn destination(&self) -> Option<&ChildDestination> {
        self.destination.as_ref()
    }

    pub fn origin(&self) -> FactOrigin {
        self.origin
    }

    /// « Opus 5.5 · sur Studio » : à côté d'un nom.
    pub fn short(&self) -> String {
        if self.origin == FactOrigin::Requested && let Some(m) = self.model() {
            return tr_format!("requested {m}", "{m} demandé");
        }
        self.model.iter().cloned().chain(self.destination.as_ref().map(ChildDestination::text)).collect::<Vec<_>>().join(" · ")
    }

    /// « Modèle Opus 5.5 · sur Studio » : sur une ligne seule, dans la fiche.
    pub fn line(&self) -> String {
        if self.origin == FactOrigin::Requested && let Some(m) = self.model() {
            return tr_format!("Requested model {m}", "Modèle demandé {m}");
        }
        self.model.as_ref().map(|m| tr_format!("Model {m}", "Modèle {m}")).into_iter().chain(self.destination.as_ref().map(ChildDestination::text)).collect::<Vec<_>>().join(" · ")
    }
}

/// Une source fiable de faits par enfant. Elle répond pour une identité exacte, jamais pour un nom.
pub trait ChildFactsSource {
    fn facts(&self, child: &ChildIdentity) -> Option<ChildFacts>;
}

/// Les positions d’un appel sont utilisables uniquement si l’appel du tour est unique.
/// Une répétition ambiguë invalide la correspondance, même si les enfants portent le même nom.
type Calls<'a> = HashMap<(u32, &'a str), Option<&'a [serde_json::Value]>>;

pub(super) fn requested_calls(entries: &[Entry]) -> Calls<'_> {
    use crate::harness::{Block, Executor, Role};
    let mut calls = Calls::new();
    for entry in entries {
        let Some(turn) = turn_of_raw(entry.turn) else { continue };
        for block in &entry.content {
            let Block::ToolUse { id, name, input, executor } = block else { continue };
            if name != "delegate" { continue }
            let agents = match (&entry.role, executor) {
                (Role::Assistant, Executor::Harness) => input.get("agents").and_then(|v| v.as_array()).map(Vec::as_slice),
                _ => None,
            };
            calls.entry((turn, id)).and_modify(|previous| *previous = None).or_insert(agents);
        }
    }
    calls
}

/// Une demande issue du transcript de cette session, liée à un appel et un enfant précis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedModel {
    turn: u32,
    call: String,
    facts: ChildFacts,
}

impl RequestedModel {
    pub(super) fn resolve(calls: &Calls<'_>, turn: Option<u32>, agent: &SubAgent) -> Option<Self> {
        let turn = turn?;
        let call = super::own_call(&agent.id)?;
        let index = agent.id.get(call.len() + 1..)?;
        if index.starts_with('0') { return None }
        let position = index.parse::<usize>().ok()?.checked_sub(1)?;
        let item = calls.get(&(turn, call))?.as_ref()?.get(position)?;
        if item.get("engine")?.as_str()? != agent.engine || item.get("title").is_some_and(|v| v.as_str() != Some(&agent.title)) {
            return None;
        }
        let model = item.get("model")?.as_str()?.trim();
        if model.len() > 256 || model.chars().any(char::is_control) { return None }
        let facts = ChildFacts::checked(FactOrigin::Requested, Some(model), None)?;
        Some(Self { turn, call: call.into(), facts })
    }
}

impl SubAgent {
    pub fn facts(&self, source: &dyn ChildFactsSource, child: &ChildIdentity) -> Option<ChildFacts> {
        source.facts(child).or_else(|| {
            let requested = self.requested.as_ref()?;
            (self.id == child.agent_id && child.turn == Some(requested.turn) && child.call_id.as_ref() == Some(&requested.call)).then(|| requested.facts.clone())
        })
    }
}

/// Aucune source complémentaire.
pub struct NoFacts;

impl ChildFactsSource for NoFacts {
    fn facts(&self, _: &ChildIdentity) -> Option<ChildFacts> {
        None
    }
}

/// Des faits enregistrés par identité durable (session, tour, id d'agent), avec l'appel qui a
/// lancé l'enfant quand la source le connaît. Un enfant sans tour n'a pas d'identité durable :
/// refusé. Un appel différent de celui de l'enfant interrogé ne répond pas.
#[derive(Debug, Clone, Default)]
pub struct FactsTable {
    facts: HashMap<ChildKey, (Option<String>, ChildFacts)>,
}

impl FactsTable {
    /// `false` : enfant sans tour, rien n'est enregistré. Un second enregistrement remplace.
    pub fn record(&mut self, child: &ChildIdentity, facts: ChildFacts) -> bool {
        let Some(key) = child.stop_key() else { return false };
        self.facts.insert(key, (child.call_id.clone(), facts));
        true
    }

    /// Oublie les faits d'une session (fermeture, changement de profil).
    pub fn forget_task(&mut self, task_id: &str) {
        self.facts.retain(|k, _| k.task_id != task_id);
    }
}

impl ChildFactsSource for FactsTable {
    fn facts(&self, child: &ChildIdentity) -> Option<ChildFacts> {
        let (call, facts) = self.facts.get(&child.stop_key()?)?;
        let same_call = match (call, &child.call_id) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        same_call.then(|| facts.clone())
    }
}

/// La source de l'application. Aucune n'est posée en production tant que le protocole ne porte
/// pas ces faits ; un test ou le raccord de l'hôte la pose.
pub struct ChildFactsGlobal(pub Arc<dyn ChildFactsSource + Send + Sync>);

impl Global for ChildFactsGlobal {}

pub fn set_child_facts_source(cx: &mut App, source: Arc<dyn ChildFactsSource + Send + Sync>) {
    cx.set_global(ChildFactsGlobal(source));
}

/// La source posée, sinon [`NoFacts`].
pub fn child_facts_source(cx: &App) -> Arc<dyn ChildFactsSource + Send + Sync> {
    cx.try_global::<ChildFactsGlobal>().map_or_else(|| Arc::new(NoFacts) as Arc<dyn ChildFactsSource + Send + Sync>, |g| g.0.clone())
}

/// Un enfant dans sa cohorte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CohortMember {
    pub identity: ChildIdentity,
    pub agent: SubAgent,
    pub facts: Option<ChildFacts>,
    /// Son nom, suivi de son id quand un autre enfant de la cohorte porte le même.
    pub label: String,
    /// Arrêt ciblé confirmé par le moteur (US27).
    pub interrupted: bool,
}

impl CohortMember {
    /// « Interrompu » après confirmation, sinon son statut.
    pub fn status_label(&self) -> &'static str {
        if self.interrupted { tr("Interrupted", "Interrompu") } else { self.agent.status.label() }
    }

    /// « Codex · reviewer · Opus 5.5 · sur Studio » : le moteur du journal, puis le modèle et la
    /// destination s'ils viennent d'une source fiable.
    pub fn meta(&self) -> String {
        let mut parts = vec![runner(&self.agent)];
        if let Some(facts) = &self.facts {
            parts.push(facts.short());
        }
        parts.join(" · ")
    }
}

/// Les décomptes indépendants d'une cohorte. Un enfant interrompu n'est compté qu'une fois.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CohortCounts {
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub interrupted: usize,
}

/// La teinte d'un décompte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountTone {
    Accent,
    Muted,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cohort {
    pub key: CohortKey,
    pub members: Vec<CohortMember>,
    pub counts: CohortCounts,
    pub started_at: i64,
    /// La fin du dernier enfant ; `None` tant qu'un enfant travaille.
    pub ended_at: Option<i64>,
}

/// Nomme chaque enfant ; deux homonymes d'une même liste portent aussi leur identifiant.
fn tell_apart(members: &mut [CohortMember]) {
    let names: Vec<String> = members.iter().map(|m| agent_name(&m.agent)).collect();
    for (member, name) in members.iter_mut().zip(&names) {
        let homonym = names.iter().filter(|n| *n == name).count() > 1;
        member.label = if homonym { format!("{name} · {}", member.agent.id) } else { name.clone() };
    }
}

impl Cohort {
    /// Les enfants d'une ligne du fil : ceux de l'appel `key`, et ceux des appels qui l'ont suivi.
    /// Chacun garde l'identité de son propre appel, donc ses faits.
    pub fn of_row(key: CohortKey, agents: &[SubAgent], facts: &dyn ChildFactsSource, interrupted: impl Fn(&ChildIdentity) -> bool) -> Self {
        let mut calls = indexmap::IndexMap::<String, Vec<SubAgent>>::new();
        for agent in agents {
            let call = own_call(&agent.id).unwrap_or(&key.call_id).to_string();
            calls.entry(call).or_default().push(agent.clone());
        }
        let mut parts = calls.into_iter().map(|(call_id, agents)| Self::new(CohortKey { call_id, ..key.clone() }, &agents, facts, &interrupted));
        let Some(mut all) = parts.next() else { return Self::new(key, agents, facts, &interrupted) };
        for part in parts {
            all.members.extend(part.members);
            all.counts.running += part.counts.running;
            all.counts.done += part.counts.done;
            all.counts.failed += part.counts.failed;
            all.counts.interrupted += part.counts.interrupted;
            all.started_at = all.started_at.min(part.started_at);
            all.ended_at = all.ended_at.zip(part.ended_at).map(|(a, b)| a.max(b));
        }
        tell_apart(&mut all.members);
        all
    }

    /// `interrupted` : l'arrêt ciblé de cet enfant est confirmé.
    pub fn new(key: CohortKey, agents: &[SubAgent], facts: &dyn ChildFactsSource, interrupted: impl Fn(&ChildIdentity) -> bool) -> Self {
        let mut counts = CohortCounts::default();
        let mut seen = HashSet::new();
        let mut members: Vec<CohortMember> = agents
            .iter()
            .filter(|a| seen.insert(a.id.clone()))
            .map(|agent| {
                let identity = key.child(&agent.id);
                let interrupted = interrupted(&identity);
                match (interrupted, agent.status) {
                    (true, _) | (_, AgentStatus::Stopped) => counts.interrupted += 1,
                    (false, AgentStatus::Run) => counts.running += 1,
                    (false, AgentStatus::Done) => counts.done += 1,
                    (false, AgentStatus::Err) => counts.failed += 1,
                }
                CohortMember { facts: agent.facts(facts, &identity), identity, agent: agent.clone(), label: String::new(), interrupted }
            })
            .collect();
        tell_apart(&mut members);
        let started_at = members.iter().map(|m| m.agent.started_at).min().unwrap_or(0);
        let ended_at = if members.iter().any(|m| m.agent.status == AgentStatus::Run) {
            None
        } else {
            members.iter().filter_map(|m| m.agent.ended_at).max()
        };
        Self { key, members, counts, started_at, ended_at }
    }

    /// L'enfant de cette identité exacte ; jamais par son nom.
    pub fn member(&self, child: &ChildIdentity) -> Option<&CohortMember> {
        self.members.iter().find(|m| &m.identity == child)
    }

    /// Les moteurs distincts, dans l'ordre des départs.
    pub fn engines(&self) -> Vec<&str> {
        let mut engines: Vec<&str> = vec![];
        for m in &self.members {
            if !engines.contains(&m.agent.engine.as_str()) {
                engines.push(&m.agent.engine);
            }
        }
        engines
    }

    /// « 2 sous-agents ».
    pub fn title(&self) -> String {
        match self.members.len() {
            1 => tr("1 subagent", "1 sous-agent").into(),
            n => tr_format!("{n} subagents", "{n} sous-agents"),
        }
    }

    /// Les décomptes non nuls, dans l'ordre : en cours, terminés, en échec, interrompus.
    pub fn count_parts(&self) -> Vec<(CountTone, String)> {
        let CohortCounts { running, done, failed, interrupted } = self.counts;
        let mut parts = vec![];
        if running > 0 {
            parts.push((CountTone::Accent, tr_format!("{running} in progress", "{running} en cours")));
        }
        if done > 0 {
            parts.push((CountTone::Muted, if done == 1 { tr("1 done", "1 terminé").into() } else { tr_format!("{done} done", "{done} terminés") }));
        }
        if failed > 0 {
            parts.push((CountTone::Danger, tr_format!("{failed} failed", "{failed} en échec")));
        }
        if interrupted > 0 {
            parts.push((CountTone::Muted, if interrupted == 1 { tr("1 interrupted", "1 interrompu").into() } else { tr_format!("{interrupted} interrupted", "{interrupted} interrompus") }));
        }
        parts
    }

    /// Le nom accessible du groupe : titre et décomptes, sans la durée qui défile.
    pub fn summary(&self) -> String {
        std::iter::once(self.title()).chain(self.count_parts().into_iter().map(|(_, t)| t)).collect::<Vec<_>>().join(" · ")
    }

    /// Début et fin de la durée du groupe : figée quand tous ont fini, sinon jusqu'à `now`.
    pub fn span(&self, now: i64) -> (i64, i64) {
        (self.started_at, self.ended_at.unwrap_or(now))
    }
}

/// Les appels `delegate` de chaque enfant : (tour, id d'agent) → id de l'appel.
pub fn child_calls(entries: &[Entry], busy: bool) -> HashMap<(Option<u32>, String), String> {
    let mut calls = HashMap::new();
    for ((turn, call), agents) in turn_delegate_groups(entries, busy) {
        for agent in agents {
            calls.insert((turn_of_raw(turn), agent.id), call.clone());
        }
    }
    calls
}

impl TurnChild {
    /// Son identité complète dans la session `task_id`, l'appel pris dans `calls`.
    pub fn identity(&self, task_id: &str, calls: &HashMap<(Option<u32>, String), String>) -> ChildIdentity {
        ChildIdentity {
            task_id: task_id.to_string(),
            turn: self.turn,
            call_id: calls.get(&(self.turn, self.agent.id.clone())).cloned(),
            agent_id: self.agent.id.clone(),
        }
    }
}

/// Les cohortes non vides de `entries`, dans l'ordre des appels du fil.
pub fn cohorts(task_id: &str, entries: &[Entry], busy: bool, facts: &dyn ChildFactsSource, interrupted: impl Fn(&ChildIdentity) -> bool) -> Vec<Cohort> {
    turn_delegate_groups(entries, busy)
        .into_iter()
        .filter(|(_, agents)| !agents.is_empty())
        .map(|((turn, call_id), agents)| Cohort::new(CohortKey { task_id: task_id.to_string(), turn: turn_of_raw(turn), call_id }, &agents, facts, &interrupted))
        .collect()
}

impl AgentsStore {
    /// Les cohortes de la session `task_id`, avec les arrêts ciblés confirmés du store.
    pub fn cohorts_of(&self, task_id: &str, facts: &dyn ChildFactsSource) -> Vec<Cohort> {
        let busy = matches!(self.tasks.get(task_id).map(|t| t.state), Some(TaskState::Running | TaskState::Starting));
        let Some(log) = self.logs.get(task_id) else { return vec![] };
        cohorts(task_id, &log.entries, busy, facts, |child| self.child_interrupted(child))
    }

    /// L'arrêt ciblé de cet enfant est confirmé par le moteur.
    pub fn child_interrupted(&self, child: &ChildIdentity) -> bool {
        child.stop_key().and_then(|k| self.agent_stop(&k)).is_some_and(|s| s.phase == super::StopPhase::Interrupted)
    }

    /// Les appels des enfants de la session `task_id` (voir [`child_calls`]).
    pub fn child_calls_of(&self, task_id: &str) -> HashMap<(Option<u32>, String), String> {
        let busy = matches!(self.tasks.get(task_id).map(|t| t.state), Some(TaskState::Running | TaskState::Starting));
        self.logs.get(task_id).map(|l| child_calls(&l.entries, busy)).unwrap_or_default()
    }
}
