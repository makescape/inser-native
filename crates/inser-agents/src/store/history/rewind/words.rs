//! Ce que dit le retour à un message : une phrase utile par motif de refus du harness, en anglais
//! et en français. La phrase de l'hôte n'est montrée que pour un motif qu'Inser ne connaît pas.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::Stop;
use crate::harness::*;

/// Fichiers nommés dans une phrase ; le reste est compté.
pub const NAMED: usize = 5;

/// « a, b et 3 autres ».
pub fn named(paths: &[String]) -> String {
    let said = paths.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
    match paths.len().saturating_sub(NAMED) {
        0 => said,
        1 => tr_format!("{said} and 1 more", "{said} et 1 autre"),
        more => tr_format!("{said} and {more} more", "{said} et {more} autres"),
    }
}

/// Pourquoi un message n'est ni annulé ni rétabli. Les deux gestes partagent ces phrases : aucune ne
/// suppose le sens, et un message connu est nommé par son numéro.
pub fn refusal(refused: &TurnHistoryRefused) -> String {
    let paths = refused.paths.as_deref().unwrap_or_default();
    let listed = named(paths);
    let message = refused.top.map_or(tr("This message", "Ce message").to_string(), |n| tr_format!("Message {n}", "Le message {n}"));
    match refused.code {
        TurnHistoryRefusal::TurnRunning => tr(
            "The agent is still working on a message. Wait until it has finished, or stop it.",
            "L’agent travaille encore sur un message. Attends qu’il ait fini, ou arrête-le.",
        ).into(),
        TurnHistoryRefusal::TopChanged => tr(
            "The conversation changed meanwhile: its last message is another one now. Read the thread, then start again.",
            "La conversation a changé entre-temps : son dernier message n’est plus le même. Relis le fil, puis recommence.",
        ).into(),
        TurnHistoryRefusal::RedoExpired => tr(
            "This message can no longer be restored: the conversation went on without it.",
            "Ce message ne peut plus être rétabli : la conversation a continué sans lui.",
        ).into(),
        TurnHistoryRefusal::FilesChanged if paths.is_empty() => tr(
            "Files have changed since. Writing over them would lose those changes. You can keep your files as they are.",
            "Des fichiers ont changé depuis. Les réécrire effacerait ces changements. Tu peux garder tes fichiers tels quels.",
        ).into(),
        TurnHistoryRefusal::FilesChanged => tr_format!(
            "These files have changed since: {listed}. Writing over them would lose those changes. You can keep your files as they are.",
            "Ces fichiers ont changé depuis : {listed}. Les réécrire effacerait ces changements. Tu peux garder tes fichiers tels quels.",
        ),
        TurnHistoryRefusal::FilesProtected if paths.is_empty() => tr_format!(
            "{message} touched files that are never rewritten: links, private files, or files Git ignores. You can keep your files as they are.",
            "{message} a touché des fichiers qui ne sont jamais réécrits : liens, fichiers privés ou ignorés par Git. Tu peux garder tes fichiers tels quels.",
        ),
        TurnHistoryRefusal::FilesProtected => tr_format!(
            "{message} touched files that are never rewritten (links, private files, or files Git ignores): {listed}. You can keep your files as they are.",
            "{message} a touché des fichiers qui ne sont jamais réécrits (liens, fichiers privés ou ignorés par Git) : {listed}. Tu peux garder tes fichiers tels quels.",
        ),
        TurnHistoryRefusal::CheckpointMissing => tr(
            "The files of that moment were not kept. You can only keep your files as they are.",
            "Les fichiers de ce moment-là n’ont pas été gardés. Tu peux seulement garder tes fichiers tels quels.",
        ).into(),
        TurnHistoryRefusal::EngineNotStopped => tr(
            "The agent did not stop in time, so nothing was touched. Close the session, then try again.",
            "L’agent ne s’est pas arrêté à temps : rien n’a été touché. Ferme la session, puis réessaie.",
        ).into(),
        TurnHistoryRefusal::Busy => tr(
            "The harness is busy with this session. Try again in a moment.",
            "Le harness est occupé avec cette session. Réessaie dans un instant.",
        ).into(),
        TurnHistoryRefusal::Other => tr_format!("The harness refused: {}", "Le harness a refusé : {}", refused.reason),
    }
}

