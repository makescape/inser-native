//! Parent Codex de MIXED_TEST et MIXED_THREE_TEST : un seul `delegate` vers des moteurs
//! distincts, puis une réponse finale tirée du seul retour du Kernel. Les rapports des
//! enfants ne sont jamais recopiés : seuls leur position, titre, moteur et issue le sont.

use serde_json::{Value, json};

/// Modèle explicite et fictif de Synthèse : aucun service ne le reçoit.
pub const SYNTH_MODEL: &str = "claude-fixture-test";
/// Préfixe des appels de ce double, distinct de `c`, `d`, `worker` et `admission-`.
const CALL_PREFIX: &str = "mixed-";
/// Ce que `stopped_report` du Kernel ajoute à un enfant arrêté avant son rapport.
const STOPPED_MARK: &str = "[Stopped before its report";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scenario {
    Mixed,
    MixedThree,
}

/// Un `AgentSpec` à moteur nu (`engine`), jamais un agent déclaré.
struct Child {
    engine: &'static str,
    title: &'static str,
    prompt: &'static str,
    model: Option<&'static str>,
}

const LECTURE: Child = Child { engine: "codex", title: "Lecture", prompt: "WAIT_TEST A", model: None };
const SYNTHESE: Child = Child { engine: "claude", title: "Synthèse", prompt: "SYNTH_TEST B", model: Some(SYNTH_MODEL) };
/// Homonyme de Synthèse sur le même moteur, au modèle par défaut.
const SYNTHESE_BIS: Child = Child { engine: "claude", title: "Synthèse", prompt: "SYNTH_TEST C", model: None };

impl Scenario {
    pub fn of(prompt: &str) -> Option<Self> {
        if prompt.contains("MIXED_THREE_TEST") {
            Some(Self::MixedThree)
        } else if prompt.contains("MIXED_TEST") {
            Some(Self::Mixed)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Mixed => "MIXED_TEST",
            Self::MixedThree => "MIXED_THREE_TEST",
        }
    }

    fn children(self) -> &'static [Child] {
        match self {
            Self::Mixed => &[LECTURE, SYNTHESE],
            Self::MixedThree => &[LECTURE, SYNTHESE, SYNTHESE_BIS],
        }
    }
}

impl Child {
    fn spec(&self) -> Value {
        let mut spec = json!({"engine": self.engine, "title": self.title, "prompt": self.prompt});
        if let Some(model) = self.model {
            spec["model"] = json!(model);
        }
        spec
    }

    fn label(&self) -> String {
        match self.model {
            Some(model) => format!("{} ({}, model {model})", self.title, self.engine),
            None => format!("{} ({})", self.title, self.engine),
        }
    }
}

struct Pending {
    call: String,
    turn: String,
    scenario: Scenario,
}

/// Au plus une délégation en attente, liée à son tour.
#[derive(Default)]
pub struct Parent {
    pending: Option<Pending>,
}

impl Parent {
    /// L'appel `delegate` du tour, si la consigne est un de ces scénarios.
    pub fn start(&mut self, prompt: &str, thread: &str, turn: &str) -> Option<Value> {
        let scenario = Scenario::of(prompt)?;
        let call = format!("{CALL_PREFIX}{turn}");
        let agents: Vec<Value> = scenario.children().iter().map(Child::spec).collect();
        let params = json!({
            "threadId": thread, "turnId": turn, "callId": call, "tool": "delegate",
            "arguments": {"agents": agents}
        });
        self.pending = Some(Pending { call: call.clone(), turn: turn.to_owned(), scenario });
        Some(json!({"id": call, "method": "item/tool/call", "params": params}))
    }

    /// Une réponse destinée à ce double, quel que soit son tour.
    pub fn owns(id: &Value) -> bool {
        id.as_str().is_some_and(|s| s.starts_with(CALL_PREFIX))
    }

