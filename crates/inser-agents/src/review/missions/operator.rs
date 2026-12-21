//! Les appels d'opérateur d'une mission (DEV-INS-8, AC-1.9, AC-5.2 à AC-5.8) : lire
//! l'instantané versionné (`harness_mission_state {taskId}`) et décider
//! (`harness_mission_decide {taskId, decision}`), sur la révision affichée.
//!
//! Contrat tenu côté client :
//! - Les deux méthodes ne sont appelées que si l'inventaire du lien en service les annonce
//!   ([`mission_methods_announced`]). Le protocole RPC ne prouve rien (RPC 2 ou 4), Bash non plus.
//! - L'annonce ne vaut pas activation : le drapeau `missions` est coupé par défaut. Seul un
//!   instantané lu prouve la capacité ; un refus garde l'onglet historique.
//! - Une décision n'envoie que `operator`, `idempotencyKey`, `revision` et les champs de
//!   l'action telle que l'instantané l'a permise ([`PermittedAction`]), recopiés sans ajout.
//!   Une action de nœud sans cible fournie par le harness n'est pas envoyable.
//! - La lecture est tolérante (champs inconnus ignorés) ; un instantané illisible n'active rien.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;

use futures::FutureExt as _;
use serde::Deserialize;
use serde::de::{self, Deserializer};
use serde_json::{Map, Value, json};

use crate::harness::{HarnessClient, HarnessFuture};
use crate::store::AgentsStore;
use crate::thread::mission::revision::NodeDef;

/// Lecture de l'instantané d'une mission.
pub const MISSION_STATE: &str = "harness_mission_state";
/// Décision d'opérateur sur une révision ou une tentative.
pub const MISSION_DECIDE: &str = "harness_mission_decide";
/// L'identité d'opérateur envoyée par inser (jamais le nom ni l'adresse de l'utilisateur).
pub const OPERATOR: &str = "inser";
/// Les clés qu'inser pose lui-même dans `decision` ; une action permise ne peut pas les porter.
pub const OWN_KEYS: [&str; 3] = ["operator", "idempotencyKey", "revision"];

/// Ce que le client sait faire (AC-5.2), à annoncer par la connexion (raccord hors périmètre).
pub const CLIENT_MISSION_FEATURES: [&str; 2] = ["missionRevisionApproval", "missionSnapshot"];

/// Les deux méthodes sont dans l'inventaire du lien en service, hors Bash.
pub fn mission_methods_announced(store: &AgentsStore) -> bool {
    !store.is_bash() && store.harness_announces(MISSION_STATE) && store.harness_announces(MISSION_DECIDE)
}

/// Une action permise par l'instantané : son nom et les champs exacts que le harness a donnés.
#[derive(Debug, Clone, PartialEq)]
pub struct PermittedAction {
    pub action: String,
    /// L'objet complet tel que reçu (`action` compris) ; vide si le harness n'a donné que le nom.
    pub fields: Map<String, Value>,
}

impl PermittedAction {
    pub fn named(action: &str) -> Self {
        Self { action: action.into(), fields: Map::new() }
    }

    /// Le harness a fourni la cible (un objet), pas seulement un nom.
    pub fn targeted(&self) -> bool {
        !self.fields.is_empty()
    }

    /// Les champs à recopier dans `decision`.
    fn decision_fields(&self) -> Map<String, Value> {
        if self.fields.is_empty() {
            let mut m = Map::new();
            m.insert("action".into(), Value::String(self.action.clone()));
            m
        } else {
            self.fields.clone()
        }
    }
}

impl<'de> Deserialize<'de> for PermittedAction {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(action) if !action.is_empty() => Ok(Self { action, fields: Map::new() }),
            Value::Object(fields) => match fields.get("action").and_then(Value::as_str) {
                Some(action) if !action.is_empty() => Ok(Self { action: action.to_string(), fields }),
                _ => Err(de::Error::custom("action sans nom")),
            },
            _ => Err(de::Error::custom("action illisible")),
        }
    }
}

/// Un nœud de l'instantané (AC-5.4).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SnapshotNode {
    pub id: String,
    pub title: String,
    pub state: String,
    pub attempt: Option<u64>,
    pub attempts_counted: Option<u32>,
    pub max_attempts: Option<u32>,
    pub hold_reason: Option<String>,
    /// La session du travailleur de la tentative.
    pub session: Option<String>,
    pub worktree: Option<String>,
    pub question: Option<String>,
    /// Identifiant durable de l'événement qui a ouvert l'attente en cours (alertes, AC-5.9).
    pub event_seq: Option<i64>,
    pub actions: Vec<PermittedAction>,
    #[serde(flatten)]
    pub def: NodeDefFields,
}

