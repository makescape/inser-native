//! Reprise native d'une conversation tenue hors du harness, dans le CLI du fournisseur
//! (`nativeImportProtocol` 1, contrat `orcharness-rpc`, module `native_import`). Inser nomme la
//! conversation par ce qu'il en a lu : son identifiant et l'empreinte de son fichier, jamais un
//! chemin. L'hôte la retrouve, vérifie lui-même son dossier et son compte, et la poursuit dans une
//! session à lui. L'original est seulement lu.
//!
//! Rien de tout cela ne part vers un hôte qui ne l'annonce pas : il ignorerait `nativeImport` et
//! ouvrirait une conversation vide.

use futures::FutureExt as _;
use inser_core::backend::imports::HistoryProvider;
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::bash::{acknowledged, bash_turn, measure_turn};
use super::contract::{StartCall, TaskView};
use super::{HarnessClient, HarnessFuture};

pub const CHECK_METHOD: &str = "harness_native_import_check";

/// La conversation à poursuivre, telle qu'Inser l'a lue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeImport {
    pub provider: HistoryProvider,
    pub external_id: String,
    /// SHA-256 du fichier lu à l'import.
    pub revision: String,
    /// Le compte attendu, rendu par la vérification. Exigé au départ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_binding: Option<String>,
}

/// `harness_native_import_check` : un départ avec ces champs reprendrait-il la conversation ?
/// Lecture seule, sans session ni appel à un modèle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeImportCheck {
    pub repo: String,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub native_import: NativeImport,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NativeImportAnswer {
    Ready(NativeImportReady),
    Refused(NativeImportRefused),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeImportReady {
    pub origin: String,
    /// Empreinte opaque du compte, sans adresse ni nom.
    pub account_binding: String,
    pub source_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeImportRefused {
    pub code: NativeImportRefusal,
    pub reason: String,
    /// Avec `already_adopted` : la session qui la poursuit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeImportRefusal {
    EngineUnsupported,
    NotFound,
    SourceChanged,
    SourceUnreadable,
    OtherProject,
    OtherAccount,
    AccountUnverified,
    AlreadyAdopted,
    /// Un motif d'un hôte plus récent : toujours un refus.
    #[serde(other)]
    Unknown,
}

impl NativeImportRefusal {
    pub fn label(self) -> &'static str {
        match self {
            Self::EngineUnsupported => tr(
                "This host can’t continue a conversation from this provider while keeping control of its tools. The archive stays available.",
                "Cet hôte ne peut pas poursuivre une conversation de ce fournisseur en gardant le contrôle de ses outils. L’archive reste consultable.",
            ),
            Self::NotFound => tr(
                "The original conversation is no longer in the CLI history on the host. The archive stays available.",
                "La conversation d’origine n’est plus dans l’historique du CLI sur l’hôte. L’archive reste consultable.",
            ),
            Self::SourceChanged => tr(
                "The original conversation has changed since the import. Import it again to continue it.",
                "La conversation d’origine a changé depuis l’import. Importe-la de nouveau pour la poursuivre.",
            ),
            Self::SourceUnreadable => tr(
                "The host can’t read the original conversation as a whole. The archive stays available.",
                "L’hôte ne peut pas lire la conversation d’origine en entier. L’archive reste consultable.",
            ),
            Self::OtherProject => tr(
                "This conversation took place in another project. Choose its original project to continue it.",
                "Cette conversation a eu lieu dans un autre projet. Choisis son projet d’origine pour la poursuivre.",
            ),
            Self::OtherAccount => tr(
                "This conversation belongs to another account. Choose the account that held it, then check again.",
                "Cette conversation appartient à un autre compte. Choisis le compte qui l’a tenue, puis vérifie de nouveau.",
            ),
            Self::AccountUnverified => tr(
                "The host can’t prove which account this conversation belongs to. The archive stays available.",
                "L’hôte ne peut pas prouver à quel compte appartient cette conversation. L’archive reste consultable.",
            ),
            Self::AlreadyAdopted => tr(
                "A session already continues this conversation.",
                "Une session poursuit déjà cette conversation.",
            ),
            Self::Unknown => tr(
                "The host refused to continue this conversation. The archive stays available.",
                "L’hôte a refusé de poursuivre cette conversation. L’archive reste consultable.",
            ),
        }
    }
}

/// Ce que l'hôte annonce pour un fournisseur. Chaque conversation reste à vérifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeImportProvider {
    pub provider: HistoryProvider,
    pub resumable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<NativeImportRefused>,
}

/// Une annonce mal formée vaut absence d'annonce, sans rendre le statut illisible. Un fournisseur
/// inconnu d'Inser n'efface pas les autres.
pub(super) fn providers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<NativeImportProvider>, D::Error> {
    let Value::Array(rows) = Value::deserialize(d)? else { return Ok(Vec::new()) };
    Ok(rows.into_iter().filter_map(|row| serde_json::from_value(row).ok()).collect())
}

/// Un `harness_start` qui reprend une conversation. Sa clé reste la même d'un essai à l'autre :
/// une réponse perdue se redemande sans second départ.
#[derive(Debug, Clone)]
pub(crate) struct ImportStart {
    args: Value,
    call: StartCall,
    bash: bool,
}

