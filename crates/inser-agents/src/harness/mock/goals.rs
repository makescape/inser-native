//! Les objectifs du harness simulé (port de `harness/mockGoals.ts`), d'après termorcharness 0.2.4 :
//! `GoalMessage::parse`, `control_goal_said` et les notices de la projection. Pur.
//!
//! Scénarios, d'après l'objectif : par défaut atteint en un tour ; « bloqu… » bloqué dès le
//! premier tour ; « pause », « longue », « plusieurs tours » : des relances ; « limite » : deux
//! relances au plus, puis un tour de bilan.

use std::sync::LazyLock;

use regex::Regex;

use crate::harness::contract::{GoalAction, GoalControl, GoalSet, GoalState, GoalStateLimits, GoalStatus, TaskCall};

/// Un message `/goal …` : un objectif (peut-être vide) ou une commande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalMessage {
    Set { objective: String },
    Control { action: GoalAction },
}

/// `None` pour tout message qui n'est pas `/goal …`.
pub fn goal_message(text: &str) -> Option<GoalMessage> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let word = rest.trim();
    Some(match word {
        "pause" => GoalMessage::Control { action: GoalAction::Pause },
        "resume" | "reprendre" => GoalMessage::Control { action: GoalAction::Resume },
        "clear" | "effacer" => GoalMessage::Control { action: GoalAction::Clear },
        _ => GoalMessage::Set { objective: word.to_string() },
    })
}

/// Le scénario simulé d'un objectif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalScenario {
    Done,
    Blocked,
    Long,
    Limit,
}

static BLOCKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)bloqu").expect("motif"));
static LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)limite").expect("motif"));
static LONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)pause|longue?|plusieurs tours").expect("motif"));

pub fn goal_scenario(objective: &str) -> GoalScenario {
    if BLOCKED.is_match(objective) {
        GoalScenario::Blocked
    } else if LIMIT.is_match(objective) {
        GoalScenario::Limit
    } else if LONG.is_match(objective) {
        GoalScenario::Long
    } else {
        GoalScenario::Done
    }
}

/// Défauts du harness : 40 relances, 4 heures, sans plafond de tokens.
pub const GOAL_CONTINUATIONS: u32 = 40;
pub const GOAL_SECONDS: u64 = 4 * 60 * 60;

/// Un état ouvert tient la tâche : aucun autre objectif ne se pose.
pub fn goal_open(status: GoalStatus) -> bool {
    matches!(status, GoalStatus::Active | GoalStatus::Paused | GoalStatus::Blocked | GoalStatus::BudgetLimited)
}

pub fn new_goal(id: &str, objective: &str, scenario: GoalScenario, now_ms: i64) -> GoalState {
    GoalState {
        id: id.into(),
        objective: objective.into(),
        checks: vec![],
        limits: GoalStateLimits {
            continuations: if scenario == GoalScenario::Limit { 2 } else { GOAL_CONTINUATIONS },
            seconds: GOAL_SECONDS,
            tokens: None,
        },
        status: GoalStatus::Active,
        reason: None,
        continuations: 0,
        created_ms: now_ms,
        elapsed_seconds: None,
        read_at: Default::default(),
        tokens_used: 0,
        cost_usd: None,
        cost_estimated: false,
        claim: None,
    }
}

fn status_word(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "actif",
        GoalStatus::Paused => "en pause",
        GoalStatus::Blocked => "bloqué",
        GoalStatus::BudgetLimited => "limite atteinte",
        GoalStatus::Completed => "atteint",
        GoalStatus::Error => "en erreur",
        GoalStatus::Cleared => "effacé",
    }
}

/// La notice d'un `goal.status`.
pub fn goal_status_text(status: GoalStatus, reason: Option<&str>) -> String {
    match reason {
        Some(r) if !r.is_empty() => format!("Objectif {} : {r}", status_word(status)),
        _ => format!("Objectif {}.", status_word(status)),
    }
}

/// La notice d'un `turn.started` qui porte un objectif.
pub fn goal_turn_text(n: u32, reason: &str) -> String {
    match reason {
        "started" => "Objectif : premier tour.".into(),
        "wrap_up" => format!("Objectif : relance {n}, limite atteinte, bilan demandé."),
        _ => format!("Objectif : relance {n}."),
    }
}

