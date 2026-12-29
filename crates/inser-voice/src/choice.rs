//! Choisir un modèle : les conseils, le tri et la recherche du catalogue. Mêmes règles et mêmes
//! seuils que T3 Code (MIT), pour proposer les mêmes modèles.
use std::collections::HashMap;

use crate::catalog::Model;

/// Ce que mesurent les temps du catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier { Cpu, Accelerated }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role { Recommended, Faster, Accurate }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort { #[default] Recommended, Size, Accuracy, Speed }

const SPEED_TRADE_ERROR_SHARE: f64 = 0.2;
const ERROR_OFFSET: f64 = 3.0;
const INSTANT_WAIT: f64 = 1.5;
const WORST_LANGUAGE_WEIGHT: f64 = 0.5;
const STREAMING_DISCOUNT: f64 = 0.05;
const MAX_WAIT: f64 = 5.0;
const ACCURATE_MAX_WAIT: f64 = 10.0;
const FAST_MAX_WAIT: f64 = 4.0;
const MAX_ERROR: f64 = 20.0;

pub fn seconds(model: &Model, tier: Tier) -> Option<f64> {
    match tier { Tier::Cpu => model.seconds.0, Tier::Accelerated => model.seconds.1 }
}

pub fn hears(model: &Model, language: &str) -> bool { model.languages.iter().any(|l| l == language) }

struct Scored<'a> { id: &'a str, error: f64, worst: f64, wait: f64, cost: f64 }

fn lowest<'a, 'm>(items: impl Iterator<Item = &'a Scored<'m>>, score: impl Fn(&Scored) -> f64) -> Option<&'a Scored<'m>> where 'm: 'a {
    // À égalité, le premier du catalogue.
    items.fold(None, |best, item| if best.is_none_or(|b| score(item) < score(b)) { Some(item) } else { best })
}

/// Le modèle conseillé pour ces langues, un plus rapide et un plus précis, s'ils existent. Sans
/// langue ni mesure complète, aucun conseil.
pub fn recommend<'a>(models: impl IntoIterator<Item = &'a Model>, languages: &[&str], tier: Tier) -> Vec<(&'a str, Role)> {
    if languages.is_empty() { return Vec::new() }
    let speed_weight = (1.0 / (1.0 - SPEED_TRADE_ERROR_SHARE)).ln() / 3f64.ln();
    let scored: Vec<Scored> = models.into_iter().filter_map(|m| {
        if !languages.iter().all(|l| hears(m, l)) { return None }
        let wait = seconds(m, tier)?;
        let errors: Vec<f64> = languages.iter().map(|l| m.accuracy.get(*l).map(|a| a.1)).collect::<Option<_>>()?;
        let error = (errors.iter().map(|e| e.ln()).sum::<f64>() / errors.len() as f64).exp();
        let worst = errors.iter().copied().fold(0.0, f64::max);
        let blended = (1.0 - WORST_LANGUAGE_WEIGHT) * error + WORST_LANGUAGE_WEIGHT * worst;
        let accuracy = if m.supports_streaming { blended * (1.0 - STREAMING_DISCOUNT) } else { blended };
        Some(Scored { id: &m.id, error, worst, wait, cost: (accuracy + ERROR_OFFSET).ln() + speed_weight * wait.max(INSTANT_WAIT).ln() })
    }).collect();
    let useful = scored.iter().any(|m| m.worst < MAX_ERROR);
    let pool = || scored.iter().filter(move |m| !useful || m.worst < MAX_ERROR);
    let best = if useful {
        lowest(pool().filter(|m| m.wait <= MAX_WAIT), |m| m.cost)
            .or_else(|| lowest(pool().filter(|m| m.wait <= ACCURATE_MAX_WAIT), |m| m.cost))
            .or_else(|| lowest(pool(), |m| m.wait + m.error / 1000.0))
    } else {
        lowest(pool(), |m| m.worst + m.error / 1000.0)
    };
    let Some(best) = best else { return Vec::new() };
    let mut roles = vec![(best.id, Role::Recommended)];
    if useful {
        let quicker = || pool().filter(|m| m.wait < best.wait);
        let fast = lowest(quicker().filter(|m| m.wait <= FAST_MAX_WAIT), |m| m.error).or_else(|| lowest(quicker(), |m| m.wait + m.error / 1000.0));
        let accurate = lowest(pool().filter(|m| m.error < best.error && m.wait <= ACCURATE_MAX_WAIT), |m| m.error);
        for (found, role) in [(fast, Role::Faster), (accurate, Role::Accurate)] {
            if let Some(m) = found && !roles.iter().any(|(id, _)| *id == m.id) { roles.push((m.id, role)) }
        }
    }
    roles
}