/// Les champs de définition d'un nœud de l'instantané (hors `id` et `title`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NodeDefFields {
    pub prompt: String,
    pub done_when: Option<String>,
    pub after: Vec<String>,
    pub touches: Option<Vec<String>>,
    pub engine: Option<String>,
    pub model: Option<String>,
}

impl SnapshotNode {
    pub fn def(&self) -> NodeDef {
        NodeDef {
            id: self.id.clone(),
            title: self.title.clone(),
            prompt: self.def.prompt.clone(),
            done_when: self.def.done_when.clone(),
            after: self.def.after.clone(),
            touches: self.def.touches.clone(),
            engine: self.def.engine.clone(),
            model: self.def.model.clone(),
            max_attempts: self.max_attempts,
        }
    }
}

/// Une révision proposée, en attente d'approbation (AC-5.3).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedRevision {
    pub revision: Value,
    #[serde(default)]
    pub nodes: Vec<NodeDef>,
    #[serde(default)]
    pub settings: BTreeMap<String, Value>,
    /// Les nœuds que l'approbation invalide, selon le harness ; `None` s'il ne le dit pas.
    #[serde(default)]
    pub invalidates: Option<Vec<String>>,
    #[serde(default)]
    pub event_seq: Option<i64>,
    /// Approuver, refuser : ce que le harness permet sur cette révision.
    #[serde(default)]
    pub actions: Vec<PermittedAction>,
}

/// Ce que vise une décision : la mission, la révision proposée, ou un nœud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionScope {
    Mission,
    Proposal,
    Node(String),
}

/// L'instantané versionné d'une mission (AC-5.4). `revision` est renvoyée telle quelle.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionSnapshot {
    /// Le curseur du journal ; le Kernel 0.6.x n'en donne pas ([`super::kernel`]).
    #[serde(default)]
    pub cursor: Option<i64>,
    pub revision: Value,
    pub state: String,
    #[serde(default)]
    pub nodes: Vec<SnapshotNode>,
    #[serde(default)]
    pub actions: Vec<PermittedAction>,
    #[serde(default)]
    pub settings: BTreeMap<String, Value>,
    #[serde(default)]
    pub proposal: Option<ProposedRevision>,
    /// Identifiant durable de la fin de mission, une fois finale.
    #[serde(default)]
    pub event_seq: Option<i64>,
    /// La raison donnée par le harness (retenue, exécuteur indisponible…), telle quelle.
    #[serde(default)]
    pub reason: Option<String>,
    /// Les nœuds et réglages de la révision d'avant, quand la proposition est la révision
    /// courante (première révision du Kernel) ; sinon l'avant est la révision courante.
    #[serde(skip)]
    pub previous_nodes: Option<Vec<SnapshotNode>>,
    #[serde(skip)]
    pub previous_settings: Option<BTreeMap<String, Value>>,
    /// Les actions de la mission sont déduites par inser des règles du Kernel, non listées par
    /// le harness ([`super::kernel::mission_actions`]).
    #[serde(skip)]
    pub derived: bool,
}

impl MissionSnapshot {
    /// Un état final est acquis (spec-socle, état de la mission ; états clos du Kernel 0.6.x).
    pub fn is_final(&self) -> bool {
        matches!(
            self.state.as_str(),
            "completed" | "partial" | "failed" | "cancelled" | "verified" | "applied" | "rejected" | "deadline" | "authority_changed"
                | "unattended_failed" | "abandoned"
        )
    }

    /// Ce à quoi la révision proposée se compare.
    pub fn nodes_before(&self) -> &[SnapshotNode] {
        self.previous_nodes.as_deref().unwrap_or(&self.nodes)
    }

    pub fn settings_before(&self) -> &BTreeMap<String, Value> {
        self.previous_settings.as_ref().unwrap_or(&self.settings)
    }

    /// La proposition est la révision courante elle-même (rien n'est encore approuvé).
    pub fn proposal_is_current(&self) -> bool {
        self.proposal.as_ref().is_some_and(|p| p.revision == self.revision)
    }

