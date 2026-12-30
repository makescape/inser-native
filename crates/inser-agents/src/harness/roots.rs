//! Droits par dossier d'une session (`rootAttributionProtocol` 1, contrat `orcharness-rpc`,
//! module `roots`). Le projet s'écrit comme dans toute session. Un dossier supplémentaire est
//! seulement lu par les processus de la tâche : l'hôte y écrit un fichier par accord, et la carte
//! nomme le dossier. L'accord le nomme en retour.

use serde::{Deserialize, Serialize};

use super::contract::{FileChange, StartCall, TaskView};

/// Seule version qu'inser parle. Kernel et Bash l'annoncent par `rootAttributionProtocol`.
pub const ROOT_ATTRIBUTION_PROTOCOL: u32 = 1;
pub(crate) const RESTORE_METHOD: &str = "harness_root_restore";

/// L'identité du projet dans toute session à droits par dossier.
pub const PRIMARY_ROOT: &str = "primary";

/// Le dossier où une demande écrit (`Card.root`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardRoot {
    pub id: String,
    pub path: String,
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderPresence {
    Present,
    Missing,
    /// Un autre dossier occupe son chemin.
    Replaced,
}

/// Un dossier de la session, tel que l'hôte l'a retenu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRoot {
    pub root_id: String,
    pub path: String,
    pub primary: bool,
    pub state: FolderPresence,
}

/// Ce qui a bougé dans un dossier pendant un appel MCP. Le serveur agit hors du bac à sable :
/// personne ne sait qui a écrit, et rien ne l'annule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootObserved {
    pub server: String,
    pub tool: String,
    /// Créés, modifiés ou supprimés pendant l'appel ; `.git` pour un dépôt.
    pub files: Vec<String>,
    /// Tout n'a pas été relevé.
    pub partial: bool,
}

/// Ce que la tâche a fait dans un dossier supplémentaire, d'après ce que l'hôte y a écrit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootChanges {
    pub root: SessionRoot,
    pub files: Vec<FileChange>,
    /// Ceux de `files` changés depuis par quelqu'un d'autre : rien ne les annule.
    pub drifted: Vec<String>,
    pub truncated: bool,
    /// Le `expected_seq` d'une annulation demandée depuis cette lecture.
    pub seq: i64,
    /// Une annulation a été interrompue : redemandée sous sa clé, elle se termine.
    pub restoring: bool,
    /// Vu pendant des appels MCP, du plus ancien au plus récent. Rien n'en est dans `files`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed: Vec<RootObserved>,
}

/// `harness_start` avec droits par dossier. Ne s'envoie qu'après l'annonce des deux protocoles.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootedStart {
    #[serde(flatten)]
    pub start: StartCall,
    pub extra_directories: Vec<String>,
    pub root_attribution: u32,
}

/// `harness_start` d'une session hors ligne (`offlineSessionProtocol` 1), avec des dossiers à lire. Un
/// hôte qui ne connaît pas `offline` l'ignore : seule sa réponse, qui le répète, le prouve.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineStart {
    #[serde(flatten)]
    pub start: StartCall,
    pub extra_directories: Vec<String>,
    pub root_attribution: u32,
    pub offline: bool,
    pub idempotency_key: String,
}

/// Sa réponse : la tâche et les dossiers retenus, le projet en premier.
#[derive(Debug, Clone, Deserialize)]
pub struct RootedTask {
    #[serde(flatten)]
    pub view: TaskView,
    #[serde(default)]
    pub roots: Vec<SessionRoot>,
}

impl RootedTask {
    /// L'hôte a retenu exactement ces dossiers en plus du projet.
    pub fn keeps(&self, extra: &[String]) -> bool {
        let primary = self.roots.iter().filter(|r| r.primary).count();
        let mut kept: Vec<&str> = self.roots.iter().filter(|r| !r.primary).map(|r| r.path.as_str()).collect();
        let mut asked: Vec<&str> = extra.iter().map(String::as_str).collect();
        kept.sort_unstable();
        asked.sort_unstable();
        primary == 1 && kept == asked
    }
}

/// `harness_root_restore` : annule tout ce que la tâche a fait dans un dossier supplémentaire,
/// entre deux tours. Tous ses fichiers, ou aucun.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootRestoreCall {
    pub task_id: String,
    pub root_id: String,
    pub expected_seq: i64,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RootRestoreRefusal {
    UnknownRoot,
    Missing,
    Replaced,
    Changed,
    Drifted,
    Nothing,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RootRestoreResult {
    Restored { root_id: String, files: Vec<String>, seq: i64 },
    Refused { code: RootRestoreRefusal, reason: String, paths: Vec<String> },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn la_reponse_du_depart_doit_retenir_exactement_les_dossiers_demandes() {
        let task = |roots: serde_json::Value| -> RootedTask {
            serde_json::from_value(json!({
                "taskId": "desk-1", "repo": "/api", "engine": "codex", "account": null, "instance": "codex",
                "state": "starting", "error": null, "roots": roots
            }))
            .unwrap()
        };
        let root = |path: &str, primary: bool| json!({"rootId": path, "path": path, "primary": primary, "state": "present"});
        let asked = ["/client".to_string()];
        assert!(task(json!([root("/api", true), root("/client", false)])).keeps(&asked));
        for wrong in [json!([]), json!([root("/api", true)]), json!([root("/api", true), root("/docs", false)]), json!([root("/client", false)])] {
            assert!(!task(wrong).keeps(&asked));
        }
    }

    #[test]
    fn un_refus_et_un_recu_se_lisent_tels_que_l_hote_les_ecrit() {
        let done: RootRestoreResult = serde_json::from_value(json!({"status": "restored", "rootId": "x-1", "files": ["a"], "seq": 4})).unwrap();
        assert_eq!(done, RootRestoreResult::Restored { root_id: "x-1".into(), files: vec!["a".into()], seq: 4 });
        let no: RootRestoreResult = serde_json::from_value(json!({"status": "refused", "code": "unknownRoot", "reason": "r", "paths": []})).unwrap();
        assert!(matches!(no, RootRestoreResult::Refused { code: RootRestoreRefusal::UnknownRoot, .. }));
    }
}
