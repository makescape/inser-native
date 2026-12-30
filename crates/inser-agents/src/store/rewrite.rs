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

    /// Les moteurs qui le savent et que l'organisation permet, Claude d'abord : son modèle rapide est le
    /// choix de départ.
    pub fn rewrite_engines(&self) -> Vec<&EngineDescriptor> {
        self.rewriters().into_iter().filter(|e| self.engine_lock(&e.id, None).is_none()).collect()
    }

    /// Pourquoi l'un d'eux manque, quand c'est l'organisation qui l'interdit.
    pub fn rewrite_lock(&self) -> Option<String> {
        self.rewriters().into_iter().find_map(|e| self.engine_lock(&e.id, None))
    }

    fn rewriters(&self) -> Vec<&EngineDescriptor> {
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

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    use super::*;
    use crate::harness::mock::{MockHarness, MockOptions};
    use crate::harness::{HarnessClient, PolicyView, set_harness_client};
    use crate::review::agent_review::AgentReviews;

    /// Un moteur que l'organisation interdit ne se propose ni pour relire ni pour réécrire.
    #[gpui_kit::test]
    fn un_moteur_interdit_n_est_ni_relecteur_ni_redacteur(cx: &mut TestAppContext) {
        let policy = |engines: &[&str]| -> PolicyView {
            serde_json::from_value(json!({ "state": "applied", "organization": "Exemple", "digest": "d1", "problem": null, "rules": { "engines": engines } })).unwrap()
        };
        let mock = MockHarness::new(MockOptions { policy: Some(policy(&["codex"])), rpc_protocol: Some(4), fixtures: true, ..MockOptions::instant() });
        let store = cx.update(|cx| {
            crate::persist::set_storage(cx, crate::persist::Storage::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock)));
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let task = store.update(cx, |s, cx| s.connect(cx));
        cx.run_until_parked();
        cx.foreground_executor().block_test(task);
        let rule = |engines: &[&str], cx: &mut TestAppContext| {
            let policy = Some(policy(engines));
            store.update(cx, |s, _| {
                (s.policy.view, s.policy.file, s.policy.local) = (policy.clone(), policy.clone(), policy);
                s.session_protocols.offline_session_protocol = Some(1);
                s.rooted_starts = true;
            });
            cx.update(|cx| AgentReviews::offer(cx))
        };
        let families = |offer: &crate::review::agent_review::Offer| offer.readers.iter().map(|r| same_engine(&r.engine).to_string()).collect::<Vec<_>>();

        let both = rule(&["claude", "codex"], cx);
        assert_eq!((families(&both), both.refusal.clone()), (vec!["claude".to_string(), "codex".into()], None));
        let one = rule(&["codex"], cx);
        assert_eq!((families(&one), one.refusal.clone()), (vec!["codex".to_string()], None));
        // Le seul moteur permis sert deux fois, plutôt qu'un second refusé par le harness.
        assert_eq!(AgentReviews::second(&one.readers, &one.readers[0].engine), Some(one.readers[0].clone()));
        let kept = RewriteWith { engine: Some("claude".into()), ..RewriteWith::default() };
        assert_eq!(store.read_with(cx, |s, _| s.rewrite_target(&kept)).map(|(engine, _)| same_engine(&engine).to_string()), Some("codex".into()));

        // Choisi avant la règle, il ne part pas non plus.
        let pr: inser_core::session_panel::pr_link::PrSnapshot = serde_json::from_value(json!({
            "pr": { "host": "github.com", "owner": "o", "repo": "p", "number": 7 }, "url": "https://github.com/o/p/pull/7", "title": "t", "state": "OPEN",
            "baseRef": "main", "headRef": "f", "headSha": "a".repeat(40), "headOwner": "o", "account": "a", "observedAtMs": 1,
        })).unwrap();
        with_language(Language::French, || {
            let (claude, codex) = (both.readers[0].clone(), both.readers[1].clone());
            let refused = cx.update(|cx| AgentReviews::install(cx, None).update(cx, |r, cx| r.begin("desk-m", "/p", &pr, codex, claude, cx)));
            assert_eq!(refused.unwrap_err(), "Exemple n’autorise pas Claude Code.");
            let none = rule(&["opencode"], cx);
            assert!(none.readers.is_empty() && none.refusal.unwrap().starts_with("Exemple n’autorise pas"));
        });
    }
}
