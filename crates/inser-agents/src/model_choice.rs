//! Choix du modèle et de l'effort d'un tour (port de `modelChoice.ts`) : catalogue
//! `harness_models` d'un moteur, échelle d'effort à quatre crans (Faible, Moyen, Élevé, Max)
//! posée sur les niveaux réels du modèle. Pur.

use inser_core::i18n::{is_fr, tr};

use crate::harness::ModelInfo;

/// Les quatre crans de l'échelle d'effort, du plus rapide au plus malin.
pub fn notches() -> &'static [&'static str; 4] {
    if is_fr() { &["Faible", "Moyen", "Élevé", "Max"] } else { &["Low", "Medium", "High", "Max"] }
}

/// Niveaux d'effort reconnus pour chaque cran, par ordre de préférence.
const NOTCH_NAMES: [&[&str]; 4] = [&["low", "minimal"], &["medium"], &["high"], &["max", "xhigh"]];

/// Libellé d'un niveau connu ; un niveau inconnu s'affiche tel quel.
pub fn effort_label(effort: &str) -> String {
    match effort {
        "minimal" => "Minimal",
        "low" => tr("Low", "Faible"),
        "medium" => tr("Medium", "Moyen"),
        "high" => tr("High", "Élevé"),
        "xhigh" => tr("Extra high", "Très élevé"),
        "max" => "Max",
        other => other,
    }
    .to_string()
}

/// Valeur réelle de chaque cran (`None` : cran sans niveau, désactivé). Vide si le modèle n'a
/// pas d'effort. Par nom d'abord ; à défaut de nom reconnu, répartis dans l'ordre du catalogue.
pub fn effort_notches(efforts: &[String]) -> Vec<Option<String>> {
    let n = efforts.len();
    if n == 0 {
        return vec![];
    }
    let by_name: Vec<Option<String>> = NOTCH_NAMES
        .iter()
        .map(|names| names.iter().find(|name| efforts.iter().any(|e| e == *name)).map(|s| s.to_string()))
        .collect();
    if by_name.iter().any(Option::is_some) {
        return by_name;
    }
    if n < NOTCH_NAMES.len() {
        return (0..NOTCH_NAMES.len()).map(|i| efforts.get(i).cloned()).collect();
    }
    (0..NOTCH_NAMES.len())
        .map(|i| {
            let at = ((i * (n - 1)) as f64 / (NOTCH_NAMES.len() - 1) as f64).round() as usize;
            efforts.get(at).cloned()
        })
        .collect()
}

/// Cran d'un niveau : le sien, sinon le cran actif le plus proche dans l'ordre du catalogue
/// (`xhigh` entre Élevé et Max, vers le haut à égalité). `None` sans effort ou niveau inconnu.
pub fn notch_of(efforts: &[String], effort: Option<&str>) -> Option<usize> {
    let effort = effort?;
    let notches = effort_notches(efforts);
    if let Some(exact) = notches.iter().position(|v| v.as_deref() == Some(effort)) {
        return Some(exact);
    }
    let at = efforts.iter().position(|e| e == effort)? as i64;
    let mut best = None;
    let mut gap = i64::MAX;
    for (i, value) in notches.iter().enumerate() {
        let Some(value) = value else { continue };
        let Some(pos) = efforts.iter().position(|e| e == value) else { continue };
        let d = (pos as i64 - at).abs();
        if d <= gap {
            gap = d;
            best = Some(i);
        }
    }
    best
}

/// Un choix de tour, tel qu'il part dans les `TurnFields`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Le choix en passant du moteur `from` (choix `picked`) au moteur `to` : celui de `from` est
/// gardé, celui retenu pour `to` revient (sinon le défaut du modèle). Servi par la nouvelle
/// session et par le compositeur d'une session ouverte (moteur du prochain message).
pub fn switch_engine(
    per_engine: &mut std::collections::HashMap<String, ModelChoice>,
    from: &str,
    picked: ModelChoice,
    to: &str,
) -> ModelChoice {
    if !from.is_empty() {
        per_engine.insert(from.to_string(), picked.clone());
    }
    if from == to {
        return picked;
    }
    per_engine.get(to).cloned().unwrap_or_default()
}

/// Le choix résolu, et le modèle du catalogue qu'il désigne.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub info: Option<ModelInfo>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Un identifiant accepté tel quel prime sur les alias. En cas d'ambiguïté,
/// ne pas inventer lequel des alias l'utilisateur avait choisi.
pub fn selected_model<'a>(models: &'a [ModelInfo], id: &str) -> Option<&'a ModelInfo> {
    if id.is_empty() {
        return None;
    }
    models.iter().find(|m| m.id == id).or_else(|| {
        let mut aliases = models.iter().filter(|m| m.resolved_id.as_deref() == Some(id));
        let found = aliases.next()?;
        aliases.next().is_none().then_some(found)
    })
}

/// Ce qui part avec le message : le modèle choisi s'il est au catalogue (sinon le premier), et
/// son effort s'il le propose (sinon son effort par défaut ; aucun s'il n'en a pas).
pub fn resolve_choice(models: &[ModelInfo], choice: &ModelChoice) -> Resolved {
    let info = choice.model.as_deref().and_then(|id| selected_model(models, id)).or(models.first());
    let Some(info) = info else {
        return Resolved { info: None, model: choice.model.clone(), effort: choice.effort.clone() };
    };
    let effort = if info.efforts.is_empty() {
        None
    } else if let Some(e) = choice.effort.as_ref().filter(|e| info.efforts.contains(e)) {
        Some(e.clone())
    } else {
        info.default_effort.clone().or_else(|| info.efforts.first().cloned())
    };
    Resolved { info: Some(info.clone()), model: Some(info.id.clone()), effort }
}

