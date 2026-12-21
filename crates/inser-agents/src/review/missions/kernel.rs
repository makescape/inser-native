//! La vue projetée du Kernel de référence (orcharness 0.6.1 et 0.6.8,
//! `kernel/core/src/harness/mission.rs`, `Harness::mission_state` → `project`), lue comme un
//! [`MissionSnapshot`] (DEV-INS-8, AC-5.3, AC-5.4).
//!
//! Ce que la vue donne : `revision` (chaîne), `state`, `reason`, `plan.tasks` (avec `done_when`,
//! `max_attempts`, `touches`), les réglages du plan (échéance `deadlineSecs`, `budget`, `limits`,
//! `note`, `unattended`, `finalChecks`), `pendingRevision` (sa révision, son plan, `changes`,
//! `invalidatedNodes`, `proposalSeq`) et `changes` sur une première révision.
//!
//! Ce qu'elle ne donne pas : ni curseur du journal, ni liste d'actions permises, ni l'état par
//! nœud sous une forme connue du client (`execution` reste opaque). Les actions de la mission
//! sont donc déduites des règles de `decide_mission` du Kernel (l'état qui admet chaque
//! décision), marquées [`MissionSnapshot::derived`] ; le Kernel refuse toute décision que son
//! état n'admet pas, et ce refus s'affiche tel quel. Aucune action de nœud n'est déduite : la
//! tentative (`attemptId`) et la question (`questionId`) ne sont pas lisibles ici.

use std::collections::BTreeMap;

use serde_json::Value;

use super::operator::{MissionSnapshot, NodeDefFields, PermittedAction, ProposedRevision, SnapshotNode};
use crate::thread::mission::revision::NodeDef;

/// Les réglages du plan montrés et comparés (limites, échéance, note).
pub const SETTINGS: [&str; 6] = ["deadlineSecs", "budget", "limits", "note", "unattended", "finalChecks"];

/// Une vue du Kernel : sans curseur, avec un plan ou une révision en attente.
pub fn is_kernel_view(value: &Value) -> bool {
    value.get("cursor").is_none() && (value.get("plan").is_some() || value.get("pendingRevision").is_some())
}

