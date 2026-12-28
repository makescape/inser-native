//! Édition depuis la fiche. Seule la définition est modifiée, jamais les accords ni les processus.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod unix;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use unix::ScriptFile;

/// Une définition refusée peut être corrigée dans le formulaire. Une erreur de publication
/// exige une nouvelle vérification du fichier, même si les champs ont changé.
#[derive(Debug, thiserror::Error)]
pub enum AddError {
    #[error(transparent)]
    Validation(#[from] super::DefinitionError),
    #[error("{0}")]
    Write(String),
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub struct ScriptFile;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl ScriptFile {
    fn unavailable() -> String {
        super::tr(
            "Editing project scripts is unavailable on this system.",
            "La modification des scripts de projet est indisponible sur ce système.",
        ).into()
    }

    pub fn open(_: &std::path::Path, _: &std::path::Path, _: bool) -> Result<Self, String> {
        Err(Self::unavailable())
    }

    pub fn add(&self, _: &str, _: &str, _: &[String]) -> Result<(), AddError> {
        Err(AddError::Write(Self::unavailable()))
    }

    pub fn manual_runs(&self) -> impl Iterator<Item = &str> {
        std::iter::empty()
    }

    pub fn ledger_roots(&self) -> Result<(String, String), String> {
        Err(Self::unavailable())
    }

    pub fn remove(&self, _: &str) -> Result<(), String> {
        Err(Self::unavailable())
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests;
