//! Les alertes d'une mission (DEV-INS-8, AC-5.9) : une par épisode d'attente (autorisation,
//! question, retenue, révision à approuver, fin de mission), rattachée à l'identifiant durable de
//! son événement. Au premier plan : pastille sur la session du coordinateur et toast ; en
//! arrière-plan : notification système. Un épisode déjà signalé ne l'est plus, quel que soit le
//! mode et même après une reconnexion : la mémoire des épisodes survit aux époques du lien.
//! Pur : la remise (toast, pastille, notification) est faite par `Missions`.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashSet;

use super::operator::{MissionSnapshot, SnapshotNode, mission_state_label};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlertKind {
    Permission,
    Question,
    Hold,
    Revision,
    Finished,
}

/// Un épisode d'attente : `episode` est sa clé durable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionAlert {
    pub episode: String,
    pub kind: AlertKind,
    /// La session du coordinateur.
    pub task_id: String,
    pub node: Option<String>,
    pub text: String,
}

/// Où l'alerte est remise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertRoute {
    /// Pastille sur la session du coordinateur et toast.
    Foreground,
    /// Notification système (remise par l'application, hors de ce module).
    Background,
}

/// L'épisode : l'identifiant durable de l'événement s'il est donné, sinon une clé stable
/// (révision, nœud, tentative, nature) qui ne change pas d'une relecture à l'autre.
fn episode(task_id: &str, kind: AlertKind, seq: Option<i64>, rest: &str) -> String {
    match seq {
        Some(seq) => format!("{task_id}#{seq}"),
        None => format!("{task_id}#{kind:?}#{rest}"),
    }
}

fn node_kind(node: &SnapshotNode) -> Option<AlertKind> {
    match node.state.as_str() {
        "permission" => Some(AlertKind::Permission),
        "question" | "asking" => Some(AlertKind::Question),
        "held" => Some(AlertKind::Hold),
        _ => None,
    }
}

/// Les épisodes d'attente ouverts dans l'instantané.
pub fn alerts_of(task_id: &str, snapshot: &MissionSnapshot) -> Vec<MissionAlert> {
    let mut out = Vec::new();
    let revision = snapshot.revision.to_string();
    if let Some(p) = &snapshot.proposal {
        out.push(MissionAlert {
            episode: episode(task_id, AlertKind::Revision, p.event_seq, &p.revision.to_string()),
            kind: AlertKind::Revision,
            task_id: task_id.into(),
            node: None,
            text: tr("A mission revision awaits your approval.", "Une révision de la mission attend ton approbation.").to_string(),
        });
    }
    for node in &snapshot.nodes {
        let Some(kind) = node_kind(node) else { continue };
        let title = if node.title.is_empty() { node.id.as_str() } else { node.title.as_str() };
        let rest = format!("{revision}#{}#{}#{}", node.id, node.attempt.unwrap_or(0), node.hold_reason.as_deref().unwrap_or(""));
        let text = match kind {
            AlertKind::Permission => tr_format!("{title}: awaiting permission.", "{title} : attend une autorisation."),
            AlertKind::Question => tr_format!("{title}: has a question.", "{title} : pose une question."),
            _ => tr_format!("{title}: on hold.", "{title} : retenu."),
        };
        out.push(MissionAlert { episode: episode(task_id, kind, node.event_seq, &rest), kind, task_id: task_id.into(), node: Some(node.id.clone()), text });
    }
    // Une retenue de la mission entière (Kernel 0.6.x : `held`, `budget_held`, sans nœud lisible).
    if matches!(snapshot.state.as_str(), "held" | "budget_held") {
        let rest = format!("{revision}#{}#{}", snapshot.state, snapshot.reason.as_deref().unwrap_or(""));
        out.push(MissionAlert {
            episode: episode(task_id, AlertKind::Hold, None, &rest),
            kind: AlertKind::Hold,
            task_id: task_id.into(),
            node: None,
            text: tr_format!("Mission on hold: {}.", "Mission retenue : {}.", mission_state_label(&snapshot.state)),
        });
    }
    if snapshot.is_final() {
        let state = mission_state_label(&snapshot.state);
        out.push(MissionAlert {
            // Sans identifiant durable : la révision distingue la fin d'une mission de la suivante.
            episode: episode(task_id, AlertKind::Finished, snapshot.event_seq, &format!("{revision}#final")),
            kind: AlertKind::Finished,
            task_id: task_id.into(),
            node: None,
            text: tr_format!("Mission finished: {state}.", "Mission finie : {state}."),
        });
    }
    out
}