/// Ce que `control_goal_said` fait de l'objectif : son nouvel état et s'il a changé, ou le refus.
pub fn control_goal(goal: Option<&GoalState>, action: GoalAction, now_ms: i64) -> Result<(GoalState, bool), String> {
    let Some(goal) = goal.filter(|g| goal_open(g.status)) else {
        return Err("aucun objectif en cours".into());
    };
    match action {
        GoalAction::Pause => {
            if goal.status != GoalStatus::Active {
                return Ok((goal.clone(), false));
            }
            Ok((GoalState { status: GoalStatus::Paused, reason: Some("mis en pause".into()), ..goal.clone() }, true))
        }
        GoalAction::Resume => {
            let spent = goal.continuations >= goal.limits.continuations
                || now_ms - goal.created_ms >= goal.limits.seconds as i64 * 1000;
            if spent {
                return Err("limite de l’objectif atteinte : en créer un autre pour continuer".into());
            }
            Ok((GoalState { status: GoalStatus::Active, reason: None, ..goal.clone() }, true))
        }
        GoalAction::Clear => {
            Ok((GoalState { status: GoalStatus::Cleared, reason: Some("effacé".into()), ..goal.clone() }, true))
        }
    }
}

fn status_key(status: GoalStatus) -> String {
    serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// `harness_goal_set` : l'objectif défini avec ses contrôles et ses limites (défauts de l'hôte
/// pour celles qui manquent), ou le refus. Un objectif ouvert refuse le suivant.
pub fn define_goal(current: Option<&GoalState>, call: &GoalSet, id: &str, now_ms: i64) -> Result<GoalState, String> {
    let objective = call.objective.trim();
    if objective.is_empty() {
        return Err("objectif vide".into());
    }
    if call.limits.seconds == Some(0) || call.limits.tokens == Some(0) {
        return Err("paramètres invalides : limite nulle".into());
    }
    if let Some(open) = current.filter(|g| goal_open(g.status)) {
        return Err(format!("un objectif est déjà en cours ({}) : l’effacer d’abord", status_key(open.status)));
    }
    Ok(GoalState {
        id: id.into(),
        objective: objective.into(),
        checks: call.checks.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).map(String::from).collect(),
        limits: GoalStateLimits {
            continuations: call.limits.continuations.unwrap_or(GOAL_CONTINUATIONS),
            seconds: call.limits.seconds.unwrap_or(GOAL_SECONDS),
            tokens: call.limits.tokens,
        },
        status: GoalStatus::Active,
        reason: None,
        continuations: 0,
        created_ms: now_ms,
        elapsed_seconds: None,
        read_at: Default::default(),
        tokens_used: 0,
        cost_usd: None,
        cost_estimated: false,
        claim: None,
    })
}

/// Double hors ligne de l'hôte pour le contrat complet des objectifs (`harness_goal_set`,
/// `harness_goal_get`, `harness_goal_control`) et sa boucle de relances : à la fin de chaque
/// tour, des contrôles réussis closent l'objectif, sinon une relance part tant que la borne le
/// permet. Il compte les relances qu'il démarre (reprises comprises) et sait refuser, perdre
/// une réponse après l'effet, devenir illisible ou couper l'option.
#[derive(Debug, Default)]
pub struct GoalHost {
    goals: std::collections::BTreeMap<String, GoalState>,
    started: std::collections::BTreeMap<String, u32>,
    /// Les demandes déjà admises, par leur clé (`goalProtocol: 2`).
    keys: std::collections::BTreeSet<String>,
    seq: u32,
    /// L'horloge de l'hôte (ms) ; `None` : celle de la machine.
    pub now_ms: Option<i64>,
    /// `runtime.goal` coupé sur cet hôte.
    pub disabled: bool,
    /// La prochaine définition est refusée avec ce motif.
    pub refuse_next_set: Option<String>,
    /// La prochaine définition s'applique, puis sa réponse se perd.
    pub lose_next_set_reply: bool,
    /// `harness_goal_get` échoue (lien perdu).
    pub unreadable: bool,
}

