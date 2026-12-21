//! US15 · Publier un brouillon et compléter la PR (T074, T075). Pur, sans vue ni E/S.
//!
//! Une publication a trois étapes distinctes : commit, push, PR. Le reçu du harness
//! (`task.changes_published`) prouve les deux premières ; la PR n'existe qu'une fois relue sur
//! github.com ([`Reconciled::Verified`], lecture d'inser-core). Après une coupure, seule l'étape
//! manquante se reprend, par commande typée, admise puis revalidée au clic :
//!
//! - **Publier** (`harness_publish_changes`, capacité `changes.publish`) : jamais si un reçu existe
//!   déjà pour la tâche, sinon un second commit et un second push naîtraient.
//! - **Lier la PR retrouvée** : la PR du couple de branches, relue, est retenue pour la fiche (US11).
//!   Effet local seulement.
//! - **Créer la PR seule** (AC-15.3) : jamais par `harness_publish_changes`. Une voie GitHub dédiée
//!   ([`draft`], envoi dans `inser_core::session_panel::publication::draft`) ouvre le seul
//!   brouillon, après une absence prouvée, un aperçu et un accord distinct ; ni commit, ni push, ni
//!   fichier ou branche locale touchés. Statut, profil ou preuve inconnus : rien.
//! - **Avancer la branche sans réécriture**, **passer en prêt** : chacune aurait son propre
//!   accord, mais aucune capacité ne les garantit. Elles restent indisponibles, avec la raison ;
//!   aucune autre voie publique n'est prise à leur place, et `changes.rebase` n'est jamais activé.

use inser_core::i18n::tr;
use inser_core::session_panel::pr_link::{PrSnapshot, published_link};
use inser_core::session_panel::publication::{
    HeadState, PublishReceipt, PullStep, Reconciled, Step, creation_link, remote_label,
};
use inser_core::tr_format;

use super::copy::{FlagState, as_published, short};
use crate::harness::{JournalEvent, PullRequestKind};

/// Le reçu de publication de `task_id`, s'il en est un : un événement d'une autre tâche ou d'un
/// autre type n'est jamais repris.
pub fn receipt_of(event: &JournalEvent, task_id: &str) -> Option<PublishReceipt> {
    if event.kind != "task.changes_published" || event.task_id != task_id {
        return None;
    }
    let p = as_published(event)?;
    let pr = p.pull_request.as_ref();
    Some(PublishReceipt {
        seq: event.seq,
        ts_ms: event.ts_ms,
        task_id: event.task_id.clone(),
        link: published_link(
            pr.is_some_and(|r| r.kind == PullRequestKind::Compare),
            pr.map(|r| r.url.as_str()),
            p.pull_request_error.as_deref(),
        ),
        files: p.files.len(),
        branch: p.branch,
        commit: p.commit,
        base: p.base,
        checkpoint: p.checkpoint,
        remote: p.remote,
    })
}

/// Pourquoi « Publier » ne part pas, ou `None`. `flag` : le drapeau lu (inconnu : le harness
/// tranche) ; `receipt` : le dernier reçu de la tâche, relu au clic.
pub fn publish_blocked(flag: FlagState, receipt: Option<&PublishReceipt>) -> Option<String> {
    match flag {
        FlagState::Off => {
            return Some(
                tr(
                    "Publishing is turned off on this machine (changes.publish). Nothing was sent.",
                    "La publication est coupée sur cette machine (changes.publish). Rien n’est parti.",
                )
                .into(),
            );
        }
        FlagState::Pending => {
            return Some(
                tr(
                    "changes.publish applies at the next harness start. Nothing was sent.",
                    "changes.publish s’applique au prochain démarrage du harness. Rien n’est parti.",
                )
                .into(),
            );
        }
        FlagState::On | FlagState::Unknown => {}
    }
    let r = receipt?;
    Some(tr_format!(
        "This session already published {} (commit {}). Publishing again would create a second commit and push. Resume only the missing step from the session panel, shown beside the thread when the window is wide enough.",
        "Cette session a déjà publié {} (commit {}). Republier créerait un second commit et un second push. Reprends seulement l’étape manquante depuis la fiche de la session, affichée à côté du fil quand la fenêtre est assez large.",
        r.branch,
        short(&r.commit)
    ))
}

