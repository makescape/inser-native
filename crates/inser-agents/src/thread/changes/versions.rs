//! US31 · T156 : versions des diffs et des contrôles. Pur.
//!
//! La version d'un diff est le dernier checkpoint du dépôt ombre de la tâche (`harness_changes`),
//! ou sa base tant qu'aucun checkpoint n'existe. `Changes.base` est la base du dépôt ombre
//! (`task.created.base`) : elle n'est jamais comparée ni associée au SHA Git de la base d'un
//! groupe de comparaison. Un contrôle garde la version sur laquelle il a tourné ; il est ancien
//! dès que la copie a une autre version, non confirmé tant que la version actuelle n'est pas relue.

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use crate::harness::{Changes, ChangesState};
use crate::new_session::comparison::short_revision;

/// La version lue d'un diff : checkpoint, base du dépôt ombre et racine de la copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffVersion {
    #[serde(default)]
    pub checkpoint: Option<String>,
    /// `task.created.base` du dépôt ombre ; distinct du SHA Git de la base du groupe.
    pub shadow_base: String,
    /// La racine sur laquelle l'hôte a calculé le diff.
    pub root: String,
}

impl DiffVersion {
    /// L'identité de la version : le checkpoint, sinon la base du dépôt ombre.
    pub fn key(&self) -> &str {
        self.checkpoint.as_deref().filter(|c| !c.is_empty()).unwrap_or(&self.shadow_base)
    }
}

/// La version d'un aperçu prêt ; aucune autrement.
pub fn diff_version(changes: &Changes) -> Option<DiffVersion> {
    (changes.state == ChangesState::Ready && !changes.base.is_empty()).then(|| DiffVersion {
        checkpoint: changes.checkpoint.clone(),
        shadow_base: changes.base.clone(),
        root: changes.repo.clone(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckOutcome {
    Passed,
    Failed,
    /// La commande n'a pas pu aller au bout.
    Error,
}

impl CheckOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => tr("Passed", "Réussi"),
            Self::Failed => tr("Failed", "Échoué"),
            Self::Error => tr("Couldn’t finish", "Inachevé"),
        }
    }
}

/// Qui a produit la preuve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProofOrigin {
    /// Relevée par l'hôte sur la copie.
    Host,
    /// Simulée localement (fixture ou test) : jamais présentée comme une exécution réelle.
    LocalSimulation,
}

impl ProofOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Host => tr("reported by the host", "relevé par l’hôte"),
            Self::LocalSimulation => tr("local simulation", "simulation locale"),
        }
    }
}

/// Un contrôle exécuté sur une version précise d'une tentative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRun {
    pub command: String,
    pub environment: String,
    /// La version du diff ([`DiffVersion::key`]) sur laquelle il a tourné.
    pub ran_on: String,
    pub outcome: CheckOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub recorded_at_ms: i64,
    pub origin: ProofOrigin,
    /// Résumé du résultat, tel que relevé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

fn normalized(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl CheckRun {
    /// Commande, environnement et version renseignés.
    pub fn complete(&self) -> bool {
        !self.command.trim().is_empty() && !self.environment.trim().is_empty() && !self.ran_on.trim().is_empty()
    }

    pub fn command_key(&self) -> (String, String) {
        (normalized(&self.command), self.environment.trim().to_string())
    }
}

/// Même commande et même environnement.
pub fn same_command(a: &CheckRun, b: &CheckRun) -> bool {
    a.command_key() == b.command_key()
}

/// Ce qu'un contrôle vaut pour la version actuelle de la copie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckStatus {
    NotRun,
    Current,
    /// La copie a changé depuis le contrôle.
    Stale { ran_on: String, now: String },
    /// La version actuelle n'a pas encore été relue.
    Unconfirmed { ran_on: String },
}