/// Une réponse perdue après réception, comme un transport coupé.
pub const GOAL_REPLY_LOST: &str = "le harness simulé n'a pas répondu";
const GOAL_DISABLED: &str = "la boucle d’objectif est désactivée (runtime.goal)";

impl GoalHost {
    fn now(&self) -> i64 {
        self.now_ms.unwrap_or_else(crate::now_ms)
    }

    pub fn set(&mut self, call: &GoalSet) -> Result<GoalState, String> {
        if self.disabled {
            return Err(GOAL_DISABLED.into());
        }
        if let Some(reason) = self.refuse_next_set.take() {
            return Err(reason);
        }
        if call.idempotency_key.as_ref().is_some_and(|key| self.keys.contains(key)) {
            return self.goals.get(&call.task_id).cloned().ok_or_else(|| "goal: unreadable goal".into());
        }
        self.seq += 1;
        let goal = define_goal(self.goals.get(&call.task_id), call, &format!("g{}", self.seq), self.now())?;
        self.goals.insert(call.task_id.clone(), goal.clone());
        self.keys.extend(call.idempotency_key.clone());
        if std::mem::take(&mut self.lose_next_set_reply) {
            return Err(GOAL_REPLY_LOST.into());
        }
        Ok(goal)
    }

    pub fn get(&self, task_id: &str) -> Result<Option<GoalState>, String> {
        if self.unreadable {
            return Err(GOAL_REPLY_LOST.into());
        }
        Ok(self.goals.get(task_id).cloned())
    }

    pub fn control(&mut self, call: &GoalControl) -> Result<GoalState, String> {
        if self.disabled {
            return Err(GOAL_DISABLED.into());
        }
        let (mut goal, _) = control_goal(self.goals.get(&call.task_id), call.action, self.now())?;
        if call.action == GoalAction::Resume && goal.status == GoalStatus::Active {
            goal.continuations += 1;
            *self.started.entry(call.task_id.clone()).or_default() += 1;
        }
        self.goals.insert(call.task_id.clone(), goal.clone());
        Ok(goal)
    }

    /// Fin d'un tour du moteur : les contrôles passent ou non, `tokens` consommés. Rend le nouvel
    /// état, ou `None` si l'objectif n'était pas actif (rien ne part).
    pub fn end_turn(&mut self, task_id: &str, checks_passed: bool, tokens: u64) -> Option<GoalStatus> {
        let now = self.now();
        let goal = self.goals.get_mut(task_id).filter(|g| g.status == GoalStatus::Active)?;
        goal.tokens_used += tokens;
        let limited = |g: &mut GoalState, why: &str| {
            g.status = GoalStatus::BudgetLimited;
            g.reason = Some(why.into());
        };
        if checks_passed {
            goal.status = GoalStatus::Completed;
            goal.reason = Some("contrôles réussis".into());
        } else if goal.limits.tokens.is_some_and(|t| goal.tokens_used >= t) {
            limited(goal, "jetons épuisés");
        } else if now - goal.created_ms >= goal.limits.seconds as i64 * 1000 {
            limited(goal, "durée épuisée");
        } else if goal.continuations >= goal.limits.continuations {
            limited(goal, "relances épuisées");
        } else {
            goal.continuations += 1;
            *self.started.entry(task_id.to_string()).or_default() += 1;
        }
        Some(goal.status)
    }

    /// Les relances démarrées par l'hôte pour cette tâche.
    pub fn continuations(&self, task_id: &str) -> u32 {
        self.started.get(task_id).copied().unwrap_or_default()
    }

    /// Une autre fenêtre efface l'objectif et en pose un autre, laissé en pause.
    pub fn retarget(&mut self, task_id: &str, objective: &str) {
        self.seq += 1;
        let id = format!("g{}", self.seq);
        let previous = self.goals.get(task_id).cloned();
        let call = GoalSet {
            task_id: task_id.into(),
            objective: objective.into(),
            checks: previous.as_ref().map(|g| g.checks.clone()).unwrap_or_default(),
            ..Default::default()
        };
        if let Ok(goal) = define_goal(None, &call, &id, self.now()) {
            self.goals.insert(task_id.into(), GoalState { status: GoalStatus::Paused, reason: Some("mis en pause".into()), ..goal });
        }
    }
}