/// Une commande de publication, chacune avec son propre accord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublicationCommand {
    /// Premier commit, push et brouillon (`harness_publish_changes`).
    Publish,
    /// Retenir pour la fiche la PR retrouvée et relue (local).
    LinkFound,
    /// Créer seulement la PR d'une branche déjà poussée.
    CreatePullRequest,
    /// Avancer la branche publiée, sans réécriture.
    UpdateBranch,
    /// Passer le brouillon en prêt pour la revue.
    MarkReady,
}

/// Ce qui décide d'une commande au moment où elle est demandée, puis au clic.
#[derive(Debug, Clone, Copy)]
pub struct PublicationFacts<'a> {
    pub flag: FlagState,
    /// Le diff est prêt, non vide, et la session travaille dans son worktree.
    pub diff_ready: bool,
    pub receipt: Option<&'a PublishReceipt>,
    /// La dernière relecture de la forge pour ce reçu.
    pub reconciled: Option<&'a Reconciled>,
    /// La PR vérifiée est déjà la liaison gardée de la tâche.
    pub linked: bool,
    /// Le profil est prouvé (journal durable) et les outils GitHub de cette fenêtre sont connus :
    /// `gh` réel hors simulation, doubles seulement sous simulation, jamais l'un pour l'autre.
    pub writer: bool,
}

/// Ce qu'une commande peut faire maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Allowed,
    /// Refusée dans cet état ; la raison dit quoi faire.
    Refused(String),
    /// Repoussée : aucune capacité ne la garantit sans doublon ni réécriture.
    Deferred(String),
}

fn refused(en: &'static str, fr: &'static str) -> Admission {
    Admission::Refused(tr(en, fr).into())
}

/// Ce que la relecture permet d'affirmer, ou la raison de ne rien affirmer.
fn verified<'a>(facts: &PublicationFacts<'a>) -> Result<(&'a PrSnapshot, &'a HeadState), Admission> {
    let reconciled: Option<&'a Reconciled> = facts.reconciled;
    match reconciled {
        Some(Reconciled::Verified { snapshot, head }) => Ok((snapshot, head)),
        Some(Reconciled::Several(_)) => Err(refused(
            "Several pull requests use this branch. Link the right one from the Pull request section.",
            "Plusieurs pull requests utilisent cette branche. Lie la bonne depuis la section Pull request.",
        )),
        Some(Reconciled::Absent { .. }) => Err(refused(
            "GitHub has no pull request for this branch.",
            "GitHub n’a aucune pull request pour cette branche.",
        )),
        _ => Err(refused(
            "Find the pull request on GitHub first.",
            "Retrouve d’abord la pull request sur GitHub.",
        )),
    }
}

/// Créer seulement la PR, sur une absence prouvée par `account` : statut connu et ouvert, reçu
/// prouvant commit complet et push, profil et outils GitHub connus. Jamais de republication.
fn admit_create(facts: &PublicationFacts, account: &str) -> Admission {
    match facts.flag {
        FlagState::On => {}
        FlagState::Off | FlagState::Pending => {
            return refused(
                "Publishing is turned off on this machine (changes.publish). Nothing will be created.",
                "La publication est coupée sur cette machine (changes.publish). Rien ne sera créé.",
            );
        }
        FlagState::Unknown => {
            return refused(
                "The changes.publish flag hasn’t been read yet.",
                "Le drapeau changes.publish n’est pas encore lu.",
            );
        }
    }
    let complete = facts.receipt.is_some_and(|r| {
        let steps = r.steps();
        matches!((&steps.commit, &steps.push), (Step::Done(_), Step::Done(_))) && matches!(r.commit.len(), 40 | 64)
    });
    if !complete || account.trim().is_empty() {
        return refused(
            "The receipt doesn’t prove the commit and the push. Nothing will be created.",
            "Le reçu ne prouve ni le commit ni le push. Rien ne sera créé.",
        );
    }
    if !facts.writer {
        return Admission::Deferred(
            tr(
                "Creating only the pull request needs a known profile and GitHub tools in this window. Open the creation link on GitHub.",
                "Créer seulement la pull request exige un profil connu et les outils GitHub dans cette fenêtre. Ouvre le lien de création sur GitHub.",
            )
            .into(),
        );
    }
    Admission::Allowed
}

