//! US33 · T166 : libellés de l'assemblage vérifié, en anglais puis en français. La vue
//! (`inser-agents-ui`, onglet Mission) ne fait que les afficher.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::flow::{CheckState, FlowStatus, Uncertainty};
use super::proposal::{Blocker, Proposal};
use crate::harness::assembly::{AttemptOutcome, AttemptView, LimitOffer, LimitUnit};

/// Les 12 premiers caractères d'une empreinte ou d'un point.
pub fn short(digest: &str) -> &str {
    match digest.char_indices().nth(12) {
        Some((i, _)) => &digest[..i],
        None => digest,
    }
}

pub fn heading() -> &'static str {
    tr("Verified assembly", "Assemblage vérifié")
}

pub fn status_label(status: &FlowStatus) -> String {
    match status {
        FlowStatus::Manual => tr("Manual mode", "Mode manuel").into(),
        FlowStatus::Loading => tr("Reading the mission…", "Lecture de la mission…").into(),
        FlowStatus::Blocked => tr("Blocked: dependents can’t start", "Bloquée : les dépendants ne peuvent pas démarrer").into(),
        FlowStatus::AwaitingAgreement => tr("Review and validate the proposal", "Relis puis valide la proposition").into(),
        FlowStatus::Agreed => tr("Validated: ready to assemble in a review copy", "Validée : prête à assembler dans une copie de revue").into(),
        FlowStatus::Uncertain(u) => uncertainty_label(u),
        FlowStatus::Copied => tr("Copy assembled: checks pending", "Copie assemblée : contrôles à exécuter").into(),
        FlowStatus::CheckFailed => tr("Checks failed on the copy: dependents stay blocked", "Contrôles en échec sur la copie : les dépendants restent bloqués").into(),
        FlowStatus::Verified => tr("Copy verified: dependents can start on it", "Copie vérifiée : les dépendants peuvent y démarrer").into(),
        FlowStatus::Admitted => tr("Dependents started on the verified copy", "Dépendants démarrés sur la copie vérifiée").into(),
    }
}

pub fn uncertainty_label(u: &Uncertainty) -> String {
    match u {
        Uncertainty::Lost => tr(
            "The host response was lost after the request. Recheck the copy: nothing will be assembled again.",
            "La réponse de l’hôte s’est perdue après la demande. Relis la copie : rien ne sera assemblé une seconde fois.",
        )
        .into(),
        Uncertainty::IncompleteReceipt => tr(
            "The host receipt is incomplete. Recheck the copy before going further.",
            "Le reçu de l’hôte est incomplet. Relis la copie avant d’aller plus loin.",
        )
        .into(),
        Uncertainty::Mismatch(why) => tr_format!(
            "The host receipt doesn’t match the proposal ({why}). Recheck the copy.",
            "Le reçu de l’hôte ne correspond pas à la proposition ({why}). Relis la copie."
        ),
        Uncertainty::Pending => tr("The host is still assembling. Recheck later.", "L’hôte assemble encore. Relis plus tard.").into(),
    }
}

pub fn proposal_label(p: &Proposal) -> String {
    let (version, digest) = (p.version(), short(p.digest()));
    match p.supersedes() {
        Some(old) => tr_format!(
            "Proposal v{version} · digest {digest} · replaces v{old}",
            "Proposition v{version} · empreinte {digest} · remplace v{old}"
        ),
        None => tr_format!("Proposal v{version} · digest {digest}", "Proposition v{version} · empreinte {digest}"),
    }
}

pub fn superseded_label(version: u32, by: u32) -> String {
    tr_format!("Proposal v{version} · obsolete, replaced by v{by}", "Proposition v{version} · caduque, remplacée par v{by}")
}

fn title_of<'a>(p: &'a Proposal, node: &'a str, titles: &'a [(String, String)]) -> &'a str {
    titles.iter().find(|(id, _)| id == node).map(|(_, t)| t.as_str()).or_else(|| p.retained().iter().find(|r| r.node == node).map(|r| r.title.as_str())).unwrap_or(node)
}

pub fn prerequisites_label(p: &Proposal, index: usize, titles: &[(String, String)]) -> Option<String> {
    let pre = p.prerequisites().get(index)?;
    let names = pre.after.iter().map(|n| title_of(p, n, titles)).collect::<Vec<_>>().join(", ");
    let title = &pre.title;
    Some(tr_format!("{title} after {names}", "{title} après {names}"))
}

pub fn outcome_label(o: &AttemptOutcome) -> String {
    match o {
        AttemptOutcome::Running => tr("running", "en cours").into(),
        AttemptOutcome::Succeeded => tr("succeeded", "réussie").into(),
        AttemptOutcome::Failed { reason } => tr_format!("failed: {reason}", "échouée : {reason}"),
        AttemptOutcome::OverLimit { limit } => tr_format!("limit reached: {limit}", "borne atteinte : {limit}"),
    }
}

