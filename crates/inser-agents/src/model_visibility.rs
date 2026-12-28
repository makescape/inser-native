//! Modèles visibles (port de `modelVisibility.ts`, lot 5, AC-5.3) : un interrupteur par modèle,
//! moteur par moteur, appliqué au sélecteur de modèle. Préférence d'inser gardée dans le stockage
//! (`inser.agents.hiddenModels`) ; seuls les modèles masqués sont retenus (un modèle nouveau
//! apparaît). Le modèle en cours d'une session reste proposé même masqué, et un moteur n'est
//! jamais laissé sans modèle.
//!
//! Store : [`ModelVisibilityStore`] (`useModelVisibility`), entité globale ; il émet
//! [`ModelVisibilityEvent::Changed`].

use std::collections::BTreeMap;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};
use serde_json::Value;

use crate::harness::ModelInfo;
use crate::persist::{Storage, storage};

pub const HIDDEN_MODELS_KEY: &str = "inser.agents.hiddenModels";

/// Les modèles masqués de chaque moteur, par id de moteur.
pub type HiddenModels = BTreeMap<String, Vec<String>>;

/// Valide un objet lu : une liste de textes par moteur, le reste écarté.
pub fn parse_hidden(input: &Value) -> HiddenModels {
    let mut out = HiddenModels::new();
    let Some(map) = input.as_object() else { return out };
    for (engine, ids) in map {
        let Some(ids) = ids.as_array() else { continue };
        let mut kept: Vec<String> = Vec::new();
        for id in ids.iter().filter_map(Value::as_str) {
            if !id.is_empty() && id.len() <= 512 && !kept.iter().any(|k| k == id) {
                kept.push(id.to_string());
            }
        }
        if !kept.is_empty() {
            out.insert(engine.clone(), kept);
        }
    }
    out
}

/// Ce que le sélecteur propose : les modèles non masqués, plus `current` même masqué ; tout le
/// catalogue si tout est masqué.
pub fn visible_models(models: &[ModelInfo], hidden: Option<&[String]>, current: Option<&str>) -> Vec<ModelInfo> {
    let hidden = hidden.unwrap_or_default();
    if hidden.is_empty() {
        return models.to_vec();
    }
    let shown: Vec<ModelInfo> =
        models.iter().filter(|m| Some(m.id.as_str()) == current || !hidden.contains(&m.id)).cloned().collect();
    if shown.iter().any(|m| !hidden.contains(&m.id)) { shown } else { models.to_vec() }
}

/// Le moteur, quel que soit le harness qui le nomme : Bash appelle Claude Code `claude-bash`. Les
/// préférences (modèles masqués, moteur par défaut) se gardent une fois pour les deux.
pub fn same_engine(engine: &str) -> &str {
    if engine == "claude-bash" { "claude" } else { engine }
}

/// Le catalogue d'un moteur sans ses pseudo-modèles : `default` de Claude Code (« Default
/// (recommended) »), un alias qui suit le compte plutôt qu'un modèle. Gardé s'il est seul. Les
/// noms sans version la reprennent de leur description ([`versioned_name`]).
pub fn catalog_models(engine: &str, models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let alias = |m: &ModelInfo| same_engine(engine) == "claude" && m.id == "default";
    let models = if models.iter().all(alias) { models } else { models.into_iter().filter(|m| !alias(m)).collect() };
    models.into_iter().map(|m| ModelInfo { name: versioned_name(&m.name, &m.description), ..m }).collect()
}

/// Le nom d'un modèle avec sa version. Des versions de Claude Code nomment leurs alias par la
/// famille seule (« Opus ») et donnent la version en tête de la description (« Opus 5.5 · … ») :
/// le nom devient « Opus 5.5 ». Un nom qui a déjà un chiffre, ou une description qui ne commence
/// pas par le nom suivi d'un numéro, laisse le nom tel quel.
pub fn versioned_name(name: &str, description: &str) -> String {
    if name.is_empty() || name.chars().any(|c| c.is_ascii_digit()) {
        return name.to_string();
    }
    let Some(head) = description.get(..name.len()).filter(|h| h.eq_ignore_ascii_case(name)) else {
        return name.to_string();
    };
    let Some(rest) = description[head.len()..].strip_prefix(' ') else { return name.to_string() };
    let version: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let version = version.trim_end_matches('.');
    if version.is_empty() || !version.starts_with(|c: char| c.is_ascii_digit()) {
        return name.to_string();
    }
    format!("{name} {version}")
}

