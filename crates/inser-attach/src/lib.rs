//! La liaison d'un téléphone avec un Inser de cette machine (`inser.attach/1`).
//!
//! Le contrat, les clés, la poignée de main et les trames sont **les fichiers de `inser-core`**, compilés
//! une seconde fois sans leur moitié ordinateur (`feature = "host"`) : les deux côtés ne peuvent pas
//! diverger. Ce qui est propre ici : [`device`], qui contrôle et classe chaque réponse, et `ffi`,
//! l'interface C décrite dans `include/inser_attach.h`.
//!
//! La bibliothèque n'écrit rien sur le disque, ne renvoie rien et ne journalise rien.
//!
//! La liaison n'existe que sur ces systèmes, comme `attachment::link` dans `inser-core` : ailleurs, Windows
//! compris, cette crate est vide pour que tout l'espace de travail se compile.
#![cfg(any(target_os = "macos", target_os = "linux", target_os = "ios"))]

#[path = "../../inser-core/src/i18n.rs"]
#[allow(dead_code)]
pub mod i18n;

pub mod harness;

pub mod catalog {
    /// L'empreinte SHA-256 d'un contenu, en hexadécimal.
    pub fn sha256_of_bytes(bytes: &[u8]) -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

pub mod device;
mod ffi;
