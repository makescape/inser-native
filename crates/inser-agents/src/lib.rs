//! Mode Agents — le modèle, sans vue : contrat termorcharness et client (`harness`), stores GPUI
//! (`Entity` + `EventEmitter`) et logique pure portés de `src/features/agents` de l'app React.
//! Les modules suivent l'arborescence d'origine (`thread/rows.ts` → `thread::rows`).
//! Voir `MODEL.md` : la correspondance module par module et l'API des stores.

pub mod harness;
pub mod persist;
/// La mise à jour d'inser lui-même (pastille, page Application, redémarrage).
pub mod app_update;

// Logique pure et stores à la racine de `features/agents`.
pub mod catalog;
pub mod defaults;
pub mod derive;
pub mod inbox;
pub mod diagnostic;
pub mod machine;
pub mod model_age;
pub mod model_choice;
pub mod model_visibility;
pub mod new_session;
pub mod search;
pub mod toasts;
pub mod usage;
pub mod usage_activity;
pub mod usage_summary;
// Logique pure tirée des vues (`AddProjectDialog.tsx`, `AgentsPalette.tsx`…).
pub mod add_project;
/// US36 : éléments à traiter, reports et avis, sous une même clé pour toutes les vues.
pub mod attention;
/// US35 : tâches locales et tickets avant la première session.
pub mod backlog;
pub mod palette;
pub mod session_list;
pub mod sidebar;
/// Heure locale et nombres à la française (usage dans le temps).
pub mod zone;

pub mod compose;
pub mod device_review;
/// Une autre copie d'Inser sur cette machine : association, décision unique, fil partagé.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod nearby;
pub mod review;
/// Le store du mode Agents (`store.ts`, `useAgents`).
pub mod store;
pub mod settings;
#[cfg(test)]
pub(crate) mod test_wait;
pub mod thread;

/// L'heure courante, en ms depuis l'époque Unix (`Date.now()`).
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Prépare le mode Agents : le stockage (fichiers JSON sous `<data_dir>/agents`), puis les stores
/// globaux (notifications, réglages des nouvelles tâches, modèles masqués, brouillons, onglets
/// et fichiers des sessions, navigation du fil, store principal). Le harness n'est pas joint
/// ici : le client se crée à la première demande ([`harness::harness_client`]) et la vue du mode
/// Agents appelle [`store::AgentsStore::connect`] à son ouverture, comme l'original.
pub fn init(cx: &mut gpui_kit::App) {
    if cx.try_global::<persist::StorageGlobal>().is_none() {
        persist::set_storage(cx, persist::Storage::default_for_app());
    }
    toasts::init(cx);
    // Avant toute lecture de dépôt : les instances GitLab déclarées.
    settings::forges::init(cx);
    // La mise à jour d'inser se prépare dès le démarrage, quel que soit le mode affiché.
    app_update::AppUpdateModel::global(cx);
    defaults::init(cx);
    model_visibility::init(cx);
    compose::init(cx);
    thread::init(cx);
    review::init(cx);
    store::init(cx);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    nearby::init(cx);
    // Un paquet reconstruit dans le dépôt voisin se prend quelle que soit la vue affichée.
    harness::source::HarnessSourceModel::global(cx);
}
