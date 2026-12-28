//! Après l'import (US34) : reprise native, seulement sur contrat explicite de l'hôte et du compte,
//! sinon copie d'extraits choisis dans un nouveau brouillon distinct. Rien n'est envoyé, aucun
//! lien n'est ouvert, le presse-papiers n'est pas touché, les brouillons existants sont préservés.

use gpui_kit::{App, Entity};
use inser_core::backend::imports::HistoryProvider;
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{ArchivedThread, ThreadEntry};
use crate::compose::drafts::DraftsStore;
use crate::harness::native_import::{NativeImportRefusal, NativeImportRefused};
use crate::store::DraftSlot;

/// Ce que l'hôte a répondu pour une conversation précise, après l'avoir vérifiée lui-même. Ni les
/// préférences, ni le libellé de compte choisi à l'import, ni les identifiants internes de session
/// ne valent preuve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostResumeContract {
    provider: HistoryProvider,
    /// L'empreinte du compte qui la possède et qui est connecté, ou le refus.
    verdict: Result<String, NativeImportRefused>,
}

impl HostResumeContract {
    pub fn ready(provider: HistoryProvider, account_binding: String) -> Self {
        Self { provider, verdict: Ok(account_binding) }
    }

    pub fn refused(provider: HistoryProvider, refused: NativeImportRefused) -> Self {
        Self { provider, verdict: Err(refused) }
    }

    /// La session qui poursuit déjà cette conversation.
    pub fn adopted_by(&self) -> Option<&str> {
        self.verdict.as_ref().err().filter(|r| r.code == NativeImportRefusal::AlreadyAdopted)?.task_id.as_deref()
    }

    pub(crate) fn account_binding(&self, thread: &ThreadEntry) -> Result<String, NativeRefusal> {
        match &self.verdict {
            _ if self.provider != thread.provider => Err(NativeRefusal::OtherProvider),
            Ok(binding) if !binding.is_empty() => Ok(binding.clone()),
            Ok(_) => Err(NativeRefusal::Host(NativeImportRefusal::AccountUnverified)),
            Err(refused) => Err(NativeRefusal::Host(refused.code)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeRefusal {
    NoHostContract,
    OtherProvider,
    /// L'hôte a répondu non, et dit pourquoi.
    Host(NativeImportRefusal),
}

impl NativeRefusal {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoHostContract => tr(
                "Native resume is unavailable: the host has not declared a resume contract. The history stays a read-only archive; copy excerpts into a new draft to continue.",
                "Reprise native indisponible : l’hôte n’a déclaré aucun contrat de reprise. L’historique reste une archive en lecture seule ; copie des extraits dans un nouveau brouillon pour continuer.",
            ),
            Self::OtherProvider => tr(
                "Native resume is unavailable: the host contract covers another provider.",
                "Reprise native indisponible : le contrat de l’hôte couvre un autre fournisseur.",
            ),
            Self::Host(code) => code.label(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeResume {
    Available,
    Unavailable(NativeRefusal),
}

/// La reprise native exige la réponse de l'hôte pour cette conversation : son fournisseur, son
/// projet, son empreinte et le compte connecté concordent.
pub fn native_resume(thread: &ThreadEntry, host: Option<&HostResumeContract>) -> NativeResume {
    match host.map(|h| h.account_binding(thread)) {
        None => NativeResume::Unavailable(NativeRefusal::NoHostContract),
        Some(Err(refusal)) => NativeResume::Unavailable(refusal),
        Some(Ok(_)) => NativeResume::Available,
    }
}

/// Longueur maximale, en caractères, du texte d'un brouillon d'extraits.
pub const EXCERPT_MAX_CHARS: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcerptPickError {
    Empty,
    OutOfRange(usize),
    /// Le texte dépasserait [`EXCERPT_MAX_CHARS`] : rien n'est tronqué en silence.
    TooLong { max: usize },
}

impl ExcerptPickError {
    pub fn label(self) -> String {
        match self {
            Self::Empty | Self::OutOfRange(_) => tr("Choose at least one message.", "Choisis au moins un message.").into(),
            Self::TooLong { max } => tr_format!(
                "These excerpts are too long for a draft (at most {max} characters). Choose fewer messages.",
                "Ces extraits sont trop longs pour un brouillon ({max} caractères au plus). Choisis moins de messages."
            ),
        }
    }
}

/// Le texte d'un brouillon fait des messages `picks` du fil, dans l'ordre du fil, cités.
/// Le titre est souvent la première consigne, qui peut être hors de la sélection.
pub fn excerpt_text(thread: &ArchivedThread, picks: &[usize]) -> Result<String, ExcerptPickError> {
    let mut picks = picks.to_vec();
    picks.sort_unstable();
    picks.dedup();
    if picks.is_empty() {
        return Err(ExcerptPickError::Empty);
    }
    if let Some(&bad) = picks.iter().find(|&&i| i >= thread.messages.len()) {
        return Err(ExcerptPickError::OutOfRange(bad));
    }
    let provider = thread.provider.label();
    let mut out = tr_format!("Excerpts from an imported {provider} conversation", "Extraits d’une conversation {provider} importée");
    for i in picks {
        let m = &thread.messages[i];
        let role = m.role.label();
        out.push_str("\n\n");
        out.push_str(&tr_format!("{role}:", "{role} :"));
        out.push('\n');
        for line in m.text.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
        out.truncate(out.trim_end_matches('\n').len());
        if out.chars().count() > EXCERPT_MAX_CHARS {
            return Err(ExcerptPickError::TooLong { max: EXCERPT_MAX_CHARS });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewDraftRefusal {
    Empty,
    /// Les brouillons gardés ne sont pas encore relus : rien n'est écrit par-dessus.
    NotLoaded,
    NoFreeDraft,
    Storage,
}

impl NewDraftRefusal {
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => tr("Choose at least one message.", "Choisis au moins un message."),
            Self::NotLoaded => tr("Drafts are still loading. Try again.", "Les brouillons se chargent encore. Réessaie."),
            Self::Storage => tr(
                "The draft could not be saved. Check local storage and existing drafts, then try again.",
                "Impossible d’enregistrer le brouillon. Vérifie le stockage et les brouillons existants. Réessaie.",
            ),
            Self::NoFreeDraft => tr(
                "All drafts are in use. Send or clear a draft and try again.",
                "Tous les brouillons sont occupés. Envoie ou vide un brouillon et réessaie.",
            ),
        }
    }
}

/// Place `text` dans le premier brouillon de nouvelle session libre (ni occupé, ni dans `busy`,
/// les volets en cours de démarrage) et rend sa place. Aucun brouillon existant n'est remplacé ;
/// rien n'est envoyé. L'ouverture du volet revient à l'appelant.
pub fn excerpt_to_new_draft(drafts: &Entity<DraftsStore>, busy: &[DraftSlot], text: String, cx: &mut App) -> Result<DraftSlot, NewDraftRefusal> {
    if text.trim().is_empty() {
        return Err(NewDraftRefusal::Empty);
    }
    let d = drafts.read(cx);
    if !d.loaded || d.read_incomplete() {
        return Err(NewDraftRefusal::NotLoaded);
    }
    let slot = DraftSlot::ALL
        .into_iter()
        .find(|slot| !busy.contains(slot) && d.accepts_new_text(slot.key()))
        .ok_or(NewDraftRefusal::NoFreeDraft)?;
    drafts.update(cx, |d, cx| d.create_text(slot.key(), text, cx)).map_err(|_| NewDraftRefusal::Storage)?;
    Ok(slot)
}
