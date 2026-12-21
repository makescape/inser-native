//! Port de `settings/providers.ts` — textes et regroupements de la page « Fournisseurs » (pur).
//! Rien d'inventé : seulement `InstanceView` et `EngineDescriptor`.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::harness::{AuthMethod, EndpointModel, EngineDescriptor, InstanceAvailability, InstanceView};

/// Nom d'une instance : son libellé, sinon celui que la fenêtre lui donne.
pub fn instance_name(v: &InstanceView, engine: Option<&EngineDescriptor>) -> String {
    if let Some(label) = v.label.as_deref().filter(|l| !l.is_empty()) {
        return label.to_string();
    }
    if v.borrowed {
        return tr("CLI account", "Compte du CLI").into();
    }
    if v.default {
        return engine.map_or_else(|| v.id.clone(), |e| e.provider_name.clone());
    }
    v.legacy_account.clone().unwrap_or_else(|| v.id.clone())
}

/// Comment l'instance se connecte, en quelques mots (« Abonnement », « Clé d'API · Anthropic »).
pub fn method_label(v: &InstanceView, engine: Option<&EngineDescriptor>) -> String {
    match v.auth {
        AuthMethod::Subscription => tr("Subscription", "Abonnement").into(),
        AuthMethod::AgentProviders => tr("Agent providers", "Fournisseurs de l'agent").into(),
        AuthMethod::ApiKey => {
            if let Some(url) = v.base_url.as_deref().filter(|u| !u.is_empty()) {
                return tr_format!("API key · {url}", "Clé d'API · {url}");
            }
            let endpoint = match v.endpoint {
                Some(id) => Some(
                    engine
                        .and_then(|e| e.api_endpoints.iter().find(|a| a.id == id))
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| serde_json::to_value(id).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()),
                ),
                None => engine.and_then(|e| e.api_endpoints.first()).map(|a| a.name.clone()),
            };
            match endpoint {
                Some(name) if !name.is_empty() => tr_format!("API key · {name}", "Clé d'API · {name}"),
                _ => tr("API key", "Clé d'API").into(),
            }
        }
    }
}

/// Ce qu'on sait de la clé d'une instance facturée à l'API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Stored,
    Missing,
}

/// La clé au coffre (instance prête ou désactivée), absente selon la raison du harness, sinon rien.
pub fn key_state(auth: AuthMethod, availability: &InstanceAvailability) -> Option<KeyState> {
    if auth != AuthMethod::ApiKey {
        return None;
    }
    match availability {
        InstanceAvailability::Unavailable(reason) => reason.contains("clé absente du coffre").then_some(KeyState::Missing),
        _ => Some(KeyState::Stored),
    }
}

/// L'instance peut être retirée : ni l'instance par défaut, ni le login du CLI.
pub fn removable(v: &InstanceView) -> bool {
    !v.default && !v.borrowed
}

/// L'activation se lit : une instance indisponible ne dit pas si elle est activée.
pub fn enabled_of(availability: &InstanceAvailability) -> Option<bool> {
    match availability {
        InstanceAvailability::Unavailable(_) => None,
        InstanceAvailability::Ready => Some(true),
        InstanceAvailability::Disabled => Some(false),
    }
}

/// Ce que fait le retrait, dit avant de confirmer.
pub fn remove_warning(v: &InstanceView) -> &'static str {
    if v.legacy_account.is_some() {
        return tr(
            "The harness will sign out the account, cancel any pending sign-in, and delete the account folder.",
            "Le harness déconnecte le compte (une connexion en cours est annulée) puis supprime son dossier.",
        );
    }
    if v.auth == AuthMethod::ApiKey {
        return tr(
            "The key will be removed from this machine’s vault and its folder deleted. Sessions must stop using the instance first.",
            "Sa clé est retirée du coffre de la machine, puis son dossier est effacé. Refusé tant qu'une session travaille avec elle.",
        );
    }
    tr("The harness will remove this instance from this machine.", "Le harness retire cette instance de la machine.")
}

/// Les instances d'un moteur, et son descripteur s'il est connu.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceGroup {
    pub driver: String,
    pub engine: Option<EngineDescriptor>,
    pub instances: Vec<InstanceView>,
}

/// Les instances groupées par moteur, dans l'ordre où le harness les liste.
pub fn group_by_driver(instances: &[InstanceView], engines: &[EngineDescriptor]) -> Vec<InstanceGroup> {
    let mut groups: Vec<InstanceGroup> = Vec::new();
    for v in instances {
        match groups.iter_mut().find(|g| g.driver == v.driver) {
            Some(g) => g.instances.push(v.clone()),
            None => groups.push(InstanceGroup {
                driver: v.driver.clone(),
                engine: engines.iter().find(|e| e.id == v.driver).cloned(),
                instances: vec![v.clone()],
            }),
        }
    }
    groups
}