/// Admet, refuse ou repousse `command` dans l'état `facts`.
pub fn admit(command: PublicationCommand, facts: &PublicationFacts) -> Admission {
    match command {
        PublicationCommand::Publish => match publish_blocked(facts.flag, facts.receipt) {
            Some(reason) => Admission::Refused(reason),
            None if facts.flag != FlagState::On => refused(
                "The changes.publish flag hasn’t been read yet.",
                "Le drapeau changes.publish n’est pas encore lu.",
            ),
            None if !facts.diff_ready => refused(
                "Reload the changes before publishing.",
                "Recharge les changements avant de publier.",
            ),
            None => Admission::Allowed,
        },
        PublicationCommand::LinkFound => match verified(facts) {
            Err(e) => e,
            Ok(_) if facts.linked => refused(
                "This pull request is already linked to the session.",
                "Cette pull request est déjà liée à la session.",
            ),
            Ok(_) => Admission::Allowed,
        },
        PublicationCommand::CreatePullRequest => match facts.reconciled {
            Some(Reconciled::Verified { snapshot, .. }) => Admission::Refused(tr_format!(
                "{} already exists for this branch. No second pull request will be created.",
                "{} existe déjà pour cette branche. Aucune seconde pull request ne sera créée.",
                snapshot.pr.label()
            )),
            // La preuve d'absence (compte lu) ; jamais de republication : la voie GitHub dédiée.
            Some(Reconciled::Absent { account, .. }) => admit_create(facts, account),
            _ => verified(facts).err().unwrap_or_else(|| {
                refused("Find the pull request on GitHub first.", "Retrouve d’abord la pull request sur GitHub.")
            }),
        },
        PublicationCommand::UpdateBranch => match verified(facts) {
            Err(e) => e,
            Ok((_, HeadState::Moved { remote })) => Admission::Refused(tr_format!(
                "The branch moved on GitHub since publishing (now {}). Nothing will be overwritten.",
                "La branche a bougé sur GitHub depuis la publication (maintenant {}). Rien ne sera écrasé.",
                short(remote)
            )),
            Ok((s, _)) if s.state != "OPEN" => refused(
                "The pull request is no longer open.",
                "La pull request n’est plus ouverte.",
            ),
            Ok(_) => Admission::Deferred(
                tr(
                    "Updating the published branch isn’t available: no harness capability guarantees a fast-forward push without rewriting. Rebase isn’t turned on automatically.",
                    "Mettre à jour la branche publiée n’est pas disponible : aucune capacité du harness ne garantit une avance sans réécriture. Le rebase n’est jamais activé automatiquement.",
                )
                .into(),
            ),
        },
        PublicationCommand::MarkReady => match verified(facts) {
            Err(e) => e,
            Ok((s, _)) if s.state != "OPEN" => refused(
                "The pull request is no longer open.",
                "La pull request n’est plus ouverte.",
            ),
            Ok((s, _)) if !s.is_draft => refused(
                "The pull request is already ready for review.",
                "La pull request est déjà prête pour la revue.",
            ),
            Ok(_) => Admission::Deferred(
                tr(
                    "Marking ready for review isn’t available from Inser: no capability guarantees it. The pull request stays a draft.",
                    "Passer en prêt pour la revue n’est pas disponible depuis Inser : aucune capacité ne le garantit. La pull request reste en brouillon.",
                )
                .into(),
            ),
        },
    }
}

/// L'empreinte de ce qu'un accord a vu : reçu, PR relue (identité, tête, brouillon, compte).
pub fn fingerprint(facts: &PublicationFacts) -> String {
    let receipt = facts.receipt.map(|r| (r.seq, &r.task_id, &r.branch, &r.commit, &r.remote));
    let pr = facts.reconciled.map(|r| match r {
        Reconciled::Verified { snapshot: s, head } => {
            format!("{}|{}|{}|{}|{}|{head:?}", s.pr.key(), s.head_sha, s.state, s.is_draft, s.account)
        }
        other => format!("{other:?}"),
    });
    format!("{:?}|{receipt:?}|{pr:?}|{}|{}|{}", facts.flag, facts.diff_ready, facts.linked, facts.writer)
}

