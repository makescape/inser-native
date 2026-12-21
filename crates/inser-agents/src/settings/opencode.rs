//! Port de `settings/opencode.ts` — page « OpenCode » (lot 5, AC-5.3) : le brouillon de la
//! configuration et ce qui part au harness (`harness_opencode_settings_save`). Pur. Les valeurs
//! secrètes (mot de passe du serveur, valeurs des variables) n'entrent jamais dans le brouillon :
//! la page les lit dans leurs champs à l'envoi seulement et les passe ici.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};

use crate::harness::{OpenCodeCustomModel, OpenCodeSettingsUpdate, OpenCodeSettingsView, OpenCodeVariableUpdate};

/// Une variable du brouillon : enregistrée (son nom seul, valeur au coffre) ou nouvelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftVariable {
    pub key: String,
    pub name: String,
    pub stored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeDraft {
    pub enabled: bool,
    pub label: String,
    pub binary_path: String,
    pub server_url: String,
    /// Retirer le mot de passe enregistré à l'envoi.
    pub remove_password: bool,
    pub variables: Vec<DraftVariable>,
    pub custom_models: Vec<OpenCodeCustomModel>,
}

/// Le brouillon d'une configuration lue.
pub fn draft_of(view: &OpenCodeSettingsView) -> OpenCodeDraft {
    OpenCodeDraft {
        enabled: view.enabled,
        label: view.label.clone(),
        binary_path: view.binary_path.clone(),
        server_url: view.server_url.clone(),
        remove_password: false,
        variables: view.environment.iter().map(|name| DraftVariable { key: format!("stored:{name}"), name: name.clone(), stored: true }).collect(),
        custom_models: view.custom_models.clone(),
    }
}

/// Le brouillon diffère-t-il de la configuration lue (hors secrets) ?
pub fn changed(draft: &OpenCodeDraft, view: &OpenCodeSettingsView) -> bool {
    draft_of(view) != *draft
}

/// Ce qui part au harness. `password` : le mot de passe saisi ; `values` : la valeur saisie de
/// chaque variable, par clé (absente ou `None` : rien de saisi). Une variable enregistrée sans
/// saisie garde sa valeur ; une nouvelle part avec sa valeur, même vide.
pub fn update_of(draft: &OpenCodeDraft, password: Option<&str>, values: &HashMap<String, Option<String>>) -> OpenCodeSettingsUpdate {
    let environment = draft
        .variables
        .iter()
        .map(|v| match values.get(&v.key).cloned().flatten() {
            Some(value) => OpenCodeVariableUpdate { name: v.name.trim().into(), value: Some(value) },
            None if v.stored => OpenCodeVariableUpdate { name: v.name.clone(), value: None },
            None => OpenCodeVariableUpdate { name: v.name.trim().into(), value: Some(String::new()) },
        })
        .collect();
    let server_password = if draft.remove_password { Some(String::new()) } else { password.map(str::to_string) };
    OpenCodeSettingsUpdate {
        enabled: draft.enabled,
        label: draft.label.clone(),
        binary_path: draft.binary_path.clone(),
        server_url: draft.server_url.clone(),
        server_password,
        environment,
        custom_models: draft.custom_models.clone(),
    }
}

/// Nom de variable accepté par le harness : lettres, chiffres et `_`, sans chiffre en tête.
pub fn valid_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Ce qui empêche l'envoi, dit avant le harness ; `None` : rien.
pub fn draft_problem(draft: &OpenCodeDraft) -> Option<String> {
    if draft.label.trim().is_empty() {
        return Some(tr("Enter a display name.", "Il manque le nom affiché.").into());
    }
    if draft.binary_path.trim().is_empty() {
        return Some(tr("Enter the path to the executable.", "Il manque le chemin du binaire.").into());
    }
    let mut names = HashSet::new();
    for v in &draft.variables {
        let name = v.name.trim();
        if !valid_variable_name(name) {
            return Some(if name.is_empty() {
                tr("Enter a variable name.", "Il manque le nom d'une variable.").into()
            } else {
                tr_format!("Invalid variable name: {name}", "Nom de variable invalide : {name}")
            });
        }
        if !names.insert(name) {
            return Some(tr_format!("Duplicate variable: {name}", "Variable en double : {name}"));
        }
    }
    None
}

