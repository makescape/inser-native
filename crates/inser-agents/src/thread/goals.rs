//! Objectifs `/goal` (port de `thread/goals.ts`). Un objectif part comme le message
//! `/goal <objectif>`, que termorcharness lit lui-même (drapeau `runtime.goal`, annoncé par
//! `goalProtocol` de `harness_status`) ; `/goal pause|reprendre|effacer` passent par
//! `harness_goal_control`. Le message devient une carte dans le fil, relue par
//! `harness_goal_get` sur chaque entrée d'objectif. Pur.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::HashSet;

use crate::harness::{Block, Entry, GoalAction, GoalLimits, GoalSet, GoalState, GoalStateLimits, GoalStatus, Role};

/// Le mot qui suit `/goal` pour une commande.
fn control(word: &str) -> Option<GoalAction> {
    match word {
        "pause" => Some(GoalAction::Pause),
        "resume" | "reprendre" => Some(GoalAction::Resume),
        "clear" | "effacer" => Some(GoalAction::Clear),
        _ => None,
    }
}

/// Ce qui suit `/goal` (sans espaces autour), ou `None` si le message ne commence pas par la commande.
fn goal_rest(text: &str) -> Option<&str> {
    let rest = text.trim().strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim())
}

/// Le message est la commande `/goal`, avec ou sans suite.
pub fn is_goal_command(text: &str) -> bool {
    goal_rest(text).is_some()
}

/// L'objectif d'un message `/goal <objectif>` ; `None` pour une commande, `/goal` seul ou un autre message.
pub fn goal_objective(text: &str) -> Option<String> {
    goal_rest(text).filter(|r| !r.is_empty() && control(r).is_none()).map(str::to_string)
}

/// `/goal pause`, `/goal reprendre` (`resume`), `/goal effacer` (`clear`) : l'action ; sinon `None`.
pub fn goal_control_of(text: &str) -> Option<GoalAction> {
    goal_rest(text).and_then(control)
}

/// Une entrée que le harness écrit pour un objectif : son message `/goal …` ou une de ses notices.
pub fn goal_entry(entry: &Entry) -> bool {
    entry.content.iter().any(|b| match b {
        Block::Text { text } => entry.role == Role::User && is_goal_command(text),
        Block::Notice { kind, text } => kind.starts_with("goal.") || text.starts_with("Objectif"),
        _ => false,
    })
}

/// Ton d'un état d'objectif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalTone {
    Run,
    Ok,
    Bad,
    Idle,
}

/// Libellé et ton de chaque état (`GOAL_STATUS`).
pub fn goal_status(status: GoalStatus) -> (&'static str, GoalTone) {
    match status {
        GoalStatus::Active => (tr("In progress", "En cours"), GoalTone::Run),
        GoalStatus::Paused => (tr("Paused", "En pause"), GoalTone::Idle),
        GoalStatus::Blocked => (tr("Blocked", "Bloqué"), GoalTone::Bad),
        GoalStatus::BudgetLimited => (tr("Limit reached", "Limite atteinte"), GoalTone::Bad),
        GoalStatus::Completed => (tr("Reached", "Atteint"), GoalTone::Ok),
        GoalStatus::Error => (tr("Failed", "En erreur"), GoalTone::Bad),
        GoalStatus::Cleared => (tr("Cleared", "Effacé"), GoalTone::Idle),
    }
}

/// Un état qui tient encore la session : il a des boutons.
pub fn goal_is_open(status: GoalStatus) -> bool {
    matches!(status, GoalStatus::Active | GoalStatus::Paused | GoalStatus::Blocked | GoalStatus::BudgetLimited)
}

/// « Relance 3 sur 40 · 12 min sur 240 ».
pub fn goal_progress(continuations: u32, limits: &GoalStateLimits, created_ms: i64, now_ms: i64) -> String {
    let minutes = (now_ms - created_ms).max(0) / 60_000;
    tr_format!(
        "Continuation {continuations} of {} · {minutes} of {} min",
        "Relance {continuations} sur {} · {minutes} min sur {}",
        limits.continuations,
        limits.seconds / 60
    )
}

/// Les boutons d'un objectif ouvert : actif, pause ; en pause ou bloqué, reprise ; toujours, effacement.
pub fn goal_actions(status: GoalStatus) -> Vec<(GoalAction, &'static str)> {
    if !goal_is_open(status) {
        return vec![];
    }
    let clear = (GoalAction::Clear, tr("Clear", "Effacer"));
    match status {
        GoalStatus::Active => vec![(GoalAction::Pause, tr("Pause", "Mettre en pause")), clear],
        GoalStatus::Paused | GoalStatus::Blocked => vec![(GoalAction::Resume, tr("Resume", "Reprendre")), clear],
        _ => vec![clear],
    }
}

/// Limites d'un objectif posé par message : celles du harness (`continuations`, `seconds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalDefaultLimits {
    pub continuations: u32,
    pub seconds: u64,
}

pub const GOAL_DEFAULT_LIMITS: GoalDefaultLimits = GoalDefaultLimits { continuations: 40, seconds: 4 * 60 * 60 };

/// « 40 relances au plus » et « 4 h au plus depuis le départ », pour la confirmation.
pub fn limits_text(continuations: u32, seconds: u64) -> (String, String) {
    let time = if seconds % 3600 == 0 { format!("{} h", seconds / 3600) } else { format!("{} min", (seconds as f64 / 60.0).round() as u64) };
    let s = if continuations > 1 || (continuations == 0 && !is_fr()) { "s" } else { "" };
    (
        tr_format!("Up to {continuations} continuation{s}", "{continuations} relance{s} au plus"),
        tr_format!("Up to {time} from the start", "{time} au plus depuis le départ"),
    )
}

pub fn goal_needs_execution() -> &'static str {
    tr("Exit Plan mode to set a goal.", "Quitte le mode plan pour définir un objectif.")
}
pub fn goal_unavailable() -> &'static str {
    tr(
        "Goals require the runtime.goal flag. Enable it in Development and restart the harness.",
        "Les objectifs demandent le drapeau runtime.goal, que ce harness n'annonce pas : allume-le dans Développement, puis redémarre le harness.",
    )
}
pub fn goal_empty() -> &'static str {
    tr("Describe the goal you want to reach.", "Décris l'objectif à atteindre.")
}
pub fn bash_goal_unavailable() -> &'static str {
    tr(
        "Goals are unavailable with Bash. Remove /goal to send a regular message.",
        "Les objectifs sont indisponibles avec Bash. Retire /goal pour envoyer un message ordinaire.",
    )
}

/// Pourquoi un envoi d'objectif est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalRefusal {
    Plan,
    Unavailable,
    Empty,
}

/// Ce que fait l'envoi du compositeur, d'après son texte et la pastille « Objectif ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalSend {
    /// Un message ordinaire.
    Plain { message: String },
    /// `/goal <objectif>`.
    Set { message: String, objective: String },
    /// `/goal pause|reprendre|effacer`.
    Control { message: String, action: GoalAction },
    /// `/goal` seul : la pastille s'allume, le champ attend l'objectif.
    Arm,
    Refused { reason: GoalRefusal, message: &'static str },
}

/// Options de [`goal_send`] : pastille allumée, mode Plan, objectifs annoncés par le harness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GoalSendOptions {
    pub goal_mode: bool,
    pub plan: bool,
    pub offered: bool,
}

