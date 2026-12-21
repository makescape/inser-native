//! US21 · Libérer la copie gérée d'une tâche fermée (`harness_worktree_release_preview`, puis
//! `harness_worktree_release`). Voir `docs/liberation-copie.md`.
//!
//! Le contrat actuel du Kernel ne passe que `taskId` : il n'atteste ni la version de l'aperçu
//! confirmé, ni un contrôle exclusif de la copie au moment de l'effet. Les champs marqués
//! « proposition » (`previewToken`, `guarantees`, `expiresAtMs`, `released`) sont ce
//! qu'Inser exige avant toute libération ; tant que l'hôte ne les rend pas, la copie est
//! conservée et le refus expliqué. Aucun champ d'inventaire n'a de valeur par défaut : une
//! absence n'est jamais lue comme « rien à perdre ».
//!
//! US54 : les Kernel publiés (0.6.1, 0.6.8) déclarent les deux méthodes mais rendent
//! `{status, checkpoint|reason}`, jamais cet inventaire. Inser ne les appelle que si l'hôte annonce
//! la garantie (`review::actions::release::release_guaranteed`). Ces types seront alignés sur la
//! réponse réelle quand le harness l'annoncera.

use serde::{Deserialize, Serialize};

/// L'aperçu de libération (contrat K).
pub const PREVIEW_METHOD: &str = "harness_worktree_release_preview";
/// La libération (contrat K).
pub const RELEASE_METHOD: &str = "harness_worktree_release";

/// Paramètres de l'aperçu : la tâche seule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePreviewCall {
    pub task_id: String,
}

/// Paramètres de la libération. `previewToken` (proposition) : l'empreinte de l'état examiné que
/// l'hôte compare, sous verrou exclusif, au moment de l'effet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseCall {
    pub task_id: String,
    pub preview_token: String,
}

/// Ce qui occupe encore la copie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    /// Un terminal tenu par une fenêtre.
    Terminal,
    /// Un processus détenu (serveur, commande de projet).
    Process,
    /// Une autre fenêtre ou un autre outil a la copie ouverte.
    Window,
    /// Une préparation ou un nettoyage de projet en cours (US20).
    Preparation,
    /// Toute autre activité, inconnue d'Inser : elle bloque comme les autres.
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseActivity {
    pub kind: ActivityKind,
    pub label: String,
}

/// Un point récupérable (checkpoint, sauvegarde) et sa preuve de sauvegarde hors de la copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryPoint {
    pub name: String,
    pub saved: bool,
}

/// Garanties de l'hôte au moment de l'effet (proposition). Toutes requises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostGuarantees {
    /// Contrôle et suppression se font sous un verrou exclusif de la copie.
    pub exclusive: bool,
    /// L'état est relu et comparé à `previewToken` sous ce verrou.
    pub revalidated: bool,
    /// Tout écart (fichier, activité, partage, objet) conserve la copie.
    pub keeps_on_drift: bool,
}

impl HostGuarantees {
    pub fn complete(&self) -> bool {
        self.exclusive && self.revalidated && self.keeps_on_drift
    }
}

/// Reçu d'une libération effective.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseReceipt {
    pub receipt: String,
    pub path: String,
}

/// L'aperçu : chemin, état Git, fichiers non suivis, points récupérables, activités, éléments
/// conservés (FR-021).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleasePreview {
    pub task_id: String,
    pub path: String,
    /// Copie créée et gérée par l'hôte ; `false` : dossier direct, jamais libéré.
    pub managed: bool,
    pub task_closed: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// Modifications suivies.
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
    /// Fichiers ignorés : supprimés avec la copie, montrés avant.
    pub ignored: Vec<String>,
    pub submodules: Vec<String>,
    pub links: Vec<String>,
    /// Objets (commits, remises) sans autre référence : perdus avec la copie.
    pub unrecoverable: Vec<String>,
    pub recovery: Vec<RecoveryPoint>,
    pub activities: Vec<ReleaseActivity>,
    /// Les autres tâches qui partagent ce dossier.
    pub shared_with: Vec<String>,
    /// Ce que l'hôte garde (branche, checkpoints…). Le fil et ses reçus restent toujours.
    pub kept: Vec<String>,
    /// Proposition : la copie a déjà été libérée (relecture après une réponse perdue).
    #[serde(default)]
    pub released: Option<ReleaseReceipt>,
    /// Proposition : l'empreinte de l'état examiné.
    #[serde(default)]
    pub preview_token: Option<String>,
    /// Proposition : l'échéance du permis donné par l'aperçu.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    /// Proposition : ce que l'hôte atteste pour l'effet.
    #[serde(default)]
    pub guarantees: Option<HostGuarantees>,
}

