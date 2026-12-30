//! US15 · AC-15.3 · Ce que dit la seule création du brouillon : la demande, l'aperçu, les
//! garanties et limites montrées avant l'accord, puis l'issue. Pur ; l'envoi vit dans
//! `inser_core::session_panel::publication::draft`, qui relit tout au clic.

use std::path::PathBuf;

use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_link::PrSnapshot;
use inser_core::session_panel::publication::draft::TITLE_MAX;
pub use inser_core::session_panel::publication::draft::{DraftOutcome, DraftPlan, DraftRefusal, DraftRequest};
use inser_core::session_panel::publication::{HeadState, PublishReceipt, Reconciled};
use inser_core::forge_format as tr_format;

use super::super::copy::short;
use super::plural_files;

/// Une ligne de l'aperçu : ce qui sera envoyé, ou ce qui le justifie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewLine {
    pub label: &'static str,
    pub text: String,
}

/// La demande d'aperçu, seulement après une absence prouvée (compte lu) et dans le dossier exact
/// de la session. Titre : celui de la session, sinon la branche ; corps : un texte explicite.
pub fn draft_request(
    folder: Option<PathBuf>,
    receipt: &PublishReceipt,
    reconciled: &Reconciled,
    session_title: &str,
) -> Option<DraftRequest> {
    let Reconciled::Absent { account, .. } = reconciled else { return None };
    let folder = folder?;
    let cleaned: String = session_title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let title = if cleaned.is_empty() { receipt.branch.clone() } else { cleaned };
    Some(DraftRequest {
        folder: Some(folder),
        receipt: receipt.clone(),
        account: account.clone(),
        title: title.chars().take(TITLE_MAX).collect(),
        body: tr_format!(
            "Draft opened from Inser for a branch already pushed (commit {}, {}).",
            "Brouillon ouvert depuis Inser pour une branche déjà poussée (commit {}, {}).",
            short(&receipt.commit),
            plural_files(receipt.files)
        ),
        ready: false,
    })
}

fn visibility_word(visibility: &str) -> String {
    match visibility {
        "private" => tr("private", "privé").into(),
        "internal" => tr("internal", "interne").into(),
        "public" => tr("public", "public").into(),
        other => other.to_string(),
    }
}

/// FR-015 · Dépôt, destination et source, commit, fichiers, visibilité, compte, texte envoyé.
pub fn draft_preview(plan: &DraftPlan) -> Vec<PreviewLine> {
    let ahead = match plan.ahead_by {
        1 => tr("1 commit ahead", "1 commit d’avance").to_string(),
        n => tr_format!("{n} commits ahead", "{n} commits d’avance"),
    };
    let line = |label: &'static str, text: String| PreviewLine { label, text };
    vec![
        line(tr("Repository", "Dépôt"), tr_format!("{}/{} on github.com", "{}/{} sur github.com", plan.owner, plan.repo)),
        line(tr("Destination", "Destination"), format!("{} ← {}", plan.base, plan.head)),
        line(
            tr("Commit", "Commit"),
            tr_format!("{} · already pushed · {}", "{} · déjà poussé · {}", short(&plan.commit), ahead),
        ),
        line(tr("Files", "Fichiers"), plural_files(plan.files)),
        line(tr("Visibility", "Visibilité"), visibility_word(&plan.visibility)),
        line(tr("Account", "Compte"), plan.account.clone()),
        line(tr("Title", "Titre"), plan.title.clone()),
        line(
            tr("Description", "Description"),
            if plan.body.is_empty() { tr("(empty)", "(vide)").into() } else { plan.body.clone() },
        ),
    ]
}