/// L'envoi : avec la pastille, le texte est l'objectif et part comme `/goal <texte>`, jamais vide.
/// Une commande `/goal` est refusée si le harness n'annonce pas les objectifs ; un objectif l'est
/// en mode Plan (une commande non).
pub fn goal_send(text: &str, o: GoalSendOptions) -> GoalSend {
    if o.goal_mode && text.trim().is_empty() {
        return GoalSend::Refused { reason: GoalRefusal::Empty, message: goal_empty() };
    }
    let message = if o.goal_mode { format!("/goal {}", text.trim()) } else { text.to_string() };
    if !is_goal_command(&message) {
        return GoalSend::Plain { message };
    }
    if !o.offered {
        return GoalSend::Refused { reason: GoalRefusal::Unavailable, message: goal_unavailable() };
    }
    if let Some(action) = goal_control_of(&message) {
        return GoalSend::Control { message: message.trim().to_string(), action };
    }
    if o.plan {
        return GoalSend::Refused { reason: GoalRefusal::Plan, message: goal_needs_execution() };
    }
    match goal_objective(&message) {
        Some(objective) => GoalSend::Set { message: format!("/goal {objective}"), objective },
        None => GoalSend::Arm,
    }
}

/// L'état que montre la carte d'un objectif (`GoalCard.tsx`) : seul l'objectif en cours de la
/// tâche (`harness_goal_get`) a un état ; une carte plus ancienne ne montre que son objectif.
pub fn goal_for_card<'a>(current: Option<&'a crate::harness::GoalState>, objective: &str) -> Option<&'a crate::harness::GoalState> {
    current.filter(|g| g.objective == objective)
}

// ---------- US29 : objectif borné et vérifié ----------
//
// Ce que l'hôte publie (`GoalState`) : objectif, contrôles déclarés, limites qu'il applique
// (relances, durée, jetons facultatifs), consommation (relances, jetons) et état. Il ne publie
// ni tarif, ni résultat de contrôle lié à une révision : le coût reste inconnu et une atteinte
// sans preuve sur la révision courante reste « À vérifier ».

/// Ce que l'utilisateur demande : objectif, contrôles et limites (`harness_goal_set`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalDefinition {
    pub objective: String,
    pub checks: Vec<String>,
    pub limits: GoalLimits,
}

impl GoalDefinition {
    /// Objectif et contrôles sans blancs autour, contrôles vides retirés.
    pub fn normalized(&self) -> Self {
        Self {
            objective: self.objective.trim().to_string(),
            checks: self.checks.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).map(String::from).collect(),
            limits: self.limits.clone(),
        }
    }

    /// Pourquoi la définition ne peut partir. Zéro relance est permis (le premier tour seul).
    pub fn refusal(&self) -> Option<&'static str> {
        if self.objective.trim().is_empty() {
            return Some(goal_empty());
        }
        if self.limits.seconds == Some(0) || self.limits.tokens == Some(0) {
            return Some(tr(
                "A duration or token limit of zero would stop the goal before it starts.",
                "Une limite de durée ou de jetons à zéro arrêterait l’objectif avant son départ.",
            ));
        }
        None
    }

    pub fn call(&self, task_id: &str) -> GoalSet {
        GoalSet { task_id: task_id.into(), objective: self.objective.clone(), checks: self.checks.clone(), limits: self.limits.clone() }
    }

    /// L'accord donné sur un objectif tel que relu et montré (reprise) : sa cible, ses contrôles
    /// et les limites que l'hôte applique. Un état relu plus large ensuite exige un nouvel accord.
    pub fn from_state(goal: &GoalState) -> Self {
        Self {
            objective: goal.objective.clone(),
            checks: goal.checks.clone(),
            limits: GoalLimits {
                continuations: Some(goal.limits.continuations),
                seconds: Some(goal.limits.seconds),
                tokens: goal.limits.tokens,
            },
        }
    }
}

/// Les champs du formulaire d'objectif tels que saisis : contrôles (un par ligne), relances,
/// durée en minutes et jetons. Un champ de limite vide laisse le défaut de l'hôte, que la
/// relecture dira ; aucune borne de coût n'est demandée, l'hôte n'en applique pas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalFields {
    pub checks: String,
    pub continuations: String,
    pub minutes: String,
    pub tokens: String,
}

impl GoalFields {
    /// Pré-rempli avec les limites du harness : rien n'est caché derrière un défaut implicite.
    pub fn initial() -> Self {
        Self {
            checks: String::new(),
            continuations: GOAL_DEFAULT_LIMITS.continuations.to_string(),
            minutes: (GOAL_DEFAULT_LIMITS.seconds / 60).to_string(),
            tokens: String::new(),
        }
    }

    /// La définition à accorder, ou la raison exacte du refus ; jamais une valeur devinée.
    pub fn definition(&self, objective: &str) -> Result<GoalDefinition, String> {
        fn whole(text: &str) -> Result<Option<u64>, ()> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            if !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(());
            }
            text.parse::<u64>().map(Some).map_err(|_| ())
        }
        let continuations = whole(&self.continuations)
            .ok()
            .and_then(|v| v.map_or(Some(None), |v| u32::try_from(v).ok().map(Some)))
            .ok_or_else(|| tr("Continuations must be a whole number, 0 or more.", "Relances : un nombre entier, 0 ou plus.").to_string())?;
        let seconds = whole(&self.minutes)
            .ok()
            .and_then(|v| match v {
                None => Some(None),
                Some(0) => None,
                Some(m) => m.checked_mul(60).filter(|s| i64::try_from(s.saturating_mul(1000)).is_ok()).map(Some),
            })
            .ok_or_else(|| tr("Duration must be a whole number of minutes above 0.", "Durée : un nombre entier de minutes, au-dessus de 0.").to_string())?;
        let tokens = whole(&self.tokens)
            .ok()
            .and_then(|v| match v {
                Some(0) => None,
                v => Some(v),
            })
            .ok_or_else(|| {
                tr("Tokens must be a whole number above 0, or left empty.", "Jetons : un nombre entier au-dessus de 0, ou laisser vide.").to_string()
            })?;
        let definition = GoalDefinition {
            objective: objective.to_string(),
            checks: self.checks.lines().map(String::from).collect(),
            limits: GoalLimits { continuations, seconds, tokens },
        }
        .normalized();
        match definition.refusal() {
            Some(refusal) => Err(refusal.to_string()),
            None => Ok(definition),
        }
    }
}

/// Un objectif défini par `harness_goal_set` n'a pas de message `/goal` dans le fil : sa carte
/// se montre hors des lignes. Effacé, il n'a plus de carte.
pub fn goal_without_message(goal: &GoalState, entries: &[Entry]) -> bool {
    goal.status != GoalStatus::Cleared
        && !entries.iter().any(|e| {
            e.role == Role::User
                && e.content.iter().any(|b| matches!(b, Block::Text { text } if goal_objective(text).as_deref() == Some(goal.objective.as_str())))
        })
}

/// Ce qui manque pour une opération d'objectif. Drapeau, protocole et méthode sont distincts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalMissing {
    Bash,
    Disconnected,
    /// `runtime.goal` lu éteint dans `flags.json`.
    Flag,
    /// `goalProtocol` absent de `harness_status`.
    Protocol,
    /// La méthode n'est pas citée par l'inventaire de l'hôte.
    Method(&'static str),
}

