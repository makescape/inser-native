//! La mission scénarisée du mock (port de `harness/mockMission.ts`), pour essayer l'inspecteur et
//! l'assemblage sans quota : une consigne qui parle de mission ou de travailleurs, dans une
//! session en worktree avec le réglage « Travailleurs ». Le coordinateur déclare un plan de trois
//! tâches (`schema`, puis `export` et `tests`), puis lance un travailleur seul qui ne démarre pas.
//! Le travailleur d'`export` écrit un chemin protégé : il demande une autorisation dans tous les
//! modes. « réponse perdue » perd la réponse du premier assemblage (écrit quand même).

use inser_core::i18n::tr;
use inser_core::tr_format;

/// Le double des appels d'opérateur (`harness_mission_state`, `harness_mission_decide`), posé
/// par remplacement de méthodes, pour les essais sans coût de DEV-INS-8.
pub mod operator;
/// Le double à la forme du Kernel de référence (orcharness 0.6.1 et 0.6.8) : vue projetée,
/// décision stricte, refus textuels du Kernel (DEV-INS-8, AC-5.2 à AC-5.8).
pub mod kernel;

use std::sync::LazyLock;

use regex::Regex;

use super::fixtures::MockRepo;

/// US28 : le double typé du contrôle des départs (`harness::mock::mission::departures`).
#[path = "departures.rs"]
pub mod departures;

/// Une consigne qui demande une mission.
pub static MISSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)mission|travailleurs?|plan_tasks|spawn_task").expect("motif"));

/// Le premier assemblage perd sa réponse.
pub static LOST_ANSWER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)r[ée]ponse perdue").expect("motif"));

/// Une tâche du plan simulé : ce que son travailleur écrit, et s'il demande une autorisation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockNode {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub after: Vec<String>,
    pub file: String,
    pub asks: bool,
}

/// Le chemin protégé qu'écrit le travailleur d'`export` (toujours sur carte, `fs.write`).
pub const PROTECTED_PATH: &str = ".github/workflows/export.yml";

/// Les trois tâches du plan, sur les fichiers du dépôt simulé.
pub fn mission_nodes(repo: &MockRepo) -> Vec<MockNode> {
    let first = repo.files.first().cloned().unwrap_or_default();
    let second = repo.files.get(1).cloned().unwrap_or_else(|| first.clone());
    let third = repo.files.get(2).cloned().unwrap_or_else(|| second.clone());
    vec![
        MockNode {
            id: "schema".into(),
            title: tr("Data schema", "Schéma des données").into(),
            prompt: tr_format!(
                "Add the field needed for export to the schema of {} in `{first}`.",
                "Ajoute au schéma de {} le champ dont l'export a besoin, dans `{first}`.",
                repo.name
            ),
            after: vec![],
            file: first.clone(),
            asks: false,
        },
        MockNode {
            id: "export".into(),
            title: tr("Export route", "Route d'export").into(),
            prompt: tr_format!(
                "Write the export route in `{second}` and the CI check in `{PROTECTED_PATH}`.",
                "Écris la route d'export dans `{second}`, et le contrôle de CI dans `{PROTECTED_PATH}`."
            ),
            after: vec!["schema".into()],
            file: second,
            asks: true,
        },
        MockNode {
            id: "tests".into(),
            title: tr("Export tests", "Tests de l'export").into(),
            prompt: tr_format!("Cover the empty and normal export cases in `{third}`.", "Couvre l'export dans `{third}` : cas vide, cas nominal."),
            after: vec!["schema".into()],
            file: third,
            asks: false,
        },
    ]
}

/// Le travailleur lancé seul par `spawn_task`, qui ne démarre pas.
pub struct Solo {
    pub title: &'static str,
    pub prompt: &'static str,
    pub error: &'static str,
}

pub fn solo() -> Solo {
    Solo {
        title: tr("Performance audit", "Audit des performances"),
        prompt: tr(
            "Time the export of 10,000 rows and suggest an optimization.",
            "Mesure le temps de l'export sur 10 000 lignes et propose une optimisation.",
        ),
        error: tr(
            "The worker engine could not start because the account usage limit was reached",
            "le moteur du travailleur n'a pas démarré : limite d'usage du compte atteinte",
        ),
    }
}