    /// Les actions permises sur `scope` ; `None` si la cible n'existe pas dans l'instantané.
    pub fn actions_of(&self, scope: &DecisionScope) -> Option<&[PermittedAction]> {
        match scope {
            DecisionScope::Mission => Some(&self.actions),
            DecisionScope::Proposal => self.proposal.as_ref().map(|p| p.actions.as_slice()),
            DecisionScope::Node(id) => self.nodes.iter().find(|n| &n.id == id).map(|n| n.actions.as_slice()),
        }
    }

    /// L'action exacte est permise sur `scope`.
    pub fn permitted(&self, scope: &DecisionScope, action: &PermittedAction) -> bool {
        self.actions_of(scope).is_some_and(|list| list.contains(action))
    }

    /// La révision visée : la proposée pour l'approuver ou la refuser, sinon la courante.
    pub fn target_revision(&self, scope: &DecisionScope) -> Option<&Value> {
        match scope {
            DecisionScope::Proposal => self.proposal.as_ref().map(|p| &p.revision),
            _ => Some(&self.revision),
        }
    }
}

/// La réponse de `harness_mission_state` : `null` quand ce coordinateur n'a pas de mission.
/// Deux formes : l'instantané listé (curseur, nœuds, actions) et la vue projetée du Kernel
/// 0.6.x ([`super::kernel`]). Ni curseur ni plan, ou pas de révision : illisible.
pub fn decode_snapshot(value: Value) -> Result<Option<MissionSnapshot>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let unreadable = |e: String| tr_format!("Could not read the mission snapshot: {e}", "Instantané de mission illisible : {e}");
    if super::kernel::is_kernel_view(&value) {
        return super::kernel::snapshot(&value).map(Some).map_err(unreadable);
    }
    if !value.get("cursor").is_some_and(Value::is_i64) {
        return Err(unreadable("missing field `cursor`".into()));
    }
    serde_json::from_value(value).map(Some).map_err(|e| unreadable(e.to_string()))
}

/// La réponse à une question : l'action `answer` du Kernel porte le texte dans `answer`.
pub const ANSWER: &str = "answer";
/// La longueur maximale d'une réponse admise par le Kernel (`check_mission_answer`).
pub const MAX_ANSWER: usize = 2048;

/// Une décision prête à partir : la mission visée, la révision affichée, l'action permise.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub task_id: String,
    pub revision: Value,
    pub idempotency_key: String,
    pub action: PermittedAction,
    /// Le texte saisi pour l'action `answer`, et seulement pour elle.
    pub answer: Option<String>,
}

/// Les paramètres exacts de `harness_mission_decide` ; `Err` si l'action porterait une clé
/// qu'inser pose lui-même, ou si la réponse manque, est vide ou trop longue (rien n'est alors envoyé).
pub fn decide_params(d: &Decision) -> Result<Value, String> {
    let fields = d.action.decision_fields();
    if let Some(key) = OWN_KEYS.iter().chain([&ANSWER]).find(|k| fields.contains_key(**k)) {
        return Err(tr_format!(
            "The permitted action carries “{key}”, which Inser sets itself. Nothing was sent.",
            "L’action permise porte « {key} », qu’Inser pose lui-même : rien n’a été envoyé."
        ));
    }
    let answer = match (d.action.action == ANSWER, d.answer.as_deref().map(str::trim)) {
        (true, Some(text)) if !text.is_empty() && text.len() <= MAX_ANSWER => Some(text.to_string()),
        (true, _) => return Err(answer_invalid_text().into()),
        (false, None) => None,
        (false, Some(_)) => return Err(answer_invalid_text().into()),
    };
    let mut decision = Map::new();
    decision.insert("operator".into(), Value::String(OPERATOR.into()));
    decision.insert("idempotencyKey".into(), Value::String(d.idempotency_key.clone()));
    decision.insert("revision".into(), d.revision.clone());
    decision.extend(fields);
    if let Some(text) = answer {
        decision.insert(ANSWER.into(), Value::String(text));
    }
    Ok(json!({ "taskId": d.task_id, "decision": decision }))
}

/// Une réponse vide ou trop longue : rien n'est envoyé.
pub fn answer_invalid_text() -> &'static str {
    tr(
        "Write an answer of at most 2048 characters. Nothing was sent.",
        "Écris une réponse de 2048 caractères au plus : rien n’a été envoyé.",
    )
}

/// Une clé d'idempotence neuve : aléatoire, sans donnée de l'utilisateur.
pub fn fresh_key() -> String {
    format!("inser-{:032x}", rand::random::<u128>())
}