/// Ce que la fenêtre sait de l'hôte connecté.
#[derive(Debug, Clone, Copy)]
pub struct GoalCaps<'a> {
    pub bash: bool,
    pub ready: bool,
    /// `runtime.goal` lu dans `flags.json` ; `None` : pas lu.
    pub flag: Option<bool>,
    pub protocol: Option<u32>,
    /// L'inventaire `harness_methods` ; `None` : non publié.
    pub methods: Option<&'a HashSet<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoalSupport {
    pub define: Result<(), GoalMissing>,
    pub read: Result<(), GoalMissing>,
    pub control: Result<(), GoalMissing>,
}

/// Les trois opérations, chacune avec sa preuve. La définition exige l'inventaire explicite ;
/// lecture et pilotage restent permis à un hôte sans inventaire qui annonce le protocole, comme
/// avant (mode courant conservé).
pub fn goal_support(c: GoalCaps) -> GoalSupport {
    let base = if c.bash {
        Err(GoalMissing::Bash)
    } else if !c.ready {
        Err(GoalMissing::Disconnected)
    } else if c.flag == Some(false) {
        Err(GoalMissing::Flag)
    } else if c.protocol.unwrap_or(0) < 1 {
        Err(GoalMissing::Protocol)
    } else {
        Ok(())
    };
    let method = |name: &'static str, strict: bool| {
        base?;
        match c.methods {
            Some(m) if m.contains(name) => Ok(()),
            None if !strict => Ok(()),
            _ => Err(GoalMissing::Method(name)),
        }
    };
    GoalSupport {
        define: method("harness_goal_set", true),
        read: method("harness_goal_get", false),
        control: method("harness_goal_control", false),
    }
}

pub fn missing_text(m: &GoalMissing) -> String {
    match m {
        GoalMissing::Bash => tr("Goals are unavailable with Bash.", "Les objectifs sont indisponibles avec Bash.").into(),
        GoalMissing::Disconnected => tr(
            "The harness is not connected. The goal state can’t be read right now.",
            "Le harness n’est pas connecté : l’état de l’objectif ne peut pas être relu pour l’instant.",
        )
        .into(),
        GoalMissing::Flag => tr(
            "The runtime.goal flag is off on this harness. Enable it in Development, then restart the harness.",
            "Le drapeau runtime.goal est éteint sur ce harness : allume-le dans Développement, puis redémarre le harness.",
        )
        .into(),
        GoalMissing::Protocol => tr(
            "This harness doesn’t announce the goal protocol. Its limits and status can’t be checked, so nothing is sent.",
            "Ce harness n’annonce pas le protocole des objectifs : ses limites et son état ne peuvent pas être vérifiés, rien n’est envoyé.",
        )
        .into(),
        GoalMissing::Method(name) => tr_format!(
            "This harness doesn’t list {name}. Checks and limits can’t be set on it.",
            "Ce harness ne cite pas {name} : contrôles et limites ne peuvent pas y être fixés."
        ),
    }
}

/// Une borne de l'objectif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LimitKind {
    Continuations,
    Duration,
    Tokens,
    Cost,
}

/// D'où vient une borne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitBasis {
    /// Relue dans l'état publié par l'hôte, qui l'applique.
    Enforced,
    /// Demandée ou attendue, mais l'hôte n'en annonce aucune.
    NotAnnounced,
    /// Calcul local, jamais une borne.
    Estimate,
    /// Aucune donnée : le coût.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalLimitRow {
    pub kind: LimitKind,
    pub requested: Option<u64>,
    pub applied: Option<u64>,
    pub used: Option<u64>,
    pub basis: LimitBasis,
}

/// Relances, durée (secondes), jetons et coût : demandé, appliqué par l'hôte, consommé.
pub fn goal_limit_rows(requested: Option<&GoalLimits>, goal: Option<&GoalState>, now_ms: i64) -> Vec<GoalLimitRow> {
    let asked = |f: fn(&GoalLimits) -> Option<u64>| requested.and_then(f);
    let row = |kind, requested, applied: Option<u64>, used| GoalLimitRow {
        kind,
        requested,
        applied,
        used,
        basis: if applied.is_some() { LimitBasis::Enforced } else { LimitBasis::NotAnnounced },
    };
    vec![
        row(
            LimitKind::Continuations,
            asked(|l| l.continuations.map(u64::from)),
            goal.map(|g| u64::from(g.limits.continuations)),
            goal.map(|g| u64::from(g.continuations)),
        ),
        row(
            LimitKind::Duration,
            asked(|l| l.seconds),
            goal.map(|g| g.limits.seconds),
            goal.map(|g| ((now_ms - g.created_ms).max(0) / 1000) as u64),
        ),
        row(LimitKind::Tokens, asked(|l| l.tokens), goal.and_then(|g| g.limits.tokens), goal.map(|g| g.tokens_used)),
        GoalLimitRow { kind: LimitKind::Cost, requested: None, applied: None, used: None, basis: LimitBasis::Unknown },
    ]
}

/// Les bornes que l'hôte n'applique pas comme demandé : absente ou plus large.
pub fn limit_gaps(rows: &[GoalLimitRow]) -> Vec<LimitKind> {
    rows.iter()
        .filter(|r| r.basis != LimitBasis::Estimate && r.requested.is_some_and(|asked| r.applied.is_none_or(|a| a > asked)))
        .map(|r| r.kind)
        .collect()
}

fn duration(seconds: u64) -> String {
    if seconds >= 3600 && seconds % 3600 == 0 { format!("{} h", seconds / 3600) } else { format!("{} min", seconds.div_ceil(60)) }
}

pub fn limit_label(kind: LimitKind) -> &'static str {
    match kind {
        LimitKind::Continuations => tr("Continuations", "Relances"),
        LimitKind::Duration => tr("Duration", "Durée"),
        LimitKind::Tokens => tr("Tokens", "Jetons"),
        LimitKind::Cost => tr("Cost", "Coût"),
    }
}

/// Le libellé et la valeur d'une ligne : « 1 of 40 (2 requested) », « No limit announced », « Unknown ».
pub fn limit_row_text(r: &GoalLimitRow) -> (&'static str, String) {
    let show = |v: u64| if r.kind == LimitKind::Duration { duration(v) } else { v.to_string() };
    let value = match (r.basis, r.applied) {
        (LimitBasis::Unknown, _) => tr(
            "Unknown: the harness announces no price",
            "Inconnu : le harness n’annonce aucun tarif",
        )
        .to_string(),
        (LimitBasis::Enforced, Some(applied)) => match r.used {
            Some(used) => tr_format!("{} of {}", "{} sur {}", show(used), show(applied)),
            None => show(applied),
        },
        _ => {
            let used = r.used.map(|u| tr_format!(" · {} used", " · {} consommés", show(u))).unwrap_or_default();
            tr_format!("No limit announced{used}", "Aucune limite annoncée{used}")
        }
    };
    let asked = match r.requested {
        Some(asked) if r.applied != Some(asked) => tr_format!(" ({} requested)", " (demandé : {})", show(asked)),
        _ => String::new(),
    };
    (limit_label(r.kind), format!("{value}{asked}"))
}

/// Ce que vaut le coût : aucune garantie monétaire.
pub fn goal_cost_note() -> &'static str {
    tr(
        "Cost is unknown: Inser shows no spending cap and can’t guarantee an amount. Only the limits marked as applied by the harness stop the goal.",
        "Le coût est inconnu : Inser n’affiche aucun plafond de dépense et ne garantit aucun montant. Seules les limites appliquées par le harness arrêtent l’objectif.",
    )
}