/// Pourquoi l'hôte a conservé la copie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptReason {
    /// L'état n'est plus celui de l'aperçu.
    Changed,
    Busy,
    Shared,
    NotManaged,
    NotClosed,
    /// Le permis de l'aperçu a expiré.
    Expired,
    Unrecoverable,
    #[serde(other)]
    Other,
}

/// La réponse de la libération : effective, ou conservation motivée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ReleaseReply {
    Released {
        #[serde(flatten)]
        receipt: ReleaseReceipt,
    },
    Kept {
        reason: KeptReason,
        #[serde(default)]
        detail: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inventory() -> serde_json::Value {
        json!({
            "taskId":"desk-abc", "path":"/copies/a", "managed":true, "taskClosed":true,
            "branch":"inser/a", "head":"c0ffee", "tracked":[], "untracked":[], "ignored":[],
            "submodules":[], "links":[], "unrecoverable":[], "recovery":[], "activities":[],
            "sharedWith":[], "kept":["branch inser/a"]
        })
    }

    /// Les appels n'ont que les clés prévues ; une clé de plus est refusée à la lecture.
    #[test]
    fn release_les_appels_ont_une_forme_exacte() {
        let p = serde_json::to_value(ReleasePreviewCall { task_id: "desk-abc".into() }).unwrap();
        assert_eq!(p, json!({"taskId":"desk-abc"}));
        let r = serde_json::to_value(ReleaseCall { task_id: "desk-abc".into(), preview_token: "v1".into() }).unwrap();
        assert_eq!(r, json!({"taskId":"desk-abc","previewToken":"v1"}));
        assert!(serde_json::from_value::<ReleaseCall>(json!({"taskId":"desk-abc"})).is_err());
        assert!(serde_json::from_value::<ReleasePreviewCall>(json!({"taskId":"desk-abc","force":true})).is_err());
    }

    /// Le contrat actuel : inventaire sans jeton ni garanties ; un inventaire incomplet est illisible.
    #[test]
    fn release_un_inventaire_absent_n_est_jamais_lu_comme_vide() {
        let p: ReleasePreview = serde_json::from_value(inventory()).unwrap();
        assert_eq!((p.preview_token, p.guarantees, p.released), (None, None, None));
        for key in ["untracked", "ignored", "submodules", "links", "unrecoverable", "activities", "sharedWith", "tracked", "recovery"] {
            let mut v = inventory();
            v.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<ReleasePreview>(v).is_err(), "{key}");
        }
        let mut v = inventory();
        v["activities"] = json!([{"kind":"debugger","label":"lldb"}]);
        let p: ReleasePreview = serde_json::from_value(v).unwrap();
        assert_eq!(p.activities[0].kind, ActivityKind::Other);
    }

    #[test]
    fn release_la_reponse_distingue_liberation_et_conservation() {
        let done: ReleaseReply = serde_json::from_value(json!({"outcome":"released","receipt":"r-1","path":"/copies/a"})).unwrap();
        assert_eq!(done, ReleaseReply::Released { receipt: ReleaseReceipt { receipt: "r-1".into(), path: "/copies/a".into() } });
        let kept: ReleaseReply = serde_json::from_value(json!({"outcome":"kept","reason":"changed"})).unwrap();
        assert_eq!(kept, ReleaseReply::Kept { reason: KeptReason::Changed, detail: None });
        assert!(serde_json::from_value::<ReleaseReply>(json!({"outcome":"deleted"})).is_err());
        assert!(serde_json::from_value::<ReleaseReply>(json!({"outcome":"released"})).is_err());
        assert!(!HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: false }.complete());
    }
}