/// Un moteur prend des clés d'API : il déclare au moins un point d'accès.
pub fn takes_api_keys(engine: Option<&EngineDescriptor>) -> bool {
    engine.is_some_and(|e| !e.api_endpoints.is_empty())
}

/// « 3 instances · 1 indisponible » : le résumé d'un groupe.
pub fn group_summary(instances: &[InstanceView]) -> String {
    let n = instances.len();
    let mut parts = vec![format!("{n} instance{}", if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" })];
    let off = instances.iter().filter(|v| v.availability == InstanceAvailability::Disabled).count();
    let broken = instances.iter().filter(|v| matches!(v.availability, InstanceAvailability::Unavailable(_))).count();
    if off > 0 {
        parts.push(if is_fr() { format!("{off} désactivée{}", if off > 1 { "s" } else { "" }) } else { format!("{off} disabled") });
    }
    if broken > 0 {
        parts.push(if is_fr() { format!("{broken} indisponible{}", if broken > 1 { "s" } else { "" }) } else { format!("{broken} unavailable") });
    }
    parts.join(" · ")
}

// ---------- point d'accès compatible OpenAI (`providers.declarative`) ----------

/// Le moteur des instances déclaratives ; dans `harness_engines` seulement drapeau allumé.
pub const DECLARATIVE_DRIVER: &str = "openai-compatible";

/// Son nom tel que le harness le sert quand le drapeau est allumé.
pub fn declarative_name() -> &'static str {
    tr("OpenAI compatible", "Compatible OpenAI")
}

/// Le nom d'un groupe d'instances : celui du moteur, sinon celui du moteur déclaratif, sinon l'id.
pub fn driver_name(driver: &str, engine: Option<&EngineDescriptor>) -> String {
    match engine {
        Some(e) => e.name.clone(),
        None if driver == DECLARATIVE_DRIVER => declarative_name().into(),
        None => driver.into(),
    }
}

/// Les modèles déclarés, un identifiant par ligne ; `None` sans aucun.
pub fn model_ids(text: &str) -> Option<Vec<EndpointModel>> {
    let mut ids: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !ids.contains(&line) {
            ids.push(line);
        }
    }
    (!ids.is_empty()).then(|| ids.into_iter().map(|id| EndpointModel { id: id.into(), ..Default::default() }).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::harness::{ApiEndpoint, ApiEndpointId};

    pub(crate) fn claude() -> EngineDescriptor {
        let mut e = crate::settings::pages::tests::engine("claude");
        e.name = "Claude Code".into();
        e.logo = "anthropic".into();
        e.provider_name = "Claude".into();
        e.accounts = true;
        e.api_endpoints = vec![
            ApiEndpoint { id: ApiEndpointId::Anthropic, name: "Anthropic".into(), variable: "ANTHROPIC_API_KEY".into() },
            ApiEndpoint { id: ApiEndpointId::Openrouter, name: "OpenRouter".into(), variable: "OPENROUTER_API_KEY".into() },
        ];
        e
    }

    pub(crate) fn view(id: &str, driver: &str) -> InstanceView {
        InstanceView {
            id: id.into(),
            driver: driver.into(),
            label: None,
            auth: AuthMethod::Subscription,
            borrowed: false,
            default: false,
            availability: InstanceAvailability::Ready,
            created_at_ms: None,
            legacy_account: None,
            duplicate_of: None,
            endpoint: None,
            base_url: None,
        }
    }

    /// « nom : libellé, sinon « Compte du CLI », le fournisseur pour l'instance par défaut, l'id du compte »
    #[test]
    fn nom() {
        let c = claude();
        assert_eq!(instance_name(&InstanceView { label: Some("Travail".into()), ..view("claude-x", "claude") }, Some(&c)), "Travail");
        assert_eq!(instance_name(&InstanceView { borrowed: true, ..view("claude-cli", "claude") }, Some(&c)), "CLI account");
        assert_eq!(instance_name(&InstanceView { default: true, ..view("claude", "claude") }, Some(&c)), "Claude");
        assert_eq!(instance_name(&InstanceView { legacy_account: Some("nova-1x".into()), ..view("claude-nova", "claude") }, Some(&c)), "nova-1x");
    }

    /// « méthode : abonnement, clé d'API et son point d'accès (l'API directe par défaut), fournisseurs d'un agent »
    #[test]
    fn methode() {
        let c = claude();
        let key = |endpoint| InstanceView { auth: AuthMethod::ApiKey, endpoint, ..view("b", "claude") };
        assert_eq!(method_label(&view("a", "claude"), Some(&c)), "Subscription");
        assert_eq!(method_label(&key(Some(ApiEndpointId::Openrouter)), Some(&c)), "API key · OpenRouter");
        assert_eq!(method_label(&key(None), Some(&c)), "API key · Anthropic");
        assert_eq!(method_label(&InstanceView { auth: AuthMethod::AgentProviders, ..view("d", "claude") }, None), "Agent providers");
    }

    /// « clé : au coffre si l'instance est prête ou désactivée, absente selon la raison du harness, sinon rien »
    #[test]
    fn cle() {
        use InstanceAvailability::*;
        assert_eq!(key_state(AuthMethod::Subscription, &Ready), None);
        assert_eq!(key_state(AuthMethod::ApiKey, &Ready), Some(KeyState::Stored));
        assert_eq!(key_state(AuthMethod::ApiKey, &Disabled), Some(KeyState::Stored));
        assert_eq!(
            key_state(AuthMethod::ApiKey, &Unavailable("ANTHROPIC_API_KEY : clé absente du coffre de la machine".into())),
            Some(KeyState::Missing)
        );
        assert_eq!(key_state(AuthMethod::ApiKey, &Unavailable("dossier de l’instance absent : x".into())), None);
    }

    /// « retrait et activation : ni défaut ni CLI ; une indisponible ne dit pas si elle est activée »
    #[test]
    fn retrait_et_activation() {
        assert!(!removable(&InstanceView { default: true, ..view("claude", "claude") }));
        assert!(!removable(&InstanceView { borrowed: true, ..view("claude-cli", "claude") }));
        assert!(removable(&view("claude-x", "claude")));
        assert_eq!(enabled_of(&InstanceAvailability::Ready), Some(true));
        assert_eq!(enabled_of(&InstanceAvailability::Disabled), Some(false));
        assert_eq!(enabled_of(&InstanceAvailability::Unavailable("r".into())), None);
        assert!(remove_warning(&InstanceView { legacy_account: Some("x".into()), ..view("x", "claude") }).contains("sign out the account"));
        assert!(remove_warning(&InstanceView { auth: AuthMethod::ApiKey, ..view("y", "claude") }).contains("vault"));
    }

    /// « groupes : par moteur dans l'ordre du harness, avec leur résumé »
    #[test]
    fn groupes() {
        let groups = group_by_driver(
            &[
                view("codex", "codex"),
                view("claude", "claude"),
                InstanceView { availability: InstanceAvailability::Disabled, ..view("claude-x", "claude") },
                view("codex-y", "codex"),
            ],
            &[claude()],
        );
        let summary: Vec<_> = groups.iter().map(|g| (g.driver.as_str(), g.instances.len(), g.engine.is_some())).collect();
        assert_eq!(summary, [("codex", 2, false), ("claude", 2, true)]);
        assert_eq!(group_summary(&groups[1].instances), "2 instances · 1 disabled");
    }

    /// « point d'accès compatible OpenAI : nom du groupe, modèles déclarés un par ligne »
    #[test]
    fn point_d_acces_compatible() {
        let c = claude();
        assert_eq!(driver_name("openai-compatible", None), "OpenAI compatible");
        assert_eq!(driver_name("claude", Some(&c)), "Claude Code");
        assert_eq!(driver_name("inconnu", None), "inconnu");
        assert_eq!(model_ids("  \n"), None);
        let ids: Vec<String> = model_ids("mistral-large\n\n mistral-small \nmistral-large").unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["mistral-large", "mistral-small"]);
        let missing = InstanceAvailability::Unavailable("OPENAI_COMPATIBLE_API_KEY : clé absente du coffre de la machine".into());
        assert_eq!(key_state(AuthMethod::ApiKey, &missing), Some(KeyState::Missing));
        let unknown = InstanceAvailability::Unavailable("moteur « openai-compatible » inconnu de cette version de termorcharness".into());
        assert_eq!(key_state(AuthMethod::ApiKey, &unknown), None);
        let v = InstanceView { auth: AuthMethod::ApiKey, base_url: Some("https://llm.exemple.dev/v1".into()), ..view("z", "openai-compatible") };
        assert_eq!(method_label(&v, None), "API key · https://llm.exemple.dev/v1");
    }
}
