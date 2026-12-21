//! US38 · Le texte rendu d'un prompt MCP inséré dans le brouillon d'un fil, sur un geste
//! volontaire, sans jamais l'envoyer.
//!
//! Le texte vient d'un serveur externe : il s'ajoute après le brouillon existant, qui reste intact
//! en tête. Un résultat qui commencerait par `/` se lirait comme une commande au moment de l'envoi
//! (`/goal`, commandes du moteur) : il est refusé. La dernière insertion d'un fil reste en mémoire
//! (jamais persistée) le temps de l'annuler : l'annulation rend le brouillon exact d'avant, mais
//! seulement si le brouillon n'a pas été retouché depuis.
//!
//! Entité globale : [`PromptInserts::global`] ; elle notifie à chaque insertion ou annulation.

use std::collections::BTreeMap;

use gpui_kit::{App, AppContext, Context, Entity, Global};
use inser_core::i18n::tr;

use super::drafts::DraftsStore;
use crate::harness::MCP_PROMPT_TEXT_MAX;

/// Pourquoi un texte n'est pas inséré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptRefusal {
    Empty,
    Invalid,
    LooksLikeCommand,
}

impl PromptRefusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::Empty => tr("The prompt returned no text.", "Le prompt n’a rendu aucun texte."),
            Self::Invalid => tr(
                "This text is too long or contains a forbidden character. Nothing was inserted.",
                "Ce texte est trop long ou contient un caractère interdit. Rien n’a été inséré.",
            ),
            Self::LooksLikeCommand => tr(
                "This text starts with “/” and would be read as a command. Nothing was inserted.",
                "Ce texte commence par « / » et serait lu comme une commande. Rien n’a été inséré.",
            ),
        }
    }
}

/// Le brouillon après insertion : le brouillon tel quel, une ligne vide, puis le texte.
pub fn insert_text(draft: &str, text: &str) -> Result<String, PromptRefusal> {
    if text.trim().is_empty() {
        return Err(PromptRefusal::Empty);
    }
    if text.contains('\0') || text.len() > MCP_PROMPT_TEXT_MAX {
        return Err(PromptRefusal::Invalid);
    }
    let joined = if draft.trim().is_empty() {
        text.to_string()
    } else {
        let sep = if draft.ends_with("\n\n") {
            ""
        } else if draft.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        format!("{draft}{sep}{text}")
    };
    if joined.trim_start().starts_with('/') {
        return Err(PromptRefusal::LooksLikeCommand);
    }
    Ok(joined)
}

/// La dernière insertion d'un fil, en mémoire seulement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptInsert {
    pub server: String,
    pub prompt: String,
    before: String,
    after: String,
}

#[derive(Default)]
pub struct PromptInserts {
    records: BTreeMap<String, PromptInsert>,
}

struct PromptInsertsGlobal(Entity<PromptInserts>);
impl Global for PromptInsertsGlobal {}

impl PromptInserts {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<PromptInsertsGlobal>() {
            return g.0.clone();
        }
        let e = cx.new(|_| Self::default());
        cx.set_global(PromptInsertsGlobal(e.clone()));
        e
    }

    /// Ajoute `text` au brouillon de `task`. Les pièces jointes et extraits restent tels quels.
    /// Rien n'est envoyé.
    pub fn insert(&mut self, task: &str, server: &str, prompt: &str, text: &str, cx: &mut Context<Self>) -> Result<(), PromptRefusal> {
        let drafts = DraftsStore::global(cx);
        let mut draft = drafts.read(cx).draft(task);
        let after = insert_text(&draft.text, text)?;
        let before = std::mem::replace(&mut draft.text, after.clone());
        drafts.update(cx, |d, cx| d.set_draft(task, draft, cx));
        self.records.insert(task.to_string(), PromptInsert { server: server.into(), prompt: prompt.into(), before, after });
        cx.notify();
        Ok(())
    }

    /// La dernière insertion de `task`, tant que le brouillon montré (`current`) est celui
    /// qu'elle a produit.
    pub fn pending(&self, task: &str, current: &str) -> Option<&PromptInsert> {
        self.records.get(task).filter(|r| r.after == current)
    }

    /// Annule la dernière insertion : le brouillon d'avant revient, s'il n'a pas été retouché
    /// depuis. `false` : rien n'est changé.
    pub fn undo(&mut self, task: &str, cx: &mut Context<Self>) -> bool {
        let Some(record) = self.records.remove(task) else { return false };
        cx.notify();
        let drafts = DraftsStore::global(cx);
        let mut draft = drafts.read(cx).draft(task);
        if draft.text != record.after {
            return false;
        }
        draft.text = record.before;
        drafts.update(cx, |d, cx| d.set_draft(task, draft, cx));
        true
    }

    /// Garde le texte inséré : l'insertion n'est plus annulable.
    pub fn keep(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.records.remove(task).is_some() {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion_apres_le_brouillon_intact() {
        assert_eq!(insert_text("", "Read oranges locally.").unwrap(), "Read oranges locally.");
        assert_eq!(insert_text("Été", "Lis.").unwrap(), "Été\n\nLis.");
        assert_eq!(insert_text("Été\n", "Lis.").unwrap(), "Été\n\nLis.");
        assert_eq!(insert_text("Été\n\n", "Lis.").unwrap(), "Été\n\nLis.");
        assert_eq!(insert_text("Été", "/goal pause").unwrap(), "Été\n\n/goal pause", "une commande après du texte reste du texte");
        assert_eq!(insert_text("  ", "/goal pause"), Err(PromptRefusal::LooksLikeCommand));
        assert_eq!(insert_text("", "  /plan"), Err(PromptRefusal::LooksLikeCommand));
        assert_eq!(insert_text("x", " \n"), Err(PromptRefusal::Empty));
        assert_eq!(insert_text("x", "a\0b"), Err(PromptRefusal::Invalid));
        assert_eq!(insert_text("x", &"a".repeat(MCP_PROMPT_TEXT_MAX + 1)), Err(PromptRefusal::Invalid));
    }
}
