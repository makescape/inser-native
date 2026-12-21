//! Second moteur hors ligne du contrôle du Kernel 0.6.1 et 0.6.8 (contrats identiques).
//!
//! - `parent` : le double Codex reçoit MIXED_TEST ou MIXED_THREE_TEST et lance un seul
//!   `delegate` vers Codex et Claude, puis rapporte l'issue de chaque enfant d'après le
//!   seul retour du Kernel.
//! - `claude` : double du pont public Agent SDK, choisi seulement quand cet exemple est
//!   exécuté sous le nom [`BRIDGE_NAME`] (`ORCHARNESS_KERNEL_CLAUDE_SDK` d'un profil de test).
//!
//! Aucun modèle, compte, secret, réseau ni processus n'est utilisé : du texte synthétique
//! sur stdio, comme le double Codex.

pub mod claude;
pub mod parent;
#[cfg(test)]
mod tests;

/// Basename exact sous lequel l'exemple devient le pont Claude de test.
pub const BRIDGE_NAME: &str = "inser-test-claude-sdk";

pub use claude::run as run_claude_sdk;
pub use parent::Parent;