/// Une tentative, retenue ou précédente (toujours lisible).
pub fn attempt_label(title: &str, a: &AttemptView, retained: bool) -> String {
    let (n, outcome) = (a.attempt, outcome_label(&a.outcome));
    let point = a.checkpoint.as_deref().map(short).unwrap_or("—");
    if retained {
        tr_format!("{title} · attempt {n} · {outcome} · point {point} · retained", "{title} · tentative {n} · {outcome} · point {point} · retenue")
    } else {
        tr_format!("{title} · attempt {n} · {outcome} · point {point} · previous attempt", "{title} · tentative {n} · {outcome} · point {point} · tentative précédente")
    }
}

fn unit_label(u: &LimitUnit) -> String {
    match u {
        LimitUnit::Tokens => tr("tokens", "jetons").into(),
        LimitUnit::Seconds => tr("seconds", "secondes").into(),
        LimitUnit::Continuations => tr("continuations", "continuations").into(),
        LimitUnit::Money { currency } => currency.clone(),
    }
}

pub fn limit_label(l: &LimitOffer) -> String {
    let name = &l.name;
    let ceiling = match l.ceiling {
        Some(c) => tr_format!("≤ {c} {}", "≤ {c} {}", unit_label(&l.unit)),
        None => tr("unknown ceiling", "plafond inconnu").into(),
    };
    let firm = if l.firm().is_some() { tr("guaranteed", "garanti") } else { tr("not guaranteed", "non garanti") };
    let need = if l.mandatory { tr("required", "obligatoire") } else { tr("optional", "facultatif") };
    format!("{name} · {ceiling} · {firm} · {need}")
}

pub fn blocker_label(b: &Blocker) -> String {
    match b {
        Blocker::Cycle { nodes } => {
            let nodes = nodes.join(" → ");
            tr_format!("The plan has a dependency cycle: {nodes}.", "Le plan contient un cycle de dépendances : {nodes}.")
        }
        Blocker::UnknownPrerequisite { node, missing } => {
            tr_format!("{node} depends on an unknown step: {missing}.", "{node} dépend d’une étape inconnue : {missing}.")
        }
        Blocker::NoDependent => tr("No step depends on these contributions.", "Aucune étape ne dépend de ces contributions.").into(),
        Blocker::MissingAttempt { node } => tr_format!("{node} has no attempt yet.", "{node} n’a encore aucune tentative."),
        Blocker::NotSucceeded { node, attempt, outcome } => {
            let outcome = outcome_label(outcome);
            tr_format!("{node} attempt {attempt} {outcome}.", "{node} tentative {attempt} {outcome}.")
        }
        Blocker::BaseMismatch { node, attempt } => {
            tr_format!("{node} attempt {attempt} worked on another base.", "{node} tentative {attempt} a travaillé sur une autre base.")
        }
        Blocker::MissingCheckpoint { node, attempt } => {
            tr_format!("{node} attempt {attempt} has no final point.", "{node} tentative {attempt} n’a pas de point final.")
        }
        Blocker::Conflict(c) => {
            let (path, line, nodes) = (&c.path, c.line, c.nodes.join(", "));
            tr_format!("Conflict in {path} at line {line} between {nodes}.", "Conflit dans {path} à la ligne {line} entre {nodes}.")
        }
        Blocker::TooLarge { path } => tr_format!("{path} is too large to compare.", "{path} est trop volumineux pour être comparé."),
        Blocker::NoChecks => tr("No check is planned on the copy: nothing could prove it.", "Aucun contrôle n’est prévu sur la copie : rien ne pourrait la prouver.").into(),
        Blocker::LimitUnavailable { name } => tr_format!(
            "Required limit {name} is unknown or not guaranteed by the host.",
            "Le plafond obligatoire {name} est inconnu ou non garanti par l’hôte."
        ),
    }
}

pub fn check_label(name: &str, command: &str, state: &CheckState) -> String {
    match state {
        CheckState::NotRun => tr_format!("{name} ({command}): not run on the copy", "{name} ({command}) : non exécuté sur la copie"),
        CheckState::Passed(p) => {
            let copy = short(&p.copy_digest);
            tr_format!("{name} ({command}): passed on copy {copy}", "{name} ({command}) : réussi sur la copie {copy}")
        }
        CheckState::Failed(p) => {
            let (copy, summary) = (short(&p.copy_digest), &p.summary);
            tr_format!("{name} ({command}): failed on copy {copy}: {summary}", "{name} ({command}) : en échec sur la copie {copy} : {summary}")
        }
        CheckState::Obsolete(p) => {
            let copy = short(&p.copy_digest);
            tr_format!("{name} ({command}): obsolete, proved copy {copy} only", "{name} ({command}) : obsolète, ne prouvait que la copie {copy}")
        }
    }
}

pub fn proof_label(title: &str, attempt: u32, checkpoint: &str, digest: &str) -> String {
    let (point, digest) = (short(checkpoint), short(digest));
    tr_format!("Proof · {title} · attempt {attempt} · point {point} · files {digest}", "Preuve · {title} · tentative {attempt} · point {point} · fichiers {digest}")
}