/// Une session, ou un refus : jamais un départ sans la conversation.
#[derive(Debug)]
pub(crate) enum ImportStarted {
    Session(TaskView, Option<u64>),
    Refused(NativeImportRefused),
}

impl ImportStart {
    pub(crate) fn kernel(call: StartCall, import: NativeImport) -> Self {
        Self { args: Self::args(serde_json::json!(call), &call.task_id, import), call, bash: false }
    }

    pub(crate) fn bash(call: StartCall, import: NativeImport, npm_registry: bool, measure: bool) -> Self {
        let args = measure_turn(bash_turn(serde_json::json!(call), npm_registry), measure);
        Self { args: Self::args(args, &call.task_id, import), call, bash: true }
    }

    fn args(mut args: Value, task_id: &str, import: NativeImport) -> Value {
        args["nativeImport"] = serde_json::json!(import);
        args["idempotencyKey"] = format!("native-import:{task_id}").into();
        args
    }
}

impl HarnessClient {
    pub(crate) fn check_native_import(&self, check: NativeImportCheck) -> HarnessFuture<NativeImportAnswer> {
        self.call("harness_native_import_check", serde_json::json!(check))
            .map(|answer| serde_json::from_value(answer?).map_err(|_| unreadable()))
            .boxed()
    }

    pub(crate) fn start_importing(&self, start: &ImportStart) -> HarnessFuture<ImportStarted> {
        let ImportStart { args, call, bash } = start.clone();
        self.call("harness_start", args)
            .map(move |answer| {
                let mut answer = answer.map_err(super::bash::explain)?;
                if let Some(refused) = answer.get_mut("nativeImportRefused") {
                    return serde_json::from_value(refused.take()).map(ImportStarted::Refused).map_err(|_| unreadable());
                }
                if bash {
                    let (view, revision) = acknowledged(answer, call.task_id, call.repo, call.engine, call.account)?;
                    return Ok(ImportStarted::Session(view, revision));
                }
                serde_json::from_value(answer).map(|view| ImportStarted::Session(view, None)).map_err(|_| unreadable())
            })
            .boxed()
    }
}

fn unreadable() -> String {
    tr(
        "The host’s answer about this conversation is unreadable. Check the session list before trying again.",
        "La réponse de l’hôte sur cette conversation est illisible. Vérifie la liste des sessions avant de réessayer.",
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{HarnessStatus, SessionProtocols};
    use serde_json::json;

    #[test]
    fn les_reponses_se_lisent_telles_que_l_hote_les_ecrit() {
        let ready: NativeImportAnswer = serde_json::from_value(json!({
            "status": "ready", "origin": "/api", "accountBinding": "ab", "sourceBytes": 12
        })).unwrap();
        assert!(matches!(ready, NativeImportAnswer::Ready(NativeImportReady { source_bytes: 12, .. })));
        let held: NativeImportAnswer = serde_json::from_value(json!({
            "status": "refused", "code": "already_adopted", "reason": "r", "taskId": "desk-1"
        })).unwrap();
        assert!(matches!(held, NativeImportAnswer::Refused(NativeImportRefused { code: NativeImportRefusal::AlreadyAdopted, task_id: Some(_), .. })));
        let newer: NativeImportAnswer = serde_json::from_value(json!({"status": "refused", "code": "later", "reason": "r"})).unwrap();
        assert!(matches!(newer, NativeImportAnswer::Refused(NativeImportRefused { code: NativeImportRefusal::Unknown, .. })));
    }

    #[test]
    fn l_annonce_se_lit_par_fournisseur_et_reste_facultative() {
        let read = |mut status: Value| {
            status["available"] = true.into();
            status["rpcProtocol"] = 4.into();
            SessionProtocols::from_status(&serde_json::from_value::<HarnessStatus>(status).unwrap())
        };
        let rows = json!([
            {"provider": "claude", "resumable": true},
            {"provider": "autre", "resumable": true},
            {"provider": "codex", "resumable": false, "refused": {"code": "engine_unsupported", "reason": "r"}},
        ]);
        for version in ["orcharness 0.1.5", "orcharness-bash 0.1.5"] {
            let known = read(json!({"version": version, "nativeImportProtocol": 1, "nativeImportProviders": rows}));
            assert_eq!(known.native_import_protocol, Some(1), "{version}");
            let named: Vec<_> = known.native_import_providers.iter().map(|p| (p.provider, p.resumable)).collect();
            assert_eq!(named, [(HistoryProvider::Claude, true), (HistoryProvider::Codex, false)]);
        }
        let silent = read(json!({"version": "orcharness 0.1.5"}));
        assert_eq!((silent.native_import_protocol, silent.native_import_providers.len()), (None, 0));
        let odd = read(json!({"version": "orcharness 0.1.5", "nativeImportProtocol": true, "nativeImportProviders": {"claude": true}}));
        assert_eq!((odd.native_import_protocol, odd.native_import_providers.len()), (None, 0));
    }
}