/// Ce qui identifie une même décision, pour reprendre sa clé après une réponse perdue.
pub fn decision_fingerprint(task_id: &str, revision: &Value, action: &PermittedAction, answer: Option<&str>) -> String {
    format!("{task_id}\u{0}{revision}\u{0}{}\u{0}{}\u{0}{answer:?}", action.action, Value::Object(action.fields.clone()))
}

/// Client typé propre à ce module, sur l'appel brut du transport.
#[derive(Clone)]
pub struct MissionRpc(pub HarnessClient);

impl MissionRpc {
    pub fn state(&self, task_id: &str) -> HarnessFuture<Option<MissionSnapshot>> {
        self.0.call(MISSION_STATE, json!({ "taskId": task_id })).map(|r| r.and_then(decode_snapshot)).boxed()
    }

    /// La réponse n'est pas interprétée au-delà du succès : l'instantané relu fait foi.
    pub fn decide(&self, decision: &Decision) -> HarnessFuture<Value> {
        match decide_params(decision) {
            Ok(params) => self.0.call(MISSION_DECIDE, params),
            Err(e) => futures::future::ready(Err(e)).boxed(),
        }
    }
}

/// Un refus du harness, tel quel, dans sa phrase localisée (AC-5.8).
pub fn refusal_text(raw: &str) -> String {
    tr_format!("The harness refused: {raw}", "Le harness a refusé : {raw}")
}

/// Rien n'est envoyé : la vue montrée n'est plus celle du harness.
pub fn stale_view_text() -> &'static str {
    tr(
        "This view is out of date. Nothing was sent. The mission is being read again.",
        "Cette vue n’est plus à jour : rien n’a été envoyé. La mission est relue.",
    )
}

/// La réponse s'est perdue : l'action reste inactive jusqu'à la relecture.
pub fn uncertain_text() -> &'static str {
    tr(
        "The answer was lost. The decision may have been applied. Actions stay off until the mission is read again.",
        "La réponse s’est perdue : la décision a peut-être été appliquée. Les actions restent inactives jusqu’à la relecture de la mission.",
    )
}

/// Les méthodes de mission ne sont pas annoncées : rien n'est envoyé.
pub fn unavailable_text() -> &'static str {
    tr(
        "This harness does not offer mission decisions. Nothing was sent.",
        "Ce harness n’offre pas les décisions de mission : rien n’a été envoyé.",
    )
}

/// Le harness a fourni le nom de l'action sans sa cible.
pub fn untargeted_text() -> &'static str {
    tr(
        "The harness listed this action without its target. Nothing can be sent.",
        "Le harness annonce cette action sans sa cible : rien ne peut être envoyé.",
    )
}

/// Libellé d'une action connue ; une action inconnue garde son nom.
pub fn action_label(action: &str) -> String {
    match action {
        "approve" => tr("Approve", "Approuver").into(),
        "reject" => tr("Reject", "Refuser").into(),
        "pause" => tr("Pause", "Mettre en pause").into(),
        "resume" => tr("Resume", "Reprendre").into(),
        "stop" => tr("Stop", "Arrêter").into(),
        "cancel" => tr("Cancel mission", "Annuler la mission").into(),
        "retry" => tr("Retry", "Relancer").into(),
        "force_stop" => tr("Force stop", "Forcer l’arrêt").into(),
        "abandon" => tr("Abandon node", "Abandonner le nœud").into(),
        "cancel_node" => tr("Cancel node", "Annuler le nœud").into(),
        "refreeze" => tr("Try again", "Réessayer").into(),
        "approve_revised" => tr("Approve revised instructions", "Approuver la consigne révisée").into(),
        "answer" => tr("Send answer", "Envoyer la réponse").into(),
        other => other.to_string(),
    }
}