/// La portée des contrôles proposés pour accord.
pub fn goal_checks_scope() -> &'static str {
    tr(
        "These checks are sent to the harness as the success condition. Inser does not run them. Where and how they run depends on the harness and the session’s permission mode.",
        "Ces contrôles sont transmis au harness comme condition de réussite. Inser n’exécute pas ces commandes : où et comment elles tournent dépend du harness et du mode d’autorisation de la session.",
    )
}

/// Ce que fait chaque action, avant de la demander.
pub fn control_scope(action: GoalAction) -> &'static str {
    match action {
        GoalAction::Pause => tr(
            "Pause: no new continuation starts until you resume.",
            "Pause : aucune nouvelle relance ne part avant ta reprise.",
        ),
        GoalAction::Resume => tr(
            "Resume: the harness may continue within the remaining limits.",
            "Reprise : le harness peut continuer dans les limites restantes.",
        ),
        GoalAction::Clear => tr(
            "Clear: the goal ends and can’t be resumed.",
            "Effacement : l’objectif prend fin et ne peut plus être repris.",
        ),
    }
}

/// Pourquoi plus aucune relance ne doit partir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalStop {
    Reached,
    ContinuationsSpent,
    TimeSpent,
    TokensSpent,
    QuotaReached,
    Paused,
    Blocked(Option<String>),
    Failed(Option<String>),
    Cleared,
    /// `budget_limited` : la raison de l'hôte.
    HostLimit(Option<String>),
}

/// La borne applicable ; `None` : un objectif actif dans ses limites. L'état publié prime, puis
/// le quota, puis les limites appliquées, puis la pause.
pub fn goal_stop(goal: &GoalState, now_ms: i64, quota_reached: bool) -> Option<GoalStop> {
    match goal.status {
        GoalStatus::Completed => return Some(GoalStop::Reached),
        GoalStatus::Cleared => return Some(GoalStop::Cleared),
        GoalStatus::Error => return Some(GoalStop::Failed(goal.reason.clone())),
        GoalStatus::BudgetLimited => return Some(GoalStop::HostLimit(goal.reason.clone())),
        _ => {}
    }
    if quota_reached {
        return Some(GoalStop::QuotaReached);
    }
    if goal.continuations >= goal.limits.continuations {
        return Some(GoalStop::ContinuationsSpent);
    }
    if now_ms - goal.created_ms >= goal.limits.seconds as i64 * 1000 {
        return Some(GoalStop::TimeSpent);
    }
    if goal.limits.tokens.is_some_and(|t| goal.tokens_used >= t) {
        return Some(GoalStop::TokensSpent);
    }
    match goal.status {
        GoalStatus::Paused => Some(GoalStop::Paused),
        GoalStatus::Blocked => Some(GoalStop::Blocked(goal.reason.clone())),
        _ => None,
    }
}

pub fn stop_text(stop: &GoalStop) -> String {
    let with = |text: &str, reason: &Option<String>| match reason.as_deref().filter(|r| !r.is_empty()) {
        Some(r) => format!("{text} · {r}"),
        None => text.to_string(),
    };
    match stop {
        GoalStop::Reached => tr("The harness reports the goal as reached.", "Le harness déclare l’objectif atteint.").into(),
        GoalStop::ContinuationsSpent => tr(
            "Every allowed continuation has been used.",
            "Toutes les relances permises ont été utilisées.",
        )
        .into(),
        GoalStop::TimeSpent => tr("The time limit has been reached.", "La limite de durée est atteinte.").into(),
        GoalStop::TokensSpent => tr("The token limit has been reached.", "La limite de jetons est atteinte.").into(),
        GoalStop::QuotaReached => tr(
            "The engine quota is used up: no new continuation starts.",
            "Le quota du moteur est épuisé : aucune nouvelle relance ne part.",
        )
        .into(),
        GoalStop::Paused => tr("Paused. Nothing restarts on its own.", "En pause. Rien ne redémarre seul.").into(),
        GoalStop::Blocked(r) => with(tr("Blocked", "Bloqué"), r),
        GoalStop::Failed(r) => with(tr("Failed", "En erreur"), r),
        GoalStop::Cleared => tr("The goal was cleared.", "L’objectif a été effacé.").into(),
        GoalStop::HostLimit(r) => with(tr("Limit reached by the harness", "Limite atteinte par le harness"), r),
    }
}

/// Un résultat de contrôle, rattaché à l'objectif et au point de fichiers où il a été obtenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalEvidence {
    pub goal_id: String,
    pub check: String,
    /// Le checkpoint contrôlé ; `None` : non rattaché, donc pas une preuve.
    pub revision: Option<String>,
    pub passed: bool,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalVerdict {
    /// Chaque contrôle déclaré passe sur la révision courante.
    Verified { revision: String, at_ms: i64 },
    /// Le dernier résultat d'un contrôle sur la révision courante est en échec.
    Failing { check: String, revision: String },
    /// Une réussite existe, mais sur une autre révision.
    Stale { revision: String },
    ToVerify,
}

/// La vérification d'un objectif sur `current` (checkpoint courant de la session).
pub fn goal_verdict(goal: &GoalState, evidence: &[GoalEvidence], current: Option<&str>) -> GoalVerdict {
    let mine: Vec<&GoalEvidence> = evidence.iter().filter(|e| e.goal_id == goal.id && e.revision.is_some()).collect();
    let (Some(current), false) = (current, goal.checks.is_empty()) else {
        return GoalVerdict::ToVerify;
    };
    let latest = |check: &str, rev: &str| {
        mine.iter().filter(|e| e.check == check && e.revision.as_deref() == Some(rev)).max_by_key(|e| e.at_ms).copied()
    };
    let here: Vec<Option<&GoalEvidence>> = goal.checks.iter().map(|c| latest(c, current)).collect();
    if let Some(failed) = here.iter().flatten().find(|e| !e.passed) {
        return GoalVerdict::Failing { check: failed.check.clone(), revision: current.into() };
    }
    if here.iter().all(Option::is_some) {
        let at_ms = here.iter().flatten().map(|e| e.at_ms).max().unwrap_or_default();
        return GoalVerdict::Verified { revision: current.into(), at_ms };
    }
    match mine.iter().filter(|e| e.passed && e.revision.as_deref() != Some(current)).max_by_key(|e| e.at_ms) {
        Some(old) => GoalVerdict::Stale { revision: old.revision.clone().unwrap_or_default() },
        None => GoalVerdict::ToVerify,
    }
}

pub fn verdict_text(v: &GoalVerdict) -> String {
    let short = |r: &str| r.chars().take(8).collect::<String>();
    match v {
        GoalVerdict::Verified { revision, .. } => tr_format!("Verified on {}", "Vérifié sur {}", short(revision)),
        GoalVerdict::Failing { check, revision } => {
            tr_format!("Check failing on {}: {check}", "Contrôle en échec sur {} : {check}", short(revision))
        }
        GoalVerdict::Stale { revision } => tr_format!(
            "To verify: last success on {}, files changed since",
            "À vérifier : dernière réussite sur {}, fichiers modifiés depuis",
            short(revision)
        ),
        GoalVerdict::ToVerify => tr("To verify", "À vérifier").into(),
    }
}

/// L'issue montrée : « atteint » seulement avec une preuve sur la révision courante.
pub fn goal_outcome(goal: &GoalState, verdict: &GoalVerdict) -> (String, GoalTone) {
    match (goal.status, verdict) {
        (GoalStatus::Completed, GoalVerdict::Verified { .. }) => (verdict_text(verdict), GoalTone::Ok),
        (GoalStatus::Completed, GoalVerdict::Failing { .. }) => (verdict_text(verdict), GoalTone::Bad),
        (GoalStatus::Completed, _) => (verdict_text(verdict), GoalTone::Idle),
        (status, _) => {
            let (label, tone) = goal_status(status);
            (label.to_string(), tone)
        }
    }
}