/// Un accord en attente du clic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub command: PublicationCommand,
    pub fingerprint: String,
}

/// Ouvre l'accord de `command` s'il est admis.
pub fn ask(command: PublicationCommand, facts: &PublicationFacts) -> Result<Pending, Admission> {
    match admit(command, facts) {
        Admission::Allowed => Ok(Pending { command, fingerprint: fingerprint(facts) }),
        other => Err(other),
    }
}

/// La garde au clic : l'état vu à l'ouverture de l'accord est toujours celui-ci, et la commande
/// est toujours admise. Sinon rien ne part et l'accord est à redonner.
pub fn confirm(pending: &Pending, facts: &PublicationFacts) -> Result<PublicationCommand, String> {
    if pending.fingerprint != fingerprint(facts) {
        return Err(tr(
            "The publication or the pull request changed since you opened this. Review it again before confirming.",
            "La publication ou la pull request a changé depuis l’ouverture. Relis-la avant de confirmer.",
        )
        .into());
    }
    match admit(pending.command, facts) {
        Admission::Allowed => Ok(pending.command),
        Admission::Refused(e) | Admission::Deferred(e) => Err(e),
    }
}

// ---------- textes du reçu ----------

/// Une ligne du reçu : étape et ce qui est connu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptLine {
    pub step: &'static str,
    pub text: String,
    /// `Some(true)` : faite et prouvée ; `Some(false)` : non faite ; `None` : à vérifier.
    pub done: Option<bool>,
}

/// Commit, push et PR, séparés. La PR n'est annoncée qu'une fois relue sur GitHub.
pub fn receipt_lines(receipt: &PublishReceipt, reconciled: Option<&Reconciled>) -> Vec<ReceiptLine> {
    let steps = receipt.steps();
    let commit = match &steps.commit {
        Step::Done(sha) => ReceiptLine {
            step: tr("Commit", "Commit"),
            text: tr_format!("{} · {}", "{} · {}", short(sha), plural_files(receipt.files)),
            done: Some(true),
        },
        Step::Unknown => ReceiptLine { step: tr("Commit", "Commit"), text: tr("Unreadable in the receipt", "Illisible dans le reçu").into(), done: None },
    };
    let push = match &steps.push {
        Step::Done(target) => ReceiptLine { step: tr("Push", "Push"), text: target.clone(), done: Some(true) },
        Step::Unknown => ReceiptLine { step: tr("Push", "Push"), text: tr("Unreadable in the receipt", "Illisible dans le reçu").into(), done: None },
    };
    let pr_step = tr("Pull request", "Pull request");
    let pull = match reconciled {
        Some(Reconciled::Verified { snapshot: s, head }) => ReceiptLine {
            step: pr_step,
            text: {
                let state = if s.is_draft { tr("draft", "brouillon") } else if s.state == "OPEN" { tr("ready for review", "prête pour la revue") } else { tr("closed", "fermée") };
                let moved = match head {
                    HeadState::AtReceipt => String::new(),
                    HeadState::Moved { remote } => tr_format!(" · branch moved to {}", " · branche avancée à {}", short(remote)),
                };
                tr_format!("{} · {state} · latest remote commit {}{moved}", "{} · {state} · dernier commit distant {}{moved}", s.pr.label(), s.short_sha())
            },
            done: Some(true),
        },
        Some(Reconciled::Absent { .. }) => ReceiptLine {
            step: pr_step,
            text: tr("Not created: GitHub has no pull request for this branch", "Non créée : GitHub n’a aucune pull request pour cette branche").into(),
            done: Some(false),
        },
        other => ReceiptLine {
            step: pr_step,
            text: match (&steps.pull_request, other) {
                (_, Some(r)) if !matches!(r, Reconciled::Verified { .. } | Reconciled::Absent { .. }) => reconciled_text(r),
                (PullStep::Claimed(pr), _) => tr_format!("{} announced by the harness · not verified yet", "{} annoncée par le harness · pas encore vérifiée", pr.label()),
                (PullStep::Compare, _) => tr("No pull request: only a comparison link was returned", "Aucune pull request : seul un lien de comparaison a été rendu").into(),
                (PullStep::Failed(e), _) => tr_format!("Creation failed ({e}) · one may exist anyway", "Création échouée ({e}) · elle peut exister malgré tout"),
                (PullStep::Missing, _) => tr("No pull request in the receipt", "Aucune pull request dans le reçu").into(),
            },
            done: None,
        },
    };
    vec![commit, push, pull]
}