impl CheckStatus {
    pub fn label(&self) -> String {
        match self {
            Self::NotRun => tr("Not run", "Non exécuté").into(),
            Self::Current => tr("Matches the current version", "Sur la version actuelle").into(),
            Self::Stale { ran_on, now } => tr_format!(
                "Outdated: ran on {}, the copy is now at {}",
                "Ancien : exécuté sur {}, la copie est maintenant à {}",
                short_revision(ran_on),
                short_revision(now)
            ),
            Self::Unconfirmed { ran_on } => tr_format!(
                "Ran on {}; current version not read yet",
                "Exécuté sur {} ; version actuelle pas encore relue",
                short_revision(ran_on)
            ),
        }
    }
}

/// L'état du contrôle `check` face à la version actuelle `now` (`None` : non relue).
pub fn check_status(check: Option<&CheckRun>, now: Option<&DiffVersion>) -> CheckStatus {
    let Some(check) = check else { return CheckStatus::NotRun };
    match now {
        None => CheckStatus::Unconfirmed { ran_on: check.ran_on.clone() },
        Some(now) if now.key() == check.ran_on => CheckStatus::Current,
        Some(now) => CheckStatus::Stale { ran_on: check.ran_on.clone(), now: now.key().to_string() },
    }
}

/// Les contrôles d'un groupe portent-ils la même commande dans le même environnement ?
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAgreement {
    None,
    Same { command: String, environment: String },
    Different,
}

pub fn agreement<'a>(runs: impl IntoIterator<Item = &'a CheckRun>) -> CommandAgreement {
    let mut first: Option<(String, String)> = None;
    for run in runs {
        match &first {
            None => first = Some(run.command_key()),
            Some(key) if *key != run.command_key() => return CommandAgreement::Different,
            Some(_) => {}
        }
    }
    match first {
        None => CommandAgreement::None,
        Some((command, environment)) => CommandAgreement::Same { command, environment },
    }
}

// --- Contrôles relevés par l'hôte (`goal.checked`) --------------------------------------------
//
// L'hôte enregistre, sur la tâche et sans tour, `{ id, ok, tree, results: [{ command, status,
// exitCode, durationMs, output }] }`, ou `{ id, ok: false, skipped: true, tree }` sans résultats.
// `tree` est l'arbre Git testé : les checkpoints (`checkpoint.created`, `.before_turn`,
// `.restored`) portent un commit, jamais cet arbre. Faute de lien démontré entre les deux, un
// contrôle relevé reste une observation sur sa propre révision : jamais un [`CheckRun`], jamais
// « sur la version actuelle », jamais classé. La sortie n'est jamais lue ni gardée ; la commande
// est expurgée des valeurs qui se lisent comme des secrets et bornée.

/// Le type d'événement des contrôles d'un objectif.
pub const GOAL_CHECKED: &str = "goal.checked";
/// Les événements qui enregistrent une autre copie (un commit) après un contrôle.
pub const CHECKPOINT_MOVES: [&str; 2] = ["checkpoint.created", "checkpoint.restored"];

const COMMAND_MAX: usize = 160;
const RESULTS_MAX: usize = 16;
const ID_MAX: usize = 120;

/// Le verdict d'un contrôle relevé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostVerdict {
    Passed,
    Failed,
    /// L'hôte a ignoré le contrôle : prouvé non exécuté.
    Skipped,
    /// Charge coupée par le journal avant le verdict.
    Unreadable,
}

impl HostVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => tr("Passed", "Réussi"),
            Self::Failed => tr("Failed", "Échoué"),
            Self::Skipped => tr("Not run (skipped by the host)", "Non exécuté (ignoré par l’hôte)"),
            Self::Unreadable => tr("Result cut in the journal", "Résultat coupé dans le journal"),
        }
    }
}

/// L'état d'une commande du contrôle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandStatus {
    Succeeded,
    Failed,
    /// Un autre état (délai, erreur…) : montré tel quel, sans être pris pour un échec ou une réussite.
    Other,
}

impl CommandStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Succeeded => tr("succeeded", "réussie"),
            Self::Failed => tr("failed", "échouée"),
            Self::Other => tr("other state", "autre état"),
        }
    }
}