    /// Message final et fin du tour, une seule fois, pour l'appel en attente de ce tour.
    /// Une réponse périmée, rejouée ou d'un autre appel ne produit rien.
    pub fn reply(&mut self, response: &Value, thread: &str, turn: &str) -> Vec<Value> {
        let id = response["id"].as_str().unwrap_or_default();
        let Some(pending) = self.pending.take_if(|p| p.call == id && p.turn == turn) else {
            return Vec::new();
        };
        let text = summary(pending.scenario, response);
        let item = json!({"type": "agentMessage", "id": format!("msg-{turn}"), "text": text});
        vec![
            json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "item": item}}),
            json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "status": "completed", "items": []}}}),
        ]
    }

    /// Le tour du parent est interrompu : une réponse tardive ne le termine plus.
    pub fn cancel(&mut self) {
        self.pending = None;
    }
}

/// Issue d'un enfant lue dans sa section du retour, à sa position.
#[derive(Debug, PartialEq)]
enum Outcome {
    Completed,
    Failed,
    Stopped,
    Unverified,
    Missing,
}

impl Outcome {
    fn says(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Unverified => "unverified",
            Self::Missing => "no report received",
        }
    }
}

struct Section<'a> {
    label: &'a str,
    title: &'a str,
    state: &'a str,
    body: String,
}

fn summary(scenario: Scenario, response: &Value) -> String {
    let name = scenario.name();
    if let Some(error) = response.get("error") {
        let code = error["code"].as_i64().map_or_else(|| "without code".to_owned(), |c| c.to_string());
        return format!("{name} refused: the Kernel answered delegate with protocol error {code}; no sub-agent outcome is reported.");
    }
    let result = &response["result"];
    let mut texts = Vec::new();
    strings(result, &mut texts);
    let text = texts.join("\n");
    let sections = sections(&text);
    if sections.is_empty() {
        let refused = result["success"] == json!(false) || text.trim_start().starts_with("status: error");
        return match refused {
            true => format!("{name} refused: delegate was refused before any sub-agent started."),
            false => format!("{name} unverified: the delegate reply holds no sub-agent report."),
        };
    }
    let children = scenario.children();
    let mut engines: Vec<&str> = Vec::new();
    for child in children {
        if !engines.contains(&child.engine) {
            engines.push(child.engine);
        }
    }
    let mut said = format!(
        "{name} complete: {} sub-agents on {} distinct engines ({}).",
        children.len(),
        engines.len(),
        engines.join(", ")
    );
    for (index, child) in children.iter().enumerate() {
        let outcome = match sections.get(index) {
            None => Outcome::Missing,
            Some(s) if s.label != child.engine || s.title != child.title => Outcome::Unverified,
            Some(s) if s.state == "report" => Outcome::Completed,
            Some(s) if s.state == "FAILED" && s.body.contains(STOPPED_MARK) => Outcome::Stopped,
            Some(s) if s.state == "FAILED" => Outcome::Failed,
            Some(_) => Outcome::Unverified,
        };
        said += &format!(" {}. {}: {}.", index + 1, child.label(), outcome.says());
    }
    if sections.len() > children.len() {
        said += &format!(" {} unexpected report(s) ignored.", sections.len() - children.len());
    }
    said
}

/// Toutes les chaînes d'une valeur, dans l'ordre : le texte rendu par le Kernel.
fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// Les sections `=== label · title (state) ===` de `delegate`, dans l'ordre des enfants.
fn sections(text: &str) -> Vec<Section<'_>> {
    let mut found: Vec<Section<'_>> = Vec::new();
    for line in text.lines() {
        let header = line
            .strip_prefix("=== ")
            .and_then(|l| l.strip_suffix(" ==="))
            .and_then(|l| l.split_once(" · "))
            .and_then(|(label, rest)| {
                let (title, state) = rest.rsplit_once(" (")?;
                Some((label, title, state.strip_suffix(')')?))
            });
        match header {
            Some((label, title, state)) => found.push(Section { label, title, state, body: String::new() }),
            None => {
                if let Some(section) = found.last_mut() {
                    section.body.push_str(line);
                    section.body.push('\n');
                }
            }
        }
    }
    found
}
