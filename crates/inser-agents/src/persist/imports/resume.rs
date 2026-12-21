//! Après l'import (US34) : reprise native, seulement sur contrat explicite de l'hôte et du compte,
//! sinon copie d'extraits choisis dans un nouveau brouillon distinct. Rien n'est envoyé, aucun
//! lien n'est ouvert, le presse-papiers n'est pas touché, les brouillons existants sont préservés.

use gpui_kit::{App, Entity};
use inser_core::backend::imports::HistoryProvider;
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{ArchivedThread, ThreadEntry};
use crate::compose::drafts::{Draft, DraftsStore};
use crate::store::DraftSlot;

/// Ce que l'hôte déclare pour reprendre nativement une conversation d'un fournisseur. Aucun hôte
/// connu ne le déclare aujourd'hui : ni les préférences ni les identifiants internes de session ne
/// valent preuve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostResumeContract {
    pub provider: HistoryProvider,
    /// L'identifiant externe est réutilisable par l'hôte.
    pub reusable_id: bool,
    pub host_agreed: bool,
    pub account_agreed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeRefusal {
    NoHostContract,
    OtherProvider,
    NoReusableId,
    NotAgreed,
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
            Self::NoReusableId => tr(
                "Native resume is unavailable: the host cannot reuse this conversation identifier.",
                "Reprise native indisponible : l’hôte ne peut pas réutiliser cet identifiant de conversation.",
            ),
            Self::NotAgreed => tr(
                "Native resume is unavailable without the explicit agreement of the host and the account.",
                "Reprise native indisponible sans l’accord explicite de l’hôte et du compte.",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeResume {
    Available,
    Unavailable(NativeRefusal),
}

/// La reprise native exige un contrat de l'hôte pour ce fournisseur, un identifiant réutilisable,
/// un compte référencé et l'accord de l'hôte et du compte.
pub fn native_resume(thread: &ThreadEntry, host: Option<&HostResumeContract>) -> NativeResume {
    let refusal = match host {
        None => Some(NativeRefusal::NoHostContract),
        Some(h) if h.provider != thread.provider => Some(NativeRefusal::OtherProvider),
        Some(h) if !h.reusable_id => Some(NativeRefusal::NoReusableId),
        Some(h) if !(h.host_agreed && h.account_agreed) || thread.account.is_none() => Some(NativeRefusal::NotAgreed),
        Some(_) => None,
    };
    refusal.map_or(NativeResume::Available, NativeResume::Unavailable)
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

/// Le texte d'un brouillon fait des messages `picks` du fil, dans l'ordre du fil, cités. Il ne
/// porte que le fournisseur, le titre, les rôles et les messages choisis : ni compte, ni chemin,
/// ni identifiant de conversation.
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
    let title = if thread.title.is_empty() { tr("Untitled", "Sans titre").to_string() } else { thread.title.clone() };
    let mut out = tr_format!(
        "Excerpts from an imported {provider} conversation: {title}",
        "Extraits d’une conversation {provider} importée : {title}"
    );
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
}

impl NewDraftRefusal {
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => tr("Choose at least one message.", "Choisis au moins un message."),
            Self::NotLoaded => tr("Drafts are still loading. Try again.", "Les brouillons se chargent encore. Réessaie."),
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
        .find(|slot| !busy.contains(slot) && !d.occupied(slot.key()))
        .ok_or(NewDraftRefusal::NoFreeDraft)?;
    drafts.update(cx, |d, cx| d.set_draft(slot.key(), Draft::text(text), cx));
    Ok(slot)
}