/// Les masqués d'un moteur, plus ses modèles retirés (sortis il y a plus de quatre mois, voir
/// [`crate::model_age`]) : ce que le sélecteur écarte.
pub fn hidden_with_retired(models: &[ModelInfo], hidden: Option<&[String]>, today: chrono::NaiveDate) -> Vec<String> {
    let mut out: Vec<String> = hidden.unwrap_or_default().to_vec();
    for id in crate::model_age::retired_ids(models, today) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Le dernier modèle visible d'un moteur ne se masque pas.
pub fn can_hide(models: &[ModelInfo], hidden: Option<&[String]>, id: &str) -> bool {
    let hidden = hidden.unwrap_or_default();
    models.iter().any(|m| m.id != id && !hidden.contains(&m.id))
}

/// Les masqués de `engine` après avoir montré ou masqué `id` (jamais le dernier visible).
pub fn toggled(models: &[ModelInfo], hidden: Option<&[String]>, id: &str, shown: bool) -> Vec<String> {
    let mut rest: Vec<String> = hidden.unwrap_or_default().iter().filter(|h| *h != id).cloned().collect();
    if !shown && can_hide(models, hidden, id) {
        rest.push(id.to_string());
    }
    rest
}

/// Événement du store des modèles visibles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelVisibilityEvent {
    Changed,
}

/// `useModelVisibility` : les modèles masqués, gardés à chaque changement.
pub struct ModelVisibilityStore {
    pub hidden: HiddenModels,
    storage: Storage,
}

impl EventEmitter<ModelVisibilityEvent> for ModelVisibilityStore {}

struct ModelVisibilityGlobal(Entity<ModelVisibilityStore>);
impl Global for ModelVisibilityGlobal {}

impl ModelVisibilityStore {
    pub fn new(storage: Storage) -> Self {
        Self { hidden: parse_hidden(&storage.get_json(HIDDEN_MODELS_KEY)), storage }
    }

    /// L'entité globale, créée à la première demande sur le stockage en service.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<ModelVisibilityGlobal>() {
            return g.0.clone();
        }
        let store = storage(cx);
        let entity = cx.new(|_| Self::new(store));
        cx.set_global(ModelVisibilityGlobal(entity.clone()));
        entity
    }

    /// Les masqués d'un moteur.
    pub fn hidden_of(&self, engine: &str) -> Option<&[String]> {
        self.hidden.get(same_engine(engine)).map(Vec::as_slice)
    }

    fn set(&mut self, next: HiddenModels, cx: &mut Context<Self>) {
        self.hidden = next;
        // Stockage indisponible : le choix vaut pour la session.
        let _ = self.storage.set_json(HIDDEN_MODELS_KEY, &self.hidden);
        cx.emit(ModelVisibilityEvent::Changed);
        cx.notify();
    }

    /// Montre ou masque `id` dans le catalogue `models` de `engine` (le dernier visible reste).
    pub fn set_shown(&mut self, engine: &str, models: &[ModelInfo], id: &str, shown: bool, cx: &mut Context<Self>) {
        let engine = same_engine(engine);
        let list = toggled(models, self.hidden_of(engine), id, shown);
        let mut next = self.hidden.clone();
        if list.is_empty() {
            next.remove(engine);
        } else {
            next.insert(engine.to_string(), list);
        }
        self.set(next, cx);
    }

    /// « Tout afficher » : un moteur (`Some`), ou tous.
    pub fn show_all(&mut self, engine: Option<&str>, cx: &mut Context<Self>) {
        let mut next = self.hidden.clone();
        match engine {
            Some(engine) => {
                next.remove(same_engine(engine));
            }
            None => next.clear(),
        }
        self.set(next, cx);
    }
}

