//! Port de `settings/fallbacks.ts` — page « Repli de quota » (pur). La politique est celle de
//! `engine-fallbacks.json` : pour une instance source, ses instances de relais dans l'ordre. Une
//! liste vide est un refus explicite ; une instance absente de la politique n'est jamais touchée.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;

use crate::harness::{EngineDescriptor, InstanceAvailability, InstanceView};

use super::providers::instance_name;

/// Clés triées, comme le harness les rend (BTreeMap côté Rust).
pub type Policy = BTreeMap<String, Vec<String>>;

/// Une instance nommée par la politique, telle que la machine la connaît (ou pas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRef {
    pub id: String,
    pub name: String,
    /// Le moteur de l'instance, `None` pour un id inconnu de la machine.
    pub driver: Option<String>,
    /// Inconnue de `harness_provider_instances` : passée au moment du relais.
    pub unknown: bool,
    /// Désactivée explicitement, indépendamment du libellé et des motifs du serveur.
    pub disabled: bool,
    /// Indisponible ou désactivée : passée au moment du relais, avec sa raison.
    pub skipped: Option<String>,
}

/// Ce que la page dit d'un id de la politique, d'après les instances lues (`None` : pas encore lues).
pub fn instance_ref(id: &str, instances: Option<&[InstanceView]>, engines: &[EngineDescriptor]) -> InstanceRef {
    let Some(view) = instances.and_then(|all| all.iter().find(|v| v.id == id)) else {
        return InstanceRef { id: id.into(), name: id.into(), driver: None, unknown: instances.is_some(), disabled: false, skipped: None };
    };
    let engine = engines.iter().find(|e| e.id == view.driver);
    let skipped = match &view.availability {
        InstanceAvailability::Disabled => Some(tr("disabled", "désactivée").to_string()),
        InstanceAvailability::Unavailable(reason) => Some(reason.clone()),
        InstanceAvailability::Ready => None,
    };
    InstanceRef { id: id.into(), name: instance_name(view, engine), driver: Some(view.driver.clone()), unknown: false, disabled: matches!(view.availability, InstanceAvailability::Disabled), skipped }
}

/// Les sources de la politique, dans l'ordre où le harness les rend (clés triées).
pub fn sources(policy: &Policy) -> Vec<String> {
    policy.keys().cloned().collect()
}

/// Les instances qui peuvent devenir une source : celles que la politique ne nomme pas encore.
pub fn free_sources<'a>(policy: &Policy, instances: &'a [InstanceView]) -> Vec<&'a InstanceView> {
    instances.iter().filter(|v| !policy.contains_key(&v.id)).collect()
}

/// Ce qu'une chaîne peut encore recevoir : ni la source, ni une instance déjà listée.
pub fn candidates<'a>(source: &str, chain: &[String], instances: &'a [InstanceView]) -> Vec<&'a InstanceView> {
    instances.iter().filter(|v| v.id != source && !chain.contains(&v.id)).collect()
}

/// Déplace un élément d'une liste ordonnée (rien ne bouge au bord).
pub fn move_item<T: Clone>(list: &[T], index: usize, delta: isize) -> Vec<T> {
    let mut out = list.to_vec();
    let to = index as isize + delta;
    if index >= list.len() || to < 0 || to as usize >= list.len() {
        return out;
    }
    let item = out.remove(index);
    out.insert(to as usize, item);
    out
}

/// La politique avec la chaîne d'une source remplacée ; `None` retire la source.
pub fn with_chain(policy: &Policy, source: &str, chain: Option<&[String]>) -> Policy {
    let mut out: Policy = policy.iter().filter(|(k, _)| k.as_str() != source).map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some(chain) = chain {
        out.insert(source.into(), chain.to_vec());
    }
    out
}

/// Deux chaînes identiques (même ordre) ?
pub fn same_chain(a: Option<&[String]>, b: &[String]) -> bool {
    a.is_some_and(|a| a == b)
}