/// Libellé d'un état de mission.
pub fn mission_state_label(state: &str) -> String {
    match state {
        "proposed" | "awaiting_approval" => tr("Awaiting approval", "En attente d’approbation").into(),
        "running" => tr("Running", "En cours").into(),
        "paused" => tr("Paused", "En pause").into(),
        "held" => tr("On hold", "Retenue").into(),
        "completed" => tr("Completed", "Terminée").into(),
        "partial" => tr("Partial", "Partielle").into(),
        "failed" => tr("Failed", "Échouée").into(),
        "cancelled" => tr("Cancelled", "Annulée").into(),
        "stopping" => tr("Stopping", "Arrêt en cours").into(),
        "stopped" => tr("Stopped", "Arrêtée").into(),
        "cancelling" => tr("Cancelling", "Annulation en cours").into(),
        "budget_held" => tr("Held by budget", "Retenue par le budget").into(),
        "replanning" => tr("Applying the revision", "Révision en cours d’application").into(),
        "executor_unavailable" => tr("Executor unavailable", "Exécuteur indisponible").into(),
        "verified" => tr("Verified", "Vérifiée").into(),
        "applying" => tr("Applying to project", "Application au projet").into(),
        "applied" => tr("Applied", "Appliquée").into(),
        "application_uncertain" => tr("Application unconfirmed", "Application non confirmée").into(),
        "rejected" => tr("Rejected", "Refusée").into(),
        "deadline" => tr("Deadline passed", "Échéance dépassée").into(),
        "authority_changed" => tr("Authority changed", "Autorité changée").into(),
        "unattended_failed" => tr("Unattended run failed", "Échec sans surveillance").into(),
        "abandoned" => tr("Abandoned", "Abandonnée").into(),
        other => other.to_string(),
    }
}

/// Libellé d'un état de nœud.
pub fn node_state_label(state: &str) -> String {
    match state {
        "pending" => tr("Pending", "En attente").into(),
        "launched" | "running" => tr("Running", "Lancé").into(),
        "question" | "asking" => tr("Has a question", "En question").into(),
        "permission" => tr("Awaiting permission", "Attend une autorisation").into(),
        "held" => tr("On hold", "Retenu").into(),
        "delivered" => tr("Delivered", "Rendu").into(),
        "cancelled" => tr("Cancelled", "Annulé").into(),
        other => other.to_string(),
    }
}

/// Libellé d'une raison de retenue (tableau des retenues) ; une raison inconnue reste telle quelle.
pub fn hold_reason_label(reason: &str) -> String {
    match reason {
        "failed_declared" => tr("Failure declared", "Échec déclaré").into(),
        "too_many_questions" => tr("Too many questions", "Trop de questions").into(),
        "budget_exhausted" => tr("Budget exhausted", "Budget épuisé").into(),
        "attempts_exhausted" => tr("Attempts exhausted", "Tentatives épuisées").into(),
        "sessions_exhausted" => tr("Sessions exhausted", "Sessions épuisées").into(),
        "out_of_scope" => tr("Out of scope", "Hors périmètre").into(),
        "freeze_failed" => tr("Freeze failed", "Gel impossible").into(),
        "unverifiable_stop" => tr("Stop not verifiable", "Arrêt invérifiable").into(),
        other => other.to_string(),
    }
}