fn defs(plan: &Value) -> Vec<NodeDef> {
    plan["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| serde_json::from_value::<NodeDef>(t.clone()).ok())
        .filter(|d| !d.id.is_empty())
        .collect()
}

fn settings(plan: &Value) -> BTreeMap<String, Value> {
    SETTINGS.iter().filter_map(|k| plan.get(*k).filter(|v| !v.is_null()).map(|v| (k.to_string(), v.clone()))).collect()
}

fn node(def: NodeDef) -> SnapshotNode {
    SnapshotNode {
        id: def.id,
        title: def.title,
        max_attempts: def.max_attempts,
        def: NodeDefFields { prompt: def.prompt, done_when: def.done_when, after: def.after, touches: def.touches, engine: def.engine, model: def.model },
        ..Default::default()
    }
}

/// Le plan d'avant, refait depuis `changes` du Kernel (chaque tâche et chaque champ qui
/// diffère y figure avec sa valeur d'avant) ; `None` sans `changes`.
fn previous_plan(after: &Value, changes: &Value) -> Option<Value> {
    let tasks = changes.get("tasks")?.as_object()?;
    let mut plan = after.clone();
    let mut list: Vec<Value> = after["tasks"].as_array().cloned().unwrap_or_default();
    for (id, change) in tasks {
        let position = list.iter().position(|t| t["id"].as_str() == Some(id.as_str()));
        match (position, &change["before"]) {
            (Some(i), Value::Null) => {
                list.remove(i);
            }
            (Some(i), before) => list[i] = before.clone(),
            (None, Value::Null) => {}
            (None, before) => list.push(before.clone()),
        }
    }
    plan["tasks"] = Value::Array(list);
    if let (Some(fields), Some(object)) = (changes.get("fields").and_then(Value::as_object), plan.as_object_mut()) {
        for (name, change) in fields {
            match &change["before"] {
                Value::Null => object.remove(name),
                before => object.insert(name.clone(), before.clone()),
            };
        }
    }
    Some(plan)
}

/// `invalidatedNodes` : des identifiants, ou des objets qui portent `id` ou `node`.
fn invalidated(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array()?;
    Some(
        list.iter()
            .filter_map(|v| v.as_str().or_else(|| v["id"].as_str()).or_else(|| v["node"].as_str()).map(str::to_string))
            .collect(),
    )
}

fn named(names: &[&str]) -> Vec<PermittedAction> {
    names.iter().map(|n| PermittedAction::named(n)).collect()
}

/// Les décisions de mission que l'état admet selon `decide_mission` du Kernel : `pause` sur
/// `running`, `resume` sur `paused` ou `stopped`, `stop` sur une exécution en cours ou en pause,
/// `cancel` sur une mission ouverte. Rien pendant un arrêt, une annulation ou une application.
pub fn mission_actions(state: &str) -> Vec<PermittedAction> {
    match state {
        "running" => named(&["pause", "stop", "cancel"]),
        "paused" => named(&["resume", "stop", "cancel"]),
        "stopped" => named(&["resume", "cancel"]),
        "awaiting_approval" | "held" | "budget_held" | "executor_unavailable" | "replanning" => named(&["cancel"]),
        _ => Vec::new(),
    }
}

fn proposal(view: &Value) -> Option<ProposedRevision> {
    let revision = view.get("revision").filter(|r| r.is_string())?.clone();
    Some(ProposedRevision {
        revision,
        nodes: defs(&view["plan"]),
        settings: settings(&view["plan"]),
        invalidates: invalidated(&view["invalidatedNodes"]),
        event_seq: view["proposalSeq"].as_i64(),
        actions: named(&["approve", "reject"]),
    })
}

/// La vue du Kernel lue comme un instantané. Sans `revision` (chaîne) ni `state` : illisible.
pub fn snapshot(view: &Value) -> Result<MissionSnapshot, String> {
    let revision = view.get("revision").filter(|r| r.is_string()).ok_or("missing field `revision`")?.clone();
    let state = view["state"].as_str().ok_or("missing field `state`")?.to_string();
    let plan = &view["plan"];
    let pending = &view["pendingRevision"];
    let mut snap = MissionSnapshot {
        cursor: None,
        revision,
        nodes: defs(plan).into_iter().map(node).collect(),
        actions: mission_actions(&state),
        settings: settings(plan),
        proposal: None,
        event_seq: None,
        reason: view["reason"].as_str().map(str::to_string),
        previous_nodes: None,
        previous_settings: None,
        derived: true,
        state,
    };
    if pending.is_object() {
        snap.proposal = proposal(pending);
    } else if snap.state == "awaiting_approval" {
        // Une première révision (ou une révision après une mission close) : elle est la
        // proposition ; l'avant vient de `changes`, sinon il n'y a rien avant elle.
        snap.proposal = proposal(view);
        let before = previous_plan(plan, &view["changes"]);
        snap.previous_nodes = Some(before.as_ref().map(|p| defs(p).into_iter().map(node).collect()).unwrap_or_default());
        snap.previous_settings = Some(before.as_ref().map(settings).unwrap_or_default());
    }
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_d_avant_refait_depuis_changes() {
        let after = json!({ "tasks": [{"id":"a","prompt":"2"}, {"id":"c"}], "deadlineSecs": 2, "note": "n" });
        let changes = json!({
            "tasks": { "a": {"before":{"id":"a","prompt":"1"},"after":{"id":"a","prompt":"2"}}, "b": {"before":{"id":"b"},"after":null}, "c": {"before":null,"after":{"id":"c"}} },
            "fields": { "deadlineSecs": {"before":1,"after":2}, "note": {"before":null,"after":"n"} }
        });
        let before = previous_plan(&after, &changes).unwrap();
        assert_eq!(before, json!({ "tasks": [{"id":"a","prompt":"1"}, {"id":"b"}], "deadlineSecs": 1 }));
        assert!(previous_plan(&after, &Value::Null).is_none());
    }

    #[test]
    fn actions_deduites_des_etats_du_kernel() {
        let names = |s: &str| mission_actions(s).into_iter().map(|a| a.action).collect::<Vec<_>>();
        assert_eq!(names("running"), ["pause", "stop", "cancel"]);
        assert_eq!(names("paused"), ["resume", "stop", "cancel"]);
        assert_eq!(names("held"), ["cancel"]);
        for closed in ["stopping", "cancelling", "applying", "application_uncertain", "verified", "applied", "cancelled", "rejected", "deadline"] {
            assert!(names(closed).is_empty(), "{closed}");
        }
        assert_eq!(invalidated(&json!(["a", {"id":"b"}, {"node":"c"}, 3])), Some(vec!["a".into(), "b".into(), "c".into()]));
    }
}
