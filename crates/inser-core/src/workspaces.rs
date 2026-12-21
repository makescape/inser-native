//! Commandes `workspace_*` : le frontend lit et enregistre ses workspaces
//! (dossiers, état d'interface, dernier ouvert) sans jamais faire de SQL.
//!
//! La base est ouverte une fois dans `setup` (voir `open_store`) et gardée
//! sous `Mutex` dans `AppState`. Les requêtes sont courtes : chaque commande
//! s'exécute d'un bloc sous le verrou. Si la base n'a pas pu être ouverte,
//! toutes les commandes échouent avec `{ kind: "unavailable", message }` et
//! l'éditeur reste utilisable sans persistance (AC-2.7).

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::i18n::tr;
use crate::tr_format;
use crate::commands::AppState;
use crate::store::{FolderRow, FolderSpec, Result, Store, StoreError, WorkspaceData, WorkspaceSummary};

/// Ouvre la base dans `dir` et la range dans `state`. Une base mise de côté
/// laisse un avertissement ; un échec complet laisse `store` vide, avec un
/// avertissement.
pub fn open_store(state: &AppState, dir: Option<&Path>) {
    let (store, warning) = match dir.map(Store::open) {
        Some(Ok((store, warning))) => (Some(store), warning),
        Some(Err(e)) => (None, Some(tr_format!("Could not read saved workspaces: {e}", "les workspaces enregistrés n'ont pas pu être lus : {e}"))),
        None => (
            None,
            Some(tr(
                "Could not read saved workspaces. Data folder not found",
                "les workspaces enregistrés n'ont pas pu être lus : dossier de données introuvable",
            ).into()),
        ),
    };
    *state.store.lock().unwrap() = store;
    *state.store_warning.lock().unwrap() = warning;
}

