//! Les fichiers partagés avec l'ordinateur.

// Un téléphone n'utilise pas tout ce que l'ordinateur définit.
#[allow(dead_code)]
#[path = "../../inser-core/src/harness/mobile.rs"]
pub mod mobile;

#[allow(dead_code, unused_imports)]
#[path = "../../inser-core/src/harness/attachment/mod.rs"]
pub mod attachment;