/// Effets, garanties et limites, dits avant l'accord.
pub fn draft_effects(plan: &DraftPlan) -> Vec<String> {
    vec![
        tr_format!(
            "Sends one request to GitHub: a draft pull request from {} into {} on {}/{}, visible to whoever can see this {} repository.",
            "Envoie une seule requête à GitHub : une pull request brouillon de {} vers {} sur {}/{}, visible de qui voit ce dépôt {}.",
            plan.head,
            plan.base,
            plan.owner,
            plan.repo,
            visibility_word(&plan.visibility)
        ),
        tr(
            "No commit, no push, no change to local files or branches; publishing isn’t run again.",
            "Aucun commit, aucun push, aucun changement des fichiers ou des branches locales ; la publication n’est pas relancée.",
        )
        .into(),
        tr(
            "Sent only if, at the click, the account, visibility, branch head, destination and text are still those shown, and GitHub still has no pull request for this branch (closed ones included).",
            "Envoyée seulement si, au clic, compte, visibilité, tête de branche, destination et texte sont toujours ceux montrés, et si GitHub n’a toujours aucune pull request pour cette branche (fermées comprises).",
        )
        .into(),
        tr(
            "Announced only once read back on GitHub. If GitHub doesn’t answer, nothing is sent again: Inser searches for the pull request first.",
            "Annoncée seulement une fois relue sur GitHub. Si GitHub ne répond pas, rien n’est renvoyé : Inser cherche d’abord la pull request.",
        )
        .into(),
        tr(
            "It opens as a draft. Once linked to the session, its section offers “Mark as ready for review”. Updating the published branch stays unavailable.",
            "Elle s’ouvre en brouillon. Une fois liée à la session, sa section propose « Marquer comme prête pour la revue ». Mettre à jour la branche publiée reste indisponible.",
        )
        .into(),
    ]
}

fn state_word(s: &PrSnapshot) -> &'static str {
    match (s.state.as_str(), s.is_draft) {
        ("OPEN", true) => tr("draft", "brouillon"),
        ("OPEN", false) => tr("ready for review", "prête pour la revue"),
        ("MERGED", _) => tr("merged", "fusionnée"),
        _ => tr("closed", "fermée"),
    }
}

/// Le message de l'issue ; vrai : une erreur. Seule une PR relue est nommée.
pub fn draft_outcome(outcome: &DraftOutcome) -> (String, bool) {
    match outcome {
        DraftOutcome::Created(s) => (
            tr_format!(
                "{} created as a draft and read back on GitHub · latest remote commit {}.",
                "{} créée en brouillon et relue sur GitHub · dernier commit distant {}.",
                s.pr.label(),
                s.short_sha()
            ),
            false,
        ),
        DraftOutcome::Found(s) => (
            tr_format!(
                "{} already exists for this branch ({}) · latest remote commit {}. Nothing was sent again.",
                "{} existe déjà pour cette branche ({}) · dernier commit distant {}. Rien n’a été renvoyé.",
                s.pr.label(),
                state_word(s),
                s.short_sha()
            ),
            false,
        ),
        DraftOutcome::Several(list) => (
            tr_format!(
                "{} pull requests use this branch. Nothing was sent: link the right one from the Pull request section.",
                "{} pull requests utilisent cette branche. Rien n’est parti : lie la bonne depuis la section Pull request.",
                list.len()
            ),
            true,
        ),
        DraftOutcome::NotCreated(e)
        | DraftOutcome::Uncertain(e)
        | DraftOutcome::Changed(e)
        | DraftOutcome::Refused(e) => (e.clone(), true),
        DraftOutcome::Busy => (
            tr(
                "A creation for this branch is already in progress. Nothing was sent.",
                "Une création pour cette branche est déjà en cours. Rien n’est parti.",
            )
            .into(),
            true,
        ),
    }
}

/// Ce que la fiche peut affirmer après l'issue : la PR relue, ou rien (une nouvelle lecture).
pub fn draft_reconciled(outcome: &DraftOutcome, receipt: &PublishReceipt) -> Option<Reconciled> {
    match outcome {
        DraftOutcome::Created(s) | DraftOutcome::Found(s) => {
            let (remote, local) = (s.head_sha.to_ascii_lowercase(), receipt.commit.to_ascii_lowercase());
            let n = remote.len().min(local.len());
            let head = if n >= 7 && remote[..n] == local[..n] {
                HeadState::AtReceipt
            } else {
                HeadState::Moved { remote: s.head_sha.clone() }
            };
            Some(Reconciled::Verified { snapshot: s.clone(), head })
        }
        DraftOutcome::Several(list) => Some(Reconciled::Several(list.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
