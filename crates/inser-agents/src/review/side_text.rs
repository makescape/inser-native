//! Les textes du chat latéral d'une session (partie pure de `review/side.ts`, lot 4, V3, AC-4.1),
//! d'après Codescape (`side_chat.rs`) : son premier message porte la fin du fil de la session, puis
//! la question ; le fil du chat ne montre que la question. Le store `useSideChats` (qui démarre la
//! tâche par le store principal) vit avec le store du mode Agents.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{Block, Entry, MessageKind, Role};

/// Où s'arrête le contexte du premier message et où commence la question.
pub const QUESTION_MARK: &str = "\n\n— Question —\n";
/// Ce que le premier message porte au plus du fil de la session, en caractères.
pub const CONTEXT_CHARS: usize = 6000;

/// La fin du fil de la session, en messages et réponses : ce qu'apprend le chat latéral
/// (`max` : [`CONTEXT_CHARS`] dans l'original).
pub fn transcript_tail(title: &str, entries: &[Entry], max: usize) -> String {
    let mut lines: Vec<String> = vec![];
    for entry in entries {
        let who = match entry.role {
            Role::User => tr("User", "Utilisateur"),
            Role::Assistant if entry.message != Some(MessageKind::Progress) => "Agent",
            _ => continue,
        };
        for text in entry.content.iter().filter_map(Block::message_text) {
            if !text.trim().is_empty() {
                lines.push(tr_format!("{who}: {}", "{who} : {}", text.trim()));
            }
        }
    }
    let mut tail = String::new();
    for line in lines.iter().rev() {
        if tail.chars().count() + line.chars().count() > max {
            break;
        }
        tail = if tail.is_empty() { line.clone() } else { format!("{line}\n\n{tail}") };
    }
    tr_format!(
        "Session “{title}”\n\n{}",
        "Session « {title} »\n\n{}",
        if tail.is_empty() { tr("(empty thread)", "(fil vide pour l’instant)") } else { &tail }
    )
}

/// Le premier message du chat latéral : la consigne, la fin du fil, puis la question.
pub fn with_context(context: &str, question: &str) -> String {
    tr_format!(
        "You’re a side chat for a work session on this project. Answer the user’s questions without editing files. Here are the most recent messages from that session:\n\n{context}{QUESTION_MARK}{question}",
        "Tu es un chat latéral ouvert à côté d’une session de travail sur ce projet. Réponds aux questions de l’utilisateur sans modifier de fichiers. Voici la fin de cette session :\n\n{context}{QUESTION_MARK}{question}"
    )
}

/// Ce que le fil du chat montre d'un message de l'utilisateur : la question seule.
pub fn shown_question(text: &str) -> &str {
    match text.rfind(QUESTION_MARK) {
        Some(at) => &text[at + QUESTION_MARK.len()..],
        None => text,
    }
}

/// L'heure de création d'une tâche, tirée de son id (`desk-<ms>-…`) ; 0 sinon.
pub fn created_at(id: &str) -> i64 {
    id.strip_prefix("desk-").and_then(|r| r.split_once('-')).and_then(|(ms, _)| ms.parse().ok()).unwrap_or(0)
}

/// Le dernier chat latéral de `main` que la fenêtre connaît : parmi `sides` (id d'une tâche et la
/// session dont elle est le chat latéral, `catalog[id].side`), ceux dont la tâche est connue.
pub fn last_side_chat<'a>(sides: impl IntoIterator<Item = (&'a str, Option<&'a str>)>, known: impl Fn(&str) -> bool, main: &str) -> Option<String> {
    sides
        .into_iter()
        .filter(|(id, side)| *side == Some(main) && known(id))
        .max_by_key(|(id, _)| created_at(id))
        .map(|(id, _)| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(role: Role, text: &str, message: Option<MessageKind>) -> Entry {
        Entry { v: 1, seq: 0, ts_ms: 0, turn: None, role, message, content: vec![Block::text(text)], origin: None }
    }

    /// side.test.ts « le contexte : la fin du fil, sans les mots dits en travaillant ; la question seule à l'écran »
    #[test]
    fn contexte_et_question() {
        let entries = [
            entry(Role::User, "Ajoute une remise", None),
            entry(Role::Assistant, "Je lis le code…", Some(MessageKind::Progress)),
            entry(Role::Assistant, "Remise ajoutée dans cart.rs", Some(MessageKind::Final)),
        ];
        let context = transcript_tail("Remise", &entries, 1000);
        assert!(context.starts_with("Session “Remise”"));
        assert!(context.contains("User: Ajoute une remise\n\nAgent: Remise ajoutée dans cart.rs"));
        assert!(!context.contains("Je lis le code"));
        let short = transcript_tail("Remise", &entries, 40);
        assert!(short.contains("Agent: Remise ajoutée"));
        assert!(!short.contains("Ajoute une remise"));
        assert!(transcript_tail("Vide", &[], 100).contains("empty thread"));
        let message = with_context("Session « X »", "Pourquoi ce test échoue ?");
        assert!(message.contains(QUESTION_MARK));
        assert_eq!(shown_question(&message), "Pourquoi ce test échoue ?");
        assert_eq!(shown_question("sans contexte"), "sans contexte");
    }

    #[test]
    fn question_francaise_lisible_une_fois_la_langue_changee() {
        let question = "Which file says « prêt »?";
        let entries = [entry(Role::User, "Résume main.rs", None)];
        let message = inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let context = transcript_tail("État", &entries, 1000);
            assert_eq!(context, "Session « État »\n\nUtilisateur : Résume main.rs");
            with_context(&context, question)
        });
        assert!(message.contains("sans modifier de fichiers"));
        assert_eq!(shown_question(&message), question);
        assert!(with_context("", question).contains("without editing files"));
    }

    #[test]
    fn dernier_chat_lateral() {
        let sides = [("desk-100-a", Some("desk-1-m")), ("desk-300-b", Some("desk-1-m")), ("desk-200-c", Some("desk-1-m")), ("desk-400-d", Some("autre"))];
        assert_eq!(last_side_chat(sides, |id| id != "desk-300-b", "desk-1-m").as_deref(), Some("desk-200-c"));
        assert_eq!(last_side_chat(sides, |_| false, "desk-1-m"), None);
    }
}