/// Étiquette grise d'une ligne de modèle (« rapide » s'il a un mode rapide).
pub fn model_tag(m: &ModelInfo) -> Option<&'static str> {
    m.fast.as_ref().map(|_| tr("fast", "rapide"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{FastTier, PermissionMode};

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn o(list: &[Option<&str>]) -> Vec<Option<String>> {
        list.iter().map(|s| s.map(str::to_string)).collect()
    }

    fn model(id: &str, efforts: &[&str], default_effort: Option<&str>, fast: bool) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            resolved_id: None,
            name: id.into(),
            description: String::new(),
            context_window: None,
            efforts: v(efforts),
            default_effort: default_effort.map(Into::into),
            fast: fast.then(|| FastTier { id: "fast".into(), description: String::new() }),
            modes: PermissionMode::ALL.to_vec(),
        }
    }

    // « crans d'effort : par nom, crans sans niveau désactivés »
    #[test]
    fn notches_by_name() {
        assert_eq!(effort_notches(&v(&["low", "medium", "high", "xhigh", "max"])), o(&[Some("low"), Some("medium"), Some("high"), Some("max")]));
        assert_eq!(effort_notches(&v(&["low", "medium", "high"])), o(&[Some("low"), Some("medium"), Some("high"), None]));
        assert_eq!(effort_notches(&v(&["minimal", "low", "medium", "high"])), o(&[Some("low"), Some("medium"), Some("high"), None]));
        assert_eq!(effort_notches(&v(&["low", "medium"])), o(&[Some("low"), Some("medium"), None, None]));
        assert_eq!(effort_notches(&v(&["high", "xhigh"])), o(&[None, None, Some("high"), Some("xhigh")]));
        assert!(effort_notches(&[]).is_empty());
    }

    // « crans d'effort : niveaux inconnus répartis dans l'ordre du catalogue »
    #[test]
    fn notches_spread() {
        assert_eq!(effort_notches(&v(&["a", "b"])), o(&[Some("a"), Some("b"), None, None]));
        assert_eq!(effort_notches(&v(&["a", "b", "c", "d"])), o(&[Some("a"), Some("b"), Some("c"), Some("d")]));
        assert_eq!(effort_notches(&v(&["a", "b", "c", "d", "e", "f", "g"])), o(&[Some("a"), Some("c"), Some("e"), Some("g")]));
    }

    // « cran d'un niveau : le sien, sinon le plus proche (vers le haut à égalité) »
    #[test]
    fn notch_of_level() {
        let opus = v(&["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(notch_of(&opus, Some("low")), Some(0));
        assert_eq!(notch_of(&opus, Some("high")), Some(2));
        assert_eq!(notch_of(&opus, Some("max")), Some(3));
        assert_eq!(notch_of(&opus, Some("xhigh")), Some(3));
        assert_eq!(notch_of(&v(&["minimal", "low", "medium", "high"]), Some("minimal")), Some(0));
        assert_eq!(notch_of(&opus, None), None);
        assert_eq!(notch_of(&opus, Some("turbo")), None);
        assert_eq!(notch_of(&[], Some("low")), None);
    }

    // « libellés d'effort »
    #[test]
    fn labels() {
        assert_eq!(effort_label("high"), "High");
        assert_eq!(effort_label("xhigh"), "Extra high");
        assert_eq!(effort_label("turbo"), "turbo");
    }

    #[test]
    fn les_identifiants_exacts_priment_sur_les_alias() {
        let mut alias = model("opus", &["medium", "high"], Some("high"), false);
        alias.resolved_id = Some("claude-opus-5-6".into());
        let choice = ModelChoice { model: alias.resolved_id.clone(), effort: Some("medium".into()) };
        let mut catalog = vec![alias.clone()];
        let resolved = resolve_choice(&catalog, &choice);
        assert_eq!(resolved.model.as_deref(), Some("opus"));
        assert_eq!(resolved.effort.as_deref(), Some("medium"));
        alias.id = "opus[1m]".into();
        catalog.push(alias);
        assert!(selected_model(&catalog, "claude-opus-5-6").is_none());
        catalog.push(model("claude-opus-5-6", &[], None, false));
        assert_eq!(resolve_choice(&catalog, &choice).model, choice.model);
    }

    // « choix résolu : modèle du catalogue, effort proposé sinon par défaut »
    #[test]
    fn resolved_choice() {
        let models = [model("opus", &["low", "medium", "high"], Some("high"), true), model("haiku", &[], None, false)];
        let c = |m: Option<&str>, e: Option<&str>| ModelChoice { model: m.map(Into::into), effort: e.map(Into::into) };
        let r = |m: Option<&str>, e: Option<&str>| {
            let r = resolve_choice(&models, &c(m, e));
            (r.model, r.effort)
        };
        let s = |m: &str, e: Option<&str>| (Some(m.to_string()), e.map(str::to_string));
        assert_eq!(r(None, None), s("opus", Some("high")));
        assert_eq!(r(Some("opus"), Some("low")), s("opus", Some("low")));
        assert_eq!(r(Some("opus"), Some("max")), s("opus", Some("high")));
        assert_eq!(r(Some("haiku"), Some("low")), s("haiku", None));
        assert_eq!(resolve_choice(&models, &c(Some("gpt"), None)).info.map(|i| i.id), Some("opus".into()));
        assert_eq!(
            resolve_choice(&[], &c(Some("opus"), Some("low"))),
            Resolved { info: None, model: Some("opus".into()), effort: Some("low".into()) }
        );
        assert_eq!(model_tag(&models[0]), Some("fast"));
        assert_eq!(model_tag(&models[1]), None);
    }
}