fn plural_files(n: usize) -> String {
    match n {
        1 => tr("1 file", "1 fichier").into(),
        n => tr_format!("{n} files", "{n} fichiers"),
    }
}

/// Ce que dit une relecture qui ne vérifie rien.
pub fn reconciled_text(r: &Reconciled) -> String {
    match r {
        Reconciled::Verified { snapshot, .. } => tr_format!("{} verified on GitHub", "{} vérifiée sur GitHub", snapshot.pr.label()),
        Reconciled::Absent { .. } => tr("GitHub has no pull request for this branch", "GitHub n’a aucune pull request pour cette branche").into(),
        Reconciled::Several(list) => tr_format!("{} pull requests use this branch · choose one", "{} pull requests utilisent cette branche · choisis-en une", list.len()),
        Reconciled::NotGitHub => tr("The destination isn’t a github.com repository · nothing was read", "La destination n’est pas un dépôt github.com · rien n’a été lu").into(),
        Reconciled::AccountChanged { expected, actual } => tr_format!(
            "GitHub account changed ({expected} → {actual}) · nothing from the previous account is reused",
            "Compte GitHub changé ({expected} → {actual}) · rien du compte précédent n’est repris"
        ),
        Reconciled::Forbidden(e) => tr_format!("GitHub access denied: {e} · state unknown", "Accès à GitHub refusé : {e} · état inconnu"),
        Reconciled::Unknown(e) => tr_format!("Not verified ({e}) · nothing will be created until GitHub answers", "Non vérifiée ({e}) · rien ne sera créé tant que GitHub n’a pas répondu"),
    }
}

/// Le lien qui ouvre la création sur GitHub, seulement quand la forge a prouvé l'absence de PR.
/// Reconstruit des identités lues, jamais repris du reçu.
pub fn create_link(receipt: &PublishReceipt, reconciled: Option<&Reconciled>) -> Option<String> {
    match reconciled? {
        Reconciled::Absent { head_owner, head_repo, .. } => creation_link(head_owner, head_repo, &receipt.branch),
        _ => None,
    }
}

/// La destination, telle que le reçu la donne : dépôt distant et branche.
pub fn destination_line(receipt: &PublishReceipt) -> String {
    tr_format!(
        "{} on {} · base {}",
        "{} sur {} · base {}",
        receipt.branch,
        remote_label(&receipt.remote),
        short(&receipt.base)
    )
}

pub mod draft;
pub mod journal;

#[cfg(test)]
mod tests;

/// SP-A02 · Le refus d'une seconde publication renvoie à la fiche de la session, qui n'existe
/// que si sa colonne tient : le texte le dit, en anglais et en français.
#[cfg(test)]
mod sp_a02_tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn sp_a02_le_refus_de_republier_dit_ou_trouver_la_fiche() {
        let event = JournalEvent {
            seq: 1,
            ts_ms: 0,
            task_id: "tache".into(),
            turn: None,
            kind: "task.changes_published".into(),
            payload: serde_json::json!({"branch": "orcharness/remise", "commit": "c0ffee1234567", "base": "4f1c2a90d3e7",
                "checkpoint": "aaaaaaa1111", "remote": "https://github.com/acme/app.git", "files": ["a.rs"]})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        };
        let r = receipt_of(&event, "tache").expect("reçu");
        let en = publish_blocked(FlagState::On, Some(&r)).unwrap();
        assert!(en.ends_with("Resume only the missing step from the session panel, shown beside the thread when the window is wide enough."), "{en}");
        let fr = with_language(Language::French, || publish_blocked(FlagState::On, Some(&r)).unwrap());
        assert!(fr.ends_with("Reprends seulement l’étape manquante depuis la fiche de la session, affichée à côté du fil quand la fenêtre est assez large."), "{fr}");
    }
}
