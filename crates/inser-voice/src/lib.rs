//! DEV-INS-309 : la dictée d'Inser. Un programme à part écoute le micro et transcrit sur la
//! machine ; il a sa propre identité devant macOS. Inser ne demande donc jamais le micro, et les
//! commandes que ses agents lancent ne peuvent pas l'obtenir en son nom.
//!
//! Cette bibliothèque est ce que les deux côtés partagent, sans le moteur.
pub mod catalog;
#[cfg(target_os = "macos")]
pub mod client;
pub mod protocol;
pub mod silence;
pub mod store;
pub mod text;