/// Ce qui est à remettre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub alert: MissionAlert,
    pub route: AlertRoute,
}

/// La mémoire des épisodes signalés. Jamais vidée par une reconnexion.
#[derive(Debug, Default)]
pub struct MissionAlerts {
    seen: HashSet<String>,
}

impl MissionAlerts {
    /// Les alertes de l'instantané jamais remises, marquées remises. Un même épisode ne sort
    /// qu'une fois, au premier plan comme en arrière-plan.
    pub fn take(&mut self, task_id: &str, snapshot: &MissionSnapshot, route: AlertRoute) -> Vec<Delivery> {
        alerts_of(task_id, snapshot)
            .into_iter()
            .filter(|a| self.seen.insert(a.episode.clone()))
            .map(|alert| Delivery { alert, route })
            .collect()
    }

    pub fn seen(&self, episode: &str) -> bool {
        self.seen.contains(episode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::missions::operator::decode_snapshot;
    use serde_json::json;

    fn snap(state: &str, node_state: &str, seq: Option<i64>) -> MissionSnapshot {
        decode_snapshot(json!({
            "cursor": 9, "revision": 2, "state": state, "eventSeq": 99,
            "nodes": [{"id":"a","title":"Schéma","state":node_state,"attempt":1,"eventSeq":seq}]
        }))
        .unwrap()
        .unwrap()
    }

    #[test]
    fn un_episode_une_alerte_premier_plan_puis_arriere_plan() {
        let mut alerts = MissionAlerts::default();
        let s = snap("running", "question", Some(7));
        let first = alerts.take("desk-1", &s, AlertRoute::Foreground);
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].alert.episode.as_str(), first[0].route), ("desk-1#7", AlertRoute::Foreground));
        assert!(alerts.take("desk-1", &s, AlertRoute::Background).is_empty(), "même épisode : aucune deuxième alerte");
        // Une autre attente du même nœud : un nouvel épisode.
        let next = alerts.take("desk-1", &snap("running", "held", Some(12)), AlertRoute::Background);
        assert_eq!(next[0].route, AlertRoute::Background);
        assert!(alerts.seen("desk-1#12"));
    }

    #[test]
    fn sans_identifiant_durable_la_cle_reste_stable() {
        let mut alerts = MissionAlerts::default();
        assert_eq!(alerts.take("desk-1", &snap("running", "permission", None), AlertRoute::Foreground).len(), 1);
        assert!(alerts.take("desk-1", &snap("running", "permission", None), AlertRoute::Foreground).is_empty());
        let done = alerts.take("desk-1", &snap("completed", "delivered", None), AlertRoute::Foreground);
        assert_eq!(done.iter().map(|d| d.alert.kind).collect::<Vec<_>>(), [AlertKind::Finished]);
        assert!(alerts.take("desk-1", &snap("completed", "delivered", None), AlertRoute::Background).is_empty());
    }

    /// Vue du Kernel 0.6.x : proposition rattachée à `proposalSeq`, retenue de la mission
    /// entière, puis fin ; chaque épisode une fois, même relu en arrière-plan.
    #[test]
    fn kernel_proposition_retenue_et_fin_une_fois_chacune() {
        let view = |state: &str, reason: Option<&str>| {
            decode_snapshot(json!({
                "revision": "r1", "state": state, "reason": reason, "proposalSeq": 4,
                "plan": { "tasks": [{"id":"a","title":"Schéma","prompt":"p","done_when":"ok"}] }
            }))
            .unwrap()
            .unwrap()
        };
        let mut alerts = MissionAlerts::default();
        let first = alerts.take("desk-1", &view("awaiting_approval", None), AlertRoute::Foreground);
        assert_eq!((first.len(), first[0].alert.kind, first[0].alert.episode.as_str()), (1, AlertKind::Revision, "desk-1#4"));
        let held = alerts.take("desk-1", &view("held", Some("No engine")), AlertRoute::Foreground);
        assert_eq!(held.iter().map(|d| d.alert.kind).collect::<Vec<_>>(), [AlertKind::Hold]);
        assert!(alerts.take("desk-1", &view("held", Some("No engine")), AlertRoute::Background).is_empty());
        let done = alerts.take("desk-1", &view("cancelled", None), AlertRoute::Background);
        assert_eq!(done.iter().map(|d| (d.alert.kind, d.route)).collect::<Vec<_>>(), [(AlertKind::Finished, AlertRoute::Background)]);
        assert!(alerts.take("desk-1", &view("cancelled", None), AlertRoute::Foreground).is_empty());
    }
}