/// Un modèle personnalisé saisi, ou la raison s'il n'est pas acceptable.
pub fn custom_model(id: &str, name: &str, context: &str, taken: &[OpenCodeCustomModel]) -> Result<OpenCodeCustomModel, String> {
    if id != id.trim() || id.chars().any(char::is_whitespace) {
        return Err(tr("The model ID cannot contain spaces.", "L'identifiant du modèle s'écrit sans espace.").into());
    }
    if id.is_empty() || name.trim().is_empty() {
        return Err(tr("A custom model needs an ID and a name.", "Un modèle personnalisé a besoin d'un identifiant et d'un nom.").into());
    }
    if !id.contains('/') {
        return Err(tr("Use provider/model as the ID.", "L'identifiant s'écrit fournisseur/modèle.").into());
    }
    if taken.iter().any(|m| m.id == id) {
        return Err(tr_format!("The model {id} is already listed.", "Le modèle {id} est déjà dans la liste."));
    }
    let mut tokens = None;
    if !context.trim().is_empty() {
        let plain: String = context.chars().filter(|c| !c.is_whitespace() && *c != '\u{202f}' && *c != '\u{a0}').collect();
        let digits = if plain.contains(',') { crate::zone::integer_digits(&plain) } else { Some(plain) };
        match digits.and_then(|s| s.parse::<u64>().ok()) {
            Some(n) if n > 0 => tokens = Some(n),
            _ => return Err(tr("Context size must be a positive whole number of tokens.", "Le contexte est un nombre entier de tokens, plus grand que zéro.").into()),
        }
    }
    Ok(OpenCodeCustomModel { id: id.into(), name: name.trim().into(), context: tokens })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> OpenCodeSettingsView {
        OpenCodeSettingsView {
            enabled: true,
            label: "OpenCode".into(),
            binary_path: "opencode".into(),
            server_url: String::new(),
            password_set: true,
            environment: vec!["OPENROUTER_API_KEY".into()],
            custom_models: vec![OpenCodeCustomModel { id: "openrouter/qwen".into(), name: "Qwen".into(), context: None }],
        }
    }

    fn var(key: &str, name: &str, stored: bool) -> DraftVariable {
        DraftVariable { key: key.into(), name: name.into(), stored }
    }

    fn upd(name: &str, value: Option<&str>) -> OpenCodeVariableUpdate {
        OpenCodeVariableUpdate { name: name.into(), value: value.map(Into::into) }
    }

    /// « brouillon : la configuration lue, sans aucun secret »
    #[test]
    fn brouillon() {
        let draft = draft_of(&view());
        assert_eq!(draft.variables, [var("stored:OPENROUTER_API_KEY", "OPENROUTER_API_KEY", true)]);
        assert!(!changed(&draft, &view()));
        assert!(changed(&OpenCodeDraft { label: "Autre".into(), ..draft.clone() }, &view()));
        // Le brouillon n'a pas de champ de mot de passe ni de valeur : garanti par son type.
    }

    /// « envoi : une valeur enregistrée sans saisie reste, une saisie la remplace, une nouvelle part même vide »
    #[test]
    fn envoi() {
        let mut draft = draft_of(&view());
        draft.variables.push(var("new:1", " NEUVE ", false));
        draft.variables.push(var("new:2", "VIDE", false));
        let values = HashMap::from([("new:1".to_string(), Some("v".to_string()))]);
        let update = update_of(&draft, None, &values);
        assert_eq!(update.environment, [upd("OPENROUTER_API_KEY", None), upd("NEUVE", Some("v")), upd("VIDE", Some(""))]);
        assert!(!serde_json::to_value(&update).unwrap().as_object().unwrap().contains_key("serverPassword"));
        assert_eq!(update_of(&draft, Some("secret"), &HashMap::new()).server_password.as_deref(), Some("secret"));
        let removing = OpenCodeDraft { remove_password: true, ..draft.clone() };
        assert_eq!(update_of(&removing, Some("ignoré"), &HashMap::new()).server_password.as_deref(), Some(""));
        let replaced = HashMap::from([("stored:OPENROUTER_API_KEY".to_string(), Some("nouvelle".to_string()))]);
        assert_eq!(update_of(&draft, None, &replaced).environment[0], upd("OPENROUTER_API_KEY", Some("nouvelle")));
    }

    /// « problèmes dits avant le harness, modèles personnalisés vérifiés »
    #[test]
    fn problemes_et_modeles() {
        let draft = draft_of(&view());
        assert_eq!(draft_problem(&draft), None);
        assert_eq!(draft_problem(&OpenCodeDraft { label: " ".into(), ..draft.clone() }).as_deref(), Some("Enter a display name."));
        let with = |vars: Vec<DraftVariable>| draft_problem(&OpenCodeDraft { variables: vars, ..draft.clone() });
        assert_eq!(with(vec![var("a", "1X", false)]).as_deref(), Some("Invalid variable name: 1X"));
        assert_eq!(with(vec![var("a", "", false)]).as_deref(), Some("Enter a variable name."));
        let mut dup = draft.variables.clone();
        dup.push(var("b", "OPENROUTER_API_KEY", false));
        assert_eq!(with(dup).as_deref(), Some("Duplicate variable: OPENROUTER_API_KEY"));
        let m = |id: &str, name: &str, ctx| OpenCodeCustomModel { id: id.into(), name: name.into(), context: ctx };
        assert_eq!(custom_model("anthropic/claude", "Claude", "200 000", &[]), Ok(m("anthropic/claude", "Claude", Some(200_000))));
        assert_eq!(custom_model("anthropic/claude", "Claude", "", &[]), Ok(m("anthropic/claude", "Claude", None)));
        let grouped = || crate::zone::group_digits(&u64::MAX.to_string());
        assert_eq!(custom_model("a/b", "x", &grouped(), &[]), Ok(m("a/b", "x", Some(u64::MAX))));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(custom_model("a/b", "x", &grouped(), &[]), Ok(m("a/b", "x", Some(u64::MAX))));
        });
        assert!(custom_model("a/b", "x", "1,23", &[]).is_err());
        assert!(custom_model("a/b", "x", "18,446,744,073,709,551,616", &[]).is_err());
        assert_eq!(custom_model(" a/b", "x", "", &[]), Err("The model ID cannot contain spaces.".into()));
        assert_eq!(custom_model("ab", "x", "", &[]), Err("Use provider/model as the ID.".into()));
        assert_eq!(custom_model("a/b", "", "", &[]), Err("A custom model needs an ID and a name.".into()));
        assert_eq!(custom_model("openrouter/qwen", "x", "", &view().custom_models), Err("The model openrouter/qwen is already listed.".into()));
        assert_eq!(custom_model("a/b", "x", "0", &[]), Err("Context size must be a positive whole number of tokens.".into()));
    }
}
