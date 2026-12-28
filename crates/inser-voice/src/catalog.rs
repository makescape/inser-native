//! Les modèles d'écoute proposés, figés à une révision et une empreinte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    /// Le dépôt Hugging Face et sa révision.
    pub repo: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub license: &'static str,
    pub languages: &'static [&'static str],
}

impl Model {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.repo, self.revision, self.file)
    }
    pub fn megabytes(&self) -> u64 { self.size.div_ceil(1024 * 1024) }
}

/// Le modèle recommandé, celui que T3 Code conseille aussi pour le français.
pub const PARAKEET_ULTRA: Model = Model {
    id: "parakeet-ultra", name: "Parakeet Ultra",
    repo: "handy-computer/parakeet-ultra-gguf",
    revision: "39eeb55181f0d354fd934f06e92fd8d5037fed8e",
    file: "parakeet-ultra-Q8_0.gguf",
    size: 740_363_168,
    sha256: "007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59",
    license: "CC-BY-4.0",
    languages: &["en", "de", "fr", "es", "it", "pt", "ru", "uk", "hr", "sl", "lv", "lt", "et", "fi", "sv", "da", "nl", "pl", "cs", "sk", "hu", "ro", "bg", "el", "mt"],
};

/// Le détecteur de silence, 1,2 Mo, pris avec le modèle.
pub const SILENCE: Model = Model {
    id: "silero-vad", name: "Silero VAD 6.2",
    repo: "handy-computer/silero-vad-v6.2-gguf",
    revision: "97bbd75179f535e4708bccdf61e9278b8b60dfc7",
    file: "silero-vad-v6.2-F32.gguf",
    size: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    license: "MIT", languages: &[],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_pinned() {
        for m in [PARAKEET_ULTRA, SILENCE] {
            assert!(m.sha256.len() == 64 && m.revision.len() == 40 && m.size > 0, "{}", m.id);
            assert!(m.url().starts_with("https://huggingface.co/") && !m.url().contains("/main/"), "{}", m.url());
        }
        assert!(PARAKEET_ULTRA.languages.contains(&"fr") && PARAKEET_ULTRA.languages.contains(&"en"));
        assert_eq!(PARAKEET_ULTRA.megabytes(), 707);
    }
}
