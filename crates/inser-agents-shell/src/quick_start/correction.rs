//! US14 · T072 · Préremplir une nouvelle session avec une demande de correction.
//!
//! À la demande de la fiche de session, la proposition revalidée est posée dans le brouillon de
//! la nouvelle session, sur le projet de la session liée, seulement si ce brouillon est libre
//! (texte, fichiers et extraits intacts sinon). Rien ne démarre : la nouvelle session garde son
//! propre aperçu (ligne d'annonce, moteur, mode) et son bouton Envoyer. À l'envoi, la référence
//! du texte fait relire la PR au clic ([`Gate::Recheck`]) ; une demande obsolète, déjà partie,
//! déplacée vers un autre projet ou improuvable ne démarre pas, et le motif est affiché.

use gpui_kit::App;
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::review::actions::correction::{Blocked, Destination, Gate, PrCorrections};
use inser_agents::store::{AgentsStore, DraftSlot, StartOutcome};
use inser_core::i18n::tr;

/// Le brouillon utilisé : celui de l'écran « Nouvelle session » principal.
pub(crate) const SLOT: DraftSlot = DraftSlot::Primary;

/// Pose la proposition `id` dans le brouillon de la nouvelle session et ouvre cet écran, sur le
/// projet de la session. Rien n'est envoyé ni exécuté. `Err` : le motif, rien n'a changé.
pub(crate) fn prefill_new_session(id: &str, cx: &mut App) -> Result<(), String> {
    let corrections = PrCorrections::global(cx);
    let (project, text) = {
        let c = corrections.read(cx);
        let Some(record) = c.ledger.record(id) else {
            return Err(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()).text());
        };
        let Destination::NewSession { project } = &record.proposal.destination else {
            return Err(Blocked::ScopeChanged.text());
        };
        (project.clone(), record.proposal.outgoing())
    };
    let store = AgentsStore::global(cx);
    if store.read(cx).is_bash() {
        return Err(tr("Not available with Orcharness Bash.", "Indisponible avec Orcharness Bash.").into());
    }
    let drafts = DraftsStore::global(cx);
    drafts.read(cx).correction_free(SLOT.key()).map_err(|e| e.text())?;
    store.update(cx, |s, cx| corrections.update(cx, |c, cx| c.prefill(id, SLOT.key(), s, cx))).map_err(|e| e.text())?;
    drafts.update(cx, |d, cx| {
        d.mark_correction(SLOT.key(), id);
        d.set_draft(SLOT.key(), inser_agents::compose::drafts::Draft::text(text), cx);
    });
    store.update(cx, |s, cx| s.new_session(Some(project), cx));
    Ok(())
}

/// Une autre graphie n’est utilisable que si le volume identifie le même
/// dossier. Dans ce cas seul le chemin d’origine sera proposé au harness.
pub(super) fn picked_project(
    picked: String, project: &str, probe: impl Fn(&str) -> inser_agents::new_session::roots::Probe,
) -> Result<String, inser_agents::new_session::roots::ProbeError> {
    use inser_agents::new_session::roots::RootHost;
    if picked == project { return Ok(picked); }
    let (a, b) = (probe(project)?, probe(&picked)?);
    if a.host == RootHost::Local && b.host == RootHost::Local
        && a.file_id.is_some() && a.file_id == b.file_id
    {
        return Ok(project.into());
    }
    Ok(picked)
}

/// Seule la pose explicite lie le brouillon. Une référence copiée ne donne aucun droit.
pub(super) fn gate(slot: DraftSlot, text: &str, cx: &mut App) -> Gate {
    let store = AgentsStore::global(cx);
    let (project, profile) = {
        let s = store.read(cx);
        (s.draft_project(slot).cloned(), s.draft_profile())
    };
    let corrections = PrCorrections::global(cx);
    let drafts = DraftsStore::global(cx);
    let marked = drafts.read(cx).correction_id(slot.key());
    corrections.read(cx).ledger.gate_draft(slot.key(), marked, text, project.as_deref(), &profile)
}

/// Ouvre le départ unique de la demande `id`.
pub(super) fn launching(id: &str, cx: &mut App) -> Result<(), Blocked> {
    PrCorrections::global(cx).update(cx, |c, cx| {
        let r = c.ledger.begin_admission(id);
        cx.notify();
        r
    })
}

/// Le reçu dépend de l’appel et de sa réponse, même après une reconnexion.
pub(super) fn started(id: &str, slot: DraftSlot, outcome: &StartOutcome, cx: &mut App) {
    PrCorrections::global(cx).update(cx, |c, cx| {
        match outcome {
            StartOutcome::Admitted { task, .. } => {
                c.ledger.admitted(id, task, inser_agents::now_ms());
            }
            StartOutcome::Uncertain { task } => {
                c.ledger.uncertain_start(id, Some(task.clone()), tr("no reliable answer to the start request", "aucune réponse fiable au démarrage"));
            }
            StartOutcome::Refused => {
                c.ledger.refused(id, tr("the new session didn’t start", "la nouvelle session n’a pas démarré"));
                c.ledger.prefilled(id, slot.key());
            }
        }
        cx.notify();
    });
}

/// Ce que dit l'écran quand la revalidation ne peut pas partir d'ici.
pub(super) fn unprovable() -> String {
    Blocked::Unprovable(tr("GitHub can’t be read from this window", "GitHub n’est pas lisible depuis cette fenêtre").into()).text()
}

/// Ce que dit l'écran pendant la revalidation.
pub(super) fn checking() -> &'static str {
    tr("Checking the pull request again before starting…", "Nouvelle vérification de la pull request avant le démarrage…")
}

#[cfg(test)]
#[path = "correction_tests.rs"]
mod tests;
