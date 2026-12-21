//! La carte de confiance d'un projet (port de `thread/trust.ts`, AC-3.6) : une carte
//! `kind: "trust"` que le harness pose avant que le moteur ne démarre, quand le projet déclare des
//! serveurs MCP, des skills, des agents ou des systèmes d'orchestration (`project`,
//! `declarations`, `skipped`, `changed`, `new`). Lue ici pour `TrustDock`. Pur.

use inser_core::i18n::tr;

use std::collections::HashSet;

use serde_json::Value;

use crate::harness::{Declaration, DeclarationKind, SkippedDeclaration};

/// La demande d'une carte `trust`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustRequest {
    pub project: String,
    pub declarations: Vec<Declaration>,
    pub skipped: Vec<SkippedDeclaration>,
    /// Les déclarations ont changé depuis la dernière décision.
    pub changed: bool,
    /// Empreintes nouvelles ou modifiées depuis la décision.
    pub new: HashSet<String>,
}

impl TrustRequest {
    /// Nouvelle ou modifiée depuis la décision (seulement si `changed`).
    pub fn fresh(&self, d: &Declaration) -> bool {
        self.changed && self.new.contains(&d.sha256)
    }
}

const KINDS: [DeclarationKind; 4] = [DeclarationKind::Mcp, DeclarationKind::Skill, DeclarationKind::Agent, DeclarationKind::System];

fn title(kind: DeclarationKind) -> &'static str {
    match kind {
        DeclarationKind::Mcp => tr("MCP servers", "Serveurs MCP"),
        DeclarationKind::Skill => "Skills",
        DeclarationKind::Agent => "Agents",
        DeclarationKind::System => tr("Orchestration systems", "Systèmes d'orchestration"),
    }
}

fn declaration_of(v: &Value) -> Option<Declaration> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let kind: DeclarationKind = serde_json::from_value(v.get("kind")?.clone()).ok()?;
    Some(Declaration { kind, name: s("name")?, source: s("source")?, sha256: s("sha256")?, detail: s("detail").unwrap_or_default() })
}

/// La demande que porte l'entrée d'une carte `trust` ; `None` si elle est illisible.
pub fn trust_request(input: &Value) -> Option<TrustRequest> {
    let project = input.get("project")?.as_str()?.to_string();
    let declarations = input.get("declarations")?.as_array()?.iter().map(declaration_of).collect::<Option<Vec<_>>>()?;
    let skipped = input
        .get("skipped")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    Some(SkippedDeclaration { source: s.get("source")?.as_str()?.into(), reason: s.get("reason")?.as_str()?.into() })
                })
                .collect()
        })
        .unwrap_or_default();
    let changed = input.get("changed") == Some(&Value::Bool(true));
    let new = input
        .get("new")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    Some(TrustRequest { project, declarations, skipped, changed, new })
}

/// Les déclarations d'une sorte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustGroup {
    pub kind: DeclarationKind,
    pub title: &'static str,
    pub items: Vec<Declaration>,
}

/// Les déclarations par sorte, dans l'ordre MCP, skills, agents, systèmes ; les sortes vides sont omises.
pub fn trust_groups(request: &TrustRequest) -> Vec<TrustGroup> {
    KINDS
        .iter()
        .map(|&kind| TrustGroup { kind, title: title(kind), items: request.declarations.iter().filter(|d| d.kind == kind).cloned().collect() })
        .filter(|g| !g.items.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decl(kind: &str, name: &str, sha: String) -> Value {
        json!({"kind": kind, "name": name, "source": format!(".termorcharness/{name}"), "sha256": sha, "detail": format!("détail {name}")})
    }

    /// « trustRequest : lit l'entrée de la carte, groupe les déclarations, marque les nouvelles »
    #[test]
    fn lit_l_entree_de_la_carte() {
        let input = json!({
            "project": "C:\\src\\app",
            "declarations": [decl("skill", "revue", "b".repeat(64)), decl("mcp", "github", "a".repeat(64)), decl("mcp", "jira", "c".repeat(64))],
            "skipped": [{"source": "skills/gros/SKILL.md", "reason": "fichier trop gros"}],
            "changed": true,
            "new": ["c".repeat(64)],
        });
        let request = trust_request(&input).unwrap();
        assert_eq!(request.project, "C:\\src\\app");
        assert!(request.changed);
        let groups = trust_groups(&request);
        assert_eq!(
            groups.iter().map(|g| (g.title, g.items.iter().map(|d| d.name.as_str()).collect::<Vec<_>>())).collect::<Vec<_>>(),
            [("MCP servers", vec!["github", "jira"]), ("Skills", vec!["revue"])]
        );
        assert_eq!(groups[0].items.iter().map(|d| request.fresh(d)).collect::<Vec<_>>(), [false, true]);
        assert_eq!(request.skipped, [SkippedDeclaration { source: "skills/gros/SKILL.md".into(), reason: "fichier trop gros".into() }]);
        let mut unchanged = input.clone();
        unchanged["changed"] = json!(false);
        let r = trust_request(&unchanged).unwrap();
        assert!(!r.fresh(&r.declarations[2]));
    }

    /// « trustRequest : une entrée illisible ne donne rien (seul « Pas maintenant » reste) »
    #[test]
    fn entree_illisible() {
        assert!(trust_request(&Value::Null).is_none());
        assert!(trust_request(&json!({"project": 3})).is_none());
        assert!(trust_request(&json!({"project": "/p", "declarations": [{"kind": "mcp"}]})).is_none());
        let r = trust_request(&json!({"project": "/p", "declarations": []})).unwrap();
        assert_eq!((r.project.as_str(), r.skipped.len(), r.changed), ("/p", 0, false));
    }
}
