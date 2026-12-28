//! US21 · Libérer la copie gérée d'une tâche fermée (`harness_worktree_release_preview`, puis
//! `harness_worktree_release`). Voir `docs/liberation-copie.md`.
//!
//! Ces types suivent le contrat d'Orcharness (`rpc/src/worktree_release.rs`), annoncé par
//! `worktreeReleaseProtocol: 1` : l'aperçu donne un jeton, la libération qui le porte est revérifiée
//! sous un verrou exclusif et conserve la copie au moindre écart. Aucun champ d'inventaire n'a de
//! valeur par défaut : une absence n'est jamais lue comme « rien à perdre ».
//!
//! US54 : les Kernel publiés (0.6.1, 0.6.8) déclarent les deux méthodes mais rendent
//! `{status, checkpoint|reason}`, jamais cet inventaire. Inser ne les appelle que si l'hôte annonce
//! la garantie (`review::actions::release::release_guaranteed`). Un hôte qui l'annonce rend aussi
//! cette forme courte pour une copie qu'il n'a pas pu lire ([`PreviewReply::Unread`]).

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

/// Paramètres de la libération. `previewToken` : l'empreinte de l'état examiné que l'hôte compare,
/// sous verrou exclusif, au moment de l'effet. `discardIgnored` : l'utilisateur abandonne les
/// fichiers ignorés que cet aperçu montrait, sauf les privés ; absent, ils conservent la copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseCall {
    pub task_id: String,
    pub preview_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_ignored: Option<bool>,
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
    /// Une opération de git ou du harness.
    Operation,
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

/// Les fichiers ignorés d'un dossier de la copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredGroup {
    /// Le dossier, avec un `/` final ; `./` pour la copie elle-même.
    pub path: String,
    /// Ignoré en entier ; sinon, seuls les fichiers comptés ici le sont.
    pub whole: bool,
    pub files: u64,
    /// La somme des longueurs : ce que le disque récupère peut différer.
    pub bytes: u64,
}

/// La branche qui porte exactement les fichiers du dernier point de la session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publication {
    /// Locale (`feature`) ou distante (`origin/feature`).
    pub branch: String,
    pub commit: String,
}

/// Garanties de l'hôte au moment de l'effet. Toutes requises.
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
    /// Le commit d'où la copie est refaite si la session est rouverte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<String>,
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
    /// Fichiers et dossiers ignorés, comme git les nomme. Ils conservent la copie, sauf abandon
    /// explicite (`discardIgnored`).
    pub ignored: Vec<String>,
    /// Les mêmes par dossier, les plus lourds d'abord (200 au plus).
    pub ignored_groups: Vec<IgnoredGroup>,
    /// Tous dossiers confondus.
    pub ignored_files: u64,
    pub ignored_bytes: u64,
    /// Ignorés et privés (`.env`, clés) : ils conservent toujours la copie. Chacun est aussi dans
    /// `unrecoverable`.
    pub ignored_private: Vec<String>,
    pub submodules: Vec<String>,
    pub links: Vec<String>,
    /// Objets (commits, remises) sans autre référence : perdus avec la copie.
    pub unrecoverable: Vec<String>,
    pub recovery: Vec<RecoveryPoint>,
    /// Où le travail se retrouve sans la session, si une branche le porte.
    #[serde(default)]
    pub published: Option<Publication>,
    pub activities: Vec<ReleaseActivity>,
    /// Les autres tâches qui partagent ce dossier.
    pub shared_with: Vec<String>,
    /// Ce que l'hôte garde (branche, checkpoints…). Le fil et ses reçus restent toujours.
    pub kept: Vec<String>,
    /// La copie a déjà été libérée (relecture après une réponse perdue).
    #[serde(default)]
    pub released: Option<ReleaseReceipt>,
    /// L'empreinte de l'état examiné ; absente une fois la copie libérée.
    #[serde(default)]
    pub preview_token: Option<String>,
    /// L'échéance du permis donné par l'aperçu.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    /// Ce que l'hôte atteste pour l'effet.
    #[serde(default)]
    pub guarantees: Option<HostGuarantees>,
}

/// La réponse de l'aperçu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewReply {
    Read(Box<ReleasePreview>),
    /// L'hôte n'a pas pu lire la copie : aucun inventaire, seulement son motif. Rien n'est libérable.
    Unread { reason: String },
}