/// Une commande du contrôle, sans sa sortie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCommand {
    /// Expurgée et bornée ; `None` : non relevée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Des valeurs de la commande ont été masquées.
    #[serde(default)]
    pub masked: bool,
    pub status: CommandStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

fn host_origin() -> ProofOrigin {
    ProofOrigin::Host
}

/// Un contrôle relevé dans le journal de la tâche, sur sa propre révision (l'arbre testé).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCheck {
    pub seq: i64,
    pub ts_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    /// L'arbre Git testé ; jamais assimilé à un checkpoint ni à la version d'un diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    pub verdict: HostVerdict,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<HostCommand>,
    /// Des résultats manquent : charge coupée par le journal ou liste bornée.
    #[serde(default)]
    pub cut: bool,
    /// La séquence du premier checkpoint enregistré ensuite sur la tâche.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followed_by: Option<i64>,
    #[serde(default = "host_origin")]
    pub origin: ProofOrigin,
}

impl HostCheck {
    /// La durée totale des commandes, si chacune est mesurée.
    pub fn duration_ms(&self) -> Option<u64> {
        if self.results.is_empty() {
            return None;
        }
        self.results.iter().map(|r| r.duration_ms).sum()
    }
}

fn bounded(text: &str, max: usize) -> String {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.chars().count() <= max {
        return clean.to_string();
    }
    let mut cut: String = clean.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// La commande expurgée et bornée, et si des valeurs ont été masquées.
fn protect(command: &str) -> (String, bool) {
    let (masked, n) = crate::compose::excerpts::mask(&bounded(command, usize::MAX));
    (bounded(&masked, COMMAND_MAX), n > 0)
}

fn tree_of(text: String) -> Option<String> {
    let t = text.trim();
    (4..=64).contains(&t.len()).then_some(t).filter(|t| t.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_ascii_lowercase)
}

fn command_of(v: &serde_json::Value) -> HostCommand {
    let (command, masked) = match v.get("command").and_then(serde_json::Value::as_str).filter(|c| !c.trim().is_empty()) {
        Some(c) => {
            let (c, m) = protect(c);
            (Some(c), m)
        }
        None => (None, false),
    };
    let status = match v.get("status").and_then(serde_json::Value::as_str) {
        Some("succeeded") => CommandStatus::Succeeded,
        Some("failed") => CommandStatus::Failed,
        _ => CommandStatus::Other,
    };
    HostCommand {
        command,
        masked,
        status,
        exit_code: v.get("exitCode").and_then(serde_json::Value::as_i64),
        duration_ms: v.get("durationMs").and_then(serde_json::Value::as_u64),
    }
}

/// Le contrôle porté par un événement `goal.checked`, même coupé ; `None` pour tout autre événement.
pub fn host_check(event: &crate::harness::JournalEvent) -> Option<HostCheck> {
    use crate::review::folder::{flag_field, text_field};
    if event.kind != GOAL_CHECKED {
        return None;
    }
    let p = &event.payload;
    let whole = p.get("truncated").is_none_or(|t| !t.is_string()) || p.contains_key("ok") || p.contains_key("skipped");
    let verdict = match (flag_field(p, "skipped"), flag_field(p, "ok")) {
        (Some(true), _) => HostVerdict::Skipped,
        (_, Some(true)) => HostVerdict::Passed,
        (_, Some(false)) => HostVerdict::Failed,
        _ => HostVerdict::Unreadable,
    };
    let listed = whole.then(|| p.get("results").and_then(serde_json::Value::as_array)).flatten();
    let results: Vec<HostCommand> = listed.into_iter().flatten().take(RESULTS_MAX).map(command_of).collect();
    let cut = !whole || listed.is_some_and(|l| l.len() > RESULTS_MAX);
    Some(HostCheck {
        seq: event.seq,
        ts_ms: event.ts_ms,
        goal_id: text_field(p, "id").map(|id| bounded(&id, ID_MAX)).filter(|id| !id.is_empty()),
        tree: text_field(p, "tree").and_then(tree_of),
        verdict,
        results,
        cut,
        followed_by: None,
        origin: ProofOrigin::Host,
    })
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
