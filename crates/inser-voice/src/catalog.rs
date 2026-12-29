//! Les modèles d'écoute proposés, figés à une révision et une empreinte. Le catalogue et ses
//! mesures sont ceux de Handy (`@handy-computer/models` 0.5.0), que T3 Code propose aussi.
use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    /// Le dépôt Hugging Face.
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    pub description_fr: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
    pub license: String,
    pub languages: Vec<String>,
    pub supports_streaming: bool,
    pub supports_language_detection: bool,
    pub supports_translation: bool,
    /// Par langue : une note et la part d'erreurs, en pour cent.
    pub accuracy: BTreeMap<String, (String, f64)>,
    /// Le temps pris pour 30 s de parole, sur le processeur puis sur une carte graphique.
    pub seconds: (Option<f64>, Option<f64>),
}

impl Model {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.id, self.revision, self.filename)
    }
    pub fn megabytes(&self) -> u64 { self.size.div_ceil(1024 * 1024) }
}

/// Le modèle d'un Inser qui n'en a pas encore choisi.
pub const DEFAULT: &str = "handy-computer/parakeet-ultra-gguf";

pub fn models() -> &'static [Model] {
    static MODELS: LazyLock<Vec<Model>> = LazyLock::new(|| serde_json::from_str(include_str!("catalog.json")).expect("catalogue des modèles"));
    &MODELS
}

pub fn model(id: &str) -> Option<&'static Model> { models().iter().find(|m| m.id == id) }

/// Le détecteur de silence, 1,2 Mo, pris avec le premier modèle.
pub static SILENCE: LazyLock<Model> = LazyLock::new(|| Model {
    id: "handy-computer/silero-vad-v6.2-gguf".into(),
    revision: "97bbd75179f535e4708bccdf61e9278b8b60dfc7".into(),
    name: "Silero VAD 6.2".into(),
    description: String::new(),
    description_fr: String::new(),
    filename: "silero-vad-v6.2-F32.gguf".into(),
    size: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6".into(),
    license: "mit".into(),
    languages: Vec::new(),
    supports_streaming: false,
    supports_language_detection: false,
    supports_translation: false,
    accuracy: BTreeMap::new(),
    seconds: (None, None),
});

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_file_is_pinned_and_has_its_own_name() {
        let mut files = HashSet::new();
        for m in models().iter().chain([&*SILENCE]) {
            assert!(m.sha256.len() == 64 && m.revision.len() == 40 && m.size > 0, "{}", m.id);
            assert!(m.sha256.chars().chain(m.revision.chars()).all(|c| c.is_ascii_hexdigit()), "{}", m.id);
            assert!(m.url().starts_with("https://huggingface.co/") && !m.url().contains("/main/"), "{}", m.url());
            // Le nom devient un chemin sous le dossier des modèles.
            assert!(m.filename.ends_with(".gguf") && !m.filename.contains(['/', '\\']) && files.insert(&m.filename), "{}", m.filename);
            assert_eq!(m.description.is_empty(), m.description_fr.is_empty(), "{}", m.name);
        }
        assert_eq!(models().len(), 64);
    }

    #[test]
    fn the_default_model_hears_french_and_english() {
        let m = model(DEFAULT).unwrap();
        assert_eq!((m.name.as_str(), m.megabytes(), m.languages.len()), ("Parakeet Ultra", 707, 25));
        assert!(["fr", "en"].iter().all(|l| m.languages.iter().any(|x| x == l) && m.accuracy.contains_key(*l)));
    }
}