impl<'de> Deserialize<'de> for PreviewReply {
    /// La forme courte n'est reconnue qu'entière (`status: retained`, un motif, aucun champ
    /// d'inventaire) ; une copie à l'inventaire incomplet reste une réponse illisible.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let value = serde_json::Value::deserialize(d)?;
        if value.get("status").and_then(|s| s.as_str()) == Some("retained") && value.get("taskId").is_none() && value.get("path").is_none() {
            let reason = value.get("reason").and_then(|r| r.as_str()).unwrap_or_default().to_owned();
            return Ok(Self::Unread { reason });
        }
        serde_json::from_value(value).map(|p| Self::Read(Box::new(p))).map_err(D::Error::custom)
    }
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
            "ignoredGroups":[], "ignoredFiles":0, "ignoredBytes":0, "ignoredPrivate":[], "published":null,
            "submodules":[], "links":[], "unrecoverable":[], "recovery":[], "activities":[],
            "sharedWith":[], "kept":["branch inser/a"]
        })
    }

    /// Les appels n'ont que les clés prévues ; une clé de plus est refusée à la lecture.
    #[test]
    fn release_les_appels_ont_une_forme_exacte() {
        let p = serde_json::to_value(ReleasePreviewCall { task_id: "desk-abc".into() }).unwrap();
        assert_eq!(p, json!({"taskId":"desk-abc"}));
        let r = serde_json::to_value(ReleaseCall { task_id: "desk-abc".into(), preview_token: "v1".into(), discard_ignored: None }).unwrap();
        assert_eq!(r, json!({"taskId":"desk-abc","previewToken":"v1"}));
        let r = serde_json::to_value(ReleaseCall { task_id: "desk-abc".into(), preview_token: "v1".into(), discard_ignored: Some(true) }).unwrap();
        assert_eq!(r, json!({"taskId":"desk-abc","previewToken":"v1","discardIgnored":true}));
        assert!(serde_json::from_value::<ReleaseCall>(json!({"taskId":"desk-abc"})).is_err());
        assert!(serde_json::from_value::<ReleasePreviewCall>(json!({"taskId":"desk-abc","force":true})).is_err());
    }

    /// Le contrat actuel : inventaire sans jeton ni garanties ; un inventaire incomplet est illisible.
    #[test]
    fn release_un_inventaire_absent_n_est_jamais_lu_comme_vide() {
        let p: ReleasePreview = serde_json::from_value(inventory()).unwrap();
        assert_eq!((p.preview_token, p.guarantees, p.released), (None, None, None));
        for key in ["untracked", "ignored", "ignoredGroups", "ignoredFiles", "ignoredBytes", "ignoredPrivate", "submodules", "links", "unrecoverable", "activities", "sharedWith", "tracked", "recovery"] {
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
        assert_eq!(done, ReleaseReply::Released { receipt: ReleaseReceipt { receipt: "r-1".into(), path: "/copies/a".into(), checkpoint: None } });
        let kept: ReleaseReply = serde_json::from_value(json!({"outcome":"kept","reason":"changed"})).unwrap();
        assert_eq!(kept, ReleaseReply::Kept { reason: KeptReason::Changed, detail: None });
        assert!(serde_json::from_value::<ReleaseReply>(json!({"outcome":"deleted"})).is_err());
        assert!(serde_json::from_value::<ReleaseReply>(json!({"outcome":"released"})).is_err());
        assert!(!HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: false }.complete());
    }

    /// La réponse réelle d'Orcharness (`docs/agents/deletion.md`), avant et après la libération.
    #[test]
    fn release_l_apercu_du_kernel_se_lit_en_entier() {
        let ready = json!({"status": "retained", "reason": "the worktree has local or ignored files, or a Git lock", "taskId": "desk-a1", "path": "/data/worktrees/desk-a1", "managed": true,
            "taskClosed": true, "branch": null, "head": "41d0", "tracked": [], "untracked": [], "ignored": ["node_modules/"],
            "ignoredGroups": [{"path": "node_modules/", "whole": true, "files": 41213, "bytes": 312400112}],
            "ignoredFiles": 41213, "ignoredBytes": 312400112, "ignoredPrivate": [], "submodules": [],
            "links": [], "unrecoverable": [], "recovery": [{"name": "checkpoint 9f2c", "saved": true}],
            "published": {"branch": "orcharness/feature", "commit": "77aa"}, "activities": [{"kind": "operation", "label": "a git command"}],
            "sharedWith": [], "kept": ["the session and its history"],
            "released": null, "previewToken": "5b1e", "expiresAtMs": 1798215000000_i64,
            "guarantees": {"exclusive": true, "revalidated": true, "keepsOnDrift": true}});
        let PreviewReply::Read(p) = serde_json::from_value(ready.clone()).unwrap() else { panic!("inventaire attendu") };
        assert_eq!(p.ignored_groups, [IgnoredGroup { path: "node_modules/".into(), whole: true, files: 41213, bytes: 312400112 }]);
        assert_eq!(p.published, Some(Publication { branch: "orcharness/feature".into(), commit: "77aa".into() }));
        assert_eq!((p.activities[0].kind, p.preview_token.as_deref()), (ActivityKind::Operation, Some("5b1e")));
        let mut gone = ready.clone();
        gone["status"] = json!("released");
        gone["released"] = json!({"receipt": "release-412", "path": "/data/worktrees/desk-a1", "checkpoint": "9f2c"});
        for key in ["previewToken", "expiresAtMs", "guarantees"] {
            gone.as_object_mut().unwrap().remove(key);
        }
        let PreviewReply::Read(p) = serde_json::from_value(gone).unwrap() else { panic!("inventaire attendu") };
        assert_eq!(p.released, Some(ReleaseReceipt { receipt: "release-412".into(), path: "/data/worktrees/desk-a1".into(), checkpoint: Some("9f2c".into()) }));
        // Copie illisible : le motif seul. Un inventaire incomplet n'est pas cette forme.
        let unread: PreviewReply = serde_json::from_value(json!({"status": "retained", "reason": "the worktree is missing"})).unwrap();
        assert_eq!(unread, PreviewReply::Unread { reason: "the worktree is missing".into() });
        let mut partial = ready;
        partial.as_object_mut().unwrap().remove("ignored");
        assert!(serde_json::from_value::<PreviewReply>(partial).is_err());
        assert!(serde_json::from_value::<PreviewReply>(json!({"status": "ready", "checkpoint": "9f2c"})).is_err());
    }
}
