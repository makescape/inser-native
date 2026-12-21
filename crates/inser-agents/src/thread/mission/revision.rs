//! Une révision de mission proposée au coordinateur (DEV-INS-8, AC-5.3) : ses nœuds, ce qu'elle
//! invalide et ses différences avec la révision approuvée. Pur : l'instantané vient de
//! `harness_mission_state` (`review::missions::operator`). Rien ici n'est envoyé au harness.

use inser_core::i18n::tr;

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

/// La définition d'un nœud dans une révision : ce qui, changé, l'invalide (AC-1.4), plus son titre.
/// Lecture tolérante : un champ absent reste vide. Le Kernel 0.6.x garde `done_when` et
/// `max_attempts` en snake_case dans `plan.tasks` : les deux graphies sont lues.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NodeDef {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(alias = "done_when")]
    pub done_when: Option<String>,
    pub after: Vec<String>,
    /// Absente : rien de réservé ; vide : aucun delta permis (AC-3.5).
    pub touches: Option<Vec<String>>,
    pub engine: Option<String>,
    pub model: Option<String>,
    #[serde(alias = "max_attempts")]
    pub max_attempts: Option<u32>,
}

/// Ce qui change dans la définition d'un nœud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeField {
    Title,
    Prompt,
    DoneWhen,
    After,
    Touches,
    Engine,
    Model,
    MaxAttempts,
}

impl NodeField {
    pub fn label(self) -> &'static str {
        match self {
            NodeField::Title => tr("title", "titre"),
            NodeField::Prompt => tr("instructions", "consigne"),
            NodeField::DoneWhen => tr("done when", "critère de fin"),
            NodeField::After => tr("dependencies", "dépendances"),
            NodeField::Touches => tr("paths", "chemins"),
            NodeField::Engine => tr("engine", "moteur"),
            NodeField::Model => tr("model", "modèle"),
            NodeField::MaxAttempts => tr("attempt limit", "tentatives maximales"),
        }
    }
}

/// Une différence de nœud entre deux révisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeChange {
    Added(String),
    Removed(String),
    Changed { id: String, fields: Vec<NodeField> },
}

/// Une limite, l'échéance ou la note commune, avant et après.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChange {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Les nœuds ajoutés, retirés ou changés, dans l'ordre de la nouvelle révision puis des retraits.
pub fn node_changes(before: &[NodeDef], after: &[NodeDef]) -> Vec<NodeChange> {
    let mut out = Vec::new();
    for next in after {
        match before.iter().find(|n| n.id == next.id) {
            None => out.push(NodeChange::Added(next.id.clone())),
            Some(prev) => {
                let fields = changed_fields(prev, next);
                if !fields.is_empty() {
                    out.push(NodeChange::Changed { id: next.id.clone(), fields });
                }
            }
        }
    }
    out.extend(before.iter().filter(|p| !after.iter().any(|n| n.id == p.id)).map(|p| NodeChange::Removed(p.id.clone())));
    out
}

fn changed_fields(a: &NodeDef, b: &NodeDef) -> Vec<NodeField> {
    let mut fields = Vec::new();
    let mut check = |same: bool, field| {
        if !same {
            fields.push(field);
        }
    };
    check(a.title == b.title, NodeField::Title);
    check(a.prompt == b.prompt, NodeField::Prompt);
    check(a.done_when == b.done_when, NodeField::DoneWhen);
    check(a.after == b.after, NodeField::After);
    check(a.touches == b.touches, NodeField::Touches);
    check(a.engine == b.engine, NodeField::Engine);
    check(a.model == b.model, NodeField::Model);
    check(a.max_attempts == b.max_attempts, NodeField::MaxAttempts);
    fields
}

/// Une valeur JSON dite en clair : chaîne telle quelle, le reste en JSON compact.
pub fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Les limites, l'échéance et la note qui diffèrent. `None` : absent de la révision.
pub fn setting_changes(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> Vec<SettingChange> {
    let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|name| before.get(*name) != after.get(*name))
        .map(|name| SettingChange {
            name: name.clone(),
            before: before.get(name).map(plain),
            after: after.get(name).map(plain),
        })
        .collect()
}

/// Une ligne lisible d'une différence de nœud ; `title` donne le titre d'un identifiant.
pub fn node_change_text(change: &NodeChange, title: impl Fn(&str) -> String) -> String {
    match change {
        NodeChange::Added(id) => inser_core::tr_format!("Added: {}", "Ajouté : {}", title(id)),
        NodeChange::Removed(id) => inser_core::tr_format!("Removed: {}", "Retiré : {}", title(id)),
        NodeChange::Changed { id, fields } => {
            let list = fields.iter().map(|f| f.label()).collect::<Vec<_>>().join(", ");
            inser_core::tr_format!("Changed: {} ({list})", "Modifié : {} ({list})", title(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(id: &str, prompt: &str, after: &[&str]) -> NodeDef {
        NodeDef { id: id.into(), title: id.to_uppercase(), prompt: prompt.into(), after: after.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn differences_de_noeuds_ajout_retrait_changement() {
        let before = [def("a", "x", &[]), def("b", "y", &["a"]), def("c", "z", &[])];
        let mut b2 = def("b", "y2", &["a"]);
        b2.touches = Some(vec!["src/".into()]);
        let after = [def("a", "x", &[]), b2, def("d", "w", &["b"])];
        let changes = node_changes(&before, &after);
        assert_eq!(
            changes,
            [
                NodeChange::Changed { id: "b".into(), fields: vec![NodeField::Prompt, NodeField::Touches] },
                NodeChange::Added("d".into()),
                NodeChange::Removed("c".into()),
            ]
        );
        assert!(node_changes(&before, &before).is_empty());
        let text = node_change_text(&changes[0], |id| id.to_uppercase());
        assert!(text.contains('B') && text.contains(NodeField::Prompt.label()), "{text}");
    }

    #[test]
    fn limites_echeance_et_note() {
        let before = BTreeMap::from([("deadline".to_string(), json!("2026-12-20")), ("maxWorkers".to_string(), json!(3))]);
        let after = BTreeMap::from([("deadline".to_string(), json!("2026-12-18")), ("maxWorkers".to_string(), json!(3)), ("note".to_string(), json!("Sans réseau"))]);
        let changes = setting_changes(&before, &after);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0], SettingChange { name: "deadline".into(), before: Some("2026-12-20".into()), after: Some("2026-12-18".into()) });
        assert_eq!(changes[1].before, None);
        assert_eq!(plain(&json!(3)), "3");
    }

    #[test]
    fn lecture_tolerante_d_une_definition() {
        let node: NodeDef = serde_json::from_value(json!({"id":"a","doneWhen":"tests verts","maxAttempts":2,"inconnu":true})).unwrap();
        assert_eq!(node.done_when.as_deref(), Some("tests verts"));
        assert_eq!(node.max_attempts, Some(2));
        assert!(node.touches.is_none());
        // La graphie du Kernel 0.6.x (`plan.tasks`).
        let kernel: NodeDef = serde_json::from_value(json!({"id":"a","done_when":"tests verts","max_attempts":3,"checks":["unit"]})).unwrap();
        assert_eq!((kernel.done_when.as_deref(), kernel.max_attempts), (Some("tests verts"), Some(3)));
    }
}
