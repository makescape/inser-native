//! Outils des tests de vues : store vierge sur le harness simulé (instantané), stockages en
//! mémoire, fenêtre de test avec le thème posé.

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{EngineDescriptor, HarnessClient, Isolation, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;

/// Initialise thème, apparence et un store vierge (global), sans connexion.
pub fn fresh(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        crate::init(cx);
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

/// Un moteur minimal (`engine` des tests TS).
pub fn engine(id: &str, name: &str, provider_name: &str) -> EngineDescriptor {
    EngineDescriptor {
        id: id.into(),
        name: name.into(),
        logo: id.into(),
        provider: id.into(),
        provider_name: provider_name.into(),
        accounts: false,
        mode_names: Default::default(),
        native: None,
        trial: false,
        isolation: Isolation::Kernel,
        api_endpoints: vec![],
        api: None,
        enabled: None,
        login_methods: vec![],
    }
}
