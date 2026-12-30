//! Client termorcharness du mode Agents (port de `harness/index.ts`).
//!
//! Client par défaut : le vrai termorcharness ([`core::CoreTransport`], son daemon lancé par
//! `inser-core`) quand `inser_ui::core::CoreHandle` est posé ; le mock sinon (tests, exemples), ou
//! quand la variable d'environnement `INSER_HARNESS` vaut `mock` (l'ancien
//! `localStorage["inser.harness"]`). Le client est créé à la première demande
//! ([`harness_client`]) ; [`set_harness_client`] en substitue un (tests).

mod bash;
pub use bash::managed;
pub mod client;
pub mod contract;
pub mod core;
pub mod diagnostic;
pub mod extensions;
pub mod memory;
pub mod policy;
pub mod mock;
pub mod native_import;
pub mod roots;
pub mod source;
pub mod ssh;
pub mod update;
#[cfg(test)]
mod drift_tests;

pub(crate) use bash::{bash_models, bash_occupied, bash_conversation_changed, bash_conversation_refused, changed_conversation_notice};
pub use client::*;
pub use client::turn_history::*;
pub use contract::*;
pub use extensions::*;
pub use memory::*;
pub use policy::*;
pub(crate) use roots::{RESTORE_METHOD, ROOT_ATTRIBUTION_PROTOCOL, OfflineStart, RootedStart};
pub use roots::{CardRoot, FolderPresence, PRIMARY_ROOT, RootChanges, RootObserved, RootRestoreCall, RootRestoreRefusal, RootRestoreResult, SessionRoot};

use gpui_kit::{App, Global};

/// Variable d'environnement qui choisit le client : `mock` pour le harness simulé.
pub const CLIENT_ENV: &str = "INSER_HARNESS";

#[derive(Default)]
struct HarnessGlobal {
    current: Option<HarnessClient>,
}

impl Global for HarnessGlobal {}

/// Le mock est demandé : hors de l'application (pas de `CoreHandle`), ou `INSER_HARNESS=mock`.
pub(crate) fn wants_mock(cx: &App) -> bool {
    std::env::var(CLIENT_ENV).is_ok_and(|v| v == "mock")
        || cx.try_global::<inser_ui::core::CoreHandle>().is_none()
}

/// Le client par défaut, comme `setDefaultHarness` d'index.ts le fabrique.
pub fn default_client(cx: &App) -> HarnessClient {
    if !wants_mock(cx) {
        return HarnessClient::new(core::CoreTransport::new(inser_ui::core::CoreHandle::get(cx)));
    }
    // La machine simulée garde son `flags.json` d'un lancement à l'autre (stockage du mode Agents).
    let options = mock::machine_options(&crate::persist::storage(cx));
    HarnessClient::new(mock::MockHarness::with_clock(options, Some(crate::now_ms)))
}

/// Le client courant, créé à la première demande.
pub fn harness_client(cx: &mut App) -> HarnessClient {
    if let Some(client) = cx.try_global::<HarnessGlobal>().and_then(|g| g.current.clone()) {
        return client.at_decision();
    }
    let client = default_client(cx);
    cx.default_global::<HarnessGlobal>().current = Some(client.clone());
    client.at_decision()
}

/// Le client courant s'il a déjà été créé (sans le créer).
pub fn current_harness_client(cx: &App) -> Option<HarnessClient> {
    cx.try_global::<HarnessGlobal>().and_then(|g| g.current.clone()).map(HarnessClient::at_decision)
}

/// Substitue un client (un mock de test) ; `None` revient au défaut à la prochaine demande.
pub fn set_harness_client(cx: &mut App, client: Option<HarnessClient>) {
    cx.default_global::<HarnessGlobal>().current = client;
}