/// « tentative n · c/m comptées ».
pub fn attempts_text(node: &SnapshotNode) -> Option<String> {
    let attempt = node.attempt.map(|n| tr_format!("attempt {n}", "tentative {n}"));
    let counted = match (node.attempts_counted, node.max_attempts) {
        (Some(c), Some(m)) => Some(tr_format!("{c}/{m} counted", "{c}/{m} comptées")),
        _ => None,
    };
    match (attempt, counted) {
        (Some(a), Some(c)) => Some(format!("{a} · {c}")),
        (a, c) => a.or(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Value {
        json!({
            "cursor": 42, "revision": {"n": 3, "digest": "abc"}, "state": "running", "futur": 1,
            "actions": ["pause", {"action":"cancel"}],
            "nodes": [{
                "id":"tests","title":"Tests","state":"held","attempt":4,"attemptsCounted":2,"maxAttempts":2,
                "holdReason":"attempts_exhausted","session":"desk-1-w2","worktree":"/tmp/w2","eventSeq":40,
                "actions":[{"action":"retry","attempt":4},"cancel_node"], "prompt":"Couvre", "after":["schema"]
            }]
        })
    }

    #[test]
    fn instantane_lu_avec_tolerance_et_null_sans_mission() {
        let s = decode_snapshot(snapshot()).unwrap().unwrap();
        assert_eq!((s.cursor, s.state.as_str()), (Some(42), "running"));
        assert!(!s.derived && s.reason.is_none());
        let n = &s.nodes[0];
        assert_eq!((n.attempt, n.attempts_counted, n.max_attempts), (Some(4), Some(2), Some(2)));
        assert_eq!(n.def.after, ["schema"]);
        assert!(n.actions[0].targeted() && !n.actions[1].targeted());
        assert_eq!(attempts_text(n).as_deref(), Some("attempt 4 · 2/2 counted"));
        assert!(decode_snapshot(Value::Null).unwrap().is_none());
        assert!(decode_snapshot(json!({"state":"running"})).is_err(), "curseur et révision exigés");
        assert!(decode_snapshot(json!({"cursor":1,"revision":1,"state":"x","actions":[3]})).is_err());
    }

    #[test]
    fn decision_stricte_recopie_l_action_sans_cle_inventee() {
        let s = decode_snapshot(snapshot()).unwrap().unwrap();
        let retry = s.nodes[0].actions[0].clone();
        let node = DecisionScope::Node("tests".into());
        assert!(s.permitted(&node, &retry));
        assert!(!s.permitted(&DecisionScope::Mission, &retry));
        assert!(!s.permitted(&DecisionScope::Node("autre".into()), &retry));
        assert!(s.actions_of(&DecisionScope::Proposal).is_none() && s.target_revision(&DecisionScope::Proposal).is_none());
        assert_eq!(s.target_revision(&node), Some(&s.revision));
        let d = Decision { task_id: "desk-1".into(), revision: s.revision.clone(), idempotency_key: "k1".into(), action: retry, answer: None };
        assert_eq!(
            decide_params(&d).unwrap(),
            json!({"taskId":"desk-1","decision":{"operator":"inser","idempotencyKey":"k1","revision":{"n":3,"digest":"abc"},"action":"retry","attempt":4}})
        );
        let named = Decision { action: PermittedAction::named("pause"), ..d.clone() };
        let params = decide_params(&named).unwrap();
        let keys: Vec<&String> = params["decision"].as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 4, "{params}");
        let mut forged = Map::new();
        forged.insert("action".into(), json!("approve"));
        forged.insert("operator".into(), json!("modèle"));
        let bad = Decision { action: PermittedAction { action: "approve".into(), fields: forged }, ..d.clone() };
        assert!(decide_params(&bad).is_err());
        // Le texte d'une réponse ne vient que de la saisie, jamais de l'action permise.
        let mut carried = Map::new();
        carried.insert("action".into(), json!("answer"));
        carried.insert("answer".into(), json!("du modèle"));
        let carried = Decision { action: PermittedAction { action: "answer".into(), fields: carried }, answer: Some("oui".into()), ..d.clone() };
        assert!(decide_params(&carried).is_err());
    }

    #[test]
    fn reponse_a_une_question_seulement_par_l_action_answer() {
        let mut fields = Map::new();
        fields.insert("action".into(), json!("answer"));
        fields.insert("questionId".into(), json!("q1"));
        let answer = PermittedAction { action: "answer".into(), fields };
        let d = Decision { task_id: "desk-1".into(), revision: json!("r1"), idempotency_key: "k1".into(), action: answer, answer: Some("  Garde la colonne.  ".into()) };
        assert_eq!(
            decide_params(&d).unwrap(),
            json!({"taskId":"desk-1","decision":{"operator":"inser","idempotencyKey":"k1","revision":"r1","action":"answer","questionId":"q1","answer":"Garde la colonne."}})
        );
        for text in [None, Some("   ".to_string()), Some("x".repeat(MAX_ANSWER + 1))] {
            assert_eq!(decide_params(&Decision { answer: text, ..d.clone() }), Err(answer_invalid_text().into()));
        }
        let pause = Decision { action: PermittedAction::named("pause"), ..d.clone() };
        assert_eq!(decide_params(&pause), Err(answer_invalid_text().into()), "un texte hors réponse n'est jamais envoyé");
        assert_ne!(
            decision_fingerprint("t", &json!("r1"), &d.action, Some("a")),
            decision_fingerprint("t", &json!("r1"), &d.action, Some("b")),
            "une autre réponse est une autre décision"
        );
    }

    #[test]
    fn cle_neuve_et_empreinte_stable() {
        let (a, b) = (fresh_key(), fresh_key());
        assert_ne!(a, b);
        assert!(a.starts_with("inser-") && a.len() == 38);
        let p = PermittedAction::named("cancel");
        assert_eq!(decision_fingerprint("t", &json!(3), &p, None), decision_fingerprint("t", &json!(3), &p, None));
        assert_ne!(decision_fingerprint("t", &json!(3), &p, None), decision_fingerprint("t", &json!(4), &p, None));
    }

    #[test]
    fn refus_tel_quel_dans_une_phrase_localisee() {
        let raw = "stale revision: expected 4, got 3";
        assert!(refusal_text(raw).ends_with(raw));
    }
}