/// Pose le store global.
pub fn init(cx: &mut App) {
    ModelVisibilityStore::global(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use serde_json::json;

    fn model(id: &str) -> ModelInfo {
        ModelInfo { id: id.into(), resolved_id: None, name: id.into(), description: String::new(), context_window: None, efforts: vec![], default_effort: None, fast: None, modes: vec![] }
    }

    /// « `default` de Claude Code n'est pas un modèle : retiré, sauf s'il est seul »
    #[test]
    fn alias_default_retire() {
        let ids = |l: Vec<ModelInfo>| l.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(catalog_models("claude", vec![model("default"), model("opus")])), ["opus"]);
        assert_eq!(ids(catalog_models("claude", vec![model("default")])), ["default"]);
        assert_eq!(ids(catalog_models("codex", vec![model("default"), model("x")])), ["default", "x"]);
    }

    /// « Opus » + « Opus 5.5 · … » donne « Opus 5.5 » ; un nom déjà versionné ou une
    /// description sans version ne change pas.
    #[test]
    fn nom_avec_version() {
        assert_eq!(versioned_name("Opus", "Opus 5.5 · Best for everyday, complex tasks"), "Opus 5.5");
        assert_eq!(versioned_name("Haiku", "Haiku 4.5 for quick answers"), "Haiku 4.5");
        assert_eq!(versioned_name("Sonnet", "Sonnet 5. Efficient"), "Sonnet 5");
        assert_eq!(versioned_name("Opus 5.5", "Opus 5.5 · …"), "Opus 5.5");
        assert_eq!(versioned_name("Opus", "For complex work and everyday tasks"), "Opus");
        assert_eq!(versioned_name("Opus", "Opusculum 5"), "Opus");
        assert_eq!(versioned_name("Opus", "Opus · sans version"), "Opus");
        assert_eq!(versioned_name("Opus", "Opus"), "Opus");
        assert_eq!(versioned_name("Opus", "Op"), "Opus");
        assert_eq!(versioned_name("", "5.5"), "");
        // Une description qui ne coupe pas sur une limite de caractère ne fait pas paniquer.
        assert_eq!(versioned_name("Op", "Éé 5"), "Op");
        let mut m = model("opus");
        m.name = "Opus".into();
        m.description = "Opus 5.5 · Best".into();
        assert_eq!(catalog_models("claude", vec![m])[0].name, "Opus 5.5");
    }

    fn catalog() -> Vec<ModelInfo> {
        vec![model("opus"), model("sonnet"), model("haiku")]
    }

    fn ids(ms: Vec<ModelInfo>) -> Vec<String> {
        ms.into_iter().map(|m| m.id).collect()
    }

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // « le sélecteur propose les modèles non masqués, plus celui en cours même masqué »
    #[test]
    fn visible_rules() {
        let c = catalog();
        assert_eq!(ids(visible_models(&c, None, None)), v(&["opus", "sonnet", "haiku"]));
        assert_eq!(ids(visible_models(&c, Some(&v(&["haiku"])), None)), v(&["opus", "sonnet"]));
        assert_eq!(ids(visible_models(&c, Some(&v(&["haiku"])), Some("haiku"))), v(&["opus", "sonnet", "haiku"]));
        let all = v(&["opus", "sonnet", "haiku"]);
        assert_eq!(ids(visible_models(&c, Some(&all), None)), all);
        assert_eq!(ids(visible_models(&c, Some(&all), Some("opus"))), all);
    }

    // « le dernier modèle visible d'un moteur ne se masque pas »
    #[test]
    fn last_visible_stays() {
        let c = catalog();
        assert!(!can_hide(&c, Some(&v(&["opus", "sonnet"])), "haiku"));
        assert!(can_hide(&c, Some(&v(&["opus"])), "haiku"));
        assert_eq!(toggled(&c, Some(&v(&["opus", "sonnet"])), "haiku", false), v(&["opus", "sonnet"]));
        assert_eq!(toggled(&c, Some(&v(&["opus"])), "sonnet", false), v(&["opus", "sonnet"]));
        assert_eq!(toggled(&c, Some(&v(&["opus", "sonnet"])), "opus", true), v(&["sonnet"]));
        assert!(!can_hide(&[model("seul")], Some(&[]), "seul"));
    }

    // « préférence locale : gardée, revalidée, « Tout afficher » par moteur ou partout »
    #[gpui_kit::test]
    fn local_preference(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        let store = cx.update(|cx| {
            crate::persist::set_storage(cx, storage.clone());
            ModelVisibilityStore::global(cx)
        });
        store.update(cx, |s, cx| {
            s.set_shown("claude", &catalog(), "haiku", false, cx);
            s.set_shown("codex", &[model("a"), model("b")], "b", false, cx);
        });
        let want = json!({"claude": ["haiku"], "codex": ["b"]});
        assert_eq!(serde_json::to_value(store.read_with(cx, |s, _| s.hidden.clone())).unwrap(), want);
        assert_eq!(storage.get_json(HIDDEN_MODELS_KEY), want);
        store.update(cx, |s, cx| s.show_all(Some("claude"), cx));
        assert_eq!(serde_json::to_value(store.read_with(cx, |s, _| s.hidden.clone())).unwrap(), json!({"codex": ["b"]}));
        store.update(cx, |s, cx| s.show_all(None, cx));
        assert!(store.read_with(cx, |s, _| s.hidden.is_empty()));
        assert_eq!(serde_json::to_value(parse_hidden(&json!({"claude": ["x", "x", 3, ""], "codex": "y", "vide": []}))).unwrap(), json!({"claude": ["x"]}));
        assert!(parse_hidden(&json!([1])).is_empty());
        assert!(parse_hidden(&Value::Null).is_empty());
    }
}
