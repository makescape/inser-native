//! US27 · FR-027 : les deux catégories de l'onglet Agents. Un enfant du tour n'a pas de session
//! à lui : il est identifié par la tâche parente, le tour de son départ et son id d'agent. Un
//! travailleur a sa propre session (`<coordinateur>-w<n>`) et ne partage pas cette clé. Aucun
//! rapprochement par le titre : deux enfants homonymes restent deux enfants.

use super::{AgentStatus, SubAgent, collect};
use crate::harness::{Entry, TaskState};
use crate::store::AgentsStore;

/// L'identité d'un enfant du tour, telle que `harness_interrupt_agent` l'attend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChildKey {
    pub task_id: String,
    pub turn: u32,
    pub agent_id: String,
}

/// Un enfant du tour : le sous-agent et le tour de son départ (`None` : tour inconnu, aucune
/// commande ciblée possible).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnChild {
    pub turn: Option<u32>,
    pub agent: SubAgent,
}

impl TurnChild {
    /// Sa clé dans la session `task_id`, issue du même événement `started` ; `None` sans tour.
    pub fn key(&self, task_id: &str) -> Option<ChildKey> {
        Some(ChildKey { task_id: task_id.to_string(), turn: self.turn?, agent_id: self.agent.id.clone() })
    }
}

/// Les enfants du tour de `entries`, dans l'ordre de leur départ. Le même id relancé dans un
/// autre tour est un autre enfant.
pub fn turn_children(entries: &[Entry], busy: bool) -> Vec<TurnChild> {
    collect(entries, busy, true).into_iter().map(|(turn, agent)| TurnChild { turn, agent }).collect()
}

/// Les enfants de l'onglet, les plus récents d'abord : en cours, puis les précédents.
pub fn child_roster(children: &[TurnChild]) -> (Vec<TurnChild>, Vec<TurnChild>) {
    let recent = children.iter().rev();
    let active = recent.clone().filter(|c| c.agent.status == AgentStatus::Run).cloned().collect();
    let previous = recent.filter(|c| c.agent.status != AgentStatus::Run).cloned().collect();
    (active, previous)
}

impl AgentsStore {
    /// Les enfants du tour de la session `task_id`, d'après son transcript chargé.
    pub fn turn_children_of(&self, task_id: &str) -> Vec<TurnChild> {
        let busy = matches!(self.tasks.get(task_id).map(|t| t.state), Some(TaskState::Running | TaskState::Starting));
        self.logs.get(task_id).map(|l| turn_children(&l.entries, busy)).unwrap_or_default()
    }

    /// Les travailleurs connus de la session `task_id` : chacun a sa propre session.
    pub fn workers_of(&self, task_id: &str) -> Vec<String> {
        self.tasks.keys().filter(|id| self.coordinator_in(id).as_deref() == Some(task_id)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{Block, Role};

    fn started(seq: i64, turn: Option<i64>, id: &str, title: &str) -> Entry {
        let block = Block::Agent {
            agent_id: id.into(),
            step: "started".into(),
            engine: Some("codex".into()),
            agent: None,
            title: Some(title.into()),
            text: None,
            ok: None,
        };
        Entry { v: 1, seq, ts_ms: seq, turn, role: Role::System, message: None, content: vec![block], origin: None }
    }

    fn finished(seq: i64, turn: Option<i64>, id: &str) -> Entry {
        let block = Block::Agent { agent_id: id.into(), step: "finished".into(), engine: None, agent: None, title: None, text: Some("Fini".into()), ok: Some(true) };
        Entry { v: 1, seq, ts_ms: seq, turn, role: Role::System, message: None, content: vec![block], origin: None }
    }

    /// « deux enfants homonymes et le même id sur deux tours restent distincts, par tour et par id »
    #[test]
    fn homonymes_et_meme_id_sur_deux_tours() {
        let entries = vec![
            started(1, Some(4), "a", "Recherche"),
            started(2, Some(4), "b", "Recherche"),
            finished(3, Some(4), "a"),
            started(4, Some(5), "a", "Recherche"),
            started(5, None, "x", "Sans tour"),
            started(6, Some(0), "y", "Tour nul"),
        ];
        let children = turn_children(&entries, true);
        let seen: Vec<_> = children.iter().map(|c| (c.turn, c.agent.id.as_str(), c.agent.status)).collect();
        assert_eq!(
            seen,
            [
                (Some(4), "a", AgentStatus::Done),
                (Some(4), "b", AgentStatus::Run),
                (Some(5), "a", AgentStatus::Run),
                (None, "x", AgentStatus::Run),
                (None, "y", AgentStatus::Run),
            ]
        );
        assert_eq!(children[2].key("t"), Some(ChildKey { task_id: "t".into(), turn: 5, agent_id: "a".into() }));
        assert_eq!(children[3].key("t"), None, "sans tour, aucune clé");
        assert_eq!(children[4].key("t"), None, "tour nul, aucune clé");
        // `sub_agents` garde sa règle : le même id relancé remplace le précédent.
        let flat = super::super::sub_agents(&entries, true);
        assert_eq!(flat.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b", "a", "x", "y"]);
        let (active, previous) = child_roster(&children);
        assert_eq!(active.iter().map(|c| (c.turn, c.agent.id.as_str())).collect::<Vec<_>>(), [(None, "y"), (None, "x"), (Some(5), "a"), (Some(4), "b")]);
        assert_eq!(previous.iter().map(|c| (c.turn, c.agent.id.as_str())).collect::<Vec<_>>(), [(Some(4), "a")]);
        // Le même id relancé dans le même tour remplace son départ.
        let again = turn_children(&[started(1, Some(4), "a", "Un"), started(2, Some(4), "a", "Deux")], true);
        assert_eq!(again.iter().map(|c| c.agent.title.as_str()).collect::<Vec<_>>(), ["Deux"]);
    }
}