/// Exécute `f` sur la base, ou échoue si elle n'a pas pu être ouverte.
fn with_store<T>(state: &AppState, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    let mut guard = state.store.lock().unwrap();
    match guard.as_mut() {
        Some(store) => f(store),
        None => {
            let reason = state
                .store_warning
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| tr("Workspace database is not open", "base des workspaces non ouverte").into());
            Err(StoreError::Unavailable(reason))
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreStatus {
    /// La base est ouverte : les workspaces sont lus et enregistrés.
    pub ok: bool,
    /// À montrer à l'utilisateur : base mise de côté, ou illisible.
    pub warning: Option<String>,
}

pub fn status(state: &AppState) -> StoreStatus {
    StoreStatus {
        ok: state.store.lock().unwrap().is_some(),
        warning: state.store_warning.lock().unwrap().clone(),
    }
}

/// Lecture complète, en marquant le workspace comme ouvert et dernier ouvert.
pub fn load(state: &AppState, id: i64) -> Result<WorkspaceData> {
    with_store(state, |s| {
        s.touch(id)?;
        s.set_last(Some(id))?;
        s.load(id)
    })
}

/// Nouveau workspace (ou le sans-titre de mêmes dossiers), dernier ouvert.
pub fn create(state: &AppState, name: Option<String>, folders: &[FolderSpec]) -> Result<WorkspaceData> {
    with_store(state, |s| {
        let data = s.create(name, folders)?;
        s.set_last(Some(data.workspace.id))?;
        Ok(data)
    })
}

/// État de la base au démarrage (AC-2.7).
pub fn store_status(state: &AppState) -> StoreStatus {
    status(state)
}

/// Workspaces récents, du plus récemment ouvert au plus ancien.
pub fn workspace_list(state: &AppState) -> Result<Vec<WorkspaceSummary>> {
    with_store(state, |s| s.list())
}

/// Ouvre le workspace `id` : lecture complète, `last_opened` et dernier ouvert
/// mis à jour.
pub fn workspace_load(state: &AppState, id: i64) -> Result<WorkspaceData> {
    load(state, id)
}

/// Dernier workspace ouvert ; `null` après « Fermer le workspace ».
pub fn workspace_last(state: &AppState) -> Result<Option<i64>> {
    with_store(state, |s| s.last())
}

/// Crée un workspace (sans nom : rouvre le sans-titre de mêmes dossiers,
/// AC-5.7) et en fait le dernier ouvert.
pub fn workspace_create(
    state: &AppState,
    name: Option<String>,
    folders: Vec<FolderSpec>,
) -> Result<WorkspaceData> {
    create(state, name, &folders)
}

/// Remplace les dossiers (ajout, retrait, ordre) ; un dossier inchangé garde
/// son id.
pub fn workspace_set_folders(
    state: &AppState,
    id: i64,
    folders: Vec<FolderSpec>,
) -> Result<Vec<FolderRow>> {
    with_store(state, |s| s.set_folders(id, &folders))
}

/// Enregistre l'état d'interface (JSON produit et relu par le frontend).
pub fn workspace_save_session(state: &AppState, id: i64, state_json: String) -> Result<()> {
    with_store(state, |s| s.save_session(id, &state_json))
}

/// Nomme le workspace ; `null` ou un nom vide le rend « sans titre ».
pub fn workspace_rename(state: &AppState, id: i64, name: Option<String>) -> Result<()> {
    with_store(state, |s| s.rename(id, name))
}

/// Oublie le workspace (aucun fichier de projet n'est touché).
pub fn workspace_delete(state: &AppState, id: i64) -> Result<()> {
    with_store(state, |s| s.delete(id))
}

/// Dernier workspace ouvert ; `null` : rien à rouvrir au prochain lancement.
pub fn workspace_set_last(state: &AppState, id: Option<i64>) -> Result<()> {
    with_store(state, |s| s.set_last(id))
}

/// Écrit le workspace dans un fichier `.inser-workspace`.
pub fn workspace_export(state: &AppState, id: i64, file: PathBuf) -> Result<()> {
    with_store(state, |s| s.export(id, &file))
}

/// Importe un fichier `.inser-workspace` et rend l'id du workspace (le même
/// fichier réimporté met à jour le workspace qui en est issu).
pub fn workspace_import(state: &AppState, file: PathBuf) -> Result<i64> {
    with_store(state, |s| s.import(&file))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::backend::local::LocalBackend;
    use crate::remote::RemoteState;
    use crate::store::Workspace;

    fn state() -> AppState {
        AppState::with_remote(Arc::new(LocalBackend), RemoteState::with_paths(None))
    }

    fn local(p: &str) -> FolderSpec {
        FolderSpec::Local { path: p.into() }
    }

    fn ssh(p: &str) -> FolderSpec {
        FolderSpec::Ssh {
            alias: "vps".into(),
            user: "deploy".into(),
            host: "vps.example".into(),
            port: 2222,
            path: p.into(),
        }
    }

    #[test]
    fn creer_charger_modifier_lister() {
        let dir = tempfile::tempdir().unwrap();
        let state = state();
        open_store(&state, Some(dir.path()));
        let st = status(&state);
        assert!(st.ok);
        assert!(st.warning.is_none());

        let data = create(&state, Some("Lab".into()), &[local("/a")]).unwrap();
        let id = data.workspace.id;
        assert_eq!(with_store(&state, |s| s.last()).unwrap(), Some(id));

        let rows = with_store(&state, |s| s.set_folders(id, &[ssh("/srv"), local("/a")])).unwrap();
        assert_eq!(rows[1].id, data.folders[0].id);
        with_store(&state, |s| s.save_session(id, r#"{"v":1}"#)).unwrap();

        with_store(&state, |s| s.set_last(None)).unwrap();
        let other = create(&state, Some("Autre".into()), &[]).unwrap().workspace.id;
        let loaded = load(&state, id).unwrap();
        assert_eq!(loaded.folders, rows);
        assert_eq!(loaded.session.as_deref(), Some(r#"{"v":1}"#));
        // `load` marque le workspace comme ouvert : il repasse en tête.
        assert_eq!(with_store(&state, |s| s.last()).unwrap(), Some(id));
        let list = with_store(&state, |s| s.list()).unwrap();
        let ids: Vec<i64> = list.iter().map(|w| w.workspace.id).collect();
        assert_eq!(ids, vec![id, other]);
        assert_eq!(list[0].folders.len(), 2);

        // Fermeture puis réouverture : tout est relu.
        state.shutdown();
        open_store(&state, Some(dir.path()));
        assert_eq!(with_store(&state, |s| s.last()).unwrap(), Some(id));
        assert_eq!(with_store(&state, |s| s.load(id)).unwrap().folders, rows);
    }

    #[test]
    fn base_absente_erreur_claire() {
        let state = state();
        open_store(&state, None);
        let st = status(&state);
        assert!(!st.ok);
        let warning = st.warning.unwrap();
        assert_eq!(warning, "Could not read saved workspaces. Data folder not found");

        let err = create(&state, None, &[local("/a")]).unwrap_err();
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(v["kind"], "unavailable");
        let message = v["message"].as_str().unwrap();
        assert!(message.contains("Could not read saved workspaces"), "{message}");
        assert!(matches!(load(&state, 1), Err(StoreError::Unavailable(_))));

        // Sans même d'avertissement (état initial) : erreur claire aussi.
        let fresh = AppState::with_remote(Arc::new(LocalBackend), RemoteState::with_paths(None));
        let err = with_store(&fresh, |s| s.list()).unwrap_err();
        assert_eq!(err.to_string(), "Workspaces unavailable: Workspace database is not open");
    }

    #[test]
    fn dossier_de_donnees_inutilisable() {
        let dir = tempfile::tempdir().unwrap();
        // Un fichier à la place du dossier : `create_dir_all` échoue.
        let blocker = dir.path().join("pas-un-dossier");
        std::fs::write(&blocker, "x").unwrap();
        let state = state();
        open_store(&state, Some(&blocker));
        let st = status(&state);
        assert!(!st.ok);
        assert!(st.warning.unwrap().contains("Could not read saved workspaces"));
    }

    #[test]
    fn workspace_inconnu_not_found() {
        let state = state();
        *state.store.lock().unwrap() = Some(Store::open_in_memory().unwrap());
        let v = serde_json::to_value(load(&state, 42).unwrap_err()).unwrap();
        assert_eq!(v, serde_json::json!({ "kind": "notFound", "message": "Workspace not found: 42" }));
    }

    /// Forme JSON exacte vue du frontend (miroir de `src/ipc/workspace.ts`).
    #[test]
    fn formes_json() {
        let workspace = Workspace {
            id: 7,
            name: None,
            source_file: Some("/p/lab.inser-workspace".into()),
            created_at: 1,
            last_opened: 2,
        };
        let rows = vec![
            FolderRow { id: 1, position: 0, spec: local("/a") },
            FolderRow { id: 2, position: 1, spec: ssh("/srv") },
        ];
        let folders_json = serde_json::json!([
            { "id": 1, "position": 0, "kind": "local", "path": "/a" },
            { "id": 2, "position": 1, "kind": "ssh", "alias": "vps", "user": "deploy",
              "host": "vps.example", "port": 2222, "path": "/srv" },
        ]);
        let ws_json = serde_json::json!({
            "id": 7, "name": null, "sourceFile": "/p/lab.inser-workspace",
            "createdAt": 1, "lastOpened": 2,
        });

        let summary = WorkspaceSummary { workspace: workspace.clone(), folders: rows.clone() };
        let mut expected = ws_json.clone();
        expected["folders"] = folders_json.clone();
        assert_eq!(serde_json::to_value(&summary).unwrap(), expected);

        let data = WorkspaceData { workspace, folders: rows, session: None };
        assert_eq!(
            serde_json::to_value(&data).unwrap(),
            serde_json::json!({ "workspace": ws_json, "folders": folders_json, "session": null })
        );

        let status = StoreStatus { ok: true, warning: None };
        assert_eq!(serde_json::to_value(&status).unwrap(), serde_json::json!({ "ok": true, "warning": null }));

        // Ce que le frontend envoie.
        let specs: Vec<FolderSpec> = serde_json::from_value(serde_json::json!([
            { "kind": "local", "path": "C:\\a" },
            { "kind": "ssh", "path": "/srv", "alias": "vps", "user": "deploy", "host": "vps.example", "port": 2222 },
        ]))
        .unwrap();
        assert_eq!(specs, vec![local("C:\\a"), ssh("/srv")]);
    }
}