pub fn copy_label(path: &str, digest: &str, recovered: bool) -> String {
    let digest = short(digest);
    if recovered {
        tr_format!(
            "Review copy {path} · digest {digest} · found again by reading, not recreated · project unchanged",
            "Copie de revue {path} · empreinte {digest} · retrouvée par lecture, non recréée · projet inchangé"
        )
    } else {
        tr_format!("Review copy {path} · digest {digest} · project unchanged", "Copie de revue {path} · empreinte {digest} · projet inchangé")
    }
}

pub fn dependent_label(title: &str, started: Option<&str>, reason: Option<String>) -> String {
    match (started, reason) {
        (Some(task), _) => tr_format!("{title} · started on the verified copy ({task})", "{title} · démarrée sur la copie vérifiée ({task})"),
        (None, Some(reason)) => tr_format!("{title} · blocked: {reason}", "{title} · bloquée : {reason}"),
        (None, None) => tr_format!("{title} · can start on the verified copy", "{title} · peut démarrer sur la copie vérifiée"),
    }
}

pub fn isolation_note() -> &'static str {
    tr(
        "Assembly happens in an isolated review copy. The project and the contributions stay unchanged.",
        "L’assemblage se fait dans une copie de revue isolée. Le projet et les contributions restent inchangés.",
    )
}

/// Le mode manuel des hôtes réels : explicite, sans renvoi à une méthode retirée.
pub fn manual_lines() -> [&'static str; 5] {
    [
        tr(
            "This host doesn’t offer verified assembly. Nothing was sent, and dependent steps don’t start on their own.",
            "Cet hôte n’offre pas l’assemblage vérifié. Rien n’a été envoyé et les étapes dépendantes ne démarrent pas seules.",
        ),
        tr("1. Open each contributor’s session and review its changes.", "1. Ouvre la session de chaque contributeur et relis ses changements."),
        tr("2. Combine them in a separate review copy, never in the project.", "2. Réunis-les dans une copie de revue séparée, jamais dans le projet."),
        tr("3. Run your checks on that copy.", "3. Lance tes contrôles sur cette copie."),
        tr("4. Start the dependent step only on the checked copy.", "4. Démarre l’étape dépendante uniquement sur la copie contrôlée."),
    ]
}

pub fn manual_node_label(title: &str, checkpoint: Option<&str>) -> String {
    match checkpoint {
        Some(c) => {
            let c = short(c);
            tr_format!("{title} · accepted checkpoint {c}", "{title} · checkpoint accepté {c}")
        }
        None => tr_format!("{title} · no accepted checkpoint yet", "{title} · aucun checkpoint accepté pour l’instant"),
    }
}

// Boutons.
pub fn agree_label(version: u32) -> String {
    tr_format!("Validate proposal v{version}", "Valider la proposition v{version}")
}
pub fn assemble_label() -> &'static str {
    tr("Assemble in a review copy", "Assembler dans une copie de revue")
}
pub fn reconcile_label() -> &'static str {
    tr("Recheck the copy", "Relire la copie")
}
pub fn checks_label() -> &'static str {
    tr("Run checks on the copy", "Lancer les contrôles sur la copie")
}
pub fn admit_label(title: &str) -> String {
    tr_format!("Start {title} on the verified copy", "Démarrer {title} sur la copie vérifiée")
}
pub fn retry_label(title: &str) -> String {
    tr_format!("Request a new attempt of {title}", "Demander une nouvelle tentative de {title}")
}
pub fn refresh_label() -> &'static str {
    tr("Reread the mission", "Relire la mission")
}

#[cfg(test)]
mod tests {
    use inser_core::i18n::{Language, with_language};

    use super::*;

    #[test]
    fn assembly_libelles_anglais_puis_francais() {
        assert_eq!(status_label(&FlowStatus::Blocked), "Blocked: dependents can’t start");
        assert_eq!(agree_label(2), "Validate proposal v2");
        assert!(manual_lines()[0].contains("Nothing was sent"));
        let offer = LimitOffer { name: "cost".into(), unit: LimitUnit::Money { currency: "EUR".into() }, ceiling: None, mandatory: false, guaranteed: false };
        assert_eq!(limit_label(&offer), "cost · unknown ceiling · not guaranteed · optional");
        with_language(Language::French, || {
            assert_eq!(status_label(&FlowStatus::Blocked), "Bloquée : les dépendants ne peuvent pas démarrer");
            assert_eq!(agree_label(2), "Valider la proposition v2");
            assert_eq!(limit_label(&offer), "cost · plafond inconnu · non garanti · facultatif");
            assert!(manual_lines()[0].contains("Rien n’a été envoyé"));
            assert_eq!(
                blocker_label(&Blocker::Conflict(super::super::merge::FileConflict { path: "src/lib.rs".into(), nodes: vec!["a".into(), "b".into()], line: 2 })),
                "Conflit dans src/lib.rs à la ligne 2 entre a, b."
            );
        });
        for line in manual_lines() {
            assert!(!line.contains("harness_") && !line.contains("plan.auto"), "{line}");
        }
    }
}