/// La langue que ce modèle écrira vraiment. `None` : il la reconnaît seul.
pub fn effective_language<'a>(model: &'a Model, wanted: Option<&'a str>) -> Option<&'a str> {
    if let [only] = model.languages.as_slice() { return Some(only) }
    if let Some(wanted) = wanted.filter(|w| hears(model, w)) { return Some(wanted) }
    if model.supports_language_detection { return None }
    if hears(model, "en") { Some("en") } else { model.languages.first().map(String::as_str) }
}

/// Où en est un modèle sur ce disque : l'actif d'abord, puis les installés, puis ce qui arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place { Active, Installed, Downloading, Absent }

pub struct Filter<'a> {
    pub search: &'a str,
    pub languages: &'a [&'a str],
    pub downloaded_only: bool,
    pub sort: Sort,
    pub tier: Tier,
}

fn folded(text: &str) -> String {
    text.to_lowercase().chars().map(|c| match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' => 'a', 'ç' | 'č' => 'c', 'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' => 'i', 'ñ' => 'n', 'ô' | 'ö' | 'ó' | 'õ' => 'o', 'š' => 's', 'û' | 'ü' | 'ù' | 'ú' => 'u',
        c => c,
    }).collect()
}

/// Les modèles à montrer. `place` dit où en est chacun, `names` les noms d'une langue à chercher.
pub fn filter<'a>(models: &'a [Model], by: &Filter, place: impl Fn(&Model) -> Place, names: impl Fn(&str) -> String) -> Vec<&'a Model> {
    let words: Vec<String> = folded(by.search).split_whitespace().map(str::to_owned).collect();
    let ranks: HashMap<&str, usize> = recommend(models, by.languages, by.tier).into_iter().enumerate().map(|(i, (id, _))| (id, i)).collect();
    let first = by.languages.first().copied().unwrap_or("en");
    let score = |m: &Model| match by.sort {
        Sort::Size => m.size as f64,
        Sort::Accuracy => m.accuracy.get(first).map_or(f64::INFINITY, |a| a.1),
        Sort::Speed => seconds(m, by.tier).unwrap_or(f64::INFINITY),
        Sort::Recommended => (place(m) as usize * 4 + ranks.get(m.id.as_str()).copied().unwrap_or(3)) as f64,
    };
    let mut found: Vec<&Model> = models.iter().filter(|m| {
        by.languages.iter().all(|l| hears(m, l))
            && (!by.downloaded_only || place(m) <= Place::Installed)
            && (words.is_empty() || {
                let text = folded(&format!("{} {} {} {}", m.name, m.description, m.description_fr, m.languages.iter().map(|l| names(l)).collect::<Vec<_>>().join(" ")));
                words.iter().all(|w| text.contains(w))
            })
    }).collect();
    found.sort_by(|a, b| score(a).total_cmp(&score(b)).then(place(a).cmp(&place(b))));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{DEFAULT, model, models};

    fn names(roles: &[(&str, Role)]) -> Vec<(String, Role)> { roles.iter().map(|(id, r)| (model(id).unwrap().name.clone(), *r)).collect() }
    fn all<'a>(languages: &'a [&'a str]) -> Filter<'a> { Filter { search: "", languages, downloaded_only: false, sort: Sort::Recommended, tier: Tier::Accelerated } }

    #[test]
    fn the_default_is_the_one_recommended_for_french() {
        let roles = recommend(models(), &["fr"], Tier::Accelerated);
        assert_eq!(roles[0], (DEFAULT, Role::Recommended), "{:?}", names(&roles));
        assert!(recommend(models(), &[], Tier::Accelerated).is_empty(), "aucune langue, aucun conseil");
        assert!(recommend(models(), &["fr", "ja", "ru", "sw"], Tier::Cpu).iter().all(|(id, _)| ["fr", "ja", "ru", "sw"].iter().all(|l| hears(model(id).unwrap(), l))));
    }

    #[test]
    fn the_advice_names_each_model_once_and_means_what_it_says() {
        for language in ["fr", "en", "de", "ja", "ru", "ar", "zh"] {
            for tier in [Tier::Cpu, Tier::Accelerated] {
                let roles = recommend(models(), &[language], tier);
                let of = |role| roles.iter().find(|(_, r)| *r == role).map(|(id, _)| model(id).unwrap());
                let best = of(Role::Recommended).unwrap();
                if let Some(fast) = of(Role::Faster) { assert!(seconds(fast, tier) < seconds(best, tier)) }
                if let Some(sharp) = of(Role::Accurate) { assert!(sharp.accuracy[language].1 < best.accuracy[language].1) }
                let mut ids: Vec<_> = roles.iter().map(|r| r.0).collect();
                ids.dedup();
                assert_eq!(ids.len(), roles.len());
            }
        }
    }

    #[test]
    fn a_model_writes_a_language_it_knows() {
        let parakeet = model(DEFAULT).unwrap();
        assert_eq!(effective_language(parakeet, None), None);
        assert_eq!(effective_language(parakeet, Some("fr")), Some("fr"));
        assert_eq!(effective_language(parakeet, Some("ja")), None, "inconnue : il reconnaît seul");
        let one = models().iter().find(|m| m.name == "Parakeet TDT 0.6B v2").unwrap();
        assert_eq!(effective_language(one, Some("fr")), Some("en"));
        let fixed = models().iter().find(|m| m.name == "Canary 1B v2").unwrap();
        assert!(!fixed.supports_language_detection);
        assert_eq!((effective_language(fixed, None), effective_language(fixed, Some("fr"))), (Some("en"), Some("fr")));
    }

    #[test]
    fn the_list_is_searched_filtered_and_sorted() {
        let nowhere = |_: &Model| Place::Absent;
        let code = |l: &str| if l == "fr" { "Français".into() } else { l.to_owned() };
        let first = |f: &Filter, place: &dyn Fn(&Model) -> Place| filter(models(), f, place, code).first().map(|m| m.name.clone());
        assert_eq!(first(&all(&["fr"]), &nowhere).as_deref(), Some("Parakeet Ultra"));
        let tiny = |m: &Model| match m.name.as_str() { "Whisper Tiny" => Place::Active, "Whisper Base" => Place::Installed, _ => Place::Absent };
        assert_eq!(first(&all(&["fr"]), &tiny).as_deref(), Some("Whisper Tiny"), "le modèle actif reste en tête");
        let mine = filter(models(), &Filter { downloaded_only: true, ..all(&[]) }, tiny, code);
        assert_eq!(mine.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Whisper Tiny", "Whisper Base"]);
        assert_eq!(first(&Filter { sort: Sort::Size, ..all(&[]) }, &nowhere).as_deref(), Some("Moonshine Tiny"));
        let quick = filter(models(), &Filter { sort: Sort::Speed, ..all(&["fr"]) }, nowhere, code);
        assert!(quick.windows(2).all(|w| seconds(w[0], Tier::Accelerated).unwrap_or(f64::INFINITY) <= seconds(w[1], Tier::Accelerated).unwrap_or(f64::INFINITY)));
        let found = filter(models(), &Filter { search: " whisper FRANCAIS ", ..all(&[]) }, nowhere, code);
        assert!(!found.is_empty() && found.iter().all(|m| m.name.starts_with("Whisper") && hears(m, "fr")));
        assert!(filter(models(), &Filter { search: "zzz", ..all(&[]) }, nowhere, code).is_empty());
    }
}
