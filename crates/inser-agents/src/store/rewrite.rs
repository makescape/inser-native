//! Un court texte réécrit par un modèle, hors de toute session (`harness_rewrite_text`) : la
//! dictée s'en sert pour nettoyer ce qu'elle a entendu.
use super::*;
use crate::defaults::offered_engines;
use crate::harness::client::REWRITE_TEXT_METHOD;
use crate::harness::{EngineDescriptor, HarnessFuture, RewriteText, RewrittenText, harness_client};
use crate::model_visibility::same_engine;

/// Avec quoi réécrire. Tout absent : un modèle rapide du premier moteur qui sait le faire.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewriteWith {
    pub engine: Option<String>,
    pub account: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl AgentsStore {
    /// Le harness connecté sait réécrire un texte.
    pub fn rewrite_offered(&self) -> bool {
        self.session_method(REWRITE_TEXT_METHOD, self.session_protocols.rewrite_text_protocol) && !self.rewrite_engines().is_empty()
    }

    /// Les moteurs qui le savent, Claude d'abord : son modèle rapide est le choix de départ.
    pub fn rewrite_engines(&self) -> Vec<&EngineDescriptor> {
        let mut engines: Vec<_> = offered_engines(&self.engines).into_iter().filter(|e| matches!(same_engine(&e.id), "claude" | "codex")).collect();
        engines.sort_by_key(|e| same_engine(&e.id) != "claude");
        engines
    }

    /// Le moteur et le compte qui serviront : ceux choisis s'ils sont encore là.
    pub fn rewrite_target(&self, with: &RewriteWith) -> Option<(String, Option<String>)> {
        let engines = self.rewrite_engines();
        let chosen = with.engine.as_deref().and_then(|id| engines.iter().find(|e| same_engine(&e.id) == same_engine(id)));
        let engine = chosen.or(engines.first())?;
        let account = with.account.as_deref().filter(|_| chosen.is_some());
        Some((engine.id.clone(), self.account_on(&engine.id, account).map(|a| a.account.id.clone())))
    }

    /// `None` : ce harness ne le sait pas.
    pub fn rewrite_text(&self, with: &RewriteWith, instructions: String, text: String, cx: &mut App) -> Option<HarnessFuture<RewrittenText>> {
        let (engine, account) = self.rewrite_target(with).filter(|_| self.rewrite_offered())?;
        // Un modèle choisi pour un moteur parti ne dit rien à un autre.
        let kept = with.engine.as_deref().is_none_or(|id| same_engine(id) == same_engine(&engine));
        let only = |value: &Option<String>| value.clone().filter(|_| kept);
        Some(harness_client(cx).rewrite_text(RewriteText {
            engine: same_engine(&engine).to_owned(), account, model: only(&with.model), effort: only(&with.effort), instructions, text,
        }))
    }
}