/// Pourquoi une reprise n'est pas demandée à l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalResumeRefusal {
    NoGoal,
    /// Déjà en cours (ou autre état sans reprise) : l'état relu suffit.
    NotPaused(GoalStatus),
    /// Autre objectif, autres contrôles ou limites plus larges que l'accord.
    TargetChanged,
    Stopped(GoalStop),
}

/// L'accord couvre l'objectif relu : même cible, mêmes contrôles, limites appliquées au plus
/// celles acceptées.
pub fn agreement_covers(agreed: &GoalDefinition, goal: &GoalState) -> bool {
    let within = |asked: Option<u64>, applied: Option<u64>| asked.is_none_or(|a| applied.is_some_and(|v| v <= a));
    agreed.objective == goal.objective
        && agreed.checks == goal.checks
        && within(agreed.limits.continuations.map(u64::from), Some(u64::from(goal.limits.continuations)))
        && within(agreed.limits.seconds, Some(goal.limits.seconds))
        && within(agreed.limits.tokens, goal.limits.tokens)
}

/// Décide une reprise sur l'état relu (`reread`), comparé à celui que montrait le fil (`seen`)
/// et à l'accord connu de cette fenêtre.
pub fn goal_resume_decision(
    seen: Option<&GoalState>,
    reread: Option<&GoalState>,
    agreed: Option<&GoalDefinition>,
    now_ms: i64,
    quota_reached: bool,
) -> Result<(), GoalResumeRefusal> {
    let Some(goal) = reread else { return Err(GoalResumeRefusal::NoGoal) };
    let retargeted = seen.is_some_and(|s| s.id != goal.id || s.objective != goal.objective || s.checks != goal.checks);
    if retargeted || agreed.is_some_and(|a| !agreement_covers(a, goal)) {
        return Err(GoalResumeRefusal::TargetChanged);
    }
    if goal.status == GoalStatus::Active {
        return Err(GoalResumeRefusal::NotPaused(GoalStatus::Active));
    }
    match goal_stop(goal, now_ms, quota_reached) {
        Some(GoalStop::Paused | GoalStop::Blocked(_)) => Ok(()),
        Some(stop) => Err(GoalResumeRefusal::Stopped(stop)),
        None => Err(GoalResumeRefusal::NotPaused(goal.status)),
    }
}

