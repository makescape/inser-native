//! La logique pure des pages `.tsx` des réglages (`AppearancePage`, `ApprovalsPage`,
//! `ArchivedPage`, `UsagePage`) : clavier des groupes radio, textes d'aide, titres. Ce qui lit le
//! store (titres de sessions, archivées filtrées) reste au store et aux vues.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{Card, RequestKind};
use crate::thread::approval::card_presentation;

/// Une touche d'un groupe de boutons radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadioKey {
    Next,
    Previous,
    First,
    Last,
}

impl RadioKey {
    /// Flèches droite/bas, gauche/haut, Origine, Fin (noms de touches GPUI ou du DOM).
    pub fn parse(key: &str) -> Option<Self> {
        match key {
            "ArrowRight" | "ArrowDown" | "right" | "down" => Some(Self::Next),
            "ArrowLeft" | "ArrowUp" | "left" | "up" => Some(Self::Previous),
            "Home" | "home" => Some(Self::First),
            "End" | "end" => Some(Self::Last),
            _ => None,
        }
    }
}

/// `useRadioKeys` d'`AppearancePage` : l'index choisi après une touche (le choix suit le focus,
/// appliqué tout de suite ; la liste boucle). `current` absent : comme `indexOf` → -1.
pub fn radio_next(len: usize, current: Option<usize>, key: RadioKey) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let i = current.map_or(-1, |c| c as isize);
    let n = len as isize;
    Some(match key {
        RadioKey::Next => ((i + 1).rem_euclid(n)) as usize,
        RadioKey::Previous => ((i - 1 + n).rem_euclid(n)) as usize,
        RadioKey::First => 0,
        RadioKey::Last => len - 1,
    })
}

/// Titre d'une carte : sa présentation (comme dans le fil), « Confiance du projet » pour une confiance.
pub fn card_title(card: &Card) -> &'static str {
    if card.kind == RequestKind::Trust { tr("Project trust", "Confiance du projet") } else { card_presentation(card).label }
}

/// L'aide de la page « Approbations » : lien perdu, demandes en attente (et sessions concernées), ou rien.
pub fn approvals_help(lost: Option<&str>, pending: usize, sessions: usize) -> String {
    if let Some(reason) = lost {
        return tr_format!("Harness unavailable: {reason}", "Harness indisponible : {reason}");
    }
    if pending == 0 {
        return tr(
            "No pending requests. Your history shows decisions from the harness log.",
            "Aucune demande en attente. L'historique garde les décisions lues au journal du harness.",
        )
        .into();
    }
    tr_format!(
        "{pending} request{} your decision in {sessions} session{}. Responding here has the same effect as responding in the session.",
        "{pending} demande{} ta décision dans {sessions} session{}. Répondre ici revient à répondre dans la session.",
        if pending > 1 { tr("s need", "s attendent") } else { tr(" needs", " attend") },
        if sessions > 1 { "s" } else { "" }
    )
}

/// L'aide de la page « Archivées ».
pub fn archived_help(n: usize) -> String {
    match n {
        0 => tr(
            "Archiving removes a session from the sidebar. Reopen or restore it here at any time.",
            "Archiver une session l'enlève de la barre latérale. Elle reste ici, prête à être rouverte ou restaurée.",
        )
        .into(),
        1 => tr(
            "1 archived session · Conversation, log, and worktree saved. Reopen keeps it archived. Restore returns it to the list.",
            "1 session archivée · conversation, journal et worktree conservés. Rouvrir la laisse archivée ; Restaurer la rend à la liste.",
        )
        .into(),
        n => tr_format!(
            "{n} archived sessions · Conversations, logs, and worktrees saved. Reopen keeps a session archived. Restore returns it to the list.",
            "{n} sessions archivées · conversation, journal et worktree conservés. Rouvrir la laisse archivée ; Restaurer la rend à la liste."
        ),
    }
}

/// Le texte de la page « Usage » sur un coût réparti au prorata (`costSplit: proportional`).
pub fn prorata() -> &'static str {
    tr(
        "Some costs come from older reports that cover multiple models. The total is exact. Each model’s share is estimated in proportion to its price.",
        "Une partie de ce coût vient d'anciens rapports à plusieurs modèles : le total est exact, sa répartition entre les modèles est faite au prorata de leur prix.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AppearancePage : « thème au clavier : la flèche choisit… ; Fin, Origine » (partie pure).
    #[test]
    fn radio_au_clavier() {
        // Graphite, Clair, Sombre, Bordeaux, Système.
        let k = |key| RadioKey::parse(key).unwrap();
        assert_eq!(radio_next(5, Some(0), k("ArrowRight")), Some(1));
        assert_eq!(radio_next(5, Some(1), k("End")), Some(4));
        assert_eq!(radio_next(5, Some(4), k("Home")), Some(0));
        assert_eq!(radio_next(5, Some(0), k("ArrowLeft")), Some(4));
        // Accent : Rose → flèche bas → Sarcelle.
        assert_eq!(radio_next(8, Some(4), k("ArrowDown")), Some(5));
        assert_eq!(RadioKey::parse("Enter"), None);
    }

    /// ApprovalsPage : « 4 demandes attendent ta décision dans 1 session. »
    #[test]
    fn aide_des_approbations() {
        assert!(approvals_help(None, 4, 1).starts_with("4 requests need your decision in 1 session."));
        assert!(approvals_help(None, 1, 2).starts_with("1 request needs your decision in 2 sessions."));
        assert!(approvals_help(None, 0, 0).starts_with("No pending requests."));
        assert_eq!(approvals_help(Some("arrêté"), 3, 1), "Harness unavailable: arrêté");
    }

    /// ArchivedPage : « 2 sessions archivées ».
    #[test]
    fn aide_des_archivees() {
        assert!(archived_help(2).starts_with("2 archived sessions"));
        assert!(archived_help(1).starts_with("1 archived session"));
        assert!(archived_help(0).starts_with("Archiving removes a session"));
    }
}