/// Résumé d'une chaîne : « Jamais de relais » pour un refus explicite, sinon le nombre de relais.
pub fn chain_summary(chain: &[String]) -> String {
    if chain.is_empty() {
        return tr("No fallback. The session will wait for its quota window to reset.", "Jamais de relais : la session attend la réouverture de sa fenêtre").into();
    }
    tr_format!("{} fallback{}, tried in order", "{} relais, essayé{} dans l'ordre", chain.len(), if chain.len() > 1 { "s" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::AuthMethod;
    use crate::settings::providers::tests::view;

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn fixtures() -> (Vec<EngineDescriptor>, Vec<InstanceView>) {
        let mut claude = crate::settings::pages::tests::engine("claude");
        claude.provider_name = "Anthropic".into();
        let instances = vec![
            InstanceView { borrowed: true, ..view("claude-cli", "claude") },
            InstanceView { default: true, ..view("claude", "claude") },
            InstanceView {
                label: Some("Clé équipe".into()),
                auth: AuthMethod::ApiKey,
                availability: InstanceAvailability::Disabled,
                ..view("claude-cle", "claude")
            },
            InstanceView {
                default: true,
                availability: InstanceAvailability::Unavailable("OPENAI_API_KEY : clé absente du coffre de la machine".into()),
                ..view("codex", "codex")
            },
        ];
        (vec![claude], instances)
    }

    /// « relais : une instance nommée par la politique, connue, désactivée, indisponible ou inconnue »
    #[test]
    fn instance_nommee() {
        let (engines, instances) = fixtures();
        let r = |id| instance_ref(id, Some(&instances), &engines);
        assert_eq!(
            r("claude"),
            InstanceRef { id: "claude".into(), name: "Anthropic".into(), driver: Some("claude".into()), unknown: false, disabled: false, skipped: None }
        );
        assert_eq!(r("claude-cli").name, "CLI account");
        assert_eq!((r("claude-cle").name, r("claude-cle").skipped), ("Clé équipe".into(), Some("disabled".into())));
        assert_eq!(r("codex").skipped.as_deref(), Some("OPENAI_API_KEY : clé absente du coffre de la machine"));
        assert_eq!(r("ailleurs"), InstanceRef { id: "ailleurs".into(), name: "ailleurs".into(), driver: None, unknown: true, disabled: false, skipped: None });
        assert!(!instance_ref("ailleurs", None, &engines).unknown);
        assert!(r("claude-cle").disabled);
        assert!(!r("codex").disabled);
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(r("claude-cle").skipped.as_deref(), Some("désactivée"));
            assert!(r("claude-cle").disabled);
            let down = [InstanceView { availability: InstanceAvailability::Unavailable("désactivée".into()), ..view("codex", "codex") }];
            assert!(!instance_ref("codex", Some(&down), &engines).disabled);
        });
    }

    /// « relais : sources libres, candidats d'une chaîne (ni la source ni un doublon) »
    #[test]
    fn sources_et_candidats() {
        let (_, instances) = fixtures();
        let policy: Policy = [("claude".to_string(), sv(&["codex"])), ("claude-cle".to_string(), vec![])].into();
        assert_eq!(sources(&policy), sv(&["claude", "claude-cle"]));
        assert_eq!(free_sources(&policy, &instances).iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["claude-cli", "codex"]);
        assert_eq!(candidates("claude", &sv(&["codex"]), &instances).iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["claude-cli", "claude-cle"]);
    }

    /// « relais : réordonner, remplacer ou retirer une chaîne sans toucher aux autres »
    #[test]
    fn reordonner_remplacer_retirer() {
        assert_eq!(move_item(&sv(&["a", "b", "c"]), 2, -1), sv(&["a", "c", "b"]));
        assert_eq!(move_item(&sv(&["a", "b", "c"]), 0, -1), sv(&["a", "b", "c"]));
        assert_eq!(move_item(&sv(&["a", "b", "c"]), 2, 1), sv(&["a", "b", "c"]));
        let policy: Policy = [("claude".to_string(), sv(&["codex"])), ("codex".to_string(), vec![])].into();
        let expect = |pairs: &[(&str, &[&str])]| -> Policy { pairs.iter().map(|(k, v)| (k.to_string(), sv(v))).collect() };
        assert_eq!(with_chain(&policy, "claude", Some(&sv(&["claude-cli", "codex"]))), expect(&[("claude", &["claude-cli", "codex"]), ("codex", &[])]));
        assert_eq!(with_chain(&policy, "claude", None), expect(&[("codex", &[])]));
        assert_eq!(with_chain(&policy, "claude-cli", Some(&[])), expect(&[("claude", &["codex"]), ("codex", &[]), ("claude-cli", &[])]));
        assert_eq!(policy, expect(&[("claude", &["codex"]), ("codex", &[])]));
        assert!(same_chain(Some(&sv(&["a", "b"])), &sv(&["a", "b"])));
        assert!(!same_chain(Some(&sv(&["a", "b"])), &sv(&["b", "a"])));
        assert!(!same_chain(None, &[]));
    }

    /// « relais : résumé d'une chaîne, refus explicite compris »
    #[test]
    fn resume_d_une_chaine() {
        assert_eq!(chain_summary(&[]), "No fallback. The session will wait for its quota window to reset.");
        assert_eq!(chain_summary(&sv(&["a"])), "1 fallback, tried in order");
        assert_eq!(chain_summary(&sv(&["a", "b"])), "2 fallbacks, tried in order");
    }
}