pub fn resume_refusal_text(r: &GoalResumeRefusal) -> String {
    match r {
        GoalResumeRefusal::NoGoal => tr("This session has no goal to resume.", "Cette session n’a aucun objectif à reprendre.").into(),
        GoalResumeRefusal::NotPaused(status) => tr_format!(
            "Nothing to resume: the goal is {}.",
            "Rien à reprendre : l’objectif est {}.",
            goal_status(*status).0.to_lowercase()
        ),
        GoalResumeRefusal::TargetChanged => tr(
            "The goal or its limits changed since you agreed. Review them: resuming needs a new agreement.",
            "L’objectif ou ses limites ont changé depuis ton accord. Relis-les : la reprise demande un nouvel accord.",
        )
        .into(),
        GoalResumeRefusal::Stopped(stop) => tr_format!(
            "Not resumed. {} The limit stops new continuations.",
            "Pas de reprise. {} La limite arrête les nouvelles relances.",
            stop_text(stop)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(role: Role, content: Vec<Block>) -> Entry {
        Entry { v: 1, seq: 1, ts_ms: 0, turn: None, role, message: None, content, origin: None }
    }

    /// « seul un /goal avec un objectif devient une carte »
    #[test]
    fn seul_un_goal_avec_objectif_devient_une_carte() {
        assert_eq!(goal_objective("/goal Corrige le parseur").as_deref(), Some("Corrige le parseur"));
        assert_eq!(goal_objective("  /goal  Rends la CI verte  ").as_deref(), Some("Rends la CI verte"));
        for other in ["/goal", "/goal pause", "/goal reprendre", "/goal effacer", "/goals x", "Corrige /goal"] {
            assert_eq!(goal_objective(other), None, "{other}");
        }
        assert_eq!(goal_objective("/goal toString").as_deref(), Some("toString"));
    }

    /// « seules pause, reprendre (resume) et effacer (clear) sont des commandes »
    #[test]
    fn seules_pause_reprendre_effacer_sont_des_commandes() {
        assert_eq!(goal_control_of("  /goal pause "), Some(GoalAction::Pause));
        assert_eq!(goal_control_of("/goal reprendre"), Some(GoalAction::Resume));
        assert_eq!(goal_control_of("/goal resume"), Some(GoalAction::Resume));
        assert_eq!(goal_control_of("/goal effacer"), Some(GoalAction::Clear));
        for other in ["/goal Corrige le parseur", "/goal", "/goals pause", "pause", "/goal pause maintenant", "/goal constructor"] {
            assert_eq!(goal_control_of(other), None, "{other}");
        }
    }

    /// « une entrée d'objectif : le message /goal de l'utilisateur ou une notice d'objectif »
    #[test]
    fn entree_d_objectif() {
        assert!(goal_entry(&entry(Role::User, vec![Block::text("/goal pause")])));
        assert!(!goal_entry(&entry(Role::Assistant, vec![Block::text("/goal x")])));
        let notice = |kind: &str, text: &str| Block::Notice { kind: kind.into(), text: text.into() };
        assert!(goal_entry(&entry(Role::System, vec![notice("goal.status", "Objectif atteint.")])));
        assert!(goal_entry(&entry(Role::System, vec![notice("turn.started", "Objectif : relance 2.")])));
        assert!(!goal_entry(&entry(Role::System, vec![notice("turn.failed", "failed")])));
    }

    /// « avancement et boutons selon l'état, comme Codescape »
    #[test]
    fn avancement_et_boutons() {
        let limits = GoalStateLimits { continuations: 40, seconds: 14_400, tokens: None };
        assert_eq!(goal_progress(3, &limits, 0, 12 * 60_000 + 59_000), "Continuation 3 of 40 · 12 of 240 min");
        assert_eq!(goal_progress(3, &limits, 0, -5), "Continuation 3 of 40 · 0 of 240 min");
        let labels = |s| goal_actions(s).into_iter().map(|(a, l)| format!("{a:?}:{l}")).collect::<Vec<_>>();
        assert_eq!(labels(GoalStatus::Active), ["Pause:Pause", "Clear:Clear"]);
        assert_eq!(labels(GoalStatus::Paused), ["Resume:Resume", "Clear:Clear"]);
        assert_eq!(labels(GoalStatus::Blocked), ["Resume:Resume", "Clear:Clear"]);
        assert_eq!(labels(GoalStatus::BudgetLimited), ["Clear:Clear"]);
        for done in [GoalStatus::Completed, GoalStatus::Error, GoalStatus::Cleared] {
            assert!(goal_actions(done).is_empty());
        }
    }

    /// « les limites de la confirmation sont celles du harness »
    #[test]
    fn limites_de_la_confirmation() {
        let d = GOAL_DEFAULT_LIMITS;
        assert_eq!(limits_text(d.continuations, d.seconds), ("Up to 40 continuations".into(), "Up to 4 h from the start".into()));
        assert_eq!(limits_text(1, 5400), ("Up to 1 continuation".into(), "Up to 90 min from the start".into()));
    }

    /// « l'envoi : pastille, /goal, commandes, mode Plan, harness sans objectifs »
    #[test]
    fn envoi() {
        let on = GoalSendOptions { goal_mode: false, plan: false, offered: true };
        assert_eq!(goal_send("Corrige le filtre", on), GoalSend::Plain { message: "Corrige le filtre".into() });
        assert_eq!(
            goal_send(" Rends la CI verte ", GoalSendOptions { goal_mode: true, ..on }),
            GoalSend::Set { message: "/goal Rends la CI verte".into(), objective: "Rends la CI verte".into() }
        );
        assert!(matches!(goal_send("/goal Rends la CI verte", on), GoalSend::Set { objective, .. } if objective == "Rends la CI verte"));
        assert_eq!(goal_send("  ", GoalSendOptions { goal_mode: true, ..on }), GoalSend::Refused { reason: GoalRefusal::Empty, message: goal_empty() });
        assert_eq!(goal_send("/goal", on), GoalSend::Arm);
        assert_eq!(goal_send("/goal effacer", on), GoalSend::Control { message: "/goal effacer".into(), action: GoalAction::Clear });
        let plan = GoalSendOptions { plan: true, ..on };
        assert_eq!(goal_send("/goal x", plan), GoalSend::Refused { reason: GoalRefusal::Plan, message: goal_needs_execution() });
        assert!(matches!(goal_send("x", GoalSendOptions { goal_mode: true, ..plan }), GoalSend::Refused { reason: GoalRefusal::Plan, .. }));
        assert!(matches!(goal_send("/goal pause", plan), GoalSend::Control { action: GoalAction::Pause, .. }));
        let off = GoalSendOptions { offered: false, ..on };
        assert_eq!(goal_send("/goal x", off), GoalSend::Refused { reason: GoalRefusal::Unavailable, message: goal_unavailable() });
        assert!(matches!(goal_send("/goal pause", off), GoalSend::Refused { reason: GoalRefusal::Unavailable, .. }));
        assert!(goal_unavailable().contains("Development"));
        assert_eq!(goal_send("Explique /goal", off), GoalSend::Plain { message: "Explique /goal".into() });
    }

    // ---------- US29 : objectif borné et vérifié ----------

    fn state(status: GoalStatus, continuations: u32, limits: GoalStateLimits) -> GoalState {
        GoalState {
            id: "g1".into(),
            objective: "Rends la CI verte".into(),
            checks: vec!["cargo test -p inser-agents".into()],
            limits,
            status,
            reason: None,
            continuations,
            created_ms: 0,
            tokens_used: 1_200,
            claim: None,
        }
    }

    fn two() -> GoalStateLimits {
        GoalStateLimits { continuations: 2, seconds: 1_800, tokens: None }
    }

    fn definition() -> GoalDefinition {
        GoalDefinition {
            objective: " Rends la CI verte ".into(),
            checks: vec![" cargo test -p inser-agents ".into(), "  ".into()],
            limits: GoalLimits { continuations: Some(2), seconds: Some(1_800), tokens: None },
        }
    }

    fn evidence(revision: Option<&str>, passed: bool, at_ms: i64) -> GoalEvidence {
        GoalEvidence {
            goal_id: "g1".into(),
            check: "cargo test -p inser-agents".into(),
            revision: revision.map(String::from),
            passed,
            at_ms,
        }
    }

    /// « la définition : nettoyée, refusée vide ou bornée à zéro, sans mode d'autorisation »
    #[test]
    fn definition_nettoyee_et_appel_sans_mode() {
        let d = definition().normalized();
        assert_eq!(d.objective, "Rends la CI verte");
        assert_eq!(d.checks, ["cargo test -p inser-agents"]);
        assert_eq!(d.refusal(), None);
        let call = serde_json::to_value(d.call("desk-1")).unwrap();
        assert_eq!(
            call,
            serde_json::json!({"taskId":"desk-1","objective":"Rends la CI verte","checks":["cargo test -p inser-agents"],"limits":{"continuations":2,"seconds":1800}})
        );
        assert!(call.get("permissionMode").is_none() && call.get("mode").is_none());
        let empty = GoalDefinition { objective: "  ".into(), ..definition() };
        assert_eq!(empty.normalized().refusal(), Some(goal_empty()));
        let zero = GoalDefinition { limits: GoalLimits { seconds: Some(0), ..GoalLimits::default() }, ..definition() };
        assert!(zero.normalized().refusal().is_some());
        // Zéro relance : le premier tour seul, permis.
        let first_only = GoalDefinition { limits: GoalLimits { continuations: Some(0), ..GoalLimits::default() }, ..definition() };
        assert_eq!(first_only.normalized().refusal(), None);
    }

    /// « drapeau, protocole et méthodes sont trois conditions distinctes ; un ancien hôte garde la
    /// lecture et le pilotage, pas la définition »
    #[test]
    fn drapeau_protocole_et_methodes_distincts() {
        let all: HashSet<String> = ["harness_goal_set", "harness_goal_get", "harness_goal_control"].map(String::from).into();
        let caps = GoalCaps { bash: false, ready: true, flag: Some(true), protocol: Some(1), methods: Some(&all) };
        assert_eq!(goal_support(caps), GoalSupport { define: Ok(()), read: Ok(()), control: Ok(()) });
        let off = goal_support(GoalCaps { flag: Some(false), ..caps });
        assert_eq!(off.define, Err(GoalMissing::Flag));
        let no_protocol = goal_support(GoalCaps { protocol: None, ..caps });
        assert_eq!((no_protocol.define, no_protocol.control), (Err(GoalMissing::Protocol), Err(GoalMissing::Protocol)));
        // Inventaire sans la définition : lecture et pilotage restent, définition refusée.
        let old: HashSet<String> = ["harness_goal_get", "harness_goal_control"].map(String::from).into();
        let old_host = goal_support(GoalCaps { methods: Some(&old), ..caps });
        assert_eq!(old_host, GoalSupport { define: Err(GoalMissing::Method("harness_goal_set")), read: Ok(()), control: Ok(()) });
        // Sans inventaire : rien ne prouve la définition ; lecture et pilotage comme avant.
        let unknown = goal_support(GoalCaps { methods: None, flag: None, ..caps });
        assert_eq!(unknown, GoalSupport { define: Err(GoalMissing::Method("harness_goal_set")), read: Ok(()), control: Ok(()) });
        assert_eq!(goal_support(GoalCaps { ready: false, ..caps }).define, Err(GoalMissing::Disconnected));
        assert_eq!(goal_support(GoalCaps { bash: true, ..caps }).read, Err(GoalMissing::Bash));
        let texts: Vec<String> =
            [GoalMissing::Flag, GoalMissing::Protocol, GoalMissing::Method("harness_goal_set"), GoalMissing::Disconnected, GoalMissing::Bash]
                .iter()
                .map(missing_text)
                .collect();
        assert!(texts[0].contains("runtime.goal") && texts[1].contains("protocol") && texts[2].contains("harness_goal_set"));
        assert_eq!(texts.iter().collect::<HashSet<_>>().len(), 5, "{texts:?}");
    }

    /// « limites admises par l'hôte, demandes non annoncées, jetons et coût jamais présentés comme fermes »
    #[test]
    fn limites_admises_estimations_et_cout_inconnu() {
        let asked = definition().limits;
        // Avant la réponse de l'hôte : rien n'est admis.
        let rows = goal_limit_rows(Some(&asked), None, 0);
        assert!(rows.iter().all(|r| r.basis != LimitBasis::Enforced), "{rows:?}");
        let goal = state(GoalStatus::Active, 1, GoalStateLimits { continuations: 40, seconds: 1_800, tokens: None });
        let rows = goal_limit_rows(Some(&asked), Some(&goal), 600_000);
        let row = |k| rows.iter().find(|r| r.kind == k).cloned().unwrap();
        let c = row(LimitKind::Continuations);
        assert_eq!((c.requested, c.applied, c.used, c.basis), (Some(2), Some(40), Some(1), LimitBasis::Enforced));
        assert_eq!(row(LimitKind::Duration).used, Some(600));
        let tokens = row(LimitKind::Tokens);
        assert_eq!((tokens.applied, tokens.used, tokens.basis), (None, Some(1_200), LimitBasis::NotAnnounced));
        let cost = row(LimitKind::Cost);
        assert_eq!((cost.applied, cost.basis), (None, LimitBasis::Unknown));
        // L'hôte applique 40 relances pour 2 demandées : l'écart est dit.
        assert_eq!(limit_gaps(&rows), vec![LimitKind::Continuations]);
        let (label, value) = limit_row_text(&c);
        assert_eq!(label, "Continuations");
        assert!(value.contains("1 of 40") && value.contains("2 requested"), "{value}");
        let (_, cost_text) = limit_row_text(&cost);
        assert!(cost_text.contains("Unknown") && !cost_text.contains('$') && !cost_text.contains('€'), "{cost_text}");
        assert!(limit_row_text(&tokens).1.contains("No limit announced"));
        assert!(goal_cost_note().contains("no spending cap"));
    }

    /// « la borne applicable arrête les nouveaux départs : relances, durée, jetons, quota, état »
    #[test]
    fn borne_applicable_arrete_les_departs() {
        assert_eq!(goal_stop(&state(GoalStatus::Active, 1, two()), 0, false), None);
        assert_eq!(goal_stop(&state(GoalStatus::Active, 2, two()), 0, false), Some(GoalStop::ContinuationsSpent));
        assert_eq!(goal_stop(&state(GoalStatus::Paused, 2, two()), 0, false), Some(GoalStop::ContinuationsSpent));
        assert_eq!(goal_stop(&state(GoalStatus::Active, 0, two()), 1_800_000, false), Some(GoalStop::TimeSpent));
        let tokens = GoalStateLimits { tokens: Some(1_000), ..two() };
        assert_eq!(goal_stop(&state(GoalStatus::Active, 0, tokens), 0, false), Some(GoalStop::TokensSpent));
        assert_eq!(goal_stop(&state(GoalStatus::Active, 0, two()), 0, true), Some(GoalStop::QuotaReached));
        assert_eq!(goal_stop(&state(GoalStatus::Paused, 0, two()), 0, false), Some(GoalStop::Paused));
        assert_eq!(goal_stop(&state(GoalStatus::Completed, 1, two()), 0, false), Some(GoalStop::Reached));
        assert_eq!(goal_stop(&state(GoalStatus::Cleared, 1, two()), 0, false), Some(GoalStop::Cleared));
        let limited = GoalState { reason: Some("relances épuisées".into()), ..state(GoalStatus::BudgetLimited, 2, two()) };
        assert_eq!(goal_stop(&limited, 0, false), Some(GoalStop::HostLimit(Some("relances épuisées".into()))));
        assert!(stop_text(&GoalStop::QuotaReached).contains("quota"));
        assert!(stop_text(&GoalStop::ContinuationsSpent).contains("continuation"));
        assert!(stop_text(&GoalStop::HostLimit(Some("relances épuisées".into()))).contains("relances épuisées"));
    }

    /// « la preuve n'est admise que sur la révision courante ; ancienne, échouée ou absente : à vérifier »
    #[test]
    fn preuve_liee_a_la_revision() {
        let done = state(GoalStatus::Completed, 1, two());
        // Atteint selon l'hôte, sans preuve : à vérifier, jamais réussi.
        assert_eq!(goal_verdict(&done, &[], Some("r2")), GoalVerdict::ToVerify);
        assert_eq!(goal_outcome(&done, &GoalVerdict::ToVerify).1, GoalTone::Idle);
        let ev = [evidence(Some("r1"), false, 10), evidence(Some("r2"), true, 20)];
        assert_eq!(goal_verdict(&done, &ev, Some("r2")), GoalVerdict::Verified { revision: "r2".into(), at_ms: 20 });
        assert_eq!(goal_outcome(&done, &goal_verdict(&done, &ev, Some("r2"))).1, GoalTone::Ok);
        // Les fichiers ont changé depuis : la preuve devient ancienne.
        assert_eq!(goal_verdict(&done, &ev, Some("r3")), GoalVerdict::Stale { revision: "r2".into() });
        assert_ne!(goal_outcome(&done, &GoalVerdict::Stale { revision: "r2".into() }).1, GoalTone::Ok);
        // Révision courante inconnue ou preuve sans révision : à vérifier.
        assert_eq!(goal_verdict(&done, &ev, None), GoalVerdict::ToVerify);
        assert_eq!(goal_verdict(&done, &[evidence(None, true, 30)], Some("r2")), GoalVerdict::ToVerify);
        // Dernier résultat de la révision en échec.
        let failing = [evidence(Some("r2"), true, 20), evidence(Some("r2"), false, 25)];
        assert_eq!(goal_verdict(&done, &failing, Some("r2")), GoalVerdict::Failing { check: "cargo test -p inser-agents".into(), revision: "r2".into() });
        // Preuve d'un autre objectif ignorée ; objectif sans contrôle déclaré : à vérifier.
        let other = [GoalEvidence { goal_id: "g0".into(), ..evidence(Some("r2"), true, 20) }];
        assert_eq!(goal_verdict(&done, &other, Some("r2")), GoalVerdict::ToVerify);
        let unchecked = GoalState { checks: vec![], ..done.clone() };
        assert_eq!(goal_verdict(&unchecked, &ev, Some("r2")), GoalVerdict::ToVerify);
        assert_eq!(verdict_text(&GoalVerdict::ToVerify), "To verify");
        assert!(verdict_text(&GoalVerdict::Verified { revision: "r2".into(), at_ms: 20 }).contains("r2"));
    }

    /// « la reprise relit l'état réel ; un changement de cible exige un nouvel accord »
    #[test]
    fn reprise_relue_et_nouvel_accord() {
        let paused = state(GoalStatus::Paused, 1, two());
        let agreed = definition().normalized();
        assert_eq!(goal_resume_decision(Some(&paused), Some(&paused), Some(&agreed), 0, false), Ok(()));
        assert_eq!(goal_resume_decision(Some(&paused), None, Some(&agreed), 0, false), Err(GoalResumeRefusal::NoGoal));
        let running = state(GoalStatus::Active, 1, two());
        assert_eq!(goal_resume_decision(Some(&paused), Some(&running), None, 0, false), Err(GoalResumeRefusal::NotPaused(GoalStatus::Active)));
        let retargeted = GoalState { id: "g2".into(), objective: "Publie la version".into(), ..paused.clone() };
        assert_eq!(goal_resume_decision(Some(&paused), Some(&retargeted), None, 0, false), Err(GoalResumeRefusal::TargetChanged));
        // L'hôte applique plus que l'accord : nouvel accord.
        let wider = GoalState { limits: GoalStateLimits { continuations: 40, ..two() }, ..paused.clone() };
        assert_eq!(goal_resume_decision(Some(&wider), Some(&wider), Some(&agreed), 0, false), Err(GoalResumeRefusal::TargetChanged));
        // Fenêtre neuve (aucun accord en mémoire), même cible : la reprise est permise.
        assert_eq!(goal_resume_decision(None, Some(&paused), None, 0, false), Ok(()));
        let spent = state(GoalStatus::Paused, 2, two());
        assert_eq!(goal_resume_decision(Some(&spent), Some(&spent), None, 0, false), Err(GoalResumeRefusal::Stopped(GoalStop::ContinuationsSpent)));
        assert_eq!(goal_resume_decision(Some(&paused), Some(&paused), None, 0, true), Err(GoalResumeRefusal::Stopped(GoalStop::QuotaReached)));
        let texts: Vec<String> = [
            GoalResumeRefusal::NoGoal,
            GoalResumeRefusal::NotPaused(GoalStatus::Active),
            GoalResumeRefusal::TargetChanged,
            GoalResumeRefusal::Stopped(GoalStop::ContinuationsSpent),
        ]
        .iter()
        .map(resume_refusal_text)
        .collect();
        assert!(texts[2].contains("new agreement"), "{texts:?}");
    }

    /// « le formulaire : contrôles par ligne, limites entières, vide = défaut de l'hôte, refus expliqués »
    #[test]
    fn formulaire_des_champs_et_limites() {
        let fields = GoalFields {
            checks: " cargo test -p inser-agents \n\n  bun test ./a.test.ts ".into(),
            continuations: " 2 ".into(),
            minutes: "30".into(),
            tokens: String::new(),
        };
        let d = fields.definition(" Rends la CI verte ").unwrap();
        assert_eq!(d.objective, "Rends la CI verte");
        assert_eq!(d.checks, ["cargo test -p inser-agents", "bun test ./a.test.ts"]);
        assert_eq!(d.limits, GoalLimits { continuations: Some(2), seconds: Some(1_800), tokens: None });
        // Pré-rempli avec les limites du harness, jamais une borne de coût.
        let initial = GoalFields::initial();
        assert_eq!((initial.continuations.as_str(), initial.minutes.as_str(), initial.tokens.as_str()), ("40", "240", ""));
        // Vide : le défaut de l'hôte, que la relecture dira.
        let blank = GoalFields { continuations: " ".into(), minutes: String::new(), ..fields.clone() };
        assert_eq!(blank.definition("x").unwrap().limits, GoalLimits { continuations: None, seconds: None, tokens: None });
        // Zéro relance : le premier tour seul ; jetons explicites.
        let first = GoalFields { continuations: "0".into(), tokens: "50000".into(), ..fields.clone() };
        assert_eq!(first.definition("x").unwrap().limits, GoalLimits { continuations: Some(0), seconds: Some(1_800), tokens: Some(50_000) });
        // Refus : jamais une valeur devinée.
        for (bad, field) in [
            (GoalFields { continuations: "-1".into(), ..fields.clone() }, "Continuations"),
            (GoalFields { continuations: "deux".into(), ..fields.clone() }, "Continuations"),
            (GoalFields { minutes: "0".into(), ..fields.clone() }, "Duration"),
            (GoalFields { minutes: "1.5".into(), ..fields.clone() }, "Duration"),
            (GoalFields { minutes: u64::MAX.to_string(), ..fields.clone() }, "Duration"),
            (GoalFields { tokens: "0".into(), ..fields.clone() }, "Tokens"),
            (GoalFields { tokens: "beaucoup".into(), ..fields.clone() }, "Tokens"),
        ] {
            let err = bad.definition("x").unwrap_err();
            assert!(err.starts_with(field), "{err}");
        }
        assert_eq!(fields.definition("   ").unwrap_err(), goal_empty());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let err = GoalFields { continuations: "x".into(), ..fields.clone() }.definition("x").unwrap_err();
            assert!(err.starts_with("Relances"), "{err}");
        });
    }

    /// « la reprise s'accorde sur l'état montré : un hôte qui élargit ensuite exige un nouvel accord »
    #[test]
    fn accord_de_reprise_sur_l_etat_montre() {
        let shown = GoalState { limits: GoalStateLimits { continuations: 40, seconds: 1_800, tokens: Some(9_000) }, ..state(GoalStatus::Paused, 1, two()) };
        let agreed = GoalDefinition::from_state(&shown);
        assert_eq!(agreed.limits, GoalLimits { continuations: Some(40), seconds: Some(1_800), tokens: Some(9_000) });
        assert!(agreement_covers(&agreed, &shown));
        assert_eq!(goal_resume_decision(Some(&shown), Some(&shown), Some(&agreed), 0, false), Ok(()));
        // Relu plus large que l'état accordé : pas de reprise.
        let wider = GoalState { limits: GoalStateLimits { tokens: None, ..shown.limits.clone() }, ..shown.clone() };
        assert_eq!(goal_resume_decision(Some(&shown), Some(&wider), Some(&agreed), 0, false), Err(GoalResumeRefusal::TargetChanged));
    }

    /// « un objectif défini par harness_goal_set n'a pas de message /goal : sa carte se montre ailleurs »
    #[test]
    fn carte_d_un_objectif_sans_message() {
        let g = state(GoalStatus::Active, 0, two());
        let said = |text: &str| entry(Role::User, vec![Block::text(text)]);
        assert!(goal_without_message(&g, &[]));
        assert!(goal_without_message(&g, &[said("Corrige le filtre"), said("/goal Autre objectif")]));
        assert!(!goal_without_message(&g, &[said("/goal Rends la CI verte")]));
        // Un assistant qui cite la commande ne compte pas ; un objectif effacé n'a plus de carte.
        assert!(goal_without_message(&g, &[entry(Role::Assistant, vec![Block::text("/goal Rends la CI verte")])]));
        assert!(!goal_without_message(&state(GoalStatus::Cleared, 0, two()), &[]));
    }

    /// « portée des contrôles et des actions, en anglais puis en français »
    #[test]
    fn portee_des_controles_et_actions_fr_en() {
        let en = (goal_checks_scope().to_string(), control_scope(GoalAction::Pause).to_string(), control_scope(GoalAction::Clear).to_string());
        assert!(en.0.contains("does not run"), "{}", en.0);
        assert_ne!(en.1, en.2);
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert!(goal_checks_scope().contains("n’exécute pas"), "{}", goal_checks_scope());
            assert_eq!(verdict_text(&GoalVerdict::ToVerify), "À vérifier");
            assert!(goal_cost_note().contains("aucun plafond"));
            let goal = state(GoalStatus::Active, 1, GoalStateLimits { continuations: 40, seconds: 1_800, tokens: None });
            let rows = goal_limit_rows(Some(&definition().limits), Some(&goal), 0);
            let cost = rows.iter().find(|r| r.kind == LimitKind::Cost).unwrap();
            assert!(limit_row_text(cost).1.contains("Inconnu"));
            let c = rows.iter().find(|r| r.kind == LimitKind::Continuations).unwrap();
            assert!(limit_row_text(c).1.contains("1 sur 40"), "{}", limit_row_text(c).1);
            assert!(missing_text(&GoalMissing::Method("harness_goal_set")).contains("harness_goal_set"));
            assert!(stop_text(&GoalStop::QuotaReached).contains("quota"));
            assert!(resume_refusal_text(&GoalResumeRefusal::TargetChanged).contains("nouvel accord"));
        });
    }
}