/// Pourquoi aucune nouvelle session n'est partie de ce message.
pub fn no_branch(refused: &VariantRefused) -> String {
    match refused.code {
        VariantRefusal::TurnRunning => tr(
            "The agent is still working on a message. Wait until it has finished, or stop it.",
            "L’agent travaille encore sur un message. Attends qu’il ait fini, ou arrête-le.",
        ).into(),
        VariantRefusal::AnchorUnknown => tr(
            "This message is no longer in the conversation. Read the thread, then start again.",
            "Ce message n’est plus dans la conversation. Relis le fil, puis recommence.",
        ).into(),
        VariantRefusal::NoRepository => tr(
            "A new session needs its own copy of the folder, which only Git can make. This folder has no Git repository, or it appeared after the session began.",
            "Une nouvelle session a besoin de sa propre copie du dossier, que seul Git sait faire. Ce dossier n’a pas de dépôt Git, ou il est apparu après le début de la session.",
        ).into(),
        VariantRefusal::NoCommit => tr(
            "A new session needs its own copy of the folder, and this Git repository has no commit yet. Make a first commit, then try again.",
            "Une nouvelle session a besoin de sa propre copie du dossier, et ce dépôt Git n’a encore aucun commit. Fais un premier commit, puis réessaie.",
        ).into(),
        VariantRefusal::CheckpointMissing => tr(
            "The files from before this message were not kept. You can start the new session with your current files.",
            "Les fichiers d’avant ce message n’ont pas été gardés. Tu peux ouvrir la nouvelle session avec tes fichiers actuels.",
        ).into(),
        VariantRefusal::SourceMissing => tr(
            "The folder of this session is gone. The new session can only start with the files from before this message.",
            "Le dossier de cette session a disparu. La nouvelle session ne peut partir que des fichiers d’avant ce message.",
        ).into(),
        VariantRefusal::UntrackedChanged => tr(
            "One of the files you chose to take along is gone or is now tracked by Git. Start again to see the current list.",
            "Un des fichiers choisis à emporter a disparu ou est maintenant suivi par Git. Recommence pour voir la liste actuelle.",
        ).into(),
        VariantRefusal::TaskExists => tr(
            "The folder of the new session is already taken. Start again to get another one.",
            "Le dossier de la nouvelle session est déjà pris. Recommence pour en obtenir un autre.",
        ).into(),
        VariantRefusal::VariantDeleted => tr(
            "This new session was created, then deleted. Start again to create another one.",
            "Cette nouvelle session a été créée, puis supprimée. Recommence pour en créer une autre.",
        ).into(),
        VariantRefusal::Busy => tr(
            "The harness is busy with this session. Try again in a moment.",
            "Le harness est occupé avec cette session. Réessaie dans un instant.",
        ).into(),
        VariantRefusal::Other => tr_format!("The harness refused: {}", "Le harness a refusé : {}", refused.reason),
    }
}

pub fn stop(stop: &Stop) -> String {
    match stop {
        Stop::Refused(refused) => refusal(refused),
        Stop::NoVariant(refused) => no_branch(refused),
        Stop::Failed(reason) => reason.clone(),
        Stop::Interrupted => tr(
            "The connection closed before the rest. Choose the message again to go on.",
            "La connexion s’est fermée avant la suite. Choisis à nouveau le message pour continuer.",
        ).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    fn both(say: impl Fn() -> String) -> [String; 2] {
        [Language::English, Language::French].map(|language| with_language(language, &say))
    }

    #[test]
    fn chaque_refus_a_sa_phrase_dans_les_deux_langues_et_nomme_les_fichiers() {
        use TurnHistoryRefusal::*;
        let codes = [TurnRunning, TopChanged, RedoExpired, FilesChanged, FilesProtected, CheckpointMissing, EngineNotStopped, Busy];
        let mut seen = std::collections::HashSet::new();
        for code in codes {
            let refused = TurnHistoryRefused { code, reason: "HOST".into(), top: None, paths: matches!(code, FilesChanged | FilesProtected).then(|| vec!["src/a.rs".into()]) };
            let [en, fr] = both(|| refusal(&refused));
            assert_ne!(en, fr, "{code:?}");
            assert!(!en.contains("HOST") && !fr.contains("HOST"), "{code:?}");
            assert_eq!(en.contains("src/a.rs"), refused.paths.is_some(), "{en}");
            assert_eq!(fr.contains("src/a.rs"), refused.paths.is_some(), "{fr}");
            assert!(seen.insert(en));
        }
        use VariantRefusal as V;
        for code in [V::AnchorUnknown, V::NoRepository, V::NoCommit, V::CheckpointMissing, V::SourceMissing, V::UntrackedChanged, V::TaskExists, V::VariantDeleted] {
            let [en, fr] = both(|| no_branch(&VariantRefused { code, reason: "HOST".into() }));
            assert_ne!(en, fr, "{code:?}");
            assert!(!en.contains("HOST"));
            assert!(seen.insert(en), "{code:?}");
        }
        // Un motif plus récent garde la phrase de l'hôte.
        let later = TurnHistoryRefused { code: Other, reason: "HOST".into(), top: None, paths: None };
        assert!(both(|| refusal(&later)).iter().all(|said| said.contains("HOST")));
    }

    #[test]
    fn une_longue_liste_est_comptee() {
        let paths: Vec<String> = (1..=7).map(|n| format!("{n}.txt")).collect();
        assert_eq!(both(|| named(&paths)), ["1.txt, 2.txt, 3.txt, 4.txt, 5.txt and 2 more", "1.txt, 2.txt, 3.txt, 4.txt, 5.txt et 2 autres"]);
        assert_eq!(both(|| named(&paths[..6]))[0], "1.txt, 2.txt, 3.txt, 4.txt, 5.txt and 1 more");
    }
}
