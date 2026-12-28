//! Seuls les refus explicites de la réduction manuelle renseignent sa disponibilité.
//! Un moteur peut réduire lui-même son historique avant le contrôle de runtime.context.

use inser_core::i18n::tr;

#[derive(Clone, Copy)]
pub(super) enum Restriction {
    ContextOff,
    Engine,
    Build,
}

impl Restriction {
    pub(super) fn from_error(error: &str) -> Option<Self> {
        match engine_reason(error) {
            "the harness's compaction requires runtime.context for this task" => Some(Self::ContextOff),
            "this engine does not support the harness's compaction" => Some(Self::Engine),
            "experimental loop (runtime.context, runtime.verify) missing from this build: orcharness built without the orchestration feature" => Some(Self::Build),
            _ => None,
        }
    }

    pub(super) fn text(self) -> &'static str {
        match self {
            Self::ContextOff => tr(
                "To reduce context in this thread, enable runtime.context on this profile. A harness restart may be enough. You may need one more turn.",
                "Pour réduire ce fil, active runtime.context sur ce profil. Une relance du harness peut suffire. Un nouveau tour est parfois nécessaire.",
            ),
            Self::Engine => tr(
                "This engine doesn’t support manual context reduction in this session. You can continue here or start a new session.",
                "Ce moteur ne permet pas de réduire manuellement le contexte de cette session. Tu peux continuer ici ou ouvrir une nouvelle session.",
            ),
            Self::Build => tr(
                "This version of the Kernel doesn’t include context reduction. You can continue here or use a Kernel with orchestration enabled.",
                "Cette version du Kernel n’inclut pas la réduction du contexte. Tu peux continuer ici ou utiliser un Kernel avec l’orchestration activée.",
            ),
        }
    }
}

fn engine_reason(error: &str) -> &str {
    error.strip_prefix("engine: ").unwrap_or(error)
}

/// Une erreur inconnue reste disponible en entier pour le diagnostic.
pub(super) fn known(task_id: &str, error: &str) -> Option<&'static str> {
    if let Some(restriction) = Restriction::from_error(error) {
        return Some(restriction.text());
    }
    let task_reason = error.strip_prefix("task ").and_then(|s| s.strip_prefix(task_id)).and_then(|s| s.strip_prefix(' '));
    Some(match engine_reason(error) {
        "compaction needs an open, idle session" | "the session is not open" | "the task is over" => tr(
            "Open the session and wait for the current turn to finish before reducing the context.",
            "Ouvre la session et attends la fin du tour en cours avant de réduire le contexte.",
        ),
        "the agent is still working: wait for the end of the turn" | "compaction needs an idle Grok conversation" => tr(
            "The engine is busy. Wait for the turn to finish before reducing the context.",
            "Le moteur est occupé. Attends la fin du tour avant de réduire le contexte.",
        ),
        "no completed Grok history to reduce" => tr(
            "Grok has no completed turns to summarize yet. Try again after a turn finishes.",
            "Grok n’a encore aucun tour terminé à résumer. Réessaie après la fin d’un tour.",
        ),
        "history too large for a safe compaction" | "recent exchanges too large" => tr(
            "The conversation is too long to reduce safely. Start a new session to get a fresh context.",
            "La conversation est trop longue pour une réduction sûre. Ouvre une nouvelle session pour repartir d’un contexte neuf.",
        ),
        "summary too large" => tr(
            "The engine’s summary was too long. Try again or start a new session.",
            "Le résumé du moteur était trop long. Réessaie ou ouvre une nouvelle session.",
        ),
        _ if task_reason == Some("is compacting its context") => tr(
            "Another reduction is in progress. Wait for it to finish, then check the thread.",
            "Une autre réduction est en cours. Attends sa fin, puis vérifie le fil.",
        ),
        _ if task_reason == Some("is switching engines: try again in a moment") => tr(
            "The session is switching engines. Check the selected engine before trying again.",
            "La session change de moteur. Vérifie le moteur sélectionné avant de réessayer.",
        ),
        _ => return None,
    })
}