/// Branche le double sur le harness simulé : il sert ces trois méthodes à la place du mock.
pub fn install_goal_host(mock: &super::MockHarness, host: std::sync::Arc<parking_lot::Mutex<GoalHost>>) {
    use futures::FutureExt as _;
    use serde_json::Value;

    type Served = fn(&mut GoalHost, &Value) -> Result<Value, String>;
    fn parse<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T, String> {
        serde_json::from_value(params.clone()).map_err(|e| format!("paramètres invalides : {e}"))
    }
    fn value<T: serde::Serialize>(v: T) -> Value {
        serde_json::to_value(v).unwrap_or(Value::Null)
    }
    let served: [(&str, Served); 3] = [
        ("harness_goal_set", |h, p| h.set(&parse(p)?).map(value)),
        ("harness_goal_get", |h, p| h.get(&parse::<TaskCall>(p)?.task_id).map(value)),
        ("harness_goal_control", |h, p| h.control(&parse(p)?).map(value)),
    ];
    for (method, serve) in served {
        let host = host.clone();
        mock.set_override(method, Some(std::sync::Arc::new(move |params, _| futures::future::ready(serve(&mut host.lock(), &params)).boxed())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // « le message /goal se lit comme le harness : objectif, commandes, autre message »
    #[test]
    fn le_message_goal_se_lit_comme_le_harness() {
        assert_eq!(goal_message("  /goal Corrige le parseur "), Some(GoalMessage::Set { objective: "Corrige le parseur".into() }));
        assert_eq!(goal_message("/goal"), Some(GoalMessage::Set { objective: "".into() }));
        assert_eq!(goal_message("/goal reprendre"), Some(GoalMessage::Control { action: GoalAction::Resume }));
        assert_eq!(goal_message("/goal effacer"), Some(GoalMessage::Control { action: GoalAction::Clear }));
        assert_eq!(goal_message("/goal pause"), Some(GoalMessage::Control { action: GoalAction::Pause }));
        for other in ["/goals x", "Explique /goal", "goal x"] {
            assert_eq!(goal_message(other), None);
        }
        assert_eq!(goal_scenario("Rends la CI verte"), GoalScenario::Done);
        assert_eq!(goal_scenario("Un objectif bloqué"), GoalScenario::Blocked);
        assert_eq!(goal_scenario("Une tâche longue"), GoalScenario::Long);
        assert_eq!(goal_scenario("Tester la limite"), GoalScenario::Limit);
    }

    // « pause, reprise et effacement suivent control_goal_said ; ses refus gardent ses mots »
    #[test]
    fn pause_reprise_et_effacement_suivent_control_goal_said() {
        let goal = new_goal("g1", "x", GoalScenario::Done, 1_000);
        assert_eq!(control_goal(None, GoalAction::Pause, 1_000).unwrap_err(), "aucun objectif en cours");
        let (paused, changed) = control_goal(Some(&goal), GoalAction::Pause, 1_000).unwrap();
        assert!(changed);
        assert_eq!((paused.status, paused.reason.as_deref()), (GoalStatus::Paused, Some("mis en pause")));
        assert!(!control_goal(Some(&paused), GoalAction::Pause, 1_000).unwrap().1);
        let (resumed, _) = control_goal(Some(&paused), GoalAction::Resume, 1_000).unwrap();
        assert_eq!(resumed.status, GoalStatus::Active);
        assert!(resumed.reason.is_none());
        let (cleared, _) = control_goal(Some(&resumed), GoalAction::Clear, 1_000).unwrap();
        assert_eq!((cleared.status, cleared.reason.as_deref()), (GoalStatus::Cleared, Some("effacé")));
        let done = GoalState { status: GoalStatus::Completed, ..goal.clone() };
        assert!(control_goal(Some(&done), GoalAction::Clear, 1_000).unwrap_err().contains("aucun objectif en cours"));
        let spent = GoalState { status: GoalStatus::BudgetLimited, continuations: 40, ..goal };
        assert!(control_goal(Some(&spent), GoalAction::Resume, 1_000).unwrap_err().contains("limite de l’objectif atteinte"));
    }
}
